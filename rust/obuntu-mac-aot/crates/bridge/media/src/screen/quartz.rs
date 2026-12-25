//! `CGDisplayStream` and the functions of Quartz that give a picture of the screen.

use super::compose::{self, Shape};
use super::kit;
use super::source::{self, Source, Wish};
use crate::vt::codec::Scaler;
use crate::cv;
use obuntu_abi_darwin::{queues, runloop};
use obuntu_abi_foundation::props;
use obuntu_abi_foundation::support::*;
use obuntu_bridge_audio::cf;
use obuntu_bridge_cg::{cg_display_bounds, CGRect};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const STREAM: &str = "OBCGDisplayStream";
const UPDATE: &str = "OBCGDisplayStreamUpdate";
/// `CGDisplayStreamFrameStatus`.
const COMPLETE: u64 = 0;
const STOPPED: u64 = 3;

#[derive(Default)]
struct Stream {
    display: u32,
    shape: Option<Shape>,
    interval: Duration,
    cursor: bool,
    block: Held,
    /// Null for the main one, whose run loop apps put it on.
    queue: Held,
    run: Running,
    source: Option<Shared>,
}
/// A run loop's source, released with the stream.
struct Shared(usize);
impl Drop for Shared {
    fn drop(&mut self) {
        cf::release(self.0 as *const c_void);
    }
}
/// Has it stop when it goes.
#[derive(Default)]
struct Running(Option<Arc<AtomicBool>>);
impl Drop for Running {
    fn drop(&mut self) {
        if let Some(r) = &self.0 {
            r.store(true, Ordering::Release);
        }
    }
}
#[derive(Default)]
struct Update {
    changed: Vec<CGRect>,
    missed: usize,
}

fn setting(all: Id, key: &str) -> Id {
    if all.is_null() { NIL } else { send(all, "objectForKey:", &[text(key) as usize]) }
}
fn new(display: u32, width: usize, height: usize, format: u32, all: Id, queue: Id, block: Id) -> Id {
    if width == 0 || height == 0 || crate::vt::ff_for_cv(format).is_none() || cg_display_bounds(display).size.width == 0.0 {
        return NIL;
    }
    let rect = |k: &str| {
        let mut r = CGRect::new(0.0, 0.0, 0.0, 0.0);
        let d = setting(all, k);
        if !d.is_null() {
            obuntu_bridge_cg::cg_drawing::cg_rect_make_with_dict_rep(d, &mut r);
        }
        r
    };
    let flag = |k: &str, usual: bool| {
        let v = setting(all, k);
        if v.is_null() { usual } else { asks(v, "boolValue", &[]) }
    };
    let least = setting(all, "kCGDisplayStreamMinimumFrameTime");
    let shape = Shape { width, height, format, part: rect("kCGDisplayStreamSourceRect"), place: rect("kCGDisplayStreamDestinationRect"), grows: true, keeps_shape: flag("kCGDisplayStreamPreserveAspectRatio", true) };
    let s = Stream {
        display,
        shape: Some(shape),
        interval: Duration::from_secs_f64(if least.is_null() { 0.0 } else { asks_real(least, "doubleValue").clamp(0.0, 3600.0) }),
        cursor: flag("kCGDisplayStreamShowCursor", false),
        block: keep_block(block),
        queue: Held::new(queue),
        ..Default::default()
    };
    objc_retain(make(class(STREAM), s))
}
extern "C" fn stream_create(display: u32, width: usize, height: usize, format: u32, all: Id, block: Id) -> Id {
    new(display, width, height, format, all, NIL, block)
}
extern "C" fn stream_create_on(display: u32, width: usize, height: usize, format: u32, all: Id, queue: Id, block: Id) -> Id {
    new(display, width, height, format, all, queue, block)
}
extern "C" fn stream_source(s: Id) -> Id {
    if !is_a(s, STREAM) {
        return NIL;
    }
    // Pictures come by the main queue, which every main run loop looks after.
    with::<Stream, _>(s, |s| s.source.get_or_insert_with(|| Shared(runloop::cf_runloop_source_create(std::ptr::null(), 0, std::ptr::null()) as usize)).0) as Id
}
fn on(queue: Id, f: impl FnOnce() + Send + 'static) {
    type Job = Box<dyn FnOnce() + Send>;
    extern "C" fn go(job: *mut c_void) {
        let job = unsafe { Box::from_raw(job as *mut Job) };
        pooled(job);
    }
    if queue.is_null() {
        return queues::on_main_queue(move || pooled(f));
    }
    let job: Job = Box::new(f);
    queues::dispatch_async_f(queue, Box::into_raw(Box::new(job)) as *mut c_void, go);
}
extern "C" fn stream_start(s: Id) -> i32 {
    const BAD: i32 = 1001;
    if !is_a(s, STREAM) {
        return BAD;
    }
    let stop = Arc::new(AtomicBool::new(false));
    let wanted = with::<Stream, _>(s, |s| {
        if s.run.0.is_some() {
            return None;
        }
        s.run.0 = Some(stop.clone());
        Some((s.display, s.cursor, s.shape.clone()?, s.interval, s.block.clone(), s.queue.clone()))
    });
    let Some((display, cursor, shape, interval, block, queue)) = wanted else { return 0 };
    source::find(Wish::Display(display), cursor, Box::new(move |r| {
        let end = (block.clone(), queue.clone());
        let started = r.is_ok_and(|source| obuntu_abi_darwin::gs_tls::spawn_named("display stream", move || show(&source, &stop, &shape, interval, &block, &queue)).is_ok());
        if !started {
            over(end.0, end.1.get());
        }
    }));
    0
}
fn over(block: Held, queue: Id) {
    on(queue, move || {
        call(block.get(), &[STOPPED, obuntu_bridge_audio::backend::host_time_ns(), 0, 0]);
    });
}
fn show(source: &Source, stop: &AtomicBool, shape: &Shape, interval: Duration, block: &Held, queue: &Held) {
    let scaler = Mutex::new(Scaler::new());
    let (mut last, mut next) = (0, Instant::now());
    while !stop.load(Ordering::Acquire) {
        if source.is_over() {
            break;
        }
        if source.after(last, Duration::from_millis(100)).is_none() {
            continue;
        }
        let early = next.saturating_duration_since(Instant::now());
        if !early.is_zero() {
            std::thread::sleep(early.min(Duration::from_millis(20)));
            continue;
        }
        let Some(p) = source.latest() else { continue };
        let missed = if last == 0 { 0 } else { (p.number - last - 1) as usize };
        last = p.number;
        next = (next + interval).max(Instant::now() - interval);
        let (b, _) = compose::buffer(&p, shape, source.size().2, &scaler);
        let surface = cf::retain(cv::iosurface(b)) as usize;
        cv::release(b);
        if surface == 0 {
            continue;
        }
        let (block, at, all) = (block.clone(), p.at, CGRect::new(0.0, 0.0, shape.width as f64, shape.height as f64));
        on(queue.get(), move || {
            let u = make(class(UPDATE), Update { changed: vec![all], missed });
            call(block.get(), &[COMPLETE, at, surface as u64, u as u64]);
            cf::release(surface as *const c_void);
        });
    }
    over(block.clone(), queue.get());
}
extern "C" fn stream_stop(s: Id) -> i32 {
    let run = if is_a(s, STREAM) { with::<Stream, _>(s, |s| s.run.0.take()) } else { None };
    if let Some(r) = run {
        r.store(true, Ordering::Release);
    }
    0
}
extern "C" fn update_rects(u: Id, _which: i32, count: *mut usize) -> *const CGRect {
    // They stay where they are for as long as the update lives.
    let (at, n) = if is_a(u, UPDATE) { with::<Update, _>(u, |u| (u.changed.as_ptr(), u.changed.len())) } else { (std::ptr::null(), 0) };
    if !count.is_null() {
        unsafe { *count = n };
    }
    at
}
extern "C" fn update_moved(_: Id, dx: *mut f64, dy: *mut f64) {
    for p in [dx, dy].into_iter().filter(|p| !p.is_null()) {
        unsafe { *p = 0.0 };
    }
}
extern "C" fn update_missed(u: Id) -> usize {
    if is_a(u, UPDATE) { with::<Update, _>(u, |u| u.missed) } else { 0 }
}
extern "C" fn update_merged(a: Id, b: Id) -> Id {
    let of = |u: Id| if is_a(u, UPDATE) { with::<Update, _>(u, |u| (u.changed.clone(), u.missed)) } else { Default::default() };
    let ((mut changed, n), (more, m)) = (of(a), of(b));
    changed.extend(more);
    objc_retain(make(class(UPDATE), Update { changed, missed: n + m }))
}
extern "C" fn stream_type() -> usize {
    STREAM_TYPE
}
extern "C" fn update_type() -> usize {
    UPDATE_TYPE
}
const STREAM_TYPE: usize = 310;
const UPDATE_TYPE: usize = 311;

/// A display as it is now, or part of it; null until the person let the app see it.
fn picture(display: u32, part: CGRect) -> *mut c_void {
    let bounds = cg_display_bounds(display);
    if bounds.size.width == 0.0 {
        return std::ptr::null_mut();
    }
    let Some(p) = source::still(Wish::Display(display)) else { return std::ptr::null_mut() };
    compose::image(&p, part, None, p.frame.w as f64 / bounds.size.width)
}
extern "C" fn display_image(display: u32) -> *mut c_void {
    picture(display, CGRect::new(0.0, 0.0, 0.0, 0.0))
}
extern "C" fn display_image_part(display: u32, part: CGRect) -> *mut c_void {
    picture(display, part)
}
extern "C" fn windows_image(bounds: CGRect, options: u32, _window: u32, _how: u32) -> *mut c_void {
    // Only one window, or what is above or below it: the desktop gives no such pictures.
    const ONLY_ON_SCREEN: u32 = 1;
    if options & !ONLY_ON_SCREEN != 0 && options != 0 {
        return std::ptr::null_mut();
    }
    // Everywhere is an endless rectangle.
    let b = cg_display_bounds(1);
    let all = !bounds.origin.x.is_finite() || bounds.size.width > 1e6 || bounds.size.width <= 0.0;
    let on = obuntu_bridge_wayland::displays().into_iter().find(|d| {
        let r = cg_display_bounds(d.id);
        !all && (r.origin.x..r.origin.x + r.size.width).contains(&bounds.origin.x) && (r.origin.y..r.origin.y + r.size.height).contains(&bounds.origin.y)
    });
    let (id, b) = on.map_or((1, b), |d| (d.id, cg_display_bounds(d.id)));
    let part = if all { CGRect::new(0.0, 0.0, 0.0, 0.0) } else { CGRect::new(bounds.origin.x - b.origin.x, bounds.origin.y - b.origin.y, bounds.size.width, bounds.size.height) };
    picture(id, part)
}

/// What `CGWindowListCopyWindowInfo` tells of the app's own windows; the desktop does not tell
/// of those of others.
fn described(numbers: Option<&[u64]>, on_screen: bool) -> Id {
    let app = kit::application();
    let get = |o: Id, k: &'static str| props::load(o, k);
    let whole = |n: u64| send(class("NSNumber"), "numberWithLongLong:", &[n as usize]);
    let all = kit::windows(app, on_screen).into_iter().filter(|&w| numbers.is_none_or(|n| n.contains(&get(w, "windowID"))));
    let all = all.map(|w| {
        let d = send(class("NSMutableDictionary"), "dictionary", &[]);
        let put = |k: &str, v: Id| {
            if !v.is_null() {
                send(d, "setObject:forKey:", &[v as usize, text(k) as usize]);
            }
        };
        let r = kit::area_frame(w, std::ptr::null());
        const BUFFERED: u64 = 2;
        const READ_ONLY: u64 = 1;
        put("kCGWindowNumber", whole(get(w, "windowID")));
        put("kCGWindowStoreType", whole(BUFFERED));
        put("kCGWindowLayer", whole(get(w, "windowLayer")));
        put("kCGWindowBounds", objc_autorelease(obuntu_bridge_cg::cg_drawing::cg_rect_create_dict_rep(r)));
        put("kCGWindowSharingState", whole(READ_ONLY));
        put("kCGWindowAlpha", whole(1));
        put("kCGWindowOwnerPID", whole(std::process::id() as u64));
        put("kCGWindowMemoryUsage", whole((r.size.width * r.size.height * 4.0) as u64));
        put("kCGWindowOwnerName", get(app, "applicationName") as Id);
        put("kCGWindowName", get(w, "title") as Id);
        if get(w, "isOnScreen") != 0 {
            put("kCGWindowIsOnscreen", whole(1));
        }
        d
    });
    array(all.collect())
}
/// `kCGWindowListOption…`.
const ON_SCREEN: u32 = 1;
const INCLUDING: u32 = 8;
extern "C" fn windows_info(options: u32, window: u32) -> Id {
    let one = [window as u64];
    let only = (options & INCLUDING != 0 && options & ON_SCREEN == 0).then_some(&one[..]);
    objc_retain(described(only, options & ON_SCREEN != 0))
}
extern "C" fn windows_described(numbers: Id) -> Id {
    let n = if numbers.is_null() { 0 } else { obuntu_abi_darwin::cf::cf_array_get_count(numbers) };
    let all: Vec<u64> = (0..n)
        .map(|i| {
            // They are numbers as they are, not objects; some apps give objects all the same.
            let v = obuntu_abi_darwin::cf::cf_array_get_value_at_index(numbers, i) as Id;
            const LARGEST: usize = u32::MAX as usize;
            if v as usize > LARGEST && is_a(v, "NSNumber") { send(v, "longLongValue", &[]) as u64 } else { v as u64 }
        })
        .collect();
    objc_retain(described(Some(&all), false))
}

extern "C" fn some_windows_image(_bounds: CGRect, _numbers: Id, _how: u32) -> *mut c_void {
    // As for one window: there is no picture of them alone.
    std::ptr::null_mut()
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    define::<Stream>(STREAM, "NSObject");
    define::<Update>(UPDATE, "NSObject");
    obuntu_abi_foundation::toll_free::add_type(STREAM, STREAM_TYPE);
    obuntu_abi_foundation::toll_free::add_type(UPDATE, UPDATE_TYPE);
    let functions: &[(&'static str, P)] = &[
        ("_CGDisplayStreamCreate", stream_create as P),
        ("_CGDisplayStreamCreateWithDispatchQueue", stream_create_on as P),
        ("_CGDisplayStreamGetRunLoopSource", stream_source as P),
        ("_CGDisplayStreamStart", stream_start as P),
        ("_CGDisplayStreamStop", stream_stop as P),
        ("_CGDisplayStreamGetTypeID", stream_type as P),
        ("_CGDisplayStreamUpdateGetTypeID", update_type as P),
        ("_CGDisplayStreamUpdateGetRects", update_rects as P),
        ("_CGDisplayStreamUpdateGetMovedRectsDelta", update_moved as P),
        ("_CGDisplayStreamUpdateGetDropCount", update_missed as P),
        ("_CGDisplayStreamUpdateCreateMergedUpdate", update_merged as P),
        ("_CGDisplayCreateImage", display_image as P),
        ("_CGDisplayCreateImageForRect", display_image_part as P),
        ("_CGWindowListCreateImage", windows_image as P),
        ("_CGWindowListCreateImageFromArray", some_windows_image as P),
        ("_CGWindowListCopyWindowInfo", windows_info as P),
        ("_CGWindowListCreateDescriptionFromArray", windows_described as P),
    ];
    syms.extend(functions.iter().map(|&(n, f)| (n, f as usize)));
}
