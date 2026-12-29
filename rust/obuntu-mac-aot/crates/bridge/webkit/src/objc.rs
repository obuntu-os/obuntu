//! Objective-C helpers shared by the JavaScriptCore and WebKit classes.

use obuntu_abi_foundation::payload::get_class;
use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::runtime::{
    objc_autorelease, objc_autoreleasePoolPop, objc_autoreleasePoolPush, objc_msgSend, objc_opt_isKindOfClass,
    objc_opt_respondsToSelector, ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::{c_char, c_void};

pub type Id = *mut c_void;
pub type Sel = *const c_char;
pub const NIL: Id = std::ptr::null_mut();

/// Sends a message with up to four integer or pointer arguments.
pub fn send(o: Id, sel: &str, args: &[usize]) -> Id {
    let a = |i: usize| args.get(i).copied().unwrap_or(0);
    debug_assert!(args.len() <= 4);
    objc_msgSend(o, intern_sel(sel), a(0), a(1), a(2), a(3))
}
pub fn send_bool(o: Id, sel: &str, args: &[usize]) -> bool {
    send(o, sel, args) as usize as u8 != 0
}
pub fn cls(name: &str) -> Id {
    get_class(name) as Id
}
pub fn auto(o: Id) -> Id {
    if o.is_null() { o } else { objc_autorelease(o) }
}
/// An autoreleased `NSString`.
pub fn ns(s: &str) -> Id {
    auto(nsstring_from_str(s))
}
pub fn text(o: Id) -> String {
    nsstring_to_string(o).unwrap_or_default()
}
pub fn is_kind(o: Id, class: &str) -> bool {
    let c = get_class(class);
    !o.is_null() && !c.is_null() && objc_opt_isKindOfClass(o, c)
}
pub fn responds(o: Id, sel: &str) -> bool {
    !o.is_null() && objc_opt_respondsToSelector(o, intern_sel(sel))
}

/// Runs `f` inside an autorelease pool.
pub fn pooled<R>(f: impl FnOnce() -> R) -> R {
    let pool = objc_autoreleasePoolPush();
    let r = f();
    objc_autoreleasePoolPop(pool);
    r
}

/// Adds instance methods with their type encodings. An app's own subclass or category keeps
/// precedence because these are installed before any app code is loaded.
pub fn methods(c: *mut ObjcClass, list: &[(&str, *const c_void)]) {
    for &(sel, imp) in list {
        obuntu_abi_foundation::payload::override_method(c, sel, imp);
    }
}
pub fn class_methods(c: *mut ObjcClass, list: &[(&str, *const c_void)]) {
    for &(sel, imp) in list {
        obuntu_abi_foundation::payload::override_class_method(c, sel, imp);
    }
}

/// Raises an Objective-C exception, as Apple's frameworks do for misuse.
pub fn raise(name: &str, reason: &str) -> ! {
    let e = send(cls("NSException"), "exceptionWithName:reason:userInfo:", &[ns(name) as usize, ns(reason) as usize, 0]);
    obuntu_abi_objc::exceptions::throw(e)
}
