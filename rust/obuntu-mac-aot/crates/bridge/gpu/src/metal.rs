//! Metal -> Vulkan 1.3 object bridge (`MTLDevice`, `MTLCommandQueue`, `MTLCommandBuffer`,
//! `MTLBuffer`, `MTLTexture`, `MTLRenderPipelineState`), disk-backed SPIR-V shader cache,
//! and live per-layer frame presentation store/callback for Wayland output.

use crate::msl_spirv::compile_msl_entry;
use crate::spirv::SPIRV_MAGIC;
use crate::vulkan::{probe_gpu_capabilities, VulkanBufferAlloc, VulkanContext, VulkanImageAlloc};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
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

/// Compile Metal Shading Language source to SPIR-V 1.3 binary words (real MSL compiler,
/// falling back to a minimal valid SPIR-V header if no compilable entry point is present).
pub fn compile_msl_stub_to_spirv(source: &str) -> Vec<u32> {
    if let Ok(compiled) = compile_msl_entry(source, None, &[]) {
        return compiled.spirv;
    }
    let h = fnv1a_64(source.as_bytes());
    vec![
        SPIRV_MAGIC,
        0x0001_0300, // SPIR-V 1.3
        0x4f42_4e54, // Obuntu generator ID
        ((h & 0xffff) as u32).max(4),
        0,
        (2 << 16) | 17, 1,       // OpCapability Shader
        (3 << 16) | 14, 0, 1,    // OpMemoryModel Logical GLSL450
    ]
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
        // Versioned key prefix so upgraded compiler binaries never read stale stubs.
        let mut buf = Vec::with_capacity(key.len() + 16);
        buf.extend_from_slice(b"obuntu-msl-v11:");
        buf.extend_from_slice(key.as_bytes());
        self.dir.join(format!("{:016x}.spv", fnv1a_64(&buf)))
    }

    /// Look up or compile & persist a SPIR-V module for `msl_source`. Returns `(words, cache_hit)`.
    pub fn get_or_compile(&self, msl_source: &str) -> (Vec<u32>, bool) {
        let path = self.key_path(msl_source);
        if let Some(words) = read_spv_file(&path) {
            return (words, true);
        }
        let words = compile_msl_stub_to_spirv(msl_source);
        write_spv_file(&self.dir, &path, &words);
        (words, false)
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
        let len = length.max(16);
        if let Some(ref vk) = self.vulkan {
            if let Ok(alloc) = vk.create_buffer(len as u64) {
                return MTLBuffer {
                    length: len,
                    vk_ctx: Some(vk.clone()),
                    vk_alloc: Some(alloc),
                    fallback_ram: Vec::new(),
                };
            }
        }
        MTLBuffer { length: len, vk_ctx: None, vk_alloc: None, fallback_ram: vec![0u8; len] }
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

    pub fn new_render_pipeline_state(&self, label: &str, msl_source: &str) -> MTLRenderPipelineState {
        let (spirv_words, cache_hit) = self.shader_cache.get_or_compile(msl_source);
        MTLRenderPipelineState { label: label.to_owned(), spirv_words, cache_hit }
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
    fallback_ram: Vec<u8>,
}

impl MTLBuffer {
    pub fn is_vulkan_backed(&self) -> bool {
        self.vk_alloc.is_some()
    }

    pub fn vk_buffer(&self) -> u64 {
        self.vk_alloc.as_ref().map(|a| a.buffer).unwrap_or(0)
    }

    pub fn mapped_ptr(&self) -> usize {
        self.vk_alloc.as_ref().map(|a| a.mapped as usize).unwrap_or(0)
    }

    pub fn contents(&mut self) -> *mut u8 {
        if let Some(ref alloc) = self.vk_alloc {
            alloc.mapped
        } else {
            self.fallback_ram.as_mut_ptr()
        }
    }
}

impl Drop for MTLBuffer {
    fn drop(&mut self) {
        if let (Some(ctx), Some(alloc)) = (&self.vk_ctx, &self.vk_alloc) {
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

pub struct MTLRenderPipelineState {
    pub label: String,
    pub spirv_words: Vec<u32>,
    pub cache_hit: bool,
}

static DEFAULT_MTL_DEVICE: OnceLock<Box<MetalDeviceHandle>> = OnceLock::new();

pub fn default_metal_device() -> &'static MetalDeviceHandle {
    DEFAULT_MTL_DEVICE.get_or_init(|| {
        let caps = probe_gpu_capabilities();
        let vulkan = VulkanContext::create().ok().map(Arc::new);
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

pub extern "C" fn mtl_device_new_pipeline(dev: *const c_void, label: *const c_char, msl: *const c_char) -> *mut c_void {
    if dev.is_null() { return std::ptr::null_mut(); }
    let lbl = if label.is_null() { "default" } else { unsafe { CStr::from_ptr(label).to_str().unwrap_or("default") } };
    let src = if msl.is_null() { "" } else { unsafe { CStr::from_ptr(msl).to_str().unwrap_or("") } };
    let pso = unsafe { (*(dev as *const MetalDeviceHandle)).new_render_pipeline_state(lbl, src) };
    Box::into_raw(Box::new(pso)) as *mut c_void
}
