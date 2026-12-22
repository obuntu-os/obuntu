//! Swift 5/6 HeapObject layout, atomic inline strong/unowned refcounting, weak table, and exclusivity.

use obuntu_abi_objc::runtime::{is_objc_instance, objc_release, objc_retain};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

/// Exact 16-byte Swift 5/6 `HeapObject` header (`metadata` + inline `InlineRefCounts`).
#[repr(C)]
pub struct SwiftHeapObject {
    pub metadata: *const c_void,
    /// bits 1..31 = strong count, bits 32..61 = unowned count, bit 62 = immortal, bit 63 = deiniting
    pub refcounts: AtomicU64,
}

const STRONG_RC_SHIFT: u64 = 1;
const STRONG_RC_ONE: u64 = 1 << STRONG_RC_SHIFT;
const STRONG_RC_MASK: u64 = 0x7fff_ffff << STRONG_RC_SHIFT;
const UNOWNED_RC_SHIFT: u64 = 32;
const UNOWNED_RC_ONE: u64 = 1 << UNOWNED_RC_SHIFT;
const UNOWNED_RC_MASK: u64 = 0x3fff_ffff << UNOWNED_RC_SHIFT;
pub const IMMORTAL_BIT: u64 = 1 << 62;
const DEINITING_BIT: u64 = 1 << 63;

/// Sentinel refcount word for immortal static singletons (`__swiftEmptyArrayStorage`, etc.).
pub const IMMORTAL_RC: u64 = IMMORTAL_BIT | STRONG_RC_MASK;

#[inline]
fn is_immortal_rc(rc: u64) -> bool {
    (rc & IMMORTAL_BIT) != 0 || rc == 0 || rc == 1 || rc == 3 || rc == u64::MAX
}

/// Guard against NULL, ObjC tagged pointers (low bits set), and Swift tagged small/immortal
/// pointers (high bits `48..63` non-zero, e.g., `0xed...` inline ASCII strings).
#[inline]
fn is_valid_heap_ptr(obj: *const SwiftHeapObject) -> bool {
    let addr = obj as usize;
    addr >= 0x10000 && (addr & 7) == 0 && (addr >> 48) == 0
}

extern "C" {
    fn aligned_alloc(align: usize, size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
}

static SWIFT_ALLOCATED_OBJECTS: OnceLock<Mutex<HashSet<usize>>> = OnceLock::new();

fn allocated_objects() -> &'static Mutex<HashSet<usize>> {
    SWIFT_ALLOCATED_OBJECTS.get_or_init(|| Mutex::new(HashSet::new()))
}

pub fn is_swift_allocated_object(ptr: *const c_void) -> bool {
    let addr = ptr as usize;
    if addr < 0x10000 || (addr & 7) != 0 || (addr >> 48) != 0 {
        return false;
    }
    allocated_objects().lock().unwrap().contains(&addr)
}

fn free_if_swift_allocated(obj: *mut SwiftHeapObject) {
    if allocated_objects().lock().unwrap().remove(&(obj as usize)) {
        unsafe {
            free(obj as *mut c_void);
        }
    }
}

struct SwiftWeakTable {
    slot_to_obj: HashMap<usize, usize>,
    obj_to_slots: HashMap<usize, Vec<usize>>,
}

static SWIFT_WEAK: OnceLock<Mutex<SwiftWeakTable>> = OnceLock::new();

fn weak_table() -> &'static Mutex<SwiftWeakTable> {
    SWIFT_WEAK.get_or_init(|| {
        Mutex::new(SwiftWeakTable {
            slot_to_obj: HashMap::new(),
            obj_to_slots: HashMap::new(),
        })
    })
}

fn clear_swift_weak_refs(obj: *mut SwiftHeapObject) {
    let slots = {
        let mut tbl = weak_table().lock().unwrap();
        let list = tbl.obj_to_slots.remove(&(obj as usize)).unwrap_or_default();
        for &s in &list {
            tbl.slot_to_obj.remove(&s);
        }
        list
    };
    for slot in slots {
        unsafe {
            *(slot as *mut *mut c_void) = std::ptr::null_mut();
        }
    }
}

pub extern "C" fn swift_allocObject(
    metadata: *const c_void,
    required_size: usize,
    required_align_mask: usize,
) -> *mut SwiftHeapObject {
    let align = (required_align_mask.min(4095) + 1).max(16).next_power_of_two();
    let size = (required_size.max(32) + align - 1) & !(align - 1);
    let ptr = unsafe { aligned_alloc(align, size) } as *mut SwiftHeapObject;
    if !ptr.is_null() {
        unsafe {
            std::ptr::write_bytes(ptr as *mut u8, 0, size);
            (*ptr).metadata = metadata;
            (*ptr).refcounts = AtomicU64::new(STRONG_RC_ONE);
        }
        allocated_objects().lock().unwrap().insert(ptr as usize);
    }
    ptr
}

pub extern "C" fn swift_deallocObject(
    obj: *mut SwiftHeapObject,
    _alloc_size: usize,
    _align_mask: usize,
) {
    if !is_valid_heap_ptr(obj) {
        return;
    }
    if is_objc_instance(obj as *const c_void) {
        objc_release(obj as *mut c_void);
        return;
    }
    let rc = unsafe { (*obj).refcounts.load(Ordering::Acquire) };
    if is_immortal_rc(rc) {
        return;
    }
    clear_swift_weak_refs(obj);
    free_if_swift_allocated(obj);
}

/// Marks an object as being destroyed: it can no longer be retained or weakly referenced.
pub extern "C" fn swift_setDeallocating(obj: *mut SwiftHeapObject) {
    if is_valid_heap_ptr(obj) && is_swift_allocated_object(obj as *const c_void) {
        clear_swift_weak_refs(obj);
        unsafe { (*obj).refcounts.fetch_or(DEINITING_BIT, Ordering::AcqRel) };
    }
}

pub extern "C" fn swift_deallocPartialClassInstance(
    obj: *mut SwiftHeapObject,
    _instance_meta: *const c_void,
    alloc_size: usize,
    align_mask: usize,
) {
    swift_deallocObject(obj, alloc_size, align_mask);
}

pub extern "C" fn swift_retain(obj: *mut SwiftHeapObject) -> *mut SwiftHeapObject {
    if !is_valid_heap_ptr(obj) {
        return obj;
    }
    if is_objc_instance(obj as *const c_void) {
        objc_retain(obj as *mut c_void);
        return obj;
    }
    if is_swift_allocated_object(obj as *const c_void) {
        let cur = unsafe { (*obj).refcounts.load(Ordering::Relaxed) };
        if !is_immortal_rc(cur) && (cur & DEINITING_BIT) == 0 {
            unsafe {
                (*obj).refcounts.fetch_add(STRONG_RC_ONE, Ordering::Relaxed);
            }
        }
    }
    obj
}

pub extern "C" fn swift_retain_n(obj: *mut SwiftHeapObject, n: u32) -> *mut SwiftHeapObject {
    if !is_valid_heap_ptr(obj) || n == 0 {
        return obj;
    }
    if is_objc_instance(obj as *const c_void) {
        for _ in 0..n {
            objc_retain(obj as *mut c_void);
        }
        return obj;
    }
    if is_swift_allocated_object(obj as *const c_void) {
        let cur = unsafe { (*obj).refcounts.load(Ordering::Relaxed) };
        if !is_immortal_rc(cur) && (cur & DEINITING_BIT) == 0 {
            unsafe {
                (*obj)
                    .refcounts
                    .fetch_add((n as u64) << STRONG_RC_SHIFT, Ordering::Relaxed);
            }
        }
    }
    obj
}

pub extern "C" fn swift_tryRetain(obj: *mut SwiftHeapObject) -> *mut SwiftHeapObject {
    if !is_valid_heap_ptr(obj) {
        return std::ptr::null_mut();
    }
    if is_objc_instance(obj as *const c_void) {
        objc_retain(obj as *mut c_void);
        return obj;
    }
    if !is_swift_allocated_object(obj as *const c_void) {
        return obj;
    }
    let cur = unsafe { (*obj).refcounts.load(Ordering::Acquire) };
    if (cur & DEINITING_BIT) != 0 {
        return std::ptr::null_mut();
    }
    swift_retain(obj)
}

/// Destroys the payload of a runtime-defined heap object before its memory is freed.
pub type HeapDestroyer = fn(obj: *mut SwiftHeapObject);

fn heap_destroyers() -> &'static Mutex<HashMap<usize, HeapDestroyer>> {
    static MAP: OnceLock<Mutex<HashMap<usize, HeapDestroyer>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Registers the destroyer for objects allocated with `metadata` (runtime-defined boxes).
pub fn register_heap_destroyer(metadata: *const c_void, destroy: HeapDestroyer) {
    heap_destroyers().lock().unwrap().insert(metadata as usize, destroy);
}

fn finish_strong_release(obj: *mut SwiftHeapObject, prev: u64, dec: u64) {
    let strong = (prev & STRONG_RC_MASK) >> STRONG_RC_SHIFT;
    if strong <= dec {
        std::sync::atomic::fence(Ordering::Acquire);
        clear_swift_weak_refs(obj);
        let destroyer = heap_destroyers().lock().unwrap().get(&(unsafe { (*obj).metadata } as usize)).copied();
        if let Some(destroy) = destroyer {
            unsafe { (*obj).refcounts.fetch_or(DEINITING_BIT, Ordering::AcqRel) };
            destroy(obj);
        }
        let after = unsafe { (*obj).refcounts.fetch_or(DEINITING_BIT, Ordering::AcqRel) };
        let unowned = (after & UNOWNED_RC_MASK) >> UNOWNED_RC_SHIFT;
        if unowned == 0 {
            free_if_swift_allocated(obj);
        }
    }
}

pub extern "C" fn swift_release(obj: *mut SwiftHeapObject) {
    if !is_valid_heap_ptr(obj) {
        return;
    }
    if is_objc_instance(obj as *const c_void) {
        objc_release(obj as *mut c_void);
        return;
    }
    if !is_swift_allocated_object(obj as *const c_void) {
        return;
    }
    let cur = unsafe { (*obj).refcounts.load(Ordering::Relaxed) };
    if is_immortal_rc(cur) || (cur & DEINITING_BIT) != 0 {
        return;
    }
    let prev = unsafe { (*obj).refcounts.fetch_sub(STRONG_RC_ONE, Ordering::Release) };
    finish_strong_release(obj, prev, 1);
}

pub extern "C" fn swift_release_n(obj: *mut SwiftHeapObject, n: u32) {
    if !is_valid_heap_ptr(obj) || n == 0 {
        return;
    }
    if is_objc_instance(obj as *const c_void) {
        for _ in 0..n {
            objc_release(obj as *mut c_void);
        }
        return;
    }
    if !is_swift_allocated_object(obj as *const c_void) {
        return;
    }
    let cur = unsafe { (*obj).refcounts.load(Ordering::Relaxed) };
    if is_immortal_rc(cur) || (cur & DEINITING_BIT) != 0 {
        return;
    }
    let prev = unsafe {
        (*obj)
            .refcounts
            .fetch_sub((n as u64) << STRONG_RC_SHIFT, Ordering::Release)
    };
    finish_strong_release(obj, prev, n as u64);
}

pub extern "C" fn swift_retainCount(obj: *const SwiftHeapObject) -> usize {
    if !is_valid_heap_ptr(obj) {
        return 0;
    }
    let rc = unsafe { (*obj).refcounts.load(Ordering::Acquire) };
    if (rc & DEINITING_BIT) != 0 {
        return 0;
    }
    if is_immortal_rc(rc) {
        return usize::MAX >> 1;
    }
    ((rc & STRONG_RC_MASK) >> STRONG_RC_SHIFT) as usize
}

pub extern "C" fn swift_unownedRetainCount(obj: *const SwiftHeapObject) -> usize {
    if !is_valid_heap_ptr(obj) {
        return 0;
    }
    let rc = unsafe { (*obj).refcounts.load(Ordering::Acquire) };
    if is_immortal_rc(rc) {
        return 1;
    }
    ((rc & UNOWNED_RC_MASK) >> UNOWNED_RC_SHIFT) as usize
}

pub extern "C" fn swift_weakRetainCount(obj: *const SwiftHeapObject) -> usize {
    if !is_valid_heap_ptr(obj) {
        return 0;
    }
    let tbl = weak_table().lock().unwrap();
    tbl.obj_to_slots
        .get(&(obj as usize))
        .map(|slots| slots.len())
        .unwrap_or(0)
}

pub extern "C" fn swift_isUniquelyReferenced_nonNull_native(obj: *const SwiftHeapObject) -> bool {
    if !is_valid_heap_ptr(obj) {
        return false;
    }
    let rc = unsafe { (*obj).refcounts.load(Ordering::Acquire) };
    if is_immortal_rc(rc) || (rc & DEINITING_BIT) != 0 {
        return false;
    }
    ((rc & STRONG_RC_MASK) >> STRONG_RC_SHIFT) == 1
}

pub extern "C" fn swift_isUniquelyReferenced_native(obj: *const SwiftHeapObject) -> bool {
    swift_isUniquelyReferenced_nonNull_native(obj)
}

pub extern "C" fn swift_isUniquelyReferenced_nonNull_bridgeObject(p: *mut c_void) -> bool {
    match decode_bridge_object(p) {
        Some((ptr, false)) if !is_objc_instance(ptr) => {
            swift_isUniquelyReferenced_nonNull_native(ptr as *const SwiftHeapObject)
        }
        _ => false,
    }
}

pub extern "C" fn swift_isEscapingClosureAtFileLocation(
    obj: *const SwiftHeapObject,
    _file: *const u8,
    _file_len: i32,
    _line: i32,
    _col: i32,
    _verification: u32,
) -> bool {
    if obj.is_null() {
        return false;
    }
    !swift_isUniquelyReferenced_nonNull_native(obj)
}

// --- Unowned Refcounting ---

pub extern "C" fn swift_unownedRetain(obj: *mut SwiftHeapObject) -> *mut SwiftHeapObject {
    if is_valid_heap_ptr(obj) && is_swift_allocated_object(obj as *const c_void) {
        let cur = unsafe { (*obj).refcounts.load(Ordering::Relaxed) };
        if !is_immortal_rc(cur) {
            unsafe {
                (*obj)
                    .refcounts
                    .fetch_add(UNOWNED_RC_ONE, Ordering::Relaxed);
            }
        }
    }
    obj
}

pub extern "C" fn swift_unownedRelease(obj: *mut SwiftHeapObject) {
    if !is_valid_heap_ptr(obj) || !is_swift_allocated_object(obj as *const c_void) {
        return;
    }
    let cur = unsafe { (*obj).refcounts.load(Ordering::Relaxed) };
    if is_immortal_rc(cur) {
        return;
    }
    let prev = unsafe { (*obj).refcounts.fetch_sub(UNOWNED_RC_ONE, Ordering::AcqRel) };
    let unowned = (prev & UNOWNED_RC_MASK) >> UNOWNED_RC_SHIFT;
    let deiniting = (prev & DEINITING_BIT) != 0;
    if deiniting && unowned <= 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        free_if_swift_allocated(obj);
    }
}

pub extern "C" fn swift_unownedRetainStrong(obj: *mut SwiftHeapObject) -> *mut SwiftHeapObject {
    if !is_valid_heap_ptr(obj) {
        return std::ptr::null_mut();
    }
    let cur = unsafe { (*obj).refcounts.load(Ordering::Acquire) };
    if (cur & DEINITING_BIT) != 0 {
        return std::ptr::null_mut();
    }
    swift_retain(obj)
}

pub extern "C" fn swift_unownedRetainStrongAndRelease(
    obj: *mut SwiftHeapObject,
) -> *mut SwiftHeapObject {
    let strong = swift_unownedRetainStrong(obj);
    swift_unownedRelease(obj);
    strong
}

pub extern "C" fn swift_unownedCheck(obj: *mut SwiftHeapObject) -> bool {
    !obj.is_null() && (unsafe { (*obj).refcounts.load(Ordering::Acquire) } & DEINITING_BIT) == 0
}

// --- Weak References ---

fn weak_unregister_locked(tbl: &mut SwiftWeakTable, slot: usize) {
    if let Some(old_obj) = tbl.slot_to_obj.remove(&slot) {
        if let Some(list) = tbl.obj_to_slots.get_mut(&old_obj) {
            list.retain(|&s| s != slot);
            if list.is_empty() {
                tbl.obj_to_slots.remove(&old_obj);
            }
        }
    }
}

pub extern "C" fn swift_weakInit(
    ref_ptr: *mut *mut c_void,
    val: *mut SwiftHeapObject,
) -> *mut *mut c_void {
    if ref_ptr.is_null() {
        return ref_ptr;
    }
    unsafe {
        *ref_ptr = std::ptr::null_mut();
    }
    swift_weakAssign(ref_ptr, val)
}

pub extern "C" fn swift_weakAssign(
    ref_ptr: *mut *mut c_void,
    val: *mut SwiftHeapObject,
) -> *mut *mut c_void {
    if ref_ptr.is_null() {
        return ref_ptr;
    }
    let mut tbl = weak_table().lock().unwrap();
    let slot = ref_ptr as usize;
    weak_unregister_locked(&mut tbl, slot);
    if !val.is_null() {
        let rc = unsafe { (*val).refcounts.load(Ordering::Acquire) };
        if (rc & DEINITING_BIT) == 0 {
            tbl.slot_to_obj.insert(slot, val as usize);
            let list = tbl.obj_to_slots.entry(val as usize).or_default();
            if !list.contains(&slot) {
                list.push(slot);
            }
            unsafe {
                *ref_ptr = val as *mut c_void;
            }
            return ref_ptr;
        }
    }
    unsafe {
        *ref_ptr = std::ptr::null_mut();
    }
    ref_ptr
}

pub extern "C" fn swift_weakLoadStrong(ref_ptr: *mut *mut c_void) -> *mut SwiftHeapObject {
    if ref_ptr.is_null() {
        return std::ptr::null_mut();
    }
    let tbl = weak_table().lock().unwrap();
    let Some(&obj_addr) = tbl.slot_to_obj.get(&(ref_ptr as usize)) else {
        return std::ptr::null_mut();
    };
    let obj = obj_addr as *mut SwiftHeapObject;
    let rc = unsafe { (*obj).refcounts.load(Ordering::Acquire) };
    if (rc & DEINITING_BIT) != 0 {
        return std::ptr::null_mut();
    }
    swift_retain(obj)
}

pub extern "C" fn swift_weakTakeStrong(ref_ptr: *mut *mut c_void) -> *mut SwiftHeapObject {
    let val = swift_weakLoadStrong(ref_ptr);
    swift_weakDestroy(ref_ptr);
    val
}

pub extern "C" fn swift_weakDestroy(ref_ptr: *mut *mut c_void) {
    if ref_ptr.is_null() {
        return;
    }
    let mut tbl = weak_table().lock().unwrap();
    weak_unregister_locked(&mut tbl, ref_ptr as usize);
    unsafe {
        *ref_ptr = std::ptr::null_mut();
    }
}

pub extern "C" fn swift_weakCopyInit(
    dst: *mut *mut c_void,
    src: *mut *mut c_void,
) -> *mut *mut c_void {
    let val = swift_weakLoadStrong(src);
    let out = swift_weakInit(dst, val);
    swift_release(val);
    out
}

pub extern "C" fn swift_weakCopyAssign(
    dst: *mut *mut c_void,
    src: *mut *mut c_void,
) -> *mut *mut c_void {
    let val = swift_weakLoadStrong(src);
    let out = swift_weakAssign(dst, val);
    swift_release(val);
    out
}

// --- Bridge & Unknown Object Refcounting ---

#[inline]
fn decode_bridge_object(p: *mut c_void) -> Option<(*mut c_void, bool)> {
    let raw = p as usize;
    // Bit 63 (0x8000_0000_0000_0000) marks immortal / small tagged Swift values (e.g. small String 0xe..., 0xf..., immortal 0x8...).
    // Bit 0 marks tagged pointers (e.g. NSNumber/NSString tagged pointers).
    if raw < 0x1000 || (raw & 0x8000_0000_0000_0001) != 0 {
        return None;
    }
    let is_objc_tag = (raw & 0x4000_0000_0000_0000) != 0;
    // Only allow Swift bridge spare bits in bits 56..62; reject random ASCII/non-canonical garbage in bits 48..55.
    if (raw & 0x00ff_0000_0000_0000) != 0 {
        return None;
    }
    let addr = raw & 0x0000_ffff_ffff_fff8;
    if addr < 0x1000 || addr >= 0x0000_8000_0000_0000 {
        return None;
    }
    if !is_swift_allocated_object(addr as *const c_void) && !crate::metadata::is_valid_user_ptr(addr, 16) {
        return None;
    }
    Some((addr as *mut c_void, is_objc_tag))
}

pub extern "C" fn swift_bridgeObjectRetain(p: *mut c_void) -> *mut c_void {
    if let Some((ptr, is_objc_tag)) = decode_bridge_object(p) {
        if is_objc_tag || is_objc_instance(ptr) {
            if is_objc_instance(ptr) {
                objc_retain(ptr);
            }
        } else {
            swift_retain(ptr as *mut SwiftHeapObject);
        }
    }
    p
}

pub extern "C" fn swift_bridgeObjectRetain_n(p: *mut c_void, n: u32) -> *mut c_void {
    if let Some((ptr, is_objc_tag)) = decode_bridge_object(p) {
        if is_objc_tag || is_objc_instance(ptr) {
            if is_objc_instance(ptr) {
                for _ in 0..n {
                    objc_retain(ptr);
                }
            }
        } else {
            swift_retain_n(ptr as *mut SwiftHeapObject, n);
        }
    }
    p
}

pub extern "C" fn swift_bridgeObjectRelease(p: *mut c_void) {
    if let Some((ptr, is_objc_tag)) = decode_bridge_object(p) {
        if is_objc_tag || is_objc_instance(ptr) {
            if is_objc_instance(ptr) {
                objc_release(ptr);
            }
        } else {
            swift_release(ptr as *mut SwiftHeapObject);
        }
    }
}

pub extern "C" fn swift_bridgeObjectRelease_n(p: *mut c_void, n: u32) {
    if let Some((ptr, is_objc_tag)) = decode_bridge_object(p) {
        if is_objc_tag || is_objc_instance(ptr) {
            if is_objc_instance(ptr) {
                for _ in 0..n {
                    objc_release(ptr);
                }
            }
        } else {
            swift_release_n(ptr as *mut SwiftHeapObject, n);
        }
    }
}

pub extern "C" fn swift_unknownObjectRetain(p: *mut c_void) -> *mut c_void {
    swift_bridgeObjectRetain(p)
}

pub extern "C" fn swift_unknownObjectRetain_n(p: *mut c_void, n: u32) -> *mut c_void {
    swift_bridgeObjectRetain_n(p, n)
}

pub extern "C" fn swift_unknownObjectRelease(p: *mut c_void) {
    swift_bridgeObjectRelease(p);
}

pub extern "C" fn swift_unknownObjectRelease_n(p: *mut c_void, n: u32) {
    swift_bridgeObjectRelease_n(p, n);
}

pub extern "C" fn swift_beginAccess(
    _ptr: *mut c_void,
    _buf: *mut c_void,
    _flags: usize,
    _pc: *mut c_void,
) {
}
pub extern "C" fn swift_endAccess(_buf: *mut c_void) {}
