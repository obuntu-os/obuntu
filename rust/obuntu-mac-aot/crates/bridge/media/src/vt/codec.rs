//! Video decode/encode and pixel conversion on libavcodec/libswscale (dlopen):
//! NVDEC (`*_cuvid`) and VA-API (software decoder + VAAPI device) with a software fallback,
//! NVENC with libx264/libx265 as the fallback encoder.


use super::hw;
use obuntu_bridge_audio::ff::{self, cc, fr, get_i32, get_i64, get_ptr, pk, pix, set_i32, set_i64, set_ptr};
use std::ffi::c_void;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HwMode {
    Auto,
    Never,
    Require,
}

/// A decoded picture, planes copied out of libavcodec.
#[derive(Clone)]
pub struct Frame {
    pub tag: i64,
    pub w: usize,
    pub h: usize,
    pub fmt: i32,
    pub planes: Vec<Vec<u8>>,
    pub strides: Vec<usize>,
    pub key: bool,
}

pub fn plane_dims(fmt: i32, w: usize, h: usize) -> Vec<(usize, usize, usize)> {
    // (width in samples, height, bytes per sample)
    match fmt {
        pix::NV12 | pix::NV21 => vec![(w, h, 1), (w.div_ceil(2) * 2, h.div_ceil(2), 1)],
        pix::YUV420P | pix::YUVJ420P => vec![(w, h, 1), (w.div_ceil(2), h.div_ceil(2), 1), (w.div_ceil(2), h.div_ceil(2), 1)],
        pix::YUV422P | pix::YUVJ422P => vec![(w, h, 1), (w.div_ceil(2), h, 1), (w.div_ceil(2), h, 1)],
        pix::YUV444P => vec![(w, h, 1), (w, h, 1), (w, h, 1)],
        pix::GRAY8 => vec![(w, h, 1)],
        pix::YUV420P10LE => vec![(w, h, 2), (w.div_ceil(2), h.div_ceil(2), 2), (w.div_ceil(2), h.div_ceil(2), 2)],
        pix::P010LE => vec![(w, h, 2), (w.div_ceil(2) * 2, h.div_ceil(2), 2)],
        pix::BGRA | pix::RGBA | pix::ARGB | pix::ABGR | pix::BGR0 | pix::ZRGB => vec![(w * 4, h, 1)],
        pix::RGB24 | pix::BGR24 => vec![(w * 3, h, 1)],
        pix::YUYV422 | pix::UYVY422 => vec![(w * 2, h, 1)],
        _ => vec![],
    }
}

pub struct Decoder {
    ctx: *mut c_void,
    frame: *mut c_void,
    sw: *mut c_void,
    pkt: *mut c_void,
    hw_dev: *mut c_void,
    pub backend: &'static str,
    pub hardware: bool,
}
unsafe impl Send for Decoder {}

unsafe extern "C" fn pick_hw_format(_ctx: *mut c_void, fmts: *const i32) -> i32 {
    let mut p = fmts;
    while *p != pix::NONE {
        if *p == pix::VAAPI {
            return pix::VAAPI;
        }
        p = p.add(1);
    }
    *fmts
}

fn codec_id(idx: usize) -> i32 {
    [ff::codec::H264, ff::codec::HEVC, ff::codec::VP9, ff::codec::AV1][idx]
}

impl Decoder {
    pub fn open(idx: usize, w: i32, h: i32, mode: HwMode) -> Result<Decoder, String> {
        let ff = ff::get().ok_or("libavcodec is not available")?;
        // A small picture is decoded in less time than it takes to set the graphics card up,
        // which a busy one can put off for seconds.
        const SMALL: i64 = 640 * 360;
        let small = w > 0 && h > 0 && w as i64 * h as i64 <= SMALL;
        if small && mode == HwMode::Auto {
            if let Ok(d) = Self::open_one(ff, idx, w, h, "software") {
                return Ok(d);
            }
        }
        let caps = hw::caps();
        // NVIDIA's vp9_cuvid drops/reorders invisible alt-ref superframe timestamps
        // when fed raw VP9 frames without a superframe-split bitstream filter.
        // Prefer Intel VA-API / multi-threaded native vp9 for smooth, frame-accurate VP9.
        let try_nv = mode != HwMode::Never && caps.nvdec[idx] && idx != hw::VP9;
        let try_va = mode != HwMode::Never && caps.vaapi_dec[idx] && caps.vaapi_node.is_some();
        let mut attempts: Vec<&'static str> = Vec::new();
        if try_nv {
            attempts.push("nvdec");
        }
        if try_va {
            attempts.push("vaapi");
        }
        if mode != HwMode::Require {
            attempts.push("software");
        }
        let mut last = String::from("no hardware decoder for this codec");
        for a in attempts {
            match Self::open_one(ff, idx, w, h, a) {
                Ok(d) => return Ok(d),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    pub fn open_one(ff: &ff::Ff, idx: usize, w: i32, h: i32, backend: &'static str) -> Result<Decoder, String> {
        unsafe {
            let codec = match backend {
                "nvdec" => ff.find_decoder_by_name(["h264_cuvid", "hevc_cuvid", "vp9_cuvid", "av1_cuvid"][idx]),
                _ => (ff.avc.avcodec_find_decoder)(codec_id(idx)),
            };
            if codec.is_null() {
                return Err(format!("{backend}: decoder missing"));
            }
            let mut ctx = (ff.avc.avcodec_alloc_context3)(codec);
            if ctx.is_null() {
                return Err("avcodec_alloc_context3 failed".into());
            }
            if w > 0 && h > 0 {
                set_i32(ctx, cc::WIDTH, w);
                set_i32(ctx, cc::HEIGHT, h);
            }
            // Set explicit microsecond timebases so cuvid/vaapi/sw decoders preserve
            // packet tags without "Invalid pkt_timebase, passing timestamps as-is."
            set_i32(ctx, cc::TIME_BASE, 1);
            set_i32(ctx, cc::TIME_BASE + 4, 1_000_000);
            set_i32(ctx, cc::PKT_TIMEBASE, 1);
            set_i32(ctx, cc::PKT_TIMEBASE + 4, 1_000_000);
            let mut hw_dev: *mut c_void = std::ptr::null_mut();
            if backend == "vaapi" {
                let node = hw::caps().vaapi_node.clone().unwrap_or_default();
                let cn = std::ffi::CString::new(node).unwrap_or_default();
                if (ff.avu.av_hwdevice_ctx_create)(&mut hw_dev, ff::HWDEVICE_VAAPI, cn.as_ptr(), std::ptr::null_mut(), 0) < 0 {
                    (ff.avc.avcodec_free_context)(&mut ctx);
                    return Err("vaapi: could not open the device".into());
                }
                set_ptr(ctx, cc::HW_DEVICE_CTX, (ff.avu.av_buffer_ref)(hw_dev));
                let f: unsafe extern "C" fn(*mut c_void, *const i32) -> i32 = pick_hw_format;
                set_ptr(ctx, cc::GET_FORMAT, f as *const c_void);
            }
            if backend == "software" {
                let n = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).min(4) as i32;
                set_i32(ctx, cc::THREAD_COUNT, n);
                set_i32(ctx, cc::THREAD_COUNT + 4, 2); // slice threads: no output delay
            }
            let r = (ff.avc.avcodec_open2)(ctx, codec, std::ptr::null_mut());
            if r < 0 {
                (ff.avc.avcodec_free_context)(&mut ctx);
                if !hw_dev.is_null() {
                    (ff.avu.av_buffer_unref)(&mut hw_dev);
                }
                return Err(format!("{backend}: avcodec_open2 failed ({r})"));
            }
            Ok(Decoder { ctx, frame: (ff.avu.av_frame_alloc)(), sw: (ff.avu.av_frame_alloc)(), pkt: (ff.avc.av_packet_alloc)(), hw_dev, backend, hardware: backend != "software" })
        }
    }

    unsafe fn take_frames(&mut self, ff: &ff::Ff, out: &mut Vec<Frame>) {
        loop {
            let r = (ff.avc.avcodec_receive_frame)(self.ctx, self.frame);
            if r < 0 {
                break;
            }
            let mut f = self.frame;
            if get_i32(f, fr::FORMAT) == pix::VAAPI {
                (ff.avu.av_frame_unref)(self.sw);
                if (ff.avu.av_hwframe_transfer_data)(self.sw, f, 0) < 0 {
                    (ff.avu.av_frame_unref)(self.frame);
                    continue;
                }
                set_i64(self.sw, fr::PTS, get_i64(f, fr::PTS));
                f = self.sw;
            }
            let fmt = get_i32(f, fr::FORMAT);
            let (w, h) = (get_i32(f, fr::WIDTH).max(0) as usize, get_i32(f, fr::HEIGHT).max(0) as usize);
            let dims = plane_dims(fmt, w, h);
            if !dims.is_empty() {
                let mut planes = Vec::new();
                let mut strides = Vec::new();
                for (i, (pw, ph, bps)) in dims.iter().enumerate() {
                    let ls = get_i32((f as *const u8).add(fr::LINESIZE) as *const c_void, i * 4).max(0) as usize;
                    let src = *((f as *const u8).add(fr::DATA + i * 8) as *const *const u8);
                    let row = pw * bps;
                    let mut buf = vec![0u8; row * ph];
                    if !src.is_null() {
                        for y in 0..*ph {
                            std::ptr::copy_nonoverlapping(src.add(y * ls), buf.as_mut_ptr().add(y * row), row.min(ls));
                        }
                    }
                    planes.push(buf);
                    strides.push(row);
                }
                out.push(Frame { tag: get_i64(f, fr::PTS), w, h, fmt, planes, strides, key: get_i32(f, fr::FLAGS) & 2 != 0 });
            }
            (ff.avu.av_frame_unref)(self.frame);
        }
    }

    /// Decode one access unit (Annex B for H.264/HEVC, raw for VP9/AV1). `tag` comes back on the frame.
    pub fn decode(&mut self, data: &[u8], tag: i64, out: &mut Vec<Frame>) -> Result<(), String> {
        let ff = ff::get().ok_or("libavcodec is not available")?;
        unsafe {
            if (ff.avc.av_new_packet)(self.pkt, data.len() as i32) < 0 {
                return Err("out of memory".into());
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), get_ptr(self.pkt, pk::DATA) as *mut u8, data.len());
            // Carry our sequence tag in pkt.pts and leave pkt.dts as AV_NOPTS_VALUE
            // so B-frame / alt-ref reordering uses bitstream POC rather than forcing DTS == PTS.
            set_i64(self.pkt, pk::PTS, tag);
            set_i64(self.pkt, pk::DTS, i64::MIN);
            let mut r = (ff.avc.avcodec_send_packet)(self.ctx, self.pkt);
            if r == ff::EAGAIN {
                // Output queue full: drain ready pictures first, then retry sending the SAME packet.
                self.take_frames(ff, out);
                r = (ff.avc.avcodec_send_packet)(self.ctx, self.pkt);
            }
            (ff.avc.av_packet_unref)(self.pkt);
            if r < 0 && r != ff::EAGAIN {
                return Err(format!("decode error {r}"));
            }
            self.take_frames(ff, out);
        }
        Ok(())
    }

    pub fn flush(&mut self, out: &mut Vec<Frame>) {
        let Some(ff) = ff::get() else { return };
        unsafe {
            (ff.avc.avcodec_send_packet)(self.ctx, std::ptr::null());
            self.take_frames(ff, out);
            (ff.avc.avcodec_flush_buffers)(self.ctx);
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        if let Some(ff) = ff::get() {
            unsafe {
                (ff.avu.av_frame_free)(&mut self.frame);
                (ff.avu.av_frame_free)(&mut self.sw);
                (ff.avc.av_packet_free)(&mut self.pkt);
                (ff.avc.avcodec_free_context)(&mut self.ctx);
                if !self.hw_dev.is_null() {
                    (ff.avu.av_buffer_unref)(&mut self.hw_dev);
                }
            }
        }
    }
}

/// Motion-JPEG frames (webcams) to pictures.
pub struct MjpegDecoder {
    ctx: *mut c_void,
    frame: *mut c_void,
    pkt: *mut c_void,
}
unsafe impl Send for MjpegDecoder {}

impl MjpegDecoder {
    pub fn open() -> Option<MjpegDecoder> {
        let ff = ff::get()?;
        unsafe {
            let codec = (ff.avc.avcodec_find_decoder)(ff::codec::MJPEG);
            if codec.is_null() {
                return None;
            }
            let mut ctx = (ff.avc.avcodec_alloc_context3)(codec);
            if ctx.is_null() || (ff.avc.avcodec_open2)(ctx, codec, std::ptr::null_mut()) < 0 {
                if !ctx.is_null() {
                    (ff.avc.avcodec_free_context)(&mut ctx);
                }
                return None;
            }
            Some(MjpegDecoder { ctx, frame: (ff.avu.av_frame_alloc)(), pkt: (ff.avc.av_packet_alloc)() })
        }
    }
    pub fn decode(&mut self, jpeg: &[u8]) -> Option<Frame> {
        let ff = ff::get()?;
        unsafe {
            if (ff.avc.av_new_packet)(self.pkt, jpeg.len() as i32) < 0 {
                return None;
            }
            std::ptr::copy_nonoverlapping(jpeg.as_ptr(), get_ptr(self.pkt, pk::DATA) as *mut u8, jpeg.len());
            let r = (ff.avc.avcodec_send_packet)(self.ctx, self.pkt);
            (ff.avc.av_packet_unref)(self.pkt);
            if r < 0 {
                return None;
            }
            if (ff.avc.avcodec_receive_frame)(self.ctx, self.frame) < 0 {
                return None;
            }
            let f = self.frame;
            let fmt = get_i32(f, fr::FORMAT);
            let (w, h) = (get_i32(f, fr::WIDTH).max(0) as usize, get_i32(f, fr::HEIGHT).max(0) as usize);
            let dims = plane_dims(fmt, w, h);
            if dims.is_empty() {
                (ff.avu.av_frame_unref)(f);
                return None;
            }
            let mut planes = Vec::new();
            let mut strides = Vec::new();
            for (i, (pw, ph, bps)) in dims.iter().enumerate() {
                let ls = get_i32((f as *const u8).add(fr::LINESIZE) as *const c_void, i * 4).max(0) as usize;
                let src = *((f as *const u8).add(fr::DATA + i * 8) as *const *const u8);
                let row = pw * bps;
                let mut buf = vec![0u8; row * ph];
                for y in 0..*ph {
                    std::ptr::copy_nonoverlapping(src.add(y * ls), buf.as_mut_ptr().add(y * row), row.min(ls));
                }
                planes.push(buf);
                strides.push(row);
            }
            (ff.avu.av_frame_unref)(f);
            Some(Frame { tag: 0, w, h, fmt, planes, strides, key: true })
        }
    }
}
impl Drop for MjpegDecoder {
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

// ---------------------------------------------------------------- bitstream helpers

/// Convert length-prefixed NAL units (AVCC / HVCC samples) to Annex B; optionally prepend `headers`
/// (already Annex B parameter sets).
pub fn avcc_to_annexb(sample: &[u8], nal_len: usize, headers: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(sample.len() + headers.len() + 16);
    out.extend_from_slice(headers);
    let mut p = 0;
    while p + nal_len <= sample.len() {
        let mut l = 0usize;
        for i in 0..nal_len {
            l = (l << 8) | sample[p + i] as usize;
        }
        p += nal_len;
        if l == 0 || p + l > sample.len() {
            break;
        }
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(&sample[p..p + l]);
        p += l;
    }
    out
}

/// Split an Annex B stream into NAL units (without start codes).
pub fn split_annexb(d: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= d.len() {
        if d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::new();
    for (k, &s) in starts.iter().enumerate() {
        let mut e = if k + 1 < starts.len() { starts[k + 1] - 3 } else { d.len() };
        while e > s && d[e - 1] == 0 {
            e -= 1;
        }
        if e > s {
            out.push(&d[s..e]);
        }
    }
    out
}

/// True when a sample (length-prefixed) holds an IDR / key picture.
pub fn is_key_avcc(sample: &[u8], nal_len: usize, hevc: bool) -> bool {
    let mut p = 0;
    while p + nal_len < sample.len() {
        let mut l = 0usize;
        for i in 0..nal_len {
            l = (l << 8) | sample[p + i] as usize;
        }
        p += nal_len;
        if p >= sample.len() {
            break;
        }
        let t = if hevc { (sample[p] >> 1) & 0x3f } else { sample[p] & 0x1f };
        if (!hevc && t == 5) || (hevc && (16..=21).contains(&t)) {
            return true;
        }
        p += l;
    }
    false
}

// ---------------------------------------------------------------- pixel conversion

pub struct Scaler {
    ctx: *mut c_void,
    key: (i32, usize, usize, i32, usize, usize, (bool, bool, Option<i32>)),
    /// `SWS_CS_*` of the YCbCr side; chosen by picture size when not set.
    pub matrix: Option<i32>,
}
unsafe impl Send for Scaler {}

impl Scaler {
    pub fn new() -> Scaler {
        Scaler { ctx: std::ptr::null_mut(), key: (0, 0, 0, 0, 0, 0, (false, false, None)), matrix: None }
    }

    /// Convert/scale `src` planes into the `dst` planes. Returns false when libswscale is absent
    /// or the formats are unknown.
    #[allow(clippy::too_many_arguments)]
    pub fn convert(&mut self, src: &[(*const u8, usize)], sfmt: i32, sw: usize, sh: usize, dst: &[(*mut u8, usize)], dfmt: i32, dw: usize, dh: usize, full_range_out: bool) -> bool {
        self.convert_ranges(src, sfmt, matches!(sfmt, pix::YUVJ420P | pix::YUVJ422P | pix::YUVJ444P), sw, sh, dst, dfmt, dw, dh, full_range_out)
    }

    /// As [`Self::convert`], for sources whose range their format does not tell.
    #[allow(clippy::too_many_arguments)]
    pub fn convert_ranges(&mut self, src: &[(*const u8, usize)], sfmt: i32, src_full: bool, sw: usize, sh: usize, dst: &[(*mut u8, usize)], dfmt: i32, dw: usize, dh: usize, full_range_out: bool) -> bool {
        let Some(ff) = ff::get() else { return false };
        let Some(sws) = ff.sws.as_ref() else { return false };
        let key = (sfmt, sw, sh, dfmt, dw, dh, (src_full, full_range_out, self.matrix));
        unsafe {
            if self.ctx.is_null() || self.key != key {
                if !self.ctx.is_null() {
                    (sws.sws_freeContext)(self.ctx);
                }
                // SWS_BICUBIC = 4, SWS_ACCURATE_RND (0x40000) keeps output exact for same-size conversions
                self.ctx = (sws.sws_getContext)(sw as i32, sh as i32, sfmt, dw as i32, dh as i32, dfmt, 4, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
                self.key = key;
                if self.ctx.is_null() {
                    return false;
                }
                let cs = self.matrix.unwrap_or(if sh >= 720 { 1 } else { 5 }); // BT.709 for HD, BT.601 below
                let table = (sws.sws_getCoefficients)(cs);
                (sws.sws_setColorspaceDetails)(self.ctx, table, src_full as i32, table, full_range_out as i32, 0, 1 << 16, 1 << 16);
            }
            let mut sp: [*const u8; 4] = [std::ptr::null(); 4];
            let mut ss = [0i32; 4];
            for (i, (p, s)) in src.iter().enumerate().take(4) {
                sp[i] = *p;
                ss[i] = *s as i32;
            }
            let mut dp: [*mut u8; 4] = [std::ptr::null_mut(); 4];
            let mut ds = [0i32; 4];
            for (i, (p, s)) in dst.iter().enumerate().take(4) {
                dp[i] = *p;
                ds[i] = *s as i32;
            }
            (sws.sws_scale)(self.ctx, sp.as_ptr(), ss.as_ptr(), 0, sh as i32, dp.as_ptr(), ds.as_ptr()) > 0
        }
    }
}

impl Drop for Scaler {
    fn drop(&mut self) {
        if let (Some(ff), false) = (ff::get(), self.ctx.is_null()) {
            if let Some(sws) = ff.sws.as_ref() {
                unsafe { (sws.sws_freeContext)(self.ctx) };
            }
        }
    }
}

// ---------------------------------------------------------------- encoder

pub struct EncPacket {
    pub data: Vec<u8>,
    pub pts: i64,
    pub dts: i64,
    pub key: bool,
}

pub struct Encoder {
    ctx: *mut c_void,
    frame: *mut c_void,
    pkt: *mut c_void,
    pub backend: &'static str,
    pub hardware: bool,
    pub extradata: Vec<u8>,
    pub w: usize,
    pub h: usize,
    pub pix_fmt: i32,
    /// The peak rate follows the average rate when that changes.
    follow_rate: bool,
}
unsafe impl Send for Encoder {}

pub struct EncodeParams {
    pub bitrate: i64,
    pub fps: f64,
    pub gop: i32,
    pub b_frames: i32,
    pub realtime: bool,
    pub profile: Option<&'static str>,
    pub level: Option<String>,
    /// Peak rate in bits per second over a window of `seconds`.
    pub peak: Option<(i64, f64)>,
    pub qp: (Option<i32>, Option<i32>),
    /// libavutil colour description: primaries, transfer, matrix.
    pub color: [Option<i64>; 3],
}

/// Seconds of data a live stream may send at once.
const LIVE_WINDOW: f64 = 0.5;

/// Limits the encoder to `bits` per second, averaged over `seconds`.
unsafe fn set_peak(ff: &ff::Ff, ctx: *mut c_void, bits: i64, seconds: f64) {
    ff.opt_int(ctx, "maxrate", bits);
    ff.opt_int(ctx, "bufsize", (bits as f64 * seconds) as i64);
}

impl Encoder {
    pub fn open(idx: usize, w: usize, h: usize, p: &EncodeParams, mode: HwMode) -> Result<Encoder, String> {
        let ff = ff::get().ok_or("libavcodec is not available")?;
        let caps = hw::caps();
        let mut attempts: Vec<(&'static str, &'static str)> = Vec::new();
        if mode != HwMode::Never && caps.nvenc[idx] {
            attempts.push(("nvenc", ["h264_nvenc", "hevc_nvenc", "", "av1_nvenc"][idx]));
        }
        if mode != HwMode::Require {
            attempts.push(("software", ["libx264", "libx265", "libvpx-vp9", "libsvtav1"][idx]));
        }
        let mut last = String::from("no hardware encoder for this codec");
        for (b, n) in attempts {
            if n.is_empty() {
                continue;
            }
            match Self::open_one(ff, w, h, p, b, n) {
                Ok(e) => return Ok(e),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    fn open_one(ff: &ff::Ff, w: usize, h: usize, p: &EncodeParams, backend: &'static str, name: &str) -> Result<Encoder, String> {
        unsafe {
            let codec = ff.find_encoder_by_name(name);
            if codec.is_null() {
                return Err(format!("{name}: encoder missing"));
            }
            let mut ctx = (ff.avc.avcodec_alloc_context3)(codec);
            if ctx.is_null() {
                return Err("avcodec_alloc_context3 failed".into());
            }
            let fps = p.fps.clamp(1.0, 240.0).round() as i32;
            set_i32(ctx, cc::WIDTH, w as i32);
            set_i32(ctx, cc::HEIGHT, h as i32);
            // libx265 takes planar pictures only.
            let pf = if name == "libx265" { pix::YUV420P } else { pix::NV12 };
            set_i32(ctx, cc::PIX_FMT, pf);
            set_i32(ctx, cc::TIME_BASE, 1);
            set_i32(ctx, cc::TIME_BASE + 4, fps);
            set_i32(ctx, cc::FRAMERATE, fps);
            set_i32(ctx, cc::FRAMERATE + 4, 1);
            set_i64(ctx, cc::BIT_RATE, p.bitrate.max(100_000));
            set_i32(ctx, cc::GOP_SIZE, p.gop.max(1));
            set_i32(ctx, cc::MAX_B_FRAMES, p.b_frames.max(0));
            set_i32(ctx, cc::FLAGS, get_i32(ctx, cc::FLAGS) | 0x400000); // GLOBAL_HEADER
            // A live stream has to stay near its rate from one second to the next.
            let follow_rate = p.realtime && p.peak.is_none();
            if let Some((bits, seconds)) = p.peak.or(follow_rate.then(|| (p.bitrate.max(100_000), LIVE_WINDOW))) {
                set_peak(ff, ctx, bits, seconds);
            }
            if let Some(min) = p.qp.0 {
                set_i32(ctx, cc::QMIN, min);
            }
            if let Some(max) = p.qp.1 {
                set_i32(ctx, cc::QMAX, max);
            }
            for (name, v) in ["color_primaries", "color_trc", "colorspace"].iter().zip(p.color) {
                if let Some(v) = v {
                    ff.opt_int(ctx, name, v);
                }
            }
            let priv_ = get_ptr(ctx, cc::PRIV_DATA);
            if !priv_.is_null() {
                if let Some(profile) = p.profile {
                    ff.opt(priv_, "profile", profile);
                }
                if let Some(level) = &p.level {
                    ff.opt(priv_, "level", level);
                }
                match backend {
                    "nvenc" => {
                        ff.opt(priv_, "preset", if p.realtime { "p1" } else { "p4" });
                        if p.realtime {
                            ff.opt(priv_, "tune", "ull");
                            ff.opt_int(priv_, "zerolatency", 1);
                        }
                        ff.opt(priv_, "rc", "cbr");
                        ff.opt_int(priv_, "forced-idr", 1);
                    }
                    _ => {
                        // "ultrafast" turns off the tools that make a stream Main or High profile.
                        let fastest = if matches!(p.profile, Some("main" | "high")) { "superfast" } else { "ultrafast" };
                        ff.opt(priv_, "preset", if p.realtime { fastest } else { "veryfast" });
                        if p.realtime {
                            ff.opt(priv_, "tune", "zerolatency");
                        }
                        if name == "libx265" {
                            // It reports to the app's terminal by default.
                            ff.opt(priv_, "x265-params", "log-level=error");
                        }
                    }
                }
            }
            let r = (ff.avc.avcodec_open2)(ctx, codec, std::ptr::null_mut());
            if r < 0 {
                (ff.avc.avcodec_free_context)(&mut ctx);
                return Err(format!("{name}: avcodec_open2 failed ({r})"));
            }
            let ed_n = get_i32(ctx, cc::EXTRADATA_SIZE).max(0) as usize;
            let ed_p = get_ptr(ctx, cc::EXTRADATA) as *const u8;
            let extradata = if ed_p.is_null() || ed_n == 0 { Vec::new() } else { std::slice::from_raw_parts(ed_p, ed_n).to_vec() };
            let frame = (ff.avu.av_frame_alloc)();
            set_i32(frame, fr::WIDTH, w as i32);
            set_i32(frame, fr::HEIGHT, h as i32);
            set_i32(frame, fr::FORMAT, pf);
            if (ff.avu.av_frame_get_buffer)(frame, 32) < 0 {
                (ff.avc.avcodec_free_context)(&mut ctx);
                return Err("av_frame_get_buffer failed".into());
            }
            Ok(Encoder { ctx, frame, pkt: (ff.avc.av_packet_alloc)(), backend, hardware: backend != "software", extradata, w, h, pix_fmt: pf, follow_rate })
        }
    }

    /// Plane pointers and strides of the frame (in `pix_fmt`) the next `encode` sends.
    pub fn frame_planes(&mut self) -> Vec<(*mut u8, usize)> {
        let Some(ff) = ff::get() else { return Vec::new() };
        let planes = plane_dims(self.pix_fmt, self.w, self.h).len();
        unsafe {
            (ff.avu.av_frame_make_writable)(self.frame);
            let f = self.frame as *const u8;
            (0..planes).map(|i| (*(f.add(fr::DATA + i * 8) as *const *mut u8), get_i32(self.frame, fr::LINESIZE + i * 4) as usize)).collect()
        }
    }

    /// Changes the target rate; the encoders pick it up with the next frame.
    pub fn set_bitrate(&mut self, bits_per_second: i64) {
        let rate = bits_per_second.max(100_000);
        unsafe {
            set_i64(self.ctx, cc::BIT_RATE, rate);
            if let (true, Some(ff)) = (self.follow_rate, ff::get()) {
                set_peak(ff, self.ctx, rate, LIVE_WINDOW);
            }
        }
    }

    pub fn encode(&mut self, tag: i64, force_key: bool, out: &mut Vec<EncPacket>) -> Result<(), String> {
        let ff = ff::get().ok_or("libavcodec is not available")?;
        unsafe {
            set_i64(self.frame, fr::PTS, tag);
            set_i32(self.frame, fr::PICT_TYPE, if force_key { 1 } else { 0 });
            set_i32(self.frame, fr::FLAGS, if force_key { 2 } else { 0 });
            let r = (ff.avc.avcodec_send_frame)(self.ctx, self.frame);
            if r < 0 && r != ff::EAGAIN {
                return Err(format!("encode error {r}"));
            }
            self.drain(ff, out);
        }
        Ok(())
    }

    unsafe fn drain(&mut self, ff: &ff::Ff, out: &mut Vec<EncPacket>) {
        loop {
            if (ff.avc.avcodec_receive_packet)(self.ctx, self.pkt) < 0 {
                break;
            }
            let n = get_i32(self.pkt, pk::SIZE).max(0) as usize;
            let d = get_ptr(self.pkt, pk::DATA) as *const u8;
            out.push(EncPacket { data: if d.is_null() { Vec::new() } else { std::slice::from_raw_parts(d, n).to_vec() }, pts: get_i64(self.pkt, pk::PTS), dts: get_i64(self.pkt, pk::DTS), key: get_i32(self.pkt, pk::FLAGS) & ff::PKT_FLAG_KEY != 0 });
            (ff.avc.av_packet_unref)(self.pkt);
        }
    }

    pub fn flush(&mut self, out: &mut Vec<EncPacket>) {
        let Some(ff) = ff::get() else { return };
        unsafe {
            (ff.avc.avcodec_send_frame)(self.ctx, std::ptr::null());
            self.drain(ff, out);
        }
    }
}

impl Drop for Encoder {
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

// ---------------------------------------------------------------- JPEG

/// Encode a picture as baseline JPEG (quality ~ 1..=31, lower is better; 3 is high quality).
pub fn jpeg_encode(f: &Frame, qscale: i32, sc: &mut Scaler) -> Option<Vec<u8>> {
    let ff = ff::get()?;
    let (w, h) = (f.w, f.h);
    // to full-range 4:2:0
    let dims = plane_dims(pix::YUVJ420P, w, h);
    let mut bufs: Vec<Vec<u8>> = dims.iter().map(|(pw, ph, b)| vec![0u8; pw * b * ph]).collect();
    let src: Vec<(*const u8, usize)> = f.planes.iter().zip(f.strides.iter()).map(|(p, s)| (p.as_ptr(), *s)).collect();
    let dst: Vec<(*mut u8, usize)> = bufs.iter_mut().zip(dims.iter()).map(|(b, (pw, _, bps))| (b.as_mut_ptr(), pw * bps)).collect();
    if !sc.convert(&src, f.fmt, w, h, &dst, pix::YUVJ420P, w, h, true) {
        return None;
    }
    unsafe {
        let codec = (ff.avc.avcodec_find_encoder)(ff::codec::MJPEG);
        if codec.is_null() {
            return None;
        }
        let mut ctx = (ff.avc.avcodec_alloc_context3)(codec);
        set_i32(ctx, cc::WIDTH, w as i32);
        set_i32(ctx, cc::HEIGHT, h as i32);
        set_i32(ctx, cc::PIX_FMT, pix::YUVJ420P);
        set_i32(ctx, cc::TIME_BASE, 1);
        set_i32(ctx, cc::TIME_BASE + 4, 25);
        set_i32(ctx, cc::FLAGS, get_i32(ctx, cc::FLAGS) | 2); // QSCALE
        set_i32(ctx, 420, 118 * qscale.clamp(1, 31)); // global_quality = FF_QP2LAMBDA * qscale
        if (ff.avc.avcodec_open2)(ctx, codec, std::ptr::null_mut()) < 0 {
            (ff.avc.avcodec_free_context)(&mut ctx);
            return None;
        }
        let mut frame = (ff.avu.av_frame_alloc)();
        set_i32(frame, fr::WIDTH, w as i32);
        set_i32(frame, fr::HEIGHT, h as i32);
        set_i32(frame, fr::FORMAT, pix::YUVJ420P);
        if (ff.avu.av_frame_get_buffer)(frame, 32) < 0 {
            (ff.avu.av_frame_free)(&mut frame);
            (ff.avc.avcodec_free_context)(&mut ctx);
            return None;
        }
        for (i, (pw, ph, _)) in dims.iter().enumerate() {
            let ls = get_i32((frame as *const u8).add(fr::LINESIZE) as *const c_void, i * 4) as usize;
            let d = *((frame as *const u8).add(fr::DATA + i * 8) as *const *mut u8);
            for y in 0..*ph {
                std::ptr::copy_nonoverlapping(bufs[i].as_ptr().add(y * pw), d.add(y * ls), *pw);
            }
        }
        set_i64(frame, fr::PTS, 0);
        let mut out = None;
        let mut pkt = (ff.avc.av_packet_alloc)();
        if (ff.avc.avcodec_send_frame)(ctx, frame) >= 0 && (ff.avc.avcodec_receive_packet)(ctx, pkt) >= 0 {
            let n = get_i32(pkt, pk::SIZE).max(0) as usize;
            let d = get_ptr(pkt, pk::DATA) as *const u8;
            out = Some(std::slice::from_raw_parts(d, n).to_vec());
        }
        (ff.avc.av_packet_free)(&mut pkt);
        (ff.avu.av_frame_free)(&mut frame);
        (ff.avc.avcodec_free_context)(&mut ctx);
        out
    }
}

/// Mirror a picture left-to-right in place (packed and planar 8-bit formats).
pub fn flip_horizontal(f: &mut Frame) {
    let (w, h) = (f.w, f.h);
    match f.fmt {
        pix::BGRA | pix::RGBA | pix::ARGB | pix::ABGR | pix::BGR0 | pix::ZRGB | pix::RGB0 => {
            let stride = f.strides[0];
            for y in 0..h {
                let row = &mut f.planes[0][y * stride..y * stride + w * 4];
                for x in 0..w / 2 {
                    for c in 0..4 {
                        row.swap(x * 4 + c, (w - 1 - x) * 4 + c);
                    }
                }
            }
        }
        pix::RGB24 | pix::BGR24 => {
            let stride = f.strides[0];
            for y in 0..h {
                let row = &mut f.planes[0][y * stride..y * stride + w * 3];
                for x in 0..w / 2 {
                    for c in 0..3 {
                        row.swap(x * 3 + c, (w - 1 - x) * 3 + c);
                    }
                }
            }
        }
        pix::YUYV422 | pix::UYVY422 => {
            let stride = f.strides[0];
            let (y0, y1) = if f.fmt == pix::YUYV422 { (0, 2) } else { (1, 3) };
            for y in 0..h {
                let row = &mut f.planes[0][y * stride..y * stride + w * 2];
                let pairs = w / 2;
                for x in 0..pairs / 2 {
                    for c in 0..4 {
                        row.swap(x * 4 + c, (pairs - 1 - x) * 4 + c);
                    }
                }
                for x in 0..pairs {
                    row.swap(x * 4 + y0, x * 4 + y1);
                }
            }
        }
        pix::NV12 | pix::NV21 => {
            let s0 = f.strides[0];
            for y in 0..h {
                f.planes[0][y * s0..y * s0 + w].reverse();
            }
            let s1 = f.strides[1];
            let cw = w / 2;
            for y in 0..h / 2 {
                let row = &mut f.planes[1][y * s1..y * s1 + cw * 2];
                for x in 0..cw / 2 {
                    row.swap(x * 2, (cw - 1 - x) * 2);
                    row.swap(x * 2 + 1, (cw - 1 - x) * 2 + 1);
                }
            }
        }
        pix::YUV420P | pix::YUVJ420P | pix::YUV422P | pix::YUVJ422P | pix::YUV444P | pix::GRAY8 => {
            let dims = plane_dims(f.fmt, w, h);
            for (i, (pw, ph, _)) in dims.iter().enumerate() {
                let s = f.strides[i];
                for y in 0..*ph {
                    f.planes[i][y * s..y * s + pw].reverse();
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod picture_tests {
    use super::*;

    #[test]
    fn horizontal_flip_for_packed_and_planar() {
        let mut f = Frame { tag: 0, w: 4, h: 1, fmt: pix::BGRA, planes: vec![(0u8..16).collect()], strides: vec![16], key: true };
        flip_horizontal(&mut f);
        assert_eq!(f.planes[0], vec![12, 13, 14, 15, 8, 9, 10, 11, 4, 5, 6, 7, 0, 1, 2, 3]);
        let mut y = Frame { tag: 0, w: 4, h: 2, fmt: pix::NV12, planes: vec![vec![1, 2, 3, 4, 5, 6, 7, 8], vec![10, 11, 20, 21]], strides: vec![4, 4], key: true };
        flip_horizontal(&mut y);
        assert_eq!(y.planes[0], vec![4, 3, 2, 1, 8, 7, 6, 5]);
        assert_eq!(y.planes[1], vec![20, 21, 10, 11]);
        let mut u = Frame { tag: 0, w: 4, h: 1, fmt: pix::YUYV422, planes: vec![vec![1, 100, 2, 200, 3, 101, 4, 201]], strides: vec![8], key: true };
        flip_horizontal(&mut u);
        assert_eq!(u.planes[0], vec![4, 101, 3, 201, 2, 100, 1, 200]);
    }

    #[test]
    fn jpeg_round_trip_keeps_the_picture() {
        if ff::get().and_then(|f| f.sws.as_ref()).is_none() {
            eprintln!("SKIP jpeg: libavcodec/libswscale unavailable");
            return;
        }
        let (w, h) = (64usize, 48usize);
        let mut px = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let o = (y * w + x) * 4;
                px[o..o + 4].copy_from_slice(&[(x * 4) as u8, (y * 5) as u8, 120, 255]);
            }
        }
        let f = Frame { tag: 0, w, h, fmt: pix::BGRA, planes: vec![px.clone()], strides: vec![w * 4], key: true };
        let jpg = jpeg_encode(&f, 3, &mut Scaler::new()).expect("jpeg");
        assert_eq!(&jpg[..2], &[0xFF, 0xD8]);
        assert_eq!(&jpg[jpg.len() - 2..], &[0xFF, 0xD9]);
        let dec = MjpegDecoder::open().unwrap().decode(&jpg).unwrap();
        assert_eq!((dec.w, dec.h), (w, h));
        // back to BGRA and compare
        let mut back = vec![0u8; w * h * 4];
        let src: Vec<(*const u8, usize)> = dec.planes.iter().zip(dec.strides.iter()).map(|(p, s)| (p.as_ptr(), *s)).collect();
        assert!(Scaler::new().convert(&src, dec.fmt, w, h, &[(back.as_mut_ptr(), w * 4)], pix::BGRA, w, h, true));
        let mut se = 0f64;
        for (a, b) in px.chunks(4).zip(back.chunks(4)) {
            for c in 0..3 {
                let d = a[c] as f64 - b[c] as f64;
                se += d * d;
            }
        }
        let psnr = 10.0 * (255.0f64 * 255.0 / (se / (w * h * 3) as f64).max(1e-9)).log10();
        assert!(psnr > 30.0, "jpeg PSNR {psnr}");
    }
}
