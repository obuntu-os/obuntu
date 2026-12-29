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

/// Each way to make a number: by the class, and by one just allocated. A narrow argument fills
/// only the low part of its register, and those below 32 bits may leave the rest as it was, so each is read at its own width.
macro_rules! number_makers {
    ($($by_class:ident $own:ident $with:literal $init:literal $t:ty => |$v:ident| $value:expr;)*) => {
        $(
            extern "C-unwind" fn $by_class(cls: *const ObjcClass, _sel: *const c_char, $v: $t) -> *mut c_void {
                alloc_with_payload(cls, $value)
            }
            extern "C-unwind" fn $own(this: *mut c_void, _sel: *const c_char, $v: $t) -> *mut c_void {
                let made = alloc_with_payload(object_getClass(this), $value);
                obuntu_abi_objc::runtime::objc_release(this);
                made
            }
        )*
        fn number_makers() -> Vec<(&'static str, &'static str, *const c_void, *const c_void)> {
            vec![$(($with, $init, $by_class as *const c_void, $own as *const c_void)),*]
        }
    };
}
number_makers! {
    num_with_i8 num_init_i8 "numberWithChar:" "initWithChar:" i32 => |v| NumberVal::Int(v as i8 as i64);
    num_with_i16 num_init_i16 "numberWithShort:" "initWithShort:" i32 => |v| NumberVal::Int(v as i16 as i64);
    num_with_i32 num_init_i32 "numberWithInt:" "initWithInt:" i32 => |v| NumberVal::Int(v as i64);
    num_with_isize num_init_isize "numberWithInteger:" "initWithInteger:" i64 => |v| NumberVal::Int(v);
    num_with_long num_init_long "numberWithLong:" "initWithLong:" i64 => |v| NumberVal::Int(v);
    num_with_i64 num_init_i64 "numberWithLongLong:" "initWithLongLong:" i64 => |v| NumberVal::Int(v);
    num_with_u8 num_init_u8 "numberWithUnsignedChar:" "initWithUnsignedChar:" u32 => |v| NumberVal::UInt(v as u8 as u64);
    num_with_u16 num_init_u16 "numberWithUnsignedShort:" "initWithUnsignedShort:" u32 => |v| NumberVal::UInt(v as u16 as u64);
    num_with_u32 num_init_u32 "numberWithUnsignedInt:" "initWithUnsignedInt:" u32 => |v| NumberVal::UInt(v as u64);
    num_with_usize num_init_usize "numberWithUnsignedInteger:" "initWithUnsignedInteger:" u64 => |v| NumberVal::UInt(v);
    num_with_ulong num_init_ulong "numberWithUnsignedLong:" "initWithUnsignedLong:" u64 => |v| NumberVal::UInt(v);
    num_with_u64 num_init_u64 "numberWithUnsignedLongLong:" "initWithUnsignedLongLong:" u64 => |v| NumberVal::UInt(v);
    num_with_double num_init_double "numberWithDouble:" "initWithDouble:" f64 => |v| NumberVal::Double(v);
    num_with_float num_init_float "numberWithFloat:" "initWithFloat:" f32 => |v| NumberVal::Double(v as f64);
    num_with_bool num_init_bool "numberWithBool:" "initWithBool:" u32 => |v| NumberVal::Bool(v as u8 != 0);
}
extern "C-unwind" fn num_int_val(obj: *const c_void, _sel: *const c_char) -> i64 {
    nsnumber_to_val(obj).map(|n| n.as_i64()).unwrap_or(0)
}
extern "C-unwind" fn num_uint_val(obj: *const c_void, _sel: *const c_char) -> u64 {
    nsnumber_to_val(obj).map(|n| n.as_u64()).unwrap_or(0)
}
/// `-objCType`: the `@encode` of the stored value (`BOOL` numbers report `c`, as on macOS).
extern "C-unwind" fn num_objc_type(obj: *const c_void, _sel: *const c_char) -> *const c_char {
    match nsnumber_to_val(obj) {
        Some(NumberVal::UInt(_)) => c"Q".as_ptr(),
        Some(NumberVal::Double(_)) => c"d".as_ptr(),
        Some(NumberVal::Bool(_)) => c"c".as_ptr(),
        _ => c"q".as_ptr(),
    }
}
/// `-getValue:` writes the value in its `objCType` representation.
extern "C-unwind" fn num_get_value(obj: *const c_void, _sel: *const c_char, out: *mut u8) {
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
extern "C-unwind" fn num_double_val(obj: *const c_void, _sel: *const c_char) -> f64 {
    nsnumber_to_val(obj).map(|n| n.as_f64()).unwrap_or(0.0)
}
extern "C-unwind" fn num_float_val(obj: *const c_void, _sel: *const c_char) -> f32 {
    nsnumber_to_val(obj).map(|n| n.as_f64() as f32).unwrap_or(0.0)
}
extern "C-unwind" fn num_bool_val(obj: *const c_void, _sel: *const c_char) -> bool {
    nsnumber_to_val(obj).map(|n| n.as_bool()).unwrap_or(false)
}
extern "C-unwind" fn num_str_val(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let s = match nsnumber_to_val(obj).unwrap_or_default() {
        NumberVal::Int(v) => v.to_string(),
        NumberVal::UInt(v) => v.to_string(),
        NumberVal::Double(v) => v.to_string(),
        NumberVal::Bool(v) => if v { "1".into() } else { "0".into() },
    };
    nsstring_from_str(&s)
}
extern "C-unwind" fn num_is_equal(obj: *const c_void, _sel: *const c_char, other: *const c_void) -> bool {
    match (nsnumber_to_val(obj), nsnumber_to_val(other)) {
        (Some(a), Some(b)) => a.as_f64() == b.as_f64(),
        _ => false,
    }
}

// --- NSData / NSMutableData ---

#[derive(Default)]
pub struct DataPayload(pub Mutex<Vec<u8>>);

extern "C-unwind" fn data_copy(obj: *const c_void, _: *const c_char) -> *mut c_void {
    nsdata_from_bytes(&nsdata_to_vec(obj).unwrap_or_default())
}
extern "C-unwind" fn data_mutable_copy(obj: *const c_void, _: *const c_char) -> *mut c_void {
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

extern "C-unwind" fn data_cls_empty(cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    alloc_with_payload(cls, DataPayload::default())
}
extern "C-unwind" fn data_cls_with_length(cls: *const ObjcClass, _sel: *const c_char, len: usize) -> *mut c_void {
    alloc_with_payload(cls, DataPayload(Mutex::new(vec![0u8; len])))
}
extern "C-unwind" fn data_init(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let _ = unsafe { payload_init_if_null::<DataPayload>(obj) };
    obj
}
extern "C-unwind" fn data_bytes(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let Some(d) = (unsafe { payload_ref::<DataPayload>(obj) }) else { return std::ptr::null_mut() };
    let mut g = d.0.lock().unwrap();
    if g.is_empty() { std::ptr::null_mut() } else { g.as_mut_ptr() as *mut c_void }
}
extern "C-unwind" fn data_get_bytes_all(obj: *const c_void, _sel: *const c_char, dst: *mut u8) {
    if dst.is_null() { return; }
    let Some(d) = (unsafe { payload_ref::<DataPayload>(obj) }) else { return };
    let g = d.0.lock().unwrap();
    if !g.is_empty() {
        unsafe { std::ptr::copy_nonoverlapping(g.as_ptr(), dst, g.len()); }
    }
}
extern "C-unwind" fn data_get_bytes_len(obj: *const c_void, _sel: *const c_char, dst: *mut u8, len: usize) {
    if dst.is_null() || len == 0 { return; }
    let Some(d) = (unsafe { payload_ref::<DataPayload>(obj) }) else { return };
    let g = d.0.lock().unwrap();
    let n = len.min(g.len());
    if n > 0 {
        unsafe { std::ptr::copy_nonoverlapping(g.as_ptr(), dst, n); }
    }
}
extern "C-unwind" fn data_get_bytes_range(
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
extern "C-unwind" fn data_subdata_range(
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
extern "C-unwind" fn data_length(obj: *const c_void, _sel: *const c_char) -> usize {
    unsafe { payload_ref::<DataPayload>(obj) }.map(|d| d.0.lock().unwrap().len()).unwrap_or(0)
}
extern "C-unwind" fn data_is_equal(obj: *const c_void, _sel: *const c_char, other: *const c_void) -> bool {
    match (nsdata_to_vec(obj), nsdata_to_vec(other)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}
extern "C-unwind" fn data_append_bytes(obj: *mut c_void, _sel: *const c_char, ptr: *const u8, len: usize) {
    if ptr.is_null() || len == 0 { return; }
    if let Some(d) = unsafe { payload_ref::<DataPayload>(obj) } {
        d.0.lock().unwrap().extend_from_slice(unsafe { std::slice::from_raw_parts(ptr, len) });
    }
}
extern "C-unwind" fn data_append_data(obj: *mut c_void, _sel: *const c_char, other: *const c_void) {
    let Some(bytes) = nsdata_to_vec(other) else { return };
    if let Some(d) = unsafe { payload_ref::<DataPayload>(obj) } {
        d.0.lock().unwrap().extend_from_slice(&bytes);
    }
}
extern "C-unwind" fn data_set_length(obj: *mut c_void, _sel: *const c_char, len: usize) {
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

extern "C-unwind" fn data_init_base64(_obj: *mut c_void, _sel: *const c_char, s: *const c_void, _opts: usize) -> *mut c_void {
    let Some(text) = nsstring_to_string(s) else { return std::ptr::null_mut(); };
    nsdata_from_bytes(&decode_base64(&text))
}

pub fn register_value_classes() {
    crate::boxed::register();
    let num = define_class::<NumberVal>("NSNumber", crate::payload::get_class("NSValue"));
    for (class_name, own_name, class_f, own_f) in number_makers() {
        add_class_method(num, class_name, class_f);
        add_method(num, own_name, own_f);
    }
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
    add_method(num, "isEqual:", num_is_equal as *const c_void);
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
    add_method(data, "init", data_init as *const c_void);
    add_method(data, "initWithBase64EncodedString:options:", data_init_base64 as *const c_void);
    add_method(data, "bytes", data_bytes as *const c_void);
    add_method(data, "getBytes:", data_get_bytes_all as *const c_void);
    add_method(data, "getBytes:length:", data_get_bytes_len as *const c_void);
    add_method(data, "getBytes:range:", data_get_bytes_range as *const c_void);
    add_method(data, "subdataWithRange:", data_subdata_range as *const c_void);
    add_method(data, "length", data_length as *const c_void);
    add_method(data, "isEqualToData:", data_is_equal as *const c_void);
    add_method(data, "isEqual:", data_is_equal as *const c_void);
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
