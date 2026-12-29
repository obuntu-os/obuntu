//! Writing media files with libavformat, and AAC encoding with libavcodec.

use crate::time::CMTime;
use obuntu_bridge_audio::ff::{self, cc, codec, fr, get_i32, get_i64, get_ptr, pk, set_i32, set_i64, set_ptr, sf, Rational};
use obuntu_bridge_audio::types::*;
use std::ffi::{c_void, CString};

/// What a stream holds, as its container needs to know it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Params {
    pub video: bool,
    pub codec: i32,
    pub extradata: Vec<u8>,
    pub width: i32,
    pub height: i32,
    pub rate: i32,
    pub channels: i32,
    /// Audio samples per packet, for codecs with fixed packets.
    pub frame_size: i32,
    pub bits: i32,
    pub block_align: i32,
    pub bit_rate: i64,
}

/// One encoded packet with its times from the start of the file.
#[derive(Clone, Debug)]
pub struct Packet {
    pub data: Vec<u8>,
    pub pts: CMTime,
    pub dts: CMTime,
    pub duration: CMTime,
    pub key: bool,
}

/// libavcodec's identifier of a linear PCM layout, or `None` when it has no name for it.
pub fn pcm_codec(a: &Asbd) -> Option<i32> {
    const FIRST: i32 = 65536;
    if !a.is_pcm() || a.non_interleaved() {
        return None;
    }
    let (big, float) = (a.flags & FF_BIG_ENDIAN != 0, a.flags & FF_FLOAT != 0);
    let little = match (float, a.bits) {
        (false, 8) => return Some(FIRST + if a.flags & FF_SIGNED_INT != 0 { 4 } else { 5 }),
        (false, 16) => 0,
        (false, 32) => 8,
        (false, 24) => 12,
        (true, 32) => return Some(FIRST + if big { 20 } else { 21 }),
        (true, 64) => return Some(FIRST + if big { 22 } else { 23 }),
        _ => return None,
    };
    Some(FIRST + little + big as i32)
}

/// Offsets in libavformat 62's structures.
mod off {
    pub const CTX_PRIVATE: usize = 24;
    pub const CTX_IO: usize = 32;
    pub const STREAM_PARAMS: usize = 16;
    pub const STREAM_TIME_BASE: usize = 32;
    pub const PACKET_STREAM: usize = 36;
    pub const P_TYPE: usize = 0;
    pub const P_CODEC: usize = 4;
    pub const P_EXTRADATA: usize = 16;
    pub const P_EXTRADATA_SIZE: usize = 24;
    pub const P_FORMAT: usize = 44;
    pub const P_BIT_RATE: usize = 48;
    pub const P_BITS_CODED: usize = 56;
    pub const P_BITS_RAW: usize = 60;
    pub const P_WIDTH: usize = 72;
    pub const P_HEIGHT: usize = 76;
    pub const P_CHANNELS: usize = 128;
    pub const P_RATE: usize = 152;
    pub const P_BLOCK_ALIGN: usize = 156;
    pub const P_FRAME_SIZE: usize = 160;
}

/// A file being written.
pub struct Mux {
    ctx: *mut c_void,
    streams: Vec<Rational>,
}
unsafe impl Send for Mux {}

impl Mux {
    /// Creates `path` in libavformat's `format` and writes its header.
    pub fn create(path: &str, format: &str, options: &[(&str, &str)], streams: &[Params]) -> Result<Mux, String> {
        let (Some(f), Some(ff)) = (ff::fmt(), ff::get()) else { return Err("libavformat is not available".into()) };
        let (c_format, c_path) = (CString::new(format).unwrap_or_default(), CString::new(path).map_err(|e| e.to_string())?);
        let mut m = Mux { ctx: std::ptr::null_mut(), streams: Vec::new() };
        unsafe {
            if (f.avf.avformat_alloc_output_context2)(&mut m.ctx, std::ptr::null(), c_format.as_ptr(), c_path.as_ptr()) < 0 || m.ctx.is_null() {
                return Err(format!("cannot write {format} files"));
            }
            let mut made = Vec::new();
            for p in streams {
                let st = (f.avf.avformat_new_stream)(m.ctx, std::ptr::null());
                if st.is_null() {
                    return Err("cannot add a stream".into());
                }
                describe(ff, get_ptr(st, off::STREAM_PARAMS), p);
                // A clock that divides the usual frame rates, or counts samples.
                set_i32(st, off::STREAM_TIME_BASE, 1);
                set_i32(st, off::STREAM_TIME_BASE + 4, if p.video { 90_000 } else { p.rate });
                made.push(st);
            }
            let private = get_ptr(m.ctx, off::CTX_PRIVATE);
            for (name, value) in options {
                if private.is_null() || ff.opt(private, name, value) < 0 {
                    return Err(format!("{format} files have no option {name}"));
                }
            }
            const WRITE: i32 = 2;
            if (f.avf.avio_open)((m.ctx as *mut u8).add(off::CTX_IO).cast(), c_path.as_ptr(), WRITE) < 0 {
                return Err("the file cannot be created".into());
            }
            let r = (f.avf.avformat_write_header)(m.ctx, std::ptr::null_mut());
            if r < 0 {
                return Err(format!("the file type does not hold these streams ({r})"));
            }
            // The container may have chosen other clocks.
            m.streams = made.into_iter().map(|st| Rational { num: get_i32(st, off::STREAM_TIME_BASE), den: get_i32(st, off::STREAM_TIME_BASE + 4) }).collect();
        }
        Ok(m)
    }

    pub fn write(&mut self, stream: usize, p: &Packet) -> Result<(), String> {
        let (Some(f), Some(ff), Some(base)) = (ff::fmt(), ff::get(), self.streams.get(stream).copied()) else { return Err("no such stream".into()) };
        unsafe {
            let mut pkt = (ff.avc.av_packet_alloc)();
            if pkt.is_null() || (ff.avc.av_new_packet)(pkt, p.data.len() as i32) < 0 {
                (ff.avc.av_packet_free)(&mut pkt);
                return Err("out of memory".into());
            }
            std::ptr::copy_nonoverlapping(p.data.as_ptr(), get_ptr(pkt, pk::DATA) as *mut u8, p.data.len());
            set_i64(pkt, pk::PTS, ticks(p.pts, base).unwrap_or(i64::MIN));
            set_i64(pkt, pk::DTS, ticks(p.dts, base).or(ticks(p.pts, base)).unwrap_or(i64::MIN));
            set_i64(pkt, pk::DURATION, ticks(p.duration, base).unwrap_or(0));
            set_i32(pkt, pk::FLAGS, if p.key { ff::PKT_FLAG_KEY } else { 0 });
            set_i32(pkt, off::PACKET_STREAM, stream as i32);
            let r = (f.avf.av_interleaved_write_frame)(self.ctx, pkt);
            (ff.avc.av_packet_free)(&mut pkt);
            if r < 0 { Err(format!("writing failed ({r})")) } else { Ok(()) }
        }
    }

    /// Writes the index and closes the file.
    pub fn finish(mut self) -> Result<(), String> {
        let Some(f) = ff::fmt() else { return Err("libavformat is not available".into()) };
        let wrote = unsafe { (f.avf.av_write_trailer)(self.ctx) };
        let closed = self.close();
        if wrote < 0 || closed < 0 { Err("the file could not be completed".into()) } else { Ok(()) }
    }

    fn close(&mut self) -> i32 {
        let Some(f) = ff::fmt() else { return -1 };
        if self.ctx.is_null() {
            return 0;
        }
        unsafe {
            let r = (f.avf.avio_closep)((self.ctx as *mut u8).add(off::CTX_IO).cast());
            (f.avf.avformat_free_context)(self.ctx);
            self.ctx = std::ptr::null_mut();
            r
        }
    }
}
impl Drop for Mux {
    fn drop(&mut self) {
        self.close();
    }
}

fn ticks(t: CMTime, base: Rational) -> Option<i64> {
    if !t.is_numeric() || base.num <= 0 {
        return None;
    }
    let (n, d) = (t.value as i128 * base.den as i128, t.timescale as i128 * base.num as i128);
    // Rounded to the nearest tick.
    Some((2 * n + d).div_euclid(2 * d) as i64)
}

unsafe fn describe(ff: &ff::Ff, par: *mut c_void, p: &Params) {
    set_i32(par, off::P_TYPE, !p.video as i32);
    set_i32(par, off::P_CODEC, p.codec);
    set_i64(par, off::P_BIT_RATE, p.bit_rate);
    if !p.extradata.is_empty() {
        let mem = (ff.avu.av_mallocz)(p.extradata.len() + 64) as *mut u8;
        if !mem.is_null() {
            std::ptr::copy_nonoverlapping(p.extradata.as_ptr(), mem, p.extradata.len());
            set_ptr(par, off::P_EXTRADATA, mem as *const c_void);
            set_i32(par, off::P_EXTRADATA_SIZE, p.extradata.len() as i32);
        }
    }
    if p.video {
        set_i32(par, off::P_FORMAT, ff::pix::YUV420P);
        set_i32(par, off::P_WIDTH, p.width);
        set_i32(par, off::P_HEIGHT, p.height);
    } else {
        (ff.avu.av_channel_layout_default)((par as *mut u8).add(off::P_CHANNELS).cast(), p.channels);
        set_i32(par, off::P_RATE, p.rate);
        set_i32(par, off::P_FRAME_SIZE, p.frame_size);
        set_i32(par, off::P_BITS_CODED, p.bits);
        set_i32(par, off::P_BITS_RAW, p.bits);
        set_i32(par, off::P_BLOCK_ALIGN, p.block_align);
    }
}

/// An AAC-LC encoder taking interleaved floats.
pub struct Aac {
    ctx: *mut c_void,
    frame: *mut c_void,
    pkt: *mut c_void,
    pending: Vec<f32>,
    sent: i64,
    pub params: Params,
}
unsafe impl Send for Aac {}

impl Aac {
    pub fn open(rate: u32, channels: u32, bit_rate: i64) -> Result<Aac, String> {
        let ff = ff::get().ok_or("libavcodec is not available")?;
        unsafe {
            let enc = (ff.avc.avcodec_find_encoder)(codec::AAC);
            if enc.is_null() {
                return Err("there is no AAC encoder".into());
            }
            let mut a = Aac { ctx: (ff.avc.avcodec_alloc_context3)(enc), frame: std::ptr::null_mut(), pkt: std::ptr::null_mut(), pending: Vec::new(), sent: 0, params: Params::default() };
            set_i32(a.ctx, cc::SAMPLE_RATE, rate as i32);
            set_i32(a.ctx, cc::SAMPLE_FMT, sf::FLTP);
            (ff.avu.av_channel_layout_default)((a.ctx as *mut u8).add(cc::CH_LAYOUT).cast(), channels as i32);
            set_i64(a.ctx, cc::BIT_RATE, bit_rate);
            set_i32(a.ctx, cc::TIME_BASE, 1);
            set_i32(a.ctx, cc::TIME_BASE + 4, rate as i32);
            const GLOBAL_HEADER: i32 = 0x40_0000;
            set_i32(a.ctx, cc::FLAGS, get_i32(a.ctx, cc::FLAGS) | GLOBAL_HEADER);
            let r = (ff.avc.avcodec_open2)(a.ctx, enc, std::ptr::null_mut());
            if r < 0 {
                return Err(format!("AAC does not support {rate} Hz with {channels} channels ({r})"));
            }
            let size = get_i32(a.ctx, cc::FRAME_SIZE).max(1);
            (a.frame, a.pkt) = ((ff.avu.av_frame_alloc)(), (ff.avc.av_packet_alloc)());
            set_i32(a.frame, fr::NB_SAMPLES, size);
            set_i32(a.frame, fr::FORMAT, sf::FLTP);
            set_i32(a.frame, fr::SAMPLE_RATE, rate as i32);
            (ff.avu.av_channel_layout_default)((a.frame as *mut u8).add(fr::CH_LAYOUT).cast(), channels as i32);
            if (ff.avu.av_frame_get_buffer)(a.frame, 0) < 0 {
                return Err("out of memory".into());
            }
            let (p, n) = (get_ptr(a.ctx, cc::EXTRADATA) as *const u8, get_i32(a.ctx, cc::EXTRADATA_SIZE).max(0) as usize);
            let extradata = if p.is_null() { Vec::new() } else { std::slice::from_raw_parts(p, n).to_vec() };
            a.params = Params { codec: codec::AAC, extradata, rate: rate as i32, channels: channels as i32, frame_size: size, bit_rate, ..Params::default() };
            Ok(a)
        }
    }

    /// Adds samples; packets carry times in samples from the first one.
    pub fn encode(&mut self, samples: &[f32], out: &mut Vec<Packet>) -> Result<(), String> {
        self.pending.extend_from_slice(samples);
        let block = (self.params.frame_size * self.params.channels) as usize;
        while self.pending.len() >= block {
            let rest = self.pending.split_off(block);
            let full = std::mem::replace(&mut self.pending, rest);
            self.send(&full, out)?;
        }
        Ok(())
    }

    pub fn finish(&mut self, out: &mut Vec<Packet>) -> Result<(), String> {
        let ff = ff::get().ok_or("libavcodec is not available")?;
        let last = std::mem::take(&mut self.pending);
        if !last.is_empty() {
            self.send(&last, out)?;
        }
        unsafe {
            (ff.avc.avcodec_send_frame)(self.ctx, std::ptr::null());
            self.drain(ff, out);
        }
        Ok(())
    }

    fn send(&mut self, samples: &[f32], out: &mut Vec<Packet>) -> Result<(), String> {
        let ff = ff::get().ok_or("libavcodec is not available")?;
        let ch = self.params.channels as usize;
        let n = samples.len() / ch;
        unsafe {
            (ff.avu.av_frame_make_writable)(self.frame);
            set_i32(self.frame, fr::NB_SAMPLES, n as i32);
            set_i64(self.frame, fr::PTS, self.sent);
            for c in 0..ch {
                let plane = get_ptr(self.frame, fr::DATA + c * 8) as *mut f32;
                for i in 0..n {
                    *plane.add(i) = samples[i * ch + c];
                }
            }
            self.sent += n as i64;
            let r = (ff.avc.avcodec_send_frame)(self.ctx, self.frame);
            if r < 0 {
                return Err(format!("AAC encoding failed ({r})"));
            }
            self.drain(ff, out);
        }
        Ok(())
    }

    unsafe fn drain(&mut self, ff: &ff::Ff, out: &mut Vec<Packet>) {
        let time = |v: i64| CMTime::new(v, self.params.rate);
        while (ff.avc.avcodec_receive_packet)(self.ctx, self.pkt) >= 0 {
            let (p, n) = (get_ptr(self.pkt, pk::DATA) as *const u8, get_i32(self.pkt, pk::SIZE).max(0) as usize);
            let data = if p.is_null() { Vec::new() } else { std::slice::from_raw_parts(p, n).to_vec() };
            out.push(Packet { data, pts: time(get_i64(self.pkt, pk::PTS)), dts: time(get_i64(self.pkt, pk::DTS)), duration: time(get_i64(self.pkt, pk::DURATION)), key: true });
            (ff.avc.av_packet_unref)(self.pkt);
        }
    }
}
impl Drop for Aac {
    fn drop(&mut self) {
        if let Some(ff) = ff::get() {
            unsafe {
                (ff.avu.av_frame_free)(&mut self.frame);
                (ff.avc.av_packet_free)(&mut self.pkt);
                (ff.avc.avcodec_free_context)(&mut self.ctx);
            }
        }
    }
}
