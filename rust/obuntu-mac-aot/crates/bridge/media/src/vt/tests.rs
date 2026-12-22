//! Decoding and encoding generated clips, compared with ffmpeg's own output.

use super::codec::{self, Decoder};
use super::compress::*;
use super::decompress::*;
use super::props::*;
use super::transfer::*;
use super::*;
use crate::format::{self, CMVideoFormatDescriptionCreate, CODEC_H264};
use crate::obj::lock;
use crate::sample::{self, Timing};
use crate::time::CMTime;
use crate::block;
use obuntu_bridge_audio::ff::{self, Demux};
use std::process::Command;
use std::sync::Mutex;


fn tmpdir() -> String {
    let p = format!("{}/obuntu-vt-{}", std::env::temp_dir().display(), std::process::id());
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
        let (pw, ph) = if cv::plane_count(img) > 0 { (0, cv::plane_height(img, i)) } else { (w, h) };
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
    let st = d.streams.iter().find(|s| s.kind == ff::MediaKind::Video).unwrap().clone();
    assert_eq!(st.codec_id, ff::codec::H264);
    let atom = cf::data_new(&st.extradata);
    let ak = cf::str_new("avcC");
    let atoms = cf::dict_from(&[ak], &[atom]);
    let ek = cf::str_new("SampleDescriptionExtensionAtoms");
    let ext = cf::dict_from(&[ek], &[atoms]);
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
    let k = cf::str_new("PixelFormatType");
    let v = cf::num_i64(fmt as i64);
    cf::dict_from(&[k], &[v])
}
fn spec_dict(key: &str, v: bool) -> CFTypeRef {
    let k = cf::str_new(key);
    cf::dict_from(&[k], &[cf::num_bool(v)])
}

fn decode_all(desc: CFTypeRef, samples: &[CFTypeRef], spec: CFTypeRef, fmt: u32) -> (Vec<Captured>, bool) {
    let sink: Box<Sink> = Box::new(Mutex::new(Vec::new()));
    let rec = CallbackRecord { func: dec_out as *const () as u64, refcon: &*sink as *const Sink as u64 };
    let mut sess = std::ptr::null();
    unsafe {
        assert_eq!(VTDecompressionSessionCreate(std::ptr::null(), desc, spec, pix_dict(fmt), &rec, &mut sess), 0);
        for (i, sb) in samples.iter().enumerate() {
            let mut info = 0u32;
            assert_eq!(VTDecompressionSessionDecodeFrame(sess, *sb, 0, i as u64, &mut info), 0, "frame {i}");
        }
        assert_eq!(VTDecompressionSessionWaitForAsynchronousFrames(sess), 0);
        let mut hwv = std::ptr::null();
        let key = cf::str_new("UsingHardwareAcceleratedVideoDecoder");
        assert_eq!(VTSessionCopyProperty(sess, key, std::ptr::null(), &mut hwv), 0);
        let hardware = cf::bool_of(hwv);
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
    if ff::get().is_none() {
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
    if ff::get().is_none() {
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
    let Some(ffl) = ff::get() else {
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
    if ff::get().is_none() || ff::get().and_then(|f| f.sws.as_ref()).is_none() {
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
        assert_eq!(VTCompressionSessionCreate(std::ptr::null(), w as i32, h as i32, CODEC_H264, spec, std::ptr::null(), std::ptr::null(), enc_out as *const () as u64, &*sink as *const _ as u64, &mut sess), 0);
        let set = |k: &str, v: CFTypeRef| {
            let kk = cf::str_new(k);
            assert_eq!(VTSessionSetProperty(sess, kk, v), 0);
        };
        set("AverageBitRate", cf::num_i64(1_500_000));
        set("ExpectedFrameRate", cf::num_i64(15));
        set("MaxKeyFrameInterval", cf::num_i64(10));
        set("AllowFrameReordering", cf::num_bool(false));
        set("RealTime", cf::num_bool(true));
        assert_eq!(VTCompressionSessionPrepareToEncodeFrames(sess), 0);
        let mut hwv = std::ptr::null();
        let key = cf::str_new("UsingHardwareAcceleratedVideoEncoder");
        assert_eq!(VTSessionCopyProperty(sess, key, std::ptr::null(), &mut hwv), 0);
        assert_eq!(cf::bool_of(hwv), hardware, "UsingHardwareAcceleratedVideoEncoder");
        let mut sources = Vec::new();
        for i in 0..n {
            let px = source_frame(i, w, h);
            let img = cv::create_with_planes(w, h, cv::PF_BGRA, &[(&px, w * 4)]);
            assert!(!img.is_null());
            let mut info = 0u32;
            assert_eq!(VTCompressionSessionEncodeFrame(sess, img, CMTime::new(i as i64, 15), CMTime::new(1, 15), std::ptr::null(), i as u64, 0, &mut info), 0, "encode frame {i}");
            sources.push(px);
        }
        assert_eq!(VTCompressionSessionCompleteFrames(sess), 0);
        VTCompressionSessionInvalidate(sess);
        let out = std::mem::take(&mut *lock(&sink));
        assert_eq!(out.len(), n, "encoded sample count");
        let mut keys = 0;
        for (i, (sb, refcon)) in out.iter().enumerate() {
            assert_eq!(*refcon, i as u64);
            let t = sample::pts(*sb);
            assert!((t.seconds() - i as f64 / 15.0).abs() < 1e-6);
            let arr = sample::CMSampleBufferGetSampleAttachmentsArray(*sb, 0);
            let not_sync = if arr.is_null() { false } else { !cf::dict_get(cf::arr_get(arr, 0), cf::str_new("NotSync")).is_null() };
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
    if ff::get().is_none() {
        eprintln!("SKIP VT encode: libavcodec 62 not available");
        return;
    }
    encode_round_trip(false);
}

#[test]
fn encode_nvenc_round_trip() {
    if ff::get().is_none() || !hw::caps().nvenc[hw::H264] {
        eprintln!("SKIP VT NVENC: no NVENC H.264 encoder on this machine");
        return;
    }
    encode_round_trip(true);
}

#[test]
fn pixel_transfer_scales_and_converts() {
    if ff::get().and_then(|f| f.sws.as_ref()).is_none() {
        eprintln!("SKIP VT pixel transfer: libswscale not available");
        return;
    }
    let (w, h) = (64usize, 48usize);
    let mut px = vec![0u8; w * h * 4];
    for p in px.chunks_mut(4) {
        p.copy_from_slice(&[200, 100, 50, 255]); // B G R A
    }
    let src = cv::create_with_planes(w, h, cv::PF_BGRA, &[(&px, w * 4)]);
    let dst = cv::create_with_planes(32, 24, cv::PF_BGRA, &[(&vec![0u8; 32 * 24 * 4], 32 * 4)]);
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

// --- session behaviour ---

fn text(s: &str) -> CFTypeRef {
    cf::str_new(s)
}
fn compression(codec: u32, spec: CFTypeRef, sink: &Mutex<Vec<(CFTypeRef, u64)>>, w: usize, h: usize) -> CFTypeRef {
    let mut sess = std::ptr::null();
    let r = unsafe { VTCompressionSessionCreate(std::ptr::null(), w as i32, h as i32, codec, spec, std::ptr::null(), std::ptr::null(), enc_out as *const () as u64, sink as *const _ as u64, &mut sess) };
    assert_eq!(r, 0);
    sess
}
fn encode(sess: CFTypeRef, i: usize, w: usize, h: usize, px: &[u8], options: CFTypeRef) {
    let img = cv::create_with_planes(w, h, cv::PF_BGRA, &[(px, w * 4)]);
    let mut info = 9;
    assert_eq!(unsafe { VTCompressionSessionEncodeFrame(sess, img, CMTime::new(i as i64, 30), CMTime::new(1, 30), options, i as u64, 0, &mut info) }, 0);
    assert_eq!(info, 0);
    cv::release(img);
}
/// Detailed moving content that needs all the bits it can get.
fn noise(i: usize, w: usize, h: usize) -> Vec<u8> {
    let mut x = 0x9e37_79b9u32.wrapping_mul(i as u32 + 1) | 1;
    (0..w * h * 4)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}
fn sizes(sink: &Mutex<Vec<(CFTypeRef, u64)>>) -> usize {
    let out = std::mem::take(&mut *lock(sink));
    let total = out.iter().map(|(s, _)| unsafe { sample::CMSampleBufferGetTotalSampleSize(*s) }).sum();
    out.into_iter().for_each(|(s, _)| cf::release(s));
    total
}

#[test]
fn bitrate_changes_take_effect_while_encoding() {
    if ff::get().is_none() {
        eprintln!("SKIP: libavcodec 62 not available");
        return;
    }
    let (w, h) = (320, 240);
    let sink = Mutex::new(Vec::new());
    let sess = compression(CODEC_H264, spec_dict("EnableHardwareAcceleratedVideoEncoder", false), &sink, w, h);
    let set = |k: &str, v: CFTypeRef| assert_eq!(unsafe { VTSessionSetProperty(sess, text(k), v) }, 0, "{k}");
    set("RealTime", cf::num_bool(true));
    set("ExpectedFrameRate", cf::num_i64(30));
    set("AverageBitRate", cf::num_i64(4_000_000));
    (0..60).for_each(|i| encode(sess, i, w, h, &noise(i, w, h), std::ptr::null()));
    let high = sizes(&sink);
    set("AverageBitRate", cf::num_i64(500_000));
    (60..90).for_each(|i| encode(sess, i, w, h, &noise(i, w, h), std::ptr::null()));
    sizes(&sink); // the rate controller settles
    (90..150).for_each(|i| encode(sess, i, w, h, &noise(i, w, h), std::ptr::null()));
    let low = sizes(&sink);
    assert!(low * 3 < high, "2 s at 4 Mbit/s: {high} bytes, 2 s at 0.5 Mbit/s: {low} bytes");
    cf::release(sess);
}

#[test]
fn key_frames_come_when_asked_and_on_schedule() {
    if ff::get().is_none() {
        eprintln!("SKIP: libavcodec 62 not available");
        return;
    }
    let (w, h) = (160, 120);
    let sink = Mutex::new(Vec::new());
    let sess = compression(CODEC_H264, spec_dict("EnableHardwareAcceleratedVideoEncoder", false), &sink, w, h);
    unsafe {
        VTSessionSetProperty(sess, text("RealTime"), cf::num_bool(true));
        // Half a second at 30 fps: every 15 frames, sooner than the frame-count limit.
        VTSessionSetProperty(sess, text("MaxKeyFrameIntervalDuration"), cf::num_f64(0.5));
        VTSessionSetProperty(sess, text("MaxKeyFrameInterval"), cf::num_i64(1000));
    }
    let force = spec_dict("ForceKeyFrame", true);
    (0..20).for_each(|i| encode(sess, i, w, h, &source_frame(i, w, h), if i == 5 { force } else { std::ptr::null() }));
    let keys: Vec<u64> = lock(&sink)
        .iter()
        .filter(|(s, _)| unsafe { sample::CMSampleBufferGetSampleAttachmentsArray(*s, 0) }.is_null())
        .map(|(_, i)| *i)
        .collect();
    assert_eq!(keys, [0, 5]);
    sizes(&sink);
    // 15 frames after the forced one.
    encode(sess, 20, w, h, &source_frame(20, w, h), std::ptr::null());
    assert!(unsafe { sample::CMSampleBufferGetSampleAttachmentsArray(lock(&sink)[0].0, 0) }.is_null());
    cf::release(sess);
}

#[test]
fn hevc_round_trip_describes_the_picture() {
    if ff::get().is_none_or(|f| f.find_encoder_by_name("libx265").is_null()) {
        eprintln!("SKIP: libx265 not available");
        return;
    }
    let (w, h) = (322, 242);
    let sink = Mutex::new(Vec::new());
    let sess = compression(crate::format::CODEC_HEVC, spec_dict("EnableHardwareAcceleratedVideoEncoder", false), &sink, w, h);
    unsafe {
        assert_eq!(VTSessionSetProperty(sess, text("ProfileLevel"), text("HEVC_Main_AutoLevel")), 0);
        assert_eq!(VTSessionSetProperty(sess, text("ColorPrimaries"), text("ITU_R_709_2")), 0);
        VTSessionSetProperty(sess, text("AverageBitRate"), cf::num_i64(3_000_000));
    }
    let sources: Vec<Vec<u8>> = (0..10).map(|i| source_frame(i, w, h)).collect();
    sources.iter().enumerate().for_each(|(i, px)| encode(sess, i, w, h, px, std::ptr::null()));
    assert_eq!(unsafe { VTCompressionSessionCompleteFrames(sess) }, 0);
    let mut out = std::mem::take(&mut *lock(&sink));
    assert_eq!(out.len(), 10);
    let desc = unsafe { sample::CMSampleBufferGetFormatDescription(out[0].0) };
    let f = format::fmt(desc).unwrap();
    assert_eq!((f.subtype, f.dims), (crate::format::CODEC_HEVC, (322, 242)), "cropping applied");
    assert_eq!(cf::str_text(format::ext_get(f.ext, "CVImageBufferColorPrimaries")).as_deref(), Some("ITU_R_709_2"));
    let (_, hvcc) = format::atom_bytes(f.ext, "hvcC").unwrap();
    assert_eq!((hvcc[16] & 3, hvcc[17] & 7, hvcc[18] & 7), (1, 0, 0), "4:2:0, 8 bits");
    let samples: Vec<CFTypeRef> = out.iter().map(|o| o.0).collect();
    let (mut frames, _) = decode_all(desc, &samples, spec_dict("EnableHardwareAcceleratedVideoDecoder", false), cv::PF_BGRA);
    assert_eq!(frames.len(), 10);
    frames.sort_by(|a, b| a.pts.total_cmp(&b.pts));
    for (f, want) in frames.iter().zip(&sources) {
        let p = psnr(&rows(&f.planes[0], f.strides[0], w * 4, h), want);
        assert!(p > 28.0, "PSNR {p}");
    }
    out.drain(..).for_each(|(s, _)| cf::release(s));
    cf::release(sess);
}

#[test]
fn properties_without_an_effect_are_refused() {
    if ff::get().is_none() {
        eprintln!("SKIP: libavcodec 62 not available");
        return;
    }
    let sink = Mutex::new(Vec::new());
    let sess = compression(CODEC_H264, spec_dict("EnableHardwareAcceleratedVideoEncoder", false), &sink, 64, 64);
    let set = |k: &str, v: CFTypeRef| unsafe { VTSessionSetProperty(sess, text(k), v) };
    assert_eq!(set("EnableLTR", cf::num_bool(true)), ERR_PROPERTY_NOT_SUPPORTED);
    assert_eq!(set("ProfileLevel", text("HEVC_Main_AutoLevel")), ERR_PROPERTY_NOT_SUPPORTED);
    assert_eq!(set("ProfileLevel", text("H264_High_4_1")), 0);
    assert_eq!(set("EncoderID", text("mine")), ERR_PROPERTY_READ_ONLY);
    let mut supported = std::ptr::null();
    assert_eq!(unsafe { VTSessionCopySupportedPropertyDictionary(sess, &mut supported) }, 0);
    assert!(cf::dict_get_text(supported, "EnableLTR").is_null());
    let entry = cf::dict_get_text(supported, "EncoderID");
    assert_eq!(cf::str_text(cf::dict_get_text(entry, "ReadWriteStatus")).as_deref(), Some("ReadOnly"));
    assert_eq!(set("RealTime", cf::num_bool(true)), 0);
    encode(sess, 0, 64, 64, &source_frame(0, 64, 64), std::ptr::null());
    // The stream carries the profile and level: High (100), 4.1.
    let desc = unsafe { sample::CMSampleBufferGetFormatDescription(lock(&sink)[0].0) };
    let (_, avcc) = format::atom_bytes(format::fmt(desc).unwrap().ext, "avcC").unwrap();
    assert_eq!((avcc[1], avcc[3]), (100, 41));
    assert_eq!(set("ProfileLevel", text("H264_Main_AutoLevel")), ERR_PROPERTY_NOT_SUPPORTED, "fixed once running");
    unsafe { VTCompressionSessionInvalidate(sess) };
    assert_eq!(unsafe { VTCompressionSessionPrepareToEncodeFrames(sess) }, ERR_INVALID_SESSION);
    cf::release(sess);
}

#[test]
fn output_handlers_may_use_the_session() {
    if ff::get().is_none() {
        eprintln!("SKIP: libavcodec 62 not available");
        return;
    }
    use obuntu_abi_objc::blocks::host_block;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    static STATUS: AtomicUsize = AtomicUsize::new(77);
    let (_, clip) = make_clip("handler");
    let (desc, samples, ..) = clip_samples(&clip);
    let mut sess = std::ptr::null();
    assert_eq!(unsafe { VTDecompressionSessionCreate(std::ptr::null(), desc, spec_dict("EnableHardwareAcceleratedVideoDecoder", false), std::ptr::null(), std::ptr::null(), &mut sess) }, 0);
    let handle = sess as usize;
    let block = host_block(3, move |a| {
        STATUS.store(a[0] as usize, Ordering::SeqCst);
        // Would deadlock if frames were delivered with the session locked.
        assert_eq!(unsafe { VTDecompressionSessionWaitForAsynchronousFrames(handle as CFTypeRef) }, 0);
        assert_eq!(cv::pixel_format(a[2] as CFTypeRef), cv::PF_NV12_VIDEO);
        CALLS.fetch_add(1, Ordering::SeqCst);
    });
    for s in &samples[..3] {
        assert_eq!(unsafe { VTDecompressionSessionDecodeFrameWithOutputHandler(sess, *s, 0, std::ptr::null_mut(), block as u64) }, 0);
    }
    assert_eq!((CALLS.load(Ordering::SeqCst), STATUS.load(Ordering::SeqCst)), (3, 0));
    unsafe { VTDecompressionSessionInvalidate(sess) };
    assert_eq!(unsafe { VTDecompressionSessionDecodeFrame(sess, samples[3], 0, 0, std::ptr::null_mut()) }, ERR_INVALID_SESSION);
    obuntu_bridge_audio::guest::release_block(block as u64);
    cf::release(sess);
}

#[test]
fn letterbox_keeps_the_shape_and_trim_fills() {
    use super::transfer::{fit, Rect};
    assert_eq!(fit(100, 100, 200, 100), Rect { x: 0, y: 24, w: 100, h: 50 });
    if ff::get().is_none_or(|f| f.sws.is_none()) {
        eprintln!("SKIP: libswscale not available");
        return;
    }
    let white = vec![255u8; 64 * 32 * 4];
    let src = cv::create_with_planes(64, 32, cv::PF_BGRA, &[(&white, 64 * 4)]);
    let dst = cv::create(64, 64, cv::PF_NV12_VIDEO);
    let mut s = std::ptr::null();
    unsafe {
        VTPixelTransferSessionCreate(std::ptr::null(), &mut s);
        assert_eq!(VTSessionSetProperty(s, text("ScalingMode"), text("Letterbox")), 0);
        assert_eq!(VTPixelTransferSessionTransferImage(s, src, dst), 0);
    }
    let luma = |y: usize| {
        let p = &cv::copy_planes(dst).unwrap()[0];
        p.0[y * p.1 + 32]
    };
    assert_eq!((luma(2), luma(61)), (16, 16), "black bars");
    assert!(luma(32) > 230, "white picture: {}", luma(32));
    unsafe {
        VTSessionSetProperty(s, text("ScalingMode"), text("Trim"));
        assert_eq!(VTPixelTransferSessionTransferImage(s, src, dst), 0);
    }
    assert!(luma(2) > 230 && luma(61) > 230);
    unsafe { VTPixelTransferSessionInvalidate(s) };
    assert_eq!(unsafe { VTPixelTransferSessionTransferImage(s, src, dst) }, ERR_INVALID_SESSION);
}

#[test]
fn encode_entry_reads_times_in_both_conventions() {
    if ff::get().is_none() {
        eprintln!("SKIP: libavcodec 62 not available");
        return;
    }
    let addr = crate::tests::syms()["_VTCompressionSessionEncodeFrame"];
    let sink = Mutex::new(Vec::new());
    let sess = compression(CODEC_H264, spec_dict("EnableHardwareAcceleratedVideoEncoder", false), &sink, 64, 64);
    unsafe { VTSessionSetProperty(sess, text("RealTime"), cf::num_bool(true)) };
    let img = cv::create_with_planes(64, 64, cv::PF_BGRA, &[(&source_frame(0, 64, 64), 256)]);
    let (pts, dur) = (CMTime::new(7, 30), CMTime::new(1, 30));
    let mut info = 5u32;
    let intel: extern "C" fn(CFTypeRef, CFTypeRef, CMTime, CMTime, CFTypeRef, u64, *mut u32) -> i32 = unsafe { std::mem::transmute(addr) };
    assert_eq!(intel(sess, img, pts, dur, std::ptr::null(), 70, &mut info), 0);
    let pts2 = CMTime::new(8, 30);
    let body = obuntu_abi_swift::swiftcc::swift_entry_body(addr).unwrap();
    let mut f = obuntu_bridge_audio::args::SwiftFrame { arch: 1, ..Default::default() };
    f.gpr = [sess as u64, img as u64, &pts2 as *const CMTime as u64, &dur as *const CMTime as u64, 0, 80];
    f.gpr_ext[0] = &mut info as *mut u32 as u64;
    body(&mut f);
    assert_eq!(f.ret[0], 0);
    let got: Vec<(CMTime, u64)> = lock(&sink).iter().map(|(s, r)| (sample::pts(*s), *r)).collect();
    assert_eq!(got, [(pts, 70), (pts2, 80)]);
}
