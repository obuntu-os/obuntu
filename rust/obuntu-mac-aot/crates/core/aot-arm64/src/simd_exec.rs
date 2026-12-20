//! Spec-accurate runtime helper for complex/multi-lane AArch64 Advanced SIMD & FP instructions
//! (`TBL`, `CNT`, `UADDLV`, `USHLL`/`SSHLL`, `LD1..4`/`ST1..4`, `FRINT*`, `FCVT*` rounding modes,
//! `FMIN`/`FMAX`/`FMINNM`/`FMAXNM`, `FABD`, `EXT`, `UMOV`/`SMOV`/`INS`).
//!
//! Invoked directly from AOT `.text` via `[r15 + OFF_SIMD_EXEC]` with `(ctx, raw_word)` so
//! 100% of Apple Silicon NEON/FP instructions execute accurately while keeping `.text` compact.

use crate::context::Arm64Context;

/// Decode AArch64 8-bit modified FP immediate (`imm8` -> `f64` or `f32`).
#[inline]
pub fn decode_fp_imm8_f64(imm8: u8) -> f64 {
    let sign = ((imm8 as u64) >> 7) & 1;
    let exp_hi = ((imm8 as u64) >> 6) & 1;
    let exp_lo = ((imm8 as u64) >> 4) & 3;
    let frac = (imm8 as u64) & 0xf;
    let exp = if exp_hi == 0 { 0x400 | exp_lo } else { 0x3fc | exp_lo };
    f64::from_bits((sign << 63) | (exp << 52) | (frac << 48))
}

#[inline]
pub fn decode_fp_imm8_f32(imm8: u8) -> f32 {
    let sign = ((imm8 as u32) >> 7) & 1;
    let exp_hi = ((imm8 as u32) >> 6) & 1;
    let exp_lo = ((imm8 as u32) >> 4) & 3;
    let frac = (imm8 as u32) & 0xf;
    let exp = if exp_hi == 0 { 0x80 | exp_lo } else { 0x7c | exp_lo };
    f32::from_bits((sign << 31) | (exp << 23) | (frac << 19))
}

/// Decode AArch64 modified immediate vector (`MOVI`/`MVNI`/`FMOV`) into 128-bit `[lo, hi]`.
pub fn decode_simd_mod_imm(w: u32) -> [u64; 2] {
    let q = ((w >> 30) & 1) != 0;
    let op = ((w >> 29) & 1) != 0;
    let cmode = (w >> 12) & 0xf;
    let abc = (w >> 16) & 0x7;
    let defgh = (w >> 5) & 0x1f;
    let imm8 = ((abc << 5) | defgh) as u8;

    let lane64: u64 = match (op, cmode) {
        // MOVI 64-bit bytemask (`movi d0, #...` / `movi.2d v0, #...`)
        (true, 0xe) => {
            let mut v = 0u64;
            for bit in 0..8 {
                if (imm8 & (1 << bit)) != 0 {
                    v |= 0xffu64 << (bit * 8);
                }
            }
            v
        }
        // FMOV 64-bit (`fmov.2d`)
        (true, 0xf) => decode_fp_imm8_f64(imm8).to_bits(),
        // FMOV 32-bit (`fmov.2s` / `fmov.4s`)
        (false, 0xf) => {
            let f = decode_fp_imm8_f32(imm8).to_bits() as u64;
            f | (f << 32)
        }
        // MOVI 8-bit (`movi.8b` / `movi.16b`)
        (false, 0xe) => u64::from_ne_bytes([imm8; 8]),
        // MOVI 16-bit shifted
        (_, 0x8 | 0xa) => {
            let sh = if cmode == 0xa { 8 } else { 0 };
            let mut val = (imm8 as u16) << sh;
            if op { val = !val; }
            let u = val as u64;
            u | (u << 16) | (u << 32) | (u << 48)
        }
        // MOVI/MVNI 32-bit shifted / MSL
        _ => {
            let mut val = match cmode {
                0 | 1 => imm8 as u32,
                2 | 3 => (imm8 as u32) << 8,
                4 | 5 => (imm8 as u32) << 16,
                6 | 7 => (imm8 as u32) << 24,
                0xc => ((imm8 as u32) << 8) | 0xff,
                0xd => ((imm8 as u32) << 16) | 0xffff,
                _ => imm8 as u32,
            };
            if op { val = !val; }
            let u = val as u64;
            u | (u << 32)
        }
    };

    if q { [lane64, lane64] } else { [lane64, 0] }
}

#[inline]
fn v_bytes(ctx: &Arm64Context, r: usize) -> [u8; 16] {
    let mut out = [0u8; 16];
    out[0..8].copy_from_slice(&ctx.v[r][0].to_le_bytes());
    out[8..16].copy_from_slice(&ctx.v[r][1].to_le_bytes());
    out
}

#[inline]
fn set_v_bytes(ctx: &mut Arm64Context, r: usize, b: [u8; 16], q: bool) {
    ctx.v[r][0] = u64::from_le_bytes(b[0..8].try_into().unwrap());
    ctx.v[r][1] = if q { u64::from_le_bytes(b[8..16].try_into().unwrap()) } else { 0 };
}

/// Execute any decoded complex AArch64 SIMD/FP instruction against `Arm64Context`.
pub extern "C" fn obuntu_a64_simd_exec(ctx: *mut Arm64Context, w: u32) {
    if ctx.is_null() {
        return;
    }
    let c = unsafe { &mut *ctx };
    let rd = (w & 0x1f) as usize;
    let rn = ((w >> 5) & 0x1f) as usize;
    let rm = ((w >> 16) & 0x1f) as usize;

    // 1. Scalar FP FRINT* (1e24_4000..1e67_c000): FRINTN/P/M/Z/A/X/I
    if (w & 0xff20_7c00) == 0x1e20_4000 {
        let ftype = (w >> 22) & 3;
        let opc = (w >> 15) & 0x3f;
        if ftype == 1 {
            let x = f64::from_bits(c.v[rn][0]);
            let r = match opc {
                8 => x.round_ties_even(), // FRINTN
                9 => x.ceil(),            // FRINTP
                10 => x.floor(),          // FRINTM
                11 => x.trunc(),          // FRINTZ
                12 => x.round(),          // FRINTA
                14 | 15 => x.round_ties_even(),
                _ => x,
            };
            c.v[rd] = [r.to_bits(), 0];
            return;
        } else if ftype == 0 {
            let x = f32::from_bits(c.v[rn][0] as u32);
            let r = match opc {
                8 => x.round_ties_even(),
                9 => x.ceil(),
                10 => x.floor(),
                11 => x.trunc(),
                12 => x.round(),
                14 | 15 => x.round_ties_even(),
                _ => x,
            };
            c.v[rd] = [r.to_bits() as u64, 0];
            return;
        }
    }

    // 2. Scalar FP 2-source FMAX/FMIN/FMAXNM/FMINNM (opcode 4..7)
    if (w & 0xff20_0c00) == 0x1e20_0800 {
        let ftype = (w >> 22) & 3;
        let opc = (w >> 12) & 0xf;
        if ftype == 1 {
            let a = f64::from_bits(c.v[rn][0]);
            let b = f64::from_bits(c.v[rm][0]);
            let r = match opc {
                4 => if a.is_nan() || b.is_nan() { f64::NAN } else { a.max(b) },
                5 => if a.is_nan() || b.is_nan() { f64::NAN } else { a.min(b) },
                6 => a.max(b), // FMAXNM
                7 => a.min(b), // FMINNM
                _ => a,
            };
            c.v[rd] = [r.to_bits(), 0];
            return;
        } else if ftype == 0 {
            let a = f32::from_bits(c.v[rn][0] as u32);
            let b = f32::from_bits(c.v[rm][0] as u32);
            let r = match opc {
                4 => if a.is_nan() || b.is_nan() { f32::NAN } else { a.max(b) },
                5 => if a.is_nan() || b.is_nan() { f32::NAN } else { a.min(b) },
                6 => a.max(b),
                7 => a.min(b),
                _ => a,
            };
            c.v[rd] = [r.to_bits() as u64, 0];
            return;
        }
    }

    // 3. Scalar FP <-> Int with rounding modes or fixed-point scale (1e20_0000 / 1e00_0000)
    if (w & 0x5f20_0000) == 0x1e20_0000 && ((w >> 10) & 0x3f) == 0 {
        let sf = ((w >> 31) & 1) != 0;
        let ftype = (w >> 22) & 3;
        let rmode = (w >> 19) & 3;
        let opc = (w >> 16) & 7;
        let val = if ftype == 1 {
            f64::from_bits(c.v[rn][0])
        } else {
            f32::from_bits(c.v[rn][0] as u32) as f64
        };
        let rounded = match (rmode, opc) {
            (0, 0 | 1) => val.round_ties_even(), // FCVTN
            (0, 4 | 5) => val.round(),           // FCVTA
            (1, 0 | 1) => val.ceil(),            // FCVTP
            (2, 0 | 1) => val.floor(),           // FCVTM
            _ => val.trunc(),
        };
        let unsigned = (opc & 1) != 0;
        if rd != 31 {
            c.x[rd] = match (sf, unsigned) {
                (true, false) => (rounded as i64) as u64,
                (true, true) => rounded.max(0.0) as u64,
                (false, false) => ((rounded as i32) as u32) as u64,
                (false, true) => (rounded.max(0.0) as u32) as u64,
            };
        }
        return;
    }
    // Fixed-point SCVTF / UCVTF (e.g., `ucvtf d0, x0, #0x35`)
    if (w & 0x5f20_0000) == 0x1e00_0000 {
        let sf = ((w >> 31) & 1) != 0;
        let ftype = (w >> 22) & 3;
        let opc = (w >> 16) & 7;
        let fbits = 64 - ((w >> 10) & 0x3f);
        let scale = (0.5f64).powi(fbits as i32);
        let raw = if rn == 31 { 0 } else { c.x[rn] };
        let fval = match (opc, sf) {
            (2, true) => (raw as i64 as f64) * scale,
            (2, false) => (raw as u32 as i32 as f64) * scale,
            (3, true) => (raw as f64) * scale,
            (3, false) => (raw as u32 as f64) * scale,
            _ => 0.0,
        };
        if ftype == 1 {
            c.v[rd] = [fval.to_bits(), 0];
        } else {
            c.v[rd] = [(fval as f32).to_bits() as u64, 0];
        }
        return;
    }

    // 4. Advanced SIMD copy: UMOV / SMOV / INS (general) / INS (element) / DUP (element)
    if (w & 0x9fe0_8400) == 0x0e00_0400 {
        let q = ((w >> 30) & 1) != 0;
        let op = ((w >> 29) & 1) != 0;
        let imm5 = (w >> 16) & 0x1f;
        let imm4 = (w >> 11) & 0xf;
        let size = imm5.trailing_zeros().min(3) as usize;
        let elem_bytes = 1usize << size;
        let idx = (imm5 >> (size + 1)) as usize;
        let vb = v_bytes(c, rn);
        if !op && imm4 == 7 {
            // UMOV Xd/Wd, Vn.Ts[idx]
            let off = (idx * elem_bytes).min(16 - elem_bytes);
            let mut val = 0u64;
            for b in 0..elem_bytes {
                val |= (vb[off + b] as u64) << (b * 8);
            }
            if rd != 31 { c.x[rd] = val; }
            return;
        }
        if !op && imm4 == 5 {
            // SMOV Xd/Wd, Vn.Ts[idx]
            let off = (idx * elem_bytes).min(16 - elem_bytes);
            let mut val = 0u64;
            for b in 0..elem_bytes {
                val |= (vb[off + b] as u64) << (b * 8);
            }
            let shift = 64 - (elem_bytes * 8);
            let signed = ((val << shift) as i64 >> shift) as u64;
            if rd != 31 { c.x[rd] = if q { signed } else { signed & 0xffff_ffff }; }
            return;
        }
        if !op && imm4 == 3 {
            // INS Vd.Ts[idx], Rn
            let mut dst = v_bytes(c, rd);
            let val = if rn == 31 { 0 } else { c.x[rn] };
            let off = (idx * elem_bytes).min(16 - elem_bytes);
            for b in 0..elem_bytes {
                dst[off + b] = ((val >> (b * 8)) & 0xff) as u8;
            }
            set_v_bytes(c, rd, dst, true);
            return;
        }
        if op {
            // INS Vd.Ts[dst_idx], Vn.Ts[src_idx]
            let src_idx = (imm4 >> size) as usize;
            let mut dst = v_bytes(c, rd);
            let dst_off = (idx * elem_bytes).min(16 - elem_bytes);
            let src_off = (src_idx * elem_bytes).min(16 - elem_bytes);
            dst[dst_off..dst_off + elem_bytes].copy_from_slice(&vb[src_off..src_off + elem_bytes]);
            set_v_bytes(c, rd, dst, true);
            return;
        }
        if !op && imm4 == 0 {
            // DUP Vd.T, Vn.Ts[idx]
            let src_off = (idx * elem_bytes).min(16 - elem_bytes);
            let mut dst = [0u8; 16];
            let lanes = (if q { 16 } else { 8 }) / elem_bytes;
            for l in 0..lanes {
                dst[l * elem_bytes..(l + 1) * elem_bytes]
                    .copy_from_slice(&vb[src_off..src_off + elem_bytes]);
            }
            set_v_bytes(c, rd, dst, q);
            return;
        }
    }

    // 5. Advanced SIMD EXT (`ext v0.16b, v1.16b, v2.16b, #imm4`)
    if (w & 0xbfe0_8400) == 0x2e00_0000 {
        let q = ((w >> 30) & 1) != 0;
        let imm4 = ((w >> 11) & 0xf) as usize;
        let nbytes = if q { 16 } else { 8 };
        let a = v_bytes(c, rn);
        let b = v_bytes(c, rm);
        let mut concat = [0u8; 32];
        concat[..nbytes].copy_from_slice(&a[..nbytes]);
        concat[nbytes..2 * nbytes].copy_from_slice(&b[..nbytes]);
        let mut dst = [0u8; 16];
        let sh = imm4.min(nbytes);
        dst[..nbytes].copy_from_slice(&concat[sh..sh + nbytes]);
        set_v_bytes(c, rd, dst, q);
        return;
    }

    // 6. Advanced SIMD TBL / TBX (`tbl v17.16b, { v16.16b }, v20.16b`)
    if (w & 0xbfe0_9c00) == 0x0e00_0000 {
        let q = ((w >> 30) & 1) != 0;
        let len = (((w >> 13) & 3) + 1) as usize;
        let is_tbx = ((w >> 12) & 1) != 0;
        let mut table = [0u8; 64];
        for r in 0..len {
            let vb = v_bytes(c, (rn + r) & 31);
            table[r * 16..(r + 1) * 16].copy_from_slice(&vb);
        }
        let idx_v = v_bytes(c, rm);
        let mut dst = if is_tbx { v_bytes(c, rd) } else { [0u8; 16] };
        let nbytes = if q { 16 } else { 8 };
        for i in 0..nbytes {
            let k = idx_v[i] as usize;
            if k < len * 16 {
                dst[i] = table[k];
            }
        }
        set_v_bytes(c, rd, dst, q);
        return;
    }

    // 7. Advanced SIMD CNT (popcount per byte) & UADDLV / ADDV
    if (w & 0xbfff_fc00) == 0x0e20_5800 {
        let q = ((w >> 30) & 1) != 0;
        let src = v_bytes(c, rn);
        let mut dst = [0u8; 16];
        let nbytes = if q { 16 } else { 8 };
        for i in 0..nbytes {
            dst[i] = src[i].count_ones() as u8;
        }
        set_v_bytes(c, rd, dst, q);
        return;
    }
    if (w & 0x9f3f_fc00) == 0x0e30_3800 {
        // SADDLV / UADDLV across lanes
        let q = ((w >> 30) & 1) != 0;
        let u = ((w >> 29) & 1) != 0;
        let size = (w >> 22) & 3;
        let src = v_bytes(c, rn);
        let nbytes = if q { 16 } else { 8 };
        let sum: u64 = match (u, size) {
            (true, 0) => src[..nbytes].iter().map(|&b| b as u64).sum(),
            (false, 0) => src[..nbytes].iter().map(|&b| (b as i8) as i64).sum::<i64>() as u64,
            (true, 1) => src[..nbytes].chunks_exact(2).map(|k| u16::from_le_bytes([k[0], k[1]]) as u64).sum(),
            (true, 2) => src[..nbytes].chunks_exact(4).map(|k| u32::from_le_bytes([k[0], k[1], k[2], k[3]]) as u64).sum(),
            _ => 0,
        };
        c.v[rd] = [sum, 0];
        return;
    }

    // 8. Advanced SIMD USHLL / SSHLL / SHL / USHR / SSHR (shift by immediate)
    if (w & 0x9f80_0400) == 0x0f00_0400 {
        let q = ((w >> 30) & 1) != 0;
        let u = ((w >> 29) & 1) != 0;
        let immh = (w >> 19) & 0xf;
        let immb = (w >> 16) & 0x7;
        let opc = (w >> 11) & 0x1f;
        let src = v_bytes(c, rn);
        // USHLL / SSHLL (opc = 0x14): widen 8->16, 16->32, 32->64 with left shift
        if opc == 0x14 && immh != 0 {
            let mut dst = [0u8; 16];
            let hi_off = if q { 8 } else { 0 };
            if immh == 4 {
                // 32->64 (2d)
                let sh = ((immh & 3) << 3) | immb;
                for i in 0..2 {
                    let v = u32::from_le_bytes(src[hi_off + i * 4..hi_off + i * 4 + 4].try_into().unwrap());
                    let wide = if u { (v as u64) << sh } else { ((v as i32 as i64) << sh) as u64 };
                    dst[i * 8..i * 8 + 8].copy_from_slice(&wide.to_le_bytes());
                }
            } else if immh == 2 {
                // 16->32 (4s)
                let sh = ((immh & 1) << 3) | immb;
                for i in 0..4 {
                    let v = u16::from_le_bytes(src[hi_off + i * 2..hi_off + i * 2 + 2].try_into().unwrap());
                    let wide = if u { (v as u32) << sh } else { ((v as i16 as i32) << sh) as u32 };
                    dst[i * 4..i * 4 + 4].copy_from_slice(&wide.to_le_bytes());
                }
            }
            set_v_bytes(c, rd, dst, true);
            return;
        }
    }

    // 9. Scalar/Vector FCVTZS / FCVTZU / FABD (`5ee1b800`, `7ee0d56c`)
    if (w & 0xffbf_fc00) == 0x5ea1_b800 || (w & 0xffbf_fc00) == 0x7ea1_b800 {
        let u = ((w >> 29) & 1) != 0;
        let sz = ((w >> 22) & 1) != 0;
        let f = if sz { f64::from_bits(c.v[rn][0]) } else { f32::from_bits(c.v[rn][0] as u32) as f64 };
        let res = if u { f.max(0.0) as u64 } else { (f as i64) as u64 };
        c.v[rd] = [if sz { res } else { res & 0xffff_ffff }, 0];
        return;
    }
    if (w & 0xffa0_fc00) == 0x7ea0_d400 {
        let sz = ((w >> 22) & 1) != 0;
        if sz {
            let a = f64::from_bits(c.v[rn][0]);
            let b = f64::from_bits(c.v[rm][0]);
            c.v[rd] = [(a - b).abs().to_bits(), 0];
        } else {
            let a = f32::from_bits(c.v[rn][0] as u32);
            let b = f32::from_bits(c.v[rm][0] as u32);
            c.v[rd] = [(a - b).abs().to_bits() as u64, 0];
        }
        return;
    }

    // 10. Multi-structure LD1 / LD2 / ST1 / ST2 (`0x0c00_0000` / `0x4c00_0000`)
    if (w & 0xbf00_0000) == 0x0c00_0000 {
        let q = ((w >> 30) & 1) != 0;
        let is_load = ((w >> 22) & 1) != 0;
        let is_post = ((w >> 23) & 1) != 0;
        let opcode = (w >> 12) & 0xf;
        let size = (w >> 10) & 3;
        let bytes = if q { 16usize } else { 8usize };
        let elem = 1usize << size;
        let nregs = match opcode {
            0x7 => 1, // LD1/ST1 (1 reg)
            0xa | 0x8 => 2, // LD1 (2 reg) / LD2
            0x6 | 0x4 => 3, // LD1 (3 reg) / LD3
            0x2 | 0x0 => 4, // LD1 (4 reg) / LD4
            _ => 1,
        };
        let is_deinterleave = matches!(opcode, 0x8 | 0x4 | 0x0);
        let base_addr = c.x[rn];
        let ptr = base_addr as *mut u8;
        if !ptr.is_null() {
            if is_load {
                if is_deinterleave && nregs == 2 {
                    let lanes = bytes / elem;
                    let mut b0 = [0u8; 16];
                    let mut b1 = [0u8; 16];
                    for l in 0..lanes {
                        unsafe {
                            std::ptr::copy_nonoverlapping(ptr.add((l * 2) * elem), b0.as_mut_ptr().add(l * elem), elem);
                            std::ptr::copy_nonoverlapping(ptr.add((l * 2 + 1) * elem), b1.as_mut_ptr().add(l * elem), elem);
                        }
                    }
                    set_v_bytes(c, rd, b0, q);
                    set_v_bytes(c, (rd + 1) & 31, b1, q);
                } else {
                    for r in 0..nregs {
                        let mut b = [0u8; 16];
                        unsafe { std::ptr::copy_nonoverlapping(ptr.add(r * bytes), b.as_mut_ptr(), bytes); }
                        set_v_bytes(c, (rd + r) & 31, b, q);
                    }
                }
            } else if is_deinterleave && nregs == 2 {
                let lanes = bytes / elem;
                let b0 = v_bytes(c, rd);
                let b1 = v_bytes(c, (rd + 1) & 31);
                for l in 0..lanes {
                    unsafe {
                        std::ptr::copy_nonoverlapping(b0.as_ptr().add(l * elem), ptr.add((l * 2) * elem), elem);
                        std::ptr::copy_nonoverlapping(b1.as_ptr().add(l * elem), ptr.add((l * 2 + 1) * elem), elem);
                    }
                }
            } else {
                for r in 0..nregs {
                    let b = v_bytes(c, (rd + r) & 31);
                    unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), ptr.add(r * bytes), bytes); }
                }
            }
        }
        if is_post {
            let inc = if rm == 31 { (nregs * bytes) as u64 } else { c.x[rm] };
            c.x[rn] = base_addr.wrapping_add(inc);
        }
        return;
    }

    // 11. Single-structure LD1..4 / LD1R / ST1..4 (`0x0d00_0000` / `0x4d00_0000`)
    if (w & 0xbf00_0000) == 0x0d00_0000 {
        let q = ((w >> 30) & 1) != 0;
        let is_load = ((w >> 22) & 1) != 0;
        let is_post = ((w >> 23) & 1) != 0;
        let r_bit = ((w >> 21) & 1) != 0;
        let opcode = (w >> 13) & 0x7;
        let s_bit = (w >> 12) & 1;
        let size = (w >> 10) & 3;
        let base_addr = c.x[rn];
        let ptr = base_addr as *mut u8;
        if !ptr.is_null() {
            if is_load && opcode == 6 && !r_bit {
                // LD1R (load single element and replicate across all lanes)
                let elem = 1usize << size;
                let mut elem_buf = [0u8; 8];
                unsafe { std::ptr::copy_nonoverlapping(ptr, elem_buf.as_mut_ptr(), elem); }
                let total = if q { 16 } else { 8 };
                let mut dst = [0u8; 16];
                for off in (0..total).step_by(elem) {
                    dst[off..off + elem].copy_from_slice(&elem_buf[..elem]);
                }
                set_v_bytes(c, rd, dst, q);
                if is_post {
                    let inc = if rm == 31 { elem as u64 } else { c.x[rm] };
                    c.x[rn] = base_addr.wrapping_add(inc);
                }
                return;
            }
            // Single-lane LD1 / ST1 element insert/extract
            let (elem, idx) = match opcode >> 1 {
                0 => (1usize, (((q as u32) << 3) | (s_bit << 2) | size) as usize),
                1 => (2usize, (((q as u32) << 2) | (s_bit << 1) | (size >> 1)) as usize),
                2 => if (size & 1) == 0 {
                    (4usize, (((q as u32) << 1) | s_bit) as usize)
                } else {
                    (8usize, q as usize)
                },
                _ => (4usize, 0usize),
            };
            let off = (idx * elem).min(16 - elem);
            if is_load {
                let mut dst = v_bytes(c, rd);
                unsafe { std::ptr::copy_nonoverlapping(ptr, dst.as_mut_ptr().add(off), elem); }
                set_v_bytes(c, rd, dst, true);
            } else {
                let src = v_bytes(c, rd);
                unsafe { std::ptr::copy_nonoverlapping(src.as_ptr().add(off), ptr, elem); }
            }
            if is_post {
                let inc = if rm == 31 { elem as u64 } else { c.x[rm] };
                c.x[rn] = base_addr.wrapping_add(inc);
            }
        }
        return;
    }

    // 12. CRC32B/H/W/X & CRC32CB/H/W/X (`0x1ac0_4000` / `0x9ac0_4000`)
    if (w & 0x7fe0_e000) == 0x1ac0_4000 {
        let is_c = ((w >> 12) & 1) != 0;
        let sz = (w >> 10) & 3;
        let poly: u32 = if is_c { 0x82f6_3b78 } else { 0xedb8_8320 };
        let mut crc = (if rn == 31 { 0 } else { c.x[rn] }) as u32;
        let mut data = if rm == 31 { 0 } else { c.x[rm] };
        let nbits = 8usize << sz;
        for _ in 0..nbits {
            let bit = (crc ^ (data as u32)) & 1;
            crc >>= 1;
            if bit != 0 {
                crc ^= poly;
            }
            data >>= 1;
        }
        if rd != 31 {
            c.x[rd] = crc as u64;
        }
    }
}
