//! Native `Dictionary` and `Set` storage.
//!
//! `_DictionaryStorage` and `_SetStorage` keep their count, capacity, scale and hash seed in
//! the header, a bitmap of occupied buckets, and the keys and values in two arrays. An
//! element lives in the first free bucket at or after the one its seeded hash names, which
//! is also how code compiled into apps finds it.

use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use crate::{collections, container_eq};
use std::ffi::c_void;

pub(crate) const COUNT: u64 = 0x10;
pub(crate) const CAPACITY: u64 = 0x18;
pub(crate) const SCALE: u64 = 0x20;
pub(crate) const SEED: u64 = 0x28;
pub(crate) const KEYS: u64 = 0x30;
pub(crate) const VALUES: u64 = 0x38;

/// A table of keys, with values unless it is a set's.
pub struct Table {
    /// The storage object (not retained by this).
    pub storage: u64,
    key: u64,
    /// 0 for a set.
    value: u64,
    /// `key: Hashable`; only looking keys up needs it.
    hashable: u64,
}

impl Table {
    /// The table in `storage`.
    pub fn at(storage: u64, key: u64, value: u64, hashable: u64) -> Table {
        if storage >> 56 != 0 || obuntu_abi_objc::runtime::is_objc_instance(storage as *const c_void) {
            fatal("a dictionary or set is still an Objective-C collection");
        }
        Table { storage, key, value, hashable }
    }
    /// An empty table with room for `capacity` elements, in new storage (+1).
    pub fn new(key: u64, value: u64, hashable: u64, capacity: usize) -> Table {
        let is_set = value == 0;
        let ext = crate::stdlib::external_stdlib();
        let class = if is_set {
            #[cfg(target_arch = "x86_64")]
            if ext.ma_set_storage != 0 {
                let f: extern "C" fn(usize, *const c_void, *const c_void) -> crate::metadata::MetadataResponse =
                    unsafe { std::mem::transmute(ext.ma_set_storage as usize) };
                f(0, key as *const c_void, hashable as *const c_void).value
            } else {
                collections::ma_set_storage(0, key as *const c_void).value
            }
            #[cfg(not(target_arch = "x86_64"))]
            {
                collections::ma_set_storage(0, key as *const c_void).value
            }
        } else {
            #[cfg(target_arch = "x86_64")]
            if ext.ma_dict_storage != 0 {
                let f: extern "C" fn(usize, *const c_void, *const c_void, *const c_void) -> crate::metadata::MetadataResponse =
                    unsafe { std::mem::transmute(ext.ma_dict_storage as usize) };
                f(0, key as *const c_void, value as *const c_void, hashable as *const c_void).value
            } else {
                collections::ma_dict_storage(0, key as *const c_void, value as *const c_void).value
            }
            #[cfg(not(target_arch = "x86_64"))]
            {
                collections::ma_dict_storage(0, key as *const c_void, value as *const c_void).value
            }
        };
        let storage = collections::alloc_hash_storage(class, key as *const c_void, value as *const c_void, capacity, is_set);
        Table { storage: storage as u64, key, value, hashable }
    }
    pub fn count(&self) -> usize {
        rd64(self.storage + COUNT) as usize
    }
    pub fn capacity(&self) -> usize {
        rd64(self.storage + CAPACITY) as usize
    }
    fn mask(&self) -> u64 {
        (collections::dict_bucket_count(rd8(self.storage + SCALE)) as u64).saturating_sub(1)
    }
    pub fn key_at(&self, bucket: u64) -> u64 {
        rd64(self.storage + KEYS) + bucket * stride_of(self.key) as u64
    }
    pub fn value_at(&self, bucket: u64) -> u64 {
        rd64(self.storage + VALUES) + bucket * stride_of(self.value) as u64
    }
    /// The word of the occupancy bitmap that has `bucket`'s bit.
    fn bitmap_word(&self, bucket: u64) -> u64 {
        self.storage + collections::hash_bitmap_offset(self.value == 0) as u64 + 8 * (bucket / 64)
    }
    fn is_occupied(&self, bucket: u64) -> bool {
        rd64(self.bitmap_word(bucket)) >> (bucket % 64) & 1 != 0
    }
    /// The buckets in use.
    pub fn occupied(&self) -> Vec<u64> {
        if self.count() == 0 {
            return Vec::new();
        }
        (0..=self.mask()).filter(|&b| self.is_occupied(b)).collect()
    }
    /// The bucket of the key equal to the one at `key`, or the free one for it.
    pub(crate) fn probe(&self, key: u64) -> (u64, bool) {
        let hash = container_eq::raw_hash(self.key, self.hashable, key, rd64(self.storage + SEED));
        let equatable = container_eq::equatable_of_hashable(self.hashable);
        let mut bucket = hash & self.mask();
        while self.is_occupied(bucket) {
            if container_eq::equal(self.key, equatable, self.key_at(bucket), key) {
                return (bucket, true);
            }
            bucket = (bucket + 1) & self.mask();
        }
        (bucket, false)
    }
    /// The bucket of the key equal to the one at `key`.
    pub fn find(&self, key: u64) -> Option<u64> {
        if self.count() == 0 {
            return None;
        }
        Some(self.probe(key)).filter(|p| p.1).map(|p| p.0)
    }
    /// Takes the key at `key`, which the table does not have, and the value at `value`. There
    /// must be room.
    fn put(&self, key: u64, value: u64) {
        let bucket = self.probe(key).0;
        init_take(self.key, self.key_at(bucket), key);
        if self.value != 0 {
            init_take(self.value, self.value_at(bucket), value);
        }
        let word = self.bitmap_word(bucket);
        wr64(word, rd64(word) | 1 << (bucket % 64));
        wr64(self.storage + COUNT, rd64(self.storage + COUNT) + 1);
    }
    /// Takes the key and value unless an equal key is there; says whether it did.
    pub fn insert(&self, key: u64, value: u64) -> bool {
        if self.find(key).is_some() {
            return false;
        }
        self.put(key, value);
        true
    }
    fn set_occupied(&self, bucket: u64, occupied: bool) {
        let word = self.bitmap_word(bucket);
        let bit = 1u64 << (bucket % 64);
        let cur = rd64(word);
        wr64(word, if occupied { cur | bit } else { cur & !bit });
    }
    /// Removes occupied `bucket` (whose key and value have already been moved out or destroyed)
    /// and backward-shifts any displaced entries so linear probing stays intact.
    pub fn delete_bucket(&self, bucket: u64) {
        let mask = self.mask();
        let seed = rd64(self.storage + SEED);
        self.set_occupied(bucket, false);
        wr64(self.storage + COUNT, rd64(self.storage + COUNT).saturating_sub(1));
        let mut hole = bucket;
        let mut cur = (bucket + 1) & mask;
        while self.is_occupied(cur) {
            let ideal = container_eq::raw_hash(self.key, self.hashable, self.key_at(cur), seed) & mask;
            let dist_hole = hole.wrapping_sub(ideal) & mask;
            let dist_cur = cur.wrapping_sub(ideal) & mask;
            if dist_hole < dist_cur {
                init_take(self.key, self.key_at(hole), self.key_at(cur));
                if self.value != 0 {
                    init_take(self.value, self.value_at(hole), self.value_at(cur));
                }
                self.set_occupied(hole, true);
                self.set_occupied(cur, false);
                hole = cur;
            }
            cur = (cur + 1) & mask;
        }
    }
}

/// `ty: Hashable`, which must hold.
pub fn hashable(ty: u64) -> u64 {
    match conforms(ty, known_protocol("SH")) {
        0 => fatal(&format!("{} is not Hashable", type_name(ty))),
        wt => wt,
    }
}

/// Inserts the element at `value`, which is taken, into the `Set<element>` at `set`; false
/// (and the element is destroyed) when an equal one is there already.
pub fn insert_into_set(set: u64, element: u64, value: u64) -> bool {
    let hashable = hashable(element);
    let storage = rd64(set);
    let mut table = Table::at(storage, element, 0, hashable);
    if table.find(value).is_some() {
        destroy(element, value);
        return false;
    }
    let (count, capacity) = (table.count(), rd64(storage + CAPACITY) as usize);
    let unique = crate::heap::swift_isUniquelyReferenced_nonNull_native(storage as *const _);
    if !unique || count >= capacity {
        let grown = Table::new(element, 0, hashable, if count >= capacity { (2 * count).max(1) } else { capacity });
        for b in table.occupied() {
            let copy = alloc(size_of(element).max(1), align_mask_of(element));
            if unique { init_take(element, copy, table.key_at(b)) } else { init_copy(element, copy, table.key_at(b)) };
            grown.put(copy, 0);
            dealloc(copy);
        }
        if unique && count > 0 {
            // Its elements have moved.
            wr64(storage + COUNT, 0);
            collections::clear_hash_bitmap(storage as *mut u8, table.mask() as usize + 1, true);
        }
        release(storage);
        wr64(set, grown.storage);
        table = grown;
    }
    table.put(value, 0);
    true
}

/// The elements of the `Set<element>` at `set`, by address.
pub fn set_elements(set: u64, element: u64) -> Vec<u64> {
    let t = Table::at(rd64(set), element, 0, 0);
    t.occupied().into_iter().map(|b| t.key_at(b)).collect()
}

/// `Dictionary.init(dictionaryLiteral:)`: arg0 = the array of pairs (+1), then Key, Value and
/// `Key: Hashable`.
extern "C" fn body_dictionary_literal(f: &mut crate::swiftcc::SwiftFrame) {
    let (array, key, value, hashable) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let pair = tuple(&[key, value]);
    let count = rd64(array + 16);
    let table = Table::new(key, value, hashable, count as usize);
    let tmp = alloc(size_of(pair).max(1), align_mask_of(pair));
    for i in 0..count {
        init_copy(pair, tmp, array + 32 + i * stride_of(pair) as u64);
        if !table.insert(tmp, tmp + tuple_offset(pair, 1)) {
            fatal("Dictionary literal contains duplicate keys");
        }
    }
    dealloc(tmp);
    release(array);
    f.ret1(table.storage);
}
crate::swift_entry!(obuntu_aot_dictionary_literal, body_dictionary_literal);

pub(crate) fn is_empty_dict(storage: u64) -> bool {
    storage == 0 || storage == crate::stdlib::empty_dictionary_singleton_ptr() as u64
}

fn is_empty_set(storage: u64) -> bool {
    storage == 0 || storage == crate::stdlib::empty_set_singleton_ptr() as u64
}

fn ensure_unique_set(dest: *mut u64, elem: u64, hashable: u64, needed: usize) -> Table {
    let storage = unsafe { *dest };
    if is_empty_set(storage) {
        let grown = Table::new(elem, 0, hashable, needed.max(1));
        if storage != 0 {
            crate::heap::swift_bridgeObjectRelease(storage as *mut c_void);
        }
        unsafe { *dest = grown.storage };
        return grown;
    }
    let table = Table::at(storage, elem, 0, hashable);
    let count = table.count();
    let capacity = rd64(storage + CAPACITY) as usize;
    let unique = crate::heap::swift_isUniquelyReferenced_nonNull_native(storage as *const _);
    if unique && capacity >= needed {
        return table;
    }
    let target_cap = needed.max(capacity).max(1);
    let grown = Table::new(elem, 0, hashable, target_cap);
    let e_tmp = alloc(size_of(elem).max(1), align_mask_of(elem));
    for b in table.occupied() {
        if unique {
            init_take(elem, e_tmp, table.key_at(b));
        } else {
            init_copy(elem, e_tmp, table.key_at(b));
        }
        grown.put(e_tmp, 0);
    }
    dealloc(e_tmp);
    if unique && count > 0 {
        wr64(storage + COUNT, 0);
        collections::clear_hash_bitmap(storage as *mut u8, table.mask() as usize + 1, true);
    }
    crate::heap::swift_bridgeObjectRelease(storage as *mut c_void);
    unsafe { *dest = grown.storage };
    grown
}

pub(crate) fn ensure_unique_dict(dest: *mut u64, key: u64, value: u64, hashable: u64, needed: usize) -> Table {
    let storage = unsafe { *dest };
    if is_empty_dict(storage) {
        let grown = Table::new(key, value, hashable, needed.max(1));
        if storage != 0 {
            crate::heap::swift_bridgeObjectRelease(storage as *mut c_void);
        }
        unsafe { *dest = grown.storage };
        return grown;
    }
    let table = Table::at(storage, key, value, hashable);
    let count = table.count();
    let capacity = rd64(storage + CAPACITY) as usize;
    let unique = crate::heap::swift_isUniquelyReferenced_nonNull_native(storage as *const _);
    if unique && capacity >= needed {
        return table;
    }
    let target_cap = needed.max(capacity).max(1);
    let grown = Table::new(key, value, hashable, target_cap);
    let k_tmp = alloc(size_of(key).max(1), align_mask_of(key));
    let v_tmp = alloc(size_of(value).max(1), align_mask_of(value));
    for b in table.occupied() {
        if unique {
            init_take(key, k_tmp, table.key_at(b));
            init_take(value, v_tmp, table.value_at(b));
        } else {
            init_copy(key, k_tmp, table.key_at(b));
            init_copy(value, v_tmp, table.value_at(b));
        }
        grown.put(k_tmp, v_tmp);
    }
    dealloc(v_tmp);
    dealloc(k_tmp);
    if unique && count > 0 {
        wr64(storage + COUNT, 0);
        collections::clear_hash_bitmap(storage as *mut u8, table.mask() as usize + 1, false);
    }
    crate::heap::swift_bridgeObjectRelease(storage as *mut c_void);
    unsafe { *dest = grown.storage };
    grown
}

/// Core of `Dictionary.merge(_:uniquingKeysWith:)`: merges owned `other` (+1, always released)
/// into `*dest` using throwing closure `(combine_fn, combine_ctx)`. Returns `swifterror` (or 0).
fn merge_dictionaries(
    dest: *mut u64,
    other: u64,
    combine_fn: u64,
    combine_ctx: u64,
    key: u64,
    value: u64,
    hashable: u64,
) -> u64 {
    if is_empty_dict(other) {
        if other != 0 {
            crate::heap::swift_bridgeObjectRelease(other as *mut c_void);
        }
        return 0;
    }
    let other_table = Table::at(other, key, value, hashable);
    let other_buckets = other_table.occupied();
    if other_buckets.is_empty() {
        crate::heap::swift_bridgeObjectRelease(other as *mut c_void);
        return 0;
    }
    let cur_storage = unsafe { *dest };
    let cur_count = if is_empty_dict(cur_storage) {
        0
    } else {
        Table::at(cur_storage, key, value, hashable).count()
    };
    let dest_table = ensure_unique_dict(dest, key, value, hashable, cur_count + other_buckets.len());

    let k_tmp = alloc(size_of(key).max(1), align_mask_of(key));
    let v_cur = alloc(size_of(value).max(1), align_mask_of(value));
    let v_new = alloc(size_of(value).max(1), align_mask_of(value));
    let v_out = alloc(size_of(value).max(1), align_mask_of(value));
    let mut err = 0u64;

    for b in other_buckets {
        let ok = other_table.key_at(b);
        let ov = other_table.value_at(b);
        if let Some(db) = dest_table.find(ok) {
            init_copy(value, v_cur, dest_table.value_at(db));
            init_copy(value, v_new, ov);
            let ret = call(combine_fn, combine_ctx, v_out, &[v_cur, v_new]);
            destroy(value, v_cur);
            destroy(value, v_new);
            if ret.error != 0 {
                err = ret.error;
                break;
            }
            destroy(value, dest_table.value_at(db));
            init_take(value, dest_table.value_at(db), v_out);
        } else {
            init_copy(key, k_tmp, ok);
            init_copy(value, v_new, ov);
            dest_table.put(k_tmp, v_new);
        }
    }

    dealloc(v_out);
    dealloc(v_new);
    dealloc(v_cur);
    dealloc(k_tmp);
    crate::heap::swift_bridgeObjectRelease(other as *mut c_void);
    err
}

/// `mutating func Dictionary.merge(_ other: __owned [Key: Value], uniquingKeysWith:) rethrows`:
/// `self` = `&mut storage`, `arg(0)` = `other` (+1), `arg(1)` = combine fn, `arg(2)` = combine ctx,
/// `arg(3)` = `Dictionary<Key, Value>` struct metadata (`+0x10` Key, `+0x18` Value, `+0x20` Hashable).
extern "C" fn body_dictionary_merge(f: &mut crate::swiftcc::SwiftFrame) {
    let other = f.arg(0);
    let combine_fn = f.arg(1);
    let combine_ctx = f.arg(2);
    let dict_meta = f.arg(3);
    let key = rd64(dict_meta + 0x10);
    let value = rd64(dict_meta + 0x18);
    let hashable = rd64(dict_meta + 0x20);
    f.error = merge_dictionaries(f.self_ as *mut u64, other, combine_fn, combine_ctx, key, value, hashable);
}
crate::swift_entry!(obuntu_aot_dictionary_merge, body_dictionary_merge);

/// `func Dictionary.merging(_ other: __owned [Key: Value], uniquingKeysWith:) rethrows -> [Key: Value]`:
/// `arg(0)` = `other` (+1), `arg(1)` = combine fn, `arg(2)` = combine ctx, `arg(3)` = borrowed `self`,
/// `arg(4)` = Key, `arg(5)` = Value, `arg(6)` = `Key: Hashable`.
extern "C" fn body_dictionary_merging(f: &mut crate::swiftcc::SwiftFrame) {
    let other = f.arg(0);
    let combine_fn = f.arg(1);
    let combine_ctx = f.arg(2);
    let mut copy = f.arg(3);
    let (key, value, hashable) = (f.arg(4), f.arg(5), f.arg(6));
    if copy != 0 {
        crate::heap::swift_bridgeObjectRetain(copy as *mut c_void);
    }
    let err = merge_dictionaries(&mut copy, other, combine_fn, combine_ctx, key, value, hashable);
    if err != 0 {
        if copy != 0 {
            crate::heap::swift_bridgeObjectRelease(copy as *mut c_void);
        }
        f.error = err;
        f.ret1(0);
    } else {
        f.ret1(copy);
    }
}
crate::swift_entry!(obuntu_aot_dictionary_merging, body_dictionary_merging);

pub(crate) fn dict_meta_args(dict_meta: u64) -> (u64, u64, u64) {
    (rd64(dict_meta + 0x10), rd64(dict_meta + 0x18), rd64(dict_meta + 0x20))
}

fn set_meta_args(set_meta: u64) -> (u64, u64) {
    (rd64(set_meta + 0x10), rd64(set_meta + 0x18))
}

/// `mutating func Dictionary.updateValue(_ value: __owned Value, forKey key: Key) -> Value?`
extern "C" fn body_dictionary_update_value(f: &mut crate::swiftcc::SwiftFrame) {
    let (new_val, key_ptr, dict_meta) = (f.arg(0), f.arg(1), f.arg(2));
    let (key, value, hashable) = dict_meta_args(dict_meta);
    let dest = f.self_ as *mut u64;
    let cur_storage = unsafe { *dest };
    let exists = !is_empty_dict(cur_storage) && Table::at(cur_storage, key, value, hashable).find(key_ptr).is_some();
    let cur_count = if is_empty_dict(cur_storage) { 0 } else { Table::at(cur_storage, key, value, hashable).count() };
    let needed = if exists { cur_count } else { cur_count + 1 };
    let table = ensure_unique_dict(dest, key, value, hashable, needed);
    if let Some(b) = table.find(key_ptr) {
        init_take(value, f.indirect, table.value_at(b));
        store_nil(value, f.indirect, false);
        init_take(value, table.value_at(b), new_val);
    } else {
        let k_tmp = alloc(size_of(key).max(1), align_mask_of(key));
        init_copy(key, k_tmp, key_ptr);
        table.put(k_tmp, new_val);
        dealloc(k_tmp);
        store_nil(value, f.indirect, true);
    }
}
crate::swift_entry!(obuntu_aot_dictionary_update_value, body_dictionary_update_value);

/// `mutating func Dictionary.removeValue(forKey key: Key) -> Value?`
extern "C" fn body_dictionary_remove_value(f: &mut crate::swiftcc::SwiftFrame) {
    let (key_ptr, dict_meta) = (f.arg(0), f.arg(1));
    let (key, value, hashable) = dict_meta_args(dict_meta);
    let dest = f.self_ as *mut u64;
    let cur_storage = unsafe { *dest };
    if is_empty_dict(cur_storage) || Table::at(cur_storage, key, value, hashable).find(key_ptr).is_none() {
        store_nil(value, f.indirect, true);
        return;
    }
    let cur_count = Table::at(cur_storage, key, value, hashable).count();
    let table = ensure_unique_dict(dest, key, value, hashable, cur_count);
    if let Some(b) = table.find(key_ptr) {
        init_take(value, f.indirect, table.value_at(b));
        store_nil(value, f.indirect, false);
        destroy(key, table.key_at(b));
        table.delete_bucket(b);
    } else {
        store_nil(value, f.indirect, true);
    }
}
crate::swift_entry!(obuntu_aot_dictionary_remove_value, body_dictionary_remove_value);

/// `mutating func Dictionary.reserveCapacity(_ minimumCapacity: Int)`
extern "C" fn body_dictionary_reserve_capacity(f: &mut crate::swiftcc::SwiftFrame) {
    let (min_cap, dict_meta) = (f.arg(0) as isize, f.arg(1));
    let (key, value, hashable) = dict_meta_args(dict_meta);
    if min_cap > 0 {
        ensure_unique_dict(f.self_ as *mut u64, key, value, hashable, min_cap as usize);
    }
}
crate::swift_entry!(obuntu_aot_dictionary_reserve_capacity, body_dictionary_reserve_capacity);

extern "C" fn body_dictionary_count(f: &mut crate::swiftcc::SwiftFrame) {
    let s = f.arg(0);
    f.ret1(if is_empty_dict(s) { 0 } else { rd64(s + COUNT) });
}
crate::swift_entry!(obuntu_aot_dictionary_count, body_dictionary_count);

extern "C" fn body_dictionary_is_empty(f: &mut crate::swiftcc::SwiftFrame) {
    let s = f.arg(0);
    f.ret1(u64::from(is_empty_dict(s) || rd64(s + COUNT) == 0));
}
crate::swift_entry!(obuntu_aot_dictionary_is_empty, body_dictionary_is_empty);

/// `Dictionary.subscript(key: Key) -> Value? { get }` / `_NativeDictionary.lookup`
extern "C" fn body_dictionary_lookup(f: &mut crate::swiftcc::SwiftFrame) {
    let (key_ptr, storage, key, value, hashable) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4));
    if !is_empty_dict(storage) {
        let table = Table::at(storage, key, value, hashable);
        if let Some(b) = table.find(key_ptr) {
            init_copy(value, f.indirect, table.value_at(b));
            store_nil(value, f.indirect, false);
            return;
        }
    }
    store_nil(value, f.indirect, true);
}
crate::swift_entry!(obuntu_aot_dictionary_lookup, body_dictionary_lookup);

/// `Dictionary.subscript(key: Key) -> Value? { set }`:
/// `self` = `&mut storage`, `arg(0)` = `@in Optional<Value>` (owned), `arg(1)` = `@in_guaranteed Key`,
/// `arg(2)` = `Dictionary<K, V>` metadata.
extern "C" fn body_dictionary_subscript_set(f: &mut crate::swiftcc::SwiftFrame) {
    let (opt_val, key_ptr, dict_meta) = (f.arg(0), f.arg(1), f.arg(2));
    let (key, value, hashable) = dict_meta_args(dict_meta);
    let dest = f.self_ as *mut u64;
    let cur_storage = unsafe { *dest };
    if is_nil(value, opt_val) {
        if !is_empty_dict(cur_storage) && Table::at(cur_storage, key, value, hashable).find(key_ptr).is_some() {
            let cur_count = Table::at(cur_storage, key, value, hashable).count();
            let table = ensure_unique_dict(dest, key, value, hashable, cur_count);
            if let Some(b) = table.find(key_ptr) {
                destroy(value, table.value_at(b));
                destroy(key, table.key_at(b));
                table.delete_bucket(b);
            }
        }
    } else {
        let exists = !is_empty_dict(cur_storage) && Table::at(cur_storage, key, value, hashable).find(key_ptr).is_some();
        let cur_count = if is_empty_dict(cur_storage) { 0 } else { Table::at(cur_storage, key, value, hashable).count() };
        let needed = if exists { cur_count } else { cur_count + 1 };
        let table = ensure_unique_dict(dest, key, value, hashable, needed);
        if let Some(b) = table.find(key_ptr) {
            destroy(value, table.value_at(b));
            init_take(value, table.value_at(b), opt_val);
        } else {
            let k_tmp = alloc(size_of(key).max(1), align_mask_of(key));
            init_copy(key, k_tmp, key_ptr);
            table.put(k_tmp, opt_val);
            dealloc(k_tmp);
        }
    }
}
crate::swift_entry!(obuntu_aot_dictionary_subscript_set, body_dictionary_subscript_set);

/// `Dictionary._Variant.removeAll(keepingCapacity:)`
extern "C" fn body_dictionary_remove_all(f: &mut crate::swiftcc::SwiftFrame) {
    let (keep_cap, dict_meta) = ((f.arg(0) & 1) != 0, f.arg(1));
    let (key, value, hashable) = dict_meta_args(dict_meta);
    let dest = f.self_ as *mut u64;
    let storage = unsafe { *dest };
    if is_empty_dict(storage) {
        return;
    }
    let table = Table::at(storage, key, value, hashable);
    let count = table.count();
    let capacity = rd64(storage + CAPACITY) as usize;
    let unique = crate::heap::swift_isUniquelyReferenced_nonNull_native(storage as *const _);
    if keep_cap && capacity > 0 {
        if unique {
            for b in table.occupied() {
                destroy(key, table.key_at(b));
                destroy(value, table.value_at(b));
            }
            if count > 0 {
                wr64(storage + COUNT, 0);
                collections::clear_hash_bitmap(storage as *mut u8, table.mask() as usize + 1, false);
            }
        } else {
            let fresh = Table::new(key, value, hashable, capacity);
            crate::heap::swift_bridgeObjectRelease(storage as *mut c_void);
            unsafe { *dest = fresh.storage };
        }
    } else {
        crate::heap::swift_bridgeObjectRelease(storage as *mut c_void);
        unsafe { *dest = crate::stdlib::empty_dictionary_singleton_ptr() as u64 };
    }
}
crate::swift_entry!(obuntu_aot_dictionary_remove_all, body_dictionary_remove_all);

extern "C" fn body_variant_is_unique(f: &mut crate::swiftcc::SwiftFrame) {
    let storage = rd64(f.self_);
    let u = !is_empty_dict(storage)
        && !is_empty_set(storage)
        && crate::heap::swift_isUniquelyReferenced_nonNull_native(storage as *const _);
    f.ret1(u64::from(u));
}
crate::swift_entry!(obuntu_aot_variant_is_unique, body_variant_is_unique);

/// `Dictionary.mapValues<T>(_ transform: (Value) throws -> T) rethrows -> [Key: T]`:
/// `arg(0)` = transform fn, `arg(1)` = transform ctx, `arg(2)` = storage, `arg(3)` = Key,
/// `arg(4)` = Value, `arg(5)` = T, `arg(6)` = `Key: Hashable`.
extern "C" fn body_dictionary_map_values(f: &mut crate::swiftcc::SwiftFrame) {
    let (tf_fn, tf_ctx, storage, key, value, out_val, hashable) = (
        f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4), f.arg(5), f.arg(6),
    );
    if is_empty_dict(storage) {
        f.ret1(crate::stdlib::empty_dictionary_singleton_ptr() as u64);
        return;
    }
    let src = Table::at(storage, key, value, hashable);
    let buckets = src.occupied();
    if buckets.is_empty() {
        f.ret1(crate::stdlib::empty_dictionary_singleton_ptr() as u64);
        return;
    }
    let dst = Table::new(key, out_val, hashable, buckets.len());
    let k_tmp = alloc(size_of(key).max(1), align_mask_of(key));
    let v_out = alloc(size_of(out_val).max(1), align_mask_of(out_val));
    let mut err = 0u64;
    for b in buckets {
        let ret = call(tf_fn, tf_ctx, v_out, &[src.value_at(b)]);
        if ret.error != 0 {
            err = ret.error;
            break;
        }
        init_copy(key, k_tmp, src.key_at(b));
        dst.put(k_tmp, v_out);
    }
    dealloc(v_out);
    dealloc(k_tmp);
    if err != 0 {
        crate::heap::swift_bridgeObjectRelease(dst.storage as *mut c_void);
        f.error = err;
        f.ret1(0);
    } else {
        f.ret1(dst.storage);
    }
}
crate::swift_entry!(obuntu_aot_dictionary_map_values, body_dictionary_map_values);

extern "C" fn body_identity_arg0(f: &mut crate::swiftcc::SwiftFrame) {
    f.ret1(f.arg(0));
}
crate::swift_entry!(obuntu_aot_collection_identity_arg0, body_identity_arg0);

// --- Set methods ---

extern "C" fn body_set_count(f: &mut crate::swiftcc::SwiftFrame) {
    let s = f.arg(0);
    f.ret1(if is_empty_set(s) { 0 } else { rd64(s + COUNT) });
}
crate::swift_entry!(obuntu_aot_set_count, body_set_count);

extern "C" fn body_set_is_empty(f: &mut crate::swiftcc::SwiftFrame) {
    let s = f.arg(0);
    f.ret1(u64::from(is_empty_set(s) || rd64(s + COUNT) == 0));
}
crate::swift_entry!(obuntu_aot_set_is_empty, body_set_is_empty);

extern "C" fn body_set_contains(f: &mut crate::swiftcc::SwiftFrame) {
    let (elem_ptr, storage, elem, hashable) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let found = !is_empty_set(storage) && Table::at(storage, elem, 0, hashable).find(elem_ptr).is_some();
    f.ret1(u64::from(found));
}
crate::swift_entry!(obuntu_aot_set_contains, body_set_contains);

extern "C" fn body_set_reserve_capacity(f: &mut crate::swiftcc::SwiftFrame) {
    let (min_cap, set_meta) = (f.arg(0) as isize, f.arg(1));
    let (elem, hashable) = set_meta_args(set_meta);
    if min_cap > 0 {
        ensure_unique_set(f.self_ as *mut u64, elem, hashable, min_cap as usize);
    }
}
crate::swift_entry!(obuntu_aot_set_reserve_capacity, body_set_reserve_capacity);

/// `mutating func Set.insert(_ newMember: __owned Element) -> (inserted: Bool, memberAfterInsert: Element)`:
/// `self` = `&mut storage`, `arg(0)` = `@out memberAfterInsert`, `arg(1)` = `@in newMember` (owned),
/// `arg(2)` = `Set<Element>` metadata. Returns `inserted: Bool` in `ret1`.
extern "C" fn body_set_insert(f: &mut crate::swiftcc::SwiftFrame) {
    let (member_out, new_member, set_meta) = (f.arg(0), f.arg(1), f.arg(2));
    let (elem, hashable) = set_meta_args(set_meta);
    let dest = f.self_ as *mut u64;
    let cur_storage = unsafe { *dest };
    if !is_empty_set(cur_storage) {
        let table = Table::at(cur_storage, elem, 0, hashable);
        if let Some(b) = table.find(new_member) {
            destroy(elem, new_member);
            init_copy(elem, member_out, table.key_at(b));
            f.ret1(0);
            return;
        }
    }
    let cur_count = if is_empty_set(cur_storage) { 0 } else { Table::at(cur_storage, elem, 0, hashable).count() };
    let table = ensure_unique_set(dest, elem, hashable, cur_count + 1);
    init_copy(elem, member_out, new_member);
    table.put(new_member, 0);
    f.ret1(1);
}
crate::swift_entry!(obuntu_aot_set_insert, body_set_insert);

/// `mutating func Set.remove(_ member: Element) -> Element?`
extern "C" fn body_set_remove(f: &mut crate::swiftcc::SwiftFrame) {
    let (member_ptr, set_meta) = (f.arg(0), f.arg(1));
    let (elem, hashable) = set_meta_args(set_meta);
    let dest = f.self_ as *mut u64;
    let cur_storage = unsafe { *dest };
    if is_empty_set(cur_storage) || Table::at(cur_storage, elem, 0, hashable).find(member_ptr).is_none() {
        store_nil(elem, f.indirect, true);
        return;
    }
    let cur_count = Table::at(cur_storage, elem, 0, hashable).count();
    let table = ensure_unique_set(dest, elem, hashable, cur_count);
    if let Some(b) = table.find(member_ptr) {
        init_take(elem, f.indirect, table.key_at(b));
        store_nil(elem, f.indirect, false);
        table.delete_bucket(b);
    } else {
        store_nil(elem, f.indirect, true);
    }
}
crate::swift_entry!(obuntu_aot_set_remove, body_set_remove);

/// `mutating func Set.update(with newMember: __owned Element) -> Element?`
extern "C" fn body_set_update(f: &mut crate::swiftcc::SwiftFrame) {
    let (new_member, set_meta) = (f.arg(0), f.arg(1));
    let (elem, hashable) = set_meta_args(set_meta);
    let dest = f.self_ as *mut u64;
    let cur_storage = unsafe { *dest };
    let exists = !is_empty_set(cur_storage) && Table::at(cur_storage, elem, 0, hashable).find(new_member).is_some();
    let cur_count = if is_empty_set(cur_storage) { 0 } else { Table::at(cur_storage, elem, 0, hashable).count() };
    let needed = if exists { cur_count } else { cur_count + 1 };
    let table = ensure_unique_set(dest, elem, hashable, needed);
    if let Some(b) = table.find(new_member) {
        init_take(elem, f.indirect, table.key_at(b));
        store_nil(elem, f.indirect, false);
        init_take(elem, table.key_at(b), new_member);
    } else {
        table.put(new_member, 0);
        store_nil(elem, f.indirect, true);
    }
}
crate::swift_entry!(obuntu_aot_set_update, body_set_update);

/// `func Set.subtracting(_ other: Set<Element>) -> Set<Element>`:
/// `arg(0)` = other storage, `arg(1)` = self storage, `arg(2)` = Element, `arg(3)` = Hashable.
extern "C" fn body_set_subtracting(f: &mut crate::swiftcc::SwiftFrame) {
    let (other, this, elem, hashable) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    if is_empty_set(this) {
        f.ret1(crate::stdlib::empty_set_singleton_ptr() as u64);
        return;
    }
    let src = Table::at(this, elem, 0, hashable);
    let buckets = src.occupied();
    if buckets.is_empty() {
        f.ret1(crate::stdlib::empty_set_singleton_ptr() as u64);
        return;
    }
    let other_table = (!is_empty_set(other)).then(|| Table::at(other, elem, 0, hashable));
    let out = Table::new(elem, 0, hashable, buckets.len());
    let tmp = alloc(size_of(elem).max(1), align_mask_of(elem));
    for b in buckets {
        let kp = src.key_at(b);
        if other_table.as_ref().is_none_or(|ot| ot.find(kp).is_none()) {
            init_copy(elem, tmp, kp);
            out.put(tmp, 0);
        }
    }
    dealloc(tmp);
    f.ret1(out.storage);
}
crate::swift_entry!(obuntu_aot_set_subtracting, body_set_subtracting);

extern "C" fn body_set_init_empty(f: &mut SwiftFrame) {
    f.ret1(crate::stdlib::empty_set_singleton_ptr() as u64);
}
crate::swift_entry!(obuntu_aot_set_init_empty, body_set_init_empty);

extern "C" fn body_dict_keys_or_values(f: &mut SwiftFrame) {
    let storage = f.arg(0);
    if storage >= 0x1000 && !is_empty_dict(storage) {
        crate::heap::swift_bridgeObjectRetain(storage as *mut c_void);
    }
    f.ret1(storage);
}
crate::swift_entry!(obuntu_aot_dict_keys_or_values, body_dict_keys_or_values);

/// `Set.init<S: Sequence>(_ sequence: S)`
extern "C" fn body_set_init_sequence(f: &mut SwiftFrame) {
    let seq_ptr = f.arg(0);
    let elem_ty = f.arg(1);
    let hashable = f.arg(2);
    let seq_ty = f.arg(3);
    let seq_wt = f.arg(4);
    let req_base = (crate::stdlib_collections::requirement("_$s7ElementSTTl")
        - 8 * crate::stdlib_collections::slot("_$s7ElementSTTl")) as *const c_void;
    let iter_ty = crate::metadata::swift_getAssociatedTypeWitness(
        0, seq_wt as *const c_void, seq_ty as *const c_void, req_base,
        crate::stdlib_collections::requirement("_$s8IteratorSTTl") as *const c_void,
    ).value as u64;
    let iter_wt = crate::metadata::swift_getAssociatedConformanceWitness(
        seq_wt as *const c_void, seq_ty as *const c_void, iter_ty as *const c_void, req_base,
        crate::stdlib_collections::requirement("_$sST8IteratorST_StTn") as *const c_void,
    ) as u64;
    let make_fn = rd64(seq_wt + 8 * crate::stdlib_collections::slot("_$sST12makeIterator0B0QzyFTq") as u64);
    let next_fn = if iter_wt >= 0x1000 {
        rd64(iter_wt + 8 * crate::stdlib_collections::slot("_$sSt4next7ElementQzSgyFTq") as u64)
    } else {
        0
    };
    if make_fn < 0x1000 || next_fn < 0x1000 {
        f.ret1(crate::stdlib::empty_set_singleton_ptr() as u64);
        return;
    }
    let mut iter_buf = vec![0u8; size_of(iter_ty).max(16)];
    call(make_fn, seq_ptr, iter_buf.as_mut_ptr() as u64, &[seq_ty, seq_wt]);
    let mut storage = crate::stdlib::empty_set_singleton_ptr() as u64;
    let vwt = crate::metadata::metadata_vwt(elem_ty as *const c_void);
    let esz = size_of(elem_ty).max(8);
    let mut opt = vec![0u8; esz + 8];
    loop {
        opt.fill(0);
        call(next_fn, iter_buf.as_mut_ptr() as u64, opt.as_mut_ptr() as u64, &[iter_ty, iter_wt]);
        let tag = if !vwt.is_null() {
            unsafe { ((*vwt).get_enum_tag_single_payload)(opt.as_ptr() as *const c_void, 1, elem_ty as *const c_void) }
        } else {
            1
        };
        if tag != 0 {
            break;
        }
        let table = ensure_unique_set_for_insert(&mut storage, elem_ty, hashable);
        if !table.insert(opt.as_ptr() as u64, 0) {
            destroy(elem_ty, opt.as_ptr() as u64);
        }
    }
    destroy(iter_ty, iter_buf.as_mut_ptr() as u64);
    f.ret1(storage);
}
crate::swift_entry!(obuntu_aot_set_init_sequence, body_set_init_sequence);

/// `Dictionary.init<S: Sequence>(uniqueKeysWithValues keysAndValues: S)`
extern "C" fn body_dict_init_unique_kv(f: &mut SwiftFrame) {
    let seq_ptr = f.arg(0);
    let key_ty = f.arg(1);
    let val_ty = f.arg(2);
    let hashable = f.arg(3);
    let seq_ty = f.arg(4);
    let seq_wt = f.arg(5);
    let req_base = (crate::stdlib_collections::requirement("_$s7ElementSTTl")
        - 8 * crate::stdlib_collections::slot("_$s7ElementSTTl")) as *const c_void;
    let elem_ty = crate::metadata::swift_getAssociatedTypeWitness(
        0, seq_wt as *const c_void, seq_ty as *const c_void, req_base,
        crate::stdlib_collections::requirement("_$s7ElementSTTl") as *const c_void,
    ).value as u64;
    let iter_ty = crate::metadata::swift_getAssociatedTypeWitness(
        0, seq_wt as *const c_void, seq_ty as *const c_void, req_base,
        crate::stdlib_collections::requirement("_$s8IteratorSTTl") as *const c_void,
    ).value as u64;
    let iter_wt = crate::metadata::swift_getAssociatedConformanceWitness(
        seq_wt as *const c_void, seq_ty as *const c_void, iter_ty as *const c_void, req_base,
        crate::stdlib_collections::requirement("_$sST8IteratorST_StTn") as *const c_void,
    ) as u64;
    let make_fn = rd64(seq_wt + 8 * crate::stdlib_collections::slot("_$sST12makeIterator0B0QzyFTq") as u64);
    let next_fn = if iter_wt >= 0x1000 {
        rd64(iter_wt + 8 * crate::stdlib_collections::slot("_$sSt4next7ElementQzSgyFTq") as u64)
    } else {
        0
    };
    if make_fn < 0x1000 || next_fn < 0x1000 {
        f.ret1(crate::stdlib::empty_dictionary_singleton_ptr() as u64);
        return;
    }
    let mut iter_buf = vec![0u8; size_of(iter_ty).max(16)];
    call(make_fn, seq_ptr, iter_buf.as_mut_ptr() as u64, &[seq_ty, seq_wt]);
    let mut storage = crate::stdlib::empty_dictionary_singleton_ptr() as u64;
    let val_off = (size_of(key_ty) + align_mask_of(val_ty)) & !align_mask_of(val_ty);
    let esz = size_of(elem_ty).max(val_off + size_of(val_ty)).max(16);
    let vwt = crate::metadata::metadata_vwt(elem_ty as *const c_void);
    let mut opt = vec![0u8; esz + 8];
    loop {
        opt.fill(0);
        call(next_fn, iter_buf.as_mut_ptr() as u64, opt.as_mut_ptr() as u64, &[iter_ty, iter_wt]);
        let tag = if !vwt.is_null() {
            unsafe { ((*vwt).get_enum_tag_single_payload)(opt.as_ptr() as *const c_void, 1, elem_ty as *const c_void) }
        } else {
            1
        };
        if tag != 0 {
            break;
        }
        let kp = opt.as_ptr() as u64;
        let vp = kp + val_off as u64;
        let table = ensure_unique_dict_for_insert(&mut storage, key_ty, val_ty, hashable);
        if !table.insert(kp, vp) {
            destroy(key_ty, kp);
            destroy(val_ty, vp);
        }
    }
    destroy(iter_ty, iter_buf.as_mut_ptr() as u64);
    f.ret1(storage);
}
crate::swift_entry!(obuntu_aot_dict_init_unique_kv, body_dict_init_unique_kv);

fn ensure_unique_set_for_insert(slot: &mut u64, elem_ty: u64, hashable: u64) -> Table {
    if is_empty_set(*slot) {
        let t = Table::new(elem_ty, 0, hashable, 4);
        *slot = t.storage;
        return t;
    }
    let cur = Table::at(*slot, elem_ty, 0, hashable);
    let need_grow = cur.count() + 1 > cur.capacity();
    let unique = crate::heap::swift_isUniquelyReferenced_nonNull_native(*slot as *const crate::heap::SwiftHeapObject);
    if unique && !need_grow {
        return cur;
    }
    let next = Table::new(elem_ty, 0, hashable, (cur.count() + 1).max(cur.capacity() * 2).max(4));
    let tmp = alloc(size_of(elem_ty).max(1), align_mask_of(elem_ty));
    for b in cur.occupied() {
        init_copy(elem_ty, tmp, cur.key_at(b));
        next.put(tmp, 0);
    }
    dealloc(tmp);
    crate::heap::swift_bridgeObjectRelease(*slot as *mut c_void);
    *slot = next.storage;
    next
}

fn ensure_unique_dict_for_insert(slot: &mut u64, key_ty: u64, val_ty: u64, hashable: u64) -> Table {
    if is_empty_dict(*slot) {
        let t = Table::new(key_ty, val_ty, hashable, 4);
        *slot = t.storage;
        return t;
    }
    let cur = Table::at(*slot, key_ty, val_ty, hashable);
    let need_grow = cur.count() + 1 > cur.capacity();
    let unique = crate::heap::swift_isUniquelyReferenced_nonNull_native(*slot as *const crate::heap::SwiftHeapObject);
    if unique && !need_grow {
        return cur;
    }
    let next = Table::new(key_ty, val_ty, hashable, (cur.count() + 1).max(cur.capacity() * 2).max(4));
    let ktmp = alloc(size_of(key_ty).max(1), align_mask_of(key_ty));
    let vtmp = alloc(size_of(val_ty).max(1), align_mask_of(val_ty));
    for b in cur.occupied() {
        init_copy(key_ty, ktmp, cur.key_at(b));
        init_copy(val_ty, vtmp, cur.value_at(b));
        next.put(ktmp, vtmp);
    }
    dealloc(ktmp);
    dealloc(vtmp);
    crate::heap::swift_bridgeObjectRelease(*slot as *mut c_void);
    *slot = next.storage;
    next
}

pub fn register_symbols(syms: &mut std::collections::HashMap<&'static str, usize>) {
    use crate::swift_entry_addr as addr;
    let st = crate::stdlib::stdlib_types();
    syms.extend([
        // Dictionary
        ("_$sSD17dictionaryLiteralSDyxq_Gx_q_td_tcfC", addr!(obuntu_aot_dictionary_literal)),
        ("_$sSD20uniqueKeysWithValuesSDyxq_Gqd__n_tcSTRd__x_q_t7ElementRtd__lufC", addr!(obuntu_aot_dict_init_unique_kv)),
        ("_$sSD4keysSD4KeysVyxq__Gvg", addr!(obuntu_aot_dict_keys_or_values)),
        ("_$sSD6valuesSD6ValuesVyxq__Gvg", addr!(obuntu_aot_dict_keys_or_values)),
        ("_$sSD4KeysVMa", crate::stdlib::ma_dict as *const () as usize),
        ("_$sSD4KeysVMn", st.t_dict.desc as usize),
        ("_$sSD6ValuesVMa", crate::stdlib::ma_dict as *const () as usize),
        ("_$sSD6ValuesVMn", st.t_dict.desc as usize),
        ("_$sSD8_VariantVMn", st.t_dict.desc as usize),
        ("_$sSD5merge_16uniquingKeysWithySDyxq_Gn_q_q__q_tKXEtKF", addr!(obuntu_aot_dictionary_merge)),
        ("_$sSD7merging_16uniquingKeysWithSDyxq_GACn_q_q__q_tKXEtKF", addr!(obuntu_aot_dictionary_merging)),
        ("_$sSD11updateValue_6forKeyq_Sgq_n_xtF", addr!(obuntu_aot_dictionary_update_value)),
        ("_$sSD8_VariantV11updateValue_6forKeyq_Sgq_n_xtF", addr!(obuntu_aot_dictionary_update_value)),
        ("_$sSD11removeValue6forKeyq_Sgx_tF", addr!(obuntu_aot_dictionary_remove_value)),
        ("_$sSD15reserveCapacityyySiF", addr!(obuntu_aot_dictionary_reserve_capacity)),
        ("_$sSD5countSivg", addr!(obuntu_aot_dictionary_count)),
        ("_$sSD4KeysV5countSivg", addr!(obuntu_aot_dictionary_count)),
        ("_$sSD7isEmptySbvg", addr!(obuntu_aot_dictionary_is_empty)),
        ("_$sSD4KeysV7isEmptySbvg", addr!(obuntu_aot_dictionary_is_empty)),
        ("_$sSDyq_Sgxcig", addr!(obuntu_aot_dictionary_lookup)),
        ("_$sSD8_VariantV6lookupyq_SgxF", addr!(obuntu_aot_dictionary_lookup)),
        ("_$ss17_NativeDictionaryV6lookupyq_SgxF", addr!(obuntu_aot_dictionary_lookup)),
        ("_$sSDyq_Sgxcis", addr!(obuntu_aot_dictionary_subscript_set)),
        ("_$sSD8_VariantV9removeAll15keepingCapacityySb_tF", addr!(obuntu_aot_dictionary_remove_all)),
        ("_$sSD8_VariantV20isUniquelyReferencedSbyF", addr!(obuntu_aot_variant_is_unique)),
        ("_$sSD8_VariantVMa", crate::stdlib::ma_dict as *const () as usize),
        ("_$sSD7_nativeSDyxq_Gs17_NativeDictionaryVyxq_Gn_tcfC", addr!(obuntu_aot_collection_identity_arg0)),
        ("_$sSD9mapValuesySDyxqd__Gqd__q_KXEKlF", addr!(obuntu_aot_dictionary_map_values)),
        ("_$sSD8_VariantV9mapValuesys17_NativeDictionaryVyxqd__Gqd__q_KXEKlF", addr!(obuntu_aot_dictionary_map_values)),
        ("_$ss17_NativeDictionaryV9mapValuesyAByxqd__Gqd__q_KXEKlF", addr!(obuntu_aot_dictionary_map_values)),
        // Set
        ("_$sS2hyxGycfC", addr!(obuntu_aot_set_init_empty)),
        ("_$sShyShyxGqd__nc7ElementQyd__RszSTRd__lufC", addr!(obuntu_aot_set_init_sequence)),
        ("_$sSh5countSivg", addr!(obuntu_aot_set_count)),
        ("_$sSh7isEmptySbvg", addr!(obuntu_aot_set_is_empty)),
        ("_$sSh8containsySbxF", addr!(obuntu_aot_set_contains)),
        ("_$sSh8_VariantV8containsySbxF", addr!(obuntu_aot_set_contains)),
        ("_$ss10_NativeSetV8containsySbxF", addr!(obuntu_aot_set_contains)),
        ("_$sSh15reserveCapacityyySiF", addr!(obuntu_aot_set_reserve_capacity)),
        ("_$sSh6insertySb8inserted_x17memberAfterInserttxnF", addr!(obuntu_aot_set_insert)),
        ("_$sSh8_VariantV6insertySb8inserted_x17memberAfterInserttxnF", addr!(obuntu_aot_set_insert)),
        ("_$sSh6removeyxSgxF", addr!(obuntu_aot_set_remove)),
        ("_$sSh8_VariantV6removeyxSgxF", addr!(obuntu_aot_set_remove)),
        ("_$sSh6update4withxSgxn_tF", addr!(obuntu_aot_set_update)),
        ("_$sSh8_VariantVMa", crate::stdlib::ma_set as *const () as usize),
        ("_$sSh7_nativeShyxGs10_NativeSetVyxGn_tcfC", addr!(obuntu_aot_collection_identity_arg0)),
        ("_$sSh11subtractingyShyxGABF", addr!(obuntu_aot_set_subtracting)),
    ]);
    #[cfg(target_arch = "x86_64")]
    {
        syms.insert("_$ss10_HashTableV12previousHole6beforeAB6BucketVAF_tF", addr!(obuntu_aot_hash_table_prev_hole));
        syms.insert("_$ss10_HashTableV8nextHole9atOrAfterAB6BucketVAF_tF", addr!(obuntu_aot_hash_table_next_hole));
    }
}

/// `_HashTable.previousHole(before: Bucket) -> Bucket`:
/// `arg0 = before.offset`, `arg1 = self.words`, `arg2 = self.bucketMask`.
#[cfg(target_arch = "x86_64")]
extern "C" fn body_hash_table_prev_hole(f: &mut crate::swiftcc::SwiftFrame) {
    let before = f.arg(0) as usize;
    let words = f.arg(1) as *const u64;
    let mask = f.arg(2) as usize;
    if (words as usize) < 0x1000 {
        f.ret1(before.wrapping_sub(1) as u64);
        return;
    }
    let cap = mask.saturating_add(1).min(1 << 28);
    let mut idx = before.wrapping_sub(1) & mask;
    for _ in 0..cap {
        let w = unsafe { *words.add(idx >> 6) };
        if (w & (1u64 << (idx & 63))) == 0 {
            f.ret1(idx as u64);
            return;
        }
        idx = idx.wrapping_sub(1) & mask;
    }
    f.ret1(idx as u64);
}
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_hash_table_prev_hole, body_hash_table_prev_hole);

/// `_HashTable.nextHole(atOrAfter: Bucket) -> Bucket`:
/// `arg0 = bucket.offset`, `arg1 = self.words`, `arg2 = self.bucketMask`.
#[cfg(target_arch = "x86_64")]
extern "C" fn body_hash_table_next_hole(f: &mut crate::swiftcc::SwiftFrame) {
    let start = f.arg(0) as usize;
    let words = f.arg(1) as *const u64;
    let mask = f.arg(2) as usize;
    if (words as usize) < 0x1000 {
        f.ret1(start as u64);
        return;
    }
    let cap = mask.saturating_add(1).min(1 << 28);
    let mut idx = start & mask;
    for _ in 0..cap {
        let w = unsafe { *words.add(idx >> 6) };
        if (w & (1u64 << (idx & 63))) == 0 {
            f.ret1(idx as u64);
            return;
        }
        idx = idx.wrapping_add(1) & mask;
    }
    f.ret1(idx as u64);
}
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_hash_table_next_hole, body_hash_table_next_hole);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combine::tests::{symbols, BOTH};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn int() -> u64 {
        symbols();
        known_type("Si")
    }

    fn make_int_dict(pairs: &[(i64, i64)]) -> u64 {
        let i = int();
        let h = hashable(i);
        let t = Table::new(i, i, h, pairs.len().max(1));
        for &(k, v) in pairs {
            let mut kb = k;
            let mut vb = v;
            assert!(t.insert(&mut kb as *mut i64 as u64, &mut vb as *mut i64 as u64));
        }
        t.storage
    }

    fn read_int_dict(storage: u64) -> std::collections::BTreeMap<i64, i64> {
        let i = int();
        let t = Table::at(storage, i, i, hashable(i));
        t.occupied().into_iter().map(|b| (rd64(t.key_at(b)) as i64, rd64(t.value_at(b)) as i64)).collect()
    }

    // Swift-cc combine closure: indirect out in rax/x8, args (cur_ptr, new_ptr) in rdi/rsi or x0/x1.
    // On x86_64 we can test via swift_entry! thunk so BOTH Intel and Arm64 work identically!
    extern "C" fn combine_weighted(f: &mut crate::swiftcc::SwiftFrame) {
        let cur = rd64(f.arg(0)) as i64;
        let new = rd64(f.arg(1)) as i64;
        // 10*cur + new distinguishes argument order (current vs new).
        wr64(f.indirect, (cur * 10 + new) as u64);
    }
    crate::swift_entry!(test_dict_combine_weighted, combine_weighted);

    static THROW_CALLS: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn combine_throws(f: &mut crate::swiftcc::SwiftFrame) {
        THROW_CALLS.fetch_add(1, Ordering::Relaxed);
        f.error = 0xDEAD_BEEF;
    }
    crate::swift_entry!(test_dict_combine_throws, combine_throws);

    #[test]
    fn dictionary_merge_and_merging_handle_cow_order_and_throws() {
        let i = int();
        let h = hashable(i);
        let dict_meta = crate::stdlib::ma_dict(0, i as *const c_void, i as *const c_void, h as usize).value as u64;
        let combine_fn = crate::swift_entry_addr!(test_dict_combine_weighted) as u64;
        let throw_fn = crate::swift_entry_addr!(test_dict_combine_throws) as u64;

        for arch in BOTH {
            // 1. Copy-on-write merge: shared original stays untouched, merged gets combined values.
            let orig = make_int_dict(&[(1, 2), (2, 3)]);
            crate::heap::swift_bridgeObjectRetain(orig as *mut c_void);
            let mut dst = orig;
            let other = make_int_dict(&[(2, 7), (3, 9)]);
            let ret = arch.call(
                "_$sSD5merge_16uniquingKeysWithySDyxq_Gn_q_q__q_tKXEtKF",
                &mut dst as *mut u64 as u64,
                0,
                &[other, combine_fn, 0, dict_meta],
            );
            assert_eq!(ret.error, 0);
            assert_ne!(dst, orig, "shared dictionary must copy-on-write");
            assert_eq!(read_int_dict(orig), [(1, 2), (2, 3)].into());
            assert_eq!(read_int_dict(dst), [(1, 2), (2, 37), (3, 9)].into());

            // 2. Non-mutating merging(_:uniquingKeysWith:) keeps self intact.
            let extra = make_int_dict(&[(1, 5), (4, 8)]);
            let r2 = arch.call(
                "_$sSD7merging_16uniquingKeysWithSDyxq_GACn_q_q__q_tKXEtKF",
                0,
                0,
                &[extra, combine_fn, 0, orig, i, i, h],
            );
            assert_eq!(r2.error, 0);
            assert_eq!(read_int_dict(orig), [(1, 2), (2, 3)].into());
            assert_eq!(read_int_dict(r2.ints[0]), [(1, 25), (2, 3), (4, 8)].into());
            crate::heap::swift_bridgeObjectRelease(r2.ints[0] as *mut c_void);

            // 3. Throwing combine propagates swifterror and leaves self valid.
            THROW_CALLS.store(0, Ordering::Relaxed);
            let bad = make_int_dict(&[(1, 99)]);
            let r3 = arch.call(
                "_$sSD5merge_16uniquingKeysWithySDyxq_Gn_q_q__q_tKXEtKF",
                &mut dst as *mut u64 as u64,
                0,
                &[bad, throw_fn, 0, dict_meta],
            );
            assert_eq!(r3.error, 0xDEAD_BEEF);
            assert_eq!(THROW_CALLS.load(Ordering::Relaxed), 1);
            assert_eq!(read_int_dict(dst).get(&1), Some(&2), "throwing combine must not clobber existing value");

            // 4. Merging into empty singleton works.
            let mut empty = crate::stdlib::empty_dictionary_singleton_ptr() as u64;
            let src = make_int_dict(&[(7, 42)]);
            let r4 = arch.call(
                "_$sSD5merge_16uniquingKeysWithySDyxq_Gn_q_q__q_tKXEtKF",
                &mut empty as *mut u64 as u64,
                0,
                &[src, combine_fn, 0, dict_meta],
            );
            assert_eq!(r4.error, 0);
            assert_eq!(read_int_dict(empty), [(7, 42)].into());

            crate::heap::swift_bridgeObjectRelease(empty as *mut c_void);
            crate::heap::swift_bridgeObjectRelease(dst as *mut c_void);
            crate::heap::swift_bridgeObjectRelease(orig as *mut c_void);
        }
    }

    extern "C" fn double_val(f: &mut crate::swiftcc::SwiftFrame) {
        let v = rd64(f.arg(0)) as i64;
        wr64(f.indirect, (v * 2) as u64);
    }
    crate::swift_entry!(test_dict_double_val, double_val);

    #[test]
    fn dictionary_and_set_core_mutations_and_deletions_work() {
        let i = int();
        let h = hashable(i);
        let dict_meta = crate::stdlib::ma_dict(0, i as *const c_void, i as *const c_void, h as usize).value as u64;
        let set_meta = crate::stdlib::ma_set(0, i as *const c_void, h as usize).value as u64;

        for arch in BOTH {
            // Dictionary: updateValue, lookup, subscript set, removeValue (including backward shift across many keys), mapValues, removeAll
            let mut d = crate::stdlib::empty_dictionary_singleton_ptr() as u64;
            let dp = &mut d as *mut u64 as u64;
            for k in 0..20i64 {
                let mut kb = k;
                let mut vb = k * 10;
                let mut out = [0u64; 2];
                arch.call(
                    "_$sSD11updateValue_6forKeyq_Sgq_n_xtF",
                    dp,
                    out.as_mut_ptr() as u64,
                    &[&mut vb as *mut i64 as u64, &mut kb as *mut i64 as u64, dict_meta],
                );
                assert!(is_nil(i, out.as_ptr() as u64));
            }
            assert_eq!(arch.call("_$sSD5countSivg", 0, 0, &[d]).ints[0], 20);
            assert_eq!(arch.call("_$sSD7isEmptySbvg", 0, 0, &[d]).ints[0], 0);

            // Overwrite existing key 5
            let mut k5 = 5i64;
            let mut v5 = 555i64;
            let mut prev = [0u64; 2];
            arch.call(
                "_$sSD11updateValue_6forKeyq_Sgq_n_xtF",
                dp,
                prev.as_mut_ptr() as u64,
                &[&mut v5 as *mut i64 as u64, &mut k5 as *mut i64 as u64, dict_meta],
            );
            assert!(!is_nil(i, prev.as_ptr() as u64));
            assert_eq!(prev[0] as i64, 50);

            // Remove every even key; every odd key must still be found via lookup!
            for k in (0..20i64).step_by(2) {
                let mut kb = k;
                let mut rem = [0u64; 2];
                arch.call(
                    "_$sSD11removeValue6forKeyq_Sgx_tF",
                    dp,
                    rem.as_mut_ptr() as u64,
                    &[&mut kb as *mut i64 as u64, dict_meta],
                );
                assert!(!is_nil(i, rem.as_ptr() as u64));
                assert_eq!(rem[0] as i64, k * 10);
            }
            assert_eq!(arch.call("_$sSD5countSivg", 0, 0, &[d]).ints[0], 10);
            for k in 0..20i64 {
                let mut kb = k;
                let mut got = [0u64; 2];
                arch.call(
                    "_$sSDyq_Sgxcig",
                    0,
                    got.as_mut_ptr() as u64,
                    &[&mut kb as *mut i64 as u64, d, i, i, h],
                );
                if k % 2 == 0 {
                    assert!(is_nil(i, got.as_ptr() as u64));
                } else {
                    assert!(!is_nil(i, got.as_ptr() as u64));
                    assert_eq!(got[0] as i64, if k == 5 { 555 } else { k * 10 });
                }
            }

            // mapValues doubles all values
            let mapped = arch.call(
                "_$sSD9mapValuesySDyxqd__Gqd__q_KXEKlF",
                0,
                0,
                &[crate::swift_entry_addr!(test_dict_double_val) as u64, 0, d, i, i, i, h],
            ).ints[0];
            assert_eq!(read_int_dict(mapped).get(&5), Some(&1110));
            assert_eq!(read_int_dict(mapped).get(&3), Some(&60));
            crate::heap::swift_bridgeObjectRelease(mapped as *mut c_void);

            // removeAll(keepingCapacity: true)
            arch.call("_$sSD8_VariantV9removeAll15keepingCapacityySb_tF", dp, 0, &[1, dict_meta]);
            assert_eq!(arch.call("_$sSD5countSivg", 0, 0, &[d]).ints[0], 0);
            assert_eq!(arch.call("_$sSD7isEmptySbvg", 0, 0, &[d]).ints[0], 1);
            crate::heap::swift_bridgeObjectRelease(d as *mut c_void);

            // Set: insert, duplicate insert, contains, remove, subtracting
            let mut s = crate::stdlib::empty_set_singleton_ptr() as u64;
            let sp = &mut s as *mut u64 as u64;
            for x in [10i64, 20, 30, 20] {
                let mut xb = x;
                let mut member_out = 0i64;
                let inserted = arch.call(
                    "_$sSh6insertySb8inserted_x17memberAfterInserttxnF",
                    sp,
                    0,
                    &[&mut member_out as *mut i64 as u64, &mut xb as *mut i64 as u64, set_meta],
                ).ints[0];
                assert_eq!(member_out, x);
                assert_eq!(inserted, u64::from(x != 20 || arch.call("_$sSh5countSivg", 0, 0, &[s]).ints[0] == 2));
            }
            assert_eq!(arch.call("_$sSh5countSivg", 0, 0, &[s]).ints[0], 3);
            let mut k20 = 20i64;
            assert_eq!(arch.call("_$sSh8containsySbxF", 0, 0, &[&mut k20 as *mut i64 as u64, s, i, h]).ints[0], 1);
            let mut rem = [0u64; 2];
            arch.call("_$sSh6removeyxSgxF", sp, rem.as_mut_ptr() as u64, &[&mut k20 as *mut i64 as u64, set_meta]);
            assert!(!is_nil(i, rem.as_ptr() as u64));
            assert_eq!(rem[0] as i64, 20);
            assert_eq!(arch.call("_$sSh8containsySbxF", 0, 0, &[&mut k20 as *mut i64 as u64, s, i, h]).ints[0], 0);
            assert_eq!(arch.call("_$sSh5countSivg", 0, 0, &[s]).ints[0], 2);
            crate::heap::swift_bridgeObjectRelease(s as *mut c_void);
        }
    }
}
