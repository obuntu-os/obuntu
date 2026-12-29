//! AVAssetWriter: files written here are read back with this crate and checked with ffprobe.

mod common;

use common::*;
use obuntu_bridge_audio::cf::{self, CFTypeRef};
use obuntu_bridge_media::avf::util::{array_items, class, dict, new_object, ns, number, text};
use obuntu_bridge_media::time::CMTime;
use std::path::{Path, PathBuf};
use std::process::Command;

const BGRA: i64 = u32::from_be_bytes(*b"BGRA") as i64;
const LPCM: i64 = u32::from_be_bytes(*b"lpcm") as i64;
const AAC: i64 = u32::from_be_bytes(*b"aac ") as i64;

fn url(p: &Path) -> u64 {
    syms();
    msg!(class("NSURL"), "fileURLWithPath:"(ns(p.to_str().unwrap()) => u64) -> u64)
}
fn out_path(name: &str) -> PathBuf {
    syms();
    let p = movie().with_file_name(name);
    let _ = std::fs::remove_file(&p);
    p
}
fn writer(path: &Path, kind: &str) -> u64 {
    let mut err = 0u64;
    let w = msg!(class("AVAssetWriter"), "assetWriterWithURL:fileType:error:"(url(path) => u64, ns(kind) => u64, &mut err => &mut u64) -> u64);
    assert_eq!(err, 0);
    w
}
fn input(w: u64, media: &str, settings: u64) -> u64 {
    let i = msg!(class("AVAssetWriterInput"), "assetWriterInputWithMediaType:outputSettings:"(ns(media) => u64, settings => u64) -> u64);
    assert_eq!(msg!(w, "canAddInput:"(i => u64) -> u8), 1);
    msg!(w, "addInput:"(i => u64) -> ());
    i
}
/// The samples of a track, read with `settings`.
fn samples(path: &Path, media: &str, settings: u64) -> Vec<u64> {
    let asset = msg!(class("AVURLAsset"), "URLAssetWithURL:options:"(url(path) => u64, 0 => u64) -> u64);
    let track = array_items(msg!(asset, "tracksWithMediaType:"(ns(media) => u64) -> u64))[0];
    let mut err = 0u64;
    let r = msg!(class("AVAssetReader"), "assetReaderWithAsset:error:"(asset => u64, &mut err => &mut u64) -> u64);
    let o = msg!(class("AVAssetReaderTrackOutput"), "assetReaderTrackOutputWithTrack:outputSettings:"(track => u64, settings => u64) -> u64);
    msg!(r, "addOutput:"(o => u64) -> ());
    assert_eq!(msg!(r, "startReading"() -> u8), 1);
    std::iter::from_fn(|| Some(msg!(o, "copyNextSampleBuffer"() -> u64)).filter(|s| *s != 0)).collect()
}
fn image(s: u64) -> u64 {
    let f: extern "C" fn(u64) -> u64 = unsafe { std::mem::transmute(syms()["_CMSampleBufferGetImageBuffer"]) };
    f(s)
}
fn free(all: Vec<u64>) {
    all.into_iter().for_each(|s| cf::release(s as CFTypeRef));
}
fn describe_error(w: u64) -> String {
    text(msg!(msg!(w, "error"() -> u64), "localizedDescription"() -> u64))
}
/// `key=value` lines of one stream.
fn probe(path: &Path, stream: &str, entries: &str) -> String {
    let out = Command::new("ffprobe").args(["-v", "error", "-count_frames", "-select_streams", stream, "-show_entries", entries, "-of", "default=noprint_wrappers=1"]).arg(path).output().unwrap();
    assert!(out.stderr.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}
fn value(probed: &str, key: &str) -> f64 {
    probed.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')?.parse().ok()).unwrap_or(f64::NAN)
}

#[test]
fn a_movie_with_sound_is_written_and_read_back() {
    syms();
    let pictures = samples(&movie(), "vide", dict(&[("PixelFormatType", number(BGRA))]));
    let sound = samples(&movie(), "soun", dict(&[("AVFormatIDKey", number(LPCM))]));
    let path = out_path("written.mp4");
    let w = writer(&path, "public.mpeg-4");
    let compression = dict(&[("AverageBitRate", number(800_000)), ("MaxKeyFrameInterval", number(10)), ("ProfileLevel", ns("H264_High_AutoLevel"))]);
    let v = input(w, "vide", dict(&[("AVVideoCodecKey", ns("avc1")), ("AVVideoWidthKey", number(160)), ("AVVideoHeightKey", number(120)), ("AVVideoCompressionPropertiesKey", compression)]));
    let a = input(w, "soun", dict(&[("AVFormatIDKey", number(AAC)), ("AVSampleRateKey", number(48000)), ("AVNumberOfChannelsKey", number(1)), ("AVEncoderBitRateKey", number(96000))]));
    let adaptor = msg!(class("AVAssetWriterInputPixelBufferAdaptor"), "assetWriterInputPixelBufferAdaptorWithAssetWriterInput:sourcePixelBufferAttributes:"(v => u64, 0 => u64) -> u64);
    msg!(w, "setShouldOptimizeForNetworkUse:"(1 => u8) -> ());
    assert_eq!(msg!(v, "isReadyForMoreMediaData"() -> u8), 0);
    assert_eq!(msg!(w, "startWriting"() -> u8), 1);
    // The app's clock need not start at zero.
    let start = CMTime::new(100 * 600, 600);
    msg!(w, "startSessionAtSourceTime:"(start => CMTime) -> ());
    for (i, s) in pictures.iter().enumerate() {
        assert_eq!(msg!(v, "isReadyForMoreMediaData"() -> u8), 1);
        let at = CMTime::new(100 * 600 + i as i64 * 24, 600);
        assert_eq!(msg!(adaptor, "appendPixelBuffer:withPresentationTime:"(image(*s) => u64, at => CMTime) -> u8), 1, "{}", describe_error(w));
    }
    let retime: extern "C" fn(u64, u64, i64, *const [CMTime; 3], *mut u64) -> i32 = unsafe { std::mem::transmute(syms()["_CMSampleBufferCreateCopyWithNewTiming"]) };
    let pts: extern "C" fn(u64) -> CMTime = unsafe { std::mem::transmute(syms()["_CMSampleBufferGetPresentationTimeStamp"]) };
    for s in &sound {
        let t = pts(*s);
        let timing = [CMTime::new(1, 48000), CMTime::new((t.seconds() * 48000.0).round() as i64 + 100 * 48000, 48000), CMTime { value: 0, timescale: 0, flags: 0, epoch: 0 }];
        let mut copy = 0;
        assert_eq!(retime(0, *s, 1, &timing, &mut copy), 0);
        assert_eq!(msg!(a, "appendSampleBuffer:"(copy => u64) -> u8), 1, "{}", describe_error(w));
        cf::release(copy as CFTypeRef);
    }
    msg!(v, "markAsFinished"() -> ());
    msg!(a, "markAsFinished"() -> ());
    assert_eq!(msg!(v, "isReadyForMoreMediaData"() -> u8), 0);
    msg!(w, "endSessionAtSourceTime:"(CMTime::new(101 * 600, 600) => CMTime) -> ());
    assert_eq!(msg!(w, "finishWriting"() -> u8), 1, "{}", describe_error(w));
    assert_eq!(msg!(w, "status"() -> i64), 2);
    free(sound);

    let v = probe(&path, "v", "stream=nb_read_frames,start_time,duration,width:frame=key_frame");
    assert_eq!((value(&v, "nb_read_frames"), value(&v, "width"), value(&v, "start_time")), (25.0, 160.0, 0.0), "{v}");
    assert!((value(&v, "duration") - 1.0).abs() < 0.001, "{v}");
    let keys = v.matches("key_frame=1").count();
    assert!((3..=4).contains(&keys), "{keys} key frames");
    let a = probe(&path, "a", "stream=codec_name,sample_rate,duration,start_time");
    assert!(a.contains("codec_name=aac") && (value(&a, "duration") - 1.0).abs() < 0.05 && value(&a, "start_time").abs() < 0.03, "{a}");
    // The index comes before the media, for streaming.
    let bytes = std::fs::read(&path).unwrap();
    let find = |what: &[u8]| bytes.windows(4).position(|w| w == what).unwrap();
    assert!(find(b"moov") < find(b"mdat"));

    // The pictures are the ones that went in, in order.
    let back = samples(&path, "vide", dict(&[("PixelFormatType", number(BGRA))]));
    assert_eq!(back.len(), pictures.len());
    for i in [0, 12, 24] {
        let (same, other) = (difference(image(pictures[i]), image(back[i])), difference(image(pictures[(i + 12) % 25]), image(back[i])));
        assert!(same < 12.0 && other > same, "picture {i}: {same} and {other}");
    }
    let pcm = samples(&path, "soun", dict(&[("AVFormatIDKey", number(LPCM))]));
    let all: Vec<f32> = pcm.iter().flat_map(|s| data(*s)).collect::<Vec<u8>>().chunks_exact(2).map(|b| i16::from_ne_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
    assert!((tone(&all[6000..40000], 48000.0, 440.0) - 0.125).abs() < 0.01);
    free(pcm);
    free(back);
    free(pictures);
}
fn data(s: u64) -> Vec<u8> {
    let get: extern "C" fn(u64) -> u64 = unsafe { std::mem::transmute(syms()["_CMSampleBufferGetDataBuffer"]) };
    let len: extern "C" fn(u64) -> usize = unsafe { std::mem::transmute(syms()["_CMBlockBufferGetDataLength"]) };
    let copy: extern "C" fn(u64, usize, usize, *mut u8) -> i32 = unsafe { std::mem::transmute(syms()["_CMBlockBufferCopyDataBytes"]) };
    let b = get(s);
    let mut v = vec![0; len(b)];
    assert_eq!(copy(b, 0, v.len(), v.as_mut_ptr()), 0);
    v
}
/// Mean difference of two BGRA pictures' bytes.
fn difference(a: u64, b: u64) -> f64 {
    let call = |name: &str, p: u64| -> usize {
        let f: extern "C" fn(u64) -> usize = unsafe { std::mem::transmute(syms()[name]) };
        f(p)
    };
    let row = |p: u64, y: usize| unsafe { std::slice::from_raw_parts((call("_CVPixelBufferGetBaseAddress", p) + y * call("_CVPixelBufferGetBytesPerRow", p)) as *const u8, 160 * 4) };
    let sum: u64 = (0..120).flat_map(|y| row(a, y).iter().zip(row(b, y)).map(|(x, y)| x.abs_diff(*y) as u64)).sum();
    sum as f64 / (160 * 120 * 4) as f64
}

#[test]
fn compressed_samples_pass_through_unchanged() {
    syms();
    let path = out_path("copied.mov");
    let w = writer(&path, "com.apple.quicktime-movie");
    let (v, a) = (input(w, "vide", 0), input(w, "soun", 0));
    assert_eq!(msg!(w, "startWriting"() -> u8), 1);
    msg!(w, "startSessionAtSourceTime:"(CMTime::new(0, 1) => CMTime) -> ());
    let (video, sound) = (samples(&movie(), "vide", 0), samples(&movie(), "soun", 0));
    for (i, all) in [(v, &video), (a, &sound)] {
        for s in all {
            assert_eq!(msg!(i, "appendSampleBuffer:"(*s => u64) -> u8), 1, "{}", describe_error(w));
        }
    }
    assert_eq!(msg!(w, "finishWriting"() -> u8), 1, "{}", describe_error(w));
    let back = samples(&path, "vide", 0);
    assert_eq!(back.len(), video.len());
    assert!(back.iter().zip(&video).all(|(x, y)| data(*x) == data(*y)));
    let kinds = |p: &Path| probe(p, "v", "frame=key_frame,pict_type,pts_time");
    assert_eq!(kinds(&path), kinds(&movie()), "same frame types and times");
    free(back);
    free(video);
    free(sound);
}

#[test]
fn sound_files_and_refusals() {
    let path = out_path("tone.wav");
    let w = writer(&path, "com.microsoft.waveform-audio");
    let video = msg!(class("AVAssetWriterInput"), "assetWriterInputWithMediaType:outputSettings:"(ns("vide") => u64, dict(&[("AVVideoCodecKey", ns("avc1"))]) => u64) -> u64);
    assert_eq!(msg!(w, "canAddInput:"(video => u64) -> u8), 0, "no pictures in a sound file");
    let a = input(w, "soun", dict(&[("AVFormatIDKey", number(LPCM)), ("AVSampleRateKey", number(16000)), ("AVNumberOfChannelsKey", number(1)), ("AVLinearPCMBitDepthKey", number(16))]));
    assert_eq!(msg!(w, "startWriting"() -> u8), 1);
    msg!(w, "startSessionAtSourceTime:"(CMTime::new(0, 1) => CMTime) -> ());
    let sound = samples(&movie(), "soun", 0);
    for s in &sound {
        assert_eq!(msg!(a, "appendSampleBuffer:"(*s => u64) -> u8), 1, "{}", describe_error(w));
    }
    free(sound);
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    extern "C" fn finished(b: *const TestBlock) {
        unsafe { (*((*b).ctx as *const std::sync::atomic::AtomicBool)).store(true, std::sync::atomic::Ordering::SeqCst) };
    }
    let b = block(finished as *const () as usize, std::sync::Arc::as_ptr(&done) as usize);
    msg!(w, "finishWritingWithCompletionHandler:"(b.id() => u64) -> ());
    wait_for("the file", || done.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(msg!(w, "status"() -> i64), 2, "{}", describe_error(w));
    let p = probe(&path, "a", "stream=codec_name,sample_rate,duration");
    assert!(p.contains("codec_name=pcm_s16le") && value(&p, "sample_rate") == 16000.0 && (value(&p, "duration") - 1.0).abs() < 0.05, "{p}");

    // An existing file is never replaced.
    let before = std::fs::read(&path).unwrap();
    let again = writer(&path, "com.microsoft.waveform-audio");
    assert_eq!(msg!(again, "startWriting"() -> u8), 0);
    assert_eq!(msg!(msg!(again, "error"() -> u64), "code"() -> i64), -11823);
    assert_eq!(std::fs::read(&path).unwrap(), before);

    let mut err = 0u64;
    let none = msg!(class("AVAssetWriter"), "assetWriterWithURL:fileType:error:"(url(&path) => u64, ns("public.nothing") => u64, &mut err => &mut u64) -> u64);
    assert!(none == 0 && err != 0);
    let empty = writer(&out_path("empty.mp4"), "public.mpeg-4");
    msg!(empty, "startWriting"() -> u8);
    msg!(empty, "startSessionAtSourceTime:"(CMTime::new(0, 1) => CMTime) -> ());
    assert_eq!(msg!(empty, "finishWriting"() -> u8), 0);
    assert_eq!(msg!(empty, "status"() -> i64), 3);
    let _ = new_object("NSObject");
}
