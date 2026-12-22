//! Native `Dictionary` and `Set` storage.
//!
//! `_DictionaryStorage` and `_SetStorage` keep their count, capacity, scale and hash seed in
//! the header, a bitmap of occupied buckets, and the keys and values in two arrays. An
//! element lives in the first free bucket at or after the one its seeded hash names, which
//! is also how code compiled into apps finds it.

use crate::rt::*;
use crate::{collections, container_eq};
use std::ffi::c_void;

const COUNT: u64 = 0x10;
const CAPACITY: u64 = 0x18;
const SCALE: u64 = 0x20;
const SEED: u64 = 0x28;
const KEYS: u64 = 0x30;
const VALUES: u64 = 0x38;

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
        let class = if is_set {
            collections::ma_set_storage(0, key as *const c_void).value
        } else {
            collections::ma_dict_storage(0, key as *const c_void, value as *const c_void).value
        };
        let storage = collections::alloc_hash_storage(class, key as *const c_void, value as *const c_void, capacity, is_set);
        Table { storage: storage as u64, key, value, hashable }
    }
    pub fn count(&self) -> usize {
        rd64(self.storage + COUNT) as usize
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
    fn probe(&self, key: u64) -> (u64, bool) {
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

pub fn register_symbols(syms: &mut std::collections::HashMap<&'static str, usize>) {
    syms.insert("_$sSD17dictionaryLiteralSDyxq_Gx_q_td_tcfC", crate::swift_entry_addr!(obuntu_aot_dictionary_literal));
}
