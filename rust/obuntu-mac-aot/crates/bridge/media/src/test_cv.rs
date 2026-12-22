//! Planar pixel buffers for the unit tests, behind CoreVideo's names. The CoreVideo in this
//! tree stores packed formats only; these tests also cover the paths used with planar ones.
//! `tests/corevideo.rs` runs against the real one.

use crate::cv;
use obuntu_bridge_audio::cf::CFTypeRef;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Buffer {
    refs: AtomicUsize,
    w: usize,
    h: usize,
    format: u32,
    /// (memory, bytes per row, rows)
    planes: Vec<(Vec<u8>, usize, usize)>,
}

fn b<'a>(p: CFTypeRef) -> &'a Buffer {
    unsafe { &*(p as *const Buffer) }
}

extern "C" fn create(_a: CFTypeRef, w: usize, h: usize, format: u32, _attrs: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let shape: Vec<(usize, usize)> = match format {
        cv::PF_NV12_VIDEO | cv::PF_NV12_FULL => vec![(w, h), (cw * 2, ch)],
        cv::PF_P010_VIDEO | cv::PF_P010_FULL => vec![(w * 2, h), (cw * 4, ch)],
        cv::PF_I420 | cv::PF_I420_FULL => vec![(w, h), (cw, ch), (cw, ch)],
        cv::PF_2VUY | cv::PF_YUY2 => vec![(cw * 4, h)],
        cv::PF_BGRA | cv::PF_ARGB | cv::PF_32RGBA => vec![(w * 4, h)],
        _ => return -6680, // kCVReturnInvalidPixelFormat
    };
    // Rows padded to 64 bytes, as real pixel buffers have them.
    let planes = shape.into_iter().map(|(row, rows)| (vec![0; row.next_multiple_of(64) * rows], row.next_multiple_of(64), rows)).collect();
    unsafe { *out = Box::into_raw(Box::new(Buffer { refs: AtomicUsize::new(1), w, h, format, planes })) as CFTypeRef };
    0
}
extern "C" fn retain(p: CFTypeRef) -> CFTypeRef {
    if !p.is_null() {
        b(p).refs.fetch_add(1, Ordering::SeqCst);
    }
    p
}
extern "C" fn release(p: CFTypeRef) {
    if !p.is_null() && b(p).refs.fetch_sub(1, Ordering::SeqCst) == 1 {
        drop(unsafe { Box::from_raw(p as *mut Buffer) });
    }
}
extern "C" fn width(p: CFTypeRef) -> usize {
    b(p).w
}
extern "C" fn height(p: CFTypeRef) -> usize {
    b(p).h
}
extern "C" fn format(p: CFTypeRef) -> u32 {
    b(p).format
}
extern "C" fn plane_count(p: CFTypeRef) -> usize {
    Some(b(p).planes.len()).filter(|n| *n > 1).unwrap_or(0)
}
extern "C" fn plane_base(p: CFTypeRef, i: usize) -> *const u8 {
    b(p).planes[i].0.as_ptr()
}
extern "C" fn plane_stride(p: CFTypeRef, i: usize) -> usize {
    b(p).planes[i].1
}
extern "C" fn plane_height(p: CFTypeRef, i: usize) -> usize {
    b(p).planes[i].2
}
extern "C" fn base(p: CFTypeRef) -> *const u8 {
    plane_base(p, 0)
}
extern "C" fn stride(p: CFTypeRef) -> usize {
    plane_stride(p, 0)
}
extern "C" fn lock(_p: CFTypeRef, _flags: u64) -> i32 {
    0
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    syms.retain(|n, _| !n.starts_with("_CVPixelBuffer"));
    let entries: &[(&'static str, *const ())] = &[
        ("_CVPixelBufferCreate", create as *const ()),
        ("_CVPixelBufferRetain", retain as *const ()),
        ("_CVPixelBufferRelease", release as *const ()),
        ("_CVPixelBufferGetWidth", width as *const ()),
        ("_CVPixelBufferGetHeight", height as *const ()),
        ("_CVPixelBufferGetPixelFormatType", format as *const ()),
        ("_CVPixelBufferGetPlaneCount", plane_count as *const ()),
        ("_CVPixelBufferGetBaseAddressOfPlane", plane_base as *const ()),
        ("_CVPixelBufferGetBytesPerRowOfPlane", plane_stride as *const ()),
        ("_CVPixelBufferGetHeightOfPlane", plane_height as *const ()),
        ("_CVPixelBufferGetBaseAddress", base as *const ()),
        ("_CVPixelBufferGetBytesPerRow", stride as *const ()),
        ("_CVPixelBufferLockBaseAddress", lock as *const ()),
        ("_CVPixelBufferUnlockBaseAddress", lock as *const ()),
    ];
    syms.extend(entries.iter().map(|&(name, f)| (name, f as usize)));
}
