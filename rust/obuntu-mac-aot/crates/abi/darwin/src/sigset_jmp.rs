//! Darwin `sigset_t` operations and the `setjmp` family.
//!
//! Darwin's `sigset_t` is a 32-bit mask (bit `n - 1` for signal `n`) and its x86_64
//! `jmp_buf` is 148 bytes (`sigjmp_buf` 152). glibc's `sigset_t` is 128 bytes and its
//! `jmp_buf` 200, so the host functions would write far past a Darwin program's
//! objects. These versions keep to the Darwin sizes:
//!
//! * `sig*set` / `sigismember` work on the 32-bit mask; `sigpending` / `sigsuspend`
//!   convert to and from the host mask (Darwin and Linux number signals differently).
//! * `setjmp` / `sigsetjmp` save the Darwin signal mask in the Darwin buffer's spare
//!   space, then tail-jump to glibc `_setjmp`, which stores only the 64-byte register
//!   block and its `mask_was_saved` word. `longjmp` / `siglongjmp` restore that mask and
//!   jump with glibc `_longjmp`.

use std::collections::HashMap;
use std::ffi::c_int;

/// Darwin `NSIG`: valid signal numbers are `1..NSIG`.
const DARWIN_NSIG: c_int = 32;
const DARWIN_SIG_SETMASK: c_int = 3;
/// Byte offsets of our saved-mask record inside a Darwin `jmp_buf`, past glibc's 68 bytes.
const JMP_MASK_FLAG: usize = 68;
const JMP_MASK: usize = 72;
const JMP_MASK_SAVED: u32 = 0x4d41_534b; // "MASK"

fn einval() -> c_int {
    unsafe { *crate::darwin_error() = 22 };
    -1
}

fn sig_bit(signo: c_int) -> Option<u32> {
    (1..DARWIN_NSIG).contains(&signo).then(|| 1u32 << (signo - 1))
}

pub extern "C" fn darwin_sigemptyset(set: *mut u32) -> c_int {
    if set.is_null() {
        return einval();
    }
    unsafe { *set = 0 };
    0
}

pub extern "C" fn darwin_sigfillset(set: *mut u32) -> c_int {
    if set.is_null() {
        return einval();
    }
    unsafe { *set = u32::MAX };
    0
}

pub extern "C" fn darwin_sigaddset(set: *mut u32, signo: c_int) -> c_int {
    match sig_bit(signo) {
        Some(bit) if !set.is_null() => {
            unsafe { *set |= bit };
            0
        }
        _ => einval(),
    }
}

pub extern "C" fn darwin_sigdelset(set: *mut u32, signo: c_int) -> c_int {
    match sig_bit(signo) {
        Some(bit) if !set.is_null() => {
            unsafe { *set &= !bit };
            0
        }
        _ => einval(),
    }
}

pub extern "C" fn darwin_sigismember(set: *const u32, signo: c_int) -> c_int {
    match sig_bit(signo) {
        Some(bit) if !set.is_null() => (unsafe { *set } & bit != 0) as c_int,
        _ => einval(),
    }
}

pub extern "C" fn darwin_sigpending(set: *mut u32) -> c_int {
    extern "C" {
        fn sigpending(set: *mut [u64; 16]) -> c_int;
    }
    if set.is_null() {
        return einval();
    }
    let mut lset = [0u64; 16];
    let rc = unsafe { sigpending(&mut lset) };
    if rc == 0 {
        unsafe { *set = crate::dir_sig::linux_to_darwin_sigmask(&lset) };
    }
    rc
}

pub extern "C" fn darwin_sigsuspend(mask: *const u32) -> c_int {
    extern "C" {
        fn sigsuspend(mask: *const [u64; 16]) -> c_int;
    }
    if mask.is_null() {
        return einval();
    }
    let lmask = crate::dir_sig::darwin_to_linux_sigmask(unsafe { *mask });
    unsafe { sigsuspend(&lmask) }
}

/// Records (or clears) the current signal mask in a Darwin `jmp_buf`; called by the
/// `setjmp` entry points before they jump to glibc `_setjmp`.
extern "C" fn darwin_jmp_save_mask(env: *mut u8, save: c_int) {
    if env.is_null() {
        return;
    }
    unsafe {
        if save != 0 {
            let mut cur = 0u32;
            crate::dir_sig::darwin_sigprocmask(DARWIN_SIG_SETMASK, std::ptr::null(), &mut cur);
            (env.add(JMP_MASK) as *mut u32).write_unaligned(cur);
            (env.add(JMP_MASK_FLAG) as *mut u32).write_unaligned(JMP_MASK_SAVED);
        } else {
            (env.add(JMP_MASK_FLAG) as *mut u32).write_unaligned(0);
        }
    }
}

// `setjmp` must return twice in its caller's frame, so these entry points only call the
// mask helper (balanced push/pop) and then tail-jump to glibc `_setjmp`.
#[cfg(target_arch = "x86_64")]
macro_rules! setjmp_entry {
    ($name:literal, $save:literal) => {
        std::arch::global_asm!(
            concat!(".globl ", $name),
            concat!(".type ", $name, ", @function"),
            concat!($name, ":"),
            "push rdi",
            $save,
            "call {save}",
            "pop rdi",
            "jmp _setjmp@PLT",
            concat!(".size ", $name, ", . - ", $name),
            save = sym darwin_jmp_save_mask,
        );
    };
}

#[cfg(target_arch = "x86_64")]
setjmp_entry!("obuntu_darwin_setjmp", "mov esi, 1");
#[cfg(target_arch = "x86_64")]
setjmp_entry!("obuntu_darwin_underscore_setjmp", "xor esi, esi");
// `sigsetjmp(env, savemask)`: `esi` already holds `savemask`.
#[cfg(target_arch = "x86_64")]
setjmp_entry!("obuntu_darwin_sigsetjmp", "");

#[cfg(target_arch = "x86_64")]
extern "C" {
    fn obuntu_darwin_setjmp();
    fn obuntu_darwin_underscore_setjmp();
    fn obuntu_darwin_sigsetjmp();
    fn _longjmp(env: *mut u8, val: c_int) -> !;
}

/// `longjmp` / `siglongjmp`: restores the mask a `setjmp` saved, then jumps.
#[cfg(target_arch = "x86_64")]
pub extern "C" fn darwin_longjmp(env: *mut u8, val: c_int) -> ! {
    unsafe {
        if (env.add(JMP_MASK_FLAG) as *const u32).read_unaligned() == JMP_MASK_SAVED {
            let mask = (env.add(JMP_MASK) as *const u32).read_unaligned();
            crate::dir_sig::darwin_sigprocmask(DARWIN_SIG_SETMASK, &mask, std::ptr::null_mut());
        }
        _longjmp(env, val)
    }
}

/// `_longjmp`: never touches the signal mask.
#[cfg(target_arch = "x86_64")]
pub extern "C" fn darwin_underscore_longjmp(env: *mut u8, val: c_int) -> ! {
    unsafe { _longjmp(env, val) }
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, usize)] = &[
        ("_sigemptyset", darwin_sigemptyset as *const () as usize),
        ("_sigfillset", darwin_sigfillset as *const () as usize),
        ("_sigaddset", darwin_sigaddset as *const () as usize),
        ("_sigdelset", darwin_sigdelset as *const () as usize),
        ("_sigismember", darwin_sigismember as *const () as usize),
        ("_sigpending", darwin_sigpending as *const () as usize),
        ("_sigsuspend", darwin_sigsuspend as *const () as usize),
        ("_sigsuspend$UNIX2003", darwin_sigsuspend as *const () as usize),
        #[cfg(target_arch = "x86_64")]
        ("_setjmp", obuntu_darwin_setjmp as *const () as usize),
        #[cfg(target_arch = "x86_64")]
        ("__setjmp", obuntu_darwin_underscore_setjmp as *const () as usize),
        #[cfg(target_arch = "x86_64")]
        ("_sigsetjmp", obuntu_darwin_sigsetjmp as *const () as usize),
        #[cfg(target_arch = "x86_64")]
        ("_longjmp", darwin_longjmp as *const () as usize),
        #[cfg(target_arch = "x86_64")]
        ("_siglongjmp", darwin_longjmp as *const () as usize),
        #[cfg(target_arch = "x86_64")]
        ("__longjmp", darwin_underscore_longjmp as *const () as usize),
    ];
    for &(name, addr) in entries {
        syms.insert(name, addr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sigset_ops_stay_within_the_32_bit_darwin_mask() {
        // A Darwin sigset_t followed by a guard word that glibc's 128-byte sigset would clobber.
        let mut words = [0xdead_beefu32; 2];
        assert_eq!(darwin_sigfillset(&mut words[0]), 0);
        assert_eq!(words, [u32::MAX, 0xdead_beef]);
        assert_eq!(darwin_sigemptyset(&mut words[0]), 0);
        assert_eq!(words, [0, 0xdead_beef]);
        assert_eq!(darwin_sigaddset(&mut words[0], 30), 0); // Darwin SIGUSR1
        assert_eq!(words[0], 1 << 29);
        assert_eq!(darwin_sigismember(&words[0], 30), 1);
        assert_eq!(darwin_sigismember(&words[0], 31), 0);
        assert_eq!(darwin_sigdelset(&mut words[0], 30), 0);
        assert_eq!(words[0], 0);
        assert_eq!(darwin_sigaddset(&mut words[0], 32), -1);
        assert_eq!(darwin_sigaddset(&mut words[0], 0), -1);
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn setjmp_longjmp_fit_a_darwin_jmp_buf_and_restore_the_mask() {
        type SetJmp = unsafe extern "C" fn(*mut u8) -> c_int;
        // 148-byte Darwin jmp_buf plus a guard tail.
        let mut buf = [0xa5u8; 148 + 64];
        let setjmp: SetJmp = unsafe { std::mem::transmute(obuntu_darwin_setjmp as *const ()) };
        let mut blocked = 0u32;
        darwin_sigemptyset(&mut blocked);
        let mut before = 0u32;
        crate::dir_sig::darwin_sigprocmask(DARWIN_SIG_SETMASK, std::ptr::null(), &mut before);
        let env = buf.as_mut_ptr();
        let rc = unsafe { setjmp(std::hint::black_box(env)) };
        if rc == 0 {
            // Block Darwin SIGUSR2 (31) after the save; longjmp must undo it.
            darwin_sigaddset(&mut blocked, 31);
            crate::dir_sig::darwin_sigprocmask(1, &blocked, std::ptr::null_mut());
            darwin_longjmp(env, 7);
        }
        assert_eq!(rc, 7);
        let mut after = 0u32;
        crate::dir_sig::darwin_sigprocmask(DARWIN_SIG_SETMASK, std::ptr::null(), &mut after);
        assert_eq!(after, before);
        assert!(buf[148..].iter().all(|&b| b == 0xa5), "wrote past the Darwin jmp_buf");
    }
}
