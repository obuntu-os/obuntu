//! Loads and stores of one to four registers whose lanes sit interleaved in memory.

use super::{bit, bits, Done, Illegal};
use crate::context::Arm64Context;

pub(super) fn run(c: &mut Arm64Context, w: u32) -> Done {
    let (q, load, after) = (bit(w, 30), bit(w, 22), bit(w, 23));
    let (rt, rn, rm) = (bits(w, 0, 5), bits(w, 5, 5), bits(w, 16, 5));
    if bit(w, 31) || !after && rm != 0 {
        return Err(Illegal);
    }
    let base = c.x[rn as usize];
    let at = |offset: u32| base.wrapping_add(offset as u64) as *mut u8;
    let used;
    if !bit(w, 24) {
        if bit(w, 21) {
            return Err(Illegal);
        }
        let (op, size) = (bits(w, 12, 4), bits(w, 10, 2));
        // How many registers, and how many of them share each step through memory.
        let (registers, woven) = match op {
            0 => (4, 4),
            2 => (4, 1),
            4 => (3, 3),
            6 => (3, 1),
            7 => (1, 1),
            8 => (2, 2),
            10 => (2, 1),
            _ => return Err(Illegal),
        };
        if woven > 1 && size == 3 && !q {
            return Err(Illegal);
        }
        let (bytes, elem) = (8u32 << q as u32, 1u32 << size);
        used = registers * bytes;
        for r in 0..registers {
            let mut v = c.q(rt + r).to_le_bytes();
            if woven == 1 {
                // SAFETY: the guest's own memory; a bad address faults as it would for the guest.
                unsafe { copy(at(r * bytes), v.as_mut_ptr(), bytes, load) };
            } else {
                for i in 0..bytes / elem {
                    // SAFETY: as above, and the lane is inside the register.
                    unsafe { copy(at((i * woven + r) * elem), v.as_mut_ptr().add((i * elem) as usize), elem, load) };
                }
            }
            if load {
                let v = u128::from_le_bytes(v);
                c.set_q(rt + r, if q { v } else { v as u64 as u128 });
            }
        }
    } else {
        let (op, size, s) = (bits(w, 13, 3), bits(w, 10, 2), bits(w, 12, 1));
        let registers = (op & 1) * 2 + bits(w, 21, 1) + 1;
        let (elem, index) = match op >> 1 {
            0 => (1u32, (q as u32) << 3 | s << 2 | size),
            1 if size & 1 == 0 => (2, (q as u32) << 2 | s << 1 | size >> 1),
            2 if size == 0 => (4, (q as u32) << 1 | s),
            2 if size == 1 && s == 0 => (8, q as u32),
            3 if load && s == 0 => (1 << size, u32::MAX),
            _ => return Err(Illegal),
        };
        used = registers * elem;
        for r in 0..registers {
            let mut v = c.q(rt + r).to_le_bytes();
            if index == u32::MAX {
                let mut one = [0u8; 8];
                // SAFETY: as above.
                unsafe { copy(at(r * elem), one.as_mut_ptr(), elem, true) };
                for (i, b) in v.iter_mut().enumerate() {
                    *b = if i < 8 << q as usize { one[i % elem as usize] } else { 0 };
                }
            } else {
                // SAFETY: as above, and the lane is inside the register.
                unsafe { copy(at(r * elem), v.as_mut_ptr().add((index * elem) as usize), elem, load) };
            }
            if load {
                c.set_q(rt + r, u128::from_le_bytes(v));
            }
        }
    }
    if after {
        let by = if rm == 31 { used as u64 } else { c.x[rm as usize] };
        c.x[rn as usize] = base.wrapping_add(by);
    }
    Ok(())
}

/// # Safety
/// `len` bytes at both places, which must not overlap.
unsafe fn copy(memory: *mut u8, register: *mut u8, len: u32, load: bool) {
    let (from, to) = if load { (memory as *const u8, register) } else { (register as *const u8, memory) };
    unsafe { std::ptr::copy_nonoverlapping(from, to, len as usize) };
}
