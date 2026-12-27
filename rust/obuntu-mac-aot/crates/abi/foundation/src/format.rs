//! Format strings (`%@`, `%.2f`, `%1$ld`, …) as `NSString`, `CFString`, `NSLog` and Swift's
//! `String(format:)` understand them.

use crate::strings::nsstring_to_string;
use obuntu_abi_objc::variadic::VaArgs;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::fmt::Write;

unsafe extern "C" {
    fn snprintf(buf: *mut c_char, size: usize, fmt: *const c_char, ...) -> c_int;
}

/// How a locale writes numbers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Separators {
    pub decimal: &'static str,
    pub group: &'static str,
    /// Groups after the first have two digits (as in India).
    pub pairs: bool,
    /// Numbers of four digits are not grouped.
    pub long_only: bool,
}

/// The separators of the locale called `id` (such as `de_CH`), after the Unicode locale data.
pub fn separators(id: &str) -> Separators {
    const NBSP: &str = "\u{a0}";
    const NARROW: &str = "\u{202f}";
    let id = id.split(['@', '.']).next().unwrap_or_default().replace('-', "_");
    let mut parts = id.split('_');
    let language = parts.next().unwrap_or_default();
    let region = parts.find(|p| p.len() == 2 || p.len() == 3 && p.bytes().all(|b| b.is_ascii_digit())).unwrap_or_default();
    let (decimal, group) = match (language, region) {
        ("de" | "it" | "rm" | "gsw", "CH" | "LI") => (".", "’"),
        ("de", "AT") | ("fr", "CA") | ("pt", "PT") => (",", NBSP),
        ("es", "MX" | "US" | "419" | "PR" | "DO" | "GT" | "HN" | "NI" | "PA" | "PE" | "SV") => (".", ","),
        ("en", "ZA") => (",", NBSP),
        ("fr", _) => (",", NARROW),
        ("de" | "nl" | "es" | "it" | "pt" | "id" | "tr" | "da" | "el" | "vi" | "ro" | "hr" | "sl" | "sr" | "bs" | "mk" | "ca"
        | "gl" | "eu" | "is" | "az", _) => (",", "."),
        ("ru" | "uk" | "be" | "pl" | "cs" | "sk" | "bg" | "hu" | "fi" | "sv" | "nb" | "no" | "nn" | "lt" | "lv" | "et" | "kk"
        | "hy" | "ka" | "sq", _) => (",", NBSP),
        _ => (".", ","),
    };
    Separators {
        decimal,
        group,
        pairs: region == "IN" || matches!(language, "hi" | "bn" | "mr" | "ta" | "te" | "gu" | "kn" | "ml" | "pa"),
        long_only: matches!((language, region), ("es", "" | "ES") | ("pt", "PT") | ("pl" | "bg" | "lv" | "et", _)),
    }
}

/// The separators of `locale`, an `NSLocale`.
pub fn separators_of(locale: *const c_void) -> Separators {
    let id = obuntu_abi_objc::selector::intern_sel("localeIdentifier");
    let id = obuntu_abi_objc::runtime::objc_msgSend(locale as *mut c_void, id, 0, 0, 0, 0);
    separators(&nsstring_to_string(id).unwrap_or_default())
}

/// A width or precision.
#[derive(Clone, Copy, PartialEq)]
enum Size {
    None,
    Fixed(i32),
    /// The value of the argument with this index.
    Argument(usize),
}

struct Directive {
    flags: String,
    width: Size,
    precision: Size,
    length: Length,
    conversion: char,
    argument: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Length {
    Int,
    Char,
    Short,
    Long,
    LongDouble,
}

enum Piece {
    Text(String),
    Value(Directive),
    /// A number that decides what is said: its argument, and the pieces of each form.
    Plural(usize, crate::plurals::Forms, Vec<(String, Vec<Piece>)>),
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Int,
    Double,
    LongDouble,
}

#[derive(Clone, Copy)]
enum Value {
    Int(u64),
    Double(f64),
}
impl Value {
    fn int(self) -> u64 {
        match self {
            Value::Int(v) => v,
            Value::Double(v) => v.to_bits(),
        }
    }
    fn double(self) -> f64 {
        match self {
            Value::Int(v) => f64::from_bits(v),
            Value::Double(v) => v,
        }
    }
}

struct Parser<'a> {
    text: &'a [u8],
    at: usize,
    next_argument: usize,
    kinds: Vec<Kind>,
    /// Inside the form of a number: the argument that number is.
    own: Option<usize>,
}

impl Parser<'_> {
    fn peek(&self) -> u8 {
        self.text.get(self.at).copied().unwrap_or(0)
    }
    fn eat(&mut self, c: u8) -> bool {
        let found = self.peek() == c;
        self.at += found as usize;
        found
    }
    fn number(&mut self) -> Option<i32> {
        let start = self.at;
        let mut v = 0i32;
        while self.peek().is_ascii_digit() {
            v = v.saturating_mul(10).saturating_add((self.peek() - b'0') as i32);
            self.at += 1;
        }
        (self.at > start).then_some(v)
    }
    /// `n$`: the argument to use.
    fn position(&mut self) -> Option<usize> {
        let start = self.at;
        match self.number() {
            Some(n) if n > 0 && self.eat(b'$') => Some(n as usize - 1),
            _ => {
                self.at = start;
                None
            }
        }
    }
    fn argument(&mut self, position: Option<usize>, kind: Kind) -> usize {
        let position = position.or(self.own);
        let index = position.unwrap_or(self.next_argument);
        if position.is_none() {
            self.next_argument += 1;
        }
        // An argument no directive names is taken to be an integer.
        if self.kinds.len() <= index {
            self.kinds.resize(index + 1, Kind::Int);
        }
        if kind != Kind::Int {
            self.kinds[index] = kind;
        }
        index
    }
    fn size(&mut self) -> Size {
        if self.eat(b'*') {
            let position = self.position();
            return Size::Argument(self.argument(position, Kind::Int));
        }
        self.number().map_or(Size::None, Size::Fixed)
    }

    /// What follows a `%`, or `None` if it is not a directive.
    fn directive(&mut self) -> Option<Directive> {
        let position = self.position();
        let mut flags = String::new();
        while matches!(self.peek(), b'-' | b'+' | b' ' | b'#' | b'0' | b'\'') {
            flags.push(self.peek() as char);
            self.at += 1;
        }
        let width = self.size();
        let precision = match self.eat(b'.') {
            false => Size::None,
            true => match self.size() {
                Size::None => Size::Fixed(0),
                s => s,
            },
        };
        let mut length = Length::Int;
        loop {
            length = match (self.peek(), length) {
                (b'h', Length::Short) => Length::Char,
                (b'h', _) => Length::Short,
                (b'l' | b'q' | b'j' | b'z' | b't', _) => Length::Long,
                (b'L', _) => Length::LongDouble,
                _ => break,
            };
            self.at += 1;
        }
        let mut conversion = self.peek() as char;
        if matches!(conversion, 'D' | 'U' | 'O') {
            length = Length::Long;
            conversion = conversion.to_ascii_lowercase();
        }
        let kind = match conversion {
            '@' | 'd' | 'i' | 'u' | 'x' | 'X' | 'o' | 'c' | 'C' | 's' | 'S' | 'p' | 'n' => Kind::Int,
            'f' | 'F' | 'e' | 'E' | 'g' | 'G' | 'a' | 'A' if length == Length::LongDouble => Kind::LongDouble,
            'f' | 'F' | 'e' | 'E' | 'g' | 'G' | 'a' | 'A' => Kind::Double,
            _ => return None,
        };
        self.at += 1;
        Some(Directive { flags, width, precision, length, conversion, argument: self.argument(position, kind) })
    }
}

impl Parser<'_> {
    /// `n$#@mark@`: a number whose forms are known by the mark.
    fn plural(&mut self) -> Option<Piece> {
        let start = self.at;
        let mut read = || {
            let position = self.position();
            if !(self.eat(b'#') && self.eat(b'@')) {
                return None;
            }
            let rest = &self.text[self.at..];
            let end = rest.iter().position(|&c| c == b'@')?;
            let forms = crate::plurals::forms(std::str::from_utf8(&rest[..end]).ok()?)?;
            self.at += end + 1;
            let own = std::mem::take(&mut self.own);
            let argument = self.argument(position, Kind::Int);
            self.own = own;
            // One form is said, so each counts its arguments from the same place.
            let (from, mut furthest) = (self.next_argument, self.next_argument);
            let mut said = Vec::new();
            for (kind, text) in &forms.by_kind {
                let mut p = Parser { text: text.as_bytes(), at: 0, next_argument: from, kinds: std::mem::take(&mut self.kinds), own: Some(argument) };
                said.push((kind.clone(), p.pieces(text)));
                furthest = furthest.max(p.next_argument);
                self.kinds = p.kinds;
            }
            self.next_argument = furthest;
            Some(Piece::Plural(argument, forms, said))
        };
        let piece = read();
        if piece.is_none() {
            self.at = start;
        }
        piece
    }
    fn pieces(&mut self, format: &str) -> Vec<Piece> {
        let mut pieces = Vec::new();
        let mut text = String::new();
        while let Some(i) = format[self.at..].find('%') {
            text.push_str(&format[self.at..self.at + i]);
            self.at += i + 1;
            if self.eat(b'%') {
                text.push('%');
                continue;
            }
            let start = self.at;
            match self.plural().or_else(|| self.directive().map(Piece::Value)) {
                Some(d) => {
                    pieces.push(Piece::Text(std::mem::take(&mut text)));
                    pieces.push(d);
                }
                // Not a directive: the sign is dropped and the rest is text.
                None => self.at = start,
            }
        }
        text.push_str(&format[self.at..]);
        pieces.push(Piece::Text(text));
        pieces
    }
}

/// `format` with its arguments filled in. Numbers are written as in `locale` if one is given.
pub fn format(format: &str, args: &mut VaArgs, locale: Option<Separators>) -> String {
    let mut p = Parser { text: format.as_bytes(), at: 0, next_argument: 0, kinds: Vec::new(), own: None };
    let (pieces, kinds) = (p.pieces(format), p.kinds);
    let values: Vec<Value> = kinds
        .iter()
        .map(|k| match k {
            Kind::Int => Value::Int(args.int()),
            Kind::Double => Value::Double(args.double()),
            Kind::LongDouble => Value::Double(args.long_double()),
        })
        .collect();
    let mut out = String::new();
    write_pieces(&mut out, &pieces, &values, locale);
    out
}
fn write_pieces(out: &mut String, pieces: &[Piece], values: &[Value], locale: Option<Separators>) {
    for piece in pieces {
        match piece {
            Piece::Text(t) => out.push_str(t),
            Piece::Value(d) => write_value(out, d, values, locale),
            Piece::Plural(argument, forms, said) => {
                let number = match values[*argument] {
                    Value::Int(n) => n as i64 as f64,
                    Value::Double(n) => n,
                };
                let kind = crate::plurals::kind(forms, number);
                if let Some((_, pieces)) = said.iter().find(|s| s.0 == kind) {
                    write_pieces(out, pieces, values, locale);
                }
            }
        }
    }
}

fn write_value(out: &mut String, d: &Directive, values: &[Value], locale: Option<Separators>) {
    let size = |s: Size| match s {
        Size::None => None,
        Size::Fixed(n) => Some(n),
        Size::Argument(i) => Some(values[i].int() as i32),
    };
    let mut left = d.flags.contains('-');
    let mut width = size(d.width).unwrap_or(0);
    if width < 0 {
        left = true;
        width = width.saturating_neg();
    }
    let width = width.max(0) as usize;
    // A negative precision counts as none.
    let precision = size(d.precision).filter(|&p| p >= 0).map(|p| p as usize);
    let value = values[d.argument];
    let v = value.int();
    let text = match d.conversion {
        '@' => cut(object_text(v as *const c_void), precision),
        's' => bytes_text(v as *const u8, precision),
        'S' => utf16_text(v as *const u16, precision),
        'c' => char::from(v as u8).to_string(),
        'C' => String::from_utf16_lossy(&[v as u16]),
        'p' => format!("{v:#x}"),
        // Reports how much has been written so far; nothing is printed.
        'n' => return,
        _ => return write_number(out, d, value, width, left, precision, locale),
    };
    pad(out, &text, width, left);
}

fn pad(out: &mut String, text: &str, width: usize, left: bool) {
    let fill = width.saturating_sub(text.chars().count());
    let _ = if left { write!(out, "{text}{:fill$}", "") } else { write!(out, "{:fill$}{text}", "") };
}

fn cut(text: String, precision: Option<usize>) -> String {
    match precision {
        Some(p) => text.chars().take(p).collect(),
        None => text,
    }
}

/// What an object says it is.
fn object_text(object: *const c_void) -> String {
    use obuntu_abi_objc::{runtime::objc_msgSend, selector::intern_sel};
    if object.is_null() {
        return "(null)".into();
    }
    if let Some(s) = nsstring_to_string(object) {
        return s;
    }
    let text = objc_msgSend(object as *mut c_void, intern_sel("description"), 0, 0, 0, 0);
    nsstring_to_string(text).unwrap_or_else(|| "(null)".into())
}

/// The C string at `p`. With a precision it need not end: no more than that is read.
fn bytes_text(p: *const u8, precision: Option<usize>) -> String {
    if p.is_null() {
        return "(null)".into();
    }
    let bytes = match precision {
        None => unsafe { CStr::from_ptr(p as *const c_char) }.to_bytes(),
        Some(max) => {
            let length = (0..max).find(|&i| unsafe { *p.add(i) } == 0).unwrap_or(max);
            unsafe { std::slice::from_raw_parts(p, length) }
        }
    };
    String::from_utf8_lossy(bytes).into_owned()
}

fn utf16_text(p: *const u16, precision: Option<usize>) -> String {
    if p.is_null() {
        return "(null)".into();
    }
    let units = (0..precision.unwrap_or(usize::MAX)).map(|i| unsafe { *p.add(i) }).take_while(|&u| u != 0);
    char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
}

/// The number as C's `printf` writes it.
fn c_number(d: &Directive, flags: &str, value: Value, width: usize, precision: Option<usize>) -> String {
    let precision = precision.map_or(String::new(), |p| format!(".{p}"));
    let is_int = matches!(d.conversion, 'd' | 'i' | 'u' | 'x' | 'X' | 'o');
    let length = if is_int { "ll" } else { "" };
    let width = if width > 0 { width.to_string() } else { String::new() };
    let format = format!("%{flags}{width}{precision}{length}{}\0", d.conversion);
    let print = |buffer: *mut c_char, size: usize| unsafe {
        let f = format.as_ptr() as *const c_char;
        if is_int { snprintf(buffer, size, f, integer(d, value.int())) } else { snprintf(buffer, size, f, value.double()) }
    };
    let needed = print(std::ptr::null_mut(), 0).max(0) as usize;
    let mut buffer = vec![0u8; needed + 1];
    print(buffer.as_mut_ptr() as *mut c_char, buffer.len());
    buffer.truncate(needed);
    String::from_utf8_lossy(&buffer).into_owned()
}

/// The argument as wide as the directive says it is.
fn integer(d: &Directive, v: u64) -> u64 {
    let signed = matches!(d.conversion, 'd' | 'i');
    match (d.length, signed) {
        (Length::Long | Length::LongDouble, _) => v,
        (Length::Int, true) => v as i32 as u64,
        (Length::Int, false) => v as u32 as u64,
        (Length::Short, true) => v as i16 as u64,
        (Length::Short, false) => v as u16 as u64,
        (Length::Char, true) => v as i8 as u64,
        (Length::Char, false) => v as u8 as u64,
    }
}

fn write_number(
    out: &mut String,
    d: &Directive,
    value: Value,
    width: usize,
    left: bool,
    precision: Option<usize>,
    locale: Option<Separators>,
) {
    let mut flags = d.flags.replace('\'', "");
    let localized = match locale {
        Some(l) if matches!(d.conversion, 'd' | 'i' | 'u' | 'f' | 'F' | 'g' | 'G' | 'e' | 'E') => l,
        _ => {
            if left && !flags.contains('-') {
                flags.push('-');
            }
            out.push_str(&c_number(d, &flags, value, width, precision));
            return;
        }
    };
    let zeros = flags.contains('0') && !left;
    let bare: String = flags.chars().filter(|c| !matches!(c, '0' | '-')).collect();
    let mut text = localize(&c_number(d, &bare, value, 0, precision), localized);
    let missing = width.saturating_sub(text.chars().count());
    if zeros && missing > 0 {
        let digits = text.find(|c: char| c.is_ascii_digit()).unwrap_or(0);
        text.insert_str(digits, &"0".repeat(missing));
    }
    pad(out, &text, width, left);
}

/// A number written by C with the separators of a locale.
fn localize(number: &str, l: Separators) -> String {
    let Some(start) = number.find(|c: char| c.is_ascii_digit()) else {
        return number.to_owned();
    };
    let end = number[start..].find(|c: char| !c.is_ascii_digit()).map_or(number.len(), |i| start + i);
    let digits = &number[start..end];
    let rest = number[end..].replacen('.', l.decimal, 1);
    let mut whole = String::new();
    let grouped = digits.len() > if l.long_only { 4 } else { 3 };
    for (i, c) in digits.chars().enumerate() {
        let after = digits.len() - i;
        if grouped && i > 0 && (after == 3 || after > 3 && (after - 3) % if l.pairs { 2 } else { 3 } == 0) {
            whole.push_str(l.group);
        }
        whole.push(c);
    }
    format!("{}{whole}{rest}", &number[..start])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strings::nsstring_from_str;

    fn f(text: &str, args: &[u64]) -> String {
        format(text, &mut VaArgs::in_slots(args.as_ptr()), None)
    }
    fn d(v: f64) -> u64 {
        v.to_bits()
    }

    #[test]
    fn numbers_keep_flags_width_and_precision() {
        assert_eq!(f("%.2f|%8.3f|%-8.1f|%+d", &[d(3.14159), d(2.5), d(1.25), 7]), "3.14|   2.500|1.2     |+7");
        assert_eq!(f("%05d %-5d| %5ld %x %#X %o", &[42, 42, -7i64 as u64, 255, 255, 8]), "00042 42   |    -7 ff 0XFF 10");
        assert_eq!(f("%g %e %G", &[d(0.0001), d(12345.678), d(1e20)]), "0.0001 1.234568e+04 1E+20");
        assert_eq!(f("%d %u %hhd %hd %lld", &[u64::MAX, u64::MAX, 300, 70000, u64::MAX]), "-1 4294967295 44 4464 -1");
        assert_eq!(f("%*d|%-*d|%.*f", &[5, 1, 4, 2, 1, d(2.55)]), "    1|2   |2.5");
        assert_eq!(f("100%% of %D", &[5_000_000_000]), "100% of 5000000000");
    }

    #[test]
    fn arguments_can_be_named_by_position() {
        crate::init_foundation_classes();
        let (a, b) = (nsstring_from_str("one"), nsstring_from_str("two"));
        assert_eq!(f("%2$@ %1$@ %2$@", &[a as u64, b as u64]), "two one two");
        assert_eq!(f("%2$.1f/%1$d", &[3, d(0.5)]), "0.5/3");
    }

    #[test]
    fn texts_are_cut_and_padded() {
        crate::init_foundation_classes();
        let s = nsstring_from_str("grün") as u64;
        assert_eq!(f("[%6@] [%-6@] [%.2@] [%@]", &[s, s, s, 0]), "[  grün] [grün  ] [gr] [(null)]");
        let c = c"path".as_ptr() as u64;
        let not_terminated = [b'a', b'b', b'c'];
        assert_eq!(f("%s %.2s %.3s %s", &[c, c, not_terminated.as_ptr() as u64, 0]), "path pa abc (null)");
        let wide = [0x48u16, 0x69, 0];
        assert_eq!(f("%S %C%c %p", &[wide.as_ptr() as u64, 0x20ac, b'x' as u64, 0x1f]), "Hi €x 0x1f");
    }

    #[test]
    fn what_is_not_a_directive_stays() {
        assert_eq!(f("50%", &[]), "50");
        assert_eq!(f("%y %d", &[4]), "y 4");
    }

    #[test]
    fn locales_separate_groups_and_decimals() {
        let g = |id: &str, text: &str, args: &[u64]| format(text, &mut VaArgs::in_slots(args.as_ptr()), Some(separators(id)));
        assert_eq!(g("en_GB", "%d %.2f", &[1234567, d(1234.5)]), "1,234,567 1,234.50");
        assert_eq!(g("de_DE", "%.1f", &[d(-9876543.25)]), "-9.876.543,2");
        assert_eq!(g("de-CH", "%ld", &[1000]), "1’000");
        assert_eq!(g("es_ES", "%d %d", &[1234, 12345]), "1234 12.345");
        assert_eq!(g("en_IN", "%d", &[12345678]), "1,23,45,678");
        assert_eq!(g("en", "%08d|%x", &[1234, 4096]), "0001,234|1000");
    }
}
