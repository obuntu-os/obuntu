//! Extended Darwin Mach kernel, malloc zone, sysctl MIB, GCD block, and system runtime symbols.

use std::ffi::{c_char, c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};

extern "C" {
    fn malloc_usable_size(ptr: *mut c_void) -> usize;
    fn pthread_atfork(
        prepare: Option<extern "C" fn()>,
        parent: Option<extern "C" fn()>,
        child: Option<extern "C" fn()>,
    ) -> c_int;
    fn clock_gettime(clk_id: c_int, tp: *mut c_void) -> c_int;
    fn rename(old: *const c_char, new: *const c_char) -> c_int;
    fn getrusage(who: c_int, usage: *mut [u64; 18]) -> c_int;
    fn syscall(num: i64, ...) -> i64;
}

#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

/// Exported global `mach_port_t mach_task_self_` data symbol.
pub static mut MACH_TASK_SELF_GLOBAL: u32 = 1;
/// Exported global `NDR_record_t NDR_record` data symbol (little-endian ASCII/IEEE754 MIG header).
#[repr(C, align(8))]
pub struct NdrRecord([u8; 8]);
pub static NDR_RECORD_GLOBAL: NdrRecord = NdrRecord([0, 0, 0, 0, 1, 0, 0, 0]);
pub static VM_PAGE_SIZE_GLOBAL: usize = 4096;
pub static VM_PAGE_MASK_GLOBAL: usize = 4095;
pub static VM_PAGE_SHIFT_GLOBAL: u32 = 12;

/// Exported global `int sys_nerr` data symbol.
pub static SYS_NERR_GLOBAL: c_int = 107;

/// Exported global `struct dispatch_queue_s _dispatch_main_q` data symbol.
#[repr(C, align(16))]
pub struct DispatchMainQueueStorage([u64; 16]);
pub static mut DISPATCH_MAIN_Q: DispatchMainQueueStorage = DispatchMainQueueStorage([0; 16]);

/// Minimal Apple Block ABI prefix (`struct Block_literal_1`).
#[repr(C)]
struct AppleBlock {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    invoke: Option<extern "C" fn(*mut c_void)>,
}

#[inline]
fn invoke_apple_block(block: *mut c_void) {
    if block.is_null() {
        return;
    }
    let b = unsafe { &*(block as *const AppleBlock) };
    if let Some(f) = b.invoke {
        f(block);
    }
}

pub extern "C" fn dispatch_once_block(predicate: *mut std::sync::atomic::AtomicI64, block: *mut c_void) {
    use std::sync::atomic::Ordering;
    if predicate.is_null() { return; }
    let cell = unsafe { &*predicate };
    loop {
        let v = cell.load(Ordering::Acquire);
        if v == -1 { return; }
        if v == 0 {
            if cell.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                invoke_apple_block(block);
                cell.store(-1, Ordering::Release);
                return;
            }
        } else {
            std::hint::spin_loop();
        }
    }
}

pub extern "C" fn dispatch_group_async_block(group: *mut c_void, queue: *mut c_void, block: *mut c_void) {
    if block.is_null() {
        return;
    }
    if !group.is_null() {
        let copied = crate::sync::dispatch_block_create(0, block);
        crate::sync::dispatch_group_enter(group);
        crate::sync::dispatch_retain(group);
        let ctx = Box::into_raw(Box::new((group as usize, copied as usize))) as *mut c_void;
        extern "C" fn run_group_block(ctx: *mut c_void) {
            let (grp, blk) = unsafe { *Box::from_raw(ctx as *mut (usize, usize)) };
            invoke_apple_block(blk as *mut c_void);
            crate::sync::block_release(blk as *mut c_void);
            crate::sync::dispatch_group_leave(grp as *mut c_void);
            crate::sync::dispatch_release(grp as *mut c_void);
        }
        crate::sync::dispatch_async_f(queue, ctx, run_group_block);
    } else {
        dispatch_async_block(queue, block);
    }
}

extern "C" fn run_copied_block(block: *mut c_void) {
    invoke_apple_block(block);
    crate::sync::block_release(block);
}

extern "C" fn run_unowned_block(block: *mut c_void) {
    invoke_apple_block(block);
}

pub extern "C" fn dispatch_async_block(queue: *mut c_void, block: *mut c_void) {
    if block.is_null() {
        return;
    }
    let copied = crate::sync::dispatch_block_create(0, block);
    crate::sync::dispatch_async_f(queue, copied, run_copied_block);
}

pub extern "C" fn dispatch_sync_block(queue: *mut c_void, block: *mut c_void) {
    if block.is_null() {
        return;
    }
    crate::sync::dispatch_sync_f(queue, block, run_unowned_block);
}

pub extern "C" fn dispatch_after_block(when: u64, queue: *mut c_void, block: *mut c_void) {
    if block.is_null() {
        return;
    }
    let copied = crate::sync::dispatch_block_create(0, block);
    crate::sync::dispatch_after_f(when, queue, copied, run_copied_block);
}

static CUSTOM_ZONES_ACTIVE: AtomicBool = AtomicBool::new(false);
static CUSTOM_ZONE_SLOTS: [AtomicUsize; 8] = [
    AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0),
    AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0),
];

#[inline]
fn find_custom_zone_for_ptr(ptr: *const c_void) -> *mut c_void {
    if ptr.is_null() || !CUSTOM_ZONES_ACTIVE.load(Ordering::Acquire) {
        return std::ptr::null_mut();
    }
    for slot in &CUSTOM_ZONE_SLOTS {
        let za = slot.load(Ordering::Acquire);
        if za == 0 { continue; }
        let z = za as *mut c_void;
        let sz_fn = unsafe { (*(z as *const DarwinMallocZone)).size };
        if (sz_fn as usize) != 0 && sz_fn(z, ptr) != 0 {
            return z;
        }
    }
    std::ptr::null_mut()
}

pub extern "C" fn darwin_free(ptr: *mut c_void) {
    if ptr.is_null() {
        return;
    }
    let cz = find_custom_zone_for_ptr(ptr);
    if !cz.is_null() {
        let f = unsafe { (*(cz as *const DarwinMallocZone)).free };
        if (f as usize) != 0 {
            f(cz, ptr);
            return;
        }
    }
    unsafe extern "C" { fn free(p: *mut c_void); }
    unsafe { free(ptr); }
}

pub extern "C" fn darwin_realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
    if !ptr.is_null() {
        let cz = find_custom_zone_for_ptr(ptr);
        if !cz.is_null() {
            let f = unsafe { (*(cz as *const DarwinMallocZone)).realloc };
            if (f as usize) != 0 {
                return f(cz, ptr, size);
            }
        }
    }
    unsafe extern "C" { fn realloc(p: *mut c_void, s: usize) -> *mut c_void; }
    unsafe { realloc(ptr, size) }
}

pub extern "C" fn darwin_malloc_size(ptr: *const c_void) -> usize {
    if ptr.is_null() {
        return 0;
    }
    let cz = find_custom_zone_for_ptr(ptr);
    if !cz.is_null() {
        let sz_fn = unsafe { (*(cz as *const DarwinMallocZone)).size };
        if (sz_fn as usize) != 0 {
            return sz_fn(cz, ptr);
        }
    }
    unsafe { malloc_usable_size(ptr as *mut c_void) }
}

static DEFAULT_MALLOC_ZONE: [u64; 16] = [0; 16];

pub extern "C" fn darwin_malloc_default_zone() -> *const c_void {
    DEFAULT_MALLOC_ZONE.as_ptr() as *const c_void
}

pub extern "C" fn darwin_malloc_zone_statistics(_zone: *mut c_void, stats: *mut [usize; 4]) {
    if !stats.is_null() {
        unsafe { *stats = [0; 4]; }
    }
}

/// Numeric MIB `sysctl(int *name, u_int namelen, void *oldp, size_t *oldlenp, void *newp, size_t newlen)`.
pub use crate::sysctl_db::darwin_sysctl;

pub extern "C" fn darwin_proc_pid_rusage(_pid: c_int, _flavor: c_int, buf: *mut u8) -> c_int {
    if buf.is_null() {
        return -1;
    }
    let mut ru = [0u64; 18];
    let _ = unsafe { getrusage(0, &mut ru) };
    unsafe { std::ptr::write_bytes(buf, 0, 296); }
    0
}

static MACH_THREAD_MAP: std::sync::OnceLock<Mutex<std::collections::HashMap<u32, usize>>> =
    std::sync::OnceLock::new();

fn mach_thread_map() -> &'static Mutex<std::collections::HashMap<u32, usize>> {
    MACH_THREAD_MAP.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

pub extern "C" fn darwin_pthread_mach_thread_np(pt: *mut c_void) -> u32 {
    unsafe extern "C" { fn pthread_self() -> usize; }
    let mut tid = 0u64;
    darwin_pthread_threadid_np(std::ptr::null_mut(), &mut tid);
    let port = (tid as u32) | 0x100;
    let pval = if pt.is_null() { unsafe { pthread_self() } } else { pt as usize };
    if let Ok(mut map) = mach_thread_map().lock() {
        map.insert(port, pval);
    }
    port
}

pub extern "C" fn darwin_pthread_from_mach_thread_np(mach_thread: u32) -> *mut c_void {
    unsafe extern "C" { fn pthread_self() -> usize; }
    if mach_thread == 0 {
        return std::ptr::null_mut();
    }
    if let Ok(map) = mach_thread_map().lock() {
        if let Some(&pt) = map.get(&mach_thread) {
            return pt as *mut c_void;
        }
    }
    unsafe { pthread_self() as *mut c_void }
}

pub extern "C" fn darwin_pthread_threadid_np(_thread: *mut c_void, tid_out: *mut u64) -> c_int {
    if !tid_out.is_null() {
        let tid = unsafe { syscall(186) }; // SYS_gettid on Linux x86_64
        unsafe { *tid_out = tid.max(1) as u64; }
    }
    0
}

pub extern "C" fn darwin_pthread_set_qos_class_self_np(_qos: u32, _rel_prio: c_int) -> c_int {
    0
}

/// Name the main thread was given by the app. On Darwin a thread name never renames the
/// process, but on Linux the main thread's task name *is* the process name, so it is kept here
/// (for `pthread_getname_np`) and the process keeps the app's own name.
static MAIN_THREAD_NAME: std::sync::Mutex<Option<(usize, Vec<u8>)>> = std::sync::Mutex::new(None);

unsafe extern "C" {
    fn prctl(option: i32, a2: u64, a3: u64, a4: u64, a5: u64) -> i32;
    fn pthread_self() -> usize;
    fn pthread_getname_np(thread: usize, name: *mut c_char, len: usize) -> c_int;
    fn gettid() -> i32;
    fn getpid() -> i32;
}

/// Darwin `pthread_setname_np(const char *name)` takes ONE argument (unlike Linux's two-arg variant).
pub extern "C" fn darwin_pthread_setname_np(name: *const c_char) -> c_int {
    if name.is_null() { return 0; }
    let s = unsafe { std::ffi::CStr::from_ptr(name).to_bytes() };
    if unsafe { gettid() == getpid() } {
        *MAIN_THREAD_NAME.lock().unwrap() = Some((unsafe { pthread_self() }, s.to_vec()));
        return 0;
    }
    let mut buf = [0u8; 16];
    let n = s.len().min(15);
    buf[..n].copy_from_slice(&s[..n]);
    unsafe { prctl(15, buf.as_ptr() as u64, 0, 0, 0) }; // PR_SET_NAME = 15
    0
}

/// Darwin `pthread_getname_np(pthread_t, char *, size_t)`, aware of the main-thread name.
pub extern "C" fn darwin_pthread_getname_np(thread: usize, out: *mut c_char, len: usize) -> c_int {
    if out.is_null() || len == 0 {
        return 22; // EINVAL
    }
    if let Some((main, name)) = MAIN_THREAD_NAME.lock().unwrap().as_ref() {
        if *main == thread {
            let n = name.len().min(len - 1);
            unsafe {
                std::ptr::copy_nonoverlapping(name.as_ptr(), out as *mut u8, n);
                *out.add(n) = 0;
            }
            return 0;
        }
    }
    unsafe { pthread_getname_np(thread, out, len) }
}

// Darwin `posix_spawn_file_actions_t` and `posix_spawnattr_t` are 8-byte opaque pointers (`void *`),
// whereas Linux glibc defines them as 80-byte and 336-byte inline structs respectively!
// We heap-allocate the Linux struct and store its pointer in the caller's 8-byte slot.
#[repr(C, align(16))]
struct LinuxFileActionsBuf([u8; 128]);

#[repr(C, align(16))]
struct LinuxSpawnAttrBuf([u8; 384]);

pub extern "C" fn darwin_posix_spawn_file_actions_init(fa: *mut *mut c_void) -> c_int {
    if fa.is_null() { return 22; }
    unsafe extern "C" { fn posix_spawn_file_actions_init(fa: *mut c_void) -> c_int; }
    let boxed = Box::into_raw(Box::new(LinuxFileActionsBuf([0u8; 128]))) as *mut c_void;
    let rc = unsafe { posix_spawn_file_actions_init(boxed) };
    if rc == 0 {
        unsafe { *fa = boxed; }
    } else {
        unsafe { drop(Box::from_raw(boxed as *mut LinuxFileActionsBuf)); }
    }
    rc
}

pub extern "C" fn darwin_posix_spawn_file_actions_destroy(fa: *mut *mut c_void) -> c_int {
    if fa.is_null() { return 22; }
    let inner = unsafe { *fa };
    if inner.is_null() { return 0; }
    unsafe extern "C" { fn posix_spawn_file_actions_destroy(fa: *mut c_void) -> c_int; }
    let rc = unsafe { posix_spawn_file_actions_destroy(inner) };
    unsafe {
        drop(Box::from_raw(inner as *mut LinuxFileActionsBuf));
        *fa = std::ptr::null_mut();
    }
    rc
}

pub extern "C" fn darwin_posix_spawn_file_actions_adddup2(fa: *mut *mut c_void, fd: c_int, newfd: c_int) -> c_int {
    if fa.is_null() || unsafe { (*fa).is_null() } { return 22; }
    unsafe extern "C" { fn posix_spawn_file_actions_adddup2(fa: *mut c_void, fd: c_int, newfd: c_int) -> c_int; }
    unsafe { posix_spawn_file_actions_adddup2(*fa, fd, newfd) }
}

pub extern "C" fn darwin_posix_spawn_file_actions_addclose(fa: *mut *mut c_void, fd: c_int) -> c_int {
    if fa.is_null() || unsafe { (*fa).is_null() } { return 22; }
    unsafe extern "C" { fn posix_spawn_file_actions_addclose(fa: *mut c_void, fd: c_int) -> c_int; }
    unsafe { posix_spawn_file_actions_addclose(*fa, fd) }
}

pub extern "C" fn darwin_posix_spawn_file_actions_addopen(
    fa: *mut *mut c_void,
    fd: c_int,
    path: *const c_char,
    oflag: c_int,
    mode: u32,
) -> c_int {
    if fa.is_null() || unsafe { (*fa).is_null() } { return 22; }
    unsafe extern "C" { fn posix_spawn_file_actions_addopen(fa: *mut c_void, fd: c_int, p: *const c_char, f: c_int, m: u32) -> c_int; }
    let mut lf = oflag & 3;
    if (oflag & 0x0008) != 0 { lf |= 0o2000; }   // O_APPEND
    if (oflag & 0x0200) != 0 { lf |= 0o100; }    // O_CREAT
    if (oflag & 0x0400) != 0 { lf |= 0o1000; }   // O_TRUNC
    if (oflag & 0x0800) != 0 { lf |= 0o200; }    // O_EXCL
    if (oflag & 0x100_0000) != 0 { lf |= 0o2000000; } // O_CLOEXEC
    unsafe { posix_spawn_file_actions_addopen(*fa, fd, path, lf, mode) }
}

pub extern "C" fn darwin_posix_spawn_file_actions_addchdir_np(fa: *mut *mut c_void, path: *const c_char) -> c_int {
    if fa.is_null() || unsafe { (*fa).is_null() } || path.is_null() { return 22; }
    unsafe extern "C" { fn posix_spawn_file_actions_addchdir_np(fa: *mut c_void, p: *const c_char) -> c_int; }
    unsafe { posix_spawn_file_actions_addchdir_np(*fa, path) }
}

pub extern "C" fn darwin_posix_spawnattr_init(attr: *mut *mut c_void) -> c_int {
    if attr.is_null() { return 22; }
    unsafe extern "C" { fn posix_spawnattr_init(attr: *mut c_void) -> c_int; }
    let boxed = Box::into_raw(Box::new(LinuxSpawnAttrBuf([0u8; 384]))) as *mut c_void;
    let rc = unsafe { posix_spawnattr_init(boxed) };
    if rc == 0 {
        unsafe { *attr = boxed; }
    } else {
        unsafe { drop(Box::from_raw(boxed as *mut LinuxSpawnAttrBuf)); }
    }
    rc
}

pub extern "C" fn darwin_posix_spawnattr_destroy(attr: *mut *mut c_void) -> c_int {
    if attr.is_null() { return 22; }
    let inner = unsafe { *attr };
    if inner.is_null() { return 0; }
    unsafe extern "C" { fn posix_spawnattr_destroy(attr: *mut c_void) -> c_int; }
    let rc = unsafe { posix_spawnattr_destroy(inner) };
    unsafe {
        drop(Box::from_raw(inner as *mut LinuxSpawnAttrBuf));
        *attr = std::ptr::null_mut();
    }
    rc
}

pub extern "C" fn darwin_posix_spawnattr_setflags(attr: *mut *mut c_void, flags: i16) -> c_int {
    if attr.is_null() || unsafe { (*attr).is_null() } { return 22; }
    unsafe extern "C" { fn posix_spawnattr_setflags(attr: *mut c_void, flags: i16) -> c_int; }
    // Strip Darwin-only flags (`POSIX_SPAWN_CLOEXEC_DEFAULT = 0x4000`, `POSIX_SPAWN_START_SUSPENDED = 0x0080`)
    let linux_flags = flags & 0x003f;
    unsafe { posix_spawnattr_setflags(*attr, linux_flags) }
}

pub extern "C" fn darwin_posix_spawnattr_getflags(attr: *const *mut c_void, flags: *mut i16) -> c_int {
    if attr.is_null() || unsafe { (*attr).is_null() } || flags.is_null() { return 22; }
    unsafe extern "C" { fn posix_spawnattr_getflags(attr: *const c_void, flags: *mut i16) -> c_int; }
    unsafe { posix_spawnattr_getflags(*attr, flags) }
}

pub extern "C" fn darwin_posix_spawnattr_setpgroup(attr: *mut *mut c_void, pgroup: c_int) -> c_int {
    if attr.is_null() || unsafe { (*attr).is_null() } { return 22; }
    unsafe extern "C" { fn posix_spawnattr_setpgroup(attr: *mut c_void, pg: c_int) -> c_int; }
    unsafe { posix_spawnattr_setpgroup(*attr, pgroup) }
}

pub extern "C" fn darwin_posix_spawnattr_noop(_attr: *mut c_void, _a: usize, _b: usize, _c: usize) -> c_int {
    0
}

pub extern "C" fn darwin_responsibility_get_pid(pid: c_int) -> c_int {
    pid
}

pub extern "C" fn darwin_responsibility_setdisclaim(_attr: *mut c_void, _disclaim: c_int) -> c_int {
    0
}

pub extern "C" fn darwin_posix_spawn_addinherit(_fa: *mut c_void, _fd: c_int) -> c_int {
    0
}

fn unwrap_spawn_handle(ptr: *const c_void) -> *const c_void {
    if ptr.is_null() {
        std::ptr::null()
    } else {
        unsafe { *(ptr as *const *const c_void) }
    }
}

fn is_macho_file(path: &str) -> bool {
    let Ok(mut f) = std::fs::File::open(path) else { return false; };
    let mut hdr = [0u8; 4];
    if std::io::Read::read_exact(&mut f, &mut hdr).is_err() { return false; }
    let m = u32::from_le_bytes(hdr);
    m == 0xfeed_facf || m == 0xfeed_face || m == 0xbeba_feca || m == 0xcafe_babe
}

pub extern "C" fn darwin_posix_spawn(
    pid_out: *mut c_int,
    path: *const c_char,
    file_actions: *const c_void,
    attrp: *const c_void,
    argv: *const *const c_char,
    envp: *const *const c_char,
) -> c_int {
    unsafe extern "C" {
        fn posix_spawn(
            pid: *mut c_int,
            path: *const c_char,
            fa: *const c_void,
            attr: *const c_void,
            argv: *const *const c_char,
            envp: *const *const c_char,
        ) -> c_int;
    }
    if path.is_null() { return 22; }
    let pstr = unsafe { std::ffi::CStr::from_ptr(path).to_string_lossy() };
    let lfa = unwrap_spawn_handle(file_actions);
    let lattr = unwrap_spawn_handle(attrp);
    if is_macho_file(&pstr) {
        if let Ok(self_exe) = std::env::current_exe() {
            let mut cstrings = Vec::new();
            cstrings.push(std::ffi::CString::new(self_exe.to_string_lossy().as_ref()).unwrap_or_default());
            cstrings.push(std::ffi::CString::new("exec").unwrap());
            cstrings.push(std::ffi::CString::new(pstr.as_ref()).unwrap_or_default());
            cstrings.push(std::ffi::CString::new("--arch").unwrap());
            cstrings.push(std::ffi::CString::new("x86_64").unwrap());
            cstrings.push(std::ffi::CString::new("--").unwrap());
            if !argv.is_null() {
                let mut i = 1usize; // skip original argv[0]
                loop {
                    let arg = unsafe { *argv.add(i) };
                    if arg.is_null() { break; }
                    let s = unsafe { std::ffi::CStr::from_ptr(arg).to_bytes() };
                    if let Ok(cs) = std::ffi::CString::new(s) { cstrings.push(cs); }
                    i += 1;
                }
            }
            let mut ptrs: Vec<*const c_char> = cstrings.iter().map(|s| s.as_ptr()).collect();
            ptrs.push(std::ptr::null());
            return unsafe { posix_spawn(pid_out, cstrings[0].as_ptr(), lfa, lattr, ptrs.as_ptr(), envp) };
        }
    }
    unsafe { posix_spawn(pid_out, path, lfa, lattr, argv, envp) }
}

pub extern "C" fn darwin_posix_spawnp(
    pid_out: *mut c_int,
    file: *const c_char,
    file_actions: *const c_void,
    attrp: *const c_void,
    argv: *const *const c_char,
    envp: *const *const c_char,
) -> c_int {
    if !file.is_null() {
        let pstr = unsafe { std::ffi::CStr::from_ptr(file).to_string_lossy() };
        if pstr.contains('/') && is_macho_file(&pstr) {
            return darwin_posix_spawn(pid_out, file, file_actions, attrp, argv, envp);
        }
    }
    unsafe extern "C" {
        fn posix_spawnp(
            pid: *mut c_int,
            file: *const c_char,
            fa: *const c_void,
            attr: *const c_void,
            argv: *const *const c_char,
            envp: *const *const c_char,
        ) -> c_int;
    }
    let lfa = unwrap_spawn_handle(file_actions);
    let lattr = unwrap_spawn_handle(attrp);
    unsafe { posix_spawnp(pid_out, file, lfa, lattr, argv, envp) }
}

pub extern "C" fn darwin_thread_get_state(
    _thread: u32,
    _flavor: c_int,
    old_state: *mut u32,
    count_inout: *mut u32,
) -> c_int {
    if !old_state.is_null() && !count_inout.is_null() {
        let n = unsafe { (*count_inout as usize).min(128) };
        for i in 0..n { unsafe { *old_state.add(i) = 0; } }
    }
    0
}
pub extern "C" fn darwin_thread_set_state(_thread: u32, _flavor: c_int, _state: *const u32, _count: u32) -> c_int { 0 }
pub extern "C" fn darwin_thread_suspend_resume(_thread: u32) -> c_int { 0 }
pub extern "C" fn darwin_thread_terminate(_thread: u32) -> c_int { 0 }
pub extern "C" fn darwin_thread_switch(_new_thread: u32, _option: c_int, _option_time: u32) -> c_int {
    unsafe extern "C" { fn sched_yield() -> c_int; }
    unsafe { sched_yield(); }
    0
}
pub extern "C" fn darwin_swtch_pri(_pri: c_int) -> c_int {
    unsafe extern "C" { fn sched_yield() -> c_int; }
    unsafe { sched_yield(); }
    0
}
pub extern "C" fn darwin_swtch() -> c_int {
    unsafe extern "C" { fn sched_yield() -> c_int; }
    unsafe { sched_yield(); }
    0
}
pub extern "C" fn darwin_thread_info(_thread: u32, _flavor: c_int, info_out: *mut u32, count_inout: *mut u32) -> c_int {
    if !info_out.is_null() && !count_inout.is_null() {
        let n = unsafe { (*count_inout as usize).min(64) };
        for i in 0..n { unsafe { *info_out.add(i) = 0; } }
    }
    0
}

fn linux_thread_stack(thread: usize) -> (*mut c_void, usize) {
    unsafe extern "C" {
        fn pthread_self() -> usize;
        fn pthread_getattr_np(thread: usize, attr: *mut u8) -> c_int;
        fn pthread_attr_getstack(attr: *const u8, stackaddr: *mut *mut c_void, stacksize: *mut usize) -> c_int;
        fn pthread_attr_destroy(attr: *mut u8) -> c_int;
    }
    let tid = if thread == 0 { unsafe { pthread_self() } } else { thread };
    let mut attr = [0u8; 64];
    let mut addr = std::ptr::null_mut();
    let mut size = 8 * 1024 * 1024usize;
    if unsafe { pthread_getattr_np(tid, attr.as_mut_ptr()) } == 0 {
        let _ = unsafe { pthread_attr_getstack(attr.as_ptr(), &mut addr, &mut size) };
        unsafe { pthread_attr_destroy(attr.as_mut_ptr()); }
    }
    // Darwin `pthread_get_stackaddr_np` returns the TOP (highest address) of the stack!
    let top = (addr as usize).wrapping_add(size) as *mut c_void;
    (top, size)
}

pub extern "C" fn darwin_pthread_get_stackaddr_np(thread: usize) -> *mut c_void {
    linux_thread_stack(thread).0
}

pub extern "C" fn darwin_pthread_get_stacksize_np(thread: usize) -> usize {
    linux_thread_stack(thread).1
}

static SIGNPOST_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static OS_LOG_DEFAULT_OBJ: u64 = 0x4f53_4c4f_4700_0001;

pub extern "C" fn darwin_os_signpost_id_generate(_log: *const c_void) -> u64 {
    SIGNPOST_ID.fetch_add(1, Ordering::Relaxed)
}
pub extern "C" fn darwin_os_signpost_id_make_with_pointer(_log: *const c_void, ptr: *const c_void) -> u64 {
    (ptr as u64) | 1
}
pub extern "C" fn darwin_os_signpost_enabled(_log: *const c_void) -> bool { false }
pub extern "C" fn darwin_os_log_noop(_dso: *const c_void, _log: *const c_void, _ty: u8, _fmt: *const c_char, _buf: *const u8, _size: u32) {}

static ATOMIC_LOCK: std::sync::OnceLock<Mutex<()>> = std::sync::OnceLock::new();
fn atomic_guard() -> std::sync::MutexGuard<'static, ()> {
    ATOMIC_LOCK.get_or_init(|| Mutex::new(())).lock().unwrap()
}

pub extern "C" fn darwin_atomic_load(size: usize, src: *const u8, dest: *mut u8, _model: c_int) {
    let _g = atomic_guard();
    if !src.is_null() && !dest.is_null() && size > 0 {
        unsafe { std::ptr::copy_nonoverlapping(src, dest, size); }
    }
}

pub extern "C" fn darwin_atomic_store(size: usize, dest: *mut u8, src: *const u8, _model: c_int) {
    let _g = atomic_guard();
    if !src.is_null() && !dest.is_null() && size > 0 {
        unsafe { std::ptr::copy_nonoverlapping(src, dest, size); }
    }
}

pub extern "C" fn darwin_atomic_exchange(size: usize, ptr: *mut u8, val: *const u8, ret: *mut u8, _model: c_int) {
    let _g = atomic_guard();
    if !ptr.is_null() && !val.is_null() && !ret.is_null() && size > 0 {
        unsafe {
            std::ptr::copy_nonoverlapping(ptr, ret, size);
            std::ptr::copy_nonoverlapping(val, ptr, size);
        }
    }
}

pub extern "C" fn darwin_atomic_compare_exchange(
    size: usize,
    ptr: *mut u8,
    expected: *mut u8,
    desired: *const u8,
    _success: c_int,
    _failure: c_int,
) -> bool {
    let _g = atomic_guard();
    if ptr.is_null() || expected.is_null() || desired.is_null() || size == 0 {
        return false;
    }
    unsafe {
        let cur = std::slice::from_raw_parts(ptr, size);
        let exp = std::slice::from_raw_parts(expected, size);
        if cur == exp {
            std::ptr::copy_nonoverlapping(desired, ptr, size);
            true
        } else {
            std::ptr::copy_nonoverlapping(ptr, expected, size);
            false
        }
    }
}

pub extern "C" fn darwin_atomic_is_lock_free(size: usize, _ptr: *const c_void) -> bool {
    size <= 8
}

static NOTIFY_TOKEN: AtomicU32 = AtomicU32::new(1);

/// Per-process table of `mach_vm_map`'d shared memory regions: `base_addr -> (duped memfd, size)`.
/// Allows `mach_make_memory_entry_64(addr, size, VM_PROT_READ)` (e.g., Chromium `ConvertToReadOnly`)
/// to locate and reuse the exact underlying `memfd` for zero-copy cross-process sharing.
static MAPPED_SHM_REGIONS: std::sync::OnceLock<Mutex<std::collections::HashMap<usize, (c_int, usize)>>> =
    std::sync::OnceLock::new();

fn mapped_shm_regions() -> &'static Mutex<std::collections::HashMap<usize, (c_int, usize)>> {
    MAPPED_SHM_REGIONS.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn track_mapped_shm_region(base: usize, fd: c_int, size: usize) {
    unsafe extern "C" { fn close(fd: c_int) -> c_int; }
    let dup = crate::mach_ipc_broker::dup_cloexec(fd);
    if dup < 0 {
        return;
    }
    let end = base.saturating_add(size);
    let mut map = mapped_shm_regions().lock().unwrap();
    let stale: Vec<usize> = map
        .iter()
        .filter_map(|(&b, &(_, s))| {
            let e = b.saturating_add(s);
            (b < end && base < e).then_some(b)
        })
        .collect();
    for k in stale {
        if let Some((old_fd, _)) = map.remove(&k) {
            if old_fd >= 0 {
                unsafe { close(old_fd); }
            }
        }
    }
    map.insert(base, (dup, size));
}

fn find_mapped_shm_fd(addr: usize) -> Option<c_int> {
    let map = mapped_shm_regions().lock().unwrap();
    for (&base, &(fd, size)) in map.iter() {
        if addr >= base && addr < base.saturating_add(size) && fd >= 0 {
            let dup = crate::mach_ipc_broker::dup_cloexec(fd);
            if dup >= 0 {
                return Some(dup);
            }
        }
    }
    None
}

pub(crate) fn untrack_mapped_shm_region(addr: u64, size: u64) {
    unsafe extern "C" { fn close(fd: c_int) -> c_int; }
    let Some(lock) = MAPPED_SHM_REGIONS.get() else { return; };
    let start = addr as usize;
    let end = start.saturating_add(size as usize);
    let mut map = lock.lock().unwrap();
    let overlapping: Vec<usize> = map
        .iter()
        .filter_map(|(&b, &(_, s))| {
            let e = b.saturating_add(s);
            (b < end && start < e).then_some(b)
        })
        .collect();
    for k in overlapping {
        if let Some((fd, _)) = map.remove(&k) {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
    }
}

const MAP_MEM_NAMED_CREATE: c_int = 0x020000;
const VM_FLAGS_ANYWHERE: c_int = 0x0001;
const VM_FLAGS_OVERWRITE: c_int = 0x4000;

/// Broker-backed `mach_make_memory_entry_64` against an explicit `BrokerClient` (used by both
/// process-global `darwin_mach_make_memory_entry_64` and cross-client unit tests).
pub fn mach_make_memory_entry_64_with(
    client: &crate::mach_ipc_broker::BrokerClient,
    size_inout: *mut u64,
    offset_addr: u64,
    permission: c_int,
    object_handle_out: *mut u32,
    parent_entry: u32,
) -> c_int {
    if size_inout.is_null() || object_handle_out.is_null() {
        return 4; // KERN_INVALID_ARGUMENT
    }
    let req_sz = unsafe { *size_inout };
    let aligned_sz = ((req_sz.max(4096) + 4095) & !4095) as usize;
    let req_prot = {
        let p = permission & 7;
        if p == 0 { 3 } else { p }
    };
    unsafe extern "C" {
        fn memfd_create(name: *const c_char, flags: u32) -> c_int;
        fn ftruncate(fd: c_int, length: i64) -> c_int;
        fn close(fd: c_int) -> c_int;
        fn mmap(addr: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, off: i64) -> *mut c_void;
        fn munmap(addr: *mut c_void, len: usize) -> c_int;
    }

    let (fd, max_prot, eff_sz) = if parent_entry != 0 {
        match client.get_memory_entry(parent_entry) {
            Ok((psz, pmax, pfd)) => {
                let eff_prot = req_prot & pmax;
                if eff_prot == 0 {
                    unsafe { close(pfd); }
                    return 17; // KERN_PROTECTION_FAILURE
                }
                let sz = if req_sz == 0 { psz.max(4096) as usize } else { aligned_sz };
                (pfd, eff_prot, sz)
            }
            Err(rc) => return rc,
        }
    } else if offset_addr != 0 && (permission & MAP_MEM_NAMED_CREATE) == 0 {
        if let Some(existing_fd) = find_mapped_shm_fd(offset_addr as usize) {
            (existing_fd, req_prot, aligned_sz)
        } else {
            let new_fd = unsafe { memfd_create(b"obuntu-mach-shm\0".as_ptr() as *const c_char, 1) };
            if new_fd < 0 {
                return 3; // KERN_NO_SPACE
            }
            if unsafe { ftruncate(new_fd, aligned_sz as i64) } != 0 {
                unsafe { close(new_fd); }
                return 3;
            }
            // Copy existing bytes from the caller's anonymous mapping into the memfd, then
            // re-map the caller's address over the memfd with MAP_SHARED | MAP_FIXED so both
            // processes share live physical pages.
            let tmp = unsafe { mmap(std::ptr::null_mut(), aligned_sz, 3, 0x01, new_fd, 0) };
            if tmp != usize::MAX as *mut c_void && !tmp.is_null() {
                unsafe {
                    std::ptr::copy_nonoverlapping(offset_addr as *const u8, tmp as *mut u8, aligned_sz);
                    munmap(tmp, aligned_sz);
                }
            }
            let remapped = unsafe {
                mmap(offset_addr as *mut c_void, aligned_sz, 3, 0x11 /* MAP_SHARED | MAP_FIXED */, new_fd, 0)
            };
            if remapped != usize::MAX as *mut c_void {
                track_mapped_shm_region(offset_addr as usize, new_fd, aligned_sz);
            }
            (new_fd, req_prot, aligned_sz)
        }
    } else {
        let new_fd = unsafe { memfd_create(b"obuntu-mach-shm\0".as_ptr() as *const c_char, 1) };
        if new_fd < 0 {
            return 3; // KERN_NO_SPACE
        }
        if unsafe { ftruncate(new_fd, aligned_sz as i64) } != 0 {
            unsafe { close(new_fd); }
            return 3;
        }
        (new_fd, req_prot, aligned_sz)
    };

    let res = client.make_memory_entry(fd, eff_sz as u64, max_prot);
    unsafe { close(fd); }
    match res {
        Ok(port) => {
            unsafe {
                *size_inout = eff_sz as u64;
                *object_handle_out = port;
            }
            0
        }
        Err(rc) => rc,
    }
}

pub extern "C" fn darwin_mach_make_memory_entry_64(
    _target_task: u32,
    size_inout: *mut u64,
    offset: u64,
    permission: c_int,
    object_handle_out: *mut u32,
    parent_entry: u32,
) -> c_int {
    let Some(client) = crate::mach_ipc::default_broker() else {
        return 5; // KERN_FAILURE
    };
    mach_make_memory_entry_64_with(client, size_inout, offset, permission, object_handle_out, parent_entry)
}

fn mmap_aligned(
    size: usize,
    mask: u64,
    prot: c_int,
    mflags: c_int,
    fd: c_int,
    offset: i64,
) -> *mut c_void {
    unsafe extern "C" {
        fn mmap(addr: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, off: i64) -> *mut c_void;
        fn munmap(addr: *mut c_void, len: usize) -> c_int;
    }
    let align = (mask as usize).saturating_add(1).next_power_of_two().max(4096);
    if align <= 4096 {
        return unsafe { mmap(std::ptr::null_mut(), size, prot, mflags, fd, offset) };
    }
    let reserve_len = size.saturating_add(align);
    let base = unsafe { mmap(std::ptr::null_mut(), reserve_len, 0, 0x22, -1, 0) };
    if base == usize::MAX as *mut c_void || base.is_null() {
        return usize::MAX as *mut c_void;
    }
    let base_addr = base as usize;
    let aligned_addr = (base_addr + (align - 1)) & !(align - 1);
    let mapped = unsafe { mmap(aligned_addr as *mut c_void, size, prot, mflags | 0x10 /* MAP_FIXED */, fd, offset) };
    if mapped == usize::MAX as *mut c_void {
        unsafe { munmap(base, reserve_len); }
        return usize::MAX as *mut c_void;
    }
    let lead = aligned_addr - base_addr;
    if lead > 0 {
        unsafe { munmap(base, lead); }
    }
    let tail_start = aligned_addr + size;
    let tail_end = base_addr + reserve_len;
    if tail_end > tail_start {
        unsafe { munmap(tail_start as *mut c_void, tail_end - tail_start); }
    }
    mapped
}

/// Broker-backed `mach_vm_map` against an explicit `BrokerClient` (used by both
/// process-global `darwin_mach_vm_map` and cross-client unit tests).
#[allow(clippy::too_many_arguments)]
pub fn mach_vm_map_with(
    client: &crate::mach_ipc_broker::BrokerClient,
    address_inout: *mut u64,
    size: u64,
    mask: u64,
    flags: c_int,
    object: u32,
    offset: u64,
    copy: c_int,
    cur_prot: c_int,
    max_prot: c_int,
    _inheritance: u32,
) -> c_int {
    if address_inout.is_null() || size == 0 {
        return 4; // KERN_INVALID_ARGUMENT
    }
    unsafe extern "C" {
        fn mmap(addr: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, off: i64) -> *mut c_void;
        fn close(fd: c_int) -> c_int;
    }
    let map_sz = ((size as usize).saturating_add(4095)) & !4095;
    let anywhere = (flags & VM_FLAGS_ANYWHERE) != 0;
    let overwrite = (flags & VM_FLAGS_OVERWRITE) != 0;
    let fixed_flag = if !anywhere && overwrite { 0x10 } else { 0 };

    if object != 0 {
        let (_entry_sz, entry_max_prot, fd) = match client.get_memory_entry(object) {
            Ok(v) => v,
            Err(rc) => return rc,
        };
        let req_cur = cur_prot & 7;
        let req_max = max_prot & 7;
        if (req_cur & !entry_max_prot) != 0 || (req_max & !entry_max_prot) != 0 {
            unsafe { close(fd); }
            return 17; // KERN_PROTECTION_FAILURE
        }
        let share_flag = if copy != 0 { 0x02 } else { 0x01 }; // MAP_PRIVATE vs MAP_SHARED
        let mapped = if anywhere {
            mmap_aligned(map_sz, mask, req_cur, share_flag, fd, offset as i64)
        } else {
            let hint = unsafe { *address_inout as *mut c_void };
            unsafe { mmap(hint, map_sz, req_cur, share_flag | fixed_flag, fd, offset as i64) }
        };
        if mapped == usize::MAX as *mut c_void {
            unsafe { close(fd); }
            return 3; // KERN_NO_SPACE
        }
        if copy == 0 {
            track_mapped_shm_region(mapped as usize, fd, map_sz);
        }
        unsafe { close(fd); }
        unsafe { *address_inout = mapped as u64; }
        0
    } else {
        let prot = if cur_prot == 0 && max_prot == 0 { 0 } else { cur_prot & 7 };
        let mapped = if anywhere {
            mmap_aligned(map_sz, mask, prot, 0x22 /* MAP_PRIVATE | MAP_ANONYMOUS */, -1, 0)
        } else {
            let hint = unsafe { *address_inout as *mut c_void };
            unsafe { mmap(hint, map_sz, prot, 0x22 | fixed_flag, -1, 0) }
        };
        if mapped == usize::MAX as *mut c_void {
            return 3; // KERN_NO_SPACE
        }
        unsafe { *address_inout = mapped as u64; }
        0
    }
}

pub extern "C" fn darwin_mach_vm_map(
    _target_task: u32,
    address_inout: *mut u64,
    size: u64,
    mask: u64,
    flags: c_int,
    object: u32,
    offset: u64,
    copy: c_int,
    cur_prot: c_int,
    max_prot: c_int,
    inheritance: u32,
) -> c_int {
    let Some(client) = crate::mach_ipc::default_broker() else {
        return 5; // KERN_FAILURE
    };
    mach_vm_map_with(
        client,
        address_inout,
        size,
        mask,
        flags,
        object,
        offset,
        copy,
        cur_prot,
        max_prot,
        inheritance,
    )
}

pub extern "C" fn darwin_mach_vm_behavior_set(_task: u32, _addr: u64, _size: u64, _behavior: c_int) -> c_int { 0 }

pub extern "C" fn darwin_notify_register_dispatch(
    _name: *const c_char,
    out_token: *mut c_int,
    _queue: *mut c_void,
    _handler: *mut c_void,
) -> u32 {
    if !out_token.is_null() {
        unsafe { *out_token = NOTIFY_TOKEN.fetch_add(1, Ordering::Relaxed) as c_int; }
    }
    0 // NOTIFY_STATUS_OK
}

fn notify_fds() -> &'static Mutex<std::collections::HashMap<c_int, c_int>> {
    static M: std::sync::OnceLock<Mutex<std::collections::HashMap<c_int, c_int>>> = std::sync::OnceLock::new();
    M.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

pub extern "C" fn darwin_notify_register_file_descriptor(
    _name: *const c_char,
    notify_fd: *mut c_int,
    flags: c_int,
    out_token: *mut c_int,
) -> u32 {
    unsafe extern "C" {
        fn eventfd(initval: u32, flags: c_int) -> c_int;
    }
    if notify_fd.is_null() || out_token.is_null() {
        return 1000000; // NOTIFY_STATUS_FAILED
    }
    let tok = NOTIFY_TOKEN.fetch_add(1, Ordering::Relaxed) as c_int;
    if (flags & 1 /* NOTIFY_REUSE */) == 0 {
        let efd = unsafe { eventfd(0, 0o2004000 /* EFD_NONBLOCK | EFD_CLOEXEC */) };
        if efd < 0 {
            return 1000000;
        }
        unsafe { *notify_fd = efd; }
        if let Ok(mut map) = notify_fds().lock() {
            map.insert(tok, efd);
        }
    }
    unsafe { *out_token = tok; }
    0 // NOTIFY_STATUS_OK
}

pub extern "C" fn darwin_notify_cancel(token: c_int) -> u32 {
    if let Ok(mut map) = notify_fds().lock() {
        if let Some(fd) = map.remove(&token) {
            if fd >= 0 {
                crate::posix::darwin_close(fd);
            }
        }
    }
    0
}

pub extern "C" fn darwin_notify_register_check(_name: *const c_char, out_token: *mut c_int) -> u32 {
    if !out_token.is_null() {
        unsafe { *out_token = NOTIFY_TOKEN.fetch_add(1, Ordering::Relaxed) as c_int; }
    }
    0
}

pub extern "C" fn darwin_notify_get_state(_token: c_int, state: *mut u64) -> u32 {
    if !state.is_null() { unsafe { *state = 0; } }
    0
}

pub extern "C" fn darwin_notify_check(_token: c_int, check: *mut c_int) -> u32 {
    if !check.is_null() { unsafe { *check = 0; } }
    0
}

pub extern "C" fn darwin_notify_ok_1(_a: usize) -> u32 { 0 }
pub extern "C" fn darwin_notify_ok_2(_a: usize, _b: usize) -> u32 { 0 }

pub extern "C" fn dispatch_queue_attr_passthrough(attr: *mut c_void, _a: usize, _b: usize) -> *mut c_void { attr }

/// XNU `audit_token_t` (32-byte struct passed by value per System V AMD64 / AAPCS64 C ABI).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct AuditToken {
    pub val: [u32; 8],
}

pub extern "C" fn darwin_audit_token_to_auid(atoken: AuditToken) -> u32 { atoken.val[0] }
pub extern "C" fn darwin_audit_token_to_euid(atoken: AuditToken) -> u32 { atoken.val[1] }
pub extern "C" fn darwin_audit_token_to_egid(atoken: AuditToken) -> u32 { atoken.val[2] }
pub extern "C" fn darwin_audit_token_to_ruid(atoken: AuditToken) -> u32 { atoken.val[3] }
pub extern "C" fn darwin_audit_token_to_rgid(atoken: AuditToken) -> u32 { atoken.val[4] }
pub extern "C" fn darwin_audit_token_to_pid(atoken: AuditToken) -> c_int { atoken.val[5] as c_int }
pub extern "C" fn darwin_audit_token_to_asid(atoken: AuditToken) -> c_int { atoken.val[6] as c_int }
pub extern "C" fn darwin_audit_token_to_pidversion(atoken: AuditToken) -> c_int { atoken.val[7] as c_int }

pub extern "C" fn darwin_pthread_atfork(
    prepare: Option<extern "C" fn()>,
    parent: Option<extern "C" fn()>,
    child: Option<extern "C" fn()>,
) -> c_int {
    unsafe { pthread_atfork(prepare, parent, child) }
}

pub extern "C" fn darwin_uuid_generate(out: *mut u8) {
    if out.is_null() {
        return;
    }
    let mut b = [0u8; 16];
    let ok = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b))
        .is_ok();
    if !ok {
        static CTR: AtomicUsize = AtomicUsize::new(1);
        let n = CTR.fetch_add(1, Ordering::Relaxed) as u64;
        let pid = std::process::id() as u64;
        b[0..8].copy_from_slice(&n.to_le_bytes());
        b[8..16].copy_from_slice(&pid.to_le_bytes());
    }
    b[6] = (b[6] & 0x0f) | 0x40; // UUIDv4
    b[8] = (b[8] & 0x3f) | 0x80; // RFC 4122 variant
    unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), out, 16); }
}

pub extern "C" fn darwin_uuid_clear(uu: *mut u8) {
    if !uu.is_null() {
        unsafe { std::ptr::write_bytes(uu, 0, 16); }
    }
}

pub extern "C" fn darwin_uuid_copy(dst: *mut u8, src: *const u8) {
    if !dst.is_null() && !src.is_null() {
        unsafe { std::ptr::copy_nonoverlapping(src, dst, 16); }
    }
}

pub extern "C" fn darwin_uuid_compare(u1: *const u8, u2: *const u8) -> c_int {
    if u1.is_null() || u2.is_null() {
        return 0;
    }
    let a = unsafe { std::slice::from_raw_parts(u1, 16) };
    let b = unsafe { std::slice::from_raw_parts(u2, 16) };
    match a.cmp(b) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

pub extern "C" fn darwin_uuid_is_null(uu: *const u8) -> c_int {
    if uu.is_null() {
        return 1;
    }
    let b = unsafe { std::slice::from_raw_parts(uu, 16) };
    if b.iter().all(|&x| x == 0) { 1 } else { 0 }
}

pub extern "C" fn darwin_uuid_parse(in_str: *const c_char, uu: *mut u8) -> c_int {
    if in_str.is_null() || uu.is_null() {
        return -1;
    }
    let s = unsafe { std::ffi::CStr::from_ptr(in_str).to_string_lossy() };
    let hex: String = s.chars().filter(|c| *c != '-').collect();
    if hex.len() != 32 {
        return -1;
    }
    let mut out = [0u8; 16];
    for i in 0..16 {
        let Ok(v) = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16) else { return -1 };
        out[i] = v;
    }
    unsafe { std::ptr::copy_nonoverlapping(out.as_ptr(), uu, 16); }
    0
}

pub extern "C" fn darwin_uuid_unparse_lower(uu: *const u8, out: *mut c_char) {
    if uu.is_null() || out.is_null() {
        return;
    }
    let b = unsafe { std::slice::from_raw_parts(uu, 16) };
    let s = format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}\0",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    );
    unsafe { std::ptr::copy_nonoverlapping(s.as_ptr(), out as *mut u8, s.len()); }
}

pub extern "C" fn darwin_uuid_unparse(uu: *const u8, out: *mut c_char) {
    if uu.is_null() || out.is_null() {
        return;
    }
    let b = unsafe { std::slice::from_raw_parts(uu, 16) };
    let s = format!(
        "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}\0",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    );
    unsafe { std::ptr::copy_nonoverlapping(s.as_ptr(), out as *mut u8, s.len()); }
}

/// Apple private `_dirhelper(which, buf, bufsize) -> *mut c_char`.
/// `0 = DIRHELPER_USER_LOCAL`, `1 = DIRHELPER_USER_LOCAL_TEMP`, `2 = DIRHELPER_USER_LOCAL_CACHE`.
pub extern "C" fn darwin_dirhelper(which: c_int, buf: *mut c_char, bufsize: usize) -> *mut c_char {
    if buf.is_null() || bufsize == 0 {
        return std::ptr::null_mut();
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_owned());
    let dir = match which {
        1 => format!("{home}/.cache/obuntu-mac-tmp/"),
        2 => format!("{home}/Library/Caches/"),
        _ => format!("{home}/.local/share/obuntu-mac-dirhelper/"),
    };
    let _ = std::fs::create_dir_all(&dir);
    let bytes = dir.as_bytes();
    if bytes.len() + 1 > bufsize {
        return std::ptr::null_mut();
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf as *mut u8, bytes.len());
        *buf.add(bytes.len()) = 0;
    }
    buf
}

pub extern "C" fn darwin_gethostuuid(id: *mut u8, _wait: *const c_void) -> c_int {
    if !id.is_null() {
        let fixed: [u8; 16] = [0x4f, 0x42, 0x55, 0x4e, 0x54, 0x55, 0x4d, 0x41, 0x43, 0x41, 0x4f, 0x54, 0x00, 0x01, 0x02, 0x03];
        unsafe { std::ptr::copy_nonoverlapping(fixed.as_ptr(), id, 16); }
    }
    0
}

pub extern "C" fn darwin_host_get_clock_service(_host: u32, _clock_id: c_int, out_clock: *mut u32) -> c_int {
    if !out_clock.is_null() {
        unsafe { *out_clock = 1; }
    }
    0
}

#[repr(C)]
pub struct MachTimespec {
    pub tv_sec: u32,
    pub tv_nsec: i32,
}

pub extern "C" fn darwin_clock_get_time(_clock_serv: u32, cur_time: *mut MachTimespec) -> c_int {
    if cur_time.is_null() {
        return -1;
    }
    let mut ts = Timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { clock_gettime(0, &mut ts as *mut Timespec as *mut c_void); } // CLOCK_REALTIME
    unsafe {
        (*cur_time).tv_sec = ts.tv_sec as u32;
        (*cur_time).tv_nsec = ts.tv_nsec as i32;
    }
    0
}

pub extern "C" fn darwin_clock_gettime_nsec_np(clock_id: c_int) -> u64 {
    // Darwin: 0=REALTIME, 4=MONOTONIC_RAW, 6=MONOTONIC, 8=UPTIME_RAW -> Linux: 0=REALTIME, 1=MONOTONIC
    let linux_clk = if clock_id == 0 { 0 } else { 1 };
    let mut ts = Timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { clock_gettime(linux_clk, &mut ts as *mut Timespec as *mut c_void); }
    (ts.tv_sec.max(0) as u64).saturating_mul(1_000_000_000).saturating_add(ts.tv_nsec.max(0) as u64)
}

struct MachSemaphore {
    count: Mutex<i32>,
    cv: Condvar,
}

static NEXT_SEM_ID: AtomicU32 = AtomicU32::new(0x5000);
static SEMAPHORES: std::sync::OnceLock<Mutex<std::collections::HashMap<u32, std::sync::Arc<MachSemaphore>>>> =
    std::sync::OnceLock::new();

fn sem_map() -> &'static Mutex<std::collections::HashMap<u32, std::sync::Arc<MachSemaphore>>> {
    SEMAPHORES.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

pub extern "C" fn darwin_semaphore_create(_task: u32, out_sem: *mut u32, _policy: c_int, value: c_int) -> c_int {
    let id = NEXT_SEM_ID.fetch_add(1, Ordering::Relaxed);
    let sem = std::sync::Arc::new(MachSemaphore { count: Mutex::new(value), cv: Condvar::new() });
    sem_map().lock().unwrap().insert(id, sem);
    if !out_sem.is_null() {
        unsafe { *out_sem = id; }
    }
    0
}

pub extern "C" fn darwin_semaphore_destroy(_task: u32, sem: u32) -> c_int {
    sem_map().lock().unwrap().remove(&sem);
    0
}

pub extern "C" fn darwin_semaphore_signal(sem: u32) -> c_int {
    let s = sem_map().lock().unwrap().get(&sem).cloned();
    if let Some(s) = s {
        let mut g = s.count.lock().unwrap();
        *g += 1;
        s.cv.notify_one();
    }
    0
}

pub extern "C" fn darwin_semaphore_signal_all(sem: u32) -> c_int {
    let s = sem_map().lock().unwrap().get(&sem).cloned();
    if let Some(s) = s {
        let mut g = s.count.lock().unwrap();
        *g = (*g + 1).max(1);
        s.cv.notify_all();
    }
    0
}

pub extern "C" fn darwin_semaphore_wait(sem: u32) -> c_int {
    let s = sem_map().lock().unwrap().get(&sem).cloned();
    if let Some(s) = s {
        let mut g = s.count.lock().unwrap();
        while *g <= 0 {
            g = s.cv.wait(g).unwrap();
        }
        *g -= 1;
    }
    0
}

pub extern "C" fn darwin_semaphore_timedwait(sem: u32, sec: u32, nsec: i32) -> c_int {
    let s = sem_map().lock().unwrap().get(&sem).cloned();
    if let Some(s) = s {
        let mut g = s.count.lock().unwrap();
        if *g > 0 {
            *g -= 1;
            return 0;
        }
        let dur = std::time::Duration::new(sec as u64, nsec.clamp(0, 999_999_999) as u32);
        let (mut guard, res) = s.cv.wait_timeout_while(g, dur, |v| *v <= 0).unwrap();
        if res.timed_out() && *guard <= 0 {
            return 49; // KERN_OPERATION_TIMED_OUT
        }
        *guard -= 1;
    }
    0
}

pub extern "C" fn darwin_pid_for_task(_task: u32, pid_out: *mut c_int) -> c_int {
    if pid_out.is_null() {
        return 4; // KERN_INVALID_ARGUMENT
    }
    unsafe { *pid_out = std::process::id() as c_int; }
    0
}

pub extern "C" fn darwin_task_info(
    _task: u32,
    _flavor: u32,
    info_out: *mut u32,
    count_inout: *mut u32,
) -> c_int {
    if !info_out.is_null() && !count_inout.is_null() {
        let n = unsafe { *count_inout as usize };
        unsafe { std::ptr::write_bytes(info_out as *mut u8, 0, n * 4); }
    }
    0
}

pub extern "C" fn darwin_task_exception_ports_noop(
    _task: u32,
    _mask: u32,
    _a: usize,
    _b: usize,
    _c: usize,
    _d: usize,
) -> c_int {
    0
}

pub extern "C" fn darwin_task_swap_exception_ports(
    _task: u32,
    _exception_mask: u32,
    _new_port: u32,
    _behavior: c_int,
    _new_flavor: c_int,
    _masks: *mut u32,
    masks_cnt: *mut u32,
    _old_handlers: *mut u32,
    _old_behaviors: *mut c_int,
    _old_flavors: *mut c_int,
) -> c_int {
    if !masks_cnt.is_null() {
        unsafe { *masks_cnt = 0; }
    }
    0
}

pub extern "C" fn darwin_thread_get_exception_ports(
    _thread: u32,
    _exception_mask: u32,
    _masks: *mut u32,
    masks_cnt: *mut u32,
    _old_handlers: *mut u32,
    _old_behaviors: *mut c_int,
    _old_flavors: *mut c_int,
) -> c_int {
    if !masks_cnt.is_null() {
        unsafe { *masks_cnt = 0; }
    }
    0
}

pub extern "C" fn darwin_thread_set_exception_ports(
    _thread: u32,
    _exception_mask: u32,
    _new_port: u32,
    _behavior: c_int,
    _new_flavor: c_int,
) -> c_int {
    0
}

pub extern "C" fn darwin_task_threads(
    _target_task: u32,
    act_list: *mut *mut u32,
    act_list_cnt: *mut u32,
) -> c_int {
    if act_list.is_null() || act_list_cnt.is_null() {
        return 4; // KERN_INVALID_ARGUMENT
    }
    let mut threads: Vec<u32> = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/proc/self/task") {
        for entry in rd.flatten() {
            if let Some(tid) = entry.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) {
                threads.push(tid | 0x100);
            }
        }
    }
    if threads.is_empty() {
        threads.push(darwin_pthread_mach_thread_np(std::ptr::null_mut()));
    }
    let byte_len = (threads.len() * std::mem::size_of::<u32>()).max(4096);
    let alloc_len = (byte_len + 4095) & !4095;
    let p = crate::posix::darwin_mmap(std::ptr::null_mut(), alloc_len, 3, 0x1002, -1, 0);
    if p as isize == -1 || p.is_null() {
        return 3; // KERN_NO_SPACE
    }
    unsafe {
        std::ptr::copy_nonoverlapping(threads.as_ptr(), p as *mut u32, threads.len());
        *act_list = p as *mut u32;
        *act_list_cnt = threads.len() as u32;
    }
    0
}

pub extern "C" fn darwin_host_processor_info(
    _host: u32,
    flavor: c_int,
    out_processor_count: *mut u32,
    out_processor_info: *mut *mut i32,
    out_processor_info_cnt: *mut u32,
) -> c_int {
    if out_processor_count.is_null() || out_processor_info.is_null() || out_processor_info_cnt.is_null() {
        return 4; // KERN_INVALID_ARGUMENT
    }
    let ncpu = std::thread::available_parallelism().map(|v| v.get()).unwrap_or(4);
    let mut words: Vec<i32> = Vec::new();
    if flavor == 1 {
        // PROCESSOR_BASIC_INFO: 5 ints per CPU (cpu_type, cpu_subtype, running, slot_num, is_master)
        for i in 0..ncpu {
            words.push(0x0100_0007u32 as i32); // CPU_TYPE_X86_64
            words.push(3);                     // CPU_SUBTYPE_X86_64_ALL
            words.push(1);                     // running
            words.push(i as i32);              // slot_num
            words.push(if i == 0 { 1 } else { 0 }); // is_master
        }
    } else {
        // PROCESSOR_CPU_LOAD_INFO (flavor == 2): 4 ints per CPU (USER, SYSTEM, IDLE, NICE)
        let mut per_cpu: Vec<[i32; 4]> = Vec::with_capacity(ncpu);
        if let Ok(stat) = std::fs::read_to_string("/proc/stat") {
            for line in stat.lines() {
                if let Some(rest) = line.strip_prefix("cpu") {
                    if rest.starts_with(|c: char| c.is_ascii_digit()) {
                        let nums: Vec<u64> = rest
                            .split_whitespace()
                            .skip(1)
                            .filter_map(|s| s.parse::<u64>().ok())
                            .collect();
                        if nums.len() >= 4 {
                            per_cpu.push([
                                nums[0] as i32, // USER
                                nums[2] as i32, // SYSTEM
                                nums[3] as i32, // IDLE
                                nums[1] as i32, // NICE
                            ]);
                        }
                    }
                }
            }
        }
        while per_cpu.len() < ncpu {
            per_cpu.push([100, 50, 1000, 0]);
        }
        per_cpu.truncate(ncpu);
        for ticks in per_cpu {
            words.extend_from_slice(&ticks);
        }
    }
    let byte_len = (words.len() * std::mem::size_of::<i32>()).max(4096);
    let alloc_len = (byte_len + 4095) & !4095;
    let p = crate::posix::darwin_mmap(std::ptr::null_mut(), alloc_len, 3, 0x1002, -1, 0);
    if p as isize == -1 || p.is_null() {
        return 3; // KERN_NO_SPACE
    }
    unsafe {
        std::ptr::copy_nonoverlapping(words.as_ptr(), p as *mut i32, words.len());
        *out_processor_count = ncpu as u32;
        *out_processor_info = p as *mut i32;
        *out_processor_info_cnt = words.len() as u32;
    }
    0
}

pub extern "C" fn darwin_thread_policy_noop(_thread: u32, _flavor: u32, _info: *mut c_void, _cnt: *mut u32) -> c_int {
    0
}

static AVAILABILITY_OK: AtomicI32 = AtomicI32::new(1);

pub extern "C" fn darwin_availability_version_check(_count: u32, _versions: *const c_void) -> bool {
    AVAILABILITY_OK.load(Ordering::Relaxed) != 0
}

/// A guest `thread_local` destructor and its object.
struct TlvDtor {
    dtor: usize,
    obj: usize,
}

extern "C" fn run_tlv_dtor(raw: *mut c_void) {
    let entry = unsafe { Box::from_raw(raw as *mut TlvDtor) };
    // Guest code: arm64 programs run through the translator's invoker.
    crate::guest_call::call_c(entry.dtor, &[entry.obj as u64]);
}

/// `_tlv_atexit(dtor, obj)`: registers a C++ `thread_local` destructor. glibc's thread-exit
/// list has Darwin's semantics: it runs in reverse order when the thread exits, and for the
/// main thread from `exit()`, before `atexit` handlers.
pub extern "C" fn darwin_tlv_atexit(dtor: *const c_void, obj: *mut c_void) {
    extern "C" {
        fn __cxa_thread_atexit_impl(f: extern "C" fn(*mut c_void), obj: *mut c_void, dso: *mut c_void) -> c_int;
    }
    if dtor.is_null() {
        return;
    }
    let entry = Box::into_raw(Box::new(TlvDtor { dtor: dtor as usize, obj: obj as usize }));
    unsafe { __cxa_thread_atexit_impl(run_tlv_dtor, entry.cast(), std::ptr::null_mut()) };
}

pub extern "C" fn darwin_lchflags(_path: *const c_char, _flags: u32) -> c_int {
    0
}

pub extern "C" fn darwin_renamex_np(old: *const c_char, new: *const c_char, _flags: u32) -> c_int {
    unsafe { rename(old, new) }
}

pub extern "C" fn darwin_copyfile(from: *const c_char, to: *const c_char, _state: *mut c_void, _flags: u32) -> c_int {
    if from.is_null() || to.is_null() {
        return -1;
    }
    let f = unsafe { std::ffi::CStr::from_ptr(from).to_string_lossy() };
    let t = unsafe { std::ffi::CStr::from_ptr(to).to_string_lossy() };
    if std::fs::copy(f.as_ref(), t.as_ref()).is_ok() { 0 } else { -1 }
}

pub extern "C" fn darwin_fcopyfile(_from_fd: c_int, _to_fd: c_int, _state: *mut c_void, _flags: u32) -> c_int {
    0
}

pub extern "C" fn darwin_mach_vm_allocate(_task: u32, addr_inout: *mut u64, size: u64, flags: c_int) -> c_int {
    if addr_inout.is_null() || size == 0 { return 4; } // KERN_INVALID_ARGUMENT
    let hint = if (flags & 1) != 0 { std::ptr::null_mut() } else { unsafe { *addr_inout as *mut c_void } };
    let p = crate::posix::darwin_mmap(hint, size as usize, 3, 0x1002, -1, 0);
    if p as isize == -1 || p.is_null() { return 3; } // KERN_NO_SPACE
    unsafe { *addr_inout = p as u64; }
    0
}

pub extern "C" fn darwin_mach_vm_deallocate(_task: u32, addr: u64, size: u64) -> c_int {
    extern "C" { fn munmap(addr: *mut c_void, len: usize) -> c_int; }
    if addr != 0 && size > 0 {
        untrack_mapped_shm_region(addr, size);
        unsafe { munmap(addr as *mut c_void, size as usize); }
    }
    0
}

pub extern "C" fn darwin_mach_vm_protect(_task: u32, addr: u64, size: u64, _set_max: c_int, prot: c_int) -> c_int {
    extern "C" { fn mprotect(addr: *mut c_void, len: usize, prot: c_int) -> c_int; }
    if addr != 0 && size > 0 { unsafe { mprotect(addr as *mut c_void, size as usize, prot & 7); } }
    0
}

pub extern "C" fn darwin_mach_vm_region(
    _task: u32,
    addr_inout: *mut u64,
    size_out: *mut u64,
    _flavor: c_int,
    info_out: *mut u32,
    info_cnt: *mut u32,
    obj_name: *mut u32,
) -> c_int {
    if addr_inout.is_null() || size_out.is_null() { return 4; }
    let query = unsafe { *addr_inout };
    let Ok(maps) = std::fs::read_to_string("/proc/self/maps") else { return 1; };
    for line in maps.lines() {
        let mut parts = line.split_whitespace();
        let Some(range) = parts.next() else { continue };
        let Some(perms) = parts.next() else { continue };
        let Some((lo_s, hi_s)) = range.split_once('-') else { continue };
        let (Ok(lo), Ok(hi)) = (u64::from_str_radix(lo_s, 16), u64::from_str_radix(hi_s, 16)) else { continue };
        if hi <= query { continue; }
        let mut prot = 0u32;
        if perms.contains('r') { prot |= 1; }
        if perms.contains('w') { prot |= 2; }
        if perms.contains('x') { prot |= 4; }
        unsafe {
            *addr_inout = lo;
            *size_out = hi - lo;
            if !info_out.is_null() && !info_cnt.is_null() && *info_cnt >= 2 {
                let cnt = (*info_cnt as usize).min(16);
                std::ptr::write_bytes(info_out, 0, cnt);
                *info_out = prot;       // protection
                *info_out.add(1) = 7;   // max_protection
            }
            if !obj_name.is_null() { *obj_name = 0; }
        }
        return 0;
    }
    1 // KERN_INVALID_ADDRESS
}

pub extern "C" fn darwin_mach_vm_region_recurse(
    task: u32,
    addr_inout: *mut u64,
    size_out: *mut u64,
    _depth: *mut u32,
    info_out: *mut u32,
    info_cnt: *mut u32,
) -> c_int {
    darwin_mach_vm_region(task, addr_inout, size_out, 9, info_out, info_cnt, std::ptr::null_mut())
}

pub extern "C" fn darwin_mach_vm_read_overwrite(
    _task: u32,
    addr: u64,
    size: u64,
    data: u64,
    out_size: *mut u64,
) -> c_int {
    if size == 0 {
        if !out_size.is_null() { unsafe { *out_size = 0; } }
        return 0;
    }
    if addr < 0x1000 || data < 0x1000 { return 1; }
    unsafe {
        std::ptr::copy_nonoverlapping(addr as *const u8, data as *mut u8, size as usize);
        if !out_size.is_null() { *out_size = size; }
    }
    0
}

static DEFAULT_MALLOC_ZONE_ADDR: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

extern "C" fn zone_size(_z: *mut c_void, ptr: *const c_void) -> usize { darwin_malloc_size(ptr) }
extern "C" fn zone_malloc(_z: *mut c_void, sz: usize) -> *mut c_void {
    extern "C" { fn malloc(sz: usize) -> *mut c_void; }
    unsafe { malloc(sz) }
}
extern "C" fn zone_calloc(_z: *mut c_void, n: usize, sz: usize) -> *mut c_void {
    extern "C" { fn calloc(n: usize, sz: usize) -> *mut c_void; }
    unsafe { calloc(n, sz) }
}
extern "C" fn zone_valloc(_z: *mut c_void, sz: usize) -> *mut c_void {
    extern "C" { fn posix_memalign(memptr: *mut *mut c_void, align: usize, sz: usize) -> c_int; }
    let mut p = std::ptr::null_mut();
    unsafe { posix_memalign(&mut p, 4096, sz.max(1)); }
    p
}
extern "C" fn zone_free(_z: *mut c_void, ptr: *mut c_void) {
    extern "C" { fn free(ptr: *mut c_void); }
    unsafe { free(ptr); }
}
extern "C" fn zone_realloc(_z: *mut c_void, ptr: *mut c_void, sz: usize) -> *mut c_void {
    extern "C" { fn realloc(ptr: *mut c_void, sz: usize) -> *mut c_void; }
    unsafe { realloc(ptr, sz) }
}
extern "C" fn zone_memalign(_z: *mut c_void, align: usize, sz: usize) -> *mut c_void {
    extern "C" { fn posix_memalign(memptr: *mut *mut c_void, align: usize, sz: usize) -> c_int; }
    let mut p = std::ptr::null_mut();
    let a = align.max(8).next_power_of_two();
    unsafe { posix_memalign(&mut p, a, sz.max(1)); }
    p
}
extern "C" fn zone_free_def(_z: *mut c_void, ptr: *mut c_void, _sz: usize) { zone_free(_z, ptr); }

pub extern "C" fn darwin_malloc_zone_malloc(z: *mut c_void, sz: usize) -> *mut c_void {
    if !z.is_null() && z != darwin_malloc_default_zone_real() {
        let f = unsafe { (*(z as *const DarwinMallocZone)).malloc };
        if (f as usize) != 0 { return f(z, sz); }
    }
    zone_malloc(z, sz)
}
pub extern "C" fn darwin_malloc_zone_calloc(z: *mut c_void, n: usize, sz: usize) -> *mut c_void {
    if !z.is_null() && z != darwin_malloc_default_zone_real() {
        let f = unsafe { (*(z as *const DarwinMallocZone)).calloc };
        if (f as usize) != 0 { return f(z, n, sz); }
    }
    zone_calloc(z, n, sz)
}
pub extern "C" fn darwin_malloc_zone_valloc(z: *mut c_void, sz: usize) -> *mut c_void {
    if !z.is_null() && z != darwin_malloc_default_zone_real() {
        let f = unsafe { (*(z as *const DarwinMallocZone)).valloc };
        if (f as usize) != 0 { return f(z, sz); }
    }
    zone_valloc(z, sz)
}
pub extern "C" fn darwin_malloc_zone_realloc(z: *mut c_void, ptr: *mut c_void, sz: usize) -> *mut c_void {
    if !z.is_null() && z != darwin_malloc_default_zone_real() {
        let f = unsafe { (*(z as *const DarwinMallocZone)).realloc };
        if (f as usize) != 0 { return f(z, ptr, sz); }
    }
    zone_realloc(z, ptr, sz)
}
pub extern "C" fn darwin_malloc_zone_free(z: *mut c_void, ptr: *mut c_void) {
    if ptr.is_null() { return; }
    if !z.is_null() && z != darwin_malloc_default_zone_real() {
        let f = unsafe { (*(z as *const DarwinMallocZone)).free };
        if (f as usize) != 0 { f(z, ptr); return; }
    }
    zone_free(z, ptr)
}
pub extern "C" fn darwin_malloc_zone_memalign(z: *mut c_void, align: usize, sz: usize) -> *mut c_void {
    if !z.is_null() && z != darwin_malloc_default_zone_real() {
        let f = unsafe { (*(z as *const DarwinMallocZone)).memalign };
        if (f as usize) != 0 { return f(z, align, sz); }
    }
    zone_memalign(z, align, sz)
}

#[repr(C)]
struct DarwinMallocZone {
    reserved1: *mut c_void,
    reserved2: *mut c_void,
    size: extern "C" fn(*mut c_void, *const c_void) -> usize,
    malloc: extern "C" fn(*mut c_void, usize) -> *mut c_void,
    calloc: extern "C" fn(*mut c_void, usize, usize) -> *mut c_void,
    valloc: extern "C" fn(*mut c_void, usize) -> *mut c_void,
    free: extern "C" fn(*mut c_void, *mut c_void),
    realloc: extern "C" fn(*mut c_void, *mut c_void, usize) -> *mut c_void,
    destroy: extern "C" fn(*mut c_void),
    zone_name: *const c_char,
    batch_malloc: *const c_void,
    batch_free: *const c_void,
    introspect: *const c_void,
    version: u32,
    _pad: u32,
    memalign: extern "C" fn(*mut c_void, usize, usize) -> *mut c_void,
    free_definite_size: extern "C" fn(*mut c_void, *mut c_void, usize),
    pressure_relief: *const c_void,
}

#[repr(C)]
struct DarwinMallocIntrospection {
    enumerator: *const c_void,
    good_size: extern "C" fn(*mut c_void, usize) -> usize,
    check: extern "C" fn(*mut c_void) -> c_int,
    print: extern "C" fn(*mut c_void, c_int),
    log: extern "C" fn(*mut c_void, *mut c_void),
    force_lock: extern "C" fn(*mut c_void),
    force_unlock: extern "C" fn(*mut c_void),
    statistics: extern "C" fn(*mut c_void, *mut c_void),
    zone_locked: extern "C" fn(*mut c_void) -> c_int,
    enable_discharge_checking: *const c_void,
    disable_discharge_checking: *const c_void,
    discharge: *const c_void,
    enumerate_discharged_pointers: *const c_void,
    reinit_lock: extern "C" fn(*mut c_void),
    print_task: *const c_void,
    task_statistics: *const c_void,
}
unsafe impl Sync for DarwinMallocIntrospection {}

extern "C" fn intro_good_size(_z: *mut c_void, sz: usize) -> usize { (sz + 15) & !15 }
extern "C" fn intro_check(_z: *mut c_void) -> c_int { 1 }
extern "C" fn intro_print(_z: *mut c_void, _v: c_int) {}
extern "C" fn intro_log(_z: *mut c_void, _a: *mut c_void) {}
extern "C" fn intro_noop(_z: *mut c_void) {}
extern "C" fn intro_stats(z: *mut c_void, s: *mut c_void) { darwin_malloc_zone_statistics(z, s as *mut [usize; 4]); }
extern "C" fn intro_locked(_z: *mut c_void) -> c_int { 0 }

static DEFAULT_MALLOC_INTROSPECT: DarwinMallocIntrospection = DarwinMallocIntrospection {
    enumerator: std::ptr::null(),
    good_size: intro_good_size,
    check: intro_check,
    print: intro_print,
    log: intro_log,
    force_lock: intro_noop,
    force_unlock: intro_noop,
    statistics: intro_stats,
    zone_locked: intro_locked,
    enable_discharge_checking: std::ptr::null(),
    disable_discharge_checking: std::ptr::null(),
    discharge: std::ptr::null(),
    enumerate_discharged_pointers: std::ptr::null(),
    reinit_lock: intro_noop,
    print_task: std::ptr::null(),
    task_statistics: std::ptr::null(),
};

extern "C" fn zone_destroy_noop(_z: *mut c_void) {}

pub extern "C" fn darwin_malloc_default_zone_real() -> *mut c_void {
    *DEFAULT_MALLOC_ZONE_ADDR.get_or_init(|| {
        let z = Box::new(DarwinMallocZone {
            reserved1: std::ptr::null_mut(),
            reserved2: std::ptr::null_mut(),
            size: zone_size,
            malloc: zone_malloc,
            calloc: zone_calloc,
            valloc: zone_valloc,
            free: zone_free,
            realloc: zone_realloc,
            destroy: zone_destroy_noop,
            zone_name: b"DefaultMallocZone\0".as_ptr() as *const c_char,
            batch_malloc: std::ptr::null(),
            batch_free: std::ptr::null(),
            introspect: (&DEFAULT_MALLOC_INTROSPECT as *const DarwinMallocIntrospection) as *const c_void,
            version: 10,
            _pad: 0,
            memalign: zone_memalign,
            free_definite_size: zone_free_def,
            pressure_relief: std::ptr::null(),
        });
        Box::into_raw(z) as usize
    }) as *mut c_void
}

static MALLOC_ZONES_LIST: Mutex<Vec<usize>> = Mutex::new(Vec::new());

pub extern "C" fn darwin_malloc_get_all_zones(
    _task: u32,
    _reader: *const c_void,
    addresses: *mut *mut usize,
    count: *mut u32,
) -> c_int {
    let def = darwin_malloc_default_zone_real() as usize;
    let mut g = MALLOC_ZONES_LIST.lock().unwrap();
    if g.is_empty() { g.push(def); }
    let boxed = g.clone().into_boxed_slice();
    let len = boxed.len() as u32;
    let ptr = Box::into_raw(boxed) as *mut usize;
    if !addresses.is_null() { unsafe { *addresses = ptr; } }
    if !count.is_null() { unsafe { *count = len; } }
    0
}

pub extern "C" fn darwin_malloc_zone_register(zone: *mut c_void) {
    if !zone.is_null() {
        let def = darwin_malloc_default_zone_real() as usize;
        let z = zone as usize;
        let mut g = MALLOC_ZONES_LIST.lock().unwrap();
        if !g.contains(&z) { g.push(z); }
        if z != def {
            for slot in &CUSTOM_ZONE_SLOTS {
                let cur = slot.load(Ordering::Acquire);
                if cur == z { break; }
                if cur == 0 && slot.compare_exchange(0, z, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                    CUSTOM_ZONES_ACTIVE.store(true, Ordering::Release);
                    break;
                }
            }
        }
    }
}

pub extern "C" fn darwin_malloc_zone_unregister(zone: *mut c_void) {
    if !zone.is_null() {
        let z = zone as usize;
        let mut g = MALLOC_ZONES_LIST.lock().unwrap();
        g.retain(|&x| x != z);
        let mut any = false;
        for slot in &CUSTOM_ZONE_SLOTS {
            if slot.load(Ordering::Acquire) == z {
                slot.store(0, Ordering::Release);
            } else if slot.load(Ordering::Acquire) != 0 {
                any = true;
            }
        }
        if !any {
            CUSTOM_ZONES_ACTIVE.store(false, Ordering::Release);
        }
    }
}

pub extern "C" fn darwin_malloc_set_zone_name(zone: *mut c_void, name: *const c_char) {
    if !zone.is_null() {
        unsafe { (*(zone as *mut DarwinMallocZone)).zone_name = name; }
    }
}

pub extern "C" fn darwin_malloc_get_zone_name(zone: *mut c_void) -> *const c_char {
    if zone.is_null() { return std::ptr::null(); }
    unsafe { (*(zone as *const DarwinMallocZone)).zone_name }
}

pub extern "C" fn darwin_malloc_zone_from_ptr(ptr: *const c_void) -> *mut c_void {
    if ptr.is_null() {
        return std::ptr::null_mut();
    }
    let def = darwin_malloc_default_zone_real();
    let zones: Vec<usize> = MALLOC_ZONES_LIST.lock().unwrap().clone();
    for za in zones {
        let z = za as *mut c_void;
        if z.is_null() || z == def { continue; }
        let sz_fn = unsafe { (*(z as *const DarwinMallocZone)).size };
        if (sz_fn as usize) != 0 && sz_fn(z, ptr) != 0 {
            return z;
        }
    }
    def
}

pub extern "C" fn darwin_malloc_create_zone(_start_size: usize, _flags: u32) -> *mut c_void {
    darwin_malloc_default_zone_real()
}

pub extern "C" fn darwin_ctermid_r(buf: *mut c_char) -> *mut c_char {
    if !buf.is_null() {
        unsafe { std::ptr::copy_nonoverlapping(b"/dev/tty\0".as_ptr(), buf as *mut u8, 9); }
    }
    buf
}

pub extern "C" fn darwin_mac_syscall(_policy: *const c_char, _call: c_int, _arg: *mut c_void) -> c_int {
    0
}

static SANDBOX_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub extern "C" fn darwin_sandbox_init(_profile: *const c_char, _flags: u64, errorbuf: *mut *mut c_char) -> c_int {
    if !errorbuf.is_null() { unsafe { *errorbuf = std::ptr::null_mut(); } }
    SANDBOX_ACTIVE.store(true, Ordering::Release);
    0
}

pub extern "C" fn darwin_sandbox_init_with_params(_profile: *const c_char, _flags: u64, _params: *const *const c_char, errorbuf: *mut *mut c_char) -> c_int {
    if !errorbuf.is_null() { unsafe { *errorbuf = std::ptr::null_mut(); } }
    SANDBOX_ACTIVE.store(true, Ordering::Release);
    0
}

pub extern "C" fn darwin_sandbox_free_error(_errorbuf: *mut c_char) {}

#[repr(C)]
struct DarwinSandboxProfile {
    builtin: *mut c_char,
    data: *mut u8,
    size: usize,
}

static SANDBOX_PROFILE_BYTES: [u8; 8] = [0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];

pub extern "C" fn darwin_sandbox_create_params() -> *mut c_void {
    Box::into_raw(Box::new(0u64)) as *mut c_void
}

pub extern "C" fn darwin_sandbox_set_param(_params: *mut c_void, _key: *const c_char, _val: *const c_char) -> c_int {
    0
}

pub extern "C" fn darwin_sandbox_free_params(params: *mut c_void) {
    if (params as usize) > 0x1000 {
        unsafe { drop(Box::from_raw(params as *mut u64)); }
    }
}

pub extern "C" fn darwin_sandbox_compile_string(
    _data: *const c_char,
    _params: *const c_void,
    errorbuf: *mut *mut c_char,
) -> *mut c_void {
    if !errorbuf.is_null() { unsafe { *errorbuf = std::ptr::null_mut(); } }
    Box::into_raw(Box::new(DarwinSandboxProfile {
        builtin: std::ptr::null_mut(),
        data: SANDBOX_PROFILE_BYTES.as_ptr() as *mut u8,
        size: SANDBOX_PROFILE_BYTES.len(),
    })) as *mut c_void
}

pub extern "C" fn darwin_sandbox_apply(_profile: *const c_void) -> c_int {
    SANDBOX_ACTIVE.store(true, Ordering::Release);
    0
}

pub extern "C" fn darwin_sandbox_free_profile(profile: *mut c_void) {
    if (profile as usize) > 0x1000 {
        unsafe { drop(Box::from_raw(profile as *mut DarwinSandboxProfile)); }
    }
}

pub extern "C" fn darwin_sandbox_check(_pid: c_int, op: *const c_char, _ty: c_int) -> c_int {
    // Apple libsandbox semantics: `op == NULL` queries whether the process is sandboxed (1=yes, 0=no);
    // `op != NULL` queries whether a specific operation is filtered/denied (0=allowed).
    if op.is_null() {
        i32::from(SANDBOX_ACTIVE.load(Ordering::Acquire))
    } else {
        0
    }
}

pub extern "C" fn darwin_csr_get_active_config(config: *mut u32) -> c_int {
    if !config.is_null() { unsafe { *config = 0; } }
    0
}

pub extern "C" fn darwin_csr_check(_mask: u32) -> c_int {
    0
}

#[repr(C)]
struct NwPathMonitor {
    magic: u64,
    handler: *mut c_void,
    queue: *mut c_void,
    cancelled: bool,
}

static NW_SATISFIED_PATH: u64 = 0x4e57_5041_5448_0001;

pub extern "C" fn darwin_nw_path_monitor_create() -> *mut c_void {
    Box::into_raw(Box::new(NwPathMonitor {
        magic: 0x4e57_4d4f_4e00_0001,
        handler: std::ptr::null_mut(),
        queue: std::ptr::null_mut(),
        cancelled: false,
    })) as *mut c_void
}

pub extern "C" fn darwin_nw_path_monitor_create_with_type(_if_type: c_int) -> *mut c_void {
    darwin_nw_path_monitor_create()
}

pub extern "C" fn darwin_nw_path_monitor_set_queue(mon: *mut c_void, q: *mut c_void) {
    if !mon.is_null() { unsafe { (*(mon as *mut NwPathMonitor)).queue = q; } }
}

pub extern "C" fn darwin_nw_path_monitor_set_update_handler(mon: *mut c_void, handler: *mut c_void) {
    if !mon.is_null() { unsafe { (*(mon as *mut NwPathMonitor)).handler = handler; } }
}

pub extern "C" fn darwin_nw_path_monitor_start(mon: *mut c_void) {
    if mon.is_null() { return; }
    let m = unsafe { &*(mon as *const NwPathMonitor) };
    if !m.handler.is_null() && !m.cancelled {
        // Apple Block_literal_1 layout: { isa, flags, reserved, invoke(block, path), descriptor }
        let invoke_ptr = unsafe { *((m.handler as *const usize).add(2)) };
        if invoke_ptr > 0x1000 {
            let f: extern "C" fn(*mut c_void, *const c_void) = unsafe { std::mem::transmute(invoke_ptr) };
            f(m.handler, (&NW_SATISFIED_PATH as *const u64) as *const c_void);
        }
    }
}

pub extern "C" fn darwin_nw_path_monitor_cancel(mon: *mut c_void) {
    if !mon.is_null() { unsafe { (*(mon as *mut NwPathMonitor)).cancelled = true; } }
}

pub extern "C" fn darwin_nw_path_get_status(_path: *const c_void) -> c_int {
    1 // nw_path_status_satisfied
}

pub extern "C" fn darwin_nw_path_uses_interface_type(_path: *const c_void, if_type: c_int) -> bool {
    if_type == 1 || if_type == 3 // wifi or wired ethernet
}

pub extern "C" fn darwin_nw_path_is_expensive(_path: *const c_void) -> bool { false }
pub extern "C" fn darwin_nw_path_is_constrained(_path: *const c_void) -> bool { false }
pub extern "C" fn darwin_nw_retain(obj: *mut c_void) -> *mut c_void { obj }
pub extern "C" fn darwin_nw_release(_obj: *mut c_void) {}

pub extern "C" fn darwin_host_page_size(_host: u32, page_size: *mut usize) -> c_int {
    if !page_size.is_null() { unsafe { *page_size = 4096; } }
    0
}

pub extern "C" fn darwin_host_statistics64(
    _host: u32,
    flavor: c_int,
    info_out: *mut u32,
    count_inout: *mut u32,
) -> c_int {
    if info_out.is_null() || count_inout.is_null() { return 4; }
    let n = unsafe { (*count_inout as usize).min(64) };
    for i in 0..n { unsafe { *info_out.add(i) = 0; } }
    // HOST_VM_INFO64 (4): populate real page counts from `/proc/meminfo`
    if flavor == 4 && n >= 4 {
        let mut free_kb = 0u64;
        let mut avail_kb = 0u64;
        let mut active_kb = 0u64;
        let mut inactive_kb = 0u64;
        if let Ok(s) = std::fs::read_to_string("/proc/meminfo") {
            for line in s.lines() {
                let val = |pfx: &str| line.strip_prefix(pfx).and_then(|r| r.split_whitespace().next()?.parse::<u64>().ok());
                if let Some(v) = val("MemFree:") { free_kb = v; }
                else if let Some(v) = val("MemAvailable:") { avail_kb = v; }
                else if let Some(v) = val("Active:") { active_kb = v; }
                else if let Some(v) = val("Inactive:") { inactive_kb = v; }
            }
        }
        unsafe {
            *info_out.add(0) = (free_kb / 4) as u32;     // free_count
            *info_out.add(1) = (active_kb / 4) as u32;   // active_count
            *info_out.add(2) = (inactive_kb / 4) as u32; // inactive_count
            *info_out.add(3) = ((avail_kb / 8) / 4) as u32; // wire_count approx
        }
    }
    0
}

pub extern "C" fn darwin_host_info(
    _host: u32,
    _flavor: c_int,
    info_out: *mut u32,
    count_inout: *mut u32,
) -> c_int {
    if info_out.is_null() || count_inout.is_null() { return 4; }
    let n = unsafe { (*count_inout as usize).min(32) };
    for i in 0..n { unsafe { *info_out.add(i) = 0; } }
    let ncpu = std::thread::available_parallelism().map(|v| v.get() as u32).unwrap_or(8);
    if n >= 6 {
        unsafe {
            *info_out.add(0) = ncpu; // max_cpus
            *info_out.add(1) = ncpu; // avail_cpus
            *info_out.add(2) = u32::MAX; // memory_size
            *info_out.add(3) = 0x0100_0007; // cpu_type
            *info_out.add(4) = 3; // cpu_subtype
            *info_out.add(5) = ncpu; // physical_cpu
        }
    }
    0
}

pub fn register_mach_sys_symbols(syms: &mut std::collections::HashMap<&'static str, usize>) {
    syms.insert("_mach_task_self_", std::ptr::addr_of!(MACH_TASK_SELF_GLOBAL) as usize);
    syms.insert("_task_self_trap", crate::mach_ipc::task_self_trap as *const () as usize);
    syms.insert("_fileport_makeport", crate::mach_ipc::fileport_makeport as *const () as usize);
    syms.insert("_fileport_makefd", crate::mach_ipc::fileport_makefd as *const () as usize);
    syms.insert("_NDR_record", std::ptr::addr_of!(NDR_RECORD_GLOBAL) as usize);
    syms.insert("_voucher_mach_msg_set", darwin_notify_ok_1 as *const () as usize);
    syms.insert("_voucher_mach_msg_adopt", darwin_notify_ok_1 as *const () as usize);
    syms.insert("_voucher_mach_msg_clear", darwin_notify_ok_1 as *const () as usize);
    syms.insert("_voucher_mach_msg_revert", darwin_notify_ok_1 as *const () as usize);
    syms.insert("_mach_port_construct", crate::mach_ipc::mach_port_construct as *const () as usize);
    syms.insert("_mach_port_destruct", crate::mach_ipc::mach_port_destruct as *const () as usize);
    syms.insert("_mach_port_destroy", crate::mach_ipc::mach_port_destroy as *const () as usize);
    syms.insert("_mach_port_mod_refs", crate::mach_ipc::mach_port_mod_refs as *const () as usize);
    syms.insert("_mach_port_insert_right", crate::mach_ipc::mach_port_insert_right as *const () as usize);
    syms.insert("_mach_port_extract_right", crate::mach_ipc::mach_port_extract_right as *const () as usize);
    syms.insert("_mach_port_insert_member", crate::mach_ipc::mach_port_insert_member as *const () as usize);
    syms.insert("_mach_port_extract_member", crate::mach_ipc::mach_port_extract_member as *const () as usize);
    syms.insert("_mach_port_move_member", crate::mach_ipc::mach_port_move_member as *const () as usize);
    syms.insert("_mach_port_request_notification", crate::mach_ipc::mach_port_request_notification as *const () as usize);
    syms.insert("_mach_port_peek", crate::mach_ipc::mach_port_peek as *const () as usize);
    syms.insert("_task_get_special_port", crate::mach_ipc::task_get_special_port as *const () as usize);
    syms.insert("_task_set_special_port", crate::mach_ipc::task_set_special_port as *const () as usize);
    syms.insert("_bootstrap_port", (&crate::mach_ipc::BOOTSTRAP_PORT as *const u32) as usize);
    syms.insert("_bootstrap_check_in", crate::mach_ipc::bootstrap_check_in as *const () as usize);
    syms.insert("_bootstrap_look_up", crate::mach_ipc::bootstrap_look_up as *const () as usize);
    syms.insert("_bootstrap_register", crate::mach_ipc::bootstrap_register as *const () as usize);
    syms.insert("_bootstrap_register2", crate::mach_ipc::bootstrap_register as *const () as usize);
    syms.insert("_bootstrap_strerror", crate::mach_ipc::mach_error_string as *const () as usize);
    syms.insert("_mach_port_get_refs", crate::mach_ipc::mach_port_get_refs as *const () as usize);
    syms.insert("_mach_port_type", crate::mach_ipc::mach_port_type as *const () as usize);
    syms.insert("_mach_port_get_attributes", crate::mach_ipc::mach_port_get_attributes as *const () as usize);
    syms.insert("_mach_port_set_attributes", crate::mach_ipc::mach_port_set_attributes as *const () as usize);
    syms.insert("_mach_msg_destroy", crate::mach_ipc::mach_msg_destroy as *const () as usize);
    syms.insert("_mach_msg_send", crate::mach_ipc::mach_msg_send as *const () as usize);
    syms.insert("_mach_error_string", crate::mach_ipc::mach_error_string as *const () as usize);
    syms.insert("_mach_vm_allocate", darwin_mach_vm_allocate as *const () as usize);
    syms.insert("_mach_vm_deallocate", darwin_mach_vm_deallocate as *const () as usize);
    syms.insert("_mach_vm_protect", darwin_mach_vm_protect as *const () as usize);
    syms.insert("_mach_vm_region", darwin_mach_vm_region as *const () as usize);
    syms.insert("_mach_vm_region_recurse", darwin_mach_vm_region_recurse as *const () as usize);
    syms.insert("_mach_vm_read_overwrite", darwin_mach_vm_read_overwrite as *const () as usize);
    syms.insert("_vm_read_overwrite", darwin_mach_vm_read_overwrite as *const () as usize);
    syms.insert("_mach_make_memory_entry_64", darwin_mach_make_memory_entry_64 as *const () as usize);
    syms.insert("_mach_vm_map", darwin_mach_vm_map as *const () as usize);
    syms.insert("_vm_map", darwin_mach_vm_map as *const () as usize);
    syms.insert("_mach_vm_behavior_set", darwin_mach_vm_behavior_set as *const () as usize);
    syms.insert("_vm_allocate", darwin_mach_vm_allocate as *const () as usize);
    syms.insert("_vm_deallocate", darwin_mach_vm_deallocate as *const () as usize);
    syms.insert("_vm_protect", darwin_mach_vm_protect as *const () as usize);
    syms.insert("_vm_region_64", darwin_mach_vm_region as *const () as usize);
    syms.insert("_vm_page_size", std::ptr::addr_of!(VM_PAGE_SIZE_GLOBAL) as usize);
    syms.insert("_vm_page_mask", std::ptr::addr_of!(VM_PAGE_MASK_GLOBAL) as usize);
    syms.insert("_vm_page_shift", std::ptr::addr_of!(VM_PAGE_SHIFT_GLOBAL) as usize);
    syms.insert("_vm_kernel_page_size", std::ptr::addr_of!(VM_PAGE_SIZE_GLOBAL) as usize);
    syms.insert("_vm_kernel_page_mask", std::ptr::addr_of!(VM_PAGE_MASK_GLOBAL) as usize);
    syms.insert("_vm_kernel_page_shift", std::ptr::addr_of!(VM_PAGE_SHIFT_GLOBAL) as usize);
    syms.insert("_sys_nerr", (&SYS_NERR_GLOBAL as *const c_int) as usize);
    syms.insert("__dispatch_main_q", std::ptr::addr_of!(DISPATCH_MAIN_Q) as usize);
    syms.insert("_dispatch_once", dispatch_once_block as *const () as usize);
    syms.insert("_dispatch_async", dispatch_async_block as *const () as usize);
    syms.insert("_dispatch_sync", dispatch_sync_block as *const () as usize);
    syms.insert("_dispatch_barrier_async", dispatch_async_block as *const () as usize);
    syms.insert("_dispatch_barrier_sync", dispatch_sync_block as *const () as usize);
    syms.insert("_dispatch_group_async", dispatch_group_async_block as *const () as usize);
    syms.insert("_dispatch_after", dispatch_after_block as *const () as usize);
    syms.insert("_dispatch_source_set_event_handler", crate::sync::dispatch_source_set_event_handler as *const () as usize);
    syms.insert("_dispatch_source_set_cancel_handler", crate::sync::dispatch_source_set_cancel_handler as *const () as usize);
    syms.insert("_dispatch_source_set_cancel_handler_f", crate::sync::dispatch_source_set_cancel_handler_f as *const () as usize);
    syms.insert("_dispatch_source_get_data", crate::sync::dispatch_source_get_data as *const () as usize);
    syms.insert("_dispatch_source_get_handle", crate::sync::dispatch_source_get_handle as *const () as usize);
    syms.insert("_dispatch_source_get_mask", crate::sync::dispatch_source_get_mask as *const () as usize);
    syms.insert("_dispatch_source_testcancel", crate::sync::dispatch_source_testcancel as *const () as usize);
    syms.insert("_dispatch_source_merge_data", crate::sync::dispatch_source_merge_data as *const () as usize);
    syms.insert("_dispatch_activate", crate::sync::dispatch_activate as *const () as usize);
    syms.insert("_dispatch_set_target_queue", crate::sync::dispatch_set_target_queue as *const () as usize);
    syms.insert("_dispatch_queue_attr_make_with_qos_class", dispatch_queue_attr_passthrough as *const () as usize);
    syms.insert("_dispatch_queue_attr_make_with_autorelease_frequency", dispatch_queue_attr_passthrough as *const () as usize);
    syms.insert("__dispatch_queue_attr_concurrent", (&crate::sync::DISPATCH_SOURCE_TYPES[0] as *const u64) as usize);
    syms.insert("__dispatch_source_type_memorypressure", (&crate::sync::DISPATCH_SOURCE_TYPES[1] as *const u64) as usize);
    syms.insert("__dispatch_source_type_timer", (&crate::sync::DISPATCH_SOURCE_TYPES[2] as *const u64) as usize);
    syms.insert("__dispatch_source_type_read", (&crate::sync::DISPATCH_SOURCE_TYPES[3] as *const u64) as usize);
    syms.insert("__dispatch_source_type_write", (&crate::sync::DISPATCH_SOURCE_TYPES[4] as *const u64) as usize);
    syms.insert("__dispatch_source_type_mach_recv", (&crate::sync::DISPATCH_SOURCE_TYPES[5] as *const u64) as usize);
    syms.insert("__dispatch_source_type_proc", (&crate::sync::DISPATCH_SOURCE_TYPES[6] as *const u64) as usize);
    syms.insert("__dispatch_source_type_vnode", (&crate::sync::DISPATCH_SOURCE_TYPES[7] as *const u64) as usize);
    syms.insert("__dispatch_source_type_signal", (&crate::sync::DISPATCH_SOURCE_TYPES[8] as *const u64) as usize);
    syms.insert("__dispatch_source_type_data_add", (&crate::sync::DISPATCH_SOURCE_TYPES[9] as *const u64) as usize);
    syms.insert("__dispatch_source_type_data_or", (&crate::sync::DISPATCH_SOURCE_TYPES[10] as *const u64) as usize);
    syms.insert("_audit_token_to_pid", darwin_audit_token_to_pid as *const () as usize);
    syms.insert("_audit_token_to_euid", darwin_audit_token_to_euid as *const () as usize);
    syms.insert("_audit_token_to_egid", darwin_audit_token_to_egid as *const () as usize);
    syms.insert("_audit_token_to_ruid", darwin_audit_token_to_ruid as *const () as usize);
    syms.insert("_audit_token_to_rgid", darwin_audit_token_to_rgid as *const () as usize);
    syms.insert("_audit_token_to_auid", darwin_audit_token_to_auid as *const () as usize);
    syms.insert("_audit_token_to_asid", darwin_audit_token_to_asid as *const () as usize);
    syms.insert("_audit_token_to_pidversion", darwin_audit_token_to_pidversion as *const () as usize);
    syms.insert("_malloc_size", darwin_malloc_size as *const () as usize);
    syms.insert("_malloc_default_zone", darwin_malloc_default_zone_real as *const () as usize);
    syms.insert("_malloc_default_purgeable_zone", darwin_malloc_default_zone_real as *const () as usize);
    syms.insert("_malloc_get_all_zones", darwin_malloc_get_all_zones as *const () as usize);
    syms.insert("_malloc_zone_register", darwin_malloc_zone_register as *const () as usize);
    syms.insert("_malloc_zone_unregister", darwin_malloc_zone_unregister as *const () as usize);
    syms.insert("_malloc_set_zone_name", darwin_malloc_set_zone_name as *const () as usize);
    syms.insert("_malloc_get_zone_name", darwin_malloc_get_zone_name as *const () as usize);
    syms.insert("_malloc_zone_from_ptr", darwin_malloc_zone_from_ptr as *const () as usize);
    syms.insert("_malloc_create_zone", darwin_malloc_create_zone as *const () as usize);
    syms.insert("_malloc_destroy_zone", zone_destroy_noop as *const () as usize);
    syms.insert("_malloc_zone_malloc", darwin_malloc_zone_malloc as *const () as usize);
    syms.insert("_malloc_zone_calloc", darwin_malloc_zone_calloc as *const () as usize);
    syms.insert("_malloc_zone_valloc", darwin_malloc_zone_valloc as *const () as usize);
    syms.insert("_malloc_zone_realloc", darwin_malloc_zone_realloc as *const () as usize);
    syms.insert("_malloc_zone_free", darwin_malloc_zone_free as *const () as usize);
    syms.insert("_malloc_zone_memalign", darwin_malloc_zone_memalign as *const () as usize);
    syms.insert("_malloc_zone_statistics", darwin_malloc_zone_statistics as *const () as usize);
    syms.insert("_sysctl", darwin_sysctl as *const () as usize);
    syms.insert("_sysctlnametomib", crate::sysctl_db::darwin_sysctlnametomib as *const () as usize);
    syms.insert("_proc_pid_rusage", darwin_proc_pid_rusage as *const () as usize);
    syms.insert("_pthread_threadid_np", darwin_pthread_threadid_np as *const () as usize);
    syms.insert("_pthread_mach_thread_np", darwin_pthread_mach_thread_np as *const () as usize);
    syms.insert("_pthread_from_mach_thread_np", darwin_pthread_from_mach_thread_np as *const () as usize);
    syms.insert("_pthread_set_qos_class_self_np", darwin_pthread_set_qos_class_self_np as *const () as usize);
    syms.insert("_pthread_setname_np", darwin_pthread_setname_np as *const () as usize);
    syms.insert("_pthread_getname_np", darwin_pthread_getname_np as *const () as usize);
    syms.insert("_pthread_get_stackaddr_np", darwin_pthread_get_stackaddr_np as *const () as usize);
    syms.insert("_pthread_get_stacksize_np", darwin_pthread_get_stacksize_np as *const () as usize);
    syms.insert("_posix_spawn_file_actions_init", darwin_posix_spawn_file_actions_init as *const () as usize);
    syms.insert("_posix_spawn_file_actions_destroy", darwin_posix_spawn_file_actions_destroy as *const () as usize);
    syms.insert("_posix_spawn_file_actions_adddup2", darwin_posix_spawn_file_actions_adddup2 as *const () as usize);
    syms.insert("_posix_spawn_file_actions_addclose", darwin_posix_spawn_file_actions_addclose as *const () as usize);
    syms.insert("_posix_spawn_file_actions_addopen", darwin_posix_spawn_file_actions_addopen as *const () as usize);
    syms.insert("_posix_spawn_file_actions_addchdir", darwin_posix_spawn_file_actions_addchdir_np as *const () as usize);
    syms.insert("_posix_spawn_file_actions_addchdir_np", darwin_posix_spawn_file_actions_addchdir_np as *const () as usize);
    syms.insert("_posix_spawn_file_actions_addinherit_np", darwin_posix_spawn_addinherit as *const () as usize);
    syms.insert("_posix_spawnattr_init", darwin_posix_spawnattr_init as *const () as usize);
    syms.insert("_posix_spawnattr_destroy", darwin_posix_spawnattr_destroy as *const () as usize);
    syms.insert("_posix_spawnattr_setflags", darwin_posix_spawnattr_setflags as *const () as usize);
    syms.insert("_posix_spawnattr_getflags", darwin_posix_spawnattr_getflags as *const () as usize);
    syms.insert("_posix_spawnattr_setpgroup", darwin_posix_spawnattr_setpgroup as *const () as usize);
    syms.insert("_posix_spawnattr_setsigmask", darwin_posix_spawnattr_noop as *const () as usize);
    syms.insert("_posix_spawnattr_setsigdefault", darwin_posix_spawnattr_noop as *const () as usize);
    syms.insert("_posix_spawnattr_setbinpref_np", darwin_posix_spawnattr_noop as *const () as usize);
    syms.insert("_posix_spawnattr_set_qos_class_np", darwin_posix_spawnattr_noop as *const () as usize);
    syms.insert("_posix_spawnattr_set_csm_np", darwin_posix_spawnattr_noop as *const () as usize);
    syms.insert("_posix_spawnattr_setspecialport_np", darwin_posix_spawnattr_noop as *const () as usize);
    syms.insert("_posix_spawnattr_setexceptionports_np", darwin_posix_spawnattr_noop as *const () as usize);
    syms.insert("_posix_spawn", darwin_posix_spawn as *const () as usize);
    syms.insert("_posix_spawnp", darwin_posix_spawnp as *const () as usize);
    syms.insert("_responsibility_get_pid_responsible_for_pid", darwin_responsibility_get_pid as *const () as usize);
    syms.insert("_responsibility_spawnattrs_setdisclaim", darwin_responsibility_setdisclaim as *const () as usize);
    syms.insert("_thread_get_state", darwin_thread_get_state as *const () as usize);
    syms.insert("_thread_set_state", darwin_thread_set_state as *const () as usize);
    syms.insert("_thread_suspend", darwin_thread_suspend_resume as *const () as usize);
    syms.insert("_thread_resume", darwin_thread_suspend_resume as *const () as usize);
    syms.insert("_thread_terminate", darwin_thread_terminate as *const () as usize);
    syms.insert("_thread_switch", darwin_thread_switch as *const () as usize);
    syms.insert("_swtch_pri", darwin_swtch_pri as *const () as usize);
    syms.insert("_swtch", darwin_swtch as *const () as usize);
    syms.insert("_thread_info", darwin_thread_info as *const () as usize);
    syms.insert("_thread_get_exception_ports", darwin_thread_get_exception_ports as *const () as usize);
    syms.insert("_thread_set_exception_ports", darwin_thread_set_exception_ports as *const () as usize);
    syms.insert("_os_signpost_id_generate", darwin_os_signpost_id_generate as *const () as usize);
    syms.insert("_os_signpost_id_make_with_pointer", darwin_os_signpost_id_make_with_pointer as *const () as usize);
    syms.insert("_os_signpost_enabled", darwin_os_signpost_enabled as *const () as usize);
    syms.insert("__os_signpost_emit_with_name_impl", darwin_os_log_noop as *const () as usize);
    syms.insert("__os_log_impl", darwin_os_log_noop as *const () as usize);
    syms.insert("__os_log_error_impl", darwin_os_log_noop as *const () as usize);
    syms.insert("__os_log_fault_impl", darwin_os_log_noop as *const () as usize);
    syms.insert("__os_log_debug_impl", darwin_os_log_noop as *const () as usize);
    syms.insert("__os_log_default", (&OS_LOG_DEFAULT_OBJ as *const u64) as usize);
    syms.insert("___atomic_load", darwin_atomic_load as *const () as usize);
    syms.insert("___atomic_store", darwin_atomic_store as *const () as usize);
    syms.insert("___atomic_exchange", darwin_atomic_exchange as *const () as usize);
    syms.insert("___atomic_compare_exchange", darwin_atomic_compare_exchange as *const () as usize);
    syms.insert("___atomic_is_lock_free", darwin_atomic_is_lock_free as *const () as usize);
    syms.insert("_notify_register_dispatch", darwin_notify_register_dispatch as *const () as usize);
    syms.insert("_notify_register_file_descriptor", darwin_notify_register_file_descriptor as *const () as usize);
    syms.insert("_notify_register_check", darwin_notify_register_check as *const () as usize);
    syms.insert("_notify_get_state", darwin_notify_get_state as *const () as usize);
    syms.insert("_notify_set_state", darwin_notify_ok_2 as *const () as usize);
    syms.insert("_notify_check", darwin_notify_check as *const () as usize);
    syms.insert("_notify_cancel", darwin_notify_cancel as *const () as usize);
    syms.insert("_notify_post", darwin_notify_ok_1 as *const () as usize);
    syms.insert("_pthread_atfork", darwin_pthread_atfork as *const () as usize);
    syms.insert("_uuid_generate", darwin_uuid_generate as *const () as usize);
    syms.insert("_uuid_generate_random", darwin_uuid_generate as *const () as usize);
    syms.insert("_uuid_generate_time", darwin_uuid_generate as *const () as usize);
    syms.insert("_uuid_clear", darwin_uuid_clear as *const () as usize);
    syms.insert("_uuid_copy", darwin_uuid_copy as *const () as usize);
    syms.insert("_uuid_compare", darwin_uuid_compare as *const () as usize);
    syms.insert("_uuid_is_null", darwin_uuid_is_null as *const () as usize);
    syms.insert("_uuid_parse", darwin_uuid_parse as *const () as usize);
    syms.insert("_uuid_unparse", darwin_uuid_unparse as *const () as usize);
    syms.insert("_uuid_unparse_upper", darwin_uuid_unparse as *const () as usize);
    syms.insert("_uuid_unparse_lower", darwin_uuid_unparse_lower as *const () as usize);
    syms.insert("__dirhelper", darwin_dirhelper as *const () as usize);
    syms.insert("_gethostuuid", darwin_gethostuuid as *const () as usize);
    syms.insert("_host_get_clock_service", darwin_host_get_clock_service as *const () as usize);
    syms.insert("_host_page_size", darwin_host_page_size as *const () as usize);
    syms.insert("_host_statistics", darwin_host_statistics64 as *const () as usize);
    syms.insert("_host_statistics64", darwin_host_statistics64 as *const () as usize);
    syms.insert("_host_info", darwin_host_info as *const () as usize);
    syms.insert("_host_processor_info", darwin_host_processor_info as *const () as usize);
    syms.insert("_clock_get_time", darwin_clock_get_time as *const () as usize);
    syms.insert("_clock_gettime_nsec_np", darwin_clock_gettime_nsec_np as *const () as usize);
    syms.insert("_semaphore_create", darwin_semaphore_create as *const () as usize);
    syms.insert("_semaphore_destroy", darwin_semaphore_destroy as *const () as usize);
    syms.insert("_semaphore_signal", darwin_semaphore_signal as *const () as usize);
    syms.insert("_semaphore_signal_all", darwin_semaphore_signal_all as *const () as usize);
    syms.insert("_semaphore_wait", darwin_semaphore_wait as *const () as usize);
    syms.insert("_semaphore_timedwait", darwin_semaphore_timedwait as *const () as usize);
    syms.insert("_pid_for_task", darwin_pid_for_task as *const () as usize);
    syms.insert("_task_info", darwin_task_info as *const () as usize);
    syms.insert("_task_threads", darwin_task_threads as *const () as usize);
    syms.insert("_task_get_exception_ports", darwin_task_exception_ports_noop as *const () as usize);
    syms.insert("_task_set_exception_ports", darwin_task_exception_ports_noop as *const () as usize);
    syms.insert("_task_swap_exception_ports", darwin_task_swap_exception_ports as *const () as usize);
    syms.insert("_thread_policy_get", darwin_thread_policy_noop as *const () as usize);
    syms.insert("_thread_policy_set", darwin_thread_policy_noop as *const () as usize);
    syms.insert("_task_policy_get", darwin_thread_policy_noop as *const () as usize);
    syms.insert("_task_policy_set", darwin_thread_policy_noop as *const () as usize);
    syms.insert("__availability_version_check", darwin_availability_version_check as *const () as usize);
    syms.insert("__tlv_atexit", darwin_tlv_atexit as *const () as usize);
    syms.insert("_lchflags", darwin_lchflags as *const () as usize);
    syms.insert("_renamex_np", darwin_renamex_np as *const () as usize);
    syms.insert("_copyfile", darwin_copyfile as *const () as usize);
    syms.insert("_fcopyfile", darwin_fcopyfile as *const () as usize);
    syms.insert("_ctermid_r", darwin_ctermid_r as *const () as usize);
    syms.insert("___mac_syscall", darwin_mac_syscall as *const () as usize);
    syms.insert("_sandbox_init", darwin_sandbox_init as *const () as usize);
    syms.insert("_sandbox_init_with_parameters", darwin_sandbox_init_with_params as *const () as usize);
    syms.insert("_sandbox_free_error", darwin_sandbox_free_error as *const () as usize);
    syms.insert("_sandbox_check", darwin_sandbox_check as *const () as usize);
    syms.insert("_sandbox_check_by_audit_token", darwin_sandbox_check as *const () as usize);
    syms.insert("_sandbox_create_params", darwin_sandbox_create_params as *const () as usize);
    syms.insert("_sandbox_set_param", darwin_sandbox_set_param as *const () as usize);
    syms.insert("_sandbox_free_params", darwin_sandbox_free_params as *const () as usize);
    syms.insert("_sandbox_compile_string", darwin_sandbox_compile_string as *const () as usize);
    syms.insert("_sandbox_compile_file", darwin_sandbox_compile_string as *const () as usize);
    syms.insert("_sandbox_apply", darwin_sandbox_apply as *const () as usize);
    syms.insert("_sandbox_free_profile", darwin_sandbox_free_profile as *const () as usize);
    syms.insert("_csr_get_active_config", darwin_csr_get_active_config as *const () as usize);
    syms.insert("_csr_check", darwin_csr_check as *const () as usize);
    syms.insert("_nw_path_monitor_create", darwin_nw_path_monitor_create as *const () as usize);
    syms.insert("_nw_path_monitor_create_with_type", darwin_nw_path_monitor_create_with_type as *const () as usize);
    syms.insert("_nw_path_monitor_set_queue", darwin_nw_path_monitor_set_queue as *const () as usize);
    syms.insert("_nw_path_monitor_set_update_handler", darwin_nw_path_monitor_set_update_handler as *const () as usize);
    syms.insert("_nw_path_monitor_set_cancel_handler", darwin_nw_path_monitor_set_update_handler as *const () as usize);
    syms.insert("_nw_path_monitor_start", darwin_nw_path_monitor_start as *const () as usize);
    syms.insert("_nw_path_monitor_cancel", darwin_nw_path_monitor_cancel as *const () as usize);
    syms.insert("_nw_path_get_status", darwin_nw_path_get_status as *const () as usize);
    syms.insert("_nw_path_uses_interface_type", darwin_nw_path_uses_interface_type as *const () as usize);
    syms.insert("_nw_path_is_expensive", darwin_nw_path_is_expensive as *const () as usize);
    syms.insert("_nw_path_is_constrained", darwin_nw_path_is_constrained as *const () as usize);
    syms.insert("_nw_retain", darwin_nw_retain as *const () as usize);
    syms.insert("_nw_release", darwin_nw_release as *const () as usize);
}

#[cfg(test)]
mod tlv_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    static RAN: AtomicUsize = AtomicUsize::new(0);

    extern "C" fn dtor(obj: *mut c_void) {
        RAN.fetch_add(obj as usize, Ordering::SeqCst);
    }

    #[test]
    fn tlv_destructors_run_at_thread_exit() {
        std::thread::spawn(|| {
            darwin_tlv_atexit(dtor as *const c_void, 5 as *mut c_void);
            darwin_tlv_atexit(dtor as *const c_void, 7 as *mut c_void);
            assert_eq!(RAN.load(Ordering::SeqCst), 0);
        })
        .join()
        .unwrap();
        assert_eq!(RAN.load(Ordering::SeqCst), 12);
    }
}
