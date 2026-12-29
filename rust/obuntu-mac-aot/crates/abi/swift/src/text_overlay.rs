//! What Foundation adds to Swift's strings for editors: lines, words and sentences, letters in
//! their other forms, room and encodings; and what `NSRange`, coders and errors say to Swift.

use crate::rt::{self, rd64, type_name, wr64};
use crate::stdlib::SwiftString;
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::strings_more::{lines_around, pieces};
use obuntu_abi_foundation::support::*;
use std::collections::HashMap;
use std::ffi::c_void;
use std::ops::Range;

/// A string, or a part of one: its text, and where in the whole it begins, in bytes. The places
/// in a part are counted in the whole.
struct Text {
    text: String,
    from: usize,
}
fn read(p: u64) -> Text {
    let from = match rd64(p + 8) {
        end if end != 0 && end < 1 << 40 => (rd64(p) >> 16) as usize,
        _ => 0,
    };
    Text { text: crate::string_overlay::read_str_proto(p), from }
}
/// A `String.Index`: a place in bytes, known to be at a letter.
fn index(byte: usize) -> u64 {
    (byte as u64) << 16 | 1
}
impl Text {
    fn units(&self) -> Vec<u16> {
        self.text.encode_utf16().collect()
    }
    fn letter(&self, mut byte: usize) -> usize {
        byte = byte.min(self.text.len());
        while !self.text.is_char_boundary(byte) {
            byte -= 1;
        }
        byte
    }
    /// The units a range of places stands for; `ty` says what kind of range it is.
    fn region(&self, p: u64, ty: u64) -> Range<usize> {
        let place = |i: u64| self.letter(((rd64(p + 8 * i) >> 16) as usize).saturating_sub(self.from));
        let after = |b: usize| b + self.text[b..].chars().next().map_or(0, char::len_utf8);
        let name = type_name(ty);
        let (a, b) = match name.split('<').next().unwrap_or_default().trim_start_matches("Swift.") {
            "ClosedRange" => (place(0), after(place(1))),
            "PartialRangeFrom" => (place(0), self.text.len()),
            "PartialRangeUpTo" => (0, place(0)),
            "PartialRangeThrough" => (0, after(place(0))),
            _ => (place(0), place(1)),
        };
        let count = |b: usize| self.text[..b].encode_utf16().count();
        count(a)..count(b.max(a))
    }
    /// The place a number of units in.
    fn place(&self, units: usize) -> u64 {
        let mut n = 0;
        let byte = self.text.char_indices().find(|(_, c)| {
            let here = n;
            n += c.len_utf16();
            here >= units
        });
        index(self.from + byte.map_or(self.text.len(), |b| b.0))
    }
}
fn words(s: &str) -> [u64; 2] {
    let s = SwiftString::from_bytes(s.as_bytes());
    [s.count_and_flags, s.object]
}
fn give(f: &mut SwiftFrame, s: &str) {
    let [a, b] = words(s);
    f.ret2(a, b);
}
fn string_arg(f: &SwiftFrame, i: usize) -> String {
    SwiftString { count_and_flags: f.arg(i), object: f.arg(i + 1) }.to_utf8_string()
}
/// An encoding is passed by its address, and is the number `NSString` knows it by.
fn encoding(p: u64) -> usize {
    rd64(p) as usize
}

fn form(f: &mut SwiftFrame, message: &str) {
    let s = pooled(|| string(send(text(&read(f.self_).text), message, &[]))).unwrap_or_default();
    give(f, &s);
}
extern "C" fn b_composed(f: &mut SwiftFrame) {
    form(f, "precomposedStringWithCanonicalMapping");
}
extern "C" fn b_decomposed(f: &mut SwiftFrame) {
    form(f, "decomposedStringWithCanonicalMapping");
}
extern "C" fn b_composed_alike(f: &mut SwiftFrame) {
    form(f, "precomposedStringWithCompatibilityMapping");
}
extern "C" fn b_decomposed_alike(f: &mut SwiftFrame) {
    form(f, "decomposedStringWithCompatibilityMapping");
}
/// `applyingTransform(_: StringTransform, reverse: Bool) -> String?`; a transform is its name.
extern "C" fn b_transformed(f: &mut SwiftFrame) {
    let said = pooled(|| string(send(text(&read(f.self_).text), "stringByApplyingTransform:reverse:", &[f.arg(0) as usize, (f.arg(1) & 1) as usize])));
    match said {
        Some(s) => give(f, &s),
        None => f.ret2(0, 0),
    }
}
extern "C" fn b_can_be(f: &mut SwiftFrame) {
    let yes = pooled(|| asks(text(&read(f.self_).text), "canBeConvertedToEncoding:", &[encoding(f.arg(0))]));
    f.ret1(yes as u64);
}
extern "C" fn b_bytes_in(f: &mut SwiftFrame) {
    let n = pooled(|| send(text(&read(f.self_).text), "lengthOfBytesUsingEncoding:", &[encoding(f.arg(0))]) as u64);
    f.ret1(n);
}
/// `padding(toLength:withPad:startingAt:)`.
extern "C" fn b_padded(f: &mut SwiftFrame) {
    let (length, pad, at) = (f.arg(0) as usize, read(f.arg(1)).text, f.arg(2) as usize);
    let s = pooled(|| string(send(text(&read(f.self_).text), "stringByPaddingToLength:withString:startingAtIndex:", &[length, text(&pad) as usize, at])));
    give(f, &s.unwrap_or_default());
}
/// `lineRange(for:)`: a range, then the types of the string and of the range.
extern "C" fn b_lines(f: &mut SwiftFrame) {
    lines(f, false);
}
extern "C" fn b_paragraphs(f: &mut SwiftFrame) {
    lines(f, true);
}
fn lines(f: &mut SwiftFrame, paragraphs: bool) {
    let t = read(f.self_);
    let (a, b, _) = lines_around(&t.units(), t.region(f.arg(0), f.arg(2)), paragraphs);
    f.ret2(t.place(a), t.place(b));
}
/// `getLineStart(_:end:contentsEnd:for:)`.
extern "C" fn b_line_start(f: &mut SwiftFrame) {
    line_start(f, false);
}
extern "C" fn b_paragraph_start(f: &mut SwiftFrame) {
    line_start(f, true);
}
fn line_start(f: &mut SwiftFrame, paragraphs: bool) {
    let t = read(f.self_);
    let (a, b, c) = lines_around(&t.units(), t.region(f.arg(3), f.arg(5)), paragraphs);
    for (i, units) in [a, b, c].into_iter().enumerate() {
        wr64(f.arg(i), t.place(units));
    }
}
/// `enumerateSubstrings(in:options:_:)`: the text of each piece, where it is, what is around it,
/// and whether to stop.
extern "C" fn b_pieces(f: &mut SwiftFrame) {
    const KIND: u64 = 0xff;
    const BACKWARDS: u64 = 1 << 8;
    const WITHOUT_TEXT: u64 = 1 << 9;
    let (t, options, call_it, context) = (read(f.self_), f.arg(1), f.arg(2), f.arg(3));
    let units = t.units();
    let mut all = pieces(&units, t.region(f.arg(0), f.arg(5)), (options & KIND) as usize);
    if options & BACKWARDS != 0 {
        all.reverse();
    }
    let mut stop = 0u8;
    for (part, around) in all {
        let s = if options & WITHOUT_TEXT != 0 { [0, 0] } else { words(&String::from_utf16_lossy(&units[part.clone()])) };
        rt::call(call_it, context, 0, &[s[0], s[1], t.place(part.start), t.place(part.end), t.place(around.start), t.place(around.end), &raw mut stop as u64]);
        if stop & 1 != 0 {
            return;
        }
    }
}
/// A part of a string as an `NSString`.
extern "C" fn b_part_to_objc(f: &mut SwiftFrame) {
    // A part is passed in its four words.
    let part = [f.arg(0), f.arg(1), f.arg(2), f.arg(3)];
    let s = crate::string_overlay::read_str_proto(part.as_ptr() as u64);
    f.ret1(obuntu_abi_foundation::strings::nsstring_from_str(&s) as u64);
}

// ---------------------------------------------------------------- Ranges, coders and errors

extern "C" fn b_common(f: &mut SwiftFrame) {
    let (a, b) = ((f.arg(0), f.arg(0) + f.arg(1)), (f.arg(2), f.arg(2) + f.arg(3)));
    let (from, to) = (a.0.max(b.0), a.1.min(b.1));
    if from <= to { f.ret4(from, to - from, 0, 0) } else { f.ret4(0, 0, 1, 0) }
}
extern "C" fn b_range_to_objc(f: &mut SwiftFrame) {
    f.ret1(objc_retain(send(class("NSValue"), "valueWithRange:", &[f.arg(0) as usize, f.arg(1) as usize])) as u64);
}
/// `_conditionallyBridgeFromObjectiveC(_: NSValue, result: inout NSRange?) -> Bool`.
extern "C" fn b_range_from_objc(f: &mut SwiftFrame) {
    let (v, out) = (f.arg(0) as Id, f.arg(1));
    let mut range = [0u64; 2];
    // SAFETY: a value's type is a string that stays.
    let kind = unsafe { std::ffi::CStr::from_ptr(send(v, "objCType", &[]) as *const std::ffi::c_char) };
    let is_range = kind.to_bytes().starts_with(b"{_NSRange=");
    if is_range {
        send(v, "getValue:", &[range.as_mut_ptr() as usize]);
        wr64(out, range[0]);
        wr64(out + 8, range[1]);
    }
    rt::wr8(out + 16, !is_range as u8);
    f.ret1(is_range as u64);
}
/// `NSCoder.decodeObject(of: T.Type, forKey: String) -> T?`.
extern "C" fn b_decode(f: &mut SwiftFrame) {
    let class = crate::metadata::swift_getObjCClassFromMetadata(f.arg(0) as *const c_void);
    let o = send(f.self_ as Id, "decodeObjectOfClass:forKey:", &[class as usize, text(&string_arg(f, 1)) as usize]);
    f.ret1(objc_retain(o) as u64);
}

/// `_code` and `_domain` of an error that is a `CustomNSError`: what it says itself. The types
/// are the error's own, then how it is one.
extern "C" fn b_error_code(f: &mut SwiftFrame) {
    const CODE: u64 = 24;
    let (ty, table) = (f.arg(0), f.arg(1));
    let r = rt::call(rd64(table + CODE), f.self_, 0, &[ty, table]);
    f.ret1(r.ints[0]);
}
extern "C" fn b_error_domain(f: &mut SwiftFrame) {
    const DOMAIN: u64 = 16;
    let (ty, table) = (f.arg(0), f.arg(1));
    let r = rt::call(rd64(table + DOMAIN), ty, 0, &[ty, table]);
    f.ret2(r.ints[0], r.ints[1]);
}

macro_rules! functions {
    ($($entry:ident $body:ident [$($symbol:literal),*];)*) => {
        $(crate::swift_entry!($entry, $body);)*
        pub fn symbols(syms: &mut HashMap<&'static str, usize>) {
            $($(syms.insert(concat!("_$s", $symbol), crate::swift_entry_addr!($entry));)*)*
        }
    };
}
functions! {
    obuntu_aot_tx_composed b_composed ["Sy10FoundationE37precomposedStringWithCanonicalMappingSSvg"];
    obuntu_aot_tx_decomposed b_decomposed ["Sy10FoundationE36decomposedStringWithCanonicalMappingSSvg"];
    obuntu_aot_tx_composed_alike b_composed_alike ["Sy10FoundationE41precomposedStringWithCompatibilityMappingSSvg"];
    obuntu_aot_tx_decomposed_alike b_decomposed_alike ["Sy10FoundationE40decomposedStringWithCompatibilityMappingSSvg"];
    obuntu_aot_tx_transformed b_transformed ["Sy10FoundationE17applyingTransform_7reverseSSSgSo08NSStringC0a_SbtF"];
    obuntu_aot_tx_can_be b_can_be ["Sy10FoundationE14canBeConverted2toSbSSAAE8EncodingV_tF"];
    obuntu_aot_tx_bytes_in b_bytes_in ["Sy10FoundationE13lengthOfBytes5usingSiSSAAE8EncodingV_tF"];
    obuntu_aot_tx_padded b_padded ["Sy10FoundationE7padding8toLength7withPad10startingAtSSSi_qd__SitSyRd__lF"];
    obuntu_aot_tx_lines b_lines ["Sy10FoundationE9lineRange3forSnySS5IndexVGqd___tSXRd__AE5BoundRtd__lF"];
    obuntu_aot_tx_paragraphs b_paragraphs ["Sy10FoundationE14paragraphRange3forSnySS5IndexVGqd___tSXRd__AE5BoundRtd__lF"];
    obuntu_aot_tx_line_start b_line_start ["Sy10FoundationE12getLineStart_3end11contentsEnd3forySpySS5IndexVG_A2Hqd__tSXRd__AG5BoundRtd__lF"];
    obuntu_aot_tx_paragraph_start b_paragraph_start ["Sy10FoundationE17getParagraphStart_3end11contentsEnd3forySpySS5IndexVG_A2Hqd__tSXRd__AG5BoundRtd__lF"];
    obuntu_aot_tx_pieces b_pieces ["Sy10FoundationE19enumerateSubstrings2in7options_yqd___So26NSStringEnumerationOptionsVySSSg_SnySS5IndexVGAJSbztctSXRd__AI5BoundRtd__lF"];
    obuntu_aot_tx_part_to_objc b_part_to_objc ["Ss10FoundationE19_bridgeToObjectiveCSo8NSStringCyF"];
    obuntu_aot_tx_common b_common ["So8_NSRangeV10FoundationE12intersectionyABSgABF"];
    obuntu_aot_tx_range_to_objc b_range_to_objc ["So8_NSRangeV10FoundationE19_bridgeToObjectiveCSo7NSValueCyF"];
    obuntu_aot_tx_range_from_objc b_range_from_objc ["So8_NSRangeV10FoundationE34_conditionallyBridgeFromObjectiveC_6resultSbSo7NSValueC_ABSgztFZ"];
    obuntu_aot_tx_decode b_decode ["So7NSCoderC10FoundationE12decodeObject2of6forKeyxSgxm_SStSo8NSObjectCRbzSo8NSCodingRzlF"];
    obuntu_aot_tx_error_code b_error_code ["s5ErrorP10FoundationAC13CustomNSErrorRzrlE5_codeSivg"];
    obuntu_aot_tx_error_domain b_error_domain ["s5ErrorP10FoundationAC13CustomNSErrorRzrlE7_domainSSvg"];
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, s: &str, args: &[u64]) -> [u64; 4] {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        let own = words(s);
        rt::call(syms[format!("_$s{name}").as_str()] as u64, own.as_ptr() as u64, 0, args).ints
    }
    fn said(r: [u64; 4]) -> String {
        SwiftString { count_and_flags: r[0], object: r[1] }.to_utf8_string()
    }

    #[test]
    fn letters_lines_and_words_are_found() {
        obuntu_abi_foundation::init_foundation_classes();
        let apart = said(call("Sy10FoundationE36decomposedStringWithCanonicalMappingSSvg", "é", &[]));
        assert_eq!(apart, "e\u{301}");
        assert_eq!(said(call("Sy10FoundationE37precomposedStringWithCanonicalMappingSSvg", &apart, &[])), "é");
        assert_eq!(said(call("Sy10FoundationE7padding8toLength7withPad10startingAtSSSi_qd__SitSyRd__lF", "ab", &[5, words("xyz").as_ptr() as u64, 1])), "abyzx");

        let range_type = crate::ranges::range_of(rt::known_type("SS5IndexV"));
        // The é takes two bytes and one unit.
        let (s, second) = ("é one\ntwo\n", [index(8), index(8)]);
        let r = call("Sy10FoundationE9lineRange3forSnySS5IndexVGqd___tSXRd__AE5BoundRtd__lF", s, &[second.as_ptr() as u64, rt::known_type("SS"), range_type]);
        assert_eq!((r[0] >> 16, r[1] >> 16), (7, 11));

        let r = call("So8_NSRangeV10FoundationE12intersectionyABSgABF", "", &[2, 5, 4, 10]);
        assert_eq!(&r[..3], &[4, 3, 0]);
        assert_eq!(call("So8_NSRangeV10FoundationE12intersectionyABSgABF", "", &[0, 1, 4, 1])[2], 1);
    }
}
