//! The rest of what strings and data do.

use crate::attributed::NSRange;
use crate::extras::raise;
use crate::support::*;
use crate::values::{nsdata_from_bytes, nsdata_to_vec};
use std::ffi::c_char;

const LITERAL_AND_CASE: usize = 1;
const MARKS: usize = 128;

fn s(o: Id) -> String {
    string(o).unwrap_or_default()
}
fn units(o: Id) -> Vec<u16> {
    s(o).encode_utf16().collect()
}
fn said(u: &[u16]) -> Id {
    text(&String::from_utf16_lossy(u))
}
fn out_of_bounds(what: &str) {
    raise("NSRangeException", &format!("-[NSString {what}]: Range or index out of bounds"));
}
fn checked(r: NSRange, n: usize, what: &str) -> Option<std::ops::Range<usize>> {
    let end = r.location.saturating_add(r.length);
    if end > n {
        out_of_bounds(what);
        return None;
    }
    Some(r.location..end)
}

// ---------------------------------------------------------------- Comparing and finding

extern "C-unwind" fn compare_in_locale(o: Id, _: Sel, other: Id, options: usize, r: NSRange, _locale: Id) -> isize {
    send(o, "compare:options:range:", &[other as usize, options, r.location, r.length]) as isize
}
extern "C-unwind" fn common_prefix(o: Id, _: Sel, other: Id, options: usize) -> Id {
    let (a, b) = (s(o), s(other));
    let alike = |x: char, y: char| x == y || options & LITERAL_AND_CASE != 0 && x.to_lowercase().eq(y.to_lowercase());
    text(&a.chars().zip(b.chars()).take_while(|&(x, y)| alike(x, y)).map(|p| p.0).collect::<String>())
}
fn find_loosely(o: Id, what: Id, options: usize) -> NSRange {
    let f = obuntu_abi_objc::selector::intern_sel("rangeOfString:options:");
    let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(o), f);
    let b = crate::invocation::call_typed(o, f, imp, b"{_NSRange=QQ}@:@Q", &[(what as u64).to_le_bytes().to_vec(), (options as u64).to_le_bytes().to_vec()]);
    let word = |n: usize| usize::from_le_bytes(b[n * 8..n * 8 + 8].try_into().unwrap());
    NSRange { location: word(0), length: word(1) }
}
extern "C-unwind" fn contains_any_case(o: Id, _: Sel, what: Id) -> bool {
    find_loosely(o, what, LITERAL_AND_CASE).location != NOT_FOUND
}
extern "C-unwind" fn contains_standard(o: Id, _: Sel, what: Id) -> bool {
    find_loosely(o, what, LITERAL_AND_CASE | MARKS).location != NOT_FOUND
}
extern "C-unwind" fn range_standard(o: Id, _: Sel, what: Id) -> NSRange {
    find_loosely(o, what, LITERAL_AND_CASE | MARKS)
}

// ---------------------------------------------------------------- Case

fn icu_case(o: Id, how: &str, locale: Id) -> Id {
    let id = if locale.is_null() { String::new() } else { crate::calendar::locale_id(locale) };
    crate::icu::change_case(&s(o), how, &id).map_or_else(|| text(&s(o)), |t| text(&t))
}
fn here() -> Id {
    send(class("NSLocale"), "currentLocale", &[])
}
extern "C-unwind" fn upper_in(o: Id, _: Sel, locale: Id) -> Id {
    icu_case(o, "u_strToUpper", locale)
}
extern "C-unwind" fn lower_in(o: Id, _: Sel, locale: Id) -> Id {
    icu_case(o, "u_strToLower", locale)
}
extern "C-unwind" fn capital_in(o: Id, _: Sel, _: Id) -> Id {
    send(o, "capitalizedString", &[])
}
extern "C-unwind" fn upper_here(o: Id, q: Sel) -> Id {
    upper_in(o, q, here())
}
extern "C-unwind" fn lower_here(o: Id, q: Sel) -> Id {
    lower_in(o, q, here())
}
extern "C-unwind" fn capital_here(o: Id, _: Sel) -> Id {
    send(o, "capitalizedString", &[])
}

// ---------------------------------------------------------------- Lines and pieces

const PARAGRAPH_ONLY: [u16; 1] = [0x2029];
fn ends_line(u: u16, paragraphs: bool) -> bool {
    matches!(u, 0xa | 0xd) || PARAGRAPH_ONLY.contains(&u) || !paragraphs && matches!(u, 0x85 | 0x2028)
}
/// Where the lines around a range begin and end, and end without what ends them.
pub fn lines_around(u: &[u16], r: std::ops::Range<usize>, paragraphs: bool) -> (usize, usize, usize) {
    let in_pair = |i: usize| i > 0 && i < u.len() && u[i - 1] == 0xd && u[i] == 0xa;
    let mut start = r.start;
    if in_pair(start) {
        start -= 1;
    }
    while start > 0 && !ends_line(u[start - 1], paragraphs) {
        start -= 1;
    }
    // A range that ends with a line does not take in the next one.
    let mut i = if r.is_empty() { r.start } else { r.end - 1 };
    if in_pair(i) {
        i -= 1;
    }
    while i < u.len() && !ends_line(u[i], paragraphs) {
        i += 1;
    }
    let end = if i == u.len() { i } else if u[i] == 0xd && u.get(i + 1) == Some(&0xa) { i + 2 } else { i + 1 };
    (start, end, i)
}
fn get_lines(o: Id, to: [*mut usize; 3], r: NSRange, paragraphs: bool) {
    let u = units(o);
    let Some(r) = checked(r, u.len(), "getLineStart:end:contentsEnd:forRange:") else { return };
    let (a, b, c) = lines_around(&u, r, paragraphs);
    for (to, v) in to.into_iter().zip([a, b, c]) {
        if !to.is_null() {
            // SAFETY: a place of the caller's.
            unsafe { *to = v };
        }
    }
}
extern "C-unwind" fn line_start(o: Id, _: Sel, start: *mut usize, end: *mut usize, contents: *mut usize, r: NSRange) {
    get_lines(o, [start, end, contents], r, false);
}
extern "C-unwind" fn paragraph_start(o: Id, _: Sel, start: *mut usize, end: *mut usize, contents: *mut usize, r: NSRange) {
    get_lines(o, [start, end, contents], r, true);
}
fn around(o: Id, r: NSRange, paragraphs: bool) -> NSRange {
    let u = units(o);
    checked(r, u.len(), "lineRangeForRange:").map_or(NSRange { location: NOT_FOUND, length: 0 }, |r| {
        let (a, b, _) = lines_around(&u, r, paragraphs);
        NSRange { location: a, length: b - a }
    })
}
extern "C-unwind" fn line_range(o: Id, _: Sel, r: NSRange) -> NSRange {
    around(o, r, false)
}
extern "C-unwind" fn paragraph_range(o: Id, _: Sel, r: NSRange) -> NSRange {
    around(o, r, true)
}
extern "C-unwind" fn each_line(o: Id, _: Sel, block: Id) {
    let u = units(o);
    let (mut at, mut stop) = (0, 0u8);
    while at < u.len() && stop == 0 {
        let (a, b, c) = lines_around(&u, at..at, false);
        pooled(|| call(block, &[said(&u[a..c]) as u64, &raw mut stop as u64]));
        at = b;
    }
}
/// The pieces of a kind in a range: each with what is around it that belongs to none.
pub fn pieces(u: &[u16], r: std::ops::Range<usize>, kind: usize) -> Vec<(std::ops::Range<usize>, std::ops::Range<usize>)> {
    const PARAGRAPHS: usize = 1;
    const CHARACTERS: usize = 2;
    const WORDS: usize = 3;
    const SENTENCES: usize = 4;
    const CARETS: usize = 5;
    if kind <= PARAGRAPHS {
        let (mut at, mut all) = (r.start, Vec::new());
        while at < r.end {
            let (a, b, c) = lines_around(u, at..at, kind == PARAGRAPHS);
            all.push((a.max(r.start)..c.min(r.end).max(at), a.max(r.start)..b.min(r.end)));
            at = b;
        }
        return all;
    }
    let how = match kind {
        CHARACTERS | CARETS => 0,
        WORDS => 1,
        SENTENCES => 3,
        _ => return Vec::new(),
    };
    let ends = crate::icu::breaks(&u[r.clone()], how);
    let mut all: Vec<(std::ops::Range<usize>, std::ops::Range<usize>)> = Vec::new();
    let mut from = 0;
    let mut around_from = 0;
    for (end, is_word) in ends {
        let mut part = from..end;
        from = end;
        if kind == WORDS && !is_word {
            // What is between words is around both.
            if let Some(last) = all.last_mut() {
                last.1.end = r.start + end;
            }
            continue;
        }
        if kind == SENTENCES {
            while part.end > part.start && char::from_u32(u[r.start + part.end - 1] as u32).is_some_and(char::is_whitespace) {
                part.end -= 1;
            }
        }
        all.push((r.start + part.start..r.start + part.end, r.start + around_from..r.start + end));
        around_from = part.end;
    }
    all
}
extern "C-unwind" fn each_piece(o: Id, _: Sel, r: NSRange, options: usize, block: Id) {
    const BACKWARDS: usize = 1 << 8;
    const WITHOUT_TEXT: usize = 1 << 9;
    let u = units(o);
    let Some(r) = checked(r, u.len(), "enumerateSubstringsInRange:options:usingBlock:") else { return };
    let mut all = pieces(&u, r, options & 0xff);
    if options & BACKWARDS != 0 {
        all.reverse();
    }
    let mut stop = 0u8;
    for (p, around) in all {
        pooled(|| {
            let t = if options & WITHOUT_TEXT != 0 { NIL } else { said(&u[p.clone()]) };
            call(block, &[t as u64, p.start as u64, p.len() as u64, around.start as u64, around.len() as u64, &raw mut stop as u64])
        });
        if stop != 0 {
            return;
        }
    }
}

// ---------------------------------------------------------------- Changing

extern "C-unwind" fn padded(o: Id, _: Sel, n: usize, with: Id, from: usize) -> Id {
    let (mut u, w) = (units(o), units(with));
    if n <= u.len() {
        return said(&u[..n]);
    }
    if from >= w.len() {
        out_of_bounds("stringByPaddingToLength:withString:startingAtIndex:");
        return NIL;
    }
    let left = n - u.len();
    u.extend(w.iter().cycle().skip(from).take(left));
    said(&u)
}
extern "C-unwind" fn replaced(o: Id, _: Sel, r: NSRange, with: Id) -> Id {
    let mut u = units(o);
    let Some(r) = checked(r, u.len(), "stringByReplacingCharactersInRange:withString:") else { return NIL };
    u.splice(r, units(with));
    said(&u)
}
/// Apple's names of transforms are ICU's, but for these.
fn transform_id(name: &str) -> String {
    match name {
        "Any-Hex/Java" => "Any-Hex/Java",
        "Name-Any" | "Any-Name" => "Any-Name",
        "Strip-Combining" | "NFD; [:Mn:] Remove; NFC" => "NFD; [:Mn:] Remove; NFC",
        "Strip-Diacritics" => "NFD; [:Diacritic:] Remove; NFC",
        "ToXMLHex" => "Any-Hex/XML",
        n => n,
    }
    .to_owned()
}
extern "C-unwind" fn transformed(o: Id, _: Sel, how: Id, back: bool) -> Id {
    crate::icu::transform(&s(o), &transform_id(&s(how)), back).map_or(NIL, |t| text(&t))
}
extern "C-unwind" fn transform_in_place(o: Id, _: Sel, how: Id, back: bool, r: NSRange, new: *mut NSRange) -> bool {
    let u = units(o);
    let Some(part) = checked(r, u.len(), "applyTransform:reverse:range:updatedRange:") else { return false };
    let Some(t) = crate::icu::transform(&String::from_utf16_lossy(&u[part]), &transform_id(&s(how)), back) else { return false };
    send(o, "replaceCharactersInRange:withString:", &[r.location, r.length, text(&t) as usize]);
    if !new.is_null() {
        // SAFETY: a place of the caller's.
        unsafe { *new = NSRange { location: r.location, length: t.encode_utf16().count() } };
    }
    true
}
extern "C-unwind" fn escape_old(o: Id, _: Sel, encoding: usize) -> Id {
    const LEFT: &[u8] = b"!$&'()*+,-./:;=?@_~";
    const OUTSIDE: &[u8] = b"#%";
    let Some(b) = crate::encodings::encode(&s(o), encoding, false) else { return NIL };
    text(&b.iter().map(|&b| if b.is_ascii_alphanumeric() || LEFT.contains(&b) || OUTSIDE[..1].contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>())
}
extern "C-unwind" fn unescape_old(o: Id, _: Sel, encoding: usize) -> Id {
    let t = s(o);
    let (b, mut out, mut i) = (t.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        if b[i] == b'%' {
            let Some(v) = t.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) else { return NIL };
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    crate::encodings::decode(&out, encoding).map_or(NIL, |t| text(&t))
}

// ---------------------------------------------------------------- Encodings

const ASCII: usize = 1;
const UTF8: usize = 4;
const UTF16: usize = 10;
const MAC_ROMAN: usize = 30;
const ENCODINGS: [(usize, &str); 24] = [
    (30, "Western (Mac OS Roman)"),
    (4, "Unicode (UTF-8)"),
    (10, "Unicode (UTF-16)"),
    (0x9000_0100, "Unicode (UTF-16BE)"),
    (0x9400_0100, "Unicode (UTF-16LE)"),
    (0x8c00_0100, "Unicode (UTF-32)"),
    (0x9800_0100, "Unicode (UTF-32BE)"),
    (0x9c00_0100, "Unicode (UTF-32LE)"),
    (1, "Western (ASCII)"),
    (7, "Non-lossy ASCII"),
    (5, "Western (ISO Latin 1)"),
    (12, "Western (Windows Latin 1)"),
    (2, "Western (NextStep)"),
    (3, "Japanese (EUC)"),
    (8, "Japanese (Windows, DOS)"),
    (21, "Japanese (ISO 2022-JP)"),
    (9, "Central European (ISO Latin 2)"),
    (15, "Central European (Windows Latin 2)"),
    (11, "Cyrillic (Windows)"),
    (13, "Greek (Windows)"),
    (14, "Turkish (Windows Latin 5)"),
    (0x8000_0632, "Chinese (GB 18030)"),
    (0x8000_0a03, "Traditional Chinese (Big 5)"),
    (0x8000_0940, "Korean (EUC)"),
];
fn works(encoding: usize) -> bool {
    crate::encodings::encode("a", encoding, false).is_some()
}
extern "C-unwind" fn encodings(_: Id, _: Sel) -> *const usize {
    static ALL: std::sync::OnceLock<Vec<usize>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| ENCODINGS.iter().map(|e| e.0).filter(|&e| works(e)).chain([0]).collect()).as_ptr()
}
extern "C-unwind" fn encoding_name(_: Id, _: Sel, e: usize) -> Id {
    text(ENCODINGS.iter().find(|x| x.0 == e).map_or("", |x| x.1))
}
extern "C-unwind" fn fastest(_: Id, _: Sel) -> usize {
    UTF16
}
extern "C-unwind" fn smallest(o: Id, _: Sel) -> usize {
    let t = s(o);
    if t.is_ascii() { ASCII } else if crate::encodings::encode(&t, MAC_ROMAN, false).is_some() { MAC_ROMAN } else if t.len() < t.encode_utf16().count() * 2 { UTF8 } else { UTF16 }
}
extern "C-unwind" fn encoding_for(_: Id, _: Sel, data: Id, options: Id, out: *mut Id, lossy: *mut bool) -> usize {
    let b = nsdata_to_vec(data).unwrap_or_default();
    let suggested: Vec<usize> = list(send(options, "objectForKey:", &[text("NSStringEncodingDetectionSuggestedEncodingsKey") as usize])).into_iter().map(|n| send(n, "unsignedIntegerValue", &[]) as usize).collect();
    let marked = match b.as_slice() {
        [0xef, 0xbb, 0xbf, ..] => Some(UTF8),
        [0xff, 0xfe, 0, 0, ..] | [0, 0, 0xfe, 0xff, ..] => Some(0x8c00_0100),
        [0xff, 0xfe, ..] | [0xfe, 0xff, ..] => Some(UTF16),
        _ => None,
    };
    let looks_wide = b.len() >= 4 && b.len() % 2 == 0 && b.iter().filter(|&&c| c == 0).count() * 3 > b.len();
    let wide = looks_wide.then(|| if b[0] == 0 { 0x9000_0100 } else { 0x9400_0100 });
    let all = marked.into_iter().chain(wide).chain([UTF8]).chain(suggested).chain([12, MAC_ROMAN]);
    for e in all {
        if let Some(t) = crate::encodings::decode(&b, e) {
            // SAFETY: places of the caller's.
            unsafe {
                if !out.is_null() {
                    *out = text(&t);
                }
                if !lossy.is_null() {
                    *lossy = false;
                }
            }
            return e;
        }
    }
    0
}
/// Bytes in the encoding programs without Unicode use, kept as long as the string is.
extern "C-unwind" fn c_string(o: Id, _: Sel) -> *const c_char {
    send(o, "UTF8String", &[]) as *const c_char
}
extern "C-unwind" fn c_length(o: Id, _: Sel) -> usize {
    s(o).len()
}
extern "C-unwind" fn get_c_string(o: Id, _: Sel, to: *mut u8) {
    let t = s(o);
    // SAFETY: the caller has room for it and its end.
    unsafe {
        std::ptr::copy_nonoverlapping(t.as_ptr(), to, t.len());
        *to.add(t.len()) = 0;
    }
}
extern "C-unwind" fn from_file(c: Id, _: Sel, path: Id, used: *mut usize, error: *mut Id) -> Id {
    let made = send(send(c, "alloc", &[]), "initWithContentsOfFile:usedEncoding:error:", &[path as usize, used as usize, error as usize]);
    if made.is_null() { NIL } else { objc_autorelease(made) }
}
extern "C-unwind" fn init_from_file(o: Id, _: Sel, path: Id) -> Id {
    send(o, "initWithContentsOfFile:usedEncoding:error:", &[path as usize, 0, 0])
}
extern "C-unwind" fn write_plain(o: Id, _: Sel, path: Id, whole: bool) -> bool {
    asks(o, "writeToFile:atomically:encoding:error:", &[path as usize, whole as usize, UTF8, 0])
}
extern "C-unwind" fn property_list(o: Id, _: Sel) -> Id {
    send(class("NSPropertyListSerialization"), "propertyListWithData:options:format:error:", &[objc_autorelease(nsdata_from_bytes(s(o).as_bytes())) as usize, 0, 0, 0])
}

// ---------------------------------------------------------------- Paths

fn parts(path: &str) -> Vec<String> {
    let mut all: Vec<String> = path.split('/').filter(|p| !p.is_empty()).map(String::from).collect();
    if path.starts_with('/') {
        all.insert(0, "/".into());
    }
    if path.len() > 1 && path.ends_with('/') {
        all.push("/".into());
    }
    all
}
extern "C-unwind" fn components(o: Id, _: Sel) -> Id {
    array(parts(&s(o)).iter().map(|p| text(p)).collect())
}
extern "C-unwind" fn with_components(_: Id, _: Sel, all: Id) -> Id {
    let all: Vec<String> = list(all).into_iter().map(s).filter(|p| !p.is_empty()).collect();
    let joined = all.join("/");
    text(&if all.first().is_some_and(|f| f == "/") { joined.replacen("//", "/", 1) } else { joined })
}
extern "C-unwind" fn with_tilde(o: Id, _: Sel) -> Id {
    let (t, home) = (s(o), std::env::var("HOME").unwrap_or_default());
    match t.strip_prefix(&home) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => text(&format!("~{rest}")),
        _ => o,
    }
}
extern "C-unwind" fn appending_paths(o: Id, _: Sel, more: Id) -> Id {
    array(list(more).into_iter().map(|p| send(o, "stringByAppendingPathComponent:", &[p as usize])).collect())
}
extern "C-unwind" fn get_representation(o: Id, _: Sel, to: *mut u8, room: usize) -> bool {
    let t = s(o);
    if t.len() >= room {
        return false;
    }
    get_c_string(o, std::ptr::null(), to);
    true
}
extern "C-unwind" fn complete_path(o: Id, _: Sel, out: *mut Id, exact: bool, all: *mut Id, kinds: Id) -> usize {
    let t = s(send(o, "stringByExpandingTildeInPath", &[]));
    let (folder, begun) = t.rsplit_once('/').map_or((".", t.as_str()), |(f, b)| (if f.is_empty() { "/" } else { f }, b));
    let kinds: Vec<String> = list(kinds).into_iter().map(s).collect();
    let alike = |n: &str| if exact { n.starts_with(begun) } else { n.to_lowercase().starts_with(&begun.to_lowercase()) };
    let mut found: Vec<String> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| alike(n) && !(begun.is_empty() && n.starts_with('.'))).collect();
    found.retain(|n| kinds.is_empty() || n.rsplit_once('.').is_some_and(|(_, e)| kinds.iter().any(|k| k == e)));
    found.sort();
    let full = |n: &str| format!("{}/{n}", folder.trim_end_matches('/'));
    let same = found.iter().skip(1).fold(found.first().cloned().unwrap_or_default(), |a, b| a.chars().zip(b.chars()).take_while(|(x, y)| x == y).map(|p| p.0).collect());
    // SAFETY: places of the caller's.
    unsafe {
        if !all.is_null() {
            *all = array(found.iter().map(|n| text(&full(n))).collect());
        }
        if !out.is_null() && !found.is_empty() {
            *out = text(&full(&same));
        }
    }
    found.len()
}
extern "C-unwind" fn itself(o: Id, _: Sel, _: isize) -> Id {
    o
}

// ---------------------------------------------------------------- Data

fn bytes(o: Id) -> Vec<u8> {
    nsdata_to_vec(o).unwrap_or_default()
}
extern "C-unwind" fn find_data(o: Id, _: Sel, what: Id, options: usize, r: NSRange) -> NSRange {
    const BACKWARDS: usize = 1;
    const ANCHORED: usize = 2;
    let (all, w) = (bytes(o), bytes(what));
    let nowhere = NSRange { location: NOT_FOUND, length: 0 };
    let Some(r) = checked(r, all.len(), "rangeOfData:options:range:") else { return nowhere };
    let part = &all[r.clone()];
    if w.is_empty() || part.len() < w.len() {
        return nowhere;
    }
    let last = part.len() - w.len();
    let is = |i: &usize| part[*i..*i + w.len()] == w[..];
    let hit = match (options & ANCHORED != 0, options & BACKWARDS != 0) {
        (true, false) => Some(0).filter(is),
        (true, true) => Some(last).filter(is),
        (false, false) => (0..=last).find(is),
        (false, true) => (0..=last).rev().find(is),
    };
    hit.map_or(nowhere, |i| NSRange { location: r.start + i, length: w.len() })
}
extern "C-unwind" fn each_part(o: Id, _: Sel, block: Id) {
    let mut stop = 0u8;
    let (at, n) = (send(o, "bytes", &[]) as u64, send(o, "length", &[]) as u64);
    if n > 0 {
        call(block, &[at, 0, n, &raw mut stop as u64]);
    }
}
extern "C-unwind" fn init_data(o: Id, _: Sel, from: Id) -> Id {
    let b = bytes(from);
    send(o, "initWithBytes:length:", &[b.as_ptr() as usize, b.len()])
}
extern "C-unwind" fn data_with(c: Id, q: Sel, from: Id) -> Id {
    objc_autorelease(init_data(send(c, "alloc", &[]), q, from))
}
/// The bytes are taken into the data's own memory, and given back right away.
extern "C-unwind" fn init_given(o: Id, _: Sel, from: *mut u8, n: usize) -> Id {
    let made = send(o, "initWithBytes:length:", &[from as usize, n]);
    obuntu_abi_darwin::mach_sys::darwin_free(from.cast());
    made
}
extern "C-unwind" fn init_given_block(o: Id, _: Sel, from: *mut u8, n: usize, free: Id) -> Id {
    let made = send(o, "initWithBytes:length:", &[from as usize, n]);
    call(free, &[from as u64, n as u64]);
    made
}
extern "C-unwind" fn data_given(c: Id, q: Sel, from: *mut u8, n: usize) -> Id {
    objc_autorelease(init_given(send(c, "alloc", &[]), q, from, n))
}
extern "C-unwind" fn grow(o: Id, _: Sel, by: usize) {
    send(o, "setLength:", &[send(o, "length", &[]) as usize + by]);
}
extern "C-unwind" fn set_data(o: Id, _: Sel, to: Id) {
    let b = bytes(to);
    send(o, "setLength:", &[0]);
    send(o, "appendBytes:length:", &[b.as_ptr() as usize, b.len()]);
}
extern "C-unwind" fn init_capacity(o: Id, _: Sel, _: usize) -> Id {
    send(o, "init", &[])
}
extern "C-unwind" fn init_length(o: Id, _: Sel, n: usize) -> Id {
    let o = send(o, "init", &[]);
    send(o, "setLength:", &[n]);
    o
}
/// `NSDataCompressionAlgorithm`: Apple's library for it has these by other numbers.
fn squeeze(o: Id, how: isize, back: bool, error: *mut Id) -> Option<Vec<u8>> {
    let r = obuntu_abi_darwin::compression::whole(&bytes(o), match how { 0 => 0x801, 1 => 0x100, 2 => 0x306, _ => 0x205 }, back);
    if r.is_none() && !error.is_null() {
        let code = if back { 5377 } else { 5376 };
        // SAFETY: a place of the caller's.
        unsafe { *error = objc_autorelease(crate::extras::nserror_new("NSCocoaErrorDomain", code, "The data couldn’t be processed.")) };
    }
    r
}
extern "C-unwind" fn compressed(o: Id, _: Sel, how: isize, error: *mut Id) -> Id {
    squeeze(o, how, false, error).map_or(NIL, |b| objc_autorelease(nsdata_from_bytes(&b)))
}
extern "C-unwind" fn decompressed(o: Id, _: Sel, how: isize, error: *mut Id) -> Id {
    squeeze(o, how, true, error).map_or(NIL, |b| objc_autorelease(nsdata_from_bytes(&b)))
}
extern "C-unwind" fn compress(o: Id, q: Sel, how: isize, error: *mut Id) -> bool {
    squeeze(o, how, false, error).map(|b| set_data(o, q, objc_autorelease(nsdata_from_bytes(&b)))).is_some()
}
extern "C-unwind" fn decompress(o: Id, q: Sel, how: isize, error: *mut Id) -> bool {
    squeeze(o, how, true, error).map(|b| set_data(o, q, objc_autorelease(nsdata_from_bytes(&b)))).is_some()
}

pub(crate) fn register() {
    let c = class("NSString");
    methods(c, &[
        ("compare:options:range:locale:", compare_in_locale as P),
        ("commonPrefixWithString:options:", common_prefix as P),
        ("localizedCaseInsensitiveContainsString:", contains_any_case as P),
        ("localizedStandardContainsString:", contains_standard as P),
        ("localizedStandardRangeOfString:", range_standard as P),
        ("uppercaseStringWithLocale:", upper_in as P),
        ("lowercaseStringWithLocale:", lower_in as P),
        ("capitalizedStringWithLocale:", capital_in as P),
        ("localizedUppercaseString", upper_here as P),
        ("localizedLowercaseString", lower_here as P),
        ("localizedCapitalizedString", capital_here as P),
        ("getLineStart:end:contentsEnd:forRange:", line_start as P),
        ("getParagraphStart:end:contentsEnd:forRange:", paragraph_start as P),
        ("lineRangeForRange:", line_range as P),
        ("paragraphRangeForRange:", paragraph_range as P),
        ("enumerateLinesUsingBlock:", each_line as P),
        ("enumerateSubstringsInRange:options:usingBlock:", each_piece as P),
        ("stringByPaddingToLength:withString:startingAtIndex:", padded as P),
        ("stringByReplacingCharactersInRange:withString:", replaced as P),
        ("stringByApplyingTransform:reverse:", transformed as P),
        ("stringByAddingPercentEscapesUsingEncoding:", escape_old as P),
        ("stringByReplacingPercentEscapesUsingEncoding:", unescape_old as P),
        ("fastestEncoding", fastest as P),
        ("smallestEncoding", smallest as P),
        ("cString", c_string as P),
        ("lossyCString", c_string as P),
        ("cStringLength", c_length as P),
        ("getCString:", get_c_string as P),
        ("initWithContentsOfFile:", init_from_file as P),
        ("writeToFile:atomically:", write_plain as P),
        ("propertyList", property_list as P),
        ("propertyListFromStringsFileFormat", property_list as P),
        ("pathComponents", components as P),
        ("stringByAbbreviatingWithTildeInPath", with_tilde as P),
        ("stringsByAppendingPaths:", appending_paths as P),
        ("getFileSystemRepresentation:maxLength:", get_representation as P),
        ("completePathIntoString:caseSensitive:matchesIntoArray:filterTypes:", complete_path as P),
        ("variantFittingPresentationWidth:", itself as P),
    ]);
    class_methods(c, &[
        ("availableStringEncodings", encodings as P),
        ("localizedNameOfStringEncoding:", encoding_name as P),
        ("stringWithContentsOfFile:usedEncoding:error:", from_file as P),
        ("stringEncodingForData:encodingOptions:convertedString:usedLossyConversion:", encoding_for as P),
        ("pathWithComponents:", with_components as P),
    ]);
    methods(class("NSMutableString"), &[("applyTransform:reverse:range:updatedRange:", transform_in_place as P)]);
    let d = class("NSData");
    methods(d, &[
        ("rangeOfData:options:range:", find_data as P),
        ("enumerateByteRangesUsingBlock:", each_part as P),
        ("initWithData:", init_data as P),
        ("initWithBytesNoCopy:length:", init_given as P),
        ("initWithBytesNoCopy:length:deallocator:", init_given_block as P),
        ("compressedDataUsingAlgorithm:error:", compressed as P),
        ("decompressedDataUsingAlgorithm:error:", decompressed as P),
    ]);
    class_methods(d, &[("dataWithData:", data_with as P), ("dataWithBytesNoCopy:length:", data_given as P)]);
    methods(class("NSMutableData"), &[
        ("increaseLengthBy:", grow as P),
        ("setData:", set_data as P),
        ("initWithCapacity:", init_capacity as P),
        ("initWithLength:", init_length as P),
        ("compressUsingAlgorithm:error:", compress as P),
        ("decompressUsingAlgorithm:error:", decompress as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(t: &str, kind: usize) -> Vec<String> {
        let u: Vec<u16> = t.encode_utf16().collect();
        pieces(&u, 0..u.len(), kind).into_iter().map(|p| String::from_utf16(&u[p.0]).unwrap()).collect()
    }

    #[test]
    fn text_is_cut_changed_and_squeezed() {
        crate::init_foundation_classes();
        assert_eq!(cut("one\r\ntwo\n\nlast", 0), ["one", "two", "", "last"]);
        assert_eq!(cut("It's a dog, 3.5 cats.", 3), ["It's", "a", "dog", "3.5", "cats"]);
        assert_eq!(cut("First one. Second! Third?", 4), ["First one.", "Second!", "Third?"]);
        assert_eq!(cut("ae\u{301}👩\u{200d}👧", 2), ["a", "e\u{301}", "👩\u{200d}👧"]);
        assert_eq!(s(padded(text("ab"), std::ptr::null(), 7, text("123"), 1)), "ab23123");
        assert_eq!(s(transformed(text("Привет"), std::ptr::null(), text("Cyrillic-Latin"), false)), "Privet");
        assert_eq!(s(upper_in(text("straße"), std::ptr::null(), NIL)), "STRASSE");
        assert_eq!(parts("/usr//lib/"), ["/", "usr", "lib", "/"]);
        assert_eq!(s(with_components(NIL, std::ptr::null(), components(text("/usr/lib"), std::ptr::null()))), "/usr/lib");
        let d = objc_autorelease(nsdata_from_bytes(&b"hello hello hello ".repeat(40)));
        for how in 0..4 {
            let small = compressed(d, std::ptr::null(), how, std::ptr::null_mut());
            assert!(!small.is_null() && bytes(small).len() < 200, "{how}");
            assert_eq!(bytes(decompressed(small, std::ptr::null(), how, std::ptr::null_mut())), bytes(d));
        }
    }
}
