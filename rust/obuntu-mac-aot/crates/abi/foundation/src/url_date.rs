//! Foundation `NSURL`, `NSURLComponents`, and `NSDate` classes.

use crate::collections::{
    nsarray_to_vec, nsdict_from_pairs, nsdict_to_pairs, nsnumber_bool, nsnumber_int,
};
use crate::payload::{
    add_class_method, add_method, alloc_with_payload, define_class, payload_ref, set_payload,
};
use crate::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::runtime::{
    is_objc_instance, objc_opt_isKindOfClass, objc_release, objc_retain, ObjcClass,
};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const APPLE_REF_EPOCH_OFFSET: f64 = 978_307_200.0;

#[derive(Clone, Default)]
pub struct UrlData {
    pub raw: String,
    pub scheme: String,
    pub host: String,
    pub path: String,
    pub query: String,
    pub is_file: bool,
}

fn parse_url_string(raw: &str) -> UrlData {
    let (scheme, rest) = match raw.find("://") {
        Some(idx) => (raw[..idx].to_owned(), &raw[idx + 3..]),
        None => (String::new(), raw),
    };
    let (before_q, query) = match rest.find('?') {
        Some(q) => (&rest[..q], rest[q + 1..].to_owned()),
        None => (rest, String::new()),
    };
    let is_file = scheme.eq_ignore_ascii_case("file");
    let (host, path) = if is_file || scheme.is_empty() {
        (String::new(), before_q.to_owned())
    } else {
        match before_q.find('/') {
            Some(s) => (before_q[..s].to_owned(), before_q[s..].to_owned()),
            None => (before_q.to_owned(), String::new()),
        }
    };
    UrlData { raw: raw.to_owned(), scheme, host, path, query, is_file }
}

fn format_url_parts(u: &UrlData) -> String {
    let mut out = String::new();
    if !u.scheme.is_empty() {
        out.push_str(&u.scheme);
        out.push_str("://");
    }
    out.push_str(&u.host);
    out.push_str(&u.path);
    if !u.query.is_empty() {
        out.push('?');
        out.push_str(&u.query);
    }
    out
}

static NS_URL_CLS: OnceLock<usize> = OnceLock::new();
static NS_URL_COMP_CLS: OnceLock<usize> = OnceLock::new();
static NS_DATE_CLS: OnceLock<usize> = OnceLock::new();

pub fn nsurl_from_string(s: &str) -> *mut c_void {
    alloc_with_payload(*NS_URL_CLS.get().unwrap() as *const ObjcClass, parse_url_string(s))
}

fn percent_encode_file_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len() + 8);
    for b in path.bytes() {
        match b {
            b' ' => out.push_str("%20"),
            b'#' => out.push_str("%23"),
            b'?' => out.push_str("%3F"),
            b'%' => out.push_str("%25"),
            _ => out.push(b as char),
        }
    }
    out
}

fn percent_decode_str(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn make_file_url_data(path: &str) -> UrlData {
    UrlData {
        raw: format!("file://{}", percent_encode_file_path(path)),
        scheme: "file".into(),
        host: String::new(),
        path: path.to_owned(),
        query: String::new(),
        is_file: true,
    }
}

fn set_url_payload(obj: *mut c_void, data: UrlData) -> *mut c_void {
    if set_payload(obj, data.clone()) {
        return obj;
    }
    alloc_with_payload(*NS_URL_CLS.get().unwrap() as *const ObjcClass, data)
}

fn url_data_from_obj(url: *const c_void) -> Option<UrlData> {
    if (url as usize) < 0x1000 {
        return None;
    }
    if let Some(u) = unsafe { payload_ref::<UrlData>(url) } {
        return Some(u.clone());
    }
    nsurl_to_path(url).map(|p| make_file_url_data(&p))
}

fn resolve_relative_url(rel_str: &str, base_url: *const c_void) -> UrlData {
    if rel_str.contains("://") {
        let mut parsed = parse_url_string(rel_str);
        if parsed.is_file {
            parsed.path = percent_decode_str(&parsed.path);
        }
        return parsed;
    }
    let Some(base) = url_data_from_obj(base_url) else {
        return parse_url_string(rel_str);
    };
    if rel_str.is_empty() {
        return base;
    }
    let (rel_path_raw, rel_query) = match rel_str.find('?') {
        Some(q) => (&rel_str[..q], rel_str[q + 1..].to_owned()),
        None => (rel_str, String::new()),
    };
    let rel_path = if base.is_file {
        percent_decode_str(rel_path_raw)
    } else {
        rel_path_raw.to_owned()
    };
    let resolved_path = if rel_path.starts_with('/') {
        rel_path
    } else if rel_path.is_empty() {
        base.path.clone()
    } else if base.path.ends_with('/')
        || (base.is_file
            && (std::path::Path::new(&base.path).is_dir()
                || std::path::Path::new(&base.path).extension().is_none()))
    {
        let b = base.path.trim_end_matches('/');
        if b.is_empty() { format!("/{rel_path}") } else { format!("{b}/{rel_path}") }
    } else {
        let parent = match base.path.rfind('/') {
            Some(idx) => &base.path[..=idx],
            None => "/",
        };
        format!("{parent}{rel_path}")
    };
    let mut out = UrlData {
        raw: String::new(),
        scheme: base.scheme,
        host: base.host,
        path: resolved_path,
        query: rel_query,
        is_file: base.is_file,
    };
    out.raw = if out.is_file {
        format!("file://{}", percent_encode_file_path(&out.path))
    } else {
        format_url_parts(&out)
    };
    out
}

pub fn nsurl_file_path(path: &str) -> *mut c_void {
    alloc_with_payload(*NS_URL_CLS.get().unwrap() as *const ObjcClass, make_file_url_data(path))
}

/// Extract a filesystem path from either an `NSURL` or a toll-free bridged `CFURLRef`.
pub fn nsurl_to_path(url: *const c_void) -> Option<String> {
    if (url as usize) < 0x1000 {
        return None;
    }
    if let Some(u) = unsafe { payload_ref::<UrlData>(url) } {
        return Some(u.path.clone());
    }
    // Never pass an uninitialized/bare ObjC instance (e.g. `NSURL` with null payload) to `CFURL`!
    if is_objc_instance(url) {
        return None;
    }
    let cf_path = obuntu_abi_darwin::cf_extra::cf_url_copy_file_system_path(url, 0);
    if !cf_path.is_null() {
        let s = nsstring_to_string(cf_path);
        obuntu_abi_darwin::sysctl::cf_release(cf_path);
        return s;
    }
    None
}

extern "C" fn url_with_str(_cls: *const ObjcClass, _sel: *const c_char, s: *const c_void) -> *mut c_void {
    let Some(raw) = nsstring_to_string(s) else { return std::ptr::null_mut() };
    nsurl_from_string(&raw)
}
extern "C" fn url_with_str_rel(
    cls: *const ObjcClass,
    _sel: *const c_char,
    s: *const c_void,
    base: *const c_void,
) -> *mut c_void {
    let Some(raw) = nsstring_to_string(s) else { return std::ptr::null_mut() };
    alloc_with_payload(cls, resolve_relative_url(&raw, base))
}
extern "C" fn url_init_with_str(obj: *mut c_void, _sel: *const c_char, s: *const c_void) -> *mut c_void {
    let Some(raw) = nsstring_to_string(s) else { return std::ptr::null_mut() };
    let mut parsed = parse_url_string(&raw);
    if parsed.is_file {
        parsed.path = percent_decode_str(&parsed.path);
    }
    set_url_payload(obj, parsed)
}
extern "C" fn url_init_with_str_rel(
    obj: *mut c_void,
    _sel: *const c_char,
    s: *const c_void,
    base: *const c_void,
) -> *mut c_void {
    let Some(raw) = nsstring_to_string(s) else { return std::ptr::null_mut() };
    set_url_payload(obj, resolve_relative_url(&raw, base))
}
extern "C" fn url_file_with_path(_cls: *const ObjcClass, _sel: *const c_char, p: *const c_void) -> *mut c_void {
    let Some(path) = nsstring_to_string(p) else { return std::ptr::null_mut() };
    nsurl_file_path(&path)
}
extern "C" fn url_init_file_with_path(obj: *mut c_void, _sel: *const c_char, p: *const c_void) -> *mut c_void {
    let Some(path) = nsstring_to_string(p) else { return std::ptr::null_mut() };
    set_url_payload(obj, make_file_url_data(&path))
}
extern "C" fn url_init_file_with_path_dir(
    obj: *mut c_void,
    sel: *const c_char,
    p: *const c_void,
    _is_dir: bool,
) -> *mut c_void {
    url_init_file_with_path(obj, sel, p)
}
extern "C" fn url_abs_str(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    if let Some(u) = unsafe { payload_ref::<UrlData>(obj) } {
        return nsstring_from_str(&u.raw);
    }
    if let Some(p) = nsurl_to_path(obj) {
        return nsstring_from_str(&format!("file://{}", percent_encode_file_path(&p)));
    }
    nsstring_from_str("")
}
extern "C" fn url_scheme(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_from_str(&unsafe { payload_ref::<UrlData>(obj) }.map(|u| u.scheme.clone()).unwrap_or_else(|| "file".into()))
}
extern "C" fn url_host(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_from_str(&unsafe { payload_ref::<UrlData>(obj) }.map(|u| u.host.clone()).unwrap_or_default())
}
extern "C" fn url_path(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_from_str(&nsurl_to_path(obj).unwrap_or_default())
}
extern "C" fn url_query(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_from_str(&unsafe { payload_ref::<UrlData>(obj) }.map(|u| u.query.clone()).unwrap_or_default())
}
extern "C" fn url_is_file(obj: *const c_void, _sel: *const c_char) -> bool {
    unsafe { payload_ref::<UrlData>(obj) }.is_some_and(|u| u.is_file)
}
extern "C" fn url_appending_path(obj: *const c_void, _sel: *const c_char, comp: *const c_void) -> *mut c_void {
    let Some(mut base) = url_data_from_obj(obj) else { return std::ptr::null_mut() };
    let add = nsstring_to_string(comp).unwrap_or_default();
    let part = add.trim_start_matches('/');
    if !part.is_empty() {
        let b = base.path.trim_end_matches('/');
        base.path = if b.is_empty() { format!("/{part}") } else { format!("{b}/{part}") };
        base.raw = if base.is_file {
            format!("file://{}", percent_encode_file_path(&base.path))
        } else {
            format_url_parts(&base)
        };
    }
    alloc_with_payload(*NS_URL_CLS.get().unwrap() as *const ObjcClass, base)
}
extern "C" fn url_appending_path_dir(obj: *const c_void, sel: *const c_char, comp: *const c_void, _is_dir: bool) -> *mut c_void {
    url_appending_path(obj, sel, comp)
}
extern "C" fn url_deleting_last(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let p = nsurl_to_path(obj).unwrap_or_else(|| "/".into());
    let parent = std::path::Path::new(&p).parent().and_then(|s| s.to_str()).unwrap_or("/");
    nsurl_file_path(parent)
}
extern "C" fn url_last_comp(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let p = nsurl_to_path(obj).unwrap_or_default();
    let last = std::path::Path::new(&p).file_name().and_then(|s| s.to_str()).unwrap_or("");
    nsstring_from_str(last)
}
extern "C" fn url_file_with_path_dir(_cls: *const ObjcClass, _sel: *const c_char, p: *const c_void, _is_dir: bool) -> *mut c_void {
    let Some(path) = nsstring_to_string(p) else { return std::ptr::null_mut() };
    nsurl_file_path(&path)
}
fn resolve_fs_rep_url(path: *const c_char, base_url: *const c_void) -> Option<UrlData> {
    if (path as usize) < 0x1000 {
        return None;
    }
    let raw = unsafe { CStr::from_ptr(path).to_string_lossy() };
    let full_path = if raw.starts_with('/') || base_url.is_null() {
        raw.into_owned()
    } else if let Some(base_path) = nsurl_to_path(base_url) {
        let trimmed_base = base_path.trim_end_matches('/');
        if trimmed_base.is_empty() {
            format!("/{raw}")
        } else {
            format!("{trimmed_base}/{raw}")
        }
    } else {
        raw.into_owned()
    };
    Some(make_file_url_data(&full_path))
}
extern "C" fn url_file_with_fs_rep(
    cls: *const ObjcClass,
    _sel: *const c_char,
    path: *const c_char,
    _is_dir: bool,
    base_url: *const c_void,
) -> *mut c_void {
    let Some(data) = resolve_fs_rep_url(path, base_url) else {
        return std::ptr::null_mut();
    };
    alloc_with_payload(cls, data)
}
extern "C" fn url_init_file_with_fs_rep(
    obj: *mut c_void,
    _sel: *const c_char,
    path: *const c_char,
    _is_dir: bool,
    base_url: *const c_void,
) -> *mut c_void {
    let Some(data) = resolve_fs_rep_url(path, base_url) else {
        return std::ptr::null_mut();
    };
    set_url_payload(obj, data)
}
extern "C" fn url_fs_rep(obj: *const c_void, _sel: *const c_char) -> *const c_char {
    let p = nsurl_to_path(obj).unwrap_or_default();
    let s = nsstring_from_str(&p);
    obuntu_abi_objc::runtime::objc_msgSend(s, obuntu_abi_objc::selector::intern_sel("UTF8String"), 0, 0, 0, 0) as *const c_char
}
extern "C" fn url_self(obj: *mut c_void, _sel: *const c_char) -> *mut c_void { obj }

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
    unsafe { payload_ref::<UrlData>(url) }.map(|u| u.raw.clone())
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
        _ => return None,
    };
    Some((computed, true))
}

extern "C" fn url_set_resource_value(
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

extern "C" fn url_set_resource_values(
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

extern "C" fn url_get_resource_value(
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
    let resolved = resolve_url_resource_value(obj, &k).map(|(p, _)| p).unwrap_or(std::ptr::null_mut());
    if !val_out.is_null() {
        unsafe { *val_out = resolved; }
    }
    true
}

extern "C" fn url_resource_values_for_keys(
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

extern "C" fn urlcomp_with_str(cls: *const ObjcClass, _sel: *const c_char, s: *const c_void) -> *mut c_void {
    alloc_with_payload(cls, Mutex::new(parse_url_string(&nsstring_to_string(s).unwrap_or_default())))
}
extern "C" fn urlcomp_get_scheme(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_from_str(&unsafe { payload_ref::<Mutex<UrlData>>(obj) }.map(|m| m.lock().unwrap().scheme.clone()).unwrap_or_default())
}
extern "C" fn urlcomp_set_scheme(obj: *mut c_void, _sel: *const c_char, v: *const c_void) {
    if let Some(m) = unsafe { payload_ref::<Mutex<UrlData>>(obj) } { m.lock().unwrap().scheme = nsstring_to_string(v).unwrap_or_default(); }
}
extern "C" fn urlcomp_get_host(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_from_str(&unsafe { payload_ref::<Mutex<UrlData>>(obj) }.map(|m| m.lock().unwrap().host.clone()).unwrap_or_default())
}
extern "C" fn urlcomp_set_host(obj: *mut c_void, _sel: *const c_char, v: *const c_void) {
    if let Some(m) = unsafe { payload_ref::<Mutex<UrlData>>(obj) } { m.lock().unwrap().host = nsstring_to_string(v).unwrap_or_default(); }
}
extern "C" fn urlcomp_get_path(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_from_str(&unsafe { payload_ref::<Mutex<UrlData>>(obj) }.map(|m| m.lock().unwrap().path.clone()).unwrap_or_default())
}
extern "C" fn urlcomp_set_path(obj: *mut c_void, _sel: *const c_char, v: *const c_void) {
    if let Some(m) = unsafe { payload_ref::<Mutex<UrlData>>(obj) } { m.lock().unwrap().path = nsstring_to_string(v).unwrap_or_default(); }
}
extern "C" fn urlcomp_get_query(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_from_str(&unsafe { payload_ref::<Mutex<UrlData>>(obj) }.map(|m| m.lock().unwrap().query.clone()).unwrap_or_default())
}
extern "C" fn urlcomp_set_query(obj: *mut c_void, _sel: *const c_char, v: *const c_void) {
    if let Some(m) = unsafe { payload_ref::<Mutex<UrlData>>(obj) } { m.lock().unwrap().query = nsstring_to_string(v).unwrap_or_default(); }
}
extern "C" fn urlcomp_to_url(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let Some(m) = (unsafe { payload_ref::<Mutex<UrlData>>(obj) }) else { return std::ptr::null_mut() };
    let mut u = m.lock().unwrap().clone();
    u.raw = format_url_parts(&u);
    alloc_with_payload(*NS_URL_CLS.get().unwrap() as *const ObjcClass, u)
}

fn now_unix_secs() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

pub fn ns_date_class() -> *const ObjcClass {
    *NS_DATE_CLS.get().unwrap() as *const ObjcClass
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
extern "C" fn date_now(cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    alloc_with_payload(cls, now_unix_secs() - APPLE_REF_EPOCH_OFFSET)
}
extern "C" fn date_since_1970(cls: *const ObjcClass, _sel: *const c_char, secs: f64) -> *mut c_void {
    alloc_with_payload(cls, secs - APPLE_REF_EPOCH_OFFSET)
}
extern "C" fn date_since_ref(cls: *const ObjcClass, _sel: *const c_char, secs: f64) -> *mut c_void {
    alloc_with_payload(cls, secs)
}
extern "C" fn date_since_now(cls: *const ObjcClass, _sel: *const c_char, delta: f64) -> *mut c_void {
    alloc_with_payload(cls, now_unix_secs() - APPLE_REF_EPOCH_OFFSET + delta)
}
extern "C" fn date_distant_future(cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    alloc_with_payload(cls, 63_113_904_000.0f64) // ~year 4001
}
extern "C" fn date_distant_past(cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    alloc_with_payload(cls, -63_114_076_800.0f64) // ~year 0001
}
extern "C" fn date_get_1970(obj: *const c_void, _sel: *const c_char) -> f64 {
    unsafe { payload_ref::<f64>(obj) }.copied().unwrap_or(0.0) + APPLE_REF_EPOCH_OFFSET
}
extern "C" fn date_get_ref(obj: *const c_void, _sel: *const c_char) -> f64 {
    unsafe { payload_ref::<f64>(obj) }.copied().unwrap_or(0.0)
}
extern "C" fn date_get_diff(obj: *const c_void, _sel: *const c_char, other: *const c_void) -> f64 {
    unsafe { payload_ref::<f64>(obj) }.copied().unwrap_or(0.0)
        - unsafe { payload_ref::<f64>(other) }.copied().unwrap_or(0.0)
}

fn nsurl_payload_path_hook(url: *const c_void) -> Option<String> {
    unsafe { payload_ref::<UrlData>(url) }.map(|u| u.path.clone())
}

pub fn register_url_date_classes() {
    obuntu_abi_darwin::cf::register_nsurl_path_hook(nsurl_payload_path_hook);
    let url = define_class::<UrlData>("NSURL", std::ptr::null());
    add_class_method(url, "URLWithString:", url_with_str as *const c_void);
    add_class_method(url, "URLWithString:relativeToURL:", url_with_str_rel as *const c_void);
    add_class_method(url, "fileURLWithPath:", url_file_with_path as *const c_void);
    add_class_method(url, "fileURLWithPath:isDirectory:", url_file_with_path_dir as *const c_void);
    add_class_method(url, "fileURLWithFileSystemRepresentation:isDirectory:relativeToURL:", url_file_with_fs_rep as *const c_void);
    add_method(url, "initWithString:", url_init_with_str as *const c_void);
    add_method(url, "initWithString:relativeToURL:", url_init_with_str_rel as *const c_void);
    add_method(url, "initFileURLWithPath:", url_init_file_with_path as *const c_void);
    add_method(url, "initFileURLWithPath:isDirectory:", url_init_file_with_path_dir as *const c_void);
    add_method(url, "initFileURLWithFileSystemRepresentation:isDirectory:relativeToURL:", url_init_file_with_fs_rep as *const c_void);
    add_method(url, "absoluteString", url_abs_str as *const c_void);
    add_method(url, "relativeString", url_abs_str as *const c_void);
    add_method(url, "absoluteURL", url_self as *const c_void);
    add_method(url, "standardizedURL", url_self as *const c_void);
    add_method(url, "scheme", url_scheme as *const c_void);
    add_method(url, "host", url_host as *const c_void);
    add_method(url, "path", url_path as *const c_void);
    add_method(url, "query", url_query as *const c_void);
    add_method(url, "isFileURL", url_is_file as *const c_void);
    add_method(url, "URLByAppendingPathComponent:", url_appending_path as *const c_void);
    add_method(url, "URLByAppendingPathComponent:isDirectory:", url_appending_path_dir as *const c_void);
    add_method(url, "URLByDeletingLastPathComponent", url_deleting_last as *const c_void);
    add_method(url, "lastPathComponent", url_last_comp as *const c_void);
    add_method(url, "fileSystemRepresentation", url_fs_rep as *const c_void);
    add_method(url, "setResourceValue:forKey:error:", url_set_resource_value as *const c_void);
    add_method(url, "setResourceValues:error:", url_set_resource_values as *const c_void);
    add_method(url, "getResourceValue:forKey:error:", url_get_resource_value as *const c_void);
    add_method(url, "resourceValuesForKeys:error:", url_resource_values_for_keys as *const c_void);
    let _ = NS_URL_CLS.set(url as usize);

    let comp = define_class::<Mutex<UrlData>>("NSURLComponents", std::ptr::null());
    add_class_method(comp, "componentsWithString:", urlcomp_with_str as *const c_void);
    add_method(comp, "scheme", urlcomp_get_scheme as *const c_void);
    add_method(comp, "setScheme:", urlcomp_set_scheme as *const c_void);
    add_method(comp, "host", urlcomp_get_host as *const c_void);
    add_method(comp, "setHost:", urlcomp_set_host as *const c_void);
    add_method(comp, "path", urlcomp_get_path as *const c_void);
    add_method(comp, "setPath:", urlcomp_set_path as *const c_void);
    add_method(comp, "query", urlcomp_get_query as *const c_void);
    add_method(comp, "setQuery:", urlcomp_set_query as *const c_void);
    add_method(comp, "URL", urlcomp_to_url as *const c_void);
    let _ = NS_URL_COMP_CLS.set(comp as usize);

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
