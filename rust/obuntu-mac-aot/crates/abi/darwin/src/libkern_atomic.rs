//! `<libkern/OSAtomic.h>`: the `OSAtomic*` family, `OSSpinLock` and `OSAtomicEnqueue` /
//! `OSAtomicDequeue`, implemented with host atomics. All operations are sequentially
//! consistent, which satisfies both the plain and the `Barrier` variants.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicI32, AtomicI64, AtomicPtr, AtomicU32, AtomicU8, Ordering::SeqCst};
use std::sync::Mutex;

unsafe fn a32<'a>(p: *mut i32) -> &'a AtomicI32 {
    unsafe { AtomicI32::from_ptr(p) }
}
unsafe fn a64<'a>(p: *mut i64) -> &'a AtomicI64 {
    unsafe { AtomicI64::from_ptr(p) }
}
unsafe fn au32<'a>(p: *mut u32) -> &'a AtomicU32 {
    unsafe { AtomicU32::from_ptr(p) }
}

pub extern "C" fn os_atomic_add32(amount: i32, v: *mut i32) -> i32 {
    unsafe { a32(v) }.fetch_add(amount, SeqCst).wrapping_add(amount)
}
pub extern "C" fn os_atomic_add64(amount: i64, v: *mut i64) -> i64 {
    unsafe { a64(v) }.fetch_add(amount, SeqCst).wrapping_add(amount)
}
pub extern "C" fn os_atomic_increment32(v: *mut i32) -> i32 {
    os_atomic_add32(1, v)
}
pub extern "C" fn os_atomic_decrement32(v: *mut i32) -> i32 {
    os_atomic_add32(-1, v)
}
pub extern "C" fn os_atomic_increment64(v: *mut i64) -> i64 {
    os_atomic_add64(1, v)
}
pub extern "C" fn os_atomic_decrement64(v: *mut i64) -> i64 {
    os_atomic_add64(-1, v)
}

macro_rules! bitop32 {
    ($new:ident, $orig:ident, $op:ident, $combine:expr) => {
        /// Returns the new value.
        pub extern "C" fn $new(mask: u32, v: *mut u32) -> i32 {
            let old = unsafe { au32(v) }.$op(mask, SeqCst);
            $combine(old, mask) as i32
        }
        /// Returns the original value.
        pub extern "C" fn $orig(mask: u32, v: *mut u32) -> i32 {
            unsafe { au32(v) }.$op(mask, SeqCst) as i32
        }
    };
}
bitop32!(os_atomic_or32, os_atomic_or32_orig, fetch_or, |a: u32, m: u32| a | m);
bitop32!(os_atomic_and32, os_atomic_and32_orig, fetch_and, |a: u32, m: u32| a & m);
bitop32!(os_atomic_xor32, os_atomic_xor32_orig, fetch_xor, |a: u32, m: u32| a ^ m);

pub extern "C" fn os_atomic_cas32(old: i32, new: i32, v: *mut i32) -> bool {
    unsafe { a32(v) }.compare_exchange(old, new, SeqCst, SeqCst).is_ok()
}
pub extern "C" fn os_atomic_cas64(old: i64, new: i64, v: *mut i64) -> bool {
    unsafe { a64(v) }.compare_exchange(old, new, SeqCst, SeqCst).is_ok()
}
pub extern "C" fn os_atomic_cas_ptr(old: *mut c_void, new: *mut c_void, v: *mut *mut c_void) -> bool {
    unsafe { AtomicPtr::from_ptr(v) }.compare_exchange(old, new, SeqCst, SeqCst).is_ok()
}

/// Bit `n` is `0x80 >> (n & 7)` of byte `addr + (n >> 3)` (Apple's MSB-first numbering).
fn bit_op(n: u32, addr: *mut c_void, set: bool) -> bool {
    let byte = unsafe { AtomicU8::from_ptr((addr as *mut u8).add((n >> 3) as usize)) };
    let mask = 0x80u8 >> (n & 7);
    let old = if set { byte.fetch_or(mask, SeqCst) } else { byte.fetch_and(!mask, SeqCst) };
    old & mask != 0
}
pub extern "C" fn os_atomic_test_and_set(n: u32, addr: *mut c_void) -> bool {
    bit_op(n, addr, true)
}
pub extern "C" fn os_atomic_test_and_clear(n: u32, addr: *mut c_void) -> bool {
    bit_op(n, addr, false)
}

pub extern "C" fn os_memory_barrier() {
    std::sync::atomic::fence(SeqCst);
}

// --- OSSpinLock (int32: 0 = unlocked) ---

pub extern "C" fn os_spin_lock_try(lock: *mut i32) -> bool {
    os_atomic_cas32(0, 1, lock)
}
pub extern "C" fn os_spin_lock_lock(lock: *mut i32) {
    let mut spins = 0u32;
    while !os_spin_lock_try(lock) {
        spins += 1;
        if spins < 64 {
            std::hint::spin_loop();
        } else {
            std::thread::yield_now();
        }
    }
}
pub extern "C" fn os_spin_lock_unlock(lock: *mut i32) {
    unsafe { a32(lock) }.store(0, SeqCst);
}

// --- OSQueueHead { void *opaque1; long opaque2; }: LIFO linked through `offset` ---

/// Per-queue locks keyed by head address; the head's first word holds the top element.
fn queue_lock(head: usize) -> std::sync::MutexGuard<'static, ()> {
    static LOCKS: std::sync::OnceLock<Mutex<HashMap<usize, &'static Mutex<()>>>> = std::sync::OnceLock::new();
    let m: &'static Mutex<()> = *LOCKS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap()
        .entry(head)
        .or_insert_with(|| Box::leak(Box::new(Mutex::new(()))));
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub extern "C" fn os_atomic_enqueue(head: *mut *mut c_void, elem: *mut c_void, offset: usize) {
    if head.is_null() || elem.is_null() {
        return;
    }
    let _g = queue_lock(head as usize);
    unsafe {
        *((elem as *mut u8).add(offset) as *mut *mut c_void) = *head;
        *head = elem;
    }
}

pub extern "C" fn os_atomic_dequeue(head: *mut *mut c_void, offset: usize) -> *mut c_void {
    if head.is_null() {
        return std::ptr::null_mut();
    }
    let _g = queue_lock(head as usize);
    unsafe {
        let top = *head;
        if !top.is_null() {
            *head = *((top as *mut u8).add(offset) as *const *mut c_void);
        }
        top
    }
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let table: &[(&[&'static str], usize)] = &[
        (&["_OSAtomicAdd32", "_OSAtomicAdd32Barrier"], os_atomic_add32 as *const () as usize),
        (&["_OSAtomicAdd64", "_OSAtomicAdd64Barrier"], os_atomic_add64 as *const () as usize),
        (&["_OSAtomicIncrement32", "_OSAtomicIncrement32Barrier"], os_atomic_increment32 as *const () as usize),
        (&["_OSAtomicDecrement32", "_OSAtomicDecrement32Barrier"], os_atomic_decrement32 as *const () as usize),
        (&["_OSAtomicIncrement64", "_OSAtomicIncrement64Barrier"], os_atomic_increment64 as *const () as usize),
        (&["_OSAtomicDecrement64", "_OSAtomicDecrement64Barrier"], os_atomic_decrement64 as *const () as usize),
        (&["_OSAtomicOr32", "_OSAtomicOr32Barrier"], os_atomic_or32 as *const () as usize),
        (&["_OSAtomicOr32Orig", "_OSAtomicOr32OrigBarrier"], os_atomic_or32_orig as *const () as usize),
        (&["_OSAtomicAnd32", "_OSAtomicAnd32Barrier"], os_atomic_and32 as *const () as usize),
        (&["_OSAtomicAnd32Orig", "_OSAtomicAnd32OrigBarrier"], os_atomic_and32_orig as *const () as usize),
        (&["_OSAtomicXor32", "_OSAtomicXor32Barrier"], os_atomic_xor32 as *const () as usize),
        (&["_OSAtomicXor32Orig", "_OSAtomicXor32OrigBarrier"], os_atomic_xor32_orig as *const () as usize),
        (&["_OSAtomicCompareAndSwap32", "_OSAtomicCompareAndSwap32Barrier",
           "_OSAtomicCompareAndSwapInt", "_OSAtomicCompareAndSwapIntBarrier"], os_atomic_cas32 as *const () as usize),
        (&["_OSAtomicCompareAndSwap64", "_OSAtomicCompareAndSwap64Barrier",
           "_OSAtomicCompareAndSwapLong", "_OSAtomicCompareAndSwapLongBarrier"], os_atomic_cas64 as *const () as usize),
        (&["_OSAtomicCompareAndSwapPtr", "_OSAtomicCompareAndSwapPtrBarrier"], os_atomic_cas_ptr as *const () as usize),
        (&["_OSAtomicTestAndSet", "_OSAtomicTestAndSetBarrier"], os_atomic_test_and_set as *const () as usize),
        (&["_OSAtomicTestAndClear", "_OSAtomicTestAndClearBarrier"], os_atomic_test_and_clear as *const () as usize),
        (&["_OSMemoryBarrier"], os_memory_barrier as *const () as usize),
        (&["_OSSpinLockTry"], os_spin_lock_try as *const () as usize),
        (&["_OSSpinLockLock"], os_spin_lock_lock as *const () as usize),
        (&["_OSSpinLockUnlock"], os_spin_lock_unlock as *const () as usize),
        (&["_OSAtomicEnqueue"], os_atomic_enqueue as *const () as usize),
        (&["_OSAtomicDequeue"], os_atomic_dequeue as *const () as usize),
    ];
    for (names, addr) in table {
        for n in *names {
            syms.insert(n, *addr);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic_bitwise_and_cas_return_apple_values() {
        let mut v = 5i32;
        assert_eq!(os_atomic_add32(3, &mut v), 8);
        assert_eq!(os_atomic_decrement32(&mut v), 7);
        let mut u = 0b1010u32;
        assert_eq!(os_atomic_or32_orig(0b0101, &mut u), 0b1010);
        assert_eq!(os_atomic_and32(0b0011, &mut u), 0b0011);
        assert_eq!(os_atomic_xor32(0b0001, &mut u), 0b0010);
        assert!(os_atomic_cas32(7, 9, &mut v) && v == 9);
        assert!(!os_atomic_cas32(7, 1, &mut v));
        let mut w = i64::MAX;
        assert_eq!(os_atomic_increment64(&mut w), i64::MIN);
    }

    #[test]
    fn test_and_set_uses_msb_first_bit_numbering() {
        let mut bytes = [0u8; 2];
        assert!(!os_atomic_test_and_set(0, bytes.as_mut_ptr().cast()));
        assert_eq!(bytes[0], 0x80);
        assert!(!os_atomic_test_and_set(9, bytes.as_mut_ptr().cast()));
        assert_eq!(bytes[1], 0x40);
        assert!(os_atomic_test_and_clear(0, bytes.as_mut_ptr().cast()));
        assert_eq!(bytes[0], 0);
    }

    #[test]
    fn queue_is_lifo_and_spinlock_excludes() {
        #[repr(C)]
        struct Node {
            val: u32,
            link: *mut c_void,
        }
        let mut head = [std::ptr::null_mut::<c_void>(); 2];
        let mut a = Node { val: 1, link: std::ptr::null_mut() };
        let mut b = Node { val: 2, link: std::ptr::null_mut() };
        let off = std::mem::offset_of!(Node, link);
        os_atomic_enqueue(head.as_mut_ptr(), (&mut a as *mut Node).cast(), off);
        os_atomic_enqueue(head.as_mut_ptr(), (&mut b as *mut Node).cast(), off);
        let first = os_atomic_dequeue(head.as_mut_ptr(), off) as *mut Node;
        assert_eq!(unsafe { (*first).val }, 2);
        let second = os_atomic_dequeue(head.as_mut_ptr(), off) as *mut Node;
        assert_eq!(unsafe { (*second).val }, 1);
        assert!(os_atomic_dequeue(head.as_mut_ptr(), off).is_null());

        let lock = Box::leak(Box::new(0i32)) as *mut i32 as usize;
        let counter = Box::leak(Box::new(0u64)) as *mut u64 as usize;
        let threads: Vec<_> = (0..4)
            .map(|_| {
                std::thread::spawn(move || {
                    for _ in 0..10_000 {
                        os_spin_lock_lock(lock as *mut i32);
                        unsafe { *(counter as *mut u64) += 1 };
                        os_spin_lock_unlock(lock as *mut i32);
                    }
                })
            })
            .collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        assert_eq!(unsafe { *(counter as *const u64) }, 40_000);
    }
}
