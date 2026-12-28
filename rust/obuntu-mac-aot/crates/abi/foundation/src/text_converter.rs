//! The Text Encoding Converter: text from one encoding to another, a piece at a time.

use crate::encodings::{decode, encode, ENCODINGS};
use crate::support::*;
use std::collections::HashMap;
use std::ffi::c_char;

const NO_ERR: i32 = 0;
const PARAM: i32 = -50;
/// There is no way between two encodings.
const UNSUPPORTED: i32 = -8748;
const MALFORMED: i32 = -8751;
/// The piece ends in the middle of a character.
const PARTIAL: i32 = -8753;
const FULL: i32 = -8785;

const UNICODE: u32 = 0x100;
/// Base, variant and format as one number; the format of UTF-8 is 2.
extern "C" fn create_encoding(base: u32, variant: u32, format: u32) -> u32 {
    base & 0xffff | (variant & 0x3ff) << 16 | (format & 0xf) << 26
}
extern "C" fn base_of(e: u32) -> u32 {
    e & 0xffff
}
extern "C" fn variant_of(e: u32) -> u32 {
    e >> 16 & 0x3ff
}
extern "C" fn format_of(e: u32) -> u32 {
    e >> 26 & 0xf
}
/// An encoding by Foundation's number, whatever its variant.
fn known(e: u32) -> Option<usize> {
    const VARIANT: u32 = 0x3ff << 16;
    ENCODINGS.iter().find(|k| k.0 == e & !VARIANT).map(|k| k.1)
}

struct Converter {
    from: usize,
    to: usize,
    /// How accents are to be, for Unicode: apart from their letters or not.
    form: Option<&'static str>,
}
extern "C" fn create(out: *mut *mut Converter, from: u32, to: u32) -> i32 {
    if out.is_null() {
        return PARAM;
    }
    let (Some(f), Some(t)) = (known(from), known(to)) else { return UNSUPPORTED };
    const APART: [u32; 2] = [2, 8];
    const TOGETHER: [u32; 2] = [3, 9];
    let form = match variant_of(to) {
        v if base_of(to) == UNICODE && APART.contains(&v) => Some("decomposedStringWithCanonicalMapping"),
        v if base_of(to) == UNICODE && TOGETHER.contains(&v) => Some("precomposedStringWithCanonicalMapping"),
        _ => None,
    };
    unsafe { *out = Box::into_raw(Box::new(Converter { from: f, to: t, form })) };
    NO_ERR
}
extern "C" fn dispose(c: *mut Converter) -> i32 {
    if c.is_null() {
        return PARAM;
    }
    drop(unsafe { Box::from_raw(c) });
    NO_ERR
}
impl Converter {
    /// Text as it is to be written.
    fn put(&self, s: &str) -> Option<Vec<u8>> {
        match self.form {
            Some(f) if !s.is_ascii() => encode(&string(send(text(s), f, &[]))?, self.to, true),
            _ => encode(s, self.to, true),
        }
    }
    fn convert(&self, from: &[u8], room: usize) -> (usize, Vec<u8>, i32) {
        // No character is longer than this in any of them.
        const LONGEST: usize = 8;
        let whole = (0..=from.len().min(LONGEST)).find_map(|cut| Some((from.len() - cut, decode(&from[..from.len() - cut], self.from)?)));
        let Some((used, s)) = whole.filter(|w| w.0 > 0 || from.is_empty()) else { return (0, Vec::new(), MALFORMED) };
        let status = if used < from.len() { PARTIAL } else { NO_ERR };
        let Some(all) = self.put(&s) else { return (0, Vec::new(), MALFORMED) };
        if all.len() <= room {
            return (used, all, status);
        }
        // As many characters as there is room for.
        let ends: Vec<usize> = s.char_indices().map(|c| c.0).skip(1).collect();
        let n = ends.partition_point(|&e| self.put(&s[..e]).is_some_and(|b| b.len() <= room));
        let Some(part) = n.checked_sub(1).map(|n| &s[..ends[n]]) else { return (0, Vec::new(), FULL) };
        (encode(part, self.from, false).map_or(0, |b| b.len()), self.put(part).unwrap_or_default(), FULL)
    }
}
extern "C" fn convert(c: *const Converter, from: *const u8, length: usize, used: *mut usize, to: *mut u8, room: usize, made: *mut usize) -> i32 {
    let Some(c) = (unsafe { c.as_ref() }).filter(|_| !to.is_null() && (!from.is_null() || length == 0)) else { return PARAM };
    let given = if length == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(from, length) } };
    let (n, b, status) = pooled(|| c.convert(given, room));
    unsafe {
        std::ptr::copy_nonoverlapping(b.as_ptr(), to, b.len());
        if !used.is_null() {
            *used = n;
        }
        if !made.is_null() {
            *made = b.len();
        }
    }
    status
}
/// Nothing is kept from one piece to the next.
extern "C" fn flush(c: *const Converter, _to: *mut u8, _room: usize, made: *mut usize) -> i32 {
    if !made.is_null() {
        unsafe { *made = 0 };
    }
    if c.is_null() { PARAM } else { NO_ERR }
}

/// Parts of a language's name: 1 the language, 4 the script, 16 the region.
extern "C" fn language_part(name: *const c_char, parts: u32, room: usize, to: *mut c_char) -> i32 {
    if name.is_null() || to.is_null() || room == 0 {
        return PARAM;
    }
    let name = unsafe { std::ffi::CStr::from_ptr(name) }.to_string_lossy();
    let name = name.split(['.', '@']).next().unwrap_or_default();
    let mut out = String::new();
    for (i, p) in name.split(['_', '-']).enumerate() {
        const LANGUAGE: u32 = 1;
        const SCRIPT: u32 = 4;
        const REGION: u32 = 16;
        let kind = if i == 0 { LANGUAGE } else if p.len() == 4 { SCRIPT } else { REGION };
        if parts & kind != 0 {
            if !out.is_empty() {
                out.push('_');
            }
            out.push_str(p);
        }
    }
    const TOO_SMALL: i32 = -30001;
    if out.len() >= room {
        return TOO_SMALL;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(out.as_ptr(), to.cast::<u8>(), out.len());
        *to.add(out.len()) = 0;
    }
    NO_ERR
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let all: [(&'static str, P); 9] = [
        ("_CreateTextEncoding", create_encoding as P),
        ("_GetTextEncodingBase", base_of as P),
        ("_GetTextEncodingVariant", variant_of as P),
        ("_GetTextEncodingFormat", format_of as P),
        ("_TECCreateConverter", create as P),
        ("_TECDisposeConverter", dispose as P),
        ("_TECConvertText", convert as P),
        ("_TECFlushText", flush as P),
        ("_LocaleRefGetPartString", language_part as P),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accents_come_apart_and_together() {
        crate::init_foundation_classes();
        let utf8 = |variant| create_encoding(UNICODE, variant, 2);
        assert_eq!(utf8(0), 0x0800_0100);
        let run = |from, to, s: &[u8], room: usize| {
            let (mut c, mut b, mut used, mut made) = (std::ptr::null_mut(), vec![0u8; 64], 0, 0);
            assert_eq!(create(&mut c, from, to), NO_ERR);
            let r = convert(c, s.as_ptr(), s.len(), &mut used, b.as_mut_ptr(), room, &mut made);
            dispose(c);
            b.truncate(made);
            (r, used, b)
        };
        assert_eq!(run(utf8(8), utf8(2), "caf\u{e9}".as_bytes(), 64), (NO_ERR, 5, "cafe\u{301}".as_bytes().to_vec()));
        assert_eq!(run(utf8(2), utf8(3), "cafe\u{301}".as_bytes(), 64), (NO_ERR, 6, "caf\u{e9}".as_bytes().to_vec()));
        assert_eq!(run(utf8(0), 0x0201, "caf\u{e9}".as_bytes(), 64), (NO_ERR, 5, b"caf\xe9".to_vec()));
        assert_eq!(run(utf8(0), 0x0201, &"caf\u{e9}".as_bytes()[..4], 64), (PARTIAL, 3, b"caf".to_vec()));
        assert_eq!(run(utf8(0), 0x0201, b"abcdef", 4), (FULL, 4, b"abcd".to_vec()));
        let mut c = std::ptr::null_mut();
        assert_eq!(create(&mut c, 0x7777, utf8(0)), UNSUPPORTED);
    }

    #[test]
    fn a_languages_name_has_parts() {
        let part = |name: &std::ffi::CStr, parts| {
            let mut b = [0 as c_char; 16];
            assert_eq!(language_part(name.as_ptr(), parts, 16, b.as_mut_ptr()), NO_ERR);
            unsafe { std::ffi::CStr::from_ptr(b.as_ptr()) }.to_string_lossy().into_owned()
        };
        assert_eq!((part(c"zh-Hant-TW", 1), part(c"zh-Hant-TW", 4), part(c"en_GB.UTF-8", 17)), ("zh".into(), "Hant".into(), "en_GB".into()));
    }
}
