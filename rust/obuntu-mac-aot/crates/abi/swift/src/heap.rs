//! Swift 5/6 HeapObject layout, atomic inline strong/unowned refcounting, weak table, and exclusivity.

use obuntu_abi_objc::runtime::{
    is_objc_deallocating, is_objc_instance, objc_release, objc_retain, objc_try_retain,
};
use obuntu_abi_darwin::fast::HashMap;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, Once, OnceLock};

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
/// Matches Darwin Swift 6 `InlineRefCounts::Immortal`: bit 63 set (`UseSlowRC`) + low 32 bits
/// all-ones (`0xffffffff`), so both `libswiftCore.dylib` and the Rust runtime treat it as immortal.
pub const IMMORTAL_RC: u64 = 0x8000_0004_ffff_ffff;

#[inline]
fn is_immortal_rc(rc: u64) -> bool {
    (rc & 0x8000_0000_ffff_ffff) == 0x8000_0000_ffff_ffff
        || (rc & IMMORTAL_BIT) != 0
        || rc == 1
        || rc == 3
        || rc == u64::MAX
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
}

/// Verifies that the memory range `[ptr, ptr + 48)` is mapped in the Linux page tables before
/// inspecting raw `isa`/magic headers on unverified pointers (e.g. non-pointer Swift payloads).
#[inline]
fn is_mapped_readable(ptr: *const c_void) -> bool {
    let addr = ptr as usize;
    if addr < 0x10000 || (addr & 7) != 0 || (addr >> 48) != 0 {
        return false;
    }
    const HEAD: usize = 48;
    obuntu_abi_darwin::mach_sys::is_readable(addr, HEAD)
}

static SWIFT_ALLOCATED_OBJECTS: OnceLock<Mutex<HashMap<usize, usize>>> = OnceLock::new();

fn allocated_objects() -> &'static Mutex<HashMap<usize, usize>> {
    SWIFT_ALLOCATED_OBJECTS.get_or_init(|| Mutex::new(HashMap::default()))
}

pub fn is_swift_allocated_object(ptr: *const c_void) -> bool {
    let addr = ptr as usize;
    if addr < 0x10000 || (addr & 7) != 0 || (addr >> 48) != 0 {
        return false;
    }
    allocated_objects().lock().unwrap().contains_key(&addr)
}

fn unregister_swift_weak_slots_in_range(start: usize, size: usize) {
    if start < 0x1000 || size == 0 {
        return;
    }
    let end = start.saturating_add(size);
    let mut tbl = weak_table().lock().unwrap();
    let slots: Vec<usize> = tbl.slot_to_obj.range(start..end).map(|(&s, _)| s).collect();
    for slot in slots {
        weak_unregister_locked(&mut tbl, slot);
    }
}

fn on_objc_weak_event(addr: usize, size: usize) {
    if size == 0 {
        clear_swift_weak_refs(addr as *mut SwiftHeapObject);
    } else {
        unregister_swift_weak_slots_in_range(addr, size);
    }
}

pub(crate) fn install_objc_weak_hook() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        obuntu_abi_objc::weak::register_external_weak_hook(on_objc_weak_event);
    });
}

fn free_if_swift_allocated(obj: *mut SwiftHeapObject) {
    // Drop `SWIFT_ALLOCATED_OBJECTS` BEFORE acquiring `SWIFT_WEAK` / `OBJC_WEAK` to
    // keep a strict lock hierarchy (never hold `SWIFT_ALLOCATED_OBJECTS` across weak cleanup).
    let size = allocated_objects().lock().unwrap().remove(&(obj as usize));
    if let Some(size) = size {
        clear_swift_weak_refs(obj);
        unregister_swift_weak_slots_in_range(obj as usize, size);
        obuntu_abi_objc::weak::unregister_weak_slots_in_range(obj as usize, size);
        obuntu_abi_darwin::marks::free(obj as usize);
    }
}

struct SwiftWeakTable {
    slot_to_obj: BTreeMap<usize, usize>,
    obj_to_slots: HashMap<usize, Vec<usize>>,
}

static SWIFT_WEAK: OnceLock<Mutex<SwiftWeakTable>> = OnceLock::new();

fn weak_table() -> &'static Mutex<SwiftWeakTable> {
    SWIFT_WEAK.get_or_init(|| {
        Mutex::new(SwiftWeakTable {
            slot_to_obj: BTreeMap::new(),
            obj_to_slots: HashMap::default(),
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
    let ext = crate::stdlib::external_stdlib().alloc_object;
    if ext != 0 {
        #[cfg(target_arch = "x86_64")]
        {
            let f: extern "C" fn(*const c_void, usize, usize) -> *mut SwiftHeapObject =
                unsafe { std::mem::transmute(ext as usize) };
            return f(metadata, required_size, required_align_mask);
        }
    }
    let align = (required_align_mask.min(4095) + 1).max(16).next_power_of_two();
    use obuntu_abi_darwin::marks;
    let size = (marks::room(required_size.max(32)) + align - 1) & !(align - 1);
    let ptr = unsafe { aligned_alloc(align, size) } as *mut SwiftHeapObject;
    if !ptr.is_null() {
        unsafe {
            std::ptr::write_bytes(ptr as *mut u8, 0, size);
            (*ptr).metadata = metadata;
            (*ptr).refcounts = AtomicU64::new(STRONG_RC_ONE);
        }
        marks::put(ptr as usize, required_size.max(32), "an object");
        allocated_objects().lock().unwrap().insert(ptr as usize, size);
    }
    ptr
}

#[inline]
fn is_objc_or_bridged(obj: *const c_void) -> bool {
    if is_objc_instance(obj) || obuntu_abi_darwin::counted::kind_of(obj).is_some() {
        return true;
    }
    if is_swift_allocated_object(obj) || !is_mapped_readable(obj) {
        return false;
    }
    obuntu_abi_objc::runtime::is_cf_bridged_object(obj)
        || obuntu_abi_objc::blocks::block_kind(obj).is_some()
        || obuntu_abi_darwin::sync::dispatch_object_class_name(obj).is_some()
}

pub extern "C" fn swift_deallocObject(
    obj: *mut SwiftHeapObject,
    _alloc_size: usize,
    _align_mask: usize,
) {
    if !is_valid_heap_ptr(obj) {
        return;
    }
    if is_objc_or_bridged(obj as *const c_void) {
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
    _alloc_size: usize,
    _align_mask: usize,
) {
    if !is_valid_heap_ptr(obj) {
        return;
    }
    clear_swift_weak_refs(obj);
    // Partially initialized objects must NOT run their own `-dealloc`/`deinit`, which would
    // read uninitialized stored properties. Dispose the ObjC allocation directly instead.
    if is_objc_instance(obj as *const c_void) {
        obuntu_abi_objc::runtime::object_dispose(obj as *mut c_void);
        return;
    }
    let rc = unsafe { (*obj).refcounts.load(Ordering::Acquire) };
    if is_immortal_rc(rc) {
        return;
    }
    free_if_swift_allocated(obj);
}

fn gone(obj: *mut SwiftHeapObject, how: &str) {
    obuntu_abi_darwin::marks::used(obj as usize, how, |md| crate::rt::type_name(md as u64));
}

pub extern "C" fn swift_retain(obj: *mut SwiftHeapObject) -> *mut SwiftHeapObject {
    if !is_valid_heap_ptr(obj) {
        return obj;
    }
    if is_objc_or_bridged(obj as *const c_void) {
        objc_retain(obj as *mut c_void);
        return obj;
    }
    let ext = crate::stdlib::external_stdlib().retain;
    if ext != 0 {
        #[cfg(target_arch = "x86_64")]
        {
            let f: extern "C" fn(*mut SwiftHeapObject) -> *mut SwiftHeapObject =
                unsafe { std::mem::transmute(ext as usize) };
            return f(obj);
        }
    }
    if is_swift_allocated_object(obj as *const c_void) {
        let cur = unsafe { (*obj).refcounts.load(Ordering::Relaxed) };
        if !is_immortal_rc(cur) && cur != 0 && (cur & DEINITING_BIT) == 0 {
            unsafe {
                (*obj).refcounts.fetch_add(STRONG_RC_ONE, Ordering::Relaxed);
            }
        }
    } else {
        gone(obj, "held");
    }
    obj
}

pub extern "C" fn swift_retain_n(obj: *mut SwiftHeapObject, n: u32) -> *mut SwiftHeapObject {
    if !is_valid_heap_ptr(obj) || n == 0 {
        return obj;
    }
    if is_objc_or_bridged(obj as *const c_void) {
        for _ in 0..n {
            objc_retain(obj as *mut c_void);
        }
        return obj;
    }
    if is_swift_allocated_object(obj as *const c_void) {
        let cur = unsafe { (*obj).refcounts.load(Ordering::Relaxed) };
        if !is_immortal_rc(cur) && cur != 0 && (cur & DEINITING_BIT) == 0 {
            unsafe {
                (*obj)
                    .refcounts
                    .fetch_add((n as u64) << STRONG_RC_SHIFT, Ordering::Relaxed);
            }
        }
    }
    obj
}

/// Atomically retains a native Swift `HeapObject` iff it is immortal OR live (`strong > 0`
/// and `DEINITING_BIT == 0`). Does not touch `SWIFT_ALLOCATED_OBJECTS`, so it is safe to call
/// while holding `SWIFT_WEAK`.
#[inline]
fn try_retain_swift_inline(obj: *mut SwiftHeapObject) -> *mut SwiftHeapObject {
    let rc_atomic = unsafe { &(*obj).refcounts };
    let mut cur = rc_atomic.load(Ordering::Acquire);
    loop {
        if is_immortal_rc(cur) {
            return obj;
        }
        if (cur & DEINITING_BIT) != 0 || ((cur & STRONG_RC_MASK) >> STRONG_RC_SHIFT) == 0 {
            return std::ptr::null_mut();
        }
        let next = cur.wrapping_add(STRONG_RC_ONE);
        match rc_atomic.compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return obj,
            Err(observed) => cur = observed,
        }
    }
}

pub extern "C" fn swift_tryRetain(obj: *mut SwiftHeapObject) -> *mut SwiftHeapObject {
    if !is_valid_heap_ptr(obj) {
        return std::ptr::null_mut();
    }
    if is_objc_or_bridged(obj as *const c_void) {
        return objc_try_retain(obj as *mut c_void) as *mut SwiftHeapObject;
    }
    if !is_swift_allocated_object(obj as *const c_void) {
        return obj;
    }
    try_retain_swift_inline(obj)
}

/// Destroys the payload of a runtime-defined heap object before its memory is freed.
pub type HeapDestroyer = fn(obj: *mut SwiftHeapObject);

fn heap_destroyers() -> &'static Mutex<HashMap<usize, HeapDestroyer>> {
    static MAP: OnceLock<Mutex<HashMap<usize, HeapDestroyer>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::default()))
}

/// Registers the destroyer for objects allocated with `metadata` (runtime-defined boxes).
pub fn register_heap_destroyer(metadata: *const c_void, destroy: HeapDestroyer) {
    heap_destroyers().lock().unwrap().insert(metadata as usize, destroy);
}

/// Atomically decrements the strong refcount by `dec`. If `strong <= dec`, transitions
/// directly to `strong = 0 | DEINITING_BIT` in the same CAS so concurrent weak loads can
/// never observe `strong == 0` without `DEINITING_BIT` or resurrect a dying object.
/// Returns `true` iff this call claimed deinitialization.
#[inline]
fn release_strong_inline(obj: *mut SwiftHeapObject, dec: u64) -> bool {
    let rc_atomic = unsafe { &(*obj).refcounts };
    let mut cur = rc_atomic.load(Ordering::Acquire);
    loop {
        if is_immortal_rc(cur) || cur == 0 || (cur & DEINITING_BIT) != 0 {
            return false;
        }
        let strong = (cur & STRONG_RC_MASK) >> STRONG_RC_SHIFT;
        let (next, reached_zero) = if strong <= dec {
            ((cur & !STRONG_RC_MASK) | DEINITING_BIT, true)
        } else {
            (cur.wrapping_sub(dec << STRONG_RC_SHIFT), false)
        };
        match rc_atomic.compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return reached_zero,
            Err(observed) => cur = observed,
        }
    }
}

fn finish_deinit(obj: *mut SwiftHeapObject) {
    clear_swift_weak_refs(obj);
    let destroyer = heap_destroyers()
        .lock()
        .unwrap()
        .get(&(unsafe { (*obj).metadata } as usize))
        .copied();
    if let Some(destroy) = destroyer {
        destroy(obj);
    }
    let after = unsafe { (*obj).refcounts.fetch_or(DEINITING_BIT, Ordering::AcqRel) };
    let unowned = (after & UNOWNED_RC_MASK) >> UNOWNED_RC_SHIFT;
    if unowned == 0 {
        free_if_swift_allocated(obj);
    }
}

pub extern "C" fn swift_release(obj: *mut SwiftHeapObject) {
    if !is_valid_heap_ptr(obj) {
        return;
    }
    if is_objc_or_bridged(obj as *const c_void) {
        objc_release(obj as *mut c_void);
        return;
    }
    let ext = crate::stdlib::external_stdlib().release;
    if ext != 0 {
        #[cfg(target_arch = "x86_64")]
        {
            let f: extern "C" fn(*mut SwiftHeapObject) =
                unsafe { std::mem::transmute(ext as usize) };
            f(obj);
            return;
        }
    }
    if !is_swift_allocated_object(obj as *const c_void) {
        gone(obj, "let go of");
        return;
    }
    if release_strong_inline(obj, 1) {
        finish_deinit(obj);
    }
}

pub extern "C" fn swift_release_n(obj: *mut SwiftHeapObject, n: u32) {
    if !is_valid_heap_ptr(obj) || n == 0 {
        return;
    }
    if is_objc_or_bridged(obj as *const c_void) {
        for _ in 0..n {
            objc_release(obj as *mut c_void);
        }
        return;
    }
    if !is_swift_allocated_object(obj as *const c_void) {
        gone(obj, "let go of");
        return;
    }
    if release_strong_inline(obj, n as u64) {
        finish_deinit(obj);
    }
}

pub extern "C" fn swift_retainCount(obj: *const SwiftHeapObject) -> usize {
    if !is_valid_heap_ptr(obj) {
        return 0;
    }
    let rc = unsafe { (*obj).refcounts.load(Ordering::Acquire) };
    if is_immortal_rc(rc) {
        return usize::MAX >> 1;
    }
    if (rc & DEINITING_BIT) != 0 {
        return 0;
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

pub extern "C" fn swift_isUniquelyReferenced_nonNull(obj: *const SwiftHeapObject) -> bool {
    if obj.is_null() || is_objc_instance(obj as *const c_void) {
        return false;
    }
    swift_isUniquelyReferenced_nonNull_native(obj)
}

pub extern "C" fn swift_isUniquelyReferencedNonObjC(obj: *const SwiftHeapObject) -> bool {
    swift_isUniquelyReferenced_nonNull(obj)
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
    install_objc_weak_hook();
    let mut tbl = weak_table().lock().unwrap();
    let slot = ref_ptr as usize;
    weak_unregister_locked(&mut tbl, slot);
    if !val.is_null() {
        let alive = if is_objc_instance(val as *const c_void) {
            !is_objc_deallocating(val as *const c_void)
        } else {
            let rc = unsafe { (*val).refcounts.load(Ordering::Acquire) };
            is_immortal_rc(rc)
                || ((rc & DEINITING_BIT) == 0 && ((rc & STRONG_RC_MASK) >> STRONG_RC_SHIFT) > 0)
        };
        if alive {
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
    if is_objc_instance(obj as *const c_void) {
        return objc_try_retain(obj as *mut c_void) as *mut SwiftHeapObject;
    }
    let ext = crate::stdlib::external_stdlib().retain;
    if ext != 0 {
        #[cfg(target_arch = "x86_64")]
        {
            let f: extern "C" fn(*mut SwiftHeapObject) -> *mut SwiftHeapObject =
                unsafe { std::mem::transmute(ext as usize) };
            return f(obj);
        }
    }
    try_retain_swift_inline(obj)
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
    swift_unknownObjectRelease(val as *mut c_void);
    out
}

pub extern "C" fn swift_weakCopyAssign(
    dst: *mut *mut c_void,
    src: *mut *mut c_void,
) -> *mut *mut c_void {
    let val = swift_weakLoadStrong(src);
    let out = swift_weakAssign(dst, val);
    swift_unknownObjectRelease(val as *mut c_void);
    out
}

pub extern "C" fn swift_weakTakeInit(
    dst: *mut *mut c_void,
    src: *mut *mut c_void,
) -> *mut *mut c_void {
    let val = swift_weakTakeStrong(src);
    let out = swift_weakInit(dst, val);
    swift_unknownObjectRelease(val as *mut c_void);
    out
}

pub extern "C" fn swift_weakTakeAssign(
    dst: *mut *mut c_void,
    src: *mut *mut c_void,
) -> *mut *mut c_void {
    if dst == src {
        return dst;
    }
    let val = swift_weakTakeStrong(src);
    let out = swift_weakAssign(dst, val);
    swift_unknownObjectRelease(val as *mut c_void);
    out
}

pub extern "C" fn swift_unknownObjectUnownedInit(
    ref_ptr: *mut *mut c_void,
    val: *mut c_void,
) -> *mut *mut c_void {
    if !ref_ptr.is_null() {
        if !val.is_null() && !is_objc_instance(val) && is_swift_allocated_object(val) {
            swift_unownedRetain(val as *mut SwiftHeapObject);
        }
        unsafe { *ref_ptr = val };
    }
    ref_ptr
}

pub extern "C" fn swift_unknownObjectUnownedAssign(
    ref_ptr: *mut *mut c_void,
    val: *mut c_void,
) -> *mut *mut c_void {
    if !ref_ptr.is_null() {
        let old = unsafe { *ref_ptr };
        if old != val {
            if !val.is_null() && !is_objc_instance(val) && is_swift_allocated_object(val) {
                swift_unownedRetain(val as *mut SwiftHeapObject);
            }
            unsafe { *ref_ptr = val };
            if !old.is_null() && !is_objc_instance(old) && is_swift_allocated_object(old) {
                swift_unownedRelease(old as *mut SwiftHeapObject);
            }
        }
    }
    ref_ptr
}

pub extern "C" fn swift_unknownObjectUnownedDestroy(ref_ptr: *mut *mut c_void) {
    if !ref_ptr.is_null() {
        let old = unsafe { *ref_ptr };
        unsafe { *ref_ptr = std::ptr::null_mut() };
        if !old.is_null() && !is_objc_instance(old) && is_swift_allocated_object(old) {
            swift_unownedRelease(old as *mut SwiftHeapObject);
        }
    }
}

pub extern "C" fn swift_unknownObjectUnownedLoadStrong(ref_ptr: *mut *mut c_void) -> *mut c_void {
    if ref_ptr.is_null() {
        return std::ptr::null_mut();
    }
    let val = unsafe { *ref_ptr };
    if val.is_null() {
        return std::ptr::null_mut();
    }
    if is_objc_instance(val) {
        return objc_retain(val);
    }
    swift_unownedRetainStrong(val as *mut SwiftHeapObject) as *mut c_void
}

pub extern "C" fn swift_unknownObjectUnownedTakeStrong(ref_ptr: *mut *mut c_void) -> *mut c_void {
    let val = swift_unknownObjectUnownedLoadStrong(ref_ptr);
    swift_unknownObjectUnownedDestroy(ref_ptr);
    val
}

pub extern "C" fn swift_unknownObjectUnownedCopyInit(
    dst: *mut *mut c_void,
    src: *mut *mut c_void,
) -> *mut *mut c_void {
    let val = if src.is_null() { std::ptr::null_mut() } else { unsafe { *src } };
    swift_unknownObjectUnownedInit(dst, val)
}

pub extern "C" fn swift_unknownObjectUnownedCopyAssign(
    dst: *mut *mut c_void,
    src: *mut *mut c_void,
) -> *mut *mut c_void {
    let val = if src.is_null() { std::ptr::null_mut() } else { unsafe { *src } };
    swift_unknownObjectUnownedAssign(dst, val)
}

pub extern "C" fn swift_unknownObjectUnownedTakeInit(
    dst: *mut *mut c_void,
    src: *mut *mut c_void,
) -> *mut *mut c_void {
    if !dst.is_null() && !src.is_null() {
        unsafe {
            *dst = *src;
            *src = std::ptr::null_mut();
        }
    }
    dst
}

pub extern "C" fn swift_unknownObjectUnownedTakeAssign(
    dst: *mut *mut c_void,
    src: *mut *mut c_void,
) -> *mut *mut c_void {
    if dst != src && !dst.is_null() && !src.is_null() {
        swift_unknownObjectUnownedDestroy(dst);
        unsafe {
            *dst = *src;
            *src = std::ptr::null_mut();
        }
    }
    dst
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
    if (p as usize >> 62) == 0 && is_objc_or_bridged(p) {
        objc_retain(p);
        return p;
    }
    let ext = crate::stdlib::external_stdlib().bridge_retain;
    if ext != 0 {
        #[cfg(target_arch = "x86_64")]
        {
            let f: extern "C" fn(*mut c_void) -> *mut c_void =
                unsafe { std::mem::transmute(ext as usize) };
            return f(p);
        }
    }
    if let Some((ptr, is_objc_tag)) = decode_bridge_object(p) {
        if is_objc_tag || is_objc_or_bridged(ptr) {
            if is_objc_or_bridged(ptr) {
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
        if is_objc_tag || is_objc_or_bridged(ptr) {
            if is_objc_or_bridged(ptr) {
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
    if (p as usize >> 62) == 0 && is_objc_or_bridged(p) {
        objc_release(p);
        return;
    }
    let ext = crate::stdlib::external_stdlib().bridge_release;
    if ext != 0 {
        #[cfg(target_arch = "x86_64")]
        {
            let f: extern "C" fn(*mut c_void) =
                unsafe { std::mem::transmute(ext as usize) };
            f(p);
            return;
        }
    }
    if let Some((ptr, is_objc_tag)) = decode_bridge_object(p) {
        if is_objc_tag || is_objc_or_bridged(ptr) {
            if is_objc_or_bridged(ptr) {
                objc_release(ptr);
            }
        } else {
            swift_release(ptr as *mut SwiftHeapObject);
        }
    }
}

pub extern "C" fn swift_bridgeObjectRelease_n(p: *mut c_void, n: u32) {
    if let Some((ptr, is_objc_tag)) = decode_bridge_object(p) {
        if is_objc_tag || is_objc_or_bridged(ptr) {
            if is_objc_or_bridged(ptr) {
                for _ in 0..n {
                    objc_release(ptr);
                }
            }
        } else {
            swift_release_n(ptr as *mut SwiftHeapObject, n);
        }
    }
}

/// Returns `true` if `p` is a native Swift heap box (`HeapLocalVariable`,
/// `HeapGenericLocalVariable`, `ErrorObject`, `Task` — metadata kinds `0x400..=0x403`).
/// Unlike class metadata, these box metadata descriptors do not have `ClassDataBits` at `+0x20`,
/// so `libswiftCore`'s `swift_unknownObjectRetain/Release` would misclassify them as ObjC objects
/// and skip their Swift refcounts. They must always use `swift_retain`/`swift_release`.
#[inline]
fn is_swift_heap_box(p: *const c_void) -> bool {
    let addr = p as usize;
    if addr < 0x10000 || addr >= 0x0000_8000_0000_0000 || (addr & 7) != 0 {
        return false;
    }
    let isa = unsafe { *(addr as *const usize) } & crate::concurrency::SWIFT_ISA_MASK;
    if isa < 0x10000 || isa >= 0x0000_8000_0000_0000 || (isa & 7) != 0 {
        return false;
    }
    matches!(unsafe { *(isa as *const usize) }, 0x400..=0x403)
}

pub extern "C" fn swift_unknownObjectRetain(p: *mut c_void) -> *mut c_void {
    if p.is_null() || ((p as usize) & 1) != 0 || ((p as usize) >> 63) != 0 {
        return p;
    }
    if is_objc_or_bridged(p) {
        objc_retain(p);
        return p;
    }
    if is_swift_heap_box(p) {
        return swift_retain(p as *mut SwiftHeapObject) as *mut c_void;
    }
    let ext = crate::stdlib::external_stdlib().unknown_retain;
    if ext != 0 {
        #[cfg(target_arch = "x86_64")]
        {
            let f: extern "C" fn(*mut c_void) -> *mut c_void =
                unsafe { std::mem::transmute(ext as usize) };
            return f(p);
        }
    }
    swift_bridgeObjectRetain(p)
}

pub extern "C" fn swift_unknownObjectRetain_n(p: *mut c_void, n: u32) -> *mut c_void {
    swift_bridgeObjectRetain_n(p, n)
}

pub extern "C" fn swift_unknownObjectRelease(p: *mut c_void) {
    if p.is_null() || ((p as usize) & 1) != 0 || ((p as usize) >> 63) != 0 {
        return;
    }
    if is_objc_or_bridged(p) {
        objc_release(p);
        return;
    }
    if is_swift_heap_box(p) {
        swift_release(p as *mut SwiftHeapObject);
        return;
    }
    let ext = crate::stdlib::external_stdlib().unknown_release;
    if ext != 0 {
        #[cfg(target_arch = "x86_64")]
        {
            let f: extern "C" fn(*mut c_void) =
                unsafe { std::mem::transmute(ext as usize) };
            f(p);
            return;
        }
    }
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

#[cfg(test)]
mod weak_cleanup_tests {
    use super::*;

    #[test]
    fn freeing_swift_box_unregisters_embedded_weak_slots() {
        let target = swift_allocObject(std::ptr::null(), 32, 7);
        let holder = swift_allocObject(std::ptr::null(), 32, 7);
        let slot = unsafe { (holder as *mut u8).add(16) as *mut *mut c_void };
        swift_weakInit(slot, target);
        assert_eq!(swift_weakRetainCount(target), 1);
        // Releasing `holder` without a guest deinit calling `swift_weakDestroy` must still
        // unregister `slot` before freeing `holder`, preventing a UAF write when `target` dies.
        swift_release(holder);
        assert_eq!(swift_weakRetainCount(target), 0);
        swift_release(target);
    }

    #[test]
    fn concurrent_weak_load_and_release_never_deadlocks_or_resurrects() {
        use std::sync::atomic::AtomicBool;
        use std::sync::Arc;
        use std::thread;

        let stop = Arc::new(AtomicBool::new(false));
        let mut slot: *mut c_void = std::ptr::null_mut();
        let slot_addr = &raw mut slot as usize;

        let stop_reader = Arc::clone(&stop);
        let reader = thread::spawn(move || {
            let mut loaded = 0usize;
            while !stop_reader.load(Ordering::Relaxed) {
                let p = swift_weakLoadStrong(slot_addr as *mut *mut c_void);
                if !p.is_null() {
                    loaded += 1;
                    // If weak load succeeded, strong count MUST be >= 1 (never resurrected from 0).
                    assert!(swift_retainCount(p) >= 1);
                    swift_release(p);
                }
            }
            loaded
        });

        for _ in 0..4000 {
            let obj = swift_allocObject(std::ptr::null(), 32, 7);
            swift_weakAssign(slot_addr as *mut *mut c_void, obj);
            swift_release(obj);
        }
        stop.store(true, Ordering::Relaxed);
        let _ = reader.join().unwrap();
        swift_weakDestroy(slot_addr as *mut *mut c_void);
    }

    #[test]
    fn unmapped_non_object_payload_does_not_fault_on_retain_release() {
        let bogus = 0x0000_0007_0000_0040usize as *mut SwiftHeapObject;
        assert!(!is_objc_or_bridged(bogus as *const c_void));
        assert_eq!(swift_retain(bogus), bogus);
        assert_eq!(swift_tryRetain(bogus), bogus);
        swift_release(bogus);
    }
}
