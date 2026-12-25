//! Instructions that combine the lanes of one register into one.

use super::fp::{self, Op};
use super::{bit, bits, lane, mask, wide, Done, Illegal};
use crate::context::Arm64Context;

/// Combine in pairs, then pairs of pairs, which is the order the results depend on.
fn reduce(v: u128, e: u32, from: u32, lanes: u32, f: &impl Fn(u64, u64) -> u64) -> u64 {
    if lanes == 1 {
        return lane(v, e, from);
    }
    let half = lanes / 2;
    f(reduce(v, e, from, half, f), reduce(v, e, from + half, half, f))
}

pub(super) fn run(c: &mut Arm64Context, w: u32) -> Done {
    let (u, q, size, op) = (bit(w, 29), bit(w, 30), bits(w, 22, 2), bits(w, 12, 5));
    let n = c.q(bits(w, 5, 5));
    let fpcr = c.fpcr;
    let out = if matches!(op, 0xc | 0xf) {
        let e = if u { 32 } else { 16 };
        if size & 1 != 0 || u && !q {
            return Err(Illegal);
        }
        let op = match (op, size) {
            (0xc, 0) => Op::MaxNum,
            (0xc, _) => Op::MinNum,
            (_, 0) => Op::Max,
            _ => Op::Min,
        };
        reduce(n, e, 0, (64 << q as u32) / e, &|a, b| fp::two(op, e, fpcr, a, b))
    } else {
        let e = 8 << size;
        if size == 3 || size == 2 && !q {
            return Err(Illegal);
        }
        let all = (0..(64 << q as u32) / e).map(|i| wide(n, e, i, u));
        match op {
            3 => all.sum::<i128>() as u64 & mask(2 * e),
            0xa => all.max().unwrap() as u64 & mask(e),
            0x1a => all.min().unwrap() as u64 & mask(e),
            0x1b if !u => all.sum::<i128>() as u64 & mask(e),
            _ => return Err(Illegal),
        }
    };
    c.set_q(bits(w, 0, 5), out as u128);
    Ok(())
}

pub(super) fn pair(c: &mut Arm64Context, w: u32) -> Done {
    let (u, size, op) = (bit(w, 29), bits(w, 22, 2), bits(w, 12, 5));
    let n = c.q(bits(w, 5, 5));
    let out = if op == 0x1b && !u && size == 3 {
        (n as u64).wrapping_add((n >> 64) as u64)
    } else {
        let e = match (u, size & 1) { (true, s) => 32 << s, (false, 0) => 16, _ => return Err(Illegal) };
        let op = match (op, size >> 1) {
            (0xc, 0) => Op::MaxNum,
            (0xc, _) => Op::MinNum,
            (0xd, 0) => Op::Add,
            (0xf, 0) => Op::Max,
            (0xf, _) => Op::Min,
            _ => return Err(Illegal),
        };
        fp::two(op, e, c.fpcr, lane(n, e, 0), lane(n, e, 1))
    };
    c.set_q(bits(w, 0, 5), out as u128);
    Ok(())
}
