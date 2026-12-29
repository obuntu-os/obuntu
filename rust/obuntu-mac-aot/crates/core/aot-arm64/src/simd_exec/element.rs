//! Instructions whose second operand is one lane of a register, used for every lane of the first.

use super::fp::{self, Op, Round};
use super::three::{accumulate_high, complex, dot, high_product, widen};
use super::{bit, bits, build, lane, put, slane, Done, Illegal};
use crate::context::Arm64Context;

pub(super) fn run(c: &mut Arm64Context, w: u32, one: bool) -> Done {
    let (u, q) = (bit(w, 29), bit(w, 30));
    let (size, op) = (bits(w, 22, 2), bits(w, 12, 4));
    let (h, l, m_bit) = (bits(w, 11, 1), bits(w, 21, 1), bits(w, 20, 1));
    let (rd, fpcr) = (bits(w, 0, 5), c.fpcr);
    let (n, d) = (c.q(bits(w, 5, 5)), c.q(rd));
    let float = matches!((u, op), (false, 1 | 5 | 9) | (true, 9));
    let e = if float {
        match size { 0 => 16, 2 => 32, 3 => 64, _ => return Err(Illegal) }
    } else {
        8 << size
    };
    // A 16-bit lane needs three bits to name, which leaves four for the register.
    let (index, rm) = match e {
        16 => (h << 2 | l << 1 | m_bit, bits(w, 16, 4)),
        64 => (h, bits(w, 16, 5)),
        _ => (h << 1 | l, bits(w, 16, 5)),
    };
    if e == 64 && (l != 0 || !q) && !one || !one && !float && e == 64 {
        return Err(Illegal);
    }
    let lanes = if one { 1 } else { (64 << q as u32) / e };
    let m = c.q(rm);
    let by = if e == 8 { 0 } else { lane(m, e, index) };
    if float {
        let out = build(lanes, e, |i| {
            let a = lane(n, e, i);
            match op {
                9 => fp::two(if u { Op::Mulx } else { Op::Mul }, e, fpcr, a, by),
                _ => fp::mul_add(e, fpcr, lane(d, e, i), if op == 5 { fp::neg(e, a) } else { a }, by),
            }
        });
        c.set_q(rd, out);
        return Ok(());
    }
    match (u, op) {
        // Products of halves added to singles.
        (false, 0 | 4) | (true, 8 | 12) if size == 2 && !one => {
            let index = h << 2 | l << 1 | m_bit;
            let single = |v: u64| fp::resize(16, 32, v, fpcr, Round::Even);
            let by = single(lane(c.q(bits(w, 16, 4)), 16, index));
            let lanes = 2 << q as u32;
            let from = if u { lanes } else { 0 };
            let out = build(lanes, 32, |i| {
                let a = single(lane(n, 16, from + i));
                fp::mul_add(32, fpcr, lane(d, 32, i), if op & 4 != 0 { fp::neg(32, a) } else { a }, by)
            });
            c.set_q(rd, out);
        }
        (true, 0 | 4) | (false, 8) if !one && (e == 16 || e == 32) => {
            let out = build(lanes, e, |i| {
                let product = lane(n, e, i).wrapping_mul(by);
                match op {
                    0 => lane(d, e, i).wrapping_add(product),
                    4 => lane(d, e, i).wrapping_sub(product),
                    _ => product,
                }
            });
            c.set_q(rd, out);
        }
        (_, 2 | 6 | 10) | (false, 3 | 7 | 11) if e == 16 || e == 32 => {
            let op = match op { 2 => 8, 6 => 0xa, 10 => 0xc, 3 => 9, 7 => 0xb, _ => 0xd };
            return widen(c, w, op, e, one, |_| by);
        }
        (false, 12 | 13) | (true, 13 | 15) if e == 16 || e == 32 => {
            let by = super::sext(by, e);
            let mut out = 0;
            for i in 0..lanes {
                let a = slane(n, e, i);
                let v = if u {
                    accumulate_high(c, slane(d, e, i), a, by, e, op == 15)
                } else {
                    high_product(c, a, by, 0, e, op == 13)
                };
                put(&mut out, e, i, v);
            }
            c.set_q(rd, out);
        }
        (_, 14) if size == 2 && !one => dot(c, w, u, u, |_| lane(m, 32, index) as u128),
        (false, 15) if size == 2 && !one => dot(c, w, true, false, |_| lane(m, 32, index) as u128),
        (false, 15) if size == 0 && !one => dot(c, w, false, true, |_| lane(m, 32, h << 1 | l) as u128),
        (true, 1 | 3 | 5 | 7) if !one && (e == 16 || e == 32 && q && l == 0) => {
            let (index, rm) = if e == 16 { (h << 1 | l, bits(w, 16, 5)) } else { (h, bits(w, 16, 5)) };
            let m = c.q(rm);
            let m = (lane(m, e, 2 * index), lane(m, e, 2 * index + 1));
            let mut out = 0;
            for i in 0..lanes / 2 {
                let pair = |v| (lane(v, e, 2 * i), lane(v, e, 2 * i + 1));
                let (x, y) = complex(e, fpcr, op >> 1, pair(n), m, pair(d));
                put(&mut out, e, 2 * i, x);
                put(&mut out, e, 2 * i + 1, y);
            }
            c.set_q(rd, out);
        }
        _ => return Err(Illegal),
    }
    Ok(())
}
