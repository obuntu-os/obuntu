//! Reference interpreter for the A64 instruction set (base ISA: data processing,
//! branches, loads/stores incl. pairs, exclusives, acquire/release, LSE atomics,
//! system registers user code uses, CRC32, pointer authentication).
//! Floating point and Advanced SIMD live in `simd.rs`.
//!
//! Written from the Arm A64 ISA description. It is the semantic reference the
//! translator is tested against, and the translator calls it for instructions it
//! does not translate inline.

use super::cpu::*;
use std::sync::atomic::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Next,
    Jump(u64),
    Svc(u16),
    Brk(u16),
    Udf(u32),
    /// IC IVAU: guest code at this address may have changed.
    IcInval(u64),
}

#[inline]
pub fn bits(i: u32, hi: u32, lo: u32) -> u32 {
    (i >> lo) & ((1u32 << (hi - lo + 1)) - 1)
}
#[inline]
pub fn bit(i: u32, b: u32) -> u32 {
    (i >> b) & 1
}
#[inline]
pub fn sext(v: u64, nbits: u32) -> i64 {
    ((v << (64 - nbits)) as i64) >> (64 - nbits)
}
#[inline]
fn mask(size: u32) -> u64 {
    if size == 64 { u64::MAX } else { (1u64 << size) - 1 }
}

// ------------------------------------------------------------------ memory

#[inline]
pub unsafe fn rd(a: u64, n: u32) -> u64 {
    match n {
        1 => *(a as *const u8) as u64,
        2 => (a as *const u16).read_unaligned() as u64,
        4 => (a as *const u32).read_unaligned() as u64,
        _ => (a as *const u64).read_unaligned(),
    }
}
/// `OBUNTU_MAC_WATCH_STORE=<hex low bits>`: report guest stores of a value whose low 20 bits
/// match into memory away from it (a stack address escaping into the heap). Interpreter mode.
fn watch_store(a: u64, v: u64) {
    static W: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    let Some(bits) = *W.get_or_init(|| std::env::var("OBUNTU_MAC_WATCH_STORE").ok().and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok())) else { return };
    if v & 0xfffff == bits && v >> 40 == 0x7f || (v & 0xfffff == bits && (v >> 44) == 7) {
        if a.abs_diff(v) > (1 << 20) {
            let pc = super::current_guest_pc();
            eprintln!("watch: store {v:#x} to {a:#x} at {}", crate::loader::describe(pc));
        }
    }
}
#[inline]
pub unsafe fn wr(a: u64, n: u32, v: u64) {
    if n == 8 {
        watch_store(a, v);
    }
    match n {
        1 => *(a as *mut u8) = v as u8,
        2 => (a as *mut u16).write_unaligned(v as u16),
        4 => (a as *mut u32).write_unaligned(v as u32),
        _ => (a as *mut u64).write_unaligned(v),
    }
}
#[inline]
pub unsafe fn rd128(a: u64) -> u128 {
    (a as *const u128).read_unaligned()
}
#[inline]
pub unsafe fn wr128(a: u64, v: u128) {
    watch_store(a, v as u64);
    watch_store(a + 8, (v >> 64) as u64);
    (a as *mut u128).write_unaligned(v)
}

// ------------------------------------------------------------------ arithmetic helpers

/// AddWithCarry: (result, nzcv) for 32- or 64-bit operands.
pub fn add_with_carry(x: u64, y: u64, carry: bool, sf: bool) -> (u64, u64) {
    if sf {
        let (r1, c1) = x.overflowing_add(y);
        let (r, c2) = r1.overflowing_add(carry as u64);
        let c = c1 || c2;
        let v = ((x ^ r) & (y ^ r)) >> 63 != 0;
        let mut f = 0;
        if r >> 63 != 0 { f |= N; }
        if r == 0 { f |= Z; }
        if c { f |= C; }
        if v { f |= V; }
        (r, f)
    } else {
        let (x, y) = (x as u32, y as u32);
        let (r1, c1) = x.overflowing_add(y);
        let (r, c2) = r1.overflowing_add(carry as u32);
        let c = c1 || c2;
        let v = ((x ^ r) & (y ^ r)) >> 31 != 0;
        let mut f = 0;
        if r >> 31 != 0 { f |= N; }
        if r == 0 { f |= Z; }
        if c { f |= C; }
        if v { f |= V; }
        (r as u64, f)
    }
}

pub fn logic_flags(r: u64, sf: bool) -> u64 {
    let mut f = 0;
    let neg = if sf { r >> 63 } else { (r >> 31) & 1 };
    if neg != 0 { f |= N; }
    if (if sf { r } else { r & 0xffff_ffff }) == 0 { f |= Z; }
    f
}

fn ror(x: u64, sh: u32, size: u32) -> u64 {
    let sh = sh % size;
    if sh == 0 {
        return x & mask(size);
    }
    ((x >> sh) | (x << (size - sh))) & mask(size)
}

fn replicate(v: u64, esize: u32) -> u64 {
    let mut r = 0;
    let mut i = 0;
    while i < 64 {
        r |= (v & mask(esize)) << i;
        i += esize;
    }
    r
}

/// DecodeBitMasks (logical immediates and bitfield moves).
pub fn decode_bit_masks(n: u32, imms: u32, immr: u32, immediate: bool, datasize: u32) -> Option<(u64, u64)> {
    let combined = (n << 6) | (!imms & 0x3f);
    if combined == 0 {
        return None;
    }
    let len = 31 - combined.leading_zeros();
    if len < 1 {
        return None;
    }
    let esize = 1u32 << len;
    if esize > datasize {
        return None;
    }
    let levels = (1u32 << len) - 1;
    if immediate && (imms & levels) == levels {
        return None;
    }
    let s = imms & levels;
    let r = immr & levels;
    let diff = s.wrapping_sub(r) & 0x3f;
    let d = diff & levels;
    let welem = mask(s + 1);
    let telem = mask(d + 1);
    let wmask = replicate(ror(welem, r, esize), esize) & mask(datasize);
    let tmask = replicate(telem, esize) & mask(datasize);
    Some((wmask, tmask))
}

fn shift_reg(v: u64, ty: u32, amt: u32, sf: bool) -> u64 {
    let size = if sf { 64 } else { 32 };
    let v = v & mask(size);
    let amt = amt % size;
    match ty {
        0 => (v << amt) & mask(size),
        1 => v >> amt,
        2 => (sext(v, size) >> amt) as u64 & mask(size),
        _ => ror(v, amt, size),
    }
}

/// ExtendReg: option 0..7 = UXTB UXTH UXTW UXTX SXTB SXTH SXTW SXTX, then << shift.
pub fn extend_reg(v: u64, option: u32, shift: u32) -> u64 {
    let x = match option {
        0 => v & 0xff,
        1 => v & 0xffff,
        2 => v & 0xffff_ffff,
        3 => v,
        4 => v as u8 as i8 as i64 as u64,
        5 => v as u16 as i16 as i64 as u64,
        6 => v as u32 as i32 as i64 as u64,
        _ => v,
    };
    x << shift
}

// ------------------------------------------------------------------ CRC32

fn crc32_update(mut crc: u32, data: u64, bytes: u32, poly: u32) -> u32 {
    for i in 0..bytes {
        crc ^= ((data >> (8 * i)) & 0xff) as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ poly } else { crc >> 1 };
        }
    }
    crc
}

// ------------------------------------------------------------------ pointer authentication
//
// Obuntu never signs pointers (arm64e images are loaded with their authenticated
// pointers written unsigned), so a PAC* leaves the value as is and AUT*/XPAC*
// strip any high bits a pointer could carry. Code that signs then authenticates
// gets its pointer back unchanged, which is what a successful check does.

#[inline]
pub fn strip_pac(v: u64) -> u64 {
    // user virtual addresses are below 2^47 on x86-64 Linux
    if v >> 55 & 1 != 0 && v >> 47 == (1 << 17) - 1 {
        v
    } else {
        v & 0x0000_7fff_ffff_ffff
    }
}

// ------------------------------------------------------------------ system registers

pub fn sysreg_id(o0: u32, o1: u32, crn: u32, crm: u32, o2: u32) -> u32 {
    (o0 << 14) | (o1 << 11) | (crn << 7) | (crm << 3) | o2
}
pub const SR_NZCV: u32 = (3 << 14) | (3 << 11) | (4 << 7) | (2 << 3);
pub const SR_FPCR: u32 = (3 << 14) | (3 << 11) | (4 << 7) | (4 << 3);
pub const SR_FPSR: u32 = SR_FPCR | 1;
pub const SR_TPIDR: u32 = (3 << 14) | (3 << 11) | (13 << 7) | 2;
pub const SR_TPIDRRO: u32 = (3 << 14) | (3 << 11) | (13 << 7) | 3;
pub const SR_CNTFRQ: u32 = (3 << 14) | (3 << 11) | (14 << 7);
pub const SR_CNTPCT: u32 = SR_CNTFRQ | 1;
pub const SR_CNTVCT: u32 = SR_CNTFRQ | 2;
pub const SR_CNTPCTSS: u32 = SR_CNTFRQ | 5;
pub const SR_CNTVCTSS: u32 = SR_CNTFRQ | 6;
pub const SR_CTR: u32 = (3 << 14) | (3 << 11) | 1;
pub const SR_DCZID: u32 = (3 << 14) | (3 << 11) | 7;
pub const SR_DIT: u32 = (3 << 14) | (3 << 11) | (4 << 7) | (2 << 3) | 5;
pub const SR_SSBS: u32 = (3 << 14) | (3 << 11) | (4 << 7) | (2 << 3) | 6;
pub const SR_TCO: u32 = (3 << 14) | (3 << 11) | (4 << 7) | (2 << 3) | 7;
pub const SR_MIDR: u32 = 3 << 14;
pub const SR_MPIDR: u32 = (3 << 14) | 5;

/// Apple silicon's generic timer runs at 24 MHz.
pub const CNTFRQ: u64 = 24_000_000;

pub fn cntvct() -> u64 {
    #[repr(C)]
    struct Ts {
        s: i64,
        ns: i64,
    }
    extern "C" {
        fn clock_gettime(c: i32, t: *mut Ts) -> i32;
    }
    let mut t = Ts { s: 0, ns: 0 };
    unsafe { clock_gettime(1, &mut t) };
    // 24 MHz = 3 ticks per 125 ns
    (t.s as u64) * CNTFRQ + (t.ns as u64) * 3 / 125
}

/// FPCR -> MXCSR (rounding mode, flush-to-zero) so host SSE arithmetic follows the guest.
pub fn apply_fpcr(fpcr: u64) {
    let rm = (fpcr >> 22) & 3; // 0 RN, 1 RP, 2 RM, 3 RZ
    let x86rc = match rm {
        0 => 0,
        1 => 2,
        2 => 1,
        _ => 3,
    };
    let fz = (fpcr >> 24) & 1;
    unsafe {
        let mut m: u32 = 0;
        std::arch::asm!("stmxcsr [{}]", in(reg) &mut m);
        m = (m & !(3 << 13) & !(1 << 15) & !(1 << 6)) | (x86rc << 13) as u32 | ((fz as u32) << 15) | ((fz as u32) << 6);
        std::arch::asm!("ldmxcsr [{}]", in(reg) &m);
    }
}

/// MXCSR exception flags -> FPSR cumulative flags (IOC DZC OFC UFC IXC IDC).
pub fn read_fpsr(cpu: &Cpu) -> u64 {
    let mut m: u32 = 0;
    unsafe { std::arch::asm!("stmxcsr [{}]", in(reg) &mut m) };
    let mut f = cpu.fpsr & !0x9f;
    if m & 1 != 0 { f |= 1; } // IE -> IOC
    if m & 4 != 0 { f |= 2; } // ZE -> DZC
    if m & 8 != 0 { f |= 4; } // OE -> OFC
    if m & 16 != 0 { f |= 8; } // UE -> UFC
    if m & 32 != 0 { f |= 16; } // PE -> IXC
    if m & 2 != 0 { f |= 0x80; } // DE -> IDC
    f
}
pub fn write_fpsr(cpu: &mut Cpu, v: u64) {
    cpu.fpsr = v & 0xf800_009f;
    let mut m: u32 = 0;
    unsafe { std::arch::asm!("stmxcsr [{}]", in(reg) &mut m) };
    m &= !0x3f;
    if v & 1 != 0 { m |= 1; }
    if v & 2 != 0 { m |= 4; }
    if v & 4 != 0 { m |= 8; }
    if v & 8 != 0 { m |= 16; }
    if v & 16 != 0 { m |= 32; }
    if v & 0x80 != 0 { m |= 2; }
    unsafe { std::arch::asm!("ldmxcsr [{}]", in(reg) &m) };
}

// ------------------------------------------------------------------ entry point

/// Execute one instruction at cpu.pc. The caller advances pc on Flow::Next.
pub fn exec(cpu: &mut Cpu, i: u32) -> Flow {
    let op0 = bits(i, 28, 25);
    match op0 {
        0b1000 | 0b1001 => dp_imm(cpu, i),
        0b1010 | 0b1011 => branch_sys(cpu, i),
        0b0100 | 0b0110 | 0b1100 | 0b1110 => ldst(cpu, i),
        0b0101 | 0b1101 => dp_reg(cpu, i),
        0b0111 | 0b1111 => super::simd::exec(cpu, i),
        _ => Flow::Udf(i),
    }
}

// ------------------------------------------------------------------ data processing (immediate)

fn dp_imm(cpu: &mut Cpu, i: u32) -> Flow {
    let sf = bit(i, 31) == 1;
    let rd = bits(i, 4, 0);
    let rn = bits(i, 9, 5);
    match bits(i, 25, 23) {
        0b000 | 0b001 => {
            // ADR / ADRP
            let imm = sext(((bits(i, 23, 5) << 2) | bits(i, 30, 29)) as u64, 21);
            let v = if bit(i, 31) == 1 {
                (cpu.pc & !0xfff).wrapping_add((imm << 12) as u64)
            } else {
                cpu.pc.wrapping_add(imm as u64)
            };
            cpu.setr(rd, v);
        }
        0b010 => {
            let op = bit(i, 30);
            let s = bit(i, 29) == 1;
            let mut imm = bits(i, 21, 10) as u64;
            if bit(i, 22) == 1 {
                imm <<= 12;
            }
            let x = cpu.xs(rn);
            let (r, f) = if op == 1 { add_with_carry(x, !imm, true, sf) } else { add_with_carry(x, imm, false, sf) };
            let r = if sf { r } else { r & 0xffff_ffff };
            if s {
                cpu.nzcv = f;
                cpu.setr(rd, r);
            } else {
                cpu.sets(rd, r);
            }
        }
        0b011 => return Flow::Udf(i), // add/sub immediate with tags (MTE)
        0b100 => {
            let opc = bits(i, 30, 29);
            let n = bit(i, 22);
            if !sf && n == 1 {
                return Flow::Udf(i);
            }
            let Some((imm, _)) = decode_bit_masks(n, bits(i, 15, 10), bits(i, 21, 16), true, if sf { 64 } else { 32 }) else {
                return Flow::Udf(i);
            };
            let x = cpu.xr(rn);
            let r = match opc {
                0 | 3 => x & imm,
                1 => x | imm,
                _ => x ^ imm,
            };
            let r = if sf { r } else { r & 0xffff_ffff };
            if opc == 3 {
                cpu.nzcv = logic_flags(r, sf);
                cpu.setr(rd, r);
            } else {
                cpu.sets(rd, r);
            }
        }
        0b101 => {
            let opc = bits(i, 30, 29);
            let hw = bits(i, 22, 21);
            if !sf && hw > 1 {
                return Flow::Udf(i);
            }
            let imm = (bits(i, 20, 5) as u64) << (hw * 16);
            let r = match opc {
                0 => !imm,
                2 => imm,
                3 => (cpu.xr(rd) & !(0xffffu64 << (hw * 16))) | imm,
                _ => return Flow::Udf(i),
            };
            cpu.setr(rd, if sf { r } else { r & 0xffff_ffff });
        }
        0b110 => {
            let opc = bits(i, 30, 29);
            let n = bit(i, 22);
            let size = if sf { 64 } else { 32 };
            if (sf as u32) != n || opc == 3 {
                return Flow::Udf(i);
            }
            let immr = bits(i, 21, 16);
            let imms = bits(i, 15, 10);
            let Some((wmask, tmask)) = decode_bit_masks(n, imms, immr, false, size) else { return Flow::Udf(i) };
            let src = cpu.xr(rn) & mask(size);
            let r = match opc {
                0 => {
                    let bot = ror(src, immr, size) & wmask;
                    let top = if (src >> imms) & 1 != 0 { mask(size) } else { 0 };
                    (top & !tmask) | (bot & tmask)
                }
                1 => {
                    let dst = cpu.xr(rd) & mask(size);
                    let bot = (dst & !wmask) | (ror(src, immr, size) & wmask);
                    (dst & !tmask) | (bot & tmask)
                }
                _ => ror(src, immr, size) & wmask & tmask,
            };
            cpu.setr(rd, r & mask(size));
        }
        _ => {
            // EXTR
            let size = if sf { 64 } else { 32 };
            let rm = bits(i, 20, 16);
            let lsb = bits(i, 15, 10);
            if bits(i, 30, 29) != 0 || bit(i, 22) != sf as u32 || bit(i, 21) != 0 || lsb >= size {
                return Flow::Udf(i);
            }
            let hi = cpu.xr(rn) & mask(size);
            let lo = cpu.xr(rm) & mask(size);
            let r = if lsb == 0 { lo } else { ((lo >> lsb) | (hi << (size - lsb))) & mask(size) };
            cpu.setr(rd, r);
        }
    }
    Flow::Next
}

// ------------------------------------------------------------------ branches, exceptions, system

fn branch_sys(cpu: &mut Cpu, i: u32) -> Flow {
    let pc = cpu.pc;
    if bits(i, 30, 26) == 0b00101 {
        // B / BL
        let off = sext(bits(i, 25, 0) as u64, 26) << 2;
        if bit(i, 31) == 1 {
            cpu.x[30] = pc + 4;
        }
        return Flow::Jump(pc.wrapping_add(off as u64));
    }
    if bits(i, 31, 24) == 0b0101_0100 {
        // B.cond (and BC.cond)
        let off = sext(bits(i, 23, 5) as u64, 19) << 2;
        return if cpu.cond(bits(i, 3, 0)) { Flow::Jump(pc.wrapping_add(off as u64)) } else { Flow::Next };
    }
    if bits(i, 30, 25) == 0b011010 {
        // CBZ / CBNZ
        let sf = bit(i, 31) == 1;
        let v = cpu.xr(bits(i, 4, 0));
        let v = if sf { v } else { v & 0xffff_ffff };
        let off = sext(bits(i, 23, 5) as u64, 19) << 2;
        let take = (v == 0) != (bit(i, 24) == 1);
        return if take { Flow::Jump(pc.wrapping_add(off as u64)) } else { Flow::Next };
    }
    if bits(i, 30, 25) == 0b011011 {
        // TBZ / TBNZ
        let b = (bit(i, 31) << 5) | bits(i, 23, 19);
        let v = (cpu.xr(bits(i, 4, 0)) >> b) & 1;
        let off = sext(bits(i, 18, 5) as u64, 14) << 2;
        let take = (v == 0) != (bit(i, 24) == 1);
        return if take { Flow::Jump(pc.wrapping_add(off as u64)) } else { Flow::Next };
    }
    if bits(i, 31, 24) == 0b1101_0100 {
        let opc = bits(i, 23, 21);
        let imm = bits(i, 20, 5) as u16;
        return match (opc, bits(i, 4, 0)) {
            (0, 1) => Flow::Svc(imm),
            (1, 0) => Flow::Brk(imm),
            (2, 0) => Flow::Brk(imm), // HLT: debugger halt, same as a breakpoint for user code
            _ => Flow::Udf(i),
        };
    }
    if bits(i, 31, 22) == 0b1101_0101_00 {
        return system(cpu, i);
    }
    if bits(i, 31, 25) == 0b1101011 {
        return branch_reg(cpu, i);
    }
    Flow::Udf(i)
}

fn branch_reg(cpu: &mut Cpu, i: u32) -> Flow {
    let opc = bits(i, 24, 21);
    let op2 = bits(i, 20, 16);
    let op3 = bits(i, 15, 10);
    let rn = bits(i, 9, 5);
    let op4 = bits(i, 4, 0);
    if op2 != 0b11111 {
        return Flow::Udf(i);
    }
    let pc = cpu.pc;
    match opc {
        0 | 1 | 2 => {
            // BR / BLR / RET and their authenticated forms (BRAAZ, BLRAAZ, RETAA ...)
            let target = match op3 {
                0 if op4 == 0 => cpu.xr(rn),
                0b000010 | 0b000011 if opc == 2 && rn == 31 && op4 == 31 => cpu.x[30], // RETAA/RETAB
                0b000010 | 0b000011 if op4 == 31 => cpu.xr(rn), // BRAAZ/BRABZ/BLRAAZ/BLRABZ
                _ => return Flow::Udf(i),
            };
            let target = if op3 != 0 { strip_pac(target) } else { target };
            if opc == 1 {
                cpu.x[30] = pc + 4;
            }
            Flow::Jump(target)
        }
        8 | 9 if op3 == 0b000010 || op3 == 0b000011 => {
            // BRAA/BRAB/BLRAA/BLRAB with a modifier register
            let t = strip_pac(cpu.xr(rn));
            if opc == 9 {
                cpu.x[30] = pc + 4;
            }
            Flow::Jump(t)
        }
        _ => Flow::Udf(i),
    }
}

fn system(cpu: &mut Cpu, i: u32) -> Flow {
    let l = bit(i, 21);
    let op0 = bits(i, 20, 19);
    let op1 = bits(i, 18, 16);
    let crn = bits(i, 15, 12);
    let crm = bits(i, 11, 8);
    let op2 = bits(i, 7, 5);
    let rt = bits(i, 4, 0);
    if op0 == 0 && l == 0 {
        if crn == 2 && rt == 31 {
            // hints: NOP YIELD WFE WFI SEV SEVL, PAC hints, BTI, CSDB, ESB...
            let h = (crm << 3) | op2;
            match h {
                0b0001_000 => cpu.x[17] = strip_pac(cpu.x[17]), // PACIA1716: unsigned (see strip_pac)
                0b0001_100 | 0b0001_110 => cpu.x[17] = strip_pac(cpu.x[17]), // AUTIA1716/AUTIB1716
                0b0000_111 => cpu.x[30] = strip_pac(cpu.x[30]), // XPACLRI
                0b0011_101 | 0b0011_111 | 0b0011_100 | 0b0011_110 => cpu.x[30] = strip_pac(cpu.x[30]), // AUTIASP/AUTIBSP/AUTIAZ/AUTIBZ
                0b0000_010 | 0b0000_011 => std::hint::spin_loop(), // WFE / WFI
                0b0000_001 => std::thread::yield_now(),           // YIELD
                _ => {}                                           // NOP, PACIASP/PACIBSP (unsigned), BTI, CSDB, SEV...
            }
            return Flow::Next;
        }
        if crn == 3 && rt == 31 {
            match op2 {
                2 => {
                    cpu.excl_addr = u64::MAX; // CLREX
                }
                4 | 5 => fence(Ordering::SeqCst), // DSB / DMB
                6 => fence(Ordering::SeqCst),     // ISB
                7 => {}                            // SB
                _ => {}
            }
            return Flow::Next;
        }
        if crn == 4 {
            // MSR (immediate): PSTATE fields user code may touch
            let pf = (op1 << 3) | op2;
            match pf {
                0b011_010 | 0b011_100 => {} // DIT, TCO
                0b011_001 => {}             // SSBS
                0b000_000 => cpu.nzcv ^= C, // CFINV
                0b000_001 => {
                    // XAFLAG
                    let (n, z, c, v) = (cpu.flag(N), cpu.flag(Z), cpu.flag(C), cpu.flag(V));
                    let nn = !c && !z;
                    let nz = z && c;
                    let nc = c || z;
                    let nv = !c && z;
                    let _ = (n, v);
                    cpu.nzcv = (if nn { N } else { 0 }) | (if nz { Z } else { 0 }) | (if nc { C } else { 0 }) | (if nv { V } else { 0 });
                }
                0b000_010 => {
                    // AXFLAG
                    let (z, c, v) = (cpu.flag(Z), cpu.flag(C), cpu.flag(V));
                    let nz = z || v;
                    let nc = c && !v;
                    cpu.nzcv = (if nz { Z } else { 0 }) | (if nc { C } else { 0 });
                }
                _ => {}
            }
            return Flow::Next;
        }
        return Flow::Udf(i);
    }
    if op0 == 1 {
        // SYS / SYSL: cache maintenance user code may run
        if l == 0 && op1 == 3 && crn == 7 {
            let a = cpu.xr(rt);
            match (crm, op2) {
                (4, 1) => {
                    // DC ZVA: zero a 64-byte block
                    let b = a & !63;
                    unsafe { std::ptr::write_bytes(b as *mut u8, 0, 64) };
                }
                (5, 1) => return Flow::IcInval(a), // IC IVAU
                _ => {}                            // DC CVAU/CVAC/CIVAC/CVAP: coherent on x86
            }
            return Flow::Next;
        }
        return Flow::Next;
    }
    // MRS / MSR (register)
    let id = sysreg_id(op0, op1, crn, crm, op2);
    if l == 1 {
        let v = match id {
            SR_NZCV => cpu.nzcv,
            SR_FPCR => cpu.fpcr,
            SR_FPSR => read_fpsr(cpu),
            SR_TPIDR => cpu.tpidr,
            SR_TPIDRRO => cpu.tpidrro,
            SR_CNTFRQ => CNTFRQ,
            SR_CNTPCT | SR_CNTVCT | SR_CNTPCTSS | SR_CNTVCTSS => cntvct(),
            // 64-byte lines for I and D caches, DminLine/IminLine = log2(64/4)
            SR_CTR => 0x8444_c004,
            SR_DCZID => 4, // DC ZVA block = 4 words << 4 = 64 bytes
            SR_DIT | SR_SSBS | SR_TCO => 0,
            SR_MIDR => 0x611f_0221, // Apple, implementer 0x61
            SR_MPIDR => 0x8000_0000,
            _ => return Flow::Udf(i),
        };
        cpu.setr(rt, v);
    } else {
        let v = cpu.xr(rt);
        match id {
            SR_NZCV => cpu.nzcv = v & 0xf000_0000,
            SR_FPCR => {
                cpu.fpcr = v & 0x07ff_9f00;
                apply_fpcr(cpu.fpcr);
            }
            SR_FPSR => write_fpsr(cpu, v),
            SR_TPIDR => cpu.tpidr = v,
            SR_DIT | SR_SSBS | SR_TCO => {}
            _ => return Flow::Udf(i),
        }
    }
    Flow::Next
}

// ------------------------------------------------------------------ data processing (register)

fn dp_reg(cpu: &mut Cpu, i: u32) -> Flow {
    let sf = bit(i, 31) == 1;
    let rd = bits(i, 4, 0);
    let rn = bits(i, 9, 5);
    let rm = bits(i, 20, 16);
    let size = if sf { 64 } else { 32 };
    let op1 = bit(i, 28);
    let op2 = bits(i, 24, 21);
    if op1 == 0 {
        if op2 & 0b1000 == 0 {
            // logical (shifted register)
            let opc = bits(i, 30, 29);
            let imm6 = bits(i, 15, 10);
            if !sf && imm6 >= 32 {
                return Flow::Udf(i);
            }
            let mut b = shift_reg(cpu.xr(rm), bits(i, 23, 22), imm6, sf);
            if bit(i, 21) == 1 {
                b = !b & mask(size);
            }
            let a = cpu.xr(rn) & mask(size);
            let r = match opc {
                0 | 3 => a & b,
                1 => a | b,
                _ => a ^ b,
            };
            if opc == 3 {
                cpu.nzcv = logic_flags(r, sf);
            }
            cpu.setr(rd, r);
            return Flow::Next;
        }
        let op = bit(i, 30) == 1;
        let s = bit(i, 29) == 1;
        let (a, b, to_sp) = if op2 & 1 == 0 {
            // add/sub shifted register
            let sh = bits(i, 23, 22);
            let imm6 = bits(i, 15, 10);
            if sh == 3 || (!sf && imm6 >= 32) {
                return Flow::Udf(i);
            }
            (cpu.xr(rn), shift_reg(cpu.xr(rm), sh, imm6, sf), false)
        } else {
            // add/sub extended register
            let imm3 = bits(i, 12, 10);
            if imm3 > 4 || bits(i, 23, 22) != 0 {
                return Flow::Udf(i);
            }
            (cpu.xs(rn), extend_reg(cpu.xr(rm), bits(i, 15, 13), imm3), !s)
        };
        let (r, f) = if op { add_with_carry(a, !b, true, sf) } else { add_with_carry(a, b, false, sf) };
        let r = r & mask(size);
        if s {
            cpu.nzcv = f;
        }
        if to_sp { cpu.sets(rd, r) } else { cpu.setr(rd, r) }
        return Flow::Next;
    }
    // op1 == 1
    match op2 {
        0b0000 => {
            let op3 = bits(i, 15, 10);
            if op3 == 0 {
                // ADC / ADCS / SBC / SBCS
                let a = cpu.xr(rn);
                let b = cpu.xr(rm);
                let c = cpu.flag(C);
                let (r, f) = if bit(i, 30) == 1 { add_with_carry(a, !b, c, sf) } else { add_with_carry(a, b, c, sf) };
                if bit(i, 29) == 1 {
                    cpu.nzcv = f;
                }
                cpu.setr(rd, r & mask(size));
                return Flow::Next;
            }
            if op3 & 0x1f == 1 && bits(i, 30, 29) == 0b01 && sf {
                // RMIF
                let imm6 = bits(i, 20, 15);
                let m = bits(i, 3, 0) as u64;
                let t = ror(cpu.xr(rn), imm6, 64);
                cpu.nzcv = (cpu.nzcv & !(m << 28)) | ((t & m) << 28);
                return Flow::Next;
            }
            if op3 & 0xf == 2 && bits(i, 30, 29) == 0b01 && !sf {
                // SETF8 / SETF16
                let sz = if bit(i, 14) == 1 { 16 } else { 8 };
                let v = cpu.xr(rn);
                let nb = (v >> (sz - 1)) & 1;
                let zb = (v & mask(sz)) == 0;
                let vb = ((v >> sz) & 1) ^ nb;
                cpu.nzcv = (cpu.nzcv & C) | (nb << 31) | ((zb as u64) << 30) | (vb << 28);
                return Flow::Next;
            }
            Flow::Udf(i)
        }
        0b0010 => {
            // conditional compare (register / immediate)
            let o2 = bit(i, 10);
            let o3 = bit(i, 4);
            if o2 != 0 || o3 != 0 || bit(i, 29) == 0 {
                return Flow::Udf(i);
            }
            let a = cpu.xr(rn);
            let b = if bit(i, 11) == 1 { rm as u64 } else { cpu.xr(rm) };
            if cpu.cond(bits(i, 15, 12)) {
                let (_, f) = if bit(i, 30) == 1 { add_with_carry(a, !b, true, sf) } else { add_with_carry(a, b, false, sf) };
                cpu.nzcv = f;
            } else {
                cpu.nzcv = (bits(i, 3, 0) as u64) << 28;
            }
            Flow::Next
        }
        0b0100 => {
            // conditional select
            if bit(i, 29) != 0 || bit(i, 11) != 0 {
                return Flow::Udf(i);
            }
            let o = (bit(i, 30) << 1) | bit(i, 10);
            let r = if cpu.cond(bits(i, 15, 12)) {
                cpu.xr(rn)
            } else {
                let b = cpu.xr(rm);
                match o {
                    0 => b,
                    1 => b.wrapping_add(1),
                    2 => !b,
                    _ => b.wrapping_neg(),
                }
            };
            cpu.setr(rd, r & mask(size));
            Flow::Next
        }
        0b0110 => {
            if bit(i, 30) == 1 {
                dp1(cpu, i)
            } else {
                dp2(cpu, i)
            }
        }
        _ if op2 & 0b1000 != 0 => dp3(cpu, i),
        _ => Flow::Udf(i),
    }
}

fn dp1(cpu: &mut Cpu, i: u32) -> Flow {
    let sf = bit(i, 31) == 1;
    let rd = bits(i, 4, 0);
    let rn = bits(i, 9, 5);
    let opcode2 = bits(i, 20, 16);
    let opcode = bits(i, 15, 10);
    if bit(i, 29) != 0 {
        return Flow::Udf(i);
    }
    if opcode2 == 1 {
        // pointer authentication: PACIA..PACDB (sign), AUTIA..AUTDB, PACIZA.., XPACI/XPACD
        if !sf {
            return Flow::Udf(i);
        }
        match opcode {
            0..=7 => {}                                            // PAC*: unsigned, value kept
            8..=15 => cpu.setr(rd, strip_pac(cpu.xr(rd))),         // PACIZA.. (zero modifier): unsigned
            0b010000 | 0b010001 => cpu.setr(rd, strip_pac(cpu.xr(rd))), // XPACI / XPACD
            _ => return Flow::Udf(i),
        }
        if (4..=7).contains(&opcode) {
            cpu.setr(rd, strip_pac(cpu.xr(rd))); // AUT* with register modifier
        }
        if (12..=15).contains(&opcode) {
            cpu.setr(rd, strip_pac(cpu.xr(rd)));
        }
        return Flow::Next;
    }
    if opcode2 != 0 {
        return Flow::Udf(i);
    }
    let x = cpu.xr(rn);
    let r = match (opcode, sf) {
        (0, true) => x.reverse_bits(),
        (0, false) => (x as u32).reverse_bits() as u64,
        (1, _) => {
            // REV16
            let mut r = 0u64;
            let n = if sf { 4 } else { 2 };
            for k in 0..n {
                let h = (x >> (16 * k)) as u16;
                r |= (h.swap_bytes() as u64) << (16 * k);
            }
            r
        }
        (2, false) => (x as u32).swap_bytes() as u64,
        (2, true) => {
            // REV32
            let lo = (x as u32).swap_bytes() as u64;
            let hi = ((x >> 32) as u32).swap_bytes() as u64;
            lo | hi << 32
        }
        (3, true) => x.swap_bytes(),
        (4, true) => x.leading_zeros() as u64,
        (4, false) => (x as u32).leading_zeros() as u64,
        (5, true) => ((x ^ (x << 1)) | 1).leading_zeros() as u64,
        (5, false) => {
            let w = x as u32;
            ((w ^ (w << 1)) | 1).leading_zeros() as u64
        }
        _ => return Flow::Udf(i),
    };
    cpu.setr(rd, r);
    Flow::Next
}

fn dp2(cpu: &mut Cpu, i: u32) -> Flow {
    let sf = bit(i, 31) == 1;
    let rd = bits(i, 4, 0);
    let rn = bits(i, 9, 5);
    let rm = bits(i, 20, 16);
    let size = if sf { 64 } else { 32 };
    let opcode = bits(i, 15, 10);
    if bit(i, 29) != 0 {
        return Flow::Udf(i);
    }
    let a = cpu.xr(rn) & mask(size);
    let b = cpu.xr(rm) & mask(size);
    let r = match opcode {
        2 => {
            if b == 0 { 0 } else { a / b }
        }
        3 => {
            if b == 0 {
                0
            } else if sf {
                (a as i64).wrapping_div(b as i64) as u64
            } else {
                ((a as u32 as i32).wrapping_div(b as u32 as i32)) as u32 as u64
            }
        }
        8..=11 => shift_reg(a, opcode - 8, (b % size as u64) as u32, sf),
        12 if sf => {
            // PACGA: generic authentication code; Obuntu's keys are zero, so the code is the
            // top half of a keyed mix of both operands (deterministic per process)
            let h = (a ^ b.rotate_left(17)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            h & 0xffff_ffff_0000_0000
        }
        16..=23 => {
            // CRC32{B,H,W,X} (C: Castagnoli)
            let sz = bits(i, 11, 10);
            if (sz == 3) != sf {
                return Flow::Udf(i);
            }
            let poly = if bit(i, 12) == 1 { 0x82F6_3B78 } else { 0xEDB8_8320 };
            crc32_update(cpu.xr(rn) as u32, cpu.xr(rm), 1 << sz, poly) as u64
        }
        _ => return Flow::Udf(i),
    };
    cpu.setr(rd, r & mask(size));
    Flow::Next
}

fn dp3(cpu: &mut Cpu, i: u32) -> Flow {
    let sf = bit(i, 31) == 1;
    let rd = bits(i, 4, 0);
    let rn = bits(i, 9, 5);
    let rm = bits(i, 20, 16);
    let ra = bits(i, 14, 10);
    let o0 = bit(i, 15);
    let op31 = bits(i, 23, 21);
    if bits(i, 30, 29) != 0 {
        return Flow::Udf(i);
    }
    let a = cpu.xr(ra);
    let n = cpu.xr(rn);
    let m = cpu.xr(rm);
    let r = match (op31, sf) {
        (0, _) => {
            let p = n.wrapping_mul(m);
            let r = if o0 == 0 { a.wrapping_add(p) } else { a.wrapping_sub(p) };
            if sf { r } else { r & 0xffff_ffff }
        }
        (1, true) => {
            let p = (n as i32 as i64).wrapping_mul(m as i32 as i64) as u64;
            if o0 == 0 { a.wrapping_add(p) } else { a.wrapping_sub(p) }
        }
        (5, true) => {
            let p = (n as u32 as u64).wrapping_mul(m as u32 as u64);
            if o0 == 0 { a.wrapping_add(p) } else { a.wrapping_sub(p) }
        }
        (2, true) if o0 == 0 => (((n as i64 as i128) * (m as i64 as i128)) >> 64) as u64,
        (6, true) if o0 == 0 => (((n as u128) * (m as u128)) >> 64) as u64,
        _ => return Flow::Udf(i),
    };
    cpu.setr(rd, r);
    Flow::Next
}

// ------------------------------------------------------------------ loads and stores

fn ldst(cpu: &mut Cpu, i: u32) -> Flow {
    let op0 = bits(i, 31, 28);
    let v = bit(i, 26);
    let op2 = bits(i, 24, 23);
    let op3 = bits(i, 21, 16);
    let op4 = bits(i, 11, 10);
    if op0 & 0b1011 == 0 && v == 1 {
        // Advanced SIMD load/store multiple / single structure
        return super::simd::ldst_struct(cpu, i);
    }
    if op0 & 0b0011 == 0 && v == 0 && op2 & 2 == 0 && bits(i, 29, 24) == 0b001000 {
        return ldst_excl(cpu, i);
    }
    if bits(i, 29, 24) == 0b011001 && bit(i, 21) == 0 && op4 == 0 {
        // RCpc unscaled: LDAPUR / STLUR
        return ldapur(cpu, i);
    }
    if bits(i, 29, 27) == 0b011 && bits(i, 25, 24) == 0b00 {
        return ld_literal(cpu, i);
    }
    if bits(i, 29, 27) == 0b101 {
        return ldst_pair(cpu, i);
    }
    if bits(i, 29, 27) == 0b111 {
        if bits(i, 25, 24) == 0b01 {
            let imm = bits(i, 21, 10) as u64;
            return ldst_reg(cpu, i, Addr::UImm(imm));
        }
        if bit(i, 21) == 0 {
            let imm9 = sext(bits(i, 20, 12) as u64, 9) as u64;
            return match op4 {
                0 => ldst_reg(cpu, i, Addr::Unscaled(imm9)),
                1 => ldst_reg(cpu, i, Addr::Post(imm9)),
                2 => ldst_reg(cpu, i, Addr::Unscaled(imm9)), // LDTR/STTR: unprivileged = normal at EL0
                _ => ldst_reg(cpu, i, Addr::Pre(imm9)),
            };
        }
        match op4 {
            0 if v == 0 => return atomic(cpu, i),
            2 => return ldst_reg(cpu, i, Addr::RegOff),
            1 | 3 if v == 0 && bits(i, 31, 30) == 3 => return ldra(cpu, i),
            _ => {}
        }
    }
    let _ = op3;
    Flow::Udf(i)
}

enum Addr {
    UImm(u64),
    Unscaled(u64),
    Pre(u64),
    Post(u64),
    RegOff,
}

fn ldst_reg(cpu: &mut Cpu, i: u32, mode: Addr) -> Flow {
    let size = bits(i, 31, 30);
    let v = bit(i, 26) == 1;
    let opc = bits(i, 23, 22);
    let rn = bits(i, 9, 5);
    let rt = bits(i, 4, 0);
    // access size in bytes (log2)
    let scale = if v && opc & 2 != 0 {
        if size != 0 {
            return Flow::Udf(i);
        }
        4
    } else {
        size
    };
    let base = cpu.xs(rn);
    let (addr, wb) = match mode {
        Addr::UImm(imm) => (base.wrapping_add(imm << scale), None),
        Addr::Unscaled(imm) => (base.wrapping_add(imm), None),
        Addr::Pre(imm) => (base.wrapping_add(imm), Some(base.wrapping_add(imm))),
        Addr::Post(imm) => (base, Some(base.wrapping_add(imm))),
        Addr::RegOff => {
            let option = bits(i, 15, 13);
            if option & 2 == 0 {
                return Flow::Udf(i);
            }
            let sh = if bit(i, 12) == 1 { scale } else { 0 };
            (base.wrapping_add(extend_reg(cpu.xr(bits(i, 20, 16)), option, sh)), None)
        }
    };
    let n = 1u32 << scale;
    unsafe {
        if v {
            let load = opc & 1 == 1;
            if load {
                match n {
                    16 => cpu.setq(rt, rd128(addr)),
                    _ => cpu.setq(rt, rd(addr, n) as u128),
                }
            } else {
                match n {
                    16 => wr128(addr, cpu.q(rt)),
                    _ => wr(addr, n, cpu.v[rt as usize][0]),
                }
            }
        } else {
            match opc {
                0 => wr(addr, n, cpu.xr(rt)),
                1 => {
                    let x = rd(addr, n);
                    cpu.setr(rt, x);
                }
                2 => {
                    if size == 3 {
                        // PRFM / PRFUM: prefetch hint
                    } else {
                        let x = sext(rd(addr, n), 8 * n) as u64;
                        cpu.setr(rt, x);
                    }
                }
                _ => {
                    if size >= 2 {
                        return Flow::Udf(i);
                    }
                    let x = sext(rd(addr, n), 8 * n) as u64 & 0xffff_ffff;
                    cpu.setr(rt, x);
                }
            }
        }
    }
    if let Some(w) = wb {
        cpu.sets(rn, w);
    }
    Flow::Next
}

fn ldra(cpu: &mut Cpu, i: u32) -> Flow {
    // LDRAA / LDRAB: load from an authenticated base with a scaled 10-bit offset
    let s = bit(i, 22);
    let imm = sext(((s << 9) | bits(i, 20, 12)) as u64, 10) << 3;
    let rn = bits(i, 9, 5);
    let rt = bits(i, 4, 0);
    let base = strip_pac(cpu.xs(rn));
    let addr = base.wrapping_add(imm as u64);
    let x = unsafe { rd(addr, 8) };
    if bit(i, 11) == 1 {
        cpu.sets(rn, addr);
    }
    cpu.setr(rt, x);
    Flow::Next
}

fn ld_literal(cpu: &mut Cpu, i: u32) -> Flow {
    let opc = bits(i, 31, 30);
    let v = bit(i, 26) == 1;
    let rt = bits(i, 4, 0);
    let addr = cpu.pc.wrapping_add((sext(bits(i, 23, 5) as u64, 19) << 2) as u64);
    unsafe {
        if v {
            match opc {
                0 => cpu.setq(rt, rd(addr, 4) as u128),
                1 => cpu.setq(rt, rd(addr, 8) as u128),
                2 => cpu.setq(rt, rd128(addr)),
                _ => return Flow::Udf(i),
            }
        } else {
            match opc {
                0 => cpu.setr(rt, rd(addr, 4)),
                1 => cpu.setr(rt, rd(addr, 8)),
                2 => cpu.setr(rt, sext(rd(addr, 4), 32) as u64),
                _ => {} // PRFM literal
            }
        }
    }
    Flow::Next
}

fn ldst_pair(cpu: &mut Cpu, i: u32) -> Flow {
    let opc = bits(i, 31, 30);
    let v = bit(i, 26) == 1;
    let mode = bits(i, 24, 23); // 0 no-allocate, 1 post, 2 offset, 3 pre
    let l = bit(i, 22) == 1;
    let rt2 = bits(i, 14, 10);
    let rn = bits(i, 9, 5);
    let rt = bits(i, 4, 0);
    let (scale, signed) = if v {
        if opc == 3 {
            return Flow::Udf(i);
        }
        (2 + opc, false)
    } else {
        match opc {
            0 => (2, false),
            1 if l => (2, true),
            2 => (3, false),
            _ => return Flow::Udf(i), // STGP (MTE)
        }
    };
    let off = (sext(bits(i, 21, 15) as u64, 7) << scale) as u64;
    let base = cpu.xs(rn);
    let addr = if mode == 1 { base } else { base.wrapping_add(off) };
    let n = 1u32 << scale;
    unsafe {
        if v {
            if l {
                let (a, b) = if n == 16 { (rd128(addr), rd128(addr + 16)) } else { (rd(addr, n) as u128, rd(addr + n as u64, n) as u128) };
                cpu.setq(rt, a);
                cpu.setq(rt2, b);
            } else if n == 16 {
                wr128(addr, cpu.q(rt));
                wr128(addr + 16, cpu.q(rt2));
            } else {
                wr(addr, n, cpu.v[rt as usize][0]);
                wr(addr + n as u64, n, cpu.v[rt2 as usize][0]);
            }
        } else if l {
            let mut a = rd(addr, n);
            let mut b = rd(addr + n as u64, n);
            if signed {
                a = sext(a, 32) as u64;
                b = sext(b, 32) as u64;
            }
            cpu.setr(rt, a);
            cpu.setr(rt2, b);
        } else {
            let (a, b) = (cpu.xr(rt), cpu.xr(rt2));
            wr(addr, n, a);
            wr(addr + n as u64, n, b);
        }
    }
    if mode == 1 || mode == 3 {
        cpu.sets(rn, base.wrapping_add(off));
    }
    Flow::Next
}

fn ldapur(cpu: &mut Cpu, i: u32) -> Flow {
    let size = bits(i, 31, 30);
    let opc = bits(i, 23, 22);
    let rn = bits(i, 9, 5);
    let rt = bits(i, 4, 0);
    let addr = cpu.xs(rn).wrapping_add(sext(bits(i, 20, 12) as u64, 9) as u64);
    let n = 1u32 << size;
    unsafe {
        match opc {
            0 => {
                fence(Ordering::SeqCst);
                wr(addr, n, cpu.xr(rt));
            }
            1 => cpu.setr(rt, rd(addr, n)),
            2 => {
                if size == 3 {
                    return Flow::Udf(i);
                }
                cpu.setr(rt, sext(rd(addr, n), 8 * n) as u64)
            }
            _ => {
                if size >= 2 {
                    return Flow::Udf(i);
                }
                cpu.setr(rt, sext(rd(addr, n), 8 * n) as u64 & 0xffff_ffff)
            }
        }
    }
    Flow::Next
}

// ---- exclusives, acquire/release, compare-and-swap

unsafe fn cas_sized(addr: u64, n: u32, expect: u64, new: u64) -> u64 {
    match n {
        1 => match (*(addr as *const AtomicU8)).compare_exchange(expect as u8, new as u8, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(v) | Err(v) => v as u64,
        },
        2 => match (*(addr as *const AtomicU16)).compare_exchange(expect as u16, new as u16, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(v) | Err(v) => v as u64,
        },
        4 => match (*(addr as *const AtomicU32)).compare_exchange(expect as u32, new as u32, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(v) | Err(v) => v as u64,
        },
        _ => match (*(addr as *const AtomicU64)).compare_exchange(expect, new, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(v) | Err(v) => v,
        },
    }
}

/// 128-bit compare-and-swap (lock cmpxchg16b). Returns the old value.
pub unsafe fn cas128(addr: u64, expect: u128, new: u128) -> u128 {
    let (mut lo, mut hi) = (expect as u64, (expect >> 64) as u64);
    let (nlo, nhi) = (new as u64, (new >> 64) as u64);
    std::arch::asm!(
        "xchg rbx, {nlo}",
        "lock cmpxchg16b [{a}]",
        "xchg rbx, {nlo}",
        a = in(reg) addr,
        nlo = inout(reg) nlo => _,
        inout("rax") lo,
        inout("rdx") hi,
        in("rcx") nhi,
    );
    lo as u128 | (hi as u128) << 64
}

/// Atomic 128-bit read (cmpxchg16b with an equal compare value).
pub unsafe fn atomic_rd128(addr: u64) -> u128 {
    cas128(addr, 0, 0)
}

fn ldst_excl(cpu: &mut Cpu, i: u32) -> Flow {
    let size = bits(i, 31, 30);
    let o2 = bit(i, 23);
    let l = bit(i, 22) == 1;
    let o1 = bit(i, 21);
    let rs = bits(i, 20, 16);
    let o0 = bit(i, 15);
    let rt2 = bits(i, 14, 10);
    let rn = bits(i, 9, 5);
    let rt = bits(i, 4, 0);
    let addr = cpu.xs(rn);
    let n = 1u32 << size;
    unsafe {
        match (o2, o1) {
            (0, 0) => {
                // LDXR/LDAXR/STXR/STLXR
                if l {
                    let x = rd(addr, n);
                    cpu.excl_addr = addr;
                    cpu.excl_val = x;
                    cpu.excl_size = n as u64;
                    cpu.setr(rt, x);
                } else {
                    let ok = cpu.excl_addr == addr && cpu.excl_size == n as u64 && cas_sized(addr, n, cpu.excl_val, cpu.xr(rt)) == (cpu.excl_val & mask(8 * n));
                    cpu.excl_addr = u64::MAX;
                    cpu.setr(rs, (!ok) as u64);
                }
            }
            (0, 1) if size >= 2 => {
                // LDXP/LDAXP/STXP/STLXP
                let en = n / 1; // element bytes
                if l {
                    let (a, b) = if size == 3 {
                        let v = atomic_rd128(addr);
                        (v as u64, (v >> 64) as u64)
                    } else {
                        let v = (*(addr as *const AtomicU64)).load(Ordering::SeqCst);
                        (v & 0xffff_ffff, v >> 32)
                    };
                    cpu.excl_addr = addr;
                    cpu.excl_val = a;
                    cpu.excl_val2 = b;
                    cpu.excl_size = 2 * en as u64;
                    cpu.setr(rt, a);
                    cpu.setr(rt2, b);
                } else {
                    let ok = cpu.excl_addr == addr && cpu.excl_size == 2 * en as u64 && {
                        if size == 3 {
                            let exp = cpu.excl_val as u128 | (cpu.excl_val2 as u128) << 64;
                            let new = cpu.xr(rt) as u128 | (cpu.xr(rt2) as u128) << 64;
                            cas128(addr, exp, new) == exp
                        } else {
                            let exp = cpu.excl_val | cpu.excl_val2 << 32;
                            let new = (cpu.xr(rt) & 0xffff_ffff) | cpu.xr(rt2) << 32;
                            cas_sized(addr, 8, exp, new) == exp
                        }
                    };
                    cpu.excl_addr = u64::MAX;
                    cpu.setr(rs, (!ok) as u64);
                }
            }
            (0, 1) => {
                // CASP / CASPA / CASPL / CASPAL (size 0: 32-bit pairs, 1: 64-bit pairs)
                if rs & 1 != 0 || rt & 1 != 0 {
                    return Flow::Udf(i);
                }
                if size == 1 {
                    let exp = cpu.xr(rs) as u128 | (cpu.xr(rs + 1) as u128) << 64;
                    let new = cpu.xr(rt) as u128 | (cpu.xr(rt + 1) as u128) << 64;
                    let old = cas128(addr, exp, new);
                    cpu.setr(rs, old as u64);
                    cpu.setr(rs + 1, (old >> 64) as u64);
                } else {
                    let exp = (cpu.xr(rs) & 0xffff_ffff) | cpu.xr(rs + 1) << 32;
                    let new = (cpu.xr(rt) & 0xffff_ffff) | cpu.xr(rt + 1) << 32;
                    let old = cas_sized(addr, 8, exp, new);
                    cpu.setr(rs, old & 0xffff_ffff);
                    cpu.setr(rs + 1, old >> 32);
                }
            }
            (1, 0) => {
                // LDAR/LDLAR/STLR/STLLR
                if l {
                    let x = rd(addr, n);
                    fence(Ordering::Acquire);
                    cpu.setr(rt, x);
                } else {
                    let x = cpu.xr(rt);
                    match n {
                        1 => (*(addr as *const AtomicU8)).store(x as u8, Ordering::SeqCst),
                        2 => (*(addr as *const AtomicU16)).store(x as u16, Ordering::SeqCst),
                        4 => (*(addr as *const AtomicU32)).store(x as u32, Ordering::SeqCst),
                        _ => (*(addr as *const AtomicU64)).store(x, Ordering::SeqCst),
                    }
                }
            }
            _ => {
                // CAS / CASA / CASL / CASAL (+B/H)
                let _ = o0;
                let exp = cpu.xr(rs) & mask(8 * n);
                let old = cas_sized(addr, n, exp, cpu.xr(rt));
                cpu.setr(rs, old);
            }
        }
    }
    Flow::Next
}

fn atomic(cpu: &mut Cpu, i: u32) -> Flow {
    let size = bits(i, 31, 30);
    let rs = bits(i, 20, 16);
    let o3 = bit(i, 15);
    let opc = bits(i, 14, 12);
    let rn = bits(i, 9, 5);
    let rt = bits(i, 4, 0);
    let addr = cpu.xs(rn);
    let n = 1u32 << size;
    if o3 == 1 {
        if opc == 0b100 {
            // LDAPR
            let x = unsafe { rd(addr, n) };
            fence(Ordering::Acquire);
            cpu.setr(rt, x);
            return Flow::Next;
        }
        if opc != 0 {
            return Flow::Udf(i);
        }
        // SWP
        let s = cpu.xr(rs);
        let old = unsafe {
            match n {
                1 => (*(addr as *const AtomicU8)).swap(s as u8, Ordering::SeqCst) as u64,
                2 => (*(addr as *const AtomicU16)).swap(s as u16, Ordering::SeqCst) as u64,
                4 => (*(addr as *const AtomicU32)).swap(s as u32, Ordering::SeqCst) as u64,
                _ => (*(addr as *const AtomicU64)).swap(s, Ordering::SeqCst),
            }
        };
        cpu.setr(rt, old);
        return Flow::Next;
    }
    let s = cpu.xr(rs);
    macro_rules! rmw {
        ($at:ty, $t:ty, $st:ty) => {{
            let a = unsafe { &*(addr as *const $at) };
            let s = s as $t;
            (match opc {
                0 => a.fetch_add(s, Ordering::SeqCst),
                1 => a.fetch_and(!s, Ordering::SeqCst),
                2 => a.fetch_xor(s, Ordering::SeqCst),
                3 => a.fetch_or(s, Ordering::SeqCst),
                4 => a.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |o| Some(((o as $st).max(s as $st)) as $t)).unwrap(),
                5 => a.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |o| Some(((o as $st).min(s as $st)) as $t)).unwrap(),
                6 => a.fetch_max(s, Ordering::SeqCst),
                _ => a.fetch_min(s, Ordering::SeqCst),
            }) as u64
        }};
    }
    let old = match n {
        1 => rmw!(AtomicU8, u8, i8),
        2 => rmw!(AtomicU16, u16, i16),
        4 => rmw!(AtomicU32, u32, i32),
        _ => rmw!(AtomicU64, u64, i64),
    };
    cpu.setr(rt, old);
    Flow::Next
}

/// Run instructions from cpu.pc until a branch leaves [stop) or `max` instructions
/// (used by tests and by the runtime's slow path).
pub fn step(cpu: &mut Cpu) -> Flow {
    let insn = unsafe { (cpu.pc as *const u32).read_unaligned() };
    let f = exec(cpu, insn);
    match f {
        Flow::Next | Flow::IcInval(_) => cpu.pc += 4,
        Flow::Jump(t) => cpu.pc = t,
        _ => {}
    }
    f
}
