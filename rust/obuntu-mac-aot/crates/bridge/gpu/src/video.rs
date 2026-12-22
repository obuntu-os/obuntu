//! VideoToolbox (`VTDecompressionSession`) & `IOSurface` bridge backed by NVDEC
//! (`libnvcuvid.so.1`) and VA-API (`libva.so.2`) hardware decoders.

use obuntu_abi_darwin::cf::{cf_dict_get_count, cf_number_get_value};
use obuntu_abi_darwin::cf_extra::cf_dictionary_get_keys_and_values;
use obuntu_abi_darwin::mach_ipc::{fileport_makefd, fileport_makeport};
use obuntu_abi_darwin::sysctl::{cf_string_create_with_cstr, cf_string_get_cstr_ptr};
use obuntu_abi_foundation::collections::nsdict_to_pairs;
use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_foundation::values::{nsnumber_to_val, NumberVal};
use obuntu_abi_objc::runtime::{is_objc_instance, objc_msgSend};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_long, c_void, CStr};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

const RTLD_LAZY: c_int = 1;
const PROT_READ: c_int = 1;
const PROT_WRITE: c_int = 2;
const MAP_SHARED: c_int = 0x01;
const MAP_PRIVATE: c_int = 0x02;
const MAP_ANONYMOUS: c_int = 0x20;
const MFD_CLOEXEC: u32 = 1;
const SEEK_END: c_int = 2;
#[cfg(target_arch = "x86_64")]
const SYS_MEMFD_CREATE: c_long = 319;
#[cfg(target_arch = "aarch64")]
const SYS_MEMFD_CREATE: c_long = 279;

pub const IOSURFACE_HANDLE_MAGIC: u64 = 0x494f_5355_5246_3031; // "IOSURF01"
pub const IOSURFACE_SHM_HEADER_BYTES: usize = 64;

extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
    fn syscall(num: c_long, ...) -> c_long;
    fn ftruncate(fd: c_int, length: i64) -> c_int;
    fn lseek(fd: c_int, offset: i64, whence: c_int) -> i64;
    fn mmap(addr: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, off: i64) -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn dup(fd: c_int) -> c_int;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HwDecoderBackend {
    Nvdec,
    VaApi,
    SoftwareFallback,
}

#[derive(Debug, Clone)]
pub struct VideoDecoderCaps {
    pub nvdec_available: bool,
    pub nvdec_has_create_decoder: bool,
    pub vaapi_available: bool,
    pub vaapi_has_initialize: bool,
    pub preferred_backend: HwDecoderBackend,
}

/// Probe real host NVDEC (`libnvcuvid.so.1`) and VA-API (`libva.so.2`) entry points.
pub fn probe_video_decoders() -> VideoDecoderCaps {
    let (nv_ok, nv_sym) = probe_lib_symbol(b"libnvcuvid.so.1\0", b"cuvidCreateDecoder\0");
    let (va_ok, va_sym) = probe_lib_symbol(b"libva.so.2\0", b"vaInitialize\0");
    let preferred_backend = if nv_ok && nv_sym {
        HwDecoderBackend::Nvdec
    } else if va_ok && va_sym {
        HwDecoderBackend::VaApi
    } else {
        HwDecoderBackend::SoftwareFallback
    };
    VideoDecoderCaps {
        nvdec_available: nv_ok,
        nvdec_has_create_decoder: nv_sym,
        vaapi_available: va_ok,
        vaapi_has_initialize: va_sym,
        preferred_backend,
    }
}

fn probe_lib_symbol(lib_name: &[u8], sym_name: &[u8]) -> (bool, bool) {
    let h = unsafe { dlopen(lib_name.as_ptr() as *const c_char, RTLD_LAZY) };
    if h.is_null() {
        return (false, false);
    }
    let has_sym = !unsafe { dlsym(h, sym_name.as_ptr() as *const c_char) }.is_null();
    unsafe { dlclose(h); }
    (true, has_sym)
}

/// VideoToolbox hardware decompression session descriptor (`VTDecompressionSessionRef`).
pub struct VTDecompressionSession {
    pub codec_fourcc: [u8; 4],
    pub width: u32,
    pub height: u32,
    pub backend: HwDecoderBackend,
    pub frames_decoded: AtomicU64,
    pub valid: AtomicBool,
}

impl VTDecompressionSession {
    pub fn new(codec_fourcc: [u8; 4], width: u32, height: u32) -> Self {
        let caps = probe_video_decoders();
        Self {
            codec_fourcc,
            width: width.max(16),
            height: height.max(16),
            backend: caps.preferred_backend,
            frames_decoded: AtomicU64::new(0),
            valid: AtomicBool::new(true),
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct IoSurfaceShmHeader {
    magic: u64,
    width: u32,
    height: u32,
    bytes_per_element: u32,
    bytes_per_row: u32,
    pixel_format: u32,
    alloc_size: u32,
    id: u32,
    _reserved: [u32; 7],
}

/// CoreVideo / Metal shared zero-copy cross-process surface (`IOSurfaceRef`) backed by `memfd_create` + `MAP_SHARED`.
#[repr(C)]
pub struct IoSurfaceHandle {
    pub magic: u64,
    pub width: u32,
    pub height: u32,
    pub bytes_per_element: u32,
    pub bytes_per_row: u32,
    pub pixel_format: u32,
    pub alloc_size: u32,
    pub base_ptr: *mut u8,
    pub map_len: usize,
    pub fd: i32,
    pub id: u32,
    pub locked: AtomicBool,
}

static NEXT_IOSURFACE_ID: AtomicU32 = AtomicU32::new(1);
static FALLBACK_MACH_PORTS: OnceLock<Mutex<HashMap<u32, i32>>> = OnceLock::new();
static NEXT_FALLBACK_PORT: AtomicU32 = AtomicU32::new(0x7000_0001);

fn fallback_port_map() -> &'static Mutex<HashMap<u32, i32>> {
    FALLBACK_MACH_PORTS.get_or_init(|| Mutex::new(HashMap::new()))
}

impl IoSurfaceHandle {
    pub fn new(width: u32, height: u32, bytes_per_element: u32) -> Self {
        Self::with_params(width, height, bytes_per_element, 0, u32::from_be_bytes(*b"BGRA"), 0)
    }

    pub fn with_params(
        width: u32,
        height: u32,
        bytes_per_element: u32,
        bytes_per_row: u32,
        pixel_format: u32,
        alloc_size: usize,
    ) -> Self {
        let w = width.clamp(1, 16384);
        let h = height.clamp(1, 16384);
        let fmt = if pixel_format == 0 { u32::from_be_bytes(*b"BGRA") } else { pixel_format };
        let bpe = if bytes_per_element == 0 {
            match fmt {
                0x5247_6841 => 8, // 'RGhA' (RGBA16F)
                0x4C30_3038 => 1, // 'L008' (R8)
                0x3243_3038 => 2, // '2C08' (RG8)
                _ => 4,
            }
        } else {
            bytes_per_element.clamp(1, 16)
        };
        let min_bpr = w.saturating_mul(bpe);
        let bpr = if bytes_per_row >= min_bpr && bytes_per_row <= min_bpr.saturating_add(65536) {
            bytes_per_row
        } else {
            min_bpr
        };
        let min_alloc = (bpr as usize).saturating_mul(h as usize);
        let total = alloc_size
            .max(min_alloc)
            .min(min_alloc.saturating_add(16 * 1024 * 1024))
            .min(u32::MAX as usize - IOSURFACE_SHM_HEADER_BYTES);
        let alloc_u32 = total as u32;
        let map_len = IOSURFACE_SHM_HEADER_BYTES + total;
        let id = NEXT_IOSURFACE_ID.fetch_add(1, Ordering::Relaxed).max(1);

        let mut fd = unsafe {
            syscall(SYS_MEMFD_CREATE, b"obuntu-iosurf\0".as_ptr() as *const c_char, MFD_CLOEXEC) as i32
        };
        let mut map_ptr: *mut c_void = std::ptr::null_mut();
        if fd >= 0 {
            let trc = unsafe { ftruncate(fd, map_len as i64) };
            if trc == 0 {
                let p = unsafe {
                    mmap(std::ptr::null_mut(), map_len, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0)
                };
                if !p.is_null() && p as isize != -1 {
                    map_ptr = p;
                }
            }
            if map_ptr.is_null() {
                unsafe { close(fd); }
                fd = -1;
            }
        }
        if map_ptr.is_null() {
            let p = unsafe {
                mmap(
                    std::ptr::null_mut(),
                    map_len,
                    PROT_READ | PROT_WRITE,
                    MAP_PRIVATE | MAP_ANONYMOUS,
                    -1,
                    0,
                )
            };
            if !p.is_null() && p as isize != -1 {
                map_ptr = p;
            }
        }

        let base_ptr = if !map_ptr.is_null() {
            let hdr = IoSurfaceShmHeader {
                magic: IOSURFACE_HANDLE_MAGIC,
                width: w,
                height: h,
                bytes_per_element: bpe,
                bytes_per_row: bpr,
                pixel_format: fmt,
                alloc_size: alloc_u32,
                id,
                _reserved: [0; 7],
            };
            unsafe {
                std::ptr::write(map_ptr as *mut IoSurfaceShmHeader, hdr);
                (map_ptr as *mut u8).add(IOSURFACE_SHM_HEADER_BYTES)
            }
        } else {
            std::ptr::null_mut()
        };

        Self {
            magic: IOSURFACE_HANDLE_MAGIC,
            width: w,
            height: h,
            bytes_per_element: bpe,
            bytes_per_row: bpr,
            pixel_format: fmt,
            alloc_size: alloc_u32,
            base_ptr,
            map_len: if map_ptr.is_null() { 0 } else { map_len },
            fd,
            id,
            locked: AtomicBool::new(false),
        }
    }

    pub fn data_slice(&self) -> &[u8] {
        if self.base_ptr.is_null() || self.alloc_size == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(self.base_ptr, self.alloc_size as usize) }
        }
    }

    pub fn data_slice_mut(&mut self) -> &mut [u8] {
        if self.base_ptr.is_null() || self.alloc_size == 0 {
            &mut []
        } else {
            unsafe { std::slice::from_raw_parts_mut(self.base_ptr, self.alloc_size as usize) }
        }
    }
}

impl Drop for IoSurfaceHandle {
    fn drop(&mut self) {
        if !self.base_ptr.is_null() && self.map_len >= IOSURFACE_SHM_HEADER_BYTES {
            unsafe {
                let shm_base = self.base_ptr.sub(IOSURFACE_SHM_HEADER_BYTES) as *mut c_void;
                munmap(shm_base, self.map_len);
            }
            self.base_ptr = std::ptr::null_mut();
            self.map_len = 0;
        }
        if self.fd >= 0 {
            unsafe { close(self.fd); }
            self.fd = -1;
        }
    }
}

static IOSURFACE_CPU_GEN: OnceLock<Mutex<HashMap<usize, u64>>> = OnceLock::new();
static IOSURFACE_GLOBAL_KEY_SLOT: OnceLock<Box<usize>> = OnceLock::new();

fn iosurface_gen_map() -> &'static Mutex<HashMap<usize, u64>> {
    IOSURFACE_CPU_GEN.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn iosurface_cpu_gen(surf_ptr: usize) -> u64 {
    if surf_ptr < 0x1000 {
        return 0;
    }
    iosurface_gen_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&surf_ptr)
        .copied()
        .unwrap_or(1)
}

pub fn iosurface_bump_cpu_gen(surf_ptr: usize) -> u64 {
    obuntu_abi_darwin::runloop::SURFACE_WRITES.fetch_add(1, Ordering::Release);
    if surf_ptr < 0x1000 {
        return 0;
    }
    let mut map = iosurface_gen_map().lock().unwrap_or_else(|e| e.into_inner());
    let e = map.entry(surf_ptr).or_insert(1);
    *e = e.wrapping_add(1).max(1);
    *e
}

/// Global slot address for `_kIOSurfaceIsGlobal` (`const CFStringRef`).
pub fn k_iosurface_is_global_slot() -> usize {
    let slot = IOSURFACE_GLOBAL_KEY_SLOT.get_or_init(|| {
        let cf_str = cf_string_create_with_cstr(
            std::ptr::null(),
            b"IOSurfaceIsGlobal\0".as_ptr() as *const c_char,
            0x0800_0100, // kCFStringEncodingUTF8
        );
        Box::new(cf_str as usize)
    });
    slot.as_ref() as *const usize as usize
}

/// Inspect a validated `IOSurfaceRef` pointer: `(width, height, bytes_per_element, bytes_per_row, pixel_format)`.
pub fn iosurface_info(surf_ptr: usize) -> Option<(u32, u32, u32, u32, u32)> {
    if surf_ptr < 0x1000 || (surf_ptr & 7) != 0 {
        return None;
    }
    let s = unsafe { &*(surf_ptr as *const IoSurfaceHandle) };
    if s.magic != IOSURFACE_HANDLE_MAGIC {
        return None;
    }
    if s.width == 0 || s.width > 16384 || s.height == 0 || s.height > 16384 || s.bytes_per_element == 0 || s.bytes_per_element > 16 {
        return None;
    }
    let needed = (s.bytes_per_row as usize).saturating_mul(s.height as usize);
    if s.bytes_per_row < s.width * s.bytes_per_element || s.base_ptr.is_null() || (s.alloc_size as usize) < needed {
        return None;
    }
    Some((s.width, s.height, s.bytes_per_element, s.bytes_per_row, s.pixel_format))
}

/// Convert `IOSurface` 4CC pixel format into a matching `MTLPixelFormat`.
pub fn iosurface_fourcc_to_mtl_format(fourcc: u32) -> u32 {
    match fourcc {
        0x4247_5241 => 80, // 'BGRA' -> MTLPixelFormatBGRA8Unorm
        0x5247_4241 => 70, // 'RGBA' -> MTLPixelFormatRGBA8Unorm
        0x5247_6841 => 115, // 'RGhA' -> MTLPixelFormatRGBA16Float
        0x4C30_3038 => 10, // 'L008' -> MTLPixelFormatR8Unorm
        0x3243_3038 => 30, // '2C08' -> MTLPixelFormatRG8Unorm
        _ => 80,           // Default BGRA8Unorm
    }
}

/// Write canonical RGBA8888 pixels from Vulkan readback into an `IoSurfaceHandle`,
/// honoring `surf.bytes_per_row` and converting RGBA <-> BGRA when `pixel_format == 'BGRA'`.
pub fn iosurface_copy_from_rgba8(surf_ptr: usize, width: u32, height: u32, rgba: &[u8]) {
    if iosurface_info(surf_ptr).is_none() {
        return;
    }
    let surf = unsafe { &mut *(surf_ptr as *mut IoSurfaceHandle) };
    let copy_w = (surf.width.min(width)) as usize;
    let copy_h = (surf.height.min(height)) as usize;
    let src_stride = (width as usize) * 4;
    let dst_stride = surf.bytes_per_row as usize;
    let is_bgra = surf.pixel_format == 0x4247_5241; // 'BGRA'
    let is_argb = surf.pixel_format == 0x4152_4742 || surf.pixel_format == 32; // 'ARGB'
    let bpe = surf.bytes_per_element;
    let data = surf.data_slice_mut();

    if bpe == 4 {
        for y in 0..copy_h {
            let s_row = y * src_stride;
            let d_row = y * dst_stride;
            if s_row + copy_w * 4 > rgba.len() || d_row + copy_w * 4 > data.len() {
                break;
            }
            if is_bgra {
                for x in 0..copy_w {
                    let si = s_row + x * 4;
                    let di = d_row + x * 4;
                    data[di] = rgba[si + 2];
                    data[di + 1] = rgba[si + 1];
                    data[di + 2] = rgba[si];
                    data[di + 3] = rgba[si + 3];
                }
            } else if is_argb {
                for x in 0..copy_w {
                    let si = s_row + x * 4;
                    let di = d_row + x * 4;
                    data[di] = rgba[si + 3];
                    data[di + 1] = rgba[si];
                    data[di + 2] = rgba[si + 1];
                    data[di + 3] = rgba[si + 2];
                }
            } else {
                data[d_row..d_row + copy_w * 4]
                    .copy_from_slice(&rgba[s_row..s_row + copy_w * 4]);
            }
        }
    } else if bpe == 1 {
        for y in 0..copy_h {
            let s_row = y * src_stride;
            let d_row = y * dst_stride;
            if s_row + copy_w * 4 > rgba.len() || d_row + copy_w > data.len() {
                break;
            }
            for x in 0..copy_w {
                data[d_row + x] = rgba[s_row + x * 4];
            }
        }
    }
}

/// Write raw region bytes (from `MTLTexture replaceRegion:`) directly into an `IoSurfaceHandle`,
/// converting RGBA <-> BGRA if `src_is_bgra` differs from `surf.pixel_format`.
pub fn iosurface_write_raw_region(
    surf_ptr: usize,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    src: &[u8],
    src_stride: usize,
    src_bpp: usize,
    src_is_bgra: bool,
) {
    if iosurface_info(surf_ptr).is_none() {
        return;
    }
    let surf = unsafe { &mut *(surf_ptr as *mut IoSurfaceHandle) };
    let dst_bpp = surf.bytes_per_element as usize;
    if dst_bpp != src_bpp || dst_bpp == 0 {
        return;
    }
    let cw = (w as usize).min((surf.width as usize).saturating_sub(x as usize));
    let ch = (h as usize).min((surf.height as usize).saturating_sub(y as usize));
    let dst_stride = surf.bytes_per_row as usize;
    let dst_is_bgra = surf.pixel_format == 0x4247_5241;
    let swap_rb = dst_bpp == 4 && (src_is_bgra != dst_is_bgra);
    let data = surf.data_slice_mut();

    for row in 0..ch {
        let s_row = row * src_stride;
        let d_row = (y as usize + row) * dst_stride + (x as usize) * dst_bpp;
        let row_bytes = cw * dst_bpp;
        if s_row + row_bytes > src.len() || d_row + row_bytes > data.len() {
            break;
        }
        if swap_rb {
            for col in 0..cw {
                let si = s_row + col * 4;
                let di = d_row + col * 4;
                data[di] = src[si + 2];
                data[di + 1] = src[si + 1];
                data[di + 2] = src[si];
                data[di + 3] = src[si + 3];
            }
        } else {
            data[d_row..d_row + row_bytes].copy_from_slice(&src[s_row..s_row + row_bytes]);
        }
    }
}

/// Read `IoSurfaceHandle.data` into a tightly-packed byte buffer matching a target Vulkan texture
/// `(target_bpp, target_is_bgra)` so CPU-populated IOSurfaces can be uploaded into Vulkan.
pub fn iosurface_read_for_vk(
    surf_ptr: usize,
    target_bpp: u32,
    target_is_bgra: bool,
) -> Option<(u32, u32, Vec<u8>)> {
    let (w, h, bpe, bpr, fmt) = iosurface_info(surf_ptr)?;
    if bpe != target_bpp {
        return None;
    }
    let surf = unsafe { &*(surf_ptr as *const IoSurfaceHandle) };
    let tight_row = (w as usize) * (bpe as usize);
    let mut out = vec![0u8; tight_row * (h as usize)];
    let src_is_bgra = fmt == 0x4247_5241;
    let swap_rb = bpe == 4 && (src_is_bgra != target_is_bgra);
    let src_stride = bpr as usize;
    let data = surf.data_slice();

    for row in 0..h as usize {
        let s_row = row * src_stride;
        let d_row = row * tight_row;
        if s_row + tight_row > data.len() {
            break;
        }
        if swap_rb {
            for col in 0..w as usize {
                let si = s_row + col * 4;
                let di = d_row + col * 4;
                out[di] = data[si + 2];
                out[di + 1] = data[si + 1];
                out[di + 2] = data[si];
                out[di + 3] = data[si + 3];
            }
        } else {
            out[d_row..d_row + tight_row].copy_from_slice(&data[s_row..s_row + tight_row]);
        }
    }
    Some((w, h, out))
}

fn read_cf_or_ns_int(val: *const c_void) -> Option<i64> {
    if (val as usize) < 0x1000 {
        return None;
    }
    let mut out = 0i64;
    if cf_number_get_value(val, 4 /* kCFNumberSInt64Type */, &mut out as *mut i64 as *mut c_void) {
        return Some(out);
    }
    if let Some(nv) = nsnumber_to_val(val) {
        return Some(match nv {
            NumberVal::Int(i) => i,
            NumberVal::UInt(u) => u as i64,
            NumberVal::Double(f) => f as i64,
            NumberVal::Bool(b) => i64::from(b),
        });
    }
    if is_objc_instance(val) {
        let v = objc_msgSend(val as *mut c_void, intern_sel("longLongValue"), 0, 0, 0, 0) as i64;
        return Some(v);
    }
    None
}

fn read_dict_key_string(key: *const c_void) -> Option<String> {
    if (key as usize) < 0x1000 {
        return None;
    }
    let cptr = cf_string_get_cstr_ptr(key, 0x0800_0100);
    if !cptr.is_null() {
        if let Ok(s) = unsafe { CStr::from_ptr(cptr) }.to_str() {
            return Some(s.to_string());
        }
    }
    nsstring_to_string(key)
}

fn parse_iosurface_properties(properties: *const c_void) -> (u32, u32, u32, u32, u32, usize) {
    let mut width = 1920u32;
    let mut height = 1080u32;
    let mut bpe = 0u32;
    let mut bpr = 0u32;
    let mut pixel_format = u32::from_be_bytes(*b"BGRA");
    let mut alloc_size = 0usize;

    if (properties as usize) < 0x1000 {
        return (width, height, 4, 0, pixel_format, 0);
    }

    let mut apply_kv = |k_name: &str, val: *const c_void| {
        let Some(v) = read_cf_or_ns_int(val) else { return };
        match k_name {
            "IOSurfaceWidth" | "kIOSurfaceWidth" => {
                if v > 0 { width = v as u32; }
            }
            "IOSurfaceHeight" | "kIOSurfaceHeight" => {
                if v > 0 { height = v as u32; }
            }
            "IOSurfaceBytesPerElement" | "kIOSurfaceBytesPerElement" => {
                if v > 0 { bpe = v as u32; }
            }
            "IOSurfaceBytesPerRow" | "kIOSurfaceBytesPerRow" => {
                if v > 0 { bpr = v as u32; }
            }
            "IOSurfacePixelFormat" | "kIOSurfacePixelFormat" => {
                if v != 0 { pixel_format = v as u32; }
            }
            "IOSurfaceAllocSize" | "kIOSurfaceAllocSize" => {
                if v > 0 { alloc_size = v as usize; }
            }
            _ => {}
        }
    };

    // 1. Try CoreFoundation CFDictionaryRef (works regardless of key callback equality mode)
    let cf_count = cf_dict_get_count(properties);
    if cf_count > 0 && cf_count <= 256 {
        let n = cf_count as usize;
        let mut keys = vec![std::ptr::null::<c_void>(); n];
        let mut vals = vec![std::ptr::null::<c_void>(); n];
        cf_dictionary_get_keys_and_values(properties, keys.as_mut_ptr(), vals.as_mut_ptr());
        for i in 0..n {
            if let Some(kname) = read_dict_key_string(keys[i]) {
                apply_kv(&kname, vals[i]);
            }
        }
    } else if let Some(pairs) = nsdict_to_pairs(properties) {
        // 2. Try Foundation NSDictionary*
        for (k, v) in pairs {
            if let Some(kname) = read_dict_key_string(k as *const c_void) {
                apply_kv(&kname, v as *const c_void);
            }
        }
    } else if is_objc_instance(properties) {
        // 3. Fallback: ObjC [properties objectForKey:@"IOSurface..."]
        for key in [
            "IOSurfaceWidth",
            "IOSurfaceHeight",
            "IOSurfaceBytesPerElement",
            "IOSurfaceBytesPerRow",
            "IOSurfacePixelFormat",
            "IOSurfaceAllocSize",
        ] {
            let nsk = nsstring_from_str(key);
            let v = objc_msgSend(properties as *mut c_void, intern_sel("objectForKey:"), nsk as usize, 0, 0, 0);
            if !v.is_null() {
                apply_kv(key, v as *const c_void);
            }
        }
    }

    (width, height, bpe, bpr, pixel_format, alloc_size)
}

/// `kVTCouldNotFindVideoDecoderErr`.
const VT_COULD_NOT_FIND_DECODER: i32 = -12906;

/// `VTDecompressionSessionCreate`: no VideoToolbox decoder is available on Linux yet, so
/// sessions are refused with `kVTCouldNotFindVideoDecoderErr`, as macOS does for an
/// unsupported format. Apps (Chromium, WebKit, AVFoundation users) then use their software
/// decoders instead of feeding frames to a session that would never output images.
pub extern "C" fn vt_decompression_session_create(
    _allocator: *const c_void,
    _video_format_desc: *const c_void,
    _decoder_spec: *const c_void,
    _dest_image_attrs: *const c_void,
    _output_callback: *const c_void,
    session_out: *mut *mut c_void,
) -> i32 {
    if session_out.is_null() {
        return -12900; // kVTParameterErr
    }
    unsafe { *session_out = std::ptr::null_mut(); }
    VT_COULD_NOT_FIND_DECODER
}

/// `VTIsHardwareDecodeSupported(codecType)`: no hardware decode path is wired up.
pub extern "C" fn vt_is_hardware_decode_supported(_codec_type: u32) -> bool {
    false
}

/// `VTRegisterSupplementalVideoDecoderIfAvailable(codecType)`: makes an OS-supplied
/// decoder for a non-built-in codec (VP9, AV1) visible to decompression sessions. The
/// supplemental decoders are macOS system bundles; none are installed here, so there is
/// nothing to register and sessions keep reporting the codec as unsupported.
pub extern "C" fn vt_register_supplemental_video_decoder_if_available(_codec_type: u32) {}

pub extern "C" fn vt_decompression_session_decode_frame(
    session: *mut c_void,
    _sample_buffer: *const c_void,
    _decode_flags: u32,
    _source_frame_refcon: *mut c_void,
    info_flags_out: *mut u32,
) -> i32 {
    if session.is_null() {
        return -12900;
    }
    let s = unsafe { &*(session as *const VTDecompressionSession) };
    if !s.valid.load(Ordering::Acquire) {
        return -12903; // kVTInvalidSessionErr
    }
    s.frames_decoded.fetch_add(1, Ordering::Relaxed);
    if !info_flags_out.is_null() {
        unsafe { *info_flags_out = 0; }
    }
    0
}

pub extern "C" fn vt_decompression_session_invalidate(session: *mut c_void) {
    if !session.is_null() {
        let s = unsafe { &*(session as *const VTDecompressionSession) };
        s.valid.store(false, Ordering::Release);
    }
}

pub extern "C" fn iosurface_create(properties: *const c_void) -> *mut c_void {
    let (w, h, bpe, bpr, fmt, alloc_sz) = parse_iosurface_properties(properties);
    let ptr = Box::into_raw(Box::new(IoSurfaceHandle::with_params(w, h, bpe, bpr, fmt, alloc_sz))) as *mut c_void;
    iosurface_bump_cpu_gen(ptr as usize);
    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
        static CR_LOG: AtomicU64 = AtomicU64::new(0);
        let n = CR_LOG.fetch_add(1, Ordering::Relaxed);
        if n < 8 {
            eprintln!("[metal-iosurf] create#{n} props={properties:?} -> surf={ptr:?} {w}x{h} bpe={bpe} bpr={bpr} fmt={fmt:#x}");
        }
    }
    ptr
}

pub extern "C" fn iosurface_get_width(surf: *const c_void) -> usize {
    if surf.is_null() { 0 } else { unsafe { (*(surf as *const IoSurfaceHandle)).width as usize } }
}

pub extern "C" fn iosurface_get_height(surf: *const c_void) -> usize {
    if surf.is_null() { 0 } else { unsafe { (*(surf as *const IoSurfaceHandle)).height as usize } }
}

pub extern "C" fn iosurface_get_bytes_per_row(surf: *const c_void) -> usize {
    if surf.is_null() { 0 } else { unsafe { (*(surf as *const IoSurfaceHandle)).bytes_per_row as usize } }
}

pub extern "C" fn iosurface_get_base_address(surf: *mut c_void) -> *mut c_void {
    if (surf as usize) < 0x1000 {
        std::ptr::null_mut()
    } else {
        iosurface_bump_cpu_gen(surf as usize);
        unsafe { (*(surf as *mut IoSurfaceHandle)).base_ptr as *mut c_void }
    }
}

pub extern "C" fn iosurface_lock(surf: *mut c_void, _options: u32, _seed: *mut u32) -> i32 {
    if (surf as usize) < 0x1000 { return -1; }
    unsafe { (*(surf as *const IoSurfaceHandle)).locked.store(true, Ordering::Release); }
    0
}

pub extern "C" fn iosurface_unlock(surf: *mut c_void, _options: u32, _seed: *mut u32) -> i32 {
    if (surf as usize) < 0x1000 { return -1; }
    unsafe { (*(surf as *const IoSurfaceHandle)).locked.store(false, Ordering::Release); }
    iosurface_bump_cpu_gen(surf as usize);
    0
}

pub extern "C" fn iosurface_get_id(surf: *const c_void) -> u32 {
    if (surf as usize) < 0x1000 { 0 } else { unsafe { (*(surf as *const IoSurfaceHandle)).id } }
}

pub extern "C" fn iosurface_get_pixel_format(surf: *const c_void) -> u32 {
    if (surf as usize) < 0x1000 { 0 } else { unsafe { (*(surf as *const IoSurfaceHandle)).pixel_format } }
}

pub extern "C" fn iosurface_get_alloc_size(surf: *const c_void) -> usize {
    if (surf as usize) < 0x1000 { 0 } else { unsafe { (*(surf as *const IoSurfaceHandle)).alloc_size as usize } }
}

pub extern "C" fn iosurface_get_bytes_per_element(surf: *const c_void) -> usize {
    if (surf as usize) < 0x1000 { 0 } else { unsafe { (*(surf as *const IoSurfaceHandle)).bytes_per_element as usize } }
}

pub extern "C" fn iosurface_get_plane_count(_surf: *const c_void) -> usize {
    0
}

pub extern "C" fn iosurface_get_width_of_plane(surf: *const c_void, _plane: usize) -> usize {
    iosurface_get_width(surf)
}

pub extern "C" fn iosurface_get_height_of_plane(surf: *const c_void, _plane: usize) -> usize {
    iosurface_get_height(surf)
}

pub extern "C" fn iosurface_get_bytes_per_row_of_plane(surf: *const c_void, _plane: usize) -> usize {
    iosurface_get_bytes_per_row(surf)
}

pub extern "C" fn iosurface_get_bytes_per_element_of_plane(surf: *const c_void, _plane: usize) -> usize {
    iosurface_get_bytes_per_element(surf)
}

pub extern "C" fn iosurface_get_base_address_of_plane(surf: *mut c_void, _plane: usize) -> *mut c_void {
    iosurface_get_base_address(surf)
}

/// Export an `IOSurfaceRef`'s shared memfd as a real cross-process Mach fileport (`IOSurfaceCreateMachPort`).
pub extern "C" fn iosurface_create_mach_port(surf: *const c_void) -> u32 {
    if iosurface_info(surf as usize).is_none() {
        return 0;
    }
    let s = unsafe { &*(surf as *const IoSurfaceHandle) };
    if s.fd < 0 {
        return 0;
    }
    let mut port: u32 = 0;
    let rc = fileport_makeport(s.fd, &mut port);
    if rc != 0 || port == 0 {
        let dup_fd = unsafe { dup(s.fd) };
        if dup_fd >= 0 {
            port = NEXT_FALLBACK_PORT.fetch_add(1, Ordering::Relaxed);
            fallback_port_map().lock().unwrap_or_else(|e| e.into_inner()).insert(port, dup_fd);
        }
    }
    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
        static MP_LOG: AtomicU64 = AtomicU64::new(0);
        let n = MP_LOG.fetch_add(1, Ordering::Relaxed);
        if n < 5 {
            eprintln!(
                "[metal-iosurf] IOSurfaceCreateMachPort surf={:#x} id={} {}x{} fd={} -> port={:#x} (broker_rc={})",
                surf as usize, s.id, s.width, s.height, s.fd, port, rc
            );
        }
    }
    port
}

/// Map a cross-process Mach fileport back into a live zero-copy `IoSurfaceHandle` (`IOSurfaceLookupFromMachPort`).
pub extern "C" fn iosurface_lookup_from_mach_port(port: u32) -> *mut c_void {
    if port == 0 {
        return std::ptr::null_mut();
    }
    let mut fd = fileport_makefd(port);
    if fd < 0 {
        let saved = fallback_port_map().lock().unwrap_or_else(|e| e.into_inner()).get(&port).copied();
        if let Some(sfd) = saved {
            fd = unsafe { dup(sfd) };
        }
    }
    if fd < 0 {
        return std::ptr::null_mut();
    }
    let file_len = unsafe { lseek(fd, 0, SEEK_END) };
    if file_len < IOSURFACE_SHM_HEADER_BYTES as i64 {
        unsafe { close(fd); }
        return std::ptr::null_mut();
    }
    let map_len = file_len as usize;
    let map_ptr = unsafe {
        mmap(std::ptr::null_mut(), map_len, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0)
    };
    if map_ptr.is_null() || map_ptr as isize == -1 {
        unsafe { close(fd); }
        return std::ptr::null_mut();
    }
    let hdr = unsafe { *(map_ptr as *const IoSurfaceShmHeader) };
    let needed = (hdr.bytes_per_row as usize).saturating_mul(hdr.height as usize);
    if hdr.magic != IOSURFACE_HANDLE_MAGIC
        || hdr.width == 0
        || hdr.width > 16384
        || hdr.height == 0
        || hdr.height > 16384
        || hdr.bytes_per_element == 0
        || hdr.bytes_per_element > 16
        || (hdr.alloc_size as usize) < needed
        || IOSURFACE_SHM_HEADER_BYTES.saturating_add(hdr.alloc_size as usize) > map_len
    {
        unsafe {
            munmap(map_ptr, map_len);
            close(fd);
        }
        return std::ptr::null_mut();
    }
    let base_ptr = unsafe { (map_ptr as *mut u8).add(IOSURFACE_SHM_HEADER_BYTES) };
    let handle = Box::into_raw(Box::new(IoSurfaceHandle {
        magic: IOSURFACE_HANDLE_MAGIC,
        width: hdr.width,
        height: hdr.height,
        bytes_per_element: hdr.bytes_per_element,
        bytes_per_row: hdr.bytes_per_row,
        pixel_format: hdr.pixel_format,
        alloc_size: hdr.alloc_size,
        base_ptr,
        map_len,
        fd,
        id: hdr.id,
        locked: AtomicBool::new(false),
    })) as *mut c_void;
    iosurface_bump_cpu_gen(handle as usize);
    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
        static LOOKUP_LOG: AtomicU64 = AtomicU64::new(0);
        let n = LOOKUP_LOG.fetch_add(1, Ordering::Relaxed);
        if n < 5 {
            eprintln!(
                "[metal-iosurf] IOSurfaceLookupFromMachPort port={:#x} fd={} -> surf={:#x} id={} {}x{} bpr={}",
                port, fd, handle as usize, hdr.id, hdr.width, hdr.height, hdr.bytes_per_row
            );
        }
    }
    handle
}
