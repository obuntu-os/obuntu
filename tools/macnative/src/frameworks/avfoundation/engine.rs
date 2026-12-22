//! AVAudioEngine, AVAudioNode, AVAudioPlayerNode, AVAudioMixerNode, AVAudioIONode,
//! AVAudioOutputNode, AVAudioInputNode, AVAudioFormat, AVAudioChannelLayout, AVAudioTime,
//! AVAudioBuffer, AVAudioPCMBuffer, and AVAudioFile.

#![allow(non_snake_case, dead_code, clippy::missing_safety_doc)]

use super::util::*;
use crate::frameworks::audio::backend::{self, OpenSpec, StreamIo};
use crate::frameworks::audio::converter::Conv;
use crate::frameworks::audio::file as afile;
use crate::frameworks::audio::types::*;
use crate::frameworks::corefoundation::cf::{bridge, CFTypeRef};
use std::collections::VecDeque;

pub const PCM_OTHER: u64 = 0;
pub const PCM_FLOAT32: u64 = 1;
pub const PCM_FLOAT64: u64 = 2;
pub const PCM_INT16: u64 = 3;
pub const PCM_INT32: u64 = 4;

// ------------------------------------------------------------------ AVAudioChannelLayout

#[derive(Default)]
struct LayoutState {
    tag: u32,
    channels: u32,
}
static LAYOUTS: States<LayoutState> = States::new();

fn channels_for_tag(tag: u32) -> u32 {
    let low = tag & 0xffff;
    if low > 0 && low <= 64 { low } else { 2 }
}

unsafe extern "C" fn cl_init_tag(this: u64, _s: u64, tag: u32) -> u64 {
    let st = LAYOUTS.of(this);
    let mut g = lock(&st);
    g.tag = tag;
    g.channels = channels_for_tag(tag);
    this
}
unsafe extern "C" fn cl_make_tag(c: u64, _s: u64, tag: u32) -> u64 {
    let o = send(c, "alloc", &[]);
    autorelease(cl_init_tag(o, 0, tag))
}
unsafe extern "C" fn cl_tag(this: u64, _s: u64) -> u32 {
    lock(&LAYOUTS.of(this)).tag
}
unsafe extern "C" fn cl_channels(this: u64, _s: u64) -> u32 {
    lock(&LAYOUTS.of(this)).channels.max(1)
}

// ------------------------------------------------------------------ AVAudioFormat

struct FmtState {
    asbd: Box<Asbd>,
    common: u64,
    layout: u64,
}
impl Default for FmtState {
    fn default() -> Self {
        FmtState { asbd: Box::new(Asbd::pcm_f32(48000.0, 2, false)), common: PCM_FLOAT32, layout: 0 }
    }
}
static FORMATS: States<FmtState> = States::new();

pub fn asbd_of_format(fmt: u64) -> Option<Asbd> {
    FORMATS.peek(fmt).map(|s| *lock(&s).asbd)
}

pub fn make_audio_format(asbd: Asbd) -> u64 {
    let o = send(cls("AVAudioFormat"), "alloc", &[]);
    unsafe { af_init_asbd(o, 0, &asbd as *const Asbd) }
}

fn common_from_asbd(a: &Asbd) -> u64 {
    if a.format_id != F_LPCM {
        return PCM_OTHER;
    }
    if a.flags & FF_FLOAT != 0 {
        match a.bits {
            32 => PCM_FLOAT32,
            64 => PCM_FLOAT64,
            _ => PCM_OTHER,
        }
    } else {
        match a.bits {
            16 => PCM_INT16,
            32 => PCM_INT32,
            _ => PCM_OTHER,
        }
    }
}

fn asbd_from_common(common: u64, rate: f64, channels: u32, interleaved: bool) -> Asbd {
    let ch = channels.max(1);
    let non_int = if interleaved { 0 } else { FF_NON_INTERLEAVED };
    let (bits, fl) = match common {
        PCM_FLOAT64 => (64u32, FF_FLOAT_PACKED | non_int),
        PCM_INT16 => (16u32, FF_SIGNED_INT | FF_PACKED | non_int),
        PCM_INT32 => (32u32, FF_SIGNED_INT | FF_PACKED | non_int),
        _ => (32u32, FF_FLOAT_PACKED | non_int),
    };
    let bps = bits / 8;
    let bpf = if interleaved { bps * ch } else { bps };
    Asbd {
        rate: rate.max(1000.0),
        format_id: F_LPCM,
        flags: fl,
        bytes_per_packet: bpf,
        frames_per_packet: 1,
        bytes_per_frame: bpf,
        channels: ch,
        bits,
        reserved: 0,
    }
}

pub fn asbd_from_settings(d: u64) -> Asbd {
    let get_i = |k: &str| {
        let v = dict_get(d, k);
        if v == 0 { None } else { bridge::num_as_i64(v as CFTypeRef) }
    };
    let get_f = |k: &str| {
        let v = dict_get(d, k);
        if v == 0 { None } else { bridge::num_as_f64(v as CFTypeRef) }
    };
    let fmt_id = get_i("AVFormatIDKey").map(|v| v as u32).unwrap_or(F_LPCM);
    let rate = get_f("AVSampleRateKey").unwrap_or(48000.0).max(1000.0);
    let ch = get_i("AVNumberOfChannelsKey").unwrap_or(2).max(1) as u32;
    if fmt_id != F_LPCM {
        return Asbd { rate, format_id: fmt_id, flags: 0, bytes_per_packet: 0, frames_per_packet: 1024, bytes_per_frame: 0, channels: ch, bits: 0, reserved: 0 };
    }
    let bits = get_i("AVLinearPCMBitDepthKey").unwrap_or(32) as u32;
    let is_float = get_i("AVLinearPCMIsFloatKey").map(|v| v != 0).unwrap_or(bits == 32 || bits == 64);
    let non_inter = get_i("AVLinearPCMIsNonInterleaved").map(|v| v != 0).unwrap_or(false);
    let big = get_i("AVLinearPCMIsBigEndianKey").map(|v| v != 0).unwrap_or(false);
    let common = if is_float {
        if bits == 64 { PCM_FLOAT64 } else { PCM_FLOAT32 }
    } else if bits == 16 {
        PCM_INT16
    } else {
        PCM_INT32
    };
    let mut a = asbd_from_common(common, rate, ch, !non_inter);
    if big {
        a.flags |= FF_BIG_ENDIAN;
    }
    a
}

unsafe extern "C" fn af_init_std(this: u64, _s: u64, rate: f64, channels: u32) -> u64 {
    let a = Asbd::pcm_f32(rate.max(1000.0), channels.max(1), false);
    let st = FORMATS.of(this);
    let mut g = lock(&st);
    *g.asbd = a;
    g.common = PCM_FLOAT32;
    this
}
unsafe extern "C" fn af_init_std_layout(this: u64, _s: u64, rate: f64, layout: u64) -> u64 {
    let ch = if layout != 0 { cl_channels(layout, 0) } else { 2 };
    let me = af_init_std(this, 0, rate, ch);
    retain(layout);
    lock(&FORMATS.of(me)).layout = layout;
    me
}
unsafe extern "C" fn af_init_common(this: u64, _s: u64, common: u64, rate: f64, channels: u32, interleaved: u64) -> u64 {
    let a = asbd_from_common(common, rate, channels, interleaved & 0xff != 0);
    let st = FORMATS.of(this);
    let mut g = lock(&st);
    *g.asbd = a;
    g.common = common;
    this
}
unsafe extern "C" fn af_init_common_layout(this: u64, _s: u64, common: u64, rate: f64, interleaved: u64, layout: u64) -> u64 {
    let ch = if layout != 0 { cl_channels(layout, 0) } else { 2 };
    let me = af_init_common(this, 0, common, rate, ch, interleaved);
    retain(layout);
    lock(&FORMATS.of(me)).layout = layout;
    me
}
unsafe extern "C" fn af_init_asbd(this: u64, _s: u64, p: *const Asbd) -> u64 {
    if p.is_null() {
        return 0;
    }
    let a = p.read_unaligned();
    let st = FORMATS.of(this);
    let mut g = lock(&st);
    g.common = common_from_asbd(&a);
    *g.asbd = a;
    this
}
unsafe extern "C" fn af_init_asbd_layout(this: u64, _s: u64, p: *const Asbd, layout: u64) -> u64 {
    let me = af_init_asbd(this, 0, p);
    if me != 0 && layout != 0 {
        retain(layout);
        lock(&FORMATS.of(me)).layout = layout;
    }
    me
}
unsafe extern "C" fn af_init_settings(this: u64, _s: u64, settings: u64) -> u64 {
    let a = asbd_from_settings(settings);
    let st = FORMATS.of(this);
    let mut g = lock(&st);
    g.common = common_from_asbd(&a);
    *g.asbd = a;
    this
}
unsafe extern "C" fn af_rate(this: u64, _s: u64) -> f64 {
    lock(&FORMATS.of(this)).asbd.rate
}
unsafe extern "C" fn af_channels(this: u64, _s: u64) -> u32 {
    lock(&FORMATS.of(this)).asbd.channels
}
unsafe extern "C" fn af_common(this: u64, _s: u64) -> u64 {
    lock(&FORMATS.of(this)).common
}
unsafe extern "C" fn af_interleaved(this: u64, _s: u64) -> u64 {
    u64::from(!lock(&FORMATS.of(this)).asbd.non_interleaved())
}
unsafe extern "C" fn af_standard(this: u64, _s: u64) -> u64 {
    let st = FORMATS.of(this);
    let g = lock(&st);
    u64::from(g.common == PCM_FLOAT32 && g.asbd.non_interleaved())
}
unsafe extern "C" fn af_asbd(this: u64, _s: u64) -> *const Asbd {
    let st = FORMATS.of(this);
    let g = lock(&st);
    &*g.asbd as *const Asbd
}
unsafe extern "C" fn af_layout(this: u64, _s: u64) -> u64 {
    lock(&FORMATS.of(this)).layout
}
unsafe extern "C" fn af_settings(this: u64, _s: u64) -> u64 {
    let a = *lock(&FORMATS.of(this)).asbd;
    ns_dict(&[
        ("AVFormatIDKey", ns_number_i(a.format_id as i64)),
        ("AVSampleRateKey", ns_number_f(a.rate)),
        ("AVNumberOfChannelsKey", ns_number_i(a.channels as i64)),
        ("AVLinearPCMBitDepthKey", ns_number_i(a.bits as i64)),
        ("AVLinearPCMIsFloatKey", ns_bool(a.flags & FF_FLOAT != 0)),
        ("AVLinearPCMIsBigEndianKey", ns_bool(a.flags & FF_BIG_ENDIAN != 0)),
        ("AVLinearPCMIsNonInterleaved", ns_bool(a.non_interleaved())),
    ])
}
unsafe extern "C" fn af_equal(this: u64, _s: u64, other: u64) -> u64 {
    let Some(b) = asbd_of_format(other) else { return 0 };
    u64::from(*lock(&FORMATS.of(this)).asbd == b)
}

// ------------------------------------------------------------------ AVAudioTime

#[derive(Default)]
struct TimeState {
    host: u64,
    sample: i64,
    rate: f64,
    has_host: bool,
    has_sample: bool,
}
static TIMES: States<TimeState> = States::new();

unsafe extern "C" fn at_init_sample(this: u64, _s: u64, sample: i64, rate: f64) -> u64 {
    let st = TIMES.of(this);
    let mut g = lock(&st);
    g.sample = sample;
    g.rate = rate;
    g.has_sample = true;
    this
}
unsafe extern "C" fn at_make_sample(c: u64, _s: u64, sample: i64, rate: f64) -> u64 {
    autorelease(at_init_sample(send(c, "alloc", &[]), 0, sample, rate))
}
unsafe extern "C" fn at_init_host(this: u64, _s: u64, host: u64) -> u64 {
    let st = TIMES.of(this);
    let mut g = lock(&st);
    g.host = host;
    g.has_host = true;
    this
}
unsafe extern "C" fn at_make_host(c: u64, _s: u64, host: u64) -> u64 {
    autorelease(at_init_host(send(c, "alloc", &[]), 0, host))
}
unsafe extern "C" fn at_init_both(this: u64, _s: u64, host: u64, sample: i64, rate: f64) -> u64 {
    let st = TIMES.of(this);
    let mut g = lock(&st);
    g.host = host;
    g.sample = sample;
    g.rate = rate;
    g.has_host = true;
    g.has_sample = true;
    this
}
unsafe extern "C" fn at_make_both(c: u64, _s: u64, host: u64, sample: i64, rate: f64) -> u64 {
    autorelease(at_init_both(send(c, "alloc", &[]), 0, host, sample, rate))
}
unsafe extern "C" fn at_sample(this: u64, _s: u64) -> i64 {
    lock(&TIMES.of(this)).sample
}
unsafe extern "C" fn at_rate(this: u64, _s: u64) -> f64 {
    lock(&TIMES.of(this)).rate
}
unsafe extern "C" fn at_host(this: u64, _s: u64) -> u64 {
    lock(&TIMES.of(this)).host
}
unsafe extern "C" fn at_has_sample(this: u64, _s: u64) -> u64 {
    u64::from(lock(&TIMES.of(this)).has_sample)
}
unsafe extern "C" fn at_has_host(this: u64, _s: u64) -> u64 {
    u64::from(lock(&TIMES.of(this)).has_host)
}
unsafe extern "C" fn at_secs_for_host(_c: u64, _s: u64, host: u64) -> f64 {
    host as f64 / 1e9
}
unsafe extern "C" fn at_host_for_secs(_c: u64, _s: u64, secs: f64) -> u64 {
    (secs.max(0.0) * 1e9) as u64
}

// ------------------------------------------------------------------ AVAudioPCMBuffer

#[derive(Default)]
pub struct PcmBufState {
    pub format: u64,
    pub asbd: Asbd,
    pub common: u64,
    pub capacity: u32,
    pub length: u32,
    pub bufs: Vec<Box<[u8]>>,
    pub chan_ptrs: Box<[*mut u8]>,
    pub abl: Box<[u64]>,
}
unsafe impl Send for PcmBufState {}
pub static PCM_BUFS: States<PcmBufState> = States::new();

fn update_abl_sizes(g: &mut PcmBufState) {
    let bps = (g.asbd.bits.max(8) / 8) as usize;
    let n_bufs = g.bufs.len();
    let ch_per_buf = if g.asbd.non_interleaved() { 1 } else { g.asbd.channels.max(1) };
    let byte_len = g.length as usize * bps * ch_per_buf as usize;
    for i in 0..n_bufs {
        let base = 1 + 2 * i;
        if base + 1 < g.abl.len() {
            g.abl[base] = (ch_per_buf as u64) | ((byte_len as u64) << 32);
        }
    }
}

pub fn make_pcm_buffer(format: u64, cap: u32) -> u64 {
    let o = send(cls("AVAudioPCMBuffer"), "alloc", &[]);
    unsafe { pb_init(o, 0, format, cap) }
}

unsafe extern "C" fn pb_init(this: u64, _s: u64, format: u64, cap: u32) -> u64 {
    let Some(asbd) = asbd_of_format(format) else { return 0 };
    if !asbd.is_pcm() {
        return 0;
    }
    let common = common_from_asbd(&asbd);
    let bps = (asbd.bits.max(8) / 8) as usize;
    let ch = asbd.channels.max(1) as usize;
    let non_inter = asbd.non_interleaved();
    let n_bufs = if non_inter { ch } else { 1 };
    let ch_per_buf = if non_inter { 1 } else { ch };
    let bytes_each = (cap as usize * bps * ch_per_buf).max(16);
    let mut bufs: Vec<Box<[u8]>> = (0..n_bufs).map(|_| vec![0u8; bytes_each].into_boxed_slice()).collect();
    let chan_ptrs: Box<[*mut u8]> = if non_inter {
        bufs.iter_mut().map(|b| b.as_mut_ptr()).collect::<Vec<_>>().into_boxed_slice()
    } else {
        vec![bufs[0].as_mut_ptr()].into_boxed_slice()
    };
    let mut abl = vec![0u64; 1 + 2 * n_bufs].into_boxed_slice();
    abl[0] = n_bufs as u64;
    for (i, b) in bufs.iter_mut().enumerate() {
        abl[1 + 2 * i] = ch_per_buf as u64;
        abl[1 + 2 * i + 1] = b.as_mut_ptr() as u64;
    }
    retain(format);
    let st = PCM_BUFS.of(this);
    let mut g = lock(&st);
    g.format = format;
    g.asbd = asbd;
    g.common = common;
    g.capacity = cap;
    g.length = 0;
    g.bufs = bufs;
    g.chan_ptrs = chan_ptrs;
    g.abl = abl;
    this
}
unsafe extern "C" fn pb_format(this: u64, _s: u64) -> u64 {
    lock(&PCM_BUFS.of(this)).format
}
unsafe extern "C" fn pb_cap(this: u64, _s: u64) -> u32 {
    lock(&PCM_BUFS.of(this)).capacity
}
unsafe extern "C" fn pb_len(this: u64, _s: u64) -> u32 {
    lock(&PCM_BUFS.of(this)).length
}
unsafe extern "C" fn pb_set_len(this: u64, _s: u64, len: u32) {
    let st = PCM_BUFS.of(this);
    let mut g = lock(&st);
    g.length = len.min(g.capacity);
    update_abl_sizes(&mut g);
}
unsafe extern "C" fn pb_stride(this: u64, _s: u64) -> usize {
    let st = PCM_BUFS.of(this);
    let g = lock(&st);
    if g.asbd.non_interleaved() { 1 } else { g.asbd.channels.max(1) as usize }
}
unsafe extern "C" fn pb_float_data(this: u64, _s: u64) -> *const *mut u8 {
    let st = PCM_BUFS.of(this);
    let g = lock(&st);
    if g.common == PCM_FLOAT32 { g.chan_ptrs.as_ptr() } else { std::ptr::null() }
}
unsafe extern "C" fn pb_i16_data(this: u64, _s: u64) -> *const *mut u8 {
    let st = PCM_BUFS.of(this);
    let g = lock(&st);
    if g.common == PCM_INT16 { g.chan_ptrs.as_ptr() } else { std::ptr::null() }
}
unsafe extern "C" fn pb_i32_data(this: u64, _s: u64) -> *const *mut u8 {
    let st = PCM_BUFS.of(this);
    let g = lock(&st);
    if g.common == PCM_INT32 { g.chan_ptrs.as_ptr() } else { std::ptr::null() }
}
unsafe extern "C" fn pb_abl(this: u64, _s: u64) -> *mut AudioBufferList {
    let st = PCM_BUFS.of(this);
    let mut g = lock(&st);
    g.abl.as_mut_ptr() as *mut AudioBufferList
}

/// Read `max_frames` starting at `offset` from `buf` as interleaved f32 at `(dst_rate, dst_ch)`.
pub fn pcm_buf_read_interleaved_f32(buf: u64, offset: usize, max_frames: usize, dst_rate: u32, dst_ch: u32) -> (Vec<f32>, usize) {
    let Some(st) = PCM_BUFS.peek(buf) else { return (Vec::new(), 0) };
    let g = lock(&st);
    let avail = (g.length as usize).saturating_sub(offset);
    let take = avail.min(max_frames);
    if take == 0 {
        return (Vec::new(), 0);
    }
    let src_ch = g.asbd.channels.max(1) as usize;
    let mut src_f32 = vec![0f32; take * src_ch];
    let non_inter = g.asbd.non_interleaved();
    for f in 0..take {
        let fi = offset + f;
        for c in 0..src_ch {
            let v = match (g.common, non_inter) {
                (PCM_FLOAT32, true) => unsafe { *(g.bufs[c].as_ptr() as *const f32).add(fi) },
                (PCM_FLOAT32, false) => unsafe { *(g.bufs[0].as_ptr() as *const f32).add(fi * src_ch + c) },
                (PCM_INT16, true) => unsafe { *(g.bufs[c].as_ptr() as *const i16).add(fi) as f32 / 32768.0 },
                (PCM_INT16, false) => unsafe { *(g.bufs[0].as_ptr() as *const i16).add(fi * src_ch + c) as f32 / 32768.0 },
                (PCM_INT32, true) => unsafe { *(g.bufs[c].as_ptr() as *const i32).add(fi) as f32 / 2147483648.0 },
                (PCM_INT32, false) => unsafe { *(g.bufs[0].as_ptr() as *const i32).add(fi * src_ch + c) as f32 / 2147483648.0 },
                (PCM_FLOAT64, true) => unsafe { *(g.bufs[c].as_ptr() as *const f64).add(fi) as f32 },
                (PCM_FLOAT64, false) => unsafe { *(g.bufs[0].as_ptr() as *const f64).add(fi * src_ch + c) as f32 },
                _ => 0.0,
            };
            src_f32[f * src_ch + c] = v;
        }
    }
    let src_rate = g.asbd.rate.round() as u32;
    drop(g);
    if src_rate == dst_rate && src_ch == dst_ch as usize {
        return (src_f32, take);
    }
    if src_rate == dst_rate {
        let mut out = vec![0f32; take * dst_ch as usize];
        for f in 0..take {
            for c in 0..dst_ch as usize {
                out[f * dst_ch as usize + c] = src_f32[f * src_ch + c.min(src_ch - 1)];
            }
        }
        return (out, take);
    }
    let src_asbd = Asbd::pcm_f32(src_rate as f64, src_ch as u32, true);
    let dst_asbd = Asbd::pcm_f32(dst_rate as f64, dst_ch, true);
    let Ok(mut conv) = Conv::new(src_asbd, dst_asbd) else { return (Vec::new(), take) };
    let ab = AudioBuffer { channels: src_ch as u32, size: (src_f32.len() * 4) as u32, data: src_f32.as_mut_ptr() as *mut u8 };
    conv.feed(&[ab], take, &[]);
    let nout = conv.available_frames();
    let mut out = vec![0f32; nout * dst_ch as usize];
    let mut out_ab = [AudioBuffer { channels: dst_ch, size: (out.len() * 4) as u32, data: out.as_mut_ptr() as *mut u8 }];
    let got = conv.emit(nout, &mut out_ab);
    out.truncate(got * dst_ch as usize);
    (out, take)
}

/// Write `frames` of interleaved f32 into `buf` (converting to `buf`'s PCM format/interleaving).
pub fn pcm_buf_write_interleaved_f32(buf: u64, samples: &[f32], frames: usize) -> u32 {
    let Some(st) = PCM_BUFS.peek(buf) else { return 0 };
    let mut g = lock(&st);
    let ch = g.asbd.channels.max(1) as usize;
    let n = frames.min(g.capacity as usize).min(samples.len() / ch);
    let non_inter = g.asbd.non_interleaved();
    for f in 0..n {
        for c in 0..ch {
            let v = samples[f * ch + c];
            unsafe {
                match (g.common, non_inter) {
                    (PCM_FLOAT32, true) => *(g.bufs[c].as_mut_ptr() as *mut f32).add(f) = v,
                    (PCM_FLOAT32, false) => *(g.bufs[0].as_mut_ptr() as *mut f32).add(f * ch + c) = v,
                    (PCM_INT16, true) => *(g.bufs[c].as_mut_ptr() as *mut i16).add(f) = (v.clamp(-1.0, 1.0) * 32767.0) as i16,
                    (PCM_INT16, false) => *(g.bufs[0].as_mut_ptr() as *mut i16).add(f * ch + c) = (v.clamp(-1.0, 1.0) * 32767.0) as i16,
                    (PCM_INT32, true) => *(g.bufs[c].as_mut_ptr() as *mut i32).add(f) = (v.clamp(-1.0, 1.0) * 2147483647.0) as i32,
                    (PCM_INT32, false) => *(g.bufs[0].as_mut_ptr() as *mut i32).add(f * ch + c) = (v.clamp(-1.0, 1.0) * 2147483647.0) as i32,
                    (PCM_FLOAT64, true) => *(g.bufs[c].as_mut_ptr() as *mut f64).add(f) = v as f64,
                    (PCM_FLOAT64, false) => *(g.bufs[0].as_mut_ptr() as *mut f64).add(f * ch + c) = v as f64,
                    _ => {}
                }
            }
        }
    }
    g.length = n as u32;
    update_abl_sizes(&mut g);
    n as u32
}

// ------------------------------------------------------------------ AVAudioFile

#[derive(Default)]
struct FileState {
    ext: u64,
    url: u64,
    file_fmt: u64,
    proc_fmt: u64,
}
static FILES: States<FileState> = States::new();

fn file_type_for_url(url: u64) -> u32 {
    let p = text(send(url, "path", &[])).to_lowercase();
    if p.ends_with(".aif") || p.ends_with(".aiff") {
        fourcc(b"AIFF")
    } else if p.ends_with(".caf") {
        fourcc(b"caff")
    } else {
        fourcc(b"WAVE")
    }
}

unsafe extern "C" fn avf_init_read_fmt(this: u64, _s: u64, url: u64, common: u64, interleaved: u64, err: u64) -> u64 {
    if url == 0 {
        set_error(err, "com.apple.coreaudio.avfaudio", PARAM_ERR as i64, "Invalid URL.");
        return 0;
    }
    let mut ext = 0u64;
    let r = afile::ExtAudioFileOpenURL(url as CFTypeRef, &mut ext);
    if r != 0 {
        set_error(err, "com.apple.coreaudio.avfaudio", r as i64, "Could not open audio file.");
        return 0;
    }
    let mut ffmt = Asbd::default();
    let mut sz = std::mem::size_of::<Asbd>() as u32;
    afile::ExtAudioFileGetProperty(ext, fourcc(b"ffmt"), &mut sz, &mut ffmt as *mut Asbd as *mut u8);
    let client = asbd_from_common(common, ffmt.rate.max(8000.0), ffmt.channels.max(1), interleaved & 0xff != 0);
    afile::ExtAudioFileSetProperty(ext, fourcc(b"cfmt"), std::mem::size_of::<Asbd>() as u32, &client as *const Asbd as *const u8);
    let st = FILES.of(this);
    let mut g = lock(&st);
    retain(url);
    g.ext = ext;
    g.url = url;
    g.file_fmt = retain(make_audio_format(ffmt));
    g.proc_fmt = retain(make_audio_format(client));
    this
}
unsafe extern "C" fn avf_init_read(this: u64, s: u64, url: u64, err: u64) -> u64 {
    avf_init_read_fmt(this, s, url, PCM_FLOAT32, 0, err)
}
unsafe extern "C" fn avf_init_write_fmt(this: u64, _s: u64, url: u64, settings: u64, common: u64, interleaved: u64, err: u64) -> u64 {
    if url == 0 {
        set_error(err, "com.apple.coreaudio.avfaudio", PARAM_ERR as i64, "Invalid URL.");
        return 0;
    }
    let mut ffmt = asbd_from_settings(settings);
    if ffmt.is_pcm() && ffmt.non_interleaved() {
        ffmt.flags &= !FF_NON_INTERLEAVED;
        let bpf = (ffmt.bits.max(8) / 8) * ffmt.channels.max(1);
        ffmt.bytes_per_frame = bpf;
        ffmt.bytes_per_packet = bpf;
    }
    let ty = file_type_for_url(url);
    let mut ext = 0u64;
    let r = afile::ExtAudioFileCreateWithURL(url as CFTypeRef, ty, &ffmt, std::ptr::null(), 1, &mut ext);
    if r != 0 {
        set_error(err, "com.apple.coreaudio.avfaudio", r as i64, "Could not create audio file.");
        return 0;
    }
    let client = asbd_from_common(common, ffmt.rate.max(8000.0), ffmt.channels.max(1), interleaved & 0xff != 0);
    afile::ExtAudioFileSetProperty(ext, fourcc(b"cfmt"), std::mem::size_of::<Asbd>() as u32, &client as *const Asbd as *const u8);
    let st = FILES.of(this);
    let mut g = lock(&st);
    retain(url);
    g.ext = ext;
    g.url = url;
    g.file_fmt = retain(make_audio_format(ffmt));
    g.proc_fmt = retain(make_audio_format(client));
    this
}
unsafe extern "C" fn avf_init_write(this: u64, s: u64, url: u64, settings: u64, err: u64) -> u64 {
    avf_init_write_fmt(this, s, url, settings, PCM_FLOAT32, 0, err)
}
unsafe extern "C" fn avf_read_count(this: u64, _s: u64, buf: u64, frames: u32, err: u64) -> u64 {
    let ext = lock(&FILES.of(this)).ext;
    let Some(bs) = PCM_BUFS.peek(buf) else { return 0 };
    let cap = lock(&bs).capacity;
    let mut n = frames.min(cap);
    pb_set_len(buf, 0, n);
    let abl = pb_abl(buf, 0);
    let r = afile::ExtAudioFileRead(ext, &mut n, abl);
    if r != 0 {
        set_error(err, "com.apple.coreaudio.avfaudio", r as i64, "Read failed.");
        return 0;
    }
    pb_set_len(buf, 0, n);
    1
}
unsafe extern "C" fn avf_read(this: u64, s: u64, buf: u64, err: u64) -> u64 {
    let cap = pb_cap(buf, 0);
    avf_read_count(this, s, buf, cap, err)
}
unsafe extern "C" fn avf_write(this: u64, _s: u64, buf: u64, err: u64) -> u64 {
    let ext = lock(&FILES.of(this)).ext;
    let n = pb_len(buf, 0);
    let abl = pb_abl(buf, 0);
    let r = afile::ExtAudioFileWrite(ext, n, abl);
    if r != 0 {
        set_error(err, "com.apple.coreaudio.avfaudio", r as i64, "Write failed.");
        return 0;
    }
    1
}
unsafe extern "C" fn avf_close(this: u64, _s: u64) {
    let ext = std::mem::replace(&mut lock(&FILES.of(this)).ext, 0);
    if ext != 0 {
        afile::ExtAudioFileDispose(ext);
    }
}
unsafe extern "C" fn avf_url(this: u64, _s: u64) -> u64 {
    lock(&FILES.of(this)).url
}
unsafe extern "C" fn avf_file_fmt(this: u64, _s: u64) -> u64 {
    lock(&FILES.of(this)).file_fmt
}
unsafe extern "C" fn avf_proc_fmt(this: u64, _s: u64) -> u64 {
    lock(&FILES.of(this)).proc_fmt
}
unsafe extern "C" fn avf_length(this: u64, _s: u64) -> i64 {
    let ext = lock(&FILES.of(this)).ext;
    let mut n = 0i64;
    let mut sz = 8u32;
    afile::ExtAudioFileGetProperty(ext, fourcc(b"#frm"), &mut sz, &mut n as *mut i64 as *mut u8);
    n
}
unsafe extern "C" fn avf_pos(this: u64, _s: u64) -> i64 {
    let ext = lock(&FILES.of(this)).ext;
    let mut pos = 0i64;
    afile::ExtAudioFileTell(ext, &mut pos);
    pos
}
unsafe extern "C" fn avf_set_pos(this: u64, _s: u64, pos: i64) {
    let ext = lock(&FILES.of(this)).ext;
    afile::ExtAudioFileSeek(ext, pos);
}

// ------------------------------------------------------------------ AVAudioEngine & Nodes

struct Scheduled {
    buf: u64,
    pos: usize,
    loops: bool,
    completion: u64,
}

#[derive(Default)]
struct Tap {
    bus: u64,
    buf_size: u32,
    format: u64,
    block: u64,
    sample_pos: i64,
}

#[derive(Default)]
struct NodeState {
    engine: u64,
    kind: u8, // 1 player, 2 mixer, 3 output, 4 input
    volume: f32,
    pan: f32,
    playing: bool,
    queue: VecDeque<Scheduled>,
    tap: Option<Tap>,
    format: u64,
}
unsafe impl Send for NodeState {}
static NODES: States<NodeState> = States::new();

#[derive(Clone)]
struct Edge {
    src: u64,
    src_bus: u64,
    dst: u64,
    dst_bus: u64,
    format: u64,
}

#[derive(Default)]
struct EngineState {
    nodes: Vec<u64>,
    edges: Vec<Edge>,
    mixer: u64,
    output: u64,
    input: u64,
    running: bool,
    manual: bool,
    manual_fmt: u64,
    manual_max: u32,
    sample_time: i64,
    stream: Option<backend::Stream>,
}
unsafe impl Send for EngineState {}
static ENGINES: States<EngineState> = States::new();

fn init_node(this: u64, kind: u8) -> u64 {
    let st = NODES.of(this);
    let mut g = lock(&st);
    g.kind = kind;
    g.volume = 1.0;
    g.pan = 0.0;
    this
}

unsafe extern "C" fn pn_init(this: u64, _s: u64) -> u64 {
    init_node(this, 1)
}
unsafe extern "C" fn mn_init(this: u64, _s: u64) -> u64 {
    init_node(this, 2)
}
unsafe extern "C" fn on_init(this: u64, _s: u64) -> u64 {
    init_node(this, 3)
}
unsafe extern "C" fn in_init(this: u64, _s: u64) -> u64 {
    init_node(this, 4)
}

unsafe extern "C" fn n_engine(this: u64, _s: u64) -> u64 {
    lock(&NODES.of(this)).engine
}
unsafe extern "C" fn n_volume(this: u64, _s: u64) -> f32 {
    lock(&NODES.of(this)).volume
}
unsafe extern "C" fn n_set_volume(this: u64, _s: u64, v: f32) {
    lock(&NODES.of(this)).volume = v.max(0.0);
}
unsafe extern "C" fn n_pan(this: u64, _s: u64) -> f32 {
    lock(&NODES.of(this)).pan
}
unsafe extern "C" fn n_set_pan(this: u64, _s: u64, p: f32) {
    lock(&NODES.of(this)).pan = p.clamp(-1.0, 1.0);
}
unsafe extern "C" fn n_out_fmt(this: u64, _s: u64, _bus: u64) -> u64 {
    let st = NODES.of(this);
    let mut g = lock(&st);
    if g.format == 0 {
        let rate = backend::device(backend::default_output()).map(|d| d.rate).unwrap_or(48000.0);
        g.format = retain(make_audio_format(Asbd::pcm_f32(rate, 2, false)));
    }
    g.format
}
unsafe extern "C" fn n_reset(this: u64, _s: u64) {
    let st = NODES.of(this);
    let mut g = lock(&st);
    for s in g.queue.drain(..) {
        release(s.buf);
    }
}
unsafe extern "C" fn n_install_tap(this: u64, _s: u64, bus: u64, buf_size: u32, format: u64, block: u64) {
    if block == 0 {
        return;
    }
    let fmt = if format != 0 { retain(format) } else { retain(n_out_fmt(this, 0, bus)) };
    let b = copy_block(block);
    lock(&NODES.of(this)).tap = Some(Tap { bus, buf_size: buf_size.max(64), format: fmt, block: b, sample_pos: 0 });
}
unsafe extern "C" fn n_remove_tap(this: u64, _s: u64, _bus: u64) {
    if let Some(t) = lock(&NODES.of(this)).tap.take() {
        release(t.format);
    }
}

const OPT_LOOPS: u64 = 1 << 0;
const OPT_INTERRUPTS: u64 = 1 << 1;

unsafe extern "C" fn pn_schedule_opts(this: u64, _s: u64, buf: u64, _when: u64, opts: u64, handler: u64) {
    if buf == 0 {
        return;
    }
    retain(buf);
    let cb = if handler != 0 { copy_block(handler) } else { 0 };
    let st = NODES.of(this);
    let mut g = lock(&st);
    if opts & OPT_INTERRUPTS != 0 {
        for s in g.queue.drain(..) {
            release(s.buf);
        }
    }
    g.queue.push_back(Scheduled { buf, pos: 0, loops: opts & OPT_LOOPS != 0, completion: cb });
}
unsafe extern "C" fn pn_schedule(this: u64, s: u64, buf: u64, handler: u64) {
    pn_schedule_opts(this, s, buf, 0, 0, handler);
}
unsafe extern "C" fn pn_schedule_file(this: u64, s: u64, file: u64, when: u64, handler: u64) {
    if file == 0 {
        return;
    }
    let len = avf_length(file, 0).max(0) as u32;
    let fmt = avf_proc_fmt(file, 0);
    if len == 0 || fmt == 0 {
        return;
    }
    let buf = make_pcm_buffer(fmt, len);
    if buf != 0 {
        avf_set_pos(file, 0, 0);
        avf_read_count(file, 0, buf, len, 0);
        pn_schedule_opts(this, s, buf, when, 0, handler);
        release(buf);
    }
}
unsafe extern "C" fn pn_play(this: u64, _s: u64) {
    lock(&NODES.of(this)).playing = true;
}
unsafe extern "C" fn pn_pause(this: u64, _s: u64) {
    lock(&NODES.of(this)).playing = false;
}
unsafe extern "C" fn pn_stop(this: u64, s: u64) {
    lock(&NODES.of(this)).playing = false;
    n_reset(this, s);
}
unsafe extern "C" fn pn_is_playing(this: u64, _s: u64) -> u64 {
    u64::from(lock(&NODES.of(this)).playing)
}

fn fire_tap(node: u64, pcm: &[f32], frames: usize, rate: u32, ch: u32) {
    let tap_info = {
        let Some(st) = NODES.peek(node) else { return };
        let mut g = lock(&st);
        let Some(t) = g.tap.as_mut() else { return };
        let pos = t.sample_pos;
        t.sample_pos += frames as i64;
        (t.format, t.block, pos)
    };
    let (fmt, block, pos) = tap_info;
    let fmt_use = if fmt != 0 { fmt } else { make_audio_format(Asbd::pcm_f32(rate as f64, ch, false)) };
    let buf = make_pcm_buffer(fmt_use, frames as u32);
    if buf == 0 {
        return;
    }
    pcm_buf_write_interleaved_f32(buf, pcm, frames);
    let time = unsafe { at_make_sample(cls("AVAudioTime"), 0, pos, rate as f64) };
    retain(time);
    run_on(0, move || {
        call_block(block, &[buf, time]);
        release(buf);
        release(time);
    });
}

fn render_node(engine: u64, node: u64, out: &mut [f32], frames: usize, rate: u32, ch: u32) {
    out.fill(0.0);
    let Some(ns) = NODES.peek(node) else { return };
    let (kind, vol, pan, playing, has_tap) = {
        let g = lock(&ns);
        (g.kind, g.volume, g.pan, g.playing, g.tap.is_some())
    };
    let mut completions = Vec::new();
    if kind == 1 {
        if !playing {
            return;
        }
        let mut filled = 0usize;
        while filled < frames {
            let cur = {
                let g = lock(&ns);
                g.queue.front().map(|s| (s.buf, s.pos, s.loops, s.completion))
            };
            let Some((buf, pos, loops, cb)) = cur else { break };
            let want = frames - filled;
            let (chunk, consumed) = pcm_buf_read_interleaved_f32(buf, pos, want, rate, ch);
            let got_frames = chunk.len() / ch.max(1) as usize;
            let copy_f = got_frames.min(want);
            if copy_f > 0 {
                let dst = &mut out[filled * ch as usize..(filled + copy_f) * ch as usize];
                dst.copy_from_slice(&chunk[..copy_f * ch as usize]);
                filled += copy_f;
            }
            let buf_total = unsafe { pb_len(buf, 0) } as usize;
            let mut g = lock(&ns);
            if let Some(front) = g.queue.front_mut() {
                front.pos += consumed;
                if front.pos >= buf_total || consumed == 0 {
                    if loops && buf_total > 0 {
                        front.pos = 0;
                    } else {
                        let done = g.queue.pop_front().unwrap();
                        release(done.buf);
                        if cb != 0 {
                            completions.push(cb);
                        }
                    }
                }
            } else {
                break;
            }
        }
    } else {
        let sources: Vec<u64> = ENGINES
            .peek(engine)
            .map(|es| lock(&es).edges.iter().filter(|e| e.dst == node).map(|e| e.src).collect())
            .unwrap_or_default();
        let mut scratch = vec![0f32; frames * ch as usize];
        for src in sources {
            render_node(engine, src, &mut scratch, frames, rate, ch);
            for (d, s) in out.iter_mut().zip(scratch.iter()) {
                *d += *s;
            }
        }
    }
    let (lgain, rgain) = if ch >= 2 && pan != 0.0 {
        let angle = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
        (vol * angle.cos(), vol * angle.sin())
    } else {
        (vol, vol)
    };
    if ch >= 2 {
        for f in 0..frames {
            out[f * ch as usize] *= lgain;
            out[f * ch as usize + 1] *= rgain;
            for c in 2..ch as usize {
                out[f * ch as usize + c] *= vol;
            }
        }
    } else {
        for v in out.iter_mut() {
            *v *= vol;
        }
    }
    if has_tap {
        fire_tap(node, out, frames, rate, ch);
    }
    for cb in completions {
        run_on(0, move || call_block(cb, &[]));
    }
}

fn ensure_io_nodes(this: u64) -> (u64, u64, u64) {
    let st = ENGINES.of(this);
    let mut g = lock(&st);
    if g.output == 0 {
        let out = send(cls("AVAudioOutputNode"), "new", &[]);
        let mix = send(cls("AVAudioMixerNode"), "new", &[]);
        let inp = send(cls("AVAudioInputNode"), "new", &[]);
        lock(&NODES.of(out)).engine = this;
        lock(&NODES.of(mix)).engine = this;
        lock(&NODES.of(inp)).engine = this;
        g.output = out;
        g.mixer = mix;
        g.input = inp;
        g.nodes.extend([out, mix, inp]);
        g.edges.push(Edge { src: mix, src_bus: 0, dst: out, dst_bus: 0, format: 0 });
    }
    (g.mixer, g.output, g.input)
}

unsafe extern "C" fn eng_init(this: u64, _s: u64) -> u64 {
    ensure_io_nodes(this);
    this
}
unsafe extern "C" fn eng_mixer(this: u64, _s: u64) -> u64 {
    ensure_io_nodes(this).0
}
unsafe extern "C" fn eng_output(this: u64, _s: u64) -> u64 {
    ensure_io_nodes(this).1
}
unsafe extern "C" fn eng_input(this: u64, _s: u64) -> u64 {
    ensure_io_nodes(this).2
}
unsafe extern "C" fn eng_attached(this: u64, _s: u64) -> u64 {
    ensure_io_nodes(this);
    let nodes = lock(&ENGINES.of(this)).nodes.clone();
    send(cls("NSSet"), "setWithArray:", &[ns_array(&nodes)])
}
unsafe extern "C" fn eng_attach(this: u64, _s: u64, node: u64) {
    if node == 0 {
        return;
    }
    ensure_io_nodes(this);
    let st = ENGINES.of(this);
    let mut g = lock(&st);
    if !g.nodes.contains(&node) {
        retain(node);
        g.nodes.push(node);
    }
    drop(g);
    lock(&NODES.of(node)).engine = this;
}
unsafe extern "C" fn eng_detach(this: u64, _s: u64, node: u64) {
    let st = ENGINES.of(this);
    let mut g = lock(&st);
    g.edges.retain(|e| e.src != node && e.dst != node);
    if let Some(i) = g.nodes.iter().position(|n| *n == node) {
        g.nodes.remove(i);
        release(node);
    }
    drop(g);
    lock(&NODES.of(node)).engine = 0;
}
unsafe extern "C" fn eng_connect_bus(this: u64, _s: u64, src: u64, dst: u64, sbus: u64, dbus: u64, fmt: u64) {
    if src == 0 || dst == 0 {
        return;
    }
    eng_attach(this, 0, src);
    eng_attach(this, 0, dst);
    if fmt != 0 {
        retain(fmt);
        lock(&NODES.of(src)).format = fmt;
    }
    let st = ENGINES.of(this);
    let mut g = lock(&st);
    g.edges.retain(|e| !(e.src == src && e.src_bus == sbus && e.dst == dst && e.dst_bus == dbus));
    g.edges.push(Edge { src, src_bus: sbus, dst, dst_bus: dbus, format: fmt });
}
unsafe extern "C" fn eng_connect(this: u64, s: u64, src: u64, dst: u64, fmt: u64) {
    eng_connect_bus(this, s, src, dst, 0, 0, fmt);
}
unsafe extern "C" fn eng_disc_in(this: u64, _s: u64, node: u64) {
    lock(&ENGINES.of(this)).edges.retain(|e| e.dst != node);
}
unsafe extern "C" fn eng_disc_out(this: u64, _s: u64, node: u64) {
    lock(&ENGINES.of(this)).edges.retain(|e| e.src != node);
}
unsafe extern "C" fn eng_prepare(this: u64, _s: u64) {
    ensure_io_nodes(this);
}
unsafe extern "C" fn eng_enable_manual(this: u64, _s: u64, _mode: i64, fmt: u64, max_frames: u32, err: u64) -> u64 {
    if fmt == 0 || asbd_of_format(fmt).is_none() || max_frames == 0 {
        set_error(err, "com.apple.coreaudio.avfaudio", PARAM_ERR as i64, "Invalid manual rendering format.");
        return 0;
    }
    ensure_io_nodes(this);
    retain(fmt);
    let st = ENGINES.of(this);
    let mut g = lock(&st);
    g.stream = None;
    g.manual = true;
    g.manual_fmt = fmt;
    g.manual_max = max_frames;
    1
}
unsafe extern "C" fn eng_disable_manual(this: u64, _s: u64) {
    let st = ENGINES.of(this);
    let mut g = lock(&st);
    g.manual = false;
    g.running = false;
}
unsafe extern "C" fn eng_is_manual(this: u64, _s: u64) -> u64 {
    u64::from(lock(&ENGINES.of(this)).manual)
}
unsafe extern "C" fn eng_start(this: u64, _s: u64, err: u64) -> u64 {
    let (_, out_node, _) = ensure_io_nodes(this);
    let st = ENGINES.of(this);
    let manual = {
        let g = lock(&st);
        if g.running {
            return 1;
        }
        g.manual
    };
    if manual {
        lock(&st).running = true;
        return 1;
    }
    let dev = backend::default_output();
    if dev == 0 {
        set_error(err, "com.apple.coreaudio.avfaudio", HW_BAD_DEVICE as i64, "No audio output device available.");
        return 0;
    }
    let d = backend::device(dev);
    let rate = d.as_ref().map(|x| x.rate as u32).unwrap_or(48000).max(8000);
    let ch = d.as_ref().map(|x| x.out_ch.clamp(1, 2)).unwrap_or(2);
    let spec = OpenSpec { device: dev, rate, channels: ch, frames: 512, name: "AVAudioEngine", role: "Music", echo_cancel: false };
    let io = StreamIo::Out(Box::new(move |buf: &mut [f32], frames: u32| {
        crate::frameworks::tsd::ensure();
        render_node(this, out_node, buf, frames as usize, rate, ch);
    }));
    match backend::open_stream(&spec, io) {
        Ok(s) => {
            s.start();
            let mut g = lock(&st);
            g.stream = Some(s);
            g.running = true;
            1
        }
        Err(e) => {
            set_error(err, "com.apple.coreaudio.avfaudio", HW_UNSPECIFIED as i64, &e);
            0
        }
    }
}
unsafe extern "C" fn eng_pause(this: u64, _s: u64) {
    let st = ENGINES.of(this);
    let mut g = lock(&st);
    if let Some(s) = &g.stream {
        s.stop();
    }
    g.running = false;
}
unsafe extern "C" fn eng_stop(this: u64, _s: u64) {
    let st = ENGINES.of(this);
    let mut g = lock(&st);
    g.stream = None;
    g.running = false;
}
unsafe extern "C" fn eng_reset(this: u64, _s: u64) {
    let nodes = lock(&ENGINES.of(this)).nodes.clone();
    for n in nodes {
        n_reset(n, 0);
    }
}
unsafe extern "C" fn eng_running(this: u64, _s: u64) -> u64 {
    u64::from(lock(&ENGINES.of(this)).running)
}
unsafe extern "C" fn eng_render_offline(this: u64, _s: u64, frames: u32, buf: u64, err: u64) -> i64 {
    let (_, out_node, _) = ensure_io_nodes(this);
    let (manual, running, max_f, fmt) = {
        let st = ENGINES.of(this);
        let g = lock(&st);
        (g.manual, g.running, g.manual_max, g.manual_fmt)
    };
    if !manual || !running {
        set_error(err, "com.apple.coreaudio.avfaudio", AU_INVALID_OFFLINE_RENDER as i64, "Engine is not running in manual rendering mode.");
        return -1;
    }
    if frames > max_f || pb_cap(buf, 0) < frames {
        set_error(err, "com.apple.coreaudio.avfaudio", AU_TOO_MANY_FRAMES as i64, "Frame count exceeds capacity.");
        return -1;
    }
    let Some(asbd) = asbd_of_format(fmt) else { return -1 };
    let rate = asbd.rate.round().max(1000.0) as u32;
    let ch = asbd.channels.max(1);
    let mut mixed = vec![0f32; frames as usize * ch as usize];
    render_node(this, out_node, &mut mixed, frames as usize, rate, ch);
    pcm_buf_write_interleaved_f32(buf, &mixed, frames as usize);
    lock(&ENGINES.of(this)).sample_time += frames as i64;
    0
}

pub fn register() {
    define(
        "AVAudioChannelLayout",
        "NSObject",
        &[
            ("initWithLayoutTag:", cl_init_tag as Imp, "@@:I", false),
            ("layoutWithLayoutTag:", cl_make_tag as Imp, "@@:I", true),
            ("layoutTag", cl_tag as Imp, "I@:", false),
            ("channelCount", cl_channels as Imp, "I@:", false),
        ],
    );
    define(
        "AVAudioFormat",
        "NSObject",
        &[
            ("initStandardFormatWithSampleRate:channels:", af_init_std as Imp, "@@:dI", false),
            ("initStandardFormatWithSampleRate:channelLayout:", af_init_std_layout as Imp, "@@:d@", false),
            ("initWithCommonFormat:sampleRate:channels:interleaved:", af_init_common as Imp, "@@:QdIB", false),
            ("initWithCommonFormat:sampleRate:interleaved:channelLayout:", af_init_common_layout as Imp, "@@:QdB@", false),
            ("initWithStreamDescription:", af_init_asbd as Imp, "@@:r^{AudioStreamBasicDescription=dIIIIIIII}", false),
            ("initWithStreamDescription:channelLayout:", af_init_asbd_layout as Imp, "@@:r^{AudioStreamBasicDescription=dIIIIIIII}@", false),
            ("initWithSettings:", af_init_settings as Imp, "@@:@", false),
            ("sampleRate", af_rate as Imp, "d@:", false),
            ("channelCount", af_channels as Imp, "I@:", false),
            ("commonFormat", af_common as Imp, "Q@:", false),
            ("isInterleaved", af_interleaved as Imp, "B@:", false),
            ("isStandard", af_standard as Imp, "B@:", false),
            ("streamDescription", af_asbd as Imp, "r^{AudioStreamBasicDescription=dIIIIIIII}@:", false),
            ("channelLayout", af_layout as Imp, "@@:", false),
            ("settings", af_settings as Imp, "@@:", false),
            ("isEqual:", af_equal as Imp, "B@:@", false),
        ],
    );
    define(
        "AVAudioTime",
        "NSObject",
        &[
            ("initWithSampleTime:atRate:", at_init_sample as Imp, "@@:qd", false),
            ("timeWithSampleTime:atRate:", at_make_sample as Imp, "@@:qd", true),
            ("initWithHostTime:", at_init_host as Imp, "@@:Q", false),
            ("timeWithHostTime:", at_make_host as Imp, "@@:Q", true),
            ("initWithHostTime:sampleTime:atRate:", at_init_both as Imp, "@@:Qqd", false),
            ("timeWithHostTime:sampleTime:atRate:", at_make_both as Imp, "@@:Qqd", true),
            ("sampleTime", at_sample as Imp, "q@:", false),
            ("sampleRate", at_rate as Imp, "d@:", false),
            ("hostTime", at_host as Imp, "Q@:", false),
            ("isSampleTimeValid", at_has_sample as Imp, "B@:", false),
            ("isHostTimeValid", at_has_host as Imp, "B@:", false),
            ("secondsForHostTime:", at_secs_for_host as Imp, "d@:Q", true),
            ("hostTimeForSeconds:", at_host_for_secs as Imp, "Q@:d", true),
        ],
    );
    define(
        "AVAudioBuffer",
        "NSObject",
        &[
            ("format", pb_format as Imp, "@@:", false),
            ("audioBufferList", pb_abl as Imp, "r^{AudioBufferList=I[1{AudioBuffer=II^v}]}@:", false),
            ("mutableAudioBufferList", pb_abl as Imp, "^{AudioBufferList=I[1{AudioBuffer=II^v}]}@:", false),
        ],
    );
    define(
        "AVAudioPCMBuffer",
        "AVAudioBuffer",
        &[
            ("initWithPCMFormat:frameCapacity:", pb_init as Imp, "@@:@I", false),
            ("frameCapacity", pb_cap as Imp, "I@:", false),
            ("frameLength", pb_len as Imp, "I@:", false),
            ("setFrameLength:", pb_set_len as Imp, "v@:I", false),
            ("stride", pb_stride as Imp, "Q@:", false),
            ("floatChannelData", pb_float_data as Imp, "^^f@:", false),
            ("int16ChannelData", pb_i16_data as Imp, "^^s@:", false),
            ("int32ChannelData", pb_i32_data as Imp, "^^i@:", false),
        ],
    );
    define(
        "AVAudioFile",
        "NSObject",
        &[
            ("initForReading:error:", avf_init_read as Imp, "@@:@^@", false),
            ("initForReading:commonFormat:interleaved:error:", avf_init_read_fmt as Imp, "@@:@QB^@", false),
            ("initForWriting:settings:error:", avf_init_write as Imp, "@@:@@^@", false),
            ("initForWriting:settings:commonFormat:interleaved:error:", avf_init_write_fmt as Imp, "@@:@@QB^@", false),
            ("readIntoBuffer:error:", avf_read as Imp, "B@:@^@", false),
            ("readIntoBuffer:frameCount:error:", avf_read_count as Imp, "B@:@I^@", false),
            ("writeFromBuffer:error:", avf_write as Imp, "B@:@^@", false),
            ("close", avf_close as Imp, "v@:", false),
            ("url", avf_url as Imp, "@@:", false),
            ("fileFormat", avf_file_fmt as Imp, "@@:", false),
            ("processingFormat", avf_proc_fmt as Imp, "@@:", false),
            ("length", avf_length as Imp, "q@:", false),
            ("framePosition", avf_pos as Imp, "q@:", false),
            ("setFramePosition:", avf_set_pos as Imp, "v@:q", false),
        ],
    );
    define(
        "AVAudioNode",
        "NSObject",
        &[
            ("engine", n_engine as Imp, "@@:", false),
            ("reset", n_reset as Imp, "v@:", false),
            ("outputFormatForBus:", n_out_fmt as Imp, "@@:Q", false),
            ("inputFormatForBus:", n_out_fmt as Imp, "@@:Q", false),
            ("installTapOnBus:bufferSize:format:block:", n_install_tap as Imp, "v@:QI@@?", false),
            ("removeTapOnBus:", n_remove_tap as Imp, "v@:Q", false),
        ],
    );
    define("AVAudioIONode", "AVAudioNode", &[]);
    define("AVAudioOutputNode", "AVAudioIONode", &[("init", on_init as Imp, "@@:", false)]);
    define("AVAudioInputNode", "AVAudioIONode", &[("init", in_init as Imp, "@@:", false)]);
    define(
        "AVAudioMixerNode",
        "AVAudioNode",
        &[
            ("init", mn_init as Imp, "@@:", false),
            ("outputVolume", n_volume as Imp, "f@:", false),
            ("setOutputVolume:", n_set_volume as Imp, "v@:f", false),
            ("volume", n_volume as Imp, "f@:", false),
            ("setVolume:", n_set_volume as Imp, "v@:f", false),
            ("pan", n_pan as Imp, "f@:", false),
            ("setPan:", n_set_pan as Imp, "v@:f", false),
        ],
    );
    define(
        "AVAudioPlayerNode",
        "AVAudioNode",
        &[
            ("init", pn_init as Imp, "@@:", false),
            ("scheduleBuffer:completionHandler:", pn_schedule as Imp, "v@:@@?", false),
            ("scheduleBuffer:atTime:options:completionHandler:", pn_schedule_opts as Imp, "v@:@@Q@?", false),
            ("scheduleFile:atTime:completionHandler:", pn_schedule_file as Imp, "v@:@@@?", false),
            ("play", pn_play as Imp, "v@:", false),
            ("pause", pn_pause as Imp, "v@:", false),
            ("stop", pn_stop as Imp, "v@:", false),
            ("isPlaying", pn_is_playing as Imp, "B@:", false),
            ("volume", n_volume as Imp, "f@:", false),
            ("setVolume:", n_set_volume as Imp, "v@:f", false),
            ("pan", n_pan as Imp, "f@:", false),
            ("setPan:", n_set_pan as Imp, "v@:f", false),
        ],
    );
    define(
        "AVAudioEngine",
        "NSObject",
        &[
            ("init", eng_init as Imp, "@@:", false),
            ("mainMixerNode", eng_mixer as Imp, "@@:", false),
            ("outputNode", eng_output as Imp, "@@:", false),
            ("inputNode", eng_input as Imp, "@@:", false),
            ("attachedNodes", eng_attached as Imp, "@@:", false),
            ("attachNode:", eng_attach as Imp, "v@:@", false),
            ("detachNode:", eng_detach as Imp, "v@:@", false),
            ("connect:to:format:", eng_connect as Imp, "v@:@@@", false),
            ("connect:to:fromBus:toBus:format:", eng_connect_bus as Imp, "v@:@@QQ@", false),
            ("disconnectNodeInput:", eng_disc_in as Imp, "v@:@", false),
            ("disconnectNodeOutput:", eng_disc_out as Imp, "v@:@", false),
            ("prepare", eng_prepare as Imp, "v@:", false),
            ("startAndReturnError:", eng_start as Imp, "B@:^@", false),
            ("pause", eng_pause as Imp, "v@:", false),
            ("stop", eng_stop as Imp, "v@:", false),
            ("reset", eng_reset as Imp, "v@:", false),
            ("isRunning", eng_running as Imp, "B@:", false),
            ("isInManualRenderingMode", eng_is_manual as Imp, "B@:", false),
            ("enableManualRenderingMode:format:maximumFrameCount:error:", eng_enable_manual as Imp, "B@:q@I^@", false),
            ("disableManualRenderingMode", eng_disable_manual as Imp, "v@:", false),
            ("renderOffline:toBuffer:error:", eng_render_offline as Imp, "q@:I@^@", false),
        ],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_engine_mixes_player_nodes_and_audio_file_round_trips() {
        crate::frameworks::foundation::ensure();
        register();
        backend::force_null();

        let fmt = unsafe { af_init_std(send(cls("AVAudioFormat"), "alloc", &[]), 0, 48000.0, 2) };
        assert_ne!(fmt, 0);
        assert_eq!(unsafe { af_channels(fmt, 0) }, 2);
        assert_eq!(unsafe { af_standard(fmt, 0) } & 1, 1);

        let buf = make_pcm_buffer(fmt, 512);
        assert_ne!(buf, 0);
        unsafe {
            pb_set_len(buf, 0, 512);
            let ch = pb_float_data(buf, 0) as *const *mut f32;
            let l = *ch;
            let r = *ch.add(1);
            for i in 0..512 {
                *l.add(i) = 0.25;
                *r.add(i) = -0.25;
            }
        }

        // Write to WAV via AVAudioFile and read back.
        let dir = std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".into());
        let wav = format!("{dir}/obuntu-avfile-{}.wav", std::process::id());
        let url = send(cls("NSURL"), "fileURLWithPath:", &[ns(&wav)]);
        let settings = unsafe { af_settings(fmt, 0) };
        let wfile = unsafe { avf_init_write(send(cls("AVAudioFile"), "alloc", &[]), 0, url, settings, 0) };
        assert_ne!(wfile, 0);
        assert_eq!(unsafe { avf_write(wfile, 0, buf, 0) } & 1, 1);
        unsafe { avf_close(wfile, 0) };

        let rfile = unsafe { avf_init_read(send(cls("AVAudioFile"), "alloc", &[]), 0, url, 0) };
        assert_ne!(rfile, 0);
        assert_eq!(unsafe { avf_length(rfile, 0) }, 512);
        let rbuf = make_pcm_buffer(fmt, 512);
        assert_eq!(unsafe { avf_read(rfile, 0, rbuf, 0) } & 1, 1);
        unsafe {
            let ch = pb_float_data(rbuf, 0) as *const *const f32;
            assert!(((*(*ch).add(10)) - 0.25).abs() < 1e-3);
            assert!(((*(*ch.add(1)).add(10)) + 0.25).abs() < 1e-3);
            avf_close(rfile, 0);
        }
        let _ = std::fs::remove_file(&wav);

        // Mix two AVAudioPlayerNodes through AVAudioEngine in offline manual rendering mode.
        let eng = send(cls("AVAudioEngine"), "new", &[]);
        let p1 = send(cls("AVAudioPlayerNode"), "new", &[]);
        let p2 = send(cls("AVAudioPlayerNode"), "new", &[]);
        send(eng, "attachNode:", &[p1]);
        send(eng, "attachNode:", &[p2]);
        let mixer = send(eng, "mainMixerNode", &[]);
        send(eng, "connect:to:format:", &[p1, mixer, fmt]);
        send(eng, "connect:to:format:", &[p2, mixer, fmt]);
        assert_eq!(unsafe { eng_enable_manual(eng, 0, 0, fmt, 512, 0) } & 1, 1);
        assert_eq!(send(eng, "startAndReturnError:", &[0]) & 1, 1);
        send(p1, "scheduleBuffer:completionHandler:", &[buf, 0]);
        send(p2, "scheduleBuffer:completionHandler:", &[rbuf, 0]);
        send(p1, "play", &[]);
        send(p2, "play", &[]);
        let out_buf = make_pcm_buffer(fmt, 512);
        assert_eq!(unsafe { eng_render_offline(eng, 0, 512, out_buf, 0) }, 0);
        unsafe {
            let ch = pb_float_data(out_buf, 0) as *const *const f32;
            assert!(((*(*ch).add(100)) - 0.5).abs() < 1e-3);
            assert!(((*(*ch.add(1)).add(100)) + 0.5).abs() < 1e-3);
        }
        send(eng, "stop", &[]);
    }
}
