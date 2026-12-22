//! More of `NSArray`/`NSMutableArray`/`NSDictionary`/`NSMutableDictionary`/`NSSet`:
//! searching, sorting, joining, bulk mutation and real copies.
//!
//! Semantics follow Foundation: removal and lookup use `-isEqual:` (the `IdenticalTo`
//! variants pointer identity), sorts are stable, comparator blocks return
//! `NSComparisonResult`, and `-copy` of a collection is an immutable snapshot.

use crate::collections::{
    nsarray_from_vec, nsarray_to_vec, nsdict_from_pairs, nsdict_to_pairs, ns_array_class, ns_dict_class, ArrayPayload,
    DictPayload,
};
use crate::payload::{override_class_method as add_class_method, override_method as add_method, alloc_with_payload, get_class, objc_objects_equal, payload_ref};
use crate::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::dispatch::{objc_autorelease, objc_msgSend, objc_release, objc_retain};
use obuntu_abi_objc::runtime::ObjcClass;
use obuntu_abi_objc::selector::intern_sel;
use std::cmp::Ordering;
use std::ffi::{c_char, c_void};
use std::sync::Mutex;

/// `NSRange { NSUInteger location, length; }` passed by value in two registers.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct NsRange {
    pub location: usize,
    pub length: usize,
}

const NS_NOT_FOUND: usize = isize::MAX as usize;

/// Invokes a block (`{ isa, flags, reserved, invoke, ... }`) through the guest invoker.
fn call_block(block: *mut c_void, args: &[u64]) -> u64 {
    if (block as usize) < 0x1000 {
        return 0;
    }
    let invoke = unsafe { *((block as *const usize).add(2)) };
    if invoke < 0x1000 {
        return 0;
    }
    let mut all = Vec::with_capacity(args.len() + 1);
    all.push(block as u64);
    all.extend_from_slice(args);
    obuntu_abi_darwin::guest_call::call_c(invoke, &all)
}

fn ordering(result: isize) -> Ordering {
    match result {
        r if r < 0 => Ordering::Less,
        0 => Ordering::Equal,
        _ => Ordering::Greater,
    }
}

fn items(obj: *const c_void) -> Vec<*mut c_void> {
    nsarray_to_vec(obj).unwrap_or_default()
}

fn mutate(obj: *const c_void, f: impl FnOnce(&mut Vec<usize>) -> Vec<usize>) {
    if let Some(a) = unsafe { payload_ref::<ArrayPayload>(obj) } {
        let dropped = {
            let mut g = a.0.lock().unwrap();
            f(&mut g)
        };
        for p in dropped {
            objc_release(p as *mut c_void);
        }
    }
}

fn autoreleased(obj: *mut c_void) -> *mut c_void {
    if obj.is_null() { obj } else { objc_autorelease(obj) }
}

// --- NSArray ---

extern "C" fn arr_joined(obj: *const c_void, _sel: *const c_char, sep: *const c_void) -> *mut c_void {
    let sep = nsstring_to_string(sep).unwrap_or_default();
    let parts: Vec<String> = items(obj)
        .into_iter()
        .map(|o| {
            nsstring_to_string(o).unwrap_or_else(|| {
                let d = objc_msgSend(o, intern_sel("description"), 0, 0, 0, 0);
                nsstring_to_string(d).unwrap_or_default()
            })
        })
        .collect();
    autoreleased(nsstring_from_str(&parts.join(&sep)))
}

extern "C" fn arr_subarray(obj: *const c_void, _sel: *const c_char, location: usize, length: usize) -> *mut c_void {
    let v = items(obj);
    let start = location.min(v.len());
    let end = location.saturating_add(length).min(v.len());
    autoreleased(nsarray_from_vec(v[start..end].to_vec()))
}

fn sorted_by_block(v: &mut [*mut c_void], block: *mut c_void) {
    v.sort_by(|&a, &b| ordering(call_block(block, &[a as u64, b as u64]) as isize));
}

fn sorted_by_selector(v: &mut [*mut c_void], sel: *const c_char) {
    v.sort_by(|&a, &b| ordering(objc_msgSend(a, sel, b as usize, 0, 0, 0) as isize));
}

/// Compares two objects by an `NSSortDescriptor`'s key path, selector and direction.
fn compare_by_descriptor(a: *mut c_void, b: *mut c_void, desc: *mut c_void) -> Ordering {
    let key = objc_msgSend(desc, intern_sel("key"), 0, 0, 0, 0);
    let (va, vb) = if key.is_null() {
        (a, b)
    } else {
        (
            objc_msgSend(a, intern_sel("valueForKeyPath:"), key as usize, 0, 0, 0),
            objc_msgSend(b, intern_sel("valueForKeyPath:"), key as usize, 0, 0, 0),
        )
    };
    let asc = objc_msgSend(desc, intern_sel("ascending"), 0, 0, 0, 0) as usize & 0xff != 0;
    let mut sel = objc_msgSend(desc, intern_sel("selector"), 0, 0, 0, 0) as *const c_char;
    if sel.is_null() {
        sel = intern_sel("compare:");
    }
    let ord = match (va.is_null(), vb.is_null()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => ordering(objc_msgSend(va, sel, vb as usize, 0, 0, 0) as isize),
    };
    if asc { ord } else { ord.reverse() }
}

extern "C" fn arr_sorted_comparator(obj: *const c_void, _sel: *const c_char, block: *mut c_void) -> *mut c_void {
    let mut v = items(obj);
    sorted_by_block(&mut v, block);
    autoreleased(nsarray_from_vec(v))
}

extern "C" fn arr_sorted_options_comparator(obj: *const c_void, _sel: *const c_char, _opts: usize, block: *mut c_void) -> *mut c_void {
    arr_sorted_comparator(obj, std::ptr::null(), block)
}

extern "C" fn arr_sorted_selector(obj: *const c_void, _sel: *const c_char, cmp: *const c_char) -> *mut c_void {
    let mut v = items(obj);
    sorted_by_selector(&mut v, cmp);
    autoreleased(nsarray_from_vec(v))
}

extern "C" fn arr_sorted_descriptors(obj: *const c_void, _sel: *const c_char, descs: *const c_void) -> *mut c_void {
    let mut v = items(obj);
    let descs = items(descs);
    v.sort_by(|&a, &b| descs.iter().map(|&d| compare_by_descriptor(a, b, d)).find(|o| *o != Ordering::Equal).unwrap_or(Ordering::Equal));
    autoreleased(nsarray_from_vec(v))
}

extern "C" fn arr_filtered_predicate(obj: *const c_void, _sel: *const c_char, pred: *mut c_void) -> *mut c_void {
    let sel = intern_sel("evaluateWithObject:");
    let v: Vec<*mut c_void> = items(obj).into_iter().filter(|&o| objc_msgSend(pred, sel, o as usize, 0, 0, 0) as usize & 0xff != 0).collect();
    autoreleased(nsarray_from_vec(v))
}

extern "C" fn arr_index_passing(obj: *const c_void, _sel: *const c_char, block: *mut c_void) -> usize {
    let mut stop = 0u8;
    for (i, o) in items(obj).into_iter().enumerate() {
        if call_block(block, &[o as u64, i as u64, &mut stop as *mut u8 as u64]) & 0xff != 0 {
            return i;
        }
        if stop != 0 {
            break;
        }
    }
    NS_NOT_FOUND
}

extern "C" fn arr_index_identical(obj: *const c_void, _sel: *const c_char, target: *mut c_void) -> usize {
    items(obj).into_iter().position(|o| o == target).unwrap_or(NS_NOT_FOUND)
}

/// `indexOfObject:inSortedRange:options:usingComparator:` (binary search; options:
/// `NSBinarySearchingFirstEqual` 1<<8, `LastEqual` 1<<9, `InsertionIndex` 1<<10).
extern "C" fn arr_index_sorted(
    obj: *const c_void,
    _sel: *const c_char,
    target: *mut c_void,
    location: usize,
    length: usize,
    opts: usize,
    block: *mut c_void,
) -> usize {
    let v = items(obj);
    let start = location.min(v.len());
    let end = location.saturating_add(length).min(v.len());
    let slice = &v[start..end];
    let cmp = |o: *mut c_void| ordering(call_block(block, &[o as u64, target as u64]) as isize);
    let lower = slice.partition_point(|&o| cmp(o) == Ordering::Less);
    let upper = slice.partition_point(|&o| cmp(o) != Ordering::Greater);
    let (first, last, insertion) = (opts & (1 << 8) != 0, opts & (1 << 9) != 0, opts & (1 << 10) != 0);
    if insertion {
        return start + if last { upper } else { lower };
    }
    if lower == upper {
        return NS_NOT_FOUND;
    }
    start + if last && !first { upper - 1 } else { lower }
}

extern "C" fn arr_is_equal_array(obj: *const c_void, _sel: *const c_char, other: *const c_void) -> bool {
    let (a, b) = (items(obj), items(other));
    a.len() == b.len() && a.iter().zip(&b).all(|(&x, &y)| objc_objects_equal(x, y))
}

extern "C" fn arr_copy(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsarray_from_vec(items(obj))
}

extern "C" fn arr_description(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let parts: Vec<String> = items(obj)
        .into_iter()
        .map(|o| nsstring_to_string(objc_msgSend(o, intern_sel("description"), 0, 0, 0, 0)).unwrap_or_default())
        .map(|s| format!("    {s}"))
        .collect();
    autoreleased(nsstring_from_str(&format!("(\n{}\n)", parts.join(",\n"))))
}

extern "C" fn arr_enumerate_options(obj: *const c_void, _sel: *const c_char, opts: usize, block: *mut c_void) {
    let mut v: Vec<(usize, *mut c_void)> = items(obj).into_iter().enumerate().collect();
    if opts & 2 != 0 {
        v.reverse(); // NSEnumerationReverse
    }
    let mut stop = 0u8;
    for (i, o) in v {
        call_block(block, &[o as u64, i as u64, &mut stop as *mut u8 as u64]);
        if stop != 0 {
            break;
        }
    }
}

// --- NSMutableArray ---

extern "C" fn marr_init_capacity(obj: *mut c_void, _sel: *const c_char, _cap: usize) -> *mut c_void {
    objc_msgSend(obj, intern_sel("init"), 0, 0, 0, 0)
}

extern "C" fn marr_remove_object(obj: *mut c_void, _sel: *const c_char, target: *mut c_void) {
    mutate(obj, |g| {
        let (gone, keep): (Vec<usize>, Vec<usize>) = g.drain(..).partition(|&p| objc_objects_equal(p as *mut c_void, target));
        *g = keep;
        gone
    });
}

extern "C" fn marr_remove_identical(obj: *mut c_void, _sel: *const c_char, target: *mut c_void) {
    mutate(obj, |g| {
        let (gone, keep): (Vec<usize>, Vec<usize>) = g.drain(..).partition(|&p| p == target as usize);
        *g = keep;
        gone
    });
}

extern "C" fn marr_remove_in_array(obj: *mut c_void, _sel: *const c_char, other: *const c_void) {
    let others = items(other);
    mutate(obj, |g| {
        let (gone, keep): (Vec<usize>, Vec<usize>) =
            g.drain(..).partition(|&p| others.iter().any(|&o| objc_objects_equal(p as *mut c_void, o)));
        *g = keep;
        gone
    });
}

extern "C" fn marr_remove_in_range(obj: *mut c_void, _sel: *const c_char, location: usize, length: usize) {
    mutate(obj, |g| {
        let start = location.min(g.len());
        let end = location.saturating_add(length).min(g.len());
        g.drain(start..end).collect()
    });
}

extern "C" fn marr_add_from_array(obj: *mut c_void, _sel: *const c_char, other: *const c_void) {
    let more: Vec<usize> = items(other).into_iter().map(|o| objc_retain(o) as usize).collect();
    mutate(obj, |g| {
        g.extend(more);
        Vec::new()
    });
}

extern "C" fn marr_replace_at(obj: *mut c_void, _sel: *const c_char, idx: usize, item: *mut c_void) {
    if item.is_null() {
        return;
    }
    let item = objc_retain(item) as usize;
    mutate(obj, |g| {
        if idx < g.len() {
            vec![std::mem::replace(&mut g[idx], item)]
        } else if idx == g.len() {
            g.push(item);
            Vec::new()
        } else {
            vec![item] // out of range: Foundation raises; the right we took is dropped
        }
    });
}

extern "C" fn marr_set_at_subscript(obj: *mut c_void, _sel: *const c_char, item: *mut c_void, idx: usize) {
    marr_replace_at(obj, std::ptr::null(), idx, item);
}

extern "C" fn marr_exchange(obj: *mut c_void, _sel: *const c_char, a: usize, b: usize) {
    mutate(obj, |g| {
        if a < g.len() && b < g.len() {
            g.swap(a, b);
        }
        Vec::new()
    });
}

fn sort_in_place(obj: *mut c_void, sort: impl FnOnce(&mut Vec<*mut c_void>)) {
    mutate(obj, |g| {
        let mut v: Vec<*mut c_void> = g.iter().map(|&p| p as *mut c_void).collect();
        sort(&mut v);
        *g = v.into_iter().map(|p| p as usize).collect();
        Vec::new()
    });
}

extern "C" fn marr_sort_comparator(obj: *mut c_void, _sel: *const c_char, block: *mut c_void) {
    // The comparator may call back into the array: sort a copy, then store it.
    let mut v = items(obj);
    sorted_by_block(&mut v, block);
    sort_in_place(obj, |g| *g = v);
}

extern "C" fn marr_sort_selector(obj: *mut c_void, _sel: *const c_char, cmp: *const c_char) {
    let mut v = items(obj);
    sorted_by_selector(&mut v, cmp);
    sort_in_place(obj, |g| *g = v);
}

extern "C" fn marr_sort_descriptors(obj: *mut c_void, _sel: *const c_char, descs: *const c_void) {
    let sorted = arr_sorted_descriptors(obj, std::ptr::null(), descs);
    let v = items(sorted);
    sort_in_place(obj, |g| *g = v);
}

// --- NSDictionary / NSMutableDictionary ---

fn pairs(obj: *const c_void) -> Vec<(*mut c_void, *mut c_void)> {
    nsdict_to_pairs(obj).unwrap_or_default()
}

extern "C" fn dict_cls_with_dict(cls: *const ObjcClass, _sel: *const c_char, other: *const c_void) -> *mut c_void {
    let entries: Vec<(usize, usize)> =
        pairs(other).into_iter().map(|(k, v)| (objc_retain(k) as usize, objc_retain(v) as usize)).collect();
    autoreleased(alloc_with_payload(cls, DictPayload(Mutex::new(entries))))
}

extern "C" fn dict_init_with_dict(obj: *mut c_void, _sel: *const c_char, other: *const c_void) -> *mut c_void {
    let obj = objc_msgSend(obj, intern_sel("init"), 0, 0, 0, 0);
    if let Some(d) = unsafe { crate::payload::payload_ref::<DictPayload>(obj) } {
        let entries: Vec<(usize, usize)> =
            pairs(other).into_iter().map(|(k, v)| (objc_retain(k) as usize, objc_retain(v) as usize)).collect();
        *d.0.lock().unwrap() = entries;
    }
    obj
}

extern "C" fn dict_init_capacity(obj: *mut c_void, _sel: *const c_char, _cap: usize) -> *mut c_void {
    objc_msgSend(obj, intern_sel("init"), 0, 0, 0, 0)
}

extern "C" fn dict_is_equal_dict(obj: *const c_void, _sel: *const c_char, other: *const c_void) -> bool {
    let (a, b) = (pairs(obj), pairs(other));
    a.len() == b.len()
        && a.iter().all(|&(k, v)| b.iter().any(|&(k2, v2)| objc_objects_equal(k, k2) && objc_objects_equal(v, v2)))
}

extern "C" fn dict_copy(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsdict_from_pairs(pairs(obj))
}

extern "C" fn dict_write_to_url(obj: *const c_void, _sel: *const c_char, url: *const c_void, atomic: bool) -> bool {
    let path = objc_msgSend(url as *mut c_void, intern_sel("path"), 0, 0, 0, 0);
    objc_msgSend(obj as *mut c_void, intern_sel("writeToFile:atomically:"), path as usize, atomic as usize, 0, 0) as usize & 0xff != 0
}

// --- NSSet ---

extern "C" fn set_any_object(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let all = objc_msgSend(obj as *mut c_void, intern_sel("allObjects"), 0, 0, 0, 0);
    items(all).into_iter().next().unwrap_or(std::ptr::null_mut())
}

pub fn register() {
    let arr = get_class("NSArray") as *mut ObjcClass;
    let marr = get_class("NSMutableArray") as *mut ObjcClass;
    let dict = get_class("NSDictionary") as *mut ObjcClass;
    let mdict = get_class("NSMutableDictionary") as *mut ObjcClass;
    let set = get_class("NSSet") as *mut ObjcClass;
    debug_assert!(!arr.is_null() && !marr.is_null() && !dict.is_null());
    let _ = (ns_array_class(), ns_dict_class());

    add_method(arr, "componentsJoinedByString:", arr_joined as *const c_void);
    add_method(arr, "subarrayWithRange:", arr_subarray as *const c_void);
    add_method(arr, "sortedArrayUsingComparator:", arr_sorted_comparator as *const c_void);
    add_method(arr, "sortedArrayWithOptions:usingComparator:", arr_sorted_options_comparator as *const c_void);
    add_method(arr, "sortedArrayUsingSelector:", arr_sorted_selector as *const c_void);
    add_method(arr, "sortedArrayUsingDescriptors:", arr_sorted_descriptors as *const c_void);
    add_method(arr, "filteredArrayUsingPredicate:", arr_filtered_predicate as *const c_void);
    add_method(arr, "indexOfObjectPassingTest:", arr_index_passing as *const c_void);
    add_method(arr, "indexOfObjectIdenticalTo:", arr_index_identical as *const c_void);
    add_method(arr, "indexOfObject:inSortedRange:options:usingComparator:", arr_index_sorted as *const c_void);
    add_method(arr, "isEqualToArray:", arr_is_equal_array as *const c_void);
    add_method(arr, "copy", arr_copy as *const c_void);
    add_method(arr, "copyWithZone:", arr_copy as *const c_void);
    add_method(arr, "description", arr_description as *const c_void);
    add_method(arr, "debugDescription", arr_description as *const c_void);
    add_method(arr, "enumerateObjectsWithOptions:usingBlock:", arr_enumerate_options as *const c_void);

    add_method(marr, "initWithCapacity:", marr_init_capacity as *const c_void);
    add_method(marr, "removeObject:", marr_remove_object as *const c_void);
    add_method(marr, "removeObjectIdenticalTo:", marr_remove_identical as *const c_void);
    add_method(marr, "removeObjectsInArray:", marr_remove_in_array as *const c_void);
    add_method(marr, "removeObjectsInRange:", marr_remove_in_range as *const c_void);
    add_method(marr, "addObjectsFromArray:", marr_add_from_array as *const c_void);
    add_method(marr, "replaceObjectAtIndex:withObject:", marr_replace_at as *const c_void);
    add_method(marr, "setObject:atIndexedSubscript:", marr_set_at_subscript as *const c_void);
    add_method(marr, "exchangeObjectAtIndex:withObjectAtIndex:", marr_exchange as *const c_void);
    add_method(marr, "sortUsingComparator:", marr_sort_comparator as *const c_void);
    add_method(marr, "sortUsingSelector:", marr_sort_selector as *const c_void);
    add_method(marr, "sortUsingDescriptors:", marr_sort_descriptors as *const c_void);

    add_method(dict, "initWithDictionary:", dict_init_with_dict as *const c_void);
    add_class_method(dict, "dictionaryWithDictionary:", dict_cls_with_dict as *const c_void);
    add_method(dict, "isEqualToDictionary:", dict_is_equal_dict as *const c_void);
    add_method(dict, "copy", dict_copy as *const c_void);
    add_method(dict, "copyWithZone:", dict_copy as *const c_void);
    add_method(dict, "writeToURL:atomically:", dict_write_to_url as *const c_void);
    if !mdict.is_null() {
        add_method(mdict, "initWithCapacity:", dict_init_capacity as *const c_void);
    }
    if !set.is_null() {
        add_method(set, "anyObject", set_any_object as *const c_void);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collections::nsmutablearray_from_vec;

    fn s(v: &str) -> *mut c_void {
        nsstring_from_str(v)
    }

    fn strings(arr: *const c_void) -> Vec<String> {
        items(arr).into_iter().map(|o| nsstring_to_string(o).unwrap()).collect()
    }

    #[test]
    fn mutable_array_removal_sorting_and_joining() {
        crate::init_foundation_classes();
        let arr = nsmutablearray_from_vec(vec![s("pear"), s("apple"), s("fig"), s("apple")]);
        objc_msgSend(arr, intern_sel("removeObject:"), s("apple") as usize, 0, 0, 0);
        assert_eq!(strings(arr), ["pear", "fig"]);
        objc_msgSend(arr, intern_sel("addObjectsFromArray:"), nsarray_from_vec(vec![s("kiwi"), s("date")]) as usize, 0, 0, 0);
        objc_msgSend(arr, intern_sel("sortUsingSelector:"), intern_sel("compare:") as usize, 0, 0, 0);
        assert_eq!(strings(arr), ["date", "fig", "kiwi", "pear"]);
        let joined = objc_msgSend(arr, intern_sel("componentsJoinedByString:"), s(", ") as usize, 0, 0, 0);
        assert_eq!(nsstring_to_string(joined).as_deref(), Some("date, fig, kiwi, pear"));
        let sub = objc_msgSend(arr, intern_sel("subarrayWithRange:"), 1, 2, 0, 0);
        assert_eq!(strings(sub), ["fig", "kiwi"]);
        let copy = objc_msgSend(arr, intern_sel("copy"), 0, 0, 0, 0);
        assert_ne!(copy, arr, "copy of a mutable array is a separate snapshot");
        objc_msgSend(arr, intern_sel("removeObjectsInRange:"), 0, 3, 0, 0);
        assert_eq!(strings(arr), ["pear"]);
        assert_eq!(strings(copy).len(), 4);
        assert!(!arr_is_equal_array(arr, std::ptr::null(), copy));
    }
}
