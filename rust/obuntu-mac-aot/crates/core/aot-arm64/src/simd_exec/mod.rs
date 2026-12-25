//! AArch64 floating point, Advanced SIMD and cryptographic instructions, run against the guest's
//! registers. Translated code calls [`obuntu_a64_simd_exec`] for each instruction it does not turn into machine
//! code itself. What is not here is an illegal instruction, as it is on a processor without it.

mod across;
mod crypto;
mod element;
pub(crate) mod fp;
mod memory;
mod misc;
mod scalar;
mod shift;
mod system;
#[cfg(test)]
mod tests;
mod three;

use crate::context::Arm64Context;
use std::sync::atomic::{AtomicUsize, Ordering};

pub(crate) const SATURATED: u64 = 1 << 27; // FPSR.QC

/// An instruction this processor does not have.
pub(crate) struct Illegal;
pub(crate) type Done = Result<(), Illegal>;

#[inline]
pub(crate) fn bits(w: u32, at: u32, len: u32) -> u32 {
    w >> at & ((1 << len) - 1)
}

#[inline]
pub(crate) fn bit(w: u32, at: u32) -> bool {
    w >> at & 1 != 0
}

#[inline]
pub(crate) fn mask(e: u32) -> u64 {
    u64::MAX >> (64 - e)
}

/// Lane `i` of `e` bits.
#[inline]
pub(crate) fn lane(v: u128, e: u32, i: u32) -> u64 {
    (v >> (e * i)) as u64 & mask(e)
}

#[inline]
pub(crate) fn sext(v: u64, e: u32) -> i64 {
    (v << (64 - e)) as i64 >> (64 - e)
}

#[inline]
pub(crate) fn slane(v: u128, e: u32, i: u32) -> i64 {
    sext(lane(v, e, i), e)
}

/// A lane as a number that has room for any sum, product or shift of two of them.
#[inline]
pub(crate) fn wide(v: u128, e: u32, i: u32, unsigned: bool) -> i128 {
    if unsigned { lane(v, e, i) as i128 } else { slane(v, e, i) as i128 }
}

/// Put `value` in lane `i` of a register whose lane is still zero.
#[inline]
pub(crate) fn put(v: &mut u128, e: u32, i: u32, value: u64) {
    *v |= ((value & mask(e)) as u128) << (e * i);
}

#[inline]
pub(crate) fn build(lanes: u32, e: u32, mut f: impl FnMut(u32) -> u64) -> u128 {
    let mut out = 0;
    for i in 0..lanes {
        put(&mut out, e, i, f(i));
    }
    out
}

impl Arm64Context {
    #[inline]
    pub(crate) fn q(&self, r: u32) -> u128 {
        let v = &self.v[r as usize & 31];
        (v[1] as u128) << 64 | v[0] as u128
    }

    #[inline]
    pub(crate) fn set_q(&mut self, r: u32, value: u128) {
        self.v[r as usize & 31] = [value as u64, (value >> 64) as u64];
    }

    /// Register `r`, or zero for 31.
    #[inline]
    pub(crate) fn gp(&self, r: u32) -> u64 {
        if r == 31 { 0 } else { self.x[r as usize] }
    }

    #[inline]
    pub(crate) fn set_gp(&mut self, r: u32, value: u64) {
        if r != 31 {
            self.x[r as usize] = value;
        }
    }

    /// The nearest number of `e` bits. Not fitting is remembered.
    #[inline]
    pub(crate) fn saturate(&mut self, value: i128, e: u32, unsigned: bool) -> u64 {
        let (low, high) = if unsigned { (0, mask(e) as i128) } else { (-(1i128 << (e - 1)), (1i128 << (e - 1)) - 1) };
        let kept = value.clamp(low, high);
        if kept != value {
            self.fpsr |= SATURATED;
        }
        kept as u64 & mask(e)
    }
}

/// Run one instruction.
pub(crate) fn execute(c: &mut Arm64Context, w: u32) -> Done {
    if w >> 26 & 1 == 0 && w >> 24 != 0xd5 && (w >> 21 & 0xff) != 0xd0 && w & 0x7fe0_e000 != 0x1ac0_4000 {
        return Err(Illegal); // neither floating point nor one of the few others here
    }
    if w >> 24 == 0xd5 || (w >> 21 & 0xff) == 0xd0 {
        return system::run(c, w);
    }
    if w & 0xbe00_0000 == 0x0c00_0000 {
        return memory::run(c, w);
    }
    if w & 0x7fe0_e000 == 0x1ac0_4000 {
        return system::crc32(c, w);
    }
    if w & 0x5e00_0000 == 0x1e00_0000 && w & 0x2000_0000 == 0 {
        return scalar::run(c, w);
    }
    if w & 0xff00_0000 == 0xce00_0000
        || w & 0xff3e_0c00 == 0x4e28_0800
        || w & 0xff20_8c00 == 0x5e00_0000
        || w & 0xff3e_0c00 == 0x5e28_0800
    {
        return crypto::run(c, w);
    }
    if w & 0x8e00_0000 != 0x0e00_0000 {
        return Err(Illegal);
    }
    // From here on: bit 28 for one lane only, bit 24 for a constant or a lane as operand.
    let one = bit(w, 28);
    if one && !bit(w, 30) {
        return Err(Illegal);
    }
    if bit(w, 24) {
        return if !bit(w, 10) {
            element::run(c, w, one)
        } else if bit(w, 23) {
            Err(Illegal)
        } else if bits(w, 19, 4) == 0 {
            if one { Err(Illegal) } else { misc::constant(c, w) }
        } else {
            shift::run(c, w, one)
        };
    }
    if bit(w, 21) {
        return match (bits(w, 10, 2), bits(w, 17, 4)) {
            (1 | 3, _) => three::same(c, w, one),
            (0, _) => three::different(c, w, one),
            (_, 0) => misc::two(c, w, one, false),
            (_, 8) if one => across::pair(c, w),
            (_, 8) => across::run(c, w),
            (_, 12) if bit(w, 22) => misc::two(c, w, one, true),
            _ => Err(Illegal),
        };
    }
    if bit(w, 15) && bit(w, 10) {
        return three::extra(c, w, one);
    }
    if bits(w, 21, 2) == 2 && bits(w, 14, 2) == 0 && bit(w, 10) {
        return three::half(c, w, one);
    }
    if bit(w, 15) {
        return Err(Illegal);
    }
    misc::arrange(c, w, one)
}

static CODE_CHANGED: AtomicUsize = AtomicUsize::new(0);

/// Sets what to tell when the program says that it changed code: where, and how many bytes.
pub fn set_code_changed(f: fn(usize, usize)) {
    CODE_CHANGED.store(f as usize, Ordering::Release);
}

/// What translated code calls.
pub extern "C" fn obuntu_a64_simd_exec(ctx: *mut Arm64Context, w: u32) {
    // SAFETY: translated code passes its own thread's registers.
    if execute(unsafe { &mut *ctx }, w).is_err() {
        eprintln!("[obuntu-mac-aot] illegal Apple-chip instruction {w:#010x}");
        // SAFETY: stops the program the way the real processor does.
        unsafe { std::arch::asm!("ud2", in("rdi") ctx, in("esi") w, options(nostack)) };
    }
}
