//! Cross-process `CAContext` + `CALayerHost` zero-copy `mmap` frame compositing.
//!
//! Enables multi-process apps (Spotify CEF, Microsoft Teams / Edge WebView2, Chromium GPU
//! processes) to composite GPU-rendered `CALayer` trees (including `IOSurface` and
//! `CAMetalLayer` contents) into triple-buffered BGRA8 POSIX shared-memory files
//! (`cacontext_<cid>.shm`) and blit them 1:1 into the host browser window's `CALayerHost`.

use crate::ca_layers::{
    composite_objc_layer, hosted_context_ids, layer_state_snapshot, layer_tree_extent,
    set_layer_host_context_id, set_layer_host_preserves_flip, set_layer_host_renders_async,
};
use crate::context::CGContext;
use crate::types::CGRect;
use obuntu_abi_darwin::cf::{cf_array_append_value, cf_array_create_mutable};
use obuntu_abi_darwin::cf_extra::K_CF_TYPE_ARRAY_CALLBACKS;
use obuntu_abi_darwin::sysctl::cf_string_create_with_cstr;
use obuntu_abi_objc::runtime::{
    class_addMethod, class_add_class_method_with_types, class_createInstance,
    objc_allocateClassPair, objc_getClass, objc_registerClassPair, objc_release, objc_retain,
    object_getClass, ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CString};
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

const CA_SHM_MAGIC: u64 = 0x4f42_4341_5348_4d31; // "OBCASHM1"
const CA_SHM_HEADER_BYTES: usize = 64;
const CA_SHM_NUM_SLOTS: usize = 3; // triple-buffered BGRA8
const CA_SHM_MAX_W: u32 = 3840;
const CA_SHM_MAX_H: u32 = 2160;
const CA_SHM_MIN_SLOT_BYTES: usize = 64 * 64 * 4;

const PROT_READ: c_int = 1;
const PROT_WRITE: c_int = 2;
const MAP_SHARED: c_int = 1;

extern "C" {
    pub(crate) fn mmap(
        addr: *mut c_void,
        len: usize,
        prot: c_int,
        flags: c_int,
        fd: c_int,
        offset: isize,
    ) -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> c_int;
}

/// 64-byte lock-free shared-memory header preceding `num_slots` BGRA8 frame buffers.
#[repr(C)]
pub struct CaShmHeader {
    pub magic: u64,
    pub seq: AtomicU64,
    pub width: AtomicU32,
    pub height: AtomicU32,
    pub active_slot: AtomicU32,
    pub stride: AtomicU32,
    pub slot_bytes: AtomicU64,
    pub num_slots: AtomicU32,
    /// Pixels per point of the frame (`f32` bits).
    pub scale: AtomicU32,
    pub _reserved: [u32; 4],
}

const _: () = assert!(std::mem::size_of::<CaShmHeader>() == CA_SHM_HEADER_BYTES);

struct MappedShm {
    ptr: *mut u8,
    len: usize,
}

unsafe impl Send for MappedShm {}
unsafe impl Sync for MappedShm {}

impl MappedShm {
    #[inline]
    fn header(&self) -> &CaShmHeader {
        unsafe { &*(self.ptr as *const CaShmHeader) }
    }

    #[inline]
    fn slot_offset(&self, slot: usize, slot_bytes: usize) -> Option<usize> {
        let off = CA_SHM_HEADER_BYTES.checked_add(slot.checked_mul(slot_bytes)?)?;
        if off.checked_add(slot_bytes)? <= self.len {
            Some(off)
        } else {
            None
        }
    }

    #[inline]
    unsafe fn slot_slice_mut(&self, slot: usize, slot_bytes: usize) -> Option<&mut [u8]> {
        let off = self.slot_offset(slot, slot_bytes)?;
        Some(unsafe { std::slice::from_raw_parts_mut(self.ptr.add(off), slot_bytes) })
    }

    #[inline]
    unsafe fn slot_slice(&self, slot: usize, slot_bytes: usize) -> Option<&[u8]> {
        let off = self.slot_offset(slot, slot_bytes)?;
        Some(unsafe { std::slice::from_raw_parts(self.ptr.add(off), slot_bytes) })
    }
}

impl Drop for MappedShm {
    fn drop(&mut self) {
        if !self.ptr.is_null() && self.len > 0 {
            unsafe { munmap(self.ptr as *mut c_void, self.len); }
        }
    }
}

/// Directory storing per-context `cacontext_<cid>.shm` frame buffers.
pub fn ca_ipc_runtime_dir() -> PathBuf {
    if let Ok(d) = std::env::var("OBUNTU_MAC_IPC_RUNTIME_DIR") {
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("obuntu-mac-aot-ipc");
        }
    }
    PathBuf::from("/tmp/obuntu-mac-aot-ipc")
}

pub fn ca_context_shm_path(cid: u32) -> PathBuf {
    ca_ipc_runtime_dir().join(format!("cacontext_{cid}.shm"))
}

// --- CAContext State & Shm Caches ---

#[derive(Debug, Clone)]
pub struct CAContextState {
    pub context_id: u32,
    pub layer: usize,
    pub color_space: usize,
    pub level: f32,
    pub fence_port: u32,
    pub fence_count: u32,
    pub commit_handler: usize,
    pub commit_priority: u32,
    pub options: usize,
    pub slots: HashMap<u32, usize>,
    pub valid: bool,
}

#[derive(Default)]
struct CAContextStore {
    contexts: HashMap<usize, CAContextState>,
    writers: HashMap<u32, MappedShm>,
    readers: HashMap<u32, MappedShm>,
    last_polled_seq: HashMap<u32, u64>,
}

static CA_CTX_STORE: OnceLock<Mutex<CAContextStore>> = OnceLock::new();
static NEXT_CTX_COUNTER: AtomicU32 = AtomicU32::new(1);
static NEXT_FENCE_PORT: AtomicU32 = AtomicU32::new(0x5000);
static NEXT_SLOT_ID: AtomicU32 = AtomicU32::new(1);
static CA_CTX_CLASSES: OnceLock<(usize, usize)> = OnceLock::new();

fn ctx_store() -> &'static Mutex<CAContextStore> {
    CA_CTX_STORE.get_or_init(|| Mutex::new(CAContextStore::default()))
}

fn alloc_unique_context_id() -> u32 {
    let pid_hi = (std::process::id() & 0xffff).max(1) << 16;
    let cnt = NEXT_CTX_COUNTER.fetch_add(1, Ordering::Relaxed) & 0xffff;
    pid_hi | cnt.max(1)
}

fn ensure_writer_shm<'a>(
    writers: &'a mut HashMap<u32, MappedShm>,
    cid: u32,
    required_slot_bytes: usize,
) -> Option<&'a MappedShm> {
    let slot_bytes = required_slot_bytes.max(CA_SHM_MIN_SLOT_BYTES);
    let total_len = CA_SHM_HEADER_BYTES + CA_SHM_NUM_SLOTS * slot_bytes;

    let needs_remap = writers
        .get(&cid)
        .map(|m| m.len < total_len)
        .unwrap_or(true);

    if needs_remap {
        // Drop old mapping before resizing
        writers.remove(&cid);
        let dir = ca_ipc_runtime_dir();
        let _ = std::fs::create_dir_all(&dir);
        let path = ca_context_shm_path(cid);
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .ok()?;
        let cur_len = file.metadata().map(|m| m.len() as usize).unwrap_or(0);
        let map_len = cur_len.max(total_len);
        if cur_len < map_len {
            file.set_len(map_len as u64).ok()?;
        }
        let ptr = unsafe {
            mmap(
                std::ptr::null_mut(),
                map_len,
                PROT_READ | PROT_WRITE,
                MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        if ptr.is_null() || ptr == (-1isize as *mut c_void) {
            return None;
        }
        let mapped = MappedShm { ptr: ptr as *mut u8, len: map_len };
        let eff_slot_bytes = (map_len - CA_SHM_HEADER_BYTES) / CA_SHM_NUM_SLOTS;
        unsafe {
            let hdr = &mut *(mapped.ptr as *mut CaShmHeader);
            hdr.magic = CA_SHM_MAGIC;
            hdr.slot_bytes.store(eff_slot_bytes as u64, Ordering::Release);
            hdr.num_slots.store(CA_SHM_NUM_SLOTS as u32, Ordering::Release);
        }
        writers.insert(cid, mapped);
    }
    writers.get(&cid)
}

fn ensure_reader_shm<'a>(
    readers: &'a mut HashMap<u32, MappedShm>,
    cid: u32,
) -> Option<&'a MappedShm> {
    let path = ca_context_shm_path(cid);
    let file_len = std::fs::metadata(&path).ok()?.len() as usize;
    if file_len < CA_SHM_HEADER_BYTES + CA_SHM_MIN_SLOT_BYTES {
        return None;
    }
    let needs_remap = readers
        .get(&cid)
        .map(|m| m.len < file_len)
        .unwrap_or(true);
    if needs_remap {
        readers.remove(&cid);
        let file = std::fs::File::open(&path).ok()?;
        let ptr = unsafe {
            mmap(
                std::ptr::null_mut(),
                file_len,
                PROT_READ,
                MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        if ptr.is_null() || ptr == (-1isize as *mut c_void) {
            return None;
        }
        let mapped = MappedShm { ptr: ptr as *mut u8, len: file_len };
        if mapped.header().magic != CA_SHM_MAGIC {
            return None;
        }
        readers.insert(cid, mapped);
    }
    readers.get(&cid)
}

/// Publish every active `CAContext`'s root `CALayer` into its triple-buffered BGRA8 `mmap`
/// shared-memory buffer and atomically advance `active_slot` and `seq` (`Release`).
///
/// Called automatically from `CATransaction::flush()` and `CATransaction::commit()`, on whichever
/// thread that is. One draws at a time: a thread with an older picture must not be done last.
static TURN: Mutex<()> = Mutex::new(());
thread_local! {
    static DRAWS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
pub fn publish_all_ca_contexts() {
    if DRAWS.with(|d| d.replace(true)) {
        // An app's layer that is drawn for this changes others: they are seen to below.
        return;
    }
    const MOST: usize = 4;
    for _ in 0..MOST {
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let before = crate::ca_layers::layer_tree_generation();
        let handlers = publish_in_turn();
        drop(turn);
        for h in handlers {
            obuntu_abi_darwin::work_blocks::run_block(h as *mut c_void);
            obuntu_abi_objc::blocks::block_release(h as *mut c_void);
        }
        if crate::ca_layers::layer_tree_generation() == before {
            break;
        }
    }
    DRAWS.with(|d| d.set(false));
}
/// `OBUNTU_MAC_TRACE_PUBLISH=1`: every frame that is sent and taken, and how many colours it has.
fn trace_frame(what: &str, cid: u32, number: u64, dots: &[u8]) {
    static ON: OnceLock<bool> = OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("OBUNTU_MAC_TRACE_PUBLISH").is_some()) {
        let colours: std::collections::HashSet<&[u8]> = dots.chunks_exact(4).step_by(397).collect();
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() % 1000.0);
        eprintln!("[publish] {at:.3} {:?} {what} cid={cid} n={number} colours={}", std::thread::current().name().unwrap_or("?"), colours.len());
    }
}
/// Draws what changed, and gives the blocks that wait to hear of it.
fn publish_in_turn() -> Vec<usize> {
    let mut handlers = Vec::new();
    let targets: Vec<(u32, usize, usize)> = {
        let Ok(st) = ctx_store().lock() else { return handlers };
        st.contexts
            .values()
            .filter(|c| c.valid && c.layer != 0)
            .map(|c| (c.context_id, c.layer, c.commit_handler))
            .collect()
    };

    // Taken before drawing: a change made meanwhile counts for the next time.
    let generation = crate::ca_layers::layer_tree_generation();
    // What another process draws into a hosted layer changes without telling us.
    let hosts_others = !targets.is_empty() && !hosted_context_ids().is_empty();
    for (cid, root_layer, commit_handler) in targets {
        static PUBLISHED: Mutex<Option<HashMap<u32, (usize, u64)>>> = Mutex::new(None);
        let state = (root_layer, generation);
        let before = PUBLISHED.lock().unwrap().get_or_insert_with(HashMap::new).insert(cid, state);
        if before == Some(state) && !hosts_others && commit_handler == 0 {
            continue;
        }
        // The frame covers everything the tree draws, wherever its layers sit.
        let (extent_w, extent_h, scale) = layer_tree_extent(root_layer as *const c_void);
        let (w, h) = ((extent_w * scale).round() as u32, (extent_h * scale).round() as u32);
        if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
            static LAST: Mutex<Option<String>> = Mutex::new(None);
            let tree = crate::ca_layers::describe_layer_tree(root_layer as *const c_void);
            let mut last = LAST.lock().unwrap();
            if last.as_ref() != Some(&tree) {
                eprintln!("[cacontext] cid={cid} extent {extent_w}x{extent_h}@{scale}\n{tree}");
                *last = Some(tree);
            }
        }
        if w == 0 || h == 0 {
            continue;
        }
        let (w, h) = (w.min(CA_SHM_MAX_W), h.min(CA_SHM_MAX_H));

        let mut cg = CGContext::new(w, h);
        cg.scale_ctm(scale, scale);
        composite_objc_layer(root_layer as *const c_void, &mut cg);

        let stride = (w as usize) * 4;
        let frame_bytes = stride * (h as usize);
        let src_rgba = cg.pixels();
        trace_frame("publishes", cid, generation, src_rgba);

        if let Ok(mut st) = ctx_store().lock() {
            // It may have been invalidated while it was drawn: its file is gone for good then.
            if !st.contexts.values().any(|c| c.valid && c.context_id == cid) {
                continue;
            }
            if let Some(mapped) = ensure_writer_shm(&mut st.writers, cid, frame_bytes) {
                let hdr = mapped.header();
                let slot_bytes = hdr.slot_bytes.load(Ordering::Acquire) as usize;
                let num_slots = (hdr.num_slots.load(Ordering::Acquire) as usize).max(1);
                let cur_slot = hdr.active_slot.load(Ordering::Acquire) as usize;
                let next_slot = (cur_slot + 1) % num_slots;

                if slot_bytes >= frame_bytes {
                    if let Some(dst_bgra) = unsafe { mapped.slot_slice_mut(next_slot, slot_bytes) } {
                        // Convert RGBA8888 -> BGRA8 directly into shared memory (zero extra copy)
                        for y in 0..h as usize {
                            let src_row = y * cg.bytes_per_row;
                            let dst_row = y * stride;
                            for x in 0..w as usize {
                                let sp = src_row + x * 4;
                                let dp = dst_row + x * 4;
                                dst_bgra[dp] = src_rgba[sp + 2];     // B
                                dst_bgra[dp + 1] = src_rgba[sp + 1]; // G
                                dst_bgra[dp + 2] = src_rgba[sp];     // R
                                dst_bgra[dp + 3] = src_rgba[sp + 3]; // A
                            }
                        }
                        hdr.width.store(w, Ordering::Release);
                        hdr.height.store(h, Ordering::Release);
                        hdr.stride.store(stride as u32, Ordering::Release);
                        hdr.scale.store((scale as f32).to_bits(), Ordering::Release);
                        hdr.active_slot.store(next_slot as u32, Ordering::Release);
                        let new_seq = hdr.seq.fetch_add(1, Ordering::Release) + 1;
                        ring(cid);
                        if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() && new_seq <= 5 {
                            eprintln!("[cacontext] published cid={cid} {w}x{h} seq={new_seq}");
                        }
                    }
                }
            }
        }

        // The block of `setFencePort:commitHandler:`.
        if commit_handler > 0x1000 {
            // It is told once.
            let mut st = ctx_store().lock().unwrap_or_else(|e| e.into_inner());
            if let Some(c) = st.contexts.values_mut().find(|c| c.context_id == cid && c.commit_handler == commit_handler) {
                handlers.push(std::mem::take(&mut c.commit_handler));
            }
        }
    }
    handlers
}

/// Blit the latest BGRA8 frame published in `cacontext_<cid>.shm` directly into `dst` at `rect`.
/// Returns `true` if a published frame was composited.
pub fn composite_remote_ca_context(cid: u32, dst: &mut CGContext, rect: CGRect) -> bool {
    if cid == 0 {
        return false;
    }
    let Ok(mut st) = ctx_store().lock() else { return false };
    let Some(mapped) = ensure_reader_shm(&mut st.readers, cid) else {
        return false;
    };
    let hdr = mapped.header();
    let seq = hdr.seq.load(Ordering::Acquire);
    if seq == 0 {
        return false;
    }
    let src_w = hdr.width.load(Ordering::Acquire);
    let src_h = hdr.height.load(Ordering::Acquire);
    let stride = hdr.stride.load(Ordering::Acquire) as usize;
    let slot = hdr.active_slot.load(Ordering::Acquire) as usize;
    let slot_bytes = hdr.slot_bytes.load(Ordering::Acquire) as usize;
    if src_w == 0 || src_h == 0 || stride < (src_w as usize) * 4 {
        return false;
    }
    let Some(bgra) = (unsafe { mapped.slot_slice(slot, slot_bytes) }) else {
        return false;
    };
    if stride.saturating_mul(src_h as usize) > bgra.len() {
        return false;
    }
    trace_frame("takes", cid, seq, &bgra[..stride * src_h as usize]);

    let eff_rect = if rect.size.width > 0.0 && rect.size.height > 0.0 {
        rect
    } else {
        let scale = f32::from_bits(hdr.scale.load(Ordering::Acquire)).max(1.0) as f64;
        CGRect::new(rect.origin.x, rect.origin.y, src_w as f64 / scale, src_h as f64 / scale)
    };
    let (p0x, p0y) = dst.device_matrix().apply(eff_rect.origin.x, eff_rect.origin.y);
    let (p1x, p1y) = dst.device_matrix().apply(eff_rect.origin.x + eff_rect.size.width, eff_rect.origin.y + eff_rect.size.height);
    let x0 = (p0x.min(p1x).floor() as i32).max(0);
    let y0 = (p0y.min(p1y).floor() as i32).max(0);
    let x1 = (p0x.max(p1x).ceil() as i32).min(dst.width as i32);
    let y1 = (p0y.max(p1y).ceil() as i32).min(dst.height as i32);
    if x1 <= x0 || y1 <= y0 {
        return true;
    }

    let dw = (x1 - x0) as usize;
    let dh = (y1 - y0) as usize;
    let one_to_one = dw == src_w as usize && dh == src_h as usize;

    let mut row = vec![0u8; dw * 4];
    for dy in 0..dh {
        let sy = if one_to_one {
            dy
        } else {
            ((dy as u64 * src_h as u64) / dh as u64).min(src_h as u64 - 1) as usize
        };
        let row_off = sy * stride;
        for (dx, to) in row.chunks_exact_mut(4).enumerate() {
            let sx = if one_to_one {
                dx
            } else {
                ((dx as u64 * src_w as u64) / dw as u64).min(src_w as u64 - 1) as usize
            };
            let sp = row_off + sx * 4;
            to.copy_from_slice(&[bgra[sp + 2], bgra[sp + 1], bgra[sp], bgra[sp + 3]]);
        }
        dst.blend_row(x0, y0 + dy as i32, &row);
    }
    true
}

unsafe extern "C" {
    fn utimensat(at: i32, path: *const std::ffi::c_char, times: *const [i64; 4], flags: i32) -> i32;
    fn inotify_init1(flags: i32) -> i32;
    fn inotify_add_watch(fd: i32, path: *const std::ffi::c_char, what: u32) -> i32;
    fn read(fd: i32, to: *mut c_void, n: usize) -> isize;
}
/// Lets whoever shows a context's picture know that there is a new one: the times of its file
/// change, which programs can wait for.
fn ring(cid: u32) {
    const HERE: i32 = -100;
    if let Ok(path) = CString::new(ca_context_shm_path(cid).into_os_string().into_encoded_bytes()) {
        // SAFETY: a path; no times are the time now.
        unsafe { utimensat(HERE, path.as_ptr(), std::ptr::null(), 0) };
    }
}
/// A descriptor that is ready when a context that this process shows may have a new picture.
pub fn new_pictures() -> Option<i32> {
    static BELL: OnceLock<Option<i32>> = OnceLock::new();
    if hosted_context_ids().is_empty() {
        return None;
    }
    *BELL.get_or_init(|| {
        const NONBLOCK_CLOEXEC: i32 = 0o2004000;
        const TIMES: u32 = 4;
        const MADE: u32 = 0x100;
        let folder = CString::new(ca_ipc_runtime_dir().into_os_string().into_encoded_bytes()).ok()?;
        // SAFETY: a path, and a descriptor made here.
        unsafe {
            let fd = inotify_init1(NONBLOCK_CLOEXEC);
            (fd >= 0 && inotify_add_watch(fd, folder.as_ptr(), TIMES | MADE) >= 0).then_some(fd)
        }
    })
}
/// They are looked at now, whatever rang.
fn heard() {
    if let Some(fd) = new_pictures() {
        let mut b = [0u8; 4096];
        // SAFETY: room for what is read; it does not wait.
        while unsafe { read(fd, b.as_mut_ptr().cast(), b.len()) } > 0 {}
    }
}

/// Returns `true` if any `CALayerHost` in this process observes a newer `seq` in its remote
/// `cacontext_<cid>.shm` since the previous poll — used by `app_run` to trigger repaints.
pub fn any_remote_ca_context_updated() -> bool {
    let cids = hosted_context_ids();
    if cids.is_empty() {
        return false;
    }
    heard();
    let Ok(mut st) = ctx_store().lock() else { return false };
    let mut updated = false;
    for cid in cids {
        let seq = {
            let Some(mapped) = ensure_reader_shm(&mut st.readers, cid) else {
                continue;
            };
            mapped.header().seq.load(Ordering::Acquire)
        };
        if seq > 0 && st.last_polled_seq.get(&cid).copied() != Some(seq) {
            st.last_polled_seq.insert(cid, seq);
            updated = true;
        }
    }
    updated
}

pub fn ca_context_state_snapshot(obj: *const c_void) -> Option<CAContextState> {
    ctx_store().lock().unwrap().contexts.get(&(obj as usize)).cloned()
}

// --- CAContext Objective-C Methods ---

fn create_ca_context_instance(cls: *mut c_void, options: usize) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    if !inst.is_null() {
        let cid = alloc_unique_context_id();
        if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
            eprintln!("[cacontext] created cid={cid} ptr={inst:?}");
        }
        ctx_store().lock().unwrap().contexts.insert(
            inst as usize,
            CAContextState {
                context_id: cid,
                layer: 0,
                color_space: 0,
                level: 0.0,
                fence_port: 0,
                fence_count: 0,
                commit_handler: 0,
                commit_priority: 0,
                options,
                slots: HashMap::new(),
                valid: true,
            },
        );
    }
    inst
}

extern "C-unwind" fn ca_ctx_create_with_cgs(
    cls: *mut c_void,
    _: *const c_char,
    _conn: usize,
    opts: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    create_ca_context_instance(cls, opts)
}

extern "C-unwind" fn ca_ctx_remote_or_local(
    cls: *mut c_void,
    _: *const c_char,
    opts: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    create_ca_context_instance(cls, opts)
}

extern "C-unwind" fn ca_ctx_all_contexts(
    _: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let arr = cf_array_create_mutable(
        std::ptr::null(),
        0,
        &K_CF_TYPE_ARRAY_CALLBACKS as *const _ as *const c_void,
    );
    if let Ok(st) = ctx_store().lock() {
        for (&ptr, c) in &st.contexts {
            if c.valid {
                cf_array_append_value(arr, ptr as *const c_void);
            }
        }
    }
    arr
}

extern "C-unwind" fn ca_ctx_context_id(
    obj: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    ctx_store()
        .lock()
        .unwrap()
        .contexts
        .get(&(obj as usize))
        .map(|c| c.context_id as usize)
        .unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn ca_ctx_layer(
    obj: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    ctx_store()
        .lock()
        .unwrap()
        .contexts
        .get(&(obj as usize))
        .map(|c| c.layer)
        .unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn ca_ctx_set_layer(
    obj: *mut c_void,
    _: *const c_char,
    layer: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    if layer >= 0x1000 {
        objc_retain(layer as *mut c_void);
    }
    let (cid, old_layer) = {
        let mut st = ctx_store().lock().unwrap();
        if let Some(c) = st.contexts.get_mut(&(obj as usize)) {
            let old = c.layer;
            c.layer = layer;
            (c.context_id, old)
        } else {
            (0, 0)
        }
    };
    if old_layer >= 0x1000 {
        objc_release(old_layer as *mut c_void);
    }
    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
        eprintln!("[cacontext] setLayer cid={cid} ctx={obj:?} layer=0x{layer:x}");
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn ca_ctx_invalidate(
    obj: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    // What another thread is drawing now is done first, and not written once this is gone.
    let _turn = (!DRAWS.with(|d| d.get())).then(|| TURN.lock().unwrap_or_else(|e| e.into_inner()));
    let cid_opt = {
        let mut st = ctx_store().lock().unwrap();
        let cid = st.contexts.get_mut(&(obj as usize)).map(|c| {
            c.valid = false;
            c.layer = 0;
            c.context_id
        });
        if let Some(c) = cid {
            st.writers.remove(&c);
            st.readers.remove(&c);
            st.last_polled_seq.remove(&c);
        }
        cid
    };
    if let Some(cid) = cid_opt {
        let _ = std::fs::remove_file(ca_context_shm_path(cid));
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn ca_ctx_set_fence_port_1(
    obj: *mut c_void,
    _: *const c_char,
    port: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    if let Some(c) = ctx_store().lock().unwrap().contexts.get_mut(&(obj as usize)) {
        c.fence_port = port as u32;
    }
    if crate::ca_animation::CATransaction::depth() == 0 {
        publish_all_ca_contexts();
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn ca_ctx_create_slot(
    obj: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let slot_id = NEXT_SLOT_ID.fetch_add(1, Ordering::Relaxed).max(1);
    if let Some(c) = ctx_store().lock().unwrap().contexts.get_mut(&(obj as usize)) {
        c.slots.insert(slot_id, 0);
    }
    slot_id as usize as *mut c_void
}

extern "C-unwind" fn ca_ctx_delete_slot(
    obj: *mut c_void,
    _: *const c_char,
    slot_id: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    if let Some(c) = ctx_store().lock().unwrap().contexts.get_mut(&(obj as usize)) {
        c.slots.remove(&(slot_id as u32));
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn ca_ctx_set_object_for_slot(
    obj: *mut c_void,
    _: *const c_char,
    object: usize,
    slot_id: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    if let Some(c) = ctx_store().lock().unwrap().contexts.get_mut(&(obj as usize)) {
        c.slots.insert(slot_id as u32, object);
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn ca_ctx_options(
    obj: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    ctx_store()
        .lock()
        .unwrap()
        .contexts
        .get(&(obj as usize))
        .map(|c| c.options)
        .unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn ca_ctx_valid(
    obj: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let v = ctx_store()
        .lock()
        .unwrap()
        .contexts
        .get(&(obj as usize))
        .map(|c| c.valid)
        .unwrap_or(false);
    usize::from(v) as *mut c_void
}

extern "C-unwind" fn ca_ctx_set_fence_port(
    obj: *mut c_void,
    _: *const c_char,
    port: usize,
    handler: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let kept = if handler > 0x1000 { obuntu_abi_objc::blocks::block_copy(handler as *const c_void) as usize } else { 0 };
    let old = {
        let mut st = ctx_store().lock().unwrap_or_else(|e| e.into_inner());
        match st.contexts.get_mut(&(obj as usize)) {
            Some(c) => {
                c.fence_port = port as u32;
                std::mem::replace(&mut c.commit_handler, kept)
            }
            None => kept,
        }
    };
    if old != 0 {
        obuntu_abi_objc::blocks::block_release(old as *mut c_void);
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn ca_ctx_set_fence_count(
    obj: *mut c_void,
    _: *const c_char,
    port: usize,
    count: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    if let Some(c) = ctx_store().lock().unwrap().contexts.get_mut(&(obj as usize)) {
        c.fence_port = port as u32;
        c.fence_count = count as u32;
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn ca_ctx_order_noop(
    _: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    std::ptr::null_mut()
}

extern "C-unwind" fn ca_ctx_commit_priority(
    obj: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    ctx_store()
        .lock()
        .unwrap()
        .contexts
        .get(&(obj as usize))
        .map(|c| c.commit_priority as usize)
        .unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn ca_ctx_set_commit_priority(
    obj: *mut c_void,
    _: *const c_char,
    prio: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    if let Some(c) = ctx_store().lock().unwrap().contexts.get_mut(&(obj as usize)) {
        c.commit_priority = prio as u32;
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn ca_ctx_create_fence_port(
    _: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let task = obuntu_abi_darwin::mach_ipc::mach_task_self();
    let mut port: u32 = 0;
    if obuntu_abi_darwin::mach_ipc::mach_port_allocate(task, 1 /* RECEIVE */, &mut port) == 0 && port != 0 {
        let _ = obuntu_abi_darwin::mach_ipc::mach_port_insert_right(task, port, port, 20 /* MAKE_SEND */);
        return port as usize as *mut c_void;
    }
    NEXT_FENCE_PORT.fetch_add(1, Ordering::Relaxed) as usize as *mut c_void
}

extern "C-unwind" fn ca_ctx_color_space(
    obj: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    ctx_store()
        .lock()
        .unwrap()
        .contexts
        .get(&(obj as usize))
        .map(|c| c.color_space)
        .unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn ca_ctx_set_color_space(
    obj: *mut c_void,
    _: *const c_char,
    cs: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    if let Some(c) = ctx_store().lock().unwrap().contexts.get_mut(&(obj as usize)) {
        c.color_space = cs;
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn ca_ctx_level(obj: *mut c_void, _: *const c_char) -> f32 {
    let lvl = ctx_store()
        .lock()
        .unwrap()
        .contexts
        .get(&(obj as usize))
        .map(|c| c.level)
        .unwrap_or(0.0);
    lvl
}

extern "C-unwind" fn ca_ctx_set_level(
    obj: *mut c_void,
    _: *const c_char,
    v: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let lvl = obuntu_abi_objc::dispatch::msg_f32(0, v);
    if let Some(c) = ctx_store().lock().unwrap().contexts.get_mut(&(obj as usize)) {
        c.level = if lvl.is_finite() { lvl } else { 0.0 };
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn ca_ctx_dealloc(
    obj: *mut c_void,
    sel: *const c_char,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
) -> *mut c_void {
    ca_ctx_invalidate(obj, sel, a0, a1, a2, a3);
    ctx_store().lock().unwrap().contexts.remove(&(obj as usize));
    std::ptr::null_mut()
}

// --- CALayerHost Objective-C Methods ---

extern "C-unwind" fn layer_host_context_id(
    obj: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    layer_state_snapshot(obj)
        .map(|l| l.context_id as usize)
        .unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn layer_host_set_context_id(
    obj: *mut c_void,
    _: *const c_char,
    cid: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
        eprintln!("[calayerhost] setContextId cid={} host={obj:?}", cid as u32);
    }
    set_layer_host_context_id(obj, cid as u32);
    std::ptr::null_mut()
}

extern "C-unwind" fn layer_host_preserves_flip(
    obj: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    usize::from(layer_state_snapshot(obj).map(|l| l.preserves_flip).unwrap_or(false)) as *mut c_void
}

extern "C-unwind" fn layer_host_set_preserves_flip(
    obj: *mut c_void,
    _: *const c_char,
    v: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    set_layer_host_preserves_flip(obj, (v & 0xff) != 0);
    std::ptr::null_mut()
}

extern "C-unwind" fn layer_host_renders_async(
    obj: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    usize::from(
        layer_state_snapshot(obj)
            .map(|l| l.renders_asynchronously)
            .unwrap_or(false),
    ) as *mut c_void
}

extern "C-unwind" fn layer_host_set_renders_async(
    obj: *mut c_void,
    _: *const c_char,
    v: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    set_layer_host_renders_async(obj, (v & 0xff) != 0);
    std::ptr::null_mut()
}

// --- Class Registration & kCAContext* Constants ---

struct CaContextConstGlobals {
    slots: Vec<(&'static str, Box<usize>)>,
}

static CA_CONTEXT_CONSTS: OnceLock<CaContextConstGlobals> = OnceLock::new();

fn ca_context_consts() -> &'static CaContextConstGlobals {
    CA_CONTEXT_CONSTS.get_or_init(|| {
        let pairs: &[(&'static str, &'static str)] = &[
            ("_kCAContextCGSConnection", "kCAContextCGSConnection"),
            ("_kCAContextDisplayName", "kCAContextDisplayName"),
            ("_kCAContextIgnoresHitTest", "kCAContextIgnoresHitTest"),
            ("_kCAContextClientPortNumber", "kCAContextClientPortNumber"),
            ("_kCAContextEnablePixelFormat", "kCAContextEnablePixelFormat"),
            ("_kCAContextCIFilterBehavior", "kCAContextCIFilterBehavior"),
            ("_kCAContextDisplayId", "kCAContextDisplayId"),
            ("_kCAContextFenceOnResize", "kCAContextFenceOnResize"),
            ("_kCAContextSecure", "kCAContextSecure"),
        ];
        let slots = pairs
            .iter()
            .map(|&(sym, val)| {
                let cs = CString::new(val).unwrap();
                let s = cf_string_create_with_cstr(std::ptr::null(), cs.as_ptr(), 0x0800_0100);
                (sym, Box::new(s as usize))
            })
            .collect();
        CaContextConstGlobals { slots }
    })
}

pub fn init_ca_context_classes() -> (*const ObjcClass, *const ObjcClass) {
    let &(ctx_addr, host_addr) = CA_CTX_CLASSES.get_or_init(|| {
        let qc = crate::ca_layers::init_quartzcore_classes();
        let ns_obj = objc_getClass(b"NSObject\0".as_ptr() as *const c_char);

        let ctx_name = CString::new("CAContext").unwrap();
        let existing_ctx = objc_getClass(ctx_name.as_ptr());
        let ca_ctx_cls = if !existing_ctx.is_null() {
            existing_ctx
        } else {
            let c = objc_allocateClassPair(ns_obj, ctx_name.as_ptr(), 0);
            for &(sel, imp, types) in &[
                ("contextWithCGSConnection:options:", ca_ctx_create_with_cgs as *const c_void, b"@@:I@\0".as_ptr()),
                ("remoteContextWithOptions:", ca_ctx_remote_or_local as *const c_void, b"@@:@\0".as_ptr()),
                ("localContextWithOptions:", ca_ctx_remote_or_local as *const c_void, b"@@:@\0".as_ptr()),
                ("allContexts", ca_ctx_all_contexts as *const c_void, b"@@:\0".as_ptr()),
            ] {
                class_add_class_method_with_types(c, intern_sel(sel), imp, types as *const c_char);
            }
            for &(sel, imp, types) in &[
                ("contextId", ca_ctx_context_id as *const c_void, b"I@:\0".as_ptr()),
                ("layer", ca_ctx_layer as *const c_void, b"@@:\0".as_ptr()),
                ("setLayer:", ca_ctx_set_layer as *const c_void, b"v@:@\0".as_ptr()),
                ("invalidate", ca_ctx_invalidate as *const c_void, b"v@:\0".as_ptr()),
                ("orderAbove:", ca_ctx_order_noop as *const c_void, b"v@:I\0".as_ptr()),
                ("orderBelow:", ca_ctx_order_noop as *const c_void, b"v@:I\0".as_ptr()),
                ("setFencePort:", ca_ctx_set_fence_port_1 as *const c_void, b"v@:I\0".as_ptr()),
                ("setFencePort:commitHandler:", ca_ctx_set_fence_port as *const c_void, b"v@:I@?\0".as_ptr()),
                ("setFence:count:", ca_ctx_set_fence_count as *const c_void, b"v@:II\0".as_ptr()),
                ("createFencePort", ca_ctx_create_fence_port as *const c_void, b"I@:\0".as_ptr()),
                ("createSlot", ca_ctx_create_slot as *const c_void, b"I@:\0".as_ptr()),
                ("deleteSlot:", ca_ctx_delete_slot as *const c_void, b"v@:I\0".as_ptr()),
                ("setObject:forSlot:", ca_ctx_set_object_for_slot as *const c_void, b"v@:@I\0".as_ptr()),
                ("options", ca_ctx_options as *const c_void, b"@@:\0".as_ptr()),
                ("valid", ca_ctx_valid as *const c_void, b"B@:\0".as_ptr()),
                ("isValid", ca_ctx_valid as *const c_void, b"B@:\0".as_ptr()),
                ("colorSpace", ca_ctx_color_space as *const c_void, b"^{CGColorSpace=}@:\0".as_ptr()),
                ("setColorSpace:", ca_ctx_set_color_space as *const c_void, b"v@:^{CGColorSpace=}\0".as_ptr()),
                ("level", ca_ctx_level as *const c_void, b"f@:\0".as_ptr()),
                ("setLevel:", ca_ctx_set_level as *const c_void, b"v@:f\0".as_ptr()),
                ("commitPriority", ca_ctx_commit_priority as *const c_void, b"I@:\0".as_ptr()),
                ("setCommitPriority:", ca_ctx_set_commit_priority as *const c_void, b"v@:I\0".as_ptr()),
                ("dealloc", ca_ctx_dealloc as *const c_void, b"v@:\0".as_ptr()),
            ] {
                class_addMethod(c, intern_sel(sel), imp, types as *const c_char);
            }
            for &(pname, pattrs) in &[
                ("contextId", "TI,R"),
                ("layer", "T@\"CALayer\",&"),
                ("colorSpace", "T^{CGColorSpace=}"),
                ("level", "Tf"),
                ("options", "T@\"NSDictionary\",R"),
                ("valid", "TB,R"),
            ] {
                obuntu_abi_objc::ivar::add_property(c, pname.into(), pattrs.into());
            }
            objc_registerClassPair(c);
            c as *const ObjcClass
        };

        let host_name = CString::new("CALayerHost").unwrap();
        let existing_host = objc_getClass(host_name.as_ptr());
        let ca_host_cls = if !existing_host.is_null() {
            existing_host
        } else {
            let c = objc_allocateClassPair(qc.ca_layer, host_name.as_ptr(), 0);
            for &(sel, imp, types) in &[
                ("contextId", layer_host_context_id as *const c_void, b"I@:\0".as_ptr()),
                ("setContextId:", layer_host_set_context_id as *const c_void, b"v@:I\0".as_ptr()),
                ("preservesFlip", layer_host_preserves_flip as *const c_void, b"B@:\0".as_ptr()),
                ("setPreservesFlip:", layer_host_set_preserves_flip as *const c_void, b"v@:B\0".as_ptr()),
                ("rendersAsynchronously", layer_host_renders_async as *const c_void, b"B@:\0".as_ptr()),
                ("setRendersAsynchronously:", layer_host_set_renders_async as *const c_void, b"v@:B\0".as_ptr()),
            ] {
                class_addMethod(c, intern_sel(sel), imp, types as *const c_char);
            }
            for &(pname, pattrs) in &[
                ("contextId", "TI"),
                ("preservesFlip", "TB"),
                ("rendersAsynchronously", "TB"),
            ] {
                obuntu_abi_objc::ivar::add_property(c, pname.into(), pattrs.into());
            }
            objc_registerClassPair(c);
            c as *const ObjcClass
        };

        obuntu_abi_darwin::runloop::register_before_waiting_hook(publish_all_ca_contexts);
        (ca_ctx_cls as usize, ca_host_cls as usize)
    });
    (ctx_addr as *const ObjcClass, host_addr as *const ObjcClass)
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let (ca_ctx, ca_host) = init_ca_context_classes();
    syms.insert("_OBJC_CLASS_$_CAContext", ca_ctx as usize);
    syms.insert("_OBJC_METACLASS_$_CAContext", object_getClass(ca_ctx as *const c_void) as usize);
    syms.insert("_OBJC_CLASS_$_CALayerHost", ca_host as usize);
    syms.insert("_OBJC_METACLASS_$_CALayerHost", object_getClass(ca_host as *const c_void) as usize);
    for (sym, slot) in &ca_context_consts().slots {
        syms.insert(*sym, (slot.as_ref() as *const usize) as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ca_animation::CATransaction;
    use crate::cg_color_create_generic_rgb;
    use crate::cg_color_release;
    use obuntu_abi_objc::runtime::{objc_msgSend, objc_release};

    /// What is shown last is what the layer has last, whichever threads publish.
    #[test]
    fn an_older_picture_never_takes_the_place_of_a_newer_one() {
        let qc = crate::ca_layers::init_quartzcore_classes();
        let (cls, _) = init_ca_context_classes();
        let layer = objc_msgSend(qc.ca_layer as *mut c_void, intern_sel("new"), 0, 0, 0, 0) as usize;
        crate::ca_layers::change(layer, |l| l.bounds = CGRect::new(0.0, 0.0, 400.0, 400.0));
        let ctx = create_ca_context_instance(cls as *mut c_void, 0) as usize;
        ca_ctx_set_layer(ctx as *mut c_void, std::ptr::null(), layer, 0, 0, 0);
        let cid = ca_context_state_snapshot(ctx as *const c_void).unwrap().context_id;
        const WHITE: u32 = u32::MAX;
        for round in 0..60 {
            std::thread::scope(|t| {
                for k in 0..3u32 {
                    t.spawn(move || {
                        for i in 0..3u32 {
                            let shade = (round * 9 + k * 3 + i) as u8;
                            let s = make_test_iosurface(400, 400, u32::from_be_bytes(*b"BGRA"), &[[shade, shade, shade, 255]; 160_000].concat());
                            objc_msgSend(layer as *mut c_void, intern_sel("setContents:"), s as usize, 0, 0, 0);
                            objc_release(s);
                            publish_all_ca_contexts();
                        }
                    });
                }
            });
            let of = |f: &dyn Fn(&mut CGContext)| {
                let mut c = CGContext::new(400, 400);
                f(&mut c);
                u32::from_ne_bytes(c.pixels()[..4].try_into().unwrap())
            };
            let has = of(&|c| composite_objc_layer(layer as *const c_void, c));
            let shows = of(&|c| assert!(composite_remote_ca_context(cid, c, CGRect::new(0.0, 0.0, 400.0, 400.0))));
            assert_ne!(has, WHITE);
            assert_eq!(shows, has, "round {round}");
        }
        ca_ctx_invalidate(ctx as *mut c_void, std::ptr::null(), 0, 0, 0, 0);
    }

    fn make_test_iosurface(width: u32, height: u32, format: u32, bytes: &[u8]) -> *mut c_void {
        use obuntu_bridge_surface::surface;
        let s = surface::new(surface::Wanted { width, height, format, element: 4, ..Default::default() });
        surface::of(s).unwrap().bytes_mut(0).copy_from_slice(bytes);
        s
    }

    #[test]
    fn cacontext_publish_mmap_and_calayerhost_composite_exact_pixel_match() {
        let _publish = crate::ca_animation::PUBLISH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        for req in [
            "_OBJC_CLASS_$_CAContext",
            "_OBJC_METACLASS_$_CAContext",
            "_OBJC_CLASS_$_CALayerHost",
            "_OBJC_METACLASS_$_CALayerHost",
            "_CGSDefaultConnection",
            "_CGSDefaultConnectionForThread",
            "_CGSMainConnectionID",
            "_kCAContextCGSConnection",
            "_kCAContextDisplayName",
            "_kCAContextIgnoresHitTest",
            "_kCAContextClientPortNumber",
            "_kCAContextEnablePixelFormat",
            "_kCAContextCIFilterBehavior",
            "_kCAContextDisplayId",
            "_kCAContextFenceOnResize",
            "_kCAContextSecure",
        ] {
            assert!(syms.contains_key(req), "missing CAContext/CGS symbol {req}");
        }
        let cgs_thread: extern "C" fn() -> u32 =
            unsafe { std::mem::transmute(syms["_CGSDefaultConnectionForThread"]) };
        let cgs_default: extern "C" fn() -> u32 =
            unsafe { std::mem::transmute(syms["_CGSDefaultConnection"]) };
        assert_eq!(cgs_thread(), 1);
        assert_eq!(cgs_default(), 1);

        let (ca_ctx_cls, ca_host_cls) = init_ca_context_classes();
        let qc = crate::ca_layers::init_quartzcore_classes();

        // 1. Producer side (GPU child process): create CAContext + root CALayer with IOSurface + sublayer
        let remote_ctx = objc_msgSend(
            ca_ctx_cls as *mut c_void,
            intern_sel("remoteContextWithOptions:"),
            0, 0, 0, 0,
        );
        assert!(!remote_ctx.is_null());
        let cid = objc_msgSend(remote_ctx, intern_sel("contextId"), 0, 0, 0, 0) as u32;
        assert!(cid != 0, "CAContext must assign non-zero contextId");
        let fence = objc_msgSend(remote_ctx, intern_sel("createFencePort"), 0, 0, 0, 0) as u32;
        assert!(fence != 0);

        // Build a 32x24 BGRA8 IOSurface filled with exact pixel RGB=(40, 180, 230), A=255
        let (w, h) = (32u32, 24u32);
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        for px in bgra.chunks_exact_mut(4) {
            px.copy_from_slice(&[230, 180, 40, 255]); // BGRA
        }
        let surf = make_test_iosurface(w, h, u32::from_be_bytes(*b"BGRA"), &bgra);

        let root_layer = objc_msgSend(qc.ca_layer as *mut c_void, intern_sel("layer"), 0, 0, 0, 0);
        objc_msgSend(
            root_layer,
            intern_sel("setFrame:"),
            0.0f64.to_bits() as usize,
            0.0f64.to_bits() as usize,
            (w as f64).to_bits() as usize,
            (h as f64).to_bits() as usize,
        );
        objc_msgSend(
            root_layer,
            intern_sel("setContents:"),
            surf as usize,
            0, 0, 0,
        );

        // Add a bright red sublayer at (4, 4, 8, 8), counted from the top as browsers do
        objc_msgSend(root_layer, intern_sel("setGeometryFlipped:"), 1, 0, 0, 0);
        let sub = objc_msgSend(qc.ca_layer as *mut c_void, intern_sel("layer"), 0, 0, 0, 0);
        let red = cg_color_create_generic_rgb(1.0, 0.0, 0.0, 1.0);
        objc_msgSend(
            sub,
            intern_sel("setFrame:"),
            4.0f64.to_bits() as usize,
            4.0f64.to_bits() as usize,
            8.0f64.to_bits() as usize,
            8.0f64.to_bits() as usize,
        );
        objc_msgSend(sub, intern_sel("setBackgroundColor:"), red as usize, 0, 0, 0);
        objc_msgSend(root_layer, intern_sel("addSublayer:"), sub as usize, 0, 0, 0);

        objc_msgSend(remote_ctx, intern_sel("setLayer:"), root_layer as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(remote_ctx, intern_sel("layer"), 0, 0, 0, 0), root_layer);

        // 2. Host side (browser window): attach CALayerHost with matching contextId
        let host_layer = objc_msgSend(ca_host_cls as *mut c_void, intern_sel("layer"), 0, 0, 0, 0);
        objc_msgSend(
            host_layer,
            intern_sel("setFrame:"),
            0.0f64.to_bits() as usize,
            0.0f64.to_bits() as usize,
            (w as f64).to_bits() as usize,
            (h as f64).to_bits() as usize,
        );
        objc_msgSend(host_layer, intern_sel("setContextId:"), cid as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(host_layer, intern_sel("contextId"), 0, 0, 0, 0) as u32, cid);
        objc_msgSend(host_layer, intern_sel("setPreservesFlip:"), 1, 0, 0, 0);
        assert_eq!(objc_msgSend(host_layer, intern_sel("preservesFlip"), 0, 0, 0, 0) as usize, 1);

        assert!(!any_remote_ca_context_updated(), "no frame published yet");

        // 3. Flush CATransaction -> publishes CAContext into cacontext_<cid>.shm via mmap
        CATransaction::begin();
        CATransaction::commit();

        assert!(ca_context_shm_path(cid).exists(), "shm file must be created on publish");
        assert!(any_remote_ca_context_updated(), "host must detect newly published frame");
        assert!(!any_remote_ca_context_updated(), "second poll without new publish returns false");

        // 4. Composite CALayerHost into destination CGContext -> exact pixel match!
        let mut dst = CGContext::new(w, h);
        composite_objc_layer(host_layer, &mut dst);
        let px = dst.pixels();
        // Background pixel (0, 0) from IOSurface BGRA(230, 180, 40, 255) -> RGBA(40, 180, 230, 255)
        assert_eq!(&px[0..4], &[40, 180, 230, 255], "IOSurface pixel must round-trip exactly");
        // Sublayer pixel (6, 6) from red sublayer -> RGBA(255, 0, 0, 255)
        let red_off = (6 * (w as usize) + 6) * 4;
        assert_eq!(&px[red_off..red_off + 4], &[255, 0, 0, 255], "sublayer pixel must round-trip exactly");

        // Cleanup
        objc_msgSend(remote_ctx, intern_sel("invalidate"), 0, 0, 0, 0);
        assert!(!ca_context_shm_path(cid).exists(), "invalidate must clean up shm file");
        objc_release(host_layer);
        objc_release(sub);
        objc_release(root_layer);
        objc_release(remote_ctx);
        cg_color_release(red);
    }

    #[test]
    fn calayer_geometry_autoresizing_and_hidpi_cacontext_selectors_work() {
        let _publish = crate::ca_animation::PUBLISH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        use crate::types::{CGPoint, CGSize};
        use obuntu_abi_objc::runtime::{class_getMethodImplementation, object_getClass};

        let (ca_ctx_cls, ca_host_cls) = init_ca_context_classes();
        let qc = crate::ca_layers::init_quartzcore_classes();

        // 1. CALayer geometryFlipped, autoresizingMask, contentsScale, anchorPoint
        let parent = objc_msgSend(qc.ca_layer as *mut c_void, intern_sel("layer"), 0, 0, 0, 0);
        let child = objc_msgSend(ca_host_cls as *mut c_void, intern_sel("layer"), 0, 0, 0, 0);

        objc_msgSend(parent, intern_sel("setGeometryFlipped:"), 1, 0, 0, 0);
        assert_eq!(objc_msgSend(parent, intern_sel("isGeometryFlipped"), 0, 0, 0, 0) as usize, 1);
        assert_eq!(objc_msgSend(parent, intern_sel("geometryFlipped"), 0, 0, 0, 0) as usize, 1);

        objc_msgSend(parent, intern_sel("setContentsScale:"), 2.0f64.to_bits() as usize, 0, 0, 0);
        let scale_imp = class_getMethodImplementation(object_getClass(parent), intern_sel("contentsScale"));
        let scale_fn: extern "C-unwind" fn(*mut c_void, *const c_char) -> f64 = unsafe { std::mem::transmute(scale_imp) };
        assert!((scale_fn(parent, intern_sel("contentsScale")) - 2.0).abs() < 1e-9);

        objc_msgSend(
            parent,
            intern_sel("setAnchorPoint:"),
            0.25f64.to_bits() as usize,
            0.75f64.to_bits() as usize,
            0, 0,
        );
        let ap_imp = class_getMethodImplementation(object_getClass(parent), intern_sel("anchorPoint"));
        let ap_fn: extern "C-unwind" fn(*mut c_void, *const c_char) -> CGPoint = unsafe { std::mem::transmute(ap_imp) };
        assert_eq!(ap_fn(parent, intern_sel("anchorPoint")), CGPoint { x: 0.25, y: 0.75 });

        // Autoresizing: kCALayerWidthSizable (2) | kCALayerHeightSizable (16) = 18
        objc_msgSend(child, intern_sel("setAutoresizingMask:"), 18, 0, 0, 0);
        assert_eq!(objc_msgSend(child, intern_sel("autoresizingMask"), 0, 0, 0, 0) as u32, 18);
        objc_msgSend(child, intern_sel("setRendersAsynchronously:"), 1, 0, 0, 0);
        assert_eq!(objc_msgSend(child, intern_sel("rendersAsynchronously"), 0, 0, 0, 0) as usize, 1);
        objc_msgSend(parent, intern_sel("addSublayer:"), child as usize, 0, 0, 0);

        // Resizing parent via setFrame: and setBounds: resizes child automatically
        objc_msgSend(
            parent,
            intern_sel("setFrame:"),
            0.0f64.to_bits() as usize,
            0.0f64.to_bits() as usize,
            320.0f64.to_bits() as usize,
            200.0f64.to_bits() as usize,
        );
        assert_eq!(layer_state_snapshot(child).unwrap().bounds.size, CGSize { width: 320.0, height: 200.0 });
        objc_msgSend(
            parent,
            intern_sel("setBounds:"),
            0.0f64.to_bits() as usize,
            0.0f64.to_bits() as usize,
            400.0f64.to_bits() as usize,
            260.0f64.to_bits() as usize,
        );
        assert_eq!(layer_state_snapshot(child).unwrap().bounds.size, CGSize { width: 400.0, height: 260.0 });

        // 2. CAContext extended selectors + HiDPI (2x) IOSurface publish via CATransaction::flush
        let ctx = objc_msgSend(ca_ctx_cls as *mut c_void, intern_sel("remoteContextWithOptions:"), 0, 0, 0, 0);
        let cid = objc_msgSend(ctx, intern_sel("contextId"), 0, 0, 0, 0) as u32;
        objc_msgSend(ctx, intern_sel("orderAbove:"), 0, 0, 0, 0);
        objc_msgSend(ctx, intern_sel("orderBelow:"), 0, 0, 0, 0);
        objc_msgSend(ctx, intern_sel("setFence:count:"), 42, 3, 0, 0);
        objc_msgSend(ctx, intern_sel("setCommitPriority:"), 7, 0, 0, 0);
        assert_eq!(objc_msgSend(ctx, intern_sel("valid"), 0, 0, 0, 0) as usize, 1);
        let slot_id = objc_msgSend(ctx, intern_sel("createSlot"), 0, 0, 0, 0) as u32;
        assert!(slot_id != 0);
        objc_msgSend(ctx, intern_sel("setObject:forSlot:"), 0x1234, slot_id as usize, 0, 0);
        assert_eq!(ca_context_state_snapshot(ctx).unwrap().slots.get(&slot_id), Some(&0x1234));
        objc_msgSend(ctx, intern_sel("deleteSlot:"), slot_id as usize, 0, 0, 0);
        assert!(!ca_context_state_snapshot(ctx).unwrap().slots.contains_key(&slot_id));
        let snap = ca_context_state_snapshot(ctx).unwrap();
        assert_eq!(snap.fence_port, 42);
        assert_eq!(snap.fence_count, 3);
        assert_eq!(snap.commit_priority, 7);

        let (pw, ph) = (64u32, 48u32);
        let mut rgba = vec![0u8; (pw * ph * 4) as usize];
        for px in rgba.chunks_exact_mut(4) {
            px.copy_from_slice(&[12, 200, 99, 255]); // RGBA
        }
        let surf = make_test_iosurface(pw, ph, u32::from_be_bytes(*b"RGBA"), &rgba);

        let hidpi_root = objc_msgSend(qc.ca_layer as *mut c_void, intern_sel("layer"), 0, 0, 0, 0);
        objc_msgSend(hidpi_root, intern_sel("setContentsScale:"), 2.0f64.to_bits() as usize, 0, 0, 0);
        objc_msgSend(
            hidpi_root,
            intern_sel("setFrame:"),
            0.0f64.to_bits() as usize,
            0.0f64.to_bits() as usize,
            32.0f64.to_bits() as usize,
            24.0f64.to_bits() as usize,
        );
        objc_msgSend(hidpi_root, intern_sel("setContents:"), surf as usize, 0, 0, 0);
        objc_msgSend(ctx, intern_sel("setLayer:"), hidpi_root as usize, 0, 0, 0);
        // 1-arg setFencePort: outside CATransaction publishes immediately!
        objc_msgSend(ctx, intern_sel("setFencePort:"), 99, 0, 0, 0);
        assert_eq!(ca_context_state_snapshot(ctx).unwrap().fence_port, 99);
        assert!(ca_context_shm_path(cid).exists());

        CATransaction::flush();

        objc_msgSend(child, intern_sel("setContextId:"), cid as usize, 0, 0, 0);
        objc_msgSend(
            child,
            intern_sel("setFrame:"),
            0.0f64.to_bits() as usize,
            0.0f64.to_bits() as usize,
            (pw as f64).to_bits() as usize,
            (ph as f64).to_bits() as usize,
        );
        let mut dst = CGContext::new(pw, ph);
        composite_objc_layer(child, &mut dst);
        let br_off = ((ph as usize - 1) * (pw as usize) + (pw as usize - 1)) * 4;
        assert_eq!(
            &dst.pixels()[br_off..br_off + 4],
            &[12, 200, 99, 255],
            "HiDPI 2x IOSurface bottom-right corner must fill entire physical buffer"
        );

        objc_msgSend(ctx, intern_sel("invalidate"), 0, 0, 0, 0);
        assert_eq!(objc_msgSend(ctx, intern_sel("valid"), 0, 0, 0, 0) as usize, 0);
        objc_release(hidpi_root);
        objc_release(child);
        objc_release(parent);
        objc_release(ctx);
    }
}
