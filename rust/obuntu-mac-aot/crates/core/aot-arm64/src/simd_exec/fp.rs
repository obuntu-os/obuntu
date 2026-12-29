//! Arithmetic on 16, 32 and 64-bit floating point numbers, held as bits. Results follow Arm's
//! rules where they differ from Intel's: which NaN comes out, the sign of zero for minimum and
//! maximum, and what does not fit in an integer.

use super::mask;

pub(crate) const DEFAULT_NAN: u64 = 1 << 25; // FPCR.DN

fn fraction(e: u32) -> u32 {
    match e { 16 => 10, 32 => 23, _ => 52 }
}
fn exponents(e: u32) -> u64 {
    match e { 16 => 0x1f, 32 => 0xff, _ => 0x7ff }
}
pub(crate) fn sign(e: u32) -> u64 {
    1 << (e - 1)
}
pub(crate) fn inf(e: u32) -> u64 {
    exponents(e) << fraction(e)
}
pub(crate) fn nan(e: u32) -> u64 {
    inf(e) | quiet(e)
}
fn quiet(e: u32) -> u64 {
    1 << (fraction(e) - 1)
}
pub(crate) fn is_nan(e: u32, a: u64) -> bool {
    a & !sign(e) & mask(e) > inf(e)
}
fn is_signaling(e: u32, a: u64) -> bool {
    is_nan(e, a) && a & quiet(e) == 0
}
fn is_zero(e: u32, a: u64) -> bool {
    a & !sign(e) & mask(e) == 0
}
fn is_inf(e: u32, a: u64) -> bool {
    a & !sign(e) & mask(e) == inf(e)
}
pub(crate) fn neg(e: u32, a: u64) -> u64 {
    a ^ sign(e)
}
pub(crate) fn abs(e: u32, a: u64) -> u64 {
    a & !sign(e)
}

/// The NaN an operation gives for these operands: the first signaling one, or the first one.
fn from_nan(e: u32, fpcr: u64, of: &[u64]) -> Option<u64> {
    let found = of.iter().find(|&&a| is_signaling(e, a)).or_else(|| of.iter().find(|&&a| is_nan(e, a)))?;
    Some(if fpcr & DEFAULT_NAN != 0 { nan(e) } else { found | quiet(e) })
}

/// The exact value.
pub(crate) fn to_f64(e: u32, a: u64) -> f64 {
    match e {
        32 => f32::from_bits(a as u32) as f64,
        64 => f64::from_bits(a),
        _ => {
            let (exp, frac) = (a >> 10 & 0x1f, a & 0x3ff);
            let size = match exp {
                0 => frac as f64 * f64::from_bits((1023 - 24) << 52),
                31 if frac == 0 => f64::INFINITY,
                31 => f64::NAN,
                _ => f64::from_bits((exp + 1023 - 15) << 52 | frac << 42),
            };
            if a & 0x8000 != 0 { -size } else { size }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Round {
    Even,
    Up,
    Down,
    Zero,
    Away,
    /// To the neighbour with an odd last digit, so that rounding once more stays right.
    Odd,
}

impl Round {
    pub(crate) fn current(fpcr: u64) -> Round {
        [Round::Even, Round::Up, Round::Down, Round::Zero][(fpcr >> 22 & 3) as usize]
    }
}

/// A 64-bit number (not NaN) as a smaller one.
fn narrow(e: u32, x: f64, round: Round) -> u64 {
    let negative = x.is_sign_negative();
    let top = if negative { sign(e) } else { 0 };
    let x = x.abs();
    if x == 0.0 {
        return top;
    }
    if x.is_infinite() {
        return top | inf(e);
    }
    let f = fraction(e);
    let bias = (exponents(e) >> 1) as i32;
    let raw = x.to_bits();
    let mut exp = (raw >> 52) as i32 - 1023;
    let mut frac = raw & mask(52) | 1 << 52;
    if raw >> 52 == 0 {
        // A denormal is far below anything the smaller formats hold.
        exp = -1023;
        frac = 1;
    }
    let least = 1 - bias;
    let drop = (52 - f) + (least - exp).clamp(0, 60) as u32;
    let (kept, rest) = if drop >= 64 { (0, 1) } else { (frac >> drop, frac & mask(drop)) };
    let half = if drop >= 64 { 2 } else { 1u64 << (drop - 1) };
    let up = match round {
        Round::Even => rest > half || rest == half && kept & 1 != 0,
        Round::Up => !negative && rest != 0,
        Round::Down => negative && rest != 0,
        Round::Zero => false,
        Round::Away => rest >= half,
        Round::Odd => rest != 0 && kept & 1 == 0,
    };
    let kept = kept + up as u64;
    // Adding the exponent lets a carry out of the fraction move into it.
    let exp = exp.max(least) + bias - 1;
    let out = ((exp as u64) << f) + kept;
    if out >= inf(e) {
        let stays_finite = match round {
            Round::Zero | Round::Odd => true,
            Round::Up => negative,
            Round::Down => !negative,
            _ => false,
        };
        return top | if stays_finite { inf(e) - 1 } else { inf(e) };
    }
    top | out
}

/// Change the size of a number.
pub(crate) fn resize(from: u32, to: u32, a: u64, fpcr: u64, round: Round) -> u64 {
    if is_nan(from, a) {
        if fpcr & DEFAULT_NAN != 0 {
            return nan(to);
        }
        let top = if a & sign(from) != 0 { sign(to) } else { 0 };
        let frac = a & mask(fraction(from));
        let (f, t) = (fraction(from), fraction(to));
        let frac = if t >= f { frac << (t - f) } else { frac >> (f - t) };
        return top | inf(to) | quiet(to) | frac;
    }
    let x = to_f64(from, a);
    if to == 64 { x.to_bits() } else { narrow(to, x, round) }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Op {
    Add,
    Sub,
    Mul,
    /// Multiply, with 2 for zero times infinity.
    Mulx,
    Div,
    Max,
    Min,
    /// Maximum and minimum that prefer a number over a NaN.
    MaxNum,
    MinNum,
    /// Distance.
    Abd,
    RecipStep,
    RootStep,
}

pub(crate) fn two(op: Op, e: u32, fpcr: u64, a: u64, b: u64) -> u64 {
    let a = if matches!(op, Op::RecipStep | Op::RootStep) { neg(e, a) } else { a };
    let (mut a, mut b) = (a, b);
    if matches!(op, Op::MaxNum | Op::MinNum) && !is_signaling(e, a) && !is_signaling(e, b) {
        match (is_nan(e, a), is_nan(e, b)) {
            (true, false) => a = b,
            (false, true) => b = a,
            _ => {}
        }
    }
    if let Some(n) = from_nan(e, fpcr, &[a, b]) {
        return if op == Op::Abd { abs(e, n) } else { n };
    }
    let negative = (a ^ b) & sign(e);
    if is_zero(e, a) && is_inf(e, b) || is_inf(e, a) && is_zero(e, b) {
        match op {
            Op::Mulx => return negative | resize(64, e, 2f64.to_bits(), 0, Round::Even),
            Op::RecipStep => return resize(64, e, 2f64.to_bits(), 0, Round::Even),
            Op::RootStep => return resize(64, e, 1.5f64.to_bits(), 0, Round::Even),
            _ => {}
        }
    }
    let (least, most) = match op {
        Op::Min | Op::MinNum => (true, false),
        Op::Max | Op::MaxNum => (false, true),
        _ => (false, false),
    };
    if least || most {
        if is_zero(e, a) && is_zero(e, b) {
            return if least { a | b } else { a & b };
        }
        let first = if least { to_f64(e, a) <= to_f64(e, b) } else { to_f64(e, a) >= to_f64(e, b) };
        return if first { a } else { b };
    }
    macro_rules! calc {
        ($t:ty, $x:expr, $y:expr) => {{
            let (x, y): ($t, $t) = ($x, $y);
            match op {
                Op::Add => x + y,
                Op::Sub | Op::Abd => x - y,
                Op::Mul | Op::Mulx => x * y,
                Op::Div => x / y,
                Op::RecipStep => x.mul_add(y, 2.0),
                _ => x.mul_add(y, 3.0) / 2.0,
            }
        }};
    }
    let out = match e {
        32 => calc!(f32, f32::from_bits(a as u32), f32::from_bits(b as u32)).to_bits() as u64,
        64 => calc!(f64, f64::from_bits(a), f64::from_bits(b)).to_bits(),
        // Twice as many digits and two more: rounding a second time changes nothing.
        _ => {
            let x = calc!(f64, to_f64(16, a), to_f64(16, b));
            if x.is_nan() { nan(16) } else { narrow(16, x, Round::current(fpcr)) }
        }
    };
    // A NaN out of numbers is always the same one.
    let out = if is_nan(e, out) { nan(e) } else { out };
    if op == Op::Abd { abs(e, out) } else { out }
}

/// `to + a * b`, rounded once.
pub(crate) fn mul_add(e: u32, fpcr: u64, to: u64, a: u64, b: u64) -> u64 {
    let undefined = is_zero(e, a) && is_inf(e, b) || is_inf(e, a) && is_zero(e, b);
    if undefined && is_nan(e, to) && !is_signaling(e, to) {
        return nan(e);
    }
    if let Some(n) = from_nan(e, fpcr, &[to, a, b]) {
        return n;
    }
    let out = match e {
        32 => f32::from_bits(a as u32).mul_add(f32::from_bits(b as u32), f32::from_bits(to as u32)).to_bits() as u64,
        64 => f64::from_bits(a).mul_add(f64::from_bits(b), f64::from_bits(to)).to_bits(),
        _ => {
            let (product, to) = (to_f64(16, a) * to_f64(16, b), to_f64(16, to));
            let mut sum = product + to;
            // What the sum lost decides its last digit, so that the second rounding is right.
            let back = sum - product;
            let lost = (product - (sum - back)) + (to - back);
            if sum.is_finite() && lost != 0.0 && sum.to_bits() & 1 == 0 {
                let away = (lost > 0.0) == (sum > 0.0);
                sum = f64::from_bits(if away { sum.to_bits() + 1 } else { sum.to_bits() - 1 });
            }
            if sum.is_nan() { nan(16) } else { narrow(16, sum, Round::current(fpcr)) }
        }
    };
    if is_nan(e, out) { nan(e) } else { out }
}

pub(crate) fn sqrt(e: u32, fpcr: u64, a: u64) -> u64 {
    if let Some(n) = from_nan(e, fpcr, &[a]) {
        return n;
    }
    if is_zero(e, a) {
        return a;
    }
    if a & sign(e) != 0 {
        return nan(e);
    }
    match e {
        32 => f32::from_bits(a as u32).sqrt().to_bits() as u64,
        64 => f64::from_bits(a).sqrt().to_bits(),
        _ => narrow(16, to_f64(16, a).sqrt(), Round::current(fpcr)),
    }
}

fn whole(x: f64, round: Round) -> f64 {
    match round {
        Round::Even | Round::Odd => x.round_ties_even(),
        Round::Up => x.ceil(),
        Round::Down => x.floor(),
        Round::Zero => x.trunc(),
        Round::Away => x.round(),
    }
}

/// To a whole number, still as floating point. With `fits`, one that does not fit in that many
/// bits becomes the smallest such integer.
pub(crate) fn round(e: u32, fpcr: u64, a: u64, how: Round, fits: Option<u32>) -> u64 {
    let least = |n: u32| -((1u64 << (n - 1)) as f64);
    if let Some(n) = fits {
        if is_nan(e, a) || is_inf(e, a) {
            return resize(64, e, least(n).to_bits(), 0, Round::Even);
        }
    }
    if let Some(n) = from_nan(e, fpcr, &[a]) {
        return n;
    }
    let mut x = whole(to_f64(e, a), how);
    if let Some(n) = fits {
        if x < least(n) || x >= -least(n) {
            x = least(n);
        }
    }
    resize(64, e, x.to_bits(), 0, Round::Even)
}

/// To an integer of `size` bits, of which `below` are behind the point. The nearest that fits.
pub(crate) fn to_int(e: u32, a: u64, how: Round, unsigned: bool, size: u32, below: u32) -> u64 {
    if is_nan(e, a) {
        return 0;
    }
    let x = whole(to_f64(e, a) * 2f64.powi(below as i32), how);
    // `as` stops at the ends of the integer.
    let out = match (size, unsigned) {
        (64, true) => x as u64,
        (64, false) => x as i64 as u64,
        (_, true) => x.min(mask(size) as f64) as u64,
        (_, false) => x.clamp(-((1u64 << (size - 1)) as f64), mask(size - 1) as f64) as i64 as u64,
    };
    out & mask(size)
}

/// From an integer with `below` bits behind the point.
pub(crate) fn from_int(e: u32, fpcr: u64, value: i128, below: u32) -> u64 {
    let scale = 2f64.powi(-(below as i32));
    match e {
        64 if value < 0 => (value as i64 as f64 * scale).to_bits(),
        64 => (value as u64 as f64 * scale).to_bits(),
        32 if value < 0 => (value as i64 as f32 * scale as f32).to_bits() as u64,
        32 => (value as u64 as f32 * scale as f32).to_bits() as u64,
        _ => {
            // Fold the digits a 64-bit number has no room for into the last one it has.
            let size = value.unsigned_abs();
            let size = if size >> 53 != 0 { size >> 12 << 12 | ((size & 0xfff != 0) as u128) << 12 } else { size };
            let x = size as f64 * scale;
            narrow(16, if value < 0 { -x } else { x }, Round::current(fpcr))
        }
    }
}

/// Equal, greater or equal, greater. A NaN is none of them.
pub(crate) fn compare(e: u32, a: u64, b: u64) -> Option<std::cmp::Ordering> {
    to_f64(e, a).partial_cmp(&to_f64(e, b))
}

/// The flags after comparing two numbers.
pub(crate) fn flags(e: u32, a: u64, b: u64) -> u64 {
    use std::cmp::Ordering::*;
    (match compare(e, a, b) {
        None => 3u64,
        Some(Less) => 8,
        Some(Equal) => 6,
        Some(Greater) => 2,
    }) << 28
}

/// The first 8 digits of 1 / a, for a 9-bit `a` that stands for 0.5 to 1.
fn reciprocal_table(a: u64) -> u64 {
    ((1 << 19) / (a * 2 + 1) + 1) / 2
}

fn root_table(a: u64) -> u64 {
    let a = if a < 256 { a * 2 + 1 } else { ((a >> 1 << 1) + 1) * 2 };
    let mut b = 512;
    while a * (b + 1) * (b + 1) < 1 << 28 {
        b += 1;
    }
    (b + 1) / 2
}

fn parts(e: u32, a: u64) -> (i64, u64) {
    let f = fraction(e);
    ((a >> f & exponents(e)) as i64, (a & mask(f)) << (52 - f))
}

pub(crate) fn reciprocal(e: u32, fpcr: u64, a: u64) -> u64 {
    if let Some(n) = from_nan(e, fpcr, &[a]) {
        return n;
    }
    let top = a & sign(e);
    if is_inf(e, a) {
        return top;
    }
    let f = fraction(e);
    if a & !sign(e) & mask(e) < 1 << (f - 2) {
        return top | inf(e); // zero, or too small for its reciprocal to fit
    }
    let (mut exp, mut frac) = parts(e, a);
    if exp == 0 {
        if frac >> 51 == 0 {
            exp = -1;
            frac = frac << 2 & mask(52);
        } else {
            frac = frac << 1 & mask(52);
        }
    }
    let estimate = reciprocal_table(256 | frac >> 44);
    let mut frac = (estimate & 0xff) << 44;
    let mut exp = 2 * (exponents(e) as i64 / 2) - 1 - exp;
    if exp == 0 {
        frac = 1 << 51 | frac >> 1;
    } else if exp == -1 {
        frac = 1 << 50 | frac >> 2;
        exp = 0;
    }
    top | (exp as u64) << f | frac >> (52 - f)
}

pub(crate) fn root_reciprocal(e: u32, fpcr: u64, a: u64) -> u64 {
    if let Some(n) = from_nan(e, fpcr, &[a]) {
        return n;
    }
    if is_zero(e, a) {
        return a | inf(e);
    }
    if a & sign(e) != 0 {
        return nan(e);
    }
    if is_inf(e, a) {
        return 0;
    }
    let (mut exp, mut frac) = parts(e, a);
    if exp == 0 {
        while frac >> 51 == 0 {
            frac <<= 1;
            exp -= 1;
        }
        frac = frac << 1 & mask(52);
    }
    let scaled = if exp & 1 == 0 { 256 | frac >> 44 } else { 128 | frac >> 45 };
    let bias = exponents(e) as i64 / 2;
    let exp = (3 * bias - 1 - exp) / 2;
    let f = fraction(e);
    (exp as u64) << f | ((root_table(scaled) & 0xff) << 44) >> (52 - f)
}

/// 1 / 2^exponent, for scaling.
pub(crate) fn reciprocal_exponent(e: u32, fpcr: u64, a: u64) -> u64 {
    if let Some(n) = from_nan(e, fpcr, &[a]) {
        return n;
    }
    let exp = a >> fraction(e) & exponents(e);
    let out = if exp == 0 { exponents(e) - 1 } else { !exp & exponents(e) };
    a & sign(e) | out << fraction(e)
}

/// The estimates for 32-bit fixed point numbers.
pub(crate) fn reciprocal_fixed(a: u64) -> u64 {
    if a >> 31 == 0 { mask(32) } else { reciprocal_table(a >> 23) << 23 }
}
pub(crate) fn root_reciprocal_fixed(a: u64) -> u64 {
    if a >> 30 == 0 { mask(32) } else { root_table(a >> 23) << 23 }
}

/// The 8-bit constant of an `fmov`.
pub(crate) fn constant(e: u32, imm: u64) -> u64 {
    let f = fraction(e);
    let exp = if imm >> 6 & 1 == 0 { exponents(e) / 2 + 1 } else { exponents(e) / 2 - 3 } + (imm >> 4 & 3);
    imm >> 7 << (e - 1) | exp << f | (imm & 0xf) << (f - 4)
}
