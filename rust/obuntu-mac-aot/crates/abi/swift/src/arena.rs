//! Permanent memory for descriptors the runtime defines.
//!
//! Swift descriptors refer to each other, to names and to functions through 32-bit relative
//! pointers. Everything here lives in one static region of the executable, so those pointers
//! always reach.

use crate::rt::{fatal, wr32, wr64};
use std::sync::Mutex;

const SIZE: usize = 8 << 20;

#[repr(C, align(4096))]
struct Arena([u8; SIZE]);
static mut ARENA: Arena = Arena([0; SIZE]);
static NEXT: Mutex<usize> = Mutex::new(0);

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

/// A NUL-terminated copy of `s`.
pub fn cstr(s: &str) -> u64 {
    let p = alloc(s.len() + 1, 1);
    unsafe { std::ptr::copy_nonoverlapping(s.as_ptr(), p as *mut u8, s.len()) };
    p
}

/// Points the relative pointer at `field` to `target` (0 = null).
pub fn set_rel(field: u64, target: u64) {
    if target == 0 {
        return wr32(field, 0);
    }
    match i32::try_from(target as i64 - field as i64) {
        Ok(d) => wr32(field, d as u32),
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
