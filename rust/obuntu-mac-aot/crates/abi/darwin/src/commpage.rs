//! The page a Mac's kernel maps into every program, at an address programs have built in, with
//! what they need to know of the processor.

use std::ffi::{c_int, c_void};

const INTEL_AT: usize = 0x7fff_ffe0_0000;
const ARM_AT: usize = 0xf_ffff_c000;
const PAGE: usize = 4096;
const VERSION: u16 = 14;

/// Puts the page in place. Without it a program that looks there ends with a fault.
pub fn map(arm64: bool) {
    extern "C" {
        fn mmap(at: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, off: i64) -> *mut c_void;
        fn mprotect(at: *mut c_void, len: usize, prot: c_int) -> c_int;
        fn sysconf(name: c_int) -> i64;
    }
    const READ: c_int = 1;
    const WRITE: c_int = 2;
    const PRIVATE_NEW_AT: c_int = 0x02 | 0x20 | 0x10_0000;
    let at = if arm64 { ARM_AT } else { INTEL_AT };
    // SAFETY: only takes the page if nothing is there yet.
    let page = unsafe { mmap(at as *mut c_void, PAGE, READ | WRITE, PRIVATE_NEW_AT, -1, 0) };
    if page as usize != at {
        eprintln!("[obuntu-mac-aot] could not place the page with the processor's details at {at:#x}");
        return;
    }
    // SAFETY: asks for numbers.
    let (set_up, online, pages) = unsafe { (sysconf(83), sysconf(84), sysconf(85)) };
    let count = |n: i64| n.clamp(1, 255) as u8;
    let mut p = [0u8; 256];
    let mut put = |at: usize, bytes: &[u8]| p[at..at + bytes.len()].copy_from_slice(bytes);
    let can = if arm64 { 0 } else { intel() } | (count(set_up) as u64) << 16;
    put(0, b"commpage 64-bit\0");
    put(0x10, &can.to_le_bytes());
    put(0x1e, &VERSION.to_le_bytes());
    put(0x20, &(can as u32).to_le_bytes());
    if arm64 {
        const PAGE_SHIFT: u8 = 14;
        put(0x22, &[count(set_up)]);
        put(0x24, &[PAGE_SHIFT, PAGE_SHIFT]);
        put(0x26, &128u16.to_le_bytes());
    } else {
        put(0x24, &[count(set_up)]);
        put(0x26, &64u16.to_le_bytes());
    }
    let physical = physical_cores().unwrap_or(set_up as usize).min(255) as u8;
    put(0x34, &[count(online), physical, count(set_up)]);
    put(0x38, &(pages as u64 * 4096).to_le_bytes());
    if !arm64 {
        const SKYLAKE: u32 = 0x37fc_219f;
        put(0x40, &SKYLAKE.to_le_bytes());
    }
    // SAFETY: the page just made.
    unsafe {
        std::ptr::copy_nonoverlapping(p.as_ptr(), page.cast(), p.len());
        mprotect(page, PAGE, READ);
    }
}

fn physical_cores() -> Option<usize> {
    let all: std::collections::HashSet<String> = (0..4096)
        .map_while(|i| std::fs::read_to_string(format!("/sys/devices/system/cpu/cpu{i}/topology/core_cpus_list")).ok())
        .collect();
    (!all.is_empty()).then_some(all.len())
}

/// What the processor can do, a bit for each.
#[cfg(target_arch = "x86_64")]
fn intel() -> u64 {
    macro_rules! have {
        ($($feature:tt $bit:expr),* $(,)?) => { 0 $(| (std::arch::is_x86_feature_detected!($feature) as u64) << $bit)* };
    }
    const LINES_OF_64: u64 = 1 << 5;
    const THREAD_STORAGE: u64 = 1 << 7;
    const LONG_MODE: u64 = 1 << 9;
    LINES_OF_64
        | THREAD_STORAGE
        | LONG_MODE
        | have!("mmx" 0, "sse" 1, "sse2" 2, "sse3" 3, "ssse3" 8, "sse4.1" 10, "sse4.2" 11, "aes" 12, "avx" 24, "rdrand" 25, "f16c" 26, "fma" 28, "avx2" 29, "bmi1" 30, "bmi2" 31, "adx" 34, "rdseed" 35)
}
#[cfg(not(target_arch = "x86_64"))]
fn intel() -> u64 {
    0
}
