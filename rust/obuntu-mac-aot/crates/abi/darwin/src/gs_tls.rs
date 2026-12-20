//! Native x86_64 `%gs` Darwin pthread-key TLS (`ARCH_SET_GS`) so both inline Darwin
//! `mov %gs:0(,%key,8), %rax` and `pthread_{key_create,getspecific,setspecific}` share
//! the exact same zero-overhead per-thread slot table.

use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, Once, OnceLock};

const MAX_KEYS: usize = 1024;
const NEXT_KEY_START: u32 = 256; // Keep Darwin reserved __PTK_FRAMEWORK_* TLS slots (0..255) clear

static NEXT_KEY: AtomicU32 = AtomicU32::new(NEXT_KEY_START);
static KEY_DTORS: OnceLock<Mutex<[Option<extern "C" fn(*mut c_void)>; MAX_KEYS]>> = OnceLock::new();
static PROCESS_EXITING: AtomicBool = AtomicBool::new(false);
static ATEXIT_REGISTERED: Once = Once::new();

extern "C" fn on_process_atexit() {
    PROCESS_EXITING.store(true, Ordering::Release);
}

/// Mark the process as shutting down so exiting threads skip guest TLS destructors inside `Drop`.
pub fn mark_process_exiting() {
    PROCESS_EXITING.store(true, Ordering::Release);
}

fn ensure_atexit_hook() {
    ATEXIT_REGISTERED.call_once(|| {
        unsafe extern "C" {
            fn atexit(func: extern "C" fn()) -> c_int;
        }
        unsafe {
            let _ = atexit(on_process_atexit);
        }
    });
}

fn key_dtors() -> &'static Mutex<[Option<extern "C" fn(*mut c_void)>; MAX_KEYS]> {
    KEY_DTORS.get_or_init(|| Mutex::new([None; MAX_KEYS]))
}

struct ThreadGsGuard {
    ptr: *mut [usize; MAX_KEYS],
}

impl Drop for ThreadGsGuard {
    fn drop(&mut self) {
        if self.ptr.is_null() {
            return;
        }
        // During process shutdown (`exit()` / `__call_tls_dtors`), skip invoking guest pthread TLS
        // destructors so a guest C++ destructor that throws (`__cxa_throw`) never aborts inside Rust `Drop`.
        if !PROCESS_EXITING.load(Ordering::Acquire) {
            if let Ok(guard) = key_dtors().lock() {
                let dtors = *guard;
                drop(guard);
                for _pass in 0..4 {
                    if PROCESS_EXITING.load(Ordering::Acquire) {
                        break;
                    }
                    let mut ran = false;
                    for k in 1..MAX_KEYS {
                        if PROCESS_EXITING.load(Ordering::Acquire) {
                            break;
                        }
                        let val = unsafe { (*self.ptr)[k] };
                        if val != 0 {
                            if let Some(dtor) = dtors[k] {
                                unsafe { (*self.ptr)[k] = 0; }
                                dtor(val as *mut c_void);
                                ran = true;
                            }
                        }
                    }
                    if !ran {
                        break;
                    }
                }
            }
        }
        let _ = GS_PTR.try_with(|c| c.set(0));
        unsafe { drop(Box::from_raw(self.ptr)); }
        self.ptr = std::ptr::null_mut();
    }
}

thread_local! {
    static GS_PTR: Cell<usize> = const { Cell::new(0) };
    static GS_GUARD: Cell<Option<ThreadGsGuard>> = const { Cell::new(None) };
}

#[cfg(target_arch = "x86_64")]
fn arm_gs_base(base: *const usize) {
    unsafe extern "C" {
        fn syscall(num: i64, ...) -> i64;
    }
    const SYS_ARCH_PRCTL: i64 = 158;
    const ARCH_SET_GS: i64 = 0x1001;
    unsafe {
        let _ = syscall(SYS_ARCH_PRCTL, ARCH_SET_GS, base as usize);
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn arm_gs_base(_base: *const usize) {}

/// Ensure the current OS thread has an armed `%gs` Darwin TLS table and return its slot pointer.
pub fn ensure_darwin_gs_tls() -> *mut usize {
    let existing = GS_PTR.try_with(|c| c.get()).unwrap_or(0);
    if existing != 0 {
        return existing as *mut usize;
    }
    ensure_atexit_hook();
    let raw = Box::into_raw(Box::new([0usize; MAX_KEYS]));
    let base = raw as *mut usize;
    arm_gs_base(base);
    let _ = GS_PTR.try_with(|c| c.set(base as usize));
    let _ = GS_GUARD.try_with(|g| g.set(Some(ThreadGsGuard { ptr: raw })));
    base
}

pub extern "C" fn darwin_pthread_key_create(
    key_out: *mut usize,
    destructor: Option<extern "C" fn(*mut c_void)>,
) -> c_int {
    if key_out.is_null() {
        return 22; // EINVAL
    }
    let k = NEXT_KEY.fetch_add(1, Ordering::Relaxed) as usize;
    if k >= MAX_KEYS {
        return 11; // EAGAIN
    }
    key_dtors().lock().unwrap()[k] = destructor;
    // Darwin `pthread_key_t` is 64-bit (`unsigned long`), while glibc uses 32-bit; write full word safely.
    unsafe { *key_out = k; }
    let _ = ensure_darwin_gs_tls();
    0
}

pub extern "C" fn darwin_pthread_key_delete(key: usize) -> c_int {
    if key < MAX_KEYS {
        key_dtors().lock().unwrap()[key] = None;
    }
    0
}

pub extern "C" fn darwin_pthread_getspecific(key: usize) -> *mut c_void {
    if key >= MAX_KEYS {
        return std::ptr::null_mut();
    }
    let base = ensure_darwin_gs_tls();
    unsafe { (*base.add(key)) as *mut c_void }
}

pub extern "C" fn darwin_pthread_setspecific(key: usize, val: *const c_void) -> c_int {
    if key >= MAX_KEYS {
        return 22;
    }
    let base = ensure_darwin_gs_tls();
    unsafe { *base.add(key) = val as usize; }
    0
}

struct TrampolineArgs {
    start_fn: extern "C" fn(*mut c_void) -> *mut c_void,
    arg: *mut c_void,
}
unsafe impl Send for TrampolineArgs {}

extern "C" fn darwin_thread_entry(raw: *mut c_void) -> *mut c_void {
    let _ = ensure_darwin_gs_tls();
    let boxed = unsafe { Box::from_raw(raw as *mut TrampolineArgs) };
    (boxed.start_fn)(boxed.arg)
}

pub extern "C" fn darwin_pthread_create(
    thread_out: *mut usize,
    _attr: *const c_void,
    start_routine: Option<extern "C" fn(*mut c_void) -> *mut c_void>,
    arg: *mut c_void,
) -> c_int {
    let Some(start_fn) = start_routine else {
        return 22;
    };
    unsafe extern "C" {
        fn pthread_create(
            thread: *mut usize,
            attr: *const c_void,
            start: extern "C" fn(*mut c_void) -> *mut c_void,
            arg: *mut c_void,
        ) -> c_int;
    }
    let payload = Box::into_raw(Box::new(TrampolineArgs { start_fn, arg })) as *mut c_void;
    // Pass NULL attr (Darwin `pthread_attr_t` layout differs from Linux glibc's 56-byte `pthread_attr_t`).
    unsafe { pthread_create(thread_out, std::ptr::null(), darwin_thread_entry, payload) }
}

pub fn register_gs_tls_symbols(syms: &mut HashMap<&'static str, usize>) {
    syms.insert("_pthread_key_create", darwin_pthread_key_create as *const () as usize);
    syms.insert("_pthread_key_delete", darwin_pthread_key_delete as *const () as usize);
    syms.insert("_pthread_getspecific", darwin_pthread_getspecific as *const () as usize);
    syms.insert("_pthread_setspecific", darwin_pthread_setspecific as *const () as usize);
    syms.insert("_pthread_create", darwin_pthread_create as *const () as usize);
}
