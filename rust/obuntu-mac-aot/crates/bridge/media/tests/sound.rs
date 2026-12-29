//! Audio formats, buffers and converters, and speech, on a silent recording device.

mod common;

use common::*;
use obuntu_bridge_audio::backend;
use obuntu_bridge_media::avf::util::{class, define, dict, new_object, ns, number, text, Imp};
use std::sync::Mutex;

fn alloc(name: &str) -> u64 {
    syms();
    msg!(class(name), "alloc"() -> u64)
}
fn standard(rate: f64, channels: u32) -> u64 {
    msg!(alloc("AVAudioFormat"), "initStandardFormatWithSampleRate:channels:"(rate => f64, channels => u32) -> u64)
}
fn buffer(format: u64, frames: u32) -> u64 {
    msg!(alloc("AVAudioPCMBuffer"), "initWithPCMFormat:frameCapacity:"(format => u64, frames => u32) -> u64)
}

#[test]
fn formats_describe_and_compare() {
    let a = standard(44100.0, 2);
    assert_eq!((msg!(a, "sampleRate"() -> f64), msg!(a, "channelCount"() -> u32)), (44100.0, 2));
    assert_eq!((msg!(a, "isStandard"() -> u8), msg!(a, "isInterleaved"() -> u8)), (1, 0));
    let s16 = msg!(alloc("AVAudioFormat"), "initWithCommonFormat:sampleRate:channels:interleaved:"(3 => u64, 16000.0 => f64, 1 => u32, 1 => u8) -> u64);
    assert_eq!((msg!(s16, "commonFormat"() -> u64), msg!(s16, "sampleRate"() -> f64)), (3, 16000.0));
    let copy = msg!(alloc("AVAudioFormat"), "initWithSettings:"(msg!(s16, "settings"() -> u64) => u64) -> u64);
    assert_eq!((msg!(s16, "isEqual:"(copy => u64) -> u8), msg!(s16, "isEqual:"(a => u64) -> u8)), (1, 0));
    let aac = msg!(alloc("AVAudioFormat"), "initWithSettings:"(dict(&[("AVFormatIDKey", number(u32::from_be_bytes(*b"aac ") as i64)), ("AVSampleRateKey", number(48000)), ("AVNumberOfChannelsKey", number(2))]) => u64) -> u64);
    assert_eq!(msg!(aac, "commonFormat"() -> u64), 0);
    assert_eq!(msg!(alloc("AVAudioPCMBuffer"), "initWithPCMFormat:frameCapacity:"(aac => u64, 10 => u32) -> u64), 0, "not PCM");
    let layout = msg!(class("AVAudioChannelLayout"), "layoutWithLayoutTag:"((101 << 16 | 2) => u32) -> u64);
    assert_eq!(msg!(layout, "channelCount"() -> u32), 2);
}

#[test]
fn buffers_expose_their_channels() {
    let b = buffer(standard(48000.0, 2), 64);
    assert_eq!((msg!(b, "frameCapacity"() -> u32), msg!(b, "frameLength"() -> u32), msg!(b, "stride"() -> u64)), (64, 0, 1));
    msg!(b, "setFrameLength:"(100 => u32) -> ());
    assert_eq!(msg!(b, "frameLength"() -> u32), 64, "never past the capacity");
    let ch = msg!(b, "floatChannelData"() -> *const *mut f32);
    unsafe { *(*ch.add(1)).add(63) = 0.5 };
    assert!(msg!(b, "int16ChannelData"() -> u64) == 0);
    let list = msg!(b, "audioBufferList"() -> *const u32);
    assert_eq!(unsafe { (*list, *list.add(3)) }, (2, 256), "two buffers of 64 floats");
    let v = obuntu_bridge_media::avf::buffers::buffer(b).unwrap().to_f32();
    assert_eq!(v[127], 0.5);
}

static FED: Mutex<usize> = Mutex::new(0);
/// Hands over 0.1 s buffers of a 440 Hz tone, ten times.
extern "C" fn feed(b: *const TestBlock, _wanted: u32, status: *mut i64) -> u64 {
    let mut n = FED.lock().unwrap();
    if *n == 10 {
        unsafe { *status = 2 };
        return 0;
    }
    let buf = unsafe { (*b).ctx as u64 };
    let sine: Vec<f32> = (0..4800).map(|i| ((*n * 4800 + i) as f32 * 2.0 * std::f32::consts::PI * 440.0 / 48000.0).sin() * 0.5).collect();
    obuntu_bridge_media::avf::buffers::buffer(buf).unwrap().fill_f32(&sine);
    *n += 1;
    unsafe { *status = 0 };
    buf
}

#[test]
fn a_converter_changes_rate_and_layout() {
    let from = standard(48000.0, 1);
    let to = msg!(alloc("AVAudioFormat"), "initWithCommonFormat:sampleRate:channels:interleaved:"(3 => u64, 16000.0 => f64, 1 => u32, 1 => u8) -> u64);
    let c = msg!(alloc("AVAudioConverter"), "initFromFormat:toFormat:"(from => u64, to => u64) -> u64);
    let (input, out) = (buffer(from, 4800), buffer(to, 1000));
    let b = block(feed as *const () as usize, input as usize);
    let mut all: Vec<f32> = Vec::new();
    let mut err = 0u64;
    loop {
        let status = msg!(c, "convertToBuffer:error:withInputFromBlock:"(out => u64, &mut err => &mut u64, b.id() => u64) -> i64);
        all.extend(obuntu_bridge_media::avf::buffers::buffer(out).unwrap().to_f32());
        if status != 0 {
            assert_eq!(status, 2);
            break;
        }
    }
    assert!((15900..=16000).contains(&all.len()), "{}", all.len());
    let level = tone(&all[2000..14000], 16000.0, 440.0);
    assert!((level - 0.5).abs() < 0.01, "{level}");
    // The simple call cannot resample.
    assert_eq!(msg!(c, "convertToBuffer:fromBuffer:error:"(out => u64, input => u64, &mut err => &mut u64) -> u8), 0);
    assert_eq!(msg!(err, "code"() -> i64), -10868);
}

#[test]
fn times_extrapolate_from_an_anchor() {
    syms();
    let t = class("AVAudioTime");
    let anchor = msg!(t, "timeWithHostTime:sampleTime:atRate:"(1_000_000_000 => u64, 48000 => i64, 48000.0 => f64) -> u64);
    let later = msg!(t, "timeWithHostTime:"(1_500_000_000 => u64) -> u64);
    assert_eq!(msg!(later, "isSampleTimeValid"() -> u8), 0);
    let full = msg!(later, "extrapolateTimeFromAnchor:"(anchor => u64) -> u64);
    assert_eq!((msg!(full, "sampleTime"() -> i64), msg!(full, "sampleRate"() -> f64)), (72000, 48000.0));
    assert_eq!(msg!(t, "hostTimeForSeconds:"(0.25 => f64) -> u64), 250_000_000);
}

static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
extern "C" fn started(_t: u64, _s: u64, _y: u64, _u: u64) {
    SAID.lock().unwrap().push("start".into());
}
extern "C" fn finished(_t: u64, _s: u64, _y: u64, _u: u64) {
    SAID.lock().unwrap().push("finish".into());
}
extern "C" fn cancelled(_t: u64, _s: u64, _y: u64, _u: u64) {
    SAID.lock().unwrap().push("cancel".into());
}
extern "C" fn paused(_t: u64, _s: u64, _y: u64, _u: u64) {
    SAID.lock().unwrap().push("pause".into());
}
extern "C" fn continued(_t: u64, _s: u64, _y: u64, _u: u64) {
    SAID.lock().unwrap().push("continue".into());
}
extern "C" fn word(_t: u64, _s: u64, _y: u64, at: usize, len: usize, u: u64) {
    let all = text(msg!(u, "speechString"() -> u64));
    SAID.lock().unwrap().push(all[at..at + len].to_string());
}
fn said(what: &str) -> bool {
    SAID.lock().unwrap().iter().any(|s| s == what)
}

static WRITTEN: Mutex<Vec<usize>> = Mutex::new(Vec::new());
extern "C" fn written(_b: u64, buffer: u64) {
    WRITTEN.lock().unwrap().push(msg!(buffer, "frameLength"() -> u32) as usize);
}

#[test]
fn a_synthesizer_speaks_pauses_and_stops() {
    on_main_thread(run_a_synthesizer_speaks_pauses_and_stops);
}
fn run_a_synthesizer_speaks_pauses_and_stops() {
    let _t = turn();
    syms();
    let voice = msg!(class("AVSpeechSynthesisVoice"), "voiceWithLanguage:"(ns("en-US") => u64) -> u64);
    if voice == 0 {
        eprintln!("SKIP: libflite is not installed");
        return;
    }
    assert_eq!(msg!(class("AVSpeechSynthesisVoice"), "voiceWithLanguage:"(ns("ja-JP") => u64) -> u64), 0);
    define(
        "SpeechTestDelegate",
        "NSObject",
        &[],
        &[
            ("speechSynthesizer:didStartSpeechUtterance:", started as Imp),
            ("speechSynthesizer:didFinishSpeechUtterance:", finished as Imp),
            ("speechSynthesizer:didCancelSpeechUtterance:", cancelled as Imp),
            ("speechSynthesizer:didPauseSpeechUtterance:", paused as Imp),
            ("speechSynthesizer:didContinueSpeechUtterance:", continued as Imp),
            ("speechSynthesizer:willSpeakRangeOfSpeechString:utterance:", word as Imp),
        ],
    );
    let device = backend::null_device("speech test", true);
    backend::null_set_default_output(device);
    let (y, d) = (new_object("AVSpeechSynthesizer"), new_object("SpeechTestDelegate"));
    msg!(y.id(), "setDelegate:"(d.id() => u64) -> ());
    let utterance = |s: &str| {
        let u = msg!(class("AVSpeechUtterance"), "speechUtteranceWithString:"(ns(s) => u64) -> u64);
        msg!(u, "setVoice:"(voice => u64) -> ());
        u
    };
    assert_eq!(msg!(utterance("x"), "rate"() -> f32), unsafe { *(syms()["_AVSpeechUtteranceDefaultSpeechRate"] as *const f32) });
    msg!(y.id(), "speakUtterance:"(utterance("Hello small world") => u64) -> ());
    assert_eq!(msg!(y.id(), "isSpeaking"() -> u8), 1);
    wait_on_main("the word", || said("small"));
    assert_eq!(msg!(y.id(), "pauseSpeakingAtBoundary:"(0 => i64) -> u8), 1);
    wait_on_main("the pause", || said("pause"));
    assert_eq!(msg!(y.id(), "isPaused"() -> u8), 1);
    assert_eq!(msg!(y.id(), "continueSpeaking"() -> u8), 1);
    wait_on_main("the end", || said("finish"));
    assert_eq!(std::mem::take(&mut *SAID.lock().unwrap()), ["start", "Hello", "small", "pause", "continue", "world", "finish"]);
    let loudest = backend::null_take(device).unwrap().0.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!(loudest > 0.1, "{loudest}");

    msg!(y.id(), "speakUtterance:"(utterance("This sentence is stopped before it ends") => u64) -> ());
    wait_on_main("the start", || said("start"));
    assert_eq!(msg!(y.id(), "stopSpeakingAtBoundary:"(1 => i64) -> u8), 1);
    wait_on_main("the stop", || said("cancel"));
    assert!(!said("ends"));
    wait_on_main("silence", || msg!(y.id(), "isSpeaking"() -> u8) == 0);

    let b = block(written as *const () as usize, 0);
    msg!(y.id(), "writeUtterance:toBufferCallback:"(utterance("To a file") => u64, b.id() => u64) -> ());
    wait_for("the last buffer", || WRITTEN.lock().unwrap().last() == Some(&0));
    assert!(WRITTEN.lock().unwrap().iter().sum::<usize>() > 5000);
}
