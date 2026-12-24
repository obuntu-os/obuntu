//! The system registers and cache operations a program may use, the flag instructions, and CRC-32.

use super::{bit, bits, Done, Illegal, SATURATED};
use crate::context::Arm64Context;

/// Apple's processors clear and flush this many bytes at a time.
const LINE: u64 = 64;
/// Ticks per second of the counter.
/// As with `mach_absolute_time`, which programs may mix it with.
const COUNTER_HZ: u64 = 1_000_000_000;

const FLOAT_CONTROL: u32 = 0x5a20;
const FLOAT_STATUS: u32 = 0x5a21;

fn counter() -> u64 {
    #[repr(C)]
    struct Time {
        seconds: i64,
        nanos: i64,
    }
    extern "C" {
        fn clock_gettime(clock: i32, out: *mut Time) -> i32;
    }
    const MONOTONIC: i32 = 1;
    let mut t = Time { seconds: 0, nanos: 0 };
    // SAFETY: fills in `t`.
    unsafe { clock_gettime(MONOTONIC, &mut t) };
    t.seconds as u64 * COUNTER_HZ + t.nanos as u64
}

/// Give this processor the rounding and the treatment of tiny numbers the program asked for.
fn use_control(fpcr: u64) {
    let mut mxcsr = 0u32;
    // SAFETY: stores and loads the control register of the vector unit.
    unsafe {
        std::arch::asm!("stmxcsr [{}]", in(reg) &mut mxcsr, options(nostack));
        // Up and down are the other way around here.
        let round = [0, 2, 1, 3][(fpcr >> 22 & 3) as usize];
        let flush = if fpcr >> 24 & 1 != 0 { 1 << 15 | 1 << 6 } else { 0 };
        mxcsr = mxcsr & !(3 << 13 | 1 << 15 | 1 << 6) | round << 13 | flush;
        std::arch::asm!("ldmxcsr [{}]", in(reg) &mxcsr, options(nostack));
    }
}

pub(super) fn run(c: &mut Arm64Context, w: u32) -> Done {
    let rt = bits(w, 0, 5);
    if w >> 24 != 0xd5 {
        return flags(c, w);
    }
    let register = bits(w, 5, 15);
    match w >> 20 {
        0xd53 => {
            let value = match register {
                FLOAT_CONTROL => c.fpcr,
                FLOAT_STATUS => c.fpsr,
                0x5f00 => COUNTER_HZ,
                0x5f01 | 0x5f02 | 0x5f05 | 0x5f06 => counter(),
                0x5801 => 0x8444_c004, // lines of 64 bytes
                0x5807 => LINE.trailing_zeros() as u64 - 2,
                0x5a15 => 0, // timing that depends on data
                _ => return Err(Illegal),
            };
            c.set_gp(rt, value);
        }
        0xd51 => {
            let value = c.gp(rt);
            match register {
                FLOAT_CONTROL => {
                    c.fpcr = value;
                    use_control(value);
                }
                FLOAT_STATUS => c.fpsr = value & (SATURATED | 0x9f),
                0x5a15 => {}
                _ => return Err(Illegal),
            }
        }
        0xd50 => match w & 0xf_ffe0 {
            // Clear a line. The others keep caches in step, which this processor does by itself.
            0xb_7420 => {
                let at = c.gp(rt) & !(LINE - 1);
                // SAFETY: the guest's own memory; a bad address faults as it would for the guest.
                unsafe { std::ptr::write_bytes(at as *mut u8, 0, LINE as usize) };
            }
            // Code was changed.
            0xb_7520 => {
                let f = super::CODE_CHANGED.load(std::sync::atomic::Ordering::Acquire);
                if f != 0 {
                    // SAFETY: only ever set to such a function.
                    let f: fn(usize, usize) = unsafe { std::mem::transmute(f) };
                    f((c.gp(rt) & !(LINE - 1)) as usize, LINE as usize);
                }
            }
            0xb_7a20 | 0xb_7b20 | 0xb_7c20 | 0xb_7d20 | 0xb_7e20 => {}
            0x0_4000 => c.nzcv ^= 1 << 29,
            0x0_4020 => {
                let (z, k) = (c.nzcv >> 30 & 1, c.nzcv >> 29 & 1);
                c.nzcv = (!k & !z & 1) << 31 | (z & k) << 30 | (k | z) << 29 | (!k & z & 1) << 28;
            }
            0x0_4040 => {
                let (z, k, v) = (c.nzcv >> 30 & 1, c.nzcv >> 29 & 1, c.nzcv >> 28 & 1);
                c.nzcv = (z | v) << 30 | (k & !v & 1) << 29;
            }
            // Timing that depends on data, and speculative stores: nothing a result depends on.
            _ if w & 0xf_f0ff == 0x3_405f || w & 0xf_f0ff == 0x3_403f => {}
            _ => return Err(Illegal),
        },
        _ => return Err(Illegal),
    }
    Ok(())
}

/// `rmif`, `setf8` and `setf16`.
fn flags(c: &mut Arm64Context, w: u32) -> Done {
    let n = c.gp(bits(w, 5, 5));
    if w & 0xffe0_7c10 == 0xba00_0400 {
        let turned = n.rotate_right(bits(w, 15, 6));
        let which = (w as u64 & 15) << 28;
        c.nzcv = c.nzcv & !which | turned << 28 & which;
    } else if w & 0xffff_bc1f == 0x3a00_080d {
        let e = if bit(w, 14) { 16 } else { 8 };
        let top = n >> (e - 1) & 1;
        let zero = n & super::mask(e) == 0;
        c.nzcv = c.nzcv & 1 << 29 | top << 31 | (zero as u64) << 30 | (top ^ n >> e & 1) << 28;
    } else {
        return Err(Illegal);
    }
    Ok(())
}

pub(super) fn crc32(c: &mut Arm64Context, w: u32) -> Done {
    let size = bits(w, 10, 2);
    if (size == 3) != bit(w, 31) {
        return Err(Illegal);
    }
    let polynomial: u32 = if bit(w, 12) { 0x82f6_3b78 } else { 0xedb8_8320 };
    let mut crc = c.gp(bits(w, 5, 5)) as u32;
    for byte in &c.gp(bits(w, 16, 5)).to_le_bytes()[..1 << size] {
        crc ^= *byte as u32;
        for _ in 0..8 {
            crc = crc >> 1 ^ if crc & 1 != 0 { polynomial } else { 0 };
        }
    }
    c.set_gp(bits(w, 0, 5), crc as u64);
    Ok(())
}
