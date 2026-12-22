//! `AVAssetReader` and its track outputs: a file's samples, compressed or decoded.

use super::asset::{self, Track};
use super::util::*;
use crate::time::{self, CMTime};
use crate::vt::{decompress as vt, ff_for_cv};
use crate::{block, cv, format, sample, sample::Timing};
use obuntu_bridge_audio::cf::{self, CFTypeRef};
use obuntu_bridge_audio::converter::Conv;
use obuntu_bridge_audio::ff::{Demux, MediaKind};
use obuntu_bridge_audio::types::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

// AVAssetReaderStatus
const READING: i64 = 1;
const COMPLETED: i64 = 2;
const FAILED: i64 = 3;
const CANCELLED: i64 = 4;

#[derive(Default)]
struct Reader {
    asset: Mutex<Strong>,
    outputs: Mutex<Vec<Strong>>,
    status: Mutex<(i64, Strong)>,
}
static READERS: States<Reader> = States::new();

/// Linear PCM described by an audio settings dictionary, with `native` for what it leaves out.
/// `None` when the settings ask for something other than linear PCM.
pub fn pcm_from_settings(settings: u64, native: Asbd) -> Option<Asbd> {
    let get = |k: &str| setting_i64(settings, &[k]);
    if get("AVFormatIDKey").is_some_and(|f| f as u32 != F_LPCM) {
        return None;
    }
    let bits = get("AVLinearPCMBitDepthKey").unwrap_or(if native.is_pcm() { native.bits as i64 } else { 16 }) as u32;
    let float = get("AVLinearPCMIsFloatKey").map_or(native.is_pcm() && native.flags & FF_FLOAT != 0 && bits == native.bits, |v| v != 0);
    let planar = get("AVLinearPCMIsNonInterleaved").is_some_and(|v| v != 0);
    let channels = get("AVNumberOfChannelsKey").unwrap_or(native.channels as i64).max(1) as u32;
    let rate = setting(settings, &["AVSampleRateKey"]);
    let rate = cf::num_as_f64(rate as CFTypeRef).unwrap_or(native.rate);
    let frame = bits / 8 * if planar { 1 } else { channels };
    let mut flags = FF_PACKED | if float { FF_FLOAT } else { FF_SIGNED_INT };
    if planar {
        flags |= FF_NON_INTERLEAVED;
    }
    if get("AVLinearPCMIsBigEndianKey").is_some_and(|v| v != 0) {
        flags |= FF_BIG_ENDIAN;
    }
    let supported = matches!((bits, float), (8 | 16 | 24 | 32, false) | (32 | 64, true));
    supported.then_some(Asbd { rate, format_id: F_LPCM, flags, bytes_per_packet: frame, frames_per_packet: 1, bytes_per_frame: frame, channels, bits, reserved: 0 })
}

/// Everything a converter has ready, one plane after the other.
pub fn drain(conv: &mut Conv) -> (Vec<u8>, usize) {
    let (dst, frames) = (conv.dst, conv.available_frames());
    let (planes, plane) = (dst.n_buffers() as usize, frames * dst.bytes_per_frame as usize);
    let mut bytes = vec![0u8; planes * plane];
    let mut bufs: Vec<AudioBuffer> = (0..planes)
        .map(|i| AudioBuffer { channels: dst.channels / planes as u32, size: plane as u32, data: bytes.as_mut_ptr().wrapping_add(i * plane) })
        .collect();
    let n = if frames == 0 { 0 } else { conv.emit(frames, &mut bufs) };
    (bytes, n)
}

/// Everything a converter has ready as one sample buffer starting at `pts`, and its length in
/// frames; `None` when there is nothing. `desc` describes the converter's output.
pub fn pcm_sample(conv: &mut Conv, desc: CFTypeRef, pts: CMTime) -> Option<(CFTypeRef, usize)> {
    let (bytes, n) = drain(conv);
    if n == 0 {
        return None;
    }
    let blk = block::from_bytes(&bytes);
    let size = conv.dst.bytes_per_frame as usize * conv.dst.n_buffers() as usize;
    let timing = Timing { duration: CMTime::new(1, conv.dst.rate as i32), pts, dts: time::INVALID };
    let s = sample::create(blk, std::ptr::null(), desc, n, vec![timing], vec![size], true, (0, 0));
    cf::release(blk);
    Some((s, n))
}

/// Pictures leave the decoder in decoding order and are handed out in presentation order.
#[derive(Default)]
struct Reorder {
    /// Sent to the decoder and not back yet.
    pending: Vec<f64>,
    decoded: Vec<(f64, usize)>,
    /// Decoding time of the newest packet: no later packet is presented before it.
    reached: f64,
}
impl Reorder {
    fn next(&mut self) -> Option<CFTypeRef> {
        let (i, first) = self.decoded.iter().map(|x| x.0).enumerate().min_by(|a, b| a.1.total_cmp(&b.1))?;
        let certain = first <= self.reached && self.pending.iter().all(|p| *p > first);
        certain.then(|| self.decoded.swap_remove(i).1 as CFTypeRef)
    }
}

/// How an output hands out its samples.
enum Decode {
    /// As they are in the file.
    Passthrough,
    Video { session: usize, ready: Arc<Mutex<Reorder>> },
    Audio { conv: Conv, desc: usize, first: Option<CMTime>, frames: i64 },
}
impl Drop for Decode {
    fn drop(&mut self) {
        match self {
            Decode::Passthrough => {}
            Decode::Video { session, ready } => {
                unsafe { vt::VTDecompressionSessionInvalidate(*session as CFTypeRef) };
                cf::release(*session as CFTypeRef);
                lock(ready).decoded.drain(..).for_each(|s| cf::release(s.1 as CFTypeRef));
                // The reference the session's callback used.
                drop(unsafe { Arc::from_raw(Arc::as_ptr(ready)) });
            }
            Decode::Audio { desc, .. } => cf::release(*desc as CFTypeRef),
        }
    }
}

/// One track being read.
pub struct Source {
    demux: Demux,
    decode: Decode,
    /// Nothing is left in the file.
    pub ended: bool,
}

#[derive(Default)]
struct Output {
    track: Mutex<Strong>,
    settings: Mutex<Strong>,
    reader: Mutex<Weak>,
    source: Mutex<Option<Source>>,
    may_share: AtomicBool,
}
static OUTPUTS: States<Output> = States::new();

extern "C" fn decoded(ready: u64, _frame: u64, status: i32, _flags: u32, image: CFTypeRef, pts: CMTime, duration: CMTime) {
    let ready = unsafe { &*(ready as *const Mutex<Reorder>) };
    let at = pts.seconds();
    lock(ready).pending.retain(|p| *p != at);
    if status != 0 || image.is_null() {
        return;
    }
    let (mut desc, mut s): (CFTypeRef, CFTypeRef) = (std::ptr::null(), std::ptr::null());
    let timing = Timing { duration, pts, dts: time::INVALID };
    unsafe {
        format::CMVideoFormatDescriptionCreateForImageBuffer(std::ptr::null(), image, &mut desc);
        sample::CMSampleBufferCreateReadyWithImageBuffer(std::ptr::null(), image, desc, &timing, &mut s);
    }
    cf::release(desc);
    lock(ready).decoded.push((at, s as usize));
}

/// Opens a file to read one track, as it is or decoded as `settings` say.
pub fn open(track: &Track, settings: u64, path: &str) -> Result<Source, (i64, &'static str)> {
    let demux = Demux::open(path).ok_or((ERR_FILE_FORMAT, "The file could not be opened."))?;
    let no_decoder = (ERR_DECODER_NOT_FOUND, "There is no decoder for this track.");
    let decode = if settings == 0 {
        Decode::Passthrough
    } else if track.stream.kind == MediaKind::Video {
        // CVPixelBuffer attributes: the pixel format, or BGRA when it is left open.
        let format = setting_i64(settings, &["PixelFormatType", "kCVPixelBufferPixelFormatTypeKey"]).map_or(cv::PF_BGRA, |f| f as u32);
        if ff_for_cv(format).is_none() {
            return Err((ERR_UNKNOWN, "The requested pixel format is not supported."));
        }
        let ready: Arc<Mutex<Reorder>> = Arc::default();
        let attrs = cf::dict_owned(vec![("PixelFormatType", cf::num_i64(format as i64))]);
        let record = vt::CallbackRecord { func: decoded as *const () as u64, refcon: Arc::into_raw(ready.clone()) as u64 };
        let mut session: CFTypeRef = std::ptr::null();
        let r = unsafe { vt::VTDecompressionSessionCreate(std::ptr::null(), track.desc(), std::ptr::null(), attrs, &record, &mut session) };
        cf::release(attrs);
        if r != 0 {
            drop(unsafe { Arc::from_raw(record.refcon as *const Mutex<Reorder>) });
            return Err(no_decoder);
        }
        Decode::Video { session: session as usize, ready }
    } else {
        let desc = format::fmt(track.desc()).ok_or(no_decoder)?;
        let native = desc.asbd.ok_or(no_decoder)?;
        let dst = pcm_from_settings(settings, native).ok_or((ERR_UNKNOWN, "Only linear PCM can be read from an audio track."))?;
        let mut conv = Conv::new(native, dst).map_err(|_| no_decoder)?;
        conv.cookie = desc.cookie.clone();
        Decode::Audio { conv, desc: format::new_audio(dst, &[], &[], std::ptr::null()) as usize, first: None, frames: 0 }
    };
    Ok(Source { demux, decode, ended: false })
}

impl Source {
    /// Moves a newly opened source to the last key frame at or before `t`.
    pub fn seek(&mut self, track: &Track, t: CMTime) -> bool {
        let base = track.stream.time_base;
        let ticks = t.seconds() * base.den as f64 / base.num.max(1) as f64;
        ticks.is_finite() && self.demux.seek(track.stream.index, ticks as i64)
    }

    /// The next sample buffer (a new reference), or null at the end.
    pub fn next(&mut self, track: &Track) -> CFTypeRef {
        loop {
            if let Decode::Video { ready, .. } = &self.decode {
                if let Some(s) = lock(ready).next() {
                    return s;
                }
            }
            if self.ended {
                return std::ptr::null();
            }
            let packet = loop {
                match self.demux.read() {
                    Some(p) if p.stream != track.stream.index => continue,
                    p => break p,
                }
            };
            let Some(p) = packet else {
                self.ended = true;
                match &mut self.decode {
                    Decode::Passthrough => {}
                    Decode::Video { session, ready } => {
                        unsafe { vt::VTDecompressionSessionFinishDelayedFrames(*session as CFTypeRef) };
                        let mut r = lock(ready);
                        r.pending.clear();
                        r.reached = f64::INFINITY;
                    }
                    Decode::Audio { conv, .. } => conv.flush_decoder(),
                }
                if let Some(s) = self.take_audio() {
                    return s;
                }
                continue;
            };
            let duration = if p.duration > 0 { track.time(p.duration) } else { time::INVALID };
            let pts = track.time(p.pts);
            if let Decode::Audio { conv, first, .. } = &mut self.decode {
                first.get_or_insert(if pts.is_valid() { pts } else { time::ZERO });
                let buf = AudioBuffer { channels: track.stream.channels, size: p.data.len() as u32, data: p.data.as_ptr() as *mut u8 };
                let frames = if conv.src.is_pcm() { p.data.len() / conv.src.bytes_per_frame.max(1) as usize } else { 0 };
                conv.feed(&[buf], frames, &[(0, p.data.len())]);
                match self.take_audio() {
                    Some(s) => return s,
                    None => continue,
                }
            }
            let blk = block::from_bytes(&p.data);
            // PCM packets hold many one-frame samples.
            let pcm = format::fmt(track.desc()).and_then(|f| f.asbd).filter(|a| a.is_pcm());
            let (n, duration, size) = match pcm {
                Some(a) => (p.data.len() / a.bytes_per_frame.max(1) as usize, CMTime::new(1, a.rate as i32), a.bytes_per_frame as usize),
                None => (1, duration, p.data.len()),
            };
            let s = sample::create(blk, std::ptr::null(), track.desc(), n, vec![Timing { duration, pts, dts: track.time(p.dts) }], vec![size], true, (0, 0));
            cf::release(blk);
            if !p.key && track.stream.kind == MediaKind::Video {
                let list = unsafe { sample::CMSampleBufferGetSampleAttachmentsArray(s, 1) };
                cf::dict_set_text(cf::arr_get(list, 0), "NotSync", cf::num_bool(true));
            }
            match &self.decode {
                Decode::Video { session, ready } => {
                    {
                        let mut r = lock(ready);
                        r.pending.push(pts.seconds());
                        let dts = track.time(p.dts).seconds();
                        r.reached = if dts.is_nan() { f64::INFINITY } else { dts };
                    }
                    unsafe { vt::VTDecompressionSessionDecodeFrame(*session as CFTypeRef, s, 0, 0, std::ptr::null_mut()) };
                    cf::release(s);
                }
                _ => return s,
            }
        }
    }

    fn take_audio(&mut self) -> Option<CFTypeRef> {
        let Decode::Audio { conv, desc, first, frames } = &mut self.decode else { return None };
        let rate = conv.dst.rate as i32;
        let pts = time::CMTimeAdd(first.unwrap_or(time::ZERO), CMTime::new(*frames, rate));
        let (s, n) = pcm_sample(conv, *desc as CFTypeRef, pts)?;
        *frames += n as i64;
        Some(s)
    }
}

// --- AVAssetReader ---

extern "C" fn init(this: u64, _s: u64, asset: u64, err: u64) -> u64 {
    if asset::media(asset).is_none() {
        set_error(err, ERR_FILE_FORMAT, "This media could not be opened.");
        release_self(this);
        return 0;
    }
    *lock(&READERS.of(this).asset) = Strong::retain(asset);
    this
}
extern "C" fn with_asset(cls: u64, s: u64, asset: u64, err: u64) -> u64 {
    autorelease(init(alloc(cls), s, asset, err))
}
extern "C" fn reader_asset(this: u64, _s: u64) -> u64 {
    lock(&READERS.of(this).asset).id()
}
extern "C" fn status(this: u64, _s: u64) -> i64 {
    lock(&READERS.of(this).status).0
}
extern "C" fn last_error(this: u64, _s: u64) -> u64 {
    lock(&READERS.of(this).status).1.id()
}
extern "C" fn outputs(this: u64, _s: u64) -> u64 {
    array_of(&lock(&READERS.of(this).outputs))
}
extern "C" fn can_add(this: u64, _s: u64, output: u64) -> u64 {
    let r = READERS.of(this);
    let track = OUTPUTS.get(output).and_then(|o| asset::track(lock(&o.track).id()));
    let ours = track.is_some() && asset::asset_tracks(lock(&r.asset).id()).iter().any(|t| OUTPUTS.get(output).is_some_and(|o| lock(&o.track).id() == t.id()));
    let result = ours && lock(&r.status).0 == 0;
    result as u64
}
extern "C" fn add(this: u64, _s: u64, output: u64) {
    if can_add(this, 0, output) != 0 {
        *lock(&OUTPUTS.of(output).reader) = Weak::new(this);
        lock(&READERS.of(this).outputs).push(Strong::retain(output));
    }
}
extern "C" fn start(this: u64, _s: u64) -> u64 {
    let r = READERS.of(this);
    let Some(media) = asset::media(lock(&r.asset).id()) else { return 0 };
    let mut st = lock(&r.status);
    if st.0 != 0 {
        return 0;
    }
    for o in lock(&r.outputs).iter() {
        let o = OUTPUTS.of(o.id());
        let Some(track) = asset::track(lock(&o.track).id()) else { continue };
        let settings = lock(&o.settings).clone();
        match open(&track, settings.id(), &media.path) {
            Ok(s) => *lock(&o.source) = Some(s),
            Err((code, why)) => {
                *st = (FAILED, Strong::retain(error(code, why)));
                return 0;
            }
        }
    }
    st.0 = READING;
    1
}
extern "C" fn cancel(this: u64, _s: u64) {
    let r = READERS.of(this);
    let mut st = lock(&r.status);
    if st.0 == READING {
        st.0 = CANCELLED;
    }
    drop(st);
    for o in lock(&r.outputs).iter() {
        let old = lock(&OUTPUTS.of(o.id()).source).take();
        drop(old);
    }
}

// --- AVAssetReaderTrackOutput ---

extern "C" fn output_init(this: u64, _s: u64, track: u64, settings: u64) -> u64 {
    let o = OUTPUTS.of(this);
    *lock(&o.track) = Strong::retain(track);
    *lock(&o.settings) = Strong::retain(settings);
    this
}
extern "C" fn output_make(cls: u64, s: u64, track: u64, settings: u64) -> u64 {
    autorelease(output_init(alloc(cls), s, track, settings))
}
extern "C" fn output_track(this: u64, _s: u64) -> u64 {
    lock(&OUTPUTS.of(this).track).id()
}
extern "C" fn output_settings(this: u64, _s: u64) -> u64 {
    lock(&OUTPUTS.of(this).settings).id()
}
extern "C" fn output_media_type(this: u64, _s: u64) -> u64 {
    send(output_track(this, 0), "mediaType", &[])
}
/// Whether the app needs samples of its own. They always are: nothing here keeps or reuses
/// a sample's memory, so allowing sharing saves nothing.
extern "C" fn copies_data(this: u64, _s: u64) -> u64 {
    !OUTPUTS.of(this).may_share.load(Ordering::Relaxed) as u64
}
extern "C" fn set_copies_data(this: u64, _s: u64, v: u64) {
    OUTPUTS.of(this).may_share.store(v & 0xff == 0, Ordering::Relaxed);
}
extern "C" fn copy_next(this: u64, _s: u64) -> u64 {
    let o = OUTPUTS.of(this);
    let Some(track) = asset::track(lock(&o.track).id()) else { return 0 };
    let mut source = lock(&o.source);
    let next = source.as_mut().map_or(std::ptr::null(), |s| s.next(&track));
    if !next.is_null() {
        return next as u64;
    }
    drop(source);
    // The reader is done when every output has reached its end.
    let reader = lock(&o.reader).load();
    if let Some(r) = READERS.get(reader.id()) {
        let all_ended = lock(&r.outputs).iter().all(|o| lock(&OUTPUTS.of(o.id()).source).as_ref().is_none_or(|s| s.ended));
        let mut st = lock(&r.status);
        if all_ended && st.0 == READING {
            st.0 = COMPLETED;
        }
    }
    0
}

pub fn register() {
    crate::forget_on_dealloc!(READERS, OUTPUTS);
    define(
        "AVAssetReader",
        "NSObject",
        &[("assetReaderWithAsset:error:", with_asset as Imp)],
        &[
            ("initWithAsset:error:", init as Imp),
            ("asset", reader_asset as Imp),
            ("status", status as Imp),
            ("error", last_error as Imp),
            ("outputs", outputs as Imp),
            ("canAddOutput:", can_add as Imp),
            ("addOutput:", add as Imp),
            ("startReading", start as Imp),
            ("cancelReading", cancel as Imp),
        ],
    );
    define(
        "AVAssetReaderOutput",
        "NSObject",
        &[],
        &[
            ("mediaType", output_media_type as Imp),
            ("copyNextSampleBuffer", copy_next as Imp),
            ("alwaysCopiesSampleData", copies_data as Imp),
            ("setAlwaysCopiesSampleData:", set_copies_data as Imp),
        ],
    );
    define(
        "AVAssetReaderTrackOutput",
        "AVAssetReaderOutput",
        &[("assetReaderTrackOutputWithTrack:outputSettings:", output_make as Imp)],
        &[("initWithTrack:outputSettings:", output_init as Imp), ("track", output_track as Imp), ("outputSettings", output_settings as Imp)],
    );
}
