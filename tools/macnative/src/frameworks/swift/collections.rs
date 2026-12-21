//! Default implementations of the Swift standard library's collection protocol extensions
//! (`Collection`, `BidirectionalCollection`, `MutableCollection`, `RangeReplaceableCollection`)
//! for any conforming type. Everything goes through the type's own witnesses (`startIndex`,
//! `index(after:)`, `replaceSubrange(_:with:)`, the element setter, ...), exactly as the stdlib's
//! generic code does, so user collections, slices, strings and bridged types all behave like
//! they do on macOS.
//!
//! Calling convention reminder: protocol-extension methods take their parameters, then `Self`'s
//! metadata (and any method generic parameters), then the witness tables; `self` is passed by
//! address in the context register and indirect results go to the indirect-result register.

use super::abi::{self, rd64, wr64, Frame};
use super::sequence::{self, call, collect, element_type, equal, finish_array, for_each, store_optional, witness, Slot, Values};
use super::{conformance, generic, metadata, stdlib};
use std::sync::OnceLock;

const START: &str = "_$sSl10startIndex0B0QzvgTq";
const END: &str = "_$sSl8endIndex0B0QzvgTq";
const AFTER: &str = "_$sSl5index5after5IndexQzAD_tFTq";
const RANGE_GET: &str = "_$sSly11SubSequenceQzSny5IndexQzGcigTq";
const BEFORE: &str = "_$sSK5index6before5IndexQzAD_tFTq";
const RR_INIT: &str = "_$sSmxycfCTq";
const RR_REPLACE: &str = "_$sSm15replaceSubrange_4withySny5IndexQzG_qd__ntSlRd__7ElementQyd__AERtzlFTq";
const SET_ELEMENT: &str = "_$sSMy7ElementQz5IndexQzcisTq";
const RNG_NEXT: &str = "_$sSG4nexts6UInt64VyFTq";
const RANGE_RELATIVE: &str = "_$sSX8relative2toSny5BoundQzGqd___tSlRd__5IndexQyd__AERSlFTq";

fn conforms(ty: u64, proto: u64) -> u64 {
    conformance::swift_conformsToProtocol2(ty, proto)
}

/// A collection value at `p` of type `ty`, with the conformances the algorithms need.
pub(crate) struct Coll {
    pub p: u64,
    pub ty: u64,
    pub wt: u64,
    pub index: u64,
    pub element: u64,
    index_eq: u64,
}

impl Coll {
    pub fn new(p: u64, ty: u64) -> Option<Coll> {
        let wt = conforms(ty, stdlib::proto_collection());
        if wt < 0x1000 || p < 0x1000 {
            return None;
        }
        let base = super::desc::protocol_requirements_base(stdlib::proto_collection());
        let index = conformance::swift_getAssociatedTypeWitness(0, wt, ty, base, super::protocols::requirement("_$s5IndexSlTl")?).value;
        let index_eq = conforms(index, stdlib::proto_equatable());
        let seq = conforms(ty, stdlib::proto_sequence());
        if index < 0x1000 || index_eq < 0x1000 || seq < 0x1000 {
            return None;
        }
        Some(Coll { p, ty, wt, index, element: element_type(ty, seq), index_eq })
    }
    fn seq_wt(&self) -> u64 {
        conforms(self.ty, stdlib::proto_sequence())
    }
    fn getter(&self, req: &str) -> Slot {
        let out = Slot::new(self.index);
        let mut c = abi::SwiftCall { func: witness(self.wt, stdlib::proto_collection(), req), self_: self.p, indirect: out.p, ..Default::default() };
        c.gpr[..2].copy_from_slice(&[self.ty, self.wt]);
        abi::invoke(&mut c);
        out
    }
    pub fn start(&self) -> Slot {
        self.getter(START)
    }
    pub fn end(&self) -> Slot {
        self.getter(END)
    }
    pub fn after(&self, i: u64) -> Slot {
        let out = Slot::new(self.index);
        let mut c = abi::SwiftCall { func: witness(self.wt, stdlib::proto_collection(), AFTER), self_: self.p, indirect: out.p, ..Default::default() };
        c.gpr[..3].copy_from_slice(&[i, self.ty, self.wt]);
        abi::invoke(&mut c);
        out
    }
    /// `index(before:)`; the collection must be bidirectional.
    pub fn before(&self, i: u64) -> Option<Slot> {
        let bwt = conforms(self.ty, stdlib::proto_bidirectional_collection());
        if bwt < 0x1000 {
            return None;
        }
        let out = Slot::new(self.index);
        let mut c = abi::SwiftCall { func: witness(bwt, stdlib::proto_bidirectional_collection(), BEFORE), self_: self.p, indirect: out.p, ..Default::default() };
        c.gpr[..3].copy_from_slice(&[i, self.ty, bwt]);
        abi::invoke(&mut c);
        Some(out)
    }
    /// Copies `self[i]` into `out` (uninitialised storage for an `Element`). Uses the getter when
    /// the conformance has one, else the `_read` coroutine compiled collections provide.
    pub fn get(&self, i: u64, out: u64) {
        read_element(self.p, self.ty, self.wt, i, out);
    }
    pub fn same(&self, a: u64, b: u64) -> bool {
        equal(a, b, self.index, self.index_eq)
    }
    /// Every index from `startIndex` up to (not including) `endIndex`.
    pub fn indices(&self) -> Vec<Slot> {
        let end = self.end();
        let mut out = Vec::new();
        let mut i = self.start();
        while !self.same(i.p, end.p) {
            let next = self.after(i.p);
            out.push(i);
            i = next;
        }
        i.destroy();
        end.destroy();
        out
    }
    /// Copies of the elements, in index order.
    pub fn elements(&self) -> Values {
        collect(self.p, self.ty, self.seq_wt())
    }
    /// `i` advanced by `n` (negative needs bidirectional), stopping at `limit` if given;
    /// `None` when the limit was passed.
    pub fn offset(&self, i: u64, n: i64, limit: Option<u64>) -> Option<Slot> {
        let mut at = Slot::copy_of(self.index, i);
        let end = self.end();
        let start = self.start();
        let mut left = n;
        let mut ok = true;
        while left != 0 {
            if limit.is_some_and(|l| self.same(at.p, l)) {
                ok = false;
                break;
            }
            let next = if left > 0 {
                if self.same(at.p, end.p) {
                    ok = false;
                    break;
                }
                left -= 1;
                self.after(at.p)
            } else {
                if self.same(at.p, start.p) {
                    ok = false;
                    break;
                }
                left += 1;
                match self.before(at.p) {
                    Some(s) => s,
                    None => {
                        ok = false;
                        break;
                    }
                }
            };
            at.destroy();
            at = next;
        }
        end.destroy();
        start.destroy();
        if ok {
            Some(at)
        } else if limit.is_some() {
            at.destroy();
            None
        } else {
            abi::fatal("Index out of bounds (offset past the collection's end)");
        }
    }
    /// A `Range<Index>` value `lo..<hi`.
    pub fn range(&self, lo: u64, hi: u64) -> Slot {
        let stride = metadata::stride_of(self.index) as u64;
        let ty = range_of(self.index);
        let s = Slot { p: heap_alloc(stride * 2 + 16), ty };
        metadata::vwt_init_with_copy(self.index, s.p, lo);
        metadata::vwt_init_with_copy(self.index, s.p + stride, hi);
        s
    }
    /// `self[lo..<hi]` into `out` (a `SubSequence`).
    pub fn slice(&self, lo: u64, hi: u64, out: u64) {
        let r = self.range(lo, hi);
        let mut c = abi::SwiftCall { func: witness(self.wt, stdlib::proto_collection(), RANGE_GET), self_: self.p, indirect: out, ..Default::default() };
        c.gpr[..3].copy_from_slice(&[r.p, self.ty, self.wt]);
        abi::invoke(&mut c);
        destroy_range(r, self.index);
    }
    /// Element setter of a `MutableCollection`.
    pub fn set(&self, i: u64, value: &Slot) {
        let mwt = conforms(self.ty, stdlib::proto_mutable_collection());
        if mwt < 0x1000 {
            abi::fatal("assignment through a collection that is not a MutableCollection");
        }
        let v = Slot::copy_of(self.element, value.p);
        let mut c = abi::SwiftCall { func: witness(mwt, stdlib::proto_mutable_collection(), SET_ELEMENT), self_: self.p, ..Default::default() };
        c.gpr[..4].copy_from_slice(&[v.p, i, self.ty, mwt]);
        abi::invoke(&mut c);
        v.free();
    }
    /// `replaceSubrange(lo..<hi, with: values)` of a `RangeReplaceableCollection`.
    pub fn replace(&self, lo: u64, hi: u64, values: Values) {
        let rwt = conforms(self.ty, stdlib::proto_range_replaceable_collection());
        if rwt < 0x1000 {
            values.destroy();
            abi::fatal("mutation of a collection that is not a RangeReplaceableCollection");
        }
        let (arr_md, arr_wt) = array_type(self.element);
        let arr = Slot::new(arr_md);
        wr64(arr.p, values.into_array());
        let r = self.range(lo, hi);
        let mut c = abi::SwiftCall { func: witness(rwt, stdlib::proto_range_replaceable_collection(), RR_REPLACE), self_: self.p, ..Default::default() };
        c.gpr[..6].copy_from_slice(&[r.p, arr.p, arr_md, arr_wt, self.ty, rwt]);
        abi::invoke(&mut c);
        arr.free(); // taken by the callee (`__owned`)
        destroy_range(r, self.index);
    }
}

fn heap_alloc(n: u64) -> u64 {
    super::heap::swift_slowAlloc(n as usize, 15)
}

fn range_of(index: u64) -> u64 {
    let args = [index];
    generic::swift_getGenericMetadata(metadata::STATE_COMPLETE, args.as_ptr() as u64, stdlib::desc_range()).value
}

fn destroy_range(r: Slot, index: u64) {
    let stride = metadata::stride_of(index) as u64;
    metadata::vwt_destroy(index, r.p);
    metadata::vwt_destroy(index, r.p + stride);
    r.free();
}

/// `[Element]` metadata and its `Collection` conformance.
fn array_type(element: u64) -> (u64, u64) {
    let args = [element];
    let md = generic::swift_getGenericMetadata(metadata::STATE_COMPLETE, args.as_ptr() as u64, stdlib::desc_array()).value;
    (md, conforms(md, stdlib::proto_collection()))
}

fn coll(f: &Frame, ty: u64) -> Coll {
    Coll::new(f.self_, ty).unwrap_or_else(|| abi::fatal(&format!("{} is not a Collection", generic::type_name(ty, true))))
}

/// Element at index position `k` (0-based), by walking the sequence.
fn nth(c: &Coll, k: usize) -> Option<Slot> {
    let mut at = 0;
    let mut out = None;
    for_each(c.p, c.ty, c.seq_wt(), &mut |e| {
        if at == k {
            out = Some(Slot::copy_of(c.element, e));
            return false;
        }
        at += 1;
        true
    });
    out
}


const SUBSCRIPT_GET: &str = "_$sSly7ElementQz5IndexQzcigTq";
const SUBSCRIPT_READ: &str = "_$sSly7ElementQz5IndexQzcirTq";

/// `collection[i]` copied into `out`, through the conformance's getter or its `_read` coroutine.
///
/// A yield-once coroutine takes a caller-provided frame buffer as its first argument and returns
/// the continuation and the address of the yielded value; resuming the continuation with
/// `unwind = false` ends the access.
pub(crate) fn read_element(p: u64, ty: u64, wt: u64, i: u64, out: u64) {
    let proto = stdlib::proto_collection();
    let element = {
        let seq = conforms(ty, stdlib::proto_sequence());
        element_type(ty, seq)
    };
    let get = witness(wt, proto, SUBSCRIPT_GET);
    if get >= 0x1000 {
        let mut c = abi::SwiftCall { func: get, self_: p, indirect: out, ..Default::default() };
        c.gpr[..3].copy_from_slice(&[i, ty, wt]);
        abi::invoke(&mut c);
        return;
    }
    let read = witness(wt, proto, SUBSCRIPT_READ);
    if read < 0x1000 {
        abi::fatal(&format!("{} has no subscript witness", generic::type_name(ty, true)));
    }
    let frame = [0u64; 16];
    let mut c = abi::SwiftCall { func: read, self_: p, ..Default::default() };
    c.gpr[..4].copy_from_slice(&[frame.as_ptr() as u64, i, ty, wt]);
    abi::invoke(&mut c);
    let (resume, yielded) = (c.ret[0], c.ret[1]);
    metadata::vwt_init_with_copy(element, out, yielded);
    if resume >= 0x1000 {
        let mut k = abi::SwiftCall { func: resume, ..Default::default() };
        k.gpr[..2].copy_from_slice(&[frame.as_ptr() as u64, 0]);
        abi::invoke(&mut k);
    }
}

// IndexingIterator<Elements>.next() -> Elements.Element?   (IndexingIterator md) self=&iterator
// IndexingIterator { _elements: Elements, _position: Elements.Index }
extern "C" fn body_indexing_next(f: &mut Frame) {
    let md = f.arg(0);
    let ty = rd64(md + 16);
    let Some(c) = Coll::new(f.self_, ty) else {
        abi::fatal("IndexingIterator over a type that is not a Collection");
    };
    let pos = f.self_ + abi::rd32(md + 8 * 4) as u64;
    let end = c.end();
    if c.same(pos, end.p) {
        end.destroy();
        store_optional(f.indirect, c.element, None);
        return;
    }
    end.destroy();
    let e = Slot::new(c.element);
    c.get(pos, e.p);
    let next = c.after(pos);
    metadata::vwt_assign_with_take(c.index, pos, next.p);
    next.free();
    store_optional(f.indirect, c.element, Some(e));
}
crate::swift_entry!(obuntu_indexing_next_generic, body_indexing_next);

/// Writes `IndexingIterator(_elements: copy of the collection, _position: startIndex)`.
pub(crate) fn make_indexing_iterator(p: u64, ty: u64, out: u64) {
    let c = Coll::new(p, ty).unwrap_or_else(|| abi::fatal("makeIterator() on a type that is not a Collection"));
    let md = stdlib::md_indexing_iterator(ty);
    metadata::vwt_init_with_copy(ty, out, p);
    let s = c.start();
    metadata::vwt_init_with_take(c.index, out + abi::rd32(md + 8 * 4) as u64, s.p);
    s.free();
}

// Sequence.makeIterator() default: a Collection iterates with IndexingIterator<Self>; a sequence
// that is its own iterator returns itself.   (Self, wt) self=&value (consumed)
extern "C" fn body_default_make_iterator(f: &mut Frame) {
    let ty = f.arg(0);
    if conforms(ty, stdlib::proto_collection()) >= 0x1000 {
        make_indexing_iterator(f.self_, ty, f.indirect);
        metadata::vwt_destroy(ty, f.self_);
    } else {
        metadata::vwt_init_with_take(ty, f.indirect, f.self_);
    }
}
crate::swift_entry!(obuntu_default_make_iterator, body_default_make_iterator);

/// The default `makeIterator()` entry.
pub fn default_make_iterator() -> u64 {
    crate::entry_addr!(obuntu_default_make_iterator)
}

/// The Rust body of the generic `IndexingIterator.next()`.
pub fn indexing_next_body() -> u64 {
    body_indexing_next as *const () as u64
}

// ---------------------------------------------------------------- Collection

// isEmpty / count / underestimatedCount   (Self, Collection)
extern "C" fn body_is_empty(f: &mut Frame) {
    let c = coll(f, f.arg(0));
    let (s, e) = (c.start(), c.end());
    let empty = c.same(s.p, e.p);
    s.destroy();
    e.destroy();
    f.ret1(empty as u64);
}
crate::swift_entry!(obuntu_col_is_empty_generic, body_is_empty);

extern "C" fn body_count(f: &mut Frame) {
    let c = coll(f, f.arg(0));
    let mut n = 0u64;
    for_each(c.p, c.ty, c.seq_wt(), &mut |_| {
        n += 1;
        true
    });
    f.ret1(n);
}
crate::swift_entry!(obuntu_col_count, body_count);

// first: Element?   (Self, Collection) -> indirect
extern "C" fn body_first(f: &mut Frame) {
    let c = coll(f, f.arg(0));
    store_optional(f.indirect, c.element, nth(&c, 0));
}
crate::swift_entry!(obuntu_col_first, body_first);

/// First index whose element satisfies `test`; errors from `test` go to the caller.
fn first_index(f: &mut Frame, c: &Coll, test: &mut dyn FnMut(u64) -> Result<bool, u64>) -> Option<Slot> {
    let indices = c.indices();
    let mut found = None;
    let mut k = 0;
    let mut error = 0;
    for_each(c.p, c.ty, c.seq_wt(), &mut |e| {
        match test(e) {
            Ok(true) => {
                found = Some(k);
                false
            }
            Ok(false) => {
                k += 1;
                true
            }
            Err(x) => {
                error = x;
                false
            }
        }
    });
    f.error = error;
    let mut out = None;
    for (i, s) in indices.into_iter().enumerate() {
        if Some(i) == found {
            out = Some(s);
        } else {
            s.destroy();
        }
    }
    out
}

// firstIndex(where:)   (fn, ctx, Self, Collection) -> indirect Index?
extern "C" fn body_first_index_where(f: &mut Frame) {
    let (func, ctx) = (f.arg(0), f.arg(1));
    let c = coll(f, f.arg(2));
    let r = first_index(f, &c, &mut |e| call(func, ctx, &[e], 0).map(|v| v & 1 != 0));
    if f.error == 0 {
        store_optional(f.indirect, c.index, r);
    } else if let Some(s) = r {
        s.destroy();
    }
}
crate::swift_entry!(obuntu_col_first_index_where, body_first_index_where);

// firstIndex(of:) where Element: Equatable   (&element, Self, Collection, Equatable)
extern "C" fn body_first_index_of(f: &mut Frame) {
    let (wanted, eq) = (f.arg(0), f.arg(3));
    let c = coll(f, f.arg(1));
    let el = c.element;
    let r = first_index(f, &c, &mut |e| Ok(equal(e, wanted, el, eq)));
    store_optional(f.indirect, c.index, r);
}
crate::swift_entry!(obuntu_col_first_index_of, body_first_index_of);

// index(_:offsetBy:limitedBy:)   (&i, n, &limit, Self, wt) -> indirect Index?
extern "C" fn body_index_offset_limited(f: &mut Frame) {
    let c = coll(f, f.arg(3));
    let r = c.offset(f.arg(0), f.arg(1) as i64, Some(f.arg(2)));
    store_optional(f.indirect, c.index, r);
}
crate::swift_entry!(obuntu_col_index_offset_limited, body_index_offset_limited);

// formIndex(_:offsetBy:)   (&i inout, n, Self, wt)
extern "C" fn body_form_index_offset(f: &mut Frame) {
    let c = coll(f, f.arg(2));
    if let Some(s) = c.offset(f.arg(0), f.arg(1) as i64, None) {
        metadata::vwt_assign_with_take(c.index, f.arg(0), s.p);
        s.free();
    }
}
crate::swift_entry!(obuntu_col_form_index_offset, body_form_index_offset);

/// `self[lo..<hi]` where the bounds come from indices relative to start and end.
fn slice_between(f: &mut Frame, c: &Coll, lo: Slot, hi: Slot) {
    c.slice(lo.p, hi.p, f.indirect);
    lo.destroy();
    hi.destroy();
}

/// `i` moved `n` steps towards `limit`, stopping there.
fn clamp_offset(c: &Coll, i: u64, n: i64, limit: u64) -> Slot {
    c.offset(i, n, Some(limit)).unwrap_or_else(|| Slot::copy_of(c.index, limit))
}

// prefix(_ maxLength:)   (n, Self, wt) -> SubSequence
extern "C" fn body_prefix(f: &mut Frame) {
    let n = f.arg(0) as i64;
    if n < 0 {
        abi::fatal("Can't take a prefix of negative length from a collection");
    }
    let c = coll(f, f.arg(1));
    let (s, e) = (c.start(), c.end());
    let hi = clamp_offset(&c, s.p, n, e.p);
    e.destroy();
    slice_between(f, &c, s, hi);
}
crate::swift_entry!(obuntu_col_prefix, body_prefix);

// dropFirst(_ k:)   (k, Self, wt) -> SubSequence
extern "C" fn body_drop_first(f: &mut Frame) {
    let n = f.arg(0) as i64;
    if n < 0 {
        abi::fatal("Can't drop a negative number of elements from a collection");
    }
    let c = coll(f, f.arg(1));
    let (s, e) = (c.start(), c.end());
    let lo = clamp_offset(&c, s.p, n, e.p);
    s.destroy();
    slice_between(f, &c, lo, e);
}
crate::swift_entry!(obuntu_col_drop_first, body_drop_first);

// prefix(upTo:) / suffix(from:)   (&index, Self, wt) -> SubSequence
extern "C" fn body_prefix_up_to(f: &mut Frame) {
    let c = coll(f, f.arg(1));
    let s = c.start();
    let hi = Slot::copy_of(c.index, f.arg(0));
    slice_between(f, &c, s, hi);
}
crate::swift_entry!(obuntu_col_prefix_up_to, body_prefix_up_to);
extern "C" fn body_suffix_from(f: &mut Frame) {
    let c = coll(f, f.arg(1));
    let lo = Slot::copy_of(c.index, f.arg(0));
    let e = c.end();
    slice_between(f, &c, lo, e);
}
crate::swift_entry!(obuntu_col_suffix_from, body_suffix_from);

// subscript<R: RangeExpression>(r: R) -> SubSequence where R.Bound == Index
// (&r, Self, R, Collection, R: RangeExpression)
extern "C" fn body_subscript_range_expr(f: &mut Frame) {
    let (r, r_md, r_wt) = (f.arg(0), f.arg(2), f.arg(4));
    let c = coll(f, f.arg(1));
    let range = Slot { p: heap_alloc(metadata::stride_of(c.index) as u64 * 2 + 16), ty: range_of(c.index) };
    let rel = witness(r_wt, conformance_proto_range_expression(), RANGE_RELATIVE);
    let mut sc = abi::SwiftCall { func: rel, self_: r, indirect: range.p, ..Default::default() };
    sc.gpr[..5].copy_from_slice(&[c.p, c.ty, c.wt, r_md, r_wt]);
    abi::invoke(&mut sc);
    let stride = metadata::stride_of(c.index) as u64;
    c.slice(range.p, range.p + stride, f.indirect);
    destroy_range(range, c.index);
}
crate::swift_entry!(obuntu_col_subscript_range_expr, body_subscript_range_expr);

fn conformance_proto_range_expression() -> u64 {
    stdlib::swift_protocol("RangeExpression")
}

// subscript(x: UnboundedRange) -> SubSequence   (fn, ctx, Self, wt)
extern "C" fn body_subscript_unbounded(f: &mut Frame) {
    let c = coll(f, f.arg(2));
    let (s, e) = (c.start(), c.end());
    slice_between(f, &c, s, e);
}
crate::swift_entry!(obuntu_col_subscript_unbounded, body_subscript_unbounded);

// _copyToContiguousArray()   (Self, wt) -> ContiguousArray<Element>
extern "C" fn body_copy_to_contiguous(f: &mut Frame) {
    let ty = f.arg(0);
    let seq = conforms(ty, stdlib::proto_sequence());
    let v = collect(f.self_, ty, seq);
    f.ret1(v.into_array());
}
crate::swift_entry!(obuntu_col_copy_to_contiguous, body_copy_to_contiguous);

// Collection where SubSequence == Slice<Self>: subscript(bounds: Range<Index>) -> Slice<Self>
// (&range, Self, wt). Slice is { _startIndex, _endIndex, _base }.
extern "C" fn body_slice_subscript(f: &mut Frame) {
    let c = coll(f, f.arg(1));
    let stride = metadata::stride_of(c.index) as u64;
    let base_align = metadata::align_mask_of(c.ty) as u64;
    let base_off = (2 * stride + base_align) & !base_align;
    metadata::vwt_init_with_copy(c.index, f.indirect, f.arg(0));
    metadata::vwt_init_with_copy(c.index, f.indirect + stride, f.arg(0) + stride);
    metadata::vwt_init_with_copy(c.ty, f.indirect + base_off, c.p);
}
crate::swift_entry!(obuntu_col_slice_subscript, body_slice_subscript);

// Slice.formIndex(after:)   (&i, Slice<Base>) self=&slice
extern "C" fn body_slice_form_index_after(f: &mut Frame) {
    let slice_md = f.arg(1);
    let base_ty = rd64(generic::generic_args_ptr(slice_md));
    let Some(probe) = Coll::new(f.self_, base_ty).map(|c| c.index) else { return };
    let stride = metadata::stride_of(probe) as u64;
    let base_align = metadata::align_mask_of(base_ty) as u64;
    let base_off = (2 * stride + base_align) & !base_align;
    let Some(c) = Coll::new(f.self_ + base_off, base_ty) else { return };
    let next = c.after(f.arg(0));
    metadata::vwt_assign_with_take(c.index, f.arg(0), next.p);
    next.free();
}
crate::swift_entry!(obuntu_slice_form_index_after, body_slice_form_index_after);

// ---------------------------------------------------------------- BidirectionalCollection

// last: Element?   (Self, wt)
extern "C" fn body_last(f: &mut Frame) {
    let c = coll(f, f.arg(0));
    let v = c.elements();
    let r = v.slots.last().map(|s| Slot::copy_of(c.element, s.p));
    v.destroy();
    store_optional(f.indirect, c.element, r);
}
crate::swift_entry!(obuntu_col_last, body_last);

// last(where:) / lastIndex(where:)   (fn, ctx, Self, wt)
fn last_match(f: &mut Frame, c: &Coll, func: u64, ctx: u64) -> Option<usize> {
    let v = c.elements();
    let mut hit = None;
    for (i, s) in v.slots.iter().enumerate().rev() {
        match call(func, ctx, &[s.p], 0) {
            Ok(r) if r & 1 != 0 => {
                hit = Some(i);
                break;
            }
            Ok(_) => {}
            Err(x) => {
                f.error = x;
                break;
            }
        }
    }
    v.destroy();
    hit
}
extern "C" fn body_last_where(f: &mut Frame) {
    let (func, ctx) = (f.arg(0), f.arg(1));
    let c = coll(f, f.arg(2));
    let hit = last_match(f, &c, func, ctx);
    if f.error == 0 {
        store_optional(f.indirect, c.element, hit.and_then(|k| nth(&c, k)));
    }
}
crate::swift_entry!(obuntu_col_last_where, body_last_where);
extern "C" fn body_last_index_where(f: &mut Frame) {
    let (func, ctx) = (f.arg(0), f.arg(1));
    let c = coll(f, f.arg(2));
    let hit = last_match(f, &c, func, ctx);
    if f.error == 0 {
        let mut idx = c.indices();
        let r = hit.map(|k| idx.remove(k));
        idx.into_iter().for_each(Slot::destroy);
        store_optional(f.indirect, c.index, r);
    }
}
crate::swift_entry!(obuntu_col_last_index_where, body_last_index_where);

// dropLast(_ k:) / suffix(_ maxLength:)   (n, Self, wt) -> SubSequence
extern "C" fn body_drop_last(f: &mut Frame) {
    let n = f.arg(0) as i64;
    if n < 0 {
        abi::fatal("Can't drop a negative number of elements from a collection");
    }
    let c = coll(f, f.arg(1));
    let (s, e) = (c.start(), c.end());
    let hi = clamp_offset(&c, e.p, -n, s.p);
    e.destroy();
    slice_between(f, &c, s, hi);
}
crate::swift_entry!(obuntu_col_drop_last, body_drop_last);
extern "C" fn body_suffix(f: &mut Frame) {
    let n = f.arg(0) as i64;
    if n < 0 {
        abi::fatal("Can't take a suffix of negative length from a collection");
    }
    let c = coll(f, f.arg(1));
    let (s, e) = (c.start(), c.end());
    let lo = clamp_offset(&c, e.p, -n, s.p);
    s.destroy();
    slice_between(f, &c, lo, e);
}
crate::swift_entry!(obuntu_col_suffix, body_suffix);

// ---------------------------------------------------------------- RangeReplaceableCollection

fn values_of_one(ty: u64, p: u64) -> Values {
    let mut v = Values::new(ty);
    v.push_copy(p);
    v
}

fn take_value(ty: u64, p: u64) {
    metadata::vwt_destroy(ty, p);
}

// append(_ newElement: __owned Element)   (&e, Self, wt)
extern "C" fn body_append(f: &mut Frame) {
    let c = coll(f, f.arg(1));
    let e = c.end();
    c.replace(e.p, e.p, values_of_one(c.element, f.arg(0)));
    e.destroy();
    take_value(c.element, f.arg(0));
}
crate::swift_entry!(obuntu_rr_append, body_append);

// append<S: Sequence>(contentsOf: __owned S)   (&s, Self, S, wt, S: Sequence)
extern "C" fn body_append_contents(f: &mut Frame) {
    let (s, s_md, s_wt) = (f.arg(0), f.arg(2), f.arg(4));
    let c = coll(f, f.arg(1));
    let v = collect(s, s_md, s_wt);
    let e = c.end();
    c.replace(e.p, e.p, v);
    e.destroy();
    metadata::vwt_destroy(s_md, s);
}
crate::swift_entry!(obuntu_rr_append_contents, body_append_contents);

// insert(_ newElement: __owned Element, at: Index)   (&e, &i, Self, wt)
extern "C" fn body_insert(f: &mut Frame) {
    let c = coll(f, f.arg(2));
    c.replace(f.arg(1), f.arg(1), values_of_one(c.element, f.arg(0)));
    take_value(c.element, f.arg(0));
}
crate::swift_entry!(obuntu_rr_insert, body_insert);

// insert<C: Collection>(contentsOf: __owned C, at: Index)   (&c, &i, Self, C, wt, C: Collection)
extern "C" fn body_insert_contents(f: &mut Frame) {
    let (src, src_md) = (f.arg(0), f.arg(3));
    let c = coll(f, f.arg(2));
    let v = collect(src, src_md, conforms(src_md, stdlib::proto_sequence()));
    c.replace(f.arg(1), f.arg(1), v);
    metadata::vwt_destroy(src_md, src);
}
crate::swift_entry!(obuntu_rr_insert_contents, body_insert_contents);

/// Removes the element at `i`, returning it.
fn remove_at(c: &Coll, i: u64) -> Slot {
    let end = c.end();
    if c.same(i, end.p) {
        abi::fatal("Index out of range (remove at endIndex)");
    }
    end.destroy();
    let idx = c.indices();
    let k = idx.iter().position(|s| c.same(s.p, i)).unwrap_or_else(|| abi::fatal("Index out of range"));
    idx.into_iter().for_each(Slot::destroy);
    let removed = nth(c, k).unwrap();
    let next = c.after(i);
    c.replace(i, next.p, Values::new(c.element));
    next.destroy();
    removed
}

// remove(at:) -> Element   (&i, Self, wt)
extern "C" fn body_remove_at(f: &mut Frame) {
    let c = coll(f, f.arg(1));
    let i = Slot::copy_of(c.index, f.arg(0));
    let r = remove_at(&c, i.p);
    i.destroy();
    sequence::finish_value(f, r);
}
crate::swift_entry!(obuntu_rr_remove_at, body_remove_at);

// removeFirst() -> Element   (Self, wt)
extern "C" fn body_remove_first(f: &mut Frame) {
    let c = coll(f, f.arg(0));
    let s = c.start();
    let r = remove_at(&c, s.p);
    s.destroy();
    sequence::finish_value(f, r);
}
crate::swift_entry!(obuntu_rr_remove_first, body_remove_first);

// removeFirst(_ k:)   (k, Self, wt)
extern "C" fn body_remove_first_n(f: &mut Frame) {
    let n = f.arg(0) as i64;
    if n < 0 {
        abi::fatal("Number of elements to remove should be non-negative");
    }
    let c = coll(f, f.arg(1));
    let s = c.start();
    let hi = c.offset(s.p, n, None).unwrap();
    c.replace(s.p, hi.p, Values::new(c.element));
    s.destroy();
    hi.destroy();
}
crate::swift_entry!(obuntu_rr_remove_first_n, body_remove_first_n);

// removeSubrange(_ bounds: Range<Index>)   (&range, Self, wt)
extern "C" fn body_remove_subrange(f: &mut Frame) {
    let c = coll(f, f.arg(1));
    let stride = metadata::stride_of(c.index) as u64;
    c.replace(f.arg(0), f.arg(0) + stride, Values::new(c.element));
}
crate::swift_entry!(obuntu_rr_remove_subrange, body_remove_subrange);

// removeSubrange<R: RangeExpression>(_ bounds: R)   (&r, Self, R, wt, R: RangeExpression)
extern "C" fn body_remove_subrange_expr(f: &mut Frame) {
    let (r, r_md, r_wt) = (f.arg(0), f.arg(2), f.arg(4));
    let c = coll(f, f.arg(1));
    let stride = metadata::stride_of(c.index) as u64;
    let range = Slot { p: heap_alloc(stride * 2 + 16), ty: range_of(c.index) };
    let rel = witness(r_wt, conformance_proto_range_expression(), RANGE_RELATIVE);
    let mut sc = abi::SwiftCall { func: rel, self_: r, indirect: range.p, ..Default::default() };
    sc.gpr[..5].copy_from_slice(&[c.p, c.ty, c.wt, r_md, r_wt]);
    abi::invoke(&mut sc);
    c.replace(range.p, range.p + stride, Values::new(c.element));
    destroy_range(range, c.index);
}
crate::swift_entry!(obuntu_rr_remove_subrange_expr, body_remove_subrange_expr);

// removeAll(keepingCapacity:)   (keep, Self, wt)
extern "C" fn body_remove_all(f: &mut Frame) {
    let c = coll(f, f.arg(1));
    let (s, e) = (c.start(), c.end());
    c.replace(s.p, e.p, Values::new(c.element));
    s.destroy();
    e.destroy();
}
crate::swift_entry!(obuntu_rr_remove_all, body_remove_all);

// _customRemoveLast() -> Element?   the stdlib default has no fast path and answers nil
extern "C" fn body_custom_remove_last(f: &mut Frame) {
    let c = coll(f, f.arg(0));
    store_optional(f.indirect, c.element, None);
}
crate::swift_entry!(obuntu_rr_custom_remove_last, body_custom_remove_last);

/// A fresh empty `Self` from `init()`, in `out`.
fn make_empty(ty: u64, out: u64) {
    let rwt = conforms(ty, stdlib::proto_range_replaceable_collection());
    let mut c = abi::SwiftCall { func: witness(rwt, stdlib::proto_range_replaceable_collection(), RR_INIT), self_: ty, indirect: out, ..Default::default() };
    c.gpr[..2].copy_from_slice(&[ty, rwt]);
    abi::invoke(&mut c);
}

/// Appends `v` to the collection at `out`.
fn append_values(ty: u64, out: u64, v: Values) {
    let c = Coll::new(out, ty).unwrap();
    let e = c.end();
    c.replace(e.p, e.p, v);
    e.destroy();
}

// init(repeating:count:)   (&e, n, Self, wt) -> indirect Self
extern "C" fn body_init_repeating(f: &mut Frame) {
    let (e, n, ty) = (f.arg(0), f.arg(1) as i64, f.arg(2));
    if n < 0 {
        abi::fatal("Can't construct a collection with a negative count");
    }
    make_empty(ty, f.indirect);
    let el = Coll::new(f.indirect, ty).unwrap().element;
    let mut v = Values::new(el);
    for _ in 0..n {
        v.push_copy(e);
    }
    append_values(ty, f.indirect, v);
    metadata::vwt_destroy(el, e);
}
crate::swift_entry!(obuntu_rr_init_repeating, body_init_repeating);

// init<S: Sequence>(_ elements: S)   (&s, Self, S, wt, S: Sequence) -> indirect Self
extern "C" fn body_init_sequence(f: &mut Frame) {
    let (s, ty, s_md, s_wt) = (f.arg(0), f.arg(1), f.arg(2), f.arg(4));
    make_empty(ty, f.indirect);
    append_values(ty, f.indirect, collect(s, s_md, s_wt));
    metadata::vwt_destroy(s_md, s);
}
crate::swift_entry!(obuntu_rr_init_sequence, body_init_sequence);

// static + (lhs: Self, rhs: Other) -> Self   (&lhs, &rhs, Self, Other, wt, Other: Sequence)
extern "C" fn body_plus(f: &mut Frame) {
    let (lhs, rhs, ty, o_md, o_wt) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(5));
    metadata::vwt_init_with_copy(ty, f.indirect, lhs);
    append_values(ty, f.indirect, collect(rhs, o_md, o_wt));
}
crate::swift_entry!(obuntu_rr_plus, body_plus);

// removeLast() -> Element / removeLast(_ k:) / popLast() -> Element?   (Self: Bidirectional & RRC)
fn last_index(c: &Coll) -> Option<Slot> {
    let (s, e) = (c.start(), c.end());
    let r = if c.same(s.p, e.p) { None } else { c.before(e.p) };
    s.destroy();
    e.destroy();
    r
}
extern "C" fn body_remove_last(f: &mut Frame) {
    let c = coll(f, f.arg(0));
    let i = last_index(&c).unwrap_or_else(|| abi::fatal("Can't remove last element from an empty collection"));
    let r = remove_at(&c, i.p);
    i.destroy();
    sequence::finish_value(f, r);
}
crate::swift_entry!(obuntu_rr_remove_last, body_remove_last);
extern "C" fn body_remove_last_n(f: &mut Frame) {
    let n = f.arg(0) as i64;
    if n < 0 {
        abi::fatal("Number of elements to remove should be non-negative");
    }
    let c = coll(f, f.arg(1));
    let e = c.end();
    let lo = c.offset(e.p, -n, None).unwrap();
    c.replace(lo.p, e.p, Values::new(c.element));
    lo.destroy();
    e.destroy();
}
crate::swift_entry!(obuntu_rr_remove_last_n, body_remove_last_n);
extern "C" fn body_pop_last(f: &mut Frame) {
    let c = coll(f, f.arg(0));
    let r = last_index(&c).map(|i| {
        let v = remove_at(&c, i.p);
        i.destroy();
        v
    });
    store_optional(f.indirect, c.element, r);
}
crate::swift_entry!(obuntu_rr_pop_last, body_pop_last);

// removeAll(where:)   (fn, ctx, Self, wt, MutableCollection wt)
extern "C" fn body_remove_all_where(f: &mut Frame) {
    let (func, ctx) = (f.arg(0), f.arg(1));
    let c = coll(f, f.arg(2));
    let all = c.elements();
    let mut keep = Values::new(c.element);
    for s in &all.slots {
        match call(func, ctx, &[s.p], 0) {
            Ok(r) if r & 1 != 0 => {}
            Ok(_) => keep.push_copy(s.p),
            Err(x) => {
                f.error = x;
                break;
            }
        }
    }
    all.destroy();
    if f.error != 0 {
        keep.destroy();
        return;
    }
    let (s, e) = (c.start(), c.end());
    c.replace(s.p, e.p, keep);
    s.destroy();
    e.destroy();
}
crate::swift_entry!(obuntu_rr_remove_all_where, body_remove_all_where);

// ---------------------------------------------------------------- MutableCollection

/// Writes `values` back over the collection, element by element, in index order.
fn write_back(c: &Coll, values: Values) {
    for (i, v) in c.indices().into_iter().zip(values.slots.iter()) {
        c.set(i.p, v);
        i.destroy();
    }
    values.destroy();
}

// reverse()   (Self, MutableCollection, BidirectionalCollection)
extern "C" fn body_reverse(f: &mut Frame) {
    let c = coll(f, f.arg(0));
    let mut v = c.elements();
    v.slots.reverse();
    write_back(&c, v);
}
crate::swift_entry!(obuntu_mc_reverse, body_reverse);

// sort() where Element: Comparable   (Self, MC, RAC, Comparable)
extern "C" fn body_sort(f: &mut Frame) {
    let cmp = f.arg(3);
    let c = coll(f, f.arg(0));
    let el = c.element;
    let mut v = c.elements();
    sequence::sort(&mut v, &mut |a, b| Ok(sequence::less_than(a, b, el, cmp)));
    write_back(&c, v);
}
crate::swift_entry!(obuntu_mc_sort, body_sort);

// sort(by:)   (fn, ctx, Self, MC, RAC)
extern "C" fn body_sort_by(f: &mut Frame) {
    let (func, ctx) = (f.arg(0), f.arg(1));
    let c = coll(f, f.arg(2));
    let mut v = c.elements();
    let err = sequence::sort(&mut v, &mut |a, b| call(func, ctx, &[a, b], 0).map(|r| r & 1 != 0));
    if err != 0 {
        f.error = err;
        v.destroy();
        return;
    }
    write_back(&c, v);
}
crate::swift_entry!(obuntu_mc_sort_by, body_sort_by);

// shuffle<G: RandomNumberGenerator>(using: inout G)   (&g, Self, G, MC, RAC, G: RNG)
extern "C" fn body_shuffle(f: &mut Frame) {
    let (g, g_md, g_wt) = (f.arg(0), f.arg(2), f.arg(5));
    let c = coll(f, f.arg(1));
    let mut v = c.elements();
    let next = witness(g_wt, rng_proto(), RNG_NEXT);
    let n = v.slots.len();
    // Fisher-Yates driven by the caller's generator, as the stdlib does.
    for i in (1..n).rev() {
        let r = abi::call_self(next, g, &[g_md, g_wt]).0;
        let j = (((r as u128) * ((i + 1) as u128)) >> 64) as usize;
        v.slots.swap(i, j);
    }
    write_back(&c, v);
}
crate::swift_entry!(obuntu_mc_shuffle, body_shuffle);

fn rng_proto() -> u64 {
    stdlib::swift_protocol("RandomNumberGenerator")
}

// partition(by:) -> Index   (fn, ctx, Self, MC, BC): elements for which the predicate is false
// come first (keeping no particular order, as documented), the returned index starts the rest.
extern "C" fn body_partition(f: &mut Frame) {
    let (func, ctx) = (f.arg(0), f.arg(1));
    let c = coll(f, f.arg(2));
    let all = c.elements();
    let (mut lo, mut hi) = (Values::new(c.element), Values::new(c.element));
    for s in &all.slots {
        match call(func, ctx, &[s.p], 0) {
            Ok(r) if r & 1 != 0 => hi.push_copy(s.p),
            Ok(_) => lo.push_copy(s.p),
            Err(x) => {
                f.error = x;
                break;
            }
        }
    }
    all.destroy();
    if f.error != 0 {
        lo.destroy();
        hi.destroy();
        return;
    }
    let pivot = lo.slots.len();
    let mut joined = lo;
    joined.slots.extend(hi.slots);
    write_back(&c, joined);
    let s = c.start();
    let p = c.offset(s.p, pivot as i64, None).unwrap();
    s.destroy();
    sequence::finish_value(f, p);
}
crate::swift_entry!(obuntu_mc_partition, body_partition);


// ---------------------------------------------------------------- hashed storage

/// First occupied bucket at or after `from`, or the bucket count when there is none.
fn occupied_from(words: u64, mask: u64, from: u64) -> u64 {
    let n = mask + 1;
    let mut b = from;
    while b < n {
        let w = rd64(words + (b >> 6) * 8) >> (b & 63);
        if w == 0 {
            b = (b | 63) + 1;
            continue;
        }
        b += w.trailing_zeros() as u64;
        return b.min(n);
    }
    n
}

// _HashTable.startBucket   self = (words, bucketMask)
extern "C" fn body_hash_start_bucket(f: &mut Frame) {
    f.ret1(occupied_from(f.arg(0), f.arg(1), 0));
}
crate::swift_entry!(obuntu_hashtable_start_bucket, body_hash_start_bucket);

// _HashTable.occupiedBucket(after:)   (bucket, words, bucketMask)
extern "C" fn body_hash_occupied_after(f: &mut Frame) {
    f.ret1(occupied_from(f.arg(1), f.arg(2), f.arg(0) + 1));
}
crate::swift_entry!(obuntu_hashtable_occupied_after, body_hash_occupied_after);

// Set.update(with: __owned Element) -> Element?   [mutating]  (&new, Set<Element>) self=&set
// Replaces an equal member with the new one and returns the old one, or inserts and returns nil.
extern "C" fn body_set_update(f: &mut Frame) {
    let new = f.arg(0);
    let (el, hashable) = stdlib::set_lvalue_types(f.arg(1), f.arg(2));
    let old = Slot::new(el);
    // `insert` leaves an equal member in place and copies it out; swap the new one in then.
    let keep = Slot::copy_of(el, new);
    let inserted = stdlib::set_insert_element(f.self_, el, hashable, new, old.p);
    if inserted {
        metadata::vwt_destroy(el, old.p);
        old.free();
        keep.destroy();
        store_optional(f.indirect, el, None);
        return;
    }
    let storage = rd64(f.self_);
    let (b, found) = stdlib::hashed_find(storage, el, hashable, keep.p);
    if found {
        let at = rd64(storage + 48) + b as u64 * metadata::stride_of(el) as u64;
        metadata::vwt_assign_with_take(el, at, keep.p);
        keep.free();
    } else {
        keep.destroy();
    }
    store_optional(f.indirect, el, Some(old));
}
crate::swift_entry!(obuntu_set_update, body_set_update);

// Set.isSubset<S: Sequence>(of: S) where S.Element == Element   (&s, self raw, Element, S, Hashable, S wt)
extern "C" fn body_set_is_subset(f: &mut Frame) {
    let (other, raw, el, s_md, hashable, s_wt) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4), f.arg(5));
    let mut set = Values::new(el);
    for_each(other, s_md, s_wt, &mut |e| {
        set.push_copy(e);
        true
    });
    let mut all = true;
    let set_md = {
        let args = [el, hashable];
        generic::swift_getGenericMetadata(metadata::STATE_COMPLETE, args.as_ptr() as u64, stdlib::desc_set()).value
    };
    let mine = Slot::new(set_md);
    wr64(mine.p, raw);
    for_each(mine.p, set_md, conforms(set_md, stdlib::proto_sequence()), &mut |e| {
        all = set.slots.iter().any(|s| equal(s.p, e, el, conforms(el, stdlib::proto_equatable())));
        all
    });
    mine.free();
    set.destroy();
    f.ret1(all as u64);
}
crate::swift_entry!(obuntu_set_is_subset, body_set_is_subset);

// Set.union<S: Sequence>(_ other: __owned S) -> Set   (&s, self raw, Element, S, Hashable, S wt)
extern "C" fn body_set_union(f: &mut Frame) {
    let (other, raw, el, s_md, hashable, s_wt) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4), f.arg(5));
    let mut out = super::heap::swift_retain(raw);
    let slot = &mut out as *mut u64 as u64;
    for_each(other, s_md, s_wt, &mut |e| {
        let c = Slot::copy_of(el, e);
        stdlib::set_insert_element(slot, el, hashable, c.p, 0);
        c.free();
        true
    });
    metadata::vwt_destroy(s_md, other);
    f.ret1(out);
}
crate::swift_entry!(obuntu_set_union, body_set_union);

// Dictionary.merge<S: Sequence>(_ other: __owned S, uniquingKeysWith:) where S.Element == (Key, Value)
// (&s, fn, ctx, Key, Value, S, Hashable, S wt) self=&dict
extern "C" fn body_dict_merge_sequence(f: &mut Frame) {
    let (other, func, ctx) = (f.arg(0), f.arg(1), f.arg(2));
    let a3 = f.arg(3);
    let (k, v, kwt, s_md, s_wt) = if a3 >= 0x1000 && metadata::kind(a3) == metadata::K_STRUCT && rd64(a3 + 8) == stdlib::desc_dictionary() {
        (rd64(a3 + 16), rd64(a3 + 24), rd64(a3 + 32), f.arg(4), f.arg(5))
    } else {
        (a3, f.arg(4), f.arg(6), f.arg(5), f.arg(7))
    };
    let pair = metadata::tuple_metadata(&[k, v], 0);
    let voff = metadata::tuple_elt(pair, 1).1 as u64;
    let mut error = 0;
    for_each(other, s_md, s_wt, &mut |e| {
        let one = stdlib::alloc_dict_storage(k, v, 1);
        let h = stdlib::hash_swift_key(e, k, kwt, rd64(one + 40));
        stdlib::dict_storage_insert(one, k, v, e, e + voff, h, false);
        error = stdlib::dict_merge_into(f.self_, one, func, ctx, k, v, kwt);
        super::heap::swift_release(one);
        error == 0
    });
    metadata::vwt_destroy(s_md, other);
    f.error = error;
}
crate::swift_entry!(obuntu_dict_merge_sequence, body_dict_merge_sequence);


// formIndex(after:) / formIndex(before:)   (&i inout, Self, wt)
extern "C" fn body_form_index_after(f: &mut Frame) {
    let c = coll(f, f.arg(1));
    let n = c.after(f.arg(0));
    metadata::vwt_assign_with_take(c.index, f.arg(0), n.p);
    n.free();
}
crate::swift_entry!(obuntu_col_form_index_after, body_form_index_after);
extern "C" fn body_form_index_before(f: &mut Frame) {
    let c = coll(f, f.arg(1));
    let n = c.before(f.arg(0)).unwrap_or_else(|| abi::fatal("index(before:) on a collection that is not bidirectional"));
    metadata::vwt_assign_with_take(c.index, f.arg(0), n.p);
    n.free();
}
crate::swift_entry!(obuntu_col_form_index_before, body_form_index_before);

// MutableCollection.swapAt(_:_:)   (&i, &j, Self, wt)
extern "C" fn body_swap_at(f: &mut Frame) {
    let (i, j) = (f.arg(0), f.arg(1));
    let c = coll(f, f.arg(2));
    if c.same(i, j) {
        return;
    }
    let idx = c.indices();
    let pos = |x: u64| idx.iter().position(|s| c.same(s.p, x)).unwrap_or_else(|| abi::fatal("Index out of range"));
    let (pi, pj) = (pos(i), pos(j));
    idx.into_iter().for_each(Slot::destroy);
    let (a, b) = (nth(&c, pi).unwrap(), nth(&c, pj).unwrap());
    c.set(i, &b);
    c.set(j, &a);
    a.destroy();
    b.destroy();
}
crate::swift_entry!(obuntu_mc_swap_at, body_swap_at);

// RangeReplaceableCollection._customRemoveLast(_ n:) -> Bool: the stdlib default has no fast path
extern "C" fn body_custom_remove_last_n(f: &mut Frame) {
    f.ret1(0);
}
crate::swift_entry!(obuntu_rr_custom_remove_last_n, body_custom_remove_last_n);

// RangeReplaceableCollection.reserveCapacity(_:): the stdlib default does nothing (capacity is
// only a hint; storage grows as elements are added).
extern "C" fn body_reserve_capacity(_f: &mut Frame) {}
crate::swift_entry!(obuntu_rr_reserve_capacity, body_reserve_capacity);

// ---------------------------------------------------------------- Array's own witnesses

fn array_elem(md: u64) -> u64 {
    rd64(generic::generic_args_ptr(md))
}

/// Native storage of the array value at `slot`, unique and +0 (copying shared or bridged storage).
fn array_unique(slot: u64, el: u64) -> u64 {
    let raw = rd64(slot);
    let native = raw != 0 && raw != stdlib::empty_array_storage() && !super::heap::bridge_is_objc(raw);
    if native && super::heap::swift_isUniquelyReferenced_native(super::heap::bridge_pointer(raw)) {
        return super::heap::bridge_pointer(raw);
    }
    let md = array_type(el).0;
    let v = collect(slot, md, conforms(md, stdlib::proto_sequence()));
    let fresh = v.into_array();
    if raw != 0 && raw != stdlib::empty_array_storage() {
        super::heap::swift_bridgeObjectRelease(raw);
    }
    wr64(slot, fresh);
    fresh
}

// Collection.subscript(bounds: Range<Int>) -> Array (SubSequence)   (&range, Self, wt)
extern "C" fn body_array_range_get(f: &mut Frame) {
    let el = array_elem(f.arg(1));
    let (lo, hi) = (rd64(f.arg(0)) as usize, rd64(f.arg(0) + 8) as usize);
    let raw = rd64(f.self_);
    let n = stdlib::array_count_of(raw);
    if lo > hi || hi > n {
        abi::fatal("Array index is out of range");
    }
    let md = f.arg(1);
    let all = collect(f.self_, md, conforms(md, stdlib::proto_sequence()));
    let mut part = Values::new(el);
    for s in &all.slots[lo..hi] {
        part.push_copy(s.p);
    }
    all.destroy();
    wr64(f.indirect, part.into_array());
}
crate::swift_entry!(obuntu_coll_array_range_get, body_array_range_get);

// BidirectionalCollection.index(before:)   (&i, Self, wt) -> Int
extern "C" fn body_array_index_before(f: &mut Frame) {
    let i = rd64(f.arg(0)).wrapping_sub(1);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, i);
    }
    f.ret1(i);
}
crate::swift_entry!(obuntu_coll_array_index_before, body_array_index_before);

// MutableCollection.subscript(position:) setter   (&newValue owned, &i, Self, wt)
extern "C" fn body_array_set(f: &mut Frame) {
    let el = array_elem(f.arg(2));
    let i = rd64(f.arg(1)) as usize;
    let n = stdlib::array_count_of(rd64(f.self_));
    if i >= n {
        abi::fatal("Index out of range");
    }
    let storage = array_unique(f.self_, el);
    let at = stdlib::array_storage_elems(storage, el) + (i * metadata::stride_of(el)) as u64;
    metadata::vwt_assign_with_take(el, at, f.arg(0));
}
crate::swift_entry!(obuntu_coll_array_set, body_array_set);

// RangeReplaceableCollection.init()   self=metatype, (Self, wt) -> indirect Array
extern "C" fn body_array_init_empty(f: &mut Frame) {
    let e = stdlib::empty_array_storage();
    super::heap::swift_retain(e);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, e);
    }
    f.ret1(e);
}
crate::swift_entry!(obuntu_coll_array_init_empty, body_array_init_empty);

// RangeReplaceableCollection.replaceSubrange(_:with:)   (&range, &newElements owned, C, C wt, Self, wt)
extern "C" fn body_array_replace(f: &mut Frame) {
    let (range, src, c_md, c_wt, md) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4));
    let el = array_elem(md);
    let (lo, hi) = (rd64(range) as usize, rd64(range + 8) as usize);
    let n = stdlib::array_count_of(rd64(f.self_));
    if lo > hi || hi > n {
        abi::fatal("Array replace: subrange extends past the end");
    }
    let all = collect(f.self_, md, conforms(md, stdlib::proto_sequence()));
    let new = collect(src, c_md, conforms(c_md, stdlib::proto_sequence()));
    let _ = c_wt;
    metadata::vwt_destroy(c_md, src);
    let mut out = Values::new(el);
    for s in &all.slots[..lo] {
        out.push_copy(s.p);
    }
    for s in &new.slots {
        out.push_copy(s.p);
    }
    for s in &all.slots[hi..] {
        out.push_copy(s.p);
    }
    all.destroy();
    new.destroy();
    let old = rd64(f.self_);
    wr64(f.self_, out.into_array());
    if old != 0 && old != stdlib::empty_array_storage() {
        super::heap::swift_bridgeObjectRelease(old);
    }
}
crate::swift_entry!(obuntu_coll_array_replace, body_array_replace);

/// Writes `(requirement, witness)` pairs into the witness table `wt` of `proto`.
fn fill(wt: u64, proto: u64, entries: &[(&str, u64)]) {
    let base = super::desc::protocol_requirements_start(proto);
    for (sym, val) in entries {
        if let Some(req) = super::protocols::requirement(sym) {
            wr64(wt + 8 + (req - base), *val);
        }
    }
}

extern "C" fn inst_array_bidi(wt: u64, ty: u64, _: u64) {
    fill(wt, stdlib::proto_bidirectional_collection(), &[
        ("_$sSKSlTb", conforms(ty, stdlib::proto_collection())),
        ("_$sSK5index6before5IndexQzAD_tFTq", crate::entry_addr!(obuntu_coll_array_index_before)),
    ]);
}
extern "C" fn inst_array_random(wt: u64, ty: u64, _: u64) {
    fill(wt, stdlib::proto_random_access_collection(), &[("_$sSkSKTb", conforms(ty, stdlib::proto_bidirectional_collection()))]);
}
extern "C" fn inst_array_mutable(wt: u64, ty: u64, _: u64) {
    fill(wt, stdlib::proto_mutable_collection(), &[
        ("_$sSMSlTb", conforms(ty, stdlib::proto_collection())),
        ("_$sSMy7ElementQz5IndexQzcisTq", crate::entry_addr!(obuntu_coll_array_set)),
    ]);
}
extern "C" fn inst_array_rr(wt: u64, ty: u64, _: u64) {
    fill(wt, stdlib::proto_range_replaceable_collection(), &[
        ("_$sSmSlTb", conforms(ty, stdlib::proto_collection())),
        ("_$sSmxycfCTq", crate::entry_addr!(obuntu_coll_array_init_empty)),
        (RR_REPLACE, crate::entry_addr!(obuntu_coll_array_replace)),
    ]);
}

/// Array's `BidirectionalCollection`, `RandomAccessCollection`, `MutableCollection` and
/// `RangeReplaceableCollection` conformances, as the stdlib declares them.
pub fn array_conformances() -> [u64; 4] {
    static C: OnceLock<[u64; 4]> = OnceLock::new();
    *C.get_or_init(|| {
        let d = stdlib::desc_array();
        [
            stdlib::make_generic_conformance_desc(stdlib::proto_bidirectional_collection(), d, inst_array_bidi),
            stdlib::make_generic_conformance_desc(stdlib::proto_random_access_collection(), d, inst_array_random),
            stdlib::make_generic_conformance_desc(stdlib::proto_mutable_collection(), d, inst_array_mutable),
            stdlib::make_generic_conformance_desc(stdlib::proto_range_replaceable_collection(), d, inst_array_rr),
        ]
    })
}

/// The range subscript Array's `Collection` conformance answers with.
pub fn array_range_get() -> u64 {
    crate::entry_addr!(obuntu_coll_array_range_get)
}

pub fn resolve(name: &str) -> Option<u64> {
    macro_rules! e {
        ($n:ident) => {
            crate::entry_addr!($n)
        };
    }
    Some(match name.strip_prefix("_$s")? {
        "SlsE7isEmptySbvg" => e!(obuntu_col_is_empty_generic),
        "SlsE5countSivg" | "SlsE19underestimatedCountSivg" => e!(obuntu_col_count),
        "SlsE5first7ElementQzSgvg" => e!(obuntu_col_first),
        "SlsE10firstIndex5where0B0QzSgSb7ElementQzKXE_tKF" => e!(obuntu_col_first_index_where),
        "SlsSQ7ElementRpzrlE10firstIndex2of0C0QzSgAB_tF" => e!(obuntu_col_first_index_of),
        "SlsE5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtF" | "SKsE5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtF" => {
            e!(obuntu_col_index_offset_limited)
        }
        "SlsE9formIndex_8offsetByy0B0Qzz_SitF" => e!(obuntu_col_form_index_offset),
        "SlsE6prefixy11SubSequenceQzSiF" => e!(obuntu_col_prefix),
        "SlsE9dropFirsty11SubSequenceQzSiF" => e!(obuntu_col_drop_first),
        "SlsE6prefix4upTo11SubSequenceQz5IndexQz_tF" => e!(obuntu_col_prefix_up_to),
        "SlsE6suffix4from11SubSequenceQz5IndexQz_tF" => e!(obuntu_col_suffix_from),
        "SlsEy11SubSequenceQzqd__cSXRd__5BoundQyd__5IndexRtzluig" | "SMsEy11SubSequenceQzqd__cSXRd__5BoundQyd__5IndexRtzluig" => {
            e!(obuntu_col_subscript_range_expr)
        }
        "SlsEy11SubSequenceQzys15UnboundedRange_OXEcig" => e!(obuntu_col_subscript_unbounded),
        "SlsE22_copyToContiguousArrays0cD0Vy7ElementQzGyF" | "STsE22_copyToContiguousArrays0cD0Vy7ElementQzGyF" => {
            e!(obuntu_col_copy_to_contiguous)
        }
        "Slss5SliceVyxG11SubSequenceRtzrlEyACSny5IndexQzGcig" => e!(obuntu_col_slice_subscript),
        "s5SliceV9formIndex5aftery0C0Qzz_tF" => e!(obuntu_slice_form_index_after),
        "SKsE4last7ElementQzSgvg" => e!(obuntu_col_last),
        "SKsE4last5where7ElementQzSgSbADKXE_tKF" => e!(obuntu_col_last_where),
        "SKsE9lastIndex5where0B0QzSgSb7ElementQzKXE_tKF" => e!(obuntu_col_last_index_where),
        "SKsE8dropLasty11SubSequenceQzSiF" => e!(obuntu_col_drop_last),
        "SKsE6suffixy11SubSequenceQzSiF" => e!(obuntu_col_suffix),
        "SmsE6appendyy7ElementQznF" => e!(obuntu_rr_append),
        "SmsE6append10contentsOfyqd__n_tSTRd__7ElementQyd__ACRtzlF" => e!(obuntu_rr_append_contents),
        "SmsE6insert_2aty7ElementQzn_5IndexQztF" => e!(obuntu_rr_insert),
        "SmsE6insert10contentsOf2atyqd__n_5IndexQztSlRd__7ElementQyd__AFRtzlF" => e!(obuntu_rr_insert_contents),
        "SmsE6remove2at7ElementQz5IndexQz_tF" => e!(obuntu_rr_remove_at),
        "SmsE11removeFirst7ElementQzyF" => e!(obuntu_rr_remove_first),
        "SmsE11removeFirstyySiF" => e!(obuntu_rr_remove_first_n),
        "SmsE14removeSubrangeyySny5IndexQzGF" => e!(obuntu_rr_remove_subrange),
        "SmsE14removeSubrangeyyqd__SXRd__5BoundQyd__5IndexRtzlF" => e!(obuntu_rr_remove_subrange_expr),
        "SmsE9removeAll15keepingCapacityySb_tF" => e!(obuntu_rr_remove_all),
        "SmsE17_customRemoveLast7ElementQzSgyF" => e!(obuntu_rr_custom_remove_last),
        "SmsE9repeating5countx7ElementQz_SitcfC" => e!(obuntu_rr_init_repeating),
        "SmsEyxqd__cSTRd__7ElementQyd__AARtzlufC" => e!(obuntu_rr_init_sequence),
        "SmsE1poiyxx_qd__tSTRd__7ElementQyd__ABRtzlFZ" => e!(obuntu_rr_plus),
        "SmsSKRzrlE10removeLast7ElementSTQzyF" => e!(obuntu_rr_remove_last),
        "SmsSKRzrlE10removeLastyySiF" => e!(obuntu_rr_remove_last_n),
        "SmsSKRzrlE7popLast7ElementSTQzSgyF" => e!(obuntu_rr_pop_last),
        "SmsSMRzrlE9removeAll5whereySb7ElementSTQzKXE_tKF" => e!(obuntu_rr_remove_all_where),
        "SMsSKRzrlE7reverseyyF" => e!(obuntu_mc_reverse),
        "SMsSkRzSL7ElementSTRpzrlE4sortyyF" => e!(obuntu_mc_sort),
        "SMsSkRzrlE4sort2byySb7ElementSTQz_ADtKXE_tKF" => e!(obuntu_mc_sort_by),
        "SMsSkRzrlE7shuffle5usingyqd__z_tSGRd__lF" => e!(obuntu_mc_shuffle),
        "SMsSKRzrlE9partition2by5IndexSlQzSb7ElementSTQzKXE_tKF" => e!(obuntu_mc_partition),
        "SlsE9formIndex5aftery0B0Qzz_tF" => e!(obuntu_col_form_index_after),
        "SKsE9formIndex6beforey0B0Qzz_tF" => e!(obuntu_col_form_index_before),
        "SMsE6swapAtyy5IndexSlQz_ADtF" => e!(obuntu_mc_swap_at),
        "SmsE17_customRemoveLastySbSiF" => e!(obuntu_rr_custom_remove_last_n),
        "SmsE15reserveCapacityyySiF" => e!(obuntu_rr_reserve_capacity),
        "SmsE9removeAll5whereySb7ElementQzKXE_tKF" => e!(obuntu_rr_remove_all_where),
        "s16IndexingIteratorV4next7ElementQzSgyF" => e!(obuntu_indexing_next_generic),
        "SlsE12makeIterators16IndexingIteratorVyxGyF" => e!(obuntu_default_make_iterator),
        "s10_HashTableV11startBucketAB0D0Vvg" => e!(obuntu_hashtable_start_bucket),
        "s10_HashTableV14occupiedBucket5afterAB0D0VAF_tF" => e!(obuntu_hashtable_occupied_after),
        "Sh6update4withxSgxn_tF" => e!(obuntu_set_update),
        "Sh8isSubset2ofSbqd___t7ElementQyd__RszSTRd__lF" => e!(obuntu_set_is_subset),
        "Sh5unionyShyxGqd__n7ElementQyd__RszSTRd__lF" => e!(obuntu_set_union),
        "SD5merge_16uniquingKeysWithyqd__n_q_q__q_tKXEtKSTRd__x_q_t7ElementRtd__lF" => e!(obuntu_dict_merge_sequence),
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
    fn read(arr: u64) -> Vec<i64> {
        let n = stdlib::array_count_of(arr);
        let p = stdlib::array_storage_elems(arr, stdlib::md_int());
        (0..n as u64).map(|i| rd64(p + 8 * i) as i64).collect()
    }
    fn run(sym: &str, self_: u64, args: &[u64], out: u64) -> abi::SwiftCall {
        let mut c = abi::SwiftCall { func: resolve(sym).unwrap(), self_, indirect: out, ..Default::default() };
        c.gpr[..args.len()].copy_from_slice(args);
        abi::invoke(&mut c);
        c
    }

    #[test]
    fn hash_table_buckets_walk_the_bitmap() {
        let words = [0b1010_0000u64, 0, 1 << 3];
        let w = words.as_ptr() as u64;
        assert_eq!(occupied_from(w, 191, 0), 5);
        assert_eq!(occupied_from(w, 191, 6), 7);
        assert_eq!(occupied_from(w, 191, 8), 131);
        assert_eq!(occupied_from(w, 191, 132), 192);
    }

    #[test]
    fn generic_collection_defaults_work_on_arrays() {
        super::super::ensure();
        let (md, wt) = array_type(stdlib::md_int());
        let mut arr = ints(&[3, 1, 2]);
        let a = &mut arr as *mut u64 as u64;
        assert_eq!(run("_$sSlsE5countSivg", a, &[md, wt], 0).ret[0], 3);
        assert_eq!(run("_$sSlsE7isEmptySbvg", a, &[md, wt], 0).ret[0], 0);
        let mut opt = [0u64; 4];
        run("_$sSlsE5first7ElementQzSgvg", a, &[md, wt], opt.as_mut_ptr() as u64);
        let opt = std::hint::black_box(opt);
        assert_eq!((opt[0], opt[1] & 1), (3, 0));
        let two = 2i64;
        let eq = conforms(stdlib::md_int(), stdlib::proto_equatable());
        let mut idx = [0u64; 4];
        run("_$sSlsSQ7ElementRpzrlE10firstIndex2of0C0QzSgAB_tF", a, &[&two as *const i64 as u64, md, wt, eq], idx.as_mut_ptr() as u64);
        let idx = std::hint::black_box(idx);
        assert_eq!((idx[0], idx[1] & 1), (2, 0));
        let four = 4i64;
        let rwt = conforms(md, stdlib::proto_range_replaceable_collection());
        run("_$sSmsE6appendyy7ElementQznF", a, &[&four as *const i64 as u64, md, rwt], 0);
        assert_eq!(read(arr), vec![3, 1, 2, 4]);
        let mut first = [0u64; 2];
        run("_$sSmsE11removeFirst7ElementQzyF", a, &[md, rwt], first.as_mut_ptr() as u64);
        let first = std::hint::black_box(first);
        assert_eq!(first[0], 3);
        assert_eq!(read(arr), vec![1, 2, 4]);
        let cmp = conforms(stdlib::md_int(), stdlib::proto_comparable());
        let mwt = conforms(md, stdlib::proto_mutable_collection());
        run("_$sSMsSKRzrlE7reverseyyF", a, &[md, mwt, 0], 0);
        assert_eq!(read(arr), vec![4, 2, 1]);
        run("_$sSMsSkRzSL7ElementSTRpzrlE4sortyyF", a, &[md, mwt, 0, cmp], 0);
        assert_eq!(read(arr), vec![1, 2, 4]);
        let mut last = [0u64; 2];
        run("_$sSKsE4last7ElementQzSgvg", a, &[md, wt], last.as_mut_ptr() as u64);
        let last = std::hint::black_box(last);
        assert_eq!((last[0], last[1] & 1), (4, 0));
    }
}
