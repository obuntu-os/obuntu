//! Metal -> Vulkan 1.3 object bridge (`MTLDevice`, `MTLCommandQueue`, `MTLCommandBuffer`,
//! `MTLBuffer`, `MTLTexture`, `MTLRenderPipelineState`), disk-backed SPIR-V shader cache,
//! and live per-layer frame presentation store/callback for Wayland output.

use crate::spirv::SPIRV_MAGIC;
use crate::vulkan::{probe_gpu_capabilities, VulkanBufferAlloc, VulkanContext, VulkanImageAlloc};
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// Deterministic FNV-1a 64-bit hash for shader cache keys.
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Disk-backed SPIR-V module cache (`$XDG_CACHE_HOME/obuntu-mac-aot/spirv/`).
#[derive(Debug, Clone)]
pub struct SpirvDiskCache {
    dir: PathBuf,
}

impl SpirvDiskCache {
    pub fn default_dir() -> PathBuf {
        std::env::var("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into())).join(".cache"))
            .join("obuntu-mac-aot")
            .join("spirv")
    }

    pub fn new(dir: impl AsRef<Path>) -> Self {
        let _ = std::fs::create_dir_all(dir.as_ref());
        Self { dir: dir.as_ref().to_path_buf() }
    }

    fn key_path(&self, key: &str) -> PathBuf {
        // Keyed on the compiler's own source too, so a changed compiler never reuses
        // modules an older one produced.
        let mut buf = Vec::with_capacity(key.len() + 32);
        buf.extend_from_slice(env!("OBUNTU_MSL_COMPILER_HASH").as_bytes());
        buf.push(b':');
        buf.extend_from_slice(key.as_bytes());
        self.dir.join(format!("{:016x}.spv", fnv1a_64(&buf)))
    }

    /// Look up or compile & persist a SPIR-V entry point using `compiler`.
    pub fn get_or_compile_entry<F>(&self, cache_key: &str, compiler: F) -> Result<(Vec<u32>, bool), String>
    where
        F: FnOnce() -> Result<Vec<u32>, String>,
    {
        let path = self.key_path(cache_key);
        if let Some(words) = read_spv_file(&path) {
            return Ok((words, true));
        }
        let words = compiler()?;
        write_spv_file(&self.dir, &path, &words);
        Ok((words, false))
    }
}

fn read_spv_file(path: &Path) -> Option<Vec<u32>> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() >= 20 && bytes.len() % 4 == 0 {
        let words: Vec<u32> = bytes
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        if words.first() == Some(&SPIRV_MAGIC) {
            return Some(words);
        }
    }
    None
}

fn write_spv_file(dir: &Path, path: &Path, words: &[u32]) {
    let mut raw = Vec::with_capacity(words.len() * 4);
    for w in words {
        raw.extend_from_slice(&w.to_le_bytes());
    }
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(path, raw);
}

// ---- Live Frame Presentation Hook for NSWindow / Wayland ----

pub type PresentCallback = fn(layer_ptr: usize, width: u32, height: u32, rgba: &[u8]);

struct PresentationStore {
    callbacks: Vec<PresentCallback>,
    frames: HashMap<usize, (u32, u32, Vec<u8>)>,
}

static PRESENTATION_STORE: OnceLock<Mutex<PresentationStore>> = OnceLock::new();

fn presentation_store() -> &'static Mutex<PresentationStore> {
    PRESENTATION_STORE.get_or_init(|| {
        Mutex::new(PresentationStore {
            callbacks: Vec::new(),
            frames: HashMap::new(),
        })
    })
}

/// Register a callback invoked whenever a Metal `CAMetalLayer` drawable is presented.
pub fn register_present_callback(cb: fn(layer_ptr: usize, width: u32, height: u32, rgba: &[u8])) {
    let mut st = presentation_store().lock().unwrap_or_else(|e| e.into_inner());
    if !st.callbacks.iter().any(|&c| c as usize == cb as usize) {
        st.callbacks.push(cb);
    }
}

/// Return the latest presented RGBA8888 frame `(width, height, rgba_bytes)` for `layer_ptr`.
pub fn latest_presented_frame(layer_ptr: usize) -> Option<(u32, u32, Vec<u8>)> {
    presentation_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .frames
        .get(&layer_ptr)
        .cloned()
}

/// Store a presented RGBA8888 frame and invoke all registered presentation callbacks.
pub fn publish_presented_frame(layer_ptr: usize, width: u32, height: u32, rgba: Vec<u8>) {
    let cbs: Vec<PresentCallback> = {
        let mut st = presentation_store().lock().unwrap_or_else(|e| e.into_inner());
        st.frames.insert(layer_ptr, (width, height, rgba.clone()));
        st.callbacks.clone()
    };
    for cb in cbs {
        cb(layer_ptr, width, height, &rgba);
    }
}

// ---- Core Metal Device & Resource Handles ----

pub struct MetalDeviceHandle {
    pub name: String,
    pub vendor_id: u32,
    pub has_nvdec: bool,
    pub has_vaapi: bool,
    pub command_buffers_submitted: AtomicU64,
    pub vulkan: Option<Arc<VulkanContext>>,
    pub shader_cache: SpirvDiskCache,
}

impl MetalDeviceHandle {
    pub fn new_command_queue(&self) -> MTLCommandQueue {
        MTLCommandQueue {
            device_name: self.name.clone(),
            submitted: AtomicU64::new(0),
            vulkan: self.vulkan.clone(),
        }
    }

    pub fn new_buffer(&self, length: usize) -> MTLBuffer {
        let room = length.max(16);
        let of = |vk_ctx, vk_alloc, fallback_ram| MTLBuffer { length, vk_ctx, vk_alloc, later: None, fallback_ram, lent: None };
        if let Some((vk, later)) = self.vulkan.as_ref().and_then(|vk| Some((vk, crate::host_memory::Later::new(vk, room as u64)?))) {
            return MTLBuffer { length, vk_ctx: Some(vk.clone()), vk_alloc: None, later: Some(later), fallback_ram: Vec::new(), lent: None };
        }
        match self.vulkan.as_ref().and_then(|vk| Some((vk, vk.create_buffer(room as u64).ok()?))) {
            Some((vk, alloc)) => {
                // As on a Mac, an app's new buffer is all zeros.
                if alloc.used {
                    unsafe { std::ptr::write_bytes(alloc.mapped, 0, alloc.size as usize) };
                }
                of(Some(vk.clone()), Some(alloc), Vec::new())
            }
            None => of(None, None, vec![0u8; room]),
        }
    }

    /// A buffer that is the app's own memory, which starts on a page.
    pub fn buffer_over(&self, bytes: *mut c_void, length: usize) -> Result<MTLBuffer, String> {
        let vk = self.vulkan.as_ref().ok_or("there is no GPU")?;
        let alloc = vk.buffer_over(bytes, length.next_multiple_of(crate::host_memory::PAGE) as u64)?;
        Ok(MTLBuffer { length, vk_ctx: Some(vk.clone()), vk_alloc: Some(alloc), later: None, fallback_ram: Vec::new(), lent: None })
    }

    pub fn new_texture_2d(&self, width: u32, height: u32, pixel_format: u32) -> MTLTexture {
        let (w, h) = (width.max(1), height.max(1));
        let vk_alloc = self.vulkan.as_ref().and_then(|vk| vk.create_image_2d(w, h).ok());
        MTLTexture {
            width: w,
            height: h,
            pixel_format,
            vk_ctx: self.vulkan.clone(),
            vk_alloc,
        }
    }

}

pub struct MTLCommandQueue {
    pub device_name: String,
    pub submitted: AtomicU64,
    pub vulkan: Option<Arc<VulkanContext>>,
}

impl MTLCommandQueue {
    pub fn command_buffer(&self) -> MTLCommandBuffer {
        MTLCommandBuffer { committed: AtomicBool::new(false), draw_calls: AtomicU64::new(0) }
    }
}

pub struct MTLCommandBuffer {
    pub committed: AtomicBool,
    pub draw_calls: AtomicU64,
}

impl MTLCommandBuffer {
    pub fn record_draw(&self) {
        self.draw_calls.fetch_add(1, Ordering::Relaxed);
    }
    pub fn commit(&self, dev: Option<&MetalDeviceHandle>) {
        self.committed.store(true, Ordering::Release);
        if let Some(d) = dev {
            d.command_buffers_submitted.fetch_add(1, Ordering::Relaxed);
        }
    }
}

pub struct MTLBuffer {
    pub length: usize,
    vk_ctx: Option<Arc<VulkanContext>>,
    vk_alloc: Option<VulkanBufferAlloc>,
    later: Option<crate::host_memory::Later>,
    fallback_ram: Vec<u8>,
    /// The app's memory it was made over. Goes last: the GPU has let go of it by then.
    pub lent: Option<crate::host_memory::Lent>,
}

impl MTLBuffer {
    pub fn is_vulkan_backed(&self) -> bool {
        self.vk_alloc.is_some() || self.later.is_some()
    }

    pub fn vk_buffer(&self) -> u64 {
        if let (Some(vk), Some(l)) = (&self.vk_ctx, &self.later) {
            return l.buffer(vk);
        }
        self.vk_alloc.as_ref().map(|a| a.buffer).unwrap_or(0)
    }

    pub fn mapped_ptr(&self) -> usize {
        let own = self.later.as_ref().map(|l| l.at as usize);
        own.or(self.vk_alloc.as_ref().map(|a| a.mapped as usize)).unwrap_or(0)
    }

    pub fn contents(&mut self) -> *mut u8 {
        if let Some(ref lent) = self.lent {
            lent.at
        } else if let Some(ref later) = self.later {
            later.at
        } else if let Some(ref alloc) = self.vk_alloc {
            alloc.mapped
        } else {
            self.fallback_ram.as_mut_ptr()
        }
    }
}

impl Drop for MTLBuffer {
    fn drop(&mut self) {
        if let Some(l) = &mut self.later {
            l.let_go(self.vk_ctx.as_deref());
        }
        if let (Some(ctx), Some(alloc)) = (&self.vk_ctx, self.vk_alloc.take()) {
            ctx.destroy_buffer(alloc);
        }
    }
}

pub struct MTLTexture {
    pub width: u32,
    pub height: u32,
    pub pixel_format: u32,
    vk_ctx: Option<Arc<VulkanContext>>,
    vk_alloc: Option<VulkanImageAlloc>,
}

impl MTLTexture {
    pub fn is_vulkan_backed(&self) -> bool {
        self.vk_alloc.is_some()
    }
}

impl Drop for MTLTexture {
    fn drop(&mut self) {
        if let (Some(ctx), Some(alloc)) = (&self.vk_ctx, &self.vk_alloc) {
            ctx.destroy_image(alloc);
        }
    }
}


static DEFAULT_MTL_DEVICE: OnceLock<Box<MetalDeviceHandle>> = OnceLock::new();

extern "C" fn flush_default_vk_cache_atexit() {
    if let Some(dev) = DEFAULT_MTL_DEVICE.get() {
        if let Some(ref vk) = dev.vulkan {
            vk.flush_pipeline_cache();
        }
    }
}

pub fn default_metal_device() -> &'static MetalDeviceHandle {
    DEFAULT_MTL_DEVICE.get_or_init(|| {
        let caps = probe_gpu_capabilities();
        let vulkan = VulkanContext::create().ok().map(Arc::new);
        if vulkan.is_some() {
            extern "C" {
                fn atexit(func: extern "C" fn()) -> std::ffi::c_int;
            }
            unsafe {
                atexit(flush_default_vk_cache_atexit);
            }
        }
        let (name, vendor_id) = if let Some(ref vk) = vulkan {
            (vk.info.name.clone(), vk.info.vendor_id)
        } else {
            caps.vulkan_devices
                .iter()
                .find(|d| d.device_type == "discrete")
                .or_else(|| caps.vulkan_devices.first())
                .map(|d| (d.name.clone(), d.vendor_id))
                .unwrap_or_else(|| ("Obuntu Vulkan GPU".into(), 0))
        };
        Box::new(MetalDeviceHandle {
            name,
            vendor_id,
            has_nvdec: caps.has_nvdec,
            has_vaapi: caps.has_vaapi,
            command_buffers_submitted: AtomicU64::new(0),
            vulkan,
            shader_cache: SpirvDiskCache::new(SpirvDiskCache::default_dir()),
        })
    })
}

pub extern "C" fn mtl_create_system_default_device() -> *mut c_void {
    default_metal_device() as *const MetalDeviceHandle as *mut c_void
}

pub extern "C" fn mtl_device_new_command_queue(dev: *const c_void) -> *mut c_void {
    if dev.is_null() { return std::ptr::null_mut(); }
    let q = unsafe { (*(dev as *const MetalDeviceHandle)).new_command_queue() };
    Box::into_raw(Box::new(q)) as *mut c_void
}

pub extern "C" fn mtl_command_queue_command_buffer(q: *const c_void) -> *mut c_void {
    if q.is_null() { return std::ptr::null_mut(); }
    let cb = unsafe { (*(q as *const MTLCommandQueue)).command_buffer() };
    Box::into_raw(Box::new(cb)) as *mut c_void
}

pub extern "C" fn mtl_command_buffer_commit(cb: *const c_void) {
    if !cb.is_null() {
        unsafe { (*(cb as *const MTLCommandBuffer)).commit(Some(default_metal_device())); }
    }
}

pub extern "C" fn mtl_device_new_buffer(dev: *const c_void, length: usize, _opts: usize) -> *mut c_void {
    if dev.is_null() { return std::ptr::null_mut(); }
    let buf = unsafe { (*(dev as *const MetalDeviceHandle)).new_buffer(length) };
    Box::into_raw(Box::new(buf)) as *mut c_void
}

pub extern "C" fn mtl_buffer_contents(buf: *mut c_void) -> *mut c_void {
    if buf.is_null() { std::ptr::null_mut() } else { unsafe { (*(buf as *mut MTLBuffer)).contents() as *mut c_void } }
}

pub extern "C" fn mtl_device_new_texture_2d(dev: *const c_void, w: u32, h: u32, fmt: u32) -> *mut c_void {
    if dev.is_null() { return std::ptr::null_mut(); }
    let tex = unsafe { (*(dev as *const MetalDeviceHandle)).new_texture_2d(w, h, fmt) };
    Box::into_raw(Box::new(tex)) as *mut c_void
}

