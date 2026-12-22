//! Guest arm64 CPU state. One per thread that runs translated code.
//!
//! The layout is fixed (`repr(C)`): translated x86-64 code addresses the fields
//! through r15 with the offsets below.

pub const OFF_X: i32 = 0; // x[0..31], x[31] = SP
pub const OFF_SP: i32 = 31 * 8;
pub const OFF_PC: i32 = 256;
pub const OFF_NZCV: i32 = 264;
pub const OFF_V: i32 = 272; // v[0..32] (16 bytes each)
pub const OFF_FPCR: i32 = 272 + 512;
pub const OFF_FPSR: i32 = OFF_FPCR + 8;
pub const OFF_TPIDR: i32 = OFF_FPSR + 8;
pub const OFF_TPIDRRO: i32 = OFF_TPIDR + 8;
pub const OFF_EXCL_ADDR: i32 = OFF_TPIDRRO + 8;
pub const OFF_EXCL_VAL: i32 = OFF_EXCL_ADDR + 8;
pub const OFF_EXCL_VAL2: i32 = OFF_EXCL_VAL + 8;
pub const OFF_EXCL_SIZE: i32 = OFF_EXCL_VAL2 + 8;
pub const OFF_EXIT: i32 = OFF_EXCL_SIZE + 8; // exit reason written by translated code
pub const OFF_EXIT_SLOT: i32 = OFF_EXIT + 8; // chaining slot to patch (unlinked exits)
pub const OFF_HOST_RSP: i32 = OFF_EXIT_SLOT + 8; // host stack pointer at jit entry
pub const OFF_IBL: i32 = OFF_HOST_RSP + 8; // indirect-branch lookup table base
pub const OFF_IBL_MASK: i32 = OFF_IBL + 8;
pub const OFF_HELPERS: i32 = OFF_IBL_MASK + 8; // pointer to the helper table
pub const OFF_INSNS: i32 = OFF_HELPERS + 8; // retired guest instruction counter (stats)
pub const OFF_SCRATCH: i32 = OFF_INSNS + 8; // 4 x u64 scratch for translated code

#[repr(C, align(16))]
#[derive(Clone)]
pub struct Cpu {
    pub x: [u64; 32],
    pub pc: u64,
    pub nzcv: u64,
    pub v: [[u64; 2]; 32],
    pub fpcr: u64,
    pub fpsr: u64,
    pub tpidr: u64,
    pub tpidrro: u64,
    pub excl_addr: u64,
    pub excl_val: u64,
    pub excl_val2: u64,
    pub excl_size: u64,
    pub exit: u64,
    pub exit_slot: u64,
    pub host_rsp: u64,
    pub ibl: u64,
    pub ibl_mask: u64,
    pub helpers: u64,
    pub insns: u64,
    pub scratch: [u64; 4],
}

impl Default for Cpu {
    fn default() -> Self {
        Cpu {
            x: [0; 32],
            pc: 0,
            nzcv: 0,
            v: [[0; 2]; 32],
            fpcr: 0,
            fpsr: 0,
            tpidr: 0,
            tpidrro: 0,
            excl_addr: u64::MAX,
            excl_val: 0,
            excl_val2: 0,
            excl_size: 0,
            exit: 0,
            exit_slot: 0,
            host_rsp: 0,
            ibl: 0,
            ibl_mask: 0,
            helpers: 0,
            insns: 0,
            scratch: [0; 4],
        }
    }
}

pub const N: u64 = 1 << 31;
pub const Z: u64 = 1 << 30;
pub const C: u64 = 1 << 29;
pub const V: u64 = 1 << 28;

impl Cpu {
    /// Register read where 31 means XZR.
    #[inline]
    pub fn xr(&self, r: u32) -> u64 {
        if r == 31 { 0 } else { self.x[r as usize] }
    }
    /// Register read where 31 means SP.
    #[inline]
    pub fn xs(&self, r: u32) -> u64 {
        self.x[r as usize]
    }
    /// Register write where 31 means XZR (discarded).
    #[inline]
    pub fn setr(&mut self, r: u32, v: u64) {
        if r != 31 {
            self.x[r as usize] = v;
        }
    }
    /// Register write where 31 means SP.
    #[inline]
    pub fn sets(&mut self, r: u32, v: u64) {
        self.x[r as usize] = v;
    }
    #[inline]
    pub fn flag(&self, f: u64) -> bool {
        self.nzcv & f != 0
    }
    /// ARM condition codes (ConditionHolds).
    pub fn cond(&self, c: u32) -> bool {
        cond_holds(self.nzcv, c)
    }
    pub fn q(&self, r: u32) -> u128 {
        let v = self.v[r as usize];
        v[0] as u128 | (v[1] as u128) << 64
    }
    pub fn setq(&mut self, r: u32, x: u128) {
        self.v[r as usize] = [x as u64, (x >> 64) as u64];
    }
    pub fn d(&self, r: u32) -> u64 {
        self.v[r as usize][0]
    }
    /// Scalar write: the rest of the vector register is cleared (A64 rule).
    pub fn setd(&mut self, r: u32, x: u64) {
        self.v[r as usize] = [x, 0];
    }
    pub fn s(&self, r: u32) -> u32 {
        self.v[r as usize][0] as u32
    }
    pub fn sets32(&mut self, r: u32, x: u32) {
        self.v[r as usize] = [x as u64, 0];
    }
    pub fn h(&self, r: u32) -> u16 {
        self.v[r as usize][0] as u16
    }
    pub fn seth(&mut self, r: u32, x: u16) {
        self.v[r as usize] = [x as u64, 0];
    }
}

pub fn cond_holds(nzcv: u64, c: u32) -> bool {
    let n = nzcv & N != 0;
    let z = nzcv & Z != 0;
    let cf = nzcv & C != 0;
    let v = nzcv & V != 0;
    let r = match c >> 1 {
        0 => z,
        1 => cf,
        2 => n,
        3 => v,
        4 => cf && !z,
        5 => n == v,
        6 => n == v && !z,
        _ => true,
    };
    if c & 1 == 1 && c != 15 { !r } else { r }
}

/// For each condition code: a 16-bit mask over the 16 NZCV values (index = nzcv >> 28)
/// telling whether the condition holds. Translated code tests a condition with one `bt`.
pub fn cond_mask(c: u32) -> u16 {
    let mut m = 0u16;
    for i in 0..16u64 {
        if cond_holds(i << 28, c) {
            m |= 1 << i;
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layout() {
        let c = Cpu::default();
        let b = &c as *const Cpu as usize;
        assert_eq!(&c.pc as *const _ as usize - b, OFF_PC as usize);
        assert_eq!(&c.v as *const _ as usize - b, OFF_V as usize);
        assert_eq!(&c.fpcr as *const _ as usize - b, OFF_FPCR as usize);
        assert_eq!(&c.scratch as *const _ as usize - b, OFF_SCRATCH as usize);
        assert_eq!(&c.helpers as *const _ as usize - b, OFF_HELPERS as usize);
    }
}
