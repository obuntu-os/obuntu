//! Equality, order and hashing through the exported symbols and witness tables, under both
//! the Intel and the Apple silicon calling convention.

use crate::any_hashable::any_hashable_type;
use crate::combine::tests::{sym, symbols, Arch, BOTH};
use crate::container_eq::{equal, raw_hash};
use crate::hasher::{hash_u64, SwiftHasher};
use crate::rt::*;
use crate::stdlib::{self, SwiftString};
use crate::{cast, hash_table, ranges};
use std::ffi::c_void;

fn eq_table(ty: u64) -> u64 {
    conforms(ty, known_protocol("SQ"))
}
fn hash_table_of(ty: u64) -> u64 {
    conforms(ty, known_protocol("SH"))
}
fn eq<T>(ty: u64, a: &T, b: &T) -> bool {
    equal(ty, eq_table(ty), a as *const T as u64, b as *const T as u64)
}
fn hash<T>(ty: u64, a: &T) -> u64 {
    raw_hash(ty, hash_table_of(ty), a as *const T as u64, 7)
}
fn at<T>(v: &T) -> u64 {
    v as *const T as u64
}
fn int() -> u64 {
    symbols();
    known_type("Si")
}
fn string_type() -> u64 {
    symbols();
    known_type("SS")
}
fn string(s: &str) -> [u64; 2] {
    let s = SwiftString::from_bytes(s.as_bytes());
    [s.count_and_flags, s.object]
}
fn dictionary_of(k: u64, v: u64) -> u64 {
    stdlib::ma_dict(0, k as _, v as _, hash_table_of(k) as usize).value as u64
}
fn set_of(t: u64) -> u64 {
    stdlib::ma_set(0, t as _, hash_table_of(t) as usize).value as u64
}
/// An array of values given as words.
fn array(t: u64, words: &[u64]) -> u64 {
    let n = words.len() * 8 / stride_of(t);
    let new = stdlib::swift_allocate_uninitialized_array(n, t as *const c_void);
    for (i, &w) in words.iter().enumerate() {
        wr64(new.elem_ptr as u64 + 8 * i as u64, w);
    }
    new.array_storage as u64
}
/// `["key": value, …]` through the literal initialiser.
fn dictionary(arch: Arch, pairs: &[(&str, u64)]) -> u64 {
    let words: Vec<u64> = pairs.iter().flat_map(|&(k, v)| [string(k)[0], string(k)[1], v]).collect();
    let literal = array(tuple(&[string_type(), int()]), &words);
    let s = string_type();
    arch.call("_$sSD17dictionaryLiteralSDyxq_Gx_q_td_tcfC", 0, 0, &[literal, s, int(), hash_table_of(s)]).ints[0]
}

#[test]
fn numbers_compare_as_their_type() {
    symbols();
    for (name, less, more) in [
        ("Si", (-1i64) as u64, 1),
        ("Su", 1, (-1i64) as u64),
        ("s4Int8V", 0x80, 0x7f),
        ("s5UInt8V", 0x7f, 0x80),
        ("s5Int32V", 0xffff_ffff, 0),
        ("s6UInt16V", 3, 0xffff),
        ("Sd", (-2.5f64).to_bits(), 1.0f64.to_bits()),
        ("Sf", (-2.5f32).to_bits() as u64, 1.0f32.to_bits() as u64),
        ("s7Float16V", 0xc100, 0x3c00),
        ("s7UnicodeO6ScalarV", 'a' as u64, 'é' as u64),
    ] {
        let ty = known_type(name);
        let wt = conforms(ty, known_protocol("SL"));
        for arch in BOTH {
            let is = |op: &str, a: &u64, b: &u64| arch.call(op, ty, 0, &[at(a), at(b), ty, wt]).ints[0] & 1 != 0;
            assert!(is("_$sSL1loiySbx_xtFZTj", &less, &more), "{name} {arch:?}");
            assert!(!is("_$sSL1loiySbx_xtFZTj", &more, &less));
            assert!(is("_$sSL2leoiySbx_xtFZTj", &less, &less) && is("_$sSL2geoiySbx_xtFZTj", &more, &less));
            assert!(is("_$sSL1goiySbx_xtFZTj", &more, &less) && !is("_$sSL1goiySbx_xtFZTj", &less, &less));
        }
        assert!(eq(ty, &less, &less) && !eq(ty, &less, &more), "{name}");
        assert_eq!(hash(ty, &less), hash(ty, &less));
        assert_ne!(hash(ty, &less), hash(ty, &more));
    }
    let double = known_type("Sd");
    let (zero, minus_zero, nan) = (0.0f64, -0.0f64, f64::NAN);
    assert!(eq(double, &zero, &minus_zero) && !eq(double, &nan, &nan));
    assert_eq!(hash(double, &zero), hash(double, &minus_zero), "equal values hash alike");
}

#[test]
fn small_integers_ignore_what_is_next_to_them() {
    symbols();
    let (a, b) = ([5u8, 1, 1, 1, 1, 1, 1, 1], [5u8, 2, 2, 2, 2, 2, 2, 2]);
    for name in ["s5UInt8V", "s4Int8V"] {
        let ty = known_type(name);
        assert!(eq(ty, &a, &b));
        assert_eq!(hash(ty, &a), hash(ty, &b));
    }
}

#[test]
fn strings_hash_by_contents_wherever_they_are_stored() {
    let ty = string_type();
    let text = "a string too long to be stored inline in its two words";
    let (a, b, c) = (string(text), string(text), string("another one"));
    assert_ne!(a[1], b[1], "two buffers");
    assert!(eq(ty, &a, &b) && !eq(ty, &a, &c));
    assert_eq!(hash(ty, &a), hash(ty, &b));
    for arch in BOTH {
        // hashValue, and what inlined code does: Hasher(_seed: 0), hash(into:), _finalize()
        let direct = arch.call("_$sSS9hashValueSivg", 0, 0, &a).ints[0];
        let mut h = SwiftHasher::new(1);
        let hasher = &raw mut h as u64;
        arch.call("_$ss6HasherV5_seedABSi_tcfC", 0, hasher, &[0]);
        arch.call("_$sSS4hash4intoys6HasherVz_tF", 0, 0, &[hasher, b[0], b[1]]);
        assert_eq!(arch.call("_$ss6HasherV9_finalizeSiyF", hasher, 0, &[]).ints[0], direct, "{arch:?}");
        let word = arch.call("_$ss6HasherV5_hash4seed_S2i_s6UInt64VtFZ", 0, 0, &[7, 42]).ints[0];
        assert_eq!((word, word), (hash_u64(7, 42), hash(int(), &42u64)), "one-shot and streamed");
    }
}

#[test]
fn optionals_compare_and_hash_by_their_contents() {
    let opt = optional_of(int());
    let some = |v: u64| [v, 0u64];
    let none = |junk: u64| [junk, 1u64];
    assert!(eq(opt, &some(5), &some(5)) && !eq(opt, &some(5), &some(6)));
    assert!(!eq(opt, &some(5), &none(5)) && !eq(opt, &none(5), &some(5)) && eq(opt, &none(1), &none(2)));
    assert_eq!(hash(opt, &some(5)), hash(opt, &some(5)));
    assert_ne!(hash(opt, &some(5)), hash(opt, &some(6)));
    assert_ne!(hash(opt, &some(0)), hash(opt, &none(0)));
    for arch in BOTH {
        let (mut a, mut b) = (SwiftHasher::new(3), SwiftHasher::new(3));
        let wrapped = hash_table_of(int());
        arch.call("_$sSqsSHRzlE4hash4intoys6HasherVz_tF", at(&some(9)), 0, &[&raw mut a as u64, opt, wrapped]);
        b.u8(1);
        b.u64(9);
        assert_eq!(a.finish(), b.finish(), "{arch:?}");
    }
}

#[test]
fn a_container_conforms_only_when_its_contents_do() {
    let any = known_type("yp");
    assert_eq!(eq_table(any), 0);
    for ty in [optional_of(any), array_of(any), dictionary_of(int(), any), result_of(int(), any)] {
        assert_eq!((eq_table(ty), hash_table_of(ty)), (0, 0), "{}", type_name(ty));
    }
    let nested = array_of(optional_of(dictionary_of(string_type(), set_of(int()))));
    assert_ne!(eq_table(nested), 0);
    assert_ne!(hash_table_of(nested), 0);
    // The descriptors apps import build the same tables.
    for (name, ty) in [("_$sxSgSQsSQRzlMc", optional_of(int())), ("_$sSayxGSHsSHRzlMc", array_of(int())), ("_$sShyxGSHsMc", set_of(int()))] {
        let table = crate::metadata::swift_getWitnessTable(sym(name) as _, ty as _, std::ptr::null()) as u64;
        assert_eq!(table, if name.contains("SQs") { eq_table(ty) } else { hash_table_of(ty) }, "{name}");
    }
}

#[test]
fn arrays_compare_element_by_element() {
    let strings = array_of(string_type());
    let make = |v: &[&str]| [array(string_type(), &v.iter().flat_map(|s| string(s)).collect::<Vec<_>>())];
    let (a, b, c, d) = (make(&["one", "two"]), make(&["one", "two"]), make(&["one", "three"]), make(&["one"]));
    assert!(eq(strings, &a, &b) && !eq(strings, &a, &c) && !eq(strings, &a, &d));
    assert_eq!(hash(strings, &a), hash(strings, &b));
    assert_ne!(hash(strings, &a), hash(strings, &c));
    for arch in BOTH {
        let args = |x: u64, y: u64| [x, y, string_type(), eq_table(string_type())];
        let same = |x, y| arch.call("_$sSasSQRzlE2eeoiySbSayxG_ABtFZ", 0, 0, &args(x, y)).ints[0] & 1 != 0;
        assert!(same(a[0], b[0]) && !same(a[0], c[0]), "{arch:?}");
        // [_, 1, 2] and [1, 2, _] as slices
        let (x, y) = (array(int(), &[0, 1, 2]), array(int(), &[1, 2, 9]));
        let slice = |s: u64, from: u64, to: u64| [s, s + 32, from, to << 1 | 1];
        let tail = [int(), eq_table(int())];
        let same = |l: [u64; 4], r: [u64; 4]| {
            arch.call("_$ss10ArraySliceVsSQRzlE2eeoiySbAByxG_ADtFZ", 0, 0, &[&l[..], &r[..], &tail[..]].concat()).ints[0] & 1 != 0
        };
        assert!(same(slice(x, 1, 3), slice(y, 0, 2)) && !same(slice(x, 1, 3), slice(y, 0, 3)), "{arch:?}");
    }
}

#[test]
fn dictionaries_and_sets_are_equal_in_any_order() {
    let ty = dictionary_of(string_type(), int());
    for arch in BOTH {
        let names: Vec<String> = (0..40).map(|i| format!("a key that is long enough: {i}")).collect();
        let forward: Vec<(&str, u64)> = names.iter().enumerate().map(|(i, n)| (n.as_str(), i as u64)).collect();
        let backward: Vec<_> = forward.iter().rev().copied().collect();
        let mut changed = forward.clone();
        changed[17].1 = 99;
        let [a, b, c] = [&forward, &backward, &changed].map(|p| [dictionary(arch, p)]);
        assert!(eq(ty, &a, &b) && !eq(ty, &a, &c), "{arch:?}");
        assert_eq!(hash(ty, &a), hash(ty, &b));
        assert_ne!(hash(ty, &a), hash(ty, &c));
        let s = string_type();
        let args = [a[0], b[0], s, int(), hash_table_of(s), eq_table(int())];
        assert_eq!(arch.call("_$sSDsSQR_rlE2eeoiySbSDyxq_G_ABtFZ", 0, 0, &args).ints[0] & 1, 1);
        // Every key can be found again.
        let table = hash_table::Table::at(a[0], s, int(), hash_table_of(s));
        for &(k, v) in &forward {
            assert_eq!(table.find(at(&string(k))).map(|b| rd64(table.value_at(b))), Some(v));
        }
        assert!(table.find(at(&string("not there"))).is_none());
        a.iter().chain(&b).chain(&c).for_each(|&d| release(d));
    }
    let ints = set_of(int());
    let set = |v: &[u64]| {
        let s = [stdlib::empty_set_singleton_ptr() as u64];
        for i in v {
            hash_table::insert_into_set(at(&s), int(), at(i));
        }
        s
    };
    let (a, b, c) = (set(&[1, 2, 3, 2]), set(&[3, 1, 2]), set(&[1, 2, 4]));
    assert!(eq(ints, &a, &b) && !eq(ints, &a, &c));
    assert_eq!(hash(ints, &a), hash(ints, &b));
}

/// Code compiled into apps looks for a set's occupancy bitmap at 0x38, 8 bytes before a
/// dictionary's. A set that grows past one bitmap word must keep every element there.
#[test]
fn a_growing_set_marks_its_buckets_where_apps_look() {
    let empty = hash_table::Table::new(int(), 0, hash_table_of(int()), 0);
    let set = empty.storage;
    for i in 0u64..200 {
        assert!(hash_table::insert_into_set(at(&set), int(), at(&i)));
        assert!(!hash_table::insert_into_set(at(&set), int(), at(&i)), "{i} is there already");
    }
    let set = rd64(at(&set)); // it moved as it grew
    let buckets = 1u64 << rd8(set + 0x20);
    let marked: u32 = (0..buckets.div_ceil(64)).map(|w| rd64(set + 0x38 + 8 * w).count_ones()).sum();
    assert_eq!(marked, 200);
    let mut all: Vec<u64> = hash_table::set_elements(at(&set), int()).into_iter().map(rd64).collect();
    all.sort_unstable();
    assert_eq!(all, (0..200).collect::<Vec<u64>>());
}

#[test]
fn ranges_have_the_layout_and_equality_of_their_bounds() {
    let (words, bytes) = (ranges::range_of(int()), ranges::range_of(known_type("s5UInt8V")));
    assert_eq!((size_of(words), size_of(bytes), size_of(ranges::range_of(string_type()))), (16, 2, 32));
    assert!(eq(words, &[1u64, 4], &[1u64, 4]) && !eq(words, &[1u64, 4], &[1u64, 5]));
    assert_eq!(hash(words, &[1u64, 4]), hash(words, &[1u64, 4]));
    assert!(eq(bytes, &[1u8, 4, 0], &[1u8, 4, 9]) && !eq(bytes, &[1u8, 4], &[2u8, 4]));
}

#[test]
fn results_and_pairs_compare_with_the_tables_passed() {
    let (s, i) = (string_type(), int());
    let ty = result_of(i, s);
    let make = |case: u32, words: [u64; 2]| {
        let p = alloc(size_of(ty).max(24), 15);
        wr64(p, words[0]);
        wr64(p + 8, words[1]);
        enum_inject(ty, p, case);
        p
    };
    let (ok, ok2, other, failed) = (make(0, [5, 0]), make(0, [5, 0]), make(0, [6, 0]), make(1, string("no")));
    for arch in BOTH {
        let same = |a, b| arch.call("_$ss6ResultOsSQRzSQR_rlE2eeoiySbAByxq_G_ADtFZ", 0, 0, &[a, b, i, s, eq_table(i), eq_table(s), 0]).ints[0] & 1;
        assert_eq!([same(ok, ok2), same(ok, other), same(ok, failed), same(failed, failed)], [1, 0, 0, 1], "{arch:?}");
        let pair = |a: &(u64, [u64; 2]), b: &(u64, [u64; 2])| {
            let args = [at(&a.0), at(&a.1), at(&b.0), at(&b.1), i, s, eq_table(i), eq_table(s)];
            arch.call("_$ss2eeoiySbx_q_t_x_q_ttSQRzSQR_r0_lF", 0, 0, &args).ints[0] & 1
        };
        assert_eq!(pair(&(1, string("x")), &(1, string("x"))), 1);
        assert_eq!(pair(&(1, string("x")), &(1, string("y"))), 0);
    }
    assert!(equal(ty, eq_table(ty), ok, ok2) && !equal(ty, eq_table(ty), ok, failed));
    assert_ne!(raw_hash(ty, hash_table_of(ty), ok, 0), raw_hash(ty, hash_table_of(ty), failed, 0));
}

/// An `AnyHashable` of the value in `v`.
fn any_hashable<T>(arch: Arch, ty: u64, v: &T) -> [u64; 5] {
    let mut out = [0u64; 5];
    arch.call("_$ss11AnyHashableVyABxcSHRzlufC", 0, out.as_mut_ptr() as u64, &[at(v), ty, hash_table_of(ty)]);
    out
}

#[test]
fn any_hashable_compares_what_values_mean() {
    let (i, s) = (int(), string_type());
    let ty = any_hashable_type();
    assert_eq!((size_of(ty), stride_of(ty)), (40, 40));
    let objects = obuntu_abi_foundation::values::nsnumber_int(3) as u64;
    let text = obuntu_abi_foundation::strings::nsstring_from_str("three") as u64;
    let object_type = |o: u64| crate::concurrency::swift_getObjectType(o as _) as u64;
    for arch in BOTH {
        let three = any_hashable(arch, i, &3u64);
        let same_number = [
            any_hashable(arch, known_type("s5UInt8V"), &3u8),
            any_hashable(arch, known_type("Sd"), &3.0f64),
            any_hashable(arch, object_type(objects), &[retain(objects)]),
        ];
        for other in &same_number {
            assert!(eq(ty, &three, other), "{arch:?}");
            assert_eq!(hash(ty, &three), hash(ty, other));
        }
        assert!(!eq(ty, &three, &any_hashable(arch, i, &4u64)));
        assert!(!eq(ty, &three, &any_hashable(arch, known_type("Sd"), &3.5f64)));
        assert!(!eq(ty, &any_hashable(arch, known_type("Sb"), &1u8), &any_hashable(arch, i, &1u64)));
        let (a, b) = (any_hashable(arch, s, &string("three")), any_hashable(arch, object_type(text), &[retain(text)]));
        assert!(eq(ty, &a, &b) && !eq(ty, &a, &three));
        assert_eq!(hash(ty, &a), hash(ty, &b));
        // Values too big for the container are boxed.
        let range = ranges::range_of(s);
        let words = |x: &str| [string(x), string("z")].concat();
        let big = |x: &str| {
            let w = words(x);
            let mut out = [0u64; 5];
            arch.call("_$ss11AnyHashableVyABxcSHRzlufC", 0, out.as_mut_ptr() as u64, &[w.as_ptr() as u64, range, hash_table_of(range)]);
            out
        };
        let (x, y, z) = (big("a"), big("a"), big("b"));
        assert!(eq(ty, &x, &y) && !eq(ty, &x, &z));
        assert_eq!(hash(ty, &x), hash(ty, &y));
        let mut any = [0u64; 4];
        arch.call("_$ss11AnyHashableV4baseypvg", at(&x), any.as_mut_ptr() as u64, &[]);
        assert_eq!((any[0], any[3]), (x[0], range), "base shares the box");
        destroy(known_type("yp"), at(&any));
        destroy(ty, at(&x));
    }
}

#[test]
fn casts_go_through_any_hashable_and_bridging() {
    let (i, s) = (int(), string_type());
    let object = stdlib::stdlib_types().t_any_object_meta as u64;
    let cast = |from: u64, src: u64, to: u64, out: u64| cast::swift_dynamicCast(out as _, src as _, from as _, to as _, 0);
    let mut boxed = [0u64; 5];
    assert!(cast(i, at(&12u64), any_hashable_type(), boxed.as_mut_ptr() as u64));
    let mut back = 0u64;
    assert!(cast(any_hashable_type(), at(&boxed), i, &raw mut back as u64));
    assert_eq!(back, 12);
    assert!(!cast(any_hashable_type(), at(&boxed), s, &raw mut back as u64));

    let text = [obuntu_abi_foundation::strings::nsstring_from_str("word") as u64];
    let mut out = [0u64; 2];
    assert!(cast(object, at(&text), s, out.as_mut_ptr() as u64));
    assert!(eq(s, &out, &string("word")));
    assert!(!cast(object, at(&text), i, out.as_mut_ptr() as u64));
    let number = [obuntu_abi_foundation::values::nsnumber_int(300) as u64];
    let mut n = 0u64;
    assert!(cast(object, at(&number), i, &raw mut n as u64) && n == 300);
    assert!(!cast(object, at(&number), known_type("s5UInt8V"), &raw mut n as u64), "300 does not fit");
    assert!(cast(object, at(&number), known_type("Sd"), &raw mut n as u64) && f64::from_bits(n) == 300.0);
}

#[test]
fn objective_c_collections_become_native_ones() {
    use obuntu_abi_foundation::collections::{nsarray_from_vec, nsdict_from_pairs};
    use obuntu_abi_foundation::strings::nsstring_from_str;
    use obuntu_abi_foundation::values::nsnumber_int;
    let (i, s) = (int(), string_type());
    let ns = |t: &str| nsstring_from_str(t);
    let dict = nsdict_from_pairs((0..20).map(|n| (ns(&format!("key {n}")), nsnumber_int(n))).collect()) as u64;
    for arch in BOTH {
        let h = hash_table_of(s);
        let native = arch
            .call("_$sSD10FoundationE36_unconditionallyBridgeFromObjectiveCySDyxq_GSo12NSDictionaryCSgFZ", 0, 0, &[dict, s, i, h])
            .ints[0];
        let table = hash_table::Table::at(native, s, i, h);
        assert_eq!(table.count(), 20, "{arch:?}");
        let b = table.find(at(&string("key 13"))).expect("the key");
        assert_eq!(rd64(table.value_at(b)), 13);
        // [AnyHashable: Any], as userInfo is
        let (k, v) = (any_hashable_type(), known_type("yp"));
        let info = arch
            .call("_$sSD10FoundationE36_unconditionallyBridgeFromObjectiveCySDyxq_GSo12NSDictionaryCSgFZ", 0, 0, &[dict, k, v, hash_table_of(k)])
            .ints[0];
        let table = hash_table::Table::at(info, k, v, hash_table_of(k));
        let key = any_hashable(arch, s, &string("key 7"));
        let b = table.find(at(&key)).expect("a Swift string finds an NSString key");
        let mut n = 0u64;
        assert!(cast::swift_dynamicCast(&raw mut n as _, table.value_at(b) as _, v as _, i as _, 0));
        assert_eq!(n, 7);
        // [String] as? [Int] fails and leaves nil
        let names = nsarray_from_vec(vec![ns("a"), ns("b")]) as u64;
        let mut result = 0u64;
        let made = |t: u64, r: &mut u64| {
            arch.call("_$sSa10FoundationE34_conditionallyBridgeFromObjectiveC_6resultSbSo7NSArrayC_SayxGSgztFZ", 0, 0, &[names, r as *mut u64 as u64, t]).ints[0] & 1
        };
        assert_eq!((made(i, &mut result), result), (0, 0));
        assert_eq!(made(s, &mut result), 1);
        assert!(eq(array_of(s), &[result], &[array(s, &[string("a"), string("b")].concat())]));
        // Back again
        let back = crate::bridge_values::bridge_dict_storage(native as _, s as _, i as _);
        assert_eq!(obuntu_abi_foundation::collections::nsdict_to_pairs(back).unwrap().len(), 20);
        let back = crate::bridge_values::bridge_dict_storage(info as _, k as _, v as _);
        let mut names: Vec<_> = obuntu_abi_foundation::collections::nsdict_to_pairs(back).unwrap().into_iter()
            .map(|(k, _)| obuntu_abi_foundation::strings::nsstring_to_string(k)).collect();
        names.sort();
        assert_eq!(names[..2], [Some("key 0".to_owned()), Some("key 1".to_owned())], "the keys are still strings");
        release(native);
        release(info);
        release(result);
    }
}

#[test]
fn objects_and_selectors_ask_objective_c() {
    symbols();
    use obuntu_abi_foundation::strings::nsstring_from_str;
    use obuntu_abi_objc::selector::intern_sel;
    let (a, b, c) = ([nsstring_from_str("same") as u64], [nsstring_from_str("same") as u64], [nsstring_from_str("other") as u64]);
    let ty = crate::concurrency::swift_getObjectType(a[0] as _) as u64;
    assert_ne!(a[0], b[0]);
    assert!(eq(ty, &a, &b) && !eq(ty, &a, &c));
    assert_eq!(hash(ty, &a), hash(ty, &b));
    let selector = known_type("10ObjectiveC8SelectorV");
    let (x, y) = ([intern_sel("first:") as u64], [intern_sel("second:") as u64]);
    assert!(eq(selector, &x, &x) && !eq(selector, &x, &y));
    assert_ne!(hash(selector, &x), hash(selector, &y));
}

#[test]
fn c_structs_are_known_by_name() {
    symbols();
    // As an app has it: its own descriptor of the struct, in the module `__C`.
    let double = known_type("Sd") as usize;
    let mine = crate::gtype::plain_descriptor(crate::gtype::module_descriptor("__C"), "CGRect", false);
    let ty = crate::tuple_meta::host_struct_metadata(mine as _, &[], &[double; 4]) as u64;
    let (a, b) = ([1.0f64, 2.0, 3.0, 4.0], [1.0f64, 2.0, 3.0, 5.0]);
    assert!(eq(ty, &a, &a) && !eq(ty, &a, &b));
    assert_eq!(hash_table_of(ty), 0, "a rectangle is not Hashable");
    let table = crate::metadata::swift_getWitnessTable(sym("_$sSo6CGRectVSQ12CoreGraphicsMc") as _, ty as _, std::ptr::null());
    assert!(equal(ty, table as u64, at(&a), at(&a)));
    let other = crate::gtype::plain_descriptor(crate::gtype::module_descriptor("App"), "CGRect", false);
    let ty = crate::tuple_meta::host_struct_metadata(other as _, &[], &[double; 4]) as u64;
    assert_eq!(eq_table(ty), 0, "an app's own CGRect is something else");
}

#[test]
fn foundation_values_compare_by_what_they_say() {
    use obuntu_abi_foundation::strings::nsstring_from_str;
    use obuntu_abi_objc::runtime::{objc_getClass, objc_msgSend};
    use obuntu_abi_objc::selector::intern_sel;
    symbols();
    let make = |class: &std::ffi::CStr, selector: &str, text: &str| {
        let class = objc_getClass(class.as_ptr()) as *mut c_void;
        [objc_msgSend(class, intern_sel(selector), nsstring_from_str(text) as usize, 0, 0, 0) as u64]
    };
    let url = |s: &str| make(c"NSURL", "URLWithString:", s);
    let (a, b, c) = (url("https://example.com/a"), url("https://example.com/a"), url("https://example.com/b"));
    let ty = known_type("10Foundation3URLV");
    assert_ne!(a[0], b[0]);
    assert!(eq(ty, &a, &b) && !eq(ty, &a, &c));
    assert_eq!(hash(ty, &a), hash(ty, &b));
    for arch in BOTH {
        let same = |x: &[u64; 1], y: &[u64; 1]| arch.call("_$s10Foundation3URLV2eeoiySbAC_ACtFZ", 0, 0, &[at(x), at(y)]).ints[0];
        assert_eq!((same(&a, &b), same(&a, &c)), (1, 0), "{arch:?}");
    }
    let zone = |s: &str| make(c"NSTimeZone", "timeZoneWithName:", s);
    let ty = known_type("10Foundation8TimeZoneV");
    assert!(eq(ty, &zone("Europe/London"), &zone("Europe/London")) && !eq(ty, &zone("Europe/London"), &zone("Asia/Tokyo")));

    let date = known_type("10Foundation4DateV");
    let there = crate::bridge_values::bridge_value_at(&1234.5f64 as *const f64 as _, date as _);
    let (holder, mut back) = ([there as u64], 0f64);
    let object = stdlib::stdlib_types().t_any_object_meta;
    assert!(cast::swift_dynamicCast(&raw mut back as _, at(&holder) as _, object, date as _, 0));
    assert_eq!(back, 1234.5);

    let interval = known_type("8Dispatch0A12TimeIntervalO");
    let of = |n: u64, unit: u64| [n, unit];
    assert!(eq(interval, &of(2, 0), &of(2000, 1)) && !eq(interval, &of(2, 0), &of(2, 1)));
    assert!(eq(interval, &of(0, 4), &of(0, 4)) && !eq(interval, &of(0, 4), &of(0, 0)));
}

#[test]
fn copying_an_object_value_keeps_the_object() {
    symbols();
    let object = obuntu_abi_foundation::strings::nsstring_from_str("counted") as u64;
    let ty = crate::concurrency::swift_getObjectType(object as _) as u64;
    let count = || obuntu_abi_objc::runtime::objc_retain_count(object as _);
    let (before, src) = (count(), [object]);
    let mut copy = 0u64;
    init_copy(ty, &raw mut copy as u64, at(&src));
    assert_eq!(count(), before + 1);
    destroy(ty, &raw const copy as u64);
    assert_eq!(count(), before);
}
