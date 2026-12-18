//! `os_unfair_lock` and the Darwin user-space locks (`__ulock_wait` / `__ulock_wake`),
//! both sitting on the Linux futex.

use super::abi::fp;
use std::sync::atomic::{AtomicU32, Ordering};

const SYS_FUTEX: i64 = 202;
const FUTEX_WAIT: i64 = 0;
const FUTEX_WAKE: i64 = 1;

unsafe fn futex(addr: *mut u32, op: i64, val: u32, timeout_ns: Option<u64>) -> i64 {
    let mut ts = [0u8; 16];
    let tsp: *const u8 = if let Some(ns) = timeout_ns {
        let sec = ns / 1_000_000_000;
        let nsec = ns % 1_000_000_000;
        ts[0..8].copy_from_slice(&(sec as i64).to_le_bytes());
        ts[8..16].copy_from_slice(&(nsec as i64).to_le_bytes());
        ts.as_ptr()
    } else {
        std::ptr::null()
    };
    let r: i64;
    std::arch::asm!(
        "syscall",
        in("rax") SYS_FUTEX,
        in("rdi") addr,
        in("rsi") op,
        in("rdx") val,
        in("r10") tsp,
        in("r8") 0,
        in("r9") 0,
        lateout("rax") r,
        lateout("rcx") _,
        lateout("r11") _,
        options(nostack)
    );
    r
}

fn lock_word(lock: *mut u32) -> &'static AtomicU32 {
    unsafe { &*(lock as *const AtomicU32) }
}

extern "C" fn unfair_lock(lock: *mut u32) {
    if lock.is_null() {
        return;
    }
    let w = lock_word(lock);
    let mut waited = false;
    loop {
        if w.compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed).is_ok() {
            return;
        }
        loop {
            let cur = w.load(Ordering::Relaxed);
            if cur == 0 {
                break;
            }
            if !waited && std::env::var_os("OBUNTU_MAC_LOCK_TRACE").is_some() {
                waited = true;
                eprintln!("[oslock] blocking on lock={lock:#p} val={cur:#x}");
            }
            unsafe { futex(lock, FUTEX_WAIT, cur, None) };
        }
    }
}

extern "C" fn unfair_trylock(lock: *mut u32) -> i32 {
    if lock.is_null() {
        return 0;
    }
    let w = lock_word(lock);
    if w.compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed).is_ok() { 1 } else { 0 }
}

extern "C" fn unfair_unlock(lock: *mut u32) {
    if lock.is_null() {
        return;
    }
    lock_word(lock).store(0, Ordering::Release);
    unsafe { futex(lock, FUTEX_WAKE, 1, None) };
}

extern "C" fn unfair_lock_opts(lock: *mut u32, _opts: u32) {
    unfair_lock(lock);
}

/// Darwin `__ulock_wait`: sleep while `*addr == value`.
extern "C" fn ulock_wait(op: u32, addr: *mut u32, value: u64, timeout_us: u32) -> i32 {
    if addr.is_null() {
        return -22;
    }
    let no_errno = (op & 0x0100_0000) != 0;
    let is64 = (op & 0xff) == 3 || (op & 0xff) == 5;
    if is64 {
        let cur = unsafe { (addr as *const std::sync::atomic::AtomicU64).as_ref().unwrap().load(Ordering::Acquire) };
        if cur != value {
            return 0;
        }
    } else if lock_word(addr).load(Ordering::Acquire) != value as u32 {
        return 0;
    }
    let to = if timeout_us == 0 { None } else { Some(timeout_us as u64 * 1000) };
    let r = unsafe { futex(addr, FUTEX_WAIT, value as u32, to) };
    if r == 0 || r == -11 /* EAGAIN */ {
        0
    } else {
        let mac_err = super::abi::linux_to_mac_errno((-r) as i32);
        if no_errno {
            -mac_err
        } else {
            unsafe extern "C" { fn __errno_location() -> *mut i32; }
            unsafe { *__errno_location() = mac_err };
            -1
        }
    }
}

extern "C" fn ulock_wake(op: u32, addr: *mut u32, _wake: u64) -> i32 {
    if addr.is_null() {
        return -22;
    }
    // ULF_WAKE_ALL = 0x0000_0100 wakes every waiter; otherwise wake one waiter.
    let n = if (op & 0x0100) != 0 { i32::MAX as u32 } else { 1 };
    unsafe { futex(addr, FUTEX_WAKE, n, None) };
    0
}

pub fn resolve(name: &str) -> Option<u64> {
    Some(match name {
        "_os_unfair_lock_lock" | "_OSSpinLockLock" => fp(unfair_lock as *const ()),
        "_os_unfair_lock_trylock" | "_OSSpinLockTry" => fp(unfair_trylock as *const ()),
        "_os_unfair_lock_unlock" | "_OSSpinLockUnlock" => fp(unfair_unlock as *const ()),
        "_os_unfair_lock_lock_with_options" => fp(unfair_lock_opts as *const ()),
        "___ulock_wait" => fp(ulock_wait as *const ()),
        "___ulock_wake" => fp(ulock_wake as *const ()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn unfair_lock_excludes() {
        let cell = Arc::new(AtomicU32::new(0));
        let lock = Arc::new(AtomicU32::new(0));
        let mut hs = Vec::new();
        for _ in 0..4 {
            let cell = cell.clone();
            let lock = lock.clone();
            hs.push(thread::spawn(move || {
                for _ in 0..200 {
                    unfair_lock(lock.as_ptr());
                    let v = cell.load(Ordering::Relaxed);
                    cell.store(v + 1, Ordering::Relaxed);
                    unfair_unlock(lock.as_ptr());
                }
            }));
        }
        for h in hs {
            h.join().unwrap();
        }
        assert_eq!(cell.load(Ordering::Relaxed), 800);
        assert_eq!(unfair_trylock(lock.as_ptr()), 1);
        assert_eq!(unfair_trylock(lock.as_ptr()), 0);
        unfair_unlock(lock.as_ptr());
        let _ = Duration::from_millis(1);
    }
}
