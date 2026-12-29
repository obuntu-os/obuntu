//! `isEqual:`, `hash` and `description` of the value classes.

use crate::collections::{nsarray_to_vec, nsdata_to_vec, nsdict_to_pairs};
use crate::payload::{add_method, get_class};
use crate::strings::{nsstring_from_str, nsstring_to_string};
use crate::values::{nsnumber_to_val, NumberVal};
use obuntu_abi_objc::runtime::{objc_autorelease, objc_msgSend, objc_opt_isKindOfClass, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::{c_char, c_void};
use std::hash::{DefaultHasher, Hash, Hasher};

fn is_a(object: *const c_void, class: &str) -> bool {
    !object.is_null() && objc_opt_isKindOfClass(object, get_class(class))
}
fn send(object: *const c_void, selector: &str, argument: *const c_void) -> *mut c_void {
    objc_msgSend(object as *mut c_void, intern_sel(selector), argument as usize, 0, 0, 0)
}
fn new_text(text: &str) -> *mut c_void {
    objc_autorelease(nsstring_from_str(text))
}
fn hash_of(value: impl Hash) -> usize {
    let mut h = DefaultHasher::new();
    value.hash(&mut h);
    h.finish() as usize
}
fn text_of(object: *const c_void, selector: &str) -> String {
    nsstring_to_string(send(object, selector, std::ptr::null())).unwrap_or_default()
}

/// `isEqual:` of a class that has a method to compare with its own kind.
macro_rules! equal_by {
    ($name:ident, $class:literal, $selector:literal) => {
        extern "C-unwind" fn $name(this: *const c_void, _: *const c_char, other: *const c_void) -> bool {
            this == other || is_a(other, $class) && send(this, $selector, other) as usize & 0xff != 0
        }
    };
}
equal_by!(array_equal, "NSArray", "isEqualToArray:");
equal_by!(dictionary_equal, "NSDictionary", "isEqualToDictionary:");
equal_by!(set_equal, "NSSet", "isEqualToSet:");
equal_by!(date_equal, "NSDate", "isEqualToDate:");

extern "C-unwind" fn set_equal_set(this: *const c_void, _: *const c_char, other: *const c_void) -> bool {
    let (a, b) = (members(this), members(other));
    a.len() == b.len() && a.iter().all(|&m| crate::support::asks(other as *mut c_void, "containsObject:", &[m as usize]))
}
extern "C-unwind" fn url_equal(this: *const c_void, _: *const c_char, other: *const c_void) -> bool {
    this == other || is_a(other, "NSURL") && text_of(this, "absoluteString") == text_of(other, "absoluteString")
}
fn members(set: *const c_void) -> Vec<*mut c_void> {
    nsarray_to_vec(send(set, "allObjects", std::ptr::null())).unwrap_or_default()
}

/// Collections that are equal have as many members; those of members that change must not
/// matter, so nothing else goes in.
extern "C-unwind" fn collection_hash(this: *const c_void, _: *const c_char) -> usize {
    send(this, "count", std::ptr::null()) as usize
}
extern "C-unwind" fn url_hash(this: *const c_void, _: *const c_char) -> usize {
    hash_of(text_of(this, "absoluteString"))
}
extern "C-unwind" fn date_hash(this: *const c_void, _: *const c_char) -> usize {
    let seconds = crate::url_date::nsdate_time_interval_since_ref(this).unwrap_or_default();
    // 0 and -0 are the same time.
    hash_of((seconds + 0.0).to_bits())
}
extern "C-unwind" fn uuid_hash(this: *const c_void, _: *const c_char) -> usize {
    hash_of(text_of(this, "UUIDString"))
}
extern "C-unwind" fn data_hash(this: *const c_void, _: *const c_char) -> usize {
    let bytes = nsdata_to_vec(this).unwrap_or_default();
    hash_of(&bytes[..bytes.len().min(80)])
}
/// Numbers that are equal hash alike whatever type they were made from.
extern "C-unwind" fn number_hash(this: *const c_void, _: *const c_char) -> usize {
    match nsnumber_to_val(this) {
        Some(NumberVal::Int(v)) => hash_of(v as i128),
        Some(NumberVal::UInt(v)) => hash_of(v as i128),
        Some(NumberVal::Bool(v)) => hash_of(v as i128),
        Some(NumberVal::Double(v)) if v.fract() == 0.0 && v.abs() < 1e30 => hash_of(v as i128),
        Some(NumberVal::Double(v)) => hash_of(v.to_bits()),
        None => 0,
    }
}

// --- Descriptions ---

/// A string inside a collection: in quotes unless it is a plain word.
fn quoted(s: &str) -> String {
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'/' | b':' | b'.')) {
        return s.to_owned();
    }
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out += "\\\"",
            '\\' => out += "\\\\",
            '\n' => out += "\\n",
            '\t' => out += "\\t",
            '\r' => out += "\\r",
            ' '..='~' => out.push(c),
            _ => c.encode_utf16(&mut [0; 2]).iter().for_each(|u| out += &format!("\\U{u:04x}")),
        }
    }
    out + "\""
}

/// How `object` is written as a member of a collection `depth` levels deep.
fn member(object: *mut c_void, depth: usize) -> String {
    if let Some(s) = nsstring_to_string(object) {
        return quoted(&s);
    }
    collection(object, depth).unwrap_or_else(|| text_of(object, "description"))
}

fn collection(object: *const c_void, depth: usize) -> Option<String> {
    let (outer, inner) = ("    ".repeat(depth), "    ".repeat(depth + 1));
    let list = |v: Vec<*mut c_void>| v.iter().map(|&o| format!("{inner}{}", member(o, depth + 1))).collect::<Vec<_>>().join(",\n");
    if is_a(object, "NSArray") {
        return Some(format!("(\n{}\n{outer})", list(nsarray_to_vec(object)?)));
    }
    if is_a(object, "NSSet") {
        return Some(format!("{{(\n{}\n{outer})}}", list(members(object))));
    }
    if !is_a(object, "NSDictionary") {
        return None;
    }
    let mut lines: Vec<String> = nsdict_to_pairs(object)?
        .iter()
        .map(|&(k, v)| format!("{inner}{} = {};\n", member(k, depth + 1), member(v, depth + 1)))
        .collect();
    lines.sort();
    Some(format!("{{\n{}{outer}}}", lines.concat()))
}

extern "C-unwind" fn collection_description(this: *const c_void, _: *const c_char) -> *mut c_void {
    new_text(&collection(this, 0).unwrap_or_default())
}
extern "C-unwind" fn url_description(this: *const c_void, _: *const c_char) -> *mut c_void {
    new_text(&text_of(this, "absoluteString"))
}
extern "C-unwind" fn uuid_description(this: *const c_void, _: *const c_char) -> *mut c_void {
    new_text(&text_of(this, "UUIDString"))
}
extern "C-unwind" fn data_description(this: *const c_void, _: *const c_char) -> *mut c_void {
    let bytes = nsdata_to_vec(this).unwrap_or_default();
    let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let text = match bytes.len() {
        0..=24 => hex(&bytes),
        n => format!("{} ... {}", hex(&bytes[..16]), hex(&bytes[n - 8..])),
    };
    new_text(&format!("{{length = {}, bytes = 0x{text}}}", bytes.len()))
}
/// The time in UTC: `2026-12-22 09:30:00 +0000`.
extern "C-unwind" fn date_description(this: *const c_void, _: *const c_char) -> *mut c_void {
    let seconds = crate::url_date::nsdate_to_unix_secs(this).unwrap_or_default().floor() as i64;
    let (days, time) = (seconds.div_euclid(86400), seconds.rem_euclid(86400));
    // Days since 1 March of year 0, in 400-year eras (Howard Hinnant's algorithm).
    let z = days + 719468;
    let (era, doe) = (z.div_euclid(146097), z.rem_euclid(146097));
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let year = yoe + era * 400 + (month <= 2) as i64;
    new_text(&format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} +0000", time / 3600, time / 60 % 60, time % 60))
}

pub fn register() {
    let on = |class: &str, selector: &str, f: *const c_void| {
        add_method(get_class(class) as *mut ObjcClass, selector, f);
    };
    for (class, equal, hash, description) in [
        ("NSArray", array_equal as *const c_void, collection_hash as *const c_void, collection_description as *const c_void),
        ("NSDictionary", dictionary_equal as _, collection_hash as _, collection_description as _),
        ("NSSet", set_equal as _, collection_hash as _, collection_description as _),
        ("NSURL", url_equal as _, url_hash as _, url_description as _),
        ("NSDate", date_equal as _, date_hash as _, date_description as _),
    ] {
        on(class, "isEqual:", equal);
        on(class, "hash", hash);
        on(class, "description", description);
        on(class, "debugDescription", description);
    }
    on("NSSet", "isEqualToSet:", set_equal_set as *const c_void);
    on("NSNumber", "hash", number_hash as *const c_void);
    on("NSData", "hash", data_hash as *const c_void);
    on("NSData", "description", data_description as *const c_void);
    on("NSUUID", "hash", uuid_hash as *const c_void);
    on("NSUUID", "description", uuid_description as *const c_void);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collections::{nsarray_from_vec, nsdata_from_bytes, nsdict_from_pairs};
    use crate::payload::objc_objects_equal as equal;
    use crate::values::{nsnumber_double, nsnumber_int};

    fn s(t: &str) -> *mut c_void {
        nsstring_from_str(t)
    }
    fn hash(o: *mut c_void) -> usize {
        send(o, "hash", std::ptr::null()) as usize
    }
    fn url(t: &str) -> *mut c_void {
        send(get_class("NSURL") as *const c_void, "URLWithString:", s(t))
    }

    #[test]
    fn values_with_the_same_content_are_equal_and_hash_alike() {
        crate::init_foundation_classes();
        let set = |v: Vec<*mut c_void>| send(get_class("NSSet") as *const c_void, "setWithArray:", nsarray_from_vec(v));
        let date = |t| crate::url_date::nsdate_from_unix_secs(t);
        for (a, b, different) in [
            (nsarray_from_vec(vec![s("a"), url("https://a.b")]), nsarray_from_vec(vec![s("a"), url("https://a.b")]), nsarray_from_vec(vec![s("a")])),
            (nsdict_from_pairs(vec![(s("k"), s("v"))]), nsdict_from_pairs(vec![(s("k"), s("v"))]), nsdict_from_pairs(vec![(s("k"), s("w"))])),
            (set(vec![s("a"), s("b")]), set(vec![s("b"), s("a")]), set(vec![s("a"), s("c")])),
            (url("https://a.b/c"), url("https://a.b/c"), url("https://a.b/d")),
            (date(5.0), date(5.0), date(6.0)),
            (nsnumber_int(3), nsnumber_double(3.0), nsnumber_double(3.5)),
            (nsdata_from_bytes(b"ab"), nsdata_from_bytes(b"ab"), nsdata_from_bytes(b"ac")),
        ] {
            assert!(equal(a, b) && !equal(a, different) && !equal(a, s("a")));
            assert_eq!(hash(a), hash(b));
        }
    }

    #[test]
    fn descriptions_show_the_content() {
        crate::init_foundation_classes();
        let text = |o: *mut c_void| text_of(o, "description");
        let inner = nsarray_from_vec(vec![nsnumber_int(1), s("two words"), s("é")]);
        let dictionary = nsdict_from_pairs(vec![(s("list"), inner), (s("a"), url("https://a.b"))]);
        assert_eq!(text(dictionary), "{\n    a = https://a.b;\n    list = (\n        1,\n        \"two words\",\n        \"\\U00e9\"\n    );\n}");
        assert_eq!(text(crate::url_date::nsdate_from_unix_secs(1_798_000_245.5)), "2026-12-23 04:30:45 +0000");
        assert_eq!(text(nsdata_from_bytes(b"hello")), "{length = 5, bytes = 0x68656c6c6f}");
    }
}
