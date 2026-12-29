//! Event taps, event sources, and making and posting events (`CGEvent…`).
//!
//! macOS lets any app watch its own events, and those of others only when the person allowed it.
//! Desktops here let nobody watch another app, so a tap for the session is refused as it is on
//! a Mac without that permission.

use crate::cg_extra::CGEvent;
use crate::types::CGPoint;
use obuntu_abi_darwin::counted::own;
use obuntu_abi_darwin::guest_call::call_c;
use obuntu_abi_darwin::runloop::{cf_mach_port_create, cf_mach_port_is_heard};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

type Ptr = *mut c_void;
const NONE: Ptr = std::ptr::null_mut();

fn event<'a>(e: *const c_void) -> Option<&'a mut CGEvent> {
    // SAFETY: an event of the caller's.
    unsafe { e.cast_mut().cast::<CGEvent>().as_mut() }
}

// ---------------------------------------------------------------- Taps

#[derive(Clone, Copy)]
struct Tap {
    port: usize,
    only_listens: bool,
    wanted: u64,
    callback: usize,
    info: usize,
    on: bool,
}
static TAPS: Mutex<Vec<Tap>> = Mutex::new(Vec::new());
static ANY: AtomicUsize = AtomicUsize::new(0);
fn taps<R>(f: impl FnOnce(&mut Vec<Tap>) -> R) -> R {
    let mut all = TAPS.lock().unwrap_or_else(|e| e.into_inner());
    let r = f(&mut all);
    ANY.store(all.len(), Ordering::Release);
    r
}

const AT_THE_END: u32 = 1;
const ONLY_LISTENS: u32 = 1;
extern "C" fn create_for_pid(pid: i32, place: u32, options: u32, wanted: u64, callback: usize, info: usize) -> Ptr {
    if pid != std::process::id() as i32 || callback == 0 {
        return NONE;
    }
    let port = cf_mach_port_create(std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null_mut());
    let tap = Tap { port: port as usize, only_listens: options == ONLY_LISTENS, wanted, callback, info, on: true };
    taps(|all| if place == AT_THE_END { all.push(tap) } else { all.insert(0, tap) });
    port
}
extern "C" fn create_for_session(_tap: u32, _place: u32, _options: u32, _wanted: u64, _callback: usize, _info: usize) -> Ptr {
    NONE
}
/// `ProcessSerialNumber`: two halves; this app's is told by the low one alone.
extern "C" fn create_for_psn(psn: *const [u32; 2], place: u32, options: u32, wanted: u64, callback: usize, info: usize) -> Ptr {
    if is_this_app(psn) { create_for_pid(std::process::id() as i32, place, options, wanted, callback, info) } else { NONE }
}
fn is_this_app(psn: *const [u32; 2]) -> bool {
    const CURRENT_PROCESS: u32 = 2;
    // SAFETY: the caller's structure.
    unsafe { psn.as_ref() }.is_some_and(|p| p[0] == 0 && (p[1] == CURRENT_PROCESS || p[1] == std::process::id()))
}
extern "C" fn enable(port: Ptr, on: bool) {
    taps(|all| all.iter_mut().filter(|t| t.port == port as usize).for_each(|t| t.on = on));
}
extern "C" fn is_enabled(port: Ptr) -> bool {
    taps(|all| all.iter().any(|t| t.port == port as usize && t.on))
}

/// Whether some tap wants events of a type.
pub fn is_wanted(event_type: u32) -> bool {
    ANY.load(Ordering::Acquire) != 0
        && taps(|all| {
            // One that was ended hears no more.
            all.retain(|t| cf_mach_port_is_heard(t.port as Ptr).is_some());
            all.iter().any(|t| wants(t, event_type))
        })
}
fn wants(t: &Tap, event_type: u32) -> bool {
    t.on && event_type < 64 && t.wanted & 1 << event_type != 0 && cf_mach_port_is_heard(t.port as Ptr) == Some(true)
}
/// Shows an event to the taps; the one to go on with, or null when a tap took it away.
pub fn offer(e: Ptr) -> Ptr {
    let mut now = e;
    let all = taps(|all| all.clone());
    for t in all {
        let Some(kind) = event(now).map(|e| e.event_type).filter(|&k| wants(&t, k)) else { continue };
        let answer = call_c(t.callback, &[t.port as u64, kind as u64, now as u64, t.info as u64]) as Ptr;
        if !t.only_listens {
            if answer.is_null() {
                return NONE;
            }
            now = answer;
        }
    }
    now
}

// ---------------------------------------------------------------- Posting

/// Gives this app an event; false when it is not the one with the keyboard.
pub type Poster = fn(e: Ptr, even_in_the_background: bool) -> bool;
static POSTER: Mutex<Option<Poster>> = Mutex::new(None);
pub fn set_poster(f: Poster) {
    *POSTER.lock().unwrap_or_else(|e| e.into_inner()) = Some(f);
}
fn give(e: Ptr, anyway: bool) -> bool {
    let f = *POSTER.lock().unwrap_or_else(|e| e.into_inner());
    !e.is_null() && f.is_some_and(|f| f(e, anyway))
}
const MOUSE_MOVED: u32 = 5;
const DRAGGED: [u32; 3] = [6, 7, 27];
extern "C" fn post(_tap: u32, e: Ptr) {
    let Some(it) = event(e) else { return };
    if it.event_type == MOUSE_MOVED || DRAGGED.contains(&it.event_type) {
        crate::cg_path::cg_display_move_cursor_to_point(1, it.location);
    }
    if !give(e, false) {
        eprintln!("[obuntu-mac-aot] an event for another app was not sent: apps may not type or click in others here");
    }
}
extern "C" fn post_to_pid(pid: i32, e: Ptr) {
    if pid == std::process::id() as i32 {
        give(e, true);
    }
}
extern "C" fn post_to_psn(psn: *const [u32; 2], e: Ptr) {
    if is_this_app(psn) {
        give(e, true);
    }
}
/// Whether this app may type and click in others.
extern "C" fn may_post() -> bool {
    false
}

// ---------------------------------------------------------------- Making events

const FIELD_CLICKS: u32 = 1;
const FIELD_BUTTON: u32 = 3;
extern "C" fn mouse_event(_source: *const c_void, kind: u32, at: CGPoint, button: u32) -> Ptr {
    let button = match kind {
        1 | 2 | 6 => 0,
        3 | 4 | 7 => 1,
        _ => button as i64,
    };
    let clicks = matches!(kind, 1..=4 | 25 | 26) as i64;
    own(CGEvent {
        event_type: kind,
        flags: crate::input_state::flags(),
        location: at,
        int_fields: HashMap::from([(FIELD_BUTTON, button), (FIELD_CLICKS, clicks)]),
        ..Default::default()
    })
}
extern "C" fn set_type(e: Ptr, kind: u32) {
    if let Some(e) = event(e) {
        e.event_type = kind;
    }
}
extern "C" fn real_field(e: *const c_void, field: u32) -> f64 {
    event(e).map_or(0.0, |e| e.real_fields.get(&field).copied().unwrap_or_else(|| e.int_fields.get(&field).copied().unwrap_or(0) as f64))
}
extern "C" fn set_real_field(e: Ptr, field: u32, v: f64) {
    if let Some(e) = event(e) {
        e.int_fields.insert(field, v as i64);
        e.real_fields.insert(field, v);
    }
}
extern "C" fn set_int_field(e: Ptr, field: u32, v: i64) {
    if let Some(e) = event(e) {
        e.real_fields.remove(&field);
        e.int_fields.insert(field, v);
    }
}
extern "C" fn timestamp(e: *const c_void) -> u64 {
    event(e).map_or(0, |e| e.timestamp)
}

// ---------------------------------------------------------------- Sources

/// Where events are said to come from.
#[derive(Debug, Clone)]
pub struct Source {
    state: i32,
    user_data: i64,
    keyboard: u32,
    pixels_per_line: f64,
    quiet_for: f64,
    /// What the person can still do while posted events are quieting them, in both states.
    filters: [u32; 2],
}
const PERMIT_ALL: u32 = 7;
extern "C" fn source_create(state: i32) -> Ptr {
    // Private, for the session, and of the hardware.
    if !(-1..=1).contains(&state) {
        return NONE;
    }
    const ANSI_KEYBOARD: u32 = 40;
    own(Source { state, user_data: 0, keyboard: ANSI_KEYBOARD, pixels_per_line: 10.0, quiet_for: 0.25, filters: [PERMIT_ALL; 2] })
}
fn source<'a>(s: *const c_void) -> Option<&'a mut Source> {
    // SAFETY: a source of the caller's.
    unsafe { s.cast_mut().cast::<Source>().as_mut() }
}
extern "C" fn source_state(s: *const c_void) -> i32 {
    source(s).map_or(0, |s| s.state)
}
extern "C" fn source_data(s: *const c_void) -> i64 {
    source(s).map_or(0, |s| s.user_data)
}
extern "C" fn source_set_data(s: Ptr, v: i64) {
    if let Some(s) = source(s) {
        s.user_data = v;
    }
}
extern "C" fn source_keyboard(s: *const c_void) -> u32 {
    source(s).map_or(0, |s| s.keyboard)
}
extern "C" fn source_set_keyboard(s: Ptr, v: u32) {
    if let Some(s) = source(s) {
        s.keyboard = v;
    }
}
extern "C" fn source_pixels(s: *const c_void) -> f64 {
    source(s).map_or(0.0, |s| s.pixels_per_line)
}
extern "C" fn source_set_pixels(s: Ptr, v: f64) {
    if let Some(s) = source(s) {
        s.pixels_per_line = v;
    }
}
extern "C" fn source_quiet(s: *const c_void) -> f64 {
    source(s).map_or(0.0, |s| s.quiet_for)
}
extern "C" fn source_set_quiet(s: Ptr, v: f64) {
    if let Some(s) = source(s) {
        s.quiet_for = v;
    }
}
extern "C" fn source_filter(s: *const c_void, state: u32) -> u32 {
    source(s).and_then(|s| s.filters.get(state as usize).copied()).unwrap_or(0)
}
extern "C" fn source_set_filter(s: Ptr, filter: u32, state: u32) {
    if let Some(f) = source(s).and_then(|s| s.filters.get_mut(state as usize)) {
        *f = filter;
    }
}
extern "C" fn source_type() -> usize {
    crate::counting::EVENT_SOURCE
}

pub fn symbols(syms: &mut HashMap<&'static str, usize>) {
    type P = *const c_void;
    let all: [(&'static str, P); 31] = [
        ("_CGEventTapCreate", create_for_session as P),
        ("_CGEventTapCreateForPid", create_for_pid as P),
        ("_CGEventTapCreateForPSN", create_for_psn as P),
        ("_CGEventTapEnable", enable as P),
        ("_CGEventTapIsEnabled", is_enabled as P),
        ("_CGEventPost", post as P),
        ("_CGEventPostToPid", post_to_pid as P),
        ("_CGEventPostToPSN", post_to_psn as P),
        ("_CGPreflightPostEventAccess", may_post as P),
        ("_CGRequestPostEventAccess", may_post as P),
        ("_CGEventCreateMouseEvent", mouse_event as P),
        ("_CGEventSetType", set_type as P),
        ("_CGEventGetTimestamp", timestamp as P),
        ("_CGEventGetDoubleValueField", real_field as P),
        ("_CGEventSetDoubleValueField", set_real_field as P),
        ("_CGEventSetIntegerValueField", set_int_field as P),
        ("_CGEventSourceCreate", source_create as P),
        ("_CGEventSourceGetTypeID", source_type as P),
        ("_CGEventSourceGetSourceStateID", source_state as P),
        ("_CGEventSourceGetUserData", source_data as P),
        ("_CGEventSourceSetUserData", source_set_data as P),
        ("_CGEventSourceGetKeyboardType", source_keyboard as P),
        ("_CGEventSourceSetKeyboardType", source_set_keyboard as P),
        ("_CGEventSourceGetPixelsPerLine", source_pixels as P),
        ("_CGEventSourceSetPixelsPerLine", source_set_pixels as P),
        ("_CGEventSourceGetLocalEventsSuppressionInterval", source_quiet as P),
        ("_CGEventSourceSetLocalEventsSuppressionInterval", source_set_quiet as P),
        ("_CGEventSourceGetLocalEventsFilterDuringSuppressionState", source_filter as P),
        ("_CGEventSourceSetLocalEventsFilterDuringSuppressionState", source_set_filter as P),
        ("_CGEventSourceCounterForEventType", crate::input_state::source_counter as P),
        ("_CGEventCreateSourceFromEvent", source_of as P),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}
extern "C" fn source_of(e: *const c_void) -> Ptr {
    const FROM_HARDWARE: i32 = 1;
    if e.is_null() { NONE } else { source_create(FROM_HARDWARE) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_darwin::runloop::*;

    #[test]
    fn an_app_can_watch_and_change_its_own_events_only() {
        const LEFT_DOWN: u32 = 1;
        const TAKE_AWAY: f64 = 99.0;
        extern "C" fn seen(_: Ptr, kind: u32, e: Ptr, n: *mut u32) -> Ptr {
            unsafe { *n += kind };
            let it = event(e).unwrap();
            if it.location.x == TAKE_AWAY { NONE } else { it.location.y += 1.0; e }
        }
        let mut n = 0u32;
        let (code, info) = (seen as *const () as usize, (&raw mut n) as usize);
        assert!(create_for_session(1, 0, 0, u64::MAX, code, info).is_null());
        assert!(create_for_pid(1, 0, 0, u64::MAX, code, info).is_null());
        let port = create_for_pid(std::process::id() as i32, 0, 0, 1 << LEFT_DOWN, code, info);
        let down = mouse_event(std::ptr::null(), LEFT_DOWN, CGPoint { x: 3.0, y: 4.0 }, 0);
        assert!(!is_wanted(LEFT_DOWN), "nobody listens to its port yet");
        let source = cf_mach_port_create_runloop_source(std::ptr::null(), port, 0);
        assert!(is_wanted(LEFT_DOWN) && !is_wanted(MOUSE_MOVED));
        assert_eq!((offer(down), n, event(down).unwrap().location.y), (down, 1, 5.0));
        event(down).unwrap().location.x = TAKE_AWAY;
        assert!(offer(down).is_null());
        enable(port, false);
        assert!(!is_wanted(LEFT_DOWN) && !is_enabled(port));
        enable(port, true);
        cf_mach_port_invalidate(port);
        assert!(!is_wanted(LEFT_DOWN));
        [source, down].into_iter().for_each(|o| obuntu_abi_darwin::sysctl::cf_release(o));
    }

    #[test]
    fn fields_keep_fractions() {
        let e = mouse_event(std::ptr::null(), 3, CGPoint::default(), 0);
        set_real_field(e, 93, 1.25);
        assert_eq!((real_field(e, 93), crate::cg_extra::cg_event_get_integer_value_field(e, 93), real_field(e, FIELD_BUTTON)), (1.25, 1, 1.0));
        obuntu_abi_darwin::sysctl::cf_release(e);
    }
}
