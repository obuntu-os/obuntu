//! AVPlayer and its relatives, playing generated files into a silent device and a layer.

mod common;

use common::*;
use obuntu_bridge_audio::backend;
use obuntu_bridge_media::avf::util::{array, array_items, class, define, new_object, ns, Imp};
use obuntu_bridge_media::time::{CMTime, CMTimeRange};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, Once};

static ENDED: Mutex<Vec<u64>> = Mutex::new(Vec::new());
extern "C" fn did_end(_t: u64, _s: u64, note: u64) {
    ENDED.lock().unwrap().push(msg!(note, "object"() -> u64));
}

/// The main queue and the default output belong to one test at a time.
fn setup() -> (MutexGuard<'static, ()>, u32) {
    let t = turn();
    syms();
    observe_ends();
    ENDED.lock().unwrap().clear();
    let device = backend::null_device("player test", true);
    backend::null_set_default_output(device);
    (t, device)
}
/// Registered once: the notification centre does not notice when an observer goes away.
fn observe_ends() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        define("PlayerTestObserver", "NSObject", &[], &[("ended:", did_end as Imp)]);
        let o = new_object("PlayerTestObserver").into_owned();
        let center = msg!(class("NSNotificationCenter"), "defaultCenter"() -> u64);
        msg!(center, "addObserver:selector:name:object:"(o => u64, obuntu_abi_objc::selector::intern_sel("ended:") => *const std::ffi::c_char, ns("AVPlayerItemDidPlayToEndTimeNotification") => u64, 0 => u64) -> ());
    });
}
fn item(path: &Path) -> u64 {
    let url = msg!(class("NSURL"), "fileURLWithPath:"(ns(path.to_str().unwrap()) => u64) -> u64);
    msg!(class("AVPlayerItem"), "playerItemWithURL:"(url => u64) -> u64)
}
fn time(p: u64) -> f64 {
    msg!(p, big "currentTime"() -> CMTime).seconds()
}
fn t(seconds: f64) -> CMTime {
    CMTime::new((seconds * 600.0) as i64, 600)
}
/// Brightness of the picture in a layer, 0 to 1; `None` before the first one.
fn brightness(layer: u64) -> Option<f64> {
    let picture = msg!(layer, "copyDisplayedPixelBuffer"() -> u64);
    if picture == 0 {
        return None;
    }
    let call = |name: &str| -> usize {
        let f: extern "C" fn(u64) -> usize = unsafe { std::mem::transmute(syms()[name]) };
        f(picture)
    };
    let middle = unsafe { *((call("_CVPixelBufferGetBaseAddress") + 32 * call("_CVPixelBufferGetBytesPerRow") + 4 * 32) as *const u8) };
    call("_CVPixelBufferRelease");
    Some(middle as f64 / 255.0)
}

#[test]
fn a_movie_plays_to_its_end() {
    on_main_thread(run_a_movie_plays_to_its_end);
}
fn run_a_movie_plays_to_its_end() {
    let (_t, device) = setup();
    let i = item(&movie());
    let p = msg!(class("AVPlayer"), "playerWithPlayerItem:"(i => u64) -> u64);
    assert_eq!((msg!(p, "rate"() -> f32), msg!(p, "currentItem"() -> u64)), (0.0, i));
    wait_on_main("the item", || msg!(i, "status"() -> i64) == 1);
    assert!((msg!(i, big "duration"() -> CMTime).seconds() - 1.0).abs() < 0.05);
    let ticks = AtomicUsize::new(0);
    extern "C" fn tick(b: *const TestBlock, at: CMTime) {
        assert!(at.seconds() >= 0.0);
        unsafe { (*((*b).ctx as *const AtomicUsize)).fetch_add(1, Ordering::SeqCst) };
    }
    let b = block(tick as *const () as usize, &ticks as *const _ as usize);
    let token = msg!(p, "addPeriodicTimeObserverForInterval:queue:usingBlock:"(t(0.1) => CMTime, 0 => u64, b.id() => u64) -> u64);
    msg!(p, "setVolume:"(0.5 => f32) -> ());
    msg!(p, "play"() -> ());
    let started = std::time::Instant::now();
    wait_on_main("playing", || msg!(p, "timeControlStatus"() -> i64) == 2);
    wait_on_main("the end", || ENDED.lock().unwrap().as_slice() == [i]);
    let took = started.elapsed().as_secs_f64();
    assert!((0.95..1.6).contains(&took), "{took}");
    assert_eq!(msg!(p, "rate"() -> f32), 0.0);
    wait_on_main("paused", || msg!(p, "timeControlStatus"() -> i64) == 0);
    let n = ticks.load(Ordering::SeqCst);
    assert!((7..=12).contains(&n), "{n} ticks");
    msg!(p, "removeTimeObserver:"(token => u64) -> ());
    let (pcm, rate, ch) = backend::null_take(device).unwrap();
    let mono: Vec<f32> = pcm.chunks_exact(ch as usize).map(|c| c[0]).skip_while(|v| *v == 0.0).collect();
    assert!(mono.len() > 40000, "{}", mono.len());
    let level = tone(&mono[4000..36000], rate as f64, 440.0);
    assert!((level - 0.0625).abs() < 0.01, "{level}");
}

#[test]
fn a_layer_follows_seeks_and_pauses() {
    on_main_thread(run_a_layer_follows_seeks_and_pauses);
}
fn run_a_layer_follows_seeks_and_pauses() {
    let _t = setup();
    let p = msg!(class("AVPlayer"), "playerWithPlayerItem:"(item(&ramp()) => u64) -> u64);
    let layer = msg!(class("AVPlayerLayer"), "playerLayerWithPlayer:"(p => u64) -> u64);
    #[derive(Clone, Copy, Debug, PartialEq)]
    #[repr(C)]
    struct Rect(f64, f64, f64, f64);
    msg!(layer, "setBounds:"(Rect(0.0, 0.0, 200.0, 100.0) => Rect) -> ());
    wait_on_main("the first picture", || msg!(layer, "isReadyForDisplay"() -> u8) == 1);
    assert!(brightness(layer).unwrap() < 0.05, "the first picture shows while paused");
    assert_eq!(msg!(layer, big "videoRect"() -> Rect), Rect(50.0, 0.0, 100.0, 100.0));

    let done = AtomicUsize::new(0);
    extern "C" fn finished(b: *const TestBlock, ok: u8) {
        unsafe { (*((*b).ctx as *const AtomicUsize)).fetch_add(1 + 10 * ok as usize, Ordering::SeqCst) };
    }
    let b = block(finished as *const () as usize, &done as *const _ as usize);
    msg!(p, "seekToTime:completionHandler:"(t(0.6) => CMTime, b.id() => u64) -> ());
    assert!((time(p) - 0.6).abs() < 1e-3, "the new time counts at once");
    wait_on_main("the seek", || done.load(Ordering::SeqCst) == 11);
    wait_on_main("its picture", || brightness(layer).is_some_and(|v| (v - 0.6).abs() < 0.05));
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!((time(p) - 0.6).abs() < 1e-3, "still paused");

    msg!(p, "setRate:"(0.5 => f32) -> ());
    wait_on_main("later pictures", || brightness(layer).is_some_and(|v| v > 0.7));
    // A busy computer may delay one picture, not the following ones.
    wait_on_main("a picture on time", || (time(p) - brightness(layer).unwrap()).abs() < 0.08);
    msg!(p, "pause"() -> ());
    let at = time(p);
    std::thread::sleep(std::time::Duration::from_millis(60));
    assert_eq!(time(p), at);
    msg!(layer, "setPlayer:"(0 => u64) -> ());
    assert_eq!((msg!(layer, "contents"() -> u64), msg!(layer, "isReadyForDisplay"() -> u8)), (0, 0));
}

#[test]
fn a_queue_plays_its_items_in_turn() {
    on_main_thread(run_a_queue_plays_its_items_in_turn);
}
fn run_a_queue_plays_its_items_in_turn() {
    let _t = setup();
    let short = generate("short.wav", "-f lavfi -i sine=frequency=440:sample_rate=48000 -t 0.25").unwrap();
    let (a, b, bad) = (item(&short), item(&short), item(Path::new("/nonexistent.mp4")));
    let p = msg!(class("AVQueuePlayer"), "queuePlayerWithItems:"(array(&[a, b]) => u64) -> u64);
    assert_eq!(array_items(msg!(p, "items"() -> u64)), [a, b]);
    assert_eq!(msg!(p, "canInsertItem:afterItem:"(a => u64, 0 => u64) -> u8), 0);
    msg!(p, "play"() -> ());
    wait_on_main("both ends", || ENDED.lock().unwrap().as_slice() == [a, b]);
    wait_on_main("the empty queue", || msg!(p, "currentItem"() -> u64) == 0);
    msg!(p, "insertItem:afterItem:"(bad => u64, 0 => u64) -> ());
    wait_on_main("the failure", || msg!(bad, "status"() -> i64) == 2);
    assert_eq!(msg!(msg!(bad, "error"() -> u64), "code"() -> i64), -11828);
}

#[test]
fn a_looper_repeats_part_of_an_item() {
    on_main_thread(run_a_looper_repeats_part_of_an_item);
}
fn run_a_looper_repeats_part_of_an_item() {
    let _t = setup();
    let p = new_object("AVQueuePlayer");
    let range = CMTimeRange { start: t(0.3), duration: t(0.2) };
    let l = msg!(class("AVPlayerLooper"), "playerLooperWithPlayer:templateItem:timeRange:"(p.id() => u64, item(&movie()) => u64, range => CMTimeRange) -> u64);
    msg!(p.id(), "play"() -> ());
    let mut times = Vec::new();
    wait_on_main("three rounds", || {
        times.push(time(p.id()));
        msg!(l, "loopCount"() -> i64) >= 3
    });
    assert!(times.iter().all(|t| (0.0..0.56).contains(t)), "{times:?}");
    msg!(l, "disableLooping"() -> ());
    let n = ENDED.lock().unwrap().len();
    wait_on_main("the last round", || ENDED.lock().unwrap().len() > n && msg!(p.id(), "currentItem"() -> u64) == 0);
}

#[test]
fn a_released_player_goes_silent() {
    on_main_thread(run_a_released_player_goes_silent);
}
fn run_a_released_player_goes_silent() {
    let (_t, device) = setup();
    let p = new_object("AVPlayer");
    msg!(p.id(), "replaceCurrentItemWithPlayerItem:"(item(&movie()) => u64) -> ());
    msg!(p.id(), "play"() -> ());
    let mut heard = false;
    wait_on_main("sound", || {
        heard |= backend::null_take(device).unwrap().0.iter().any(|v| *v != 0.0);
        heard
    });
    drop(p);
    run_main(0.1);
    backend::null_take(device);
    std::thread::sleep(std::time::Duration::from_millis(80));
    assert!(backend::null_take(device).unwrap().0.iter().all(|v| *v == 0.0));
}
