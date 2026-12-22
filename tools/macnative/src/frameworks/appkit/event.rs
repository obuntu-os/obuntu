//! NSEvent, the application event queue, and local event monitors.
//! Locations stored on an event are window coordinates (origin bottom left, points).

use super::keys;
use super::support::*;
use crate::frameworks::objc;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::Mutex;

pub const LEFT_DOWN: u64 = 1;
pub const LEFT_UP: u64 = 2;
pub const RIGHT_DOWN: u64 = 3;
pub const RIGHT_UP: u64 = 4;
pub const MOUSE_MOVED: u64 = 5;
pub const LEFT_DRAGGED: u64 = 6;
pub const RIGHT_DRAGGED: u64 = 7;
pub const MOUSE_ENTERED: u64 = 8;
pub const MOUSE_EXITED: u64 = 9;
pub const KEY_DOWN: u64 = 10;
pub const KEY_UP: u64 = 11;
pub const FLAGS_CHANGED: u64 = 12;
pub const APP_KIT_DEFINED: u64 = 13;
pub const SYSTEM_DEFINED: u64 = 14;
pub const APPLICATION_DEFINED: u64 = 15;
pub const PERIODIC: u64 = 16;
pub const CURSOR_UPDATE: u64 = 17;
pub const SCROLL: u64 = 22;
pub const OTHER_DOWN: u64 = 25;
pub const OTHER_UP: u64 = 26;
pub const OTHER_DRAGGED: u64 = 27;
pub const GESTURE: u64 = 29;
pub const MAGNIFY: u64 = 30;

#[derive(Clone, Default)]
pub struct Ev {
    pub ty: u64,
    pub subtype: i64,
    pub x: f64,
    pub y: f64,
    pub mods: u64,
    pub time: f64,
    pub window: u64,
    pub window_number: i64,
    pub click: i64,
    pub button: i64,
    pub pressure: f64,
    pub dx: f64,
    pub dy: f64,
    pub dz: f64,
    pub scroll_x: f64,
    pub scroll_y: f64,
    pub precise: bool,
    pub key: u16,
    pub chars: String,
    pub chars_ign: String,
    pub repeat: bool,
    pub phase: u64,
    pub momentum: u64,
    pub number: i64,
    pub data1: i64,
    pub data2: i64,
    pub context: u64,
    pub tracking_area: u64,
    pub user_data: u64,
    pub magnification: f64,
}

static NEXT_NUM: AtomicI64 = AtomicI64::new(1);
/// Screen mouse location (AppKit screen coordinates, origin bottom left).
static MOUSE: Mutex<(f64, f64)> = Mutex::new((0.0, 0.0));
static BUTTONS: AtomicU64 = AtomicU64::new(0);
static MODS: AtomicU64 = AtomicU64::new(0);

pub fn get(obj: u64) -> Option<Ev> {
    st_get::<Ev>(obj).cloned()
}

/// New autoreleased NSEvent.
pub fn make(mut ev: Ev) -> u64 {
    if ev.time == 0.0 {
        ev.time = now();
    }
    if ev.number == 0 {
        ev.number = NEXT_NUM.fetch_add(1, Ordering::Relaxed);
    }
    let obj = unsafe { objc::msg_send(class("NSEvent"), "alloc", &[]) };
    if let Some(s) = st::<Ev>(obj) {
        *s = ev;
    }
    objc::push_autorelease(obj);
    obj
}

pub fn make_mouse(ty: u64, x: f64, y: f64, window: u64, window_number: i64, mods: u64, click: i64) -> u64 {
    let button = match ty {
        RIGHT_DOWN | RIGHT_UP | RIGHT_DRAGGED => 1,
        OTHER_DOWN | OTHER_UP | OTHER_DRAGGED => 2,
        _ => 0,
    };
    make(Ev { ty, x, y, window, window_number, mods, click, button, pressure: if matches!(ty, LEFT_DOWN | LEFT_DRAGGED) { 1.0 } else { 0.0 }, ..Default::default() })
}

pub fn make_key(ty: u64, key: u16, chars: &str, mods: u64, window: u64, window_number: i64, repeat: bool) -> u64 {
    let ign = if chars.chars().count() == 1 && mods & (keys::SHIFT) == 0 { chars.to_string() } else { keys::chars_for_mac(key, false).to_string() };
    let ign = if ign.is_empty() { chars.to_string() } else { ign };
    make(Ev { ty, key, chars: chars.into(), chars_ign: ign, mods, window, window_number, repeat, ..Default::default() })
}

// ---------------------------------------------------------------------------
// Queue

struct Queued(u64);
unsafe impl Send for Queued {}
static QUEUE: Mutex<VecDeque<Queued>> = Mutex::new(VecDeque::new());

/// Append a retained event to the application queue and wake the main run loop.
pub fn post(ev: u64, at_start: bool) {
    if ev == 0 {
        return;
    }
    retain_obj(ev);
    {
        let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        if at_start { q.push_front(Queued(ev)) } else { q.push_back(Queued(ev)) }
    }
    super::app::wake();
}

pub fn queue_len() -> usize {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).len()
}

pub fn mask_bit(ty: u64) -> u64 {
    if ty >= 64 { 0 } else { 1u64 << ty }
}

/// Remove and return (owned, +1) the first event matching `mask`.
pub fn take(mask: u64) -> u64 {
    let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    let idx = q.iter().position(|e| {
        let ty = get(e.0).map(|v| v.ty).unwrap_or(0);
        mask == u64::MAX || mask & mask_bit(ty) != 0
    });
    idx.and_then(|i| q.remove(i)).map(|e| e.0).unwrap_or(0)
}

pub fn peek(mask: u64) -> u64 {
    let q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    q.iter().find(|e| {
        let ty = get(e.0).map(|v| v.ty).unwrap_or(0);
        mask == u64::MAX || mask & mask_bit(ty) != 0
    }).map(|e| e.0).unwrap_or(0)
}

pub fn discard(mask: u64) {
    let drained: Vec<u64> = {
        let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        let mut keep = VecDeque::new();
        let mut out = Vec::new();
        while let Some(e) = q.pop_front() {
            let ty = get(e.0).map(|v| v.ty).unwrap_or(0);
            if mask & mask_bit(ty) != 0 { out.push(e.0) } else { keep.push_back(e) }
        }
        *q = keep;
        out
    };
    for e in drained {
        release_obj(e);
    }
}

// ---------------------------------------------------------------------------
// Global input state (updated by the backend)

pub fn set_mouse_screen(x: f64, y: f64) {
    *MOUSE.lock().unwrap_or_else(|e| e.into_inner()) = (x, y);
}
pub fn mouse_screen() -> NSPoint {
    let g = MOUSE.lock().unwrap_or_else(|e| e.into_inner());
    point(g.0, g.1)
}
pub fn set_buttons(b: u64) {
    BUTTONS.store(b, Ordering::Relaxed);
}
pub fn buttons() -> u64 {
    BUTTONS.load(Ordering::Relaxed)
}
pub fn set_mods(m: u64) {
    MODS.store(m, Ordering::Relaxed);
}
pub fn mods() -> u64 {
    MODS.load(Ordering::Relaxed)
}
pub fn double_click_interval() -> f64 {
    0.5
}

// ---------------------------------------------------------------------------
// Local monitors: blocks that see (and may replace or swallow) each event.

struct Monitor {
    token: u64,
    mask: u64,
    block: u64,
    local: bool,
}
unsafe impl Send for Monitor {}
static MONITORS: Mutex<Vec<Monitor>> = Mutex::new(Vec::new());

fn call_block(block: u64, arg: u64) -> u64 {
    if block == 0 {
        return arg;
    }
    let invoke = crate::frameworks::blocks::invoke_ptr(block as *const u8);
    if invoke == 0 {
        return arg;
    }
    let f: extern "C" fn(u64, u64) -> u64 = unsafe { std::mem::transmute(invoke) };
    f(block, arg)
}

/// Run local monitors over `ev`. Returns the event to dispatch (0 = swallowed).
pub fn run_monitors(ev: u64) -> u64 {
    let Some(e) = get(ev) else { return ev };
    let list: Vec<(u64, bool)> = MONITORS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|m| m.mask & mask_bit(e.ty) != 0)
        .map(|m| (m.block, m.local))
        .collect();
    let mut cur = ev;
    for (block, local) in list {
        if cur == 0 {
            break;
        }
        if local {
            cur = call_block(block, cur);
        } else {
            call_block(block, cur);
        }
    }
    cur
}

fn copy_block(b: u64) -> u64 {
    if b == 0 {
        return 0;
    }
    crate::frameworks::blocks::copy(b as *const u8) as u64
}

// ---------------------------------------------------------------------------
// Class

pub fn register() {
    let _ = root("NSEvent")
        .meta("mouseEventWithType:location:modifierFlags:timestamp:windowNumber:context:eventNumber:clickCount:pressure:", c_mouse as *const (), "@@:Q{CGPoint=dd}Qdq@qqf")
        .meta("keyEventWithType:location:modifierFlags:timestamp:windowNumber:context:characters:charactersIgnoringModifiers:isARepeat:keyCode:", c_key as *const (), "@@:Q{CGPoint=dd}Qdq@@@BS")
        .meta("otherEventWithType:location:modifierFlags:timestamp:windowNumber:context:subtype:data1:data2:", c_other as *const (), "@@:Q{CGPoint=dd}Qdq@sqq")
        .meta("enterExitEventWithType:location:modifierFlags:timestamp:windowNumber:context:eventNumber:trackingNumber:userData:", c_enter as *const (), "@@:Q{CGPoint=dd}Qdq@qq^v")
        .meta("eventWithCGEvent:", c_cgevent as *const (), "@@:^v")
        .meta("eventWithEventRef:", ret_zero1 as *const (), "@@:^v")
        .meta("mouseLocation", c_mouse_loc as *const (), "{CGPoint=dd}@:")
        .meta("pressedMouseButtons", c_buttons as *const (), "Q@:")
        .meta("modifierFlags", c_mods as *const (), "Q@:")
        .meta("doubleClickInterval", c_dbl as *const (), "d@:")
        .meta("keyRepeatDelay", c_repeat_delay as *const (), "d@:")
        .meta("keyRepeatInterval", c_repeat_int as *const (), "d@:")
        .meta("isSwipeTrackingFromScrollEventsEnabled", ret_no as *const (), "B@:")
        .meta("isMouseCoalescingEnabled", ret_yes as *const (), "B@:")
        .meta("setMouseCoalescingEnabled:", nop1 as *const (), "v@:B")
        .meta("startPeriodicEventsAfterDelay:withPeriod:", nop as *const (), "v@:dd")
        .meta("stopPeriodicEvents", nop as *const (), "v@:")
        .meta("addLocalMonitorForEventsMatchingMask:handler:", c_add_local as *const (), "@@:Q@?")
        .meta("addGlobalMonitorForEventsMatchingMask:handler:", c_add_global as *const (), "@@:Q@?")
        .meta("removeMonitor:", c_remove_monitor as *const (), "v@:@")
        .meta("foreverDuration", c_forever as *const (), "d@:")
        .inst("type", e_type as *const (), "Q@:")
        .inst("subtype", e_subtype as *const (), "s@:")
        .inst("modifierFlags", e_mods as *const (), "Q@:")
        .inst("locationInWindow", e_loc as *const (), "{CGPoint=dd}@:")
        .inst("timestamp", e_time as *const (), "d@:")
        .inst("window", e_window as *const (), "@@:")
        .inst("windowNumber", e_window_number as *const (), "q@:")
        .inst("context", e_context as *const (), "@@:")
        .inst("clickCount", e_click as *const (), "q@:")
        .inst("buttonNumber", e_button as *const (), "q@:")
        .inst("eventNumber", e_number as *const (), "q@:")
        .inst("pressure", e_pressure as *const (), "f@:")
        .inst("stage", e_stage as *const (), "q@:")
        .inst("stageTransition", ret_zero_f as *const (), "d@:")
        .inst("deltaX", e_dx as *const (), "d@:")
        .inst("deltaY", e_dy as *const (), "d@:")
        .inst("deltaZ", e_dz as *const (), "d@:")
        .inst("scrollingDeltaX", e_sdx as *const (), "d@:")
        .inst("scrollingDeltaY", e_sdy as *const (), "d@:")
        .inst("hasPreciseScrollingDeltas", e_precise as *const (), "B@:")
        .inst("isDirectionInvertedFromDevice", ret_no as *const (), "B@:")
        .inst("phase", e_phase as *const (), "Q@:")
        .inst("momentumPhase", e_momentum as *const (), "Q@:")
        .inst("magnification", e_magnification as *const (), "d@:")
        .inst("rotation", ret_zero_f as *const (), "f@:")
        .inst("keyCode", e_key as *const (), "S@:")
        .inst("characters", e_chars as *const (), "@@:")
        .inst("charactersIgnoringModifiers", e_chars_ign as *const (), "@@:")
        .inst("charactersByApplyingModifiers:", e_chars_apply as *const (), "@@:Q")
        .inst("isARepeat", e_repeat as *const (), "B@:")
        .inst("specialKey", e_special as *const (), "q@:")
        .inst("data1", e_data1 as *const (), "q@:")
        .inst("data2", e_data2 as *const (), "q@:")
        .inst("trackingNumber", e_data1 as *const (), "q@:")
        .inst("trackingArea", e_tracking as *const (), "@@:")
        .inst("userData", e_user as *const (), "^v@:")
        .inst("CGEvent", e_cgevent as *const (), "^v@:")
        .inst("eventRef", ret_zero as *const (), "^v@:")
        .inst("associatedEventsMask", ret_zero as *const (), "Q@:")
        .inst("allTouches", e_empty_set as *const (), "@@:")
        .inst("touchesMatchingPhase:inView:", e_empty_set2 as *const (), "@@:Q@")
        .inst("coalescedTouchesForTouch:", e_empty_arr1 as *const (), "@@:@")
        .inst("isSwipeTrackingFromScrollEventsEnabled", ret_no as *const (), "B@:")
        .inst("trackSwipeEventWithOptions:dampenAmountThresholdMin:max:usingHandler:", nop as *const (), "v@:Qdd@?")
        .inst("absoluteX", ret_zero as *const (), "q@:")
        .inst("absoluteY", ret_zero as *const (), "q@:")
        .inst("absoluteZ", ret_zero as *const (), "q@:")
        .inst("tilt", e_zero_point as *const (), "{CGPoint=dd}@:")
        .inst("pointingDeviceType", ret_zero as *const (), "Q@:")
        .inst("subtype", e_subtype as *const (), "s@:")
        .inst("description", e_desc as *const (), "@@:")
        .inst("copyWithZone:", e_copy as *const (), "@@:^v");
}

fn ev(this: u64) -> Ev {
    get(this).unwrap_or_default()
}

unsafe extern "C" fn c_mouse(_: u64, _: u64, ty: u64, loc: NSPoint, mods: u64, time: f64, wn: i64, ctx: u64, number: i64, click: i64, pressure: f32) -> u64 {
    let window = super::window::by_number(wn);
    make(Ev { ty, x: loc.x, y: loc.y, mods, time, window, window_number: wn, context: ctx, number, click, pressure: pressure as f64, button: match ty { RIGHT_DOWN | RIGHT_UP | RIGHT_DRAGGED => 1, OTHER_DOWN | OTHER_UP | OTHER_DRAGGED => 2, _ => 0 }, ..Default::default() })
}
unsafe extern "C" fn c_key(_: u64, _: u64, ty: u64, loc: NSPoint, mods: u64, time: f64, wn: i64, ctx: u64, chars: u64, ign: u64, repeat: u8, code: u16) -> u64 {
    let window = super::window::by_number(wn);
    make(Ev { ty, x: loc.x, y: loc.y, mods, time, window, window_number: wn, context: ctx, chars: text(chars), chars_ign: text(ign), repeat: repeat != 0, key: code, ..Default::default() })
}
unsafe extern "C" fn c_other(_: u64, _: u64, ty: u64, loc: NSPoint, mods: u64, time: f64, wn: i64, ctx: u64, subtype: i16, d1: i64, d2: i64) -> u64 {
    let window = super::window::by_number(wn);
    make(Ev { ty, x: loc.x, y: loc.y, mods, time, window, window_number: wn, context: ctx, subtype: subtype as i64, data1: d1, data2: d2, ..Default::default() })
}
unsafe extern "C" fn c_enter(_: u64, _: u64, ty: u64, loc: NSPoint, mods: u64, time: f64, wn: i64, ctx: u64, number: i64, tracking: i64, user: u64) -> u64 {
    let window = super::window::by_number(wn);
    make(Ev { ty, x: loc.x, y: loc.y, mods, time, window, window_number: wn, context: ctx, number, data1: tracking, user_data: user, ..Default::default() })
}
unsafe extern "C" fn c_cgevent(_: u64, _: u64, cg: u64) -> u64 {
    if cg == 0 {
        return 0;
    }
    make(Ev { ty: APP_KIT_DEFINED, ..Default::default() })
}
unsafe extern "C" fn ret_zero1(_: u64, _: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn c_mouse_loc(_: u64, _: u64) -> NSPoint { mouse_screen() }
unsafe extern "C" fn c_buttons(_: u64, _: u64) -> u64 { buttons() }
unsafe extern "C" fn c_mods(_: u64, _: u64) -> u64 { mods() }
unsafe extern "C" fn c_dbl(_: u64, _: u64) -> f64 { double_click_interval() }
unsafe extern "C" fn c_repeat_delay(_: u64, _: u64) -> f64 { 0.5 }
unsafe extern "C" fn c_repeat_int(_: u64, _: u64) -> f64 { 0.033 }
unsafe extern "C" fn c_forever(_: u64, _: u64) -> f64 { f64::MAX }
unsafe extern "C" fn c_add_local(_: u64, _: u64, mask: u64, block: u64) -> u64 { add_monitor(mask, block, true) }
unsafe extern "C" fn c_add_global(_: u64, _: u64, mask: u64, block: u64) -> u64 {
    // Global monitors see events sent to other applications; Wayland never delivers those.
    let _ = (mask, block);
    let token = unsafe { objc::msg_send(class("NSObject"), "new", &[]) };
    token
}
fn add_monitor(mask: u64, block: u64, local: bool) -> u64 {
    let token = unsafe { objc::msg_send(class("NSObject"), "new", &[]) };
    let block = copy_block(block);
    MONITORS.lock().unwrap_or_else(|e| e.into_inner()).push(Monitor { token, mask, block, local });
    token
}
unsafe extern "C" fn c_remove_monitor(_: u64, _: u64, token: u64) {
    let mut g = MONITORS.lock().unwrap_or_else(|e| e.into_inner());
    g.retain(|m| {
        if m.token == token {
            if m.block != 0 {
                crate::frameworks::blocks::release(m.block as *mut u8);
            }
            false
        } else {
            true
        }
    });
}

unsafe extern "C" fn e_type(this: u64, _: u64) -> u64 { ev(this).ty }
unsafe extern "C" fn e_subtype(this: u64, _: u64) -> i64 { ev(this).subtype }
unsafe extern "C" fn e_mods(this: u64, _: u64) -> u64 { ev(this).mods }
unsafe extern "C" fn e_loc(this: u64, _: u64) -> NSPoint {
    let e = ev(this);
    point(e.x, e.y)
}
unsafe extern "C" fn e_time(this: u64, _: u64) -> f64 { ev(this).time }
unsafe extern "C" fn e_window(this: u64, _: u64) -> u64 {
    window_of(&ev(this))
}
/// The window an event is for; 0 once it has closed. Events can be handled after their
/// window is gone, so the stored pointer is only used while that window is still listed.
pub fn window_of(e: &Ev) -> u64 {
    if e.window == 0 {
        return super::window::by_number(e.window_number);
    }
    let live = super::window::all().contains(&e.window) && (e.window_number <= 0 || super::window::number_of(e.window) == e.window_number);
    if live { e.window } else { 0 }
}
unsafe extern "C" fn e_window_number(this: u64, _: u64) -> i64 { ev(this).window_number }
unsafe extern "C" fn e_context(this: u64, _: u64) -> u64 { ev(this).context }
unsafe extern "C" fn e_click(this: u64, _: u64) -> i64 { ev(this).click }
unsafe extern "C" fn e_button(this: u64, _: u64) -> i64 { ev(this).button }
unsafe extern "C" fn e_number(this: u64, _: u64) -> i64 { ev(this).number }
unsafe extern "C" fn e_pressure(this: u64, _: u64) -> f32 { ev(this).pressure as f32 }
unsafe extern "C" fn e_stage(this: u64, _: u64) -> i64 { if ev(this).pressure > 0.0 { 1 } else { 0 } }
unsafe extern "C" fn ret_zero_f(_: u64, _: u64) -> f64 { 0.0 }
unsafe extern "C" fn e_dx(this: u64, _: u64) -> f64 { ev(this).dx }
unsafe extern "C" fn e_dy(this: u64, _: u64) -> f64 { ev(this).dy }
unsafe extern "C" fn e_dz(this: u64, _: u64) -> f64 { ev(this).dz }
unsafe extern "C" fn e_sdx(this: u64, _: u64) -> f64 { ev(this).scroll_x }
unsafe extern "C" fn e_sdy(this: u64, _: u64) -> f64 { ev(this).scroll_y }
unsafe extern "C" fn e_precise(this: u64, _: u64) -> u64 { yes(ev(this).precise) }
unsafe extern "C" fn e_phase(this: u64, _: u64) -> u64 { ev(this).phase }
unsafe extern "C" fn e_momentum(this: u64, _: u64) -> u64 { ev(this).momentum }
unsafe extern "C" fn e_magnification(this: u64, _: u64) -> f64 { ev(this).magnification }
unsafe extern "C" fn e_key(this: u64, _: u64) -> u16 { ev(this).key }
fn key_event_check(this: u64) -> bool {
    matches!(ev(this).ty, KEY_DOWN | KEY_UP)
}
unsafe extern "C" fn e_chars(this: u64, _: u64) -> u64 {
    if !key_event_check(this) {
        return 0;
    }
    ns(&ev(this).chars)
}
unsafe extern "C" fn e_chars_ign(this: u64, _: u64) -> u64 {
    if !key_event_check(this) {
        return 0;
    }
    ns(&ev(this).chars_ign)
}
unsafe extern "C" fn e_chars_apply(this: u64, _: u64, mods: u64) -> u64 {
    let e = ev(this);
    let shifted = keys::chars_for_mac(e.key, mods & keys::SHIFT != 0);
    if shifted.is_empty() { ns(&e.chars_ign) } else { ns(shifted) }
}
unsafe extern "C" fn e_repeat(this: u64, _: u64) -> u64 { yes(ev(this).repeat) }
unsafe extern "C" fn e_special(this: u64, _: u64) -> i64 {
    keys::function_chars(ev(this).key).map(|c| c as i64).unwrap_or(0)
}
unsafe extern "C" fn e_data1(this: u64, _: u64) -> i64 { ev(this).data1 }
unsafe extern "C" fn e_data2(this: u64, _: u64) -> i64 { ev(this).data2 }
unsafe extern "C" fn e_tracking(this: u64, _: u64) -> u64 { ev(this).tracking_area }
unsafe extern "C" fn e_user(this: u64, _: u64) -> u64 { ev(this).user_data }
unsafe extern "C" fn e_cgevent(this: u64, _: u64) -> u64 {
    let e = ev(this);
    let cg = crate::frameworks::coregraphics::cg::display::create_cgevent_from_appkit(
        e.ty as u32,
        e.mods,
        e.x,
        e.y,
        e.dx,
        e.dy,
        e.scroll_x,
        e.scroll_y,
        e.precise,
        e.phase,
        e.momentum,
    );
    crate::frameworks::objc::push_autorelease(cg as u64)
}
unsafe extern "C" fn e_empty_set(_: u64, _: u64) -> u64 {
    unsafe { objc::msg_send(class("NSSet"), "set", &[]) }
}
unsafe extern "C" fn e_empty_set2(_: u64, _: u64, _: u64, _: u64) -> u64 {
    unsafe { objc::msg_send(class("NSSet"), "set", &[]) }
}
unsafe extern "C" fn e_empty_arr1(_: u64, _: u64, _: u64) -> u64 { empty_array() }
unsafe extern "C" fn e_zero_point(_: u64, _: u64) -> NSPoint { point(0.0, 0.0) }
unsafe extern "C" fn e_desc(this: u64, _: u64) -> u64 {
    let e = ev(this);
    ns(&format!("NSEvent: type={} loc=({}, {}) flags=0x{:x} win={} keyCode={} chars=\"{}\"", e.ty, e.x, e.y, e.mods, e.window_number, e.key, e.chars))
}
unsafe extern "C" fn e_copy(this: u64, _: u64, _: u64) -> u64 {
    retain_obj(this);
    this
}
