//! Standard library `Array`, `ContiguousArray`, and `ArraySlice` methods.
//!
//! `Array<Element>` and `ContiguousArray<Element>` share the native `_ContiguousArrayStorage`
//! layout (16B heap header, `count` at `+0x10`, `capacity << 1` at `+0x18`, elements at
//! `(32 + align_mask) & !align_mask`). `Array` may also hold a bridged Objective-C `NSArray`.

use crate::combine::core::Val;
use crate::heap::{swift_allocObject, swift_bridgeObjectRelease, swift_bridgeObjectRetain, swift_isUniquelyReferenced_nonNull_native, SwiftHeapObject};
use crate::metadata::{
    alloc_nominal_descriptor, intern_mangled_type, swift_getAssociatedTypeWitness,
    swift_getGenericMetadata, KIND_STRUCT, MetadataResponse,
};
use crate::rt::*;
use crate::stdlib::{empty_array_storage_ptr, ma_array};
use crate::stdlib_collections::{requirement, slot};
use crate::swiftcc::SwiftFrame;
use obuntu_abi_objc::runtime::{is_objc_instance, objc_msgSend};
use obuntu_abi_objc::selector::sel_registerName;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::sync::OnceLock;

const BRIDGE_OBJC_MASK: u64 = 0xC000_0000_0000_0000;

fn sel(name: &[u8]) -> *const c_char {
    sel_registerName(name.as_ptr() as *const c_char)
}

fn untag(raw: u64) -> u64 {
    raw & !BRIDGE_OBJC_MASK
}

fn is_cocoa_array(raw: u64) -> bool {
    if raw < 0x1000 || raw == empty_array_storage_ptr() as u64 {
        return false;
    }
    let ptr = untag(raw);
    (raw & BRIDGE_OBJC_MASK) != 0 || (ptr >= 0x1000 && is_objc_instance(ptr as *const c_void))
}

pub(crate) fn elem_offset(elem_ty: u64) -> u64 {
    let am = align_mask_of(elem_ty) as u64;
    (32 + am) & !am
}

pub(crate) fn alloc_native_array(elem_ty: u64, count: usize, capacity: usize) -> u64 {
    let cap = capacity.max(count);
    if cap == 0 {
        return empty_array_storage_ptr() as u64;
    }
    let off = elem_offset(elem_ty) as usize;
    let stride = stride_of(elem_ty).max(1);
    let total = off + cap * stride;
    let align_mask = align_mask_of(elem_ty).max(15);
    let isa = crate::collections::ma_contiguous_array_storage(0, elem_ty as *const c_void).value;
    let obj = swift_allocObject(isa, total, align_mask) as u64;
    if obj == 0 {
        return empty_array_storage_ptr() as u64;
    }
    wr64(obj + 0x10, count as u64);
    wr64(obj + 0x18, (cap as u64) << 1);
    obj
}

fn array_count_of(raw: u64) -> usize {
    if raw < 0x1000 || raw == empty_array_storage_ptr() as u64 {
        return 0;
    }
    if is_cocoa_array(raw) {
        let ptr = untag(raw) as *mut c_void;
        return objc_msgSend(ptr, sel(b"count\0"), 0, 0, 0, 0) as usize;
    }
    rd64(raw + 0x10) as usize
}

/// Ensures `*slot` holds a uniquely referenced native `_ContiguousArrayStorage` with at least
/// `min_cap` capacity, copying elements if shared, bridged from Cocoa, or too small.
fn ensure_unique_array(slot: *mut u64, elem_ty: u64, min_cap: usize) -> u64 {
    let old = unsafe { *slot };
    let empty = empty_array_storage_ptr() as u64;
    let cocoa = is_cocoa_array(old);
    if !cocoa && old >= 0x1000 && old != empty {
        let count = rd64(old + 0x10) as usize;
        let cap = (rd64(old + 0x18) >> 1) as usize;
        let unique = swift_isUniquelyReferenced_nonNull_native(old as *const SwiftHeapObject);
        if unique && cap >= min_cap {
            return old;
        }
        let target_cap = min_cap.max(count).max(cap.saturating_mul(2)).max(1);
        let new_obj = alloc_native_array(elem_ty, count, target_cap);
        let off = elem_offset(elem_ty);
        let stride = stride_of(elem_ty) as u64;
        for i in 0..count as u64 {
            let src = old + off + i * stride;
            let dst = new_obj + off + i * stride;
            if unique {
                init_take(elem_ty, dst, src);
            } else {
                init_copy(elem_ty, dst, src);
            }
        }
        if unique {
            wr64(old + 0x10, 0);
        }
        swift_bridgeObjectRelease(old as *mut c_void);
        unsafe { *slot = new_obj };
        return new_obj;
    }
    let count = if cocoa { array_count_of(old) } else { 0 };
    let target_cap = min_cap.max(count);
    let new_obj = alloc_native_array(elem_ty, count, target_cap);
    if cocoa && count > 0 {
        let ptr = untag(old) as *mut c_void;
        let sel_at = sel(b"objectAtIndex:\0");
        let off = elem_offset(elem_ty);
        let stride = stride_of(elem_ty) as u64;
        for i in 0..count {
            let item = objc_msgSend(ptr, sel_at, i, 0, 0, 0) as u64;
            let dst = new_obj + off + i as u64 * stride;
            crate::from_objc::bridge(item, elem_ty, dst);
        }
    }
    if old >= 0x1000 && old != empty {
        swift_bridgeObjectRelease(old as *mut c_void);
    }
    unsafe { *slot = new_obj };
    new_obj
}

fn elem_from_array_meta(arr_meta: u64) -> u64 {
    if arr_meta < 0x1000 { 0 } else { rd64(arr_meta + 0x10) }
}

// --- Array & ContiguousArray entry points ---

/// `Array.count` / `Array.endIndex` / `ContiguousArray.count`: `arg(0)` = `storage`.
extern "C" fn body_array_count(f: &mut SwiftFrame) {
    f.ret1(array_count_of(f.arg(0)) as u64);
}
crate::swift_entry!(obuntu_aot_arrext_count, body_array_count);

/// `Array.subscript(Int).getter` & `ContiguousArray.subscript(Int).getter`:
/// `f.indirect` = `&out`, `arg(0)` = `index`, `arg(1)` = `storage`, `arg(2)` = `Element`.
extern "C" fn body_array_subscript_get(f: &mut SwiftFrame) {
    let (idx, storage, elem_ty) = (f.arg(0) as usize, f.arg(1), f.arg(2));
    if is_cocoa_array(storage) {
        let ptr = untag(storage) as *mut c_void;
        let item = objc_msgSend(ptr, sel(b"objectAtIndex:\0"), idx, 0, 0, 0) as u64;
        crate::from_objc::bridge(item, elem_ty, f.indirect);
        return;
    }
    let off = elem_offset(elem_ty);
    let stride = stride_of(elem_ty) as u64;
    let src = storage + off + idx as u64 * stride;
    init_copy(elem_ty, f.indirect, src);
}
crate::swift_entry!(obuntu_aot_arrext_subscript_get, body_array_subscript_get);

/// `Array._makeMutableAndUnique()` & `ContiguousArray._makeMutableAndUnique()`:
/// `f.self_` = `&mut storage`, `arg(0)` = `Array<Element>` metadata.
extern "C" fn body_array_make_unique(f: &mut SwiftFrame) {
    let slot = f.self_ as *mut u64;
    let elem_ty = elem_from_array_meta(f.arg(0));
    let count = array_count_of(unsafe { *slot });
    if count > 0 || is_cocoa_array(unsafe { *slot }) {
        let _ = ensure_unique_array(slot, elem_ty, count);
    }
}
crate::swift_entry!(obuntu_aot_arrext_make_unique_gen, body_array_make_unique);

/// `Array.remove(at:)` & `ContiguousArray.remove(at:)`:
/// `f.self_` = `&mut storage`, `f.indirect` = `&out`, `arg(0)` = `index`, `arg(1)` = `Array<Element>` meta.
extern "C" fn body_array_remove_at(f: &mut SwiftFrame) {
    let (idx, arr_meta) = (f.arg(0) as usize, f.arg(1));
    let slot = f.self_ as *mut u64;
    let elem_ty = elem_from_array_meta(arr_meta);
    let count = array_count_of(unsafe { *slot });
    let storage = ensure_unique_array(slot, elem_ty, count);
    let off = elem_offset(elem_ty);
    let stride = stride_of(elem_ty) as u64;
    init_take(elem_ty, f.indirect, storage + off + idx as u64 * stride);
    for i in (idx + 1)..count {
        let dst = storage + off + (i - 1) as u64 * stride;
        let src = storage + off + i as u64 * stride;
        init_take(elem_ty, dst, src);
    }
    wr64(storage + 0x10, (count - 1) as u64);
}
crate::swift_entry!(obuntu_aot_arrext_remove_at, body_array_remove_at);

/// `Array.removeAll(keepingCapacity:)` & `ContiguousArray.removeAll(keepingCapacity:)`:
/// `f.self_` = `&mut storage`, `arg(0)` = `keepingCapacity`, `arg(1)` = `Array<Element>` meta.
extern "C" fn body_array_remove_all(f: &mut SwiftFrame) {
    let (keep_cap, arr_meta) = ((f.arg(0) & 1) != 0, f.arg(1));
    let slot = f.self_ as *mut u64;
    let elem_ty = elem_from_array_meta(arr_meta);
    let old = unsafe { *slot };
    let empty = empty_array_storage_ptr() as u64;
    if old < 0x1000 || old == empty {
        return;
    }
    if keep_cap && !is_cocoa_array(old) && swift_isUniquelyReferenced_nonNull_native(old as *const SwiftHeapObject) {
        let count = rd64(old + 0x10) as usize;
        let off = elem_offset(elem_ty);
        let stride = stride_of(elem_ty) as u64;
        for i in 0..count as u64 {
            destroy(elem_ty, old + off + i * stride);
        }
        wr64(old + 0x10, 0);
        return;
    }
    swift_bridgeObjectRelease(old as *mut c_void);
    unsafe { *slot = empty };
}
crate::swift_entry!(obuntu_aot_arrext_remove_all, body_array_remove_all);

/// `ContiguousArray.insert(_:at:)` & `Array.insert(_:at:)`:
/// `f.self_` = `&mut storage`, `arg(0)` = `&newElem` (+1), `arg(1)` = `index`, `arg(2)` = `Array<Element>` meta.
extern "C" fn body_array_insert_at(f: &mut SwiftFrame) {
    let (new_elem, idx, arr_meta) = (f.arg(0), f.arg(1) as usize, f.arg(2));
    let slot = f.self_ as *mut u64;
    let elem_ty = elem_from_array_meta(arr_meta);
    let count = array_count_of(unsafe { *slot });
    let idx = idx.min(count);
    let storage = ensure_unique_array(slot, elem_ty, count + 1);
    let off = elem_offset(elem_ty);
    let stride = stride_of(elem_ty) as u64;
    for i in (idx..count).rev() {
        let dst = storage + off + (i + 1) as u64 * stride;
        let src = storage + off + i as u64 * stride;
        init_take(elem_ty, dst, src);
    }
    init_take(elem_ty, storage + off + idx as u64 * stride, new_elem);
    wr64(storage + 0x10, (count + 1) as u64);
}
crate::swift_entry!(obuntu_aot_arrext_insert_at, body_array_insert_at);

/// `Array.replaceSubrange(_:with:)`:
/// `f.self_` = `&mut storage`, `arg(0)` = `lo`, `arg(1)` = `hi`, `arg(2)` = `&newElements` (+1),
/// `arg(3)` = `Array<Element>` meta, `arg(4)` = `C` meta, `arg(5)` = `C: Collection` wt.
extern "C" fn body_array_replace_subrange(f: &mut SwiftFrame) {
    let (lo, hi, col_ptr, arr_meta, col_ty, col_wt) =
        (f.arg(0) as usize, f.arg(1) as usize, f.arg(2), f.arg(3), f.arg(4), f.arg(5));
    let elem_ty = elem_from_array_meta(arr_meta);
    let seq_wt = rd64(col_wt + 8 * slot("_$sSlSTTb") as u64);
    let new_items = collect_sequence(col_ptr, col_ty, seq_wt, elem_ty);
    destroy(col_ty, col_ptr);

    let slot_ptr = f.self_ as *mut u64;
    let old_count = array_count_of(unsafe { *slot_ptr });
    let lo = lo.min(old_count);
    let hi = hi.clamp(lo, old_count);
    let new_count = old_count - (hi - lo) + new_items.len();
    let storage = ensure_unique_array(slot_ptr, elem_ty, new_count);
    let off = elem_offset(elem_ty);
    let stride = stride_of(elem_ty) as u64;

    // Destroy replaced range.
    for i in lo..hi {
        destroy(elem_ty, storage + off + i as u64 * stride);
    }
    // Shift tail [hi..old_count) to [lo + new_items.len()..new_count).
    let tail_len = old_count - hi;
    let new_tail = lo + new_items.len();
    if new_tail > hi {
        for k in (0..tail_len).rev() {
            init_take(
                elem_ty,
                storage + off + (new_tail + k) as u64 * stride,
                storage + off + (hi + k) as u64 * stride,
            );
        }
    } else if new_tail < hi {
        for k in 0..tail_len {
            init_take(
                elem_ty,
                storage + off + (new_tail + k) as u64 * stride,
                storage + off + (hi + k) as u64 * stride,
            );
        }
    }
    for (k, v) in new_items.into_iter().enumerate() {
        v.move_into(storage + off + (lo + k) as u64 * stride);
    }
    if storage != empty_array_storage_ptr() as u64 {
        wr64(storage + 0x10, new_count as u64);
    }
}
crate::swift_entry!(obuntu_aot_arrext_replace_subrange, body_array_replace_subrange);

/// `Array.+`: `arg(0)` = `lhs`, `arg(1)` = `rhs`, `arg(2)` = `Element` meta -> new storage (+1).
extern "C" fn body_array_concat(f: &mut SwiftFrame) {
    let (lhs, rhs, elem_ty) = (f.arg(0), f.arg(1), f.arg(2));
    let ln = array_count_of(lhs);
    let rn = array_count_of(rhs);
    let total = ln + rn;
    if total == 0 {
        f.ret1(empty_array_storage_ptr() as u64);
        return;
    }
    let out = alloc_native_array(elem_ty, total, total);
    let off = elem_offset(elem_ty);
    let stride = stride_of(elem_ty) as u64;
    let copy_from = |src_arr: u64, n: usize, dst_start: usize| {
        if is_cocoa_array(src_arr) {
            let ptr = untag(src_arr) as *mut c_void;
            let sel_at = sel(b"objectAtIndex:\0");
            for i in 0..n {
                let item = objc_msgSend(ptr, sel_at, i, 0, 0, 0) as u64;
                crate::from_objc::bridge(
                    item,
                    elem_ty,
                    out + off + (dst_start + i) as u64 * stride,
                );
            }
        } else {
            for i in 0..n {
                init_copy(
                    elem_ty,
                    out + off + (dst_start + i) as u64 * stride,
                    src_arr + off + i as u64 * stride,
                );
            }
        }
    };
    copy_from(lhs, ln, 0);
    copy_from(rhs, rn, ln);
    f.ret1(out);
}
crate::swift_entry!(obuntu_aot_arrext_concat, body_array_concat);

/// `Array.withUnsafeBytes` & `ContiguousArray.withUnsafeBytes`:
/// `f.indirect` = `&out`, `arg(0)` = `body_fn`, `arg(1)` = `body_ctx`, `arg(2)` = `storage`,
/// `arg(3)` = `Element`, `arg(4)` = `R`.
extern "C" fn body_array_with_unsafe_bytes(f: &mut SwiftFrame) {
    let (body_fn, body_ctx, storage, elem_ty) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let count = array_count_of(storage);
    let stride = stride_of(elem_ty) as u64;
    let (start, end) = if count == 0 {
        (0u64, 0u64)
    } else if !is_cocoa_array(storage) {
        let s = storage + elem_offset(elem_ty);
        (s, s + count as u64 * stride)
    } else {
        let mut tmp = storage;
        swift_bridgeObjectRetain(tmp as *mut c_void);
        let native = ensure_unique_array(&mut tmp, elem_ty, count);
        let s = native + elem_offset(elem_ty);
        let r = call(body_fn, body_ctx, f.indirect, &[s, s + count as u64 * stride]);
        f.error = r.error;
        swift_bridgeObjectRelease(native as *mut c_void);
        return;
    };
    let r = call(body_fn, body_ctx, f.indirect, &[start, end]);
    f.error = r.error;
}
crate::swift_entry!(obuntu_aot_arrext_with_unsafe_bytes, body_array_with_unsafe_bytes);

/// `Array.withUnsafeMutableBytes`:
/// `f.self_` = `&mut storage`, `f.indirect` = `&out`, `arg(0)` = `body_fn`, `arg(1)` = `body_ctx`,
/// `arg(2)` = `Array<Element>` meta, `arg(3)` = `R`.
extern "C" fn body_array_with_unsafe_mut_bytes(f: &mut SwiftFrame) {
    let (body_fn, body_ctx, arr_meta) = (f.arg(0), f.arg(1), f.arg(2));
    let slot = f.self_ as *mut u64;
    let elem_ty = elem_from_array_meta(arr_meta);
    let count = array_count_of(unsafe { *slot });
    let (start, end) = if count == 0 {
        (0u64, 0u64)
    } else {
        let native = ensure_unique_array(slot, elem_ty, count);
        let s = native + elem_offset(elem_ty);
        (s, s + count as u64 * stride_of(elem_ty) as u64)
    };
    let r = call(body_fn, body_ctx, f.indirect, &[start, end]);
    f.error = r.error;
}
crate::swift_entry!(obuntu_aot_arrext_with_unsafe_mut_bytes, body_array_with_unsafe_mut_bytes);

/// `ContiguousArray.withContiguousStorageIfAvailable` & `ArraySlice.withContiguousStorageIfAvailable`:
/// `f.indirect` = `&out (R?)`, `arg(0)` = `body_fn`, `arg(1)` = `body_ctx`, `arg(2)` = `storage`,
/// `arg(3)` = `Element`, `arg(4)` = `R`.
extern "C" fn body_contiguous_with_storage(f: &mut SwiftFrame) {
    let (body_fn, body_ctx, storage, elem_ty, r_ty) =
        (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4));
    let count = array_count_of(storage) as u64;
    let start = if count == 0 || is_cocoa_array(storage) {
        0u64
    } else {
        storage + elem_offset(elem_ty)
    };
    let r = call(body_fn, body_ctx, f.indirect, &[start, count]);
    f.error = r.error;
    if r.error == 0 {
        store_nil(r_ty, f.indirect, false);
    }
}
crate::swift_entry!(obuntu_aot_contiguous_with_storage, body_contiguous_with_storage);

/// `ContiguousArray.withContiguousMutableStorageIfAvailable`:
/// `f.self_` = `&mut storage`, `f.indirect` = `&out (R?)`, `arg(0)` = `body_fn`, `arg(1)` = `body_ctx`,
/// `arg(2)` = `ContiguousArray<Element>` meta, `arg(3)` = `R`.
extern "C" fn body_contiguous_with_mut_storage(f: &mut SwiftFrame) {
    let (body_fn, body_ctx, arr_meta, r_ty) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let slot = f.self_ as *mut u64;
    let elem_ty = elem_from_array_meta(arr_meta);
    let count = array_count_of(unsafe { *slot });
    let mut buf_pair = if count == 0 {
        [0u64, 0u64]
    } else {
        let native = ensure_unique_array(slot, elem_ty, count);
        [native + elem_offset(elem_ty), count as u64]
    };
    let r = call(body_fn, body_ctx, f.indirect, &[buf_pair.as_mut_ptr() as u64]);
    f.error = r.error;
    if r.error == 0 {
        store_nil(r_ty, f.indirect, false);
    }
}
crate::swift_entry!(obuntu_aot_contiguous_with_mut_storage, body_contiguous_with_mut_storage);

/// `ContiguousArray.init()` -> empty singleton.
extern "C" fn body_contiguous_init_empty(f: &mut SwiftFrame) {
    f.ret1(empty_array_storage_ptr() as u64);
}
crate::swift_entry!(obuntu_aot_contiguous_init_empty, body_contiguous_init_empty);

/// `ContiguousArray.init(arrayLiteral:)` -> returns owned `arg(0)`.
extern "C" fn body_contiguous_init_literal(f: &mut SwiftFrame) {
    f.ret1(f.arg(0));
}
crate::swift_entry!(obuntu_aot_contiguous_init_literal, body_contiguous_init_literal);

/// `ContiguousArray._copyToContiguousArray()` -> retains and returns `arg(0)`.
extern "C" fn body_contiguous_copy_self(f: &mut SwiftFrame) {
    let storage = f.arg(0);
    if storage >= 0x1000 && storage != empty_array_storage_ptr() as u64 {
        swift_bridgeObjectRetain(storage as *mut c_void);
    }
    f.ret1(storage);
}
crate::swift_entry!(obuntu_aot_contiguous_copy_self, body_contiguous_copy_self);

pub(crate) fn collect_sequence(seq_ptr: u64, seq_ty: u64, seq_wt: u64, elem_ty: u64) -> Vec<Val> {
    let base = requirement("_$s7ElementSTTl") - 8 * slot("_$s7ElementSTTl");
    let iter_ty = swift_getAssociatedTypeWitness(
        0,
        seq_wt as *const c_void,
        seq_ty as *const c_void,
        base as *const c_void,
        requirement("_$s8IteratorSTTl") as *const c_void,
    )
    .value as u64;
    let iter_wt = crate::metadata::swift_getAssociatedConformanceWitness(
        seq_wt as *const c_void,
        seq_ty as *const c_void,
        iter_ty as *const c_void,
        base as *const c_void,
        requirement("_$sST8IteratorST_StTn") as *const c_void,
    ) as u64;
    let make_iter = rd64(seq_wt + 8 * slot("_$sST12makeIterator0B0QzyFTq") as u64);
    let next_fn = rd64(iter_wt + 8 * slot("_$sSt4next7ElementQzSgyFTq") as u64);
    if make_iter < 0x1000 || next_fn < 0x1000 {
        return Vec::new();
    }
    let iter = Val::make(iter_ty, |out| {
        call(make_iter, seq_ptr, out, &[seq_ty, seq_wt]);
    });
    let mut items = Vec::new();
    let opt_elem = crate::metadata::make_optional_metadata(elem_ty as *const c_void) as u64;
    loop {
        let step = Val::make(opt_elem, |out| {
            call(next_fn, iter.p(), out, &[iter_ty, iter_wt]);
        });
        if is_nil(elem_ty, step.p()) {
            break;
        }
        items.push(Val::take(elem_ty, step.p()));
        std::mem::forget(step);
    }
    items
}

/// `Array.init<S: Sequence>(_ s: S)` & `ContiguousArray.init<S: Sequence>(_ s: S)`:
/// `arg(0)` = `&seq`, `arg(1)` = `Element`, `arg(2)` = `S`, `arg(3)` = `S: Sequence` wt.
extern "C" fn body_array_init_sequence(f: &mut SwiftFrame) {
    let (seq_ptr, elem_ty, seq_ty, seq_wt) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let items = collect_sequence(seq_ptr, seq_ty, seq_wt, elem_ty);
    if items.is_empty() {
        f.ret1(empty_array_storage_ptr() as u64);
        return;
    }
    let out = alloc_native_array(elem_ty, items.len(), items.len());
    let off = elem_offset(elem_ty);
    let stride = stride_of(elem_ty) as u64;
    for (i, v) in items.into_iter().enumerate() {
        v.move_into(out + off + i as u64 * stride);
    }
    f.ret1(out);
}
crate::swift_entry!(obuntu_aot_arrext_init_sequence, body_array_init_sequence);

// --- ContiguousArray & ArraySlice metadata descriptors ---

pub fn contiguous_array_desc() -> *const c_void {
    static D: OnceLock<usize> = OnceLock::new();
    *D.get_or_init(|| {
        let desc = alloc_nominal_descriptor(0x0000_0051, "ContiguousArray") as *const c_void;
        let _ = intern_mangled_type("s15ContiguousArrayV", KIND_STRUCT, 8, 8, desc);
        desc as usize
    }) as *const c_void
}

extern "C" fn ma_contiguous_array(req: usize, elem: *const c_void) -> MetadataResponse {
    if elem.is_null() {
        return ma_array(req, elem);
    }
    let args = [elem, std::ptr::null()];
    swift_getGenericMetadata(req, args.as_ptr(), contiguous_array_desc())
}

pub fn array_slice_desc() -> *const c_void {
    static D: OnceLock<usize> = OnceLock::new();
    *D.get_or_init(|| {
        let desc = alloc_nominal_descriptor(0x0000_0051, "ArraySlice") as *const c_void;
        let _ = intern_mangled_type("s10ArraySliceV", KIND_STRUCT, 32, 8, desc);
        desc as usize
    }) as *const c_void
}

extern "C" fn ma_array_slice(req: usize, elem: *const c_void) -> MetadataResponse {
    if elem.is_null() {
        return ma_array(req, elem);
    }
    let args = [elem, std::ptr::null()];
    swift_getGenericMetadata(req, args.as_ptr(), array_slice_desc())
}

extern "C" fn body_slice_start_index(f: &mut SwiftFrame) {
    f.ret1(f.arg(2));
}
crate::swift_entry!(obuntu_aot_slice_start_index, body_slice_start_index);

extern "C" fn body_slice_end_index(f: &mut SwiftFrame) {
    f.ret1(f.arg(3) >> 1);
}
crate::swift_entry!(obuntu_aot_slice_end_index, body_slice_end_index);

extern "C" fn body_slice_subscript_get(f: &mut SwiftFrame) {
    let idx = f.arg(0);
    let base = f.arg(2);
    let elem_ty = f.arg(5);
    let stride = stride_of(elem_ty) as u64;
    if base >= 0x1000 && f.indirect >= 0x1000 {
        init_copy(elem_ty, f.indirect, base + idx * stride);
    }
}
crate::swift_entry!(obuntu_aot_slice_subscript_get, body_slice_subscript_get);

extern "C" fn body_slice_copy_to_contiguous(f: &mut SwiftFrame) {
    let base = f.arg(1);
    let start = f.arg(2) as usize;
    let end = (f.arg(3) >> 1) as usize;
    let elem_ty = f.arg(4);
    let count = end.saturating_sub(start);
    if count == 0 || base < 0x1000 {
        f.ret1(empty_array_storage_ptr() as u64);
        return;
    }
    let out = alloc_native_array(elem_ty, count, count);
    let off = elem_offset(elem_ty);
    let stride = stride_of(elem_ty) as u64;
    for i in 0..count {
        init_copy(elem_ty, out + off + i as u64 * stride, base + (start + i) as u64 * stride);
    }
    f.ret1(out);
}
crate::swift_entry!(obuntu_aot_slice_copy_to_contiguous, body_slice_copy_to_contiguous);

extern "C" fn body_slice_with_storage(f: &mut SwiftFrame) {
    let closure_fn = f.arg(0);
    let closure_ctx = f.arg(1);
    let base = f.arg(3);
    let start = f.arg(4) as usize;
    let end = (f.arg(5) >> 1) as usize;
    let elem_ty = f.arg(6);
    let res_ty = f.arg(7);
    let count = end.saturating_sub(start);
    let stride = stride_of(elem_ty) as u64;
    let ptr = if count == 0 { 0 } else { base + start as u64 * stride };
    let r = call(closure_fn, closure_ctx, f.indirect, &[ptr, count as u64]);
    f.error = r.error;
    if r.error == 0 {
        let vwt = crate::metadata::metadata_vwt(res_ty as *const c_void);
        if !vwt.is_null() {
            unsafe { ((*vwt).store_enum_tag_single_payload)(f.indirect as *mut c_void, 0, 1, res_ty as *const c_void) };
        }
    }
}
crate::swift_entry!(obuntu_aot_slice_with_storage, body_slice_with_storage);

/// `ContiguousArray._baseAddress.getter` & `_ContiguousArrayBuffer.firstElementAddress.getter`:
/// `arg(0)` = `storage`, `arg(1)` = `Element` metadata -> `storage + ((32 + align_mask) & !align_mask)`.
extern "C" fn body_contiguous_base_address(f: &mut SwiftFrame) {
    let storage = f.arg(0);
    let elem_ty = f.arg(1);
    let off = if elem_ty >= 0x1000 { elem_offset(elem_ty) } else { 32 };
    f.ret1(storage.wrapping_add(off));
}
crate::swift_entry!(obuntu_aot_contiguous_base_address, body_contiguous_base_address);

/// `_ContiguousArrayBuffer.init(_ storage: __ContiguousArrayStorageBase)` -> returns `arg(0)`.
extern "C" fn body_contiguous_init_storage(f: &mut SwiftFrame) {
    f.ret1(f.arg(0));
}
crate::swift_entry!(obuntu_aot_contiguous_init_storage, body_contiguous_init_storage);

static PROP_DESC_ZERO: u32 = 0;

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    use crate::swift_entry_addr as addr;
    syms.extend([
        // Array
        ("_$sS2ayxGycfC", addr!(obuntu_aot_contiguous_init_empty)),
        ("_$sSa5countSivg", addr!(obuntu_aot_arrext_count)),
        ("_$sSa5countSivpMV", (&raw const PROP_DESC_ZERO) as usize),
        ("_$sSa8endIndexSivg", addr!(obuntu_aot_arrext_count)),
        ("_$sSayxSicig", addr!(obuntu_aot_arrext_subscript_get)),
        ("_$sSa21_makeMutableAndUniqueyyF", addr!(obuntu_aot_arrext_make_unique_gen)),
        ("_$sSa6remove2atxSi_tF", addr!(obuntu_aot_arrext_remove_at)),
        ("_$sSa9removeAll15keepingCapacityySb_tF", addr!(obuntu_aot_arrext_remove_all)),
        ("_$sSa6insert_2atyxn_SitF", addr!(obuntu_aot_arrext_insert_at)),
        ("_$sSa15replaceSubrange_4withySnySiG_qd__nt7ElementQyd__RszSlRd__lF", addr!(obuntu_aot_arrext_replace_subrange)),
        ("_$sSa1poiySayxGAB_ABtFZ", addr!(obuntu_aot_arrext_concat)),
        ("_$sSa15withUnsafeBytesyqd__qd__SWKXEKlF", addr!(obuntu_aot_arrext_with_unsafe_bytes)),
        ("_$sSa22withUnsafeMutableBytesyqd__qd__SwKXEKlF", addr!(obuntu_aot_arrext_with_unsafe_mut_bytes)),
        ("_$sSaySayxGqd__c7ElementQyd__RszSTRd__lufC", addr!(obuntu_aot_arrext_init_sequence)),
        // ContiguousArray
        ("_$ss15ContiguousArrayVMa", ma_contiguous_array as *const () as usize),
        ("_$ss15ContiguousArrayVMn", contiguous_array_desc() as usize),
        ("_$ss15ContiguousArrayVAByxGycfC", addr!(obuntu_aot_contiguous_init_empty)),
        ("_$ss15ContiguousArrayV12arrayLiteralAByxGxd_tcfC", addr!(obuntu_aot_contiguous_init_literal)),
        ("_$ss15ContiguousArrayV07_copyToaB0AByxGyF", addr!(obuntu_aot_contiguous_copy_self)),
        ("_$ss15ContiguousArrayV5countSivg", addr!(obuntu_aot_arrext_count)),
        ("_$ss15ContiguousArrayVyxSicig", addr!(obuntu_aot_arrext_subscript_get)),
        ("_$ss15ContiguousArrayV21_makeMutableAndUniqueyyF", addr!(obuntu_aot_arrext_make_unique_gen)),
        ("_$ss15ContiguousArrayV6remove2atxSi_tF", addr!(obuntu_aot_arrext_remove_at)),
        ("_$ss15ContiguousArrayV9removeAll15keepingCapacityySb_tF", addr!(obuntu_aot_arrext_remove_all)),
        ("_$ss15ContiguousArrayV6insert_2atyxn_SitF", addr!(obuntu_aot_arrext_insert_at)),
        ("_$ss15ContiguousArrayV15withUnsafeBytesyqd__qd__SWKXEKlF", addr!(obuntu_aot_arrext_with_unsafe_bytes)),
        ("_$ss15ContiguousArrayV12_baseAddressSpyxGvg", addr!(obuntu_aot_contiguous_base_address)),
        ("_$ss15ContiguousArrayV04withA18StorageIfAvailableyqd__Sgqd__SRyxGKXEKlF", addr!(obuntu_aot_contiguous_with_storage)),
        ("_$ss15ContiguousArrayV04withA25MutableStorageIfAvailableyqd__Sgqd__SryxGzKXEKlF", addr!(obuntu_aot_contiguous_with_mut_storage)),
        ("_$ss15ContiguousArrayVyAByxGqd__c7ElementQyd__RszSTRd__lufC", addr!(obuntu_aot_arrext_init_sequence)),
        // _ContiguousArrayBuffer
        ("_$ss22_ContiguousArrayBufferV19firstElementAddressSpyxGvg", addr!(obuntu_aot_contiguous_base_address)),
        ("_$ss22_ContiguousArrayBufferV5countSivg", addr!(obuntu_aot_arrext_count)),
        ("_$ss22_ContiguousArrayBufferVyAByxGs02__aB11StorageBaseCcfC", addr!(obuntu_aot_contiguous_init_storage)),
        // ArraySlice metadata & methods
        ("_$ss10ArraySliceVMa", ma_array_slice as *const () as usize),
        ("_$ss10ArraySliceVMn", array_slice_desc() as usize),
        ("_$ss10ArraySliceV10startIndexSivpMV", (&raw const PROP_DESC_ZERO) as usize),
        ("_$ss10ArraySliceV10startIndexSivg", addr!(obuntu_aot_slice_start_index)),
        ("_$ss10ArraySliceV8endIndexSivg", addr!(obuntu_aot_slice_end_index)),
        ("_$ss10ArraySliceVyxSicig", addr!(obuntu_aot_slice_subscript_get)),
        ("_$ss10ArraySliceV017_copyToContiguousA0s0eA0VyxGyF", addr!(obuntu_aot_slice_copy_to_contiguous)),
        ("_$ss10ArraySliceV32withContiguousStorageIfAvailableyqd__Sgqd__SRyxGKXEKlF", addr!(obuntu_aot_slice_with_storage)),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combine::tests::symbols;

    #[test]
    fn array_count_subscript_insert_remove_concat_and_bytes_work() {
        let syms = symbols();
        let int_ty = known_type("Si");
        let arr_meta = ma_array(0, int_ty as *const c_void).value as u64;

        let mut storage = alloc_native_array(int_ty, 2, 4);
        wr64(storage + 32, 10);
        wr64(storage + 40, 20);

        // count / endIndex ignore decoy self_
        assert_eq!(call(syms["_$sSa5countSivg"] as u64, arr_meta, 0, &[storage]).ints[0], 2);
        assert_eq!(call(syms["_$sSa8endIndexSivg"] as u64, arr_meta, 0, &[storage]).ints[0], 2);

        // _ContiguousArrayBuffer.firstElementAddress / count / init(storage)
        let buf = call(syms["_$ss22_ContiguousArrayBufferVyAByxGs02__aB11StorageBaseCcfC"] as u64, 0, 0, &[storage]).ints[0];
        assert_eq!(buf, storage);
        assert_eq!(call(syms["_$ss22_ContiguousArrayBufferV5countSivg"] as u64, 0, 0, &[buf]).ints[0], 2);
        let first = call(syms["_$ss22_ContiguousArrayBufferV19firstElementAddressSpyxGvg"] as u64, 0, 0, &[buf, int_ty]).ints[0];
        assert_eq!(first, storage + 32);
        assert_eq!(rd64(first), 10);

        // subscript[1] == 20
        let mut out: u64 = 0;
        call(syms["_$sSayxSicig"] as u64, 0, &mut out as *mut u64 as u64, &[1, storage, int_ty]);
        assert_eq!(out, 20);

        // insert 15 at index 1 -> [10, 15, 20]
        let mut v15: u64 = 15;
        call(
            syms["_$sSa6insert_2atyxn_SitF"] as u64,
            &mut storage as *mut u64 as u64,
            0,
            &[&mut v15 as *mut u64 as u64, 1, arr_meta],
        );
        assert_eq!(array_count_of(storage), 3);
        assert_eq!((rd64(storage + 32), rd64(storage + 40), rd64(storage + 48)), (10, 15, 20));

        // remove(at: 0) -> returns 10, leaves [15, 20]
        let mut removed: u64 = 0;
        call(
            syms["_$sSa6remove2atxSi_tF"] as u64,
            &mut storage as *mut u64 as u64,
            &mut removed as *mut u64 as u64,
            &[0, arr_meta],
        );
        assert_eq!(removed, 10);
        assert_eq!(array_count_of(storage), 2);
        assert_eq!((rd64(storage + 32), rd64(storage + 40)), (15, 20));

        // concat([15, 20], [15, 20]) -> [15, 20, 15, 20]
        let cat = call(syms["_$sSa1poiySayxGAB_ABtFZ"] as u64, 0, 0, &[storage, storage, int_ty]).ints[0];
        assert_eq!(array_count_of(cat), 4);
        assert_eq!(
            (rd64(cat + 32), rd64(cat + 40), rd64(cat + 48), rd64(cat + 56)),
            (15, 20, 15, 20)
        );

        // removeAll(keepingCapacity: true)
        call(
            syms["_$sSa9removeAll15keepingCapacityySb_tF"] as u64,
            &mut storage as *mut u64 as u64,
            0,
            &[1, arr_meta],
        );
        assert_eq!(array_count_of(storage), 0);

        swift_bridgeObjectRelease(cat as *mut c_void);
        swift_bridgeObjectRelease(storage as *mut c_void);
    }
}
