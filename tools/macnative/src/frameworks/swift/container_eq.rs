//! `Equatable` and `Hashable` of the standard library's containers, which hold when their
//! contents have them: `Optional`, `Array`, `ContiguousArray`, `Dictionary`, `Set`, `Range`,
//! `ClosedRange` and `Result`.
//!
//! Each gets a conformance descriptor (what apps import), a factory so run-time lookups find the
//! conformance only when the contents really conform, and witnesses that compare and hash through
//! the contents' own witnesses.

use super::abi::{self, rd64, wr64, Frame};
use super::sequence::equal;
use super::{arena, conformance, desc, generic, metadata, protocols, stdlib};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

const EQ: &str = "_$sSQ2eeoiySbx_xtFZTq";
const HASH_INTO: &str = "_$sSH4hash4intoys6HasherVz_tFTq";
const HASH_VALUE: &str = "_$sSH9hashValueSivgTq";
const RAW_HASH: &str = "_$sSH13_rawHashValue4seedS2i_tFTq";
const HASH_BASE: &str = "_$sSHSQTb";

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Optional,
    Array,
    Dictionary,
    Set,
    Range,
    Result,
}

/// `(mangled bound type, descriptor, kind)`.
fn containers() -> [(&'static str, u64, Kind); 8] {
    [
        ("xSg", stdlib::desc_optional(), Kind::Optional),
        ("SayxG", stdlib::desc_array(), Kind::Array),
        ("s15ContiguousArrayVyxG", stdlib::desc_contiguous_array(), Kind::Array),
        ("SDyxq_G", stdlib::desc_dictionary(), Kind::Dictionary),
        ("ShyxG", stdlib::desc_set(), Kind::Set),
        ("SnyxG", stdlib::desc_range(), Kind::Range),
        ("SNyxG", stdlib::desc_closed_range(), Kind::Range),
        ("s6ResultOyxq_G", stdlib::desc_result(), Kind::Result),
    ]
}
fn kind_of(md: u64) -> Kind {
    let d = generic::descriptor_of(md);
    match containers().iter().find(|c| c.1 == d) {
        Some(c) => c.2,
        None => abi::fatal(&format!("container witness called for {}", generic::type_name(md, true))),
    }
}
fn arg(md: u64, i: u64) -> u64 {
    rd64(generic::generic_args_ptr(md) + 8 * i)
}
fn eq_of(ty: u64) -> u64 {
    conformance::swift_conformsToProtocol2(ty, stdlib::proto_equatable())
}
fn hash_of(ty: u64) -> u64 {
    conformance::swift_conformsToProtocol2(ty, stdlib::proto_hashable())
}
fn put(wt: u64, proto: u64, requirement: &str, value: u64) {
    let r = protocols::requirement(requirement).unwrap();
    wr64(wt + (r - desc::protocol_requirements_base(proto)), value);
}

// ---------------------------------------------------------------- comparing

/// Whether the two containers of type `md` at `a` and `b` are equal.
fn values_equal(md: u64, a: u64, b: u64) -> bool {
    let (t, u) = (arg(md, 0), arg(md, 1));
    let direct = |f: u64, args: &[u64]| abi::call_self(f, 0, args).0 & 1 != 0;
    match kind_of(md) {
        Kind::Optional => match (metadata::vwt_get_tag_sp(t, a, 1), metadata::vwt_get_tag_sp(t, b, 1)) {
            (0, 0) => equal(a, b, t, eq_of(t)),
            (x, y) => x == y,
        },
        Kind::Array => direct(crate::entry_addr!(obuntu_array_eq), &[rd64(a), rd64(b), t, eq_of(t)]),
        Kind::Dictionary => direct(crate::entry_addr!(obuntu_dictionary_eq), &[rd64(a), rd64(b), t, u, hash_of(t), eq_of(u)]),
        Kind::Set => direct(crate::entry_addr!(obuntu_set_eq), &[rd64(a), rd64(b), t, hash_of(t)]),
        Kind::Range => {
            let step = metadata::stride_of(t) as u64;
            let e = eq_of(t);
            equal(a, b, t, e) && equal(a + step, b + step, t, e)
        }
        Kind::Result => {
            let (ta, tb) = (metadata::vwt_get_enum_tag(md, a), metadata::vwt_get_enum_tag(md, b));
            if ta != tb {
                return false;
            }
            let payload = if ta == 0 { t } else { u };
            // projecting an enum's payload overwrites its case: work on copies
            let (x, y) = (super::sequence::Slot::copy_of(md, a), super::sequence::Slot::copy_of(md, b));
            metadata::vwt_project_enum(md, x.p);
            metadata::vwt_project_enum(md, y.p);
            let same = equal(x.p, y.p, payload, eq_of(payload));
            for s in [x, y] {
                metadata::vwt_destroy(payload, s.p);
                s.free();
            }
            same
        }
    }
}

/// Feeds the container at `p` into `hasher`.
fn hash_value_into(md: u64, hasher: u64, p: u64) {
    let (t, u) = (arg(md, 0), arg(md, 1));
    let one = |h: u64, q: u64, ty: u64| {
        let wt = hash_of(ty);
        abi::call_self(super::sequence::witness(wt, stdlib::proto_hashable(), HASH_INTO), q, &[h, ty, wt]);
    };
    match kind_of(md) {
        Kind::Optional => {
            let some = metadata::vwt_get_tag_sp(t, p, 1) == 0;
            stdlib::hasher_combine_bytes(hasher, &[some as u8]);
            if some {
                one(hasher, p, t);
            }
        }
        Kind::Array => {
            abi::call_self(crate::entry_addr!(obuntu_array_hash), 0, &[hasher, rd64(p), t, hash_of(t)]);
        }
        Kind::Dictionary => {
            abi::call_self(crate::entry_addr!(obuntu_dictionary_hash), 0, &[hasher, rd64(p), t, u, hash_of(t), hash_of(u)]);
        }
        Kind::Set => {
            // the order of elements does not matter
            let table = conformance::swift_conformsToProtocol2(md, stdlib::proto_sequence());
            let mut all = 0u64;
            super::sequence::for_each(p, md, table, &mut |e| {
                let mut h = [0u64; 12];
                let hp = h.as_mut_ptr() as u64;
                stdlib::hasher_init(hp, 0);
                one(hp, e, t);
                all ^= stdlib::hasher_finalize(hp);
                true
            });
            stdlib::hasher_combine_u64(hasher, all);
        }
        Kind::Range => {
            one(hasher, p, t);
            one(hasher, p + metadata::stride_of(t) as u64, t);
        }
        Kind::Result => {
            let tag = metadata::vwt_get_enum_tag(md, p);
            stdlib::hasher_combine_bytes(hasher, &[tag as u8]);
            let payload = if tag == 0 { t } else { u };
            let c = super::sequence::Slot::copy_of(md, p);
            metadata::vwt_project_enum(md, c.p);
            one(hasher, c.p, payload);
            metadata::vwt_destroy(payload, c.p);
            c.free();
        }
    }
}
fn hash_with_seed(md: u64, p: u64, seed: u64) -> u64 {
    let mut h = [0u64; 12];
    let hp = h.as_mut_ptr() as u64;
    stdlib::hasher_init(hp, seed);
    hash_value_into(md, hp, p);
    stdlib::hasher_finalize(hp)
}

// ---------------------------------------------------------------- witnesses

// ==: (&lhs, &rhs, Self, table)
extern "C" fn body_eq(f: &mut Frame) {
    let r = values_equal(f.arg(2), f.arg(0), f.arg(1));
    f.ret1(r as u64);
}
crate::swift_entry!(obuntu_ceq_eq, body_eq);
// hash(into:): self = &value, (&hasher, Self, table)
extern "C" fn body_hash_into(f: &mut Frame) {
    hash_value_into(f.arg(1), f.arg(0), f.self_);
}
crate::swift_entry!(obuntu_ceq_hash_into, body_hash_into);
// hashValue: self = &value, (Self, table)
extern "C" fn body_hash_value(f: &mut Frame) {
    f.ret1(hash_with_seed(f.arg(0), f.self_, 0));
}
crate::swift_entry!(obuntu_ceq_hash_value, body_hash_value);
// _rawHashValue(seed:): self = &value, (seed, Self, table)
extern "C" fn body_raw_hash(f: &mut Frame) {
    f.ret1(hash_with_seed(f.arg(1), f.self_, f.arg(0)));
}
crate::swift_entry!(obuntu_ceq_raw_hash, body_raw_hash);

// Result.==: (&lhs, &rhs, Success, Failure, tables)
extern "C" fn body_result_eq(f: &mut Frame) {
    let md = stdlib::md_result(f.arg(2), f.arg(3), 0);
    f.ret1(values_equal(md, f.arg(0), f.arg(1)) as u64);
}
crate::swift_entry!(obuntu_ceq_result_eq, body_result_eq);

// ---------------------------------------------------------------- tables

fn fill(wt: u64, ty: u64, hashable: bool) {
    if hashable {
        let p = stdlib::proto_hashable();
        put(wt, p, HASH_BASE, eq_of(ty));
        put(wt, p, HASH_VALUE, crate::entry_addr!(obuntu_ceq_hash_value));
        put(wt, p, HASH_INTO, crate::entry_addr!(obuntu_ceq_hash_into));
        put(wt, p, RAW_HASH, crate::entry_addr!(obuntu_ceq_raw_hash));
    } else {
        put(wt, stdlib::proto_equatable(), EQ, crate::entry_addr!(obuntu_ceq_eq));
    }
}
extern "C" fn inst_eq(wt: u64, ty: u64, _: u64) {
    fill(wt, ty, false);
}
extern "C" fn inst_hash(wt: u64, ty: u64, _: u64) {
    fill(wt, ty, true);
}

/// The conformance descriptor of a container (not entered in the global list: run-time lookups go
/// through `factory`, which checks the contents).
fn conformance_of(type_desc: u64, hashable: bool) -> u64 {
    static C: OnceLock<Mutex<HashMap<(u64, bool), u64>>> = OnceLock::new();
    let mut g = C.get_or_init(Default::default).lock().unwrap();
    *g.entry((type_desc, hashable)).or_insert_with(|| {
        let proto = if hashable { stdlib::proto_hashable() } else { stdlib::proto_equatable() };
        let words = 1 + desc::protocol_num_requirements(proto) as u16;
        let pattern = arena::alloc(words as usize * 8, 8);
        let cd = arena::alloc(32, 8);
        arena::set_rel_indirect(cd, proto);
        arena::set_rel(cd + 4, type_desc);
        arena::set_rel(cd + 8, pattern);
        abi::wr32(cd + 12, 1 << 17); // HasGenericWitnessTable
        abi::wr16(cd + 16, words);
        abi::wr16(cd + 18, 1); // RequiresInstantiation
        arena::set_rel(cd + 20, if hashable { inst_hash } else { inst_eq } as *const () as u64);
        arena::set_rel(cd + 24, 0);
        cd
    })
}

fn factory(ty: u64, hashable: bool) -> u64 {
    let conforms = |t: u64| if hashable { hash_of(t) != 0 } else { eq_of(t) != 0 };
    let holds = match kind_of(ty) {
        // keys and elements are always Hashable
        Kind::Set => true,
        Kind::Dictionary => conforms(arg(ty, 1)),
        Kind::Result => conforms(arg(ty, 0)) && conforms(arg(ty, 1)),
        Kind::Range if !hashable => true, // a Bound is Comparable, so Equatable
        _ => conforms(arg(ty, 0)),
    };
    if holds { conformance::swift_getWitnessTable(conformance_of(generic::descriptor_of(ty), hashable), ty, 0) } else { 0 }
}
fn factory_eq(ty: u64) -> u64 {
    factory(ty, false)
}
fn factory_hash(ty: u64) -> u64 {
    factory(ty, true)
}

pub fn register() {
    for (_, d, _) in containers() {
        conformance::register_generic_conformance_factory(d, stdlib::proto_equatable(), factory_eq);
        conformance::register_generic_conformance_factory(d, stdlib::proto_hashable(), factory_hash);
    }
}

pub fn resolve(name: &str) -> Option<u64> {
    let body = name.strip_prefix("_$s")?;
    match body {
        "s6ResultOsSQRzSQR_rlE2eeoiySbAByxq_G_ADtFZ" => return Some(crate::entry_addr!(obuntu_ceq_result_eq)),
        // self = &value, (&hasher, Self, table) / (Self, table)
        "SnsSHRzrlE4hash4intoys6HasherVz_tF" | "SNsSHRzrlE4hash4intoys6HasherVz_tF" => return Some(crate::entry_addr!(obuntu_ceq_hash_into)),
        "SqsSHRzlE9hashValueSivg" | "SnsSHRzrlE9hashValueSivg" | "SNsSHRzrlE9hashValueSivg" => return Some(crate::entry_addr!(obuntu_ceq_hash_value)),
        _ => {}
    }
    let body = body.strip_suffix("Mc")?;
    for (stem, d, _) in containers() {
        if let Some(rest) = body.strip_prefix(stem) {
            let hashable = match rest.get(..2) {
                Some("SQ") => false,
                Some("SH") => true,
                _ => return None,
            };
            return Some(conformance_of(d, hashable));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eq(md: u64, a: u64, b: u64) -> bool {
        equal(a, b, md, eq_of(md))
    }
    fn hash(md: u64, a: u64) -> u64 {
        let wt = hash_of(md);
        abi::call_self(super::super::sequence::witness(wt, stdlib::proto_hashable(), RAW_HASH), a, &[7, md, wt]).0
    }

    #[test]
    fn optionals_compare_and_hash_by_their_contents() {
        super::super::ensure();
        let int = stdlib::md_int();
        let opt = stdlib::md_optional(int);
        let make = |v: Option<i64>| {
            let s = super::super::sequence::Slot::new(opt);
            wr64(s.p, v.unwrap_or(0) as u64);
            metadata::vwt_store_tag_sp(int, s.p, v.is_none() as u32, 1);
            s.p
        };
        let (a, b, c, n, m) = (make(Some(5)), make(Some(5)), make(Some(6)), make(None), make(None));
        assert!(eq(opt, a, b) && !eq(opt, a, c) && !eq(opt, a, n) && !eq(opt, n, a) && eq(opt, n, m));
        assert_eq!(hash(opt, a), hash(opt, b));
        assert_ne!(hash(opt, a), hash(opt, c));
        assert_ne!(hash(opt, a), hash(opt, n));
    }

    #[test]
    fn a_container_conforms_only_when_its_contents_do() {
        super::super::ensure();
        let any = metadata::any_metadata();
        assert_eq!(eq_of(stdlib::md_optional(any)), 0);
        assert_eq!(hash_of(stdlib::md_array(any)), 0);
        assert_ne!(eq_of(stdlib::md_array(stdlib::md_optional(stdlib::md_string()))), 0);
    }

    #[test]
    fn ranges_have_the_layout_of_their_bounds() {
        super::super::ensure();
        let r = super::super::gtype::instantiate(stdlib::desc_range(), &[stdlib::md_string()]);
        assert_eq!(metadata::size_of(r), 32);
        let ri = super::super::gtype::instantiate(stdlib::desc_range(), &[stdlib::md_int()]);
        let (x, y, z) = ([1u64, 4], [1u64, 4], [1u64, 5]);
        let p = |v: &[u64; 2]| std::hint::black_box(v).as_ptr() as u64;
        assert!(eq(ri, p(&x), p(&y)) && !eq(ri, p(&x), p(&z)));
        assert_eq!(hash(ri, p(&x)), hash(ri, p(&y)));
    }
}
