//! Objective-C zeroing weak reference table (`objc_initWeak`, `objc_storeWeak`, `objc_loadWeakRetained`, `objc_destroyWeak`).

use crate::runtime::{is_objc_deallocating, is_tagged_pointer, objc_autorelease, objc_try_retain};
use obuntu_abi_darwin::fast::HashMap;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

struct WeakTable {
    /// weak slot pointer -> target object pointer (sorted for O(log n) range cleanup on free)
    slot_to_obj: BTreeMap<usize, usize>,
    /// target object pointer -> list of weak slot pointers
    obj_to_slots: HashMap<usize, Vec<usize>>,
}

static WEAK_TABLE: OnceLock<Mutex<WeakTable>> = OnceLock::new();
/// Optional hook registered by `obuntu-abi-swift` (`fn(addr: usize, size: usize)`):
/// `size == 0` clears Swift weak refs targeting `addr`; `size > 0` unregisters Swift weak slots
/// residing inside `[addr, addr + size)` before the memory is freed.
static EXTERNAL_WEAK_HOOK: AtomicUsize = AtomicUsize::new(0);

pub fn register_external_weak_hook(f: fn(usize, usize)) {
    EXTERNAL_WEAK_HOOK.store(f as usize, Ordering::Release);
}

#[inline]
fn notify_external_weak_hook(addr: usize, size: usize) {
    let raw = EXTERNAL_WEAK_HOOK.load(Ordering::Acquire);
    if raw != 0 {
        let f: fn(usize, usize) = unsafe { std::mem::transmute(raw) };
        f(addr, size);
    }
}

fn weak_table() -> &'static Mutex<WeakTable> {
    WEAK_TABLE.get_or_init(|| {
        Mutex::new(WeakTable {
            slot_to_obj: BTreeMap::new(),
            obj_to_slots: HashMap::default(),
        })
    })
}

fn unregister_slot_locked(tbl: &mut WeakTable, slot: usize) {
    if let Some(old_obj) = tbl.slot_to_obj.remove(&slot) {
        if let Some(slots) = tbl.obj_to_slots.get_mut(&old_obj) {
            slots.retain(|&s| s != slot);
            if slots.is_empty() {
                tbl.obj_to_slots.remove(&old_obj);
            }
        }
    }
}

fn register_slot_locked(tbl: &mut WeakTable, slot: usize, obj: usize) {
    tbl.slot_to_obj.insert(slot, obj);
    let list = tbl.obj_to_slots.entry(obj).or_default();
    if !list.contains(&slot) {
        list.push(slot);
    }
}

/// Zero all weak references pointing to `object`. Called during object deallocation.
pub fn clear_weak_refs_for(object: *mut c_void) {
    if object.is_null() {
        return;
    }
    // While nobody else can forget a place, whose memory may go right after.
    {
        let mut tbl = weak_table().lock().unwrap();
        for slot in tbl.obj_to_slots.remove(&(object as usize)).unwrap_or_default() {
            tbl.slot_to_obj.remove(&slot);
            unsafe {
                *(slot as *mut *mut c_void) = std::ptr::null_mut();
            }
        }
    }
    notify_external_weak_hook(object as usize, 0);
}

/// Unregister any ObjC weak-reference slots that reside inside `[start, start + size)` without
/// touching the memory, preventing stale-slot zeroing after the owning allocation is freed.
pub fn unregister_weak_slots_in_range(start: usize, size: usize) {
    if start < 0x1000 || size == 0 {
        return;
    }
    let end = start.saturating_add(size);
    let mut tbl = weak_table().lock().unwrap();
    let slots: Vec<usize> = tbl.slot_to_obj.range(start..end).map(|(&s, _)| s).collect();
    for slot in slots {
        unregister_slot_locked(&mut tbl, slot);
    }
}

/// Notify external weak tables (Swift) that an ObjC allocation `[start, start + size)` is being freed.
pub fn notify_objc_range_freed(start: usize, size: usize) {
    if start < 0x1000 || size == 0 {
        return;
    }
    unregister_weak_slots_in_range(start, size);
    notify_external_weak_hook(start, size);
}

pub extern "C" fn objc_initWeak(location: *mut *mut c_void, val: *mut c_void) -> *mut c_void {
    if location.is_null() {
        return std::ptr::null_mut();
    }
    unsafe {
        *location = std::ptr::null_mut();
    }
    if val.is_null() {
        return std::ptr::null_mut();
    }
    objc_storeWeak(location, val)
}

pub extern "C" fn objc_storeWeak(location: *mut *mut c_void, val: *mut c_void) -> *mut c_void {
    if location.is_null() {
        return std::ptr::null_mut();
    }
    let mut tbl = weak_table().lock().unwrap();
    let slot = location as usize;
    unregister_slot_locked(&mut tbl, slot);
    let stored = if !val.is_null() && !is_tagged_pointer(val) {
        if is_objc_deallocating(val) {
            std::ptr::null_mut()
        } else {
            register_slot_locked(&mut tbl, slot, val as usize);
            val
        }
    } else {
        val
    };
    unsafe {
        *location = stored;
    }
    stored
}

pub extern "C" fn objc_loadWeakRetained(location: *mut *mut c_void) -> *mut c_void {
    if location.is_null() {
        return std::ptr::null_mut();
    }
    let tbl = weak_table().lock().unwrap();
    let slot = location as usize;
    let obj = if let Some(&target) = tbl.slot_to_obj.get(&slot) {
        target as *mut c_void
    } else {
        let raw = unsafe { *location };
        if is_tagged_pointer(raw) {
            return raw;
        }
        return std::ptr::null_mut();
    };
    if obj.is_null() {
        return std::ptr::null_mut();
    }
    objc_try_retain(obj)
}

pub extern "C" fn objc_loadWeak(location: *mut *mut c_void) -> *mut c_void {
    let retained = objc_loadWeakRetained(location);
    if retained.is_null() {
        return std::ptr::null_mut();
    }
    objc_autorelease(retained)
}

pub extern "C" fn objc_destroyWeak(location: *mut *mut c_void) {
    if location.is_null() {
        return;
    }
    let mut tbl = weak_table().lock().unwrap();
    unregister_slot_locked(&mut tbl, location as usize);
    unsafe {
        *location = std::ptr::null_mut();
    }
}

pub extern "C" fn objc_copyWeak(dst: *mut *mut c_void, src: *mut *mut c_void) {
    let val = objc_loadWeakRetained(src);
    objc_initWeak(dst, val);
    crate::runtime::objc_release(val);
}

pub extern "C" fn objc_moveWeak(dst: *mut *mut c_void, src: *mut *mut c_void) {
    let val = objc_loadWeakRetained(src);
    objc_initWeak(dst, val);
    objc_destroyWeak(src);
    crate::runtime::objc_release(val);
}

#[cfg(test)]
mod teardown_tests {
    use crate::dispatch::objc_release;
    use crate::runtime::*;
    use crate::selector::intern_sel;
    use std::ffi::{c_char, c_void};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static WEAK_AT_DEALLOC: AtomicUsize = AtomicUsize::new(1);
    static CLEANED: AtomicUsize = AtomicUsize::new(0);
    static SLOT: AtomicUsize = AtomicUsize::new(0);
    extern "C-unwind" fn dealloc(_: *mut c_void, _: *const c_char) {
        WEAK_AT_DEALLOC.store(super::objc_loadWeakRetained(SLOT.load(Ordering::Acquire) as *mut *mut c_void) as usize, Ordering::Release);
    }
    /// What the compiler writes for a class with a weak variable.
    extern "C-unwind" fn cxx_destruct(o: *mut c_void, _: *const c_char) {
        super::objc_destroyWeak(unsafe { (o as *mut *mut c_void).add(1) });
        CLEANED.fetch_add(1, Ordering::AcqRel);
    }
    #[test]
    fn an_object_lets_go_of_what_is_in_it() {
        let plain = objc_allocateClassPair(std::ptr::null(), c"ObuntuTeardownPlain".as_ptr(), 0);
        objc_registerClassPair(plain);
        let c = objc_allocateClassPair(std::ptr::null(), c"ObuntuTeardown".as_ptr(), 0);
        crate::ivar::class_addIvar(c, c"_other".as_ptr(), 8, 3, c"@".as_ptr());
        class_addMethod(c, intern_sel("dealloc"), dealloc as *const c_void, std::ptr::null());
        class_addMethod(c, intern_sel(".cxx_destruct"), cxx_destruct as *const c_void, std::ptr::null());
        objc_registerClassPair(c);
        let (mut slot, target) = (std::ptr::null_mut(), crate::runtime::class_createInstance(plain, 0));
        let o = crate::runtime::class_createInstance(c, 0);
        super::objc_initWeak(unsafe { (o as *mut *mut c_void).add(1) }, target);
        super::objc_initWeak(&mut slot, o);
        SLOT.store(&raw mut slot as usize, Ordering::Release);
        objc_release(o);
        assert_eq!((WEAK_AT_DEALLOC.load(Ordering::Acquire), CLEANED.load(Ordering::Acquire), slot as usize), (0, 1, 0));
        // Its variable is not a reference any more, so this writes to nothing that was freed.
        assert!(super::weak_table().lock().unwrap().obj_to_slots.get(&(target as usize)).is_none());
        objc_release(target);
    }
}
