//! VideoToolbox: decompression, compression and pixel transfer sessions on NVDEC, NVENC and
//! VA-API, with libavcodec's software codecs as the fallback.

pub mod codec;
pub mod compress;
pub mod decompress;
mod encoders;
pub mod extra;
pub mod hw;
pub mod props;
#[cfg(test)]
mod tests;
pub mod transfer;

use crate::cv;
use crate::format::{CODEC_AV1, CODEC_H264, CODEC_HEVC, CODEC_HEVC_HEV1, CODEC_VP9};
use codec::{Frame, Scaler};
use obuntu_bridge_audio::cf::{self, CFTypeRef};
use obuntu_bridge_audio::ff::pix;
use std::collections::HashMap;

pub const ERR_PROPERTY_NOT_SUPPORTED: i32 = -12900;
pub const ERR_PROPERTY_READ_ONLY: i32 = -12901;
pub const ERR_PARAMETER: i32 = -12902;
pub const ERR_INVALID_SESSION: i32 = -12903;
pub const ERR_ALLOCATION: i32 = -12904;
pub const ERR_PIXEL_TRANSFER_NOT_SUPPORTED: i32 = -12905;
pub const ERR_NO_DECODER: i32 = -12906;
pub const ERR_NO_ENCODER: i32 = -12908;
pub const ERR_DECODER_BAD_DATA: i32 = -12909;
pub const ERR_ENCODER_MALFUNCTION: i32 = -12912;

/// Index into the codec tables of a `CMVideoCodecType`.
pub fn codec_index(sub: u32) -> Option<usize> {
    match sub {
        CODEC_H264 => Some(hw::H264),
        CODEC_HEVC | CODEC_HEVC_HEV1 => Some(hw::HEVC),
        CODEC_VP9 => Some(hw::VP9),
        CODEC_AV1 => Some(hw::AV1),
        _ => None,
    }
}

/// Which codecs an app's specification dictionary allows: hardware or software.
fn hw_mode(spec: CFTypeRef, what: &str) -> codec::HwMode {
    let flag = |k: String| {
        let v = cf::dict_get_text(spec, &k);
        (!v.is_null()).then(|| cf::bool_of(v))
    };
    if flag(format!("RequireHardwareAcceleratedVideo{what}")) == Some(true) {
        codec::HwMode::Require
    } else if flag(format!("EnableHardwareAcceleratedVideo{what}")) == Some(false) {
        codec::HwMode::Never
    } else {
        codec::HwMode::Auto
    }
}

/// `(libav pixel format, full range)` for a CVPixelFormatType.
pub fn ff_for_cv(f: u32) -> Option<(i32, bool)> {
    Some(match f {
        cv::PF_NV12_VIDEO => (pix::NV12, false),
        cv::PF_NV12_FULL => (pix::NV12, true),
        cv::PF_P010_VIDEO => (pix::P010LE, false),
        cv::PF_P010_FULL => (pix::P010LE, true),
        cv::PF_I420 => (pix::YUV420P, false),
        cv::PF_I420_FULL => (pix::YUV420P, true),
        cv::PF_BGRA => (pix::BGRA, true),
        cv::PF_32RGBA => (pix::RGBA, true),
        cv::PF_ARGB => (pix::ARGB, true),
        cv::PF_2VUY => (pix::UYVY422, false),
        cv::PF_YUY2 => (pix::YUYV422, false),
        _ => return None,
    })
}

/// A pixel buffer in `format` showing a decoded frame, or null.
pub fn frame_to_pixel_buffer(f: &Frame, format: u32, sc: &mut Scaler) -> CFTypeRef {
    let Some((dff, full)) = ff_for_cv(format) else { return std::ptr::null() };
    let (w, h) = (f.w, f.h);
    if f.fmt == dff {
        let planes: Vec<(&[u8], usize)> = f.planes.iter().zip(&f.strides).map(|(p, s)| (p.as_slice(), *s)).collect();
        return cv::create_with_planes(w, h, format, &planes);
    }
    let src: Vec<(*const u8, usize)> = f.planes.iter().zip(&f.strides).map(|(p, s)| (p.as_ptr(), *s)).collect();
    let b = cv::create(w, h, format);
    if b.is_null() || !cv::lock_base(b, true) {
        cv::release(b);
        return std::ptr::null();
    }
    let dst: Vec<(*mut u8, usize)> = (0..cv::planes_of(format)).map(|i| (cv::base(b, i), cv::bytes_per_row(b, i))).collect();
    let ok = sc.convert(&src, f.fmt, w, h, &dst, dff, w, h, full);
    cv::unlock_base(b, true);
    if !ok {
        cv::release(b);
        return std::ptr::null();
    }
    b
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    props::register_symbols(syms);
    decompress::register_symbols(syms);
    compress::register_symbols(syms);
    encoders::register_symbols(syms);
    transfer::register_symbols(syms);
    extra::register_symbols(syms);
}
