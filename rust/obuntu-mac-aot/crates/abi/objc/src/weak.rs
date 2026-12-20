//! Objective-C zeroing weak reference table (`objc_initWeak`, `objc_storeWeak`, `objc_loadWeakRetained`, `objc_destroyWeak`).

use crate::runtime::{is_tagged_pointer, objc_autorelease, objc_retain};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

struct WeakTable {
    /// weak slot pointer -> target object pointer
    slot_to_obj: HashMap<usize, usize>,
    /// target object pointer -> list of weak slot pointers
    obj_to_slots: HashMap<usize, Vec<usize>>,
}

static WEAK_TABLE: OnceLock<Mutex<WeakTable>> = OnceLock::new();

fn weak_table() -> &'static Mutex<WeakTable> {
    WEAK_TABLE.get_or_init(|| {
        Mutex::new(WeakTable {
            slot_to_obj: HashMap::new(),
            obj_to_slots: HashMap::new(),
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
    let slots = {
        let mut tbl = weak_table().lock().unwrap();
        let list = tbl.obj_to_slots.remove(&(object as usize)).unwrap_or_default();
        for &slot in &list {
            tbl.slot_to_obj.remove(&slot);
        }
        list
    };
    for slot in slots {
        unsafe {
            *(slot as *mut *mut c_void) = std::ptr::null_mut();
        }
    }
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
    if !val.is_null() && !is_tagged_pointer(val) {
        register_slot_locked(&mut tbl, slot, val as usize);
    }
    unsafe {
        *location = val;
    }
    val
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
    objc_retain(obj)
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
