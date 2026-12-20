//! Foundation collection classes: `NSArray`/`NSMutableArray`, `NSDictionary`/`NSMutableDictionary`,
//! `NSSet`/`NSMutableSet` (with `NSNumber`/`NSData` re-exported from `values`).

pub use crate::values::{
    ns_const_double_number_class, ns_const_int_number_class, ns_data_class, ns_mdata_class,
    ns_number_class, nsdata_from_bytes, nsdata_to_vec, nsnumber_bool, nsnumber_double,
    nsnumber_int, nsnumber_to_val, NumberVal,
};

use crate::payload::{
    add_class_method, add_method, alloc_with_payload, define_class, objc_objects_equal,
    payload_init_if_null, payload_ref, pin_immortal,
};
use crate::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::blocks::BlockLiteral;
use obuntu_abi_objc::runtime::{
    is_objc_instance, objc_opt_isKindOfClass, objc_release, objc_retain, object_getClass, ObjcClass,
};
use std::ffi::{c_char, c_void};
use std::sync::{Mutex, OnceLock};

static NS_ARRAY_CLS: OnceLock<usize> = OnceLock::new();
static NS_MARRAY_CLS: OnceLock<usize> = OnceLock::new();
static NS_CONST_ARRAY_CLS: OnceLock<usize> = OnceLock::new();
static NS_DICT_CLS: OnceLock<usize> = OnceLock::new();
static NS_MDICT_CLS: OnceLock<usize> = OnceLock::new();
static NS_CONST_DICT_CLS: OnceLock<usize> = OnceLock::new();
static NS_SET_CLS: OnceLock<usize> = OnceLock::new();
static NS_MSET_CLS: OnceLock<usize> = OnceLock::new();

static NS_ARRAY0_SINGLETON: OnceLock<usize> = OnceLock::new();
static NS_DICT0_SINGLETON: OnceLock<usize> = OnceLock::new();

pub fn ns_array_class() -> *const ObjcClass { *NS_ARRAY_CLS.get().unwrap() as *const ObjcClass }
pub fn ns_marray_class() -> *const ObjcClass { *NS_MARRAY_CLS.get().unwrap() as *const ObjcClass }
pub fn ns_const_array_class() -> *const ObjcClass {
    NS_CONST_ARRAY_CLS.get().copied().unwrap_or(0) as *const ObjcClass
}
pub fn ns_dict_class() -> *const ObjcClass { *NS_DICT_CLS.get().unwrap() as *const ObjcClass }
pub fn ns_mdict_class() -> *const ObjcClass { *NS_MDICT_CLS.get().unwrap() as *const ObjcClass }
pub fn ns_const_dict_class() -> *const ObjcClass {
    NS_CONST_DICT_CLS.get().copied().unwrap_or(0) as *const ObjcClass
}
pub fn ns_set_class() -> *const ObjcClass { *NS_SET_CLS.get().unwrap() as *const ObjcClass }

/// Immortal empty `NSArray` singleton backing `___NSArray0__struct`.
pub fn ns_array0_singleton() -> *mut c_void {
    *NS_ARRAY0_SINGLETON.get_or_init(|| {
        pin_immortal(alloc_with_payload(ns_array_class(), ArrayPayload::default())) as usize
    }) as *mut c_void
}

/// Immortal empty `NSDictionary` singleton backing `___NSDictionary0__struct`.
pub fn ns_dict0_singleton() -> *mut c_void {
    *NS_DICT0_SINGLETON.get_or_init(|| {
        pin_immortal(alloc_with_payload(ns_dict_class(), DictPayload::default())) as usize
    }) as *mut c_void
}

// --- NSArray / NSMutableArray ---

#[derive(Default)]
pub struct ArrayPayload(pub Mutex<Vec<usize>>);

impl Drop for ArrayPayload {
    fn drop(&mut self) {
        for ptr in self.0.get_mut().unwrap().drain(..) {
            objc_release(ptr as *mut c_void);
        }
    }
}

pub fn nsarray_from_vec(items: Vec<*mut c_void>) -> *mut c_void {
    let retained: Vec<usize> = items.into_iter().map(|p| objc_retain(p) as usize).collect();
    alloc_with_payload(ns_array_class(), ArrayPayload(Mutex::new(retained)))
}

pub fn nsmutablearray_from_vec(items: Vec<*mut c_void>) -> *mut c_void {
    let retained: Vec<usize> = items.into_iter().map(|p| objc_retain(p) as usize).collect();
    alloc_with_payload(ns_marray_class(), ArrayPayload(Mutex::new(retained)))
}

/// Read Clang-emitted static `NSConstantArray` (`{ Class isa; NSUInteger count; id *objects; }`).
fn static_const_array_slice(obj: *const c_void) -> Option<&'static [*mut c_void]> {
    let addr = obj as usize;
    if addr < 0x1000 || (addr & 7) != 0 || is_objc_instance(obj) {
        return None;
    }
    let cls = object_getClass(obj);
    if cls.is_null() || cls != ns_const_array_class() {
        return None;
    }
    let count = unsafe { *((addr + 8) as *const usize) };
    let objs = unsafe { *((addr + 16) as *const *const *mut c_void) };
    if count == 0 || objs.is_null() {
        Some(&[])
    } else if count <= 1_000_000 {
        Some(unsafe { std::slice::from_raw_parts(objs, count) })
    } else {
        None
    }
}

pub fn nsarray_to_vec(obj: *const c_void) -> Option<Vec<*mut c_void>> {
    let addr = obj as usize;
    if addr < 0x1000 || (addr & 7) != 0 {
        return None;
    }
    let cls = NS_ARRAY_CLS.get().copied().unwrap_or(0) as *const ObjcClass;
    if cls.is_null() || !objc_opt_isKindOfClass(obj, cls) {
        return None;
    }
    if let Some(a) = unsafe { payload_ref::<ArrayPayload>(obj) } {
        return Some(a.0.lock().unwrap().iter().map(|&p| p as *mut c_void).collect());
    }
    if let Some(slice) = static_const_array_slice(obj) {
        return Some(slice.to_vec());
    }
    None
}

pub fn nsmutabledict_empty() -> *mut c_void {
    alloc_with_payload(*NS_MDICT_CLS.get().unwrap() as *const ObjcClass, DictPayload::default())
}

pub fn nsmutabledict_from_pairs(pairs: Vec<(*mut c_void, *mut c_void)>) -> *mut c_void {
    let entries: Vec<(usize, usize)> = pairs
        .into_iter()
        .map(|(k, v)| (objc_retain(k) as usize, objc_retain(v) as usize))
        .collect();
    alloc_with_payload(ns_mdict_class(), DictPayload(Mutex::new(entries)))
}

extern "C" fn arr_cls_empty(cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    alloc_with_payload(cls, ArrayPayload::default())
}
extern "C" fn arr_cls_with_obj(cls: *const ObjcClass, _sel: *const c_char, obj: *mut c_void) -> *mut c_void {
    let v = if obj.is_null() { Vec::new() } else { vec![objc_retain(obj) as usize] };
    alloc_with_payload(cls, ArrayPayload(Mutex::new(v)))
}
extern "C" fn arr_cls_with_objs_count(cls: *const ObjcClass, _sel: *const c_char, objs: *const *mut c_void, count: usize) -> *mut c_void {
    let mut v = Vec::with_capacity(count);
    if !objs.is_null() {
        for i in 0..count {
            let p = unsafe { *objs.add(i) };
            if !p.is_null() { v.push(objc_retain(p) as usize); }
        }
    }
    alloc_with_payload(cls, ArrayPayload(Mutex::new(v)))
}
extern "C" fn arr_cls_with_array(cls: *const ObjcClass, _sel: *const c_char, other: *const c_void) -> *mut c_void {
    let v: Vec<usize> = nsarray_to_vec(other)
        .unwrap_or_default()
        .into_iter()
        .map(|p| objc_retain(p) as usize)
        .collect();
    alloc_with_payload(cls, ArrayPayload(Mutex::new(v)))
}
#[allow(clippy::too_many_arguments)]
extern "C" fn arr_cls_with_objects(
    cls: *const ObjcClass,
    _sel: *const c_char,
    o0: *mut c_void,
    o1: *mut c_void,
    o2: *mut c_void,
    o3: *mut c_void,
    o4: *mut c_void,
    o5: *mut c_void,
    o6: *mut c_void,
    o7: *mut c_void,
    o8: *mut c_void,
    o9: *mut c_void,
    o10: *mut c_void,
    o11: *mut c_void,
) -> *mut c_void {
    let mut v = Vec::new();
    for p in [o0, o1, o2, o3, o4, o5, o6, o7, o8, o9, o10, o11] {
        if (p as usize) < 0x1000 {
            break;
        }
        v.push(objc_retain(p) as usize);
    }
    alloc_with_payload(cls, ArrayPayload(Mutex::new(v)))
}
extern "C" fn arr_adding_object(obj: *const c_void, _sel: *const c_char, item: *mut c_void) -> *mut c_void {
    let mut items = nsarray_to_vec(obj).unwrap_or_default();
    if !item.is_null() {
        items.push(item);
    }
    nsarray_from_vec(items)
}
extern "C" fn arr_adding_objects_from_array(obj: *const c_void, _sel: *const c_char, other: *const c_void) -> *mut c_void {
    let mut items = nsarray_to_vec(obj).unwrap_or_default();
    if let Some(more) = nsarray_to_vec(other) {
        items.extend(more);
    }
    nsarray_from_vec(items)
}
extern "C" fn arr_enumerate_block(obj: *const c_void, _sel: *const c_char, block: *mut c_void) {
    if (block as usize) < 0x1000 {
        return;
    }
    let invoke = unsafe { (*(block as *const BlockLiteral)).invoke };
    if (invoke as usize) < 0x1000 {
        return;
    }
    let Some(items) = nsarray_to_vec(obj) else { return };
    let f: extern "C" fn(*mut c_void, *mut c_void, usize, *mut u8) = unsafe { std::mem::transmute(invoke) };
    let mut stop: u8 = 0;
    for (idx, item) in items.into_iter().enumerate() {
        f(block, item, idx, &mut stop);
        if stop != 0 {
            break;
        }
    }
}
extern "C" fn arr_init(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let _ = unsafe { payload_init_if_null::<ArrayPayload>(obj) };
    obj
}
extern "C" fn arr_count(obj: *const c_void, _sel: *const c_char) -> usize {
    if let Some(a) = unsafe { payload_ref::<ArrayPayload>(obj) } {
        return a.0.lock().unwrap().len();
    }
    if let Some(slice) = static_const_array_slice(obj) {
        return slice.len();
    }
    obuntu_abi_darwin::cf::cf_array_get_count(obj).max(0) as usize
}
extern "C" fn arr_object_at(obj: *const c_void, _sel: *const c_char, idx: usize) -> *mut c_void {
    if let Some(a) = unsafe { payload_ref::<ArrayPayload>(obj) } {
        return a.0.lock().unwrap().get(idx).copied().unwrap_or(0) as *mut c_void;
    }
    if let Some(slice) = static_const_array_slice(obj) {
        return slice.get(idx).copied().unwrap_or(std::ptr::null_mut());
    }
    obuntu_abi_darwin::cf::cf_array_get_value_at_index(obj, idx as isize) as *mut c_void
}
extern "C" fn arr_first(obj: *const c_void, sel: *const c_char) -> *mut c_void {
    if arr_count(obj, sel) == 0 { std::ptr::null_mut() } else { arr_object_at(obj, sel, 0) }
}
extern "C" fn arr_last(obj: *const c_void, sel: *const c_char) -> *mut c_void {
    let n = arr_count(obj, sel);
    if n == 0 { std::ptr::null_mut() } else { arr_object_at(obj, sel, n - 1) }
}
extern "C" fn arr_contains(obj: *const c_void, _sel: *const c_char, target: *mut c_void) -> bool {
    if let Some(a) = unsafe { payload_ref::<ArrayPayload>(obj) } {
        let items: Vec<usize> = a.0.lock().unwrap().clone();
        return items.into_iter().any(|p| objc_objects_equal(p as *mut c_void, target));
    }
    if let Some(slice) = static_const_array_slice(obj) {
        return slice.iter().any(|&p| objc_objects_equal(p, target));
    }
    false
}
extern "C" fn arr_index_of(obj: *const c_void, _sel: *const c_char, target: *mut c_void) -> usize {
    if let Some(a) = unsafe { payload_ref::<ArrayPayload>(obj) } {
        let items: Vec<usize> = a.0.lock().unwrap().clone();
        return items.into_iter().position(|p| objc_objects_equal(p as *mut c_void, target)).unwrap_or(usize::MAX);
    }
    if let Some(slice) = static_const_array_slice(obj) {
        return slice.iter().position(|&p| objc_objects_equal(p, target)).unwrap_or(usize::MAX);
    }
    usize::MAX
}
extern "C" fn arr_mutable_copy(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsmutablearray_from_vec(nsarray_to_vec(obj).unwrap_or_default())
}
extern "C" fn arr_add(obj: *mut c_void, _sel: *const c_char, item: *mut c_void) {
    if item.is_null() { return; }
    if let Some(a) = unsafe { payload_ref::<ArrayPayload>(obj) } {
        a.0.lock().unwrap().push(objc_retain(item) as usize);
    }
}
extern "C" fn arr_insert_at(obj: *mut c_void, _sel: *const c_char, item: *mut c_void, idx: usize) {
    if item.is_null() { return; }
    if let Some(a) = unsafe { payload_ref::<ArrayPayload>(obj) } {
        let mut g = a.0.lock().unwrap();
        let pos = idx.min(g.len());
        g.insert(pos, objc_retain(item) as usize);
    }
}
extern "C" fn arr_remove_at(obj: *mut c_void, _sel: *const c_char, idx: usize) {
    if let Some(a) = unsafe { payload_ref::<ArrayPayload>(obj) } {
        let removed = {
            let mut g = a.0.lock().unwrap();
            if idx < g.len() { Some(g.remove(idx)) } else { None }
        };
        if let Some(p) = removed { objc_release(p as *mut c_void); }
    }
}
extern "C" fn arr_remove_last(obj: *mut c_void, _sel: *const c_char) {
    if let Some(a) = unsafe { payload_ref::<ArrayPayload>(obj) } {
        if let Some(p) = a.0.lock().unwrap().pop() { objc_release(p as *mut c_void); }
    }
}
extern "C" fn arr_remove_all(obj: *mut c_void, _sel: *const c_char) {
    if let Some(a) = unsafe { payload_ref::<ArrayPayload>(obj) } {
        let old: Vec<usize> = a.0.lock().unwrap().drain(..).collect();
        for p in old { objc_release(p as *mut c_void); }
    }
}

// --- NSDictionary / NSMutableDictionary ---

#[derive(Default)]
pub struct DictPayload(pub Mutex<Vec<(usize, usize)>>);

impl Drop for DictPayload {
    fn drop(&mut self) {
        for (k, v) in self.0.get_mut().unwrap().drain(..) {
            objc_release(k as *mut c_void);
            objc_release(v as *mut c_void);
        }
    }
}

pub fn nsdict_from_pairs(pairs: Vec<(*mut c_void, *mut c_void)>) -> *mut c_void {
    let entries: Vec<(usize, usize)> = pairs
        .into_iter()
        .map(|(k, v)| (objc_retain(k) as usize, objc_retain(v) as usize))
        .collect();
    alloc_with_payload(ns_dict_class(), DictPayload(Mutex::new(entries)))
}

extern "C" fn dict_cls_empty(cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    alloc_with_payload(cls, DictPayload::default())
}
extern "C" fn dict_cls_with_obj_key(cls: *const ObjcClass, _sel: *const c_char, val: *mut c_void, key: *mut c_void) -> *mut c_void {
    let v = if val.is_null() || key.is_null() {
        Vec::new()
    } else {
        vec![(objc_retain(key) as usize, objc_retain(val) as usize)]
    };
    alloc_with_payload(cls, DictPayload(Mutex::new(v)))
}
extern "C" fn dict_cls_with_objs_keys_count(
    cls: *const ObjcClass,
    _sel: *const c_char,
    vals: *const *mut c_void,
    keys: *const *mut c_void,
    count: usize,
) -> *mut c_void {
    let mut v = Vec::with_capacity(count.min(65536));
    if !vals.is_null() && !keys.is_null() {
        for i in 0..count.min(65536) {
            let k = unsafe { *keys.add(i) };
            let val = unsafe { *vals.add(i) };
            if !k.is_null() && !val.is_null() {
                v.push((objc_retain(k) as usize, objc_retain(val) as usize));
            }
        }
    }
    alloc_with_payload(cls, DictPayload(Mutex::new(v)))
}
/// Read Clang-emitted static `NSConstantDictionary`
/// (`{ Class isa; NSUInteger options; NSUInteger count; id *keys; id *objects; }`).
fn static_const_dict_slices(obj: *const c_void) -> Option<(&'static [*mut c_void], &'static [*mut c_void])> {
    let addr = obj as usize;
    if addr < 0x1000 || (addr & 7) != 0 || is_objc_instance(obj) {
        return None;
    }
    let cls = object_getClass(obj);
    if cls.is_null() || cls != ns_const_dict_class() {
        return None;
    }
    let count = unsafe { *((addr + 16) as *const usize) };
    let keys = unsafe { *((addr + 24) as *const *const *mut c_void) };
    let vals = unsafe { *((addr + 32) as *const *const *mut c_void) };
    if count == 0 || keys.is_null() || vals.is_null() {
        Some((&[], &[]))
    } else if count <= 1_000_000 {
        unsafe { Some((std::slice::from_raw_parts(keys, count), std::slice::from_raw_parts(vals, count))) }
    } else {
        None
    }
}

pub fn nsdict_to_pairs(obj: *const c_void) -> Option<Vec<(*mut c_void, *mut c_void)>> {
    let addr = obj as usize;
    if addr < 0x1000 || (addr & 7) != 0 {
        return None;
    }
    let cls = NS_DICT_CLS.get().copied().unwrap_or(0) as *const ObjcClass;
    if cls.is_null() || !objc_opt_isKindOfClass(obj, cls) {
        return None;
    }
    if let Some(d) = unsafe { payload_ref::<DictPayload>(obj) } {
        return Some(
            d.0.lock()
                .unwrap()
                .iter()
                .map(|&(k, v)| (k as *mut c_void, v as *mut c_void))
                .collect(),
        );
    }
    if let Some((keys, vals)) = static_const_dict_slices(obj) {
        return Some(keys.iter().copied().zip(vals.iter().copied()).collect());
    }
    None
}

extern "C" fn dict_init(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let _ = unsafe { payload_init_if_null::<DictPayload>(obj) };
    obj
}
extern "C" fn dict_count(obj: *const c_void, _sel: *const c_char) -> usize {
    if let Some(d) = unsafe { payload_ref::<DictPayload>(obj) } {
        return d.0.lock().unwrap().len();
    }
    static_const_dict_slices(obj).map(|(k, _)| k.len()).unwrap_or(0)
}
extern "C" fn dict_object_for_key(obj: *const c_void, _sel: *const c_char, key: *mut c_void) -> *mut c_void {
    if let Some(d) = unsafe { payload_ref::<DictPayload>(obj) } {
        let snap: Vec<(usize, usize)> = d.0.lock().unwrap().clone();
        return snap
            .into_iter()
            .find(|&(k, _)| objc_objects_equal(k as *mut c_void, key))
            .map(|(_, v)| v as *mut c_void)
            .unwrap_or(std::ptr::null_mut());
    }
    if let Some((keys, vals)) = static_const_dict_slices(obj) {
        for (&k, &v) in keys.iter().zip(vals.iter()) {
            if objc_objects_equal(k, key) {
                return v;
            }
        }
    }
    std::ptr::null_mut()
}
extern "C" fn dict_all_keys(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let keys: Vec<*mut c_void> = nsdict_to_pairs(obj)
        .map(|pairs| pairs.into_iter().map(|(k, _)| k).collect())
        .unwrap_or_default();
    nsarray_from_vec(keys)
}
extern "C" fn dict_all_values(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let vals: Vec<*mut c_void> = nsdict_to_pairs(obj)
        .map(|pairs| pairs.into_iter().map(|(_, v)| v).collect())
        .unwrap_or_default();
    nsarray_from_vec(vals)
}
extern "C" fn dict_mutable_copy(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsmutabledict_from_pairs(nsdict_to_pairs(obj).unwrap_or_default())
}
extern "C" fn dict_set_obj_for_key(obj: *mut c_void, _sel: *const c_char, val: *mut c_void, key: *mut c_void) {
    if key.is_null() { return; }
    if val.is_null() { dict_remove_key(obj, _sel, key); return; }
    let Some(d) = (unsafe { payload_ref::<DictPayload>(obj) }) else { return };
    let snap: Vec<(usize, usize)> = d.0.lock().unwrap().clone();
    let existing_idx = snap.iter().position(|&(k, _)| objc_objects_equal(k as *mut c_void, key));
    let old_val = {
        let mut g = d.0.lock().unwrap();
        if let Some(i) = existing_idx.filter(|&i| i < g.len()) {
            let prev = g[i].1;
            g[i].1 = objc_retain(val) as usize;
            Some(prev)
        } else {
            g.push((objc_retain(key) as usize, objc_retain(val) as usize));
            None
        }
    };
    if let Some(prev) = old_val { objc_release(prev as *mut c_void); }
}
extern "C" fn dict_remove_key(obj: *mut c_void, _sel: *const c_char, key: *mut c_void) {
    let Some(d) = (unsafe { payload_ref::<DictPayload>(obj) }) else { return };
    let snap: Vec<(usize, usize)> = d.0.lock().unwrap().clone();
    if let Some(i) = snap.iter().position(|&(k, _)| objc_objects_equal(k as *mut c_void, key)) {
        let removed = {
            let mut g = d.0.lock().unwrap();
            if i < g.len() { Some(g.remove(i)) } else { None }
        };
        if let Some((k, v)) = removed {
            objc_release(k as *mut c_void);
            objc_release(v as *mut c_void);
        }
    }
}
extern "C" fn dict_remove_all(obj: *mut c_void, _sel: *const c_char) {
    if let Some(d) = unsafe { payload_ref::<DictPayload>(obj) } {
        let old: Vec<(usize, usize)> = d.0.lock().unwrap().drain(..).collect();
        for (k, v) in old { objc_release(k as *mut c_void); objc_release(v as *mut c_void); }
    }
}
extern "C" fn dict_add_entries_from_dict(obj: *mut c_void, sel: *const c_char, other: *const c_void) {
    let Some(pairs) = nsdict_to_pairs(other) else { return };
    for (k, v) in pairs {
        dict_set_obj_for_key(obj, sel, v, k);
    }
}
extern "C" fn dict_enumerate_keys_and_objects(obj: *const c_void, _sel: *const c_char, block: *mut c_void) {
    if (block as usize) < 0x1000 {
        return;
    }
    let invoke = unsafe { (*(block as *const BlockLiteral)).invoke };
    if (invoke as usize) < 0x1000 {
        return;
    }
    let Some(pairs) = nsdict_to_pairs(obj) else { return };
    let f: extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut u8) = unsafe { std::mem::transmute(invoke) };
    let mut stop: u8 = 0;
    for (k, v) in pairs {
        f(block, k, v, &mut stop);
        if stop != 0 {
            break;
        }
    }
}
extern "C" fn dict_enumerate_keys_and_objects_opts(
    obj: *const c_void,
    sel: *const c_char,
    _opts: usize,
    block: *mut c_void,
) {
    dict_enumerate_keys_and_objects(obj, sel, block);
}

// --- NSSet / NSMutableSet ---

fn dedup_retained_items(raw_items: &[*mut c_void]) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::with_capacity(raw_items.len());
    for &p in raw_items {
        if (p as usize) < 0x1000 {
            continue;
        }
        if !out.iter().any(|&existing| objc_objects_equal(existing as *mut c_void, p)) {
            out.push(objc_retain(p) as usize);
        }
    }
    out
}

extern "C" fn set_cls_with_obj(cls: *const ObjcClass, _sel: *const c_char, item: *mut c_void) -> *mut c_void {
    let v = if (item as usize) < 0x1000 { Vec::new() } else { vec![objc_retain(item) as usize] };
    alloc_with_payload(cls, ArrayPayload(Mutex::new(v)))
}
extern "C" fn set_cls_with_array(cls: *const ObjcClass, _sel: *const c_char, arr: *const c_void) -> *mut c_void {
    let items = nsarray_to_vec(arr).unwrap_or_default();
    alloc_with_payload(cls, ArrayPayload(Mutex::new(dedup_retained_items(&items))))
}
extern "C" fn set_cls_with_objs_count(
    cls: *const ObjcClass,
    _sel: *const c_char,
    objs: *const *mut c_void,
    count: usize,
) -> *mut c_void {
    let mut items = Vec::with_capacity(count.min(65536));
    if !objs.is_null() {
        for i in 0..count.min(65536) {
            let p = unsafe { *objs.add(i) };
            if !p.is_null() {
                items.push(p);
            }
        }
    }
    alloc_with_payload(cls, ArrayPayload(Mutex::new(dedup_retained_items(&items))))
}
#[allow(clippy::too_many_arguments)]
extern "C" fn set_cls_with_objects(
    cls: *const ObjcClass,
    _sel: *const c_char,
    o0: *mut c_void,
    o1: *mut c_void,
    o2: *mut c_void,
    o3: *mut c_void,
    o4: *mut c_void,
    o5: *mut c_void,
    o6: *mut c_void,
    o7: *mut c_void,
    o8: *mut c_void,
    o9: *mut c_void,
    o10: *mut c_void,
    o11: *mut c_void,
) -> *mut c_void {
    let mut items = Vec::new();
    for p in [o0, o1, o2, o3, o4, o5, o6, o7, o8, o9, o10, o11] {
        if (p as usize) < 0x1000 {
            break;
        }
        items.push(p);
    }
    alloc_with_payload(cls, ArrayPayload(Mutex::new(dedup_retained_items(&items))))
}
extern "C" fn set_init_with_array(obj: *mut c_void, _sel: *const c_char, arr: *const c_void) -> *mut c_void {
    let items = nsarray_to_vec(arr).unwrap_or_default();
    let deduped = dedup_retained_items(&items);
    if let Some(a) = unsafe { payload_init_if_null::<ArrayPayload>(obj) } {
        let old: Vec<usize> = std::mem::replace(&mut *a.0.lock().unwrap(), deduped);
        for p in old { objc_release(p as *mut c_void); }
        obj
    } else {
        for p in deduped { objc_release(p as *mut c_void); }
        std::ptr::null_mut()
    }
}
extern "C" fn set_enumerate_block(obj: *const c_void, _sel: *const c_char, block: *mut c_void) {
    if (block as usize) < 0x1000 {
        return;
    }
    let invoke = unsafe { (*(block as *const BlockLiteral)).invoke };
    if (invoke as usize) < 0x1000 {
        return;
    }
    let items: Vec<*mut c_void> = unsafe { payload_ref::<ArrayPayload>(obj) }
        .map(|a| a.0.lock().unwrap().iter().map(|&p| p as *mut c_void).collect())
        .unwrap_or_default();
    let f: extern "C" fn(*mut c_void, *mut c_void, *mut u8) = unsafe { std::mem::transmute(invoke) };
    let mut stop: u8 = 0;
    for item in items {
        f(block, item, &mut stop);
        if stop != 0 {
            break;
        }
    }
}
extern "C" fn set_mutable_copy(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let items: Vec<*mut c_void> = unsafe { payload_ref::<ArrayPayload>(obj) }
        .map(|a| a.0.lock().unwrap().iter().map(|&p| p as *mut c_void).collect())
        .unwrap_or_default();
    alloc_with_payload(*NS_MSET_CLS.get().unwrap() as *const ObjcClass, ArrayPayload(Mutex::new(dedup_retained_items(&items))))
}

extern "C" fn set_add(obj: *mut c_void, _sel: *const c_char, item: *mut c_void) {
    if !item.is_null() && !arr_contains(obj, _sel, item) { arr_add(obj, _sel, item); }
}
extern "C" fn set_member(obj: *const c_void, _sel: *const c_char, target: *mut c_void) -> *mut c_void {
    let Some(a) = (unsafe { payload_ref::<ArrayPayload>(obj) }) else { return std::ptr::null_mut() };
    let snap: Vec<usize> = a.0.lock().unwrap().clone();
    snap.into_iter().find(|&p| objc_objects_equal(p as *mut c_void, target)).unwrap_or(0) as *mut c_void
}
extern "C" fn set_all_objects(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let items: Vec<*mut c_void> = unsafe { payload_ref::<ArrayPayload>(obj) }
        .map(|a| a.0.lock().unwrap().iter().map(|&p| p as *mut c_void).collect())
        .unwrap_or_default();
    nsarray_from_vec(items)
}
extern "C" fn set_remove(obj: *mut c_void, _sel: *const c_char, target: *mut c_void) {
    let idx = arr_index_of(obj, _sel, target);
    if idx != usize::MAX { arr_remove_at(obj, _sel, idx); }
}

#[repr(C)]
pub struct NSFastEnumerationState {
    pub state: usize,
    pub items_ptr: *mut *mut c_void,
    pub mutations_ptr: *const usize,
    pub extra: [usize; 5],
}

static FAST_ENUM_MUTATIONS_SENTINEL: usize = 1;

fn fast_enumerate_items(
    items: &[*mut c_void],
    state: *mut NSFastEnumerationState,
    stackbuf: *mut *mut c_void,
    len: usize,
) -> usize {
    if state.is_null() || stackbuf.is_null() || len == 0 {
        return 0;
    }
    let st = unsafe { &mut *state };
    let start = st.state;
    if start >= items.len() {
        return 0;
    }
    let count = (items.len() - start).min(len);
    for (i, &item) in items[start..start + count].iter().enumerate() {
        unsafe { *stackbuf.add(i) = item; }
    }
    st.items_ptr = stackbuf;
    st.mutations_ptr = &FAST_ENUM_MUTATIONS_SENTINEL;
    st.state = start + count;
    count
}

extern "C" fn arr_fast_enum(
    obj: *const c_void,
    _sel: *const c_char,
    state: *mut NSFastEnumerationState,
    stackbuf: *mut *mut c_void,
    len: usize,
) -> usize {
    let items: Vec<*mut c_void> = if let Some(a) = unsafe { payload_ref::<ArrayPayload>(obj) } {
        a.0.lock().unwrap().iter().map(|&p| p as *mut c_void).collect()
    } else if let Some(slice) = static_const_array_slice(obj) {
        slice.to_vec()
    } else {
        Vec::new()
    };
    fast_enumerate_items(&items, state, stackbuf, len)
}

extern "C" fn dict_fast_enum(
    obj: *const c_void,
    _sel: *const c_char,
    state: *mut NSFastEnumerationState,
    stackbuf: *mut *mut c_void,
    len: usize,
) -> usize {
    let keys: Vec<*mut c_void> = nsdict_to_pairs(obj)
        .map(|pairs| pairs.into_iter().map(|(k, _)| k).collect())
        .unwrap_or_default();
    fast_enumerate_items(&keys, state, stackbuf, len)
}

/// Recursively convert a parsed `obuntu_macho::PlistValue` (XML or binary `bplist00`) into
/// live Foundation Objective-C objects (`NSDictionary`, `NSArray`, `NSString`, `NSNumber`, `NSData`).
pub fn plist_value_to_objc(val: &obuntu_macho::PlistValue) -> *mut c_void {
    match val {
        obuntu_macho::PlistValue::String(s) => nsstring_from_str(s),
        obuntu_macho::PlistValue::Integer(n) => nsnumber_int(*n),
        obuntu_macho::PlistValue::Real(r) => nsnumber_double(*r),
        obuntu_macho::PlistValue::Bool(b) => nsnumber_bool(*b),
        obuntu_macho::PlistValue::Data(bytes) => nsdata_from_bytes(bytes),
        obuntu_macho::PlistValue::Array(items) => {
            let objs: Vec<*mut c_void> = items.iter().map(plist_value_to_objc).collect();
            let arr = nsarray_from_vec(objs.clone());
            for p in objs { objc_release(p); }
            arr
        }
        obuntu_macho::PlistValue::Dict(map) => {
            let pairs: Vec<(*mut c_void, *mut c_void)> = map
                .iter()
                .map(|(k, v)| (nsstring_from_str(k), plist_value_to_objc(v)))
                .collect();
            let dict = nsdict_from_pairs(pairs.clone());
            for (k, v) in pairs {
                objc_release(k);
                objc_release(v);
            }
            dict
        }
    }
}

fn plist_dict_entries_from_bytes(bytes: &[u8]) -> Option<Vec<(usize, usize)>> {
    let obuntu_macho::PlistValue::Dict(map) = obuntu_macho::plist::parse_plist(bytes).ok()? else {
        return None;
    };
    Some(
        map.iter()
            .map(|(k, v)| (nsstring_from_str(k) as usize, plist_value_to_objc(v) as usize))
            .collect(),
    )
}

fn plist_array_items_from_bytes(bytes: &[u8]) -> Option<Vec<usize>> {
    let obuntu_macho::PlistValue::Array(items) = obuntu_macho::plist::parse_plist(bytes).ok()? else {
        return None;
    };
    Some(items.iter().map(|v| plist_value_to_objc(v) as usize).collect())
}

fn read_plist_dict_entries(path: &str, err_out: *mut *mut c_void) -> Option<Vec<(usize, usize)>> {
    if !err_out.is_null() {
        unsafe { *err_out = std::ptr::null_mut(); }
    }
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            if !err_out.is_null() {
                unsafe {
                    *err_out = crate::extras::nserror_new(
                        "NSCocoaErrorDomain",
                        260,
                        &format!("Could not read plist '{path}': {e}"),
                    );
                }
            }
            return None;
        }
    };
    match plist_dict_entries_from_bytes(&bytes) {
        Some(entries) => Some(entries),
        None => {
            if !err_out.is_null() {
                unsafe {
                    *err_out = crate::extras::nserror_new(
                        "NSCocoaErrorDomain",
                        3840,
                        &format!("Invalid dictionary plist '{path}'"),
                    );
                }
            }
            None
        }
    }
}

fn read_plist_array_items(path: &str, err_out: *mut *mut c_void) -> Option<Vec<usize>> {
    if !err_out.is_null() {
        unsafe { *err_out = std::ptr::null_mut(); }
    }
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            if !err_out.is_null() {
                unsafe {
                    *err_out = crate::extras::nserror_new(
                        "NSCocoaErrorDomain",
                        260,
                        &format!("Could not read plist '{path}': {e}"),
                    );
                }
            }
            return None;
        }
    };
    match plist_array_items_from_bytes(&bytes) {
        Some(items) => Some(items),
        None => {
            if !err_out.is_null() {
                unsafe {
                    *err_out = crate::extras::nserror_new(
                        "NSCocoaErrorDomain",
                        3840,
                        &format!("Invalid array plist '{path}'"),
                    );
                }
            }
            None
        }
    }
}

extern "C" fn arr_cls_with_file(cls: *const ObjcClass, _sel: *const c_char, path_obj: *const c_void) -> *mut c_void {
    let Some(path) = nsstring_to_string(path_obj) else { return std::ptr::null_mut() };
    let Some(items) = read_plist_array_items(&path, std::ptr::null_mut()) else { return std::ptr::null_mut() };
    alloc_with_payload(cls, ArrayPayload(Mutex::new(items)))
}
extern "C" fn arr_cls_with_url_err(
    cls: *const ObjcClass,
    _sel: *const c_char,
    url: *const c_void,
    err_out: *mut *mut c_void,
) -> *mut c_void {
    let Some(path) = crate::url_date::nsurl_to_path(url) else { return std::ptr::null_mut() };
    let Some(items) = read_plist_array_items(&path, err_out) else { return std::ptr::null_mut() };
    alloc_with_payload(cls, ArrayPayload(Mutex::new(items)))
}
extern "C" fn arr_cls_with_url(cls: *const ObjcClass, sel: *const c_char, url: *const c_void) -> *mut c_void {
    arr_cls_with_url_err(cls, sel, url, std::ptr::null_mut())
}
extern "C" fn arr_init_with_file(obj: *mut c_void, _sel: *const c_char, path_obj: *const c_void) -> *mut c_void {
    let Some(path) = nsstring_to_string(path_obj) else { return std::ptr::null_mut() };
    let Some(items) = read_plist_array_items(&path, std::ptr::null_mut()) else { return std::ptr::null_mut() };
    if let Some(a) = unsafe { payload_init_if_null::<ArrayPayload>(obj) } {
        let old: Vec<usize> = std::mem::replace(&mut *a.0.lock().unwrap(), items);
        for p in old { objc_release(p as *mut c_void); }
        obj
    } else {
        for p in items { objc_release(p as *mut c_void); }
        std::ptr::null_mut()
    }
}
extern "C" fn arr_init_with_url_err(
    obj: *mut c_void,
    _sel: *const c_char,
    url: *const c_void,
    err_out: *mut *mut c_void,
) -> *mut c_void {
    let Some(path) = crate::url_date::nsurl_to_path(url) else { return std::ptr::null_mut() };
    let Some(items) = read_plist_array_items(&path, err_out) else { return std::ptr::null_mut() };
    if let Some(a) = unsafe { payload_init_if_null::<ArrayPayload>(obj) } {
        let old: Vec<usize> = std::mem::replace(&mut *a.0.lock().unwrap(), items);
        for p in old { objc_release(p as *mut c_void); }
        obj
    } else {
        for p in items { objc_release(p as *mut c_void); }
        std::ptr::null_mut()
    }
}
extern "C" fn arr_init_with_url(obj: *mut c_void, sel: *const c_char, url: *const c_void) -> *mut c_void {
    arr_init_with_url_err(obj, sel, url, std::ptr::null_mut())
}

extern "C" fn dict_cls_with_file(cls: *const ObjcClass, _sel: *const c_char, path_obj: *const c_void) -> *mut c_void {
    let Some(path) = nsstring_to_string(path_obj) else { return std::ptr::null_mut() };
    let Some(entries) = read_plist_dict_entries(&path, std::ptr::null_mut()) else { return std::ptr::null_mut() };
    alloc_with_payload(cls, DictPayload(Mutex::new(entries)))
}
extern "C" fn dict_cls_with_url_err(
    cls: *const ObjcClass,
    _sel: *const c_char,
    url: *const c_void,
    err_out: *mut *mut c_void,
) -> *mut c_void {
    let Some(path) = crate::url_date::nsurl_to_path(url) else { return std::ptr::null_mut() };
    let Some(entries) = read_plist_dict_entries(&path, err_out) else { return std::ptr::null_mut() };
    alloc_with_payload(cls, DictPayload(Mutex::new(entries)))
}
extern "C" fn dict_cls_with_url(cls: *const ObjcClass, sel: *const c_char, url: *const c_void) -> *mut c_void {
    dict_cls_with_url_err(cls, sel, url, std::ptr::null_mut())
}
extern "C" fn dict_init_with_file(obj: *mut c_void, _sel: *const c_char, path_obj: *const c_void) -> *mut c_void {
    let Some(path) = nsstring_to_string(path_obj) else { return std::ptr::null_mut() };
    let Some(entries) = read_plist_dict_entries(&path, std::ptr::null_mut()) else { return std::ptr::null_mut() };
    if let Some(d) = unsafe { payload_init_if_null::<DictPayload>(obj) } {
        let old: Vec<(usize, usize)> = std::mem::replace(&mut *d.0.lock().unwrap(), entries);
        for (k, v) in old { objc_release(k as *mut c_void); objc_release(v as *mut c_void); }
        obj
    } else {
        for (k, v) in entries { objc_release(k as *mut c_void); objc_release(v as *mut c_void); }
        std::ptr::null_mut()
    }
}
extern "C" fn dict_init_with_url_err(
    obj: *mut c_void,
    _sel: *const c_char,
    url: *const c_void,
    err_out: *mut *mut c_void,
) -> *mut c_void {
    let Some(path) = crate::url_date::nsurl_to_path(url) else { return std::ptr::null_mut() };
    let Some(entries) = read_plist_dict_entries(&path, err_out) else { return std::ptr::null_mut() };
    if let Some(d) = unsafe { payload_init_if_null::<DictPayload>(obj) } {
        let old: Vec<(usize, usize)> = std::mem::replace(&mut *d.0.lock().unwrap(), entries);
        for (k, v) in old { objc_release(k as *mut c_void); objc_release(v as *mut c_void); }
        obj
    } else {
        for (k, v) in entries { objc_release(k as *mut c_void); objc_release(v as *mut c_void); }
        std::ptr::null_mut()
    }
}
extern "C" fn dict_init_with_url(obj: *mut c_void, sel: *const c_char, url: *const c_void) -> *mut c_void {
    dict_init_with_url_err(obj, sel, url, std::ptr::null_mut())
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn write_objc_plist_xml(obj: *const c_void, out: &mut String, depth: usize) {
    if depth > 32 || obj.is_null() {
        out.push_str("<string></string>\n");
        return;
    }
    if let Some(s) = nsstring_to_string(obj) {
        out.push_str("<string>");
        out.push_str(&xml_escape(&s));
        out.push_str("</string>\n");
    } else if let Some(n) = nsnumber_to_val(obj) {
        match n {
            NumberVal::Bool(true) => out.push_str("<true/>\n"),
            NumberVal::Bool(false) => out.push_str("<false/>\n"),
            NumberVal::Int(v) => out.push_str(&format!("<integer>{v}</integer>\n")),
            NumberVal::UInt(v) => out.push_str(&format!("<integer>{v}</integer>\n")),
            NumberVal::Double(v) => out.push_str(&format!("<real>{v}</real>\n")),
        }
    } else if let Some(bytes) = nsdata_to_vec(obj) {
        out.push_str("<data>");
        out.push_str(&encode_base64(&bytes));
        out.push_str("</data>\n");
    } else if let Some(items) = nsarray_to_vec(obj) {
        out.push_str("<array>\n");
        for item in items {
            write_objc_plist_xml(item, out, depth + 1);
        }
        out.push_str("</array>\n");
    } else if let Some(pairs) = nsdict_to_pairs(obj) {
        out.push_str("<dict>\n");
        for (k, v) in pairs {
            if let Some(ks) = nsstring_to_string(k) {
                out.push_str("<key>");
                out.push_str(&xml_escape(&ks));
                out.push_str("</key>\n");
                write_objc_plist_xml(v, out, depth + 1);
            }
        }
        out.push_str("</dict>\n");
    } else {
        out.push_str("<string></string>\n");
    }
}

fn serialize_plist_xml(root: *const c_void) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n",
    );
    write_objc_plist_xml(root, &mut out, 0);
    out.push_str("</plist>\n");
    out
}

extern "C" fn dict_write_to_url_err(
    obj: *const c_void,
    _sel: *const c_char,
    url: *const c_void,
    err_out: *mut *mut c_void,
) -> bool {
    if !err_out.is_null() {
        unsafe { *err_out = std::ptr::null_mut(); }
    }
    let Some(path) = crate::url_date::nsurl_to_path(url) else {
        if !err_out.is_null() {
            unsafe { *err_out = crate::extras::nserror_new("NSCocoaErrorDomain", 512, "Invalid URL"); }
        }
        return false;
    };
    let xml = serialize_plist_xml(obj);
    match std::fs::write(&path, xml.as_bytes()) {
        Ok(()) => true,
        Err(e) => {
            if !err_out.is_null() {
                unsafe { *err_out = crate::extras::nserror_new("NSCocoaErrorDomain", 512, &e.to_string()); }
            }
            false
        }
    }
}

extern "C" fn dict_write_to_file_atomic(
    obj: *const c_void,
    _sel: *const c_char,
    path_obj: *const c_void,
    _atomic: bool,
) -> bool {
    let Some(path) = nsstring_to_string(path_obj) else { return false };
    std::fs::write(&path, serialize_plist_xml(obj).as_bytes()).is_ok()
}

extern "C" fn dict_value_for_key_path(
    obj: *const c_void,
    _sel: *const c_char,
    key_path: *const c_void,
) -> *mut c_void {
    let Some(kp) = nsstring_to_string(key_path).filter(|s| !s.is_empty()) else {
        return std::ptr::null_mut();
    };
    let mut cur = obj as *mut c_void;
    let val_sel = obuntu_abi_objc::selector::intern_sel("valueForKey:");
    for part in kp.split('.') {
        if cur.is_null() {
            return std::ptr::null_mut();
        }
        let k = nsstring_from_str(part);
        let next = obuntu_abi_objc::runtime::objc_msgSend(cur, val_sel, k as usize, 0, 0, 0);
        objc_release(k);
        cur = next;
    }
    cur
}

pub fn register_collection_classes() {
    crate::values::register_value_classes();

    let arr = define_class::<ArrayPayload>("NSArray", std::ptr::null());
    add_class_method(arr, "array", arr_cls_empty as *const c_void);
    add_class_method(arr, "arrayWithObject:", arr_cls_with_obj as *const c_void);
    add_class_method(arr, "arrayWithObjects:", arr_cls_with_objects as *const c_void);
    add_class_method(arr, "arrayWithObjects:count:", arr_cls_with_objs_count as *const c_void);
    add_class_method(arr, "arrayWithArray:", arr_cls_with_array as *const c_void);
    add_class_method(arr, "arrayWithContentsOfFile:", arr_cls_with_file as *const c_void);
    add_class_method(arr, "arrayWithContentsOfURL:", arr_cls_with_url as *const c_void);
    add_class_method(arr, "arrayWithContentsOfURL:error:", arr_cls_with_url_err as *const c_void);
    add_method(arr, "init", arr_init as *const c_void);
    add_method(arr, "initWithContentsOfFile:", arr_init_with_file as *const c_void);
    add_method(arr, "initWithContentsOfURL:", arr_init_with_url as *const c_void);
    add_method(arr, "initWithContentsOfURL:error:", arr_init_with_url_err as *const c_void);
    add_method(arr, "count", arr_count as *const c_void);
    add_method(arr, "objectAtIndex:", arr_object_at as *const c_void);
    add_method(arr, "objectAtIndexedSubscript:", arr_object_at as *const c_void);
    add_method(arr, "firstObject", arr_first as *const c_void);
    add_method(arr, "lastObject", arr_last as *const c_void);
    add_method(arr, "containsObject:", arr_contains as *const c_void);
    add_method(arr, "indexOfObject:", arr_index_of as *const c_void);
    add_method(arr, "arrayByAddingObject:", arr_adding_object as *const c_void);
    add_method(arr, "arrayByAddingObjectsFromArray:", arr_adding_objects_from_array as *const c_void);
    add_method(arr, "enumerateObjectsUsingBlock:", arr_enumerate_block as *const c_void);
    add_method(arr, "mutableCopy", arr_mutable_copy as *const c_void);
    add_method(arr, "countByEnumeratingWithState:objects:count:", arr_fast_enum as *const c_void);
    let _ = NS_ARRAY_CLS.set(arr as usize);

    let carr = define_class::<ArrayPayload>("NSConstantArray", arr);
    let _ = NS_CONST_ARRAY_CLS.set(carr as usize);

    let marr = define_class::<ArrayPayload>("NSMutableArray", arr);
    add_class_method(marr, "arrayWithCapacity:", arr_cls_empty as *const c_void);
    add_method(marr, "addObject:", arr_add as *const c_void);
    add_method(marr, "insertObject:atIndex:", arr_insert_at as *const c_void);
    add_method(marr, "removeObjectAtIndex:", arr_remove_at as *const c_void);
    add_method(marr, "removeLastObject", arr_remove_last as *const c_void);
    add_method(marr, "removeAllObjects", arr_remove_all as *const c_void);
    let _ = NS_MARRAY_CLS.set(marr as usize);

    let dict = define_class::<DictPayload>("NSDictionary", std::ptr::null());
    add_class_method(dict, "dictionary", dict_cls_empty as *const c_void);
    add_class_method(dict, "dictionaryWithObject:forKey:", dict_cls_with_obj_key as *const c_void);
    add_class_method(dict, "dictionaryWithObjects:forKeys:count:", dict_cls_with_objs_keys_count as *const c_void);
    add_class_method(dict, "dictionaryWithContentsOfFile:", dict_cls_with_file as *const c_void);
    add_class_method(dict, "dictionaryWithContentsOfURL:", dict_cls_with_url as *const c_void);
    add_class_method(dict, "dictionaryWithContentsOfURL:error:", dict_cls_with_url_err as *const c_void);
    add_method(dict, "init", dict_init as *const c_void);
    add_method(dict, "initWithContentsOfFile:", dict_init_with_file as *const c_void);
    add_method(dict, "initWithContentsOfURL:", dict_init_with_url as *const c_void);
    add_method(dict, "initWithContentsOfURL:error:", dict_init_with_url_err as *const c_void);
    add_method(dict, "count", dict_count as *const c_void);
    add_method(dict, "objectForKey:", dict_object_for_key as *const c_void);
    add_method(dict, "objectForKeyedSubscript:", dict_object_for_key as *const c_void);
    add_method(dict, "valueForKey:", dict_object_for_key as *const c_void);
    add_method(dict, "valueForKeyPath:", dict_value_for_key_path as *const c_void);
    add_method(dict, "writeToURL:error:", dict_write_to_url_err as *const c_void);
    add_method(dict, "writeToFile:atomically:", dict_write_to_file_atomic as *const c_void);
    add_method(dict, "allKeys", dict_all_keys as *const c_void);
    add_method(dict, "allValues", dict_all_values as *const c_void);
    add_method(dict, "enumerateKeysAndObjectsUsingBlock:", dict_enumerate_keys_and_objects as *const c_void);
    add_method(dict, "enumerateKeysAndObjectsWithOptions:usingBlock:", dict_enumerate_keys_and_objects_opts as *const c_void);
    add_method(dict, "mutableCopy", dict_mutable_copy as *const c_void);
    add_method(dict, "countByEnumeratingWithState:objects:count:", dict_fast_enum as *const c_void);
    let _ = NS_DICT_CLS.set(dict as usize);

    let cdict = define_class::<DictPayload>("NSConstantDictionary", dict);
    let _ = NS_CONST_DICT_CLS.set(cdict as usize);

    let mdict = define_class::<DictPayload>("NSMutableDictionary", dict);
    add_class_method(mdict, "dictionaryWithCapacity:", dict_cls_empty as *const c_void);
    add_method(mdict, "setObject:forKey:", dict_set_obj_for_key as *const c_void);
    add_method(mdict, "setObject:forKeyedSubscript:", dict_set_obj_for_key as *const c_void);
    add_method(mdict, "setValue:forKey:", dict_set_obj_for_key as *const c_void);
    add_method(mdict, "addEntriesFromDictionary:", dict_add_entries_from_dict as *const c_void);
    add_method(mdict, "removeObjectForKey:", dict_remove_key as *const c_void);
    add_method(mdict, "removeAllObjects", dict_remove_all as *const c_void);
    let _ = NS_MDICT_CLS.set(mdict as usize);

    let set = define_class::<ArrayPayload>("NSSet", std::ptr::null());
    add_class_method(set, "set", arr_cls_empty as *const c_void);
    add_class_method(set, "setWithObject:", set_cls_with_obj as *const c_void);
    add_class_method(set, "setWithObjects:", set_cls_with_objects as *const c_void);
    add_class_method(set, "setWithObjects:count:", set_cls_with_objs_count as *const c_void);
    add_class_method(set, "setWithArray:", set_cls_with_array as *const c_void);
    add_method(set, "init", arr_init as *const c_void);
    add_method(set, "initWithArray:", set_init_with_array as *const c_void);
    add_method(set, "count", arr_count as *const c_void);
    add_method(set, "containsObject:", arr_contains as *const c_void);
    add_method(set, "member:", set_member as *const c_void);
    add_method(set, "allObjects", set_all_objects as *const c_void);
    add_method(set, "enumerateObjectsUsingBlock:", set_enumerate_block as *const c_void);
    add_method(set, "mutableCopy", set_mutable_copy as *const c_void);
    add_method(set, "countByEnumeratingWithState:objects:count:", arr_fast_enum as *const c_void);
    let _ = NS_SET_CLS.set(set as usize);

    let mset = define_class::<ArrayPayload>("NSMutableSet", set);
    add_class_method(mset, "setWithCapacity:", arr_cls_empty as *const c_void);
    add_method(mset, "addObject:", set_add as *const c_void);
    add_method(mset, "removeObject:", set_remove as *const c_void);
    add_method(mset, "removeAllObjects", arr_remove_all as *const c_void);
    let _ = NS_MSET_CLS.set(mset as usize);
}
