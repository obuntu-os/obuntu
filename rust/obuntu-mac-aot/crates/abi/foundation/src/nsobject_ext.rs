//! `NSObject` (NSDelayedPerforming, NSThreadPerformAdditions) and description methods.
//!
//! `-performSelector:withObject:afterDelay:` schedules a one-shot timer on the calling
//! thread's run loop, like Foundation; the target and argument are retained until it fires
//! or `+cancelPreviousPerformRequestsWithTarget:` removes it. Main-thread performs go
//! by the main thread's run loop, and wait for it when asked to.

use crate::payload::{get_class, override_class_method as add_class_method, override_method as add_method};
use crate::strings::nsstring_from_str;
use obuntu_abi_darwin::runloop;
use obuntu_abi_objc::dispatch::{objc_autorelease, objc_msgSend, objc_release, objc_retain};
use obuntu_abi_objc::runtime::{class_getName, object_getClass, ObjcClass};
use std::ffi::{c_char, c_void};
use std::sync::Mutex;

struct Pending {
    target: usize,
    sel: usize,
    arg: usize,
    timer: usize,
}

static PENDING: Mutex<Vec<Pending>> = Mutex::new(Vec::new());

/// `CFRunLoopTimerContext`.
#[repr(C)]
struct TimerContext {
    version: isize,
    info: *mut c_void,
    retain: usize,
    release: usize,
    copy_description: usize,
}

extern "C" fn delayed_fire(timer: *mut c_void, _info: *mut c_void) {
    let entry = {
        let mut p = PENDING.lock().unwrap();
        p.iter().position(|e| e.timer == timer as usize).map(|i| p.remove(i))
    };
    runloop::cf_runloop_timer_invalidate(timer);
    if entry.is_some() {
        // The one use of it that was made here.
        obuntu_abi_darwin::sysctl::cf_release(timer);
    }
    if let Some(e) = entry {
        objc_msgSend(e.target as *mut c_void, e.sel as *const c_char, e.arg, 0, 0, 0);
        objc_release(e.target as *mut c_void);
        if e.arg != 0 {
            objc_release(e.arg as *mut c_void);
        }
    }
}

extern "C-unwind" fn perform_after_delay(obj: *mut c_void, s: *const c_char, sel: *const c_char, arg: *mut c_void, delay: f64) {
    perform_after_delay_modes(obj, s, sel, arg, delay, std::ptr::null());
}

/// In the modes of a list, or the default one.
extern "C-unwind" fn perform_after_delay_modes(obj: *mut c_void, _sel: *const c_char, sel: *const c_char, arg: *mut c_void, delay: f64, modes: *const c_void) {
    if sel.is_null() {
        return;
    }
    objc_retain(obj);
    if !arg.is_null() {
        objc_retain(arg);
    }
    let ctx = TimerContext { version: 0, info: std::ptr::null_mut(), retain: 0, release: 0, copy_description: 0 };
    let fire = runloop::cf_absolute_time_now() + delay.max(0.0);
    let timer = runloop::cf_runloop_timer_create(
        std::ptr::null(),
        fire,
        0.0,
        0,
        0,
        delayed_fire as *const c_void,
        &ctx as *const TimerContext as *const c_void,
    );
    PENDING.lock().unwrap().push(Pending { target: obj as usize, sel: sel as usize, arg: arg as usize, timer: timer as usize });
    for m in runloop::mode_names(modes) {
        runloop::cf_runloop_add_timer(runloop::cf_runloop_get_current(), timer, m);
    }
}

/// Sends `message` when the calling thread's run loop next turns.
pub fn perform_soon(obj: *mut c_void, message: &str) {
    perform_after_delay_modes(obj, std::ptr::null(), obuntu_abi_objc::selector::intern_sel(message), std::ptr::null_mut(), 0.0, runloop::common_modes());
}

fn cancel_where(f: impl Fn(&Pending) -> bool) {
    let removed: Vec<Pending> = {
        let mut p = PENDING.lock().unwrap();
        let (gone, keep): (Vec<Pending>, Vec<Pending>) = p.drain(..).partition(|e| f(e));
        *p = keep;
        gone
    };
    for e in removed {
        runloop::cf_runloop_timer_invalidate(e.timer as *mut c_void);
        obuntu_abi_darwin::sysctl::cf_release(e.timer as *mut c_void);
        objc_release(e.target as *mut c_void);
        if e.arg != 0 {
            objc_release(e.arg as *mut c_void);
        }
    }
}

extern "C-unwind" fn cancel_target(_cls: *const ObjcClass, _sel: *const c_char, target: *mut c_void) {
    cancel_where(|e| e.target == target as usize);
}

extern "C-unwind" fn cancel_target_sel_obj(_cls: *const ObjcClass, _sel: *const c_char, target: *mut c_void, sel: *const c_char, arg: *mut c_void) {
    let eq = |a: usize| {
        a == arg as usize
            || (a != 0 && !arg.is_null() && crate::payload::objc_objects_equal(a as *mut c_void, arg))
    };
    cancel_where(|e| e.target == target as usize && e.sel == sel as usize && eq(e.arg));
}

struct Perform {
    target: usize,
    sel: usize,
    arg: usize,
}

extern "C" fn perform(ctx: *mut c_void) {
    let p = unsafe { Box::from_raw(ctx as *mut Perform) };
    objc_msgSend(p.target as *mut c_void, p.sel as *const c_char, p.arg, 0, 0, 0);
    objc_release(p.target as *mut c_void);
    if p.arg != 0 {
        objc_release(p.arg as *mut c_void);
    }
}

extern "C-unwind" fn perform_on_main(obj: *mut c_void, s: *const c_char, sel: *const c_char, arg: *mut c_void, wait: bool) {
    perform_on_main_modes(obj, s, sel, arg, wait, runloop::common_modes());
}

extern "C-unwind" fn perform_on_main_modes(obj: *mut c_void, _: *const c_char, sel: *const c_char, arg: *mut c_void, wait: bool, modes: *const c_void) {
    use crate::support::{class, send};
    if !sel.is_null() {
        let main = send(class("NSThread"), "mainThread", &[]);
        send(obj, "performSelector:onThread:withObject:waitUntilDone:modes:", &[sel as usize, main as usize, arg as usize, wait as usize, modes as usize]);
    }
}

extern "C-unwind" fn perform_in_background(obj: *mut c_void, _sel: *const c_char, sel: *const c_char, arg: *mut c_void) {
    if sel.is_null() {
        return;
    }
    objc_retain(obj);
    if !arg.is_null() {
        objc_retain(arg);
    }
    let p = Perform { target: obj as usize, sel: sel as usize, arg: arg as usize };
    let ctx = Box::into_raw(Box::new(p)) as usize;
    let _ = obuntu_abi_darwin::gs_tls::spawn_named("NSThread", move || perform(ctx as *mut c_void));
}

fn class_name(obj: *const c_void) -> String {
    let cls = object_getClass(obj);
    if cls.is_null() {
        return "NSObject".into();
    }
    let n = class_getName(cls);
    if n.is_null() { "?".into() } else { unsafe { std::ffi::CStr::from_ptr(n) }.to_string_lossy().into_owned() }
}

extern "C-unwind" fn obj_description(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    objc_autorelease(nsstring_from_str(&format!("<{}: {:p}>", class_name(obj), obj)))
}

/// What a debugger shows is what the object says of itself, unless its class knows more.
extern "C-unwind" fn obj_debug_description(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    crate::support::send(obj, "description", &[])
}

extern "C-unwind" fn obj_class_for_coder(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    object_getClass(obj) as *mut c_void
}

extern "C-unwind" fn retain_count(o: *const c_void, _: *const c_char) -> usize {
    obuntu_abi_objc::runtime::objc_retain_count(o).max(0) as usize
}

// --- NSComparisonMethods, for scripts and predicates ---

fn order(o: *mut c_void, other: *mut c_void) -> isize {
    crate::support::send(o, "compare:", &[other as usize]) as i32 as isize
}
extern "C-unwind" fn is_equal_to(o: *mut c_void, _: *const c_char, other: *mut c_void) -> bool {
    crate::support::asks(o, "isEqual:", &[other as usize])
}
extern "C-unwind" fn is_not_equal_to(o: *mut c_void, s: *const c_char, other: *mut c_void) -> bool {
    !is_equal_to(o, s, other)
}
extern "C-unwind" fn is_less(o: *mut c_void, _: *const c_char, other: *mut c_void) -> bool {
    order(o, other) < 0
}
extern "C-unwind" fn is_less_or_equal(o: *mut c_void, _: *const c_char, other: *mut c_void) -> bool {
    order(o, other) <= 0
}
extern "C-unwind" fn is_greater(o: *mut c_void, _: *const c_char, other: *mut c_void) -> bool {
    order(o, other) > 0
}
extern "C-unwind" fn is_greater_or_equal(o: *mut c_void, _: *const c_char, other: *mut c_void) -> bool {
    order(o, other) >= 0
}

pub fn register() {
    let o = get_class("NSObject") as *mut ObjcClass;
    if o.is_null() {
        return;
    }
    add_method(o, "retainCount", retain_count as *const c_void);
    add_method(o, "isEqualTo:", is_equal_to as *const c_void);
    add_method(o, "isNotEqualTo:", is_not_equal_to as *const c_void);
    add_method(o, "isLessThan:", is_less as *const c_void);
    add_method(o, "isLessThanOrEqualTo:", is_less_or_equal as *const c_void);
    add_method(o, "isGreaterThan:", is_greater as *const c_void);
    add_method(o, "isGreaterThanOrEqualTo:", is_greater_or_equal as *const c_void);
    add_method(o, "performSelector:withObject:afterDelay:", perform_after_delay as *const c_void);
    add_method(o, "performSelector:withObject:afterDelay:inModes:", perform_after_delay_modes as *const c_void);
    add_method(o, "performSelectorOnMainThread:withObject:waitUntilDone:", perform_on_main as *const c_void);
    add_method(o, "performSelectorOnMainThread:withObject:waitUntilDone:modes:", perform_on_main_modes as *const c_void);
    add_method(o, "performSelectorInBackground:withObject:", perform_in_background as *const c_void);
    add_class_method(o, "cancelPreviousPerformRequestsWithTarget:", cancel_target as *const c_void);
    add_class_method(o, "cancelPreviousPerformRequestsWithTarget:selector:object:", cancel_target_sel_obj as *const c_void);
    add_method(o, "description", obj_description as *const c_void);
    add_method(o, "debugDescription", obj_debug_description as *const c_void);
    add_method(o, "classForCoder", obj_class_for_coder as *const c_void);
}
