//! Floating point instructions on one number, and moves and conversions to and from the integer
//! registers.

use super::fp::{self, Op, Round};
use super::{bit, bits, mask, sext, Done, Illegal};
use crate::context::{cond_holds, Arm64Context};

pub(super) fn run(c: &mut Arm64Context, w: u32) -> Done {
    let (rd, rn, rm) = (bits(w, 0, 5), bits(w, 5, 5), bits(w, 16, 5));
    let kind = bits(w, 22, 2);
    let e = match kind { 0 => 32, 1 => 64, 3 => 16, _ => 0 };
    let int = if bit(w, 31) { 64 } else { 32 };
    if !bit(w, 24) && bits(w, 10, 6) == 0 && bit(w, 21) {
        return with_int(c, w, e, int);
    }
    if e == 0 {
        return Err(Illegal);
    }
    let fpcr = c.fpcr;
    let n = c.q(rn) as u64 & mask(e);
    let m = c.q(rm) as u64 & mask(e);
    if !bit(w, 24) && !bit(w, 21) {
        // Fixed point, with this many bits behind the point.
        let below = 64 - bits(w, 10, 6);
        if below > int {
            return Err(Illegal);
        }
        let unsigned = bit(w, 16);
        match bits(w, 17, 4) {
            0b0001 => {
                let value = from_gp(c.gp(rn), int, unsigned);
                c.set_q(rd, fp::from_int(e, fpcr, value, below) as u128);
            }
            0b1100 => c.set_gp(rd, fp::to_int(e, n, Round::Zero, unsigned, int, below)),
            _ => return Err(Illegal),
        }
        return Ok(());
    }
    if bit(w, 31) {
        return Err(Illegal);
    }
    let out = if bit(w, 24) {
        let a = c.q(bits(w, 10, 5)) as u64 & mask(e);
        let (negate, subtract) = (bit(w, 21), bit(w, 15));
        let a = if negate { fp::neg(e, a) } else { a };
        let n = if negate != subtract { fp::neg(e, n) } else { n };
        fp::mul_add(e, fpcr, a, n, m)
    } else {
        match bits(w, 10, 2) {
            1 => {
                c.nzcv = if cond_holds(c.nzcv, bits(w, 12, 4) as u8) { fp::flags(e, n, m) } else { (w as u64 & 15) << 28 };
                return Ok(());
            }
            2 => {
                let op = match bits(w, 12, 4) {
                    0 | 8 => Op::Mul,
                    1 => Op::Div,
                    2 => Op::Add,
                    3 => Op::Sub,
                    4 => Op::Max,
                    5 => Op::Min,
                    6 => Op::MaxNum,
                    7 => Op::MinNum,
                    _ => return Err(Illegal),
                };
                let out = fp::two(op, e, fpcr, n, m);
                if bit(w, 15) { fp::neg(e, out) } else { out }
            }
            3 => if cond_holds(c.nzcv, bits(w, 12, 4) as u8) { n } else { m },
            _ if bit(w, 12) => fp::constant(e, bits(w, 13, 8) as u64),
            _ if bit(w, 13) => {
                c.nzcv = fp::flags(e, n, if bit(w, 3) { 0 } else { m });
                return Ok(());
            }
            _ if bit(w, 14) => {
                let to = |to: u32| fp::resize(e, to, n, fpcr, Round::current(fpcr));
                let round = |how, fits| fp::round(e, fpcr, n, how, fits);
                match bits(w, 15, 6) {
                    0 => n,
                    1 => fp::abs(e, n),
                    2 => fp::neg(e, n),
                    3 => fp::sqrt(e, fpcr, n),
                    4 if e != 32 => to(32),
                    5 if e != 64 => to(64),
                    7 if e != 16 => to(16),
                    8 => round(Round::Even, None),
                    9 => round(Round::Up, None),
                    10 => round(Round::Down, None),
                    11 => round(Round::Zero, None),
                    12 => round(Round::Away, None),
                    14 | 15 => round(Round::current(fpcr), None),
                    16 if e != 16 => round(Round::Zero, Some(32)),
                    17 if e != 16 => round(Round::current(fpcr), Some(32)),
                    18 if e != 16 => round(Round::Zero, Some(64)),
                    19 if e != 16 => round(Round::current(fpcr), Some(64)),
                    _ => return Err(Illegal),
                }
            }
            _ => return Err(Illegal),
        }
    };
    c.set_q(rd, out as u128);
    Ok(())
}

fn from_gp(value: u64, int: u32, unsigned: bool) -> i128 {
    if unsigned { (value & mask(int)) as i128 } else { sext(value, int) as i128 }
}

fn with_int(c: &mut Arm64Context, w: u32, e: u32, int: u32) -> Done {
    let (rd, rn) = (bits(w, 0, 5), bits(w, 5, 5));
    let (mode, op) = (bits(w, 19, 2), bits(w, 16, 3));
    let v = c.q(rn);
    if e == 0 {
        // The upper half of a register.
        match (int, mode, op) {
            (64, 1, 6) => c.set_gp(rd, (v >> 64) as u64),
            (64, 1, 7) => c.v[rd as usize][1] = c.gp(rn),
            _ => return Err(Illegal),
        }
        return Ok(());
    }
    let n = v as u64 & mask(e);
    let how = match (mode, op) {
        (0, 4 | 5) => Round::Away,
        (0, _) => Round::Even,
        (1, _) => Round::Up,
        (2, _) => Round::Down,
        _ => Round::Zero,
    };
    match (mode, op) {
        (_, 0 | 1) | (0, 4 | 5) => c.set_gp(rd, fp::to_int(e, n, how, op & 1 != 0, int, 0)),
        (0, 2 | 3) => {
            let value = from_gp(c.gp(rn), int, op == 3);
            c.set_q(rd, fp::from_int(e, c.fpcr, value, 0) as u128);
        }
        (0, 6) if e == 16 || e == int => c.set_gp(rd, n),
        (0, 7) if e == 16 || e == int => c.set_q(rd, (c.gp(rn) & mask(e)) as u128),
        (3, 6) if e == 64 && int == 32 => {
            // JavaScript's conversion: the low 32 bits, however large the number.
            let x = f64::from_bits(n);
            let t = x.trunc();
            let out = if t.is_finite() { t.rem_euclid(4294967296.0) as u64 as u32 } else { 0 };
            let exact = x == out as i32 as f64 && n != fp::sign(64);
            c.set_gp(rd, out as u64);
            c.nzcv = (exact as u64) << 30;
        }
        _ => return Err(Illegal),
    }
    Ok(())
}
