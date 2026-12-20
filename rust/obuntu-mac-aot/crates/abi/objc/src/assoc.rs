//! Objective-C Associated Objects (`objc_setAssociatedObject`, `objc_getAssociatedObject`, `objc_removeAssociatedObjects`).

use crate::runtime::{objc_msgSend, objc_release, objc_retain};
use crate::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{OnceLock, RwLock};

pub const OBJC_ASSOCIATION_ASSIGN: usize = 0;
pub const OBJC_ASSOCIATION_RETAIN_NONATOMIC: usize = 1;
pub const OBJC_ASSOCIATION_COPY_NONATOMIC: usize = 3;
pub const OBJC_ASSOCIATION_RETAIN: usize = 0o1401; // 0x301
pub const OBJC_ASSOCIATION_COPY: usize = 0o1403; // 0x303

#[derive(Clone, Copy)]
struct AssocEntry {
    value: usize,
    policy: usize,
}

type ObjectAssocMap = HashMap<usize, HashMap<usize, AssocEntry>>;

static ASSOC_TABLE: OnceLock<RwLock<ObjectAssocMap>> = OnceLock::new();

fn assoc_table() -> &'static RwLock<ObjectAssocMap> {
    ASSOC_TABLE.get_or_init(|| RwLock::new(HashMap::new()))
}

#[inline]
fn policy_retains(policy: usize) -> bool {
    matches!(
        policy,
        OBJC_ASSOCIATION_RETAIN_NONATOMIC
            | OBJC_ASSOCIATION_COPY_NONATOMIC
            | OBJC_ASSOCIATION_RETAIN
            | OBJC_ASSOCIATION_COPY
    )
}

#[inline]
fn policy_copies(policy: usize) -> bool {
    matches!(policy, OBJC_ASSOCIATION_COPY_NONATOMIC | OBJC_ASSOCIATION_COPY)
}

fn acquire_value(value: *mut c_void, policy: usize) -> *mut c_void {
    if value.is_null() {
        return std::ptr::null_mut();
    }
    if policy_copies(policy) {
        let copy_sel = intern_sel("copy");
        let copied = objc_msgSend(value, copy_sel, 0, 0, 0, 0);
        if !copied.is_null() {
            return copied;
        }
        return objc_retain(value);
    }
    if policy_retains(policy) {
        return objc_retain(value);
    }
    value
}

pub extern "C" fn objc_setAssociatedObject(
    object: *mut c_void,
    key: *const c_void,
    value: *mut c_void,
    policy: usize,
) {
    if object.is_null() || key.is_null() {
        return;
    }
    let stored = acquire_value(value, policy);
    let old = {
        let mut tbl = assoc_table().write().unwrap();
        let obj_key = object as usize;
        let k = key as usize;
        if stored.is_null() {
            let prev = tbl.get_mut(&obj_key).and_then(|m| m.remove(&k));
            if tbl.get(&obj_key).is_some_and(|m| m.is_empty()) {
                tbl.remove(&obj_key);
            }
            prev
        } else {
            tbl.entry(obj_key)
                .or_default()
                .insert(k, AssocEntry { value: stored as usize, policy })
        }
    };
    if let Some(prev) = old {
        if policy_retains(prev.policy) && prev.value != 0 {
            objc_release(prev.value as *mut c_void);
        }
    }
}

pub extern "C" fn objc_getAssociatedObject(
    object: *const c_void,
    key: *const c_void,
) -> *mut c_void {
    if object.is_null() || key.is_null() {
        return std::ptr::null_mut();
    }
    let tbl = assoc_table().read().unwrap();
    tbl.get(&(object as usize))
        .and_then(|m| m.get(&(key as usize)))
        .map(|e| e.value as *mut c_void)
        .unwrap_or(std::ptr::null_mut())
}

pub extern "C" fn objc_removeAssociatedObjects(object: *mut c_void) {
    if object.is_null() {
        return;
    }
    let removed = {
        let mut tbl = assoc_table().write().unwrap();
        tbl.remove(&(object as usize))
    };
    if let Some(entries) = removed {
        for (_, entry) in entries {
            if policy_retains(entry.policy) && entry.value != 0 {
                objc_release(entry.value as *mut c_void);
            }
        }
    }
}
