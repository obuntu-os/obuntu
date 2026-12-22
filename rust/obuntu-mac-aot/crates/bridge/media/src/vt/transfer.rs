//! `VTPixelTransferSession`: scaling and format conversion between pixel buffers.

use super::codec::Scaler;
use super::props::{Props, Spec};
use super::*;
use crate::obj::{self, lock, Kind};
use std::sync::Mutex;

pub const PROPERTIES: &[Spec] = &[("ScalingMode", "CFString", true), ("DestinationYCbCrMatrix", "CFString", true), ("RealTime", "CFBoolean", true)];

pub struct Session {
    pub props: Props,
    /// `None` once invalidated.
    scaler: Mutex<Option<Scaler>>,
}

/// libswscale's number for a YCbCr matrix name.
fn matrix(name: &str) -> Option<i32> {
    match name {
        "ITU_R_709_2" => Some(1),
        "ITU_R_601_4" => Some(5),
        "SMPTE_240M_1995" => Some(7),
        "ITU_R_2020" => Some(9),
        _ => None,
    }
}

pub fn accepts(key: &str, value: CFTypeRef) -> bool {
    let text = cf::str_text(value).unwrap_or_default();
    match key {
        "ScalingMode" => matches!(text.as_str(), "Normal" | "CropSourceToCleanAperture" | "Letterbox" | "Trim"),
        "DestinationYCbCrMatrix" => matrix(&text).is_some(),
        _ => true,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

/// The centred part of `(w, h)` with the proportions of `(aw, ah)`, on even pixels.
pub fn fit(w: usize, h: usize, aw: usize, ah: usize) -> Rect {
    let (fw, fh) = if w * ah > h * aw { (h * aw / ah, h) } else { (w, w * ah / aw) };
    let (fw, fh) = ((fw & !1).max(2).min(w), (fh & !1).max(2).min(h));
    Rect { x: ((w - fw) / 2) & !1, y: ((h - fh) / 2) & !1, w: fw, h: fh }
}

/// Byte offset of pixel `(x, y)` (both even) in each plane.
fn plane_offset(ff: i32, plane: usize, x: usize, y: usize, stride: usize) -> usize {
    let (dx, dy) = match (ff, plane) {
        (pix::NV12, 0) | (pix::YUV420P, 0) => (x, y),
        (pix::NV12, _) => (x, y / 2),
        (pix::P010LE, 0) => (x * 2, y),
        (pix::P010LE, _) => (x * 2, y / 2),
        (pix::YUV420P, _) => (x / 2, y / 2),
        (pix::UYVY422 | pix::YUYV422, _) => (x * 2, y),
        _ => (x * 4, y),
    };
    dy * stride + dx
}

/// Fills a locked buffer with black.
fn fill_black(b: CFTypeRef, ff: i32, full: bool) {
    let y = if full { 0u8 } else { 16 };
    for i in 0..cv::plane_count(b).max(1) {
        let (p, len) = (cv::base(b, i), cv::bytes_per_row(b, i) * cv::plane_height(b, i));
        let bytes = unsafe { std::slice::from_raw_parts_mut(p, len) };
        match (ff, i) {
            (pix::NV12 | pix::YUV420P, 0) => bytes.fill(y),
            (pix::NV12 | pix::YUV420P, _) => bytes.fill(128),
            // 10 bits in the high end of little-endian 16-bit samples.
            (pix::P010LE, 0) => bytes.chunks_exact_mut(2).for_each(|c| c.copy_from_slice(&[0, y])),
            (pix::P010LE, _) => bytes.chunks_exact_mut(2).for_each(|c| c.copy_from_slice(&[0, 128])),
            (pix::UYVY422, _) => bytes.chunks_exact_mut(2).for_each(|c| c.copy_from_slice(&[128, y])),
            (pix::YUYV422, _) => bytes.chunks_exact_mut(2).for_each(|c| c.copy_from_slice(&[y, 128])),
            (pix::ARGB, _) => bytes.chunks_exact_mut(4).for_each(|c| c.copy_from_slice(&[255, 0, 0, 0])),
            _ => bytes.chunks_exact_mut(4).for_each(|c| c.copy_from_slice(&[0, 0, 0, 255])),
        }
    }
}

/// Scales `src` into `dst` as `mode` says. Returns a VideoToolbox status.
pub fn transfer(scaler: &mut Scaler, src: CFTypeRef, dst: CFTypeRef, mode: &str) -> i32 {
    let (Some((sff, src_full)), Some((dff, dst_full))) = (ff_for_cv(cv::pixel_format(src)), ff_for_cv(cv::pixel_format(dst))) else {
        return ERR_PIXEL_TRANSFER_NOT_SUPPORTED;
    };
    let (sw, sh, dw, dh) = (cv::width(src), cv::height(src), cv::width(dst), cv::height(dst));
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return ERR_PARAMETER;
    }
    let (mut from, mut to) = (Rect { x: 0, y: 0, w: sw, h: sh }, Rect { x: 0, y: 0, w: dw, h: dh });
    match mode {
        "Letterbox" => to = fit(dw, dh, sw, sh),
        "Trim" => from = fit(sw, sh, dw, dh),
        _ => {}
    }
    if !cv::lock_base(src, false) {
        return ERR_PIXEL_TRANSFER_NOT_SUPPORTED;
    }
    if !cv::lock_base(dst, true) {
        cv::unlock_base(src, false);
        return ERR_PIXEL_TRANSFER_NOT_SUPPORTED;
    }
    if (to.w, to.h) != (dw, dh) {
        fill_black(dst, dff, dst_full);
    }
    let planes = |b: CFTypeRef, ff: i32, r: Rect| -> Vec<(*mut u8, usize)> {
        (0..cv::plane_count(b).max(1))
            .map(|i| {
                let stride = cv::bytes_per_row(b, i);
                (cv::base(b, i).wrapping_add(plane_offset(ff, i, r.x, r.y, stride)), stride)
            })
            .collect()
    };
    let sp: Vec<(*const u8, usize)> = planes(src, sff, from).into_iter().map(|(p, s)| (p as *const u8, s)).collect();
    let ok = scaler.convert_ranges(&sp, sff, src_full, from.w, from.h, &planes(dst, dff, to), dff, to.w, to.h, dst_full);
    cv::unlock_base(dst, true);
    cv::unlock_base(src, false);
    if ok { 0 } else { ERR_PIXEL_TRANSFER_NOT_SUPPORTED }
}

pub unsafe extern "C" fn VTPixelTransferSessionCreate(_a: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return ERR_PARAMETER;
    }
    *out = obj::new(Kind::PixelTransferSession, Session { props: Props::default(), scaler: Mutex::new(Some(Scaler::new())) });
    0
}
pub unsafe extern "C" fn VTPixelTransferSessionInvalidate(s: CFTypeRef) {
    if let Some(x) = obj::get::<Session>(s) {
        *lock(&x.scaler) = None;
    }
}
pub unsafe extern "C" fn VTPixelTransferSessionTransferImage(s: CFTypeRef, src: CFTypeRef, dst: CFTypeRef) -> i32 {
    let Some(x) = obj::get::<Session>(s) else { return ERR_INVALID_SESSION };
    if src.is_null() || dst.is_null() {
        return ERR_PARAMETER;
    }
    let mut scaler = lock(&x.scaler);
    let Some(scaler) = scaler.as_mut() else { return ERR_INVALID_SESSION };
    scaler.matrix = x.props.text("DestinationYCbCrMatrix").and_then(|m| matrix(&m));
    transfer(scaler, src, dst, &x.props.text("ScalingMode").unwrap_or_default())
}
pub unsafe extern "C" fn VTPixelTransferSessionGetTypeID() -> usize {
    Kind::PixelTransferSession.type_id()
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, *const ())] = &[
        ("_VTPixelTransferSessionCreate", VTPixelTransferSessionCreate as *const ()),
        ("_VTPixelTransferSessionInvalidate", VTPixelTransferSessionInvalidate as *const ()),
        ("_VTPixelTransferSessionTransferImage", VTPixelTransferSessionTransferImage as *const ()),
        ("_VTPixelTransferSessionGetTypeID", VTPixelTransferSessionGetTypeID as *const ()),
    ];
    syms.extend(entries.iter().map(|&(name, f)| (name, f as usize)));
}
