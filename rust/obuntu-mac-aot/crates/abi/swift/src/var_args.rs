//! `CVarArg`: Swift values as arguments of C-style variadic functions, and the functions of
//! Foundation that take them.

use crate::conformance;
use crate::protocol_table::{Protocol, Table, GETTER};
use crate::rt::*;
use crate::stdlib::SwiftString;
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::format::{format, separators, separators_of, Separators};
use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::runtime::objc_autorelease;
use obuntu_abi_objc::variadic::VaArgs;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

const ENCODING: &str = "_$ss7CVarArgP05_cVarB8EncodingSaySiGvgTq";

static PROTOCOLS: &[Protocol] = &[Protocol {
    name: "CVarArg",
    stem: "s7CVarArg",
    key: "s7CVarArgP",
    class_bound: false,
    associated: &[],
    requirements: &[(ENCODING, GETTER, 1)],
}];

fn table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| Table::new(PROTOCOLS, |_| 0))
}

/// How a value of `ty` at `p` is passed: numbers widened as C does, `Float` as a double.
fn number(ty: u64, p: u64) -> u64 {
    let is = |k: &str| ty == known_type(k);
    if is("Sf") {
        return (f32::from_bits(rd32(p)) as f64).to_bits();
    }
    let signed = is("s4Int8V") || is("s5Int16V") || is("s5Int32V");
    match (size_of(ty), signed) {
        (1, true) => rd8(p) as i8 as u64,
        (1, false) => rd8(p) as u64,
        (2, true) => unsafe { *(p as *const i16) as u64 },
        (2, false) => unsafe { *(p as *const u16) as u64 },
        (4, true) => rd32(p) as i32 as u64,
        (4, false) => rd32(p) as u64,
        _ => rd64(p),
    }
}

/// `[Int]` with the one word `v`.
fn encoding(f: &mut SwiftFrame, v: u64) {
    let a = crate::stdlib::swift_allocate_uninitialized_array(1, known_type("Si") as *const c_void);
    wr64(a.elem_ptr as u64, v);
    f.ret1(a.array_storage as u64);
}

// Witnesses: self = &value, arg0 = its type.
extern "C" fn w_number(f: &mut SwiftFrame) {
    encoding(f, number(f.arg(0), f.self_));
}
/// Objects, and values Foundation has objects for: the object, which lives as long as the
/// pool of the caller.
extern "C" fn w_object(f: &mut SwiftFrame) {
    let object = crate::bridge_values::bridge_value_at(f.self_ as *const c_void, f.arg(0) as *const c_void);
    encoding(f, objc_autorelease(object) as u64);
}
crate::swift_entry!(obuntu_aot_cvararg_number, w_number);
crate::swift_entry!(obuntu_aot_cvararg_object, w_object);

/// `(type, how its conformance symbols begin)`.
const NUMBERS: &[(&str, &str)] = &[
    ("Si", "Sis"),
    ("Su", "Sus"),
    ("Sb", "Sbs"),
    ("Sd", "Sds"),
    ("Sf", "Sfs"),
    ("s4Int8V", "s4Int8Vs"),
    ("s5Int16V", "s5Int16Vs"),
    ("s5Int32V", "s5Int32Vs"),
    ("s5Int64V", "s5Int64Vs"),
    ("s5UInt8V", "s5UInt8Vs"),
    ("s6UInt16V", "s6UInt16Vs"),
    ("s6UInt32V", "s6UInt32Vs"),
    ("s6UInt64V", "s6UInt64Vs"),
    ("s13OpaquePointerV", "s13OpaquePointerVs"),
    ("12CoreGraphics7CGFloatV", "12CoreGraphics7CGFloatVs"),
];

fn conformances() -> &'static Vec<(String, u64)> {
    static C: OnceLock<Vec<(String, u64)>> = OnceLock::new();
    C.get_or_init(|| {
        use crate::swift_entry_addr as addr;
        let protocol = table().protocol("CVarArg");
        let slot_is_first = table().slot(ENCODING) == 1;
        assert!(slot_is_first);
        let mut out = Vec::new();
        for &(ty, symbol) in NUMBERS {
            let md = known_type(ty);
            let d = conformance::define(descriptor_of(md), protocol, None, |_| vec![(1, addr!(obuntu_aot_cvararg_number) as u64)]);
            let module = if symbol.starts_with("12CoreGraphics") { "AA" } else { "s" };
            out.push((format!("_$s{symbol}7CVarArg{module}Mc"), d));
            out.push((format!("_$s{symbol}7CVarArg{module}WP"), conforms(md, protocol)));
        }
        for (ty, bound) in [("SP", "SPyxG"), ("Sp", "SpyxG")] {
            let d = descriptor_of(known_type(ty));
            let d = conformance::define(d, protocol, None, |_| vec![(1, addr!(obuntu_aot_cvararg_number) as u64)]);
            out.push((format!("_$s{bound}s7CVarArgsMc"), d));
        }
        let object: conformance::Witnesses = |_| vec![(1, addr!(obuntu_aot_cvararg_object) as u64)];
        for (ty, symbol) in [("SS", "SS"), ("Ss", "Ss"), ("Sa", "Sayx"), ("SD", "SDyxq_"), ("Sh", "Shyx")] {
            let d = conformance::define(descriptor_of(known_type(ty)), protocol, None, object);
            let end = if symbol.contains('y') { "G" } else { "" };
            out.push((format!("_$s{symbol}{end}s7CVarArg10FoundationMc"), d));
        }
        let class = obuntu_abi_objc::runtime::ns_object_class() as u64;
        out.push(("_$sSo8NSObjectCs7CVarArg10ObjectiveCMc".into(), conformance::define(class, protocol, None, object)));
        out
    })
}

/// The arguments in `[any CVarArg]` array `a`, one after the other as C reads them.
pub fn encoded(a: u64) -> Vec<u64> {
    if a == 0 {
        return Vec::new();
    }
    // An existential: 3 words for the value or its box, its type, its witness table.
    let count = rd64(a + 16);
    let mut words = Vec::new();
    for i in 0..count {
        let e = a + 32 + 40 * i;
        let (ty, wt) = (rd64(e + 24), rd64(e + 32));
        let Some((value, _)) = crate::bridge_values::project_opaque_existential(e as *const c_void) else {
            fatal("an argument for a format string has no value");
        };
        let array = call(table().witness(wt, ENCODING), value as u64, 0, &[ty, wt]).ints[0];
        words.extend((0..rd64(array + 16)).map(|i| rd64(array + 32 + 8 * i)));
        release(array);
    }
    words
}

fn formatted(text: &str, arguments: u64, locale: Option<Separators>) -> String {
    let words = encoded(arguments);
    format(text, &mut VaArgs::in_slots(words.as_ptr()), locale)
}
fn string(f: &SwiftFrame, i: usize) -> String {
    SwiftString { count_and_flags: f.arg(i), object: f.arg(i + 1) }.to_utf8_string()
}
fn return_string(f: &mut SwiftFrame, s: &str) {
    let s = SwiftString::from_bytes(s.as_bytes());
    f.ret2(s.count_and_flags, s.object);
}

// String.init(format:_:): arg0-1 = format, arg2 = arguments, which are given away
extern "C" fn b_format(f: &mut SwiftFrame) {
    b_format_shared(f);
    release(f.arg(2));
}
// String.init(format:arguments:): the arguments are lent
extern "C" fn b_format_shared(f: &mut SwiftFrame) {
    let s = formatted(&string(f, 0), f.arg(2), None);
    return_string(f, &s);
}
// String.localizedStringWithFormat(_:_:): the same in the user's locale
extern "C" fn b_localized(f: &mut SwiftFrame) {
    let id = obuntu_abi_foundation::system::current_locale_identifier();
    let s = formatted(&string(f, 0), f.arg(2), Some(separators(&id)));
    return_string(f, &s);
}
// String.init(format:locale:_:) and (format:locale:arguments:): arg2 = &Locale?, arg3 = arguments
extern "C" fn b_format_locale(f: &mut SwiftFrame) {
    let locale = Some(rd64(f.arg(2))).filter(|&l| l != 0).map(|l| separators_of(l as *const c_void));
    let s = formatted(&string(f, 0), f.arg(3), locale);
    release(f.arg(3));
    return_string(f, &s);
}
// NSLog(_:_:)
extern "C" fn b_log(f: &mut SwiftFrame) {
    eprintln!("[NSLog] {}", formatted(&string(f, 0), f.arg(2), None));
}
// NSString.appendingFormat(_:_:): arg0 = format (an NSString), arg1 = arguments, self = receiver
extern "C" fn b_appending(f: &mut SwiftFrame) {
    let own = nsstring_to_string(f.self_ as *const c_void).unwrap_or_default();
    let text = nsstring_to_string(f.arg(0) as *const c_void).unwrap_or_default();
    f.ret1(nsstring_from_str(&(own + &formatted(&text, f.arg(1), None))) as u64);
}
// NSPredicate.init(format:_:): arg0-1 = format, arg2 = arguments (given away)
extern "C" fn b_predicate(f: &mut SwiftFrame) {
    let words = encoded(f.arg(2));
    let p = obuntu_abi_foundation::predicate::predicate_with_format(&string(f, 0), &mut VaArgs::in_slots(words.as_ptr()));
    release(f.arg(2));
    f.ret1(p as u64);
}
crate::swift_entry!(obuntu_aot_predicate_format, b_predicate);
crate::swift_entry!(obuntu_aot_string_format, b_format);
crate::swift_entry!(obuntu_aot_string_format_shared, b_format_shared);
crate::swift_entry!(obuntu_aot_string_localized_format, b_localized);
crate::swift_entry!(obuntu_aot_string_format_locale, b_format_locale);
crate::swift_entry!(obuntu_aot_swift_nslog, b_log);
crate::swift_entry!(obuntu_aot_nsstring_appending_format, b_appending);

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    use crate::swift_entry_addr as addr;
    table().register_symbols(syms);
    for (name, value) in conformances() {
        syms.insert(name, *value as usize);
    }
    syms.extend([
        ("_$sSS10FoundationE6format_S2Sh_s7CVarArg_pdtcfC", addr!(obuntu_aot_string_format)),
        ("_$sSS10FoundationE6format9argumentsS2Sh_Says7CVarArg_pGhtcfC", addr!(obuntu_aot_string_format_shared)),
        ("_$sSS10FoundationE6format6locale_S2Sh_AA6LocaleVSgs7CVarArg_pdtcfC", addr!(obuntu_aot_string_format_locale)),
        ("_$sSS10FoundationE6format6locale9argumentsS2Sh_AA6LocaleVSgSays7CVarArg_pGtcfC", addr!(obuntu_aot_string_format_locale)),
        ("_$sSS10FoundationE25localizedStringWithFormatyS2S_s7CVarArg_pdtFZ", addr!(obuntu_aot_string_localized_format)),
        ("_$sSo11NSPredicateC10FoundationE6format_ABSSh_s7CVarArg_pdtcfC", addr!(obuntu_aot_predicate_format)),
        ("_$s10Foundation5NSLogyySS_s7CVarArg_pdtF", addr!(obuntu_aot_swift_nslog)),
        ("_$sSo8NSStringC10FoundationE15appendingFormatyA2B_s7CVarArg_pdtF", addr!(obuntu_aot_nsstring_appending_format)),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `[any CVarArg]` of values of at most three words, given with their types.
    fn arguments(values: &[(&str, &[u64])]) -> u64 {
        let protocol = known_protocol("s7CVarArgP");
        let any = crate::metadata::swift_getExistentialTypeMetadata(1, std::ptr::null(), 1, &protocol as *const u64 as *const _);
        let a = crate::stdlib::swift_allocate_uninitialized_array(values.len(), any as *const c_void);
        for (i, (ty, words)) in values.iter().enumerate() {
            let e = a.elem_ptr as u64 + 40 * i as u64;
            let ty = known_type(ty);
            words.iter().enumerate().for_each(|(j, &w)| wr64(e + 8 * j as u64, w));
            wr64(e + 24, ty);
            wr64(e + 32, conforms(ty, protocol));
        }
        a.array_storage as u64
    }

    #[test]
    fn swift_values_fill_in_format_strings() {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        let text = SwiftString::from_bytes(b"a longer text than fits in a word");
        let a = arguments(&[
            ("Si", &[-7i64 as u64]),
            ("Sf", &[1.5f32.to_bits() as u64]),
            ("s5UInt8V", &[200]),
            ("SS", &[text.count_and_flags, text.object]),
            ("12CoreGraphics7CGFloatV", &[2.25f64.to_bits()]),
            ("s5Int32V", &[-3i32 as u32 as u64]),
        ]);
        let f = SwiftString::from_bytes(b"%ld %.1f %d %@ %.2f %05d");
        let entry = syms["_$sSS10FoundationE6format_S2Sh_s7CVarArg_pdtcfC"] as u64;
        let r = call(entry, 0, 0, &[f.count_and_flags, f.object, a]);
        let s = SwiftString { count_and_flags: r.ints[0], object: r.ints[1] }.to_utf8_string();
        assert_eq!(s, "-7 1.5 200 a longer text than fits in a word 2.25 -0003");
    }

    #[test]
    fn apps_find_the_conformances_they_import() {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        for s in ["_$ss7CVarArgMp", "_$sSis7CVarArgsWP", "_$ss5Int32Vs7CVarArgsWP", "_$sSSs7CVarArg10FoundationMc",
            "_$sSayxGs7CVarArg10FoundationMc", "_$sSDyxq_Gs7CVarArg10FoundationMc", "_$s12CoreGraphics7CGFloatVs7CVarArgAAMc",
            "_$sSo8NSObjectCs7CVarArg10ObjectiveCMc"] {
            assert!(syms.get(s).is_some_and(|&v| v > 0x1000), "{s}");
        }
    }
}
