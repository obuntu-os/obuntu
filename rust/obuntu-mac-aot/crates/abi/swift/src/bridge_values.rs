//! Metadata-driven bridging of in-memory Swift values to Objective-C objects.
//!
//! Swift collections store their elements inline with the element type's stride, so a
//! `[String: Any]` keeps 16-byte `String` keys and 32-byte `Any` existential values. Bridging
//! must therefore walk storage by the real metadata stride and convert each element according
//! to its type (existential unwrapping, `Optional.none` -> `NSNull`, nested collections).

use crate::metadata::{
    is_valid_user_ptr, lookup_existential_info, metadata_stride, metadata_vwt, optional_elem_meta,
    optional_is_none, KIND_EXISTENTIAL, KIND_EXISTENTIAL_METATYPE, KIND_METATYPE, KIND_OPTIONAL,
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
        KIND_METATYPE | KIND_EXISTENTIAL_METATYPE => {
            let mut cls = unsafe { *(value as *const *mut c_void) };
            if !cls.is_null() && meta_kind(cls as *const c_void) == crate::metadata::KIND_OBJC_CLASS_WRAPPER {
                cls = meta_word(cls as *const c_void, 1) as *mut c_void;
            }
            if cls.is_null() { ns_null() } else { cls }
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
            let ext = crate::stdlib::external_stdlib();
            let storage = unsafe { *(value as *const *const c_void) };
            if desc == st.t_array.desc as *const c_void || (ext.array_desc != 0 && desc as u64 == ext.array_desc) {
                return bridge_array_storage(storage, meta_word(meta, 2));
            }
            if desc == st.t_dict.desc as *const c_void || (ext.dict_desc != 0 && desc as u64 == ext.dict_desc) {
                return bridge_dict_storage(storage, meta_word(meta, 2), meta_word(meta, 3));
            }
            if desc == st.t_set.desc as *const c_void || (ext.set_desc != 0 && desc as u64 == ext.set_desc) {
                return bridge_set_storage(storage, meta_word(meta, 2));
            }
            if meta as u64 == crate::any_hashable::any_hashable_type()
                || (ext.any_hashable_meta != 0 && meta as u64 == ext.any_hashable_meta)
            {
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
    use crate::foundation_overlay::{
        swift_data_bridge_to_objc, swift_date_bridge_to_objc, SwiftData, SwiftDate, SwiftURL,
        SwiftUUID,
    };
    let is = |name: &str| crate::metadata::lookup_known_mangled_type(name) == Some(meta);
    if is("12CoreGraphics7CGFloatV") {
        return Some(obuntu_abi_foundation::collections::nsnumber_double(unsafe { *(value as *const f64) }));
    }
    if is("10Foundation4DateV") {
        return Some(swift_date_bridge_to_objc(unsafe { std::ptr::read(value as *const SwiftDate) }));
    }
    if is("10Foundation4DataV") {
        return Some(swift_data_bridge_to_objc(unsafe { std::ptr::read(value as *const SwiftData) }));
    }
    if is("10Foundation3URLV") {
        let u = unsafe { std::ptr::read(value as *const SwiftURL) };
        return Some(if u.nsurl.is_null() { std::ptr::null_mut() } else { objc_retain(u.nsurl) });
    }
    if is("10Foundation4UUIDV") {
        let u = unsafe { std::ptr::read(value as *const SwiftUUID) };
        let cls = obuntu_abi_objc::runtime::objc_getClass(c"NSUUID".as_ptr()) as *mut c_void;
        let alloc = obuntu_abi_objc::runtime::objc_msgSend(cls, obuntu_abi_objc::selector::intern_sel("alloc"), 0, 0, 0, 0);
        return Some(obuntu_abi_objc::runtime::objc_msgSend(
            alloc,
            obuntu_abi_objc::selector::intern_sel("initWithUUIDBytes:"),
            u.bytes.as_ptr() as usize,
            0,
            0,
            0,
        ));
    }
    if crate::from_objc::object_backed_class(meta as u64).is_some() {
        let obj = unsafe { *(value as *const *mut c_void) };
        return Some(if obj.is_null() { std::ptr::null_mut() } else { objc_retain(obj) });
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
    let fn_ptr = rd64(wt + 8 * slot as u64);
    if fn_ptr < 0x1000 || crate::from_objc::is_host_bridge_witness(fn_ptr) {
        return None;
    }
    Some(call(fn_ptr, value, 0, &[ty, wt]).ints[0] as *mut c_void)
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
    let untagged = ((storage as usize) & !0x4000_0000_0000_0000) as *mut c_void;
    if !is_valid_user_ptr(untagged as usize, 8) {
        return nsarray_from_vec(Vec::new());
    }
    if is_objc_instance(untagged) {
        objc_retain(untagged);
        return untagged;
    }
    if !is_valid_user_ptr(elem_meta as usize, 8) || untagged as *const _ == crate::stdlib::empty_array_storage_ptr() as *const _ {
        return nsarray_from_vec(Vec::new());
    }
    let raw = untagged as *const u8;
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
    let untagged = ((storage as usize) & !0x4000_0000_0000_0000) as *mut c_void;
    if !is_valid_user_ptr(untagged as usize, 8) {
        return nsdict_from_pairs(Vec::new());
    }
    if is_objc_instance(untagged) {
        objc_retain(untagged);
        return untagged;
    }
    if untagged as *const _ == crate::stdlib::empty_dictionary_singleton_ptr() as *const _ {
        return nsdict_from_pairs(Vec::new());
    }
    let table = crate::hash_table::Table::at(untagged as u64, key_meta as u64, val_meta as u64, 0);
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

fn is_mutable_subclass(self_meta: u64, mutable_name: &std::ffi::CStr) -> bool {
    let mcls = objc_getClass(mutable_name.as_ptr()) as usize;
    if mcls == 0 || self_meta < 0x1000 {
        return false;
    }
    let raw = self_meta as usize;
    if raw == mcls {
        return true;
    }
    let resolved = obuntu_abi_objc::macho_init::canonical_objc_class(raw).unwrap_or(raw);
    resolved == mcls
}

/// `NSDictionary.init(dictionaryLiteral elements: (Any, Any)...)`:
/// `arg(0)` = `+1` owned `Array<(Any, Any)>` storage; `self_` = `NSDictionary` (or subclass) metatype.
extern "C" fn body_nsdictionary_literal(f: &mut crate::swiftcc::SwiftFrame) {
    let storage_raw = f.arg(0) as usize;
    let untagged = storage_raw & !0x4000_0000_0000_0000;
    let st = stdlib_types();
    let mut pairs: Vec<(*mut c_void, *mut c_void)> = Vec::new();
    let mut flat: Vec<*mut c_void> = Vec::new();
    if is_valid_user_ptr(untagged, 8)
        && untagged != crate::stdlib::empty_array_storage_ptr() as usize
    {
        let raw = untagged as *const u8;
        let count = unsafe { *(raw.add(16) as *const usize) }.min(MAX_BRIDGED_ELEMENTS);
        let base = unsafe { raw.add(32) };
        pairs.reserve(count);
        flat.reserve(count * 2);
        for i in 0..count {
            let elem = unsafe { base.add(i * 64) };
            let k = bridge_value_at(elem as *const c_void, st.t_any.meta);
            let v = bridge_value_at(unsafe { elem.add(32) } as *const c_void, st.t_any.meta);
            if !k.is_null() && !v.is_null() {
                pairs.push((k, v));
            }
            if !k.is_null() {
                flat.push(k);
            }
            if !v.is_null() {
                flat.push(v);
            }
        }
    }
    let mut dict = nsdict_from_pairs(pairs);
    release_all(&flat);
    if is_mutable_subclass(f.self_, c"NSMutableDictionary") && !dict.is_null() {
        let mut_copy = objc_msgSend(dict, intern_sel("mutableCopy"), 0, 0, 0, 0);
        if !mut_copy.is_null() {
            objc_release(dict);
            dict = mut_copy;
        }
    }
    if storage_raw != 0 {
        crate::heap::swift_bridgeObjectRelease(storage_raw as *mut c_void);
    }
    f.ret1(dict as u64);
}
crate::swift_entry!(obuntu_aot_nsdictionary_literal, body_nsdictionary_literal);

/// `NSArray.init(arrayLiteral elements: Any...)`.
extern "C" fn body_nsarray_literal(f: &mut crate::swiftcc::SwiftFrame) {
    let storage_raw = f.arg(0) as usize;
    let st = stdlib_types();
    let mut arr = bridge_array_storage(storage_raw as *const c_void, st.t_any.meta);
    if is_mutable_subclass(f.self_, c"NSMutableArray") && !arr.is_null() {
        let mut_copy = objc_msgSend(arr, intern_sel("mutableCopy"), 0, 0, 0, 0);
        if !mut_copy.is_null() {
            objc_release(arr);
            arr = mut_copy;
        }
    }
    if storage_raw != 0 {
        crate::heap::swift_bridgeObjectRelease(storage_raw as *mut c_void);
    }
    f.ret1(arr as u64);
}
crate::swift_entry!(obuntu_aot_nsarray_literal, body_nsarray_literal);

/// `NSSet.init(arrayLiteral elements: Any...)`.
extern "C" fn body_nsset_literal(f: &mut crate::swiftcc::SwiftFrame) {
    let storage_raw = f.arg(0) as usize;
    let st = stdlib_types();
    let arr = bridge_array_storage(storage_raw as *const c_void, st.t_any.meta);
    let cls_name = if is_mutable_subclass(f.self_, c"NSMutableSet") {
        c"NSMutableSet"
    } else {
        c"NSSet"
    };
    let cls = objc_getClass(cls_name.as_ptr()) as *mut c_void;
    let set = objc_retain(objc_msgSend(cls, intern_sel("setWithArray:"), arr as usize, 0, 0, 0));
    objc_release(arr);
    if storage_raw != 0 {
        crate::heap::swift_bridgeObjectRelease(storage_raw as *mut c_void);
    }
    f.ret1(set as u64);
}
crate::swift_entry!(obuntu_aot_nsset_literal, body_nsset_literal);

pub fn register_literal_symbols(syms: &mut std::collections::HashMap<&'static str, usize>) {
    syms.insert(
        "_$sSo12NSDictionaryC10FoundationE17dictionaryLiteralAByp_yptd_tcfC",
        crate::swift_entry_addr!(obuntu_aot_nsdictionary_literal),
    );
    syms.insert(
        "_$sSo7NSArrayC10FoundationE12arrayLiteralABypd_tcfC",
        crate::swift_entry_addr!(obuntu_aot_nsarray_literal),
    );
    syms.insert(
        "_$sSo5NSSetC10FoundationE12arrayLiteralABypd_tcfC",
        crate::swift_entry_addr!(obuntu_aot_nsset_literal),
    );
}

#[cfg(test)]
mod literal_tests {
    use super::*;
    use crate::stdlib::SwiftString;

    #[test]
    fn nsdictionary_literal_bridges_any_pairs() {
        obuntu_abi_foundation::init_foundation_classes();
        let st = stdlib_types();
        // Build a synthetic _ContiguousArrayStorage<(Any, Any)> with 1 entry ("k": 42).
        let mut storage = vec![0u64; 4 + 8];
        storage[2] = 1; // count = 1
        storage[3] = 2; // capacity
        let key_str = SwiftString::from_bytes(b"hello");
        storage[4] = key_str.count_and_flags;
        storage[5] = key_str.object;
        storage[6] = 0;
        storage[7] = st.t_string.meta as u64;
        storage[8] = 42;
        storage[9] = 0;
        storage[10] = 0;
        storage[11] = st.t_int.meta as u64;

        let mut frame = crate::swiftcc::SwiftFrame {
            gpr: [storage.as_ptr() as u64, 0, 0, 0, 0, 0],
            self_: objc_getClass(c"NSDictionary".as_ptr()) as u64,
            ..Default::default()
        };
        body_nsdictionary_literal(&mut frame);
        let dict = frame.ret[0] as *mut c_void;
        assert!(!dict.is_null());
        let count = objc_msgSend(dict, intern_sel("count"), 0, 0, 0, 0) as usize;
        assert_eq!(count, 1);
        let k = obuntu_abi_foundation::strings::nsstring_from_str("hello");
        let v = objc_msgSend(dict, intern_sel("objectForKey:"), k as usize, 0, 0, 0);
        assert!(!v.is_null());
        let n = objc_msgSend(v, intern_sel("integerValue"), 0, 0, 0, 0) as isize;
        assert_eq!(n, 42);
        objc_release(k);
        objc_release(dict);
    }
}
