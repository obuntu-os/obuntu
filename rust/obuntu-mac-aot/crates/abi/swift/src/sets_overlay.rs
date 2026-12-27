//! `CharacterSet`, `IndexSet` and `IndexPath`.
//!
//! Each value is a reference to the Objective-C object it is bridged to, changed in place when
//! no other value shares it. An `IndexSet.Index` is the index it stands for.
//!
//! Not provided: slices of index sets.

use crate::calendar_overlay::{class, give, give_string, send, string, text_of};
use crate::conformance;
use crate::metadata::{self, MetadataResponse, KIND_STRUCT};
use crate::rt::*;
use crate::set_algebra::{register_members, Members};
use crate::stdlib_collections::slot;
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::charset::{self, Characters};
use obuntu_abi_foundation::containers::{index_set, new_index_set, with_indexes, Indexes};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

const CHARACTERS: &str = "10Foundation12CharacterSetV";
const INDEXES: &str = "10Foundation8IndexSetV";
const PATH: &str = "10Foundation9IndexPathV";

struct Types {
    index: u64,
    ranges: u64,
}
fn types() -> &'static Types {
    static T: OnceLock<Types> = OnceLock::new();
    T.get_or_init(|| {
        crate::foundation_overlay::foundation_types();
        let make = |parent, name: &str, key: &str, vwt: *const metadata::ValueWitnessTable| {
            let d = crate::gtype::plain_descriptor(parent, name, false);
            let md = metadata::alloc_type_metadata_with_vwt_args(vwt, KIND_STRUCT, d as *const c_void, [0; 4]);
            metadata::register_mangled_type(key, md);
            md as u64
        };
        let set = descriptor_of(known_type(INDEXES));
        Types {
            index: make(set, "Index", "10Foundation8IndexSetV5IndexV", metadata::make_pod_vwt_with_xi(8, 8, 0)),
            ranges: make(set, "RangeView", "10Foundation8IndexSetV9RangeViewV", metadata::make_class_existential_vwt(8)),
        }
    })
}
extern "C" fn m_index(_request: usize) -> MetadataResponse {
    MetadataResponse { value: types().index as *const c_void, state: 0 }
}
extern "C" fn m_ranges(_request: usize) -> MetadataResponse {
    MetadataResponse { value: types().ranges as *const c_void, state: 0 }
}

/// The object of the value at `p`, for changing: a copy when other values have it too.
fn own(p: u64) -> *mut c_void {
    let o = rd64(p);
    if obuntu_abi_objc::runtime::objc_retain_count(o as *const c_void) > 1 {
        wr64(p, send(o, "copy", &[]));
        release(o);
    }
    rd64(p) as *mut c_void
}
fn set_at(p: u64) -> Characters {
    charset::characters(rd64(p) as *mut c_void)
}
fn put_set(p: u64, c: Characters) {
    let old = rd64(p);
    wr64(p, retain(charset::new_character_set(c) as u64));
    release(old);
}
fn give_set(f: &SwiftFrame, c: Characters) {
    give(f, charset::new_character_set(c) as u64);
}
fn named(f: &SwiftFrame, name: &str) {
    give_set(f, charset::named(name));
}
/// Two bounds of 32 bits in one word.
fn scalars(v: u64) -> (usize, usize) {
    (v as u32 as usize, (v >> 32) as usize)
}

fn indexes<R>(p: u64, f: impl FnOnce(&mut Indexes) -> R) -> R {
    with_indexes(rd64(p) as *mut c_void, f)
}
fn give_indexes(f: &SwiftFrame, from: u64, to: u64) {
    let mut i = Indexes::default();
    i.insert(from as usize, to as usize);
    give(f, new_index_set(i) as u64);
}
fn end(i: &Indexes) -> usize {
    i.at_or_before(usize::MAX - 1).map_or(0, |i| i + 1)
}
fn after(set: u64, i: u64) -> u64 {
    indexes(set, |s| s.at_or_after(i as usize + 1).unwrap_or_else(|| end(s))) as u64
}
fn before(set: u64, i: u64) -> u64 {
    match indexes(set, |s| (i as usize).checked_sub(1).and_then(|i| s.at_or_before(i))) {
        Some(i) => i as u64,
        None => fatal("Can't move before the start of an IndexSet"),
    }
}
fn moved(set: u64, mut i: u64, by: i64, limit: Option<u64>) -> Option<u64> {
    for _ in 0..by.unsigned_abs() {
        if limit == Some(i) {
            return None;
        }
        i = if by > 0 { after(set, i) } else { before(set, i) };
    }
    Some(i)
}
/// The bounds of a range of integers of any kind: arg0 = &range, arg1 = its type.
fn bounds(f: &SwiftFrame) -> (u64, u64) {
    let (p, ty) = (f.arg(0), f.arg(1));
    let name = type_name(ty);
    let (a, b) = (rd64(p), rd64(p + 8));
    match name.split('<').next().unwrap_or("").trim_start_matches("Swift.") {
        "Range" => (a, b),
        "ClosedRange" => (a, b + 1),
        "PartialRangeFrom" => (a, i64::MAX as u64),
        "PartialRangeUpTo" => (0, a),
        "PartialRangeThrough" => (0, a + 1),
        _ => fatal(&format!("an IndexSet cannot be made from a {name}")),
    }
}

/// The numbers of the `[Int]` in `storage`.
fn numbers(storage: u64) -> Vec<usize> {
    (0..rd64(storage + 16)).map(|i| rd64(storage + 32 + 8 * i) as usize).collect()
}
fn path(p: u64) -> Vec<usize> {
    let o = rd64(p);
    (0..send(o, "length", &[])).map(|i| send(o, "indexAtPosition:", &[i]) as usize).collect()
}
fn path_object(p: &[usize]) -> u64 {
    send(class(c"NSIndexPath"), "indexPathWithIndexes:length:", &[p.as_ptr() as u64, p.len() as u64])
}
fn put_path(at: u64, p: &[usize]) {
    let old = rd64(at);
    wr64(at, retain(path_object(p)));
    release(old);
}
fn part(p: u64, i: usize) -> u64 {
    path(p).get(i).copied().unwrap_or_else(|| fatal("Index out of range of an IndexPath")) as u64
}
fn set_part(at: u64, i: usize, v: u64) {
    let mut p = path(at);
    if i >= p.len() {
        fatal("Index out of range of an IndexPath");
    }
    p[i] = v as usize;
    put_path(at, &p);
}
/// `_modify`: arg0 = the coroutine's buffer; a copy is changed, and put back afterwards.
fn modify_part(f: &mut SwiftFrame, i: usize) {
    let buffer = f.arg(0);
    wr64(buffer, part(f.self_, i));
    wr64(buffer + 8, f.self_);
    wr64(buffer + 16, i as u64);
    f.ret2(crate::swift_entry_addr!(obuntu_aot_path_modified) as u64, buffer);
}
fn hash_path(p: u64, h: &mut crate::hasher::SwiftHasher) {
    let p = path(p);
    h.u64(p.len() as u64);
    p.iter().for_each(|&i| h.u64(i as u64));
}
fn hashed(p: u64, seed: u64, ty: u64) -> u64 {
    let mut h = crate::hasher::SwiftHasher::new(seed);
    if ty == known_type(PATH) { hash_path(p, &mut h) } else { h.u64(send(rd64(p), "hash", &[])) }
    h.finish()
}
extern "C" fn done(_buffer: u64, _abort: u64) {}

macro_rules! functions {
    ($($entry:ident, $body:ident, [$($symbol:literal),*], |$f:ident| $e:expr;)*) => {
        $(
            extern "C" fn $body($f: &mut SwiftFrame) {
                $e
            }
            crate::swift_entry!($entry, $body);
        )*
        fn register_functions(syms: &mut HashMap<&'static str, usize>) {
            $($(syms.insert(concat!("_$s10Foundation", $symbol), crate::swift_entry_addr!($entry));)*)*
        }
    };
}
functions! {
    // --- CharacterSet: self = &set
    obuntu_aot_cset_controls, s_controls, ["12CharacterSetV17controlCharactersACvgZ"], |f| named(f, "controlCharacterSet");
    obuntu_aot_cset_whitespaces, s_whitespaces, ["12CharacterSetV11whitespacesACvgZ"], |f| named(f, "whitespaceCharacterSet");
    obuntu_aot_cset_all_whitespaces, s_all_whitespaces, ["12CharacterSetV22whitespacesAndNewlinesACvgZ"], |f| named(f, "whitespaceAndNewlineCharacterSet");
    obuntu_aot_cset_newlines, s_newlines, ["12CharacterSetV8newlinesACvgZ"], |f| named(f, "newlineCharacterSet");
    obuntu_aot_cset_digits, s_digits, ["12CharacterSetV13decimalDigitsACvgZ"], |f| named(f, "decimalDigitCharacterSet");
    obuntu_aot_cset_letters, s_letters, ["12CharacterSetV7lettersACvgZ"], |f| named(f, "letterCharacterSet");
    obuntu_aot_cset_lowercase, s_lowercase, ["12CharacterSetV16lowercaseLettersACvgZ"], |f| named(f, "lowercaseLetterCharacterSet");
    obuntu_aot_cset_uppercase, s_uppercase, ["12CharacterSetV16uppercaseLettersACvgZ"], |f| named(f, "uppercaseLetterCharacterSet");
    obuntu_aot_cset_capitalized, s_capitalized, ["12CharacterSetV18capitalizedLettersACvgZ"], |f| named(f, "capitalizedLetterCharacterSet");
    obuntu_aot_cset_marks, s_marks, ["12CharacterSetV17nonBaseCharactersACvgZ"], |f| named(f, "nonBaseCharacterSet");
    obuntu_aot_cset_alphanumerics, s_alphanumerics, ["12CharacterSetV13alphanumericsACvgZ"], |f| named(f, "alphanumericCharacterSet");
    obuntu_aot_cset_decomposables, s_decomposables, ["12CharacterSetV13decomposablesACvgZ"], |f| named(f, "decomposableCharacterSet");
    obuntu_aot_cset_illegal, s_illegal, ["12CharacterSetV17illegalCharactersACvgZ"], |f| named(f, "illegalCharacterSet");
    obuntu_aot_cset_punctuation, s_punctuation, ["12CharacterSetV21punctuationCharactersACvgZ"], |f| named(f, "punctuationCharacterSet");
    obuntu_aot_cset_symbols, s_symbols, ["12CharacterSetV7symbolsACvgZ"], |f| named(f, "symbolCharacterSet");
    obuntu_aot_cset_url_user, s_url_user, ["12CharacterSetV14urlUserAllowedACvgZ"], |f| named(f, "URLUserAllowedCharacterSet");
    obuntu_aot_cset_url_password, s_url_password, ["12CharacterSetV18urlPasswordAllowedACvgZ"], |f| named(f, "URLPasswordAllowedCharacterSet");
    obuntu_aot_cset_url_host, s_url_host, ["12CharacterSetV14urlHostAllowedACvgZ"], |f| named(f, "URLHostAllowedCharacterSet");
    obuntu_aot_cset_url_path, s_url_path, ["12CharacterSetV14urlPathAllowedACvgZ"], |f| named(f, "URLPathAllowedCharacterSet");
    obuntu_aot_cset_url_query, s_url_query, ["12CharacterSetV15urlQueryAllowedACvgZ"], |f| named(f, "URLQueryAllowedCharacterSet");
    obuntu_aot_cset_url_fragment, s_url_fragment, ["12CharacterSetV18urlFragmentAllowedACvgZ"], |f| named(f, "URLFragmentAllowedCharacterSet");
    obuntu_aot_cset_empty, s_empty, ["12CharacterSetVACycfC"], |f| give_set(f, Characters::default());
    obuntu_aot_cset_of_text, s_of_text, ["12CharacterSetV12charactersInACSSh_tcfC"], |f| give_set(f, Characters::of_text(&string(f, 0)));
    obuntu_aot_cset_of_own_text, s_of_own_text, ["12CharacterSetV12charactersInACSS_tcfC"], |f| {
        give_set(f, Characters::of_text(&string(f, 0)));
        crate::heap::swift_bridgeObjectRelease(f.arg(1) as *mut _);
    };
    obuntu_aot_cset_of_closed, s_of_closed, ["12CharacterSetV12charactersInACSNys7UnicodeO6ScalarVG_tcfC"], |f| {
        let (a, b) = scalars(f.arg(0));
        give_set(f, Characters::of_range(a, b + 1));
    };
    obuntu_aot_cset_of_range, s_of_range, ["12CharacterSetV12charactersInACSnys7UnicodeO6ScalarVG_tcfC"], |f| {
        let (a, b) = scalars(f.arg(0));
        give_set(f, Characters::of_range(a, b));
    };
    obuntu_aot_cset_contains, s_contains, ["12CharacterSetV8containsySbs7UnicodeO6ScalarVF"], |f| f.ret1(set_at(f.self_).contains(f.arg(0) as u32) as u64);
    // The answers are a truth value and a scalar, or a scalar and whether there is none, in one word.
    obuntu_aot_cset_insert, s_insert, ["12CharacterSetV6insertySb8inserted_s7UnicodeO6ScalarV17memberAfterInserttAIF"], |f| {
        let (set, c) = (set_at(f.self_), f.arg(0) as u32);
        let new = !set.contains(c);
        put_set(f.self_, set.union(&Characters::of_range(c as usize, c as usize + 1)));
        f.ret1(new as u64 | (c as u64) << 32);
    };
    obuntu_aot_cset_remove, s_remove, ["12CharacterSetV6removeys7UnicodeO6ScalarVSgAHF"], |f| {
        let (set, c) = (set_at(f.self_), f.arg(0) as u32);
        let there = set.contains(c);
        put_set(f.self_, set.subtracting(&Characters::of_range(c as usize, c as usize + 1)));
        f.ret1(if there { c as u64 } else { 1 << 32 });
    };
    obuntu_aot_cset_insert_text, s_insert_text, ["12CharacterSetV6insert12charactersInySS_tF"], |f|
        put_set(f.self_, set_at(f.self_).union(&Characters::of_text(&string(f, 0))));
    obuntu_aot_cset_remove_text, s_remove_text, ["12CharacterSetV6remove12charactersInySS_tF"], |f|
        put_set(f.self_, set_at(f.self_).subtracting(&Characters::of_text(&string(f, 0))));
    obuntu_aot_cset_union, s_union, ["12CharacterSetV5unionyA2CF"], |f| give_set(f, set_at(f.self_).union(&set_at(f.arg(0))));
    obuntu_aot_cset_form_union, s_form_union, ["12CharacterSetV9formUnionyyACF"], |f| put_set(f.self_, set_at(f.self_).union(&set_at(f.arg(0))));
    obuntu_aot_cset_intersection, s_intersection, ["12CharacterSetV12intersectionyA2CF"], |f| give_set(f, set_at(f.self_).intersection(&set_at(f.arg(0))));
    obuntu_aot_cset_form_intersection, s_form_intersection, ["12CharacterSetV16formIntersectionyyACF"], |f|
        put_set(f.self_, set_at(f.self_).intersection(&set_at(f.arg(0))));
    obuntu_aot_cset_subtracting, s_subtracting, ["12CharacterSetV11subtractingyA2CF"], |f| give_set(f, set_at(f.self_).subtracting(&set_at(f.arg(0))));
    obuntu_aot_cset_subtract, s_subtract, ["12CharacterSetV8subtractyyACF"], |f| put_set(f.self_, set_at(f.self_).subtracting(&set_at(f.arg(0))));
    obuntu_aot_cset_inverted, s_inverted, ["12CharacterSetV8invertedACvg"], |f| give_set(f, set_at(f.self_).inverted());
    obuntu_aot_cset_invert, s_invert, ["12CharacterSetV6invertyyF"], |f| put_set(f.self_, set_at(f.self_).inverted());
    obuntu_aot_cset_superset, s_superset, ["12CharacterSetV10isSuperset2ofSbAC_tF"], |f| f.ret1(set_at(f.arg(0)).subtracting(&set_at(f.self_)).is_empty() as u64);

    // --- IndexSet: self = &set
    obuntu_aot_iset_empty, i_empty, ["8IndexSetVACycfC"], |f| give_indexes(f, 0, 0);
    obuntu_aot_iset_one, i_one, ["8IndexSetV7integerACSi_tcfC"], |f| give_indexes(f, f.arg(0), f.arg(0) + 1);
    obuntu_aot_iset_range, i_range, ["8IndexSetV10integersInACSnySiG_tcfC"], |f| give_indexes(f, f.arg(0), f.arg(1));
    obuntu_aot_iset_any_range, i_any_range, ["8IndexSetV10integersInACx_tcSXRzSi5BoundRtzlufC"], |f| {
        let (a, b) = bounds(f);
        destroy(f.arg(1), f.arg(0));
        give_indexes(f, a, b);
    };
    obuntu_aot_iset_count, i_count, ["8IndexSetV5countSivg"], |f| f.ret1(indexes(f.self_, |i| i.count()) as u64);
    obuntu_aot_iset_is_empty, i_is_empty, ["8IndexSetV7isEmptySbvg"], |f| f.ret1(indexes(f.self_, |i| i.count() == 0) as u64);
    obuntu_aot_iset_first, i_first, ["8IndexSetV5firstSiSgvg"], |f| {
        let v = indexes(f.self_, |i| i.at_or_after(0));
        f.ret2(v.unwrap_or(0) as u64, v.is_none() as u64);
    };
    obuntu_aot_iset_last, i_last, ["8IndexSetV4lastSiSgvg"], |f| {
        let v = indexes(f.self_, |i| i.at_or_before(usize::MAX - 1));
        f.ret2(v.unwrap_or(0) as u64, v.is_none() as u64);
    };
    obuntu_aot_iset_contains, i_contains, ["8IndexSetV8containsySbSiF"], |f| f.ret1(indexes(f.self_, |i| i.contains(f.arg(0) as usize, f.arg(0) as usize + 1)) as u64);
    obuntu_aot_iset_contains_range, i_contains_range, ["8IndexSetV8contains10integersInSbSnySiG_tF"], |f|
        f.ret1(indexes(f.self_, |i| i.contains(f.arg(0) as usize, f.arg(1) as usize)) as u64);
    obuntu_aot_iset_intersects, i_intersects, ["8IndexSetV10intersects10integersInSbSnySiG_tF"], |f|
        f.ret1(indexes(f.self_, |i| i.at_or_after(f.arg(0) as usize).is_some_and(|i| (i as u64) < f.arg(1))) as u64);
    obuntu_aot_iset_insert, i_insert, ["8IndexSetV6insertySb8inserted_Si17memberAfterInserttSiF"], |f| {
        let i = f.arg(0);
        own(f.self_);
        let new = indexes(f.self_, |s| {
            let new = !s.contains(i as usize, i as usize + 1);
            s.insert(i as usize, i as usize + 1);
            new
        });
        f.ret2(new as u64, i);
    };
    obuntu_aot_iset_insert_range, i_insert_range, ["8IndexSetV6insert10integersInySnySiG_tF"], |f| {
        own(f.self_);
        indexes(f.self_, |s| s.insert(f.arg(0) as usize, f.arg(1) as usize));
    };
    obuntu_aot_iset_insert_any_range, i_insert_any_range, ["8IndexSetV6insert10integersInyx_tSXRzSi5BoundRtzlF"], |f| {
        let (a, b) = bounds(f);
        own(f.self_);
        indexes(f.self_, |s| s.insert(a as usize, b as usize));
    };
    obuntu_aot_iset_count_in, i_count_in, ["8IndexSetV5count2inSiSnySiG_tF"], |f| f.ret1(count_in(f.self_, f.arg(0), f.arg(1)));
    obuntu_aot_iset_count_in_any, i_count_in_any, ["8IndexSetV5count2inSix_tSXRzSi5BoundRtzlF"], |f| {
        let (a, b) = bounds(f);
        f.ret1(count_in(f.self_, a, b));
    };
    obuntu_aot_iset_more, i_more, ["8IndexSetV18integerGreaterThanySiSgSiF"], |f| {
        let v = indexes(f.self_, |i| i.at_or_after((f.arg(0) as i64 + 1).max(0) as usize));
        f.ret2(v.unwrap_or(0) as u64, v.is_none() as u64);
    };
    obuntu_aot_iset_more_or, i_more_or, ["8IndexSetV27integerGreaterThanOrEqualToySiSgSiF"], |f| {
        let v = indexes(f.self_, |i| i.at_or_after((f.arg(0) as i64).max(0) as usize));
        f.ret2(v.unwrap_or(0) as u64, v.is_none() as u64);
    };
    obuntu_aot_iset_less, i_less, ["8IndexSetV15integerLessThanySiSgSiF"], |f| {
        let v = if f.arg(0) as i64 <= 0 { None } else { indexes(f.self_, |i| i.at_or_before(f.arg(0) as usize - 1)) };
        f.ret2(v.unwrap_or(0) as u64, v.is_none() as u64);
    };
    obuntu_aot_iset_less_or, i_less_or, ["8IndexSetV24integerLessThanOrEqualToySiSgSiF"], |f| {
        let v = if (f.arg(0) as i64) < 0 { None } else { indexes(f.self_, |i| i.at_or_before(f.arg(0) as usize)) };
        f.ret2(v.unwrap_or(0) as u64, v.is_none() as u64);
    };
    obuntu_aot_iset_remove, i_remove, ["8IndexSetV6removeySiSgSiF"], |f| {
        let i = f.arg(0);
        own(f.self_);
        let there = indexes(f.self_, |s| {
            let there = s.contains(i as usize, i as usize + 1);
            s.remove(i as usize, i as usize + 1);
            there
        });
        f.ret2(if there { i } else { 0 }, !there as u64);
    };
    obuntu_aot_iset_remove_range, i_remove_range, ["8IndexSetV6remove10integersInySnySiG_tF"], |f| {
        own(f.self_);
        indexes(f.self_, |s| s.remove(f.arg(0) as usize, f.arg(1) as usize));
    };
    obuntu_aot_iset_clear, i_clear, ["8IndexSetV9removeAllyyF"], |f| {
        own(f.self_);
        indexes(f.self_, |s| *s = Indexes::default());
    };
    obuntu_aot_iset_union, i_union, ["8IndexSetV5unionyA2CF"], |f| {
        let mut a = index_set(rd64(f.self_) as *mut c_void);
        index_set(rd64(f.arg(0)) as *mut c_void).ranges().for_each(|(s, e)| a.insert(s, e));
        give(f, new_index_set(a) as u64);
    };
    obuntu_aot_iset_form_union, i_form_union, ["8IndexSetV9formUnionyyACF"], |f| {
        let other = index_set(rd64(f.arg(0)) as *mut c_void);
        own(f.self_);
        indexes(f.self_, |a| other.ranges().for_each(|(s, e)| a.insert(s, e)));
    };
    obuntu_aot_iset_intersection, i_intersection, ["8IndexSetV12intersectionyA2CF"], |f| {
        let (mut a, other) = (index_set(rd64(f.self_) as *mut c_void), index_set(rd64(f.arg(0)) as *mut c_void));
        let mut from = 0;
        for (s, e) in other.ranges() {
            a.remove(from, s);
            from = e;
        }
        a.remove(from, usize::MAX);
        give(f, new_index_set(a) as u64);
    };
    obuntu_aot_iset_iterate, i_iterate, ["8IndexSetV12makeIterators08IndexingE0VyACGyF"], |f| {
        wr64(f.indirect, retain(rd64(f.self_)));
        wr64(f.indirect + 8, indexes(f.self_, |s| s.at_or_after(0)).unwrap_or(0) as u64);
    };
    obuntu_aot_iset_ranges, i_ranges, ["8IndexSetV9rangeViewAC05RangeE0Vvg"], |f| wr64(f.indirect, send(rd64(f.self_), "copy", &[]));

    // --- IndexPath: self = &path
    obuntu_aot_path_empty, p_empty, ["9IndexPathVACycfC"], |f| give(f, path_object(&[]));
    obuntu_aot_path_one, p_one, ["9IndexPathV5indexACSi_tcfC"], |f| give(f, path_object(&[f.arg(0) as usize]));
    obuntu_aot_path_array, p_array, ["9IndexPathV12arrayLiteralACSid_tcfC", "9IndexPathV7indexesACSaySiG_tcfC"], |f| {
        give(f, path_object(&numbers(f.arg(0))));
        release(f.arg(0));
    };
    obuntu_aot_path_item, p_item, ["9IndexPathV6AppKitE4item7sectionACSi_SitcfC"], |f| give(f, path_object(&[f.arg(1) as usize, f.arg(0) as usize]));
    obuntu_aot_path_count, p_count, ["9IndexPathV5countSivg"], |f| f.ret1(path(f.self_).len() as u64);
    obuntu_aot_path_append, p_append, ["9IndexPathV6appendyySiF"], |f| {
        let mut p = path(f.self_);
        p.push(f.arg(0) as usize);
        put_path(f.self_, &p);
    };
    obuntu_aot_path_at, p_at, ["9IndexPathVyS2icig"], |f| f.ret1(part(f.self_, f.arg(0) as usize));
    obuntu_aot_path_get_section, p_section, ["9IndexPathV6AppKitE7sectionSivg"], |f| f.ret1(part(f.self_, 0));
    obuntu_aot_path_get_item, p_get_item, ["9IndexPathV6AppKitE4itemSivg"], |f| f.ret1(part(f.self_, 1));
    obuntu_aot_path_set_section, p_set_section, ["9IndexPathV6AppKitE7sectionSivs"], |f| set_part(f.self_, 0, f.arg(0));
    obuntu_aot_path_set_item, p_set_item, ["9IndexPathV6AppKitE4itemSivs"], |f| set_part(f.self_, 1, f.arg(0));
    obuntu_aot_path_modify_section, p_modify_section, ["9IndexPathV6AppKitE7sectionSivM"], |f| modify_part(f, 0);
    obuntu_aot_path_modify_item, p_modify_item, ["9IndexPathV6AppKitE4itemSivM"], |f| modify_part(f, 1);
    obuntu_aot_path_modified, p_modified, [], |f| {
        let b = f.arg(0);
        set_part(rd64(b + 8), rd64(b + 16) as usize, rd64(b));
    };
    obuntu_aot_path_less, p_less, ["9IndexPathV1loiySbAC_ACtFZ"], |f| f.ret1((path(f.arg(0)) < path(f.arg(1))) as u64);
    obuntu_aot_path_less_or, p_less_or, ["9IndexPathV2leoiySbAC_ACtFZ"], |f| f.ret1((path(f.arg(0)) <= path(f.arg(1))) as u64);
    obuntu_aot_path_more, p_more, ["9IndexPathV1goiySbAC_ACtFZ"], |f| f.ret1((path(f.arg(0)) > path(f.arg(1))) as u64);
    obuntu_aot_path_more_or, p_more_or, ["9IndexPathV2geoiySbAC_ACtFZ"], |f| f.ret1((path(f.arg(0)) >= path(f.arg(1))) as u64);
    obuntu_aot_path_hash, p_hash, ["9IndexPathV4hash4intoys6HasherVz_tF"], |f| hash_path(f.self_, crate::hasher::SwiftHasher::at(f.arg(0)));
    obuntu_aot_path_text, p_text, ["9IndexPathV16debugDescriptionSSvg", "9IndexPathV11descriptionSSvg"], |f| {
        let t = format!("{:?}", path(f.self_));
        give_string(f, Some(t));
    };

    // --- All three
    obuntu_aot_sets_equal, a_equal, ["12CharacterSetV2eeoiySbAC_ACtFZ", "8IndexSetV2eeoiySbAC_ACtFZ", "9IndexPathV2eeoiySbAC_ACtFZ"], |f|
        f.ret1(send(rd64(f.arg(0)), "isEqual:", &[rd64(f.arg(1))]) & 1);
    obuntu_aot_sets_to_objc, a_to_objc, [
        "12CharacterSetV19_bridgeToObjectiveCSo011NSCharacterC0CyF", "8IndexSetV19_bridgeToObjectiveCSo07NSIndexC0CyF", "9IndexPathV19_bridgeToObjectiveCSo07NSIndexC0CyF"
    ], |f| f.ret1(send(rd64(f.self_), "copy", &[]));
    obuntu_aot_sets_from_objc, a_from_objc, [
        "12CharacterSetV36_unconditionallyBridgeFromObjectiveCyACSo011NSCharacterC0CSgFZ", "8IndexSetV36_unconditionallyBridgeFromObjectiveCyACSo07NSIndexC0CSgFZ",
        "9IndexPathV36_unconditionallyBridgeFromObjectiveCyACSo07NSIndexC0CSgFZ"
    ], |f| {
        if f.arg(0) == 0 {
            fatal("Unexpectedly found nil while unwrapping an Optional value");
        }
        wr64(f.indirect, send(f.arg(0), "copy", &[]));
    };
    obuntu_aot_sets_description, a_description, ["12CharacterSetV11descriptionSSvg", "8IndexSetV11descriptionSSvg"], |f| {
        let t = text_of(send(rd64(f.self_), "description", &[]));
        give_string(f, t);
    };
    // Hashable's witnesses; the type comes last
    obuntu_aot_sets_hash_value, a_hash_value, ["12CharacterSetV9hashValueSivg", "8IndexSetV9hashValueSivg", "9IndexPathV9hashValueSivg"], |f| f.ret1(hashed(f.self_, 0, 0));
    obuntu_aot_sets_hash_into, a_hash_into, ["12CharacterSetV4hash4intoys6HasherVz_tF", "8IndexSetV4hash4intoys6HasherVz_tF"], |f|
        crate::hasher::SwiftHasher::at(f.arg(0)).u64(send(rd64(f.self_), "hash", &[]));
    obuntu_aot_sets_raw_hash, a_raw_hash, [], |f| f.ret1(hashed(f.self_, f.arg(0), f.arg(1)));

    // --- IndexSet as a collection; an index is a number, and so is what is there
    obuntu_aot_iset_take_iterator, w_take_iterator, [], |f| {
        // The set is given away, into the iterator.
        wr64(f.indirect, rd64(f.self_));
        wr64(f.indirect + 8, indexes(f.self_, |s| s.at_or_after(0)).unwrap_or(0) as u64);
    };
    obuntu_aot_iset_start, w_start, [], |f| wr64(f.indirect, indexes(f.self_, |s| s.at_or_after(0)).unwrap_or(0) as u64);
    obuntu_aot_iset_end, w_end, [], |f| wr64(f.indirect, indexes(f.self_, |s| end(s)) as u64);
    obuntu_aot_iset_read, w_read, [], |f| {
        wr64(f.arg(0), rd64(f.arg(1)));
        f.ret2(done as *const () as u64, f.arg(0));
    };
    obuntu_aot_iset_after, w_after, [], |f| wr64(f.indirect, after(f.self_, rd64(f.arg(0))));
    obuntu_aot_iset_form_after, w_form_after, [], |f| wr64(f.arg(0), after(f.self_, rd64(f.arg(0))));
    obuntu_aot_iset_before, w_before, [], |f| wr64(f.indirect, before(f.self_, rd64(f.arg(0))));
    obuntu_aot_iset_form_before, w_form_before, [], |f| wr64(f.arg(0), before(f.self_, rd64(f.arg(0))));
    obuntu_aot_iset_distance, w_distance, [], |f| {
        let (a, b) = (rd64(f.arg(0)) as usize, rd64(f.arg(1)) as usize);
        let n = indexes(f.self_, |s| s.ranges().map(|(s, e)| e.min(a.max(b)).saturating_sub(s.max(a.min(b)))).sum::<usize>()) as i64;
        f.ret1(if b < a { -n } else { n } as u64);
    };
    obuntu_aot_iset_offset, w_offset, [], |f| wr64(f.indirect, moved(f.self_, rd64(f.arg(0)), f.arg(1) as i64, None).unwrap_or(0));
    obuntu_aot_iset_offset_limited, w_offset_limited, [], |f| {
        let to = moved(f.self_, rd64(f.arg(0)), f.arg(1) as i64, Some(rd64(f.arg(2))));
        wr64(f.indirect, to.unwrap_or(0));
        store_nil(types().index, f.indirect, to.is_none());
    };
    obuntu_aot_index_equal, w_index_equal, [], |f| f.ret1((rd64(f.arg(0)) == rd64(f.arg(1))) as u64);
    obuntu_aot_index_less, w_index_less, [], |f| f.ret1((rd64(f.arg(0)) < rd64(f.arg(1))) as u64);
    obuntu_aot_index_less_or, w_index_less_or, [], |f| f.ret1((rd64(f.arg(0)) <= rd64(f.arg(1))) as u64);
    obuntu_aot_index_more, w_index_more, [], |f| f.ret1((rd64(f.arg(0)) > rd64(f.arg(1))) as u64);
    obuntu_aot_index_more_or, w_index_more_or, [], |f| f.ret1((rd64(f.arg(0)) >= rd64(f.arg(1))) as u64);

    // --- IndexSet.RangeView: its runs, by position
    obuntu_aot_runs_iterate, r_iterate, ["8IndexSetV9RangeViewV12makeIterators08IndexingG0VyAEGyF"], |f| {
        wr64(f.indirect, retain(rd64(f.self_)));
        wr64(f.indirect + 8, 0);
    };
    obuntu_aot_runs_before, r_before, [], |f| wr64(f.indirect, rd64(f.arg(0)) - 1);
    obuntu_aot_runs_form_before, r_form_before, [], |f| wr64(f.arg(0), rd64(f.arg(0)) - 1);
    obuntu_aot_runs_iterator, r_iterator, [], |f| {
        wr64(f.indirect, rd64(f.self_));
        wr64(f.indirect + 8, 0);
    };
    obuntu_aot_runs_start, r_start, [], |f| wr64(f.indirect, 0);
    obuntu_aot_runs_end, r_end, [], |f| wr64(f.indirect, indexes(f.self_, |s| s.ranges().count()) as u64);
    obuntu_aot_runs_count, r_count, [], |f| f.ret1(indexes(f.self_, |s| s.ranges().count()) as u64);
    obuntu_aot_runs_is_empty, r_is_empty, [], |f| f.ret1(indexes(f.self_, |s| s.ranges().next().is_none()) as u64);
    obuntu_aot_runs_read, r_read, [], |f| {
        let run = indexes(f.self_, |s| s.ranges().nth(rd64(f.arg(1)) as usize));
        let (a, b) = run.unwrap_or_else(|| fatal("Index out of range of an IndexSet's ranges"));
        wr64(f.arg(0), a as u64);
        wr64(f.arg(0) + 8, b as u64);
        f.ret2(done as *const () as u64, f.arg(0));
    };

    // --- IndexingIterator<C>.next(): self = { elements, position }, arg0 = Self
    obuntu_aot_indexing_next, n_next, [], |f| {
        let c = generic_arg(f.arg(0), 0);
        let table = conforms(c, known_protocol("Sl"));
        let index = index_type(c, table);
        let element = element_type(c);
        let witness = |name: &str| rd64(table + 8 * slot(name) as u64);
        let (elements, position) = (f.self_, f.self_ + position_offset(c, index));
        let last = alloc(size_of(index), align_mask_of(index));
        call(witness("_$sSl8endIndex0B0QzvgTq"), elements, last, &[c, table]);
        let over = crate::container_eq::equal(index, conforms(index, known_protocol("SQ")), position, last);
        destroy(index, last);
        dealloc(last);
        if !over {
            let mut buffer = [0u64; 4];
            let b = buffer.as_mut_ptr() as u64;
            let r = call(witness("_$sSly7ElementQz5IndexQzcirTq"), elements, 0, &[b, position, c, table]);
            init_copy(element, f.indirect, r.ints[1]);
            call(r.ints[0], 0, 0, &[b, 0]);
            call(witness("_$sSl9formIndex5aftery0B0Qzz_tFTq"), elements, 0, &[position, c, table]);
        }
        store_nil(element, f.indirect, over);
    };
}

/// How many indexes of a set are from `a` up to `b`.
fn count_in(set: u64, a: u64, b: u64) -> u64 {
    indexes(set, |s| s.ranges().map(|(from, to)| to.min(b as usize).saturating_sub(from.max(a as usize))).sum::<usize>()) as u64
}
/// A type a conformance gives; `first` is the protocol's first requirement.
fn associated(ty: u64, table: u64, name: &str, first: &str) -> u64 {
    let [of, base] = [name, first].map(|n| crate::stdlib_collections::requirement(n));
    metadata::swift_getAssociatedTypeWitness(0, table as _, ty as _, (base - 8) as _, of as _).value as u64
}
fn index_type(c: u64, table: u64) -> u64 {
    associated(c, table, "_$s5IndexSlTl", "_$sSlSTTb")
}
fn element_type(c: u64) -> u64 {
    associated(c, conforms(c, known_protocol("ST")), "_$s7ElementSTTl", "_$sST8IteratorST_StTn")
}
fn position_offset(c: u64, index: u64) -> u64 {
    let mask = align_mask_of(index);
    ((size_of(c) + mask) & !mask) as u64
}

/// The descriptor of `IndexingIterator`, which goes through a collection by its indexes.
fn indexing_iterator() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        fn build(desc: *const c_void, key: &[usize]) -> *const c_void {
            let c = key[0] as u64;
            let table = key.get(1).copied().filter(|t| *t != 0).unwrap_or_else(|| conforms(c, known_protocol("Sl")) as usize);
            crate::tuple_meta::host_struct_metadata(desc, key, &[key[0], index_type(c, table as u64) as usize])
        }
        let swift = crate::gtype::module_descriptor("Swift");
        let d = crate::gtype::struct_descriptor(swift, "IndexingIterator", 1, &[(0, known_protocol("Sl"))], 2, build);
        metadata::register_host_generic_name("s16IndexingIteratorV", d as *const c_void);
        d
    })
}
extern "C" fn m_iterator(_request: usize, c: usize, table: usize) -> MetadataResponse {
    crate::gtype::access(indexing_iterator(), [c, table, 0])
}
fn iterator_of(c: u64) -> u64 {
    crate::gtype::instantiate(indexing_iterator(), &[c])
}

impl Members for Characters {
    const SIZE: u64 = 4;
    fn at(p: u64) -> Self {
        set_at(p)
    }
    fn put(self, p: u64) {
        wr64(p, retain(charset::new_character_set(self) as u64));
    }
    fn one(c: u64) -> Self {
        Characters::of_range(c as usize, c as usize + 1)
    }
    fn has(&self, c: u64) -> bool {
        self.contains(c as u32)
    }
    fn with(&self, other: &Self) -> Self {
        self.union(other)
    }
    fn without(&self, other: &Self) -> Self {
        self.subtracting(other)
    }
    fn is_none(&self) -> bool {
        self.is_empty()
    }
}
impl Members for Indexes {
    const SIZE: u64 = 8;
    fn at(p: u64) -> Self {
        index_set(rd64(p) as *mut c_void)
    }
    fn put(self, p: u64) {
        wr64(p, retain(new_index_set(self) as u64));
    }
    fn one(i: u64) -> Self {
        let mut s = Indexes::default();
        s.insert(i as usize, i as usize + 1);
        s
    }
    fn has(&self, i: u64) -> bool {
        self.contains(i as usize, i as usize + 1)
    }
    fn with(&self, other: &Self) -> Self {
        let mut s = self.clone();
        other.ranges().for_each(|(a, b)| s.insert(a, b));
        s
    }
    fn without(&self, other: &Self) -> Self {
        let mut s = self.clone();
        other.ranges().for_each(|(a, b)| s.remove(a, b));
        s
    }
    fn is_none(&self) -> bool {
        self.count() == 0
    }
}
crate::members_entries!(Characters, "s7UnicodeO6ScalarV", characters_algebra, characters_literal, [
    0 obuntu_aot_ca_0, 1 obuntu_aot_ca_1, 2 obuntu_aot_ca_2, 3 obuntu_aot_ca_3, 4 obuntu_aot_ca_4, 5 obuntu_aot_ca_5, 6 obuntu_aot_ca_6, 7 obuntu_aot_ca_7, 8 obuntu_aot_ca_8,
    9 obuntu_aot_ca_9, 10 obuntu_aot_ca_10, 11 obuntu_aot_ca_11, 12 obuntu_aot_ca_12, 13 obuntu_aot_ca_13, 14 obuntu_aot_ca_14, 15 obuntu_aot_ca_15, 16 obuntu_aot_ca_16, 17 obuntu_aot_ca_17
], obuntu_aot_ca_literal);
crate::members_entries!(Indexes, "Si", indexes_algebra, indexes_literal, [
    0 obuntu_aot_ia_0, 1 obuntu_aot_ia_1, 2 obuntu_aot_ia_2, 3 obuntu_aot_ia_3, 4 obuntu_aot_ia_4, 5 obuntu_aot_ia_5, 6 obuntu_aot_ia_6, 7 obuntu_aot_ia_7, 8 obuntu_aot_ia_8,
    9 obuntu_aot_ia_9, 10 obuntu_aot_ia_10, 11 obuntu_aot_ia_11, 12 obuntu_aot_ia_12, 13 obuntu_aot_ia_13, 14 obuntu_aot_ia_14, 15 obuntu_aot_ia_15, 16 obuntu_aot_ia_16, 17 obuntu_aot_ia_17
], obuntu_aot_ia_literal);

/// `SetAlgebra` for the two, once there is such a protocol.
pub fn register_algebra(syms: &mut HashMap<&'static str, usize>) {
    let names = ["10Foundation12CharacterSetVs0C7AlgebraAAMc", "10Foundation12CharacterSetVs25ExpressibleByArrayLiteralAAMc"];
    register_members(syms, CHARACTERS, names, characters_algebra, characters_literal);
    let names = ["10Foundation8IndexSetVs0C7AlgebraAAMc", "10Foundation8IndexSetVs25ExpressibleByArrayLiteralAAMc"];
    register_members(syms, INDEXES, names, indexes_algebra, indexes_literal);
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    use crate::swift_entry_addr as addr;
    obuntu_abi_foundation::init_foundation_classes();
    register_functions(syms);
    let t = types();
    let mut put = |name: &str, value: u64| {
        syms.insert(format!("_$s{name}").leak(), value as usize);
    };
    for (stem, ty, accessor) in [
        ("10Foundation8IndexSetV0B0V", t.index, m_index as *const () as u64),
        ("10Foundation8IndexSetV9RangeViewV", t.ranges, m_ranges as *const () as u64),
    ] {
        put(&format!("{stem}Ma"), accessor);
        put(&format!("{stem}Mn"), descriptor_of(ty));
        put(&format!("{stem}N"), ty);
    }
    put("s16IndexingIteratorVMa", m_iterator as *const () as u64);
    put("s16IndexingIteratorVMn", indexing_iterator());

    let equal = |_| vec![(1, addr!(obuntu_aot_sets_equal) as u64)];
    for stem in [CHARACTERS, INDEXES, PATH] {
        let d = descriptor_of(known_type(stem));
        put(&format!("{stem}SQAAMc"), conformance::define(d, known_protocol("SQ"), None, equal));
        let hashable = conformance::define(d, known_protocol("SH"), None, |ty| {
            let into = if ty == known_type(PATH) { addr!(obuntu_aot_path_hash) } else { addr!(obuntu_aot_sets_hash_into) };
            vec![
                (1, conforms(ty, known_protocol("SQ"))),
                (2, addr!(obuntu_aot_sets_hash_value) as u64),
                (3, into as u64),
                (4, addr!(obuntu_aot_sets_raw_hash) as u64),
            ]
        });
        put(&format!("{stem}SHAAMc"), hashable);
        let described = conformance::define(d, known_protocol("s23CustomStringConvertibleP"), None, |ty| {
            vec![(1, if ty == known_type(PATH) { addr!(obuntu_aot_path_text) } else { addr!(obuntu_aot_sets_description) } as u64)]
        });
        put(&format!("{stem}s23CustomStringConvertibleAAMc"), described);
    }
    let path_order = conformance::define(descriptor_of(known_type(PATH)), known_protocol("SL"), None, |ty| {
        let own = [addr!(obuntu_aot_path_less), addr!(obuntu_aot_path_less_or), addr!(obuntu_aot_path_more_or), addr!(obuntu_aot_path_more)];
        [conforms(ty, known_protocol("SQ"))].into_iter().chain(own.map(|a| a as u64)).enumerate().map(|(i, w)| (i + 1, w)).collect()
    });
    put("10Foundation9IndexPathVSLAAMc", path_order);

    let index = descriptor_of(t.index);
    put("10Foundation8IndexSetV0B0VSQAAMc", conformance::define(index, known_protocol("SQ"), None, |_| vec![(1, addr!(obuntu_aot_index_equal) as u64)]));
    let index_order = conformance::define(index, known_protocol("SL"), None, |ty| {
        let own = [addr!(obuntu_aot_index_less), addr!(obuntu_aot_index_less_or), addr!(obuntu_aot_index_more_or), addr!(obuntu_aot_index_more)];
        [conforms(ty, known_protocol("SQ"))].into_iter().chain(own.map(|a| a as u64)).enumerate().map(|(i, w)| (i + 1, w)).collect()
    });
    put("10Foundation8IndexSetV0B0VSLAAMc", index_order);

    let next = conformance::define(indexing_iterator(), known_protocol("St"), None, |ty| {
        let element = element_type(generic_arg(ty, 0));
        vec![(slot("_$s7ElementStTl"), element), (slot("_$sSt4next7ElementQzSgyFTq"), addr!(obuntu_aot_indexing_next) as u64)]
    });
    put("s16IndexingIteratorVyxGStsMc", next);
    put("s16IndexingIteratorV4next7ElementQzSgyF", addr!(obuntu_aot_indexing_next) as u64);

    // Sequence and Collection: what differs between the indexes and their runs is given apart.
    fn sequence(ty: u64, make: usize, count: usize) -> Vec<(usize, u64)> {
        let iterator = iterator_of(ty);
        vec![
            (slot("_$s8IteratorSTTl"), iterator),
            (slot("_$sST8IteratorST_StTn"), conforms(iterator, known_protocol("St"))),
            (slot("_$sST12makeIterator0B0QzyFTq"), make as u64),
            (slot("_$sST19underestimatedCountSivgTq"), count as u64),
        ]
    }
    let set = descriptor_of(known_type(INDEXES));
    let runs = descriptor_of(t.ranges);
    // Each table's types are there before the rest, which is found through them.
    let set_collection = conformance::define_in_steps(set, known_protocol("Sl"), |_| vec![(slot("_$s5IndexSlTl"), types().index)], |ty| {
        let of = |name: &str, a: usize| (slot(name), a as u64);
        vec![
            (slot("_$sSlSTTb"), conforms(ty, known_protocol("ST"))),
            (slot("_$sSl5IndexSl_SLTn"), conforms(types().index, known_protocol("SL"))),
            of("_$sSl10startIndex0B0QzvgTq", addr!(obuntu_aot_iset_start)),
            of("_$sSl8endIndex0B0QzvgTq", addr!(obuntu_aot_iset_end)),
            of("_$sSly7ElementQz5IndexQzcirTq", addr!(obuntu_aot_iset_read)),
            of("_$sSl7isEmptySbvgTq", addr!(obuntu_aot_iset_is_empty)),
            of("_$sSl5countSivgTq", addr!(obuntu_aot_iset_count)),
            of("_$sSl5index5after5IndexQzAD_tFTq", addr!(obuntu_aot_iset_after)),
            of("_$sSl9formIndex5aftery0B0Qzz_tFTq", addr!(obuntu_aot_iset_form_after)),
            of("_$sSl8distance4from2toSi5IndexQz_AEtFTq", addr!(obuntu_aot_iset_distance)),
            of("_$sSl5index_8offsetBy5IndexQzAD_SitFTq", addr!(obuntu_aot_iset_offset)),
            of("_$sSl5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtFTq", addr!(obuntu_aot_iset_offset_limited)),
        ]
    });
    put("10Foundation8IndexSetVSlAAMc", set_collection);
    let run_collection = conformance::define_in_steps(runs, known_protocol("Sl"), |_| vec![(slot("_$s5IndexSlTl"), known_type("Si"))], |ty| {
        let of = |name: &str, a: usize| (slot(name), a as u64);
        vec![
            (slot("_$sSlSTTb"), conforms(ty, known_protocol("ST"))),
            (slot("_$sSl5IndexSl_SLTn"), conforms(known_type("Si"), known_protocol("SL"))),
            of("_$sSl10startIndex0B0QzvgTq", addr!(obuntu_aot_runs_start)),
            of("_$sSl8endIndex0B0QzvgTq", addr!(obuntu_aot_runs_end)),
            of("_$sSly7ElementQz5IndexQzcirTq", addr!(obuntu_aot_runs_read)),
            of("_$sSl7isEmptySbvgTq", addr!(obuntu_aot_runs_is_empty)),
            of("_$sSl5countSivgTq", addr!(obuntu_aot_runs_count)),
            of("_$sSl5index5after5IndexQzAD_tFTq", addr!(obuntu_aot_arr_after)),
            of("_$sSl9formIndex5aftery0B0Qzz_tFTq", addr!(obuntu_aot_arr_form_after)),
            of("_$sSl8distance4from2toSi5IndexQz_AEtFTq", addr!(obuntu_aot_arr_distance)),
            of("_$sSl5index_8offsetBy5IndexQzAD_SitFTq", addr!(obuntu_aot_arr_offset)),
            of("_$sSl5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtFTq", addr!(obuntu_aot_arr_offset_limited)),
        ]
    });
    put("10Foundation8IndexSetV9RangeViewVSlAAMc", run_collection);
    let set_sequence = conformance::define_in_steps(set, known_protocol("ST"), |_| vec![(slot("_$s7ElementSTTl"), known_type("Si"))], |ty| {
        sequence(ty, addr!(obuntu_aot_iset_take_iterator), addr!(obuntu_aot_iset_count))
    });
    put("10Foundation8IndexSetVSTAAMc", set_sequence);
    let run_sequence = conformance::define_in_steps(runs, known_protocol("ST"), |_| vec![(slot("_$s7ElementSTTl"), crate::ranges::range_of(known_type("Si")))], |ty| {
        sequence(ty, addr!(obuntu_aot_runs_iterator), addr!(obuntu_aot_runs_count))
    });
    put("10Foundation8IndexSetV9RangeViewVSTAAMc", run_sequence);
    let runs_two_ways = conformance::define(runs, known_protocol("SK"), None, |ty| {
        vec![
            (slot("_$sSKSlTb"), conforms(ty, known_protocol("Sl"))),
            (slot("_$sSK5index6before5IndexQzAD_tFTq"), addr!(obuntu_aot_runs_before) as u64),
            (slot("_$sSK9formIndex6beforey0B0Qzz_tFTq"), addr!(obuntu_aot_runs_form_before) as u64),
        ]
    });
    put("10Foundation8IndexSetV9RangeViewVSKAAMc", runs_two_ways);
    let two_ways = conformance::define(set, known_protocol("SK"), None, |ty| {
        vec![
            (slot("_$sSKSlTb"), conforms(ty, known_protocol("Sl"))),
            (slot("_$sSK5index6before5IndexQzAD_tFTq"), addr!(obuntu_aot_iset_before) as u64),
            (slot("_$sSK9formIndex6beforey0B0Qzz_tFTq"), addr!(obuntu_aot_iset_form_before) as u64),
        ]
    });
    put("10Foundation8IndexSetVSKAAMc", two_ways);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stdlib::SwiftString;

    fn functions() -> HashMap<&'static str, usize> {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        syms
    }
    fn value() -> u64 {
        Box::leak(Box::new([0u64; 4])).as_mut_ptr() as u64
    }
    fn text(t: &str) -> [u64; 2] {
        let s = SwiftString::from_bytes(t.as_bytes());
        [s.count_and_flags, s.object]
    }

    #[test]
    fn character_sets_are_values() {
        let syms = functions();
        let f = |name: &str| syms[format!("_$s10Foundation12CharacterSetV{name}").as_str()] as u64;
        let (digits, kept, all) = (value(), value(), value());
        call(f("13decimalDigitsACvgZ"), 0, digits, &[]);
        init_copy(known_type(CHARACTERS), kept, digits);
        call(f("6insert12charactersInySS_tF"), digits, 0, &text("xyz"));
        let has = |set: u64, c: char| call(f("8containsySbs7UnicodeO6ScalarVF"), set, 0, &[c as u64]).ints[0] & 1 == 1;
        assert!(has(digits, 'x') && has(digits, '7') && !has(kept, 'x'));
        let r = call(f("6insertySb8inserted_s7UnicodeO6ScalarV17memberAfterInserttAIF"), digits, 0, &['q' as u64]).ints[0];
        assert_eq!((r & 1, r >> 32), (1, 'q' as u64));
        assert_eq!(call(f("6removeys7UnicodeO6ScalarVSgAHF"), digits, 0, &['Q' as u64]).ints[0] >> 32 & 1, 1);
        call(f("11subtractingyA2CF"), digits, all, &[kept]);
        assert!(has(all, 'q') && !has(all, '7'));
        call(f("12charactersInACSNys7UnicodeO6ScalarVG_tcfC"), 0, all, &['a' as u64 | ('f' as u64) << 32]);
        assert!(has(all, 'f') && !has(all, 'g'));

        let encode = syms["_$sSy10FoundationE21addingPercentEncoding21withAllowedCharactersSSSgAA12CharacterSetV_tF"] as u64;
        call(f("14urlHostAllowedACvgZ"), 0, all, &[]);
        let own = text("a b/é");
        let r = call(encode, own.as_ptr() as u64, 0, &[all, known_type("SS"), 0]);
        assert_eq!(SwiftString { count_and_flags: r.ints[0], object: r.ints[1] }.to_utf8_string(), "a%20b%2F%C3%A9");

        // The same of a part of a string, " b" in "é b!".
        let whole = text("é b!");
        let part = [2 << 16 | 1, 4 << 16 | 1, whole[0], whole[1]];
        call(f("22whitespacesAndNewlinesACvgZ"), 0, all, &[]);
        let trim = syms["_$sSy10FoundationE18trimmingCharacters2inSSAA12CharacterSetV_tF"] as u64;
        let r = call(trim, part.as_ptr() as u64, 0, &[all, known_type("Ss"), 0]);
        assert_eq!(SwiftString { count_and_flags: r.ints[0], object: r.ints[1] }.to_utf8_string(), "b");
    }

    #[test]
    fn index_sets_change_and_are_gone_through() {
        let syms = functions();
        let f = |name: &str| syms[format!("_$s10Foundation8IndexSetV{name}").as_str()] as u64;
        let (set, kept) = (value(), value());
        call(f("10integersInACSnySiG_tcfC"), 0, set, &[2, 5]);
        init_copy(known_type(INDEXES), kept, set);
        call(f("6insertySb8inserted_Si17memberAfterInserttSiF"), set, 0, &[9]);
        call(f("6removeySiSgSiF"), set, 0, &[3]);
        let count = |s| call(f("5countSivg"), s, 0, &[]).ints[0];
        assert_eq!((count(set), count(kept)), (3, 3));
        assert_eq!(call(f("4lastSiSgvg"), set, 0, &[]).ints[..2], [9, 0]);
        assert_eq!(call(f("2eeoiySbAC_ACtFZ"), 0, 0, &[set, kept]).ints[0] & 1, 0);

        let all = |collection: u64, elements: u64, words: usize| {
            let sequence = conforms(collection, known_protocol("ST"));
            let made = value();
            let own = value();
            init_copy(collection, own, elements);
            call(rd64(sequence + 8 * slot("_$sST12makeIterator0B0QzyFTq") as u64), own, made, &[collection, sequence]);
            let iterator = iterator_of(collection);
            let next = rd64(conforms(iterator, known_protocol("St")) + 8 * slot("_$sSt4next7ElementQzSgyFTq") as u64);
            let element = element_type(collection);
            let (out, mut found) = (value(), vec![]);
            loop {
                call(next, made, out, &[iterator]);
                if is_nil(element, out) {
                    destroy(iterator, made);
                    return found;
                }
                found.extend((0..words as u64).map(|i| rd64(out + 8 * i)));
            }
        };
        assert_eq!(all(known_type(INDEXES), set, 1), [2, 4, 9]);
        let runs = value();
        call(f("9rangeViewAC05RangeE0Vvg"), set, runs, &[]);
        assert_eq!(all(types().ranges, runs, 2), [2, 3, 4, 5, 9, 10]);
        // As a `SetAlgebra`: `[7, 1]`, then what both it and another have.
        let wt = conforms(known_type(INDEXES), known_protocol("s10SetAlgebraP"));
        let array = crate::stdlib::swift_allocate_uninitialized_array(2, known_type("Si") as *const c_void);
        wr64(array.elem_ptr as u64, 7);
        wr64(array.elem_ptr as u64 + 8, 1);
        let (made, both) = (value(), value());
        let algebra = |name: &str| syms[format!("_$ss10SetAlgebraP{name}").as_str()] as u64;
        call(syms["_$ss10SetAlgebraPsE12arrayLiteralx7ElementQzd_tcfC"] as u64, 0, made, &[array.array_storage as u64, known_type(INDEXES), wt]);
        assert_eq!(all(known_type(INDEXES), made, 1), [1, 7]);
        let more = value();
        call(f("10integersInACSnySiG_tcfC"), 0, more, &[4, 9]);
        call(algebra("12intersectionyxxFTj"), made, both, &[more, known_type(INDEXES), wt]);
        assert_eq!(all(known_type(INDEXES), both, 1), [7]);
        // The table is the same whichever way it is first asked for.
        let collection = conforms(known_type(INDEXES), known_protocol("Sl"));
        assert_eq!(rd64(collection + 8 * slot("_$sSlSTTb") as u64), conforms(known_type(INDEXES), known_protocol("ST")));
    }

    #[test]
    fn index_paths_have_sections_and_items() {
        let syms = functions();
        let f = |name: &str| syms[format!("_$s10Foundation9IndexPathV{name}").as_str()] as u64;
        let (a, b) = (value(), value());
        call(f("6AppKitE4item7sectionACSi_SitcfC"), 0, a, &[7, 1]);
        init_copy(known_type(PATH), b, a);
        let buffer = value();
        let r = call(f("6AppKitE4itemSivM"), b, 0, &[buffer]);
        wr64(r.ints[1], rd64(r.ints[1]) + 1);
        call(r.ints[0], 0, 0, &[buffer, 0]);
        let item = |p| call(f("6AppKitE4itemSivg"), p, 0, &[]).ints[0];
        assert_eq!((item(a), item(b), call(f("6AppKitE7sectionSivg"), b, 0, &[]).ints[0]), (7, 8, 1));
        assert_eq!(call(f("1loiySbAC_ACtFZ"), 0, 0, &[a, b]).ints[0] & 1, 1);
        let r = call(f("16debugDescriptionSSvg"), b, 0, &[]);
        assert_eq!(SwiftString { count_and_flags: r.ints[0], object: r.ints[1] }.to_utf8_string(), "[1, 8]");
    }
}
