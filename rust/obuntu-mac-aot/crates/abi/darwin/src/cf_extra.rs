//! Extended CoreFoundation ABI: static constants (`CFSTR` class ref, callbacks, allocators,
//! bundle/runloop keys), type IDs, `CFEqual`, `CFStringGetCString`, mutable `CFData`,
//! `CFDictionary`/`CFArray` operations, `CFURL` properties, `CFBundle` Info.plist & Mach-O
//! architecture inspection, `CFLocale`, and `CFError`.

use crate::cf::{
    cf_array_append_value, cf_array_create_mutable, cf_boolean_get_value, cf_dict_create_mutable,
    cf_dict_set_value, cf_number_create, dict_key_for, CfAllocatorObj, CfArrayObj, CfBooleanObj,
    CfDictObj, CfErrorObj, CfExtHeader, CfLocaleObj, CfNumberObj, CfSetObj, CfUrlObj, SyncConstPtr,
    CF_BOOLEAN_FALSE, CF_BOOLEAN_FALSE_OBJ, CF_BOOLEAN_TRUE, CF_BOOLEAN_TRUE_OBJ, CF_EXT_MAGIC,
    KIND_ALLOCATOR, KIND_ARRAY, KIND_AX_ELEMENT, KIND_AX_OBSERVER, KIND_AX_VALUE, KIND_BOOLEAN,
    KIND_BUNDLE, KIND_CF_FD, KIND_CHARSET, KIND_DATE, KIND_DICT, KIND_ERROR, KIND_HID_MANAGER,
    KIND_LOCALE, KIND_MACH_PORT, KIND_NUMBER, KIND_RUNLOOP, KIND_SC_CONNECTION,
    KIND_SC_DYNAMIC_STORE, KIND_SC_INTERFACE, KIND_SC_PREFS, KIND_SC_REACHABILITY,
    KIND_SC_SERVICE, KIND_SET, KIND_STREAM, KIND_TIMEZONE, KIND_URL, KIND_UUID, STATIC_REFCOUNT,
};
use crate::sysctl::{
    cf_data_create_mutable, cf_data_get_bytes, cf_data_get_mutable_byte_ptr,
    cf_data_increase_length, cf_string_create_with_cstr, is_valid_ptr, CfObject, CfTypeId,
    CF_MAGIC,
};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::Path;
use std::sync::atomic::AtomicUsize;
use std::time::{SystemTime, UNIX_EPOCH};

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
    fn access(path: *const c_char, mode: c_int) -> c_int;
}

// --- CoreFoundation Type IDs ---

pub const CF_TYPE_ID_ALLOCATOR: usize = 2;
pub const CF_TYPE_ID_STRING: usize = 7;
pub const CF_TYPE_ID_SET: usize = 17;
pub const CF_TYPE_ID_DICTIONARY: usize = 18;
pub const CF_TYPE_ID_ARRAY: usize = 19;
pub const CF_TYPE_ID_DATA: usize = 20;
pub const CF_TYPE_ID_BOOLEAN: usize = 21;
pub const CF_TYPE_ID_NUMBER: usize = 22;
pub const CF_TYPE_ID_URL: usize = 29;
pub const CF_TYPE_ID_BUNDLE: usize = 30;
pub const CF_TYPE_ID_RUNLOOP: usize = 31;
pub const CF_TYPE_ID_LOCALE: usize = 32;
pub const CF_TYPE_ID_ERROR: usize = 33;
pub const CF_TYPE_ID_MACH_PORT: usize = 34;
pub const CF_TYPE_ID_STREAM: usize = 35;
pub const CF_TYPE_ID_TIMEZONE: usize = 42;
pub const CF_TYPE_ID_UUID: usize = 43;
pub const CF_TYPE_ID_HID_MANAGER: usize = 44;
pub const CF_TYPE_ID_AX_ELEMENT: usize = 45;
pub const CF_TYPE_ID_AX_OBSERVER: usize = 46;
pub const CF_TYPE_ID_AX_VALUE: usize = 47;
pub const CF_TYPE_ID_SC_PREFS: usize = 48;
pub const CF_TYPE_ID_SC_INTERFACE: usize = 49;
pub const CF_TYPE_ID_SC_SERVICE: usize = 50;
pub const CF_TYPE_ID_SC_REACHABILITY: usize = 51;
pub const CF_TYPE_ID_SC_DYNAMIC_STORE: usize = 52;
pub const CF_TYPE_ID_SC_CONNECTION: usize = 53;
pub const CF_TYPE_ID_CF_FD: usize = 54;
pub const CF_TYPE_ID_DATE: usize = 55;
pub const CF_TYPE_ID_CHARSET: usize = 56;
pub const CF_TYPE_ID_NULL: usize = 57;

/// Exact 64-bit CoreFoundation `CFRange` (16 bytes, passed in 2 integer registers).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CfRange {
    pub location: isize,
    pub length: isize,
}

// --- Mach-O Compile-Time `CFSTR("...")` Support ---

/// Symbol target for Mach-O `___CFConstantStringClassReference`.
#[repr(C, align(8))]
pub struct CfConstStringClass([usize; 32]);

pub static CF_CONSTANT_STRING_CLASS_REF: CfConstStringClass = CfConstStringClass([0; 32]);

/// Exact 64-bit Mach-O `__DATA,__cfstring` `CFConstantString` layout (32 bytes).
#[repr(C)]
pub struct CfConstString {
    pub isa: *const CfConstStringClass,
    pub flags: i32,
    pub _pad: i32,
    pub data: *const c_void,
    pub length: isize,
}

unsafe impl Sync for CfConstString {}

const _: () = assert!(std::mem::size_of::<CfConstString>() == 32);

pub(crate) const fn make_const_cfstring(s: &'static [u8]) -> CfConstString {
    // `s` must be NUL-terminated.
    CfConstString {
        isa: &CF_CONSTANT_STRING_CLASS_REF as *const CfConstStringClass,
        flags: 0x0000_07c8, // kCFStringFlagIsImmutable | kCFStringFlagIsASCII | NUL-terminated
        _pad: 0,
        data: s.as_ptr() as *const c_void,
        length: (s.len() - 1) as isize,
    }
}

#[inline]
pub(crate) fn is_const_cfstring(p: *const c_void) -> bool {
    if !is_valid_ptr(p) {
        return false;
    }
    let isa = unsafe { *(p as *const usize) };
    isa == (&CF_CONSTANT_STRING_CLASS_REF as *const CfConstStringClass as usize)
}

pub(crate) fn const_string_cstr_ptr(p: *const c_void) -> *const c_char {
    if !is_const_cfstring(p) {
        return std::ptr::null();
    }
    let cs = unsafe { &*(p as *const CfConstString) };
    // Bit 0x10 indicates UTF-16 (`__CFStringIsUnicode`); CStr ptr is only directly valid for 8-bit strings.
    if (cs.flags & 0x10) != 0 || cs.data.is_null() {
        return std::ptr::null();
    }
    cs.data as *const c_char
}

static NSSTRING_STR_HOOK: std::sync::OnceLock<fn(*const c_void) -> Option<String>> = std::sync::OnceLock::new();

pub fn register_nsstring_str_hook(f: fn(*const c_void) -> Option<String>) {
    let _ = NSSTRING_STR_HOOK.set(f);
}

pub(crate) fn const_string_length(p: *const c_void) -> isize {
    if is_const_cfstring(p) {
        let cs = unsafe { &*(p as *const CfConstString) };
        return cs.length.max(0);
    }
    if let Some(s) = NSSTRING_STR_HOOK.get().and_then(|f| f(p)) {
        return s.encode_utf16().count() as isize;
    }
    0
}

/// Extract the UTF-8 contents of any `CFStringRef` (heap `CfObject` or Mach-O `CfConstString`).
pub(crate) fn cf_string_to_rust(p: *const c_void) -> Option<String> {
    if !is_valid_ptr(p) {
        return None;
    }
    let first = unsafe { *(p as *const u64) };
    if first == CF_MAGIC {
        let obj = unsafe { &*(p as *const CfObject) };
        if obj.type_id == CfTypeId::String {
            let slice = if obj.bytes.last() == Some(&0) {
                &obj.bytes[..obj.bytes.len() - 1]
            } else {
                &obj.bytes[..]
            };
            return Some(String::from_utf8_lossy(slice).into_owned());
        }
        return None;
    }
    if is_const_cfstring(p) {
        let cs = unsafe { &*(p as *const CfConstString) };
        if cs.data.is_null() || cs.length <= 0 {
            return Some(String::new());
        }
        let len = cs.length as usize;
        if (cs.flags & 0x10) != 0 {
            let units = unsafe { std::slice::from_raw_parts(cs.data as *const u16, len) };
            return Some(String::from_utf16_lossy(units));
        }
        let bytes = unsafe { std::slice::from_raw_parts(cs.data as *const u8, len) };
        return Some(String::from_utf8_lossy(bytes).into_owned());
    }
    NSSTRING_STR_HOOK.get().and_then(|f| f(p))
}

// --- Static CoreFoundation Constants ---

static STR_BUNDLE_VERSION_KEY: CfConstString = make_const_cfstring(b"CFBundleVersion\0");
static STR_BUNDLE_IDENTIFIER_KEY: CfConstString = make_const_cfstring(b"CFBundleIdentifier\0");
static STR_BUNDLE_NAME_KEY: CfConstString = make_const_cfstring(b"CFBundleName\0");
static STR_RUNLOOP_DEFAULT_MODE: CfConstString = make_const_cfstring(b"kCFRunLoopDefaultMode\0");
static STR_RUNLOOP_COMMON_MODES: CfConstString = make_const_cfstring(b"kCFRunLoopCommonModes\0");

pub static K_CF_BUNDLE_VERSION_KEY: SyncConstPtr =
    SyncConstPtr(&STR_BUNDLE_VERSION_KEY as *const CfConstString as *const c_void);
pub static K_CF_BUNDLE_IDENTIFIER_KEY: SyncConstPtr =
    SyncConstPtr(&STR_BUNDLE_IDENTIFIER_KEY as *const CfConstString as *const c_void);
pub static K_CF_BUNDLE_NAME_KEY: SyncConstPtr =
    SyncConstPtr(&STR_BUNDLE_NAME_KEY as *const CfConstString as *const c_void);
pub static K_CF_RUNLOOP_DEFAULT_MODE: SyncConstPtr =
    SyncConstPtr(&STR_RUNLOOP_DEFAULT_MODE as *const CfConstString as *const c_void);
pub static K_CF_RUNLOOP_COMMON_MODES: SyncConstPtr =
    SyncConstPtr(&STR_RUNLOOP_COMMON_MODES as *const CfConstString as *const c_void);

static CF_ALLOCATOR_NULL_OBJ: CfAllocatorObj = CfAllocatorObj {
    hdr: CfExtHeader {
        magic: CF_EXT_MAGIC,
        kind: KIND_ALLOCATOR,
        refcount: AtomicUsize::new(STATIC_REFCOUNT),
    },
    is_null_allocator: true,
};

pub static K_CF_ALLOCATOR_DEFAULT: SyncConstPtr = SyncConstPtr(std::ptr::null());
pub static K_CF_ALLOCATOR_NULL: SyncConstPtr =
    SyncConstPtr(&CF_ALLOCATOR_NULL_OBJ as *const CfAllocatorObj as *const c_void);

// --- Standard Callback Structs ---

extern "C" fn cb_cf_retain(_alloc: *const c_void, val: *const c_void) -> *const c_void {
    crate::sysctl::cf_retain(val as *mut c_void) as *const c_void
}

extern "C" fn cb_cf_release(_alloc: *const c_void, val: *const c_void) {
    crate::sysctl::cf_release(val as *mut c_void);
}

extern "C" fn cb_cf_copy_description(val: *const c_void) -> *const c_void {
    cf_copy_description(val) as *const c_void
}

extern "C" fn cb_cf_equal(v1: *const c_void, v2: *const c_void) -> bool {
    cf_equal(v1, v2)
}

extern "C" fn cb_cf_hash(val: *const c_void) -> usize {
    cf_hash(val)
}

fn fnv1a_bytes(bytes: &[u8]) -> usize {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h as usize
}

pub extern "C" fn cf_hash(cf: *const c_void) -> usize {
    if !is_valid_ptr(cf) {
        return 0;
    }
    match cf_get_type_id(cf) {
        CF_TYPE_ID_STRING => cf_string_to_rust(cf).map(|s| fnv1a_bytes(s.as_bytes())).unwrap_or(cf as usize),
        CF_TYPE_ID_DATA => {
            let o = unsafe { &*(cf as *const CfObject) };
            fnv1a_bytes(&o.bytes)
        }
        CF_TYPE_ID_BOOLEAN => usize::from(cf_boolean_get_value(cf)),
        CF_TYPE_ID_NUMBER => {
            let n = unsafe { &*(cf as *const CfNumberObj) };
            let bits = if n.is_float && (n.int_val as f64) != n.float_val {
                n.float_val.to_bits()
            } else {
                n.int_val as u64
            };
            fnv1a_bytes(&bits.to_le_bytes())
        }
        CF_TYPE_ID_URL => {
            let u = unsafe { &*(cf as *const CfUrlObj) };
            fnv1a_bytes(u.url.as_bytes())
        }
        CF_TYPE_ID_ARRAY => {
            let a = unsafe { &*(cf as *const CfArrayObj) };
            a.items.lock().unwrap().len()
        }
        CF_TYPE_ID_DICTIONARY => {
            let d = unsafe { &*(cf as *const CfDictObj) };
            d.entries.lock().unwrap().len()
        }
        CF_TYPE_ID_SET => {
            let s = unsafe { &*(cf as *const CfSetObj) };
            s.entries.lock().unwrap().len()
        }
        CF_TYPE_ID_LOCALE => {
            let l = unsafe { &*(cf as *const CfLocaleObj) };
            fnv1a_bytes(l.identifier.as_bytes())
        }
        CF_TYPE_ID_ERROR => {
            let e = unsafe { &*(cf as *const CfErrorObj) };
            fnv1a_bytes(e.domain.as_bytes()) ^ (e.code as usize)
        }
        _ => cf as usize,
    }
}

/// Exact 64-bit `CFArrayCallBacks` (40 bytes).
#[repr(C)]
pub struct CfArrayCallBacks {
    pub version: isize,
    pub retain: Option<extern "C" fn(*const c_void, *const c_void) -> *const c_void>,
    pub release: Option<extern "C" fn(*const c_void, *const c_void)>,
    pub copy_description: Option<extern "C" fn(*const c_void) -> *const c_void>,
    pub equal: Option<extern "C" fn(*const c_void, *const c_void) -> bool>,
}

/// Exact 64-bit `CFDictionaryKeyCallBacks` (48 bytes).
#[repr(C)]
pub struct CfDictionaryKeyCallBacks {
    pub version: isize,
    pub retain: Option<extern "C" fn(*const c_void, *const c_void) -> *const c_void>,
    pub release: Option<extern "C" fn(*const c_void, *const c_void)>,
    pub copy_description: Option<extern "C" fn(*const c_void) -> *const c_void>,
    pub equal: Option<extern "C" fn(*const c_void, *const c_void) -> bool>,
    pub hash: Option<extern "C" fn(*const c_void) -> usize>,
}

/// Exact 64-bit `CFDictionaryValueCallBacks` (40 bytes).
#[repr(C)]
pub struct CfDictionaryValueCallBacks {
    pub version: isize,
    pub retain: Option<extern "C" fn(*const c_void, *const c_void) -> *const c_void>,
    pub release: Option<extern "C" fn(*const c_void, *const c_void)>,
    pub copy_description: Option<extern "C" fn(*const c_void) -> *const c_void>,
    pub equal: Option<extern "C" fn(*const c_void, *const c_void) -> bool>,
}

const _: () = assert!(std::mem::size_of::<CfArrayCallBacks>() == 40);
const _: () = assert!(std::mem::size_of::<CfDictionaryKeyCallBacks>() == 48);
const _: () = assert!(std::mem::size_of::<CfDictionaryValueCallBacks>() == 40);

pub static K_CF_TYPE_ARRAY_CALLBACKS: CfArrayCallBacks = CfArrayCallBacks {
    version: 0,
    retain: Some(cb_cf_retain),
    release: Some(cb_cf_release),
    copy_description: Some(cb_cf_copy_description),
    equal: Some(cb_cf_equal),
};

pub static K_CF_TYPE_DICT_KEY_CALLBACKS: CfDictionaryKeyCallBacks = CfDictionaryKeyCallBacks {
    version: 0,
    retain: Some(cb_cf_retain),
    release: Some(cb_cf_release),
    copy_description: Some(cb_cf_copy_description),
    equal: Some(cb_cf_equal),
    hash: Some(cb_cf_hash),
};

pub static K_CF_TYPE_DICT_VALUE_CALLBACKS: CfDictionaryValueCallBacks = CfDictionaryValueCallBacks {
    version: 0,
    retain: Some(cb_cf_retain),
    release: Some(cb_cf_release),
    copy_description: Some(cb_cf_copy_description),
    equal: Some(cb_cf_equal),
};

pub(crate) fn k_cf_type_dict_key_callbacks_ptr() -> *const c_void {
    &K_CF_TYPE_DICT_KEY_CALLBACKS as *const CfDictionaryKeyCallBacks as *const c_void
}

// --- Type ID Functions ---

pub extern "C" fn cf_get_type_id(cf: *const c_void) -> usize {
    if !is_valid_ptr(cf) {
        return 0;
    }
    if cf == (&CF_BOOLEAN_TRUE as *const u64 as *const c_void)
        || cf == (&CF_BOOLEAN_FALSE as *const u64 as *const c_void)
    {
        return CF_TYPE_ID_BOOLEAN;
    }
    let first = unsafe { *(cf as *const u64) };
    if first == CF_MAGIC {
        let obj = unsafe { &*(cf as *const CfObject) };
        return obj.type_id as usize;
    }
    if first == CF_EXT_MAGIC {
        let hdr = unsafe { &*(cf as *const CfExtHeader) };
        return match hdr.kind {
            KIND_ARRAY => CF_TYPE_ID_ARRAY,
            KIND_DICT => CF_TYPE_ID_DICTIONARY,
            KIND_NUMBER => CF_TYPE_ID_NUMBER,
            KIND_URL => CF_TYPE_ID_URL,
            KIND_BUNDLE => CF_TYPE_ID_BUNDLE,
            KIND_RUNLOOP => CF_TYPE_ID_RUNLOOP,
            KIND_BOOLEAN => CF_TYPE_ID_BOOLEAN,
            KIND_LOCALE => CF_TYPE_ID_LOCALE,
            KIND_ERROR => CF_TYPE_ID_ERROR,
            KIND_ALLOCATOR => CF_TYPE_ID_ALLOCATOR,
            KIND_SET => CF_TYPE_ID_SET,
            KIND_MACH_PORT => CF_TYPE_ID_MACH_PORT,
            KIND_STREAM => CF_TYPE_ID_STREAM,
            KIND_TIMEZONE => CF_TYPE_ID_TIMEZONE,
            KIND_UUID => CF_TYPE_ID_UUID,
            KIND_HID_MANAGER => CF_TYPE_ID_HID_MANAGER,
            KIND_AX_ELEMENT => CF_TYPE_ID_AX_ELEMENT,
            KIND_AX_OBSERVER => CF_TYPE_ID_AX_OBSERVER,
            KIND_AX_VALUE => CF_TYPE_ID_AX_VALUE,
            KIND_SC_PREFS => CF_TYPE_ID_SC_PREFS,
            KIND_SC_INTERFACE => CF_TYPE_ID_SC_INTERFACE,
            KIND_SC_SERVICE => CF_TYPE_ID_SC_SERVICE,
            KIND_SC_REACHABILITY => CF_TYPE_ID_SC_REACHABILITY,
            KIND_SC_DYNAMIC_STORE => CF_TYPE_ID_SC_DYNAMIC_STORE,
            KIND_SC_CONNECTION => CF_TYPE_ID_SC_CONNECTION,
            KIND_CF_FD => CF_TYPE_ID_CF_FD,
            KIND_DATE => CF_TYPE_ID_DATE,
            KIND_CHARSET => CF_TYPE_ID_CHARSET,
            _ => 0,
        };
    }
    if is_const_cfstring(cf) {
        return CF_TYPE_ID_STRING;
    }
    0
}

pub extern "C" fn cf_string_get_type_id() -> usize { CF_TYPE_ID_STRING }
pub extern "C" fn cf_number_get_type_id() -> usize { CF_TYPE_ID_NUMBER }
pub extern "C" fn cf_boolean_get_type_id() -> usize { CF_TYPE_ID_BOOLEAN }
pub extern "C" fn cf_array_get_type_id() -> usize { CF_TYPE_ID_ARRAY }
pub extern "C" fn cf_dictionary_get_type_id() -> usize { CF_TYPE_ID_DICTIONARY }
pub extern "C" fn cf_set_get_type_id() -> usize { CF_TYPE_ID_SET }
pub extern "C" fn cf_data_get_type_id() -> usize { CF_TYPE_ID_DATA }
pub extern "C" fn cf_url_get_type_id() -> usize { CF_TYPE_ID_URL }
pub extern "C" fn cf_error_get_type_id() -> usize { CF_TYPE_ID_ERROR }

// --- CFString / CFEqual / Description ---

pub extern "C" fn cf_string_get_max_size_for_encoding(length: isize, _encoding: u32) -> isize {
    length.max(0).saturating_mul(4).saturating_add(1)
}

pub extern "C" fn cf_string_get_max_size_of_fs_rep(s: *const c_void) -> isize {
    let n = cf_string_to_rust(s).map(|t| t.len() as isize).unwrap_or(0);
    n.saturating_mul(4).saturating_add(1)
}

pub extern "C" fn cf_string_get_cstring(
    s: *const c_void,
    buf: *mut c_char,
    buf_size: isize,
    _encoding: u32,
) -> bool {
    if buf.is_null() || buf_size <= 0 {
        return false;
    }
    let Some(text) = cf_string_to_rust(s) else {
        return false;
    };
    let bytes = text.as_bytes();
    if bytes.len() + 1 > buf_size as usize {
        return false;
    }
    unsafe {
        if !bytes.is_empty() {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf as *mut u8, bytes.len());
        }
        *buf.add(bytes.len()) = 0;
    }
    true
}

pub extern "C" fn cf_equal(cf1: *const c_void, cf2: *const c_void) -> bool {
    if cf1 == cf2 {
        return true;
    }
    if cf1.is_null() || cf2.is_null() {
        return false;
    }
    let t1 = cf_get_type_id(cf1);
    let t2 = cf_get_type_id(cf2);
    if t1 == 0 || t1 != t2 {
        return false;
    }
    match t1 {
        CF_TYPE_ID_STRING => cf_string_to_rust(cf1) == cf_string_to_rust(cf2),
        CF_TYPE_ID_DATA => {
            let o1 = unsafe { &*(cf1 as *const CfObject) };
            let o2 = unsafe { &*(cf2 as *const CfObject) };
            o1.bytes == o2.bytes
        }
        CF_TYPE_ID_BOOLEAN => cf_boolean_get_value(cf1) == cf_boolean_get_value(cf2),
        CF_TYPE_ID_NUMBER => {
            let n1 = unsafe { &*(cf1 as *const CfNumberObj) };
            let n2 = unsafe { &*(cf2 as *const CfNumberObj) };
            if n1.is_float || n2.is_float {
                n1.float_val == n2.float_val
            } else {
                n1.int_val == n2.int_val
            }
        }
        CF_TYPE_ID_URL => {
            let u1 = unsafe { &*(cf1 as *const CfUrlObj) };
            let u2 = unsafe { &*(cf2 as *const CfUrlObj) };
            u1.url == u2.url
        }
        CF_TYPE_ID_ARRAY => {
            let a1 = unsafe { &*(cf1 as *const CfArrayObj) };
            let a2 = unsafe { &*(cf2 as *const CfArrayObj) };
            let v1 = a1.items.lock().unwrap().clone();
            let v2 = a2.items.lock().unwrap().clone();
            v1.len() == v2.len()
                && v1.iter().zip(v2.iter()).all(|(&x, &y)| cf_equal(x as *const c_void, y as *const c_void))
        }
        CF_TYPE_ID_DICTIONARY => {
            let d1 = unsafe { &*(cf1 as *const CfDictObj) };
            let d2 = unsafe { &*(cf2 as *const CfDictObj) };
            let e1: Vec<(usize, usize)> = d1.entries.lock().unwrap().values().copied().collect();
            let e2_len = d2.entries.lock().unwrap().len();
            if e1.len() != e2_len {
                return false;
            }
            for (k, v) in e1 {
                let kp = k as *const c_void;
                if !cf_dictionary_contains_key(cf2, kp) {
                    return false;
                }
                let v2 = crate::cf::cf_dict_get_value(cf2, kp);
                if !cf_equal(v as *const c_void, v2) {
                    return false;
                }
            }
            true
        }
        CF_TYPE_ID_SET => {
            let s1 = unsafe { &*(cf1 as *const CfSetObj) };
            let s2 = unsafe { &*(cf2 as *const CfSetObj) };
            let v1: Vec<usize> = s1.entries.lock().unwrap().values().copied().collect();
            let v2_len = s2.entries.lock().unwrap().len();
            if v1.len() != v2_len {
                return false;
            }
            v1.into_iter().all(|v| crate::cf::cf_set_contains_value(cf2, v as *const c_void))
        }
        CF_TYPE_ID_LOCALE => {
            let l1 = unsafe { &*(cf1 as *const CfLocaleObj) };
            let l2 = unsafe { &*(cf2 as *const CfLocaleObj) };
            l1.identifier == l2.identifier
        }
        CF_TYPE_ID_ERROR => {
            let e1 = unsafe { &*(cf1 as *const CfErrorObj) };
            let e2 = unsafe { &*(cf2 as *const CfErrorObj) };
            e1.code == e2.code && e1.domain == e2.domain
        }
        _ => cf1 == cf2,
    }
}

pub(crate) fn new_cf_string_from_str(s: &str) -> *mut c_void {
    let clean = s.replace('\0', "");
    let cstr = CString::new(clean).unwrap_or_else(|_| CString::new("").unwrap());
    cf_string_create_with_cstr(std::ptr::null(), cstr.as_ptr(), 0x0800_0100)
}

pub extern "C" fn cf_copy_description(cf: *const c_void) -> *mut c_void {
    if cf.is_null() {
        return new_cf_string_from_str("(null)");
    }
    let tid = cf_get_type_id(cf);
    let desc = match tid {
        CF_TYPE_ID_STRING => cf_string_to_rust(cf).unwrap_or_default(),
        CF_TYPE_ID_BOOLEAN => if cf_boolean_get_value(cf) { "true".to_owned() } else { "false".to_owned() },
        CF_TYPE_ID_NUMBER => {
            let n = unsafe { &*(cf as *const CfNumberObj) };
            if n.is_float { format!("{}", n.float_val) } else { format!("{}", n.int_val) }
        }
        CF_TYPE_ID_DATA => {
            let o = unsafe { &*(cf as *const CfObject) };
            format!("<CFData {:p} [length = {}]>", cf, o.bytes.len())
        }
        CF_TYPE_ID_ARRAY => {
            let a = unsafe { &*(cf as *const CfArrayObj) };
            format!("<CFArray {:p} [count = {}]>", cf, a.items.lock().unwrap().len())
        }
        CF_TYPE_ID_DICTIONARY => {
            let d = unsafe { &*(cf as *const CfDictObj) };
            format!("<CFDictionary {:p} [count = {}]>", cf, d.entries.lock().unwrap().len())
        }
        CF_TYPE_ID_SET => {
            let s = unsafe { &*(cf as *const CfSetObj) };
            format!("<CFSet {:p} [count = {}]>", cf, s.entries.lock().unwrap().len())
        }
        CF_TYPE_ID_URL => {
            let u = unsafe { &*(cf as *const CfUrlObj) };
            u.url.clone()
        }
        CF_TYPE_ID_LOCALE => {
            let l = unsafe { &*(cf as *const CfLocaleObj) };
            format!("<CFLocale {:p} [{}]>", cf, l.identifier)
        }
        CF_TYPE_ID_ERROR => {
            let e = unsafe { &*(cf as *const CfErrorObj) };
            format!("Error Domain={} Code={} \"{}\"", e.domain, e.code, e.description)
        }
        _ => format!("<CFType {:p}>", cf),
    };
    new_cf_string_from_str(&desc)
}

// --- Additional CFDictionary & CFArray Operations ---

pub extern "C" fn cf_dictionary_contains_key(dict: *const c_void, key: *const c_void) -> bool {
    if !is_valid_ptr(dict) {
        return false;
    }
    let d = unsafe { &*(dict as *const CfDictObj) };
    if d.hdr.magic != CF_EXT_MAGIC || d.hdr.kind != KIND_DICT {
        return false;
    }
    let dk = dict_key_for(d.use_cf_eq, key);
    d.entries.lock().unwrap().contains_key(&dk)
}

pub extern "C" fn cf_dictionary_get_keys_and_values(
    dict: *const c_void,
    keys: *mut *const c_void,
    values: *mut *const c_void,
) {
    if !is_valid_ptr(dict) {
        return;
    }
    let d = unsafe { &*(dict as *const CfDictObj) };
    if d.hdr.magic != CF_EXT_MAGIC || d.hdr.kind != KIND_DICT {
        return;
    }
    let map = d.entries.lock().unwrap();
    for (i, &(k, v)) in map.values().enumerate() {
        if !keys.is_null() {
            unsafe { *keys.add(i) = k as *const c_void; }
        }
        if !values.is_null() {
            unsafe { *values.add(i) = v as *const c_void; }
        }
    }
}

pub extern "C" fn cf_dictionary_add_value(dict: *mut c_void, key: *const c_void, val: *const c_void) {
    if !is_valid_ptr(dict) {
        return;
    }
    let d = unsafe { &*(dict as *const CfDictObj) };
    if d.hdr.magic != CF_EXT_MAGIC || d.hdr.kind != KIND_DICT {
        return;
    }
    let dk = dict_key_for(d.use_cf_eq, key);
    if d.entries.lock().unwrap().contains_key(&dk) {
        return;
    }
    let rk = d.key_cb.retain(key);
    let rv = d.val_cb.retain(val);
    let inserted = {
        let mut map = d.entries.lock().unwrap();
        if map.contains_key(&dk) {
            false
        } else {
            map.insert(dk, (rk as usize, rv as usize));
            true
        }
    };
    if !inserted {
        d.val_cb.release(rv);
        d.key_cb.release(rk);
    }
}

pub extern "C" fn cf_dictionary_remove_value(dict: *mut c_void, key: *const c_void) {
    if !is_valid_ptr(dict) {
        return;
    }
    let d = unsafe { &*(dict as *const CfDictObj) };
    if d.hdr.magic != CF_EXT_MAGIC || d.hdr.kind != KIND_DICT {
        return;
    }
    let dk = dict_key_for(d.use_cf_eq, key);
    let removed = d.entries.lock().unwrap().remove(&dk);
    if let Some((old_k, old_v)) = removed {
        d.val_cb.release(old_v as *const c_void);
        d.key_cb.release(old_k as *const c_void);
    }
}

pub extern "C" fn cf_dictionary_remove_all_values(dict: *mut c_void) {
    if !is_valid_ptr(dict) {
        return;
    }
    let d = unsafe { &*(dict as *const CfDictObj) };
    if d.hdr.magic != CF_EXT_MAGIC || d.hdr.kind != KIND_DICT {
        return;
    }
    let old = {
        let mut map = d.entries.lock().unwrap();
        std::mem::take(&mut *map)
    };
    for (_, (k, v)) in old {
        d.val_cb.release(v as *const c_void);
        d.key_cb.release(k as *const c_void);
    }
}

pub extern "C" fn cf_dictionary_apply_function(
    dict: *const c_void,
    applier: Option<extern "C" fn(*const c_void, *const c_void, *mut c_void)>,
    context: *mut c_void,
) {
    let Some(func) = applier else { return; };
    if !is_valid_ptr(dict) {
        return;
    }
    let d = unsafe { &*(dict as *const CfDictObj) };
    if d.hdr.magic != CF_EXT_MAGIC || d.hdr.kind != KIND_DICT {
        return;
    }
    let snapshot: Vec<(usize, usize)> = d.entries.lock().unwrap().values().copied().collect();
    for (k, v) in snapshot {
        func(k as *const c_void, v as *const c_void, context);
    }
}

pub extern "C" fn cf_array_apply_function(
    arr: *const c_void,
    range: CfRange,
    applier: Option<extern "C" fn(*const c_void, *mut c_void)>,
    context: *mut c_void,
) {
    let Some(func) = applier else { return; };
    if !is_valid_ptr(arr) || range.location < 0 || range.length <= 0 {
        return;
    }
    let a = unsafe { &*(arr as *const CfArrayObj) };
    if a.hdr.magic != CF_EXT_MAGIC || a.hdr.kind != KIND_ARRAY {
        return;
    }
    let snapshot: Vec<usize> = {
        let items = a.items.lock().unwrap();
        let start = (range.location as usize).min(items.len());
        let end = start.saturating_add(range.length as usize).min(items.len());
        items[start..end].to_vec()
    };
    for item in snapshot {
        func(item as *const c_void, context);
    }
}

// --- Time, Allocator, Autorelease, Locale ---

/// Seconds since Jan 1, 2001 00:00:00 UTC (`kCFAbsoluteTimeIntervalSince1970 = 978307200.0`).
pub extern "C" fn cf_absolute_time_get_current() -> f64 {
    const CF_EPOCH_OFFSET: f64 = 978_307_200.0;
    let unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(CF_EPOCH_OFFSET);
    unix - CF_EPOCH_OFFSET
}

fn is_null_allocator(alloc: *const c_void) -> bool {
    if alloc == (&CF_ALLOCATOR_NULL_OBJ as *const CfAllocatorObj as *const c_void) {
        return true;
    }
    if is_valid_ptr(alloc) {
        let hdr = unsafe { &*(alloc as *const CfExtHeader) };
        if hdr.magic == CF_EXT_MAGIC && hdr.kind == KIND_ALLOCATOR {
            return unsafe { (*(alloc as *const CfAllocatorObj)).is_null_allocator };
        }
    }
    false
}

pub extern "C" fn cf_allocator_allocate(alloc: *const c_void, size: isize, _hint: usize) -> *mut c_void {
    if size <= 0 || is_null_allocator(alloc) {
        return std::ptr::null_mut();
    }
    unsafe { malloc(size as usize) }
}

pub extern "C" fn cf_allocator_deallocate(alloc: *const c_void, ptr: *mut c_void) {
    if ptr.is_null() || is_null_allocator(alloc) {
        return;
    }
    unsafe { free(ptr); }
}

pub extern "C" fn cf_autorelease(arg: *mut c_void) -> *mut c_void {
    arg
}

pub extern "C" fn cf_locale_copy_current() -> *mut c_void {
    let raw = std::env::var("LC_ALL")
        .or_else(|_| std::env::var("LANG"))
        .unwrap_or_else(|_| "en_US.UTF-8".to_owned());
    let ident = raw
        .split('.')
        .next()
        .filter(|s| !s.is_empty() && *s != "C" && *s != "POSIX")
        .unwrap_or("en_US")
        .to_owned();
    Box::into_raw(Box::new(CfLocaleObj {
        hdr: CfExtHeader {
            magic: CF_EXT_MAGIC,
            kind: KIND_LOCALE,
            refcount: AtomicUsize::new(1),
        },
        identifier: ident,
    })) as *mut c_void
}

// --- CFError ---

pub(crate) fn cf_error_create_internal(domain: &str, code: isize, description: &str) -> *mut c_void {
    let domain_cf = new_cf_string_from_str(domain);
    Box::into_raw(Box::new(CfErrorObj {
        hdr: CfExtHeader {
            magic: CF_EXT_MAGIC,
            kind: KIND_ERROR,
            refcount: AtomicUsize::new(1),
        },
        domain: domain.to_owned(),
        domain_cf,
        code,
        description: description.to_owned(),
    })) as *mut c_void
}

pub extern "C" fn cf_error_get_domain(err: *const c_void) -> *const c_void {
    if !is_valid_ptr(err) {
        return std::ptr::null();
    }
    let e = unsafe { &*(err as *const CfErrorObj) };
    if e.hdr.magic != CF_EXT_MAGIC || e.hdr.kind != KIND_ERROR {
        return std::ptr::null();
    }
    e.domain_cf as *const c_void
}

pub extern "C" fn cf_error_get_code(err: *const c_void) -> isize {
    if !is_valid_ptr(err) {
        return 0;
    }
    let e = unsafe { &*(err as *const CfErrorObj) };
    if e.hdr.magic != CF_EXT_MAGIC || e.hdr.kind != KIND_ERROR {
        return 0;
    }
    e.code
}

pub extern "C" fn cf_error_copy_description(err: *const c_void) -> *mut c_void {
    if !is_valid_ptr(err) {
        return std::ptr::null_mut();
    }
    let e = unsafe { &*(err as *const CfErrorObj) };
    if e.hdr.magic != CF_EXT_MAGIC || e.hdr.kind != KIND_ERROR {
        return std::ptr::null_mut();
    }
    new_cf_string_from_str(&e.description)
}

// --- CFURL & CFBundle ---

fn url_to_fs_path(url: *const c_void) -> Option<String> {
    let raw = crate::cf::extract_url_path(url)?;
    let stripped = raw.strip_prefix("file://").unwrap_or(&raw);
    Some(percent_decode(stripped))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub extern "C" fn cf_url_copy_file_system_path(url: *const c_void, path_style: isize) -> *mut c_void {
    let Some(mut path) = url_to_fs_path(url) else {
        return std::ptr::null_mut();
    };
    if path_style == 2 {
        // kCFURLWindowsPathStyle
        path = path.replace('/', "\\");
    }
    new_cf_string_from_str(&path)
}

pub extern "C" fn cf_url_copy_resource_property_for_key(
    url: *const c_void,
    key: *const c_void,
    out_val: *mut *const c_void,
    out_err: *mut *mut c_void,
) -> bool {
    if !out_val.is_null() {
        unsafe { *out_val = std::ptr::null(); }
    }
    let Some(path_str) = url_to_fs_path(url) else {
        if !out_err.is_null() {
            unsafe { *out_err = cf_error_create_internal("NSCocoaErrorDomain", 260, "Invalid CFURL"); }
        }
        return false;
    };
    let path = Path::new(&path_str);
    let sym_meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) => {
            if !out_err.is_null() {
                let code = e.raw_os_error().unwrap_or(2) as isize;
                let msg = format!("The file \"{path_str}\" couldn't be opened: {e}");
                unsafe { *out_err = cf_error_create_internal("NSPOSIXErrorDomain", code, &msg); }
            }
            return false;
        }
    };
    let meta = std::fs::metadata(path).unwrap_or_else(|_| sym_meta.clone());
    let key_str = cf_string_to_rust(key).unwrap_or_default();
    let cpath = CString::new(path_str.as_str()).ok();

    let bool_ref = |b: bool| -> *const c_void {
        if b {
            &CF_BOOLEAN_TRUE_OBJ as *const CfBooleanObj as *const c_void
        } else {
            &CF_BOOLEAN_FALSE_OBJ as *const CfBooleanObj as *const c_void
        }
    };

    let val: *const c_void = match key_str.as_str() {
        "NSURLIsDirectoryKey" | "_NSURLIsDirectoryKey" => bool_ref(meta.is_dir()),
        "NSURLIsRegularFileKey" => bool_ref(meta.is_file()),
        "NSURLIsSymbolicLinkKey" => bool_ref(sym_meta.file_type().is_symlink()),
        "NSURLIsHiddenKey" => {
            let hidden = path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.starts_with('.'))
                .unwrap_or(false);
            bool_ref(hidden)
        }
        "NSURLIsReadableKey" => {
            let ok = cpath.as_ref().map(|c| unsafe { access(c.as_ptr(), 4) == 0 }).unwrap_or(false);
            bool_ref(ok)
        }
        "NSURLIsWritableKey" => {
            let ok = cpath.as_ref().map(|c| unsafe { access(c.as_ptr(), 2) == 0 }).unwrap_or(false);
            bool_ref(ok)
        }
        "NSURLIsExecutableKey" => {
            let ok = cpath.as_ref().map(|c| unsafe { access(c.as_ptr(), 1) == 0 }).unwrap_or(false);
            bool_ref(ok)
        }
        "NSURLFileSizeKey" | "NSURLTotalFileSizeKey" => {
            let sz = meta.len() as i64;
            cf_number_create(std::ptr::null(), 4, &sz as *const i64 as *const c_void) as *const c_void
        }
        "NSURLNameKey" => {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            new_cf_string_from_str(name) as *const c_void
        }
        "NSURLPathKey" => new_cf_string_from_str(&path_str) as *const c_void,
        _ => std::ptr::null(),
    };

    if !out_val.is_null() {
        unsafe { *out_val = val; }
    }
    true
}

fn xml_unescape(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

/// Parse top-level `<dict>` entries from an XML `Info.plist` into a `CFDictionaryRef`.
pub(crate) fn parse_xml_plist_dict(xml: &str) -> *mut c_void {
    let dict = cf_dict_create_mutable(
        std::ptr::null(),
        0,
        k_cf_type_dict_key_callbacks_ptr(),
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const CfDictionaryValueCallBacks as *const c_void,
    );
    let Some(dict_start) = xml.find("<dict>") else {
        return dict;
    };
    let mut rest = &xml[dict_start + 6..];
    let mut depth: usize = 0;
    let mut pending_key: Option<String> = None;

    while let Some(lt) = rest.find('<') {
        let after_lt = &rest[lt + 1..];
        let Some(gt) = after_lt.find('>') else { break; };
        let tag = after_lt[..gt].trim();
        rest = &after_lt[gt + 1..];

        if tag == "dict" || tag == "array" {
            depth += 1;
            continue;
        }
        if tag == "/dict" || tag == "/array" {
            if depth == 0 {
                break;
            }
            depth -= 1;
            if depth == 0 {
                pending_key = None;
            }
            continue;
        }
        if depth > 0 {
            continue;
        }

        if tag == "key" {
            if let Some(end) = rest.find("</key>") {
                pending_key = Some(xml_unescape(rest[..end].trim()));
                rest = &rest[end + 6..];
            }
        } else if let Some(k) = pending_key.take() {
            let val: *const c_void = if tag == "string" {
                if let Some(end) = rest.find("</string>") {
                    let text = xml_unescape(&rest[..end]);
                    rest = &rest[end + 9..];
                    new_cf_string_from_str(&text) as *const c_void
                } else {
                    std::ptr::null()
                }
            } else if tag == "integer" {
                if let Some(end) = rest.find("</integer>") {
                    let v = rest[..end].trim().parse::<i64>().unwrap_or(0);
                    rest = &rest[end + 10..];
                    cf_number_create(std::ptr::null(), 4, &v as *const i64 as *const c_void) as *const c_void
                } else {
                    std::ptr::null()
                }
            } else if tag == "real" {
                if let Some(end) = rest.find("</real>") {
                    let v = rest[..end].trim().parse::<f64>().unwrap_or(0.0);
                    rest = &rest[end + 7..];
                    cf_number_create(std::ptr::null(), 6, &v as *const f64 as *const c_void) as *const c_void
                } else {
                    std::ptr::null()
                }
            } else if tag == "true/" || tag == "true /" {
                &CF_BOOLEAN_TRUE_OBJ as *const CfBooleanObj as *const c_void
            } else if tag == "false/" || tag == "false /" {
                &CF_BOOLEAN_FALSE_OBJ as *const CfBooleanObj as *const c_void
            } else {
                std::ptr::null()
            };
            if !val.is_null() {
                let kref = new_cf_string_from_str(&k) as *const c_void;
                cf_dict_set_value(dict, kref, val);
            }
        }
    }
    dict
}

pub extern "C" fn cf_bundle_copy_info_dictionary_in_directory(bundle_url: *const c_void) -> *mut c_void {
    let Some(dir_path) = url_to_fs_path(bundle_url) else {
        return std::ptr::null_mut();
    };
    let base = Path::new(&dir_path);
    let candidates = [base.join("Contents/Info.plist"), base.join("Info.plist")];
    for p in candidates {
        if let Ok(xml) = std::fs::read_to_string(&p) {
            return parse_xml_plist_dict(&xml);
        }
    }
    cf_dict_create_mutable(
        std::ptr::null(),
        0,
        k_cf_type_dict_key_callbacks_ptr(),
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const CfDictionaryValueCallBacks as *const c_void,
    )
}

fn read_macho_cputypes(file_path: &Path) -> Vec<i32> {
    let Ok(mut f) = std::fs::File::open(file_path) else {
        return Vec::new();
    };
    use std::io::Read;
    let mut hdr = [0u8; 4096];
    let n = f.read(&mut hdr).unwrap_or(0);
    if n < 8 {
        return Vec::new();
    }
    let magic_le = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    let magic_be = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);

    // Single thin Mach-O (64-bit or 32-bit, little-endian)
    if magic_le == 0xfeed_facf || magic_le == 0xfeed_face {
        let cputype = i32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
        return vec![cputype];
    }
    // Single thin Mach-O (big-endian)
    if magic_be == 0xfeed_facf || magic_be == 0xfeed_face {
        let cputype = i32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
        return vec![cputype];
    }
    // Universal Fat Mach-O (32-bit fat_arch = 20 bytes, 64-bit fat_arch_64 = 32 bytes)
    if magic_be == 0xcafe_babe || magic_be == 0xcafe_babf {
        let stride = if magic_be == 0xcafe_babf { 32 } else { 20 };
        let nfat = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
        let mut archs = Vec::new();
        for i in 0..nfat.min(64) {
            let off = 8 + i * stride;
            if off + 4 > n {
                break;
            }
            let cputype = i32::from_be_bytes([hdr[off], hdr[off + 1], hdr[off + 2], hdr[off + 3]]);
            archs.push(cputype);
        }
        return archs;
    }
    // Native Linux ELF executable fallback
    if &hdr[0..4] == b"\x7fELF" {
        #[cfg(target_arch = "aarch64")]
        return vec![0x0100_000c];
        #[cfg(not(target_arch = "aarch64"))]
        return vec![0x0100_0007];
    }
    Vec::new()
}

pub extern "C" fn cf_bundle_copy_executable_architectures_for_url(url: *const c_void) -> *mut c_void {
    let Some(path_str) = url_to_fs_path(url) else {
        return std::ptr::null_mut();
    };
    let p = Path::new(&path_str);
    let target = if p.is_dir() {
        // Resolve bundle executable from Contents/Info.plist or Contents/MacOS/*
        let mut resolved = None;
        let info_dict = cf_bundle_copy_info_dictionary_in_directory(url);
        if !info_dict.is_null() {
            let exec_key = new_cf_string_from_str("CFBundleExecutable");
            let exec_val = crate::cf::cf_dict_get_value(info_dict, exec_key);
            if let Some(exec_name) = cf_string_to_rust(exec_val) {
                let candidate = p.join("Contents/MacOS").join(&exec_name);
                if candidate.is_file() {
                    resolved = Some(candidate);
                }
            }
            crate::sysctl::cf_release(exec_key);
            crate::sysctl::cf_release(info_dict);
        }
        if resolved.is_none() {
            if let Ok(entries) = std::fs::read_dir(p.join("Contents/MacOS")) {
                for e in entries.flatten() {
                    if e.path().is_file() {
                        resolved = Some(e.path());
                        break;
                    }
                }
            }
        }
        match resolved {
            Some(f) => f,
            None => return std::ptr::null_mut(),
        }
    } else if p.is_file() {
        p.to_path_buf()
    } else {
        return std::ptr::null_mut();
    };

    let archs = read_macho_cputypes(&target);
    if archs.is_empty() {
        return std::ptr::null_mut();
    }
    let arr = cf_array_create_mutable(
        std::ptr::null(),
        archs.len() as isize,
        &K_CF_TYPE_ARRAY_CALLBACKS as *const CfArrayCallBacks as *const c_void,
    );
    for cpu in archs {
        let num = cf_number_create(std::ptr::null(), 3, &cpu as *const i32 as *const c_void);
        cf_array_append_value(arr, num);
    }
    arr
}

pub fn register_cf_extra_symbols(syms: &mut HashMap<&'static str, usize>) {
    // Constants
    syms.insert(
        "___CFConstantStringClassReference",
        (&CF_CONSTANT_STRING_CLASS_REF as *const CfConstStringClass) as usize,
    );
    syms.insert("_kCFAllocatorDefault", (&K_CF_ALLOCATOR_DEFAULT as *const SyncConstPtr) as usize);
    syms.insert("_kCFAllocatorNull", (&K_CF_ALLOCATOR_NULL as *const SyncConstPtr) as usize);
    syms.insert("_kCFTypeArrayCallBacks", (&K_CF_TYPE_ARRAY_CALLBACKS as *const CfArrayCallBacks) as usize);
    syms.insert(
        "_kCFTypeDictionaryKeyCallBacks",
        (&K_CF_TYPE_DICT_KEY_CALLBACKS as *const CfDictionaryKeyCallBacks) as usize,
    );
    syms.insert(
        "_kCFTypeDictionaryValueCallBacks",
        (&K_CF_TYPE_DICT_VALUE_CALLBACKS as *const CfDictionaryValueCallBacks) as usize,
    );
    syms.insert(
        "_kCFTypeSetCallBacks",
        (&K_CF_TYPE_DICT_KEY_CALLBACKS as *const CfDictionaryKeyCallBacks) as usize,
    );
    syms.insert("_kCFBundleVersionKey", (&K_CF_BUNDLE_VERSION_KEY as *const SyncConstPtr) as usize);
    syms.insert("_kCFBundleIdentifierKey", (&K_CF_BUNDLE_IDENTIFIER_KEY as *const SyncConstPtr) as usize);
    syms.insert("_kCFBundleNameKey", (&K_CF_BUNDLE_NAME_KEY as *const SyncConstPtr) as usize);
    syms.insert("_kCFRunLoopDefaultMode", (&K_CF_RUNLOOP_DEFAULT_MODE as *const SyncConstPtr) as usize);
    syms.insert("_kCFRunLoopCommonModes", (&K_CF_RUNLOOP_COMMON_MODES as *const SyncConstPtr) as usize);

    // Type IDs
    syms.insert("_CFGetTypeID", cf_get_type_id as *const () as usize);
    syms.insert("_CFStringGetTypeID", cf_string_get_type_id as *const () as usize);
    syms.insert("_CFNumberGetTypeID", cf_number_get_type_id as *const () as usize);
    syms.insert("_CFBooleanGetTypeID", cf_boolean_get_type_id as *const () as usize);
    syms.insert("_CFArrayGetTypeID", cf_array_get_type_id as *const () as usize);
    syms.insert("_CFDictionaryGetTypeID", cf_dictionary_get_type_id as *const () as usize);
    syms.insert("_CFSetGetTypeID", cf_set_get_type_id as *const () as usize);
    syms.insert("_CFDataGetTypeID", cf_data_get_type_id as *const () as usize);
    syms.insert("_CFURLGetTypeID", cf_url_get_type_id as *const () as usize);
    syms.insert("_CFErrorGetTypeID", cf_error_get_type_id as *const () as usize);

    // String & mutable Data
    syms.insert("_CFStringGetCString", cf_string_get_cstring as *const () as usize);
    syms.insert("_CFStringGetMaximumSizeForEncoding", cf_string_get_max_size_for_encoding as *const () as usize);
    syms.insert("_CFStringGetMaximumSizeOfFileSystemRepresentation", cf_string_get_max_size_of_fs_rep as *const () as usize);
    syms.insert("_CFDataGetBytes", cf_data_get_bytes as *const () as usize);
    syms.insert("_CFDataCreateMutable", cf_data_create_mutable as *const () as usize);
    syms.insert("_CFDataGetMutableBytePtr", cf_data_get_mutable_byte_ptr as *const () as usize);
    syms.insert("_CFDataIncreaseLength", cf_data_increase_length as *const () as usize);

    // Dictionary & Array
    syms.insert("_CFDictionaryContainsKey", cf_dictionary_contains_key as *const () as usize);
    syms.insert("_CFDictionaryGetKeysAndValues", cf_dictionary_get_keys_and_values as *const () as usize);
    syms.insert("_CFDictionaryAddValue", cf_dictionary_add_value as *const () as usize);
    syms.insert("_CFDictionaryRemoveValue", cf_dictionary_remove_value as *const () as usize);
    syms.insert("_CFDictionaryRemoveAllValues", cf_dictionary_remove_all_values as *const () as usize);
    syms.insert("_CFDictionaryApplyFunction", cf_dictionary_apply_function as *const () as usize);
    syms.insert("_CFArrayApplyFunction", cf_array_apply_function as *const () as usize);

    // Equality, hash, time, allocator, lifecycle, description, locale
    syms.insert("_CFEqual", cf_equal as *const () as usize);
    syms.insert("_CFHash", cf_hash as *const () as usize);
    syms.insert("_CFAbsoluteTimeGetCurrent", cf_absolute_time_get_current as *const () as usize);
    syms.insert("_CFAllocatorAllocate", cf_allocator_allocate as *const () as usize);
    syms.insert("_CFAllocatorDeallocate", cf_allocator_deallocate as *const () as usize);
    syms.insert("_CFAutorelease", cf_autorelease as *const () as usize);
    syms.insert("_CFCopyDescription", cf_copy_description as *const () as usize);
    syms.insert("_CFLocaleCopyCurrent", cf_locale_copy_current as *const () as usize);
    syms.insert("_CFLocaleGetSystem", cf_locale_copy_current as *const () as usize);
    syms.insert("_CFLocaleGetIdentifier", cf_locale_get_identifier as *const () as usize);
    syms.insert("_CFLocaleGetValue", cf_locale_get_value as *const () as usize);
    syms.insert("_CFLocaleCopyPreferredLanguages", cf_locale_copy_preferred_langs as *const () as usize);
    syms.insert("_CFLocaleCreateComponentsFromLocaleIdentifier", cf_locale_create_components as *const () as usize);

    // URL, Bundle, Error
    syms.insert("_CFURLCreateWithFileSystemPath", cf_url_create_with_fs_path as *const () as usize);
    syms.insert("_CFURLCopyFileSystemPath", cf_url_copy_file_system_path as *const () as usize);
    syms.insert("_CFURLCopyScheme", cf_url_copy_scheme as *const () as usize);
    syms.insert("_CFURLCopyPath", cf_url_copy_file_system_path as *const () as usize);
    syms.insert("_CFURLHasDirectoryPath", cf_url_has_dir_path as *const () as usize);
    syms.insert("_CFURLCopyAbsoluteURL", cf_url_copy_absolute_url as *const () as usize);
    syms.insert("_CFURLCopyLastPathComponent", cf_url_copy_last_path_component as *const () as usize);
    syms.insert("_CFURLCreateCopyDeletingLastPathComponent", cf_url_deleting_last as *const () as usize);
    syms.insert("_CFURLCreateCopyAppendingPathComponent", cf_url_appending_component as *const () as usize);
    syms.insert("_CFURLGetString", cf_url_get_string as *const () as usize);
    syms.insert("_CFURLCreateWithString", cf_url_create_with_string as *const () as usize);
    syms.insert("_CFBundleCreate", cf_bundle_create as *const () as usize);
    syms.insert("_CFBundleCopyInfoDictionaryForURL", cf_bundle_copy_info_dictionary_in_directory as *const () as usize);
    syms.insert("_CFBundleGetInfoDictionary", cf_bundle_get_info_dictionary as *const () as usize);
    syms.insert("_CFBundleGetValueForInfoDictionaryKey", cf_bundle_get_value_for_key as *const () as usize);
    syms.insert("_CFBundleCopyResourcesDirectoryURL", cf_bundle_copy_resources_url as *const () as usize);
    syms.insert("_CFBundleCopyExecutableURL", cf_bundle_copy_executable_url as *const () as usize);
    syms.insert("_CFBundleGetIdentifier", cf_bundle_get_identifier as *const () as usize);
    syms.insert("_CFBundleGetBundleWithIdentifier", cf_bundle_get_with_identifier as *const () as usize);
    syms.insert(
        "_CFURLCopyResourcePropertyForKey",
        cf_url_copy_resource_property_for_key as *const () as usize,
    );
    syms.insert(
        "_CFBundleCopyInfoDictionaryInDirectory",
        cf_bundle_copy_info_dictionary_in_directory as *const () as usize,
    );
    syms.insert(
        "_CFBundleCopyExecutableArchitecturesForURL",
        cf_bundle_copy_executable_architectures_for_url as *const () as usize,
    );
    syms.insert("_CFErrorGetCode", cf_error_get_code as *const () as usize);
    syms.insert("_CFErrorGetDomain", cf_error_get_domain as *const () as usize);
    syms.insert("_CFErrorCopyDescription", cf_error_copy_description as *const () as usize);

    // CFNetwork & CFStream
    syms.insert("_CFNetworkCopySystemProxySettings", cf_network_copy_system_proxy_settings as *const () as usize);
    syms.insert("_CFNetworkCopyProxiesForURL", cf_network_copy_proxies_for_url as *const () as usize);
    syms.insert("_CFNetworkExecuteProxyAutoConfigurationURL", cf_network_execute_pac_url as *const () as usize);
    syms.insert("_CFReadStreamCopyProperty", cf_read_stream_copy_property as *const () as usize);
    syms.insert("_CFReadStreamSetProperty", cf_read_stream_set_property as *const () as usize);
    syms.insert("_CFStreamCreatePairWithSocketToHost", cf_stream_create_pair_with_socket_to_host as *const () as usize);

    // CFMessagePort & CFRunLoopSource
    syms.insert("_CFMessagePortCreateLocal", cf_message_port_create_local as *const () as usize);
    syms.insert("_CFMessagePortCreateRemote", cf_message_port_create_remote as *const () as usize);
    syms.insert("_CFMessagePortCreateRunLoopSource", cf_message_port_create_run_loop_source as *const () as usize);
    syms.insert("_CFMessagePortInvalidate", cf_message_port_invalidate as *const () as usize);
    syms.insert("_CFMessagePortSendRequest", cf_message_port_send_request as *const () as usize);
    syms.insert("_CFRunLoopAddSource", cf_run_loop_add_source as *const () as usize);
    syms.insert("_CFRunLoopRemoveSource", cf_run_loop_add_source as *const () as usize);
    syms.insert("_CFRunLoopCopyCurrentMode", cf_run_loop_copy_current_mode as *const () as usize);
    syms.insert("_CFRunLoopRun", cf_run_loop_run as *const () as usize);
    syms.insert("_CFRunLoopWakeUp", cf_run_loop_wake_up as *const () as usize);
    syms.insert("_CFRunLoopAddTimer", cf_run_loop_add_source as *const () as usize);
    syms.insert("_CFRunLoopRemoveTimer", cf_run_loop_add_source as *const () as usize);
    syms.insert("_CFRunLoopTimerCreate", cf_run_loop_timer_create as *const () as usize);
    syms.insert("_CFRunLoopTimerInvalidate", cf_run_loop_wake_up as *const () as usize);
    syms.insert("_CFRunLoopTimerSetNextFireDate", cf_run_loop_timer_set_next_fire as *const () as usize);
    syms.insert("_CFRunLoopAddObserver", cf_run_loop_add_source as *const () as usize);
    syms.insert("_CFRunLoopRemoveObserver", cf_run_loop_add_source as *const () as usize);
    syms.insert("_CFRunLoopObserverCreate", cf_run_loop_observer_create as *const () as usize);
    syms.insert("_CFRunLoopObserverInvalidate", cf_run_loop_wake_up as *const () as usize);
    syms.insert("_CFRunLoopSourceCreate", cf_run_loop_source_create as *const () as usize);
    syms.insert("_CFRunLoopSourceSignal", cf_run_loop_wake_up as *const () as usize);
    syms.insert("_CFRunLoopSourceInvalidate", cf_run_loop_wake_up as *const () as usize);
    syms.insert("_CFRunLoopContainsSource", cf_run_loop_contains_false as *const () as usize);
    syms.insert("_CFRunLoopContainsObserver", cf_run_loop_contains_false as *const () as usize);
    syms.insert("_CFRunLoopContainsTimer", cf_run_loop_contains_false as *const () as usize);
    syms.insert("_CFRunLoopAddCommonMode", cf_run_loop_add_common_mode as *const () as usize);
    syms.insert("_CFRunLoopPerformBlock", cf_run_loop_perform_block as *const () as usize);
    syms.insert("_CFNotificationCenterGetDistributedCenter", cf_notif_center_get as *const () as usize);
    syms.insert("_CFNotificationCenterGetLocalCenter", cf_notif_center_get as *const () as usize);
    syms.insert("_CFNotificationCenterGetDarwinNotifyCenter", cf_notif_center_get as *const () as usize);
    syms.insert("_CFNotificationCenterAddObserver", cf_notif_noop_6 as *const () as usize);
    syms.insert("_CFNotificationCenterRemoveObserver", cf_notif_noop_4 as *const () as usize);
    syms.insert("_CFNotificationCenterRemoveEveryObserver", cf_notif_noop_2 as *const () as usize);
    syms.insert("_CFNotificationCenterPostNotification", cf_notif_noop_5 as *const () as usize);
    syms.insert("_CFNotificationCenterPostNotificationWithOptions", cf_notif_noop_5 as *const () as usize);

    // Mounted volume enumeration, LaunchServices shared file lists, IOKit & ColorSync queries
    syms.insert("_CFURLEnumeratorCreateForMountedVolumes", cf_url_enum_create as *const () as usize);
    syms.insert("_CFURLEnumeratorGetNextURL", cf_url_enum_next as *const () as usize);
    syms.insert("_kCFURLVolumeIsEjectableKey", (&K_CF_STR_SLOTS[0] as *const usize) as usize);
    syms.insert("_kCFURLVolumeIsLocalKey", (&K_CF_STR_SLOTS[1] as *const usize) as usize);
    syms.insert("_kCFURLVolumeLocalizedNameKey", (&K_CF_STR_SLOTS[2] as *const usize) as usize);
    syms.insert("_kLSSharedFileListFavoriteItems", (&K_CF_STR_SLOTS[3] as *const usize) as usize);
    syms.insert("_kColorSyncCustomProfiles", (&K_CF_STR_SLOTS[4] as *const usize) as usize);
    syms.insert("_kColorSyncDeviceDefaultProfileID", (&K_CF_STR_SLOTS[5] as *const usize) as usize);
    syms.insert("_kColorSyncDeviceProfileURL", (&K_CF_STR_SLOTS[6] as *const usize) as usize);
    syms.insert("_kColorSyncDisplayDeviceClass", (&K_CF_STR_SLOTS[7] as *const usize) as usize);
    syms.insert("_kColorSyncFactoryProfiles", (&K_CF_STR_SLOTS[8] as *const usize) as usize);
    syms.insert("_kIOMainPortDefault", (&K_IO_MAIN_PORT_DEFAULT as *const u32) as usize);
    syms.insert("_kIOMasterPortDefault", (&K_IO_MAIN_PORT_DEFAULT as *const u32) as usize);
    syms.insert("_IOMainPort", io_main_port as *const () as usize);
    syms.insert("_IOMasterPort", io_main_port as *const () as usize);
    syms.insert("_LSSharedFileListCreate", ls_null_ret as *const () as usize);
    syms.insert("_LSSharedFileListCopySnapshot", ls_null_ret as *const () as usize);
    syms.insert("_LSSharedFileListItemResolve", ls_err_ret as *const () as usize);
    syms.insert("_IODisplayCreateInfoDictionary", ls_null_ret as *const () as usize);
    syms.insert("_IORegistryEntryCreateCFProperty", io_reg_entry_create_cf_prop as *const () as usize);
    syms.insert("_IORegistryEntrySearchCFProperty", io_reg_entry_search_cf_prop as *const () as usize);
    syms.insert("_IORegistryEntryFromPath", io_reg_entry_from_path as *const () as usize);
    syms.insert("_IORegistryEntryIDMatching", io_reg_entry_id_matching as *const () as usize);
    syms.insert("_IOServiceAddMatchingNotification", io_err_5 as *const () as usize);
    syms.insert("_IOServiceAddInterestNotification", io_err_5 as *const () as usize);
    syms.insert("_IOServiceGetMatchingService", io_service_get_matching_service as *const () as usize);
    syms.insert("_IOServiceMatching", io_service_matching as *const () as usize);
    syms.insert("_IOServiceGetMatchingServices", io_service_get_matching_services as *const () as usize);
    syms.insert("_IOIteratorNext", io_iterator_next as *const () as usize);
    syms.insert("_IOObjectRelease", io_object_release as *const () as usize);
    syms.insert("_IOObjectRetain", io_zero_1 as *const () as usize);
    syms.insert("_IOObjectConformsTo", io_object_conforms_to as *const () as usize);
    syms.insert("_IOServiceClose", io_zero_1 as *const () as usize);
    syms.insert("_IOServiceOpen", io_err_5 as *const () as usize);
    syms.insert("_IORegistryEntryGetParentEntry", io_reg_entry_get_parent_entry as *const () as usize);
    syms.insert("_IORegistryEntryGetRegistryEntryID", io_registry_entry_get_registry_entry_id as *const () as usize);
    syms.insert("_IORegistryEntryCreateCFProperties", io_reg_entry_create_cf_properties as *const () as usize);
    syms.insert("_IOCreatePlugInInterfaceForService", io_create_plugin_interface_for_service as *const () as usize);
    syms.insert("_IORegisterForSystemPower", io_register_system_power as *const () as usize);
    syms.insert("_IODeregisterForSystemPower", io_zero_1 as *const () as usize);
    syms.insert("_IONotificationPortCreate", io_notif_port_create as *const () as usize);
    syms.insert("_IONotificationPortDestroy", io_void_1 as *const () as usize);
    syms.insert("_IONotificationPortGetRunLoopSource", io_notif_port_rls as *const () as usize);
    syms.insert("_IONotificationPortSetDispatchQueue", io_void_2 as *const () as usize);
    syms.insert("_IOPSCopyPowerSourcesInfo", ls_null_ret as *const () as usize);
    syms.insert("_IOPSCopyPowerSourcesList", sm_copy_all_jobs as *const () as usize);
    syms.insert("_IOPSGetPowerSourceDescription", ls_null_ret as *const () as usize);
    syms.insert("_IOPMAssertionCreateWithName", io_pm_assertion_create as *const () as usize);
    syms.insert("_IOPMAssertionRelease", io_zero_1 as *const () as usize);
    syms.insert("_IOPMAssertionSetProperty", io_zero_4 as *const () as usize);
    syms.insert("_IOPMCopyCPUPowerStatus", io_pm_copy_cpu_power as *const () as usize);
    syms.insert("_IOPMGetThermalWarningLevel", io_pm_thermal_level as *const () as usize);
    syms.insert("_IOPSCopyExternalPowerAdapterDetails", ls_null_ret as *const () as usize);
    syms.insert("_IOPSGetProvidingPowerSourceType", io_power_source_type as *const () as usize);
    syms.insert("_IOPSNotificationCreateRunLoopSource", io_notif_port_rls as *const () as usize);

    // ApplicationServices ProcessManager
    syms.insert("_GetCurrentProcess", pm_get_current_process as *const () as usize);
    syms.insert("_GetFrontProcess", pm_get_current_process as *const () as usize);
    syms.insert("_GetProcessInformation", pm_get_process_info as *const () as usize);
    syms.insert("_GetProcessPID", pm_get_process_pid as *const () as usize);
    syms.insert("_SetFrontProcess", io_zero_1 as *const () as usize);
    syms.insert("_TransformProcessType", io_zero_2 as *const () as usize);
    syms.insert("_SetApplicationIsDaemon", io_zero_1 as *const () as usize);
    syms.insert("__LSSetApplicationLaunchServicesServerConnectionStatus", io_zero_2 as *const () as usize);
    syms.insert("__LSCopyApplicationArrayInFrontToBackOrder", io_zero_1 as *const () as usize);
    syms.insert("__CSCheckFixDisable", cs_check_fix_disable as *const () as usize);
    syms.insert("_CSCheckFixDisable", cs_check_fix_disable as *const () as usize);
    syms.insert("_GetCurrentProcess", io_zero_1 as *const () as usize);
    syms.insert("_SameProcess", pm_same_process as *const () as usize);

    // SystemConfiguration.framework (NetworkReachability & DynamicStore)
    syms.insert("_SCNetworkReachabilityCreateWithAddress", sc_create_obj as *const () as usize);
    syms.insert("_SCNetworkReachabilityCreateWithAddressPair", sc_create_obj3 as *const () as usize);
    syms.insert("_SCNetworkReachabilityCreateWithName", sc_create_obj as *const () as usize);
    syms.insert("_SCNetworkReachabilityGetFlags", sc_reachability_get_flags as *const () as usize);
    syms.insert("_SCNetworkReachabilitySetCallback", sc_true_3 as *const () as usize);
    syms.insert("_SCNetworkReachabilityScheduleWithRunLoop", sc_true_3 as *const () as usize);
    syms.insert("_SCNetworkReachabilityUnscheduleFromRunLoop", sc_true_3 as *const () as usize);
    syms.insert("_SCNetworkReachabilitySetDispatchQueue", sc_true_2 as *const () as usize);
    syms.insert("_SCDynamicStoreCreate", sc_create_store as *const () as usize);
    syms.insert("_SCDynamicStoreCopyValue", ls_null_ret as *const () as usize);
    syms.insert("_SCDynamicStoreCopyProxies", sc_copy_empty_dict as *const () as usize);
    syms.insert("_SCDynamicStoreSetNotificationKeys", sc_true_3 as *const () as usize);
    syms.insert("_SCDynamicStoreCreateRunLoopSource", sc_create_obj3 as *const () as usize);
    syms.insert("_SCDynamicStoreSetDispatchQueue", sc_true_2 as *const () as usize);
    syms.insert("_SCDynamicStoreKeyCreateNetworkGlobalEntity", sc_key_create as *const () as usize);
    syms.insert("_SCDynamicStoreKeyCreateNetworkInterfaceEntity", sc_key_create as *const () as usize);
    syms.insert("_SCDynamicStoreKeyCreateNetworkServiceEntity", sc_key_create as *const () as usize);
    syms.insert("_SCDynamicStoreCopyComputerName", sc_copy_hostname as *const () as usize);
    syms.insert("_SCDynamicStoreCopyLocalHostName", sc_copy_hostname as *const () as usize);
    syms.insert("_SCPreferencesCreate", sc_create_obj3 as *const () as usize);
    syms.insert("_SCPreferencesGetValue", ls_null_ret as *const () as usize);
    syms.insert("_ColorSyncDeviceCopyDeviceInfo", ls_null_ret as *const () as usize);

    // CFTimeZone backed by host `/etc/localtime` & `localtime_r`
    syms.insert("_CFTimeZoneCopySystem", cf_timezone_copy_system as *const () as usize);
    syms.insert("_CFTimeZoneCopyDefault", cf_timezone_copy_system as *const () as usize);
    syms.insert("_CFTimeZoneGetName", cf_timezone_get_name as *const () as usize);
    syms.insert("_CFTimeZoneGetSecondsFromGMT", cf_timezone_get_seconds_from_gmt as *const () as usize);
    syms.insert("_CFTimeZoneCreateWithName", cf_timezone_create_with_name as *const () as usize);
    syms.insert("_CFTimeZoneCreateWithTimeIntervalFromGMT", cf_timezone_create_with_offset as *const () as usize);
    syms.insert("_CFTimeZoneCopyAbbreviation", cf_timezone_copy_abbrev as *const () as usize);
    syms.insert("_CFTimeZoneGetTypeID", cf_timezone_get_type_id as *const () as usize);

    // CFUUID backed by kernel `getrandom`
    syms.insert("_CFUUIDCreate", cf_uuid_create as *const () as usize);
    syms.insert("_CFUUIDCreateString", cf_uuid_create_string as *const () as usize);
    syms.insert("_CFUUIDGetUUIDBytes", cf_uuid_get_uuid_bytes as *const () as usize);
    syms.insert("_CFUUIDCreateFromUUIDBytes", cf_uuid_create_from_bytes as *const () as usize);
    syms.insert("_CFUUIDCreateFromString", cf_uuid_create_from_string as *const () as usize);
    syms.insert("_CFUUIDGetTypeID", cf_uuid_get_type_id as *const () as usize);

    // CFString filesystem representation & UTF-16 helpers
    syms.insert("_CFStringCreateWithFileSystemRepresentation", cf_string_create_with_fs_rep as *const () as usize);
    syms.insert("_CFStringGetFileSystemRepresentation", cf_string_get_fs_rep as *const () as usize);
    syms.insert("_CFStringGetMaximumSizeOfFileSystemRepresentation", cf_string_max_fs_rep_size as *const () as usize);
    syms.insert("_CFStringCreateWithCharacters", cf_string_create_with_chars as *const () as usize);
    syms.insert("_CFStringCreateWithCharactersNoCopy", cf_string_create_with_chars_nocopy as *const () as usize);
    syms.insert("_CFStringGetCharacters", cf_string_get_chars as *const () as usize);
    syms.insert("_CFStringGetCharactersPtr", cf_string_get_chars_ptr as *const () as usize);
    syms.insert("_CFStringGetBytes", cf_string_get_bytes as *const () as usize);
    syms.insert("_CFStringCompare", cf_string_compare as *const () as usize);
    syms.insert("_CFStringCompareWithOptions", cf_string_compare_opts as *const () as usize);
    syms.insert("_CFStringHasPrefix", cf_string_has_prefix as *const () as usize);
    syms.insert("_CFStringHasSuffix", cf_string_has_suffix as *const () as usize);
    syms.insert("_CFStringCreateCopy", cf_string_create_copy as *const () as usize);
    syms.insert("_CFStringCreateMutableCopy", cf_string_create_mutable_copy as *const () as usize);
    syms.insert("_CFStringCreateWithSubstring", cf_string_create_with_substring as *const () as usize);
    syms.insert("_CFStringCreateWithBytes", cf_string_create_with_bytes as *const () as usize);
    syms.insert("_CFStringFind", cf_string_find as *const () as usize);

    // ServiceManagement.framework
    syms.insert("_kSMDomainUserLaunchd", (&K_SM_DOMAIN_USER as *const SyncConstPtr) as usize);
    syms.insert("_kSMDomainSystemLaunchd", (&K_SM_DOMAIN_SYSTEM as *const SyncConstPtr) as usize);
    syms.insert("_SMJobRemove", sm_job_remove as *const () as usize);
    syms.insert("_SMJobSubmit", sm_job_submit as *const () as usize);
    syms.insert("_SMJobBless", sm_job_submit as *const () as usize);
    syms.insert("_SMJobCopyDictionary", ls_null_ret as *const () as usize);
    syms.insert("_SMCopyAllJobDictionaries", sm_copy_all_jobs as *const () as usize);
    syms.insert("_SMLoginItemSetEnabled", sm_login_item_set as *const () as usize);

    // SystemConfiguration & Security & OpenDirectory CFStringRef constant globals
    macro_rules! reg_cfstr_const {
        ($sym:literal, $val:literal) => {{
            static S: CfConstString = make_const_cfstring($val);
            static P: SyncConstPtr = SyncConstPtr(&S as *const CfConstString as *const c_void);
            syms.insert($sym, (&P as *const SyncConstPtr) as usize);
        }};
    }
    reg_cfstr_const!("_kSCPropNetProxiesProxyAutoDiscoveryEnable", b"ProxyAutoDiscoveryEnable\0");
    reg_cfstr_const!("_kSCPropNetProxiesProxyAutoConfigEnable", b"ProxyAutoConfigEnable\0");
    reg_cfstr_const!("_kSCPropNetProxiesProxyAutoConfigURLString", b"ProxyAutoConfigURLString\0");
    reg_cfstr_const!("_kSCPropNetProxiesHTTPEnable", b"HTTPEnable\0");
    reg_cfstr_const!("_kSCPropNetProxiesHTTPProxy", b"HTTPProxy\0");
    reg_cfstr_const!("_kSCPropNetProxiesHTTPPort", b"HTTPPort\0");
    reg_cfstr_const!("_kSCPropNetProxiesHTTPSEnable", b"HTTPSEnable\0");
    reg_cfstr_const!("_kSCPropNetProxiesHTTPSProxy", b"HTTPSProxy\0");
    reg_cfstr_const!("_kSCPropNetProxiesHTTPSPort", b"HTTPSPort\0");
    reg_cfstr_const!("_kSCPropNetProxiesFTPEnable", b"FTPEnable\0");
    reg_cfstr_const!("_kSCPropNetProxiesFTPProxy", b"FTPProxy\0");
    reg_cfstr_const!("_kSCPropNetProxiesFTPPort", b"FTPPort\0");
    reg_cfstr_const!("_kSCPropNetProxiesSOCKSEnable", b"SOCKSEnable\0");
    reg_cfstr_const!("_kSCPropNetProxiesSOCKSProxy", b"SOCKSProxy\0");
    reg_cfstr_const!("_kSCPropNetProxiesSOCKSPort", b"SOCKSPort\0");
    reg_cfstr_const!("_kSCPropNetProxiesExceptionsList", b"ExceptionsList\0");
    reg_cfstr_const!("_kSCPropNetProxiesExcludeSimpleHostnames", b"ExcludeSimpleHostnames\0");
    reg_cfstr_const!("_kSCDynamicStoreDomainState", b"State:\0");
    reg_cfstr_const!("_kSCDynamicStoreDomainSetup", b"Setup:\0");
    reg_cfstr_const!("_kSCCompAnyRegex", b"[^/]+\0");
    reg_cfstr_const!("_kSCCompGlobal", b"Global\0");
    reg_cfstr_const!("_kSCCompNetwork", b"Network\0");
    reg_cfstr_const!("_kSCCompService", b"Service\0");
    reg_cfstr_const!("_kSCEntNetDNS", b"DNS\0");
    reg_cfstr_const!("_kSCEntNetIPv4", b"IPv4\0");
    reg_cfstr_const!("_kSCEntNetIPv6", b"IPv6\0");
    reg_cfstr_const!("_kSCEntNetProxies", b"Proxies\0");
    reg_cfstr_const!("_kSCPropNetDNSServerAddresses", b"ServerAddresses\0");
    reg_cfstr_const!("_kSCPropNetDNSSearchDomains", b"SearchDomains\0");
    reg_cfstr_const!("_kSecClass", b"class\0");
    reg_cfstr_const!("_kSecClassGenericPassword", b"genp\0");
    reg_cfstr_const!("_kSecClassInternetPassword", b"inet\0");
    reg_cfstr_const!("_kSecClassCertificate", b"cert\0");
    reg_cfstr_const!("_kSecClassKey", b"keys\0");
    reg_cfstr_const!("_kSecClassIdentity", b"idnt\0");
    reg_cfstr_const!("_kSecAttrService", b"svce\0");
    reg_cfstr_const!("_kSecAttrAccount", b"acct\0");
    reg_cfstr_const!("_kSecAttrLabel", b"labl\0");
    reg_cfstr_const!("_kSecAttrAccessible", b"pdmn\0");
    reg_cfstr_const!("_kSecAttrCanSign", b"sign\0");
    reg_cfstr_const!("_kSecValueData", b"v_Data\0");
    reg_cfstr_const!("_kSecReturnData", b"r_Data\0");
    reg_cfstr_const!("_kSecReturnRef", b"r_Ref\0");
    reg_cfstr_const!("_kSecReturnAttributes", b"r_Attributes\0");
    reg_cfstr_const!("_kSecMatchLimit", b"m_Limit\0");
    reg_cfstr_const!("_kSecMatchLimitOne", b"m_LimitOne\0");
    reg_cfstr_const!("_kSecMatchLimitAll", b"m_LimitAll\0");
    reg_cfstr_const!("_kODAttributeTypeRecordName", b"dsAttrTypeStandard:RecordName\0");
    reg_cfstr_const!("_kODAttributeTypeAllAttributes", b"dsAttributesAll\0");
    reg_cfstr_const!("_kODAttributeTypeMetaRecordName", b"dsAttrTypeStandard:MetaRecordName\0");
    reg_cfstr_const!("_kODAttributeTypeAltSecurityIdentities", b"dsAttrTypeStandard:AltSecurityIdentities\0");
    reg_cfstr_const!("_kCTFontFamilyNameAttribute", b"NSFontFamilyAttribute\0");
    reg_cfstr_const!("_kCTFontNameAttribute", b"NSFontNameAttribute\0");
    reg_cfstr_const!("_kCTFontDisplayNameAttribute", b"NSFontVisibleNameAttribute\0");
    reg_cfstr_const!("_kCTFontURLAttribute", b"NSCTFontFileURLAttribute\0");
    reg_cfstr_const!("_kCTFontTraitsAttribute", b"NSCTFontTraitsAttribute\0");
    reg_cfstr_const!("_kCTFontWeightTrait", b"NSCTFontWeightTrait\0");
    reg_cfstr_const!("_kCTFontSlantTrait", b"NSCTFontSlantTrait\0");
    reg_cfstr_const!("_kCTFontWidthTrait", b"NSCTFontProportionTrait\0");
    reg_cfstr_const!("_kCTFontSymbolicTrait", b"NSCTFontSymbolicTrait\0");
    reg_cfstr_const!("_kCTFontSizeAttribute", b"NSFontSizeAttribute\0");
    reg_cfstr_const!("_kCTFontAttributeName", b"NSFont\0");
    reg_cfstr_const!("_kCTForegroundColorAttributeName", b"NSColor\0");
    reg_cfstr_const!("_kCTFontCollectionRemoveDuplicatesOption", b"CTFontCollectionRemoveDuplicatesOption\0");
    reg_cfstr_const!("_kCFLocaleIdentifier", b"kCFLocaleIdentifierKey\0");
    reg_cfstr_const!("_kCFLocaleLanguageCode", b"kCFLocaleLanguageCodeKey\0");
    reg_cfstr_const!("_kCFLocaleCountryCode", b"kCFLocaleCountryCodeKey\0");
    reg_cfstr_const!("_kCFLocaleScriptCode", b"kCFLocaleScriptCodeKey\0");
    reg_cfstr_const!("_kCFLocaleVariantCode", b"kCFLocaleVariantCodeKey\0");
    reg_cfstr_const!("_kCFLocaleCurrencyCode", b"kCFLocaleCurrencyCodeKey\0");
    reg_cfstr_const!("_kCFLocaleDecimalSeparator", b"kCFLocaleDecimalSeparatorKey\0");
    reg_cfstr_const!("_kCFLocaleGroupingSeparator", b"kCFLocaleGroupingSeparatorKey\0");
    reg_cfstr_const!("_kCFLocaleUsesMetricSystem", b"kCFLocaleUsesMetricSystemKey\0");
    reg_cfstr_const!("_kCFLocaleMeasurementSystem", b"kCFLocaleMeasurementSystemKey\0");
    // MediaAccessibility & AppKit standard NSString/CFStringRef globals
    reg_cfstr_const!("_kMACaptionAppearanceSettingsChangedNotification", b"kMACaptionAppearanceSettingsChangedNotification\0");
    reg_cfstr_const!("_NSAppearanceNameAqua", b"NSAppearanceNameAqua\0");
    reg_cfstr_const!("_NSAppearanceNameDarkAqua", b"NSAppearanceNameDarkAqua\0");
    reg_cfstr_const!("_NSAppearanceNameVibrantDark", b"NSAppearanceNameVibrantDark\0");
    reg_cfstr_const!("_NSAppearanceNameVibrantLight", b"NSAppearanceNameVibrantLight\0");
    reg_cfstr_const!("_NSAppearanceNameAccessibilityHighContrastAqua", b"NSAppearanceNameAccessibilityHighContrastAqua\0");
    reg_cfstr_const!("_NSAppearanceNameAccessibilityHighContrastDarkAqua", b"NSAppearanceNameAccessibilityHighContrastDarkAqua\0");
    reg_cfstr_const!("_NSFontAttributeName", b"NSFont\0");
    reg_cfstr_const!("_NSForegroundColorAttributeName", b"NSColor\0");
    reg_cfstr_const!("_NSBackgroundColorAttributeName", b"NSBackgroundColor\0");
    reg_cfstr_const!("_NSUnderlineStyleAttributeName", b"NSUnderline\0");
    reg_cfstr_const!("_NSStrikethroughStyleAttributeName", b"NSStrikethrough\0");
    reg_cfstr_const!("_NSParagraphStyleAttributeName", b"NSParagraphStyle\0");
    reg_cfstr_const!("_NSLinkAttributeName", b"NSLink\0");
    reg_cfstr_const!("_NSKernAttributeName", b"NSKern\0");
    reg_cfstr_const!("_NSBaselineOffsetAttributeName", b"NSBaselineOffset\0");
    reg_cfstr_const!("_NSDefaultRunLoopMode", b"kCFRunLoopDefaultMode\0");
    reg_cfstr_const!("_NSRunLoopCommonModes", b"kCFRunLoopCommonModes\0");
    reg_cfstr_const!("_NSEventTrackingRunLoopMode", b"NSEventTrackingRunLoopMode\0");
    reg_cfstr_const!("_NSModalPanelRunLoopMode", b"NSModalPanelRunLoopMode\0");
    reg_cfstr_const!("_NSApplicationDidBecomeActiveNotification", b"NSApplicationDidBecomeActiveNotification\0");
    reg_cfstr_const!("_NSApplicationWillBecomeActiveNotification", b"NSApplicationWillBecomeActiveNotification\0");
    reg_cfstr_const!("_NSApplicationDidResignActiveNotification", b"NSApplicationDidResignActiveNotification\0");
    reg_cfstr_const!("_NSApplicationWillResignActiveNotification", b"NSApplicationWillResignActiveNotification\0");
    reg_cfstr_const!("_NSApplicationDidFinishLaunchingNotification", b"NSApplicationDidFinishLaunchingNotification\0");
    reg_cfstr_const!("_NSApplicationWillFinishLaunchingNotification", b"NSApplicationWillFinishLaunchingNotification\0");
    reg_cfstr_const!("_NSApplicationWillTerminateNotification", b"NSApplicationWillTerminateNotification\0");
    reg_cfstr_const!("_NSApplicationDidHideNotification", b"NSApplicationDidHideNotification\0");
    reg_cfstr_const!("_NSApplicationDidUnhideNotification", b"NSApplicationDidUnhideNotification\0");
    reg_cfstr_const!("_NSApplicationDidChangeScreenParametersNotification", b"NSApplicationDidChangeScreenParametersNotification\0");
    reg_cfstr_const!("_NSWindowDidBecomeKeyNotification", b"NSWindowDidBecomeKeyNotification\0");
    reg_cfstr_const!("_NSWindowDidResignKeyNotification", b"NSWindowDidResignKeyNotification\0");
    reg_cfstr_const!("_NSWindowDidBecomeMainNotification", b"NSWindowDidBecomeMainNotification\0");
    reg_cfstr_const!("_NSWindowDidResignMainNotification", b"NSWindowDidResignMainNotification\0");
    reg_cfstr_const!("_NSWindowDidResizeNotification", b"NSWindowDidResizeNotification\0");
    reg_cfstr_const!("_NSWindowDidMoveNotification", b"NSWindowDidMoveNotification\0");
    reg_cfstr_const!("_NSWindowWillCloseNotification", b"NSWindowWillCloseNotification\0");
    reg_cfstr_const!("_NSWindowDidMiniaturizeNotification", b"NSWindowDidMiniaturizeNotification\0");
    reg_cfstr_const!("_NSWindowDidDeminiaturizeNotification", b"NSWindowDidDeminiaturizeNotification\0");
    reg_cfstr_const!("_NSWindowDidChangeBackingPropertiesNotification", b"NSWindowDidChangeBackingPropertiesNotification\0");
    reg_cfstr_const!("_NSWindowDidChangeOcclusionStateNotification", b"NSWindowDidChangeOcclusionStateNotification\0");
    reg_cfstr_const!("_NSWindowDidEnterFullScreenNotification", b"NSWindowDidEnterFullScreenNotification\0");
    reg_cfstr_const!("_NSWindowDidExitFullScreenNotification", b"NSWindowDidExitFullScreenNotification\0");
    reg_cfstr_const!("_NSWorkspaceDidWakeNotification", b"NSWorkspaceDidWakeNotification\0");
    reg_cfstr_const!("_NSWorkspaceWillSleepNotification", b"NSWorkspaceWillSleepNotification\0");
    reg_cfstr_const!("_NSWorkspaceScreensDidSleepNotification", b"NSWorkspaceScreensDidSleepNotification\0");
    reg_cfstr_const!("_NSWorkspaceScreensDidWakeNotification", b"NSWorkspaceScreensDidWakeNotification\0");
    reg_cfstr_const!("_NSWorkspaceSessionDidBecomeActiveNotification", b"NSWorkspaceSessionDidBecomeActiveNotification\0");
    reg_cfstr_const!("_NSWorkspaceSessionDidResignActiveNotification", b"NSWorkspaceSessionDidResignActiveNotification\0");
    reg_cfstr_const!("_NSWorkspaceActiveSpaceDidChangeNotification", b"NSWorkspaceActiveSpaceDidChangeNotification\0");
    reg_cfstr_const!("_NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification", b"NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification\0");
    reg_cfstr_const!("_NSSystemColorsDidChangeNotification", b"NSSystemColorsDidChangeNotification\0");
    reg_cfstr_const!("_NSPreferredScrollerStyleDidChangeNotification", b"NSPreferredScrollerStyleDidChangeNotification\0");
    reg_cfstr_const!("_NSCurrentLocaleDidChangeNotification", b"NSCurrentLocaleDidChangeNotification\0");
    reg_cfstr_const!("_NSSystemTimeZoneDidChangeNotification", b"NSSystemTimeZoneDidChangeNotification\0");
    // MediaAccessibility caption appearance getters
    syms.insert("_MACaptionAppearanceCopyForegroundColor", ls_null_ret as *const () as usize);
    syms.insert("_MACaptionAppearanceCopyBackgroundColor", ls_null_ret as *const () as usize);
    syms.insert("_MACaptionAppearanceCopyWindowColor", ls_null_ret as *const () as usize);
    syms.insert("_MACaptionAppearanceCopyFontDescriptorForStyle", ls_null_ret as *const () as usize);
    syms.insert("_MACaptionAppearanceGetForegroundOpacity", ma_default_f64 as *const () as usize);
    syms.insert("_MACaptionAppearanceGetBackgroundOpacity", ma_default_f64 as *const () as usize);
    syms.insert("_MACaptionAppearanceGetWindowOpacity", ma_default_f64 as *const () as usize);
    syms.insert("_MACaptionAppearanceGetRelativeCharacterSize", ma_default_f64 as *const () as usize);
    syms.insert("_MACaptionAppearanceGetWindowRoundedCornerRadius", ma_zero_f64 as *const () as usize);
    syms.insert("_MACaptionAppearanceGetTextEdgeStyle", ls_zero_u32 as *const () as usize);
    syms.insert("_AXPrefersNonBlinkingTextInsertionIndicator", ls_zero_u32 as *const () as usize);
    syms.insert("_AXIsProcessTrusted", ls_zero_u32 as *const () as usize);
    syms.insert("_AXIsProcessTrustedWithOptions", ls_zero_u32 as *const () as usize);
    syms.insert("_Gestalt", darwin_gestalt as *const () as usize);

    let _ = CStr::from_bytes_with_nul(b"\0");
}

static K_CF_STR_SLOTS: [usize; 9] = [0; 9];
static K_IO_MAIN_PORT_DEFAULT: u32 = 0;

pub extern "C" fn io_main_port(_bootstrap_port: u32, main_port: *mut u32) -> i32 {
    if main_port.is_null() {
        return 4; // KERN_INVALID_ARGUMENT
    }
    unsafe { *main_port = K_IO_MAIN_PORT_DEFAULT; }
    0 // KERN_SUCCESS
}

pub extern "C" fn cf_locale_get_identifier(_loc: *const c_void) -> *mut c_void {
    static EN_US: CfConstString = make_const_cfstring(b"en_US\0");
    &EN_US as *const CfConstString as *mut c_void
}

pub extern "C" fn cf_locale_get_value(_loc: *const c_void, key: *const c_void) -> *const c_void {
    static S_EN: CfConstString = make_const_cfstring(b"en\0");
    static S_US: CfConstString = make_const_cfstring(b"US\0");
    static S_USD: CfConstString = make_const_cfstring(b"USD\0");
    static S_DOT: CfConstString = make_const_cfstring(b".\0");
    static S_COMMA: CfConstString = make_const_cfstring(b",\0");
    static S_METRIC: CfConstString = make_const_cfstring(b"Metric\0");
    static S_EN_US: CfConstString = make_const_cfstring(b"en_US\0");
    let k = cf_string_to_rust(key).unwrap_or_default();
    match k.as_str() {
        "kCFLocaleLanguageCodeKey" => &S_EN as *const CfConstString as *const c_void,
        "kCFLocaleCountryCodeKey" => &S_US as *const CfConstString as *const c_void,
        "kCFLocaleCurrencyCodeKey" => &S_USD as *const CfConstString as *const c_void,
        "kCFLocaleDecimalSeparatorKey" => &S_DOT as *const CfConstString as *const c_void,
        "kCFLocaleGroupingSeparatorKey" => &S_COMMA as *const CfConstString as *const c_void,
        "kCFLocaleUsesMetricSystemKey" => &crate::cf::CF_BOOLEAN_TRUE_OBJ as *const _ as *const c_void,
        "kCFLocaleMeasurementSystemKey" => &S_METRIC as *const CfConstString as *const c_void,
        "kCFLocaleIdentifierKey" => &S_EN_US as *const CfConstString as *const c_void,
        _ => std::ptr::null(),
    }
}

pub extern "C" fn cf_locale_copy_preferred_langs() -> *mut c_void {
    let arr = cf_array_create_mutable(std::ptr::null(), 0, &K_CF_TYPE_ARRAY_CALLBACKS as *const _ as *const c_void);
    let s = crate::sysctl::cf_string_create_with_cstr(std::ptr::null(), b"en-US\0".as_ptr() as *const c_char, 0x0800_0100);
    cf_array_append_value(arr, s);
    arr
}

pub extern "C" fn cf_locale_create_components(_alloc: *const c_void, _id: *const c_void) -> *mut c_void {
    cf_dict_create_mutable(
        std::ptr::null(),
        0,
        &K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void,
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as *const c_void,
    )
}

pub extern "C" fn cf_url_enum_create(_alloc: *const c_void, _props: *const c_void, _opts: usize) -> *mut c_void {
    Box::into_raw(Box::new(0u8)) as *mut c_void
}
pub extern "C" fn cf_url_enum_next(_en: *mut c_void, _url_out: *mut *mut c_void, _err_out: *mut *mut c_void) -> isize {
    2 // kCFURLEnumeratorEnd
}
pub extern "C" fn ls_null_ret(_a: usize, _b: usize, _c: usize, _d: usize) -> *mut c_void { std::ptr::null_mut() }
pub extern "C" fn ls_err_ret(_a: usize, _b: usize, _c: usize, _d: usize) -> i32 { -50 }
pub extern "C" fn darwin_gestalt(selector: u32, response: *mut i32) -> i16 {
    if !response.is_null() {
        let val = match selector {
            0x7379_7331 => 15,     // 'sys1' major
            0x7379_7332 => 3,      // 'sys2' minor
            0x7379_7333 => 0,      // 'sys3' bugfix
            0x7379_7376 => 0x1090, // 'sysv'
            _ => 0,
        };
        unsafe { *response = val; }
    }
    0 // noErr
}

const IO_GPU_SERVICE_HANDLE: u32 = 0x0001_0001;
const IO_GPU_PARENT_PCI_HANDLE: u32 = 0x0001_0002;
const IO_ROOT_HANDLE: u32 = 0x0001_0003;

struct HostGpuPciInfo {
    vendor_id: u32,
    device_id: u32,
    class_code: u32,
    model: String,
}

fn parse_sysfs_hex_u32(path: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(path).ok()?;
    let trimmed = text.trim();
    let hex = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")).unwrap_or(trimmed);
    u32::from_str_radix(hex, 16).ok()
}

fn host_gpu_pci_info() -> &'static HostGpuPciInfo {
    static INFO: std::sync::OnceLock<HostGpuPciInfo> = std::sync::OnceLock::new();
    INFO.get_or_init(|| {
        let mut best: Option<(u8, u32, u32, u32)> = None;
        if let Ok(entries) = std::fs::read_dir("/sys/bus/pci/devices") {
            for ent in entries.flatten() {
                let dir = ent.path();
                let Some(class_code) = parse_sysfs_hex_u32(&dir.join("class")) else { continue; };
                // PCI base class 0x03 = Display controller (0x030000 VGA, 0x030200 3D, 0x038000 other)
                if (class_code >> 16) != 0x03 {
                    continue;
                }
                let Some(vendor) = parse_sysfs_hex_u32(&dir.join("vendor")) else { continue; };
                let Some(device) = parse_sysfs_hex_u32(&dir.join("device")) else { continue; };
                // Prefer discrete NVIDIA (0x10de) -> AMD (0x1002) -> Intel (0x8086) -> any other display controller
                let prio = match vendor {
                    0x10de => 3,
                    0x1002 => 2,
                    0x8086 => 1,
                    _ => 0,
                };
                if best.is_none_or(|(bp, _, _, _)| prio > bp) {
                    best = Some((prio, vendor, device, class_code));
                }
            }
        }
        let (vendor_id, device_id, class_code, model) = match best {
            Some((_, 0x1002, d, c)) => (0x1002, d, c, format!("AMD Radeon GPU (0x{:04x})", d)),
            Some((_, 0x8086, d, c)) => (0x8086, d, c, format!("Intel Graphics (0x{:04x})", d)),
            // macOS dropped NVIDIA Metal drivers after 10.13 and ANGLE Metal / Chromium explicitly
            // blocklist vendor 0x10de on macOS. Present a Metal 3-supported discrete AMD Radeon Pro
            // PCI identity while executing on the host's native Vulkan 1.3 GPU.
            _ => (
                0x1002,
                0x73df,
                0x0003_0000,
                "AMD Radeon Pro W6800X (Obuntu Vulkan)".to_owned(),
            ),
        };
        HostGpuPciInfo { vendor_id, device_id, class_code, model }
    })
}

static IO_ITER_NEXT_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x0002_0001);
static IO_ITERATORS: std::sync::OnceLock<std::sync::Mutex<HashMap<u32, Vec<u32>>>> =
    std::sync::OnceLock::new();

fn io_iterators() -> &'static std::sync::Mutex<HashMap<u32, Vec<u32>>> {
    IO_ITERATORS.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

pub extern "C" fn cs_check_fix_disable() {}

pub extern "C" fn io_reg_entry_from_path(_port: u32, _path: *const c_char) -> u32 {
    IO_ROOT_HANDLE
}

pub extern "C" fn io_reg_entry_id_matching(entry_id: u64) -> *mut c_void {
    let dict = cf_dict_create_mutable(
        std::ptr::null(),
        2,
        k_cf_type_dict_key_callbacks_ptr(),
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const CfDictionaryValueCallBacks as *const c_void,
    );
    let key = new_cf_string_from_str("IORegistryEntryID");
    let num = cf_number_create(std::ptr::null(), 4, &(entry_id as i64) as *const i64 as *const c_void);
    cf_dict_set_value(dict, key, num);
    crate::sysctl::cf_release(key);
    crate::sysctl::cf_release(num);
    dict
}

pub extern "C" fn io_service_matching(name: *const c_char) -> *mut c_void {
    let dict = cf_dict_create_mutable(
        std::ptr::null(),
        2,
        k_cf_type_dict_key_callbacks_ptr(),
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const CfDictionaryValueCallBacks as *const c_void,
    );
    let key = new_cf_string_from_str("IOProviderClass");
    let cname = if name.is_null() {
        "IOService".to_owned()
    } else {
        unsafe { CStr::from_ptr(name).to_string_lossy().into_owned() }
    };
    let val = new_cf_string_from_str(&cname);
    cf_dict_set_value(dict, key, val);
    crate::sysctl::cf_release(key);
    crate::sysctl::cf_release(val);
    dict
}

pub extern "C" fn io_service_get_matching_service(_main_port: u32, matching: *mut c_void) -> u32 {
    // Per IOKit spec, IOServiceGetMatchingService consumes one reference of `matching`.
    if !matching.is_null() {
        crate::sysctl::cf_release(matching);
    }
    IO_GPU_SERVICE_HANDLE
}

pub extern "C" fn io_service_get_matching_services(
    _main_port: u32,
    matching: *mut c_void,
    existing_out: *mut u32,
) -> i32 {
    // Per IOKit spec, IOServiceGetMatchingServices consumes one reference of `matching`.
    if !matching.is_null() {
        crate::sysctl::cf_release(matching);
    }
    if existing_out.is_null() {
        return -536870206; // kIOReturnBadArgument
    }
    let iter_id = IO_ITER_NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    io_iterators().lock().unwrap().insert(iter_id, vec![IO_GPU_SERVICE_HANDLE]);
    unsafe { *existing_out = iter_id; }
    0 // KERN_SUCCESS
}

pub extern "C" fn io_iterator_next(iterator: u32) -> u32 {
    if let Ok(mut map) = io_iterators().lock() {
        if let Some(items) = map.get_mut(&iterator) {
            if !items.is_empty() {
                return items.remove(0);
            }
        }
    }
    0
}

pub extern "C" fn io_object_release(obj: u32) -> i32 {
    if obj >= 0x0002_0000 {
        if let Ok(mut map) = io_iterators().lock() {
            map.remove(&obj);
        }
    }
    0
}

pub extern "C" fn io_object_conforms_to(obj: u32, class_name: *const c_char) -> i32 {
    if obj == 0 || class_name.is_null() {
        return 0;
    }
    let name = unsafe { CStr::from_ptr(class_name).to_string_lossy() };
    i32::from(matches!(
        name.as_ref(),
        "IOPCIDevice" | "IOAccelerator" | "IOService" | "IORegistryEntry"
    ))
}

pub extern "C" fn io_registry_entry_get_registry_entry_id(entry: u32, entry_id: *mut u64) -> i32 {
    if entry_id.is_null() || entry == 0 {
        return 5; // KERN_FAILURE
    }
    // Matches `[MTLDevice registryID]` (`0x1000_0001`) in obuntu-bridge-gpu.
    unsafe { *entry_id = 0x1000_0001; }
    0 // KERN_SUCCESS
}

pub extern "C" fn io_create_plugin_interface_for_service(
    _service: u32,
    _plugin_type: *const c_void,
    _interface_type: *const c_void,
    the_interface: *mut *mut c_void,
    the_score: *mut i32,
) -> i32 {
    if !the_interface.is_null() {
        unsafe { *the_interface = std::ptr::null_mut(); }
    }
    if !the_score.is_null() {
        unsafe { *the_score = 0; }
    }
    5 // KERN_FAILURE
}

pub extern "C" fn io_reg_entry_get_parent_entry(
    entry: u32,
    _plane: *const c_char,
    parent_out: *mut u32,
) -> i32 {
    if parent_out.is_null() {
        return -536870206; // kIOReturnBadArgument
    }
    if entry == IO_GPU_SERVICE_HANDLE {
        unsafe { *parent_out = IO_GPU_PARENT_PCI_HANDLE; }
        0 // KERN_SUCCESS
    } else {
        unsafe { *parent_out = 0; }
        5 // KERN_FAILURE (terminates parent-walk loops cleanly)
    }
}

pub extern "C" fn io_reg_entry_create_cf_prop(
    _entry: u32,
    key: *const c_void,
    _alloc: *const c_void,
    _opts: u32,
) -> *mut c_void {
    let k = cf_string_to_rust(key).unwrap_or_default();
    match k.as_str() {
        "vendor-id" => {
            let bytes = host_gpu_pci_info().vendor_id.to_le_bytes();
            crate::sysctl::cf_data_create(std::ptr::null(), bytes.as_ptr(), 4)
        }
        "device-id" => {
            let bytes = host_gpu_pci_info().device_id.to_le_bytes();
            crate::sysctl::cf_data_create(std::ptr::null(), bytes.as_ptr(), 4)
        }
        "class-code" => {
            let bytes = host_gpu_pci_info().class_code.to_le_bytes();
            crate::sysctl::cf_data_create(std::ptr::null(), bytes.as_ptr(), 4)
        }
        "model" => {
            let mut bytes = host_gpu_pci_info().model.as_bytes().to_vec();
            bytes.push(0);
            crate::sysctl::cf_data_create(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize)
        }
        "IOClass" => new_cf_string_from_str("IOPCIDevice"),
        "IOPlatformUUID" | "IOPlatformSerialNumber" => {
            let raw = std::fs::read_to_string("/etc/machine-id")
                .unwrap_or_else(|_| "00112233445566778899aabbccddeeff".to_owned());
            let h: String = raw.trim().chars().take(32).collect();
            let val = if k == "IOPlatformUUID" && h.len() == 32 {
                format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32]).to_uppercase()
            } else {
                format!("OBU{}", &h[..h.len().min(9)].to_uppercase())
            };
            let cs = std::ffi::CString::new(val).unwrap_or_default();
            crate::sysctl::cf_string_create_with_cstr(std::ptr::null(), cs.as_ptr(), 0x0800_0100)
        }
        _ => std::ptr::null_mut(),
    }
}

pub extern "C" fn io_reg_entry_search_cf_prop(
    entry: u32,
    _plane: *const c_char,
    key: *const c_void,
    alloc: *const c_void,
    opts: u32,
) -> *mut c_void {
    io_reg_entry_create_cf_prop(entry, key, alloc, opts)
}

pub extern "C" fn io_reg_entry_create_cf_properties(
    entry: u32,
    properties_out: *mut *mut c_void,
    alloc: *const c_void,
    opts: u32,
) -> i32 {
    if properties_out.is_null() {
        return -536870206;
    }
    let dict = cf_dict_create_mutable(
        std::ptr::null(),
        8,
        k_cf_type_dict_key_callbacks_ptr(),
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const CfDictionaryValueCallBacks as *const c_void,
    );
    for key_name in ["vendor-id", "device-id", "class-code", "model", "IOClass"] {
        let k = new_cf_string_from_str(key_name);
        let v = io_reg_entry_create_cf_prop(entry, k, alloc, opts);
        if !v.is_null() {
            cf_dict_set_value(dict, k, v);
            crate::sysctl::cf_release(v);
        }
        crate::sysctl::cf_release(k);
    }
    unsafe { *properties_out = dict; }
    0 // KERN_SUCCESS
}

pub extern "C" fn ls_zero_u32(_a: usize, _b: usize) -> u32 { 0 }
pub extern "C" fn ma_default_f64(_a: usize, _b: *mut usize) -> f64 { 1.0 }
pub extern "C" fn ma_zero_f64(_a: usize, _b: *mut usize) -> f64 { 0.0 }
pub extern "C" fn io_zero_1(_a: usize) -> i32 { 0 }
pub extern "C" fn io_zero_4(_a: usize, _b: usize, _c: usize, _d: usize) -> i32 { 0 }
pub extern "C" fn io_err_3(_a: usize, _b: usize, _c: usize) -> i32 { -536870212 } // kIOReturnError
pub extern "C" fn io_err_4(_a: usize, _b: usize, _c: usize, _d: usize) -> i32 { -536870212 }
pub extern "C" fn io_err_5(_a: usize, _b: usize, _c: usize, _d: usize, _e: usize) -> i32 { -536870212 }
pub extern "C" fn io_void_1(_a: usize) {}
pub extern "C" fn io_void_2(_a: usize, _b: usize) {}
pub extern "C" fn io_notif_port_create(_master: u32) -> *mut c_void { Box::into_raw(Box::new(0u64)) as *mut c_void }
pub extern "C" fn io_notif_port_rls(_port: *mut c_void) -> *mut c_void { Box::into_raw(Box::new(0u64)) as *mut c_void }
pub extern "C" fn io_register_system_power(_refcon: *mut c_void, port_out: *mut *mut c_void, _cb: *const c_void, notifier_out: *mut u32) -> u32 {
    if !port_out.is_null() { unsafe { *port_out = Box::into_raw(Box::new(0u64)) as *mut c_void; } }
    if !notifier_out.is_null() { unsafe { *notifier_out = 1; } }
    1
}
pub extern "C" fn io_pm_assertion_create(_ty: *const c_void, _lvl: u32, _name: *const c_void, id_out: *mut u32) -> i32 {
    if !id_out.is_null() { unsafe { *id_out = 1; } }
    0
}
pub extern "C" fn io_pm_copy_cpu_power(dict_out: *mut *mut c_void) -> i32 {
    if !dict_out.is_null() { unsafe { *dict_out = std::ptr::null_mut(); } }
    -536870212 // kIOReturnError (no thermal throttle)
}
pub extern "C" fn io_pm_thermal_level(lvl_out: *mut u32) -> i32 {
    if !lvl_out.is_null() { unsafe { *lvl_out = 0; } }
    0
}
pub extern "C" fn io_power_source_type(_blob: *const c_void) -> *mut c_void {
    new_cf_string_from_str("AC Power")
}
pub extern "C" fn io_zero_2(_a: usize, _b: usize) -> i32 { 0 }
pub extern "C" fn pm_get_current_process(psn: *mut [u32; 2]) -> i16 {
    if !psn.is_null() { unsafe { *psn = [0, 2]; } }
    0
}
pub extern "C" fn pm_get_process_info(_psn: *const [u32; 2], info: *mut u8) -> i16 {
    if !info.is_null() {
        let len = unsafe { *(info as *const u32) as usize }.min(128);
        if len > 4 {
            unsafe { std::ptr::write_bytes(info.add(4), 0, len - 4); }
        }
    }
    0
}
pub extern "C" fn pm_get_process_pid(_psn: *const [u32; 2], pid_out: *mut i32) -> i16 {
    if !pid_out.is_null() { unsafe { *pid_out = std::process::id() as i32; } }
    0
}
pub extern "C" fn pm_same_process(a: *const [u32; 2], b: *const [u32; 2], same: *mut u8) -> i16 {
    if !same.is_null() {
        let eq = !a.is_null() && !b.is_null() && unsafe { *a == *b };
        unsafe { *same = if eq { 1 } else { 0 }; }
    }
    0
}

pub extern "C" fn sc_create_obj(_a: *const c_void, _b: *const c_void) -> *mut c_void { Box::into_raw(Box::new(0u64)) as *mut c_void }
pub extern "C" fn sc_create_obj3(_a: *const c_void, _b: *const c_void, _c: *const c_void) -> *mut c_void { Box::into_raw(Box::new(0u64)) as *mut c_void }
pub extern "C" fn sc_create_store(_a: *const c_void, _b: *const c_void, _c: *const c_void, _d: *const c_void) -> *mut c_void { Box::into_raw(Box::new(0u64)) as *mut c_void }
pub extern "C" fn sc_reachability_get_flags(_r: *const c_void, flags: *mut u32) -> bool {
    if !flags.is_null() { unsafe { *flags = 2; } } // kSCNetworkReachabilityFlagsReachable
    true
}
pub extern "C" fn sc_true_2(_a: usize, _b: usize) -> bool { true }
pub extern "C" fn sc_true_3(_a: usize, _b: usize, _c: usize) -> bool { true }
pub extern "C" fn sc_copy_empty_dict(_s: *const c_void) -> *mut c_void {
    crate::cf::cf_dict_create_mutable(std::ptr::null(), 0, &K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void, &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as *const c_void)
}
pub extern "C" fn sc_key_create(_a: *const c_void, _b: *const c_void, _c: *const c_void, _d: *const c_void) -> *mut c_void {
    new_cf_string_from_str("State:/Network/Global/IPv4")
}
pub extern "C" fn sc_copy_hostname(_s: *const c_void, _enc: *mut u32) -> *mut c_void {
    new_cf_string_from_str("obuntu")
}

static LOCAL_MSG_PORTS: std::sync::OnceLock<std::sync::Mutex<HashMap<String, usize>>> =
    std::sync::OnceLock::new();

pub extern "C" fn cf_message_port_create_local(
    _alloc: *const c_void,
    name: *const c_void,
    _callout: *const c_void,
    _context: *const c_void,
    should_free: *mut bool,
) -> *mut c_void {
    if !should_free.is_null() {
        unsafe { *should_free = false; }
    }
    let port_name = cf_string_to_rust(name).unwrap_or_default();
    let handle = Box::into_raw(Box::new(port_name.clone())) as *mut c_void;
    if !port_name.is_empty() {
        LOCAL_MSG_PORTS.get_or_init(|| std::sync::Mutex::new(HashMap::new())).lock().unwrap().insert(port_name, handle as usize);
    }
    handle
}

pub extern "C" fn cf_message_port_create_remote(_alloc: *const c_void, name: *const c_void) -> *mut c_void {
    let port_name = cf_string_to_rust(name).unwrap_or_default();
    LOCAL_MSG_PORTS
        .get_or_init(|| std::sync::Mutex::new(HashMap::new()))
        .lock()
        .unwrap()
        .get(&port_name)
        .copied()
        .unwrap_or(0) as *mut c_void
}

pub extern "C" fn cf_message_port_create_run_loop_source(_alloc: *const c_void, port: *mut c_void, _order: isize) -> *mut c_void {
    port
}

pub extern "C" fn cf_message_port_invalidate(_port: *mut c_void) {}

pub extern "C" fn cf_message_port_send_request(
    _remote: *mut c_void,
    _msgid: i32,
    _data: *const c_void,
    _send_timeout: f64,
    _rcv_timeout: f64,
    _reply_mode: *const c_void,
    _return_data: *mut *mut c_void,
) -> i32 {
    0
}

pub extern "C" fn cf_run_loop_add_source(_rl: *mut c_void, _source: *mut c_void, _mode: *const c_void) {}

pub extern "C" fn cf_run_loop_copy_current_mode(_rl: *mut c_void) -> *mut c_void {
    crate::sysctl::cf_retain(&STR_RUNLOOP_DEFAULT_MODE as *const CfConstString as *mut c_void)
}

pub extern "C" fn cf_run_loop_run() {
    crate::cf::cf_runloop_run_in_mode(std::ptr::null(), 0.05, false);
}

pub extern "C" fn cf_run_loop_wake_up(_rl: *mut c_void) {}

pub extern "C" fn cf_run_loop_timer_create(
    _alloc: *const c_void,
    _fire_date: f64,
    _interval: f64,
    _flags: usize,
    _order: isize,
    _cb: *const c_void,
    _ctx: *const c_void,
) -> *mut c_void {
    Box::into_raw(Box::new(0u64)) as *mut c_void
}

pub extern "C" fn cf_run_loop_source_create(_alloc: *const c_void, _order: isize, _ctx: *const c_void) -> *mut c_void {
    Box::into_raw(Box::new(0u64)) as *mut c_void
}

pub extern "C" fn cf_run_loop_observer_create(
    _alloc: *const c_void,
    _activities: usize,
    _repeats: bool,
    _order: isize,
    _cb: *const c_void,
    _ctx: *const c_void,
) -> *mut c_void {
    Box::into_raw(Box::new(0u64)) as *mut c_void
}

pub extern "C" fn cf_run_loop_timer_set_next_fire(_timer: *mut c_void, _fire_date: f64) {}
pub extern "C" fn cf_run_loop_contains_false(_rl: *const c_void, _item: *const c_void, _mode: *const c_void) -> bool { false }
pub extern "C" fn cf_run_loop_add_common_mode(_rl: *mut c_void, _mode: *const c_void) {}

static CF_NOTIF_CENTER: u64 = 0x4346_4e43_0000_0001;
pub extern "C" fn cf_notif_center_get() -> *mut c_void { (&CF_NOTIF_CENTER as *const u64) as *mut c_void }
pub extern "C" fn cf_notif_noop_2(_a: usize, _b: usize) {}
pub extern "C" fn cf_notif_noop_4(_a: usize, _b: usize, _c: usize, _d: usize) {}
pub extern "C" fn cf_notif_noop_5(_a: usize, _b: usize, _c: usize, _d: usize, _e: usize) {}
pub extern "C" fn cf_notif_noop_6(_a: usize, _b: usize, _c: usize, _d: usize, _e: usize, _f: usize) {}

pub extern "C" fn cf_run_loop_perform_block(_rl: *mut c_void, _mode: *const c_void, block: *mut c_void) {
    if (block as usize) > 0x1000 {
        let invoke = unsafe { *((block as *const usize).add(2)) };
        if invoke > 0x1000 {
            let f: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(invoke) };
            f(block);
        }
    }
}

fn system_tz_name_and_offset() -> (String, f64) {
    let name = std::fs::read_link("/etc/localtime")
        .ok()
        .and_then(|p| {
            let s = p.to_string_lossy().into_owned();
            s.split("zoneinfo/").nth(1).map(|z| z.to_owned())
        })
        .unwrap_or_else(|| "UTC".to_owned());
    #[repr(C)]
    #[derive(Default)]
    struct LinuxTm {
        tm_sec: c_int, tm_min: c_int, tm_hour: c_int, tm_mday: c_int,
        tm_mon: c_int, tm_year: c_int, tm_wday: c_int, tm_yday: c_int,
        tm_isdst: c_int, tm_gmtoff: isize, tm_zone: *const c_char,
    }
    unsafe extern "C" {
        fn time(t: *mut i64) -> i64;
        fn localtime_r(t: *const i64, res: *mut LinuxTm) -> *mut LinuxTm;
    }
    let now = unsafe { time(std::ptr::null_mut()) };
    let mut tm = LinuxTm::default();
    let off = if !unsafe { localtime_r(&now, &mut tm) }.is_null() { tm.tm_gmtoff as f64 } else { 0.0 };
    (name, off)
}

fn alloc_cf_timezone(name: &str, offset_secs: f64) -> *mut c_void {
    let cstr = std::ffi::CString::new(name).unwrap_or_else(|_| std::ffi::CString::new("UTC").unwrap());
    let cf_name = crate::sysctl::cf_string_create_with_cstr(std::ptr::null(), cstr.as_ptr(), 0x0800_0100);
    Box::into_raw(Box::new(crate::cf::CfTimeZoneObj {
        hdr: CfExtHeader { magic: CF_EXT_MAGIC, kind: crate::cf::KIND_TIMEZONE, refcount: AtomicUsize::new(1) },
        name: cf_name,
        offset_secs,
    })) as *mut c_void
}

pub extern "C" fn cf_timezone_copy_system() -> *mut c_void {
    let (name, off) = system_tz_name_and_offset();
    alloc_cf_timezone(&name, off)
}

pub extern "C" fn cf_timezone_create_with_name(_alloc: *const c_void, name: *const c_void, _try_abbrev: bool) -> *mut c_void {
    let s = cf_string_to_rust(name).unwrap_or_else(|| "UTC".to_owned());
    let (_, off) = system_tz_name_and_offset();
    alloc_cf_timezone(&s, if s == "UTC" || s == "GMT" { 0.0 } else { off })
}

pub extern "C" fn cf_timezone_create_with_offset(_alloc: *const c_void, ti: f64) -> *mut c_void {
    alloc_cf_timezone("GMT", ti)
}

pub extern "C" fn cf_timezone_get_name(tz: *const c_void) -> *const c_void {
    if !is_valid_ptr(tz) { return std::ptr::null(); }
    let o = unsafe { &*(tz as *const crate::cf::CfTimeZoneObj) };
    if o.hdr.magic == CF_EXT_MAGIC && o.hdr.kind == crate::cf::KIND_TIMEZONE { o.name as *const c_void } else { std::ptr::null() }
}

pub extern "C" fn cf_timezone_get_seconds_from_gmt(tz: *const c_void, _at: f64) -> f64 {
    if !is_valid_ptr(tz) { return 0.0; }
    let o = unsafe { &*(tz as *const crate::cf::CfTimeZoneObj) };
    if o.hdr.magic == CF_EXT_MAGIC && o.hdr.kind == crate::cf::KIND_TIMEZONE { o.offset_secs } else { 0.0 }
}

pub extern "C" fn cf_timezone_copy_abbrev(_tz: *const c_void, _at: f64) -> *mut c_void {
    crate::sysctl::cf_string_create_with_cstr(std::ptr::null(), b"UTC\0".as_ptr() as *const c_char, 0x0800_0100)
}

pub extern "C" fn cf_timezone_get_type_id() -> usize { 42 }

#[repr(C)]
#[derive(Copy, Clone)]
pub struct CfUuidBytes {
    pub bytes: [u8; 16],
}

pub extern "C" fn cf_uuid_create(_alloc: *const c_void) -> *mut c_void {
    unsafe extern "C" {
        fn getrandom(buf: *mut c_void, buflen: usize, flags: u32) -> isize;
    }
    let mut b = [0u8; 16];
    let _ = unsafe { getrandom(b.as_mut_ptr() as *mut c_void, 16, 0) };
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    Box::into_raw(Box::new(crate::cf::CfUuidObj {
        hdr: CfExtHeader { magic: CF_EXT_MAGIC, kind: crate::cf::KIND_UUID, refcount: AtomicUsize::new(1) },
        bytes: b,
    })) as *mut c_void
}

pub extern "C" fn cf_uuid_create_from_bytes(_alloc: *const c_void, bytes: CfUuidBytes) -> *mut c_void {
    Box::into_raw(Box::new(crate::cf::CfUuidObj {
        hdr: CfExtHeader { magic: CF_EXT_MAGIC, kind: crate::cf::KIND_UUID, refcount: AtomicUsize::new(1) },
        bytes: bytes.bytes,
    })) as *mut c_void
}

pub extern "C" fn cf_uuid_create_from_string(_alloc: *const c_void, s: *const c_void) -> *mut c_void {
    let raw = cf_string_to_rust(s).unwrap_or_default();
    let hex: String = raw.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    let mut b = [0u8; 16];
    for i in 0..16 {
        if 2 * i + 2 <= hex.len() {
            b[i] = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap_or(0);
        }
    }
    cf_uuid_create_from_bytes(std::ptr::null(), CfUuidBytes { bytes: b })
}

pub extern "C" fn cf_uuid_get_uuid_bytes(uuid: *const c_void) -> CfUuidBytes {
    if !is_valid_ptr(uuid) { return CfUuidBytes { bytes: [0; 16] }; }
    let o = unsafe { &*(uuid as *const crate::cf::CfUuidObj) };
    if o.hdr.magic == CF_EXT_MAGIC && o.hdr.kind == crate::cf::KIND_UUID {
        CfUuidBytes { bytes: o.bytes }
    } else {
        CfUuidBytes { bytes: [0; 16] }
    }
}

pub extern "C" fn cf_uuid_create_string(_alloc: *const c_void, uuid: *const c_void) -> *mut c_void {
    let b = cf_uuid_get_uuid_bytes(uuid).bytes;
    let s = format!(
        "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}\0",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    );
    crate::sysctl::cf_string_create_with_cstr(std::ptr::null(), s.as_ptr() as *const c_char, 0x0800_0100)
}

pub extern "C" fn cf_uuid_get_type_id() -> usize { 43 }

pub extern "C" fn cf_string_create_with_fs_rep(alloc: *const c_void, buf: *const c_char) -> *mut c_void {
    crate::sysctl::cf_string_create_with_cstr(alloc, buf, 0x0800_0100)
}

pub extern "C" fn cf_string_get_fs_rep(s: *const c_void, buf: *mut c_char, max_len: isize) -> bool {
    if buf.is_null() || max_len <= 0 { return false; }
    let Some(txt) = cf_string_to_rust(s) else { return false; };
    let bytes = txt.as_bytes();
    if bytes.len() + 1 > max_len as usize { return false; }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf as *mut u8, bytes.len());
        *buf.add(bytes.len()) = 0;
    }
    true
}

pub extern "C" fn cf_string_max_fs_rep_size(s: *const c_void) -> isize {
    let n = cf_string_to_rust(s).map(|t| t.len()).unwrap_or(0);
    (n * 4 + 16) as isize
}

pub extern "C" fn cf_string_create_with_chars(_alloc: *const c_void, chars: *const u16, num_chars: isize) -> *mut c_void {
    if chars.is_null() || num_chars <= 0 {
        return new_cf_string_from_str("");
    }
    let slice = unsafe { std::slice::from_raw_parts(chars, num_chars as usize) };
    let s = String::from_utf16_lossy(slice);
    new_cf_string_from_str(&s)
}

pub extern "C" fn cf_string_create_with_chars_nocopy(alloc: *const c_void, chars: *const u16, num_chars: isize, _dealloc: *const c_void) -> *mut c_void {
    cf_string_create_with_chars(alloc, chars, num_chars)
}

pub extern "C" fn cf_string_get_chars(s: *const c_void, range: CfRange, buf: *mut u16) {
    if buf.is_null() || range.length <= 0 || range.location < 0 { return; }
    let Some(txt) = cf_string_to_rust(s) else { return; };
    let u16s: Vec<u16> = txt.encode_utf16().collect();
    let start = (range.location as usize).min(u16s.len());
    let len = (range.length as usize).min(u16s.len().saturating_sub(start));
    unsafe { std::ptr::copy_nonoverlapping(u16s.as_ptr().add(start), buf, len); }
}

pub extern "C" fn cf_string_get_chars_ptr(_s: *const c_void) -> *const u16 {
    std::ptr::null()
}

pub extern "C" fn cf_string_get_bytes(
    s: *const c_void,
    range: CfRange,
    encoding: u32,
    _loss_byte: u8,
    _is_ext: bool,
    buffer: *mut u8,
    max_buf_len: isize,
    used_buf_len: *mut isize,
) -> isize {
    let Some(txt) = cf_string_to_rust(s) else {
        if !used_buf_len.is_null() { unsafe { *used_buf_len = 0; } }
        return 0;
    };
    let u16s: Vec<u16> = txt.encode_utf16().collect();
    let start = (range.location.max(0) as usize).min(u16s.len());
    let len = (range.length.max(0) as usize).min(u16s.len().saturating_sub(start));
    let sub = String::from_utf16_lossy(&u16s[start..start + len]);
    let out_bytes: Vec<u8> = if encoding == 0x0100 || encoding == 0x1400_0100 {
        // UTF-16LE
        sub.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
    } else {
        sub.into_bytes()
    };
    let copy_n = if buffer.is_null() || max_buf_len <= 0 {
        out_bytes.len()
    } else {
        let n = out_bytes.len().min(max_buf_len as usize);
        unsafe { std::ptr::copy_nonoverlapping(out_bytes.as_ptr(), buffer, n); }
        n
    };
    if !used_buf_len.is_null() {
        unsafe { *used_buf_len = copy_n as isize; }
    }
    len as isize
}

static STR_SM_USER: CfConstString = CfConstString {
    isa: &CF_CONSTANT_STRING_CLASS_REF,
    flags: 0x07c8,
    _pad: 0,
    data: b"kSMDomainUserLaunchd\0".as_ptr() as *const c_void,
    length: 20,
};
static STR_SM_SYSTEM: CfConstString = CfConstString {
    isa: &CF_CONSTANT_STRING_CLASS_REF,
    flags: 0x07c8,
    _pad: 0,
    data: b"kSMDomainSystemLaunchd\0".as_ptr() as *const c_void,
    length: 22,
};
pub static K_SM_DOMAIN_USER: SyncConstPtr = SyncConstPtr(&STR_SM_USER as *const CfConstString as *const c_void);
pub static K_SM_DOMAIN_SYSTEM: SyncConstPtr = SyncConstPtr(&STR_SM_SYSTEM as *const CfConstString as *const c_void);

pub extern "C" fn sm_job_remove(_domain: *const c_void, _label: *const c_void, _auth: *const c_void, _wait: bool, out_err: *mut *mut c_void) -> bool {
    if !out_err.is_null() { unsafe { *out_err = std::ptr::null_mut(); } }
    false
}
pub extern "C" fn sm_job_submit(_domain: *const c_void, _job: *const c_void, _auth: *const c_void, out_err: *mut *mut c_void) -> bool {
    if !out_err.is_null() { unsafe { *out_err = std::ptr::null_mut(); } }
    true
}
pub extern "C" fn sm_copy_all_jobs(_domain: *const c_void) -> *mut c_void {
    cf_array_create_mutable(std::ptr::null(), 0, &K_CF_TYPE_ARRAY_CALLBACKS as *const CfArrayCallBacks as *const c_void)
}
pub extern "C" fn sm_login_item_set(_id: *const c_void, _enabled: bool) -> bool { true }

pub extern "C" fn cf_string_compare(s1: *const c_void, s2: *const c_void, opts: usize) -> isize {
    let a = cf_string_to_rust(s1).unwrap_or_default();
    let b = cf_string_to_rust(s2).unwrap_or_default();
    let ord = if (opts & 1) != 0 { // kCFCompareCaseInsensitive
        a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase())
    } else {
        a.cmp(&b)
    };
    match ord {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

pub extern "C" fn cf_string_compare_opts(s1: *const c_void, s2: *const c_void, _range: CfRange, opts: usize) -> isize {
    cf_string_compare(s1, s2, opts)
}

pub extern "C" fn cf_string_has_prefix(s: *const c_void, pfx: *const c_void) -> bool {
    let a = cf_string_to_rust(s).unwrap_or_default();
    let b = cf_string_to_rust(pfx).unwrap_or_default();
    a.starts_with(&b)
}

pub extern "C" fn cf_string_has_suffix(s: *const c_void, sfx: *const c_void) -> bool {
    let a = cf_string_to_rust(s).unwrap_or_default();
    let b = cf_string_to_rust(sfx).unwrap_or_default();
    a.ends_with(&b)
}

pub extern "C" fn cf_string_create_copy(_alloc: *const c_void, s: *const c_void) -> *mut c_void {
    new_cf_string_from_str(&cf_string_to_rust(s).unwrap_or_default())
}

pub extern "C" fn cf_string_create_mutable_copy(_alloc: *const c_void, _max: isize, s: *const c_void) -> *mut c_void {
    new_cf_string_from_str(&cf_string_to_rust(s).unwrap_or_default())
}

pub extern "C" fn cf_string_create_with_substring(_alloc: *const c_void, s: *const c_void, range: CfRange) -> *mut c_void {
    let txt = cf_string_to_rust(s).unwrap_or_default();
    let u16s: Vec<u16> = txt.encode_utf16().collect();
    let start = (range.location.max(0) as usize).min(u16s.len());
    let len = (range.length.max(0) as usize).min(u16s.len().saturating_sub(start));
    new_cf_string_from_str(&String::from_utf16_lossy(&u16s[start..start + len]))
}

pub extern "C" fn cf_string_create_with_bytes(_alloc: *const c_void, bytes: *const u8, num_bytes: isize, _enc: u32, _ext: bool) -> *mut c_void {
    if bytes.is_null() || num_bytes <= 0 {
        return new_cf_string_from_str("");
    }
    let slice = unsafe { std::slice::from_raw_parts(bytes, num_bytes as usize) };
    new_cf_string_from_str(&String::from_utf8_lossy(slice))
}

pub extern "C" fn cf_string_find(s: *const c_void, sub: *const c_void, opts: usize) -> CfRange {
    let a = cf_string_to_rust(s).unwrap_or_default();
    let b = cf_string_to_rust(sub).unwrap_or_default();
    let found = if (opts & 1) != 0 {
        a.to_ascii_lowercase().find(&b.to_ascii_lowercase())
    } else {
        a.find(&b)
    };
    match found {
        Some(idx) => CfRange { location: idx as isize, length: b.len() as isize },
        None => CfRange { location: -1, length: 0 },
    }
}

pub extern "C" fn cf_url_create_with_fs_path(
    _alloc: *const c_void,
    path: *const c_void,
    _path_style: isize,
    is_dir: bool,
) -> *mut c_void {
    let s = cf_string_to_rust(path).unwrap_or_default();
    let cstr = std::ffi::CString::new(s.as_str()).unwrap_or_else(|_| std::ffi::CString::new("/").unwrap());
    crate::cf::cf_url_create_from_fs_rep(std::ptr::null(), cstr.as_ptr() as *const u8, s.len() as isize, is_dir)
}

pub extern "C" fn cf_url_copy_absolute_url(url: *const c_void) -> *mut c_void {
    crate::sysctl::cf_retain(url as *mut c_void)
}

pub extern "C" fn cf_url_copy_scheme(url: *const c_void) -> *mut c_void {
    let raw = crate::cf::extract_url_path(url).unwrap_or_default();
    if let Some(idx) = raw.find("://") {
        new_cf_string_from_str(&raw[..idx])
    } else {
        new_cf_string_from_str("file")
    }
}

pub extern "C" fn cf_url_has_dir_path(url: *const c_void) -> bool {
    crate::cf::extract_url_path(url).map(|p| p.ends_with('/') || Path::new(&p).is_dir()).unwrap_or(false)
}

pub extern "C" fn cf_url_copy_last_path_component(url: *const c_void) -> *mut c_void {
    let p = url_to_fs_path(url).unwrap_or_default();
    let last = Path::new(&p).file_name().and_then(|s| s.to_str()).unwrap_or("");
    new_cf_string_from_str(last)
}

pub extern "C" fn cf_url_deleting_last(_alloc: *const c_void, url: *const c_void) -> *mut c_void {
    let p = url_to_fs_path(url).unwrap_or_default();
    let parent = Path::new(&p).parent().and_then(|s| s.to_str()).unwrap_or("/");
    let cstr = std::ffi::CString::new(parent).unwrap_or_else(|_| std::ffi::CString::new("/").unwrap());
    crate::cf::cf_url_create_from_fs_rep(std::ptr::null(), cstr.as_ptr() as *const u8, parent.len() as isize, true)
}

pub extern "C" fn cf_url_appending_component(
    _alloc: *const c_void,
    url: *const c_void,
    comp: *const c_void,
    is_dir: bool,
) -> *mut c_void {
    let p = url_to_fs_path(url).unwrap_or_default();
    let c = cf_string_to_rust(comp).unwrap_or_default();
    let joined = Path::new(&p).join(&c).to_string_lossy().into_owned();
    let cstr = std::ffi::CString::new(joined.as_str()).unwrap_or_else(|_| std::ffi::CString::new("/").unwrap());
    crate::cf::cf_url_create_from_fs_rep(std::ptr::null(), cstr.as_ptr() as *const u8, joined.len() as isize, is_dir)
}

pub extern "C" fn cf_url_get_string(url: *const c_void) -> *mut c_void {
    let p = url_to_fs_path(url).unwrap_or_default();
    new_cf_string_from_str(&format!("file://{p}"))
}

pub extern "C" fn cf_url_create_with_string(_alloc: *const c_void, s: *const c_void, _base: *const c_void) -> *mut c_void {
    let raw = cf_string_to_rust(s).unwrap_or_default();
    let p = raw.strip_prefix("file://").unwrap_or(&raw);
    let cstr = std::ffi::CString::new(p).unwrap_or_else(|_| std::ffi::CString::new("/").unwrap());
    crate::cf::cf_url_create_from_fs_rep(std::ptr::null(), cstr.as_ptr() as *const u8, p.len() as isize, false)
}

pub extern "C" fn cf_bundle_create(_alloc: *const c_void, url: *const c_void) -> *mut c_void {
    let Some(path) = url_to_fs_path(url) else { return std::ptr::null_mut(); };
    if !Path::new(&path).exists() { return std::ptr::null_mut(); }
    Box::into_raw(Box::new(crate::cf::CfBundleObj {
        hdr: CfExtHeader { magic: CF_EXT_MAGIC, kind: KIND_BUNDLE, refcount: AtomicUsize::new(1) },
        path,
    })) as *mut c_void
}

fn bundle_path_str(bundle: *const c_void) -> Option<String> {
    if !is_valid_ptr(bundle) { return None; }
    let first = unsafe { *(bundle as *const u64) };
    if first == CF_EXT_MAGIC {
        let hdr = unsafe { &*(bundle as *const CfExtHeader) };
        if hdr.kind == KIND_BUNDLE {
            return Some(unsafe { &*(bundle as *const crate::cf::CfBundleObj) }.path.clone());
        }
    }
    None
}

pub extern "C" fn cf_bundle_get_info_dictionary(bundle: *const c_void) -> *mut c_void {
    let Some(p) = bundle_path_str(bundle) else { return std::ptr::null_mut(); };
    let cstr = std::ffi::CString::new(p.as_str()).unwrap_or_else(|_| std::ffi::CString::new("/").unwrap());
    let u = crate::cf::cf_url_create_from_fs_rep(std::ptr::null(), cstr.as_ptr() as *const u8, p.len() as isize, true);
    let dict = cf_bundle_copy_info_dictionary_in_directory(u);
    crate::sysctl::cf_release(u);
    dict
}

pub extern "C" fn cf_bundle_get_value_for_key(bundle: *const c_void, key: *const c_void) -> *const c_void {
    let dict = cf_bundle_get_info_dictionary(bundle);
    if dict.is_null() { return std::ptr::null(); }
    crate::cf::cf_dict_get_value(dict, key)
}

pub extern "C" fn cf_bundle_copy_resources_url(bundle: *const c_void) -> *mut c_void {
    let Some(p) = bundle_path_str(bundle) else { return std::ptr::null_mut(); };
    let r = if Path::new(&p).join("Contents/Resources").is_dir() {
        format!("{p}/Contents/Resources")
    } else if Path::new(&p).join("Resources").is_dir() {
        format!("{p}/Resources")
    } else {
        p
    };
    let cstr = std::ffi::CString::new(r.as_str()).unwrap_or_else(|_| std::ffi::CString::new("/").unwrap());
    crate::cf::cf_url_create_from_fs_rep(std::ptr::null(), cstr.as_ptr() as *const u8, r.len() as isize, true)
}

pub extern "C" fn cf_bundle_copy_executable_url(bundle: *const c_void) -> *mut c_void {
    let Some(p) = bundle_path_str(bundle) else { return std::ptr::null_mut(); };
    let dict = cf_bundle_get_info_dictionary(bundle);
    let exec_name = if !dict.is_null() {
        let k = new_cf_string_from_str("CFBundleExecutable");
        let v = crate::cf::cf_dict_get_value(dict, k);
        cf_string_to_rust(v)
    } else { None };
    let full = if let Some(en) = exec_name {
        let c1 = Path::new(&p).join("Contents/MacOS").join(&en);
        if c1.exists() { c1.to_string_lossy().into_owned() } else { Path::new(&p).join(&en).to_string_lossy().into_owned() }
    } else {
        p
    };
    let cstr = std::ffi::CString::new(full.as_str()).unwrap_or_else(|_| std::ffi::CString::new("/").unwrap());
    crate::cf::cf_url_create_from_fs_rep(std::ptr::null(), cstr.as_ptr() as *const u8, full.len() as isize, false)
}

pub extern "C" fn cf_bundle_get_identifier(bundle: *const c_void) -> *const c_void {
    let k = new_cf_string_from_str("CFBundleIdentifier");
    cf_bundle_get_value_for_key(bundle, k)
}

pub extern "C" fn cf_bundle_get_with_identifier(_id: *const c_void) -> *mut c_void {
    crate::cf::cf_bundle_get_main_bundle()
}

// --- CFNetwork & CFStream ---

#[repr(C)]
pub(crate) struct CfStreamObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) _is_write: bool,
    pub(crate) _host: String,
    pub(crate) _port: u32,
    pub(crate) properties: std::sync::Mutex<HashMap<String, usize>>,
}

impl Drop for CfStreamObj {
    fn drop(&mut self) {
        if let Ok(mut props) = self.properties.lock() {
            for (_, v) in props.drain() {
                if v != 0 {
                    crate::sysctl::cf_release(v as *mut c_void);
                }
            }
        }
    }
}

fn new_cf_stream(is_write: bool, host: String, port: u32) -> *mut c_void {
    Box::into_raw(Box::new(CfStreamObj {
        hdr: CfExtHeader {
            magic: CF_EXT_MAGIC,
            kind: KIND_STREAM,
            refcount: AtomicUsize::new(1),
        },
        _is_write: is_write,
        _host: host,
        _port: port,
        properties: std::sync::Mutex::new(HashMap::new()),
    })) as *mut c_void
}

pub extern "C" fn cf_network_copy_system_proxy_settings() -> *mut c_void {
    cf_dict_create_mutable(
        std::ptr::null(),
        0,
        k_cf_type_dict_key_callbacks_ptr(),
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const CfDictionaryValueCallBacks as *const c_void,
    )
}

pub extern "C" fn cf_network_copy_proxies_for_url(
    _url: *const c_void,
    _proxy_settings: *const c_void,
) -> *mut c_void {
    cf_array_create_mutable(
        std::ptr::null(),
        0,
        &K_CF_TYPE_ARRAY_CALLBACKS as *const CfArrayCallBacks as *const c_void,
    )
}

pub extern "C" fn cf_network_execute_pac_url(
    _pac_url: *const c_void,
    _target_url: *const c_void,
    _cb: *const c_void,
    _client_ctx: *const c_void,
) -> *mut c_void {
    crate::runloop::cf_runloop_source_create(std::ptr::null(), 0, std::ptr::null())
}

pub extern "C" fn cf_stream_create_pair_with_socket_to_host(
    _alloc: *const c_void,
    host: *const c_void,
    port: u32,
    read_stream: *mut *mut c_void,
    write_stream: *mut *mut c_void,
) {
    let host_str = cf_string_to_rust(host).unwrap_or_default();
    if !read_stream.is_null() {
        unsafe { *read_stream = new_cf_stream(false, host_str.clone(), port); }
    }
    if !write_stream.is_null() {
        unsafe { *write_stream = new_cf_stream(true, host_str, port); }
    }
}

pub extern "C" fn cf_read_stream_set_property(
    stream: *mut c_void,
    prop_name: *const c_void,
    prop_val: *const c_void,
) -> bool {
    if !is_valid_ptr(stream) {
        return false;
    }
    let s = unsafe { &*(stream as *const CfStreamObj) };
    if s.hdr.magic != CF_EXT_MAGIC || s.hdr.kind != KIND_STREAM {
        return false;
    }
    let Some(key) = cf_string_to_rust(prop_name) else {
        return false;
    };
    let mut props = s.properties.lock().unwrap();
    if prop_val.is_null() {
        if let Some(old) = props.remove(&key) {
            if old != 0 {
                crate::sysctl::cf_release(old as *mut c_void);
            }
        }
    } else {
        let retained = crate::sysctl::cf_retain(prop_val as *mut c_void) as usize;
        if let Some(old) = props.insert(key, retained) {
            if old != 0 {
                crate::sysctl::cf_release(old as *mut c_void);
            }
        }
    }
    true
}

pub extern "C" fn cf_read_stream_copy_property(
    stream: *const c_void,
    prop_name: *const c_void,
) -> *mut c_void {
    if !is_valid_ptr(stream) {
        return std::ptr::null_mut();
    }
    let s = unsafe { &*(stream as *const CfStreamObj) };
    if s.hdr.magic != CF_EXT_MAGIC || s.hdr.kind != KIND_STREAM {
        return std::ptr::null_mut();
    }
    let Some(key) = cf_string_to_rust(prop_name) else {
        return std::ptr::null_mut();
    };
    let props = s.properties.lock().unwrap();
    match props.get(&key).copied() {
        Some(v) if v != 0 => crate::sysctl::cf_retain(v as *mut c_void),
        _ => std::ptr::null_mut(),
    }
}
