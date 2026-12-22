//! `String`, `Substring`, `Character` and `Unicode.Scalar` operations beyond the basics in
//! `stdlib`: iteration and indexing by grapheme cluster, the `Substring` views, `_StringGuts`
//! slow paths, and character properties.
//!
//! `Substring` is `Slice<String>`: `{ startIndex, endIndex, _StringGuts }`. `String.Index` keeps
//! the UTF-8 offset in bits 16 and up; the low bits say what the index is known to be aligned to.

#![allow(non_snake_case)]

use super::abi::{self, rd64, rd8, wr16, wr64, Frame};
use super::{interop, metadata, stdlib};
use crate::frameworks::corefoundation::cf::bridge;

// ---------------------------------------------------------------- access to string contents

/// Run `body` on the UTF-8 of a string, without copying when its storage is contiguous.
pub fn with_str<R>(w0: u64, w1: u64, body: impl FnOnce(&str) -> R) -> R {
    if stdlib::string_is_small(w1) {
        let mut b = [0u8; 16];
        b[..8].copy_from_slice(&w0.to_le_bytes());
        b[8..].copy_from_slice(&w1.to_le_bytes());
        let n = (b[15] & 0xf) as usize;
        return body(unsafe { std::str::from_utf8_unchecked(&b[..n]) });
    }
    if let Some((p, n)) = stdlib::string_contiguous_utf8(w0, w1) {
        return body(unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(p as *const u8, n)) });
    }
    body(&stdlib::string_to_rust(w0, w1))
}

const SCALAR_ALIGNED: u64 = 1;
const CHARACTER_ALIGNED: u64 = 2;
const UTF8: u64 = 4;

fn offset(index: u64) -> usize {
    (index >> 16) as usize
}
fn character_index(offset: usize) -> u64 {
    (offset as u64) << 16 | SCALAR_ALIGNED | CHARACTER_ALIGNED | UTF8
}
fn scalar_index(offset: usize) -> u64 {
    (offset as u64) << 16 | SCALAR_ALIGNED | UTF8
}

/// `offset` moved back to the start of the scalar it falls in.
fn align(s: &str, mut offset: usize) -> usize {
    offset = offset.min(s.len());
    while !s.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

// ---------------------------------------------------------------- normalization

/// Canonical (NFC) or compatibility (NFKC) composition, by libunistring.
pub fn compose(s: &str, compatibility: bool) -> String {
    type Normalize = unsafe extern "C" fn(*const u8, *const u8, usize, *mut u8, *mut usize) -> *mut u8;
    extern "C" {
        fn dlopen(name: *const std::ffi::c_char, flags: i32) -> *mut std::ffi::c_void;
        fn dlsym(lib: *mut std::ffi::c_void, name: *const std::ffi::c_char) -> *mut std::ffi::c_void;
        fn free(p: *mut u8);
    }
    static LIB: std::sync::OnceLock<Option<(usize, usize, usize)>> = std::sync::OnceLock::new();
    let lib = LIB.get_or_init(|| unsafe {
        let h = [c"libunistring.so.5", c"libunistring.so.2"].iter().map(|n| dlopen(n.as_ptr(), 2)).find(|h| !h.is_null())?;
        let f = |n: &std::ffi::CStr| Some(dlsym(h, n.as_ptr()) as usize).filter(|&p| p != 0);
        Some((f(c"u8_normalize")?, f(c"uninorm_nfc")?, f(c"uninorm_nfkc")?))
    });
    if s.is_ascii() {
        return s.to_string();
    }
    let Some((normalize, nfc, nfkc)) = *lib else { abi::fatal("Unicode normalization needs libunistring") };
    let normalize: Normalize = unsafe { std::mem::transmute(normalize) };
    let mut n = 0usize;
    let form = if compatibility { nfkc } else { nfc } as *const u8;
    let p = unsafe { normalize(form, s.as_ptr(), s.len(), std::ptr::null_mut(), &mut n) };
    if p.is_null() {
        return s.to_string();
    }
    let out = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, n) }).into_owned();
    unsafe { free(p) };
    out
}

// String._withNFCCodeUnits(_ f: (UInt8) throws -> Void) rethrows
extern "C" fn body_nfc_units(f: &mut Frame) {
    let (func, context) = (f.arg(0), f.arg(1));
    let s = with_str(f.arg(2), f.arg(3), |s| compose(s, false));
    for b in s.bytes() {
        let mut c = abi::SwiftCall { func, self_: context, ..Default::default() };
        c.gpr[0] = b as u64;
        abi::invoke(&mut c);
        if c.error != 0 {
            f.error = c.error;
            return;
        }
    }
}
crate::swift_entry!(obuntu_str_nfc_units, body_nfc_units);

// ---------------------------------------------------------------- grapheme clusters

/// Scalars that always continue the cluster before them (Extend, SpacingMark, ZWJ).
pub fn extends(c: char) -> bool {
    matches!(c as u32,
        0x0300..=0x036f | 0x0483..=0x0489 | 0x0591..=0x05bd | 0x05bf | 0x05c1..=0x05c2 | 0x05c4..=0x05c5 | 0x05c7
        | 0x0610..=0x061a | 0x064b..=0x065f | 0x0670 | 0x06d6..=0x06dc | 0x06df..=0x06e4 | 0x06e7..=0x06e8 | 0x06ea..=0x06ed
        | 0x0900..=0x0903 | 0x093a..=0x093c | 0x093e..=0x094f | 0x0951..=0x0957 | 0x0962..=0x0963
        | 0x0981..=0x0983 | 0x09bc | 0x09be..=0x09cd | 0x09d7 | 0x0a01..=0x0a03 | 0x0a3c..=0x0a51 | 0x0abc | 0x0abe..=0x0acd
        | 0x0b01..=0x0b03 | 0x0b3c | 0x0b3e..=0x0b57 | 0x0bbe..=0x0bcd | 0x0c00..=0x0c04 | 0x0c3e..=0x0c56 | 0x0cbc | 0x0cbe..=0x0cd6
        | 0x0d00..=0x0d03 | 0x0d3b..=0x0d3c | 0x0d3e..=0x0d4d | 0x0e31 | 0x0e33..=0x0e3a | 0x0e47..=0x0e4e | 0x0eb1 | 0x0eb3..=0x0ebc | 0x0ec8..=0x0ece
        | 0x0f18..=0x0f19 | 0x0f35 | 0x0f37 | 0x0f39 | 0x0f3e..=0x0f3f | 0x0f71..=0x0f84 | 0x0f86..=0x0f87 | 0x0f8d..=0x0fbc
        | 0x102d..=0x103e | 0x1056..=0x1059 | 0x135d..=0x135f | 0x17b4..=0x17d3 | 0x180b..=0x180d | 0x1ab0..=0x1aff | 0x1b00..=0x1b04
        | 0x1b34..=0x1b44 | 0x1dc0..=0x1dff | 0x200c..=0x200d | 0x20d0..=0x20f0 | 0x2cef..=0x2cf1 | 0x302a..=0x302f | 0x3099..=0x309a
        | 0xa66f..=0xa672 | 0xa674..=0xa67d | 0xa69e..=0xa69f | 0xa8e0..=0xa8f1 | 0xfe00..=0xfe0f | 0xfe20..=0xfe2f | 0xff9e..=0xff9f
        | 0x1f3fb..=0x1f3ff | 0xe0020..=0xe007f | 0xe0100..=0xe01ef)
}

#[derive(PartialEq, Clone, Copy)]
enum Hangul {
    L,
    V,
    T,
    Lv,
    Lvt,
    No,
}
fn hangul(c: char) -> Hangul {
    match c as u32 {
        0x1100..=0x115f | 0xa960..=0xa97c => Hangul::L,
        0x1160..=0x11a7 | 0xd7b0..=0xd7c6 => Hangul::V,
        0x11a8..=0x11ff | 0xd7cb..=0xd7fb => Hangul::T,
        u @ 0xac00..=0xd7a3 => if (u - 0xac00) % 28 == 0 { Hangul::Lv } else { Hangul::Lvt },
        _ => Hangul::No,
    }
}
fn is_regional(c: char) -> bool {
    matches!(c as u32, 0x1f1e6..=0x1f1ff)
}
fn is_pictographic(c: char) -> bool {
    matches!(c as u32, 0xa9 | 0xae | 0x203c | 0x2049 | 0x2122 | 0x2139 | 0x2194..=0x21aa | 0x231a..=0x2328 | 0x23cf..=0x23f3 | 0x23f8..=0x23fa
        | 0x24c2 | 0x25aa..=0x25fe | 0x2600..=0x27bf | 0x2934..=0x2935 | 0x2b05..=0x2b55 | 0x3030 | 0x303d | 0x3297 | 0x3299
        | 0x1f000..=0x1f0ff | 0x1f10d..=0x1f1e5 | 0x1f200..=0x1f3fa | 0x1f400..=0x1faff)
}

/// End of the extended grapheme cluster starting at `start` (UAX #29).
pub fn cluster_end(s: &str, start: usize) -> usize {
    let b = s.as_bytes();
    if start >= b.len() {
        return b.len();
    }
    // two ASCII bytes in a row: only CR LF stays together
    if b[start] < 0x80 && b.get(start + 1).map(|&n| n < 0x80).unwrap_or(true) {
        return start + if b[start] == b'\r' && b.get(start + 1) == Some(&b'\n') { 2 } else { 1 };
    }
    let mut chars = s[start..].char_indices();
    let Some((_, mut prev)) = chars.next() else { return b.len() };
    let mut regional = is_regional(prev) as u32;
    // an emoji followed by any number of Extend, then ZWJ, joins with the next emoji
    let mut emoji = is_pictographic(prev);
    for (i, c) in chars {
        let joined = match (hangul(prev), hangul(c)) {
            (Hangul::L, Hangul::L | Hangul::V | Hangul::Lv | Hangul::Lvt) => true,
            (Hangul::Lv | Hangul::V, Hangul::V | Hangul::T) => true,
            (Hangul::Lvt | Hangul::T, Hangul::T) => true,
            _ => false,
        };
        let keep = !prev.is_control()
            && (extends(c) || joined || is_regional(c) && regional == 1 || prev == '\u{200d}' && emoji && is_pictographic(c));
        if !keep {
            return start + i;
        }
        if is_regional(c) {
            regional += 1;
        }
        if !extends(c) {
            emoji = is_pictographic(c);
        }
        prev = c;
    }
    b.len()
}

/// Start of the cluster ending at `end`, within `s[from..]`.
fn cluster_start(s: &str, from: usize, end: usize) -> usize {
    let b = s.as_bytes();
    if end <= from {
        return from;
    }
    if b[end - 1] < 0x80 && (end - 1 == from || b[end - 2] < 0x80) {
        return end - if end - from >= 2 && b[end - 1] == b'\n' && b[end - 2] == b'\r' { 2 } else { 1 };
    }
    // clusters can be told apart only from a known boundary: an ASCII character before is one
    let mut at = end - 1;
    while at > from && b[at] >= 0x80 {
        at -= 1;
    }
    loop {
        let next = cluster_end(&s[..end], at);
        if next >= end {
            return at;
        }
        at = next;
    }
}

/// Move `n` clusters from `at`, staying inside `lo..hi`; `None` when that leaves the string.
fn advance(s: &str, lo: usize, hi: usize, at: usize, n: i64) -> Option<usize> {
    let mut at = align(s, at);
    for _ in 0..n.unsigned_abs() {
        if n > 0 {
            if at >= hi {
                return None;
            }
            at = cluster_end(&s[..hi], at);
        } else {
            if at <= lo {
                return None;
            }
            at = cluster_start(s, lo, at);
        }
    }
    Some(at)
}

fn distance(s: &str, from: usize, to: usize) -> i64 {
    let (a, b, sign) = if from <= to { (from, to, 1) } else { (to, from, -1) };
    let (mut at, mut n) = (align(s, a), 0);
    while at < b {
        at = cluster_end(s, at);
        n += 1;
    }
    n * sign
}

fn out_of_bounds() -> ! {
    abi::fatal("String index is out of bounds")
}

fn ret_string(f: &mut Frame, s: &str) {
    let (w0, w1) = stdlib::rust_to_string(s);
    f.ret2(w0, w1);
}

// ---------------------------------------------------------------- String

// String.Iterator.next() -> Character?   self = { guts, position: Int, end: Int }
extern "C" fn body_iterator_next(f: &mut Frame) {
    let it = f.self_;
    let (w0, w1, at, end) = (rd64(it), rd64(it + 8), rd64(it + 16) as usize, rd64(it + 24) as usize);
    if at >= end {
        f.ret2(0, 0);
        return;
    }
    with_str(w0, w1, |s| {
        let next = cluster_end(&s[..end.min(s.len())], at);
        wr64(it + 16, next as u64);
        ret_string(f, &s[at..next]);
    });
}
crate::swift_entry!(obuntu_str_iterator_next, body_iterator_next);

// String.index(after:), (before:), (_:offsetBy:), (_:offsetBy:limitedBy:), distance(from:to:), subscript(Index)
extern "C" fn body_str_index_after(f: &mut Frame) {
    let i = with_str(f.arg(1), f.arg(2), |s| advance(s, 0, s.len(), offset(f.arg(0)), 1));
    f.ret1(character_index(i.unwrap_or_else(|| out_of_bounds())));
}
crate::swift_entry!(obuntu_str_index_after, body_str_index_after);
extern "C" fn body_str_index_before(f: &mut Frame) {
    let i = with_str(f.arg(1), f.arg(2), |s| advance(s, 0, s.len(), offset(f.arg(0)), -1));
    f.ret1(character_index(i.unwrap_or_else(|| out_of_bounds())));
}
crate::swift_entry!(obuntu_str_index_before, body_str_index_before);
extern "C" fn body_str_index_by(f: &mut Frame) {
    let i = with_str(f.arg(2), f.arg(3), |s| advance(s, 0, s.len(), offset(f.arg(0)), f.arg(1) as i64));
    f.ret1(character_index(i.unwrap_or_else(|| out_of_bounds())));
}
crate::swift_entry!(obuntu_str_index_by, body_str_index_by);

/// `index(_:offsetBy:limitedBy:)`: nil if moving `n` would pass `limit`.
fn limited(s: &str, lo: usize, hi: usize, i: u64, n: i64, limit: u64) -> Option<usize> {
    let (from, limit) = (align(s, offset(i)), offset(limit));
    let to = advance(s, lo, hi, from, n);
    let blocking = if n >= 0 { limit >= from } else { limit <= from };
    match to {
        Some(t) if blocking && (n >= 0 && t > limit || n < 0 && t < limit) => None,
        None if !blocking => out_of_bounds(),
        t => t,
    }
}
fn ret_optional_index(f: &mut Frame, i: Option<usize>) {
    match i {
        Some(i) => f.ret2(character_index(i), 0),
        None => f.ret2(0, 1),
    }
}
extern "C" fn body_str_index_by_limited(f: &mut Frame) {
    let i = with_str(f.arg(3), f.arg(4), |s| limited(s, 0, s.len(), f.arg(0), f.arg(1) as i64, f.arg(2)));
    ret_optional_index(f, i);
}
crate::swift_entry!(obuntu_str_index_by_limited, body_str_index_by_limited);
extern "C" fn body_str_distance(f: &mut Frame) {
    let d = with_str(f.arg(2), f.arg(3), |s| distance(s, offset(f.arg(0)), offset(f.arg(1))));
    f.ret1(d as u64);
}
crate::swift_entry!(obuntu_str_distance, body_str_distance);
extern "C" fn body_str_character(f: &mut Frame) {
    let i = offset(f.arg(0));
    with_str(f.arg(1), f.arg(2), |s| {
        if i >= s.len() {
            out_of_bounds();
        }
        let i = align(s, i);
        ret_string(f, &s[i..cluster_end(s, i)]);
    });
}
crate::swift_entry!(obuntu_str_character, body_str_character);

// String.subscript(Range<Index>) -> Substring
extern "C" fn body_str_slice(f: &mut Frame) {
    let (lo, hi, w0, w1) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    stdlib::string_retain(w0, w1);
    f.ret = [lo, hi, w0, w1];
}
crate::swift_entry!(obuntu_str_slice, body_str_slice);

// String._fromSubstring(_:)
extern "C" fn body_str_from_substring(f: &mut Frame) {
    substring(f, 0, |f, s| ret_string(f, s));
}
crate::swift_entry!(obuntu_str_from_substring, body_str_from_substring);

// String.isEmpty
extern "C" fn body_str_is_empty(f: &mut Frame) {
    f.ret1(with_str(f.arg(0), f.arg(1), |s| s.is_empty()) as u64);
}
crate::swift_entry!(obuntu_str_is_empty, body_str_is_empty);

// String(unsafeUninitializedCapacity:initializingUTF8With:)  (capacity, closure, context) -> rethrows String
extern "C" fn body_str_uninitialized(f: &mut Frame) {
    let mut buf = vec![0u8; f.arg(0) as usize + 1];
    let mut c = abi::SwiftCall { func: f.arg(1), self_: f.arg(2), ..Default::default() };
    c.gpr[0] = buf.as_mut_ptr() as u64;
    c.gpr[1] = f.arg(0);
    abi::invoke(&mut c);
    f.error = c.error;
    if c.error == 0 {
        ret_string(f, &String::from_utf8_lossy(&buf[..(c.ret[0] as usize).min(buf.len() - 1)]));
    }
}
crate::swift_entry!(obuntu_str_uninitialized, body_str_uninitialized);

// String(_builtinStringLiteral:utf8CodeUnitCount:isASCII:)
extern "C" fn body_str_literal(f: &mut Frame) {
    let b = unsafe { std::slice::from_raw_parts(f.arg(0) as *const u8, f.arg(1) as usize) };
    ret_string(f, unsafe { std::str::from_utf8_unchecked(b) });
}
crate::swift_entry!(obuntu_str_literal, body_str_literal);

// ---------------------------------------------------------------- _StringGuts

extern "C" fn body_guts_is_ascii(f: &mut Frame) {
    let (w0, w1) = (f.arg(0), f.arg(1));
    let contiguous = stdlib::string_is_small(w1) || stdlib::string_contiguous_utf8(w0, w1).is_some();
    f.ret1((contiguous && with_str(w0, w1, |s| s.is_ascii())) as u64);
}
crate::swift_entry!(obuntu_guts_is_ascii, body_guts_is_ascii);

// copyUTF8(into: UnsafeMutableBufferPointer<UInt8>) -> Int?   nil when it does not fit
extern "C" fn body_guts_copy(f: &mut Frame) {
    let (dst, room) = (f.arg(0), f.arg(1) as usize);
    let n = with_str(f.arg(2), f.arg(3), |s| {
        (s.len() <= room).then(|| {
            unsafe { std::ptr::copy_nonoverlapping(s.as_ptr(), dst as *mut u8, s.len()) };
            s.len()
        })
    });
    match n {
        Some(n) => f.ret2(n as u64, 0),
        None => f.ret2(0, 1),
    }
}
crate::swift_entry!(obuntu_guts_copy, body_guts_copy);

// _slowWithCString<R>(_ body: (UnsafePointer<Int8>) throws -> R) rethrows -> R
extern "C" fn body_guts_c_string(f: &mut Frame) {
    let mut b = with_str(f.arg(2), f.arg(3), |s| s.as_bytes().to_vec());
    b.push(0);
    let mut c = abi::SwiftCall { func: f.arg(0), self_: f.arg(1), indirect: f.indirect, ..Default::default() };
    c.gpr[0] = b.as_ptr() as u64;
    abi::invoke(&mut c);
    f.error = c.error;
    f.ret = c.ret;
}
crate::swift_entry!(obuntu_guts_c_string, body_guts_c_string);

extern "C" fn body_guts_scalar_align(f: &mut Frame) {
    let i = with_str(f.arg(1), f.arg(2), |s| align(s, offset(f.arg(0))));
    f.ret1(scalar_index(i));
}
crate::swift_entry!(obuntu_guts_scalar_align, body_guts_scalar_align);

extern "C" fn body_guts_scalar_length(f: &mut Frame) {
    let at = f.arg(0) as usize;
    let n = with_str(f.arg(1), f.arg(2), |s| s.get(at..).and_then(|t| t.chars().next()).map(|c| c.len_utf8()).unwrap_or(0));
    f.ret1(n as u64);
}
crate::swift_entry!(obuntu_guts_scalar_length, body_guts_scalar_length);

// foreignErrorCorrectedScalar(startingAt: Index) -> (Unicode.Scalar, scalarLength: Int)
extern "C" fn body_guts_scalar_at(f: &mut Frame) {
    let at = offset(f.arg(0));
    let c = with_str(f.arg(1), f.arg(2), |s| s[align(s, at)..].chars().next()).unwrap_or(char::REPLACEMENT_CHARACTER);
    f.ret2(c as u64, c.len_utf8() as u64);
}
crate::swift_entry!(obuntu_guts_scalar_at, body_guts_scalar_at);

// _stringCompareInternal(lhs, lhsRange: Range<Int>, rhs, rhsRange, expecting: _StringComparisonResult) -> Bool
extern "C" fn body_compare(f: &mut Frame) {
    let part = |a: usize| with_str(f.arg(a), f.arg(a + 1), |s| s.get(f.arg(a + 2) as usize..f.arg(a + 3) as usize).unwrap_or("").to_string());
    let (l, r) = (part(0), part(4));
    // { equal, less }
    let want_less = f.arg(8) as u8 == 1;
    let order = stdlib::compare_strings(&l, &r);
    f.ret1(if want_less { order.is_lt() } else { order.is_eq() } as u64);
}
crate::swift_entry!(obuntu_str_compare, body_compare);

// _findStringSwitchCase(cases: [StaticString], string: String) -> Int   -1 when there is none
extern "C" fn body_switch_case(f: &mut Frame) {
    let cases = f.arg(0);
    let found = with_str(f.arg(1), f.arg(2), |s| {
        (0..rd64(cases + 16)).find(|i| {
            // StaticString { start, utf8CodeUnitCount, flags }
            let c = cases + 32 + 24 * i;
            let (start, n, flags) = (rd64(c), rd64(c + 8), rd8(c + 16));
            if flags & 1 != 0 {
                return char::from_u32(start as u32).map(|c| s.chars().eq([c])).unwrap_or(false);
            }
            unsafe { std::slice::from_raw_parts(start as *const u8, n as usize) == s.as_bytes() }
        })
    });
    f.ret1(found.map(|i| i as i64).unwrap_or(-1) as u64);
}
crate::swift_entry!(obuntu_str_switch_case, body_switch_case);

// ---------------------------------------------------------------- Substring (four words from argument `at`)

/// Text of the `Substring` in arguments `at..at + 4`.
fn substring<R>(f: &mut Frame, at: usize, body: impl FnOnce(&mut Frame, &str) -> R) -> R {
    let (lo, hi, w0, w1) = (offset(f.arg(at)), offset(f.arg(at + 1)), f.arg(at + 2), f.arg(at + 3));
    with_str(w0, w1, |s| body(f, &s[align(s, lo)..align(s, hi.max(lo))]))
}
/// Whole base string and bounds of the `Substring` in arguments `at..at + 4`.
fn slice<R>(f: &Frame, at: usize, body: impl FnOnce(&str, usize, usize) -> R) -> R {
    let (lo, hi) = (offset(f.arg(at)), offset(f.arg(at + 1)));
    with_str(f.arg(at + 2), f.arg(at + 3), |s| body(s, lo.min(s.len()), hi.min(s.len())))
}
/// Substring stored at `p`.
pub fn substring_at(p: u64) -> String {
    let (lo, hi) = (offset(rd64(p)), offset(rd64(p + 8)));
    with_str(rd64(p + 16), rd64(p + 24), |s| s[align(s, lo)..align(s, hi.max(lo))].to_string())
}

extern "C" fn body_sub_index_after(f: &mut Frame) {
    let i = slice(f, 1, |s, lo, hi| advance(s, lo, hi, offset(f.arg(0)), 1));
    f.ret1(character_index(i.unwrap_or_else(|| out_of_bounds())));
}
crate::swift_entry!(obuntu_sub_index_after, body_sub_index_after);
extern "C" fn body_sub_index_before(f: &mut Frame) {
    let i = slice(f, 1, |s, lo, hi| advance(s, lo, hi, offset(f.arg(0)), -1));
    f.ret1(character_index(i.unwrap_or_else(|| out_of_bounds())));
}
crate::swift_entry!(obuntu_sub_index_before, body_sub_index_before);
extern "C" fn body_sub_index_by(f: &mut Frame) {
    let i = slice(f, 2, |s, lo, hi| advance(s, lo, hi, offset(f.arg(0)), f.arg(1) as i64));
    f.ret1(character_index(i.unwrap_or_else(|| out_of_bounds())));
}
crate::swift_entry!(obuntu_sub_index_by, body_sub_index_by);
extern "C" fn body_sub_index_by_limited(f: &mut Frame) {
    let i = slice(f, 3, |s, lo, hi| limited(s, lo, hi, f.arg(0), f.arg(1) as i64, f.arg(2)));
    ret_optional_index(f, i);
}
crate::swift_entry!(obuntu_sub_index_by_limited, body_sub_index_by_limited);
extern "C" fn body_sub_distance(f: &mut Frame) {
    let d = slice(f, 2, |s, _, _| distance(s, offset(f.arg(0)), offset(f.arg(1))));
    f.ret1(d as u64);
}
crate::swift_entry!(obuntu_sub_distance, body_sub_distance);
extern "C" fn body_sub_character(f: &mut Frame) {
    let c = slice(f, 1, |s, lo, hi| {
        let i = align(s, offset(f.arg(0)));
        if i < lo || i >= hi {
            out_of_bounds();
        }
        s[i..cluster_end(&s[..hi], i)].to_string()
    });
    ret_string(f, &c);
}
crate::swift_entry!(obuntu_sub_character, body_sub_character);
// Substring.subscript(Range<Index>) and the same on its views: new bounds, same base
extern "C" fn body_sub_slice(f: &mut Frame) {
    let (lo, hi, w0, w1) = (f.arg(0), f.arg(1), f.arg(4), f.arg(5));
    stdlib::string_retain(w0, w1);
    f.ret = [lo, hi, w0, w1];
}
crate::swift_entry!(obuntu_sub_slice, body_sub_slice);
// Substring(_: String) (__owned)
extern "C" fn body_sub_from_string(f: &mut Frame) {
    let (w0, w1) = (f.arg(0), f.arg(1));
    let n = with_str(w0, w1, |s| s.len());
    f.ret = [character_index(0), character_index(n), w0, w1];
}
crate::swift_entry!(obuntu_sub_from_string, body_sub_from_string);
// Substring(_: Substring.UTF8View) / (_: Substring.UnicodeScalarView): the same four words
extern "C" fn body_sub_identity(f: &mut Frame) {
    f.ret = [f.arg(0), f.arg(1), f.arg(2), f.arg(3)];
}
crate::swift_entry!(obuntu_sub_identity, body_sub_identity);
extern "C" fn body_sub_lowercased(f: &mut Frame) {
    substring(f, 0, |f, s| ret_string(f, &s.to_lowercase()));
}
crate::swift_entry!(obuntu_sub_lowercased, body_sub_lowercased);
extern "C" fn body_sub_uppercased(f: &mut Frame) {
    substring(f, 0, |f, s| ret_string(f, &s.to_uppercase()));
}
crate::swift_entry!(obuntu_sub_uppercased, body_sub_uppercased);
extern "C" fn body_sub_debug(f: &mut Frame) {
    substring(f, 0, |f, s| ret_string(f, &format!("{s:?}")));
}
crate::swift_entry!(obuntu_sub_debug, body_sub_debug);
extern "C" fn body_sub_to_objc(f: &mut Frame) {
    substring(f, 0, |f, s| f.ret1(bridge::str_new(s, false) as u64));
}
crate::swift_entry!(obuntu_sub_to_objc, body_sub_to_objc);
// Substring.filter(_ isIncluded: (Character) throws -> Bool) rethrows -> String
extern "C" fn body_sub_filter(f: &mut Frame) {
    let (func, context) = (f.arg(0), f.arg(1));
    substring(f, 2, |f, s| {
        let (mut out, mut at) = (String::new(), 0);
        while at < s.len() {
            let end = cluster_end(s, at);
            let (w0, w1) = stdlib::rust_to_string(&s[at..end]);
            let mut c = abi::SwiftCall { func, self_: context, ..Default::default() };
            c.gpr[..2].copy_from_slice(&[w0, w1]);
            abi::invoke(&mut c);
            stdlib::string_release(w0, w1);
            if c.error != 0 {
                f.error = c.error;
                return;
            }
            if c.ret[0] & 1 != 0 {
                out.push_str(&s[at..end]);
            }
            at = end;
        }
        ret_string(f, &out);
    });
}
crate::swift_entry!(obuntu_sub_filter, body_sub_filter);

// Substring.UTF8View: indices are plain byte offsets
extern "C" fn body_utf8_before(f: &mut Frame) {
    f.ret1(((offset(f.arg(0)) as u64) - 1) << 16 | UTF8);
}
crate::swift_entry!(obuntu_utf8_before, body_utf8_before);
extern "C" fn body_utf8_by(f: &mut Frame) {
    f.ret1((offset(f.arg(0)) as i64 + f.arg(1) as i64) as u64 * 65536 | UTF8);
}
crate::swift_entry!(obuntu_utf8_by, body_utf8_by);
extern "C" fn body_utf8_distance(f: &mut Frame) {
    f.ret1((offset(f.arg(1)) as i64 - offset(f.arg(0)) as i64) as u64);
}
crate::swift_entry!(obuntu_sub_utf8_distance, body_utf8_distance);
extern "C" fn body_utf8_form_after(f: &mut Frame) {
    let p = f.arg(0);
    wr64(p, ((offset(rd64(p)) as u64) + 1) << 16 | UTF8);
}
crate::swift_entry!(obuntu_utf8_form_after, body_utf8_form_after);
extern "C" fn body_sub_utf8_byte(f: &mut Frame) {
    let b = slice(f, 1, |s, _, _| s.as_bytes().get(offset(f.arg(0))).copied());
    f.ret1(b.unwrap_or_else(|| out_of_bounds()) as u64);
}
crate::swift_entry!(obuntu_sub_utf8_byte, body_sub_utf8_byte);

// Substring.UnicodeScalarView
fn scalar_after(f: &Frame, i: u64, at: usize) -> u64 {
    slice(f, at, |s, _, _| {
        let i = align(s, offset(i));
        match s[i..].chars().next() {
            Some(c) => scalar_index(i + c.len_utf8()),
            None => out_of_bounds(),
        }
    })
}
extern "C" fn body_scalars_after(f: &mut Frame) {
    let r = scalar_after(f, f.arg(0), 1);
    f.ret1(r);
}
crate::swift_entry!(obuntu_scalars_after, body_scalars_after);
extern "C" fn body_scalars_form_after(f: &mut Frame) {
    let p = f.arg(0);
    wr64(p, scalar_after(f, rd64(p), 1));
}
crate::swift_entry!(obuntu_scalars_form_after, body_scalars_form_after);
extern "C" fn body_scalars_get(f: &mut Frame) {
    let c = slice(f, 1, |s, _, _| s[align(s, offset(f.arg(0)))..].chars().next());
    f.ret1(c.unwrap_or_else(|| out_of_bounds()) as u64);
}
crate::swift_entry!(obuntu_scalars_get, body_scalars_get);

// ---------------------------------------------------------------- Character (one cluster, two words)

fn character<R>(f: &Frame, at: usize, body: impl FnOnce(&str) -> R) -> R {
    with_str(f.arg(at), f.arg(at + 1), body)
}
macro_rules! character_property {
    ($($entry:ident $body:ident |$s:ident| $e:expr;)*) => { $(
        extern "C" fn $body(f: &mut Frame) {
            let r: bool = character(f, 0, |$s| $e);
            f.ret1(r as u64);
        }
        crate::swift_entry!($entry, $body);
    )* };
}
fn first(s: &str) -> char {
    s.chars().next().unwrap_or('\0')
}
character_property! {
    obuntu_char_is_letter body_char_is_letter |s| first(s).is_alphabetic();
    obuntu_char_is_number body_char_is_number |s| first(s).is_numeric();
    obuntu_char_is_whitespace body_char_is_whitespace |s| first(s).is_whitespace();
    obuntu_char_is_newline body_char_is_newline |s| matches!(first(s), '\u{a}'..='\u{d}' | '\u{85}' | '\u{2028}' | '\u{2029}');
    // changes under uppercasing but not under lowercasing (and the reverse)
    obuntu_char_is_lowercase body_char_is_lowercase |s| s.to_lowercase() == s && s.to_uppercase() != s;
    obuntu_char_is_uppercase body_char_is_uppercase |s| s.to_uppercase() == s && s.to_lowercase() != s;
    obuntu_char_lowercased_ body_char_is_lowercased |s| s.to_lowercase() == s;
    obuntu_char_uppercased_ body_char_is_uppercased |s| s.to_uppercase() == s;
    obuntu_char_single_scalar body_char_single_scalar |s| s.chars().count() == 1;
}
extern "C" fn body_char_ascii(f: &mut Frame) {
    match character(f, 0, |s| if s == "\r\n" { Some(10) } else { (s.len() == 1).then(|| s.as_bytes()[0]) }) {
        // `UInt8?` shares one register: the value, then the nil flag in the next byte
        Some(b) => f.ret1(b as u64),
        None => f.ret1(1 << 8),
    }
}
crate::swift_entry!(obuntu_char_ascii, body_char_ascii);
extern "C" fn body_char_lowercased(f: &mut Frame) {
    let s = character(f, 0, |s| s.to_lowercase());
    ret_string(f, &s);
}
crate::swift_entry!(obuntu_char_to_lower, body_char_lowercased);
extern "C" fn body_char_uppercased(f: &mut Frame) {
    let s = character(f, 0, |s| s.to_uppercase());
    ret_string(f, &s);
}
crate::swift_entry!(obuntu_char_to_upper, body_char_uppercased);
extern "C" fn body_char_hash(f: &mut Frame) {
    character(f, 1, |s| {
        stdlib::hasher_combine_bytes(f.arg(0), s.as_bytes());
        stdlib::hasher_combine_bytes(f.arg(0), &[0xff]);
    });
}
crate::swift_entry!(obuntu_char_hash, body_char_hash);

// ---------------------------------------------------------------- Unicode.Scalar

fn scalar(v: u64) -> char {
    char::from_u32(v as u32).unwrap_or(char::REPLACEMENT_CHARACTER)
}
// Unicode.Scalar.properties: Properties wraps the scalar
extern "C" fn body_scalar_properties(f: &mut Frame) {
    f.ret1(f.arg(0));
}
crate::swift_entry!(obuntu_scalar_properties, body_scalar_properties);
macro_rules! scalar_property {
    ($($entry:ident $body:ident |$c:ident| $e:expr;)*) => { $(
        extern "C" fn $body(f: &mut Frame) {
            let $c = scalar(f.arg(0));
            let r: bool = $e;
            f.ret1(r as u64);
        }
        crate::swift_entry!($entry, $body);
    )* };
}
scalar_property! {
    obuntu_scalar_is_lower body_scalar_is_lower |c| c.is_lowercase();
    obuntu_scalar_is_upper body_scalar_is_upper |c| c.is_uppercase();
    obuntu_scalar_is_cased body_scalar_is_cased |c| c.is_lowercase() || c.is_uppercase() || matches!(c as u32, 0x1c5 | 0x1c8 | 0x1cb | 0x1f2);
    obuntu_scalar_is_emoji body_scalar_is_emoji |c| is_pictographic(c) || is_regional(c) || matches!(c, '#' | '*' | '0'..='9') || matches!(c as u32, 0x1f3fb..=0x1f3ff);
}
// Unicode.Scalar.escaped(asASCII:) -> String
extern "C" fn body_scalar_escaped(f: &mut Frame) {
    let (ascii, c) = (f.arg(0) & 1 != 0, scalar(f.arg(1)));
    let s = match c {
        '\0' => "\\0".into(),
        '\t' => "\\t".into(),
        '\n' => "\\n".into(),
        '\r' => "\\r".into(),
        '\'' => "\\'".into(),
        '"' => "\\\"".into(),
        '\\' => "\\\\".into(),
        c if (c as u32) < 0x20 || c as u32 == 0x7f => format!("\\u{{{:02X}}}", c as u32),
        c if ascii && !c.is_ascii() => format!("\\u{{{:04X}}}", c as u32),
        c => c.to_string(),
    };
    ret_string(f, &s);
}
crate::swift_entry!(obuntu_scalar_escaped, body_scalar_escaped);
// Unicode.Scalar.UTF16View.subscript(Int) -> UInt16
extern "C" fn body_scalar_utf16(f: &mut Frame) {
    let mut u = [0u16; 2];
    scalar(f.arg(1)).encode_utf16(&mut u);
    f.ret1(u[f.arg(0) as usize & 1] as u64);
}
crate::swift_entry!(obuntu_scalar_utf16, body_scalar_utf16);
// String.UTF16View.Iterator.next() -> UInt16?   self = { guts, position, end, nextIsTrailingSurrogate: UInt16? }
extern "C" fn body_utf16_next(f: &mut Frame) {
    let it = f.self_;
    if rd8(it + 34) & 1 == 0 {
        let unit = super::abi::rd16(it + 32);
        abi::wr8(it + 34, 1);
        f.ret1(unit as u64);
        return;
    }
    let (at, end) = (rd64(it + 16), rd64(it + 24));
    if at >= end {
        f.ret1(1 << 16); // `UInt16?` in one register: value, then the nil flag
        return;
    }
    let c = with_str(rd64(it), rd64(it + 8), |s| first(&s[at as usize..]));
    wr64(it + 16, at + c.len_utf8() as u64);
    let mut u = [0u16; 2];
    if c.encode_utf16(&mut u).len() == 2 {
        wr16(it + 32, u[1]);
        abi::wr8(it + 34, 0);
    }
    f.ret1(u[0] as u64);
}
crate::swift_entry!(obuntu_utf16_next, body_utf16_next);

/// Text of a value of any `StringProtocol` type.
pub fn string_protocol(p: u64, ty: u64) -> Option<String> {
    if ty == stdlib::md_string() || ty == stdlib::md_character() {
        Some(stdlib::string_to_rust(rd64(p), rd64(p + 8)))
    } else if ty == stdlib::md_substring() {
        Some(substring_at(p))
    } else {
        let _ = (metadata::kind(ty), interop::swift_object_class());
        None
    }
}

/// Initialize `out`, of string type `ty`, with `s`.
fn write_string(out: u64, ty: u64, s: &str) {
    let (w0, w1) = stdlib::rust_to_string(s);
    if ty == stdlib::md_substring() {
        for (i, w) in [character_index(0), character_index(s.len()), w0, w1].into_iter().enumerate() {
            wr64(out + 8 * i as u64, w);
        }
    } else {
        wr64(out, w0);
        wr64(out + 8, w1);
    }
}

fn string_argument(p: u64, ty: u64) -> String {
    string_protocol(p, ty).unwrap_or_else(|| {
        abi::fatal(&format!("string algorithm called with {}", super::generic::type_name(ty, true)))
    })
}

// RangeReplaceableCollection.replacing(_ other: C, with replacement: R, maxReplacements: Int) -> Self
// for strings; generic arguments Self, C, R follow the values
extern "C" fn body_replacing(f: &mut Frame) {
    let ty = f.arg(3);
    let s = string_argument(f.self_, ty);
    let (from, to) = (string_argument(f.arg(0), f.arg(4)), string_argument(f.arg(1), f.arg(5)));
    let max = (f.arg(2) as i64).max(0) as usize;
    write_string(f.indirect, ty, &s.replacen(&from, &to, max));
}
crate::swift_entry!(obuntu_str_replacing, body_replacing);

// ---------------------------------------------------------------- CodingUserInfoKey { rawValue: String }

fn t_user_info_key() -> (u64, u64) {
    static T: std::sync::OnceLock<(u64, u64)> = std::sync::OnceLock::new();
    *T.get_or_init(|| {
        let (d, md) = stdlib::make_struct_type("Swift", "CodingUserInfoKey", &[stdlib::md_string()]);
        super::conformance::register_direct_conformance(
            md,
            stdlib::proto_equatable(),
            super::protocols::plain_table(stdlib::md_string(), "Equatable"),
        );
        super::conformance::register_direct_conformance(
            md,
            stdlib::proto_hashable(),
            stdlib::string_hashable_wt(),
        );
        (d, md)
    })
}
extern "C" fn ma_user_info_key(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: t_user_info_key().1, state: metadata::STATE_COMPLETE }
}
// init?(rawValue:) (__owned String) -> CodingUserInfoKey? (resilient struct: indirect return in x8/rax)
extern "C" fn body_user_info_key(f: &mut Frame) {
    let (w0, w1) = (f.arg(0), f.arg(1));
    if f.indirect >= 0x1000 {
        wr64(f.indirect, w0);
        wr64(f.indirect + 8, w1);
        metadata::vwt_store_tag_sp(t_user_info_key().1, f.indirect, 0, 1);
    }
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_user_info_key, body_user_info_key);
extern "C" fn body_user_info_key_raw(f: &mut Frame) {
    let (w0, w1) = if f.self_ >= 0x1000 {
        (rd64(f.self_), rd64(f.self_ + 8))
    } else {
        (f.arg(0), f.arg(1))
    };
    stdlib::string_retain(w0, w1);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_user_info_key_raw, body_user_info_key_raw);

pub fn resolve(name: &str) -> Option<u64> {
    macro_rules! e {
        ($n:ident) => {
            crate::entry_addr!($n)
        };
    }
    Some(match name.strip_prefix("_$s")? {
        "SS8IteratorV4nextSJSgyF" => e!(obuntu_str_iterator_next),
        "SS5index5afterSS5IndexVAD_tF" => e!(obuntu_str_index_after),
        "SS5index6beforeSS5IndexVAD_tF" => e!(obuntu_str_index_before),
        "SS5index_8offsetBySS5IndexVAD_SitF" => e!(obuntu_str_index_by),
        "SS5index_8offsetBy07limitedC0SS5IndexVSgAE_SiAEtF" => e!(obuntu_str_index_by_limited),
        "SS8distance4from2toSiSS5IndexV_AEtF" => e!(obuntu_str_distance),
        "SSySJSS5IndexVcig" => e!(obuntu_str_character),
        "SSySsSnySS5IndexVGcig" => e!(obuntu_str_slice),
        "SS14_fromSubstringySSSshFZ" | "SSySSSs17UnicodeScalarViewVcfC" => e!(obuntu_str_from_substring),
        "SS17_withNFCCodeUnitsyyys5UInt8VKXEKF" => e!(obuntu_str_nfc_units),
        "Sm17_StringProcessingSQ7ElementRpzrlE9replacing_4with15maxReplacementsxqd___qd_0_SitSlRd__SlRd_0_ABQyd__ACRSABQyd_0_AGRSr0_lF" => e!(obuntu_str_replacing),
        "s17CodingUserInfoKeyV8rawValueABSgSS_tcfC" => e!(obuntu_user_info_key),
        "s17CodingUserInfoKeyV8rawValueSSvg" => e!(obuntu_user_info_key_raw),
        "s17CodingUserInfoKeyVMa" => ma_user_info_key as *const () as u64,
        "s17CodingUserInfoKeyVMn" => t_user_info_key().0,
        "s17CodingUserInfoKeyVN" => t_user_info_key().1,
        // one stored string: the same equality and hash as the string itself
        "s17CodingUserInfoKeyVSHsWP" => stdlib::string_hashable_wt(),
        "s17CodingUserInfoKeyVSQsWP" => super::protocols::plain_table(stdlib::md_string(), "Equatable"),
        "SS7isEmptySbvg" => e!(obuntu_str_is_empty),
        "SS27unsafeUninitializedCapacity20initializingUTF8WithSSSi_SiSrys5UInt8VGKXEtKcfC" => e!(obuntu_str_uninitialized),
        "SS21_builtinStringLiteral17utf8CodeUnitCount7isASCIISSBp_BwBi1_tcfC" => e!(obuntu_str_literal),
        "SS9UTF16ViewV8IteratorV4nexts6UInt16VSgyF" => e!(obuntu_utf16_next),
        "s11_StringGutsV18_isContiguousASCIISbvg" => e!(obuntu_guts_is_ascii),
        "s11_StringGutsV8copyUTF84intoSiSgSrys5UInt8VG_tF" | "s11_StringGutsV16_foreignCopyUTF84intoSiSgSrys5UInt8VG_tF" => e!(obuntu_guts_copy),
        "s11_StringGutsV16_slowWithCStringyxxSPys4Int8VGKXEKlF" => e!(obuntu_guts_c_string),
        "s11_StringGutsV18foreignScalarAlignySS5IndexVAEF" => e!(obuntu_guts_scalar_align),
        "s11_StringGutsV20fastUTF8ScalarLength10startingAtS2i_tF" => e!(obuntu_guts_scalar_length),
        "s11_StringGutsV27foreignErrorCorrectedScalar10startingAts7UnicodeO0F0V_Si12scalarLengthtSS5IndexV_tF" => e!(obuntu_guts_scalar_at),
        "s22_stringCompareInternal____9expectingSbs11_StringGutsV_SnySiGAdEs01_E16ComparisonResultOtF" => e!(obuntu_str_compare),
        "s21_findStringSwitchCase5cases6stringSiSays06StaticB0VG_SStF" => e!(obuntu_str_switch_case),
        "Ss5index5afterSS5IndexVAD_tF" => e!(obuntu_sub_index_after),
        "Ss5index6beforeSS5IndexVAD_tF" => e!(obuntu_sub_index_before),
        "Ss5index_8offsetBySS5IndexVAD_SitF" => e!(obuntu_sub_index_by),
        "Ss5index_8offsetBy07limitedC0SS5IndexVSgAE_SiAEtF" => e!(obuntu_sub_index_by_limited),
        "Ss8distance4from2toSiSS5IndexV_AEtF" => e!(obuntu_sub_distance),
        "SsySJSS5IndexVcig" => e!(obuntu_sub_character),
        "SsySsSnySS5IndexVGcig" | "Ss17UnicodeScalarViewVyABSnySS5IndexVGcig" => e!(obuntu_sub_slice),
        "SS17UnicodeScalarViewVySsAAVSnySS5IndexVGcig" => e!(obuntu_str_slice),
        "SsySsSScfC" => e!(obuntu_sub_from_string),
        "SsyS2s17UnicodeScalarViewVcfC" | "SsyS2s8UTF8ViewVcfC" => e!(obuntu_sub_identity),
        "Ss10lowercasedSSyF" => e!(obuntu_sub_lowercased),
        "Ss10uppercasedSSyF" => e!(obuntu_sub_uppercased),
        "Ss16debugDescriptionSSvg" => e!(obuntu_sub_debug),
        "Ss10FoundationE19_bridgeToObjectiveCSo8NSStringCyF" => e!(obuntu_sub_to_objc),
        "Ss6filterySSSbSJKXEKF" => e!(obuntu_sub_filter),
        "Ss8UTF8ViewV5index6beforeSS5IndexVAF_tF" => e!(obuntu_utf8_before),
        "Ss8UTF8ViewV5index_8offsetBySS5IndexVAF_SitF" => e!(obuntu_utf8_by),
        "Ss8UTF8ViewV8distance4from2toSiSS5IndexV_AGtF" => e!(obuntu_sub_utf8_distance),
        "Ss8UTF8ViewV9formIndex5afterySS0D0Vz_tF" => e!(obuntu_utf8_form_after),
        "Ss8UTF8ViewVys5UInt8VSS5IndexVcig" => e!(obuntu_sub_utf8_byte),
        "Ss17UnicodeScalarViewV5index5afterSS5IndexVAF_tF" => e!(obuntu_scalars_after),
        "Ss17UnicodeScalarViewV9formIndex5afterySS0E0Vz_tF" => e!(obuntu_scalars_form_after),
        "Ss17UnicodeScalarViewVys0A0O0B0VSS5IndexVcig" => e!(obuntu_scalars_get),
        "SJ8isLetterSbvg" => e!(obuntu_char_is_letter),
        "SJ8isNumberSbvg" => e!(obuntu_char_is_number),
        "SJ12isWhitespaceSbvg" => e!(obuntu_char_is_whitespace),
        "SJ9isNewlineSbvg" => e!(obuntu_char_is_newline),
        "SJ11isLowercaseSbvg" => e!(obuntu_char_is_lowercase),
        "SJ11isUppercaseSbvg" => e!(obuntu_char_is_uppercase),
        "SJ13_isLowercasedSbvg" => e!(obuntu_char_lowercased_),
        "SJ13_isUppercasedSbvg" => e!(obuntu_char_uppercased_),
        "SJ15_isSingleScalarSbvg" => e!(obuntu_char_single_scalar),
        "SJ10asciiValues5UInt8VSgvg" => e!(obuntu_char_ascii),
        "SJ10lowercasedSSyF" => e!(obuntu_char_to_lower),
        "SJ10uppercasedSSyF" => e!(obuntu_char_to_upper),
        "SJ4hash4intoys6HasherVz_tF" => e!(obuntu_char_hash),
        "s7UnicodeO6ScalarV10propertiesAD10PropertiesVvg" => e!(obuntu_scalar_properties),
        "s7UnicodeO6ScalarV10PropertiesV11isLowercaseSbvg" => e!(obuntu_scalar_is_lower),
        "s7UnicodeO6ScalarV10PropertiesV11isUppercaseSbvg" => e!(obuntu_scalar_is_upper),
        "s7UnicodeO6ScalarV10PropertiesV7isCasedSbvg" => e!(obuntu_scalar_is_cased),
        "s7UnicodeO6ScalarV10PropertiesV7isEmojiSbvg" => e!(obuntu_scalar_is_emoji),
        "s7UnicodeO6ScalarV7escaped7asASCIISSSb_tF" => e!(obuntu_scalar_escaped),
        "s7UnicodeO6ScalarV9UTF16ViewVys6UInt16VSicig" => e!(obuntu_scalar_utf16),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clusters(s: &str) -> Vec<&str> {
        let (mut v, mut at) = (Vec::new(), 0);
        while at < s.len() {
            let e = cluster_end(s, at);
            v.push(&s[at..e]);
            at = e;
        }
        v
    }

    #[test]
    fn grapheme_clusters() {
        assert_eq!(clusters("a\r\nb"), ["a", "\r\n", "b"]);
        assert_eq!(clusters("e\u{301}x"), ["e\u{301}", "x"]);
        assert_eq!(clusters("👨‍👩‍👧🇬🇧🇫🇷👍🏽!"), ["👨‍👩‍👧", "🇬🇧", "🇫🇷", "👍🏽", "!"]);
        assert_eq!(clusters("각\u{1100}\u{1161}\u{11a8}한"), ["각", "\u{1100}\u{1161}\u{11a8}", "한"]);
        // backwards gives the same boundaries
        for s in ["a\r\nb", "e\u{301}x🇬🇧🇫🇷", "ab👨‍👩‍👧c"] {
            let (mut at, mut v) = (s.len(), Vec::new());
            while at > 0 {
                let b = cluster_start(s, 0, at);
                v.push(&s[b..at]);
                at = b;
            }
            v.reverse();
            assert_eq!(v, clusters(s));
        }
    }

    fn call(name: &str, self_: u64, args: &[u64]) -> [u64; 4] {
        let mut c = abi::SwiftCall { func: resolve(name).unwrap(), self_, ..Default::default() };
        c.gpr[..args.len().min(6)].copy_from_slice(&args[..args.len().min(6)]);
        abi::invoke(&mut c);
        c.ret
    }

    #[test]
    fn canonical_equivalence() {
        assert_eq!(compose("e\u{301}\u{fb01}", false), "é\u{fb01}");
        assert_eq!(compose("\u{fb01}", true), "fi");
        assert!(stdlib::compare_strings("caf\u{e9}", "cafe\u{301}").is_eq());
        assert!(stdlib::compare_strings("a", "b").is_lt());
    }

    #[test]
    fn iterate_index_and_slice() {
        super::super::ensure();
        let (w0, w1) = stdlib::rust_to_string("héllo wörld, this is long");
        let n = with_str(w0, w1, |s| s.len()) as u64;
        let it = [w0, w1, 0, n];
        let mut out = String::new();
        loop {
            let r = call("_$sSS8IteratorV4nextSJSgyF", it.as_ptr() as u64, &[]);
            if r[1] == 0 {
                break;
            }
            out.push_str(&stdlib::string_to_rust(r[0], r[1]));
        }
        assert_eq!(out, "héllo wörld, this is long");
        let i = call("_$sSS5index_8offsetBySS5IndexVAD_SitF", 0, &[0, 6, w0, w1])[0];
        let j = call("_$sSS5index_8offsetBySS5IndexVAD_SitF", 0, &[i, 5, w0, w1])[0];
        let s = call("_$sSSySsSnySS5IndexVGcig", 0, &[i, j, w0, w1]);
        let t = call("_$sSS14_fromSubstringySSSshFZ", 0, &s);
        assert_eq!(stdlib::string_to_rust(t[0], t[1]), "wörld");
        // in memory, through the type's witnesses
        let mut copy = [0u64; 4];
        metadata::vwt_init_with_copy(stdlib::md_substring(), copy.as_mut_ptr() as u64, s.as_ptr() as u64);
        assert_eq!(substring_at(copy.as_ptr() as u64), "wörld");
        metadata::vwt_destroy(stdlib::md_substring(), copy.as_ptr() as u64);
        assert_eq!(call("_$sSS5index_8offsetBy07limitedC0SS5IndexVSgAE_SiAEtF", 0, &[i, 9, j, w0, w1])[1], 1);
    }

    #[test]
    fn utf16_units_and_packed_optionals() {
        super::super::ensure();
        let (w0, w1) = stdlib::rust_to_string("a😀é");
        let n = with_str(w0, w1, |s| s.len()) as u64;
        // { guts, position, end, nextIsTrailingSurrogate: nil }
        let it = [w0, w1, 0, n, 1 << 16];
        let mut units = Vec::new();
        loop {
            let r = call("_$sSS9UTF16ViewV8IteratorV4nexts6UInt16VSgyF", it.as_ptr() as u64, &[])[0];
            if r & 0xff_0000 == 0x1_0000 {
                break;
            }
            units.push(r as u16);
        }
        assert_eq!(String::from_utf16(&units).unwrap(), "a😀é");
        let ascii = |s: &str| {
            let (w0, w1) = stdlib::rust_to_string(s);
            call("_$sSJ10asciiValues5UInt8VSgvg", 0, &[w0, w1])[0]
        };
        assert_eq!((ascii("A"), ascii("é") >> 8), (65, 1));
    }

    #[test]
    fn switch_over_static_strings() {
        super::super::ensure();
        let names = ["id", "name"];
        let mut array = vec![0u64; 4];
        array[2] = 2;
        for n in &names {
            array.extend([n.as_ptr() as u64, n.len() as u64, 2]);
        }
        let find = |s: &str| {
            let (w0, w1) = stdlib::rust_to_string(s);
            call("_$ss21_findStringSwitchCase5cases6stringSiSays06StaticB0VG_SStF", 0, &[array.as_ptr() as u64, w0, w1])[0] as i64
        };
        assert_eq!((find("name"), find("id"), find("other")), (1, 0, -1));
    }

    #[test]
    fn coding_user_info_key_resilient_abi() {
        super::super::ensure();
        let ma: extern "C" fn(u64) -> metadata::MetadataResponse =
            unsafe { std::mem::transmute(resolve("_$ss17CodingUserInfoKeyVMa").unwrap()) };
        let md = ma(0).value;
        assert_eq!(md, t_user_info_key().1);
        assert_ne!(resolve("_$ss17CodingUserInfoKeyVSHsWP"), None);
        assert_ne!(resolve("_$ss17CodingUserInfoKeyVSQsWP"), None);

        let (w0, w1) = stdlib::rust_to_string("com.openai.chat.onDecodeErrorKey");
        let mut out_opt = [0xDEAD_BEEF_u64; 3];
        let mut c = abi::SwiftCall {
            func: resolve("_$ss17CodingUserInfoKeyV8rawValueABSgSS_tcfC").unwrap(),
            indirect: out_opt.as_mut_ptr() as u64,
            gpr: [w0, w1, 0, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut c);
        assert_eq!(metadata::vwt_get_tag_sp(md, out_opt.as_ptr() as u64, 1), 0);
        assert_eq!(stdlib::string_to_rust(out_opt[0], out_opt[1]), "com.openai.chat.onDecodeErrorKey");

        // rawValue getter via indirect self (resilient ABI)
        let raw = call("_$ss17CodingUserInfoKeyV8rawValueSSvg", out_opt.as_ptr() as u64, &[]);
        assert_eq!(stdlib::string_to_rust(raw[0], raw[1]), "com.openai.chat.onDecodeErrorKey");
        stdlib::string_release(raw[0], raw[1]);
        metadata::vwt_destroy(md, out_opt.as_mut_ptr() as u64);
    }
}
