//! XPC values: what programs build messages of (`xpc_object_t`). Connections are not here.

use crate::guest_call;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::atomic::{AtomicUsize, Ordering};

/// What `_xpc_type_…` is the address of.
#[repr(C)]
pub struct Type(u8);

macro_rules! types {
    ($($name:ident $symbol:literal $said:literal,)*) => {
        $(static $name: Type = Type(0);)*
        fn type_symbols(syms: &mut HashMap<&'static str, usize>) {
            $(syms.insert($symbol, &raw const $name as usize);)*
        }
        fn type_name(t: *const Type) -> &'static CStr {
            $(if t == &raw const $name { return $said; })*
            c"unknown"
        }
    };
}
types! {
    NULL "__xpc_type_null" c"null",
    BOOL "__xpc_type_bool" c"bool",
    INT64 "__xpc_type_int64" c"int64",
    UINT64 "__xpc_type_uint64" c"uint64",
    DOUBLE "__xpc_type_double" c"double",
    DATE "__xpc_type_date" c"date",
    DATA "__xpc_type_data" c"data",
    STRING "__xpc_type_string" c"string",
    UUID "__xpc_type_uuid" c"uuid",
    FD "__xpc_type_fd" c"fd",
    ARRAY "__xpc_type_array" c"array",
    DICTIONARY "__xpc_type_dictionary" c"dictionary",
    ENDPOINT "__xpc_type_endpoint" c"endpoint",
}

enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Unsigned(u64),
    Double(f64),
    /// Nanoseconds since 1970.
    Date(i64),
    Data(Vec<u8>),
    Text(CString),
    Uuid([u8; 16]),
    File(c_int),
    Array(Vec<Ref>),
    /// In the order the keys were first set.
    Dictionary(Vec<(CString, Ref)>),
}

pub struct Object {
    uses: AtomicUsize,
    value: Value,
}

/// A use of an object, given up when dropped.
struct Ref(*mut Object);
impl Ref {
    fn keep(o: *mut Object) -> Ref {
        xpc_retain(o);
        Ref(o)
    }
}
impl Drop for Ref {
    fn drop(&mut self) {
        xpc_release(self.0);
    }
}

fn new(value: Value) -> *mut Object {
    Box::into_raw(Box::new(Object { uses: AtomicUsize::new(1), value }))
}
/// Values that all programs share: never freed.
fn always(which: &'static AtomicUsize, value: Value) -> *mut Object {
    let known = which.load(Ordering::Acquire);
    if known != 0 {
        return known as *mut Object;
    }
    const FOREVER: usize = usize::MAX / 2;
    let o = Box::into_raw(Box::new(Object { uses: AtomicUsize::new(FOREVER), value }));
    match which.compare_exchange(0, o as usize, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => o,
        Err(first) => first as *mut Object,
    }
}
fn value<'a>(o: *const Object) -> Option<&'a Value> {
    // SAFETY: null, or an object the program holds.
    unsafe { o.as_ref() }.map(|o| &o.value)
}
fn text<'a>(s: *const c_char) -> &'a CStr {
    // SAFETY: the program's string.
    if s.is_null() { c"" } else { unsafe { CStr::from_ptr(s) } }
}

extern "C" fn xpc_retain(o: *mut Object) -> *mut Object {
    // SAFETY: as in `value`.
    if let Some(o) = unsafe { o.as_ref() } {
        o.uses.fetch_add(1, Ordering::Relaxed);
    }
    o
}
extern "C" fn xpc_release(o: *mut Object) {
    // SAFETY: as in `value`; the last use frees it.
    if !o.is_null() && unsafe { &*o }.uses.fetch_sub(1, Ordering::AcqRel) == 1 {
        let o = unsafe { Box::from_raw(o) };
        if let Value::File(fd) = o.value {
            crate::posix::darwin_close(fd);
        }
    }
}

extern "C" fn xpc_get_type(o: *const Object) -> *const Type {
    match value(o) {
        None => std::ptr::null(),
        Some(v) => match v {
            Value::Null => &NULL,
            Value::Bool(_) => &BOOL,
            Value::Int(_) => &INT64,
            Value::Unsigned(_) => &UINT64,
            Value::Double(_) => &DOUBLE,
            Value::Date(_) => &DATE,
            Value::Data(_) => &DATA,
            Value::Text(_) => &STRING,
            Value::Uuid(_) => &UUID,
            Value::File(_) => &FD,
            Value::Array(_) => &ARRAY,
            Value::Dictionary(_) => &DICTIONARY,
        },
    }
}
extern "C" fn xpc_type_get_name(t: *const Type) -> *const c_char {
    type_name(t).as_ptr()
}

fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Int(a), Value::Int(b)) | (Value::Date(a), Value::Date(b)) => a == b,
        (Value::Unsigned(a), Value::Unsigned(b)) => a == b,
        (Value::Double(a), Value::Double(b)) => a == b,
        (Value::Data(a), Value::Data(b)) => a == b,
        (Value::Text(a), Value::Text(b)) => a == b,
        (Value::Uuid(a), Value::Uuid(b)) => a == b,
        (Value::File(a), Value::File(b)) => a == b,
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| xpc_equal(a.0, b.0)),
        (Value::Dictionary(a), Value::Dictionary(b)) => {
            a.len() == b.len() && a.iter().all(|(k, v)| b.iter().any(|(l, w)| k == l && xpc_equal(v.0, w.0)))
        }
        _ => false,
    }
}
extern "C" fn xpc_equal(a: *const Object, b: *const Object) -> bool {
    a == b || matches!((value(a), value(b)), (Some(a), Some(b)) if same(a, b))
}
extern "C" fn xpc_hash(o: *const Object) -> usize {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    match value(o) {
        None | Some(Value::Null) => 0.hash(&mut h),
        Some(Value::Bool(v)) => v.hash(&mut h),
        Some(Value::Int(v) | Value::Date(v)) => v.hash(&mut h),
        Some(Value::Unsigned(v)) => v.hash(&mut h),
        Some(Value::Double(v)) => (v + 0.0).to_bits().hash(&mut h),
        Some(Value::Data(v)) => v.hash(&mut h),
        Some(Value::Text(v)) => v.hash(&mut h),
        Some(Value::Uuid(v)) => v.hash(&mut h),
        Some(Value::File(v)) => v.hash(&mut h),
        Some(Value::Array(v)) => v.iter().for_each(|v| xpc_hash(v.0).hash(&mut h)),
        // The order of the keys makes no difference to `xpc_equal`.
        Some(Value::Dictionary(v)) => v.iter().fold(0usize, |n, (_, v)| n.wrapping_add(xpc_hash(v.0))).hash(&mut h),
    }
    h.finish() as usize
}
fn copy(o: *mut Object) -> *mut Object {
    match value(o) {
        None => std::ptr::null_mut(),
        Some(Value::Array(v)) => new(Value::Array(v.iter().map(|v| Ref(copy(v.0))).collect())),
        Some(Value::Dictionary(v)) => new(Value::Dictionary(v.iter().map(|(k, v)| (k.clone(), Ref(copy(v.0)))).collect())),
        Some(_) => xpc_retain(o), // the others never change
    }
}
extern "C" fn xpc_copy(o: *mut Object) -> *mut Object {
    copy(o)
}

fn describe(o: *const Object, depth: usize, out: &mut String) {
    use std::fmt::Write as _;
    let Some(v) = value(o) else { return };
    let name = type_name(xpc_get_type(o)).to_string_lossy();
    let _ = write!(out, "<{name}: {o:p}>");
    let _ = match v {
        Value::Null => Ok(()),
        Value::Bool(v) => write!(out, ": {v}"),
        Value::Int(v) => write!(out, ": {v}"),
        Value::Unsigned(v) => write!(out, ": {v}"),
        Value::Double(v) => write!(out, ": {v:.6}"),
        Value::Date(v) => write!(out, ": {v} ns since 1970"),
        Value::Data(v) => write!(out, ": {{ length = {} bytes }}", v.len()),
        Value::Text(v) => write!(out, " {{ length = {}, contents = \"{}\" }}", v.as_bytes().len(), v.to_string_lossy()),
        Value::Uuid(v) => write!(out, " {}", v.iter().map(|b| format!("{b:02X}")).collect::<String>()),
        Value::File(v) => write!(out, ": {v}"),
        Value::Array(v) => {
            let _ = writeln!(out, " {{ count = {}, contents =", v.len());
            for (i, v) in v.iter().enumerate() {
                let _ = write!(out, "{}{i}: ", "\t".repeat(depth + 1));
                describe(v.0, depth + 1, out);
                out.push('\n');
            }
            write!(out, "{}}}", "\t".repeat(depth))
        }
        Value::Dictionary(v) => {
            let _ = writeln!(out, " {{ count = {}, contents =", v.len());
            for (k, v) in v {
                let _ = write!(out, "{}\"{}\" => ", "\t".repeat(depth + 1), k.to_string_lossy());
                describe(v.0, depth + 1, out);
                out.push('\n');
            }
            write!(out, "{}}}", "\t".repeat(depth))
        }
    };
}
/// A string the program frees.
extern "C" fn xpc_copy_description(o: *const Object) -> *mut c_char {
    extern "C" {
        fn strdup(s: *const c_char) -> *mut c_char;
    }
    let mut out = String::new();
    describe(o, 0, &mut out);
    let out = CString::new(out).unwrap_or_default();
    // SAFETY: a string of its own.
    unsafe { strdup(out.as_ptr()) }
}

// ---------------------------------------------------------------- Single values

extern "C" fn xpc_null_create() -> *mut Object {
    static IT: AtomicUsize = AtomicUsize::new(0);
    always(&IT, Value::Null)
}
extern "C" fn xpc_bool_create(v: bool) -> *mut Object {
    static YES: AtomicUsize = AtomicUsize::new(0);
    static NO: AtomicUsize = AtomicUsize::new(0);
    always(if v { &YES } else { &NO }, Value::Bool(v))
}
extern "C" fn xpc_int64_create(v: i64) -> *mut Object {
    new(Value::Int(v))
}
extern "C" fn xpc_uint64_create(v: u64) -> *mut Object {
    new(Value::Unsigned(v))
}
extern "C" fn xpc_double_create(v: f64) -> *mut Object {
    new(Value::Double(v))
}
extern "C" fn xpc_date_create(v: i64) -> *mut Object {
    new(Value::Date(v))
}
extern "C" fn xpc_date_create_from_current() -> *mut Object {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    new(Value::Date(now.as_nanos() as i64))
}
extern "C" fn xpc_data_create(from: *const u8, len: usize) -> *mut Object {
    // SAFETY: the program's bytes.
    let v = if from.is_null() || len == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(from, len) }.to_vec() };
    new(Value::Data(v))
}
extern "C" fn xpc_string_create(s: *const c_char) -> *mut Object {
    new(Value::Text(text(s).to_owned()))
}
extern "C" fn xpc_uuid_create(from: *const [u8; 16]) -> *mut Object {
    // SAFETY: the program's 16 bytes.
    new(Value::Uuid(unsafe { *from }))
}
extern "C" fn xpc_fd_create(fd: c_int) -> *mut Object {
    extern "C" {
        fn dup(fd: c_int) -> c_int;
    }
    // SAFETY: makes one of its own.
    let own = unsafe { dup(fd) };
    if own < 0 { std::ptr::null_mut() } else { new(Value::File(own)) }
}
extern "C" fn xpc_fd_dup(o: *const Object) -> c_int {
    extern "C" {
        fn dup(fd: c_int) -> c_int;
    }
    // SAFETY: as above.
    if let Some(Value::File(fd)) = value(o) { unsafe { dup(*fd) } } else { -1 }
}

macro_rules! getters {
    ($($name:ident $in_dictionary:ident $in_array:ident $set:ident $put:ident $kind:ident $t:ty, $none:expr, $make:ident;)*) => {$(
        extern "C" fn $name(o: *const Object) -> $t {
            if let Some(Value::$kind(v)) = value(o) { *v } else { $none }
        }
        extern "C" fn $in_dictionary(o: *const Object, key: *const c_char) -> $t {
            $name(xpc_dictionary_get_value(o, key))
        }
        extern "C" fn $in_array(o: *const Object, i: usize) -> $t {
            $name(xpc_array_get_value(o, i))
        }
        extern "C" fn $set(o: *mut Object, key: *const c_char, v: $t) {
            let v = Ref($make(v));
            xpc_dictionary_set_value(o, key, v.0);
        }
        extern "C" fn $put(o: *mut Object, i: usize, v: $t) {
            let v = Ref($make(v));
            xpc_array_set_value(o, i, v.0);
        }
    )*};
}
getters! {
    xpc_bool_get_value xpc_dictionary_get_bool xpc_array_get_bool xpc_dictionary_set_bool xpc_array_set_bool Bool bool, false, xpc_bool_create;
    xpc_int64_get_value xpc_dictionary_get_int64 xpc_array_get_int64 xpc_dictionary_set_int64 xpc_array_set_int64 Int i64, 0, xpc_int64_create;
    xpc_uint64_get_value xpc_dictionary_get_uint64 xpc_array_get_uint64 xpc_dictionary_set_uint64 xpc_array_set_uint64 Unsigned u64, 0, xpc_uint64_create;
    xpc_double_get_value xpc_dictionary_get_double xpc_array_get_double xpc_dictionary_set_double xpc_array_set_double Double f64, f64::NAN, xpc_double_create;
    xpc_date_get_value xpc_dictionary_get_date xpc_array_get_date xpc_dictionary_set_date xpc_array_set_date Date i64, 0, xpc_date_create;
}

extern "C" fn xpc_data_get_length(o: *const Object) -> usize {
    if let Some(Value::Data(v)) = value(o) { v.len() } else { 0 }
}
extern "C" fn xpc_data_get_bytes_ptr(o: *const Object) -> *const u8 {
    match value(o) {
        Some(Value::Data(v)) if !v.is_empty() => v.as_ptr(),
        _ => std::ptr::null(),
    }
}
extern "C" fn xpc_data_get_bytes(o: *const Object, to: *mut u8, from: usize, len: usize) -> usize {
    let Some(Value::Data(v)) = value(o) else { return 0 };
    let part = v.get(from..).unwrap_or_default();
    let n = part.len().min(len);
    // SAFETY: the program's buffer, of `len` bytes.
    unsafe { std::ptr::copy_nonoverlapping(part.as_ptr(), to, n) };
    n
}
extern "C" fn xpc_string_get_length(o: *const Object) -> usize {
    if let Some(Value::Text(v)) = value(o) { v.as_bytes().len() } else { 0 }
}
extern "C" fn xpc_string_get_string_ptr(o: *const Object) -> *const c_char {
    if let Some(Value::Text(v)) = value(o) { v.as_ptr() } else { std::ptr::null() }
}
extern "C" fn xpc_uuid_get_bytes(o: *const Object) -> *const u8 {
    if let Some(Value::Uuid(v)) = value(o) { v.as_ptr() } else { std::ptr::null() }
}

// ---------------------------------------------------------------- Arrays

fn array<'a>(o: *mut Object) -> Option<&'a mut Vec<Ref>> {
    // SAFETY: as in `value`; the program changes an object from one thread at a time.
    match &mut unsafe { o.as_mut() }?.value {
        Value::Array(v) => Some(v),
        _ => None,
    }
}
extern "C" fn xpc_array_create(from: *const *mut Object, n: usize) -> *mut Object {
    // SAFETY: the program's list.
    let v = if from.is_null() { Vec::new() } else { (0..n).map(|i| Ref::keep(unsafe { *from.add(i) })).collect() };
    new(Value::Array(v))
}
extern "C" fn xpc_array_create_empty() -> *mut Object {
    new(Value::Array(Vec::new()))
}
extern "C" fn xpc_array_get_count(o: *const Object) -> usize {
    if let Some(Value::Array(v)) = value(o) { v.len() } else { 0 }
}
extern "C" fn xpc_array_get_value(o: *const Object, i: usize) -> *mut Object {
    match value(o) {
        Some(Value::Array(v)) => v.get(i).map_or(std::ptr::null_mut(), |v| v.0),
        _ => std::ptr::null_mut(),
    }
}
/// `XPC_ARRAY_APPEND`
const APPEND: usize = usize::MAX;
extern "C" fn xpc_array_set_value(o: *mut Object, i: usize, v: *mut Object) {
    let Some(a) = array(o) else { return };
    if i == APPEND {
        a.push(Ref::keep(v));
    } else if let Some(slot) = a.get_mut(i) {
        *slot = Ref::keep(v);
    }
}
extern "C" fn xpc_array_append_value(o: *mut Object, v: *mut Object) {
    xpc_array_set_value(o, APPEND, v);
}
extern "C" fn xpc_array_set_string(o: *mut Object, i: usize, s: *const c_char) {
    let v = Ref(xpc_string_create(s));
    xpc_array_set_value(o, i, v.0);
}
extern "C" fn xpc_array_get_string(o: *const Object, i: usize) -> *const c_char {
    xpc_string_get_string_ptr(xpc_array_get_value(o, i))
}

fn block_code(block: *const c_void) -> usize {
    // SAFETY: a block's code is there.
    unsafe { *block.byte_add(16).cast::<usize>() }
}
extern "C" fn xpc_array_apply(o: *mut Object, block: *const c_void) -> bool {
    let Some(a) = array(o) else { return false };
    let all: Vec<Ref> = a.iter().map(|v| Ref::keep(v.0)).collect();
    all.iter().enumerate().all(|(i, v)| guest_call::call_c(block_code(block), &[block as u64, i as u64, v.0 as u64]) as u8 != 0)
}

// ---------------------------------------------------------------- Dictionaries

extern "C" fn xpc_dictionary_create(keys: *const *const c_char, values: *const *mut Object, n: usize) -> *mut Object {
    let d = new(Value::Dictionary(Vec::new()));
    if !keys.is_null() && !values.is_null() {
        // SAFETY: the program's lists.
        (0..n).for_each(|i| unsafe { xpc_dictionary_set_value(d, *keys.add(i), *values.add(i)) });
    }
    d
}
extern "C" fn xpc_dictionary_create_empty() -> *mut Object {
    new(Value::Dictionary(Vec::new()))
}
extern "C" fn xpc_dictionary_get_count(o: *const Object) -> usize {
    if let Some(Value::Dictionary(v)) = value(o) { v.len() } else { 0 }
}
extern "C" fn xpc_dictionary_get_value(o: *const Object, key: *const c_char) -> *mut Object {
    let Some(Value::Dictionary(v)) = value(o) else { return std::ptr::null_mut() };
    let key = text(key);
    v.iter().find(|(k, _)| k.as_c_str() == key).map_or(std::ptr::null_mut(), |(_, v)| v.0)
}
/// Without a value the key goes.
extern "C" fn xpc_dictionary_set_value(o: *mut Object, key: *const c_char, v: *mut Object) {
    // SAFETY: as in `array`.
    let Some(Value::Dictionary(d)) = unsafe { o.as_mut() }.map(|o| &mut o.value) else { return };
    let key = text(key);
    let at = d.iter().position(|(k, _)| k.as_c_str() == key);
    match (at, v.is_null()) {
        (Some(i), true) => drop(d.remove(i)),
        (Some(i), false) => d[i].1 = Ref::keep(v),
        (None, false) => d.push((key.to_owned(), Ref::keep(v))),
        (None, true) => {}
    }
}
extern "C" fn xpc_dictionary_apply(o: *mut Object, block: *const c_void) -> bool {
    let Some(Value::Dictionary(d)) = value(o) else { return false };
    let all: Vec<(CString, Ref)> = d.iter().map(|(k, v)| (k.clone(), Ref::keep(v.0))).collect();
    all.iter().all(|(k, v)| guest_call::call_c(block_code(block), &[block as u64, k.as_ptr() as u64, v.0 as u64]) as u8 != 0)
}
extern "C" fn xpc_dictionary_set_string(o: *mut Object, key: *const c_char, s: *const c_char) {
    let v = Ref(xpc_string_create(s));
    xpc_dictionary_set_value(o, key, v.0);
}
extern "C" fn xpc_dictionary_get_string(o: *const Object, key: *const c_char) -> *const c_char {
    xpc_string_get_string_ptr(xpc_dictionary_get_value(o, key))
}
extern "C" fn xpc_dictionary_set_data(o: *mut Object, key: *const c_char, from: *const u8, len: usize) {
    let v = Ref(xpc_data_create(from, len));
    xpc_dictionary_set_value(o, key, v.0);
}
extern "C" fn xpc_dictionary_get_data(o: *const Object, key: *const c_char, len: *mut usize) -> *const u8 {
    let v = xpc_dictionary_get_value(o, key);
    if !len.is_null() {
        // SAFETY: the program's variable.
        unsafe { *len = xpc_data_get_length(v) };
    }
    xpc_data_get_bytes_ptr(v)
}
extern "C" fn xpc_dictionary_set_uuid(o: *mut Object, key: *const c_char, from: *const [u8; 16]) {
    let v = Ref(xpc_uuid_create(from));
    xpc_dictionary_set_value(o, key, v.0);
}
extern "C" fn xpc_dictionary_get_uuid(o: *const Object, key: *const c_char) -> *const u8 {
    xpc_uuid_get_bytes(xpc_dictionary_get_value(o, key))
}
extern "C" fn xpc_dictionary_set_fd(o: *mut Object, key: *const c_char, fd: c_int) {
    let v = Ref(xpc_fd_create(fd));
    xpc_dictionary_set_value(o, key, v.0);
}
extern "C" fn xpc_dictionary_dup_fd(o: *const Object, key: *const c_char) -> c_int {
    xpc_fd_dup(xpc_dictionary_get_value(o, key))
}
extern "C" fn xpc_dictionary_get_array(o: *const Object, key: *const c_char) -> *mut Object {
    let v = xpc_dictionary_get_value(o, key);
    if matches!(value(v), Some(Value::Array(_))) { v } else { std::ptr::null_mut() }
}
extern "C" fn xpc_dictionary_get_dictionary(o: *const Object, key: *const c_char) -> *mut Object {
    let v = xpc_dictionary_get_value(o, key);
    if matches!(value(v), Some(Value::Dictionary(_))) { v } else { std::ptr::null_mut() }
}

pub fn symbols(syms: &mut HashMap<&'static str, usize>) {
    type_symbols(syms);
    macro_rules! all {
        ($($f:ident)*) => { $(syms.insert(concat!("_", stringify!($f)), $f as *const () as usize);)* };
    }
    all! {
        xpc_retain xpc_release xpc_get_type xpc_type_get_name xpc_equal xpc_hash xpc_copy xpc_copy_description
        xpc_null_create xpc_bool_create xpc_int64_create xpc_uint64_create xpc_double_create xpc_date_create
        xpc_date_create_from_current xpc_data_create xpc_string_create xpc_uuid_create xpc_fd_create xpc_fd_dup
        xpc_bool_get_value xpc_int64_get_value xpc_uint64_get_value xpc_double_get_value xpc_date_get_value
        xpc_data_get_length xpc_data_get_bytes_ptr xpc_data_get_bytes xpc_string_get_length xpc_string_get_string_ptr
        xpc_uuid_get_bytes
        xpc_array_create xpc_array_create_empty xpc_array_get_count xpc_array_get_value xpc_array_set_value
        xpc_array_append_value xpc_array_set_string xpc_array_get_string xpc_array_apply
        xpc_array_get_bool xpc_array_get_int64 xpc_array_get_uint64 xpc_array_get_double xpc_array_get_date
        xpc_array_set_bool xpc_array_set_int64 xpc_array_set_uint64 xpc_array_set_double xpc_array_set_date
        xpc_dictionary_create xpc_dictionary_create_empty xpc_dictionary_get_count xpc_dictionary_get_value
        xpc_dictionary_set_value xpc_dictionary_apply xpc_dictionary_set_string xpc_dictionary_get_string
        xpc_dictionary_set_data xpc_dictionary_get_data xpc_dictionary_set_uuid xpc_dictionary_get_uuid
        xpc_dictionary_set_fd xpc_dictionary_dup_fd xpc_dictionary_get_array xpc_dictionary_get_dictionary
        xpc_dictionary_get_bool xpc_dictionary_get_int64 xpc_dictionary_get_uint64 xpc_dictionary_get_double xpc_dictionary_get_date
        xpc_dictionary_set_bool xpc_dictionary_set_int64 xpc_dictionary_set_uint64 xpc_dictionary_set_double xpc_dictionary_set_date
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_of_several_kinds_is_kept_copied_and_compared() {
        let d = xpc_dictionary_create_empty();
        xpc_dictionary_set_string(d, c"name".as_ptr(), c"value".as_ptr());
        xpc_dictionary_set_int64(d, c"n".as_ptr(), -7);
        xpc_dictionary_set_bool(d, c"yes".as_ptr(), true);
        xpc_dictionary_set_data(d, c"bytes".as_ptr(), b"abc".as_ptr(), 3);
        let a = xpc_array_create_empty();
        xpc_array_set_uint64(a, APPEND, 5);
        xpc_dictionary_set_value(d, c"list".as_ptr(), a);
        xpc_release(a);
        assert_eq!(xpc_dictionary_get_count(d), 5);
        assert_eq!(xpc_dictionary_get_int64(d, c"n".as_ptr()), -7);
        assert_eq!(xpc_dictionary_get_int64(d, c"name".as_ptr()), 0, "another kind");
        assert_eq!(text(xpc_dictionary_get_string(d, c"name".as_ptr())), c"value");
        assert_eq!(xpc_array_get_uint64(xpc_dictionary_get_array(d, c"list".as_ptr()), 0), 5);
        let mut len = 0;
        assert!(!xpc_dictionary_get_data(d, c"bytes".as_ptr(), &mut len).is_null());
        assert_eq!(len, 3);
        let e = xpc_copy(d);
        assert!(xpc_equal(d, e) && xpc_hash(d) == xpc_hash(e));
        xpc_dictionary_set_value(e, c"n".as_ptr(), std::ptr::null_mut());
        assert!(!xpc_equal(d, e));
        assert_eq!((xpc_dictionary_get_count(d), xpc_dictionary_get_count(e)), (5, 4));
        assert_eq!(xpc_get_type(d), &raw const DICTIONARY);
        xpc_release(d);
        xpc_release(e);
    }
}
