//! Metadata-driven bridging of in-memory Swift values to Objective-C objects.
//!
//! Swift collections store their elements inline with the element type's stride, so a
//! `[String: Any]` keeps 16-byte `String` keys and 32-byte `Any` existential values. Bridging
//! must therefore walk storage by the real metadata stride and convert each element according
//! to its type (existential unwrapping, `Optional.none` -> `NSNull`, nested collections).

use crate::metadata::{
    is_valid_user_ptr, lookup_existential_info, metadata_stride, metadata_vwt, optional_elem_meta,
    optional_is_none, KIND_EXISTENTIAL, KIND_OPTIONAL,
};
use crate::stdlib::{stdlib_types, swift_bridge_anything_to_objc};
use obuntu_abi_foundation::collections::{nsarray_from_vec, nsdict_from_pairs};
use obuntu_abi_objc::runtime::{
    is_objc_instance, objc_getClass, objc_msgSend, objc_release, objc_retain,
};
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::c_void;

/// Inline buffer of an opaque existential container (`Any`, `any P`): three words.
const EXISTENTIAL_INLINE_BYTES: usize = 24;
/// `ValueWitnessFlags::IsNonInline`.
const VWF_IS_NON_INLINE: u32 = 0x0002_0000;
/// `ValueWitnessFlags::AlignmentMask`.
const VWF_ALIGN_MASK: u32 = 0xff;
/// Heap-object header (isa + refcount) preceding a boxed existential payload.
const HEAP_HEADER_BYTES: usize = 16;
/// Upper bound on elements bridged from one collection (guards corrupt counts).
const MAX_BRIDGED_ELEMENTS: usize = 1 << 20;

fn meta_kind(meta: *const c_void) -> usize {
    unsafe { *(meta as *const usize) }
}

fn meta_word(meta: *const c_void, index: usize) -> *const c_void {
    unsafe { *(meta as *const *const c_void).add(index) }
}

/// The singleton `NSNull`, used for `Optional.none` inside bridged collections.
fn ns_null() -> *mut c_void {
    let cls = objc_getClass(c"NSNull".as_ptr()) as *mut c_void;
    objc_retain(objc_msgSend(cls, intern_sel("null"), 0, 0, 0, 0))
}

/// Projects the payload of an opaque existential container to `(value_ptr, dynamic_meta)`.
pub fn project_opaque_existential(container: *const c_void) -> Option<(*const c_void, *const c_void)> {
    let words = container as *const usize;
    let dyn_meta = unsafe { *words.add(3) } as *const c_void;
    if !is_valid_user_ptr(dyn_meta as usize, 8) {
        return None;
    }
    let vwt = metadata_vwt(dyn_meta);
    if vwt.is_null() {
        return Some((container, dyn_meta));
    }
    let (size, flags) = unsafe { ((*vwt).size, (*vwt).flags) };
    if flags & VWF_IS_NON_INLINE == 0 && size <= EXISTENTIAL_INLINE_BYTES {
        return Some((container, dyn_meta));
    }
    let boxed = unsafe { *words };
    if !is_valid_user_ptr(boxed, 8) {
        return None;
    }
    let mask = (flags & VWF_ALIGN_MASK) as usize;
    let offset = (HEAP_HEADER_BYTES + mask) & !mask;
    Some(((boxed + offset) as *const c_void, dyn_meta))
}

fn is_class_existential(meta: *const c_void) -> bool {
    let st = stdlib_types();
    if meta == st.t_any_object_meta {
        return true;
    }
    if meta == st.t_any.meta {
        return false;
    }
    lookup_existential_info(meta).map(|i| i.class_constraint == 0).unwrap_or(false)
}

/// Bridges the Swift value stored at `value` (of type `meta`) to a +1 Objective-C object.
pub extern "C" fn bridge_value_at(value: *const c_void, meta: *const c_void) -> *mut c_void {
    if value.is_null() || !is_valid_user_ptr(meta as usize, 8) {
        return std::ptr::null_mut();
    }
    let st = stdlib_types();
    match meta_kind(meta) {
        KIND_EXISTENTIAL => {
            if is_class_existential(meta) {
                let obj = unsafe { *(value as *const *mut c_void) };
                return if obj.is_null() { ns_null() } else { objc_retain(obj) };
            }
            match project_opaque_existential(value) {
                Some((inner, dyn_meta)) => bridge_value_at(inner, dyn_meta),
                None => ns_null(),
            }
        }
        KIND_OPTIONAL => {
            let elem = optional_elem_meta(meta);
            if elem.is_null() || optional_is_none(value, elem) {
                ns_null()
            } else {
                bridge_value_at(value, elem)
            }
        }
        _ => {
            let desc = meta_word(meta, 1);
            let storage = unsafe { *(value as *const *const c_void) };
            if desc == st.t_array.desc as *const c_void {
                return bridge_array_storage(storage, meta_word(meta, 2));
            }
            if desc == st.t_dict.desc as *const c_void {
                return bridge_dict_storage(storage, meta_word(meta, 2), meta_word(meta, 3));
            }
            if desc == st.t_set.desc as *const c_void {
                return bridge_set_storage(storage, meta_word(meta, 2));
            }
            if meta as u64 == crate::any_hashable::any_hashable_type() {
                let (inner, ty) = crate::any_hashable::project(value as u64);
                return bridge_value_at(inner as *const c_void, ty as *const c_void);
            }
            bridge_foundation_value(value, meta)
                .or_else(|| bridge_through_conformance(value as u64, meta as u64))
                .unwrap_or_else(|| swift_bridge_anything_to_objc(value, meta))
        }
    }
}

/// The Foundation structs that are not references to the object already.
fn bridge_foundation_value(value: *const c_void, meta: *const c_void) -> Option<*mut c_void> {
    use crate::foundation_overlay::{swift_data_bridge_to_objc, swift_date_bridge_to_objc, SwiftData, SwiftDate};
    let is = |name: &str| crate::metadata::lookup_known_mangled_type(name) == Some(meta);
    if is("10Foundation4DateV") {
        return Some(swift_date_bridge_to_objc(unsafe { std::ptr::read(value as *const SwiftDate) }));
    }
    if is("10Foundation4DataV") {
        return Some(swift_data_bridge_to_objc(unsafe { std::ptr::read(value as *const SwiftData) }));
    }
    None
}

/// Bridges through the type's `_ObjectiveCBridgeable` conformance.
fn bridge_through_conformance(value: u64, ty: u64) -> Option<*mut c_void> {
    use crate::rt::{call, conforms, known_protocol, rd64};
    let wt = conforms(ty, known_protocol("s21_ObjectiveCBridgeableP"));
    if wt == 0 {
        return None;
    }
    let slot = crate::stdlib_collections::slot("_$ss21_ObjectiveCBridgeableP09_bridgeToA1C01_A5CTypeQzyFTq");
    Some(call(rd64(wt + 8 * slot as u64), value, 0, &[ty, wt]).ints[0] as *mut c_void)
}

/// Bridges `count` elements laid out from `base` with the stride of `elem_meta`.
fn bridge_elements(base: *const u8, count: usize, elem_meta: *const c_void) -> Vec<*mut c_void> {
    let stride = metadata_stride(elem_meta).max(1);
    (0..count.min(MAX_BRIDGED_ELEMENTS))
        .map(|i| bridge_value_at(unsafe { base.add(i * stride) } as *const c_void, elem_meta))
        .collect()
}

fn release_all(objs: &[*mut c_void]) {
    for &o in objs {
        if !o.is_null() && is_objc_instance(o) {
            objc_release(o);
        }
    }
}

/// `_ContiguousArrayStorage`: header 16 bytes, `count` at +16, capacity at +24, elements at +32.
pub fn bridge_array_storage(storage: *const c_void, elem_meta: *const c_void) -> *mut c_void {
    if !is_valid_user_ptr(storage as usize, 8) || !is_valid_user_ptr(elem_meta as usize, 8) {
        return nsarray_from_vec(Vec::new());
    }
    let raw = storage as *const u8;
    let count = unsafe { *(raw.add(16) as *const usize) };
    let items = bridge_elements(unsafe { raw.add(32) }, count, elem_meta);
    let items: Vec<*mut c_void> = items.into_iter().filter(|p| !p.is_null()).collect();
    let arr = nsarray_from_vec(items.clone());
    release_all(&items);
    arr
}

/// `Dictionary._bridgeToObjectiveC()`.
pub extern "C" fn bridge_dict_storage(
    storage: *const c_void,
    key_meta: *const c_void,
    val_meta: *const c_void,
) -> *mut c_void {
    let table = crate::hash_table::Table::at(storage as u64, key_meta as u64, val_meta as u64, 0);
    let pairs: Vec<_> = table
        .occupied()
        .into_iter()
        .map(|b| {
            let k = bridge_value_at(table.key_at(b) as *const c_void, key_meta);
            (k, bridge_value_at(table.value_at(b) as *const c_void, val_meta))
        })
        .collect();
    let flat: Vec<*mut c_void> = pairs.iter().flat_map(|&(k, v)| [k, v]).collect();
    let dict = nsdict_from_pairs(pairs);
    release_all(&flat);
    dict
}

/// `Set._bridgeToObjectiveC()`.
pub extern "C" fn bridge_set_storage(storage: *const c_void, elem_meta: *const c_void) -> *mut c_void {
    let holder = [storage as u64];
    let elements = crate::hash_table::set_elements(holder.as_ptr() as u64, elem_meta as u64);
    let items: Vec<*mut c_void> = elements.into_iter().map(|e| bridge_value_at(e as *const c_void, elem_meta)).collect();
    let arr = nsarray_from_vec(items.clone());
    release_all(&items);
    let cls = objc_getClass(c"NSSet".as_ptr()) as *mut c_void;
    let set = objc_retain(objc_msgSend(cls, intern_sel("setWithArray:"), arr as usize, 0, 0, 0));
    objc_release(arr);
    set
}
