//! The environment apps read and act through: opening URLs, numbers and URLs from Swift
//! values.

use obuntu_abi_objc::runtime::{objc_getClass, objc_msgSend};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_abi_swift::metadata::lookup_known_mangled_type;
use std::ffi::c_void;

/// Opens a URL with the desktop's handler for it (`NSWorkspace`).
pub fn open_url(url: &str) {
    let ws_cls = objc_getClass(c"NSWorkspace".as_ptr()) as *mut c_void;
    let ws = objc_msgSend(ws_cls, intern_sel("sharedWorkspace"), 0, 0, 0, 0);
    let url_cls = objc_getClass(c"NSURL".as_ptr()) as *mut c_void;
    let s = obuntu_abi_foundation::strings::nsstring_from_str(url);
    let u = objc_msgSend(url_cls, intern_sel("URLWithString:"), s as usize, 0, 0, 0);
    if !ws.is_null() && !u.is_null() {
        objc_msgSend(ws, intern_sel("openURL:"), u as usize, 0, 0, 0);
    }
}

/// The string of a `Foundation.URL` value (one `NSURL` reference) at `ptr`.
pub fn read_url(ptr: usize) -> String {
    if ptr < 0x1000 {
        return String::new();
    }
    let ns = unsafe { *(ptr as *const usize) };
    if ns < 0x1000 {
        return String::new();
    }
    let s = objc_msgSend(ns as *mut c_void, intern_sel("absoluteString"), 0, 0, 0, 0);
    obuntu_abi_foundation::strings::nsstring_to_string(s).unwrap_or_default()
}

/// A numeric value (`Double`, `Float`, `CGFloat`, integers) of type `ty` at `ptr`.
pub fn read_number(ptr: usize, ty: usize) -> Option<f64> {
    if ptr < 0x1000 {
        return None;
    }
    let is = |k: &str| lookup_known_mangled_type(k).map(|m| m as usize) == Some(ty);
    Some(if is("Sd") || is("12CoreGraphics7CGFloatV") {
        unsafe { *(ptr as *const f64) }
    } else if is("Sf") {
        unsafe { *(ptr as *const f32) as f64 }
    } else if is("Si") || is("s5Int64V") {
        unsafe { *(ptr as *const i64) as f64 }
    } else if is("s5Int32V") {
        unsafe { *(ptr as *const i32) as f64 }
    } else {
        return None;
    })
}
