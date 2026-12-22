//! Thin calls into the CoreVideo implementation (resolved by symbol, so whichever CoreVideo is
//! linked is the one used): CVPixelBuffer width/height/format/planes and creation.

#![allow(dead_code)]

use crate::frameworks::corefoundation::cf::CFTypeRef;
use std::sync::Mutex;

fn sym(name: &str) -> u64 {
    static CACHE: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, a)) = g.iter().find(|(n, _)| n == name) {
        return *a;
    }
    let a = crate::frameworks::corevideo::resolve(&format!("_{name}")).unwrap_or(0);
    g.push((name.to_string(), a));
    a
}

macro_rules! call {
    ($name:expr, fn($($t:ty),*) -> $r:ty, $default:expr, $($a:expr),*) => {{
        let f = sym($name);
        if f == 0 { $default } else {
            let f: unsafe extern "C" fn($($t),*) -> $r = unsafe { std::mem::transmute(f) };
            unsafe { f($($a),*) }
        }
    }};
}

pub fn available() -> bool {
    sym("CVPixelBufferCreate") != 0
}
pub fn width(b: CFTypeRef) -> usize {
    call!("CVPixelBufferGetWidth", fn(*const u8) -> usize, 0, b as *const u8)
}
pub fn height(b: CFTypeRef) -> usize {
    call!("CVPixelBufferGetHeight", fn(*const u8) -> usize, 0, b as *const u8)
}
pub fn pixel_format(b: CFTypeRef) -> u32 {
    call!("CVPixelBufferGetPixelFormatType", fn(*const u8) -> u32, 0, b as *const u8)
}
pub fn plane_count(b: CFTypeRef) -> usize {
    call!("CVPixelBufferGetPlaneCount", fn(*const u8) -> usize, 0, b as *const u8)
}
pub fn base(b: CFTypeRef, plane: usize) -> *mut u8 {
    if plane_count(b) > 0 {
        call!("CVPixelBufferGetBaseAddressOfPlane", fn(*const u8, usize) -> *mut u8, std::ptr::null_mut(), b as *const u8, plane)
    } else {
        call!("CVPixelBufferGetBaseAddress", fn(*const u8) -> *mut u8, std::ptr::null_mut(), b as *const u8)
    }
}
pub fn bytes_per_row(b: CFTypeRef, plane: usize) -> usize {
    if plane_count(b) > 0 {
        call!("CVPixelBufferGetBytesPerRowOfPlane", fn(*const u8, usize) -> usize, 0, b as *const u8, plane)
    } else {
        call!("CVPixelBufferGetBytesPerRow", fn(*const u8) -> usize, 0, b as *const u8)
    }
}
pub fn plane_width(b: CFTypeRef, plane: usize) -> usize {
    call!("CVPixelBufferGetWidthOfPlane", fn(*const u8, usize) -> usize, 0, b as *const u8, plane)
}
pub fn plane_height(b: CFTypeRef, plane: usize) -> usize {
    call!("CVPixelBufferGetHeightOfPlane", fn(*const u8, usize) -> usize, 0, b as *const u8, plane)
}
pub fn lock_base(b: CFTypeRef) {
    call!("CVPixelBufferLockBaseAddress", fn(*const u8, u64) -> i32, 0, b as *const u8, 1);
}
pub fn unlock_base(b: CFTypeRef) {
    call!("CVPixelBufferUnlockBaseAddress", fn(*const u8, u64) -> i32, 0, b as *const u8, 1);
}
pub fn iosurface(b: CFTypeRef) -> CFTypeRef {
    call!("CVPixelBufferGetIOSurface", fn(*const u8) -> CFTypeRef, std::ptr::null(), b as *const u8)
}
pub fn retain(b: CFTypeRef) -> CFTypeRef {
    call!("CVPixelBufferRetain", fn(*const u8) -> *const u8, b as *const u8, b as *const u8) as CFTypeRef
}
pub fn release(b: CFTypeRef) {
    call!("CVPixelBufferRelease", fn(*const u8) -> (), (), b as *const u8);
}

/// New BGRA pixel buffer holding a copy of `data` (rows of `stride` bytes).
pub fn create_bgra(w: usize, h: usize, data: &[u8], stride: usize) -> CFTypeRef {
    let mut out: *mut u8 = std::ptr::null_mut();
    let f = sym("CVPixelBufferCreateWithBytes");
    if f == 0 {
        return std::ptr::null();
    }
    let f: unsafe extern "C" fn(*mut u8, usize, usize, u32, *mut u8, usize, usize, *mut u8, *mut u8, *mut *mut u8) -> i32 = unsafe { std::mem::transmute(f) };
    let r = unsafe { f(std::ptr::null_mut(), w, h, fourcc(b"BGRA"), data.as_ptr() as *mut u8, stride, 0, std::ptr::null_mut(), std::ptr::null_mut(), &mut out) };
    if r == 0 { out as CFTypeRef } else { std::ptr::null() }
}

/// New planar pixel buffer (NV12 `420v`/`420f`, or 3-plane `y420`) with copies of the plane bytes.
pub fn create_planar(w: usize, h: usize, fmt: u32, planes: &[(&[u8], usize, usize, usize)]) -> CFTypeRef {
    let f = sym("CVPixelBufferCreateWithPlanarBytes");
    if f == 0 || planes.is_empty() || planes.len() > 3 {
        return std::ptr::null();
    }
    let f: unsafe extern "C" fn(*mut u8, usize, usize, u32, *mut u8, usize, usize, *mut *mut u8, *const usize, *const usize, *const usize, usize, *mut u8, *mut u8, *mut *mut u8) -> i32 = unsafe { std::mem::transmute(f) };
    let mut bases: Vec<*mut u8> = planes.iter().map(|p| p.0.as_ptr() as *mut u8).collect();
    let widths: Vec<usize> = planes.iter().map(|p| p.1).collect();
    let heights: Vec<usize> = planes.iter().map(|p| p.2).collect();
    let strides: Vec<usize> = planes.iter().map(|p| p.3).collect();
    let mut out: *mut u8 = std::ptr::null_mut();
    let r = unsafe { f(std::ptr::null_mut(), w, h, fmt, std::ptr::null_mut(), 0, planes.len(), bases.as_mut_ptr(), widths.as_ptr(), heights.as_ptr(), strides.as_ptr(), 0, std::ptr::null_mut(), std::ptr::null_mut(), &mut out) };
    if r == 0 { out as CFTypeRef } else { std::ptr::null() }
}

pub const fn fourcc(s: &[u8; 4]) -> u32 {
    ((s[0] as u32) << 24) | ((s[1] as u32) << 16) | ((s[2] as u32) << 8) | (s[3] as u32)
}
pub const PF_BGRA: u32 = fourcc(b"BGRA");
pub const PF_NV12_VIDEO: u32 = fourcc(b"420v");
pub const PF_NV12_FULL: u32 = fourcc(b"420f");
pub const PF_P010_VIDEO: u32 = fourcc(b"x420");
pub const PF_P010_FULL: u32 = fourcc(b"xf20");
pub const PF_P010_ALT: u32 = fourcc(b"p420");
pub const PF_I420: u32 = fourcc(b"y420");
pub const PF_I420_FULL: u32 = fourcc(b"f420");
pub const PF_ARGB: u32 = 0x20;
pub const PF_32RGBA: u32 = fourcc(b"RGBA");
pub const PF_2VUY: u32 = fourcc(b"2vuy");
pub const PF_YUY2: u32 = fourcc(b"yuvs");

/// New packed pixel buffer (2vuy, yuvs, ARGB, RGBA...) holding a copy of `data`.
pub fn create_packed(w: usize, h: usize, fmt: u32, data: &[u8], stride: usize) -> CFTypeRef {
    let mut out: *mut u8 = std::ptr::null_mut();
    let f = sym("CVPixelBufferCreateWithBytes");
    if f == 0 {
        return std::ptr::null();
    }
    let f: unsafe extern "C" fn(*mut u8, usize, usize, u32, *mut u8, usize, usize, *mut u8, *mut u8, *mut *mut u8) -> i32 = unsafe { std::mem::transmute(f) };
    let r = unsafe { f(std::ptr::null_mut(), w, h, fmt, data.as_ptr() as *mut u8, stride, 0, std::ptr::null_mut(), std::ptr::null_mut(), &mut out) };
    if r == 0 { out as CFTypeRef } else { std::ptr::null() }
}

/// Whether CVPixelBufferRetain/Release really count (a retained buffer survives one release).
pub fn refcounted() -> bool {
    static R: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *R.get_or_init(|| {
        if !available() {
            return false;
        }
        let b = create_bgra(2, 2, &[0u8; 16], 8);
        if b.is_null() {
            return false;
        }
        retain(b);
        release(b);
        let alive = width(b) == 2;
        if alive {
            release(b);
        }
        alive
    })
}
