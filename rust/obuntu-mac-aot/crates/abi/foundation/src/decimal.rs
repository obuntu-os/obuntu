//! `NSDecimalNumber`, `NSDecimalNumberHandler` and `NSDecimal`: numbers with up to 38 digits that
//! are exactly what is written, as money has to be.

use crate::extras::raise;
use crate::props::{define_class, load, properties, store, Kind};
use crate::support::*;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::OnceLock;

/// As apps have it in memory.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NSDecimal {
    exponent: i8,
    /// How many of the parts are used, then whether it is less than nothing, and whether it is
    /// in its shortest form.
    flags: u8,
    reserved: u16,
    parts: [u16; 8],
}
const NEGATIVE: u8 = 0x10;
const COMPACT: u8 = 0x20;

/// A whole number and how many tens it is multiplied with.
#[derive(Clone, Copy, Debug, Default)]
pub struct Decimal {
    negative: bool,
    digits: u128,
    exponent: i32,
    /// It is no number.
    none: bool,
}
/// What went wrong with a sum: as `NSCalculationError`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Trouble {
    None = 0,
    LostPrecision = 1,
    TooSmall = 2,
    TooLarge = 3,
    ByZero = 4,
}
/// `NSRoundingMode`.
const PLAIN: usize = 0;
const DOWN: usize = 1;
const UP: usize = 2;

const MOST_DIGITS: u32 = 38;
const MOST: u128 = 10u128.pow(MOST_DIGITS) - 1;
const NOT_A_NUMBER: Decimal = Decimal { negative: false, digits: 0, exponent: 0, none: true };

/// A product of two: the high half and the low one.
fn product(a: u128, b: u128) -> (u128, u128) {
    const LOW: u128 = u64::MAX as u128;
    let (a1, a0, b1, b0) = (a >> 64, a & LOW, b >> 64, b & LOW);
    let (low, m1, m2, high) = (a0 * b0, a1 * b0, a0 * b1, a1 * b1);
    let middle = (low >> 64) + (m1 & LOW) + (m2 & LOW);
    (high + (m1 >> 64) + (m2 >> 64) + (middle >> 64), low & LOW | middle << 64)
}
/// One of those by ten, and what is left.
fn tenth((high, low): (u128, u128)) -> ((u128, u128), u128) {
    let (mut rest, mut out) = (0u128, [0u64; 4]);
    for (i, part) in [high >> 64, high & u64::MAX as u128, low >> 64, low & u64::MAX as u128].into_iter().enumerate() {
        let n = rest << 64 | part;
        out[i] = (n / 10) as u64;
        rest = n % 10;
    }
    ((((out[0] as u128) << 64) | out[1] as u128, ((out[2] as u128) << 64) | out[3] as u128), rest)
}

impl Decimal {
    fn new(negative: bool, digits: u128, exponent: i32) -> Decimal {
        Decimal { negative: negative && digits != 0, digits, exponent: if digits == 0 { 0 } else { exponent }, none: false }
    }
    /// Without zeros at its end.
    fn compact(mut self) -> Decimal {
        while self.digits != 0 && self.digits % 10 == 0 {
            self.digits /= 10;
            self.exponent += 1;
        }
        self
    }
    /// Makes it fit: 38 digits, and tens from -128 to 127.
    fn fit(self, wide: (u128, u128), lost: bool) -> (Decimal, Trouble) {
        let (mut n, mut e, mut last, mut any) = (wide, self.exponent, 0, lost);
        while n.0 != 0 || n.1 > MOST || e < i8::MIN as i32 && n != (0, 0) {
            any |= last != 0;
            (n, last) = tenth(n);
            e += 1;
        }
        // The nearest one, and of two that are as near the even one.
        if last > 5 || last == 5 && (any || n.1 % 2 == 1) {
            n.1 += 1;
        }
        let mut d = Decimal::new(self.negative, n.1, e);
        while d.exponent > i8::MAX as i32 && d.digits <= MOST / 10 && d.digits != 0 {
            d.digits *= 10;
            d.exponent -= 1;
        }
        match () {
            _ if d.exponent > i8::MAX as i32 => (NOT_A_NUMBER, Trouble::TooLarge),
            _ if d.digits == 0 && wide != (0, 0) => (d, Trouble::TooSmall),
            _ => (d.compact(), if any || last != 0 { Trouble::LostPrecision } else { Trouble::None }),
        }
    }
    pub fn of_raw(r: &NSDecimal) -> Decimal {
        let n = (r.flags & 0xf) as usize;
        if n == 0 && r.flags & NEGATIVE != 0 {
            return NOT_A_NUMBER;
        }
        let digits = r.parts.iter().take(n.min(8)).rev().fold(0u128, |d, p| d << 16 | *p as u128);
        Decimal::new(r.flags & NEGATIVE != 0, digits, r.exponent as i32)
    }
    pub fn raw(self) -> NSDecimal {
        if self.none {
            return NSDecimal { flags: NEGATIVE, ..NSDecimal::default() };
        }
        let d = self.compact().fit((0, self.compact().digits), false).0;
        let parts: [u16; 8] = std::array::from_fn(|i| (d.digits >> (16 * i)) as u16);
        let n = 8 - parts.iter().rev().take_while(|p| **p == 0).count();
        NSDecimal { exponent: d.exponent as i8, flags: n as u8 | if d.negative { NEGATIVE } else { 0 } | COMPACT, reserved: 0, parts }
    }
    /// What is written, up to where it is no number any more.
    pub fn parse(s: &str, point: char) -> Decimal {
        let s = s.trim_start();
        let (negative, s) = s.strip_prefix('-').map_or((false, s.strip_prefix('+').unwrap_or(s)), |r| (true, r));
        let (mut digits, mut exponent, mut seen, mut after, mut lost) = (0u128, 0i32, false, false, false);
        let mut at = s.char_indices();
        let mut rest = "";
        for (i, c) in at.by_ref() {
            match c {
                '0'..='9' => {
                    seen = true;
                    let d = c as u128 - '0' as u128;
                    if digits <= (MOST - d) / 10 {
                        digits = digits * 10 + d;
                        exponent -= after as i32;
                    } else {
                        lost |= d != 0;
                        exponent += !after as i32;
                    }
                }
                _ if c == point && !after => after = true,
                _ => {
                    rest = &s[i..];
                    break;
                }
            }
        }
        if !seen {
            return NOT_A_NUMBER;
        }
        if let Some(e) = rest.strip_prefix(['e', 'E']) {
            let n = e.char_indices().take_while(|(i, c)| c.is_ascii_digit() || *i == 0 && matches!(c, '+' | '-')).count();
            exponent = exponent.saturating_add(e[..n].parse().unwrap_or(0));
        }
        Decimal::new(negative, digits, exponent).fit((0, digits), lost).0
    }
    pub fn of_f64(v: f64) -> Decimal {
        // The shortest that is this number and no other.
        if v.is_finite() { Decimal::parse(&format!("{v:e}"), '.') } else { NOT_A_NUMBER }
    }
    pub fn write(self, point: &str) -> String {
        if self.none {
            return "NaN".into();
        }
        let d = self.compact();
        let (digits, sign) = (d.digits.to_string(), if d.negative { "-" } else { "" });
        if d.exponent >= 0 {
            return format!("{sign}{digits}{}", if d.digits == 0 { String::new() } else { "0".repeat(d.exponent as usize) });
        }
        let after = d.exponent.unsigned_abs() as usize;
        let digits = format!("{digits:0>width$}", width = after + 1);
        let (whole, part) = digits.split_at(digits.len() - after);
        format!("{sign}{whole}{point}{part}")
    }
    pub fn to_f64(self) -> f64 {
        if self.none { f64::NAN } else { format!("{}{}e{}", if self.negative { "-" } else { "" }, self.digits, self.exponent).parse().unwrap_or(f64::NAN) }
    }
    /// The whole part of it, in as many bits as an app wants of it.
    fn to_i128(self) -> i128 {
        let n = self.round(0, if self.negative { UP } else { DOWN });
        let v = 10i128.checked_pow(n.exponent.max(0) as u32).and_then(|t| (n.digits as i128).checked_mul(t)).unwrap_or(i128::MAX);
        if self.negative { -v } else { v }
    }
    fn plus(self, o: Decimal) -> (Decimal, Trouble) {
        if self.none || o.none {
            return (NOT_A_NUMBER, Trouble::None);
        }
        let (mut big, mut small) = if self.exponent >= o.exponent { (self, o) } else { (o, self) };
        if big.digits == 0 {
            return (small.compact(), Trouble::None);
        }
        while big.exponent > small.exponent && big.digits <= MOST / 10 {
            big.digits *= 10;
            big.exponent -= 1;
        }
        // What is still too small for the other loses its last digits.
        let (mut last, mut any) = (0, false);
        while big.exponent > small.exponent && small.digits != 0 {
            any |= last != 0;
            last = small.digits % 10;
            small.digits /= 10;
            small.exponent += 1;
        }
        if last > 5 || last == 5 && (any || small.digits % 2 == 1) {
            small.digits += 1;
        }
        let lost = last != 0 || any;
        let (negative, digits) = match () {
            _ if big.negative == small.negative => (big.negative, big.digits + small.digits),
            _ if big.digits >= small.digits => (big.negative, big.digits - small.digits),
            _ => (small.negative, small.digits - big.digits),
        };
        let (d, t) = Decimal::new(negative, digits, big.exponent).fit((0, digits), false);
        (d, if lost && t == Trouble::None { Trouble::LostPrecision } else { t })
    }
    fn negated(self) -> Decimal {
        Decimal { negative: !self.negative && self.digits != 0, ..self }
    }
    fn times(self, o: Decimal) -> (Decimal, Trouble) {
        if self.none || o.none {
            return (NOT_A_NUMBER, Trouble::None);
        }
        let wide = product(self.digits, o.digits);
        if wide == (0, 0) {
            return (Decimal::default(), Trouble::None);
        }
        Decimal { negative: self.negative != o.negative, digits: 1, exponent: self.exponent + o.exponent, none: false }.fit(wide, false)
    }
    fn over(self, o: Decimal) -> (Decimal, Trouble) {
        match () {
            _ if self.none || o.none => return (NOT_A_NUMBER, Trouble::None),
            _ if o.digits == 0 => return (NOT_A_NUMBER, Trouble::ByZero),
            _ if self.digits == 0 => return (Decimal::default(), Trouble::None),
            _ => {}
        }
        let (a, b) = (self.compact(), o.compact());
        let (mut n, mut rest, mut e) = (a.digits / b.digits, a.digits % b.digits, a.exponent - b.exponent);
        while rest != 0 && n <= MOST / 10 {
            // Ten of what is left may need more bits than there are.
            let (high, low) = product(rest, 10);
            let mut digit = 0;
            let mut left = (high, low);
            while left.0 != 0 || left.1 >= b.digits {
                let (low, under) = left.1.overflowing_sub(b.digits);
                left = (left.0 - under as u128, low);
                digit += 1;
            }
            (n, rest, e) = (n * 10 + digit, left.1, e - 1);
        }
        let up = match rest.cmp(&(b.digits - rest)) {
            _ if rest == 0 => false,
            Ordering::Equal => n % 2 == 1,
            c => c == Ordering::Greater,
        };
        let n = n + up as u128;
        let (d, t) = Decimal::new(a.negative != b.negative, n, e).fit((0, n), false);
        (d, if rest != 0 && t == Trouble::None { Trouble::LostPrecision } else { t })
    }
    fn power(self, n: usize) -> (Decimal, Trouble) {
        let (mut all, mut base, mut n, mut worst) = (Decimal::new(false, 1, 0), self, n, Trouble::None);
        if self.none {
            return (self, worst);
        }
        while n > 0 {
            if n & 1 == 1 {
                let (d, t) = all.times(base);
                all = d;
                worst = if t as u8 > worst as u8 { t } else { worst };
            }
            n >>= 1;
            if n > 0 {
                let (d, t) = base.times(base);
                base = d;
                worst = if t as u8 > worst as u8 { t } else { worst };
            }
            if all.none {
                break;
            }
        }
        (all, worst)
    }
    fn tens(self, power: i32) -> (Decimal, Trouble) {
        if self.none {
            return (self, Trouble::None);
        }
        Decimal { exponent: self.exponent.saturating_add(power), ..self }.fit((0, self.digits), false)
    }
    /// With at most `scale` digits after the point; fewer than none are whole tens.
    pub fn round(self, scale: isize, mode: usize) -> Decimal {
        let d = self.compact();
        let least = -(scale.clamp(-1000, i16::MAX as isize) as i32);
        if d.none || scale == i16::MAX as isize || d.exponent >= least {
            return d;
        }
        let gone = (least - d.exponent) as u32;
        let (n, rest, half) = match 10u128.checked_pow(gone) {
            Some(t) => (d.digits / t, d.digits % t, t / 2),
            None => (0, d.digits, u128::MAX),
        };
        let up = match mode {
            PLAIN => rest >= half,
            DOWN => d.negative && rest != 0,
            UP => !d.negative && rest != 0,
            _ => rest > half || rest == half && n % 2 == 1,
        };
        Decimal::new(d.negative, n + up as u128, least).compact()
    }
}
impl PartialEq for Decimal {
    fn eq(&self, o: &Decimal) -> bool {
        self.partial_cmp(o) == Some(Ordering::Equal)
    }
}
impl PartialOrd for Decimal {
    /// What is no number is less than any.
    fn partial_cmp(&self, o: &Decimal) -> Option<Ordering> {
        if self.none || o.none {
            return Some(o.none.cmp(&self.none));
        }
        if self.negative != o.negative {
            return Some(o.negative.cmp(&self.negative));
        }
        let (a, b) = (self.compact(), o.compact());
        let size = |d: &Decimal| if d.digits == 0 { i32::MIN } else { d.digits.ilog10() as i32 + d.exponent };
        let c = size(&a).cmp(&size(&b)).then_with(|| {
            // As many digits before the point: with as many after it they are whole numbers.
            let least = a.exponent.min(b.exponent);
            let n = |d: &Decimal| d.digits * 10u128.pow((d.exponent - least) as u32);
            n(&a).cmp(&n(&b))
        });
        Some(if a.negative { c.reverse() } else { c })
    }
}

// ---------------------------------------------------------------- NSDecimalNumber

const NAME: &str = "NSDecimalNumber";
const HANDLER: &str = "NSDecimalNumberHandler";

fn object(d: Decimal) -> Id {
    make(class(NAME), d)
}
/// The value of a number of any kind.
pub fn value(o: Id) -> Decimal {
    match () {
        _ if is_a(o, NAME) => with::<Decimal, _>(o, |d| *d),
        _ if o.is_null() => Decimal::default(),
        _ => {
            let words = string(send(o, "stringValue", &[])).unwrap_or_default();
            let d = Decimal::parse(&words, '.');
            if d.none { Decimal::of_f64(asks_real(o, "doubleValue")) } else { d }
        }
    }
}
fn point(locale: Id) -> char {
    let own = if locale.is_null() { None } else { string(send(locale, "objectForKey:", &[text("kCFLocaleDecimalSeparatorKey") as usize])) };
    own.and_then(|p| p.chars().next()).unwrap_or('.')
}
/// The number that an app's rules make of one.
fn ruled(this: Id, sel: Sel, other: Id, by: Id, (d, trouble): (Decimal, Trouble)) -> Id {
    let by = if by.is_null() { default_handler(NIL, sel) } else { by };
    let scale = send(by, "scale", &[]) as usize as i16 as isize;
    let mode = send(by, "roundingMode", &[]) as usize;
    if trouble != Trouble::None {
        let given = send(by, "exceptionDuringOperation:error:leftOperand:rightOperand:", &[sel as usize, trouble as usize, this as usize, other as usize]);
        if !given.is_null() {
            return given;
        }
    }
    object(d.round(scale, mode))
}
macro_rules! sums {
    ($($plain:ident $ruled:ident |$a:ident, $b:ident| $e:expr;)*) => { $(
        extern "C-unwind" fn $ruled(this: Id, sel: Sel, other: Id, by: Id) -> Id {
            let ($a, $b) = (value(this), value(other));
            ruled(this, sel, other, by, $e)
        }
        extern "C-unwind" fn $plain(this: Id, sel: Sel, other: Id) -> Id {
            $ruled(this, sel, other, NIL)
        }
    )* };
}
sums! {
    add add_by |a, b| a.plus(b);
    subtract subtract_by |a, b| a.plus(b.negated());
    multiply multiply_by |a, b| a.times(b);
    divide divide_by |a, b| a.over(b);
}
extern "C-unwind" fn raise_by(this: Id, sel: Sel, n: usize, by: Id) -> Id {
    ruled(this, sel, NIL, by, value(this).power(n))
}
extern "C-unwind" fn raise_to(this: Id, sel: Sel, n: usize) -> Id {
    raise_by(this, sel, n, NIL)
}
extern "C-unwind" fn tens_by(this: Id, sel: Sel, n: i16, by: Id) -> Id {
    ruled(this, sel, NIL, by, value(this).tens(n as i32))
}
extern "C-unwind" fn tens(this: Id, sel: Sel, n: i16) -> Id {
    tens_by(this, sel, n, NIL)
}
extern "C-unwind" fn round_by(this: Id, sel: Sel, by: Id) -> Id {
    ruled(this, sel, NIL, by, (value(this), Trouble::None))
}
extern "C-unwind" fn compare(this: Id, _: Sel, other: Id) -> isize {
    value(this).partial_cmp(&value(other)).map_or(0, |c| c as isize)
}
extern "C-unwind" fn equal(this: Id, _: Sel, other: Id) -> bool {
    this == other || is_a(other, "NSNumber") && value(this) == value(other)
}
extern "C-unwind" fn hash(this: Id, _: Sel) -> usize {
    // As that of the same number of another kind.
    let d = value(this).to_f64();
    send(send_real_number(d), "hash", &[]) as usize
}
fn send_real_number(d: f64) -> Id {
    objc_autorelease(crate::values::nsnumber_double(d))
}
extern "C-unwind" fn words(this: Id, _: Sel) -> Id {
    text(&value(this).write("."))
}
extern "C-unwind" fn words_in(this: Id, _: Sel, locale: Id) -> Id {
    text(&value(this).write(&point(locale).to_string()))
}
extern "C-unwind" fn real(this: Id, _: Sel) -> f64 {
    value(this).to_f64()
}
extern "C-unwind" fn short_real(this: Id, _: Sel) -> f32 {
    value(this).to_f64() as f32
}
extern "C-unwind" fn whole(this: Id, _: Sel) -> i64 {
    value(this).to_i128() as i64
}
extern "C-unwind" fn is_not_zero(this: Id, _: Sel) -> bool {
    let d = value(this);
    d.none || d.digits != 0
}
extern "C-unwind" fn type_code(_: Id, _: Sel) -> *const i8 {
    c"d".as_ptr().cast()
}
extern "C-unwind" fn raw(this: Id, _: Sel) -> NSDecimal {
    value(this).raw()
}
extern "C-unwind" fn same(this: Id, _: Sel, _zone: usize) -> Id {
    objc_retain(this)
}
fn set(this: Id, new: Decimal) -> Id {
    with::<Decimal, _>(this, |d| *d = new);
    this
}
extern "C-unwind" fn init_raw(this: Id, _: Sel, r: NSDecimal) -> Id {
    set(this, Decimal::of_raw(&r))
}
extern "C-unwind" fn init_parts(this: Id, _: Sel, digits: u64, exponent: i16, negative: bool) -> Id {
    set(this, Decimal::new(negative, digits as u128, exponent as i32).fit((0, digits as u128), false).0)
}
extern "C-unwind" fn init_words(this: Id, _: Sel, s: Id) -> Id {
    set(this, Decimal::parse(&string(s).unwrap_or_default(), '.'))
}
extern "C-unwind" fn init_words_in(this: Id, _: Sel, s: Id, locale: Id) -> Id {
    set(this, Decimal::parse(&string(s).unwrap_or_default(), point(locale)))
}
extern "C-unwind" fn init_real(this: Id, _: Sel, v: f64) -> Id {
    set(this, Decimal::of_f64(v))
}
extern "C-unwind" fn init_short_real(this: Id, _: Sel, v: f32) -> Id {
    set(this, Decimal::parse(&format!("{v:e}"), '.'))
}
extern "C-unwind" fn init_whole(this: Id, _: Sel, v: i64) -> Id {
    set(this, Decimal::new(v < 0, v.unsigned_abs() as u128, 0))
}
extern "C-unwind" fn init_natural(this: Id, _: Sel, v: u64) -> Id {
    set(this, Decimal::new(false, v as u128, 0))
}
extern "C-unwind" fn init_int(this: Id, s: Sel, v: i32) -> Id {
    init_whole(this, s, v as i64)
}
extern "C-unwind" fn init_uint(this: Id, s: Sel, v: u32) -> Id {
    init_natural(this, s, v as u64)
}
extern "C-unwind" fn init_bool(this: Id, s: Sel, v: bool) -> Id {
    init_natural(this, s, v as u64)
}
extern "C-unwind" fn new_raw(_: Id, _: Sel, r: NSDecimal) -> Id {
    object(Decimal::of_raw(&r))
}
extern "C-unwind" fn new_parts(_: Id, _: Sel, digits: u64, exponent: i16, negative: bool) -> Id {
    object(Decimal::new(negative, digits as u128, exponent as i32).fit((0, digits as u128), false).0)
}
extern "C-unwind" fn new_words(_: Id, _: Sel, s: Id) -> Id {
    object(Decimal::parse(&string(s).unwrap_or_default(), '.'))
}
extern "C-unwind" fn new_words_in(_: Id, _: Sel, s: Id, locale: Id) -> Id {
    object(Decimal::parse(&string(s).unwrap_or_default(), point(locale)))
}
extern "C-unwind" fn new_real(_: Id, _: Sel, v: f64) -> Id {
    object(Decimal::of_f64(v))
}
extern "C-unwind" fn new_short_real(_: Id, _: Sel, v: f32) -> Id {
    object(Decimal::parse(&format!("{v:e}"), '.'))
}
extern "C-unwind" fn new_whole(_: Id, _: Sel, v: i64) -> Id {
    object(Decimal::new(v < 0, v.unsigned_abs() as u128, 0))
}
extern "C-unwind" fn new_natural(_: Id, _: Sel, v: u64) -> Id {
    object(Decimal::new(false, v as u128, 0))
}
extern "C-unwind" fn new_int(c: Id, s: Sel, v: i32) -> Id {
    new_whole(c, s, v as i64)
}
extern "C-unwind" fn new_uint(c: Id, s: Sel, v: u32) -> Id {
    new_natural(c, s, v as u64)
}
extern "C-unwind" fn new_bool(c: Id, s: Sel, v: bool) -> Id {
    new_natural(c, s, v as u64)
}
extern "C-unwind" fn zero(_: Id, _: Sel) -> Id {
    object(Decimal::default())
}
extern "C-unwind" fn one(_: Id, _: Sel) -> Id {
    object(Decimal::new(false, 1, 0))
}
extern "C-unwind" fn none(_: Id, _: Sel) -> Id {
    object(NOT_A_NUMBER)
}
extern "C-unwind" fn largest(_: Id, _: Sel) -> Id {
    object(Decimal::new(false, MOST, i8::MAX as i32))
}
extern "C-unwind" fn smallest(_: Id, _: Sel) -> Id {
    object(Decimal::new(true, MOST, i8::MAX as i32))
}

// ---------------------------------------------------------------- NSDecimalNumberHandler

const RAISES: [&str; 4] = ["raiseOnExactness", "raiseOnUnderflow", "raiseOnOverflow", "raiseOnDivideByZero"];
fn fill(h: Id, mode: usize, scale: i16, raises: [bool; 4]) -> Id {
    store(h, "roundingMode", Kind::Int, mode as u64);
    store(h, "scale", Kind::Int, scale as i64 as u64);
    RAISES.into_iter().zip(raises).for_each(|(k, r)| store(h, k, Kind::Int, r as u64));
    h
}
extern "C-unwind" fn h_init(this: Id, _: Sel, mode: usize, scale: i16, exact: bool, under: bool, over: bool, zero: bool) -> Id {
    fill(this, mode, scale, [exact, under, over, zero])
}
extern "C-unwind" fn h_new(_: Id, s: Sel, mode: usize, scale: i16, exact: bool, under: bool, over: bool, zero: bool) -> Id {
    h_init(objc_autorelease(send(class(HANDLER), "new", &[])), s, mode, scale, exact, under, over, zero)
}
extern "C-unwind" fn default_handler(_: Id, _: Sel) -> Id {
    static H: OnceLock<usize> = OnceLock::new();
    *H.get_or_init(|| fill(send(class(HANDLER), "new", &[]), PLAIN, i16::MAX, [false, true, true, true]) as usize) as Id
}
extern "C-unwind" fn h_trouble(this: Id, _: Sel, _operation: Sel, trouble: usize, _left: Id, _right: Id) -> Id {
    let (name, why) = match trouble {
        1 => ("NSDecimalNumberExactnessException", "NSDecimalNumber exactness exception"),
        2 => ("NSDecimalNumberUnderflowException", "NSDecimalNumber underflow exception"),
        3 => ("NSDecimalNumberOverflowException", "NSDecimalNumber overflow exception"),
        4 => ("NSDecimalNumberDivideByZeroException", "NSDecimalNumber divide by zero exception"),
        _ => return NIL,
    };
    if load(this, RAISES[trouble - 1]) != 0 {
        raise(name, why);
    }
    match trouble {
        1 => NIL,
        2 => object(Decimal::default()),
        _ => object(NOT_A_NUMBER),
    }
}

// ---------------------------------------------------------------- The functions

/// # Safety
/// Apps give addresses of theirs.
unsafe fn at(p: *const NSDecimal) -> Decimal {
    if p.is_null() { NOT_A_NUMBER } else { Decimal::of_raw(unsafe { &p.read_unaligned() }) }
}
/// The last of 38 digits goes to the nearest, whichever way an app wants it to go.
fn put(to: *mut NSDecimal, (d, t): (Decimal, Trouble)) -> usize {
    if !to.is_null() {
        unsafe { to.write_unaligned(d.raw()) };
    }
    t as usize
}
macro_rules! raw_sums {
    ($($f:ident |$a:ident, $b:ident| $e:expr;)*) => { $(extern "C" fn $f(to: *mut NSDecimal, a: *const NSDecimal, b: *const NSDecimal, _mode: usize) -> usize {
        let ($a, $b) = unsafe { (at(a), at(b)) };
        put(to, $e)
    })* };
}
raw_sums! {
    raw_add |a, b| a.plus(b);
    raw_subtract |a, b| a.plus(b.negated());
    raw_multiply |a, b| a.times(b);
    raw_divide |a, b| a.over(b);
}
extern "C" fn raw_power(to: *mut NSDecimal, a: *const NSDecimal, n: usize, _mode: usize) -> usize {
    put(to, unsafe { at(a) }.power(n))
}
extern "C" fn raw_tens(to: *mut NSDecimal, a: *const NSDecimal, n: i16, _mode: usize) -> usize {
    put(to, unsafe { at(a) }.tens(n as i32))
}
extern "C" fn raw_round(to: *mut NSDecimal, a: *const NSDecimal, scale: isize, mode: usize) {
    put(to, (unsafe { at(a) }.round(scale, mode), Trouble::None));
}
extern "C" fn raw_compare(a: *const NSDecimal, b: *const NSDecimal) -> isize {
    unsafe { at(a).partial_cmp(&at(b)) }.map_or(0, |c| c as isize)
}
extern "C" fn raw_copy(to: *mut NSDecimal, from: *const NSDecimal) {
    if !to.is_null() && !from.is_null() {
        unsafe { to.write_unaligned(from.read_unaligned()) };
    }
}
extern "C" fn raw_compact(d: *mut NSDecimal) {
    put(d, (unsafe { at(d) }, Trouble::None));
}
extern "C" fn raw_words(d: *const NSDecimal, locale: Id) -> Id {
    text(&unsafe { at(d) }.write(&point(locale).to_string()))
}
extern "C" fn raw_is_none(d: *const NSDecimal) -> bool {
    unsafe { at(d) }.none
}

pub fn register() {
    define::<Decimal>(NAME, "NSNumber");
    let c = class(NAME);
    let all: &[(&str, P)] = &[
        ("decimalNumberByAdding:", add as P), ("decimalNumberByAdding:withBehavior:", add_by as P), ("decimalNumberBySubtracting:", subtract as P), ("decimalNumberBySubtracting:withBehavior:", subtract_by as P),
        ("decimalNumberByMultiplyingBy:", multiply as P), ("decimalNumberByMultiplyingBy:withBehavior:", multiply_by as P), ("decimalNumberByDividingBy:", divide as P), ("decimalNumberByDividingBy:withBehavior:", divide_by as P),
        ("decimalNumberByRaisingToPower:", raise_to as P), ("decimalNumberByRaisingToPower:withBehavior:", raise_by as P), ("decimalNumberByMultiplyingByPowerOf10:", tens as P), ("decimalNumberByMultiplyingByPowerOf10:withBehavior:", tens_by as P),
        ("decimalNumberByRoundingAccordingToBehavior:", round_by as P), ("compare:", compare as P), ("isEqual:", equal as P), ("isEqualToNumber:", equal as P), ("hash", hash as P), ("stringValue", words as P), ("description", words as P),
        ("descriptionWithLocale:", words_in as P), ("doubleValue", real as P), ("floatValue", short_real as P), ("boolValue", is_not_zero as P), ("objCType", type_code as P), ("decimalValue", raw as P), ("copyWithZone:", same as P), ("copy", same_copy as P),
        ("integerValue", whole as P), ("longLongValue", whole as P), ("longValue", whole as P), ("intValue", whole as P), ("shortValue", whole as P), ("charValue", whole as P),
        ("unsignedIntegerValue", whole as P), ("unsignedLongLongValue", whole as P), ("unsignedLongValue", whole as P), ("unsignedIntValue", whole as P), ("unsignedShortValue", whole as P), ("unsignedCharValue", whole as P),
        ("initWithDecimal:", init_raw as P), ("initWithMantissa:exponent:isNegative:", init_parts as P), ("initWithString:", init_words as P), ("initWithString:locale:", init_words_in as P), ("initWithDouble:", init_real as P), ("initWithFloat:", init_short_real as P),
        ("initWithInteger:", init_whole as P), ("initWithLongLong:", init_whole as P), ("initWithLong:", init_whole as P), ("initWithInt:", init_int as P), ("initWithUnsignedInteger:", init_natural as P), ("initWithUnsignedLongLong:", init_natural as P),
        ("initWithUnsignedLong:", init_natural as P), ("initWithUnsignedInt:", init_uint as P), ("initWithBool:", init_bool as P),
    ];
    all.iter().for_each(|&(s, f)| crate::payload::override_method(c as *mut _, s, f));
    class_methods(c, &[
        ("decimalNumberWithDecimal:", new_raw as P), ("decimalNumberWithMantissa:exponent:isNegative:", new_parts as P), ("decimalNumberWithString:", new_words as P), ("decimalNumberWithString:locale:", new_words_in as P),
        ("zero", zero as P), ("one", one as P), ("notANumber", none as P), ("maximumDecimalNumber", largest as P), ("minimumDecimalNumber", smallest as P), ("defaultBehavior", default_handler as P),
        ("numberWithDouble:", new_real as P), ("numberWithFloat:", new_short_real as P), ("numberWithInteger:", new_whole as P), ("numberWithLongLong:", new_whole as P), ("numberWithLong:", new_whole as P), ("numberWithInt:", new_int as P),
        ("numberWithUnsignedInteger:", new_natural as P), ("numberWithUnsignedLongLong:", new_natural as P), ("numberWithUnsignedLong:", new_natural as P), ("numberWithUnsignedInt:", new_uint as P), ("numberWithBool:", new_bool as P),
    ]);
    methods(class("NSNumber"), &[("decimalValue", raw as P)]);
    let h = define_class(HANDLER, class("NSObject") as *const _);
    properties(h, Kind::Int, &["roundingMode", "scale"]);
    class_methods(h as Id, &[("defaultDecimalNumberHandler", default_handler as P), ("decimalNumberHandlerWithRoundingMode:scale:raiseOnExactness:raiseOnOverflow:raiseOnUnderflow:raiseOnDivideByZero:", h_new_ordered as P)]);
    methods(h as Id, &[("initWithRoundingMode:scale:raiseOnExactness:raiseOnOverflow:raiseOnUnderflow:raiseOnDivideByZero:", h_init_ordered as P), ("exceptionDuringOperation:error:leftOperand:rightOperand:", h_trouble as P)]);
}
extern "C-unwind" fn same_copy(this: Id, _: Sel) -> Id {
    objc_retain(this)
}
/// Too much comes before too little in the message.
extern "C-unwind" fn h_init_ordered(this: Id, s: Sel, mode: usize, scale: i16, exact: bool, over: bool, under: bool, zero: bool) -> Id {
    h_init(this, s, mode, scale, exact, under, over, zero)
}
extern "C-unwind" fn h_new_ordered(c: Id, s: Sel, mode: usize, scale: i16, exact: bool, over: bool, under: bool, zero: bool) -> Id {
    h_new(c, s, mode, scale, exact, under, over, zero)
}
pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let all: [(&'static str, P); 14] = [
        ("_NSDecimalAdd", raw_add as P), ("_NSDecimalSubtract", raw_subtract as P), ("_NSDecimalMultiply", raw_multiply as P), ("_NSDecimalDivide", raw_divide as P), ("_NSDecimalPower", raw_power as P),
        ("_NSDecimalMultiplyByPowerOf10", raw_tens as P), ("_NSDecimalRound", raw_round as P), ("_NSDecimalCompare", raw_compare as P), ("_NSDecimalCopy", raw_copy as P), ("_NSDecimalCompact", raw_compact as P),
        ("_NSDecimalString", raw_words as P), ("_NSDecimalIsNotANumber", raw_is_none as P), ("_NSStringFromDecimal", raw_words as P), ("_NSDecimalNormalize", raw_normalize as P),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}
/// Two with as many tens each; what they are is the same.
extern "C" fn raw_normalize(a: *mut NSDecimal, b: *mut NSDecimal, _mode: usize) -> usize {
    if a.is_null() || b.is_null() {
        return 0;
    }
    let (mut x, mut y) = unsafe { (at(a), at(b)) };
    let mut lost = false;
    {
        let (big, small) = if x.exponent >= y.exponent { (&mut x, &mut y) } else { (&mut y, &mut x) };
        while big.exponent > small.exponent && big.digits <= MOST / 10 {
            big.digits *= 10;
            big.exponent -= 1;
        }
        if big.exponent > small.exponent {
            *small = small.round(-big.exponent as isize, PLAIN);
            small.digits *= 10u128.pow((small.exponent - big.exponent).max(0) as u32);
            small.exponent = big.exponent;
            lost = true;
        }
    }
    for (to, d) in [(a, x), (b, y)] {
        let parts: [u16; 8] = std::array::from_fn(|i| (d.digits >> (16 * i)) as u16);
        let n = 8 - parts.iter().rev().take_while(|p| **p == 0).count();
        unsafe { to.write_unaligned(NSDecimal { exponent: d.exponent as i8, flags: n as u8 | if d.negative { NEGATIVE } else { 0 }, reserved: 0, parts }) };
    }
    lost as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Decimal {
        Decimal::parse(s, '.')
    }
    #[test]
    fn sums_are_exact() {
        let w = |r: (Decimal, Trouble)| (r.0.write("."), r.1);
        assert_eq!(w(d("0.1").plus(d("0.2"))), ("0.3".into(), Trouble::None));
        assert_eq!(w(d("1e20").plus(d("-0.01"))), ("99999999999999999999.99".into(), Trouble::None));
        assert_eq!(w(d("19.99").times(d("-3"))), ("-59.97".into(), Trouble::None));
        assert_eq!(w(d("1").over(d("3"))), (format!("0.{}", "3".repeat(38)), Trouble::LostPrecision));
        assert_eq!(w(d("2").over(d("3"))).0, format!("0.{}7", "6".repeat(37)));
        assert_eq!(w(d("1").over(d("8"))), ("0.125".into(), Trouble::None));
        assert_eq!(d("1").over(d("0")).1, Trouble::ByZero);
        assert_eq!(w(d(&"9".repeat(38)).times(d("9".repeat(38).as_str()))).0, format!("{}8{}", "9".repeat(37), "0".repeat(38)));
        assert_eq!(w(d("1.1").power(3)), ("1.331".into(), Trouble::None));
        assert_eq!((d("1e127").times(d("1e100")).1, d("1e-128").times(d("1e-100")).1), (Trouble::TooLarge, Trouble::TooSmall));
        assert_eq!(w(d(&"9".repeat(38)).plus(d("0.4"))), ("9".repeat(38), Trouble::LostPrecision));
        for (s, scale, all) in [("2.345", 2, ["2.35", "2.34", "2.35", "2.34"]), ("-2.345", 2, ["-2.35", "-2.35", "-2.34", "-2.34"]), ("250", -2, ["300", "200", "300", "200"])] {
            assert_eq!([0, 1, 2, 3].map(|m| d(s).round(scale, m).write(".")), all, "{s}");
        }
        assert!(d("1.10") == d("1.1") && d("-2") < d("1") && d("100") > d("99.999") && d("-100") < d("-99.9") && NOT_A_NUMBER < d("-1") && d("0") == d("-0"));
        assert_eq!((d("12x").write("."), d("x").none, Decimal::parse("1,5", ',').to_f64(), Decimal::of_f64(0.1).write("."), d("-7.9").to_i128()), ("12".into(), true, 1.5, "0.1".into(), -7));
        for s in ["0", "-123.456", "1e127", "1e-128", &"9".repeat(38)] {
            assert_eq!(Decimal::of_raw(&d(s).raw()), d(s), "{s}");
        }
        assert!(Decimal::of_raw(&NOT_A_NUMBER.raw()).none);
    }
    #[test]
    fn a_number_is_one_among_others() {
        crate::init_foundation_classes();
        pooled(|| {
            let n = |s: &str| send(class(NAME), "decimalNumberWithString:", &[text(s) as usize]);
            let price = send(n("19.99"), "decimalNumberByMultiplyingBy:", &[n("1.2") as usize]);
            assert_eq!(string(send(price, "stringValue", &[])).as_deref(), Some("23.988"));
            let h = fill(objc_autorelease(send(class(HANDLER), "new", &[])), PLAIN, 2, [false; 4]);
            assert_eq!(string(send(send(price, "decimalNumberByRoundingAccordingToBehavior:", &[h as usize]), "description", &[])).as_deref(), Some("23.99"));
            assert_eq!(string(send(send(n("1"), "decimalNumberByDividingBy:withBehavior:", &[n("0") as usize, h as usize]), "stringValue", &[])).as_deref(), Some("NaN"));
            let two = send(class("NSNumber"), "numberWithInteger:", &[2]);
            assert!(asks(n("2.0"), "isEqual:", &[two as usize]) && send(n("2"), "hash", &[]) == send(two, "hash", &[]));
            assert_eq!((send(n("3"), "compare:", &[two as usize]) as isize, send(n("-7.9"), "integerValue", &[]) as isize, asks_real(n("0.5"), "doubleValue")), (1, -7, 0.5));
            let all = array(vec![n("1.5"), n("2.5")]);
            assert_eq!(asks_real(send(all, "valueForKeyPath:", &[text("@sum.self") as usize]), "doubleValue"), 4.0);
        });
    }
}
