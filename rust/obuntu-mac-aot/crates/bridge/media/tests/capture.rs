//! Camera, microphone and photo capture from a generated camera and a silent audio device.

mod common;

use common::*;
use obuntu_bridge_audio::backend;
use obuntu_bridge_audio::cf::{self, CFTypeRef};
use obuntu_bridge_media::avf::util::{array_items, class, define, dict, new_object, ns, number, text, Imp, Strong};
use obuntu_bridge_media::time::CMTime;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, Once};
use std::time::Duration;

const BGRA: i64 = u32::from_be_bytes(*b"BGRA") as i64;

fn call<R>(name: &str, a: u64) -> R {
    let f: extern "C" fn(u64) -> R = unsafe { std::mem::transmute(syms()[name]) };
    f(a)
}

#[derive(Debug)]
struct Got {
    size: (usize, usize),
    format: u32,
    /// Blue of the first and last pixel of the top row.
    ends: (u8, u8),
    pts: f64,
}
static VIDEO: Mutex<Vec<Got>> = Mutex::new(Vec::new());
static SOUND: Mutex<Vec<f32>> = Mutex::new(Vec::new());
static PHOTO: Mutex<Vec<u8>> = Mutex::new(Vec::new());
static PHOTO_ERROR: Mutex<i64> = Mutex::new(0);
static DROPPED: AtomicUsize = AtomicUsize::new(0);
static FINISHED: AtomicUsize = AtomicUsize::new(0);
static SLOW_MS: AtomicU64 = AtomicU64::new(0);

extern "C" fn did_output(_this: u64, _s: u64, _output: u64, s: u64, connection: u64) {
    assert_ne!(connection, 0);
    let image = call::<u64>("_CMSampleBufferGetImageBuffer", s);
    if image != 0 {
        let base = call::<*const u8>("_CVPixelBufferGetBaseAddress", image);
        let size = (call::<usize>("_CVPixelBufferGetWidth", image), call::<usize>("_CVPixelBufferGetHeight", image));
        let ends = unsafe { (*base, *base.add((size.0 - 1) * 4)) };
        VIDEO.lock().unwrap().push(Got { size, format: call("_CVPixelBufferGetPixelFormatType", image), ends, pts: call::<CMTime>("_CMSampleBufferGetPresentationTimeStamp", s).seconds() });
        std::thread::sleep(Duration::from_millis(SLOW_MS.load(Ordering::SeqCst)));
        return;
    }
    let block = call::<u64>("_CMSampleBufferGetDataBuffer", s);
    let mut bytes = vec![0u8; call::<usize>("_CMBlockBufferGetDataLength", block)];
    let copy: extern "C" fn(u64, usize, usize, *mut u8) -> i32 = unsafe { std::mem::transmute(syms()["_CMBlockBufferCopyDataBytes"]) };
    assert_eq!(copy(block, 0, bytes.len(), bytes.as_mut_ptr()), 0);
    SOUND.lock().unwrap().extend(bytes.chunks_exact(4).map(|b| f32::from_ne_bytes([b[0], b[1], b[2], b[3]])));
}
extern "C" fn did_drop(_this: u64, _s: u64, _output: u64, s: u64, _connection: u64) {
    assert_eq!(call::<u64>("_CMSampleBufferGetImageBuffer", s), 0);
    DROPPED.fetch_add(1, Ordering::SeqCst);
}
extern "C" fn did_photo(_this: u64, _s: u64, _output: u64, photo: u64, err: u64) {
    if err != 0 {
        *PHOTO_ERROR.lock().unwrap() = msg!(err, "code"() -> i64);
        return;
    }
    let data = msg!(photo, "fileDataRepresentation"() -> u64);
    *PHOTO.lock().unwrap() = cf::data_bytes(data as CFTypeRef).unwrap();
}
extern "C" fn did_finish(_this: u64, _s: u64, _output: u64, _resolved: u64, _err: u64) {
    FINISHED.fetch_add(1, Ordering::SeqCst);
}

/// Answers for both devices in a scratch store, so nobody is asked.
fn allow(camera: bool) {
    let path = std::env::temp_dir().join(format!("obuntu-capture-privacy-{}", std::process::id()));
    std::env::set_var("OBUNTU_MAC_PRIVACY_FILE", &path);
    let app = text(msg!(msg!(class("NSBundle"), "mainBundle"() -> u64), "bundleIdentifier"() -> u64));
    let app = if app.is_empty() { backend::app_name().to_string() } else { app };
    std::fs::write(path, format!("{app}\tcamera\t{}\n{app}\tmicrophone\tallow\n", if camera { "allow" } else { "deny" })).unwrap();
}

fn delegate() -> Strong {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        define(
            "CaptureTestDelegate",
            "NSObject",
            &[],
            &[
                ("captureOutput:didOutputSampleBuffer:fromConnection:", did_output as Imp),
                ("captureOutput:didDropSampleBuffer:fromConnection:", did_drop as Imp),
                ("captureOutput:didFinishProcessingPhoto:error:", did_photo as Imp),
                ("captureOutput:didFinishCaptureForResolvedSettings:error:", did_finish as Imp),
            ],
        );
    });
    new_object("CaptureTestDelegate")
}
fn camera() -> u64 {
    msg!(class("AVCaptureDevice"), "defaultDeviceWithMediaType:"(ns("vide") => u64) -> u64)
}
fn input(device: u64) -> u64 {
    let mut err = 0u64;
    msg!(class("AVCaptureDeviceInput"), "deviceInputWithDevice:error:"(device => u64, &mut err => &mut u64) -> u64)
}
/// A session capturing from `device` at a preset.
fn session(device: u64, preset: &str) -> Strong {
    let s = new_object("AVCaptureSession");
    let i = input(device);
    assert_eq!(msg!(s.id(), "canAddInput:"(i => u64) -> u8), 1);
    msg!(s.id(), "addInput:"(i => u64) -> ());
    assert_eq!(msg!(s.id(), "canAddInput:"(i => u64) -> u8), 0, "one input per device");
    msg!(s.id(), "setSessionPreset:"(ns(preset) => u64) -> ());
    s
}
fn video_output(session: u64, delegate: u64, settings: &[(&str, u64)]) -> Strong {
    let o = new_object("AVCaptureVideoDataOutput");
    msg!(o.id(), "setSampleBufferDelegate:queue:"(delegate => u64, queue() => u64) -> ());
    msg!(o.id(), "setVideoSettings:"(dict(settings) => u64) -> ());
    assert_eq!(msg!(session, "canAddOutput:"(o.id() => u64) -> u8), 1);
    msg!(session, "addOutput:"(o.id() => u64) -> ());
    o
}
/// A serial queue, as apps are told to use.
fn queue() -> u64 {
    let f: extern "C" fn(*const u8, u64) -> u64 = unsafe { std::mem::transmute(syms()["_dispatch_queue_create"]) };
    f(c"capture-test".as_ptr() as *const u8, 0)
}
fn start(s: u64) {
    VIDEO.lock().unwrap().clear();
    msg!(s, "startRunning"() -> ());
    assert_eq!(msg!(s, "isRunning"() -> u8), 1);
}
fn frames(n: usize) -> Vec<Got> {
    wait_for("camera frames", || VIDEO.lock().unwrap().len() >= n);
    std::mem::take(&mut *VIDEO.lock().unwrap())
}

#[test]
fn devices_describe_themselves() {
    let _t = turn();
    syms();
    allow(true);
    let c = camera();
    assert_eq!((text(msg!(c, "uniqueID"() -> u64)), text(msg!(c, "deviceType"() -> u64))), ("test:pattern".into(), "AVCaptureDeviceTypeExternal".into()));
    assert_eq!(msg!(class("AVCaptureDevice"), "deviceWithUniqueID:"(ns("test:pattern") => u64) -> u64), c);
    let formats = array_items(msg!(c, "formats"() -> u64));
    assert_eq!(formats.len(), 3);
    let range = array_items(msg!(formats[0], "videoSupportedFrameRateRanges"() -> u64))[0];
    assert_eq!((msg!(range, "minFrameRate"() -> f64), msg!(range, "maxFrameRate"() -> f64)), (1.0, 30.0));
    assert!((msg!(range, big "minFrameDuration"() -> CMTime).seconds() - 1.0 / 30.0).abs() < 1e-5);
    assert_eq!(msg!(c, "supportsAVCaptureSessionPreset:"(ns("AVCaptureSessionPreset640x480") => u64) -> u8), 1);
    assert_eq!(msg!(c, "supportsAVCaptureSessionPreset:"(ns("AVCaptureSessionPreset1920x1080") => u64) -> u8), 0);

    let find = |types: &[u64], position: i64| {
        let d = msg!(class("AVCaptureDeviceDiscoverySession"), "discoverySessionWithDeviceTypes:mediaType:position:"(obuntu_bridge_media::avf::util::array(types) => u64, ns("vide") => u64, position => i64) -> u64);
        array_items(msg!(d, "devices"() -> u64))
    };
    assert_eq!(find(&[ns("AVCaptureDeviceTypeExternal")], 0), [c]);
    assert!(find(&[ns("AVCaptureDeviceTypeBuiltInWideAngleCamera")], 0).is_empty());
    assert!(find(&[ns("AVCaptureDeviceTypeExternal")], 2).is_empty(), "it does not face the user");
}

#[test]
fn a_refused_camera_gives_no_input() {
    let _t = turn();
    syms();
    allow(false);
    let mut err = 0u64;
    assert_eq!(msg!(class("AVCaptureDevice"), "authorizationStatusForMediaType:"(ns("vide") => u64) -> i64), 2);
    assert_eq!(msg!(class("AVCaptureDeviceInput"), "deviceInputWithDevice:error:"(camera() => u64, &mut err => &mut u64) -> u64), 0);
    assert_eq!(msg!(err, "code"() -> i64), -11852);
}

#[test]
fn camera_frames_reach_the_delegate_as_asked() {
    let _t = turn();
    syms();
    allow(true);
    SLOW_MS.store(0, Ordering::SeqCst);
    let (s, d) = (session(camera(), "AVCaptureSessionPreset640x480"), delegate());
    let o = video_output(s.id(), d.id(), &[("PixelFormatType", number(BGRA))]);
    start(s.id());
    let got = frames(8);
    assert!(got.iter().all(|f| f.size == (640, 480) && f.format == BGRA as u32), "{got:?}");
    assert!(got.windows(2).all(|p| p[1].pts > p[0].pts));
    // The gradient rises to the right.
    assert!(got[2].ends.1 > 190 && got[2].ends.0 < 60, "{got:?}");

    // Mirrored, scaled and at a lower rate, while running.
    let c = msg!(o.id(), "connectionWithMediaType:"(ns("vide") => u64) -> u64);
    assert_eq!(msg!(c, "isActive"() -> u8), 1);
    msg!(c, "setVideoMirrored:"(1 => u8) -> ());
    msg!(c, "setVideoMinFrameDuration:"(CMTime::new(1, 10) => CMTime) -> ());
    msg!(o.id(), "setVideoSettings:"(dict(&[("PixelFormatType", number(BGRA)), ("Width", number(320)), ("Height", number(180)), ("AVVideoScalingModeKey", ns("AVVideoScalingModeResizeAspectFill"))]) => u64) -> ());
    std::thread::sleep(Duration::from_millis(100));
    VIDEO.lock().unwrap().clear();
    let got = frames(4);
    assert!(got.iter().all(|f| f.size == (320, 180) && f.ends.0 > f.ends.1), "{got:?}");
    assert!(got.windows(2).all(|p| p[1].pts - p[0].pts > 0.085), "{got:?}");

    msg!(s.id(), "stopRunning"() -> ());
    assert_eq!(msg!(s.id(), "isRunning"() -> u8), 0);
    VIDEO.lock().unwrap().clear();
    std::thread::sleep(Duration::from_millis(120));
    assert!(VIDEO.lock().unwrap().is_empty(), "nothing arrives after stopping");
}

#[test]
fn a_chosen_format_and_rate_replace_the_preset() {
    let _t = turn();
    syms();
    allow(true);
    SLOW_MS.store(0, Ordering::SeqCst);
    let c = camera();
    let (s, d) = (session(c, "AVCaptureSessionPreset640x480"), delegate());
    let _o = video_output(s.id(), d.id(), &[("PixelFormatType", number(BGRA))]);
    start(s.id());
    frames(1);
    let small = array_items(msg!(c, "formats"() -> u64))[0];
    let mut err = 0u64;
    assert_eq!(msg!(c, "lockForConfiguration:"(&mut err => &mut u64) -> u8), 1);
    msg!(c, "setActiveFormat:"(small => u64) -> ());
    msg!(c, "setActiveVideoMinFrameDuration:"(CMTime::new(1, 10) => CMTime) -> ());
    msg!(c, "unlockForConfiguration"() -> ());
    assert_eq!(msg!(c, big "activeVideoMinFrameDuration"() -> CMTime), CMTime::new(1, 10));
    VIDEO.lock().unwrap().clear();
    let got = frames(4);
    assert!(got.iter().all(|f| f.size == (320, 240)), "{got:?}");
    // Ten a second on average: a frame that comes late is followed by a shorter gap.
    let span = got.last().unwrap().pts - got[0].pts;
    assert!(span / (got.len() - 1) as f64 > 0.08, "{got:?}");
    msg!(s.id(), "stopRunning"() -> ());
    msg!(c, "setActiveVideoMinFrameDuration:"(CMTime { value: 0, timescale: 0, flags: 0, epoch: 0 } => CMTime) -> ());
    // A preset takes over again.
    msg!(s.id(), "setSessionPreset:"(ns("AVCaptureSessionPresetHigh") => u64) -> ());
    start(s.id());
    assert_eq!(frames(1)[0].size, (1280, 720));
    msg!(s.id(), "stopRunning"() -> ());
}

#[test]
fn a_slow_delegate_is_told_about_dropped_frames() {
    let _t = turn();
    syms();
    allow(true);
    SLOW_MS.store(120, Ordering::SeqCst);
    DROPPED.store(0, Ordering::SeqCst);
    let (s, d) = (session(camera(), "AVCaptureSessionPreset320x240"), delegate());
    let o = video_output(s.id(), d.id(), &[("PixelFormatType", number(BGRA))]);
    assert_eq!(msg!(o.id(), "alwaysDiscardsLateVideoFrames"() -> u8), 1);
    start(s.id());
    wait_for("dropped frames", || DROPPED.load(Ordering::SeqCst) >= 3);
    msg!(s.id(), "stopRunning"() -> ());
    SLOW_MS.store(0, Ordering::SeqCst);
}

#[test]
fn a_photo_is_a_jpeg_and_the_preview_shows_the_camera() {
    let _t = turn();
    syms();
    allow(true);
    let (s, d) = (session(camera(), "AVCaptureSessionPreset320x240"), delegate());
    let o = new_object("AVCapturePhotoOutput");
    msg!(s.id(), "addOutput:"(o.id() => u64) -> ());
    let layer = msg!(class("AVCaptureVideoPreviewLayer"), "layerWithSession:"(s.id() => u64) -> u64);
    let shoot = |format: u64| {
        let how = msg!(class("AVCapturePhotoSettings"), "photoSettingsWithFormat:"(format => u64) -> u64);
        let before = FINISHED.load(Ordering::SeqCst);
        msg!(o.id(), "capturePhotoWithSettings:delegate:"(how => u64, d.id() => u64) -> ());
        wait_for("the photo", || FINISHED.load(Ordering::SeqCst) > before);
    };
    shoot(0);
    assert_eq!(*PHOTO_ERROR.lock().unwrap(), -11803, "the session is not running");
    start(s.id());
    shoot(dict(&[("AVVideoCodecKey", ns("jpeg"))]));
    let jpeg = std::mem::take(&mut *PHOTO.lock().unwrap());
    let (w, h) = {
        let mut dec = obuntu_bridge_media::vt::codec::MjpegDecoder::open().unwrap();
        let f = dec.decode(&jpeg).expect("a readable JPEG");
        (f.w, f.h)
    };
    assert_eq!((w, h), (320, 240));
    shoot(dict(&[("AVVideoCodecKey", ns("hvc1"))]));
    assert_eq!(*PHOTO_ERROR.lock().unwrap(), -11800, "HEIC is refused");
    wait_for("the preview", || msg!(layer, "contents"() -> u64) != 0);
    msg!(s.id(), "stopRunning"() -> ());
}

#[test]
fn microphone_sound_reaches_the_delegate() {
    let _t = turn();
    syms();
    allow(true);
    let device = backend::null_device("capture test microphone", false);
    let sine: Vec<f32> = (0..48000).map(|i| (i as f32 * 2.0 * std::f32::consts::PI * 440.0 / 48000.0).sin() * 0.3).collect();
    backend::null_feed_input(device, &sine);
    let mics = array_items(msg!(class("AVCaptureDevice"), "devicesWithMediaType:"(ns("soun") => u64) -> u64));
    let mic = mics.into_iter().find(|m| text(msg!(*m, "localizedName"() -> u64)) == "capture test microphone").unwrap();
    let (s, d) = (new_object("AVCaptureSession"), delegate());
    msg!(s.id(), "addInput:"(input(mic) => u64) -> ());
    let o = new_object("AVCaptureAudioDataOutput");
    msg!(o.id(), "setSampleBufferDelegate:queue:"(d.id() => u64, queue() => u64) -> ());
    let rate = 24000;
    let settings = dict(&[("AVFormatIDKey", number(u32::from_be_bytes(*b"lpcm") as i64)), ("AVSampleRateKey", number(rate)), ("AVLinearPCMBitDepthKey", number(32)), ("AVLinearPCMIsFloatKey", number(1))]);
    msg!(o.id(), "setAudioSettings:"(settings => u64) -> ());
    msg!(s.id(), "addOutput:"(o.id() => u64) -> ());
    SOUND.lock().unwrap().clear();
    msg!(s.id(), "startRunning"() -> ());
    wait_for("sound", || SOUND.lock().unwrap().len() > 12000);
    msg!(s.id(), "stopRunning"() -> ());
    let pcm = std::mem::take(&mut *SOUND.lock().unwrap());
    let level = tone(&pcm[2000..10000], rate as f64, 440.0);
    assert!((level - 0.3).abs() < 0.02, "{level}");
}

#[test]
fn a_session_stops_when_it_is_released() {
    let _t = turn();
    syms();
    allow(true);
    SLOW_MS.store(0, Ordering::SeqCst);
    let d = delegate();
    let s = session(camera(), "AVCaptureSessionPreset320x240");
    let _o = video_output(s.id(), d.id(), &[("PixelFormatType", number(BGRA))]);
    start(s.id());
    frames(2);
    drop(s);
    std::thread::sleep(Duration::from_millis(100));
    VIDEO.lock().unwrap().clear();
    std::thread::sleep(Duration::from_millis(120));
    assert!(VIDEO.lock().unwrap().is_empty());
}
