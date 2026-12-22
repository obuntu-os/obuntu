//! x86-64 machine-code assembler for Obuntu Rosetta's A64 -> x86-64 JIT.
//!
//! Covers 64/32/16/8-bit integer ops, shifts, bit ops, atomics (LOCK prefix),
//! SSE2/SSSE3/SSE4.1/SSE4.2 scalar and packed vector ops, labels, and
//! relocation records for the on-disk translation cache.

#![allow(dead_code)]

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Reg {
    Rax = 0,
    Rcx = 1,
    Rdx = 2,
    Rbx = 3,
    Rsp = 4,
    Rbp = 5,
    Rsi = 6,
    Rdi = 7,
    R8 = 8,
    R9 = 9,
    R10 = 10,
    R11 = 11,
    R12 = 12,
    R13 = 13,
    R14 = 14,
    R15 = 15,
}

impl Reg {
    #[inline]
    pub fn id(self) -> u8 {
        self as u8
    }
    #[inline]
    pub fn lo(self) -> u8 {
        (self as u8) & 7
    }
    #[inline]
    pub fn hi(self) -> u8 {
        (self as u8) >> 3
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Xmm {
    Xmm0 = 0,
    Xmm1 = 1,
    Xmm2 = 2,
    Xmm3 = 3,
    Xmm4 = 4,
    Xmm5 = 5,
    Xmm6 = 6,
    Xmm7 = 7,
    Xmm8 = 8,
    Xmm9 = 9,
    Xmm10 = 10,
    Xmm11 = 11,
    Xmm12 = 12,
    Xmm13 = 13,
    Xmm14 = 14,
    Xmm15 = 15,
}

impl Xmm {
    #[inline]
    pub fn id(self) -> u8 {
        self as u8
    }
    #[inline]
    pub fn lo(self) -> u8 {
        (self as u8) & 7
    }
    #[inline]
    pub fn hi(self) -> u8 {
        (self as u8) >> 3
    }
}

/// x86 condition codes (matching opcode low nibble).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Cc {
    O = 0x0,
    No = 0x1,
    B = 0x2,  // CF=1 (unsigned <)
    Ae = 0x3, // CF=0 (unsigned >=)
    E = 0x4,  // ZF=1
    Ne = 0x5, // ZF=0
    Be = 0x6, // CF=1 || ZF=1 (unsigned <=)
    A = 0x7,  // CF=0 && ZF=0 (unsigned >)
    S = 0x8,  // SF=1
    Ns = 0x9, // SF=0
    P = 0xa,  // PF=1
    Np = 0xb, // PF=0
    L = 0xc,  // SF!=OF (signed <)
    Ge = 0xd, // SF==OF (signed >=)
    Le = 0xe, // ZF=1 || SF!=OF (signed <=)
    G = 0xf,  // ZF=0 && SF==OF (signed >)
}

impl Cc {
    #[inline]
    pub fn invert(self) -> Cc {
        unsafe { std::mem::transmute((self as u8) ^ 1) }
    }
}

/// Memory operand.
#[derive(Clone, Copy, Debug)]
pub enum Mem {
    BaseDisp(Reg, i32),
    Sib { base: Reg, index: Reg, scale: u8, disp: i32 },
    RipDisp(i32),
}

impl Mem {
    #[inline]
    pub fn base(r: Reg) -> Self {
        Mem::BaseDisp(r, 0)
    }
    #[inline]
    pub fn disp(r: Reg, d: i32) -> Self {
        Mem::BaseDisp(r, d)
    }
    #[inline]
    pub fn sib(base: Reg, index: Reg, scale: u8, disp: i32) -> Self {
        debug_assert!(index != Reg::Rsp && matches!(scale, 1 | 2 | 4 | 8));
        Mem::Sib { base, index, scale, disp }
    }
}

/// Relocation kind embedded in generated machine code (for on-disk translation cache).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RelocKind {
    /// Patch imm64 with `image_base.wrapping_add(addend as u64)`.
    ImageBase = 1,
    /// Patch imm64 with allocated chaining slot address for exit index `addend as u8`.
    ExitSlot = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reloc {
    pub code_off: u32,
    pub kind: RelocKind,
    pub addend: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Label(usize);

struct LabelState {
    pos: Option<usize>,
    patches: Vec<usize>, // offsets of 4-byte rel32 fields
}

pub struct Asm {
    pub buf: Vec<u8>,
    pub relocs: Vec<Reloc>,
    labels: Vec<LabelState>,
}

impl Asm {
    pub fn new() -> Self {
        Asm { buf: Vec::with_capacity(512), relocs: Vec::new(), labels: Vec::new() }
    }

    pub fn pos(&self) -> usize {
        self.buf.len()
    }

    #[inline]
    pub fn emit(&mut self, b: u8) {
        self.buf.push(b);
    }
    #[inline]
    pub fn emit_u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    #[inline]
    pub fn emit_u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    #[inline]
    pub fn emit_i32(&mut self, v: i32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    #[inline]
    pub fn emit_u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub fn label(&mut self) -> Label {
        let id = self.labels.len();
        self.labels.push(LabelState { pos: None, patches: Vec::new() });
        Label(id)
    }

    pub fn bind(&mut self, l: Label) {
        let pos = self.buf.len();
        let st = &mut self.labels[l.0];
        debug_assert!(st.pos.is_none(), "label bound twice");
        st.pos = Some(pos);
        for off in st.patches.drain(..) {
            let rel = (pos as isize) - ((off + 4) as isize);
            self.buf[off..off + 4].copy_from_slice(&(rel as i32).to_le_bytes());
        }
    }

    fn emit_rel32(&mut self, l: Label) {
        let off = self.buf.len();
        if let Some(target) = self.labels[l.0].pos {
            let rel = (target as isize) - ((off + 4) as isize);
            self.emit_i32(rel as i32);
        } else {
            self.labels[l.0].patches.push(off);
            self.emit_i32(0);
        }
    }

    pub fn finish(self) -> (Vec<u8>, Vec<Reloc>) {
        debug_assert!(self.labels.iter().all(|l| l.patches.is_empty()), "unbound label in Asm");
        (self.buf, self.relocs)
    }

    // ---- REX / ModRM / SIB helpers

    #[inline]
    fn rex(&mut self, w: bool, r: u8, x: u8, b: u8, force: bool) {
        let v = 0x40 | ((w as u8) << 3) | ((r & 1) << 2) | ((x & 1) << 1) | (b & 1);
        if force || v != 0x40 {
            self.emit(v);
        }
    }

    #[inline]
    fn rex_rr(&mut self, w: bool, reg: u8, rm: u8, force: bool) {
        self.rex(w, reg >> 3, 0, rm >> 3, force);
    }

    #[inline]
    fn rex_rm(&mut self, w: bool, reg: u8, m: Mem, force: bool) {
        match m {
            Mem::BaseDisp(base, _) => self.rex(w, reg >> 3, 0, base.hi(), force),
            Mem::Sib { base, index, .. } => self.rex(w, reg >> 3, index.hi(), base.hi(), force),
            Mem::RipDisp(_) => self.rex(w, reg >> 3, 0, 0, force),
        }
    }

    #[inline]
    fn modrm_rr(&mut self, reg: u8, rm: u8) {
        self.emit(0xc0 | ((reg & 7) << 3) | (rm & 7));
    }

    fn modrm_mem(&mut self, reg: u8, m: Mem) {
        let reg = reg & 7;
        match m {
            Mem::BaseDisp(base, disp) => {
                let blo = base.lo();
                let (md, disp_len) = if disp == 0 && blo != 5 {
                    (0u8, 0)
                } else if (-128..=127).contains(&disp) {
                    (1u8, 1)
                } else {
                    (2u8, 4)
                };
                self.emit((md << 6) | (reg << 3) | blo);
                if blo == 4 {
                    self.emit(0x24); // SIB for RSP/R12
                }
                match disp_len {
                    1 => self.emit(disp as i8 as u8),
                    4 => self.emit_i32(disp),
                    _ => {}
                }
            }
            Mem::Sib { base, index, scale, disp } => {
                let blo = base.lo();
                let ilo = index.lo();
                let sb = match scale {
                    1 => 0u8,
                    2 => 1,
                    4 => 2,
                    _ => 3,
                };
                let (md, disp_len) = if disp == 0 && blo != 5 {
                    (0u8, 0)
                } else if (-128..=127).contains(&disp) {
                    (1u8, 1)
                } else {
                    (2u8, 4)
                };
                self.emit((md << 6) | (reg << 3) | 4);
                self.emit((sb << 6) | (ilo << 3) | blo);
                match disp_len {
                    1 => self.emit(disp as i8 as u8),
                    4 => self.emit_i32(disp),
                    _ => {}
                }
            }
            Mem::RipDisp(disp) => {
                self.emit((reg << 3) | 5);
                self.emit_i32(disp);
            }
        }
    }

    // ---- Control flow

    pub fn nop(&mut self) {
        self.emit(0x90);
    }
    pub fn ret(&mut self) {
        self.emit(0xc3);
    }
    pub fn ud2(&mut self) {
        self.emit(0x0f);
        self.emit(0x0b);
    }
    pub fn int3(&mut self) {
        self.emit(0xcc);
    }
    pub fn mfence(&mut self) {
        self.emit(0x0f);
        self.emit(0xae);
        self.emit(0xf0);
    }
    pub fn pause(&mut self) {
        self.emit(0xf3);
        self.emit(0x90);
    }

    pub fn push(&mut self, r: Reg) {
        if r.hi() != 0 {
            self.emit(0x41);
        }
        self.emit(0x50 + r.lo());
    }
    pub fn pop(&mut self, r: Reg) {
        if r.hi() != 0 {
            self.emit(0x41);
        }
        self.emit(0x58 + r.lo());
    }

    pub fn jmp(&mut self, l: Label) {
        self.emit(0xe9);
        self.emit_rel32(l);
    }
    pub fn jcc(&mut self, cc: Cc, l: Label) {
        self.emit(0x0f);
        self.emit(0x80 + cc as u8);
        self.emit_rel32(l);
    }
    pub fn call_label(&mut self, l: Label) {
        self.emit(0xe8);
        self.emit_rel32(l);
    }
    pub fn jmp_r(&mut self, r: Reg) {
        self.rex_rr(false, 0, r.id(), false);
        self.emit(0xff);
        self.modrm_rr(4, r.id());
    }
    pub fn jmp_m(&mut self, m: Mem) {
        self.rex_rm(false, 0, m, false);
        self.emit(0xff);
        self.modrm_mem(4, m);
    }
    pub fn call_r(&mut self, r: Reg) {
        self.rex_rr(false, 0, r.id(), false);
        self.emit(0xff);
        self.modrm_rr(2, r.id());
    }
    pub fn call_m(&mut self, m: Mem) {
        self.rex_rm(false, 0, m, false);
        self.emit(0xff);
        self.modrm_mem(2, m);
    }

    // ---- Moves & Loads/Stores

    pub fn mov_rr(&mut self, w64: bool, dst: Reg, src: Reg) {
        if w64 && dst == src {
            return;
        }
        self.rex_rr(w64, src.id(), dst.id(), false);
        self.emit(0x89);
        self.modrm_rr(src.id(), dst.id());
    }

    pub fn mov_ri32(&mut self, dst: Reg, imm: u32) {
        if dst.hi() != 0 {
            self.emit(0x41);
        }
        self.emit(0xb8 + dst.lo());
        self.emit_u32(imm);
    }

    /// Move a 64-bit immediate without touching flags (always uses movabs if > u32 or if exact 64-bit).
    pub fn mov_ri64(&mut self, dst: Reg, imm: u64) {
        if imm <= u32::MAX as u64 {
            if imm == 0 {
                // Use mov r32, 0? No, keep flag-preserving mov r32, 0 if needed; xor clobbers flags!
                // Safe flag-preserving 32-bit zero-extending mov:
                if dst.hi() != 0 {
                    self.emit(0x41);
                }
                self.emit(0xb8 + dst.lo());
                self.emit_u32(0);
                return;
            }
            if dst.hi() != 0 {
                self.emit(0x41);
            }
            self.emit(0xb8 + dst.lo());
            self.emit_u32(imm as u32);
            return;
        }
        if (imm as i64) >= i32::MIN as i64 && (imm as i64) <= i32::MAX as i64 {
            self.rex_rr(true, 0, dst.id(), false);
            self.emit(0xc7);
            self.modrm_rr(0, dst.id());
            self.emit_i32(imm as i32);
            return;
        }
        self.movabs_ri64(dst, imm);
    }

    /// Always emits the 10-byte `movabs reg, imm64` (used for relocatable addresses).
    pub fn movabs_ri64(&mut self, dst: Reg, imm: u64) -> usize {
        self.rex(true, 0, 0, dst.hi(), true);
        self.emit(0xb8 + dst.lo());
        let off = self.buf.len();
        self.emit_u64(imm);
        off
    }

    /// Emit `movabs dst, val` and record a relocation for the on-disk translation cache.
    pub fn movabs_reloc(&mut self, dst: Reg, val: u64, kind: RelocKind, addend: i64) {
        let off = self.movabs_ri64(dst, val);
        self.relocs.push(Reloc { code_off: off as u32, kind, addend });
    }

    pub fn mov_rm(&mut self, w64: bool, dst: Reg, m: Mem) {
        self.rex_rm(w64, dst.id(), m, false);
        self.emit(0x8b);
        self.modrm_mem(dst.id(), m);
    }

    pub fn mov_mr(&mut self, w64: bool, m: Mem, src: Reg) {
        self.rex_rm(w64, src.id(), m, false);
        self.emit(0x89);
        self.modrm_mem(src.id(), m);
    }

    pub fn mov_mr8(&mut self, m: Mem, src: Reg) {
        self.rex_rm(false, src.id(), m, src.id() >= 4);
        self.emit(0x88);
        self.modrm_mem(src.id(), m);
    }

    pub fn mov_mr16(&mut self, m: Mem, src: Reg) {
        self.emit(0x66);
        self.rex_rm(false, src.id(), m, false);
        self.emit(0x89);
        self.modrm_mem(src.id(), m);
    }

    pub fn mov_mi32(&mut self, w64: bool, m: Mem, imm: i32) {
        self.rex_rm(w64, 0, m, false);
        self.emit(0xc7);
        self.modrm_mem(0, m);
        self.emit_i32(imm);
    }

    pub fn movzx_rm8(&mut self, dst: Reg, m: Mem) {
        self.rex_rm(false, dst.id(), m, false);
        self.emit(0x0f);
        self.emit(0xb6);
        self.modrm_mem(dst.id(), m);
    }

    pub fn movzx_rm16(&mut self, dst: Reg, m: Mem) {
        self.rex_rm(false, dst.id(), m, false);
        self.emit(0x0f);
        self.emit(0xb7);
        self.modrm_mem(dst.id(), m);
    }

    pub fn movzx_rr8(&mut self, dst: Reg, src: Reg) {
        self.rex_rr(false, dst.id(), src.id(), src.id() >= 4);
        self.emit(0x0f);
        self.emit(0xb6);
        self.modrm_rr(dst.id(), src.id());
    }

    pub fn movzx_rr16(&mut self, dst: Reg, src: Reg) {
        self.rex_rr(false, dst.id(), src.id(), false);
        self.emit(0x0f);
        self.emit(0xb7);
        self.modrm_rr(dst.id(), src.id());
    }

    pub fn movsx_rm8(&mut self, w64: bool, dst: Reg, m: Mem) {
        self.rex_rm(w64, dst.id(), m, false);
        self.emit(0x0f);
        self.emit(0xbe);
        self.modrm_mem(dst.id(), m);
    }

    pub fn movsx_rm16(&mut self, w64: bool, dst: Reg, m: Mem) {
        self.rex_rm(w64, dst.id(), m, false);
        self.emit(0x0f);
        self.emit(0xbf);
        self.modrm_mem(dst.id(), m);
    }

    pub fn movsx_rm32(&mut self, dst: Reg, m: Mem) {
        self.rex_rm(true, dst.id(), m, false);
        self.emit(0x63);
        self.modrm_mem(dst.id(), m);
    }

    pub fn movsx_rr8(&mut self, w64: bool, dst: Reg, src: Reg) {
        self.rex_rr(w64, dst.id(), src.id(), src.id() >= 4);
        self.emit(0x0f);
        self.emit(0xbe);
        self.modrm_rr(dst.id(), src.id());
    }

    pub fn movsx_rr16(&mut self, w64: bool, dst: Reg, src: Reg) {
        self.rex_rr(w64, dst.id(), src.id(), false);
        self.emit(0x0f);
        self.emit(0xbf);
        self.modrm_rr(dst.id(), src.id());
    }

    pub fn movsx_rr32(&mut self, dst: Reg, src: Reg) {
        self.rex_rr(true, dst.id(), src.id(), false);
        self.emit(0x63);
        self.modrm_rr(dst.id(), src.id());
    }

    pub fn lea(&mut self, dst: Reg, m: Mem) {
        self.rex_rm(true, dst.id(), m, false);
        self.emit(0x8d);
        self.modrm_mem(dst.id(), m);
    }

    // ---- ALU (ADD=0, OR=1, ADC=2, SBB=3, AND=4, SUB=5, XOR=6, CMP=7)

    fn alu_rr(&mut self, op: u8, w64: bool, dst: Reg, src: Reg) {
        self.rex_rr(w64, src.id(), dst.id(), false);
        self.emit((op << 3) | 1);
        self.modrm_rr(src.id(), dst.id());
    }

    fn alu_rm(&mut self, op: u8, w64: bool, dst: Reg, m: Mem) {
        self.rex_rm(w64, dst.id(), m, false);
        self.emit((op << 3) | 3);
        self.modrm_mem(dst.id(), m);
    }

    fn alu_mr(&mut self, op: u8, w64: bool, m: Mem, src: Reg) {
        self.rex_rm(w64, src.id(), m, false);
        self.emit((op << 3) | 1);
        self.modrm_mem(src.id(), m);
    }

    fn alu_ri(&mut self, op: u8, w64: bool, dst: Reg, imm: i32) {
        self.rex_rr(w64, 0, dst.id(), false);
        if (-128..=127).contains(&imm) {
            self.emit(0x83);
            self.modrm_rr(op, dst.id());
            self.emit(imm as i8 as u8);
        } else {
            self.emit(0x81);
            self.modrm_rr(op, dst.id());
            self.emit_i32(imm);
        }
    }

    fn alu_mi(&mut self, op: u8, w64: bool, m: Mem, imm: i32) {
        self.rex_rm(w64, 0, m, false);
        if (-128..=127).contains(&imm) {
            self.emit(0x83);
            self.modrm_mem(op, m);
            self.emit(imm as i8 as u8);
        } else {
            self.emit(0x81);
            self.modrm_mem(op, m);
            self.emit_i32(imm);
        }
    }

    pub fn add_rr(&mut self, w64: bool, d: Reg, s: Reg) { self.alu_rr(0, w64, d, s); }
    pub fn or_rr(&mut self, w64: bool, d: Reg, s: Reg) { self.alu_rr(1, w64, d, s); }
    pub fn adc_rr(&mut self, w64: bool, d: Reg, s: Reg) { self.alu_rr(2, w64, d, s); }
    pub fn sbb_rr(&mut self, w64: bool, d: Reg, s: Reg) { self.alu_rr(3, w64, d, s); }
    pub fn and_rr(&mut self, w64: bool, d: Reg, s: Reg) { self.alu_rr(4, w64, d, s); }
    pub fn sub_rr(&mut self, w64: bool, d: Reg, s: Reg) { self.alu_rr(5, w64, d, s); }
    pub fn xor_rr(&mut self, w64: bool, d: Reg, s: Reg) { self.alu_rr(6, w64, d, s); }
    pub fn cmp_rr(&mut self, w64: bool, d: Reg, s: Reg) { self.alu_rr(7, w64, d, s); }

    pub fn add_rm(&mut self, w64: bool, d: Reg, m: Mem) { self.alu_rm(0, w64, d, m); }
    pub fn or_rm(&mut self, w64: bool, d: Reg, m: Mem) { self.alu_rm(1, w64, d, m); }
    pub fn and_rm(&mut self, w64: bool, d: Reg, m: Mem) { self.alu_rm(4, w64, d, m); }
    pub fn sub_rm(&mut self, w64: bool, d: Reg, m: Mem) { self.alu_rm(5, w64, d, m); }
    pub fn xor_rm(&mut self, w64: bool, d: Reg, m: Mem) { self.alu_rm(6, w64, d, m); }
    pub fn cmp_rm(&mut self, w64: bool, d: Reg, m: Mem) { self.alu_rm(7, w64, d, m); }
    pub fn cmp_mr(&mut self, w64: bool, m: Mem, s: Reg) { self.alu_mr(7, w64, m, s); }

    pub fn add_ri(&mut self, w64: bool, d: Reg, imm: i32) { self.alu_ri(0, w64, d, imm); }
    pub fn or_ri(&mut self, w64: bool, d: Reg, imm: i32) { self.alu_ri(1, w64, d, imm); }
    pub fn adc_ri(&mut self, w64: bool, d: Reg, imm: i32) { self.alu_ri(2, w64, d, imm); }
    pub fn sbb_ri(&mut self, w64: bool, d: Reg, imm: i32) { self.alu_ri(3, w64, d, imm); }
    pub fn and_ri(&mut self, w64: bool, d: Reg, imm: i32) { self.alu_ri(4, w64, d, imm); }
    pub fn sub_ri(&mut self, w64: bool, d: Reg, imm: i32) { self.alu_ri(5, w64, d, imm); }
    pub fn xor_ri(&mut self, w64: bool, d: Reg, imm: i32) { self.alu_ri(6, w64, d, imm); }
    pub fn cmp_ri(&mut self, w64: bool, d: Reg, imm: i32) { self.alu_ri(7, w64, d, imm); }
    pub fn add_mi(&mut self, w64: bool, m: Mem, imm: i32) { self.alu_mi(0, w64, m, imm); }

    pub fn test_rr(&mut self, w64: bool, a: Reg, b: Reg) {
        self.rex_rr(w64, b.id(), a.id(), false);
        self.emit(0x85);
        self.modrm_rr(b.id(), a.id());
    }
    pub fn test_ri(&mut self, w64: bool, a: Reg, imm: u32) {
        self.rex_rr(w64, 0, a.id(), false);
        self.emit(0xf7);
        self.modrm_rr(0, a.id());
        self.emit_u32(imm);
    }

    pub fn not_r(&mut self, w64: bool, d: Reg) {
        self.rex_rr(w64, 0, d.id(), false);
        self.emit(0xf7);
        self.modrm_rr(2, d.id());
    }
    pub fn neg_r(&mut self, w64: bool, d: Reg) {
        self.rex_rr(w64, 0, d.id(), false);
        self.emit(0xf7);
        self.modrm_rr(3, d.id());
    }
    pub fn inc_r(&mut self, w64: bool, d: Reg) {
        self.rex_rr(w64, 0, d.id(), false);
        self.emit(0xff);
        self.modrm_rr(0, d.id());
    }
    pub fn dec_r(&mut self, w64: bool, d: Reg) {
        self.rex_rr(w64, 0, d.id(), false);
        self.emit(0xff);
        self.modrm_rr(1, d.id());
    }

    // ---- Shifts & Rotates (ROL=0, ROR=1, SHL=4, SHR=5, SAR=7)

    fn shift_imm(&mut self, op: u8, w64: bool, d: Reg, imm: u8) {
        self.rex_rr(w64, 0, d.id(), false);
        if imm == 1 {
            self.emit(0xd1);
            self.modrm_rr(op, d.id());
        } else {
            self.emit(0xc1);
            self.modrm_rr(op, d.id());
            self.emit(imm);
        }
    }
    fn shift_cl(&mut self, op: u8, w64: bool, d: Reg) {
        self.rex_rr(w64, 0, d.id(), false);
        self.emit(0xd3);
        self.modrm_rr(op, d.id());
    }

    pub fn rol_ri(&mut self, w64: bool, d: Reg, imm: u8) { self.shift_imm(0, w64, d, imm); }
    pub fn ror_ri(&mut self, w64: bool, d: Reg, imm: u8) { self.shift_imm(1, w64, d, imm); }
    pub fn shl_ri(&mut self, w64: bool, d: Reg, imm: u8) { self.shift_imm(4, w64, d, imm); }
    pub fn shr_ri(&mut self, w64: bool, d: Reg, imm: u8) { self.shift_imm(5, w64, d, imm); }
    pub fn sar_ri(&mut self, w64: bool, d: Reg, imm: u8) { self.shift_imm(7, w64, d, imm); }

    pub fn rol_cl(&mut self, w64: bool, d: Reg) { self.shift_cl(0, w64, d); }
    pub fn ror_cl(&mut self, w64: bool, d: Reg) { self.shift_cl(1, w64, d); }
    pub fn shl_cl(&mut self, w64: bool, d: Reg) { self.shift_cl(4, w64, d); }
    pub fn shr_cl(&mut self, w64: bool, d: Reg) { self.shift_cl(5, w64, d); }
    pub fn sar_cl(&mut self, w64: bool, d: Reg) { self.shift_cl(7, w64, d); }

    /// SHRD dst, src, imm8 (shifts `src:dst` right by imm8 into `dst`)
    pub fn shrd_rri(&mut self, w64: bool, dst: Reg, src: Reg, imm: u8) {
        self.rex_rr(w64, src.id(), dst.id(), false);
        self.emit(0x0f);
        self.emit(0xac);
        self.modrm_rr(src.id(), dst.id());
        self.emit(imm);
    }

    // ---- Multiply / Divide

    pub fn imul_rr(&mut self, w64: bool, dst: Reg, src: Reg) {
        self.rex_rr(w64, dst.id(), src.id(), false);
        self.emit(0x0f);
        self.emit(0xaf);
        self.modrm_rr(dst.id(), src.id());
    }
    pub fn mul_r(&mut self, w64: bool, src: Reg) {
        self.rex_rr(w64, 0, src.id(), false);
        self.emit(0xf7);
        self.modrm_rr(4, src.id());
    }
    pub fn imul_r(&mut self, w64: bool, src: Reg) {
        self.rex_rr(w64, 0, src.id(), false);
        self.emit(0xf7);
        self.modrm_rr(5, src.id());
    }
    pub fn div_r(&mut self, w64: bool, src: Reg) {
        self.rex_rr(w64, 0, src.id(), false);
        self.emit(0xf7);
        self.modrm_rr(6, src.id());
    }
    pub fn idiv_r(&mut self, w64: bool, src: Reg) {
        self.rex_rr(w64, 0, src.id(), false);
        self.emit(0xf7);
        self.modrm_rr(7, src.id());
    }
    pub fn cdq(&mut self) {
        self.emit(0x99);
    }
    pub fn cqo(&mut self) {
        self.emit(0x48);
        self.emit(0x99);
    }

    // ---- Conditional ops & Flags & Bit ops

    pub fn cmovcc(&mut self, w64: bool, cc: Cc, dst: Reg, src: Reg) {
        self.rex_rr(w64, dst.id(), src.id(), false);
        self.emit(0x0f);
        self.emit(0x40 + cc as u8);
        self.modrm_rr(dst.id(), src.id());
    }
    pub fn setcc(&mut self, cc: Cc, dst: Reg) {
        self.rex_rr(false, 0, dst.id(), dst.id() >= 4);
        self.emit(0x0f);
        self.emit(0x90 + cc as u8);
        self.modrm_rr(0, dst.id());
    }
    pub fn lahf(&mut self) {
        self.emit(0x9f);
    }
    pub fn sahf(&mut self) {
        self.emit(0x9e);
    }
    pub fn clc(&mut self) {
        self.emit(0xf8);
    }
    pub fn stc(&mut self) {
        self.emit(0xf9);
    }
    pub fn cmc(&mut self) {
        self.emit(0xf5);
    }

    pub fn bt_ri(&mut self, w64: bool, r: Reg, imm: u8) {
        self.rex_rr(w64, 0, r.id(), false);
        self.emit(0x0f);
        self.emit(0xba);
        self.modrm_rr(4, r.id());
        self.emit(imm);
    }
    pub fn bt_rr(&mut self, w64: bool, base: Reg, bit: Reg) {
        self.rex_rr(w64, bit.id(), base.id(), false);
        self.emit(0x0f);
        self.emit(0xa3);
        self.modrm_rr(bit.id(), base.id());
    }
    pub fn bsr(&mut self, w64: bool, dst: Reg, src: Reg) {
        self.rex_rr(w64, dst.id(), src.id(), false);
        self.emit(0x0f);
        self.emit(0xbd);
        self.modrm_rr(dst.id(), src.id());
    }
    pub fn bswap(&mut self, w64: bool, r: Reg) {
        self.rex(w64, 0, 0, r.hi(), false);
        self.emit(0x0f);
        self.emit(0xc8 + r.lo());
    }

    // ---- Atomics (LOCK)

    pub fn xchg_mr(&mut self, bytes: u32, m: Mem, r: Reg) {
        if bytes == 2 {
            self.emit(0x66);
        }
        self.rex_rm(bytes == 8, r.id(), m, bytes == 1 && r.id() >= 4);
        self.emit(if bytes == 1 { 0x86 } else { 0x87 });
        self.modrm_mem(r.id(), m);
    }

    /// `lock xadd [m], r` (adds r to [m], puts old [m] in r)
    pub fn lock_xadd_mr(&mut self, bytes: u32, m: Mem, r: Reg) {
        self.emit(0xf0);
        if bytes == 2 {
            self.emit(0x66);
        }
        self.rex_rm(bytes == 8, r.id(), m, bytes == 1 && r.id() >= 4);
        self.emit(0x0f);
        self.emit(if bytes == 1 { 0xc0 } else { 0xc1 });
        self.modrm_mem(r.id(), m);
    }

    /// `lock cmpxchg [m], r` (compares RAX/EAX/AX/AL with [m]; if equal, stores r; old in RAX)
    pub fn lock_cmpxchg_mr(&mut self, bytes: u32, m: Mem, r: Reg) {
        self.emit(0xf0);
        if bytes == 2 {
            self.emit(0x66);
        }
        self.rex_rm(bytes == 8, r.id(), m, bytes == 1 && r.id() >= 4);
        self.emit(0x0f);
        self.emit(if bytes == 1 { 0xb0 } else { 0xb1 });
        self.modrm_mem(r.id(), m);
    }

    // ---- SSE2 / SSSE3 / SSE4.1

    fn sse_xx(&mut self, pfx: Option<u8>, op2: Option<u8>, op: u8, dst: Xmm, src: Xmm) {
        if let Some(p) = pfx {
            self.emit(p);
        }
        self.rex_rr(false, dst.id(), src.id(), false);
        self.emit(0x0f);
        if let Some(o2) = op2 {
            self.emit(o2);
        }
        self.emit(op);
        self.modrm_rr(dst.id(), src.id());
    }

    fn sse_xm(&mut self, pfx: Option<u8>, op: u8, dst: Xmm, m: Mem) {
        if let Some(p) = pfx {
            self.emit(p);
        }
        self.rex_rm(false, dst.id(), m, false);
        self.emit(0x0f);
        self.emit(op);
        self.modrm_mem(dst.id(), m);
    }

    pub fn movdqa_xm(&mut self, dst: Xmm, m: Mem) { self.sse_xm(Some(0x66), 0x6f, dst, m); }
    pub fn movdqa_mx(&mut self, m: Mem, src: Xmm) { self.sse_xm(Some(0x66), 0x7f, src, m); }
    pub fn movdqu_xm(&mut self, dst: Xmm, m: Mem) { self.sse_xm(Some(0xf3), 0x6f, dst, m); }
    pub fn movdqu_mx(&mut self, m: Mem, src: Xmm) { self.sse_xm(Some(0xf3), 0x7f, src, m); }
    pub fn movsd_xm(&mut self, dst: Xmm, m: Mem) { self.sse_xm(Some(0xf2), 0x10, dst, m); }
    pub fn movsd_mx(&mut self, m: Mem, src: Xmm) { self.sse_xm(Some(0xf2), 0x11, src, m); }
    pub fn movss_xm(&mut self, dst: Xmm, m: Mem) { self.sse_xm(Some(0xf3), 0x10, dst, m); }
    pub fn movss_mx(&mut self, m: Mem, src: Xmm) { self.sse_xm(Some(0xf3), 0x11, src, m); }

    pub fn movdqa_xx(&mut self, d: Xmm, s: Xmm) {
        if d != s {
            self.sse_xx(Some(0x66), None, 0x6f, d, s);
        }
    }
    pub fn movaps_xx(&mut self, d: Xmm, s: Xmm) {
        if d != s {
            self.sse_xx(None, None, 0x28, d, s);
        }
    }
    pub fn movq_xx(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0xf3), None, 0x7e, d, s); }

    /// Move GP 64-bit -> XMM low 64 bits (clears upper 64 bits)
    pub fn movq_xr(&mut self, dst: Xmm, src: Reg) {
        self.emit(0x66);
        self.rex_rr(true, dst.id(), src.id(), false);
        self.emit(0x0f);
        self.emit(0x6e);
        self.modrm_rr(dst.id(), src.id());
    }
    /// Move XMM low 64 bits -> GP 64-bit
    pub fn movq_rx(&mut self, dst: Reg, src: Xmm) {
        self.emit(0x66);
        self.rex_rr(true, src.id(), dst.id(), false);
        self.emit(0x0f);
        self.emit(0x7e);
        self.modrm_rr(src.id(), dst.id());
    }
    /// Move GP 32-bit -> XMM low 32 bits (clears upper 96 bits)
    pub fn movd_xr(&mut self, dst: Xmm, src: Reg) {
        self.emit(0x66);
        self.rex_rr(false, dst.id(), src.id(), false);
        self.emit(0x0f);
        self.emit(0x6e);
        self.modrm_rr(dst.id(), src.id());
    }
    /// Move XMM low 32 bits -> GP 32-bit (zero extends to 64)
    pub fn movd_rx(&mut self, dst: Reg, src: Xmm) {
        self.emit(0x66);
        self.rex_rr(false, src.id(), dst.id(), false);
        self.emit(0x0f);
        self.emit(0x7e);
        self.modrm_rr(src.id(), dst.id());
    }

    // Scalar FP
    pub fn addss(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0xf3), None, 0x58, d, s); }
    pub fn subss(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0xf3), None, 0x5c, d, s); }
    pub fn mulss(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0xf3), None, 0x59, d, s); }
    pub fn divss(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0xf3), None, 0x5e, d, s); }
    pub fn sqrtss(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0xf3), None, 0x51, d, s); }

    pub fn addsd(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0xf2), None, 0x58, d, s); }
    pub fn subsd(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0xf2), None, 0x5c, d, s); }
    pub fn mulsd(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0xf2), None, 0x59, d, s); }
    pub fn divsd(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0xf2), None, 0x5e, d, s); }
    pub fn sqrtsd(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0xf2), None, 0x51, d, s); }

    pub fn ucomiss(&mut self, a: Xmm, b: Xmm) { self.sse_xx(None, None, 0x2e, a, b); }
    pub fn ucomisd(&mut self, a: Xmm, b: Xmm) { self.sse_xx(Some(0x66), None, 0x2e, a, b); }

    pub fn cvtss2sd(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0xf3), None, 0x5a, d, s); }
    pub fn cvtsd2ss(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0xf2), None, 0x5a, d, s); }

    pub fn cvtsi2ss(&mut self, w64: bool, d: Xmm, s: Reg) {
        self.emit(0xf3);
        self.rex_rr(w64, d.id(), s.id(), false);
        self.emit(0x0f);
        self.emit(0x2a);
        self.modrm_rr(d.id(), s.id());
    }
    pub fn cvtsi2sd(&mut self, w64: bool, d: Xmm, s: Reg) {
        self.emit(0xf2);
        self.rex_rr(w64, d.id(), s.id(), false);
        self.emit(0x0f);
        self.emit(0x2a);
        self.modrm_rr(d.id(), s.id());
    }

    // Packed bitwise / integer / FP
    pub fn pxor(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0xef, d, s); }
    pub fn por(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0xeb, d, s); }
    pub fn pand(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0xdb, d, s); }
    /// `pandn d, s` => `d = (!d) & s`
    pub fn pandn(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0xdf, d, s); }

    pub fn paddb(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0xfc, d, s); }
    pub fn paddw(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0xfd, d, s); }
    pub fn paddd(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0xfe, d, s); }
    pub fn paddq(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0xd4, d, s); }
    pub fn psubb(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0xf8, d, s); }
    pub fn psubw(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0xf9, d, s); }
    pub fn psubd(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0xfa, d, s); }
    pub fn psubq(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0xfb, d, s); }
    pub fn pmullw(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0xd5, d, s); }
    pub fn pmulld(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), Some(0x38), 0x40, d, s); }

    pub fn pcmpeqb(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0x74, d, s); }
    pub fn pcmpeqw(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0x75, d, s); }
    pub fn pcmpeqd(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0x76, d, s); }
    pub fn pcmpeqq(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), Some(0x38), 0x29, d, s); }
    pub fn pcmpgtb(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0x64, d, s); }
    pub fn pcmpgtw(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0x65, d, s); }
    pub fn pcmpgtd(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0x66, d, s); }
    pub fn pcmpgtq(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), Some(0x38), 0x37, d, s); }

    pub fn pshufd(&mut self, d: Xmm, s: Xmm, imm: u8) {
        self.sse_xx(Some(0x66), None, 0x70, d, s);
        self.emit(imm);
    }
    pub fn pshufb(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), Some(0x38), 0x00, d, s); }
    pub fn punpcklqdq(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0x6c, d, s); }
    pub fn punpckhqdq(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0x6d, d, s); }

    pub fn psllw_i(&mut self, d: Xmm, imm: u8) { self.pshift_i(0x71, 6, d, imm); }
    pub fn pslld_i(&mut self, d: Xmm, imm: u8) { self.pshift_i(0x72, 6, d, imm); }
    pub fn psllq_i(&mut self, d: Xmm, imm: u8) { self.pshift_i(0x73, 6, d, imm); }
    pub fn psrlw_i(&mut self, d: Xmm, imm: u8) { self.pshift_i(0x71, 2, d, imm); }
    pub fn psrld_i(&mut self, d: Xmm, imm: u8) { self.pshift_i(0x72, 2, d, imm); }
    pub fn psrlq_i(&mut self, d: Xmm, imm: u8) { self.pshift_i(0x73, 2, d, imm); }
    pub fn psraw_i(&mut self, d: Xmm, imm: u8) { self.pshift_i(0x71, 4, d, imm); }
    pub fn psrad_i(&mut self, d: Xmm, imm: u8) { self.pshift_i(0x72, 4, d, imm); }

    fn pshift_i(&mut self, op: u8, ext: u8, d: Xmm, imm: u8) {
        self.emit(0x66);
        self.rex_rr(false, 0, d.id(), false);
        self.emit(0x0f);
        self.emit(op);
        self.modrm_rr(ext, d.id());
        self.emit(imm);
    }

    pub fn addps(&mut self, d: Xmm, s: Xmm) { self.sse_xx(None, None, 0x58, d, s); }
    pub fn subps(&mut self, d: Xmm, s: Xmm) { self.sse_xx(None, None, 0x5c, d, s); }
    pub fn mulps(&mut self, d: Xmm, s: Xmm) { self.sse_xx(None, None, 0x59, d, s); }
    pub fn divps(&mut self, d: Xmm, s: Xmm) { self.sse_xx(None, None, 0x5e, d, s); }
    pub fn sqrtps(&mut self, d: Xmm, s: Xmm) { self.sse_xx(None, None, 0x51, d, s); }

    pub fn addpd(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0x58, d, s); }
    pub fn subpd(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0x5c, d, s); }
    pub fn mulpd(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0x59, d, s); }
    pub fn divpd(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0x5e, d, s); }
    pub fn sqrtpd(&mut self, d: Xmm, s: Xmm) { self.sse_xx(Some(0x66), None, 0x51, d, s); }

    pub fn pinsrq(&mut self, d: Xmm, s: Reg, lane: u8) {
        self.emit(0x66);
        self.rex_rr(true, d.id(), s.id(), false);
        self.emit(0x0f);
        self.emit(0x3a);
        self.emit(0x22);
        self.modrm_rr(d.id(), s.id());
        self.emit(lane & 1);
    }
    pub fn pextrq(&mut self, d: Reg, s: Xmm, lane: u8) {
        self.emit(0x66);
        self.rex_rr(true, s.id(), d.id(), false);
        self.emit(0x0f);
        self.emit(0x3a);
        self.emit(0x16);
        self.modrm_rr(s.id(), d.id());
        self.emit(lane & 1);
    }
}
