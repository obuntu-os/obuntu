//! Calls from media threads into the app: render procs, listeners and completion blocks.
//!
//! x86_64 app code is native and is called with the System V convention; Apple-chip code runs
//! through the translator, reached with `guest_call::call_c`. The two are told apart by the
//! page protection the loader gives each image's text: only native text is mapped executable.

use obuntu_abi_darwin::gs_tls::ensure_darwin_gs_tls;
use obuntu_abi_darwin::guest_call::call_c;
use obuntu_abi_objc::blocks::{block_copy, block_release};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{OnceLock, RwLock};

/// Prepares a runtime-created thread (PipeWire's loop, timers) for running app code: Mac
/// code expects its thread-specific data table to exist.
pub fn attach_thread() {
    ensure_darwin_gs_tls();
}

fn page_cache() -> &'static RwLock<HashMap<u64, bool>> {
    static CACHE: OnceLock<RwLock<HashMap<u64, bool>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn mapped_executable(addr: u64) -> Option<bool> {
    let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
    maps.lines().find_map(|line| {
        let (range, rest) = line.split_once(' ')?;
        let (lo, hi) = range.split_once('-')?;
        let lo = u64::from_str_radix(lo, 16).ok()?;
        let hi = u64::from_str_radix(hi, 16).ok()?;
        (addr >= lo && addr < hi).then(|| rest.as_bytes().get(2) == Some(&b'x'))
    })
}

/// Whether `func` is host-architecture code (compiled for x86_64, or part of the runtime).
pub fn is_native_code(func: u64) -> bool {
    let page = func >> 12;
    if let Some(&native) = page_cache().read().unwrap_or_else(|e| e.into_inner()).get(&page) {
        return native;
    }
    let Some(native) = mapped_executable(func) else { return true };
    page_cache().write().unwrap_or_else(|e| e.into_inner()).insert(page, native);
    native
}

/// Calls an app C function with up to eight integer/pointer arguments.
pub fn call(func: u64, args: &[u64]) -> u64 {
    debug_assert!(args.len() <= 8);
    if func == 0 {
        return 0;
    }
    if !is_native_code(func) {
        return call_c(func as usize, args);
    }
    let a = |i: usize| args.get(i).copied().unwrap_or(0);
    type Fn8 = extern "C" fn(u64, u64, u64, u64, u64, u64, u64, u64) -> u64;
    let f: Fn8 = unsafe { std::mem::transmute(func as usize) };
    f(a(0), a(1), a(2), a(3), a(4), a(5), a(6), a(7))
}

/// Calls an app C function whose integer arguments are followed by two structures over 16
/// bytes passed by value (a video callback's timestamp and duration).
pub fn call_with_structs<T: Copy>(func: u64, ints: &[u64], first: T, second: T) -> u64 {
    debug_assert!(ints.len() <= 6 && std::mem::size_of::<T>() > 16);
    if func == 0 {
        return 0;
    }
    if !is_native_code(func) {
        // AAPCS64 passes a pointer to the caller's copy.
        let mut args = ints.to_vec();
        args.extend([&first as *const T as u64, &second as *const T as u64]);
        return call_c(func as usize, &args);
    }
    // System V puts the structures on the stack; unused integer registers are ignored.
    let a = |i: usize| ints.get(i).copied().unwrap_or(0);
    type Fn6<T> = extern "C" fn(u64, u64, u64, u64, u64, u64, T, T) -> u64;
    let f: Fn6<T> = unsafe { std::mem::transmute(func as usize) };
    f(a(0), a(1), a(2), a(3), a(4), a(5), first, second)
}

/// The `invoke` entry point of a block literal, or 0.
pub fn block_entry(block: u64) -> u64 {
    if block < 0x1000 {
        return 0;
    }
    unsafe { ((block as *const u8).add(16) as *const u64).read_unaligned() }
}

/// Calls a block with up to seven integer/pointer arguments after the block itself.
pub fn call_block(block: u64, args: &[u64]) -> u64 {
    let entry = block_entry(block);
    if entry == 0 {
        return 0;
    }
    let mut all = Vec::with_capacity(args.len() + 1);
    all.push(block);
    all.extend_from_slice(args);
    call(entry, &all)
}

pub fn copy_block(block: u64) -> u64 {
    if block == 0 { 0 } else { block_copy(block as *const c_void) as u64 }
}

pub fn release_block(block: u64) {
    if block != 0 {
        block_release(block as *mut c_void);
    }
}

extern "C" fn run_boxed(ctx: *mut c_void) {
    attach_thread();
    let f = unsafe { Box::from_raw(ctx as *mut Box<dyn FnOnce() + Send>) };
    f();
}

/// Runs `f` asynchronously on a dispatch queue (0 = a global queue).
pub fn run_on(queue: u64, f: impl FnOnce() + Send + 'static) {
    use obuntu_abi_darwin::sync::{dispatch_async_f, dispatch_get_global_queue};
    let q = if queue == 0 { dispatch_get_global_queue(0, 0) } else { queue as *mut c_void };
    let boxed: Box<Box<dyn FnOnce() + Send>> = Box::new(Box::new(f));
    dispatch_async_f(q, Box::into_raw(boxed) as *mut c_void, run_boxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" fn sum8(a: u64, b: u64, c: u64, d: u64, e: u64, f: u64, g: u64, h: u64) -> u64 {
        a + 10 * b + 100 * c + 1000 * d + 10_000 * e + 100_000 * f + 1_000_000 * g + 10_000_000 * h
    }

    #[test]
    fn native_calls_pass_stack_arguments() {
        let f = sum8 as *const () as u64;
        assert!(is_native_code(f));
        assert_eq!(call(f, &[1, 2, 3, 4, 5, 6, 7, 8]), 87_654_321);
    }

    #[test]
    fn data_pages_are_not_native_code() {
        let data = Box::new([0u8; 64]);
        assert!(!is_native_code(data.as_ptr() as u64));
    }
}
