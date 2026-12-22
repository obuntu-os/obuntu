//! Metadata arena: runtime-built Swift records (context descriptors, metadata,
//! value witness tables, name strings) live in one static region inside the
//! obuntu-mac image, so the 32-bit relative pointers Swift records use can reach
//! both each other and Rust functions/statics (all within ±2 GiB of `.text`).

use std::sync::Mutex;

const SIZE: usize = 32 << 20;

#[repr(C, align(4096))]
struct Arena([u8; SIZE]);
static mut ARENA: Arena = Arena([0; SIZE]);
static NEXT: Mutex<usize> = Mutex::new(0);

/// Zeroed, permanent, `align`-aligned bytes in the arena.
pub fn alloc(size: usize, align: usize) -> u64 {
    let mut n = NEXT.lock().unwrap();
    let base = (&raw mut ARENA) as u64;
    let start = (*n + align - 1) & !(align - 1);
    if start + size > SIZE {
        super::abi::fatal("Swift metadata arena exhausted");
    }
    *n = start + size;
    base + start as u64
}

/// A NUL-terminated copy of `s` in the arena.
pub fn cstr(s: &str) -> u64 {
    let p = alloc(s.len() + 1, 1);
    unsafe { std::ptr::copy_nonoverlapping(s.as_ptr(), p as *mut u8, s.len()) };
    p
}

/// Bytes (not NUL-terminated unless included) in the arena.
pub fn bytes(b: &[u8]) -> u64 {
    let p = alloc(b.len().max(1), 1);
    unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), p as *mut u8, b.len()) };
    p
}

/// Write a relative direct pointer at `field` to `target` (0 = null).
pub fn set_rel(field: u64, target: u64) {
    let v = if target == 0 { 0 } else { (target as i64 - field as i64) as i64 };
    if v < i32::MIN as i64 || v > i32::MAX as i64 {
        super::abi::fatal("relative pointer out of range");
    }
    super::abi::wr32(field, v as i32 as u32);
}

/// Write a relative indirect pointer at `field` to a slot holding `target`
/// (used when the target may be outside the ±2 GiB window, e.g. heap metadata).
pub fn set_rel_indirect(field: u64, target: u64) {
    if target == 0 {
        super::abi::wr32(field, 0);
        return;
    }
    let d = target as i64 - field as i64;
    if d >= i32::MIN as i64 && d <= i32::MAX as i64 && d & 1 == 0 {
        super::abi::wr32(field, d as i32 as u32);
        return;
    }
    let slot = alloc(8, 8);
    super::abi::wr64(slot, target);
    let v = slot as i64 - field as i64;
    super::abi::wr32(field, (v as i32 | 1) as u32);
}

pub fn contains(p: u64) -> bool {
    let base = (&raw const ARENA) as u64;
    p >= base && p < base + SIZE as u64
}
