//! Compact, zero-dependency x86_64 machine-code emitter supporting GP64/32, SSE2/4.1, atomics,
//! and static relative branch patching.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    pub const fn lo(self) -> u8 {
        (self as u8) & 7
    }
    #[inline]
    pub const fn hi(self) -> u8 {
        ((self as u8) >> 3) & 1
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Cc {
    O = 0x0,
    No = 0x1,
    B = 0x2,
    Ae = 0x3,
    E = 0x4,
    Ne = 0x5,
    Be = 0x6,
    A = 0x7,
    S = 0x8,
    Ns = 0x9,
    P = 0xa,
    Np = 0xb,
    L = 0xc,
    Ge = 0xd,
    Le = 0xe,
    G = 0xf,
}

pub struct X64Emitter {
    buf: Vec<u8>,
}

impl X64Emitter {
    pub fn with_capacity(cap: usize) -> Self {
        Self {
            buf: Vec::with_capacity(cap),
        }
    }

    #[inline]
    pub fn pos(&self) -> usize {
        self.buf.len()
    }

    #[inline]
    pub fn bytes(&self) -> &[u8] {
        &self.buf
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.buf
    }

    #[inline]
    pub fn emit(&mut self, b: u8) {
        self.buf.push(b);
    }

    #[inline]
    pub fn emit_slice(&mut self, s: &[u8]) {
        self.buf.extend_from_slice(s);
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

    #[inline]
    fn rex(&mut self, w: bool, r: u8, x: u8, b: u8) {
        let byte = 0x40 | ((w as u8) << 3) | ((r & 1) << 2) | ((x & 1) << 1) | (b & 1);
        if byte != 0x40 {
            self.emit(byte);
        }
    }

    #[inline]
    fn rex_force(&mut self, w: bool, r: u8, x: u8, b: u8) {
        self.emit(0x40 | ((w as u8) << 3) | ((r & 1) << 2) | ((x & 1) << 1) | (b & 1));
    }

    fn emit_modrm_disp(&mut self, reg_field: u8, base: Reg, disp: i32) {
        let b_lo = base.lo();
        let need_sib = b_lo == 4; // rsp / r12
        if disp == 0 && b_lo != 5 {
            self.emit((reg_field << 3) | b_lo);
            if need_sib {
                self.emit(0x24);
            }
        } else if (-128..=127).contains(&disp) {
            self.emit(0x40 | (reg_field << 3) | b_lo);
            if need_sib {
                self.emit(0x24);
            }
            self.emit(disp as i8 as u8);
        } else {
            self.emit(0x80 | (reg_field << 3) | b_lo);
            if need_sib {
                self.emit(0x24);
            }
            self.emit_i32(disp);
        }
    }

    // --- Moves ---

    pub fn mov_rr(&mut self, dst: Reg, src: Reg) {
        self.rex(true, src.hi(), 0, dst.hi());
        self.emit(0x89);
        self.emit(0xc0 | (src.lo() << 3) | dst.lo());
    }

    pub fn mov32_rr(&mut self, dst: Reg, src: Reg) {
        self.rex(false, src.hi(), 0, dst.hi());
        self.emit(0x89);
        self.emit(0xc0 | (src.lo() << 3) | dst.lo());
    }

    pub fn mov_ri64(&mut self, dst: Reg, imm: u64) {
        if imm == 0 {
            self.xor32_rr(dst, dst);
            return;
        }
        if imm <= u32::MAX as u64 {
            self.mov32_ri(dst, imm as u32);
            return;
        }
        self.rex(true, 0, 0, dst.hi());
        self.emit(0xb8 + dst.lo());
        self.emit_u64(imm);
    }

    pub fn mov32_ri(&mut self, dst: Reg, imm: u32) {
        self.rex(false, 0, 0, dst.hi());
        self.emit(0xb8 + dst.lo());
        self.emit_u32(imm);
    }

    /// `dst = *(u64*)(base + disp)`
    pub fn mov_rm(&mut self, dst: Reg, base: Reg, disp: i32) {
        self.rex(true, dst.hi(), 0, base.hi());
        self.emit(0x8b);
        self.emit_modrm_disp(dst.lo(), base, disp);
    }

    /// `dst = zero_ext(*(u32*)(base + disp))`
    pub fn mov32_rm(&mut self, dst: Reg, base: Reg, disp: i32) {
        self.rex(false, dst.hi(), 0, base.hi());
        self.emit(0x8b);
        self.emit_modrm_disp(dst.lo(), base, disp);
    }

    /// `dst = zero_ext(*(u16*)(base + disp))`
    pub fn movzx16_rm(&mut self, dst: Reg, base: Reg, disp: i32) {
        self.rex(false, dst.hi(), 0, base.hi());
        self.emit_slice(&[0x0f, 0xb7]);
        self.emit_modrm_disp(dst.lo(), base, disp);
    }

    /// `dst = zero_ext(*(u8*)(base + disp))`
    pub fn movzx8_rm(&mut self, dst: Reg, base: Reg, disp: i32) {
        self.rex(false, dst.hi(), 0, base.hi());
        self.emit_slice(&[0x0f, 0xb6]);
        self.emit_modrm_disp(dst.lo(), base, disp);
    }

    /// `dst = sign_ext64(*(i32*)(base + disp))`
    pub fn movsxd_rm(&mut self, dst: Reg, base: Reg, disp: i32) {
        self.rex(true, dst.hi(), 0, base.hi());
        self.emit(0x63);
        self.emit_modrm_disp(dst.lo(), base, disp);
    }

    /// `dst = sign_ext64(*(i16*)(base + disp))`
    pub fn movsx16_rm(&mut self, dst: Reg, base: Reg, disp: i32) {
        self.rex(true, dst.hi(), 0, base.hi());
        self.emit_slice(&[0x0f, 0xbf]);
        self.emit_modrm_disp(dst.lo(), base, disp);
    }

    /// `dst = sign_ext64(*(i8*)(base + disp))`
    pub fn movsx8_rm(&mut self, dst: Reg, base: Reg, disp: i32) {
        self.rex(true, dst.hi(), 0, base.hi());
        self.emit_slice(&[0x0f, 0xbe]);
        self.emit_modrm_disp(dst.lo(), base, disp);
    }

    /// `*(u64*)(base + disp) = src`
    pub fn mov_mr(&mut self, base: Reg, disp: i32, src: Reg) {
        self.rex(true, src.hi(), 0, base.hi());
        self.emit(0x89);
        self.emit_modrm_disp(src.lo(), base, disp);
    }

    /// `*(u32*)(base + disp) = src`
    pub fn mov32_mr(&mut self, base: Reg, disp: i32, src: Reg) {
        self.rex(false, src.hi(), 0, base.hi());
        self.emit(0x89);
        self.emit_modrm_disp(src.lo(), base, disp);
    }

    /// `*(u16*)(base + disp) = src`
    pub fn mov16_mr(&mut self, base: Reg, disp: i32, src: Reg) {
        self.emit(0x66);
        self.rex(false, src.hi(), 0, base.hi());
        self.emit(0x89);
        self.emit_modrm_disp(src.lo(), base, disp);
    }

    /// `*(u8*)(base + disp) = src`
    pub fn mov8_mr(&mut self, base: Reg, disp: i32, src: Reg) {
        if src.lo() >= 4 || src.hi() != 0 || base.hi() != 0 {
            self.rex_force(false, src.hi(), 0, base.hi());
        }
        self.emit(0x88);
        self.emit_modrm_disp(src.lo(), base, disp);
    }

    pub fn movsxd_rr(&mut self, dst: Reg, src: Reg) {
        self.rex(true, dst.hi(), 0, src.hi());
        self.emit(0x63);
        self.emit(0xc0 | (dst.lo() << 3) | src.lo());
    }

    pub fn lea(&mut self, dst: Reg, base: Reg, disp: i32) {
        self.rex(true, dst.hi(), 0, base.hi());
        self.emit(0x8d);
        self.emit_modrm_disp(dst.lo(), base, disp);
    }

    // --- ALU ---

    fn alu_rr(&mut self, is64: bool, op: u8, dst: Reg, src: Reg) {
        self.rex(is64, src.hi(), 0, dst.hi());
        self.emit(op);
        self.emit(0xc0 | (src.lo() << 3) | dst.lo());
    }

    fn alu_ri32(&mut self, is64: bool, ext: u8, dst: Reg, imm: i32) {
        self.rex(is64, 0, 0, dst.hi());
        if (-128..=127).contains(&imm) {
            self.emit(0x83);
            self.emit(0xc0 | (ext << 3) | dst.lo());
            self.emit(imm as i8 as u8);
        } else {
            self.emit(0x81);
            self.emit(0xc0 | (ext << 3) | dst.lo());
            self.emit_i32(imm);
        }
    }

    pub fn add_rr(&mut self, dst: Reg, src: Reg, is64: bool) { self.alu_rr(is64, 0x01, dst, src); }
    pub fn sub_rr(&mut self, dst: Reg, src: Reg, is64: bool) { self.alu_rr(is64, 0x29, dst, src); }
    pub fn adc_rr(&mut self, dst: Reg, src: Reg, is64: bool) { self.alu_rr(is64, 0x11, dst, src); }
    pub fn sbb_rr(&mut self, dst: Reg, src: Reg, is64: bool) { self.alu_rr(is64, 0x19, dst, src); }
    pub fn and_rr(&mut self, dst: Reg, src: Reg, is64: bool) { self.alu_rr(is64, 0x21, dst, src); }
    pub fn or_rr(&mut self, dst: Reg, src: Reg, is64: bool) { self.alu_rr(is64, 0x09, dst, src); }
    pub fn xor_rr(&mut self, dst: Reg, src: Reg, is64: bool) { self.alu_rr(is64, 0x31, dst, src); }
    pub fn xor32_rr(&mut self, dst: Reg, src: Reg) { self.alu_rr(false, 0x31, dst, src); }
    pub fn cmp_rr(&mut self, a: Reg, b: Reg, is64: bool) { self.alu_rr(is64, 0x39, a, b); }
    pub fn test_rr(&mut self, a: Reg, b: Reg, is64: bool) { self.alu_rr(is64, 0x85, a, b); }

    pub fn add_ri(&mut self, dst: Reg, imm: i32, is64: bool) { self.alu_ri32(is64, 0, dst, imm); }
    pub fn or_ri(&mut self, dst: Reg, imm: i32, is64: bool) { self.alu_ri32(is64, 1, dst, imm); }
    pub fn and_ri(&mut self, dst: Reg, imm: i32, is64: bool) { self.alu_ri32(is64, 4, dst, imm); }
    pub fn sub_ri(&mut self, dst: Reg, imm: i32, is64: bool) { self.alu_ri32(is64, 5, dst, imm); }
    pub fn xor_ri(&mut self, dst: Reg, imm: i32, is64: bool) { self.alu_ri32(is64, 6, dst, imm); }
    pub fn cmp_ri(&mut self, dst: Reg, imm: i32, is64: bool) { self.alu_ri32(is64, 7, dst, imm); }

    pub fn not_r(&mut self, dst: Reg, is64: bool) {
        self.rex(is64, 0, 0, dst.hi());
        self.emit(0xf7);
        self.emit(0xc0 | (2 << 3) | dst.lo());
    }

    pub fn neg_r(&mut self, dst: Reg, is64: bool) {
        self.rex(is64, 0, 0, dst.hi());
        self.emit(0xf7);
        self.emit(0xc0 | (3 << 3) | dst.lo());
    }

    pub fn imul_rr(&mut self, dst: Reg, src: Reg, is64: bool) {
        self.rex(is64, dst.hi(), 0, src.hi());
        self.emit_slice(&[0x0f, 0xaf]);
        self.emit(0xc0 | (dst.lo() << 3) | src.lo());
    }

    pub fn mul_rax(&mut self, src: Reg, signed: bool) {
        self.rex(true, 0, 0, src.hi());
        self.emit(0xf7);
        self.emit(0xc0 | ((if signed { 5 } else { 4 }) << 3) | src.lo());
    }

    pub fn cqo(&mut self) { self.emit_slice(&[0x48, 0x99]); }
    pub fn cdq(&mut self) { self.emit(0x99); }

    pub fn div_rax(&mut self, src: Reg, is64: bool, signed: bool) {
        self.rex(is64, 0, 0, src.hi());
        self.emit(0xf7);
        self.emit(0xc0 | ((if signed { 7 } else { 6 }) << 3) | src.lo());
    }

    pub fn shift_cl(&mut self, ext: u8, dst: Reg, is64: bool) {
        self.rex(is64, 0, 0, dst.hi());
        self.emit(0xd3);
        self.emit(0xc0 | (ext << 3) | dst.lo());
    }

    pub fn shift_imm(&mut self, ext: u8, dst: Reg, imm: u8, is64: bool) {
        self.rex(is64, 0, 0, dst.hi());
        self.emit(0xc1);
        self.emit(0xc0 | (ext << 3) | dst.lo());
        self.emit(imm);
    }

    pub fn bswap(&mut self, dst: Reg, is64: bool) {
        self.rex(is64, 0, 0, dst.hi());
        self.emit_slice(&[0x0f, 0xc8 + dst.lo()]);
    }

    pub fn bsr(&mut self, dst: Reg, src: Reg, is64: bool) {
        self.rex(is64, dst.hi(), 0, src.hi());
        self.emit_slice(&[0x0f, 0xbd]);
        self.emit(0xc0 | (dst.lo() << 3) | src.lo());
    }

    pub fn setcc(&mut self, cc: Cc, dst: Reg) {
        if dst.lo() >= 4 || dst.hi() != 0 {
            self.rex_force(false, 0, 0, dst.hi());
        }
        self.emit_slice(&[0x0f, 0x90 | (cc as u8)]);
        self.emit(0xc0 | dst.lo());
    }

    pub fn cmovcc(&mut self, cc: Cc, dst: Reg, src: Reg) {
        self.rex(true, dst.hi(), 0, src.hi());
        self.emit_slice(&[0x0f, 0x40 | (cc as u8)]);
        self.emit(0xc0 | (dst.lo() << 3) | src.lo());
    }

    pub fn bt_rr(&mut self, bitbase: Reg, bitoffset: Reg) {
        self.rex(true, bitoffset.hi(), 0, bitbase.hi());
        self.emit_slice(&[0x0f, 0xa3]);
        self.emit(0xc0 | (bitoffset.lo() << 3) | bitbase.lo());
    }

    pub fn bt_ri(&mut self, bitbase: Reg, bit: u8) {
        self.rex(true, 0, 0, bitbase.hi());
        self.emit_slice(&[0x0f, 0xba]);
        self.emit(0xc0 | (4 << 3) | bitbase.lo());
        self.emit(bit);
    }

    // --- Atomics ---

    /// `lock xadd [base + disp], src` (old value returned in `src`)
    pub fn lock_xadd(&mut self, base: Reg, disp: i32, src: Reg, is64: bool) {
        self.emit(0xf0);
        self.rex(is64, src.hi(), 0, base.hi());
        self.emit_slice(&[0x0f, 0xc1]);
        self.emit_modrm_disp(src.lo(), base, disp);
    }

    /// `xchg [base + disp], src` (implicitly locked on x86_64)
    pub fn xchg_mr(&mut self, base: Reg, disp: i32, src: Reg, is64: bool) {
        self.rex(is64, src.hi(), 0, base.hi());
        self.emit(0x87);
        self.emit_modrm_disp(src.lo(), base, disp);
    }

    /// `lock cmpxchg [base + disp], src` (compares against rax/eax)
    pub fn lock_cmpxchg(&mut self, base: Reg, disp: i32, src: Reg, is64: bool) {
        self.emit(0xf0);
        self.rex(is64, src.hi(), 0, base.hi());
        self.emit_slice(&[0x0f, 0xb1]);
        self.emit_modrm_disp(src.lo(), base, disp);
    }

    // --- Stack & Control Flow ---

    /// `lock cmpxchg [base], src` on 1, 2, 4 or 8 bytes. `base` must not be rsp, rbp, r12 or r13.
    pub fn lock_cmpxchg_n(&mut self, base: Reg, src: Reg, width: u8) {
        self.emit(0xf0);
        if width == 2 {
            self.emit(0x66);
        }
        let (b, s) = (base as u8, src as u8);
        self.emit(0x40 | ((width == 8) as u8) << 3 | (s >> 3) << 2 | b >> 3);
        self.emit_slice(&[0x0f, if width == 1 { 0xb0 } else { 0xb1 }, (s & 7) << 3 | b & 7]);
    }

    /// `lock cmpxchg16b [r8]`: compares rdx:rax, stores rcx:rbx.
    pub fn lock_cmpxchg16b_r8(&mut self) {
        self.emit_slice(&[0xf0, 0x49, 0x0f, 0xc7, 0x08]);
    }

    pub fn push(&mut self, r: Reg) {
        self.rex(false, 0, 0, r.hi());
        self.emit(0x50 + r.lo());
    }

    pub fn pop(&mut self, r: Reg) {
        self.rex(false, 0, 0, r.hi());
        self.emit(0x58 + r.lo());
    }

    /// Emit `jmp rel32` and return the byte offset of the 4-byte displacement to patch later.
    pub fn jmp_rel32_placeholder(&mut self) -> usize {
        self.emit(0xe9);
        let patch = self.pos();
        self.emit_i32(0);
        patch
    }

    /// Emit `jcc rel32` and return the byte offset of the 4-byte displacement to patch later.
    pub fn jcc_rel32_placeholder(&mut self, cc: Cc) -> usize {
        self.emit_slice(&[0x0f, 0x80 | (cc as u8)]);
        let patch = self.pos();
        self.emit_i32(0);
        patch
    }

    /// Emit `call rel32` and return the byte offset of the 4-byte displacement to patch later.
    pub fn call_rel32_placeholder(&mut self) -> usize {
        self.emit(0xe8);
        let patch = self.pos();
        self.emit_i32(0);
        patch
    }

    /// Patch a previously emitted `rel32` placeholder so it targets `target_pos`.
    pub fn patch_rel32(&mut self, patch_off: usize, target_pos: usize) {
        let rel = (target_pos as isize) - ((patch_off + 4) as isize);
        let bytes = (rel as i32).to_le_bytes();
        self.buf[patch_off..patch_off + 4].copy_from_slice(&bytes);
    }

    pub fn call_m(&mut self, base: Reg, disp: i32) {
        self.rex(false, 0, 0, base.hi());
        self.emit(0xff);
        self.emit_modrm_disp(2, base, disp);
    }

    pub fn call_r(&mut self, target: Reg) {
        self.rex(false, 0, 0, target.hi());
        self.emit(0xff);
        self.emit(0xd0 | target.lo());
    }

    pub fn jmp_r(&mut self, target: Reg) {
        self.rex(false, 0, 0, target.hi());
        self.emit(0xff);
        self.emit(0xe0 | target.lo());
    }

    pub fn ret(&mut self) { self.emit(0xc3); }
    pub fn nop(&mut self) { self.emit(0x90); }
    pub fn ud2(&mut self) { self.emit_slice(&[0x0f, 0x0b]); }
    pub fn mfence(&mut self) { self.emit_slice(&[0x0f, 0xae, 0xf0]); }
    pub fn lfence(&mut self) { self.emit_slice(&[0x0f, 0xae, 0xe8]); }

    // --- SSE2 / SSE4.1 Scalar & 128-bit Vector ---

    pub fn movdqu_load(&mut self, dst: Xmm, base: Reg, disp: i32) {
        self.emit(0xf3);
        self.rex(false, 0, 0, base.hi());
        self.emit_slice(&[0x0f, 0x6f]);
        self.emit_modrm_disp(dst as u8, base, disp);
    }

    pub fn movdqu_store(&mut self, base: Reg, disp: i32, src: Xmm) {
        self.emit(0xf3);
        self.rex(false, 0, 0, base.hi());
        self.emit_slice(&[0x0f, 0x7f]);
        self.emit_modrm_disp(src as u8, base, disp);
    }

    pub fn movsd_load(&mut self, dst: Xmm, base: Reg, disp: i32) {
        self.emit(0xf2);
        self.rex(false, 0, 0, base.hi());
        self.emit_slice(&[0x0f, 0x10]);
        self.emit_modrm_disp(dst as u8, base, disp);
    }

    pub fn movsd_store(&mut self, base: Reg, disp: i32, src: Xmm) {
        self.emit(0xf2);
        self.rex(false, 0, 0, base.hi());
        self.emit_slice(&[0x0f, 0x11]);
        self.emit_modrm_disp(src as u8, base, disp);
    }

    pub fn movss_load(&mut self, dst: Xmm, base: Reg, disp: i32) {
        self.emit(0xf3);
        self.rex(false, 0, 0, base.hi());
        self.emit_slice(&[0x0f, 0x10]);
        self.emit_modrm_disp(dst as u8, base, disp);
    }

    pub fn movss_store(&mut self, base: Reg, disp: i32, src: Xmm) {
        self.emit(0xf3);
        self.rex(false, 0, 0, base.hi());
        self.emit_slice(&[0x0f, 0x11]);
        self.emit_modrm_disp(src as u8, base, disp);
    }

    pub fn sse_binop(&mut self, prefix: Option<u8>, op: u8, dst: Xmm, src: Xmm) {
        if let Some(p) = prefix {
            self.emit(p);
        }
        self.emit_slice(&[0x0f, op, 0xc0 | ((dst as u8) << 3) | (src as u8)]);
    }

    pub fn sse41_binop(&mut self, op3: u8, dst: Xmm, src: Xmm) {
        self.emit_slice(&[0x66, 0x0f, 0x38, op3, 0xc0 | ((dst as u8) << 3) | (src as u8)]);
    }

    pub fn cvtsi2sd(&mut self, dst: Xmm, src: Reg, is64: bool) {
        self.emit(0xf2);
        self.rex(is64, 0, 0, src.hi());
        self.emit_slice(&[0x0f, 0x2a, 0xc0 | ((dst as u8) << 3) | src.lo()]);
    }

    pub fn cvtsi2ss(&mut self, dst: Xmm, src: Reg, is64: bool) {
        self.emit(0xf3);
        self.rex(is64, 0, 0, src.hi());
        self.emit_slice(&[0x0f, 0x2a, 0xc0 | ((dst as u8) << 3) | src.lo()]);
    }

    pub fn cvttsd2si(&mut self, dst: Reg, src: Xmm, is64: bool) {
        self.emit(0xf2);
        self.rex(is64, dst.hi(), 0, 0);
        self.emit_slice(&[0x0f, 0x2c, 0xc0 | (dst.lo() << 3) | (src as u8)]);
    }

    pub fn cvttss2si(&mut self, dst: Reg, src: Xmm, is64: bool) {
        self.emit(0xf3);
        self.rex(is64, dst.hi(), 0, 0);
        self.emit_slice(&[0x0f, 0x2c, 0xc0 | (dst.lo() << 3) | (src as u8)]);
    }

    pub fn ucomisd(&mut self, a: Xmm, b: Xmm) {
        self.emit_slice(&[0x66, 0x0f, 0x2e, 0xc0 | ((a as u8) << 3) | (b as u8)]);
    }

    pub fn ucomiss(&mut self, a: Xmm, b: Xmm) {
        self.emit_slice(&[0x0f, 0x2e, 0xc0 | ((a as u8) << 3) | (b as u8)]);
    }
}
