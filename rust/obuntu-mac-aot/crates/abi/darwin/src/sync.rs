//! Darwin synchronization primitives (`os_unfair_lock`, `__ulock_wait`/`wake` on Linux `futex`),
//! `libdispatch` (Grand Central Dispatch) queues, barriers, `dispatch_apply_f`, semaphores,
//! groups, `dispatch_once`, timers/sources, and `os_log`.

use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const SYS_FUTEX: i64 = 202;
const FUTEX_WAIT_PRIVATE: i32 = 128;
const FUTEX_WAKE_PRIVATE: i32 = 129;

pub(crate) const DISPATCH_QUEUE_MAGIC: u64 = 0x4743_4451_5545_5545; // "GCDQUEUE"
const DISPATCH_SOURCE_MAGIC: u64 = 0x4743_4453_5243_3031; // "GCDSRC01"
const DISPATCH_SEMA_MAGIC: u64 = 0x4743_4453_454d_4131; // "GCDSEMA1"
const DISPATCH_GROUP_MAGIC: u64 = 0x4743_4447_5250_3031; // "GCDGRP01"
const DISPATCH_DATA_MAGIC: u64 = 0x4743_4444_4154_4131; // "GCDDATA1"
const OS_LOG_MAGIC: u64 = 0x4f53_4c4f_4730_3031; // "OSLOG001"
const DISPATCH_STATIC_REFCOUNT: usize = usize::MAX / 2;

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

const POLLIN: i16 = 0x0001;
const POLLOUT: i16 = 0x0004;
const POLLERR: i16 = 0x0008;
const POLLHUP: i16 = 0x0010;
const POLLNVAL: i16 = 0x0020;
const EFD_NONBLOCK: c_int = 0o0004000;
const EFD_CLOEXEC: c_int = 0o2000000;

extern "C" {
    fn syscall(num: i64, ...) -> i64;
    fn clock_gettime(clk_id: c_int, tp: *mut c_void) -> c_int;
    fn malloc(size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
    fn munmap(addr: *mut c_void, len: usize) -> c_int;
    fn eventfd(initval: u32, flags: c_int) -> c_int;
    fn poll(fds: *mut PollFd, nfds: usize, timeout: c_int) -> c_int;
    fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
    fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
    fn close(fd: c_int) -> c_int;
    fn ioctl(fd: c_int, req: u64, ...) -> c_int;
    fn kill(pid: c_int, sig: c_int) -> c_int;
    fn __errno_location() -> *mut c_int;
}

#[repr(C, align(8))]
struct StaticDispatchIsa([usize; 10]);

// Zeroed pure-ObjC dummy `isa` (80 bytes, zero at `+0x20` so `libswiftCore`'s
// `swift_getObjectType` treats GCD/os_log objects as non-Swift ObjC instances and calls `-class`).
static STATIC_DISPATCH_ISA: StaticDispatchIsa = StaticDispatchIsa([0; 10]);

#[inline]
const fn static_dispatch_isa() -> *const c_void {
    &STATIC_DISPATCH_ISA as *const StaticDispatchIsa as *const c_void
}

/// If `obj` is a Darwin `libdispatch` or `os_log` object, return its Objective-C class name.
pub fn dispatch_object_class_name(obj: *const c_void) -> Option<&'static str> {
    if !is_valid_ptr(obj) {
        return None;
    }
    let meta = unsafe { &*(obj as *const DispatchMeta) };
    if meta.isa != static_dispatch_isa() {
        return None;
    }
    match meta.magic {
        DISPATCH_QUEUE_MAGIC => Some("OS_dispatch_queue"),
        DISPATCH_SOURCE_MAGIC => Some("OS_dispatch_source"),
        DISPATCH_SEMA_MAGIC => Some("OS_dispatch_semaphore"),
        DISPATCH_GROUP_MAGIC => Some("OS_dispatch_group"),
        DISPATCH_DATA_MAGIC => Some("OS_dispatch_data"),
        OS_LOG_MAGIC => Some("OS_os_log"),
        _ => None,
    }
}

#[repr(C)]
pub(crate) struct DispatchMeta {
    isa: *const c_void,
    pub(crate) magic: u64,
    refcount: AtomicUsize,
    context: AtomicUsize,
    finalizer: AtomicUsize,
}

// SAFETY: `isa` always points to the immutable `STATIC_DISPATCH_ISA` static.
unsafe impl Send for DispatchMeta {}
unsafe impl Sync for DispatchMeta {}

impl DispatchMeta {
    pub(crate) const fn new(magic: u64) -> Self {
        Self {
            isa: static_dispatch_isa(),
            magic,
            refcount: AtomicUsize::new(1),
            context: AtomicUsize::new(0),
            finalizer: AtomicUsize::new(0),
        }
    }

    pub(crate) const fn new_static(magic: u64) -> Self {
        Self {
            isa: static_dispatch_isa(),
            magic,
            refcount: AtomicUsize::new(DISPATCH_STATIC_REFCOUNT),
            context: AtomicUsize::new(0),
            finalizer: AtomicUsize::new(0),
        }
    }
}

#[inline]
fn is_known_dispatch_magic(magic: u64) -> bool {
    matches!(
        magic,
        DISPATCH_QUEUE_MAGIC
            | DISPATCH_SOURCE_MAGIC
            | DISPATCH_SEMA_MAGIC
            | DISPATCH_GROUP_MAGIC
            | DISPATCH_DATA_MAGIC
            | OS_LOG_MAGIC
    )
}

#[inline]
fn run_dispatch_finalizer(meta: &DispatchMeta) {
    let fin = meta.finalizer.swap(0, Ordering::AcqRel);
    if fin > 0x1000 {
        let ctx = meta.context.load(Ordering::Acquire) as *mut c_void;
        crate::queues::call(fin, ctx as usize);
    }
}

#[inline]
fn is_valid_ptr(p: *const c_void) -> bool {
    let addr = p as usize;
    addr >= 0x1000 && (addr & 7) == 0 && (addr >> 48) == 0
}

#[inline]
unsafe fn futex_wait(addr: *const AtomicU32, expected: u32, timeout_us: u32) -> i64 {
    #[repr(C)]
    struct Ts { sec: i64, nsec: i64 }
    let ts = Ts {
        sec: (timeout_us / 1_000_000) as i64,
        nsec: ((timeout_us % 1_000_000) as i64) * 1_000,
    };
    let ts_ptr = if timeout_us == 0 { std::ptr::null() } else { &ts as *const Ts };
    unsafe { syscall(SYS_FUTEX, addr as *const u32, FUTEX_WAIT_PRIVATE, expected, ts_ptr, 0usize, 0u32) }
}

#[inline]
unsafe fn futex_wake(addr: *const AtomicU32, count: i32) -> i64 {
    unsafe { syscall(SYS_FUTEX, addr as *const u32, FUTEX_WAKE_PRIVATE, count, 0usize, 0usize, 0u32) }
}

// --- os_unfair_lock (32-bit futex lock: 0=unlocked, 1=locked, 2=contended) ---

pub extern "C" fn os_unfair_lock_lock(lock: *mut AtomicU32) {
    if lock.is_null() { return; }
    let l = unsafe { &*lock };
    if l.compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed).is_ok() {
        return;
    }
    loop {
        if l.swap(2, Ordering::Acquire) == 0 {
            return;
        }
        unsafe { futex_wait(lock, 2, 0); }
    }
}

pub extern "C" fn os_unfair_lock_lock_with_options(lock: *mut AtomicU32, _options: u32) {
    os_unfair_lock_lock(lock);
}

pub extern "C" fn os_unfair_lock_trylock(lock: *mut AtomicU32) -> bool {
    if lock.is_null() { return false; }
    let l = unsafe { &*lock };
    l.compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed).is_ok()
}

pub extern "C" fn os_unfair_lock_unlock(lock: *mut AtomicU32) {
    if lock.is_null() { return; }
    let l = unsafe { &*lock };
    if l.swap(0, Ordering::Release) == 2 {
        unsafe { futex_wake(lock, 1); }
    }
}

/// Exact 8-byte Darwin `os_unfair_recursive_lock_s`.
#[repr(C)]
pub struct OsUnfairRecursiveLock {
    pub ourl_lock: AtomicU32,
    pub ourl_count: u32,
}

const RECURSIVE_CONTENDED: u32 = 0x8000_0000;

#[inline]
fn current_linux_tid() -> u32 {
    unsafe extern "C" {
        fn gettid() -> i32;
    }
    let tid = unsafe { gettid() } as u32;
    (tid & !RECURSIVE_CONTENDED).max(1)
}

pub extern "C" fn os_unfair_recursive_lock_lock_with_options(
    lock: *mut OsUnfairRecursiveLock,
    _options: u32,
) {
    if lock.is_null() {
        return;
    }
    let tid = current_linux_tid();
    let l = unsafe { &mut *lock };
    let cur = l.ourl_lock.load(Ordering::Relaxed);
    if (cur & !RECURSIVE_CONTENDED) == tid {
        l.ourl_count = l.ourl_count.saturating_add(1);
        return;
    }
    if l.ourl_lock.compare_exchange(0, tid, Ordering::Acquire, Ordering::Relaxed).is_ok() {
        l.ourl_count = 0;
        return;
    }
    loop {
        let state = l.ourl_lock.load(Ordering::Relaxed);
        if state == 0 {
            if l.ourl_lock
                .compare_exchange(0, tid | RECURSIVE_CONTENDED, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
            {
                l.ourl_count = 0;
                return;
            }
            continue;
        }
        let waited = if (state & RECURSIVE_CONTENDED) == 0 {
            let marked = state | RECURSIVE_CONTENDED;
            if l.ourl_lock.compare_exchange(state, marked, Ordering::Relaxed, Ordering::Relaxed).is_err() {
                continue;
            }
            marked
        } else {
            state
        };
        unsafe { futex_wait(&l.ourl_lock as *const AtomicU32, waited, 0); }
    }
}

pub extern "C" fn os_unfair_recursive_lock_unlock(lock: *mut OsUnfairRecursiveLock) {
    if lock.is_null() {
        return;
    }
    let l = unsafe { &mut *lock };
    if l.ourl_count > 0 {
        l.ourl_count -= 1;
        return;
    }
    let prev = l.ourl_lock.swap(0, Ordering::Release);
    if (prev & RECURSIVE_CONTENDED) != 0 {
        unsafe { futex_wake(&l.ourl_lock as *const AtomicU32, 1); }
    }
}

pub extern "C" fn dispatch_main() {
    crate::runloop::cf_runloop_run();
    loop {
        std::thread::park();
    }
}

pub extern "C" fn ulock_wait(_op: u32, addr: *const AtomicU32, value: u64, timeout_us: u32) -> i32 {
    if addr.is_null() { return -1; }
    unsafe { futex_wait(addr, value as u32, timeout_us) as i32 }
}

/// As above, with nanoseconds to wait at most; none is for ever.
pub extern "C" fn ulock_wait2(op: u32, addr: *const AtomicU32, value: u64, timeout_ns: u64, _value2: u64) -> i32 {
    let us = if timeout_ns == 0 { 0 } else { timeout_ns.div_ceil(1000).min(u32::MAX as u64) as u32 };
    ulock_wait(op, addr, value, us)
}

pub extern "C" fn ulock_wake(op: u32, addr: *const AtomicU32, _wake_val: u64) -> i32 {
    if addr.is_null() { return -1; }
    let wake_all = (op & 0x100) != 0;
    unsafe { futex_wake(addr, if wake_all { i32::MAX } else { 1 }) as i32 }
}

// --- libdispatch (GCD) ---

pub extern "C" fn dispatch_once_f(predicate: *mut AtomicI64, context: *mut c_void, work: extern "C" fn(*mut c_void)) {
    once(predicate, || crate::queues::call(work as *const () as usize, context as usize));
}
/// Does `work` if nobody has; those that come meanwhile wait until it is done.
pub(crate) fn once(predicate: *mut AtomicI64, work: impl FnOnce()) {
    // Apps look for this themselves, before they call.
    const DONE: i64 = -1;
    const DOING: i64 = 1;
    if predicate.is_null() {
        return;
    }
    let p = unsafe { &*predicate };
    if p.compare_exchange(0, DOING, Ordering::AcqRel, Ordering::Acquire).is_ok() {
        work();
        return p.store(DONE, Ordering::Release);
    }
    let mut looked = 0;
    while p.load(Ordering::Acquire) != DONE {
        looked += 1;
        if looked < 100 {
            std::hint::spin_loop();
        } else {
            std::thread::sleep(Duration::from_micros(50));
        }
    }
}


#[repr(C)]
struct DispatchSemaphore {
    meta: DispatchMeta,
    count: Mutex<isize>,
    cv: Condvar,
}

/// Time left until a `dispatch_time_t` deadline. Deadlines are absolute: `mach_absolute_time`
/// nanoseconds from `dispatch_time`, or negated wall-clock nanoseconds from `dispatch_walltime`.
pub(crate) fn dispatch_timeout_remaining(deadline: u64) -> Duration {
    let signed = deadline as i64;
    if signed < 0 {
        let wall_ns = signed.unsigned_abs();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        return Duration::from_nanos(wall_ns.saturating_sub(now));
    }
    Duration::from_nanos(deadline.saturating_sub(crate::mach_ipc::mach_absolute_time()))
}

pub extern "C" fn dispatch_semaphore_create(value: isize) -> *mut c_void {
    if value < 0 {
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(DispatchSemaphore {
        meta: DispatchMeta::new(DISPATCH_SEMA_MAGIC),
        count: Mutex::new(value),
        cv: Condvar::new(),
    })) as *mut c_void
}

pub extern "C" fn dispatch_semaphore_signal(sema: *mut c_void) -> isize {
    if sema.is_null() { return 0; }
    let s = unsafe { &*(sema as *const DispatchSemaphore) };
    let mut c = s.count.lock().unwrap();
    *c += 1;
    let woke = if *c <= 0 { 1 } else { 0 };
    s.cv.notify_one();
    woke
}

pub extern "C" fn dispatch_semaphore_wait(sema: *mut c_void, timeout: u64) -> isize {
    if sema.is_null() { return -1; }
    let s = unsafe { &*(sema as *const DispatchSemaphore) };
    let mut c = s.count.lock().unwrap();
    if *c > 0 {
        *c -= 1;
        return 0;
    }
    if timeout == 0 {
        return 1;
    }
    if timeout == u64::MAX {
        while *c <= 0 {
            c = s.cv.wait(c).unwrap();
        }
        *c -= 1;
        return 0;
    }
    let dur = dispatch_timeout_remaining(timeout);
    let (mut guard, res) = s.cv.wait_timeout_while(c, dur, |v| *v <= 0).unwrap();
    if res.timed_out() && *guard <= 0 {
        return 1;
    }
    *guard -= 1;
    0
}

pub use crate::queues::*;
pub use crate::work_blocks::{dispatch_block_create, dispatch_block_wait};

pub(crate) fn is_main_queue(queue: *const c_void) -> bool {
    if queue.is_null() {
        return false;
    }
    let addr = queue as usize;
    if addr == (std::ptr::addr_of!(crate::mach_sys::DISPATCH_MAIN_Q) as usize) {
        return true;
    }
    addr == crate::queues::dispatch_get_main_queue() as usize
}

// --- GCD Groups, Timers & Time ---

struct GroupNotifier {
    queue: usize,
    ctx: usize,
    work: extern "C" fn(*mut c_void),
}

struct DispatchGroupState {
    pending: isize,
    notifiers: Vec<GroupNotifier>,
}

#[repr(C)]
struct DispatchGroup {
    meta: DispatchMeta,
    state: Mutex<DispatchGroupState>,
    cv: Condvar,
}

impl Drop for DispatchGroup {
    fn drop(&mut self) {
        if let Ok(mut st) = self.state.lock() {
            for n in st.notifiers.drain(..) {
                dispatch_release(n.queue as *mut c_void);
            }
        }
    }
}

pub extern "C" fn dispatch_group_create() -> *mut c_void {
    Box::into_raw(Box::new(DispatchGroup {
        meta: DispatchMeta::new(DISPATCH_GROUP_MAGIC),
        state: Mutex::new(DispatchGroupState {
            pending: 0,
            notifiers: Vec::new(),
        }),
        cv: Condvar::new(),
    })) as *mut c_void
}

pub extern "C" fn dispatch_group_enter(group: *mut c_void) {
    if !is_valid_ptr(group) { return; }
    let g = unsafe { &*(group as *const DispatchGroup) };
    g.state.lock().unwrap().pending += 1;
}

pub extern "C" fn dispatch_group_leave(group: *mut c_void) {
    if !is_valid_ptr(group) { return; }
    let g = unsafe { &*(group as *const DispatchGroup) };
    let ready = {
        let mut st = g.state.lock().unwrap();
        st.pending -= 1;
        if st.pending <= 0 {
            g.cv.notify_all();
            std::mem::take(&mut st.notifiers)
        } else {
            Vec::new()
        }
    };
    for n in ready {
        dispatch_async_f(n.queue as *mut c_void, n.ctx as *mut c_void, n.work);
        dispatch_release(n.queue as *mut c_void);
    }
}

pub extern "C" fn dispatch_group_async_f(
    group: *mut c_void,
    queue: *mut c_void,
    context: *mut c_void,
    work: extern "C" fn(*mut c_void),
) {
    if !is_valid_ptr(group) {
        dispatch_async_f(queue, context, work);
        return;
    }
    dispatch_group_enter(group);
    dispatch_retain(group);
    struct GroupAsyncCtx {
        group: usize,
        ctx: usize,
        work: extern "C" fn(*mut c_void),
    }
    extern "C" fn run_group_async_f(raw: *mut c_void) {
        let p = unsafe { Box::from_raw(raw as *mut GroupAsyncCtx) };
        (p.work)(p.ctx as *mut c_void);
        dispatch_group_leave(p.group as *mut c_void);
        dispatch_release(p.group as *mut c_void);
    }
    let payload = Box::into_raw(Box::new(GroupAsyncCtx {
        group: group as usize,
        ctx: context as usize,
        work,
    })) as *mut c_void;
    dispatch_async_f(queue, payload, run_group_async_f);
}

pub extern "C" fn dispatch_group_notify_f(
    group: *mut c_void,
    queue: *mut c_void,
    context: *mut c_void,
    work: extern "C" fn(*mut c_void),
) {
    if !is_valid_ptr(group) {
        dispatch_async_f(queue, context, work);
        return;
    }
    let g = unsafe { &*(group as *const DispatchGroup) };
    let immediate = {
        let mut st = g.state.lock().unwrap();
        if st.pending <= 0 {
            true
        } else {
            dispatch_retain(queue);
            st.notifiers.push(GroupNotifier {
                queue: queue as usize,
                ctx: context as usize,
                work,
            });
            false
        }
    };
    if immediate {
        dispatch_async_f(queue, context, work);
    }
}

pub extern "C" fn dispatch_group_notify(
    group: *mut c_void,
    queue: *mut c_void,
    block: *mut c_void,
) {
    if block.is_null() {
        return;
    }
    let copied = block_copy(block);
    dispatch_group_notify_f(group, queue, copied, run_source_block_and_release);
}

pub extern "C" fn dispatch_group_wait(group: *mut c_void, timeout: u64) -> isize {
    if !is_valid_ptr(group) { return 0; }
    let g = unsafe { &*(group as *const DispatchGroup) };
    let mut st = g.state.lock().unwrap();
    if st.pending <= 0 {
        return 0;
    }
    if timeout == 0 {
        return 1;
    }
    if timeout == u64::MAX {
        while st.pending > 0 {
            st = g.cv.wait(st).unwrap();
        }
        return 0;
    }
    let dur = dispatch_timeout_remaining(timeout);
    let (guard, res) = g.cv.wait_timeout_while(st, dur, |s| s.pending > 0).unwrap();
    if res.timed_out() && guard.pending > 0 { 1 } else { 0 }
}

pub extern "C" fn dispatch_time(when: u64, delta: i64) -> u64 {
    if when == u64::MAX {
        return u64::MAX;
    }
    let base = if when == 0 { crate::mach_ipc::mach_absolute_time() } else { when };
    if delta >= 0 {
        base.saturating_add(delta as u64)
    } else {
        base.saturating_sub(delta.unsigned_abs())
    }
}

#[repr(C)]
pub struct DispatchTimespec {
    pub tv_sec: i64,
    pub tv_nsec: i64,
}

pub extern "C" fn dispatch_walltime(when: *const DispatchTimespec, delta: i64) -> u64 {
    let now_mono = crate::mach_ipc::mach_absolute_time() as i128;
    let delta_from_now: i128 = if when.is_null() {
        delta as i128
    } else {
        let mut cur = DispatchTimespec { tv_sec: 0, tv_nsec: 0 };
        unsafe { clock_gettime(0, &mut cur as *mut DispatchTimespec as *mut c_void); }
        let target = unsafe { &*when };
        let target_ns = (target.tv_sec as i128)
            .saturating_mul(1_000_000_000)
            .saturating_add(target.tv_nsec as i128)
            .saturating_add(delta as i128);
        let cur_ns = (cur.tv_sec as i128)
            .saturating_mul(1_000_000_000)
            .saturating_add(cur.tv_nsec as i128);
        target_ns - cur_ns
    };
    let res = now_mono + delta_from_now;
    if res <= 1 {
        1
    } else if res >= (u64::MAX - 1) as i128 {
        u64::MAX - 1
    } else {
        res as u64
    }
}

// --- GCD Dispatch Data (Refcounted Byte Buffer) & Blocks ---

pub static DISPATCH_DATA_DESTRUCTOR_FREE: u64 = 0x4743_4444_4652_4545;
pub static DISPATCH_DATA_DESTRUCTOR_MUNMAP: u64 = 0x4743_4444_4d41_5000;

#[repr(C)]
pub struct DispatchData {
    meta: DispatchMeta,
    bytes: Vec<u8>,
}

impl DispatchData {
    /// The object's contents, or nothing if `self` is not a dispatch data object.
    pub fn bytes(&self) -> &[u8] {
        if self.meta.magic == DISPATCH_DATA_MAGIC {
            &self.bytes
        } else {
            &[]
        }
    }
}

pub static DISPATCH_DATA_EMPTY: DispatchData = DispatchData {
    meta: DispatchMeta::new_static(DISPATCH_DATA_MAGIC),
    bytes: Vec::new(),
};

pub extern "C" fn dispatch_data_create(
    buffer: *const c_void,
    size: usize,
    queue: *mut c_void,
    destructor: *const c_void,
) -> *mut c_void {
    let bytes = if !buffer.is_null() && size > 0 {
        unsafe { std::slice::from_raw_parts(buffer as *const u8, size).to_vec() }
    } else {
        Vec::new()
    };
    if !buffer.is_null() && !destructor.is_null() {
        if destructor == (&DISPATCH_DATA_DESTRUCTOR_FREE as *const u64 as *const c_void) {
            unsafe { free(buffer as *mut c_void); }
        } else if destructor == (&DISPATCH_DATA_DESTRUCTOR_MUNMAP as *const u64 as *const c_void) && size > 0 {
            unsafe { munmap(buffer as *mut c_void, size); }
        } else {
            // The bytes were copied, so the app's are done with.
            crate::work_blocks::dispatch_async(queue, destructor as *mut c_void);
        }
    }
    Box::into_raw(Box::new(DispatchData {
        meta: DispatchMeta::new(DISPATCH_DATA_MAGIC),
        bytes,
    })) as *mut c_void
}

pub extern "C" fn dispatch_data_get_size(data: *const c_void) -> usize {
    if !is_valid_ptr(data) {
        return 0;
    }
    let d = unsafe { &*(data as *const DispatchData) };
    if d.meta.magic != DISPATCH_DATA_MAGIC {
        return 0;
    }
    d.bytes.len()
}

pub extern "C" fn dispatch_data_create_map(
    data: *mut c_void,
    buffer_ptr: *mut *const c_void,
    size_ptr: *mut usize,
) -> *mut c_void {
    if is_valid_ptr(data) {
        let d = unsafe { &*(data as *const DispatchData) };
        if d.meta.magic == DISPATCH_DATA_MAGIC {
            dispatch_retain(data);
            if !buffer_ptr.is_null() {
                let p = if d.bytes.is_empty() {
                    std::ptr::null()
                } else {
                    d.bytes.as_ptr() as *const c_void
                };
                unsafe { *buffer_ptr = p; }
            }
            if !size_ptr.is_null() {
                unsafe { *size_ptr = d.bytes.len(); }
            }
            return data;
        }
    }
    if !buffer_ptr.is_null() {
        unsafe { *buffer_ptr = std::ptr::null(); }
    }
    if !size_ptr.is_null() {
        unsafe { *size_ptr = 0; }
    }
    dispatch_data_create(std::ptr::null(), 0, std::ptr::null_mut(), std::ptr::null())
}

pub extern "C" fn dispatch_data_apply(data: *mut c_void, applier: *mut c_void) -> bool {
    if !is_valid_ptr(data) {
        return true;
    }
    let d = unsafe { &*(data as *const DispatchData) };
    if d.meta.magic != DISPATCH_DATA_MAGIC || d.bytes.is_empty() {
        return true;
    }
    if !is_valid_ptr(applier) {
        return true;
    }
    let invoke = unsafe { *((applier as *const usize).add(2)) };
    if invoke <= 0x1000 {
        return true;
    }
    crate::guest_call::call_c(invoke, &[applier as u64, data as u64, 0, d.bytes.as_ptr() as u64, d.bytes.len() as u64]) as u8 != 0
}

fn data_bytes<'a>(data: *const c_void) -> &'a [u8] {
    if is_valid_ptr(data) { unsafe { &*(data as *const DispatchData) }.bytes() } else { &[] }
}
fn data_of(bytes: Vec<u8>) -> *mut c_void {
    Box::into_raw(Box::new(DispatchData { meta: DispatchMeta::new(DISPATCH_DATA_MAGIC), bytes })) as *mut c_void
}
pub extern "C" fn dispatch_data_create_concat(a: *const c_void, b: *const c_void) -> *mut c_void {
    data_of([data_bytes(a), data_bytes(b)].concat())
}
pub extern "C" fn dispatch_data_create_subrange(data: *const c_void, from: usize, length: usize) -> *mut c_void {
    let all = data_bytes(data);
    let from = from.min(all.len());
    data_of(all[from..from.saturating_add(length).min(all.len())].to_vec())
}
/// The part that has what is at a place, which is all of it here.
pub extern "C" fn dispatch_data_copy_region(data: *mut c_void, place: usize, from: *mut usize) -> *mut c_void {
    if !from.is_null() {
        unsafe { *from = if place < data_bytes(data).len() { 0 } else { data_bytes(data).len() } };
    }
    if place >= data_bytes(data).len() {
        return data_of(Vec::new());
    }
    dispatch_retain(data);
    data
}

#[repr(C)]
struct AppleBlockLiteral {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    invoke: *const c_void,
    descriptor: *const AppleBlockDescriptor,
}

#[repr(C)]
struct AppleBlockDescriptor {
    reserved: usize,
    size: usize,
    copy_helper: Option<extern "C" fn(*mut c_void, *const c_void)>,
    dispose_helper: Option<extern "C" fn(*mut c_void)>,
}

const BLOCK_DEALLOCATING: i32 = 0x0001;
const BLOCK_REFCOUNT_MASK: i32 = 0xfffe;
const BLOCK_NEEDS_FREE: i32 = 1 << 24;
const BLOCK_HAS_COPY_DISPOSE: i32 = 1 << 25;
const BLOCK_IS_GLOBAL: i32 = 1 << 28;

/// Apple Blocks ABI-accurate copy:
/// - Global blocks (`BLOCK_IS_GLOBAL`) are returned as-is.
/// - Heap blocks (`BLOCK_NEEDS_FREE`) atomically increment their refcount (`flags += 2`) without re-mallocing.
/// - Stack blocks are heap-allocated, marked `BLOCK_NEEDS_FREE | 2`, and have `copy_helper` invoked once.
pub(crate) fn block_copy(block: *mut c_void) -> *mut c_void {
    if !is_valid_ptr(block) {
        return std::ptr::null_mut();
    }
    crate::marks::used(block as usize, "sync-copied", |_| String::new());
    let flags_atomic = unsafe { &*((block as *const u8).add(8) as *const AtomicI32) };
    let flags = flags_atomic.load(Ordering::Acquire);
    if (flags & BLOCK_IS_GLOBAL) != 0 {
        return block;
    }
    if (flags & BLOCK_NEEDS_FREE) != 0 {
        loop {
            let cur = flags_atomic.load(Ordering::Acquire);
            if (cur & BLOCK_DEALLOCATING) != 0 {
                return block;
            }
            if (cur & BLOCK_REFCOUNT_MASK) >= (BLOCK_REFCOUNT_MASK - 2) {
                return block;
            }
            if flags_atomic
                .compare_exchange_weak(cur, cur + 2, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                return block;
            }
        }
    }
    let blk = unsafe { &*(block as *const AppleBlockLiteral) };
    if is_valid_ptr(blk.descriptor as *const c_void) {
        let desc = unsafe { &*blk.descriptor };
        if desc.size >= 32 && desc.size <= 1_048_576 {
            let dst = unsafe { malloc(crate::marks::room(desc.size)) };
            if !dst.is_null() {
                crate::marks::put(dst as usize, desc.size, "a block");
                unsafe { std::ptr::copy_nonoverlapping(block as *const u8, dst as *mut u8, desc.size); }
                let new_flags = (flags & !(BLOCK_REFCOUNT_MASK | BLOCK_DEALLOCATING))
                    | BLOCK_NEEDS_FREE
                    | 2;
                unsafe { (*(dst as *mut AppleBlockLiteral)).flags = new_flags; }
                let class = crate::work_blocks::heap_block_class();
                if class != 0 {
                    unsafe { (*(dst as *mut AppleBlockLiteral)).isa = class as *const c_void };
                }
                if (flags & BLOCK_HAS_COPY_DISPOSE) != 0 {
                    if let Some(copy_fn) = desc.copy_helper {
                        crate::guest_call::call_c(copy_fn as *const () as usize, &[dst as u64, block as u64]);
                    }
                }
                return dst;
            }
        }
    }
    block
}

/// Apple Blocks ABI-accurate release for heap blocks (`BLOCK_NEEDS_FREE`):
/// atomically decrements refcount by 2 and invokes `dispose_helper` + `free` when reaching 0.
pub(crate) fn block_release(block: *mut c_void) {
    if !is_valid_ptr(block) {
        return;
    }
    crate::marks::used(block as usize, "sync-released", |_| String::new());
    let flags_atomic = unsafe { &*((block as *const u8).add(8) as *const AtomicI32) };
    let initial = flags_atomic.load(Ordering::Acquire);
    if (initial & BLOCK_IS_GLOBAL) != 0 || (initial & BLOCK_NEEDS_FREE) == 0 {
        return;
    }
    loop {
        let cur = flags_atomic.load(Ordering::Acquire);
        let rc = cur & BLOCK_REFCOUNT_MASK;
        if rc == 0 || (cur & BLOCK_DEALLOCATING) != 0 {
            return;
        }
        if rc == 2 {
            let next = (cur & !BLOCK_REFCOUNT_MASK) | BLOCK_DEALLOCATING;
            if flags_atomic
                .compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                let blk = unsafe { &*(block as *const AppleBlockLiteral) };
                if (cur & BLOCK_HAS_COPY_DISPOSE) != 0 && is_valid_ptr(blk.descriptor as *const c_void) {
                    let desc = unsafe { &*blk.descriptor };
                    if let Some(dispose_fn) = desc.dispose_helper {
                        crate::queues::call(dispose_fn as *const () as usize, block as usize);
                    }
                }
                crate::marks::free(block as usize);
                return;
            }
        } else if flags_atomic
            .compare_exchange_weak(cur, cur - 2, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            return;
        }
    }
}

/// Something to do later, the soonest first; what is due at once is in the order it came.
struct Later {
    when: u64,
    number: u64,
    queue: usize,
    context: usize,
    work: extern "C" fn(*mut c_void),
}
impl PartialEq for Later {
    fn eq(&self, o: &Self) -> bool {
        self.number == o.number
    }
}
impl Eq for Later {}
impl PartialOrd for Later {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Later {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        (o.when, o.number).cmp(&(self.when, self.number))
    }
}
static LATER: Mutex<std::collections::BinaryHeap<Later>> = Mutex::new(std::collections::BinaryHeap::new());
static SOONER: std::sync::Condvar = std::sync::Condvar::new();

/// One thread waits for all that is to be done later.
fn wait_for_later() {
    let mut all = LATER.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let Some(next) = all.peek() else {
            all = SOONER.wait(all).unwrap_or_else(|e| e.into_inner());
            continue;
        };
        let left = next.when.saturating_sub(crate::mach_ipc::mach_absolute_time());
        if left > 0 {
            all = SOONER.wait_timeout(all, Duration::from_nanos(left)).unwrap_or_else(|e| e.into_inner()).0;
            continue;
        }
        let Some(l) = all.pop() else { continue };
        drop(all);
        let (queue, context) = (l.queue as *mut c_void, l.context as *mut c_void);
        if is_main_queue(queue) {
            crate::runloop::cf_runloop_enqueue_main_fn(context, l.work);
        } else {
            dispatch_async_f(queue, context, l.work);
        }
        dispatch_release(queue);
        all = LATER.lock().unwrap_or_else(|e| e.into_inner());
    }
}

pub extern "C" fn dispatch_after_f(when: u64, queue: *mut c_void, context: *mut c_void, work: extern "C" fn(*mut c_void)) {
    const FOREVER: u64 = u64::MAX;
    if when == FOREVER {
        return;
    }
    static NUMBER: AtomicU64 = AtomicU64::new(0);
    static WAITING: std::sync::Once = std::sync::Once::new();
    // A time on the clock comes as a negative number.
    let when = if (when as i64) < 0 {
        crate::mach_ipc::mach_absolute_time().saturating_add(dispatch_timeout_remaining(when).as_nanos() as u64)
    } else {
        when
    };
    dispatch_retain(queue);
    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
    LATER.lock().unwrap_or_else(|e| e.into_inner()).push(Later { when, number, queue: queue as usize, context: context as usize, work });
    WAITING.call_once(|| {
        let _ = crate::gs_tls::spawn_named("gcd-timer", wait_for_later);
    });
    SOONER.notify_one();
}

#[cfg(test)]
mod later_tests {
    use super::*;

    #[test]
    fn what_is_due_first_is_done_first() {
        static DONE: Mutex<Vec<usize>> = Mutex::new(Vec::new());
        extern "C" fn note(n: *mut c_void) {
            DONE.lock().unwrap().push(n as usize);
        }
        let q = dispatch_queue_create(c"later".as_ptr(), std::ptr::null_mut());
        let at = |ms: i64| dispatch_time(0, ms * 1_000_000);
        // The long one is not cut short, and does not hold the others up.
        for (ms, n) in [(3_600_000, 9), (120, 3), (40, 1), (80, 2)] {
            dispatch_after_f(at(ms), q, n as *mut c_void, note);
        }
        dispatch_after_f(u64::MAX, q, 8 as *mut c_void, note);
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(*DONE.lock().unwrap(), [1, 2, 3]);
        assert!(LATER.lock().unwrap().iter().any(|l| l.context == 9 && l.when > at(3_000_000)));
    }
}

// --- GCD Dispatch Sources ---

/// Backing storage for Darwin `_dispatch_queue_attr_concurrent` and `_dispatch_source_type_*` globals.
/// Index map:
///   0: concurrent attr, 1: memorypressure, 2: timer, 3: read, 4: write, 5: mach_recv,
///   6: proc, 7: vnode, 8: signal, 9: data_add, 10: data_or.
pub static DISPATCH_SOURCE_TYPES: [u64; 12] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];

#[derive(Clone, Copy, PartialEq, Eq)]
enum DispatchSourceKind {
    Timer,
    Read,
    Write,
    MachRecv,
    Proc,
    DataAdd,
    DataOr,
    Other,
}

fn classify_source_type(source_type: *const c_void) -> DispatchSourceKind {
    let addr = source_type as usize;
    if addr == (&DISPATCH_SOURCE_TYPES[2] as *const u64) as usize {
        DispatchSourceKind::Timer
    } else if addr == (&DISPATCH_SOURCE_TYPES[3] as *const u64) as usize {
        DispatchSourceKind::Read
    } else if addr == (&DISPATCH_SOURCE_TYPES[4] as *const u64) as usize {
        DispatchSourceKind::Write
    } else if addr == (&DISPATCH_SOURCE_TYPES[5] as *const u64) as usize {
        DispatchSourceKind::MachRecv
    } else if addr == (&DISPATCH_SOURCE_TYPES[6] as *const u64) as usize {
        DispatchSourceKind::Proc
    } else if addr == (&DISPATCH_SOURCE_TYPES[9] as *const u64) as usize {
        DispatchSourceKind::DataAdd
    } else if addr == (&DISPATCH_SOURCE_TYPES[10] as *const u64) as usize {
        DispatchSourceKind::DataOr
    } else {
        DispatchSourceKind::Other
    }
}

#[inline]
fn source_poke_evfd(fd: c_int) {
    if fd >= 0 {
        let one = 1u64;
        unsafe { write(fd, &one as *const u64 as *const c_void, 8); }
    }
}

#[inline]
fn source_drain_evfd(fd: c_int) {
    if fd >= 0 {
        let mut buf = 0u64;
        unsafe { read(fd, &mut buf as *mut u64 as *mut c_void, 8); }
    }
}

#[inline]
extern "C" fn run_source_block_and_release(block: *mut c_void) {
    crate::work_blocks::run_block(block);
    block_release(block);
}

fn dispatch_source_invoke_sync(
    src: &DispatchSource,
    q_addr: usize,
    ev_fn: Option<extern "C" fn(*mut c_void)>,
    ev_block: usize,
    ctx: usize,
) {
    let (func, arg): (extern "C" fn(*mut c_void), *mut c_void) = if ev_block != 0 {
        (run_source_block_and_release, ev_block as *mut c_void)
    } else if let Some(f) = ev_fn {
        (f, ctx as *mut c_void)
    } else {
        return;
    };

    let q = if q_addr == 0 {
        dispatch_get_global_queue(0, 0)
    } else {
        q_addr as *mut c_void
    };

    if is_main_queue(q) {
        struct MainWait {
            func: extern "C" fn(*mut c_void),
            arg: usize,
            done: Arc<(Mutex<bool>, Condvar)>,
        }
        extern "C" fn run_on_main(raw: *mut c_void) {
            let w = unsafe { Box::from_raw(raw as *mut MainWait) };
            (w.func)(w.arg as *mut c_void);
            let (lock, cv) = &*w.done;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
        let done = Arc::new((Mutex::new(false), Condvar::new()));
        let payload = Box::into_raw(Box::new(MainWait {
            func,
            arg: arg as usize,
            done: Arc::clone(&done),
        })) as *mut c_void;
        crate::runloop::cf_runloop_enqueue_main_fn(payload, run_on_main);
        let (lock, cv) = &*done;
        let mut guard = lock.lock().unwrap();
        while !*guard && !src.cancelled.load(Ordering::Acquire) {
            let (g, _) = cv.wait_timeout(guard, Duration::from_millis(25)).unwrap();
            guard = g;
        }
    } else {
        dispatch_sync_f(q, arg, func);
    }
}

#[derive(Clone, Copy)]
struct TimerSpec {
    start_ns: u64,
    interval_ns: u64,
    _leeway_ns: u64,
}

struct DispatchSourceState {
    suspend_count: isize,
    activated: bool,
    event_fn: Option<extern "C" fn(*mut c_void)>,
    event_block: usize,
    cancel_fn: Option<extern "C" fn(*mut c_void)>,
    cancel_block: usize,
    cancel_fired: bool,
    reg_fn: Option<extern "C" fn(*mut c_void)>,
    reg_block: usize,
    reg_fired: bool,
    context: usize,
    pending_data: usize,
    current_data: usize,
    timer: Option<TimerSpec>,
    timer_gen: u64,
    worker_started: bool,
}

#[repr(C)]
struct DispatchSource {
    meta: DispatchMeta,
    kind: DispatchSourceKind,
    handle: usize,
    mask: usize,
    queue: AtomicUsize,
    wake_evfd: c_int,
    state: Mutex<DispatchSourceState>,
    cv: Condvar,
    cancelled: AtomicBool,
}

impl Drop for DispatchSource {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        source_poke_evfd(self.wake_evfd);
        if let Ok(mut st) = self.state.lock() {
            let eb = std::mem::replace(&mut st.event_block, 0);
            let cb = std::mem::replace(&mut st.cancel_block, 0);
            let rb = std::mem::replace(&mut st.reg_block, 0);
            drop(st);
            if eb != 0 {
                block_release(eb as *mut c_void);
            }
            if cb != 0 {
                block_release(cb as *mut c_void);
            }
            if rb != 0 {
                block_release(rb as *mut c_void);
            }
        }
        let q = self.queue.swap(0, Ordering::AcqRel);
        if is_valid_ptr(q as *const c_void) {
            dispatch_release(q as *mut c_void);
        }
        if self.wake_evfd >= 0 {
            unsafe { close(self.wake_evfd); }
        }
        run_dispatch_finalizer(&self.meta);
    }
}

fn spawn_source_timer_worker(src: Arc<DispatchSource>) {
    let _ = crate::gs_tls::spawn_named("gcd-source-timer", move || {
        let mut last_gen: u64 = 0;
        let mut next_fire_ns: u64 = 0;
        let mut one_shot_fired = false;

        loop {
            if src.cancelled.load(Ordering::Acquire) {
                break;
            }
            let (ev_fn, ev_block, ctx, q_addr) = {
                let mut st = src.state.lock().unwrap();
                loop {
                    if src.cancelled.load(Ordering::Acquire) {
                        return;
                    }
                    if st.suspend_count > 0
                        || st.timer.is_none()
                        || (st.event_fn.is_none() && st.event_block == 0)
                    {
                        st = src.cv.wait(st).unwrap();
                        continue;
                    }
                    let spec = st.timer.unwrap();
                    if st.timer_gen != last_gen {
                        last_gen = st.timer_gen;
                        one_shot_fired = false;
                        next_fire_ns = if spec.start_ns == 0 {
                            crate::mach_ipc::mach_absolute_time()
                        } else {
                            spec.start_ns
                        };
                    }
                    if one_shot_fired || next_fire_ns == u64::MAX {
                        st = src.cv.wait(st).unwrap();
                        continue;
                    }
                    let now = crate::mach_ipc::mach_absolute_time();
                    if now < next_fire_ns {
                        let wait_ns = (next_fire_ns - now).min(50_000_000);
                        let (guard, _) = src.cv.wait_timeout(st, Duration::from_nanos(wait_ns)).unwrap();
                        st = guard;
                        continue;
                    }
                    // Ready to fire!
                    if spec.interval_ns == 0 || spec.interval_ns == u64::MAX {
                        one_shot_fired = true;
                    } else {
                        next_fire_ns = now.saturating_add(spec.interval_ns.max(1_000));
                    }
                    st.current_data = 1;
                    let retained_blk = if st.event_block != 0 {
                        block_copy(st.event_block as *mut c_void) as usize
                    } else {
                        0
                    };
                    break (st.event_fn, retained_blk, st.context, src.queue.load(Ordering::Acquire));
                }
            };

            if src.cancelled.load(Ordering::Acquire) {
                if ev_block != 0 {
                    block_release(ev_block as *mut c_void);
                }
                break;
            }
            dispatch_source_invoke_sync(&src, q_addr, ev_fn, ev_block, ctx);
        }
    });
}

fn spawn_source_io_worker(src: Arc<DispatchSource>) {
    let name = match src.kind {
        DispatchSourceKind::MachRecv => "gcd-mach-recv",
        DispatchSourceKind::Write => "gcd-fd-write",
        _ => "gcd-fd-read",
    };
    let _ = crate::gs_tls::spawn_named(name, move || {
        let mut owned_mach_fd: c_int = -1;

        loop {
            if src.cancelled.load(Ordering::Acquire) {
                break;
            }
            // Wait while suspended or no handler installed yet.
            {
                let mut st = src.state.lock().unwrap();
                while !src.cancelled.load(Ordering::Acquire)
                    && (st.suspend_count > 0 || (st.event_fn.is_none() && st.event_block == 0))
                {
                    st = src.cv.wait(st).unwrap();
                }
            }
            if src.cancelled.load(Ordering::Acquire) {
                break;
            }

            let watch_fd = match src.kind {
                DispatchSourceKind::MachRecv => {
                    if owned_mach_fd < 0 {
                        if let Some(fd) = crate::mach_ipc::mach_port_eventfd(src.handle as u32) {
                            owned_mach_fd = fd;
                        } else {
                            // Port might not have an eventfd yet; wait briefly and retry.
                            std::thread::sleep(Duration::from_millis(5));
                            continue;
                        }
                    }
                    owned_mach_fd
                }
                DispatchSourceKind::Read | DispatchSourceKind::Write => src.handle as c_int,
                _ => break,
            };

            if watch_fd < 0 {
                break;
            }

            let events = if src.kind == DispatchSourceKind::Write { POLLOUT } else { POLLIN };
            let mut pfds = [
                PollFd { fd: watch_fd, events, revents: 0 },
                PollFd { fd: src.wake_evfd, events: POLLIN, revents: 0 },
            ];
            let nfds = if src.wake_evfd >= 0 { 2 } else { 1 };
            // Whoever ends or changes it wakes it.
            let pr = unsafe { poll(pfds.as_mut_ptr(), nfds, if nfds == 2 { 5000 } else { 100 }) };

            if src.cancelled.load(Ordering::Acquire) {
                break;
            }
            if nfds == 2 && (pfds[1].revents & POLLIN) != 0 {
                source_drain_evfd(src.wake_evfd);
            }
            if pr <= 0 {
                continue;
            }
            let rev = pfds[0].revents;
            if (rev & POLLNVAL) != 0 {
                break;
            }
            let triggered = if src.kind == DispatchSourceKind::Write {
                (rev & (POLLOUT | POLLERR | POLLHUP)) != 0
            } else {
                (rev & (POLLIN | POLLHUP | POLLERR)) != 0
            };
            if !triggered {
                continue;
            }

            let avail_data: usize = if src.kind == DispatchSourceKind::Read {
                let mut nbytes: c_int = 0;
                if unsafe { ioctl(watch_fd, 0x541bu64, &mut nbytes as *mut c_int) } == 0 && nbytes > 0 {
                    nbytes as usize
                } else {
                    1
                }
            } else {
                1
            };

            let (ev_fn, ev_block, ctx, q_addr) = {
                let mut st = src.state.lock().unwrap();
                if src.cancelled.load(Ordering::Acquire) || st.suspend_count > 0 {
                    continue;
                }
                if st.event_fn.is_none() && st.event_block == 0 {
                    continue;
                }
                st.current_data = avail_data;
                let retained_blk = if st.event_block != 0 {
                    block_copy(st.event_block as *mut c_void) as usize
                } else {
                    0
                };
                (st.event_fn, retained_blk, st.context, src.queue.load(Ordering::Acquire))
            };

            // Invoke handler synchronously on source.queue so MACH_RECV/READ handlers finish
            // reading the message/bytes before we re-poll (prevents busy-spin while delivering
            // every queued message!).
            dispatch_source_invoke_sync(&src, q_addr, ev_fn, ev_block, ctx);
        }

        if owned_mach_fd >= 0 {
            unsafe { close(owned_mach_fd); }
        }
    });
}

fn spawn_source_data_worker(src: Arc<DispatchSource>) {
    let _ = crate::gs_tls::spawn_named("gcd-source-data", move || {
        loop {
            if src.cancelled.load(Ordering::Acquire) {
                break;
            }
            let (ev_fn, ev_block, ctx, q_addr) = {
                let mut st = src.state.lock().unwrap();
                loop {
                    if src.cancelled.load(Ordering::Acquire) {
                        return;
                    }
                    if st.suspend_count > 0
                        || st.pending_data == 0
                        || (st.event_fn.is_none() && st.event_block == 0)
                    {
                        st = src.cv.wait(st).unwrap();
                        continue;
                    }
                    st.current_data = std::mem::replace(&mut st.pending_data, 0);
                    let retained_blk = if st.event_block != 0 {
                        block_copy(st.event_block as *mut c_void) as usize
                    } else {
                        0
                    };
                    break (st.event_fn, retained_blk, st.context, src.queue.load(Ordering::Acquire));
                }
            };

            if src.cancelled.load(Ordering::Acquire) {
                if ev_block != 0 {
                    block_release(ev_block as *mut c_void);
                }
                break;
            }
            dispatch_source_invoke_sync(&src, q_addr, ev_fn, ev_block, ctx);
        }
    });
}

const DISPATCH_PROC_EXIT: usize = 0x8000_0000;

fn spawn_source_proc_worker(src: Arc<DispatchSource>) {
    let _ = crate::gs_tls::spawn_named("gcd-source-proc", move || {
        let pid = src.handle as c_int;
        if pid <= 0 {
            return;
        }
        /// A descriptor that is ready when the process has ended.
        struct Gone(c_int);
        impl Drop for Gone {
            fn drop(&mut self) {
                if self.0 >= 0 {
                    // SAFETY: made below, and nobody else's.
                    unsafe { close(self.0) };
                }
            }
        }
        unsafe extern "C" {
            fn syscall(n: i64, ...) -> i64;
        }
        const PIDFD_OPEN: i64 = 434;
        // In milliseconds: with it and without.
        const SELDOM: c_int = 5000;
        const OFTEN: c_int = 50;
        // SAFETY: a process, and no flags.
        let gone = Gone(unsafe { syscall(PIDFD_OPEN, pid as i64, 0i64) } as c_int);
        loop {
            if src.cancelled.load(Ordering::Acquire) {
                return;
            }
            const EPERM: c_int = 1;
            let mut end = PollFd { fd: gone.0, events: POLLIN, revents: 0 };
            // One that has ended is there until its parent has asked how, which may be this program.
            let alive = unsafe { poll(&mut end, 1, 0) == 0 && (gone.0 >= 0 || kill(pid, 0) == 0 || *__errno_location() == EPERM) };
            if !alive {
                if src.mask & DISPATCH_PROC_EXIT == 0 {
                    return;
                }
                let (ev_fn, ev_block, ctx, q_addr) = {
                    let mut st = src.state.lock().unwrap();
                    loop {
                        if src.cancelled.load(Ordering::Acquire) {
                            return;
                        }
                        if st.suspend_count > 0 || (st.event_fn.is_none() && st.event_block == 0) {
                            st = src.cv.wait(st).unwrap();
                            continue;
                        }
                        st.current_data = DISPATCH_PROC_EXIT;
                        let retained_blk = if st.event_block != 0 {
                            block_copy(st.event_block as *mut c_void) as usize
                        } else {
                            0
                        };
                        break (st.event_fn, retained_blk, st.context, src.queue.load(Ordering::Acquire));
                    }
                };
                if src.cancelled.load(Ordering::Acquire) {
                    if ev_block != 0 {
                        block_release(ev_block as *mut c_void);
                    }
                    return;
                }
                dispatch_source_invoke_sync(&src, q_addr, ev_fn, ev_block, ctx);
                return;
            }
            let mut fds = [PollFd { fd: gone.0, events: POLLIN, revents: 0 }, PollFd { fd: src.wake_evfd, events: POLLIN, revents: 0 }];
            // SAFETY: two descriptors; one below zero is passed over.
            unsafe { poll(fds.as_mut_ptr(), 2, if gone.0 >= 0 { SELDOM } else { OFTEN }) };
            source_drain_evfd(src.wake_evfd);
        }
    });
}

fn take_registration_job(
    src: &DispatchSource,
    st: &mut DispatchSourceState,
) -> Option<(Option<extern "C" fn(*mut c_void)>, usize, usize, usize)> {
    if st.reg_fired
        || !st.activated
        || st.suspend_count != 0
        || src.cancelled.load(Ordering::Acquire)
        || (st.reg_fn.is_none() && st.reg_block == 0)
    {
        return None;
    }
    st.reg_fired = true;
    let blk = if st.reg_block != 0 {
        block_copy(st.reg_block as *mut c_void) as usize
    } else {
        0
    };
    Some((st.reg_fn, blk, st.context, src.queue.load(Ordering::Acquire)))
}

fn enqueue_source_callback(job: Option<(Option<extern "C" fn(*mut c_void)>, usize, usize, usize)>) {
    if let Some((cfn, cblk, ctx, q_addr)) = job {
        let q = if q_addr == 0 { dispatch_get_global_queue(0, 0) } else { q_addr as *mut c_void };
        if cblk != 0 {
            dispatch_async_f(q, cblk as *mut c_void, run_source_block_and_release);
        } else if let Some(f) = cfn {
            dispatch_async_f(q, ctx as *mut c_void, f);
        }
    }
}

fn maybe_start_source_worker(raw: *const DispatchSource, st: &mut DispatchSourceState) {
    let src = unsafe { &*raw };
    if st.suspend_count != 0 || st.worker_started || src.cancelled.load(Ordering::Acquire) {
        return;
    }
    let has_handler = st.event_fn.is_some() || st.event_block != 0;
    let should_start = match src.kind {
        DispatchSourceKind::Timer => st.timer.is_some() && has_handler,
        DispatchSourceKind::MachRecv | DispatchSourceKind::Read | DispatchSourceKind::Write | DispatchSourceKind::Proc => {
            has_handler
        }
        DispatchSourceKind::DataAdd | DispatchSourceKind::DataOr => st.pending_data != 0 && has_handler,
        DispatchSourceKind::Other => st.timer.is_some() && has_handler,
    };
    if !should_start {
        return;
    }
    st.worker_started = true;
    let arc = unsafe {
        Arc::increment_strong_count(raw);
        Arc::from_raw(raw)
    };
    match src.kind {
        DispatchSourceKind::Timer | DispatchSourceKind::Other => spawn_source_timer_worker(arc),
        DispatchSourceKind::MachRecv | DispatchSourceKind::Read | DispatchSourceKind::Write => {
            spawn_source_io_worker(arc);
        }
        DispatchSourceKind::Proc => spawn_source_proc_worker(arc),
        DispatchSourceKind::DataAdd | DispatchSourceKind::DataOr => spawn_source_data_worker(arc),
    }
}

pub extern "C" fn dispatch_source_create(
    source_type: *const c_void,
    handle: usize,
    mask: usize,
    queue: *mut c_void,
) -> *mut c_void {
    let kind = classify_source_type(source_type);
    let wake_evfd = match kind {
        DispatchSourceKind::MachRecv | DispatchSourceKind::Read | DispatchSourceKind::Write | DispatchSourceKind::Proc => {
            unsafe { eventfd(0, EFD_NONBLOCK | EFD_CLOEXEC) }
        }
        _ => -1,
    };
    if is_valid_ptr(queue) {
        dispatch_retain(queue);
    }
    let src = Arc::new(DispatchSource {
        meta: DispatchMeta::new(DISPATCH_SOURCE_MAGIC),
        kind,
        handle,
        mask,
        queue: AtomicUsize::new(queue as usize),
        wake_evfd,
        state: Mutex::new(DispatchSourceState {
            suspend_count: 1, // Dispatch sources are created suspended per Apple spec.
            activated: false,
            event_fn: None,
            event_block: 0,
            cancel_fn: None,
            cancel_block: 0,
            cancel_fired: false,
            reg_fn: None,
            reg_block: 0,
            reg_fired: false,
            context: 0,
            pending_data: 0,
            current_data: 0,
            timer: None,
            timer_gen: 0,
            worker_started: false,
        }),
        cv: Condvar::new(),
        cancelled: AtomicBool::new(false),
    });
    Arc::into_raw(src) as *mut c_void
}

pub extern "C" fn dispatch_source_set_timer(
    source: *mut c_void,
    start: u64,
    interval: u64,
    leeway: u64,
) {
    if !is_valid_ptr(source) { return; }
    let raw = source as *const DispatchSource;
    let src = unsafe { &*raw };
    if src.meta.magic != DISPATCH_SOURCE_MAGIC { return; }
    let mut st = src.state.lock().unwrap();
    st.timer = Some(TimerSpec {
        start_ns: start,
        interval_ns: interval,
        _leeway_ns: leeway,
    });
    st.timer_gen = st.timer_gen.wrapping_add(1).max(1);
    maybe_start_source_worker(raw, &mut st);
    src.cv.notify_all();
}

pub extern "C" fn dispatch_source_set_event_handler_f(
    source: *mut c_void,
    handler: Option<extern "C" fn(*mut c_void)>,
) {
    if !is_valid_ptr(source) { return; }
    let raw = source as *const DispatchSource;
    let src = unsafe { &*raw };
    if src.meta.magic != DISPATCH_SOURCE_MAGIC { return; }
    let old_blk = {
        let mut st = src.state.lock().unwrap();
        let old = std::mem::replace(&mut st.event_block, 0);
        st.event_fn = handler;
        maybe_start_source_worker(raw, &mut st);
        src.cv.notify_all();
        old
    };
    if old_blk != 0 {
        block_release(old_blk as *mut c_void);
    }
}

pub extern "C" fn dispatch_source_set_event_handler(source: *mut c_void, block: *mut c_void) {
    if !is_valid_ptr(source) { return; }
    let raw = source as *const DispatchSource;
    let src = unsafe { &*raw };
    if src.meta.magic != DISPATCH_SOURCE_MAGIC { return; }
    let copied = if is_valid_ptr(block) {
        block_copy(block) as usize
    } else {
        0
    };
    let old_blk = {
        let mut st = src.state.lock().unwrap();
        let old = std::mem::replace(&mut st.event_block, copied);
        st.event_fn = None;
        maybe_start_source_worker(raw, &mut st);
        src.cv.notify_all();
        old
    };
    if old_blk != 0 {
        block_release(old_blk as *mut c_void);
    }
}

pub extern "C" fn dispatch_source_set_cancel_handler_f(
    source: *mut c_void,
    handler: Option<extern "C" fn(*mut c_void)>,
) {
    if !is_valid_ptr(source) { return; }
    let src = unsafe { &*(source as *const DispatchSource) };
    if src.meta.magic != DISPATCH_SOURCE_MAGIC { return; }
    let old_blk = {
        let mut st = src.state.lock().unwrap();
        let old = std::mem::replace(&mut st.cancel_block, 0);
        st.cancel_fn = handler;
        old
    };
    if old_blk != 0 {
        block_release(old_blk as *mut c_void);
    }
}

pub extern "C" fn dispatch_source_set_cancel_handler(source: *mut c_void, block: *mut c_void) {
    if !is_valid_ptr(source) { return; }
    let src = unsafe { &*(source as *const DispatchSource) };
    if src.meta.magic != DISPATCH_SOURCE_MAGIC { return; }
    let copied = if is_valid_ptr(block) {
        block_copy(block) as usize
    } else {
        0
    };
    let old_blk = {
        let mut st = src.state.lock().unwrap();
        let old = std::mem::replace(&mut st.cancel_block, copied);
        st.cancel_fn = None;
        old
    };
    if old_blk != 0 {
        block_release(old_blk as *mut c_void);
    }
}

pub extern "C" fn dispatch_source_set_registration_handler_f(
    source: *mut c_void,
    handler: Option<extern "C" fn(*mut c_void)>,
) {
    if !is_valid_ptr(source) { return; }
    let src = unsafe { &*(source as *const DispatchSource) };
    if src.meta.magic != DISPATCH_SOURCE_MAGIC { return; }
    let (old_blk, reg_job) = {
        let mut st = src.state.lock().unwrap();
        let old = std::mem::replace(&mut st.reg_block, 0);
        st.reg_fn = handler;
        let job = take_registration_job(src, &mut st);
        (old, job)
    };
    if old_blk != 0 {
        block_release(old_blk as *mut c_void);
    }
    enqueue_source_callback(reg_job);
}

pub extern "C" fn dispatch_source_set_registration_handler(source: *mut c_void, block: *mut c_void) {
    if !is_valid_ptr(source) { return; }
    let src = unsafe { &*(source as *const DispatchSource) };
    if src.meta.magic != DISPATCH_SOURCE_MAGIC { return; }
    let copied = if is_valid_ptr(block) {
        block_copy(block) as usize
    } else {
        0
    };
    let (old_blk, reg_job) = {
        let mut st = src.state.lock().unwrap();
        let old = std::mem::replace(&mut st.reg_block, copied);
        st.reg_fn = None;
        let job = take_registration_job(src, &mut st);
        (old, job)
    };
    if old_blk != 0 {
        block_release(old_blk as *mut c_void);
    }
    enqueue_source_callback(reg_job);
}

pub extern "C" fn dispatch_source_get_extended_data(source: *const c_void) -> usize {
    dispatch_source_get_data(source)
}

pub extern "C" fn dispatch_source_get_data(source: *const c_void) -> usize {
    if !is_valid_ptr(source) { return 0; }
    let src = unsafe { &*(source as *const DispatchSource) };
    if src.meta.magic != DISPATCH_SOURCE_MAGIC { return 0; }
    let st = src.state.lock().unwrap();
    if st.current_data != 0 { st.current_data } else { st.pending_data }
}

pub extern "C" fn dispatch_source_get_handle(source: *const c_void) -> usize {
    if !is_valid_ptr(source) { return 0; }
    let src = unsafe { &*(source as *const DispatchSource) };
    if src.meta.magic != DISPATCH_SOURCE_MAGIC { return 0; }
    src.handle
}

pub extern "C" fn dispatch_source_get_mask(source: *const c_void) -> usize {
    if !is_valid_ptr(source) { return 0; }
    let src = unsafe { &*(source as *const DispatchSource) };
    if src.meta.magic != DISPATCH_SOURCE_MAGIC { return 0; }
    src.mask
}

pub extern "C" fn dispatch_source_testcancel(source: *const c_void) -> usize {
    if !is_valid_ptr(source) { return 0; }
    let src = unsafe { &*(source as *const DispatchSource) };
    if src.meta.magic != DISPATCH_SOURCE_MAGIC { return 0; }
    usize::from(src.cancelled.load(Ordering::Acquire))
}

pub extern "C" fn dispatch_source_merge_data(source: *mut c_void, value: usize) {
    if !is_valid_ptr(source) || value == 0 { return; }
    let raw = source as *const DispatchSource;
    let src = unsafe { &*raw };
    if src.meta.magic != DISPATCH_SOURCE_MAGIC || src.cancelled.load(Ordering::Acquire) {
        return;
    }
    let mut st = src.state.lock().unwrap();
    match src.kind {
        DispatchSourceKind::DataOr => st.pending_data |= value,
        _ => st.pending_data = st.pending_data.saturating_add(value),
    }
    maybe_start_source_worker(raw, &mut st);
    src.cv.notify_all();
}

pub extern "C" fn dispatch_activate(obj: *mut c_void) {
    if !is_valid_ptr(obj) { return; }
    let magic = unsafe { (*(obj as *const DispatchMeta)).magic };
    if magic == DISPATCH_SOURCE_MAGIC {
        let raw = obj as *const DispatchSource;
        let src = unsafe { &*raw };
        let reg_job = {
            let mut st = src.state.lock().unwrap();
            if !st.activated {
                st.activated = true;
                if st.suspend_count > 0 {
                    st.suspend_count -= 1;
                }
                maybe_start_source_worker(raw, &mut st);
                src.cv.notify_all();
                source_poke_evfd(src.wake_evfd);
                take_registration_job(src, &mut st)
            } else {
                None
            }
        };
        enqueue_source_callback(reg_job);
    } else {
        crate::queues::activate(obj);
    }
}

pub extern "C" fn dispatch_set_target_queue(obj: *mut c_void, target: *mut c_void) {
    if !is_valid_ptr(obj) { return; }
    let magic = unsafe { (*(obj as *const DispatchMeta)).magic };
    if magic == DISPATCH_QUEUE_MAGIC {
        return crate::queues::set_target(obj, target);
    }
    if target.is_null() { return; }
    if magic == DISPATCH_SOURCE_MAGIC {
        let src = unsafe { &*(obj as *const DispatchSource) };
        dispatch_retain(target);
        let old = src.queue.swap(target as usize, Ordering::AcqRel);
        if is_valid_ptr(old as *const c_void) {
            dispatch_release(old as *mut c_void);
        }
    }
}

pub extern "C" fn dispatch_resume(obj: *mut c_void) {
    if !is_valid_ptr(obj) { return; }
    let magic = unsafe { (*(obj as *const DispatchMeta)).magic };
    if magic == DISPATCH_SOURCE_MAGIC {
        let raw = obj as *const DispatchSource;
        let src = unsafe { &*raw };
        let reg_job = {
            let mut st = src.state.lock().unwrap();
            st.activated = true;
            if st.suspend_count > 0 {
                st.suspend_count -= 1;
            }
            maybe_start_source_worker(raw, &mut st);
            src.cv.notify_all();
            source_poke_evfd(src.wake_evfd);
            take_registration_job(src, &mut st)
        };
        enqueue_source_callback(reg_job);
    } else {
        crate::queues::resume(obj);
    }
}

pub extern "C" fn dispatch_suspend(obj: *mut c_void) {
    if !is_valid_ptr(obj) { return; }
    let magic = unsafe { (*(obj as *const DispatchMeta)).magic };
    if magic == DISPATCH_SOURCE_MAGIC {
        let src = unsafe { &*(obj as *const DispatchSource) };
        let mut st = src.state.lock().unwrap();
        st.suspend_count += 1;
        src.cv.notify_all();
        source_poke_evfd(src.wake_evfd);
    } else {
        crate::queues::suspend(obj);
    }
}

pub extern "C" fn dispatch_source_cancel(source: *mut c_void) {
    if !is_valid_ptr(source) { return; }
    let src = unsafe { &*(source as *const DispatchSource) };
    if src.meta.magic != DISPATCH_SOURCE_MAGIC { return; }
    src.cancelled.store(true, Ordering::Release);
    source_poke_evfd(src.wake_evfd);
    let cancel_job = {
        let mut st = src.state.lock().unwrap();
        src.cv.notify_all();
        if !st.cancel_fired && (st.cancel_fn.is_some() || st.cancel_block != 0) {
            st.cancel_fired = true;
            let blk = if st.cancel_block != 0 {
                block_copy(st.cancel_block as *mut c_void) as usize
            } else {
                0
            };
            Some((st.cancel_fn, blk, st.context, src.queue.load(Ordering::Acquire)))
        } else {
            None
        }
    };
    if let Some((cfn, cblk, ctx, q_addr)) = cancel_job {
        let q = if q_addr == 0 { dispatch_get_global_queue(0, 0) } else { q_addr as *mut c_void };
        if cblk != 0 {
            dispatch_async_f(q, cblk as *mut c_void, run_source_block_and_release);
        } else if let Some(f) = cfn {
            dispatch_async_f(q, ctx as *mut c_void, f);
        }
    }
}

pub extern "C" fn dispatch_set_context(obj: *mut c_void, context: *mut c_void) {
    if !is_valid_ptr(obj) { return; }
    let meta = unsafe { &*(obj as *const DispatchMeta) };
    if !is_known_dispatch_magic(meta.magic) { return; }
    meta.context.store(context as usize, Ordering::Release);
    if meta.magic == DISPATCH_SOURCE_MAGIC {
        let src = unsafe { &*(obj as *const DispatchSource) };
        src.state.lock().unwrap().context = context as usize;
    }
}

pub extern "C" fn dispatch_get_context(obj: *const c_void) -> *mut c_void {
    if !is_valid_ptr(obj) { return std::ptr::null_mut(); }
    let meta = unsafe { &*(obj as *const DispatchMeta) };
    if !is_known_dispatch_magic(meta.magic) { return std::ptr::null_mut(); }
    meta.context.load(Ordering::Acquire) as *mut c_void
}

pub extern "C" fn dispatch_set_finalizer_f(obj: *mut c_void, finalizer: Option<extern "C" fn(*mut c_void)>) {
    if !is_valid_ptr(obj) { return; }
    let meta = unsafe { &*(obj as *const DispatchMeta) };
    if !is_known_dispatch_magic(meta.magic) { return; }
    meta.finalizer.store(finalizer.map(|f| f as usize).unwrap_or(0), Ordering::Release);
}

pub extern "C" fn dispatch_retain(obj: *mut c_void) {
    if !is_valid_ptr(obj) { return; }
    let meta = unsafe { &*(obj as *const DispatchMeta) };
    if meta.magic == DISPATCH_SOURCE_MAGIC {
        unsafe { Arc::increment_strong_count(obj as *const DispatchSource); }
    } else if is_known_dispatch_magic(meta.magic) {
        let rc = meta.refcount.load(Ordering::Relaxed);
        if rc < DISPATCH_STATIC_REFCOUNT / 2 {
            meta.refcount.fetch_add(1, Ordering::Relaxed);
        }
    }
}

pub extern "C" fn dispatch_release(obj: *mut c_void) {
    if !is_valid_ptr(obj) { return; }
    let meta = unsafe { &*(obj as *const DispatchMeta) };
    if meta.magic == DISPATCH_SOURCE_MAGIC {
        unsafe { drop(Arc::from_raw(obj as *const DispatchSource)); }
        return;
    }
    if !is_known_dispatch_magic(meta.magic) {
        return;
    }
    let rc = meta.refcount.load(Ordering::Relaxed);
    if rc >= DISPATCH_STATIC_REFCOUNT / 2 {
        return;
    }
    if meta.refcount.fetch_sub(1, Ordering::Release) == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        run_dispatch_finalizer(meta);
        unsafe {
            match meta.magic {
                DISPATCH_QUEUE_MAGIC => drop(Box::from_raw(obj as *mut DispatchQueue)),
                DISPATCH_SEMA_MAGIC => drop(Box::from_raw(obj as *mut DispatchSemaphore)),
                DISPATCH_GROUP_MAGIC => drop(Box::from_raw(obj as *mut DispatchGroup)),
                DISPATCH_DATA_MAGIC => drop(Box::from_raw(obj as *mut DispatchData)),
                OS_LOG_MAGIC => drop(Box::from_raw(obj as *mut OsLogObj)),
                _ => {}
            }
        }
    }
}

pub extern "C" fn os_retain(obj: *mut c_void) -> *mut c_void {
    dispatch_retain(obj);
    obj
}

pub extern "C" fn os_release(obj: *mut c_void) {
    dispatch_release(obj);
}

// --- Apple Unified Logging (`os_log`) ---

#[repr(C)]
struct OsLogObj {
    meta: DispatchMeta,
    subsystem: String,
    category: String,
}

pub extern "C" fn os_log_create(subsystem: *const c_char, category: *const c_char) -> *mut c_void {
    let sub = if subsystem.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(subsystem).to_string_lossy().into_owned() }
    };
    let cat = if category.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(category).to_string_lossy().into_owned() }
    };
    Box::into_raw(Box::new(OsLogObj {
        meta: DispatchMeta::new(OS_LOG_MAGIC),
        subsystem: sub,
        category: cat,
    })) as *mut c_void
}

/// `_os_log_create`, which is also told which image asks.
pub extern "C" fn os_log_create_for(_image: *const c_void, subsystem: *const c_char, category: *const c_char) -> *mut c_void {
    os_log_create(subsystem, category)
}
/// `OS_LOG_DISABLED`: the log that takes nothing.
pub fn os_log_disabled() -> usize {
    static LOG: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *LOG.get_or_init(|| os_log_create(std::ptr::null(), c"disabled".as_ptr()) as usize)
}

pub extern "C" fn os_log_type_enabled(oslog: *const c_void, log_type: u8) -> bool {
    if oslog as usize == os_log_disabled() {
        return false;
    }
    match log_type {
        0x00 | 0x01 | 0x10 | 0x11 => true, // DEFAULT, INFO, ERROR, FAULT
        0x02 => std::env::var_os("OBUNTU_OS_LOG_DEBUG").is_some(), // DEBUG
        _ => false,
    }
}

// --- Darwin libc++ C++20 64-bit atomic wait/notify (`__cxx_atomic_contention_t = long long`) ---

const LIBCPP_TABLE_LEN: usize = 256;

#[repr(align(64))]
struct ContentionBucket {
    seq: AtomicU32,
}

static LIBCPP_CONTENTION: std::sync::OnceLock<Box<[ContentionBucket; LIBCPP_TABLE_LEN]>> = std::sync::OnceLock::new();

fn contention_bucket(ptr: *const c_void) -> &'static ContentionBucket {
    let tbl = LIBCPP_CONTENTION.get_or_init(|| {
        let mut v = Vec::with_capacity(LIBCPP_TABLE_LEN);
        for _ in 0..LIBCPP_TABLE_LEN {
            v.push(ContentionBucket { seq: AtomicU32::new(0) });
        }
        v.into_boxed_slice().try_into().ok().unwrap()
    });
    let idx = ((ptr as usize) >> 4) & (LIBCPP_TABLE_LEN - 1);
    &tbl[idx]
}

pub extern "C" fn libcpp_atomic_monitor(ptr: *const c_void) -> i64 {
    contention_bucket(ptr).seq.load(Ordering::Acquire) as i64
}

pub extern "C" fn libcpp_atomic_wait(ptr: *const c_void, expected: i64) {
    let b = contention_bucket(ptr);
    let exp32 = expected as u32;
    if b.seq.load(Ordering::Acquire) == exp32 {
        unsafe { futex_wait(&b.seq, exp32, 0); }
    }
}

pub extern "C" fn libcpp_atomic_notify_one(ptr: *const c_void) {
    let b = contention_bucket(ptr);
    b.seq.fetch_add(1, Ordering::Release);
    unsafe { futex_wake(&b.seq, 1); }
}

pub extern "C" fn libcpp_atomic_notify_all(ptr: *const c_void) {
    let b = contention_bucket(ptr);
    b.seq.fetch_add(1, Ordering::Release);
    unsafe { futex_wake(&b.seq, i32::MAX); }
}

pub extern "C" fn libcpp_atomic_monitor_direct(ptr: *const c_void) -> i64 {
    if (ptr as usize) < 0x1000 { return 0; }
    unsafe { (&*(ptr as *const AtomicI64)).load(Ordering::Acquire) }
}

pub extern "C" fn libcpp_atomic_wait_direct(ptr: *const c_void, expected: i64) {
    if (ptr as usize) < 0x1000 { return; }
    let a = unsafe { &*(ptr as *const AtomicI64) };
    if a.load(Ordering::Acquire) == expected {
        unsafe { futex_wait(ptr as *const AtomicU32, expected as u32, 0); }
    }
}

pub extern "C" fn libcpp_atomic_notify_one_direct(ptr: *const c_void) {
    if (ptr as usize) < 0x1000 { return; }
    unsafe { futex_wake(ptr as *const AtomicU32, 1); }
}

pub extern "C" fn libcpp_atomic_notify_all_direct(ptr: *const c_void) {
    if (ptr as usize) < 0x1000 { return; }
    unsafe { futex_wake(ptr as *const AtomicU32, i32::MAX); }
}
