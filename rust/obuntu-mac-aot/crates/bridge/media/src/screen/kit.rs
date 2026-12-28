//! `SCStream` and what goes with it.

use super::compose::{self, Shape};
use super::portal::{Refused, SCREENS, WINDOWS};
use super::source::{self, Picture, Source, Wish};
use crate::obj::lock;
use crate::sample::{self, Timing};
use crate::time::{self, CMTime};
use crate::vt::codec::Scaler;
use crate::{clock, cv, format};
use obuntu_abi_darwin::queues;
use obuntu_abi_foundation::extras::nserror_new;
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_bridge_audio::args::swift_entry_addr;
use obuntu_bridge_audio::cf::{self, CFTypeRef};
use obuntu_bridge_cg::{cg_display_bounds, cg_drawing::cg_rect_create_dict_rep, CGRect};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const ERRORS: &str = "com.apple.ScreenCaptureKit.SCStreamErrorDomain";
const DECLINED: isize = -3801;
const NOT_STARTED: isize = -3802;
const IS_RUNNING: isize = -3807;
const IS_NOT_RUNNING: isize = -3808;
const INVALID: isize = -3812;
const NO_SOURCE: isize = -3815;
const ENDED: isize = -3817;
const NO_SOUND: isize = -3818;
const NO_MICROPHONE: isize = -3820;

fn error(code: isize, what: &str) -> Id {
    objc_autorelease(nserror_new(ERRORS, code, what))
}
fn refused(why: &Refused) -> Id {
    match why {
        Refused::ByPerson => error(DECLINED, "The user declined TCCs for application, window, display capture"),
        Refused::Failed(what) => error(NOT_STARTED, what),
    }
}
/// Calls a block with an error or none, if there is a block.
fn done(block: &Held, e: Id) {
    call(block.get(), &[e as u64]);
}
const NOWHERE: CGRect = CGRect { origin: obuntu_bridge_cg::CGPoint { x: 0.0, y: 0.0 }, size: obuntu_bridge_cg::CGSize { width: 0.0, height: 0.0 } };

/// Does something on an app's queue, or on one of the system's.
fn on(queue: Id, f: impl FnOnce() + Send + 'static) {
    type Job = Box<dyn FnOnce() + Send>;
    extern "C" fn go(job: *mut c_void) {
        let job = unsafe { Box::from_raw(job as *mut Job) };
        pooled(job);
    }
    let q = if queue.is_null() { queues::dispatch_get_global_queue(0, 0) } else { queue };
    let job: Job = Box::new(f);
    queues::dispatch_async_f(q, Box::into_raw(Box::new(job)) as *mut c_void, go);
}

// ---------------------------------------------------------------- What there is to see

#[derive(Default)]
struct Area {
    frame: Option<CGRect>,
}
pub(super) extern "C-unwind" fn area_frame(this: Id, _: Sel) -> CGRect {
    with::<Area, _>(this, |a| a.frame).unwrap_or(NOWHERE)
}
fn part_of(name: &str, frame: CGRect) -> Id {
    make(class(name), Area { frame: Some(frame) })
}
fn number(o: Id, key: &'static str, n: u64) {
    props::store(o, key, Kind::Int, n);
}
fn display(id: u32) -> Id {
    let frame = cg_display_bounds(id);
    let d = part_of("SCDisplay", frame);
    number(d, "displayID", id as u64);
    number(d, "width", frame.size.width as u64);
    number(d, "height", frame.size.height as u64);
    d
}
fn displays() -> Vec<Id> {
    obuntu_bridge_wayland::displays().iter().map(|d| display(d.id)).collect()
}
/// This app.
pub(super) fn application() -> Id {
    let a = objc_autorelease(send(class("SCRunningApplication"), "new", &[]));
    let bundle = send(class("NSBundle"), "mainBundle", &[]);
    let said = |k: &str| send(bundle, "objectForInfoDictionaryKey:", &[text(k) as usize]);
    let name = [said("CFBundleDisplayName"), said("CFBundleName")].into_iter().find(|n| !n.is_null()).unwrap_or(text(""));
    let id = send(bundle, "bundleIdentifier", &[]);
    props::store(a, "applicationName", Kind::Copy, name as u64);
    props::store(a, "bundleIdentifier", Kind::Copy, if id.is_null() { text("") } else { id } as u64);
    number(a, "processID", std::process::id() as u64);
    a
}
/// The app's own windows; the desktop does not tell of those of others.
pub(super) fn windows(app: Id, on_screen: bool) -> Vec<Id> {
    let shared = class("NSApplication");
    let all = if shared.is_null() { Vec::new() } else { list(send(send(shared, "sharedApplication", &[]), "windows", &[])) };
    let height = cg_display_bounds(1).size.height;
    all.into_iter()
        .filter(|&w| !on_screen || asks(w, "isVisible", &[]))
        .map(|w| {
            let sel = obuntu_abi_objc::selector::intern_sel("frame");
            let f = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(w), sel) as usize;
            let mut r = obuntu_abi_darwin::guest_call::call_c_for_four(f, &[w as u64, sel as u64]);
            // From the top, as the displays are.
            r[1] = height - r[1] - r[3];
            let new = part_of("SCWindow", CGRect::new(r[0], r[1], r[2], r[3]));
            number(new, "windowID", send(w, "windowNumber", &[]) as u64);
            number(new, "windowLayer", send(w, "level", &[]) as u64);
            number(new, "isOnScreen", asks(w, "isVisible", &[]) as u64);
            number(new, "isActive", asks(w, "isKeyWindow", &[]) as u64);
            props::store(new, "title", Kind::Copy, send(w, "title", &[]) as u64);
            props::store(new, "owningApplication", Kind::Strong, app as u64);
            new
        })
        .collect()
}
fn content(on_screen: bool, block: Id) {
    let block = keep_block(block);
    // Windows are the main thread's.
    queues::on_main_queue(move || {
        pooled(|| {
            let c = objc_autorelease(send(class("SCShareableContent"), "new", &[]));
            let app = application();
            for (k, v) in [("displays", displays()), ("windows", windows(app, on_screen)), ("applications", vec![app])] {
                props::store(c, k, Kind::Copy, array(v) as u64);
            }
            call(block.get(), &[c as u64, 0]);
        })
    });
}
extern "C-unwind" fn content_get(_: Id, _: Sel, block: Id) {
    content(false, block);
}
extern "C-unwind" fn content_get_some(_: Id, _: Sel, _desktop: bool, on_screen: bool, block: Id) {
    content(on_screen, block);
}
extern "C-unwind" fn content_get_near(_: Id, _: Sel, _desktop: bool, _window: Id, block: Id) {
    content(true, block);
}
extern "C-unwind" fn content_info(_: Id, _: Sel, filter: Id) -> Id {
    let i = part_of("SCShareableContentInfo", filter_rect(filter, std::ptr::null()));
    number(i, "style", filter_style(filter, std::ptr::null()) as u64);
    props::store(i, "pointPixelScale", Kind::Real, (filter_scale(filter, std::ptr::null()) as f64).to_bits());
    i
}
extern "C-unwind" fn info_scale(this: Id, _: Sel) -> f32 {
    f64::from_bits(props::load(this, "pointPixelScale")) as f32
}

// ---------------------------------------------------------------- What an app wants to see

#[derive(Clone, Default)]
enum What {
    #[default]
    Nothing,
    Known(Wish),
    /// The person already chose it.
    Chosen(Arc<Source>),
}
#[derive(Clone, Default)]
struct Filter {
    what: What,
    rect: Option<CGRect>,
    menu_bar: bool,
}
fn on_display(this: Id, display: Id, _: Id, _: Id) -> Id {
    let id = props::load(display, "displayID") as u32;
    with::<Filter, _>(this, |f| (f.what, f.rect, f.menu_bar) = (What::Known(Wish::Display(id)), Some(area_frame(display, std::ptr::null())), true));
    props::store(this, "includedDisplays", Kind::Copy, array(vec![display]) as u64);
    this
}
extern "C-unwind" fn filter_display(this: Id, _: Sel, display: Id, more: Id) -> Id {
    on_display(this, display, more, NIL)
}
extern "C-unwind" fn filter_display_apps(this: Id, _: Sel, display: Id, apps: Id, but: Id) -> Id {
    on_display(this, display, apps, but)
}
extern "C-unwind" fn filter_window(this: Id, _: Sel, window: Id) -> Id {
    let id = props::load(window, "windowID") as u32;
    with::<Filter, _>(this, |f| (f.what, f.rect) = (What::Known(Wish::Window(id)), Some(area_frame(window, std::ptr::null()))));
    props::store(this, "includedWindows", Kind::Copy, array(vec![window]) as u64);
    this
}
extern "C-unwind" fn filter_rect(this: Id, _: Sel) -> CGRect {
    let f = with::<Filter, _>(this, |f| f.clone());
    match f.what {
        What::Chosen(s) => {
            let (w, h, _) = s.size();
            CGRect::new(0.0, 0.0, w, h)
        }
        _ => f.rect.unwrap_or(NOWHERE),
    }
}
extern "C-unwind" fn filter_scale(this: Id, _: Sel) -> f32 {
    match with::<Filter, _>(this, |f| f.what.clone()) {
        What::Chosen(s) => s.size().2 as f32,
        What::Known(Wish::Display(id)) => obuntu_bridge_wayland::displays().iter().find(|d| d.id == id).map_or(1.0, |d| d.backing_scale() as f32),
        _ => obuntu_bridge_wayland::main_display().backing_scale() as f32,
    }
}
extern "C-unwind" fn filter_style(this: Id, _: Sel) -> isize {
    const WINDOW: isize = 1;
    const DISPLAY: isize = 2;
    match with::<Filter, _>(this, |f| f.what.clone()) {
        What::Nothing => 0,
        What::Known(Wish::Window(_)) => WINDOW,
        What::Chosen(s) if s.is_window() => WINDOW,
        _ => DISPLAY,
    }
}
extern "C-unwind" fn filter_kind(this: Id, s: Sel) -> isize {
    // `SCStreamType`: a window or a display.
    (filter_style(this, s) != 1) as isize
}
extern "C-unwind" fn filter_menu_bar(this: Id, _: Sel) -> bool {
    with::<Filter, _>(this, |f| f.menu_bar)
}
extern "C-unwind" fn filter_set_menu_bar(this: Id, _: Sel, on: bool) {
    with::<Filter, _>(this, |f| f.menu_bar = on)
}

// ---------------------------------------------------------------- How it wants it

#[derive(Clone)]
struct Wanted {
    part: CGRect,
    place: CGRect,
    interval: CMTime,
}
impl Default for Wanted {
    fn default() -> Wanted {
        Wanted { part: NOWHERE, place: NOWHERE, interval: CMTime::new(1, 60) }
    }
}
extern "C-unwind" fn config_part(this: Id, _: Sel) -> CGRect {
    with::<Wanted, _>(this, |w| w.part)
}
extern "C-unwind" fn config_set_part(this: Id, _: Sel, r: CGRect) {
    with::<Wanted, _>(this, |w| w.part = r)
}
extern "C-unwind" fn config_place(this: Id, _: Sel) -> CGRect {
    with::<Wanted, _>(this, |w| w.place)
}
extern "C-unwind" fn config_set_place(this: Id, _: Sel, r: CGRect) {
    with::<Wanted, _>(this, |w| w.place = r)
}
obuntu_bridge_audio::by_value! { @method
    obuntu_sc_config_interval: big |a, this| {
        a.ret_val(with::<Wanted, _>(this as Id, |w| w.interval));
    }
    obuntu_sc_config_set_interval: |a, this| {
        let t = a.val::<CMTime>();
        with::<Wanted, _>(this as Id, |w| w.interval = t);
    }
}

/// What a stream needs of it.
#[derive(Clone)]
struct Config {
    shape: Shape,
    cursor: bool,
    interval: Duration,
    /// How many pictures may wait for the app.
    depth: usize,
    /// Dots a second and channels, and whether the app's own is left out.
    sound: Option<(u32, u32, bool)>,
}
fn config(o: Id) -> Config {
    let o = if o.is_null() { objc_autorelease(send(class("SCStreamConfiguration"), "new", &[])) } else { o };
    let wanted = with::<Wanted, _>(o, |w| w.clone());
    let n = |k: &str| send(o, k, &[]) as usize;
    let flag = |k: &str| asks(o, k, &[]);
    const LARGEST: usize = 16384;
    let shape = Shape {
        width: n("width").clamp(1, LARGEST),
        height: n("height").clamp(1, LARGEST),
        format: n("pixelFormat") as u32,
        part: wanted.part,
        place: wanted.place,
        grows: flag("scalesToFit"),
        keeps_shape: flag("preservesAspectRatio"),
    };
    let sound = flag("capturesAudio").then(|| (n("sampleRate").clamp(8000, 48000) as u32, n("channelCount").clamp(1, 2) as u32, flag("excludesCurrentProcessAudio")));
    let interval = if wanted.interval.is_numeric() { wanted.interval.seconds().clamp(0.0, 3600.0) } else { 0.0 };
    Config { shape, cursor: flag("showsCursor"), interval: Duration::from_secs_f64(interval), depth: n("queueDepth").clamp(1, 8), sound }
}

// ---------------------------------------------------------------- The stream

struct Run {
    stop: AtomicBool,
    config: Mutex<Config>,
    source: Mutex<Arc<Source>>,
}
#[derive(Default)]
struct Stream {
    filter: Held,
    config: Held,
    delegate: Weak,
    /// Who gets the pictures or the sound, and on which queue.
    outputs: Vec<(Held, Held, isize)>,
    run: Running,
    /// Between being asked to start and having what to show.
    starting: bool,
}
/// Has it stop when it goes.
#[derive(Default)]
struct Running(Option<Arc<Run>>);
impl Drop for Running {
    fn drop(&mut self) {
        if let Some(r) = &self.0 {
            r.stop.store(true, Ordering::Release);
        }
    }
}
extern "C-unwind" fn stream_init(this: Id, _: Sel, filter: Id, config: Id, delegate: Id) -> Id {
    let new = Stream { filter: Held::new(filter), config: Held::new(config), delegate: Weak::new(delegate), ..Default::default() };
    with::<Stream, _>(this, |s| *s = new);
    this
}
const SCREEN: isize = 0;
const SOUND: isize = 1;
fn no_output(kind: isize) -> Id {
    match kind {
        SCREEN => NIL,
        SOUND if obuntu_bridge_audio::pw::get().is_some() => NIL,
        SOUND => error(NO_SOUND, "The sound of the computer cannot be captured here."),
        _ => error(NO_MICROPHONE, "The microphone cannot be captured with the screen here."),
    }
}
fn tell(out: *mut Id, e: Id) -> bool {
    if !out.is_null() && !e.is_null() {
        unsafe { *out = e };
    }
    e.is_null()
}
extern "C-unwind" fn stream_add(this: Id, _: Sel, output: Id, kind: isize, queue: Id, out: *mut Id) -> bool {
    let e = no_output(kind);
    if e.is_null() {
        let new = (Held::new(output), Held::new(queue), kind);
        with::<Stream, _>(this, |s| s.outputs.push(new));
    }
    tell(out, e)
}
extern "C-unwind" fn stream_remove(this: Id, _: Sel, output: Id, kind: isize, out: *mut Id) -> bool {
    let gone = with::<Stream, _>(this, |s| {
        let i = s.outputs.iter().position(|o| o.0.get() == output && o.2 == kind)?;
        Some(s.outputs.remove(i))
    });
    tell(out, if gone.is_some() { NIL } else { error(INVALID, "The stream does not have this output.") })
}

/// Finds what a filter is for and calls `then` with it.
fn find(filter: Id, cursor: bool, then: impl FnOnce(Result<Arc<Source>, Id>) + Send + 'static) {
    match with::<Filter, _>(filter, |f| f.what.clone()) {
        What::Nothing => then(Err(error(NO_SOURCE, "There is nothing to capture."))),
        What::Chosen(s) if s.is_over() => then(Err(error(NO_SOURCE, "What was shared is no longer shared."))),
        What::Chosen(s) => then(Ok(s)),
        What::Known(w) => source::find(w, cursor, Box::new(move |r| pooled(|| then(r.map_err(|why| refused(&why)))))),
    }
}
extern "C-unwind" fn stream_start(this: Id, _: Sel, block: Id) {
    let block = keep_block(block);
    let (busy, filter, wanted) = with::<Stream, _>(this, |s| {
        let busy = s.run.0.is_some() || s.starting;
        s.starting = true;
        (busy, s.filter.clone(), s.config.clone())
    });
    if busy {
        return done(&block, error(IS_RUNNING, "The stream is already started."));
    }
    let wanted = config(wanted.get());
    let stream = Held::new(this);
    find(filter.get(), wanted.cursor, move |r| {
        let e = match r {
            Err(e) => e,
            Ok(source) => {
                let run = Arc::new(Run { stop: AtomicBool::new(false), config: Mutex::new(wanted), source: Mutex::new(source) });
                let (own, weak) = (run.clone(), Weak::new(stream.get()));
                if let Some(sound) = lock(&run.config).sound {
                    let (run, stream) = (run.clone(), Weak::new(stream.get()));
                    let _ = obuntu_abi_darwin::gs_tls::spawn_named("screen sound", move || hear(&run, &stream, sound));
                }
                // It was stopped before it began.
                let stopped = with::<Stream, _>(stream.get(), |s| {
                    let go = std::mem::take(&mut s.starting);
                    s.run.0 = go.then(|| run);
                    !go
                });
                if stopped {
                    error(NOT_STARTED, "The stream was stopped.")
                } else if obuntu_abi_darwin::gs_tls::spawn_named("screen stream", move || show(&own, &weak)).is_err() {
                    with::<Stream, _>(stream.get(), |s| s.run.0.take());
                    error(NOT_STARTED, "no thread for the stream")
                } else {
                    NIL
                }
            }
        };
        if !e.is_null() {
            with::<Stream, _>(stream.get(), |s| s.starting = false);
        }
        done(&block, e);
    });
}
extern "C-unwind" fn stream_stop(this: Id, _: Sel, block: Id) {
    let (run, was) = with::<Stream, _>(this, |s| (s.run.0.take(), std::mem::take(&mut s.starting)));
    if let Some(r) = &run {
        r.stop.store(true, Ordering::Release);
    }
    let (block, fine) = (keep_block(block), run.is_some() || was);
    on(NIL, move || done(&block, if fine { NIL } else { error(IS_NOT_RUNNING, "The stream is not started.") }));
}
extern "C-unwind" fn stream_update(this: Id, _: Sel, new: Id, block: Id) {
    let run = with::<Stream, _>(this, |s| {
        s.config = Held::new(new);
        s.run.0.clone()
    });
    if let Some(r) = run {
        *lock(&r.config) = config(new);
    }
    let block = keep_block(block);
    on(NIL, move || done(&block, NIL));
}
extern "C-unwind" fn stream_filter(this: Id, _: Sel, new: Id, block: Id) {
    let block = keep_block(block);
    let run = with::<Stream, _>(this, |s| {
        s.filter = Held::new(new);
        s.run.0.clone()
    });
    let Some(run) = run else { return on(NIL, move || done(&block, NIL)) };
    let cursor = lock(&run.config).cursor;
    find(new, cursor, move |r| match r {
        Ok(s) => {
            *lock(&run.source) = s;
            done(&block, NIL);
        }
        Err(e) => done(&block, e),
    });
}
extern "C-unwind" fn stream_clock(_: Id, _: Sel) -> Id {
    unsafe { clock::CMClockGetHostTimeClock() as Id }
}

/// A sample with a picture as an app wants it (+1), or null.
fn sample_of(p: &Picture, source: &Source, c: &Config, scaler: &Mutex<Scaler>) -> CFTypeRef {
    let (_, _, per_point) = source.size();
    let (image, placed) = compose::buffer(p, &c.shape, per_point, scaler);
    if image.is_null() {
        return image;
    }
    let (mut desc, mut s): (CFTypeRef, CFTypeRef) = (std::ptr::null(), std::ptr::null());
    let timing = Timing { duration: time::INVALID, pts: CMTime::new(p.at as i64, 1_000_000_000), dts: time::INVALID };
    unsafe {
        format::CMVideoFormatDescriptionCreateForImageBuffer(std::ptr::null(), image, &mut desc);
        sample::CMSampleBufferCreateReadyWithImageBuffer(std::ptr::null(), image, desc, &timing, &mut s);
    }
    cf::release(desc);
    cv::release(image);
    if s.is_null() {
        return s;
    }
    let about = cf::arr_get(unsafe { sample::CMSampleBufferGetSampleAttachmentsArray(s, 1) }, 0);
    let put = |k: &str, v: CFTypeRef| {
        cf::dict_set_text(about, k, v);
        cf::release(v);
    };
    let rect = |r: CGRect| cg_rect_create_dict_rep(r) as CFTypeRef;
    let in_points = |n: usize| n as f64 / per_point;
    let all = CGRect::new(in_points(placed.x), in_points(placed.y), in_points(placed.w), in_points(placed.h));
    const COMPLETE: i64 = 0;
    put("SCStreamUpdateFrameStatus", cf::num_i64(COMPLETE));
    put("SCStreamUpdateFrameDisplayTime", cf::num_i64(p.at as i64));
    put("SCStreamUpdateFrameScaleFactor", cf::num_f64(per_point));
    put("SCStreamUpdateFrameContentScale", cf::num_f64(placed.scale));
    put("SCStreamUpdateFrameContentRect", rect(all));
    put("SCStreamUpdateFrameBoundingRect", rect(all));
    // The desktop does not say what changed.
    let changed = rect(CGRect::new(0.0, 0.0, c.shape.width as f64, c.shape.height as f64));
    let list = cf::arr_new(&[changed]);
    cf::release(changed);
    put("SCStreamUpdateFrameDirtyRects", list);
    s
}

/// Gives an app the pictures of a stream until it ends.
fn show(run: &Arc<Run>, stream: &Weak) {
    let scaler = Mutex::new(Scaler::new());
    let waiting = Arc::new(AtomicUsize::new(0));
    // Which it was, of what; and when the next may come.
    let (mut last, mut of, mut next) = (0, std::ptr::null(), Instant::now());
    while !run.stop.load(Ordering::Acquire) {
        let source = lock(&run.source).clone();
        if of != Arc::as_ptr(&source) {
            (last, of) = (0, Arc::as_ptr(&source));
        }
        if source.is_over() {
            return pooled(|| ended(run, stream));
        }
        if source.after(last, Duration::from_millis(100)).is_none() {
            continue;
        }
        let c = lock(&run.config).clone();
        let early = next.saturating_duration_since(Instant::now());
        if !early.is_zero() || waiting.load(Ordering::Acquire) >= c.depth {
            // The newest is shown when its time comes.
            std::thread::sleep(early.clamp(Duration::from_millis(1), Duration::from_millis(20)));
            continue;
        }
        let Some(p) = source.latest() else { continue };
        last = p.number;
        next = (next + c.interval).max(Instant::now() - c.interval);
        let gone = pooled(|| {
            let s = stream.get();
            if s.is_null() {
                return true;
            }
            let outputs: Vec<_> = with::<Stream, _>(s, |s| s.outputs.iter().filter(|o| o.2 == SCREEN).cloned().collect());
            let sample = if outputs.is_empty() { std::ptr::null() } else { sample_of(&p, &source, &c, &scaler) };
            if sample.is_null() {
                return false;
            }
            for (output, queue, _) in outputs {
                waiting.fetch_add(1, Ordering::AcqRel);
                let (run, waiting) = (run.clone(), waiting.clone());
                let (s, sample) = (Held::new(s), cf::retain(sample) as usize);
                on(queue.get(), move || {
                    if !run.stop.load(Ordering::Acquire) && responds(output.get(), "stream:didOutputSampleBuffer:ofType:") {
                        send(output.get(), "stream:didOutputSampleBuffer:ofType:", &[s.get() as usize, sample, SCREEN as usize]);
                    }
                    cf::release(sample as CFTypeRef);
                    waiting.fetch_sub(1, Ordering::AcqRel);
                });
            }
            cf::release(sample);
            false
        });
        if gone {
            return;
        }
    }
}
/// Gives an app the sound that goes with a stream until it ends.
fn hear(run: &Arc<Run>, stream: &Weak, (rate, channels, without_us): (u32, u32, bool)) {
    let waiting = Arc::new(AtomicUsize::new(0));
    super::sound::run(rate, channels, without_us, |sample| {
        if run.stop.load(Ordering::Acquire) || lock(&run.source).is_over() {
            return false;
        }
        let s = stream.held();
        if s.get().is_null() {
            return false;
        }
        const MOST: usize = 50;
        let outputs: Vec<_> = with::<Stream, _>(s.get(), |s| s.outputs.iter().filter(|o| o.2 == SOUND).cloned().collect());
        for (output, queue, _) in outputs {
            if waiting.load(Ordering::Acquire) >= MOST {
                continue;
            }
            waiting.fetch_add(1, Ordering::AcqRel);
            let (run, waiting, s) = (run.clone(), waiting.clone(), s.clone());
            let sample = cf::retain(sample) as usize;
            on(queue.get(), move || {
                if !run.stop.load(Ordering::Acquire) && responds(output.get(), "stream:didOutputSampleBuffer:ofType:") {
                    send(output.get(), "stream:didOutputSampleBuffer:ofType:", &[s.get() as usize, sample, SOUND as usize]);
                }
                cf::release(sample as CFTypeRef);
                waiting.fetch_sub(1, Ordering::AcqRel);
            });
        }
        true
    });
}
/// The person ended the sharing, or the window was closed.
fn ended(run: &Arc<Run>, stream: &Weak) {
    let s = stream.get();
    if s.is_null() {
        return;
    }
    let delegate = with::<Stream, _>(s, |s| {
        if s.run.0.as_ref().is_some_and(|r| Arc::ptr_eq(r, run)) {
            s.run.0 = None;
        }
        s.delegate.clone()
    });
    if responds(delegate.get(), "stream:didStopWithError:") {
        send(delegate.get(), "stream:didStopWithError:", &[s as usize, error(ENDED, "The user stopped the stream.") as usize]);
    }
}

// ---------------------------------------------------------------- One picture

fn one(filter: Id, wanted: Id, then: impl FnOnce(Result<(Arc<Picture>, Arc<Source>, Config), Id>) + Send + 'static) {
    let c = config(wanted);
    find(filter, c.cursor, move |r| {
        then(r.and_then(|s| {
            let p = s.after(0, Duration::from_secs(3)).ok_or_else(|| error(NOT_STARTED, "The desktop gave no picture."))?;
            Ok((p, s, c))
        }))
    });
}
extern "C-unwind" fn shot_image(_: Id, _: Sel, filter: Id, wanted: Id, block: Id) {
    let block = keep_block(block);
    one(filter, wanted, move |r| match r {
        Ok((p, s, c)) => {
            let image = compose::image(&p, c.shape.part, Some((c.shape.width, c.shape.height)), s.size().2);
            call(block.get(), &[image as u64, if image.is_null() { error(NOT_STARTED, "no picture could be made") as u64 } else { 0 }]);
            obuntu_bridge_cg::cg_image_release(image);
        }
        Err(e) => {
            call(block.get(), &[0, e as u64]);
        }
    });
}
extern "C-unwind" fn shot_sample(_: Id, _: Sel, filter: Id, wanted: Id, block: Id) {
    let block = keep_block(block);
    one(filter, wanted, move |r| match r {
        Ok((p, s, c)) => {
            let sample = sample_of(&p, &s, &c, &Mutex::new(Scaler::new()));
            call(block.get(), &[sample as u64, if sample.is_null() { error(NOT_STARTED, "no picture could be made") as u64 } else { 0 }]);
            cf::release(sample);
        }
        Err(e) => {
            call(block.get(), &[0, e as u64]);
        }
    });
}

// ---------------------------------------------------------------- The person chooses

#[derive(Default)]
struct Picker {
    active: bool,
    observers: Vec<Held>,
    usual: Held,
    /// By stream.
    configs: Vec<(usize, Held)>,
}
fn picker() -> Id {
    static P: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *P.get_or_init(|| send(class("SCContentSharingPicker"), "new", &[]) as usize) as Id
}
extern "C-unwind" fn picker_shared(_: Id, _: Sel) -> Id {
    picker()
}
extern "C-unwind" fn picker_active(this: Id, _: Sel) -> bool {
    with::<Picker, _>(this, |p| p.active)
}
extern "C-unwind" fn picker_set_active(this: Id, _: Sel, on: bool) {
    with::<Picker, _>(this, |p| p.active = on)
}
extern "C-unwind" fn picker_add(this: Id, _: Sel, o: Id) {
    let new = Held::new(o);
    with::<Picker, _>(this, |p| {
        if !p.observers.iter().any(|x| x.get() == o) {
            p.observers.push(new);
        }
    })
}
extern "C-unwind" fn picker_remove(this: Id, _: Sel, o: Id) {
    let gone = with::<Picker, _>(this, |p| p.observers.iter().position(|x| x.get() == o).map(|i| p.observers.remove(i)));
    drop(gone);
}
extern "C-unwind" fn picker_usual(this: Id, _: Sel) -> Id {
    let c = with::<Picker, _>(this, |p| p.usual.clone());
    let c = if c.get().is_null() { objc_autorelease(send(class("SCContentSharingPickerConfiguration"), "new", &[])) } else { c.get() };
    objc_autorelease(send(c, "copy", &[]))
}
extern "C-unwind" fn picker_set_usual(this: Id, _: Sel, c: Id) {
    let new = Held::new(objc_autorelease(send(c, "copy", &[])));
    let old = with::<Picker, _>(this, |p| std::mem::replace(&mut p.usual, new));
    drop(old);
}
extern "C-unwind" fn picker_set_config(this: Id, _: Sel, c: Id, stream: Id) {
    let new = (!c.is_null()).then(|| (stream as usize, Held::new(objc_autorelease(send(c, "copy", &[])))));
    let old = with::<Picker, _>(this, |p| {
        let old = p.configs.iter().position(|x| x.0 == stream as usize).map(|i| p.configs.remove(i));
        p.configs.extend(new);
        old
    });
    drop(old);
}
/// Which kinds of things may be chosen, of a style and what the app allows.
fn kinds(this: Id, stream: Id, style: isize) -> u32 {
    let c = with::<Picker, _>(this, |p| p.configs.iter().find(|c| c.0 == stream as usize && !stream.is_null()).map_or(p.usual.clone(), |c| c.1.clone()));
    const A_WINDOW: u64 = 0b1111;
    const A_DISPLAY: u64 = 1 << 4;
    let modes = if c.get().is_null() { 0 } else { props::load(c.get(), "allowedPickerModes") };
    let allowed = match (modes & A_WINDOW != 0, modes & A_DISPLAY != 0) {
        (true, false) => WINDOWS,
        (false, true) => SCREENS,
        _ => WINDOWS | SCREENS,
    };
    match style {
        1 | 3 => WINDOWS,
        2 => SCREENS,
        _ => allowed,
    }
}
fn present(this: Id, stream: Id, style: isize) {
    if !picker_active(this, std::ptr::null()) {
        return;
    }
    let (kinds, stream) = (kinds(this, stream, style), Held::new(stream));
    let work = move || {
        let r = source::open(kinds, true, None);
        queues::on_main_queue(move || {
            pooled(|| {
                let observers = with::<Picker, _>(picker(), |p| p.observers.clone());
                let filter = r.as_ref().map(|s| make(class("SCContentFilter"), Filter { what: What::Chosen(s.clone()), rect: None, menu_bar: true }));
                for o in &observers {
                    let (message, a): (&str, [usize; 3]) = match (&filter, r.as_ref().err()) {
                        (Ok(f), _) => ("contentSharingPicker:didUpdateWithFilter:forStream:", [picker() as usize, *f as usize, stream.get() as usize]),
                        (_, Some(Refused::ByPerson)) | (_, None) => ("contentSharingPicker:didCancelForStream:", [picker() as usize, stream.get() as usize, 0]),
                        (_, Some(why)) => ("contentSharingPickerStartDidFailWithError:", [refused(why) as usize, 0, 0]),
                    };
                    if responds(o.get(), message) {
                        send(o.get(), message, &a);
                    }
                }
            })
        });
    };
    let _ = obuntu_abi_darwin::gs_tls::spawn_named("screen picker", work);
}
extern "C-unwind" fn picker_present(this: Id, _: Sel) {
    present(this, NIL, 0);
}
extern "C-unwind" fn picker_present_style(this: Id, _: Sel, style: isize) {
    present(this, NIL, style);
}
extern "C-unwind" fn picker_present_for(this: Id, _: Sel, stream: Id) {
    present(this, stream, 0);
}
extern "C-unwind" fn picker_present_for_style(this: Id, _: Sel, stream: Id, style: isize) {
    present(this, stream, style);
}
const PICKER_NUMBERS: &[&str] = &["allowedPickerModes", "allowsChangingSelectedContent"];
const PICKER_LISTS: &[&str] = &["excludedWindowIDs", "excludedBundleIDs"];
extern "C-unwind" fn picker_config_copy(this: Id, _: Sel, _: usize) -> Id {
    let new = send(class("SCContentSharingPickerConfiguration"), "new", &[]);
    PICKER_NUMBERS.iter().for_each(|k| number(new, k, props::load_or(this, k, 1)));
    PICKER_LISTS.iter().for_each(|k| props::store(new, k, Kind::Copy, props::load(this, k)));
    new
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    use Kind::{Assign, Copy, Int, Strong};
    let c = define::<Area>("SCDisplay", "NSObject");
    methods(c, &[("frame", area_frame as P)]);
    props::properties(c as _, Int, &["displayID", "width", "height"]);
    let c = define::<Area>("SCWindow", "NSObject");
    methods(c, &[("frame", area_frame as P)]);
    props::properties(c as _, Int, &["windowID", "windowLayer", "isOnScreen", "isActive"]);
    props::properties(c as _, Copy, &["title"]);
    props::properties(c as _, Strong, &["owningApplication"]);
    let c = props::define_class("SCRunningApplication", class("NSObject") as _);
    props::properties(c, Copy, &["bundleIdentifier", "applicationName"]);
    props::properties(c, Int, &["processID"]);
    let c = props::define_class("SCShareableContent", class("NSObject") as _);
    props::properties(c, Copy, &["displays", "windows", "applications"]);
    class_methods(c as Id, &[
        ("getShareableContentWithCompletionHandler:", content_get as P),
        ("getCurrentProcessShareableContentWithCompletionHandler:", content_get as P),
        ("getShareableContentExcludingDesktopWindows:onScreenWindowsOnly:completionHandler:", content_get_some as P),
        ("getShareableContentExcludingDesktopWindows:onScreenWindowsOnlyAboveWindow:completionHandler:", content_get_near as P),
        ("getShareableContentExcludingDesktopWindows:onScreenWindowsOnlyBelowWindow:completionHandler:", content_get_near as P),
        ("infoForFilter:", content_info as P),
    ]);
    let c = define::<Area>("SCShareableContentInfo", "NSObject");
    methods(c, &[("contentRect", area_frame as P), ("pointPixelScale", info_scale as P)]);
    props::properties(c as _, Int, &["style"]);
    let c = define::<Filter>("SCContentFilter", "NSObject");
    props::properties(c as _, Copy, &["includedDisplays", "includedWindows", "includedApplications"]);
    methods(c, &[
        ("init", init::<Filter> as P),
        ("initWithDesktopIndependentWindow:", filter_window as P),
        ("initWithDisplay:excludingWindows:", filter_display as P),
        ("initWithDisplay:includingWindows:", filter_display as P),
        ("initWithDisplay:excludingApplications:exceptingWindows:", filter_display_apps as P),
        ("initWithDisplay:includingApplications:exceptingWindows:", filter_display_apps as P),
        ("contentRect", filter_rect as P),
        ("pointPixelScale", filter_scale as P),
        ("style", filter_style as P),
        ("streamType", filter_kind as P),
        ("includeMenuBar", filter_menu_bar as P),
        ("setIncludeMenuBar:", filter_set_menu_bar as P),
    ]);
    let c = define::<Wanted>("SCStreamConfiguration", "NSObject");
    for (k, usual) in [
        ("width", 1920),
        ("height", 1080),
        ("pixelFormat", cv::PF_BGRA as u64),
        ("showsCursor", 1),
        ("showMouseClicks", 0),
        ("scalesToFit", 0),
        ("preservesAspectRatio", 1),
        ("queueDepth", 3),
        ("capturesAudio", 0),
        ("captureMicrophone", 0),
        ("sampleRate", 48000),
        ("channelCount", 2),
        ("excludesCurrentProcessAudio", 0),
        ("ignoreShadowsDisplay", 0),
        ("ignoreShadowsSingleWindow", 0),
        ("ignoreGlobalClipDisplay", 0),
        ("ignoreGlobalClipSingleWindow", 0),
        ("shouldBeOpaque", 0),
        ("includeChildWindows", 1),
        ("captureResolution", 0),
        ("presenterOverlayPrivacyAlertSetting", 0),
        ("captureDynamicRange", 0),
    ] {
        props::property(c as _, k, Int, None, usual);
    }
    // A colour of Core Graphics, a constant or a name.
    props::properties(c as _, Assign, &["backgroundColor", "colorMatrix"]);
    props::properties(c as _, Copy, &["colorSpaceName", "streamName", "microphoneCaptureDeviceID"]);
    methods(c, &[
        ("init", init::<Wanted> as P),
        ("sourceRect", config_part as P),
        ("setSourceRect:", config_set_part as P),
        ("destinationRect", config_place as P),
        ("setDestinationRect:", config_set_place as P),
        ("minimumFrameInterval", swift_entry_addr!(obuntu_sc_config_interval) as P),
        ("setMinimumFrameInterval:", swift_entry_addr!(obuntu_sc_config_set_interval) as P),
    ]);
    let c = define::<Stream>("SCStream", "NSObject");
    methods(c, &[
        ("initWithFilter:configuration:delegate:", stream_init as P),
        ("addStreamOutput:type:sampleHandlerQueue:error:", stream_add as P),
        ("removeStreamOutput:type:error:", stream_remove as P),
        ("startCaptureWithCompletionHandler:", stream_start as P),
        ("stopCaptureWithCompletionHandler:", stream_stop as P),
        ("updateConfiguration:completionHandler:", stream_update as P),
        ("updateContentFilter:completionHandler:", stream_filter as P),
        ("synchronizationClock", stream_clock as P),
    ]);
    let c = props::define_class("SCScreenshotManager", class("NSObject") as _);
    class_methods(c as Id, &[
        ("captureImageWithFilter:configuration:completionHandler:", shot_image as P),
        ("captureSampleBufferWithFilter:configuration:completionHandler:", shot_sample as P),
    ]);
    let c = props::define_class("SCContentSharingPickerConfiguration", class("NSObject") as _);
    props::property(c, "allowedPickerModes", Int, None, 0);
    props::property(c, "allowsChangingSelectedContent", Int, None, 1);
    props::properties(c, Copy, PICKER_LISTS);
    methods(c as Id, &[("copyWithZone:", picker_config_copy as P)]);
    let c = define::<Picker>("SCContentSharingPicker", "NSObject");
    class_methods(c, &[("sharedPicker", picker_shared as P)]);
    props::properties(c as _, Strong, &["maximumStreamCount"]);
    methods(c, &[
        ("isActive", picker_active as P),
        ("active", picker_active as P),
        ("setActive:", picker_set_active as P),
        ("addObserver:", picker_add as P),
        ("removeObserver:", picker_remove as P),
        ("defaultConfiguration", picker_usual as P),
        ("setDefaultConfiguration:", picker_set_usual as P),
        ("setConfiguration:forStream:", picker_set_config as P),
        ("present", picker_present as P),
        ("presentPickerUsingContentStyle:", picker_present_style as P),
        ("presentPickerForStream:", picker_present_for as P),
        ("presentPickerForStream:usingContentStyle:", picker_present_for_style as P),
    ]);
    for name in [
        "SCDisplay",
        "SCWindow",
        "SCRunningApplication",
        "SCShareableContent",
        "SCShareableContentInfo",
        "SCContentFilter",
        "SCStreamConfiguration",
        "SCStream",
        "SCScreenshotManager",
        "SCContentSharingPicker",
        "SCContentSharingPickerConfiguration",
    ] {
        let c = class(name);
        syms.insert(format!("_OBJC_CLASS_$_{name}").leak(), c as usize);
        syms.insert(format!("_OBJC_METACLASS_$_{name}").leak(), obuntu_abi_objc::runtime::object_getClass(c) as usize);
    }
    let about = ["Status", "DisplayTime", "ScaleFactor", "ContentScale", "ContentRect", "BoundingRect", "ScreenRect", "DirtyRects", "PresenterOverlayContentRect"];
    let names = about.map(|n| (format!("_SCStreamFrameInfo{n}"), format!("SCStreamUpdateFrame{n}")));
    for (symbol, value) in names.into_iter().chain([("_SCStreamErrorDomain".into(), ERRORS.into())]) {
        let place: &'static usize = Box::leak(Box::new(obuntu_abi_foundation::strings::nsstring_from_str(&value) as usize));
        syms.insert(symbol.leak(), place as *const usize as usize);
    }
}
