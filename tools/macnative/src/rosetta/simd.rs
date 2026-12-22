//! A64 floating point and Advanced SIMD (NEON): scalar FP data processing and
//! conversions, vector integer/FP arithmetic, shifts, narrowing/widening, permutes,
//! table lookups, across-lane reductions, indexed-element forms, dot products,
//! complex arithmetic (FCMLA/FCADD), structure loads/stores (LD1-LD4/ST1-ST4,
//! single lanes, LDnR), and the crypto extensions apps use: AES, SHA-1, SHA-256,
//! SHA-512, SHA-3 (EOR3/RAX1/XAR/BCAX) and PMULL.

use super::cpu::*;
use super::fp::{self, Op2, Rm};
use super::interp::{bit, bits, rd, sext, wr, Flow};

const QC: u64 = 1 << 27;

#[inline]
fn m(es: u32) -> u64 {
    if es >= 64 { u64::MAX } else { (1u64 << es) - 1 }
}
#[inline]
pub fn get(v: u128, i: usize, es: u32) -> u64 {
    ((v >> (i as u32 * es)) as u64) & m(es)
}
#[inline]
pub fn put(v: &mut u128, i: usize, es: u32, x: u64) {
    let mm = (m(es) as u128) << (i as u32 * es);
    *v = (*v & !mm) | (((x & m(es)) as u128) << (i as u32 * es));
}
#[inline]
fn sx(x: u64, es: u32) -> i64 {
    sext(x & m(es), es)
}
fn lanes(q: u32, es: u32) -> usize {
    ((if q == 1 { 128 } else { 64 }) / es) as usize
}
fn fin(v: u128, q: u32) -> u128 {
    if q == 1 { v } else { v & (u64::MAX as u128) }
}

// ---- saturation helpers (set FPSR.QC)

fn sat_s(cpu: &mut Cpu, v: i128, es: u32) -> u64 {
    let hi = (1i128 << (es - 1)) - 1;
    let lo = -(1i128 << (es - 1));
    if v > hi {
        cpu.fpsr |= QC;
        hi as u64 & m(es)
    } else if v < lo {
        cpu.fpsr |= QC;
        lo as u64 & m(es)
    } else {
        v as u64 & m(es)
    }
}
fn sat_u(cpu: &mut Cpu, v: i128, es: u32) -> u64 {
    let hi = if es == 64 { u64::MAX as i128 } else { (1i128 << es) - 1 };
    if v > hi {
        cpu.fpsr |= QC;
        hi as u64
    } else if v < 0 {
        cpu.fpsr |= QC;
        0
    } else {
        v as u64
    }
}

/// Shift by a signed register amount (SSHL/USHL family), with optional rounding
/// and saturation. Returns the element.
fn reg_shift(cpu: &mut Cpu, a: u64, sh: u64, es: u32, unsigned: bool, round: bool, saturate: bool) -> u64 {
    let s = sh as u8 as i8 as i32;
    let v: i128 = if unsigned { (a & m(es)) as i128 } else { sx(a, es) as i128 };
    let r: i128 = if s >= 0 {
        if s >= 128 { 0 } else if v == 0 { 0 } else if s as u32 >= 100 { if v < 0 { i128::MIN } else { i128::MAX } } else { v << s }
    } else {
        let n = (-s) as u32;
        if round {
            let rc = if n >= 127 { 0 } else { 1i128 << (n - 1) };
            if n >= 127 { 0 } else { (v + rc) >> n }
        } else if n >= 127 {
            if v < 0 { -1 } else { 0 }
        } else {
            v >> n
        }
    };
    if saturate {
        // a left shift that overflowed i128 still saturates by sign
        let r = if s > 0 && s < 100 && (r >> s) != v { if v < 0 { i128::MIN } else { i128::MAX } } else { r };
        if unsigned { sat_u(cpu, r, es) } else { sat_s(cpu, r, es) }
    } else {
        r as u64 & m(es)
    }
}

fn poly_mul(a: u64, b: u64, bits_: u32) -> u128 {
    let mut r = 0u128;
    for i in 0..bits_ {
        if (b >> i) & 1 != 0 {
            r ^= (a as u128) << i;
        }
    }
    r
}

/// Expand an Advanced SIMD modified immediate (AdvSIMDExpandImm).
fn expand_imm(op: u32, cmode: u32, imm8: u64) -> u64 {
    match cmode >> 1 {
        0 => imm8 | imm8 << 32,
        1 => (imm8 << 8) | (imm8 << 40),
        2 => (imm8 << 16) | (imm8 << 48),
        3 => (imm8 << 24) | (imm8 << 56),
        4 => {
            let h = imm8;
            h | h << 16 | h << 32 | h << 48
        }
        5 => {
            let h = imm8 << 8;
            h | h << 16 | h << 32 | h << 48
        }
        6 => {
            let w = if cmode & 1 == 0 { (imm8 << 8) | 0xff } else { (imm8 << 16) | 0xffff };
            w | w << 32
        }
        _ => {
            if cmode & 1 == 0 && op == 0 {
                let b = imm8;
                b * 0x0101_0101_0101_0101
            } else if cmode & 1 == 0 {
                let mut r = 0u64;
                for k in 0..8 {
                    if (imm8 >> k) & 1 != 0 {
                        r |= 0xff << (8 * k);
                    }
                }
                r
            } else if op == 0 {
                let s = fp::expand_imm(32, imm8 as u32);
                s | s << 32
            } else {
                fp::expand_imm(64, imm8 as u32)
            }
        }
    }
}

// ------------------------------------------------------------------ dispatch

pub fn exec(cpu: &mut Cpu, i: u32) -> Flow {
    if i & 0xff3e_0c00 == 0x4e28_0800 {
        return aes(cpu, i);
    }
    if i & 0xff20_8c00 == 0x5e00_0000 {
        return sha_3reg(cpu, i);
    }
    if i & 0xff3e_0c00 == 0x5e28_0800 {
        return sha_2reg(cpu, i);
    }
    if i >> 24 == 0xce {
        return crypto_ce(cpu, i);
    }
    let b31 = bit(i, 31);
    let b30 = bit(i, 30);
    let b2824 = bits(i, 28, 24);
    if bit(i, 28) == 1 && b30 == 0 {
        if b2824 == 0b11111 {
            return fp_dp3(cpu, i);
        }
        if b2824 == 0b11110 {
            return fp_scalar(cpu, i);
        }
        return Flow::Udf(i);
    }
    if b31 == 0 && b30 == 1 && b2824 == 0b11110 {
        return scalar_simd(cpu, i);
    }
    if b31 == 0 && b30 == 1 && b2824 == 0b11111 {
        return if bit(i, 10) == 1 { shift_imm(cpu, i, true) } else { indexed(cpu, i, true) };
    }
    if b31 == 0 && b2824 == 0b01110 {
        return vector(cpu, i);
    }
    if b31 == 0 && b2824 == 0b01111 {
        if bit(i, 10) == 1 {
            return if bits(i, 22, 19) == 0 { mod_imm(cpu, i) } else { shift_imm(cpu, i, false) };
        }
        return indexed(cpu, i, false);
    }
    Flow::Udf(i)
}

// ------------------------------------------------------------------ scalar floating point

fn ftype(t: u32) -> Option<u32> {
    match t {
        0 => Some(32),
        1 => Some(64),
        3 => Some(16),
        _ => None,
    }
}
fn fget(cpu: &Cpu, r: u32, sz: u32) -> u64 {
    cpu.v[r as usize][0] & m(sz)
}
fn fset(cpu: &mut Cpu, r: u32, sz: u32, v: u64) {
    cpu.v[r as usize] = [v & m(sz), 0];
}

fn fp_scalar(cpu: &mut Cpu, i: u32) -> Flow {
    let rd_ = bits(i, 4, 0);
    let rn = bits(i, 9, 5);
    let rm = bits(i, 20, 16);
    let ty = bits(i, 23, 22);
    let fpcr = cpu.fpcr;
    if bit(i, 21) == 0 {
        return fp_fixed(cpu, i);
    }
    if bits(i, 15, 10) == 0 {
        return fp_int(cpu, i);
    }
    if bit(i, 31) != 0 || bit(i, 29) != 0 {
        return Flow::Udf(i);
    }
    let Some(sz) = ftype(ty) else { return Flow::Udf(i) };
    if bits(i, 14, 10) == 0b10000 {
        // data processing, one source
        let opc = bits(i, 20, 15);
        let a = fget(cpu, rn, sz);
        let r = match opc {
            0 => a,
            1 => a & !fp::sign_bit(sz),
            2 => a ^ fp::sign_bit(sz),
            3 => fp::sqrt(sz, a, fpcr),
            4 | 5 | 7 => {
                let to = match opc & 3 {
                    0 => 32,
                    1 => 64,
                    _ => 16,
                };
                if to == sz {
                    return Flow::Udf(i);
                }
                let r = fp::cvt(sz, to, a, fpcr);
                fset(cpu, rd_, to, r);
                return Flow::Next;
            }
            8 => fp::round_int(sz, a, Rm::N, false, fpcr),
            9 => fp::round_int(sz, a, Rm::P, false, fpcr),
            10 => fp::round_int(sz, a, Rm::M, false, fpcr),
            11 => fp::round_int(sz, a, Rm::Z, false, fpcr),
            12 => fp::round_int(sz, a, Rm::A, false, fpcr),
            14 => fp::round_int(sz, a, fp::fpcr_rm(fpcr), true, fpcr),
            15 => fp::round_int(sz, a, fp::fpcr_rm(fpcr), false, fpcr),
            16 => fp::round_int_bounded(sz, a, Rm::Z, 32, fpcr),
            17 => fp::round_int_bounded(sz, a, fp::fpcr_rm(fpcr), 32, fpcr),
            18 => fp::round_int_bounded(sz, a, Rm::Z, 64, fpcr),
            19 => fp::round_int_bounded(sz, a, fp::fpcr_rm(fpcr), 64, fpcr),
            _ => return Flow::Udf(i),
        };
        fset(cpu, rd_, sz, r);
        return Flow::Next;
    }
    if bits(i, 13, 10) == 0b1000 {
        // compare
        let a = fget(cpu, rn, sz);
        let b = if bit(i, 3) == 1 { 0 } else { fget(cpu, rm, sz) };
        cpu.nzcv = fp::compare(sz, a, b, bit(i, 4) == 1);
        return Flow::Next;
    }
    if bits(i, 12, 10) == 0b100 {
        // FMOV immediate
        fset(cpu, rd_, sz, fp::expand_imm(sz, bits(i, 20, 13)));
        return Flow::Next;
    }
    match bits(i, 11, 10) {
        0b01 => {
            // FCCMP / FCCMPE
            if cpu.cond(bits(i, 15, 12)) {
                cpu.nzcv = fp::compare(sz, fget(cpu, rn, sz), fget(cpu, rm, sz), bit(i, 4) == 1);
            } else {
                cpu.nzcv = (bits(i, 3, 0) as u64) << 28;
            }
        }
        0b10 => {
            let a = fget(cpu, rn, sz);
            let b = fget(cpu, rm, sz);
            let op = match bits(i, 15, 12) {
                0 => Op2::Mul,
                1 => Op2::Div,
                2 => Op2::Add,
                3 => Op2::Sub,
                4 => Op2::Max,
                5 => Op2::Min,
                6 => Op2::MaxNm,
                7 => Op2::MinNm,
                8 => Op2::Nmul,
                _ => return Flow::Udf(i),
            };
            let r = fp::op2(op, sz, a, b, fpcr);
            fset(cpu, rd_, sz, r);
        }
        _ => {
            // FCSEL
            let r = if cpu.cond(bits(i, 15, 12)) { fget(cpu, rn, sz) } else { fget(cpu, rm, sz) };
            fset(cpu, rd_, sz, r);
        }
    }
    Flow::Next
}

fn fp_dp3(cpu: &mut Cpu, i: u32) -> Flow {
    let Some(sz) = ftype(bits(i, 23, 22)) else { return Flow::Udf(i) };
    let (rd_, rn, rm, ra) = (bits(i, 4, 0), bits(i, 9, 5), bits(i, 20, 16), bits(i, 14, 10));
    let o1 = bit(i, 21);
    let o0 = bit(i, 15);
    let sb = fp::sign_bit(sz);
    let mut a = fget(cpu, ra, sz);
    let mut n = fget(cpu, rn, sz);
    let mm = fget(cpu, rm, sz);
    // FMADD: a + n*m; FMSUB: a - n*m; FNMADD: -a - n*m; FNMSUB: -a + n*m
    // FPNeg flips the sign of NaNs too
    if o0 != o1 {
        n ^= sb;
    }
    if o1 == 1 {
        a ^= sb;
    }
    let r = fp::fma(sz, a, n, mm, cpu.fpcr);
    fset(cpu, rd_, sz, r);
    Flow::Next
}

fn fp_int(cpu: &mut Cpu, i: u32) -> Flow {
    let sf = bit(i, 31);
    let ty = bits(i, 23, 22);
    let rmode = bits(i, 20, 19);
    let opc = bits(i, 18, 16);
    let rd_ = bits(i, 4, 0);
    let rn = bits(i, 9, 5);
    let isz = if sf == 1 { 64 } else { 32 };
    let fpcr = cpu.fpcr;
    if bit(i, 29) != 0 {
        return Flow::Udf(i);
    }
    // FMOV between general and vector registers
    if opc == 6 || opc == 7 {
        if rmode == 0b11 && opc == 6 && sf == 0 && ty == 1 {
            // FJCVTZS
            let (r, exact) = fp::fjcvtzs(fget(cpu, rn, 64));
            cpu.setr(rd_, r as u64);
            cpu.nzcv = if exact { Z } else { 0 };
            return Flow::Next;
        }
        if rmode == 1 && ty == 2 && sf == 1 {
            // FMOV Xd, Vn.D[1] / FMOV Vd.D[1], Xn
            if opc == 6 {
                cpu.setr(rd_, cpu.v[rn as usize][1]);
            } else {
                cpu.v[rd_ as usize][1] = cpu.xr(rn);
            }
            return Flow::Next;
        }
        if rmode != 0 {
            return Flow::Udf(i);
        }
        let Some(fsz) = ftype(ty) else { return Flow::Udf(i) };
        if fsz == 64 && sf == 0 || fsz == 32 && sf == 1 {
            return Flow::Udf(i);
        }
        if opc == 6 {
            cpu.setr(rd_, fget(cpu, rn, fsz));
        } else {
            fset(cpu, rd_, fsz, cpu.xr(rn));
        }
        return Flow::Next;
    }
    let Some(fsz) = ftype(ty) else { return Flow::Udf(i) };
    match (rmode, opc) {
        (_, 0) | (_, 1) if opc < 2 => {
            let rm = match rmode {
                0 => Rm::N,
                1 => Rm::P,
                2 => Rm::M,
                _ => Rm::Z,
            };
            let r = fp::to_int(fsz, fget(cpu, rn, fsz), rm, opc == 0, isz, 0);
            cpu.setr(rd_, r);
        }
        (0, 2) | (0, 3) => {
            let r = fp::from_int(fsz, cpu.xr(rn), opc == 2, isz, 0, fpcr);
            fset(cpu, rd_, fsz, r);
        }
        (0, 4) | (0, 5) => {
            let r = fp::to_int(fsz, fget(cpu, rn, fsz), Rm::A, opc == 4, isz, 0);
            cpu.setr(rd_, r);
        }
        _ => return Flow::Udf(i),
    }
    Flow::Next
}

fn fp_fixed(cpu: &mut Cpu, i: u32) -> Flow {
    let sf = bit(i, 31);
    let Some(fsz) = ftype(bits(i, 23, 22)) else { return Flow::Udf(i) };
    let rmode = bits(i, 20, 19);
    let opc = bits(i, 18, 16);
    let scale = bits(i, 15, 10);
    let rd_ = bits(i, 4, 0);
    let rn = bits(i, 9, 5);
    let isz = if sf == 1 { 64 } else { 32 };
    if sf == 0 && scale < 32 {
        return Flow::Udf(i);
    }
    let fbits = 64 - scale;
    match (rmode, opc) {
        (3, 0) | (3, 1) => {
            let r = fp::to_int(fsz, fget(cpu, rn, fsz), Rm::Z, opc == 0, isz, fbits);
            cpu.setr(rd_, r);
        }
        (0, 2) | (0, 3) => {
            let r = fp::from_int(fsz, cpu.xr(rn), opc == 2, isz, fbits, cpu.fpcr);
            fset(cpu, rd_, fsz, r);
        }
        _ => return Flow::Udf(i),
    }
    Flow::Next
}

// ------------------------------------------------------------------ FP element ops shared by vector/scalar forms

/// Three-same FP op (opcode = the 5-bit opcode 11xxx, a = size<1> / the "a" bit,
/// u = U bit). Non-pairwise forms only. Returns None for unallocated.
fn fp3(u: u32, a: u32, opc: u32, es: u32, x: u64, y: u64, d: u64, fpcr: u64) -> Option<u64> {
    let r = match (u, a, opc & 7) {
        (0, 0, 0) => fp::op2(Op2::MaxNm, es, x, y, fpcr),
        (0, 0, 1) => fp::fma(es, d, x, y, fpcr),
        (0, 0, 2) => fp::op2(Op2::Add, es, x, y, fpcr),
        (0, 0, 3) => fp::op2(Op2::Mulx, es, x, y, fpcr),
        (0, 0, 4) => fp::cmp_mask(es, x, y, 0),
        (0, 0, 6) => fp::op2(Op2::Max, es, x, y, fpcr),
        (0, 0, 7) => fp::op2(Op2::Recps, es, x, y, fpcr),
        (0, 1, 0) => fp::op2(Op2::MinNm, es, x, y, fpcr),
        (0, 1, 1) => {
            fp::fma(es, d, x ^ fp::sign_bit(es), y, fpcr)
        }
        (0, 1, 2) => fp::op2(Op2::Sub, es, x, y, fpcr),
        (0, 1, 6) => fp::op2(Op2::Min, es, x, y, fpcr),
        (0, 1, 7) => fp::op2(Op2::Rsqrts, es, x, y, fpcr),
        (1, 0, 3) => fp::op2(Op2::Mul, es, x, y, fpcr),
        (1, 0, 4) => fp::cmp_mask(es, x, y, 1),
        (1, 0, 5) => fp::cmp_mask(es, x, y, 3),
        (1, 0, 7) => fp::op2(Op2::Div, es, x, y, fpcr),
        (1, 1, 2) => fp::op2(Op2::Abd, es, x, y, fpcr),
        (1, 1, 4) => fp::cmp_mask(es, x, y, 2),
        (1, 1, 5) => fp::cmp_mask(es, x, y, 4),
        _ => return None,
    };
    Some(r)
}
/// Pairwise FP ops (U=1): FMAXNMP FADDP FMAXP FMINNMP FMINP.
fn fp_pair_op(a: u32, opc: u32) -> Option<Op2> {
    match (a, opc & 7) {
        (0, 0) => Some(Op2::MaxNm),
        (0, 2) => Some(Op2::Add),
        (0, 6) => Some(Op2::Max),
        (1, 0) => Some(Op2::MinNm),
        (1, 6) => Some(Op2::Min),
        _ => None,
    }
}

/// Two-register-misc FP op (opcode 5 bits, a = size<1>, u). Returns None if not an FP op.
fn fp2misc(cpu: &mut Cpu, u: u32, a: u32, opc: u32, es: u32, x: u64) -> Option<u64> {
    let fpcr = cpu.fpcr;
    let zero = 0u64;
    let r = match (u, a, opc) {
        (0, 1, 0b01100) => fp::cmp_mask(es, x, zero, 2),
        (0, 1, 0b01101) => fp::cmp_mask(es, x, zero, 0),
        (0, 1, 0b01110) => fp::cmp_mask(es, zero, x, 2), // FCMLT #0: 0 > x
        (0, 1, 0b01111) => x & !fp::sign_bit(es),
        (1, 1, 0b01100) => fp::cmp_mask(es, x, zero, 1),
        (1, 1, 0b01101) => fp::cmp_mask(es, zero, x, 1), // FCMLE #0: 0 >= x
        (1, 1, 0b01111) => x ^ fp::sign_bit(es),
        (0, 0, 0b11000) => fp::round_int(es, x, Rm::N, false, fpcr),
        (0, 0, 0b11001) => fp::round_int(es, x, Rm::M, false, fpcr),
        (0, 1, 0b11000) => fp::round_int(es, x, Rm::P, false, fpcr),
        (0, 1, 0b11001) => fp::round_int(es, x, Rm::Z, false, fpcr),
        (1, 0, 0b11000) => fp::round_int(es, x, Rm::A, false, fpcr),
        (1, 0, 0b11001) => fp::round_int(es, x, fp::fpcr_rm(fpcr), true, fpcr),
        (1, 1, 0b11001) => fp::round_int(es, x, fp::fpcr_rm(fpcr), false, fpcr),
        (0, 0, 0b11010) => fp::to_int(es, x, Rm::N, true, es, 0),
        (0, 0, 0b11011) => fp::to_int(es, x, Rm::M, true, es, 0),
        (0, 0, 0b11100) => fp::to_int(es, x, Rm::A, true, es, 0),
        (0, 1, 0b11010) => fp::to_int(es, x, Rm::P, true, es, 0),
        (0, 1, 0b11011) => fp::to_int(es, x, Rm::Z, true, es, 0),
        (1, 0, 0b11010) => fp::to_int(es, x, Rm::N, false, es, 0),
        (1, 0, 0b11011) => fp::to_int(es, x, Rm::M, false, es, 0),
        (1, 0, 0b11100) => fp::to_int(es, x, Rm::A, false, es, 0),
        (1, 1, 0b11010) => fp::to_int(es, x, Rm::P, false, es, 0),
        (1, 1, 0b11011) => fp::to_int(es, x, Rm::Z, false, es, 0),
        (0, 0, 0b11101) => fp::from_int(es, x, true, es, 0, fpcr),
        (1, 0, 0b11101) => fp::from_int(es, x, false, es, 0, fpcr),
        (0, 1, 0b11101) => fp::recpe(es, x, fpcr),
        (1, 1, 0b11101) => fp::rsqrte(es, x, fpcr),
        (1, 1, 0b11111) => fp::sqrt(es, x, fpcr),
        (0, 0, 0b11110) if es != 16 => fp::round_int_bounded(es, x, Rm::Z, 32, fpcr),
        (1, 0, 0b11110) if es != 16 => fp::round_int_bounded(es, x, fp::fpcr_rm(fpcr), 32, fpcr),
        (0, 0, 0b11111) if es != 16 => fp::round_int_bounded(es, x, Rm::Z, 64, fpcr),
        (1, 0, 0b11111) if es != 16 => fp::round_int_bounded(es, x, fp::fpcr_rm(fpcr), 64, fpcr),
        (0, 1, 0b11100) if es == 32 => fp::urecpe(x as u32) as u64,
        (1, 1, 0b11100) if es == 32 => fp::ursqrte(x as u32) as u64,
        _ => return None,
    };
    Some(r)
}

// ------------------------------------------------------------------ integer element ops

/// Three-same integer op on one element. Returns None for opcodes handled elsewhere.
fn int3(cpu: &mut Cpu, u: u32, opc: u32, es: u32, a: u64, b: u64, d: u64) -> Option<u64> {
    let (sa, sb) = (sx(a, es) as i128, sx(b, es) as i128);
    let (ua, ub) = ((a & m(es)) as i128, (b & m(es)) as i128);
    let (x, y) = if u == 1 { (ua, ub) } else { (sa, sb) };
    let r = match opc {
        0b00000 => ((x + y) >> 1) as u64,
        0b00001 => {
            if u == 1 { sat_u(cpu, x + y, es) } else { sat_s(cpu, x + y, es) }
        }
        0b00010 => ((x + y + 1) >> 1) as u64,
        0b00100 => ((x - y) >> 1) as u64,
        0b00101 => {
            if u == 1 { sat_u(cpu, x - y, es) } else { sat_s(cpu, x - y, es) }
        }
        0b00110 => {
            if x > y { u64::MAX } else { 0 }
        }
        0b00111 => {
            if x >= y { u64::MAX } else { 0 }
        }
        0b01000 => reg_shift(cpu, a, b, es, u == 1, false, false),
        0b01001 => reg_shift(cpu, a, b, es, u == 1, false, true),
        0b01010 => reg_shift(cpu, a, b, es, u == 1, true, false),
        0b01011 => reg_shift(cpu, a, b, es, u == 1, true, true),
        0b01100 => x.max(y) as u64,
        0b01101 => x.min(y) as u64,
        0b01110 => (x - y).unsigned_abs() as u64,
        0b01111 => d.wrapping_add((x - y).unsigned_abs() as u64),
        0b10000 => {
            if u == 0 { a.wrapping_add(b) } else { a.wrapping_sub(b) }
        }
        0b10001 => {
            if u == 0 {
                if a & b & m(es) != 0 { u64::MAX } else { 0 }
            } else if a & m(es) == b & m(es) {
                u64::MAX
            } else {
                0
            }
        }
        0b10010 => {
            let p = a.wrapping_mul(b);
            if u == 0 { d.wrapping_add(p) } else { d.wrapping_sub(p) }
        }
        0b10011 => {
            if u == 0 { a.wrapping_mul(b) } else { poly_mul(a & 0xff, b & 0xff, 8) as u64 }
        }
        0b10110 => {
            // SQDMULH / SQRDMULH
            let p = 2 * sa * sb + if u == 1 { 1i128 << (es - 1) } else { 0 };
            sat_s(cpu, p >> es, es)
        }
        _ => return None,
    };
    Some(r & m(es))
}

// ------------------------------------------------------------------ vector group (bits 28:24 = 01110)

fn vector(cpu: &mut Cpu, i: u32) -> Flow {
    let q = bit(i, 30);
    let u = bit(i, 29);
    let size = bits(i, 23, 22);
    let rd_ = bits(i, 4, 0);
    let rn = bits(i, 9, 5);
    let rm = bits(i, 20, 16);
    if bit(i, 21) == 1 {
        if bit(i, 10) == 1 {
            return three_same(cpu, i);
        }
        if bits(i, 11, 10) == 0 {
            return three_diff(cpu, i);
        }
        if bits(i, 11, 10) == 0b10 {
            match bits(i, 20, 17) {
                0b0000 => return two_misc(cpu, i, false),
                0b1000 => return across(cpu, i),
                0b1100 if bit(i, 22) == 1 && bit(i, 21) == 1 => return two_misc(cpu, i, true), // FP16 (a 1111 00)
                _ => {}
            }
            if bits(i, 22, 17) == 0b111100 {
                return two_misc(cpu, i, true);
            }
        }
        return Flow::Udf(i);
    }
    // bit 21 == 0
    if bits(i, 23, 21) == 0 && bit(i, 15) == 0 && bit(i, 10) == 1 {
        return copy(cpu, i);
    }
    if bit(i, 22) == 1 && bits(i, 15, 14) == 0 && bit(i, 10) == 1 {
        return three_same_fp16(cpu, i);
    }
    if bit(i, 15) == 1 && bit(i, 10) == 1 {
        return three_same_extra(cpu, i);
    }
    if u == 0 && bit(i, 15) == 0 && bits(i, 11, 10) == 0 && bits(i, 23, 22) == 0 {
        return tbl(cpu, i);
    }
    if u == 0 && bit(i, 15) == 0 && bits(i, 11, 10) == 0b10 {
        return permute(cpu, i);
    }
    if u == 1 && bits(i, 23, 22) == 0 && bit(i, 15) == 0 && bit(i, 10) == 0 {
        // EXT
        let imm4 = bits(i, 14, 11);
        if q == 0 && imm4 >= 8 {
            return Flow::Udf(i);
        }
        let n = cpu.q(rn);
        let mm = cpu.q(rm);
        let width = if q == 1 { 16 } else { 8 };
        let mut r = 0u128;
        for k in 0..width {
            let src = k + imm4;
            let byte = if src < width { get(n, src as usize, 8) } else { get(mm, (src - width) as usize, 8) };
            put(&mut r, k as usize, 8, byte);
        }
        cpu.setq(rd_, fin(r, q));
        return Flow::Next;
    }
    let _ = size;
    Flow::Udf(i)
}

fn three_same(cpu: &mut Cpu, i: u32) -> Flow {
    let q = bit(i, 30);
    let u = bit(i, 29);
    let size = bits(i, 23, 22);
    let opc = bits(i, 15, 11);
    let (rd_, rn, rm) = (bits(i, 4, 0), bits(i, 9, 5), bits(i, 20, 16));
    let a = cpu.q(rn);
    let b = cpu.q(rm);
    let d = cpu.q(rd_);
    let mut r = 0u128;
    if opc == 0b00011 {
        // logical
        let r = match (u, size) {
            (0, 0) => a & b,
            (0, 1) => a & !b,
            (0, 2) => a | b,
            (0, 3) => a | !b,
            (1, 0) => a ^ b,
            (1, 1) => (d & a) | (!d & b), // BSL
            (1, 2) => (d & !b) | (a & b), // BIT
            _ => (d & b) | (a & !b),      // BIF
        };
        cpu.setq(rd_, fin(r, q));
        return Flow::Next;
    }
    if opc >= 0b11000 {
        // FP
        let es = if size & 1 == 1 { 64 } else { 32 };
        if es == 64 && q == 0 {
            return Flow::Udf(i);
        }
        let n = lanes(q, es);
        let fa = size >> 1;
        let fpcr = cpu.fpcr;
        if (opc == 0b11101 && u == 0) || (opc == 0b11001 && u == 1) {
            // FMLAL/FMLSL (opc 11101, U=0) and FMLAL2/FMLSL2 (opc 11001, U=1): half -> single
            if size & 1 == 1 {
                return Flow::Udf(i);
            }
            let upper = opc == 0b11001;
            let n32 = lanes(q, 32);
            let base = if upper { n32 } else { 0 };
            for k in 0..n32 {
                let x = fp::cvt(16, 32, get(a, base + k, 16), fpcr);
                let y = fp::cvt(16, 32, get(b, base + k, 16), fpcr);
                let x = if fa == 1 { x ^ (1 << 31) } else { x };
                put(&mut r, k, 32, fp::fma(32, get(d, k, 32), x, y, fpcr));
            }
            cpu.setq(rd_, fin(r, q));
            return Flow::Next;
        }
        if u == 1 {
            if let Some(op) = fp_pair_op(fa, opc) {
                let cat = |k: usize| if k < n { get(a, k, es) } else { get(b, k - n, es) };
                for k in 0..n {
                    put(&mut r, k, es, fp::op2(op, es, cat(2 * k), cat(2 * k + 1), fpcr));
                }
                cpu.setq(rd_, fin(r, q));
                return Flow::Next;
            }
        }
        for k in 0..n {
            let Some(v) = fp3(u, fa, opc, es, get(a, k, es), get(b, k, es), get(d, k, es), fpcr) else { return Flow::Udf(i) };
            put(&mut r, k, es, v);
        }
        cpu.setq(rd_, fin(r, q));
        return Flow::Next;
    }
    let es = 8u32 << size;
    if es == 64 && q == 0 && opc != 0b10111 {
        // 1D forms only exist as scalars
        return Flow::Udf(i);
    }
    let n = lanes(q, es);
    match opc {
        0b10100 | 0b10101 | 0b10111 => {
            // SMAXP/UMAXP, SMINP/UMINP, ADDP
            if opc == 0b10111 && u == 1 {
                return Flow::Udf(i);
            }
            let cat = |k: usize| if k < n { get(a, k, es) } else { get(b, k - n, es) };
            for k in 0..n {
                let (x, y) = (cat(2 * k), cat(2 * k + 1));
                let v = match opc {
                    0b10111 => x.wrapping_add(y),
                    _ => {
                        let (xs, ys) = if u == 1 { (x as i128, y as i128) } else { (sx(x, es) as i128, sx(y, es) as i128) };
                        (if opc == 0b10100 { xs.max(ys) } else { xs.min(ys) }) as u64
                    }
                };
                put(&mut r, k, es, v);
            }
        }
        0b10110 if es == 8 || es == 64 => return Flow::Udf(i),
        0b10011 if u == 1 && es != 8 => return Flow::Udf(i),
        _ => {
            for k in 0..n {
                let Some(v) = int3(cpu, u, opc, es, get(a, k, es), get(b, k, es), get(d, k, es)) else { return Flow::Udf(i) };
                put(&mut r, k, es, v);
            }
        }
    }
    cpu.setq(rd_, fin(r, q));
    Flow::Next
}

fn three_same_fp16(cpu: &mut Cpu, i: u32) -> Flow {
    let q = bit(i, 30);
    let u = bit(i, 29);
    let fa = bit(i, 23);
    let opc = 0b11000 | bits(i, 13, 11);
    let (rd_, rn, rm) = (bits(i, 4, 0), bits(i, 9, 5), bits(i, 20, 16));
    let (a, b, d) = (cpu.q(rn), cpu.q(rm), cpu.q(rd_));
    let n = lanes(q, 16);
    let fpcr = cpu.fpcr;
    let mut r = 0u128;
    if u == 1 {
        if let Some(op) = fp_pair_op(fa, opc) {
            let cat = |k: usize| if k < n { get(a, k, 16) } else { get(b, k - n, 16) };
            for k in 0..n {
                put(&mut r, k, 16, fp::op2(op, 16, cat(2 * k), cat(2 * k + 1), fpcr));
            }
            cpu.setq(rd_, fin(r, q));
            return Flow::Next;
        }
    }
    for k in 0..n {
        let Some(v) = fp3(u, fa, opc, 16, get(a, k, 16), get(b, k, 16), get(d, k, 16), fpcr) else { return Flow::Udf(i) };
        put(&mut r, k, 16, v);
    }
    cpu.setq(rd_, fin(r, q));
    Flow::Next
}

fn sqrdml(cpu: &mut Cpu, d: u64, a: u64, b: u64, es: u32, sub: bool) -> u64 {
    let (sa, sb, sd) = (sx(a, es) as i128, sx(b, es) as i128, sx(d, es) as i128);
    let p = 2 * sa * sb;
    let acc = (sd << es) + if sub { -p } else { p } + (1i128 << (es - 1));
    sat_s(cpu, acc >> es, es)
}

/// FCMLA on one complex pair (element pair index k): rot in 0..3.
fn fcmla_pair(es: u32, d: (u64, u64), n: (u64, u64), mm: (u64, u64), rot: u32, fpcr: u64) -> (u64, u64) {
    let sb = fp::sign_bit(es);
    let neg = |x: u64| x ^ sb;
    let (e1, e2, e3, e4) = match rot {
        0 => (n.0, mm.0, n.0, mm.1),
        1 => (n.1, neg(mm.1), n.1, mm.0),
        2 => (neg(n.0), mm.0, neg(n.0), mm.1),
        _ => (neg(n.1), mm.1, neg(n.1), neg(mm.0)),
    };
    // real part += e1 * e2, imaginary part += e3 * e4
    (fp::fma(es, d.0, e1, e2, fpcr), fp::fma(es, d.1, e3, e4, fpcr))
}

fn three_same_extra(cpu: &mut Cpu, i: u32) -> Flow {
    let q = bit(i, 30);
    let u = bit(i, 29);
    let size = bits(i, 23, 22);
    let opc = bits(i, 14, 11);
    let (rd_, rn, rm) = (bits(i, 4, 0), bits(i, 9, 5), bits(i, 20, 16));
    let (a, b, d) = (cpu.q(rn), cpu.q(rm), cpu.q(rd_));
    let fpcr = cpu.fpcr;
    let mut r = 0u128;
    match (u, opc) {
        (_, 0b0010) => {
            // SDOT / UDOT
            if size != 2 {
                return Flow::Udf(i);
            }
            for k in 0..lanes(q, 32) {
                let mut acc = get(d, k, 32) as u32;
                for j in 0..4 {
                    let (x, y) = (get(a, 4 * k + j, 8), get(b, 4 * k + j, 8));
                    let p = if u == 1 { (x * y) as u32 } else { ((x as u8 as i8 as i32) * (y as u8 as i8 as i32)) as u32 };
                    acc = acc.wrapping_add(p);
                }
                put(&mut r, k, 32, acc as u64);
            }
        }
        (0, 0b0011) => {
            // USDOT (unsigned x signed)
            if size != 2 {
                return Flow::Udf(i);
            }
            for k in 0..lanes(q, 32) {
                let mut acc = get(d, k, 32) as u32;
                for j in 0..4 {
                    let (x, y) = (get(a, 4 * k + j, 8) as i32, get(b, 4 * k + j, 8) as u8 as i8 as i32);
                    acc = acc.wrapping_add((x * y) as u32);
                }
                put(&mut r, k, 32, acc as u64);
            }
        }
        (1, 0b0000) | (1, 0b0001) => {
            if size == 0 || size == 3 {
                return Flow::Udf(i);
            }
            let es = 8 << size;
            for k in 0..lanes(q, es) {
                let v = sqrdml(cpu, get(d, k, es), get(a, k, es), get(b, k, es), es, opc == 1);
                put(&mut r, k, es, v);
            }
        }
        (1, 0b1000..=0b1011) => {
            // FCMLA
            let es = match size {
                1 => 16,
                2 => 32,
                3 => 64,
                _ => return Flow::Udf(i),
            };
            if es == 64 && q == 0 {
                return Flow::Udf(i);
            }
            let rot = opc & 3;
            for k in 0..lanes(q, es) / 2 {
                let (re, im) = fcmla_pair(
                    es,
                    (get(d, 2 * k, es), get(d, 2 * k + 1, es)),
                    (get(a, 2 * k, es), get(a, 2 * k + 1, es)),
                    (get(b, 2 * k, es), get(b, 2 * k + 1, es)),
                    rot,
                    fpcr,
                );
                put(&mut r, 2 * k, es, re);
                put(&mut r, 2 * k + 1, es, im);
            }
        }
        (1, 0b1100) | (1, 0b1110) => {
            // FCADD #90 / #270
            let es = match size {
                1 => 16,
                2 => 32,
                3 => 64,
                _ => return Flow::Udf(i),
            };
            if es == 64 && q == 0 {
                return Flow::Udf(i);
            }
            let sb = fp::sign_bit(es);
            let neg = |x: u64| x ^ sb;
            for k in 0..lanes(q, es) / 2 {
                let (ar, ai) = (get(a, 2 * k, es), get(a, 2 * k + 1, es));
                let (br, bi) = (get(b, 2 * k, es), get(b, 2 * k + 1, es));
                let (e1, e3) = if opc == 0b1100 { (neg(bi), br) } else { (bi, neg(br)) };
                put(&mut r, 2 * k, es, fp::op2(Op2::Add, es, ar, e1, fpcr));
                put(&mut r, 2 * k + 1, es, fp::op2(Op2::Add, es, ai, e3, fpcr));
            }
        }
        _ => return Flow::Udf(i),
    }
    cpu.setq(rd_, fin(r, q));
    Flow::Next
}

fn three_diff(cpu: &mut Cpu, i: u32) -> Flow {
    let q = bit(i, 30);
    let u = bit(i, 29);
    let size = bits(i, 23, 22);
    let opc = bits(i, 15, 12);
    let (rd_, rn, rm) = (bits(i, 4, 0), bits(i, 9, 5), bits(i, 20, 16));
    let (a, b, d) = (cpu.q(rn), cpu.q(rm), cpu.q(rd_));
    let es = 8u32 << size;
    let mut r = 0u128;
    if opc == 0b1110 {
        // PMULL / PMULL2
        if u != 0 {
            return Flow::Udf(i);
        }
        match size {
            0 => {
                for k in 0..8 {
                    let p = poly_mul(get(a, 8 * q as usize + k, 8), get(b, 8 * q as usize + k, 8), 8);
                    put(&mut r, k, 16, p as u64);
                }
            }
            3 => r = poly_mul(get(a, q as usize, 64), get(b, q as usize, 64), 64),
            _ => return Flow::Udf(i),
        }
        cpu.setq(rd_, r);
        return Flow::Next;
    }
    if es == 64 {
        return Flow::Udf(i);
    }
    let n = (64 / es) as usize; // number of narrow elements consumed
    let off = if q == 1 { n } else { 0 };
    let ext = |v: u128, k: usize| -> i128 { if u == 1 { get(v, k, es) as i128 } else { sx(get(v, k, es), es) as i128 } };
    let wide = |v: u128, k: usize| -> i128 { if u == 1 { get(v, k, 2 * es) as i128 } else { sx(get(v, k, 2 * es), 2 * es) as i128 } };
    match opc {
        0b0100 | 0b0110 => {
            // ADDHN/RADDHN/SUBHN/RSUBHN (narrow high half)
            let mut res = if q == 1 { d & (u64::MAX as u128) } else { 0 };
            for k in 0..n {
                let (x, y) = (get(a, k, 2 * es) as u128, get(b, k, 2 * es) as u128);
                let mut s = if opc == 0b0100 { x.wrapping_add(y) } else { x.wrapping_sub(y) };
                if u == 1 {
                    s = s.wrapping_add(1u128 << (es - 1));
                }
                put(&mut res, off + k, es, (s >> es) as u64);
            }
            cpu.setq(rd_, res);
            return Flow::Next;
        }
        _ => {}
    }
    for k in 0..n {
        let (x, y) = (ext(a, off + k), ext(b, off + k));
        let dw = get(d, k, 2 * es);
        let v: u64 = match opc {
            0b0000 => (x + y) as u64,
            0b0001 => (wide(a, k) + y) as u64,
            0b0010 => (x - y) as u64,
            0b0011 => (wide(a, k) - y) as u64,
            0b0101 => dw.wrapping_add((x - y).unsigned_abs() as u64),
            0b0111 => (x - y).unsigned_abs() as u64,
            0b1000 => dw.wrapping_add((x * y) as u64),
            0b1010 => dw.wrapping_sub((x * y) as u64),
            0b1100 => (x * y) as u64,
            0b1001 | 0b1011 | 0b1101 if u == 0 => {
                let p = sat_s(cpu, 2 * x * y, 2 * es);
                match opc {
                    0b1101 => p,
                    0b1001 => sat_s(cpu, sx(dw, 2 * es) as i128 + sx(p, 2 * es) as i128, 2 * es),
                    _ => sat_s(cpu, sx(dw, 2 * es) as i128 - sx(p, 2 * es) as i128, 2 * es),
                }
            }
            _ => return Flow::Udf(i),
        };
        put(&mut r, k, 2 * es, v);
    }
    cpu.setq(rd_, r);
    Flow::Next
}

fn two_misc(cpu: &mut Cpu, i: u32, fp16: bool) -> Flow {
    let q = bit(i, 30);
    let u = bit(i, 29);
    let size = bits(i, 23, 22);
    let opc = bits(i, 16, 12);
    let (rd_, rn) = (bits(i, 4, 0), bits(i, 9, 5));
    let a = cpu.q(rn);
    let d = cpu.q(rd_);
    let mut r = 0u128;
    if fp16 {
        let fa = bit(i, 23);
        for k in 0..lanes(q, 16) {
            let Some(v) = fp2misc(cpu, u, fa, opc, 16, get(a, k, 16)) else { return Flow::Udf(i) };
            put(&mut r, k, 16, v);
        }
        cpu.setq(rd_, fin(r, q));
        return Flow::Next;
    }
    let es = 8u32 << size;
    // FP ops (opcode >= 0b01100 with the FP pattern, or 1x1xx...)
    let is_fp = matches!(opc, 0b01100..=0b01111) && size >= 2 || opc >= 0b11000 || (opc == 0b10110 || opc == 0b10111) || opc == 0b11100;
    if is_fp && !(opc == 0b10110 || opc == 0b10111) {
        let fes = if size & 1 == 1 { 64 } else { 32 };
        if fes == 64 && q == 0 {
            return Flow::Udf(i);
        }
        let fa = size >> 1;
        for k in 0..lanes(q, fes) {
            let Some(v) = fp2misc(cpu, u, fa, opc, fes, get(a, k, fes)) else { return Flow::Udf(i) };
            put(&mut r, k, fes, v);
        }
        cpu.setq(rd_, fin(r, q));
        return Flow::Next;
    }
    let fpcr = cpu.fpcr;
    match (u, opc) {
        (_, 0b10110) => {
            // FCVTN/FCVTN2 (U=0), FCVTXN/FCVTXN2 (U=1, size=01)
            let mut res = if q == 1 { d & (u64::MAX as u128) } else { 0 };
            if size >> 1 != 0 {
                return Flow::Udf(i); // BFCVTN (BFloat16) is not part of the Apple M1 ISA
            }
            if size & 1 == 0 {
                if u == 1 {
                    return Flow::Udf(i);
                }
                for k in 0..4 {
                    put(&mut res, 4 * q as usize + k, 16, fp::cvt(32, 16, get(a, k, 32), fpcr));
                }
            } else {
                for k in 0..2 {
                    let v = if u == 1 { fp::cvt_round_odd(get(a, k, 64), fpcr) as u64 } else { fp::cvt(64, 32, get(a, k, 64), fpcr) };
                    put(&mut res, 2 * q as usize + k, 32, v);
                }
            }
            cpu.setq(rd_, res);
            return Flow::Next;
        }
        (0, 0b10111) => {
            // FCVTL/FCVTL2
            if size >> 1 != 0 {
                return Flow::Udf(i);
            }
            if size & 1 == 0 {
                for k in 0..4 {
                    put(&mut r, k, 32, fp::cvt(16, 32, get(a, 4 * q as usize + k, 16), fpcr));
                }
            } else {
                for k in 0..2 {
                    put(&mut r, k, 64, fp::cvt(32, 64, get(a, 2 * q as usize + k, 32), fpcr));
                }
            }
            cpu.setq(rd_, r);
            return Flow::Next;
        }
        _ => {}
    }
    let n = lanes(q, es);
    match (u, opc) {
        (_, 0b00000) | (0, 0b00001) => {
            // REV64 / REV32 / REV16: reverse elements within containers
            let cont = match (u, opc) {
                (0, 0) => 64,
                (1, 0) => 32,
                _ => 16,
            };
            if es >= cont {
                return Flow::Udf(i);
            }
            let per = (cont / es) as usize;
            for k in 0..n {
                let base = k / per * per;
                put(&mut r, k, es, get(a, base + (per - 1 - (k - base)), es));
            }
        }
        (_, 0b00010) | (_, 0b00110) => {
            // SADDLP/UADDLP, SADALP/UADALP
            if es == 64 {
                return Flow::Udf(i);
            }
            for k in 0..n / 2 {
                let (x, y) = (get(a, 2 * k, es), get(a, 2 * k + 1, es));
                let s = if u == 1 { (x + y) as i128 } else { sx(x, es) as i128 + sx(y, es) as i128 };
                let acc = if opc == 0b00110 { get(d, k, 2 * es) } else { 0 };
                put(&mut r, k, 2 * es, acc.wrapping_add(s as u64));
            }
        }
        (_, 0b00011) => {
            // SUQADD / USQADD
            for k in 0..n {
                let (x, dd) = (get(a, k, es), get(d, k, es));
                let v = if u == 0 {
                    // signed accumulator + unsigned operand
                    sat_s(cpu, sx(dd, es) as i128 + x as i128, es)
                } else {
                    // unsigned accumulator + signed operand
                    sat_u(cpu, dd as i128 + sx(x, es) as i128, es)
                };
                put(&mut r, k, es, v);
            }
        }
        (_, 0b00100) => {
            // CLS / CLZ
            if es == 64 {
                return Flow::Udf(i);
            }
            for k in 0..n {
                let x = get(a, k, es);
                let v = if u == 1 {
                    (x << (64 - es)).leading_zeros().min(es) as u64
                } else {
                    let s = sx(x, es) as u64;
                    let t = (s ^ (s << 1)) | 1;
                    ((t << (64 - es)).leading_zeros().min(es - 1)) as u64
                };
                put(&mut r, k, es, v);
            }
        }
        (0, 0b00101) if size == 0 => {
            for k in 0..n {
                put(&mut r, k, 8, get(a, k, 8).count_ones() as u64);
            }
        }
        (1, 0b00101) if size == 0 => r = !a,
        (1, 0b00101) if size == 1 => {
            for k in 0..lanes(q, 8) {
                put(&mut r, k, 8, (get(a, k, 8) as u8).reverse_bits() as u64);
            }
        }
        (_, 0b00111) => {
            // SQABS / SQNEG
            for k in 0..n {
                let x = sx(get(a, k, es), es) as i128;
                let v = if u == 0 { x.abs() } else { -x };
                put(&mut r, k, es, sat_s(cpu, v, es));
            }
        }
        (_, 0b01000) | (_, 0b01001) | (0, 0b01010) => {
            if es == 64 && q == 0 {
                return Flow::Udf(i);
            }
            for k in 0..n {
                let x = sx(get(a, k, es), es);
                let t = match (u, opc) {
                    (0, 0b01000) => x > 0,
                    (1, 0b01000) => x >= 0,
                    (0, 0b01001) => x == 0,
                    (1, 0b01001) => x <= 0,
                    _ => x < 0,
                };
                put(&mut r, k, es, if t { u64::MAX } else { 0 });
            }
        }
        (_, 0b01011) => {
            if es == 64 && q == 0 {
                return Flow::Udf(i);
            }
            for k in 0..n {
                let x = get(a, k, es);
                let v = if u == 0 { sx(x, es).unsigned_abs() } else { x.wrapping_neg() };
                put(&mut r, k, es, v);
            }
        }
        (_, 0b10010) | (_, 0b10100) => {
            // XTN, SQXTUN (U=1, 10010), SQXTN/UQXTN (10100)
            if es == 64 {
                return Flow::Udf(i);
            }
            let mut res = if q == 1 { d & (u64::MAX as u128) } else { 0 };
            let cnt = (64 / es) as usize;
            for k in 0..cnt {
                let x = get(a, k, 2 * es);
                let v = match (u, opc) {
                    (0, 0b10010) => x & m(es),
                    (1, 0b10010) => sat_u(cpu, sx(x, 2 * es) as i128, es),
                    (0, _) => sat_s(cpu, sx(x, 2 * es) as i128, es),
                    _ => sat_u(cpu, x as i128, es),
                };
                put(&mut res, q as usize * cnt + k, es, v);
            }
            cpu.setq(rd_, res);
            return Flow::Next;
        }
        (1, 0b10011) => {
            // SHLL / SHLL2
            if es == 64 {
                return Flow::Udf(i);
            }
            let cnt = (64 / es) as usize;
            for k in 0..cnt {
                put(&mut r, k, 2 * es, get(a, q as usize * cnt + k, es) << es);
            }
            cpu.setq(rd_, r);
            return Flow::Next;
        }
        _ => return Flow::Udf(i),
    }
    cpu.setq(rd_, fin(r, q));
    Flow::Next
}

fn reduce_fp(op: Op2, es: u32, v: &[u64], fpcr: u64) -> u64 {
    if v.len() == 1 {
        return v[0];
    }
    let h = v.len() / 2;
    let lo = reduce_fp(op, es, &v[..h], fpcr);
    let hi = reduce_fp(op, es, &v[h..], fpcr);
    fp::op2(op, es, lo, hi, fpcr)
}

fn across(cpu: &mut Cpu, i: u32) -> Flow {
    let q = bit(i, 30);
    let u = bit(i, 29);
    let size = bits(i, 23, 22);
    let opc = bits(i, 16, 12);
    let (rd_, rn) = (bits(i, 4, 0), bits(i, 9, 5));
    let a = cpu.q(rn);
    if opc == 0b01100 || opc == 0b01111 {
        // FMAXNMV / FMINNMV / FMAXV / FMINV (U=1: single; U=0: half)
        let es = if u == 1 {
            if size & 1 == 1 || q == 0 {
                return Flow::Udf(i);
            }
            32
        } else {
            16
        };
        let mx = size >> 1 == 0;
        let op = match (opc, mx) {
            (0b01100, true) => Op2::MaxNm,
            (0b01100, false) => Op2::MinNm,
            (_, true) => Op2::Max,
            _ => Op2::Min,
        };
        let v: Vec<u64> = (0..lanes(q, es)).map(|k| get(a, k, es)).collect();
        let r = reduce_fp(op, es, &v, cpu.fpcr);
        cpu.setq(rd_, r as u128);
        return Flow::Next;
    }
    let es = 8u32 << size;
    if es == 64 || (es == 32 && q == 0) {
        return Flow::Udf(i);
    }
    let n = lanes(q, es);
    let el = |k: usize| -> i128 { if u == 1 { get(a, k, es) as i128 } else { sx(get(a, k, es), es) as i128 } };
    let r: u128 = match opc {
        0b00011 => {
            let s: i128 = (0..n).map(el).sum();
            (s as u64 & m(2 * es)) as u128
        }
        0b01010 => ((0..n).map(el).max().unwrap() as u64 & m(es)) as u128,
        0b11010 => ((0..n).map(el).min().unwrap() as u64 & m(es)) as u128,
        0b11011 if u == 0 => {
            let s = (0..n).fold(0u64, |acc, k| acc.wrapping_add(get(a, k, es)));
            (s & m(es)) as u128
        }
        _ => return Flow::Udf(i),
    };
    cpu.setq(rd_, r);
    Flow::Next
}

fn copy(cpu: &mut Cpu, i: u32) -> Flow {
    let q = bit(i, 30);
    let op = bit(i, 29);
    let imm5 = bits(i, 20, 16);
    let imm4 = bits(i, 14, 11);
    let (rd_, rn) = (bits(i, 4, 0), bits(i, 9, 5));
    let sz = imm5.trailing_zeros();
    if sz > 3 {
        return Flow::Udf(i);
    }
    let es = 8u32 << sz;
    let idx = (imm5 >> (sz + 1)) as usize;
    if op == 1 {
        // INS (element)
        if q == 0 {
            return Flow::Udf(i);
        }
        let src = (imm4 >> sz) as usize;
        let mut d = cpu.q(rd_);
        put(&mut d, idx, es, get(cpu.q(rn), src, es));
        cpu.setq(rd_, d);
        return Flow::Next;
    }
    match imm4 {
        0b0000 => {
            if es == 64 && q == 0 {
                return Flow::Udf(i);
            }
            let x = get(cpu.q(rn), idx, es);
            let mut r = 0u128;
            for k in 0..lanes(q, es) {
                put(&mut r, k, es, x);
            }
            cpu.setq(rd_, r);
        }
        0b0001 => {
            if es == 64 && q == 0 {
                return Flow::Udf(i);
            }
            let x = cpu.xr(rn);
            let mut r = 0u128;
            for k in 0..lanes(q, es) {
                put(&mut r, k, es, x);
            }
            cpu.setq(rd_, r);
        }
        0b0011 => {
            let mut d = cpu.q(rd_);
            put(&mut d, idx, es, cpu.xr(rn));
            cpu.setq(rd_, d);
        }
        0b0101 => {
            // SMOV
            if es == 64 || (es == 32 && q == 0) {
                return Flow::Udf(i);
            }
            let x = sx(get(cpu.q(rn), idx, es), es) as u64;
            cpu.setr(rd_, if q == 1 { x } else { x & 0xffff_ffff });
        }
        0b0111 => {
            // UMOV
            if (es == 64) != (q == 1) {
                return Flow::Udf(i);
            }
            cpu.setr(rd_, get(cpu.q(rn), idx, es));
        }
        _ => return Flow::Udf(i),
    }
    Flow::Next
}

fn tbl(cpu: &mut Cpu, i: u32) -> Flow {
    let q = bit(i, 30);
    let len = bits(i, 14, 13) + 1;
    let tbx = bit(i, 12) == 1;
    let (rd_, rn, rm) = (bits(i, 4, 0), bits(i, 9, 5), bits(i, 20, 16));
    let mut table = [0u8; 64];
    for t in 0..len {
        let v = cpu.q((rn + t) % 32);
        for b in 0..16 {
            table[(16 * t + b) as usize] = get(v, b as usize, 8) as u8;
        }
    }
    let idx = cpu.q(rm);
    let d = cpu.q(rd_);
    let mut r = 0u128;
    for k in 0..lanes(q, 8) {
        let x = get(idx, k, 8) as usize;
        let v = if x < 16 * len as usize { table[x] as u64 } else if tbx { get(d, k, 8) } else { 0 };
        put(&mut r, k, 8, v);
    }
    cpu.setq(rd_, fin(r, q));
    Flow::Next
}

fn permute(cpu: &mut Cpu, i: u32) -> Flow {
    let q = bit(i, 30);
    let size = bits(i, 23, 22);
    let opc = bits(i, 14, 12);
    let (rd_, rn, rm) = (bits(i, 4, 0), bits(i, 9, 5), bits(i, 20, 16));
    let es = 8u32 << size;
    if es == 64 && q == 0 {
        return Flow::Udf(i);
    }
    let n = lanes(q, es);
    let (a, b) = (cpu.q(rn), cpu.q(rm));
    let part = (opc >> 2) as usize; // 0: *1, 1: *2
    let mut r = 0u128;
    match opc & 3 {
        1 => {
            // UZP
            for k in 0..n {
                let src = 2 * k + part;
                let v = if src < n { get(a, src, es) } else { get(b, src - n, es) };
                put(&mut r, k, es, v);
            }
        }
        2 => {
            // TRN
            for p in 0..n / 2 {
                put(&mut r, 2 * p, es, get(a, 2 * p + part, es));
                put(&mut r, 2 * p + 1, es, get(b, 2 * p + part, es));
            }
        }
        3 => {
            // ZIP
            let base = part * n / 2;
            for p in 0..n / 2 {
                put(&mut r, 2 * p, es, get(a, base + p, es));
                put(&mut r, 2 * p + 1, es, get(b, base + p, es));
            }
        }
        _ => return Flow::Udf(i),
    }
    cpu.setq(rd_, fin(r, q));
    Flow::Next
}

fn mod_imm(cpu: &mut Cpu, i: u32) -> Flow {
    let q = bit(i, 30);
    let op = bit(i, 29);
    let cmode = bits(i, 15, 12);
    let o2 = bit(i, 11);
    let rd_ = bits(i, 4, 0);
    let imm8 = ((bits(i, 18, 16) << 5) | bits(i, 9, 5)) as u64;
    if o2 == 1 {
        // FMOV (vector, half precision)
        if cmode != 0b1111 || op != 0 {
            return Flow::Udf(i);
        }
        let h = fp::expand_imm(16, imm8 as u32);
        let mut r = 0u128;
        for k in 0..lanes(q, 16) {
            put(&mut r, k, 16, h);
        }
        cpu.setq(rd_, r);
        return Flow::Next;
    }
    if cmode == 0b1111 && op == 1 && q == 0 {
        return Flow::Udf(i);
    }
    let imm = expand_imm(op, cmode, imm8);
    let imm128 = imm as u128 | (imm as u128) << 64;
    let d = cpu.q(rd_);
    let r = match (op, cmode) {
        (0, c) if c < 8 && c & 1 == 1 => d | imm128,
        (0, c) if (8..12).contains(&c) && c & 1 == 1 => d | imm128,
        (1, c) if c < 8 && c & 1 == 1 => d & !imm128,
        (1, c) if (8..12).contains(&c) && c & 1 == 1 => d & !imm128,
        (1, c) if c < 12 || c == 12 || c == 13 => !imm128,
        _ => imm128,
    };
    cpu.setq(rd_, fin(r, q));
    Flow::Next
}

// ------------------------------------------------------------------ shift by immediate (vector and scalar)

fn shift_imm(cpu: &mut Cpu, i: u32, scalar: bool) -> Flow {
    let q = if scalar { 0 } else { bit(i, 30) };
    let u = bit(i, 29);
    let immh = bits(i, 22, 19);
    let immb = bits(i, 18, 16);
    let opc = bits(i, 15, 11);
    let (rd_, rn) = (bits(i, 4, 0), bits(i, 9, 5));
    if immh == 0 {
        return Flow::Udf(i);
    }
    let es = 8u32 << (31 - immh.leading_zeros());
    let hb = (immh << 3) | immb;
    let rsh = 2 * es - hb; // right shift amount
    let lsh = hb - es; // left shift amount
    let a = cpu.q(rn);
    let d = cpu.q(rd_);
    let n = if scalar { 1 } else { lanes(q, es) };
    if scalar && es != 64 && !matches!(opc, 0b01100 | 0b01110 | 0b10000 | 0b10001 | 0b10010 | 0b10011 | 0b11100 | 0b11111) {
        return Flow::Udf(i);
    }
    if !scalar && es == 64 && q == 0 && !matches!(opc, 0b10000..=0b10100) {
        return Flow::Udf(i);
    }
    let fpcr = cpu.fpcr;
    let mut r = 0u128;
    let shr = |x: u64, sh: u32, unsigned: bool, round: bool| -> i128 {
        let v: i128 = if unsigned { x as i128 } else { sx(x, es) as i128 };
        let rc = if round { 1i128 << (sh - 1) } else { 0 };
        (v + rc) >> sh
    };
    match opc {
        0b00000 | 0b00010 | 0b00100 | 0b00110 => {
            let round = opc & 0b00100 != 0;
            let acc = opc & 0b00010 != 0;
            for k in 0..n {
                let v = shr(get(a, k, es), rsh, u == 1, round) as u64;
                let v = if acc { get(d, k, es).wrapping_add(v) } else { v };
                put(&mut r, k, es, v);
            }
        }
        0b01000 if u == 1 => {
            // SRI
            let mk = if rsh == es { 0 } else { m(es) >> rsh };
            for k in 0..n {
                let s = if rsh == es { 0 } else { get(a, k, es) >> rsh };
                put(&mut r, k, es, (get(d, k, es) & !mk) | s);
            }
        }
        0b01010 => {
            // SHL / SLI
            for k in 0..n {
                let s = get(a, k, es) << lsh;
                let v = if u == 1 { (get(d, k, es) & !(m(es) << lsh)) | s } else { s };
                put(&mut r, k, es, v);
            }
        }
        0b01100 | 0b01110 => {
            // SQSHLU (U=1, 01100), SQSHL/UQSHL (01110)
            if opc == 0b01100 && u == 0 {
                return Flow::Udf(i);
            }
            for k in 0..n {
                let x = get(a, k, es);
                let v: i128 = if opc == 0b01110 && u == 1 { (x as i128) << lsh } else { (sx(x, es) as i128) << lsh };
                let res = if opc == 0b01100 || u == 1 { sat_u(cpu, v, es) } else { sat_s(cpu, v, es) };
                put(&mut r, k, es, res);
            }
        }
        0b10000..=0b10011 => {
            // narrowing right shifts: SHRN RSHRN SQSHRN SQRSHRN UQSHRN UQRSHRN SQSHRUN SQRSHRUN
            if es == 64 {
                return Flow::Udf(i);
            }
            if scalar && u == 0 && opc & 2 == 0 {
                return Flow::Udf(i); // SHRN/RSHRN have no scalar form
            }
            let wes = 2 * es; // source elements are twice the (narrow) element size
            let shift = rsh;
            let round = opc & 1 == 1;
            let cnt = if scalar { 1 } else { (64 / es) as usize };
            let mut res = if scalar { 0 } else if q == 1 { d & (u64::MAX as u128) } else { 0 };
            for k in 0..cnt {
                let x = get(a, k, wes);
                let signed_src = !(u == 1 && opc >= 0b10010);
                let v: i128 = if signed_src { sx(x, wes) as i128 } else { x as i128 };
                let rc = if round { 1i128 << (shift - 1) } else { 0 };
                let s = (v + rc) >> shift;
                let out = match (u, opc & 2) {
                    (0, 0) => s as u64 & m(es),             // SHRN / RSHRN
                    (0, _) => sat_s(cpu, s, es),            // SQSHRN / SQRSHRN
                    (1, 0) => sat_u(cpu, s, es),            // SQSHRUN / SQRSHRUN (signed source)
                    _ => sat_u(cpu, s, es),                 // UQSHRN / UQRSHRN
                };
                put(&mut res, if scalar { 0 } else { q as usize * cnt + k }, es, out);
            }
            cpu.setq(rd_, res);
            return Flow::Next;
        }
        0b10100 => {
            // SSHLL / USHLL (SXTL/UXTL)
            if es == 64 || scalar {
                return Flow::Udf(i);
            }
            let cnt = (64 / es) as usize;
            for k in 0..cnt {
                let x = get(a, q as usize * cnt + k, es);
                let v = if u == 1 { x } else { sx(x, es) as u64 };
                put(&mut r, k, 2 * es, v << lsh);
            }
            cpu.setq(rd_, r);
            return Flow::Next;
        }
        0b11100 | 0b11111 => {
            // SCVTF/UCVTF (fixed), FCVTZS/FCVTZU (fixed)
            if es < 16 {
                return Flow::Udf(i);
            }
            let fbits = rsh;
            for k in 0..n {
                let x = get(a, k, es);
                let v = if opc == 0b11100 {
                    fp::from_int(es, x, u == 0, es, fbits, fpcr)
                } else {
                    fp::to_int(es, x, Rm::Z, u == 0, es, fbits)
                };
                put(&mut r, k, es, v);
            }
        }
        _ => return Flow::Udf(i),
    }
    cpu.setq(rd_, fin(r, q));
    Flow::Next
}

// ------------------------------------------------------------------ indexed element (vector and scalar)

fn indexed(cpu: &mut Cpu, i: u32, scalar: bool) -> Flow {
    let q = if scalar { 0 } else { bit(i, 30) };
    let u = bit(i, 29);
    let size = bits(i, 23, 22);
    let l = bit(i, 21);
    let mbit = bit(i, 20);
    let rm4 = bits(i, 19, 16);
    let opc = bits(i, 15, 12);
    let h = bit(i, 11);
    let (rd_, rn) = (bits(i, 4, 0), bits(i, 9, 5));
    let a = cpu.q(rn);
    let d = cpu.q(rd_);
    let fpcr = cpu.fpcr;
    let is_fp = matches!((u, opc), (0, 0b0001) | (0, 0b0101) | (0, 0b1001) | (1, 0b1001));
    let is_fhm = matches!((u, opc), (0, 0b0000) | (0, 0b0100) | (1, 0b1000) | (1, 0b1100)) && size == 2;
    if is_fhm {
        // FMLAL/FMLSL (by element): half -> single, index H:L:M, Rm 4 bits
        if scalar {
            return Flow::Udf(i);
        }
        let idx = ((h << 2) | (l << 1) | mbit) as usize;
        let mv = cpu.q(rm4);
        let y = fp::cvt(16, 32, get(mv, idx, 16), fpcr);
        let upper = u == 1;
        let sub = opc & 0b0100 != 0;
        let n32 = lanes(q, 32);
        let mut r = 0u128;
        for k in 0..n32 {
            let x = fp::cvt(16, 32, get(a, if upper { n32 + k } else { k }, 16), fpcr);
            let x = if sub { x ^ (1 << 31) } else { x };
            put(&mut r, k, 32, fp::fma(32, get(d, k, 32), x, y, fpcr));
        }
        cpu.setq(rd_, fin(r, q));
        return Flow::Next;
    }
    if u == 1 && opc & 0b1001 == 0b0001 && !scalar {
        // FCMLA (by element)
        let rot = bits(i, 14, 13);
        let (es, idx, rmr) = match size {
            1 => (16, ((h << 1) | l) as usize, rm4 | (mbit << 4)),
            2 => (32, h as usize, rm4 | (mbit << 4)),
            _ => return Flow::Udf(i),
        };
        let mv = cpu.q(rmr);
        let mut r = 0u128;
        let pairs = lanes(q, es) / 2;
        for k in 0..pairs {
            // the indexed pair is taken from the same 128-bit segment (always segment 0 for Q forms of 64 bits)
            let seg = if es == 16 { (k / 2) * 2 } else { 0 };
            let ei = (seg + idx) * 2;
            let (re, im) = fcmla_pair(
                es,
                (get(d, 2 * k, es), get(d, 2 * k + 1, es)),
                (get(a, 2 * k, es), get(a, 2 * k + 1, es)),
                (get(mv, ei, es), get(mv, ei + 1, es)),
                rot,
                fpcr,
            );
            put(&mut r, 2 * k, es, re);
            put(&mut r, 2 * k + 1, es, im);
        }
        cpu.setq(rd_, fin(r, q));
        return Flow::Next;
    }
    let (es, idx, rm) = if is_fp {
        match size {
            0 => (16, ((h << 2) | (l << 1) | mbit) as usize, rm4),
            2 => (32, ((h << 1) | l) as usize, rm4 | (mbit << 4)),
            3 => {
                if l == 1 || (q == 0 && !scalar) {
                    return Flow::Udf(i);
                }
                (64, h as usize, rm4 | (mbit << 4))
            }
            _ => return Flow::Udf(i),
        }
    } else {
        match size {
            1 => (16, ((h << 2) | (l << 1) | mbit) as usize, rm4),
            2 => (32, ((h << 1) | l) as usize, rm4 | (mbit << 4)),
            _ => return Flow::Udf(i),
        }
    };
    let mv = cpu.q(rm);
    let y = get(mv, idx, es);
    let mut r = 0u128;
    let n = if scalar { 1 } else { lanes(q, es) };
    if is_fp {
        for k in 0..n {
            let x = get(a, k, es);
            let v = match (u, opc) {
                (0, 0b0001) => fp::fma(es, get(d, k, es), x, y, fpcr),
                (0, 0b0101) => fp::fma(es, get(d, k, es), x ^ fp::sign_bit(es), y, fpcr),
                (0, 0b1001) => fp::op2(Op2::Mul, es, x, y, fpcr),
                _ => fp::op2(Op2::Mulx, es, x, y, fpcr),
            };
            put(&mut r, k, es, v);
        }
        cpu.setq(rd_, fin(r, q));
        return Flow::Next;
    }
    match (u, opc) {
        (_, 0b1110) if !scalar => {
            // SDOT / UDOT (by element): index selects a 32-bit group
            if size != 2 {
                return Flow::Udf(i);
            }
            for k in 0..lanes(q, 32) {
                let mut acc = get(d, k, 32) as u32;
                for j in 0..4 {
                    let x = get(a, 4 * k + j, 8);
                    let yy = get(mv, 4 * idx + j, 8);
                    let p = if u == 1 { (x * yy) as u32 } else { ((x as u8 as i8 as i32) * (yy as u8 as i8 as i32)) as u32 };
                    acc = acc.wrapping_add(p);
                }
                put(&mut r, k, 32, acc as u64);
            }
        }
        (0, 0b1000) | (1, 0b0000) | (1, 0b0100) if !scalar => {
            for k in 0..n {
                let p = get(a, k, es).wrapping_mul(y);
                let v = match (u, opc) {
                    (0, _) => p,
                    (1, 0b0000) => get(d, k, es).wrapping_add(p),
                    _ => get(d, k, es).wrapping_sub(p),
                };
                put(&mut r, k, es, v);
            }
        }
        (0, 0b1100) | (0, 0b1101) => {
            for k in 0..n {
                let p = 2 * sx(get(a, k, es), es) as i128 * sx(y, es) as i128 + if opc == 0b1101 { 1i128 << (es - 1) } else { 0 };
                let v = sat_s(cpu, p >> es, es);
                put(&mut r, k, es, v);
            }
        }
        (1, 0b1101) | (1, 0b1111) => {
            for k in 0..n {
                let v = sqrdml(cpu, get(d, k, es), get(a, k, es), y, es, opc == 0b1111);
                put(&mut r, k, es, v);
            }
        }
        (_, 0b0010) | (_, 0b0110) | (_, 0b1010) | (0, 0b0011) | (0, 0b0111) | (0, 0b1011) => {
            // long forms: SMLAL/UMLAL, SMLSL/UMLSL, SMULL/UMULL, SQDMLAL, SQDMLSL, SQDMULL
            if scalar && !matches!((u, opc), (0, 0b0011) | (0, 0b0111) | (0, 0b1011)) {
                return Flow::Udf(i);
            }
            let cnt = if scalar { 1 } else { (64 / es) as usize };
            let off = if scalar { 0 } else { q as usize * cnt };
            let ys = if u == 1 { y as i128 } else { sx(y, es) as i128 };
            for k in 0..cnt {
                let xa = get(a, off + k, es);
                let x = if u == 1 { xa as i128 } else { sx(xa, es) as i128 };
                let dw = get(d, k, 2 * es);
                let v = match (u, opc) {
                    (_, 0b0010) => dw.wrapping_add((x * ys) as u64),
                    (_, 0b0110) => dw.wrapping_sub((x * ys) as u64),
                    (_, 0b1010) => (x * ys) as u64,
                    _ => {
                        let p = sat_s(cpu, 2 * x * ys, 2 * es);
                        match opc {
                            0b1011 => p,
                            0b0011 => sat_s(cpu, sx(dw, 2 * es) as i128 + sx(p, 2 * es) as i128, 2 * es),
                            _ => sat_s(cpu, sx(dw, 2 * es) as i128 - sx(p, 2 * es) as i128, 2 * es),
                        }
                    }
                };
                put(&mut r, k, 2 * es, v);
            }
            cpu.setq(rd_, r);
            return Flow::Next;
        }
        _ => return Flow::Udf(i),
    }
    cpu.setq(rd_, fin(r, q));
    Flow::Next
}

// ------------------------------------------------------------------ scalar Advanced SIMD (01 U 11110)

fn scalar_simd(cpu: &mut Cpu, i: u32) -> Flow {
    let u = bit(i, 29);
    let size = bits(i, 23, 22);
    let (rd_, rn, rm) = (bits(i, 4, 0), bits(i, 9, 5), bits(i, 20, 16));
    let fpcr = cpu.fpcr;
    // scalar copy (DUP element)
    if bits(i, 23, 21) == 0 && bit(i, 15) == 0 && bit(i, 10) == 1 {
        if u != 0 || bits(i, 14, 11) != 0 {
            return Flow::Udf(i);
        }
        let imm5 = bits(i, 20, 16);
        let sz = imm5.trailing_zeros();
        if sz > 3 {
            return Flow::Udf(i);
        }
        let es = 8 << sz;
        let idx = (imm5 >> (sz + 1)) as usize;
        cpu.setq(rd_, get(cpu.q(rn), idx, es) as u128);
        return Flow::Next;
    }
    if bit(i, 21) == 0 && bit(i, 22) == 1 && bits(i, 15, 14) == 0 && bit(i, 10) == 1 {
        // scalar three same FP16
        let fa = bit(i, 23);
        let opc = 0b11000 | bits(i, 13, 11);
        let Some(v) = fp3(u, fa, opc, 16, fget(cpu, rn, 16), fget(cpu, rm, 16), 0, fpcr) else { return Flow::Udf(i) };
        cpu.setq(rd_, v as u128);
        return Flow::Next;
    }
    if bit(i, 21) == 0 && bit(i, 15) == 1 && bit(i, 10) == 1 {
        // scalar three same extra: SQRDMLAH / SQRDMLSH
        let opc = bits(i, 14, 11);
        if u != 1 || opc > 1 || size == 0 || size == 3 {
            return Flow::Udf(i);
        }
        let es = 8 << size;
        let v = sqrdml(cpu, get(cpu.q(rd_), 0, es), get(cpu.q(rn), 0, es), get(cpu.q(rm), 0, es), es, opc == 1);
        cpu.setq(rd_, v as u128);
        return Flow::Next;
    }
    if bit(i, 21) == 0 {
        return Flow::Udf(i);
    }
    if bit(i, 10) == 1 {
        // scalar three same
        let opc = bits(i, 15, 11);
        if opc >= 0b11000 {
            let es = if size & 1 == 1 { 64 } else { 32 };
            let Some(v) = fp3(u, size >> 1, opc, es, fget(cpu, rn, es), fget(cpu, rm, es), 0, fpcr) else { return Flow::Udf(i) };
            if !matches!((u, size >> 1, opc), (0, 0, 0b11011) | (0, 0, 0b11100) | (0, 0, 0b11111) | (0, 1, 0b11111) | (1, 0, 0b11100) | (1, 0, 0b11101) | (1, 1, 0b11010) | (1, 1, 0b11100) | (1, 1, 0b11101)) {
                return Flow::Udf(i); // no scalar form
            }
            cpu.setq(rd_, v as u128);
            return Flow::Next;
        }
        let es = 8u32 << size;
        let ok = match opc {
            0b00001 | 0b00101 | 0b01001 | 0b01011 => true,
            0b00110 | 0b00111 | 0b01000 | 0b01010 | 0b10000 | 0b10001 => size == 3,
            0b10110 => size == 1 || size == 2,
            _ => false,
        };
        if !ok {
            return Flow::Udf(i);
        }
        let Some(v) = int3(cpu, u, opc, es, get(cpu.q(rn), 0, es), get(cpu.q(rm), 0, es), 0) else { return Flow::Udf(i) };
        cpu.setq(rd_, v as u128);
        return Flow::Next;
    }
    if bits(i, 11, 10) == 0 {
        // scalar three different: SQDMLAL SQDMLSL SQDMULL
        let opc = bits(i, 15, 12);
        if u != 0 || !(size == 1 || size == 2) || !matches!(opc, 0b1001 | 0b1011 | 0b1101) {
            return Flow::Udf(i);
        }
        let es = 8u32 << size;
        let x = sx(get(cpu.q(rn), 0, es), es) as i128;
        let y = sx(get(cpu.q(rm), 0, es), es) as i128;
        let dw = get(cpu.q(rd_), 0, 2 * es);
        let p = sat_s(cpu, 2 * x * y, 2 * es);
        let v = match opc {
            0b1101 => p,
            0b1001 => sat_s(cpu, sx(dw, 2 * es) as i128 + sx(p, 2 * es) as i128, 2 * es),
            _ => sat_s(cpu, sx(dw, 2 * es) as i128 - sx(p, 2 * es) as i128, 2 * es),
        };
        cpu.setq(rd_, v as u128);
        return Flow::Next;
    }
    // bits 11:10 == 10: two-reg misc, pairwise, FP16 misc
    let opc = bits(i, 16, 12);
    match bits(i, 20, 17) {
        0b1000 => {
            // scalar pairwise
            let a = cpu.q(rn);
            match (u, opc) {
                (0, 0b11011) if size == 3 => {
                    cpu.setq(rd_, get(a, 0, 64).wrapping_add(get(a, 1, 64)) as u128);
                }
                (_, 0b01100) | (_, 0b01101) | (_, 0b01111) => {
                    let es = if u == 0 { 16 } else if size & 1 == 1 { 64 } else { 32 };
                    if u == 0 && size & 1 == 1 {
                        return Flow::Udf(i);
                    }
                    let op = match (opc, size >> 1) {
                        (0b01100, 0) => Op2::MaxNm,
                        (0b01100, _) => Op2::MinNm,
                        (0b01101, 0) => Op2::Add,
                        (0b01111, 0) => Op2::Max,
                        (0b01111, _) => Op2::Min,
                        _ => return Flow::Udf(i),
                    };
                    let v = fp::op2(op, es, get(a, 0, es), get(a, 1, es), fpcr);
                    cpu.setq(rd_, v as u128);
                }
                _ => return Flow::Udf(i),
            }
            Flow::Next
        }
        0b0000 => scalar_misc(cpu, i, false),
        _ if bits(i, 22, 17) == 0b111100 => scalar_misc(cpu, i, true),
        _ => Flow::Udf(i),
    }
}

fn scalar_misc(cpu: &mut Cpu, i: u32, fp16: bool) -> Flow {
    let u = bit(i, 29);
    let size = bits(i, 23, 22);
    let opc = bits(i, 16, 12);
    let (rd_, rn) = (bits(i, 4, 0), bits(i, 9, 5));
    let a = cpu.q(rn);
    let fpcr = cpu.fpcr;
    if fp16 {
        let Some(v) = fp2misc(cpu, u, bit(i, 23), opc, 16, get(a, 0, 16)) else { return Flow::Udf(i) };
        if matches!(opc, 0b11000 | 0b11001 | 0b01111) {
            return Flow::Udf(i);
        }
        cpu.setq(rd_, v as u128);
        return Flow::Next;
    }
    if opc >= 0b11000 || (matches!(opc, 0b01100..=0b01110) && size >= 2) || (opc == 0b11111) {
        let es = if size & 1 == 1 { 64 } else { 32 };
        if u == 0 && size >> 1 == 1 && opc == 0b11111 {
            // FRECPX
            cpu.setq(rd_, fp::recpx(es, get(a, 0, es), fpcr) as u128);
            return Flow::Next;
        }
        if matches!(opc, 0b11000 | 0b11001 | 0b11110) || (opc == 0b11111) {
            return Flow::Udf(i); // FRINT* have no scalar SIMD form
        }
        let Some(v) = fp2misc(cpu, u, size >> 1, opc, es, get(a, 0, es)) else { return Flow::Udf(i) };
        cpu.setq(rd_, v as u128);
        return Flow::Next;
    }
    let es = 8u32 << size;
    let x = get(a, 0, es);
    let v: u64 = match (u, opc) {
        (_, 0b00011) => {
            let dd = get(cpu.q(rd_), 0, es);
            if u == 0 { sat_s(cpu, sx(dd, es) as i128 + x as i128, es) } else { sat_u(cpu, dd as i128 + sx(x, es) as i128, es) }
        }
        (_, 0b00111) => {
            let s = sx(x, es) as i128;
            sat_s(cpu, if u == 0 { s.abs() } else { -s }, es)
        }
        (_, 0b01000) | (_, 0b01001) | (0, 0b01010) if size == 3 => {
            let s = sx(x, es);
            let t = match (u, opc) {
                (0, 0b01000) => s > 0,
                (1, 0b01000) => s >= 0,
                (0, 0b01001) => s == 0,
                (1, 0b01001) => s <= 0,
                _ => s < 0,
            };
            if t { u64::MAX } else { 0 }
        }
        (_, 0b01011) if size == 3 => {
            if u == 0 { (x as i64).unsigned_abs() } else { x.wrapping_neg() }
        }
        (_, 0b10010) | (_, 0b10100) if size < 3 => {
            let w = get(a, 0, 2 * es);
            match (u, opc) {
                (1, 0b10010) => sat_u(cpu, sx(w, 2 * es) as i128, es),
                (0, 0b10100) => sat_s(cpu, sx(w, 2 * es) as i128, es),
                (1, 0b10100) => sat_u(cpu, w as i128, es),
                _ => return Flow::Udf(i),
            }
        }
        (1, 0b10110) if size == 1 => fp::cvt_round_odd(get(a, 0, 64), fpcr) as u64,
        _ => return Flow::Udf(i),
    };
    cpu.setq(rd_, (v & m(es)) as u128);
    Flow::Next
}

// ------------------------------------------------------------------ structure loads/stores

pub fn ldst_struct(cpu: &mut Cpu, i: u32) -> Flow {
    let q = bit(i, 30);
    let l = bit(i, 22) == 1;
    let post = bit(i, 23) == 1;
    let rm = bits(i, 20, 16);
    let rn = bits(i, 9, 5);
    let rt = bits(i, 4, 0);
    let single = bit(i, 24) == 1;
    if bits(i, 29, 25) != 0b00110 {
        return Flow::Udf(i);
    }
    if !post && rm != 0 && !single {
        return Flow::Udf(i);
    }
    let base = cpu.xs(rn);
    let total: u64;
    unsafe {
        if !single {
            let opc = bits(i, 15, 12);
            let size = bits(i, 11, 10);
            let (rpt, selem) = match opc {
                0b0000 => (1, 4),
                0b0010 => (4, 1),
                0b0100 => (1, 3),
                0b0110 => (3, 1),
                0b0111 => (1, 1),
                0b1000 => (1, 2),
                0b1010 => (2, 1),
                _ => return Flow::Udf(i),
            };
            if size == 3 && q == 0 && selem != 1 {
                return Flow::Udf(i);
            }
            let es = 8u32 << size;
            let eb = (es / 8) as u64;
            let n = lanes(q, es);
            let mut addr = base;
            for r in 0..rpt {
                // load into fresh values so unused upper halves are zeroed (Q=0)
                let mut regs: [u128; 4] = [0; 4];
                if !l {
                    for s in 0..selem {
                        regs[s] = cpu.q((rt + r as u32 + s as u32) % 32);
                    }
                }
                for e in 0..n {
                    for s in 0..selem {
                        if l {
                            put(&mut regs[s], e, es, rd(addr, es / 8));
                        } else {
                            wr(addr, es / 8, get(regs[s], e, es));
                        }
                        addr += eb;
                    }
                }
                if l {
                    for s in 0..selem {
                        cpu.setq((rt + r as u32 + s as u32) % 32, fin(regs[s], q));
                    }
                }
            }
            total = addr - base;
        } else {
            let r = bit(i, 21);
            let opc = bits(i, 15, 13);
            let s = bit(i, 12);
            let size = bits(i, 11, 10);
            let selem = (((opc & 1) << 1) | r) + 1;
            let mut scale = opc >> 1;
            let replicate = scale == 3;
            let mut index = 0usize;
            match scale {
                0 => index = ((q << 3) | (s << 2) | size) as usize,
                1 => {
                    if size & 1 == 1 {
                        return Flow::Udf(i);
                    }
                    index = ((q << 2) | (s << 1) | (size >> 1)) as usize;
                }
                2 => {
                    if size & 2 != 0 {
                        return Flow::Udf(i);
                    }
                    if size & 1 == 0 {
                        index = ((q << 1) | s) as usize;
                    } else {
                        if s == 1 {
                            return Flow::Udf(i);
                        }
                        index = q as usize;
                        scale = 3;
                    }
                }
                _ => {
                    if !l || s == 1 {
                        return Flow::Udf(i);
                    }
                    scale = size;
                }
            }
            let es = 8u32 << scale;
            let eb = (es / 8) as u64;
            let mut addr = base;
            for k in 0..selem {
                let reg = (rt + k) % 32;
                if replicate {
                    let x = rd(addr, es / 8);
                    let mut v = 0u128;
                    for e in 0..lanes(q, es) {
                        put(&mut v, e, es, x);
                    }
                    cpu.setq(reg, v);
                } else if l {
                    let mut v = cpu.q(reg);
                    put(&mut v, index, es, rd(addr, es / 8));
                    cpu.setq(reg, v);
                } else {
                    wr(addr, es / 8, get(cpu.q(reg), index, es));
                }
                addr += eb;
            }
            total = addr - base;
        }
    }
    if post {
        let off = if rm == 31 { total } else { cpu.xr(rm) };
        cpu.sets(rn, base.wrapping_add(off));
    }
    Flow::Next
}

// ------------------------------------------------------------------ crypto

const SBOX: [u8; 256] = {
    // computed at compile time from the AES definition: multiplicative inverse in GF(2^8)
    // followed by the affine transform
    let mut s = [0u8; 256];
    let mut p: u8 = 1;
    let mut q: u8 = 1;
    loop {
        // p * 3
        p = p ^ (p << 1) ^ (if p & 0x80 != 0 { 0x1b } else { 0 });
        // q / 3
        q ^= q << 1;
        q ^= q << 2;
        q ^= q << 4;
        if q & 0x80 != 0 {
            q ^= 0x09;
        }
        let x = q ^ q.rotate_left(1) ^ q.rotate_left(2) ^ q.rotate_left(3) ^ q.rotate_left(4);
        s[p as usize] = x ^ 0x63;
        if p == 1 {
            break;
        }
    }
    s[0] = 0x63;
    s
};
const INV_SBOX: [u8; 256] = {
    let mut inv = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        inv[SBOX[i] as usize] = i as u8;
        i += 1;
    }
    inv
};

fn xtime(b: u8) -> u8 {
    (b << 1) ^ if b & 0x80 != 0 { 0x1b } else { 0 }
}
fn gmul(a: u8, b: u8) -> u8 {
    let (mut a, mut b, mut r) = (a, b, 0u8);
    while b != 0 {
        if b & 1 != 0 {
            r ^= a;
        }
        a = xtime(a);
        b >>= 1;
    }
    r
}

fn aes(cpu: &mut Cpu, i: u32) -> Flow {
    let opc = bits(i, 16, 12);
    let (rd_, rn) = (bits(i, 4, 0), bits(i, 9, 5));
    let d = cpu.q(rd_).to_le_bytes();
    let n = cpu.q(rn).to_le_bytes();
    let mut s = [0u8; 16];
    match opc {
        0b00100 | 0b00101 => {
            let mut x = [0u8; 16];
            for k in 0..16 {
                x[k] = d[k] ^ n[k];
            }
            let enc = opc == 0b00100;
            for c in 0..4 {
                for r in 0..4 {
                    let src = if enc { ((c + r) % 4) * 4 + r } else { ((c + 4 - r) % 4) * 4 + r };
                    let b = x[src];
                    s[c * 4 + r] = if enc { SBOX[b as usize] } else { INV_SBOX[b as usize] };
                }
            }
        }
        0b00110 | 0b00111 => {
            let inv = opc == 0b00111;
            for c in 0..4 {
                let a = [n[c * 4], n[c * 4 + 1], n[c * 4 + 2], n[c * 4 + 3]];
                for r in 0..4 {
                    s[c * 4 + r] = if inv {
                        gmul(a[r], 14) ^ gmul(a[(r + 1) % 4], 11) ^ gmul(a[(r + 2) % 4], 13) ^ gmul(a[(r + 3) % 4], 9)
                    } else {
                        gmul(a[r], 2) ^ gmul(a[(r + 1) % 4], 3) ^ a[(r + 2) % 4] ^ a[(r + 3) % 4]
                    };
                }
            }
        }
        _ => return Flow::Udf(i),
    }
    cpu.setq(rd_, u128::from_le_bytes(s));
    Flow::Next
}

fn w32(v: u128, k: usize) -> u32 {
    (v >> (32 * k)) as u32
}
fn sha_choose(x: u32, y: u32, z: u32) -> u32 {
    ((y ^ z) & x) ^ z
}
fn sha_maj(x: u32, y: u32, z: u32) -> u32 {
    (x & y) | ((x | y) & z)
}
fn sha_par(x: u32, y: u32, z: u32) -> u32 {
    x ^ y ^ z
}

fn sha256_hash(mut x: u128, mut y: u128, w: u128, part1: bool) -> u128 {
    for e in 0..4 {
        let chs = sha_choose(w32(y, 0), w32(y, 1), w32(y, 2));
        let maj = sha_maj(w32(x, 0), w32(x, 1), w32(x, 2));
        let y0 = w32(y, 0);
        let s1 = y0.rotate_right(6) ^ y0.rotate_right(11) ^ y0.rotate_right(25);
        let t = w32(y, 3).wrapping_add(s1).wrapping_add(chs).wrapping_add(w32(w, e));
        let x0 = w32(x, 0);
        let s0 = x0.rotate_right(2) ^ x0.rotate_right(13) ^ x0.rotate_right(22);
        let nx3 = t.wrapping_add(w32(x, 3));
        let ny3 = t.wrapping_add(s0).wrapping_add(maj);
        x = (x & !(0xffff_ffffu128 << 96)) | (nx3 as u128) << 96;
        y = (y & !(0xffff_ffffu128 << 96)) | (ny3 as u128) << 96;
        // <Y, X> = ROL(Y : X, 32)
        let xt = (x >> 96) as u32;
        let yt = (y >> 96) as u32;
        x = (x << 32) | yt as u128;
        y = (y << 32) | xt as u128;
    }
    if part1 { x } else { y }
}

fn sha_3reg(cpu: &mut Cpu, i: u32) -> Flow {
    let opc = bits(i, 14, 12);
    let (rd_, rn, rm) = (bits(i, 4, 0), bits(i, 9, 5), bits(i, 20, 16));
    let d = cpu.q(rd_);
    let n = cpu.q(rn);
    let mm = cpu.q(rm);
    let r: u128 = match opc {
        0 | 1 | 2 => {
            let mut x = d;
            let mut y = w32(n, 0);
            for e in 0..4 {
                let (b, c, dd) = (w32(x, 1), w32(x, 2), w32(x, 3));
                let t = match opc {
                    0 => sha_choose(b, c, dd),
                    1 => sha_par(b, c, dd),
                    _ => sha_maj(b, c, dd),
                };
                y = y.wrapping_add(w32(x, 0).rotate_left(5)).wrapping_add(t).wrapping_add(w32(mm, e));
                let nb = b.rotate_left(30);
                x = (x & !(0xffff_ffffu128 << 32)) | (nb as u128) << 32;
                let top = w32(x, 3);
                x = (x << 32) | y as u128;
                y = top;
            }
            x
        }
        3 => {
            // SHA1SU0
            let t = ((n as u64 as u128) << 64) | (d >> 64);
            t ^ d ^ mm
        }
        4 => sha256_hash(d, n, mm, true),
        5 => sha256_hash(n, d, mm, false),
        6 => {
            // SHA256SU1
            let t0 = ((mm & 0xffff_ffff) << 96) | (n >> 32);
            let mut r = 0u128;
            let t1a = [w32(mm, 2), w32(mm, 3)];
            for e in 0..2 {
                let el = t1a[e];
                let el = el.rotate_right(17) ^ el.rotate_right(19) ^ (el >> 10);
                let v = el.wrapping_add(w32(d, e)).wrapping_add(w32(t0, e));
                r |= (v as u128) << (32 * e);
            }
            for e in 2..4 {
                let el = w32(r, e - 2);
                let el = el.rotate_right(17) ^ el.rotate_right(19) ^ (el >> 10);
                let v = el.wrapping_add(w32(d, e)).wrapping_add(w32(t0, e));
                r |= (v as u128) << (32 * e);
            }
            r
        }
        _ => return Flow::Udf(i),
    };
    cpu.setq(rd_, r);
    Flow::Next
}

fn sha_2reg(cpu: &mut Cpu, i: u32) -> Flow {
    let opc = bits(i, 16, 12);
    let (rd_, rn) = (bits(i, 4, 0), bits(i, 9, 5));
    let d = cpu.q(rd_);
    let n = cpu.q(rn);
    let r: u128 = match opc {
        0 => w32(n, 0).rotate_left(30) as u128,
        1 => {
            // SHA1SU1
            let t = d ^ (n >> 32);
            let mut r = 0u128;
            for e in 0..4 {
                r |= (w32(t, e).rotate_left(1) as u128) << (32 * e);
            }
            r ^ ((w32(t, 0).rotate_left(2) as u128) << 96)
        }
        2 => {
            // SHA256SU0
            let t = ((n & 0xffff_ffff) << 96) | (d >> 32);
            let mut r = 0u128;
            for e in 0..4 {
                let el = w32(t, e);
                let el = el.rotate_right(7) ^ el.rotate_right(18) ^ (el >> 3);
                r |= (el.wrapping_add(w32(d, e)) as u128) << (32 * e);
            }
            r
        }
        _ => return Flow::Udf(i),
    };
    cpu.setq(rd_, r);
    Flow::Next
}

fn crypto_ce(cpu: &mut Cpu, i: u32) -> Flow {
    let (rd_, rn, rm) = (bits(i, 4, 0), bits(i, 9, 5), bits(i, 20, 16));
    let d = cpu.q(rd_);
    let n = cpu.q(rn);
    let mm = cpu.q(rm);
    let lo = |v: u128| v as u64;
    let hi = |v: u128| (v >> 64) as u64;
    let pack = |l: u64, h: u64| l as u128 | (h as u128) << 64;
    let r = if bits(i, 23, 21) == 0b011 && bits(i, 15, 14) == 0b10 {
        // SHA512H / SHA512H2 / SHA512SU1 / RAX1
        match bits(i, 11, 10) {
            0 => {
                let (x, y, w) = (n, mm, d);
                let s1 = |v: u64| v.rotate_right(14) ^ v.rotate_right(18) ^ v.rotate_right(41);
                let vh = ((hi(y) & lo(x)) ^ (!hi(y) & hi(x))).wrapping_add(s1(hi(y))).wrapping_add(hi(w));
                let tmp = vh.wrapping_add(lo(y));
                let vl = ((tmp & hi(y)) ^ (!tmp & lo(x))).wrapping_add(s1(tmp)).wrapping_add(lo(w));
                pack(vl, vh)
            }
            1 => {
                let (x, y, w) = (n, mm, d);
                let s0 = |v: u64| v.rotate_right(28) ^ v.rotate_right(34) ^ v.rotate_right(39);
                let vh = ((lo(x) & hi(y)) ^ (lo(x) & lo(y)) ^ (hi(y) & lo(y))).wrapping_add(s0(lo(y))).wrapping_add(hi(w));
                let vl = ((vh & lo(y)) ^ (vh & hi(y)) ^ (hi(y) & lo(y))).wrapping_add(s0(vh)).wrapping_add(lo(w));
                pack(vl, vh)
            }
            2 => {
                let s1 = |v: u64| v.rotate_right(19) ^ v.rotate_right(61) ^ (v >> 6);
                let h = hi(d).wrapping_add(s1(hi(n))).wrapping_add(hi(mm));
                let l = lo(d).wrapping_add(s1(lo(n))).wrapping_add(lo(mm));
                pack(l, h)
            }
            _ => pack(lo(n) ^ lo(mm).rotate_left(1), hi(n) ^ hi(mm).rotate_left(1)),
        }
    } else if bits(i, 23, 10) == 0b11_0000_0010_0000 {
        // SHA512SU0
        let s0 = |v: u64| v.rotate_right(1) ^ v.rotate_right(8) ^ (v >> 7);
        pack(lo(d).wrapping_add(s0(hi(d))), hi(d).wrapping_add(s0(lo(n))))
    } else if bits(i, 23, 21) == 0b000 && bit(i, 15) == 0 {
        // EOR3
        let a = cpu.q(bits(i, 14, 10));
        n ^ mm ^ a
    } else if bits(i, 23, 21) == 0b001 && bit(i, 15) == 0 {
        // BCAX
        let a = cpu.q(bits(i, 14, 10));
        n ^ (mm & !a)
    } else if bits(i, 23, 21) == 0b100 {
        // XAR
        let sh = bits(i, 15, 10);
        let x = n ^ mm;
        pack(lo(x).rotate_right(sh), hi(x).rotate_right(sh))
    } else {
        return Flow::Udf(i);
    };
    cpu.setq(rd_, r);
    Flow::Next
}
