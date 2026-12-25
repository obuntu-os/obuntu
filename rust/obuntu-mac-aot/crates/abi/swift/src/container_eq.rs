//! `Equatable` and `Hashable` of the standard library's containers, which hold when their
//! contents have them: `Optional`, `Array`, `Dictionary`, `Set`, `Range`, `ClosedRange` and
//! `Result`.
//!
//! Each gets a conformance descriptor (what apps import) whose condition checks the contents,
//! and witnesses that compare and hash through the contents' own witnesses. They feed the
//! hasher the way the standard library's inlinable definitions do.

use crate::conformance;
use crate::hash_table::Table;
use crate::hasher::SwiftHasher;
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::sync::OnceLock;

/// Slots of `Equatable`, `Hashable` and `RawRepresentable` tables.
const EQUALS: u64 = 1;
const HASHABLE_EQUATABLE: u64 = 1;
const HASH_VALUE: u64 = 2;
const HASH_INTO: u64 = 3;
const RAW_HASH: u64 = 4;
const RAW_VALUE_GETTER: u64 = 3;

/// The first element of an array's storage.
const ELEMENTS: u64 = 32;

fn witness(ty: u64, wt: u64, slot: u64, what: &str) -> u64 {
    let f = if wt < 0x1000 { 0 } else { rd64(wt + 8 * slot) };
    if f < 0x1000 {
        fatal(&format!("{} has no {what}", type_name(ty)));
    }
    f
}

/// Whether the values at `a` and `b` of type `ty` are equal, by its `Equatable` table.
pub fn equal(ty: u64, wt: u64, a: u64, b: u64) -> bool {
    // A static method: self is the type.
    call(witness(ty, wt, EQUALS, "=="), ty, 0, &[a, b, ty, wt]).ints[0] & 1 != 0
}
/// Feeds the value at `p` of type `ty` to the hasher at `hasher`, by its `Hashable` table.
pub fn hash_into(ty: u64, wt: u64, p: u64, hasher: u64) {
    call(witness(ty, wt, HASH_INTO, "hash(into:)"), p, 0, &[hasher, ty, wt]);
}
/// `_rawHashValue(seed:)` of the value at `p`.
pub fn raw_hash(ty: u64, wt: u64, p: u64, seed: u64) -> u64 {
    call(witness(ty, wt, RAW_HASH, "_rawHashValue(seed:)"), p, 0, &[seed, ty, wt]).ints[0]
}
/// The `Equatable` table a `Hashable` one refines.
pub fn equatable_of_hashable(wt: u64) -> u64 {
    rd64(wt + 8 * HASHABLE_EQUATABLE)
}

fn equatable(ty: u64) -> u64 {
    conforms(ty, known_protocol("SQ"))
}
fn hashable(ty: u64) -> u64 {
    conforms(ty, known_protocol("SH"))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Container {
    Optional,
    Array,
    Dictionary,
    Set,
    Range,
    Result,
}

/// `(mangled bound type, descriptor, kind, conditions in the Equatable and Hashable symbols)`.
fn containers() -> &'static [(&'static str, u64, Container, [&'static str; 2]); 7] {
    static C: OnceLock<[(&'static str, u64, Container, [&'static str; 2]); 7]> = OnceLock::new();
    C.get_or_init(|| {
        let st = crate::stdlib::stdlib_types();
        let [range, closed_range] = crate::ranges::descriptors();
        [
            ("xSg", st.t_optional.desc as u64, Container::Optional, ["SQRzl", "SHRzl"]),
            ("SayxG", st.t_array.desc as u64, Container::Array, ["SQRzl", "SHRzl"]),
            ("SDyxq_G", st.t_dict.desc as u64, Container::Dictionary, ["SQR_rl", "SHR_rl"]),
            ("ShyxG", st.t_set.desc as u64, Container::Set, ["", ""]),
            ("SnyxG", range, Container::Range, ["", "SHRzrl"]),
            ("SNyxG", closed_range, Container::Range, ["", "SHRzrl"]),
            ("s6ResultOyxq_G", crate::stdlib::result_descriptor() as u64, Container::Result, ["SQRzSQR_rl", "SHRzSHR_rl"]),
        ]
    })
}
fn container_of(ty: u64) -> Container {
    if kind(ty) == crate::metadata::KIND_OPTIONAL {
        return Container::Optional;
    }
    let d = descriptor_of(ty);
    match containers().iter().find(|c| c.1 == d) {
        Some(c) => c.2,
        None => fatal(&format!("{} is not a container this witness is for", type_name(ty))),
    }
}

// --- Comparing ---

/// Whether two runs of `count` elements are equal.
fn elements_equal(t: u64, wt: u64, a: u64, b: u64, count: u64) -> bool {
    let stride = stride_of(t) as u64;
    a == b || (0..count).all(|i| equal(t, wt, a + i * stride, b + i * stride))
}
fn arrays_equal(t: u64, wt: u64, a: u64, b: u64) -> bool {
    let count = rd64(a + 16);
    a == b || count == rd64(b + 16) && elements_equal(t, wt, a + ELEMENTS, b + ELEMENTS, count)
}
/// Whether every key of one table is in the other with an equal value (sets have none).
fn tables_equal([key, value]: [u64; 2], hashable: u64, value_equatable: u64, a: u64, b: u64) -> bool {
    if a == b {
        return true;
    }
    let (a, b) = (Table::at(a, key, value, hashable), Table::at(b, key, value, hashable));
    a.count() == b.count()
        && a.occupied().into_iter().all(|i| {
            b.find(a.key_at(i)).is_some_and(|j| value == 0 || equal(value, value_equatable, a.value_at(i), b.value_at(j)))
        })
}
/// Runs `use_` on the payload of a copy of the enum value at `p`: projecting a payload
/// overwrites the case.
fn with_payload<R>(ty: u64, p: u64, payload: u64, use_: impl FnOnce(u64) -> R) -> R {
    let copy = alloc(size_of(ty).max(1), align_mask_of(ty));
    init_copy(ty, copy, p);
    enum_project(ty, copy);
    let r = use_(copy);
    destroy(payload, copy);
    dealloc(copy);
    r
}
/// Whether two `Result`s of type `ty` are equal, by the tables of what they hold.
fn results_equal(ty: u64, tables: [u64; 2], a: u64, b: u64) -> bool {
    let case = enum_case(ty, a);
    if case != enum_case(ty, b) {
        return false;
    }
    let payload = generic_arg(ty, case as usize);
    let wt = tables[case as usize];
    with_payload(ty, a, payload, |x| with_payload(ty, b, payload, |y| equal(payload, wt, x, y)))
}

fn values_equal(ty: u64, a: u64, b: u64) -> bool {
    let t = generic_arg(ty, 0);
    match container_of(ty) {
        Container::Optional => match (is_nil(t, a), is_nil(t, b)) {
            (false, false) => equal(t, equatable(t), a, b),
            (x, y) => x == y,
        },
        Container::Array => arrays_equal(t, equatable(t), rd64(a), rd64(b)),
        Container::Dictionary => {
            let v = generic_arg(ty, 1);
            tables_equal([t, v], hashable(t), equatable(v), rd64(a), rd64(b))
        }
        Container::Set => tables_equal([t, 0], hashable(t), 0, rd64(a), rd64(b)),
        Container::Range => elements_equal(t, equatable(t), a, b, 2),
        Container::Result => results_equal(ty, [equatable(t), equatable(generic_arg(ty, 1))], a, b),
    }
}

// --- Hashing ---

fn hash_optional(t: u64, wt: u64, p: u64, hasher: u64) {
    let some = !is_nil(t, p);
    SwiftHasher::at(hasher).u8(some as u8);
    if some {
        hash_into(t, wt, p, hasher);
    }
}
fn hash_array(t: u64, wt: u64, array: u64, hasher: u64) {
    let count = rd64(array + 16);
    SwiftHasher::at(hasher).u64(count);
    for i in 0..count {
        hash_into(t, wt, array + ELEMENTS + i * stride_of(t) as u64, hasher);
    }
}
/// The order of a table's buckets says nothing about its value, so elements are hashed apart
/// and their hashes combined with exclusive or.
fn hash_dictionary([key, value]: [u64; 2], [key_wt, value_wt]: [u64; 2], storage: u64, hasher: u64) {
    let table = Table::at(storage, key, value, key_wt);
    let mut all = 0;
    for b in table.occupied() {
        let mut one = *SwiftHasher::at(hasher);
        let h = &raw mut one as u64;
        hash_into(key, key_wt, table.key_at(b), h);
        hash_into(value, value_wt, table.value_at(b), h);
        all ^= SwiftHasher::at(h).finish();
    }
    SwiftHasher::at(hasher).u64(all);
}
fn hash_set(t: u64, wt: u64, storage: u64, hasher: u64) {
    let table = Table::at(storage, t, 0, wt);
    let all = table.occupied().into_iter().fold(0, |all, b| all ^ raw_hash(t, wt, table.key_at(b), 0));
    SwiftHasher::at(hasher).u64(all);
}

fn hash_value(ty: u64, p: u64, hasher: u64) {
    let t = generic_arg(ty, 0);
    match container_of(ty) {
        Container::Optional => hash_optional(t, hashable(t), p, hasher),
        Container::Array => hash_array(t, hashable(t), rd64(p), hasher),
        Container::Dictionary => {
            let v = generic_arg(ty, 1);
            hash_dictionary([t, v], [hashable(t), hashable(v)], rd64(p), hasher);
        }
        Container::Set => hash_set(t, hashable(t), rd64(p), hasher),
        Container::Range => {
            hash_into(t, hashable(t), p, hasher);
            hash_into(t, hashable(t), p + stride_of(t) as u64, hasher);
        }
        Container::Result => {
            let case = enum_case(ty, p);
            SwiftHasher::at(hasher).u64(case as u64);
            let payload = generic_arg(ty, case as usize);
            with_payload(ty, p, payload, |q| hash_into(payload, hashable(payload), q, hasher));
        }
    }
}
fn seeded(ty: u64, p: u64, seed: u64) -> u64 {
    let mut h = SwiftHasher::new(seed);
    let at = &raw mut h as u64;
    hash_value(ty, p, at);
    SwiftHasher::at(at).finish()
}

// --- Witnesses ---

// ==: arg0/1 = &lhs, &rhs, arg2 = Self
extern "C" fn body_eq(f: &mut SwiftFrame) {
    f.ret1(values_equal(f.arg(2), f.arg(0), f.arg(1)) as u64);
}
crate::swift_entry!(obuntu_aot_container_eq, body_eq);
// hash(into:): self = &value, arg0 = &hasher, arg1 = Self
extern "C" fn body_hash_into(f: &mut SwiftFrame) {
    hash_value(f.arg(1), f.self_, f.arg(0));
}
crate::swift_entry!(obuntu_aot_container_hash_into, body_hash_into);
// hashValue: self = &value, arg0 = Self
extern "C" fn body_hash_value(f: &mut SwiftFrame) {
    f.ret1(seeded(f.arg(0), f.self_, 0));
}
crate::swift_entry!(obuntu_aot_container_hash_value, body_hash_value);
// _rawHashValue(seed:): self = &value, arg0 = seed, arg1 = Self
extern "C" fn body_raw_hash(f: &mut SwiftFrame) {
    f.ret1(seeded(f.arg(1), f.self_, f.arg(0)));
}
crate::swift_entry!(obuntu_aot_container_raw_hash, body_raw_hash);

// --- The functions compiled code calls with the contents' tables ---

// Array.== and ContiguousArray.==: arg0/1 = the arrays, arg2 = Element, arg3 = its table
extern "C" fn body_array_eq(f: &mut SwiftFrame) {
    f.ret1(arrays_equal(f.arg(2), f.arg(3), f.arg(0), f.arg(1)) as u64);
}
crate::swift_entry!(obuntu_aot_array_eq, body_array_eq);
// Array.hash(into:): arg0 = &hasher, arg1 = the array, arg2 = Element, arg3 = its table
extern "C" fn body_array_hash_into(f: &mut SwiftFrame) {
    hash_array(f.arg(2), f.arg(3), f.arg(1), f.arg(0));
}
crate::swift_entry!(obuntu_aot_array_hash_into, body_array_hash_into);
// ArraySlice.==: each slice is (owner, base of index 0, start, end << 1 | native)
extern "C" fn body_slice_eq(f: &mut SwiftFrame) {
    let (t, wt) = (f.arg(8), f.arg(9));
    let slice = |i: usize| (f.arg(i + 1) + f.arg(i + 2) * stride_of(t) as u64, (f.arg(i + 3) >> 1) - f.arg(i + 2));
    let ((a, m), (b, n)) = (slice(0), slice(4));
    f.ret1((m == n && elements_equal(t, wt, a, b, n)) as u64);
}
crate::swift_entry!(obuntu_aot_slice_eq, body_slice_eq);
// Dictionary.==: arg0/1 = the dictionaries, Key, Value, Key: Hashable, Value: Equatable
extern "C" fn body_dictionary_eq(f: &mut SwiftFrame) {
    f.ret1(tables_equal([f.arg(2), f.arg(3)], f.arg(4), f.arg(5), f.arg(0), f.arg(1)) as u64);
}
crate::swift_entry!(obuntu_aot_dictionary_eq, body_dictionary_eq);
// Dictionary.hash(into:): arg0 = &hasher, arg1 = the dictionary, Key, Value and their tables
extern "C" fn body_dictionary_hash_into(f: &mut SwiftFrame) {
    hash_dictionary([f.arg(2), f.arg(3)], [f.arg(4), f.arg(5)], f.arg(1), f.arg(0));
}
crate::swift_entry!(obuntu_aot_dictionary_hash_into, body_dictionary_hash_into);
// Set.==: arg0/1 = the sets, arg2 = Element, arg3 = its table
extern "C" fn body_set_eq(f: &mut SwiftFrame) {
    f.ret1(tables_equal([f.arg(2), 0], f.arg(3), 0, f.arg(0), f.arg(1)) as u64);
}
crate::swift_entry!(obuntu_aot_set_eq, body_set_eq);
// Set.hash(into:): arg0 = &hasher, arg1 = the set, arg2 = Element, arg3 = its table
extern "C" fn body_set_hash_into(f: &mut SwiftFrame) {
    hash_set(f.arg(2), f.arg(3), f.arg(1), f.arg(0));
}
crate::swift_entry!(obuntu_aot_set_hash_into, body_set_hash_into);
// Optional.hash(into:): self = &value, arg0 = &hasher, arg1 = Self, arg2 = Wrapped's table
extern "C" fn body_optional_hash_into(f: &mut SwiftFrame) {
    hash_optional(generic_arg(f.arg(1), 0), f.arg(2), f.self_, f.arg(0));
}
crate::swift_entry!(obuntu_aot_optional_hash_into, body_optional_hash_into);
// Result.==: arg0/1 = &lhs, &rhs, Success, Failure, their Equatable tables, Failure: Error
extern "C" fn body_result_eq(f: &mut SwiftFrame) {
    let ty = result_of(f.arg(2), f.arg(3));
    f.ret1(results_equal(ty, [f.arg(4), f.arg(5)], f.arg(0), f.arg(1)) as u64);
}
crate::swift_entry!(obuntu_aot_result_eq, body_result_eq);
// == of two pairs: arg0/1 = &lhs.0, &lhs.1, arg2/3 = &rhs.0, &rhs.1, then A, B and their tables
extern "C" fn body_pair_eq(f: &mut SwiftFrame) {
    let same = equal(f.arg(4), f.arg(6), f.arg(0), f.arg(2)) && equal(f.arg(5), f.arg(7), f.arg(1), f.arg(3));
    f.ret1(same as u64);
}
crate::swift_entry!(obuntu_aot_pair_eq, body_pair_eq);

// --- RawRepresentable ---

fn raw_value_type(ty: u64, representable: u64) -> u64 {
    let requirement = crate::stdlib_collections::requirement("_$s8RawValueSYTl");
    crate::metadata::swift_getAssociatedTypeWitness(0, representable as _, ty as _, (requirement - 8) as _, requirement as _).value as u64
}
/// Runs `use_` on the raw value (and its type) of the value at `p` of type `ty`.
fn with_raw_value<R>(ty: u64, representable: u64, p: u64, use_: impl FnOnce(u64, u64) -> R) -> R {
    let raw = raw_value_type(ty, representable);
    let out = alloc(size_of(raw).max(1), align_mask_of(raw));
    call(witness(ty, representable, RAW_VALUE_GETTER, "rawValue"), p, out, &[ty, representable]);
    let r = use_(raw, out);
    destroy(raw, out);
    dealloc(out);
    r
}
// == of two values with equatable raw values: arg0/1 = &lhs, &rhs, arg2 = T,
// arg3 = T: RawRepresentable, arg4 = T.RawValue: Equatable
extern "C" fn body_raw_eq(f: &mut SwiftFrame) {
    let (ty, representable, wt) = (f.arg(2), f.arg(3), f.arg(4));
    let same = with_raw_value(ty, representable, f.arg(0), |raw, a| {
        with_raw_value(ty, representable, f.arg(1), |_, b| equal(raw, wt, a, b))
    });
    f.ret1(same as u64);
}
crate::swift_entry!(obuntu_aot_raw_eq, body_raw_eq);
// RawRepresentable.hash(into:): self = &value, arg0 = &hasher, arg1 = Self, then the tables
// of Self: Hashable, Self: RawRepresentable and RawValue: Hashable
extern "C" fn body_raw_hash_into(f: &mut SwiftFrame) {
    with_raw_value(f.arg(1), f.arg(3), f.self_, |raw, v| hash_into(raw, f.arg(4), v, f.arg(0)));
}
crate::swift_entry!(obuntu_aot_raw_hash_into, body_raw_hash_into);
/// The hash with `seed` of a raw value: `Self` and the same tables from argument `at`.
fn raw_value_hash(f: &mut SwiftFrame, at: usize, seed: u64) {
    let mut h = SwiftHasher::new(seed);
    let hasher = &raw mut h as u64;
    with_raw_value(f.arg(at), f.arg(at + 2), f.self_, |raw, v| hash_into(raw, f.arg(at + 3), v, hasher));
    f.ret1(SwiftHasher::at(hasher).finish());
}
// RawRepresentable.hashValue: self = &value
extern "C" fn body_raw_hash_value(f: &mut SwiftFrame) {
    raw_value_hash(f, 0, 0);
}
crate::swift_entry!(obuntu_aot_raw_hash_value, body_raw_hash_value);
// RawRepresentable._rawHashValue(seed:): self = &value, arg0 = seed
extern "C" fn body_raw_raw_hash(f: &mut SwiftFrame) {
    raw_value_hash(f, 1, f.arg(0));
}
crate::swift_entry!(obuntu_aot_raw_raw_hash, body_raw_raw_hash);

// --- Conformances ---

fn equatable_witnesses(_: u64) -> Vec<(usize, u64)> {
    vec![(EQUALS as usize, crate::swift_entry_addr!(obuntu_aot_container_eq) as u64)]
}
fn hashable_witnesses(ty: u64) -> Vec<(usize, u64)> {
    vec![
        (HASHABLE_EQUATABLE as usize, equatable(ty)),
        (HASH_VALUE as usize, crate::swift_entry_addr!(obuntu_aot_container_hash_value) as u64),
        (HASH_INTO as usize, crate::swift_entry_addr!(obuntu_aot_container_hash_into) as u64),
        (RAW_HASH as usize, crate::swift_entry_addr!(obuntu_aot_container_raw_hash) as u64),
    ]
}
fn contents_have(ty: u64, table: fn(u64) -> u64) -> bool {
    match container_of(ty) {
        // Elements and keys are always Hashable, bounds always Comparable.
        Container::Set => true,
        Container::Dictionary => table(generic_arg(ty, 1)) != 0,
        Container::Result => table(generic_arg(ty, 0)) != 0 && table(generic_arg(ty, 1)) != 0,
        _ => table(generic_arg(ty, 0)) != 0,
    }
}
fn is_equatable(ty: u64) -> bool {
    contents_have(ty, equatable)
}
fn is_hashable(ty: u64) -> bool {
    contents_have(ty, hashable)
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    use crate::swift_entry_addr as addr;
    static C: OnceLock<Vec<(&'static str, usize)>> = OnceLock::new();
    let conformances = C.get_or_init(|| {
        let mut out = Vec::new();
        for &(bound, descriptor, _, [eq_condition, hash_condition]) in containers() {
            let eq = conformance::define(descriptor, known_protocol("SQ"), Some(is_equatable), equatable_witnesses);
            let hash = conformance::define(descriptor, known_protocol("SH"), Some(is_hashable), hashable_witnesses);
            for (name, d) in [(format!("_$s{bound}SQs{eq_condition}Mc"), eq), (format!("_$s{bound}SHs{hash_condition}Mc"), hash)] {
                out.push((&*Box::leak(name.into_boxed_str()), d as usize));
            }
        }
        out
    });
    syms.extend(conformances.iter().copied());
    syms.extend([
        ("_$sSasSQRzlE2eeoiySbSayxG_ABtFZ", addr!(obuntu_aot_array_eq)),
        ("_$ss15ContiguousArrayVsSQRzlE2eeoiySbAByxG_ADtFZ", addr!(obuntu_aot_array_eq)),
        ("_$ss10ArraySliceVsSQRzlE2eeoiySbAByxG_ADtFZ", addr!(obuntu_aot_slice_eq)),
        ("_$sSasSHRzlE4hash4intoys6HasherVz_tF", addr!(obuntu_aot_array_hash_into)),
        ("_$sSDsSQR_rlE2eeoiySbSDyxq_G_ABtFZ", addr!(obuntu_aot_dictionary_eq)),
        ("_$sSDsSHR_rlE4hash4intoys6HasherVz_tF", addr!(obuntu_aot_dictionary_hash_into)),
        ("_$sSh2eeoiySbShyxG_ABtFZ", addr!(obuntu_aot_set_eq)),
        ("_$sSh4hash4intoys6HasherVz_tF", addr!(obuntu_aot_set_hash_into)),
        ("_$sSqsSHRzlE4hash4intoys6HasherVz_tF", addr!(obuntu_aot_optional_hash_into)),
        ("_$ss6ResultOsSQRzSQR_rlE2eeoiySbAByxq_G_ADtFZ", addr!(obuntu_aot_result_eq)),
        ("_$ss2eeoiySbx_q_t_x_q_ttSQRzSQR_r0_lF", addr!(obuntu_aot_pair_eq)),
        ("_$ss2eeoiySbx_xtSYRzSQ8RawValueRpzlF", addr!(obuntu_aot_raw_eq)),
        ("_$sSYsSHRzSH8RawValueSYRpzrlE4hash4intoys6HasherVz_tF", addr!(obuntu_aot_raw_hash_into)),
        ("_$sSYsSHRzSH8RawValueSYRpzrlE04hashB0Sivg", addr!(obuntu_aot_raw_hash_value)),
        ("_$sSYsSHRzSH8RawValueSYRpzrlE08_rawHashB04seedS2i_tF", addr!(obuntu_aot_raw_raw_hash)),
    ]);
}
