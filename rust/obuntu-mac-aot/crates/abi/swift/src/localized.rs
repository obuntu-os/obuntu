//! `String(localized:)` and what it is given: a text to look up in the app's own language tables,
//! with the values that go into it.
//!
//! A `LocalizationValue` is kept as one string: its key, then each value after a mark, with a
//! letter for its kind.

use crate::rt::{self, known_type, rd64, wr64};
use crate::stdlib::SwiftString;
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::variadic::VaArgs;
use std::collections::HashMap;

const MARK: char = '\u{1}';

fn read(p: u64) -> String {
    if p < 0x1000 { String::new() } else { SwiftString { count_and_flags: rd64(p), object: rd64(p + 8) }.to_utf8_string() }
}
fn write(p: u64, s: &str) {
    let s = SwiftString::from_bytes(s.as_bytes());
    wr64(p, s.count_and_flags);
    wr64(p + 8, s.object);
}
fn string_arg(f: &SwiftFrame, i: usize) -> String {
    SwiftString { count_and_flags: f.arg(i), object: f.arg(i + 1) }.to_utf8_string()
}
/// `String?` in two words: no object means there is none.
fn maybe_string(f: &SwiftFrame, i: usize) -> Option<String> {
    (f.arg(i + 1) != 0).then(|| string_arg(f, i))
}
fn give(f: &mut SwiftFrame, s: &str) {
    let s = SwiftString::from_bytes(s.as_bytes());
    f.ret2(s.count_and_flags, s.object);
}
/// A `StaticString`: a pointer and a length, or one letter in place of the pointer.
fn static_string(f: &SwiftFrame, i: usize) -> String {
    const IS_LETTER: u64 = 1;
    if f.arg(i + 2) & IS_LETTER != 0 {
        return char::from_u32(f.arg(i) as u32).map(String::from).unwrap_or_default();
    }
    // SAFETY: a literal in the app.
    let bytes = unsafe { std::slice::from_raw_parts(f.arg(i) as *const u8, f.arg(i + 1) as usize) };
    String::from_utf8_lossy(bytes).into_owned()
}

// ---------------------------------------------------------------- Looking up

/// The words for a key in a bundle's tables, or else `usual`, with the values put in.
fn resolve(key: &str, usual: &str, values: &[&str], table: Option<&str>, bundle: Id) -> String {
    pooled(|| {
        const NONE: &str = "\u{1}none";
        let bundle = if bundle.is_null() { send(class("NSBundle"), "mainBundle", &[]) } else { bundle };
        let found = string(send(bundle, "localizedStringForKey:value:table:", &[text(key) as usize, text(NONE) as usize, table.map_or(NIL, text) as usize]));
        let words = found.filter(|f| f != NONE).unwrap_or_else(|| usual.to_owned());
        // A text without values is as it is, percent signs and all.
        if values.is_empty() {
            return words;
        }
        let slots: Vec<u64> = values.iter().map(|v| {
            let (kind, v) = v.split_at(1);
            match kind {
                "i" => v.parse::<i64>().unwrap_or(0) as u64,
                "u" => v.parse::<u64>().unwrap_or(0),
                "d" => v.parse::<f64>().unwrap_or(0.0).to_bits(),
                _ => text(v) as u64,
            }
        }).collect();
        let locale = obuntu_abi_foundation::format::separators(&obuntu_abi_foundation::system::current_locale_identifier());
        obuntu_abi_foundation::format::format(&words, &mut VaArgs::in_slots(slots.as_ptr()), Some(locale))
    })
}
/// The words of a localization value, by its own key or by another.
fn resolve_value(key: Option<&str>, value: &str, table: Option<&str>, bundle: Id) -> String {
    let mut parts = value.split(MARK);
    let usual = parts.next().unwrap_or_default();
    resolve(key.unwrap_or(usual), usual, &parts.collect::<Vec<_>>(), table, bundle)
}

// ---------------------------------------------------------------- Putting a value together

extern "C" fn b_begin(f: &mut SwiftFrame) {
    write(f.indirect, "");
}
/// The text so far, in which a value has its place among the words and itself at the end.
fn append(f: &SwiftFrame, words: &str, value: Option<(char, &str)>) {
    let all = read(f.self_);
    let (key, values) = all.find(MARK).map_or((all.as_str(), ""), |i| all.split_at(i));
    let mut new = format!("{key}{words}{values}");
    if let Some((kind, v)) = value {
        new.push(MARK);
        new.push(kind);
        new.push_str(v);
    }
    write(f.self_, &new);
}
extern "C" fn b_words(f: &mut SwiftFrame) {
    append(f, &string_arg(f, 0).replace('%', "%%"), None);
}
extern "C" fn b_string(f: &mut SwiftFrame) {
    append(f, "%@", Some(('s', &string_arg(f, 0))));
}
/// `appendInterpolation(_: T, specifier: String)`.
extern "C" fn b_specified(f: &mut SwiftFrame) {
    let (p, specifier, ty) = (f.arg(0), string_arg(f, 1), f.arg(3));
    let is = |keys: &[&str]| keys.iter().any(|k| known_type(k) == ty);
    let (kind, v, usual) = if is(&["Si", "s5Int64V"]) {
        ('i', (rd64(p) as i64).to_string(), "%lld")
    } else if is(&["Su", "s6UInt64V"]) {
        ('u', rd64(p).to_string(), "%llu")
    } else if is(&["s5Int32V"]) {
        ('i', (rt::rd32(p) as i32).to_string(), "%d")
    } else if is(&["s6UInt32V"]) {
        ('u', rt::rd32(p).to_string(), "%u")
    } else if is(&["s4Int8V"]) {
        ('i', (rt::rd8(p) as i8).to_string(), "%d")
    } else if is(&["s5UInt8V"]) {
        ('u', rt::rd8(p).to_string(), "%u")
    } else if is(&["s5Int16V"]) {
        ('i', (rt::rd32(p) as u16 as i16).to_string(), "%d")
    } else if is(&["s6UInt16V"]) {
        ('u', (rt::rd32(p) as u16).to_string(), "%u")
    } else if is(&["Sd", "12CoreGraphics7CGFloatV"]) {
        ('d', f64::from_bits(rd64(p)).to_string(), "%lf")
    } else if is(&["Sf"]) {
        ('d', f32::from_bits(rt::rd32(p)).to_string(), "%f")
    } else {
        ('s', crate::protocols::describe_value(p, ty, false), "%@")
    };
    append(f, if specifier.is_empty() || kind == 's' { usual } else { &specifier }, Some((kind, &v)));
}
/// `appendInterpolation(_: T, format: F)`: value, style, then the style's type and how it is one.
extern "C" fn b_formatted(f: &mut SwiftFrame) {
    // After the conformance itself: three protocols, the two types, and then `format(_:)`.
    const FORMAT: u64 = 6;
    let (value, style, ty, table) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let r = rt::call(rd64(table + 8 * FORMAT), style, 0, &[value, ty, table]);
    let s = SwiftString { count_and_flags: r.ints[0], object: r.ints[1] };
    append(f, "%@", Some(('s', &s.to_utf8_string())));
}
/// `appendInterpolation(_: T)` of something that has a text resource to say itself with.
extern "C" fn b_resource_of(f: &mut SwiftFrame) {
    const RESOURCE: u64 = 1;
    let (value, ty, table) = (f.arg(0), f.arg(1), f.arg(2));
    let mut out = [0u64; 8];
    rt::call(rd64(table + 8 * RESOURCE), value, out.as_mut_ptr() as u64, &[ty, table]);
    append(f, "%@", Some(('s', &read(out.as_ptr() as u64))));
}
/// A whole value from a literal in two words, or from what was put together, by its address.
extern "C" fn b_from_literal(f: &mut SwiftFrame) {
    write(f.indirect, &string_arg(f, 0));
}
extern "C" fn b_from_parts(f: &mut SwiftFrame) {
    write(f.indirect, &whole(&read(f.arg(0))));
}
/// Without values in it the percent signs of a text are only that.
fn whole(s: &str) -> String {
    if s.contains(MARK) { s.to_owned() } else { s.replace("%%", "%") }
}

// ---------------------------------------------------------------- `String(localized:)` and resources

/// Resolves a `String.LocalizationValue` by address (used by `AttributedString(localized:...)`).
pub(crate) fn resolve_localization_value(val_ptr: u64, table: Option<&str>, bundle: u64) -> String {
    resolve_value(None, &read(val_ptr), table, bundle as Id)
}

/// `String(localized: LocalizationValue, table:bundle:locale:comment:)`.
extern "C" fn b_localized(f: &mut SwiftFrame) {
    let s = resolve_value(None, &read(f.arg(0)), maybe_string(f, 1).as_deref(), f.arg(3) as Id);
    give(f, &s);
}
/// `String(localized: StaticString, defaultValue:table:bundle:locale:comment:)`.
extern "C" fn b_localized_key(f: &mut SwiftFrame) {
    let s = resolve_value(Some(&static_string(f, 0)), &read(f.arg(3)), maybe_string(f, 4).as_deref(), f.arg(6) as Id);
    give(f, &s);
}
// A `LocalizedStringResource` here is its words, looked up when it is made in the app's bundle.
extern "C" fn b_resource_literal(f: &mut SwiftFrame) {
    write(f.indirect, &resolve_value(None, &string_arg(f, 0), None, NIL));
}
extern "C" fn b_resource(f: &mut SwiftFrame) {
    write(f.indirect, &resolve_value(None, &read(f.arg(0)), maybe_string(f, 1).as_deref(), NIL));
}
extern "C" fn b_resource_key(f: &mut SwiftFrame) {
    write(f.indirect, &resolve_value(Some(&static_string(f, 0)), &read(f.arg(3)), maybe_string(f, 4).as_deref(), NIL));
}

// ---------------------------------------------------------------- Letters

fn changed(f: &mut SwiftFrame, message: &str) {
    let s = string(send(text(&crate::string_overlay::read_str_proto(f.self_)), message, &[])).unwrap_or_default();
    give(f, &s);
}
extern "C" fn b_upper(f: &mut SwiftFrame) {
    changed(f, "localizedUppercaseString");
}
extern "C" fn b_lower(f: &mut SwiftFrame) {
    changed(f, "localizedLowercaseString");
}
extern "C" fn b_capitals(f: &mut SwiftFrame) {
    changed(f, "localizedCapitalizedString");
}

crate::swift_entry!(obuntu_aot_lz_begin, b_begin);
crate::swift_entry!(obuntu_aot_lz_words, b_words);
crate::swift_entry!(obuntu_aot_lz_string, b_string);
crate::swift_entry!(obuntu_aot_lz_specified, b_specified);
crate::swift_entry!(obuntu_aot_lz_formatted, b_formatted);
crate::swift_entry!(obuntu_aot_lz_resource_of, b_resource_of);
crate::swift_entry!(obuntu_aot_lz_from_literal, b_from_literal);
crate::swift_entry!(obuntu_aot_lz_from_parts, b_from_parts);
crate::swift_entry!(obuntu_aot_lz_localized, b_localized);
crate::swift_entry!(obuntu_aot_lz_localized_key, b_localized_key);
crate::swift_entry!(obuntu_aot_lz_resource_literal, b_resource_literal);
crate::swift_entry!(obuntu_aot_lz_resource, b_resource);
crate::swift_entry!(obuntu_aot_lz_resource_key, b_resource_key);
crate::swift_entry!(obuntu_aot_lz_upper, b_upper);
crate::swift_entry!(obuntu_aot_lz_lower, b_lower);
crate::swift_entry!(obuntu_aot_lz_capitals, b_capitals);

/// The proofs that numbers may be given with a specifier. Only their being there is asked for.
fn specifiable() -> &'static Vec<(String, usize)> {
    static C: std::sync::OnceLock<Vec<(String, usize)>> = std::sync::OnceLock::new();
    C.get_or_init(|| {
        let protocol = crate::metadata::alloc_protocol_descriptor("_FormatSpecifiable", 0) as u64;
        let types = ["Si", "Su", "Sd", "Sf", "s4Int8V", "s5Int16V", "s5Int32V", "s5Int64V", "s5UInt8V", "s6UInt16V", "s6UInt32V", "s6UInt64V", "12CoreGraphics7CGFloatV"];
        types.iter().flat_map(|ty| {
            let md = known_type(ty);
            let d = crate::conformance::define(rt::descriptor_of(md), protocol, None, |_| Vec::new());
            let name = |end: &str| format!("_$s{ty}10Foundation18_FormatSpecifiableAA{end}");
            [(name("Mc"), d as usize), (name("WP"), rt::conforms(md, protocol) as usize)]
        }).collect()
    })
}

pub fn symbols(syms: &mut HashMap<&'static str, usize>) {
    use crate::swift_entry_addr as addr;
    for (name, at) in specifiable() {
        syms.insert(name, *at);
    }
    syms.extend([
        ("_$sSS10FoundationE17LocalizationValueV13stringLiteralACSS_tcfC", addr!(obuntu_aot_lz_from_literal)),
        ("_$sSS10FoundationE17LocalizationValueVyACSScfC", addr!(obuntu_aot_lz_from_literal)),
        ("_$sSS10FoundationE17LocalizationValueV19stringInterpolationA2C06StringE0V_tcfC", addr!(obuntu_aot_lz_from_parts)),
        ("_$sSS10FoundationE17LocalizationValueV19StringInterpolationV15literalCapacity18interpolationCountAESi_SitcfC", addr!(obuntu_aot_lz_begin)),
        ("_$sSS10FoundationE17LocalizationValueV19StringInterpolationV13appendLiteralyySSF", addr!(obuntu_aot_lz_words)),
        ("_$sSS10FoundationE17LocalizationValueV19StringInterpolationV06appendE0yySSF", addr!(obuntu_aot_lz_string)),
        ("_$sSS10FoundationE17LocalizationValueV19StringInterpolationV06appendE0_9specifieryx_SStAA18_FormatSpecifiableRzlF", addr!(obuntu_aot_lz_specified)),
        ("_$sSS10FoundationE17LocalizationValueV19StringInterpolationV06appendE0_6formatyx_q_t11FormatInputQy_RszAA0H5StyleR_Sy0H6OutputRp_r0_lF", addr!(obuntu_aot_lz_formatted)),
        ("_$sSS10FoundationE17LocalizationValueV19StringInterpolationV06appendE0yyxAA015CustomLocalizedD19ResourceConvertibleRzlF", addr!(obuntu_aot_lz_resource_of)),
        ("_$sSS10FoundationE9localized5table6bundle6locale7commentS2SAAE17LocalizationValueV_SSSgSo8NSBundleCSgAA6LocaleVs12StaticStringVSgtcfC", addr!(obuntu_aot_lz_localized)),
        ("_$sSS10FoundationE9localized12defaultValue5table6bundle6locale7commentSSs12StaticStringV_SSAAE012LocalizationD0VSSSgSo8NSBundleCSgAA6LocaleVAISgtcfC", addr!(obuntu_aot_lz_localized_key)),
        ("_$s10Foundation23LocalizedStringResourceV13stringLiteralACSS_tcfC", addr!(obuntu_aot_lz_resource_literal)),
        ("_$s10Foundation23LocalizedStringResourceV_5table6locale6bundle7commentACSSAAE17LocalizationValueV_SSSgAA6LocaleVAC17BundleDescriptionOs06StaticC0VSgtcfC", addr!(obuntu_aot_lz_resource)),
        ("_$s10Foundation23LocalizedStringResourceV_12defaultValue5table6locale6bundle7commentACs06StaticC0V_SSAAE012LocalizationF0VSSSgAA6LocaleVAC17BundleDescriptionOAJSgtcfC", addr!(obuntu_aot_lz_resource_key)),
        ("_$sSy10FoundationE18localizedUppercaseSSvg", addr!(obuntu_aot_lz_upper)),
        ("_$sSy10FoundationE18localizedLowercaseSSvg", addr!(obuntu_aot_lz_lower)),
        ("_$sSy10FoundationE20localizedCapitalizedSSvg", addr!(obuntu_aot_lz_capitals)),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_strings_keep_letters_beyond_ascii() {
        for (s, tag) in [("café …", 0xa), ("plain", 0xe)] {
            let w = SwiftString::from_bytes(s.as_bytes());
            assert_eq!((w.to_utf8_string().as_str(), w.object >> 60, (w.object >> 56 & 15) as usize), (s, tag, s.len()));
        }
    }

    #[test]
    fn a_value_is_put_together_and_said() {
        obuntu_abi_foundation::init_foundation_classes();
        let mut syms = HashMap::new();
        symbols(&mut syms);
        let part = |end: &str| syms[format!("_$sSS10FoundationE17LocalizationValueV19StringInterpolationV{end}").as_str()] as u64;
        let word = |s: &str| {
            let s = SwiftString::from_bytes(s.as_bytes());
            [s.count_and_flags, s.object]
        };
        let (mut parts, mut value, n) = ([0u64; 2], [0u64; 2], 1234567i64);
        let at = parts.as_mut_ptr() as u64;
        rt::call(part("15literalCapacity18interpolationCountAESi_SitcfC"), 0, at, &[0, 0]);
        rt::call(part("13appendLiteralyySSF"), at, 0, &word("100% of "));
        let spec = word("%lld");
        rt::call(part("06appendE0_9specifieryx_SStAA18_FormatSpecifiableRzlF"), at, 0, &[&n as *const i64 as u64, spec[0], spec[1], known_type("Si"), 0]);
        rt::call(part("13appendLiteralyySSF"), at, 0, &word(" in "));
        rt::call(part("06appendE0yySSF"), at, 0, &word("a folder"));
        assert_eq!(read(at).split(MARK).next(), Some("100%% of %lld in %@"));
        rt::call(syms["_$sSS10FoundationE17LocalizationValueV19stringInterpolationA2C06StringE0V_tcfC"] as u64, 0, value.as_mut_ptr() as u64, &[at]);
        let say = |name: &str, args: &[u64]| {
            let r = rt::call(syms[name] as u64, 0, 0, args);
            SwiftString { count_and_flags: r.ints[0], object: r.ints[1] }.to_utf8_string()
        };
        let localized = "_$sSS10FoundationE9localized5table6bundle6locale7commentS2SAAE17LocalizationValueV_SSSgSo8NSBundleCSgAA6LocaleVs12StaticStringVSgtcfC";
        let said = say(localized, &[value.as_ptr() as u64, 0, 0, 0, 0, 0]);
        assert_eq!(said.replace(|c: char| !c.is_alphanumeric() && !" %".contains(c), ""), "100% of 1234567 in a folder");

        // By a key of its own that no table has: the words it came with.
        let key = "Some.key";
        let by_key = "_$sSS10FoundationE9localized12defaultValue5table6bundle6locale7commentSSs12StaticStringV_SSAAE012LocalizationD0VSSSgSo8NSBundleCSgAA6LocaleVAISgtcfC";
        assert!(say(by_key, &[key.as_ptr() as u64, key.len() as u64, 2, value.as_ptr() as u64, 0, 0, 0, 0]).starts_with("100% of "));
    }
}
