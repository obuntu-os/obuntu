//! The sequences `map`, `filter`, `compactMap` and `dropFirst` make from another async one.

use super::abi::*;
use super::protocols::*;
use super::stream::{define_iterator, iterator_witnesses, sequence_witnesses};
use crate::combine::core::{error_existential, Val};
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use crate::{conformance, gtype, metadata};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

/// What a sequence does with the elements of its base.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Map,
    CompactMap,
    ThrowingCompactMap,
    Filter,
    DropFirst,
}
use Kind::*;

const KINDS: [(Kind, &str); 5] = [
    (Map, "AsyncMapSequence"),
    (CompactMap, "AsyncCompactMapSequence"),
    (ThrowingCompactMap, "AsyncThrowingCompactMapSequence"),
    (Filter, "AsyncFilterSequence"),
    (DropFirst, "AsyncDropFirstSequence"),
];

impl Kind {
    /// Whether the elements have a type of their own, the second generic argument.
    fn transforms(self) -> bool {
        matches!(self, Map | CompactMap | ThrowingCompactMap)
    }
    fn params(self) -> u16 {
        1 + self.transforms() as u16
    }
}

// Stored properties of a sequence and of its iterator: the base (or its iterator), the closure
// or count, and for the iterator whether it has ended.
const BASE: usize = 0;
const HOW: usize = 1;
const ENDED: usize = 2;

/// Descriptors of the sequence and its iterator, by kind.
fn descriptors(k: Kind) -> (u64, u64) {
    static D: [OnceLock<(u64, u64)>; 5] = [const { OnceLock::new() }; 5];
    *D[k as usize].get_or_init(|| {
        fn how(desc: *const c_void) -> usize {
            let drops = [DropFirst].iter().any(|&k| D[k as usize].get().is_some_and(|d| d.0 == desc as u64 || d.1 == desc as u64));
            let name = crate::type_names::descriptor_name(desc as usize).unwrap_or_default();
            let parent = crate::type_names::descriptor_name(rel_indirectable(desc as u64 + 4) as usize).unwrap_or_default();
            let counts = drops || name == "AsyncDropFirstSequence" || parent == "AsyncDropFirstSequence";
            known_type(if counts { "Si" } else { "__thick_fn" }) as usize
        }
        fn sequence(desc: *const c_void, key: &[usize]) -> *const c_void {
            crate::tuple_meta::host_struct_metadata(desc, key, &[key[0], how(desc)])
        }
        fn iterator(desc: *const c_void, key: &[usize]) -> *const c_void {
            let table = *key.last().unwrap() as u64;
            let base = associated(key[0] as u64, table, SEQUENCE_ITERATOR) as usize;
            crate::tuple_meta::host_struct_metadata(desc, key, &[base, how(desc), known_type("Sb") as usize])
        }
        let name = KINDS[k as usize].1;
        let requirements = [(0, protocol("AsyncSequence"))];
        let key = format!("s{}{name}V", name.len());
        let s = gtype::struct_descriptor(gtype::module_descriptor("Swift"), name, k.params(), &requirements, 0, sequence);
        metadata::register_host_generic_name(&key, s as *const c_void);
        let i = gtype::struct_descriptor(s, "Iterator", k.params(), &requirements, 0, iterator);
        metadata::register_host_generic_name(&format!("{key}8IteratorV"), i as *const c_void);
        (s, i)
    })
}

/// The kind of sequence or iterator type `md`.
fn kind_of(md: u64) -> Kind {
    let d = descriptor_of(md);
    match KINDS.iter().find(|(k, _)| descriptors(*k).0 == d || descriptors(*k).1 == d) {
        Some((k, _)) => *k,
        None => fatal(&format!("{} is not one of the standard async sequences", type_name(md))),
    }
}
fn field(md: u64, p: u64, i: usize) -> u64 {
    p + gtype::field_offset(md, i)
}
/// The base of sequence or iterator type `md`: its type, conformance, iterator and that one's
/// conformance.
struct Base {
    ty: u64,
    iterator: u64,
    iterator_table: u64,
}
fn base(md: u64) -> Base {
    let ty = generic_arg(md, 0);
    let table = conforms(ty, protocol("AsyncSequence"));
    let iterator = associated(ty, table, SEQUENCE_ITERATOR);
    Base { ty, iterator, iterator_table: associated_conformance(ty, table, iterator, SEQUENCE_ITERATOR_CONFORMS) }
}
fn element_of(md: u64) -> u64 {
    if kind_of(md).transforms() {
        return generic_arg(md, 1);
    }
    let b = base(md);
    associated(b.iterator, b.iterator_table, ITERATOR_ELEMENT)
}
fn failure_of(md: u64) -> u64 {
    if kind_of(md) == ThrowingCompactMap {
        return error_existential();
    }
    let b = base(md);
    associated(b.iterator, b.iterator_table, ITERATOR_FAILURE)
}

// ---------------------------------------------------------------- iterating

/// The next element of the iterator of type `md` at `it`.
fn advance(md: u64, it: u64, result: u64, ctx: u64) {
    let kind = kind_of(md);
    let b = base(md);
    let from = associated(b.iterator, b.iterator_table, ITERATOR_ELEMENT);
    let to = element_of(md);
    if kind == ThrowingCompactMap && rd8(field(md, it, ENDED)) != 0 {
        store_nil(to, result, true);
        return finish(ctx, &[], 0);
    }
    let end = move |error| {
        if kind == ThrowingCompactMap {
            wr8(field(md, it, ENDED), 1);
        }
        if error == 0 {
            store_nil(to, result, true);
        }
        finish(ctx, &[], error);
    };
    let optional = task_alloc(size_of(optional_of(from)));
    next(b.iterator, b.iterator_table, field(md, it, BASE), optional, ctx, move |error| {
        if error != 0 || is_nil(from, optional) {
            task_dealloc(optional);
            return end(error);
        }
        let element = Val::take(from, optional);
        task_dealloc(optional);
        let how = field(md, it, HOW);
        if kind == DropFirst {
            let left = rd64(how) as i64;
            if left > 0 {
                wr64(how, (left - 1) as u64);
                return advance(md, it, result, ctx);
            }
            element.move_into(result);
            store_nil(to, result, false);
            return finish(ctx, &[], 0);
        }
        let (f, closure, p) = (rd64(how), rd64(how + 8), element.p());
        let args: &[u64] = if kind == Filter { &[p] } else { &[result, p] };
        call_async(f, ctx, closure, args, Box::new(move |r| {
            if r.error != 0 {
                return end(r.error);
            }
            match kind {
                Map => store_nil(to, result, false),
                Filter if r.ints[0] & 1 != 0 => {
                    element.move_into(result);
                    store_nil(to, result, false);
                }
                Filter => return advance(md, it, result, ctx),
                // The closure's own optional is the result, unless it is nil.
                _ if is_nil(to, result) => {
                    drop(element);
                    return advance(md, it, result, ctx);
                }
                _ => {}
            }
            finish(ctx, &[], 0);
        }));
    });
}
// next(): self = &iterator, arg0 = result, arg1 = Self
extern "C" fn body_next(f: &mut SwiftFrame) {
    advance(f.arg(1), f.self_, f.arg(0), f.async_ctx);
}
crate::swift_entry!(obuntu_aot_seq_next, body_next);
fn next_pointer() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| function_pointer(crate::swift_entry_addr!(obuntu_aot_seq_next)) as u64)
}

/// Writes a sequence or iterator of type `md` at `out`: its base is taken from `from`, `how`
/// is the closure (+1) or the count.
fn build(md: u64, out: u64, from: u64, how: [u64; 2]) {
    let first = if descriptor_of(md) == descriptors(kind_of(md)).0 { generic_arg(md, 0) } else { base(md).iterator };
    init_take(first, field(md, out, BASE), from);
    wr64(field(md, out, HOW), how[0]);
    if kind_of(md) != DropFirst {
        wr64(field(md, out, HOW) + 8, how[1]);
    }
    if first != generic_arg(md, 0) || descriptor_of(md) == descriptors(kind_of(md)).1 {
        wr8(field(md, out, ENDED), 0);
    }
}

// makeAsyncIterator(), as a witness: self = &sequence (+1), arg0 = Self
extern "C" fn body_make_iterator(f: &mut SwiftFrame) {
    let (md, p) = (f.arg(0), f.self_);
    let kind = kind_of(md);
    let b = base(md);
    let args: Vec<u64> = (0..kind.params() as usize).map(|i| generic_arg(md, i)).collect();
    let iterator = gtype::instantiate(descriptors(kind).1, &args);
    let table = conforms(b.ty, protocol("AsyncSequence"));
    let from = task_alloc(size_of(b.iterator).max(1));
    // The base is consumed; everything of the sequence has a new owner then.
    call(witness(table, SEQUENCE_MAKE_ITERATOR), field(md, p, BASE), from, &[b.ty, table]);
    let how = field(md, p, HOW);
    let second = if kind == DropFirst { 0 } else { rd64(how + 8) };
    build(iterator, f.indirect, from, [rd64(how), second]);
    task_dealloc(from);
}
crate::swift_entry!(obuntu_aot_seq_make_iterator, body_make_iterator);

// ---------------------------------------------------------------- members

macro_rules! per_kind {
    ($(($kind:ident, $ma:ident, $mai:ident, $init:ident, $init_b:ident, $iinit:ident, $iinit_b:ident)),*) => {
        $(
            extern "C" fn $ma(_request: usize, a: usize, b: usize, c: usize) -> metadata::MetadataResponse {
                gtype::access(descriptors($kind).0, [a, b, c])
            }
            extern "C" fn $mai(_request: usize, a: usize, b: usize, c: usize) -> metadata::MetadataResponse {
                gtype::access(descriptors($kind).1, [a, b, c])
            }
            extern "C" fn $init_b(f: &mut SwiftFrame) {
                init(f, $kind, false);
            }
            crate::swift_entry!($init, $init_b);
            extern "C" fn $iinit_b(f: &mut SwiftFrame) {
                init(f, $kind, true);
            }
            crate::swift_entry!($iinit, $iinit_b);
        )*
        fn codes(k: Kind) -> [usize; 4] {
            match k {
                $($kind => [$ma as *const () as usize, $mai as *const () as usize, crate::swift_entry_addr!($init), crate::swift_entry_addr!($iinit)],)*
            }
        }
    };
}
per_kind!(
    (Map, ma_map, mai_map, obuntu_aot_seq_init_map, i_map, obuntu_aot_seq_iinit_map, ii_map),
    (CompactMap, ma_cm, mai_cm, obuntu_aot_seq_init_cm, i_cm, obuntu_aot_seq_iinit_cm, ii_cm),
    (ThrowingCompactMap, ma_tcm, mai_tcm, obuntu_aot_seq_init_tcm, i_tcm, obuntu_aot_seq_iinit_tcm, ii_tcm),
    (Filter, ma_f, mai_f, obuntu_aot_seq_init_f, i_f, obuntu_aot_seq_iinit_f, ii_f),
    (DropFirst, ma_d, mai_d, obuntu_aot_seq_init_d, i_d, obuntu_aot_seq_iinit_d, ii_d)
);
/// `init(_ base, closure or count)` of a sequence or an iterator: arg0 = &base (+1), then the
/// closure (+1) or the count, then the generic arguments.
fn init(f: &mut SwiftFrame, k: Kind, iterator: bool) {
    let types_at = if k == DropFirst { 2 } else { 3 };
    let args: Vec<u64> = (0..k.params() as usize).map(|i| f.arg(types_at + i)).collect();
    let (s, i) = descriptors(k);
    let md = gtype::instantiate(if iterator { i } else { s }, &args);
    build(md, f.indirect, f.arg(0), [f.arg(1), f.arg(2)]);
}
/// `base.map(_:)` and the like: self = &base, arg0-1 = the closure, arg2 = Self, arg3 = the new type.
fn derive(f: &mut SwiftFrame, k: Kind) {
    let args = if k.transforms() { vec![f.arg(2), f.arg(3)] } else { vec![f.arg(2)] };
    let md = gtype::instantiate(descriptors(k).0, &args);
    let from = Val::copy(f.arg(2), f.self_);
    from.consume(|p| build(md, f.indirect, p, [f.arg(0), retain(f.arg(1))]));
}
extern "C" fn body_derive_map(f: &mut SwiftFrame) {
    derive(f, Map);
}
crate::swift_entry!(obuntu_aot_seq_derive_map, body_derive_map);
extern "C" fn body_derive_compact(f: &mut SwiftFrame) {
    derive(f, CompactMap);
}
crate::swift_entry!(obuntu_aot_seq_derive_compact, body_derive_compact);
extern "C" fn body_derive_throwing_compact(f: &mut SwiftFrame) {
    derive(f, ThrowingCompactMap);
}
crate::swift_entry!(obuntu_aot_seq_derive_throwing_compact, body_derive_throwing_compact);
extern "C" fn body_derive_filter(f: &mut SwiftFrame) {
    derive(f, Filter);
}
crate::swift_entry!(obuntu_aot_seq_derive_filter, body_derive_filter);

// Getters: self = &value, arg0 = Self
extern "C" fn body_get_base(f: &mut SwiftFrame) {
    let md = f.arg(0);
    init_copy(generic_arg(md, 0), f.indirect, field(md, f.self_, BASE));
}
crate::swift_entry!(obuntu_aot_seq_get_base, body_get_base);
extern "C" fn body_get_closure(f: &mut SwiftFrame) {
    let how = field(f.arg(0), f.self_, HOW);
    f.ret2(rd64(how), retain(rd64(how + 8)));
}
crate::swift_entry!(obuntu_aot_seq_get_closure, body_get_closure);
extern "C" fn body_get_count(f: &mut SwiftFrame) {
    f.ret1(rd64(field(f.arg(0), f.self_, HOW)));
}
crate::swift_entry!(obuntu_aot_seq_get_count, body_get_count);
// arg0 = the new value, arg1 = Self
extern "C" fn body_set_count(f: &mut SwiftFrame) {
    wr64(field(f.arg(1), f.self_, HOW), f.arg(0));
}
crate::swift_entry!(obuntu_aot_seq_set_count, body_set_count);
// baseIterator { _modify }: arg0 = the coroutine's buffer, arg1 = Self; it is changed in place
extern "C" fn body_modify_iterator(f: &mut SwiftFrame) {
    f.ret2(crate::swift_entry_addr!(obuntu_aot_seq_modify_done) as u64, field(f.arg(1), f.self_, BASE));
}
crate::swift_entry!(obuntu_aot_seq_modify_iterator, body_modify_iterator);
extern "C" fn body_modify_done(_: &mut SwiftFrame) {}
crate::swift_entry!(obuntu_aot_seq_modify_done, body_modify_done);

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let mut add = |name: String, v: usize| {
        syms.insert(name.leak(), v);
    };
    for (k, name) in KINDS {
        let stem = format!("_$ss{}{name}V", name.len());
        let (s, i) = descriptors(k);
        let [ma, mai, init, iterator_init] = codes(k);
        add(format!("{stem}Mn"), s as usize);
        add(format!("{stem}Ma"), ma);
        add(format!("{stem}8IteratorVMn"), i as usize);
        add(format!("{stem}8IteratorVMa"), mai);
        let is_iterator = define_iterator(i, |ty| iterator_witnesses(element_of(ty), failure_of(ty), next_pointer()));
        let is_sequence = conformance::define(s, protocol("AsyncSequence"), None, |ty| {
            let k = kind_of(ty);
            let args: Vec<u64> = (0..k.params() as usize).map(|i| generic_arg(ty, i)).collect();
            let iterator = gtype::instantiate(descriptors(k).1, &args);
            sequence_witnesses(iterator, element_of(iterator), failure_of(iterator), crate::swift_entry_addr!(obuntu_aot_seq_make_iterator))
        });
        let (it, seq) = if k.transforms() { ("8IteratorVyxq__GScIsMc", "yxq_GScisMc") } else { ("8IteratorVyx_GScIsMc", "yxGScisMc") };
        add(format!("{stem}{it}"), is_iterator as usize);
        add(format!("{stem}{seq}"), is_sequence as usize);
        let get_closure = crate::swift_entry_addr!(obuntu_aot_seq_get_closure);
        let (make, make_iterator, closure) = match k {
            Map => ("_9transformAByxq_Gx_q_7ElementQzYactcfC", "_9transformADyxq__G0aD0Qz_q_7ElementQzYactcfC", "9transformyq_7ElementQzYacvg"),
            CompactMap => ("_9transformAByxq_Gx_q_Sg7ElementQzYactcfC", "_9transformADyxq__G0aE0Qz_q_Sg7ElementQzYactcfC", "9transformyq_Sg7ElementQzYacvg"),
            ThrowingCompactMap => ("_9transformAByxq_Gx_q_Sg7ElementQzYaKctcfC", "_9transformADyxq__G0aF0Qz_q_Sg7ElementQzYaKctcfC", "9transformyq_Sg7ElementQzYaKcvg"),
            Filter => ("_10isIncludedAByxGx_Sb7ElementQzYactcfC", "_10isIncludedADyx_G0aD0Qz_Sb7ElementQzYactcfC", "10isIncludedySb7ElementQzYacvg"),
            DropFirst => ("_8droppingAByxGx_SitcfC", "_5countADyx_G0aE0Qz_SitcfC", "5countSivg"),
        };
        let get = if k == DropFirst { crate::swift_entry_addr!(obuntu_aot_seq_get_count) } else { get_closure };
        add(format!("{stem}{make}"), init);
        add(format!("{stem}8IteratorV{make_iterator}"), iterator_init);
        add(format!("{stem}{closure}"), get);
        add(format!("{stem}8IteratorV{closure}"), get);
        add(format!("{stem}4basexvg"), crate::swift_entry_addr!(obuntu_aot_seq_get_base));
        // The mangling refers back to the words of the sequence's own name.
        let modify = match k {
            Map | Filter => "8IteratorV04baseD00aD0QzvM",
            CompactMap | DropFirst => "8IteratorV04baseE00aE0QzvM",
            ThrowingCompactMap => "8IteratorV04baseF00aF0QzvM",
        };
        add(format!("{stem}{modify}"), crate::swift_entry_addr!(obuntu_aot_seq_modify_iterator));
    }
    add("_$ss22AsyncDropFirstSequenceV8IteratorV5countSivs".to_owned(), crate::swift_entry_addr!(obuntu_aot_seq_set_count));
    add("_$sScisE3mapys16AsyncMapSequenceVyxqd__Gqd__7ElementQzYaclF".to_owned(), crate::swift_entry_addr!(obuntu_aot_seq_derive_map));
    add("_$sScisE10compactMapys07AsyncbC8SequenceVyxqd__Gqd__Sg7ElementQzYaclF".to_owned(), crate::swift_entry_addr!(obuntu_aot_seq_derive_compact));
    add("_$sScisE10compactMapys020AsyncThrowingCompactB8SequenceVyxqd__Gqd__Sg7ElementQzYaKclF".to_owned(), crate::swift_entry_addr!(obuntu_aot_seq_derive_throwing_compact));
    add("_$sScisE6filterys19AsyncFilterSequenceVyxGSb7ElementQzYaclF".to_owned(), crate::swift_entry_addr!(obuntu_aot_seq_derive_filter));
}
