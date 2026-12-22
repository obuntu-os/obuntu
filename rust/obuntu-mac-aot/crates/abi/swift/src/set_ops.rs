//! Inserting into a native `Set<Element>`.
//!
//! `_SetStorage` keeps its count, capacity, scale and per-instance hash seed in the header, a
//! bitmap of occupied buckets, and the elements. An element lives in the first free bucket at
//! or after the one its seeded hash names, which is also how code compiled into apps finds it.

use crate::rt::*;
use crate::collections;
use std::ffi::c_void;

const COUNT: u64 = 0x10;
const CAPACITY: u64 = 0x18;
const SCALE: u64 = 0x20;
const SEED: u64 = 0x28;
const ELEMENTS: u64 = 0x30;
const BITMAP: u64 = 0x40;
/// Slots of the `Hashable` table.
const EQUATABLE: u64 = 1;
const RAW_HASH: u64 = 4;

struct Table {
    storage: u64,
    element: u64,
    stride: u64,
    hashable: u64,
}

impl Table {
    fn new(storage: u64, element: u64, hashable: u64) -> Table {
        Table { storage, element, stride: stride_of(element) as u64, hashable }
    }
    fn mask(&self) -> u64 {
        (collections::dict_bucket_count(rd8(self.storage + SCALE)) as u64).saturating_sub(1)
    }
    fn address(&self, bucket: u64) -> u64 {
        rd64(self.storage + ELEMENTS) + bucket * self.stride
    }
    fn is_occupied(&self, bucket: u64) -> bool {
        rd64(self.storage + BITMAP + 8 * (bucket / 64)) >> (bucket % 64) & 1 != 0
    }
    /// The bucket holding an element equal to the one at `value`, or the free one for it.
    fn find(&self, value: u64) -> (u64, bool) {
        let hash = call(rd64(self.hashable + 8 * RAW_HASH), value, 0, &[rd64(self.storage + SEED), self.element, self.hashable]).ints[0];
        let equatable = rd64(self.hashable + 8 * EQUATABLE);
        let mut bucket = hash & self.mask();
        while self.is_occupied(bucket) {
            if crate::container_eq::equal(self.element, equatable, self.address(bucket), value) {
                return (bucket, true);
            }
            bucket = (bucket + 1) & self.mask();
        }
        (bucket, false)
    }
    fn put(&self, bucket: u64, value: u64) {
        init_take(self.element, self.address(bucket), value);
        let word = self.storage + BITMAP + 8 * (bucket / 64);
        wr64(word, rd64(word) | 1 << (bucket % 64));
        wr64(self.storage + COUNT, rd64(self.storage + COUNT) + 1);
    }
    fn occupied(&self) -> Vec<u64> {
        if rd64(self.storage + COUNT) == 0 {
            return Vec::new();
        }
        (0..=self.mask()).filter(|&b| self.is_occupied(b)).collect()
    }
}

/// Inserts the element at `value`, which is taken, into the `Set<element>` at `set`; false
/// (and the element is destroyed) when an equal one is there already.
pub fn insert(set: u64, element: u64, value: u64) -> bool {
    let hashable = conforms(element, known_protocol("SH"));
    if hashable == 0 {
        fatal(&format!("{} is not Hashable", type_name(element)));
    }
    let storage = rd64(set);
    if storage >> 56 != 0 || obuntu_abi_objc::runtime::is_objc_instance(storage as *const c_void) {
        fatal("insertion into a Set that is still an NSSet");
    }
    let mut table = Table::new(storage, element, hashable);
    let count = rd64(storage + COUNT);
    if count > 0 && table.find(value).1 {
        destroy(element, value);
        return false;
    }
    let unique = crate::heap::swift_isUniquelyReferenced_nonNull_native(storage as *const _);
    if !unique || count >= rd64(storage + CAPACITY) {
        let class = storage_class(element);
        let capacity = (count as usize + 1).max(if count >= rd64(storage + CAPACITY) { 2 * count as usize } else { rd64(storage + CAPACITY) as usize });
        let new = collections::alloc_hash_storage(class as *const c_void, element as *const c_void, std::ptr::null(), capacity, true) as u64;
        let grown = Table::new(new, element, hashable);
        for b in table.occupied() {
            let from = table.address(b);
            let copy = alloc(size_of(element).max(1), align_mask_of(element));
            if unique { init_take(element, copy, from) } else { init_copy(element, copy, from) };
            grown.put(grown.find(copy).0, copy);
            dealloc(copy);
        }
        if unique && count > 0 {
            // Its elements have moved.
            wr64(storage + COUNT, 0);
            collections::clear_hash_bitmap(storage as *mut u8, table.mask() as usize + 1);
        }
        release(storage);
        wr64(set, new);
        table = grown;
    }
    table.put(table.find(value).0, value);
    true
}

fn storage_class(element: u64) -> u64 {
    collections::ma_set_storage(0, element as *const c_void).value as u64
}

/// The elements of the `Set<element>` at `set`, by address.
pub fn elements(set: u64, element: u64) -> Vec<u64> {
    let t = Table::new(rd64(set), element, 0);
    t.occupied().into_iter().map(|b| t.address(b)).collect()
}
