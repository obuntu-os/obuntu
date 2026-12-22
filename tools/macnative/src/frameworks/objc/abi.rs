//! Raw reads of Mach-O Objective-C metadata. Pointers are the slid addresses
//! the loader has already rebased and bound.

use std::ffi::c_void;
use std::sync::atomic::{fence, Ordering};

pub fn read_u64(a: u64) -> u64 {
    if a == 0 {
        return 0;
    }
    unsafe { (a as *const u64).read_unaligned() }
}
pub fn read_u32(a: u64) -> u32 {
    if a == 0 {
        return 0;
    }
    unsafe { (a as *const u32).read_unaligned() }
}
pub fn read_i32(a: u64) -> i32 {
    read_u32(a) as i32
}
pub fn write_u64(a: u64, v: u64) {
    if a == 0 {
        return;
    }
    ensure_rw(a);
    unsafe { (a as *mut u64).write_unaligned(v) }
}
pub fn write_u32(a: u64, v: u32) {
    if a == 0 {
        return;
    }
    ensure_rw(a);
    unsafe { (a as *mut u32).write_unaligned(v) }
}
pub fn write_i32(a: u64, v: i32) {
    write_u32(a, v as u32);
}

/// Make the pages containing `addr` writable. Class objects live in `__DATA`
/// (and sometimes `__DATA_CONST`, which the loader then marks read-only);
/// method caches are updated in place. Only pages of a mapped Mac image that are
/// currently read-only are changed, and execute permission is never added
/// (W^X): heap-allocated classes are already writable and are left alone.
pub fn ensure_rw(addr: u64) {
    if addr < 0x1000 {
        return;
    }
    let Some(prot) = crate::loader::segment_prot(addr) else { return };
    if prot & 2 != 0 {
        return;
    }
    let page = addr & !0xfff;
    unsafe {
        mprotect(page as *mut c_void, 0x2000, (prot | 2) & !4 | 1);
    }
}

extern "C" {
    fn mprotect(addr: *mut c_void, len: usize, prot: i32) -> i32;
    fn mmap(addr: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut c_void;
}

/// Anonymous read/write/execute memory for a synthesized method body in tests.
pub fn map_rwx(len: usize) -> u64 {
    unsafe { mmap(std::ptr::null_mut(), len.max(0x1000), 7, 0x02 | 0x20, -1, 0) as u64 }
}

pub fn cstr_in(p: u64, lo: u64, hi: u64) -> Option<String> {
    if p < lo || p >= hi {
        return None;
    }
    let mut s = String::new();
    let mut a = p;
    while a < hi && s.len() < 512 {
        let c = unsafe { (a as *const u8).read() };
        if c == 0 {
            return if s.is_empty() { None } else { Some(s) };
        }
        if !(c.is_ascii_graphic() || c == b' ') {
            return None;
        }
        s.push(c as char);
        a += 1;
    }
    None
}

pub fn cstr_unchecked(p: u64) -> String {
    if p == 0 {
        return String::new();
    }
    unsafe {
        let mut n = 0usize;
        while n < 1024 && (p as *const u8).add(n).read() != 0 {
            n += 1;
        }
        let bytes = std::slice::from_raw_parts(p as *const u8, n);
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// Publish an IMP into a cache bucket: implementation first, then the selector,
/// so a lock-free reader that sees the selector also sees the implementation.
pub fn publish_bucket(bucket: u64, sel: u64, imp: u64) {
    ensure_rw(bucket);
    unsafe {
        ((bucket + 8) as *mut u64).write_unaligned(imp);
        fence(Ordering::SeqCst);
        (bucket as *mut u64).write_unaligned(sel);
    }
}

pub fn leak_bytes(bytes: &[u8]) -> u64 {
    let mut v = bytes.to_vec();
    v.push(0);
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p as u64
}

pub fn fn_addr(f: *const ()) -> u64 {
    f as u64
}
