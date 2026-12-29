//! `VTCompressionSession`: H.264 and HEVC encoding.

use super::codec::{self, EncPacket, EncodeParams, Encoder, HwMode, Scaler};
use super::props::{Props, Spec};
use super::*;
use crate::obj::{self, lock, Kind};
use crate::sample::{self, Timing};
use crate::time::{self, CMTime};
use crate::{block, format};
use obuntu_bridge_audio::args::swift_entry_addr;
use obuntu_bridge_audio::{ff, guest};
use std::collections::VecDeque;
use std::sync::Mutex;

pub const PROPERTIES: &[Spec] = &[
    ("RealTime", "CFBoolean", true),
    ("AverageBitRate", "CFNumber", true),
    ("DataRateLimits", "CFArray", true),
    ("ExpectedFrameRate", "CFNumber", true),
    ("MaxKeyFrameInterval", "CFNumber", true),
    ("MaxKeyFrameIntervalDuration", "CFNumber", true),
    ("AllowFrameReordering", "CFBoolean", true),
    ("MaxFrameDelayCount", "CFNumber", true),
    ("ProfileLevel", "CFString", true),
    ("MinAllowedFrameQP", "CFNumber", true),
    ("MaxAllowedFrameQP", "CFNumber", true),
    ("PrioritizeEncodingSpeedOverQuality", "CFBoolean", true),
    ("ColorPrimaries", "CFString", true),
    ("TransferFunction", "CFString", true),
    ("YCbCrMatrix", "CFString", true),
    ("UsingHardwareAcceleratedVideoEncoder", "CFBoolean", false),
    ("EncoderID", "CFString", false),
    ("SupportsBaseFrameQP", "CFBoolean", false),
];

/// Encoder settings that are fixed once the encoder has started.
const FIXED_AT_START: &[&str] = &["ProfileLevel", "ColorPrimaries", "TransferFunction", "YCbCrMatrix"];

struct Pending {
    refcon: u64,
    pts: CMTime,
    dur: CMTime,
    handler: u64,
}
impl Drop for Pending {
    fn drop(&mut self) {
        guest::release_block(self.handler);
    }
}

struct State {
    /// Numbers and presentation times of the newest pictures.
    times: VecDeque<(i64, CMTime)>,
    enc: Option<Encoder>,
    scaler: Scaler,
    seq: i64,
    pending: HashMap<i64, Pending>,
    desc: usize,
    /// Parameter sets `desc` was made from.
    sets: Vec<Vec<u8>>,
    frame_dur: CMTime,
    pool: usize,
    invalid: bool,
}

pub struct Session {
    pub props: Props,
    codec: usize,
    w: usize,
    h: usize,
    callback: (u64, u64),
    mode: HwMode,
    low_latency: bool,
    st: Mutex<State>,
}
impl Drop for Session {
    fn drop(&mut self) {
        let st = self.st.get_mut().unwrap_or_else(|e| e.into_inner());
        cf::release(st.desc as CFTypeRef);
        cf::release(st.pool as CFTypeRef);
    }
}

/// `kVTProfileLevel_*` as the encoder's profile and level names.
fn profile_level(codec: usize, text: &str) -> Option<(&'static str, Option<String>)> {
    let (family, rest) = text.split_once('_')?;
    let (profile, level) = rest.split_once('_')?;
    let profile = match (codec, family, profile) {
        (hw::H264, "H264", "Baseline" | "ConstrainedBaseline") => "baseline",
        (hw::H264, "H264", "Main") => "main",
        (hw::H264, "H264", "High" | "ConstrainedHigh") => "high",
        // libx265 chooses the level itself.
        (hw::HEVC, "HEVC", "Main") if level == "AutoLevel" => "main",
        _ => return None,
    };
    let level = (level != "AutoLevel").then(|| level.replace('_', "."));
    Some((profile, level))
}

/// libavutil's number for a colour property value.
fn color_code(key: &str, value: &str) -> Option<i64> {
    Some(match (key, value) {
        ("ColorPrimaries", "ITU_R_709_2") => 1,
        ("ColorPrimaries", "EBU_3213") => 5,
        ("ColorPrimaries", "SMPTE_C") => 6,
        ("ColorPrimaries", "ITU_R_2020") => 9,
        ("ColorPrimaries", "DCI_P3") => 11,
        ("ColorPrimaries", "P3_D65") => 12,
        ("TransferFunction", "ITU_R_709_2") => 1,
        ("TransferFunction", "SMPTE_240M_1995") => 7,
        ("TransferFunction", "Linear") => 8,
        ("TransferFunction", "IEC_sRGB") => 13,
        ("TransferFunction", "ITU_R_2020") => 14,
        ("TransferFunction", "SMPTE_ST_2084_PQ") => 16,
        ("TransferFunction", "SMPTE_ST_428_1") => 17,
        ("TransferFunction", "ITU_R_2100_HLG") => 18,
        ("YCbCrMatrix", "ITU_R_709_2") => 1,
        ("YCbCrMatrix", "ITU_R_601_4") => 6,
        ("YCbCrMatrix", "SMPTE_240M_1995") => 7,
        ("YCbCrMatrix", "ITU_R_2020") => 9,
        _ => return None,
    })
}
const COLOR_PROPS: [&str; 3] = ["ColorPrimaries", "TransferFunction", "YCbCrMatrix"];

/// Pictures an encoder may hold back.
const MAX_DELAY: usize = 64;

impl State {
    /// Encoder timestamps count pictures, so a decode time is when an earlier picture was
    /// presented, or that many pictures before the first one.
    fn decode_time(&self, tag: i64) -> CMTime {
        let Some((first, start)) = self.times.front().copied() else { return time::INVALID };
        if let Some((_, t)) = self.times.iter().find(|(n, _)| *n == tag) {
            return *t;
        }
        let step = match self.times.get(1) {
            Some((_, second)) => time::CMTimeSubtract(*second, start),
            None => self.frame_dur,
        };
        time::CMTimeAdd(start, time::CMTimeMultiply(step, (tag - first) as i32))
    }
}

impl Session {
    pub fn accepts(&self, key: &str, value: CFTypeRef) -> bool {
        if FIXED_AT_START.contains(&key) && lock(&self.st).enc.is_some() {
            return false;
        }
        let text = || cf::str_text(value).unwrap_or_default();
        match key {
            "ProfileLevel" => profile_level(self.codec, &text()).is_some(),
            k if COLOR_PROPS.contains(&k) => color_code(k, &text()).is_some(),
            "DataRateLimits" => cf::is_array(value) && cf::arr_count(value) >= 2,
            _ => cf::is_numberish(value),
        }
    }

    /// Applies what can change while encoding.
    pub fn property_changed(&self, key: &str) {
        if key == "AverageBitRate" {
            let rate = self.bitrate();
            if let Some(e) = lock(&self.st).enc.as_mut() {
                e.set_bitrate(rate);
            }
        }
    }

    pub fn live(&self, key: &str) -> Option<CFTypeRef> {
        match key {
            "UsingHardwareAcceleratedVideoEncoder" => {
                let running = lock(&self.st).enc.as_ref().map(|e| e.hardware);
                Some(cf::num_bool(running.unwrap_or_else(|| self.mode != HwMode::Never && hw::caps().nvenc[self.codec])))
            }
            "EncoderID" => Some(cf::str_new(&format!("org.obuntu.videoencoder.{}", hw::NAMES[self.codec]))),
            "SupportsBaseFrameQP" => Some(cf::num_bool(false)),
            _ => None,
        }
    }

    fn bitrate(&self) -> i64 {
        self.props.f64("AverageBitRate").filter(|b| *b > 0.0).unwrap_or((self.w * self.h) as f64 * 2.0) as i64
    }

    fn params(&self) -> EncodeParams {
        let p = &self.props;
        let fps = p.f64("ExpectedFrameRate").filter(|f| *f > 0.0).unwrap_or(30.0);
        // Both key frame limits apply; 0 means no limit.
        let by_count = p.f64("MaxKeyFrameInterval").filter(|v| *v > 0.0);
        let by_time = p.f64("MaxKeyFrameIntervalDuration").filter(|v| *v > 0.0).map(|secs| (secs * fps).max(1.0));
        let gop = match (by_count, by_time) {
            (Some(a), Some(b)) => a.min(b),
            (a, b) => a.or(b).unwrap_or(120.0),
        };
        let realtime = self.low_latency || p.bool("RealTime") == Some(true) || p.bool("PrioritizeEncodingSpeedOverQuality") == Some(true);
        let max_delay = p.f64("MaxFrameDelayCount").filter(|v| *v >= 0.0).unwrap_or(2.0) as i32;
        let reorder = p.bool("AllowFrameReordering") != Some(false) && !realtime;
        let (profile, level) = p.text("ProfileLevel").and_then(|t| profile_level(self.codec, &t)).map_or((None, None), |(p, l)| (Some(p), l));
        let baseline = profile == Some("baseline");
        EncodeParams {
            bitrate: self.bitrate(),
            fps,
            gop: gop as i32,
            b_frames: if reorder && !baseline { max_delay.min(2) } else { 0 },
            realtime,
            profile,
            level,
            // Pairs of a byte count and the seconds it may be spent over; the first is applied.
            peak: p.numbers("DataRateLimits").filter(|v| v.len() >= 2 && v[0] > 0.0 && v[1] > 0.0).map(|v| ((v[0] * 8.0 / v[1]) as i64, v[1])),
            qp: (p.f64("MinAllowedFrameQP").map(|v| v as i32), p.f64("MaxAllowedFrameQP").map(|v| v as i32)),
            color: COLOR_PROPS.map(|k| p.text(k).and_then(|v| color_code(k, &v))),
        }
    }

    fn open(&self, st: &mut State) -> Result<(), i32> {
        if st.invalid {
            return Err(ERR_INVALID_SESSION);
        }
        if st.enc.is_none() {
            let e = Encoder::open(self.codec, self.w, self.h, &self.params(), self.mode).map_err(|e| {
                if std::env::var_os("OBUNTU_MAC_TRACE_MEDIA").is_some() {
                    eprintln!("[media] VTCompressionSession: {e}");
                }
                ERR_NO_ENCODER
            })?;
            st.enc = Some(e);
        }
        Ok(())
    }

    /// Makes the format description when the encoder's parameter sets are first seen or change.
    fn describe(&self, st: &mut State, sets: Vec<Vec<u8>>) {
        if sets.is_empty() || (st.desc != 0 && sets == st.sets) {
            return;
        }
        let ptrs: Vec<*const u8> = sets.iter().map(|s| s.as_ptr()).collect();
        let sizes: Vec<usize> = sets.iter().map(|s| s.len()).collect();
        let mut plain: CFTypeRef = std::ptr::null();
        let r = unsafe {
            if self.codec == hw::HEVC {
                format::CMVideoFormatDescriptionCreateFromHEVCParameterSets(std::ptr::null(), ptrs.len(), ptrs.as_ptr(), sizes.as_ptr(), 4, std::ptr::null(), &mut plain)
            } else {
                format::CMVideoFormatDescriptionCreateFromH264ParameterSets(std::ptr::null(), ptrs.len(), ptrs.as_ptr(), sizes.as_ptr(), 4, &mut plain)
            }
        };
        let Some(f) = format::fmt(plain).filter(|_| r == 0) else { return };
        // Add the colour the app asked for to the description.
        let ext = cf::dict_new();
        for (k, v) in cf::dict_pairs(f.ext) {
            cf::dict_set(ext, k, v);
        }
        for (key, name) in COLOR_PROPS.iter().zip(["CVImageBufferColorPrimaries", "CVImageBufferTransferFunction", "CVImageBufferYCbCrMatrix"]) {
            if let Some(v) = self.props.text(key) {
                let v = cf::str_new(&v);
                cf::dict_set_text(ext, name, v);
                cf::release(v);
            }
        }
        let desc = format::new_video(f.subtype, f.dims.0, f.dims.1, ext);
        cf::release(ext);
        cf::release(plain);
        cf::release(std::mem::replace(&mut st.desc, desc as usize) as CFTypeRef);
        st.sets = sets;
    }

    /// Turns encoder packets into sample buffers for the frames they belong to.
    fn collect(&self, st: &mut State, packets: Vec<EncPacket>) -> Vec<(Pending, CFTypeRef)> {
        let hevc = self.codec == hw::HEVC;
        let mut done = Vec::new();
        for p in packets {
            let (data, mut sets) = annexb_to_avcc(&p.data, hevc);
            if sets.is_empty() && st.desc == 0 {
                let extradata = st.enc.as_ref().map(|e| e.extradata.clone()).unwrap_or_default();
                sets = codec::split_annexb(&extradata).into_iter().filter(|n| is_parameter_set(n, hevc)).map(|n| n.to_vec()).collect();
            }
            self.describe(st, sets);
            let Some(pend) = st.pending.remove(&p.pts) else { continue };
            let dur = if pend.dur.is_valid() { pend.dur } else { st.frame_dur };
            let dts = if p.dts == p.pts { pend.pts } else { st.decode_time(p.dts) };
            let blk = block::from_bytes(&data);
            let timing = Timing { duration: dur, pts: pend.pts, dts };
            let sb = sample::create(blk, std::ptr::null(), st.desc as CFTypeRef, 1, vec![timing], vec![data.len()], true, (0, 0));
            cf::release(blk);
            if !p.key {
                let list = unsafe { sample::CMSampleBufferGetSampleAttachmentsArray(sb, 1) };
                cf::dict_set_text(cf::arr_get(list, 0), "NotSync", cf::num_bool(true));
            }
            done.push((pend, sb));
        }
        done
    }

    /// Hands samples to the app, without the session locked.
    fn deliver(&self, done: Vec<(Pending, CFTypeRef)>) {
        for (p, sb) in done {
            guest::attach_thread();
            if p.handler != 0 {
                guest::call_block(p.handler, &[0, 0, sb as u64]);
            } else {
                guest::call(self.callback.0, &[self.callback.1, p.refcon, 0, 0, sb as u64]);
            }
            cf::release(sb);
        }
    }

    fn encode(&self, image: CFTypeRef, pts: CMTime, dur: CMTime, options: CFTypeRef, refcon: u64, handler: u64) -> i32 {
        let mut st = lock(&self.st);
        if let Err(e) = self.open(&mut st) {
            return e;
        }
        if dur.is_numeric() {
            st.frame_dur = dur;
        }
        let Some((sff, src_full)) = ff_for_cv(cv::pixel_format(image)) else { return ERR_PIXEL_TRANSFER_NOT_SUPPORTED };
        if !cv::lock_base(image, false) {
            return ERR_PARAMETER;
        }
        let src: Vec<(*const u8, usize)> = (0..cv::plane_count(image).max(1)).map(|i| (cv::base(image, i) as *const u8, cv::bytes_per_row(image, i))).collect();
        st.seq += 1;
        let tag = st.seq;
        let State { enc, scaler, .. } = &mut *st;
        let Some(e) = enc.as_mut() else { return ERR_INVALID_SESSION };
        let (dst, dst_fmt) = (e.frame_planes(), e.pix_fmt);
        let ok = scaler.convert_ranges(&src, sff, src_full, cv::width(image), cv::height(image), &dst, dst_fmt, self.w, self.h, false);
        cv::unlock_base(image, false);
        if !ok {
            return ERR_PIXEL_TRANSFER_NOT_SUPPORTED;
        }
        let force = cf::bool_of(cf::dict_get_text(options, "ForceKeyFrame"));
        let mut packets = Vec::new();
        let sent = e.encode(tag, force, &mut packets);
        if let Err(e) = sent {
            if std::env::var_os("OBUNTU_MAC_TRACE_MEDIA").is_some() {
                eprintln!("[media] video encode: {e}");
            }
            return ERR_ENCODER_MALFUNCTION;
        }
        st.times.push_back((tag, pts));
        if st.times.len() > MAX_DELAY {
            st.times.pop_front();
        }
        st.pending.insert(tag, Pending { refcon, pts, dur, handler: guest::copy_block(handler) });
        let done = self.collect(&mut st, packets);
        drop(st);
        self.deliver(done);
        0
    }
}

fn is_parameter_set(nal: &[u8], hevc: bool) -> bool {
    if hevc { (32..=34).contains(&((nal[0] >> 1) & 0x3f)) } else { matches!(nal[0] & 0x1f, 7 | 8) }
}

/// An Annex B packet as a length-prefixed sample, and the parameter sets taken out of it.
fn annexb_to_avcc(data: &[u8], hevc: bool) -> (Vec<u8>, Vec<Vec<u8>>) {
    let mut out = Vec::with_capacity(data.len());
    let mut sets = Vec::new();
    for nal in codec::split_annexb(data) {
        let is_delimiter = if hevc { (nal[0] >> 1) & 0x3f == 35 } else { nal[0] & 0x1f == 9 };
        if is_parameter_set(nal, hevc) {
            sets.push(nal.to_vec());
        } else if !is_delimiter {
            out.extend_from_slice(&(nal.len() as u32).to_be_bytes());
            out.extend_from_slice(nal);
        }
    }
    (out, sets)
}

#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn VTCompressionSessionCreate(_a: CFTypeRef, w: i32, h: i32, codec: u32, spec: CFTypeRef, _src_attrs: CFTypeRef, _alloc: CFTypeRef, callback: u64, refcon: u64, out: *mut CFTypeRef) -> i32 {
    if out.is_null() || w <= 0 || h <= 0 {
        return ERR_PARAMETER;
    }
    *out = std::ptr::null();
    let Some(codec) = codec_index(codec).filter(|c| *c <= hw::HEVC) else { return ERR_NO_ENCODER };
    let mode = hw_mode(spec, "Encoder");
    if ff::get().is_none() || (mode == HwMode::Require && !hw::caps().nvenc[codec]) {
        return ERR_NO_ENCODER;
    }
    let session = Session {
        props: Props::default(),
        codec,
        w: w as usize,
        h: h as usize,
        callback: (callback, refcon),
        mode,
        low_latency: cf::bool_of(cf::dict_get_text(spec, "EnableLowLatencyRateControl")),
        st: Mutex::new(State { enc: None, scaler: Scaler::new(), seq: 0, pending: HashMap::new(), times: VecDeque::new(), desc: 0, sets: Vec::new(), frame_dur: time::INVALID, pool: 0, invalid: false }),
    };
    *out = obj::new(Kind::CompressionSession, session);
    0
}
pub unsafe extern "C" fn VTCompressionSessionPrepareToEncodeFrames(s: CFTypeRef) -> i32 {
    let Some(c) = obj::get::<Session>(s) else { return ERR_INVALID_SESSION };
    c.open(&mut lock(&c.st)).err().unwrap_or(0)
}
/// A pool of buffers the encoder reads directly, when CoreVideo has pools.
pub unsafe extern "C" fn VTCompressionSessionGetPixelBufferPool(s: CFTypeRef) -> CFTypeRef {
    let Some(c) = obj::get::<Session>(s) else { return std::ptr::null() };
    let mut st = lock(&c.st);
    if st.pool == 0 && !st.invalid {
        let format = if cv::supports(cv::PF_NV12_VIDEO) { cv::PF_NV12_VIDEO } else { cv::PF_BGRA };
        st.pool = cv::create_pool(c.w, c.h, format) as usize;
    }
    st.pool as CFTypeRef
}
pub unsafe fn VTCompressionSessionEncodeFrame(s: CFTypeRef, image: CFTypeRef, pts: CMTime, dur: CMTime, options: CFTypeRef, refcon: u64, handler: u64, info: *mut u32) -> i32 {
    let Some(c) = obj::get::<Session>(s) else { return ERR_INVALID_SESSION };
    if image.is_null() {
        return ERR_PARAMETER;
    }
    if !info.is_null() {
        *info = 0;
    }
    c.encode(image, pts, dur, options, refcon, handler)
}
/// Emits every frame handed in so far. (All of them, which includes those up to the time asked.)
pub unsafe extern "C" fn VTCompressionSessionCompleteFrames(s: CFTypeRef) -> i32 {
    let Some(c) = obj::get::<Session>(s) else { return ERR_INVALID_SESSION };
    let mut st = lock(&c.st);
    if st.invalid {
        return ERR_INVALID_SESSION;
    }
    if st.pending.is_empty() {
        return 0;
    }
    let mut packets = Vec::new();
    // A drained encoder takes no more input; the next frame opens a new one.
    let mut enc = st.enc.take();
    if let Some(e) = enc.as_mut() {
        e.flush(&mut packets);
    }
    st.enc = enc;
    let done = c.collect(&mut st, packets);
    st.enc = None;
    st.pending.clear();
    drop(st);
    c.deliver(done);
    0
}
pub unsafe extern "C" fn VTCompressionSessionInvalidate(s: CFTypeRef) {
    if let Some(c) = obj::get::<Session>(s) {
        let mut st = lock(&c.st);
        st.invalid = true;
        st.enc = None;
        st.pending.clear();
    }
}
pub unsafe extern "C" fn VTCompressionSessionGetTypeID() -> usize {
    Kind::CompressionSession.type_id()
}

obuntu_bridge_audio::by_value! {
    obuntu_vt_encode_frame: |a| {
        let (s, image) = (a.int() as CFTypeRef, a.int() as CFTypeRef);
        let (pts, dur) = (a.val::<CMTime>(), a.val::<CMTime>());
        let (options, refcon, info) = (a.int() as CFTypeRef, a.int(), a.ptr());
        a.ret_int(unsafe { VTCompressionSessionEncodeFrame(s, image, pts, dur, options, refcon, 0, info) } as u32 as u64);
    }
    obuntu_vt_encode_frame_with_handler: |a| {
        let (s, image) = (a.int() as CFTypeRef, a.int() as CFTypeRef);
        let (pts, dur) = (a.val::<CMTime>(), a.val::<CMTime>());
        let (options, info, handler) = (a.int() as CFTypeRef, a.ptr(), a.int());
        a.ret_int(unsafe { VTCompressionSessionEncodeFrame(s, image, pts, dur, options, 0, handler, info) } as u32 as u64);
    }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, *const ())] = &[
        ("_VTCompressionSessionCreate", VTCompressionSessionCreate as *const ()),
        ("_VTCompressionSessionPrepareToEncodeFrames", VTCompressionSessionPrepareToEncodeFrames as *const ()),
        ("_VTCompressionSessionGetPixelBufferPool", VTCompressionSessionGetPixelBufferPool as *const ()),
        ("_VTCompressionSessionCompleteFrames", VTCompressionSessionCompleteFrames as *const ()),
        ("_VTCompressionSessionInvalidate", VTCompressionSessionInvalidate as *const ()),
        ("_VTCompressionSessionGetTypeID", VTCompressionSessionGetTypeID as *const ()),
    ];
    syms.extend(entries.iter().map(|&(name, f)| (name, f as usize)));
    syms.insert("_VTCompressionSessionEncodeFrame", swift_entry_addr!(obuntu_vt_encode_frame));
    syms.insert("_VTCompressionSessionEncodeFrameWithOutputHandler", swift_entry_addr!(obuntu_vt_encode_frame_with_handler));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_times_follow_the_pictures_without_durations() {
        let mut st = State { enc: None, scaler: Scaler::new(), seq: 0, pending: HashMap::new(), times: VecDeque::new(), desc: 0, sets: Vec::new(), frame_dur: time::INVALID, pool: 0, invalid: false };
        st.times = [(1, 0), (2, 40), (3, 100)].map(|(n, ms)| (n, CMTime::new(ms, 1000))).into();
        // Two pictures of delay, at an uneven rate.
        let times: Vec<i64> = (-1..=3).map(|n| st.decode_time(n).value).collect();
        assert_eq!(times, [-80, -40, 0, 40, 100]);
    }
}
