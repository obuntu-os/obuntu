//! libavcodec / libavutil / libswscale through dlopen, for what Apple's media frameworks need
//! software or hardware (NVDEC, NVENC, VA-API) codecs for.  No headers are used: struct fields are
//! reached by offset, and the offsets are only trusted for the libavcodec major version they were
//! taken from (62); any other major version leaves the codec layer "unavailable".

use super::dl::Lib;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::OnceLock;

crate::dl_api! {
    pub struct Avc {
        fn avcodec_version() -> u32;
        fn avcodec_find_decoder(id: c_int) -> *const c_void;
        fn avcodec_find_decoder_by_name(name: *const c_char) -> *const c_void;
        fn avcodec_find_encoder_by_name(name: *const c_char) -> *const c_void;
        fn avcodec_find_encoder(id: c_int) -> *const c_void;
        fn avcodec_alloc_context3(codec: *const c_void) -> *mut c_void;
        fn avcodec_free_context(ctx: *mut *mut c_void);
        fn avcodec_open2(ctx: *mut c_void, codec: *const c_void, opts: *mut *mut c_void) -> c_int;
        fn avcodec_send_packet(ctx: *mut c_void, pkt: *const c_void) -> c_int;
        fn avcodec_receive_frame(ctx: *mut c_void, frame: *mut c_void) -> c_int;
        fn avcodec_send_frame(ctx: *mut c_void, frame: *const c_void) -> c_int;
        fn avcodec_receive_packet(ctx: *mut c_void, pkt: *mut c_void) -> c_int;
        fn avcodec_flush_buffers(ctx: *mut c_void);
        fn av_packet_alloc() -> *mut c_void;
        fn av_packet_free(pkt: *mut *mut c_void);
        fn av_packet_unref(pkt: *mut c_void);
        fn av_new_packet(pkt: *mut c_void, size: c_int) -> c_int;
    }
}

crate::dl_api! {
    pub struct Avu {
        fn av_frame_alloc() -> *mut c_void;
        fn av_frame_free(f: *mut *mut c_void);
        fn av_frame_unref(f: *mut c_void);
        fn av_frame_get_buffer(f: *mut c_void, align: c_int) -> c_int;
        fn av_frame_make_writable(f: *mut c_void) -> c_int;
        fn av_opt_set(obj: *mut c_void, name: *const c_char, val: *const c_char, flags: c_int) -> c_int;
        fn av_opt_set_int(obj: *mut c_void, name: *const c_char, val: i64, flags: c_int) -> c_int;
        fn av_mallocz(size: usize) -> *mut c_void;
        fn av_free(p: *mut c_void);
        fn av_channel_layout_default(l: *mut c_void, n: c_int);
        fn av_hwdevice_ctx_create(out: *mut *mut c_void, ty: c_int, dev: *const c_char, opts: *mut c_void, flags: c_int) -> c_int;
        fn av_hwframe_transfer_data(dst: *mut c_void, src: *const c_void, flags: c_int) -> c_int;
        fn av_hwframe_ctx_alloc(dev: *mut c_void) -> *mut c_void;
        fn av_hwframe_ctx_init(frames: *mut c_void) -> c_int;
        fn av_hwframe_get_buffer(frames: *mut c_void, frame: *mut c_void, flags: c_int) -> c_int;
        fn av_buffer_ref(b: *mut c_void) -> *mut c_void;
        fn av_buffer_unref(b: *mut *mut c_void);
        fn av_log_set_level(level: c_int);
        fn av_dict_get(m: *const c_void, key: *const c_char, prev: *const c_void, flags: c_int) -> *const c_void;
    }
}

crate::dl_api! {
    pub struct Sws {
        fn sws_getContext(sw: c_int, sh: c_int, sf: c_int, dw: c_int, dh: c_int, df: c_int, flags: c_int, sfilt: *mut c_void, dfilt: *mut c_void, param: *const f64) -> *mut c_void;
        fn sws_scale(ctx: *mut c_void, src: *const *const u8, sstride: *const c_int, y: c_int, h: c_int, dst: *const *mut u8, dstride: *const c_int) -> c_int;
        fn sws_freeContext(ctx: *mut c_void);
        fn sws_getCoefficients(cs: c_int) -> *const c_int;
        fn sws_setColorspaceDetails(ctx: *mut c_void, inv: *const c_int, src_range: c_int, table: *const c_int, dst_range: c_int, b: c_int, c: c_int, s: c_int) -> c_int;
    }
}

pub struct Ff {
    pub avc: Avc,
    pub avu: Avu,
    pub sws: Option<Sws>,
}

pub const EAGAIN: i32 = -11;
pub const AVERROR_EOF: i32 = -541478725;

// AVCodecContext offsets (libavcodec 62)
pub mod cc {
    pub const BIT_RATE: usize = 56;
    pub const FLAGS: usize = 64;
    pub const EXTRADATA: usize = 72;
    pub const EXTRADATA_SIZE: usize = 80;
    pub const TIME_BASE: usize = 84;
    pub const PKT_TIMEBASE: usize = 92;
    pub const FRAMERATE: usize = 100;
    pub const WIDTH: usize = 112;
    pub const HEIGHT: usize = 116;
    pub const PIX_FMT: usize = 136;
    pub const COLOR_RANGE: usize = 156;
    pub const GET_FORMAT: usize = 192;
    pub const MAX_B_FRAMES: usize = 200;
    pub const GOP_SIZE: usize = 332;
    pub const SAMPLE_RATE: usize = 344;
    pub const SAMPLE_FMT: usize = 348;
    pub const CH_LAYOUT: usize = 352;
    pub const FRAME_SIZE: usize = 376;
    pub const QMIN: usize = 436;
    pub const QMAX: usize = 440;
    pub const RC_MAX_RATE: usize = 464;
    pub const HW_FRAMES_CTX: usize = 552;
    pub const HW_DEVICE_CTX: usize = 560;
    pub const THREAD_COUNT: usize = 656;
    pub const PRIV_DATA: usize = 32;
    pub const PROFILE: usize = 688;
    pub const LEVEL: usize = 692;
}
// AVFrame offsets
pub mod fr {
    pub const DATA: usize = 0;
    pub const LINESIZE: usize = 64;
    pub const WIDTH: usize = 104;
    pub const HEIGHT: usize = 108;
    pub const NB_SAMPLES: usize = 112;
    pub const FORMAT: usize = 116;
    pub const PICT_TYPE: usize = 120;
    pub const PTS: usize = 136;
    pub const SAMPLE_RATE: usize = 180;
    pub const FLAGS: usize = 276;
    pub const CH_LAYOUT: usize = 384;
    pub const HW_FRAMES_CTX: usize = 328;
}
// AVPacket offsets
pub mod pk {
    pub const PTS: usize = 8;
    pub const DTS: usize = 16;
    pub const DATA: usize = 24;
    pub const SIZE: usize = 32;
    pub const FLAGS: usize = 40;
    pub const DURATION: usize = 64;
}

pub mod pix {
    pub const YUV420P: i32 = 0;
    pub const YUYV422: i32 = 1;
    pub const RGB24: i32 = 2;
    pub const BGR24: i32 = 3;
    pub const YUV422P: i32 = 4;
    pub const YUV444P: i32 = 5;
    pub const GRAY8: i32 = 8;
    pub const YUVJ420P: i32 = 12;
    pub const YUVJ422P: i32 = 13;
    pub const YUVJ444P: i32 = 14;
    pub const UYVY422: i32 = 15;
    pub const NV12: i32 = 23;
    pub const NV21: i32 = 24;
    pub const ARGB: i32 = 25;
    pub const RGBA: i32 = 26;
    pub const ABGR: i32 = 27;
    pub const BGRA: i32 = 28;
    pub const VAAPI: i32 = 44;
    pub const YUV420P10LE: i32 = 62;
    pub const CUDA: i32 = 117;
    pub const ZRGB: i32 = 118; // 0RGB
    pub const RGB0: i32 = 119;
    pub const BGR0: i32 = 121;
    pub const P010LE: i32 = 158;
    pub const NONE: i32 = -1;
}

pub mod codec {
    pub const MPEG2: i32 = 2;
    pub const MJPEG: i32 = 7;
    pub const MPEG4: i32 = 12;
    pub const H264: i32 = 27;
    pub const VP8: i32 = 139;
    pub const VP9: i32 = 167;
    pub const HEVC: i32 = 173;
    pub const AV1: i32 = 225;
    pub const MP2: i32 = 86016;
    pub const MP3: i32 = 86017;
    pub const AAC: i32 = 86018;
    pub const AC3: i32 = 86019;
    pub const VORBIS: i32 = 86021;
    pub const FLAC: i32 = 86028;
    pub const ALAC: i32 = 86032;
    pub const EAC3: i32 = 86056;
    pub const OPUS: i32 = 86076;
    pub const PCM_MULAW: i32 = 65542;
    pub const PCM_ALAW: i32 = 65543;
}

pub mod sf {
    pub const U8: i32 = 0;
    pub const S16: i32 = 1;
    pub const S32: i32 = 2;
    pub const FLT: i32 = 3;
    pub const DBL: i32 = 4;
    pub const S16P: i32 = 6;
    pub const S32P: i32 = 7;
    pub const FLTP: i32 = 8;
    pub const DBLP: i32 = 9;
}

pub const HWDEVICE_CUDA: i32 = 2;
pub const HWDEVICE_VAAPI: i32 = 3;
pub const PKT_FLAG_KEY: i32 = 1;

fn libs() -> &'static Option<Ff> {
    static F: OnceLock<Option<Ff>> = OnceLock::new();
    F.get_or_init(|| {
        let ac = Lib::open(&["libavcodec.so.62"])?;
        let au = Lib::open(&["libavutil.so.60"])?;
        let avc = Avc::load(&ac)?;
        let avu = Avu::load(&au)?;
        if unsafe { (avc.avcodec_version)() } >> 16 != 62 {
            return None;
        }
        // Codecs report through return values; keep their statistics out of the app's log.
        const AV_LOG_ERROR: c_int = 16;
        unsafe { (avu.av_log_set_level)(AV_LOG_ERROR) };
        let sws = Lib::open(&["libswscale.so.9"]).and_then(|l| Sws::load(&l));
        Some(Ff { avc, avu, sws })
    })
}

/// The FFmpeg libraries when this machine has the version the offsets were taken from.
pub fn get() -> Option<&'static Ff> {
    libs().as_ref()
}

pub unsafe fn set_i32(p: *mut c_void, off: usize, v: i32) {
    (p as *mut u8).add(off).cast::<i32>().write_unaligned(v)
}
pub unsafe fn get_i32(p: *const c_void, off: usize) -> i32 {
    (p as *const u8).add(off).cast::<i32>().read_unaligned()
}
pub unsafe fn set_i64(p: *mut c_void, off: usize, v: i64) {
    (p as *mut u8).add(off).cast::<i64>().write_unaligned(v)
}
pub unsafe fn get_i64(p: *const c_void, off: usize) -> i64 {
    (p as *const u8).add(off).cast::<i64>().read_unaligned()
}
pub unsafe fn set_ptr(p: *mut c_void, off: usize, v: *const c_void) {
    (p as *mut u8).add(off).cast::<*const c_void>().write_unaligned(v)
}
pub unsafe fn get_ptr(p: *const c_void, off: usize) -> *mut c_void {
    (p as *const u8).add(off).cast::<*mut c_void>().read_unaligned()
}

impl Ff {
    /// Give a context extra data (SPS/PPS, AudioSpecificConfig, OpusHead...).
    pub unsafe fn set_extradata(&self, ctx: *mut c_void, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let p = (self.avu.av_mallocz)(data.len() + 64) as *mut u8;
        if p.is_null() {
            return;
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
        set_ptr(ctx, cc::EXTRADATA, p as *const c_void);
        set_i32(ctx, cc::EXTRADATA_SIZE, data.len() as i32);
    }
    pub unsafe fn opt(&self, obj: *mut c_void, name: &str, val: &str) -> i32 {
        let (n, v) = (CString::new(name).unwrap_or_default(), CString::new(val).unwrap_or_default());
        (self.avu.av_opt_set)(obj, n.as_ptr(), v.as_ptr(), 0)
    }
    pub unsafe fn opt_int(&self, obj: *mut c_void, name: &str, val: i64) -> i32 {
        let n = CString::new(name).unwrap_or_default();
        (self.avu.av_opt_set_int)(obj, n.as_ptr(), val, 0)
    }
    pub fn find_decoder_by_name(&self, n: &str) -> *const c_void {
        let c = CString::new(n).unwrap_or_default();
        unsafe { (self.avc.avcodec_find_decoder_by_name)(c.as_ptr()) }
    }
    pub fn find_encoder_by_name(&self, n: &str) -> *const c_void {
        let c = CString::new(n).unwrap_or_default();
        unsafe { (self.avc.avcodec_find_encoder_by_name)(c.as_ptr()) }
    }
}

// ------------------------------------------------------------------- audio decode

/// Decode compressed audio (AAC raw or ADTS, MP3, Opus, FLAC, ALAC, AC-3, Vorbis...) to f32.
pub struct AudioDecoder {
    ctx: *mut c_void,
    frame: *mut c_void,
    pkt: *mut c_void,
    pub rate: u32,
    pub channels: u32,
}
unsafe impl Send for AudioDecoder {}

impl AudioDecoder {
    pub fn open(codec_id: i32, rate: u32, channels: u32, extradata: &[u8]) -> Option<AudioDecoder> {
        let ff = get()?;
        unsafe {
            let codec = (ff.avc.avcodec_find_decoder)(codec_id);
            if codec.is_null() {
                return None;
            }
            let ctx = (ff.avc.avcodec_alloc_context3)(codec);
            if ctx.is_null() {
                return None;
            }
            set_i32(ctx, cc::SAMPLE_RATE, rate as i32);
            if channels > 0 {
                (ff.avu.av_channel_layout_default)((ctx as *mut u8).add(cc::CH_LAYOUT) as *mut c_void, channels as i32);
            }
            ff.set_extradata(ctx, extradata);
            if (ff.avc.avcodec_open2)(ctx, codec, std::ptr::null_mut()) < 0 {
                let mut c = ctx;
                (ff.avc.avcodec_free_context)(&mut c);
                return None;
            }
            let frame = (ff.avu.av_frame_alloc)();
            let pkt = (ff.avc.av_packet_alloc)();
            Some(AudioDecoder { ctx, frame, pkt, rate, channels })
        }
    }

    /// Feed one packet (an empty slice flushes) and append every decoded frame to `out`
    /// (interleaved f32). Returns the number of frames produced.
    pub fn decode(&mut self, data: &[u8], out: &mut Vec<f32>) -> usize {
        let Some(ff) = get() else { return 0 };
        let mut produced = 0;
        unsafe {
            if data.is_empty() {
                (ff.avc.avcodec_send_packet)(self.ctx, std::ptr::null());
            } else {
                if (ff.avc.av_new_packet)(self.pkt, data.len() as i32) < 0 {
                    return 0;
                }
                let dp = get_ptr(self.pkt, pk::DATA) as *mut u8;
                std::ptr::copy_nonoverlapping(data.as_ptr(), dp, data.len());
                let r = (ff.avc.avcodec_send_packet)(self.ctx, self.pkt);
                (ff.avc.av_packet_unref)(self.pkt);
                if r < 0 && r != EAGAIN {
                    return 0;
                }
            }
            loop {
                let r = (ff.avc.avcodec_receive_frame)(self.ctx, self.frame);
                if r < 0 {
                    break;
                }
                let n = get_i32(self.frame, fr::NB_SAMPLES) as usize;
                let fmt = get_i32(self.frame, fr::FORMAT);
                let ch = get_i32((self.frame as *const u8).add(fr::CH_LAYOUT + 4) as *const c_void, 0).max(1) as usize;
                let rate = get_i32(self.frame, fr::SAMPLE_RATE);
                if rate > 0 {
                    self.rate = rate as u32;
                }
                self.channels = ch as u32;
                let planes = self.frame as *const *const u8;
                let base = out.len();
                out.resize(base + n * ch, 0.0);
                let dst = &mut out[base..];
                let planar = matches!(fmt, sf::S16P | sf::S32P | sf::FLTP | sf::DBLP);
                for i in 0..n {
                    for c in 0..ch {
                        let p = if planar { *planes.add(c.min(7)) } else { *planes };
                        let idx = if planar { i } else { i * ch + c };
                        dst[i * ch + c] = match fmt {
                            sf::S16 | sf::S16P => (p as *const i16).add(idx).read_unaligned() as f32 / 32768.0,
                            sf::S32 | sf::S32P => (p as *const i32).add(idx).read_unaligned() as f32 / 2147483648.0,
                            sf::FLT | sf::FLTP => (p as *const f32).add(idx).read_unaligned(),
                            sf::DBL | sf::DBLP => (p as *const f64).add(idx).read_unaligned() as f32,
                            sf::U8 => ((p.add(idx).read()) as f32 - 128.0) / 128.0,
                            _ => 0.0,
                        };
                    }
                }
                produced += n;
                (ff.avu.av_frame_unref)(self.frame);
            }
        }
        produced
    }

    pub fn flush(&mut self) {
        if let Some(ff) = get() {
            unsafe { (ff.avc.avcodec_flush_buffers)(self.ctx) };
        }
    }
}

impl Drop for AudioDecoder {
    fn drop(&mut self) {
        if let Some(ff) = get() {
            unsafe {
                (ff.avu.av_frame_free)(&mut self.frame);
                (ff.avc.av_packet_free)(&mut self.pkt);
                (ff.avc.avcodec_free_context)(&mut self.ctx);
            }
        }
    }
}

/// Wrap a raw AAC frame in an ADTS header (decoders then need no extradata).
pub fn adts_wrap(profile_aot: u8, rate: u32, channels: u32, frame: &[u8]) -> Vec<u8> {
    const RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];
    let sfi = RATES.iter().position(|&r| r == rate).unwrap_or(4) as u8;
    let len = frame.len() + 7;
    let ch = channels.min(7) as u8;
    let mut h = [0u8; 7];
    h[0] = 0xFF;
    h[1] = 0xF1;
    h[2] = (((profile_aot.max(1) - 1) & 3) << 6) | (sfi << 2) | ((ch >> 2) & 1);
    h[3] = ((ch & 3) << 6) | ((len >> 11) & 3) as u8;
    h[4] = ((len >> 3) & 0xFF) as u8;
    h[5] = (((len & 7) << 5) as u8) | 0x1F;
    h[6] = 0xFC;
    let mut v = h.to_vec();
    v.extend_from_slice(frame);
    v
}

/// Build a 2-byte AAC AudioSpecificConfig.
pub fn aac_asc(aot: u8, rate: u32, channels: u32) -> Vec<u8> {
    const RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];
    let sfi = RATES.iter().position(|&r| r == rate).unwrap_or(4) as u16;
    let v: u16 = ((aot as u16) << 11) | (sfi << 7) | ((channels as u16 & 0xF) << 3);
    vec![(v >> 8) as u8, (v & 0xFF) as u8]
}

/// Pull the AudioSpecificConfig out of an MP4 `esds` payload (tag 0x05 DecoderSpecificInfo).
pub fn asc_from_esds(esds: &[u8]) -> Option<Vec<u8>> {
    let mut i = 0;
    while i + 2 <= esds.len() {
        if esds[i] == 0x05 {
            let mut j = i + 1;
            let mut len = 0usize;
            for _ in 0..4 {
                let b = *esds.get(j)?;
                j += 1;
                len = (len << 7) | (b & 0x7F) as usize;
                if b & 0x80 == 0 {
                    break;
                }
            }
            return esds.get(j..j + len).map(|s| s.to_vec());
        }
        i += 1;
    }
    None
}

pub fn opus_head(channels: u32, rate: u32) -> Vec<u8> {
    let mut h = b"OpusHead".to_vec();
    h.push(1);
    h.push(channels as u8);
    h.extend_from_slice(&312u16.to_le_bytes());
    h.extend_from_slice(&rate.to_le_bytes());
    h.extend_from_slice(&0u16.to_le_bytes());
    h.push(0);
    h
}

// ------------------------------------------------------------------- demuxing (libavformat)

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rational {
    pub num: i32,
    pub den: i32,
}

crate::dl_api! {
    pub struct Avf {
        fn avformat_open_input(ctx: *mut *mut c_void, url: *const c_char, fmt: *const c_void, opts: *mut *mut c_void) -> c_int;
        fn avformat_find_stream_info(ctx: *mut c_void, opts: *mut *mut c_void) -> c_int;
        fn av_read_frame(ctx: *mut c_void, pkt: *mut c_void) -> c_int;
        fn av_seek_frame(ctx: *mut c_void, stream: c_int, ts: i64, flags: c_int) -> c_int;
        fn avformat_close_input(ctx: *mut *mut c_void);
        fn avformat_alloc_output_context2(ctx: *mut *mut c_void, fmt: *const c_void, name: *const c_char, file: *const c_char) -> c_int;
        fn avformat_new_stream(ctx: *mut c_void, codec: *const c_void) -> *mut c_void;
        fn avformat_write_header(ctx: *mut c_void, opts: *mut *mut c_void) -> c_int;
        fn av_interleaved_write_frame(ctx: *mut c_void, pkt: *mut c_void) -> c_int;
        fn av_write_trailer(ctx: *mut c_void) -> c_int;
        fn avio_open(pb: *mut *mut c_void, url: *const c_char, flags: c_int) -> c_int;
        fn avio_closep(pb: *mut *mut c_void) -> c_int;
        fn avformat_free_context(ctx: *mut c_void);
    }
}

crate::dl_api! {
    pub struct AvcPar {
        fn avcodec_parameters_from_context(par: *mut c_void, ctx: *const c_void) -> c_int;
        fn avcodec_parameters_to_context(ctx: *mut c_void, par: *const c_void) -> c_int;
        fn avcodec_parameters_alloc() -> *mut c_void;
        fn avcodec_parameters_free(p: *mut *mut c_void);
    }
}

pub struct Fmt {
    pub avf: Avf,
    pub par: AvcPar,
}

pub fn fmt() -> Option<&'static Fmt> {
    static F: OnceLock<Option<Fmt>> = OnceLock::new();
    F.get_or_init(|| {
        get()?;
        let l = Lib::open(&["libavformat.so.62"])?;
        let avf = Avf::load(&l)?;
        let ac = Lib::open(&["libavcodec.so.62"])?;
        let par = AvcPar::load(&ac)?;
        Some(Fmt { avf, par })
    })
    .as_ref()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Video,
    Audio,
    Other,
}

#[derive(Clone, Debug)]
pub struct StreamInfo {
    pub index: usize,
    pub kind: MediaKind,
    pub codec_id: i32,
    pub codec_tag: u32,
    pub extradata: Vec<u8>,
    pub sample_rate: u32,
    pub channels: u32,
    pub width: u32,
    pub height: u32,
    pub time_base: Rational,
    /// Duration in time_base ticks (0 when unknown).
    pub duration: i64,
    pub start: i64,
    pub bit_rate: i64,
    pub frame_rate: Rational,
    pub bits_per_sample: u32,
    /// Whether the file says that the track is to be used.
    pub enabled: bool,
}

#[derive(Clone, Debug)]
pub struct Packet {
    pub stream: usize,
    pub data: Vec<u8>,
    pub pts: i64,
    pub dts: i64,
    pub duration: i64,
    pub key: bool,
}

pub struct Demux {
    ctx: *mut c_void,
    pkt: *mut c_void,
    pub streams: Vec<StreamInfo>,
    /// Container duration in microseconds (0 when unknown).
    pub duration_us: i64,
    /// Container tags (title, artist, album, ...).
    pub metadata: Vec<(String, String)>,
}
unsafe impl Send for Demux {}

const NOPTS: i64 = i64::MIN;

impl Demux {
    pub fn open(path: &str) -> Option<Demux> {
        let f = fmt()?;
        let ff = get()?;
        let cpath = CString::new(path).ok()?;
        unsafe {
            let mut ctx: *mut c_void = std::ptr::null_mut();
            if (f.avf.avformat_open_input)(&mut ctx, cpath.as_ptr(), std::ptr::null(), std::ptr::null_mut()) < 0 {
                return None;
            }
            if (f.avf.avformat_find_stream_info)(ctx, std::ptr::null_mut()) < 0 {
                (f.avf.avformat_close_input)(&mut ctx);
                return None;
            }
            let n = get_i32(ctx, 44) as usize;
            let arr = get_ptr(ctx, 48) as *const *mut c_void;
            // Only this family of files can have tracks that are switched off; it marks the others.
            let format = get_ptr(get_ptr(ctx, 8), 0) as *const c_char;
            let marks = !format.is_null() && CStr::from_ptr(format).to_bytes().starts_with(b"mov");
            let mut streams = Vec::new();
            for i in 0..n {
                let st = *arr.add(i);
                let par = get_ptr(st, 16);
                let ty = get_i32(par, 0);
                let ed_n = get_i32(par, 24).max(0) as usize;
                let ed_p = get_ptr(par, 16) as *const u8;
                let extradata = if ed_p.is_null() || ed_n == 0 { Vec::new() } else { std::slice::from_raw_parts(ed_p, ed_n).to_vec() };
                streams.push(StreamInfo {
                    index: i,
                    kind: match ty { 0 => MediaKind::Video, 1 => MediaKind::Audio, _ => MediaKind::Other },
                    codec_id: get_i32(par, 4),
                    codec_tag: get_i32(par, 8) as u32,
                    extradata,
                    sample_rate: get_i32(par, 152).max(0) as u32,
                    channels: get_i32((par as *const u8).add(128 + 4) as *const c_void, 0).max(0) as u32,
                    width: get_i32(par, 72).max(0) as u32,
                    height: get_i32(par, 76).max(0) as u32,
                    time_base: Rational { num: get_i32(st, 32), den: get_i32(st, 36) },
                    duration: { let d = get_i64(st, 48); if d == NOPTS { 0 } else { d } },
                    start: { let d = get_i64(st, 40); if d == NOPTS { 0 } else { d } },
                    bit_rate: get_i64(par, 48),
                    frame_rate: Rational { num: get_i32(st, 88), den: get_i32(st, 92) },
                    bits_per_sample: get_i32(par, 60).max(get_i32(par, 56)).max(0) as u32,
                    enabled: !marks || get_i32(st, 64) & 1 != 0,
                });
            }
            let dur = get_i64(ctx, 104);
            let pkt = (ff.avc.av_packet_alloc)();
            let mut metadata = Vec::new();
            let md = get_ptr(ctx, 192) as *const c_void;
            if !md.is_null() {
                let mut prev: *const c_void = std::ptr::null();
                loop {
                    let e = (ff.avu.av_dict_get)(md, c"".as_ptr(), prev, 2); // AV_DICT_IGNORE_SUFFIX
                    if e.is_null() {
                        break;
                    }
                    let (k, v) = (*(e as *const *const c_char), *(e as *const *const c_char).add(1));
                    if !k.is_null() && !v.is_null() {
                        metadata.push((std::ffi::CStr::from_ptr(k).to_string_lossy().to_lowercase(), std::ffi::CStr::from_ptr(v).to_string_lossy().into_owned()));
                    }
                    prev = e;
                }
            }
            Some(Demux { ctx, pkt, streams, duration_us: if dur == NOPTS { 0 } else { dur }, metadata })
        }
    }

    pub fn read(&mut self) -> Option<Packet> {
        let f = fmt()?;
        let ff = get()?;
        unsafe {
            if (f.avf.av_read_frame)(self.ctx, self.pkt) < 0 {
                return None;
            }
            let size = get_i32(self.pkt, pk::SIZE).max(0) as usize;
            let dp = get_ptr(self.pkt, pk::DATA) as *const u8;
            let p = Packet {
                stream: get_i32(self.pkt, 36).max(0) as usize,
                data: if dp.is_null() { Vec::new() } else { std::slice::from_raw_parts(dp, size).to_vec() },
                pts: get_i64(self.pkt, pk::PTS),
                dts: get_i64(self.pkt, pk::DTS),
                duration: get_i64(self.pkt, pk::DURATION),
                key: get_i32(self.pkt, pk::FLAGS) & PKT_FLAG_KEY != 0,
            };
            (ff.avc.av_packet_unref)(self.pkt);
            Some(p)
        }
    }

    /// Seek so the next packets are at or before `ts` (in the stream's time base).
    pub fn seek(&mut self, stream: usize, ts: i64) -> bool {
        let Some(f) = fmt() else { return false };
        unsafe { (f.avf.av_seek_frame)(self.ctx, stream as c_int, ts, 1) >= 0 }
    }
}

impl Drop for Demux {
    fn drop(&mut self) {
        if let (Some(f), Some(ff)) = (fmt(), get()) {
            unsafe {
                (ff.avc.av_packet_free)(&mut self.pkt);
                (f.avf.avformat_close_input)(&mut self.ctx);
            }
        }
    }
}
