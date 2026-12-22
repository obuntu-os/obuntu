//! macOS thread-specific data (TSD) with %gs, as Mac code expects.
//!
//! On macOS x86_64 the %gs segment of every thread points at that thread's TSD slot
//! array, and compiled code reads `gs:[key*8]` directly (Apple's
//! `_pthread_getspecific_direct`, used by Chromium's allocator, Swift, libdispatch).
//! Linux leaves %gs at 0 for user programs (glibc and Rust use %fs), so Obuntu gives
//! each thread that can run Mac code its own slot array and points %gs at it with
//! arch_prctl(ARCH_SET_GS). pthread_key_create/getspecific/setspecific use the same
//! array, so direct reads and API calls agree.

use std::cell::Cell;
use std::ffi::c_void;
use std::sync::Mutex;

pub const SLOTS: usize = 1024;
/// macOS reserves the low keys for the system; app keys start here.
const FIRST_KEY: usize = 256;
const SLOT_SELF: usize = 0; // _PTHREAD_TSD_SLOT_PTHREAD_SELF
const SLOT_ERRNO: usize = 1; // _PTHREAD_TSD_SLOT_ERRNO
const SLOT_MACH_THREAD_SELF: usize = 3;

extern "C" {
    fn syscall(n: i64, ...) -> i64;
    fn pthread_self() -> u64;
    fn gettid() -> i32;
    fn pthread_key_create(k: *mut u32, d: Option<extern "C" fn(*mut c_void)>) -> i32;
    fn pthread_setspecific(k: u32, v: *const c_void) -> i32;
    fn calloc(n: usize, s: usize) -> *mut c_void;
    fn free(p: *mut c_void);
}
const SYS_ARCH_PRCTL: i64 = 158;
const ARCH_SET_GS: i64 = 0x1001;

thread_local! {
    static BLOCK: Cell<*mut u64> = const { Cell::new(std::ptr::null_mut()) };
}

struct Keys {
    used: Vec<bool>,
    dtors: Vec<u64>,
}
static KEYS: Mutex<Option<Keys>> = Mutex::new(None);
static EXIT_KEY: std::sync::OnceLock<u32> = std::sync::OnceLock::new();

/// Runs macOS TSD destructors when a thread exits (glibc calls this per thread).
extern "C" fn thread_exit(block: *mut c_void) {
    let b = block as *mut u64;
    if b.is_null() {
        return;
    }
    for _round in 0..4 {
        let dtors: Vec<(usize, u64)> = {
            let g = KEYS.lock().unwrap();
            match g.as_ref() {
                Some(k) => (FIRST_KEY..SLOTS).filter(|&i| k.used[i] && k.dtors[i] != 0).map(|i| (i, k.dtors[i])).collect(),
                None => Vec::new(),
            }
        };
        let mut ran = false;
        for (i, d) in dtors {
            let v = unsafe { *b.add(i) };
            if v != 0 {
                unsafe { *b.add(i) = 0 };
                let f: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(d) };
                f(v as *mut c_void);
                ran = true;
            }
        }
        if !ran {
            break;
        }
    }
    // %gs must stay valid until the thread is gone, so the block is not freed while
    // the thread could still run Mac code; this point is the very end of the thread.
    unsafe {
        syscall(SYS_ARCH_PRCTL, ARCH_SET_GS, 0i64);
        free(block);
    }
}

/// Give the calling thread its macOS TSD block and point %gs at it (idempotent).
pub fn ensure() -> *mut u64 {
    BLOCK.with(|c| {
        let b = c.get();
        if !b.is_null() {
            return b;
        }
        let b = unsafe { calloc(SLOTS, 8) } as *mut u64;
        unsafe {
            *b.add(SLOT_SELF) = pthread_self();
            *b.add(SLOT_ERRNO) = super::abi::errno_slot() as u64;
            *b.add(SLOT_MACH_THREAD_SELF) = gettid() as u64;
            syscall(SYS_ARCH_PRCTL, ARCH_SET_GS, b as i64);
        }
        let k = *EXIT_KEY.get_or_init(|| {
            let mut k = 0u32;
            unsafe { pthread_key_create(&mut k, Some(thread_exit)) };
            k
        });
        unsafe { pthread_setspecific(k, b as *const c_void) };
        c.set(b);
        b
    })
}

pub extern "C" fn key_create(out: *mut u64, dtor: u64) -> i32 {
    let mut g = KEYS.lock().unwrap();
    let k = g.get_or_insert_with(|| Keys { used: vec![false; SLOTS], dtors: vec![0; SLOTS] });
    match (FIRST_KEY..SLOTS).find(|&i| !k.used[i]) {
        Some(i) => {
            k.used[i] = true;
            k.dtors[i] = dtor;
            if !out.is_null() {
                unsafe { *out = i as u64 };
            }
            0
        }
        None => super::abi::MAC_EAGAIN,
    }
}
pub extern "C" fn key_delete(key: u64) -> i32 {
    let mut g = KEYS.lock().unwrap();
    match g.as_mut() {
        Some(k) if (FIRST_KEY..SLOTS).contains(&(key as usize)) && k.used[key as usize] => {
            k.used[key as usize] = false;
            k.dtors[key as usize] = 0;
            0
        }
        _ => super::abi::MAC_EINVAL,
    }
}
pub extern "C" fn getspecific(key: u64) -> u64 {
    if key as usize >= SLOTS {
        return 0;
    }
    unsafe { *ensure().add(key as usize) }
}
pub extern "C" fn setspecific(key: u64, v: u64) -> i32 {
    if key as usize >= SLOTS || (key as usize) < FIRST_KEY && key as usize > SLOT_MACH_THREAD_SELF {
        // system keys other than the ones Obuntu fills are allowed, as on macOS
    }
    if key as usize >= SLOTS {
        return super::abi::MAC_EINVAL;
    }
    unsafe { *ensure().add(key as usize) = v };
    0
}

/// pthread_create for Mac code: the new thread gets its TSD block before the
/// Mac start routine runs.
struct Start {
    f: extern "C" fn(*mut c_void) -> *mut c_void,
    arg: *mut c_void,
}
extern "C" fn trampoline(p: *mut c_void) -> *mut c_void {
    let s = unsafe { Box::from_raw(p as *mut Start) };
    ensure();
    (s.f)(s.arg)
}
pub extern "C" fn pthread_create_mac(t: *mut u64, attr: *const c_void, f: extern "C" fn(*mut c_void) -> *mut c_void, arg: *mut c_void) -> i32 {
    extern "C" {
        fn pthread_create(t: *mut u64, attr: *const c_void, f: extern "C" fn(*mut c_void) -> *mut c_void, arg: *mut c_void) -> i32;
    }
    let p = Box::into_raw(Box::new(Start { f, arg })) as *mut c_void;
    let r = unsafe { pthread_create(t, attr, trampoline, p) };
    if r != 0 {
        unsafe { drop(Box::from_raw(p as *mut Start)) };
        return super::abi::linux_to_mac_errno(r);
    }
    0
}

pub fn resolve(name: &str) -> Option<u64> {
    let a = match name {
        "_pthread_key_create" => key_create as *const () as u64,
        "_pthread_key_delete" => key_delete as *const () as u64,
        "_pthread_getspecific" => getspecific as *const () as u64,
        "_pthread_setspecific" => setspecific as *const () as u64,
        "_pthread_create" => pthread_create_mac as *const () as u64,
        _ => return None,
    };
    Some(a)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gs_reads_match_getspecific() {
        let mut k = 0u64;
        assert_eq!(key_create(&mut k, 0), 0);
        assert!(k as usize >= FIRST_KEY);
        assert_eq!(setspecific(k, 0x1234_5678), 0);
        let direct: u64;
        unsafe { std::arch::asm!("mov {v}, gs:[{k}*8]", v = out(reg) direct, k = in(reg) k) };
        assert_eq!(direct, 0x1234_5678);
        assert_eq!(getspecific(k), 0x1234_5678);
        // a new Mac thread sees its own empty slot
        extern "C" fn body(a: *mut c_void) -> *mut c_void {
            let k = a as u64;
            let v: u64;
            unsafe { std::arch::asm!("mov {v}, gs:[{k}*8]", v = out(reg) v, k = in(reg) k) };
            v as *mut c_void
        }
        let mut t = 0u64;
        assert_eq!(pthread_create_mac(&mut t, std::ptr::null(), body, k as *mut c_void), 0);
        extern "C" { fn pthread_join(t: u64, r: *mut *mut c_void) -> i32; }
        let mut r: *mut c_void = std::ptr::null_mut();
        unsafe { pthread_join(t, &mut r) };
        assert_eq!(r as u64, 0);
        assert_eq!(key_delete(k), 0);
    }
}
