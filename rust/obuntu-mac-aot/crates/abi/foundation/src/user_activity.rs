//! `NSUserActivity`: an activity's type, title, user info, URLs and eligibility flags,
//! plus the process's current activity (`-becomeCurrent` / `-resignCurrent`).
//!
//! On macOS the current activity is also advertised to nearby devices for Handoff by the
//! `useractivityd` agent. Linux has no Continuity peer, so the activity is current only
//! within the process; everything an app can observe locally behaves as on macOS.

use crate::payload::{get_class, override_method as add_method};
use crate::props::{bool_is_properties, load, properties, property, store, Kind};
use crate::strings::nsstring_from_str;
use obuntu_abi_objc::dispatch::{objc_release, objc_retain};
use obuntu_abi_objc::runtime::objc_msgSend;
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicUsize, Ordering};

static CURRENT: AtomicUsize = AtomicUsize::new(0);

fn send(obj: *mut c_void, sel: &str, a: usize) -> *mut c_void {
    objc_msgSend(obj, intern_sel(sel), a, 0, 0, 0) as *mut c_void
}

extern "C-unwind" fn ua_init_with_type(obj: *mut c_void, _: *const c_char, ty: usize) -> *mut c_void {
    store(obj, "activityType", Kind::Copy, ty as u64);
    obj
}

/// `-init` takes the first type the app declares in `NSUserActivityTypes`.
extern "C-unwind" fn ua_init(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    let bundle_cls = get_class("NSBundle");
    if !bundle_cls.is_null() {
        let main = send(bundle_cls as *mut c_void, "mainBundle", 0);
        if !main.is_null() {
            let key = nsstring_from_str("NSUserActivityTypes");
            let types = send(main, "objectForInfoDictionaryKey:", key as usize);
            objc_release(key);
            if !types.is_null() {
                let first = send(types, "firstObject", 0);
                store(obj, "activityType", Kind::Copy, first as u64);
            }
        }
    }
    obj
}

extern "C-unwind" fn ua_add_user_info(obj: *mut c_void, _: *const c_char, dict: usize) {
    if dict == 0 {
        return;
    }
    let cur = load(obj, "userInfo") as *mut c_void;
    let merged = if cur.is_null() {
        send(get_class("NSMutableDictionary") as *mut c_void, "new", 0)
    } else {
        send(cur, "mutableCopy", 0)
    };
    send(merged, "addEntriesFromDictionary:", dict);
    store(obj, "userInfo", Kind::Copy, merged as u64);
    objc_release(merged);
}

extern "C-unwind" fn ua_become_current(obj: *mut c_void, _: *const c_char) {
    if load(obj, "invalidated") != 0 {
        return;
    }
    objc_retain(obj);
    let old = CURRENT.swap(obj as usize, Ordering::AcqRel);
    if old != 0 {
        objc_release(old as *mut c_void);
    }
}

extern "C-unwind" fn ua_resign_current(obj: *mut c_void, _: *const c_char) {
    if CURRENT.compare_exchange(obj as usize, 0, Ordering::AcqRel, Ordering::Acquire).is_ok() {
        objc_release(obj);
    }
}

extern "C-unwind" fn ua_invalidate(obj: *mut c_void, sel: *const c_char) {
    ua_resign_current(obj, sel);
    store(obj, "invalidated", Kind::Int, 1);
}

pub fn current_activity() -> *mut c_void {
    CURRENT.load(Ordering::Acquire) as *mut c_void
}

pub fn register() {
    let cls = crate::props::define_class("NSUserActivity", get_class("NSObject"));
    add_method(cls, "initWithActivityType:", ua_init_with_type as *const c_void);
    add_method(cls, "init", ua_init as *const c_void);
    add_method(cls, "addUserInfoEntriesFromDictionary:", ua_add_user_info as *const c_void);
    add_method(cls, "becomeCurrent", ua_become_current as *const c_void);
    add_method(cls, "resignCurrent", ua_resign_current as *const c_void);
    add_method(cls, "invalidate", ua_invalidate as *const c_void);
    properties(
        cls,
        Kind::Copy,
        &[
            "activityType",
            "title",
            "userInfo",
            "requiredUserInfoKeys",
            "webpageURL",
            "referrerURL",
            "expirationDate",
            "keywords",
            "targetContentIdentifier",
            "persistentIdentifier",
        ],
    );
    properties(cls, Kind::Strong, &["contentAttributeSet"]);
    properties(cls, Kind::Assign, &["delegate"]);
    properties(cls, Kind::Int, &["needsSave", "supportsContinuationStreams"]);
    bool_is_properties(
        cls,
        &[
            ("eligibleForHandoff", true),
            ("eligibleForSearch", false),
            ("eligibleForPublicIndexing", false),
            ("eligibleForPrediction", false),
        ],
    );
    property(cls, "invalidated", Kind::Int, Some("_isInvalidated"), 0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strings::nsstring_to_string;
    use obuntu_abi_objc::runtime::objc_alloc_init;

    #[test]
    fn activity_holds_state_and_becomes_current() {
        crate::init_foundation_classes();
        let cls = get_class("NSUserActivity");
        let a = objc_alloc_init(cls);
        let ty = nsstring_from_str("NSUserActivityTypeBrowsingWeb");
        let a = send(a, "initWithActivityType:", ty as usize);
        let got = send(a, "activityType", 0);
        assert_eq!(nsstring_to_string(got).as_deref(), Some("NSUserActivityTypeBrowsingWeb"));
        assert_eq!(objc_msgSend(a, intern_sel("isEligibleForHandoff"), 0, 0, 0, 0) as u8, 1);
        send(a, "becomeCurrent", 0);
        assert_eq!(current_activity(), a);
        send(a, "invalidate", 0);
        assert!(current_activity().is_null());
        send(a, "becomeCurrent", 0);
        assert!(current_activity().is_null());
    }
}
