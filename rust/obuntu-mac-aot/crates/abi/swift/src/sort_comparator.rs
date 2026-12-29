//! Foundation `SortOrder`, `SortComparator`, `String.Comparator`, `String.StandardComparator`,
//! `KeyPathComparator`, `Sequence.sorted(using:)`, and `MutableCollection.sort(using:)`.

use crate::conformance;
use crate::gtype;
use crate::metadata::{
    alloc_nominal_descriptor, alloc_protocol_with_requirements, intern_mangled_type,
    MetadataResponse, KIND_ENUM, KIND_STRUCT, REQ_ASSOCIATED_TYPE, REQ_BASE_PROTOCOL,
    REQ_GETTER, REQ_METHOD, REQ_MODIFY_COROUTINE, REQ_SETTER,
};
use crate::rt::*;
use crate::stdlib::SwiftString;
use crate::stdlib_collections::slot;
use crate::swiftcc::SwiftFrame;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

/// `NSComparisonResult`: OrderedAscending = -1, OrderedSame = 0, OrderedDescending = 1.
const ASC: u64 = (-1i64) as u64;
const SAME: u64 = 0;
const DESC: u64 = 1;

struct SortTypes {
    sort_order_desc: u64,
    sort_order_meta: u64,
    sort_comp_mp: u64,
    sort_comp_sh_tb: u64,
    sort_comp_compared_tl: u64,
    sort_comp_compare_tq: u64,
    sort_comp_order_get_tq: u64,
    sort_comp_order_set_tq: u64,
    sort_comp_order_mod_tq: u64,
    str_comp_desc: u64,
    str_comp_meta: u64,
    str_comp_sc_mc: u64,
    str_std_comp_desc: u64,
    str_std_comp_meta: u64,
    str_std_comp_sc_mc: u64,
    kp_comp_desc: u64,
    kp_comp_sc_mc: u64,
    kp_comp_sq_mc: u64,
}

static SORT_TYPES: OnceLock<SortTypes> = OnceLock::new();

/// Natural case-insensitive comparison matching Finder / `localizedStandardCompare:`.
fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0usize, 0usize);
    while i < ab.len() && j < bb.len() {
        if ab[i].is_ascii_digit() && bb[j].is_ascii_digit() {
            let i0 = i;
            while i < ab.len() && ab[i].is_ascii_digit() {
                i += 1;
            }
            let j0 = j;
            while j < bb.len() && bb[j].is_ascii_digit() {
                j += 1;
            }
            let na = a[i0..i].trim_start_matches('0');
            let nb = b[j0..j].trim_start_matches('0');
            let ord = na.len().cmp(&nb.len()).then_with(|| na.cmp(nb));
            if ord != Ordering::Equal {
                return ord;
            }
        } else {
            let ca = ab[i].to_ascii_lowercase();
            let cb = bb[j].to_ascii_lowercase();
            let ord = ca.cmp(&cb);
            if ord != Ordering::Equal {
                return ord;
            }
            i += 1;
            j += 1;
        }
    }
    ab.len().cmp(&bb.len()).then_with(|| a.cmp(b))
}

fn ordering_to_ns(ord: Ordering, reverse: bool) -> u64 {
    let ord = if reverse { ord.reverse() } else { ord };
    match ord {
        Ordering::Less => ASC,
        Ordering::Equal => SAME,
        Ordering::Greater => DESC,
    }
}

fn read_swift_string(ptr: u64) -> String {
    if ptr < 0x1000 {
        return String::new();
    }
    SwiftString { count_and_flags: rd64(ptr), object: rd64(ptr + 8) }.to_utf8_string()
}

// --- SortOrder ---

extern "C" fn body_sort_order_eq(f: &mut SwiftFrame) {
    f.ret1(u64::from(rd8(f.arg(0)) == rd8(f.arg(1))));
}
crate::swift_entry!(obuntu_aot_sort_order_eq, body_sort_order_eq);

extern "C" fn body_sort_order_hash_into(f: &mut SwiftFrame) {
    let hp = f.arg(0) as *mut crate::hasher::SwiftHasher;
    if !hp.is_null() {
        unsafe { (*hp).u8(rd8(f.self_)) };
    }
}
crate::swift_entry!(obuntu_aot_sort_order_hash_into, body_sort_order_hash_into);

// --- String.Comparator & String.StandardComparator ---
// Layout (16 bytes): +0 = flags (1 = standard natural, 2 = localized), +8 = order (0 = forward, 1 = reverse)

extern "C" fn body_str_comp_localized_std(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        wr64(f.indirect, 1);
        wr64(f.indirect + 8, 0);
    }
}
crate::swift_entry!(obuntu_aot_str_comp_localized_std, body_str_comp_localized_std);

extern "C" fn body_str_comp_localized(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        wr64(f.indirect, 2);
        wr64(f.indirect + 8, 0);
    }
}
crate::swift_entry!(obuntu_aot_str_comp_localized, body_str_comp_localized);

extern "C" fn body_str_comp_compare(f: &mut SwiftFrame) {
    let lhs = read_swift_string(f.arg(0));
    let rhs = read_swift_string(f.arg(1));
    let (flags, reverse) = if f.self_ >= 0x1000 {
        (rd64(f.self_), rd8(f.self_ + 8) != 0)
    } else {
        (1, false)
    };
    let ord = if flags == 1 {
        natural_cmp(&lhs, &rhs)
    } else {
        lhs.to_lowercase().cmp(&rhs.to_lowercase()).then_with(|| lhs.cmp(&rhs))
    };
    f.ret1(ordering_to_ns(ord, reverse));
}
crate::swift_entry!(obuntu_aot_str_comp_compare, body_str_comp_compare);

extern "C" fn body_str_comp_order_get(f: &mut SwiftFrame) {
    let o = if f.self_ >= 0x1000 { rd8(f.self_ + 8) as u64 } else { 0 };
    if f.indirect >= 0x1000 {
        wr8(f.indirect, o as u8);
    } else {
        f.ret1(o);
    }
}
crate::swift_entry!(obuntu_aot_str_comp_order_get, body_str_comp_order_get);

extern "C" fn body_str_comp_order_set(f: &mut SwiftFrame) {
    if f.self_ >= 0x1000 {
        let v = if f.arg(0) >= 0x1000 { rd8(f.arg(0)) } else { f.arg(0) as u8 };
        wr8(f.self_ + 8, v);
    }
}
crate::swift_entry!(obuntu_aot_str_comp_order_set, body_str_comp_order_set);

extern "C" fn body_str_comp_eq(f: &mut SwiftFrame) {
    let eq = rd64(f.arg(0)) == rd64(f.arg(1)) && rd64(f.arg(0) + 8) == rd64(f.arg(1) + 8);
    f.ret1(u64::from(eq));
}
crate::swift_entry!(obuntu_aot_str_comp_eq, body_str_comp_eq);

extern "C" fn body_str_comp_hash_val(f: &mut SwiftFrame) {
    let mut h = crate::hasher::SwiftHasher::new(0);
    h.u64(rd64(f.self_));
    h.u64(rd64(f.self_ + 8));
    f.ret1(h.finish());
}
crate::swift_entry!(obuntu_aot_str_comp_hash_val, body_str_comp_hash_val);

extern "C" fn body_str_comp_hash_into(f: &mut SwiftFrame) {
    let hp = f.arg(0) as *mut crate::hasher::SwiftHasher;
    if !hp.is_null() {
        unsafe {
            (*hp).u64(rd64(f.self_));
            (*hp).u64(rd64(f.self_ + 8));
        }
    }
}
crate::swift_entry!(obuntu_aot_str_comp_hash_into, body_str_comp_hash_into);

extern "C" fn body_str_comp_raw_hash(f: &mut SwiftFrame) {
    let mut h = crate::hasher::SwiftHasher::new(f.arg(0));
    h.u64(rd64(f.self_));
    h.u64(rd64(f.self_ + 8));
    f.ret1(h.finish());
}
crate::swift_entry!(obuntu_aot_str_comp_raw_hash, body_str_comp_raw_hash);

// --- KeyPathComparator<Compared> ---
// Layout (32 bytes): +0 = keypath (+1), +8 = inner_comp_ptr (0 if Comparable), +16 = wt (Comparable or SortComparator), +24 = order (u8) | is_opt (u8)

fn build_kp_comparator(desc: *const c_void, key: &[usize]) -> *const c_void {
    let int = known_type("Si") as usize;
    crate::tuple_meta::host_struct_metadata(desc, key, &[int, int, int, int])
}

extern "C" fn body_kp_comp_init_order(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        let kp = f.arg(0);
        let order = if f.arg(1) >= 0x1000 { rd8(f.arg(1)) as u64 } else { f.arg(1) & 1 };
        wr64(f.indirect, kp);
        wr64(f.indirect + 8, 0);
        wr64(f.indirect + 16, f.arg(4)); // Comparable witness table if passed
        wr64(f.indirect + 24, order);
    }
}
crate::swift_entry!(obuntu_aot_kp_comp_init_order, body_kp_comp_init_order);

extern "C" fn body_kp_comp_init_inner(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        let kp = f.arg(0);
        let inner = f.arg(1);
        wr64(f.indirect, kp);
        wr64(f.indirect + 8, inner);
        wr64(f.indirect + 16, f.arg(5)); // SortComparator witness table if passed
        wr64(f.indirect + 24, 0);
    }
}
crate::swift_entry!(obuntu_aot_kp_comp_init_inner, body_kp_comp_init_inner);

extern "C" fn body_kp_comp_compare(f: &mut SwiftFrame) {
    // Compare two values through KeyPathComparator: extract field via keypath::get when valid
    let kp = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    let reverse = f.self_ >= 0x1000 && (rd8(f.self_ + 24) & 1) != 0;
    if kp < 0x1000 || f.arg(0) < 0x1000 || f.arg(1) < 0x1000 {
        f.ret1(SAME);
        return;
    }
    let val_ty = crate::keypath::value_type(kp);
    let sz = size_of(val_ty).max(8);
    let am = align_mask_of(val_ty).max(7);
    let va = alloc(sz, am);
    let vb = alloc(sz, am);
    crate::keypath::get(va, f.arg(0), kp);
    crate::keypath::get(vb, f.arg(1), kp);
    let ord = if val_ty == known_type("SS") {
        natural_cmp(&read_swift_string(va), &read_swift_string(vb))
    } else if val_ty == known_type("Si") {
        (rd64(va) as i64).cmp(&(rd64(vb) as i64))
    } else if val_ty == known_type("Sd") {
        f64::from_bits(rd64(va)).total_cmp(&f64::from_bits(rd64(vb)))
    } else {
        Ordering::Equal
    };
    destroy(val_ty, va);
    destroy(val_ty, vb);
    dealloc(va);
    dealloc(vb);
    f.ret1(ordering_to_ns(ord, reverse));
}
crate::swift_entry!(obuntu_aot_kp_comp_compare, body_kp_comp_compare);

extern "C" fn body_kp_comp_eq(f: &mut SwiftFrame) {
    f.ret1(u64::from(rd64(f.arg(0)) == rd64(f.arg(1)) && rd64(f.arg(0) + 24) == rd64(f.arg(1) + 24)));
}
crate::swift_entry!(obuntu_aot_kp_comp_eq, body_kp_comp_eq);

fn types() -> &'static SortTypes {
    SORT_TYPES.get_or_init(|| {
        let fnd = gtype::module_descriptor("Foundation");

        let sort_order_desc = alloc_nominal_descriptor(0x0000_0052, "SortOrder") as u64;
        let (sort_order_meta, _) = intern_mangled_type(
            "10Foundation9SortOrderO",
            KIND_ENUM,
            1,
            1,
            sort_order_desc as *const c_void,
        );
        let sort_order_meta = sort_order_meta as u64;

        // SortComparator protocol: [0]=SH base, [1]=Compared assoc, [2]=compare, [3]=order get, [4]=order set, [5]=order modify
        let (sort_comp_mp, reqs) = alloc_protocol_with_requirements(
            "SortComparator",
            &[
                (REQ_BASE_PROTOCOL, 0),
                (REQ_ASSOCIATED_TYPE, 0),
                (REQ_METHOD, 0),
                (REQ_GETTER, 0),
                (REQ_SETTER, 0),
                (REQ_MODIFY_COROUTINE, 0),
            ],
            &["Compared"],
        );
        let sort_comp_mp = sort_comp_mp as u64;

        let define_str_comp = |mangled: &str, name: &'static str| -> (u64, u64, u64) {
            let desc = alloc_nominal_descriptor(0x0000_0051, name) as u64;
            let (meta, _) = intern_mangled_type(mangled, KIND_STRUCT, 16, 8, desc as *const c_void);
            let meta = meta as u64;
            let _sq = conformance::define(desc, known_protocol("SQ"), None, |_| {
                vec![(slot("_$sSQ2eeoiySbx_xtFZTq"), crate::swift_entry_addr!(obuntu_aot_str_comp_eq) as u64)]
            });
            let _sh = conformance::define(desc, known_protocol("SH"), None, |ty| {
                vec![
                    (slot("_$sSHSQTb"), conforms(ty, known_protocol("SQ"))),
                    (slot("_$sSH9hashValueSivgTq"), crate::swift_entry_addr!(obuntu_aot_str_comp_hash_val) as u64),
                    (slot("_$sSH4hash4intoys6HasherVz_tFTq"), crate::swift_entry_addr!(obuntu_aot_str_comp_hash_into) as u64),
                    (slot("_$sSH13_rawHashValue4seedS2i_tFTq"), crate::swift_entry_addr!(obuntu_aot_str_comp_raw_hash) as u64),
                ]
            });
            let sc_mc = conformance::define(desc, sort_comp_mp, None, |ty| {
                vec![
                    (1, conforms(ty, known_protocol("SH"))),
                    (2, known_type("SS")),
                    (3, crate::swift_entry_addr!(obuntu_aot_str_comp_compare) as u64),
                    (4, crate::swift_entry_addr!(obuntu_aot_str_comp_order_get) as u64),
                    (5, crate::swift_entry_addr!(obuntu_aot_str_comp_order_set) as u64),
                    (6, crate::swift_entry_addr!(obuntu_aot_str_comp_order_get) as u64),
                ]
            });
            (desc, meta, sc_mc)
        };

        let (str_comp_desc, str_comp_meta, str_comp_sc_mc) =
            define_str_comp("SS10FoundationE10ComparatorV", "Comparator");
        let (str_std_comp_desc, str_std_comp_meta, str_std_comp_sc_mc) =
            define_str_comp("SS10FoundationE18StandardComparatorV", "StandardComparator");

        let kp_comp_desc = gtype::struct_descriptor(
            fnd,
            "KeyPathComparator",
            1,
            &[],
            4,
            build_kp_comparator,
        );
        let kp_comp_sq_mc = conformance::define(kp_comp_desc, known_protocol("SQ"), None, |_| {
            vec![(slot("_$sSQ2eeoiySbx_xtFZTq"), crate::swift_entry_addr!(obuntu_aot_kp_comp_eq) as u64)]
        });
        let _kp_sh = conformance::define(kp_comp_desc, known_protocol("SH"), None, |ty| {
            vec![
                (slot("_$sSHSQTb"), conforms(ty, known_protocol("SQ"))),
                (slot("_$sSH9hashValueSivgTq"), crate::swift_entry_addr!(obuntu_aot_str_comp_hash_val) as u64),
                (slot("_$sSH4hash4intoys6HasherVz_tFTq"), crate::swift_entry_addr!(obuntu_aot_str_comp_hash_into) as u64),
                (slot("_$sSH13_rawHashValue4seedS2i_tFTq"), crate::swift_entry_addr!(obuntu_aot_str_comp_raw_hash) as u64),
            ]
        });
        let kp_comp_sc_mc = conformance::define(kp_comp_desc, sort_comp_mp, None, |ty| {
            let elem = generic_arg(ty, 0);
            vec![
                (1, conforms(ty, known_protocol("SH"))),
                (2, elem),
                (3, crate::swift_entry_addr!(obuntu_aot_kp_comp_compare) as u64),
                (4, crate::swift_entry_addr!(obuntu_aot_str_comp_order_get) as u64),
                (5, crate::swift_entry_addr!(obuntu_aot_str_comp_order_set) as u64),
                (6, crate::swift_entry_addr!(obuntu_aot_str_comp_order_get) as u64),
            ]
        });

        SortTypes {
            sort_order_desc,
            sort_order_meta,
            sort_comp_mp,
            sort_comp_sh_tb: reqs[0] as u64,
            sort_comp_compared_tl: reqs[1] as u64,
            sort_comp_compare_tq: reqs[2] as u64,
            sort_comp_order_get_tq: reqs[3] as u64,
            sort_comp_order_set_tq: reqs[4] as u64,
            sort_comp_order_mod_tq: reqs[5] as u64,
            str_comp_desc,
            str_comp_meta,
            str_comp_sc_mc,
            str_std_comp_desc,
            str_std_comp_meta,
            str_std_comp_sc_mc,
            kp_comp_desc,
            kp_comp_sc_mc,
            kp_comp_sq_mc,
        }
    })
}

extern "C" fn ma_str_comp(_req: usize) -> MetadataResponse {
    MetadataResponse { value: types().str_comp_meta as *const c_void, state: 0 }
}
extern "C" fn ma_str_std_comp(_req: usize) -> MetadataResponse {
    MetadataResponse { value: types().str_std_comp_meta as *const c_void, state: 0 }
}
extern "C" fn ma_kp_comp(_req: usize, compared: *const c_void) -> MetadataResponse {
    gtype::access(types().kp_comp_desc, [compared as usize, 0, 0])
}

// --- Sequence.sorted(using:) & MutableCollection.sort(using:) ---

fn invoke_comparator(comp_ptr: u64, comp_ty: u64, comp_wt: u64, lhs: u64, rhs: u64) -> Ordering {
    let compare_fn = if comp_wt >= 0x1000 { rd64(comp_wt + 3 * 8) } else { 0 };
    let res = if compare_fn >= 0x1000 {
        call(compare_fn, comp_ptr, 0, &[lhs, rhs, comp_ty, comp_wt]).ints[0] as i64
    } else if comp_ty == types().str_comp_meta || comp_ty == types().str_std_comp_meta {
        let a = read_swift_string(lhs);
        let b = read_swift_string(rhs);
        let rev = comp_ptr >= 0x1000 && rd8(comp_ptr + 8) != 0;
        ordering_to_ns(natural_cmp(&a, &b), rev) as i64
    } else {
        0
    };
    if res < 0 {
        Ordering::Less
    } else if res > 0 {
        Ordering::Greater
    } else {
        Ordering::Equal
    }
}

fn is_array_type(ty: u64) -> bool {
    if ty < 0x1000 {
        return false;
    }
    let desc = descriptor_of(ty);
    let st = crate::stdlib::stdlib_types();
    let ext = crate::stdlib::external_stdlib();
    desc == st.t_array.desc as u64 || (ext.array_desc != 0 && desc == ext.array_desc)
}

/// Sorts an array buffer of `count` elements of `elem_ty` into a newly allocated Swift Array (+1).
fn sort_array_storage(
    src_storage: u64,
    elem_ty: u64,
    cmp: impl Fn(u64, u64) -> Ordering,
) -> u64 {
    if src_storage < 0x1000 {
        return crate::stdlib::empty_array_storage_ptr() as u64;
    }
    let count = rd64(src_storage + 16) as usize;
    if count == 0 {
        return crate::stdlib::empty_array_storage_ptr() as u64;
    }
    let stride = stride_of(elem_ty) as u64;
    let base = src_storage + 32;
    let mut indices: Vec<usize> = (0..count).collect();
    indices.sort_by(|&a, &b| cmp(base + a as u64 * stride, base + b as u64 * stride));
    let out = crate::stdlib::swift_allocate_uninitialized_array(count, elem_ty as *const c_void);
    let out_base = out.elem_ptr as u64;
    for (dst_i, src_i) in indices.into_iter().enumerate() {
        init_copy(elem_ty, out_base + dst_i as u64 * stride, base + src_i as u64 * stride);
    }
    out.array_storage as u64
}

/// Materializes any `Sequence` (e.g. `Set`, `Dictionary.Keys`, `ArraySlice`, lazy sequences)
/// via `Sequence.makeIterator()` + `IteratorProtocol.next()`, sorts the elements, and returns
/// a newly allocated Swift `Array<Element>` (+1).
fn sort_generic_sequence(
    seq_ptr: u64,
    seq_ty: u64,
    seq_wt: u64,
    cmp: impl Fn(u64, u64) -> Ordering,
) -> u64 {
    if seq_ptr < 0x1000 || seq_ty < 0x1000 || seq_wt < 0x1000 {
        return crate::stdlib::empty_array_storage_ptr() as u64;
    }
    let ext = crate::stdlib::external_stdlib();
    let (seq_tl, elem_tl, iter_tl, iter_tn) = if ext.seq_tl != 0 && ext.seq_elem_tl != 0 && ext.seq_iter_tl != 0 && ext.seq_iter_tn != 0 {
        (ext.seq_tl, ext.seq_elem_tl, ext.seq_iter_tl, ext.seq_iter_tn)
    } else {
        let tn = crate::stdlib_collections::requirement("_$sST8IteratorST_StTn") as u64;
        (
            tn.saturating_sub(8),
            crate::stdlib_collections::requirement("_$s7ElementSTTl") as u64,
            crate::stdlib_collections::requirement("_$s8IteratorSTTl") as u64,
            tn,
        )
    };
    let elem_ty = crate::metadata::swift_getAssociatedTypeWitness(
        0,
        seq_wt as *const c_void,
        seq_ty as *const c_void,
        seq_tl as *const c_void,
        elem_tl as *const c_void,
    )
    .value as u64;
    let iter_ty = crate::metadata::swift_getAssociatedTypeWitness(
        0,
        seq_wt as *const c_void,
        seq_ty as *const c_void,
        seq_tl as *const c_void,
        iter_tl as *const c_void,
    )
    .value as u64;
    if elem_ty < 0x1000 || iter_ty < 0x1000 {
        return crate::stdlib::empty_array_storage_ptr() as u64;
    }
    let iter_wt = crate::metadata::swift_getAssociatedConformanceWitness(
        seq_wt as *const c_void,
        seq_ty as *const c_void,
        iter_ty as *const c_void,
        seq_tl as *const c_void,
        iter_tn as *const c_void,
    ) as u64;
    let make_iter_fn = rd64(seq_wt + 8 * slot("_$sST12makeIterator0B0QzyFTq") as u64);
    let next_fn = if iter_wt >= 0x1000 {
        rd64(iter_wt + 8 * slot("_$sSt4next7ElementQzSgyFTq") as u64)
    } else {
        0
    };
    if make_iter_fn < 0x1000 || next_fn < 0x1000 {
        return crate::stdlib::empty_array_storage_ptr() as u64;
    }
    // `Sequence.makeIterator()` is `__consuming` (+1 owned `self`), so hand it a copy of
    // `seq_ptr` whose ownership moves into `iter_buf` and is released when `iter_buf` is destroyed.
    let seq_copy = alloc(size_of(seq_ty).max(8), align_mask_of(seq_ty).max(7));
    init_copy(seq_ty, seq_copy, seq_ptr);
    let iter_buf = alloc(size_of(iter_ty).max(8), align_mask_of(iter_ty).max(7));
    call(make_iter_fn, seq_copy, iter_buf, &[seq_ty, seq_wt]);
    dealloc(seq_copy);

    let opt_ty = optional_of(elem_ty);
    let opt_buf = alloc(size_of(opt_ty).max(size_of(elem_ty)).max(8), align_mask_of(opt_ty).max(7));
    let elem_sz = size_of(elem_ty).max(1);
    let elem_align = align_mask_of(elem_ty).max(7);
    let mut items: Vec<u64> = Vec::new();
    for _ in 0..1_000_000 {
        call(next_fn, iter_buf, opt_buf, &[iter_ty, iter_wt]);
        if is_nil(elem_ty, opt_buf) {
            break;
        }
        let slot_buf = alloc(elem_sz, elem_align);
        init_take(elem_ty, slot_buf, opt_buf);
        items.push(slot_buf);
    }
    dealloc(opt_buf);
    destroy(iter_ty, iter_buf);
    dealloc(iter_buf);

    if items.is_empty() {
        return crate::stdlib::empty_array_storage_ptr() as u64;
    }
    items.sort_by(|&a, &b| cmp(a, b));
    let stride = stride_of(elem_ty) as u64;
    let out = crate::stdlib::swift_allocate_uninitialized_array(items.len(), elem_ty as *const c_void);
    let out_base = out.elem_ptr as u64;
    for (dst_i, ptr) in items.into_iter().enumerate() {
        init_take(elem_ty, out_base + dst_i as u64 * stride, ptr);
        dealloc(ptr);
    }
    out.array_storage as u64
}

// Sequence.sorted(using comparator: Comparator) -> [Element]
// f.self_ = &Self, arg0 = &comparator, arg1 = Self.Type, arg2 = Comparator.Type, arg3 = Self: Sequence, arg4 = Comparator: SortComparator
extern "C" fn body_seq_sorted_one(f: &mut SwiftFrame) {
    let comp_ptr = f.arg(0);
    let seq_ty = f.arg(1);
    let comp_ty = f.arg(2);
    let seq_wt = f.arg(3);
    let comp_wt = f.arg(4);
    let cmp = |a: u64, b: u64| invoke_comparator(comp_ptr, comp_ty, comp_wt, a, b);
    if is_array_type(seq_ty) && f.self_ >= 0x1000 {
        let elem_ty = generic_arg(seq_ty, 0);
        let storage = rd64(f.self_);
        f.ret1(sort_array_storage(storage, elem_ty, cmp));
        return;
    }
    f.ret1(sort_generic_sequence(f.self_, seq_ty, seq_wt, cmp));
}
crate::swift_entry!(obuntu_aot_seq_sorted_one, body_seq_sorted_one);

// Sequence.sorted(using comparators: S) -> [Element]
// f.self_ = &Self, arg0 = &comparators, arg1 = Self.Type, arg2 = S.Type, arg3 = Comp.Type, arg4 = Self: Sequence, arg5 = S: Sequence, stack[0] = Comp: SortComparator
extern "C" fn body_seq_sorted_many(f: &mut SwiftFrame) {
    let comps_ptr = f.arg(0);
    let seq_ty = f.arg(1);
    let comps_seq_ty = f.arg(2);
    let comp_ty = f.arg(3);
    let seq_wt = f.arg(4);
    let comp_wt = f.arg(6);
    let (comp_storage, comp_count, comp_stride) = if is_array_type(comps_seq_ty) && comps_ptr >= 0x1000 {
        let cs = rd64(comps_ptr);
        let cnt = if cs >= 0x1000 { rd64(cs + 16) as usize } else { 0 };
        (cs, cnt, stride_of(comp_ty) as u64)
    } else {
        (0, 0, 0)
    };
    let cmp = |a: u64, b: u64| {
        for i in 0..comp_count {
            let cp = comp_storage + 32 + i as u64 * comp_stride;
            let o = invoke_comparator(cp, comp_ty, comp_wt, a, b);
            if o != Ordering::Equal {
                return o;
            }
        }
        Ordering::Equal
    };
    if is_array_type(seq_ty) && f.self_ >= 0x1000 {
        let elem_ty = generic_arg(seq_ty, 0);
        let storage = rd64(f.self_);
        f.ret1(sort_array_storage(storage, elem_ty, cmp));
        return;
    }
    f.ret1(sort_generic_sequence(f.self_, seq_ty, seq_wt, cmp));
}
crate::swift_entry!(obuntu_aot_seq_sorted_many, body_seq_sorted_many);

// MutableCollection.sort(using comparator: Comparator)
// f.self_ = &mut Self, arg0 = &comparator, arg1 = Self.Type, arg2 = Comparator.Type, ...
extern "C" fn body_mut_sort_one(f: &mut SwiftFrame) {
    let comp_ptr = f.arg(0);
    let seq_ty = f.arg(1);
    let comp_ty = f.arg(2);
    // arg3 = Self: MutableCollection, arg4 = Self: RandomAccessCollection, arg5 = Comparator: SortComparator
    let comp_wt = f.arg(5);
    if is_array_type(seq_ty) && f.self_ >= 0x1000 {
        let elem_ty = generic_arg(seq_ty, 0);
        let old = rd64(f.self_);
        let sorted = sort_array_storage(old, elem_ty, |a, b| {
            invoke_comparator(comp_ptr, comp_ty, comp_wt, a, b)
        });
        wr64(f.self_, sorted);
        release(old);
    }
}
crate::swift_entry!(obuntu_aot_mut_sort_one, body_mut_sort_one);

// MutableCollection.sort(using comparators: S)
extern "C" fn body_mut_sort_many(f: &mut SwiftFrame) {
    let comps_ptr = f.arg(0);
    let seq_ty = f.arg(1);
    let comps_seq_ty = f.arg(2);
    let comp_ty = f.arg(3);
    let comp_wt = f.arg(7);
    if is_array_type(seq_ty) && f.self_ >= 0x1000 {
        let elem_ty = generic_arg(seq_ty, 0);
        let old = rd64(f.self_);
        let (comp_storage, comp_count, comp_stride) = if is_array_type(comps_seq_ty) && comps_ptr >= 0x1000 {
            let cs = rd64(comps_ptr);
            let cnt = if cs >= 0x1000 { rd64(cs + 16) as usize } else { 0 };
            (cs, cnt, stride_of(comp_ty) as u64)
        } else {
            (0, 0, 0)
        };
        let sorted = sort_array_storage(old, elem_ty, |a, b| {
            for i in 0..comp_count {
                let cp = comp_storage + 32 + i as u64 * comp_stride;
                let o = invoke_comparator(cp, comp_ty, comp_wt, a, b);
                if o != Ordering::Equal {
                    return o;
                }
            }
            Ordering::Equal
        });
        wr64(f.self_, sorted);
        release(old);
    }
}
crate::swift_entry!(obuntu_aot_mut_sort_many, body_mut_sort_many);

// Sequence<SortComparator>.compare(_:_:) -> NSComparisonResult
extern "C" fn body_seq_compare(f: &mut SwiftFrame) {
    let lhs = f.arg(0);
    let rhs = f.arg(1);
    let seq_ty = f.arg(2);
    let comp_ty = f.arg(3);
    let comp_wt = f.arg(5);
    if is_array_type(seq_ty) && f.self_ >= 0x1000 {
        let cs = rd64(f.self_);
        let cnt = if cs >= 0x1000 { rd64(cs + 16) as usize } else { 0 };
        let stride = stride_of(comp_ty) as u64;
        for i in 0..cnt {
            let cp = cs + 32 + i as u64 * stride;
            let o = invoke_comparator(cp, comp_ty, comp_wt, lhs, rhs);
            if o != Ordering::Equal {
                f.ret1(ordering_to_ns(o, false));
                return;
            }
        }
    }
    f.ret1(SAME);
}
crate::swift_entry!(obuntu_aot_seq_compare, body_seq_compare);

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let t = types();

    // SortOrder
    syms.insert("_$s10Foundation9SortOrderOMn", t.sort_order_desc as usize);
    syms.insert("_$s10Foundation9SortOrderON", t.sort_order_meta as usize);
    syms.insert("_$s10Foundation9SortOrderO2eeoiySbAC_ACtFZ", crate::swift_entry_addr!(obuntu_aot_sort_order_eq));
    syms.insert("_$s10Foundation9SortOrderO4hash4intoys6HasherVz_tF", crate::swift_entry_addr!(obuntu_aot_sort_order_hash_into));

    // SortComparator protocol
    syms.insert("_$s10Foundation14SortComparatorMp", t.sort_comp_mp as usize);
    syms.insert("_$s10Foundation14SortComparatorPSHTb", t.sort_comp_sh_tb as usize);
    syms.insert("_$s8Compared10Foundation14SortComparatorPTl", t.sort_comp_compared_tl as usize);
    syms.insert("_$s10Foundation14SortComparatorP7compareySo18NSComparisonResultV8ComparedQz_AHtFTq", t.sort_comp_compare_tq as usize);
    syms.insert("_$s10Foundation14SortComparatorP5orderAA0B5OrderOvgTq", t.sort_comp_order_get_tq as usize);
    syms.insert("_$s10Foundation14SortComparatorP5orderAA0B5OrderOvsTq", t.sort_comp_order_set_tq as usize);
    syms.insert("_$s10Foundation14SortComparatorP5orderAA0B5OrderOvMTq", t.sort_comp_order_mod_tq as usize);

    // String.Comparator & String.StandardComparator
    syms.insert("_$sSS10FoundationE10ComparatorVMa", ma_str_comp as *const () as usize);
    syms.insert("_$sSS10FoundationE10ComparatorVMn", t.str_comp_desc as usize);
    syms.insert("_$sSS10FoundationE10ComparatorVN", t.str_comp_meta as usize);
    syms.insert("_$sSS10FoundationE10ComparatorVAA04SortB0AAMc", t.str_comp_sc_mc as usize);
    syms.insert("_$s10Foundation14SortComparatorPAASSAAE0C0VRszrlE17localizedStandardAEvgZ", crate::swift_entry_addr!(obuntu_aot_str_comp_localized_std));
    syms.insert("_$s10Foundation14SortComparatorPAASSAAE0C0VRszrlE9localizedAEvgZ", crate::swift_entry_addr!(obuntu_aot_str_comp_localized));

    syms.insert("_$sSS10FoundationE18StandardComparatorVMa", ma_str_std_comp as *const () as usize);
    syms.insert("_$sSS10FoundationE18StandardComparatorVMn", t.str_std_comp_desc as usize);
    syms.insert("_$sSS10FoundationE18StandardComparatorVN", t.str_std_comp_meta as usize);
    syms.insert("_$sSS10FoundationE18StandardComparatorVAA04SortB0AAMc", t.str_std_comp_sc_mc as usize);
    syms.insert("_$sSS10FoundationE18StandardComparatorV09localizedB0ACvgZ", crate::swift_entry_addr!(obuntu_aot_str_comp_localized_std));

    // KeyPathComparator
    syms.insert("_$s10Foundation17KeyPathComparatorVMa", ma_kp_comp as *const () as usize);
    syms.insert("_$s10Foundation17KeyPathComparatorVMn", t.kp_comp_desc as usize);
    syms.insert("_$s10Foundation17KeyPathComparatorVyxGAA04SortD0AAMc", t.kp_comp_sc_mc as usize);
    syms.insert("_$s10Foundation17KeyPathComparatorVyxGSQAAMc", t.kp_comp_sq_mc as usize);
    syms.insert("_$s10Foundation17KeyPathComparatorV_5orderACyxGs0bC0Cyxqd__G_AA9SortOrderOtcSLRd__lufC", crate::swift_entry_addr!(obuntu_aot_kp_comp_init_order));
    syms.insert("_$s10Foundation17KeyPathComparatorV_5orderACyxGs0bC0Cyxqd__SgG_AA9SortOrderOtcSLRd__lufC", crate::swift_entry_addr!(obuntu_aot_kp_comp_init_order));
    syms.insert("_$s10Foundation17KeyPathComparatorV_10comparatorACyxGs0bC0Cyxqd__G_qd_0_tc8ComparedQyd_0_Rsd__AA04SortD0Rd_0_r0_lufC", crate::swift_entry_addr!(obuntu_aot_kp_comp_init_inner));

    // Sequence.sorted(using:) / MutableCollection.sort(using:) / Sequence.compare(_:_:)
    syms.insert("_$sST10FoundationE6sorted5usingSay7ElementQzGqd___tAA14SortComparatorRd__8ComparedQyd__AERSlF", crate::swift_entry_addr!(obuntu_aot_seq_sorted_one));
    syms.insert("_$sST10FoundationE6sorted5usingSay7ElementQzGqd___tSTRd__AA14SortComparatorRd_0_ADQyd__Rsd_0_8ComparedQyd_0_AERSr0_lF", crate::swift_entry_addr!(obuntu_aot_seq_sorted_many));
    syms.insert("_$sSM10FoundationSkRzrlE4sort5usingyqd___tAA14SortComparatorRd__8ComparedQyd__7ElementSTRtzlF", crate::swift_entry_addr!(obuntu_aot_mut_sort_one));
    syms.insert("_$sSM10FoundationSkRzrlE4sort5usingyqd___tSTRd__AA14SortComparatorRd_0_7ElementQyd__Rsd_0_8ComparedQyd_0_AESTRtzr0_lF", crate::swift_entry_addr!(obuntu_aot_mut_sort_many));
    syms.insert("_$sST10FoundationE7compareySo18NSComparisonResultV8ComparedQyd___AFtAA14SortComparatorRd__7ElementQzRsd__lF", crate::swift_entry_addr!(obuntu_aot_seq_compare));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn localized_standard_sorts_strings_naturally() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        let str_md = known_type("SS");
        let arr_md = array_of(str_md);
        let items = ["file10", "file2", "File1"];
        let alloc_arr = crate::stdlib::swift_allocate_uninitialized_array(items.len(), str_md as *const c_void);
        for (i, s) in items.iter().enumerate() {
            let sw = SwiftString::from_bytes(s.as_bytes());
            let dst = alloc_arr.elem_ptr as u64 + i as u64 * 16;
            wr64(dst, sw.count_and_flags);
            wr64(dst + 8, sw.object);
        }
        let mut storage = alloc_arr.array_storage as u64;
        let mut comp = [0u64; 2];
        call(
            syms["_$s10Foundation14SortComparatorPAASSAAE0C0VRszrlE17localizedStandardAEvgZ"] as u64,
            0,
            comp.as_mut_ptr() as u64,
            &[],
        );
        let comp_ty = types().str_comp_meta;
        let comp_wt = conforms(comp_ty, types().sort_comp_mp);
        assert_ne!(comp_wt, 0);
        let sorted = call(
            syms["_$sST10FoundationE6sorted5usingSay7ElementQzGqd___tAA14SortComparatorRd__8ComparedQyd__AERSlF"] as u64,
            &raw mut storage as u64,
            0,
            &[comp.as_ptr() as u64, arr_md, comp_ty, 0, comp_wt],
        )
        .ints[0];
        assert_eq!(rd64(sorted + 16), 3);
        let got: Vec<String> = (0..3).map(|i| read_swift_string(sorted + 32 + i * 16)).collect();
        assert_eq!(got, vec!["File1", "file2", "file10"]);
    }
}
