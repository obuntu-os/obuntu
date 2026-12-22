//! Apple's C++ runtime (/usr/lib/libc++.1.dylib, libc++abi) mapped onto Ubuntu's LLVM
//! libc++ (packages libc++1, libc++abi1). Both use the same `std::__1` ABI on x86_64,
//! so Mac C++ code can call the Linux library directly. Mach-O names carry one extra
//! leading underscore (`__ZNSt3__1...` -> `_ZNSt3__1...`).

use std::ffi::{c_char, c_int, c_void, CString};
use std::sync::OnceLock;

extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void;
}

static LIBS: OnceLock<Vec<usize>> = OnceLock::new();

fn libs() -> &'static [usize] {
    LIBS.get_or_init(|| {
        ["libc++abi.so.1", "libc++.so.1"]
            .iter()
            .filter_map(|n| {
                let c = CString::new(*n).unwrap();
                let h = unsafe { dlopen(c.as_ptr(), 2 | 0x100) }; // RTLD_NOW | RTLD_GLOBAL
                (!h.is_null()).then_some(h as usize)
            })
            .collect()
    })
}

/// C++ runtime entry points with plain C names that live in libc++abi.
const CXXABI: &[&str] = &[
    "__cxa_allocate_exception", "__cxa_free_exception", "__cxa_throw", "__cxa_rethrow", "__cxa_begin_catch",
    "__cxa_end_catch", "__cxa_get_exception_ptr", "__cxa_current_exception_type", "__cxa_bad_cast",
    "__cxa_bad_typeid", "__cxa_deleted_virtual", "__cxa_demangle", "__cxa_uncaught_exception",
    "__cxa_uncaught_exceptions", "__cxa_guard_acquire", "__cxa_guard_release", "__cxa_guard_abort",
    "__cxa_pure_virtual", "__cxa_vec_new", "__cxa_vec_delete", "__cxa_vec_ctor", "__cxa_vec_dtor", "__cxa_get_globals", "__gxx_personality_v0", "__cxa_call_unexpected", "__cxa_throw_bad_array_new_length", "__dynamic_cast",
];

// macOS std::mutex / std::condition_variable are constant-initialised in the Mac
// binary with Apple's pthread signature words; Linux libc++ hands them straight to
// glibc, which would read the signature as a locked futex and wait forever. These
// wrappers clear the signature (via libsystem's fix-ups) and then call libc++.
extern "C" {
    fn pthread_mutex_lock(m: *mut c_void) -> c_int;
    fn pthread_mutex_trylock(m: *mut c_void) -> c_int;
    fn pthread_mutex_unlock(m: *mut c_void) -> c_int;
    fn pthread_mutex_destroy(m: *mut c_void) -> c_int;
    fn pthread_cond_wait(c: *mut c_void, m: *mut c_void) -> c_int;
    fn pthread_cond_broadcast(c: *mut c_void) -> c_int;
    fn pthread_cond_destroy(c: *mut c_void) -> c_int;
}
static REAL: std::sync::Mutex<Vec<(String, u64)>> = std::sync::Mutex::new(Vec::new());

fn real(name: &str) -> u64 {
    if let Some(&(_, a)) = REAL.lock().unwrap().iter().find(|(n, _)| n == name) {
        return a;
    }
    let c = CString::new(name).unwrap();
    let a = libs().iter().find_map(|&h| {
        let a = unsafe { dlsym(h as *mut c_void, c.as_ptr()) } as u64;
        (a != 0).then_some(a)
    }).unwrap_or(0);
    REAL.lock().unwrap().push((name.to_string(), a));
    a
}

extern "C" fn mutex_lock(m: *mut c_void) {
    unsafe {
        crate::libsystem::fix_mutex(m);
        pthread_mutex_lock(m);
    }
}
extern "C" fn mutex_try_lock(m: *mut c_void) -> bool {
    unsafe {
        crate::libsystem::fix_mutex(m);
        pthread_mutex_trylock(m) == 0
    }
}
extern "C" fn mutex_unlock(m: *mut c_void) {
    unsafe { pthread_mutex_unlock(m) };
}
extern "C" fn mutex_dtor(m: *mut c_void) {
    unsafe { crate::libsystem::fix_mutex(m) };
}
/// unique_lock<mutex> is { mutex* m; bool owns }.
unsafe fn fix_lock(lk: *mut c_void) {
    if !lk.is_null() {
        let m = *(lk as *const *mut c_void);
        if !m.is_null() {
            crate::libsystem::fix_mutex(m);
        }
    }
}
macro_rules! cv_wrap {
    ($fname:ident, $sym:expr, ($($a:ident : $t:ty),*)) => {
        extern "C" fn $fname(cv: *mut c_void $(, $a: $t)*) {
            unsafe {
                crate::libsystem::fix_cond(cv);
                cv_fix_args!($($a),*);
                let f: extern "C" fn(*mut c_void $(, $t)*) = std::mem::transmute(real($sym));
                f(cv $(, $a)*)
            }
        }
    };
}
macro_rules! cv_fix_args {
    () => {};
    ($lk:ident $(, $rest:ident)*) => { fix_lock($lk as *mut c_void); };
}
cv_wrap!(cv_notify_one, "_ZNSt3__118condition_variable10notify_oneEv", ());
cv_wrap!(cv_notify_all, "_ZNSt3__118condition_variable10notify_allEv", ());
cv_wrap!(cv_wait, "_ZNSt3__118condition_variable4waitERNS_11unique_lockINS_5mutexEEE", (lk: *mut c_void));
cv_wrap!(cv_wait_until, "_ZNSt3__118condition_variable15__do_timed_waitERNS_11unique_lockINS_5mutexEEENS_6chrono10time_pointINS5_12system_clockENS5_8durationIxNS_5ratioILl1ELl1000000000EEEEEEE", (lk: *mut c_void, ns: i64));

// ---- Darwin std::__1::__assoc_sub_state / promise<void> / future<void> ----
// Darwin sizeof(pthread_mutex_t) = 64 vs Linux 40, so Darwin's inline
// __assoc_state<T> places __mut_ at +0x18 (64B, Apple PTHREAD_MUTEX_INITIALIZER
// 0x32AAABA7), __cv_ at +0x58 (48B, 0x3CB0B1BB), and __state_ at +0x88 (vs
// Linux libc++'s +0x70). Implement the entire __assoc_sub_state / promise<void>
// / future<void> family on the exact Darwin 144-byte layout.
#[repr(C)]
struct DarwinAssocSubState {
    vptr: *const usize,
    shared_owners: std::sync::atomic::AtomicI64,
    exception: *mut c_void,
    mut_buf: [u8; 64],
    cv_buf: [u8; 48],
    state: u32,
    _pad: u32,
}

const ASSOC_CONSTRUCTED: u32 = 1;
const ASSOC_FUTURE_ATTACHED: u32 = 2;
const ASSOC_READY: u32 = 4;
const ASSOC_DEFERRED: u32 = 8;

unsafe fn assoc_lock(st: *mut DarwinAssocSubState) {
    let m = (*st).mut_buf.as_mut_ptr() as *mut c_void;
    crate::libsystem::fix_mutex(m);
    pthread_mutex_lock(m);
}
unsafe fn assoc_unlock(st: *mut DarwinAssocSubState) {
    let m = (*st).mut_buf.as_mut_ptr() as *mut c_void;
    pthread_mutex_unlock(m);
}
unsafe fn assoc_broadcast(st: *mut DarwinAssocSubState) {
    let cv = (*st).cv_buf.as_mut_ptr() as *mut c_void;
    crate::libsystem::fix_cond(cv);
    pthread_cond_broadcast(cv);
}
unsafe fn assoc_add_shared(st: *mut DarwinAssocSubState) {
    (*st).shared_owners.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
}
unsafe fn assoc_release_shared(st: *mut DarwinAssocSubState) {
    if (*st).shared_owners.fetch_sub(1, std::sync::atomic::Ordering::AcqRel) == 0 {
        let vptr = (*st).vptr;
        if !vptr.is_null() {
            let on_zero: extern "C" fn(*mut DarwinAssocSubState) = std::mem::transmute(*vptr.add(2));
            on_zero(st);
        } else {
            assoc_on_zero_shared(st);
        }
    }
}
extern "C" fn assoc_dtor_d1(st: *mut DarwinAssocSubState) {
    if st.is_null() { return; }
    unsafe {
        if !(*st).exception.is_null() {
            let dtor = real("_ZNSt13exception_ptrD1Ev");
            if dtor != 0 {
                let f: extern "C" fn(*mut *mut c_void) = std::mem::transmute(dtor);
                f(&mut (*st).exception);
            }
            (*st).exception = std::ptr::null_mut();
        }
        let m = (*st).mut_buf.as_mut_ptr() as *mut c_void;
        crate::libsystem::fix_mutex(m);
        pthread_mutex_destroy(m);
        let cv = (*st).cv_buf.as_mut_ptr() as *mut c_void;
        crate::libsystem::fix_cond(cv);
        pthread_cond_destroy(cv);
    }
}
extern "C" fn assoc_dtor_d0(st: *mut DarwinAssocSubState) {
    assoc_dtor_d1(st);
    let del = real("_ZdlPv");
    if del != 0 && !st.is_null() {
        let f: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(del) };
        f(st as *mut c_void);
    }
}
extern "C" fn assoc_on_zero_shared(st: *mut DarwinAssocSubState) {
    if st.is_null() { return; }
    unsafe {
        let vptr = (*st).vptr;
        if !vptr.is_null() {
            let d0: extern "C" fn(*mut DarwinAssocSubState) = std::mem::transmute(*vptr.add(1));
            d0(st);
        } else {
            assoc_dtor_d0(st);
        }
    }
}
extern "C" fn assoc_execute(_st: *mut DarwinAssocSubState) {
    // Base __assoc_sub_state::__execute throws future_error(no_state) if invoked directly.
    let f_addr = real("_ZNSt3__117__assoc_sub_state9__executeEv");
    if f_addr != 0 {
        let f: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(f_addr) };
        f(_st as *mut c_void);
    }
}

fn darwin_assoc_vtable_ptr() -> *const usize {
    static VT: OnceLock<[usize; 6]> = OnceLock::new();
    let arr = VT.get_or_init(|| {
        let ti = real("_ZTINSt3__117__assoc_sub_stateE") as usize;
        [
            0,
            ti,
            assoc_dtor_d1 as *const () as usize,
            assoc_dtor_d0 as *const () as usize,
            assoc_on_zero_shared as *const () as usize,
            assoc_execute as *const () as usize,
        ]
    });
    unsafe { arr.as_ptr().add(2) }
}

extern "C" fn assoc_make_ready(st: *mut DarwinAssocSubState) {
    if st.is_null() { return; }
    unsafe {
        assoc_lock(st);
        (*st).state |= ASSOC_READY;
        assoc_broadcast(st);
        assoc_unlock(st);
    }
}
extern "C" fn assoc_set_value(st: *mut DarwinAssocSubState) {
    if st.is_null() { return; }
    unsafe {
        assoc_lock(st);
        (*st).state |= ASSOC_CONSTRUCTED | ASSOC_READY;
        assoc_broadcast(st);
        assoc_unlock(st);
    }
}
extern "C" fn assoc_set_exception(st: *mut DarwinAssocSubState, exc: *const c_void) {
    if st.is_null() { return; }
    unsafe {
        assoc_lock(st);
        if !exc.is_null() {
            let assign = real("_ZNSt13exception_ptraSERKS_");
            if assign != 0 {
                let f: extern "C" fn(*mut *mut c_void, *const c_void) -> *mut *mut c_void = std::mem::transmute(assign);
                f(&mut (*st).exception, exc);
            } else {
                (*st).exception = *(exc as *const *mut c_void);
            }
        }
        (*st).state |= ASSOC_CONSTRUCTED | ASSOC_READY;
        assoc_broadcast(st);
        assoc_unlock(st);
    }
}
extern "C" fn assoc_sub_wait(st: *mut DarwinAssocSubState, lk: *mut c_void) {
    if st.is_null() { return; }
    unsafe {
        // lk is unique_lock<mutex>* = { mutex* m; bool owns }
        if ((*st).state & ASSOC_READY) == 0 {
            if ((*st).state & ASSOC_DEFERRED) != 0 {
                (*st).state &= !ASSOC_DEFERRED;
                if !lk.is_null() {
                    let owns = (lk as *mut u8).add(8);
                    if *owns != 0 {
                        *owns = 0;
                        assoc_unlock(st);
                    }
                } else {
                    assoc_unlock(st);
                }
                let vptr = (*st).vptr;
                if !vptr.is_null() {
                    let exec: extern "C" fn(*mut DarwinAssocSubState) = std::mem::transmute(*vptr.add(3));
                    exec(st);
                }
            } else {
                let m = (*st).mut_buf.as_mut_ptr() as *mut c_void;
                let cv = (*st).cv_buf.as_mut_ptr() as *mut c_void;
                crate::libsystem::fix_mutex(m);
                crate::libsystem::fix_cond(cv);
                while ((*st).state & ASSOC_READY) == 0 {
                    pthread_cond_wait(cv, m);
                }
            }
        }
    }
}
extern "C" fn assoc_wait(st: *mut DarwinAssocSubState) {
    if st.is_null() { return; }
    unsafe {
        assoc_lock(st);
        let mut lk = [(*st).mut_buf.as_mut_ptr() as usize, 1usize];
        assoc_sub_wait(st, lk.as_mut_ptr() as *mut c_void);
        if (lk[1] & 0xff) != 0 {
            assoc_unlock(st);
        }
    }
}
extern "C" fn assoc_copy(st: *mut DarwinAssocSubState) {
    if st.is_null() { return; }
    unsafe {
        assoc_lock(st);
        let mut lk = [(*st).mut_buf.as_mut_ptr() as usize, 1usize];
        assoc_sub_wait(st, lk.as_mut_ptr() as *mut c_void);
        let exc = (*st).exception;
        if (lk[1] & 0xff) != 0 {
            assoc_unlock(st);
        }
        if !exc.is_null() {
            let rethrow = real("_ZSt17rethrow_exceptionSt13exception_ptr");
            if rethrow != 0 {
                let mut copy_exc: *mut c_void = std::ptr::null_mut();
                let copy_ctor = real("_ZNSt13exception_ptrC1ERKS_");
                if copy_ctor != 0 {
                    let cc: extern "C" fn(*mut *mut c_void, *const *mut c_void) = std::mem::transmute(copy_ctor);
                    cc(&mut copy_exc, &(*st).exception);
                } else {
                    copy_exc = exc;
                }
                let f: extern "C" fn(*mut *mut c_void) = std::mem::transmute(rethrow);
                f(&mut copy_exc);
            }
        }
    }
}
extern "C" fn future_void_ctor(this: *mut *mut DarwinAssocSubState, st: *mut DarwinAssocSubState) {
    if this.is_null() { return; }
    unsafe {
        *this = st;
        if !st.is_null() {
            assoc_lock(st);
            (*st).state |= ASSOC_FUTURE_ATTACHED;
            assoc_add_shared(st);
            assoc_unlock(st);
        }
    }
}
extern "C" fn future_void_dtor(this: *mut *mut DarwinAssocSubState) {
    if this.is_null() { return; }
    unsafe {
        let st = *this;
        *this = std::ptr::null_mut();
        if !st.is_null() {
            assoc_release_shared(st);
        }
    }
}
extern "C" fn future_void_get(this: *mut *mut DarwinAssocSubState) {
    if this.is_null() { return; }
    unsafe {
        let st = *this;
        *this = std::ptr::null_mut();
        if !st.is_null() {
            assoc_copy(st);
            assoc_release_shared(st);
        }
    }
}
extern "C" fn promise_void_ctor(this: *mut *mut DarwinAssocSubState) {
    if this.is_null() { return; }
    let op_new = real("_Znwm");
    let st = if op_new != 0 {
        let f: extern "C" fn(usize) -> *mut DarwinAssocSubState = unsafe { std::mem::transmute(op_new) };
        f(std::mem::size_of::<DarwinAssocSubState>())
    } else {
        std::ptr::null_mut()
    };
    if !st.is_null() {
        unsafe {
            std::ptr::write_bytes(st, 0, 1);
            (*st).vptr = darwin_assoc_vtable_ptr();
        }
    }
    unsafe { *this = st };
}
extern "C" fn promise_void_dtor(this: *mut *mut DarwinAssocSubState) {
    if this.is_null() { return; }
    unsafe {
        let st = *this;
        *this = std::ptr::null_mut();
        if !st.is_null() {
            if ((*st).state & (ASSOC_CONSTRUCTED | ASSOC_READY)) == 0
                && (*st).shared_owners.load(std::sync::atomic::Ordering::Acquire) > 0
            {
                assoc_make_ready(st);
            }
            assoc_release_shared(st);
        }
    }
}
extern "C" fn promise_void_get_future(sret: *mut *mut DarwinAssocSubState, this: *const *mut DarwinAssocSubState) -> *mut *mut DarwinAssocSubState {
    if !sret.is_null() {
        let st = if this.is_null() { std::ptr::null_mut() } else { unsafe { *this } };
        future_void_ctor(sret, st);
    }
    sret
}
extern "C" fn promise_void_set_value(this: *const *mut DarwinAssocSubState) {
    if this.is_null() { return; }
    let st = unsafe { *this };
    assoc_set_value(st);
}
extern "C" fn promise_void_set_exception(this: *const *mut DarwinAssocSubState, exc: *const c_void) {
    if this.is_null() { return; }
    let st = unsafe { *this };
    assoc_set_exception(st, exc);
}

// ---- std::fpos<mbstate_t>: macOS mbstate_t is 128 bytes (fpos = 136, passed and
// returned in memory); Linux's is 8 bytes (fpos = 16, passed and returned in two
// registers). The mangled names are identical, so translate at the boundary.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct MacFpos {
    st: [u8; 128],
    off: i64,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct LinuxFpos {
    st: [u8; 8],
    off: i64,
}
fn to_linux(p: &MacFpos) -> LinuxFpos {
    let mut st = [0u8; 8];
    st.copy_from_slice(&p.st[..8]);
    LinuxFpos { st, off: p.off }
}

static LIBCXX_RANGES: OnceLock<Vec<(u64, u64)>> = OnceLock::new();
fn is_libcxx_caller(ret_addr: u64) -> bool {
    let ranges = LIBCXX_RANGES.get_or_init(|| {
        let _ = libs();
        let Ok(maps) = std::fs::read_to_string("/proc/self/maps") else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for line in maps.lines() {
            if !line.contains("libc++.so") && !line.contains("libc++abi.so") {
                continue;
            }
            let Some(range) = line.split_whitespace().next() else { continue };
            let Some((lo, hi)) = range.split_once('-') else { continue };
            if let (Ok(a), Ok(b)) = (u64::from_str_radix(lo, 16), u64::from_str_radix(hi, 16)) {
                out.push((a, b));
            }
        }
        out
    });
    ranges.iter().any(|&(lo, hi)| ret_addr >= lo && ret_addr < hi)
}

unsafe fn write_mac_fpos(dst: *mut MacFpos, l: LinuxFpos) {
    let mut m = MacFpos { st: [0u8; 128], off: l.off };
    m.st[..8].copy_from_slice(&l.st);
    dst.write(m);
}

#[repr(C)]
struct PatchedVtable {
    slots: [u64; 16],
    orig_seekoff: u64,
    orig_seekpos: u64,
}

fn clone_vtable(sym: &str, new_seekoff: u64, new_seekpos: u64) -> &'static PatchedVtable {
    let orig = real(sym) as *const u64;
    let mut slots = [0u64; 16];
    let mut orig_seekoff = 0u64;
    let mut orig_seekpos = 0u64;
    if !orig.is_null() {
        unsafe {
            std::ptr::copy_nonoverlapping(orig, slots.as_mut_ptr(), 16);
        }
        orig_seekoff = slots[6];
        orig_seekpos = slots[7];
        slots[6] = new_seekoff;
        slots[7] = new_seekpos;
    }
    Box::leak(Box::new(PatchedVtable { slots, orig_seekoff, orig_seekpos }))
}

std::thread_local! {
    static IN_LIBCXX_WRAPPER: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

struct LibcxxWrapperGuard;
impl LibcxxWrapperGuard {
    fn enter() -> Self {
        IN_LIBCXX_WRAPPER.with(|c| c.set(c.get() + 1));
        Self
    }
}
impl Drop for LibcxxWrapperGuard {
    fn drop(&mut self) {
        IN_LIBCXX_WRAPPER.with(|c| c.set(c.get().saturating_sub(1)));
    }
}

macro_rules! streambuf_vtable_family {
    (
        $vt_static:ident, $vt_fn:ident, $vt_sym:expr,
        $soff_asm:ident, $soff_impl:ident,
        $spos_asm:ident, $spos_impl:ident
    ) => {
        static $vt_static: OnceLock<&'static PatchedVtable> = OnceLock::new();
        fn $vt_fn() -> &'static PatchedVtable {
            $vt_static.get_or_init(|| clone_vtable($vt_sym, $soff_asm as *const () as u64, $spos_asm as *const () as u64))
        }
        extern "C" {
            fn $soff_asm();
            fn $spos_asm();
        }
        #[unsafe(no_mangle)]
        extern "C" fn $soff_impl(a0: u64, a1: u64, a2: u64, a3: u64, a4: u64, ret_addr: u64) -> LinuxFpos {
            let orig = $vt_fn().orig_seekoff;
            if orig == 0 {
                return LinuxFpos { st: [0; 8], off: -1 };
            }
            let f: extern "C" fn(*mut c_void, i64, u32, u32) -> LinuxFpos = unsafe { std::mem::transmute(orig) };
            let in_wrap = IN_LIBCXX_WRAPPER.with(|c| c.get() > 0);
            let _g = LibcxxWrapperGuard::enter();
            if in_wrap || is_libcxx_caller(ret_addr) {
                f(a0 as *mut c_void, a1 as i64, a2 as u32, a3 as u32)
            } else {
                let l = f(a1 as *mut c_void, a2 as i64, a3 as u32, a4 as u32);
                unsafe { write_mac_fpos(a0 as *mut MacFpos, l) };
                LinuxFpos { st: a0.to_ne_bytes(), off: 0 }
            }
        }
        #[unsafe(no_mangle)]
        extern "C" fn $spos_impl(
            a0: u64,
            a1: u64,
            a2: u64,
            a3: u64,
            sp_ptr: *const MacFpos,
            ret_addr: u64,
        ) -> LinuxFpos {
            let orig = $vt_fn().orig_seekpos;
            if orig == 0 {
                return LinuxFpos { st: [0; 8], off: -1 };
            }
            let f: extern "C" fn(*mut c_void, LinuxFpos, u32) -> LinuxFpos = unsafe { std::mem::transmute(orig) };
            let in_wrap = IN_LIBCXX_WRAPPER.with(|c| c.get() > 0);
            let _g = LibcxxWrapperGuard::enter();
            if in_wrap || is_libcxx_caller(ret_addr) {
                let sp = LinuxFpos { st: a1.to_ne_bytes(), off: a2 as i64 };
                f(a0 as *mut c_void, sp, a3 as u32)
            } else {
                let sp = unsafe { to_linux(&*sp_ptr) };
                let l = f(a1 as *mut c_void, sp, a2 as u32);
                unsafe { write_mac_fpos(a0 as *mut MacFpos, l) };
                LinuxFpos { st: a0.to_ne_bytes(), off: 0 }
            }
        }
        std::arch::global_asm!(
            concat!(".global ", stringify!($soff_asm)),
            concat!(stringify!($soff_asm), ":"),
            "mov r9, [rsp]",
            concat!("jmp ", stringify!($soff_impl)),
            concat!(".global ", stringify!($spos_asm)),
            concat!(stringify!($spos_asm), ":"),
            "lea r8, [rsp + 8]",
            "mov r9, [rsp]",
            concat!("jmp ", stringify!($spos_impl)),
        );
    };
}

streambuf_vtable_family!(
    VT_FILEBUF_C_CELL, vt_filebuf_c, "_ZTVNSt3__113basic_filebufIcNS_11char_traitsIcEEEE",
    obuntu_seekoff_filebuf_c, obuntu_seekoff_filebuf_c_impl,
    obuntu_seekpos_filebuf_c, obuntu_seekpos_filebuf_c_impl
);
streambuf_vtable_family!(
    VT_STREAMBUF_C_CELL, vt_streambuf_c, "_ZTVNSt3__115basic_streambufIcNS_11char_traitsIcEEEE",
    obuntu_seekoff_streambuf_c, obuntu_seekoff_streambuf_c_impl,
    obuntu_seekpos_streambuf_c, obuntu_seekpos_streambuf_c_impl
);
streambuf_vtable_family!(
    VT_STREAMBUF_W_CELL, vt_streambuf_w, "_ZTVNSt3__115basic_streambufIwNS_11char_traitsIwEEEE",
    obuntu_seekoff_streambuf_w, obuntu_seekoff_streambuf_w_impl,
    obuntu_seekpos_streambuf_w, obuntu_seekpos_streambuf_w_impl
);
streambuf_vtable_family!(
    VT_STRINGBUF_C_CELL, vt_stringbuf_c, "_ZTVNSt3__115basic_stringbufIcNS_11char_traitsIcEENS_9allocatorIcEEEE",
    obuntu_seekoff_stringbuf_c, obuntu_seekoff_stringbuf_c_impl,
    obuntu_seekpos_stringbuf_c, obuntu_seekpos_stringbuf_c_impl
);

extern "C" fn filebuf_c_ctor(this: *mut c_void) -> *mut c_void {
    let f: extern "C" fn(*mut c_void) -> *mut c_void =
        unsafe { std::mem::transmute(real("_ZNSt3__113basic_filebufIcNS_11char_traitsIcEEEC1Ev")) };
    let r = f(this);
    unsafe { *(this as *mut u64) = vt_filebuf_c().slots.as_ptr().add(2) as u64 };
    r
}
extern "C" fn filebuf_c_move_ctor(this: *mut c_void, rhs: *mut c_void) -> *mut c_void {
    let f: extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
        unsafe { std::mem::transmute(real("_ZNSt3__113basic_filebufIcNS_11char_traitsIcEEEC1EOS3_")) };
    let r = f(this, rhs);
    unsafe { *(this as *mut u64) = vt_filebuf_c().slots.as_ptr().add(2) as u64 };
    r
}
extern "C" fn streambuf_c_ctor(this: *mut c_void) -> *mut c_void {
    let f: extern "C" fn(*mut c_void) -> *mut c_void =
        unsafe { std::mem::transmute(real("_ZNSt3__115basic_streambufIcNS_11char_traitsIcEEEC1Ev")) };
    let r = f(this);
    unsafe { *(this as *mut u64) = vt_streambuf_c().slots.as_ptr().add(2) as u64 };
    r
}
extern "C" fn streambuf_c_copy_ctor(this: *mut c_void, rhs: *mut c_void) -> *mut c_void {
    let f: extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
        unsafe { std::mem::transmute(real("_ZNSt3__115basic_streambufIcNS_11char_traitsIcEEEC1ERKS3_")) };
    let r = f(this, rhs);
    unsafe { *(this as *mut u64) = vt_streambuf_c().slots.as_ptr().add(2) as u64 };
    r
}
extern "C" fn streambuf_w_ctor(this: *mut c_void) -> *mut c_void {
    let f: extern "C" fn(*mut c_void) -> *mut c_void =
        unsafe { std::mem::transmute(real("_ZNSt3__115basic_streambufIwNS_11char_traitsIwEEEC1Ev")) };
    let r = f(this);
    unsafe { *(this as *mut u64) = vt_streambuf_w().slots.as_ptr().add(2) as u64 };
    r
}
extern "C" fn streambuf_w_copy_ctor(this: *mut c_void, rhs: *mut c_void) -> *mut c_void {
    let f: extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
        unsafe { std::mem::transmute(real("_ZNSt3__115basic_streambufIwNS_11char_traitsIwEEEC1ERKS3_")) };
    let r = f(this, rhs);
    unsafe { *(this as *mut u64) = vt_streambuf_w().slots.as_ptr().add(2) as u64 };
    r
}
extern "C" fn stringbuf_c_move_ctor(this: *mut c_void, rhs: *mut c_void) -> *mut c_void {
    let f: extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
        unsafe { std::mem::transmute(real("_ZNSt3__115basic_stringbufIcNS_11char_traitsIcEENS_9allocatorIcEEEC1EOS5_")) };
    let r = f(this, rhs);
    unsafe { *(this as *mut u64) = vt_stringbuf_c().slots.as_ptr().add(2) as u64 };
    r
}
extern "C" fn pubseekoff_c_mac(ret: *mut MacFpos, this: *mut c_void, off: i64, way: u32, which: u32) -> *mut MacFpos {
    let f: extern "C" fn(*mut c_void, i64, u32, u32) -> LinuxFpos =
        unsafe { std::mem::transmute(real("_ZNSt3__115basic_streambufIcNS_11char_traitsIcEEE10pubseekoffExNS_8ios_base7seekdirEj")) };
    unsafe { write_mac_fpos(ret, f(this, off, way, which)) };
    ret
}
extern "C" fn pubseekpos_c_mac(ret: *mut MacFpos, this: *mut c_void, sp: MacFpos, which: u32) -> *mut MacFpos {
    let f: extern "C" fn(*mut c_void, LinuxFpos, u32) -> LinuxFpos =
        unsafe { std::mem::transmute(real("_ZNSt3__115basic_streambufIcNS_11char_traitsIcEEE10pubseekposENS_4fposI11__mbstate_tEEj")) };
    unsafe { write_mac_fpos(ret, f(this, to_linux(&sp), which)) };
    ret
}
extern "C" fn pubseekoff_w_mac(ret: *mut MacFpos, this: *mut c_void, off: i64, way: u32, which: u32) -> *mut MacFpos {
    let f: extern "C" fn(*mut c_void, i64, u32, u32) -> LinuxFpos =
        unsafe { std::mem::transmute(real("_ZNSt3__115basic_streambufIwNS_11char_traitsIwEEE10pubseekoffExNS_8ios_base7seekdirEj")) };
    unsafe { write_mac_fpos(ret, f(this, off, way, which)) };
    ret
}
extern "C" fn pubseekpos_w_mac(ret: *mut MacFpos, this: *mut c_void, sp: MacFpos, which: u32) -> *mut MacFpos {
    let f: extern "C" fn(*mut c_void, LinuxFpos, u32) -> LinuxFpos =
        unsafe { std::mem::transmute(real("_ZNSt3__115basic_streambufIwNS_11char_traitsIwEEE10pubseekposENS_4fposI11__mbstate_tEEj")) };
    unsafe { write_mac_fpos(ret, f(this, to_linux(&sp), which)) };
    ret
}
macro_rules! fpos_wrappers {
    ($seek:ident, $seek_sym:expr, $tell:ident, $tell_sym:expr) => {
        /// seekg/seekp(pos_type): returns the stream (this).
        extern "C" fn $seek(this: *mut c_void, pos: MacFpos) -> *mut c_void {
            let f: extern "C" fn(*mut c_void, LinuxFpos) -> *mut c_void = unsafe { std::mem::transmute(real($seek_sym)) };
            f(this, to_linux(&pos))
        }
        /// tellg/tellp(): macOS returns the 136-byte fpos through a hidden pointer.
        extern "C" fn $tell(ret: *mut MacFpos, this: *mut c_void) -> *mut MacFpos {
            let f: extern "C" fn(*mut c_void) -> LinuxFpos = unsafe { std::mem::transmute(real($tell_sym)) };
            let l = f(this);
            let mut m = MacFpos { st: [0u8; 128], off: l.off };
            m.st[..8].copy_from_slice(&l.st);
            unsafe { ret.write(m) };
            ret
        }
    };
}
fpos_wrappers!(seekg_c, "_ZNSt3__113basic_istreamIcNS_11char_traitsIcEEE5seekgENS_4fposI11__mbstate_tEE",
               tellg_c, "_ZNSt3__113basic_istreamIcNS_11char_traitsIcEEE5tellgEv");
fpos_wrappers!(seekp_c, "_ZNSt3__113basic_ostreamIcNS_11char_traitsIcEEE5seekpENS_4fposI11__mbstate_tEE",
               tellp_c, "_ZNSt3__113basic_ostreamIcNS_11char_traitsIcEEE5tellpEv");
fpos_wrappers!(seekg_w, "_ZNSt3__113basic_istreamIwNS_11char_traitsIwEEE5seekgENS_4fposI11__mbstate_tEE",
               tellg_w, "_ZNSt3__113basic_istreamIwNS_11char_traitsIwEEE5tellgEv");
fpos_wrappers!(seekp_w, "_ZNSt3__113basic_ostreamIwNS_11char_traitsIwEEE5seekpENS_4fposI11__mbstate_tEE",
               tellp_w, "_ZNSt3__113basic_ostreamIwNS_11char_traitsIwEEE5tellpEv");

fn fpos_wrapper(c: &str) -> Option<u64> {
    let a: u64 = match c {
        "_ZNSt3__113basic_istreamIcNS_11char_traitsIcEEE5seekgENS_4fposI11__mbstate_tEE" => istream_seekg_fpos as *const () as u64,
        "_ZNSt3__113basic_istreamIcNS_11char_traitsIcEEE5seekgExNS_8ios_base7seekdirE" => istream_seekg_off as *const () as u64,
        "_ZNSt3__113basic_istreamIcNS_11char_traitsIcEEE5tellgEv" => istream_tellg as *const () as u64,
        "_ZNSt3__113basic_ostreamIcNS_11char_traitsIcEEE5seekpENS_4fposI11__mbstate_tEE" => ostream_seekp_fpos as *const () as u64,
        "_ZNSt3__113basic_ostreamIcNS_11char_traitsIcEEE5seekpExNS_8ios_base7seekdirE" => ostream_seekp_off as *const () as u64,
        "_ZNSt3__113basic_ostreamIcNS_11char_traitsIcEEE5tellpEv" => ostream_tellp as *const () as u64,
        "_ZNSt3__113basic_istreamIwNS_11char_traitsIwEEE5seekgENS_4fposI11__mbstate_tEE" => seekg_w as *const () as u64,
        "_ZNSt3__113basic_istreamIwNS_11char_traitsIwEEE5tellgEv" => tellg_w as *const () as u64,
        "_ZNSt3__113basic_ostreamIwNS_11char_traitsIwEEE5seekpENS_4fposI11__mbstate_tEE" => seekp_w as *const () as u64,
        "_ZNSt3__113basic_ostreamIwNS_11char_traitsIwEEE5tellpEv" => tellp_w as *const () as u64,
        "_ZTVNSt3__113basic_filebufIcNS_11char_traitsIcEEEE" => vt_filebuf_c().slots.as_ptr() as u64,
        "_ZTVNSt3__115basic_streambufIcNS_11char_traitsIcEEEE" => vt_streambuf_c().slots.as_ptr() as u64,
        "_ZTVNSt3__115basic_streambufIwNS_11char_traitsIwEEEE" => vt_streambuf_w().slots.as_ptr() as u64,
        "_ZTVNSt3__115basic_stringbufIcNS_11char_traitsIcEENS_9allocatorIcEEEE" => vt_stringbuf_c().slots.as_ptr() as u64,
        "_ZNSt3__113basic_filebufIcNS_11char_traitsIcEEEC1Ev" | "_ZNSt3__113basic_filebufIcNS_11char_traitsIcEEEC2Ev" => {
            filebuf_c_ctor as *const () as u64
        }
        "_ZNSt3__113basic_filebufIcNS_11char_traitsIcEEEC1EOS3_" | "_ZNSt3__113basic_filebufIcNS_11char_traitsIcEEEC2EOS3_" => {
            filebuf_c_move_ctor as *const () as u64
        }
        "_ZNSt3__115basic_streambufIcNS_11char_traitsIcEEEC1Ev" | "_ZNSt3__115basic_streambufIcNS_11char_traitsIcEEEC2Ev" => {
            streambuf_c_ctor as *const () as u64
        }
        "_ZNSt3__115basic_streambufIcNS_11char_traitsIcEEEC1ERKS3_" | "_ZNSt3__115basic_streambufIcNS_11char_traitsIcEEEC2ERKS3_" => {
            streambuf_c_copy_ctor as *const () as u64
        }
        "_ZNSt3__115basic_streambufIwNS_11char_traitsIwEEEC1Ev" | "_ZNSt3__115basic_streambufIwNS_11char_traitsIwEEEC2Ev" => {
            streambuf_w_ctor as *const () as u64
        }
        "_ZNSt3__115basic_streambufIwNS_11char_traitsIwEEEC1ERKS3_" | "_ZNSt3__115basic_streambufIwNS_11char_traitsIwEEEC2ERKS3_" => {
            streambuf_w_copy_ctor as *const () as u64
        }
        "_ZNSt3__115basic_stringbufIcNS_11char_traitsIcEENS_9allocatorIcEEEC1EOS5_"
        | "_ZNSt3__115basic_stringbufIcNS_11char_traitsIcEENS_9allocatorIcEEEC2EOS5_" => {
            stringbuf_c_move_ctor as *const () as u64
        }
        "_ZNSt3__113basic_filebufIcNS_11char_traitsIcEEE7seekoffExNS_8ios_base7seekdirEj" => {
            let _ = vt_filebuf_c();
            obuntu_seekoff_filebuf_c as *const () as u64
        }
        "_ZNSt3__113basic_filebufIcNS_11char_traitsIcEEE7seekposENS_4fposI11__mbstate_tEEj" => {
            let _ = vt_filebuf_c();
            obuntu_seekpos_filebuf_c as *const () as u64
        }
        "_ZNSt3__115basic_streambufIcNS_11char_traitsIcEEE7seekoffExNS_8ios_base7seekdirEj" => {
            let _ = vt_streambuf_c();
            obuntu_seekoff_streambuf_c as *const () as u64
        }
        "_ZNSt3__115basic_streambufIcNS_11char_traitsIcEEE7seekposENS_4fposI11__mbstate_tEEj" => {
            let _ = vt_streambuf_c();
            obuntu_seekpos_streambuf_c as *const () as u64
        }
        "_ZNSt3__115basic_streambufIwNS_11char_traitsIwEEE7seekoffExNS_8ios_base7seekdirEj" => {
            let _ = vt_streambuf_w();
            obuntu_seekoff_streambuf_w as *const () as u64
        }
        "_ZNSt3__115basic_streambufIwNS_11char_traitsIwEEE7seekposENS_4fposI11__mbstate_tEEj" => {
            let _ = vt_streambuf_w();
            obuntu_seekpos_streambuf_w as *const () as u64
        }
        "_ZNSt3__115basic_stringbufIcNS_11char_traitsIcEENS_9allocatorIcEEE7seekoffExNS_8ios_base7seekdirEj" => {
            let _ = vt_stringbuf_c();
            obuntu_seekoff_stringbuf_c as *const () as u64
        }
        "_ZNSt3__115basic_streambufIcNS_11char_traitsIcEEE10pubseekoffExNS_8ios_base7seekdirEj" => {
            pubseekoff_c_mac as *const () as u64
        }
        "_ZNSt3__115basic_streambufIcNS_11char_traitsIcEEE10pubseekposENS_4fposI11__mbstate_tEEj" => {
            pubseekpos_c_mac as *const () as u64
        }
        "_ZNSt3__115basic_streambufIwNS_11char_traitsIwEEE10pubseekoffExNS_8ios_base7seekdirEj" => {
            pubseekoff_w_mac as *const () as u64
        }
        "_ZNSt3__115basic_streambufIwNS_11char_traitsIwEEE10pubseekposENS_4fposI11__mbstate_tEEj" => {
            pubseekpos_w_mac as *const () as u64
        }
        _ => return None,
    };
    Some(a)
}

/// `std::filesystem::status`, which finds an app's own files whatever their case. Its
/// result has a destructor, so it is returned through `out`; its first byte is the type.
extern "C" fn fs_status(out: *mut i8, path: *const u64, ec: *mut c_void) -> *mut i8 {
    let f: extern "C" fn(*mut i8, *const u64, *mut c_void) -> *mut i8 =
        unsafe { std::mem::transmute(real("_ZNSt3__14__fs10filesystem8__statusERKNS1_4pathEPNS_10error_codeE")) };
    f(out, path, ec);
    const NOT_FOUND: i8 = -1;
    if unsafe { *out } != NOT_FOUND || path.is_null() {
        return out;
    }
    // A path is one std::string: short ones are stored in place, long ones by pointer.
    let long = unsafe { *path } & 1 != 0;
    let text = if long { unsafe { *path.add(2) as *const c_char } } else { unsafe { (path as *const c_char).add(1) } };
    if let Some(found) = crate::frameworks::libc_shim::bundle_case(text) {
        let n = found.as_bytes().len() as u64;
        let other = [(n + 2) & !1 | 1, n, found.as_ptr() as u64];
        f(out, other.as_ptr(), ec);
    }
    out
}

fn sync_wrapper(c: &str) -> Option<u64> {
    let a = match c {
        "_ZNSt3__14__fs10filesystem8__statusERKNS1_4pathEPNS_10error_codeE" => fs_status as *const () as u64,
        "_ZNSt3__15mutex4lockEv" => mutex_lock as *const () as u64,
        "_ZNSt3__15mutex8try_lockEv" => mutex_try_lock as *const () as u64,
        "_ZNSt3__15mutex6unlockEv" => mutex_unlock as *const () as u64,
        "_ZNSt3__15mutexD1Ev" | "_ZNSt3__15mutexD2Ev" => mutex_dtor as *const () as u64,
        "_ZNSt3__118condition_variable10notify_oneEv" => cv_notify_one as *const () as u64,
        "_ZNSt3__118condition_variable10notify_allEv" => cv_notify_all as *const () as u64,
        "_ZNSt3__118condition_variable4waitERNS_11unique_lockINS_5mutexEEE" => cv_wait as *const () as u64,
        x if x.starts_with("_ZNSt3__118condition_variable15__do_timed_wait") => {
            if x.contains("system_clock") { cv_wait_until as *const () as u64 } else { return None }
        }
        "_ZNSt3__117__assoc_sub_state16__on_zero_sharedEv" => assoc_on_zero_shared as *const () as u64,
        "_ZNSt3__117__assoc_sub_state12__make_readyEv" => assoc_make_ready as *const () as u64,
        "_ZNSt3__117__assoc_sub_state9set_valueEv"
        | "_ZNSt3__117__assoc_sub_state24set_value_at_thread_exitEv" => assoc_set_value as *const () as u64,
        "_ZNSt3__117__assoc_sub_state13set_exceptionESt13exception_ptr"
        | "_ZNSt3__117__assoc_sub_state28set_exception_at_thread_exitESt13exception_ptr" => assoc_set_exception as *const () as u64,
        "_ZNSt3__117__assoc_sub_state10__sub_waitERNS_11unique_lockINS_5mutexEEE" => assoc_sub_wait as *const () as u64,
        "_ZNSt3__117__assoc_sub_state4waitEv" => assoc_wait as *const () as u64,
        "_ZNSt3__117__assoc_sub_state4copyEv" => assoc_copy as *const () as u64,
        "_ZNSt3__117__assoc_sub_state9__executeEv" => assoc_execute as *const () as u64,
        "_ZNSt3__16futureIvEC1EPNS_17__assoc_sub_stateE"
        | "_ZNSt3__16futureIvEC2EPNS_17__assoc_sub_stateE" => future_void_ctor as *const () as u64,
        "_ZNSt3__16futureIvED1Ev" | "_ZNSt3__16futureIvED2Ev" => future_void_dtor as *const () as u64,
        "_ZNSt3__16futureIvE3getEv" => future_void_get as *const () as u64,
        "_ZNSt3__17promiseIvEC1Ev" | "_ZNSt3__17promiseIvEC2Ev" => promise_void_ctor as *const () as u64,
        "_ZNSt3__17promiseIvED1Ev" | "_ZNSt3__17promiseIvED2Ev" => promise_void_dtor as *const () as u64,
        "_ZNSt3__17promiseIvE10get_futureEv" => promise_void_get_future as *const () as u64,
        "_ZNSt3__17promiseIvE9set_valueEv"
        | "_ZNSt3__17promiseIvE24set_value_at_thread_exitEv" => promise_void_set_value as *const () as u64,
        "_ZNSt3__17promiseIvE13set_exceptionESt13exception_ptr"
        | "_ZNSt3__17promiseIvE28set_exception_at_thread_exitESt13exception_ptr" => promise_void_set_exception as *const () as u64,
        "_ZTVNSt3__117__assoc_sub_stateE" => unsafe { darwin_assoc_vtable_ptr().sub(2) as u64 },
        _ => return None,
    };
    Some(a)
}

extern "C" {
    fn syscall(n: i64, ...) -> i64;
    fn newlocale(mask: c_int, name: *const c_char, base: *mut c_void) -> *mut c_void;
    fn freelocale(loc: *mut c_void);
}

fn map_locale_cstr(name: *const c_char) -> *const c_char {
    if name.is_null() {
        return name;
    }
    let test = unsafe { newlocale(0x1fbf, name, std::ptr::null_mut()) }; // LC_ALL_MASK on Linux
    if !test.is_null() {
        unsafe { freelocale(test) };
        return name;
    }
    let s = unsafe { std::ffi::CStr::from_ptr(name).to_string_lossy() };
    if s.contains("UTF-8") || s.contains("utf8") || s.contains("UTF8") {
        let c_utf8 = b"C.UTF-8\0".as_ptr() as *const c_char;
        let t2 = unsafe { newlocale(0x1fbf, c_utf8, std::ptr::null_mut()) };
        if !t2.is_null() {
            unsafe { freelocale(t2) };
            return c_utf8;
        }
    }
    b"C\0".as_ptr() as *const c_char
}

fn lookup_real(sym: &str) -> u64 {
    let Ok(c) = CString::new(sym) else { return 0 };
    libs().iter().find_map(|&h| {
        let a = unsafe { dlsym(h as *mut c_void, c.as_ptr()) } as u64;
        (a != 0).then_some(a)
    }).unwrap_or(0)
}

extern "C" fn locale_ctor_cstr(this: *mut c_void, name: *const c_char) -> *mut c_void {
    let real = lookup_real("_ZNSt3__16localeC1EPKc");
    if real == 0 { return this; }
    let f: extern "C" fn(*mut c_void, *const c_char) -> *mut c_void = unsafe { std::mem::transmute(real) };
    f(this, map_locale_cstr(name))
}
extern "C" fn collate_byname_cstr(this: *mut c_void, name: *const c_char, refs: usize) -> *mut c_void {
    let real = lookup_real("_ZNSt3__114collate_bynameIcEC1EPKcm");
    if real == 0 { return this; }
    let f: extern "C" fn(*mut c_void, *const c_char, usize) -> *mut c_void = unsafe { std::mem::transmute(real) };
    f(this, map_locale_cstr(name), refs)
}
#[repr(C)]
#[repr(C)]
struct DarwinCtypeChar {
    vptr: usize,
    shared_owners: isize,
    tab: *const u32,
    del: bool,
}
unsafe impl Sync for DarwinCtypeChar {}
unsafe impl Send for DarwinCtypeChar {}

fn real_ctype_char_id() -> usize {
    static ID: OnceLock<usize> = OnceLock::new();
    *ID.get_or_init(|| lookup_real("_ZNSt3__15ctypeIcE2idE") as usize)
}

fn real_linux_classic_table() -> usize {
    static TAB: OnceLock<usize> = OnceLock::new();
    *TAB.get_or_init(|| {
        let f = lookup_real("_ZNSt3__15ctypeIcE13classic_tableEv");
        if f == 0 { return 0; }
        let func: extern "C" fn() -> *const c_void = unsafe { std::mem::transmute(f) };
        func() as usize
    })
}

fn darwin_ctype_char_singleton(vptr: usize) -> *const c_void {
    static FACET: OnceLock<Box<DarwinCtypeChar>> = OnceLock::new();
    let f = FACET.get_or_init(|| {
        Box::new(DarwinCtypeChar {
            vptr,
            shared_owners: 1_000_000,
            tab: super::libc_shim::darwin_ctype_table(),
            del: false,
        })
    });
    (&**f as *const DarwinCtypeChar) as *const c_void
}

extern "C" fn ctype_classic_table() -> *const c_void {
    super::libc_shim::darwin_ctype_table() as *const c_void
}

extern "C" fn ctype_char_ctor(this: *mut c_void, tab: *const u32, del: bool, refs: usize) -> *mut c_void {
    let real = lookup_real("_ZNSt3__15ctypeIcEC1EPKtbm");
    if real != 0 {
        let f: extern "C" fn(*mut c_void, *const u16, bool, usize) -> *mut c_void = unsafe { std::mem::transmute(real) };
        f(this, std::ptr::null(), false, refs);
    }
    if !this.is_null() {
        let out_tab = if tab.is_null() { super::libc_shim::darwin_ctype_table() } else { tab };
        let out_del = !tab.is_null() && del;
        unsafe {
            *(this.add(16) as *mut *const u32) = out_tab;
            *(this.add(24) as *mut u8) = out_del as u8;
        }
    }
    this
}

extern "C" fn ctype_byname_cstr(this: *mut c_void, name: *const c_char, refs: usize) -> *mut c_void {
    let real = lookup_real("_ZNSt3__112ctype_bynameIcEC1EPKcm");
    if real == 0 { return this; }
    let f: extern "C" fn(*mut c_void, *const c_char, usize) -> *mut c_void = unsafe { std::mem::transmute(real) };
    let r = f(this, map_locale_cstr(name), refs);
    if !this.is_null() {
        unsafe {
            *(this.add(16) as *mut *const u32) = super::libc_shim::darwin_ctype_table();
            *(this.add(24) as *mut u8) = 0;
        }
    }
    r
}

extern "C" fn locale_use_facet(this: *const c_void, id: *const c_void) -> *const c_void {
    let real = lookup_real("_ZNKSt3__16locale9use_facetERNS0_2idE");
    if real == 0 { return std::ptr::null(); }
    let f: extern "C" fn(*const c_void, *const c_void) -> *const c_void = unsafe { std::mem::transmute(real) };
    let facet = f(this, id);
    if (facet as usize) >= 0x1000 && (facet as usize) & 7 == 0 && (id as usize) == real_ctype_char_id() {
        let tab = unsafe { *(facet.add(16) as *const usize) };
        if tab == real_linux_classic_table() || tab == 0 {
            let vptr = unsafe { *(facet as *const usize) };
            return darwin_ctype_char_singleton(vptr);
        }
    }
    facet
}

fn mac_fpos_invalid() -> MacFpos {
    MacFpos { st: [0; 128], off: -1 }
}

fn mac_fpos_from_linux(l: LinuxFpos) -> MacFpos {
    let mut st = [0u8; 128];
    st[..8].copy_from_slice(&l.st);
    MacFpos { st, off: l.off }
}

unsafe fn stream_ios_base(stream: *mut c_void) -> *mut c_void {
    let vptr = *(stream as *const *const isize);
    let vbase_off = *vptr.offset(-3);
    (stream as *mut u8).offset(vbase_off) as *mut c_void
}

unsafe fn ios_rdbuf(ios: *mut c_void) -> *mut c_void {
    *((ios as *const u8).add(0x28) as *const *mut c_void)
}

unsafe fn ios_rdstate(ios: *mut c_void) -> u32 {
    *((ios as *const u8).add(0x20) as *const u32)
}

unsafe fn ios_clear(ios: *mut c_void, state: u32) {
    let f = lookup_real("_ZNSt3__18ios_base5clearEj");
    if f != 0 {
        let clear: extern "C" fn(*mut c_void, u32) = std::mem::transmute(f);
        clear(ios, state);
    }
}

unsafe fn is_mac_streambuf(sb: *mut c_void) -> bool {
    if sb.is_null() {
        return false;
    }
    let vptr = *(sb as *const u64);
    crate::loader::segment_prot(vptr).is_some()
}

extern "C" fn istream_tellg(this: *mut c_void) -> MacFpos {
    if this.is_null() {
        return mac_fpos_invalid();
    }
    unsafe {
        let ios = stream_ios_base(this);
        let sb = ios_rdbuf(ios);
        if is_mac_streambuf(sb) {
            if (ios_rdstate(ios) & 5) != 0 {
                return mac_fpos_invalid();
            }
            let vtbl = *(sb as *const *const usize);
            let seekoff: extern "C" fn(*mut c_void, i64, u32, u32) -> MacFpos =
                std::mem::transmute(*vtbl.add(4)); // +0x20
            return seekoff(sb, 0, 1, 8);
        }
        let real = lookup_real("_ZNSt3__113basic_istreamIcNS_11char_traitsIcEEE5tellgEv");
        if real == 0 {
            return mac_fpos_invalid();
        }
        let f: extern "C" fn(*mut c_void) -> LinuxFpos = std::mem::transmute(real);
        mac_fpos_from_linux(f(this))
    }
}

extern "C" fn istream_seekg_fpos(this: *mut c_void, pos: MacFpos) -> *mut c_void {
    if this.is_null() {
        return this;
    }
    unsafe {
        let ios = stream_ios_base(this);
        let sb = ios_rdbuf(ios);
        if is_mac_streambuf(sb) {
            let st = ios_rdstate(ios) & !2; // clear eofbit
            ios_clear(ios, st);
            if (ios_rdstate(ios) & 5) == 0 {
                let vtbl = *(sb as *const *const usize);
                let seekpos: extern "C" fn(*mut c_void, MacFpos, u32) -> MacFpos =
                    std::mem::transmute(*vtbl.add(5)); // +0x28
                let res = seekpos(sb, pos, 8);
                if res.off == -1 {
                    ios_clear(ios, ios_rdstate(ios) | 4);
                }
            }
            return this;
        }
        let real = lookup_real("_ZNSt3__113basic_istreamIcNS_11char_traitsIcEEE5seekgENS_4fposI11__mbstate_tEE");
        if real != 0 {
            let f: extern "C" fn(*mut c_void, LinuxFpos) -> *mut c_void = std::mem::transmute(real);
            return f(this, to_linux(&pos));
        }
        this
    }
}

extern "C" fn istream_seekg_off(this: *mut c_void, off: i64, dir: u32) -> *mut c_void {
    if this.is_null() {
        return this;
    }
    unsafe {
        let ios = stream_ios_base(this);
        let sb = ios_rdbuf(ios);
        if is_mac_streambuf(sb) {
            let st = ios_rdstate(ios) & !2;
            ios_clear(ios, st);
            if (ios_rdstate(ios) & 5) == 0 {
                let vtbl = *(sb as *const *const usize);
                let seekoff: extern "C" fn(*mut c_void, i64, u32, u32) -> MacFpos =
                    std::mem::transmute(*vtbl.add(4)); // +0x20
                let res = seekoff(sb, off, dir, 8);
                if res.off == -1 {
                    ios_clear(ios, ios_rdstate(ios) | 4);
                }
            }
            return this;
        }
        let real = lookup_real("_ZNSt3__113basic_istreamIcNS_11char_traitsIcEEE5seekgExNS_8ios_base7seekdirE");
        if real != 0 {
            let f: extern "C" fn(*mut c_void, i64, u32) -> *mut c_void = std::mem::transmute(real);
            return f(this, off, dir);
        }
        this
    }
}

extern "C" fn ostream_tellp(this: *mut c_void) -> MacFpos {
    if this.is_null() {
        return mac_fpos_invalid();
    }
    unsafe {
        let ios = stream_ios_base(this);
        let sb = ios_rdbuf(ios);
        if is_mac_streambuf(sb) {
            if (ios_rdstate(ios) & 5) != 0 {
                return mac_fpos_invalid();
            }
            let vtbl = *(sb as *const *const usize);
            let seekoff: extern "C" fn(*mut c_void, i64, u32, u32) -> MacFpos =
                std::mem::transmute(*vtbl.add(4)); // +0x20
            return seekoff(sb, 0, 1, 16);
        }
        let real = lookup_real("_ZNSt3__113basic_ostreamIcNS_11char_traitsIcEEE5tellpEv");
        if real == 0 {
            return mac_fpos_invalid();
        }
        let f: extern "C" fn(*mut c_void) -> LinuxFpos = std::mem::transmute(real);
        mac_fpos_from_linux(f(this))
    }
}

extern "C" fn ostream_seekp_fpos(this: *mut c_void, pos: MacFpos) -> *mut c_void {
    if this.is_null() {
        return this;
    }
    unsafe {
        let ios = stream_ios_base(this);
        let sb = ios_rdbuf(ios);
        if is_mac_streambuf(sb) {
            if (ios_rdstate(ios) & 5) == 0 {
                let vtbl = *(sb as *const *const usize);
                let seekpos: extern "C" fn(*mut c_void, MacFpos, u32) -> MacFpos =
                    std::mem::transmute(*vtbl.add(5)); // +0x28
                let res = seekpos(sb, pos, 16);
                if res.off == -1 {
                    ios_clear(ios, ios_rdstate(ios) | 4);
                }
            }
            return this;
        }
        let real = lookup_real("_ZNSt3__113basic_ostreamIcNS_11char_traitsIcEEE5seekpENS_4fposI11__mbstate_tEE");
        if real != 0 {
            let f: extern "C" fn(*mut c_void, LinuxFpos) -> *mut c_void = std::mem::transmute(real);
            return f(this, to_linux(&pos));
        }
        this
    }
}

extern "C" fn ostream_seekp_off(this: *mut c_void, off: i64, dir: u32) -> *mut c_void {
    if this.is_null() {
        return this;
    }
    unsafe {
        let ios = stream_ios_base(this);
        let sb = ios_rdbuf(ios);
        if is_mac_streambuf(sb) {
            if (ios_rdstate(ios) & 5) == 0 {
                let vtbl = *(sb as *const *const usize);
                let seekoff: extern "C" fn(*mut c_void, i64, u32, u32) -> MacFpos =
                    std::mem::transmute(*vtbl.add(4)); // +0x20
                let res = seekoff(sb, off, dir, 16);
                if res.off == -1 {
                    ios_clear(ios, ios_rdstate(ios) | 4);
                }
            }
            return this;
        }
        let real = lookup_real("_ZNSt3__113basic_ostreamIcNS_11char_traitsIcEEE5seekpExNS_8ios_base7seekdirE");
        if real != 0 {
            let f: extern "C" fn(*mut c_void, i64, u32) -> *mut c_void = std::mem::transmute(real);
            return f(this, off, dir);
        }
        this
    }
}

extern "C" fn streambuf_seekpos(this: *mut c_void, pos: MacFpos, which: u32) -> MacFpos {
    if this.is_null() {
        return mac_fpos_invalid();
    }
    let real = lookup_real("_ZNSt3__115basic_streambufIcNS_11char_traitsIcEEE7seekposENS_4fposI11__mbstate_tEEj");
    if real == 0 {
        return mac_fpos_invalid();
    }
    let f: extern "C" fn(*mut c_void, LinuxFpos, u32) -> LinuxFpos = unsafe { std::mem::transmute(real) };
    mac_fpos_from_linux(f(this, to_linux(&pos), which))
}

fn locale_wrapper(c: &str) -> Option<u64> {
    let a = match c {
        "_ZNSt3__16localeC1EPKc" | "_ZNSt3__16localeC2EPKc" => locale_ctor_cstr as *const () as u64,
        "_ZNSt3__114collate_bynameIcEC1EPKcm" | "_ZNSt3__114collate_bynameIcEC2EPKcm" => collate_byname_cstr as *const () as u64,
        "_ZNSt3__112ctype_bynameIcEC1EPKcm" | "_ZNSt3__112ctype_bynameIcEC2EPKcm" => ctype_byname_cstr as *const () as u64,
        "_ZNSt3__15ctypeIcE13classic_tableEv" => ctype_classic_table as *const () as u64,
        "_ZNSt3__15ctypeIcEC1EPKjbm" | "_ZNSt3__15ctypeIcEC2EPKjbm" => ctype_char_ctor as *const () as u64,
        "_ZNKSt3__16locale9use_facetERNS0_2idE" => locale_use_facet as *const () as u64,
        "_ZNSt3__113basic_istreamIcNS_11char_traitsIcEEE5tellgEv" => istream_tellg as *const () as u64,
        "_ZNSt3__113basic_istreamIcNS_11char_traitsIcEEE5seekgENS_4fposI11__mbstate_tEE" => istream_seekg_fpos as *const () as u64,
        "_ZNSt3__113basic_istreamIcNS_11char_traitsIcEEE5seekgExNS_8ios_base7seekdirE" => istream_seekg_off as *const () as u64,
        "_ZNSt3__113basic_ostreamIcNS_11char_traitsIcEEE5tellpEv" => ostream_tellp as *const () as u64,
        "_ZNSt3__113basic_ostreamIcNS_11char_traitsIcEEE5seekpENS_4fposI11__mbstate_tEE" => ostream_seekp_fpos as *const () as u64,
        "_ZNSt3__113basic_ostreamIcNS_11char_traitsIcEEE5seekpExNS_8ios_base7seekdirE" => ostream_seekp_off as *const () as u64,
        "_ZNSt3__115basic_streambufIcNS_11char_traitsIcEEE7seekposENS_4fposI11__mbstate_tEEj" => streambuf_seekpos as *const () as u64,
        _ => return None,
    };
    Some(a)
}
/// `__libcpp_atomic_wait(ptr, val)` blocks while the atomic still equals `val`.
extern "C" fn atomic_wait(ptr: *const i64, val: i64) {
    if ptr.is_null() {
        return;
    }
    let cur = if (ptr as usize) & 7 == 0 {
        unsafe { std::ptr::read_volatile(ptr) }
    } else if (ptr as usize) & 3 == 0 {
        unsafe { std::ptr::read_volatile(ptr as *const i32) as i64 }
    } else {
        unsafe { std::ptr::read_unaligned(ptr) }
    };
    if cur != val {
        return;
    }
    // FUTEX_WAIT on the low 32 bits, which is what libc++ does on Linux (requires 4-byte alignment).
    if (ptr as usize) & 3 == 0 {
        unsafe { syscall(202, ptr, 0i32, val as i32, 0usize, 0usize, 0i32) };
    } else {
        std::thread::yield_now();
    }
}

/// Base `std::basic_streambuf<wchar_t>::pbackfail(wint_t)` returns `WEOF` (-1) per C++ standard.
extern "C" fn wstreambuf_pbackfail(_this: *mut c_void, _c: i32) -> i32 {
    -1
}

pub fn resolve(mac_name: &str) -> Option<u64> {
    let c = mac_name.strip_prefix('_')?;
    if c == "_ZNSt3__115basic_streambufIwNS_11char_traitsIwEEE9pbackfailEi" {
        let name = CString::new(c).ok()?;
        if let Some(a) = libs().iter().find_map(|&h| {
            let a = unsafe { dlsym(h as *mut c_void, name.as_ptr()) } as u64;
            (a != 0).then_some(a)
        }) {
            return Some(a);
        }
        return Some(wstreambuf_pbackfail as u64);
    }
    if c == "_ZNSt3__120__libcpp_atomic_waitEPVKvx" {
        let name = CString::new(c).ok()?;
        if let Some(a) = libs().iter().find_map(|&h| {
            let a = unsafe { dlsym(h as *mut c_void, name.as_ptr()) } as u64;
            (a != 0).then_some(a)
        }) {
            return Some(a);
        }
        return Some(atomic_wait as u64);
    }
    if let Some(a) = sync_wrapper(c).or_else(|| fpos_wrapper(c)).or_else(|| locale_wrapper(c)) {
        return Some(a);
    }
    if !(c.starts_with("_Z") || CXXABI.contains(&c)) {
        return None;
    }
    let name = CString::new(c).ok()?;
    let addr = libs().iter().find_map(|&h| {
        let a = unsafe { dlsym(h as *mut c_void, name.as_ptr()) } as u64;
        (a != 0).then_some(a)
    })?;
    if c == "__cxa_throw" {
        return Some(crate::unwind_mac::wrap_cxa_throw(addr));
    }
    if c == "__cxa_rethrow" {
        return Some(crate::unwind_mac::wrap_cxa_rethrow(addr));
    }
    Some(addr)
}
