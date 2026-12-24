//! Methods of `NSObject` and the common value classes that apps call and that had no home yet.

use crate::attributed::NSRange;
use crate::support::*;
use obuntu_abi_objc::runtime::objc_msgSend;
use std::ffi::CStr;

const NOT_FOUND: usize = isize::MAX as usize;

// ---------------------------------------------------------------- Any object

extern "C-unwind" fn perform(this: Id, _: Sel, what: Sel) -> Id {
    objc_msgSend(this, what, 0, 0, 0, 0)
}
extern "C-unwind" fn perform_1(this: Id, _: Sel, what: Sel, a: usize) -> Id {
    objc_msgSend(this, what, a, 0, 0, 0)
}
extern "C-unwind" fn perform_2(this: Id, _: Sel, what: Sel, a: usize, b: usize) -> Id {
    objc_msgSend(this, what, a, b, 0, 0)
}
extern "C-unwind" fn not_recognized(this: Id, _: Sel, what: Sel) {
    // SAFETY: a selector is a string that stays.
    let what = unsafe { CStr::from_ptr(what) }.to_string_lossy();
    let of = string(send(send(this, "class", &[]), "description", &[])).unwrap_or_default();
    let why = text(&format!("-[{of} {what}]: unrecognized selector sent to instance {this:p}"));
    send(class("NSException"), "raise:format:", &[text("NSInvalidArgumentException") as usize, text("%@") as usize, why as usize]);
}
// ---------------------------------------------------------------- Data and text

extern "C-unwind" fn data_given(_: Id, _: Sel, bytes: *mut u8, len: usize, free: bool) -> Id {
    // SAFETY: the caller's bytes, which from here on are this function's to free if it says so.
    let d = crate::values::nsdata_from_bytes(if bytes.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(bytes, len) } });
    if free {
        obuntu_abi_darwin::mach_sys::darwin_free(bytes.cast());
    }
    obuntu_abi_objc::dispatch::objc_autorelease(d)
}
/// The part of a text around a place that is one character to the reader: a letter with its
/// accents, a pair that makes one code point, an emoji made of several.
fn character_around(units: &[u16], at: usize) -> std::ops::Range<usize> {
    let starts: Vec<(usize, char)> = {
        let mut place = 0;
        char::decode_utf16(units.iter().copied()).map(|c| {
            let c = c.unwrap_or(char::REPLACEMENT_CHARACTER);
            let here = place;
            place += if c == char::REPLACEMENT_CHARACTER { 1 } else { c.len_utf16() };
            (here, c)
        }).collect()
    };
    let joins = |i: usize| {
        let (before, c) = (starts[i - 1].1, starts[i].1 as u32);
        const JOINER: char = '\u{200d}';
        let mark = matches!(c, 0x300..=0x36f | 0x483..=0x489 | 0x591..=0x5bd | 0x610..=0x61a | 0x64b..=0x65f | 0x93a..=0x94f | 0xe31 | 0xe34..=0xe3a | 0xe47..=0xe4e | 0x1ab0..=0x1aff | 0x1dc0..=0x1dff | 0x20d0..=0x20ff | 0xfe00..=0xfe0f | 0xfe20..=0xfe2f | 0x1f3fb..=0x1f3ff | 0xe0020..=0xe007f | 0x200d);
        let flag = |c: char| matches!(c as u32, 0x1f1e6..=0x1f1ff);
        let flags_before = starts[..i].iter().rev().take_while(|s| flag(s.1)).count();
        mark || before == JOINER || before == '\r' && c == '\n' as u32 || flag(starts[i].1) && flags_before % 2 == 1
    };
    let i = starts.partition_point(|s| s.0 <= at).saturating_sub(1);
    let (mut first, mut end) = (i, i + 1);
    while first > 0 && joins(first) {
        first -= 1;
    }
    while end < starts.len() && joins(end) {
        end += 1;
    }
    starts.get(first).map_or(at, |s| s.0)..starts.get(end).map_or(units.len(), |s| s.0)
}
extern "C-unwind" fn composed_at(this: Id, _: Sel, at: usize) -> NSRange {
    let units: Vec<u16> = string(this).unwrap_or_default().encode_utf16().collect();
    if at >= units.len() {
        return NSRange { location: NOT_FOUND, length: 0 };
    }
    let r = character_around(&units, at);
    NSRange { location: r.start, length: r.len() }
}
extern "C-unwind" fn composed_in(this: Id, _: Sel, at: usize, len: usize) -> NSRange {
    let units: Vec<u16> = string(this).unwrap_or_default().encode_utf16().collect();
    if at >= units.len() {
        return NSRange { location: at, length: 0 };
    }
    let from = character_around(&units, at).start;
    let to = if len == 0 { from } else { character_around(&units, (at + len - 1).min(units.len() - 1)).end };
    NSRange { location: from, length: to - from }
}
extern "C-unwind" fn text_of_path(_: Id, _: Sel, bytes: *const u8, len: usize) -> Id {
    // SAFETY: the caller's bytes.
    text(&String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(bytes, len) }))
}
extern "C" fn no(_: Id, _: Sel) -> bool {
    false
}
/// A bookmark as a file: here the file only holds the bookmark.
extern "C-unwind" fn bookmark_in(_: Id, _: Sel, url: Id, error: *mut Id) -> Id {
    send(class("NSData"), "dataWithContentsOfURL:options:error:", &[url as usize, 0, error as usize])
}


pub fn register() {
    let object = class("NSObject");
    methods(object, &[
        ("performSelector:", perform as P),
        ("performSelector:withObject:", perform_1 as P),
        ("performSelector:withObject:withObject:", perform_2 as P),
        ("doesNotRecognizeSelector:", not_recognized as P),
    ]);
    class_methods(class("NSData"), &[("dataWithBytesNoCopy:length:freeWhenDone:", data_given as P)]);
    methods(class("NSString"), &[("rangeOfComposedCharacterSequenceAtIndex:", composed_at as P), ("rangeOfComposedCharacterSequencesForRange:", composed_in as P)]);
    methods(class("NSFileManager"), &[("stringWithFileSystemRepresentation:length:", text_of_path as P)]);
    methods(class("NSURL"), &[("isFileReferenceURL", no as P)]);
    class_methods(class("NSURL"), &[("bookmarkDataWithContentsOfURL:error:", bookmark_in as P)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_is_what_a_reader_takes_for_one() {
        let at = |s: &str, i: usize| {
            let u: Vec<u16> = s.encode_utf16().collect();
            let r = character_around(&u, i);
            String::from_utf16(&u[r]).unwrap()
        };
        assert_eq!(at("abc", 1), "b");
        assert_eq!(at("ae\u{301}b", 2), "e\u{301}");
        assert_eq!(at("x😀y", 2), "😀");
        assert_eq!(at("👩\u{200d}👧!", 4), "👩\u{200d}👧");
        assert_eq!(at("🇬🇧🇫🇷", 5), "🇫🇷");
        assert_eq!(at("a\r\nb", 2), "\r\n");
    }

    #[test]
    fn lists_are_walked_both_ways_and_objects_asked_by_name() {
        crate::init_foundation_classes();
        let a = array(["one", "two", "three"].map(text).to_vec());
        let e = send(a, "reverseObjectEnumerator", &[]);
        assert_eq!(string(send(e, "nextObject", &[])).unwrap(), "three");
        let joined = send(a, "performSelector:withObject:", &[obuntu_abi_objc::selector::intern_sel("componentsJoinedByString:") as usize, text("-") as usize]);
        assert_eq!(string(joined).unwrap(), "one-two-three");
        let d = send(text("héllo"), "dictionaryWithValuesForKeys:", &[array(vec![text("uppercaseString")]) as usize]);
        assert_eq!(string(send(d, "objectForKey:", &[text("uppercaseString") as usize])).unwrap(), "HÉLLO");
    }
}
