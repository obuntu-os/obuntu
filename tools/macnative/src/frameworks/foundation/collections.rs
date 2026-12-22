//! NSArray, NSDictionary, NSSet and their mutable subclasses. Instances are CF collections.

use super::super::corefoundation::cf::bridge;
use super::super::objc;
use super::support::*;

pub fn register() {
    reg_array_enum();
    reg_array();
    reg_dict();
    reg_set();
    reg_hash_map_tables();
}

fn reg_array() {
    let _ = Class::new("NSArray", "NSObject")
        .toll()
        .meta("alloc", arr_alloc as *const (), "@@:")
        .meta("new", alloc_then_init as *const (), "@@:")
        .meta("array", arr_empty as *const (), "@@:")
        .meta("arrayWithObject:", arr_one as *const (), "@@:@")
        .meta("arrayWithObjects:count:", arr_objs as *const (), "@@:^@Q")
        .meta("arrayWithObjects:", arr_var as *const (), "@@:@")
        .meta("arrayWithArray:", arr_from as *const (), "@@:@")
        .meta("arrayWithContentsOfFile:", arr_file as *const (), "@@:@")
        .meta("arrayWithContentsOfURL:", arr_url as *const (), "@@:@")
        .inst("writeToFile:atomically:", dict_write_file as *const (), "B@:@B")
        .inst("writeToURL:atomically:", plist_write_url as *const (), "B@:@B")
        .inst("writeToURL:error:", plist_write_url_err as *const (), "B@:@^@")
        .inst("init", id_init as *const (), "@@:")
        .inst("initWithObjects:count:", arr_init_objs as *const (), "@@:^@Q")
        .inst("initWithArray:", arr_init_arr as *const (), "@@:@")
        .inst("initWithArray:copyItems:", arr_init_arr_copy as *const (), "@@:@B")
        .inst("initWithContentsOfFile:", arr_init_file as *const (), "@@:@")
        .inst("initWithContentsOfURL:", arr_init_url as *const (), "@@:@")
        .inst("count", arr_count as *const (), "Q@:")
        .inst("objectAtIndex:", arr_at as *const (), "@@:Q")
        .inst("objectAtIndexedSubscript:", arr_at as *const (), "@@:Q")
        .inst("__swift_objectAtIndexedSubscript:", arr_at as *const (), "@@:Q")
        .inst("firstObject", arr_first as *const (), "@@:")
        .inst("lastObject", arr_last as *const (), "@@:")
        .inst("containsObject:", arr_contains as *const (), "B@:@")
        .inst("indexOfObject:", arr_index as *const (), "Q@:@")
        .inst("arrayByAddingObject:", arr_adding as *const (), "@@:@")
        .inst("arrayByAddingObjectsFromArray:", arr_adding_all as *const (), "@@:@")
        .inst("subarrayWithRange:", arr_subarray as *const (), "@@:{_NSRange=QQ}")
        .inst("sortedArrayUsingSelector:", arr_sort_sel as *const (), "@@::")
        .inst("sortedArrayUsingComparator:", arr_sort_cmp as *const (), "@@:@?")
        .inst("sortedArrayWithOptions:usingComparator:", arr_sort_opts_cmp as *const (), "@@:Q@?")
        .inst("sortedArrayUsingDescriptors:", arr_sort_descs as *const (), "@@:@")
        .inst("sortedArrayUsingFunction:context:", arr_sort_fn as *const (), "@@:^v^v")
        .inst("filteredArrayUsingPredicate:", arr_filter_pred as *const (), "@@:@")
        .inst("indexOfObjectIdenticalTo:", arr_index_id as *const (), "Q@:@")
        .inst("isEqualToArray:", arr_is_equal as *const (), "B@:@")
        .inst("componentsJoinedByString:", arr_join as *const (), "@@:@")
        .inst("copy", arr_copy as *const (), "@@:")
        .inst("copyWithZone:", arr_copy_z as *const (), "@@:^v")
        .inst("mutableCopy", arr_mut_copy as *const (), "@@:")
        .inst("mutableCopyWithZone:", arr_mut_copy_z as *const (), "@@:^v")
        .inst("countByEnumeratingWithState:objects:count:", arr_enum as *const (), "Q@:^v^@Q")
        .inst("objectEnumerator", arr_obj_enum as *const (), "@@:")
        .inst("reverseObjectEnumerator", arr_rev_enum as *const (), "@@:")
        .inst("enumerateObjectsUsingBlock:", arr_enum_blk as *const (), "v@:@?")
        .inst("enumerateObjectsWithOptions:usingBlock:", arr_enum_blk_opts as *const (), "v@:Q@?")
        .inst("indexOfObjectPassingTest:", arr_idx_passing as *const (), "Q@:@?")
        .inst("indexOfObjectWithOptions:passingTest:", arr_idx_passing_opts as *const (), "Q@:Q@?")
        .inst("indexesOfObjectsPassingTest:", arr_idxs_passing as *const (), "@@:@?")
        .inst("indexesOfObjectsWithOptions:passingTest:", arr_idxs_passing_opts as *const (), "@@:Q@?")
        .inst("indexOfObject:inSortedRange:options:usingComparator:", arr_idx_sorted as *const (), "Q@:@{_NSRange=QQ}Q@?");
    let _ = Class::new("NSMutableArray", "NSArray")
        .meta("alloc", arr_alloc as *const (), "@@:")
        .meta("array", arr_empty as *const (), "@@:")
        .meta("arrayWithCapacity:", arr_empty as *const (), "@@:Q")
        .inst("initWithCapacity:", id_init_cap as *const (), "@@:Q")
        .inst("addObject:", arr_add as *const (), "v@:@")
        .inst("insertObject:atIndex:", arr_insert as *const (), "v@:@Q")
        .inst("removeObjectAtIndex:", arr_remove_at as *const (), "v@:Q")
        .inst("removeLastObject", arr_remove_last as *const (), "v@:")
        .inst("removeAllObjects", arr_clear as *const (), "v@:")
        .inst("removeObject:", arr_remove_obj as *const (), "v@:@")
        .inst("replaceObjectAtIndex:withObject:", arr_replace as *const (), "v@:Q@")
        .inst("addObjectsFromArray:", arr_add_all as *const (), "v@:@")
        .inst("setObject:atIndexedSubscript:", arr_set_sub as *const (), "v@:@Q")
        .inst("__swift_setObject:atIndexedSubscript:", arr_set_sub as *const (), "v@:@Q")
        .inst("exchangeObjectAtIndex:withObjectAtIndex:", arr_swap as *const (), "v@:QQ")
        .inst("sortUsingSelector:", arr_mut_sort_sel as *const (), "v@::")
        .inst("sortUsingComparator:", arr_mut_sort_cmp as *const (), "v@:@?")
        .inst("sortWithOptions:usingComparator:", arr_mut_sort_opts_cmp as *const (), "v@:Q@?")
        .inst("sortUsingDescriptors:", arr_mut_sort_descs as *const (), "v@:@")
        .inst("removeObjectsInRange:", arr_remove_range as *const (), "v@:{_NSRange=QQ}")
        .inst("removeObjectsAtIndexes:", arr_remove_indexes as *const (), "v@:@")
        .inst("insertObjects:atIndexes:", arr_insert_indexes as *const (), "v@:@@")
        .inst("replaceObjectsAtIndexes:withObjects:", arr_replace_indexes as *const (), "v@:@@")
        .inst("replaceObjectsInRange:withObjectsFromArray:", arr_replace_range as *const (), "v@:{_NSRange=QQ}@")
        .inst("replaceObjectsInRange:withObjectsFromArray:range:", arr_replace_range_sub as *const (), "v@:{_NSRange=QQ}@{_NSRange=QQ}")
        .inst("removeObjectsInArray:", arr_remove_in_array as *const (), "v@:@")
        .inst("removeObject:inRange:", arr_remove_obj_range as *const (), "v@:@{_NSRange=QQ}")
        .inst("removeObjectIdenticalTo:", arr_remove_identical as *const (), "v@:@")
        .inst("removeObjectIdenticalTo:inRange:", arr_remove_identical_range as *const (), "v@:@{_NSRange=QQ}")
        .inst("setArray:", arr_set_array as *const (), "v@:@")
        .inst("filterUsingPredicate:", arr_filter_in_place as *const (), "v@:@");
}

fn reg_dict() {
    let _ = Class::new("NSDictionary", "NSObject")
        .toll()
        .meta("alloc", dict_alloc as *const (), "@@:")
        .meta("new", alloc_then_init as *const (), "@@:")
        .meta("dictionary", dict_empty as *const (), "@@:")
        .meta("dictionaryWithObject:forKey:", dict_one as *const (), "@@:@@")
        .meta("dictionaryWithObjects:forKeys:count:", dict_pairs as *const (), "@@:^@^@Q")
        .meta("dictionaryWithObjectsAndKeys:", dict_and_keys as *const (), "@@:@")
        .meta("dictionaryWithDictionary:", dict_from as *const (), "@@:@")
        .meta("dictionaryWithContentsOfFile:", dict_file as *const (), "@@:@")
        .meta("dictionaryWithContentsOfURL:", dict_url as *const (), "@@:@")
        .meta("dictionaryWithContentsOfURL:error:", dict_url_err as *const (), "@@:@^@")
        .inst("init", id_init as *const (), "@@:")
        .inst("initWithDictionary:", dict_init_dict as *const (), "@@:@")
        .inst("initWithDictionary:copyItems:", dict_init_dict_copy as *const (), "@@:@B")
        .inst("initWithObjects:forKeys:count:", dict_init_pairs as *const (), "@@:^@^@Q")
        .inst("initWithContentsOfFile:", dict_init_file as *const (), "@@:@")
        .inst("initWithContentsOfURL:", dict_init_url as *const (), "@@:@")
        .inst("writeToFile:atomically:", dict_write_file as *const (), "B@:@B")
        .inst("writeToURL:atomically:", plist_write_url as *const (), "B@:@B")
        .inst("writeToURL:error:", plist_write_url_err as *const (), "B@:@^@")
        .inst("count", dict_count as *const (), "Q@:")
        .inst("objectForKey:", dict_get as *const (), "@@:@")
        .inst("objectForKeyedSubscript:", dict_get_sub as *const (), "@@:@")
        .inst("__swift_objectForKeyedSubscript:", dict_get_sub as *const (), "@@:@")
        .inst("allKeys", dict_keys as *const (), "@@:")
        .inst("allValues", dict_vals as *const (), "@@:")
        .inst("keyEnumerator", dict_key_enum as *const (), "@@:")
        .inst("objectEnumerator", dict_obj_enum as *const (), "@@:")
        .inst("copy", dict_copy as *const (), "@@:")
        .inst("copyWithZone:", dict_copy_z as *const (), "@@:^v")
        .inst("mutableCopy", dict_mut_copy as *const (), "@@:")
        .inst("mutableCopyWithZone:", dict_mut_copy_z as *const (), "@@:^v")
        .inst("countByEnumeratingWithState:objects:count:", dict_fast_enum as *const (), "Q@:^v^@Q")
        .inst("enumerateKeysAndObjectsUsingBlock:", dict_enum_blk as *const (), "v@:@?")
        .inst("enumerateKeysAndObjectsWithOptions:usingBlock:", dict_enum_blk_opts as *const (), "v@:Q@?")
        // NSDictionary (NSFileAttributes)
        .inst("fileSize", dict_file_size as *const (), "Q@:")
        .inst("fileModificationDate", dict_file_mod as *const (), "@@:")
        .inst("fileCreationDate", dict_file_creat as *const (), "@@:")
        .inst("fileType", dict_file_type as *const (), "@@:")
        .inst("filePosixPermissions", dict_file_perms as *const (), "Q@:")
        .inst("fileOwnerAccountName", dict_file_owner as *const (), "@@:")
        .inst("fileGroupOwnerAccountName", dict_file_group as *const (), "@@:")
        .inst("fileSystemNumber", dict_file_sysno as *const (), "q@:")
        .inst("fileSystemFileNumber", dict_file_ino as *const (), "Q@:")
        .inst("fileExtensionHidden", dict_file_ext_hid as *const (), "B@:")
        .inst("fileIsImmutable", dict_file_imm as *const (), "B@:")
        .inst("fileIsAppendOnly", dict_file_app as *const (), "B@:")
        .inst("fileOwnerAccountID", dict_file_uid as *const (), "@@:")
        .inst("fileGroupOwnerAccountID", dict_file_gid as *const (), "@@:");
    let _ = Class::new("NSMutableDictionary", "NSDictionary")
        .meta("alloc", dict_alloc as *const (), "@@:")
        .meta("dictionary", dict_empty as *const (), "@@:")
        .meta("dictionaryWithCapacity:", dict_empty as *const (), "@@:Q")
        .inst("initWithCapacity:", id_init_cap as *const (), "@@:Q")
        .inst("setObject:forKey:", dict_set as *const (), "v@:@@")
        .inst("setObject:forKeyedSubscript:", dict_set_sub as *const (), "v@:@@")
        .inst("__swift_setObject:forKeyedSubscript:", dict_set_sub as *const (), "v@:@@")
        .inst("setValue:forKey:", dict_set_val as *const (), "v@:@@")
        .inst("removeObjectForKey:", dict_del as *const (), "v@:@")
        .inst("removeObjectsForKeys:", dict_del_keys as *const (), "v@:@")
        .inst("removeAllObjects", dict_clear as *const (), "v@:")
        .inst("setDictionary:", dict_set_dict as *const (), "v@:@")
        .inst("addEntriesFromDictionary:", dict_add_all as *const (), "v@:@");
}

fn reg_set() {
    let _ = Class::new("NSSet", "NSObject")
        .toll()
        .meta("alloc", set_alloc as *const (), "@@:")
        .meta("new", alloc_then_init as *const (), "@@:")
        .meta("set", set_empty as *const (), "@@:")
        .meta("setWithObject:", set_one as *const (), "@@:@")
        .meta("setWithObjects:", set_var as *const (), "@@:@")
        .meta("setWithObjects:count:", set_objs as *const (), "@@:^@Q")
        .meta("setWithArray:", set_from_arr as *const (), "@@:@")
        .meta("setWithSet:", set_from_set as *const (), "@@:@")
        .inst("init", id_init as *const (), "@@:")
        .inst("initWithObjects:count:", set_init_objs as *const (), "@@:^@Q")
        .inst("initWithArray:", set_init_arr as *const (), "@@:@")
        .inst("initWithSet:", set_init_set as *const (), "@@:@")
        .inst("initWithObjects:", set_init_var as *const (), "@@:@")
        .inst("count", set_count as *const (), "Q@:")
        .inst("containsObject:", set_contains as *const (), "B@:@")
        .inst("member:", set_member as *const (), "@@:@")
        .inst("__swift_member:", set_member as *const (), "@@:@")
        .inst("anyObject", set_any as *const (), "@@:")
        .inst("allObjects", set_all as *const (), "@@:")
        .inst("objectEnumerator", set_enum_obj as *const (), "@@:")
        .inst("countByEnumeratingWithState:objects:count:", set_fast_enum as *const (), "Q@:^v^@Q")
        .inst("enumerateObjectsUsingBlock:", set_enum_blk as *const (), "v@:@?")
        .inst("enumerateObjectsWithOptions:usingBlock:", set_enum_blk_opts as *const (), "v@:Q@?")
        .inst("isEqual:", set_equal as *const (), "B@:@")
        .inst("isEqualToSet:", set_equal as *const (), "B@:@")
        .inst("isSubsetOfSet:", set_subset as *const (), "B@:@")
        .inst("intersectsSet:", set_intersects as *const (), "B@:@")
        .inst("setByAddingObject:", set_adding_obj as *const (), "@@:@")
        .inst("setByAddingObjectsFromSet:", set_adding_set as *const (), "@@:@")
        .inst("setByAddingObjectsFromArray:", set_adding_arr as *const (), "@@:@")
        .inst("copy", set_copy as *const (), "@@:")
        .inst("copyWithZone:", set_copy_z as *const (), "@@:^v")
        .inst("mutableCopy", set_mut_copy as *const (), "@@:")
        .inst("mutableCopyWithZone:", set_mut_copy_z as *const (), "@@:^v");
    let _ = Class::new("NSMutableSet", "NSSet")
        .meta("alloc", set_alloc as *const (), "@@:")
        .meta("set", set_empty as *const (), "@@:")
        .meta("setWithCapacity:", set_empty as *const (), "@@:Q")
        .inst("initWithCapacity:", id_init_cap as *const (), "@@:Q")
        .inst("addObject:", set_add as *const (), "v@:@")
        .inst("removeObject:", set_remove as *const (), "v@:@")
        .inst("removeAllObjects", set_clear as *const (), "v@:")
        .inst("addObjectsFromArray:", set_add_all as *const (), "v@:@")
        .inst("unionSet:", set_union as *const (), "v@:@")
        .inst("minusSet:", set_minus as *const (), "v@:@")
        .inst("intersectSet:", set_intersect as *const (), "v@:@")
        .inst("setSet:", set_set_set as *const (), "v@:@");
    let _ = Class::new("NSCountedSet", "NSMutableSet");
}

fn arr_mut(cls: u64) -> bool {
    inherits(cls, "NSMutableArray")
}
fn dict_mut(cls: u64) -> bool {
    inherits(cls, "NSMutableDictionary")
}
fn set_mut(cls: u64) -> bool {
    inherits(cls, "NSMutableSet")
}

unsafe extern "C" fn id_init(this: u64, _: u64) -> u64 {
    this
}

unsafe extern "C" fn arr_alloc(cls: u64, _: u64) -> u64 {
    if cls != class("NSArray") && cls != class("NSMutableArray") {
        return objc::alloc_object(cls);
    }
    stamp(bridge::arr_new(&[], arr_mut(cls)) as u64, cls)
}
unsafe extern "C" fn arr_empty(cls: u64, _: u64) -> u64 {
    autorelease(arr_alloc(cls, 0))
}
unsafe extern "C" fn arr_one(cls: u64, _: u64, obj: u64) -> u64 {
    autorelease(stamp(bridge::arr_new(&[obj as _], arr_mut(cls)) as u64, cls))
}
unsafe extern "C" fn arr_objs(cls: u64, _: u64, ptr: *const u64, n: u64) -> u64 {
    let vals = raw_objs(ptr, n);
    autorelease(stamp(bridge::arr_new(&vals, arr_mut(cls)) as u64, cls))
}
unsafe extern "C" fn arr_var(cls: u64, _: u64, first: u64, mut ap: ...) -> u64 {
    let mut vals = vec![first as bridge::Obj];
    if first != 0 {
        loop {
            let n: u64 = ap.next_arg();
            if n == 0 {
                break;
            }
            vals.push(n as _);
        }
    } else {
        vals.clear();
    }
    autorelease(stamp(bridge::arr_new(&vals, arr_mut(cls)) as u64, cls))
}
unsafe extern "C" fn arr_from(cls: u64, _: u64, other: u64) -> u64 {
    let vals = bridge::arr_values(other as _);
    autorelease(stamp(bridge::arr_new(&vals, arr_mut(cls)) as u64, cls))
}
unsafe extern "C" fn arr_init_arr(this: u64, _: u64, other: u64) -> u64 {
    let cls = objc::object_get_class(this);
    let vals = if other != 0 { bridge::arr_values(other as _) } else { Vec::new() };
    let made = stamp(bridge::arr_new(&vals, arr_mut(cls)) as u64, cls);
    bridge::release(this as _);
    made
}
unsafe extern "C" fn arr_init_arr_copy(this: u64, _: u64, other: u64, _copy: u64) -> u64 {
    arr_init_arr(this, 0, other)
}
unsafe extern "C" fn arr_init_objs(this: u64, _: u64, ptr: *const u64, n: u64) -> u64 {
    let cls = objc::object_get_class(this);
    let made = stamp(bridge::arr_new(&raw_objs(ptr, n), arr_mut(cls)) as u64, cls);
    if this != made {
        release_msg(this);
    }
    made
}
fn raw_objs(ptr: *const u64, n: u64) -> Vec<bridge::Obj> {
    if ptr.is_null() || n == 0 {
        return Vec::new();
    }
    unsafe { std::slice::from_raw_parts(ptr, n as usize).iter().map(|p| *p as bridge::Obj).collect() }
}
unsafe extern "C" fn arr_count(this: u64, _: u64) -> u64 {
    bridge::arr_count(this as _) as u64
}
unsafe extern "C" fn arr_at(this: u64, _: u64, i: u64) -> u64 {
    bridge::arr_get(this as _, i as i64) as u64
}
unsafe extern "C" fn arr_first(this: u64, _: u64) -> u64 {
    if bridge::arr_count(this as _) == 0 { 0 } else { bridge::arr_get(this as _, 0) as u64 }
}
unsafe extern "C" fn arr_last(this: u64, _: u64) -> u64 {
    let n = bridge::arr_count(this as _);
    if n == 0 { 0 } else { bridge::arr_get(this as _, n - 1) as u64 }
}
unsafe extern "C" fn arr_contains(this: u64, _: u64, obj: u64) -> u64 {
    yes(bridge::arr_contains(this as _, obj as _))
}
unsafe extern "C" fn arr_index(this: u64, _: u64, obj: u64) -> u64 {
    let i = bridge::arr_index(this as _, obj as _);
    if i < 0 { i64::MAX as u64 } else { i as u64 }
}
fn arr_items_vec(a: u64) -> Vec<u64> {
    bridge::arr_values(a as _).into_iter().map(|p| p as u64).collect()
}

fn arr_from_items(items: &[u64]) -> u64 {
    let ptrs: Vec<*const std::ffi::c_void> = items.iter().map(|&p| p as *const std::ffi::c_void).collect();
    autorelease(bridge::arr_new(&ptrs, false) as u64)
}

unsafe extern "C" fn arr_adding_all(t: u64, _: u64, other: u64) -> u64 {
    let mut items = arr_items_vec(t);
    if other != 0 {
        items.extend(arr_items_vec(other));
    }
    arr_from_items(&items)
}

unsafe extern "C" fn arr_subarray(t: u64, _: u64, loc: u64, len: u64) -> u64 {
    let items = arr_items_vec(t);
    let lo = (loc as usize).min(items.len());
    let hi = lo.saturating_add(len as usize).min(items.len());
    arr_from_items(&items[lo..hi])
}

fn compare_by_sel(a: u64, b: u64, sel: u64) -> std::cmp::Ordering {
    if a == b || sel == 0 {
        return std::cmp::Ordering::Equal;
    }
    let r = unsafe { objc::msg_send_sel(a, sel, &[b]) } as i64;
    if r < 0 { std::cmp::Ordering::Less } else if r > 0 { std::cmp::Ordering::Greater } else { std::cmp::Ordering::Equal }
}

fn compare_by_blk(a: u64, b: u64, blk: u64) -> std::cmp::Ordering {
    if blk == 0 {
        return std::cmp::Ordering::Equal;
    }
    let fp = crate::frameworks::blocks::invoke_ptr(blk as *const u8);
    if fp == 0 {
        return std::cmp::Ordering::Equal;
    }
    let f: extern "C" fn(u64, u64, u64) -> i64 = unsafe { std::mem::transmute(fp as usize) };
    let r = f(blk, a, b);
    if r < 0 { std::cmp::Ordering::Less } else if r > 0 { std::cmp::Ordering::Greater } else { std::cmp::Ordering::Equal }
}

unsafe extern "C" fn arr_sort_sel(t: u64, _: u64, sel: u64) -> u64 {
    let mut items = arr_items_vec(t);
    items.sort_by(|&a, &b| compare_by_sel(a, b, sel));
    arr_from_items(&items)
}

unsafe extern "C" fn arr_sort_cmp(t: u64, _: u64, blk: u64) -> u64 {
    let mut items = arr_items_vec(t);
    items.sort_by(|&a, &b| compare_by_blk(a, b, blk));
    arr_from_items(&items)
}

unsafe extern "C" fn arr_sort_opts_cmp(t: u64, _: u64, _opts: u64, blk: u64) -> u64 {
    arr_sort_cmp(t, 0, blk)
}

fn compare_by_descs(a: u64, b: u64, descs: &[u64]) -> std::cmp::Ordering {
    for &d in descs {
        if d == 0 { continue; }
        let r = unsafe { objc::msg_send(d, "compareObject:toObject:", &[a, b]) } as i64;
        if r < 0 { return std::cmp::Ordering::Less; }
        if r > 0 { return std::cmp::Ordering::Greater; }
    }
    std::cmp::Ordering::Equal
}

unsafe extern "C" fn arr_sort_descs(t: u64, _: u64, descs_obj: u64) -> u64 {
    let mut items = arr_items_vec(t);
    let descs = arr_items_vec(descs_obj);
    items.sort_by(|&a, &b| compare_by_descs(a, b, &descs));
    arr_from_items(&items)
}

unsafe extern "C" fn arr_sort_fn(t: u64, _: u64, func: u64, ctx: u64) -> u64 {
    let mut items = arr_items_vec(t);
    if func != 0 {
        let fp = crate::rosetta::bridge::ensure_host_callable(func);
        let f: extern "C" fn(u64, u64, u64) -> i64 = unsafe { std::mem::transmute(fp as usize) };
        items.sort_by(|&a, &b| {
            let r = f(a, b, ctx);
            if r < 0 { std::cmp::Ordering::Less } else if r > 0 { std::cmp::Ordering::Greater } else { std::cmp::Ordering::Equal }
        });
    }
    arr_from_items(&items)
}

unsafe extern "C" fn arr_filter_pred(t: u64, _: u64, pred: u64) -> u64 {
    let items = arr_items_vec(t);
    if pred == 0 {
        return arr_from_items(&items);
    }
    let mut out = Vec::new();
    for item in items {
        if objc::msg_send(pred, "evaluateWithObject:", &[item]) & 1 != 0 {
            out.push(item);
        }
    }
    arr_from_items(&out)
}

unsafe extern "C" fn arr_index_id(t: u64, _: u64, obj: u64) -> u64 {
    arr_items_vec(t).iter().position(|&x| x == obj).map(|i| i as u64).unwrap_or(i64::MAX as u64)
}

unsafe extern "C" fn arr_is_equal(t: u64, _: u64, other: u64) -> u64 {
    if t == other { return 1; }
    if other == 0 { return 0; }
    let a = arr_items_vec(t);
    let b = arr_items_vec(other);
    if a.len() != b.len() { return 0; }
    for (x, y) in a.iter().zip(b.iter()) {
        if *x != *y && objc::msg_send(*x, "isEqual:", &[*y]) & 1 == 0 {
            return 0;
        }
    }
    1
}

fn arr_replace_all(t: u64, items: &[u64]) {
    let retained: Vec<u64> = items.iter().map(|&p| objc::retain_object(p)).collect();
    bridge::arr_clear(t as _);
    for p in retained {
        bridge::arr_append(t as _, p as _);
        objc::release_object(p);
    }
}

unsafe extern "C" fn arr_mut_sort_sel(t: u64, _: u64, sel: u64) {
    let mut items = arr_items_vec(t);
    items.sort_by(|&a, &b| compare_by_sel(a, b, sel));
    arr_replace_all(t, &items);
}

unsafe extern "C" fn arr_mut_sort_cmp(t: u64, _: u64, blk: u64) {
    let mut items = arr_items_vec(t);
    items.sort_by(|&a, &b| compare_by_blk(a, b, blk));
    arr_replace_all(t, &items);
}

unsafe extern "C" fn arr_mut_sort_opts_cmp(t: u64, _: u64, _opts: u64, blk: u64) {
    arr_mut_sort_cmp(t, 0, blk);
}

unsafe extern "C" fn arr_mut_sort_descs(t: u64, _: u64, descs_obj: u64) {
    let mut items = arr_items_vec(t);
    let descs = arr_items_vec(descs_obj);
    items.sort_by(|&a, &b| compare_by_descs(a, b, &descs));
    arr_replace_all(t, &items);
}

unsafe extern "C" fn arr_adding(this: u64, _: u64, obj: u64) -> u64 {
    let mut vals = bridge::arr_values(this as _);
    vals.push(obj as _);
    autorelease(bridge::arr_new(&vals, false) as u64)
}
/// `-componentsJoinedByString:` joins each element's `-description` (numbers read as digits).
unsafe extern "C" fn arr_join(this: u64, _: u64, sep: u64) -> u64 {
    let parts: Vec<String> = bridge::arr_values(this as _)
        .into_iter()
        .map(|p| match bridge::str_text(p) {
            Some(s) => s,
            None if p.is_null() => String::new(),
            None => text(objc::msg_send(p as u64, "description", &[])),
        })
        .collect();
    ns(&parts.join(&text(sep)))
}
unsafe extern "C" fn arr_copy(this: u64, _: u64) -> u64 {
    objc::msg_send(this, "copyWithZone:", &[0])
}
unsafe extern "C" fn arr_copy_z(this: u64, _: u64, _zone: u64) -> u64 {
    if bridge::is_mutable(this as _) { bridge::arr_copy(this as _) as u64 } else { bridge::retain(this as _) as u64 }
}
unsafe extern "C" fn arr_mut_copy(this: u64, _: u64) -> u64 {
    objc::msg_send(this, "mutableCopyWithZone:", &[0])
}
unsafe extern "C" fn arr_mut_copy_z(this: u64, _: u64, _zone: u64) -> u64 {
    bridge::arr_mut_copy(this as _) as u64
}
/// Fast enumeration. State is the Apple layout: state, itemsPtr, mutationsPtr, extra[5].
unsafe extern "C" fn arr_enum(this: u64, _: u64, state: *mut u64, stack: *mut u64, stack_len: u64) -> u64 {
    if state.is_null() || stack.is_null() || stack_len == 0 {
        return 0;
    }
    let n = bridge::arr_count(this as _) as u64;
    let start = unsafe { *state };
    if start >= n {
        return 0;
    }
    let take = (n - start).min(stack_len);
    for i in 0..take {
        unsafe { *stack.add(i as usize) = bridge::arr_get(this as _, (start + i) as i64) as u64 };
    }
    unsafe {
        *state = start + take;
        *state.add(1) = stack as u64;
        if *state.add(2) == 0 {
            *state.add(2) = state.add(4) as u64;
            *state.add(4) = 1;
        }
    }
    take
}
unsafe extern "C" fn arr_add(this: u64, _: u64, obj: u64) {
    bridge::arr_append(this as _, obj as _);
}
unsafe extern "C" fn arr_insert(this: u64, _: u64, obj: u64, i: u64) {
    bridge::arr_insert(this as _, i as i64, obj as _);
}
unsafe extern "C" fn arr_remove_at(this: u64, _: u64, i: u64) {
    bridge::arr_remove(this as _, i as i64);
}
unsafe extern "C" fn arr_remove_last(this: u64, _: u64) {
    let n = bridge::arr_count(this as _);
    if n > 0 {
        bridge::arr_remove(this as _, n - 1);
    }
}
unsafe extern "C" fn arr_clear(this: u64, _: u64) {
    bridge::arr_clear(this as _);
}
/// `-removeObject:` removes every element equal to `obj`, not just the first.
unsafe extern "C" fn arr_remove_obj(this: u64, _: u64, obj: u64) {
    let n = bridge::arr_count(this as _);
    arr_remove_matching(this, NSRange::new(0, n.max(0) as u64), |x| x == obj || bridge::equal(x as _, obj as _) || (x != 0 && obj != 0 && objc::msg_send(x, "isEqual:", &[obj]) & 1 != 0));
}
/// Removes the elements inside `range` that `matches`, from the end so indexes stay valid.
fn arr_remove_matching(this: u64, range: NSRange, matches: impl Fn(u64) -> bool) {
    let n = bridge::arr_count(this as _).max(0) as u64;
    let lo = range.location.min(n);
    let hi = range.location.saturating_add(range.length).min(n);
    for i in (lo..hi).rev() {
        if matches(bridge::arr_get(this as _, i as i64) as u64) {
            bridge::arr_remove(this as _, i as i64);
        }
    }
}
unsafe extern "C" fn arr_remove_range(this: u64, _: u64, r: NSRange) {
    arr_remove_matching(this, r, |_| true);
}
unsafe extern "C" fn arr_remove_indexes(this: u64, _: u64, set: u64) {
    for i in super::indexset::indexes_of(set).into_iter().rev() {
        bridge::arr_remove(this as _, i as i64);
    }
}
unsafe extern "C" fn arr_insert_indexes(this: u64, _: u64, objs: u64, set: u64) {
    let items = arr_items_vec(objs);
    for (i, obj) in super::indexset::indexes_of(set).into_iter().zip(items) {
        bridge::arr_insert(this as _, i as i64, obj as _);
    }
}
unsafe extern "C" fn arr_replace_indexes(this: u64, _: u64, set: u64, objs: u64) {
    let items = arr_items_vec(objs);
    for (i, obj) in super::indexset::indexes_of(set).into_iter().zip(items) {
        bridge::arr_set(this as _, i as i64, obj as _);
    }
}
fn arr_splice(this: u64, r: NSRange, with: &[u64]) {
    let mut items = arr_items_vec(this);
    let lo = (r.location as usize).min(items.len());
    let hi = lo.saturating_add(r.length as usize).min(items.len());
    items.splice(lo..hi, with.iter().copied());
    arr_replace_all(this, &items);
}
unsafe extern "C" fn arr_replace_range(this: u64, _: u64, r: NSRange, other: u64) {
    arr_splice(this, r, &arr_items_vec(other));
}
unsafe extern "C" fn arr_replace_range_sub(this: u64, _: u64, r: NSRange, other: u64, sub: NSRange) {
    let from = arr_items_vec(other);
    let lo = (sub.location as usize).min(from.len());
    let hi = lo.saturating_add(sub.length as usize).min(from.len());
    arr_splice(this, r, &from[lo..hi]);
}
unsafe extern "C" fn arr_remove_in_array(this: u64, _: u64, other: u64) {
    let drop: Vec<u64> = arr_items_vec(other);
    let n = bridge::arr_count(this as _).max(0) as u64;
    arr_remove_matching(this, NSRange::new(0, n), |x| drop.iter().any(|&d| d == x || bridge::equal(d as _, x as _) || (x != 0 && objc::msg_send(x, "isEqual:", &[d]) & 1 != 0)));
}
unsafe extern "C" fn arr_remove_obj_range(this: u64, _: u64, obj: u64, r: NSRange) {
    arr_remove_matching(this, r, |x| x == obj || bridge::equal(x as _, obj as _) || (x != 0 && obj != 0 && objc::msg_send(x, "isEqual:", &[obj]) & 1 != 0));
}
unsafe extern "C" fn arr_remove_identical(this: u64, _: u64, obj: u64) {
    let n = bridge::arr_count(this as _).max(0) as u64;
    arr_remove_matching(this, NSRange::new(0, n), |x| x == obj);
}
unsafe extern "C" fn arr_remove_identical_range(this: u64, _: u64, obj: u64, r: NSRange) {
    arr_remove_matching(this, r, |x| x == obj);
}
unsafe extern "C" fn arr_set_array(this: u64, _: u64, other: u64) {
    if this != other {
        arr_replace_all(this, &arr_items_vec(other));
    }
}
unsafe extern "C" fn arr_filter_in_place(this: u64, _: u64, pred: u64) {
    if pred == 0 {
        return;
    }
    let n = bridge::arr_count(this as _).max(0) as u64;
    arr_remove_matching(this, NSRange::new(0, n), |x| objc::msg_send(pred, "evaluateWithObject:", &[x]) & 1 == 0);
}
unsafe extern "C" fn arr_replace(this: u64, _: u64, i: u64, obj: u64) {
    bridge::arr_set(this as _, i as i64, obj as _);
}
unsafe extern "C" fn arr_set_sub(this: u64, _: u64, obj: u64, i: u64) {
    arr_replace(this, 0, i, obj);
}
unsafe extern "C" fn arr_add_all(this: u64, _: u64, other: u64) {
    for v in bridge::arr_values(other as _) {
        bridge::arr_append(this as _, v);
    }
}
unsafe extern "C" fn arr_swap(this: u64, _: u64, a: u64, b: u64) {
    let x = bridge::arr_get(this as _, a as i64);
    let y = bridge::arr_get(this as _, b as i64);
    bridge::arr_set(this as _, a as i64, y);
    bridge::arr_set(this as _, b as i64, x);
}

unsafe extern "C" fn dict_alloc(cls: u64, _: u64) -> u64 {
    if cls != class("NSDictionary") && cls != class("NSMutableDictionary") {
        return objc::alloc_object(cls);
    }
    stamp(bridge::dict_new(dict_mut(cls)) as u64, cls)
}
unsafe extern "C" fn dict_empty(cls: u64, _: u64) -> u64 {
    autorelease(dict_alloc(cls, 0))
}
unsafe extern "C" fn dict_one(cls: u64, _: u64, obj: u64, key: u64) -> u64 {
    autorelease(stamp(bridge::dict_from(&[key as _], &[obj as _], dict_mut(cls)) as u64, cls))
}
unsafe extern "C" fn dict_pairs(cls: u64, _: u64, objs: *const u64, keys: *const u64, n: u64) -> u64 {
    let o = raw_objs(objs, n);
    let k = raw_objs(keys, n);
    autorelease(stamp(bridge::dict_from(&k, &o, dict_mut(cls)) as u64, cls))
}
unsafe extern "C" fn dict_and_keys(cls: u64, _: u64, first: u64, mut ap: ...) -> u64 {
    let mut objs = Vec::new();
    let mut keys = Vec::new();
    if first != 0 {
        let key: u64 = ap.next_arg();
        if key != 0 {
            objs.push(first as bridge::Obj);
            keys.push(key as bridge::Obj);
            loop {
                let o: u64 = ap.next_arg();
                if o == 0 {
                    break;
                }
                let k: u64 = ap.next_arg();
                if k == 0 {
                    break;
                }
                objs.push(o as _);
                keys.push(k as _);
            }
        }
    }
    autorelease(stamp(bridge::dict_from(&keys, &objs, dict_mut(cls)) as u64, cls))
}
unsafe extern "C" fn dict_from(cls: u64, _: u64, other: u64) -> u64 {
    let pairs = bridge::dict_pairs(other as _);
    let (k, v): (Vec<_>, Vec<_>) = pairs.into_iter().unzip();
    autorelease(stamp(bridge::dict_from(&k, &v, dict_mut(cls)) as u64, cls))
}
unsafe extern "C" fn dict_count(this: u64, _: u64) -> u64 {
    bridge::dict_count(this as _) as u64
}
unsafe extern "C" fn dict_get(this: u64, _: u64, key: u64) -> u64 {
    bridge::dict_get(this as _, key as _) as u64
}
unsafe extern "C" fn dict_get_sub(this: u64, _: u64, key: u64) -> u64 {
    if bridge::type_id(this as _) == 0 {
        return objc::msg_send(this, "objectForKey:", &[key]);
    }
    bridge::dict_get(this as _, key as _) as u64
}
unsafe fn dict_attr(this: u64, key: &str) -> u64 {
    let k = bridge::str_new(key, false);
    let v = bridge::dict_get(this as _, k) as u64;
    bridge::release(k);
    v
}
unsafe extern "C" fn dict_file_size(this: u64, _: u64) -> u64 {
    let v = dict_attr(this, "NSFileSize");
    if v != 0 { objc::msg_send(v, "unsignedLongLongValue", &[]) } else { 0 }
}
unsafe extern "C" fn dict_file_mod(this: u64, _: u64) -> u64 { dict_attr(this, "NSFileModificationDate") }
unsafe extern "C" fn dict_file_creat(this: u64, _: u64) -> u64 {
    let v = dict_attr(this, "NSFileCreationDate");
    if v != 0 { v } else { dict_attr(this, "NSFileModificationDate") }
}
unsafe extern "C" fn dict_file_type(this: u64, _: u64) -> u64 { dict_attr(this, "NSFileType") }
unsafe extern "C" fn dict_file_perms(this: u64, _: u64) -> u64 {
    let v = dict_attr(this, "NSFilePosixPermissions");
    if v != 0 { objc::msg_send(v, "unsignedLongLongValue", &[]) } else { 0o644 }
}
unsafe extern "C" fn dict_file_owner(this: u64, _: u64) -> u64 { dict_attr(this, "NSFileOwnerAccountName") }
unsafe extern "C" fn dict_file_group(this: u64, _: u64) -> u64 { dict_attr(this, "NSFileGroupOwnerAccountName") }
unsafe extern "C" fn dict_file_sysno(this: u64, _: u64) -> i64 {
    let v = dict_attr(this, "NSFileSystemNumber");
    if v != 0 { objc::msg_send(v, "integerValue", &[]) as i64 } else { 0 }
}
unsafe extern "C" fn dict_file_ino(this: u64, _: u64) -> u64 {
    let v = dict_attr(this, "NSFileSystemFileNumber");
    if v != 0 { objc::msg_send(v, "unsignedLongLongValue", &[]) } else { 0 }
}
unsafe extern "C" fn dict_file_ext_hid(this: u64, _: u64) -> u8 {
    let v = dict_attr(this, "NSFileExtensionHidden");
    if v != 0 { objc::msg_send(v, "boolValue", &[]) as u8 } else { 0 }
}
unsafe extern "C" fn dict_file_imm(this: u64, _: u64) -> u8 {
    let v = dict_attr(this, "NSFileImmutable");
    if v != 0 { objc::msg_send(v, "boolValue", &[]) as u8 } else { 0 }
}
unsafe extern "C" fn dict_file_app(this: u64, _: u64) -> u8 {
    let v = dict_attr(this, "NSFileAppendOnly");
    if v != 0 { objc::msg_send(v, "boolValue", &[]) as u8 } else { 0 }
}
unsafe extern "C" fn dict_file_uid(this: u64, _: u64) -> u64 { dict_attr(this, "NSFileOwnerAccountID") }
unsafe extern "C" fn dict_file_gid(this: u64, _: u64) -> u64 { dict_attr(this, "NSFileGroupOwnerAccountID") }
unsafe extern "C" fn dict_keys(this: u64, _: u64) -> u64 {
    let pairs = bridge::dict_pairs(this as _);
    let keys: Vec<_> = pairs.iter().map(|(k, _)| *k).collect();
    autorelease(bridge::arr_new(&keys, false) as u64)
}
unsafe extern "C" fn dict_vals(this: u64, _: u64) -> u64 {
    let pairs = bridge::dict_pairs(this as _);
    let vals: Vec<_> = pairs.iter().map(|(_, v)| *v).collect();
    autorelease(bridge::arr_new(&vals, false) as u64)
}
unsafe extern "C" fn dict_copy(this: u64, _: u64) -> u64 {
    objc::msg_send(this, "copyWithZone:", &[0])
}
unsafe extern "C" fn dict_copy_z(this: u64, _: u64, _zone: u64) -> u64 {
    if bridge::is_mutable(this as _) { bridge::dict_copy(this as _) as u64 } else { bridge::retain(this as _) as u64 }
}
unsafe extern "C" fn dict_mut_copy(this: u64, _: u64) -> u64 {
    objc::msg_send(this, "mutableCopyWithZone:", &[0])
}
unsafe extern "C" fn dict_mut_copy_z(this: u64, _: u64, _zone: u64) -> u64 {
    bridge::dict_mut_copy(this as _) as u64
}
unsafe extern "C" fn dict_set(this: u64, _: u64, obj: u64, key: u64) {
    if obj == 0 {
        bridge::dict_remove(this as _, key as _);
    } else {
        bridge::dict_set(this as _, key as _, obj as _);
    }
}
unsafe extern "C" fn dict_set_sub(this: u64, _: u64, obj: u64, key: u64) {
    if bridge::type_id(this as _) == 0 {
        if obj == 0 {
            objc::msg_send(this, "removeObjectForKey:", &[key]);
        } else {
            objc::msg_send(this, "setObject:forKey:", &[obj, key]);
        }
        return;
    }
    dict_set(this, 0, obj, key);
}
unsafe extern "C" fn dict_del(this: u64, _: u64, key: u64) {
    bridge::dict_remove(this as _, key as _);
}
unsafe extern "C" fn dict_set_val(this: u64, _: u64, val: u64, key: u64) {
    dict_set_sub(this, 0, val, key);
}
unsafe extern "C" fn dict_del_keys(this: u64, _: u64, keys: u64) {
    if keys == 0 { return; }
    for k in bridge::arr_values(keys as _) {
        if bridge::type_id(this as _) != 0 {
            bridge::dict_remove(this as _, k);
        } else {
            objc::msg_send(this, "removeObjectForKey:", &[k as u64]);
        }
    }
}
unsafe extern "C" fn dict_clear(this: u64, _: u64) {
    if bridge::type_id(this as _) != 0 {
        bridge::dict_clear(this as _);
    } else {
        let keys = objc::msg_send(this, "allKeys", &[]);
        if keys != 0 {
            dict_del_keys(this, 0, keys);
        }
    }
}
unsafe extern "C" fn dict_set_dict(this: u64, _: u64, other: u64) {
    if this == other { return; }
    dict_clear(this, 0);
    dict_add_all(this, 0, other);
}
unsafe extern "C" fn dict_init_dict(this: u64, _: u64, other: u64) -> u64 {
    dict_add_all(this, 0, other);
    this
}
unsafe extern "C" fn dict_init_dict_copy(this: u64, _: u64, other: u64, _copy: u8) -> u64 {
    dict_add_all(this, 0, other);
    this
}
unsafe extern "C" fn dict_init_pairs(this: u64, _: u64, objs: *const u64, keys: *const u64, n: u64) -> u64 {
    let o = raw_objs(objs, n);
    let k = raw_objs(keys, n);
    for (kk, vv) in k.into_iter().zip(o.into_iter()) {
        if bridge::type_id(this as _) != 0 {
            bridge::dict_set(this as _, kk, vv);
        } else {
            objc::msg_send(this, "setObject:forKey:", &[vv as u64, kk as u64]);
        }
    }
    this
}
unsafe extern "C" fn dict_add_all(this: u64, _: u64, other: u64) {
    if other == 0 { return; }
    if bridge::type_id(other as _) != 0 {
        for (k, v) in bridge::dict_pairs(other as _) {
            if bridge::type_id(this as _) != 0 {
                bridge::dict_set(this as _, k, v);
            } else {
                objc::msg_send(this, "setObject:forKey:", &[v as u64, k as u64]);
            }
        }
        return;
    }
    let en = objc::msg_send(other, "keyEnumerator", &[]);
    if en == 0 { return; }
    if bridge::type_id(en as _) != 0 {
        for k in bridge::arr_values(en as _) {
            let v = objc::msg_send(other, "objectForKey:", &[k as u64]);
            if v != 0 {
                if bridge::type_id(this as _) != 0 {
                    bridge::dict_set(this as _, k, v as _);
                } else {
                    objc::msg_send(this, "setObject:forKey:", &[v, k as u64]);
                }
            }
        }
    } else {
        for _ in 0..100000 {
            let k = objc::msg_send(en, "nextObject", &[]);
            if k == 0 { break; }
            let v = objc::msg_send(other, "objectForKey:", &[k]);
            if v != 0 {
                if bridge::type_id(this as _) != 0 {
                    bridge::dict_set(this as _, k as _, v as _);
                } else {
                    objc::msg_send(this, "setObject:forKey:", &[v, k]);
                }
            }
        }
    }
}

unsafe extern "C" fn set_alloc(cls: u64, _: u64) -> u64 {
    if cls != class("NSSet") && cls != class("NSMutableSet") && cls != class("NSCountedSet") {
        return objc::alloc_object(cls);
    }
    stamp(bridge::set_new(&[], set_mut(cls)) as u64, cls)
}
unsafe extern "C" fn set_empty(cls: u64, _: u64) -> u64 {
    autorelease(set_alloc(cls, 0))
}
unsafe extern "C" fn set_one(cls: u64, _: u64, obj: u64) -> u64 {
    autorelease(stamp(bridge::set_new(&[obj as _], set_mut(cls)) as u64, cls))
}
unsafe extern "C" fn set_objs(cls: u64, _: u64, ptr: *const u64, n: u64) -> u64 {
    autorelease(stamp(bridge::set_new(&raw_objs(ptr, n), set_mut(cls)) as u64, cls))
}
unsafe extern "C" fn set_from_arr(cls: u64, _: u64, arr: u64) -> u64 {
    autorelease(stamp(bridge::set_new(&bridge::arr_values(arr as _), set_mut(cls)) as u64, cls))
}
unsafe extern "C" fn set_count(this: u64, _: u64) -> u64 {
    bridge::set_count(this as _) as u64
}
unsafe extern "C" fn set_contains(this: u64, _: u64, obj: u64) -> u64 {
    yes(bridge::set_contains(this as _, obj as _))
}
unsafe extern "C" fn set_member(this: u64, _: u64, obj: u64) -> u64 {
    if bridge::set_contains(this as _, obj as _) { obj } else { 0 }
}
unsafe extern "C" fn set_any(this: u64, _: u64) -> u64 {
    bridge::set_values(this as _).first().copied().unwrap_or(std::ptr::null()) as u64
}
unsafe extern "C" fn set_all(this: u64, _: u64) -> u64 {
    autorelease(bridge::arr_new(&bridge::set_values(this as _), false) as u64)
}
unsafe extern "C" fn set_copy(this: u64, _: u64) -> u64 {
    if bridge::is_mutable(this as _) { bridge::set_copy(this as _) as u64 } else { bridge::retain(this as _) as u64 }
}
unsafe extern "C" fn set_mut_copy(this: u64, _: u64) -> u64 {
    bridge::set_mut_copy(this as _) as u64
}
unsafe extern "C" fn set_add(this: u64, _: u64, obj: u64) {
    bridge::set_add(this as _, obj as _);
}
unsafe extern "C" fn set_remove(this: u64, _: u64, obj: u64) {
    bridge::set_remove(this as _, obj as _);
}
unsafe extern "C" fn set_clear(this: u64, _: u64) {
    bridge::set_clear(this as _);
}
unsafe extern "C" fn set_add_all(this: u64, _: u64, arr: u64) {
    for v in bridge::arr_values(arr as _) {
        bridge::set_add(this as _, v);
    }
}
unsafe extern "C" fn set_var(cls: u64, _: u64, first: u64, mut ap: ...) -> u64 {
    let mut vals = Vec::new();
    if first != 0 {
        vals.push(first as bridge::Obj);
        loop {
            let n: u64 = ap.next_arg();
            if n == 0 { break; }
            vals.push(n as _);
        }
    }
    autorelease(stamp(bridge::set_new(&vals, set_mut(cls)) as u64, cls))
}
unsafe extern "C" fn set_from_set(cls: u64, _: u64, other: u64) -> u64 {
    autorelease(stamp(bridge::set_new(&bridge::set_values(other as _), set_mut(cls)) as u64, cls))
}
unsafe extern "C" fn set_init_objs(this: u64, _: u64, ptr: *const u64, n: u64) -> u64 {
    let cls = objc::object_get_class(this);
    let made = stamp(bridge::set_new(&raw_objs(ptr, n), set_mut(cls)) as u64, cls);
    if this != made { release_msg(this); }
    made
}
unsafe extern "C" fn set_init_arr(this: u64, _: u64, arr: u64) -> u64 {
    let cls = objc::object_get_class(this);
    let made = stamp(bridge::set_new(&bridge::arr_values(arr as _), set_mut(cls)) as u64, cls);
    if this != made { release_msg(this); }
    made
}
unsafe extern "C" fn set_init_set(this: u64, _: u64, other: u64) -> u64 {
    let cls = objc::object_get_class(this);
    let made = stamp(bridge::set_new(&bridge::set_values(other as _), set_mut(cls)) as u64, cls);
    if this != made { release_msg(this); }
    made
}
unsafe extern "C" fn set_init_var(this: u64, _: u64, first: u64, mut ap: ...) -> u64 {
    let mut vals = Vec::new();
    if first != 0 {
        vals.push(first as bridge::Obj);
        loop {
            let n: u64 = ap.next_arg();
            if n == 0 { break; }
            vals.push(n as _);
        }
    }
    let cls = objc::object_get_class(this);
    let made = stamp(bridge::set_new(&vals, set_mut(cls)) as u64, cls);
    if this != made { release_msg(this); }
    made
}
unsafe extern "C" fn id_init_cap(this: u64, _: u64, _cap: u64) -> u64 { this }
unsafe extern "C" fn set_copy_z(this: u64, cmd: u64, _: u64) -> u64 { set_copy(this, cmd) }
unsafe extern "C" fn set_mut_copy_z(this: u64, cmd: u64, _: u64) -> u64 { set_mut_copy(this, cmd) }
unsafe extern "C" fn set_enum_obj(this: u64, cmd: u64) -> u64 {
    let a = set_all(this, cmd);
    unsafe { objc::msg_send(a, "objectEnumerator", &[]) }
}
unsafe extern "C" fn set_fast_enum(this: u64, _: u64, state: *mut FastEnum, buf: *mut u64, len: usize) -> usize {
    let items: Vec<u64> = bridge::set_values(this as _).into_iter().map(|p| p as u64).collect();
    fast_enum_slice(&items, state, buf, len)
}
unsafe extern "C" fn set_equal(this: u64, _: u64, other: u64) -> u64 {
    if this == other { return 1; }
    if other == 0 { return 0; }
    let a = bridge::set_values(this as _);
    if a.len() as i64 != bridge::set_count(other as _) { return 0; }
    yes(a.iter().all(|&x| bridge::set_contains(other as _, x)))
}
unsafe extern "C" fn set_subset(this: u64, _: u64, other: u64) -> u64 {
    if other == 0 { return 0; }
    yes(bridge::set_values(this as _).iter().all(|&x| bridge::set_contains(other as _, x)))
}
unsafe extern "C" fn set_intersects(this: u64, _: u64, other: u64) -> u64 {
    if other == 0 { return 0; }
    yes(bridge::set_values(this as _).iter().any(|&x| bridge::set_contains(other as _, x)))
}
unsafe extern "C" fn set_adding_obj(this: u64, _: u64, obj: u64) -> u64 {
    let mut vals = bridge::set_values(this as _);
    if obj != 0 { vals.push(obj as _); }
    autorelease(bridge::set_new(&vals, false) as u64)
}
unsafe extern "C" fn set_adding_set(this: u64, _: u64, other: u64) -> u64 {
    let mut vals = bridge::set_values(this as _);
    vals.extend(bridge::set_values(other as _));
    autorelease(bridge::set_new(&vals, false) as u64)
}
unsafe extern "C" fn set_adding_arr(this: u64, _: u64, arr: u64) -> u64 {
    let mut vals = bridge::set_values(this as _);
    vals.extend(bridge::arr_values(arr as _));
    autorelease(bridge::set_new(&vals, false) as u64)
}
unsafe extern "C" fn set_union(this: u64, _: u64, other: u64) {
    for v in bridge::set_values(other as _) { bridge::set_add(this as _, v); }
}
unsafe extern "C" fn set_minus(this: u64, _: u64, other: u64) {
    for v in bridge::set_values(other as _) { bridge::set_remove(this as _, v); }
}
unsafe extern "C" fn set_intersect(this: u64, _: u64, other: u64) {
    let cur = bridge::set_values(this as _);
    for v in cur {
        if !bridge::set_contains(other as _, v) {
            bridge::set_remove(this as _, v);
        }
    }
}
unsafe extern "C" fn set_set_set(this: u64, _: u64, other: u64) {
    bridge::set_clear(this as _);
    for v in bridge::set_values(other as _) { bridge::set_add(this as _, v); }
}

// ---------------------------------------------------------------- NSHashTable / NSMapTable

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

const OPT_WEAK: u64 = 5;
const OPT_STRONG: u64 = 0;

struct HashTbl {
    opts: u64,
    items: Vec<u64>,
}
struct MapTbl {
    kopts: u64,
    vopts: u64,
    entries: Vec<(u64, u64)>,
}

static HASH_TABLES: LazyLock<Mutex<HashMap<u64, HashTbl>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static MAP_TABLES: LazyLock<Mutex<HashMap<u64, MapTbl>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn is_strong_opt(opts: u64) -> bool {
    (opts & 0xff) == OPT_STRONG
}
fn is_opaque_opt(opts: u64) -> bool {
    (opts & 0xff) == 2
}
fn tbl_eq(a: u64, b: u64, opts: u64) -> bool {
    if a == b {
        return true;
    }
    if a == 0 || b == 0 || (opts & 0x200 != 0) || is_opaque_opt(opts) {
        return false;
    }
    unsafe { objc::msg_send(a, "isEqual:", &[b]) & 0xff != 0 }
}

fn reg_hash_map_tables() {
    let _ = Class::new("NSHashTable", "NSObject")
        .meta("hashTableWithOptions:", ht_with_opts as *const (), "@@:Q")
        .meta("weakObjectsHashTable", ht_weak as *const (), "@@:")
        .meta("strongObjectsHashTable", ht_strong as *const (), "@@:")
        .inst("init", ht_init as *const (), "@@:")
        .inst("initWithOptions:capacity:", ht_init_opts as *const (), "@@:QQ")
        .inst("count", ht_count as *const (), "Q@:")
        .inst("addObject:", ht_add as *const (), "v@:@")
        .inst("removeObject:", ht_remove as *const (), "v@:@")
        .inst("removeAllObjects", ht_clear as *const (), "v@:")
        .inst("containsObject:", ht_contains as *const (), "B@:@")
        .inst("member:", ht_member as *const (), "@@:@")
        .inst("anyObject", ht_any as *const (), "@@:")
        .inst("allObjects", ht_all as *const (), "@@:")
        .inst("setRepresentation", ht_set as *const (), "@@:")
        .inst("objectEnumerator", ht_enum_obj as *const (), "@@:")
        .inst("countByEnumeratingWithState:objects:count:", ht_fast_enum as *const (), "Q@:^v^@Q")
        .inst("dealloc", ht_dealloc as *const (), "v@:");

    let _ = Class::new("NSMapTable", "NSObject")
        .meta("mapTableWithKeyOptions:valueOptions:", mt_with_opts as *const (), "@@:QQ")
        .meta("strongToStrongObjectsMapTable", mt_ss as *const (), "@@:")
        .meta("weakToStrongObjectsMapTable", mt_ws as *const (), "@@:")
        .meta("strongToWeakObjectsMapTable", mt_sw as *const (), "@@:")
        .meta("weakToWeakObjectsMapTable", mt_ww as *const (), "@@:")
        .inst("init", mt_init as *const (), "@@:")
        .inst("initWithKeyOptions:valueOptions:capacity:", mt_init_opts as *const (), "@@:QQQ")
        .inst("count", mt_count as *const (), "Q@:")
        .inst("objectForKey:", mt_get as *const (), "@@:@")
        .inst("setObject:forKey:", mt_set as *const (), "v@:@@")
        .inst("removeObjectForKey:", mt_rm as *const (), "v@:@")
        .inst("removeAllObjects", mt_clear as *const (), "v@:")
        .inst("dictionaryRepresentation", mt_dict as *const (), "@@:")
        .inst("keyEnumerator", mt_keys as *const (), "@@:")
        .inst("objectEnumerator", mt_vals as *const (), "@@:")
        .inst("countByEnumeratingWithState:objects:count:", mt_fast_enum as *const (), "Q@:^v^@Q")
        .inst("dealloc", mt_dealloc as *const (), "v@:");
}

unsafe extern "C" fn ht_with_opts(cls: u64, _: u64, opts: u64) -> u64 {
    let o = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let o = unsafe { objc::msg_send(o, "initWithOptions:capacity:", &[opts, 0]) };
    autorelease(o)
}
unsafe extern "C" fn ht_weak(cls: u64, cmd: u64) -> u64 { ht_with_opts(cls, cmd, OPT_WEAK) }
unsafe extern "C" fn ht_strong(cls: u64, cmd: u64) -> u64 { ht_with_opts(cls, cmd, OPT_STRONG) }
unsafe extern "C" fn ht_init(this: u64, cmd: u64) -> u64 { ht_init_opts(this, cmd, OPT_STRONG, 0) }
unsafe extern "C" fn ht_init_opts(this: u64, _: u64, opts: u64, cap: u64) -> u64 {
    HASH_TABLES.lock().unwrap_or_else(|e| e.into_inner()).insert(this, HashTbl { opts, items: Vec::with_capacity((cap as usize).min(4096)) });
    this
}
unsafe extern "C" fn ht_count(this: u64, _: u64) -> u64 {
    HASH_TABLES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.items.len() as u64).unwrap_or(0)
}
unsafe extern "C" fn ht_add(this: u64, _: u64, obj: u64) {
    if obj == 0 { return; }
    let opts = HASH_TABLES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.opts).unwrap_or(OPT_STRONG);
    let cur: Vec<u64> = HASH_TABLES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.items.clone()).unwrap_or_default();
    if cur.iter().any(|&x| tbl_eq(x, obj, opts)) { return; }
    if is_strong_opt(opts) { unsafe { objc::msg_send(obj, "retain", &[]) }; }
    let mut g = HASH_TABLES.lock().unwrap_or_else(|e| e.into_inner());
    g.entry(this).or_insert_with(|| HashTbl { opts, items: Vec::new() }).items.push(obj);
}
unsafe extern "C" fn ht_remove(this: u64, _: u64, obj: u64) {
    if obj == 0 { return; }
    let (opts, cur) = {
        let g = HASH_TABLES.lock().unwrap_or_else(|e| e.into_inner());
        let Some(t) = g.get(&this) else { return };
        (t.opts, t.items.clone())
    };
    let pos = cur.iter().position(|&x| tbl_eq(x, obj, opts));
    if let Some(i) = pos {
        let removed = {
            let mut g = HASH_TABLES.lock().unwrap_or_else(|e| e.into_inner());
            g.get_mut(&this).and_then(|t| if i < t.items.len() { Some(t.items.remove(i)) } else { None })
        };
        if let Some(r) = removed {
            if is_strong_opt(opts) { unsafe { objc::msg_send(r, "release", &[]) }; }
        }
    }
}
unsafe extern "C" fn ht_clear(this: u64, _: u64) {
    let (opts, items) = {
        let mut g = HASH_TABLES.lock().unwrap_or_else(|e| e.into_inner());
        match g.get_mut(&this) {
            Some(t) => (t.opts, std::mem::take(&mut t.items)),
            None => return,
        }
    };
    if is_strong_opt(opts) {
        for x in items { unsafe { objc::msg_send(x, "release", &[]) }; }
    }
}
unsafe extern "C" fn ht_contains(this: u64, _: u64, obj: u64) -> u64 {
    yes(ht_member(this, 0, obj) != 0)
}
unsafe extern "C" fn ht_member(this: u64, _: u64, obj: u64) -> u64 {
    if obj == 0 { return 0; }
    let (opts, cur) = {
        let g = HASH_TABLES.lock().unwrap_or_else(|e| e.into_inner());
        let Some(t) = g.get(&this) else { return 0 };
        (t.opts, t.items.clone())
    };
    cur.into_iter().find(|&x| tbl_eq(x, obj, opts)).unwrap_or(0)
}
unsafe extern "C" fn ht_any(this: u64, _: u64) -> u64 {
    HASH_TABLES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).and_then(|t| t.items.first().copied()).unwrap_or(0)
}
unsafe extern "C" fn ht_all(this: u64, _: u64) -> u64 {
    let items: Vec<_> = HASH_TABLES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.items.iter().map(|&x| x as _).collect()).unwrap_or_default();
    autorelease(bridge::arr_new(&items, false) as u64)
}
unsafe extern "C" fn ht_set(this: u64, _: u64) -> u64 {
    let items: Vec<_> = HASH_TABLES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.items.iter().map(|&x| x as _).collect()).unwrap_or_default();
    autorelease(bridge::set_new(&items, false) as u64)
}
unsafe extern "C" fn ht_enum_obj(this: u64, cmd: u64) -> u64 {
    let a = ht_all(this, cmd);
    unsafe { objc::msg_send(a, "objectEnumerator", &[]) }
}
unsafe extern "C" fn ht_fast_enum(this: u64, _: u64, state: *mut FastEnum, buf: *mut u64, len: usize) -> usize {
    let items: Vec<u64> = HASH_TABLES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.items.clone()).unwrap_or_default();
    fast_enum_slice(&items, state, buf, len)
}
unsafe extern "C" fn ht_dealloc(this: u64, cmd: u64) {
    ht_clear(this, cmd);
    HASH_TABLES.lock().unwrap_or_else(|e| e.into_inner()).remove(&this);
    objc::call_super_dealloc(this, ht_dealloc as *const ());
}

unsafe extern "C" fn mt_with_opts(cls: u64, _: u64, k: u64, v: u64) -> u64 {
    let o = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let o = unsafe { objc::msg_send(o, "initWithKeyOptions:valueOptions:capacity:", &[k, v, 0]) };
    autorelease(o)
}
unsafe extern "C" fn mt_ss(cls: u64, cmd: u64) -> u64 { mt_with_opts(cls, cmd, OPT_STRONG, OPT_STRONG) }
unsafe extern "C" fn mt_ws(cls: u64, cmd: u64) -> u64 { mt_with_opts(cls, cmd, OPT_WEAK, OPT_STRONG) }
unsafe extern "C" fn mt_sw(cls: u64, cmd: u64) -> u64 { mt_with_opts(cls, cmd, OPT_STRONG, OPT_WEAK) }
unsafe extern "C" fn mt_ww(cls: u64, cmd: u64) -> u64 { mt_with_opts(cls, cmd, OPT_WEAK, OPT_WEAK) }
unsafe extern "C" fn mt_init(this: u64, cmd: u64) -> u64 { mt_init_opts(this, cmd, OPT_STRONG, OPT_STRONG, 0) }
unsafe extern "C" fn mt_init_opts(this: u64, _: u64, kopts: u64, vopts: u64, cap: u64) -> u64 {
    MAP_TABLES.lock().unwrap_or_else(|e| e.into_inner()).insert(this, MapTbl { kopts, vopts, entries: Vec::with_capacity((cap as usize).min(4096)) });
    this
}
unsafe extern "C" fn mt_count(this: u64, _: u64) -> u64 {
    MAP_TABLES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.entries.len() as u64).unwrap_or(0)
}
unsafe extern "C" fn mt_get(this: u64, _: u64, key: u64) -> u64 {
    if key == 0 { return 0; }
    let (kopts, entries) = {
        let g = MAP_TABLES.lock().unwrap_or_else(|e| e.into_inner());
        let Some(t) = g.get(&this) else { return 0 };
        (t.kopts, t.entries.clone())
    };
    entries.into_iter().find(|&(k, _)| tbl_eq(k, key, kopts)).map(|(_, v)| v).unwrap_or(0)
}
unsafe extern "C" fn mt_set(this: u64, cmd: u64, val: u64, key: u64) {
    if key == 0 { return; }
    if val == 0 {
        mt_rm(this, cmd, key);
        return;
    }
    let (kopts, vopts, entries) = {
        let g = MAP_TABLES.lock().unwrap_or_else(|e| e.into_inner());
        match g.get(&this) {
            Some(t) => (t.kopts, t.vopts, t.entries.clone()),
            None => (OPT_STRONG, OPT_STRONG, Vec::new()),
        }
    };
    let pos = entries.iter().position(|&(k, _)| tbl_eq(k, key, kopts));
    if is_strong_opt(vopts) { unsafe { objc::msg_send(val, "retain", &[]) }; }
    let old_val = {
        let mut g = MAP_TABLES.lock().unwrap_or_else(|e| e.into_inner());
        let t = g.entry(this).or_insert_with(|| MapTbl { kopts, vopts, entries: Vec::new() });
        if let Some(i) = pos.filter(|&i| i < t.entries.len()) {
            let old = t.entries[i].1;
            t.entries[i].1 = val;
            Some(old)
        } else {
            if is_strong_opt(kopts) { unsafe { objc::msg_send(key, "retain", &[]) }; }
            t.entries.push((key, val));
            None
        }
    };
    if let Some(ov) = old_val {
        if is_strong_opt(vopts) { unsafe { objc::msg_send(ov, "release", &[]) }; }
    }
}
unsafe extern "C" fn mt_rm(this: u64, _: u64, key: u64) {
    if key == 0 { return; }
    let (kopts, vopts, entries) = {
        let g = MAP_TABLES.lock().unwrap_or_else(|e| e.into_inner());
        let Some(t) = g.get(&this) else { return };
        (t.kopts, t.vopts, t.entries.clone())
    };
    if let Some(i) = entries.iter().position(|&(k, _)| tbl_eq(k, key, kopts)) {
        let removed = {
            let mut g = MAP_TABLES.lock().unwrap_or_else(|e| e.into_inner());
            g.get_mut(&this).and_then(|t| if i < t.entries.len() { Some(t.entries.remove(i)) } else { None })
        };
        if let Some((rk, rv)) = removed {
            if is_strong_opt(kopts) { unsafe { objc::msg_send(rk, "release", &[]) }; }
            if is_strong_opt(vopts) { unsafe { objc::msg_send(rv, "release", &[]) }; }
        }
    }
}
unsafe extern "C" fn mt_clear(this: u64, _: u64) {
    let (kopts, vopts, entries) = {
        let mut g = MAP_TABLES.lock().unwrap_or_else(|e| e.into_inner());
        match g.get_mut(&this) {
            Some(t) => (t.kopts, t.vopts, std::mem::take(&mut t.entries)),
            None => return,
        }
    };
    for (k, v) in entries {
        if is_strong_opt(kopts) { unsafe { objc::msg_send(k, "release", &[]) }; }
        if is_strong_opt(vopts) { unsafe { objc::msg_send(v, "release", &[]) }; }
    }
}
unsafe extern "C" fn mt_dict(this: u64, _: u64) -> u64 {
    let entries = MAP_TABLES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.entries.clone()).unwrap_or_default();
    let ks: Vec<_> = entries.iter().map(|&(k, _)| k as _).collect();
    let vs: Vec<_> = entries.iter().map(|&(_, v)| v as _).collect();
    autorelease(bridge::dict_from(&ks, &vs, false) as u64)
}
unsafe extern "C" fn mt_keys(this: u64, _: u64) -> u64 {
    let ks: Vec<_> = MAP_TABLES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.entries.iter().map(|&(k, _)| k as _).collect()).unwrap_or_default();
    let a = autorelease(bridge::arr_new(&ks, false) as u64);
    unsafe { objc::msg_send(a, "objectEnumerator", &[]) }
}
unsafe extern "C" fn mt_vals(this: u64, _: u64) -> u64 {
    let vs: Vec<_> = MAP_TABLES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.entries.iter().map(|&(_, v)| v as _).collect()).unwrap_or_default();
    let a = autorelease(bridge::arr_new(&vs, false) as u64);
    unsafe { objc::msg_send(a, "objectEnumerator", &[]) }
}
unsafe extern "C" fn mt_fast_enum(this: u64, _: u64, state: *mut FastEnum, buf: *mut u64, len: usize) -> usize {
    let ks: Vec<u64> = MAP_TABLES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.entries.iter().map(|&(k, _)| k).collect()).unwrap_or_default();
    fast_enum_slice(&ks, state, buf, len)
}
unsafe extern "C" fn mt_dealloc(this: u64, cmd: u64) {
    mt_clear(this, cmd);
    MAP_TABLES.lock().unwrap_or_else(|e| e.into_inner()).remove(&this);
    objc::call_super_dealloc(this, mt_dealloc as *const ());
}

#[repr(C)]
struct FastEnum {
    state: u64,
    items: *mut u64,
    mutations: *const u64,
    extra: [u64; 5],
}
static MUT_GUARD: u64 = 1;
fn fast_enum_slice(items: &[u64], state: *mut FastEnum, buf: *mut u64, len: usize) -> usize {
    if state.is_null() || buf.is_null() || len == 0 { return 0; }
    let st = unsafe { &mut *state };
    let start = st.state as usize;
    if start >= items.len() { return 0; }
    let n = (items.len() - start).min(len);
    for i in 0..n {
        unsafe { *buf.add(i) = items[start + i] };
    }
    st.state = (start + n) as u64;
    st.items = buf;
    st.mutations = &MUT_GUARD;
    n
}

unsafe extern "C" fn arr_enum_blk(this: u64, _cmd: u64, block: u64) {
    arr_enum_blk_opts(this, _cmd, 0, block);
}
unsafe extern "C" fn arr_enum_blk_opts(this: u64, _cmd: u64, opts: u64, block: u64) {
    if this == 0 || block == 0 { return; }
    let invoke = *((block as *const u64).add(2));
    if invoke == 0 { return; }
    let invoke = crate::rosetta::bridge::ensure_host_callable(invoke);
    let f: unsafe extern "C" fn(u64, u64, u64, *mut u8) = std::mem::transmute(invoke);
    let n = bridge::arr_count(this as _);
    let mut stop: u8 = 0;
    if (opts & 2) != 0 {
        for i in (0..n).rev() {
            let obj = bridge::arr_get(this as _, i) as u64;
            f(block, obj, i as u64, &mut stop);
            if stop != 0 { break; }
        }
    } else {
        for i in 0..n {
            let obj = bridge::arr_get(this as _, i) as u64;
            f(block, obj, i as u64, &mut stop);
            if stop != 0 { break; }
        }
    }
}
unsafe extern "C" fn arr_idx_passing(this: u64, cmd: u64, block: u64) -> u64 {
    arr_idx_passing_opts(this, cmd, 0, block)
}
unsafe extern "C" fn arr_idx_sorted(
    this: u64,
    _cmd: u64,
    target: u64,
    loc: u64,
    len: u64,
    opts: u64,
    cmp_block: u64,
) -> u64 {
    // NSBinarySearchingFirstEqual = 1 << 8, NSBinarySearchingLastEqual = 1 << 9, NSBinarySearchingInsertionIndex = 1 << 10
    if this == 0 || cmp_block == 0 {
        return u64::MAX;
    }
    let invoke = *((cmp_block as *const u64).add(2));
    if invoke == 0 {
        return u64::MAX;
    }
    let invoke = crate::rosetta::bridge::ensure_host_callable(invoke);
    let cmp: unsafe extern "C" fn(u64, u64, u64) -> i64 = std::mem::transmute(invoke);
    let n = bridge::arr_count(this as _).max(0) as u64;
    let start = loc.min(n);
    let end = start.saturating_add(len).min(n);
    let first_eq = (opts & (1 << 8)) != 0;
    let last_eq = (opts & (1 << 9)) != 0;
    let ins_idx = (opts & (1 << 10)) != 0;
    let mut lo = start;
    let mut hi = end;
    let mut found: Option<u64> = None;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let obj = bridge::arr_get(this as _, mid as i64) as u64;
        let ord = cmp(cmp_block, obj, target);
        if ord < 0 {
            lo = mid + 1;
        } else if ord > 0 {
            hi = mid;
        } else {
            found = Some(mid);
            if first_eq {
                hi = mid;
            } else if last_eq {
                lo = mid + 1;
            } else {
                return mid;
            }
        }
    }
    if let Some(idx) = found {
        if ins_idx && last_eq { idx + 1 } else { idx }
    } else if ins_idx {
        lo
    } else {
        u64::MAX
    }
}
unsafe extern "C" fn arr_idx_passing_opts(this: u64, _cmd: u64, opts: u64, block: u64) -> u64 {
    if this == 0 || block == 0 { return u64::MAX; }
    let invoke = *((block as *const u64).add(2));
    if invoke == 0 { return u64::MAX; }
    let invoke = crate::rosetta::bridge::ensure_host_callable(invoke);
    let f: unsafe extern "C" fn(u64, u64, u64, *mut u8) -> u8 = std::mem::transmute(invoke);
    let n = bridge::arr_count(this as _);
    let mut stop: u8 = 0;
    if (opts & 2) != 0 {
        for i in (0..n).rev() {
            let obj = bridge::arr_get(this as _, i) as u64;
            if f(block, obj, i as u64, &mut stop) != 0 { return i as u64; }
            if stop != 0 { break; }
        }
    } else {
        for i in 0..n {
            let obj = bridge::arr_get(this as _, i) as u64;
            if f(block, obj, i as u64, &mut stop) != 0 { return i as u64; }
            if stop != 0 { break; }
        }
    }
    u64::MAX
}
unsafe extern "C" fn arr_idxs_passing(this: u64, cmd: u64, block: u64) -> u64 {
    arr_idxs_passing_opts(this, cmd, 0, block)
}
unsafe extern "C" fn arr_idxs_passing_opts(this: u64, _cmd: u64, opts: u64, block: u64) -> u64 {
    let set = objc::msg_send(class("NSMutableIndexSet"), "indexSet", &[]);
    if this == 0 || block == 0 { return set; }
    let invoke = *((block as *const u64).add(2));
    if invoke == 0 { return set; }
    let invoke = crate::rosetta::bridge::ensure_host_callable(invoke);
    let f: unsafe extern "C" fn(u64, u64, u64, *mut u8) -> u8 = std::mem::transmute(invoke);
    let n = bridge::arr_count(this as _);
    let mut stop: u8 = 0;
    if (opts & 2) != 0 {
        for i in (0..n).rev() {
            let obj = bridge::arr_get(this as _, i) as u64;
            if f(block, obj, i as u64, &mut stop) != 0 {
                objc::msg_send(set, "addIndex:", &[i as u64]);
            }
            if stop != 0 { break; }
        }
    } else {
        for i in 0..n {
            let obj = bridge::arr_get(this as _, i) as u64;
            if f(block, obj, i as u64, &mut stop) != 0 {
                objc::msg_send(set, "addIndex:", &[i as u64]);
            }
            if stop != 0 { break; }
        }
    }
    set
}

unsafe extern "C" fn dict_fast_enum(this: u64, _cmd: u64, state: *mut FastEnum, buf: *mut u64, len: usize) -> usize {
    let ks: Vec<u64> = bridge::dict_pairs(this as _).into_iter().map(|(k, _)| k as u64).collect();
    fast_enum_slice(&ks, state, buf, len)
}
unsafe extern "C" fn dict_enum_blk(this: u64, _cmd: u64, block: u64) {
    dict_enum_blk_opts(this, _cmd, 0, block);
}
unsafe extern "C" fn dict_enum_blk_opts(this: u64, _cmd: u64, _opts: u64, block: u64) {
    if this == 0 || block == 0 { return; }
    let invoke = *((block as *const u64).add(2));
    if invoke == 0 { return; }
    let f: unsafe extern "C" fn(u64, u64, u64, *mut u8) = std::mem::transmute(invoke);
    let pairs = bridge::dict_pairs(this as _);
    let mut stop: u8 = 0;
    for (k, v) in pairs {
        f(block, k as u64, v as u64, &mut stop);
        if stop != 0 { break; }
    }
}

unsafe extern "C" fn set_enum_blk(this: u64, _cmd: u64, block: u64) {
    set_enum_blk_opts(this, _cmd, 0, block);
}
unsafe extern "C" fn set_enum_blk_opts(this: u64, _cmd: u64, _opts: u64, block: u64) {
    if this == 0 || block == 0 { return; }
    let invoke = *((block as *const u64).add(2));
    if invoke == 0 { return; }
    let f: unsafe extern "C" fn(u64, u64, *mut u8) = std::mem::transmute(invoke);
    let items = bridge::set_values(this as _);
    let mut stop: u8 = 0;
    for v in items {
        f(block, v as u64, &mut stop);
        if stop != 0 { break; }
    }
}

unsafe fn read_plist_path(path: &str, mutable: bool) -> u64 {
    let real = rewrite_mac_path(path);
    let Ok(bytes) = std::fs::read(&real) else {
        // Baseline macOS Dock plist when queried directly via NSDictionary dictionaryWithContentsOfFile:.
        if path.ends_with("/com.apple.dock.plist") {
            let d = bridge::dict_new(mutable);
            let k_apps = bridge::str_new("persistent-apps", false);
            let v_apps = bridge::arr_new(&[], false);
            bridge::dict_set(d, k_apps, v_apps);
            bridge::release(k_apps);
            bridge::release(v_apps);
            let k_oth = bridge::str_new("persistent-others", false);
            let v_oth = bridge::arr_new(&[], false);
            bridge::dict_set(d, k_oth, v_oth);
            bridge::release(k_oth);
            bridge::release(v_oth);
            return d as u64;
        }
        return 0;
    };
    let data = bridge::data_new(&bytes, false);
    let pl = bridge::plist_read(data, mutable);
    bridge::release(data);
    pl as u64
}
unsafe extern "C" fn dict_file(cls: u64, _: u64, path: u64) -> u64 {
    let p = read_plist_path(&text(path), dict_mut(cls));
    if p == 0 { 0 } else { autorelease(p) }
}
unsafe extern "C" fn dict_url(cls: u64, _: u64, url: u64) -> u64 {
    let path = bridge::url_fs_path(url as _).unwrap_or_default();
    let p = read_plist_path(&path, dict_mut(cls));
    if p == 0 { 0 } else { autorelease(p) }
}
unsafe extern "C" fn dict_url_err(cls: u64, cmd: u64, url: u64, err_out: *mut u64) -> u64 {
    let r = dict_url(cls, cmd, url);
    if !err_out.is_null() {
        *err_out = if r != 0 { 0 } else {
            objc::msg_send(class("NSError"), "errorWithDomain:code:userInfo:", &[ns("NSCocoaErrorDomain"), 260, 0])
        };
    }
    r
}
unsafe extern "C" fn dict_init_file(this: u64, _: u64, path: u64) -> u64 {
    let mutbl = this != 0 && bridge::is_mutable(this as _);
    let p = read_plist_path(&text(path), mutbl);
    if this != 0 && this != p { release_msg(this); }
    p
}
unsafe extern "C" fn dict_init_url(this: u64, _: u64, url: u64) -> u64 {
    let mutbl = this != 0 && bridge::is_mutable(this as _);
    let path = bridge::url_fs_path(url as _).unwrap_or_default();
    let p = read_plist_path(&path, mutbl);
    if this != 0 && this != p { release_msg(this); }
    p
}
unsafe extern "C" fn dict_write_file(this: u64, _: u64, path: u64, _atom: u64) -> u64 {
    let data = bridge::plist_write(this as _, bridge::PLIST_XML);
    if data.is_null() { return 0; }
    let bytes = bridge::data_bytes(data).unwrap_or_default();
    bridge::release(data);
    let real = rewrite_mac_path(&text(path));
    if let Some(par) = std::path::Path::new(&real).parent() {
        let _ = std::fs::create_dir_all(par);
    }
    yes(std::fs::write(&real, &bytes).is_ok())
}
unsafe extern "C" fn plist_write_url(this: u64, _: u64, url: u64, atom: u64) -> u64 {
    let path = bridge::url_fs_path(url as _).unwrap_or_default();
    if path.is_empty() { return 0; }
    dict_write_file(this, 0, ns(&path), atom)
}
unsafe extern "C" fn plist_write_url_err(this: u64, _: u64, url: u64, err: *mut u64) -> u64 {
    if !err.is_null() { unsafe { *err = 0 }; }
    let ok = plist_write_url(this, 0, url, 1);
    if ok == 0 && !err.is_null() {
        unsafe { *err = objc::msg_send(class("NSError"), "errorWithDomain:code:userInfo:", &[ns("NSCocoaErrorDomain"), 512, 0]) };
    }
    ok
}
unsafe extern "C" fn arr_file(cls: u64, _: u64, path: u64) -> u64 {
    let p = read_plist_path(&text(path), arr_mut(cls));
    if p == 0 { 0 } else { autorelease(p) }
}
unsafe extern "C" fn arr_url(cls: u64, _: u64, url: u64) -> u64 {
    let path = bridge::url_fs_path(url as _).unwrap_or_default();
    let p = read_plist_path(&path, arr_mut(cls));
    if p == 0 { 0 } else { autorelease(p) }
}
unsafe extern "C" fn arr_init_file(this: u64, _: u64, path: u64) -> u64 {
    let mutbl = this != 0 && bridge::is_mutable(this as _);
    let p = read_plist_path(&text(path), mutbl);
    if this != 0 && this != p { release_msg(this); }
    p
}
unsafe extern "C" fn arr_init_url(this: u64, _: u64, url: u64) -> u64 {
    let mutbl = this != 0 && bridge::is_mutable(this as _);
    let path = bridge::url_fs_path(url as _).unwrap_or_default();
    let p = read_plist_path(&path, mutbl);
    if this != 0 && this != p { release_msg(this); }
    p
}

struct ArrayEnumState {
    items: Vec<u64>,
    idx: usize,
}
static ARR_ENUMS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u64, ArrayEnumState>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

fn reg_array_enum() {
    let _ = Class::new("NSEnumerator", "NSObject");
    let _ = Class::new("_NSArrayEnumerator", "NSEnumerator")
        .inst("nextObject", arr_enum_next as *const (), "@@:")
        .inst("allObjects", arr_enum_all as *const (), "@@:")
        .inst("countByEnumeratingWithState:objects:count:", arr_enum_fast as *const (), "Q@:^v^@Q")
        .inst("dealloc", arr_enum_dealloc as *const (), "v@:");
}

unsafe fn make_array_enum(items: Vec<u64>) -> u64 {
    for &o in &items {
        if o != 0 {
            objc::msg_send(o, "retain", &[]);
        }
    }
    let obj = objc::msg_send(class("_NSArrayEnumerator"), "new", &[]);
    ARR_ENUMS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, ArrayEnumState { items, idx: 0 });
    autorelease(obj)
}

unsafe extern "C" fn arr_obj_enum(this: u64, _: u64) -> u64 {
    let n = bridge::arr_count(this as _).max(0) as usize;
    let items: Vec<u64> = (0..n).map(|i| bridge::arr_get(this as _, i as i64) as u64).collect();
    make_array_enum(items)
}

unsafe extern "C" fn arr_rev_enum(this: u64, _: u64) -> u64 {
    let n = bridge::arr_count(this as _).max(0) as usize;
    let items: Vec<u64> = (0..n).rev().map(|i| bridge::arr_get(this as _, i as i64) as u64).collect();
    make_array_enum(items)
}

unsafe extern "C" fn dict_key_enum(this: u64, _: u64) -> u64 {
    let pairs = bridge::dict_pairs(this as _);
    let keys: Vec<u64> = pairs.into_iter().map(|(k, _)| k as u64).collect();
    make_array_enum(keys)
}

unsafe extern "C" fn dict_obj_enum(this: u64, _: u64) -> u64 {
    let pairs = bridge::dict_pairs(this as _);
    let vals: Vec<u64> = pairs.into_iter().map(|(_, v)| v as u64).collect();
    make_array_enum(vals)
}

unsafe extern "C" fn arr_enum_next(this: u64, _: u64) -> u64 {
    let mut map = ARR_ENUMS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(st) = map.get_mut(&this) else { return 0 };
    if st.idx >= st.items.len() {
        return 0;
    }
    let o = st.items[st.idx];
    st.idx += 1;
    o
}

unsafe extern "C" fn arr_enum_all(this: u64, _: u64) -> u64 {
    let rem: Vec<*const std::ffi::c_void> = {
        let mut map = ARR_ENUMS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(st) = map.get_mut(&this) else {
            return autorelease(bridge::arr_new(&[], false) as u64);
        };
        let slice = if st.idx < st.items.len() { &st.items[st.idx..] } else { &[] };
        st.idx = st.items.len();
        slice.iter().map(|&p| p as *const std::ffi::c_void).collect()
    };
    autorelease(bridge::arr_new(&rem, false) as u64)
}

unsafe extern "C" fn arr_enum_fast(this: u64, _: u64, state: *mut FastEnum, buf: *mut u64, len: usize) -> usize {
    if state.is_null() || buf.is_null() || len == 0 {
        return 0;
    }
    static MUT_GUARD: u64 = 1;
    let mut n = 0usize;
    let mut map = ARR_ENUMS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(st) = map.get_mut(&this) {
        while n < len && st.idx < st.items.len() {
            *buf.add(n) = st.items[st.idx];
            st.idx += 1;
            n += 1;
        }
    }
    (*state).state = if n > 0 { 1 } else { 2 };
    (*state).items = buf;
    (*state).mutations = &MUT_GUARD as *const u64 as *mut u64;
    n
}

unsafe extern "C" fn arr_enum_dealloc(this: u64, _: u64) {
    let removed = ARR_ENUMS.lock().unwrap_or_else(|e| e.into_inner()).remove(&this);
    if let Some(st) = removed {
        for o in st.items {
            if o != 0 {
                release_msg(o);
            }
        }
    }
}
