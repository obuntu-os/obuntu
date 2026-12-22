//! Protocols of the standard library that only describe: no type of the runtime's own needs
//! them, but apps' types conform to them and generic code asks for them.

use crate::protocol_table::*;
use crate::rt::*;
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

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    table().register_symbols(syms);
}
