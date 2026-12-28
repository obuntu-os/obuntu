//! Objective-C Associated Objects (`objc_setAssociatedObject`, `objc_getAssociatedObject`, `objc_removeAssociatedObjects`).

use crate::runtime::{objc_autorelease, objc_msgSend, objc_release, objc_retain};
use crate::selector::intern_sel;
use obuntu_abi_darwin::fast::HashMap;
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
    ASSOC_TABLE.get_or_init(|| RwLock::new(HashMap::default()))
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

#[inline]
fn policy_atomic(policy: usize) -> bool {
    matches!(policy, OBJC_ASSOCIATION_RETAIN | OBJC_ASSOCIATION_COPY)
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
    let (val, should_autorelease) = {
        let tbl = assoc_table().read().unwrap();
        match tbl.get(&(object as usize)).and_then(|m| m.get(&(key as usize))).copied() {
            Some(entry) if entry.value != 0 => {
                let ptr = entry.value as *mut c_void;
                if policy_atomic(entry.policy) {
                    (objc_retain(ptr), true)
                } else {
                    (ptr, false)
                }
            }
            _ => (std::ptr::null_mut(), false),
        }
    };
    if should_autorelease && !val.is_null() {
        objc_autorelease(val)
    } else {
        val
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{
        is_objc_deallocating, objc_alloc_init, objc_autoreleasePoolPop, objc_autoreleasePoolPush,
        objc_getClass,
    };

    #[test]
    fn atomic_associated_object_stays_alive_across_removal_until_pool_pop() {
        let ns_obj = objc_getClass(c"NSObject".as_ptr());
        let host = objc_alloc_init(ns_obj);
        let value = objc_alloc_init(ns_obj);
        let key: u8 = 0;

        objc_setAssociatedObject(host, (&key as *const u8).cast(), value, OBJC_ASSOCIATION_RETAIN);
        // Drop our own strong ref; only the association keeps `value` alive.
        objc_release(value);

        let pool = objc_autoreleasePoolPush();
        let got = objc_getAssociatedObject(host, (&key as *const u8).cast());
        assert_eq!(got, value);
        // Clearing the association while `got` is in the autorelease pool must not free `got`.
        objc_setAssociatedObject(host, (&key as *const u8).cast(), std::ptr::null_mut(), OBJC_ASSOCIATION_ASSIGN);
        assert!(!is_objc_deallocating(got));
        // Retaining `got` succeeds because the pool still holds a live reference.
        objc_retain(got);
        objc_autoreleasePoolPop(pool);
        assert!(!is_objc_deallocating(got));
        objc_release(got);
        objc_release(host);
    }
}
