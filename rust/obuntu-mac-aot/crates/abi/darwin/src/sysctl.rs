//! Linux->Darwin errno mapping (`sysctl` itself lives in `sysctl_db`),
//! and core refcounted `CoreFoundation` types (`CFString`, `CFData`, `CFAllocator`).

use std::ffi::{c_char, c_void, CStr};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Translate a Linux `errno` value into Darwin's BSD `errno` numbering.
pub fn linux_to_darwin_errno(e: i32) -> i32 {
    match e {
        11 => 35,  // EAGAIN / EWOULDBLOCK -> Darwin EAGAIN (35)
        35 => 11,  // EDEADLK -> Darwin EDEADLK (11)
        36 => 63,  // ENAMETOOLONG
        37 => 77,  // ENOLCK
        38 => 78,  // ENOSYS
        39 => 66,  // ENOTEMPTY
        40 => 62,  // ELOOP
        61 => 93,  // ENODATA -> Darwin ENOATTR (93)
        75 => 84,  // EOVERFLOW
        84 => 92,  // EILSEQ
        88 => 38,  // ENOTSOCK
        89 => 39,  // EDESTADDRREQ
        90 => 40,  // EMSGSIZE
        91 => 41,  // EPROTOTYPE
        92 => 42,  // ENOPROTOOPT
        93 => 43,  // EPROTONOSUPPORT
        94 => 44,  // ESOCKTNOSUPPORT
        95 => 45,  // EOPNOTSUPP -> Darwin ENOTSUP (45)
        96 => 46,  // EPFNOSUPPORT
        97 => 47,  // EAFNOSUPPORT
        98 => 48,  // EADDRINUSE
        99 => 49,  // EADDRNOTAVAIL
        100 => 50, // ENETDOWN
        101 => 51, // ENETUNREACH
        102 => 52, // ENETRESET
        103 => 53, // ECONNABORTED
        104 => 54, // ECONNRESET
        105 => 55, // ENOBUFS
        106 => 56, // EISCONN
        107 => 57, // ENOTCONN
        108 => 58, // ESHUTDOWN
        110 => 60, // ETIMEDOUT
        111 => 61, // ECONNREFUSED
        112 => 64, // EHOSTDOWN
        113 => 65, // EHOSTUNREACH
        114 => 37, // EALREADY
        115 => 36, // EINPROGRESS
        116 => 70, // ESTALE
        122 => 69, // EDQUOT
        125 => 89, // ECANCELED
        other => other,
    }
}

/// Translate a Darwin BSD `errno` value back into Linux `errno` numbering (for `strerror`).
pub fn darwin_to_linux_errno(e: i32) -> i32 {
    match e {
        11 => 35,  // Darwin EDEADLK -> Linux EDEADLK
        35 => 11,  // Darwin EAGAIN -> Linux EAGAIN
        36 => 115, // Darwin EINPROGRESS -> Linux EINPROGRESS
        37 => 114, // Darwin EALREADY
        38 => 88,  // Darwin ENOTSOCK
        39 => 89,  // Darwin EDESTADDRREQ
        40 => 90,  // Darwin EMSGSIZE
        41 => 91,  // Darwin EPROTOTYPE
        42 => 92,  // Darwin ENOPROTOOPT
        43 => 93,  // Darwin EPROTONOSUPPORT
        44 => 94,  // Darwin ESOCKTNOSUPPORT
        45 => 95,  // Darwin ENOTSUP / EOPNOTSUPP -> Linux EOPNOTSUPP
        46 => 96,  // Darwin EPFNOSUPPORT
        47 => 97,  // Darwin EAFNOSUPPORT
        48 => 98,  // Darwin EADDRINUSE
        49 => 99,  // Darwin EADDRNOTAVAIL
        50 => 100, // Darwin ENETDOWN
        51 => 101, // Darwin ENETUNREACH
        52 => 102, // Darwin ENETRESET
        53 => 103, // Darwin ECONNABORTED
        54 => 104, // Darwin ECONNRESET
        55 => 105, // Darwin ENOBUFS
        56 => 106, // Darwin EISCONN
        57 => 107, // Darwin ENOTCONN
        58 => 108, // Darwin ESHUTDOWN
        60 => 110, // Darwin ETIMEDOUT
        61 => 111, // Darwin ECONNREFUSED
        62 => 40,  // Darwin ELOOP
        63 => 36,  // Darwin ENAMETOOLONG
        64 => 112, // Darwin EHOSTDOWN
        65 => 113, // Darwin EHOSTUNREACH
        66 => 39,  // Darwin ENOTEMPTY
        69 => 122, // Darwin EDQUOT
        70 => 116, // Darwin ESTALE
        77 => 37,  // Darwin ENOLCK
        78 => 38,  // Darwin ENOSYS
        84 => 75,  // Darwin EOVERFLOW
        89 => 125, // Darwin ECANCELED
        92 => 84,  // Darwin EILSEQ
        93 => 61,  // Darwin ENOATTR -> Linux ENODATA
        other => other,
    }
}

pub use crate::sysctl_db::darwin_sysctlbyname;

// --- CoreFoundation Core Objects ---

/// Valid 64-byte zeroed dummy ISA header for CoreFoundation objects so Apple's
/// `libswiftCore.dylib` (`swift_unknownObjectRetain` / `Release`) can safely read
/// `*(isa + 0x20) & 2 == 0` and dispatch to `_objc_retain` / `_objc_release`.
#[repr(C, align(16))]
pub struct CfIsaHeader(pub [u64; 8]);

pub static CF_OBJ_ISA: CfIsaHeader = CfIsaHeader([0; 8]);
pub static CF_EXT_ISA: CfIsaHeader = CfIsaHeader([0; 8]);

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CfMagic(pub *const c_void);
unsafe impl Send for CfMagic {}
unsafe impl Sync for CfMagic {}

pub(crate) const CF_MAGIC: CfMagic = CfMagic((&raw const CF_OBJ_ISA) as *const c_void);

pub fn cf_isa_addrs() -> (usize, usize) {
    ((&raw const CF_OBJ_ISA) as usize, (&raw const CF_EXT_ISA) as usize)
}

#[inline]
pub fn is_cf_obj_magic(word0: u64) -> bool {
    word0 == (&raw const CF_OBJ_ISA) as u64
}

#[repr(u32)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CfTypeId {
    String = 7,
    Data = 20,
}

#[repr(C)]
pub struct CfObject {
    pub(crate) magic: CfMagic,
    pub(crate) type_id: CfTypeId,
    pub(crate) mutable: u32,
    pub(crate) refcount: AtomicUsize,
    pub(crate) bytes: Vec<u8>,
}

#[inline]
pub(crate) fn is_valid_ptr(p: *const c_void) -> bool {
    let addr = p as usize;
    addr >= 0x1000 && (addr & 7) == 0
}

pub extern "C" fn cf_allocator_get_default() -> *const c_void {
    std::ptr::null()
}

pub extern "C" fn cf_string_create_with_cstr(
    _alloc: *const c_void,
    cstr: *const c_char,
    _encoding: u32,
) -> *mut c_void {
    let mut bytes = if cstr.is_null() {
        Vec::new()
    } else {
        unsafe { CStr::from_ptr(cstr).to_bytes().to_vec() }
    };
    bytes.push(0);
    Box::into_raw(Box::new(CfObject {
        magic: CF_MAGIC, mutable: 0,
        type_id: CfTypeId::String,
        refcount: AtomicUsize::new(1),
        bytes,
    })) as *mut c_void
}

pub extern "C" fn cf_string_get_cstr_ptr(s: *const c_void, _enc: u32) -> *const c_char {
    if !is_valid_ptr(s) { return std::ptr::null(); }
    let obj = unsafe { &*(crate::bridging::readable(s as *const c_void) as *const CfObject) };
    if obj.magic == CF_MAGIC && obj.type_id == CfTypeId::String {
        return obj.bytes.as_ptr() as *const c_char;
    }
    crate::cf_extra::const_string_cstr_ptr(s)
}

pub extern "C" fn cf_string_get_length(s: *const c_void) -> isize {
    if !is_valid_ptr(s) { return 0; }
    let obj = unsafe { &*(crate::bridging::readable(s as *const c_void) as *const CfObject) };
    if obj.magic == CF_MAGIC && obj.type_id == CfTypeId::String {
        // Lengths count UTF-16 units, not bytes.
        let text = &obj.bytes[..obj.bytes.len().saturating_sub(1)];
        return if text.is_ascii() { text.len() } else { String::from_utf8_lossy(text).encode_utf16().count() } as isize;
    }
    crate::cf_extra::const_string_length(s)
}

pub extern "C" fn cf_data_create(_alloc: *const c_void, bytes: *const u8, len: isize) -> *mut c_void {
    let data = if bytes.is_null() || len <= 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(bytes, len as usize).to_vec() }
    };
    Box::into_raw(Box::new(CfObject {
        magic: CF_MAGIC, mutable: 0,
        type_id: CfTypeId::Data,
        refcount: AtomicUsize::new(1),
        bytes: data,
    })) as *mut c_void
}

pub extern "C" fn cf_data_create_with_bytes_no_copy(
    alloc: *const c_void,
    bytes: *const u8,
    len: isize,
    _bytes_deallocator: *const c_void,
) -> *mut c_void {
    cf_data_create(alloc, bytes, len)
}

pub extern "C" fn cf_data_create_mutable(_alloc: *const c_void, capacity: isize) -> *mut c_void {
    let cap = capacity.max(0) as usize;
    crate::bridging::make_mutable(Box::into_raw(Box::new(CfObject {
        magic: CF_MAGIC, mutable: 0,
        type_id: CfTypeId::Data,
        refcount: AtomicUsize::new(1),
        bytes: Vec::with_capacity(cap),
    })) as *mut c_void)
}

pub extern "C" fn cf_data_get_byte_ptr(d: *const c_void) -> *const u8 {
    if let Some(b) = crate::bridging::ask(d, "bytes", &[]) { return b as *const u8; }
    if !is_valid_ptr(d) { return std::ptr::null(); }
    let obj = unsafe { &*(crate::bridging::readable(d as *const c_void) as *const CfObject) };
    if obj.magic != CF_MAGIC || obj.type_id != CfTypeId::Data { return std::ptr::null(); }
    obj.bytes.as_ptr()
}

pub extern "C" fn cf_data_get_mutable_byte_ptr(d: *mut c_void) -> *mut u8 {
    if let Some(b) = crate::bridging::ask(d, "mutableBytes", &[]) { return b as *mut u8; }
    if !is_valid_ptr(d) { return std::ptr::null_mut(); }
    let obj = unsafe { &mut *(d as *mut CfObject) };
    if obj.magic != CF_MAGIC || obj.type_id != CfTypeId::Data { return std::ptr::null_mut(); }
    obj.bytes.as_mut_ptr()
}

pub extern "C" fn cf_data_get_length(d: *const c_void) -> isize {
    if let Some(n) = crate::bridging::ask(d, "length", &[]) { return n as isize; }
    if !is_valid_ptr(d) { return 0; }
    let obj = unsafe { &*(crate::bridging::readable(d as *const c_void) as *const CfObject) };
    if obj.magic != CF_MAGIC || obj.type_id != CfTypeId::Data { return 0; }
    obj.bytes.len() as isize
}

pub extern "C" fn cf_data_increase_length(d: *mut c_void, extra_len: isize) {
    if crate::bridging::told(d, "increaseLengthBy:", &[extra_len.max(0) as usize]) { return; }
    if !is_valid_ptr(d) || extra_len <= 0 { return; }
    let obj = unsafe { &mut *(d as *mut CfObject) };
    if obj.magic != CF_MAGIC || obj.type_id != CfTypeId::Data { return; }
    let new_len = obj.bytes.len().saturating_add(extra_len as usize);
    obj.bytes.resize(new_len, 0);
}

pub extern "C" fn cf_data_append_bytes(d: *mut c_void, bytes: *const u8, len: isize) {
    if crate::bridging::told(d, "appendBytes:length:", &[bytes as usize, len.max(0) as usize]) { return; }
    if !is_valid_ptr(d) || bytes.is_null() || len <= 0 { return; }
    let obj = unsafe { &mut *(d as *mut CfObject) };
    if obj.magic != CF_MAGIC || obj.type_id != CfTypeId::Data { return; }
    let slice = unsafe { std::slice::from_raw_parts(bytes, len as usize) };
    obj.bytes.extend_from_slice(slice);
}

pub extern "C" fn cf_string_append(s: *mut c_void, appended: *const c_void) {
    if crate::bridging::told(s, "appendString:", &[appended as usize]) { return; }
    if !is_valid_ptr(s) { return; }
    let obj = unsafe { &mut *(s as *mut CfObject) };
    if obj.magic != CF_MAGIC || obj.type_id != CfTypeId::String { return; }
    let Some(extra) = crate::cf_extra::cf_string_to_rust(appended) else { return; };
    if obj.bytes.last() == Some(&0) {
        obj.bytes.pop();
    }
    obj.bytes.extend_from_slice(extra.as_bytes());
    obj.bytes.push(0);
}

pub extern "C" fn cf_data_get_bytes(d: *const c_void, range: crate::cf_extra::CfRange, buf: *mut u8) {
    if !is_valid_ptr(d) || buf.is_null() || range.location < 0 || range.length <= 0 {
        return;
    }
    let obj = unsafe { &*(crate::bridging::readable(d as *const c_void) as *const CfObject) };
    if obj.magic != CF_MAGIC || obj.type_id != CfTypeId::Data {
        return;
    }
    let start = range.location as usize;
    if start >= obj.bytes.len() {
        return;
    }
    let count = (range.length as usize).min(obj.bytes.len() - start);
    if count > 0 {
        unsafe {
            std::ptr::copy_nonoverlapping(obj.bytes.as_ptr().add(start), buf, count);
        }
    }
}

/// Objects of the Objective-C runtime are Core Foundation's too. It is a layer above this one,
/// so it says how: whether something is one of its objects, and how to keep and let go of it.
pub struct ObjectCounting {
    pub is_object: fn(*mut c_void) -> bool,
    pub retain: extern "C" fn(*mut c_void) -> *mut c_void,
    pub release: extern "C" fn(*mut c_void),
}
static OBJECTS: std::sync::OnceLock<ObjectCounting> = std::sync::OnceLock::new();
pub fn set_object_counting(c: ObjectCounting) {
    let _ = OBJECTS.set(c);
}
fn objects_for(cf: *mut c_void) -> Option<&'static ObjectCounting> {
    OBJECTS.get().filter(|o| (o.is_object)(cf))
}

pub extern "C" fn cf_retain(cf: *mut c_void) -> *mut c_void {
    if is_valid_ptr(cf) {
        let magic = unsafe { *(cf as *const CfMagic) };
        if magic == CF_MAGIC {
            let obj = unsafe { &*(cf as *const CfObject) };
            obj.refcount.fetch_add(1, Ordering::Relaxed);
        } else if magic == crate::cf::CF_EXT_MAGIC {
            crate::cf::ext_retain(cf);
        } else if let Some(k) = crate::counted::kind_of(cf) {
            (k.retain)(cf);
        } else if let Some(o) = objects_for(cf) {
            (o.retain)(cf);
        }
    }
    cf
}

pub extern "C" fn cf_release(cf: *mut c_void) {
    if is_valid_ptr(cf) {
        let magic = unsafe { *(cf as *const CfMagic) };
        if magic == CF_MAGIC {
            let obj = unsafe { &*(cf as *const CfObject) };
            if obj.refcount.fetch_sub(1, Ordering::Release) == 1 {
                std::sync::atomic::fence(Ordering::Acquire);
                crate::bridging::gone(cf);
                unsafe { drop(Box::from_raw(cf as *mut CfObject)); }
            }
        } else if magic == crate::cf::CF_EXT_MAGIC {
            crate::cf::ext_release(cf);
        } else if let Some(k) = crate::counted::kind_of(cf) {
            (k.release)(cf);
        } else if let Some(o) = objects_for(cf) {
            (o.release)(cf);
        }
    }
}

pub extern "C" fn cf_get_retain_count(cf: *const c_void) -> isize {
    if !is_valid_ptr(cf) { return 0; }
    let magic = unsafe { *(cf as *const CfMagic) };
    if magic == CF_MAGIC {
        let obj = unsafe { &*(cf as *const CfObject) };
        obj.refcount.load(Ordering::Relaxed) as isize
    } else if magic == crate::cf::CF_EXT_MAGIC {
        crate::cf::ext_get_retain_count(cf)
    } else if crate::cf_extra::is_const_cfstring(cf) {
        isize::MAX
    } else {
        crate::bridging::ask(cf, "retainCount", &[]).map_or(1, |n| n as isize)
    }
}
