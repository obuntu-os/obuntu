//! Permanent memory for descriptors the runtime defines.
//!
//! Swift descriptors refer to each other, to names and to functions through 32-bit relative
//! pointers. Everything here lives in one static region of the executable, so those pointers
//! always reach.

use crate::rt::{fatal, wr32, wr64};
use std::sync::{Mutex, OnceLock};

const SIZE: usize = 8 << 20;
const EXEC_SIZE: usize = 512 << 10;

#[repr(C, align(4096))]
struct Arena([u8; SIZE]);
static mut ARENA: Arena = Arena([0; SIZE]);
static NEXT: Mutex<usize> = Mutex::new(0);

#[repr(C, align(4096))]
struct ExecArena([u8; EXEC_SIZE]);
static mut EXEC_ARENA: ExecArena = ExecArena([0; EXEC_SIZE]);
static EXEC_NEXT: Mutex<usize> = Mutex::new(0);
static EXEC_PROT: OnceLock<()> = OnceLock::new();

unsafe extern "C" {
    fn mprotect(addr: *mut std::ffi::c_void, len: usize, prot: i32) -> i32;
}

/// Zeroed, permanent, `align`-aligned bytes.
pub fn alloc(size: usize, align: usize) -> u64 {
    let mut n = NEXT.lock().unwrap();
    let start = n.next_multiple_of(align);
    if start + size > SIZE {
        fatal("the runtime's descriptor memory is exhausted");
    }
    *n = start + size;
    (&raw mut ARENA) as u64 + start as u64
}

/// Permanent, `align`-aligned executable bytes within ±2 GiB of [`ARENA`] so 32-bit relative
/// function pointers (such as `AccessFunctionPtr` on nominal descriptors) always reach.
pub fn alloc_exec(size: usize, align: usize) -> u64 {
    EXEC_PROT.get_or_init(|| {
        const PROT_RWX: i32 = 1 | 2 | 4;
        unsafe {
            mprotect((&raw mut EXEC_ARENA) as *mut std::ffi::c_void, EXEC_SIZE, PROT_RWX);
        }
    });
    let mut n = EXEC_NEXT.lock().unwrap();
    let start = n.next_multiple_of(align);
    if start + size > EXEC_SIZE {
        fatal("the runtime's executable descriptor memory is exhausted");
    }
    *n = start + size;
    (&raw mut EXEC_ARENA) as u64 + start as u64
}

/// A NUL-terminated copy of `s`.
pub fn cstr(s: &str) -> u64 {
    let p = alloc(s.len() + 1, 1);
    unsafe { std::ptr::copy_nonoverlapping(s.as_ptr(), p as *mut u8, s.len()) };
    p
}

/// Points the relative pointer at `field` to `target` (0 = null).
/// Uses unaligned writes because symbolic references inside mangled type names
/// (`\x01`/`\x02` followed by a 32-bit relative offset) are byte-aligned.
pub fn set_rel(field: u64, target: u64) {
    if target == 0 {
        unsafe { std::ptr::write_unaligned(field as *mut u32, 0) };
        return;
    }
    match i32::try_from(target as i64 - field as i64) {
        Ok(d) => unsafe { std::ptr::write_unaligned(field as *mut u32, d as u32) },
        Err(_) => fatal("relative pointer out of range"),
    }
}

/// Points the relative indirectable pointer at `field` to `target`, through a slot when the
/// target is out of reach.
pub fn set_rel_indirect(field: u64, target: u64) {
    if target == 0 {
        return wr32(field, 0);
    }
    match i32::try_from(target as i64 - field as i64) {
        Ok(d) if d & 1 == 0 => wr32(field, d as u32),
        _ => {
            let slot = alloc(8, 8);
            wr64(slot, target);
            wr32(field, (slot as i64 - field as i64) as i32 as u32 | 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alloc_exec_is_within_relative_pointer_range_of_arena() {
        let data = alloc(16, 8);
        let code = alloc_exec(32, 16);
        assert_eq!(code % 16, 0);
        let delta = code as i64 - data as i64;
        assert!(i32::try_from(delta).is_ok(), "exec arena must be within ±2 GiB of descriptor arena");
        set_rel(data, code);
        assert_eq!(crate::rt::rel(data), code);
    }
}
