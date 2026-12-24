//! Instructions on two registers of lanes.

use super::fp::{self, Op, Round};
use super::{bit, bits, build, lane, mask, sext, slane, wide, Done, Illegal};
use crate::context::Arm64Context;
use std::cmp::Ordering::{Equal, Greater};

fn all_ones(yes: bool) -> u64 {
    if yes { u64::MAX } else { 0 }
}

/// Shift by a signed amount: left, or right with or without rounding, stopping at the largest or
/// smallest number or wrapping.
pub(super) fn shift(c: &mut Arm64Context, v: i128, by: i32, e: u32, unsigned: bool, round: bool, stop: bool) -> u64 {
    if by >= 0 {
        let out = if v == 0 {
            0
        } else if by >= e as i32 {
            if !stop {
                return 0;
            }
            if v > 0 { i128::MAX } else { i128::MIN }
        } else {
            v << by
        };
        return if stop { c.saturate(out, e, unsigned) } else { out as u64 & mask(e) };
    }
    let by = by.unsigned_abs().min(100);
    let out = if round { v + (1 << (by - 1)) } else { v } >> by;
    out as u64 & mask(e)
}

/// Twice the product's upper half.
pub(super) fn high_product(c: &mut Arm64Context, a: i64, b: i64, add: i64, e: u32, round: bool) -> u64 {
    let half = if round { 1i128 << (e - 1) } else { 0 };
    let out = ((add as i128) << e) + 2 * a as i128 * b as i128 + half;
    c.saturate(out >> e, e, false)
}

pub(super) fn polynomial(a: u64, b: u64) -> u128 {
    (0..64).filter(|i| b >> i & 1 != 0).fold(0, |out, i| out ^ (a as u128) << i)
}

pub(super) fn same(c: &mut Arm64Context, w: u32, one: bool) -> Done {
    let unsigned = bit(w, 29);
    let size = bits(w, 22, 2);
    let op = bits(w, 11, 5);
    if op >= 0x18 {
        // Bit 23 is part of the operation; multiplies into longer lanes only exist for half.
        let long = matches!((unsigned, op), (false, 0x1d) | (true, 0x19));
        if long {
            return if one || size & 1 != 0 { Err(Illegal) } else { long_half(c, w, unsigned) };
        }
        let e = 32 << (size & 1);
        return float(c, w, one, e, op, unsigned, bit(w, 23));
    }
    let e = 8 << size;
    let q = bit(w, 30);
    // Alone, only 64-bit lanes, except for what stops at the ends.
    if one && !(size == 3 || matches!(op, 1 | 5 | 9 | 11) || op == 0x16 && (size == 1 || size == 2)) {
        return Err(Illegal);
    }
    if one && matches!(op, 0 | 2 | 3 | 4 | 0xc..=0xf | 0x12..=0x15 | 0x17) || !one && !q && size == 3 && op != 3 {
        return Err(Illegal);
    }
    let lanes = if one { 1 } else { (64 << q as u32) / e };
    let (n, m, d) = (c.q(bits(w, 5, 5)), c.q(bits(w, 16, 5)), c.q(bits(w, 0, 5)));
    let u = unsigned;
    if op == 3 {
        let out = match (u, size) {
            (false, 0) => n & m,
            (false, 1) => n & !m,
            (false, 2) => n | m,
            (false, _) => n | !m,
            (true, 0) => n ^ m,
            (true, 1) => d & n | !d & m,
            (true, 2) => m & n | !m & d,
            (true, _) => !m & n | m & d,
        };
        c.set_q(bits(w, 0, 5), if q { out } else { out as u64 as u128 });
        return Ok(());
    }
    if matches!(op, 0x14 | 0x15 | 0x17) {
        if op == 0x17 && u || op != 0x17 && size == 3 {
            return Err(Illegal);
        }
        let half = lanes / 2;
        let out = build(lanes, e, |i| {
            let (from, at) = if i < half { (n, i * 2) } else { (m, (i - half) * 2) };
            let (a, b) = (wide(from, e, at, u), wide(from, e, at + 1, u));
            (match op {
                0x14 => a.max(b),
                0x15 => a.min(b),
                _ => a + b,
            }) as u64
        });
        c.set_q(bits(w, 0, 5), out);
        return Ok(());
    }
    if matches!(op, 0x12 | 0x13 | 0xc..=0xf | 0 | 2 | 4) && size == 3
        || op == 0x13 && u && size != 0
        || op == 0x16 && (size == 0 || size == 3)
    {
        return Err(Illegal);
    }
    let mut out = 0;
    for i in 0..lanes {
        let (a, b) = (wide(n, e, i, u), wide(m, e, i, u));
        let to = lane(d, e, i);
        let by = slane(m, e, i) as i8 as i32;
        let value = match op {
            0x00 => ((a + b) >> 1) as u64,
            0x01 => c.saturate(a + b, e, u),
            0x02 => ((a + b + 1) >> 1) as u64,
            0x04 => ((a - b) >> 1) as u64,
            0x05 => c.saturate(a - b, e, u),
            0x06 => all_ones(a > b),
            0x07 => all_ones(a >= b),
            0x08..=0x0b => shift(c, a, by, e, u, op & 2 != 0, op & 1 != 0),
            0x0c => a.max(b) as u64,
            0x0d => a.min(b) as u64,
            0x0e => (a - b).unsigned_abs() as u64,
            0x0f => to.wrapping_add((a - b).unsigned_abs() as u64),
            0x10 => (if u { a - b } else { a + b }) as u64,
            0x11 => all_ones(if u { a == b } else { a & b != 0 }),
            0x12 => {
                let product = (a as u64).wrapping_mul(b as u64);
                if u { to.wrapping_sub(product) } else { to.wrapping_add(product) }
            }
            0x13 if u => polynomial(a as u64, b as u64) as u64,
            0x13 => (a as u64).wrapping_mul(b as u64),
            _ => high_product(c, slane(n, e, i), slane(m, e, i), 0, e, u),
        };
        super::put(&mut out, e, i, value);
    }
    c.set_q(bits(w, 0, 5), out);
    Ok(())
}

/// The same operations on half-precision numbers have an encoding of their own.
pub(super) fn half(c: &mut Arm64Context, w: u32, one: bool) -> Done {
    float(c, w, one, 16, 0x18 | bits(w, 11, 3), bit(w, 29), bit(w, 23))
}

fn float(c: &mut Arm64Context, w: u32, one: bool, e: u32, op: u32, u: bool, a: bool) -> Done {
    let q = bit(w, 30);
    if !one && !q && e == 64 {
        return Err(Illegal);
    }
    let lanes = if one { 1 } else { (64 << q as u32) / e };
    let (rd, fpcr) = (bits(w, 0, 5), c.fpcr);
    let (n, m, d) = (c.q(bits(w, 5, 5)), c.q(bits(w, 16, 5)), c.q(rd));
    let pairs = match (u, a, op) {
        (true, false, 0x18) => Some(Op::MaxNum),
        (true, true, 0x18) => Some(Op::MinNum),
        (true, false, 0x1a) => Some(Op::Add),
        (true, false, 0x1e) => Some(Op::Max),
        (true, true, 0x1e) => Some(Op::Min),
        _ => None,
    };
    if let Some(op) = pairs {
        if one {
            return Err(Illegal);
        }
        let half = lanes / 2;
        let out = build(lanes, e, |i| {
            let (from, at) = if i < half { (n, i * 2) } else { (m, (i - half) * 2) };
            fp::two(op, e, fpcr, lane(from, e, at), lane(from, e, at + 1))
        });
        c.set_q(rd, out);
        return Ok(());
    }
    let two = match (u, a, op) {
        (false, false, 0x18) => Some(Op::MaxNum),
        (false, true, 0x18) => Some(Op::MinNum),
        (false, false, 0x1a) => Some(Op::Add),
        (false, true, 0x1a) => Some(Op::Sub),
        (false, false, 0x1b) => Some(Op::Mulx),
        (false, false, 0x1e) => Some(Op::Max),
        (false, true, 0x1e) => Some(Op::Min),
        (false, false, 0x1f) => Some(Op::RecipStep),
        (false, true, 0x1f) => Some(Op::RootStep),
        (true, false, 0x1b) => Some(Op::Mul),
        (true, false, 0x1f) => Some(Op::Div),
        (true, true, 0x1a) => Some(Op::Abd),
        _ => None,
    };
    let alone = matches!(two, None | Some(Op::Mulx | Op::RecipStep | Op::RootStep | Op::Abd)) && op != 0x19;
    if one && !alone {
        return Err(Illegal);
    }
    let out = build(lanes, e, |i| {
        let (x, y) = (lane(n, e, i), lane(m, e, i));
        if let Some(op) = two {
            return fp::two(op, e, fpcr, x, y);
        }
        match (u, a, op) {
            (false, _, 0x19) => fp::mul_add(e, fpcr, lane(d, e, i), if a { fp::neg(e, x) } else { x }, y),
            (false, false, 0x1c) => all_ones(fp::compare(e, x, y) == Some(Equal)),
            (true, false, 0x1c) => all_ones(matches!(fp::compare(e, x, y), Some(Equal | Greater))),
            (true, true, 0x1c) => all_ones(fp::compare(e, x, y) == Some(Greater)),
            (true, false, 0x1d) => all_ones(matches!(fp::compare(e, fp::abs(e, x), fp::abs(e, y)), Some(Equal | Greater))),
            _ => all_ones(fp::compare(e, fp::abs(e, x), fp::abs(e, y)) == Some(Greater)),
        }
    });
    if two.is_none() && !matches!((u, a, op), (false, _, 0x19) | (false, false, 0x1c) | (true, _, 0x1c | 0x1d)) {
        return Err(Illegal);
    }
    c.set_q(rd, out);
    Ok(())
}

/// Multiply halves, add to singles.
fn long_half(c: &mut Arm64Context, w: u32, upper: bool) -> Done {
    let lanes = 2 << bit(w, 30) as u32;
    let first = if upper { lanes } else { 0 };
    let (rd, fpcr) = (bits(w, 0, 5), c.fpcr);
    let (n, m, d) = (c.q(bits(w, 5, 5)), c.q(bits(w, 16, 5)), c.q(rd));
    let single = |v: u128, i: u32| fp::resize(16, 32, lane(v, 16, first + i), fpcr, Round::Even);
    let out = build(lanes, 32, |i| {
        let a = single(n, i);
        fp::mul_add(32, fpcr, lane(d, 32, i), if bit(w, 23) { fp::neg(32, a) } else { a }, single(m, i))
    });
    c.set_q(rd, out);
    Ok(())
}

/// The operations between narrow and wide lanes, given the second operand of each lane.
pub(super) fn widen(
    c: &mut Arm64Context,
    w: u32,
    op: u32,
    e: u32,
    one: bool,
    second: impl Fn(u32) -> u64,
) -> Done {
    let u = bit(w, 29);
    let lanes = if one { 1 } else { 64 / e };
    let from = if bit(w, 30) && !one { lanes } else { 0 };
    let (n, d) = (c.q(bits(w, 5, 5)), c.q(bits(w, 0, 5)));
    let big = 2 * e;
    let doubling = matches!(op, 9 | 0xb | 0xd);
    if doubling && (u || e == 8) || one && !doubling || e == 64 && op != 0xe {
        return Err(Illegal);
    }
    let mut out = 0u128;
    for i in 0..lanes {
        let b = second(from + i);
        let b = if u { b as i128 } else { sext(b, e) as i128 };
        // The first operand of the "wide" forms already has long lanes.
        let a = if matches!(op, 1 | 3) { wide(n, big, i, u) } else { wide(n, e, from + i, u) };
        let to = lane(d, big, i);
        let value = match op {
            0 | 1 => (a + b) as u64,
            2 | 3 => (a - b) as u64,
            5 => to.wrapping_add((a - b).unsigned_abs() as u64),
            7 => (a - b).unsigned_abs() as u64,
            8 => to.wrapping_add((a * b) as u64),
            0xa => to.wrapping_sub((a * b) as u64),
            0xc => (a * b) as u64,
            9 | 0xb | 0xd => {
                let product = sext(c.saturate(2 * a * b, big, false), big) as i128;
                let to = sext(to, big) as i128;
                match op {
                    9 => c.saturate(to + product, big, false),
                    0xb => c.saturate(to - product, big, false),
                    _ => product as u64,
                }
            }
            _ => return Err(Illegal),
        };
        super::put(&mut out, big, i, value);
    }
    c.set_q(bits(w, 0, 5), out);
    Ok(())
}

pub(super) fn different(c: &mut Arm64Context, w: u32, one: bool) -> Done {
    let op = bits(w, 12, 4);
    let e = 8 << bits(w, 22, 2);
    let (rd, upper) = (bits(w, 0, 5), bit(w, 30));
    let (n, m) = (c.q(bits(w, 5, 5)), c.q(bits(w, 16, 5)));
    match op {
        4 | 6 if !one && e != 64 => {
            // The upper half of each sum, in the lower or upper half of the result.
            let half = if bit(w, 29) { 1u64 << (e - 1) } else { 0 };
            let out = build(64 / e, e, |i| {
                let (a, b) = (lane(n, 2 * e, i), lane(m, 2 * e, i));
                let sum = if op == 4 { a.wrapping_add(b) } else { a.wrapping_sub(b) };
                sum.wrapping_add(half) >> e
            });
            let kept = c.q(rd) as u64 as u128;
            c.set_q(rd, if upper { out << 64 | kept } else { out });
            Ok(())
        }
        0xe => {
            if one || bit(w, 29) || !(e == 8 || e == 64) {
                return Err(Illegal);
            }
            let (a, b) = if upper { ((n >> 64) as u64, (m >> 64) as u64) } else { (n as u64, m as u64) };
            let out = if e == 64 {
                polynomial(a, b)
            } else {
                build(8, 16, |i| polynomial(lane(a as u128, 8, i), lane(b as u128, 8, i)) as u64)
            };
            c.set_q(rd, out);
            Ok(())
        }
        0xf | 4 | 6 => Err(Illegal),
        _ => widen(c, w, op, e, one, |i| lane(m, e, i)),
    }
}

/// Four byte products added to each 32-bit lane (or four 16-bit products to a 64-bit one).
pub(super) fn dot(c: &mut Arm64Context, w: u32, n_unsigned: bool, m_unsigned: bool, second: impl Fn(u32) -> u128) {
    let (n, d) = (c.q(bits(w, 5, 5)), c.q(bits(w, 0, 5)));
    let out = build(2 << bit(w, 30) as u32, 32, |i| {
        let group = second(i);
        let sum: i128 = (0..4).map(|k| wide(n, 8, i * 4 + k, n_unsigned) * wide(group, 8, k, m_unsigned)).sum();
        lane(d, 32, i).wrapping_add(sum as u64)
    });
    c.set_q(bits(w, 0, 5), out);
}

/// One step of a complex multiply, on the pair of lanes at `i`.
pub(super) fn complex(e: u32, fpcr: u64, turn: u32, n: (u64, u64), m: (u64, u64), d: (u64, u64)) -> (u64, u64) {
    let minus = |a| fp::neg(e, a);
    let (n, real, imaginary) = match turn {
        0 => (n.0, m.0, m.1),
        1 => (n.1, minus(m.1), m.0),
        2 => (n.0, minus(m.0), minus(m.1)),
        _ => (n.1, m.1, minus(m.0)),
    };
    (fp::mul_add(e, fpcr, d.0, n, real), fp::mul_add(e, fpcr, d.1, n, imaginary))
}

pub(super) fn extra(c: &mut Arm64Context, w: u32, one: bool) -> Done {
    let (u, q) = (bit(w, 29), bit(w, 30));
    let (size, op) = (bits(w, 22, 2), bits(w, 11, 4));
    let e = 8 << size;
    let rd = bits(w, 0, 5);
    let (n, m, d) = (c.q(bits(w, 5, 5)), c.q(bits(w, 16, 5)), c.q(rd));
    let lanes = if one { 1 } else { (64 << q as u32) / e };
    match (u, op) {
        (true, 0 | 1) if size == 1 || size == 2 => {
            let mut out = 0;
            for i in 0..lanes {
                let a = slane(n, e, i);
                let v = accumulate_high(c, slane(d, e, i), a, slane(m, e, i), e, op == 1);
                super::put(&mut out, e, i, v);
            }
            c.set_q(rd, out);
        }
        _ if one => return Err(Illegal),
        (_, 2) if size == 2 => dot(c, w, u, u, |i| lane(m, 32, i) as u128),
        (false, 3) if size == 2 => dot(c, w, true, false, |i| lane(m, 32, i) as u128),
        (_, 4) | (false, 5) if size == 2 && q => {
            // Two rows of eight times two columns of eight.
            let (nu, mu) = if op == 5 { (true, false) } else { (u, u) };
            let out = build(4, 32, |i| {
                let (row, column) = (i / 2 * 8, i % 2 * 8);
                let sum: i128 = (0..8).map(|k| wide(n, 8, row + k, nu) * wide(m, 8, column + k, mu)).sum();
                lane(d, 32, i).wrapping_add(sum as u64)
            });
            c.set_q(rd, out);
        }
        (true, 8..=11) | (true, 12 | 14) if size != 0 && (q || size != 3) => {
            let fpcr = c.fpcr;
            let mut out = 0;
            for i in 0..lanes / 2 {
                let pair = |v| (lane(v, e, 2 * i), lane(v, e, 2 * i + 1));
                let (n, m) = (pair(n), pair(m));
                let (x, y) = if op < 12 {
                    complex(e, fpcr, op & 3, n, m, pair(d))
                } else {
                    let (a, b) = if op == 12 { (fp::neg(e, m.1), m.0) } else { (m.1, fp::neg(e, m.0)) };
                    (fp::two(Op::Add, e, fpcr, n.0, a), fp::two(Op::Add, e, fpcr, n.1, b))
                };
                super::put(&mut out, e, 2 * i, x);
                super::put(&mut out, e, 2 * i + 1, y);
            }
            c.set_q(rd, out);
        }
        _ => return Err(Illegal),
    }
    Ok(())
}

/// Add or subtract twice the product's upper half, rounded once.
pub(super) fn accumulate_high(c: &mut Arm64Context, to: i64, a: i64, b: i64, e: u32, subtract: bool) -> u64 {
    let product = 2 * a as i128 * b as i128;
    let sum = ((to as i128) << e) + if subtract { -product } else { product } + (1i128 << (e - 1));
    c.saturate(sum >> e, e, false)
}
