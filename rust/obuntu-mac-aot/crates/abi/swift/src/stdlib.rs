//! Swift stdlib runtime helpers: empty collection singletons, slowAlloc, Box, Error,
//! array copy/destroy, stdlib metadata/protocol descriptors, and ObjC bridging.

use crate::heap::{swift_allocObject, swift_release, swift_retain, SwiftHeapObject, IMMORTAL_RC};
use crate::metadata::{
    alloc_nominal_descriptor, alloc_protocol_descriptor, intern_mangled_type, make_pod_vwt,
    make_pod_vwt_with_xi, metadata_align, metadata_size, metadata_vwt,
    swift_getExistentialTypeMetadata, MetadataResponse, NominalTypeDescriptor, ProtocolDescriptor,
    ValueWitnessTable, KIND_ENUM, KIND_EXISTENTIAL, KIND_OPTIONAL, KIND_STRUCT, KIND_TUPLE,
};
use obuntu_abi_foundation::collections::{
    nsarray_from_vec,
};
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_foundation::values::{nsnumber_bool, nsnumber_double, nsnumber_int};
use obuntu_abi_objc::runtime::{
    is_objc_instance, objc_getClass, objc_msgSend, objc_retain,
};
use obuntu_abi_objc::selector::intern_sel;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

extern "C" {
    fn aligned_alloc(align: usize, size: usize) -> *mut c_void;
    fn malloc(size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
}

// --- Static Aligned Immortal Empty Collection Singletons ---

/// 16-byte aligned 128-byte immortal header matching Darwin's `__swiftEmptyArrayStorage`,
/// `__swiftEmptyDictionarySingleton`, and `__swiftEmptySetSingleton` (`__RawSetStorage` /
/// `__RawDictionaryStorage` with zeroed `_rawKeys`/`_rawValues` at `+0x30`/`+0x38` and
/// `_bitmap` from `+0x40`; the empty tables have one bucket, with every bit past it set).
#[repr(C, align(16))]
pub struct SwiftEmptyCollectionStorage {
    pub metadata: usize,
    pub refcounts: AtomicU64,
    pub count: usize,
    pub capacity_and_flags: usize,
    pub scale: u8,
    pub reserved_scale: u8,
    pub extra: u16,
    pub age: u32,
    pub seed: usize,
    pub raw_keys: usize,
    pub raw_values: usize,
    pub bitmap: [u64; 8],
}

pub static EMPTY_ARRAY_STORAGE: SwiftEmptyCollectionStorage = SwiftEmptyCollectionStorage {
    metadata: 0,
    refcounts: AtomicU64::new(IMMORTAL_RC),
    count: 0,
    capacity_and_flags: 0,
    scale: 0,
    reserved_scale: 0,
    extra: 0,
    age: 0,
    seed: 0,
    raw_keys: 0,
    raw_values: 0,
    bitmap: [0; 8],
};

pub static EMPTY_DICTIONARY_SINGLETON: SwiftEmptyCollectionStorage = SwiftEmptyCollectionStorage {
    metadata: 0,
    refcounts: AtomicU64::new(IMMORTAL_RC),
    count: 0,
    capacity_and_flags: 0,
    scale: 0,
    reserved_scale: 0,
    extra: 0,
    age: 0,
    seed: 0,
    raw_keys: 0,
    raw_values: 0,
    bitmap: [!1, 0, 0, 0, 0, 0, 0, 0],
};

pub static EMPTY_SET_SINGLETON: SwiftEmptyCollectionStorage = SwiftEmptyCollectionStorage {
    metadata: 0,
    refcounts: AtomicU64::new(IMMORTAL_RC),
    count: 0,
    capacity_and_flags: 0,
    scale: 0,
    reserved_scale: 0,
    extra: 0,
    age: 0,
    seed: 0,
    raw_keys: 0,
    // A set has no values: its bitmap starts here.
    raw_values: !1,
    bitmap: [0; 8],
};

pub fn empty_array_storage_ptr() -> *const SwiftEmptyCollectionStorage {
    &EMPTY_ARRAY_STORAGE as *const SwiftEmptyCollectionStorage
}

pub fn empty_dictionary_singleton_ptr() -> *const SwiftEmptyCollectionStorage {
    &EMPTY_DICTIONARY_SINGLETON as *const SwiftEmptyCollectionStorage
}

pub fn empty_set_singleton_ptr() -> *const SwiftEmptyCollectionStorage {
    &EMPTY_SET_SINGLETON as *const SwiftEmptyCollectionStorage
}

// --- Core Allocation & Boxes ---

static SLOW_ALLOCS: OnceLock<Mutex<HashSet<usize>>> = OnceLock::new();

fn slow_allocs() -> &'static Mutex<HashSet<usize>> {
    SLOW_ALLOCS.get_or_init(|| Mutex::new(HashSet::new()))
}

pub extern "C" fn swift_slowAlloc(bytes: usize, align_mask: usize) -> *mut c_void {
    let align = if align_mask == usize::MAX || align_mask == 0 {
        16
    } else {
        align_mask.saturating_add(1).clamp(16, 4096).next_power_of_two()
    };
    let size = bytes.max(1).saturating_add(align - 1) & !(align - 1);
    let ptr = unsafe { aligned_alloc(align, size) };
    if !ptr.is_null() {
        unsafe {
            std::ptr::write_bytes(ptr as *mut u8, 0, size);
        }
        slow_allocs().lock().unwrap().insert(ptr as usize);
    }
    ptr
}

pub extern "C" fn swift_slowDealloc(ptr: *mut c_void, _bytes: usize, _align_mask: usize) {
    if !ptr.is_null() && slow_allocs().lock().unwrap().remove(&(ptr as usize)) {
        unsafe {
            free(ptr);
        }
    }
}

#[repr(C)]
pub struct BoxPair {
    pub object: *mut SwiftHeapObject,
    pub buffer: *mut c_void,
}

pub extern "C" fn swift_allocBox(type_meta: *const c_void) -> BoxPair {
    let payload_sz = metadata_size(type_meta).max(8);
    let align_mask = metadata_align(type_meta).saturating_sub(1).min(4095);
    let payload_off = (16 + align_mask) & !align_mask;
    let total = payload_off + payload_sz;
    let obj = swift_allocObject(type_meta, total, align_mask.max(15));
    let buffer = if obj.is_null() {
        std::ptr::null_mut()
    } else {
        unsafe { (obj as *mut u8).add(payload_off) as *mut c_void }
    };
    BoxPair {
        object: obj,
        buffer,
    }
}

pub extern "C" fn swift_projectBox(box_obj: *mut SwiftHeapObject) -> *mut c_void {
    let addr = box_obj as usize;
    if addr < 0x10000 || addr >= 0x0000_8000_0000_0000 {
        return std::ptr::null_mut();
    }
    let meta = unsafe { (*box_obj).metadata };
    let align_mask = metadata_align(meta).saturating_sub(1).min(4095);
    let payload_off = (16 + align_mask) & !align_mask;
    unsafe { (box_obj as *mut u8).add(payload_off) as *mut c_void }
}

pub extern "C" fn swift_deallocBox(box_obj: *mut SwiftHeapObject) {
    swift_release(box_obj);
}

// --- Swift Error Objects ---

const ERROR_BOX_MAGIC: usize = 0x5357_4552_524f_5201;

#[repr(C)]
pub struct ErrorPair {
    pub object: *mut SwiftHeapObject,
    pub buffer: *mut c_void,
}

#[repr(C)]
pub struct ErrorValueResult {
    pub value: *mut c_void,
    pub type_meta: *const c_void,
    pub witness_table: *const c_void,
}

thread_local! {
    static LAST_ERROR: Cell<usize> = const { Cell::new(0) };
}

fn is_native_error_box(err: *const c_void) -> bool {
    if (err as usize) < 0x1000 || is_objc_instance(err) {
        return false;
    }
    unsafe { *(err as *const usize) == ERROR_BOX_MAGIC }
}

pub extern "C" fn swift_allocError(
    type_meta: *const c_void,
    conformance: *const c_void,
    initial_val: *mut c_void,
    is_take: bool,
) -> ErrorPair {
    let val_sz = metadata_size(type_meta).max(8);
    // Header: 16B HeapObject (metadata = ERROR_BOX_MAGIC) + 8B type_meta + 8B conformance = 32B
    let obj = swift_allocObject(ERROR_BOX_MAGIC as *const c_void, 32 + val_sz, 15);
    if obj.is_null() {
        return ErrorPair {
            object: std::ptr::null_mut(),
            buffer: std::ptr::null_mut(),
        };
    }
    unsafe {
        *((obj as *mut u8).add(16) as *mut usize) = type_meta as usize;
        *((obj as *mut u8).add(24) as *mut usize) = conformance as usize;
        let buf = (obj as *mut u8).add(32) as *mut c_void;
        if !initial_val.is_null() {
            if is_take {
                crate::metadata::value_take(type_meta, buf as *mut u8, initial_val as *mut u8);
            } else {
                crate::metadata::value_copy(type_meta, buf as *mut u8, initial_val as *const u8);
            }
        }
        ErrorPair {
            object: obj,
            buffer: buf,
        }
    }
}

pub extern "C" fn swift_deallocError(err: *mut SwiftHeapObject, _type_meta: *const c_void) {
    if !err.is_null() {
        crate::heap::swift_deallocObject(err, 0, 0);
    }
}

pub extern "C" fn swift_errorRetain(err: *mut SwiftHeapObject) -> *mut SwiftHeapObject {
    if is_objc_instance(err as *const c_void) {
        objc_retain(err as *mut c_void);
        return err;
    }
    swift_retain(err)
}

pub extern "C" fn swift_errorRelease(err: *mut SwiftHeapObject) {
    if is_objc_instance(err as *const c_void) {
        obuntu_abi_objc::runtime::objc_release(err as *mut c_void);
        return;
    }
    swift_release(err);
}

pub extern "C" fn swift_willThrow(err: *mut SwiftHeapObject) {
    LAST_ERROR.with(|c| c.set(err as usize));
}

pub fn last_thrown_error() -> *mut SwiftHeapObject {
    LAST_ERROR.with(|c| c.get() as *mut SwiftHeapObject)
}

pub extern "C" fn swift_getErrorValue(
    err: *mut c_void,
    scratch: *mut *mut c_void,
    out: *mut ErrorValueResult,
) {
    if err.is_null() || out.is_null() {
        return;
    }
    if is_native_error_box(err) {
        unsafe {
            let ty = *((err as *const u8).add(16) as *const *const c_void);
            let wt = *((err as *const u8).add(24) as *const *const c_void);
            let val = (err as *mut u8).add(32) as *mut c_void;
            *out = ErrorValueResult {
                value: val,
                type_meta: ty,
                witness_table: wt,
            };
        }
    } else {
        unsafe {
            if !scratch.is_null() {
                *scratch = err;
            }
            *out = ErrorValueResult {
                value: scratch as *mut c_void,
                type_meta: stdlib_types().t_any.meta,
                witness_table: stdlib_types().p_error as *const c_void,
            };
        }
    }
}

pub extern "C" fn swift_unexpectedError(
    err: *mut SwiftHeapObject,
    _file: *const u8,
    _file_len: isize,
    _is_ascii: bool,
    _line: usize,
) {
    LAST_ERROR.with(|c| c.set(err as usize));
}

pub extern "C" fn swift_errorInMain(err: *mut SwiftHeapObject) {
    LAST_ERROR.with(|c| c.set(err as usize));
}

pub extern "C" fn swift_reportError(_flags: u32, _message: *const c_char) {}

// --- Stdlib Runtime Utilities ---

static RNG_STATE: AtomicU64 = AtomicU64::new(0x9e37_79b9_7f4a_7c15);

pub extern "C" fn swift_stdlib_random(buf: *mut c_void, nbytes: usize) {
    if buf.is_null() || nbytes == 0 {
        return;
    }
    let slice = unsafe { std::slice::from_raw_parts_mut(buf as *mut u8, nbytes) };
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        if f.read_exact(slice).is_ok() {
            return;
        }
    }
    // Fallback deterministic xorshift64* mixed with wall clock
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(1);
    let mut x = RNG_STATE.fetch_xor(seed.wrapping_mul(0x2545_f491_4f6c_dd1d), Ordering::Relaxed) ^ seed;
    if x == 0 {
        x = 0xdead_beef_cafe_babe;
    }
    for chunk in slice.chunks_mut(8) {
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        let out = x.wrapping_mul(0x2545_f491_4f6c_dd1d).to_le_bytes();
        chunk.copy_from_slice(&out[..chunk.len()]);
    }
    RNG_STATE.store(x, Ordering::Relaxed);
}

pub extern "C" fn swift_stdlib_isStackAllocationSafe(byte_size: usize, alignment: usize) -> bool {
    byte_size <= 4096 && alignment <= 64
}

pub extern "C" fn swift_stdlib_getDescription(
    value: *const c_void,
    type_meta: *const c_void,
) -> SwiftString {
    if value.is_null() {
        return SwiftString::from_bytes(b"nil");
    }
    let st = stdlib_types();
    let text = if type_meta == st.t_int.meta || type_meta == st.t_int64.meta {
        unsafe { *(value as *const i64) }.to_string()
    } else if type_meta == st.t_uint.meta || type_meta == st.t_uint64.meta {
        unsafe { *(value as *const u64) }.to_string()
    } else if type_meta == st.t_int32.meta {
        unsafe { *(value as *const i32) }.to_string()
    } else if type_meta == st.t_uint32.meta {
        unsafe { *(value as *const u32) }.to_string()
    } else if type_meta == st.t_int8.meta {
        unsafe { *(value as *const i8) }.to_string()
    } else if type_meta == st.t_uint8.meta {
        unsafe { *(value as *const u8) }.to_string()
    } else if type_meta == st.t_bool.meta {
        if unsafe { *(value as *const u8) } != 0 {
            "true".to_owned()
        } else {
            "false".to_owned()
        }
    } else if type_meta == st.t_double.meta {
        unsafe { *(value as *const f64) }.to_string()
    } else if type_meta == st.t_float.meta {
        unsafe { *(value as *const f32) }.to_string()
    } else if type_meta == st.t_string.meta {
        unsafe { *(value as *const SwiftString) }.to_utf8_string()
    } else {
        format!("SwiftValue(0x{:x})", value as usize)
    };
    SwiftString::from_bytes(text.as_bytes())
}

// --- Array Buffer Helpers ---

pub extern "C" fn swift_arrayInitWithCopy(
    dest: *mut c_void,
    src: *mut c_void,
    count: usize,
    type_meta: *const c_void,
) {
    if dest.is_null() || src.is_null() || count == 0 {
        return;
    }
    let stride = crate::metadata::metadata_stride(type_meta);
    for i in 0..count {
        unsafe { crate::metadata::value_copy(type_meta, (dest as *mut u8).add(i * stride), (src as *const u8).add(i * stride)) };
    }
}

/// `swift_arrayInitWithTakeNoAlias`, `...FrontToBack` and `...BackToFront`: moves elements to
/// uninitialized memory, which may overlap where they were.
pub extern "C" fn swift_arrayInitWithTake(dest: *mut c_void, src: *mut c_void, count: usize, type_meta: *const c_void) {
    const NOT_BITWISE_TAKABLE: u32 = 0x0010_0000;
    let stride = crate::metadata::metadata_stride(type_meta);
    let vwt = crate::metadata::metadata_vwt(type_meta);
    let (dest, src) = (dest as *mut u8, src as *mut u8);
    if vwt.is_null() || unsafe { (*vwt).flags } & NOT_BITWISE_TAKABLE == 0 {
        return unsafe { std::ptr::copy(src, dest, count * stride) };
    }
    let take = |i: usize| unsafe { crate::metadata::value_take(type_meta, dest.add(i * stride), src.add(i * stride)) };
    if dest <= src { (0..count).for_each(take) } else { (0..count).rev().for_each(take) }
}

pub extern "C" fn swift_arrayDestroy(
    _begin: *mut c_void,
    _count: usize,
    _type_meta: *const c_void,
) {
}

// --- Swift 5 String / Array / Dictionary / Set ABI Bridges ---

const SMALL_STRING_TAG: u64 = 0xe000_0000_0000_0000;
const HEAP_STRING_TAG: u64 = 0x8000_0000_0000_0000;

/// Exact 16-byte Swift 5 `String` value representation.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SwiftString {
    pub count_and_flags: u64,
    pub object: u64,
}

impl SwiftString {
    pub fn from_bytes(bytes: &[u8]) -> Self {
        if bytes.len() <= 15 {
            let mut raw = [0u8; 16];
            raw[..bytes.len()].copy_from_slice(bytes);
            let lo = u64::from_le_bytes(raw[0..8].try_into().unwrap());
            let mut hi = u64::from_le_bytes(raw[8..16].try_into().unwrap());
            hi &= 0x00ff_ffff_ffff_ffff;
            hi |= SMALL_STRING_TAG | ((bytes.len() as u64) << 56);
            Self {
                count_and_flags: lo,
                object: hi,
            }
        } else {
            // Allocate a genuine 32-byte Darwin immortal `__StringStorage` header followed by
            // UTF-8 payload at `+0x20` + NUL terminator so BOTH compiled Darwin Swift guest code
            // (`(object & 0x0000_ffff_ffff_ffff) + 32`) and our `to_utf8_string()` read the exact
            // same bytes without ever reading 32 bytes out of bounds!
            let total = 32 + bytes.len() + 1;
            let buf = unsafe { malloc(total) } as *mut u8;
            let flags_hi: u64 = if bytes.is_ascii() {
                0xf000_0000_0000_0000 // isASCII | isNFC | isNative | isTailAllocated
            } else {
                0x3000_0000_0000_0000 // isNative | isTailAllocated
            };
            let count_and_flags = flags_hi | (bytes.len() as u64);
            if !buf.is_null() {
                unsafe {
                    std::ptr::write_bytes(buf, 0, 32);
                    *(buf.add(0x08) as *mut u64) = IMMORTAL_RC;
                    *(buf.add(0x10) as *mut u64) = count_and_flags;
                    *(buf.add(0x18) as *mut u64) = bytes.len() as u64;
                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf.add(32), bytes.len());
                    *buf.add(32 + bytes.len()) = 0;
                }
            }
            Self {
                count_and_flags,
                object: (buf as u64) | HEAP_STRING_TAG,
            }
        }
    }

    pub fn to_utf8_string(self) -> String {
        let top_nibble = self.object & 0xf000_0000_0000_0000;
        if top_nibble == SMALL_STRING_TAG || top_nibble == 0xf000_0000_0000_0000 {
            let len = ((self.object >> 56) & 0x0f) as usize;
            let mut raw = [0u8; 16];
            raw[0..8].copy_from_slice(&self.count_and_flags.to_le_bytes());
            raw[8..16].copy_from_slice(&self.object.to_le_bytes());
            String::from_utf8_lossy(&raw[..len.min(15)]).into_owned()
        } else {
            let hi16 = self.object >> 48;
            let tag_valid = (hi16 & 0x0fff) == 0;
            let is_immortal = hi16 == 0x8000;
            let is_foreign = tag_valid && (hi16 & 0x4000) != 0;
            // Reject non-pointer bit patterns (e.g. raw ASCII bytes in top 16 bits where bits 48..59
            // are non-zero — real Swift 5/6 pointer tags ALWAYS have bits 48..59 == 0).
            if !tag_valid {
                let mut raw = [0u8; 16];
                raw[0..8].copy_from_slice(&self.count_and_flags.to_le_bytes());
                raw[8..16].copy_from_slice(&self.object.to_le_bytes());
                if raw.iter().all(|&b| (0x20..=0x7e).contains(&b)) {
                    return String::from_utf8_lossy(&raw).into_owned();
                }
                return String::new();
            }
            let ptr_val = (self.object & 0x0000_ffff_ffff_ffff) as usize;
            if ptr_val < 0x1000 || ptr_val >= 0x0000_8000_0000_0000 {
                return String::new();
            }
            if (is_foreign || hi16 == 0) && is_objc_instance(ptr_val as *const c_void) {
                return nsstring_to_string(ptr_val as *const c_void).unwrap_or_default();
            }
            let len = (self.count_and_flags & 0x0000_ffff_ffff_ffff) as usize;
            if len == 0 || len > (16 * 1024 * 1024) {
                return String::new();
            }
            // Note: Apple Swift 5 large immortal strings bias the pointer by -32 (`_Object._bias`)
            // when bit 62 is 0 and bit 63 is 1 AND count_and_flags has Swift's immortal/native flags
            // in bits 48..63 (whereas our own `from_bytes` writes plain `bytes.len()` with flags == 0).
            let raw_ptr = if is_immortal && !is_foreign && (self.count_and_flags >> 48) != 0 {
                (ptr_val.wrapping_add(32)) as *const u8
            } else {
                ptr_val as *const u8
            };
            String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(raw_ptr, len) }).into_owned()
        }
    }
}

pub extern "C" fn swift_string_init_utf8(
    ptr: *const u8,
    len: usize,
    _is_ascii: bool,
) -> SwiftString {
    if ptr.is_null() || len == 0 {
        return SwiftString::from_bytes(&[]);
    }
    SwiftString::from_bytes(unsafe { std::slice::from_raw_parts(ptr, len) })
}

pub extern "C" fn swift_string_count(s: SwiftString) -> usize {
    s.to_utf8_string().chars().count()
}

pub extern "C" fn swift_string_append(dst: *mut SwiftString, rhs: SwiftString) {
    if (dst as usize) < 0x1000 || (dst as usize) & 7 != 0 {
        return;
    }
    let mut text = unsafe { (*dst).to_utf8_string() };
    text.push_str(&rhs.to_utf8_string());
    unsafe {
        *dst = SwiftString::from_bytes(text.as_bytes());
    }
}

fn swiftcc_string_append_impl(f: &mut crate::swiftcc::SwiftFrame) {
    let dst = f.self_ as *mut SwiftString;
    let rhs = SwiftString {
        count_and_flags: f.gpr[0] as u64,
        object: f.gpr[1] as u64,
    };
    swift_string_append(dst, rhs);
}
crate::swift_entry!(swiftcc_string_append, swiftcc_string_append_impl);

pub fn swiftcc_string_append_addr() -> usize {
    crate::swift_entry_addr!(swiftcc_string_append)
}

pub extern "C" fn swift_string_lowercased(s: SwiftString) -> SwiftString {
    let lower = s.to_utf8_string().to_lowercase();
    SwiftString::from_bytes(lower.as_bytes())
}

pub extern "C" fn swift_string_uppercased(s: SwiftString) -> SwiftString {
    let upper = s.to_utf8_string().to_uppercase();
    SwiftString::from_bytes(upper.as_bytes())
}

pub extern "C" fn swift_string_is_empty(s: SwiftString) -> bool {
    s.to_utf8_string().is_empty()
}

pub extern "C" fn swift_string_has_prefix(prefix: SwiftString, s: SwiftString) -> bool {
    s.to_utf8_string().starts_with(&prefix.to_utf8_string())
}

pub extern "C" fn swift_string_has_suffix(suffix: SwiftString, s: SwiftString) -> bool {
    s.to_utf8_string().ends_with(&suffix.to_utf8_string())
}

#[repr(C)]
pub struct SwiftArrayAllocResult {
    pub array_storage: *mut SwiftHeapObject,
    pub elem_ptr: *mut c_void,
}

pub extern "C" fn swift_allocate_uninitialized_array(
    count: usize,
    elem_meta: *const c_void,
) -> SwiftArrayAllocResult {
    if count == 0 {
        let empty = empty_array_storage_ptr() as *mut SwiftHeapObject;
        return SwiftArrayAllocResult {
            array_storage: empty,
            elem_ptr: unsafe { (empty as *mut u8).add(32) as *mut c_void },
        };
    }
    let elem_sz = crate::metadata::metadata_stride(elem_meta).max(1);
    // 16B HeapObject + 8B count + 8B capacity + elements
    let obj = swift_allocObject(elem_meta, 32 + count * elem_sz, 15);
    let elem_ptr = if obj.is_null() {
        std::ptr::null_mut()
    } else {
        unsafe {
            *((obj as *mut u8).add(16) as *mut usize) = count;
            *((obj as *mut u8).add(24) as *mut usize) = count << 1; // capacity, then a flag bit
            (obj as *mut u8).add(32) as *mut c_void
        }
    };
    SwiftArrayAllocResult {
        array_storage: obj,
        elem_ptr,
    }
}

pub extern "C" fn swift_array_end_mutation(_storage: *mut SwiftHeapObject) {}

// --- Foundation / Objective-C Collection & Error Bridging ---

pub extern "C" fn swift_string_bridge_to_objc(s: SwiftString) -> *mut c_void {
    init_foundation_classes();
    nsstring_from_str(&s.to_utf8_string())
}

pub extern "C" fn swift_string_bridge_from_objc(ns_str: *const c_void) -> SwiftString {
    init_foundation_classes();
    let text = nsstring_to_string(ns_str).unwrap_or_default();
    SwiftString::from_bytes(text.as_bytes())
}

pub extern "C" fn swift_array_bridge_to_objc(
    storage: *const SwiftHeapObject,
    _elem_meta: *const c_void,
) -> *mut c_void {
    init_foundation_classes();
    if storage.is_null() || storage as usize == empty_array_storage_ptr() as usize {
        return nsarray_from_vec(Vec::new());
    }
    if crate::metadata::is_valid_user_ptr(_elem_meta as usize, 8) {
        return crate::bridge_values::bridge_array_storage(storage as *const c_void, _elem_meta);
    }
    let count = unsafe { *((storage as *const u8).add(16) as *const usize) };
    let mut items = Vec::with_capacity(count.min(65536));
    let base = unsafe { (storage as *const u8).add(32) as *const *mut c_void };
    for i in 0..count.min(65536) {
        items.push(unsafe { *base.add(i) });
    }
    nsarray_from_vec(items)
}

/// `_bridgeAnythingNonVerbatimToObjectiveC(_: __owned T)`: as the function below, taking the
/// value.
extern "C" fn swift_bridge_anything_consuming(value: *mut c_void, type_meta: *const c_void) -> *mut c_void {
    let object = crate::bridge_values::bridge_value_at(value, type_meta);
    crate::metadata::value_destroy(type_meta, value as *mut u8);
    object
}

pub extern "C" fn swift_bridge_anything_to_objc(
    value_ptr: *const c_void,
    type_meta: *const c_void,
) -> *mut c_void {
    init_foundation_classes();
    if value_ptr.is_null() {
        return std::ptr::null_mut();
    }
    let st = stdlib_types();
    if type_meta == st.t_string.meta {
        let s = unsafe { *(value_ptr as *const SwiftString) };
        return nsstring_from_str(&s.to_utf8_string());
    }
    if type_meta == st.t_int.meta || type_meta == st.t_int64.meta {
        return nsnumber_int(unsafe { *(value_ptr as *const i64) });
    }
    if type_meta == st.t_int32.meta {
        return nsnumber_int(unsafe { *(value_ptr as *const i32) } as i64);
    }
    if type_meta == st.t_int8.meta {
        return nsnumber_int(unsafe { *(value_ptr as *const i8) } as i64);
    }
    if type_meta == st.t_uint.meta || type_meta == st.t_uint64.meta {
        return nsnumber_int(unsafe { *(value_ptr as *const u64) } as i64);
    }
    if type_meta == st.t_uint32.meta {
        return nsnumber_int(unsafe { *(value_ptr as *const u32) } as i64);
    }
    if type_meta == st.t_uint8.meta {
        return nsnumber_int(unsafe { *(value_ptr as *const u8) } as i64);
    }
    if type_meta == st.t_bool.meta {
        return nsnumber_bool(unsafe { *(value_ptr as *const u8) } != 0);
    }
    if type_meta == st.t_double.meta {
        return nsnumber_double(unsafe { *(value_ptr as *const f64) });
    }
    if type_meta == st.t_float.meta {
        return nsnumber_double(unsafe { *(value_ptr as *const f32) } as f64);
    }
    let candidate = unsafe { *(value_ptr as *const *mut c_void) };
    if is_objc_instance(candidate) {
        objc_retain(candidate);
        return candidate;
    }
    if crate::from_objc::object_backed_class(type_meta as u64).is_some() {
        return objc_retain(unsafe { *(value_ptr as *const *mut c_void) });
    }
    if crate::metadata::lookup_known_mangled_type("10Foundation4UUIDV").is_some_and(|t| t as *const c_void == type_meta) {
        let new = objc_msgSend(objc_getClass(c"NSUUID".as_ptr()) as *mut c_void, intern_sel("alloc"), 0, 0, 0, 0);
        return objc_msgSend(new, intern_sel("initWithUUIDBytes:"), value_ptr as usize, 0, 0, 0);
    }
    let desc = swift_stdlib_getDescription(value_ptr, type_meta);
    nsstring_from_str(&desc.to_utf8_string())
}

/// A Swift error as an `NSError`: itself when it is one, else one with the domain and code
/// its type gives. Returns it with a reference for the caller.
pub extern "C" fn swift_convert_error_to_nserror(err: *mut c_void) -> *mut c_void {
    init_foundation_classes();
    if err.is_null() {
        return std::ptr::null_mut();
    }
    if !is_native_error_box(err) {
        return if is_objc_instance(err) { objc_retain(err) } else { std::ptr::null_mut() };
    }
    let word = |at: usize| unsafe { *((err as *const u8).add(at) as *const u64) };
    let (domain, code) = crate::protocols::error_domain_and_code(err as u64 + 32, word(16), word(24));
    let domain = nsstring_from_str(&domain);
    let cls = objc_getClass(c"NSError".as_ptr()) as *mut c_void;
    let e = objc_msgSend(cls, intern_sel("errorWithDomain:code:userInfo:"), domain as usize, code as usize, 0, 0);
    obuntu_abi_objc::dispatch::objc_release(domain);
    e
}

/// `_swift_stdlib_bridgeErrorToNSError`: as above, taking over the caller's reference.
extern "C" fn swift_bridge_error_to_nserror(err: *mut c_void) -> *mut c_void {
    let e = swift_convert_error_to_nserror(err);
    swift_errorRelease(err as *mut SwiftHeapObject);
    e
}

pub extern "C" fn swift_convert_nserror_to_error(ns_err: *mut c_void) -> *mut c_void {
    init_foundation_classes();
    if !ns_err.is_null() && is_objc_instance(ns_err) {
        objc_retain(ns_err);
        return ns_err;
    }
    let mut code: i64 = 0;
    let pair = swift_allocError(
        stdlib_types().t_int.meta,
        stdlib_types().p_error as *const c_void,
        &mut code as *mut i64 as *mut c_void,
        false,
    );
    pair.object as *mut c_void
}

// --- Core Swift Stdlib Type Metadata & Protocol Descriptor Records ---

#[derive(Clone, Copy)]
pub struct StdlibTypeRecord {
    pub meta: *const c_void,
    pub desc: *const NominalTypeDescriptor,
    pub vwt: *const ValueWitnessTable,
}

unsafe impl Sync for StdlibTypeRecord {}
unsafe impl Send for StdlibTypeRecord {}

pub struct StdlibTypes {
    pub t_int: StdlibTypeRecord,
    pub t_uint: StdlibTypeRecord,
    pub t_bool: StdlibTypeRecord,
    pub t_float: StdlibTypeRecord,
    pub t_double: StdlibTypeRecord,
    pub t_string: StdlibTypeRecord,
    pub t_array: StdlibTypeRecord,
    pub t_dict: StdlibTypeRecord,
    pub t_set: StdlibTypeRecord,
    pub t_optional: StdlibTypeRecord,
    pub t_any: StdlibTypeRecord,
    pub t_void: StdlibTypeRecord,
    pub t_never: StdlibTypeRecord,
    pub t_any_object_meta: *const c_void,
    pub vwt_thick_fn: *const ValueWitnessTable,
    pub vwt_metatype: *const ValueWitnessTable,
    pub vwt_i16: *const ValueWitnessTable,
    pub vwt_i128: *const ValueWitnessTable,
    pub t_int32: StdlibTypeRecord,
    pub t_int64: StdlibTypeRecord,
    pub t_uint32: StdlibTypeRecord,
    pub t_uint64: StdlibTypeRecord,
    pub t_uint8: StdlibTypeRecord,
    pub t_int8: StdlibTypeRecord,
    pub t_selector: StdlibTypeRecord,
    pub t_objc_bool: StdlibTypeRecord,
    pub p_error: *const ProtocolDescriptor,
    pub p_hashable: *const ProtocolDescriptor,
    pub p_equatable: *const ProtocolDescriptor,
    pub p_comparable: *const ProtocolDescriptor,
    pub p_custom_string: *const ProtocolDescriptor,
    pub p_codable: *const ProtocolDescriptor,
    pub p_encodable: *const ProtocolDescriptor,
    pub p_decodable: *const ProtocolDescriptor,
    pub p_sendable: *const ProtocolDescriptor,
    pub p_identifiable: *const ProtocolDescriptor,
}

unsafe impl Sync for StdlibTypes {}
unsafe impl Send for StdlibTypes {}

fn make_stdlib_type(
    mangled: &str,
    name: &'static str,
    kind: usize,
    size: usize,
    align: usize,
) -> StdlibTypeRecord {
    let desc = alloc_nominal_descriptor(0x0000_0051, name);
    let (meta, vwt) = intern_mangled_type(mangled, kind, size, align, desc as *const c_void);
    StdlibTypeRecord { meta, desc, vwt }
}

/// `Array`, `Dictionary` or `Set`: one reference to storage. The first of its `params` may
/// have to be `Hashable`; that table is one of the arguments its metadata holds.
fn make_storage_type(mangled: &str, name: &'static str, params: u16, hashable: bool) -> StdlibTypeRecord {
    fn build(desc: *const c_void, key: &[usize]) -> *const c_void {
        // After the arguments comes the offset of the only field, 0.
        let mut words = [0; 4];
        words[..key.len()].copy_from_slice(key);
        crate::metadata::alloc_type_metadata_with_vwt_args(crate::value_witness::collection_vwt(), KIND_STRUCT, desc, words)
    }
    let swift = crate::gtype::module_descriptor("Swift");
    let requirement = [(0, crate::stdlib_collections::protocol("SH") as u64)];
    let requirements = if hashable { &requirement[..] } else { &[] };
    let desc = crate::gtype::struct_descriptor(swift, name, params, requirements, 1, build);
    crate::metadata::register_host_generic_name(mangled, desc as *const c_void);
    let (meta, vwt) = intern_mangled_type(mangled, KIND_STRUCT, 8, 8, desc as *const c_void);
    StdlibTypeRecord { meta, desc: desc as *const NominalTypeDescriptor, vwt }
}

static STDLIB_TYPES: OnceLock<StdlibTypes> = OnceLock::new();

pub fn stdlib_types() -> &'static StdlibTypes {
    STDLIB_TYPES.get_or_init(|| StdlibTypes {
        t_int: make_stdlib_type("Si", "Int", KIND_STRUCT, 8, 8),
        t_uint: make_stdlib_type("Su", "UInt", KIND_STRUCT, 8, 8),
        t_bool: make_stdlib_type("Sb", "Bool", KIND_STRUCT, 1, 1),
        t_float: make_stdlib_type("Sf", "Float", KIND_STRUCT, 4, 4),
        t_double: make_stdlib_type("Sd", "Double", KIND_STRUCT, 8, 8),
        t_string: make_stdlib_type("SS", "String", KIND_STRUCT, 16, 8),
        t_array: make_storage_type("Sa", "Array", 1, false),
        t_dict: make_storage_type("SD", "Dictionary", 2, true),
        t_set: make_storage_type("Sh", "Set", 1, true),
        t_optional: make_stdlib_type("Sq", "Optional", KIND_OPTIONAL, 16, 8),
        t_any: make_stdlib_type("yp", "Any", KIND_EXISTENTIAL, 32, 8),
        t_void: make_stdlib_type("yt", "Void", KIND_TUPLE, 0, 1),
        t_never: {
            let desc = alloc_nominal_descriptor(0x0000_0052, "Never");
            let (meta, vwt) = intern_mangled_type("s5NeverO", KIND_ENUM, 0, 1, desc as *const c_void);
            StdlibTypeRecord { meta, desc, vwt }
        },
        t_any_object_meta: swift_getExistentialTypeMetadata(0, std::ptr::null(), 0, std::ptr::null()),
        vwt_thick_fn: make_pod_vwt(16, 8),
        vwt_metatype: make_pod_vwt_with_xi(8, 8, 0x7fff_ffff),
        vwt_i16: make_pod_vwt(2, 2),
        vwt_i128: make_pod_vwt(16, 16),
        t_int32: make_stdlib_type("s5Int32V", "Int32", KIND_STRUCT, 4, 4),
        t_int64: make_stdlib_type("s5Int64V", "Int64", KIND_STRUCT, 8, 8),
        t_uint32: make_stdlib_type("s6UInt32V", "UInt32", KIND_STRUCT, 4, 4),
        t_uint64: make_stdlib_type("s6UInt64V", "UInt64", KIND_STRUCT, 8, 8),
        t_uint8: make_stdlib_type("s5UInt8V", "UInt8", KIND_STRUCT, 1, 1),
        t_int8: make_stdlib_type("s4Int8V", "Int8", KIND_STRUCT, 1, 1),
        t_selector: make_stdlib_type("10ObjectiveC8SelectorV", "Selector", KIND_STRUCT, 8, 8),
        t_objc_bool: make_stdlib_type("10ObjectiveC8ObjCBoolV", "ObjCBool", KIND_STRUCT, 1, 1),
        p_error: alloc_protocol_descriptor("Error", 3),
        p_hashable: crate::stdlib_collections::protocol("SH"),
        p_equatable: crate::stdlib_collections::protocol("SQ"),
        p_comparable: crate::stdlib_collections::protocol("SL"),
        p_custom_string: alloc_protocol_descriptor("CustomStringConvertible", 1),
        p_codable: alloc_protocol_descriptor("Codable", 2),
        p_encodable: crate::codable::protocols::encodable().descriptor as *const ProtocolDescriptor,
        p_decodable: crate::codable::protocols::decodable().descriptor as *const ProtocolDescriptor,
        p_sendable: alloc_protocol_descriptor("Sendable", 0),
        p_identifiable: alloc_protocol_descriptor("Identifiable", 2),
    })
}

macro_rules! def_stdlib_accessor {
    ($fn_name:ident, $field:ident) => {
        pub extern "C" fn $fn_name(_request: usize) -> MetadataResponse {
            MetadataResponse {
                value: stdlib_types().$field.meta,
                state: 0,
            }
        }
    };
}

def_stdlib_accessor!(ma_int, t_int);
def_stdlib_accessor!(ma_uint, t_uint);
def_stdlib_accessor!(ma_bool, t_bool);
def_stdlib_accessor!(ma_float, t_float);
def_stdlib_accessor!(ma_double, t_double);
def_stdlib_accessor!(ma_string, t_string);
def_stdlib_accessor!(ma_any, t_any);
def_stdlib_accessor!(ma_int32, t_int32);
def_stdlib_accessor!(ma_int64, t_int64);
def_stdlib_accessor!(ma_uint32, t_uint32);
def_stdlib_accessor!(ma_uint64, t_uint64);
def_stdlib_accessor!(ma_uint8, t_uint8);
def_stdlib_accessor!(ma_int8, t_int8);
def_stdlib_accessor!(ma_selector, t_selector);
def_stdlib_accessor!(ma_objc_bool, t_objc_bool);

pub extern "C" fn ma_array(request: usize, elem: *const c_void) -> MetadataResponse {
    let args = [elem, std::ptr::null()];
    crate::metadata::swift_getGenericMetadata(
        request,
        args.as_ptr(),
        stdlib_types().t_array.desc as *const c_void,
    )
}

/// `Dictionary<Key, Value>`; `hashable` is `Key: Hashable`.
pub extern "C" fn ma_dict(_request: usize, key: *const c_void, val: *const c_void, hashable: usize) -> MetadataResponse {
    crate::gtype::access(stdlib_types().t_dict.desc as u64, [key as usize, val as usize, hashable])
}

/// `Set<Element>`; `hashable` is `Element: Hashable`.
pub extern "C" fn ma_set(_request: usize, elem: *const c_void, hashable: usize) -> MetadataResponse {
    crate::gtype::access(stdlib_types().t_set.desc as u64, [elem as usize, hashable, 0])
}

pub extern "C" fn ma_optional(_request: usize, wrapped: *const c_void) -> MetadataResponse {
    MetadataResponse {
        value: crate::metadata::make_optional_metadata(wrapped),
        state: 0,
    }
}

/// Address of a full metadata record (its value-witness-table slot), one word before `meta`.
fn full_metadata_addr(meta: *const c_void) -> usize {
    (meta as usize) - std::mem::size_of::<usize>()
}

fn register_type_quad(
    syms: &mut HashMap<&'static str, usize>,
    n_sym: &'static str,
    ma_sym: &'static str,
    mn_sym: &'static str,
    wv_sym: &'static str,
    rec: StdlibTypeRecord,
    ma_addr: usize,
) {
    syms.insert(n_sym, rec.meta as usize);
    syms.insert(ma_sym, ma_addr);
    syms.insert(mn_sym, rec.desc as usize);
    syms.insert(wv_sym, metadata_vwt(rec.meta) as usize);
}

pub extern "C" fn swift_string_compare_with_smol_check(
    a_cnt: u64,
    a_obj: u64,
    b_cnt: u64,
    b_obj: u64,
    expecting: u8,
) -> bool {
    let a = SwiftString { count_and_flags: a_cnt, object: a_obj }.to_utf8_string();
    let b = SwiftString { count_and_flags: b_cnt, object: b_obj }.to_utf8_string();
    let order = crate::hasher::compare_strings(&a, &b);
    // `_StringComparisonResult`: equal or less.
    if expecting & 1 == 0 { order.is_eq() } else { order.is_lt() }
}

pub extern "C" fn swift_string_init_cstring(cstr: *const c_char) -> SwiftString {
    if (cstr as usize) < 0x1000 || (cstr as usize) >= 0x0000_8000_0000_0000 {
        return SwiftString::from_bytes(b"");
    }
    let bytes = unsafe { std::ffi::CStr::from_ptr(cstr).to_bytes() };
    SwiftString::from_bytes(bytes)
}

pub extern "C" fn swift_string_init_cstring_encoding(
    cstr: *const c_char,
    _encoding: usize,
) -> SwiftString {
    if (cstr as usize) < 0x1000 || (cstr as usize) >= 0x0000_8000_0000_0000 {
        // Optional<String>.none (object == 0 extra inhabitant)
        return SwiftString {
            count_and_flags: 0,
            object: 0,
        };
    }
    let bytes = unsafe { std::ffi::CStr::from_ptr(cstr).to_bytes() };
    SwiftString::from_bytes(bytes)
}

// --- ObjectiveC.Selector & ObjectiveC.ObjCBool Swift Overlay ---

/// `ObjectiveC.Selector.description` (`_$s10ObjectiveC8SelectorV11descriptionSSvg`)
pub extern "C" fn swift_objc_selector_description(sel: *const c_char) -> SwiftString {
    SwiftString::from_bytes(crate::object_eq::selector_name(sel as u64))
}

/// `ObjectiveC.Selector.init(_:)` & `init(stringLiteral:)`
pub extern "C" fn swift_objc_selector_init_string(cnt: u64, obj: u64) -> *const c_char {
    let s = SwiftString {
        count_and_flags: cnt,
        object: obj,
    }
    .to_utf8_string();
    intern_sel(&s)
}

/// `ObjectiveC.ObjCBool.boolValue` / `init(_:)` / `init(booleanLiteral:)`
pub extern "C" fn swift_objc_bool_identity(val: u8) -> bool {
    val != 0
}

/// `Swift._stdlib_isOSVersionAtLeast(_:_:_:)` (`_$ss26_stdlib_isOSVersionAtLeastyBi1_Bw_BwBwtF`)
/// Reports macOS 15.3.0 (Sequoia) availability as `Builtin.Int1` (`1` or `0`).
pub extern "C" fn swift_stdlib_is_os_version_at_least(
    major: isize,
    minor: isize,
    patch: isize,
) -> u8 {
    let part = |x: isize| u32::try_from(x).unwrap_or(0);
    u8::from(obuntu_abi_darwin::os_identity::is_at_least(part(major), part(minor), part(patch)))
}

/// `Swift._stdlib_isOSVersionAtLeastOrVariant(_:_:_:_:_:_:)`
pub extern "C" fn swift_stdlib_is_os_version_at_least_or_variant(
    major: isize,
    minor: isize,
    patch: isize,
    _v_major: isize,
    _v_minor: isize,
    _v_patch: isize,
) -> u8 {
    swift_stdlib_is_os_version_at_least(major, minor, patch)
}

fn swiftcc_bridge_any_object_to_any_impl(f: &mut crate::swiftcc::SwiftFrame) {
    // `Swift._bridgeAnyObjectToAny(_ object: AnyObject?) -> Any`
    // Indirect result (`f.indirect`, `rax`/`x8`) is a 32-byte `Any` existential buffer:
    //   [0..24]: inline payload (word0 = object ptr), [24..32]: dynamic type metadata.
    let obj = f.gpr[0] as usize;
    let dst = f.indirect as usize;
    if dst >= 0x1000 && dst.is_multiple_of(8) {
        let words = dst as *mut usize;
        unsafe {
            *words.add(0) = obj;
            *words.add(1) = 0;
            *words.add(2) = 0;
            // The dynamic type of a class instance is its own class metadata (Swift or ObjC);
            // `AnyObject` is the fallback because the payload is a single object reference.
            let meta = if obj == 0 {
                0
            } else {
                let ty = crate::concurrency::swift_getObjectType(obj as *const c_void) as usize;
                if ty != 0 { ty } else { stdlib_types().t_any_object_meta as usize }
            };
            *words.add(3) = meta;
        }
    }
    f.ret[0] = dst as u64;
}
crate::swift_entry!(swiftcc_bridge_any_object_to_any, swiftcc_bridge_any_object_to_any_impl);

fn swiftcc_set_algebra_init_seq_impl(f: &mut crate::swiftcc::SwiftFrame) {
    // `SetAlgebra.init<S: Sequence>(_ sequence: S)` — initialize empty option-set/set-algebra value
    // into indirect result `rax` (or return 0 in `rax`).
    if f.indirect >= 0x1000 && (f.indirect & 7) == 0 {
        unsafe { *(f.indirect as *mut usize) = 0; }
    }
    f.ret[0] = 0;
}
crate::swift_entry!(swiftcc_set_algebra_init_seq, swiftcc_set_algebra_init_seq_impl);

/// `Result<Success, Failure>`: a generic enum whose two cases carry `Success` and
/// `Failure`. Its metadata is built at run time like any generic multi-payload enum
/// (payload area, then a tag byte), which is the layout generic code agrees on.
/// `Dictionary.init()`.
extern "C" fn dictionary_init() -> usize {
    empty_dictionary_singleton_ptr() as usize
}
/// `_typeName(_:qualified:)`: what `String(describing:)` and `String(reflecting:)` say of a type.
pub extern "C" fn swift_type_name(ty: usize, qualified: bool) -> SwiftString {
    let name = if qualified { crate::type_names::qualified_name(ty) } else { crate::type_names::metadata_name(ty) };
    SwiftString::from_bytes(name.as_bytes())
}
extern "C" fn result_accessor(_request: usize, a: usize, b: usize, c: usize) -> crate::metadata::MetadataResponse {
    crate::gtype::access(result_descriptor() as u64, [a, b, c])
}
pub(crate) fn result_descriptor() -> usize {
    static D: OnceLock<usize> = OnceLock::new();
    *D.get_or_init(|| {
        fn instantiate(desc: *const c_void, args: &[usize]) -> *const c_void {
            crate::tuple_meta::host_enum_metadata(desc, args, &args[..2], 0)
        }
        let desc = crate::metadata::alloc_nominal_descriptor(0x52, "Result") as usize;
        crate::metadata::register_host_generic_type(desc as *const c_void, 2, instantiate);
        crate::metadata::register_host_generic_name("s6ResultO", desc as *const c_void);
        desc
    })
}

/// Makes the standard library's protocols known to type names that spell them out.
pub fn register_known_protocols() {
    let st = stdlib_types();
    for (key, proto) in [
        ("s5ErrorP", st.p_error),
        ("s23CustomStringConvertibleP", st.p_custom_string),
        ("SE", st.p_encodable),
        ("Se", st.p_decodable),
        ("s8SendableP", st.p_sendable),
        ("s12IdentifiableP", st.p_identifiable),
    ] {
        crate::metadata::register_known_protocol(key, proto);
    }
}

pub fn register_stdlib_symbols(syms: &mut HashMap<&'static str, usize>) {
    let st = stdlib_types();
    syms.insert("_$ss6ResultOMn", result_descriptor());
    syms.insert("_$sS2Dyxq_GycfC", dictionary_init as *const () as usize);
    syms.insert("_$ss6ResultOMa", result_accessor as *const () as usize);
    syms.insert("_$ss9_typeName_9qualifiedSSypXp_SbtF", swift_type_name as *const () as usize);
    register_known_protocols();

    // Empty collection singletons
    let arr_s = empty_array_storage_ptr() as usize;
    let dict_s = empty_dictionary_singleton_ptr() as usize;
    let set_s = empty_set_singleton_ptr() as usize;
    syms.insert("__swiftEmptyArrayStorage", arr_s);
    syms.insert("_swift_emptyArrayStorage", arr_s);
    syms.insert("_swiftEmptyArrayStorage", arr_s);
    syms.insert("__swiftEmptyDictionarySingleton", dict_s);
    syms.insert("_swift_emptyDictionarySingleton", dict_s);
    syms.insert("_swiftEmptyDictionarySingleton", dict_s);
    syms.insert("__swiftEmptySetSingleton", set_s);
    syms.insert("_swift_emptySetSingleton", set_s);
    syms.insert("_swiftEmptySetSingleton", set_s);

    // Core stdlib type metadata (*N, *Ma, *Mn, *_WV)
    register_type_quad(syms, "_$sSiN", "_$sSiMa", "_$sSiMn", "_$sSiWV", st.t_int, ma_int as *const () as usize);
    register_type_quad(syms, "_$sSuN", "_$sSuMa", "_$sSuMn", "_$sSuWV", st.t_uint, ma_uint as *const () as usize);
    register_type_quad(syms, "_$sSbN", "_$sSbMa", "_$sSbMn", "_$sSbWV", st.t_bool, ma_bool as *const () as usize);
    register_type_quad(syms, "_$sSfN", "_$sSfMa", "_$sSfMn", "_$sSfWV", st.t_float, ma_float as *const () as usize);
    register_type_quad(syms, "_$sSdN", "_$sSdMa", "_$sSdMn", "_$sSdWV", st.t_double, ma_double as *const () as usize);
    register_type_quad(syms, "_$sSSN", "_$sSSMa", "_$sSSMn", "_$sSSWV", st.t_string, ma_string as *const () as usize);
    register_type_quad(syms, "_$sSaN", "_$sSaMa", "_$sSaMn", "_$sSaWV", st.t_array, ma_array as *const () as usize);
    register_type_quad(syms, "_$sSDN", "_$sSDMa", "_$sSDMn", "_$sSDWV", st.t_dict, ma_dict as *const () as usize);
    register_type_quad(syms, "_$sShN", "_$sShMa", "_$sShMn", "_$sShWV", st.t_set, ma_set as *const () as usize);
    register_type_quad(syms, "_$sSqN", "_$sSqMa", "_$sSqMn", "_$sSqWV", st.t_optional, ma_optional as *const () as usize);
    register_type_quad(syms, "_$sypN", "_$sypMa", "_$sypMn", "_$sypWV", st.t_any, ma_any as *const () as usize);
    // `Any`, `AnyObject` and `()` are runtime-defined *full* metadata records: their `N`
    // symbols address the value-witness slot and compiled code adds one word to reach the
    // metadata (unlike nominal types such as `$sSiN`, which address the metadata itself).
    syms.insert("_$sypN", full_metadata_addr(st.t_any.meta));
    register_type_quad(syms, "_$ss5Int32VN", "_$ss5Int32VMa", "_$ss5Int32VMn", "_$ss5Int32VWV", st.t_int32, ma_int32 as *const () as usize);
    register_type_quad(syms, "_$ss5Int64VN", "_$ss5Int64VMa", "_$ss5Int64VMn", "_$ss5Int64VWV", st.t_int64, ma_int64 as *const () as usize);
    register_type_quad(syms, "_$ss6UInt32VN", "_$ss6UInt32VMa", "_$ss6UInt32VMn", "_$ss6UInt32VWV", st.t_uint32, ma_uint32 as *const () as usize);
    register_type_quad(syms, "_$ss6UInt64VN", "_$ss6UInt64VMa", "_$ss6UInt64VMn", "_$ss6UInt64VWV", st.t_uint64, ma_uint64 as *const () as usize);
    register_type_quad(syms, "_$ss5UInt8VN", "_$ss5UInt8VMa", "_$ss5UInt8VMn", "_$ss5UInt8VWV", st.t_uint8, ma_uint8 as *const () as usize);
    register_type_quad(syms, "_$ss4Int8VN", "_$ss4Int8VMa", "_$ss4Int8VMn", "_$ss4Int8VWV", st.t_int8, ma_int8 as *const () as usize);

    // Underscore-suffixed VWT aliases + Builtin VWTs
    syms.insert("_$sSi_WV", st.t_int.vwt as usize);
    syms.insert("_$sSu_WV", st.t_uint.vwt as usize);
    syms.insert("_$sSb_WV", st.t_bool.vwt as usize);
    syms.insert("_$sSf_WV", st.t_float.vwt as usize);
    syms.insert("_$sSd_WV", st.t_double.vwt as usize);
    syms.insert("_$sSS_WV", st.t_string.vwt as usize);
    syms.insert("_$sSa_WV", st.t_array.vwt as usize);
    syms.insert("_$sSD_WV", st.t_dict.vwt as usize);
    syms.insert("_$sSh_WV", st.t_set.vwt as usize);
    syms.insert("_$sSq_WV", st.t_optional.vwt as usize);
    syms.insert("_$syp_WV", st.t_any.vwt as usize);
    syms.insert("_$ss5Int32V_WV", st.t_int32.vwt as usize);
    syms.insert("_$ss5Int64V_WV", st.t_int64.vwt as usize);
    syms.insert("_$ss6UInt32V_WV", st.t_uint32.vwt as usize);
    syms.insert("_$ss6UInt64V_WV", st.t_uint64.vwt as usize);
    syms.insert("_$ss5UInt8V_WV", st.t_uint8.vwt as usize);
    syms.insert("_$ss4Int8V_WV", st.t_int8.vwt as usize);
    syms.insert("_$sBi1_WV", st.t_bool.vwt as usize);
    syms.insert("_$sBi8_WV", st.t_uint8.vwt as usize);
    syms.insert("_$sBi16_WV", st.vwt_i16 as usize);
    syms.insert("_$sBi32_WV", st.t_int32.vwt as usize);
    syms.insert("_$sBi64_WV", st.t_int64.vwt as usize);
    syms.insert("_$sBi128_WV", st.vwt_i128 as usize);
    syms.insert("_$sBf32_WV", st.t_float.vwt as usize);
    syms.insert("_$sBf64_WV", st.t_double.vwt as usize);
    crate::metadata::register_object_witnesses(syms);
    syms.insert("_$sBomWV", st.vwt_metatype as usize);
    syms.insert("_$sBpWV", st.vwt_metatype as usize);
    // Void (`yt`), thick function (`yyc`), AnyObject (`yXl`), and Never (`s5NeverO`)
    syms.insert("_$sytN", full_metadata_addr(st.t_void.meta));
    syms.insert("_$sytWV", st.t_void.vwt as usize);
    syms.insert("_$syt_WV", st.t_void.vwt as usize);
    syms.insert("_$syycWV", st.vwt_thick_fn as usize);
    syms.insert("_$syXlN", full_metadata_addr(st.t_any_object_meta));
    syms.insert("_$syXlWV", metadata_vwt(st.t_any_object_meta) as usize);
    syms.insert("_$ss5NeverON", st.t_never.meta as usize);
    syms.insert("_$ss5NeverOMn", st.t_never.desc as usize);
    syms.insert("_$ss5NeverOWV", st.t_never.vwt as usize);
    syms.insert("_$ss5NeverO_WV", st.t_never.vwt as usize);

    // Additional Swift stdlib / CoreGraphics value type metadata (`*N`) used in existentials
    static EXTRA_STDLIB_META: OnceLock<Vec<(&'static str, usize)>> = OnceLock::new();
    let extra_meta = EXTRA_STDLIB_META.get_or_init(|| {
        let specs: &[(&'static str, &'static str, usize, usize)] = &[
            ("_$ss8DurationVN", "s8DurationV", 16, 8),
            ("_$s12CoreGraphics7CGFloatVN", "12CoreGraphics7CGFloatV", 8, 8),
            ("_$sSJN", "SJ", 16, 8),
            ("_$sSON", "SO", 8, 8),
            ("_$sSsN", "Ss", 32, 8),
            ("_$sSvN", "Sv", 8, 8),
            ("_$sSVN", "SV", 8, 8),
            ("_$sSpN", "Sp", 8, 8),
            ("_$sSPN", "SP", 8, 8),
            ("_$sSrN", "Sr", 16, 8),
            ("_$sSRN", "SR", 16, 8),
            ("_$sSwN", "Sw", 16, 8),
            ("_$sSWN", "SW", 16, 8),
            ("_$sSS5IndexVN", "SS5IndexV", 8, 8),
            ("_$sSS8UTF8ViewVN", "SS8UTF8ViewV", 16, 8),
            ("_$sSs17UnicodeScalarViewVN", "Ss17UnicodeScalarViewV", 32, 8),
            ("_$ss7UnicodeO6ScalarVN", "s7UnicodeO6ScalarV", 4, 4),
            ("_$ss5Int16VN", "s5Int16V", 2, 2),
            ("_$ss6UInt16VN", "s6UInt16V", 2, 2),
            ("_$ss7Float16VN", "s7Float16V", 2, 2),
            ("_$ss13OpaquePointerVN", "s13OpaquePointerV", 8, 8),
            ("_$ss27SystemRandomNumberGeneratorVN", "s27SystemRandomNumberGeneratorV", 0, 1),
            ("_$ss5Int64V5WordsVN", "s5Int64V5WordsV", 8, 8),
            ("_$ss11_MergeErrorON", "s11_MergeErrorO", 1, 1),
            ("_$ss7UnicodeO4UTF8O13ForwardParserVN", "s7UnicodeO4UTF8O13ForwardParserV", 8, 4),
        ];
        specs
            .iter()
            .map(|&(sym, mangled, sz, al)| {
                let desc = alloc_nominal_descriptor(0x0000_0051, mangled);
                let (m, _) = intern_mangled_type(mangled, KIND_STRUCT, sz, al, desc as *const c_void);
                (sym, m as usize)
            })
            .collect()
    });
    for &(k, v) in extra_meta {
        syms.insert(k, v);
    }
    // Core stdlib protocol descriptors (*Mp, short and explicit forms)
    let protos: &[(&'static str, usize)] = &[
        ("_$ss5ErrorMp", st.p_error as usize),
        ("_$ss5ErrorPMp", st.p_error as usize),
        ("_$ss8HashableMp", st.p_hashable as usize),
        ("_$ss8HashablePMp", st.p_hashable as usize),
        ("_$ss9EquatableMp", st.p_equatable as usize),
        ("_$ss9EquatablePMp", st.p_equatable as usize),
        ("_$ss10ComparableMp", st.p_comparable as usize),
        ("_$ss10ComparablePMp", st.p_comparable as usize),
        ("_$ss23CustomStringConvertibleMp", st.p_custom_string as usize),
        ("_$ss23CustomStringConvertiblePMp", st.p_custom_string as usize),
        ("_$ss7Codablea", st.p_codable as usize),
        ("_$ss7CodableMp", st.p_codable as usize),
        ("_$sSEMp", st.p_encodable as usize),
        ("_$ss9EncodableMp", st.p_encodable as usize),
        ("_$ss9EncodablePMp", st.p_encodable as usize),
        ("_$sSeMp", st.p_decodable as usize),
        ("_$ss9DecodableMp", st.p_decodable as usize),
        ("_$ss9DecodablePMp", st.p_decodable as usize),
        ("_$ss8SendableMp", st.p_sendable as usize),
        ("_$ss8SendablePMp", st.p_sendable as usize),
        ("_$ss12IdentifiableMp", st.p_identifiable as usize),
        ("_$ss12IdentifiablePMp", st.p_identifiable as usize),
    ];
    for &(k, v) in protos {
        syms.insert(k, v);
    }

    // Core String/Array/Dictionary/Set/Error ObjC bridges
    let bridges: &[(&'static str, usize)] = &[
        ("_$sSS10FoundationE19_bridgeToObjectiveCSo8NSStringCyF", swift_string_bridge_to_objc as *const () as usize),
        ("_$sSS10FoundationE36_unconditionallyBridgeFromObjectiveCySSSo8NSStringCSgFZ", swift_string_bridge_from_objc as *const () as usize),
        ("_$sSa10FoundationE19_bridgeToObjectiveCSo7NSArrayCyF", swift_array_bridge_to_objc as *const () as usize),
        ("_$sSD10FoundationE19_bridgeToObjectiveCSo12NSDictionaryCyF", crate::bridge_values::bridge_dict_storage as *const () as usize),
        ("_$sSh10FoundationE19_bridgeToObjectiveCSo5NSSetCyF", crate::bridge_values::bridge_set_storage as *const () as usize),
        ("_$ss27_bridgeAnythingToObjectiveCyyXlxlF", crate::bridge_values::bridge_value_at as *const () as usize),
        ("_$ss38_bridgeAnythingNonVerbatimToObjectiveCyyXlxnlF", swift_bridge_anything_consuming as *const () as usize),
        ("_$ss018_bridgeAnyObjectToB0yypyXlSgF", crate::swift_entry_addr!(swiftcc_bridge_any_object_to_any)),
        ("__swift_stdlib_bridgeErrorToNSError", swift_bridge_error_to_nserror as *const () as usize),
        ("_$s10Foundation22_convertErrorToNSErrorySo0E0Cs0C0_pF", swift_convert_error_to_nserror as *const () as usize),
        ("_$s10Foundation22_convertNSErrorToErrorys0C0_pSo0B0CSgF", swift_convert_nserror_to_error as *const () as usize),
        ("_$s10Foundation22_convertNSErrorToErrorys0E0_pSo0C0CSgF", swift_convert_nserror_to_error as *const () as usize),
        ("_$sSS2eeoiySbSS_SStFZ", crate::hasher::swift_string_equal as *const () as usize),
        (
            "_$ss27_stringCompareWithSmolCheck__9expectingSbs11_StringGutsV_ADs01_G16ComparisonResultOtF",
            swift_string_compare_with_smol_check as *const () as usize,
        ),
        ("_$sSS10lowercasedSSyF", swift_string_lowercased as *const () as usize),
        ("_$sSS10uppercasedSSyF", swift_string_uppercased as *const () as usize),
        ("_$sSS5countSivg", swift_string_count as *const () as usize),
        ("_$sSS7isEmptySbvg", swift_string_is_empty as *const () as usize),
        ("_$sSS9hasPrefixySbSSF", swift_string_has_prefix as *const () as usize),
        ("_$sSS9hasSuffixySbSSF", swift_string_has_suffix as *const () as usize),
        ("_$sSS7cStringSSSPys4Int8VG_tcfC", swift_string_init_cstring as *const () as usize),
        ("_$sSS7cStringSSSPys5UInt8VG_tcfC", swift_string_init_cstring as *const () as usize),
        ("_$sSS10FoundationE7cString8encodingSSSgSPys4Int8VG_SSAAE8EncodingVtcfC", swift_string_init_cstring_encoding as *const () as usize),
        ("_$ss10SetAlgebraPyxqd__ncSTRd__7ElementQyd__ACRtzlufCTj", crate::swift_entry_addr!(swiftcc_set_algebra_init_seq)),
        ("_$ss10SetAlgebraPxycfCTj", crate::swift_entry_addr!(swiftcc_set_algebra_init_seq)),
        ("_$ss10SetAlgebraPsE12arrayLiteralx7ElementQzd_tcfC", crate::swift_entry_addr!(swiftcc_set_algebra_init_seq)),
        ("_$sSo8NSObjectCs7CVarArg10ObjectiveCMc", st.p_hashable as usize),
        // ObjectiveC.Selector & ObjectiveC.ObjCBool
        ("_$s10ObjectiveC8SelectorVMa", ma_selector as *const () as usize),
        ("_$s10ObjectiveC8SelectorVMn", st.t_selector.desc as usize),
        ("_$s10ObjectiveC8SelectorVN", st.t_selector.meta as usize),
        ("_$s10ObjectiveC8SelectorVWV", st.t_selector.vwt as usize),
        ("_$s10ObjectiveC8SelectorV11descriptionSSvg", swift_objc_selector_description as *const () as usize),
        ("_$s10ObjectiveC8SelectorVyACSScfC", swift_objc_selector_init_string as *const () as usize),
        ("_$s10ObjectiveC8SelectorV13stringLiteralACSS_tcfC", swift_objc_selector_init_string as *const () as usize),
        ("_$s10ObjectiveC8ObjCBoolVMa", ma_objc_bool as *const () as usize),
        ("_$s10ObjectiveC8ObjCBoolVMn", st.t_objc_bool.desc as usize),
        ("_$s10ObjectiveC8ObjCBoolVN", st.t_objc_bool.meta as usize),
        ("_$s10ObjectiveC8ObjCBoolVWV", st.t_objc_bool.vwt as usize),
        ("_$s10ObjectiveC8ObjCBoolV9boolValueSbvg", swift_objc_bool_identity as *const () as usize),
        ("_$s10ObjectiveC8ObjCBoolVyACSbcfC", swift_objc_bool_identity as *const () as usize),
        ("_$s10ObjectiveC8ObjCBoolV14booleanLiteralACSb_tcfC", swift_objc_bool_identity as *const () as usize),
        // Swift OS availability checks (`if #available(macOS 15.0, *)`)
        ("_$ss26_stdlib_isOSVersionAtLeastyBi1_Bw_BwBwtF", swift_stdlib_is_os_version_at_least as *const () as usize),
        ("_$ss26_stdlib_isVariantOSVersionAtLeastyBi1_Bw_Bw_BwtF", swift_stdlib_is_os_version_at_least as *const () as usize),
        ("_$ss26_stdlib_isVariantOSVersionAtLeastyBi1_Bw_BwBwtF", swift_stdlib_is_os_version_at_least as *const () as usize),
        ("_$ss33_stdlib_isOSVersionAtLeastOrVariantyBi1_Bw_Bw_BwBwBwBwtF", swift_stdlib_is_os_version_at_least_or_variant as *const () as usize),
        ("_$ss33_stdlib_isOSVersionAtLeastOrVariantyBi1_Bw_BwBwBwBwBwtF", swift_stdlib_is_os_version_at_least_or_variant as *const () as usize),
        // `_stdlib_isOSVersionAtLeastOrVariantVersion` (Swift 6 spelling, same arguments).
        ("_$ss042_stdlib_isOSVersionAtLeastOrVariantVersiondE0yBi1_Bw_BwBwBwBwBwtF", swift_stdlib_is_os_version_at_least_or_variant as *const () as usize),
    ];
    for &(k, v) in bridges {
        syms.insert(k, v);
    }
}
