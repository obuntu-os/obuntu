//! AudioConverter (PCM <-> PCM with sample-rate and channel conversion; AAC / MP3 / Opus / FLAC /
//! ALAC / AC-3 decode through libavcodec) and AudioFormatGetProperty.

use super::convert::{self, Pcm, Resampler};
use super::ff::{self, AudioDecoder};
use super::types::*;
use crate::cf;
use crate::guest;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn ff_codec(format_id: u32) -> Option<i32> {
    Some(match format_id {
        F_AAC | F_AAC_HE | F_AAC_HE2 | F_AAC_LD | F_AAC_ELD | F_MPEG4_AAC_ES => ff::codec::AAC,
        F_MP3 => ff::codec::MP3,
        F_MP2 => ff::codec::MP2,
        F_OPUS => ff::codec::OPUS,
        F_FLAC => ff::codec::FLAC,
        F_ALAC => ff::codec::ALAC,
        F_AC3 => ff::codec::AC3,
        F_EAC3 => ff::codec::EAC3,
        F_ULAW => ff::codec::PCM_MULAW,
        F_ALAW => ff::codec::PCM_ALAW,
        _ => return None,
    })
}

pub struct Conv {
    pub src: Asbd,
    pub dst: Asbd,
    spcm: Option<Pcm>,
    dpcm: Pcm,
    dec: Option<AudioDecoder>,
    resamp: Option<Resampler>,
    pending: Vec<f32>,
    dec_rate: f64,
    pub quality: u32,
    pub cookie: Vec<u8>,
    pub bitrate: u32,
    pub channel_map: Option<Vec<i32>>,
    props: HashMap<u32, Vec<u8>>,
    ended: bool,
}
unsafe impl Send for Conv {}

static CONVS: Mutex<Option<HashMap<u64, Arc<Mutex<Conv>>>>> = Mutex::new(None);
static NEXT: AtomicU64 = AtomicU64::new(0x5100_0000);

fn get(h: u64) -> Option<Arc<Mutex<Conv>>> {
    lock(&CONVS).as_ref().and_then(|m| m.get(&h).cloned())
}

impl Conv {
    pub fn new(src: Asbd, dst: Asbd) -> Result<Conv, OSStatus> {
        let dpcm = Pcm::from_asbd(&dst).ok_or(CONV_FORMAT_NOT_SUPPORTED)?;
        let spcm = Pcm::from_asbd(&src);
        if spcm.is_none() {
            if ff_codec(src.format_id).is_none() || ff::get().is_none() {
                return Err(CONV_FORMAT_NOT_SUPPORTED);
            }
        }
        if src.rate <= 0.0 || dst.rate <= 0.0 {
            // compressed sources may leave the rate zero; take it from the decoder later
            if spcm.is_some() {
                return Err(CONV_FORMAT_NOT_SUPPORTED);
            }
        }
        Ok(Conv { src, dst, spcm, dpcm, dec: None, resamp: None, pending: Vec::new(), dec_rate: 0.0, quality: 3, cookie: Vec::new(), bitrate: 0, channel_map: None, props: HashMap::new(), ended: false })
    }

    fn ensure_decoder(&mut self) -> bool {
        if self.dec.is_some() {
            return true;
        }
        let Some(codec) = ff_codec(self.src.format_id) else { return false };
        let rate = if self.src.rate > 0.0 { self.src.rate as u32 } else { 44100 };
        let ch = self.src.channels.max(1);
        let extra: Vec<u8> = match codec {
            ff::codec::AAC => {
                if let Some(asc) = ff::asc_from_esds(&self.cookie) {
                    asc
                } else if !self.cookie.is_empty() && self.cookie.len() <= 8 {
                    self.cookie.clone()
                } else {
                    ff::aac_asc(match self.src.format_id { F_AAC_HE => 5, F_AAC_HE2 => 29, F_AAC_LD => 23, F_AAC_ELD => 39, _ => 2 }, rate, ch)
                }
            }
            ff::codec::OPUS => if self.cookie.starts_with(b"OpusHead") { self.cookie.clone() } else { ff::opus_head(ch, if rate == 0 { 48000 } else { rate }) },
            _ => self.cookie.clone(),
        };
        self.dec = AudioDecoder::open(codec, rate, ch, &extra);
        self.dec.is_some()
    }

    /// Add decoded/converted source frames (interleaved f32 at `in_rate`/`in_ch`) to `pending`.
    fn push_f32(&mut self, v: Vec<f32>, in_rate: f64, in_ch: usize) {
        let out_ch = self.dpcm.channels as usize;
        let mut v = convert::remap(&v, in_ch, out_ch, self.channel_map.as_deref());
        if (in_rate - self.dst.rate).abs() > 0.5 && self.dst.rate > 0.0 {
            if self.resamp.is_none() || (self.dec_rate - in_rate).abs() > 0.5 {
                self.resamp = Some(Resampler::new(in_rate, self.dst.rate, out_ch, self.quality));
                self.dec_rate = in_rate;
            }
            let mut o = Vec::new();
            if let Some(r) = self.resamp.as_mut() {
                r.process(&v, &mut o);
            }
            v = o;
        }
        self.pending.extend(v);
    }

    /// Feed raw source bytes. `packets` are (offset, size) pairs for compressed input.
    pub fn feed(&mut self, bufs: &[AudioBuffer], frames: usize, packets: &[(usize, usize)]) {
        if let Some(sp) = self.spcm {
            let mut v = Vec::new();
            unsafe { convert::to_f32(bufs, &sp, frames, &mut v) };
            let (r, c) = (self.src.rate, sp.channels as usize);
            self.push_f32(v, r, c);
            return;
        }
        if !self.ensure_decoder() {
            return;
        }
        let Some(b) = bufs.first() else { return };
        if b.data.is_null() {
            return;
        }
        let data = unsafe { std::slice::from_raw_parts(b.data as *const u8, b.size as usize) };
        let mut chunks: Vec<&[u8]> = Vec::new();
        if packets.is_empty() {
            chunks.push(data);
        } else {
            for (o, s) in packets {
                if let Some(c) = data.get(*o..*o + *s) {
                    chunks.push(c);
                }
            }
        }
        for c in chunks {
            let mut out = Vec::new();
            let (rate, ch) = {
                let d = self.dec.as_mut().unwrap();
                d.decode(c, &mut out);
                (d.rate as f64, d.channels as usize)
            };
            if !out.is_empty() {
                self.push_f32(out, rate, ch.max(1));
            }
        }
    }

    pub fn available_frames(&self) -> usize {
        self.pending.len() / self.dpcm.channels as usize
    }

    /// Emit up to `max` frames into `bufs`; returns frames written.
    pub fn emit(&mut self, max: usize, bufs: &mut [AudioBuffer]) -> usize {
        let ch = self.dpcm.channels as usize;
        let n = self.available_frames().min(max);
        if n == 0 {
            return 0;
        }
        let chunk: Vec<f32> = self.pending.drain(..n * ch).collect();
        unsafe { convert::from_f32(&chunk, &self.dpcm, n, bufs) };
        n
    }

    /// Drain what the decoder still holds into the output queue (end of stream / AudioQueueFlush).
    pub fn flush_decoder(&mut self) {
        if let Some(d) = self.dec.as_mut() {
            let mut out = Vec::new();
            d.decode(&[], &mut out);
            let (rate, ch) = (d.rate as f64, d.channels as usize);
            if !out.is_empty() {
                self.push_f32(out, rate, ch.max(1));
            }
        }
    }

    pub fn reset(&mut self) {
        self.pending.clear();
        if let Some(r) = self.resamp.as_mut() {
            r.reset();
        }
        if let Some(d) = self.dec.as_mut() {
            d.flush();
        }
    }
}

pub unsafe extern "C" fn AudioConverterNew(src: *const Asbd, dst: *const Asbd, out: *mut u64) -> OSStatus {
    if src.is_null() || dst.is_null() || out.is_null() {
        return PARAM_ERR;
    }
    match Conv::new(*src, *dst) {
        Ok(c) => {
            let h = NEXT.fetch_add(0x10, Ordering::SeqCst);
            lock(&CONVS).get_or_insert_with(HashMap::new).insert(h, Arc::new(Mutex::new(c)));
            *out = h;
            if std::env::var_os("OBUNTU_MAC_TRACE_MEDIA").is_some() {
                let s = (*src).format_id.to_be_bytes();
                let d = (*dst).format_id.to_be_bytes();
                eprintln!("obuntu-mac[media]: AudioConverterNew({} {}Hz {}ch -> {} {}Hz {}ch) -> {h:#x}", String::from_utf8_lossy(&s), (*src).rate, (*src).channels, String::from_utf8_lossy(&d), (*dst).rate, (*dst).channels);
            }
            NO_ERR
        }
        Err(e) => {
            if std::env::var_os("OBUNTU_MAC_TRACE_MEDIA").is_some() {
                let s = (*src).format_id.to_be_bytes();
                let d = (*dst).format_id.to_be_bytes();
                eprintln!("obuntu-mac[media]: AudioConverterNew FAILED({} -> {}) err={e}", String::from_utf8_lossy(&s), String::from_utf8_lossy(&d));
            }
            e
        }
    }
}
pub unsafe extern "C" fn AudioConverterNewSpecific(src: *const Asbd, dst: *const Asbd, _n: u32, _desc: *const u8, out: *mut u64) -> OSStatus {
    AudioConverterNew(src, dst, out)
}
pub unsafe extern "C" fn AudioConverterDispose(h: u64) -> OSStatus {
    if lock(&CONVS).as_mut().and_then(|m| m.remove(&h)).is_some() { NO_ERR } else { PARAM_ERR }
}
pub unsafe extern "C" fn AudioConverterReset(h: u64) -> OSStatus {
    match get(h) {
        Some(c) => {
            lock(&c).reset();
            NO_ERR
        }
        None => PARAM_ERR,
    }
}

pub unsafe extern "C" fn AudioConverterFillComplexBuffer(h: u64, proc_: u64, user: u64, io_packets: *mut u32, out: *mut AudioBufferList, out_desc: *mut PacketDesc) -> OSStatus {
    let Some(c) = get(h) else { return PARAM_ERR };
    if io_packets.is_null() || out.is_null() || proc_ == 0 {
        return PARAM_ERR;
    }
    let want = *io_packets as usize;
    let (src, dst) = {
        let g = lock(&c);
        (g.src, g.dst)
    };
    let _ = out_desc;
    let in_ch_buffers = src.n_buffers();
    let mut status = NO_ERR;
    let mut rounds = 0;
    lock(&c).ended = false;
    while lock(&c).available_frames() < want && !lock(&c).ended && rounds < 64 {
        rounds += 1;
        // input buffer list the callback fills in
        let mut raw = vec![0u64; 1 + 2 * in_ch_buffers as usize];
        raw[0] = in_ch_buffers as u64;
        for i in 0..in_ch_buffers as usize {
            raw[1 + 2 * i] = (if src.is_pcm() && !src.non_interleaved() { src.channels } else { 1 }) as u64;
        }
        let ratio = if src.is_pcm() && src.rate > 0.0 && dst.rate > 0.0 { src.rate / dst.rate } else { 1.0 };
        let mut packets: u32 = if src.is_pcm() { (((want - lock(&c).available_frames().min(want)).max(1) as f64 * ratio).ceil() as u32 + 4).max(16) } else { 1 };
        let mut descs: *mut PacketDesc = std::ptr::null_mut();
        let r = guest::call(proc_, &[h, &mut packets as *mut u32 as u64, raw.as_mut_ptr() as u64, &mut descs as *mut *mut PacketDesc as u64, user]) as i32;
        if r != 0 {
            status = r;
        }
        if packets == 0 {
            lock(&c).ended = true;
            break;
        }
        let bufs = AudioBufferList::buffers(raw.as_ptr() as *const AudioBufferList);
        let mut pk: Vec<(usize, usize)> = Vec::new();
        if !src.is_pcm() && !descs.is_null() {
            for i in 0..packets as usize {
                let d = *descs.add(i);
                pk.push((d.start_offset as usize, d.data_byte_size as usize));
            }
        } else if !src.is_pcm() && src.bytes_per_packet > 0 {
            for i in 0..packets as usize {
                pk.push((i * src.bytes_per_packet as usize, src.bytes_per_packet as usize));
            }
        }
        lock(&c).feed(bufs, packets as usize, &pk);
        if r != 0 {
            break;
        }
    }
    let bufs = AudioBufferList::buffers(out);
    let n = lock(&c).emit(want, bufs);
    *io_packets = n as u32;
    if n < want {
        lock(&c).ended = false;
    }
    if n > 0 && status != NO_ERR {
        // data was produced; the callback's "no more data" style status is not an error
        return NO_ERR;
    }
    status
}

pub unsafe extern "C" fn AudioConverterConvertComplexBuffer(h: u64, frames: u32, inp: *const AudioBufferList, out: *mut AudioBufferList) -> OSStatus {
    let Some(c) = get(h) else { return PARAM_ERR };
    if inp.is_null() || out.is_null() {
        return PARAM_ERR;
    }
    let ibufs = AudioBufferList::buffers(inp);
    let mut g = lock(&c);
    g.feed(ibufs, frames as usize, &[]);
    let obufs = AudioBufferList::buffers(out);
    let cap = obufs.first().map(|b| b.size as usize / g.dpcm.frame_bytes().max(1)).unwrap_or(0);
    g.emit(cap.max(1), obufs);
    NO_ERR
}

pub unsafe extern "C" fn AudioConverterConvertBuffer(h: u64, in_size: u32, in_data: *const u8, io_out: *mut u32, out_data: *mut u8) -> OSStatus {
    let Some(c) = get(h) else { return PARAM_ERR };
    if in_data.is_null() || out_data.is_null() || io_out.is_null() {
        return PARAM_ERR;
    }
    let mut g = lock(&c);
    let Some(sp) = g.spcm else { return CONV_REQUIRES_PACKET_DESC };
    if !sp.interleaved || g.dpcm.channels as usize == 0 {
        return CONV_FORMAT_NOT_SUPPORTED;
    }
    let frames = in_size as usize / sp.frame_bytes();
    let ib = AudioBuffer { channels: sp.channels, size: in_size, data: in_data as *mut u8 };
    g.feed(&[ib], frames, &[]);
    let dfb = g.dpcm.frame_bytes();
    let cap = *io_out as usize / dfb;
    let mut ob = [AudioBuffer { channels: g.dpcm.channels, size: *io_out, data: out_data }];
    let n = g.emit(cap, &mut ob);
    *io_out = (n * dfb) as u32;
    NO_ERR
}

const P_MAX_INPUT_PACKET: u32 = fourcc(b"xips");
const P_MAX_OUTPUT_PACKET: u32 = fourcc(b"xops");
const P_CALC_INPUT_BUF: u32 = fourcc(b"cibs");
const P_CALC_OUTPUT_BUF: u32 = fourcc(b"cobs");
const P_QUALITY: u32 = fourcc(b"srcq");
const P_CODEC_QUALITY: u32 = fourcc(b"cdqu");
const P_SRC_COMPLEXITY: u32 = fourcc(b"srca");
const P_SRC_ALGO: u32 = fourcc(b"srci");
const P_BITRATE: u32 = fourcc(b"brat");
const P_DEC_COOKIE: u32 = fourcc(b"dmgc");
const P_ENC_COOKIE: u32 = fourcc(b"cmgc");
const P_CUR_IN: u32 = fourcc(b"acid");
const P_CUR_OUT: u32 = fourcc(b"acod");
const P_CHANNEL_MAP: u32 = fourcc(b"chmp");

fn conv_prop(c: &Conv, id: u32) -> Option<(Vec<u8>, bool)> {
    Some(match id {
        P_MAX_INPUT_PACKET => (u32_bytes(if c.src.is_pcm() { c.src.bytes_per_packet.max(1) } else { 8192 }), false),
        P_MAX_OUTPUT_PACKET => (u32_bytes(c.dst.bytes_per_packet.max(1)), false),
        P_QUALITY | P_CODEC_QUALITY => (u32_bytes(c.quality), true),
        P_DEC_COOKIE | P_ENC_COOKIE => {
            if c.cookie.is_empty() {
                return None;
            }
            (c.cookie.clone(), true)
        }
        P_BITRATE if c.src.is_pcm() || c.bitrate == 0 => return None,
        P_BITRATE => (u32_bytes(c.bitrate), true),
        P_CUR_IN => (bytes_of(&c.src), false),
        P_CUR_OUT => (bytes_of(&c.dst), false),
        P_CHANNEL_MAP => (c.channel_map.as_ref()?.iter().flat_map(|v| v.to_ne_bytes()).collect(), true),
        P_SRC_ALGO | P_SRC_COMPLEXITY => (c.props.get(&id)?.clone(), true),
        _ => return None,
    })
}

pub unsafe extern "C" fn AudioConverterGetPropertyInfo(h: u64, id: u32, size: *mut u32, writable: *mut u8) -> OSStatus {
    let Some(c) = get(h) else { return PARAM_ERR };
    let g = lock(&c);
    match conv_prop(&g, id) {
        Some((v, w)) => {
            if !size.is_null() {
                *size = v.len() as u32;
            }
            if !writable.is_null() {
                *writable = w as u8;
            }
            NO_ERR
        }
        None => CONV_PROPERTY_NOT_SUPPORTED,
    }
}
pub unsafe extern "C" fn AudioConverterGetProperty(h: u64, id: u32, size: *mut u32, data: *mut u8) -> OSStatus {
    let Some(c) = get(h) else { return PARAM_ERR };
    if size.is_null() || data.is_null() {
        return PARAM_ERR;
    }
    let g = lock(&c);
    if id == P_CALC_INPUT_BUF || id == P_CALC_OUTPUT_BUF {
        // in: a buffer size in bytes on one side; out: the matching size on the other side
        if (*size as usize) < 4 {
            return CONV_BAD_PROPERTY_SIZE;
        }
        let given = (data as *const u32).read_unaligned() as f64;
        let (a, b) = if id == P_CALC_OUTPUT_BUF { (&g.src, &g.dst) } else { (&g.dst, &g.src) };
        if a.bytes_per_frame == 0 || b.bytes_per_frame == 0 || a.rate <= 0.0 || b.rate <= 0.0 {
            return CONV_PROPERTY_NOT_SUPPORTED;
        }
        let frames_given = given / a.bytes_per_frame as f64;
        let frames_other = (frames_given * b.rate / a.rate).ceil();
        (data as *mut u32).write_unaligned((frames_other * b.bytes_per_frame as f64) as u32);
        *size = 4;
        return NO_ERR;
    }
    match conv_prop(&g, id) {
        Some((v, _)) => {
            if (*size as usize) < v.len() {
                return CONV_BAD_PROPERTY_SIZE;
            }
            std::ptr::copy_nonoverlapping(v.as_ptr(), data, v.len());
            *size = v.len() as u32;
            NO_ERR
        }
        None => CONV_PROPERTY_NOT_SUPPORTED,
    }
}
pub unsafe extern "C" fn AudioConverterSetProperty(h: u64, id: u32, size: u32, data: *const u8) -> OSStatus {
    let Some(c) = get(h) else { return PARAM_ERR };
    let b: &[u8] = if data.is_null() { &[] } else { std::slice::from_raw_parts(data, size as usize) };
    let u32at = || b.get(..4).map(|x| u32::from_ne_bytes([x[0], x[1], x[2], x[3]]));
    let mut g = lock(&c);
    match id {
        P_QUALITY | P_CODEC_QUALITY => {
            if let Some(v) = u32at() {
                g.quality = (v >> 7).min(4).max(if v <= 4 { v } else { 0 });
                if v > 4 {
                    // kAudioConverterQuality_* are 0x00,0x20,0x40,0x60,0x7F
                    g.quality = match v { 0 => 0, 0x20 => 1, 0x40 => 2, 0x60 => 3, _ => 4 };
                }
            }
        }
        P_BITRATE => {
            if let Some(v) = u32at() {
                g.bitrate = v;
            }
        }
        P_DEC_COOKIE | P_ENC_COOKIE => {
            g.cookie = b.to_vec();
            g.dec = None;
        }
        P_CHANNEL_MAP => {
            g.channel_map = Some(b.chunks_exact(4).map(|x| i32::from_ne_bytes([x[0], x[1], x[2], x[3]])).collect());
        }
        // kAudioConverterSampleRateConverterComplexity_{Linear,Normal,Mastering,MinimumPhase}
        P_SRC_ALGO | P_SRC_COMPLEXITY => {
            let Some(v) = u32at() else { return CONV_BAD_PROPERTY_SIZE };
            g.quality = match &v.to_be_bytes() {
                b"line" => 0,
                b"norm" => 3,
                b"bats" | b"minp" => 4,
                _ => return CONV_PROPERTY_NOT_SUPPORTED,
            };
            g.resamp = None;
            g.props.insert(id, b.to_vec());
        }
        _ => return CONV_PROPERTY_NOT_SUPPORTED,
    }
    NO_ERR
}

// ------------------------------------------------------------------ AudioFormat

const AF_FORMAT_INFO: u32 = fourcc(b"fmti");
const AF_FORMAT_NAME: u32 = fourcc(b"fnam");
const AF_ENCODE_IDS: u32 = fourcc(b"acof");
const AF_DECODE_IDS: u32 = fourcc(b"acif");
const AF_IS_VBR: u32 = fourcc(b"fvbr");
const AF_IS_EXT_FRAMED: u32 = fourcc(b"fexf");
const AF_NUM_CHANNELS_FOR_LAYOUT: u32 = fourcc(b"nchm");
const AF_CHANNEL_LAYOUT_FOR_TAG: u32 = fourcc(b"cmpl");
const AF_ASBD_FROM_ESDS: u32 = fourcc(b"essd");
const AF_FORMAT_LIST: u32 = fourcc(b"flst");

/// Channels described by an `AudioChannelLayout` (tag, bitmap, description count, ...).
pub fn layout_channels(layout: &[u8]) -> Option<u32> {
    let at = |o: usize| layout.get(o..o + 4).map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]));
    match at(0)? {
        0 => at(8),                                // UseChannelDescriptions
        0x1_0000 => at(4).map(|b| b.count_ones()), // UseChannelBitmap
        tag => Some(tag & 0xffff),
    }
}

pub fn format_name(id: u32) -> &'static str {
    match id {
        F_LPCM => "Linear PCM",
        F_AAC => "MPEG-4 AAC",
        F_AAC_HE => "MPEG-4 HE AAC",
        F_AAC_HE2 => "MPEG-4 HE AAC v2",
        F_MP3 => "MPEG Layer 3",
        F_MP2 => "MPEG Layer 2",
        F_OPUS => "Opus",
        F_ALAC => "Apple Lossless",
        F_FLAC => "FLAC",
        F_AC3 => "AC-3",
        F_EAC3 => "Enhanced AC-3",
        F_ULAW => "µLaw 2:1",
        F_ALAW => "aLaw 2:1",
        _ => "Unknown",
    }
}

fn fill_format_info(a: &mut Asbd) {
    match a.format_id {
        F_LPCM => {
            if a.flags == 0 {
                a.flags = FF_SIGNED_INT | FF_PACKED;
            }
            if a.bits > 0 && a.channels > 0 && a.bytes_per_frame == 0 {
                let ch = if a.flags & FF_NON_INTERLEAVED != 0 { 1 } else { a.channels };
                a.bytes_per_frame = a.bits / 8 * ch;
                a.bytes_per_packet = a.bytes_per_frame;
                a.frames_per_packet = 1;
            }
        }
        F_AAC => {
            a.frames_per_packet = 1024;
        }
        F_AAC_HE | F_AAC_HE2 => {
            a.frames_per_packet = 2048;
        }
        F_MP3 => {
            a.frames_per_packet = 1152;
        }
        F_OPUS => {
            if a.frames_per_packet == 0 {
                a.frames_per_packet = 960;
            }
        }
        F_ALAC => {
            a.frames_per_packet = 4096;
        }
        F_AC3 => {
            a.frames_per_packet = 1536;
        }
        _ => {}
    }
}

fn format_prop(id: u32, spec: &[u8]) -> Option<Vec<u8>> {
    Some(match id {
        AF_FORMAT_INFO => {
            let mut a = read_struct::<Asbd>(spec.as_ptr(), spec.len())?;
            fill_format_info(&mut a);
            bytes_of(&a)
        }
        AF_FORMAT_NAME => {
            let a = read_struct::<Asbd>(spec.as_ptr(), spec.len())?;
            let s = if a.format_id == F_LPCM {
                let f = Pcm::from_asbd(&a);
                match f {
                    Some(p) if p.float => format!("{}-bit Float", p.bits),
                    Some(p) => format!("{}-bit Signed Integer", p.bits),
                    None => "Linear PCM".to_string(),
                }
            } else {
                format_name(a.format_id).to_string()
            };
            (cf::str_new(&s) as u64).to_ne_bytes().to_vec()
        }
        AF_DECODE_IDS => u32s_all(&decode_ids()),
        AF_ENCODE_IDS => u32s_all(&[F_LPCM]),
        AF_IS_VBR => {
            let a = read_struct::<Asbd>(spec.as_ptr(), spec.len())?;
            u32_bytes(u32::from(a.format_id != F_LPCM && a.bytes_per_packet == 0))
        }
        // Formats whose packet boundaries are not in the bitstream need packet descriptions.
        AF_IS_EXT_FRAMED => {
            let a = read_struct::<Asbd>(spec.as_ptr(), spec.len())?;
            u32_bytes(u32::from(matches!(a.format_id, F_AAC | F_AAC_HE | F_AAC_HE2 | F_AAC_LD | F_AAC_ELD | F_OPUS | F_ALAC | F_FLAC)))
        }
        AF_NUM_CHANNELS_FOR_LAYOUT => u32_bytes(layout_channels(spec)?),
        AF_CHANNEL_LAYOUT_FOR_TAG => {
            let tag = spec.get(..4).map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]))?;
            let mut out = vec![0u8; 32];
            out[0..4].copy_from_slice(&tag.to_ne_bytes());
            out
        }
        AF_FORMAT_LIST => {
            let asbd = if let Some(asc) = ff::asc_from_esds(spec).or_else(|| if (2..=8).contains(&spec.len()) { Some(spec.to_vec()) } else { None }) {
                let aot = asc.first().map(|b| b >> 3).unwrap_or(2) as u32;
                let sfi = ((asc.first().copied().unwrap_or(0) as u32 & 7) << 1) | (asc.get(1).copied().unwrap_or(0) as u32 >> 7);
                let ch = (asc.get(1).copied().unwrap_or(0) as u32 >> 3) & 15;
                const RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];
                Asbd {
                    rate: RATES.get(sfi as usize).copied().unwrap_or(48000) as f64,
                    format_id: match aot { 5 => F_AAC_HE, 29 => F_AAC_HE2, _ => F_AAC },
                    flags: aot,
                    bytes_per_packet: 0,
                    frames_per_packet: if aot == 5 || aot == 29 { 2048 } else { 1024 },
                    bytes_per_frame: 0,
                    channels: ch.max(1),
                    bits: 0,
                    reserved: 0,
                }
            } else if let Some(mut a) = read_struct::<Asbd>(spec.as_ptr(), spec.len()) {
                fill_format_info(&mut a);
                a
            } else {
                return None;
            };
            let ch = asbd.channels.max(1);
            let tag: u32 = match ch {
                1 => (100 << 16) | 1,
                2 => (101 << 16) | 2,
                _ => (147 << 16) | ch,
            };
            let mut item = Vec::with_capacity(48);
            item.extend_from_slice(&bytes_of(&asbd));
            item.extend_from_slice(&tag.to_ne_bytes());
            item.extend_from_slice(&0u32.to_ne_bytes());
            item
        }
        AF_ASBD_FROM_ESDS => {
            let asc = ff::asc_from_esds(spec)?;
            let aot = asc.first().map(|b| b >> 3).unwrap_or(2) as u32;
            let sfi = ((asc.first().copied().unwrap_or(0) as u32 & 7) << 1) | (asc.get(1).copied().unwrap_or(0) as u32 >> 7);
            let ch = (asc.get(1).copied().unwrap_or(0) as u32 >> 3) & 15;
            const RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];
            let a = Asbd { rate: RATES.get(sfi as usize).copied().unwrap_or(44100) as f64, format_id: if aot == 5 { F_AAC_HE } else { F_AAC }, flags: aot, bytes_per_packet: 0, frames_per_packet: 1024, bytes_per_frame: 0, channels: ch.max(1), bits: 0, reserved: 0 };
            bytes_of(&a)
        }
        _ => return None,
    })
}

fn u32s_all(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_ne_bytes()).collect()
}

fn decode_ids() -> Vec<u32> {
    let mut v = vec![F_LPCM, F_ULAW, F_ALAW];
    if ff::get().is_some() {
        v.extend([F_AAC, F_AAC_HE, F_AAC_HE2, F_MP3, F_MP2, F_OPUS, F_ALAC, F_FLAC, F_AC3, F_EAC3]);
    }
    v
}

pub unsafe extern "C" fn AudioFormatGetPropertyInfo(id: u32, spec_size: u32, spec: *const u8, out: *mut u32) -> OSStatus {
    let s: &[u8] = if spec.is_null() { &[] } else { std::slice::from_raw_parts(spec, spec_size as usize) };
    match format_prop(id, s) {
        Some(v) => {
            if id == AF_FORMAT_NAME && v.len() == 8 {
                cf::release(u64::from_ne_bytes(v[..8].try_into().unwrap_or([0; 8])) as cf::CFTypeRef);
            }
            if !out.is_null() {
                *out = v.len() as u32;
            }
            NO_ERR
        }
        None => {
            if std::env::var_os("OBUNTU_MAC_TRACE_MEDIA").is_some() {
                let k = id.to_be_bytes();
                eprintln!("obuntu-mac[media]: AudioFormatGetPropertyInfo unsupported {}({id:#x}) spec_size={spec_size}", String::from_utf8_lossy(&k));
            }
            err(b"fmt?")
        }
    }
}
pub unsafe extern "C" fn AudioFormatGetProperty(id: u32, spec_size: u32, spec: *const u8, size: *mut u32, data: *mut u8) -> OSStatus {
    if size.is_null() || data.is_null() {
        return PARAM_ERR;
    }
    let s: &[u8] = if spec.is_null() { &[] } else { std::slice::from_raw_parts(spec, spec_size as usize) };
    let Some(v) = format_prop(id, s) else { return err(b"fmt?") };
    if (*size as usize) < v.len() {
        if id == AF_FORMAT_NAME && v.len() == 8 {
            cf::release(u64::from_ne_bytes(v[..8].try_into().unwrap_or([0; 8])) as cf::CFTypeRef);
        }
        return err(b"!siz");
    }
    std::ptr::copy_nonoverlapping(v.as_ptr(), data, v.len());
    *size = v.len() as u32;
    NO_ERR
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, *const ())] = &[
        ("_AudioConverterNew", AudioConverterNew as *const ()),
        ("_AudioConverterNewSpecific", AudioConverterNewSpecific as *const ()),
        ("_AudioConverterDispose", AudioConverterDispose as *const ()),
        ("_AudioConverterReset", AudioConverterReset as *const ()),
        ("_AudioConverterFillComplexBuffer", AudioConverterFillComplexBuffer as *const ()),
        ("_AudioConverterConvertComplexBuffer", AudioConverterConvertComplexBuffer as *const ()),
        ("_AudioConverterConvertBuffer", AudioConverterConvertBuffer as *const ()),
        ("_AudioConverterGetPropertyInfo", AudioConverterGetPropertyInfo as *const ()),
        ("_AudioConverterGetProperty", AudioConverterGetProperty as *const ()),
        ("_AudioConverterSetProperty", AudioConverterSetProperty as *const ()),
        ("_AudioFormatGetPropertyInfo", AudioFormatGetPropertyInfo as *const ()),
        ("_AudioFormatGetProperty", AudioFormatGetProperty as *const ()),
    ];
    syms.extend(entries.iter().map(|&(name, f)| (name, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" fn feed_once(_c: u64, n: *mut u32, abl: *mut AudioBufferList, _d: *mut *mut PacketDesc, user: u64) -> i32 {
        // user -> *mut (Vec<i16>, usize pos)
        let st = unsafe { &mut *(user as *mut (Vec<i16>, usize)) };
        let b = unsafe { AudioBufferList::buffers(abl) };
        let remaining = (st.0.len() - st.1) / 2;
        let take = remaining.min(unsafe { *n } as usize);
        unsafe {
            *n = take as u32;
            b[0].data = st.0.as_mut_ptr().add(st.1) as *mut u8;
            b[0].size = (take * 4) as u32;
        }
        st.1 += take * 2;
        0
    }

    #[test]
    fn audioconverter_src_44100_to_48000_float() {
        let src = Asbd::pcm_s16(44100.0, 2, true);
        let dst = Asbd::pcm_f32(48000.0, 2, true);
        let mut conv = 0u64;
        assert_eq!(unsafe { AudioConverterNew(&src, &dst, &mut conv) }, 0);
        let n_in = 44100usize;
        let mut st: (Vec<i16>, usize) = (Vec::with_capacity(n_in * 2), 0);
        for i in 0..n_in {
            let v = ((i as f64 * 1000.0 * 2.0 * std::f64::consts::PI / 44100.0).sin() * 20000.0) as i16;
            st.0.push(v);
            st.0.push(v);
        }
        let mut out = vec![0f32; 48000 * 2];
        let mut total = 0usize;
        loop {
            let mut abl = OwnedAbl::new(1, 2, 4800 * 8);
            let p = abl.as_ptr();
            let mut packets = 4800u32;
            let r = unsafe { AudioConverterFillComplexBuffer(conv, feed_once as *const () as u64, &mut st as *mut _ as u64, &mut packets, p, std::ptr::null_mut()) };
            let b = unsafe { AudioBufferList::buffers(p) };
            let n = packets as usize;
            if n > 0 {
                let src = unsafe { std::slice::from_raw_parts(b[0].data as *const f32, n * 2) };
                out[total * 2..(total + n) * 2].copy_from_slice(src);
                total += n;
            }
            if n == 0 || (r != 0 && n == 0) {
                break;
            }
        }
        assert!((total as i64 - 48000).abs() < 100, "converted {total} frames");
        let left: Vec<f32> = out[..total * 2].iter().step_by(2).copied().collect();
        // zero crossings for frequency
        let mut z = Vec::new();
        for i in 1..left.len() {
            if left[i - 1] < 0.0 && left[i] >= 0.0 {
                z.push(i as f64 - 1.0 + (-left[i - 1] / (left[i] - left[i - 1])) as f64);
            }
        }
        let f = (z.len() - 1) as f64 / (z[z.len() - 1] - z[0]) * 48000.0;
        assert!((f - 1000.0).abs() < 2.0, "frequency {f}");
        let peak = left.iter().skip(1000).fold(0f32, |m, v| m.max(v.abs()));
        assert!((peak - 20000.0 / 32768.0).abs() < 0.02, "peak {peak}");
        unsafe { AudioConverterDispose(conv) };
    }

    #[test]
    fn audio_format_info_fills_aac() {
        let spec = Asbd { format_id: F_AAC, rate: 44100.0, channels: 2, ..Default::default() };
        let mut out = Asbd::default();
        let mut sz = 40u32;
        let r = unsafe { AudioFormatGetProperty(AF_FORMAT_INFO, 40, &spec as *const Asbd as *const u8, &mut sz, &mut out as *mut Asbd as *mut u8) };
        assert_eq!(r, 0);
        assert_eq!(out.frames_per_packet, 1024);
        // kAudioFormatProperty_FormatList ('flst') from 2-byte AAC-LC 48kHz stereo AudioSpecificConfig (0x11 0x90)
        let asc = [0x11u8, 0x90u8];
        let mut list_sz = 0u32;
        assert_eq!(unsafe { AudioFormatGetPropertyInfo(AF_FORMAT_LIST, 2, asc.as_ptr(), &mut list_sz) }, 0);
        assert_eq!(list_sz, 48);
        let mut item = [0u8; 48];
        assert_eq!(unsafe { AudioFormatGetProperty(AF_FORMAT_LIST, 2, asc.as_ptr(), &mut list_sz, item.as_mut_ptr()) }, 0);
        let parsed = read_struct::<Asbd>(item.as_ptr(), 40).unwrap();
        assert_eq!(parsed.format_id, F_AAC);
        assert_eq!(parsed.rate, 48000.0);
        assert_eq!(parsed.channels, 2);
    }
}
