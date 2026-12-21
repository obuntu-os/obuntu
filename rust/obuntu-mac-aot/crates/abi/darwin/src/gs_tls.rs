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

/// Size of the per-thread alternate signal stack used by the crash reporter.
const ALT_STACK_SIZE: usize = 64 * 1024;
/// Smallest stack a guest thread gets: it also runs the translator and runtime frames.
const MIN_GUEST_THREAD_STACK: usize = 1024 * 1024;

#[repr(C)]
struct StackT {
    ss_sp: *mut c_void,
    ss_flags: c_int,
    ss_size: usize,
}

unsafe extern "C" {
    fn sigaltstack(ss: *const StackT, old: *mut StackT) -> c_int;
    fn mmap(addr: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, off: i64) -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> c_int;
}

/// Gives the calling thread its own alternate signal stack, so the crash reporter can run
/// even when this thread overflows its stack. Returns the mapping to release at thread exit.
fn install_thread_alt_stack() -> *mut c_void {
    const PROT_RW: c_int = 3;
    const MAP_PRIVATE_ANON: c_int = 0x22;
    let mem = unsafe { mmap(std::ptr::null_mut(), ALT_STACK_SIZE, PROT_RW, MAP_PRIVATE_ANON, -1, 0) };
    if mem as isize == -1 {
        return std::ptr::null_mut();
    }
    let ss = StackT { ss_sp: mem, ss_flags: 0, ss_size: ALT_STACK_SIZE };
    if unsafe { sigaltstack(&ss, std::ptr::null_mut()) } != 0 {
        unsafe { munmap(mem, ALT_STACK_SIZE) };
        return std::ptr::null_mut();
    }
    mem
}

fn remove_thread_alt_stack(mem: *mut c_void) {
    if mem.is_null() {
        return;
    }
    const SS_DISABLE: c_int = 4;
    let ss = StackT { ss_sp: std::ptr::null_mut(), ss_flags: SS_DISABLE, ss_size: 0 };
    unsafe {
        sigaltstack(&ss, std::ptr::null_mut());
        munmap(mem, ALT_STACK_SIZE);
    }
}

/// Spawns a runtime-internal thread (GCD workers, timers, sources) that, like guest threads,
/// has its own alternate signal stack so a crash on it is reported instead of killing the
/// process silently.
pub fn spawn_named<F>(name: &str, f: F) -> std::io::Result<std::thread::JoinHandle<()>>
where
    F: FnOnce() + Send + 'static,
{
    std::thread::Builder::new().name(name.to_owned()).spawn(move || {
        let alt = install_thread_alt_stack();
        f();
        remove_thread_alt_stack(alt);
    })
}

extern "C" fn darwin_thread_entry(raw: *mut c_void) -> *mut c_void {
    let _ = ensure_darwin_gs_tls();
    let alt = install_thread_alt_stack();
    let boxed = unsafe { Box::from_raw(raw as *mut TrampolineArgs) };
    let ret = (boxed.start_fn)(boxed.arg);
    remove_thread_alt_stack(alt);
    ret
}

/// Glibc thread attributes carrying the guest's detach state and stack size. Darwin's
/// `pthread_attr_*` setters store glibc's layout inside the guest's (larger) attribute buffer.
#[repr(C, align(16))]
struct GlibcAttr([u8; 64]);

fn host_attr_from_guest(guest: *const c_void, out: &mut GlibcAttr) -> bool {
    unsafe extern "C" {
        fn pthread_attr_init(a: *mut u8) -> c_int;
        fn pthread_attr_getdetachstate(a: *const c_void, s: *mut c_int) -> c_int;
        fn pthread_attr_setdetachstate(a: *mut c_void, s: c_int) -> c_int;
        fn pthread_attr_getstacksize(a: *const c_void, s: *mut usize) -> c_int;
        fn pthread_attr_setstacksize(a: *mut c_void, s: usize) -> c_int;
    }
    let out = out as *mut GlibcAttr as *mut c_void;
    if unsafe { pthread_attr_init(out as *mut u8) } != 0 {
        return false;
    }
    if guest.is_null() {
        let _ = unsafe { pthread_attr_setstacksize(out, 8 * 1024 * 1024) };
        return true;
    }
    let mut detach = 0;
    if unsafe { pthread_attr_getdetachstate(guest, &mut detach) } == 0 {
        unsafe { pthread_attr_setdetachstate(out, detach) };
    }
    let mut stack = 0usize;
    if unsafe { pthread_attr_getstacksize(guest, &mut stack) } != 0 || stack == 0 {
        stack = 8 * 1024 * 1024;
    }
    unsafe { pthread_attr_setstacksize(out, stack.max(MIN_GUEST_THREAD_STACK)) };
    true
}

pub extern "C" fn darwin_pthread_create(
    thread_out: *mut usize,
    guest_attr: *const c_void,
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
    unsafe extern "C" {
        fn pthread_attr_destroy(a: *mut u8) -> c_int;
    }
    let payload = Box::into_raw(Box::new(TrampolineArgs { start_fn, arg })) as *mut c_void;
    let mut attr = GlibcAttr([0; 64]);
    let have_attr = host_attr_from_guest(guest_attr, &mut attr);
    let attr_ptr = if have_attr { &attr as *const GlibcAttr as *const c_void } else { std::ptr::null() };
    let rc = unsafe { pthread_create(thread_out, attr_ptr, darwin_thread_entry, payload) };
    if have_attr {
        unsafe { pthread_attr_destroy(&mut attr as *mut GlibcAttr as *mut u8) };
    }
    if rc != 0 {
        drop(unsafe { Box::from_raw(payload as *mut TrampolineArgs) });
        return crate::sysctl::linux_to_darwin_errno(rc);
    }
    0
}

pub fn register_gs_tls_symbols(syms: &mut HashMap<&'static str, usize>) {
    syms.insert("_pthread_key_create", darwin_pthread_key_create as *const () as usize);
    syms.insert("_pthread_key_delete", darwin_pthread_key_delete as *const () as usize);
    syms.insert("_pthread_getspecific", darwin_pthread_getspecific as *const () as usize);
    syms.insert("_pthread_setspecific", darwin_pthread_setspecific as *const () as usize);
    syms.insert("_pthread_create", darwin_pthread_create as *const () as usize);
}
