//! AVSampleBufferRenderSynchronizer, AVSampleBufferAudioRenderer and AVSampleBufferDisplayLayer:
//! what Chromium-style media pipelines use to play decoded or compressed samples against a timebase.
//! Audio goes to the audio backend (PipeWire), video is decoded with VideoToolbox's decoders and
//! shown as the layer's contents when the timebase reaches each frame's presentation time.

#![allow(non_snake_case, dead_code, clippy::missing_safety_doc)]

use super::util::*;
use crate::frameworks::audio::backend::{self, OpenSpec, StreamIo};
use crate::frameworks::audio::converter::Conv;
use crate::frameworks::audio::types::{Asbd, AudioBuffer};
use crate::frameworks::coremedia::{block, clock, cv, format, sample, time::{self, CMTime}};
use crate::frameworks::corefoundation::cf::{self, bridge, CFTypeRef};
use crate::frameworks::videotoolbox::session::{self as vt, CbRecord};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

// ------------------------------------------------------------------ synchronizer

struct Observer {
    token: u64,
    periodic: Option<CMTime>,
    boundaries: Vec<CMTime>,
    queue: u64,
    block: u64,
    last: f64,
    fired: Vec<bool>,
}

#[derive(Default)]
struct SyncState {
    timebase: usize,
    renderers: Vec<u64>,
    observers: Vec<Observer>,
    thread_stop: Option<Arc<AtomicBool>>,
    next_token: u64,
}
unsafe impl Send for SyncState {}
static SYNCS: States<SyncState> = States::new();

fn sync_timebase(this: u64) -> CFTypeRef {
    let st = SYNCS.of(this);
    let mut g = lock(&st);
    if g.timebase == 0 {
        let mut tb: CFTypeRef = std::ptr::null();
        unsafe { clock::CMTimebaseCreateWithSourceClock(std::ptr::null(), clock::CMClockGetHostTimeClock(), &mut tb) };
        g.timebase = tb as usize;
    }
    g.timebase as CFTypeRef
}

unsafe extern "C" fn sy_timebase(this: u64, _s: u64) -> u64 {
    sync_timebase(this) as u64
}
unsafe extern "C" fn sy_rate(this: u64, _s: u64) -> f32 {
    clock::CMTimebaseGetRate(sync_timebase(this)) as f32
}
unsafe extern "C" fn sy_set_rate(this: u64, _s: u64, rate: f32) {
    clock::CMTimebaseSetRate(sync_timebase(this), rate as f64);
    ensure_observer_thread(this);
}
unsafe extern "C" fn sy_set_rate_time(this: u64, _s: u64, rate: f32, t: CMTime) {
    let tb = sync_timebase(this);
    clock::CMTimebaseSetTime(tb, t);
    clock::CMTimebaseSetRate(tb, rate as f64);
    ensure_observer_thread(this);
}
unsafe extern "C" fn sy_set_rate_time_host(this: u64, _s: u64, rate: f32, t: CMTime, host: CMTime) {
    let tb = sync_timebase(this);
    clock::CMTimebaseSetRateAndAnchorTime(tb, rate as f64, t, host);
    ensure_observer_thread(this);
}
unsafe extern "C" fn sy_current_time(this: u64, _s: u64) -> CMTime {
    clock::CMTimebaseGetTime(sync_timebase(this))
}
unsafe extern "C" fn sy_add_renderer(this: u64, _s: u64, r: u64) {
    retain(r);
    let st = SYNCS.of(this);
    let tb = sync_timebase(this);
    lock(&st).renderers.push(r);
    attach_timebase(r, tb);
}
unsafe extern "C" fn sy_remove_renderer(this: u64, _s: u64, r: u64, _t: CMTime, handler: u64) {
    lock(&SYNCS.of(this)).renderers.retain(|x| *x != r);
    attach_timebase(r, std::ptr::null());
    release(r);
    let handler = copy_block(handler);
    run_on(0, move || call_block(handler, &[1]));
}
unsafe extern "C" fn sy_renderers(this: u64, _s: u64) -> u64 {
    ns_array(&lock(&SYNCS.of(this)).renderers.clone())
}
unsafe extern "C" fn sy_delays(_this: u64, _s: u64) -> u64 {
    0
}
unsafe extern "C" fn sy_set_delays(_this: u64, _s: u64, _v: u64) {}

unsafe extern "C" fn sy_add_periodic(this: u64, _s: u64, interval: CMTime, queue: u64, block: u64) -> u64 {
    let st = SYNCS.of(this);
    let mut g = lock(&st);
    g.next_token += 1;
    let token = g.next_token | (this << 20);
    let b = copy_block(block);
    g.observers.push(Observer { token, periodic: Some(interval), boundaries: Vec::new(), queue, block: b, last: f64::NEG_INFINITY, fired: Vec::new() });
    drop(g);
    ensure_observer_thread(this);
    token
}
unsafe extern "C" fn sy_add_boundary(this: u64, _s: u64, times: u64, queue: u64, block: u64) -> u64 {
    // times: NSArray of NSValue(CMTime); NSValue's CMTime payload is read through -CMTimeValue
    let items = array_items(times);
    let mut ts = Vec::new();
    for v in items {
        let sel = crate::frameworks::objc::selector("CMTimeValue");
        let imp = crate::frameworks::objc::find_method_imp(v, sel);
        if imp != 0 {
            let f: extern "C" fn(u64, u64) -> CMTime = std::mem::transmute(imp);
            ts.push(f(v, sel));
        }
    }
    let st = SYNCS.of(this);
    let mut g = lock(&st);
    g.next_token += 1;
    let token = g.next_token | (this << 20);
    let b = copy_block(block);
    let n = ts.len();
    g.observers.push(Observer { token, periodic: None, boundaries: ts, queue, block: b, last: f64::NEG_INFINITY, fired: vec![false; n] });
    drop(g);
    ensure_observer_thread(this);
    token
}
unsafe extern "C" fn sy_remove_observer(this: u64, _s: u64, token: u64) {
    lock(&SYNCS.of(this)).observers.retain(|o| o.token != token);
}

fn ensure_observer_thread(this: u64) {
    let st = SYNCS.of(this);
    let mut g = lock(&st);
    if g.observers.is_empty() || g.thread_stop.is_some() {
        return;
    }
    let stop = Arc::new(AtomicBool::new(false));
    g.thread_stop = Some(stop.clone());
    drop(g);
    std::thread::Builder::new()
        .name("obuntu-av-sync".into())
        .spawn(move || {
            crate::frameworks::tsd::ensure();
            while !stop.load(Ordering::SeqCst) {
                let tb = sync_timebase(this);
                let rate = unsafe { clock::CMTimebaseGetRate(tb) };
                let now = unsafe { clock::CMTimebaseGetTime(tb) }.seconds();
                let mut fire: Vec<(u64, u64, CMTime, bool)> = Vec::new();
                {
                    let st = SYNCS.of(this);
                    let mut g = lock(&st);
                    if g.observers.is_empty() {
                        g.thread_stop = None;
                        return;
                    }
                    for o in g.observers.iter_mut() {
                        if let Some(iv) = o.periodic {
                            let step = iv.seconds().max(0.001);
                            if rate != 0.0 && (o.last.is_infinite() || (now - o.last).abs() >= step) {
                                o.last = now;
                                fire.push((o.queue, o.block, CMTime::new((now * 90000.0) as i64, 90000), true));
                            }
                        } else {
                            for (i, t) in o.boundaries.iter().enumerate() {
                                let ts = t.seconds();
                                if rate > 0.0 && !o.fired[i] && now >= ts && now - ts < 1.0 {
                                    o.fired[i] = true;
                                    fire.push((o.queue, o.block, *t, false));
                                } else if now < ts {
                                    o.fired[i] = false;
                                }
                            }
                        }
                    }
                }
                for (q, b, t, with_time) in fire {
                    run_on(q, move || {
                        let fp = unsafe { ((b as *const u8).add(16) as *const u64).read_unaligned() };
                        if fp == 0 {
                            return;
                        }
                        if with_time {
                            let f: extern "C" fn(u64, CMTime) = unsafe { std::mem::transmute(fp) };
                            f(b, t);
                        } else {
                            let f: extern "C" fn(u64) = unsafe { std::mem::transmute(fp) };
                            f(b);
                        }
                    });
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        })
        .ok();
}

// ------------------------------------------------------------------ shared timebase plumbing

#[derive(Default)]
struct Attach {
    timebase: usize,
}
static ATTACHED: States<Attach> = States::new();

fn attach_timebase(renderer: u64, tb: CFTypeRef) {
    lock(&ATTACHED.of(renderer)).timebase = tb as usize;
}
fn timebase_of(renderer: u64) -> CFTypeRef {
    lock(&ATTACHED.of(renderer)).timebase as CFTypeRef
}

// ------------------------------------------------------------------ audio renderer

struct Head {
    pcm: Vec<f32>,
    pts: f64,
    pos: usize,
}

#[derive(Default)]
struct AudioState {
    queue: VecDeque<usize>, // retained CMSampleBuffers
    head: Option<Head>,
    conv: Option<Conv>,
    conv_fmt: Option<Asbd>,
    stream: Option<backend::Stream>,
    rate: u32,
    channels: u32,
    volume: f32,
    muted: bool,
    status: i64,
    error: u64,
    ready_cb: Option<(u64, u64)>, // dispatch queue, block
    ready_thread: bool,
    device: u32,
    played_frames: u64,
}
unsafe impl Send for AudioState {}
static AUDIO: States<AudioState> = States::new();

const MAX_QUEUED_SECONDS: f64 = 2.0;

fn queued_seconds(g: &AudioState) -> f64 {
    g.queue.iter().map(|sb| unsafe { sample::CMSampleBufferGetDuration(*sb as CFTypeRef) }.seconds()).filter(|d| d.is_finite()).sum::<f64>()
}

unsafe extern "C" fn ar_init(this: u64, _s: u64) -> u64 {
    let st = AUDIO.of(this);
    let mut g = lock(&st);
    g.volume = 1.0;
    g.status = 0;
    this
}
unsafe extern "C" fn ar_ready(this: u64, _s: u64) -> u64 {
    let st = AUDIO.of(this);
    let g = lock(&st);
    u64::from(queued_seconds(&g) < MAX_QUEUED_SECONDS)
}
unsafe extern "C" fn ar_status(this: u64, _s: u64) -> i64 {
    lock(&AUDIO.of(this)).status
}
unsafe extern "C" fn ar_error(this: u64, _s: u64) -> u64 {
    lock(&AUDIO.of(this)).error
}
unsafe extern "C" fn ar_volume(this: u64, _s: u64) -> f32 {
    lock(&AUDIO.of(this)).volume
}
unsafe extern "C" fn ar_set_volume(this: u64, _s: u64, v: f32) {
    lock(&AUDIO.of(this)).volume = v.clamp(0.0, 1.0);
}
unsafe extern "C" fn ar_muted(this: u64, _s: u64) -> u64 {
    u64::from(lock(&AUDIO.of(this)).muted)
}
unsafe extern "C" fn ar_set_muted(this: u64, _s: u64, v: u64) {
    lock(&AUDIO.of(this)).muted = v & 0xff != 0;
}
unsafe extern "C" fn ar_timebase(this: u64, _s: u64) -> u64 {
    timebase_of(this) as u64
}
unsafe extern "C" fn ar_device_uid(this: u64, _s: u64) -> u64 {
    let id = lock(&AUDIO.of(this)).device;
    match backend::device(if id != 0 { id } else { backend::default_output() }) {
        Some(d) => ns(&d.uid),
        None => 0,
    }
}
unsafe extern "C" fn ar_set_device_uid(this: u64, _s: u64, uid: u64) {
    let want = text(uid);
    let id = backend::devices().into_iter().find(|d| d.uid == want && d.out_ch > 0).map(|d| d.id).unwrap_or(0);
    let st = AUDIO.of(this);
    let mut g = lock(&st);
    g.device = id;
    g.stream = None; // reopened on the chosen device at the next buffer
}

unsafe extern "C" fn ar_enqueue(this: u64, _s: u64, sb: u64) {
    let st = AUDIO.of(this);
    cf::retain(sb as CFTypeRef);
    let fmt = sample::CMSampleBufferGetFormatDescription(sb as CFTypeRef);
    let Some(asbd) = format::fmt(fmt).and_then(|f| f.asbd) else {
        lock(&st).status = 2;
        lock(&st).error = make_error("AVFoundationErrorDomain", -11821, "The sample buffer has no audio format.");
        cf::release(sb as CFTypeRef);
        return;
    };
    let mut g = lock(&st);
    g.queue.push_back(sb as usize);
    g.status = 1;
    let need_stream = g.stream.is_none();
    let (rate, ch) = if g.rate == 0 { (asbd.rate.max(8000.0) as u32, asbd.channels.clamp(1, 2)) } else { (g.rate, g.channels) };
    drop(g);
    if need_stream {
        open_audio_stream(this, rate, ch);
    }
}

fn open_audio_stream(this: u64, rate: u32, ch: u32) {
    let st = AUDIO.of(this);
    let dev = {
        let g = lock(&st);
        if g.device != 0 { g.device } else { backend::default_output() }
    };
    if dev == 0 {
        let mut g = lock(&st);
        g.status = 2;
        g.error = make_error("AVFoundationErrorDomain", -11800, "There is no audio output device.");
        return;
    }
    let spec = OpenSpec { device: dev, rate, channels: ch, frames: 512, name: "obuntu-mac media", role: "Movie", echo_cancel: false };
    let io = StreamIo::Out(Box::new(move |out: &mut [f32], frames: u32| {
        crate::frameworks::tsd::ensure();
        render_audio(this, out, frames as usize, ch as usize, rate);
    }));
    match backend::open_stream(&spec, io) {
        Ok(s) => {
            s.start();
            let mut g = lock(&st);
            g.rate = rate;
            g.channels = ch;
            g.stream = Some(s);
        }
        Err(e) => {
            let mut g = lock(&st);
            g.status = 2;
            g.error = make_error("AVFoundationErrorDomain", -11800, &e);
        }
    }
}

/// Pull the next queued sample buffer into `head` (decoded to the stream format).
fn load_head(g: &mut AudioState, rate: u32, ch: u32) -> bool {
    while let Some(sb) = g.queue.pop_front() {
        let sbr = sb as CFTypeRef;
        let blk = unsafe { sample::CMSampleBufferGetDataBuffer(sbr) };
        let fmt = unsafe { sample::CMSampleBufferGetFormatDescription(sbr) };
        let pts = sample::pts(sbr).seconds();
        let asbd = format::fmt(fmt).and_then(|f| f.asbd);
        let (Some(asbd), Some(bytes)) = (asbd, block::bytes(blk)) else {
            cf::release(sbr);
            continue;
        };
        if g.conv_fmt != Some(asbd) || g.conv.is_none() {
            let dst = Asbd::pcm_f32(rate as f64, ch, true);
            match Conv::new(asbd, dst) {
                Ok(mut c) => {
                    c.cookie = format::fmt(fmt).map(|f| f.cookie.clone()).unwrap_or_default();
                    g.conv = Some(c);
                    g.conv_fmt = Some(asbd);
                }
                Err(_) => {
                    cf::release(sbr);
                    continue;
                }
            }
        }
        let n = sample::with(sbr, |b| b.n).unwrap_or(1);
        let sizes = sample::with(sbr, |b| b.sizes.clone()).unwrap_or_default();
        let mut packets = Vec::new();
        if !asbd.is_pcm() {
            let mut off = 0;
            for i in 0..n {
                let s = if sizes.len() == 1 { sizes[0] } else { sizes.get(i).copied().unwrap_or(bytes.len().saturating_sub(off)) };
                packets.push((off, s));
                off += s;
            }
        }
        let frames_in = if asbd.is_pcm() && asbd.bytes_per_frame > 0 { bytes.len() / asbd.bytes_per_frame as usize } else { 0 };
        let conv = g.conv.as_mut().unwrap();
        let ab = AudioBuffer { channels: if asbd.non_interleaved() { 1 } else { asbd.channels }, size: bytes.len() as u32, data: bytes.as_ptr() as *mut u8 };
        conv.feed(&[ab], frames_in, &packets);
        let nout = conv.available_frames();
        let mut pcm = vec![0f32; nout * ch as usize];
        let mut out = [AudioBuffer { channels: ch, size: (pcm.len() * 4) as u32, data: pcm.as_mut_ptr() as *mut u8 }];
        let got = conv.emit(nout, &mut out);
        pcm.truncate(got * ch as usize);
        cf::release(sbr);
        if pcm.is_empty() {
            continue;
        }
        g.head = Some(Head { pcm, pts, pos: 0 });
        return true;
    }
    false
}

fn render_audio(this: u64, out: &mut [f32], frames: usize, ch: usize, rate: u32) {
    out.iter_mut().for_each(|v| *v = 0.0);
    let Some(st) = AUDIO.peek(this) else { return };
    let tb = timebase_of(this);
    let (tb_rate, mut t) = if tb.is_null() { (1.0, f64::NAN) } else { unsafe { (clock::CMTimebaseGetRate(tb), clock::CMTimebaseGetTime(tb).seconds()) } };
    let mut g = lock(&st);
    if tb_rate == 0.0 {
        return;
    }
    let (vol, muted) = (g.volume, g.muted);
    let mut written = 0usize;
    while written < frames {
        if g.head.is_none() && !load_head(&mut g, rate, ch as u32) {
            break;
        }
        let head = g.head.as_mut().unwrap();
        let head_frames = head.pcm.len() / ch;
        let cur_pts = head.pts + head.pos as f64 / rate as f64;
        let dt = if t.is_nan() { 0.0 } else { cur_pts - t };
        if dt > 0.001 {
            // not yet time for this audio: leave silence
            let gap = ((dt * rate as f64) as usize).min(frames - written);
            written += gap;
            t += gap as f64 / rate as f64 * tb_rate;
            continue;
        }
        if dt < -0.02 {
            // late: skip ahead
            let skip = ((-dt * rate as f64) as usize).min(head_frames - head.pos);
            head.pos += skip;
            if head.pos >= head_frames {
                g.head = None;
            }
            continue;
        }
        let n = (head_frames - head.pos).min(frames - written);
        let src = &head.pcm[head.pos * ch..(head.pos + n) * ch];
        let g_gain = if muted { 0.0 } else { vol };
        for (o, s) in out[written * ch..(written + n) * ch].iter_mut().zip(src.iter()) {
            *o = s * g_gain;
        }
        head.pos += n;
        written += n;
        if !t.is_nan() {
            t += n as f64 / rate as f64 * tb_rate;
        }
        if head.pos >= head_frames {
            g.head = None;
        }
    }
    g.played_frames += frames as u64;
}

unsafe extern "C" fn ar_flush(this: u64, _s: u64) {
    let st = AUDIO.of(this);
    let mut g = lock(&st);
    for sb in g.queue.drain(..) {
        cf::release(sb as CFTypeRef);
    }
    g.head = None;
    if let Some(c) = g.conv.as_mut() {
        c.reset();
    }
}
unsafe extern "C" fn ar_flush_from(this: u64, s: u64, _t: CMTime, handler: u64) {
    ar_flush(this, s);
    let handler = copy_block(handler);
    run_on(0, move || call_block(handler, &[1]));
}
unsafe extern "C" fn ar_request_ready(this: u64, _s: u64, queue: u64, block: u64) {
    let b = copy_block(block);
    let st = AUDIO.of(this);
    let mut g = lock(&st);
    g.ready_cb = Some((queue, b));
    if g.ready_thread {
        return;
    }
    g.ready_thread = true;
    drop(g);
    std::thread::Builder::new()
        .name("obuntu-av-ready".into())
        .spawn(move || {
            crate::frameworks::tsd::ensure();
            loop {
                let (cb, ready) = {
                    let st = AUDIO.of(this);
                    let g = lock(&st);
                    (g.ready_cb, queued_seconds(&g) < MAX_QUEUED_SECONDS)
                };
                let Some((q, b)) = cb else {
                    lock(&AUDIO.of(this)).ready_thread = false;
                    return;
                };
                if ready {
                    let done = Arc::new(AtomicBool::new(false));
                    let d2 = done.clone();
                    run_on(q, move || {
                        call_block(b, &[]);
                        d2.store(true, Ordering::SeqCst);
                    });
                    while !done.load(Ordering::SeqCst) {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        })
        .ok();
}
unsafe extern "C" fn ar_stop_requesting(this: u64, _s: u64) {
    lock(&AUDIO.of(this)).ready_cb = None;
}

// ------------------------------------------------------------------ display layer

struct Frame {
    pts: f64,
    img: usize,
    immediate: bool,
}

#[derive(Default)]
struct DisplayState {
    frames: VecDeque<Frame>,
    shown: usize,
    session: usize,
    session_desc: usize,
    status: i64,
    error: u64,
    ready_cb: Option<(u64, u64)>,
    ready_thread: bool,
    scheduler: bool,
    stop: Option<Arc<AtomicBool>>,
    needs_flush: bool,
    renderer: u64,
    prevents_capture: bool,
    prevents_sleep: bool,
    prevents_bg: bool,
}
unsafe impl Send for DisplayState {}
static DISPLAY: States<DisplayState> = States::new();
static RENDERER_LAYER: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<u64, u64>>> = std::sync::OnceLock::new();

fn renderer_layer_map() -> &'static std::sync::Mutex<std::collections::HashMap<u64, u64>> {
    RENDERER_LAYER.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn target_layer(obj: u64) -> u64 {
    if obj == 0 {
        return 0;
    }
    renderer_layer_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&obj)
        .copied()
        .unwrap_or(obj)
}

unsafe extern "C" fn dl_renderer(this: u64, _s: u64) -> u64 {
    let layer = target_layer(this);
    let st = DISPLAY.of(layer);
    {
        let g = lock(&st);
        if g.renderer != 0 {
            return g.renderer;
        }
    }
    let r = send(cls("AVSampleBufferVideoRenderer"), "new", &[]);
    renderer_layer_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(r, layer);
    let mut g = lock(&st);
    if g.renderer == 0 {
        g.renderer = r;
        r
    } else {
        g.renderer
    }
}

unsafe extern "C" fn dl_status(this: u64, _s: u64) -> i64 {
    lock(&DISPLAY.of(target_layer(this))).status
}
unsafe extern "C" fn dl_error(this: u64, _s: u64) -> u64 {
    lock(&DISPLAY.of(target_layer(this))).error
}
unsafe extern "C" fn dl_ready(this: u64, _s: u64) -> u64 {
    u64::from(lock(&DISPLAY.of(target_layer(this))).frames.len() < 16)
}
unsafe extern "C" fn dl_sufficient(this: u64, _s: u64) -> u64 {
    u64::from(!lock(&DISPLAY.of(target_layer(this))).frames.is_empty())
}
unsafe extern "C" fn dl_needs_flush(this: u64, _s: u64) -> u64 {
    u64::from(lock(&DISPLAY.of(target_layer(this))).needs_flush)
}
unsafe extern "C" fn dl_timebase(this: u64, _s: u64) -> u64 {
    timebase_of(target_layer(this)) as u64
}
unsafe extern "C" fn dl_set_timebase(this: u64, _s: u64, tb: u64) {
    attach_timebase(target_layer(this), tb as CFTypeRef);
}

extern "C" fn dl_decoded(layer: u64, _src: u64, status: i32, _flags: u32, img: CFTypeRef, pts: CMTime, _dur: CMTime) {
    let Some(st) = DISPLAY.peek(layer) else { return };
    let mut g = lock(&st);
    if status != 0 || img.is_null() {
        let err = make_error("AVFoundationErrorDomain", -11821, "The video could not be decoded.");
        g.status = 2;
        g.error = err;
        drop(g);
        post_notification("AVSampleBufferDisplayLayerFailedToDecodeNotification", layer, ns_dict(&[("AVSampleBufferDisplayLayerFailedToDecodeNotificationErrorKey", err)]));
        return;
    }
    cv::retain(img);
    g.frames.push_back(Frame { pts: pts.seconds(), img: img as usize, immediate: false });
    g.frames.make_contiguous().sort_by(|a, b| a.pts.partial_cmp(&b.pts).unwrap_or(std::cmp::Ordering::Equal));
}

unsafe extern "C" fn dl_enqueue(this: u64, _s: u64, sb: u64) {
    let this = target_layer(this);
    let sbr = sb as CFTypeRef;
    let st = DISPLAY.of(this);
    let img = sample::CMSampleBufferGetImageBuffer(sbr);
    let pts = sample::pts(sbr).seconds();
    let immediate = {
        let arr = sample::CMSampleBufferGetSampleAttachmentsArray(sbr, 0);
        !arr.is_null() && {
            let d = bridge::arr_get(arr, 0);
            let k = bridge::str_new("DisplayImmediately", false);
            let v = bridge::dict_get(d, k);
            cf::release(k);
            !v.is_null() && bridge::bool_of(v)
        }
    };
    if !img.is_null() {
        // Already decoded pixel buffer: prefer zero-copy IOSurface when the compositor
        // natively samples its format (BGRA/RGBA/NV12/I420/422), otherwise convert to BGRA.
        let display_img = prepare_display_image(img);
        if display_img.is_null() {
            return;
        }
        let tb = timebase_of(this);
        let should_show_now = immediate || (tb.is_null() && lock(&st).frames.is_empty());
        if should_show_now {
            {
                let mut g = lock(&st);
                g.status = 1;
                for f in g.frames.drain(..) {
                    cv::release(f.img as CFTypeRef);
                }
            }
            let flush_now = !crate::frameworks::quartzcore::anim::in_transaction();
            if std::env::var_os("OBUNTU_MAC_TRACE_MEDIA").is_some() {
                let f = cv::pixel_format(display_img);
                let fc = f.to_be_bytes();
                let fstr = String::from_utf8_lossy(&fc);
                eprintln!(
                    "obuntu-mac[media]: AVSBDL({this:#x}) enqueue immediate={immediate} fmt={fstr}({f:#x}) {}x{} surf={:#x} flush={flush_now}",
                    cv::width(display_img),
                    cv::height(display_img),
                    cv::iosurface(display_img) as usize
                );
            }
            present_display_image(this, display_img as usize, flush_now);
            return;
        }
        let mut g = lock(&st);
        g.status = 1;
        g.frames.push_back(Frame { pts, img: display_img as usize, immediate });
        g.frames.make_contiguous().sort_by(|a, b| a.pts.partial_cmp(&b.pts).unwrap_or(std::cmp::Ordering::Equal));
        drop(g);
        ensure_scheduler(this);
        return;
    } else {
        let fmt = sample::CMSampleBufferGetFormatDescription(sbr);
        let sess = ensure_session(this, fmt, 0);
        if sess.is_null() {
            let err = make_error("AVFoundationErrorDomain", -11821, "No decoder for this video format.");
            let mut g = lock(&st);
            g.status = 2;
            g.error = err;
            drop(g);
            post_notification("AVSampleBufferDisplayLayerFailedToDecodeNotification", this, ns_dict(&[("AVSampleBufferDisplayLayerFailedToDecodeNotificationErrorKey", err)]));
            return;
        }
        lock(&st).status = 1;
        let r = vt::VTDecompressionSessionDecodeFrame(sess, sbr, 0, 0, std::ptr::null_mut());
        if r != 0 {
            let err = make_error("AVFoundationErrorDomain", -11821, "The video could not be decoded.");
            let mut g = lock(&st);
            let changed = !g.needs_flush;
            g.status = 2;
            g.error = err;
            g.needs_flush = true;
            drop(g);
            if changed {
                post_notification("AVSampleBufferDisplayLayerRequiresFlushToResumeDecodingDidChangeNotification", this, 0);
            }
            post_notification("AVSampleBufferDisplayLayerFailedToDecodeNotification", this, ns_dict(&[("AVSampleBufferDisplayLayerFailedToDecodeNotificationErrorKey", err)]));
        }
    }
    ensure_scheduler(this);
}

unsafe fn prepare_display_image(img: CFTypeRef) -> CFTypeRef {
    let fmt = cv::pixel_format(img);
    let direct_ok = matches!(
        fmt,
        cv::PF_BGRA
            | cv::PF_32RGBA
            | cv::PF_NV12_VIDEO
            | cv::PF_NV12_FULL
            | cv::PF_P010_VIDEO
            | cv::PF_P010_FULL
            | cv::PF_P010_ALT
            | cv::PF_I420
            | cv::PF_I420_FULL
            | cv::PF_2VUY
            | cv::PF_YUY2
    );
    if direct_ok && !cv::iosurface(img).is_null() {
        cv::retain(img);
        return img;
    }
    to_bgra(img)
}

fn present_display_image(layer: u64, img: usize, flush_remote: bool) {
    let surf = cv::iosurface(img as CFTypeRef);
    if !surf.is_null() {
        send(layer, "setContents:", &[surf as u64]);
        if flush_remote {
            crate::frameworks::quartzcore::flush_ca_contexts();
        }
    }
    if let Some(st) = DISPLAY.peek(layer) {
        let mut g = lock(&st);
        let old = std::mem::replace(&mut g.shown, img);
        drop(g);
        if old != 0 {
            cv::release(old as CFTypeRef);
        }
    } else if img != 0 {
        cv::release(img as CFTypeRef);
    }
}

unsafe fn to_bgra(img: CFTypeRef) -> CFTypeRef {
    if cv::pixel_format(img) == cv::PF_BGRA {
        cv::retain(img);
        return img;
    }
    let (w, h) = (cv::width(img), cv::height(img));
    let dst = cv::create_bgra(w, h, &vec![0u8; w * h * 4], w * 4);
    let mut s = std::ptr::null();
    if vt::VTPixelTransferSessionCreate(std::ptr::null(), &mut s) == 0 {
        vt::VTPixelTransferSessionTransferImage(s, img, dst);
        vt::VTPixelTransferSessionInvalidate(s);
        cf::release(s);
    }
    dst
}

unsafe fn ensure_session(layer: u64, fmt: CFTypeRef, _x: u32) -> CFTypeRef {
    let st = DISPLAY.of(layer);
    let mut g = lock(&st);
    if g.session != 0 && (fmt.is_null() || g.session_desc == fmt as usize || format::equal_fmt(g.session_desc as CFTypeRef, fmt)) {
        return g.session as CFTypeRef;
    }
    if fmt.is_null() {
        return std::ptr::null();
    }
    if g.session != 0 {
        vt::VTDecompressionSessionInvalidate(g.session as CFTypeRef);
        cf::release(g.session as CFTypeRef);
        g.session = 0;
    }
    let attrs = ns_dict(&[("PixelFormatType", ns_number_i(cv::PF_BGRA as i64))]);
    let rec = CbRecord { func: dl_decoded as usize as u64, refcon: layer };
    let mut sess: CFTypeRef = std::ptr::null();
    if vt::VTDecompressionSessionCreate(std::ptr::null(), fmt, std::ptr::null(), attrs as CFTypeRef, &rec, &mut sess) != 0 {
        return std::ptr::null();
    }
    cf::retain(fmt);
    g.session = sess as usize;
    g.session_desc = fmt as usize;
    sess
}

fn ensure_scheduler(layer: u64) {
    let st = DISPLAY.of(layer);
    let mut g = lock(&st);
    if g.scheduler {
        return;
    }
    g.scheduler = true;
    let stop = Arc::new(AtomicBool::new(false));
    g.stop = Some(stop.clone());
    drop(g);
    std::thread::Builder::new()
        .name("obuntu-av-display".into())
        .spawn(move || {
            crate::frameworks::tsd::ensure();
            while !stop.load(Ordering::SeqCst) {
                let tb = timebase_of(layer);
                let now = if tb.is_null() { f64::INFINITY } else { unsafe { clock::CMTimebaseGetTime(tb).seconds() } };
                let rate = if tb.is_null() { 1.0 } else { unsafe { clock::CMTimebaseGetRate(tb) } };
                let mut show: Option<usize> = None;
                {
                    let Some(st) = DISPLAY.peek(layer) else { return };
                    let mut g = lock(&st);
                    if rate != 0.0 || g.frames.front().map(|f| f.immediate).unwrap_or(false) {
                        // the newest frame that is due wins; older ones are dropped
                        while g.frames.len() >= 2
                            && (g.frames[1].immediate || (rate != 0.0 && g.frames[1].pts <= now))
                            && (g.frames[0].immediate || (rate != 0.0 && g.frames[0].pts <= now))
                        {
                            if let Some(f) = g.frames.pop_front() {
                                cv::release(f.img as CFTypeRef);
                            }
                        }
                        if let Some(f) = g.frames.front() {
                            if f.immediate || (rate != 0.0 && f.pts <= now) {
                                let f = g.frames.pop_front().unwrap();
                                show = Some(f.img);
                            }
                        }
                    }
                }
                if let Some(img) = show {
                    present_display_image(layer, img, true);
                }
                std::thread::sleep(std::time::Duration::from_millis(4));
            }
        })
        .ok();
}

unsafe extern "C" fn dl_flush(this: u64, _s: u64) {
    let this = target_layer(this);
    let st = DISPLAY.of(this);
    let mut g = lock(&st);
    for f in g.frames.drain(..) {
        cv::release(f.img as CFTypeRef);
    }
    let changed = g.needs_flush;
    g.needs_flush = false;
    if g.status == 2 {
        g.status = 0;
        g.error = 0;
    }
    drop(g);
    if changed {
        post_notification("AVSampleBufferDisplayLayerRequiresFlushToResumeDecodingDidChangeNotification", this, 0);
    }
}
unsafe extern "C" fn dl_flush_remove(this: u64, s: u64) {
    let layer = target_layer(this);
    dl_flush(layer, s);
    send(layer, "setContents:", &[0]);
}
unsafe extern "C" fn dl_flush_with_removal(this: u64, s: u64, remove: u8, block: u64) {
    let layer = target_layer(this);
    if remove != 0 {
        dl_flush_remove(layer, s);
    } else {
        dl_flush(layer, s);
    }
    if block != 0 {
        call_block(block, &[]);
    }
}
unsafe extern "C" fn dl_copy_displayed(this: u64, _s: u64) -> u64 {
    let layer = target_layer(this);
    let st = DISPLAY.of(layer);
    let g = lock(&st);
    if g.shown != 0 {
        let p = g.shown as CFTypeRef;
        cv::retain(p);
        p as u64
    } else {
        0
    }
}
unsafe extern "C" fn dl_expect_min_pts(_this: u64, _s: u64, _pts: CMTime) {}
unsafe extern "C" fn dl_reset_upcoming(_this: u64, _s: u64) {}
unsafe extern "C" fn dl_live_offset(_this: u64, _s: u64) -> CMTime {
    time::INVALID
}
unsafe extern "C" fn dl_obscured(_this: u64, _s: u64) -> u64 {
    0
}
unsafe extern "C" fn dl_request_ready(this: u64, _s: u64, queue: u64, block: u64) {
    let this = target_layer(this);
    let b = copy_block(block);
    let st = DISPLAY.of(this);
    let mut g = lock(&st);
    g.ready_cb = Some((queue, b));
    if g.ready_thread {
        return;
    }
    g.ready_thread = true;
    drop(g);
    std::thread::Builder::new()
        .name("obuntu-av-display-ready".into())
        .spawn(move || {
            crate::frameworks::tsd::ensure();
            loop {
                let (cb, ready) = {
                    let st = DISPLAY.of(this);
                    let g = lock(&st);
                    (g.ready_cb, g.frames.len() < 16)
                };
                let Some((q, b)) = cb else {
                    lock(&DISPLAY.of(this)).ready_thread = false;
                    return;
                };
                if ready {
                    let done = Arc::new(AtomicBool::new(false));
                    let d2 = done.clone();
                    run_on(q, move || {
                        call_block(b, &[]);
                        d2.store(true, Ordering::SeqCst);
                    });
                    while !done.load(Ordering::SeqCst) {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        })
        .ok();
}
unsafe extern "C" fn dl_stop_requesting(this: u64, _s: u64) {
    lock(&DISPLAY.of(target_layer(this))).ready_cb = None;
}
unsafe extern "C" fn dl_prevents_capture(this: u64, _s: u64) -> u64 {
    u64::from(lock(&DISPLAY.of(target_layer(this))).prevents_capture)
}
unsafe extern "C" fn dl_set_prevents_capture(this: u64, _s: u64, v: u64) {
    lock(&DISPLAY.of(target_layer(this))).prevents_capture = v != 0;
}
unsafe extern "C" fn dl_prevents_sleep(this: u64, _s: u64) -> u64 {
    u64::from(lock(&DISPLAY.of(target_layer(this))).prevents_sleep)
}
unsafe extern "C" fn dl_set_prevents_sleep(this: u64, _s: u64, v: u64) {
    lock(&DISPLAY.of(target_layer(this))).prevents_sleep = v != 0;
}
unsafe extern "C" fn dl_prevents_bg(this: u64, _s: u64) -> u64 {
    u64::from(lock(&DISPLAY.of(target_layer(this))).prevents_bg)
}
unsafe extern "C" fn dl_set_prevents_bg(this: u64, _s: u64, v: u64) {
    lock(&DISPLAY.of(target_layer(this))).prevents_bg = v != 0;
}
unsafe extern "C" fn dl_gravity(this: u64, _s: u64) -> u64 {
    super::capture::gravity_from_ca(send(target_layer(this), "contentsGravity", &[]))
}
unsafe extern "C" fn dl_set_gravity(this: u64, _s: u64, g: u64) {
    send(target_layer(this), "setContentsGravity:", &[super::capture::gravity_to_ca(g)]);
}

pub fn register() {
    define(
        "AVSampleBufferRenderSynchronizer",
        "NSObject",
        &[
            ("timebase", sy_timebase as Imp, "^{OpaqueCMTimebase=}@:", false),
            ("rate", sy_rate as Imp, "f@:", false),
            ("setRate:", sy_set_rate as Imp, "v@:f", false),
            ("setRate:time:", sy_set_rate_time as Imp, "v@:f{CMTime=qiIq}", false),
            ("setRate:time:atHostTime:", sy_set_rate_time_host as Imp, "v@:f{CMTime=qiIq}{CMTime=qiIq}", false),
            ("currentTime", sy_current_time as Imp, "{CMTime=qiIq}@:", false),
            ("addRenderer:", sy_add_renderer as Imp, "v@:@", false),
            ("removeRenderer:atTime:completionHandler:", sy_remove_renderer as Imp, "v@:@{CMTime=qiIq}@?", false),
            ("renderers", sy_renderers as Imp, "@@:", false),
            ("delaysRateChangeUntilHasSufficientMediaData", sy_delays as Imp, "B@:", false),
            ("setDelaysRateChangeUntilHasSufficientMediaData:", sy_set_delays as Imp, "v@:B", false),
            ("addPeriodicTimeObserverForInterval:queue:usingBlock:", sy_add_periodic as Imp, "@@:{CMTime=qiIq}@@?", false),
            ("addBoundaryTimeObserverForTimes:queue:usingBlock:", sy_add_boundary as Imp, "@@:@@@?", false),
            ("removeTimeObserver:", sy_remove_observer as Imp, "v@:@", false),
        ],
    );
    define(
        "AVSampleBufferAudioRenderer",
        "NSObject",
        &[
            ("init", ar_init as Imp, "@@:", false),
            ("enqueueSampleBuffer:", ar_enqueue as Imp, "v@:^{opaqueCMSampleBuffer=}", false),
            ("isReadyForMoreMediaData", ar_ready as Imp, "B@:", false),
            ("status", ar_status as Imp, "q@:", false),
            ("error", ar_error as Imp, "@@:", false),
            ("volume", ar_volume as Imp, "f@:", false),
            ("setVolume:", ar_set_volume as Imp, "v@:f", false),
            ("isMuted", ar_muted as Imp, "B@:", false),
            ("setMuted:", ar_set_muted as Imp, "v@:B", false),
            ("timebase", ar_timebase as Imp, "^{OpaqueCMTimebase=}@:", false),
            ("audioOutputDeviceUniqueID", ar_device_uid as Imp, "@@:", false),
            ("setAudioOutputDeviceUniqueID:", ar_set_device_uid as Imp, "v@:@", false),
            ("flush", ar_flush as Imp, "v@:", false),
            ("flushFromSourceTime:completionHandler:", ar_flush_from as Imp, "v@:{CMTime=qiIq}@?", false),
            ("requestMediaDataWhenReadyOnQueue:usingBlock:", ar_request_ready as Imp, "v@:@@?", false),
            ("stopRequestingMediaData", ar_stop_requesting as Imp, "v@:", false),
        ],
    );
    define(
        "AVSampleBufferVideoRenderer",
        "NSObject",
        &[
            ("status", dl_status as Imp, "q@:", false),
            ("error", dl_error as Imp, "@@:", false),
            ("isReadyForMoreMediaData", dl_ready as Imp, "B@:", false),
            ("hasSufficientMediaDataForReliablePlaybackStart", dl_sufficient as Imp, "B@:", false),
            ("requiresFlushToResumeDecoding", dl_needs_flush as Imp, "B@:", false),
            ("timebase", dl_timebase as Imp, "^{OpaqueCMTimebase=}@:", false),
            ("enqueueSampleBuffer:", dl_enqueue as Imp, "v@:^{opaqueCMSampleBuffer=}", false),
            ("flush", dl_flush as Imp, "v@:", false),
            ("flushWithRemovalOfDisplayedImage:completionHandler:", dl_flush_with_removal as Imp, "v@:B@?", false),
            ("requestMediaDataWhenReadyOnQueue:usingBlock:", dl_request_ready as Imp, "v@:@@?", false),
            ("stopRequestingMediaData", dl_stop_requesting as Imp, "v@:", false),
            ("copyDisplayedPixelBuffer", dl_copy_displayed as Imp, "^{__CVBuffer=}@:", false),
            ("expectMinimumUpcomingSampleBufferPresentationTime:", dl_expect_min_pts as Imp, "v@:{CMTime=qiIq}", false),
            ("resetUpcomingSampleBufferPresentationTimeExpectations", dl_reset_upcoming as Imp, "v@:", false),
            ("recommendedMediaTimeOffsetForLiveStreaming", dl_live_offset as Imp, "{CMTime=qiIq}@:", false),
        ],
    );
    define(
        "AVSampleBufferDisplayLayer",
        "CALayer",
        &[
            ("sampleBufferRenderer", dl_renderer as Imp, "@@:", false),
            ("status", dl_status as Imp, "q@:", false),
            ("error", dl_error as Imp, "@@:", false),
            ("isReadyForMoreMediaData", dl_ready as Imp, "B@:", false),
            ("hasSufficientMediaDataForReliablePlaybackStart", dl_sufficient as Imp, "B@:", false),
            ("requiresFlushToResumeDecoding", dl_needs_flush as Imp, "B@:", false),
            ("controlTimebase", dl_timebase as Imp, "^{OpaqueCMTimebase=}@:", false),
            ("setControlTimebase:", dl_set_timebase as Imp, "v@:^{OpaqueCMTimebase=}", false),
            ("timebase", dl_timebase as Imp, "^{OpaqueCMTimebase=}@:", false),
            ("enqueueSampleBuffer:", dl_enqueue as Imp, "v@:^{opaqueCMSampleBuffer=}", false),
            ("flush", dl_flush as Imp, "v@:", false),
            ("flushAndRemoveImage", dl_flush_remove as Imp, "v@:", false),
            ("flushWithRemovalOfDisplayedImage:completionHandler:", dl_flush_with_removal as Imp, "v@:B@?", false),
            ("requestMediaDataWhenReadyOnQueue:usingBlock:", dl_request_ready as Imp, "v@:@@?", false),
            ("stopRequestingMediaData", dl_stop_requesting as Imp, "v@:", false),
            ("preventsCapture", dl_prevents_capture as Imp, "B@:", false),
            ("setPreventsCapture:", dl_set_prevents_capture as Imp, "v@:B", false),
            ("preventsDisplaySleepDuringVideoPlayback", dl_prevents_sleep as Imp, "B@:", false),
            ("setPreventsDisplaySleepDuringVideoPlayback:", dl_set_prevents_sleep as Imp, "v@:B", false),
            ("preventsAutomaticBackgroundingDuringVideoPlayback", dl_prevents_bg as Imp, "B@:", false),
            ("setPreventsAutomaticBackgroundingDuringVideoPlayback:", dl_set_prevents_bg as Imp, "v@:B", false),
            ("outputObscuredDueToInsufficientExternalProtection", dl_obscured as Imp, "B@:", false),
            ("videoGravity", dl_gravity as Imp, "@@:", false),
            ("setVideoGravity:", dl_set_gravity as Imp, "v@:@", false),
        ],
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frameworks::audio::ff::Demux;
    use crate::frameworks::coremedia::sample::Timing;
    use std::process::Command;

    fn setup() {
        crate::frameworks::foundation::ensure();
        crate::frameworks::quartzcore::ensure();
        register();
        backend::force_null();
    }

    fn pcm_sample(samples: &[f32], rate: u32, start: i64) -> CFTypeRef {
        let asbd = Asbd::pcm_f32(rate as f64, 1, true);
        let bytes: Vec<u8> = samples.iter().flat_map(|f| f.to_ne_bytes()).collect();
        let blk = block::from_bytes(&bytes);
        let mut fmt: CFTypeRef = std::ptr::null();
        let mut sb: CFTypeRef = std::ptr::null();
        unsafe {
            format::CMAudioFormatDescriptionCreate(std::ptr::null(), &asbd, 0, std::ptr::null(), 0, std::ptr::null(), std::ptr::null(), &mut fmt);
            let t = Timing { duration: CMTime::new(1, rate as i32), pts: CMTime::new(start, rate as i32), dts: time::INVALID };
            sample::CMSampleBufferCreateReady(std::ptr::null(), blk, fmt, samples.len() as i64, 1, &t, 0, std::ptr::null(), &mut sb);
        }
        cf::release(blk);
        cf::release(fmt);
        sb
    }

    #[test]
    fn audio_renderer_plays_samples_in_sync_with_the_synchronizer_and_pauses_at_rate_zero() {
        setup();
        let dev = backend::null_device("renderer sink", true);
        backend::null_set_default_output(dev);
        let sync = send(cls("AVSampleBufferRenderSynchronizer"), "new", &[]);
        let r = send(cls("AVSampleBufferAudioRenderer"), "new", &[]);
        send(sync, "addRenderer:", &[r]);
        // 0.5 s of 440 Hz at 48 kHz, in 10 ms buffers with presentation times 0..0.5
        let rate = 48000u32;
        let all: Vec<f32> = (0..24000).map(|i| ((i as f64) * 2.0 * std::f64::consts::PI * 440.0 / rate as f64).sin() as f32 * 0.5).collect();
        for (i, chunk) in all.chunks(480).enumerate() {
            let sb = pcm_sample(chunk, rate, (i * 480) as i64);
            unsafe { ar_enqueue(r, 0, sb as u64) };
            cf::release(sb);
        }
        // paused: nothing is played
        std::thread::sleep(std::time::Duration::from_millis(150));
        let (paused, _, _) = backend::null_captured(dev).unwrap();
        assert!(paused.iter().all(|v| v.abs() < 1e-6), "audio played while the timebase was stopped");
        // play from t=0
        unsafe { sy_set_rate_time(sync, 0, 1.0, CMTime::new(0, 1)) };
        std::thread::sleep(std::time::Duration::from_millis(700));
        unsafe { sy_set_rate(sync, 0, 0.0) };
        let (frames, r_, c_) = backend::null_captured(dev).unwrap();
        assert_eq!((r_, c_), (48000, 1));
        let start = frames.iter().position(|v| v.abs() > 1e-4).expect("sound was played") - 1; // sample 0 of a sine is 0
        let played: Vec<f32> = frames[start..].iter().take(24000).copied().collect();
        assert!(played.len() >= 23000, "played {} frames", played.len());
        // the audio equals the enqueued signal from its beginning
        let mut err = 0f32;
        for i in 200..22000 {
            err = err.max((played[i] - all[i]).abs());
        }
        assert!(err < 2e-3, "max difference to the source {err}");
    }

    #[test]
    fn display_layer_decodes_h264_and_shows_frames_at_their_presentation_times() {
        setup();
        if crate::frameworks::audio::ff::get().is_none() {
            eprintln!("SKIP display layer: libavcodec 62 not available");
            return;
        }
        let dir = std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".into());
        let clip = format!("{dir}/obuntu-dl-{}.mp4", std::process::id());
        let ok = Command::new("ffmpeg")
            .stdin(std::process::Stdio::null())
            .args(["-nostdin", "-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc=size=160x120:rate=10", "-frames:v", "20", "-pix_fmt", "yuv420p", "-c:v", "libx264", "-g", "5", "-bf", "0", &clip])
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let mut d = Demux::open(&clip).unwrap();
        let st = d.streams.iter().find(|s| s.kind == crate::frameworks::audio::ff::MediaKind::Video).unwrap().clone();
        let atom = bridge::data_new(&st.extradata, false);
        let ak = bridge::str_new("avcC", false);
        let atoms = bridge::dict_from(&[ak], &[atom], false);
        let ek = bridge::str_new("SampleDescriptionExtensionAtoms", false);
        let ext = bridge::dict_from(&[ek], &[atoms], false);
        let mut desc: CFTypeRef = std::ptr::null();
        unsafe { format::CMVideoFormatDescriptionCreate(std::ptr::null(), format::CODEC_H264, 160, 120, ext, &mut desc) };
        let layer = send(cls("AVSampleBufferDisplayLayer"), "new", &[]);
        let sync = send(cls("AVSampleBufferRenderSynchronizer"), "new", &[]);
        send(sync, "addRenderer:", &[layer]); // renderers share the timebase
        let tb = sync_timebase(sync);
        unsafe { dl_set_timebase(layer, 0, tb as u64) };
        while let Some(p) = d.read() {
            let blk = block::from_bytes(&p.data);
            let t = Timing { duration: CMTime::new(1, 10), pts: CMTime::new(p.pts, st.time_base.den), dts: CMTime::new(p.dts, st.time_base.den) };
            let mut sb: CFTypeRef = std::ptr::null();
            unsafe { sample::CMSampleBufferCreateReady(std::ptr::null(), blk, desc, 1, 1, &t, 1, &p.data.len(), &mut sb) };
            cf::release(blk);
            unsafe { dl_enqueue(layer, 0, sb as u64) };
            cf::release(sb);
        }
        assert_eq!(unsafe { dl_status(layer, 0) }, 1, "layer status");
        // before the timebase runs nothing is shown
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(send(layer, "contents", &[]), 0);
        unsafe { sy_set_rate_time(sync, 0, 1.0, CMTime::new(0, 1)) };
        std::thread::sleep(std::time::Duration::from_millis(500));
        let first = send(layer, "contents", &[]);
        assert_ne!(first, 0, "a frame is on the layer after 0.5 s of playback");
        std::thread::sleep(std::time::Duration::from_millis(900));
        let later = send(layer, "contents", &[]);
        assert_ne!(later, first, "the picture changed as the timebase advanced");
        unsafe { sy_set_rate(sync, 0, 0.0) };
        let _ = std::fs::remove_file(&clip);
    }

    #[test]
    fn display_layer_exposes_sample_buffer_video_renderer() {
        setup();
        let layer = send(cls("AVSampleBufferDisplayLayer"), "new", &[]);
        let r1 = send(layer, "sampleBufferRenderer", &[]);
        let r2 = send(layer, "sampleBufferRenderer", &[]);
        assert_ne!(r1, 0);
        assert_eq!(r1, r2, "sampleBufferRenderer should return the same companion renderer");
        assert_eq!(send(r1, "isReadyForMoreMediaData", &[]), 1);
        assert_eq!(send(r1, "status", &[]), 0);
        assert_eq!(send(r1, "requiresFlushToResumeDecoding", &[]), 0);
        send(r1, "flushWithRemovalOfDisplayedImage:completionHandler:", &[1, 0]);
        assert_eq!(send(r1, "status", &[]), 0);
    }

    #[test]
    fn display_layer_presents_display_immediately_yuv_frame_synchronously() {
        setup();
        let layer = send(cls("AVSampleBufferDisplayLayer"), "new", &[]);
        let y = [0x80u8; 8 * 4];
        let uv = [0x80u8; 8 * 2];
        let img = cv::create_planar(8, 4, cv::PF_NV12_VIDEO, &[(&y, 8, 4, 8), (&uv, 4, 2, 8)]);
        assert!(!img.is_null());
        let mut fmt: CFTypeRef = std::ptr::null();
        assert_eq!(unsafe { format::CMVideoFormatDescriptionCreateForImageBuffer(std::ptr::null(), img, &mut fmt) }, 0);
        let t = Timing { duration: CMTime::new(1, 30), pts: CMTime::new(0, 30), dts: time::INVALID };
        let mut sb: CFTypeRef = std::ptr::null();
        assert_eq!(unsafe { sample::CMSampleBufferCreateReadyWithImageBuffer(std::ptr::null(), img, fmt, &t, &mut sb) }, 0);
        let arr = unsafe { sample::CMSampleBufferGetSampleAttachmentsArray(sb, 1) };
        let dict = bridge::arr_get(arr, 0);
        let k = bridge::str_new("DisplayImmediately", false);
        bridge::dict_set(dict, k, crate::frameworks::corefoundation::cf::sec_bridge::bool_new(true));
        cf::release(k);
        // Must set CALayer.contents synchronously without sleeping so enclosing CATransaction commit sees the frame.
        unsafe { dl_enqueue(layer, 0, sb as u64) };
        let contents = send(layer, "contents", &[]);
        assert_ne!(contents, 0, "DisplayImmediately frame must populate CALayer.contents synchronously");
        assert_eq!(contents, cv::iosurface(img) as u64, "NV12 IOSurface must be used zero-copy");
        assert_eq!(unsafe { dl_status(layer, 0) }, 1);
        cf::release(sb);
        cf::release(fmt);
        cv::release(img);
    }
}
