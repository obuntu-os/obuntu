//! Standard library protocol extension methods for `Collection`, `BidirectionalCollection`,
//! `RandomAccessCollection`, `Sequence`, and `MutableCollection`.
//!
//! Every method operates generically through Swift witness tables (`startIndex`, `endIndex`,
//! `index(after:)`, `index(before:)`, `subscript(position:)`, `subscript(bounds:)`, and
//! `Index: Comparable`), so it works for any conforming type on both x86_64 and arm64.

use crate::combine::core::Val;
use crate::metadata::{
    swift_getAssociatedConformanceWitness, swift_getAssociatedTypeWitness,
};
use crate::rt::*;
use crate::stdlib_collections::{requirement, slot};
use crate::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::ffi::c_void;

// --- Witness Table Helpers ---

fn wt_entry(wt: u64, req_sym: &str) -> u64 {
    if wt < 0x1000 {
        return 0;
    }
    rd64(wt + 8 * slot(req_sym) as u64)
}

fn seq_wt(col_wt: u64) -> u64 {
    wt_entry(col_wt, "_$sSlSTTb")
}

fn col_wt_from_bidir(bidir_wt: u64) -> u64 {
    wt_entry(bidir_wt, "_$sSKSlTb")
}

fn bidir_wt_from_ra(ra_wt: u64) -> u64 {
    wt_entry(ra_wt, "_$sSkSKTb")
}

fn assoc_type(ty: u64, wt: u64, base_sym: &str, req_sym: &str) -> u64 {
    let base = requirement(base_sym) - 8 * slot(base_sym);
    let req = requirement(req_sym);
    swift_getAssociatedTypeWitness(
        0,
        wt as *const c_void,
        ty as *const c_void,
        base as *const c_void,
        req as *const c_void,
    )
    .value as u64
}

fn assoc_conf(ty: u64, wt: u64, assoc_ty: u64, base_sym: &str, req_sym: &str) -> u64 {
    let base = requirement(base_sym) - 8 * slot(base_sym);
    let req = requirement(req_sym);
    swift_getAssociatedConformanceWitness(
        wt as *const c_void,
        ty as *const c_void,
        assoc_ty as *const c_void,
        base as *const c_void,
        req as *const c_void,
    ) as u64
}

fn col_index_type(ty: u64, col_wt: u64) -> u64 {
    assoc_type(ty, col_wt, "_$sSlSTTb", "_$s5IndexSlTl")
}

fn col_element_type(ty: u64, col_wt: u64) -> u64 {
    assoc_type(ty, seq_wt(col_wt), "_$s7ElementSTTl", "_$s7ElementSTTl")
}

fn col_index_comparable_wt(ty: u64, col_wt: u64, idx_ty: u64) -> u64 {
    assoc_conf(ty, col_wt, idx_ty, "_$sSlSTTb", "_$sSl5IndexSl_SLTn")
}

fn index_eq(idx_ty: u64, cmp_wt: u64, a: u64, b: u64) -> bool {
    let eq_wt = wt_entry(cmp_wt, "_$sSLSQTb");
    let eq_fn = wt_entry(eq_wt, "_$sSQ2eeoiySbx_xtFZTq");
    if eq_fn < 0x1000 {
        // Fallback bytewise equality if witness is missing.
        let sz = size_of(idx_ty);
        if sz == 0 {
            return true;
        }
        let sa = unsafe { std::slice::from_raw_parts(a as *const u8, sz) };
        let sb = unsafe { std::slice::from_raw_parts(b as *const u8, sz) };
        return sa == sb;
    }
    call(eq_fn, idx_ty, 0, &[a, b, idx_ty, eq_wt]).ints[0] & 1 != 0
}

fn index_lt(idx_ty: u64, cmp_wt: u64, a: u64, b: u64) -> bool {
    let lt_fn = wt_entry(cmp_wt, "_$sSL1loiySbx_xtFZTq");
    if lt_fn < 0x1000 {
        return rd64(a) < rd64(b);
    }
    call(lt_fn, idx_ty, 0, &[a, b, idx_ty, cmp_wt]).ints[0] & 1 != 0
}

fn col_start_index(self_ptr: u64, ty: u64, col_wt: u64, idx_ty: u64) -> Val {
    let f = wt_entry(col_wt, "_$sSl10startIndex0B0QzvgTq");
    Val::make(idx_ty, |out| {
        call(f, self_ptr, out, &[ty, col_wt]);
    })
}

fn col_end_index(self_ptr: u64, ty: u64, col_wt: u64, idx_ty: u64) -> Val {
    let f = wt_entry(col_wt, "_$sSl8endIndex0B0QzvgTq");
    Val::make(idx_ty, |out| {
        call(f, self_ptr, out, &[ty, col_wt]);
    })
}

fn col_form_index_after(self_ptr: u64, ty: u64, col_wt: u64, idx: &Val, idx_ty: u64) {
    let form_fn = wt_entry(col_wt, "_$sSl9formIndex5aftery0B0Qzz_tFTq");
    if form_fn >= 0x1000 {
        call(form_fn, self_ptr, 0, &[idx.p(), ty, col_wt]);
        return;
    }
    let after_fn = wt_entry(col_wt, "_$sSl5index5after5IndexQzAD_tFTq");
    let next = Val::make(idx_ty, |out| {
        call(after_fn, self_ptr, out, &[idx.p(), ty, col_wt]);
    });
    destroy(idx_ty, idx.p());
    next.move_into(idx.p());
}

fn bidir_form_index_before(self_ptr: u64, ty: u64, bidir_wt: u64, idx: &Val, idx_ty: u64) {
    let form_fn = wt_entry(bidir_wt, "_$sSK9formIndex6beforey0B0Qzz_tFTq");
    if form_fn >= 0x1000 {
        call(form_fn, self_ptr, 0, &[idx.p(), ty, bidir_wt]);
        return;
    }
    let before_fn = wt_entry(bidir_wt, "_$sSK5index6before5IndexQzAD_tFTq");
    let prev = Val::make(idx_ty, |out| {
        call(before_fn, self_ptr, out, &[idx.p(), ty, bidir_wt]);
    });
    destroy(idx_ty, idx.p());
    prev.move_into(idx.p());
}

/// Reads `self[idx]` via the `Collection.subscript(position:).read` coroutine witness,
/// copies the yielded element into a `Val`, and resumes the coroutine cleanly.
fn col_read_element(self_ptr: u64, ty: u64, col_wt: u64, idx_ptr: u64, elem_ty: u64) -> Val {
    let read_fn = wt_entry(col_wt, "_$sSly7ElementQz5IndexQzcirTq");
    let mut coro_buf = [0u64; 8];
    let buf_ptr = coro_buf.as_mut_ptr() as u64;
    let r = call(read_fn, self_ptr, 0, &[buf_ptr, idx_ptr, ty, col_wt]);
    let resume_fn = r.ints[0];
    let elem_ptr = r.ints[1];
    let v = Val::copy(elem_ty, elem_ptr);
    if resume_fn >= 0x1000 {
        call(resume_fn, 0, 0, &[buf_ptr, 0]);
    }
    v
}

/// Calls `self[lo..<hi]` via `Collection.subscript(bounds: Range<Index>).getter` writing into `out`.
fn col_slice(self_ptr: u64, ty: u64, col_wt: u64, idx_ty: u64, lo: &Val, hi: &Val, out: u64) {
    let sub_fn = wt_entry(col_wt, "_$sSly11SubSequenceQzSny5IndexQzGcigTq");
    let range_ty = crate::ranges::range_of(idx_ty);
    let stride = stride_of(idx_ty);
    let range_val = Val::make(range_ty, |p| {
        init_copy(idx_ty, p, lo.p());
        init_copy(idx_ty, p + stride as u64, hi.p());
    });
    call(sub_fn, self_ptr, out, &[range_val.p(), ty, col_wt]);
}

// --- Collection Extensions (_$sSlsE...) ---

// Collection.isEmpty.getter: self = &col, arg0 = Self, arg1 = Self: Collection -> Bool
extern "C" fn body_col_is_empty(f: &mut SwiftFrame) {
    let (ty, col_wt) = (f.arg(0), f.arg(1));
    let idx_ty = col_index_type(ty, col_wt);
    let cmp_wt = col_index_comparable_wt(ty, col_wt, idx_ty);
    let start = col_start_index(f.self_, ty, col_wt, idx_ty);
    let end = col_end_index(f.self_, ty, col_wt, idx_ty);
    f.ret1(index_eq(idx_ty, cmp_wt, start.p(), end.p()) as u64);
}

// Collection.count.getter: self = &col, arg0 = Self, arg1 = Self: Collection -> Int
extern "C" fn body_col_count(f: &mut SwiftFrame) {
    let (ty, col_wt) = (f.arg(0), f.arg(1));
    let idx_ty = col_index_type(ty, col_wt);
    let start = col_start_index(f.self_, ty, col_wt, idx_ty);
    let end = col_end_index(f.self_, ty, col_wt, idx_ty);
    let dist_fn = wt_entry(col_wt, "_$sSl8distance4from2toSi5IndexQz_AEtFTq");
    if dist_fn >= 0x1000 && dist_fn != crate::swift_entry_addr!(obuntu_aot_col_distance) as u64 {
        let r = call(dist_fn, f.self_, 0, &[start.p(), end.p(), ty, col_wt]);
        f.ret1(r.ints[0]);
        return;
    }
    let cmp_wt = col_index_comparable_wt(ty, col_wt, idx_ty);
    let mut n: i64 = 0;
    while !index_eq(idx_ty, cmp_wt, start.p(), end.p()) {
        col_form_index_after(f.self_, ty, col_wt, &start, idx_ty);
        n += 1;
    }
    f.ret1(n as u64);
}

// Collection.underestimatedCount.getter: self = &col, arg0 = Self, arg1 = Self: Collection -> Int
extern "C" fn body_col_underestimated_count(f: &mut SwiftFrame) {
    let (ty, col_wt) = (f.arg(0), f.arg(1));
    let count_fn = wt_entry(col_wt, "_$sSl5countSivgTq");
    if count_fn >= 0x1000 {
        f.ret1(call(count_fn, f.self_, 0, &[ty, col_wt]).ints[0]);
    } else {
        body_col_count(f);
    }
}

// Collection.first.getter: self = &col, indirect = &Element?, arg0 = Self, arg1 = Self: Collection
extern "C" fn body_col_first(f: &mut SwiftFrame) {
    let (ty, col_wt) = (f.arg(0), f.arg(1));
    let idx_ty = col_index_type(ty, col_wt);
    let elem_ty = col_element_type(ty, col_wt);
    let cmp_wt = col_index_comparable_wt(ty, col_wt, idx_ty);
    let start = col_start_index(f.self_, ty, col_wt, idx_ty);
    let end = col_end_index(f.self_, ty, col_wt, idx_ty);
    if index_eq(idx_ty, cmp_wt, start.p(), end.p()) {
        store_nil(elem_ty, f.indirect, true);
        return;
    }
    let v = col_read_element(f.self_, ty, col_wt, start.p(), elem_ty);
    v.move_into(f.indirect);
    store_nil(elem_ty, f.indirect, false);
}

// Collection.distance(from:to:): self = &col, arg0 = &start, arg1 = &end, arg2 = Self, arg3 = Self: Collection
extern "C" fn body_col_distance(f: &mut SwiftFrame) {
    let (start_p, end_p, ty, col_wt) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let idx_ty = col_index_type(ty, col_wt);
    let cmp_wt = col_index_comparable_wt(ty, col_wt, idx_ty);
    let cur = Val::copy(idx_ty, start_p);
    let mut n: i64 = 0;
    while !index_eq(idx_ty, cmp_wt, cur.p(), end_p) {
        col_form_index_after(f.self_, ty, col_wt, &cur, idx_ty);
        n += 1;
    }
    f.ret1(n as u64);
}

// Collection.index(_:offsetBy:): self = &col, indirect = &Index, arg0 = &i, arg1 = distance, arg2 = Self, arg3 = Self: Collection
extern "C" fn body_col_index_offset(f: &mut SwiftFrame) {
    let (i_ptr, dist, ty, col_wt) = (f.arg(0), f.arg(1) as i64, f.arg(2), f.arg(3));
    let idx_ty = col_index_type(ty, col_wt);
    let cur = Val::copy(idx_ty, i_ptr);
    for _ in 0..dist.max(0) {
        col_form_index_after(f.self_, ty, col_wt, &cur, idx_ty);
    }
    cur.move_into(f.indirect);
}

// Collection.index(_:offsetBy:limitedBy:):
// self = &col, indirect = &Index?, arg0 = &i, arg1 = distance, arg2 = &limit, arg3 = Self, arg4 = Self: Collection
extern "C" fn body_col_index_offset_limited(f: &mut SwiftFrame) {
    let (i_ptr, dist, lim_ptr, ty, col_wt) =
        (f.arg(0), f.arg(1) as i64, f.arg(2), f.arg(3), f.arg(4));
    let idx_ty = col_index_type(ty, col_wt);
    let cmp_wt = col_index_comparable_wt(ty, col_wt, idx_ty);
    let cur = Val::copy(idx_ty, i_ptr);
    for _ in 0..dist.max(0) {
        if index_eq(idx_ty, cmp_wt, cur.p(), lim_ptr) {
            store_nil(idx_ty, f.indirect, true);
            return;
        }
        col_form_index_after(f.self_, ty, col_wt, &cur, idx_ty);
    }
    cur.move_into(f.indirect);
    store_nil(idx_ty, f.indirect, false);
}

// Collection.firstIndex(where:):
// self = &col, indirect = &Index?, arg0 = fn, arg1 = ctx, arg2 = Self, arg3 = Self: Collection
extern "C" fn body_col_first_index_where(f: &mut SwiftFrame) {
    let (pred_fn, pred_ctx, ty, col_wt) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let idx_ty = col_index_type(ty, col_wt);
    let elem_ty = col_element_type(ty, col_wt);
    let cmp_wt = col_index_comparable_wt(ty, col_wt, idx_ty);
    let cur = col_start_index(f.self_, ty, col_wt, idx_ty);
    let end = col_end_index(f.self_, ty, col_wt, idx_ty);
    while !index_eq(idx_ty, cmp_wt, cur.p(), end.p()) {
        let elem = col_read_element(f.self_, ty, col_wt, cur.p(), elem_ty);
        let r = call(pred_fn, pred_ctx, 0, &[elem.p()]);
        if r.error != 0 {
            f.error = r.error;
            return;
        }
        if r.ints[0] & 1 != 0 {
            cur.move_into(f.indirect);
            store_nil(idx_ty, f.indirect, false);
            return;
        }
        col_form_index_after(f.self_, ty, col_wt, &cur, idx_ty);
    }
    store_nil(idx_ty, f.indirect, true);
}

// Collection.dropFirst(_:): self = &col, indirect = &SubSequence, arg0 = k, arg1 = Self, arg2 = Self: Collection
extern "C" fn body_col_drop_first(f: &mut SwiftFrame) {
    let (k, ty, col_wt) = (f.arg(0) as i64, f.arg(1), f.arg(2));
    let idx_ty = col_index_type(ty, col_wt);
    let cmp_wt = col_index_comparable_wt(ty, col_wt, idx_ty);
    let start = col_start_index(f.self_, ty, col_wt, idx_ty);
    let end = col_end_index(f.self_, ty, col_wt, idx_ty);
    let mut rem = k.max(0);
    while rem > 0 && !index_eq(idx_ty, cmp_wt, start.p(), end.p()) {
        col_form_index_after(f.self_, ty, col_wt, &start, idx_ty);
        rem -= 1;
    }
    col_slice(f.self_, ty, col_wt, idx_ty, &start, &end, f.indirect);
}

// Collection.prefix(_:): self = &col, indirect = &SubSequence, arg0 = maxLength, arg1 = Self, arg2 = Self: Collection
extern "C" fn body_col_prefix(f: &mut SwiftFrame) {
    let (max_len, ty, col_wt) = (f.arg(0) as i64, f.arg(1), f.arg(2));
    let idx_ty = col_index_type(ty, col_wt);
    let cmp_wt = col_index_comparable_wt(ty, col_wt, idx_ty);
    let start = col_start_index(f.self_, ty, col_wt, idx_ty);
    let end = col_end_index(f.self_, ty, col_wt, idx_ty);
    let hi = Val::copy(idx_ty, start.p());
    let mut rem = max_len.max(0);
    while rem > 0 && !index_eq(idx_ty, cmp_wt, hi.p(), end.p()) {
        col_form_index_after(f.self_, ty, col_wt, &hi, idx_ty);
        rem -= 1;
    }
    col_slice(f.self_, ty, col_wt, idx_ty, &start, &hi, f.indirect);
}

// Collection.subscript(_: UnboundedRange):
// self = &col, indirect = &SubSequence, arg0-1 = UnboundedRange fn/ctx, arg2 = Self, arg3 = Self: Collection
extern "C" fn body_col_subscript_unbounded(f: &mut SwiftFrame) {
    let (ty, col_wt) = (f.arg(2), f.arg(3));
    let idx_ty = col_index_type(ty, col_wt);
    let start = col_start_index(f.self_, ty, col_wt, idx_ty);
    let end = col_end_index(f.self_, ty, col_wt, idx_ty);
    col_slice(f.self_, ty, col_wt, idx_ty, &start, &end, f.indirect);
}

// --- BidirectionalCollection Extensions (_$sSKsE...) ---

// BidirectionalCollection.last.getter: self = &col, indirect = &Element?, arg0 = Self, arg1 = Self: BidirectionalCollection
extern "C" fn body_bidir_last(f: &mut SwiftFrame) {
    let (ty, bidir_wt) = (f.arg(0), f.arg(1));
    let col_wt = col_wt_from_bidir(bidir_wt);
    let idx_ty = col_index_type(ty, col_wt);
    let elem_ty = col_element_type(ty, col_wt);
    let cmp_wt = col_index_comparable_wt(ty, col_wt, idx_ty);
    let start = col_start_index(f.self_, ty, col_wt, idx_ty);
    let end = col_end_index(f.self_, ty, col_wt, idx_ty);
    if index_eq(idx_ty, cmp_wt, start.p(), end.p()) {
        store_nil(elem_ty, f.indirect, true);
        return;
    }
    bidir_form_index_before(f.self_, ty, bidir_wt, &end, idx_ty);
    let v = col_read_element(f.self_, ty, col_wt, end.p(), elem_ty);
    v.move_into(f.indirect);
    store_nil(elem_ty, f.indirect, false);
}

// BidirectionalCollection.last(where:):
// self = &col, indirect = &Element?, arg0 = fn, arg1 = ctx, arg2 = Self, arg3 = Self: BidirectionalCollection
extern "C" fn body_bidir_last_where(f: &mut SwiftFrame) {
    let (pred_fn, pred_ctx, ty, bidir_wt) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let col_wt = col_wt_from_bidir(bidir_wt);
    let idx_ty = col_index_type(ty, col_wt);
    let elem_ty = col_element_type(ty, col_wt);
    let cmp_wt = col_index_comparable_wt(ty, col_wt, idx_ty);
    let start = col_start_index(f.self_, ty, col_wt, idx_ty);
    let cur = col_end_index(f.self_, ty, col_wt, idx_ty);
    while !index_eq(idx_ty, cmp_wt, cur.p(), start.p()) {
        bidir_form_index_before(f.self_, ty, bidir_wt, &cur, idx_ty);
        let elem = col_read_element(f.self_, ty, col_wt, cur.p(), elem_ty);
        let r = call(pred_fn, pred_ctx, 0, &[elem.p()]);
        if r.error != 0 {
            f.error = r.error;
            return;
        }
        if r.ints[0] & 1 != 0 {
            elem.move_into(f.indirect);
            store_nil(elem_ty, f.indirect, false);
            return;
        }
    }
    store_nil(elem_ty, f.indirect, true);
}

// BidirectionalCollection.lastIndex(where:):
// self = &col, indirect = &Index?, arg0 = fn, arg1 = ctx, arg2 = Self, arg3 = Self: BidirectionalCollection
extern "C" fn body_bidir_last_index_where(f: &mut SwiftFrame) {
    let (pred_fn, pred_ctx, ty, bidir_wt) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let col_wt = col_wt_from_bidir(bidir_wt);
    let idx_ty = col_index_type(ty, col_wt);
    let elem_ty = col_element_type(ty, col_wt);
    let cmp_wt = col_index_comparable_wt(ty, col_wt, idx_ty);
    let start = col_start_index(f.self_, ty, col_wt, idx_ty);
    let cur = col_end_index(f.self_, ty, col_wt, idx_ty);
    while !index_eq(idx_ty, cmp_wt, cur.p(), start.p()) {
        bidir_form_index_before(f.self_, ty, bidir_wt, &cur, idx_ty);
        let elem = col_read_element(f.self_, ty, col_wt, cur.p(), elem_ty);
        let r = call(pred_fn, pred_ctx, 0, &[elem.p()]);
        if r.error != 0 {
            f.error = r.error;
            return;
        }
        if r.ints[0] & 1 != 0 {
            cur.move_into(f.indirect);
            store_nil(idx_ty, f.indirect, false);
            return;
        }
    }
    store_nil(idx_ty, f.indirect, true);
}

// BidirectionalCollection.distance(from:to:):
// self = &col, arg0 = &start, arg1 = &end, arg2 = Self, arg3 = Self: BidirectionalCollection
extern "C" fn body_bidir_distance(f: &mut SwiftFrame) {
    let (start_p, end_p, ty, bidir_wt) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let col_wt = col_wt_from_bidir(bidir_wt);
    let idx_ty = col_index_type(ty, col_wt);
    let cmp_wt = col_index_comparable_wt(ty, col_wt, idx_ty);
    let cur = Val::copy(idx_ty, start_p);
    let mut n: i64 = 0;
    if index_lt(idx_ty, cmp_wt, end_p, start_p) {
        while !index_eq(idx_ty, cmp_wt, cur.p(), end_p) {
            bidir_form_index_before(f.self_, ty, bidir_wt, &cur, idx_ty);
            n -= 1;
        }
    } else {
        while !index_eq(idx_ty, cmp_wt, cur.p(), end_p) {
            col_form_index_after(f.self_, ty, col_wt, &cur, idx_ty);
            n += 1;
        }
    }
    f.ret1(n as u64);
}

// BidirectionalCollection.index(_:offsetBy:):
// self = &col, indirect = &Index, arg0 = &i, arg1 = distance, arg2 = Self, arg3 = Self: BidirectionalCollection
extern "C" fn body_bidir_index_offset(f: &mut SwiftFrame) {
    let (i_ptr, dist, ty, bidir_wt) = (f.arg(0), f.arg(1) as i64, f.arg(2), f.arg(3));
    let col_wt = col_wt_from_bidir(bidir_wt);
    let idx_ty = col_index_type(ty, col_wt);
    let cur = Val::copy(idx_ty, i_ptr);
    if dist >= 0 {
        for _ in 0..dist {
            col_form_index_after(f.self_, ty, col_wt, &cur, idx_ty);
        }
    } else {
        for _ in 0..(-dist) {
            bidir_form_index_before(f.self_, ty, bidir_wt, &cur, idx_ty);
        }
    }
    cur.move_into(f.indirect);
}

// BidirectionalCollection.dropLast(_:):
// self = &col, indirect = &SubSequence, arg0 = k, arg1 = Self, arg2 = Self: BidirectionalCollection
extern "C" fn body_bidir_drop_last(f: &mut SwiftFrame) {
    let (k, ty, bidir_wt) = (f.arg(0) as i64, f.arg(1), f.arg(2));
    let col_wt = col_wt_from_bidir(bidir_wt);
    let idx_ty = col_index_type(ty, col_wt);
    let cmp_wt = col_index_comparable_wt(ty, col_wt, idx_ty);
    let start = col_start_index(f.self_, ty, col_wt, idx_ty);
    let end = col_end_index(f.self_, ty, col_wt, idx_ty);
    let mut rem = k.max(0);
    while rem > 0 && !index_eq(idx_ty, cmp_wt, end.p(), start.p()) {
        bidir_form_index_before(f.self_, ty, bidir_wt, &end, idx_ty);
        rem -= 1;
    }
    col_slice(f.self_, ty, col_wt, idx_ty, &start, &end, f.indirect);
}

// --- RandomAccessCollection Extensions (_$sSksE...) ---

// RandomAccessCollection.index(_:offsetBy:limitedBy:):
// self = &col, indirect = &Index?, arg0 = &i, arg1 = distance, arg2 = &limit, arg3 = Self, arg4 = Self: RandomAccessCollection
extern "C" fn body_ra_index_offset_limited(f: &mut SwiftFrame) {
    let (i_ptr, dist, lim_ptr, ty, ra_wt) =
        (f.arg(0), f.arg(1) as i64, f.arg(2), f.arg(3), f.arg(4));
    let bidir_wt = bidir_wt_from_ra(ra_wt);
    let col_wt = col_wt_from_bidir(bidir_wt);
    let idx_ty = col_index_type(ty, col_wt);
    let cmp_wt = col_index_comparable_wt(ty, col_wt, idx_ty);
    let cur = Val::copy(idx_ty, i_ptr);
    if dist >= 0 {
        for _ in 0..dist {
            if index_eq(idx_ty, cmp_wt, cur.p(), lim_ptr) {
                store_nil(idx_ty, f.indirect, true);
                return;
            }
            col_form_index_after(f.self_, ty, col_wt, &cur, idx_ty);
        }
    } else {
        for _ in 0..(-dist) {
            if index_eq(idx_ty, cmp_wt, cur.p(), lim_ptr) {
                store_nil(idx_ty, f.indirect, true);
                return;
            }
            bidir_form_index_before(f.self_, ty, bidir_wt, &cur, idx_ty);
        }
    }
    cur.move_into(f.indirect);
    store_nil(idx_ty, f.indirect, false);
}

// --- Default Contiguous Storage Helpers (return nil, matching libswiftCore.so) ---

// Sequence.withContiguousStorageIfAvailable / MutableCollection.withContiguousMutableStorageIfAvailable:
// indirect = &R?, arg0 = fn, arg1 = ctx, arg2 = Self, arg3 = R, arg4 = Self: Proto
extern "C" fn body_with_contiguous_storage_nil(f: &mut SwiftFrame) {
    store_nil(f.arg(3), f.indirect, true);
}

/// `extension RandomAccessCollection where Index: Strideable, Indices == Range<Index>, Index.Stride == Int`:
/// `var indices: Range<Index> { get }`
/// `f.indirect = &out (Range<Index>)`, `f.self_ = &self`, `arg(0) = Self`, `arg(1) = Self: RandomAccessCollection`,
/// `arg(2) = Self.Index: Strideable`.
extern "C" fn body_ra_indices(f: &mut SwiftFrame) {
    if f.indirect < 0x1000 {
        return;
    }
    let self_ty = f.arg(0);
    let col_wt = col_wt_from_bidir(bidir_wt_from_ra(f.arg(1)));
    let idx_ty = col_index_type(self_ty, col_wt);
    let stride = stride_of(idx_ty) as u64;
    let start_fn = wt_entry(col_wt, "_$sSl10startIndex0B0QzvgTq");
    let end_fn = wt_entry(col_wt, "_$sSl8endIndex0B0QzvgTq");
    if start_fn >= 0x1000 {
        call(start_fn, f.self_, f.indirect, &[self_ty, col_wt]);
    }
    if end_fn >= 0x1000 {
        call(end_fn, f.self_, f.indirect + stride, &[self_ty, col_wt]);
    }
}

#[cfg(target_arch = "x86_64")]
mod entries {
    use super::*;
    crate::swift_entry!(obuntu_aot_col_is_empty, body_col_is_empty);
    crate::swift_entry!(obuntu_aot_col_count, body_col_count);
    crate::swift_entry!(obuntu_aot_col_underestimated_count, body_col_underestimated_count);
    crate::swift_entry!(obuntu_aot_col_first, body_col_first);
    crate::swift_entry!(obuntu_aot_col_distance, body_col_distance);
    crate::swift_entry!(obuntu_aot_col_index_offset, body_col_index_offset);
    crate::swift_entry!(obuntu_aot_col_index_offset_limited, body_col_index_offset_limited);
    crate::swift_entry!(obuntu_aot_col_first_index_where, body_col_first_index_where);
    crate::swift_entry!(obuntu_aot_col_drop_first, body_col_drop_first);
    crate::swift_entry!(obuntu_aot_col_prefix, body_col_prefix);
    crate::swift_entry!(obuntu_aot_col_subscript_unbounded, body_col_subscript_unbounded);
    crate::swift_entry!(obuntu_aot_bidir_last, body_bidir_last);
    crate::swift_entry!(obuntu_aot_bidir_last_where, body_bidir_last_where);
    crate::swift_entry!(obuntu_aot_bidir_last_index_where, body_bidir_last_index_where);
    crate::swift_entry!(obuntu_aot_bidir_distance, body_bidir_distance);
    crate::swift_entry!(obuntu_aot_bidir_index_offset, body_bidir_index_offset);
    crate::swift_entry!(obuntu_aot_bidir_drop_last, body_bidir_drop_last);
    crate::swift_entry!(obuntu_aot_ra_index_offset_limited, body_ra_index_offset_limited);
    crate::swift_entry!(obuntu_aot_ra_indices, body_ra_indices);
    crate::swift_entry!(obuntu_aot_with_contiguous_storage_nil, body_with_contiguous_storage_nil);
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    #[cfg(target_arch = "x86_64")]
    {
        syms.extend([
            ("_$sSlsE7isEmptySbvg", crate::swift_entry_addr!(obuntu_aot_col_is_empty)),
            ("_$sSlsE5countSivg", crate::swift_entry_addr!(obuntu_aot_col_count)),
            ("_$sSlsE19underestimatedCountSivg", crate::swift_entry_addr!(obuntu_aot_col_underestimated_count)),
            ("_$sSlsE5first7ElementQzSgvg", crate::swift_entry_addr!(obuntu_aot_col_first)),
            ("_$sSlsE8distance4from2toSi5IndexQz_AEtF", crate::swift_entry_addr!(obuntu_aot_col_distance)),
            ("_$sSlsE5index_8offsetBy5IndexQzAD_SitF", crate::swift_entry_addr!(obuntu_aot_col_index_offset)),
            ("_$sSlsE5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtF", crate::swift_entry_addr!(obuntu_aot_col_index_offset_limited)),
            ("_$sSlsE10firstIndex5where0B0QzSgSb7ElementQzKXE_tKF", crate::swift_entry_addr!(obuntu_aot_col_first_index_where)),
            ("_$sSlsE9dropFirsty11SubSequenceQzSiF", crate::swift_entry_addr!(obuntu_aot_col_drop_first)),
            ("_$sSlsE6prefixy11SubSequenceQzSiF", crate::swift_entry_addr!(obuntu_aot_col_prefix)),
            ("_$sSlsEy11SubSequenceQzys15UnboundedRange_OXEcig", crate::swift_entry_addr!(obuntu_aot_col_subscript_unbounded)),
            ("_$sSKsE4last7ElementQzSgvg", crate::swift_entry_addr!(obuntu_aot_bidir_last)),
            ("_$sSKsE4last5where7ElementQzSgSbADKXE_tKF", crate::swift_entry_addr!(obuntu_aot_bidir_last_where)),
            ("_$sSKsE9lastIndex5where0B0QzSgSb7ElementQzKXE_tKF", crate::swift_entry_addr!(obuntu_aot_bidir_last_index_where)),
            ("_$sSKsE8distance4from2toSi5IndexQz_AEtF", crate::swift_entry_addr!(obuntu_aot_bidir_distance)),
            ("_$sSKsE5index_8offsetBy5IndexQzAD_SitF", crate::swift_entry_addr!(obuntu_aot_bidir_index_offset)),
            ("_$sSKsE8dropLasty11SubSequenceQzSiF", crate::swift_entry_addr!(obuntu_aot_bidir_drop_last)),
            ("_$sSksE5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtF", crate::swift_entry_addr!(obuntu_aot_ra_index_offset_limited)),
            ("_$sSksSx5IndexRpzSnyABG7IndicesRtzSiAA_6StrideRTzrlE7indicesACvg", crate::swift_entry_addr!(obuntu_aot_ra_indices)),
            ("_$sSTsE32withContiguousStorageIfAvailableyqd__Sgqd__SRy7ElementQzGKXEKlF", crate::swift_entry_addr!(obuntu_aot_with_contiguous_storage_nil)),
            ("_$sSMsE39withContiguousMutableStorageIfAvailableyqd__Sgqd__Sry7ElementQzGzKXEKlF", crate::swift_entry_addr!(obuntu_aot_with_contiguous_storage_nil)),
            ("_$sSMsE42_withUnsafeMutableBufferPointerIfSupportedyqd__Sgqd__Sry7ElementQzGzKXEKlF", crate::swift_entry_addr!(obuntu_aot_with_contiguous_storage_nil)),
        ]);
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use crate::combine::types::swift_closure;

    fn make_int_array(vals: &[i64]) -> u64 {
        let int = known_type("Si");
        let mut storage = crate::stdlib::empty_array_storage_ptr() as u64;
        for &v in vals {
            let mut tmp = v as u64;
            crate::collections::array_append(&mut storage as *mut u64 as u64, &mut tmp as *mut u64 as u64, int as *const c_void);
        }
        storage
    }

    #[test]
    fn collection_and_bidirectional_extensions_work_on_arrays() {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        let int = known_type("Si");
        let arr_ty = array_of(int);
        let col_wt = conforms(arr_ty, known_protocol("Sl"));
        let bidir_wt = conforms(arr_ty, known_protocol("SK"));
        let ra_wt = conforms(arr_ty, known_protocol("Sk"));

        let empty = make_int_array(&[]);
        let nums = make_int_array(&[10, 20, 30, 40]);

        // isEmpty
        assert_eq!(call(syms["_$sSlsE7isEmptySbvg"] as u64, &empty as *const u64 as u64, 0, &[arr_ty, col_wt]).ints[0] & 1, 1);
        assert_eq!(call(syms["_$sSlsE7isEmptySbvg"] as u64, &nums as *const u64 as u64, 0, &[arr_ty, col_wt]).ints[0] & 1, 0);

        // count & underestimatedCount
        assert_eq!(call(syms["_$sSlsE5countSivg"] as u64, &nums as *const u64 as u64, 0, &[arr_ty, col_wt]).ints[0], 4);
        assert_eq!(call(syms["_$sSlsE19underestimatedCountSivg"] as u64, &nums as *const u64 as u64, 0, &[arr_ty, col_wt]).ints[0], 4);

        // first & last
        let mut opt = [0u64; 2];
        call(syms["_$sSlsE5first7ElementQzSgvg"] as u64, &nums as *const u64 as u64, opt.as_mut_ptr() as u64, &[arr_ty, col_wt]);
        assert!(!is_nil(int, opt.as_ptr() as u64));
        assert_eq!(opt[0], 10);

        call(syms["_$sSlsE5first7ElementQzSgvg"] as u64, &empty as *const u64 as u64, opt.as_mut_ptr() as u64, &[arr_ty, col_wt]);
        assert!(is_nil(int, opt.as_ptr() as u64));

        call(syms["_$sSKsE4last7ElementQzSgvg"] as u64, &nums as *const u64 as u64, opt.as_mut_ptr() as u64, &[arr_ty, bidir_wt]);
        assert!(!is_nil(int, opt.as_ptr() as u64));
        assert_eq!(opt[0], 40);

        // firstIndex(where:) & lastIndex(where:) & last(where:)
        let (gt15, gt15_ctx) = swift_closure(|f| f.ret1(((rd64(f.arg(0)) as i64) > 15) as u64));
        call(syms["_$sSlsE10firstIndex5where0B0QzSgSb7ElementQzKXE_tKF"] as u64, &nums as *const u64 as u64, opt.as_mut_ptr() as u64, &[gt15, gt15_ctx, arr_ty, col_wt]);
        assert!(!is_nil(int, opt.as_ptr() as u64));
        assert_eq!(opt[0], 1);

        let (lt35, lt35_ctx) = swift_closure(|f| f.ret1(((rd64(f.arg(0)) as i64) < 35) as u64));
        call(syms["_$sSKsE9lastIndex5where0B0QzSgSb7ElementQzKXE_tKF"] as u64, &nums as *const u64 as u64, opt.as_mut_ptr() as u64, &[lt35, lt35_ctx, arr_ty, bidir_wt]);
        assert!(!is_nil(int, opt.as_ptr() as u64));
        assert_eq!(opt[0], 2);

        call(syms["_$sSKsE4last5where7ElementQzSgSbADKXE_tKF"] as u64, &nums as *const u64 as u64, opt.as_mut_ptr() as u64, &[lt35, lt35_ctx, arr_ty, bidir_wt]);
        assert!(!is_nil(int, opt.as_ptr() as u64));
        assert_eq!(opt[0], 30);

        // distance & index(_:offsetBy:limitedBy:)
        let (i1, i3) = (1u64, 3u64);
        assert_eq!(call(syms["_$sSlsE8distance4from2toSi5IndexQz_AEtF"] as u64, &nums as *const u64 as u64, 0, &[&i1 as *const u64 as u64, &i3 as *const u64 as u64, arr_ty, col_wt]).ints[0], 2);
        assert_eq!(call(syms["_$sSKsE8distance4from2toSi5IndexQz_AEtF"] as u64, &nums as *const u64 as u64, 0, &[&i3 as *const u64 as u64, &i1 as *const u64 as u64, arr_ty, bidir_wt]).ints[0] as i64, -2);

        call(syms["_$sSksE5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtF"] as u64, &nums as *const u64 as u64, opt.as_mut_ptr() as u64, &[&i3 as *const u64 as u64, (-2i64) as u64, &i1 as *const u64 as u64, arr_ty, ra_wt]);
        assert!(!is_nil(int, opt.as_ptr() as u64));
        assert_eq!(opt[0], 1);

        call(syms["_$sSksE5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtF"] as u64, &nums as *const u64 as u64, opt.as_mut_ptr() as u64, &[&i3 as *const u64 as u64, (-3i64) as u64, &i1 as *const u64 as u64, arr_ty, ra_wt]);
        assert!(is_nil(int, opt.as_ptr() as u64));

        // RandomAccessCollection.indices (Range<Index>)
        let mut range = [0u64; 2];
        call(syms["_$sSksSx5IndexRpzSnyABG7IndicesRtzSiAA_6StrideRTzrlE7indicesACvg"] as u64, &nums as *const u64 as u64, range.as_mut_ptr() as u64, &[arr_ty, ra_wt, 0]);
        assert_eq!(range, [0, 4]);

        // withContiguousStorageIfAvailable returns nil
        call(syms["_$sSTsE32withContiguousStorageIfAvailableyqd__Sgqd__SRy7ElementQzGKXEKlF"] as u64, &nums as *const u64 as u64, opt.as_mut_ptr() as u64, &[0, 0, arr_ty, int, conforms(arr_ty, known_protocol("ST"))]);
        assert!(is_nil(int, opt.as_ptr() as u64));
    }
}
