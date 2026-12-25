//! Instructions on one register of lanes, copies, constants and rearranging.

use super::fp::{self, Round};
use super::{bit, bits, build, lane, mask, put, sext, slane, wide, Done, Illegal};
use crate::context::Arm64Context;
use std::cmp::Ordering::{Equal, Greater, Less};

/// `half`: the encoding for half-precision numbers.
pub(super) fn two(c: &mut Arm64Context, w: u32, one: bool, half: bool) -> Done {
    let (u, q, size, op) = (bit(w, 29), bit(w, 30), bits(w, 22, 2), bits(w, 12, 5));
    let rd = bits(w, 0, 5);
    let (n, d) = (c.q(bits(w, 5, 5)), c.q(rd));
    let is_float = half || matches!(op, 0xc..=0xf | 0x16..=0x1f);
    if is_float {
        return float(c, w, one, half);
    }
    let e = 8 << size;
    let lanes = if one { 1 } else { (64 << q as u32) / e };
    let same_lanes = matches!(op, 3 | 4 | 7..=0xb);
    if same_lanes && (one && e != 64 && !matches!(op, 3 | 7) || !one && !q && e == 64) {
        return Err(Illegal);
    }
    if one && !same_lanes && !matches!(op, 0x12 | 0x14) {
        return Err(Illegal);
    }
    let ones = |yes: bool| if yes { u64::MAX } else { 0 };
    let mut out = 0;
    match op {
        // Turn the order of the lanes around within larger ones.
        0 | 1 => {
            let group = match (op, u) { (0, false) => 64, (0, true) => 32, (1, false) => 16, _ => return Err(Illegal) };
            if e >= group {
                return Err(Illegal);
            }
            let last = group / e - 1;
            out = build(lanes, e, |i| lane(n, e, i ^ last));
        }
        2 | 6 if e != 64 => {
            out = build(lanes / 2, 2 * e, |i| {
                let sum = (wide(n, e, 2 * i, u) + wide(n, e, 2 * i + 1, u)) as u64;
                if op == 6 { lane(d, 2 * e, i).wrapping_add(sum) } else { sum }
            });
        }
        3 => {
            for i in 0..lanes {
                // Signed plus unsigned, or the other way around.
                let v = c.saturate(wide(d, e, i, u) + wide(n, e, i, !u), e, u);
                put(&mut out, e, i, v);
            }
        }
        4 if e != 64 => {
            out = build(lanes, e, |i| {
                let v = lane(n, e, i);
                let zeros = |v: u64| v.leading_zeros() - (64 - e);
                if u { zeros(v) as u64 } else { zeros((v ^ v << 1) & mask(e) | 1) as u64 }
            });
        }
        5 => {
            out = match (u, size) {
                (false, 0) => build(lanes, 8, |i| lane(n, 8, i).count_ones() as u64),
                (true, 0) => !n,
                (true, 1) => build(8 << q as u32, 8, |i| (lane(n, 8, i) as u8).reverse_bits() as u64),
                _ => return Err(Illegal),
            };
            if !q {
                out = out as u64 as u128;
            }
        }
        7 => {
            for i in 0..lanes {
                let v = slane(n, e, i) as i128;
                let v = c.saturate(if u { -v } else { v.abs() }, e, false);
                put(&mut out, e, i, v);
            }
        }
        8 => out = build(lanes, e, |i| ones(if u { slane(n, e, i) >= 0 } else { slane(n, e, i) > 0 })),
        9 => out = build(lanes, e, |i| ones(if u { slane(n, e, i) <= 0 } else { slane(n, e, i) == 0 })),
        0xa if !u => out = build(lanes, e, |i| ones(slane(n, e, i) < 0)),
        0xb => {
            out = build(lanes, e, |i| {
                let v = slane(n, e, i);
                (if u { v.wrapping_neg() } else { v.wrapping_abs() }) as u64
            });
        }
        0x12 | 0x14 if e != 64 => {
            if one && op == 0x12 && !u {
                return Err(Illegal);
            }
            for i in 0..if one { 1 } else { 64 / e } {
                let v = match (op, u) {
                    (0x12, false) => lane(n, 2 * e, i),
                    (0x12, true) => c.saturate(slane(n, 2 * e, i) as i128, e, true),
                    _ => c.saturate(wide(n, 2 * e, i, u), e, u),
                };
                put(&mut out, e, i, v);
            }
            if q && !one {
                out = out << 64 | d as u64 as u128;
            }
        }
        0x13 if u && e != 64 => {
            let lanes = 64 / e;
            let from = if q { lanes } else { 0 };
            out = build(lanes, 2 * e, |i| lane(n, e, from + i) << e);
        }
        _ => return Err(Illegal),
    }
    c.set_q(rd, out);
    Ok(())
}

fn float(c: &mut Arm64Context, w: u32, one: bool, half: bool) -> Done {
    let (u, q, op, a) = (bit(w, 29), bit(w, 30), bits(w, 12, 5), bit(w, 23));
    let double = bit(w, 22) && !half;
    let (rd, fpcr) = (bits(w, 0, 5), c.fpcr);
    let (n, d) = (c.q(bits(w, 5, 5)), c.q(rd));
    if op == 0x16 || op == 0x17 {
        if half || a {
            return Err(Illegal);
        }
        // To numbers of half the size and back; the smaller ones fill half a register.
        let small = if double { 32 } else { 16 };
        let lanes = 64 / small;
        if op == 0x17 {
            if one || u {
                return Err(Illegal);
            }
            let from = if q { lanes } else { 0 };
            let out = build(lanes, 2 * small, |i| fp::resize(small, 2 * small, lane(n, small, from + i), fpcr, Round::Even));
            c.set_q(rd, out);
            return Ok(());
        }
        if u && !double || one && !u {
            return Err(Illegal);
        }
        let how = if u { Round::Odd } else { Round::current(fpcr) };
        let lanes = if one { 1 } else { lanes };
        let out = build(lanes, small, |i| fp::resize(2 * small, small, lane(n, 2 * small, i), fpcr, how));
        c.set_q(rd, if q && !one { out << 64 | d as u64 as u128 } else { out });
        return Ok(());
    }
    let e = if half { 16 } else if double { 64 } else { 32 };
    if !one && !q && e == 64 {
        return Err(Illegal);
    }
    let alone = matches!((op, a), (0xc..=0xe, true) | (0x1a | 0x1b, _) | (0x1c, false) | (0x1d, _)) || (u, a, op) == (false, true, 0x1f);
    if one && !alone {
        return Err(Illegal);
    }
    let ones = |yes: bool| if yes { u64::MAX } else { 0 };
    let current = Round::current(fpcr);
    let f: &dyn Fn(u64) -> u64 = match (a, op, u) {
        (true, 0xc, false) => &|v| ones(fp::compare(e, v, 0) == Some(Greater)),
        (true, 0xc, true) => &|v| ones(matches!(fp::compare(e, v, 0), Some(Greater | Equal))),
        (true, 0xd, false) => &|v| ones(fp::compare(e, v, 0) == Some(Equal)),
        (true, 0xd, true) => &|v| ones(matches!(fp::compare(e, v, 0), Some(Less | Equal))),
        (true, 0xe, false) => &|v| ones(fp::compare(e, v, 0) == Some(Less)),
        (true, 0xf, false) => &|v| fp::abs(e, v),
        (true, 0xf, true) => &|v| fp::neg(e, v),
        (false, 0x18, _) => &|v| fp::round(e, fpcr, v, if u { Round::Away } else { Round::Even }, None),
        (true, 0x18, false) => &|v| fp::round(e, fpcr, v, Round::Up, None),
        (false, 0x19, _) => &|v| fp::round(e, fpcr, v, if u { current } else { Round::Down }, None),
        (true, 0x19, _) => &|v| fp::round(e, fpcr, v, if u { current } else { Round::Zero }, None),
        (false, 0x1a, _) => &|v| fp::to_int(e, v, Round::Even, u, e, 0),
        (true, 0x1a, _) => &|v| fp::to_int(e, v, Round::Up, u, e, 0),
        (false, 0x1b, _) => &|v| fp::to_int(e, v, Round::Down, u, e, 0),
        (true, 0x1b, _) => &|v| fp::to_int(e, v, Round::Zero, u, e, 0),
        (false, 0x1c, _) => &|v| fp::to_int(e, v, Round::Away, u, e, 0),
        (true, 0x1c, false) if e == 32 => &fp::reciprocal_fixed,
        (true, 0x1c, true) if e == 32 => &fp::root_reciprocal_fixed,
        (false, 0x1d, _) => &|v| fp::from_int(e, fpcr, if u { v as i128 } else { sext(v, e) as i128 }, 0),
        (true, 0x1d, false) => &|v| fp::reciprocal(e, fpcr, v),
        (true, 0x1d, true) => &|v| fp::root_reciprocal(e, fpcr, v),
        (false, 0x1e, _) if !half => &|v| fp::round(e, fpcr, v, if u { current } else { Round::Zero }, Some(32)),
        (false, 0x1f, _) if !half => &|v| fp::round(e, fpcr, v, if u { current } else { Round::Zero }, Some(64)),
        (true, 0x1f, true) => &|v| fp::sqrt(e, fpcr, v),
        (true, 0x1f, false) if one => &|v| fp::reciprocal_exponent(e, fpcr, v),
        _ => return Err(Illegal),
    };
    let lanes = if one { 1 } else { (64 << q as u32) / e };
    c.set_q(rd, build(lanes, e, |i| f(lane(n, e, i))));
    Ok(())
}

/// A constant in every lane, or combined with what is there.
pub(super) fn constant(c: &mut Arm64Context, w: u32) -> Done {
    let (q, op, mode) = (bit(w, 30), bit(w, 29), bits(w, 12, 4));
    let imm = (bits(w, 16, 3) << 5 | bits(w, 5, 5)) as u64;
    let all = |v: u64, e: u32| u64::MAX / mask(e) * v;
    let rd = bits(w, 0, 5);
    if bit(w, 11) && !(mode == 15 && !op) {
        return Err(Illegal);
    }
    let v = match (mode, op) {
        (0..=7, _) => all(imm << (8 * (mode >> 1)), 32),
        (8..=11, _) => all(imm << (8 * (mode >> 1 & 1)), 16),
        (12, _) => all(imm << 8 | 0xff, 32),
        (13, _) => all(imm << 16 | 0xffff, 32),
        (14, false) => all(imm, 8),
        (14, true) => (0..8).filter(|i| imm >> i & 1 != 0).fold(0, |v, i| v | 0xff << (8 * i)),
        (_, false) if bit(w, 11) => all(fp::constant(16, imm), 16),
        (_, false) => all(fp::constant(32, imm), 32),
        (_, true) if q => fp::constant(64, imm),
        _ => return Err(Illegal),
    };
    let old = c.v[rd as usize];
    let combine = mode < 12 && mode & 1 != 0;
    let f = |old: u64| match (combine, op) {
        (true, false) => old | v,
        (true, true) => old & !v,
        (false, true) if mode < 14 => !v,
        _ => v,
    };
    c.v[rd as usize] = [f(old[0]), if q { f(old[1]) } else { 0 }];
    Ok(())
}

/// Copies, table lookups, `ext` and interleaving: no arithmetic.
pub(super) fn arrange(c: &mut Arm64Context, w: u32, one: bool) -> Done {
    let (q, op) = (bit(w, 30), bit(w, 29));
    let (rd, rn, rm) = (bits(w, 0, 5), bits(w, 5, 5), bits(w, 16, 5));
    let n = c.q(rn);
    let bytes = 8 << q as u32;
    if bit(w, 10) && bits(w, 21, 3) == 0 {
        // The lowest bit that is set gives the size of the lanes, those above it name one.
        let (which, how) = (bits(w, 16, 5), bits(w, 11, 4));
        let size = which.trailing_zeros();
        if size > 3 {
            return Err(Illegal);
        }
        let (e, index) = (8 << size, which >> (size + 1));
        let with = |d: u128, v: u64| d & !((mask(e) as u128) << (e * index)) | (v as u128) << (e * index);
        let lanes = 8 * bytes / e;
        match (one, op, how) {
            (true, false, 0) => c.set_q(rd, lane(n, e, index) as u128),
            (true, ..) => return Err(Illegal),
            (_, false, 0) if q || e != 64 => c.set_q(rd, build(lanes, e, |_| lane(n, e, index))),
            (_, false, 1) if q || e != 64 => c.set_q(rd, build(lanes, e, |_| c.gp(rn))),
            (_, false, 3) if q => c.set_q(rd, with(c.q(rd), c.gp(rn) & mask(e))),
            (_, false, 5) if e < 32 << q as u32 => {
                let v = slane(n, e, index) as u64;
                c.set_gp(rd, if q { v } else { v as u32 as u64 });
            }
            (_, false, 7) if q == (e == 64) => c.set_gp(rd, lane(n, e, index)),
            (_, true, _) if q => c.set_q(rd, with(c.q(rd), lane(n, e, how >> size))),
            _ => return Err(Illegal),
        }
        return Ok(());
    }
    if one || bit(w, 10) {
        return Err(Illegal);
    }
    let m = c.q(rm);
    if op {
        let from = bits(w, 11, 4);
        if bits(w, 22, 2) != 0 || from >= bytes {
            return Err(Illegal);
        }
        let byte = |i: u32| if i < bytes { lane(n, 8, i) } else { lane(m, 8, i - bytes) };
        c.set_q(rd, build(bytes, 8, |i| byte(from + i)));
        return Ok(());
    }
    if !bit(w, 11) {
        if bits(w, 22, 2) != 0 {
            return Err(Illegal);
        }
        let (tables, keep) = (bits(w, 13, 2) + 1, bit(w, 12));
        let d = c.q(rd);
        let out = build(bytes, 8, |i| {
            let at = lane(m, 8, i) as u32;
            if at < 16 * tables {
                lane(c.q(rn + at / 16), 8, at % 16)
            } else if keep {
                lane(d, 8, i)
            } else {
                0
            }
        });
        c.set_q(rd, out);
        return Ok(());
    }
    let e = 8 << bits(w, 22, 2);
    if e == 64 && !q {
        return Err(Illegal);
    }
    let lanes = 8 * bytes / e;
    let (kind, second) = (bits(w, 12, 2), bits(w, 14, 1));
    let out = build(lanes, e, |i| match kind {
        // Every other lane of both, as one row.
        1 => {
            let at = 2 * i + second;
            if at < lanes { lane(n, e, at) } else { lane(m, e, at - lanes) }
        }
        2 => lane(if i & 1 == 0 { n } else { m }, e, i & !1 | second),
        _ => lane(if i & 1 == 0 { n } else { m }, e, i / 2 + second * lanes / 2),
    });
    if kind == 0 {
        return Err(Illegal);
    }
    c.set_q(rd, out);
    Ok(())
}
