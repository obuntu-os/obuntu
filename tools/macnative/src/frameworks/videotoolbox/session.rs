//! VTDecompressionSession / VTCompressionSession / VTPixelTransferSession and VTSession properties.

#![allow(non_snake_case, dead_code, clippy::missing_safety_doc)]

use super::codec::{self, Decoder, EncodeParams, Encoder, Frame, HwMode, Scaler};
use super::hw;
use crate::frameworks::audio::ff::pix;
use crate::frameworks::coremedia::block;
use crate::frameworks::coremedia::cv;
use crate::frameworks::coremedia::format::{self, CODEC_AV1, CODEC_H264, CODEC_HEVC, CODEC_HEVC_HEV1, CODEC_VP9};
use crate::frameworks::coremedia::obj::{self, lock};
use crate::frameworks::coremedia::sample::{self, Timing};
use crate::frameworks::coremedia::time::{self, CMTime};
use crate::frameworks::corefoundation::cf::{self, bridge, CFTypeRef};
use crate::frameworks::objc;
use std::collections::HashMap;
use std::sync::Mutex;

pub const ERR_PROPERTY_NOT_SUPPORTED: i32 = -12900;
pub const ERR_PROPERTY_READ_ONLY: i32 = -12901;
pub const ERR_PARAMETER: i32 = -12902;
pub const ERR_INVALID_SESSION: i32 = -12903;
pub const ERR_ALLOCATION: i32 = -12904;
pub const ERR_PIXEL_TRANSFER_NOT_SUPPORTED: i32 = -12905;
pub const ERR_NO_DECODER: i32 = -12906;
pub const ERR_NO_ENCODER: i32 = -12908;
pub const ERR_DECODER_BAD_DATA: i32 = -12909;
pub const ERR_DECODER_UNSUPPORTED: i32 = -12910;
pub const ERR_DECODER_MALFUNCTION: i32 = -12911;
pub const ERR_ENCODER_MALFUNCTION: i32 = -12912;

struct Ptr(CFTypeRef);
unsafe impl Send for Ptr {}

#[derive(Default)]
struct Props {
    map: Mutex<Vec<(String, Ptr)>>,
}
impl Props {
    fn set(&self, k: &str, v: CFTypeRef) {
        cf::retain(v);
        let mut g = lock(&self.map);
        if let Some(e) = g.iter_mut().find(|(kk, _)| kk == k) {
            cf::release(e.1 .0);
            e.1 = Ptr(v);
        } else {
            g.push((k.to_string(), Ptr(v)));
        }
    }
    fn get(&self, k: &str) -> Option<CFTypeRef> {
        lock(&self.map).iter().find(|(kk, _)| kk == k).map(|(_, v)| v.0)
    }
    fn f64(&self, k: &str) -> Option<f64> {
        self.get(k).and_then(bridge::num_as_f64)
    }
    fn bool(&self, k: &str) -> Option<bool> {
        self.get(k).map(bridge::bool_of)
    }
}
impl Drop for Props {
    fn drop(&mut self) {
        for (_, v) in lock(&self.map).drain(..) {
            cf::release(v.0);
        }
    }
}

fn kstr(s: &str) -> CFTypeRef {
    bridge::str_new(s, false)
}
fn dict_get_str(d: CFTypeRef, key: &str) -> CFTypeRef {
    if d.is_null() {
        return std::ptr::null();
    }
    let k = kstr(key);
    let v = bridge::dict_get(d, k);
    cf::release(k);
    v
}

// ------------------------------------------------------------------ object types

fn dec_tid() -> u16 {
    crate::cg_type_id!(198, dec_destroy, obj::ptr_equal, obj::ptr_hash, dec_describe)
}
fn comp_tid() -> u16 {
    crate::cg_type_id!(199, comp_destroy, obj::ptr_equal, obj::ptr_hash, comp_describe)
}
fn xfer_tid() -> u16 {
    crate::cg_type_id!(200, xfer_destroy, obj::ptr_equal, obj::ptr_hash, xfer_describe)
}
fn dec_describe(p: CFTypeRef) -> String {
    format!("<VTDecompressionSession {:p}>", p)
}
fn comp_describe(p: CFTypeRef) -> String {
    format!("<VTCompressionSession {:p}>", p)
}
fn xfer_describe(p: CFTypeRef) -> String {
    format!("<VTPixelTransferSession {:p}>", p)
}
fn dec_destroy(p: CFTypeRef) {
    if let Some(d) = obj::get::<Dec>(p, dec_tid()) {
        cf::release(*lock(&d.fmt));
    }
    unsafe { obj::free::<Dec>(p) }
}
fn comp_destroy(p: CFTypeRef) {
    if let Some(c) = obj::get::<Comp>(p, comp_tid()) {
        let st = lock(&c.st);
        if !st.pool.is_null() {
            cf::release(st.pool);
        }
    }
    unsafe { obj::free::<Comp>(p) }
}
fn xfer_destroy(p: CFTypeRef) {
    unsafe { obj::free::<Xfer>(p) }
}

struct Pending {
    refcon: u64,
    pts: CMTime,
    dur: CMTime,
    block: u64,
}
struct DecState {
    dec: Option<Decoder>,
    scaler: Scaler,
    seq: i64,
    pending: HashMap<i64, Pending>,
    headers: Vec<u8>,
    nal_len: usize,
    need_headers: bool,
    invalid: bool,
    hardware: bool,
}
struct Dec {
    props: Props,
    codec: usize,
    fmt: Mutex<CFTypeRef>,
    cb: (u64, u64),
    dst_fmt: u32,
    mode: HwMode,
    st: Mutex<DecState>,
}
unsafe impl Send for Dec {}
unsafe impl Sync for Dec {}

fn codec_index(sub: u32) -> Option<usize> {
    match sub {
        CODEC_H264 => Some(hw::H264),
        CODEC_HEVC | CODEC_HEVC_HEV1 => Some(hw::HEVC),
        CODEC_VP9 => Some(hw::VP9),
        CODEC_AV1 => Some(hw::AV1),
        _ => None,
    }
}

fn first_pixel_format(attrs: CFTypeRef) -> u32 {
    let v = dict_get_str(attrs, "PixelFormatType");
    if v.is_null() {
        return cv::PF_NV12_VIDEO;
    }
    if bridge::is_numberish(v) {
        return bridge::num_as_i64(v).unwrap_or(0) as u32;
    }
    // CFArray of acceptable formats: first one we can produce
    for i in 0..bridge::arr_count(v) {
        if let Some(n) = bridge::num_as_i64(bridge::arr_get(v, i)) {
            if ff_for_cv(n as u32).is_some() {
                return n as u32;
            }
        }
    }
    cv::PF_NV12_VIDEO
}

/// (libav pixel format, full range) for a CVPixelFormatType.
pub fn ff_for_cv(f: u32) -> Option<(i32, bool)> {
    Some(match f {
        cv::PF_NV12_VIDEO => (pix::NV12, false),
        cv::PF_NV12_FULL => (pix::NV12, true),
        cv::PF_P010_VIDEO | cv::PF_P010_ALT => (pix::P010LE, false),
        cv::PF_P010_FULL => (pix::P010LE, true),
        cv::PF_I420 => (pix::YUV420P, false),
        cv::PF_I420_FULL => (pix::YUV420P, true),
        cv::PF_BGRA => (pix::BGRA, true),
        cv::PF_32RGBA => (pix::RGBA, true),
        cv::PF_ARGB => (pix::ARGB, true),
        cv::PF_2VUY => (pix::UYVY422, false),
        cv::PF_YUY2 => (pix::YUYV422, false),
        0x18 => (pix::RGB24, true),
        _ => return None,
    })
}

#[repr(C)]
pub struct CbRecord {
    pub func: u64,
    pub refcon: u64,
}

pub unsafe extern "C" fn VTDecompressionSessionCreate(_a: CFTypeRef, desc: CFTypeRef, spec: CFTypeRef, dst_attrs: CFTypeRef, rec: *const CbRecord, out: *mut CFTypeRef) -> i32 {
    if out.is_null() || desc.is_null() {
        return ERR_PARAMETER;
    }
    let Some(f) = format::fmt(desc) else { return ERR_PARAMETER };
    let Some(codec) = codec_index(f.subtype) else { return ERR_NO_DECODER };
    let enable = dict_get_str(spec, "EnableHardwareAcceleratedVideoDecoder");
    let require = dict_get_str(spec, "RequireHardwareAcceleratedVideoDecoder");
    let mode = if !require.is_null() && bridge::bool_of(require) {
        HwMode::Require
    } else if !enable.is_null() && !bridge::bool_of(enable) {
        HwMode::Never
    } else {
        HwMode::Auto
    };
    let dst_fmt = first_pixel_format(dst_attrs);
    let (w, h) = f.dims;
    let dec = match Decoder::open(codec, w, h, mode) {
        Ok(d) => d,
        Err(e) => {
            if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
                eprintln!("VTDecompressionSessionCreate: {e}");
            }
            return ERR_NO_DECODER;
        }
    };
    let hardware = dec.hardware;
    let headers = if codec <= hw::HEVC { format::annexb_headers(desc) } else { Vec::new() };
    let nal_len = if codec <= hw::HEVC { format::nal_length_size(desc) as usize } else { 0 };
    cf::retain(desc);
    let cb = if rec.is_null() { (0, 0) } else { ((*rec).func, (*rec).refcon) };
    let sess = Dec {
        props: Props::default(),
        codec,
        fmt: Mutex::new(desc),
        cb,
        dst_fmt,
        mode,
        st: Mutex::new(DecState { dec: Some(dec), scaler: Scaler::new(), seq: 0, pending: HashMap::new(), headers, nal_len, need_headers: true, invalid: false, hardware }),
    };
    *out = obj::new(dec_tid(), sess);
    0
}

pub unsafe extern "C" fn VTDecompressionSessionGetTypeID() -> usize {
    dec_tid() as usize
}
pub unsafe extern "C" fn VTCompressionSessionGetTypeID() -> usize {
    comp_tid() as usize
}
pub unsafe extern "C" fn VTPixelTransferSessionGetTypeID() -> usize {
    xfer_tid() as usize
}

pub unsafe extern "C" fn VTIsHardwareDecodeSupported(codec: u32) -> u8 {
    match codec_index(codec) {
        Some(i) => u8::from(hw::caps().hw_decode(i)),
        None => 0,
    }
}
pub unsafe extern "C" fn VTRegisterSupplementalVideoDecoderIfAvailable(_codec: u32) {}

/// Build a CVPixelBuffer in `dst_fmt` from a decoded frame.
pub fn frame_to_pixel_buffer(f: &Frame, dst_fmt: u32, sc: &mut Scaler) -> CFTypeRef {
    let (w, h) = (f.w, f.h);
    let (dff, full) = ff_for_cv(dst_fmt).unwrap_or((pix::NV12, false));
    let dst_fmt = if ff_for_cv(dst_fmt).is_some() { dst_fmt } else { cv::PF_NV12_VIDEO };
    let src: Vec<(*const u8, usize)> = f.planes.iter().zip(f.strides.iter()).map(|(p, s)| (p.as_ptr(), *s)).collect();
    // direct paths
    if f.fmt == dff && matches!(dff, pix::NV12 | pix::P010LE) {
        return cv::create_planar(w, h, dst_fmt, &[(&f.planes[0], w, h, f.strides[0]), (&f.planes[1], w.div_ceil(2), h.div_ceil(2), f.strides[1])]);
    }
    if f.fmt == dff && matches!(dff, pix::YUV420P) {
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        return cv::create_planar(w, h, dst_fmt, &[(&f.planes[0], w, h, f.strides[0]), (&f.planes[1], cw, ch, f.strides[1]), (&f.planes[2], cw, ch, f.strides[2])]);
    }
    let dims = codec::plane_dims(dff, w, h);
    if dims.is_empty() {
        return std::ptr::null();
    }
    let mut bufs: Vec<Vec<u8>> = dims.iter().map(|(pw, ph, b)| vec![0u8; pw * b * ph]).collect();
    let dst: Vec<(*mut u8, usize)> = bufs.iter_mut().zip(dims.iter()).map(|(b, (pw, _, bps))| (b.as_mut_ptr(), pw * bps)).collect();
    if !sc.convert(&src, f.fmt, w, h, &dst, dff, w, h, full) {
        return std::ptr::null();
    }
    match dff {
        pix::NV12 | pix::P010LE => cv::create_planar(
            w,
            h,
            dst_fmt,
            &[
                (&bufs[0], w, h, dims[0].0 * dims[0].2),
                (&bufs[1], w.div_ceil(2), h.div_ceil(2), dims[1].0 * dims[1].2),
            ],
        ),
        pix::YUV420P => {
            let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
            cv::create_planar(
                w,
                h,
                dst_fmt,
                &[
                    (&bufs[0], w, h, dims[0].0 * dims[0].2),
                    (&bufs[1], cw, ch, dims[1].0 * dims[1].2),
                    (&bufs[2], cw, ch, dims[2].0 * dims[2].2),
                ],
            )
        }
        _ => cv::create_packed(w, h, dst_fmt, &bufs[0], dims[0].0 * dims[0].2),
    }
}

type OutCb = extern "C" fn(u64, u64, i32, u32, CFTypeRef, CMTime, CMTime);

fn deliver(d: &Dec, frames: Vec<Frame>, st: &mut DecState) {
    for f in frames {
        let Some(p) = st.pending.remove(&f.tag) else { continue };
        let img = frame_to_pixel_buffer(&f, d.dst_fmt, &mut st.scaler);
        if img.is_null() {
            continue;
        }
        crate::frameworks::tsd::ensure();
        if d.cb.0 != 0 {
            let cb: OutCb = unsafe { std::mem::transmute(d.cb.0) };
            cb(d.cb.1, p.refcon, 0, 0, img, p.pts, p.dur);
        } else if p.block != 0 {
            let fp = unsafe { ((p.block as *const u8).add(16) as *const u64).read_unaligned() };
            if fp != 0 {
                let fp = crate::rosetta::bridge::ensure_host_callable(fp);
                let f: extern "C" fn(u64, i32, u32, CFTypeRef, CMTime, CMTime) = unsafe { std::mem::transmute(fp) };
                f(p.block, 0, 0, img, p.pts, p.dur);
            }
            crate::frameworks::blocks::release(p.block as *mut u8);
        }
        if cv::refcounted() {
            cv::release(img);
        }
    }
}

unsafe fn decode_sample(d: &Dec, sbuf: CFTypeRef, refcon: u64, handler: u64) -> i32 {
    let Some((blk, fmt, n, timing, sizes)) = sample::with(sbuf, |b| (b.block, b.fmt, b.n.max(1), b.timing.clone(), b.sizes.clone())) else { return ERR_PARAMETER };
    let Some(data) = block::bytes(blk) else { return ERR_DECODER_BAD_DATA };
    let mut st = lock(&d.st);
    if st.invalid {
        return ERR_INVALID_SESSION;
    }
    // a new format description (new parameter sets) -> use its headers
    {
        let cur = *lock(&d.fmt);
        if !fmt.is_null() && fmt != cur && !format::equal_fmt(fmt, cur) && d.codec <= hw::HEVC {
            st.headers = format::annexb_headers(fmt);
            st.nal_len = format::nal_length_size(fmt) as usize;
            st.need_headers = true;
        }
    }
    let hevc = d.codec == hw::HEVC;
    // split into samples
    let mut chunks: Vec<(usize, usize)> = Vec::new();
    if n <= 1 || sizes.is_empty() {
        chunks.push((0, data.len()));
    } else {
        let mut off = 0;
        for i in 0..n {
            let s = if sizes.len() == 1 { sizes[0] } else { sizes[i] };
            chunks.push((off, s));
            off += s;
        }
    }
    let mut frames = Vec::new();
    for (i, (off, size)) in chunks.iter().enumerate() {
        let Some(sample_bytes) = data.get(*off..*off + *size) else { return ERR_DECODER_BAD_DATA };
        let t = timing.get(if timing.len() == 1 { 0 } else { i }).copied().unwrap_or(Timing { duration: time::INVALID, pts: time::INVALID, dts: time::INVALID });
        let pts = if timing.len() == 1 && i > 0 { time::CMTimeAdd(t.pts, time::CMTimeMultiply(t.duration, i as i32)) } else { t.pts };
        st.seq += 1;
        let tag = st.seq;
        // Prune stale pending entries (e.g. invisible VP9 alt-ref packets that emit no picture).
        if st.pending.len() > 64 {
            let cutoff = tag.saturating_sub(64);
            st.pending.retain(|&k, p| {
                if k < cutoff {
                    if p.block != 0 {
                        crate::frameworks::blocks::release(p.block as *mut u8);
                    }
                    false
                } else {
                    true
                }
            });
        }
        st.pending.insert(tag, Pending { refcon, pts, dur: t.duration, block: handler });
        let payload = if d.codec <= hw::HEVC {
            let key = codec::is_key_avcc(sample_bytes, st.nal_len.max(1), hevc);
            let hdr: Vec<u8> = if key || st.need_headers { st.headers.clone() } else { Vec::new() };
            st.need_headers = false;
            codec::avcc_to_annexb(sample_bytes, st.nal_len.max(1), &hdr)
        } else {
            sample_bytes.to_vec()
        };
        let Some(dec) = st.dec.as_mut() else { return ERR_INVALID_SESSION };
        if let Err(e) = dec.decode(&payload, tag, &mut frames) {
            if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
                eprintln!("VT decode: {e}");
            }
            st.pending.remove(&tag);
            return ERR_DECODER_BAD_DATA;
        }
    }
    deliver(d, frames, &mut st);
    0
}

pub unsafe extern "C" fn VTDecompressionSessionDecodeFrame(s: CFTypeRef, sbuf: CFTypeRef, _flags: u32, refcon: u64, info: *mut u32) -> i32 {
    let Some(d) = obj::get::<Dec>(s, dec_tid()) else { return ERR_INVALID_SESSION };
    if !info.is_null() {
        *info = 0;
    }
    decode_sample(d, sbuf, refcon, 0)
}
pub unsafe extern "C" fn VTDecompressionSessionDecodeFrameWithOutputHandler(s: CFTypeRef, sbuf: CFTypeRef, _flags: u32, info: *mut u32, handler: *mut u8) -> i32 {
    let Some(d) = obj::get::<Dec>(s, dec_tid()) else { return ERR_INVALID_SESSION };
    if !info.is_null() {
        *info = 0;
    }
    let b = crate::frameworks::blocks::copy(handler) as u64;
    decode_sample(d, sbuf, 0, b)
}
pub unsafe extern "C" fn VTDecompressionSessionWaitForAsynchronousFrames(s: CFTypeRef) -> i32 {
    let Some(d) = obj::get::<Dec>(s, dec_tid()) else { return ERR_INVALID_SESSION };
    let mut st = lock(&d.st);
    if st.pending.is_empty() {
        return 0;
    }
    let mut frames = Vec::new();
    if let Some(dec) = st.dec.as_mut() {
        dec.flush(&mut frames);
    }
    st.need_headers = true;
    deliver(d, frames, &mut st);
    for (_, p) in st.pending.drain() {
        if p.block != 0 {
            crate::frameworks::blocks::release(p.block as *mut u8);
        }
    }
    0
}
pub unsafe extern "C" fn VTDecompressionSessionFinishDelayedFrames(s: CFTypeRef) -> i32 {
    VTDecompressionSessionWaitForAsynchronousFrames(s)
}
pub unsafe extern "C" fn VTDecompressionSessionCanAcceptFormatDescription(s: CFTypeRef, desc: CFTypeRef) -> u8 {
    let Some(d) = obj::get::<Dec>(s, dec_tid()) else { return 0 };
    let Some(f) = format::fmt(desc) else { return 0 };
    u8::from(codec_index(f.subtype) == Some(d.codec))
}
pub unsafe extern "C" fn VTDecompressionSessionInvalidate(s: CFTypeRef) {
    if let Some(d) = obj::get::<Dec>(s, dec_tid()) {
        let mut st = lock(&d.st);
        st.invalid = true;
        st.dec = None;
        for (_, p) in st.pending.drain() {
            if p.block != 0 {
                crate::frameworks::blocks::release(p.block as *mut u8);
            }
        }
    }
}

// ------------------------------------------------------------------ compression

struct CompState {
    enc: Option<Encoder>,
    scaler: Scaler,
    seq: i64,
    pending: HashMap<i64, Pending>,
    desc: CFTypeRef,
    first_pts: Option<CMTime>,
    frame_dur: CMTime,
    params_sets: Vec<Vec<u8>>,
    pool: CFTypeRef,
    invalid: bool,
}
struct Comp {
    props: Props,
    codec: usize,
    w: usize,
    h: usize,
    cb: (u64, u64),
    mode: HwMode,
    st: Mutex<CompState>,
}
unsafe impl Send for Comp {}
unsafe impl Sync for Comp {}

pub unsafe extern "C" fn VTCompressionSessionCreate(_a: CFTypeRef, w: i32, h: i32, codec: u32, spec: CFTypeRef, _src_attrs: CFTypeRef, _alloc: CFTypeRef, cb: u64, refcon: u64, out: *mut CFTypeRef) -> i32 {
    if out.is_null() || w <= 0 || h <= 0 {
        return ERR_PARAMETER;
    }
    let Some(idx) = codec_index(codec) else { return ERR_NO_ENCODER };
    if idx > hw::HEVC {
        return ERR_NO_ENCODER;
    }
    let enable = dict_get_str(spec, "EnableHardwareAcceleratedVideoEncoder");
    let require = dict_get_str(spec, "RequireHardwareAcceleratedVideoEncoder");
    let mode = if !require.is_null() && bridge::bool_of(require) {
        HwMode::Require
    } else if !enable.is_null() && !bridge::bool_of(enable) {
        HwMode::Never
    } else {
        HwMode::Auto
    };
    if mode == HwMode::Require && !hw::caps().hw_encode(idx) {
        return ERR_NO_ENCODER;
    }
    if crate::frameworks::audio::ff::get().is_none() {
        return ERR_NO_ENCODER;
    }
    let s = Comp {
        props: Props::default(),
        codec: idx,
        w: w as usize,
        h: h as usize,
        cb: (cb, refcon),
        mode,
        st: Mutex::new(CompState { enc: None, scaler: Scaler::new(), seq: 0, pending: HashMap::new(), desc: std::ptr::null(), first_pts: None, frame_dur: time::INVALID, params_sets: Vec::new(), pool: std::ptr::null(), invalid: false }),
    };
    *out = obj::new(comp_tid(), s);
    0
}

fn open_encoder(c: &Comp, st: &mut CompState) -> Result<(), i32> {
    if st.enc.is_some() {
        return Ok(());
    }
    let fps = c.props.f64("ExpectedFrameRate").unwrap_or(30.0);
    let bitrate = c.props.f64("AverageBitRate").unwrap_or((c.w * c.h) as f64 * 2.0) as i64;
    let gop = c.props.f64("MaxKeyFrameInterval").map(|v| v as i32).filter(|v| *v > 0).unwrap_or(120);
    let reorder = c.props.bool("AllowFrameReordering").unwrap_or(true);
    let realtime = c.props.bool("RealTime").unwrap_or(false);
    let p = EncodeParams { bitrate, fps, gop, b_frames: if reorder && !realtime { 2 } else { 0 }, realtime, profile: None };
    match Encoder::open(c.codec, c.w, c.h, &p, c.mode) {
        Ok(e) => {
            st.enc = Some(e);
            Ok(())
        }
        Err(e) => {
            if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
                eprintln!("VTCompressionSession: {e}");
            }
            Err(ERR_NO_ENCODER)
        }
    }
}

pub unsafe extern "C" fn VTCompressionSessionPrepareToEncodeFrames(s: CFTypeRef) -> i32 {
    let Some(c) = obj::get::<Comp>(s, comp_tid()) else { return ERR_INVALID_SESSION };
    let mut st = lock(&c.st);
    match open_encoder(c, &mut st) {
        Ok(()) => 0,
        Err(e) => e,
    }
}
pub unsafe extern "C" fn VTCompressionSessionGetPixelBufferPool(s: CFTypeRef) -> CFTypeRef {
    let Some(c) = obj::get::<Comp>(s, comp_tid()) else { return std::ptr::null() };
    let mut st = lock(&c.st);
    if st.pool.is_null() {
        st.pool = crate::frameworks::corevideo::create_pixel_buffer_pool(c.w as u32, c.h as u32, 0x42475241);
    }
    st.pool
}
/// Annex B packet -> (length-prefixed sample, parameter sets seen in it).
fn annexb_to_avcc(data: &[u8], hevc: bool) -> (Vec<u8>, Vec<Vec<u8>>) {
    let mut out = Vec::with_capacity(data.len());
    let mut sets = Vec::new();
    for nal in codec::split_annexb(data) {
        let t = if hevc { (nal[0] >> 1) & 0x3f } else { nal[0] & 0x1f };
        let is_set = if hevc { (32..=34).contains(&t) } else { t == 7 || t == 8 };
        let is_aud = if hevc { t == 35 } else { t == 9 };
        if is_set {
            sets.push(nal.to_vec());
            continue;
        }
        if is_aud {
            continue;
        }
        out.extend_from_slice(&(nal.len() as u32).to_be_bytes());
        out.extend_from_slice(nal);
    }
    (out, sets)
}

type EncCb = extern "C" fn(u64, u64, i32, u32, CFTypeRef);

unsafe fn emit_packets(c: &Comp, st: &mut CompState, pkts: Vec<codec::EncPacket>) {
    let hevc = c.codec == hw::HEVC;
    for p in pkts {
        let (avcc, sets) = annexb_to_avcc(&p.data, hevc);
        if !sets.is_empty() {
            st.params_sets = sets;
        }
        if st.desc.is_null() {
            if st.params_sets.is_empty() {
                if let Some(e) = st.enc.as_ref() {
                    st.params_sets = codec::split_annexb(&e.extradata).into_iter().map(|n| n.to_vec()).collect();
                }
            }
            if !st.params_sets.is_empty() {
                let ptrs: Vec<*const u8> = st.params_sets.iter().map(|s| s.as_ptr()).collect();
                let sizes: Vec<usize> = st.params_sets.iter().map(|s| s.len()).collect();
                let mut d = std::ptr::null();
                let r = if hevc {
                    format::CMVideoFormatDescriptionCreateFromHEVCParameterSets(std::ptr::null(), ptrs.len(), ptrs.as_ptr(), sizes.as_ptr(), 4, std::ptr::null(), &mut d)
                } else {
                    format::CMVideoFormatDescriptionCreateFromH264ParameterSets(std::ptr::null(), ptrs.len(), ptrs.as_ptr(), sizes.as_ptr(), 4, &mut d)
                };
                if r == 0 {
                    // dimensions are the encoder's even when the parameter set parse could not tell
                    st.desc = d;
                }
            }
        }
        let Some(pend) = st.pending.remove(&p.pts) else { continue };
        let first = st.first_pts.unwrap_or(pend.pts);
        let dur = if pend.dur.is_valid() { pend.dur } else { st.frame_dur };
        // dts: encoder tag distance from the pts tag, expressed in frame durations
        let dts = if p.dts == p.pts || !dur.is_numeric() { pend.pts } else { time::CMTimeAdd(pend.pts, time::CMTimeMultiply(dur, (p.dts - p.pts) as i32)) };
        let _ = first;
        let blk = block::from_bytes(&avcc);
        let t = Timing { duration: dur, pts: pend.pts, dts };
        let mut sb = std::ptr::null();
        sample::CMSampleBufferCreateReady(std::ptr::null(), blk, st.desc, 1, 1, &t, 1, &avcc.len(), &mut sb);
        cf::release(blk);
        if sb.is_null() {
            continue;
        }
        let arr = sample::CMSampleBufferGetSampleAttachmentsArray(sb, 1);
        if !arr.is_null() && !p.key {
            let d = bridge::arr_get(arr, 0);
            let k = kstr("NotSync");
            bridge::dict_set(d, k, bridge::num_bool(true));
            cf::release(k);
        }
        crate::frameworks::tsd::ensure();
        if c.cb.0 != 0 {
            let cb: EncCb = std::mem::transmute(c.cb.0);
            cb(c.cb.1, pend.refcon, 0, 0, sb);
        } else if pend.block != 0 {
            let fp = ((pend.block as *const u8).add(16) as *const u64).read_unaligned();
            if fp != 0 {
                let fp = crate::rosetta::bridge::ensure_host_callable(fp);
                let f: extern "C" fn(u64, i32, u32, CFTypeRef) = std::mem::transmute(fp);
                f(pend.block, 0, 0, sb);
            }
        }
        cf::release(sb);
    }
}

unsafe fn encode_frame(c: &Comp, img: CFTypeRef, pts: CMTime, dur: CMTime, props: CFTypeRef, refcon: u64, handler: u64) -> i32 {
    let mut st = lock(&c.st);
    if st.invalid {
        return ERR_INVALID_SESSION;
    }
    if let Err(e) = open_encoder(c, &mut st) {
        return e;
    }
    if st.first_pts.is_none() {
        st.first_pts = Some(pts);
    }
    if dur.is_numeric() {
        st.frame_dur = dur;
    }
    let force = {
        let v = dict_get_str(props, "ForceKeyFrame");
        !v.is_null() && bridge::bool_of(v)
    };
    // source pixels -> encoder NV12
    let (w, h) = (cv::width(img), cv::height(img));
    let sfmt = cv::pixel_format(img);
    let Some((sff, _)) = ff_for_cv(sfmt) else { return ERR_PIXEL_TRANSFER_NOT_SUPPORTED };
    let nplanes = cv::plane_count(img).max(1);
    cv::lock_base(img);
    let src: Vec<(*const u8, usize)> = (0..nplanes).map(|i| (cv::base(img, i) as *const u8, cv::bytes_per_row(img, i))).collect();
    let (ew, eh) = (c.w, c.h);
    st.seq += 1;
    let tag = st.seq;
    let CompState { enc, scaler, pending, .. } = &mut *st;
    let Some(e) = enc.as_mut() else { return ERR_INVALID_SESSION };
    let dst = e.frame_planes();
    let ok = scaler.convert(&src, sff, w, h, &dst, pix::NV12, ew, eh, false);
    cv::unlock_base(img);
    if !ok {
        return ERR_PIXEL_TRANSFER_NOT_SUPPORTED;
    }
    let hb = if handler != 0 { crate::frameworks::blocks::copy(handler as *const u8) as u64 } else { 0 };
    pending.insert(tag, Pending { refcon, pts, dur, block: hb });
    let mut pkts = Vec::new();
    if let Err(e2) = e.encode(tag, force, &mut pkts) {
        if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
            eprintln!("VT encode: {e2}");
        }
        return ERR_ENCODER_MALFUNCTION;
    }
    emit_packets(c, &mut st, pkts);
    0
}

pub unsafe extern "C" fn VTCompressionSessionEncodeFrame(s: CFTypeRef, img: CFTypeRef, pts: CMTime, dur: CMTime, props: CFTypeRef, refcon: u64, info: *mut u32) -> i32 {
    let Some(c) = obj::get::<Comp>(s, comp_tid()) else { return ERR_INVALID_SESSION };
    if !info.is_null() {
        *info = 0;
    }
    encode_frame(c, img, pts, dur, props, refcon, 0)
}
pub unsafe extern "C" fn VTCompressionSessionEncodeFrameWithOutputHandler(s: CFTypeRef, img: CFTypeRef, pts: CMTime, dur: CMTime, props: CFTypeRef, info: *mut u32, handler: *mut u8) -> i32 {
    let Some(c) = obj::get::<Comp>(s, comp_tid()) else { return ERR_INVALID_SESSION };
    if !info.is_null() {
        *info = 0;
    }
    encode_frame(c, img, pts, dur, props, 0, handler as u64)
}
pub unsafe extern "C" fn VTCompressionSessionCompleteFrames(s: CFTypeRef, _until: CMTime) -> i32 {
    let Some(c) = obj::get::<Comp>(s, comp_tid()) else { return ERR_INVALID_SESSION };
    let mut st = lock(&c.st);
    let mut pkts = Vec::new();
    if let Some(e) = st.enc.as_mut() {
        e.flush(&mut pkts);
    }
    emit_packets(c, &mut st, pkts);
    // a drained libav encoder cannot take more input: reopen lazily on the next frame
    st.enc = None;
    st.pending.clear();
    0
}
pub unsafe extern "C" fn VTCompressionSessionInvalidate(s: CFTypeRef) {
    if let Some(c) = obj::get::<Comp>(s, comp_tid()) {
        let mut st = lock(&c.st);
        st.invalid = true;
        st.enc = None;
        if !st.desc.is_null() {
            cf::release(st.desc);
            st.desc = std::ptr::null();
        }
    }
}

// ------------------------------------------------------------------ pixel transfer

struct Xfer {
    props: Props,
    scaler: Mutex<Scaler>,
}

pub unsafe extern "C" fn VTPixelTransferSessionCreate(_a: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return ERR_PARAMETER;
    }
    *out = obj::new(xfer_tid(), Xfer { props: Props::default(), scaler: Mutex::new(Scaler::new()) });
    0
}
pub unsafe extern "C" fn VTPixelTransferSessionInvalidate(_s: CFTypeRef) {}
pub unsafe extern "C" fn VTPixelTransferSessionTransferImage(s: CFTypeRef, src: CFTypeRef, dst: CFTypeRef) -> i32 {
    let Some(x) = obj::get::<Xfer>(s, xfer_tid()) else { return ERR_INVALID_SESSION };
    if src.is_null() || dst.is_null() {
        return ERR_PARAMETER;
    }
    let (sw, sh, dw, dh) = (cv::width(src), cv::height(src), cv::width(dst), cv::height(dst));
    let (Some((sff, _)), Some((dff, full))) = (ff_for_cv(cv::pixel_format(src)), ff_for_cv(cv::pixel_format(dst))) else { return ERR_PIXEL_TRANSFER_NOT_SUPPORTED };
    cv::lock_base(src);
    cv::lock_base(dst);
    let sp: Vec<(*const u8, usize)> = (0..cv::plane_count(src).max(1)).map(|i| (cv::base(src, i) as *const u8, cv::bytes_per_row(src, i))).collect();
    let dp: Vec<(*mut u8, usize)> = (0..cv::plane_count(dst).max(1)).map(|i| (cv::base(dst, i), cv::bytes_per_row(dst, i))).collect();
    let ok = lock(&x.scaler).convert(&sp, sff, sw, sh, &dp, dff, dw, dh, full);
    cv::unlock_base(src);
    cv::unlock_base(dst);
    if ok { 0 } else { ERR_PIXEL_TRANSFER_NOT_SUPPORTED }
}

// ------------------------------------------------------------------ properties

fn props_of<'a>(s: CFTypeRef) -> Option<&'a Props> {
    if let Some(d) = obj::get::<Dec>(s, dec_tid()) {
        return Some(&d.props);
    }
    if let Some(c) = obj::get::<Comp>(s, comp_tid()) {
        return Some(&c.props);
    }
    if let Some(x) = obj::get::<Xfer>(s, xfer_tid()) {
        return Some(&x.props);
    }
    None
}

pub unsafe extern "C" fn VTSessionSetProperty(s: CFTypeRef, key: CFTypeRef, value: CFTypeRef) -> i32 {
    let Some(p) = props_of(s) else { return ERR_INVALID_SESSION };
    let Some(k) = bridge::str_text(key) else { return ERR_PARAMETER };
    if matches!(k.as_str(), "UsingHardwareAcceleratedVideoDecoder" | "UsingHardwareAcceleratedVideoEncoder" | "EncoderID" | "SupportsBaseFrameQP") {
        return ERR_PROPERTY_READ_ONLY;
    }
    p.set(&k, value);
    0
}
pub unsafe extern "C" fn VTSessionSetProperties(s: CFTypeRef, dict: CFTypeRef) -> i32 {
    if props_of(s).is_none() {
        return ERR_INVALID_SESSION;
    }
    let mut r = 0;
    for (k, v) in bridge::dict_pairs(dict) {
        let e = VTSessionSetProperty(s, k, v);
        if e != 0 {
            r = e;
        }
    }
    r
}
pub unsafe extern "C" fn VTSessionCopyProperty(s: CFTypeRef, key: CFTypeRef, _a: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let Some(p) = props_of(s) else { return ERR_INVALID_SESSION };
    let Some(k) = bridge::str_text(key) else { return ERR_PARAMETER };
    if out.is_null() {
        return ERR_PARAMETER;
    }
    let live: Option<CFTypeRef> = match k.as_str() {
        "UsingHardwareAcceleratedVideoDecoder" => obj::get::<Dec>(s, dec_tid()).map(|d| bridge::num_bool(lock(&d.st).hardware)),
        "UsingHardwareAcceleratedVideoEncoder" => obj::get::<Comp>(s, comp_tid()).map(|c| bridge::num_bool(lock(&c.st).enc.as_ref().map(|e| e.hardware).unwrap_or_else(|| hw::caps().hw_encode(c.codec) && c.mode != HwMode::Never))),
        "EncoderID" => obj::get::<Comp>(s, comp_tid()).map(|c| kstr(["com.obuntu.videoencoder.h264", "com.obuntu.videoencoder.hevc", "", ""][c.codec])),
        "SupportsBaseFrameQP" => Some(bridge::num_bool(false)),
        _ => None,
    };
    if let Some(v) = live {
        *out = v;
        return 0;
    }
    match p.get(&k) {
        Some(v) => {
            *out = cf::retain(v);
            0
        }
        None => ERR_PROPERTY_NOT_SUPPORTED,
    }
}
pub unsafe extern "C" fn VTSessionCopySerializableProperties(s: CFTypeRef, _a: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    let Some(p) = props_of(s) else { return ERR_INVALID_SESSION };
    if out.is_null() {
        return ERR_PARAMETER;
    }
    let g = lock(&p.map);
    let ks: Vec<CFTypeRef> = g.iter().map(|(k, _)| kstr(k)).collect();
    let vs: Vec<CFTypeRef> = g.iter().map(|(_, v)| v.0).collect();
    *out = bridge::dict_from(&ks, &vs, false);
    for k in ks {
        cf::release(k);
    }
    0
}
pub unsafe extern "C" fn VTSessionCopySupportedPropertyDictionary(s: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if props_of(s).is_none() {
        return ERR_INVALID_SESSION;
    }
    if out.is_null() {
        return ERR_PARAMETER;
    }
    let (list, kind): (&[(&str, &str, bool)], &str) = if obj::get::<Comp>(s, comp_tid()).is_some() {
        (
            &[
                ("RealTime", "Boolean", true),
                ("AverageBitRate", "Number", true),
                ("ExpectedFrameRate", "Number", true),
                ("MaxKeyFrameInterval", "Number", true),
                ("MaxKeyFrameIntervalDuration", "Number", true),
                ("AllowFrameReordering", "Boolean", true),
                ("ProfileLevel", "Enumeration", true),
                ("UsingHardwareAcceleratedVideoEncoder", "Boolean", false),
                ("EncoderID", "String", false),
                ("MaxFrameDelayCount", "Number", true),
                ("MaxAllowedFrameQP", "Number", true),
                ("MinAllowedFrameQP", "Number", true),
            ],
            "enc",
        )
    } else if obj::get::<Dec>(s, dec_tid()).is_some() {
        (&[("RealTime", "Boolean", true), ("UsingHardwareAcceleratedVideoDecoder", "Boolean", false)], "dec")
    } else {
        (&[("ScalingMode", "Enumeration", true), ("RealTime", "Boolean", true), ("DestinationColorPrimaries", "Enumeration", true), ("DestinationTransferFunction", "Enumeration", true), ("DestinationYCbCrMatrix", "Enumeration", true)], "xfer")
    };
    let _ = kind;
    let mut keys = Vec::new();
    let mut vals = Vec::new();
    for (name, ty, rw) in list {
        let tk = kstr("Type");
        let tv = kstr(ty);
        let wk = kstr("ReadWriteStatus");
        let wv = kstr(if *rw { "ReadWrite" } else { "ReadOnly" });
        let inner = bridge::dict_from(&[tk, wk], &[tv, wv], false);
        for x in [tk, tv, wk, wv] {
            cf::release(x);
        }
        keys.push(kstr(name));
        vals.push(inner);
    }
    *out = bridge::dict_from(&keys, &vals, false);
    for x in keys.into_iter().chain(vals) {
        cf::release(x);
    }
    0
}

// ------------------------------------------------------------------ Objective-C classes
//
// macOS 15's frame processors (low-latency AI super resolution) run on Apple's neural engine.  There is
// no equivalent here, and apps probe `+isSupported` before using them; the answer is NO.

unsafe extern "C" fn not_supported(_this: u64, _sel: u64) -> u8 {
    0
}

pub fn ensure_classes() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        crate::frameworks::foundation::ensure();
        for name in ["VTLowLatencySuperResolutionScalerConfiguration", "VTLowLatencyFrameInterpolationConfiguration"] {
            let c = objc::define_class(name, 0, 0);
            objc::add_method(c, "isSupported", not_supported as *const () as u64, "B@:", true);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frameworks::audio::ff::Demux;
    use crate::frameworks::coremedia::format::{CMVideoFormatDescriptionCreate, CODEC_H264};
    use std::process::Command;

    fn tmpdir() -> String {
        let d = std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".into());
        let p = format!("{d}/obuntu-vt-{}", std::process::id());
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn ffmpeg(args: &[&str]) {
        let st = Command::new("ffmpeg")
            .stdin(std::process::Stdio::null())
            .args(["-nostdin", "-y", "-loglevel", "error"])
            .args(args)
            .status()
            .expect("ffmpeg CLI");
        assert!(st.success(), "ffmpeg {args:?}");
    }

    struct Captured {
        w: usize,
        h: usize,
        fmt: u32,
        planes: Vec<Vec<u8>>,
        strides: Vec<usize>,
        pts: f64,
        refcon: u64,
    }
    type Sink = Mutex<Vec<Captured>>;

    extern "C" fn dec_out(sink: u64, refcon: u64, status: i32, _flags: u32, img: CFTypeRef, pts: CMTime, _dur: CMTime) {
        assert_eq!(status, 0);
        let sink = unsafe { &*(sink as *const Sink) };
        let (w, h) = (cv::width(img), cv::height(img));
        let n = cv::plane_count(img).max(1);
        let mut planes = Vec::new();
        let mut strides = Vec::new();
        for i in 0..n {
            let (pw, ph) = if cv::plane_count(img) > 0 { (cv::plane_width(img, i), cv::plane_height(img, i)) } else { (w, h) };
            let bpr = cv::bytes_per_row(img, i);
            let _ = pw;
            let rows = ph;
            let base = cv::base(img, i);
            planes.push(unsafe { std::slice::from_raw_parts(base, bpr * rows) }.to_vec());
            strides.push(bpr);
        }
        lock(sink).push(Captured { w, h, fmt: cv::pixel_format(img), planes, strides, pts: pts.seconds(), refcon });
    }

    /// Demux the clip into CMSampleBuffers (what an app feeds a VTDecompressionSession).
    fn clip_samples(path: &str) -> (CFTypeRef, Vec<CFTypeRef>, usize, usize) {
        let mut d = Demux::open(path).expect("demux");
        let st = d.streams.iter().find(|s| s.kind == crate::frameworks::audio::ff::MediaKind::Video).unwrap().clone();
        assert_eq!(st.codec_id, crate::frameworks::audio::ff::codec::H264);
        let atom = bridge::data_new(&st.extradata, false);
        let ak = kstr("avcC");
        let atoms = bridge::dict_from(&[ak], &[atom], false);
        let ek = kstr("SampleDescriptionExtensionAtoms");
        let ext = bridge::dict_from(&[ek], &[atoms], false);
        let mut desc = std::ptr::null();
        unsafe { assert_eq!(CMVideoFormatDescriptionCreate(std::ptr::null(), CODEC_H264, st.width as i32, st.height as i32, ext, &mut desc), 0) };
        let mut samples = Vec::new();
        while let Some(p) = d.read() {
            if p.stream != st.index {
                continue;
            }
            let blk = block::from_bytes(&p.data);
            let ts = st.time_base.den;
            let t = Timing { duration: CMTime::new(p.duration.max(1) * 1, ts), pts: CMTime::new(p.pts, ts), dts: CMTime::new(p.dts, ts) };
            let mut sb = std::ptr::null();
            unsafe { sample::CMSampleBufferCreateReady(std::ptr::null(), blk, desc, 1, 1, &t, 1, &p.data.len(), &mut sb) };
            cf::release(blk);
            samples.push(sb);
        }
        (desc, samples, st.width as usize, st.height as usize)
    }

    fn pix_dict(fmt: u32) -> CFTypeRef {
        let k = kstr("PixelFormatType");
        let v = bridge::num_i64(fmt as i64);
        bridge::dict_from(&[k], &[v], false)
    }
    fn spec_dict(key: &str, v: bool) -> CFTypeRef {
        let k = kstr(key);
        bridge::dict_from(&[k], &[bridge::num_bool(v)], false)
    }

    fn decode_all(desc: CFTypeRef, samples: &[CFTypeRef], spec: CFTypeRef, fmt: u32) -> (Vec<Captured>, bool) {
        let sink: Box<Sink> = Box::new(Mutex::new(Vec::new()));
        let rec = CbRecord { func: dec_out as usize as u64, refcon: &*sink as *const Sink as u64 };
        let mut sess = std::ptr::null();
        unsafe {
            assert_eq!(VTDecompressionSessionCreate(std::ptr::null(), desc, spec, pix_dict(fmt), &rec, &mut sess), 0);
            for (i, sb) in samples.iter().enumerate() {
                let mut info = 0u32;
                assert_eq!(VTDecompressionSessionDecodeFrame(sess, *sb, 0, i as u64, &mut info), 0, "frame {i}");
            }
            assert_eq!(VTDecompressionSessionWaitForAsynchronousFrames(sess), 0);
            let mut hwv = std::ptr::null();
            let key = kstr("UsingHardwareAcceleratedVideoDecoder");
            assert_eq!(VTSessionCopyProperty(sess, key, std::ptr::null(), &mut hwv), 0);
            let hardware = bridge::bool_of(hwv);
            VTDecompressionSessionInvalidate(sess);
            cf::release(sess);
            let v = std::mem::take(&mut *lock(&sink));
            (v, hardware)
        }
    }

    fn rows(plane: &[u8], stride: usize, row_bytes: usize, h: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(row_bytes * h);
        for y in 0..h {
            out.extend_from_slice(&plane[y * stride..y * stride + row_bytes]);
        }
        out
    }

    fn make_clip(name: &str) -> (String, String) {
        let dir = tmpdir();
        let clip = format!("{dir}/{name}.mp4");
        ffmpeg(&["-f", "lavfi", "-i", "testsrc=size=320x240:rate=15", "-frames:v", "30", "-pix_fmt", "yuv420p", "-c:v", "libx264", "-g", "10", "-bf", "0", "-preset", "veryfast", &clip]);
        (dir, clip)
    }

    #[test]
    fn decode_h264_software_matches_ffmpeg_exactly() {
        if crate::frameworks::audio::ff::get().is_none() {
            eprintln!("SKIP VT decode: libavcodec 62 not available");
            return;
        }
        let (dir, clip) = make_clip("sw");
        let reference = format!("{dir}/sw.yuv");
        ffmpeg(&["-i", &clip, "-pix_fmt", "yuv420p", "-f", "rawvideo", &reference]);
        let refbytes = std::fs::read(&reference).unwrap();
        let (desc, samples, w, h) = clip_samples(&clip);
        assert_eq!((w, h, samples.len()), (320, 240, 30));
        let (frames, hardware) = decode_all(desc, &samples, spec_dict("EnableHardwareAcceleratedVideoDecoder", false), cv::PF_I420);
        assert!(!hardware, "software session must report no hardware decoder");
        assert_eq!(frames.len(), 30, "decoded frame count");
        let frame_size = w * h * 3 / 2;
        for (i, f) in frames.iter().enumerate() {
            assert_eq!((f.w, f.h, f.fmt), (320, 240, cv::PF_I420));
            let mut got = Vec::new();
            got.extend(rows(&f.planes[0], f.strides[0], w, h));
            got.extend(rows(&f.planes[1], f.strides[1], w / 2, h / 2));
            got.extend(rows(&f.planes[2], f.strides[2], w / 2, h / 2));
            assert_eq!(got, refbytes[i * frame_size..(i + 1) * frame_size], "frame {i} differs from the ffmpeg reference");
            assert!((f.pts - i as f64 / 15.0).abs() < 1e-6, "pts of frame {i}: {}", f.pts);
            assert_eq!(f.refcon, i as u64, "source refcon follows the frame");
        }
        // known pixel values: testsrc's first frame, luma at the top-left of the colour-bar area
        let y0 = frames[0].planes[0][0];
        assert_eq!(y0, refbytes[0]);
        eprintln!("software H.264 decode: 30/30 frames identical to ffmpeg, luma(0,0)={y0}");
    }

    #[test]
    fn decode_h264_on_nvdec_or_vaapi_matches_reference() {
        if crate::frameworks::audio::ff::get().is_none() {
            eprintln!("SKIP VT hw decode: libavcodec 62 not available");
            return;
        }
        let caps = hw::caps();
        if !caps.hw_decode(hw::H264) {
            eprintln!("SKIP VT hw decode: no NVDEC/VA-API H.264 decoder on this machine ({caps:?})");
            return;
        }
        let (dir, clip) = make_clip("hw");
        let reference = format!("{dir}/hw.nv12");
        ffmpeg(&["-i", &clip, "-pix_fmt", "nv12", "-f", "rawvideo", &reference]);
        let refbytes = std::fs::read(&reference).unwrap();
        let (desc, samples, w, h) = clip_samples(&clip);
        let (frames, hardware) = decode_all(desc, &samples, spec_dict("RequireHardwareAcceleratedVideoDecoder", true), cv::PF_NV12_VIDEO);
        assert!(hardware, "Require... session must run on hardware");
        assert_eq!(frames.len(), 30, "decoded frame count on hardware ({})", if caps.nvdec[hw::H264] { "NVDEC" } else { "VA-API" });
        let frame_size = w * h * 3 / 2;
        let mut worst = 0u8;
        for (i, f) in frames.iter().enumerate() {
            assert_eq!((f.w, f.h, f.fmt), (320, 240, cv::PF_NV12_VIDEO));
            let mut got = rows(&f.planes[0], f.strides[0], w, h);
            got.extend(rows(&f.planes[1], f.strides[1], w, h / 2));
            let want = &refbytes[i * frame_size..(i + 1) * frame_size];
            for (a, b) in got.iter().zip(want.iter()) {
                worst = worst.max(a.abs_diff(*b));
            }
        }
        eprintln!("hardware H.264 decode ({}): 30/30 frames, max |diff| vs software reference = {worst}", if caps.nvdec[hw::H264] { "NVDEC" } else { "VA-API" });
        assert!(worst <= 2, "hardware decode differs from the reference by {worst}");
    }

    #[test]
    fn decode_h264_on_vaapi_matches_reference() {
        let Some(ffl) = crate::frameworks::audio::ff::get() else {
            eprintln!("SKIP VA-API decode: libavcodec 62 not available");
            return;
        };
        let caps = hw::caps();
        if !caps.vaapi_dec[hw::H264] {
            eprintln!("SKIP VA-API decode: no VA-API H.264 decoder on this machine");
            return;
        }
        let (dir, clip) = make_clip("va");
        let reference = format!("{dir}/va.nv12");
        ffmpeg(&["-i", &clip, "-pix_fmt", "nv12", "-f", "rawvideo", &reference]);
        let refbytes = std::fs::read(&reference).unwrap();
        let (desc, samples, w, h) = clip_samples(&clip);
        let mut dec = match Decoder::open_one(ffl, hw::H264, w as i32, h as i32, "vaapi") {
            Ok(d) => d,
            Err(e) => {
                eprintln!("SKIP VA-API decode: {e} (node {:?})", caps.vaapi_node);
                return;
            }
        };
        let headers = format::annexb_headers(desc);
        let mut frames = Vec::new();
        for (i, sb) in samples.iter().enumerate() {
            let bytes = block::bytes(unsafe { sample::CMSampleBufferGetDataBuffer(*sb) }).unwrap();
            let payload = codec::avcc_to_annexb(&bytes, 4, if i == 0 { &headers } else { &[] });
            dec.decode(&payload, i as i64 + 1, &mut frames).unwrap();
        }
        dec.flush(&mut frames);
        assert_eq!(frames.len(), 30, "VA-API decoded frames");
        let frame_size = w * h * 3 / 2;
        let mut worst = 0u8;
        for (i, f) in frames.iter().enumerate() {
            assert_eq!(f.fmt, pix::NV12);
            let mut got = rows(&f.planes[0], f.strides[0], w, h);
            got.extend(rows(&f.planes[1], f.strides[1], w, h / 2));
            for (a, b) in got.iter().zip(refbytes[i * frame_size..(i + 1) * frame_size].iter()) {
                worst = worst.max(a.abs_diff(*b));
            }
        }
        eprintln!("VA-API H.264 decode ({:?}): 30/30 frames, max |diff| vs software reference = {worst}", caps.vaapi_node);
        assert!(worst <= 2, "VA-API decode differs by {worst}");
    }

    #[test]
    fn decode_to_bgra_has_the_expected_colours() {
        if crate::frameworks::audio::ff::get().is_none() || crate::frameworks::audio::ff::get().and_then(|f| f.sws.as_ref()).is_none() {
            eprintln!("SKIP VT bgra: libavcodec/libswscale not available");
            return;
        }
        let (dir, clip) = make_clip("bgra");
        let reference = format!("{dir}/bgra.raw");
        ffmpeg(&["-i", &clip, "-frames:v", "1", "-pix_fmt", "bgra", "-f", "rawvideo", &reference]);
        let refbytes = std::fs::read(&reference).unwrap();
        let (desc, samples, w, _h) = clip_samples(&clip);
        let (frames, _) = decode_all(desc, &samples[..1], spec_dict("EnableHardwareAcceleratedVideoDecoder", false), cv::PF_BGRA);
        assert_eq!(frames.len(), 1);
        let f = &frames[0];
        assert_eq!(f.fmt, cv::PF_BGRA);
        let mut worst = 0u8;
        for y in (0..240).step_by(7) {
            for x in (0..w).step_by(5) {
                for c in 0..3 {
                    let a = f.planes[0][y * f.strides[0] + x * 4 + c];
                    let b = refbytes[(y * w + x) * 4 + c];
                    worst = worst.max(a.abs_diff(b));
                }
            }
        }
        if worst > 3 {
            for (x, y) in [(0usize, 0usize), (160, 100), (10, 200), (300, 20)] {
                let a: Vec<u8> = (0..4).map(|c| f.planes[0][y * f.strides[0] + x * 4 + c]).collect();
                let b: Vec<u8> = (0..4).map(|c| refbytes[(y * w + x) * 4 + c]).collect();
                eprintln!("pixel ({x},{y}): ours {a:?} ffmpeg {b:?}");
            }
            eprintln!("strides {:?} planes {}", f.strides, f.planes.len());
        }
        assert!(worst <= 3, "BGRA conversion differs from ffmpeg's by {worst}");
        eprintln!("BGRA output: max channel diff vs ffmpeg = {worst}");
    }

    extern "C" fn enc_out(sink: u64, refcon: u64, status: i32, _flags: u32, sb: CFTypeRef) {
        assert_eq!(status, 0);
        let sink = unsafe { &*(sink as *const Mutex<Vec<(CFTypeRef, u64)>>) };
        lock(sink).push((cf::retain(sb), refcon));
    }

    fn source_frame(i: usize, w: usize, h: usize) -> Vec<u8> {
        let mut px = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let o = (y * w + x) * 4;
                // smooth moving gradient + a square: encoder-friendly content
                px[o] = ((x + i * 3) * 255 / w) as u8;
                px[o + 1] = (y * 255 / h) as u8;
                px[o + 2] = (128 + 100 * ((i as f64 / 5.0).sin()) as i32) as u8;
                px[o + 3] = 255;
                if x > 20 + i && x < 60 + i && y > 30 && y < 70 {
                    px[o] = 250;
                    px[o + 1] = 40;
                    px[o + 2] = 30;
                }
            }
        }
        px
    }

    fn psnr(a: &[u8], b: &[u8]) -> f64 {
        let mut se = 0f64;
        let mut n = 0f64;
        for (p, q) in a.chunks(4).zip(b.chunks(4)) {
            for c in 0..3 {
                let d = p[c] as f64 - q[c] as f64;
                se += d * d;
                n += 1.0;
            }
        }
        10.0 * (255.0 * 255.0 / (se / n).max(1e-9)).log10()
    }

    fn encode_round_trip(hardware: bool) {
        let (w, h, n) = (320usize, 240usize, 30usize);
        let sink: Box<Mutex<Vec<(CFTypeRef, u64)>>> = Box::new(Mutex::new(Vec::new()));
        let mut sess = std::ptr::null();
        let spec = spec_dict(if hardware { "RequireHardwareAcceleratedVideoEncoder" } else { "EnableHardwareAcceleratedVideoEncoder" }, hardware);
        unsafe {
            assert_eq!(VTCompressionSessionCreate(std::ptr::null(), w as i32, h as i32, CODEC_H264, spec, std::ptr::null(), std::ptr::null(), enc_out as usize as u64, &*sink as *const _ as u64, &mut sess), 0);
            let set = |k: &str, v: CFTypeRef| {
                let kk = kstr(k);
                assert_eq!(VTSessionSetProperty(sess, kk, v), 0);
            };
            set("AverageBitRate", bridge::num_i64(1_500_000));
            set("ExpectedFrameRate", bridge::num_i64(15));
            set("MaxKeyFrameInterval", bridge::num_i64(10));
            set("AllowFrameReordering", bridge::num_bool(false));
            set("RealTime", bridge::num_bool(true));
            assert_eq!(VTCompressionSessionPrepareToEncodeFrames(sess), 0);
            let mut hwv = std::ptr::null();
            let key = kstr("UsingHardwareAcceleratedVideoEncoder");
            assert_eq!(VTSessionCopyProperty(sess, key, std::ptr::null(), &mut hwv), 0);
            assert_eq!(bridge::bool_of(hwv), hardware, "UsingHardwareAcceleratedVideoEncoder");
            let mut sources = Vec::new();
            for i in 0..n {
                let px = source_frame(i, w, h);
                let img = cv::create_bgra(w, h, &px, w * 4);
                assert!(!img.is_null());
                let mut info = 0u32;
                assert_eq!(VTCompressionSessionEncodeFrame(sess, img, CMTime::new(i as i64, 15), CMTime::new(1, 15), std::ptr::null(), i as u64, &mut info), 0, "encode frame {i}");
                sources.push(px);
            }
            assert_eq!(VTCompressionSessionCompleteFrames(sess, time::INVALID), 0);
            VTCompressionSessionInvalidate(sess);
            let out = std::mem::take(&mut *lock(&sink));
            assert_eq!(out.len(), n, "encoded sample count");
            let mut keys = 0;
            for (i, (sb, refcon)) in out.iter().enumerate() {
                assert_eq!(*refcon, i as u64);
                let t = sample::pts(*sb);
                assert!((t.seconds() - i as f64 / 15.0).abs() < 1e-6);
                let arr = sample::CMSampleBufferGetSampleAttachmentsArray(*sb, 0);
                let not_sync = if arr.is_null() { false } else { !bridge::dict_get(bridge::arr_get(arr, 0), kstr("NotSync")).is_null() };
                if !not_sync {
                    keys += 1;
                }
            }
            assert!(keys >= 3, "key frames {keys} (interval 10 over 30 frames)");
            let desc = sample::CMSampleBufferGetFormatDescription(out[0].0);
            let dim = format::CMVideoFormatDescriptionGetDimensions(desc);
            assert_eq!((dim.width, dim.height), (320, 240));
            // decode what the encoder produced
            let samples: Vec<CFTypeRef> = out.iter().map(|o| o.0).collect();
            let (frames, _) = decode_all(desc, &samples, spec_dict("EnableHardwareAcceleratedVideoDecoder", false), cv::PF_BGRA);
            assert_eq!(frames.len(), n, "re-decoded frame count");
            let mut worst_psnr = 1e9f64;
            for (i, f) in frames.iter().enumerate() {
                let got = rows(&f.planes[0], f.strides[0], w * 4, h);
                let p = psnr(&got, &sources[i]);
                worst_psnr = worst_psnr.min(p);
            }
            eprintln!("H.264 encode ({}) -> decode: 30 frames, worst PSNR {worst_psnr:.1} dB", if hardware { "NVENC" } else { "software x264" });
            assert!(worst_psnr > 28.0, "round trip PSNR {worst_psnr}");
            cf::release(sess);
        }
    }

    #[test]
    fn encode_software_round_trip() {
        if crate::frameworks::audio::ff::get().is_none() {
            eprintln!("SKIP VT encode: libavcodec 62 not available");
            return;
        }
        encode_round_trip(false);
    }

    #[test]
    fn encode_nvenc_round_trip() {
        if crate::frameworks::audio::ff::get().is_none() || !hw::caps().nvenc[hw::H264] {
            eprintln!("SKIP VT NVENC: no NVENC H.264 encoder on this machine");
            return;
        }
        encode_round_trip(true);
    }

    #[test]
    fn pixel_transfer_scales_and_converts() {
        if crate::frameworks::audio::ff::get().and_then(|f| f.sws.as_ref()).is_none() {
            eprintln!("SKIP VT pixel transfer: libswscale not available");
            return;
        }
        let (w, h) = (64usize, 48usize);
        let mut px = vec![0u8; w * h * 4];
        for p in px.chunks_mut(4) {
            p.copy_from_slice(&[200, 100, 50, 255]); // B G R A
        }
        let src = cv::create_bgra(w, h, &px, w * 4);
        let dst = cv::create_bgra(32, 24, &vec![0u8; 32 * 24 * 4], 32 * 4);
        let mut s = std::ptr::null();
        unsafe {
            assert_eq!(VTPixelTransferSessionCreate(std::ptr::null(), &mut s), 0);
            assert_eq!(VTPixelTransferSessionTransferImage(s, src, dst), 0);
            VTPixelTransferSessionInvalidate(s);
        }
        let b = unsafe { std::slice::from_raw_parts(cv::base(dst, 0), 4) };
        assert!(b[0].abs_diff(200) <= 2 && b[1].abs_diff(100) <= 2 && b[2].abs_diff(50) <= 2, "scaled colour {b:?}");
    }

    #[test]
    fn hardware_support_is_reported_from_the_probe() {
        let caps = hw::caps();
        for (i, name) in hw::NAMES.iter().enumerate() {
            eprintln!("{name}: hw decode {} (nvdec {} vaapi {}), hw encode {} (nvenc {} vaapi {})", caps.hw_decode(i), caps.nvdec[i], caps.vaapi_dec[i], caps.hw_encode(i), caps.nvenc[i], caps.vaapi_enc[i]);
        }
        unsafe {
            assert_eq!(VTIsHardwareDecodeSupported(CODEC_H264), u8::from(caps.hw_decode(hw::H264)));
            assert_eq!(VTIsHardwareDecodeSupported(0x12345678), 0);
        }
    }
}
