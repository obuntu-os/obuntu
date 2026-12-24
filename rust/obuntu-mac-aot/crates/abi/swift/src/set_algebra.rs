//! `SetAlgebra`, `OptionSet` and `ExpressibleByArrayLiteral`: the protocols, what they do for
//! types that leave it to them, and the conformances of the runtime's own option sets.

use crate::combine::core::Val;
use crate::combine::sources::sequence_iter;
use crate::conformance;
use crate::protocol_table::*;
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::sync::OnceLock;

const ELEMENT: &str = "_$s7Elements10SetAlgebraPTl";
const EMPTY: &str = "_$ss10SetAlgebraPxycfCTq";
const INSERT: &str = "_$ss10SetAlgebraP6insertySb8inserted_7ElementQz17memberAfterInserttAFnFTq";
const LITERAL: &str = "_$ss25ExpressibleByArrayLiteralP05arrayD0x0cD7ElementQzd_tcfCTq";
static PROTOCOLS: &[Protocol] = &[
    Protocol {
        name: "ExpressibleByArrayLiteral",
        stem: "s25ExpressibleByArrayLiteral",
        key: "s25ExpressibleByArrayLiteralP",
        class_bound: false,
        associated: &["ArrayLiteralElement"],
        requirements: &[("_$s19ArrayLiteralElements013ExpressibleByaB0PTl", TYPE, -1), (LITERAL, INIT, 2)],
    },
    Protocol {
        name: "SetAlgebra",
        stem: "s10SetAlgebra",
        key: "s10SetAlgebraP",
        class_bound: false,
        associated: &["Element"],
        requirements: &[
            ("_$ss10SetAlgebraPSQTb", BASE, -1),
            ("_$ss10SetAlgebraPs25ExpressibleByArrayLiteralTb", BASE, -1),
            (ELEMENT, TYPE, -1),
            (EMPTY, INIT, 1),
            ("_$ss10SetAlgebraP8containsySb7ElementQzFTq", METHOD, 2),
            ("_$ss10SetAlgebraP5unionyxxnFTq", METHOD, 2),
            ("_$ss10SetAlgebraP12intersectionyxxFTq", METHOD, 2),
            ("_$ss10SetAlgebraP19symmetricDifferenceyxxnFTq", METHOD, 2),
            (INSERT, METHOD, 3),
            ("_$ss10SetAlgebraP6removey7ElementQzSgAEFTq", METHOD, 2),
            ("_$ss10SetAlgebraP6update4with7ElementQzSgAFn_tFTq", METHOD, 2),
            ("_$ss10SetAlgebraP9formUnionyyxnFTq", METHOD, 2),
            ("_$ss10SetAlgebraP16formIntersectionyyxFTq", METHOD, 2),
            ("_$ss10SetAlgebraP23formSymmetricDifferenceyyxnFTq", METHOD, 2),
            ("_$ss10SetAlgebraP11subtractingyxxFTq", METHOD, 2),
            ("_$ss10SetAlgebraP8isSubset2ofSbx_tFTq", METHOD, 2),
            ("_$ss10SetAlgebraP10isDisjoint4withSbx_tFTq", METHOD, 2),
            ("_$ss10SetAlgebraP10isSuperset2ofSbx_tFTq", METHOD, 2),
            ("_$ss10SetAlgebraP7isEmptySbvgTq", GETTER, 1),
            ("_$ss10SetAlgebraPyxqd__ncSTRd__7ElementQyd__ACRtzlufCTq", INIT, 4),
            ("_$ss10SetAlgebraP8subtractyyxFTq", METHOD, 2),
        ],
    },
    Protocol {
        name: "OptionSet",
        stem: "s9OptionSet",
        key: "s9OptionSetP",
        class_bound: false,
        associated: &[],
        requirements: &[("_$ss9OptionSetPSYTb", BASE, -1), ("_$ss9OptionSetPs0B7AlgebraTb", BASE, -1), ("_$ss9OptionSetP8rawValuex03RawD0Qz_tcfCTq", INIT, 2)],
    },
];
fn table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| Table::new(PROTOCOLS, |_| 0))
}

/// Makes a set of type `ty` at `out`, holding `items`.
fn fill(ty: u64, wt: u64, out: u64, items: impl IntoIterator<Item = Val>) {
    let element = table().associated(ty, wt, ELEMENT);
    call(table().witness(wt, EMPTY), 0, out, &[ty, wt]);
    let insert = table().witness(wt, INSERT);
    for item in items {
        // What is in the set afterwards comes back via arg0 (partially indirect tuple return),
        // and is not wanted.
        drop(Val::make(element, |after| {
            item.consume(|p| call(insert, out, 0, &[after, p, ty, wt]));
        }));
    }
}
fn of_array(f: &SwiftFrame, element: u64) -> Vec<Val> {
    let array = f.arg(0);
    let all = (0..rd64(array + 16)).map(|i| Val::copy(element, array + 32 + i * stride_of(element) as u64)).collect();
    release(array);
    all
}
// SetAlgebra.init(_: some Sequence): arg0 = &sequence, then Self, S and their tables
extern "C" fn b_of_sequence(f: &mut SwiftFrame) {
    fill(f.arg(1), f.arg(3), f.indirect, sequence_iter(f.arg(0), f.arg(2), f.arg(4)));
    destroy(f.arg(2), f.arg(0));
}
crate::swift_entry!(obuntu_aot_algebra_of_sequence, b_of_sequence);
// SetAlgebra.init(arrayLiteral:): arg0 = the array, then Self and its table
extern "C" fn b_of_literal(f: &mut SwiftFrame) {
    let (ty, wt) = (f.arg(1), f.arg(2));
    let items = of_array(f, table().associated(ty, wt, ELEMENT));
    fill(ty, wt, f.indirect, items);
}
crate::swift_entry!(obuntu_aot_algebra_of_literal, b_of_literal);
// SetAlgebra.isEmpty: self = &set, then Self and its table
extern "C" fn b_is_empty(f: &mut SwiftFrame) {
    let (ty, wt) = (f.arg(0), f.arg(1));
    let none = Val::make(ty, |out| {
        call(table().witness(wt, EMPTY), 0, out, &[ty, wt]);
    });
    f.ret1(crate::container_eq::equal(ty, conforms(ty, known_protocol("SQ")), f.self_, none.p()) as u64);
}
crate::swift_entry!(obuntu_aot_algebra_is_empty, b_is_empty);

// ---------------------------------------------------------------- The runtime's own option sets

/// The bits at `p` of a set of type `ty`: its raw value, up to eight bytes.
fn bits(ty: u64, p: u64) -> u64 {
    (0..size_of(ty) as u64).fold(0, |v, i| v | (rd8(p + i) as u64) << (8 * i))
}
fn put(ty: u64, p: u64, v: u64) {
    (0..size_of(ty) as u64).for_each(|i| wr8(p + i, (v >> (8 * i)) as u8));
}
/// Gives back what a member that was or was not there leaves: that member, or nil.
fn give(ty: u64, f: &SwiftFrame, v: u64) {
    put(ty, f.indirect, v);
    store_nil(ty, f.indirect, v == 0);
}
macro_rules! witnesses {
    ($($name:ident $body:ident |$f:ident, $ty:ident| $of:expr, $e:expr;)*) => { $(
        extern "C" fn $body($f: &mut SwiftFrame) {
            let $ty = $f.arg($of);
            $e
        }
        crate::swift_entry!($name, $body);
    )* };
}
// Methods take the other set (or member) by address, then the type
witnesses! {
    obuntu_aot_options_empty w_empty |f, ty| 0, put(ty, f.indirect, 0);
    obuntu_aot_options_contains w_contains |f, ty| 1, { let m = bits(ty, f.arg(0)); f.ret1((bits(ty, f.self_) & m == m) as u64) };
    obuntu_aot_options_union w_union |f, ty| 1, put(ty, f.indirect, bits(ty, f.self_) | bits(ty, f.arg(0)));
    obuntu_aot_options_intersection w_intersection |f, ty| 1, put(ty, f.indirect, bits(ty, f.self_) & bits(ty, f.arg(0)));
    obuntu_aot_options_difference w_difference |f, ty| 1, put(ty, f.indirect, bits(ty, f.self_) ^ bits(ty, f.arg(0)));
    obuntu_aot_options_insert w_insert |f, ty| 2, {
        let (out_elem, m) = (f.arg(0), bits(ty, f.arg(1)));
        let own = bits(ty, f.self_);
        put(ty, f.self_, own | m);
        put(ty, out_elem, if own & m == m { own & m } else { m });
        f.ret1((own & m != m) as u64);
    };
    obuntu_aot_options_remove w_remove |f, ty| 1, {
        let (own, m) = (bits(ty, f.self_), bits(ty, f.arg(0)));
        put(ty, f.self_, own & !m);
        give(ty, f, own & m);
    };
    obuntu_aot_options_update w_update |f, ty| 1, {
        let (own, m) = (bits(ty, f.self_), bits(ty, f.arg(0)));
        put(ty, f.self_, own | m);
        give(ty, f, own & m);
    };
    obuntu_aot_options_form_union w_form_union |f, ty| 1, put(ty, f.self_, bits(ty, f.self_) | bits(ty, f.arg(0)));
    obuntu_aot_options_form_intersection w_form_intersection |f, ty| 1, put(ty, f.self_, bits(ty, f.self_) & bits(ty, f.arg(0)));
    obuntu_aot_options_form_difference w_form_difference |f, ty| 1, put(ty, f.self_, bits(ty, f.self_) ^ bits(ty, f.arg(0)));
    obuntu_aot_options_subtracting w_subtracting |f, ty| 1, put(ty, f.indirect, bits(ty, f.self_) & !bits(ty, f.arg(0)));
    obuntu_aot_options_subtract w_subtract |f, ty| 1, put(ty, f.self_, bits(ty, f.self_) & !bits(ty, f.arg(0)));
    obuntu_aot_options_subset w_subset |f, ty| 1, f.ret1((bits(ty, f.self_) & !bits(ty, f.arg(0)) == 0) as u64);
    obuntu_aot_options_disjoint w_disjoint |f, ty| 1, f.ret1((bits(ty, f.self_) & bits(ty, f.arg(0)) == 0) as u64);
    obuntu_aot_options_superset w_superset |f, ty| 1, f.ret1((bits(ty, f.arg(0)) & !bits(ty, f.self_) == 0) as u64);
    obuntu_aot_options_is_empty w_is_empty |f, ty| 0, f.ret1((bits(ty, f.self_) == 0) as u64);
    obuntu_aot_options_equal w_equal |f, ty| 2, f.ret1((bits(ty, f.arg(0)) == bits(ty, f.arg(1))) as u64);
    // init(_: some Sequence): arg0 = &sequence, arg1-2 = its type and table
    obuntu_aot_options_of_sequence w_of_sequence |f, ty| 3, {
        let all = sequence_iter(f.arg(0), f.arg(1), f.arg(2)).fold(0, |v, m| v | bits(ty, m.p()));
        destroy(f.arg(1), f.arg(0));
        put(ty, f.indirect, all);
    };
    obuntu_aot_options_of_literal w_of_literal |f, ty| 1, {
        let all = of_array(f, ty).iter().fold(0, |v, m| v | bits(ty, m.p()));
        put(ty, f.indirect, all);
    };
    // init(rawValue:): arg0 = &the raw value, as wide as the set
    obuntu_aot_options_of_raw w_of_raw |f, ty| 1, put(ty, f.indirect, bits(ty, f.arg(0)));
}

/// Makes the type whose symbols begin with `stem` an option set. Its values are their raw
/// values, and it is its own element.
pub fn register_option_set(syms: &mut HashMap<&'static str, usize>, stem: &str) {
    use crate::swift_entry_addr as addr;
    let Some(&descriptor) = syms.get(format!("_$s{stem}Mn").as_str()) else { return };
    let d = descriptor as u64;
    conformance::define(d, known_protocol("SQ"), None, |_| vec![(1, addr!(obuntu_aot_options_equal) as u64)]);
    let literal = conformance::define(d, known_protocol("s25ExpressibleByArrayLiteralP"), None, |ty| vec![(1, ty), (2, addr!(obuntu_aot_options_of_literal) as u64)]);
    let algebra = conformance::define(d, known_protocol("s10SetAlgebraP"), None, |ty| {
        let own = [
            addr!(obuntu_aot_options_empty), addr!(obuntu_aot_options_contains), addr!(obuntu_aot_options_union), addr!(obuntu_aot_options_intersection),
            addr!(obuntu_aot_options_difference), addr!(obuntu_aot_options_insert), addr!(obuntu_aot_options_remove), addr!(obuntu_aot_options_update),
            addr!(obuntu_aot_options_form_union), addr!(obuntu_aot_options_form_intersection), addr!(obuntu_aot_options_form_difference),
            addr!(obuntu_aot_options_subtracting), addr!(obuntu_aot_options_subset), addr!(obuntu_aot_options_disjoint), addr!(obuntu_aot_options_superset),
            addr!(obuntu_aot_options_is_empty), addr!(obuntu_aot_options_of_sequence), addr!(obuntu_aot_options_subtract),
        ];
        let first = [conforms(ty, known_protocol("SQ")), conforms(ty, known_protocol("s25ExpressibleByArrayLiteralP")), ty];
        first.into_iter().chain(own.map(|a| a as u64)).enumerate().map(|(i, w)| (i + 1, w)).collect()
    });
    let options = conformance::define(d, known_protocol("s9OptionSetP"), None, |ty| {
        vec![(1, conforms(ty, known_protocol("SY"))), (2, conforms(ty, known_protocol("s10SetAlgebraP"))), (3, addr!(obuntu_aot_options_of_raw) as u64)]
    });
    for (protocol, c) in [("s25ExpressibleByArrayLiteral", literal), ("s10SetAlgebra", algebra), ("s9OptionSet", options)] {
        syms.insert(format!("_$s{stem}{protocol}{}Mc", module_word(stem)).leak(), c as usize);
    }
}
/// How a conformance's name repeats its module: the first word of the type's own name, or the
/// module that extends a C type.
fn module_word(stem: &str) -> &'static str {
    if stem.starts_with("So") { "AC" } else { "AA" }
}

/// A set whose members are numbers, for the conformances of sets that are not option sets.
pub trait Members: Clone + Default {
    fn at(p: u64) -> Self;
    fn put(self, p: u64);
    fn one(member: u64) -> Self;
    fn has(&self, member: u64) -> bool;
    fn with(&self, other: &Self) -> Self;
    fn without(&self, other: &Self) -> Self;
    fn is_none(&self) -> bool;
    /// How many bytes a member takes.
    const SIZE: u64;
}
fn member<T: Members>(p: u64) -> u64 {
    if T::SIZE == 4 { rd32(p) as u64 } else { rd64(p) }
}
fn put_member<T: Members>(p: u64, v: u64) {
    if T::SIZE == 4 { wr32(p, v as u32) } else { wr64(p, v) }
}
fn give_member<T: Members>(f: &SwiftFrame, v: u64, there: bool) {
    put_member::<T>(f.indirect, if there { v } else { 0 });
    wr8(f.indirect + T::SIZE, !there as u8);
}
fn both<T: Members>(a: &T, b: &T) -> T {
    a.without(&a.without(b))
}
fn either<T: Members>(a: &T, b: &T) -> T {
    a.without(b).with(&b.without(a))
}
/// Requirement `N` of `SetAlgebra`, counted from `init()`, for sets of type `T`.
pub extern "C" fn members_witness<T: Members, const N: usize>(f: &mut SwiftFrame) {
    let own = || T::at(f.self_);
    // What is given to a consuming requirement is let go here.
    let other = || T::at(f.arg(0));
    match N {
        0 => T::default().put(f.indirect),
        1 => f.ret1(own().has(member::<T>(f.arg(0))) as u64),
        2 => own().with(&other()).put(f.indirect),
        3 => both(&own(), &other()).put(f.indirect),
        4 => either(&own(), &other()).put(f.indirect),
        5 => {
            // `insert(_:) -> (inserted: Bool, memberAfterInsert: Element)`:
            // arg0 = &memberAfterInsert, arg1 = &newMember, arg2 = Self, arg3 = wt.
            let out_elem = f.arg(0);
            let m = member::<T>(f.arg(1));
            let (set, there) = (own(), own().has(m));
            replace(f.self_, set.with(&T::one(m)));
            put_member::<T>(out_elem, m);
            f.ret1(!there as u64);
        }
        7 => {
            let m = member::<T>(f.arg(0));
            let (set, there) = (own(), own().has(m));
            replace(f.self_, set.with(&T::one(m)));
            give_member::<T>(f, m, there);
        }
        6 => {
            let m = member::<T>(f.arg(0));
            let there = own().has(m);
            replace(f.self_, own().without(&T::one(m)));
            give_member::<T>(f, m, there);
        }
        8 => replace(f.self_, own().with(&other())),
        9 => replace(f.self_, both(&own(), &other())),
        10 => replace(f.self_, either(&own(), &other())),
        11 => own().without(&other()).put(f.indirect),
        12 => f.ret1(own().without(&other()).is_none() as u64),
        13 => f.ret1(both(&own(), &other()).is_none() as u64),
        14 => f.ret1(other().without(&own()).is_none() as u64),
        15 => f.ret1(own().is_none() as u64),
        16 => {
            let all = sequence_iter(f.arg(0), f.arg(1), f.arg(2)).fold(T::default(), |s, m| s.with(&T::one(member::<T>(m.p()))));
            destroy(f.arg(1), f.arg(0));
            all.put(f.indirect);
        }
        17 => replace(f.self_, own().without(&other())),
        _ => {
            // init(arrayLiteral:)
            let array = f.arg(0);
            let all = (0..rd64(array + 16)).fold(T::default(), |s, i| s.with(&T::one(member::<T>(array + 32 + i * T::SIZE))));
            release(array);
            all.put(f.indirect);
        }
    }
}
fn replace<T: Members>(p: u64, new: T) {
    let old = rd64(p);
    new.put(p);
    release(old);
}
/// The same requirements' entries, made with [`crate::members_entries`], for type `stem`,
/// under the conformances' names.
pub fn register_members(syms: &mut HashMap<&'static str, usize>, stem: &str, names: [&str; 2], algebra: conformance::Witnesses, literal: conformance::Witnesses) {
    let d = descriptor_of(known_type(stem));
    let literal = conformance::define(d, known_protocol("s25ExpressibleByArrayLiteralP"), None, literal);
    let algebra = conformance::define(d, known_protocol("s10SetAlgebraP"), None, algebra);
    syms.insert(format!("_$s{}", names[0]).leak(), algebra as usize);
    syms.insert(format!("_$s{}", names[1]).leak(), literal as usize);
}
/// Entries for [`members_witness`], and the witnesses of a table of them.
#[macro_export]
macro_rules! members_entries {
    ($ty:ty, $element:literal, $algebra:ident, $literal:ident, [$($n:literal $entry:ident),*], $of_literal:ident) => {
        $($crate::swift_entry!($entry, $crate::set_algebra::members_witness::<$ty, $n>);)*
        $crate::swift_entry!($of_literal, $crate::set_algebra::members_witness::<$ty, 18>);
        fn $algebra(ty: u64) -> Vec<(usize, u64)> {
            let first = [conforms(ty, known_protocol("SQ")), conforms(ty, known_protocol("s25ExpressibleByArrayLiteralP")), known_type($element)];
            first.into_iter().chain([$($crate::swift_entry_addr!($entry) as u64),*]).enumerate().map(|(i, w)| (i + 1, w)).collect()
        }
        fn $literal(_: u64) -> Vec<(usize, u64)> {
            vec![(1, known_type($element)), (2, $crate::swift_entry_addr!($of_literal) as u64)]
        }
    };
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    use crate::swift_entry_addr as addr;
    table().register_symbols(syms);
    syms.insert("_$ss10SetAlgebraPsEyxqd__ncSTRd__7ElementQyd__ACRtzlufC", addr!(obuntu_aot_algebra_of_sequence));
    syms.insert("_$ss10SetAlgebraPsE12arrayLiteralx7ElementQzd_tcfC", addr!(obuntu_aot_algebra_of_literal));
    syms.insert("_$ss10SetAlgebraPsE7isEmptySbvg", addr!(obuntu_aot_algebra_is_empty));
    for stem in [
        "8Dispatch0A13WorkItemFlagsV",
        "10Foundation11JSONEncoderC16OutputFormattingV",
        "So17OS_dispatch_queueC8DispatchE10AttributesV",
        "So24OS_dispatch_queue_serialC8DispatchE10AttributesV",
        "So18OS_dispatch_sourceC8DispatchE10TimerFlagsV",
        "So18OS_dispatch_sourceC8DispatchE15FileSystemEventV",
        "So18OS_dispatch_sourceC8DispatchE19MemoryPressureEventV",
    ] {
        register_option_set(syms, stem);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn option_sets_hold_every_option_listed() {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        let stem = "10Foundation11JSONEncoderC16OutputFormattingV";
        let ty = call(syms[format!("_$s{stem}Ma").as_str()] as u64, 0, 0, &[0]).ints[0];
        let wt = conforms(ty, known_protocol("s10SetAlgebraP"));
        assert_ne!(wt, 0);
        let array = |items: &[u64]| {
            let a = crate::stdlib::swift_allocate_uninitialized_array(items.len(), ty as *const std::ffi::c_void);
            items.iter().enumerate().for_each(|(i, &v)| put(ty, a.elem_ptr as u64 + (i * stride_of(ty)) as u64, v));
            a.array_storage as u64
        };
        let place = || Box::leak(Box::new([!0u64; 2])).as_mut_ptr() as u64;
        // `[.a, .b]`, by every way there is to it.
        let out = place();
        call(syms["_$ss10SetAlgebraPsE12arrayLiteralx7ElementQzd_tcfC"] as u64, 0, out, &[array(&[1, 4]), ty, wt]);
        assert_eq!(bits(ty, out), 5);
        let sequence = place();
        wr64(sequence, array(&[2, 8, 2]));
        let of = array_of(ty);
        let list = conforms(of, known_protocol("ST"));
        call(syms["_$ss10SetAlgebraPyxqd__ncSTRd__7ElementQyd__ACRtzlufCTj"] as u64, 0, out, &[sequence, of, list, ty, wt]);
        assert_eq!(bits(ty, out), 10);
        wr64(sequence, array(&[1, 16]));
        call(syms["_$ss10SetAlgebraPsEyxqd__ncSTRd__7ElementQyd__ACRtzlufC"] as u64, 0, out, &[sequence, ty, of, wt, list]);
        assert_eq!(bits(ty, out), 17);

        let member = place();
        put(ty, member, 1);
        let after = place();
        let r = call(syms["_$ss10SetAlgebraP6insertySb8inserted_7ElementQz17memberAfterInserttAFnFTj"] as u64, out, 0, &[after, member, ty, wt]);
        assert_eq!((r.ints[0] & 1, bits(ty, after), bits(ty, out)), (0, 1, 17));
        call(syms["_$ss10SetAlgebraPxycfCTj"] as u64, 0, out, &[ty, wt]);
        assert_eq!(call(syms["_$ss10SetAlgebraPsE7isEmptySbvg"] as u64, out, 0, &[ty, wt]).ints[0] & 1, 1);
    }
}
