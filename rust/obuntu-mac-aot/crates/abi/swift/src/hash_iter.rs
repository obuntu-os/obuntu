//! `_HashTable` bitmap helpers, `_NativeDictionary` / `_NativeSet` low-level mutating and
//! iterator entry points, `Dictionary.Iterator` / `Set.Iterator` constructors, and
//! `__CocoaDictionary` / `__CocoaSet` Objective-C bridges.

use crate::collections;
use crate::hash_table::{
    dict_meta_args, ensure_unique_dict, is_empty_dict, Table, CAPACITY, COUNT, KEYS, SCALE, SEED,
    VALUES,
};
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use obuntu_abi_objc::runtime::{objc_msgSend, objc_release, objc_retain};
use obuntu_abi_objc::selector::sel_registerName;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::sync::{Mutex, OnceLock};

const COCOA_ITER_TAG: u64 = 1u64 << 63;

fn sel(name: &[u8]) -> *const c_char {
    sel_registerName(name.as_ptr() as *const c_char)
}

// --- _HashTable bitmap helpers ---

/// `_HashTable.startBucket.getter`: `arg(0)` = `words`, `arg(1)` = `bucketMask`.
/// Returns the first occupied bucket index, or `bucketMask + 1` if empty.
extern "C" fn body_ht_start_bucket(f: &mut SwiftFrame) {
    let (words, mask) = (f.arg(0), f.arg(1));
    let bucket_count = mask.wrapping_add(1);
    if words < 0x1000 || bucket_count == 0 {
        f.ret1(bucket_count);
        return;
    }
    let word_count = (mask.saturating_add(64)) >> 6;
    for w in 0..word_count {
        let bits = rd64(words + w * 8);
        if bits != 0 {
            let idx = (w << 6) + bits.trailing_zeros() as u64;
            f.ret1(idx.min(bucket_count));
            return;
        }
    }
    f.ret1(bucket_count);
}
crate::swift_entry!(obuntu_aot_ht_start_bucket, body_ht_start_bucket);

/// `_HashTable.nextHole(atOrAfter:)`: `arg(0)` = `bucket`, `arg(1)` = `words`, `arg(2)` = `bucketMask`.
extern "C" fn body_ht_next_hole(f: &mut SwiftFrame) {
    let (start, words, mask) = (f.arg(0), f.arg(1), f.arg(2));
    if words < 0x1000 {
        f.ret1(start & mask);
        return;
    }
    let bucket_count = mask.wrapping_add(1);
    let mut b = start & mask;
    for _ in 0..bucket_count {
        let word = rd64(words + (b >> 6) * 8);
        if ((word >> (b & 63)) & 1) == 0 {
            f.ret1(b);
            return;
        }
        b = (b + 1) & mask;
    }
    f.ret1(start & mask);
}
crate::swift_entry!(obuntu_aot_ht_next_hole, body_ht_next_hole);

/// `_HashTable.previousHole(before:)`: `arg(0)` = `bucket`, `arg(1)` = `words`, `arg(2)` = `bucketMask`.
extern "C" fn body_ht_prev_hole(f: &mut SwiftFrame) {
    let (start, words, mask) = (f.arg(0), f.arg(1), f.arg(2));
    if words < 0x1000 {
        f.ret1(start.wrapping_sub(1) & mask);
        return;
    }
    let bucket_count = mask.wrapping_add(1);
    let mut b = start.wrapping_sub(1) & mask;
    for _ in 0..bucket_count {
        let word = rd64(words + (b >> 6) * 8);
        if ((word >> (b & 63)) & 1) == 0 {
            f.ret1(b);
            return;
        }
        b = b.wrapping_sub(1) & mask;
    }
    f.ret1(start.wrapping_sub(1) & mask);
}
crate::swift_entry!(obuntu_aot_ht_prev_hole, body_ht_prev_hole);

// --- _NativeDictionary / _NativeSet iterators & Dictionary/Set.Iterator ---

/// `_NativeDictionary<K, V>.makeIterator() -> _NativeDictionary<K, V>.Iterator`:
/// `arg(0)` = `storage`, `f.indirect` = 40-byte output `(storage, words, mask, wordIndex, currentWord)`.
extern "C" fn body_native_dict_make_iter(f: &mut SwiftFrame) {
    let storage = f.arg(0);
    let out = f.indirect;
    if storage < 0x1000 || out < 0x1000 {
        if out >= 0x1000 {
            unsafe { std::ptr::write_bytes(out as *mut u8, 0, 40) };
        }
        return;
    }
    let words = storage + 0x40;
    let scale = rd8(storage + SCALE);
    let bucket_count = 1u64 << (scale & 63);
    let mask = bucket_count.wrapping_sub(1);
    let first_mask = if bucket_count >= 64 { u64::MAX } else { (1u64 << bucket_count) - 1 };
    let first_word = rd64(words) & first_mask;
    wr64(out, storage);
    wr64(out + 0x08, words);
    wr64(out + 0x10, mask);
    wr64(out + 0x18, 0);
    wr64(out + 0x20, first_word);
}
crate::swift_entry!(obuntu_aot_ndict_make_iter, body_native_dict_make_iter);

/// `Dictionary.Iterator.init(_native:)` & `Set.Iterator.init(_native:)`:
/// Copies the 40-byte native iterator into `f.indirect` (bit 63 of word 0 clear = `.native`).
extern "C" fn body_iter_init_native(f: &mut SwiftFrame) {
    let (src, dst) = (f.arg(0), f.indirect);
    if src >= 0x1000 && dst >= 0x1000 {
        unsafe { std::ptr::copy_nonoverlapping(src as *const u8, dst as *mut u8, 40) };
    }
}
crate::swift_entry!(obuntu_aot_iter_init_native, body_iter_init_native);

/// `Dictionary.Iterator.init(_cocoa:)` & `Set.Iterator.init(_cocoa:)`:
/// Stores `cocoa_iter | (1 << 63)` in word 0 of `f.indirect` and zeroes words 1..5.
extern "C" fn body_iter_init_cocoa(f: &mut SwiftFrame) {
    let (cocoa_iter, dst) = (f.arg(0), f.indirect);
    if dst >= 0x1000 {
        wr64(dst, cocoa_iter | COCOA_ITER_TAG);
        wr64(dst + 0x08, 0);
        wr64(dst + 0x10, 0);
        wr64(dst + 0x18, 0);
        wr64(dst + 0x20, 0);
    }
}
crate::swift_entry!(obuntu_aot_iter_init_cocoa, body_iter_init_cocoa);

// --- _NativeDictionary & _NativeSet low-level mutating methods ---

fn copy_dict_preserving_buckets(dest: *mut u64, key: u64, value: u64, hashable: u64) -> Table {
    let old = unsafe { *dest };
    let scale = rd8(old + SCALE);
    let age = rd32(old + 0x24);
    let seed = rd64(old + SEED);
    let class = collections::ma_dict_storage(0, key as *const c_void, value as *const c_void).value;
    let new_storage = collections::alloc_hash_storage_with_scale(
        class,
        key as *const c_void,
        value as *const c_void,
        scale,
        age,
        seed,
        false,
    ) as u64;
    let old_t = Table::at(old, key, value, hashable);
    let new_t = Table::at(new_storage, key, value, hashable);
    let bucket_count = collections::dict_bucket_count(scale);
    let bitmap_words = bucket_count.div_ceil(64);
    unsafe {
        std::ptr::copy_nonoverlapping(
            (old + 0x40) as *const u8,
            (new_storage + 0x40) as *mut u8,
            bitmap_words * 8,
        );
    }
    for b in old_t.occupied() {
        init_copy(key, new_t.key_at(b), old_t.key_at(b));
        init_copy(value, new_t.value_at(b), old_t.value_at(b));
    }
    wr64(new_storage + COUNT, old_t.count() as u64);
    crate::heap::swift_bridgeObjectRelease(old as *mut c_void);
    unsafe { *dest = new_storage };
    new_t
}

/// `_NativeDictionary.ensureUnique(isUnique:capacity:) -> Bool`:
/// `f.self_` = `&mut storage`, `arg(0)` = `isUnique`, `arg(1)` = `capacity`, `arg(2)` = meta.
/// Returns `true` iff the storage was resized (old capacity < requested capacity).
extern "C" fn body_ndict_ensure_unique(f: &mut SwiftFrame) {
    let (is_unique, needed, meta) = ((f.arg(0) & 1) != 0, f.arg(1) as usize, f.arg(2));
    let (key, value, hashable) = dict_meta_args(meta);
    let dest = f.self_ as *mut u64;
    let old = unsafe { *dest };
    let old_cap = if is_empty_dict(old) { 0 } else { rd64(old + CAPACITY) as usize };
    let grew = old_cap < needed;
    if grew {
        let _ = ensure_unique_dict(dest, key, value, hashable, needed);
    } else if !is_unique && !is_empty_dict(old) {
        let _ = copy_dict_preserving_buckets(dest, key, value, hashable);
    }
    f.ret1(u64::from(grew));
}
crate::swift_entry!(obuntu_aot_ndict_ensure_unique, body_ndict_ensure_unique);

/// `_NativeDictionary.mutatingFind(_:isUnique:) -> (bucket: Bucket, found: Bool)`:
/// `f.self_` = `&mut storage`, `arg(0)` = `&key`, `arg(1)` = `isUnique`, `arg(2)` = meta.
extern "C" fn body_ndict_mutating_find(f: &mut SwiftFrame) {
    let (key_ptr, is_unique, meta) = (f.arg(0), (f.arg(1) & 1) != 0, f.arg(2));
    let (key, value, hashable) = dict_meta_args(meta);
    let dest = f.self_ as *mut u64;
    let old = unsafe { *dest };
    let (cur_count, cur_cap, bucket, found) = if is_empty_dict(old) {
        (0usize, 0usize, 0u64, false)
    } else {
        let t = Table::at(old, key, value, hashable);
        let (b, fnd) = t.probe(key_ptr);
        (t.count(), rd64(old + CAPACITY) as usize, b, fnd)
    };
    let needed = cur_count + usize::from(!found);
    if is_unique && cur_cap >= needed && !is_empty_dict(old) {
        f.ret2(bucket, u64::from(found));
        return;
    }
    let table = if cur_cap < needed || is_empty_dict(old) {
        ensure_unique_dict(dest, key, value, hashable, needed.max(1))
    } else {
        copy_dict_preserving_buckets(dest, key, value, hashable)
    };
    let (b, fnd) = table.probe(key_ptr);
    f.ret2(b, u64::from(fnd));
}
crate::swift_entry!(obuntu_aot_ndict_mutating_find, body_ndict_mutating_find);

/// `_NativeDictionary.uncheckedRemove(at:isUnique:) -> (key: K, value: V)`:
/// `f.self_` = `&mut storage`, `arg(0)` = `out_key`, `arg(1)` = `out_val`,
/// `arg(2)` = `bucket`, `arg(3)` = `isUnique`, `arg(4)` = meta.
extern "C" fn body_ndict_unchecked_remove(f: &mut SwiftFrame) {
    let (out_key, out_val, bucket, is_unique, meta) =
        (f.arg(0), f.arg(1), f.arg(2), (f.arg(3) & 1) != 0, f.arg(4));
    let (key, value, hashable) = dict_meta_args(meta);
    let dest = f.self_ as *mut u64;
    let table = if is_unique {
        Table::at(unsafe { *dest }, key, value, hashable)
    } else {
        copy_dict_preserving_buckets(dest, key, value, hashable)
    };
    init_take(key, out_key, table.key_at(bucket));
    init_take(value, out_val, table.value_at(bucket));
    table.delete_bucket(bucket);
}
crate::swift_entry!(obuntu_aot_ndict_unchecked_remove, body_ndict_unchecked_remove);

/// `_NativeDictionary._insert(at:key:value:)`:
/// `arg(0)` = `bucket`, `arg(1)` = `&key` (+1), `arg(2)` = `&val` (+1),
/// `arg(3)` = `storage`, `arg(4)` = `K`, `arg(5)` = `V`.
extern "C" fn body_ndict_insert_at(f: &mut SwiftFrame) {
    let (bucket, key_ptr, val_ptr, storage, key_meta, val_meta) =
        (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4), f.arg(5));
    let word_addr = storage + 0x40 + (bucket >> 6) * 8;
    wr64(word_addr, rd64(word_addr) | (1u64 << (bucket & 63)));
    let dst_k = rd64(storage + KEYS) + bucket * stride_of(key_meta) as u64;
    let dst_v = rd64(storage + VALUES) + bucket * stride_of(val_meta) as u64;
    init_take(key_meta, dst_k, key_ptr);
    init_take(val_meta, dst_v, val_ptr);
    wr64(storage + COUNT, rd64(storage + COUNT) + 1);
}
crate::swift_entry!(obuntu_aot_ndict_insert_at, body_ndict_insert_at);

/// `_NativeSet._unsafeInsertNew(_:at:)`:
/// `arg(0)` = `&elem` (+1), `arg(1)` = `bucket`, `arg(2)` = `storage`, `arg(3)` = `E`.
extern "C" fn body_nset_unsafe_insert_at(f: &mut SwiftFrame) {
    let (elem_ptr, bucket, storage, elem_meta) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let word_addr = storage + 0x38 + (bucket >> 6) * 8;
    wr64(word_addr, rd64(word_addr) | (1u64 << (bucket & 63)));
    let dst_e = rd64(storage + KEYS) + bucket * stride_of(elem_meta) as u64;
    init_take(elem_meta, dst_e, elem_ptr);
    wr64(storage + COUNT, rd64(storage + COUNT) + 1);
}
crate::swift_entry!(obuntu_aot_nset_unsafe_insert_at, body_nset_unsafe_insert_at);

// --- __CocoaDictionary & __CocoaSet Objective-C bridges ---

struct CocoaDictIter {
    entries: Mutex<(Vec<(u64, u64)>, usize)>,
}
impl Drop for CocoaDictIter {
    fn drop(&mut self) {
        let (entries, idx) = self.entries.get_mut().unwrap();
        for &(k, v) in &entries[*idx..] {
            if k != 0 {
                objc_release(k as *mut c_void);
            }
            if v != 0 {
                objc_release(v as *mut c_void);
            }
        }
    }
}
fn cocoa_dict_iter_class() -> &'static BoxClass<CocoaDictIter> {
    static C: OnceLock<BoxClass<CocoaDictIter>> = OnceLock::new();
    C.get_or_init(|| BoxClass::new("__CocoaDictionary.Iterator"))
}

struct CocoaSetIter {
    items: Mutex<(Vec<u64>, usize)>,
}
impl Drop for CocoaSetIter {
    fn drop(&mut self) {
        let (items, idx) = self.items.get_mut().unwrap();
        for &e in &items[*idx..] {
            if e != 0 {
                objc_release(e as *mut c_void);
            }
        }
    }
}
fn cocoa_set_iter_class() -> &'static BoxClass<CocoaSetIter> {
    static C: OnceLock<BoxClass<CocoaSetIter>> = OnceLock::new();
    C.get_or_init(|| BoxClass::new("__CocoaSet.Iterator"))
}

fn nsarray_elements(arr: *mut c_void) -> Vec<u64> {
    if arr.is_null() {
        return Vec::new();
    }
    let count = objc_msgSend(arr, sel(b"count\0"), 0, 0, 0, 0) as usize;
    let sel_at = sel(b"objectAtIndex:\0");
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        out.push(objc_msgSend(arr, sel_at, i, 0, 0, 0) as u64);
    }
    out
}

/// `__CocoaDictionary.count`: `arg(0)` = `NSDictionary*`.
extern "C" fn body_cocoa_dict_count(f: &mut SwiftFrame) {
    let dict = f.arg(0) as *mut c_void;
    let n = if dict.is_null() { 0 } else { objc_msgSend(dict, sel(b"count\0"), 0, 0, 0, 0) as u64 };
    f.ret1(n);
}
crate::swift_entry!(obuntu_aot_cocoa_dict_count, body_cocoa_dict_count);

/// `__CocoaDictionary.lookup(_:) -> AnyObject?`: `arg(0)` = `key`, `arg(1)` = `NSDictionary*`.
extern "C" fn body_cocoa_dict_lookup(f: &mut SwiftFrame) {
    let (key, dict) = (f.arg(0) as usize, f.arg(1) as *mut c_void);
    if dict.is_null() || key == 0 {
        f.ret1(0);
        return;
    }
    let val = objc_msgSend(dict, sel(b"objectForKey:\0"), key, 0, 0, 0) as *mut c_void;
    if !val.is_null() {
        objc_retain(val);
    }
    f.ret1(val as u64);
}
crate::swift_entry!(obuntu_aot_cocoa_dict_lookup, body_cocoa_dict_lookup);

/// `__CocoaDictionary.makeIterator() -> __CocoaDictionary.Iterator`: `arg(0)` = `NSDictionary*`.
extern "C" fn body_cocoa_dict_make_iter(f: &mut SwiftFrame) {
    let dict = f.arg(0) as *mut c_void;
    let mut entries = Vec::new();
    if !dict.is_null() {
        let keys_arr = objc_msgSend(dict, sel(b"allKeys\0"), 0, 0, 0, 0) as *mut c_void;
        let sel_get = sel(b"objectForKey:\0");
        for k in nsarray_elements(keys_arr) {
            let v = objc_msgSend(dict, sel_get, k as usize, 0, 0, 0) as u64;
            if k != 0 {
                objc_retain(k as *mut c_void);
            }
            if v != 0 {
                objc_retain(v as *mut c_void);
            }
            entries.push((k, v));
        }
    }
    let obj = cocoa_dict_iter_class().make(CocoaDictIter {
        entries: Mutex::new((entries, 0)),
    });
    f.ret1(obj);
}
crate::swift_entry!(obuntu_aot_cocoa_dict_make_iter, body_cocoa_dict_make_iter);

/// `__CocoaDictionary.Iterator.next() -> (key: AnyObject, value: AnyObject)?`: `f.self_` = iter.
extern "C" fn body_cocoa_dict_iter_next(f: &mut SwiftFrame) {
    let Some(iter) = cocoa_dict_iter_class().get(f.self_) else {
        f.ret2(0, 0);
        return;
    };
    let mut guard = iter.entries.lock().unwrap();
    let idx = guard.1;
    if idx >= guard.0.len() {
        f.ret2(0, 0);
        return;
    }
    let (k, v) = guard.0[idx];
    guard.1 = idx + 1;
    f.ret2(k, v);
}
crate::swift_entry!(obuntu_aot_cocoa_dict_iter_next, body_cocoa_dict_iter_next);

/// `__CocoaSet.count`: `arg(0)` = `NSSet*`.
extern "C" fn body_cocoa_set_count(f: &mut SwiftFrame) {
    let set = f.arg(0) as *mut c_void;
    let n = if set.is_null() { 0 } else { objc_msgSend(set, sel(b"count\0"), 0, 0, 0, 0) as u64 };
    f.ret1(n);
}
crate::swift_entry!(obuntu_aot_cocoa_set_count, body_cocoa_set_count);

/// `__CocoaSet.contains(_:) -> Bool`: `arg(0)` = `element`, `arg(1)` = `NSSet*`.
extern "C" fn body_cocoa_set_contains(f: &mut SwiftFrame) {
    let (elem, set) = (f.arg(0) as usize, f.arg(1) as *mut c_void);
    let yes = !set.is_null() && elem != 0 && !objc_msgSend(set, sel(b"containsObject:\0"), elem, 0, 0, 0).is_null();
    f.ret1(u64::from(yes));
}
crate::swift_entry!(obuntu_aot_cocoa_set_contains, body_cocoa_set_contains);

/// `__CocoaSet.member(for:) -> AnyObject?`: `arg(0)` = `element`, `arg(1)` = `NSSet*`.
extern "C" fn body_cocoa_set_member(f: &mut SwiftFrame) {
    let (elem, set) = (f.arg(0) as usize, f.arg(1) as *mut c_void);
    if set.is_null() || elem == 0 {
        f.ret1(0);
        return;
    }
    let m = objc_msgSend(set, sel(b"member:\0"), elem, 0, 0, 0) as *mut c_void;
    if !m.is_null() {
        objc_retain(m);
    }
    f.ret1(m as u64);
}
crate::swift_entry!(obuntu_aot_cocoa_set_member, body_cocoa_set_member);

/// `__CocoaSet.isEqual(to:) -> Bool`: `arg(0)` = `other`, `arg(1)` = `NSSet*`.
extern "C" fn body_cocoa_set_is_equal(f: &mut SwiftFrame) {
    let (other, set) = (f.arg(0) as usize, f.arg(1) as *mut c_void);
    let eq = if set as usize == other {
        true
    } else if set.is_null() || other == 0 {
        false
    } else {
        !objc_msgSend(set, sel(b"isEqualToSet:\0"), other, 0, 0, 0).is_null()
    };
    f.ret1(u64::from(eq));
}
crate::swift_entry!(obuntu_aot_cocoa_set_is_equal, body_cocoa_set_is_equal);

/// `__CocoaSet.makeIterator() -> __CocoaSet.Iterator`: `arg(0)` = `NSSet*`.
extern "C" fn body_cocoa_set_make_iter(f: &mut SwiftFrame) {
    let set = f.arg(0) as *mut c_void;
    let mut items = Vec::new();
    if !set.is_null() {
        let arr = objc_msgSend(set, sel(b"allObjects\0"), 0, 0, 0, 0) as *mut c_void;
        for e in nsarray_elements(arr) {
            if e != 0 {
                objc_retain(e as *mut c_void);
            }
            items.push(e);
        }
    }
    let obj = cocoa_set_iter_class().make(CocoaSetIter {
        items: Mutex::new((items, 0)),
    });
    f.ret1(obj);
}
crate::swift_entry!(obuntu_aot_cocoa_set_make_iter, body_cocoa_set_make_iter);

/// `__CocoaSet.Iterator.next() -> AnyObject?`: `f.self_` = iter.
extern "C" fn body_cocoa_set_iter_next(f: &mut SwiftFrame) {
    let Some(iter) = cocoa_set_iter_class().get(f.self_) else {
        f.ret1(0);
        return;
    };
    let mut guard = iter.items.lock().unwrap();
    let idx = guard.1;
    if idx >= guard.0.len() {
        f.ret1(0);
        return;
    }
    let e = guard.0[idx];
    guard.1 = idx + 1;
    f.ret1(e);
}
crate::swift_entry!(obuntu_aot_cocoa_set_iter_next, body_cocoa_set_iter_next);

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    use crate::swift_entry_addr as addr;
    syms.extend([
        // _HashTable
        ("_$ss10_HashTableV11startBucketAB0D0Vvg", addr!(obuntu_aot_ht_start_bucket)),
        ("_$ss10_HashTableV8nextHole9atOrAfterAB6BucketVAF_tF", addr!(obuntu_aot_ht_next_hole)),
        ("_$ss10_HashTableV12previousHole6beforeAB6BucketVAF_tF", addr!(obuntu_aot_ht_prev_hole)),
        // _NativeDictionary
        ("_$ss17_NativeDictionaryV12makeIteratorAB0D0Vyxq__GyF", addr!(obuntu_aot_ndict_make_iter)),
        ("_$ss17_NativeDictionaryV12ensureUnique02isD08capacityS2b_SitF", addr!(obuntu_aot_ndict_ensure_unique)),
        ("_$ss17_NativeDictionaryV12mutatingFind_8isUniques10_HashTableV6BucketV6bucket_Sb5foundtx_SbtF", addr!(obuntu_aot_ndict_mutating_find)),
        ("_$ss17_NativeDictionaryV15uncheckedRemove2at8isUniquex3key_q_5valuets10_HashTableV6BucketV_SbtF", addr!(obuntu_aot_ndict_unchecked_remove)),
        ("_$ss17_NativeDictionaryV7_insert2at3key5valueys10_HashTableV6BucketV_xnq_ntF", addr!(obuntu_aot_ndict_insert_at)),
        // _NativeSet
        ("_$ss10_NativeSetV16_unsafeInsertNew_2atyxn_s10_HashTableV6BucketVtF", addr!(obuntu_aot_nset_unsafe_insert_at)),
        // Dictionary.Iterator & Set.Iterator
        ("_$sSD8IteratorV7_nativeAByxq__Gs17_NativeDictionaryVAAVyxq__Gn_tcfC", addr!(obuntu_aot_iter_init_native)),
        ("_$sSD8IteratorV6_cocoaAByxq__Gs17__CocoaDictionaryVAACn_tcfC", addr!(obuntu_aot_iter_init_cocoa)),
        ("_$sSh8IteratorV7_nativeAByx_Gs10_NativeSetVAAVyx_Gn_tcfC", addr!(obuntu_aot_iter_init_native)),
        ("_$sSh8IteratorV6_cocoaAByx_Gs10__CocoaSetVAACn_tcfC", addr!(obuntu_aot_iter_init_cocoa)),
        // __CocoaDictionary
        ("_$ss17__CocoaDictionaryV5countSivg", addr!(obuntu_aot_cocoa_dict_count)),
        ("_$ss17__CocoaDictionaryV6lookupyyXlSgyXlF", addr!(obuntu_aot_cocoa_dict_lookup)),
        ("_$ss17__CocoaDictionaryV12makeIteratorAB0D0CyF", addr!(obuntu_aot_cocoa_dict_make_iter)),
        ("_$ss17__CocoaDictionaryV8IteratorC4nextyXl3key_yXl5valuetSgyF", addr!(obuntu_aot_cocoa_dict_iter_next)),
        // __CocoaSet
        ("_$ss10__CocoaSetV5countSivg", addr!(obuntu_aot_cocoa_set_count)),
        ("_$ss10__CocoaSetV8containsySbyXlF", addr!(obuntu_aot_cocoa_set_contains)),
        ("_$ss10__CocoaSetV6member3foryXlSgyXl_tF", addr!(obuntu_aot_cocoa_set_member)),
        ("_$ss10__CocoaSetV7isEqual2toSbAB_tF", addr!(obuntu_aot_cocoa_set_is_equal)),
        ("_$ss10__CocoaSetV12makeIteratorAB0D0CyF", addr!(obuntu_aot_cocoa_set_make_iter)),
        ("_$ss10__CocoaSetV8IteratorC4nextyXlSgyF", addr!(obuntu_aot_cocoa_set_iter_next)),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combine::tests::symbols;
    use crate::hash_table::hashable;

    #[test]
    fn hash_table_bitmap_and_native_dict_iter_and_mutators_work() {
        let syms = symbols();
        let int_ty = known_type("Si");
        let h_int = hashable(int_ty);
        let dict_meta = crate::stdlib::ma_dict(0, int_ty as *const c_void, int_ty as *const c_void, h_int as usize).value as u64;

        // 1. _HashTable bitmap helpers
        let words: [u64; 1] = [0b101100]; // occupied: 2, 3, 5; holes: 0, 1, 4, 6, 7
        assert_eq!(call(syms["_$ss10_HashTableV11startBucketAB0D0Vvg"] as u64, 0, 0, &[words.as_ptr() as u64, 7]).ints[0], 2);
        assert_eq!(call(syms["_$ss10_HashTableV8nextHole9atOrAfterAB6BucketVAF_tF"] as u64, 0, 0, &[2, words.as_ptr() as u64, 7]).ints[0], 4);
        assert_eq!(call(syms["_$ss10_HashTableV12previousHole6beforeAB6BucketVAF_tF"] as u64, 0, 0, &[4, words.as_ptr() as u64, 7]).ints[0], 1);

        // 2. _NativeDictionary mutatingFind + _insert + makeIterator + Iterator._native + uncheckedRemove
        let mut storage = crate::stdlib::empty_dictionary_singleton_ptr() as u64;
        let mut k1: i64 = 42;
        let mut v1: i64 = 100;
        let r = call(
            syms["_$ss17_NativeDictionaryV12mutatingFind_8isUniques10_HashTableV6BucketV6bucket_Sb5foundtx_SbtF"] as u64,
            &mut storage as *mut u64 as u64,
            0,
            &[&k1 as *const i64 as u64, 1, dict_meta],
        );
        assert_eq!(r.ints[1], 0); // not found
        let b1 = r.ints[0];
        call(
            syms["_$ss17_NativeDictionaryV7_insert2at3key5valueys10_HashTableV6BucketV_xnq_ntF"] as u64,
            0,
            0,
            &[b1, &mut k1 as *mut i64 as u64, &mut v1 as *mut i64 as u64, storage, int_ty, int_ty],
        );
        assert_eq!(rd64(storage + COUNT), 1);

        // _NativeDictionary._keys and ._values read value-type self from arg(0), ignoring decoy self_
        let decoy = dict_meta;
        assert_eq!(
            call(syms["_$ss17_NativeDictionaryV5_keysSpyxGvg"] as u64, decoy, 0, &[storage]).ints[0],
            rd64(storage + KEYS)
        );
        assert_eq!(
            call(syms["_$ss17_NativeDictionaryV7_valuesSpyq_Gvg"] as u64, decoy, 0, &[storage]).ints[0],
            rd64(storage + VALUES)
        );

        // makeIterator + Dictionary.Iterator._native
        let mut raw_iter = [0u64; 5];
        call(
            syms["_$ss17_NativeDictionaryV12makeIteratorAB0D0Vyxq__GyF"] as u64,
            0,
            raw_iter.as_mut_ptr() as u64,
            &[storage],
        );
        assert_eq!(raw_iter[0], storage);
        assert_eq!(raw_iter[1], storage + 0x40);
        assert_ne!(raw_iter[4], 0); // bucket b1 bit is set

        let mut wrapped_iter = [0u64; 5];
        call(
            syms["_$sSD8IteratorV7_nativeAByxq__Gs17_NativeDictionaryVAAVyxq__Gn_tcfC"] as u64,
            0,
            wrapped_iter.as_mut_ptr() as u64,
            &[raw_iter.as_ptr() as u64],
        );
        assert_eq!(wrapped_iter, raw_iter);

        // uncheckedRemove returns (42, 100) and decrements count to 0
        let (mut out_k, mut out_v) = (0i64, 0i64);
        call(
            syms["_$ss17_NativeDictionaryV15uncheckedRemove2at8isUniquex3key_q_5valuets10_HashTableV6BucketV_SbtF"] as u64,
            &mut storage as *mut u64 as u64,
            0,
            &[&mut out_k as *mut i64 as u64, &mut out_v as *mut i64 as u64, b1, 1, dict_meta],
        );
        assert_eq!((out_k, out_v), (42, 100));
        assert_eq!(rd64(storage + COUNT), 0);
        release(storage);

        // 3. __CocoaDictionary bridge + Dictionary.Iterator._cocoa
        obuntu_abi_foundation::init_foundation_classes();
        let fk = obuntu_abi_foundation::strings::nsstring_from_str("hello");
        let fv = obuntu_abi_foundation::strings::nsstring_from_str("world");
        let nsdict = obuntu_abi_foundation::collections::nsdict_from_pairs(vec![(fk, fv)]);
        assert_eq!(call(syms["_$ss17__CocoaDictionaryV5countSivg"] as u64, 0, 0, &[nsdict as u64]).ints[0], 1);
        let got = call(syms["_$ss17__CocoaDictionaryV6lookupyyXlSgyXlF"] as u64, 0, 0, &[fk as u64, nsdict as u64]).ints[0];
        assert_eq!(got, fv as u64);
        objc_release(got as *mut c_void);

        let citer = call(syms["_$ss17__CocoaDictionaryV12makeIteratorAB0D0CyF"] as u64, 0, 0, &[nsdict as u64]).ints[0];
        assert_ne!(citer, 0);
        let mut dict_cocoa_iter = [0u64; 5];
        call(
            syms["_$sSD8IteratorV6_cocoaAByxq__Gs17__CocoaDictionaryVAACn_tcfC"] as u64,
            0,
            dict_cocoa_iter.as_mut_ptr() as u64,
            &[citer],
        );
        assert_eq!(dict_cocoa_iter[0], citer | COCOA_ITER_TAG);
        let next1 = call(syms["_$ss17__CocoaDictionaryV8IteratorC4nextyXl3key_yXl5valuetSgyF"] as u64, citer, 0, &[]);
        assert_eq!((next1.ints[0], next1.ints[1]), (fk as u64, fv as u64));
        objc_release(next1.ints[0] as *mut c_void);
        objc_release(next1.ints[1] as *mut c_void);
        let next2 = call(syms["_$ss17__CocoaDictionaryV8IteratorC4nextyXl3key_yXl5valuetSgyF"] as u64, citer, 0, &[]);
        assert_eq!((next2.ints[0], next2.ints[1]), (0, 0));
        release(citer);
        objc_release(nsdict);
    }
}
