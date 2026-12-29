//! `@ObservedObject` and `@StateObject`: observable model objects held by views.
//!
//! `ObservedObject<O>` is frozen as `{ _seed: Int; wrappedValue: O }`; `StateObject<O>` as
//! `{ storage: Storage }` with `enum Storage { case initially(() -> O); case
//! object(ObservedObject<O>) }`. A `StateObject` is created once per view position: when
//! the view is linked, its thunk runs (the first time) and the storage becomes `.object`.
//! Any `@Published` change re-evaluates the hosting views.

use crate::swift::Closure;
use crate::types::{closure_t, define, generic, int_t, Layout};
use obuntu_abi_swift::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

pub const OBSERVED_OBJECT: &str = "7SwiftUI14ObservedObjectV";
pub const STATE_OBJECT: &str = "7SwiftUI11StateObjectV";
const STATE_OBJECT_STORAGE: &str = "7SwiftUI11StateObjectV7StorageO";

pub fn define_types() {
    define(OBSERVED_OBJECT, "ObservedObject", Layout::Generic(1, |a| vec![int_t(), a[0]]));
    define(STATE_OBJECT_STORAGE, "Storage", Layout::GenericEnum(1, |a| vec![closure_t(), generic(OBSERVED_OBJECT, a)], 0));
    define(STATE_OBJECT, "StateObject", Layout::Generic(1, |a| vec![generic(STATE_OBJECT_STORAGE, a)]));
    obuntu_abi_swift::combine::set_published_change_observer(crate::host::invalidate_all);
}

fn objects() -> &'static Mutex<HashMap<(u64, Vec<u32>, usize, usize), usize>> {
    static M: OnceLock<Mutex<HashMap<(u64, Vec<u32>, usize, usize), usize>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Gives the `StateObject` at `ptr` its persistent object for this view position.
pub fn link_state_object(host: u64, path: &[u32], owner_meta: usize, offset: usize, ptr: usize) {
    let words = ptr as *mut u64;
    let tag = unsafe { *(ptr as *const u8).add(16) };
    let key = (host, path.to_vec(), owner_meta, offset);
    let existing = objects().lock().unwrap().get(&key).copied();
    let obj = match existing {
        Some(o) => o,
        None if tag == 1 => {
            let o = unsafe { *words.add(1) } as usize;
            crate::swift::retain_object(o);
            objects().lock().unwrap().insert(key, o);
            o
        }
        None => {
            let thunk = Closure::new(unsafe { *words } as usize, unsafe { *words.add(1) } as usize);
            let o = thunk.call(0, &[], &[]).ints[0] as usize;
            objects().lock().unwrap().insert(key, o);
            o
        }
    };
    if tag == 0 {
        crate::swift::release_object(unsafe { *words.add(1) } as usize);
    } else if unsafe { *words.add(1) } as usize == obj {
        return;
    } else {
        crate::swift::release_object(unsafe { *words.add(1) } as usize);
    }
    crate::swift::retain_object(obj);
    unsafe {
        *words = 0;
        *words.add(1) = obj as u64;
        *(ptr as *mut u8).add(16) = 1;
    }
}

/// `ObservedObject(wrappedValue:)` / `(initialValue:)`: the object (owned) → `(0, object)`.
extern "C" fn observed_init(f: &mut SwiftFrame) {
    f.ret2(0, f.arg(0));
}

/// `ObservedObject.projectedValue`: `self` exploded `(seed, object)` → `Wrapper(object)`.
extern "C" fn observed_projected(f: &mut SwiftFrame) {
    crate::swift::retain_object(f.arg(1) as usize);
    f.ret1(f.arg(1));
}

/// `StateObject(wrappedValue:)`: the autoclosure (owned) → `.initially(thunk)`.
extern "C" fn state_object_init(f: &mut SwiftFrame) {
    f.ret4(f.arg(0), f.arg(1), 0, 0);
}

/// The object of a `StateObject` given as `(w0, w1, tag)`.
fn state_object_value(w0: u64, w1: u64, tag: u64) -> u64 {
    if tag as u8 == 1 {
        crate::swift::retain_object(w1 as usize);
        w1
    } else {
        let thunk = Closure::new(w0 as usize, w1 as usize);
        thunk.call(0, &[], &[]).ints[0]
    }
}

/// `StateObject.wrappedValue` getter: `self` exploded `(w0, w1, tag)`.
extern "C" fn state_object_get(f: &mut SwiftFrame) {
    let o = state_object_value(f.arg(0), f.arg(1), f.arg(2));
    f.ret1(o);
}

/// `StateObject.projectedValue`: `ObservedObject.Wrapper` of the object.
extern "C" fn state_object_projected(f: &mut SwiftFrame) {
    let o = state_object_value(f.arg(0), f.arg(1), f.arg(2));
    f.ret1(o);
}

crate::swift_fns! {
    "_$s7SwiftUI14ObservedObjectV12wrappedValueACyxGx_tcfC" => obuntu_sui_obs_init: observed_init,
    "_$s7SwiftUI14ObservedObjectV12initialValueACyxGx_tcfC" => obuntu_sui_obs_init_initial: observed_init,
    "_$s7SwiftUI14ObservedObjectV14projectedValueAC7WrapperVyx_Gvg" => obuntu_sui_obs_projected: observed_projected,
    "_$s7SwiftUI11StateObjectV12wrappedValueACyxGxyXA_tcfC" => obuntu_sui_stobj_init: state_object_init,
    "_$s7SwiftUI11StateObjectV12wrappedValuexvg" => obuntu_sui_stobj_get: state_object_get,
    "_$s7SwiftUI11StateObjectV14projectedValueAA08ObservedD0V7WrapperVyx_Gvg" => obuntu_sui_stobj_projected: state_object_projected,
}
