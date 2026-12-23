//! `NSString` comparison and file helpers, `NSNumber -compare:`, and more of `NSDate`.
//!
//! String comparison options follow `NSStringCompareOptions`: `NSCaseInsensitiveSearch` (1),
//! `NSLiteralSearch` (2, code-unit order), `NSNumericSearch` (64, digit runs compare by
//! value), `NSDiacriticInsensitiveSearch` (128) and `NSWidthInsensitiveSearch` (256).
//! The `localized` variants use the same rules as Foundation's root locale.

use crate::payload::{override_class_method as add_class_method, override_method as add_method, get_class, payload_ref, set_payload};
use crate::strings::nsstring_to_string;
use obuntu_abi_objc::dispatch::objc_autorelease;
use obuntu_abi_objc::runtime::ObjcClass;
use std::cmp::Ordering;
use std::ffi::{c_char, c_void};

const CASE_INSENSITIVE: usize = 1;
const NUMERIC: usize = 64;
const DIACRITIC_INSENSITIVE: usize = 128;
const WIDTH_INSENSITIVE: usize = 256;
const NS_UTF8_STRING_ENCODING: usize = 4;
const APPLE_REF_EPOCH_OFFSET: f64 = 978_307_200.0;

fn result(o: Ordering) -> isize {
    match o {
        Ordering::Less => -1,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    }
}

/// Folds a character for comparison according to `opts`.
pub(crate) fn fold(c: char, opts: usize) -> Vec<char> {
    let mut c = c;
    if opts & WIDTH_INSENSITIVE != 0 {
        // Fullwidth ASCII forms (U+FF01..U+FF5E) and the ideographic space.
        c = match c as u32 {
            0xFF01..=0xFF5E => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            0x3000 => ' ',
            _ => c,
        };
    }
    if opts & DIACRITIC_INSENSITIVE != 0 {
        c = strip_diacritic(c);
    }
    if opts & CASE_INSENSITIVE != 0 {
        c.to_lowercase().collect()
    } else {
        vec![c]
    }
}

/// Base letter of a precomposed Latin letter with a diacritic.
fn strip_diacritic(c: char) -> char {
    const MAP: &[(&str, char)] = &[
        ("ÀÁÂÃÄÅĀĂĄ", 'A'), ("àáâãäåāăą", 'a'), ("ÇĆĈĊČ", 'C'), ("çćĉċč", 'c'), ("ĎĐ", 'D'), ("ďđ", 'd'),
        ("ÈÉÊËĒĔĖĘĚ", 'E'), ("èéêëēĕėęě", 'e'), ("ĜĞĠĢ", 'G'), ("ĝğġģ", 'g'), ("ĤĦ", 'H'), ("ĥħ", 'h'),
        ("ÌÍÎÏĨĪĬĮİ", 'I'), ("ìíîïĩīĭįı", 'i'), ("Ĵ", 'J'), ("ĵ", 'j'), ("Ķ", 'K'), ("ķ", 'k'),
        ("ĹĻĽĿŁ", 'L'), ("ĺļľŀł", 'l'), ("ÑŃŅŇ", 'N'), ("ñńņň", 'n'), ("ÒÓÔÕÖØŌŎŐ", 'O'), ("òóôõöøōŏő", 'o'),
        ("ŔŖŘ", 'R'), ("ŕŗř", 'r'), ("ŚŜŞŠ", 'S'), ("śŝşš", 's'), ("ŢŤŦ", 'T'), ("ţťŧ", 't'),
        ("ÙÚÛÜŨŪŬŮŰŲ", 'U'), ("ùúûüũūŭůűų", 'u'), ("Ŵ", 'W'), ("ŵ", 'w'), ("ÝŶŸ", 'Y'), ("ýÿŷ", 'y'),
        ("ŹŻŽ", 'Z'), ("źżž", 'z'),
    ];
    MAP.iter().find(|(set, _)| set.contains(c)).map_or(c, |&(_, base)| base)
}

/// Compares two strings under `NSStringCompareOptions`.
pub fn compare_strings(a: &str, b: &str, opts: usize) -> Ordering {
    let fa: Vec<char> = a.chars().flat_map(|c| fold(c, opts)).collect();
    let fb: Vec<char> = b.chars().flat_map(|c| fold(c, opts)).collect();
    if opts & NUMERIC == 0 {
        // Literal and default comparison order by UTF-16 code units, like CFStringCompare.
        let ua: Vec<u16> = fa.iter().collect::<String>().encode_utf16().collect();
        let ub: Vec<u16> = fb.iter().collect::<String>().encode_utf16().collect();
        return ua.cmp(&ub);
    }
    let (mut i, mut j) = (0, 0);
    while i < fa.len() && j < fb.len() {
        if fa[i].is_ascii_digit() && fb[j].is_ascii_digit() {
            let si = i;
            while i < fa.len() && fa[i].is_ascii_digit() {
                i += 1;
            }
            let sj = j;
            while j < fb.len() && fb[j].is_ascii_digit() {
                j += 1;
            }
            let da: String = fa[si..i].iter().collect::<String>().trim_start_matches('0').to_owned();
            let db: String = fb[sj..j].iter().collect::<String>().trim_start_matches('0').to_owned();
            let o = da.len().cmp(&db.len()).then_with(|| da.cmp(&db));
            if o != Ordering::Equal {
                return o;
            }
        } else {
            let o = fa[i].cmp(&fb[j]);
            if o != Ordering::Equal {
                return o;
            }
            i += 1;
            j += 1;
        }
    }
    (fa.len() - i).cmp(&(fb.len() - j))
}

fn text(obj: *const c_void) -> String {
    nsstring_to_string(obj).unwrap_or_default()
}

extern "C" fn str_compare(obj: *const c_void, _sel: *const c_char, other: *const c_void) -> isize {
    result(compare_strings(&text(obj), &text(other), 0))
}
extern "C" fn str_compare_options(obj: *const c_void, _sel: *const c_char, other: *const c_void, opts: usize) -> isize {
    result(compare_strings(&text(obj), &text(other), opts))
}
/// `compare:options:range:` compares `range` of the receiver (UTF-16 units) with `other`.
extern "C" fn str_compare_options_range(obj: *const c_void, _sel: *const c_char, other: *const c_void, opts: usize, loc: usize, len: usize) -> isize {
    let units: Vec<u16> = text(obj).encode_utf16().collect();
    let start = loc.min(units.len());
    let end = loc.saturating_add(len).min(units.len());
    let part = String::from_utf16_lossy(&units[start..end]);
    result(compare_strings(&part, &text(other), opts))
}
extern "C" fn str_case_insensitive(obj: *const c_void, _sel: *const c_char, other: *const c_void) -> isize {
    result(compare_strings(&text(obj), &text(other), CASE_INSENSITIVE))
}
extern "C" fn str_localized_standard(obj: *const c_void, _sel: *const c_char, other: *const c_void) -> isize {
    // Finder ordering: case- and diacritic-insensitive, numbers by value.
    result(compare_strings(&text(obj), &text(other), CASE_INSENSITIVE | DIACRITIC_INSENSITIVE | NUMERIC))
}

extern "C" fn str_is_absolute_path(obj: *const c_void, _sel: *const c_char) -> bool {
    let t = text(obj);
    t.starts_with('/') || t.starts_with('~')
}

/// `getCString:maxLength:encoding:` (UTF-8 and ASCII; NUL-terminated, fails when too long).
extern "C" fn str_get_cstring(obj: *const c_void, _sel: *const c_char, buf: *mut u8, max: usize, enc: usize) -> bool {
    let t = text(obj);
    if buf.is_null() || (enc == 1 && !t.is_ascii()) {
        return false;
    }
    let bytes = t.as_bytes();
    if bytes.len() + 1 > max {
        return false;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf, bytes.len());
        *buf.add(bytes.len()) = 0;
    }
    true
}

/// `+defaultCStringEncoding`: the C-string encoding of the user's locale (UTF-8 on Linux).
extern "C" fn str_default_cstring_encoding(_cls: *const ObjcClass, _sel: *const c_char) -> usize {
    NS_UTF8_STRING_ENCODING
}

fn write_text(obj: *const c_void, path: Option<String>, atomic: bool, err: *mut *mut c_void) -> bool {
    let Some(path) = path else { return false };
    let t = text(obj);
    let res = if atomic {
        let tmp = format!("{path}.obuntu-tmp-{}", std::process::id());
        std::fs::write(&tmp, t.as_bytes()).and_then(|_| std::fs::rename(&tmp, &path))
    } else {
        std::fs::write(&path, t.as_bytes())
    };
    match res {
        Ok(()) => true,
        Err(e) => {
            if !err.is_null() {
                unsafe { *err = crate::extras::nserror_new("NSCocoaErrorDomain", 642, &e.to_string()) };
            }
            false
        }
    }
}
extern "C" fn str_write_to_file(obj: *const c_void, _sel: *const c_char, path: *const c_void, atomic: bool, _enc: usize, err: *mut *mut c_void) -> bool {
    write_text(obj, nsstring_to_string(path), atomic, err)
}
extern "C" fn str_write_to_url(obj: *const c_void, _sel: *const c_char, url: *const c_void, atomic: bool, _enc: usize, err: *mut *mut c_void) -> bool {
    write_text(obj, crate::url_date::nsurl_to_path(url), atomic, err)
}

extern "C" fn str_long_long(obj: *const c_void, _sel: *const c_char) -> i64 {
    let t = text(obj);
    let t = t.trim_start();
    let end = t.char_indices().find(|&(i, c)| !(c.is_ascii_digit() || (i == 0 && (c == '-' || c == '+')))).map_or(t.len(), |(i, _)| i);
    t[..end].parse().unwrap_or(0)
}
extern "C" fn str_float(obj: *const c_void, _sel: *const c_char) -> f32 {
    let t = text(obj);
    let t = t.trim();
    let end = t
        .char_indices()
        .find(|&(_, c)| !(c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E')))
        .map_or(t.len(), |(i, _)| i);
    t[..end].parse::<f32>().unwrap_or(0.0)
}

// --- NSNumber ---

extern "C" fn num_compare(obj: *const c_void, _sel: *const c_char, other: *const c_void) -> isize {
    let d = |o: *const c_void| crate::values::nsnumber_to_val(o).map(|n| n.as_f64()).unwrap_or(0.0);
    result(d(obj).partial_cmp(&d(other)).unwrap_or(Ordering::Equal))
}

// --- NSDate ---

fn date_ref(obj: *const c_void) -> f64 {
    unsafe { payload_ref::<f64>(obj) }.copied().unwrap_or(0.0)
}
fn now_ref() -> f64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    now - APPLE_REF_EPOCH_OFFSET
}
extern "C" fn date_since_now(obj: *const c_void, _sel: *const c_char) -> f64 {
    date_ref(obj) - now_ref()
}
extern "C" fn date_init_since_1970(obj: *mut c_void, _sel: *const c_char, secs: f64) -> *mut c_void {
    set_payload(obj, secs - APPLE_REF_EPOCH_OFFSET);
    obj
}
extern "C" fn date_init_since_ref(obj: *mut c_void, _sel: *const c_char, secs: f64) -> *mut c_void {
    set_payload(obj, secs);
    obj
}
extern "C" fn date_init_since_now(obj: *mut c_void, _sel: *const c_char, delta: f64) -> *mut c_void {
    set_payload(obj, now_ref() + delta);
    obj
}
extern "C" fn date_init(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    if unsafe { payload_ref::<f64>(obj) }.is_none() {
        set_payload(obj, now_ref());
    }
    obj
}
extern "C" fn date_compare(obj: *const c_void, _sel: *const c_char, other: *const c_void) -> isize {
    result(date_ref(obj).partial_cmp(&date_ref(other)).unwrap_or(Ordering::Equal))
}
extern "C" fn date_is_equal(obj: *const c_void, _sel: *const c_char, other: *const c_void) -> bool {
    !other.is_null() && date_ref(obj) == date_ref(other)
}
extern "C" fn date_earlier(obj: *mut c_void, _sel: *const c_char, other: *mut c_void) -> *mut c_void {
    if other.is_null() || date_ref(obj) <= date_ref(other) { obj } else { other }
}
extern "C" fn date_later(obj: *mut c_void, _sel: *const c_char, other: *mut c_void) -> *mut c_void {
    if other.is_null() || date_ref(obj) >= date_ref(other) { obj } else { other }
}
extern "C" fn date_adding(obj: *const c_void, _sel: *const c_char, delta: f64) -> *mut c_void {
    let d = crate::url_date::nsdate_from_unix_secs(date_ref(obj) + delta + APPLE_REF_EPOCH_OFFSET);
    objc_autorelease(d)
}

pub fn register() {
    let s = get_class("NSString") as *mut ObjcClass;
    add_method(s, "compare:", str_compare as *const c_void);
    add_method(s, "compare:options:", str_compare_options as *const c_void);
    add_method(s, "compare:options:range:", str_compare_options_range as *const c_void);
    add_method(s, "caseInsensitiveCompare:", str_case_insensitive as *const c_void);
    add_method(s, "localizedCompare:", str_compare as *const c_void);
    add_method(s, "localizedCaseInsensitiveCompare:", str_case_insensitive as *const c_void);
    add_method(s, "localizedStandardCompare:", str_localized_standard as *const c_void);
    add_method(s, "isAbsolutePath", str_is_absolute_path as *const c_void);
    add_method(s, "getCString:maxLength:encoding:", str_get_cstring as *const c_void);
    add_class_method(s, "defaultCStringEncoding", str_default_cstring_encoding as *const c_void);
    add_method(s, "writeToFile:atomically:encoding:error:", str_write_to_file as *const c_void);
    add_method(s, "writeToURL:atomically:encoding:error:", str_write_to_url as *const c_void);
    add_method(s, "longLongValue", str_long_long as *const c_void);
    add_method(s, "floatValue", str_float as *const c_void);

    let n = get_class("NSNumber") as *mut ObjcClass;
    if !n.is_null() {
        add_method(n, "compare:", num_compare as *const c_void);
    }

    let d = get_class("NSDate") as *mut ObjcClass;
    if !d.is_null() {
        add_method(d, "init", date_init as *const c_void);
        add_method(d, "timeIntervalSinceNow", date_since_now as *const c_void);
        add_method(d, "initWithTimeIntervalSince1970:", date_init_since_1970 as *const c_void);
        add_method(d, "initWithTimeIntervalSinceReferenceDate:", date_init_since_ref as *const c_void);
        add_method(d, "initWithTimeIntervalSinceNow:", date_init_since_now as *const c_void);
        add_method(d, "compare:", date_compare as *const c_void);
        add_method(d, "isEqualToDate:", date_is_equal as *const c_void);
        add_method(d, "earlierDate:", date_earlier as *const c_void);
        add_method(d, "laterDate:", date_later as *const c_void);
        add_method(d, "dateByAddingTimeInterval:", date_adding as *const c_void);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_compare_options() {
        assert_eq!(compare_strings("apple", "banana", 0), Ordering::Less);
        assert_eq!(compare_strings("Apple", "apple", 0), Ordering::Less);
        assert_eq!(compare_strings("Apple", "apple", CASE_INSENSITIVE), Ordering::Equal);
        assert_eq!(compare_strings("file10", "file9", 0), Ordering::Less);
        assert_eq!(compare_strings("file10", "file9", NUMERIC), Ordering::Greater);
        assert_eq!(compare_strings("file007", "file7", NUMERIC), Ordering::Equal);
        assert_eq!(compare_strings("résumé", "resume", DIACRITIC_INSENSITIVE), Ordering::Equal);
        assert_eq!(compare_strings("ＡＢＣ", "ABC", WIDTH_INSENSITIVE), Ordering::Equal);
    }
}
