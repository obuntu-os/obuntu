//! AVFoundation assets, readers and sample-buffer renderers with the real CoreVideo and
//! QuartzCore of this tree. Sound goes to a silent recording device.

mod common;

use common::*;
use obuntu_bridge_audio::backend;
use obuntu_bridge_audio::cf::{self, CFTypeRef};
use obuntu_bridge_media::avf::util::{array_items, class, dict, new_object, ns, number, text, Strong};
use obuntu_bridge_media::time::{CMTime, CMTimeRange};

fn sample_fn<R>(name: &str, s: u64) -> R {
    let f: extern "C" fn(u64) -> R = unsafe { std::mem::transmute(syms()[name]) };
    f(s)
}
fn pts(s: u64) -> f64 {
    sample_fn::<CMTime>("_CMSampleBufferGetPresentationTimeStamp", s).seconds()
}
fn asset(path: &std::path::Path) -> u64 {
    syms();
    let url = msg!(class("NSURL"), "fileURLWithPath:"(ns(path.to_str().unwrap()) => u64) -> u64);
    msg!(class("AVURLAsset"), "URLAssetWithURL:options:"(url => u64, 0 => u64) -> u64)
}
fn track(asset: u64, media: &str) -> u64 {
    array_items(msg!(asset, "tracksWithMediaType:"(ns(media) => u64) -> u64))[0]
}

/// All samples of one track read with `settings`.
fn read_all(asset: u64, media: &str, settings: u64) -> Vec<u64> {
    let mut err = 0u64;
    let reader = msg!(class("AVAssetReader"), "assetReaderWithAsset:error:"(asset => u64, &mut err => &mut u64) -> u64);
    let out = msg!(class("AVAssetReaderTrackOutput"), "assetReaderTrackOutputWithTrack:outputSettings:"(track(asset, media) => u64, settings => u64) -> u64);
    assert_eq!(msg!(reader, "canAddOutput:"(out => u64) -> u8), 1);
    msg!(reader, "addOutput:"(out => u64) -> ());
    assert_eq!(msg!(reader, "startReading"() -> u8), 1, "{}", text(msg!(msg!(reader, "error"() -> u64), "localizedDescription"() -> u64)));
    let mut all = Vec::new();
    loop {
        match msg!(out, "copyNextSampleBuffer"() -> u64) {
            0 => break,
            s => all.push(s),
        }
    }
    assert_eq!(msg!(reader, "status"() -> i64), 2, "completed");
    all
}
fn free(samples: Vec<u64>) {
    samples.into_iter().for_each(|s| cf::release(s as CFTypeRef));
}

#[test]
fn an_asset_describes_its_tracks() {
    let a = asset(&movie());
    assert_eq!(array_items(msg!(a, "tracks"() -> u64)).len(), 2);
    let d = msg!(a, big "duration"() -> CMTime).seconds();
    assert!((d - 1.0).abs() < 0.05, "{d}");
    let v = track(a, "vide");
    assert_eq!(msg!(v, "nominalFrameRate"() -> f32), 25.0);
    #[repr(C)]
    struct Size(f64, f64);
    let size = msg!(v, "naturalSize"() -> Size);
    assert_eq!((size.0, size.1), (160.0, 120.0));
    assert_eq!(msg!(v, "asset"() -> u64), a);
    let r = msg!(v, big "timeRange"() -> CMTimeRange);
    assert!((r.duration.seconds() - 1.0).abs() < 0.01);
    let desc = array_items(msg!(v, "formatDescriptions"() -> u64))[0];
    assert_eq!(sample_fn::<u32>("_CMFormatDescriptionGetMediaSubType", desc), u32::from_be_bytes(*b"avc1"));

    let missing = asset(std::path::Path::new("/nonexistent.mp4"));
    assert_eq!((msg!(missing, "isReadable"() -> u8), msg!(missing, "isPlayable"() -> u8)), (0, 0));
    let mut err = 0u64;
    assert_eq!(msg!(class("AVAssetReader"), "assetReaderWithAsset:error:"(missing => u64, &mut err => &mut u64) -> u64), 0);
    assert_eq!(msg!(err, "code"() -> i64), -11828);
}

/// Of two sounds the file has one switched off.
#[test]
fn a_track_that_is_off_says_so() {
    let path = movie().with_file_name(format!("two-{}.mp4", std::process::id()));
    let made = std::process::Command::new("ffmpeg")
        .args(["-nostdin", "-y", "-loglevel", "error", "-f", "lavfi", "-i", "sine=duration=0.2", "-map", "0:a", "-map", "0:a", "-c:a", "aac"])
        .args(["-disposition:a:0", "default", "-disposition:a:1", "0"])
        .arg(&path)
        .status()
        .unwrap();
    assert!(made.success());
    let on: Vec<u8> = array_items(msg!(asset(&path), "tracks"() -> u64)).into_iter().map(|t| msg!(t, "isEnabled"() -> u8)).collect();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(on, [1, 0]);
}

#[test]
fn values_box_times() {
    syms();
    let v = msg!(class("NSValue"), "valueWithCMTime:"(CMTime::new(5, 30) => CMTime) -> u64);
    assert_eq!(msg!(v, big "CMTimeValue"() -> CMTime), CMTime::new(5, 30));
}

#[test]
fn a_reader_hands_out_compressed_and_decoded_video() {
    let a = asset(&movie());
    let raw = read_all(a, "vide", 0);
    assert_eq!(raw.len(), 25);
    assert!(raw.iter().all(|s| sample_fn::<u64>("_CMSampleBufferGetDataBuffer", *s) != 0));
    free(raw);

    let bgra = u32::from_be_bytes(*b"BGRA");
    let frames = read_all(a, "vide", dict(&[("PixelFormatType", number(bgra as i64))]));
    assert_eq!(frames.len(), 25);
    for (i, s) in frames.iter().enumerate() {
        assert!((pts(*s) - i as f64 / 25.0).abs() < 1e-6, "frame {i} at {}", pts(*s));
        let image = sample_fn::<u64>("_CMSampleBufferGetImageBuffer", *s);
        assert_eq!(sample_fn::<u32>("_CVPixelBufferGetPixelFormatType", image), bgra);
        assert_eq!(sample_fn::<usize>("_CVPixelBufferGetWidth", image), 160);
    }
    free(frames);
}

#[test]
fn every_picture_has_its_own_time() {
    let bgra = u32::from_be_bytes(*b"BGRA");
    let frames = read_all(asset(&ramp()), "vide", dict(&[("PixelFormatType", number(bgra as i64))]));
    let seen: Vec<(f64, f64)> = frames
        .iter()
        .map(|s| {
            let image = sample_fn::<u64>("_CMSampleBufferGetImageBuffer", *s);
            let at = sample_fn::<usize>("_CVPixelBufferGetBaseAddress", image) + 32 * sample_fn::<usize>("_CVPixelBufferGetBytesPerRow", image) + 4 * 32;
            (pts(*s), unsafe { *(at as *const u8) } as f64 / 255.0)
        })
        .collect();
    assert!(seen.iter().all(|(t, v)| (t - v).abs() < 0.03), "{seen:?}");
    free(frames);
}

#[test]
fn a_reader_decodes_sound_to_the_asked_layout() {
    let a = asset(&movie());
    let settings = dict(&[("AVFormatIDKey", number(u32::from_be_bytes(*b"lpcm") as i64)), ("AVLinearPCMBitDepthKey", number(16)), ("AVNumberOfChannelsKey", number(1)), ("AVSampleRateKey", number(24000))]);
    let samples = read_all(a, "soun", settings);
    let mut pcm: Vec<f32> = Vec::new();
    for s in &samples {
        assert!((pts(*s) - pcm.len() as f64 / 24000.0).abs() < 0.05);
        let block = sample_fn::<u64>("_CMSampleBufferGetDataBuffer", *s);
        let mut bytes = vec![0u8; sample_fn::<usize>("_CMBlockBufferGetDataLength", block)];
        let copy: extern "C" fn(u64, usize, usize, *mut u8) -> i32 = unsafe { std::mem::transmute(syms()["_CMBlockBufferCopyDataBytes"]) };
        assert_eq!(copy(block, 0, bytes.len(), bytes.as_mut_ptr()), 0);
        pcm.extend(bytes.chunks_exact(2).map(|b| i16::from_ne_bytes([b[0], b[1]]) as f32 / 32768.0));
    }
    free(samples);
    assert!((23000..26000).contains(&pcm.len()), "{}", pcm.len());
    let middle = &pcm[4000..16000];
    assert!(tone(middle, 24000.0, 440.0) > 0.1 && tone(middle, 24000.0, 700.0) < 0.005);
}

#[test]
fn queued_sound_plays_in_time_with_its_synchronizer() {
    let _turn = turn();
    let a = asset(&movie());
    let samples = read_all(a, "soun", 0);
    let device = backend::null_device("renderer test", true);
    backend::null_set_default_output(device);
    let renderer = new_object("AVSampleBufferAudioRenderer");
    let sync = new_object("AVSampleBufferRenderSynchronizer");
    let (r, s) = (renderer.id(), sync.id());
    msg!(s, "addRenderer:"(r => u64) -> ());
    msg!(r, "setVolume:"(0.5 => f32) -> ());
    assert_eq!(msg!(r, "volume"() -> f32), 0.5);
    for x in &samples {
        msg!(r, "enqueueSampleBuffer:"(*x => u64) -> ());
    }
    assert_eq!(msg!(r, "status"() -> i64), 1);
    std::thread::sleep(std::time::Duration::from_millis(100));
    let silent = backend::null_take(device).unwrap().0;
    assert!(!silent.is_empty() && silent.iter().all(|v| *v == 0.0), "nothing plays before the clock runs");
    msg!(s, "setRate:time:"(1.0 => f32, CMTime::new(1, 4) => CMTime) -> ());
    assert_eq!(msg!(s, "rate"() -> f32), 1.0);
    std::thread::sleep(std::time::Duration::from_millis(400));
    let now = msg!(s, big "currentTime"() -> CMTime).seconds();
    assert!((0.6..0.9).contains(&now), "{now}");
    let (pcm, rate, ch) = backend::null_take(device).unwrap();
    let mono: Vec<f32> = pcm.chunks_exact(ch as usize).map(|c| c[0]).skip_while(|v| *v == 0.0).collect();
    assert!(mono.len() > 9600, "{}", mono.len());
    let level = tone(&mono[1000..9000], rate as f64, 440.0);
    // ffmpeg's sine has an amplitude of 1/8, halved by the volume.
    assert!((level - 0.0625).abs() < 0.01, "{level}");
    msg!(s, "setRate:"(0.0 => f32) -> ());
    msg!(r, "flush"() -> ());
    assert_eq!(msg!(r, "status"() -> i64), 0);
    free(samples);
}

#[test]
fn a_display_layer_shows_compressed_pictures_when_they_are_due() {
    let a = asset(&movie());
    let samples = read_all(a, "vide", 0);
    let layer = new_object("AVSampleBufferDisplayLayer");
    let sync = new_object("AVSampleBufferRenderSynchronizer");
    let (l, s) = (layer.id(), sync.id());
    assert_eq!(text(msg!(l, "videoGravity"() -> u64)), "AVLayerVideoGravityResizeAspect");
    msg!(s, "addRenderer:"(l => u64) -> ());
    for x in &samples {
        msg!(l, "enqueueSampleBuffer:"(*x => u64) -> ());
    }
    assert_eq!(msg!(l, "status"() -> i64), 1);
    assert_eq!(msg!(l, "contents"() -> u64), 0, "the clock is stopped");
    msg!(s, "setRate:time:"(1.0 => f32, CMTime::new(0, 1) => CMTime) -> ());
    wait_for("the first picture", || msg!(l, "contents"() -> u64) != 0);
    let first = msg!(l, "contents"() -> u64);
    wait_for("another picture", || ![0, first].contains(&msg!(l, "contents"() -> u64)));
    let shown = msg!(l, "copyDisplayedPixelBuffer"() -> u64);
    assert_eq!(sample_fn::<usize>("_CVPixelBufferGetHeight", shown), 120);
    msg!(l, "flushAndRemoveImage"() -> ());
    assert_eq!(msg!(l, "contents"() -> u64), 0);
    free(samples);
}

#[test]
fn a_broken_stream_fails_the_layer_until_it_is_flushed() {
    let a = asset(&movie());
    // Sound has no picture to decode.
    let samples = read_all(a, "soun", 0);
    let layer = new_object("AVSampleBufferDisplayLayer");
    let l = layer.id();
    msg!(l, "enqueueSampleBuffer:"(samples[0] => u64) -> ());
    assert_eq!((msg!(l, "status"() -> i64), msg!(l, "requiresFlushToResumeDecoding"() -> u8)), (2, 1));
    assert_ne!(msg!(l, "error"() -> u64), 0);
    msg!(l, "flush"() -> ());
    assert_eq!((msg!(l, "status"() -> i64), msg!(l, "requiresFlushToResumeDecoding"() -> u8)), (0, 0));
    free(samples);
}

#[test]
fn state_goes_away_with_its_object() {
    syms();
    let layer = new_object("AVSampleBufferDisplayLayer");
    let id = layer.id();
    obuntu_bridge_media::avf::renderers::follow(id, Some(obuntu_bridge_media::avf::renderers::Timebase::new()));
    drop::<Strong>(layer);
    assert!(obuntu_bridge_media::avf::renderers::timebase_of(id).is_none());
}
