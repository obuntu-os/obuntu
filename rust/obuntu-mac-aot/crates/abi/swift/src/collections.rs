//! Spec-accurate Darwin Swift 5/6 `_DictionaryStorage<K, V>`, `_SetStorage<E>`,
//! `__RawDictionaryStorage`, `__RawSetStorage`, `_NativeDictionary`, and `_NativeSet`
//! heap storage allocation, resize, and copy.
//!
//! Exact Darwin 64-bit `__RawDictionaryStorage` / `__RawSetStorage` memory layout:
//! - `+0x00`: `isa` (`*const ClassMetadata`, from `r13` `Self.Type`)
//! - `+0x08`: `refcounts` (`2` = Swift strong RC 1)
//! - `+0x10`: `_count: usize` (`0`)
//! - `+0x18`: `_capacity: usize` (`(bucket_count * 3) / 4`)
//! - `+0x20`: `_scale: u8`, `+0x21`: `_reservedScale: u8`, `+0x22`: `_extra: u16`, `+0x24`: `_age: u32`
//! - `+0x28`: `_seed: u64`
//! - `+0x30`: `_rawKeys: *mut u8` (aligned immediately after bitmap)
//! - `+0x38`: `_rawValues: *mut u8` (Dictionary only: aligned after keys; a Set's bitmap starts here)
//! - `+0x40..`: `_bitmap: [u64; bucket_count.div_ceil(64)]` (all words zero-initialized
//!   per Swift `_HashTable.clear()`).

use crate::heap::{swift_allocObject, swift_isUniquelyReferenced_nonNull_native, SwiftHeapObject};
use crate::metadata::{
    alloc_nominal_descriptor, intern_mangled_type, lookup_known_mangled_type, metadata_align,
    metadata_size, metadata_stride, metadata_vwt, swift_allocateGenericClassMetadata,
    swift_getGenericMetadata, swift_getTypeContextDescriptor, MetadataResponse,
    NominalTypeDescriptor, KIND_CLASS, KIND_STRUCT,
};
use crate::stdlib::{
    empty_array_storage_ptr, empty_dictionary_singleton_ptr, empty_set_singleton_ptr, SwiftString,
};
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::collections::nsarray_to_vec;
use obuntu_abi_foundation::strings::nsstring_to_string;
use obuntu_abi_objc::runtime::{is_objc_instance, objc_msgSend, objc_retain};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

const DEFAULT_HASH_SEED: u64 = 0x736f_6d65_7073_6575;

#[inline]
fn valid_ptr(addr: u64) -> bool {
    let a = addr as usize;
    a >= 0x1000 && a < 0x0000_8000_0000_0000 && (a & 7) == 0
}

#[inline]
fn rd64(addr: u64) -> u64 {
    if valid_ptr(addr) {
        unsafe { *(addr as *const u64) }
    } else {
        0
    }
}

#[inline]
fn rd32(addr: u64) -> u32 {
    let a = addr as usize;
    if a >= 0x1000 && a < 0x0000_8000_0000_0000 && (a & 3) == 0 {
        unsafe { *(a as *const u32) }
    } else {
        0
    }
}

#[inline]
fn rd8(addr: u64) -> u8 {
    let a = addr as usize;
    if a >= 0x1000 && a < 0x0000_8000_0000_0000 {
        unsafe { *(a as *const u8) }
    } else {
        0
    }
}

/// Compute Swift `_HashTable` scale (`log2(bucket_count)`) for a target capacity
/// maintaining max 0.75 load factor (`(bucket_count * 3) / 4 >= capacity`).
pub fn dict_scale_for_capacity(capacity: usize) -> u8 {
    if capacity == 0 {
        return 0;
    }
    let mut buckets = 4usize;
    let mut scale = 2u8;
    while (buckets * 3) / 4 < capacity && scale < 30 {
        buckets <<= 1;
        scale += 1;
    }
    scale
}

#[inline]
pub fn dict_bucket_count(scale: u8) -> usize {
    if scale == 0 {
        0
    } else {
        1usize << (scale as u32)
    }
}

/// Where a table's occupancy bitmap starts: right after its last stored property, which a
/// set has one fewer of (no values).
pub const fn hash_bitmap_offset(is_set: bool) -> usize {
    if is_set { 0x38 } else { 0x40 }
}

/// Marks every bucket empty. In a table of less than one word the bits past its last bucket
/// stay set: a search for a hole stops there and wraps round to the first bucket.
pub fn clear_hash_bitmap(obj: *mut u8, nbuckets: usize, is_set: bool) {
    let bits = unsafe { obj.add(hash_bitmap_offset(is_set)) as *mut u64 };
    for w in 0..nbuckets.div_ceil(64) {
        unsafe { *bits.add(w) = if nbuckets < 64 { u64::MAX << nbuckets } else { 0 } };
    }
}

/// Safely read `(stride, align_mask)` from a Swift type metadata pointer's VWT at `ty - 8`.
fn safe_type_stride_align(ty: *const c_void) -> (usize, usize) {
    if !valid_ptr(ty as u64) || !crate::metadata::is_valid_user_ptr(ty as usize, 8) {
        return (64, 15);
    }
    let vwt = metadata_vwt(ty);
    if !valid_ptr(vwt as u64) || !crate::metadata::is_valid_user_ptr(vwt as usize, 8) {
        return (64, 15);
    }
    let stride = unsafe { (*vwt).stride };
    let align_mask = (unsafe { (*vwt).flags } & 0xff) as usize;
    if stride == 0 || stride > (1 << 20) || align_mask > 63 {
        (64, 15)
    } else {
        (stride, align_mask)
    }
}

/// Extract `(K, V)` type metadata from `_DictionaryStorage<K, V>` / `_SetStorage<E>` class
/// metadata (`self_md` in `r13`, or `orig`'s isa). Supports both our synthetic `FullTypeMetadata`
/// (`kind == 0`, args at `+0x10`/`+0x18`) and Darwin Swift class metadata (`isa >= 0x1000`,
/// generic args at `+0x50`/`+0x58`).
fn extract_storage_type_args(self_md: u64, orig: u64, is_set: bool) -> (*const c_void, *const c_void) {
    for md in [self_md, rd64(orig)] {
        if !valid_ptr(md) {
            continue;
        }
        if obuntu_abi_objc::runtime::is_known_objc_class(md as usize) {
            continue;
        }
        let word0 = rd64(md);
        let is_swift_class = (word0 == KIND_CLASS as u64 || valid_ptr(word0))
            && (rd64(md + 0x20) & 0x3) != 0;
        let (k_raw, v_raw) = if is_swift_class {
            // Darwin Swift class metadata (either Mach-O metaclass isa or our synthetic
            // `swift_allocateGenericClassMetadata` with `word0 == KIND_CLASS`, `data_bits & 3 != 0`):
            // generic arguments live at +0x50 / +0x58.
            (rd64(md + 0x50), if is_set { 0 } else { rd64(md + 0x58) })
        } else if word0 < 0x1000 {
            // Synthetic FullTypeMetadata (kind < 0x1000, no Swift class data bits; args at +0x10/+0x18)
            (rd64(md + 0x10), if is_set { 0 } else { rd64(md + 0x18) })
        } else {
            (0, 0)
        };
        let k = if crate::metadata::is_valid_user_ptr(k_raw as usize, 8) {
            k_raw as *const c_void
        } else {
            std::ptr::null()
        };
        let v = if !is_set && crate::metadata::is_valid_user_ptr(v_raw as usize, 8) {
            v_raw as *const c_void
        } else {
            std::ptr::null()
        };
        if !k.is_null() {
            return (k, v);
        }
    }
    (std::ptr::null(), std::ptr::null())
}

fn is_empty_singleton(ptr: u64) -> bool {
    ptr == 0
        || ptr == empty_dictionary_singleton_ptr() as u64
        || ptr == empty_set_singleton_ptr() as u64
}

/// Allocate an empty Darwin Swift 5/6 `_DictionaryStorage<K, V>` or `_SetStorage<E>` object
/// for `scale` (`bucket_count = 1 << scale`), `age`, and `seed`.
pub fn alloc_hash_storage_with_scale(
    storage_meta: *const c_void,
    key_meta: *const c_void,
    val_meta: *const c_void,
    scale: u8,
    age: u32,
    seed: u64,
    is_set: bool,
) -> *mut SwiftHeapObject {
    if scale == 0 {
        return if is_set {
            empty_set_singleton_ptr() as *mut SwiftHeapObject
        } else {
            empty_dictionary_singleton_ptr() as *mut SwiftHeapObject
        };
    }

    let nbuckets = dict_bucket_count(scale);
    let capacity = (nbuckets * 3) / 4;
    let bitmap_words = nbuckets.div_ceil(64);
    let (kstride, kam) = safe_type_stride_align(key_meta);
    let (vstride, vam) = if is_set {
        (0usize, 0usize)
    } else {
        safe_type_stride_align(val_meta)
    };

    let keys_off = (hash_bitmap_offset(is_set) + bitmap_words * 8 + kam) & !kam;
    let vals_off = if is_set {
        keys_off + nbuckets * kstride
    } else {
        (keys_off + nbuckets * kstride + vam) & !vam
    };
    let total_size = vals_off + nbuckets * vstride;
    let align_mask = kam.max(vam).max(15);

    let isa = if !storage_meta.is_null() {
        storage_meta
    } else if is_set {
        collection_types().t_set_storage.meta
    } else {
        collection_types().t_dict_storage.meta
    };

    let obj = swift_allocObject(isa, total_size, align_mask);
    if obj.is_null() {
        return obj;
    }

    let raw = obj as *mut u8;
    unsafe {
        std::ptr::write_bytes(raw.add(0x10), 0, total_size - 0x10);
        *(raw.add(0x10) as *mut usize) = 0; // _count
        *(raw.add(0x18) as *mut usize) = capacity; // _capacity
        *raw.add(0x20) = scale; // _scale
        *raw.add(0x21) = scale; // _reservedScale
        *(raw.add(0x22) as *mut u16) = 0; // _extra
        *(raw.add(0x24) as *mut u32) = age; // _age
        *(raw.add(0x28) as *mut u64) = if seed != 0 { seed } else { DEFAULT_HASH_SEED }; // _seed
        *(raw.add(0x30) as *mut *mut u8) = raw.add(keys_off); // _rawKeys
        if !is_set {
            *(raw.add(0x38) as *mut *mut u8) = raw.add(vals_off); // _rawValues
        }
    }
    clear_hash_bitmap(raw, nbuckets, is_set);
    obj
}

pub fn alloc_hash_storage(
    storage_meta: *const c_void,
    key_meta: *const c_void,
    val_meta: *const c_void,
    min_capacity: usize,
    is_set: bool,
) -> *mut SwiftHeapObject {
    if min_capacity == 0 {
        return if is_set {
            empty_set_singleton_ptr() as *mut SwiftHeapObject
        } else {
            empty_dictionary_singleton_ptr() as *mut SwiftHeapObject
        };
    }
    let scale = dict_scale_for_capacity(min_capacity);
    alloc_hash_storage_with_scale(
        storage_meta,
        key_meta,
        val_meta,
        scale,
        0,
        DEFAULT_HASH_SEED,
        is_set,
    )
}

// --- Metadata & Nominal Descriptors ---

#[derive(Clone, Copy)]
pub struct CollectionTypeRecord {
    pub meta: *const c_void,
    pub desc: *const NominalTypeDescriptor,
}

unsafe impl Sync for CollectionTypeRecord {}
unsafe impl Send for CollectionTypeRecord {}

pub struct CollectionTypes {
    pub t_dict_storage: CollectionTypeRecord,
    pub t_set_storage: CollectionTypeRecord,
    pub t_raw_dict_storage: CollectionTypeRecord,
    pub t_raw_set_storage: CollectionTypeRecord,
    pub t_native_dict: CollectionTypeRecord,
    pub t_native_set: CollectionTypeRecord,
    pub t_managed_buffer: CollectionTypeRecord,
    pub t_managed_buffer_ptr: CollectionTypeRecord,
    pub t_contiguous_array_storage: CollectionTypeRecord,
    pub t_contiguous_array_storage_base: CollectionTypeRecord,
}

unsafe impl Sync for CollectionTypes {}
unsafe impl Send for CollectionTypes {}

fn make_coll_type(
    mangled: &str,
    name: &'static str,
    kind: usize,
    size: usize,
) -> CollectionTypeRecord {
    let flags = if kind == KIND_CLASS { 0x0000_0050 } else { 0x0000_0051 };
    let desc = alloc_nominal_descriptor(flags, name);
    let (meta, _) = intern_mangled_type(mangled, kind, size, 8, desc as *const c_void);
    CollectionTypeRecord { meta, desc }
}

static COLL_TYPES: OnceLock<CollectionTypes> = OnceLock::new();

pub fn collection_types() -> &'static CollectionTypes {
    COLL_TYPES.get_or_init(|| CollectionTypes {
        t_dict_storage: make_coll_type("s18_DictionaryStorageC", "_DictionaryStorage", KIND_CLASS, 64),
        t_set_storage: make_coll_type("s11_SetStorageC", "_SetStorage", KIND_CLASS, 64),
        t_raw_dict_storage: make_coll_type("s22__RawDictionaryStorageC", "__RawDictionaryStorage", KIND_CLASS, 64),
        t_raw_set_storage: make_coll_type("s15__RawSetStorageC", "__RawSetStorage", KIND_CLASS, 64),
        t_native_dict: make_coll_type("s17_NativeDictionaryV", "_NativeDictionary", KIND_STRUCT, 8),
        t_native_set: make_coll_type("s10_NativeSetV", "_NativeSet", KIND_STRUCT, 8),
        t_managed_buffer: make_coll_type("s13ManagedBufferC", "ManagedBuffer", KIND_CLASS, 64),
        t_managed_buffer_ptr: make_coll_type("s20ManagedBufferPointerV", "ManagedBufferPointer", KIND_STRUCT, 8),
        t_contiguous_array_storage: make_coll_type("s23_ContiguousArrayStorageC", "_ContiguousArrayStorage", KIND_CLASS, 64),
        t_contiguous_array_storage_base: make_coll_type("s28__ContiguousArrayStorageBaseC", "__ContiguousArrayStorageBase", KIND_CLASS, 64),
    })
}

pub extern "C" fn ma_contiguous_array_storage(req: usize, elem: *const c_void) -> MetadataResponse {
    if elem.is_null() {
        return MetadataResponse {
            value: collection_types().t_contiguous_array_storage.meta,
            state: 0,
        };
    }
    let args = [elem, std::ptr::null()];
    swift_getGenericMetadata(
        req,
        args.as_ptr(),
        collection_types().t_contiguous_array_storage.desc as *const c_void,
    )
}

pub extern "C" fn ma_contiguous_array_storage_base(_req: usize) -> MetadataResponse {
    MetadataResponse {
        value: collection_types().t_contiguous_array_storage_base.meta,
        state: 0,
    }
}

extern "C" fn body_array_storage_static_element_type(f: &mut SwiftFrame) {
    let storage = f.self_;
    let (elem, _) = extract_storage_type_args(0, storage, true);
    if !elem.is_null() {
        f.ret1(elem as u64);
    } else {
        f.ret1(crate::metadata::lookup_known_mangled_type("yp").unwrap_or(std::ptr::null()) as u64);
    }
}
crate::swift_entry!(obuntu_aot_arr_storage_static_elem, body_array_storage_static_element_type);

pub extern "C" fn ma_dict_storage(
    req: usize,
    k: *const c_void,
    v: *const c_void,
) -> MetadataResponse {
    if k.is_null() && v.is_null() {
        return MetadataResponse {
            value: collection_types().t_dict_storage.meta,
            state: 0,
        };
    }
    let args = [k, v];
    swift_getGenericMetadata(
        req,
        args.as_ptr(),
        collection_types().t_dict_storage.desc as *const c_void,
    )
}

pub extern "C" fn ma_set_storage(req: usize, elem: *const c_void) -> MetadataResponse {
    if elem.is_null() {
        return MetadataResponse {
            value: collection_types().t_set_storage.meta,
            state: 0,
        };
    }
    let args = [elem, std::ptr::null()];
    swift_getGenericMetadata(
        req,
        args.as_ptr(),
        collection_types().t_set_storage.desc as *const c_void,
    )
}

pub extern "C" fn ma_raw_dict_storage(_req: usize) -> MetadataResponse {
    MetadataResponse {
        value: collection_types().t_raw_dict_storage.meta,
        state: 0,
    }
}

pub extern "C" fn ma_raw_set_storage(_req: usize) -> MetadataResponse {
    MetadataResponse {
        value: collection_types().t_raw_set_storage.meta,
        state: 0,
    }
}

pub extern "C" fn ma_native_dict(
    req: usize,
    k: *const c_void,
    v: *const c_void,
) -> MetadataResponse {
    if k.is_null() && v.is_null() {
        return MetadataResponse {
            value: collection_types().t_native_dict.meta,
            state: 0,
        };
    }
    let args = [k, v];
    swift_getGenericMetadata(
        req,
        args.as_ptr(),
        collection_types().t_native_dict.desc as *const c_void,
    )
}

pub extern "C" fn ma_native_set(req: usize, elem: *const c_void) -> MetadataResponse {
    if elem.is_null() {
        return MetadataResponse {
            value: collection_types().t_native_set.meta,
            state: 0,
        };
    }
    let args = [elem, std::ptr::null()];
    swift_getGenericMetadata(
        req,
        args.as_ptr(),
        collection_types().t_native_set.desc as *const c_void,
    )
}

pub extern "C" fn ma_managed_buffer(
    _req: usize,
    hdr: *const c_void,
    elem: *const c_void,
) -> MetadataResponse {
    static MB_CACHE: OnceLock<Mutex<HashMap<(usize, usize), usize>>> = OnceLock::new();
    let cache = MB_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (hdr as usize, elem as usize);
    let mut guard = cache.lock().unwrap();
    let meta = *guard.entry(key).or_insert_with(|| {
        let args = [hdr, elem];
        swift_allocateGenericClassMetadata(
            collection_types().t_managed_buffer.desc as *const c_void,
            args.as_ptr(),
            std::ptr::null(),
        ) as usize
    });
    MetadataResponse {
        value: meta as *const c_void,
        state: 0,
    }
}

pub extern "C" fn ma_managed_buffer_ptr(
    req: usize,
    hdr: *const c_void,
    elem: *const c_void,
) -> MetadataResponse {
    if hdr.is_null() && elem.is_null() {
        return MetadataResponse {
            value: collection_types().t_managed_buffer_ptr.meta,
            state: 0,
        };
    }
    let args = [hdr, elem];
    swift_getGenericMetadata(
        req,
        args.as_ptr(),
        collection_types().t_managed_buffer_ptr.desc as *const c_void,
    )
}

// --- Darwin x86_64 `swiftcc` Bodies ---

// _DictionaryStorage<K, V>.allocate(capacity: Int) -> _DictionaryStorage<K, V>
// r13 = Self.Type, rdi = capacity
extern "C" fn body_dict_storage_alloc(f: &mut SwiftFrame) {
    let cap = f.arg(0) as usize;
    let (k, v) = extract_storage_type_args(f.self_, 0, false);
    let k = if k.is_null() && valid_ptr(f.arg(1)) { f.arg(1) as *const c_void } else { k };
    let v = if v.is_null() && valid_ptr(f.arg(2)) { f.arg(2) as *const c_void } else { v };
    let obj = alloc_hash_storage(f.self_ as *const c_void, k, v, cap, false);
    f.ret1(obj as u64);
}

// _DictionaryStorage<K, V>.resize(original: __RawDictionaryStorage, capacity: Int, move: Bool)
// r13 = Self.Type, rdi = original, rsi = capacity, rdx = move
// Per Darwin Swift stdlib ABI, allocates an empty storage sized for `capacity` with updated age
// and preserved seed; the caller's inlined `_NativeDictionary.resize` migrates entries.
extern "C" fn body_dict_storage_resize(f: &mut SwiftFrame) {
    let orig = f.arg(0);
    let new_cap = f.arg(1) as usize;
    let is_move = (f.arg(2) & 1) != 0;
    if new_cap == 0 {
        f.ret1(empty_dictionary_singleton_ptr() as u64);
        return;
    }
    let (k, v) = extract_storage_type_args(f.self_, orig, false);
    let scale = dict_scale_for_capacity(new_cap);
    let (age, seed) = if !is_empty_singleton(orig) {
        let a = if is_move { rd32(orig + 0x24).wrapping_add(1) } else { 0 };
        (a, rd64(orig + 0x28))
    } else {
        (0, DEFAULT_HASH_SEED)
    };
    let obj = alloc_hash_storage_with_scale(f.self_ as *const c_void, k, v, scale, age, seed, false);
    f.ret1(obj as u64);
}

// _DictionaryStorage<K, V>.copy(original: __RawDictionaryStorage)
// r13 = Self.Type, rdi = original
extern "C" fn body_dict_storage_copy(f: &mut SwiftFrame) {
    let orig = f.arg(0);
    if is_empty_singleton(orig) {
        f.ret1(empty_dictionary_singleton_ptr() as u64);
        return;
    }
    let (k, v) = extract_storage_type_args(f.self_, orig, false);
    let scale = rd8(orig + 0x20);
    let age = rd32(orig + 0x24);
    let seed = rd64(orig + 0x28);
    let obj = alloc_hash_storage_with_scale(f.self_ as *const c_void, k, v, scale, age, seed, false);
    f.ret1(obj as u64);
}

// _DictionaryStorage<K, V>.convert(_ cocoa: __CocoaDictionary, capacity: Int)
extern "C" fn body_dict_storage_convert(f: &mut SwiftFrame) {
    let cap = f.arg(1) as usize;
    let (k, v) = extract_storage_type_args(f.self_, 0, false);
    let obj = alloc_hash_storage(f.self_ as *const c_void, k, v, cap.max(1), false);
    f.ret1(obj as u64);
}

// _SetStorage<E>.allocate(capacity: Int) -> _SetStorage<E>
extern "C" fn body_set_storage_alloc(f: &mut SwiftFrame) {
    let cap = f.arg(0) as usize;
    let (e, _) = extract_storage_type_args(f.self_, 0, true);
    let e = if e.is_null() && valid_ptr(f.arg(1)) { f.arg(1) as *const c_void } else { e };
    let obj = alloc_hash_storage(f.self_ as *const c_void, e, std::ptr::null(), cap, true);
    f.ret1(obj as u64);
}

// _SetStorage<E>.resize(original: __RawSetStorage, capacity: Int, move: Bool)
extern "C" fn body_set_storage_resize(f: &mut SwiftFrame) {
    let orig = f.arg(0);
    let new_cap = f.arg(1) as usize;
    let is_move = (f.arg(2) & 1) != 0;
    if new_cap == 0 {
        f.ret1(empty_set_singleton_ptr() as u64);
        return;
    }
    let (e, _) = extract_storage_type_args(f.self_, orig, true);
    let scale = dict_scale_for_capacity(new_cap);
    let (age, seed) = if !is_empty_singleton(orig) {
        let a = if is_move { rd32(orig + 0x24).wrapping_add(1) } else { 0 };
        (a, rd64(orig + 0x28))
    } else {
        (0, DEFAULT_HASH_SEED)
    };
    let obj = alloc_hash_storage_with_scale(
        f.self_ as *const c_void,
        e,
        std::ptr::null(),
        scale,
        age,
        seed,
        true,
    );
    f.ret1(obj as u64);
}

// _SetStorage<E>.copy(original: __RawSetStorage)
extern "C" fn body_set_storage_copy(f: &mut SwiftFrame) {
    let orig = f.arg(0);
    if is_empty_singleton(orig) {
        f.ret1(empty_set_singleton_ptr() as u64);
        return;
    }
    let (e, _) = extract_storage_type_args(f.self_, orig, true);
    let scale = rd8(orig + 0x20);
    let age = rd32(orig + 0x24);
    let seed = rd64(orig + 0x28);
    let obj = alloc_hash_storage_with_scale(
        f.self_ as *const c_void,
        e,
        std::ptr::null(),
        scale,
        age,
        seed,
        true,
    );
    f.ret1(obj as u64);
}

// _SetStorage<E>.convert(_ cocoa: __CocoaSet, capacity: Int)
extern "C" fn body_set_storage_convert(f: &mut SwiftFrame) {
    let cap = f.arg(1) as usize;
    let (e, _) = extract_storage_type_args(f.self_, 0, true);
    let obj = alloc_hash_storage(f.self_ as *const c_void, e, std::ptr::null(), cap.max(1), true);
    f.ret1(obj as u64);
}

// Dictionary(minimumCapacity:) / _NativeDictionary(capacity:)
// rdi = capacity, rsi = K meta, rdx = V meta
extern "C" fn body_native_dict_cap(f: &mut SwiftFrame) {
    let cap = f.arg(0) as usize;
    let k = f.arg(1) as *const c_void;
    let v = f.arg(2) as *const c_void;
    let storage_meta = ma_dict_storage(0, k, v).value;
    let obj = alloc_hash_storage(storage_meta, k, v, cap, false);
    f.ret1(obj as u64);
}

// Set(minimumCapacity:) / _NativeSet(capacity:)
// rdi = capacity, rsi = E meta
extern "C" fn body_native_set_cap(f: &mut SwiftFrame) {
    let cap = f.arg(0) as usize;
    let e = f.arg(1) as *const c_void;
    let storage_meta = ma_set_storage(0, e).value;
    let obj = alloc_hash_storage(storage_meta, e, std::ptr::null(), cap, true);
    f.ret1(obj as u64);
}

extern "C" fn body_native_dict_empty(f: &mut SwiftFrame) {
    f.ret1(empty_dictionary_singleton_ptr() as u64);
}

extern "C" fn body_native_dict_from_raw(f: &mut SwiftFrame) {
    f.ret1(f.arg(0));
}

extern "C" fn body_native_keys(f: &mut SwiftFrame) {
    let storage = f.arg(0);
    f.ret1(if valid_ptr(storage) { rd64(storage + 0x30) } else { 0 });
}

extern "C" fn body_native_values(f: &mut SwiftFrame) {
    let storage = f.arg(0);
    f.ret1(if valid_ptr(storage) { rd64(storage + 0x38) } else { 0 });
}

extern "C" fn body_native_remove_all<const IS_SET: bool>(f: &mut SwiftFrame) {
    let slot = f.self_;
    if !valid_ptr(slot) {
        return;
    }
    let storage = rd64(slot);
    if is_empty_singleton(storage) {
        return;
    }
    let is_unique = (f.arg(0) & 1) != 0;
    if is_unique {
        let scale = rd8(storage + 0x20);
        let nbuckets = dict_bucket_count(scale);
        unsafe {
            *((storage + 0x10) as *mut usize) = 0;
        }
        clear_hash_bitmap(storage as *mut u8, nbuckets, IS_SET);
    } else {
        let empty = if IS_SET {
            empty_set_singleton_ptr() as u64
        } else {
            empty_dictionary_singleton_ptr() as u64
        };
        unsafe {
            *(slot as *mut u64) = empty;
        }
    }
}

// --- Swift Array._createNewBuffer, _ArrayBuffer, and _CocoaArrayWrapper ---

const BRIDGE_OBJC_MASK: u64 = 0x4000_0000_0000_0001;
const BRIDGE_PTR_MASK: u64 = 0x00ff_ffff_ffff_fff8;

#[inline]
fn untag_bridge_object(raw: u64) -> u64 {
    if (raw & 1) != 0 {
        raw
    } else {
        raw & BRIDGE_PTR_MASK
    }
}

fn nsarray_elements(raw: u64) -> Vec<*mut c_void> {
    let ptr = untag_bridge_object(raw) as *mut c_void;
    if (ptr as usize) < 0x1000 {
        return Vec::new();
    }
    if let Some(v) = nsarray_to_vec(ptr) {
        return v;
    }
    if is_objc_instance(ptr) {
        let count = objc_msgSend(ptr, intern_sel("count"), 0, 0, 0, 0) as usize;
        let sel_at = intern_sel("objectAtIndex:");
        let mut out = Vec::with_capacity(count.min(1_000_000));
        for i in 0..count.min(1_000_000) {
            out.push(objc_msgSend(ptr, sel_at, i, 0, 0, 0));
        }
        return out;
    }
    Vec::new()
}

fn nsarray_count(raw: u64) -> usize {
    let ptr = untag_bridge_object(raw) as *mut c_void;
    if (ptr as usize) < 0x1000 {
        return 0;
    }
    if let Some(v) = nsarray_to_vec(ptr) {
        return v.len();
    }
    if is_objc_instance(ptr) {
        return objc_msgSend(ptr, intern_sel("count"), 0, 0, 0, 0) as usize;
    }
    0
}

fn array_storage_class_meta() -> *const c_void {
    collection_types().t_contiguous_array_storage.meta
}

fn compute_new_array_cap(old_count: usize, min_cap: usize, grow_for_append: bool) -> usize {
    let base = min_cap.max(old_count);
    if grow_for_append {
        base.max(old_count.saturating_mul(2)).max(4)
    } else {
        base.max(4)
    }
}

fn create_new_array_storage(
    old_raw: u64,
    min_cap: usize,
    grow_for_append: bool,
    elem_size: usize,
) -> *mut SwiftHeapObject {
    let elem_sz = elem_size.max(1);
    let untagged = untag_bridge_object(old_raw);
    let is_cocoa = (old_raw & BRIDGE_OBJC_MASK) != 0
        || (valid_ptr(untagged) && is_objc_instance(untagged as *const c_void));

    if is_cocoa {
        let elems = nsarray_elements(old_raw);
        let old_count = elems.len();
        let new_cap = compute_new_array_cap(old_count, min_cap, grow_for_append);
        let obj = swift_allocObject(array_storage_class_meta(), 32 + new_cap * elem_sz, 15);
        if obj.is_null() {
            return empty_array_storage_ptr() as *mut SwiftHeapObject;
        }
        unsafe {
            let base = obj as *mut u8;
            *(base.add(0x10) as *mut usize) = old_count;
            *(base.add(0x18) as *mut usize) = new_cap << 1;
            if elem_sz == 8 {
                let dst = base.add(0x20) as *mut *mut c_void;
                for (i, &p) in elems.iter().enumerate() {
                    if is_objc_instance(p) {
                        objc_retain(p);
                    }
                    *dst.add(i) = p;
                }
            } else if elem_sz == std::mem::size_of::<SwiftString>() {
                let dst = base.add(0x20) as *mut SwiftString;
                for (i, &p) in elems.iter().enumerate() {
                    let s = nsstring_to_string(p).unwrap_or_default();
                    *dst.add(i) = SwiftString::from_bytes(s.as_bytes());
                }
            }
        }
        return obj;
    }

    let empty_ptr = empty_array_storage_ptr() as u64;
    let old_count = if valid_ptr(untagged) && untagged != empty_ptr {
        (rd64(untagged + 0x10) as usize).min(16_000_000)
    } else {
        0
    };
    let new_cap = compute_new_array_cap(old_count, min_cap, grow_for_append);
    let obj = swift_allocObject(array_storage_class_meta(), 32 + new_cap * elem_sz, 15);
    if obj.is_null() {
        return empty_array_storage_ptr() as *mut SwiftHeapObject;
    }
    unsafe {
        let base = obj as *mut u8;
        *(base.add(0x10) as *mut usize) = old_count;
        *(base.add(0x18) as *mut usize) = new_cap << 1;
        if old_count > 0 && valid_ptr(untagged) && untagged != empty_ptr {
            std::ptr::copy_nonoverlapping(
                (untagged as *const u8).add(0x20),
                base.add(0x20),
                old_count * elem_sz,
            );
        }
    }
    obj
}

extern "C" fn body_array_create_new_buf<const ELEM_SIZE: usize>(f: &mut SwiftFrame) {
    let min_cap = f.arg(1) as usize;
    let grow = (f.arg(2) & 1) != 0;
    let elem_sz = if ELEM_SIZE != 0 {
        ELEM_SIZE
    } else if valid_ptr(f.arg(3)) {
        metadata_stride(f.arg(3) as *const c_void).max(1)
    } else {
        8
    };
    let old_raw = if valid_ptr(f.self_) {
        rd64(f.self_)
    } else {
        0
    };
    let new_obj = create_new_array_storage(old_raw, min_cap, grow, elem_sz);
    if valid_ptr(f.self_) {
        unsafe {
            *(f.self_ as *mut u64) = new_obj as u64;
        }
    }
    f.ret1(new_obj as u64);
}

extern "C" fn body_array_buf_consume_new(f: &mut SwiftFrame) {
    let min_cap = f.arg(1) as usize;
    let grow = (f.arg(2) & 1) != 0;
    let old_raw = if f.arg(3) != 0 {
        f.arg(3)
    } else if valid_ptr(f.self_) {
        let maybe_slot = rd64(f.self_);
        if (maybe_slot & BRIDGE_OBJC_MASK) != 0 || valid_ptr(untag_bridge_object(maybe_slot)) {
            maybe_slot
        } else {
            f.self_
        }
    } else {
        f.self_
    };
    let new_obj = create_new_array_storage(old_raw, min_cap, grow, 8);
    f.ret1(new_obj as u64);
}

fn read_anyobject_element(storage_raw: u64, idx: usize) -> u64 {
    let untagged = untag_bridge_object(storage_raw);
    let is_cocoa = (storage_raw & BRIDGE_OBJC_MASK) != 0
        || (valid_ptr(untagged) && is_objc_instance(untagged as *const c_void));
    if is_cocoa {
        let elems = nsarray_elements(storage_raw);
        if let Some(&p) = elems.get(idx) {
            if is_objc_instance(p) {
                objc_retain(p);
            }
            return p as u64;
        }
        return 0;
    }
    if valid_ptr(untagged) && untagged != empty_array_storage_ptr() as u64 {
        let count = rd64(untagged + 0x10) as usize;
        if idx < count {
            let p = rd64(untagged + 0x20 + (idx as u64) * 8);
            if valid_ptr(p) && is_objc_instance(p as *const c_void) {
                objc_retain(p as *mut c_void);
            }
            return p;
        }
    }
    0
}

extern "C" fn body_array_buf_get_slow(f: &mut SwiftFrame) {
    let idx = f.arg(0) as usize;
    let storage = if f.arg(1) != 0 { f.arg(1) } else { f.self_ };
    f.ret1(read_anyobject_element(storage, idx));
}

extern "C" fn body_array_buf_type_check_slow(_f: &mut SwiftFrame) {}

extern "C" fn body_array_buf_copy_contents(f: &mut SwiftFrame) {
    let dst = f.arg(0) as *mut u64;
    let dst_cap = f.arg(1) as usize;
    let storage = if f.arg(2) != 0 { f.arg(2) } else { f.self_ };
    let untagged = untag_bridge_object(storage);
    let is_cocoa = (storage & BRIDGE_OBJC_MASK) != 0
        || (valid_ptr(untagged) && is_objc_instance(untagged as *const c_void));
    let copied = if dst.is_null() || dst_cap == 0 {
        0
    } else if is_cocoa {
        let elems = nsarray_elements(storage);
        let n = elems.len().min(dst_cap);
        for (i, &p) in elems.iter().take(n).enumerate() {
            if is_objc_instance(p) {
                objc_retain(p);
            }
            unsafe { *dst.add(i) = p as u64; }
        }
        n
    } else if valid_ptr(untagged) && untagged != empty_array_storage_ptr() as u64 {
        let count = (rd64(untagged + 0x10) as usize).min(16_000_000);
        let n = count.min(dst_cap);
        unsafe {
            std::ptr::copy_nonoverlapping((untagged + 0x20) as *const u64, dst, n);
        }
        n
    } else {
        0
    };
    f.ret = [storage, copied as u64, copied as u64, 0];
}

extern "C" fn body_cocoa_array_end_index(f: &mut SwiftFrame) {
    let ns = if f.arg(0) != 0 { f.arg(0) } else { f.self_ };
    f.ret1(nsarray_count(ns) as u64);
}

extern "C" fn body_cocoa_array_start_index(f: &mut SwiftFrame) {
    f.ret1(0);
}

extern "C" fn body_cocoa_array_subscript(f: &mut SwiftFrame) {
    let idx = f.arg(0) as usize;
    let ns = if f.arg(1) != 0 { f.arg(1) } else { f.self_ };
    f.ret1(read_anyobject_element(ns, idx));
}

extern "C" fn body_cocoa_array_copy_buffer(f: &mut SwiftFrame) {
    let dst = f.arg(0) as *mut *mut c_void;
    let ns = if f.arg(1) != 0 { f.arg(1) } else { f.self_ };
    if dst.is_null() {
        return;
    }
    let elems = nsarray_elements(ns);
    for (i, &p) in elems.iter().enumerate() {
        if is_objc_instance(p) {
            objc_retain(p);
        }
        unsafe { *dst.add(i) = p; }
    }
}

extern "C" fn body_cocoa_array_slice(f: &mut SwiftFrame) {
    let lo = f.arg(0) as usize;
    let hi = f.arg(1) as usize;
    let ns = if f.arg(2) != 0 { f.arg(2) } else { f.self_ };
    let elems = nsarray_elements(ns);
    let lo_c = lo.min(elems.len());
    let hi_c = hi.clamp(lo_c, elems.len());
    let sub = &elems[lo_c..hi_c];
    let cap = sub.len().max(4);
    let obj = swift_allocObject(array_storage_class_meta(), 32 + cap * 8, 15);
    if obj.is_null() {
        f.ret = [0, 0, 0, 0];
        return;
    }
    unsafe {
        let base = obj as *mut u8;
        *(base.add(0x10) as *mut usize) = sub.len();
        *(base.add(0x18) as *mut usize) = cap << 1;
        let dst = base.add(0x20) as *mut *mut c_void;
        for (i, &p) in sub.iter().enumerate() {
            if is_objc_instance(p) {
                objc_retain(p);
            }
            *dst.add(i) = p;
        }
        let start = base.add(0x20) as u64;
        let end = start + (sub.len() as u64) * 8;
        f.ret = [obj as u64, start, end, 0];
    }
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_create_new_anyobj, body_array_create_new_buf::<8>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_create_new_str, body_array_create_new_buf::<16>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_create_new_gen, body_array_create_new_buf::<0>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_buf_consume_new, body_array_buf_consume_new);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_buf_get_slow, body_array_buf_get_slow);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_buf_type_check, body_array_buf_type_check_slow);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_buf_copy_contents, body_array_buf_copy_contents);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cocoa_arr_end, body_cocoa_array_end_index);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cocoa_arr_start, body_cocoa_array_start_index);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cocoa_arr_sub, body_cocoa_array_subscript);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cocoa_arr_copy_buf, body_cocoa_array_copy_buffer);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cocoa_arr_slice, body_cocoa_array_slice);

// --- ManagedBuffer<Header, Element> & ManagedBufferPointer<Header, Element> ---

#[derive(Clone, Copy)]
struct ManagedBufferInfo {
    header_off: usize,
    elem_off: usize,
    capacity: usize,
}

static MANAGED_BUFFERS: OnceLock<Mutex<HashMap<usize, ManagedBufferInfo>>> = OnceLock::new();

fn managed_buffers() -> &'static Mutex<HashMap<usize, ManagedBufferInfo>> {
    MANAGED_BUFFERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn compute_managed_buffer_layout(
    hdr_meta: *const c_void,
    elem_meta: *const c_void,
) -> (usize, usize, usize, usize, usize) {
    let hdr_sz = if valid_ptr(hdr_meta as u64) {
        metadata_size(hdr_meta).min(1 << 20)
    } else {
        16
    };
    let hdr_am = if valid_ptr(hdr_meta as u64) {
        metadata_align(hdr_meta).saturating_sub(1).min(63)
    } else {
        7
    };
    let elem_stride = if valid_ptr(elem_meta as u64) {
        metadata_stride(elem_meta).clamp(1, 1 << 20)
    } else {
        8
    };
    let elem_am = if valid_ptr(elem_meta as u64) {
        metadata_align(elem_meta).saturating_sub(1).min(63)
    } else {
        7
    };
    let header_off = (16 + hdr_am) & !hdr_am;
    let elem_off = (header_off + hdr_sz + elem_am) & !elem_am;
    (header_off, elem_off, elem_stride, hdr_am, elem_am)
}

/// What the header and the elements of a managed buffer are. A class of an app's own that is one
/// has arguments of its own; those that are meant are with `ManagedBuffer` above it.
fn managed_buffer_args(class: u64) -> (*const c_void, *const c_void) {
    const ABOVE: u64 = 8;
    const DESCRIPTOR: u64 = 0x40;
    const ARGUMENTS: u64 = 0x50;
    const DEEPEST: usize = 32;
    let own = collection_types().t_managed_buffer.desc as u64;
    let mut c = class;
    for _ in 0..DEEPEST {
        if !valid_ptr(c) || obuntu_abi_objc::runtime::is_known_objc_class(c as usize) || rd64(c + 0x20) & 3 == 0 {
            break;
        }
        if rd64(c + DESCRIPTOR) == own {
            return (rd64(c + ARGUMENTS) as *const c_void, rd64(c + ARGUMENTS + 8) as *const c_void);
        }
        c = rd64(c + ABOVE);
    }
    extract_storage_type_args(class, 0, false)
}

fn lookup_managed_buffer_info(buf: u64) -> ManagedBufferInfo {
    if let Some(&info) = managed_buffers().lock().unwrap().get(&(buf as usize)) {
        return info;
    }
    let (hdr_meta, elem_meta) = managed_buffer_args(rd64(buf));
    let (header_off, elem_off, _, _, _) = compute_managed_buffer_layout(hdr_meta, elem_meta);
    ManagedBufferInfo {
        header_off,
        elem_off,
        capacity: 1,
    }
}

/// `ManagedBuffer<Header, Element>.create(minimumCapacity:makingHeaderWith:)`
/// `r13`/`x20` = `Self.Type` (`ManagedBuffer<Header, Element>` class metadata),
/// `arg(0)` = `minimumCapacity`, `arg(1)` = closure fn, `arg(2)` = closure ctx.
extern "C" fn body_managed_buffer_create(f: &mut SwiftFrame) {
    let min_cap = (f.arg(0) as usize).min(16_000_000);
    let fn_ptr = f.arg(1);
    let ctx_ptr = f.arg(2);
    let (hdr_meta, elem_meta) = managed_buffer_args(f.self_);
    if elem_meta.is_null() {
        crate::rt::fatal(&format!("a managed buffer of a type that does not say what is in it: {}", crate::rt::type_name(f.self_)));
    }
    let (header_off, elem_off, elem_stride, hdr_am, elem_am) =
        compute_managed_buffer_layout(hdr_meta, elem_meta);
    let alloc_elems = min_cap.max(1);
    let total_size = elem_off + alloc_elems * elem_stride;
    let align_mask = hdr_am.max(elem_am).max(15);
    let isa = if valid_ptr(f.self_) {
        f.self_ as *const c_void
    } else {
        collection_types().t_managed_buffer.meta
    };
    let obj = swift_allocObject(isa, total_size, align_mask);
    if obj.is_null() {
        f.ret1(0);
        return;
    }
    unsafe {
        std::ptr::write_bytes((obj as *mut u8).add(0x10), 0, total_size - 0x10);
    }
    managed_buffers().lock().unwrap().insert(
        obj as usize,
        ManagedBufferInfo {
            header_off,
            elem_off,
            capacity: min_cap,
        },
    );
    #[cfg(target_arch = "x86_64")]
    if fn_ptr >= 0x1000 && fn_ptr < 0x0000_8000_0000_0000 {
        let hdr_ptr = (obj as usize + header_off) as u64;
        let (_r0, _r1, err) =
            crate::swiftcc::call_swift_closure(fn_ptr, ctx_ptr, hdr_ptr, obj as u64);
        f.error = err;
        if err != 0 {
            crate::heap::swift_release(obj);
            f.ret1(0);
            return;
        }
    }
    f.ret1(obj as u64);
}

extern "C" fn body_managed_buffer_header_addr(f: &mut SwiftFrame) {
    let buf = if valid_ptr(f.self_) { f.self_ } else { f.arg(0) };
    if !valid_ptr(buf) {
        f.ret1(0);
        return;
    }
    let info = lookup_managed_buffer_info(buf);
    f.ret1(buf + info.header_off as u64);
}

extern "C" fn body_managed_buffer_elem_addr(f: &mut SwiftFrame) {
    let buf = if valid_ptr(f.self_) { f.self_ } else { f.arg(0) };
    if !valid_ptr(buf) {
        f.ret1(0);
        return;
    }
    let info = lookup_managed_buffer_info(buf);
    f.ret1(buf + info.elem_off as u64);
}

extern "C" fn body_managed_buffer_capacity(f: &mut SwiftFrame) {
    let buf = if valid_ptr(f.self_) { f.self_ } else { f.arg(0) };
    if !valid_ptr(buf) {
        f.ret1(0);
        return;
    }
    let info = lookup_managed_buffer_info(buf);
    f.ret1(info.capacity as u64);
}

extern "C" fn body_managed_buffer_deinit(f: &mut SwiftFrame) {
    if valid_ptr(f.self_) {
        managed_buffers().lock().unwrap().remove(&(f.self_ as usize));
    }
    f.ret1(f.self_);
}

extern "C" fn body_managed_buffer_ptr_init(f: &mut SwiftFrame) {
    f.ret1(f.arg(0));
}

/// `ManagedBufferPointer<Header, Element>._headerPointer.getter`
/// Value-type `self` is passed in `arg(0)` (`rdi`/`x0`), `Header` metadata in `arg(1)`,
/// `Element` metadata in `arg(2)`. `f.self_` (`r13`/`x20`) is NOT `self`.
extern "C" fn body_managed_buffer_ptr_header_addr(f: &mut SwiftFrame) {
    let buf = f.arg(0);
    if !valid_ptr(buf) {
        f.ret1(0);
        return;
    }
    let hdr_meta = f.arg(1);
    let elem_meta = f.arg(2);
    let header_off = if valid_ptr(hdr_meta) {
        compute_managed_buffer_layout(hdr_meta as *const c_void, elem_meta as *const c_void).0
    } else {
        lookup_managed_buffer_info(buf).header_off
    };
    f.ret1(buf + header_off as u64);
}

/// `ManagedBufferPointer<Header, Element>._elementPointer.getter`
/// Value-type `self` is passed in `arg(0)` (`rdi`/`x0`), `Header` metadata in `arg(1)`,
/// `Element` metadata in `arg(2)`. `f.self_` (`r13`/`x20`) is NOT `self`.
extern "C" fn body_managed_buffer_ptr_elem_addr(f: &mut SwiftFrame) {
    let buf = f.arg(0);
    if !valid_ptr(buf) {
        f.ret1(0);
        return;
    }
    let hdr_meta = f.arg(1);
    let elem_meta = f.arg(2);
    let elem_off = if valid_ptr(hdr_meta) && valid_ptr(elem_meta) {
        compute_managed_buffer_layout(hdr_meta as *const c_void, elem_meta as *const c_void).1
    } else {
        lookup_managed_buffer_info(buf).elem_off
    };
    f.ret1(buf + elem_off as u64);
}

extern "C" fn body_managed_buffer_ptr_is_unique(f: &mut SwiftFrame) {
    let slot = f.self_;
    let buf = if valid_ptr(slot) {
        let w = rd64(slot);
        if valid_ptr(w) { w } else { slot }
    } else {
        f.arg(0)
    };
    let uniq = if valid_ptr(buf) {
        swift_isUniquelyReferenced_nonNull_native(buf as *const SwiftHeapObject)
    } else {
        false
    };
    f.ret1(u64::from(uniq));
}

// --- Array<Element>.append(_:) & Array<Element>.append(contentsOf:) ---

/// Resolve `Element` metadata from either direct `Element` metadata or `Array<Element>` metadata
/// (Darwin `Array.append` callers may pass `Array<T>` in `arg(1)` as observed in `ChatGPT 0x4d22fd4`).
fn resolve_array_elem_meta(raw: u64) -> *const c_void {
    if !valid_ptr(raw) {
        return std::ptr::null();
    }
    let meta = raw as *const c_void;
    let array_desc = lookup_known_mangled_type("Sa")
        .map(|m| swift_getTypeContextDescriptor(m))
        .unwrap_or(std::ptr::null());
    let md_desc = swift_getTypeContextDescriptor(meta);
    if !array_desc.is_null() && md_desc == array_desc {
        let inner = rd64(raw + 0x10);
        if valid_ptr(inner) {
            return inner as *const c_void;
        }
    }
    meta
}

fn ensure_writable_array_storage(
    slot: *mut u64,
    needed_extra: usize,
    elem_stride: usize,
) -> (*mut u8, usize) {
    let old_raw = unsafe { *slot };
    let empty_ptr = empty_array_storage_ptr() as u64;
    let untagged = untag_bridge_object(old_raw);
    let is_cocoa = (old_raw & BRIDGE_OBJC_MASK) != 0
        || (valid_ptr(untagged) && is_objc_instance(untagged as *const c_void));

    if !is_cocoa && valid_ptr(untagged) && untagged != empty_ptr {
        let count = (rd64(untagged + 0x10) as usize).min(16_000_000);
        let cap = (rd64(untagged + 0x18) >> 1) as usize;
        if count.saturating_add(needed_extra) <= cap
            && swift_isUniquelyReferenced_nonNull_native(untagged as *const SwiftHeapObject)
        {
            return (untagged as *mut u8, count);
        }
    }

    let old_count = if is_cocoa {
        nsarray_count(old_raw)
    } else if valid_ptr(untagged) && untagged != empty_ptr {
        (rd64(untagged + 0x10) as usize).min(16_000_000)
    } else {
        0
    };
    let min_cap = old_count.saturating_add(needed_extra);
    let new_obj = create_new_array_storage(old_raw, min_cap, true, elem_stride);
    unsafe {
        *slot = new_obj as u64;
    }
    (new_obj as *mut u8, old_count)
}

/// Appends the element at `element` (taken) to the `[Element]` at `array`.
pub fn array_append(array: u64, element: u64, element_type: *const c_void) {
    let stride = metadata_stride(element_type);
    let (storage, count) = ensure_writable_array_storage(array as *mut u64, 1, stride);
    unsafe {
        std::ptr::copy_nonoverlapping(element as *const u8, storage.add(0x20 + count * stride), metadata_size(element_type));
        *(storage.add(0x10) as *mut usize) = count + 1;
    }
}

/// `Array<Element>.append(_ newElement: __owned Element)` (`_$sSa6appendyyxnF`)
/// `r13`/`x20` = `*mut Array` (inout `_storage` word), `arg(0)` = `*const Element`,
/// `arg(1)` = `Element` or `Array<Element>` metadata.
extern "C" fn body_array_append(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) {
        return;
    }
    let elem_ptr = f.arg(0) as *const u8;
    let elem_meta = resolve_array_elem_meta(f.arg(1));
    let elem_size = if valid_ptr(elem_meta as u64) {
        metadata_size(elem_meta).clamp(1, 1 << 20)
    } else {
        8
    };
    let elem_stride = if valid_ptr(elem_meta as u64) {
        metadata_stride(elem_meta).clamp(1, 1 << 20)
    } else {
        elem_size
    };
    let (storage, count) = ensure_writable_array_storage(f.self_ as *mut u64, 1, elem_stride);
    if storage.is_null() || storage as usize == empty_array_storage_ptr() as usize {
        return;
    }
    unsafe {
        let dst = storage.add(0x20 + count * elem_stride);
        if valid_ptr(elem_ptr as u64) {
            std::ptr::copy_nonoverlapping(elem_ptr, dst, elem_size);
        } else {
            std::ptr::write_bytes(dst, 0, elem_size);
        }
        *(storage.add(0x10) as *mut usize) = count + 1;
    }
}

/// `Array<Element>.append<S: Sequence>(contentsOf newElements: __owned S)`
extern "C" fn body_array_append_contents_of(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) || !valid_ptr(f.arg(0)) {
        return;
    }
    let elem_meta = resolve_array_elem_meta(f.arg(1));
    let elem_size = if valid_ptr(elem_meta as u64) {
        metadata_size(elem_meta).clamp(1, 1 << 20)
    } else {
        8
    };
    let elem_stride = if valid_ptr(elem_meta as u64) {
        metadata_stride(elem_meta).clamp(1, 1 << 20)
    } else {
        elem_size
    };
    // Best-effort support when `newElements` is a native `Array` pointer (word0 = SwiftArrayStorage*)
    let src_raw = rd64(f.arg(0));
    let src_untagged = untag_bridge_object(src_raw);
    let empty_ptr = empty_array_storage_ptr() as u64;
    if !valid_ptr(src_untagged) || src_untagged == empty_ptr {
        return;
    }
    let src_count = (rd64(src_untagged + 0x10) as usize).min(1_000_000);
    if src_count == 0 {
        return;
    }
    let (storage, count) =
        ensure_writable_array_storage(f.self_ as *mut u64, src_count, elem_stride);
    if storage.is_null() || storage as usize == empty_array_storage_ptr() as usize {
        return;
    }
    unsafe {
        let src_base = (src_untagged as *const u8).add(0x20);
        let dst_base = storage.add(0x20 + count * elem_stride);
        std::ptr::copy_nonoverlapping(src_base, dst_base, src_count * elem_stride);
        *(storage.add(0x10) as *mut usize) = count + src_count;
    }
}

/// `Array<Element>._allocateBufferUninitialized(minimumCapacity:)` &
/// `ContiguousArray<Element>._allocateBufferUninitialized(minimumCapacity:)`
/// `arg(0)` = `minimumCapacity`, `arg(1)` = `Element` metadata -> returns `SwiftArrayStorage*` in `rax`.
extern "C" fn body_array_alloc_buf_uninit(f: &mut SwiftFrame) {
    let min_cap = (f.arg(0) as usize).min(16_000_000);
    if min_cap == 0 {
        f.ret1(empty_array_storage_ptr() as u64);
        return;
    }
    let elem_meta = resolve_array_elem_meta(f.arg(1));
    let elem_stride = if valid_ptr(elem_meta as u64) {
        metadata_stride(elem_meta).clamp(1, 1 << 20)
    } else {
        1
    };
    let total = 32 + min_cap * elem_stride;
    let obj = swift_allocObject(array_storage_class_meta(), total, 15);
    if obj.is_null() {
        f.ret1(empty_array_storage_ptr() as u64);
        return;
    }
    unsafe {
        let base = obj as *mut u8;
        std::ptr::write_bytes(base.add(0x10), 0, total - 0x10);
        *(base.add(0x10) as *mut usize) = 0; // count = 0 (caller writes count)
        *(base.add(0x18) as *mut usize) = min_cap << 1; // cap_and_flags
    }
    f.ret1(obj as u64);
}

/// `Array<Element>._allocateUninitialized(_ count: Int) -> (Array<Element>, UnsafeMutablePointer<Element>)`
/// & `ContiguousArray<Element>._allocateUninitialized(_ count: Int)`
/// `arg(0)` = `count`, `arg(1)` = `Element` metadata -> returns `(storage_ptr, storage_ptr + 0x20)` in `(rax, rdx)`.
extern "C" fn body_array_alloc_uninit(f: &mut SwiftFrame) {
    let count = (f.arg(0) as usize).min(16_000_000);
    if count == 0 {
        let empty = empty_array_storage_ptr() as u64;
        f.ret2(empty, empty + 0x20);
        return;
    }
    let elem_meta = resolve_array_elem_meta(f.arg(1));
    let elem_stride = if valid_ptr(elem_meta as u64) {
        metadata_stride(elem_meta).clamp(1, 1 << 20)
    } else {
        1
    };
    let total = 32 + count * elem_stride;
    let obj = swift_allocObject(array_storage_class_meta(), total, 15);
    if obj.is_null() {
        let empty = empty_array_storage_ptr() as u64;
        f.ret2(empty, empty + 0x20);
        return;
    }
    unsafe {
        let base = obj as *mut u8;
        std::ptr::write_bytes(base.add(0x10), 0, total - 0x10);
        *(base.add(0x10) as *mut usize) = count;
        *(base.add(0x18) as *mut usize) = count << 1;
    }
    let p = obj as u64;
    f.ret2(p, p + 0x20);
}

/// `static Array._adoptStorage(_ storage: __owned _ContiguousArrayStorage<Element>, count: Int)
///   -> ([Element], UnsafeMutablePointer<Element>)`
/// Sets `storage.count = count`, `storage.capacityAndFlags = count << 1`, and returns
/// `(storage, storage + align_up(0x20, Element.alignment))`.
extern "C" fn body_array_adopt_storage(f: &mut SwiftFrame) {
    let storage = f.arg(0);
    let count = f.arg(1) as usize;
    if !valid_ptr(storage) {
        let empty = empty_array_storage_ptr() as u64;
        f.ret2(empty, empty + 0x20);
        return;
    }
    unsafe {
        let base = storage as *mut u8;
        *(base.add(0x10) as *mut usize) = count;
        *(base.add(0x18) as *mut usize) = count << 1;
    }
    let elem = {
        let (e, _) = extract_storage_type_args(0, storage, true);
        if !e.is_null() { e } else { resolve_array_elem_meta(f.arg(2)) }
    };
    let align_mask = if valid_ptr(elem as u64) {
        crate::rt::align_mask_of(elem as u64)
    } else {
        7
    };
    let elem_off = (0x20usize + align_mask) & !align_mask;
    f.ret2(storage, storage + elem_off as u64);
}

/// `Array<Element>.reserveCapacity(_ minimumCapacity: Int)` (`_$sSa15reserveCapacityyySiF`)
extern "C" fn body_array_reserve_capacity(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) {
        return;
    }
    let min_cap = (f.arg(0) as usize).min(16_000_000);
    if min_cap == 0 {
        return;
    }
    let elem_meta = resolve_array_elem_meta(f.arg(1));
    let elem_stride = if valid_ptr(elem_meta as u64) {
        metadata_stride(elem_meta).clamp(1, 1 << 20)
    } else {
        8
    };
    reserve(f.self_ as *mut u64, min_cap, elem_stride);
}
/// The same specialized for `AnyObject`: no type is passed.
extern "C" fn body_array_reserve_capacity_object(f: &mut SwiftFrame) {
    reserve(f.self_ as *mut u64, f.arg(0) as usize, 8);
}
crate::swift_entry!(obuntu_aot_arr_reserve_cap_object, body_array_reserve_capacity_object);

fn reserve(slot: *mut u64, min_cap: usize, elem_stride: usize) {
    let old_raw = unsafe { *slot };
    let empty_ptr = empty_array_storage_ptr() as u64;
    let untagged = untag_bridge_object(old_raw);
    let old_count = if valid_ptr(untagged) && untagged != empty_ptr && !is_objc_instance(untagged as *const c_void) {
        (rd64(untagged + 0x10) as usize).min(16_000_000)
    } else {
        0
    };
    let needed_extra = min_cap.saturating_sub(old_count);
    let _ = ensure_writable_array_storage(slot, needed_extra, elem_stride);
}

/// `Array<Element>._makeUniqueAndReserveCapacityIfNotUnique()`
/// (`_$sSa034_makeUniqueAndReserveCapacityIfNotB0yyF` and `*Ts5` specializations).
extern "C" fn body_array_make_unique<const ELEM_SIZE: usize>(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) {
        return;
    }
    let elem_stride = if ELEM_SIZE != 0 {
        ELEM_SIZE
    } else {
        let m = resolve_array_elem_meta(f.arg(0));
        if valid_ptr(m as u64) {
            metadata_stride(m).clamp(1, 1 << 20)
        } else {
            8
        }
    };
    let _ = ensure_writable_array_storage(f.self_ as *mut u64, 1, elem_stride);
}

/// `Array<Element>._reserveCapacityAssumingUniqueBuffer(oldCount: Int)`
/// (`_$sSa036_reserveCapacityAssumingUniqueBuffer8oldCountyySi_tF` and `*Ts5` specializations).
extern "C" fn body_array_reserve_assuming_unique<const ELEM_SIZE: usize>(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) {
        return;
    }
    let old_count = (f.arg(0) as usize).min(16_000_000);
    let elem_stride = if ELEM_SIZE != 0 {
        ELEM_SIZE
    } else {
        let m = resolve_array_elem_meta(f.arg(1));
        if valid_ptr(m as u64) {
            metadata_stride(m).clamp(1, 1 << 20)
        } else {
            8
        }
    };
    let slot = f.self_ as *mut u64;
    let old_raw = unsafe { *slot };
    let empty_ptr = empty_array_storage_ptr() as u64;
    let untagged = untag_bridge_object(old_raw);
    let is_cocoa = (old_raw & BRIDGE_OBJC_MASK) != 0
        || (valid_ptr(untagged) && is_objc_instance(untagged as *const c_void));
    if !is_cocoa && valid_ptr(untagged) && untagged != empty_ptr {
        let cap = (rd64(untagged + 0x18) >> 1) as usize;
        if old_count.saturating_add(1) <= cap {
            return;
        }
    }
    let new_obj = create_new_array_storage(old_raw, old_count.saturating_add(1), true, elem_stride);
    unsafe {
        *slot = new_obj as u64;
    }
}

/// `Array<Element>._appendElementAssumeUniqueAndCapacity(_ oldCount: Int, newElement: __owned Element)`
/// (`_$sSa37_appendElementAssumeUniqueAndCapacity_03newB0ySi_xntF` and `*Ts5` specializations).
extern "C" fn body_array_append_assume_unique<const ELEM_SIZE: usize>(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) {
        return;
    }
    let old_count = (f.arg(0) as usize).min(16_000_000);
    let (elem_size, elem_stride) = if ELEM_SIZE != 0 {
        (ELEM_SIZE, ELEM_SIZE)
    } else {
        let m = resolve_array_elem_meta(f.arg(2));
        if valid_ptr(m as u64) {
            (
                metadata_size(m).clamp(1, 1 << 20),
                metadata_stride(m).clamp(1, 1 << 20),
            )
        } else {
            (8, 8)
        }
    };
    let slot = f.self_ as *mut u64;
    let old_raw = unsafe { *slot };
    let empty_ptr = empty_array_storage_ptr() as u64;
    let untagged = untag_bridge_object(old_raw);
    let is_cocoa = (old_raw & BRIDGE_OBJC_MASK) != 0
        || (valid_ptr(untagged) && is_objc_instance(untagged as *const c_void));
    let storage = if !is_cocoa
        && valid_ptr(untagged)
        && untagged != empty_ptr
        && ((rd64(untagged + 0x18) >> 1) as usize) > old_count
    {
        untagged as *mut u8
    } else {
        let new_obj = create_new_array_storage(old_raw, old_count.saturating_add(1), true, elem_stride);
        unsafe {
            *slot = new_obj as u64;
        }
        new_obj as *mut u8
    };
    if storage.is_null() || storage as usize == empty_array_storage_ptr() as usize {
        return;
    }
    unsafe {
        let dst = storage.add(0x20 + old_count * elem_stride);
        match ELEM_SIZE {
            1 => *dst = f.arg(1) as u8,
            8 => *(dst as *mut u64) = f.arg(1),
            16 => {
                *(dst as *mut u64) = f.arg(1);
                *((dst as *mut u64).add(1)) = f.arg(2);
            }
            _ => {
                let src = f.arg(1) as *const u8;
                if valid_ptr(src as u64) {
                    std::ptr::copy_nonoverlapping(src, dst, elem_size);
                } else {
                    std::ptr::write_bytes(dst, 0, elem_size);
                }
            }
        }
        *(storage.add(0x10) as *mut usize) = old_count + 1;
    }
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_make_unique_gen, body_array_make_unique::<0>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_make_unique_u8, body_array_make_unique::<1>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_make_unique_8, body_array_make_unique::<8>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_make_unique_16, body_array_make_unique::<16>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_res_uniq_gen, body_array_reserve_assuming_unique::<0>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_res_uniq_u8, body_array_reserve_assuming_unique::<1>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_res_uniq_8, body_array_reserve_assuming_unique::<8>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_res_uniq_16, body_array_reserve_assuming_unique::<16>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_app_uniq_gen, body_array_append_assume_unique::<0>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_app_uniq_u8, body_array_append_assume_unique::<1>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_app_uniq_8, body_array_append_assume_unique::<8>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_app_uniq_16, body_array_append_assume_unique::<16>);

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_mb_create, body_managed_buffer_create);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_mb_header_addr, body_managed_buffer_header_addr);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_mb_elem_addr, body_managed_buffer_elem_addr);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_mb_capacity, body_managed_buffer_capacity);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_mb_deinit, body_managed_buffer_deinit);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_mbp_init, body_managed_buffer_ptr_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_mbp_header_addr, body_managed_buffer_ptr_header_addr);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_mbp_elem_addr, body_managed_buffer_ptr_elem_addr);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_mbp_is_unique, body_managed_buffer_ptr_is_unique);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_append, body_array_append);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_append_contents, body_array_append_contents_of);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_alloc_buf_uninit, body_array_alloc_buf_uninit);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_alloc_uninit, body_array_alloc_uninit);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_adopt_storage, body_array_adopt_storage);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_reserve_cap, body_array_reserve_capacity);

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dict_storage_alloc, body_dict_storage_alloc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dict_storage_resize, body_dict_storage_resize);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dict_storage_copy, body_dict_storage_copy);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dict_storage_convert, body_dict_storage_convert);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_set_storage_alloc, body_set_storage_alloc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_set_storage_resize, body_set_storage_resize);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_set_storage_copy, body_set_storage_copy);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_set_storage_convert, body_set_storage_convert);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ndict_cap, body_native_dict_cap);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_nset_cap, body_native_set_cap);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ndict_empty, body_native_dict_empty);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ndict_from_raw, body_native_dict_from_raw);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_native_keys, body_native_keys);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_native_values, body_native_values);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_native_dict_remove_all, body_native_remove_all::<false>);
crate::swift_entry!(obuntu_aot_native_set_remove_all, body_native_remove_all::<true>);

pub fn register_collection_storage_symbols(syms: &mut HashMap<&'static str, usize>) {
    let ct = collection_types();

    // Metadata & descriptors (*Ma, *Mn, *N)
    syms.insert("_$ss18_DictionaryStorageCMa", ma_dict_storage as *const () as usize);
    syms.insert("_$ss18_DictionaryStorageCMn", ct.t_dict_storage.desc as usize);
    syms.insert("_$ss18_DictionaryStorageCN", ct.t_dict_storage.meta as usize);
    syms.insert("_$ss11_SetStorageCMa", ma_set_storage as *const () as usize);
    syms.insert("_$ss11_SetStorageCMn", ct.t_set_storage.desc as usize);
    syms.insert("_$ss11_SetStorageCN", ct.t_set_storage.meta as usize);
    syms.insert("_$ss22__RawDictionaryStorageCMa", ma_raw_dict_storage as *const () as usize);
    syms.insert("_$ss22__RawDictionaryStorageCMn", ct.t_raw_dict_storage.desc as usize);
    syms.insert("_$ss22__RawDictionaryStorageCN", ct.t_raw_dict_storage.meta as usize);
    syms.insert("_$ss15__RawSetStorageCMa", ma_raw_set_storage as *const () as usize);
    syms.insert("_$ss15__RawSetStorageCMn", ct.t_raw_set_storage.desc as usize);
    syms.insert("_$ss15__RawSetStorageCN", ct.t_raw_set_storage.meta as usize);
    syms.insert("_$ss17_NativeDictionaryVMa", ma_native_dict as *const () as usize);
    syms.insert("_$ss17_NativeDictionaryVMn", ct.t_native_dict.desc as usize);
    syms.insert("_$ss17_NativeDictionaryVN", ct.t_native_dict.meta as usize);
    syms.insert("_$ss10_NativeSetVMa", ma_native_set as *const () as usize);
    syms.insert("_$ss10_NativeSetVMn", ct.t_native_set.desc as usize);
    syms.insert("_$ss10_NativeSetVN", ct.t_native_set.meta as usize);
    syms.insert("_$ss13ManagedBufferCMa", ma_managed_buffer as *const () as usize);
    syms.insert("_$ss13ManagedBufferCMn", ct.t_managed_buffer.desc as usize);
    syms.insert("_$ss13ManagedBufferCN", ct.t_managed_buffer.meta as usize);
    static MB_CLASS_BASE_OFFSET: usize = 0x50;
    syms.insert("_$ss13ManagedBufferCMo", &MB_CLASS_BASE_OFFSET as *const usize as usize);
    syms.insert("_$ss20ManagedBufferPointerVMa", ma_managed_buffer_ptr as *const () as usize);
    syms.insert("_$ss20ManagedBufferPointerVMn", ct.t_managed_buffer_ptr.desc as usize);
    syms.insert("_$ss20ManagedBufferPointerVN", ct.t_managed_buffer_ptr.meta as usize);
    syms.insert("_$ss23_ContiguousArrayStorageCMa", ma_contiguous_array_storage as *const () as usize);
    syms.insert("_$ss23_ContiguousArrayStorageCMn", ct.t_contiguous_array_storage.desc as usize);
    syms.insert("_$ss23_ContiguousArrayStorageCN", ct.t_contiguous_array_storage.meta as usize);
    syms.insert("_$ss28__ContiguousArrayStorageBaseCMa", ma_contiguous_array_storage_base as *const () as usize);
    syms.insert("_$ss28__ContiguousArrayStorageBaseCMn", ct.t_contiguous_array_storage_base.desc as usize);
    syms.insert("_$ss28__ContiguousArrayStorageBaseCN", ct.t_contiguous_array_storage_base.meta as usize);
    syms.insert(
        "_$ss28__ContiguousArrayStorageBaseC17staticElementTypeypXpvgTj",
        crate::swift_entry_addr!(obuntu_aot_arr_storage_static_elem),
    );

    #[cfg(target_arch = "x86_64")]
    let entries: &[(&'static str, usize)] = &[
        // _DictionaryStorage
        ("_$ss18_DictionaryStorageC8allocate8capacityAByxq_GSi_tFZ", crate::swift_entry_addr!(obuntu_aot_dict_storage_alloc)),
        ("_$ss18_DictionaryStorageC6resize8original8capacity4moveAByxq_Gs05__RawaB0C_SiSbtFZ", crate::swift_entry_addr!(obuntu_aot_dict_storage_resize)),
        ("_$ss18_DictionaryStorageC6resize15originalStorage8capacity4moveAByxq_GAF_SiSbtFZ", crate::swift_entry_addr!(obuntu_aot_dict_storage_resize)),
        ("_$ss18_DictionaryStorageC4copy8originalAByxq_Gs05__RawaB0C_tFZ", crate::swift_entry_addr!(obuntu_aot_dict_storage_copy)),
        ("_$ss18_DictionaryStorageC7convert_8capacityAByxq_Gs07__CocoaA0V_SitFZ", crate::swift_entry_addr!(obuntu_aot_dict_storage_convert)),
        // _SetStorage
        ("_$ss11_SetStorageC8allocate8capacityAByxGSi_tFZ", crate::swift_entry_addr!(obuntu_aot_set_storage_alloc)),
        ("_$ss11_SetStorageC6resize8original8capacity4moveAByxGs05__RawaB0C_SiSbtFZ", crate::swift_entry_addr!(obuntu_aot_set_storage_resize)),
        ("_$ss11_SetStorageC4copy8originalAByxGs05__RawaB0C_tFZ", crate::swift_entry_addr!(obuntu_aot_set_storage_copy)),
        ("_$ss11_SetStorageC7convert_8capacityAByxGs07__CocoaA0V_SitFZ", crate::swift_entry_addr!(obuntu_aot_set_storage_convert)),
        // _NativeDictionary / _NativeSet / minimumCapacity
        ("_$sSD15minimumCapacitySDyxq_GSi_tcfC", crate::swift_entry_addr!(obuntu_aot_ndict_cap)),
        ("_$sSh15minimumCapacityShyxGSi_tcfC", crate::swift_entry_addr!(obuntu_aot_nset_cap)),
        ("_$ss17_NativeDictionaryV8capacityAByxq_GSi_tcfC", crate::swift_entry_addr!(obuntu_aot_ndict_cap)),
        ("_$ss10_NativeSetV8capacityAByxGSi_tcfC", crate::swift_entry_addr!(obuntu_aot_nset_cap)),
        ("_$ss17_NativeDictionaryVAByxq_GycfC", crate::swift_entry_addr!(obuntu_aot_ndict_empty)),
        ("_$ss17_NativeDictionaryVyAByxq_Gs05__RawB7StorageCncfC", crate::swift_entry_addr!(obuntu_aot_ndict_from_raw)),
        ("_$ss17_NativeDictionaryV5_keysSpyxGvg", crate::swift_entry_addr!(obuntu_aot_native_keys)),
        ("_$ss10_NativeSetV9_elementsSpyxGvg", crate::swift_entry_addr!(obuntu_aot_native_keys)),
        ("_$ss17_NativeDictionaryV7_valuesSpyq_Gvg", crate::swift_entry_addr!(obuntu_aot_native_values)),
        ("_$ss17_NativeDictionaryV9removeAll8isUniqueySb_tF", crate::swift_entry_addr!(obuntu_aot_native_dict_remove_all)),
        ("_$ss10_NativeSetV9removeAll8isUniqueySb_tF", crate::swift_entry_addr!(obuntu_aot_native_set_remove_all)),
        // Array._createNewBuffer, _makeUniqueAndReserveCapacityIfNotUnique, _ArrayBuffer, _CocoaArrayWrapper
        ("_$sSa16_createNewBuffer14bufferIsUnique15minimumCapacity13growForAppendySb_SiSbtFyXl_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_create_new_anyobj)),
        ("_$sSa16_createNewBuffer14bufferIsUnique15minimumCapacity13growForAppendySb_SiSbtFSS_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_create_new_str)),
        ("_$sSa16_createNewBuffer14bufferIsUnique15minimumCapacity13growForAppendySb_SiSbtF", crate::swift_entry_addr!(obuntu_aot_arr_create_new_gen)),
        ("_$sSa034_makeUniqueAndReserveCapacityIfNotB0yyF", crate::swift_entry_addr!(obuntu_aot_arr_make_unique_gen)),
        ("_$sSa034_makeUniqueAndReserveCapacityIfNotB0yyFyXl_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_make_unique_8)),
        ("_$sSa034_makeUniqueAndReserveCapacityIfNotB0yyFSi_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_make_unique_8)),
        ("_$sSa034_makeUniqueAndReserveCapacityIfNotB0yyFSS_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_make_unique_16)),
        ("_$sSa034_makeUniqueAndReserveCapacityIfNotB0yyFs5UInt8V_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_make_unique_u8)),
        ("_$sSa036_reserveCapacityAssumingUniqueBuffer8oldCountyySi_tF", crate::swift_entry_addr!(obuntu_aot_arr_res_uniq_gen)),
        ("_$sSa036_reserveCapacityAssumingUniqueBuffer8oldCountyySi_tFyXl_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_res_uniq_8)),
        ("_$sSa036_reserveCapacityAssumingUniqueBuffer8oldCountyySi_tFSi_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_res_uniq_8)),
        ("_$sSa036_reserveCapacityAssumingUniqueBuffer8oldCountyySi_tFSS_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_res_uniq_16)),
        ("_$sSa036_reserveCapacityAssumingUniqueBuffer8oldCountyySi_tFs5UInt8V_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_res_uniq_u8)),
        ("_$sSa37_appendElementAssumeUniqueAndCapacity_03newB0ySi_xntF", crate::swift_entry_addr!(obuntu_aot_arr_app_uniq_gen)),
        ("_$sSa37_appendElementAssumeUniqueAndCapacity_03newB0ySi_xntFyXl_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_app_uniq_8)),
        ("_$sSa37_appendElementAssumeUniqueAndCapacity_03newB0ySi_xntFSi_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_app_uniq_8)),
        ("_$sSa37_appendElementAssumeUniqueAndCapacity_03newB0ySi_xntFSS_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_app_uniq_16)),
        ("_$sSa37_appendElementAssumeUniqueAndCapacity_03newB0ySi_xntFs5UInt8V_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_app_uniq_u8)),
        ("_$ss12_ArrayBufferV20_consumeAndCreateNew14bufferIsUnique15minimumCapacity13growForAppendAByxGSb_SiSbtFyXl_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_buf_consume_new)),
        ("_$ss22_ContiguousArrayBufferV20_consumeAndCreateNew14bufferIsUnique15minimumCapacity13growForAppendAByxGSb_SiSbtFyXl_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_buf_consume_new)),
        ("_$ss12_ArrayBufferV19_getElementSlowPathyyXlSiFyXl_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_buf_get_slow)),
        ("_$ss12_ArrayBufferV18_typeCheckSlowPathyySiF", crate::swift_entry_addr!(obuntu_aot_arr_buf_type_check)),
        ("_$ss12_ArrayBufferV13_copyContents12initializings16IndexingIteratorVyAByxGG_SitSryxG_tFyXl_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_buf_copy_contents)),
        ("_$ss18_CocoaArrayWrapperV8endIndexSivg", crate::swift_entry_addr!(obuntu_aot_cocoa_arr_end)),
        ("_$ss18_CocoaArrayWrapperV10startIndexSivg", crate::swift_entry_addr!(obuntu_aot_cocoa_arr_start)),
        ("_$ss18_CocoaArrayWrapperV9subscriptyXlSicig", crate::swift_entry_addr!(obuntu_aot_cocoa_arr_sub)),
        ("_$ss18_CocoaArrayWrapperV11_copyBuffer4intoySv_tF", crate::swift_entry_addr!(obuntu_aot_cocoa_arr_copy_buf)),
        ("_$ss18_CocoaArrayWrapperVys12_SliceBufferVyyXlGSnySiGcig", crate::swift_entry_addr!(obuntu_aot_cocoa_arr_slice)),
        // Array.append(_:), reserveCapacity, and _allocateUninitialized / _allocateBufferUninitialized
        ("_$sSa6appendyyxnF", crate::swift_entry_addr!(obuntu_aot_arr_append)),
        ("_$sSa6append10contentsOfyqd__n_t7ElementQyd__RszSTRd__lF", crate::swift_entry_addr!(obuntu_aot_arr_append_contents)),
        ("_$ss15ContiguousArrayV6appendyyxnF", crate::swift_entry_addr!(obuntu_aot_arr_append)),
        ("_$ss15ContiguousArrayV6append10contentsOfyqd__n_t7ElementQyd__RszSTRd__lF", crate::swift_entry_addr!(obuntu_aot_arr_append_contents)),
        ("_$sSa15reserveCapacityyySiF", crate::swift_entry_addr!(obuntu_aot_arr_reserve_cap)),
        ("_$sSa28_allocateBufferUninitialized15minimumCapacitys06_ArrayB0VyxGSi_tFZ", crate::swift_entry_addr!(obuntu_aot_arr_alloc_buf_uninit)),
        ("_$ss15ContiguousArrayV28_allocateBufferUninitialized15minimumCapacitys01_abD0VyxGSi_tFZ", crate::swift_entry_addr!(obuntu_aot_arr_alloc_buf_uninit)),
        ("_$sSa22_allocateUninitializedySayxG_SpyxGtSiFZ", crate::swift_entry_addr!(obuntu_aot_arr_alloc_uninit)),
        ("_$sSa13_adoptStorage_5countSayxG_SpyxGts016_ContiguousArrayB0CyxGn_SitFZ", crate::swift_entry_addr!(obuntu_aot_arr_adopt_storage)),
        ("_$ss15ContiguousArrayV13_adoptStorage_5countAByxG_SpyxGts01_aB7StorageCyxGn_SitFZ", crate::swift_entry_addr!(obuntu_aot_arr_adopt_storage)),
        // A native array's storage and layout are the same for both types.
        ("_$ss15ContiguousArrayV034_makeUniqueAndReserveCapacityIfNotD0yyFyXl_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_make_unique_8)),
        ("_$ss15ContiguousArrayV36_reserveCapacityAssumingUniqueBuffer8oldCountySi_tFyXl_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_res_uniq_8)),
        ("_$ss15ContiguousArrayV37_appendElementAssumeUniqueAndCapacity_03newD0ySi_xntFyXl_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_app_uniq_8)),
        ("_$ss15ContiguousArrayV12_endMutationyyFyXl_Ts5", crate::stdlib::swift_array_end_mutation as *const () as usize),
        ("_$ss15ContiguousArrayV15reserveCapacityyySiFyXl_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_reserve_cap_object)),
        ("_$sSa15reserveCapacityyySiFyXl_Ts5", crate::swift_entry_addr!(obuntu_aot_arr_reserve_cap_object)),
        ("_$ss15ContiguousArrayV22_allocateUninitializedyAByxG_SpyxGtSiFZ", crate::swift_entry_addr!(obuntu_aot_arr_alloc_uninit)),
        // ManagedBuffer<Header, Element> & ManagedBufferPointer<Header, Element>
        ("_$ss13ManagedBufferC6create15minimumCapacity16makingHeaderWithAByxq_GSi_xAFKXEtKFZ", crate::swift_entry_addr!(obuntu_aot_mb_create)),
        ("_$ss13ManagedBufferC13headerAddressSpyxGvg", crate::swift_entry_addr!(obuntu_aot_mb_header_addr)),
        ("_$ss13ManagedBufferC19firstElementAddressSpyq_Gvg", crate::swift_entry_addr!(obuntu_aot_mb_elem_addr)),
        ("_$ss13ManagedBufferC8capacitySivg", crate::swift_entry_addr!(obuntu_aot_mb_capacity)),
        ("_$ss13ManagedBufferCfd", crate::swift_entry_addr!(obuntu_aot_mb_deinit)),
        ("_$ss20ManagedBufferPointerV06unsafeB6ObjectAByxq_GyXl_tcfC", crate::swift_entry_addr!(obuntu_aot_mbp_init)),
        ("_$ss20ManagedBufferPointerV07_headerC0SpyxGvg", crate::swift_entry_addr!(obuntu_aot_mbp_header_addr)),
        ("_$ss20ManagedBufferPointerV08_elementC0Spyq_Gvg", crate::swift_entry_addr!(obuntu_aot_mbp_elem_addr)),
        ("_$ss20ManagedBufferPointerV17isUniqueReferenceSbyF", crate::swift_entry_addr!(obuntu_aot_mbp_is_unique)),
    ];

    #[cfg(not(target_arch = "x86_64"))]
    let entries: &[(&'static str, usize)] = &[];

    for &(k, v) in entries {
        syms.insert(k, v);
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use crate::heap::swift_release;
    use crate::swiftcc::call_swift_thunk;
    use obuntu_abi_foundation::collections::nsarray_from_vec;
    use obuntu_abi_foundation::init_foundation_classes;
    use obuntu_abi_foundation::strings::nsstring_from_str;

    #[test]
    fn array_create_new_buffer_and_cocoa_array_wrapper_work() {
        let mut syms = HashMap::new();
        register_collection_storage_symbols(&mut syms);

        for required in [
            "_$sSa16_createNewBuffer14bufferIsUnique15minimumCapacity13growForAppendySb_SiSbtFyXl_Ts5",
            "_$sSa16_createNewBuffer14bufferIsUnique15minimumCapacity13growForAppendySb_SiSbtFSS_Ts5",
            "_$sSa16_createNewBuffer14bufferIsUnique15minimumCapacity13growForAppendySb_SiSbtF",
            "_$ss12_ArrayBufferV20_consumeAndCreateNew14bufferIsUnique15minimumCapacity13growForAppendAByxGSb_SiSbtFyXl_Ts5",
            "_$ss22_ContiguousArrayBufferV20_consumeAndCreateNew14bufferIsUnique15minimumCapacity13growForAppendAByxGSb_SiSbtFyXl_Ts5",
            "_$ss12_ArrayBufferV19_getElementSlowPathyyXlSiFyXl_Ts5",
            "_$ss18_CocoaArrayWrapperV8endIndexSivg",
            "_$ss18_CocoaArrayWrapperV10startIndexSivg",
            "_$ss18_CocoaArrayWrapperV9subscriptyXlSicig",
            "_$ss18_CocoaArrayWrapperV11_copyBuffer4intoySv_tF",
        ] {
            assert!(syms.contains_key(required), "missing array buffer symbol: {required}");
            assert_ne!(syms[required], 0);
        }

        // 1. Grow empty Swift Array<AnyObject> into writable native SwiftArrayStorage
        let mut arr_slot: u64 = empty_array_storage_ptr() as u64;
        call_swift_thunk(
            syms["_$sSa16_createNewBuffer14bufferIsUnique15minimumCapacity13growForAppendySb_SiSbtFyXl_Ts5"] as u64,
            &mut arr_slot as *mut u64 as u64,
            0,
            0, // bufferIsUnique = false
            6, // minimumCapacity = 6
            1, // growForAppend = true
            0,
        );
        assert_ne!(arr_slot, empty_array_storage_ptr() as u64);
        assert_eq!(rd64(arr_slot + 0x10), 0); // count == 0
        assert!((rd64(arr_slot + 0x18) >> 1) >= 6); // capacity >= 6 (cap_and_flags = cap << 1)
        swift_release(arr_slot as *mut SwiftHeapObject);

        // 2. Grow bridged ObjC NSArray (with Swift bridge bit 0x4000_0000_0000_0000 set!)
        init_foundation_classes();
        let s0 = nsstring_from_str("first");
        let s1 = nsstring_from_str("second");
        let s2 = nsstring_from_str("third");
        let ns_arr = nsarray_from_vec(vec![s0, s1, s2]);
        let tagged_cocoa = (ns_arr as u64) | 0x4000_0000_0000_0000;

        // Verify _CocoaArrayWrapper.endIndex returns 3 (both raw and tagged)
        let (cnt_raw, _, _) = call_swift_thunk(
            syms["_$ss18_CocoaArrayWrapperV8endIndexSivg"] as u64,
            0,
            0,
            ns_arr as u64,
            0,
            0,
            0,
        );
        let (cnt_tagged, _, _) = call_swift_thunk(
            syms["_$ss18_CocoaArrayWrapperV8endIndexSivg"] as u64,
            0,
            0,
            tagged_cocoa,
            0,
            0,
            0,
        );
        assert_eq!(cnt_raw, 3);
        assert_eq!(cnt_tagged, 3);

        // Verify _CocoaArrayWrapper subscript[1] == s1
        let (elem1, _, _) = call_swift_thunk(
            syms["_$ss18_CocoaArrayWrapperV9subscriptyXlSicig"] as u64,
            0,
            0,
            1,
            ns_arr as u64,
            0,
            0,
        );
        assert_eq!(elem1, s1 as u64);

        // Migrate bridged NSArray into writable native SwiftArrayStorage via _createNewBuffer
        let mut bridged_slot: u64 = tagged_cocoa;
        call_swift_thunk(
            syms["_$sSa16_createNewBuffer14bufferIsUnique15minimumCapacity13growForAppendySb_SiSbtFyXl_Ts5"] as u64,
            &mut bridged_slot as *mut u64 as u64,
            0,
            0,
            4,
            1,
            0,
        );
        assert_eq!(bridged_slot & 0x4000_0000_0000_0000, 0, "must be native storage");
        assert_eq!(rd64(bridged_slot + 0x10), 3);
        assert!((rd64(bridged_slot + 0x18) >> 1) >= 6); // doubled 3*2 = 6
        assert_eq!(rd64(bridged_slot + 0x20), s0 as u64);
        assert_eq!(rd64(bridged_slot + 0x28), s1 as u64);
        assert_eq!(rd64(bridged_slot + 0x30), s2 as u64);
        swift_release(bridged_slot as *mut SwiftHeapObject);
    }

    #[test]
    fn dictionary_storage_preserves_large_struct_key_and_value_strides() {
        use crate::heap::{swift_bridgeObjectRelease, swift_bridgeObjectRetain};
        use crate::metadata::{
            alloc_type_metadata, swift_getTypeByMangledNameInContext, KIND_STRUCT,
        };

        // Allocate real 40-byte Key (FactoryKey) and 88-byte Value (FactoryOptions) struct metadata
        // inside one contiguous heap block so relative offsets fit in i32.
        let key_meta = alloc_type_metadata(KIND_STRUCT, 40, 8, std::ptr::null(), 0, 0);
        let val_meta = alloc_type_metadata(KIND_STRUCT, 88, 8, std::ptr::null(), 0, 0);

        // Place an ARM64 `adrp x0, #page; add x0, x0, #imm12; mov x1, #0; ret` stub on the heap
        // pointing at `key_meta`, and a second ARM64 stub pointing at `val_meta`, plus descriptors
        // and the 17-byte symbolic mangled name `\x02<dict>y\x02<key>\x02<val>G` right next to them.
        #[repr(C, align(4096))]
        struct MockImage {
            key_accessor: [u32; 4],
            val_accessor: [u32; 4],
            key_desc: [u32; 8],
            val_desc: [u32; 8],
            got: [usize; 3],
            mangled: [u8; 24],
        }
        let img = Box::into_raw(Box::new(MockImage {
            key_accessor: [0; 4],
            val_accessor: [0; 4],
            key_desc: [0; 8],
            val_desc: [0; 8],
            got: [0; 3],
            mangled: [0; 24],
        }));

        crate::metadata::mark_arm64_code_for_test(img as usize, 32);
        let encode_arm64_adrp_add = |fn_addr: usize, target: usize| -> [u32; 4] {
            let fn_page = (fn_addr & !0xfff) as isize;
            let tgt_page = (target & !0xfff) as isize;
            let page_delta = (tgt_page - fn_page) >> 12;
            let imm21 = (page_delta as u64) & 0x1f_ffff;
            let immlo = ((imm21 & 0x3) as u32) << 29;
            let immhi = (((imm21 >> 2) & 0x7_ffff) as u32) << 5;
            let adrp = 0x9000_0000 | immlo | immhi;
            let imm12 = ((target & 0xfff) as u32) << 10;
            let add = 0x9100_0000 | imm12;
            [adrp, add, 0xd280_0001, 0xd65f_03c0]
        };

        unsafe {
            let key_acc_addr = (*img).key_accessor.as_ptr() as usize;
            let val_acc_addr = (*img).val_accessor.as_ptr() as usize;
            (*img).key_accessor = encode_arm64_adrp_add(key_acc_addr, key_meta as usize);
            (*img).val_accessor = encode_arm64_adrp_add(val_acc_addr, val_meta as usize);

            // Struct context descriptors (flags = 0x51: kind=17 Struct, is_generic=0)
            let kd_addr = (*img).key_desc.as_ptr() as usize;
            (*img).key_desc[0] = 0x51;
            (*img).key_desc[3] = (key_acc_addr as isize - (kd_addr + 12) as isize) as i32 as u32;

            let vd_addr = (*img).val_desc.as_ptr() as usize;
            (*img).val_desc[0] = 0x51;
            (*img).val_desc[3] = (val_acc_addr as isize - (vd_addr + 12) as isize) as i32 as u32;

            (*img).got[0] = collection_types().t_dict_storage.desc as usize;
            (*img).got[1] = kd_addr;
            (*img).got[2] = vd_addr;

            let img_ref = &mut *img;
            let m_addr = img_ref.mangled.as_ptr() as usize;
            let got_addr = img_ref.got.as_ptr() as usize;
            let r0 = (got_addr as isize - (m_addr + 1) as isize) as i32;
            let r1 = ((got_addr + 8) as isize - (m_addr + 7) as isize) as i32;
            let r2 = ((got_addr + 16) as isize - (m_addr + 12) as isize) as i32;

            img_ref.mangled[0] = 0x02;
            img_ref.mangled[1..5].copy_from_slice(&r0.to_le_bytes());
            img_ref.mangled[5] = b'y';
            img_ref.mangled[6] = 0x02;
            img_ref.mangled[7..11].copy_from_slice(&r1.to_le_bytes());
            img_ref.mangled[11] = 0x02;
            img_ref.mangled[12..16].copy_from_slice(&r2.to_le_bytes());
            img_ref.mangled[16] = b'G';
        }

        let dict_meta = swift_getTypeByMangledNameInContext(
            unsafe { (*img).mangled.as_ptr() },
            17,
            std::ptr::null(),
            std::ptr::null(),
        );
        assert!(!dict_meta.is_null());

        let (k_ext, v_ext) = extract_storage_type_args(dict_meta as u64, 0, false);
        assert_eq!(k_ext, key_meta, "must extract real 40-byte Key metadata from class metadata +0x50");
        assert_eq!(v_ext, val_meta, "must extract real 88-byte Value metadata from class metadata +0x58");

        // Allocate via resize (capacity 300 -> 512 buckets) and copy: verify exact non-overlapping regions!
        let mut syms = HashMap::new();
        register_collection_storage_symbols(&mut syms);

        let (orig, _, _) = call_swift_thunk(
            syms["_$ss18_DictionaryStorageC6resize8original8capacity4moveAByxq_Gs05__RawaB0C_SiSbtFZ"] as u64,
            dict_meta as u64,
            0,
            empty_dictionary_singleton_ptr() as u64,
            300,
            1,
            0,
        );
        assert_ne!(orig, 0);
        let orig_keys = rd64(orig + 0x30);
        let orig_vals = rd64(orig + 0x38);
        assert!(orig_vals - orig_keys >= 512 * 40, "rawKeys region must fit 512 * 40B keys without colliding into rawValues");

        // Write sentinel values across all 512 keys (40B each) and 512 values (88B each) to verify in-bounds!
        unsafe {
            std::ptr::write_bytes(orig_keys as *mut u8, 0xAA, 512 * 40);
            std::ptr::write_bytes(orig_vals as *mut u8, 0x55, 512 * 88);
            // Verify writing values did NOT clobber keys!
            assert_eq!(*(orig_keys as *const u8), 0xAA);
            assert_eq!(*((orig_keys + 512 * 40 - 1) as *const u8), 0xAA);
        }

        let (copied, _, _) = call_swift_thunk(
            syms["_$ss18_DictionaryStorageC4copy8originalAByxq_Gs05__RawaB0C_tFZ"] as u64,
            dict_meta as u64,
            0,
            orig,
            0,
            0,
            0,
        );
        assert_ne!(copied, 0);
        let copy_keys = rd64(copied + 0x30);
        let copy_vals = rd64(copied + 0x38);
        assert!(copy_vals - copy_keys >= 512 * 40);
        unsafe {
            std::ptr::write_bytes(copy_keys as *mut u8, 0xCC, 512 * 40);
            std::ptr::write_bytes(copy_vals as *mut u8, 0x33, 512 * 88);
        }

        // Verify swift_bridgeObjectRetain / Release safely ignore small/immortal/ASCII tagged bits
        let ascii_small = 0xe500_0000_0000_0000usize as *mut c_void;
        let ascii_junk = 0x6d6f_7250_657a_696cusize as *mut c_void;
        assert_eq!(swift_bridgeObjectRetain(ascii_small), ascii_small);
        assert_eq!(swift_bridgeObjectRetain(ascii_junk), ascii_junk);
        swift_bridgeObjectRelease(ascii_small);
        swift_bridgeObjectRelease(ascii_junk);

        swift_release(orig as *mut SwiftHeapObject);
        swift_release(copied as *mut SwiftHeapObject);
    }

    #[test]
    fn managed_buffer_and_array_append_work() {
        use crate::metadata::{
            alloc_type_metadata, swift_getFunctionTypeMetadata1, swift_int_metadata, KIND_STRUCT,
        };
        use crate::stdlib::ma_array;

        let mut syms = HashMap::new();
        register_collection_storage_symbols(&mut syms);

        for req in [
            "_$ss13ManagedBufferCMa",
            "_$ss13ManagedBufferCMn",
            "_$ss13ManagedBufferCMo",
            "_$ss13ManagedBufferC6create15minimumCapacity16makingHeaderWithAByxq_GSi_xAFKXEtKFZ",
            "_$ss13ManagedBufferC13headerAddressSpyxGvg",
            "_$ss13ManagedBufferC19firstElementAddressSpyq_Gvg",
            "_$ss13ManagedBufferC8capacitySivg",
            "_$ss13ManagedBufferCfd",
            "_$ss20ManagedBufferPointerVMa",
            "_$ss20ManagedBufferPointerVMn",
            "_$ss20ManagedBufferPointerV06unsafeB6ObjectAByxq_GyXl_tcfC",
            "_$ss20ManagedBufferPointerV07_headerC0SpyxGvg",
            "_$ss20ManagedBufferPointerV08_elementC0Spyq_Gvg",
            "_$ss20ManagedBufferPointerV17isUniqueReferenceSbyF",
            "_$sSa6appendyyxnF",
            "_$sSa6append10contentsOfyqd__n_t7ElementQyd__RszSTRd__lF",
        ] {
            assert!(syms.contains_key(req), "missing symbol: {req}");
            assert_ne!(syms[req], 0);
        }

        // 1. OSAllocatedUnfairLock-style ManagedBuffer<State(24B), os_unfair_lock(4B)>
        let state_meta = alloc_type_metadata(KIND_STRUCT, 24, 8, std::ptr::null(), 0, 0);
        let lock_meta = alloc_type_metadata(KIND_STRUCT, 4, 4, std::ptr::null(), 0, 0);
        let mb_meta = ma_managed_buffer(0, state_meta, lock_meta).value;
        assert!(!mb_meta.is_null());

        let (mb_ptr, _, _) = call_swift_thunk(
            syms["_$ss13ManagedBufferC6create15minimumCapacity16makingHeaderWithAByxq_GSi_xAFKXEtKFZ"] as u64,
            mb_meta as u64,
            0,
            1, // minimumCapacity = 1 (one os_unfair_lock)
            0, // no native closure in test
            0,
            0,
        );
        assert_ne!(mb_ptr, 0);

        let (hdr_addr, _, _) = call_swift_thunk(
            syms["_$ss13ManagedBufferC13headerAddressSpyxGvg"] as u64,
            mb_ptr,
            0,
            0,
            0,
            0,
            0,
        );
        let (elem_addr, _, _) = call_swift_thunk(
            syms["_$ss13ManagedBufferC19firstElementAddressSpyq_Gvg"] as u64,
            mb_ptr,
            0,
            0,
            0,
            0,
            0,
        );
        let (cap, _, _) = call_swift_thunk(
            syms["_$ss13ManagedBufferC8capacitySivg"] as u64,
            mb_ptr,
            0,
            0,
            0,
            0,
            0,
        );
        assert_eq!(hdr_addr, mb_ptr + 0x10);
        assert_eq!(elem_addr, mb_ptr + 0x10 + 24);
        assert_eq!(cap, 1);
        // Element (os_unfair_lock) starts zeroed/unlocked and writable without colliding with header
        assert_eq!(rd32(elem_addr), 0);
        unsafe {
            *(hdr_addr as *mut u64) = 0x1122_3344_5566_7788;
            *(elem_addr as *mut u32) = 1;
            assert_eq!(*(hdr_addr as *const u64), 0x1122_3344_5566_7788);
        }

        // ManagedBufferPointer wraps the same buffer and returns identical header/element addresses.
        // Pass a valid decoy pointer in `self_` (r13/x20) to ensure `_headerPointer`/`_elementPointer`
        // read value-type `self` from `arg(0)` rather than `self_`.
        let (mbp, _, _) = call_swift_thunk(
            syms["_$ss20ManagedBufferPointerV06unsafeB6ObjectAByxq_GyXl_tcfC"] as u64,
            0,
            0,
            mb_ptr,
            0,
            0,
            0,
        );
        assert_eq!(mbp, mb_ptr);
        let (mbp_hdr, _, _) = call_swift_thunk(
            syms["_$ss20ManagedBufferPointerV07_headerC0SpyxGvg"] as u64,
            lock_meta as u64,
            0,
            mbp,
            state_meta as u64,
            lock_meta as u64,
            0,
        );
        let (mbp_elem, _, _) = call_swift_thunk(
            syms["_$ss20ManagedBufferPointerV08_elementC0Spyq_Gvg"] as u64,
            lock_meta as u64,
            0,
            mbp,
            state_meta as u64,
            lock_meta as u64,
            0,
        );
        assert_eq!(mbp_hdr, hdr_addr);
        assert_eq!(mbp_elem, elem_addr);

        // 2. ChatGPT 0x4d22fd8 pattern: Array<(Int) -> Void>.append(closure) passing Array<Fn> meta in arg(1)
        let fn_meta = swift_getFunctionTypeMetadata1(0x4400_0001, swift_int_metadata(), swift_int_metadata());
        let arr_fn_meta = ma_array(0, fn_meta).value;
        assert_eq!(resolve_array_elem_meta(arr_fn_meta as u64), fn_meta);

        let mut arr_slot: u64 = 0; // starts zeroed (e.g. from uninitialized header or empty array)
        let closure1: [u64; 2] = [0x1111_2222, 0x3333_4444];
        let closure2: [u64; 2] = [0x5555_6666, 0x7777_8888];
        call_swift_thunk(
            syms["_$sSa6appendyyxnF"] as u64,
            &mut arr_slot as *mut u64 as u64,
            0,
            closure1.as_ptr() as u64,
            arr_fn_meta as u64,
            0,
            0,
        );
        assert_ne!(arr_slot, 0);
        assert_eq!(rd64(arr_slot + 0x10), 1);
        assert_eq!(rd64(arr_slot + 0x20), 0x1111_2222);
        assert_eq!(rd64(arr_slot + 0x28), 0x3333_4444);

        call_swift_thunk(
            syms["_$sSa6appendyyxnF"] as u64,
            &mut arr_slot as *mut u64 as u64,
            0,
            closure2.as_ptr() as u64,
            fn_meta as u64, // also works when direct Element meta is passed!
            0,
            0,
        );
        assert_eq!(rd64(arr_slot + 0x10), 2);
        assert_eq!(rd64(arr_slot + 0x30), 0x5555_6666);
        assert_eq!(rd64(arr_slot + 0x38), 0x7777_8888);

        swift_release(arr_slot as *mut SwiftHeapObject);
        swift_release(mb_ptr as *mut SwiftHeapObject);

        // 3. ChatGPT 0x4eace7c pattern: Array<Int8>._allocateBufferUninitialized(6) -> write count + cString -> String(cString:)
        let i8_meta = lookup_known_mangled_type("s4Int8V").unwrap();
        let (buf_ptr, _, _) = call_swift_thunk(
            syms["_$sSa28_allocateBufferUninitialized15minimumCapacitys06_ArrayB0VyxGSi_tFZ"] as u64,
            0,
            0,
            7, // 6 chars + NUL
            i8_meta as u64,
            0,
            0,
        );
        assert_ne!(buf_ptr, 0);
        assert_ne!(buf_ptr, empty_array_storage_ptr() as u64);
        unsafe {
            *((buf_ptr + 0x10) as *mut usize) = 7;
            std::ptr::copy_nonoverlapping(b"24A335\0".as_ptr(), (buf_ptr + 0x20) as *mut u8, 7);
        }
        let os_ver = crate::stdlib::swift_string_init_cstring((buf_ptr + 0x20) as *const std::ffi::c_char);
        assert_eq!(os_ver.to_utf8_string(), "24A335");
        swift_release(buf_ptr as *mut SwiftHeapObject);

        // _allocateUninitialized returns (storage, storage + 0x20) with count set
        let (uninit_arr, uninit_data, _) = call_swift_thunk(
            syms["_$sSa22_allocateUninitializedySayxG_SpyxGtSiFZ"] as u64,
            0,
            0,
            4,
            swift_int_metadata() as u64,
            0,
            0,
        );
        assert_ne!(uninit_arr, 0);
        assert_eq!(uninit_data, uninit_arr + 0x20);
        assert_eq!(rd64(uninit_arr + 0x10), 4);
        assert!((rd64(uninit_arr + 0x18) >> 1) >= 4);
        swift_release(uninit_arr as *mut SwiftHeapObject);

        // reserveCapacity grows empty array cleanly
        let mut res_slot = empty_array_storage_ptr() as u64;
        call_swift_thunk(
            syms["_$sSa15reserveCapacityyySiF"] as u64,
            &mut res_slot as *mut u64 as u64,
            0,
            12,
            swift_int_metadata() as u64,
            0,
            0,
        );
        assert_ne!(res_slot, empty_array_storage_ptr() as u64);
        assert!((rd64(res_slot + 0x18) >> 1) >= 12);
        swift_release(res_slot as *mut SwiftHeapObject);
    }

    #[test]
    fn dictionary_storage_demangle_s2s_existential_and_resize_no_heap_overflow() {
        use crate::heap::swift_release;

        let mut syms = HashMap::new();
        register_collection_storage_symbols(&mut syms);

        // Build a real symbolic mangled name `\x02<rel32 -> &t_dict_storage.desc><suffix>`
        let resolve_dict_storage = |suffix: &[u8]| -> *const c_void {
            #[repr(C, align(8))]
            struct SymBuf {
                got_slot: usize,
                mangled: [u8; 64],
            }
            let mut sb = Box::new(SymBuf {
                got_slot: collection_types().t_dict_storage.desc as usize,
                mangled: [0u8; 64],
            });
            let field_addr = unsafe { sb.mangled.as_ptr().add(1) } as usize;
            let got_addr = &sb.got_slot as *const usize as usize;
            let rel = (got_addr as isize - field_addr as isize) as i32;
            sb.mangled[0] = 0x02;
            sb.mangled[1..5].copy_from_slice(&rel.to_le_bytes());
            sb.mangled[5..5 + suffix.len()].copy_from_slice(suffix);
            crate::demangle::resolve_mangled_type(
                sb.mangled.as_ptr(),
                5 + suffix.len(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };

        // 1. `_DictionaryStorage<String, String>` (`yS2SG` — exact ChatGPT `0x534c7a4` mangling!)
        let ss_meta = resolve_dict_storage(b"yS2SG");
        let (k_ss, v_ss) = extract_storage_type_args(ss_meta as u64, 0, false);
        assert_eq!(metadata_stride(k_ss), 16, "S2S key must be 16B String");
        assert_eq!(metadata_stride(v_ss), 16, "S2S value must be 16B String");

        // 2. `_DictionaryStorage<String, any Encodable>` (`ySSSE_pG` -> 16B key, 40B existential value)
        let enc_meta = resolve_dict_storage(b"ySSSE_pG");
        let (k_enc, v_enc) = extract_storage_type_args(enc_meta as u64, 0, false);
        assert_eq!(metadata_stride(k_enc), 16);
        assert_eq!(metadata_stride(v_enc), 40, "SE_p must be 40B opaque existential");

        // 3. `_DictionaryStorage<String, (offset: Int, element: String)>` (`ySSSi6offset_SS7elementtG`)
        let tup_meta = resolve_dict_storage(b"ySSSi6offset_SS7elementtG");
        let (k_tup, v_tup) = extract_storage_type_args(tup_meta as u64, 0, false);
        assert_eq!(metadata_stride(k_tup), 16);
        assert_eq!(metadata_stride(v_tup), 24);

        // 4. Full lifecycle: allocate via Dictionary(minimumCapacity: 1) -> populate 16B keys & 40B
        //    values -> resize(original, capacity: 4, move: true) -> populate all 8 buckets -> release!
        let (orig, _, _) = call_swift_thunk(
            syms["_$sSD15minimumCapacitySDyxq_GSi_tcfC"] as u64,
            0,
            0,
            1,
            k_enc as u64,
            v_enc as u64,
            0,
        );
        assert_ne!(orig, 0);
        assert_ne!(orig, empty_dictionary_singleton_ptr() as u64);
        let orig_nb = dict_bucket_count(rd8(orig + 0x20));
        assert_eq!(orig_nb, 4);
        let orig_keys = rd64(orig + 0x30);
        let orig_vals = rd64(orig + 0x38);
        assert!(orig_vals - orig_keys >= (orig_nb * 16) as u64);
        // Write 16B keys and 40B values into all 4 original buckets
        for b in 0..orig_nb {
            unsafe {
                std::ptr::write_bytes((orig_keys as *mut u8).add(b * 16), 0xA1, 16);
                std::ptr::write_bytes((orig_vals as *mut u8).add(b * 40), 0xB2, 40);
            }
        }

        // Resize with `new_cap = 4` (scale = 3, 8 buckets) — exact ChatGPT crash call!
        let (resized, _, _) = call_swift_thunk(
            syms["_$ss18_DictionaryStorageC6resize8original8capacity4moveAByxq_Gs05__RawaB0C_SiSbtFZ"] as u64,
            enc_meta as u64,
            0,
            orig,
            4,
            1,
            0,
        );
        assert_ne!(resized, 0);
        let new_nb = dict_bucket_count(rd8(resized + 0x20));
        assert_eq!(new_nb, 8);
        let new_keys = rd64(resized + 0x30);
        let new_vals = rd64(resized + 0x38);
        assert!(new_vals - new_keys >= (new_nb * 16) as u64);
        for b in 0..new_nb {
            unsafe {
                std::ptr::write_bytes((new_keys as *mut u8).add(b * 16), 0xC3, 16);
                std::ptr::write_bytes((new_vals as *mut u8).add(b * 40), 0xD4, 40);
            }
        }
        // Release both old and resized storages cleanly (must not corrupt glibc heap!)
        swift_release(orig as *mut SwiftHeapObject);
        swift_release(resized as *mut SwiftHeapObject);
    }

    #[test]
    fn array_make_unique_specialized_and_overlay_class_vwt_desc_resolution() {
        use crate::heap::swift_release;
        use crate::metadata::{
            make_optional_metadata, metadata_extra_inhabitants, metadata_size,
        };

        let mut syms = HashMap::new();
        register_collection_storage_symbols(&mut syms);

        // 1. Sketch `Array<AnyObject>._makeUniqueAndReserveCapacityIfNotUnique` + `_appendElementAssumeUniqueAndCapacity`
        let mut slot: u64 = empty_array_storage_ptr() as u64;
        call_swift_thunk(
            syms["_$sSa034_makeUniqueAndReserveCapacityIfNotB0yyFyXl_Ts5"] as u64,
            &mut slot as *mut u64 as u64,
            0,
            0,
            0,
            0,
            0,
        );
        assert_ne!(slot, empty_array_storage_ptr() as u64);
        assert!((rd64(slot + 0x18) >> 1) >= 1);

        call_swift_thunk(
            syms["_$sSa37_appendElementAssumeUniqueAndCapacity_03newB0ySi_xntFyXl_Ts5"] as u64,
            &mut slot as *mut u64 as u64,
            0,
            0,
            0xDEAD_BEEF_1234,
            0,
            0,
        );
        assert_eq!(rd64(slot + 0x10), 1);
        assert_eq!(rd64(slot + 0x20), 0xDEAD_BEEF_1234);
        swift_release(slot as *mut SwiftHeapObject);

        // 2. Overlay KIND_CLASS metadata MUST have 8B class VWT with extra_inhabitant_count == 0x7fffffff
        let canc_meta = crate::combine::subscribers::cancellable_type() as *const c_void;
        assert_eq!(metadata_size(canc_meta), 8);
        assert_eq!(metadata_extra_inhabitants(canc_meta), 0x7fff_ffff);
        assert_eq!(metadata_size(make_optional_metadata(canc_meta)), 8);

        let work_item_meta = crate::dispatch_overlay::dispatch_types().t_work_item.meta;
        assert_eq!(metadata_size(work_item_meta), 8);
        assert_eq!(metadata_extra_inhabitants(work_item_meta), 0x7fff_ffff);
        assert_eq!(metadata_size(make_optional_metadata(work_item_meta)), 8);

        // 3. Symbolic reference `\x02<GOT -> DispatchQueue.SchedulerOptions Mn>Sg` MUST resolve
        //    to exact 24B SchedulerOptions -> 25B Optional<SchedulerOptions> (matching SchedulerOptionsVMa!)
        let sched_rec = crate::dispatch_overlay::dispatch_types().t_scheduler_options;
        assert_eq!(metadata_size(sched_rec.meta), 24);
        #[repr(C, align(8))]
        struct SymOptBuf {
            got_slot: usize,
            mangled: [u8; 16],
        }
        let mut sb = Box::new(SymOptBuf {
            got_slot: sched_rec.desc as usize,
            mangled: [0u8; 16],
        });
        let field_addr = unsafe { sb.mangled.as_ptr().add(1) } as usize;
        let got_addr = &sb.got_slot as *const usize as usize;
        let rel = (got_addr as isize - field_addr as isize) as i32;
        sb.mangled[0] = 0x02;
        sb.mangled[1..5].copy_from_slice(&rel.to_le_bytes());
        sb.mangled[5..7].copy_from_slice(b"Sg");
        let opt_sched = crate::demangle::resolve_mangled_type(
            sb.mangled.as_ptr(),
            7,
            std::ptr::null(),
            std::ptr::null(),
        );
        assert_eq!(metadata_size(opt_sched), 25);

        // 4. ManagedBuffer<LargeHeader, UInt32> class metadata MUST set:
        //    +0x30 (`instance_size`) = 16 + size(Header)
        //    +0x60 (`_$ss13ManagedBufferCMo + 0x10`) = 16 (`header` field offset, NOT 0!)
        //    Reproduces ChatGPT `ManagedBuffer<QueuedLogin?, os_unfair_lock_s>` (`0x45094e8..0x4509540`)!
        let big_hdr = crate::metadata::alloc_type_metadata_with_vwt(
            crate::metadata::make_pod_vwt(72, 8),
            crate::metadata::KIND_STRUCT,
            std::ptr::null(),
            0,
            0,
        );
        let u32_meta = lookup_known_mangled_type("s6UInt32V").unwrap();
        let mb_meta = ma_managed_buffer(0, big_hdr, u32_meta).value;
        unsafe {
            assert_eq!(*((mb_meta as *const u8).add(0x30) as *const u32), 16 + 72);
            assert_eq!(*((mb_meta as *const u8).add(0x60) as *const usize), 16);
            assert_eq!(*((mb_meta as *const u8).add(0x50) as *const usize), big_hdr as usize);
            assert_eq!(*((mb_meta as *const u8).add(0x58) as *const usize), u32_meta as usize);
        }
    }

    #[cfg(target_arch = "x86_64")]
    std::arch::global_asm!(
        ".text",
        ".p2align 3",
        "nop",
        "nop",
        "nop",
        "nop",
        ".globl obuntu_test_mb_unaligned_hdr_init",
        "obuntu_test_mb_unaligned_hdr_init:",
        // rax = indirect (hdr_ptr), rdi = obj, r13 = ctx (&val)
        "mov rcx, [r13]",
        "mov [rax], rcx",
        "ret",
    );

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn managed_buffer_create_invokes_4_byte_aligned_closure_and_error_self_conforms() {
        unsafe extern "C" {
            fn obuntu_test_mb_unaligned_hdr_init();
        }
        let fn_addr = obuntu_test_mb_unaligned_hdr_init as *const () as usize;
        assert_eq!(fn_addr & 7, 4, "test closure must be 4-byte aligned, not 8-byte aligned");

        let mut syms = HashMap::new();
        crate::stdlib::register_stdlib_symbols(&mut syms);
        register_collection_storage_symbols(&mut syms);

        let u64_meta = lookup_known_mangled_type("Si").unwrap();
        let u32_meta = lookup_known_mangled_type("s6UInt32V").unwrap();
        let mb_meta = ma_managed_buffer(0, u64_meta, u32_meta).value;
        let expected: u64 = 0xdead_beef_cafe_1234;
        let (mb_ptr, _, err) = call_swift_thunk(
            syms["_$ss13ManagedBufferC6create15minimumCapacity16makingHeaderWithAByxq_GSi_xAFKXEtKFZ"] as u64,
            mb_meta as u64,
            0,
            1,
            fn_addr as u64,
            &expected as *const u64 as u64,
            0,
        );
        assert_eq!(err, 0);
        assert_ne!(mb_ptr, 0);
        let (hdr_addr, _, _) = call_swift_thunk(
            syms["_$ss13ManagedBufferC13headerAddressSpyxGvg"] as u64,
            mb_ptr,
            0,
            0,
            0,
            0,
            0,
        );
        assert_eq!(rd64(hdr_addr), expected, "4-byte-aligned makingHeaderWith closure must initialize header");

        // Also verify `any Error` self-conforms to `Swift.Error`.
        let p_err = crate::metadata::lookup_known_protocol("s5ErrorP").unwrap() as *const c_void;
        let any_err = crate::combine::core::error_existential() as *const c_void;
        let wt = crate::metadata::swift_conformsToProtocol(any_err, p_err);
        assert!(!wt.is_null(), "any Error must self-conform to Swift.Error");
    }

    /// As `Deque` has it: its class has one argument of its own, and the buffer's two are above it.
    #[test]
    fn a_class_of_an_apps_own_has_room_for_what_is_in_it() {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        let int = crate::metadata::swift_int_metadata();
        let large = crate::tuple_meta::labelled_tuple_metadata(&[int as usize; 15], "");
        let above = ma_managed_buffer(0, int, large).value as u64;
        // A class of its own, in the way that one is in memory.
        let own = Box::leak(vec![0u64; 24].into_boxed_slice()).as_mut_ptr() as u64 + 16;
        for (at, v) in [(0, KIND_CLASS as u64), (8, above), (0x20, 2), (0x50, large as u64)] {
            unsafe { *((own + at) as *mut u64) = v };
        }
        assert_eq!(managed_buffer_args(own), (int, large));
        let (b, _, _) = call_swift_thunk(syms["_$ss13ManagedBufferC6create15minimumCapacity16makingHeaderWithAByxq_GSi_xAFKXEtKFZ"] as u64, own, 0, 3, 0, 0, 0);
        assert!(obuntu_abi_darwin::mach_sys::darwin_malloc_size(b as *const c_void) >= 16 + 8 + 3 * 120);
    }
}
