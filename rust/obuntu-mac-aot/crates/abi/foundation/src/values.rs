//! Foundation value & buffer classes: `NSNumber`, `NSData`, `NSMutableData`.

use crate::payload::{
    add_class_method, add_method, alloc_with_payload, define_class, payload_init_if_null,
    payload_ref,
};
use crate::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::runtime::{is_objc_instance, objc_opt_isKindOfClass, object_getClass, ObjcClass};
use std::ffi::{c_char, c_void};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Copy)]
pub enum NumberVal {
    Int(i64),
    UInt(u64),
    Double(f64),
    Bool(bool),
}

impl Default for NumberVal {
    fn default() -> Self { Self::Int(0) }
}

impl NumberVal {
    pub(crate) fn as_i64(self) -> i64 {
        match self {
            Self::Int(v) => v,
            Self::UInt(v) => v as i64,
            Self::Double(v) => v as i64,
            Self::Bool(v) => i64::from(v),
        }
    }
    pub(crate) fn as_u64(self) -> u64 {
        match self {
            Self::Int(v) => v as u64,
            Self::UInt(v) => v,
            Self::Double(v) => v as u64,
            Self::Bool(v) => u64::from(v),
        }
    }
    pub(crate) fn as_f64(self) -> f64 {
        match self {
            Self::Int(v) => v as f64,
            Self::UInt(v) => v as f64,
            Self::Double(v) => v,
            Self::Bool(v) => if v { 1.0 } else { 0.0 },
        }
    }
    pub(crate) fn as_bool(self) -> bool {
        match self {
            Self::Int(v) => v != 0,
            Self::UInt(v) => v != 0,
            Self::Double(v) => v != 0.0,
            Self::Bool(v) => v,
        }
    }
}

static NS_NUMBER_CLS: OnceLock<usize> = OnceLock::new();
static NS_CONST_INT_NUM_CLS: OnceLock<usize> = OnceLock::new();
static NS_CONST_DOUBLE_NUM_CLS: OnceLock<usize> = OnceLock::new();
static NS_DATA_CLS: OnceLock<usize> = OnceLock::new();
static NS_MDATA_CLS: OnceLock<usize> = OnceLock::new();

pub fn ns_number_class() -> *const ObjcClass { *NS_NUMBER_CLS.get().unwrap() as *const ObjcClass }
pub fn ns_const_int_number_class() -> *const ObjcClass {
    NS_CONST_INT_NUM_CLS.get().copied().unwrap_or(0) as *const ObjcClass
}
pub fn ns_const_double_number_class() -> *const ObjcClass {
    NS_CONST_DOUBLE_NUM_CLS.get().copied().unwrap_or(0) as *const ObjcClass
}
pub fn ns_data_class() -> *const ObjcClass { *NS_DATA_CLS.get().unwrap() as *const ObjcClass }
pub fn ns_mdata_class() -> *const ObjcClass { *NS_MDATA_CLS.get().unwrap() as *const ObjcClass }

/// Extract a `NumberVal` from either a heap-allocated `NSNumber` (or subclass)
/// or a Clang-emitted static Mach-O `NSConstantIntegerNumber` / `NSConstantDoubleNumber`.
pub fn nsnumber_to_val(obj: *const c_void) -> Option<NumberVal> {
    let addr = obj as usize;
    if addr < 0x1000 || (addr & 7) != 0 {
        return None;
    }
    let num_cls = NS_NUMBER_CLS.get().copied().unwrap_or(0) as *const ObjcClass;
    if num_cls.is_null() || !objc_opt_isKindOfClass(obj, num_cls) {
        return None;
    }
    if let Some(n) = unsafe { payload_ref::<NumberVal>(obj) } {
        return Some(*n);
    }
    if !is_objc_instance(obj) {
        let cls = object_getClass(obj);
        if !cls.is_null() && cls == ns_const_int_number_class() {
            // Apple Clang ABI: { Class isa; const char *encoding; long long value; }
            let enc_ptr = unsafe { *((addr + 8) as *const *const c_char) };
            let raw = unsafe { *((addr + 16) as *const i64) };
            let enc = if (enc_ptr as usize) >= 0x1000 {
                unsafe { *enc_ptr as u8 }
            } else {
                b'q'
            };
            return Some(match enc {
                b'B' => NumberVal::Bool(raw != 0),
                b'Q' | b'I' | b'S' | b'C' | b'L' => NumberVal::UInt(raw as u64),
                _ => NumberVal::Int(raw),
            });
        }
        if !cls.is_null() && cls == ns_const_double_number_class() {
            // Apple Clang ABI: { Class isa; double value; }
            let val = unsafe { *((addr + 8) as *const f64) };
            return Some(NumberVal::Double(val));
        }
    }
    None
}

pub fn nsnumber_int(v: i64) -> *mut c_void { alloc_with_payload(ns_number_class(), NumberVal::Int(v)) }
pub fn nsnumber_double(v: f64) -> *mut c_void { alloc_with_payload(ns_number_class(), NumberVal::Double(v)) }
pub fn nsnumber_bool(v: bool) -> *mut c_void { alloc_with_payload(ns_number_class(), NumberVal::Bool(v)) }

extern "C" fn num_with_int(cls: *const ObjcClass, _sel: *const c_char, v: i64) -> *mut c_void {
    alloc_with_payload(cls, NumberVal::Int(v))
}
extern "C" fn num_with_uint(cls: *const ObjcClass, _sel: *const c_char, v: u64) -> *mut c_void {
    alloc_with_payload(cls, NumberVal::UInt(v))
}
extern "C" fn num_with_double(cls: *const ObjcClass, _sel: *const c_char, v: f64) -> *mut c_void {
    alloc_with_payload(cls, NumberVal::Double(v))
}
extern "C" fn num_with_float(cls: *const ObjcClass, _sel: *const c_char, v: f32) -> *mut c_void {
    alloc_with_payload(cls, NumberVal::Double(v as f64))
}
extern "C" fn num_with_bool(cls: *const ObjcClass, _sel: *const c_char, v: bool) -> *mut c_void {
    alloc_with_payload(cls, NumberVal::Bool(v))
}
extern "C" fn num_int_val(obj: *const c_void, _sel: *const c_char) -> i64 {
    nsnumber_to_val(obj).map(|n| n.as_i64()).unwrap_or(0)
}
extern "C" fn num_uint_val(obj: *const c_void, _sel: *const c_char) -> u64 {
    nsnumber_to_val(obj).map(|n| n.as_u64()).unwrap_or(0)
}
/// `-objCType`: the `@encode` of the stored value (`BOOL` numbers report `c`, as on macOS).
extern "C" fn num_objc_type(obj: *const c_void, _sel: *const c_char) -> *const c_char {
    match nsnumber_to_val(obj) {
        Some(NumberVal::UInt(_)) => c"Q".as_ptr(),
        Some(NumberVal::Double(_)) => c"d".as_ptr(),
        Some(NumberVal::Bool(_)) => c"c".as_ptr(),
        _ => c"q".as_ptr(),
    }
}
/// `-getValue:` writes the value in its `objCType` representation.
extern "C" fn num_get_value(obj: *const c_void, _sel: *const c_char, out: *mut u8) {
    if out.is_null() {
        return;
    }
    unsafe {
        match nsnumber_to_val(obj) {
            Some(NumberVal::UInt(v)) => (out as *mut u64).write_unaligned(v),
            Some(NumberVal::Double(v)) => (out as *mut f64).write_unaligned(v),
            Some(NumberVal::Bool(v)) => *out = v as u8,
            Some(NumberVal::Int(v)) => (out as *mut i64).write_unaligned(v),
            None => {}
        }
    }
}
extern "C" fn num_double_val(obj: *const c_void, _sel: *const c_char) -> f64 {
    nsnumber_to_val(obj).map(|n| n.as_f64()).unwrap_or(0.0)
}
extern "C" fn num_float_val(obj: *const c_void, _sel: *const c_char) -> f32 {
    nsnumber_to_val(obj).map(|n| n.as_f64() as f32).unwrap_or(0.0)
}
extern "C" fn num_bool_val(obj: *const c_void, _sel: *const c_char) -> bool {
    nsnumber_to_val(obj).map(|n| n.as_bool()).unwrap_or(false)
}
extern "C" fn num_str_val(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let s = match nsnumber_to_val(obj).unwrap_or_default() {
        NumberVal::Int(v) => v.to_string(),
        NumberVal::UInt(v) => v.to_string(),
        NumberVal::Double(v) => v.to_string(),
        NumberVal::Bool(v) => if v { "1".into() } else { "0".into() },
    };
    nsstring_from_str(&s)
}
extern "C" fn num_is_equal(obj: *const c_void, _sel: *const c_char, other: *const c_void) -> bool {
    match (nsnumber_to_val(obj), nsnumber_to_val(other)) {
        (Some(a), Some(b)) => a.as_f64() == b.as_f64(),
        _ => false,
    }
}

// --- NSData / NSMutableData ---

#[derive(Default)]
pub struct DataPayload(pub Mutex<Vec<u8>>);

extern "C" fn data_copy(obj: *const c_void, _: *const c_char) -> *mut c_void {
    nsdata_from_bytes(&nsdata_to_vec(obj).unwrap_or_default())
}
extern "C" fn data_mutable_copy(obj: *const c_void, _: *const c_char) -> *mut c_void {
    alloc_with_payload(crate::payload::get_class("NSMutableData"), DataPayload(Mutex::new(nsdata_to_vec(obj).unwrap_or_default())))
}

pub fn nsdata_from_bytes(bytes: &[u8]) -> *mut c_void {
    alloc_with_payload(ns_data_class(), DataPayload(Mutex::new(bytes.to_vec())))
}

pub fn nsdata_to_vec(obj: *const c_void) -> Option<Vec<u8>> {
    let data_cls = NS_DATA_CLS.get().copied().unwrap_or(0) as *const ObjcClass;
    if data_cls.is_null() || !objc_opt_isKindOfClass(obj, data_cls) {
        return None;
    }
    unsafe { payload_ref::<DataPayload>(obj) }.map(|d| d.0.lock().unwrap().clone())
}

extern "C" fn data_cls_empty(cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    alloc_with_payload(cls, DataPayload::default())
}
extern "C" fn data_cls_with_bytes(cls: *const ObjcClass, _sel: *const c_char, ptr: *const u8, len: usize) -> *mut c_void {
    let bytes = if ptr.is_null() || len == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len).to_vec() }
    };
    alloc_with_payload(cls, DataPayload(Mutex::new(bytes)))
}
extern "C" fn data_cls_with_length(cls: *const ObjcClass, _sel: *const c_char, len: usize) -> *mut c_void {
    alloc_with_payload(cls, DataPayload(Mutex::new(vec![0u8; len])))
}
extern "C" fn data_cls_from_file(cls: *const ObjcClass, _sel: *const c_char, path_obj: *const c_void) -> *mut c_void {
    let Some(path) = nsstring_to_string(path_obj) else { return std::ptr::null_mut() };
    std::fs::read(&path).ok().map(|b| alloc_with_payload(cls, DataPayload(Mutex::new(b)))).unwrap_or(std::ptr::null_mut())
}
extern "C" fn data_init(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let _ = unsafe { payload_init_if_null::<DataPayload>(obj) };
    obj
}
extern "C" fn data_bytes(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let Some(d) = (unsafe { payload_ref::<DataPayload>(obj) }) else { return std::ptr::null_mut() };
    let mut g = d.0.lock().unwrap();
    if g.is_empty() { std::ptr::null_mut() } else { g.as_mut_ptr() as *mut c_void }
}
extern "C" fn data_get_bytes_all(obj: *const c_void, _sel: *const c_char, dst: *mut u8) {
    if dst.is_null() { return; }
    let Some(d) = (unsafe { payload_ref::<DataPayload>(obj) }) else { return };
    let g = d.0.lock().unwrap();
    if !g.is_empty() {
        unsafe { std::ptr::copy_nonoverlapping(g.as_ptr(), dst, g.len()); }
    }
}
extern "C" fn data_get_bytes_len(obj: *const c_void, _sel: *const c_char, dst: *mut u8, len: usize) {
    if dst.is_null() || len == 0 { return; }
    let Some(d) = (unsafe { payload_ref::<DataPayload>(obj) }) else { return };
    let g = d.0.lock().unwrap();
    let n = len.min(g.len());
    if n > 0 {
        unsafe { std::ptr::copy_nonoverlapping(g.as_ptr(), dst, n); }
    }
}
extern "C" fn data_get_bytes_range(
    obj: *const c_void,
    _sel: *const c_char,
    dst: *mut u8,
    loc: usize,
    len: usize,
) {
    if dst.is_null() || len == 0 { return; }
    let Some(d) = (unsafe { payload_ref::<DataPayload>(obj) }) else { return };
    let g = d.0.lock().unwrap();
    let start = loc.min(g.len());
    let end = start.saturating_add(len).min(g.len());
    let n = end - start;
    if n > 0 {
        unsafe { std::ptr::copy_nonoverlapping(g.as_ptr().add(start), dst, n); }
    }
}
extern "C" fn data_subdata_range(
    obj: *const c_void,
    _sel: *const c_char,
    loc: usize,
    len: usize,
) -> *mut c_void {
    let Some(d) = (unsafe { payload_ref::<DataPayload>(obj) }) else { return nsdata_from_bytes(&[]) };
    let g = d.0.lock().unwrap();
    let start = loc.min(g.len());
    let end = start.saturating_add(len).min(g.len());
    nsdata_from_bytes(&g[start..end])
}
extern "C" fn data_length(obj: *const c_void, _sel: *const c_char) -> usize {
    unsafe { payload_ref::<DataPayload>(obj) }.map(|d| d.0.lock().unwrap().len()).unwrap_or(0)
}
extern "C" fn data_is_equal(obj: *const c_void, _sel: *const c_char, other: *const c_void) -> bool {
    match (nsdata_to_vec(obj), nsdata_to_vec(other)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}
extern "C" fn data_append_bytes(obj: *mut c_void, _sel: *const c_char, ptr: *const u8, len: usize) {
    if ptr.is_null() || len == 0 { return; }
    if let Some(d) = unsafe { payload_ref::<DataPayload>(obj) } {
        d.0.lock().unwrap().extend_from_slice(unsafe { std::slice::from_raw_parts(ptr, len) });
    }
}
extern "C" fn data_append_data(obj: *mut c_void, _sel: *const c_char, other: *const c_void) {
    let Some(bytes) = nsdata_to_vec(other) else { return };
    if let Some(d) = unsafe { payload_ref::<DataPayload>(obj) } {
        d.0.lock().unwrap().extend_from_slice(&bytes);
    }
}
extern "C" fn data_set_length(obj: *mut c_void, _sel: *const c_char, len: usize) {
    if let Some(d) = unsafe { payload_ref::<DataPayload>(obj) } {
        d.0.lock().unwrap().resize(len, 0);
    }
}
fn decode_base64(input: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u32;
    for b in input.bytes() {
        let v = match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => continue,
        };
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    out
}

extern "C" fn data_init_with_bytes(_obj: *mut c_void, _sel: *const c_char, ptr: *const u8, len: usize) -> *mut c_void {
    if ptr.is_null() || len == 0 { return nsdata_from_bytes(&[]); }
    nsdata_from_bytes(unsafe { std::slice::from_raw_parts(ptr, len) })
}
extern "C" fn data_init_base64(_obj: *mut c_void, _sel: *const c_char, s: *const c_void, _opts: usize) -> *mut c_void {
    let Some(text) = nsstring_to_string(s) else { return std::ptr::null_mut(); };
    nsdata_from_bytes(&decode_base64(&text))
}
extern "C" fn data_cls_from_url(_cls: *const ObjcClass, _sel: *const c_char, url: *const c_void) -> *mut c_void {
    let Some(path) = crate::url_date::nsurl_to_path(url) else { return std::ptr::null_mut(); };
    match std::fs::read(&path) {
        Ok(b) => nsdata_from_bytes(&b),
        Err(_) => std::ptr::null_mut(),
    }
}
extern "C" fn data_cls_from_url_opts_err(
    _cls: *const ObjcClass,
    _sel: *const c_char,
    url: *const c_void,
    _opts: usize,
    err_out: *mut *mut c_void,
) -> *mut c_void {
    if !err_out.is_null() {
        unsafe { *err_out = std::ptr::null_mut(); }
    }
    let Some(path) = crate::url_date::nsurl_to_path(url) else {
        if !err_out.is_null() {
            unsafe { *err_out = crate::extras::nserror_new("NSCocoaErrorDomain", 260, "Invalid file URL"); }
        }
        return std::ptr::null_mut();
    };
    match std::fs::read(&path) {
        Ok(b) => nsdata_from_bytes(&b),
        Err(e) => {
            if !err_out.is_null() {
                unsafe { *err_out = crate::extras::nserror_new("NSCocoaErrorDomain", 260, &e.to_string()); }
            }
            std::ptr::null_mut()
        }
    }
}
extern "C" fn data_cls_from_file_opts_err(
    _cls: *const ObjcClass,
    _sel: *const c_char,
    path_obj: *const c_void,
    _opts: usize,
    err_out: *mut *mut c_void,
) -> *mut c_void {
    if !err_out.is_null() {
        unsafe { *err_out = std::ptr::null_mut(); }
    }
    let Some(path) = nsstring_to_string(path_obj) else {
        if !err_out.is_null() {
            unsafe { *err_out = crate::extras::nserror_new("NSCocoaErrorDomain", 260, "Invalid file path"); }
        }
        return std::ptr::null_mut();
    };
    match std::fs::read(&path) {
        Ok(b) => nsdata_from_bytes(&b),
        Err(e) => {
            if !err_out.is_null() {
                unsafe { *err_out = crate::extras::nserror_new("NSCocoaErrorDomain", 260, &e.to_string()); }
            }
            std::ptr::null_mut()
        }
    }
}
extern "C" fn data_write_to_file(obj: *const c_void, _sel: *const c_char, path_obj: *const c_void, _atomic: bool) -> bool {
    let (Some(bytes), Some(path)) = (nsdata_to_vec(obj), nsstring_to_string(path_obj)) else { return false };
    std::fs::write(&path, &bytes).is_ok()
}

pub fn register_value_classes() {
    let num = define_class::<NumberVal>("NSNumber", std::ptr::null());
    add_class_method(num, "numberWithChar:", num_with_int as *const c_void);
    add_class_method(num, "numberWithShort:", num_with_int as *const c_void);
    add_class_method(num, "numberWithInt:", num_with_int as *const c_void);
    add_class_method(num, "numberWithInteger:", num_with_int as *const c_void);
    add_class_method(num, "numberWithLong:", num_with_int as *const c_void);
    add_class_method(num, "numberWithLongLong:", num_with_int as *const c_void);
    add_class_method(num, "numberWithUnsignedChar:", num_with_uint as *const c_void);
    add_class_method(num, "numberWithUnsignedShort:", num_with_uint as *const c_void);
    add_class_method(num, "numberWithUnsignedInt:", num_with_uint as *const c_void);
    add_class_method(num, "numberWithUnsignedInteger:", num_with_uint as *const c_void);
    add_class_method(num, "numberWithUnsignedLong:", num_with_uint as *const c_void);
    add_class_method(num, "numberWithUnsignedLongLong:", num_with_uint as *const c_void);
    add_class_method(num, "numberWithDouble:", num_with_double as *const c_void);
    add_class_method(num, "numberWithFloat:", num_with_float as *const c_void);
    add_class_method(num, "numberWithBool:", num_with_bool as *const c_void);
    add_method(num, "intValue", num_int_val as *const c_void);
    add_method(num, "integerValue", num_int_val as *const c_void);
    add_method(num, "longValue", num_int_val as *const c_void);
    add_method(num, "longLongValue", num_int_val as *const c_void);
    add_method(num, "charValue", num_int_val as *const c_void);
    add_method(num, "shortValue", num_int_val as *const c_void);
    add_method(num, "unsignedCharValue", num_uint_val as *const c_void);
    add_method(num, "unsignedShortValue", num_uint_val as *const c_void);
    add_method(num, "unsignedIntValue", num_uint_val as *const c_void);
    add_method(num, "unsignedIntegerValue", num_uint_val as *const c_void);
    add_method(num, "unsignedLongValue", num_uint_val as *const c_void);
    add_method(num, "unsignedLongLongValue", num_uint_val as *const c_void);
    add_method(num, "doubleValue", num_double_val as *const c_void);
    add_method(num, "floatValue", num_float_val as *const c_void);
    add_method(num, "boolValue", num_bool_val as *const c_void);
    add_method(num, "stringValue", num_str_val as *const c_void);
    add_method(num, "description", num_str_val as *const c_void);
    add_method(num, "isEqualToNumber:", num_is_equal as *const c_void);
    add_method(num, "objCType", num_objc_type as *const c_void);
    add_method(num, "getValue:", num_get_value as *const c_void);
    add_method(num, "isEqual:", num_is_equal as *const c_void);
    let _ = NS_NUMBER_CLS.set(num as usize);

    let const_int = define_class::<NumberVal>("NSConstantIntegerNumber", num);
    let _ = NS_CONST_INT_NUM_CLS.set(const_int as usize);

    let const_dbl = define_class::<NumberVal>("NSConstantDoubleNumber", num);
    let _ = NS_CONST_DOUBLE_NUM_CLS.set(const_dbl as usize);

    let data = define_class::<DataPayload>("NSData", std::ptr::null());
    add_class_method(data, "data", data_cls_empty as *const c_void);
    add_class_method(data, "dataWithBytes:length:", data_cls_with_bytes as *const c_void);
    add_class_method(data, "dataWithContentsOfFile:", data_cls_from_file as *const c_void);
    add_class_method(data, "dataWithContentsOfFile:options:error:", data_cls_from_file_opts_err as *const c_void);
    add_class_method(data, "dataWithContentsOfURL:", data_cls_from_url as *const c_void);
    add_class_method(data, "dataWithContentsOfURL:options:error:", data_cls_from_url_opts_err as *const c_void);
    add_method(data, "init", data_init as *const c_void);
    add_method(data, "initWithBytes:length:", data_init_with_bytes as *const c_void);
    add_method(data, "initWithBytesNoCopy:length:freeWhenDone:", data_init_with_bytes as *const c_void);
    add_method(data, "initWithBase64EncodedString:options:", data_init_base64 as *const c_void);
    add_method(data, "initWithContentsOfFile:", data_cls_from_file as *const c_void);
    add_method(data, "initWithContentsOfFile:options:error:", data_cls_from_file_opts_err as *const c_void);
    add_method(data, "initWithContentsOfURL:", data_cls_from_url as *const c_void);
    add_method(data, "initWithContentsOfURL:options:error:", data_cls_from_url_opts_err as *const c_void);
    add_method(data, "bytes", data_bytes as *const c_void);
    add_method(data, "getBytes:", data_get_bytes_all as *const c_void);
    add_method(data, "getBytes:length:", data_get_bytes_len as *const c_void);
    add_method(data, "getBytes:range:", data_get_bytes_range as *const c_void);
    add_method(data, "subdataWithRange:", data_subdata_range as *const c_void);
    add_method(data, "length", data_length as *const c_void);
    add_method(data, "isEqualToData:", data_is_equal as *const c_void);
    add_method(data, "isEqual:", data_is_equal as *const c_void);
    add_method(data, "writeToFile:atomically:", data_write_to_file as *const c_void);
    let _ = NS_DATA_CLS.set(data as usize);

    add_method(data, "copyWithZone:", data_copy as *const c_void);
    add_method(data, "mutableCopyWithZone:", data_mutable_copy as *const c_void);
    let mdata = define_class::<DataPayload>("NSMutableData", data);
    add_class_method(mdata, "dataWithLength:", data_cls_with_length as *const c_void);
    add_class_method(mdata, "dataWithCapacity:", data_cls_empty as *const c_void);
    add_method(mdata, "mutableBytes", data_bytes as *const c_void);
    add_method(mdata, "appendBytes:length:", data_append_bytes as *const c_void);
    add_method(mdata, "appendData:", data_append_data as *const c_void);
    add_method(mdata, "setLength:", data_set_length as *const c_void);
    let _ = NS_MDATA_CLS.set(mdata as usize);
}
