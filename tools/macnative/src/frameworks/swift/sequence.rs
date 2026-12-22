//! Generic `Sequence` algorithms (`flatMap`, `reduce`, `sorted(by:)`...), `Array`/`Set` built from any
//! sequence, and `AnySequence` / `AnyIterator`.
//!
//! The elements of any sequence are visited by [`for_each`]: standard collections directly, other
//! types through their `Sequence` and `IteratorProtocol` witness tables.
//!
//! Calling convention of `Sequence` extension methods: formal arguments, then `Self`, the method's
//! own generic parameters, and the witness tables; values of generic type are passed by address.

#![allow(non_snake_case)]

use super::abi::{self, rd64, wr64, Frame};
use super::{conformance, desc, generic, heap, metadata, overlays, protocols, stdlib, string_ext};
use std::cmp::Ordering;
use std::sync::OnceLock;

// ---------------------------------------------------------------- scratch values

/// An uninitialized buffer for one value of type `ty`.
pub(crate) struct Slot {
    pub(crate) p: u64,
    pub(crate) ty: u64,
}
impl Slot {
    pub(crate) fn new(ty: u64) -> Slot {
        Slot { p: heap::swift_slowAlloc(metadata::size_of(ty).max(16) + 8, metadata::align_mask_of(ty).max(15)), ty }
    }
    pub(crate) fn copy_of(ty: u64, from: u64) -> Slot {
        let s = Slot::new(ty);
        metadata::vwt_init_with_copy(ty, s.p, from);
        s
    }
    pub(crate) fn free(self) {
        heap::swift_slowDealloc(self.p, 0, 0);
    }
    pub(crate) fn destroy(self) {
        metadata::vwt_destroy(self.ty, self.p);
        self.free();
    }
}

/// Values on their way into an array.
pub(crate) struct Values {
    pub(crate) ty: u64,
    pub(crate) slots: Vec<Slot>,
}
impl Values {
    pub(crate) fn new(ty: u64) -> Values {
        Values { ty, slots: Vec::new() }
    }
    pub(crate) fn push_copy(&mut self, from: u64) {
        self.slots.push(Slot::copy_of(self.ty, from));
    }
    /// `[Element]` storage holding the values, +1.
    pub(crate) fn into_array(self) -> u64 {
        let n = self.slots.len();
        let (storage, mut at) = stdlib::alloc_array_storage(self.ty, n, n);
        for s in self.slots {
            metadata::vwt_init_with_take(self.ty, at, s.p);
            at += metadata::stride_of(self.ty) as u64;
            s.free();
        }
        storage
    }
    pub(crate) fn destroy(self) {
        self.slots.into_iter().for_each(|s| s.destroy());
    }
}

// ---------------------------------------------------------------- witness access

pub(crate) fn witness(table: u64, protocol: u64, requirement: &str) -> u64 {
    let r = protocols::requirement(requirement).unwrap_or(0);
    rd64(table + (r - desc::protocol_requirements_base(protocol)))
}

/// `Element` of a sequence type.
pub(crate) fn element_type(ty: u64, table: u64) -> u64 {
    let d = generic::descriptor_of(ty);
    let arg = |i: u64| rd64(generic::generic_args_ptr(ty) + 8 * i);
    if is_contiguous(d) || d == stdlib::desc_set() || ["ArraySlice", "CollectionOfOne", "AnySequence", "Range", "ClosedRange", "Repeated", "ReversedCollection"].contains(&swift_name(d).as_str()) {
        let a = arg(0);
        return if swift_name(d) == "ReversedCollection" { element_type(a, conformance::swift_conformsToProtocol2(a, stdlib::proto_sequence())) } else { a };
    }
    if d == stdlib::desc_dictionary() {
        return metadata::tuple_metadata(&[arg(0), arg(1)], 0);
    }
    if ty == stdlib::md_string() || ty == stdlib::md_substring() {
        return stdlib::md_character();
    }
    let p = stdlib::proto_sequence();
    conformance::swift_getAssociatedTypeWitness(0, table, ty, desc::protocol_requirements_base(p), protocols::requirement("_$s7ElementSTTl").unwrap()).value
}

fn is_contiguous(d: u64) -> bool {
    d == stdlib::desc_array() || d == stdlib::desc_contiguous_array() || swift_name(d) == "ContiguousArray"
}
/// Name of a Swift module type, empty for others.
fn swift_name(d: u64) -> String {
    if d == 0 {
        return String::new();
    }
    let m = desc::module_of(d);
    if m != 0 && desc::name(m) == "Swift" { desc::name(d) } else { String::new() }
}

/// Elements of an array storage word: calls `f` until it returns false.
fn each_stored(storage: u64, ty: u64, f: &mut dyn FnMut(u64) -> bool) -> bool {
    if heap::bridge_is_objc(storage) {
        let native = overlays::bridge_nsarray_to_array(heap::bridge_pointer(storage), ty);
        let r = each_stored(native, ty, f);
        heap::swift_release(native);
        return r;
    }
    let s = heap::bridge_pointer(storage);
    let first = stdlib::array_storage_elems(s, ty);
    (0..rd64(s + 16)).all(|i| f(first + i * metadata::stride_of(ty) as u64))
}

/// Visit the elements of the sequence at `p`, passing each by address, until `f` returns false.
pub(crate) fn for_each(p: u64, ty: u64, table: u64, f: &mut dyn FnMut(u64) -> bool) {
    let d = generic::descriptor_of(ty);
    let arg = |i: u64| rd64(generic::generic_args_ptr(ty) + 8 * i);
    if is_contiguous(d) {
        each_stored(rd64(p), arg(0), f);
        return;
    }
    if d == stdlib::desc_set() || d == stdlib::desc_dictionary() {
        return each_hashed(rd64(p), ty, d == stdlib::desc_set(), f);
    }
    if let Some(s) = string_ext::string_protocol(p, ty) {
        let mut at = 0;
        while at < s.len() {
            let end = string_ext::cluster_end(&s, at);
            let (w0, w1) = stdlib::rust_to_string(&s[at..end]);
            let c = [w0, w1];
            let go = f(c.as_ptr() as u64);
            stdlib::string_release(w0, w1);
            if !go {
                return;
            }
            at = end;
        }
        return;
    }
    match swift_name(d).as_str() {
        "ArraySlice" => {
            // _SliceBuffer { owner, subscriptBaseAddress, startIndex, endIndexAndFlags }
            let (owner, base, lo, hi_flags) = (rd64(p), rd64(p + 8), rd64(p + 16), rd64(p + 24));
            let hi = hi_flags >> 1;
            if lo < hi {
                let elem = arg(0);
                let stride = metadata::stride_of(elem) as u64;
                if base >= 0x1000 && ((hi_flags & 1) != 0 || !heap::bridge_is_objc(owner)) {
                    (lo..hi).all(|i| f(base + i * stride));
                } else if owner >= 0x1000 && heap::bridge_is_objc(owner) {
                    let native = overlays::bridge_nsarray_to_array(heap::bridge_pointer(owner), elem);
                    let s = heap::bridge_pointer(native);
                    let count = rd64(s + 16);
                    let first = stdlib::array_storage_elems(s, elem);
                    (lo..hi.min(count)).all(|i| f(first + i * stride));
                    heap::swift_release(native);
                }
            }
        }
        "CollectionOfOne" => {
            f(p);
        }
        "Repeated" => {
            // { count, repeatedValue }
            let v = p + ((8 + metadata::align_mask_of(arg(0)) as u64) & !(metadata::align_mask_of(arg(0)) as u64));
            (0..rd64(p)).all(|_| f(v));
        }
        "AnySequence" => {
            each_stored(rd64(rd64(p) + BOX_ARRAY), arg(0), f);
        }
        "Range" | "ClosedRange" if protocols::integer(arg(0)).is_some() => {
            let t = arg(0);
            let (bits, signed) = protocols::integer(t).unwrap();
            let lo = protocols::load_int(p, bits / 8, signed);
            let hi = protocols::load_int(p + bits as u64 / 8, bits / 8, signed) + (swift_name(d) == "ClosedRange") as i128;
            let mut v = 0u64;
            let at = &mut v as *mut u64 as u64;
            let mut i = lo;
            while i < hi {
                protocols::store_int(at, i, bits / 8, signed);
                if !f(at) {
                    break;
                }
                i += 1;
            }
        }
        "ReversedCollection" => {
            let base = arg(0);
            let t = conformance::swift_conformsToProtocol2(base, stdlib::proto_sequence());
            let mut v = Values::new(element_type(base, t));
            for_each(p, base, t, &mut |e| {
                v.push_copy(e);
                true
            });
            let _ = v.slots.iter().rev().all(|s| f(s.p));
            v.destroy();
        }
        _ => each_by_witness(p, ty, table, f),
    }
}

fn each_hashed(raw: u64, ty: u64, is_set: bool, f: &mut dyn FnMut(u64) -> bool) {
    let arg = |i: u64| rd64(generic::generic_args_ptr(ty) + 8 * i);
    if heap::bridge_is_objc(raw) {
        let o = heap::bridge_pointer(raw);
        let native = if is_set { overlays::bridge_nsset_to_set(o, arg(0)) } else { overlays::bridge_nsdict_to_dict(o, arg(0), arg(1)) };
        each_hashed(native, ty, is_set, f);
        heap::swift_release(native);
        return;
    }
    let buckets = 1u64 << abi::rd8(raw + 32);
    let (keys, values) = (rd64(raw + 48), rd64(raw + 56));
    if keys == 0 {
        return;
    }
    let pair = (!is_set).then(|| metadata::tuple_metadata(&[arg(0), arg(1)], 0));
    for b in 0..buckets {
        if rd64(raw + 64 + (b / 64) * 8) >> (b % 64) & 1 == 0 {
            continue;
        }
        let k = keys + b * metadata::stride_of(arg(0)) as u64;
        let go = match pair {
            None => f(k),
            Some(t) => {
                let s = Slot::new(t);
                metadata::vwt_init_with_copy(arg(0), s.p, k);
                metadata::vwt_init_with_copy(arg(1), s.p + metadata::tuple_elt(t, 1).1 as u64, values + b * metadata::stride_of(arg(1)) as u64);
                let go = f(s.p);
                s.destroy();
                go
            }
        };
        if !go {
            return;
        }
    }
}

fn each_by_witness(p: u64, ty: u64, table: u64, f: &mut dyn FnMut(u64) -> bool) {
    let (seq, iter) = (stdlib::proto_sequence(), stdlib::proto_iterator());
    let base = desc::protocol_requirements_base(seq);
    let it_ty = conformance::swift_getAssociatedTypeWitness(0, table, ty, base, protocols::requirement("_$s8IteratorSTTl").unwrap()).value;
    let make = witness(table, seq, "_$sST12makeIterator0B0QzyFTq");
    let missing = |what: &str, t: u64| -> ! { abi::fatal(&format!("{} has no {what} witness", generic::type_name(t, true))) };
    if it_ty == 0 || make == 0 {
        missing("Sequence", ty);
    }
    let it_table = conformance::swift_getAssociatedConformanceWitness(table, ty, it_ty, base, protocols::requirement("_$sST8IteratorST_StTn").unwrap());
    let next = if it_table != 0 { witness(it_table, iter, "_$sSt4next7ElementQzSgyFTq") } else { 0 };
    if next == 0 {
        missing("IteratorProtocol.next", it_ty);
    }
    let element = element_type(ty, table);
    // makeIterator() consumes the sequence
    let own = Slot::copy_of(ty, p);
    let it = Slot::new(it_ty);
    let mut c = abi::SwiftCall { func: make, self_: own.p, indirect: it.p, ..Default::default() };
    c.gpr[..2].copy_from_slice(&[ty, table]);
    abi::invoke(&mut c);
    own.free();
    loop {
        let e = Slot::new(element);
        let mut c = abi::SwiftCall { func: next, self_: it.p, indirect: e.p, ..Default::default() };
        c.gpr[..2].copy_from_slice(&[it_ty, it_table]);
        abi::invoke(&mut c);
        if metadata::vwt_get_tag_sp(element, e.p, 1) != 0 {
            e.free();
            break;
        }
        let go = f(e.p);
        e.destroy();
        if !go {
            break;
        }
    }
    it.destroy();
}

// ---------------------------------------------------------------- closures

/// Call a closure with arguments by address; `Err` carries what it threw.
pub(crate) fn call(func: u64, context: u64, args: &[u64], out: u64) -> Result<u64, u64> {
    let mut c = abi::SwiftCall { func, self_: context, indirect: out, ..Default::default() };
    c.gpr[..args.len()].copy_from_slice(args);
    abi::invoke(&mut c);
    if c.error != 0 { Err(c.error) } else { Ok(c.ret[0]) }
}

/// Visit self's elements with a throwing body; the thrown error, if any, goes to the caller.
fn visit(f: &mut Frame, ty: u64, table: u64, body: &mut dyn FnMut(u64) -> Result<bool, u64>) {
    let mut error = 0;
    for_each(f.self_, ty, table, &mut |e| match body(e) {
        Ok(go) => go,
        Err(x) => {
            error = x;
            false
        }
    });
    f.error = error;
}

pub(crate) fn store_optional(out: u64, ty: u64, value: Option<Slot>) {
    match value {
        Some(s) => {
            metadata::vwt_init_with_take(ty, out, s.p);
            metadata::vwt_store_tag_sp(ty, out, 0, 1);
            s.free();
        }
        None => metadata::vwt_store_tag_sp(ty, out, 1, 1),
    }
}

// ---------------------------------------------------------------- algorithms

// flatMap<S: Sequence>(_ transform: (Element) throws -> S) rethrows -> [S.Element]
extern "C" fn body_flat_map(f: &mut Frame) {
    let (func, context, ty, segment, table, segment_table) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4), f.arg(5));
    let mut out = Values::new(element_type(segment, segment_table));
    visit(f, ty, table, &mut |e| {
        let s = Slot::new(segment);
        if let Err(x) = call(func, context, &[e], s.p) {
            s.free();
            return Err(x);
        }
        for_each(s.p, segment, segment_table, &mut |v| {
            out.push_copy(v);
            true
        });
        s.destroy();
        Ok(true)
    });
    finish_array(f, out);
}
crate::swift_entry!(obuntu_seq_flat_map, body_flat_map);

pub(crate) fn finish_array(f: &mut Frame, v: Values) {
    if f.error != 0 {
        v.destroy();
    } else {
        f.ret1(v.into_array());
    }
}

// compactMap<R>(_ transform: (Element) throws -> R?) rethrows -> [R]
extern "C" fn body_compact_map(f: &mut Frame) {
    let (func, context, ty, result, table) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4));
    let mut out = Values::new(result);
    visit(f, ty, table, &mut |e| {
        let s = Slot::new(result);
        let r = call(func, context, &[e], s.p);
        if r.is_ok() && metadata::vwt_get_tag_sp(result, s.p, 1) == 0 {
            out.slots.push(s);
        } else {
            s.free();
        }
        r.map(|_| true)
    });
    finish_array(f, out);
}
crate::swift_entry!(obuntu_seq_compact_map, body_compact_map);

// filter(_:) -> [Element]
extern "C" fn body_filter(f: &mut Frame) {
    let (func, context, ty, table) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let mut out = Values::new(element_type(ty, table));
    visit(f, ty, table, &mut |e| {
        if call(func, context, &[e], 0)? & 1 != 0 {
            out.push_copy(e);
        }
        Ok(true)
    });
    finish_array(f, out);
}
crate::swift_entry!(obuntu_seq_filter, body_filter);

// reduce<R>(_ initial: R, _ next: (R, Element) throws -> R) rethrows -> R
extern "C" fn body_reduce(f: &mut Frame) {
    let (initial, func, context, ty, result, table) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4), f.arg(5));
    let mut acc = Slot::copy_of(result, initial);
    visit(f, ty, table, &mut |e| {
        let next = Slot::new(result);
        match call(func, context, &[acc.p, e], next.p) {
            Ok(_) => {
                std::mem::replace(&mut acc, next).destroy();
                Ok(true)
            }
            Err(x) => {
                next.free();
                Err(x)
            }
        }
    });
    finish_value(f, acc);
}
crate::swift_entry!(obuntu_seq_reduce, body_reduce);

// reduce<R>(into: __owned R, _ update: (inout R, Element) throws -> ()) rethrows -> R
extern "C" fn body_reduce_into(f: &mut Frame) {
    let (initial, func, context, ty, result, table) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4), f.arg(5));
    let acc = Slot::new(result);
    metadata::vwt_init_with_take(result, acc.p, initial);
    let p = acc.p;
    visit(f, ty, table, &mut |e| call(func, context, &[p, e], 0).map(|_| true));
    finish_value(f, acc);
}
crate::swift_entry!(obuntu_seq_reduce_into, body_reduce_into);

pub(crate) fn finish_value(f: &mut Frame, v: Slot) {
    if f.error != 0 {
        v.destroy();
    } else {
        metadata::vwt_init_with_take(v.ty, f.indirect, v.p);
        v.free();
    }
}

// contains(where:) / allSatisfy(_:): stop at the first element whose answer is STOP
extern "C" fn body_search<const STOP: u64>(f: &mut Frame) {
    let (func, context, ty, table) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let mut result = STOP ^ 1;
    visit(f, ty, table, &mut |e| {
        if call(func, context, &[e], 0)? & 1 == STOP {
            result = STOP;
            return Ok(false);
        }
        Ok(true)
    });
    f.ret1(result);
}
crate::swift_entry!(obuntu_seq_contains_where, body_search::<1>);
crate::swift_entry!(obuntu_seq_all_satisfy, body_search::<0>);

// contains(_ element: Element) where Element: Equatable
extern "C" fn body_contains(f: &mut Frame) {
    let (wanted, ty, table, equatable) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let element = element_type(ty, table);
    let mut found = false;
    for_each(f.self_, ty, table, &mut |e| {
        found = equal(e, wanted, element, equatable);
        !found
    });
    f.ret1(found as u64);
}
crate::swift_entry!(obuntu_seq_contains, body_contains);

pub(crate) fn equal(a: u64, b: u64, ty: u64, equatable: u64) -> bool {
    abi::call_self(rd64(equatable + 8), ty, &[a, b, ty, equatable]).0 & 1 != 0
}

// first(where:) -> Element?
extern "C" fn body_first_where(f: &mut Frame) {
    let (func, context, ty, table) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let element = element_type(ty, table);
    let mut found = None;
    visit(f, ty, table, &mut |e| {
        if call(func, context, &[e], 0)? & 1 != 0 {
            found = Some(Slot::copy_of(element, e));
            return Ok(false);
        }
        Ok(true)
    });
    if f.error == 0 {
        store_optional(f.indirect, element, found);
    }
}
crate::swift_entry!(obuntu_seq_first_where, body_first_where);

// forEach(_:)
extern "C" fn body_for_each(f: &mut Frame) {
    let (func, context, ty, table) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    visit(f, ty, table, &mut |e| call(func, context, &[e], 0).map(|_| true));
}
crate::swift_entry!(obuntu_seq_for_each, body_for_each);

pub(crate) fn collect(p: u64, ty: u64, table: u64) -> Values {
    let mut v = Values::new(element_type(ty, table));
    for_each(p, ty, table, &mut |e| {
        v.push_copy(e);
        true
    });
    v
}

/// Stable sort by `less`, which may throw.
pub(crate) fn sort(v: &mut Values, less: &mut dyn FnMut(u64, u64) -> Result<bool, u64>) -> u64 {
    let mut error = 0;
    v.slots.sort_by(|a, b| {
        if error != 0 {
            return Ordering::Equal;
        }
        let mut ask = |x: u64, y: u64| less(x, y).unwrap_or_else(|e| {
            error = e;
            false
        });
        if ask(a.p, b.p) {
            Ordering::Less
        } else if ask(b.p, a.p) {
            Ordering::Greater
        } else {
            Ordering::Equal
        }
    });
    error
}

// sorted(by: (Element, Element) throws -> Bool) rethrows -> [Element]
extern "C" fn body_sorted_by(f: &mut Frame) {
    let (func, context) = (f.arg(0), f.arg(1));
    let mut v = collect(f.self_, f.arg(2), f.arg(3));
    f.error = sort(&mut v, &mut |a, b| call(func, context, &[a, b], 0).map(|r| r & 1 != 0));
    finish_array(f, v);
}
crate::swift_entry!(obuntu_seq_sorted_by, body_sorted_by);

pub(crate) fn less_than(a: u64, b: u64, ty: u64, comparable: u64) -> bool {
    let lt = witness(comparable, stdlib::proto_comparable(), "_$sSL1loiySbx_xtFZTq");
    abi::call_self(lt, ty, &[a, b, ty, comparable]).0 & 1 != 0
}

// sorted() where Element: Comparable
extern "C" fn body_sorted(f: &mut Frame) {
    let comparable = f.arg(2);
    let mut v = collect(f.self_, f.arg(0), f.arg(1));
    let ty = v.ty;
    sort(&mut v, &mut |a, b| Ok(less_than(a, b, ty, comparable)));
    f.ret1(v.into_array());
}
crate::swift_entry!(obuntu_seq_sorted, body_sorted);

/// `min(by:)` (MAX = false) and `max(by:)`: the first smallest, the last largest.
extern "C" fn body_extreme_by<const MAX: bool>(f: &mut Frame) {
    let (func, context, ty, table) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let element = element_type(ty, table);
    let mut best: Option<Slot> = None;
    visit(f, ty, table, &mut |e| {
        let better = match &best {
            None => true,
            Some(b) if MAX => call(func, context, &[e, b.p], 0)? & 1 == 0,
            Some(b) => call(func, context, &[e, b.p], 0)? & 1 != 0,
        };
        if better {
            if let Some(old) = best.replace(Slot::copy_of(element, e)) {
                old.destroy();
            }
        }
        Ok(true)
    });
    if f.error == 0 {
        store_optional(f.indirect, element, best);
    }
}
crate::swift_entry!(obuntu_seq_min_by, body_extreme_by::<false>);
crate::swift_entry!(obuntu_seq_max_by, body_extreme_by::<true>);

// min() / max() where Element: Comparable
extern "C" fn body_extreme<const MAX: bool>(f: &mut Frame) {
    let (ty, table, comparable) = (f.arg(0), f.arg(1), f.arg(2));
    let element = element_type(ty, table);
    let mut best: Option<Slot> = None;
    for_each(f.self_, ty, table, &mut |e| {
        let better = match &best {
            None => true,
            Some(b) if MAX => !less_than(e, b.p, element, comparable),
            Some(b) => less_than(e, b.p, element, comparable),
        };
        if better {
            if let Some(old) = best.replace(Slot::copy_of(element, e)) {
                old.destroy();
            }
        }
        true
    });
    store_optional(f.indirect, element, best);
}
crate::swift_entry!(obuntu_seq_min, body_extreme::<false>);
crate::swift_entry!(obuntu_seq_max, body_extreme::<true>);

// reversed() -> [Element]
extern "C" fn body_reversed(f: &mut Frame) {
    let mut v = collect(f.self_, f.arg(0), f.arg(1));
    v.slots.reverse();
    f.ret1(v.into_array());
}
crate::swift_entry!(obuntu_seq_reversed, body_reversed);

// dropLast(_ k: Int) -> [Element]
extern "C" fn body_drop_last(f: &mut Frame) {
    let mut v = collect(f.self_, f.arg(1), f.arg(2));
    let keep = v.slots.len().saturating_sub(f.arg(0) as usize);
    v.slots.drain(keep..).for_each(|s| s.destroy());
    f.ret1(v.into_array());
}
crate::swift_entry!(obuntu_seq_drop_last, body_drop_last);

// elementsEqual(_:by:) / starts(with:by:)  (other, closure, context, Self, Other, tables...)
extern "C" fn body_match_by<const PREFIX: bool>(f: &mut Frame) {
    let (other, func, context, ty, other_ty, table, other_table) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4), f.arg(5), f.arg(6));
    let b = collect(other, other_ty, other_table);
    let (mut i, mut equal) = (0, true);
    visit(f, ty, table, &mut |e| {
        let Some(o) = b.slots.get(i) else {
            equal &= PREFIX;
            return Ok(false);
        };
        equal = call(func, context, &[e, o.p], 0)? & 1 != 0;
        i += 1;
        Ok(equal)
    });
    f.ret1((equal && i == b.slots.len()) as u64);
    b.destroy();
}
crate::swift_entry!(obuntu_seq_elements_equal_by, body_match_by::<false>);
crate::swift_entry!(obuntu_seq_starts_with_by, body_match_by::<true>);

// elementsEqual(_:) where Element: Equatable  (other, Self, Other, tables..., Equatable)
extern "C" fn body_elements_equal(f: &mut Frame) {
    let (other, ty, other_ty, table, other_table, equatable) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4), f.arg(5));
    let (a, b) = (collect(f.self_, ty, table), collect(other, other_ty, other_table));
    let same = a.slots.len() == b.slots.len() && a.slots.iter().zip(&b.slots).all(|(x, y)| equal(x.p, y.p, a.ty, equatable));
    a.destroy();
    b.destroy();
    f.ret1(same as u64);
}
crate::swift_entry!(obuntu_seq_elements_equal, body_elements_equal);

// ---------------------------------------------------------------- collections from sequences

/// Array of the elements of an owned sequence.
fn array_from_owned(p: u64, ty: u64, table: u64) -> u64 {
    let d = generic::descriptor_of(ty);
    if is_contiguous(d) && !heap::bridge_is_objc(rd64(p)) {
        return rd64(p); // same storage, taken over
    }
    let v = collect(p, ty, table);
    metadata::vwt_destroy(ty, p);
    v.into_array()
}

// Array.init<S: Sequence>(_ s: __owned S) / ContiguousArray.init  (s, Element, S, S: Sequence)
extern "C" fn body_array_from(f: &mut Frame) {
    f.ret1(array_from_owned(f.arg(0), f.arg(2), f.arg(3)));
}
crate::swift_entry!(obuntu_seq_to_array, body_array_from);
// _copySequenceToContiguousArray<S>(_ source: S) -> ContiguousArray<S.Element>  (source, S, table)
extern "C" fn body_copy_to_array(f: &mut Frame) {
    f.ret1(collect(f.arg(0), f.arg(1), f.arg(2)).into_array());
}
crate::swift_entry!(obuntu_seq_copy_to_array, body_copy_to_array);

// Array.append<S: Sequence>(contentsOf: __owned S)  (s, [Element], S, S: Sequence), self: &[Element]
extern "C" fn body_append_contents(f: &mut Frame) {
    let array = f.self_;
    let v = collect(f.arg(0), f.arg(2), f.arg(3));
    metadata::vwt_destroy(f.arg(2), f.arg(0));
    let ty = v.ty;
    let old = rd64(array);
    let mut all = Values::new(ty);
    each_stored(old, ty, &mut |e| {
        all.push_copy(e);
        true
    });
    all.slots.extend(v.slots);
    // room to grow, so repeated appends stay linear
    let n = all.slots.len();
    let (storage, mut at) = stdlib::alloc_array_storage(ty, n, n.next_power_of_two());
    for s in all.slots {
        metadata::vwt_init_with_take(ty, at, s.p);
        at += metadata::stride_of(ty) as u64;
        s.free();
    }
    wr64(array, storage);
    heap::swift_bridgeObjectRelease(old);
}
crate::swift_entry!(obuntu_array_append_contents, body_append_contents);

// Set.init<S: Sequence>(_ s: __owned S)  (s, Element, S, Element: Hashable, S: Sequence)
extern "C" fn body_set_from(f: &mut Frame) {
    let (p, element, ty, hashable, table) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4));
    let equatable = rd64(hashable + 8);
    let v = collect(p, ty, table);
    metadata::vwt_destroy(ty, p);
    let mut unique: Vec<(u64, Slot)> = Vec::new();
    for s in v.slots {
        let h = stdlib::hash_swift_key(s.p, element, hashable, 0);
        if unique.iter().any(|(g, u)| *g == h && equal(u.p, s.p, element, equatable)) {
            s.destroy();
        } else {
            unique.push((h, s));
        }
    }
    let set = stdlib::alloc_dict_storage(element, 0, unique.len());
    let seed = if unique.is_empty() { 0 } else { rd64(set + 40) };
    for (_, s) in unique {
        let h = stdlib::hash_swift_key(s.p, element, hashable, seed);
        stdlib::dict_storage_insert(set, element, 0, s.p, 0, h, true);
        s.free();
    }
    f.ret1(set);
}
crate::swift_entry!(obuntu_seq_to_set, body_set_from);

// ---------------------------------------------------------------- equality and hashing of collections

fn hash_into(hasher: u64, p: u64, ty: u64, hashable: u64) {
    let h = witness(hashable, stdlib::proto_hashable(), "_$sSH4hash4intoys6HasherVz_tFTq");
    abi::call_self(h, p, &[hasher, ty, hashable]);
}
fn count(raw: u64) -> u64 {
    if heap::bridge_is_objc(raw) {
        return unsafe { crate::frameworks::objc::msg_send(heap::bridge_pointer(raw), "count", &[]) };
    }
    rd64(heap::bridge_pointer(raw) + 16)
}

// Optional.hash(into:) where Wrapped: Hashable   (hasher, Optional<Wrapped>, table), self by address
extern "C" fn body_optional_hash(f: &mut Frame) {
    let (hasher, wrapped, table) = (f.arg(0), rd64(generic::generic_args_ptr(f.arg(1))), f.arg(2));
    if metadata::vwt_get_tag_sp(wrapped, f.self_, 1) != 0 {
        stdlib::hasher_combine_bytes(hasher, &[0]);
    } else {
        stdlib::hasher_combine_bytes(hasher, &[1]);
        hash_into(hasher, f.self_, wrapped, table);
    }
}
crate::swift_entry!(obuntu_optional_hash, body_optional_hash);

// Array.hash(into:)   (hasher, array, Element, table)
extern "C" fn body_array_hash(f: &mut Frame) {
    let (hasher, array, ty, table) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    stdlib::hasher_combine_u64(hasher, count(array));
    each_stored(array, ty, &mut |e| {
        hash_into(hasher, e, ty, table);
        true
    });
}
crate::swift_entry!(obuntu_array_hash, body_array_hash);

// Array.== / ContiguousArray.==   (lhs, rhs, Element, Element: Equatable)
extern "C" fn body_array_eq(f: &mut Frame) {
    let (a, b, ty, table) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    if a == b || count(a) != count(b) {
        return f.ret1((a == b) as u64);
    }
    let mut other = Values::new(ty);
    each_stored(b, ty, &mut |e| {
        other.push_copy(e);
        true
    });
    let mut i = 0;
    let same = each_stored(a, ty, &mut |e| {
        i += 1;
        equal(e, other.slots[i - 1].p, ty, table)
    });
    other.destroy();
    f.ret1(same as u64);
}
crate::swift_entry!(obuntu_array_eq, body_array_eq);

/// Address of the value for the key at `key`, in native dictionary or set storage.
fn lookup(storage: u64, key: u64, key_ty: u64, value_ty: u64, hashable: u64) -> Option<u64> {
    let (bucket, found) = stdlib::hashed_find(storage, key_ty, hashable, key);
    let stride = if value_ty != 0 { metadata::stride_of(value_ty) as u64 } else { 0 };
    found.then(|| rd64(storage + 56) + bucket as u64 * stride)
}

/// Native storage of a dictionary or set, +1 (converting a bridged one).
fn native(raw: u64, key_ty: u64, value_ty: u64) -> u64 {
    if !heap::bridge_is_objc(raw) {
        return heap::swift_retain(heap::bridge_pointer(raw));
    }
    let o = heap::bridge_pointer(raw);
    if value_ty == 0 { overlays::bridge_nsset_to_set(o, key_ty) } else { overlays::bridge_nsdict_to_dict(o, key_ty, value_ty) }
}

/// Visit `(key address, value address)` of native hashed storage.
fn each_entry(storage: u64, key_ty: u64, value_ty: u64, f: &mut dyn FnMut(u64, u64) -> bool) -> bool {
    let (keys, values) = (rd64(storage + 48), rd64(storage + 56));
    let value_stride = if value_ty != 0 { metadata::stride_of(value_ty) as u64 } else { 0 };
    if keys == 0 {
        return true;
    }
    (0..1u64 << abi::rd8(storage + 32))
        .filter(|b| rd64(storage + 64 + (b / 64) * 8) >> (b % 64) & 1 != 0)
        .all(|b| f(keys + b * metadata::stride_of(key_ty) as u64, values + b * value_stride))
}

// Dictionary.==   (lhs, rhs, Key, Value, Key: Hashable, Value: Equatable)
extern "C" fn body_dictionary_eq(f: &mut Frame) {
    let (a, b, k, v, hashable, equatable) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4), f.arg(5));
    if a == b || count(a) != count(b) {
        return f.ret1((a == b) as u64);
    }
    let (x, y) = (native(a, k, v), native(b, k, v));
    let same = each_entry(x, k, v, &mut |key, value| lookup(y, key, k, v, hashable).map(|o| equal(value, o, v, equatable)).unwrap_or(false));
    heap::swift_release(x);
    heap::swift_release(y);
    f.ret1(same as u64);
}
crate::swift_entry!(obuntu_dictionary_eq, body_dictionary_eq);

// Set.==   (lhs, rhs, Element, Element: Hashable)
extern "C" fn body_set_eq(f: &mut Frame) {
    let (a, b, ty, hashable) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    if a == b || count(a) != count(b) {
        return f.ret1((a == b) as u64);
    }
    let (x, y) = (native(a, ty, 0), native(b, ty, 0));
    let same = each_entry(x, ty, 0, &mut |e, _| lookup(y, e, ty, 0, hashable).is_some());
    heap::swift_release(x);
    heap::swift_release(y);
    f.ret1(same as u64);
}
crate::swift_entry!(obuntu_set_eq, body_set_eq);

// Dictionary.hash(into:)   (hasher, dictionary, Key, Value, tables): the order of entries does not matter
extern "C" fn body_dictionary_hash(f: &mut Frame) {
    let (hasher, d, k, v, kt, vt) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4), f.arg(5));
    let x = native(d, k, v);
    let mut all = 0u64;
    each_entry(x, k, v, &mut |key, value| {
        let mut h = [0u64; 12];
        let hp = h.as_mut_ptr() as u64;
        stdlib::hasher_init(hp, 0);
        hash_into(hp, key, k, kt);
        hash_into(hp, value, v, vt);
        all ^= stdlib::hasher_finalize(hp);
        true
    });
    heap::swift_release(x);
    stdlib::hasher_combine_u64(hasher, all);
}
crate::swift_entry!(obuntu_dictionary_hash, body_dictionary_hash);

// ---------------------------------------------------------------- building dictionaries

/// A dictionary being filled; keys are unique.
struct Entries {
    key_ty: u64,
    value_ty: u64,
    hashable: u64,
    entries: Vec<(u64, Slot, Slot)>,
}
impl Entries {
    fn find(&self, key: u64) -> Option<usize> {
        let h = stdlib::hash_swift_key(key, self.key_ty, self.hashable, 0);
        let equatable = rd64(self.hashable + 8);
        self.entries.iter().position(|e| e.0 == h && equal(e.1.p, key, self.key_ty, equatable))
    }
    fn push(&mut self, key: Slot, value: Slot) {
        let h = stdlib::hash_swift_key(key.p, self.key_ty, self.hashable, 0);
        self.entries.push((h, key, value));
    }
    fn into_dictionary(self) -> u64 {
        let d = stdlib::alloc_dict_storage(self.key_ty, self.value_ty, self.entries.len());
        let seed = if self.entries.is_empty() { 0 } else { rd64(d + 40) };
        for (_, k, v) in self.entries {
            let h = stdlib::hash_swift_key(k.p, self.key_ty, self.hashable, seed);
            stdlib::dict_storage_insert(d, self.key_ty, self.value_ty, k.p, v.p, h, true);
            k.free();
            v.free();
        }
        d
    }
    fn destroy(self) {
        for (_, k, v) in self.entries {
            k.destroy();
            v.destroy();
        }
    }
}

// mapValues<T>(_ transform: (Value) throws -> T) rethrows -> [Key: T]
// (closure, context, dictionary, Key, Value, T, Key: Hashable)
extern "C" fn body_map_values(f: &mut Frame) {
    let (func, context, d, k, v, t, hashable) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4), f.arg(5), f.arg(6));
    let x = native(d, k, v);
    let mut out = Entries { key_ty: k, value_ty: t, hashable, entries: Vec::new() };
    let mut error = 0;
    each_entry(x, k, v, &mut |key, value| {
        let s = Slot::new(t);
        match call(func, context, &[value], s.p) {
            Ok(_) => {
                out.push(Slot::copy_of(k, key), s);
                true
            }
            Err(e) => {
                s.free();
                error = e;
                false
            }
        }
    });
    heap::swift_release(x);
    f.error = error;
    if error != 0 { out.destroy() } else { f.ret1(out.into_dictionary()) }
}
crate::swift_entry!(obuntu_map_values, body_map_values);

// Dictionary(grouping: __owned S, by: (S.Element) throws -> Key) where Value == [S.Element]
// (values, closure, context, Key, S, Key: Hashable, S: Sequence)
extern "C" fn body_grouping(f: &mut Frame) {
    let (seq, func, context, k, ty, hashable, table) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4), f.arg(5), f.arg(6));
    let element = element_type(ty, table);
    let mut keys = Entries { key_ty: k, value_ty: stdlib::md_array(element), hashable, entries: Vec::new() };
    let mut groups: Vec<Values> = Vec::new();
    let mut error = 0;
    for_each(seq, ty, table, &mut |e| {
        let key = Slot::new(k);
        if let Err(x) = call(func, context, &[e], key.p) {
            key.free();
            error = x;
            return false;
        }
        let i = match keys.find(key.p) {
            Some(i) => {
                key.destroy();
                i
            }
            None => {
                keys.push(key, Slot::new(stdlib::md_array(element)));
                groups.push(Values::new(element));
                groups.len() - 1
            }
        };
        groups[i].push_copy(e);
        true
    });
    metadata::vwt_destroy(ty, seq);
    for (e, g) in keys.entries.iter().zip(groups) {
        wr64(e.2.p, g.into_array());
    }
    f.error = error;
    if error != 0 { keys.destroy() } else { f.ret1(keys.into_dictionary()) }
}
crate::swift_entry!(obuntu_grouping, body_grouping);

// Dictionary(uniqueKeysWithValues: __owned S)   (pairs, Key, Value, S, Key: Hashable, S: Sequence)
extern "C" fn body_unique_keys(f: &mut Frame) {
    let (seq, k, v, ty, hashable, table) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4), f.arg(5));
    let value_at = metadata::tuple_elt(metadata::tuple_metadata(&[k, v], 0), 1).1 as u64;
    let mut out = Entries { key_ty: k, value_ty: v, hashable, entries: Vec::new() };
    for_each(seq, ty, table, &mut |e| {
        if out.find(e).is_some() {
            abi::fatal("Duplicate values for key in Dictionary(uniqueKeysWithValues:)");
        }
        out.push(Slot::copy_of(k, e), Slot::copy_of(v, e + value_at));
        true
    });
    metadata::vwt_destroy(ty, seq);
    f.ret1(out.into_dictionary());
}
crate::swift_entry!(obuntu_unique_keys, body_unique_keys);

// ---------------------------------------------------------------- AnySequence / AnyIterator

// Both are a reference to a box { header, [Element], position }.
const BOX_ARRAY: u64 = 16;
const BOX_POSITION: u64 = 24;
const BOX_ELEMENT: u64 = 32;
const BOX_SIZE: u32 = 40;

extern "C" fn body_box_destroy(f: &mut Frame) {
    heap::swift_bridgeObjectRelease(rd64(f.self_ + BOX_ARRAY));
    heap::swift_deallocObject(f.self_, BOX_SIZE as usize, 7);
}
crate::swift_entry!(obuntu_any_box_destroy, body_box_destroy);

pub(crate) fn new_box(array: u64, element: u64) -> u64 {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    let t = T.get_or_init(|| stdlib::make_class_type("Swift", "_AnySequenceBox", BOX_SIZE, crate::entry_addr!(obuntu_any_box_destroy)));
    let b = heap::swift_allocObject(t.1, BOX_SIZE as usize, 7);
    wr64(b + BOX_ARRAY, array);
    wr64(b + BOX_POSITION, 0);
    wr64(b + BOX_ELEMENT, element);
    b
}

// AnySequence.init<S: Sequence>(_ base: S)  (base, Element, S, S: Sequence)
extern "C" fn body_any_sequence(f: &mut Frame) {
    let array = array_from_owned(f.arg(0), f.arg(2), f.arg(3));
    f.ret1(new_box(array, f.arg(1)));
}
crate::swift_entry!(obuntu_any_sequence, body_any_sequence);
// _AnySequenceBox._makeIterator() -> AnyIterator<Element>
extern "C" fn body_any_make_iterator(f: &mut Frame) {
    let array = rd64(f.self_ + BOX_ARRAY);
    heap::swift_bridgeObjectRetain(array);
    f.ret1(new_box(array, rd64(f.self_ + BOX_ELEMENT)));
}
crate::swift_entry!(obuntu_any_make_iterator, body_any_make_iterator);
// _AnyIteratorBoxBase.next() -> Element?
extern "C" fn body_any_next(f: &mut Frame) {
    let (b, out) = (f.self_, f.indirect);
    let (ty, i) = (rd64(b + BOX_ELEMENT), rd64(b + BOX_POSITION));
    let (mut n, mut found) = (0, None);
    each_stored(rd64(b + BOX_ARRAY), ty, &mut |e| {
        if n == i {
            found = Some(Slot::copy_of(ty, e));
        }
        n += 1;
        found.is_none()
    });
    if found.is_some() {
        wr64(b + BOX_POSITION, i + 1);
    }
    store_optional(out, ty, found);
}
crate::swift_entry!(obuntu_any_next, body_any_next);
extern "C" fn body_any_count(f: &mut Frame) {
    let mut n = 0;
    each_stored(rd64(f.self_ + BOX_ARRAY), rd64(f.self_ + BOX_ELEMENT), &mut |_| {
        n += 1;
        true
    });
    f.ret1(n);
}
crate::swift_entry!(obuntu_any_count, body_any_count);
extern "C" fn body_any_copy(f: &mut Frame) {
    let a = rd64(f.self_ + BOX_ARRAY);
    heap::swift_bridgeObjectRetain(a);
    f.ret1(a);
}
crate::swift_entry!(obuntu_any_copy, body_any_copy);

pub fn resolve(name: &str) -> Option<u64> {
    macro_rules! e {
        ($n:ident) => {
            crate::entry_addr!($n)
        };
    }
    Some(match name.strip_prefix("_$s")? {
        "STsE7flatMapySay7ElementQyd__Gqd__ABQzKXEKSTRd__lF" => e!(obuntu_seq_flat_map),
        "STsE10compactMapySayqd__Gqd__Sg7ElementQzKXEKlF" => e!(obuntu_seq_compact_map),
        "STsE6filterySay7ElementQzGSbACKXEKF" => e!(obuntu_seq_filter),
        "STsE6reduceyqd__qd___qd__qd___7ElementQztKXEtKlF" => e!(obuntu_seq_reduce),
        "STsE6reduce4into_qd__qd__n_yqd__z_7ElementQztKXEtKlF" => e!(obuntu_seq_reduce_into),
        "STsE8contains5whereS2b7ElementQzKXE_tKF" => e!(obuntu_seq_contains_where),
        "STsE10allSatisfyyS2b7ElementQzKXEKF" => e!(obuntu_seq_all_satisfy),
        "STsSQ7ElementRpzrlE8containsySbABF" => e!(obuntu_seq_contains),
        "STsE5first5where7ElementQzSgSbADKXE_tKF" => e!(obuntu_seq_first_where),
        "STsE7forEachyyy7ElementQzKXEKF" => e!(obuntu_seq_for_each),
        "STsE6sorted2bySay7ElementQzGSbAD_ADtKXE_tKF" => e!(obuntu_seq_sorted_by),
        "STsSL7ElementRpzrlE6sortedSayABGyF" => e!(obuntu_seq_sorted),
        "STsE3min2by7ElementQzSgSbAD_ADtKXE_tKF" => e!(obuntu_seq_min_by),
        "STsE3max2by7ElementQzSgSbAD_ADtKXE_tKF" => e!(obuntu_seq_max_by),
        "STsSL7ElementRpzrlE3minABSgyF" => e!(obuntu_seq_min),
        "STsSL7ElementRpzrlE3maxABSgyF" => e!(obuntu_seq_max),
        "STsE8reversedSay7ElementQzGyF" => e!(obuntu_seq_reversed),
        "STsE8dropLastySay7ElementQzGSiF" => e!(obuntu_seq_drop_last),
        "STsE13elementsEqual_2bySbqd___Sb7ElementQz_ACQyd__tKXEtKSTRd__lF" => e!(obuntu_seq_elements_equal_by),
        "STsE6starts4with2bySbqd___Sb7ElementQz_ADQyd__tKXEtKSTRd__lF" => e!(obuntu_seq_starts_with_by),
        "STsSQ7ElementRpzrlE13elementsEqualySbqd__STRd__AAQyd__ABRSlF" => e!(obuntu_seq_elements_equal),
        "SaySayxGqd__c7ElementQyd__RszSTRd__lufC" | "s15ContiguousArrayVyAByxGqd__c7ElementQyd__RszSTRd__lufC" => e!(obuntu_seq_to_array),
        "s30_copySequenceToContiguousArrayys0dE0Vy7ElementQzGxSTRzlF" | "s32_copyCollectionToContiguousArrayys0dE0Vy7ElementQzGxSlRzlF" => {
            e!(obuntu_seq_copy_to_array)
        }
        "Sa6append10contentsOfyqd__n_t7ElementQyd__RszSTRd__lF" | "s15ContiguousArrayV6append10contentsOfyqd__n_t7ElementQyd__RszSTRd__lF" => {
            e!(obuntu_array_append_contents)
        }
        "SqsSHRzlE4hash4intoys6HasherVz_tF" => e!(obuntu_optional_hash),
        "SasSHRzlE4hash4intoys6HasherVz_tF" | "s15ContiguousArrayVsSHRzlE4hash4intoys6HasherVz_tF" => e!(obuntu_array_hash),
        "SasSQRzlE2eeoiySbSayxG_ABtFZ" | "s15ContiguousArrayVsSQRzlE2eeoiySbAByxG_ADtFZ" => e!(obuntu_array_eq),
        "SDsSQR_rlE2eeoiySbSDyxq_G_ABtFZ" => e!(obuntu_dictionary_eq),
        "SDsSHR_rlE4hash4intoys6HasherVz_tF" => e!(obuntu_dictionary_hash),
        "Sh2eeoiySbShyxG_ABtFZ" => e!(obuntu_set_eq),
        "SD9mapValuesySDyxqd__Gqd__q_KXEKlF" => e!(obuntu_map_values),
        "SD8grouping2bySDyxSay7ElementQyd__GGqd__n_xADKXEtKcAERs_STRd__lufC" => e!(obuntu_grouping),
        "SD20uniqueKeysWithValuesSDyxq_Gqd__n_tcSTRd__x_q_t7ElementRtd__lufC" => e!(obuntu_unique_keys),
        "ShyShyxGqd__nc7ElementQyd__RszSTRd__lufC" => e!(obuntu_seq_to_set),
        "s11AnySequenceVyAByxGqd__c7ElementQyd__RszSTRd__lufC" => e!(obuntu_any_sequence),
        "s15_AnySequenceBoxC13_makeIterators0aE0VyxGyFTj" => e!(obuntu_any_make_iterator),
        "s15_AnySequenceBoxC20_underestimatedCountSivgTj" | "s17_AnyCollectionBoxC6_countSivgTj" => e!(obuntu_any_count),
        "s15_AnySequenceBoxC23__copyToContiguousArrays0fG0VyxGyFTj" => e!(obuntu_any_copy),
        "s19_AnyIteratorBoxBaseC4nextxSgyFTj" => e!(obuntu_any_next),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ints(v: &[i64]) -> u64 {
        let (s, p) = stdlib::alloc_array_storage(stdlib::md_int(), v.len(), v.len());
        for (i, x) in v.iter().enumerate() {
            wr64(p + 8 * i as u64, *x as u64);
        }
        s
    }
    fn read(storage: u64) -> Vec<i64> {
        let mut v = Vec::new();
        each_stored(storage, stdlib::md_int(), &mut |p| {
            v.push(rd64(p) as i64);
            true
        });
        v
    }
    fn run(name: &str, self_: u64, args: &[u64], out: u64) -> abi::SwiftCall {
        let mut c = abi::SwiftCall { func: resolve(name).unwrap(), self_, indirect: out, ..Default::default() };
        for (i, a) in args.iter().take(6).enumerate() {
            c.gpr[i] = *a;
        }
        abi::invoke(&mut c);
        c
    }

    extern "C" fn body_twice(f: &mut Frame) {
        let v = rd64(f.arg(0)) as i64;
        if v < 0 {
            f.error = 0xbad0;
            return;
        }
        wr64(f.indirect, ints(&[v, v * 10]));
    }
    crate::swift_entry!(obuntu_test_seq_twice, body_twice);
    extern "C" fn body_greater(f: &mut Frame) {
        f.ret1((rd64(f.arg(0)) as i64 > rd64(f.arg(1)) as i64) as u64);
    }
    crate::swift_entry!(obuntu_test_seq_greater, body_greater);
    extern "C" fn body_add(f: &mut Frame) {
        wr64(f.indirect, rd64(f.arg(0)) + rd64(f.arg(1)));
    }
    crate::swift_entry!(obuntu_test_seq_add, body_add);

    #[test]
    fn algorithms_on_arrays() {
        super::super::ensure();
        let ty = stdlib::md_array(stdlib::md_int());
        let int = stdlib::md_int();
        let a = ints(&[3, 1, 2]);
        let me = &a as *const u64 as u64;
        let twice = crate::entry_addr!(obuntu_test_seq_twice);
        let flat = "_$sSTsE7flatMapySay7ElementQyd__Gqd__ABQzKXEKSTRd__lF";
        assert_eq!(read(run(flat, me, &[twice, 0, ty, ty, 0, 0], 0).ret[0]), [3, 30, 1, 10, 2, 20]);
        // a thrown error comes back instead of a result
        let bad = ints(&[1, -1, 5]);
        assert_eq!(run(flat, &bad as *const u64 as u64, &[twice, 0, ty, ty, 0, 0], 0).error, 0xbad0);
        let greater = crate::entry_addr!(obuntu_test_seq_greater);
        let sorted = run("_$sSTsE6sorted2bySay7ElementQzGSbAD_ADtKXE_tKF", me, &[greater, 0, ty, 0], 0).ret[0];
        assert_eq!(read(sorted), [3, 2, 1]);
        let comparable = protocols::plain_table(int, "Comparable");
        assert_eq!(read(run("_$sSTsSL7ElementRpzrlE6sortedSayABGyF", me, &[ty, 0, comparable], 0).ret[0]), [1, 2, 3]);
        let (start, mut sum) = (100i64, 0i64);
        run("_$sSTsE6reduceyqd__qd___qd__qd___7ElementQztKXEtKlF", me, &[&start as *const i64 as u64, crate::entry_addr!(obuntu_test_seq_add), 0, ty, int, 0], &mut sum as *mut i64 as u64);
        assert_eq!(sum, 106);
        let mut best = [0i64; 2];
        run("_$sSTsSL7ElementRpzrlE3maxABSgyF", me, &[ty, 0, comparable], best.as_mut_ptr() as u64);
        assert_eq!((best[0], best[1] & 0xff), (3, 0));
        let empty = stdlib::empty_array_storage();
        run("_$sSTsSL7ElementRpzrlE3maxABSgyF", &empty as *const u64 as u64, &[ty, 0, comparable], best.as_mut_ptr() as u64);
        assert_eq!(best[1] & 0xff, 1);
    }

    extern "C" fn body_parity(f: &mut Frame) {
        wr64(f.indirect, rd64(f.arg(0)) % 2);
    }
    crate::swift_entry!(obuntu_test_seq_parity, body_parity);

    #[test]
    fn dictionaries_group_map_and_compare() {
        super::super::ensure();
        let int = stdlib::md_int();
        let (ty, hashable) = (stdlib::md_array(int), protocols::plain_table(int, "Hashable"));
        let grouping = "_$sSD8grouping2bySDyxSay7ElementQyd__GGqd__n_xADKXEtKcAERs_STRd__lufC";
        let stack = [0u64; 2];
        let make = |v: &[i64]| {
            let a = ints(v);
            let mut c = abi::SwiftCall { func: resolve(grouping).unwrap(), ..Default::default() };
            c.gpr = [&a as *const u64 as u64, crate::entry_addr!(obuntu_test_seq_parity), 0, int, ty, hashable];
            c.nstack = 2;
            c.stack = stack.as_ptr() as u64;
            abi::invoke(&mut c);
            c.ret[0]
        };
        let d = make(&[1, 2, 3, 4, 5]);
        assert_eq!(count(d), 2);
        let odd = 1u64;
        let group = lookup(d, &odd as *const u64 as u64, int, ty, hashable).unwrap();
        assert_eq!(read(rd64(group)), [1, 3, 5]);
        let same = |a: u64, b: u64| {
            // [Int]: Equatable, through the array comparison itself
            let (x, y) = (lookup(a, &odd as *const u64 as u64, int, ty, hashable).unwrap(), lookup(b, &odd as *const u64 as u64, int, ty, hashable).unwrap());
            run("_$sSasSQRzlE2eeoiySbSayxG_ABtFZ", 0, &[rd64(x), rd64(y), int, protocols::plain_table(int, "Equatable")], 0).ret[0] & 1 != 0
        };
        assert!(same(d, make(&[1, 3, 5, 6])));
        assert!(!same(d, make(&[1, 3, 7])));
    }

    #[test]
    fn sets_characters_and_any_sequence() {
        super::super::ensure();
        let (int, string) = (stdlib::md_int(), stdlib::md_string());
        let ty = stdlib::md_array(int);
        let dup = ints(&[5, 5, 7, 5]);
        let set = run("_$sShyShyxGqd__nc7ElementQyd__RszSTRd__lufC", 0, &[&dup as *const u64 as u64, int, ty, protocols::plain_table(int, "Hashable"), 0], 0).ret[0];
        assert_eq!(rd64(set + 16), 2);
        let (w0, w1) = stdlib::rust_to_string("a🇬🇧b");
        let s = [w0, w1];
        let mut n = 0;
        for_each(s.as_ptr() as u64, string, 0, &mut |_| {
            n += 1;
            true
        });
        assert_eq!(n, 3);
        let a = ints(&[8, 9]);
        let b = run("_$ss11AnySequenceVyAByxGqd__c7ElementQyd__RszSTRd__lufC", 0, &[&a as *const u64 as u64, int, ty, 0], 0).ret[0];
        let it = run("_$ss15_AnySequenceBoxC13_makeIterators0aE0VyxGyFTj", b, &[], 0).ret[0];
        let mut seen = Vec::new();
        loop {
            let mut v = [0u64; 2];
            run("_$ss19_AnyIteratorBoxBaseC4nextxSgyFTj", it, &[], v.as_mut_ptr() as u64);
            if v[1] & 0xff != 0 {
                break;
            }
            seen.push(v[0]);
        }
        assert_eq!(seen, [8, 9]);
    }
}
