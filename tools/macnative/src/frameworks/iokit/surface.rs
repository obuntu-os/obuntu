//! IOSurface backed by a memfd so a later Vulkan path can import the same memory.
//!
//! The file descriptor stays open for the life of the surface. Lock/unlock update a
//! seed; the base address is the shared mapping and remains valid until the last
//! CFRelease. Plane 0 is the whole buffer.

use crate::frameworks::corefoundation::cf::bridge;
use crate::frameworks::corefoundation::cf::sec_bridge as cf;
use crate::frameworks::corefoundation::cf::external::{self, ExtObj, VTable, TID_IOSURFACE};
use crate::frameworks::corefoundation::cf::CFTypeRef;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;

extern "C" {
    fn memfd_create(name: *const i8, flags: u32) -> i32;
    fn ftruncate(fd: i32, len: i64) -> i32;
    fn mmap(addr: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> i32;
    fn close(fd: i32) -> i32;
    fn pread(fd: i32, buf: *mut c_void, count: usize, off: i64) -> isize;
    fn pwrite(fd: i32, buf: *const c_void, count: usize, off: i64) -> isize;
}

const MFD_CLOEXEC: u32 = 1;
const PROT_RW: i32 = 3;
const MAP_SHARED: i32 = 1;
const MAX_PLANES: usize = 4;
const META_SIZE: usize = 256;
const SEED_OFF_IN_META: usize = 56;
/// How many times the surface is marked in use, over all processes that have it.
const USE_OFF_IN_META: usize = 60;
/// Room before the metadata for the values attached to the surface: lock, sequence
/// number, length, then a binary property list.
const VALUES_SIZE: usize = 16 << 10;
const VALUES_HEAD: usize = 16;

#[derive(Clone, Copy, Default)]
struct PlaneInfo {
    width: usize,
    height: usize,
    bpr: usize,
    bpe: usize,
    offset: usize,
    size: usize,
}

struct Surface {
    fd: i32,
    ptr: *mut u8,
    len: usize,
    meta_off: usize,
    width: usize,
    height: usize,
    bpr: usize,
    bpe: usize,
    format: u32,
    planes: [PlaneInfo; MAX_PLANES],
    plane_count: usize,
    id: u32,
    seed: AtomicU32,
    /// Another process has (or may have) this surface too.
    shared: AtomicBool,
    values: Mutex<Vec<(String, CFTypeRef)>>,
    /// The shared sequence number `values` was last read from or written as.
    values_seq: AtomicU32,
}
unsafe impl Send for Surface {}
unsafe impl Sync for Surface {}
impl Drop for Surface {
    fn drop(&mut self) {
        for (_, v) in self.values.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            cf::drop_cf(v);
        }
        if !self.ptr.is_null() {
            unsafe { munmap(self.ptr as *mut c_void, self.meta_off + META_SIZE) };
        }
        if self.fd >= 0 {
            unsafe { close(self.fd) };
        }
    }
}

static LIVE: Mutex<Vec<(u32, usize)>> = Mutex::new(Vec::new());
static NEXT: AtomicU32 = AtomicU32::new(1);
static VT: VTable = VTable {
    drop_fn: |p| {
        if let Ok(mut live) = LIVE.lock() {
            live.retain(|(_, ptr)| *ptr != p as usize);
        }
        unsafe { drop(Box::from_raw(p as *mut ExtObj<Surface>)) }
    },
    describe: |p| get(p).map(|s| format!("<IOSurface {}x{} fd {}>", s.width, s.height, s.fd)).unwrap_or_else(|| "<IOSurface>".into()),
};

fn next_global_id() -> u32 {
    // Encode PID in high 16 bits (with bit 31 set so it is always non-zero) and
    // per-process sequence in 1..=65535 so cross-process IOSurfaces imported via
    // Mach ports never collide in LIVE or IOSurfaceLookup().
    let pid_part = ((std::process::id() & 0x7fff) | 0x8000) << 16;
    let seq_part = (NEXT.fetch_add(1, Ordering::Relaxed) % 65535) + 1;
    pid_part | seq_part
}

fn get(p: CFTypeRef) -> Option<&'static Surface> {
    external::borrow(p, TID_IOSURFACE)
}

fn num_of(d: CFTypeRef, key: &str) -> Option<i64> {
    let k = cf::str_new(key);
    let v = cf::as_i64(cf::dict_get(d, k));
    cf::drop_cf(k);
    v
}
fn prop(d: CFTypeRef, keys: &[&str]) -> Option<i64> {
    keys.iter().find_map(|k| num_of(d, k))
}

pub fn align_bpr(n: usize) -> usize {
    n.saturating_add(15) & !15
}

fn default_planes_for_format(width: usize, height: usize, format: u32) -> ([PlaneInfo; MAX_PLANES], usize) {
    let mut planes = [PlaneInfo::default(); MAX_PLANES];
    // Bi-planar 4:2:0 YUV formats: '420v', '420f' (8-bit NV12), 'x420', 'xf20', 'p420' (10-bit P010)
    let is_10bit_420 = format == 0x78343230 || format == 0x78663230 || format == 0x70343230;
    let is_8bit_420 = format == 0x34323076 || format == 0x34323066;
    if is_8bit_420 || is_10bit_420 {
        let y_bpe = if is_10bit_420 { 2 } else { 1 };
        let uv_bpe = y_bpe * 2;
        let y_bpr = align_bpr(width.saturating_mul(y_bpe));
        let y_size = (y_bpr.saturating_mul(height) + 63) & !63;
        let uv_w = width.saturating_add(1) / 2;
        let uv_h = height.saturating_add(1) / 2;
        let uv_bpr = align_bpr(uv_w.saturating_mul(uv_bpe));
        let uv_size = (uv_bpr.saturating_mul(uv_h) + 63) & !63;
        planes[0] = PlaneInfo { width, height, bpr: y_bpr, bpe: y_bpe, offset: 0, size: y_size };
        planes[1] = PlaneInfo { width: uv_w, height: uv_h, bpr: uv_bpr, bpe: uv_bpe, offset: y_size, size: uv_size };
        return (planes, 2);
    }
    // Tri-planar 8-bit YUV 4:2:0 ('y420' / 'f420' / I420)
    if format == 0x79343230 || format == 0x66343230 {
        let y_bpr = align_bpr(width);
        let y_size = (y_bpr.saturating_mul(height) + 63) & !63;
        let cw = width.saturating_add(1) / 2;
        let ch = height.saturating_add(1) / 2;
        let c_bpr = align_bpr(cw);
        let c_size = (c_bpr.saturating_mul(ch) + 63) & !63;
        planes[0] = PlaneInfo { width, height, bpr: y_bpr, bpe: 1, offset: 0, size: y_size };
        planes[1] = PlaneInfo { width: cw, height: ch, bpr: c_bpr, bpe: 1, offset: y_size, size: c_size };
        planes[2] = PlaneInfo { width: cw, height: ch, bpr: c_bpr, bpe: 1, offset: y_size + c_size, size: c_size };
        return (planes, 3);
    }
    (planes, 0)
}

fn make_with_planes(
    width: usize,
    height: usize,
    bpe: usize,
    bpr: usize,
    format: u32,
    alloc_size: usize,
    planes: [PlaneInfo; MAX_PLANES],
    plane_count: usize,
) -> CFTypeRef {
    let bpe = if bpe == 0 { 4 } else { bpe };
    let bpr = if bpr == 0 {
        if plane_count > 0 && planes[0].bpr > 0 { planes[0].bpr } else { align_bpr(width.saturating_mul(bpe)) }
    } else {
        bpr
    };
    let mut len = bpr.saturating_mul(height).max(alloc_size).max(bpr).max(1);
    for p in &planes[..plane_count.min(MAX_PLANES)] {
        let p_end = p.offset.saturating_add(p.size.max(p.bpr.saturating_mul(p.height)));
        if p_end > len {
            len = p_end;
        }
    }
    let meta_off = ((len + 63) & !63) + VALUES_SIZE;
    let total = meta_off + META_SIZE;
    let fd = unsafe { memfd_create(b"iosurface\0".as_ptr() as *const i8, MFD_CLOEXEC) };
    if fd < 0 || unsafe { ftruncate(fd, total as i64) } != 0 {
        if fd >= 0 {
            unsafe { close(fd) };
        }
        return std::ptr::null();
    }
    let ptr = unsafe { mmap(std::ptr::null_mut(), total, PROT_RW, MAP_SHARED, fd, 0) };
    if ptr.is_null() || ptr == (-1isize as *mut c_void) {
        unsafe { close(fd) };
        return std::ptr::null();
    }
    let id = next_global_id();
    let pc = plane_count.min(MAX_PLANES);
    let mut meta = [0u8; META_SIZE];
    meta[0..4].copy_from_slice(b"OIP2");
    meta[4..8].copy_from_slice(&format.to_le_bytes());
    meta[8..12].copy_from_slice(&id.to_le_bytes());
    meta[12..16].copy_from_slice(&(pc as u32).to_le_bytes());
    meta[16..24].copy_from_slice(&(width as u64).to_le_bytes());
    meta[24..32].copy_from_slice(&(height as u64).to_le_bytes());
    meta[32..40].copy_from_slice(&(bpr as u64).to_le_bytes());
    meta[40..48].copy_from_slice(&(bpe as u64).to_le_bytes());
    meta[48..56].copy_from_slice(&(len as u64).to_le_bytes());
    meta[56..60].copy_from_slice(&1u32.to_le_bytes());
    for (i, p) in planes[..pc].iter().enumerate() {
        let base = 64 + i * 48;
        meta[base..base + 8].copy_from_slice(&(p.width as u64).to_le_bytes());
        meta[base + 8..base + 16].copy_from_slice(&(p.height as u64).to_le_bytes());
        meta[base + 16..base + 24].copy_from_slice(&(p.bpr as u64).to_le_bytes());
        meta[base + 24..base + 32].copy_from_slice(&(p.bpe as u64).to_le_bytes());
        meta[base + 32..base + 40].copy_from_slice(&(p.offset as u64).to_le_bytes());
        meta[base + 40..base + 48].copy_from_slice(&(p.size as u64).to_le_bytes());
    }
    let _ = unsafe { pwrite(fd, meta.as_ptr() as *const c_void, META_SIZE, meta_off as i64) };
    let surf = Surface {
        fd,
        ptr: ptr as *mut u8,
        len,
        meta_off,
        width,
        height,
        bpr,
        bpe,
        format,
        planes,
        plane_count: pc,
        id,
        seed: AtomicU32::new(1),
        shared: AtomicBool::new(false),
        values: Mutex::new(Vec::new()),
        values_seq: AtomicU32::new(0),
    };
    let obj = external::alloc(TID_IOSURFACE, &VT, surf);
    if let Some(s) = get(obj) {
        LIVE.lock().unwrap_or_else(|e| e.into_inner()).push((s.id, obj as usize));
    }
    if std::env::var_os("OBUNTU_MAC_CA").is_some() {
        eprintln!(
            "IOSurface create pid={} id={} {}x{} fmt={:#x} planes={} len={} fd={}",
            std::process::id(), id, width, height, format, pc, len, fd
        );
    }
    obj
}

fn make(width: usize, height: usize, bpe: usize, bpr: usize, format: u32) -> CFTypeRef {
    let (planes, pc) = default_planes_for_format(width, height, format);
    make_with_planes(width, height, bpe, bpr, format, 0, planes, pc)
}

unsafe extern "C" fn io_surface_create(props: CFTypeRef) -> CFTypeRef {
    let width = prop(props, &["IOSurfaceWidth", "Width"]).unwrap_or(0).max(0) as usize;
    let height = prop(props, &["IOSurfaceHeight", "Height"]).unwrap_or(0).max(0) as usize;
    let bpe = prop(props, &["IOSurfaceBytesPerElement", "BytesPerElement"]).unwrap_or(4).max(0) as usize;
    let bpr = prop(props, &["IOSurfaceBytesPerRow", "BytesPerRow"]).unwrap_or(0).max(0) as usize;
    let alloc_size = prop(props, &["IOSurfaceAllocSize", "AllocSize"]).unwrap_or(0).max(0) as usize;
    let format = prop(props, &["IOSurfacePixelFormat", "PixelFormat"]).unwrap_or(0x42475241) as u32;
    if width == 0 || height == 0 {
        return std::ptr::null();
    }
    let mut planes = [PlaneInfo::default(); MAX_PLANES];
    let mut plane_count = 0usize;
    let k_plane_info = cf::str_new("IOSurfacePlaneInfo");
    let pi_val = cf::dict_get(props, k_plane_info);
    cf::drop_cf(k_plane_info);
    if let Some(items) = cf::array_get(pi_val) {
        let mut cursor = 0usize;
        for item in items.into_iter().take(MAX_PLANES) {
            let pw = prop(item, &["IOSurfacePlaneWidth", "PlaneWidth"]).unwrap_or(0).max(0) as usize;
            let ph = prop(item, &["IOSurfacePlaneHeight", "PlaneHeight"]).unwrap_or(0).max(0) as usize;
            let pbpe = prop(item, &["IOSurfacePlaneBytesPerElement", "PlaneBytesPerElement"]).unwrap_or(1).max(1) as usize;
            let pbpr = prop(item, &["IOSurfacePlaneBytesPerRow", "PlaneBytesPerRow"])
                .map(|v| v.max(0) as usize)
                .filter(|&v| v > 0)
                .unwrap_or_else(|| align_bpr(pw.saturating_mul(pbpe)));
            let psize = prop(item, &["IOSurfacePlaneSize", "PlaneSize"])
                .map(|v| v.max(0) as usize)
                .filter(|&v| v > 0)
                .unwrap_or_else(|| pbpr.saturating_mul(ph));
            let poff = prop(item, &["IOSurfacePlaneOffset", "PlaneOffset"])
                .map(|v| v.max(0) as usize)
                .unwrap_or(cursor);
            planes[plane_count] = PlaneInfo { width: pw, height: ph, bpr: pbpr, bpe: pbpe, offset: poff, size: psize };
            cursor = poff.saturating_add(psize);
            cursor = (cursor + 63) & !63;
            plane_count += 1;
        }
    }
    if plane_count == 0 {
        let (dp, dpc) = default_planes_for_format(width, height, format);
        planes = dp;
        plane_count = dpc;
    }
    make_with_planes(width, height, bpe, bpr, format, alloc_size, planes, plane_count)
}
/// The shared copy of the attached values, locked against other processes.
struct SharedValues<'a> {
    lock: &'a AtomicU32,
    at: *mut u8,
}
impl Drop for SharedValues<'_> {
    fn drop(&mut self) {
        self.lock.store(0, Ordering::Release);
    }
}
impl SharedValues<'_> {
    fn word(&self, i: usize) -> &AtomicU32 {
        unsafe { &*(self.at.add(i * 4) as *const AtomicU32) }
    }
}

impl Surface {
    fn use_count(&self) -> &AtomicU32 {
        unsafe { &*(self.ptr.add(self.meta_off + USE_OFF_IN_META) as *const AtomicU32) }
    }
    fn shared_values(&self) -> SharedValues<'_> {
        let at = unsafe { self.ptr.add(self.meta_off - VALUES_SIZE) };
        let lock = unsafe { &*(at as *const AtomicU32) };
        let start = std::time::Instant::now();
        while lock.compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed).is_err() {
            // Held for microseconds; a holder that takes this long has died.
            if start.elapsed() > std::time::Duration::from_millis(50) {
                break;
            }
            std::thread::yield_now();
        }
        SharedValues { lock, at }
    }
    /// Take over what another process has attached since the last look.
    fn read_values(&self, vals: &mut Vec<(String, CFTypeRef)>) {
        if !self.shared.load(Ordering::Acquire) {
            return;
        }
        let sh = self.shared_values();
        let seq = sh.word(1).load(Ordering::Acquire);
        if seq == self.values_seq.load(Ordering::Acquire) {
            return;
        }
        let n = (sh.word(2).load(Ordering::Acquire) as usize).min(VALUES_SIZE - VALUES_HEAD);
        let bytes = unsafe { std::slice::from_raw_parts(sh.at.add(VALUES_HEAD), n) }.to_vec();
        drop(sh);
        let data = bridge::data_new(&bytes, false);
        let dict = bridge::plist_read(data, false);
        cf::drop_cf(data);
        for (_, v) in vals.drain(..) {
            cf::drop_cf(v);
        }
        for (k, v) in bridge::dict_pairs(dict) {
            if let Some(name) = cf::str_get(k) {
                vals.push((name, cf::keep(v)));
            }
        }
        cf::drop_cf(dict);
        self.values_seq.store(seq, Ordering::Release);
    }
    fn write_values(&self, vals: &[(String, CFTypeRef)]) {
        if !self.shared.load(Ordering::Acquire) {
            return;
        }
        // Values that are not property lists have no meaning in another process.
        let encode = |vals: &[&(String, CFTypeRef)]| {
            let ks: Vec<CFTypeRef> = vals.iter().map(|(k, _)| cf::str_new(k)).collect();
            let vs: Vec<CFTypeRef> = vals.iter().map(|(_, v)| *v).collect();
            let d = bridge::dict_from(&ks, &vs, false);
            ks.into_iter().for_each(cf::drop_cf);
            let data = bridge::plist_write(d, bridge::PLIST_BINARY);
            cf::drop_cf(d);
            let bytes = bridge::data_bytes(data);
            cf::drop_cf(data);
            bytes
        };
        let all: Vec<_> = vals.iter().collect();
        let bytes = encode(&all).or_else(|| encode(&all.into_iter().filter(|v| encode(&[*v]).is_some()).collect::<Vec<_>>()));
        let Some(bytes) = bytes.filter(|b| b.len() <= VALUES_SIZE - VALUES_HEAD) else {
            eprintln!("obuntu-mac: values attached to IOSurface {} are too large to share", self.id);
            return;
        };
        let sh = self.shared_values();
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), sh.at.add(VALUES_HEAD), bytes.len()) };
        sh.word(2).store(bytes.len() as u32, Ordering::Release);
        let seq = sh.word(1).fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        self.values_seq.store(seq, Ordering::Release);
    }
    fn shared_seed(&self) -> Option<&AtomicU32> {
        if self.ptr.is_null() {
            return None;
        }
        let off = self.meta_off + SEED_OFF_IN_META;
        // meta_off is 64-byte aligned, SEED_OFF_IN_META is 56 (4-byte aligned).
        Some(unsafe { &*(self.ptr.add(off) as *const AtomicU32) })
    }
    fn load_seed(&self) -> u32 {
        self.shared_seed().map(|a| a.load(Ordering::Acquire)).unwrap_or_else(|| self.seed.load(Ordering::Acquire))
    }
    fn bump_seed(&self) -> u32 {
        let n = self.shared_seed()
            .map(|a| a.fetch_add(1, Ordering::AcqRel).wrapping_add(1))
            .unwrap_or_else(|| self.seed.fetch_add(1, Ordering::AcqRel).wrapping_add(1));
        self.seed.store(n, Ordering::Release);
        n
    }
}

/// Whether other processes read or write this surface's memory.
pub fn is_shared_surface(buf: CFTypeRef) -> bool {
    get(buf).is_some_and(|s| s.shared.load(Ordering::Acquire))
}
/// Changes whenever any process has written to the surface.
pub fn surface_seed(buf: CFTypeRef) -> u32 {
    get(buf).map(|s| s.load_seed()).unwrap_or(0)
}

pub fn bump_surface_seed(buf: CFTypeRef) -> u32 {
    get(buf).map(|s| s.bump_seed()).unwrap_or(0)
}

unsafe extern "C" fn io_surface_lock(buf: CFTypeRef, _opts: u32, seed: *mut u32) -> i32 {
    let Some(s) = get(buf) else { return 0xe00002c2u32 as i32 };
    crate::frameworks::metal::obj::ensure_iosurface_synced(buf as u64);
    if !seed.is_null() {
        unsafe { *seed = s.load_seed() };
    }
    0
}
unsafe extern "C" fn io_surface_unlock(buf: CFTypeRef, opts: u32, seed: *mut u32) -> i32 {
    let Some(s) = get(buf) else { return 0xe00002c2u32 as i32 };
    if (opts & 1) == 0 {
        // Non-read-only unlock: CPU may have overwritten the surface.
        crate::frameworks::metal::obj::clear_iosurface_dirty(buf as u64);
        crate::frameworks::metal::obj::reupload_iosurface_textures(buf as u64);
    }
    let n = s.bump_seed();
    if !seed.is_null() {
        unsafe { *seed = n };
    }
    0
}
unsafe extern "C" fn io_surface_base(buf: CFTypeRef) -> *mut u8 {
    get(buf).map(|s| s.ptr).unwrap_or(std::ptr::null_mut())
}
unsafe extern "C" fn io_surface_base_plane(buf: CFTypeRef, plane: usize) -> *mut u8 {
    let Some(s) = get(buf) else { return std::ptr::null_mut() };
    if s.plane_count > 0 {
        if plane < s.plane_count && s.planes[plane].offset <= s.len {
            return unsafe { s.ptr.add(s.planes[plane].offset) };
        }
        return std::ptr::null_mut();
    }
    if plane == 0 { s.ptr } else { std::ptr::null_mut() }
}
unsafe extern "C" fn io_surface_width(buf: CFTypeRef) -> usize {
    get(buf).map(|s| s.width).unwrap_or(0)
}
unsafe extern "C" fn io_surface_height(buf: CFTypeRef) -> usize {
    get(buf).map(|s| s.height).unwrap_or(0)
}
unsafe extern "C" fn io_surface_bpr(buf: CFTypeRef) -> usize {
    get(buf).map(|s| s.bpr).unwrap_or(0)
}
unsafe extern "C" fn io_surface_bpe(buf: CFTypeRef) -> usize {
    get(buf).map(|s| s.bpe).unwrap_or(0)
}
unsafe extern "C" fn io_surface_alloc(buf: CFTypeRef) -> usize {
    get(buf).map(|s| s.len).unwrap_or(0)
}
unsafe extern "C" fn io_surface_format(buf: CFTypeRef) -> u32 {
    get(buf).map(|s| s.format).unwrap_or(0)
}
unsafe extern "C" fn io_surface_id(buf: CFTypeRef) -> u32 {
    get(buf).map(|s| s.id).unwrap_or(0)
}
unsafe extern "C" fn io_surface_planes(buf: CFTypeRef) -> usize {
    get(buf).map(|s| s.plane_count).unwrap_or(0)
}
unsafe extern "C" fn io_surface_width_plane(buf: CFTypeRef, plane: usize) -> usize {
    let Some(s) = get(buf) else { return 0 };
    if s.plane_count > 0 {
        if plane < s.plane_count { s.planes[plane].width } else { 0 }
    } else if plane == 0 {
        s.width
    } else {
        0
    }
}
unsafe extern "C" fn io_surface_height_plane(buf: CFTypeRef, plane: usize) -> usize {
    let Some(s) = get(buf) else { return 0 };
    if s.plane_count > 0 {
        if plane < s.plane_count { s.planes[plane].height } else { 0 }
    } else if plane == 0 {
        s.height
    } else {
        0
    }
}
unsafe extern "C" fn io_surface_bpr_plane(buf: CFTypeRef, plane: usize) -> usize {
    let Some(s) = get(buf) else { return 0 };
    if s.plane_count > 0 {
        if plane < s.plane_count { s.planes[plane].bpr } else { 0 }
    } else if plane == 0 {
        s.bpr
    } else {
        0
    }
}
unsafe extern "C" fn io_surface_bpe_plane(buf: CFTypeRef, plane: usize) -> usize {
    let Some(s) = get(buf) else { return 0 };
    if s.plane_count > 0 {
        if plane < s.plane_count { s.planes[plane].bpe } else { 0 }
    } else if plane == 0 {
        s.bpe
    } else {
        0
    }
}
unsafe extern "C" fn io_surface_elem_dim(_buf: CFTypeRef) -> usize { 1 }
unsafe extern "C" fn io_surface_elem_dim_plane(_buf: CFTypeRef, _plane: usize) -> usize { 1 }
unsafe extern "C" fn io_surface_lookup(id: u32) -> CFTypeRef {
    let g = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    for &(i, p) in g.iter() {
        if i == id {
            if let Some(retained) = crate::frameworks::corefoundation::cf::try_retain(p as CFTypeRef) {
                return retained;
            }
        }
    }
    std::ptr::null()
}
unsafe extern "C" fn io_surface_mach_port(buf: CFTypeRef) -> u32 {
    let Some(s) = get(buf) else { return 0 };
    if !s.shared.swap(true, Ordering::AcqRel) {
        s.write_values(&s.values.lock().unwrap_or_else(|e| e.into_inner()));
    }
    if crate::frameworks::ipc::ensure() {
        if let Ok(port) = crate::frameworks::ipc::create_mem_entry(s.fd, (s.meta_off + META_SIZE) as u64, 3) {
            if std::env::var_os("OBUNTU_MAC_CA").is_some() {
                eprintln!("IOSurfaceCreateMachPort pid={} id={} {}x{} -> port={:#x}", std::process::id(), s.id, s.width, s.height, port);
            }
            return port;
        }
    }
    s.id
}
unsafe extern "C" fn io_surface_lookup_port(port: u32) -> CFTypeRef {
    if crate::frameworks::ipc::is_ipc_name(port) {
        if let Ok((fd, total_size, _prot)) = crate::frameworks::ipc::get_mem_entry(port) {
            if total_size as usize >= META_SIZE {
                let meta_off = (total_size as usize) - META_SIZE;
                let mut meta = [0u8; META_SIZE];
                let n = unsafe { pread(fd, meta.as_mut_ptr() as *mut c_void, META_SIZE, meta_off as i64) };
                if n == META_SIZE as isize && &meta[0..4] == b"OIP2" {
                    let format = u32::from_le_bytes(meta[4..8].try_into().unwrap());
                    let id = u32::from_le_bytes(meta[8..12].try_into().unwrap());
                    let plane_count = (u32::from_le_bytes(meta[12..16].try_into().unwrap()) as usize).min(MAX_PLANES);
                    let width = u64::from_le_bytes(meta[16..24].try_into().unwrap()) as usize;
                    let height = u64::from_le_bytes(meta[24..32].try_into().unwrap()) as usize;
                    let bpr = u64::from_le_bytes(meta[32..40].try_into().unwrap()) as usize;
                    let bpe = u64::from_le_bytes(meta[40..48].try_into().unwrap()) as usize;
                    let len = u64::from_le_bytes(meta[48..56].try_into().unwrap()) as usize;
                    let mut planes = [PlaneInfo::default(); MAX_PLANES];
                    for i in 0..plane_count {
                        let base = 64 + i * 48;
                        planes[i] = PlaneInfo {
                            width: u64::from_le_bytes(meta[base..base + 8].try_into().unwrap()) as usize,
                            height: u64::from_le_bytes(meta[base + 8..base + 16].try_into().unwrap()) as usize,
                            bpr: u64::from_le_bytes(meta[base + 16..base + 24].try_into().unwrap()) as usize,
                            bpe: u64::from_le_bytes(meta[base + 24..base + 32].try_into().unwrap()) as usize,
                            offset: u64::from_le_bytes(meta[base + 32..base + 40].try_into().unwrap()) as usize,
                            size: u64::from_le_bytes(meta[base + 40..base + 48].try_into().unwrap()) as usize,
                        };
                    }
                    if width > 0 && height > 0 && len > 0 && len + VALUES_SIZE <= meta_off {
                        // Reuse an existing live mapping for the exact same global IOSurfaceID
                        // (same dimensions + format) so repeated Mach-port lookups do not leak
                        // duplicate mmaps/fds or create duplicate LIVE entries.
                        let existing = {
                            let g = LIVE.lock().unwrap_or_else(|e| e.into_inner());
                            g.iter().find_map(|&(eid, ep)| {
                                if eid != id {
                                    return None;
                                }
                                let p = ep as CFTypeRef;
                                let s = get(p)?;
                                if s.width == width && s.height == height && s.format == format && s.len == len {
                                    crate::frameworks::corefoundation::cf::try_retain(p)
                                } else {
                                    None
                                }
                            })
                        };
                        if let Some(obj) = existing {
                            unsafe { close(fd) };
                            return obj;
                        }
                        let ptr = unsafe { mmap(std::ptr::null_mut(), meta_off + META_SIZE, PROT_RW, MAP_SHARED, fd, 0) };
                        if !ptr.is_null() && ptr != (-1isize as *mut c_void) {
                            let surf = Surface {
                                fd,
                                ptr: ptr as *mut u8,
                                len,
                                meta_off,
                                width,
                                height,
                                bpr,
                                bpe,
                                format,
                                planes,
                                plane_count,
                                id,
                                seed: AtomicU32::new(1),
                                shared: AtomicBool::new(true),
                                values: Mutex::new(Vec::new()),
                                values_seq: AtomicU32::new(0),
                            };
                            let obj = external::alloc(TID_IOSURFACE, &VT, surf);
                            if let Some(s) = get(obj) {
                                LIVE.lock().unwrap_or_else(|e| e.into_inner()).push((s.id, obj as usize));
                            }
                            if std::env::var_os("OBUNTU_MAC_CA").is_some() {
                                eprintln!(
                                    "IOSurfaceLookupFromMachPort pid={} port={:#x} -> id={} {}x{} fmt={:#x} planes={}",
                                    std::process::id(), port, id, width, height, format, plane_count
                                );
                            }
                            return obj;
                        }
                    }
                }
            }
            unsafe { close(fd) };
        }
    }
    io_surface_lookup(port)
}
unsafe extern "C" fn io_surface_inc(buf: CFTypeRef) {
    if let Some(s) = get(buf) {
        s.use_count().fetch_add(1, Ordering::AcqRel);
    }
}
unsafe extern "C" fn io_surface_dec(buf: CFTypeRef) {
    if let Some(s) = get(buf) {
        let _ = s.use_count().fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1));
    }
}
unsafe extern "C" fn io_surface_in_use(buf: CFTypeRef) -> u8 {
    u8::from(get(buf).map(|s| s.use_count().load(Ordering::Acquire) > 0).unwrap_or(false))
}
unsafe extern "C" fn io_surface_set_purgeable(_buf: CFTypeRef, _state: u32, _old: *mut u32) -> i32 {
    0
}
unsafe extern "C" fn io_surface_set_value(buf: CFTypeRef, key: CFTypeRef, value: CFTypeRef) {
    let Some(s) = get(buf) else { return };
    let Some(name) = cf::str_get(key) else { return };
    let mut vals = s.values.lock().unwrap_or_else(|e| e.into_inner());
    s.read_values(&mut vals);
    if let Some((_, old)) = vals.iter().find(|(k, _)| k == &name) {
        cf::drop_cf(*old);
    }
    vals.retain(|(k, _)| k != &name);
    vals.push((name, cf::keep(value)));
    s.write_values(&vals);
}
unsafe extern "C" fn io_surface_set_values(buf: CFTypeRef, dict: CFTypeRef) {
    if buf.is_null() || dict.is_null() { return; }
    for (k, v) in crate::frameworks::corefoundation::cf::bridge::dict_pairs(dict) {
        io_surface_set_value(buf, k, v);
    }
}
unsafe extern "C" fn io_surface_copy_value(buf: CFTypeRef, key: CFTypeRef) -> CFTypeRef {
    let Some(s) = get(buf) else { return std::ptr::null() };
    let Some(name) = cf::str_get(key) else { return std::ptr::null() };
    let mut vals = s.values.lock().unwrap_or_else(|e| e.into_inner());
    s.read_values(&mut vals);
    vals.iter().find(|(k, _)| k == &name).map(|(_, v)| cf::keep(*v)).unwrap_or(std::ptr::null())
}
unsafe extern "C" fn io_surface_copy_all_values(buf: CFTypeRef) -> CFTypeRef {
    let Some(s) = get(buf) else { return std::ptr::null() };
    let mut vals = s.values.lock().unwrap_or_else(|e| e.into_inner());
    s.read_values(&mut vals);
    let ks: Vec<CFTypeRef> = vals.iter().map(|(k, _)| cf::str_new(k)).collect();
    let vs: Vec<CFTypeRef> = vals.iter().map(|(_, v)| *v).collect();
    let d = crate::frameworks::corefoundation::cf::bridge::dict_from(&ks, &vs, false);
    for k in ks {
        cf::drop_cf(k);
    }
    d
}
unsafe extern "C" fn io_surface_remove_value(buf: CFTypeRef, key: CFTypeRef) {
    let Some(s) = get(buf) else { return };
    let Some(name) = cf::str_get(key) else { return };
    let mut vals = s.values.lock().unwrap_or_else(|e| e.into_inner());
    s.read_values(&mut vals);
    let old: Vec<_> = vals.drain(..).collect();
    for (k, v) in old {
        if k == name { cf::drop_cf(v); } else { vals.push((k, v)); }
    }
    s.write_values(&vals);
}
unsafe extern "C" fn io_surface_align(prop: CFTypeRef, value: usize) -> usize {
    let name = cf::str_get(prop).unwrap_or_default();
    if name.contains("BytesPerRow") { align_bpr(value) } else { value }
}
unsafe extern "C" fn io_surface_type_id() -> usize {
    TID_IOSURFACE as usize
}

/// Borrowed view of an IOSurface. The pointer stays valid until the last CFRelease.
pub struct SurfaceBytes {
    pub fd: i32,
    pub ptr: *mut u8,
    pub len: usize,
    pub width: usize,
    pub height: usize,
    pub bpr: usize,
    pub bpe: usize,
    pub format: u32,
    pub seed: u32,
    pub plane_count: usize,
    pub plane_offsets: [usize; 4],
    pub plane_bprs: [usize; 4],
}
unsafe impl Send for SurfaceBytes {}
unsafe impl Sync for SurfaceBytes {}

pub fn bytes_of(p: CFTypeRef) -> Option<SurfaceBytes> {
    get(p).map(|s| SurfaceBytes {
        fd: s.fd,
        ptr: s.ptr,
        len: s.len,
        width: s.width,
        height: s.height,
        bpr: s.bpr,
        bpe: s.bpe,
        format: s.format,
        seed: s.load_seed(),
        plane_count: s.plane_count,
        plane_offsets: [s.planes[0].offset, s.planes[1].offset, s.planes[2].offset, s.planes[3].offset],
        plane_bprs: [s.planes[0].bpr, s.planes[1].bpr, s.planes[2].bpr, s.planes[3].bpr],
    })
}

pub fn create_surface(width: usize, height: usize, bpe: usize, bpr: usize, format: u32) -> CFTypeRef {
    make(width, height, bpe, bpr, format)
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    Some(match n {
        "IOSurfaceCreate" => io_surface_create as u64,
        "IOSurfaceLock" => io_surface_lock as u64,
        "IOSurfaceUnlock" => io_surface_unlock as u64,
        "IOSurfaceGetBaseAddress" => io_surface_base as u64,
        "IOSurfaceGetBaseAddressOfPlane" => io_surface_base_plane as u64,
        "IOSurfaceGetWidth" => io_surface_width as u64,
        "IOSurfaceGetHeight" => io_surface_height as u64,
        "IOSurfaceGetBytesPerRow" => io_surface_bpr as u64,
        "IOSurfaceGetBytesPerElement" => io_surface_bpe as u64,
        "IOSurfaceGetAllocSize" => io_surface_alloc as u64,
        "IOSurfaceGetPixelFormat" => io_surface_format as u64,
        "IOSurfaceGetID" => io_surface_id as u64,
        "IOSurfaceGetPlaneCount" => io_surface_planes as u64,
        "IOSurfaceGetWidthOfPlane" => io_surface_width_plane as u64,
        "IOSurfaceGetHeightOfPlane" => io_surface_height_plane as u64,
        "IOSurfaceGetBytesPerRowOfPlane" => io_surface_bpr_plane as u64,
        "IOSurfaceGetBytesPerElementOfPlane" => io_surface_bpe_plane as u64,
        "IOSurfaceGetElementWidth" => io_surface_elem_dim as u64,
        "IOSurfaceGetElementHeight" => io_surface_elem_dim as u64,
        "IOSurfaceGetElementWidthOfPlane" => io_surface_elem_dim_plane as u64,
        "IOSurfaceGetElementHeightOfPlane" => io_surface_elem_dim_plane as u64,
        "IOSurfaceLookup" => io_surface_lookup as u64,
        "IOSurfaceCreateMachPort" => io_surface_mach_port as u64,
        "IOSurfaceLookupFromMachPort" => io_surface_lookup_port as u64,
        "IOSurfaceIncrementUseCount" => io_surface_inc as u64,
        "IOSurfaceDecrementUseCount" => io_surface_dec as u64,
        "IOSurfaceIsInUse" => io_surface_in_use as u64,
        "IOSurfaceSetPurgeable" => io_surface_set_purgeable as u64,
        "IOSurfaceSetValue" => io_surface_set_value as u64,
        "IOSurfaceSetValues" => io_surface_set_values as u64,
        "IOSurfaceCopyValue" => io_surface_copy_value as u64,
        "IOSurfaceCopyAllValues" => io_surface_copy_all_values as u64,
        "IOSurfaceRemoveValue" => io_surface_remove_value as u64,
        "IOSurfaceAlignProperty" => io_surface_align as u64,
        "IOSurfaceGetTypeID" => io_surface_type_id as u64,
        _ => return None,
    })
}

pub(super) fn consts(n: &str) -> Option<u64> {
    macro_rules! s {
        ($t:expr) => {{
            static C: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            cf::export_string(&C, $t)
        }};
    }
    Some(match n {
        "kIOSurfaceAllocSize" => s!("IOSurfaceAllocSize"),
        "kIOSurfaceWidth" => s!("IOSurfaceWidth"),
        "kIOSurfaceHeight" => s!("IOSurfaceHeight"),
        "kIOSurfaceBytesPerRow" => s!("IOSurfaceBytesPerRow"),
        "kIOSurfaceBytesPerElement" => s!("IOSurfaceBytesPerElement"),
        "kIOSurfacePixelFormat" => s!("IOSurfacePixelFormat"),
        "kIOSurfacePlaneInfo" => s!("IOSurfacePlaneInfo"),
        "kIOSurfacePlaneWidth" => s!("IOSurfacePlaneWidth"),
        "kIOSurfacePlaneHeight" => s!("IOSurfacePlaneHeight"),
        "kIOSurfacePlaneBytesPerRow" => s!("IOSurfacePlaneBytesPerRow"),
        "kIOSurfacePlaneBytesPerElement" => s!("IOSurfacePlaneBytesPerElement"),
        "kIOSurfacePlaneOffset" => s!("IOSurfacePlaneOffset"),
        "kIOSurfacePlaneSize" => s!("IOSurfacePlaneSize"),
        "kIOSurfaceColorSpace" => s!("IOSurfaceColorSpace"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memfd_surface_roundtrip() {
        let s = make(8, 4, 4, 0, 0x42475241);
        assert!(!s.is_null());
        assert_eq!(unsafe { io_surface_width(s) }, 8);
        assert_eq!(unsafe { io_surface_height(s) }, 4);
        assert!(unsafe { io_surface_bpr(s) } >= 32);
        assert!(unsafe { io_surface_base(s) }.is_null() == false);
        let fd_ok = get(s).unwrap().fd >= 0;
        assert!(fd_ok);
        unsafe {
            *io_surface_base(s) = 0xab;
            let mut seed = 0;
            assert_eq!(io_surface_lock(s, 0, &mut seed), 0);
            assert_eq!(io_surface_unlock(s, 0, &mut seed), 0);
            assert!(seed >= 2);
        }
        let id = unsafe { io_surface_id(s) };
        let again = unsafe { io_surface_lookup(id) };
        assert_eq!(again, s);
        cf::drop_cf(again);
        cf::drop_cf(s);
    }

    /// A second mapping of the same memory, as another process has it.
    fn other_process_copy(s: CFTypeRef) -> CFTypeRef {
        let port = unsafe { io_surface_mach_port(s) };
        let live = std::mem::take(&mut *LIVE.lock().unwrap());
        let other = unsafe { io_surface_lookup_port(port) };
        LIVE.lock().unwrap().extend(live);
        assert!(!other.is_null() && other != s);
        other
    }

    #[test]
    fn attached_values_and_use_counts_reach_other_processes() {
        let s = make(8, 4, 4, 0, 0x42475241);
        let set = |s, k: &str, v: i64| unsafe {
            let (k, v) = (cf::str_new(k), bridge::num_i64(v));
            io_surface_set_value(s, k, v);
            cf::drop_cf(k);
            cf::drop_cf(v);
        };
        let read = |s, k: &str| unsafe {
            let k = cf::str_new(k);
            let v = io_surface_copy_value(s, k);
            cf::drop_cf(k);
            let n = cf::as_i64(v);
            cf::drop_cf(v);
            n
        };
        set(s, "before", 1);
        let o = other_process_copy(s);
        assert_eq!(read(o, "before"), Some(1));
        set(s, "zOrder", -1);
        set(s, "before", 2);
        assert_eq!((read(o, "zOrder"), read(o, "before")), (Some(-1), Some(2)));
        set(o, "back", 7);
        assert_eq!((read(s, "back"), read(s, "zOrder")), (Some(7), Some(-1)));
        unsafe {
            let k = cf::str_new("zOrder");
            io_surface_remove_value(o, k);
            cf::drop_cf(k);
            assert_eq!(read(s, "zOrder"), None);
            assert_eq!(io_surface_in_use(s), 0);
            io_surface_inc(o);
            assert_eq!(io_surface_in_use(s), 1);
            io_surface_dec(o);
            io_surface_dec(o);
            assert_eq!(io_surface_in_use(s), 0);
        }
        cf::drop_cf(o);
        cf::drop_cf(s);
    }

    #[test]
    fn iosurface_global_ids_are_distinct_and_drop_is_pointer_safe() {
        let a = make(16, 16, 4, 0, 0x42475241);
        let b = make(32, 32, 4, 0, 0x42475241);
        let id_a = unsafe { io_surface_id(a) };
        let id_b = unsafe { io_surface_id(b) };
        assert_ne!(id_a, 0);
        assert_ne!(id_b, 0);
        assert_ne!(id_a, id_b);
        assert_eq!(id_a >> 16, ((std::process::id() & 0x7fff) | 0x8000));
        cf::drop_cf(a);
        assert!(unsafe { io_surface_lookup(id_a) }.is_null());
        let found_b = unsafe { io_surface_lookup(id_b) };
        assert_eq!(found_b, b);
        cf::drop_cf(found_b);
        cf::drop_cf(b);
    }
}
