//! The standard library's frozen sequence adaptors: `EnumeratedSequence`, `Zip2Sequence`,
//! `UnfoldSequence` (`sequence(first:next:)` / `sequence(state:next:)`), `Repeated`
//! (`repeatElement`), `PartialRangeFrom`, `PartialRangeUpTo` and `IteratorSequence`.
//!
//! Each gets generic metadata laid out field by field from its arguments, exactly like the
//! stdlib's `@frozen` declarations (so code the app inlined reads the same fields), the
//! entry points apps import, and its `Sequence` / `IteratorProtocol` conformances so generic
//! code (`Array(zip(a, b))`, `for (i, x) in s.enumerated()`) works.

use super::abi::{self, rd64, wr64, wr8, Frame};
use super::sequence::{element_type, witness, Slot};
use super::{conformance, desc, generic, heap, metadata, protocols, stdlib};
use std::sync::OnceLock;

const MAKE_ITERATOR: &str = "_$sST12makeIterator0B0QzyFTq";
const NEXT: &str = "_$sSt4next7ElementQzSgyFTq";

fn conforms(ty: u64, p: u64) -> u64 {
    conformance::swift_conformsToProtocol2(ty, p)
}

/// Type of each field: a metadata, or the opaque metadata of a builtin value-witness table.
fn layout_of_md(md: u64) -> u64 {
    generic::swift_checkMetadataState(0, md);
    md
}
fn layout_of_vwt(vwt: u64) -> u64 {
    metadata::opaque_metadata(vwt)
}

/// Lays out a generic struct's fields (offsets go into the vector after its key arguments) and
/// gives it value witnesses that copy and destroy each field with its own type's.
fn init_fields(md: u64, key_args: u64, fields: &[u64]) -> generic::MetadataDependency {
    metadata::init_generic_struct(md, 2 + key_args, fields);
    generic::MetadataDependency { metadata: 0, required_state: 0 }
}

fn key(md: u64, i: u64) -> u64 {
    rd64(md + 16 + 8 * i)
}
fn field(md: u64, key_args: u64, i: u64) -> u64 {
    abi::rd32(md + 8 * (2 + key_args) + 4 * i) as u64
}

fn instantiate(desc: u64, args: &[u64]) -> u64 {
    generic::swift_getGenericMetadata(metadata::STATE_COMPLETE, args.as_ptr() as u64, desc).value
}

/// `S.Iterator` and its `IteratorProtocol` table.
fn iterator_of(s: u64, s_wt: u64) -> (u64, u64) {
    let base = desc::protocol_requirements_base(stdlib::proto_sequence());
    let it = conformance::swift_getAssociatedTypeWitness(0, s_wt, s, base, protocols::requirement("_$s8IteratorSTTl").unwrap()).value;
    let it_wt = conformance::swift_getAssociatedConformanceWitness(s_wt, s, it, base, protocols::requirement("_$sST8IteratorST_StTn").unwrap());
    (it, it_wt)
}

/// `I.Element` of an iterator type.
fn iterator_element(it: u64, it_wt: u64) -> u64 {
    let p = stdlib::proto_iterator();
    conformance::swift_getAssociatedTypeWitness(0, it_wt, it, desc::protocol_requirements_base(p), protocols::requirement("_$s7ElementStTl").unwrap()).value
}

/// `seq.makeIterator()` on a copy of the sequence at `p` (makeIterator consumes), into `out`.
fn make_iterator(p: u64, s: u64, s_wt: u64, out: u64) {
    let own = Slot::copy_of(s, p);
    let mut c = abi::SwiftCall { func: witness(s_wt, stdlib::proto_sequence(), MAKE_ITERATOR), self_: own.p, indirect: out, ..Default::default() };
    c.gpr[..2].copy_from_slice(&[s, s_wt]);
    abi::invoke(&mut c);
    own.free();
}

/// `it.next()` into a fresh `Element?` slot; `None` at the end.
fn next_of(it_p: u64, it: u64, it_wt: u64) -> Option<Slot> {
    let el = iterator_element(it, it_wt);
    let s = Slot::new(el);
    let mut c = abi::SwiftCall { func: witness(it_wt, stdlib::proto_iterator(), NEXT), self_: it_p, indirect: s.p, ..Default::default() };
    c.gpr[..2].copy_from_slice(&[it, it_wt]);
    abi::invoke(&mut c);
    if metadata::vwt_get_tag_sp(el, s.p, 1) != 0 {
        s.free();
        return None;
    }
    Some(s)
}

/// Writes `Optional<(a, b)>`: the tuple's elements are taken from the slots.
fn store_pair(out: u64, a_ty: u64, b_ty: u64, value: Option<(Slot, Slot)>) {
    let t = metadata::tuple_metadata(&[a_ty, b_ty], 0);
    match value {
        Some((a, b)) => {
            metadata::vwt_init_with_take(a_ty, out, a.p);
            metadata::vwt_init_with_take(b_ty, out + metadata::tuple_elt(t, 1).1 as u64, b.p);
            a.free();
            b.free();
            metadata::vwt_store_tag_sp(t, out, 0, 1);
        }
        None => metadata::vwt_store_tag_sp(t, out, 1, 1),
    }
}

/// A `Sequence` / `IteratorProtocol` conformance of a generic adaptor.
fn sequence_conformance(type_desc: u64, inst: extern "C" fn(u64, u64, u64)) -> u64 {
    stdlib::make_generic_conformance_desc(stdlib::proto_sequence(), type_desc, inst)
}
fn iterator_conformance(type_desc: u64, inst: extern "C" fn(u64, u64, u64)) -> u64 {
    stdlib::make_generic_conformance_desc(stdlib::proto_iterator(), type_desc, inst)
}
fn fill(wt: u64, proto: u64, entries: &[(&str, u64)]) {
    let base = desc::protocol_requirements_start(proto);
    for (sym, val) in entries {
        if let Some(req) = protocols::requirement(sym) {
            wr64(wt + 8 + (req - base), *val);
        }
    }
}

// ---------------------------------------------------------------- EnumeratedSequence<Base>

// key args: Base, Base: Sequence.  EnumeratedSequence { _base }  Iterator { _base: Base.Iterator, _count: Int }
extern "C" fn comp_enumerated(md: u64, _: u64, _: u64) -> generic::MetadataDependency {
    init_fields(md, 2, &[layout_of_md(key(md, 0))])
}
extern "C" fn comp_enumerated_iterator(md: u64, _: u64, _: u64) -> generic::MetadataDependency {
    let (it, _) = iterator_of(key(md, 0), key(md, 1));
    init_fields(md, 2, &[layout_of_md(it), layout_of_vwt(metadata::builtins().i64)])
}
fn desc_enumerated() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("Swift", "EnumeratedSequence", 2, 1, comp_enumerated as usize as u64))
}
fn desc_enumerated_iterator() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("Swift", "EnumeratedSequence.Iterator", 2, 2, comp_enumerated_iterator as usize as u64))
}
extern "C" fn ma_enumerated(req: u64, base: u64, wt: u64) -> metadata::MetadataResponse {
    generic::swift_getGenericMetadata(req, [base, wt].as_ptr() as u64, desc_enumerated())
}
extern "C" fn ma_enumerated_iterator(req: u64, base: u64, wt: u64) -> metadata::MetadataResponse {
    generic::swift_getGenericMetadata(req, [base, wt].as_ptr() as u64, desc_enumerated_iterator())
}

// EnumeratedSequence.makeIterator()   (EnumeratedSequence<Base>) self=&seq (consumed) -> indirect Iterator
extern "C" fn body_enumerated_make(f: &mut Frame) {
    let md = f.arg(0);
    let (base, wt) = (key(md, 0), key(md, 1));
    let im = instantiate(desc_enumerated_iterator(), &[base, wt]);
    make_iterator(f.self_, base, wt, f.indirect + field(im, 2, 0));
    wr64(f.indirect + field(im, 2, 1), 0);
    metadata::vwt_destroy(md, f.self_);
}
crate::swift_entry!(obuntu_enum_make_iterator, body_enumerated_make);

// EnumeratedSequence.Iterator.next() -> (offset: Int, element: Base.Element)?   (Iterator md) self=&it
extern "C" fn body_enumerated_next(f: &mut Frame) {
    let md = f.arg(0);
    let (base, wt) = (key(md, 0), key(md, 1));
    let (it, it_wt) = iterator_of(base, wt);
    let el = iterator_element(it, it_wt);
    let count_at = f.self_ + field(md, 2, 1);
    let value = next_of(f.self_ + field(md, 2, 0), it, it_wt).map(|e| {
        let n = Slot::new(stdlib::md_int());
        wr64(n.p, rd64(count_at));
        wr64(count_at, rd64(count_at) + 1);
        (n, e)
    });
    store_pair(f.indirect, stdlib::md_int(), el, value);
}
crate::swift_entry!(obuntu_enum_next, body_enumerated_next);

extern "C" fn inst_enumerated_seq(wt: u64, ty: u64, _: u64) {
    let im = instantiate(desc_enumerated_iterator(), &[key(ty, 0), key(ty, 1)]);
    let (it, it_wt) = iterator_of(key(ty, 0), key(ty, 1));
    let tuple = metadata::tuple_metadata(&[stdlib::md_int(), iterator_element(it, it_wt)], 0);
    fill(wt, stdlib::proto_sequence(), &[
        ("_$s7ElementSTTl", tuple),
        ("_$s8IteratorSTTl", im),
        ("_$sST8IteratorST_StTn", conforms(im, stdlib::proto_iterator())),
        (MAKE_ITERATOR, crate::entry_addr!(obuntu_enum_make_iterator)),
    ]);
}
extern "C" fn inst_enumerated_it(wt: u64, ty: u64, _: u64) {
    let (it, it_wt) = iterator_of(key(ty, 0), key(ty, 1));
    let tuple = metadata::tuple_metadata(&[stdlib::md_int(), iterator_element(it, it_wt)], 0);
    fill(wt, stdlib::proto_iterator(), &[("_$s7ElementStTl", tuple), (NEXT, crate::entry_addr!(obuntu_enum_next))]);
}

// ---------------------------------------------------------------- Zip2Sequence<S1, S2>

// key args: S1, S2, S1: Sequence, S2: Sequence.  Zip2Sequence { _sequence1, _sequence2 }
// Iterator { _baseStream1: S1.Iterator, _baseStream2: S2.Iterator, _reachedEnd: Bool }
extern "C" fn comp_zip(md: u64, _: u64, _: u64) -> generic::MetadataDependency {
    init_fields(md, 4, &[layout_of_md(key(md, 0)), layout_of_md(key(md, 1))])
}
extern "C" fn comp_zip_iterator(md: u64, _: u64, _: u64) -> generic::MetadataDependency {
    let (a, _) = iterator_of(key(md, 0), key(md, 2));
    let (b, _) = iterator_of(key(md, 1), key(md, 3));
    init_fields(md, 4, &[layout_of_md(a), layout_of_md(b), layout_of_vwt(metadata::builtins().i8)])
}
fn desc_zip() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("Swift", "Zip2Sequence", 4, 2, comp_zip as usize as u64))
}
fn desc_zip_iterator() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("Swift", "Zip2Sequence.Iterator", 4, 3, comp_zip_iterator as usize as u64))
}
// More than three key arguments: the accessor receives them as an array.
extern "C" fn ma_zip(req: u64, args: u64) -> metadata::MetadataResponse {
    generic::swift_getGenericMetadata(req, args, desc_zip())
}
extern "C" fn ma_zip_iterator(req: u64, args: u64) -> metadata::MetadataResponse {
    generic::swift_getGenericMetadata(req, args, desc_zip_iterator())
}

// zip(_:_:)   (&s1, &s2, S1, S2, S1 wt, S2 wt) -> indirect Zip2Sequence
extern "C" fn body_zip(f: &mut Frame) {
    let (a, b, s1, s2, w1, w2) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4), f.arg(5));
    let md = instantiate(desc_zip(), &[s1, s2, w1, w2]);
    metadata::vwt_init_with_copy(s1, f.indirect + field(md, 4, 0), a);
    metadata::vwt_init_with_copy(s2, f.indirect + field(md, 4, 1), b);
}
crate::swift_entry!(obuntu_zip, body_zip);

// Zip2Sequence.makeIterator()   (Zip2Sequence md) self=&zip (consumed)
extern "C" fn body_zip_make(f: &mut Frame) {
    let md = f.arg(0);
    let ks = [key(md, 0), key(md, 1), key(md, 2), key(md, 3)];
    let im = instantiate(desc_zip_iterator(), &ks);
    make_iterator(f.self_ + field(md, 4, 0), ks[0], ks[2], f.indirect + field(im, 4, 0));
    make_iterator(f.self_ + field(md, 4, 1), ks[1], ks[3], f.indirect + field(im, 4, 1));
    wr8(f.indirect + field(im, 4, 2), 0);
    metadata::vwt_destroy(md, f.self_);
}
crate::swift_entry!(obuntu_zip_make_iterator, body_zip_make);

// Zip2Sequence.Iterator.next() -> (S1.Element, S2.Element)?   (Iterator md) self=&it
extern "C" fn body_zip_next(f: &mut Frame) {
    let md = f.arg(0);
    let (ia, wa) = iterator_of(key(md, 0), key(md, 2));
    let (ib, wb) = iterator_of(key(md, 1), key(md, 3));
    let (ea, eb) = (iterator_element(ia, wa), iterator_element(ib, wb));
    let done = f.self_ + field(md, 4, 2);
    let mut value = None;
    if abi::rd8(done) == 0 {
        if let Some(x) = next_of(f.self_ + field(md, 4, 0), ia, wa) {
            match next_of(f.self_ + field(md, 4, 1), ib, wb) {
                Some(y) => value = Some((x, y)),
                None => x.destroy(),
            }
        }
        if value.is_none() {
            wr8(done, 1);
        }
    }
    store_pair(f.indirect, ea, eb, value);
}
crate::swift_entry!(obuntu_zip_next, body_zip_next);

extern "C" fn inst_zip_seq(wt: u64, ty: u64, _: u64) {
    let ks = [key(ty, 0), key(ty, 1), key(ty, 2), key(ty, 3)];
    let im = instantiate(desc_zip_iterator(), &ks);
    let tuple = metadata::tuple_metadata(&[element_type(ks[0], ks[2]), element_type(ks[1], ks[3])], 0);
    fill(wt, stdlib::proto_sequence(), &[
        ("_$s7ElementSTTl", tuple),
        ("_$s8IteratorSTTl", im),
        ("_$sST8IteratorST_StTn", conforms(im, stdlib::proto_iterator())),
        (MAKE_ITERATOR, crate::entry_addr!(obuntu_zip_make_iterator)),
    ]);
}
extern "C" fn inst_zip_it(wt: u64, ty: u64, _: u64) {
    let tuple = metadata::tuple_metadata(&[element_type(key(ty, 0), key(ty, 2)), element_type(key(ty, 1), key(ty, 3))], 0);
    fill(wt, stdlib::proto_iterator(), &[("_$s7ElementStTl", tuple), (NEXT, crate::entry_addr!(obuntu_zip_next))]);
}

// ---------------------------------------------------------------- UnfoldSequence<Element, State>

/// Metadata of a thick function value (`(...) -> ...` with its context).
fn md_thick_fn() -> u64 {
    static T: OnceLock<u64> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("Swift", "_ThickFunction", false, metadata::builtins().thick_func).1)
}

// key args: Element, State.  UnfoldSequence { _state: State, _next: (inout State) -> Element?, _done: Bool }
extern "C" fn comp_unfold(md: u64, _: u64, _: u64) -> generic::MetadataDependency {
    init_fields(md, 2, &[layout_of_md(key(md, 1)), layout_of_vwt(metadata::builtins().thick_func), layout_of_vwt(metadata::builtins().i8)])
}
fn desc_unfold() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("Swift", "UnfoldSequence", 2, 3, comp_unfold as usize as u64))
}
extern "C" fn ma_unfold(req: u64, el: u64, state: u64) -> metadata::MetadataResponse {
    generic::swift_getGenericMetadata(req, [el, state].as_ptr() as u64, desc_unfold())
}

/// Writes an `UnfoldSequence` value: the state is taken, the closure retained.
fn write_unfold(out: u64, el: u64, state_ty: u64, state: u64, func: u64, ctx: u64) {
    let md = instantiate(desc_unfold(), &[el, state_ty]);
    metadata::vwt_init_with_take(state_ty, out + field(md, 2, 0), state);
    let f = out + field(md, 2, 1);
    wr64(f, func);
    wr64(f + 8, if ctx != 0 { heap::swift_retain(ctx) } else { 0 });
    wr8(out + field(md, 2, 2), 0);
}

// sequence(state:next:)   (&state owned, fn, ctx, T, State) -> indirect UnfoldSequence<T, State>
extern "C" fn body_sequence_state(f: &mut Frame) {
    write_unfold(f.indirect, f.arg(3), f.arg(4), f.arg(0), f.arg(1), f.arg(2));
}
crate::swift_entry!(obuntu_sequence_state, body_sequence_state);

/// Context of the closure `sequence(first:next:)` builds: the caller's `next` closure.
struct FirstNext;
impl FirstNext {
    /// `(inout (T?, Bool)) -> T?` over the state `(value, isFirst)`, as the stdlib defines it:
    /// the first call yields `first`, each later call applies `next` to the last value.
    fn step(state: u64, el: u64, user_fn: u64, user_ctx: u64, out: u64) {
        let opt_md = metadata_optional(el);
        let state_ty = metadata::tuple_metadata(&[opt_md, stdlib::md_bool()], 0);
        let flag_at = state + metadata::tuple_elt(state_ty, 1).1 as u64;
        if abi::rd8(flag_at) != 0 {
            wr8(flag_at, 0);
            metadata::vwt_init_with_copy(opt_md, out, state);
            return;
        }
        if metadata::vwt_get_tag_sp(el, state, 1) != 0 {
            metadata::vwt_store_tag_sp(el, out, 1, 1);
            return;
        }
        let mut c = abi::SwiftCall { func: user_fn, self_: user_ctx, indirect: out, ..Default::default() };
        c.gpr[0] = state;
        abi::invoke(&mut c);
        metadata::vwt_assign_with_copy(opt_md, state, out);
    }
}

fn metadata_optional(el: u64) -> u64 {
    stdlib::md_optional(el)
}

/// Layout of the closure box `sequence(first:next:)` captures: (user fn, user ctx, T metadata).
fn md_first_next_capture() -> u64 {
    static T: OnceLock<u64> = OnceLock::new();
    *T.get_or_init(|| metadata::tuple_metadata(&[md_thick_fn(), stdlib::md_int()], 0))
}

// The closure body: (state: inout (T?, Bool)) -> T?, context = box { (fn, ctx), T }
extern "C" fn body_first_next_step(f: &mut Frame) {
    let boxed = f.self_ + 16;
    let (user_fn, user_ctx, el) = (rd64(boxed), rd64(boxed + 8), rd64(boxed + 16));
    FirstNext::step(f.arg(0), el, user_fn, user_ctx, f.indirect);
}
crate::swift_entry!(obuntu_first_next_step, body_first_next_step);

// sequence(first:next:)   (&first owned, fn, ctx, T) -> UnfoldFirstSequence<T> = UnfoldSequence<T, (T?, Bool)>
extern "C" fn body_sequence_first(f: &mut Frame) {
    let (first, user_fn, user_ctx, el) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let opt_md = metadata_optional(el);
    let state_ty = metadata::tuple_metadata(&[opt_md, stdlib::md_bool()], 0);
    let state = Slot::new(state_ty);
    metadata::vwt_init_with_take(el, state.p, first);
    metadata::vwt_store_tag_sp(el, state.p, 0, 1);
    wr8(state.p + metadata::tuple_elt(state_ty, 1).1 as u64, 1);
    let bx = heap::swift_allocBox(md_first_next_capture());
    wr64(bx.buffer, user_fn);
    wr64(bx.buffer + 8, if user_ctx != 0 { heap::swift_retain(user_ctx) } else { 0 });
    wr64(bx.buffer + 16, el);
    write_unfold(f.indirect, el, state_ty, state.p, crate::entry_addr!(obuntu_first_next_step), bx.object);
    heap::swift_release(bx.object); // write_unfold retained it
    state.free();
}
crate::swift_entry!(obuntu_sequence_first, body_sequence_first);

// UnfoldSequence.next() -> Element?   (UnfoldSequence md) self=&seq
extern "C" fn body_unfold_next(f: &mut Frame) {
    let md = f.arg(0);
    let el = key(md, 0);
    let done = f.self_ + field(md, 2, 2);
    if abi::rd8(done) != 0 {
        metadata::vwt_store_tag_sp(el, f.indirect, 1, 1);
        return;
    }
    let cl = f.self_ + field(md, 2, 1);
    let mut c = abi::SwiftCall { func: rd64(cl), self_: rd64(cl + 8), indirect: f.indirect, ..Default::default() };
    c.gpr[0] = f.self_ + field(md, 2, 0);
    abi::invoke(&mut c);
    if metadata::vwt_get_tag_sp(el, f.indirect, 1) != 0 {
        wr8(done, 1);
    }
}
crate::swift_entry!(obuntu_unfold_next, body_unfold_next);

// UnfoldSequence is its own iterator: makeIterator() returns self.
extern "C" fn body_unfold_make(f: &mut Frame) {
    metadata::vwt_init_with_take(f.arg(0), f.indirect, f.self_);
}
crate::swift_entry!(obuntu_unfold_make_iterator, body_unfold_make);

extern "C" fn inst_unfold_seq(wt: u64, ty: u64, _: u64) {
    fill(wt, stdlib::proto_sequence(), &[
        ("_$s7ElementSTTl", key(ty, 0)),
        ("_$s8IteratorSTTl", ty),
        ("_$sST8IteratorST_StTn", conforms(ty, stdlib::proto_iterator())),
        (MAKE_ITERATOR, crate::entry_addr!(obuntu_unfold_make_iterator)),
    ]);
}
extern "C" fn inst_unfold_it(wt: u64, ty: u64, _: u64) {
    fill(wt, stdlib::proto_iterator(), &[("_$s7ElementStTl", key(ty, 0)), (NEXT, crate::entry_addr!(obuntu_unfold_next))]);
}

// ---------------------------------------------------------------- single-field wrappers

// PartialRangeFrom<Bound> / PartialRangeUpTo<Bound> { bound }: key args Bound, Bound: Comparable
// IteratorSequence<Base> { _base }: key args Base, Base: IteratorProtocol
extern "C" fn comp_one_field(md: u64, _: u64, _: u64) -> generic::MetadataDependency {
    init_fields(md, 2, &[layout_of_md(key(md, 0))])
}
fn desc_partial_from() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("Swift", "PartialRangeFrom", 2, 1, comp_one_field as usize as u64))
}
fn desc_partial_up_to() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("Swift", "PartialRangeUpTo", 2, 1, comp_one_field as usize as u64))
}
fn desc_iterator_sequence() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("Swift", "IteratorSequence", 2, 1, comp_one_field as usize as u64))
}
extern "C" fn ma_partial_from(req: u64, b: u64, wt: u64) -> metadata::MetadataResponse {
    generic::swift_getGenericMetadata(req, [b, wt].as_ptr() as u64, desc_partial_from())
}
extern "C" fn ma_partial_up_to(req: u64, b: u64, wt: u64) -> metadata::MetadataResponse {
    generic::swift_getGenericMetadata(req, [b, wt].as_ptr() as u64, desc_partial_up_to())
}
extern "C" fn ma_iterator_sequence(req: u64, b: u64, wt: u64) -> metadata::MetadataResponse {
    generic::swift_getGenericMetadata(req, [b, wt].as_ptr() as u64, desc_iterator_sequence())
}

// init(_ bound / base: __owned T)   (&value, T, T wt) -> indirect: the single field is the value
extern "C" fn body_wrap_one(f: &mut Frame) {
    metadata::vwt_init_with_take(f.arg(1), f.indirect, f.arg(0));
}
crate::swift_entry!(obuntu_wrap_one_field, body_wrap_one);

// IteratorSequence: Sequence (makeIterator returns the base) and IteratorProtocol (next forwards)
extern "C" fn body_itseq_make(f: &mut Frame) {
    metadata::vwt_init_with_take(key(f.arg(0), 0), f.indirect, f.self_);
}
crate::swift_entry!(obuntu_itseq_make_iterator, body_itseq_make);
extern "C" fn inst_itseq_seq(wt: u64, ty: u64, _: u64) {
    let (base, bwt) = (key(ty, 0), key(ty, 1));
    fill(wt, stdlib::proto_sequence(), &[
        ("_$s7ElementSTTl", iterator_element(base, bwt)),
        ("_$s8IteratorSTTl", base),
        ("_$sST8IteratorST_StTn", bwt),
        (MAKE_ITERATOR, crate::entry_addr!(obuntu_itseq_make_iterator)),
    ]);
}

// ---------------------------------------------------------------- Repeated<Element>

// key args: Element.  Repeated { count: Int, repeatedValue: Element }
extern "C" fn comp_repeated(md: u64, _: u64, _: u64) -> generic::MetadataDependency {
    init_fields(md, 1, &[layout_of_vwt(metadata::builtins().i64), layout_of_md(key(md, 0))])
}
fn desc_repeated() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("Swift", "Repeated", 1, 2, comp_repeated as usize as u64))
}
extern "C" fn ma_repeated(req: u64, el: u64) -> metadata::MetadataResponse {
    generic::swift_getGenericMetadata(req, [el].as_ptr() as u64, desc_repeated())
}

// repeatElement(_:count:)   (&element, count, T) -> indirect Repeated<T>
extern "C" fn body_repeat_element(f: &mut Frame) {
    let (e, n, el) = (f.arg(0), f.arg(1) as i64, f.arg(2));
    if n < 0 {
        abi::fatal("Repetition count should be non-negative");
    }
    let md = instantiate(desc_repeated(), &[el]);
    wr64(f.indirect + field(md, 1, 0), n as u64);
    metadata::vwt_init_with_copy(el, f.indirect + field(md, 1, 1), e);
}
crate::swift_entry!(obuntu_repeat_element, body_repeat_element);

// Repeated's Collection witnesses: indices 0..<count, every element the repeated value.
extern "C" fn body_repeated_start(f: &mut Frame) {
    wr64(f.indirect, 0);
    f.ret1(0);
}
crate::swift_entry!(obuntu_repeated_start, body_repeated_start);
extern "C" fn body_repeated_end(f: &mut Frame) {
    let md = f.arg(0);
    let n = rd64(f.self_ + field(md, 1, 0));
    if f.indirect >= 0x1000 {
        wr64(f.indirect, n);
    }
    f.ret1(n);
}
crate::swift_entry!(obuntu_repeated_end, body_repeated_end);
extern "C" fn body_repeated_after(f: &mut Frame) {
    let n = rd64(f.arg(0)) + 1;
    if f.indirect >= 0x1000 {
        wr64(f.indirect, n);
    }
    f.ret1(n);
}
crate::swift_entry!(obuntu_repeated_after, body_repeated_after);
extern "C" fn body_repeated_get(f: &mut Frame) {
    let md = f.arg(1);
    let i = rd64(f.arg(0));
    if i >= rd64(f.self_ + field(md, 1, 0)) {
        abi::fatal("Index out of range");
    }
    metadata::vwt_init_with_copy(key(md, 0), f.indirect, f.self_ + field(md, 1, 1));
}
crate::swift_entry!(obuntu_repeated_get, body_repeated_get);
extern "C" fn inst_repeated_col(wt: u64, ty: u64, _: u64) {
    fill(wt, stdlib::proto_collection(), &[
        ("_$s5IndexSlTl", stdlib::md_int()),
        ("_$sSl10startIndex0B0QzvgTq", crate::entry_addr!(obuntu_repeated_start)),
        ("_$sSl8endIndex0B0QzvgTq", crate::entry_addr!(obuntu_repeated_end)),
        ("_$sSl5index5after5IndexQzAD_tFTq", crate::entry_addr!(obuntu_repeated_after)),
        ("_$sSly7ElementQz5IndexQzcigTq", crate::entry_addr!(obuntu_repeated_get)),
        ("_$sSlSTTb", conforms(ty, stdlib::proto_sequence())),
    ]);
}
extern "C" fn inst_repeated_seq(wt: u64, ty: u64, _: u64) {
    let im = stdlib::md_indexing_iterator(ty);
    fill(wt, stdlib::proto_sequence(), &[
        ("_$s7ElementSTTl", key(ty, 0)),
        ("_$s8IteratorSTTl", im),
        ("_$sST8IteratorST_StTn", conforms(im, stdlib::proto_iterator())),
        (MAKE_ITERATOR, super::collections::default_make_iterator()),
    ]);
}

/// Conformances of the adaptors, registered with the stdlib's.
pub fn conformances() -> [u64; 8] {
    static C: OnceLock<[u64; 8]> = OnceLock::new();
    *C.get_or_init(|| {
        [
            sequence_conformance(desc_enumerated(), inst_enumerated_seq),
            iterator_conformance(desc_enumerated_iterator(), inst_enumerated_it),
            sequence_conformance(desc_zip(), inst_zip_seq),
            iterator_conformance(desc_zip_iterator(), inst_zip_it),
            sequence_conformance(desc_unfold(), inst_unfold_seq),
            iterator_conformance(desc_unfold(), inst_unfold_it),
            sequence_conformance(desc_iterator_sequence(), inst_itseq_seq),
            stdlib::make_generic_conformance_desc(stdlib::proto_collection(), desc_repeated(), inst_repeated_col),
        ]
    })
}
/// `Repeated: Sequence` (through `IndexingIterator`), registered separately because it needs the
/// collection conformance above.
pub fn repeated_sequence() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| sequence_conformance(desc_repeated(), inst_repeated_seq))
}

pub fn resolve(name: &str) -> Option<u64> {
    macro_rules! e {
        ($n:ident) => {
            crate::entry_addr!($n)
        };
    }
    let fnp = |f: u64| Some(f);
    match name.strip_prefix("_$s")? {
        "s18EnumeratedSequenceVMn" => fnp(desc_enumerated()),
        "s18EnumeratedSequenceVMa" => fnp(ma_enumerated as *const () as u64),
        "s18EnumeratedSequenceV8IteratorVMn" => fnp(desc_enumerated_iterator()),
        "s18EnumeratedSequenceV8IteratorVMa" => fnp(ma_enumerated_iterator as *const () as u64),
        "s18EnumeratedSequenceV12makeIteratorAB0D0Vyx_GyF" => Some(e!(obuntu_enum_make_iterator)),
        "s18EnumeratedSequenceV8IteratorV4nextSi6offset_7ElementQz7elementtSgyF" => Some(e!(obuntu_enum_next)),
        "s12Zip2SequenceVMn" => fnp(desc_zip()),
        "s12Zip2SequenceVMa" => fnp(ma_zip as *const () as u64),
        "s12Zip2SequenceV8IteratorVMn" => fnp(desc_zip_iterator()),
        "s12Zip2SequenceV8IteratorVMa" => fnp(ma_zip_iterator as *const () as u64),
        "s3zipys12Zip2SequenceVyxq_Gx_q_tSTRzSTR_r0_lF" => Some(e!(obuntu_zip)),
        "s12Zip2SequenceV12makeIteratorAB0D0Vyxq__GyF" => Some(e!(obuntu_zip_make_iterator)),
        "s12Zip2SequenceV8IteratorV4next7ElementQz_AFQy_tSgyF" => Some(e!(obuntu_zip_next)),
        "s14UnfoldSequenceVMn" => fnp(desc_unfold()),
        "s14UnfoldSequenceVMa" => fnp(ma_unfold as *const () as u64),
        "s14UnfoldSequenceV4nextxSgyF" => Some(e!(obuntu_unfold_next)),
        "s8sequence5state4nexts14UnfoldSequenceVyxq_Gq__xSgq_zctr0_lF" => Some(e!(obuntu_sequence_state)),
        "s8sequence5first4nexts14UnfoldSequenceVyxxSg_SbtGx_AFxctlF" => Some(e!(obuntu_sequence_first)),
        "s16PartialRangeFromVMn" => fnp(desc_partial_from()),
        "s16PartialRangeFromVMa" => fnp(ma_partial_from as *const () as u64),
        "s16PartialRangeUpToVMn" => fnp(desc_partial_up_to()),
        "s16PartialRangeUpToVMa" => fnp(ma_partial_up_to as *const () as u64),
        "s16PartialRangeFromVyAByxGxcfC" | "s16PartialRangeUpToVyAByxGxcfC" | "s16IteratorSequenceVyAByxGxcfC" => Some(e!(obuntu_wrap_one_field)),
        "s16IteratorSequenceVMn" => fnp(desc_iterator_sequence()),
        "s16IteratorSequenceVMa" => fnp(ma_iterator_sequence as *const () as u64),
        "s8RepeatedVMn" => fnp(desc_repeated()),
        "s8RepeatedVMa" => fnp(ma_repeated as *const () as u64),
        "s13repeatElement_5counts8RepeatedVyxGx_SitlF" => Some(e!(obuntu_repeat_element)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frameworks::swift::sequence::for_each;

    fn ints(v: &[i64]) -> u64 {
        let (s, p) = stdlib::alloc_array_storage(stdlib::md_int(), v.len(), v.len());
        for (i, x) in v.iter().enumerate() {
            wr64(p + 8 * i as u64, *x as u64);
        }
        s
    }
    fn array_md() -> (u64, u64) {
        let md = stdlib::md_array(stdlib::md_int());
        (md, conforms(md, stdlib::proto_sequence()))
    }
    /// Every element of `p: ty` as pairs of words (Int tuples) or single words.
    fn words(p: u64, ty: u64, n: u64) -> Vec<Vec<i64>> {
        let wt = conforms(ty, stdlib::proto_sequence());
        assert!(wt >= 0x1000, "{} is not a Sequence", generic::type_name(ty, true));
        let mut out = Vec::new();
        for_each(p, ty, wt, &mut |e| {
            out.push((0..n).map(|i| rd64(e + 8 * i) as i64).collect());
            true
        });
        out
    }

    #[test]
    fn zip_pairs_until_the_shorter_sequence_ends() {
        super::super::ensure();
        let (md, wt) = array_md();
        let (a, b) = (ints(&[1, 2, 3]), ints(&[10, 20]));
        let zmd = instantiate(desc_zip(), &[md, md, wt, wt]);
        let z = Slot::new(zmd);
        let mut c = abi::SwiftCall { func: crate::entry_addr!(obuntu_zip), indirect: z.p, ..Default::default() };
        c.gpr[..6].copy_from_slice(&[&a as *const u64 as u64, &b as *const u64 as u64, md, md, wt, wt]);
        abi::invoke(&mut c);
        assert_eq!(words(z.p, zmd, 2), vec![vec![1, 10], vec![2, 20]]);
    }

    #[test]
    fn enumerated_counts_from_zero() {
        super::super::ensure();
        let (md, wt) = array_md();
        let emd = instantiate(desc_enumerated(), &[md, wt]);
        let e = Slot::new(emd);
        wr64(e.p, ints(&[5, 6]));
        assert_eq!(words(e.p, emd, 2), vec![vec![0, 5], vec![1, 6]]);
    }

    #[test]
    fn repeat_element_iterates_through_its_collection_witnesses() {
        super::super::ensure();
        let rmd = instantiate(desc_repeated(), &[stdlib::md_int()]);
        let r = Slot::new(rmd);
        let seven = 7i64;
        let mut c = abi::SwiftCall { func: crate::entry_addr!(obuntu_repeat_element), indirect: r.p, ..Default::default() };
        c.gpr[..3].copy_from_slice(&[&seven as *const i64 as u64, 3, stdlib::md_int()]);
        abi::invoke(&mut c);
        assert_eq!(words(r.p, rmd, 1), vec![vec![7], vec![7], vec![7]]);
    }

    // next: (Int) -> Int?  doubling below 4
    extern "C" fn body_double_below_4(f: &mut Frame) {
        let x = rd64(f.arg(0)) as i64;
        if x < 4 {
            wr64(f.indirect, (x * 2) as u64);
            metadata::vwt_store_tag_sp(stdlib::md_int(), f.indirect, 0, 1);
        } else {
            metadata::vwt_store_tag_sp(stdlib::md_int(), f.indirect, 1, 1);
        }
    }
    crate::swift_entry!(obuntu_test_double_below_4, body_double_below_4);

    #[test]
    fn sequence_first_next_unfolds() {
        super::super::ensure();
        let int = stdlib::md_int();
        let state_ty = metadata::tuple_metadata(&[stdlib::md_optional(int), stdlib::md_bool()], 0);
        let umd = instantiate(desc_unfold(), &[int, state_ty]);
        let u = Slot::new(umd);
        let one = 1i64;
        let mut c = abi::SwiftCall { func: crate::entry_addr!(obuntu_sequence_first), indirect: u.p, ..Default::default() };
        c.gpr[..4].copy_from_slice(&[&one as *const i64 as u64, crate::entry_addr!(obuntu_test_double_below_4), 0, int]);
        abi::invoke(&mut c);
        assert_eq!(words(u.p, umd, 1), vec![vec![1], vec![2], vec![4]]);
    }
}
