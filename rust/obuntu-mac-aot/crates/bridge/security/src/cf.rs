//! Reading the values apps pass in and building the ones they get back.
//!
//! An app may hand Security either CoreFoundation objects or Foundation ones (a Swift
//! dictionary is an `NSDictionary`), so every reader accepts both. Results are
//! CoreFoundation objects, as the C API documents.

use obuntu_abi_darwin::cf::{self, K_CF_BOOLEAN_FALSE, K_CF_BOOLEAN_TRUE};
use obuntu_abi_darwin::cf_extra::{self, K_CF_TYPE_ARRAY_CALLBACKS, K_CF_TYPE_DICT_KEY_CALLBACKS, K_CF_TYPE_DICT_VALUE_CALLBACKS};
use obuntu_abi_darwin::{cf_fd, sysctl};
use obuntu_abi_foundation::{collections, strings, values};
use obuntu_abi_objc::{dispatch, runtime, selector};
use obuntu_macho::PlistValue;
use std::ffi::{c_char, c_void, CString};

pub type CFRef = *const c_void;

/// Seconds between the Unix epoch and CoreFoundation's (2001-01-01).
pub const APPLE_EPOCH: f64 = 978_307_200.0;

fn usable(p: CFRef) -> bool {
    p as usize >= 0x1000 && p as usize & 7 == 0
}

pub fn retain(p: CFRef) -> CFRef {
    if !p.is_null() {
        sysctl::cf_retain(p as *mut c_void);
    }
    p
}

pub fn release(p: CFRef) {
    if !p.is_null() {
        sysctl::cf_release(p as *mut c_void);
    }
}

// --- Building ---

pub fn string(s: &str) -> CFRef {
    let text = CString::new(s.replace('\0', "")).expect("NULs removed");
    sysctl::cf_string_create_with_cstr(std::ptr::null(), text.as_ptr(), 0x0800_0100)
}

pub fn data(bytes: &[u8]) -> CFRef {
    sysctl::cf_data_create(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize)
}

pub fn number(n: i64) -> CFRef {
    cf::cf_number_create(std::ptr::null(), 4, &n as *const i64 as CFRef)
}

pub fn boolean(b: bool) -> CFRef {
    if b { K_CF_BOOLEAN_TRUE.0 } else { K_CF_BOOLEAN_FALSE.0 }
}

/// A CFDate from seconds since the CoreFoundation epoch.
pub fn date(absolute: f64) -> CFRef {
    cf_fd::cf_date_create(std::ptr::null(), absolute)
}

/// A CFArray retaining `items`; the caller keeps its own references.
pub fn array(items: &[CFRef]) -> CFRef {
    let list = cf::cf_array_create_mutable(std::ptr::null(), items.len() as isize, &K_CF_TYPE_ARRAY_CALLBACKS as *const _ as CFRef);
    for &item in items {
        cf::cf_array_append_value(list, item);
    }
    list
}

/// A CFArray that takes over the references in `items`.
pub fn array_owned(items: Vec<CFRef>) -> CFRef {
    let list = array(&items);
    items.into_iter().for_each(release);
    list
}

pub fn url(path: &str) -> CFRef {
    cf::cf_url_create_from_fs_rep(std::ptr::null(), path.as_ptr(), path.len() as isize, false)
}

/// A CFMutableDictionary with CoreFoundation keys and values.
pub struct Dict(pub CFRef);

impl Dict {
    pub fn new() -> Dict {
        Dict(cf::cf_dict_create_mutable(
            std::ptr::null(),
            0,
            &K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as CFRef,
            &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as CFRef,
        ))
    }

    /// Stores `value`, which the caller still owns.
    pub fn set(&self, key: &str, value: CFRef) -> &Dict {
        let key = string(key);
        cf::cf_dict_set_value(self.0 as *mut c_void, key, value);
        release(key);
        self
    }

    /// Stores `value` and gives up the caller's reference to it.
    pub fn put(&self, key: &str, value: CFRef) -> &Dict {
        self.set(key, value);
        release(value);
        self
    }
}

impl Default for Dict {
    fn default() -> Self {
        Self::new()
    }
}

fn base64(text: &[u8]) -> Vec<u8> {
    let (mut out, mut bits, mut count) = (Vec::with_capacity(text.len() * 3 / 4), 0u32, 0);
    for &c in text {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        bits = (bits << 6) | v as u32;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    out
}

fn decode_data(value: &mut PlistValue) {
    match value {
        PlistValue::Data(d) => *d = base64(d),
        PlistValue::Array(items) => items.iter_mut().for_each(decode_data),
        PlistValue::Dict(entries) => entries.values_mut().for_each(decode_data),
        _ => {}
    }
}

/// An XML or binary property list with its `<data>` decoded. The XML reader this crate uses
/// has returned the base64 text as it stood; a probe tells whether it still does.
pub fn parse_plist(bytes: &[u8]) -> Option<PlistValue> {
    let mut value = obuntu_macho::plist::parse_plist(bytes).ok()?;
    static RAW: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let raw = *RAW.get_or_init(|| {
        matches!(obuntu_macho::plist::parse_plist(b"<plist><data>AAAA</data></plist>"), Ok(PlistValue::Data(d)) if d == b"AAAA")
    });
    if raw && !bytes.starts_with(b"bplist00") {
        decode_data(&mut value);
    }
    Some(value)
}

/// A property list as CoreFoundation objects.
pub fn plist(value: &PlistValue) -> CFRef {
    match value {
        PlistValue::String(s) => string(s),
        PlistValue::Integer(n) => number(*n),
        PlistValue::Real(f) => cf::cf_number_create(std::ptr::null(), 6, f as *const f64 as CFRef),
        PlistValue::Bool(b) => boolean(*b),
        PlistValue::Data(d) => data(d),
        PlistValue::Array(items) => array_owned(items.iter().map(plist).collect()),
        PlistValue::Dict(entries) => {
            let dict = Dict::new();
            for (k, v) in entries {
                dict.put(k, plist(v));
            }
            dict.0
        }
    }
}

// --- Reading ---

fn type_of(p: CFRef) -> usize {
    cf_extra::cf_get_type_id(p)
}

pub fn read_string(p: CFRef) -> Option<String> {
    if !usable(p) {
        return None;
    }
    match type_of(p) {
        cf_extra::CF_TYPE_ID_STRING => {}
        // Not a CoreFoundation object: an `NSString` instance, perhaps.
        0 => return strings::nsstring_to_string(p),
        _ => return None,
    }
    for size in [256, 16 * 1024, 1024 * 1024] {
        let mut buf = vec![0u8; size];
        if cf_extra::cf_string_get_cstring(p, buf.as_mut_ptr() as *mut c_char, size as isize, 0x0800_0100) {
            let end = buf.iter().position(|&b| b == 0).unwrap_or(0);
            buf.truncate(end);
            return String::from_utf8(buf).ok();
        }
    }
    None
}

pub fn read_data(p: CFRef) -> Option<Vec<u8>> {
    if !usable(p) {
        return None;
    }
    if type_of(p) == cf_extra::CF_TYPE_ID_DATA {
        let n = sysctl::cf_data_get_length(p);
        if n <= 0 {
            return Some(Vec::new());
        }
        let bytes = sysctl::cf_data_get_byte_ptr(p);
        return Some(unsafe { std::slice::from_raw_parts(bytes, n as usize) }.to_vec());
    }
    if type_of(p) != 0 {
        return None;
    }
    values::nsdata_to_vec(p)
}

pub fn read_number(p: CFRef) -> Option<i64> {
    if !usable(p) {
        return None;
    }
    match type_of(p) {
        cf_extra::CF_TYPE_ID_NUMBER => {
            let mut n = 0i64;
            cf::cf_number_get_value(p, 4, &mut n as *mut i64 as *mut c_void).then_some(n)
        }
        cf_extra::CF_TYPE_ID_BOOLEAN => Some(cf::cf_boolean_get_value(p) as i64),
        0 => values::nsnumber_to_val(p).map(|v| match v {
            values::NumberVal::Int(i) => i,
            values::NumberVal::UInt(u) => u as i64,
            values::NumberVal::Double(d) => d as i64,
            values::NumberVal::Bool(b) => b as i64,
        }),
        _ => None,
    }
}

/// The value of a boolean proper (a CFBoolean or a boolean NSNumber), not of any number.
pub fn read_boolean(p: CFRef) -> Option<bool> {
    if !usable(p) {
        return None;
    }
    match type_of(p) {
        cf_extra::CF_TYPE_ID_BOOLEAN => Some(cf::cf_boolean_get_value(p)),
        0 => match values::nsnumber_to_val(p)? {
            values::NumberVal::Bool(b) => Some(b),
            _ => None,
        },
        _ => None,
    }
}

pub fn read_bool(p: CFRef) -> bool {
    read_number(p).is_some_and(|n| n != 0)
}

pub fn read_date(p: CFRef) -> Option<f64> {
    (usable(p) && type_of(p) == cf_extra::CF_TYPE_ID_DATE).then(|| cf_fd::cf_date_get_absolute_time(p))
}

pub fn is_array(p: CFRef) -> bool {
    read_array(p).is_some()
}

pub fn read_array(p: CFRef) -> Option<Vec<CFRef>> {
    if !usable(p) {
        return None;
    }
    match type_of(p) {
        cf_extra::CF_TYPE_ID_ARRAY => Some((0..cf::cf_array_get_count(p)).map(|i| cf::cf_array_get_value_at_index(p, i)).collect()),
        0 => collections::nsarray_to_vec(p).map(|v| v.into_iter().map(|p| p as CFRef).collect()),
        _ => None,
    }
}

/// The entries of a dictionary with string keys.
pub fn read_dict(p: CFRef) -> Option<Vec<(String, CFRef)>> {
    if !usable(p) {
        return None;
    }
    let pairs: Vec<(CFRef, CFRef)> = match type_of(p) {
        cf_extra::CF_TYPE_ID_DICTIONARY => {
            let n = cf::cf_dict_get_count(p).max(0) as usize;
            let (mut keys, mut vals) = (vec![std::ptr::null(); n], vec![std::ptr::null(); n]);
            cf_extra::cf_dictionary_get_keys_and_values(p, keys.as_mut_ptr(), vals.as_mut_ptr());
            keys.into_iter().zip(vals).collect()
        }
        0 => collections::nsdict_to_pairs(p)?.into_iter().map(|(k, v)| (k as CFRef, v as CFRef)).collect(),
        _ => return None,
    };
    Some(pairs.into_iter().filter_map(|(k, v)| Some((read_string(k)?, v))).collect())
}

/// The value of `key`, or null.
pub fn get(dict: CFRef, key: &str) -> CFRef {
    if usable(dict) && type_of(dict) == cf_extra::CF_TYPE_ID_DICTIONARY {
        let k = string(key);
        let v = cf::cf_dict_get_value(dict, k);
        release(k);
        return v;
    }
    read_dict(dict).and_then(|d| d.into_iter().find(|(k, _)| k == key)).map_or(std::ptr::null(), |(_, v)| v)
}

// --- Errors ---

pub fn send(object: CFRef, name: &str, a: usize, b: usize, c: usize) -> u64 {
    let name = CString::new(name).expect("selector");
    dispatch::objc_msgSend(object as *mut c_void, selector::sel_registerName(name.as_ptr()), a, b, c, 0) as u64
}

/// The `NSError` class, once Foundation has registered it.
pub fn error_class() -> CFRef {
    runtime::objc_getClass(c"NSError".as_ptr()) as CFRef
}

/// An `NSError` in `NSOSStatusErrorDomain` (the bridged form of a CFError), owned by the caller.
pub fn new_error(code: i64, message: &str) -> CFRef {
    let class = error_class();
    if class.is_null() {
        return std::ptr::null();
    }
    let domain = strings::nsstring_from_str("NSOSStatusErrorDomain");
    let key = strings::nsstring_from_str("NSLocalizedDescription");
    let text = strings::nsstring_from_str(message);
    let info = collections::nsdict_from_pairs(vec![(key, text)]);
    let error = send(class, "errorWithDomain:code:userInfo:", domain as usize, code as usize, info as usize) as *mut c_void;
    let error = dispatch::objc_retain(error);
    for p in [domain, key, text, info] {
        dispatch::objc_release(p);
    }
    error
}

/// Fills a `CFErrorRef *` out parameter; the slot may be null.
pub fn set_error(slot: *mut CFRef, code: i64, message: &str) {
    if !slot.is_null() {
        unsafe { *slot = new_error(code, message) };
    }
}

/// Stores a result into an out parameter, releasing it if the caller passed none.
pub fn give(slot: *mut CFRef, value: CFRef) {
    if slot.is_null() {
        release(value);
    } else {
        unsafe { *slot = value };
    }
}
