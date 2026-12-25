//! Spec-accurate AArch64 (ARM64 + ARM64e PAC) 32-bit instruction decoder.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShiftKind {
    Lsl,
    Lsr,
    Asr,
    Ror,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddrMode {
    UnsignedOffset,
    PreIndex,
    PostIndex,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemWidth {
    B,
    H,
    W,
    X,
    Sb32,
    Sb64,
    Sh32,
    Sh64,
    Sw64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtomicOp {
    Add,
    Swp,
    Cas,
    Clr,
    Eor,
    Set,
    Smax,
    Smin,
    Umax,
    Umin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VecArith {
    Add,
    Sub,
    Mul,
    And,
    Orr,
    Eor,
    Bic,
    Fadd,
    Fsub,
    Fmul,
    Fdiv,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum A64Insn {
    Nop,
    PacStrip,
    PacGa { rd: u8, rn: u8, rm: u8 },
    Barrier,
    Clrex,
    Svc(u16),
    Brk(u16),
    Mrs { rt: u8, sysreg: u16 },
    Msr { rt: u8, sysreg: u16 },

    // PC-relative
    Adr { rd: u8, imm: i64 },
    Adrp { rd: u8, imm: i64 },

    // Branches
    B { imm: i64 },
    Bl { imm: i64 },
    BCond { cond: u8, imm: i64 },
    Cbz { is64: bool, rt: u8, imm: i64 },
    Cbnz { is64: bool, rt: u8, imm: i64 },
    Tbz { rt: u8, bit: u8, imm: i64 },
    Tbnz { rt: u8, bit: u8, imm: i64 },
    Br { rn: u8 },
    Blr { rn: u8 },
    Ret { rn: u8 },

    // Immediate ALU & moves
    AddImm { is64: bool, set_flags: bool, rd: u8, rn: u8, imm: u64 },
    SubImm { is64: bool, set_flags: bool, rd: u8, rn: u8, imm: u64 },
    LogicImm { is64: bool, op: u8, rd: u8, rn: u8, imm: u64 }, // 0=AND, 1=ORR, 2=EOR, 3=ANDS
    MovWide { is64: bool, op: u8, rd: u8, imm16: u16, shift: u8 }, // 0=MOVN, 2=MOVZ, 3=MOVK
    Bitfield { is64: bool, op: u8, rd: u8, rn: u8, immr: u8, imms: u8 }, // 0=SBFM, 1=BFM, 2=UBFM
    Extr { is64: bool, rd: u8, rn: u8, rm: u8, imms: u8 },

    // Register ALU
    AddReg { is64: bool, set_flags: bool, rd: u8, rn: u8, rm: u8, shift: ShiftKind, amount: u8 },
    SubReg { is64: bool, set_flags: bool, rd: u8, rn: u8, rm: u8, shift: ShiftKind, amount: u8 },
    AddExt { is64: bool, set_flags: bool, sub: bool, rd: u8, rn: u8, rm: u8, option: u8, shift: u8 },
    LogicReg { is64: bool, op: u8, invert: bool, rd: u8, rn: u8, rm: u8, shift: ShiftKind, amount: u8 },
    Adc { is64: bool, set_flags: bool, sub: bool, rd: u8, rn: u8, rm: u8 },
    ShiftVar { is64: bool, kind: ShiftKind, rd: u8, rn: u8, rm: u8 },
    Madd { is64: bool, sub: bool, rd: u8, rn: u8, rm: u8, ra: u8 },
    MulLong { signed: bool, sub: bool, rd: u8, rn: u8, rm: u8, ra: u8 },
    MulHigh { signed: bool, rd: u8, rn: u8, rm: u8 },
    Div { is64: bool, signed: bool, rd: u8, rn: u8, rm: u8 },
    Unary { is64: bool, op: u8, rd: u8, rn: u8 }, // 0=RBIT, 1=REV16, 2=REV32, 3=REV64, 4=CLZ, 5=CLS
    CondSelect { is64: bool, op: u8, cond: u8, rd: u8, rn: u8, rm: u8 }, // 0=CSEL,1=CSINC,2=CSINV,3=CSNEG
    CondCmp { is64: bool, sub: bool, is_imm: bool, rn: u8, rm_or_imm: u8, cond: u8, nzcv: u8 },

    // Memory
    LdrImm { width: MemWidth, mode: AddrMode, rt: u8, rn: u8, offset: i64 },
    StrImm { width: MemWidth, mode: AddrMode, rt: u8, rn: u8, offset: i64 },
    LdrReg { width: MemWidth, rt: u8, rn: u8, rm: u8, option: u8, scale: u8 },
    StrReg { width: MemWidth, rt: u8, rn: u8, rm: u8, option: u8, scale: u8 },
    LdrLit { is64: bool, signed32: bool, is_vec: bool, size: u8, rt: u8, imm: i64 },
    Ldp { is64: bool, signed_w: bool, mode: AddrMode, rt: u8, rt2: u8, rn: u8, offset: i64 },
    Stp { is64: bool, mode: AddrMode, rt: u8, rt2: u8, rn: u8, offset: i64 },
    Ldxr { is64: bool, rt: u8, rn: u8 },
    Stxr { is64: bool, rs: u8, rt: u8, rn: u8 },
    LoadAcquire { width: MemWidth, rt: u8, rn: u8 },
    StoreRelease { width: MemWidth, rt: u8, rn: u8, offset: i64 },
    LdxrSmall { width: u8, rt: u8, rn: u8 },
    StxrSmall { width: u8, rs: u8, rt: u8, rn: u8 },
    Ldxp { is64: bool, rt: u8, rt2: u8, rn: u8 },
    Stxp { is64: bool, rs: u8, rt: u8, rt2: u8, rn: u8 },
    /// Compare and swap a pair of registers.
    Casp { is64: bool, rs: u8, rt: u8, rn: u8 },
    LseAtomic { width: u8, op: AtomicOp, rs: u8, rt: u8, rn: u8 }, // width: 1,2,4,8 bytes

    // Scalar FP
    FmovReg { is64: bool, rd: u8, rn: u8 },
    FmovGp { is64: bool, to_fp: bool, rd: u8, rn: u8 },
    FpArith { is64: bool, op: u8, rd: u8, rn: u8, rm: u8 }, // 0=MUL,1=DIV,2=ADD,3=SUB
    FpUnary { is64: bool, op: u8, rd: u8, rn: u8 }, // 0=ABS,1=NEG,2=SQRT,3=CVT_S_TO_D,4=CVT_D_TO_S
    /// `ra` plus or (`sub`) minus the product, the sum's sign first turned with `neg`.
    FpMadd { is64: bool, neg: bool, sub: bool, rd: u8, rn: u8, rm: u8, ra: u8 },
    Fcmp { is64: bool, zero: bool, rn: u8, rm: u8 },
    Fcsel { is64: bool, cond: u8, rd: u8, rn: u8, rm: u8 },
    FpToInt { fp64: bool, int64: bool, unsigned: bool, rd: u8, rn: u8 },
    IntToFp { fp64: bool, int64: bool, unsigned: bool, rd: u8, rn: u8 },

    // Vector / NEON (128-bit & 64-bit)
    LdrVec { bytes: u8, mode: AddrMode, vt: u8, rn: u8, offset: i64 },
    StrVec { bytes: u8, mode: AddrMode, vt: u8, rn: u8, offset: i64 },
    LdrVecReg { bytes: u8, vt: u8, rn: u8, rm: u8, option: u8, scale: u8 },
    StrVecReg { bytes: u8, vt: u8, rn: u8, rm: u8, option: u8, scale: u8 },
    LdpVec { bytes: u8, mode: AddrMode, vt: u8, vt2: u8, rn: u8, offset: i64 },
    StpVec { bytes: u8, mode: AddrMode, vt: u8, vt2: u8, rn: u8, offset: i64 },
    VecMovi { vd: u8, lo: u64, hi: u64 },
    VecOp { q: bool, size: u8, op: VecArith, vd: u8, vn: u8, vm: u8 },
    VecDup { q: bool, size: u8, vd: u8, rn: u8 },
    SimdExec(u32), // Spec-accurate complex NEON/FP/struct-ldst helper dispatch
    Udf(u16),      // Embedded jump-table / trap word in __TEXT,__text

    Unknown(u32),
}

#[inline]
fn sext(val: u64, bits: u32) -> i64 {
    let shift = 64 - bits;
    ((val << shift) as i64) >> shift
}

/// Decode ARM64 bitmask immediate (`N:immr:imms`).
pub fn decode_bitmask_imm(is64: bool, n: u32, immr: u32, imms: u32) -> Option<u64> {
    let len = 31u32.checked_sub(((n << 6) | (!imms & 0x3f)).leading_zeros())?;
    if len < 1 || (!is64 && len >= 6) {
        return None;
    }
    let levels = (1u32 << len) - 1;
    let s = imms & levels;
    if s == levels {
        return None;
    }
    let r = immr & levels;
    let esize = 1u32 << len;
    let welem = if s + 1 == 64 { u64::MAX } else { (1u64 << (s + 1)) - 1 };
    let rotated = if r == 0 {
        welem
    } else {
        let mask = if esize == 64 { u64::MAX } else { (1u64 << esize) - 1 };
        ((welem >> r) | (welem << (esize - r))) & mask
    };
    let mut pattern = 0u64;
    let mut pos = 0u32;
    let width = if is64 { 64 } else { 32 };
    while pos < width {
        pattern |= rotated << pos;
        pos += esize;
    }
    Some(pattern)
}

/// Decode a single 32-bit AArch64 instruction word.
pub fn decode(w: u32) -> A64Insn {
    if w == 0xd503_201f {
        return A64Insn::Nop;
    }
    let op0 = (w >> 25) & 0xf;

    match op0 {
        // UDF (permanently undefined / inline jump-table entries in __TEXT,__text)
        0x0 if (w >> 16) == 0 => A64Insn::Udf((w & 0xffff) as u16),
        // Data Processing - Immediate (100x)
        0x8 | 0x9 => decode_dp_imm(w),
        // Branches, Exception, System (101x)
        0xa | 0xb => decode_branch_sys(w),
        // Loads and Stores (x1x0)
        0x4 | 0x6 | 0xc | 0xe => decode_ldst(w),
        // Data Processing - Register (x101)
        0x5 | 0xd => decode_dp_reg(w),
        // Data Processing - Scalar FP and Advanced SIMD (x111)
        0x7 | 0xf => decode_fp_simd(w),
        _ => A64Insn::Unknown(w),
    }
}

fn decode_dp_imm(w: u32) -> A64Insn {
    let op0 = (w >> 23) & 0x7;
    let sf = ((w >> 31) & 1) != 0;
    let rd = (w & 0x1f) as u8;
    let rn = ((w >> 5) & 0x1f) as u8;

    match op0 {
        // PC-rel addressing: ADR / ADRP
        0 | 1 => {
            let immlo = ((w >> 29) & 0x3) as u64;
            let immhi = ((w >> 5) & 0x7_ffff) as u64;
            let imm21 = sext((immhi << 2) | immlo, 21);
            if sf {
                A64Insn::Adrp { rd, imm: imm21 << 12 }
            } else {
                A64Insn::Adr { rd, imm: imm21 }
            }
        }
        // Add/subtract (immediate)
        2 | 3 => {
            let sub = ((w >> 30) & 1) != 0;
            let set_flags = ((w >> 29) & 1) != 0;
            let shift = ((w >> 22) & 0x3) as u32;
            let imm12 = ((w >> 10) & 0xfff) as u64;
            let imm = if shift == 1 { imm12 << 12 } else { imm12 };
            if sub {
                A64Insn::SubImm { is64: sf, set_flags, rd, rn, imm }
            } else {
                A64Insn::AddImm { is64: sf, set_flags, rd, rn, imm }
            }
        }
        // Logical (immediate)
        4 => {
            let opc = ((w >> 29) & 0x3) as u8;
            let n = (w >> 22) & 1;
            let immr = (w >> 16) & 0x3f;
            let imms = (w >> 10) & 0x3f;
            if let Some(imm) = decode_bitmask_imm(sf, n, immr, imms) {
                A64Insn::LogicImm { is64: sf, op: opc, rd, rn, imm }
            } else {
                A64Insn::Unknown(w)
            }
        }
        // Move wide (MOVN / MOVZ / MOVK)
        5 => {
            let opc = ((w >> 29) & 0x3) as u8;
            let hw = ((w >> 21) & 0x3) as u8;
            let imm16 = ((w >> 5) & 0xffff) as u16;
            A64Insn::MovWide { is64: sf, op: opc, rd, imm16, shift: hw * 16 }
        }
        // Bitfield (SBFM / BFM / UBFM)
        6 => {
            let opc = ((w >> 29) & 0x3) as u8;
            let immr = ((w >> 16) & 0x3f) as u8;
            let imms = ((w >> 10) & 0x3f) as u8;
            A64Insn::Bitfield { is64: sf, op: opc, rd, rn, immr, imms }
        }
        // Extract (EXTR)
        7 => {
            let rm = ((w >> 16) & 0x1f) as u8;
            let imms = ((w >> 10) & 0x3f) as u8;
            A64Insn::Extr { is64: sf, rd, rn, rm, imms }
        }
        _ => A64Insn::Unknown(w),
    }
}

fn decode_branch_sys(w: u32) -> A64Insn {
    // Unconditional branch immediate: B (000101) / BL (100101)
    if (w & 0x7c00_0000) == 0x1400_0000 {
        let imm = sext((w & 0x03ff_ffff) as u64, 26) << 2;
        return if (w >> 31) != 0 {
            A64Insn::Bl { imm }
        } else {
            A64Insn::B { imm }
        };
    }

    // Compare & branch (CBZ / CBNZ)
    if (w & 0x7e00_0000) == 0x3400_0000 {
        let is64 = ((w >> 31) & 1) != 0;
        let nz = ((w >> 24) & 1) != 0;
        let imm = sext(((w >> 5) & 0x7_ffff) as u64, 19) << 2;
        let rt = (w & 0x1f) as u8;
        return if nz {
            A64Insn::Cbnz { is64, rt, imm }
        } else {
            A64Insn::Cbz { is64, rt, imm }
        };
    }

    // Test & branch (TBZ / TBNZ)
    if (w & 0x7e00_0000) == 0x3600_0000 {
        let b5 = ((w >> 31) & 1) as u8;
        let b40 = ((w >> 19) & 0x1f) as u8;
        let bit = (b5 << 5) | b40;
        let nz = ((w >> 24) & 1) != 0;
        let imm = sext(((w >> 5) & 0x3fff) as u64, 14) << 2;
        let rt = (w & 0x1f) as u8;
        return if nz {
            A64Insn::Tbnz { rt, bit, imm }
        } else {
            A64Insn::Tbz { rt, bit, imm }
        };
    }

    // Conditional branch immediate (B.cond)
    if (w & 0xff00_0010) == 0x5400_0000 {
        let imm = sext(((w >> 5) & 0x7_ffff) as u64, 19) << 2;
        let cond = (w & 0xf) as u8;
        return A64Insn::BCond { cond, imm };
    }

    // Exception generation: SVC / BRK / HLT
    if (w & 0xff00_0000) == 0xd400_0000 {
        let opc = (w >> 21) & 0x7;
        let ll = w & 0x3;
        let imm16 = ((w >> 5) & 0xffff) as u16;
        if opc == 0 && ll == 1 {
            return A64Insn::Svc(imm16);
        }
        if opc == 1 && ll == 0 {
            return A64Insn::Brk(imm16);
        }
    }

    // Hints, PACIASP/AUTIASP/BTI/YIELD/WFE/WFI/NOP
    if (w & 0xffff_f000) == 0xd503_2000 {
        return A64Insn::PacStrip;
    }

    if w & 0xffff_f0ff == 0xd503_305f {
        return A64Insn::Clrex;
    }

    // Barriers: DSB / DMB / ISB
    if (w & 0xffff_f01f) == 0xd503_301f {
        return A64Insn::Barrier;
    }

    // MRS / MSR
    if (w & 0xffd0_0000) == 0xd510_0000 {
        let is_mrs = ((w >> 21) & 1) != 0;
        let sysreg = ((w >> 5) & 0x7fff) as u16;
        let rt = (w & 0x1f) as u8;
        if !matches!(sysreg, 0x5e82 | 0x5e83 | 0x5a10) {
            return A64Insn::SimdExec(w);
        }
        return if is_mrs {
            A64Insn::Mrs { rt, sysreg }
        } else {
            A64Insn::Msr { rt, sysreg }
        };
    }

    // Cache operations and the instructions that change flags
    if (w & 0xfff0_0000) == 0xd500_0000 {
        return A64Insn::SimdExec(w);
    }

    // Unconditional branch register: BR, BLR, RET, BRAA/BRAB/BRAAZ/BRABZ, BLRAA/BLRAB/BLRAAZ/BLRABZ, RETAA, RETAB
    if (w & 0xfe1f_0000) == 0xd61f_0000 {
        let opc = (w >> 21) & 0xf;
        let rn = ((w >> 5) & 0x1f) as u8;
        match opc {
            0 | 8 => return A64Insn::Br { rn },  // BR / BRAAZ / BRABZ / BRAA / BRAB
            1 | 9 => return A64Insn::Blr { rn }, // BLR / BLRAAZ / BLRABZ / BLRAA / BLRAB
            2 => {
                // RET Xn (op3==0) vs RETAA (0xd65f0bff) / RETAB (0xd65f0fff):
                // ARMv8.3-A encodes RETAA/RETAB with bit 11 set and Rn=31; both return to X30 (LR).
                let target_rn = if (w & 0x0000_0800) != 0 { 30 } else { rn };
                return A64Insn::Ret { rn: target_rn };
            }
            4 => return A64Insn::Ret { rn: 30 }, // ERET / ERETAA / ERETAB
            _ => {}
        }
    }

    A64Insn::Unknown(w)
}

fn decode_ldst(w: u32) -> A64Insn {
    let op0 = (w >> 28) & 0xf;
    let op1 = (w >> 26) & 1;
    let op2 = (w >> 23) & 0x3;
    let op3 = (w >> 16) & 0x3f;
    let op4 = (w >> 10) & 0x3;

    // Load register (literal): xx01 1x00
    if (w & 0x3b00_0000) == 0x1800_0000 {
        let opc = ((w >> 30) & 0x3) as u8;
        let v = ((w >> 26) & 1) != 0;
        let imm = sext(((w >> 5) & 0x7_ffff) as u64, 19) << 2;
        let rt = (w & 0x1f) as u8;
        if !v && opc == 3 {
            return A64Insn::Nop; // PRFM literal
        }
        return A64Insn::LdrLit {
            is64: opc == 1,
            signed32: !v && opc == 2,
            is_vec: v,
            size: match opc { 0 => 4, 1 => 8, _ => 16 },
            rt,
            imm,
        };
    }

    // Compare and swap
    if (w & 0x3fa0_7c00) == 0x08a0_7c00 {
        let size = (w >> 30) & 0x3;
        let rs = ((w >> 16) & 0x1f) as u8;
        let rn = ((w >> 5) & 0x1f) as u8;
        let rt = (w & 0x1f) as u8;
        return A64Insn::LseAtomic {
            width: 1u8 << size,
            op: AtomicOp::Cas,
            rs,
            rt,
            rn,
        };
    }
    // Load/store exclusive & Load-Acquire / Store-Release (LDXR/STXR/LDAR/STLR/LDARB/STLRB/LDARH/STLRH)
    if (w & 0x3f00_0000) == 0x0800_0000 {
        let size = (w >> 30) & 0x3;
        let o2 = (w >> 23) & 1;
        let is_load = ((w >> 22) & 1) != 0;
        let rs = ((w >> 16) & 0x1f) as u8;
        let rn = ((w >> 5) & 0x1f) as u8;
        let rt = (w & 0x1f) as u8;
        let rt2 = ((w >> 10) & 0x1f) as u8;
        if o2 == 0 && ((w >> 21) & 1) != 0 {
            if size >= 2 {
                let is64 = size == 3;
                return if is_load { A64Insn::Ldxp { is64, rt, rt2, rn } } else { A64Insn::Stxp { is64, rs, rt, rt2, rn } };
            }
            if rt2 == 31 && (rs | rt) & 1 == 0 {
                return A64Insn::Casp { is64: size == 1, rs, rt, rn };
            }
            return A64Insn::Unknown(w);
        }
        if o2 == 1 && ((w >> 21) & 1) == 0 {
            // LDAR / STLR / LDARB / STLRB / LDARH / STLRH / LDLAR / STLLR
            let width = match size {
                0 => MemWidth::B,
                1 => MemWidth::H,
                2 => MemWidth::W,
                _ => MemWidth::X,
            };
            return if is_load {
                A64Insn::LoadAcquire { width, rt, rn }
            } else {
                A64Insn::StoreRelease { width, rt, rn, offset: 0 }
            };
        }
        if o2 == 0 && size >= 2 {
            return if is_load {
                A64Insn::Ldxr { is64: size == 3, rt, rn }
            } else {
                A64Insn::Stxr { is64: size == 3, rs, rt, rn }
            };
        }
        if o2 == 0 {
            let width = 1 << size;
            return if is_load { A64Insn::LdxrSmall { width, rt, rn } } else { A64Insn::StxrSmall { width, rs, rt, rn } };
        }
    }

    // LDAPUR* / STLUR*
    if (w & 0x3f20_0c00) == 0x1900_0000 {
        let size = (w >> 30) & 0x3;
        let offset = sext(((w >> 12) & 0x1ff) as u64, 9);
        let rn = ((w >> 5) & 0x1f) as u8;
        let rt = (w & 0x1f) as u8;
        let width = match (size, (w >> 22) & 3) {
            (0, 0 | 1) => MemWidth::B,
            (1, 0 | 1) => MemWidth::H,
            (2, 0 | 1) => MemWidth::W,
            (3, 0 | 1) => MemWidth::X,
            (0, 2) => MemWidth::Sb64,
            (0, _) => MemWidth::Sb32,
            (1, 2) => MemWidth::Sh64,
            (1, _) => MemWidth::Sh32,
            (2, 2) => MemWidth::Sw64,
            _ => return A64Insn::Unknown(w),
        };
        return if (w >> 22) & 3 == 0 {
            A64Insn::StoreRelease { width, rt, rn, offset }
        } else {
            // Loads are never moved ahead of older loads here.
            A64Insn::LdrImm { width, mode: AddrMode::UnsignedOffset, rt, rn, offset }
        };
    }

    // LDRAA / LDRAB: a load through a signed pointer. Pointers carry no signature here.
    if (w & 0xff20_0400) == 0xf820_0400 {
        let offset = sext((((w >> 22) & 1) << 9 | (w >> 12) & 0x1ff) as u64, 10) << 3;
        let mode = if (w >> 11) & 1 != 0 { AddrMode::PreIndex } else { AddrMode::UnsignedOffset };
        let (rn, rt) = (((w >> 5) & 0x1f) as u8, (w & 0x1f) as u8);
        return A64Insn::LdrImm { width: MemWidth::X, mode, rt, rn, offset };
    }

    // ARMv8.3-RCPC LDAPR / LDAPRB / LDAPRH (`xx11 1000 1011 1111 1100 00..`)
    if (w & 0x3fff_fc00) == 0x38bf_c000 {
        let size = (w >> 30) & 0x3;
        let rn = ((w >> 5) & 0x1f) as u8;
        let rt = (w & 0x1f) as u8;
        let width = match size {
            0 => MemWidth::B,
            1 => MemWidth::H,
            2 => MemWidth::W,
            _ => MemWidth::X,
        };
        return A64Insn::LoadAcquire { width, rt, rn };
    }

    // Advanced SIMD multi-structure (0x0c) & single-structure LD1..4/LD1R/ST1..4 (0x0d)
    if (w & 0xbe00_0000) == 0x0c00_0000 {
        return A64Insn::SimdExec(w);
    }

    // Atomic changes in place
    if (w & 0x3f20_0c00) == 0x3820_0000 {
        let size = (w >> 30) & 0x3;
        let opc = (w >> 12) & 0x7;
        let rs = ((w >> 16) & 0x1f) as u8;
        let rn = ((w >> 5) & 0x1f) as u8;
        let rt = (w & 0x1f) as u8;
        let op = match ((w >> 15) & 1, opc) {
            (0, 0) => Some(AtomicOp::Add),
            (0, 1) => Some(AtomicOp::Clr),
            (0, 2) => Some(AtomicOp::Eor),
            (0, 3) => Some(AtomicOp::Set),
            (0, 4) => Some(AtomicOp::Smax),
            (0, 5) => Some(AtomicOp::Smin),
            (0, 6) => Some(AtomicOp::Umax),
            (0, _) => Some(AtomicOp::Umin),
            (_, 0) => Some(AtomicOp::Swp),
            _ => None,
        };
        if let Some(op) = op {
            return A64Insn::LseAtomic {
                width: 1u8 << size,
                op,
                rs,
                rt,
                rn,
            };
        }
    }

    // Load/store register pair (LDP / STP / LDNP / STNP)
    if (op0 & 0x3) == 0x2 {
        let opc = (w >> 30) & 0x3;
        let v = op1 != 0;
        let mode = match (w >> 23) & 0x3 {
            1 => AddrMode::PostIndex,
            3 => AddrMode::PreIndex,
            _ => AddrMode::UnsignedOffset,
        };
        let is_load = ((w >> 22) & 1) != 0;
        let imm7 = sext(((w >> 15) & 0x7f) as u64, 7);
        let rt2 = ((w >> 10) & 0x1f) as u8;
        let rn = ((w >> 5) & 0x1f) as u8;
        let rt = (w & 0x1f) as u8;

        if v {
            let bytes: u8 = match opc {
                0 => 4,
                1 => 8,
                2 => 16,
                _ => return A64Insn::Unknown(w),
            };
            let offset = imm7 * (bytes as i64);
            return if is_load {
                A64Insn::LdpVec { bytes, mode, vt: rt, vt2: rt2, rn, offset }
            } else {
                A64Insn::StpVec { bytes, mode, vt: rt, vt2: rt2, rn, offset }
            };
        } else {
            if opc == 3 || opc == 1 && !is_load {
                return A64Insn::Unknown(w);
            }
            let is64 = opc == 2;
            let signed_w = opc == 1;
            let scale = if is64 { 8 } else { 4 };
            let offset = imm7 * scale;
            return if is_load {
                A64Insn::Ldp { is64, signed_w, mode, rt, rt2, rn, offset }
            } else {
                A64Insn::Stp { is64, mode, rt, rt2, rn, offset }
            };
        }
    }

    // Load/store register (unsigned immediate, unscaled, pre/post-index, register offset)
    if (op0 & 0x3) == 0x3 {
        let size = (w >> 30) & 0x3;
        let v = op1 != 0;
        let opc = (w >> 22) & 0x3;
        let rn = ((w >> 5) & 0x1f) as u8;
        let rt = (w & 0x1f) as u8;

        // PRFM
        if !v && size == 3 && opc == 2 {
            return A64Insn::Nop;
        }

        let is_unsigned_imm = (op2 & 2) != 0;
        let is_reg_offset = !is_unsigned_imm && (op3 & 0x20) != 0 && op4 == 2;
        let is_unscaled_or_idx = !is_unsigned_imm && (op3 & 0x20) == 0;

        if v {
            let is_128 = size == 0 && (opc & 2) != 0;
            let bytes: u8 = if is_128 { 16 } else { 1u8 << size };
            let is_load = (opc & 1) != 0;
            if is_reg_offset {
                let rm = ((w >> 16) & 0x1f) as u8;
                let option = ((w >> 13) & 0x7) as u8;
                let s = ((w >> 12) & 1) as u8;
                let scale = if s != 0 { if is_128 { 4 } else { size as u8 } } else { 0 };
                return if is_load {
                    A64Insn::LdrVecReg { bytes, vt: rt, rn, rm, option, scale }
                } else {
                    A64Insn::StrVecReg { bytes, vt: rt, rn, rm, option, scale }
                };
            }
            let (mode, offset) = if is_unsigned_imm {
                let imm12 = ((w >> 10) & 0xfff) as i64;
                (AddrMode::UnsignedOffset, imm12 * (bytes as i64))
            } else if is_unscaled_or_idx {
                let imm9 = sext(((w >> 12) & 0x1ff) as u64, 9);
                let m = match op4 {
                    1 => AddrMode::PostIndex,
                    3 => AddrMode::PreIndex,
                    _ => AddrMode::UnsignedOffset,
                };
                (m, imm9)
            } else {
                return A64Insn::Unknown(w);
            };
            return if is_load {
                A64Insn::LdrVec { bytes, mode, vt: rt, rn, offset }
            } else {
                A64Insn::StrVec { bytes, mode, vt: rt, rn, offset }
            };
        }

        let (is_load, width) = match (size, opc) {
            (0, 0) => (false, MemWidth::B),
            (0, 1) => (true, MemWidth::B),
            (0, 2) => (true, MemWidth::Sb64),
            (0, 3) => (true, MemWidth::Sb32),
            (1, 0) => (false, MemWidth::H),
            (1, 1) => (true, MemWidth::H),
            (1, 2) => (true, MemWidth::Sh64),
            (1, 3) => (true, MemWidth::Sh32),
            (2, 0) => (false, MemWidth::W),
            (2, 1) => (true, MemWidth::W),
            (2, 2) => (true, MemWidth::Sw64),
            (3, 0) => (false, MemWidth::X),
            (3, 1) => (true, MemWidth::X),
            _ => return A64Insn::Unknown(w),
        };

        if is_unsigned_imm {
            let imm12 = ((w >> 10) & 0xfff) as i64;
            let offset = imm12 << size;
            return if is_load {
                A64Insn::LdrImm { width, mode: AddrMode::UnsignedOffset, rt, rn, offset }
            } else {
                A64Insn::StrImm { width, mode: AddrMode::UnsignedOffset, rt, rn, offset }
            };
        }
        if is_unscaled_or_idx {
            let imm9 = sext(((w >> 12) & 0x1ff) as u64, 9);
            let mode = match op4 {
                1 => AddrMode::PostIndex,
                3 => AddrMode::PreIndex,
                _ => AddrMode::UnsignedOffset,
            };
            return if is_load {
                A64Insn::LdrImm { width, mode, rt, rn, offset: imm9 }
            } else {
                A64Insn::StrImm { width, mode, rt, rn, offset: imm9 }
            };
        }
        if is_reg_offset {
            let rm = ((w >> 16) & 0x1f) as u8;
            let option = ((w >> 13) & 0x7) as u8;
            let s = ((w >> 12) & 1) as u8;
            let scale = if s != 0 { size as u8 } else { 0 };
            return if is_load {
                A64Insn::LdrReg { width, rt, rn, rm, option, scale }
            } else {
                A64Insn::StrReg { width, rt, rn, rm, option, scale }
            };
        }
    }

    A64Insn::Unknown(w)
}

fn decode_dp_reg(w: u32) -> A64Insn {
    let sf = ((w >> 31) & 1) != 0;
    let op0 = (w >> 30) & 1;
    let op1 = (w >> 28) & 1;
    let op2 = (w >> 21) & 0xf;
    let rd = (w & 0x1f) as u8;
    let rn = ((w >> 5) & 0x1f) as u8;
    let rm = ((w >> 16) & 0x1f) as u8;

    // Logical (shifted register): x..01010
    if op1 == 0 && (op2 & 0x8) == 0 {
        let opc = ((w >> 29) & 0x3) as u8;
        let shift = match (w >> 22) & 0x3 {
            0 => ShiftKind::Lsl,
            1 => ShiftKind::Lsr,
            2 => ShiftKind::Asr,
            _ => ShiftKind::Ror,
        };
        let invert = ((w >> 21) & 1) != 0;
        let amount = ((w >> 10) & 0x3f) as u8;
        return A64Insn::LogicReg {
            is64: sf,
            op: opc,
            invert,
            rd,
            rn,
            rm,
            shift,
            amount,
        };
    }

    // Add/subtract (shifted register)
    if op1 == 0 && (op2 & 0x9) == 0x8 {
        let sub = op0 != 0;
        let set_flags = ((w >> 29) & 1) != 0;
        let shift = match (w >> 22) & 0x3 {
            0 => ShiftKind::Lsl,
            1 => ShiftKind::Lsr,
            2 => ShiftKind::Asr,
            _ => ShiftKind::Lsl,
        };
        let amount = ((w >> 10) & 0x3f) as u8;
        return if sub {
            A64Insn::SubReg { is64: sf, set_flags, rd, rn, rm, shift, amount }
        } else {
            A64Insn::AddReg { is64: sf, set_flags, rd, rn, rm, shift, amount }
        };
    }

    // Add/subtract (extended register)
    if op1 == 0 && (op2 & 0x9) == 0x9 {
        let sub = op0 != 0;
        let set_flags = ((w >> 29) & 1) != 0;
        let option = ((w >> 13) & 0x7) as u8;
        let shift = ((w >> 10) & 0x7) as u8;
        return A64Insn::AddExt { is64: sf, set_flags, sub, rd, rn, rm, option, shift };
    }

    // Add/subtract with carry (ADC/ADCS/SBC/SBCS)
    if op1 == 1 && op2 == 0 {
        if (w >> 10) & 0x3f != 0 {
            return A64Insn::SimdExec(w); // RMIF / SETF8 / SETF16
        }
        let sub = op0 != 0;
        let set_flags = ((w >> 29) & 1) != 0;
        return A64Insn::Adc { is64: sf, set_flags, sub, rd, rn, rm };
    }

    // Conditional compare (CCMN / CCMP)
    if op1 == 1 && op2 == 2 {
        let sub = op0 != 0;
        let is_imm = ((w >> 11) & 1) != 0;
        let cond = ((w >> 12) & 0xf) as u8;
        let nzcv = (w & 0xf) as u8;
        return A64Insn::CondCmp {
            is64: sf,
            sub,
            is_imm,
            rn,
            rm_or_imm: rm,
            cond,
            nzcv,
        };
    }

    // Conditional select (CSEL / CSINC / CSINV / CSNEG)
    if op1 == 1 && op2 == 4 {
        let inv = op0 as u8;
        let inc = ((w >> 10) & 1) as u8;
        let cond = ((w >> 12) & 0xf) as u8;
        return A64Insn::CondSelect {
            is64: sf,
            op: (inv << 1) | inc,
            cond,
            rd,
            rn,
            rm,
        };
    }

    // Data processing (2 source): UDIV/SDIV/LSLV/LSRV/ASRV/RORV/CRC32* (bit 30 == 0)
    if op1 == 1 && op2 == 6 && ((w >> 30) & 1) == 0 {
        let opcode = (w >> 10) & 0x3f;
        match opcode {
            2 => return A64Insn::Div { is64: sf, signed: false, rd, rn, rm },
            3 => return A64Insn::Div { is64: sf, signed: true, rd, rn, rm },
            8 => return A64Insn::ShiftVar { is64: sf, kind: ShiftKind::Lsl, rd, rn, rm },
            9 => return A64Insn::ShiftVar { is64: sf, kind: ShiftKind::Lsr, rd, rn, rm },
            10 => return A64Insn::ShiftVar { is64: sf, kind: ShiftKind::Asr, rd, rn, rm },
            11 => return A64Insn::ShiftVar { is64: sf, kind: ShiftKind::Ror, rd, rn, rm },
            12 if sf => return A64Insn::PacGa { rd, rn, rm }, // PACGA Xd, Xn, Xm/SP
            16..=23 => return A64Insn::SimdExec(w), // CRC32B/H/W/X & CRC32CB/H/W/X
            _ => {}
        }
    }

    // Data processing (1 source): RBIT/REV/CLZ/CLS and PACIA/AUTIA/XPACI
    if op1 == 1 && op2 == 6 && ((w >> 30) & 1) == 1 {
        let opcode2 = (w >> 16) & 0x1f;
        let opcode = (w >> 10) & 0x3f;
        if opcode2 == 1 {
            return A64Insn::PacStrip;
        }
        if opcode2 == 0 && opcode <= 5 {
            return A64Insn::Unary { is64: sf, op: opcode as u8, rd, rn };
        }
    }

    // Data processing (3 source): MADD/MSUB/SMADDL/UMADDL/SMULH/UMULH
    if op1 == 1 && (op2 & 0x8) != 0 {
        let op31 = (w >> 21) & 0x7;
        let o0 = ((w >> 15) & 1) != 0;
        let ra = ((w >> 10) & 0x1f) as u8;
        match op31 {
            0 => return A64Insn::Madd { is64: sf, sub: o0, rd, rn, rm, ra },
            1 => return A64Insn::MulLong { signed: true, sub: o0, rd, rn, rm, ra },
            2 => return A64Insn::MulHigh { signed: true, rd, rn, rm },
            5 => return A64Insn::MulLong { signed: false, sub: o0, rd, rn, rm, ra },
            6 => return A64Insn::MulHigh { signed: false, rd, rn, rm },
            _ => {}
        }
    }

    A64Insn::Unknown(w)
}

fn decode_fp_simd(w: u32) -> A64Insn {
    let rd = (w & 0x1f) as u8;
    let rn = ((w >> 5) & 0x1f) as u8;
    let rm = ((w >> 16) & 0x1f) as u8;

    // Constants: FMOV, MOVI and MVNI, except those that change what is in the register
    let cmode = (w >> 12) & 0xf;
    if (w & 0xff20_1fe0) == 0x1e20_1000 || (w & 0x9ff8_0400) == 0x0f00_0400 && (cmode >= 12 || cmode & 1 == 0) {
        let mut c = crate::context::Arm64Context::default();
        return match crate::simd_exec::execute(&mut c, w) {
            Ok(()) => A64Insn::VecMovi { vd: rd, lo: c.v[rd as usize][0], hi: c.v[rd as usize][1] },
            Err(_) => A64Insn::Unknown(w),
        };
    }

    // Conversion between FP and integer + FMOV GP <-> FP + FRINT/rounding FCVT + fixed-point UCVTF/SCVTF
    if (w & 0x7f20_fc00) == 0x1e20_0000 {
        let sf = ((w >> 31) & 1) != 0;
        let ftype = (w >> 22) & 0x3;
        let rmode = (w >> 19) & 0x3;
        let opcode = (w >> 16) & 0x7;
        let fp64 = ftype == 1;
        if ftype <= 1 {
            match (rmode, opcode) {
                (0, 6 | 7) if sf != fp64 => return A64Insn::Unknown(w),
                (0, 6) => return A64Insn::FmovGp { is64: fp64, to_fp: false, rd, rn },
                (0, 7) => return A64Insn::FmovGp { is64: fp64, to_fp: true, rd, rn },
                (3, 0) => return A64Insn::FpToInt { fp64, int64: sf, unsigned: false, rd, rn },
                (3, 1) => return A64Insn::FpToInt { fp64, int64: sf, unsigned: true, rd, rn },
                (0, 2) => return A64Insn::IntToFp { fp64, int64: sf, unsigned: false, rd, rn },
                (0, 3) => return A64Insn::IntToFp { fp64, int64: sf, unsigned: true, rd, rn },
                _ => return A64Insn::SimdExec(w), // FCVTNS/NU/PS/PU/MS/MU/AS/AU, FJCVTZS
            }
        }
    }
    if (w & 0x7f20_0000) == 0x1e00_0000 {
        return A64Insn::SimdExec(w); // Fixed-point SCVTF/UCVTF/FCVTZS/FCVTZU
    }

    // Scalar FP 1-source: FMOV/FABS/FNEG/FSQRT/FCVT/FRINT*
    if (w & 0xff20_7c00) == 0x1e20_4000 {
        let ftype = (w >> 22) & 0x3;
        let opcode = (w >> 15) & 0x3f;
        let is64 = ftype == 1;
        match (ftype, opcode) {
            (0 | 1, 0) => return A64Insn::FmovReg { is64, rd, rn },
            (0 | 1, 1) => return A64Insn::FpUnary { is64, op: 0, rd, rn },
            (0 | 1, 2) => return A64Insn::FpUnary { is64, op: 1, rd, rn },
            (0 | 1, 3) => return A64Insn::FpUnary { is64, op: 2, rd, rn },
            (0, 5) => return A64Insn::FpUnary { is64: false, op: 3, rd, rn }, // FCVT D, S
            (1, 4) => return A64Insn::FpUnary { is64: true, op: 4, rd, rn },  // FCVT S, D
            _ => return A64Insn::SimdExec(w), // FRINTN/P/M/Z/A/X/I, F16 conversions
        }
    }

    // Scalar FP compare: FCMP / FCMPE
    if (w & 0xff20_fc07) == 0x1e20_2000 {
        let ftype = (w >> 22) & 0x3;
        let zero = ((w >> 3) & 1) != 0;
        if ftype <= 1 {
            return A64Insn::Fcmp { is64: ftype == 1, zero, rn, rm };
        }
    }

    // Scalar FP 2-source: FMUL/FDIV/FADD/FSUB/FMAX/FMIN/FMAXNM/FMINNM/FNMUL
    if (w & 0xff20_0c00) == 0x1e20_0800 {
        let ftype = (w >> 22) & 0x3;
        let opcode = ((w >> 12) & 0xf) as u8;
        if ftype <= 1 && opcode <= 3 {
            return A64Insn::FpArith { is64: ftype == 1, op: opcode, rd, rn, rm };
        }
        return A64Insn::SimdExec(w);
    }

    // Scalar FP conditional select / conditional compare
    if (w & 0xff20_0c00) == 0x1e20_0c00 {
        let ftype = (w >> 22) & 0x3;
        let cond = ((w >> 12) & 0xf) as u8;
        if ftype <= 1 {
            return A64Insn::Fcsel { is64: ftype == 1, cond, rd, rn, rm };
        }
    }
    if (w & 0xff20_0c00) == 0x1e20_0400 {
        return A64Insn::SimdExec(w); // FCCMP / FCCMPE
    }

    // Scalar FP 3-source: FMADD / FMSUB / FNMADD / FNMSUB
    if (w & 0xff00_0000) == 0x1f00_0000 {
        let ftype = (w >> 22) & 0x3;
        let o0 = ((w >> 15) & 1) != 0;
        let ra = ((w >> 10) & 0x1f) as u8;
        if ftype <= 1 {
            let neg = ((w >> 21) & 1) != 0;
            return A64Insn::FpMadd { is64: ftype == 1, neg, sub: o0, rd, rn, rm, ra };
        }
    }

    // Advanced SIMD three same (vector ADD, SUB, MUL, AND, ORR, EOR, BIC, FADD, FSUB, FMUL, FDIV)
    if (w & 0x9f20_0400) == 0x0e20_0400 {
        let q = ((w >> 30) & 1) != 0;
        let u = ((w >> 29) & 1) != 0;
        let size = ((w >> 22) & 0x3) as u8;
        let opcode = (w >> 11) & 0x1f;
        let op = match (u, opcode) {
            (false, 0x10) => Some(VecArith::Add),
            (true, 0x10) => Some(VecArith::Sub),
            (false, 0x13) if size == 1 || size == 2 => Some(VecArith::Mul),
            (false, 0x03) if size == 0 => Some(VecArith::And),
            (false, 0x03) if size == 1 => Some(VecArith::Bic),
            (false, 0x03) if size == 2 => Some(VecArith::Orr),
            (true, 0x03) if size == 0 => Some(VecArith::Eor),
            (false, 0x1a) if (size & 2) == 0 => Some(VecArith::Fadd),
            (false, 0x1a) if (size & 2) != 0 => Some(VecArith::Fsub),
            (true, 0x1b) if (size & 2) == 0 => Some(VecArith::Fmul),
            (true, 0x1f) if (size & 2) == 0 => Some(VecArith::Fdiv),
            _ => None,
        };
        if let Some(op) = op {
            return A64Insn::VecOp { q, size, op, vd: rd, vn: rn, vm: rm };
        }
    }

    // Advanced SIMD DUP (general)
    if (w & 0xbfe0_fc00) == 0x0e00_0c00 && (w >> 16) & 0xf != 0 {
        let q = ((w >> 30) & 1) != 0;
        let imm5 = (w >> 16) & 0x1f;
        let size = imm5.trailing_zeros().min(3) as u8;
        return A64Insn::VecDup { q, size, vd: rd, rn };
    }

    // Everything else runs in `simd_exec`, which also stops at instructions that do not exist.
    A64Insn::SimdExec(w)
}

/// Group unknown 32-bit ARM64 words by their opcode signature and return `(example_word, count)` sorted descending.
pub fn summarize_unknown_opcodes(text_bytes: &[u8]) -> Vec<(u32, usize)> {
    let mut groups = std::collections::HashMap::<u32, (u32, usize)>::new();
    for chunk in text_bytes.chunks_exact(4) {
        let w = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        if matches!(decode(w), A64Insn::Unknown(_)) {
            let key = w & 0xffe0_fc00;
            let entry = groups.entry(key).or_insert((w, 0));
            entry.1 += 1;
        }
    }
    let mut out: Vec<(u32, usize)> = groups.into_values().collect();
    out.sort_by(|a, b| b.1.cmp(&a.1));
    out
}

#[cfg(test)]
mod arm64e_tests {
    use super::*;

    #[test]
    fn arm64e_pac_and_pauth_instructions_decode_cleanly() {
        // RETAA (0xd65f0bff) and RETAB (0xd65f0fff) must return to X30 (LR), NOT X31 (SP).
        assert_eq!(decode(0xd65f_0bff), A64Insn::Ret { rn: 30 });
        assert_eq!(decode(0xd65f_0fff), A64Insn::Ret { rn: 30 });
        // Standard RET X30 and RET X16
        assert_eq!(decode(0xd65f_03c0), A64Insn::Ret { rn: 30 });
        assert_eq!(decode(0xd65f_0200), A64Insn::Ret { rn: 16 });
        // PACIASP / AUTIASP / PACIBSP / AUTIBSP / XPACLRI hints
        assert_eq!(decode(0xd503_233f), A64Insn::PacStrip);
        assert_eq!(decode(0xd503_23bf), A64Insn::PacStrip);
        assert_eq!(decode(0xd503_237f), A64Insn::PacStrip);
        assert_eq!(decode(0xd503_23ff), A64Insn::PacStrip);
        assert_eq!(decode(0xd503_20ff), A64Insn::PacStrip);
        // BRAAZ X8 / BRABZ X9 / BRAA X16, X17 / BRAB X16, X17
        assert_eq!(decode(0xd61f_091f), A64Insn::Br { rn: 8 });
        assert_eq!(decode(0xd61f_0d3f), A64Insn::Br { rn: 9 });
        assert_eq!(decode(0xd71f_0a11), A64Insn::Br { rn: 16 });
        assert_eq!(decode(0xd71f_0e11), A64Insn::Br { rn: 16 });
        // BLRAAZ X8 / BLRABZ X9 / BLRAA X16, X17 / BLRAB X16, X17
        assert_eq!(decode(0xd63f_091f), A64Insn::Blr { rn: 8 });
        assert_eq!(decode(0xd63f_0d3f), A64Insn::Blr { rn: 9 });
        assert_eq!(decode(0xd73f_0a11), A64Insn::Blr { rn: 16 });
        assert_eq!(decode(0xd73f_0e11), A64Insn::Blr { rn: 16 });
        // PACIA X0, X1 / AUTIA X0, X1 / XPACI X0 / XPACD X0
        assert_eq!(decode(0xdac1_0020), A64Insn::PacStrip);
        assert_eq!(decode(0xdac1_1020), A64Insn::PacStrip);
        assert_eq!(decode(0xdac1_43e0), A64Insn::PacStrip);
        assert_eq!(decode(0xdac1_47e0), A64Insn::PacStrip);
        // PACGA X0, X1, X2 and PACGA X0, X1, SP
        assert_eq!(decode(0x9ac2_3020), A64Insn::PacGa { rd: 0, rn: 1, rm: 2 });
        assert_eq!(decode(0x9adf_3020), A64Insn::PacGa { rd: 0, rn: 1, rm: 31 });
        // LDRAA X8, [X0, #16] and LDRAB X8, [X0, #-8]!
        assert_eq!(
            decode(0xf820_2408),
            A64Insn::LdrImm { width: MemWidth::X, mode: AddrMode::UnsignedOffset, rt: 8, rn: 0, offset: 16 }
        );
        assert_eq!(
            decode(0xf8ff_fc08),
            A64Insn::LdrImm { width: MemWidth::X, mode: AddrMode::PreIndex, rt: 8, rn: 0, offset: -8 }
        );
    }
}
