//! `CFString`'s bytes in other encodings, and finding and comparing text, all counted in
//! characters of 16 bits as Core Foundation does.

use crate::cf_api::to_ns_encoding;
use crate::strings::NSRange;
use crate::support::*;
use crate::toll_free::Ref;
use obuntu_abi_darwin::cf_extra::{new_cf_string_from_str, CfRange};
use std::collections::HashMap;
use std::ffi::{c_char, c_void};

const UTF8: u32 = 0x0800_0100;
const ASCII: u32 = 0x0600;
const UTF16: u32 = 0x0100;
const UTF16_BE: u32 = 0x1000_0100;
const UTF16_LE: u32 = 0x1400_0100;
const UTF32: u32 = 0x0c00_0100;
const UTF32_BE: u32 = 0x1800_0100;
const UTF32_LE: u32 = 0x1c00_0100;

fn units(s: Ref) -> Vec<u16> {
    string(s as Id).unwrap_or_default().encode_utf16().collect()
}
fn whole(r: CfRange, of: usize) -> std::ops::Range<usize> {
    let from = (r.location.max(0) as usize).min(of);
    from..from.saturating_add(r.length.max(0) as usize).min(of)
}

/// One character's bytes; nothing if the encoding does not have it.
fn char_bytes(c: char, e: u32) -> Option<Vec<u8>> {
    let mut two = [0; 2];
    Some(match e {
        UTF8 => c.to_string().into_bytes(),
        UTF16 | UTF16_LE => c.encode_utf16(&mut two).iter().flat_map(|u| u.to_le_bytes()).collect(),
        UTF16_BE => c.encode_utf16(&mut two).iter().flat_map(|u| u.to_be_bytes()).collect(),
        UTF32 | UTF32_LE => (c as u32).to_le_bytes().to_vec(),
        UTF32_BE => (c as u32).to_be_bytes().to_vec(),
        _ if c.is_ascii() => vec![c as u8],
        _ => return crate::encodings::encode(c.encode_utf8(&mut [0; 4]), to_ns_encoding(e), false),
    })
}
/// As much of the text as goes into `room`, and how many of its characters that is. Those the
/// encoding does not have become `loss`, or end it when that is nothing.
fn bytes_of(text: &[u16], e: u32, loss: u8, external: bool, room: usize) -> (Vec<u8>, usize) {
    let mark: &[u8] = match e {
        UTF16 if external => &[0xff, 0xfe],
        UTF32 if external => &[0xff, 0xfe, 0, 0],
        _ => &[],
    };
    let mut out = if mark.len() <= room { mark.to_vec() } else { return (Vec::new(), 0) };
    let mut done = 0;
    for c in char::decode_utf16(text.iter().copied()) {
        let c = c.unwrap_or('\u{fffd}');
        let Some(b) = char_bytes(c, e).or_else(|| (loss != 0).then(|| vec![loss])) else { break };
        if out.len() + b.len() > room {
            break;
        }
        out.extend(b);
        done += c.len_utf16();
    }
    (out, done)
}
fn text_of(b: &[u8], e: u32, external: bool) -> Option<String> {
    let after = |mark: &[u8]| b.strip_prefix(mark).filter(|_| external);
    let wide = |b: &[u8], from: fn([u8; 2]) -> u16| b.len().is_multiple_of(2).then(|| String::from_utf16_lossy(&b.chunks_exact(2).map(|c| from([c[0], c[1]])).collect::<Vec<_>>()));
    let wider = |b: &[u8], from: fn([u8; 4]) -> u32| b.len().is_multiple_of(4).then(|| b.chunks_exact(4).map(|c| char::from_u32(from([c[0], c[1], c[2], c[3]])).unwrap_or('\u{fffd}')).collect::<String>());
    match e {
        UTF8 => String::from_utf8(after(b"\xef\xbb\xbf").unwrap_or(b).to_vec()).ok(),
        UTF16_LE => wide(b, u16::from_le_bytes),
        UTF16_BE => wide(b, u16::from_be_bytes),
        // Marked with which way round it is, or else as this processor has it.
        UTF16 => match after(&[0xfe, 0xff]) {
            Some(b) => wide(b, u16::from_be_bytes),
            None => wide(after(&[0xff, 0xfe]).unwrap_or(b), u16::from_le_bytes),
        },
        UTF32_LE => wider(b, u32::from_le_bytes),
        UTF32_BE => wider(b, u32::from_be_bytes),
        UTF32 => match after(&[0, 0, 0xfe, 0xff]) {
            Some(b) => wider(b, u32::from_be_bytes),
            None => wider(after(&[0xff, 0xfe, 0, 0]).unwrap_or(b), u32::from_le_bytes),
        },
        _ if b.is_ascii() => String::from_utf8(b.to_vec()).ok(),
        ASCII => None,
        _ => crate::encodings::decode(b, to_ns_encoding(e)),
    }
}

extern "C" fn get_bytes(s: Ref, r: CfRange, e: u32, loss: u8, external: bool, to: *mut u8, room: isize, used: *mut isize) -> isize {
    let all = units(s);
    let room = if to.is_null() { usize::MAX } else { room.max(0) as usize };
    let (b, done) = bytes_of(&all[whole(r, all.len())], e, loss, external, room);
    // SAFETY: the caller's places, as large as it says.
    unsafe {
        if !to.is_null() {
            std::ptr::copy_nonoverlapping(b.as_ptr(), to, b.len());
        }
        if let Some(u) = used.as_mut() {
            *u = b.len() as isize;
        }
    }
    done as isize
}
extern "C" fn with_bytes(_: Ref, b: *const u8, n: isize, e: u32, external: bool) -> *mut c_void {
    // SAFETY: the caller's bytes.
    let b = if b.is_null() || n <= 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(b, n as usize) } };
    text_of(b, e, external).map_or(NIL, |t| new_cf_string_from_str(&t))
}
extern "C-unwind" fn with_c_string(_: Ref, s: *const c_char, e: u32) -> *mut c_void {
    if s.is_null() {
        return NIL;
    }
    // SAFETY: the caller's text.
    text_of(unsafe { std::ffi::CStr::from_ptr(s) }.to_bytes(), e, false).map_or(NIL, |t| new_cf_string_from_str(&t))
}
/// Bytes given away with the text made of them. The text has a copy, so they go at once.
fn let_go(b: *const c_void, by: Ref) {
    unsafe extern "C" {
        fn free(p: *mut c_void);
    }
    // With no allocator named it is the usual one, `malloc`'s; another is the null one or an app's.
    if by.is_null() && !b.is_null() {
        // SAFETY: the caller gave it up.
        unsafe { free(b.cast_mut()) };
    }
}
extern "C" fn with_bytes_taken(a: Ref, b: *const u8, n: isize, e: u32, external: bool, by: Ref) -> *mut c_void {
    let s = with_bytes(a, b, n, e, external);
    if !s.is_null() {
        let_go(b.cast(), by);
    }
    s
}
extern "C-unwind" fn with_c_string_taken(a: Ref, c: *const c_char, e: u32, by: Ref) -> *mut c_void {
    let s = with_c_string(a, c, e);
    if !s.is_null() {
        let_go(c.cast(), by);
    }
    s
}
extern "C" fn get_c_string(s: Ref, to: *mut c_char, room: isize, e: u32) -> bool {
    if s.is_null() || to.is_null() || room <= 0 {
        return false;
    }
    let all = units(s);
    let (b, done) = bytes_of(&all, e, 0, false, room as usize - 1);
    let fits = done == all.len();
    // SAFETY: room for the text and its end.
    unsafe {
        if fits {
            std::ptr::copy_nonoverlapping(b.as_ptr(), to.cast(), b.len());
        }
        *to.add(if fits { b.len() } else { 0 }) = 0;
    }
    fits
}

fn to_range(r: NSRange) -> CfRange {
    CfRange { location: r.location as isize, length: r.length as isize }
}
fn found(s: Ref, what: Ref, r: CfRange, options: usize, most: usize) -> Vec<CfRange> {
    if s.is_null() || what.is_null() {
        return Vec::new();
    }
    let r = NSRange { location: r.location.max(0) as usize, length: r.length.max(0) as usize };
    crate::string_search::places(s as Id, what as Id, options, r, most).into_iter().map(to_range).collect()
}
const ALL: CfRange = CfRange { location: 0, length: isize::MAX };
extern "C" fn find(s: Ref, what: Ref, options: usize) -> CfRange {
    found(s, what, ALL, options, 1).pop().unwrap_or(CfRange { location: -1, length: 0 })
}
fn tell(r: Option<CfRange>, out: *mut CfRange) -> bool {
    // SAFETY: a place of the caller's, or null.
    if let (Some(r), Some(out)) = (r, unsafe { out.as_mut() }) {
        *out = r;
    }
    r.is_some()
}
extern "C" fn find_with(s: Ref, what: Ref, r: CfRange, options: usize, out: *mut CfRange) -> bool {
    tell(found(s, what, r, options, 1).pop(), out)
}
extern "C" fn find_with_locale(s: Ref, what: Ref, r: CfRange, options: usize, _locale: Ref, out: *mut CfRange) -> bool {
    find_with(s, what, r, options, out)
}
extern "C" fn find_of_set(s: Ref, set: Ref, r: CfRange, options: usize, out: *mut CfRange) -> bool {
    if s.is_null() || set.is_null() {
        return false;
    }
    let r = NSRange { location: r.location.max(0) as usize, length: r.length.max(0) as usize };
    let f = crate::string_search::find_of(s as Id, std::ptr::null(), set as Id, options, r);
    tell(Some(f).filter(|f| f.location != NOT_FOUND).map(to_range), out)
}
/// The places are kept for good, as nothing says when the last of them is let go.
extern "C" fn find_all(_: Ref, s: Ref, what: Ref, r: CfRange, options: usize) -> *mut c_void {
    let all = found(s, what, r, options, usize::MAX);
    if all.is_empty() {
        return NIL;
    }
    let all: Vec<*const c_void> = Box::leak(all.into_boxed_slice()).iter().map(|r| std::ptr::from_ref(r).cast()).collect();
    obuntu_abi_darwin::cf::cf_array_create(std::ptr::null(), all.as_ptr(), all.len() as isize, std::ptr::null())
}

extern "C" fn compare(a: Ref, b: Ref, options: usize) -> isize {
    compare_part(a, b, ALL, options, std::ptr::null())
}
extern "C" fn compare_with(a: Ref, b: Ref, r: CfRange, options: usize) -> isize {
    compare_part(a, b, r, options, std::ptr::null())
}
extern "C" fn compare_part(a: Ref, b: Ref, r: CfRange, options: usize, locale: Ref) -> isize {
    if a.is_null() || b.is_null() {
        return (!a.is_null() as isize) - (!b.is_null() as isize);
    }
    const LOCALIZED: usize = 32;
    let all = units(a);
    let part = text(&String::from_utf16_lossy(&all[whole(r, all.len())]));
    let answer = if options & LOCALIZED != 0 && locale.is_null() {
        send(part, "localizedCompare:", &[b as usize])
    } else {
        send(part, "compare:options:", &[b as usize, options])
    };
    answer as isize
}

pub fn symbols(syms: &mut HashMap<&'static str, usize>) {
    let all: [(&'static str, P); 16] = [
        ("_CFStringGetBytes", get_bytes as P),
        ("_CFStringCreateWithBytes", with_bytes as P),
        ("_CFStringCreateWithBytesNoCopy", with_bytes_taken as P),
        ("_CFStringCreateWithCString", with_c_string as P),
        ("_CFStringCreateWithCStringNoCopy", with_c_string_taken as P),
        ("_CFStringGetCString", get_c_string as P),
        ("_CFStringFind", find as P),
        ("_CFStringFindWithOptions", find_with as P),
        ("_CFStringFindWithOptionsAndLocale", find_with_locale as P),
        ("_CFStringFindCharacterFromSet", find_of_set as P),
        ("_CFStringCreateArrayWithFindResults", find_all as P),
        ("_CFStringCompare", compare as P),
        ("_CFStringCompareWithOptions", compare_with as P),
        ("_CFStringCompareWithOptionsAndLocale", compare_part as P),
        ("_CFStringHasPrefix", has_prefix as P),
        ("_CFStringHasSuffix", has_suffix as P),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}
extern "C" fn has_prefix(s: Ref, p: Ref) -> bool {
    !s.is_null() && !p.is_null() && units(s).starts_with(&units(p))
}
extern "C" fn has_suffix(s: Ref, p: Ref) -> bool {
    !s.is_null() && !p.is_null() && units(s).ends_with(&units(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_are_in_the_encoding_asked_for() {
        crate::init_foundation_classes();
        let s = text("aé😀b") as Ref;
        let get = |e: u32, loss: u8, external: bool, room: usize| {
            let (mut b, mut used) = (vec![0u8; room], -1);
            let done = get_bytes(s, ALL, e, loss, external, b.as_mut_ptr(), room as isize, &mut used);
            b.truncate(used as usize);
            (done, b)
        };
        assert_eq!(get(UTF32, 0, false, 64), (5, [0x61u32, 0xe9, 0x1f600, 0x62].iter().flat_map(|c| c.to_le_bytes()).collect()));
        assert_eq!(get(UTF16, 0, true, 6), (2, b"\xff\xfea\0\xe9\0".to_vec()), "only whole characters");
        const LATIN1: u32 = 0x0201;
        assert_eq!(get(LATIN1, 0, false, 64), (2, b"a\xe9".to_vec()), "it stops at what is not in it");
        assert_eq!(get(LATIN1, b'?', false, 64), (5, b"a\xe9?b".to_vec()));
        // How much there is to come, before there is a place for it.
        let mut n = 0;
        assert_eq!((get_bytes(s, ALL, UTF8, 0, false, std::ptr::null_mut(), 0, &mut n), n), (5, 8));
        let back = |b: &[u8], e, x| string(objc_autorelease(with_bytes(std::ptr::null(), b.as_ptr(), b.len() as isize, e, x)));
        assert_eq!(back(b"\xfe\xff\0a\0\xe9", UTF16, true).as_deref(), Some("aé"));
        assert_eq!(back(b"\xe9", LATIN1, false).as_deref(), Some("é"));
        assert_eq!(back(b"\xe9", UTF8, false), None);
        let mut c = [1 as c_char; 4];
        assert!(!get_c_string(s, c.as_mut_ptr(), 4, UTF8) && c[0] == 0);
        assert!(get_c_string(text("aé") as Ref, c.as_mut_ptr(), 4, UTF8));
    }

    #[test]
    fn text_is_found_by_characters() {
        crate::init_foundation_classes();
        let (s, a) = (text("éa😀Ab") as Ref, text("A") as Ref);
        let at = |r: CfRange| (r.location, r.length);
        assert_eq!((at(find(s, a, 0)), at(find(s, a, 1)), at(find(s, text("x") as Ref, 0))), ((4, 1), (1, 1), (-1, 0)));
        let mut r = ALL;
        assert!(find_with(s, a, CfRange { location: 2, length: 3 }, 1, &mut r) && at(r) == (4, 1));
        let all = find_all(std::ptr::null(), s, a, ALL, 1);
        assert_eq!(obuntu_abi_darwin::cf::cf_array_get_count(all), 2);
        assert_eq!(compare(text("abc") as Ref, text("ABD") as Ref, 1), -1);
        assert_eq!(compare_with(text("xxabc") as Ref, text("ABC") as Ref, CfRange { location: 2, length: 3 }, 1), 0);
    }
}
