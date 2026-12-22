//! Arm floating-point semantics for half, single and double precision values held
//! as raw bits: NaN propagation and default NaN (FPCR.DN), FPCR rounding modes,
//! saturating float->integer conversion, reciprocal / square-root estimates
//! (the architected 8-bit tables), FMAX/FMIN/FMAXNM/FMINNM signed-zero rules.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rm {
    N, // to nearest, ties to even
    P, // towards +inf
    M, // towards -inf
    Z, // towards zero
    A, // to nearest, ties away
}

pub fn fpcr_rm(fpcr: u64) -> Rm {
    match (fpcr >> 22) & 3 {
        0 => Rm::N,
        1 => Rm::P,
        2 => Rm::M,
        _ => Rm::Z,
    }
}
#[inline]
fn dn(fpcr: u64) -> bool {
    fpcr >> 25 & 1 != 0
}

pub fn default_nan(sz: u32) -> u64 {
    match sz {
        16 => 0x7e00,
        32 => 0x7fc0_0000,
        _ => 0x7ff8_0000_0000_0000,
    }
}
fn exp_mask(sz: u32) -> u64 {
    match sz {
        16 => 0x7c00,
        32 => 0x7f80_0000,
        _ => 0x7ff0_0000_0000_0000,
    }
}
fn frac_mask(sz: u32) -> u64 {
    match sz {
        16 => 0x3ff,
        32 => 0x7f_ffff,
        _ => 0xf_ffff_ffff_ffff,
    }
}
fn quiet_bit(sz: u32) -> u64 {
    match sz {
        16 => 0x200,
        32 => 0x40_0000,
        _ => 0x8_0000_0000_0000,
    }
}
pub fn sign_bit(sz: u32) -> u64 {
    1u64 << (sz - 1)
}
pub fn is_nan(sz: u32, x: u64) -> bool {
    x & exp_mask(sz) == exp_mask(sz) && x & frac_mask(sz) != 0
}
pub fn is_snan(sz: u32, x: u64) -> bool {
    is_nan(sz, x) && x & quiet_bit(sz) == 0
}
pub fn is_inf(sz: u32, x: u64) -> bool {
    let all = if sz == 64 { u64::MAX } else { (1u64 << sz) - 1 };
    x & !sign_bit(sz) & all == exp_mask(sz)
}
pub fn is_zero(sz: u32, x: u64) -> bool {
    x & (sign_bit(sz) - 1) == 0
}
fn quieten(sz: u32, x: u64, fpcr: u64) -> u64 {
    if dn(fpcr) { default_nan(sz) } else { x | quiet_bit(sz) }
}
fn raise_invalid() {
    // set MXCSR.IE (FPSR.IOC) the way a signalling NaN input would on hardware
    let a = std::hint::black_box(f64::INFINITY);
    let _ = std::hint::black_box(a - a);
}

/// FPProcessNaNs for two operands.
pub fn nans2(sz: u32, a: u64, b: u64, fpcr: u64) -> Option<u64> {
    if is_snan(sz, a) {
        raise_invalid();
        Some(quieten(sz, a, fpcr))
    } else if is_snan(sz, b) {
        raise_invalid();
        Some(quieten(sz, b, fpcr))
    } else if is_nan(sz, a) {
        Some(quieten(sz, a, fpcr))
    } else if is_nan(sz, b) {
        Some(quieten(sz, b, fpcr))
    } else {
        None
    }
}
/// FPProcessNaNs3 (operand order a, b, c as in the pseudocode: addend first).
pub fn nans3(sz: u32, a: u64, b: u64, c: u64, fpcr: u64) -> Option<u64> {
    for x in [a, b, c] {
        if is_snan(sz, x) {
            raise_invalid();
            return Some(quieten(sz, x, fpcr));
        }
    }
    for x in [a, b, c] {
        if is_nan(sz, x) {
            return Some(quieten(sz, x, fpcr));
        }
    }
    None
}

// ------------------------------------------------------------------ half precision

pub fn h2f(h: u16) -> f32 {
    let s = ((h >> 15) as u32) << 31;
    let e = ((h >> 10) & 0x1f) as u32;
    let m = (h & 0x3ff) as u32;
    let bits = if e == 0 {
        if m == 0 {
            s
        } else {
            let v = m as f32 * (1.0 / 16_777_216.0); // m * 2^-24, exact
            return if s != 0 { -v } else { v };
        }
    } else if e == 31 {
        s | 0x7f80_0000 | (m << 13)
    } else {
        s | ((e + 127 - 15) << 23) | (m << 13)
    };
    f32::from_bits(bits)
}

fn round_mag(q: f64, rm: Rm, neg: bool) -> f64 {
    match rm {
        Rm::N => q.round_ties_even(),
        Rm::A => q.round(),
        Rm::Z => q.trunc(),
        Rm::P => {
            if neg { q.floor() } else { q.ceil() }
        }
        Rm::M => {
            if neg { q.ceil() } else { q.floor() }
        }
    }
}

/// Round a finite f64 to half precision with the given mode.
pub fn f64_to_h(x: f64, rm: Rm, fpcr: u64) -> u16 {
    if x.is_nan() {
        if dn(fpcr) {
            return 0x7e00;
        }
        let b = x.to_bits();
        return (((b >> 63) << 15) | 0x7c00 | 0x200 | ((b >> 42) & 0x3ff)) as u16;
    }
    let neg = x.is_sign_negative();
    let s: u16 = if neg { 0x8000 } else { 0 };
    let a = x.abs();
    if a.is_infinite() {
        return s | 0x7c00;
    }
    if a == 0.0 {
        return s;
    }
    let e = ((a.to_bits() >> 52) & 0x7ff) as i32 - 1023;
    let overflow = |s: u16| -> u16 {
        let to_inf = match rm {
            Rm::N | Rm::A => true,
            Rm::Z => false,
            Rm::P => !neg,
            Rm::M => neg,
        };
        if to_inf { s | 0x7c00 } else { s | 0x7bff }
    };
    if e < -14 {
        let q = a * 16_777_216.0; // a / 2^-24
        let n = round_mag(q, rm, neg) as u64;
        return s | n as u16;
    }
    if e > 15 {
        return overflow(s);
    }
    let q = a * 2f64.powi(10 - e);
    let mut n = round_mag(q, rm, neg) as u64;
    let mut e = e;
    if n >= 2048 {
        n >>= 1;
        e += 1;
        if e > 15 {
            return overflow(s);
        }
    }
    s | (((e + 15) as u16) << 10) | (n as u16 - 1024)
}

// ------------------------------------------------------------------ conversions between formats

pub fn to_f64(sz: u32, x: u64) -> f64 {
    match sz {
        16 => h2f(x as u16) as f64,
        32 => f32::from_bits(x as u32) as f64,
        _ => f64::from_bits(x),
    }
}

/// FCVT between precisions (NaNs keep their top payload bits, quietened).
pub fn cvt(from: u32, to: u32, x: u64, fpcr: u64) -> u64 {
    if is_nan(from, x) {
        if is_snan(from, x) {
            raise_invalid();
        }
        if dn(fpcr) {
            return default_nan(to);
        }
        let sign = (x >> (from - 1)) & 1;
        let frac = x & frac_mask(from);
        let (fb, tb) = (frac_bits(from), frac_bits(to));
        let f = if tb >= fb { frac << (tb - fb) } else { frac >> (fb - tb) };
        return (sign << (to - 1)) | exp_mask(to) | quiet_bit(to) | f;
    }
    let rm = fpcr_rm(fpcr);
    match (from, to) {
        (16, 32) => h2f(x as u16).to_bits() as u64,
        (16, 64) => (h2f(x as u16) as f64).to_bits(),
        (32, 64) => (f32::from_bits(x as u32) as f64).to_bits(),
        (64, 32) => (f64::from_bits(x) as f32).to_bits() as u64,
        (32, 16) => f64_to_h(f32::from_bits(x as u32) as f64, rm, fpcr) as u64,
        (64, 16) => f64_to_h_exact(f64::from_bits(x), rm, fpcr) as u64,
        _ => x,
    }
}
fn frac_bits(sz: u32) -> u32 {
    match sz {
        16 => 10,
        32 => 23,
        _ => 52,
    }
}
/// f64 -> f16 in one rounding step (no f32 intermediate).
fn f64_to_h_exact(x: f64, rm: Rm, fpcr: u64) -> u16 {
    f64_to_h(x, rm, fpcr)
}

/// FCVTXN: double -> single with round-to-odd.
pub fn cvt_round_odd(x: u64, fpcr: u64) -> u32 {
    let d = f64::from_bits(x);
    if d.is_nan() {
        return cvt(64, 32, x, fpcr) as u32;
    }
    let t = d as f32; // nearest
    let back = t as f64;
    if back == d || t.is_infinite() && d.is_infinite() {
        return t.to_bits();
    }
    // truncate towards zero, then set the lowest bit (round to odd)
    let mut tz = t;
    if (tz as f64).abs() > d.abs() {
        tz = f32::from_bits(tz.to_bits() - 1);
    }
    if tz.is_infinite() {
        tz = f32::from_bits(tz.to_bits() - 1);
    }
    tz.to_bits() | 1
}

// ------------------------------------------------------------------ arithmetic

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op2 {
    Add,
    Sub,
    Mul,
    Div,
    Max,
    Min,
    MaxNm,
    MinNm,
    Mulx,
    Abd,
    Recps,
    Rsqrts,
    Nmul,
}

fn from_f32(r: f32) -> u64 {
    r.to_bits() as u64
}

fn native2(sz: u32, a: u64, b: u64, f: impl Fn(f64, f64) -> f64, g: impl Fn(f32, f32) -> f32, fpcr: u64) -> u64 {
    let r = match sz {
        64 => f(f64::from_bits(a), f64::from_bits(b)).to_bits(),
        32 => from_f32(g(f32::from_bits(a as u32), f32::from_bits(b as u32))),
        _ => {
            let r = g(h2f(a as u16), h2f(b as u16));
            f64_to_h(r as f64, fpcr_rm(fpcr), fpcr) as u64
        }
    };
    if is_nan(sz, r) { default_nan(sz) } else { r }
}

fn max_min(sz: u32, a: u64, b: u64, max: bool) -> u64 {
    let (fa, fb) = (to_f64(sz, a), to_f64(sz, b));
    if fa == fb {
        // +0 / -0: max gives +0, min gives -0
        let sa = a & sign_bit(sz) != 0;
        return if max { if sa { b } else { a } } else if sa { a } else { b };
    }
    if (fa > fb) == max { a } else { b }
}

pub fn op2(op: Op2, sz: u32, a: u64, b: u64, fpcr: u64) -> u64 {
    let ab = |x: u64| x & !sign_bit(sz);
    match op {
        Op2::MaxNm | Op2::MinNm => {
            // a quiet NaN loses against a number
            let qa = is_nan(sz, a) && !is_snan(sz, a);
            let qb = is_nan(sz, b) && !is_snan(sz, b);
            let (a, b) = if qa && !is_nan(sz, b) {
                (if op == Op2::MaxNm { neg_inf(sz) } else { pos_inf(sz) }, b)
            } else if qb && !is_nan(sz, a) {
                (a, if op == Op2::MaxNm { neg_inf(sz) } else { pos_inf(sz) })
            } else {
                (a, b)
            };
            if let Some(n) = nans2(sz, a, b, fpcr) {
                return n;
            }
            return max_min(sz, a, b, op == Op2::MaxNm);
        }
        _ => {}
    }
    if let Some(n) = nans2(sz, a, b, fpcr) {
        return n;
    }
    match op {
        Op2::Add => native2(sz, a, b, |x, y| x + y, |x, y| x + y, fpcr),
        Op2::Sub => native2(sz, a, b, |x, y| x - y, |x, y| x - y, fpcr),
        Op2::Mul => native2(sz, a, b, |x, y| x * y, |x, y| x * y, fpcr),
        Op2::Nmul => native2(sz, a, b, |x, y| x * y, |x, y| x * y, fpcr) ^ sign_bit(sz),
        Op2::Div => native2(sz, a, b, |x, y| x / y, |x, y| x / y, fpcr),
        Op2::Max => max_min(sz, a, b, true),
        Op2::Min => max_min(sz, a, b, false),
        Op2::Mulx => {
            if (is_inf(sz, a) && is_zero(sz, b)) || (is_zero(sz, a) && is_inf(sz, b)) {
                // FMULX: inf * 0 = 2.0 with the sign of the product
                let s = (a ^ b) & sign_bit(sz);
                return s | two(sz);
            }
            native2(sz, a, b, |x, y| x * y, |x, y| x * y, fpcr)
        }
        Op2::Abd => ab(native2(sz, a, b, |x, y| x - y, |x, y| x - y, fpcr)),
        Op2::Recps => {
            // 2.0 - a*b, fused
            if (is_inf(sz, a) && is_zero(sz, b)) || (is_zero(sz, a) && is_inf(sz, b)) {
                return two(sz);
            }
            fma(sz, two(sz), a ^ sign_bit(sz), b, fpcr)
        }
        Op2::Rsqrts => {
            // (3.0 - a*b) / 2, fused
            if (is_inf(sz, a) && is_zero(sz, b)) || (is_zero(sz, a) && is_inf(sz, b)) {
                return one_point_five(sz);
            }
            match sz {
                64 => {
                    let r = (-f64::from_bits(a)).mul_add(f64::from_bits(b), 3.0) / 2.0;
                    if r.is_nan() { default_nan(64) } else { r.to_bits() }
                }
                32 => {
                    let r = (-f32::from_bits(a as u32)).mul_add(f32::from_bits(b as u32), 3.0) / 2.0;
                    if r.is_nan() { default_nan(32) } else { from_f32(r) }
                }
                _ => {
                    let r = (-(h2f(a as u16) as f64)).mul_add(h2f(b as u16) as f64, 3.0) / 2.0;
                    if r.is_nan() { default_nan(16) } else { f64_to_h(r, fpcr_rm(fpcr), fpcr) as u64 }
                }
            }
        }
        Op2::MaxNm | Op2::MinNm => unreachable!(),
    }
}
fn two(sz: u32) -> u64 {
    match sz {
        16 => 0x4000,
        32 => 0x4000_0000,
        _ => 0x4000_0000_0000_0000,
    }
}
fn one_point_five(sz: u32) -> u64 {
    match sz {
        16 => 0x3e00,
        32 => 0x3fc0_0000,
        _ => 0x3ff8_0000_0000_0000,
    }
}
fn pos_inf(sz: u32) -> u64 {
    exp_mask(sz)
}
fn neg_inf(sz: u32) -> u64 {
    exp_mask(sz) | sign_bit(sz)
}

/// Fused multiply-add: addend + a*b with one rounding (FMADD / FMLA).
pub fn fma(sz: u32, addend: u64, a: u64, b: u64, fpcr: u64) -> u64 {
    // inf*0 + qNaN is invalid and gives the default NaN (FPMulAdd)
    let inf_zero = (is_inf(sz, a) && is_zero(sz, b)) || (is_zero(sz, a) && is_inf(sz, b));
    if is_nan(sz, addend) && !is_snan(sz, addend) && inf_zero {
        raise_invalid();
        return default_nan(sz);
    }
    if let Some(n) = nans3(sz, addend, a, b, fpcr) {
        return n;
    }
    let r = match sz {
        64 => f64::from_bits(a).mul_add(f64::from_bits(b), f64::from_bits(addend)).to_bits(),
        32 => from_f32(f32::from_bits(a as u32).mul_add(f32::from_bits(b as u32), f32::from_bits(addend as u32))),
        _ => {
            let r = (h2f(a as u16) as f64).mul_add(h2f(b as u16) as f64, h2f(addend as u16) as f64);
            f64_to_h(r, fpcr_rm(fpcr), fpcr) as u64
        }
    };
    if is_nan(sz, r) { default_nan(sz) } else { r }
}

pub fn sqrt(sz: u32, a: u64, fpcr: u64) -> u64 {
    if is_nan(sz, a) {
        if is_snan(sz, a) {
            raise_invalid();
        }
        return quieten(sz, a, fpcr);
    }
    let r = match sz {
        64 => f64::from_bits(a).sqrt().to_bits(),
        32 => from_f32(f32::from_bits(a as u32).sqrt()),
        _ => f64_to_h((h2f(a as u16) as f64).sqrt(), fpcr_rm(fpcr), fpcr) as u64,
    };
    if is_nan(sz, r) { default_nan(sz) } else { r }
}

/// FRINT{N,A,P,M,Z,I,X}: round to an integral value in floating point.
pub fn round_int(sz: u32, a: u64, rm: Rm, exact: bool, fpcr: u64) -> u64 {
    if is_nan(sz, a) {
        if is_snan(sz, a) {
            raise_invalid();
        }
        return quieten(sz, a, fpcr);
    }
    if is_inf(sz, a) || is_zero(sz, a) {
        return a;
    }
    let x = to_f64(sz, a);
    let neg = x < 0.0;
    let r = round_mag(x.abs(), rm, neg);
    let r = if neg { -r } else { r };
    if exact && r != x {
        let _ = std::hint::black_box(std::hint::black_box(1.0f64) + std::hint::black_box(1e-300)); // inexact
    }
    let out = match sz {
        64 => r.to_bits(),
        32 => (r as f32).to_bits() as u64,
        _ => f64_to_h(r, Rm::N, fpcr) as u64,
    };
    // keep the sign of a zero result (e.g. -0.3 rounded towards zero is -0.0)
    if r == 0.0 && neg { out | sign_bit(sz) } else { out }
}

/// FRINT32*/FRINT64*: round to an integral value that fits a 32/64-bit integer,
/// otherwise the most negative integer of that size.
pub fn round_int_bounded(sz: u32, a: u64, rm: Rm, intsize: u32, fpcr: u64) -> u64 {
    if is_nan(sz, a) || is_inf(sz, a) {
        if is_snan(sz, a) {
            raise_invalid();
        }
        let v = -(2f64.powi(intsize as i32 - 1));
        return if sz == 64 { v.to_bits() } else { (v as f32).to_bits() as u64 };
    }
    let r = round_int(sz, a, rm, true, fpcr);
    let x = to_f64(sz, r);
    let lim = 2f64.powi(intsize as i32 - 1);
    if x >= lim || x < -lim {
        let v = -lim;
        return if sz == 64 { v.to_bits() } else { (v as f32).to_bits() as u64 };
    }
    r
}

/// Float -> integer, saturating, NaN -> 0 (FCVT{N,A,P,M,Z}{S,U}, with fbits for fixed point).
pub fn to_int(sz: u32, a: u64, rm: Rm, signed: bool, isize: u32, fbits: u32) -> u64 {
    if is_nan(sz, a) {
        raise_invalid();
        return 0;
    }
    let x = to_f64(sz, a) * 2f64.powi(fbits as i32);
    let neg = x < 0.0;
    let r = round_mag(x.abs(), rm, neg);
    let r = if neg { -r } else { r };
    if r != x {
        let _ = std::hint::black_box(std::hint::black_box(1.0f64) + std::hint::black_box(1e-300));
    }
    // compare in f64; the limits are powers of two (exact)
    if signed {
        let hi = 2f64.powi(isize as i32 - 1);
        if r >= hi {
            raise_invalid();
            return if isize == 64 { i64::MAX as u64 } else { ((1u64 << (isize - 1)) - 1) };
        }
        if r < -hi {
            raise_invalid();
            return if isize == 64 { i64::MIN as u64 } else { (-(1i64 << (isize - 1))) as u64 & ((1u64 << isize) - 1) };
        }
        let v = r as i64 as u64;
        if isize == 64 { v } else { v & ((1u64 << isize) - 1) }
    } else {
        let hi = 2f64.powi(isize as i32);
        if r >= hi {
            raise_invalid();
            return if isize == 64 { u64::MAX } else { (1u64 << isize) - 1 };
        }
        if r < 0.0 {
            if r != 0.0 {
                raise_invalid();
            }
            return 0;
        }
        // f64 above 2^63 does not fit i64; u64 cast is exact for integral values
        r as u64
    }
}

/// Integer -> float (SCVTF/UCVTF), with fbits for fixed point. Rounds with FPCR's mode.
pub fn from_int(sz: u32, x: u64, signed: bool, isize: u32, fbits: u32, fpcr: u64) -> u64 {
    let rm = fpcr_rm(fpcr);
    let x = if isize == 64 { x } else { x & ((1u64 << isize) - 1) };
    let (neg, mag): (bool, u128) = if signed {
        let v = if isize == 64 { x as i64 } else { (((x << (64 - isize)) as i64) >> (64 - isize)) };
        (v < 0, (v as i128).unsigned_abs())
    } else {
        (false, x as u128)
    };
    let mbits = match sz {
        16 => 11,
        32 => 24,
        _ => 53,
    };
    if mag == 0 {
        return 0;
    }
    // exact rounding of an integer magnitude to mbits significant bits
    let nb = 128 - mag.leading_zeros();
    let (mut m, mut e) = (mag, 0i32);
    if nb > mbits {
        let sh = nb - mbits;
        let rem = mag & ((1u128 << sh) - 1);
        let half = 1u128 << (sh - 1);
        m = mag >> sh;
        e = sh as i32;
        let up = match rm {
            Rm::N => rem > half || (rem == half && m & 1 == 1),
            Rm::A => rem >= half,
            Rm::Z => false,
            Rm::P => !neg && rem != 0,
            Rm::M => neg && rem != 0,
        };
        if up {
            m += 1;
            if m >> mbits != 0 {
                m >>= 1;
                e += 1;
            }
        }
        if rem != 0 {
            let _ = std::hint::black_box(std::hint::black_box(1.0f64) + std::hint::black_box(1e-300));
        }
    }
    // value = m * 2^(e - fbits); m fits in mbits so the f64 product is exact
    let v = (m as f64) * 2f64.powi(e - fbits as i32);
    let v = if neg { -v } else { v };
    match sz {
        64 => v.to_bits(),
        32 => (v as f32).to_bits() as u64, // exact: v already has <= 24 significant bits
        _ => f64_to_h(v, rm, fpcr) as u64,
    }
}

/// FCMP / FCMPE: NZCV.
pub fn compare(sz: u32, a: u64, b: u64, signal_all_nans: bool) -> u64 {
    if is_nan(sz, a) || is_nan(sz, b) {
        if signal_all_nans || is_snan(sz, a) || is_snan(sz, b) {
            raise_invalid();
        }
        return 0x3 << 28;
    }
    let (x, y) = (to_f64(sz, a), to_f64(sz, b));
    if x == y {
        0x6 << 28
    } else if x < y {
        0x8 << 28
    } else {
        0x2 << 28
    }
}

/// Vector compares (FCMEQ/FCMGE/FCMGT, FACGE/FACGT): all ones or zero.
pub fn cmp_mask(sz: u32, a: u64, b: u64, kind: u32) -> u64 {
    let ones = if sz == 64 { u64::MAX } else { (1u64 << sz) - 1 };
    if is_nan(sz, a) || is_nan(sz, b) {
        if kind != 0 || is_snan(sz, a) || is_snan(sz, b) {
            raise_invalid();
        }
        return 0;
    }
    let (mut x, mut y) = (to_f64(sz, a), to_f64(sz, b));
    if kind >= 3 {
        x = x.abs();
        y = y.abs();
    }
    let r = match kind {
        0 => x == y,
        1 | 3 => x >= y,
        _ => x > y,
    };
    if r { ones } else { 0 }
}

// ------------------------------------------------------------------ estimates (architected tables)

fn recip_estimate(a: u64) -> u64 {
    let a = a * 2 + 1;
    let b = (1u64 << 19) / a;
    (b + 1) / 2
}
fn recip_sqrt_estimate(a: u64) -> u64 {
    let mut a = a;
    if a < 256 {
        a = a * 2 + 1;
    } else {
        a = (a >> 1) << 1;
        a = (a + 1) * 2;
    }
    let mut b = 512u64;
    while a * (b + 1) * (b + 1) < (1u64 << 28) {
        b += 1;
    }
    (b + 1) / 2
}

fn unpack(sz: u32, x: u64) -> (u64, i64, u64) {
    // (sign, biased exponent, fraction scaled to 52 bits)
    let fb = frac_bits(sz);
    let ebits = sz - 1 - fb;
    let s = x >> (sz - 1) & 1;
    let e = (x >> fb) & ((1 << ebits) - 1);
    let f = (x & frac_mask(sz)) << (52 - fb);
    (s, e as i64, f)
}
fn bias(sz: u32) -> i64 {
    match sz {
        16 => 15,
        32 => 127,
        _ => 1023,
    }
}

/// FRECPE
pub fn recpe(sz: u32, a: u64, fpcr: u64) -> u64 {
    if is_nan(sz, a) {
        if is_snan(sz, a) {
            raise_invalid();
        }
        return quieten(sz, a, fpcr);
    }
    let sign = a & sign_bit(sz);
    if is_inf(sz, a) {
        return sign;
    }
    if is_zero(sz, a) {
        let _ = std::hint::black_box(std::hint::black_box(1.0f64) / std::hint::black_box(0.0)); // DZC
        return sign | exp_mask(sz);
    }
    let fb = frac_bits(sz);
    let (_, mut exp, mut frac) = unpack(sz, a);
    // very small inputs overflow the estimate
    let lim = match sz {
        16 => 2f64.powi(-16),
        32 => 2f64.powi(-128),
        _ => f64::from_bits(0x0004_0000_0000_0000), // 2^-1024
    };
    if to_f64(sz, a).abs() < lim {
        let rm = fpcr_rm(fpcr);
        let to_inf = match rm {
            Rm::N | Rm::A => true,
            Rm::P => sign == 0,
            Rm::M => sign != 0,
            Rm::Z => false,
        };
        return if to_inf { sign | exp_mask(sz) } else { sign | (exp_mask(sz) - (1u64 << fb)) | frac_mask(sz) };
    }
    if exp == 0 {
        if frac >> 51 & 1 == 0 {
            exp = -1;
            frac = (frac << 2) & ((1u64 << 52) - 1);
        } else {
            frac = (frac << 1) & ((1u64 << 52) - 1);
        }
    }
    let scaled = (1u64 << 8) | (frac >> 44);
    let mut rexp = 2 * bias(sz) - 1 - exp;
    let est = recip_estimate(scaled);
    let mut rfrac = (est & 0xff) << 44;
    if rexp == 0 {
        rfrac = (1u64 << 51) | (rfrac >> 1);
    } else if rexp == -1 {
        rfrac = (1u64 << 50) | (rfrac >> 2);
        rexp = 0;
    }
    sign | ((rexp as u64) << fb) | (rfrac >> (52 - fb))
}

/// FRSQRTE
pub fn rsqrte(sz: u32, a: u64, fpcr: u64) -> u64 {
    if is_nan(sz, a) {
        if is_snan(sz, a) {
            raise_invalid();
        }
        return quieten(sz, a, fpcr);
    }
    let sign = a & sign_bit(sz);
    if is_zero(sz, a) {
        let _ = std::hint::black_box(std::hint::black_box(1.0f64) / std::hint::black_box(0.0));
        return sign | exp_mask(sz);
    }
    if sign != 0 {
        raise_invalid();
        return default_nan(sz);
    }
    if is_inf(sz, a) {
        return 0;
    }
    let fb = frac_bits(sz);
    let (_, mut exp, mut frac) = unpack(sz, a);
    if exp == 0 {
        while frac >> 51 & 1 == 0 {
            frac = (frac << 1) & ((1u64 << 52) - 1);
            exp -= 1;
        }
        frac = (frac << 1) & ((1u64 << 52) - 1);
    }
    let scaled = if exp & 1 == 0 { (1u64 << 8) | (frac >> 44) } else { (1u64 << 7) | (frac >> 45) };
    let rexp = (3 * bias(sz) - 1 - exp) / 2;
    let est = recip_sqrt_estimate(scaled);
    ((rexp as u64) << fb) | (((est & 0xff) << 44) >> (52 - fb))
}

/// FRECPX: reciprocal exponent.
pub fn recpx(sz: u32, a: u64, fpcr: u64) -> u64 {
    if is_nan(sz, a) {
        if is_snan(sz, a) {
            raise_invalid();
        }
        return quieten(sz, a, fpcr);
    }
    let fb = frac_bits(sz);
    let sign = a & sign_bit(sz);
    let emax = exp_mask(sz) >> fb;
    let e = (a & exp_mask(sz)) >> fb;
    if e == 0 {
        sign | ((emax - 1) << fb)
    } else {
        sign | ((!e & emax) << fb)
    }
}

/// URECPE / URSQRTE on 32-bit unsigned fixed point.
pub fn urecpe(x: u32) -> u32 {
    if x >> 31 == 0 {
        return u32::MAX;
    }
    let est = recip_estimate((x >> 23) as u64);
    ((est & 0x1ff) << 23) as u32
}
pub fn ursqrte(x: u32) -> u32 {
    if x >> 30 == 0 {
        return u32::MAX;
    }
    let est = recip_sqrt_estimate((x >> 23) as u64);
    ((est & 0x1ff) << 23) as u32
}

/// FJCVTZS: JavaScript double -> int32 (modulo 2^32); Z set when exact.
pub fn fjcvtzs(a: u64) -> (u32, bool) {
    let d = f64::from_bits(a);
    if d.is_nan() || d.is_infinite() {
        raise_invalid();
        return (0, false);
    }
    let t = d.trunc();
    let exact = t == d && t >= -2147483648.0 && t <= 2147483647.0 && !(d == 0.0 && d.is_sign_negative());
    // modulo 2^32 of the truncated integer
    let (_, e, f) = unpack(64, a);
    let e = e - 1023;
    let r = if e < 0 {
        0u32
    } else {
        let m = (1u128 << 52) | f as u128;
        let v: u128 = if e >= 52 {
            if e - 52 >= 64 { 0 } else { m << (e - 52) }
        } else {
            m >> (52 - e)
        };
        let v = v as u32;
        if d < 0.0 { v.wrapping_neg() } else { v }
    };
    if !exact {
        let _ = std::hint::black_box(std::hint::black_box(1.0f64) + std::hint::black_box(1e-300));
    }
    (r, exact)
}

/// FMOV (immediate) / VFPExpandImm
pub fn expand_imm(sz: u32, imm8: u32) -> u64 {
    let s = (imm8 >> 7) as u64;
    let b6 = (imm8 >> 6) & 1;
    let low = (imm8 & 0x3f) as u64;
    match sz {
        16 => {
            let e = ((b6 ^ 1) << 4) | (if b6 == 1 { 0b11 << 2 } else { 0 }) | ((imm8 >> 4) & 3);
            (s << 15) | ((e as u64) << 10) | ((low & 0xf) << 6)
        }
        32 => {
            let e = ((b6 ^ 1) << 7) | (if b6 == 1 { 0b11111 << 2 } else { 0 }) | ((imm8 >> 4) & 3);
            (s << 31) | ((e as u64) << 23) | ((low & 0xf) << 19)
        }
        _ => {
            let e = ((b6 ^ 1) << 10) | (if b6 == 1 { 0xff << 2 } else { 0 }) | ((imm8 >> 4) & 3);
            (s << 63) | ((e as u64) << 52) | ((low & 0xf) << 48)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn half() {
        assert_eq!(f64_to_h(1.0, Rm::N, 0), 0x3c00);
        assert_eq!(f64_to_h(65504.0, Rm::N, 0), 0x7bff);
        assert_eq!(f64_to_h(65520.0, Rm::N, 0), 0x7c00);
        assert_eq!(f64_to_h(5.960464477539063e-8, Rm::N, 0), 1);
        assert_eq!(h2f(0x3555), 0.33325195);
        assert_eq!(f64_to_h(1.0 / 3.0, Rm::N, 0), 0x3555);
        assert_eq!(f64_to_h(-2.5, Rm::N, 0), 0xc100);
    }
    #[test]
    fn conversions() {
        assert_eq!(to_int(64, (-1.5f64).to_bits(), Rm::Z, true, 32, 0), 0xffff_ffff);
        assert_eq!(to_int(64, 1e20f64.to_bits(), Rm::Z, true, 32, 0), 0x7fff_ffff);
        assert_eq!(to_int(64, f64::NAN.to_bits(), Rm::Z, true, 64, 0), 0);
        assert_eq!(to_int(64, 2.5f64.to_bits(), Rm::N, true, 64, 0), 2);
        assert_eq!(to_int(64, 2.5f64.to_bits(), Rm::A, true, 64, 0), 3);
        assert_eq!(to_int(32, (-3.0f32).to_bits() as u64, Rm::Z, false, 32, 0), 0);
        assert_eq!(from_int(64, u64::MAX, false, 64, 0, 0), 18446744073709551616f64.to_bits());
        assert_eq!(from_int(32, (-1i64) as u64, true, 64, 0, 0), (-1.0f32).to_bits() as u64);
        assert_eq!(from_int(64, 3, true, 32, 1, 0), 1.5f64.to_bits());
        assert_eq!(fjcvtzs((-1.0f64).to_bits()), (0xffff_ffff, true));
        assert_eq!(fjcvtzs(4294967296.5f64.to_bits()).0, 0);
    }
    #[test]
    fn estimates() {
        // FRECPE(1.0) = 511/512 = 0.998046875 on Armv8 (RecipEstimate(256)=511); FRSQRTE(4.0) = 0.4990234375
        assert_eq!(f32::from_bits(recpe(32, 1.0f32.to_bits() as u64, 0) as u32), 0.998046875);
        assert_eq!(f32::from_bits(rsqrte(32, 4.0f32.to_bits() as u64, 0) as u32), 0.4990234375);
        assert_eq!(f64::from_bits(recpe(64, 2.0f64.to_bits(), 0)), 0.4990234375);
    }
    #[test]
    fn nan_rules() {
        let snan = 0x7f80_0001u64;
        let qnan = 0x7fc0_0002u64;
        assert_eq!(op2(Op2::Add, 32, qnan, snan, 0), 0x7fc0_0001);
        assert_eq!(op2(Op2::Add, 32, qnan, 1.0f32.to_bits() as u64, 0), qnan);
        assert_eq!(op2(Op2::Add, 32, qnan, 1.0f32.to_bits() as u64, 1 << 25), 0x7fc0_0000);
        let inf = f32::INFINITY.to_bits() as u64;
        assert_eq!(op2(Op2::Sub, 32, inf, inf, 0), 0x7fc0_0000);
        assert_eq!(op2(Op2::Max, 32, 0x8000_0000, 0, 0), 0);
        assert_eq!(op2(Op2::Min, 32, 0, 0x8000_0000, 0), 0x8000_0000);
        assert_eq!(op2(Op2::MaxNm, 32, qnan, 1.0f32.to_bits() as u64, 0), 1.0f32.to_bits() as u64);
    }
}
