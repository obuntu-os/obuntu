//! CoreFoundation / Foundation values for the media frameworks.
//!
//! C entry points hand out CoreFoundation objects; values passed in by apps may be either
//! family, so every reader here accepts both.

use obuntu_abi_darwin::{cf as dcf, cf_extra, sysctl};
use obuntu_abi_foundation::collections::{nsarray_to_vec, nsdict_to_pairs};
use obuntu_abi_foundation::strings::nsstring_to_string;
use obuntu_abi_foundation::url_date::{nsurl_file_path, nsurl_to_path};
use obuntu_abi_foundation::values::{nsdata_to_vec, nsnumber_to_val, NumberVal};
use obuntu_abi_objc::runtime::{is_objc_instance, objc_release, objc_retain};
use std::ffi::c_void;

pub type CFTypeRef = *const c_void;

const NUM_SINT64: isize = 4;
const NUM_FLOAT64: isize = 6;

pub fn retain(p: CFTypeRef) -> CFTypeRef {
    if p.is_null() {
        return p;
    }
    if is_objc_instance(p) {
        objc_retain(p as *mut c_void);
    } else {
        sysctl::cf_retain(p as *mut c_void);
    }
    p
}

pub fn release(p: CFTypeRef) {
    if p.is_null() {
        return;
    }
    if is_objc_instance(p) {
        objc_release(p as *mut c_void);
    } else {
        sysctl::cf_release(p as *mut c_void);
    }
}

pub fn type_id(p: CFTypeRef) -> usize {
    if p.is_null() { 0 } else { cf_extra::cf_get_type_id(p) }
}

fn is_cf_dict(p: CFTypeRef) -> bool {
    type_id(p) == cf_extra::cf_dictionary_get_type_id()
}
fn is_cf_array(p: CFTypeRef) -> bool {
    type_id(p) == cf_extra::cf_array_get_type_id()
}
pub fn is_dict(p: CFTypeRef) -> bool {
    !p.is_null() && (is_cf_dict(p) || nsdict_to_pairs(p).is_some())
}
pub fn is_array(p: CFTypeRef) -> bool {
    !p.is_null() && (is_cf_array(p) || nsarray_to_vec(p).is_some())
}

// --- strings ---

pub fn str_new(s: &str) -> CFTypeRef {
    let clean = std::ffi::CString::new(s.replace('\0', "")).unwrap_or_default();
    const UTF8: u32 = 0x0800_0100;
    sysctl::cf_string_create_with_cstr(std::ptr::null(), clean.as_ptr(), UTF8)
}
pub fn str_text(p: CFTypeRef) -> Option<String> {
    nsstring_to_string(p)
}

// --- numbers ---

pub fn num_i64(v: i64) -> CFTypeRef {
    dcf::cf_number_create(std::ptr::null(), NUM_SINT64, &v as *const i64 as *const c_void)
}
pub fn num_f64(v: f64) -> CFTypeRef {
    dcf::cf_number_create(std::ptr::null(), NUM_FLOAT64, &v as *const f64 as *const c_void)
}
pub fn num_bool(v: bool) -> CFTypeRef {
    if v { dcf::K_CF_BOOLEAN_TRUE.0 } else { dcf::K_CF_BOOLEAN_FALSE.0 }
}
fn is_cf_bool(p: CFTypeRef) -> bool {
    type_id(p) == cf_extra::cf_boolean_get_type_id()
}
fn is_cf_number(p: CFTypeRef) -> bool {
    type_id(p) == cf_extra::cf_number_get_type_id()
}
pub fn num_as_i64(p: CFTypeRef) -> Option<i64> {
    if p.is_null() {
        return None;
    }
    if is_cf_bool(p) {
        return Some(dcf::cf_boolean_get_value(p) as i64);
    }
    if is_cf_number(p) {
        let mut n = 0i64;
        dcf::cf_number_get_value(p, NUM_SINT64, &mut n as *mut i64 as *mut c_void);
        return Some(n);
    }
    nsnumber_to_val(p).map(|n| match n {
        NumberVal::Int(v) => v,
        NumberVal::UInt(v) => v as i64,
        NumberVal::Double(v) => v as i64,
        NumberVal::Bool(v) => v as i64,
    })
}
pub fn num_as_f64(p: CFTypeRef) -> Option<f64> {
    if p.is_null() {
        return None;
    }
    if is_cf_number(p) {
        let mut n = 0f64;
        dcf::cf_number_get_value(p, NUM_FLOAT64, &mut n as *mut f64 as *mut c_void);
        return Some(n);
    }
    if let Some(NumberVal::Double(v)) = nsnumber_to_val(p) {
        return Some(v);
    }
    num_as_i64(p).map(|v| v as f64)
}
pub fn is_numberish(p: CFTypeRef) -> bool {
    num_as_i64(p).is_some()
}
pub fn bool_of(p: CFTypeRef) -> bool {
    num_as_f64(p).unwrap_or(0.0) != 0.0
}

// --- data ---

pub fn data_new(bytes: &[u8]) -> CFTypeRef {
    sysctl::cf_data_create(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize)
}
pub fn data_bytes(p: CFTypeRef) -> Option<Vec<u8>> {
    if p.is_null() {
        return None;
    }
    if type_id(p) == cf_extra::cf_data_get_type_id() {
        let (ptr, len) = (sysctl::cf_data_get_byte_ptr(p), sysctl::cf_data_get_length(p));
        if ptr.is_null() || len <= 0 {
            return Some(Vec::new());
        }
        return Some(unsafe { std::slice::from_raw_parts(ptr, len as usize) }.to_vec());
    }
    nsdata_to_vec(p)
}

// --- arrays ---

fn array_callbacks() -> CFTypeRef {
    &cf_extra::K_CF_TYPE_ARRAY_CALLBACKS as *const _ as CFTypeRef
}
pub fn arr_new(vals: &[CFTypeRef]) -> CFTypeRef {
    dcf::cf_array_create(std::ptr::null(), vals.as_ptr(), vals.len() as isize, array_callbacks())
}
pub fn arr_values(p: CFTypeRef) -> Vec<CFTypeRef> {
    if p.is_null() {
        return Vec::new();
    }
    if is_cf_array(p) {
        return (0..dcf::cf_array_get_count(p)).map(|i| dcf::cf_array_get_value_at_index(p, i)).collect();
    }
    nsarray_to_vec(p).unwrap_or_default().into_iter().map(|v| v as CFTypeRef).collect()
}
pub fn arr_count(p: CFTypeRef) -> i64 {
    arr_values(p).len() as i64
}
pub fn arr_get(p: CFTypeRef, i: i64) -> CFTypeRef {
    usize::try_from(i).ok().and_then(|i| arr_values(p).get(i).copied()).unwrap_or(std::ptr::null())
}

// --- dictionaries ---

fn dict_callbacks() -> (CFTypeRef, CFTypeRef) {
    (
        &cf_extra::K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as CFTypeRef,
        &cf_extra::K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as CFTypeRef,
    )
}
/// An empty mutable dictionary.
pub fn dict_new() -> CFTypeRef {
    let (k, v) = dict_callbacks();
    dcf::cf_dict_create_mutable(std::ptr::null(), 0, k, v)
}
pub fn dict_from(keys: &[CFTypeRef], vals: &[CFTypeRef]) -> CFTypeRef {
    let (k, v) = dict_callbacks();
    let n = keys.len().min(vals.len()) as isize;
    dcf::cf_dict_create(std::ptr::null(), keys.as_ptr(), vals.as_ptr(), n, k, v)
}
/// A dictionary with text keys; takes over the caller's reference to each value.
pub fn dict_owned(pairs: Vec<(&str, CFTypeRef)>) -> CFTypeRef {
    let d = dict_new();
    for (k, v) in pairs {
        dict_set_text(d, k, v);
        release(v);
    }
    d
}
pub fn dict_pairs(p: CFTypeRef) -> Vec<(CFTypeRef, CFTypeRef)> {
    if p.is_null() {
        return Vec::new();
    }
    if is_cf_dict(p) {
        let n = dcf::cf_dict_get_count(p).max(0) as usize;
        let mut ks = vec![std::ptr::null(); n];
        let mut vs = vec![std::ptr::null(); n];
        cf_extra::cf_dictionary_get_keys_and_values(p, ks.as_mut_ptr(), vs.as_mut_ptr());
        return ks.into_iter().zip(vs).collect();
    }
    nsdict_to_pairs(p).unwrap_or_default().into_iter().map(|(k, v)| (k as CFTypeRef, v as CFTypeRef)).collect()
}
/// Value for a text key (borrowed), or null.
pub fn dict_get_text(p: CFTypeRef, key: &str) -> CFTypeRef {
    dict_pairs(p).into_iter().find(|(k, _)| str_text(*k).as_deref() == Some(key)).map_or(std::ptr::null(), |(_, v)| v)
}
pub fn dict_get(p: CFTypeRef, key: CFTypeRef) -> CFTypeRef {
    if is_cf_dict(p) {
        return dcf::cf_dict_get_value(p, key);
    }
    str_text(key).map_or(std::ptr::null(), |k| dict_get_text(p, &k))
}
pub fn dict_set(p: CFTypeRef, key: CFTypeRef, val: CFTypeRef) {
    dcf::cf_dict_set_value(p as *mut c_void, key, val);
}
pub fn dict_set_text(p: CFTypeRef, key: &str, val: CFTypeRef) {
    let k = str_new(key);
    dict_set(p, k, val);
    release(k);
}

// --- URLs ---

/// File-system path of a file URL (a plain string is taken as a path).
pub fn url_fs_path(url: CFTypeRef) -> Option<String> {
    if url.is_null() {
        return None;
    }
    if let Some(p) = nsurl_to_path(url) {
        return Some(p);
    }
    str_text(url)
}
/// A new `NSURL` for a path.
pub fn url_from_path(path: &str) -> CFTypeRef {
    obuntu_abi_foundation::init_foundation_classes();
    nsurl_file_path(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_foundation::collections::{nsarray_from_vec, nsdict_from_pairs};
    use obuntu_abi_foundation::init_foundation_classes;
    use obuntu_abi_foundation::strings::nsstring_from_str;
    use obuntu_abi_foundation::values::{nsdata_from_bytes, nsnumber_bool, nsnumber_double};

    #[test]
    fn both_object_families_are_readable() {
        init_foundation_classes();
        let cf = dict_owned(vec![("rate", num_f64(48000.0)), ("on", num_bool(true)), ("raw", data_new(&[1, 2, 3]))]);
        let ns = nsdict_from_pairs(vec![
            (nsstring_from_str("rate"), nsnumber_double(48000.0)),
            (nsstring_from_str("on"), nsnumber_bool(true)),
            (nsstring_from_str("raw"), nsdata_from_bytes(&[1, 2, 3])),
        ]);
        for d in [cf, ns as CFTypeRef] {
            assert!(is_dict(d) && !is_array(d));
            assert_eq!(dict_pairs(d).len(), 3);
            assert_eq!(num_as_f64(dict_get_text(d, "rate")), Some(48000.0));
            assert_eq!(num_as_i64(dict_get_text(d, "rate")), Some(48000));
            assert!(bool_of(dict_get_text(d, "on")));
            assert_eq!(data_bytes(dict_get_text(d, "raw")), Some(vec![1, 2, 3]));
            assert!(dict_get_text(d, "absent").is_null());
        }
        let items = [num_i64(7), num_i64(9)];
        for a in [arr_new(&items), nsarray_from_vec(items.iter().map(|p| *p as *mut c_void).collect()) as CFTypeRef] {
            assert_eq!(arr_values(a).iter().map(|v| num_as_i64(*v)).collect::<Vec<_>>(), [Some(7), Some(9)]);
            assert!(arr_get(a, 2).is_null());
        }
    }
}
