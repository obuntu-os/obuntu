//! `NSObject` (NSDelayedPerforming, NSThreadPerformAdditions) and description methods.
//!
//! `-performSelector:withObject:afterDelay:` schedules a one-shot timer on the calling
//! thread's run loop, like Foundation; the target and argument are retained until it fires
//! or `+cancelPreviousPerformRequestsWithTarget:` removes it. Main-thread performs go
//! through the main queue (serviced by the main run loop), synchronously when asked to wait.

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
    if let Some(e) = entry {
        objc_msgSend(e.target as *mut c_void, e.sel as *const c_char, e.arg, 0, 0, 0);
        objc_release(e.target as *mut c_void);
        if e.arg != 0 {
            objc_release(e.arg as *mut c_void);
        }
    }
}

extern "C" fn perform_after_delay(obj: *mut c_void, _sel: *const c_char, sel: *const c_char, arg: *mut c_void, delay: f64) {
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
    runloop::cf_runloop_add_timer(runloop::cf_runloop_get_current(), timer, std::ptr::null());
}

/// Sends `message` when the calling thread's run loop next turns.
pub(crate) fn perform_soon(obj: *mut c_void, message: &str) {
    perform_after_delay(obj, std::ptr::null(), obuntu_abi_objc::selector::intern_sel(message), std::ptr::null_mut(), 0.0);
}

extern "C" fn perform_after_delay_modes(obj: *mut c_void, s: *const c_char, sel: *const c_char, arg: *mut c_void, delay: f64, _modes: *const c_void) {
    perform_after_delay(obj, s, sel, arg, delay);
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
        objc_release(e.target as *mut c_void);
        if e.arg != 0 {
            objc_release(e.arg as *mut c_void);
        }
    }
}

extern "C" fn cancel_target(_cls: *const ObjcClass, _sel: *const c_char, target: *mut c_void) {
    cancel_where(|e| e.target == target as usize);
}

extern "C" fn cancel_target_sel_obj(_cls: *const ObjcClass, _sel: *const c_char, target: *mut c_void, sel: *const c_char, arg: *mut c_void) {
    let eq = |a: usize| {
        a == arg as usize
            || (a != 0 && !arg.is_null() && crate::payload::objc_objects_equal(a as *mut c_void, arg))
    };
    cancel_where(|e| e.target == target as usize && e.sel == sel as usize && eq(e.arg));
}

struct MainPerform {
    target: usize,
    sel: usize,
    arg: usize,
}

extern "C" fn main_perform(ctx: *mut c_void) {
    let p = unsafe { Box::from_raw(ctx as *mut MainPerform) };
    objc_msgSend(p.target as *mut c_void, p.sel as *const c_char, p.arg, 0, 0, 0);
    objc_release(p.target as *mut c_void);
    if p.arg != 0 {
        objc_release(p.arg as *mut c_void);
    }
}

extern "C" fn perform_on_main(obj: *mut c_void, _sel: *const c_char, sel: *const c_char, arg: *mut c_void, wait: bool) {
    if sel.is_null() {
        return;
    }
    if wait && runloop::is_main_thread() {
        objc_msgSend(obj, sel, arg as usize, 0, 0, 0);
        return;
    }
    objc_retain(obj);
    if !arg.is_null() {
        objc_retain(arg);
    }
    let ctx = Box::into_raw(Box::new(MainPerform { target: obj as usize, sel: sel as usize, arg: arg as usize })) as *mut c_void;
    let q = obuntu_abi_darwin::sync::dispatch_get_main_queue();
    if wait {
        obuntu_abi_darwin::sync::dispatch_sync_f(q, ctx, main_perform);
    } else {
        obuntu_abi_darwin::sync::dispatch_async_f(q, ctx, main_perform);
    }
}

extern "C" fn perform_on_main_modes(obj: *mut c_void, s: *const c_char, sel: *const c_char, arg: *mut c_void, wait: bool, _modes: *const c_void) {
    perform_on_main(obj, s, sel, arg, wait);
}

extern "C" fn perform_in_background(obj: *mut c_void, _sel: *const c_char, sel: *const c_char, arg: *mut c_void) {
    if sel.is_null() {
        return;
    }
    objc_retain(obj);
    if !arg.is_null() {
        objc_retain(arg);
    }
    let p = MainPerform { target: obj as usize, sel: sel as usize, arg: arg as usize };
    let ctx = Box::into_raw(Box::new(p)) as usize;
    let _ = obuntu_abi_darwin::gs_tls::spawn_named("NSThread", move || main_perform(ctx as *mut c_void));
}

fn class_name(obj: *const c_void) -> String {
    let cls = object_getClass(obj);
    if cls.is_null() {
        return "NSObject".into();
    }
    let n = class_getName(cls);
    if n.is_null() { "?".into() } else { unsafe { std::ffi::CStr::from_ptr(n) }.to_string_lossy().into_owned() }
}

extern "C" fn obj_description(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    objc_autorelease(nsstring_from_str(&format!("<{}: {:p}>", class_name(obj), obj)))
}

extern "C" fn obj_class_for_coder(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    object_getClass(obj) as *mut c_void
}

pub fn register() {
    let o = get_class("NSObject") as *mut ObjcClass;
    if o.is_null() {
        return;
    }
    add_method(o, "performSelector:withObject:afterDelay:", perform_after_delay as *const c_void);
    add_method(o, "performSelector:withObject:afterDelay:inModes:", perform_after_delay_modes as *const c_void);
    add_method(o, "performSelectorOnMainThread:withObject:waitUntilDone:", perform_on_main as *const c_void);
    add_method(o, "performSelectorOnMainThread:withObject:waitUntilDone:modes:", perform_on_main_modes as *const c_void);
    add_method(o, "performSelectorInBackground:withObject:", perform_in_background as *const c_void);
    add_class_method(o, "cancelPreviousPerformRequestsWithTarget:", cancel_target as *const c_void);
    add_class_method(o, "cancelPreviousPerformRequestsWithTarget:selector:object:", cancel_target_sel_obj as *const c_void);
    add_method(o, "description", obj_description as *const c_void);
    add_method(o, "debugDescription", obj_description as *const c_void);
    add_method(o, "classForCoder", obj_class_for_coder as *const c_void);
}
