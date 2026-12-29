//! Finding text in strings, and changing strings where it is.

use crate::strings::NSRange;
use crate::support::*;

const ANY_CASE: usize = 1;
const BACKWARDS: usize = 4;
const ANCHORED: usize = 8;
const ANY_MARKS: usize = 128;
const ANY_WIDTH: usize = 256;
const PATTERN: usize = 1024;

fn units(s: Id) -> Vec<u16> {
    string(s).unwrap_or_default().encode_utf16().collect()
}
fn within(r: NSRange, n: usize) -> std::ops::Range<usize> {
    let from = r.location.min(n);
    from..from.saturating_add(r.length).min(n)
}
/// Text as it is compared, each unit with where the character is that it comes from.
fn plain(all: &[u16], from: usize, options: usize) -> Vec<(u16, usize)> {
    let mut out = Vec::with_capacity(all.len());
    let mut i = from;
    for c in char::decode_utf16(all.iter().copied()) {
        let c = c.unwrap_or('\u{fffd}');
        let mut said = c.to_string();
        if !c.is_ascii() && options & (ANY_MARKS | ANY_WIDTH) != 0 {
            let form = if options & ANY_WIDTH != 0 { "decomposedStringWithCompatibilityMapping" } else { "decomposedStringWithCanonicalMapping" };
            said = string(send(text(&said), form, &[])).unwrap_or(said);
        }
        if options & ANY_MARKS != 0 {
            said.retain(|c| !is_mark(c));
        }
        if options & ANY_CASE != 0 {
            said = said.to_lowercase();
        }
        out.extend(said.encode_utf16().map(|u| (u, i)));
        i += c.len_utf16();
    }
    out
}
pub(crate) fn is_mark(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}' | '\u{20d0}'..='\u{20ff}')
}
/// Every place where `what` is, none over another, from the end if it is looked for backwards.
pub(crate) fn places(s: Id, what: Id, options: usize, r: NSRange, most: usize) -> Vec<NSRange> {
    let all = units(s);
    let part = within(r, all.len());
    if options & PATTERN != 0 {
        let e = send(class("NSRegularExpression"), "regularExpressionWithPattern:options:error:", &[what as usize, options & ANY_CASE, 0]);
        let found = send(e, "matchesInString:options:range:", &[s as usize, if options & ANCHORED != 0 { 4 } else { 0 }, part.start, part.len()]);
        return list(found).into_iter().take(most).map(range_of).collect();
    }
    let hay = plain(&all[part.clone()], part.start, options);
    let wanted: Vec<u16> = plain(&units(what), 0, options).into_iter().map(|u| u.0).collect();
    if wanted.is_empty() || hay.len() < wanted.len() {
        return Vec::new();
    }
    let last = hay.len() - wanted.len();
    // A match is of whole characters.
    let is = |i: usize| hay[i..].iter().zip(&wanted).all(|(a, b)| a.0 == *b) && (i == 0 || hay[i - 1].1 != hay[i].1) && hay.get(i + wanted.len()).is_none_or(|n| n.1 != hay[i + wanted.len() - 1].1);
    let range = |i: usize| {
        let end = hay.get(i + wanted.len()).map_or(part.end, |n| n.1);
        NSRange { location: hay[i].1, length: end - hay[i].1 }
    };
    let mut out = Vec::new();
    match (options & ANCHORED != 0, options & BACKWARDS != 0) {
        (true, back) => out.extend(Some(if back { last } else { 0 }).filter(|&i| is(i)).map(range)),
        (_, false) => {
            let mut i = 0;
            while i <= last && out.len() < most {
                if is(i) {
                    out.push(range(i));
                    i += wanted.len();
                } else {
                    i += 1;
                }
            }
        }
        (_, true) => {
            let mut i = last as isize;
            while i >= 0 && out.len() < most {
                if is(i as usize) {
                    out.push(range(i as usize));
                    i -= wanted.len() as isize;
                } else {
                    i -= 1;
                }
            }
        }
    }
    out
}
fn range_of(o: Id) -> NSRange {
    let sel = obuntu_abi_objc::selector::intern_sel("range");
    let f = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(o), sel);
    let f: extern "C-unwind" fn(Id, Sel) -> NSRange = unsafe { std::mem::transmute(f) };
    f(o, sel)
}

extern "C-unwind" fn find(s: Id, _: Sel, what: Id, options: usize, r: NSRange) -> NSRange {
    places(s, what, options, r, 1).pop().unwrap_or(NSRange { location: NOT_FOUND, length: 0 })
}
extern "C-unwind" fn find_in_all(s: Id, sel: Sel, what: Id, options: usize) -> NSRange {
    find(s, sel, what, options, NSRange { location: 0, length: usize::MAX })
}
extern "C-unwind" fn find_in_locale(s: Id, sel: Sel, what: Id, options: usize, r: NSRange, _locale: Id) -> NSRange {
    find(s, sel, what, options, r)
}
pub(crate) extern "C-unwind" fn find_of(s: Id, _: Sel, set: Id, options: usize, r: NSRange) -> NSRange {
    let all = units(s);
    let part = within(r, all.len());
    let mut i = part.start;
    let mut chars: Vec<(usize, char)> = Vec::new();
    for c in char::decode_utf16(all[part].iter().copied()).map(|c| c.unwrap_or('\u{fffd}')) {
        chars.push((i, c));
        i += c.len_utf16();
    }
    let is = |c: &&(usize, char)| crate::charset::charset_contains(set, c.1);
    let found = match (options & ANCHORED != 0, options & BACKWARDS != 0) {
        (false, false) => chars.iter().find(is),
        (false, true) => chars.iter().rev().find(is),
        (true, false) => chars.first().filter(is),
        (true, true) => chars.last().filter(is),
    };
    found.map_or(NSRange { location: NOT_FOUND, length: 0 }, |c| NSRange { location: c.0, length: c.1.len_utf16() })
}
/// The text with something else where `what` was, and how often it was there.
fn replaced(s: Id, what: Id, new: Id, options: usize, r: NSRange) -> (String, usize) {
    let mut found = places(s, what, options, r, usize::MAX);
    found.sort_by_key(|f| f.location);
    let (mut all, new) = (units(s), units(new));
    if options & PATTERN != 0 {
        let e = send(class("NSRegularExpression"), "regularExpressionWithPattern:options:error:", &[what as usize, options & ANY_CASE, 0]);
        // A pattern may name what it found in the text that comes in its place.
        for f in found.iter().rev() {
            let one = text(&String::from_utf16_lossy(&all[within(*f, all.len())]));
            let sel = "stringByReplacingMatchesInString:options:range:withTemplate:";
            let with = send_range(e, sel, &[one as u64, 0], NSRange { location: 0, length: f.length }, text(&String::from_utf16_lossy(&new)));
            all.splice(within(*f, all.len()), units(with));
        }
    } else {
        found.iter().rev().for_each(|f| drop(all.splice(within(*f, all.len()), new.iter().copied())));
    }
    (String::from_utf16_lossy(&all), found.len())
}
fn send_range(o: Id, m: &str, before: &[u64], r: NSRange, last: Id) -> Id {
    let sel = obuntu_abi_objc::selector::intern_sel(m);
    let f = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(o), sel) as usize;
    let mut all = vec![o as u64, sel as u64];
    all.extend(before);
    all.extend([r.location as u64, r.length as u64, last as u64]);
    if f == 0 { NIL } else { obuntu_abi_darwin::guest_call::call_c(f, &all) as Id }
}
extern "C-unwind" fn replacing(s: Id, _: Sel, what: Id, new: Id, options: usize, r: NSRange) -> Id {
    text(&replaced(s, what, new, options, r).0)
}
extern "C-unwind" fn folded(s: Id, _: Sel, options: usize, _locale: Id) -> Id {
    let all: Vec<u16> = plain(&units(s), 0, options).into_iter().map(|u| u.0).collect();
    text(&String::from_utf16_lossy(&all))
}

// What changes a string.

fn check(s: Id, r: NSRange, m: &str) -> bool {
    let n = send(s, "length", &[]) as usize;
    let fits = r.location.checked_add(r.length).is_some_and(|e| e <= n);
    if !fits {
        let why = format!("-[NSMutableString {m}]: Range {{{}, {}}} out of bounds; string length {n}", r.location, r.length);
        crate::extras::raise("NSRangeException", &why);
    }
    fits
}
fn put(s: Id, r: NSRange, new: &[u16]) {
    let mut all = units(s);
    all.splice(within(r, all.len()), new.iter().copied());
    send(s, "setString:", &[text(&String::from_utf16_lossy(&all)) as usize]);
}
extern "C-unwind" fn m_replace(s: Id, _: Sel, r: NSRange, new: Id) {
    if check(s, r, "replaceCharactersInRange:withString:") {
        put(s, r, &units(new));
    }
}
extern "C-unwind" fn m_insert(s: Id, _: Sel, new: Id, at: usize) {
    let r = NSRange { location: at, length: 0 };
    if check(s, r, "insertString:atIndex:") {
        put(s, r, &units(new));
    }
}
extern "C-unwind" fn m_delete(s: Id, _: Sel, r: NSRange) {
    if check(s, r, "deleteCharactersInRange:") {
        put(s, r, &[]);
    }
}
extern "C-unwind" fn m_replace_all(s: Id, _: Sel, what: Id, new: Id, options: usize, r: NSRange) -> usize {
    if !check(s, r, "replaceOccurrencesOfString:withString:options:range:") {
        return 0;
    }
    let (all, n) = replaced(s, what, new, options, r);
    if n > 0 {
        send(s, "setString:", &[text(&all) as usize]);
    }
    n
}

pub(crate) fn register() {
    use crate::payload::override_method;
    let put = |c: &str, l: &[(&str, P)]| l.iter().for_each(|&(s, f)| override_method(class(c) as *mut _, s, f));
    put("NSString", &[
        ("rangeOfString:options:", find_in_all as P),
        ("rangeOfString:options:range:", find as P),
        ("rangeOfString:options:range:locale:", find_in_locale as P),
        ("rangeOfCharacterFromSet:options:range:", find_of as P),
        ("stringByReplacingOccurrencesOfString:withString:options:range:", replacing as P),
        ("stringByFoldingWithOptions:locale:", folded as P),
    ]);
    put("NSMutableString", &[
        ("replaceCharactersInRange:withString:", m_replace as P),
        ("insertString:atIndex:", m_insert as P),
        ("deleteCharactersInRange:", m_delete as P),
        ("replaceOccurrencesOfString:withString:options:range:", m_replace_all as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: NSRange = NSRange { location: 0, length: usize::MAX };
    fn at(s: &str, what: &str, options: usize, r: NSRange) -> Option<(usize, usize)> {
        let f = find(text(s), std::ptr::null(), text(what), options, r);
        (f.location != NOT_FOUND).then_some((f.location, f.length))
    }

    #[test]
    fn text_is_found_as_asked() {
        crate::init_foundation_classes();
        assert_eq!(at("one two one", "one", 0, NSRange { location: 1, length: 10 }), Some((8, 3)));
        assert_eq!(at("one two one", "one", BACKWARDS, ALL), Some((8, 3)));
        assert_eq!(at("one two", "two", ANCHORED, ALL), None);
        assert_eq!(at("one two", "two", ANCHORED | BACKWARDS, ALL), Some((4, 3)));
        assert_eq!(at("Ünïcode Text", "UNICODE", ANY_CASE | ANY_MARKS, ALL), Some((0, 7)));
        assert_eq!(at("Cafe\u{301}s", "cafes", ANY_CASE | ANY_MARKS, ALL), Some((0, 6)));
        assert_eq!(at("Text", "text", 0, ALL), None);
        assert_eq!(at("a12b", "[0-9]+", PATTERN, ALL), Some((1, 2)));
        assert_eq!(at("", "", 0, ALL), None);
    }

    #[test]
    fn a_string_is_changed_in_parts() {
        crate::init_foundation_classes();
        let s = send(text("hello world"), "mutableCopy", &[]);
        m_insert(s, std::ptr::null(), text(", big"), 5);
        m_delete(s, std::ptr::null(), NSRange { location: 0, length: 1 });
        m_replace(s, std::ptr::null(), NSRange { location: 0, length: 1 }, text("Ye"));
        assert_eq!(string(s).as_deref(), Some("Yello, big world"));
        assert_eq!(m_replace_all(s, std::ptr::null(), text("L"), text("7"), ANY_CASE, NSRange { location: 3, length: 13 }), 2);
        assert_eq!(string(s).as_deref(), Some("Yel7o, big wor7d"));
        let new = replacing(text("k=v; x=y"), std::ptr::null(), text("(\\w)=(\\w)"), text("$2=$1"), PATTERN, ALL);
        assert_eq!(string(new).as_deref(), Some("v=k; y=x"));
    }
}
