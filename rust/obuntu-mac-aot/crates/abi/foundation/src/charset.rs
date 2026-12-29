//! `NSCharacterSet`, `NSMutableCharacterSet` and `NSScanner`. What letters, digits, symbols and
//! so on are comes from ICU's copy of Unicode.

use crate::containers::Indexes;
use crate::strings::NSRange;
use crate::support::*;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// A set of characters, by code point.
#[derive(Clone, Default, PartialEq)]
pub struct Characters(Arc<Indexes>);
const END: usize = 0x11_0000;

impl Characters {
    fn of(f: impl FnOnce(&mut Indexes)) -> Characters {
        let mut i = Indexes::default();
        f(&mut i);
        Characters(Arc::new(i))
    }
    pub fn of_text(s: &str) -> Characters {
        Characters::of(|i| s.chars().for_each(|c| i.insert(c as usize, c as usize + 1)))
    }
    pub fn of_range(from: usize, to: usize) -> Characters {
        Characters::of(|i| i.insert(from, to.min(END)))
    }
    pub fn contains(&self, c: u32) -> bool {
        self.0.contains(c as usize, c as usize + 1)
    }
    pub fn union(&self, other: &Characters) -> Characters {
        let mut i = (*self.0).clone();
        other.0.ranges().for_each(|(s, e)| i.insert(s, e));
        Characters(Arc::new(i))
    }
    pub fn subtracting(&self, other: &Characters) -> Characters {
        let mut i = (*self.0).clone();
        other.0.ranges().for_each(|(s, e)| i.remove(s, e));
        Characters(Arc::new(i))
    }
    pub fn inverted(&self) -> Characters {
        Characters::of_range(0, END).subtracting(self)
    }
    pub fn intersection(&self, other: &Characters) -> Characters {
        self.subtracting(&other.inverted())
    }
    pub fn is_empty(&self) -> bool {
        self.0.count() == 0
    }
    pub fn hash(&self) -> usize {
        self.0.ranges().fold(11, |h, (s, e)| h.wrapping_mul(31).wrapping_add(s ^ (e << 21)))
    }
}

/// Characters of the general categories in `mask`, by ICU's numbers.
fn categories(mask: u32) -> Characters {
    static KIND: OnceLock<Vec<(u32, u8)>> = OnceLock::new();
    // Where each run of one category begins, found once.
    let runs = KIND.get_or_init(|| {
        let Some(f) = crate::icu::symbol("u_charType") else {
            eprintln!("[obuntu-mac-aot] ICU (libicu) is needed for character sets, and is not installed");
            std::process::exit(1)
        };
        let f: extern "C" fn(i32) -> i8 = unsafe { std::mem::transmute(f) };
        let mut runs: Vec<(u32, u8)> = Vec::new();
        for c in 0..END as u32 {
            let k = f(c as i32) as u8;
            if runs.last().is_none_or(|r| r.1 != k) {
                runs.push((c, k));
            }
        }
        runs.push((END as u32, 0));
        runs
    });
    Characters::of(|i| runs.windows(2).filter(|w| mask >> w[0].1 & 1 != 0).for_each(|w| i.insert(w[0].0 as usize, w[1].0 as usize)))
}
/// Characters that are made of others, like é.
fn decomposable() -> Characters {
    const DECOMPOSITION_TYPE: i32 = 0x1003;
    const CANONICAL: i32 = 1;
    let Some(f) = crate::icu::symbol("u_getIntPropertyValue") else { return Characters::default() };
    let f: extern "C" fn(i32, i32) -> i32 = unsafe { std::mem::transmute(f) };
    Characters::of(|i| (0..END).filter(|&c| f(c as i32, DECOMPOSITION_TYPE) == CANONICAL).for_each(|c| i.insert(c, c + 1)))
}

const LETTERS: u32 = 0b1_1111_1110; // with marks
const MARKS: u32 = 0b1_1100_0000;
const NUMBERS: u32 = 0b1110_0000_0000;
const NEWLINES: &str = "\n\u{b}\u{c}\r\u{85}\u{2028}\u{2029}";
const IN_URLS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~!$&'()*+,=";

/// Apple's sets, by the start of the method's name.
const NAMED: [(&str, fn() -> Characters); 21] = [
    ("controlCharacterSet", || categories(1 << 15 | 1 << 16)),
    ("whitespaceCharacterSet", || categories(1 << 12).union(&Characters::of_text("\t"))),
    ("whitespaceAndNewlineCharacterSet", || categories(0b111 << 12).union(&Characters::of_text("\t")).union(&Characters::of_text(NEWLINES))),
    ("newlineCharacterSet", || Characters::of_text(NEWLINES)),
    ("decimalDigitCharacterSet", || categories(1 << 9)),
    ("letterCharacterSet", || categories(LETTERS)),
    ("lowercaseLetterCharacterSet", || categories(1 << 2)),
    ("uppercaseLetterCharacterSet", || categories(1 << 1 | 1 << 3)),
    ("capitalizedLetterCharacterSet", || categories(1 << 3)),
    ("nonBaseCharacterSet", || categories(MARKS)),
    ("alphanumericCharacterSet", || categories(LETTERS | NUMBERS)),
    ("decomposableCharacterSet", decomposable),
    ("illegalCharacterSet", || categories(1)),
    ("punctuationCharacterSet", || categories(0b11111 << 19 | 0b11 << 28)),
    ("symbolCharacterSet", || categories(0b1111 << 24)),
    ("URLUserAllowedCharacterSet", || Characters::of_text(IN_URLS).union(&Characters::of_text(";"))),
    ("URLPasswordAllowedCharacterSet", || Characters::of_text(IN_URLS).union(&Characters::of_text(";"))),
    ("URLHostAllowedCharacterSet", || Characters::of_text(IN_URLS).union(&Characters::of_text(";:[]"))),
    ("URLPathAllowedCharacterSet", || Characters::of_text(IN_URLS).union(&Characters::of_text("/:@"))),
    ("URLQueryAllowedCharacterSet", || Characters::of_text(IN_URLS).union(&Characters::of_text(";/:@?"))),
    ("URLFragmentAllowedCharacterSet", || Characters::of_text(IN_URLS).union(&Characters::of_text(";/:@?"))),
];
pub fn named(name: &str) -> Characters {
    static KNOWN: Mutex<Option<HashMap<&'static str, Characters>>> = Mutex::new(None);
    let Some(&(name, f)) = NAMED.iter().find(|n| n.0 == name) else { return Characters::default() };
    KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().entry(name).or_insert_with(f).clone()
}

// ---------------------------------------------------------------- NSCharacterSet

pub fn characters(o: Id) -> Characters {
    if is_a(o, "NSCharacterSet") { with::<Characters, _>(o, |c| c.clone()) } else { Characters::default() }
}
pub fn new_character_set(c: Characters) -> Id {
    make(class("NSCharacterSet"), c)
}
pub(crate) fn charset_contains(o: *const std::ffi::c_void, c: char) -> bool {
    is_a(o as Id, "NSCharacterSet") && with::<Characters, _>(o as Id, |s| s.contains(c as u32))
}
extern "C-unwind" fn cs_named(class: Id, name: Sel) -> Id {
    make(class, named(unsafe { std::ffi::CStr::from_ptr(name) }.to_str().unwrap_or("")))
}
extern "C-unwind" fn cs_text(class: Id, _: Sel, s: Id) -> Id {
    make(class, Characters::of_text(&string(s).unwrap_or_default()))
}
extern "C-unwind" fn cs_range(class: Id, _: Sel, r: NSRange) -> Id {
    make(class, Characters::of_range(r.location, r.location.saturating_add(r.length)))
}
/// A plane is 8192 bytes, a bit for each character; those after the first begin with their number.
const PLANE: usize = 8192;
fn from_bitmap(b: &[u8]) -> Characters {
    let set = |i: &mut Indexes, plane: usize, bits: &[u8]| {
        for c in (0..bits.len() * 8).filter(|c| bits[c / 8] >> (c % 8) & 1 != 0) {
            i.insert(plane << 16 | c, (plane << 16 | c) + 1);
        }
    };
    Characters::of(|i| {
        set(i, 0, &b[..b.len().min(PLANE)]);
        b.get(PLANE..).unwrap_or_default().chunks(PLANE + 1).filter(|p| p[0] <= 16).for_each(|p| set(i, p[0] as usize, &p[1..]));
    })
}
extern "C-unwind" fn cs_from_bitmap(class: Id, _: Sel, data: Id) -> Id {
    make(class, from_bitmap(&crate::values::nsdata_to_vec(data).unwrap_or_default()))
}
extern "C-unwind" fn cs_bitmap(this: Id, _: Sel) -> Id {
    let c = characters(this);
    let mut out = Vec::new();
    for plane in 0..17 {
        let part = c.intersection(&Characters::of_range(plane << 16, (plane + 1) << 16));
        if plane > 0 && part.is_empty() {
            continue;
        }
        if plane > 0 {
            out.push(plane as u8);
        }
        let at = out.len();
        out.resize(at + PLANE, 0);
        part.0.all().for_each(|x| out[at + (x & 0xffff) / 8] |= 1 << (x % 8));
    }
    objc_autorelease(crate::values::nsdata_from_bytes(&out))
}
extern "C-unwind" fn cs_from_file(class: Id, _: Sel, path: Id) -> Id {
    string(path).and_then(|p| std::fs::read(p).ok()).map_or(NIL, |b| make(class, from_bitmap(&b)))
}
extern "C-unwind" fn cs_is_member(this: Id, _: Sel, c: u16) -> bool {
    with::<Characters, _>(this, |s| s.contains(c as u32))
}
extern "C-unwind" fn cs_is_long_member(this: Id, _: Sel, c: u32) -> bool {
    with::<Characters, _>(this, |s| s.contains(c))
}
extern "C-unwind" fn cs_inverted(this: Id, _: Sel) -> Id {
    new_character_set(characters(this).inverted())
}
extern "C-unwind" fn cs_superset(this: Id, _: Sel, other: Id) -> bool {
    characters(other).subtracting(&characters(this)).is_empty()
}
extern "C-unwind" fn cs_in_plane(this: Id, _: Sel, plane: u8) -> bool {
    let from = (plane as usize) << 16;
    !characters(this).intersection(&Characters::of_range(from, from + 0x1_0000)).is_empty()
}
extern "C-unwind" fn cs_equal(this: Id, _: Sel, other: Id) -> bool {
    this == other || is_a(other, "NSCharacterSet") && characters(this) == characters(other)
}
extern "C-unwind" fn cs_hash(this: Id, _: Sel) -> usize {
    characters(this).hash()
}
extern "C-unwind" fn cs_copy(this: Id, _: Sel, _zone: usize) -> Id {
    objc_retain(new_character_set(characters(this)))
}
extern "C-unwind" fn cs_mutable_copy(this: Id, _: Sel, _zone: usize) -> Id {
    objc_retain(make(class("NSMutableCharacterSet"), characters(this)))
}

fn change(this: Id, f: impl FnOnce(&Characters) -> Characters) {
    with::<Characters, _>(this, |c| *c = f(c));
}
extern "C-unwind" fn mcs_add(this: Id, _: Sel, s: Id) {
    let s = Characters::of_text(&string(s).unwrap_or_default());
    change(this, |c| c.union(&s));
}
extern "C-unwind" fn mcs_remove(this: Id, _: Sel, s: Id) {
    let s = Characters::of_text(&string(s).unwrap_or_default());
    change(this, |c| c.subtracting(&s));
}
extern "C-unwind" fn mcs_add_range(this: Id, _: Sel, r: NSRange) {
    change(this, |c| c.union(&Characters::of_range(r.location, r.location.saturating_add(r.length))));
}
extern "C-unwind" fn mcs_remove_range(this: Id, _: Sel, r: NSRange) {
    change(this, |c| c.subtracting(&Characters::of_range(r.location, r.location.saturating_add(r.length))));
}
extern "C-unwind" fn mcs_union(this: Id, _: Sel, other: Id) {
    let o = characters(other);
    change(this, |c| c.union(&o));
}
extern "C-unwind" fn mcs_intersect(this: Id, _: Sel, other: Id) {
    let o = characters(other);
    change(this, |c| c.intersection(&o));
}
extern "C-unwind" fn mcs_invert(this: Id, _: Sel) {
    change(this, |c| c.inverted());
}

// ---------------------------------------------------------------- NSScanner

/// Text read from the start to the end; places are in UTF-16, as everywhere in Foundation.
#[derive(Default)]
struct Scan {
    source: Held,
    text: Vec<u16>,
    at: usize,
    /// What to pass over before each thing read; spaces and newlines unless set.
    skip: Option<Characters>,
    case_sensitive: bool,
    locale: Held,
}
impl Scan {
    fn at_char(&self, at: usize) -> Option<(char, usize)> {
        let c = char::decode_utf16(self.text.get(at..)?.iter().copied().take(2)).next()?;
        Some(c.map_or((char::REPLACEMENT_CHARACTER, 1), |c| (c, c.len_utf16())))
    }
    /// The end of the characters from `at` on that `f` likes.
    fn run(&self, mut at: usize, f: impl Fn(char) -> bool) -> usize {
        while let Some((_, n)) = self.at_char(at).filter(|(c, _)| f(*c)) {
            at += n;
        }
        at
    }
    fn start(&self) -> usize {
        match &self.skip {
            Some(s) => self.run(self.at, |c| s.contains(c as u32)),
            None => self.at,
        }
    }
    fn slice(&self, from: usize, to: usize) -> String {
        String::from_utf16_lossy(&self.text[from..to])
    }
    fn same(&self, at: usize, what: &[u16]) -> bool {
        let Some(own) = self.text.get(at..at + what.len()) else { return false };
        own == what || !self.case_sensitive && String::from_utf16_lossy(own).to_lowercase() == String::from_utf16_lossy(what).to_lowercase()
    }
    /// Reads what `f` finds from the start, its end given.
    fn take<T>(&mut self, f: impl FnOnce(&Scan, usize) -> Option<(T, usize)>) -> Option<T> {
        let (v, to) = f(self, self.start())?;
        self.at = to;
        Some(v)
    }
    fn exact(&mut self, what: &str) -> Option<String> {
        let what: Vec<u16> = what.encode_utf16().collect();
        self.take(|s, at| (!what.is_empty() && s.same(at, &what)).then(|| (s.slice(at, at + what.len()), at + what.len())))
    }
    fn up_to(&mut self, what: &str) -> Option<String> {
        let what: Vec<u16> = what.encode_utf16().collect();
        self.take(|s, at| {
            let end = (at..s.text.len()).find(|&i| !what.is_empty() && s.same(i, &what)).unwrap_or(s.text.len());
            (end > at).then(|| (s.slice(at, end), end))
        })
    }
    fn of_set(&mut self, set: &Characters, wanted: bool) -> Option<String> {
        self.take(|s, at| {
            let end = s.run(at, |c| set.contains(c as u32) == wanted);
            (end > at).then(|| (s.slice(at, end), end))
        })
    }
    /// A whole number in decimal; one too large gives the limit.
    fn integer(&mut self) -> Option<i128> {
        self.take(|s, at| {
            let signed = matches!(s.at_char(at), Some(('-' | '+', _))) as usize;
            let end = s.run(at + signed, |c| c.is_ascii_digit());
            (end > at + signed).then(|| {
                let v = s.slice(at + signed, end).parse().unwrap_or(i128::MAX);
                (if s.text[at] == '-' as u16 { -v } else { v }, end)
            })
        })
    }
    fn hex(&mut self) -> Option<u128> {
        self.take(|s, at| {
            let digit = |c: char| c.is_ascii_hexdigit();
            let prefixed = s.text.get(at) == Some(&48) && matches!(s.text.get(at + 1), Some(0x78 | 0x58)) && s.at_char(at + 2).is_some_and(|c| digit(c.0));
            let from = at + 2 * prefixed as usize;
            let end = s.run(from, digit);
            (end > from).then(|| (u128::from_str_radix(&s.slice(from, end), 16).unwrap_or(u128::MAX), end))
        })
    }
    /// The longest number with a point and power of ten, and its text.
    fn number(&mut self) -> Option<String> {
        let point = if self.locale.get().is_null() { ".".to_owned() } else { string(send(self.locale.get(), "decimalSeparator", &[])).unwrap_or(".".into()) };
        let point = point.chars().next().unwrap_or('.');
        self.take(|s, at| {
            let digits = |from| s.run(from, |c: char| c.is_ascii_digit());
            let is = |i, list: &[char]| s.at_char(i).is_some_and(|c| list.contains(&c.0));
            let from = at + is(at, &['-', '+']) as usize;
            let whole = digits(from);
            let mut end = whole;
            let mut fraction = String::new();
            if is(whole, &[point]) {
                let e = digits(whole + 1);
                if e > whole + 1 || whole > from {
                    fraction = s.slice(whole + 1, e);
                    end = e;
                }
            }
            if whole == from && fraction.is_empty() {
                return None;
            }
            let mut out = format!("{}0{}.{fraction}0", if is(at, &['-']) { "-" } else { "" }, s.slice(from, whole));
            if is(end, &['e', 'E']) {
                let e = end + 1 + is(end + 1, &['-', '+']) as usize;
                if digits(e) > e {
                    out += "e";
                    out += &s.slice(end + 1, digits(e));
                    end = digits(e);
                }
            }
            Some((out, end))
        })
    }
}
fn scan<R>(this: Id, f: impl FnOnce(&mut Scan) -> R) -> R {
    with::<Scan, _>(this, f)
}
fn begin(this: Id, s: Id) -> Id {
    let t = string(s).unwrap_or_default();
    let source = Held::new(objc_autorelease(send(s, "copy", &[])));
    let skip = Some(named("whitespaceAndNewlineCharacterSet"));
    scan(this, |x| *x = Scan { source, text: t.encode_utf16().collect(), skip, ..Scan::default() });
    this
}
extern "C-unwind" fn sc_init(this: Id, _: Sel, s: Id) -> Id {
    begin(this, s)
}
extern "C-unwind" fn sc_make(class: Id, _: Sel, s: Id) -> Id {
    begin(make(class, Scan::default()), s)
}
extern "C-unwind" fn sc_make_localized(class: Id, _: Sel, s: Id) -> Id {
    let o = begin(make(class, Scan::default()), s);
    let locale = Held::new(send(self::class("NSLocale"), "currentLocale", &[]));
    scan(o, |x| x.locale = locale);
    o
}
extern "C-unwind" fn sc_string(this: Id, _: Sel) -> Id {
    scan(this, |s| s.source.clone()).get()
}
extern "C-unwind" fn sc_location(this: Id, _: Sel) -> usize {
    scan(this, |s| s.at)
}
extern "C-unwind" fn sc_set_location(this: Id, _: Sel, at: usize) {
    scan(this, |s| s.at = at.min(s.text.len()));
}
extern "C-unwind" fn sc_skipped(this: Id, _: Sel) -> Id {
    scan(this, |s| s.skip.clone()).map_or(NIL, new_character_set)
}
extern "C-unwind" fn sc_set_skipped(this: Id, _: Sel, set: Id) {
    let set = (!set.is_null()).then(|| characters(set));
    scan(this, |s| s.skip = set);
}
extern "C-unwind" fn sc_case(this: Id, _: Sel) -> bool {
    scan(this, |s| s.case_sensitive)
}
extern "C-unwind" fn sc_set_case(this: Id, _: Sel, on: bool) {
    scan(this, |s| s.case_sensitive = on);
}
extern "C-unwind" fn sc_locale(this: Id, _: Sel) -> Id {
    scan(this, |s| s.locale.clone()).get()
}
extern "C-unwind" fn sc_set_locale(this: Id, _: Sel, l: Id) {
    let l = Held::new(l);
    scan(this, |s| s.locale = l);
}
extern "C-unwind" fn sc_at_end(this: Id, _: Sel) -> bool {
    scan(this, |s| s.start() >= s.text.len())
}
/// Gives a caller what was read, if it asked for it.
fn give<T>(v: Option<T>, out: *mut T) -> bool {
    v.map(|v| if !out.is_null() { unsafe { out.write_unaligned(v) } }).is_some()
}
fn give_text(v: Option<String>, out: *mut Id) -> bool {
    give(v.map(|t| text(&t)), out)
}
extern "C-unwind" fn sc_exact(this: Id, _: Sel, what: Id, out: *mut Id) -> bool {
    let what = string(what).unwrap_or_default();
    give_text(scan(this, |s| s.exact(&what)), out)
}
extern "C-unwind" fn sc_up_to(this: Id, _: Sel, what: Id, out: *mut Id) -> bool {
    let what = string(what).unwrap_or_default();
    give_text(scan(this, |s| s.up_to(&what)), out)
}
extern "C-unwind" fn sc_set(this: Id, _: Sel, set: Id, out: *mut Id) -> bool {
    let set = characters(set);
    give_text(scan(this, |s| s.of_set(&set, true)), out)
}
extern "C-unwind" fn sc_up_to_set(this: Id, _: Sel, set: Id, out: *mut Id) -> bool {
    let set = characters(set);
    give_text(scan(this, |s| s.of_set(&set, false)), out)
}
extern "C-unwind" fn sc_int(this: Id, _: Sel, out: *mut i32) -> bool {
    give(scan(this, Scan::integer).map(|v| v.clamp(i32::MIN as i128, i32::MAX as i128) as i32), out)
}
extern "C-unwind" fn sc_long(this: Id, _: Sel, out: *mut i64) -> bool {
    give(scan(this, Scan::integer).map(|v| v.clamp(i64::MIN as i128, i64::MAX as i128) as i64), out)
}
extern "C-unwind" fn sc_unsigned(this: Id, _: Sel, out: *mut u64) -> bool {
    give(scan(this, Scan::integer).map(|v| v.clamp(0, u64::MAX as i128) as u64), out)
}
extern "C-unwind" fn sc_hex(this: Id, _: Sel, out: *mut u32) -> bool {
    give(scan(this, Scan::hex).map(|v| v.min(u32::MAX as u128) as u32), out)
}
extern "C-unwind" fn sc_hex_long(this: Id, _: Sel, out: *mut u64) -> bool {
    give(scan(this, Scan::hex).map(|v| v.min(u64::MAX as u128) as u64), out)
}
extern "C-unwind" fn sc_double(this: Id, _: Sel, out: *mut f64) -> bool {
    give(scan(this, Scan::number).and_then(|t| t.parse().ok()), out)
}
extern "C-unwind" fn sc_float(this: Id, _: Sel, out: *mut f32) -> bool {
    give(scan(this, Scan::number).and_then(|t| t.parse().ok()), out)
}

pub fn register() {
    let c = define::<Characters>("NSCharacterSet", "NSObject");
    NAMED.iter().for_each(|n| class_methods(c, &[(n.0, cs_named as P)]));
    class_methods(c, &[
        ("characterSetWithCharactersInString:", cs_text as P),
        ("characterSetWithRange:", cs_range as P),
        ("characterSetWithBitmapRepresentation:", cs_from_bitmap as P),
        ("characterSetWithContentsOfFile:", cs_from_file as P),
    ]);
    methods(c, &[
        ("init", init::<Characters> as P),
        ("characterIsMember:", cs_is_member as P),
        ("longCharacterIsMember:", cs_is_long_member as P),
        ("invertedSet", cs_inverted as P),
        ("isSupersetOfSet:", cs_superset as P),
        ("hasMemberInPlane:", cs_in_plane as P),
        ("bitmapRepresentation", cs_bitmap as P),
        ("isEqual:", cs_equal as P),
        ("hash", cs_hash as P),
        ("copyWithZone:", cs_copy as P),
        ("mutableCopyWithZone:", cs_mutable_copy as P),
    ]);
    let m = define::<Characters>("NSMutableCharacterSet", "NSCharacterSet");
    methods(m, &[
        ("addCharactersInString:", mcs_add as P),
        ("removeCharactersInString:", mcs_remove as P),
        ("addCharactersInRange:", mcs_add_range as P),
        ("removeCharactersInRange:", mcs_remove_range as P),
        ("formUnionWithCharacterSet:", mcs_union as P),
        ("formIntersectionWithCharacterSet:", mcs_intersect as P),
        ("invert", mcs_invert as P),
    ]);
    let s = define::<Scan>("NSScanner", "NSObject");
    class_methods(s, &[("scannerWithString:", sc_make as P), ("localizedScannerWithString:", sc_make_localized as P)]);
    methods(s, &[
        ("initWithString:", sc_init as P),
        ("string", sc_string as P),
        ("scanLocation", sc_location as P),
        ("setScanLocation:", sc_set_location as P),
        ("charactersToBeSkipped", sc_skipped as P),
        ("setCharactersToBeSkipped:", sc_set_skipped as P),
        ("caseSensitive", sc_case as P),
        ("setCaseSensitive:", sc_set_case as P),
        ("locale", sc_locale as P),
        ("setLocale:", sc_set_locale as P),
        ("isAtEnd", sc_at_end as P),
        ("scanString:intoString:", sc_exact as P),
        ("scanUpToString:intoString:", sc_up_to as P),
        ("scanCharactersFromSet:intoString:", sc_set as P),
        ("scanUpToCharactersFromSet:intoString:", sc_up_to_set as P),
        ("scanInt:", sc_int as P),
        ("scanInteger:", sc_long as P),
        ("scanLongLong:", sc_long as P),
        ("scanUnsignedLongLong:", sc_unsigned as P),
        ("scanHexInt:", sc_hex as P),
        ("scanHexLongLong:", sc_hex_long as P),
        ("scanDouble:", sc_double as P),
        ("scanFloat:", sc_float as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_know_their_characters() {
        crate::init_foundation_classes();
        let set = |name: &str| send(class("NSCharacterSet"), name, &[]);
        let has = |s: Id, c: char| asks(s, "longCharacterIsMember:", &[c as usize]);
        for (name, inside, outside) in [
            ("letterCharacterSet", "aZéß字", "1 _."),
            ("decimalDigitCharacterSet", "09٣", "a½"),
            ("alphanumericCharacterSet", "a9é½", "- "),
            ("punctuationCharacterSet", ".,!“—", "a+$"),
            ("symbolCharacterSet", "+$©😀", "a."),
            ("whitespaceCharacterSet", " \t\u{a0}", "\na"),
            ("whitespaceAndNewlineCharacterSet", " \n\r\u{2028}", "a"),
            ("newlineCharacterSet", "\n\r", " \t"),
            ("uppercaseLetterCharacterSet", "AÉ", "aé"),
            ("controlCharacterSet", "\0\u{1b}\u{200d}", "a "),
            ("URLHostAllowedCharacterSet", "a-.:[]", "/?#%"),
            ("URLPathAllowedCharacterSet", "a/:@", "?#%; "),
            ("URLQueryAllowedCharacterSet", "a?/=&", "#% \""),
        ] {
            inside.chars().for_each(|c| assert!(has(set(name), c), "{c:?} in {name}"));
            outside.chars().for_each(|c| assert!(!has(set(name), c), "{c:?} not in {name}"));
            assert!(has(send(set(name), "invertedSet", &[]), outside.chars().next().unwrap()));
        }
        let m = objc_autorelease(send(set("decimalDigitCharacterSet"), "mutableCopy", &[]));
        send(m, "addCharactersInString:", &[text("xy😀") as usize]);
        send(m, "removeCharactersInString:", &[text("9") as usize]);
        assert!(has(m, 'x') && has(m, '8') && !has(m, '9') && has(m, '😀'));
        let bits = send(m, "bitmapRepresentation", &[]);
        let back = send(class("NSCharacterSet"), "characterSetWithBitmapRepresentation:", &[bits as usize]);
        assert!(asks(back, "isEqual:", &[m as usize]) && asks(back, "hasMemberInPlane:", &[1]));
        assert!(asks(m, "isSupersetOfSet:", &[send(class("NSCharacterSet"), "characterSetWithCharactersInString:", &[text("x1") as usize]) as usize]));
    }

    #[test]
    fn scanners_read_text_piece_by_piece() {
        crate::init_foundation_classes();
        let s = send(class("NSScanner"), "scannerWithString:", &[text("  Width: -12px, 3.5e2 0xFF end é") as usize]);
        let mut out = NIL;
        let p = &mut out as *mut Id as usize;
        assert!(asks(s, "scanUpToString:intoString:", &[text(":") as usize, p]));
        assert_eq!(string(out).unwrap(), "Width");
        assert!(!asks(s, "scanString:intoString:", &[text("x") as usize, 0]));
        assert!(asks(s, "scanString:intoString:", &[text(":") as usize, 0]));
        let (mut n, mut d, mut h) = (0i64, 0f64, 0u32);
        assert!(asks(s, "scanInteger:", &[&mut n as *mut i64 as usize]) && n == -12);
        assert!(asks(s, "scanString:intoString:", &[text("PX,") as usize, p]));
        assert_eq!(string(out).unwrap(), "px,");
        assert!(asks(s, "scanDouble:", &[&mut d as *mut f64 as usize]) && d == 350.0);
        assert!(asks(s, "scanHexInt:", &[&mut h as *mut u32 as usize]) && h == 255);
        let letters = send(class("NSCharacterSet"), "letterCharacterSet", &[]);
        assert!(asks(s, "scanCharactersFromSet:intoString:", &[letters as usize, p]));
        assert_eq!(string(out).unwrap(), "end");
        assert!(!asks(s, "isAtEnd", &[]));
        send(s, "setCharactersToBeSkipped:", &[0]);
        assert!(!asks(s, "scanString:intoString:", &[text("é") as usize, 0]));
        assert!(asks(s, "scanUpToCharactersFromSet:intoString:", &[letters as usize, p]));
        assert!(asks(s, "scanString:intoString:", &[text("é") as usize, 0]) && asks(s, "isAtEnd", &[]));
    }
}
