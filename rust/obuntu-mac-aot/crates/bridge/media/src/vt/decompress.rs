//! `VTDecompressionSession`.

use super::codec::{self, Decoder, Frame, HwMode, Scaler};
use super::props::Props;
use super::*;
use crate::obj::{self, lock, Kind};
use crate::sample::{self, Timing};
use crate::time::{self, CMTime};
use crate::{block, format};
use obuntu_bridge_audio::guest;
use std::sync::Mutex;

struct Pending {
    /// Number of the sample, in decoding order.
    seq: i64,
    refcon: u64,
    pts: CMTime,
    dur: CMTime,
    /// The output handler of this frame (0 when the session has a callback).
    handler: u64,
}
impl Drop for Pending {
    fn drop(&mut self) {
        guest::release_block(self.handler);
    }
}

struct State {
    dec: Option<Decoder>,
    scaler: Scaler,
    seq: i64,
    pending: HashMap<i64, Pending>,
    /// Parameter sets as Annex B, repeated before key frames.
    headers: Vec<u8>,
    nal_len: usize,
    need_headers: bool,
}

pub struct Session {
    pub props: Props,
    pub hardware: bool,
    codec: usize,
    fmt: Mutex<usize>,
    callback: (u64, u64),
    pixel_format: u32,
    st: Mutex<State>,
}
impl Drop for Session {
    fn drop(&mut self) {
        cf::release(*lock(&self.fmt) as CFTypeRef);
    }
}

/// `VTDecompressionOutputCallbackRecord`.
#[repr(C)]
pub struct CallbackRecord {
    pub func: u64,
    pub refcon: u64,
}

/// The first pixel format the app accepts that can be produced (NV12 when it does not say).
fn choose_pixel_format(attrs: CFTypeRef) -> Option<u32> {
    let usable = |f: u32| ff_for_cv(f).is_some() && cv::supports(f);
    let mut wanted = cf::dict_get_text(attrs, "PixelFormatType");
    if wanted.is_null() {
        // The name of the constant stands in for its value while CoreVideo leaves it undefined.
        wanted = cf::dict_get_text(attrs, "kCVPixelBufferPixelFormatTypeKey");
    }
    if wanted.is_null() {
        return [cv::PF_NV12_VIDEO, cv::PF_BGRA].into_iter().find(|f| usable(*f));
    }
    if let Some(f) = cf::num_as_i64(wanted) {
        return Some(f as u32).filter(|f| usable(*f));
    }
    cf::arr_values(wanted).into_iter().filter_map(cf::num_as_i64).map(|f| f as u32).find(|f| usable(*f))
}

pub unsafe extern "C" fn VTDecompressionSessionCreate(_a: CFTypeRef, desc: CFTypeRef, spec: CFTypeRef, attrs: CFTypeRef, rec: *const CallbackRecord, out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return ERR_PARAMETER;
    }
    *out = std::ptr::null();
    let Some(f) = format::fmt(desc) else { return ERR_PARAMETER };
    let Some(codec) = codec_index(f.subtype) else { return ERR_NO_DECODER };
    let Some(pixel_format) = choose_pixel_format(attrs) else { return ERR_PIXEL_TRANSFER_NOT_SUPPORTED };
    let mode: HwMode = hw_mode(spec, "Decoder");
    let dec = match Decoder::open(codec, f.dims.0, f.dims.1, mode) {
        Ok(d) => d,
        Err(e) => {
            if std::env::var_os("OBUNTU_MAC_TRACE_MEDIA").is_some() {
                eprintln!("[media] VTDecompressionSessionCreate: {e}");
            }
            return ERR_NO_DECODER;
        }
    };
    let nal_codec = codec <= hw::HEVC;
    let session = Session {
        props: Props::default(),
        hardware: dec.hardware,
        codec,
        fmt: Mutex::new(cf::retain(desc) as usize),
        callback: if rec.is_null() { (0, 0) } else { ((*rec).func, (*rec).refcon) },
        pixel_format,
        st: Mutex::new(State {
            dec: Some(dec),
            scaler: Scaler::new(),
            seq: 0,
            pending: HashMap::new(),
            headers: if nal_codec { format::annexb_headers(desc) } else { Vec::new() },
            nal_len: if nal_codec { format::nal_length_size(desc) as usize } else { 0 },
            need_headers: true,
        }),
    };
    *out = obj::new(Kind::DecompressionSession, session);
    0
}

/// Pairs decoded frames with what the app passed in for them.
fn collect(d: &Session, st: &mut State, frames: Vec<Frame>) -> Vec<(Pending, CFTypeRef)> {
    frames
        .into_iter()
        .filter_map(|f| {
            let p = st.pending.remove(&f.tag)?;
            Some((p, frame_to_pixel_buffer(&f, d.pixel_format, &mut st.scaler)))
        })
        .collect()
}

/// Hands images to the app. Called without the session locked: callbacks may use the session.
fn deliver(d: &Session, done: Vec<(Pending, CFTypeRef)>) {
    for (p, image) in done {
        let status = if image.is_null() { ERR_ALLOCATION } else { 0 };
        report(d, &p, status, image);
        cv::release(image);
    }
}
fn report(d: &Session, p: &Pending, status: i32, image: CFTypeRef) {
    guest::attach_thread();
    let status = status as u32 as u64;
    if p.handler != 0 {
        guest::call_with_structs(guest::block_entry(p.handler), &[p.handler, status, 0, image as u64], p.pts, p.dur);
    } else if d.callback.0 != 0 {
        guest::call_with_structs(d.callback.0, &[d.callback.1, p.refcon, status, 0, image as u64], p.pts, p.dur);
    }
}

/// Byte ranges of the samples in a buffer's data.
fn split(total: usize, n: usize, sizes: &[usize]) -> Vec<(usize, usize)> {
    if n <= 1 || sizes.is_empty() {
        return vec![(0, total)];
    }
    let mut at = 0;
    (0..n)
        .map(|i| {
            let size = if sizes.len() == 1 { sizes[0] } else { sizes.get(i).copied().unwrap_or(0) };
            at += size;
            (at - size, size)
        })
        .collect()
}

/// Frames a decoder may still be holding back; older ones never produce a picture
/// (VP9's invisible reference frames).
const MAX_DELAY: i64 = 64;
/// The time base decoders are opened with.
const TAGS_PER_SECOND: f64 = 1_000_000.0;

fn decode(d: &Session, sbuf: CFTypeRef, refcon: u64, handler: u64) -> i32 {
    let Some((blk, fmt, n, timing, sizes)) = sample::with(sbuf, |b| (b.block, b.fmt, b.n.max(1), b.timing.clone(), b.sizes.clone())) else { return ERR_PARAMETER };
    let Some(data) = block::bytes(blk) else { return ERR_DECODER_BAD_DATA };
    let mut st = lock(&d.st);
    if st.dec.is_none() {
        return ERR_INVALID_SESSION;
    }
    // A new format description brings new parameter sets.
    {
        let mut cur = lock(&d.fmt);
        if !fmt.is_null() && fmt as usize != *cur && !format::equal_fmt(fmt, *cur as CFTypeRef) {
            if d.codec <= hw::HEVC {
                st.headers = format::annexb_headers(fmt);
                st.nal_len = format::nal_length_size(fmt) as usize;
                st.need_headers = true;
            }
            cf::release(std::mem::replace(&mut *cur, cf::retain(fmt) as usize) as CFTypeRef);
        }
    }
    let mut frames = Vec::new();
    let mut result = 0;
    for (i, (off, size)) in split(data.len(), n, &sizes).into_iter().enumerate() {
        let Some(bytes) = data.get(off..off + size) else {
            result = ERR_DECODER_BAD_DATA;
            break;
        };
        let none = Timing { duration: time::INVALID, pts: time::INVALID, dts: time::INVALID };
        let t = timing.get(if timing.len() == 1 { 0 } else { i }).copied().unwrap_or(none);
        let pts = if timing.len() == 1 && i > 0 { time::CMTimeAdd(t.pts, time::CMTimeMultiply(t.duration, i as i32)) } else { t.pts };
        st.seq += 1;
        let seq = st.seq;
        st.pending.retain(|_, p| p.seq >= seq - MAX_DELAY);
        // Hardware decoders put the timestamps they are given in order, so a frame can only
        // be recognised by a number that rises with its presentation time.
        let mut tag = if pts.is_numeric() { (pts.seconds() * TAGS_PER_SECOND).round() as i64 } else { seq };
        while st.pending.contains_key(&tag) {
            tag += 1;
        }
        st.pending.insert(tag, Pending { seq, refcon, pts, dur: t.duration, handler: guest::copy_block(handler) });
        let st = &mut *st;
        let payload = if d.codec <= hw::HEVC {
            let key = codec::is_key_avcc(bytes, st.nal_len.max(1), d.codec == hw::HEVC);
            let headers: &[u8] = if key || st.need_headers { &st.headers } else { &[] };
            st.need_headers = false;
            codec::avcc_to_annexb(bytes, st.nal_len.max(1), headers)
        } else {
            bytes.to_vec()
        };
        let Some(dec) = st.dec.as_mut() else { return ERR_INVALID_SESSION };
        if let Err(e) = dec.decode(&payload, tag, &mut frames) {
            if std::env::var_os("OBUNTU_MAC_TRACE_MEDIA").is_some() {
                eprintln!("[media] video decode: {e}");
            }
            st.pending.remove(&tag);
            result = ERR_DECODER_BAD_DATA;
            break;
        }
    }
    let done = collect(d, &mut st, frames);
    drop(st);
    deliver(d, done);
    result
}

/// Decoding finishes before the call returns, so `kVTDecodeInfo_Asynchronous` is never set.
unsafe fn clear_info(info: *mut u32) {
    if !info.is_null() {
        *info = 0;
    }
}
pub unsafe extern "C" fn VTDecompressionSessionDecodeFrame(s: CFTypeRef, sbuf: CFTypeRef, _flags: u32, refcon: u64, info: *mut u32) -> i32 {
    let Some(d) = obj::get::<Session>(s) else { return ERR_INVALID_SESSION };
    clear_info(info);
    decode(d, sbuf, refcon, 0)
}
pub unsafe extern "C" fn VTDecompressionSessionDecodeFrameWithOutputHandler(s: CFTypeRef, sbuf: CFTypeRef, _flags: u32, info: *mut u32, handler: u64) -> i32 {
    let Some(d) = obj::get::<Session>(s) else { return ERR_INVALID_SESSION };
    clear_info(info);
    decode(d, sbuf, 0, handler)
}
/// Emits the frames the decoder is holding back for reordering.
pub unsafe extern "C" fn VTDecompressionSessionFinishDelayedFrames(s: CFTypeRef) -> i32 {
    let Some(d) = obj::get::<Session>(s) else { return ERR_INVALID_SESSION };
    let done = {
        let mut st = lock(&d.st);
        let Some(dec) = st.dec.as_mut() else { return ERR_INVALID_SESSION };
        let mut frames = Vec::new();
        dec.flush(&mut frames);
        st.need_headers = true;
        let done = collect(d, &mut st, frames);
        st.pending.clear();
        done
    };
    deliver(d, done);
    0
}
pub unsafe extern "C" fn VTDecompressionSessionWaitForAsynchronousFrames(s: CFTypeRef) -> i32 {
    let Some(d) = obj::get::<Session>(s) else { return ERR_INVALID_SESSION };
    if lock(&d.st).pending.is_empty() { 0 } else { VTDecompressionSessionFinishDelayedFrames(s) }
}
pub unsafe extern "C" fn VTDecompressionSessionCanAcceptFormatDescription(s: CFTypeRef, desc: CFTypeRef) -> u8 {
    let (Some(d), Some(f)) = (obj::get::<Session>(s), format::fmt(desc)) else { return 0 };
    u8::from(codec_index(f.subtype) == Some(d.codec))
}
pub unsafe extern "C" fn VTDecompressionSessionInvalidate(s: CFTypeRef) {
    if let Some(d) = obj::get::<Session>(s) {
        let mut st = lock(&d.st);
        st.dec = None;
        st.pending.clear();
    }
}
pub unsafe extern "C" fn VTDecompressionSessionGetTypeID() -> usize {
    Kind::DecompressionSession.type_id()
}
/// True when the machine decodes the codec and CoreVideo can hold the NV12 pictures that
/// apps ask hardware decoders for.
pub unsafe extern "C" fn VTIsHardwareDecodeSupported(codec: u32) -> u8 {
    static NV12: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    codec_index(codec).map_or(0, |i| u8::from(hw::caps().hw_decode(i) && *NV12.get_or_init(|| cv::supports(cv::PF_NV12_VIDEO))))
}
/// Every decoder this machine has is always available to sessions, so opting in to one
/// changes nothing.
pub unsafe extern "C" fn VTRegisterSupplementalVideoDecoderIfAvailable(_codec: u32) {}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, *const ())] = &[
        ("_VTDecompressionSessionCreate", VTDecompressionSessionCreate as *const ()),
        ("_VTDecompressionSessionDecodeFrame", VTDecompressionSessionDecodeFrame as *const ()),
        ("_VTDecompressionSessionDecodeFrameWithOutputHandler", VTDecompressionSessionDecodeFrameWithOutputHandler as *const ()),
        ("_VTDecompressionSessionFinishDelayedFrames", VTDecompressionSessionFinishDelayedFrames as *const ()),
        ("_VTDecompressionSessionWaitForAsynchronousFrames", VTDecompressionSessionWaitForAsynchronousFrames as *const ()),
        ("_VTDecompressionSessionCanAcceptFormatDescription", VTDecompressionSessionCanAcceptFormatDescription as *const ()),
        ("_VTDecompressionSessionInvalidate", VTDecompressionSessionInvalidate as *const ()),
        ("_VTDecompressionSessionGetTypeID", VTDecompressionSessionGetTypeID as *const ()),
        ("_VTIsHardwareDecodeSupported", VTIsHardwareDecodeSupported as *const ()),
        ("_VTRegisterSupplementalVideoDecoderIfAvailable", VTRegisterSupplementalVideoDecoderIfAvailable as *const ()),
    ];
    syms.extend(entries.iter().map(|&(name, f)| (name, f as usize)));
}
