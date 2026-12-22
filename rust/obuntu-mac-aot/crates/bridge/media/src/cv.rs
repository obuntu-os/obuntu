//! Pixel buffers, through CoreVideo's own entry points.
//!
//! CoreVideo lives in another crate; its functions are looked up by symbol name in the table
//! this crate is registered into, so features it gains (planar formats, attachments, pools)
//! are used without this module knowing how a pixel buffer is laid out.

use obuntu_bridge_audio::cf::{self, CFTypeRef};
use obuntu_bridge_audio::types::fourcc;
use std::collections::HashMap;
use std::sync::OnceLock;

static TABLE: OnceLock<HashMap<&'static str, usize>> = OnceLock::new();

pub fn attach(syms: &HashMap<&'static str, usize>) {
    TABLE.get_or_init(|| syms.iter().filter(|(n, _)| n.starts_with("_CV")).map(|(n, f)| (*n, *f)).collect());
}

fn table() -> &'static HashMap<&'static str, usize> {
    #[cfg(test)]
    crate::tests::syms();
    TABLE.get_or_init(|| {
        let mut syms = HashMap::new();
        obuntu_bridge_cg::register_symbols(&mut syms);
        syms.retain(|n, _| n.starts_with("_CV"));
        syms
    })
}

macro_rules! call {
    ($name:literal, fn($($t:ty),*) $(-> $r:ty)?, $($a:expr),*) => {
        table().get($name).map(|f| {
            let f: unsafe extern "C" fn($($t),*) $(-> $r)? = unsafe { std::mem::transmute(*f) };
            unsafe { f($($a),*) }
        })
    };
}

pub const PF_BGRA: u32 = fourcc(b"BGRA");
pub const PF_NV12_VIDEO: u32 = fourcc(b"420v");
pub const PF_NV12_FULL: u32 = fourcc(b"420f");
pub const PF_P010_VIDEO: u32 = fourcc(b"x420");
pub const PF_P010_FULL: u32 = fourcc(b"xf20");
pub const PF_I420: u32 = fourcc(b"y420");
pub const PF_I420_FULL: u32 = fourcc(b"f420");
pub const PF_ARGB: u32 = 0x20;
pub const PF_32RGBA: u32 = fourcc(b"RGBA");
pub const PF_2VUY: u32 = fourcc(b"2vuy");
pub const PF_YUY2: u32 = fourcc(b"yuvs");

/// Planes a format is stored in (1 for packed formats).
pub fn planes_of(format: u32) -> usize {
    match format {
        PF_NV12_VIDEO | PF_NV12_FULL | PF_P010_VIDEO | PF_P010_FULL => 2,
        PF_I420 | PF_I420_FULL => 3,
        _ => 1,
    }
}

pub fn width(b: CFTypeRef) -> usize {
    call!("_CVPixelBufferGetWidth", fn(CFTypeRef) -> usize, b).unwrap_or(0)
}
pub fn height(b: CFTypeRef) -> usize {
    call!("_CVPixelBufferGetHeight", fn(CFTypeRef) -> usize, b).unwrap_or(0)
}
pub fn pixel_format(b: CFTypeRef) -> u32 {
    call!("_CVPixelBufferGetPixelFormatType", fn(CFTypeRef) -> u32, b).unwrap_or(0)
}
/// 0 for a packed buffer.
pub fn plane_count(b: CFTypeRef) -> usize {
    call!("_CVPixelBufferGetPlaneCount", fn(CFTypeRef) -> usize, b).unwrap_or(0)
}
pub fn base(b: CFTypeRef, plane: usize) -> *mut u8 {
    if plane_count(b) > 0 {
        call!("_CVPixelBufferGetBaseAddressOfPlane", fn(CFTypeRef, usize) -> *mut u8, b, plane)
    } else {
        call!("_CVPixelBufferGetBaseAddress", fn(CFTypeRef) -> *mut u8, b)
    }
    .unwrap_or(std::ptr::null_mut())
}
pub fn bytes_per_row(b: CFTypeRef, plane: usize) -> usize {
    if plane_count(b) > 0 {
        call!("_CVPixelBufferGetBytesPerRowOfPlane", fn(CFTypeRef, usize) -> usize, b, plane)
    } else {
        call!("_CVPixelBufferGetBytesPerRow", fn(CFTypeRef) -> usize, b)
    }
    .unwrap_or(0)
}
pub fn plane_height(b: CFTypeRef, plane: usize) -> usize {
    if plane_count(b) == 0 {
        return height(b);
    }
    call!("_CVPixelBufferGetHeightOfPlane", fn(CFTypeRef, usize) -> usize, b, plane).unwrap_or(0)
}

const READ_ONLY: u64 = 1;
pub fn lock_base(b: CFTypeRef, writing: bool) -> bool {
    call!("_CVPixelBufferLockBaseAddress", fn(CFTypeRef, u64) -> i32, b, if writing { 0 } else { READ_ONLY }) == Some(0)
}
pub fn unlock_base(b: CFTypeRef, wrote: bool) {
    call!("_CVPixelBufferUnlockBaseAddress", fn(CFTypeRef, u64) -> i32, b, if wrote { 0 } else { READ_ONLY });
}
pub fn retain(b: CFTypeRef) -> CFTypeRef {
    call!("_CVPixelBufferRetain", fn(CFTypeRef) -> CFTypeRef, b);
    b
}
pub fn release(b: CFTypeRef) {
    call!("_CVPixelBufferRelease", fn(CFTypeRef), b);
}

/// The surface layers draw (owned by the buffer), or null.
pub fn iosurface(b: CFTypeRef) -> CFTypeRef {
    call!("_CVPixelBufferGetIOSurface", fn(CFTypeRef) -> CFTypeRef, b).unwrap_or(std::ptr::null())
}

/// A new pixel buffer, or null when CoreVideo cannot store `format`.
pub fn create(w: usize, h: usize, format: u32) -> CFTypeRef {
    let mut out: CFTypeRef = std::ptr::null();
    let r = call!(
        "_CVPixelBufferCreate",
        fn(CFTypeRef, usize, usize, u32, CFTypeRef, *mut CFTypeRef) -> i32,
        std::ptr::null(), w, h, format, std::ptr::null(), &mut out
    );
    if r != Some(0) || out.is_null() {
        return std::ptr::null();
    }
    if plane_count(out).max(1) != planes_of(format) {
        release(out);
        return std::ptr::null();
    }
    out
}

/// A buffer pool, or null when CoreVideo has none.
pub fn create_pool(w: usize, h: usize, format: u32) -> CFTypeRef {
    let attrs = cf::dict_owned(vec![("Width", cf::num_i64(w as i64)), ("Height", cf::num_i64(h as i64)), ("PixelFormatType", cf::num_i64(format as i64))]);
    let mut pool: CFTypeRef = std::ptr::null();
    call!("_CVPixelBufferPoolCreate", fn(CFTypeRef, CFTypeRef, CFTypeRef, *mut CFTypeRef) -> i32, std::ptr::null(), std::ptr::null(), attrs, &mut pool);
    cf::release(attrs);
    pool
}

/// Whether CoreVideo can store `format`.
pub fn supports(format: u32) -> bool {
    let b = create(16, 16, format);
    if b.is_null() {
        return false;
    }
    release(b);
    true
}

/// A new pixel buffer holding a copy of `planes`, given as `(bytes, bytes per row)`.
pub fn create_with_planes(w: usize, h: usize, format: u32, planes: &[(&[u8], usize)]) -> CFTypeRef {
    let b = create(w, h, format);
    if b.is_null() || planes.len() != planes_of(format) || !lock_base(b, true) {
        release(b);
        return std::ptr::null();
    }
    for (i, (src, stride)) in planes.iter().enumerate() {
        let (dst, dst_stride) = (base(b, i), bytes_per_row(b, i));
        let row = (*stride).min(dst_stride);
        for y in 0..plane_height(b, i) {
            let Some(line) = src.get(y * stride..y * stride + row).or_else(|| src.get(y * stride..)) else { break };
            unsafe { std::ptr::copy_nonoverlapping(line.as_ptr(), dst.add(y * dst_stride), line.len()) };
        }
    }
    unlock_base(b, true);
    b
}

/// Copies of a buffer's planes as `(bytes, bytes per row)`.
pub fn copy_planes(b: CFTypeRef) -> Option<Vec<(Vec<u8>, usize)>> {
    if !lock_base(b, false) {
        return None;
    }
    let planes = (0..plane_count(b).max(1)).map(|i| {
        let (p, stride, rows) = (base(b, i), bytes_per_row(b, i), plane_height(b, i));
        (!p.is_null()).then(|| (unsafe { std::slice::from_raw_parts(p, stride * rows) }.to_vec(), stride))
    });
    let planes = planes.collect();
    unlock_base(b, false);
    planes
}

pub fn set_attachment(b: CFTypeRef, key: &str, value: CFTypeRef, mode: u32) {
    let k = cf::str_new(key);
    call!("_CVBufferSetAttachment", fn(CFTypeRef, CFTypeRef, CFTypeRef, u32), b, k, value, mode);
    cf::release(k);
}
pub fn get_attachment(b: CFTypeRef, key: &str) -> Option<(CFTypeRef, u32)> {
    let k = cf::str_new(key);
    let mut mode = 0u32;
    let v = call!("_CVBufferGetAttachment", fn(CFTypeRef, CFTypeRef, *mut u32) -> CFTypeRef, b, k, &mut mode);
    cf::release(k);
    v.filter(|v| !v.is_null()).map(|v| (v, mode))
}
pub fn remove_attachment(b: CFTypeRef, key: &str) {
    let k = cf::str_new(key);
    call!("_CVBufferRemoveAttachment", fn(CFTypeRef, CFTypeRef), b, k);
    cf::release(k);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_rows_between_strides() {
        // 3x2 BGRA, source rows padded to 20 bytes.
        let src: Vec<u8> = (0..40).collect();
        let b = create_with_planes(3, 2, PF_BGRA, &[(&src, 20)]);
        assert_eq!((width(b), height(b), pixel_format(b)), (3, 2, PF_BGRA));
        let planes = copy_planes(b).unwrap();
        let (got, stride) = &planes[0];
        assert_eq!(got[..12], src[..12]);
        assert_eq!(got[*stride..stride + 12], src[20..32]);
        release(b);
    }
}
