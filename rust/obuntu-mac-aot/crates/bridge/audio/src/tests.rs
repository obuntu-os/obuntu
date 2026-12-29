//! Behaviour of the C entry points an app uses, on silent recording devices.

use crate::types::*;
use crate::{backend, guest, hal, queue, unit};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const SCOPE_GLOBAL: u32 = 0;
const SCOPE_INPUT: u32 = 1;
const SCOPE_OUTPUT: u32 = 2;

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn captured(dev: u32) -> Vec<f32> {
    backend::null_captured(dev).map(|c| c.0).unwrap_or_default()
}

unsafe fn output_unit(dev: u32, fmt: Asbd) -> u64 {
    let desc = unit::CompDesc { ty: unit::T_OUTPUT, sub: fourcc(b"ahal"), mfr: unit::MFR_APPLE, ..Default::default() };
    let mut au = 0u64;
    assert_eq!(unit::AudioComponentInstanceNew(unit::AudioComponentFindNext(0, &desc), &mut au), 0);
    assert_eq!(unit::AudioUnitSetProperty(au, 2000, SCOPE_GLOBAL, 0, &dev as *const u32 as *const u8, 4), 0);
    assert_eq!(unit::AudioUnitSetProperty(au, 8, SCOPE_INPUT, 0, &fmt as *const Asbd as *const u8, 40), 0);
    au
}

/// Left = 0.25, right = -0.5.
extern "C" fn left_right(_: u64, _: *mut u32, _: *const AudioTimeStamp, _: u32, frames: u32, abl: *mut AudioBufferList) -> i32 {
    let bufs = unsafe { AudioBufferList::buffers(abl) };
    let out = unsafe { std::slice::from_raw_parts_mut(bufs[0].data as *mut f32, frames as usize * 2) };
    for f in out.chunks_exact_mut(2) {
        f.copy_from_slice(&[0.25, -0.5]);
    }
    0
}

static NOTIFY_FLAGS: AtomicU32 = AtomicU32::new(0);
extern "C" fn notify(_: u64, flags: *mut u32, _: *const AudioTimeStamp, _: u32, _: u32, _: *mut AudioBufferList) -> i32 {
    NOTIFY_FLAGS.fetch_or(unsafe { *flags }, Ordering::SeqCst);
    0
}

#[test]
fn output_unit_applies_channel_map_and_notifies_around_render() {
    backend::force_null();
    let dev = backend::null_device("mapped sink", true);
    unsafe {
        let au = output_unit(dev, Asbd::pcm_f32(48000.0, 2, true));
        let cb = [left_right as *const () as u64, 0];
        assert_eq!(unit::AudioUnitSetProperty(au, 23, SCOPE_INPUT, 0, cb.as_ptr() as *const u8, 16), 0);
        // Swap the channels and leave a third one silent.
        let map = [1i32, 0, -1];
        assert_eq!(unit::AudioUnitSetProperty(au, 2002, SCOPE_OUTPUT, 0, map.as_ptr() as *const u8, 12), 0);
        assert_eq!(unit::AudioUnitAddRenderNotify(au, notify as *const () as u64, 0), 0);
        assert_eq!(unit::AudioUnitInitialize(au), 0);
        assert_eq!(unit::AudioOutputUnitStart(au), 0);
        wait_for("rendered audio", || captured(dev).len() >= 3 * 512);
        assert_eq!(unit::AudioComponentInstanceDispose(au), 0);
    }
    assert_eq!(&captured(dev)[..3], &[-0.5, 0.25, 0.0]);
    assert_eq!(NOTIFY_FLAGS.load(Ordering::SeqCst), 0b1100, "pre- and post-render");
}

#[test]
fn render_fills_buffers_the_caller_left_null() {
    unsafe {
        let au = output_unit(0, Asbd::pcm_f32(48000.0, 2, true));
        let out = Asbd::pcm_f32(48000.0, 2, true);
        let cb = [left_right as *const () as u64, 0];
        unit::AudioUnitSetProperty(au, 23, SCOPE_INPUT, 0, cb.as_ptr() as *const u8, 16);
        assert_ne!(unit::AudioUnitSetProperty(au, 8, SCOPE_OUTPUT, 0, &out as *const Asbd as *const u8, 40), 0, "device side is read-only");
        let mut abl = AudioBufferList { n: 1, pad: 0, first: AudioBuffer { channels: 2, size: 0, data: std::ptr::null_mut() } };
        // The device side of a stereo test device is planar; a single buffer is too few for it.
        let mut flags = 0;
        let r = unit::AudioUnitRender(au, &mut flags, std::ptr::null(), 0, 64, &mut abl);
        assert_eq!(r, AU_INVALID_PARAMETER);
        let mut two = [2u64, 1, 0, 1, 0];
        let abl = two.as_mut_ptr() as *mut AudioBufferList;
        assert_eq!(unit::AudioUnitRender(au, &mut flags, std::ptr::null(), 0, 64, abl), 0);
        let bufs = AudioBufferList::buffers(abl);
        assert_eq!((bufs[0].size, bufs[1].size), (256, 256));
        assert_eq!((*(bufs[0].data as *const f32), *(bufs[1].data as *const f32)), (0.25, -0.5));
        unit::AudioComponentInstanceDispose(au);
    }
}

#[test]
fn unimplemented_unit_properties_are_refused() {
    unsafe {
        let au = output_unit(0, Asbd::pcm_f32(48000.0, 2, true));
        let one = 1u32;
        for id in [0u32, 21, 36, 37, 54, 2004, 2007, 2100, 2108] {
            assert_eq!(unit::AudioUnitSetProperty(au, id, SCOPE_GLOBAL, 0, &one as *const u32 as *const u8, 4), AU_INVALID_PROPERTY, "property {id}");
        }
        unit::AudioComponentInstanceDispose(au);
    }
}

static FAILURES: AtomicU32 = AtomicU32::new(0);
extern "C" fn failing(_: u64, _: *mut u32, _: *const AudioTimeStamp, _: u32, _: u32, _: *mut AudioBufferList) -> i32 {
    FAILURES.fetch_add(1, Ordering::SeqCst);
    -4321
}

#[test]
fn render_errors_play_silence_and_are_reported() {
    backend::force_null();
    let dev = backend::null_device("failing sink", true);
    unsafe {
        let au = output_unit(dev, Asbd::pcm_f32(48000.0, 2, true));
        let cb = [failing as *const () as u64, 0];
        unit::AudioUnitSetProperty(au, 23, SCOPE_INPUT, 0, cb.as_ptr() as *const u8, 16);
        assert_eq!(unit::AudioOutputUnitStart(au), 0);
        wait_for("a failed render", || FAILURES.load(Ordering::SeqCst) > 1);
        let (mut e, mut size) = (0i32, 4u32);
        assert_eq!(unit::AudioUnitGetProperty(au, 22, SCOPE_GLOBAL, 0, &mut e as *mut i32 as *mut u8, &mut size), 0);
        assert_eq!(e, -4321);
        unit::AudioComponentInstanceDispose(au);
    }
    assert!(captured(dev).iter().all(|v| *v == 0.0));
}

// --- AudioQueue ---

static RETURNED: AtomicU32 = AtomicU32::new(0);
extern "C" fn count_returned(_: u64, _: u64, _: u64) {
    RETURNED.fetch_add(1, Ordering::SeqCst);
}

unsafe fn fill(q: u64, samples: &[f32]) -> u64 {
    let mut b = 0u64;
    assert_eq!(queue::AudioQueueAllocateBuffer(q, samples.len() as u32 * 4, &mut b), 0);
    let data = *((b + 8) as *const *mut f32);
    std::ptr::copy_nonoverlapping(samples.as_ptr(), data, samples.len());
    *((b + 16) as *mut u32) = samples.len() as u32 * 4;
    b
}

unsafe fn use_device(q: u64, dev: u32) {
    let uid = crate::cf::str_new(&backend::device(dev).unwrap().uid);
    assert_eq!(queue::AudioQueueSetProperty(q, fourcc(b"aqcd"), &uid as *const _ as *const u8, 8), 0);
}

#[test]
fn queue_schedules_trims_and_stops_after_the_last_buffer() {
    backend::force_null();
    let dev = backend::null_device("queue sink", true);
    unsafe {
        let mut q = 0u64;
        let fmt = Asbd::pcm_f32(48000.0, 1, true);
        assert_eq!(queue::AudioQueueNewOutput(&fmt, count_returned as *const () as u64, 0, 0, 0, 0, &mut q), 0);
        use_device(q, dev);
        let ramp: Vec<f32> = (0..600).map(|i| i as f32 / 1000.0).collect();
        let first = fill(q, &ramp);
        let mut starts = AudioTimeStamp::default();
        // Drop 100 frames at the start and 200 at the end: 300 frames remain.
        assert_eq!(queue::AudioQueueEnqueueBufferWithParameters(q, first, 0, std::ptr::null(), 100, 200, 0, std::ptr::null(), std::ptr::null(), &mut starts), 0);
        assert_eq!(starts.sample_time, 0.0);
        // Then half a second of... nothing until sample 1000.
        let at = AudioTimeStamp { sample_time: 1000.0, flags: TS_SAMPLE_TIME_VALID, ..Default::default() };
        let second = fill(q, &[0.9; 50]);
        assert_eq!(queue::AudioQueueEnqueueBufferWithParameters(q, second, 0, std::ptr::null(), 0, 0, 0, std::ptr::null(), &at, &mut starts), 0);
        assert_eq!(starts.sample_time, 1000.0);
        assert_eq!(queue::AudioQueueStart(q, std::ptr::null()), 0);
        let before = Instant::now();
        assert_eq!(queue::AudioQueueStop(q, 0), 0);
        assert!(before.elapsed() < Duration::from_millis(500), "a deferred stop must not block");
        wait_for("the queue to finish", || {
            let (mut running, mut size) = (1u32, 4u32);
            queue::AudioQueueGetProperty(q, fourcc(b"aqrn"), &mut running as *mut u32 as *mut u8, &mut size);
            running == 0
        });
        wait_for("both buffers back", || RETURNED.load(Ordering::SeqCst) == 2);
        assert_eq!(queue::AudioQueueDispose(q, 1), 0);
    }
    // The null sink records two channels' worth of nothing extra: this queue opened it in mono.
    let got = captured(dev);
    assert_eq!((got[0], got[299]), (0.1, 0.399));
    assert!(got[300..1000].iter().all(|v| *v == 0.0));
    assert!(got[1000..1050].iter().all(|v| *v == 0.9));
    assert!(got[1050..].iter().all(|v| *v == 0.0));
}

#[test]
fn queue_parameters_change_the_sound_and_unknown_ones_fail() {
    backend::force_null();
    let dev = backend::null_device("panned sink", true);
    unsafe {
        let mut q = 0u64;
        let fmt = Asbd::pcm_f32(48000.0, 2, true);
        assert_eq!(queue::AudioQueueNewOutput(&fmt, count_nothing as *const () as u64, 0, 0, 0, 0, &mut q), 0);
        use_device(q, dev);
        let b = fill(q, &[0.8; 2048]);
        assert_eq!(queue::AudioQueueEnqueueBuffer(q, b, 0, std::ptr::null()), 0);
        assert_eq!(queue::AudioQueueSetParameter(q, 1, 0.5), 0);
        assert_eq!(queue::AudioQueueSetParameter(q, 13, 1.0), 0);
        assert_eq!(queue::AudioQueueSetParameter(q, 3, 100.0), AQ_INVALID_PARAMETER, "pitch is not implemented");
        assert_eq!(queue::AudioQueueStart(q, std::ptr::null()), 0);
        wait_for("audio", || captured(dev).len() >= 1024);
        queue::AudioQueueDispose(q, 1);
        let planar = Asbd::pcm_f32(48000.0, 2, false);
        assert_eq!(queue::AudioQueueNewInput(&planar, 1, 0, 0, 0, 0, &mut q), AU_FORMAT_NOT_SUPPORTED);
    }
    let got = captured(dev);
    assert_eq!((got[0], got[1]), (0.0, 0.4), "panned fully right at half volume");
}
extern "C" fn count_nothing(_: u64, _: u64, _: u64) {}

// --- HAL ---

#[test]
fn listener_blocks_run_on_their_queue_until_removed() {
    use obuntu_abi_darwin::sync::dispatch_queue_create;
    use obuntu_abi_objc::blocks::host_block;
    static HITS: AtomicU64 = AtomicU64::new(0);
    static THREAD: Mutex<String> = Mutex::new(String::new());
    backend::force_null();
    let dev = backend::null_device("listened device", false);
    let addr = PropAddr { selector: fourcc(b"nsrt"), scope: fourcc(b"glob"), element: 0 };
    let q = dispatch_queue_create(c"hal-listener".as_ptr(), std::ptr::null()) as u64;
    let block = host_block(2, |a| {
        let got = unsafe { *(a[1] as *const PropAddr) };
        assert_eq!((a[0] as u32, got.selector), (1, fourcc(b"nsrt")));
        *THREAD.lock().unwrap() = std::thread::current().name().unwrap_or("").to_string();
        HITS.fetch_add(1, Ordering::SeqCst);
    });
    unsafe {
        assert_eq!(hal::AudioObjectAddPropertyListenerBlock(dev, &addr, q, block as *mut u8), 0);
        let set = |r: f64| hal::AudioObjectSetPropertyData(dev, &addr, 0, std::ptr::null(), 8, &r as *const f64 as *const u8);
        assert_eq!(set(44100.0), 0);
        wait_for("the listener", || HITS.load(Ordering::SeqCst) == 1);
        assert_ne!(*THREAD.lock().unwrap(), std::thread::current().name().unwrap_or(""));
        let (mut rate, mut size) = (0f64, 8u32);
        assert_eq!(hal::AudioObjectGetPropertyData(dev, &addr, 0, std::ptr::null(), &mut size, &mut rate as *mut f64 as *mut u8), 0);
        assert_eq!(rate, 44100.0);
        assert_eq!(set(12345.0), HW_ILLEGAL_OPERATION, "not an available rate");
        assert_eq!(hal::AudioObjectRemovePropertyListenerBlock(dev, &addr, q, block as *mut u8), 0);
        assert_eq!(set(48000.0), 0);
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(HITS.load(Ordering::SeqCst), 1);
    guest::release_block(block as u64);
}

#[test]
fn unknown_system_properties_are_not_reported() {
    for sel in [b"slep", b"unld", b"hogr", b"stmo", b"powh"] {
        let addr = PropAddr { selector: fourcc(sel), scope: fourcc(b"glob"), element: 0 };
        assert_eq!(unsafe { hal::AudioObjectHasProperty(hal::SYSTEM_OBJECT, &addr) }, 0);
    }
}

#[test]
fn every_symbol_is_registered_and_taps_stay_unresolved() {
    let mut syms = HashMap::new();
    crate::register_symbols(&mut syms);
    for s in [
        "_AudioObjectGetPropertyData", "_AudioDeviceCreateIOProcID", "_AudioDeviceDuck", "_AudioUnitRender",
        "_AudioConverterFillComplexBuffer", "_AudioFormatGetProperty", "_ExtAudioFileRead", "_AudioFileInitializeWithCallbacks",
        "_AudioQueueNewInput", "_AudioServicesPlaySystemSound", "_CAClockNew", "_MIDISendEventList",
        "_kMIDIPropertyDisplayName", "_AudioConvertHostTimeToNanos",
    ] {
        assert!(syms.contains_key(s), "{s}");
    }
    assert!(!syms.contains_key("_AudioHardwareCreateProcessTap"));
}

#[test]
fn float_parameters_reach_both_conventions() {
    let mut syms = HashMap::new();
    crate::register_symbols(&mut syms);
    let addr = syms["_AudioUnitSetParameter"];
    unsafe {
        let au = output_unit(0, Asbd::pcm_f32(48000.0, 2, true));
        let volume = || {
            let mut v = 0f32;
            assert_eq!(unit::AudioUnitGetParameter(au, 14, SCOPE_GLOBAL, 0, &mut v), 0);
            v
        };
        let intel: extern "C" fn(u64, u32, u32, u32, f32, u32) -> i32 = std::mem::transmute(addr);
        assert_eq!(intel(au, 14, SCOPE_GLOBAL, 0, 0.25, 0), 0);
        assert_eq!(volume(), 0.25);
        let body = obuntu_abi_swift::swiftcc::swift_entry_body(addr).unwrap();
        let mut f = crate::args::SwiftFrame { arch: 1, gpr: [au, 14, 0, 0, 0, 0], ..Default::default() };
        f.xmm[0] = 0.75f32.to_bits() as u64;
        body(&mut f);
        assert_eq!((f.ret[0], volume()), (0, 0.75));
        unit::AudioComponentInstanceDispose(au);
    }
}
