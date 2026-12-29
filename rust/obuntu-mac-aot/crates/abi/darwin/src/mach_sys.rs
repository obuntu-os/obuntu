//! Extended Darwin Mach kernel, malloc zone, sysctl MIB, GCD block, and system runtime symbols.

use std::ffi::{c_char, c_int, c_void, CStr};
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
    fn getrusage(who: c_int, usage: *mut [u64; 18]) -> c_int;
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

pub extern "C" fn dispatch_once_block(predicate: *mut std::sync::atomic::AtomicI64, block: *mut c_void) {
    if !block.is_null() {
        crate::sync::once(predicate, || crate::work_blocks::run_block(block));
    }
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
    // A block with a mark after its end has no more than was asked for.
    crate::marks::size_of(ptr as usize).unwrap_or_else(|| unsafe { malloc_usable_size(ptr as *mut c_void) })
}

static DEFAULT_MALLOC_ZONE: [u64; 16] = [0; 16];

pub extern "C" fn darwin_malloc_default_zone() -> *const c_void {
    DEFAULT_MALLOC_ZONE.as_ptr() as *const c_void
}

#[repr(C)]
struct MallInfo([usize; 10]);
extern "C" {
    /// All that was asked for, what of it is in use and what is free, among others.
    fn mallinfo2() -> MallInfo;
}
/// What memory a program has: in use, and got from the system for it.
fn memory_in_use() -> (usize, usize, usize) {
    let m = unsafe { mallinfo2() }.0;
    // Only the large parts are counted one by one here.
    let (arena, mapped, mapped_size, used) = (m[0], m[3], m[4], m[7]);
    (mapped, used + mapped_size, arena + mapped_size)
}
pub extern "C" fn darwin_malloc_zone_statistics(_zone: *mut c_void, stats: *mut [usize; 4]) {
    if !stats.is_null() {
        let (parts, used, whole) = memory_in_use();
        static MOST: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let most = MOST.fetch_max(used, Ordering::Relaxed).max(used);
        unsafe { *stats = [parts, used, most, whole] };
    }
}
/// `struct mstats`: all, the parts in use and their size, and the free ones and theirs.
#[repr(C)]
pub struct MStats([usize; 5]);
pub extern "C" fn darwin_mstats() -> MStats {
    let (parts, used, whole) = memory_in_use();
    MStats([whole, parts, used, 0, whole.saturating_sub(used)])
}

/// Numeric MIB `sysctl(int *name, u_int namelen, void *oldp, size_t *oldlenp, void *newp, size_t newlen)`.
pub use crate::sysctl_db::darwin_sysctl;

pub extern "C" fn darwin_abort_report_np(fmt: *const c_char) -> ! {
    if !fmt.is_null() {
        if let Ok(s) = unsafe { CStr::from_ptr(fmt) }.to_str() {
            eprintln!("[obuntu-mac-aot] abort_report_np: {s}");
        }
    }
    std::process::abort()
}

pub extern "C" fn darwin_task_suspend(_task: u32) -> c_int { 0 }
pub extern "C" fn darwin_task_resume(_task: u32) -> c_int { 0 }
pub extern "C" fn darwin_task_create_identity_token(task: u32, token_out: *mut u32) -> c_int {
    if !token_out.is_null() {
        unsafe { *token_out = if task == 0 { crate::mach_ipc::mach_task_self() } else { task }; }
    }
    0
}
pub extern "C" fn darwin_task_identity_token_get_task_port(
    token: u32,
    _flavor: c_int,
    task_out: *mut u32,
) -> c_int {
    if !task_out.is_null() {
        unsafe { *task_out = if token == 0 { crate::mach_ipc::mach_task_self() } else { token }; }
    }
    0
}
pub extern "C" fn darwin_proc_get_wakemon_params(
    _pid: c_int,
    rate_hz: *mut c_int,
    flags: *mut c_int,
) -> c_int {
    if !rate_hz.is_null() {
        unsafe { *rate_hz = 0; }
    }
    if !flags.is_null() {
        unsafe { *flags = 0; }
    }
    0
}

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

/// A thread's number at the system; 0 if it is over.
fn number_of(thread: *mut c_void) -> u32 {
    unsafe extern "C" {
        fn pthread_self() -> usize;
        fn gettid() -> i32;
        fn dlsym(from: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    let thread = crate::threads::host_of(thread as usize) as *mut c_void;
    if thread.is_null() || thread as usize == unsafe { pthread_self() } {
        return unsafe { gettid() } as u32;
    }
    static ASK: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    match *ASK.get_or_init(|| unsafe { dlsym(std::ptr::null_mut(), c"pthread_gettid_np".as_ptr()) } as usize) {
        0 => {
            // Where glibc has kept it since before it had a function for it.
            const PLACE: usize = 720;
            unsafe { *((thread as usize + PLACE) as *const i32) }.max(0) as u32
        }
        f => {
            let f: extern "C" fn(*mut c_void) -> i32 = unsafe { std::mem::transmute(f) };
            f(thread).max(0) as u32
        }
    }
}
pub extern "C" fn darwin_pthread_mach_thread_np(thread: *mut c_void) -> u32 {
    let tid = number_of(thread);
    if tid == 0 {
        return 0;
    }
    let port = crate::mach_ipc::thread_port(tid);
    let thread = if thread.is_null() { crate::threads::current() as usize } else { thread as usize };
    mach_thread_map().lock().unwrap_or_else(|e| e.into_inner()).insert(port, thread);
    port
}

pub extern "C" fn darwin_pthread_from_mach_thread_np(port: u32) -> *mut c_void {
    if port == crate::mach_ipc::mach_thread_self() {
        return crate::threads::current().cast();
    }
    let mut all = mach_thread_map().lock().unwrap_or_else(|e| e.into_inner());
    let lives = crate::mach_ipc::thread_of_port(port).is_some_and(|t| std::path::Path::new(&format!("/proc/self/task/{t}")).exists());
    if !lives {
        all.remove(&port);
    }
    all.get(&port).map_or(std::ptr::null_mut(), |&t| t as *mut c_void)
}

/// `pthread_threadid_np`: the number of a thread, the caller's if none is given.
pub extern "C" fn darwin_pthread_threadid_np(thread: *mut c_void, out: *mut u64) -> c_int {
    const EINVAL: c_int = 22;
    const ESRCH: c_int = 3;
    if out.is_null() {
        return EINVAL;
    }
    let tid = number_of(thread);
    if tid == 0 {
        return ESRCH;
    }
    unsafe { *out = tid as u64 };
    0
}

pub extern "C" fn darwin_pthread_set_qos_class_self_np(qos: u32, priority: c_int) -> c_int {
    const EINVAL: c_int = 22;
    if !matches!(qos, 0x21 | 0x19 | 0x15 | 0x11 | 0x09) || !(-15..=0).contains(&priority) {
        return EINVAL;
    }
    classes().lock().unwrap_or_else(|e| e.into_inner()).insert(unsafe { pthread_self() }, (qos, priority));
    0
}
/// The class of work threads said they do.
fn classes() -> &'static std::sync::Mutex<crate::HashMap<usize, (u32, c_int)>> {
    static CLASSES: std::sync::OnceLock<std::sync::Mutex<crate::HashMap<usize, (u32, c_int)>>> = std::sync::OnceLock::new();
    CLASSES.get_or_init(Default::default)
}
pub extern "C" fn darwin_pthread_get_qos_class_np(thread: usize, qos: *mut u32, priority: *mut c_int) -> c_int {
    let thread = crate::threads::host_of(thread);
    let said = classes().lock().unwrap_or_else(|e| e.into_inner()).get(&thread).copied();
    let (q, p) = said.unwrap_or((if crate::runloop::is_main_thread() && thread == unsafe { pthread_self() } { 0x21 } else { 0x15 }, 0));
    if !qos.is_null() {
        unsafe { *qos = q };
    }
    if !priority.is_null() {
        unsafe { *priority = p };
    }
    0
}
pub extern "C" fn darwin_qos_class_self() -> u32 {
    let mut qos = 0;
    darwin_pthread_get_qos_class_np(unsafe { pthread_self() }, &mut qos, std::ptr::null_mut());
    qos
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
    let thread = crate::threads::host_of(thread);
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
    const DARWIN_SETSID: i16 = 0x400;
    const LINUX_SETSID: i16 = 0x80;
    let linux_flags = flags & 0x000f | if flags & DARWIN_SETSID != 0 { LINUX_SETSID } else { 0 };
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

/// `mask` is macOS's 32 bits, for `which` of glibc's two functions that take 1024.
fn spawnattr_signals(attr: *mut *mut c_void, mask: *const u32, which: unsafe extern "C" fn(*mut c_void, *const [u64; 16]) -> c_int) -> c_int {
    if attr.is_null() || mask.is_null() || unsafe { (*attr).is_null() } { return 22; }
    unsafe { which(*attr, &crate::dir_sig::darwin_to_linux_sigmask(*mask)) }
}
unsafe extern "C" {
    fn posix_spawnattr_setsigmask(attr: *mut c_void, mask: *const [u64; 16]) -> c_int;
    fn posix_spawnattr_setsigdefault(attr: *mut c_void, mask: *const [u64; 16]) -> c_int;
}
pub extern "C" fn darwin_posix_spawnattr_setsigmask(attr: *mut *mut c_void, mask: *const u32) -> c_int {
    spawnattr_signals(attr, mask, posix_spawnattr_setsigmask)
}
pub extern "C" fn darwin_posix_spawnattr_setsigdefault(attr: *mut *mut c_void, mask: *const u32) -> c_int {
    spawnattr_signals(attr, mask, posix_spawnattr_setsigdefault)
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

pub(crate) fn unwrap_spawn_handle(ptr: *const c_void) -> *const c_void {
    if ptr.is_null() {
        std::ptr::null()
    } else {
        unsafe { *(ptr as *const *const c_void) }
    }
}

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
/// `thread_info`: how long a thread has run and whether it does, or what it goes by.
pub extern "C" fn darwin_thread_info(thread: u32, flavor: c_int, out: *mut u32, count: *mut u32) -> c_int {
    const INVALID_ARGUMENT: c_int = 4;
    const BASIC: c_int = 3;
    const IDENTIFIER: c_int = 4;
    if out.is_null() || count.is_null() {
        return INVALID_ARGUMENT;
    }
    let Some(tid) = crate::mach_ipc::thread_of_port(thread) else { return INVALID_ARGUMENT };
    let room = unsafe { *count } as usize;
    let give = |words: &[u32]| {
        if room < words.len() {
            return INVALID_ARGUMENT;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(words.as_ptr(), out, words.len());
            *count = words.len() as u32;
        }
        0
    };
    match flavor {
        BASIC => {
            let Ok(stat) = std::fs::read_to_string(format!("/proc/self/task/{tid}/stat")) else { return INVALID_ARGUMENT };
            // After the name, which may have anything in it: the state, and 11 on the times.
            let rest: Vec<&str> = stat.rsplit_once(") ").map_or("", |s| s.1).split(' ').collect();
            let time = |i: usize| {
                const TICKS: u64 = 100;
                let t: u64 = rest.get(i).and_then(|t| t.parse().ok()).unwrap_or(0);
                [(t / TICKS) as u32, (t % TICKS * 10_000) as u32]
            };
            let ([us, uu], [ss, su]) = (time(11), time(12));
            const RUNNING: u32 = 1;
            const STOPPED: u32 = 2;
            const WAITING: u32 = 3;
            const TIMESHARE: u32 = 1;
            let state = match rest.first() {
                Some(&"R") => RUNNING,
                Some(&"T" | &"t") => STOPPED,
                _ => WAITING,
            };
            give(&[us, uu, ss, su, 0, TIMESHARE, state, 0, 0, 0])
        }
        IDENTIFIER => {
            let known = mach_thread_map().lock().unwrap_or_else(|e| e.into_inner()).get(&thread).copied().unwrap_or(0);
            give(&[tid, 0, known as u32, (known >> 32) as u32, 0, 0])
        }
        _ => INVALID_ARGUMENT,
    }
}

thread_local! {
    static GUEST_STACK_BOUNDS: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

/// RAII scope that records the active emulated guest stack `(top, size)` for the current thread
/// so `pthread_get_stackaddr_np` and `pthread_get_stacksize_np` report the guest stack (required
/// by V8, JavaScriptCore, Swift Concurrency, Go, and any runtime checking SP against stack bounds).
pub struct GuestStackScope {
    prev: (usize, usize),
}

impl Drop for GuestStackScope {
    fn drop(&mut self) {
        GUEST_STACK_BOUNDS.with(|c| c.set(self.prev));
    }
}

pub fn enter_guest_stack(top: usize, size: usize) -> GuestStackScope {
    let prev = GUEST_STACK_BOUNDS.with(|c| c.replace((top, size)));
    GuestStackScope { prev }
}

fn linux_thread_stack(thread: usize) -> (*mut c_void, usize) {
    unsafe extern "C" {
        fn pthread_self() -> usize;
        fn pthread_getattr_np(thread: usize, attr: *mut u8) -> c_int;
        fn pthread_attr_getstack(attr: *const u8, stackaddr: *mut *mut c_void, stacksize: *mut usize) -> c_int;
        fn pthread_attr_destroy(attr: *mut u8) -> c_int;
    }
    let self_tid = unsafe { pthread_self() };
    let tid = if thread == 0 { self_tid } else { crate::threads::host_of(thread) };
    if tid == self_tid {
        let (top, size) = GUEST_STACK_BOUNDS.with(|c| c.get());
        if top != 0 && size != 0 {
            return (top as *mut c_void, size);
        }
    }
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

/// What may be done with the memory at an address: read 1, written 2, run 4.
fn protection_at(at: usize) -> Option<c_int> {
    let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
    maps.lines().find_map(|l| {
        let (range, rest) = l.split_once(' ')?;
        let (from, to) = range.split_once('-')?;
        let hex = |s| usize::from_str_radix(s, 16).ok();
        (hex(from)?..hex(to)?).contains(&at).then(|| rest.bytes().take(3).zip([1, 2, 4]).filter(|(c, _)| *c != b'-').map(|(_, b)| b).sum())
    })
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
                mmap(offset_addr as *mut c_void, aligned_sz, protection_at(offset_addr as usize).unwrap_or(3), 0x11 /* MAP_SHARED | MAP_FIXED */, new_fd, 0)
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

#[repr(C)]
pub struct OsSystemVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

pub extern "C" fn darwin_os_system_version_get_current_version(ver: *mut OsSystemVersion) -> c_int {
    if ver.is_null() {
        return -1;
    }
    unsafe {
        (*ver).major = 15;
        (*ver).minor = 3;
        (*ver).patch = 0;
    }
    0
}

pub extern "C" fn darwin_asl_log(_asl: *mut c_void, _msg: *mut c_void, _level: c_int, _fmt: *const c_char) -> c_int {
    0
}

pub extern "C" fn darwin_voucher_null() -> *mut c_void {
    std::ptr::null_mut()
}

pub extern "C" fn darwin_voucher_adopt(_v: *mut c_void) -> *mut c_void {
    std::ptr::null_mut()
}

pub extern "C" fn darwin_mach_vm_behavior_set(_task: u32, _addr: u64, _size: u64, _behavior: c_int) -> c_int { 0 }

/// `voucher_mach_msg_…`: messages have no vouchers, which these say.
pub extern "C" fn darwin_no_voucher(_message: usize) -> u32 {
    0
}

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

pub use crate::task_ports::{darwin_pid_for_task, darwin_task_info};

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
                threads.push(crate::mach_ipc::thread_port(tid));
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
    const KERN_INVALID_ADDRESS: c_int = 1;
    // It takes the whole pages that hold the range.
    let from = addr & !4095;
    let len = (addr + size).next_multiple_of(4096) - from;
    let ok = size == 0 || crate::posix::darwin_mprotect(from as *mut c_void, len as usize, prot & 7) == 0;
    if ok { 0 } else { KERN_INVALID_ADDRESS }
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
    const INVALID_ADDRESS: c_int = 1;
    extern "C" {
        fn getpid() -> c_int;
        fn process_vm_readv(pid: c_int, to: *const [u64; 2], n: usize, from: *const [u64; 2], m: usize, flags: usize) -> isize;
    }
    // By the system, which knows what cannot be read.
    let got = unsafe { process_vm_readv(getpid(), &[data, size], 1, &[addr, size], 1, 0) };
    if got != size as isize {
        return INVALID_ADDRESS;
    }
    if !out_size.is_null() {
        unsafe { *out_size = size };
    }
    0
}
/// `mach_vm_read`: the same, into memory of its own.
pub extern "C" fn darwin_mach_vm_read(task: u32, addr: u64, size: u64, data: *mut u64, count: *mut u32) -> c_int {
    const INVALID_ARGUMENT: c_int = 4;
    const ANYWHERE: c_int = 1;
    if data.is_null() || count.is_null() || size > u32::MAX as u64 {
        return INVALID_ARGUMENT;
    }
    let mut at = 0;
    if size > 0 {
        let r = darwin_mach_vm_allocate(task, &mut at, size, ANYWHERE);
        let r = if r == 0 { darwin_mach_vm_read_overwrite(task, addr, size, at, std::ptr::null_mut()) } else { return r };
        if r != 0 {
            darwin_mach_vm_deallocate(task, at, size);
            return r;
        }
    }
    unsafe { (*data, *count) = (at, size as u32) };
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
    crate::notify::register(syms);
    syms.insert("_mach_task_self_", std::ptr::addr_of!(MACH_TASK_SELF_GLOBAL) as usize);
    syms.insert("_task_self_trap", crate::mach_ipc::task_self_trap as *const () as usize);
    syms.insert("_fileport_makeport", crate::mach_ipc::fileport_makeport as *const () as usize);
    syms.insert("_fileport_makefd", crate::mach_ipc::fileport_makefd as *const () as usize);
    syms.insert("_NDR_record", std::ptr::addr_of!(NDR_RECORD_GLOBAL) as usize);
    syms.insert("_voucher_mach_msg_set", darwin_no_voucher as *const () as usize);
    syms.insert("_voucher_mach_msg_adopt", darwin_no_voucher as *const () as usize);
    syms.insert("_voucher_mach_msg_clear", darwin_no_voucher as *const () as usize);
    syms.insert("_voucher_mach_msg_revert", darwin_no_voucher as *const () as usize);
    syms.insert("_voucher_copy", darwin_voucher_null as *const () as usize);
    syms.insert("_voucher_adopt", darwin_voucher_adopt as *const () as usize);
    syms.insert("_asl_log", darwin_asl_log as *const () as usize);
    syms.insert(
        "_os_system_version_get_current_version",
        darwin_os_system_version_get_current_version as *const () as usize,
    );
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
    syms.insert("_mach_vm_read", darwin_mach_vm_read as *const () as usize);
    syms.insert("_vm_read", darwin_mach_vm_read as *const () as usize);
    syms.insert("_mstats", darwin_mstats as *const () as usize);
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
    syms.insert("_dispatch_source_set_event_handler", crate::sync::dispatch_source_set_event_handler as *const () as usize);
    syms.insert("_dispatch_source_set_cancel_handler", crate::sync::dispatch_source_set_cancel_handler as *const () as usize);
    syms.insert("_dispatch_source_set_cancel_handler_f", crate::sync::dispatch_source_set_cancel_handler_f as *const () as usize);
    syms.insert("_dispatch_source_set_registration_handler", crate::sync::dispatch_source_set_registration_handler as *const () as usize);
    syms.insert("_dispatch_source_set_registration_handler_f", crate::sync::dispatch_source_set_registration_handler_f as *const () as usize);
    syms.insert("_dispatch_source_get_data", crate::sync::dispatch_source_get_data as *const () as usize);
    syms.insert("_dispatch_source_get_extended_data", crate::sync::dispatch_source_get_extended_data as *const () as usize);
    syms.insert("_dispatch_source_get_handle", crate::sync::dispatch_source_get_handle as *const () as usize);
    syms.insert("_dispatch_source_get_mask", crate::sync::dispatch_source_get_mask as *const () as usize);
    syms.insert("_dispatch_source_testcancel", crate::sync::dispatch_source_testcancel as *const () as usize);
    syms.insert("_dispatch_source_merge_data", crate::sync::dispatch_source_merge_data as *const () as usize);
    syms.insert("_dispatch_activate", crate::sync::dispatch_activate as *const () as usize);
    syms.insert("_dispatch_set_target_queue", crate::sync::dispatch_set_target_queue as *const () as usize);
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
    syms.insert("_proc_get_wakemon_params", darwin_proc_get_wakemon_params as *const () as usize);
    syms.insert("_abort_report_np", darwin_abort_report_np as *const () as usize);
    syms.insert("_task_suspend", darwin_task_suspend as *const () as usize);
    syms.insert("_task_resume", darwin_task_resume as *const () as usize);
    syms.insert("_task_create_identity_token", darwin_task_create_identity_token as *const () as usize);
    syms.insert("_task_identity_token_get_task_port", darwin_task_identity_token_get_task_port as *const () as usize);
    syms.insert("_pthread_threadid_np", darwin_pthread_threadid_np as *const () as usize);
    syms.insert("_pthread_mach_thread_np", darwin_pthread_mach_thread_np as *const () as usize);
    syms.insert("_pthread_from_mach_thread_np", darwin_pthread_from_mach_thread_np as *const () as usize);
    syms.insert("_pthread_get_qos_class_np", darwin_pthread_get_qos_class_np as *const () as usize);
    syms.insert("_qos_class_self", darwin_qos_class_self as *const () as usize);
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
    syms.insert("_posix_spawnattr_setsigmask", darwin_posix_spawnattr_setsigmask as *const () as usize);
    syms.insert("_posix_spawnattr_setsigdefault", darwin_posix_spawnattr_setsigdefault as *const () as usize);
    syms.insert("_posix_spawnattr_setbinpref_np", darwin_posix_spawnattr_noop as *const () as usize);
    syms.insert("_posix_spawnattr_set_qos_class_np", darwin_posix_spawnattr_noop as *const () as usize);
    syms.insert("_posix_spawnattr_set_csm_np", darwin_posix_spawnattr_noop as *const () as usize);
    syms.insert("_posix_spawnattr_setspecialport_np", darwin_posix_spawnattr_noop as *const () as usize);
    syms.insert("_posix_spawnattr_setexceptionports_np", darwin_posix_spawnattr_noop as *const () as usize);
    syms.insert("_responsibility_get_pid_responsible_for_pid", darwin_responsibility_get_pid as *const () as usize);
    syms.insert("_responsibility_spawnattrs_setdisclaim", darwin_responsibility_setdisclaim as *const () as usize);
    syms.insert("_thread_switch", darwin_thread_switch as *const () as usize);
    syms.insert("_swtch_pri", darwin_swtch_pri as *const () as usize);
    syms.insert("_swtch", darwin_swtch as *const () as usize);
    syms.insert("_thread_info", darwin_thread_info as *const () as usize);
    crate::oslog::register(syms);
    syms.insert("_os_signpost_id_generate", darwin_os_signpost_id_generate as *const () as usize);
    syms.insert("_os_signpost_id_make_with_pointer", darwin_os_signpost_id_make_with_pointer as *const () as usize);
    syms.insert("_os_signpost_enabled", darwin_os_signpost_enabled as *const () as usize);
    syms.insert("__os_signpost_emit_with_name_impl", darwin_os_log_noop as *const () as usize);
    syms.insert("__os_log_default", (&OS_LOG_DEFAULT_OBJ as *const u64) as usize);
    syms.insert("___atomic_load", darwin_atomic_load as *const () as usize);
    syms.insert("___atomic_store", darwin_atomic_store as *const () as usize);
    syms.insert("___atomic_exchange", darwin_atomic_exchange as *const () as usize);
    syms.insert("___atomic_compare_exchange", darwin_atomic_compare_exchange as *const () as usize);
    syms.insert("___atomic_is_lock_free", darwin_atomic_is_lock_free as *const () as usize);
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
    syms.insert("_task_threads", darwin_task_threads as *const () as usize);
    syms.insert("__availability_version_check", darwin_availability_version_check as *const () as usize);
    syms.insert("__tlv_atexit", darwin_tlv_atexit as *const () as usize);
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
}

/// Whether some bytes can be read. Being mapped is not enough: the end of a stack is, and may not be.
pub fn is_readable(at: usize, bytes: usize) -> bool {
    unsafe extern "C" {
        fn getpid() -> c_int;
        fn process_vm_readv(pid: c_int, to: *const [u64; 2], n: usize, from: *const [u64; 2], m: usize, flags: usize) -> isize;
    }
    const MOST: usize = 64;
    let n = bytes.min(MOST);
    let mut room = [0u8; MOST];
    // SAFETY: the kernel copies them, and says so when it cannot.
    unsafe { process_vm_readv(getpid(), &[room.as_mut_ptr() as u64, n as u64], 1, &[at as u64, n as u64], 1, 0) == n as isize }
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

    #[test]
    fn guest_stack_scope_overrides_pthread_stack_queries_for_current_thread() {
        let host_top = darwin_pthread_get_stackaddr_np(0);
        let host_size = darwin_pthread_get_stacksize_np(0);
        assert!(!host_top.is_null() && host_size > 0);
        {
            let _outer = enter_guest_stack(0x7000_8000_0000, 8 * 1024 * 1024);
            assert_eq!(darwin_pthread_get_stackaddr_np(0) as usize, 0x7000_8000_0000);
            assert_eq!(darwin_pthread_get_stacksize_np(0), 8 * 1024 * 1024);
            let cur = crate::threads::current() as usize;
            assert_eq!(darwin_pthread_get_stackaddr_np(cur) as usize, 0x7000_8000_0000);
            {
                let _inner = enter_guest_stack(0x7000_9000_0000, 4 * 1024 * 1024);
                assert_eq!(darwin_pthread_get_stackaddr_np(0) as usize, 0x7000_9000_0000);
                assert_eq!(darwin_pthread_get_stacksize_np(0), 4 * 1024 * 1024);
            }
            assert_eq!(darwin_pthread_get_stackaddr_np(0) as usize, 0x7000_8000_0000);
        }
        assert_eq!(darwin_pthread_get_stackaddr_np(0), host_top);
        assert_eq!(darwin_pthread_get_stacksize_np(0), host_size);
    }
}

#[cfg(test)]
mod thread_tests {
    use super::*;
    use crate::mach_ipc::{mach_thread_self, thread_of_port, thread_port};

    /// Two threads never go by one name: V8 knows the owner of its locks by it.
    #[test]
    fn every_thread_has_a_name_of_its_own() {
        // These two were one, and a page of Teams ended for it.
        assert_ne!(thread_port(611_303), thread_port(611_047));
        let names: std::collections::HashSet<u32> = (1..=4096).map(thread_port).collect();
        assert_eq!(names.len(), 4096);
        assert_eq!(thread_of_port(crate::mach_ipc_broker::IPC_NAME_BASE), None);

        let gate = std::sync::Barrier::new(65);
        let (tell, hear) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            for _ in 0..64 {
                let (gate, tell) = (&gate, tell.clone());
                s.spawn(move || {
                    let mut id = 0;
                    assert_eq!(darwin_pthread_threadid_np(std::ptr::null_mut(), &mut id), 0);
                    tell.send((crate::threads::current() as usize, mach_thread_self(), id)).unwrap();
                    gate.wait();
                });
            }
            let all: Vec<(usize, u32, u64)> = hear.iter().take(64).collect();
            assert_eq!(all.iter().map(|t| t.1).collect::<std::collections::HashSet<_>>().len(), 64);
            // Another thread is told of by what it is, not by who asks.
            for &(thread, name, id) in &all {
                let mut seen = 0;
                assert_eq!(darwin_pthread_threadid_np(thread as *mut c_void, &mut seen), 0);
                assert_eq!((darwin_pthread_mach_thread_np(thread as *mut c_void), seen), (name, id));
                assert_eq!(darwin_pthread_from_mach_thread_np(name) as usize, thread);
                let (mut words, mut n) = ([0u32; 10], 10);
                assert_eq!((darwin_thread_info(name, 3, words.as_mut_ptr(), &mut n), n), (0, 10));
                // It may be on its way to where it waits.
                for _ in 0..2000 {
                    if words[6] == 3 {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(1));
                    darwin_thread_info(name, 3, words.as_mut_ptr(), &mut n);
                }
                assert_eq!(words[6], 3, "it waits");
            }
            gate.wait();
        });
        assert!(darwin_pthread_from_mach_thread_np(thread_port(1)).is_null());
    }
}
