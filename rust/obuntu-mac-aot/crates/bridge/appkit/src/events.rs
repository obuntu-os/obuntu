//! `NSEvent` objects and the application event queue.
//!
//! Events carry their real fields (type, location, modifiers, key data, application-defined
//! subtype/data). The queue backs `-[NSApplication postEvent:atStart:]` and
//! `-nextEventMatchingMask:untilDate:inMode:dequeue:`, and `-sendEvent:` routes events
//! through local monitors to their window, as AppKit does.

use crate::extra_classes::{override_class_method as add_class_method, override_method as add_method};
use obuntu_abi_foundation::props::{load, properties, property, store, Kind};
use obuntu_abi_objc::blocks::{block_copy, block_release};
use obuntu_abi_objc::dispatch::{objc_autorelease, objc_release, objc_retain};
use obuntu_abi_objc::runtime::{class_respondsToSelector, objc_getClass, objc_msgSend, object_getClass, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::CGPoint;
use std::collections::VecDeque;
use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

pub const NS_EVENT_TYPE_APPLICATION_DEFINED: usize = 15;

fn queue() -> &'static Mutex<VecDeque<usize>> {
    static Q: OnceLock<Mutex<VecDeque<usize>>> = OnceLock::new();
    Q.get_or_init(|| Mutex::new(VecDeque::new()))
}

/// Seconds since system start-up, the `NSEvent.timestamp` time base.
pub fn event_timestamp() -> f64 {
    let mut ts = Timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { clock_gettime(1, &mut ts) };
    ts.tv_sec as f64 + ts.tv_nsec as f64 / 1e9
}

#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

extern "C" {
    fn clock_gettime(clk: i32, ts: *mut Timespec) -> i32;
}

fn event_class() -> *const ObjcClass {
    objc_getClass(c"NSEvent".as_ptr())
}

/// Fields of a new event; unset fields keep AppKit's zero defaults.
#[derive(Default, Clone)]
pub struct EventSpec {
    pub ty: usize,
    pub location: (f64, f64),
    pub modifier_flags: usize,
    pub timestamp: Option<f64>,
    pub window_number: isize,
    pub window: usize,
    pub subtype: i16,
    pub data1: isize,
    pub data2: isize,
    pub key_code: u16,
    pub characters: Option<String>,
    pub characters_ignoring_modifiers: Option<String>,
    pub is_repeat: bool,
    pub click_count: isize,
    pub button_number: isize,
    pub delta: (f64, f64),
    pub precise_scrolling: bool,
    pub phase: usize,
}

/// Creates an autoreleased `NSEvent` with the given fields.
pub fn make_event(spec: &EventSpec) -> *mut c_void {
    let cls = event_class();
    if cls.is_null() {
        return std::ptr::null_mut();
    }
    let ev = obuntu_abi_objc::runtime::objc_alloc_init(cls);
    if ev.is_null() {
        return ev;
    }
    let int = |k: &'static str, v: u64| store(ev, k, Kind::Int, v);
    let real = |k: &'static str, v: f64| store(ev, k, Kind::Real, v.to_bits());
    int("type", spec.ty as u64);
    real("locationX", spec.location.0);
    real("locationY", spec.location.1);
    int("modifierFlags", spec.modifier_flags as u64);
    real("timestamp", spec.timestamp.unwrap_or_else(event_timestamp));
    int("windowNumber", spec.window_number as u64);
    int("window", spec.window as u64);
    int("subtype", spec.subtype as i64 as u64);
    int("data1", spec.data1 as u64);
    int("data2", spec.data2 as u64);
    int("keyCode", spec.key_code as u64);
    int("isARepeat", spec.is_repeat as u64);
    int("clickCount", spec.click_count as u64);
    int("buttonNumber", spec.button_number as u64);
    real("deltaX", spec.delta.0);
    real("deltaY", spec.delta.1);
    real("scrollingDeltaX", spec.delta.0);
    real("scrollingDeltaY", spec.delta.1);
    int("hasPreciseScrollingDeltas", spec.precise_scrolling as u64);
    int("phase", spec.phase as u64);
    if let Some(c) = &spec.characters {
        let s = obuntu_abi_foundation::strings::nsstring_from_str(c);
        store(ev, "characters", Kind::Strong, s as u64);
        objc_release(s);
    }
    if let Some(c) = spec.characters_ignoring_modifiers.as_ref().or(spec.characters.as_ref()) {
        let s = obuntu_abi_foundation::strings::nsstring_from_str(c);
        store(ev, "charactersIgnoringModifiers", Kind::Strong, s as u64);
        objc_release(s);
    }
    objc_autorelease(ev)
}

pub fn event_type(ev: *mut c_void) -> usize {
    objc_msgSend(ev, intern_sel("type"), 0, 0, 0, 0) as usize
}

// --- Class methods ---

#[allow(clippy::too_many_arguments)]
extern "C" fn ev_other_event(
    _: *mut c_void,
    _: *const c_char,
    ty: usize,
    loc: CGPoint,
    flags: usize,
    ts: f64,
    window_number: isize,
    _ctx: usize,
    subtype: i16,
    data1: isize,
    data2: isize,
) -> *mut c_void {
    make_event(&EventSpec {
        ty,
        location: (loc.x, loc.y),
        modifier_flags: flags,
        timestamp: Some(ts),
        window_number,
        window: window_for_number(window_number),
        subtype,
        data1,
        data2,
        ..Default::default()
    })
}

/// The window whose `windowNumber` matches, if it is still open.
pub fn window_for_number(n: isize) -> usize {
    if n <= 0 {
        return 0;
    }
    let app = crate::app::shared_application();
    if app.is_null() {
        return 0;
    }
    let wins = objc_msgSend(app, intern_sel("windows"), 0, 0, 0, 0);
    obuntu_abi_foundation::collections::nsarray_to_vec(wins)
        .unwrap_or_default()
        .into_iter()
        .find(|&w| objc_msgSend(w, intern_sel("windowNumber"), 0, 0, 0, 0) as isize == n)
        .map(|w| w as usize)
        .unwrap_or(0)
}

/// Desktop input timing from the GNOME settings schema, read once (the values AppKit takes
/// from the user's preferences).
fn gsettings_u32(schema: &str, key: &str) -> Option<u32> {
    let out = std::process::Command::new("gsettings").args(["get", schema, key]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.trim().trim_start_matches("uint32 ").trim_start_matches("int32 ").parse().ok()
}

struct InputTiming {
    double_click: f64,
    repeat_delay: f64,
    repeat_interval: f64,
}

fn timing() -> &'static InputTiming {
    static T: OnceLock<InputTiming> = OnceLock::new();
    T.get_or_init(|| InputTiming {
        double_click: gsettings_u32("org.gnome.desktop.peripherals.mouse", "double-click")
            .map(|ms| ms as f64 / 1000.0)
            .unwrap_or(0.5),
        repeat_delay: gsettings_u32("org.gnome.desktop.peripherals.keyboard", "delay")
            .map(|ms| ms as f64 / 1000.0)
            .unwrap_or(0.5),
        repeat_interval: gsettings_u32("org.gnome.desktop.peripherals.keyboard", "repeat-interval")
            .map(|ms| ms as f64 / 1000.0)
            .unwrap_or(0.033),
    })
}

/// Seconds within which a second click counts as a double click.
pub fn double_click_interval() -> f64 {
    timing().double_click
}

extern "C" fn ev_double_click_interval(_: *mut c_void, _: *const c_char) -> f64 {
    timing().double_click
}
extern "C" fn ev_key_repeat_delay(_: *mut c_void, _: *const c_char) -> f64 {
    timing().repeat_delay
}
extern "C" fn ev_key_repeat_interval(_: *mut c_void, _: *const c_char) -> f64 {
    timing().repeat_interval
}

// --- Instance accessors that are not plain properties ---

extern "C" fn ev_location_in_window(ev: *mut c_void, _: *const c_char) -> CGPoint {
    CGPoint { x: f64::from_bits(load(ev, "locationX")), y: f64::from_bits(load(ev, "locationY")) }
}

extern "C" fn ev_context(_: *mut c_void, _: *const c_char) -> *mut c_void {
    std::ptr::null_mut()
}

extern "C" fn ev_characters(ev: *mut c_void, _: *const c_char) -> *mut c_void {
    let s = load(ev, "characters") as *mut c_void;
    if s.is_null() {
        obuntu_abi_foundation::strings::nsstring_from_str("")
    } else {
        s
    }
}

extern "C" fn ev_characters_ignoring(ev: *mut c_void, _: *const c_char) -> *mut c_void {
    let s = load(ev, "charactersIgnoringModifiers") as *mut c_void;
    if s.is_null() {
        ev_characters(ev, std::ptr::null())
    } else {
        s
    }
}

// --- Local monitors ---

struct Monitor {
    token: usize,
    mask: u64,
    handler: usize,
}

fn monitors() -> &'static Mutex<Vec<Monitor>> {
    static M: OnceLock<Mutex<Vec<Monitor>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(Vec::new()))
}

fn monitor_token_class() -> *const ObjcClass {
    static C: OnceLock<usize> = OnceLock::new();
    *C.get_or_init(|| {
        crate::extra_classes::reg_class("_NSLocalEventObserver", objc_getClass(c"NSObject".as_ptr())) as usize
    }) as *const ObjcClass
}

extern "C" fn ev_add_local_monitor(_: *mut c_void, _: *const c_char, mask: u64, handler: *mut c_void) -> *mut c_void {
    if handler.is_null() {
        return std::ptr::null_mut();
    }
    let token = obuntu_abi_objc::runtime::objc_alloc_init(monitor_token_class());
    let handler = block_copy(handler) as usize;
    monitors().lock().unwrap().push(Monitor { token: token as usize, mask, handler });
    objc_autorelease(token)
}

/// Global monitors observe events delivered to other applications. A Wayland compositor
/// never shares another client's input, so the handler is retained but never called.
extern "C" fn ev_add_global_monitor(_: *mut c_void, _: *const c_char, _mask: u64, handler: *mut c_void) -> *mut c_void {
    if handler.is_null() {
        return std::ptr::null_mut();
    }
    let token = obuntu_abi_objc::runtime::objc_alloc_init(monitor_token_class());
    monitors().lock().unwrap().push(Monitor { token: token as usize, mask: 0, handler: block_copy(handler) as usize });
    objc_autorelease(token)
}

extern "C" fn ev_remove_monitor(_: *mut c_void, _: *const c_char, token: *mut c_void) {
    let removed: Vec<Monitor> = {
        let mut m = monitors().lock().unwrap();
        let (gone, keep): (Vec<Monitor>, Vec<Monitor>) = m.drain(..).partition(|x| x.token == token as usize);
        *m = keep;
        gone
    };
    for m in removed {
        block_release(m.handler as *mut c_void);
    }
}

/// Runs local monitors on `ev`; returns the event to dispatch (nil if a monitor consumed it).
pub fn run_local_monitors(mut ev: *mut c_void) -> *mut c_void {
    let ty = event_type(ev);
    let bit = if ty < 64 { 1u64 << ty } else { 0 };
    let handlers: Vec<usize> = monitors().lock().unwrap().iter().filter(|m| m.mask & bit != 0).map(|m| m.handler).collect();
    for h in handlers {
        if ev.is_null() {
            break;
        }
        let invoke = unsafe { *((h as *const usize).add(2)) };
        ev = obuntu_abi_darwin::guest_call::call_c(invoke, &[h as u64, ev as u64]) as *mut c_void;
    }
    ev
}

// --- Application event queue ---

/// `-[NSApplication postEvent:atStart:]`.
pub extern "C" fn app_post_event(_: *mut c_void, _: *const c_char, ev: *mut c_void, at_start: bool) {
    if ev.is_null() {
        return;
    }
    objc_retain(ev);
    let mut q = queue().lock().unwrap();
    // A motion event replaces the same kind of motion still waiting at the end of the
    // queue, taking over its movement, as on a Mac.
    let ty = event_type(ev);
    if !at_start && MOUSE_COALESCING.load(Ordering::Relaxed) && matches!(ty, 5 | 6 | 7 | 27) {
        if let Some(&last) = q.back() {
            let l = last as *mut c_void;
            if event_type(l) == ty && load(l, "window") == load(ev, "window") && load(l, "modifierFlags") == load(ev, "modifierFlags") {
                for k in ["deltaX", "deltaY"] {
                    let sum = f64::from_bits(load(l, k)) + f64::from_bits(load(ev, k));
                    store(ev, k, Kind::Real, sum.to_bits());
                }
                q.pop_back();
                objc_release(l);
            }
        }
    }
    if at_start {
        q.push_front(ev as usize);
    } else {
        q.push_back(ev as usize);
    }
    drop(q);
    let rl = obuntu_abi_darwin::runloop::cf_runloop_get_main();
    obuntu_abi_darwin::runloop::cf_runloop_wake_up(rl);
}

/// `-[NSApplication discardEventsMatchingMask:beforeEvent:]`.
pub extern "C" fn app_discard_events(_: *mut c_void, _: *const c_char, mask: u64, before: *mut c_void) {
    let gone: Vec<usize> = {
        let mut q = queue().lock().unwrap();
        let mut keep = VecDeque::new();
        let mut gone = Vec::new();
        let mut reached = before.is_null();
        for e in q.drain(..) {
            if e == before as usize {
                reached = true;
            }
            let ty = event_type(e as *mut c_void);
            if !reached && ty < 64 && mask & (1u64 << ty) != 0 {
                gone.push(e);
            } else {
                keep.push_back(e);
            }
        }
        *q = keep;
        gone
    };
    for e in gone {
        objc_release(e as *mut c_void);
    }
}

static MOUSE_COALESCING: AtomicBool = AtomicBool::new(true);
/// The event last taken from the queue or sent, `-[NSApplication currentEvent]`.
static CURRENT_EVENT: AtomicUsize = AtomicUsize::new(0);

fn set_current_event(ev: *mut c_void) {
    objc_retain(ev);
    let old = CURRENT_EVENT.swap(ev as usize, Ordering::AcqRel);
    if old != 0 {
        objc_release(old as *mut c_void);
    }
}

pub extern "C" fn app_current_event(_: *mut c_void, _: *const c_char) -> *mut c_void {
    CURRENT_EVENT.load(Ordering::Acquire) as *mut c_void
}

extern "C" fn ev_set_mouse_coalescing(_: *mut c_void, _: *const c_char, on: bool) {
    MOUSE_COALESCING.store(on, Ordering::Relaxed);
}

extern "C" fn ev_mouse_coalescing(_: *mut c_void, _: *const c_char) -> bool {
    MOUSE_COALESCING.load(Ordering::Relaxed)
}

/// Takes (or peeks at) the first queued event matching `mask`, autoreleased.
pub fn take_queued_event(mask: u64, dequeue: bool) -> *mut c_void {
    let mut q = queue().lock().unwrap();
    let idx = q.iter().position(|&e| {
        let ty = event_type(e as *mut c_void);
        ty < 64 && mask & (1u64 << ty) != 0
    });
    let Some(i) = idx else { return std::ptr::null_mut() };
    let e = if dequeue { q.remove(i).unwrap_or(0) } else { objc_retain(q[i] as *mut c_void) as usize };
    drop(q);
    if dequeue {
        set_current_event(e as *mut c_void);
    }
    objc_autorelease(e as *mut c_void)
}

pub fn has_queued_events() -> bool {
    !queue().lock().unwrap().is_empty()
}

/// `-[NSApplication sendEvent:]`: local monitors, then the event's window.
pub extern "C" fn app_send_event(_app: *mut c_void, _: *const c_char, ev: *mut c_void) {
    if ev.is_null() {
        return;
    }
    set_current_event(ev);
    let ev = run_local_monitors(ev);
    if ev.is_null() || event_type(ev) == NS_EVENT_TYPE_APPLICATION_DEFINED {
        return;
    }
    let mut win = objc_msgSend(ev, intern_sel("window"), 0, 0, 0, 0);
    if win.is_null() {
        let app = crate::app::shared_application();
        win = objc_msgSend(app, intern_sel("keyWindow"), 0, 0, 0, 0);
    }
    if win.is_null() {
        return;
    }
    let sel = intern_sel("sendEvent:");
    let cls = object_getClass(win as *const c_void);
    if !cls.is_null() && class_respondsToSelector(cls, sel) {
        objc_msgSend(win, sel, ev as usize, 0, 0, 0);
    }
}

pub fn register(event: *mut ObjcClass) {
    add_class_method(
        event,
        "otherEventWithType:location:modifierFlags:timestamp:windowNumber:context:subtype:data1:data2:",
        ev_other_event as *const c_void,
    );
    add_class_method(event, "doubleClickInterval", ev_double_click_interval as *const c_void);
    add_class_method(event, "keyRepeatDelay", ev_key_repeat_delay as *const c_void);
    add_class_method(event, "keyRepeatInterval", ev_key_repeat_interval as *const c_void);
    add_class_method(event, "addLocalMonitorForEventsMatchingMask:handler:", ev_add_local_monitor as *const c_void);
    add_class_method(event, "addGlobalMonitorForEventsMatchingMask:handler:", ev_add_global_monitor as *const c_void);
    add_class_method(event, "removeMonitor:", ev_remove_monitor as *const c_void);
    add_class_method(event, "setMouseCoalescingEnabled:", ev_set_mouse_coalescing as *const c_void);
    add_class_method(event, "isMouseCoalescingEnabled", ev_mouse_coalescing as *const c_void);
    properties(
        event,
        Kind::Int,
        &[
            "type",
            "modifierFlags",
            "windowNumber",
            "subtype",
            "data1",
            "data2",
            "keyCode",
            "clickCount",
            "buttonNumber",
            "phase",
            "momentumPhase",
            "eventNumber",
            "hasPreciseScrollingDeltas",
        ],
    );
    property(event, "isARepeat", Kind::Int, Some("isARepeat"), 0);
    property(event, "window", Kind::Assign, None, 0);
    properties(event, Kind::Real, &["timestamp", "deltaX", "deltaY", "deltaZ", "scrollingDeltaX", "scrollingDeltaY"]);
    property(event, "pressure", Kind::Real, None, 1.0f64.to_bits());
    add_method(event, "locationInWindow", ev_location_in_window as *const c_void);
    add_method(event, "context", ev_context as *const c_void);
    add_method(event, "characters", ev_characters as *const c_void);
    add_method(event, "charactersIgnoringModifiers", ev_characters_ignoring as *const c_void);
}
