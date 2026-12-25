//! Shifts by a constant, and conversions with a constant number of bits behind the point.

use super::fp::{self, Round};
use super::{bit, bits, build, lane, mask, put, wide, Done, Illegal};
use crate::context::Arm64Context;

pub(super) fn run(c: &mut Arm64Context, w: u32, one: bool) -> Done {
    let (u, q) = (bit(w, 29), bit(w, 30));
    let (amount, op) = (bits(w, 16, 7), bits(w, 11, 5));
    let e = 8 << (31 - (amount >> 3).leading_zeros());
    let (left, right) = (amount - e, 2 * e - amount);
    let (rd, fpcr) = (bits(w, 0, 5), c.fpcr);
    let (n, d) = (c.q(bits(w, 5, 5)), c.q(rd));
    let narrow = (0x10..=0x13).contains(&op);
    if one && !(e == 64 || narrow || matches!(op, 0xc | 0xe | 0x1c | 0x1f)) || one && matches!(op, 0x14) {
        return Err(Illegal);
    }
    if e == 64 && (narrow || op == 0x14 || !one && !q) {
        return Err(Illegal);
    }
    let lanes = if one { 1 } else { (64 << q as u32) / e };
    let mut out = 0;
    match op {
        0 | 2 | 4 | 6 => {
            for i in 0..lanes {
                let v = wide(n, e, i, u) + if op & 4 != 0 { 1 << (right - 1) } else { 0 };
                let v = (v >> right) as u64;
                put(&mut out, e, i, if op & 2 != 0 { v.wrapping_add(lane(d, e, i)) } else { v });
            }
        }
        8 if u => {
            let keep = !((mask(e) as u128 >> right) as u64);
            out = build(lanes, e, |i| lane(d, e, i) & keep | (lane(n, e, i) as u128 >> right) as u64);
        }
        0xa => {
            let keep = if u { !(mask(e) << left) } else { 0 };
            out = build(lanes, e, |i| lane(d, e, i) & keep | lane(n, e, i) << left);
        }
        0xc if !u => return Err(Illegal),
        0xc | 0xe => {
            for i in 0..lanes {
                // The first takes signed numbers and gives unsigned ones.
                let v = wide(n, e, i, u && op == 0xe) << left;
                let v = c.saturate(v, e, u);
                put(&mut out, e, i, v);
            }
        }
        0x10..=0x13 => {
            let round = if op & 1 != 0 { 1i128 << (right - 1) } else { 0 };
            let plain = op < 0x12 && !u;
            if one && plain {
                return Err(Illegal);
            }
            let lanes = if one { 1 } else { 64 / e };
            for i in 0..lanes {
                let v = (wide(n, 2 * e, i, plain || u && op >= 0x12) + round) >> right;
                let v = if plain { v as u64 } else { c.saturate(v, e, u) };
                put(&mut out, e, i, v);
            }
            if q && !one {
                out = out << 64 | d as u64 as u128;
            }
        }
        0x14 => {
            let lanes = 64 / e;
            let from = if q { lanes } else { 0 };
            out = build(lanes, 2 * e, |i| (wide(n, e, from + i, u) << left) as u64);
        }
        0x1c if e > 8 => out = build(lanes, e, |i| fp::from_int(e, fpcr, wide(n, e, i, u), right)),
        0x1f if e > 8 => out = build(lanes, e, |i| fp::to_int(e, lane(n, e, i), Round::Zero, u, e, right)),
        _ => return Err(Illegal),
    }
    c.set_q(rd, out);
    Ok(())
}
