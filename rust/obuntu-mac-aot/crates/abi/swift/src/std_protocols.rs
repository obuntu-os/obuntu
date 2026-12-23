//! Protocols of the standard library that only describe: no type of the runtime's own needs
//! them, but apps' types conform to them and generic code asks for them. And `switch` on strings.

use crate::protocol_table::*;
use crate::rt::*;
use crate::stdlib::SwiftString;
use crate::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::sync::OnceLock;

static PROTOCOLS: &[Protocol] = &[
    Protocol {
        name: "CustomPlaygroundDisplayConvertible",
        stem: "s34CustomPlaygroundDisplayConvertible",
        key: "s34CustomPlaygroundDisplayConvertibleP",
        class_bound: false,
        associated: &[],
        requirements: &[("_$ss34CustomPlaygroundDisplayConvertibleP21playgroundDescriptionypvgTq", GETTER, 1)],
    },
    Protocol {
        name: "CaseIterable",
        stem: "s12CaseIterable",
        key: "s12CaseIterableP",
        class_bound: false,
        associated: &["AllCases"],
        requirements: &[
            ("_$s8AllCasess12CaseIterablePTl", TYPE, -1),
            (ALL_CASES_COLLECTION, CONFORMS, -1),
            ("_$ss12CaseIterableP8allCases03AllD0QzvgZTq", STATIC_GETTER, 1),
        ],
    },
];
const ALL_CASES_COLLECTION: &str = "_$ss12CaseIterableP8AllCasesAB_SlTn";

fn table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| {
        let t = Table::new(PROTOCOLS, |_| 0);
        t.set_target(ALL_CASES_COLLECTION, known_protocol("Sl"));
        t
    })
}

/// `_findStringSwitchCase(cases:string:)`: which case of a `switch` a string is, or -1.
/// arg0 = `[StaticString]`, arg1-2 = the string. The variant with a cache (`arg3`, which only
/// makes it faster) gives the same answers.
extern "C" fn b_string_case(f: &mut SwiftFrame) {
    let text = SwiftString { count_and_flags: f.arg(1), object: f.arg(2) }.to_utf8_string();
    let (cases, count) = (f.arg(0) + 32, rd64(f.arg(0) + 16));
    // A static string: where its text is (or its one character), its length, flags.
    let is = |i: &u64| {
        let c = cases + 24 * i;
        if rd8(c + 16) & 1 != 0 {
            return char::from_u32(rd32(c)).is_some_and(|c| text.chars().eq([c]));
        }
        let bytes = unsafe { std::slice::from_raw_parts(rd64(c) as *const u8, rd64(c + 8) as usize) };
        // Swift strings are equal when they are canonically equivalent, which bytes that are
        // the same always are.
        let same = |other| crate::hasher::canonical(&text) == crate::hasher::canonical(other);
        text.as_bytes() == bytes || !(text.is_ascii() && bytes.is_ascii()) && std::str::from_utf8(bytes).is_ok_and(same)
    };
    f.ret1((0..count).find(is).map_or(u64::MAX, |i| i));
}
crate::swift_entry!(obuntu_aot_string_switch_case, b_string_case);

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    table().register_symbols(syms);
    let case = crate::swift_entry_addr!(obuntu_aot_string_switch_case);
    syms.insert("_$ss21_findStringSwitchCase5cases6stringSiSays06StaticB0VG_SStF", case);
    syms.insert("_$ss30_findStringSwitchCaseWithCache5cases6string5cacheSiSays06StaticB0VG_SSs07_OpaquebcF0VztF", case);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_find_the_case_of_a_string() {
        let cases: [&str; 3] = ["first", "zweites \u{fc}", "x"];
        let mut words = vec![0u64; 4 + 3 * 3];
        words[2] = 3;
        for (i, c) in cases.iter().enumerate() {
            words[4 + 3 * i] = c.as_ptr() as u64;
            words[5 + 3 * i] = c.len() as u64;
        }
        // The last one is a single character.
        words[10] = 'x' as u64;
        words[12] = 1;
        let find = |t: &str| {
            let s = SwiftString::from_bytes(t.as_bytes());
            call(crate::swift_entry_addr!(obuntu_aot_string_switch_case) as u64, 0, 0, &[words.as_ptr() as u64, s.count_and_flags, s.object]).ints[0] as i64
        };
        assert_eq!([find("first"), find("zweites u\u{308}"), find("x"), find("firs"), find("")], [0, 1, 2, -1, -1]);
    }
}
