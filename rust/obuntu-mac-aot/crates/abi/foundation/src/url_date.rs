//! Foundation `NSURL` and `NSDate` classes.

use crate::collections::{
    nsarray_to_vec, nsdict_from_pairs, nsdict_to_pairs, nsnumber_bool, nsnumber_int,
};
use crate::payload::{
    add_class_method, add_method, alloc_with_payload, define_class, payload_ref,
};
use crate::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::runtime::{
    objc_opt_isKindOfClass, objc_release, objc_retain, ObjcClass,
};
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub use crate::url::{nsurl_file_path, nsurl_from_string, nsurl_to_path, url_data, UrlData};

const APPLE_REF_EPOCH_OFFSET: f64 = 978_307_200.0;

static NS_DATE_CLS: OnceLock<usize> = OnceLock::new();

static URL_RESOURCE_VALUES: OnceLock<Mutex<HashMap<String, HashMap<String, usize>>>> = OnceLock::new();

fn url_resource_store() -> &'static Mutex<HashMap<String, HashMap<String, usize>>> {
    URL_RESOURCE_VALUES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn url_storage_key(url: *const c_void) -> Option<String> {
    if let Some(p) = nsurl_to_path(url) {
        if !p.is_empty() {
            return Some(p);
        }
    }
    url_data(url).map(|u| u.absolute())
}

fn normalize_resource_key(k: &str) -> &str {
    k.strip_prefix('_').unwrap_or(k)
}

fn resolve_url_resource_value(url: *const c_void, key_str: &str) -> Option<(*mut c_void, bool)> {
    let norm = normalize_resource_key(key_str);
    if let Some(store_key) = url_storage_key(url) {
        let g = url_resource_store().lock().unwrap();
        if let Some(val) = g.get(&store_key).and_then(|m| m.get(norm)).copied() {
            return Some((val as *mut c_void, false));
        }
    }
    let path = nsurl_to_path(url).unwrap_or_default();
    let computed = match norm {
        "NSURLIsExcludedFromBackupKey" | "kCFURLIsExcludedFromBackupKey" => nsnumber_bool(false),
        "NSURLIsDirectoryKey" | "kCFURLIsDirectoryKey" => {
            nsnumber_bool(std::fs::metadata(&path).map(|m| m.is_dir()).unwrap_or(false))
        }
        "NSURLIsRegularFileKey" | "kCFURLIsRegularFileKey" => {
            nsnumber_bool(std::fs::metadata(&path).map(|m| m.is_file()).unwrap_or(false))
        }
        "NSURLIsSymbolicLinkKey" | "kCFURLIsSymbolicLinkKey" => {
            nsnumber_bool(std::fs::symlink_metadata(&path).map(|m| m.file_type().is_symlink()).unwrap_or(false))
        }
        "NSURLFileSizeKey" | "NSURLTotalFileSizeKey" | "kCFURLFileSizeKey" => {
            nsnumber_int(std::fs::metadata(&path).map(|m| m.len() as i64).unwrap_or(0))
        }
        "NSURLNameKey" | "NSURLLocalizedNameKey" | "kCFURLNameKey" => {
            let name = std::path::Path::new(&path).file_name().and_then(|s| s.to_str()).unwrap_or("");
            nsstring_from_str(name)
        }
        "NSURLPathKey" | "kCFURLPathKey" => nsstring_from_str(&path),
        "NSURLIsReadableKey" => nsnumber_bool(std::path::Path::new(&path).exists()),
        "NSURLIsWritableKey" => {
            nsnumber_bool(std::fs::metadata(&path).map(|m| !m.permissions().readonly()).unwrap_or(false))
        }
        "NSURLIsHiddenKey" => {
            let hidden = std::path::Path::new(&path)
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|n| n.starts_with('.'));
            nsnumber_bool(hidden)
        }
        "NSURLContentModificationDateKey" => {
            let secs = std::fs::metadata(&path)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0);
            nsdate_from_unix_secs(secs)
        }
        "NSURLCreationDateKey" => {
            let secs = std::fs::metadata(&path)
                .ok()
                .and_then(|m| m.created().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0);
            nsdate_from_unix_secs(secs)
        }
        "NSURLContentTypeKey" => objc_retain(crate::uttypes::uttype(&crate::uttypes::of_file(std::path::Path::new(&path))?)),
        "NSURLTypeIdentifierKey" => nsstring_from_str(&crate::uttypes::of_file(std::path::Path::new(&path))?),
        "NSURLLocalizedTypeDescriptionKey" => {
            let kind = crate::uttypes::uttype(&crate::uttypes::of_file(std::path::Path::new(&path))?);
            objc_retain(crate::support::send(kind, "localizedDescription", &[]))
        }
        "NSURLIsPackageKey" => nsnumber_bool(crate::uttypes::is_package(std::path::Path::new(&path))),
        "NSURLIsApplicationKey" => {
            nsnumber_bool(crate::uttypes::of_file(std::path::Path::new(&path)).is_some_and(|t| crate::uttypes::conforms(&t, "com.apple.application")))
        }
        _ => objc_retain(crate::volumes::value(&path, norm)?),
    };
    Some((computed, true))
}

/// What was set on a URL is forgotten, so that it is read from the file again.
extern "C-unwind" fn url_forget_value(obj: *mut c_void, _sel: *const c_char, key: *const c_void) {
    let (Some(at), Some(k)) = (url_storage_key(obj), nsstring_to_string(key)) else { return };
    let old = url_resource_store().lock().unwrap().get_mut(&at).and_then(|m| m.remove(normalize_resource_key(&k)));
    if let Some(o) = old {
        objc_release(o as *mut c_void);
    }
}
extern "C-unwind" fn url_forget_values(obj: *mut c_void, _sel: *const c_char) {
    let Some(at) = url_storage_key(obj) else { return };
    let old = url_resource_store().lock().unwrap().remove(&at);
    old.into_iter().flat_map(|m| m.into_values()).for_each(|o| objc_release(o as *mut c_void));
}

extern "C-unwind" fn url_set_resource_value(
    obj: *mut c_void,
    _sel: *const c_char,
    val: *mut c_void,
    key: *const c_void,
    err_out: *mut *mut c_void,
) -> bool {
    if !err_out.is_null() {
        unsafe { *err_out = std::ptr::null_mut(); }
    }
    let (Some(store_key), Some(k)) = (url_storage_key(obj), nsstring_to_string(key)) else {
        return false;
    };
    let norm = normalize_resource_key(&k).to_owned();
    let old = {
        let mut g = url_resource_store().lock().unwrap();
        let map = g.entry(store_key).or_default();
        if val.is_null() {
            map.remove(&norm)
        } else {
            map.insert(norm, objc_retain(val) as usize)
        }
    };
    if let Some(prev) = old {
        objc_release(prev as *mut c_void);
    }
    true
}

extern "C-unwind" fn url_set_resource_values(
    obj: *mut c_void,
    sel: *const c_char,
    dict: *const c_void,
    err_out: *mut *mut c_void,
) -> bool {
    if !err_out.is_null() {
        unsafe { *err_out = std::ptr::null_mut(); }
    }
    let Some(pairs) = nsdict_to_pairs(dict) else { return true };
    for (k, v) in pairs {
        if !url_set_resource_value(obj, sel, v, k, err_out) {
            return false;
        }
    }
    true
}

extern "C-unwind" fn url_get_resource_value(
    obj: *const c_void,
    _sel: *const c_char,
    val_out: *mut *mut c_void,
    key: *const c_void,
    err_out: *mut *mut c_void,
) -> bool {
    if !err_out.is_null() {
        unsafe { *err_out = std::ptr::null_mut(); }
    }
    let Some(k) = nsstring_to_string(key) else {
        if !val_out.is_null() { unsafe { *val_out = std::ptr::null_mut(); } }
        return false;
    };
    let resolved = resolve_url_resource_value(obj, &k).map_or(std::ptr::null_mut(), |(p, owned)| if owned { obuntu_abi_objc::dispatch::objc_autorelease(p) } else { p });
    if !val_out.is_null() {
        unsafe { *val_out = resolved; }
    }
    true
}

extern "C-unwind" fn url_resource_values_for_keys(
    obj: *const c_void,
    _sel: *const c_char,
    keys_arr: *const c_void,
    err_out: *mut *mut c_void,
) -> *mut c_void {
    if !err_out.is_null() {
        unsafe { *err_out = std::ptr::null_mut(); }
    }
    let Some(keys) = nsarray_to_vec(keys_arr) else {
        return nsdict_from_pairs(Vec::new());
    };
    let mut pairs: Vec<(*mut c_void, *mut c_void)> = Vec::new();
    let mut owned_vals: Vec<*mut c_void> = Vec::new();
    for key_obj in keys {
        if let Some(k) = nsstring_to_string(key_obj) {
            if let Some((val, owned)) = resolve_url_resource_value(obj, &k) {
                if !val.is_null() {
                    pairs.push((key_obj, val));
                    if owned {
                        owned_vals.push(val);
                    }
                }
            }
        }
    }
    let dict = nsdict_from_pairs(pairs);
    for v in owned_vals {
        objc_release(v);
    }
    dict
}

fn now_unix_secs() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

pub fn ns_date_class() -> *const ObjcClass {
    *NS_DATE_CLS.get().unwrap() as *const ObjcClass
}

/// The date this many seconds after the start of 2001.
pub fn nsdate_from_reference(seconds: f64) -> *mut c_void {
    alloc_with_payload(ns_date_class(), seconds)
}

pub fn nsdate_from_unix_secs(unix_secs: f64) -> *mut c_void {
    alloc_with_payload(ns_date_class(), unix_secs - APPLE_REF_EPOCH_OFFSET)
}

pub fn nsdate_time_interval_since_ref(obj: *const c_void) -> Option<f64> {
    let date_cls = NS_DATE_CLS.get().copied().unwrap_or(0) as *const ObjcClass;
    if date_cls.is_null() || !objc_opt_isKindOfClass(obj, date_cls) {
        return None;
    }
    unsafe { payload_ref::<f64>(obj) }.copied()
}

pub fn nsdate_to_unix_secs(obj: *const c_void) -> Option<f64> {
    nsdate_time_interval_since_ref(obj).map(|ref_secs| ref_secs + APPLE_REF_EPOCH_OFFSET)
}
extern "C-unwind" fn date_now(cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    alloc_with_payload(cls, now_unix_secs() - APPLE_REF_EPOCH_OFFSET)
}
extern "C-unwind" fn date_since_1970(cls: *const ObjcClass, _sel: *const c_char, secs: f64) -> *mut c_void {
    alloc_with_payload(cls, secs - APPLE_REF_EPOCH_OFFSET)
}
extern "C-unwind" fn date_since_ref(cls: *const ObjcClass, _sel: *const c_char, secs: f64) -> *mut c_void {
    alloc_with_payload(cls, secs)
}
extern "C-unwind" fn date_since_now(cls: *const ObjcClass, _sel: *const c_char, delta: f64) -> *mut c_void {
    alloc_with_payload(cls, now_unix_secs() - APPLE_REF_EPOCH_OFFSET + delta)
}
extern "C-unwind" fn date_distant_future(cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    alloc_with_payload(cls, 63_113_904_000.0f64) // ~year 4001
}
extern "C-unwind" fn date_distant_past(cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    alloc_with_payload(cls, -63_114_076_800.0f64) // ~year 0001
}
extern "C-unwind" fn date_get_1970(obj: *const c_void, _sel: *const c_char) -> f64 {
    unsafe { payload_ref::<f64>(obj) }.copied().unwrap_or(0.0) + APPLE_REF_EPOCH_OFFSET
}
extern "C-unwind" fn date_get_ref(obj: *const c_void, _sel: *const c_char) -> f64 {
    unsafe { payload_ref::<f64>(obj) }.copied().unwrap_or(0.0)
}
extern "C-unwind" fn date_get_diff(obj: *const c_void, _sel: *const c_char, other: *const c_void) -> f64 {
    unsafe { payload_ref::<f64>(obj) }.copied().unwrap_or(0.0)
        - unsafe { payload_ref::<f64>(other) }.copied().unwrap_or(0.0)
}

pub fn register_url_date_classes() {
    let url = crate::url::register();
    add_method(url, "removeCachedResourceValueForKey:", url_forget_value as *const c_void);
    add_method(url, "removeAllCachedResourceValues", url_forget_values as *const c_void);
    add_method(url, "setResourceValue:forKey:error:", url_set_resource_value as *const c_void);
    add_method(url, "setResourceValues:error:", url_set_resource_values as *const c_void);
    add_method(url, "getResourceValue:forKey:error:", url_get_resource_value as *const c_void);
    add_method(url, "resourceValuesForKeys:error:", url_resource_values_for_keys as *const c_void);

    let date = define_class::<f64>("NSDate", std::ptr::null());
    add_class_method(date, "date", date_now as *const c_void);
    add_class_method(date, "now", date_now as *const c_void);
    add_class_method(date, "distantFuture", date_distant_future as *const c_void);
    add_class_method(date, "distantPast", date_distant_past as *const c_void);
    add_class_method(date, "dateWithTimeIntervalSince1970:", date_since_1970 as *const c_void);
    add_class_method(date, "dateWithTimeIntervalSinceReferenceDate:", date_since_ref as *const c_void);
    add_class_method(date, "dateWithTimeIntervalSinceNow:", date_since_now as *const c_void);
    add_method(date, "timeIntervalSince1970", date_get_1970 as *const c_void);
    add_method(date, "timeIntervalSinceReferenceDate", date_get_ref as *const c_void);
    add_method(date, "timeIntervalSinceDate:", date_get_diff as *const c_void);
    let _ = NS_DATE_CLS.set(date as usize);
}
