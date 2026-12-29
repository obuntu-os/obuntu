//! Spec-accurate Darwin `pthread_mutex_t` (64B, normal + recursive), `pthread_cond_t` (48B),
//! `pthread_rwlock_t` (200B), and `pthread_mutexattr_t` backed directly by Linux `FUTEX_*_PRIVATE`.
//!
//! Zero heap allocations; transparently handles Darwin static initializers
//! (`PTHREAD_MUTEX_INITIALIZER = 0x32AAABA7`, `PTHREAD_COND_INITIALIZER = 0x3CB0B1BB`,
//! `PTHREAD_RWLOCK_INITIALIZER = 0x2DA8B3B4`) without ever passing Darwin structs to glibc.

use std::collections::HashMap;
use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicI32, AtomicIsize, AtomicU32, AtomicU64, Ordering};

const SYS_FUTEX: i64 = 202;
const SYS_GETTID: i64 = 186;
const FUTEX_WAIT_PRIVATE: i32 = 128;
const FUTEX_WAKE_PRIVATE: i32 = 129;

const DARWIN_MUTEX_RECURSIVE: c_int = 2;
const DARWIN_EBUSY: c_int = 16;
const DARWIN_EINVAL: c_int = 22;
const DARWIN_ETIMEDOUT: c_int = 60;

extern "C" {
    fn syscall(num: i64, ...) -> i64;
    fn clock_gettime(clk_id: c_int, tp: *mut c_void) -> c_int;
    fn __errno_location() -> *mut c_int;
    fn pthread_attr_setdetachstate(attr: *mut c_void, detachstate: c_int) -> c_int;
    fn pthread_attr_getdetachstate(attr: *const c_void, detachstate: *mut c_int) -> c_int;
}

/// Translate Darwin `PTHREAD_CREATE_JOINABLE (1) -> Linux 0`, `PTHREAD_CREATE_DETACHED (2) -> Linux 1`.
pub extern "C" fn darwin_pthread_attr_setdetachstate(attr: *mut c_void, state: c_int) -> c_int {
    if attr.is_null() {
        return DARWIN_EINVAL;
    }
    let linux_state = match state {
        1 => 0, // Darwin PTHREAD_CREATE_JOINABLE -> Linux PTHREAD_CREATE_JOINABLE
        2 => 1, // Darwin PTHREAD_CREATE_DETACHED -> Linux PTHREAD_CREATE_DETACHED
        _ => return DARWIN_EINVAL,
    };
    let rc = unsafe { pthread_attr_setdetachstate(attr, linux_state) };
    if rc == 0 { 0 } else { crate::sysctl::linux_to_darwin_errno(rc) }
}

/// Translate Linux `PTHREAD_CREATE_JOINABLE (0) -> Darwin 1`, `PTHREAD_CREATE_DETACHED (1) -> Darwin 2`.
pub extern "C" fn darwin_pthread_attr_getdetachstate(attr: *const c_void, state_out: *mut c_int) -> c_int {
    if attr.is_null() || state_out.is_null() {
        return DARWIN_EINVAL;
    }
    let mut lstate: c_int = 0;
    let rc = unsafe { pthread_attr_getdetachstate(attr, &mut lstate) };
    if rc != 0 {
        return crate::sysctl::linux_to_darwin_errno(rc);
    }
    unsafe {
        *state_out = if lstate == 1 { 2 } else { 1 };
    }
    0
}

#[repr(C)]
pub struct Timespec {
    pub tv_sec: i64,
    pub tv_nsec: i64,
}

#[inline]
fn current_tid() -> u64 {
    (unsafe { syscall(SYS_GETTID) }).max(1) as u64
}

#[inline]
fn futex_wait(addr: *const AtomicU32, expected: u32, timeout: *const Timespec) -> i64 {
    unsafe { syscall(SYS_FUTEX, addr as usize, FUTEX_WAIT_PRIVATE as i64, expected as i64, timeout as usize, 0i64, 0i64) }
}

#[inline]
fn futex_wake(addr: *const AtomicU32, count: i32) {
    unsafe { syscall(SYS_FUTEX, addr as usize, FUTEX_WAKE_PRIVATE as i64, count as i64, 0i64, 0i64, 0i64); }
}

#[repr(C)]
struct DarwinMutexInner {
    sig: u64,          // +0: Darwin magic (0x32AAABA7)
    futex: AtomicU32,  // +8: 0=unlocked, 1=locked
    kind: u32,         // +12: 0=normal, 2=recursive
    owner: AtomicU64,  // +16: owner tid
    depth: AtomicU32,  // +24: recursion count
}

#[repr(C)]
struct DarwinMutexAttr {
    sig: u64,
    kind: c_int,
    policy: c_int,
}

pub extern "C" fn darwin_pthread_mutexattr_init(attr: *mut u8) -> c_int {
    if attr.is_null() { return DARWIN_EINVAL; }
    unsafe {
        std::ptr::write_bytes(attr, 0, 16);
        let a = &mut *(attr as *mut DarwinMutexAttr);
        a.sig = 0x4d54_5841;
        a.kind = 0;
        a.policy = 0;
    }
    0
}

pub extern "C" fn darwin_pthread_mutexattr_destroy(_attr: *mut u8) -> c_int {
    0
}

pub extern "C" fn darwin_pthread_mutexattr_settype(attr: *mut u8, kind: c_int) -> c_int {
    if attr.is_null() { return DARWIN_EINVAL; }
    unsafe { (*(attr as *mut DarwinMutexAttr)).kind = kind; }
    0
}

pub extern "C" fn darwin_pthread_mutexattr_gettype(attr: *const u8, out: *mut c_int) -> c_int {
    if attr.is_null() || out.is_null() { return DARWIN_EINVAL; }
    unsafe { *out = (*(attr as *const DarwinMutexAttr)).kind; }
    0
}

pub extern "C" fn darwin_pthread_mutexattr_setpolicy_np(attr: *mut u8, policy: c_int) -> c_int {
    if attr.is_null() { return DARWIN_EINVAL; }
    unsafe { (*(attr as *mut DarwinMutexAttr)).policy = policy; }
    0
}

pub extern "C" fn darwin_pthread_mutex_init(m: *mut u8, attr: *const u8) -> c_int {
    if m.is_null() { return DARWIN_EINVAL; }
    let kind = if !attr.is_null() {
        unsafe { (*(attr as *const DarwinMutexAttr)).kind as u32 }
    } else {
        0
    };
    unsafe {
        std::ptr::write_bytes(m, 0, 64);
        let dm = &mut *(m as *mut DarwinMutexInner);
        dm.sig = 0x32AA_ABA7;
        dm.kind = kind;
    }
    0
}

const DARWIN_MUTEX_ERRORCHECK: c_int = 1;
impl DarwinMutexInner {
    /// What kind it is: one that was never initialized by a call says so by its first bytes.
    fn kind(&self) -> c_int {
        const BEGAN_ERRORCHECK: u32 = 0x32AA_ABA1;
        const BEGAN_RECURSIVE: u32 = 0x32AA_ABA2;
        match self.sig as u32 {
            BEGAN_RECURSIVE => DARWIN_MUTEX_RECURSIVE,
            BEGAN_ERRORCHECK => DARWIN_MUTEX_ERRORCHECK,
            _ => self.kind as c_int,
        }
    }
}

pub extern "C" fn darwin_pthread_mutex_lock(m: *mut u8) -> c_int {
    if m.is_null() { return DARWIN_EINVAL; }
    let dm = unsafe { &*(m as *const DarwinMutexInner) };
    let tid = current_tid();
    if dm.kind() == DARWIN_MUTEX_ERRORCHECK && dm.owner.load(Ordering::Relaxed) == tid {
        const EDEADLK: c_int = 11;
        return EDEADLK;
    }
    if dm.kind() == DARWIN_MUTEX_RECURSIVE && dm.owner.load(Ordering::Relaxed) == tid {
        dm.depth.fetch_add(1, Ordering::Relaxed);
        return 0;
    }
    crate::sync::os_unfair_lock_lock(&dm.futex as *const AtomicU32 as *mut AtomicU32);
    dm.owner.store(tid, Ordering::Relaxed);
    dm.depth.store(1, Ordering::Relaxed);
    0
}

pub extern "C" fn darwin_pthread_mutex_trylock(m: *mut u8) -> c_int {
    if m.is_null() { return DARWIN_EINVAL; }
    let dm = unsafe { &*(m as *const DarwinMutexInner) };
    let tid = current_tid();
    if dm.kind() == DARWIN_MUTEX_RECURSIVE && dm.owner.load(Ordering::Relaxed) == tid {
        dm.depth.fetch_add(1, Ordering::Relaxed);
        return 0;
    }
    if crate::sync::os_unfair_lock_trylock(&dm.futex as *const AtomicU32 as *mut AtomicU32) {
        dm.owner.store(tid, Ordering::Relaxed);
        dm.depth.store(1, Ordering::Relaxed);
        0
    } else {
        DARWIN_EBUSY
    }
}

pub extern "C" fn darwin_pthread_mutex_unlock(m: *mut u8) -> c_int {
    if m.is_null() { return DARWIN_EINVAL; }
    let dm = unsafe { &*(m as *const DarwinMutexInner) };
    if dm.kind() == DARWIN_MUTEX_ERRORCHECK && dm.owner.load(Ordering::Relaxed) != current_tid() {
        const EPERM: c_int = 1;
        return EPERM;
    }
    if dm.kind() == DARWIN_MUTEX_RECURSIVE {
        let prev = dm.depth.load(Ordering::Relaxed);
        if prev > 1 {
            dm.depth.store(prev - 1, Ordering::Relaxed);
            return 0;
        }
    }
    dm.owner.store(0, Ordering::Relaxed);
    dm.depth.store(0, Ordering::Relaxed);
    crate::sync::os_unfair_lock_unlock(&dm.futex as *const AtomicU32 as *mut AtomicU32);
    0
}

pub extern "C" fn darwin_pthread_mutex_destroy(_m: *mut u8) -> c_int {
    0
}

// --- Darwin `pthread_cond_t` (48 bytes) ---

pub extern "C" fn darwin_pthread_cond_init(c: *mut u8, _attr: *const c_void) -> c_int {
    if c.is_null() { return DARWIN_EINVAL; }
    unsafe { std::ptr::write_bytes(c, 0, 48); }
    0
}

pub extern "C" fn darwin_pthread_cond_destroy(_c: *mut u8) -> c_int {
    0
}

pub extern "C" fn darwin_pthread_cond_signal(c: *mut u8) -> c_int {
    if c.is_null() { return DARWIN_EINVAL; }
    let seq = unsafe { &*(c.add(8) as *const AtomicU32) };
    seq.fetch_add(1, Ordering::Release);
    futex_wake(seq, 1);
    0
}

pub extern "C" fn darwin_pthread_cond_broadcast(c: *mut u8) -> c_int {
    if c.is_null() { return DARWIN_EINVAL; }
    let seq = unsafe { &*(c.add(8) as *const AtomicU32) };
    seq.fetch_add(1, Ordering::Release);
    futex_wake(seq, i32::MAX);
    0
}

pub extern "C" fn darwin_pthread_cond_wait(c: *mut u8, m: *mut u8) -> c_int {
    if c.is_null() || m.is_null() { return DARWIN_EINVAL; }
    let seq = unsafe { &*(c.add(8) as *const AtomicU32) };
    let snap = seq.load(Ordering::Acquire);
    darwin_pthread_mutex_unlock(m);
    futex_wait(seq, snap, std::ptr::null());
    darwin_pthread_mutex_lock(m);
    0
}

pub extern "C" fn darwin_pthread_cond_timedwait(c: *mut u8, m: *mut u8, abstime: *const Timespec) -> c_int {
    if c.is_null() || m.is_null() { return DARWIN_EINVAL; }
    if abstime.is_null() { return darwin_pthread_cond_wait(c, m); }
    let seq = unsafe { &*(c.add(8) as *const AtomicU32) };
    let snap = seq.load(Ordering::Acquire);
    let mut now = Timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { clock_gettime(0, &mut now as *mut Timespec as *mut c_void); }
    let abs = unsafe { &*abstime };
    let mut rel_sec = abs.tv_sec - now.tv_sec;
    let mut rel_nsec = abs.tv_nsec - now.tv_nsec;
    if rel_nsec < 0 {
        rel_sec -= 1;
        rel_nsec += 1_000_000_000;
    }
    if rel_sec < 0 {
        return DARWIN_ETIMEDOUT;
    }
    let rel = Timespec { tv_sec: rel_sec, tv_nsec: rel_nsec };
    darwin_pthread_mutex_unlock(m);
    let rc = futex_wait(seq, snap, &rel);
    let timed_out = rc == -110 || (rc == -1 && unsafe { *__errno_location() } == 110);
    darwin_pthread_mutex_lock(m);
    if timed_out { DARWIN_ETIMEDOUT } else { 0 }
}

pub extern "C" fn darwin_pthread_cond_timedwait_relative_np(
    c: *mut u8,
    m: *mut u8,
    reltime: *const Timespec,
) -> c_int {
    if c.is_null() || m.is_null() { return DARWIN_EINVAL; }
    if reltime.is_null() { return darwin_pthread_cond_wait(c, m); }
    let rel = unsafe { &*reltime };
    if rel.tv_nsec < 0 || rel.tv_nsec >= 1_000_000_000 {
        return DARWIN_EINVAL;
    }
    if rel.tv_sec < 0 {
        return DARWIN_ETIMEDOUT;
    }
    let mut now = Timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { clock_gettime(0, &mut now as *mut Timespec as *mut c_void); }
    let mut abs_sec = now.tv_sec.saturating_add(rel.tv_sec);
    let mut abs_nsec = now.tv_nsec + rel.tv_nsec;
    if abs_nsec >= 1_000_000_000 {
        abs_sec = abs_sec.saturating_add(1);
        abs_nsec -= 1_000_000_000;
    }
    let abstime = Timespec { tv_sec: abs_sec, tv_nsec: abs_nsec };
    darwin_pthread_cond_timedwait(c, m, &abstime)
}

const QOS_OVERRIDE_MAGIC: u64 = 0x514f_534f_5652_3031;

#[repr(C)]
struct PthreadQosOverride {
    magic: u64,
    _thread: usize,
    _qos_class: u32,
    _rel_priority: c_int,
}

pub extern "C" fn darwin_pthread_override_qos_class_start_np(
    thread: *mut c_void,
    qos_class: u32,
    rel_priority: c_int,
) -> *mut c_void {
    Box::into_raw(Box::new(PthreadQosOverride {
        magic: QOS_OVERRIDE_MAGIC,
        _thread: thread as usize,
        _qos_class: qos_class,
        _rel_priority: rel_priority,
    })) as *mut c_void
}

pub extern "C" fn darwin_pthread_override_qos_class_end_np(override_handle: *mut c_void) -> c_int {
    let addr = override_handle as usize;
    if addr >= 0x1000 && (addr & 7) == 0 {
        let obj = unsafe { &*(override_handle as *const PthreadQosOverride) };
        if obj.magic == QOS_OVERRIDE_MAGIC {
            unsafe { drop(Box::from_raw(override_handle as *mut PthreadQosOverride)); }
            return 0;
        }
    }
    DARWIN_EINVAL
}

// --- Darwin `pthread_rwlock_t` (200 bytes) ---

pub extern "C" fn darwin_pthread_rwlock_init(rw: *mut u8, _attr: *const c_void) -> c_int {
    if rw.is_null() { return DARWIN_EINVAL; }
    unsafe { std::ptr::write_bytes(rw, 0, 200); }
    0
}

pub extern "C" fn darwin_pthread_rwlock_destroy(_rw: *mut u8) -> c_int {
    0
}

pub extern "C" fn darwin_pthread_rwlock_rdlock(rw: *mut u8) -> c_int {
    if rw.is_null() { return DARWIN_EINVAL; }
    let state = unsafe { &*(rw.add(8) as *const AtomicI32) };
    loop {
        let s = state.load(Ordering::Acquire);
        if s >= 0 {
            if state.compare_exchange_weak(s, s + 1, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                return 0;
            }
        } else {
            futex_wait(state as *const AtomicI32 as *const AtomicU32, s as u32, std::ptr::null());
        }
    }
}

pub extern "C" fn darwin_pthread_rwlock_tryrdlock(rw: *mut u8) -> c_int {
    if rw.is_null() { return DARWIN_EINVAL; }
    let state = unsafe { &*(rw.add(8) as *const AtomicI32) };
    let s = state.load(Ordering::Acquire);
    if s >= 0 && state.compare_exchange(s, s + 1, Ordering::AcqRel, Ordering::Acquire).is_ok() {
        0
    } else {
        DARWIN_EBUSY
    }
}

pub extern "C" fn darwin_pthread_rwlock_wrlock(rw: *mut u8) -> c_int {
    if rw.is_null() { return DARWIN_EINVAL; }
    let state = unsafe { &*(rw.add(8) as *const AtomicI32) };
    loop {
        let s = state.load(Ordering::Acquire);
        if s == 0 {
            if state.compare_exchange_weak(0, -1, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                return 0;
            }
        } else {
            futex_wait(state as *const AtomicI32 as *const AtomicU32, s as u32, std::ptr::null());
        }
    }
}

pub extern "C" fn darwin_pthread_rwlock_trywrlock(rw: *mut u8) -> c_int {
    if rw.is_null() { return DARWIN_EINVAL; }
    let state = unsafe { &*(rw.add(8) as *const AtomicI32) };
    if state.compare_exchange(0, -1, Ordering::AcqRel, Ordering::Acquire).is_ok() {
        0
    } else {
        DARWIN_EBUSY
    }
}

pub extern "C" fn darwin_pthread_rwlock_unlock(rw: *mut u8) -> c_int {
    if rw.is_null() { return DARWIN_EINVAL; }
    let state = unsafe { &*(rw.add(8) as *const AtomicI32) };
    let s = state.load(Ordering::Acquire);
    if s < 0 {
        state.store(0, Ordering::Release);
        futex_wake(state as *const AtomicI32 as *const AtomicU32, i32::MAX);
    } else if s > 0 {
        if state.fetch_sub(1, Ordering::Release) == 1 {
            futex_wake(state as *const AtomicI32 as *const AtomicU32, i32::MAX);
        }
    }
    0
}

// --- Apple `libc++.1.dylib` (`std::__1`) synchronization ABI wrappers ---
// macOS `std::__1::mutex` embeds Darwin's 64-byte `pthread_mutex_t` (`0x32AAABA7` constexpr init),
// which MUST NOT be handed to Linux `libc++.so.1` (glibc `pthread_mutex_lock` spins forever on 0x32AAABA7!).

pub extern "C" fn libcxx_mutex_lock(m: *mut u8) { darwin_pthread_mutex_lock(m); }
pub extern "C" fn libcxx_mutex_try_lock(m: *mut u8) -> bool { darwin_pthread_mutex_trylock(m) == 0 }
pub extern "C" fn libcxx_mutex_unlock(m: *mut u8) { darwin_pthread_mutex_unlock(m); }
pub extern "C" fn libcxx_mutex_destroy(m: *mut u8) { darwin_pthread_mutex_destroy(m); }

pub extern "C" fn libcxx_rec_mutex_ctor(m: *mut u8) {
    let mut attr = [0u8; 16];
    darwin_pthread_mutexattr_init(attr.as_mut_ptr());
    darwin_pthread_mutexattr_settype(attr.as_mut_ptr(), DARWIN_MUTEX_RECURSIVE);
    darwin_pthread_mutex_init(m, attr.as_ptr());
}

pub extern "C" fn libcxx_cv_wait(cv: *mut u8, unique_lock: *mut *mut u8) {
    if !unique_lock.is_null() {
        let m = unsafe { *unique_lock };
        darwin_pthread_cond_wait(cv, m);
    }
}

pub extern "C" fn libcxx_cv_timed_wait(cv: *mut u8, unique_lock: *mut *mut u8, abs_ns: i64) {
    if !unique_lock.is_null() {
        let m = unsafe { *unique_lock };
        let ts = Timespec { tv_sec: abs_ns / 1_000_000_000, tv_nsec: abs_ns.rem_euclid(1_000_000_000) };
        darwin_pthread_cond_timedwait(cv, m, &ts);
    }
}

pub extern "C" fn libcxx_cv_notify_one(cv: *mut u8) { darwin_pthread_cond_signal(cv); }
pub extern "C" fn libcxx_cv_notify_all(cv: *mut u8) { darwin_pthread_cond_broadcast(cv); }
pub extern "C" fn libcxx_cv_destroy(cv: *mut u8) { darwin_pthread_cond_destroy(cv); }

// `std::__1::__shared_mutex_base` (behind `shared_mutex` and `shared_timed_mutex`): not a
// pthread rwlock but `{ mutex __mut_; condition_variable __gate1_, __gate2_; unsigned __state_; }`
// (168 bytes on Darwin). Inline code in the program (`shared_timed_mutex::try_lock_until`)
// touches these members directly, so the layout and algorithm are libc++'s own.
const SM_MUT: usize = 0;
const SM_GATE1: usize = 64;
const SM_GATE2: usize = 112;
const SM_STATE: usize = 160;
const SM_WRITE_ENTERED: u32 = 1 << 31;
const SM_N_READERS: u32 = !SM_WRITE_ENTERED;

struct SharedMutex(*mut u8);

impl SharedMutex {
    fn lock(&self) {
        darwin_pthread_mutex_lock(unsafe { self.0.add(SM_MUT) });
    }
    fn unlock(&self) {
        darwin_pthread_mutex_unlock(unsafe { self.0.add(SM_MUT) });
    }
    fn wait(&self, gate: usize) {
        darwin_pthread_cond_wait(unsafe { self.0.add(gate) }, unsafe { self.0.add(SM_MUT) });
    }
    fn state(&self) -> u32 {
        unsafe { (self.0.add(SM_STATE) as *const u32).read() }
    }
    fn set_state(&self, v: u32) {
        unsafe { (self.0.add(SM_STATE) as *mut u32).write(v) }
    }
}

pub extern "C" fn libcxx_shared_mutex_ctor(sm: *mut u8) {
    if sm.is_null() {
        return;
    }
    darwin_pthread_mutex_init(unsafe { sm.add(SM_MUT) }, std::ptr::null());
    darwin_pthread_cond_init(unsafe { sm.add(SM_GATE1) }, std::ptr::null());
    darwin_pthread_cond_init(unsafe { sm.add(SM_GATE2) }, std::ptr::null());
    SharedMutex(sm).set_state(0);
}

pub extern "C" fn libcxx_shared_mutex_lock(sm: *mut u8) {
    let m = SharedMutex(sm);
    m.lock();
    while m.state() & SM_WRITE_ENTERED != 0 {
        m.wait(SM_GATE1);
    }
    m.set_state(m.state() | SM_WRITE_ENTERED);
    while m.state() & SM_N_READERS != 0 {
        m.wait(SM_GATE2);
    }
    m.unlock();
}

pub extern "C" fn libcxx_shared_mutex_try_lock(sm: *mut u8) -> bool {
    let m = SharedMutex(sm);
    m.lock();
    let ok = m.state() == 0;
    if ok {
        m.set_state(SM_WRITE_ENTERED);
    }
    m.unlock();
    ok
}

pub extern "C" fn libcxx_shared_mutex_unlock(sm: *mut u8) {
    let m = SharedMutex(sm);
    m.lock();
    m.set_state(0);
    m.unlock();
    darwin_pthread_cond_broadcast(unsafe { sm.add(SM_GATE1) });
}

pub extern "C" fn libcxx_shared_mutex_lock_shared(sm: *mut u8) {
    let m = SharedMutex(sm);
    m.lock();
    while m.state() & SM_WRITE_ENTERED != 0 || m.state() & SM_N_READERS == SM_N_READERS {
        m.wait(SM_GATE1);
    }
    let readers = (m.state() & SM_N_READERS) + 1;
    m.set_state((m.state() & !SM_N_READERS) | readers);
    m.unlock();
}

pub extern "C" fn libcxx_shared_mutex_try_lock_shared(sm: *mut u8) -> bool {
    let m = SharedMutex(sm);
    m.lock();
    let readers = m.state() & SM_N_READERS;
    let ok = m.state() & SM_WRITE_ENTERED == 0 && readers != SM_N_READERS;
    if ok {
        m.set_state((m.state() & !SM_N_READERS) | (readers + 1));
    }
    m.unlock();
    ok
}

pub extern "C" fn libcxx_shared_mutex_unlock_shared(sm: *mut u8) {
    let m = SharedMutex(sm);
    m.lock();
    let readers = (m.state() & SM_N_READERS) - 1;
    m.set_state((m.state() & !SM_N_READERS) | readers);
    let wake = if m.state() & SM_WRITE_ENTERED != 0 {
        (readers == 0).then_some(SM_GATE2)
    } else {
        (readers == SM_N_READERS - 1).then_some(SM_GATE1)
    };
    m.unlock();
    if let Some(gate) = wake {
        darwin_pthread_cond_signal(unsafe { sm.add(gate) });
    }
}

// `std::__1::timed_mutex`: `{ mutex __m_; condition_variable __cv_; bool __locked_; }` (Darwin
// offsets 0, 64, 112); `try_lock_for/until` are inline in the program and use these members.
const TM_MUT: usize = 0;
const TM_CV: usize = 64;
const TM_LOCKED: usize = 112;

pub extern "C" fn libcxx_timed_mutex_ctor(tm: *mut u8) {
    if tm.is_null() {
        return;
    }
    darwin_pthread_mutex_init(unsafe { tm.add(TM_MUT) }, std::ptr::null());
    darwin_pthread_cond_init(unsafe { tm.add(TM_CV) }, std::ptr::null());
    unsafe { *tm.add(TM_LOCKED) = 0 };
}

pub extern "C" fn libcxx_timed_mutex_dtor(tm: *mut u8) {
    if tm.is_null() {
        return;
    }
    darwin_pthread_cond_destroy(unsafe { tm.add(TM_CV) });
    darwin_pthread_mutex_destroy(unsafe { tm.add(TM_MUT) });
}

pub extern "C" fn libcxx_timed_mutex_lock(tm: *mut u8) {
    let (m, cv, locked) = unsafe { (tm.add(TM_MUT), tm.add(TM_CV), tm.add(TM_LOCKED)) };
    darwin_pthread_mutex_lock(m);
    while unsafe { *locked } != 0 {
        darwin_pthread_cond_wait(cv, m);
    }
    unsafe { *locked = 1 };
    darwin_pthread_mutex_unlock(m);
}

pub extern "C" fn libcxx_timed_mutex_try_lock(tm: *mut u8) -> bool {
    let (m, locked) = unsafe { (tm.add(TM_MUT), tm.add(TM_LOCKED)) };
    if darwin_pthread_mutex_trylock(m) != 0 {
        return false;
    }
    let ok = unsafe { *locked } == 0;
    if ok {
        unsafe { *locked = 1 };
    }
    darwin_pthread_mutex_unlock(m);
    ok
}

pub extern "C" fn libcxx_timed_mutex_unlock(tm: *mut u8) {
    let (m, cv, locked) = unsafe { (tm.add(TM_MUT), tm.add(TM_CV), tm.add(TM_LOCKED)) };
    darwin_pthread_mutex_lock(m);
    unsafe { *locked = 0 };
    darwin_pthread_mutex_unlock(m);
    darwin_pthread_cond_signal(cv);
}

pub extern "C" fn libcxx_call_once(flag: *mut AtomicU64, arg: *mut c_void, func: extern "C" fn(*mut c_void)) {
    if flag.is_null() { return; }
    let cell = unsafe { &*flag };
    loop {
        let v = cell.load(Ordering::Acquire);
        if v == u64::MAX { return; }
        if v == 0 {
            if cell.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                func(arg);
                cell.store(u64::MAX, Ordering::Release);
                return;
            }
        } else {
            std::hint::spin_loop();
        }
    }
}

/// Exact macOS Darwin `std::__1::fpos<__mbstate_t>` (136 bytes: 128-byte `__mbstate_t` + `i64` offset).
/// Linux glibc `mbstate_t` is only 8 bytes (16-byte `fpos`), so `tellg`/`seekg`/`tellp`/`seekp` MUST
/// bridge the Darwin 136-byte `sret` ABI directly onto the guest `basic_streambuf`'s virtual table!
#[repr(C)]
#[derive(Clone, Copy)]
pub struct DarwinFpos {
    pub state: [u8; 128],
    pub off: i64,
}

impl DarwinFpos {
    const fn invalid() -> Self {
        Self { state: [0; 128], off: -1 }
    }
}

#[inline]
unsafe fn stream_rdbuf(stream: *mut u8) -> *mut u8 {
    if stream.is_null() {
        return std::ptr::null_mut();
    }
    unsafe {
        let vtable = *(stream as *const *const isize);
        let vbase_off = *vtable.offset(-3);
        let ios_base = stream.offset(vbase_off);
        *(ios_base.add(0x28) as *const *mut u8)
    }
}

#[inline]
unsafe fn stream_clear_eof(stream: *mut u8) {
    if stream.is_null() {
        return;
    }
    unsafe {
        let vtable = *(stream as *const *const isize);
        let vbase_off = *vtable.offset(-3);
        let ios_base = stream.offset(vbase_off);
        let rdstate = ios_base.add(0x20) as *mut u32;
        *rdstate &= !0x02; // clear ios_base::eofbit (C++11 §27.7.2.3)
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct LinuxFpos {
    state: u64,
    off: i64,
}

#[repr(C)]
struct DlInfoMin {
    fname: *const std::ffi::c_char,
    fbase: *mut c_void,
    sname: *const std::ffi::c_char,
    saddr: *mut c_void,
}

fn is_host_libcxx_fn(addr: usize) -> bool {
    extern "C" { fn dladdr(addr: *const c_void, info: *mut DlInfoMin) -> c_int; }
    let mut info = DlInfoMin {
        fname: std::ptr::null(),
        fbase: std::ptr::null_mut(),
        sname: std::ptr::null(),
        saddr: std::ptr::null_mut(),
    };
    if unsafe { dladdr(addr as *const c_void, &mut info) } != 0 && !info.fname.is_null() {
        let name = unsafe { std::ffi::CStr::from_ptr(info.fname).to_string_lossy() };
        return name.contains("libc++");
    }
    false
}

#[inline]
unsafe fn sb_seekoff(sb: *mut u8, off: i64, dir: u32, which: u32) -> DarwinFpos {
    if sb.is_null() {
        return DarwinFpos::invalid();
    }
    unsafe {
        let vt = *(sb as *const *const usize);
        let target = *vt.add(4); // +0x20
        if is_host_libcxx_fn(target) {
            let f: extern "C" fn(*mut u8, i64, u32, u32) -> LinuxFpos = std::mem::transmute(target);
            let lp = f(sb, off, dir, which);
            let mut dp = DarwinFpos { state: [0; 128], off: lp.off };
            dp.state[0..8].copy_from_slice(&lp.state.to_le_bytes());
            dp
        } else {
            let f: extern "C" fn(*mut u8, i64, u32, u32) -> DarwinFpos = std::mem::transmute(target);
            f(sb, off, dir, which)
        }
    }
}

#[inline]
unsafe fn sb_seekpos(sb: *mut u8, pos: DarwinFpos, which: u32) -> DarwinFpos {
    if sb.is_null() {
        return DarwinFpos::invalid();
    }
    unsafe {
        let vt = *(sb as *const *const usize);
        let target = *vt.add(5); // +0x28
        if is_host_libcxx_fn(target) {
            let lp_in = LinuxFpos {
                state: u64::from_le_bytes(pos.state[0..8].try_into().unwrap_or([0; 8])),
                off: pos.off,
            };
            let f: extern "C" fn(*mut u8, LinuxFpos, u32) -> LinuxFpos = std::mem::transmute(target);
            let lp = f(sb, lp_in, which);
            let mut dp = DarwinFpos { state: [0; 128], off: lp.off };
            dp.state[0..8].copy_from_slice(&lp.state.to_le_bytes());
            dp
        } else {
            let f: extern "C" fn(*mut u8, DarwinFpos, u32) -> DarwinFpos = std::mem::transmute(target);
            f(sb, pos, which)
        }
    }
}

static HOST_FILEBUF_SEEKOFF: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
static HOST_FILEBUF_SEEKPOS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
static DARWIN_FILEBUF_VTABLE: std::sync::OnceLock<[usize; 20]> = std::sync::OnceLock::new();

pub extern "C" fn libcxx_filebuf_seekoff_darwin(this: *mut u8, off: i64, dir: u32, which: u32) -> DarwinFpos {
    let target = *HOST_FILEBUF_SEEKOFF.get().unwrap_or(&0);
    if target == 0 || this.is_null() { return DarwinFpos::invalid(); }
    let f: extern "C" fn(*mut u8, i64, u32, u32) -> LinuxFpos = unsafe { std::mem::transmute(target) };
    let lp = f(this, off, dir, which);
    let mut dp = DarwinFpos { state: [0; 128], off: lp.off };
    dp.state[0..8].copy_from_slice(&lp.state.to_le_bytes());
    dp
}

pub extern "C" fn libcxx_filebuf_seekpos_darwin(this: *mut u8, pos: DarwinFpos, which: u32) -> DarwinFpos {
    let target = *HOST_FILEBUF_SEEKPOS.get().unwrap_or(&0);
    if target == 0 || this.is_null() { return DarwinFpos::invalid(); }
    let lp_in = LinuxFpos {
        state: u64::from_le_bytes(pos.state[0..8].try_into().unwrap_or([0; 8])),
        off: pos.off,
    };
    let f: extern "C" fn(*mut u8, LinuxFpos, u32) -> LinuxFpos = unsafe { std::mem::transmute(target) };
    let lp = f(this, lp_in, which);
    let mut dp = DarwinFpos { state: [0; 128], off: lp.off };
    dp.state[0..8].copy_from_slice(&lp.state.to_le_bytes());
    dp
}

/// Bridge `std::__1::basic_filebuf<char>::basic_filebuf()` so its vtable slots 4 (`seekoff`)
/// and 5 (`seekpos`) speak Darwin's 136-byte `fpos<__mbstate_t>` ABI while delegating to host `libc++.so.1`.
pub extern "C" fn libcxx_filebuf_ctor(this: *mut u8) {
    extern "C" {
        fn dlopen(name: *const std::ffi::c_char, flags: c_int) -> *mut c_void;
        fn dlsym(h: *mut c_void, sym: *const std::ffi::c_char) -> *mut c_void;
    }
    static HOST_CTOR: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let ctor = *HOST_CTOR.get_or_init(|| unsafe {
        let h = dlopen(b"libc++.so.1\0".as_ptr() as *const std::ffi::c_char, 0x101);
        if h.is_null() { 0 } else { dlsym(h, b"_ZNSt3__113basic_filebufIcNS_11char_traitsIcEEEC1Ev\0".as_ptr() as *const std::ffi::c_char) as usize }
    });
    if ctor == 0 || this.is_null() { return; }
    let f: extern "C" fn(*mut u8) = unsafe { std::mem::transmute(ctor) };
    f(this);
    unsafe {
        let host_vt = *(this as *const *const usize);
        if !host_vt.is_null() {
            let _ = HOST_FILEBUF_SEEKOFF.set(*host_vt.add(4));
            let _ = HOST_FILEBUF_SEEKPOS.set(*host_vt.add(5));
            let vt = DARWIN_FILEBUF_VTABLE.get_or_init(|| {
                let mut arr = [0usize; 20];
                // Copy [host_vt - 2 .. host_vt + 18] (offset-to-top, rtti, plus 18 virtual slots)
                for i in 0..20 {
                    arr[i] = *host_vt.offset((i as isize) - 2);
                }
                arr[2 + 4] = libcxx_filebuf_seekoff_darwin as *const () as usize;
                arr[2 + 5] = libcxx_filebuf_seekpos_darwin as *const () as usize;
                arr
            });
            *(this as *mut *const usize) = vt.as_ptr().add(2);
        }
    }
}

pub extern "C" fn libcxx_istream_tellg(this: *mut u8) -> DarwinFpos {
    unsafe { sb_seekoff(stream_rdbuf(this), 0, 1, 8) } // ios_base::cur=1, ios_base::in=8
}

pub extern "C" fn libcxx_istream_seekg_pos(this: *mut u8, pos: DarwinFpos) -> *mut u8 {
    unsafe {
        stream_clear_eof(this);
        let _ = sb_seekpos(stream_rdbuf(this), pos, 8);
    }
    this
}

pub extern "C" fn libcxx_istream_seekg_off(this: *mut u8, off: i64, dir: u32) -> *mut u8 {
    unsafe {
        stream_clear_eof(this);
        let _ = sb_seekoff(stream_rdbuf(this), off, dir, 8);
    }
    this
}

pub extern "C" fn libcxx_ostream_tellp(this: *mut u8) -> DarwinFpos {
    unsafe { sb_seekoff(stream_rdbuf(this), 0, 1, 16) } // ios_base::cur=1, ios_base::out=16
}

pub extern "C" fn libcxx_ostream_seekp_pos(this: *mut u8, pos: DarwinFpos) -> *mut u8 {
    unsafe { let _ = sb_seekpos(stream_rdbuf(this), pos, 16); }
    this
}

pub extern "C" fn libcxx_ostream_seekp_off(this: *mut u8, off: i64, dir: u32) -> *mut u8 {
    unsafe { let _ = sb_seekoff(stream_rdbuf(this), off, dir, 16); }
    this
}

// --- Apple libc++ `std::__1::__assoc_sub_state` Darwin layout bridge ---
// Darwin embeds 64B `pthread_mutex_t` at +0x18 and 48B `pthread_cond_t` at +0x58,
// putting `unsigned __state_` at +0x88 (vs Linux libc++'s +0x40 / +0x70).
const ASSOC_EXC_OFF: usize = 0x10;
const ASSOC_MUT_OFF: usize = 0x18;
const ASSOC_CV_OFF: usize = 0x58;
const ASSOC_STATE_OFF: usize = 0x88;
const ASSOC_CONSTRUCTED: u32 = 1;
const ASSOC_FUTURE_ATTACHED: u32 = 2;
const ASSOC_READY: u32 = 4;
const ASSOC_DEFERRED: u32 = 8;

#[inline]
unsafe fn assoc_state_ptr(s: *mut u8) -> *mut u32 {
    unsafe { s.add(ASSOC_STATE_OFF) as *mut u32 }
}

pub extern "C" fn libcxx_assoc_set_value(this: *mut u8) {
    if this.is_null() { return; }
    unsafe {
        let mut_p = this.add(ASSOC_MUT_OFF);
        darwin_pthread_mutex_lock(mut_p);
        *assoc_state_ptr(this) |= ASSOC_CONSTRUCTED | ASSOC_READY;
        darwin_pthread_cond_broadcast(this.add(ASSOC_CV_OFF));
        darwin_pthread_mutex_unlock(mut_p);
    }
}

pub extern "C" fn libcxx_assoc_set_exception(this: *mut u8, exc: *mut c_void) {
    if this.is_null() { return; }
    unsafe {
        let mut_p = this.add(ASSOC_MUT_OFF);
        darwin_pthread_mutex_lock(mut_p);
        *(this.add(ASSOC_EXC_OFF) as *mut *mut c_void) = exc;
        *assoc_state_ptr(this) |= ASSOC_READY;
        darwin_pthread_cond_broadcast(this.add(ASSOC_CV_OFF));
        darwin_pthread_mutex_unlock(mut_p);
    }
}

pub extern "C" fn libcxx_assoc_make_ready(this: *mut u8) {
    if this.is_null() { return; }
    unsafe {
        let mut_p = this.add(ASSOC_MUT_OFF);
        darwin_pthread_mutex_lock(mut_p);
        *assoc_state_ptr(this) |= ASSOC_READY;
        darwin_pthread_cond_broadcast(this.add(ASSOC_CV_OFF));
        darwin_pthread_mutex_unlock(mut_p);
    }
}

pub extern "C" fn libcxx_assoc_sub_wait(this: *mut u8, lk: *mut u8) {
    if this.is_null() { return; }
    unsafe {
        let st = assoc_state_ptr(this);
        if (*st & ASSOC_READY) == 0 {
            if (*st & ASSOC_DEFERRED) != 0 {
                *st &= !(ASSOC_READY | ASSOC_DEFERRED);
                if !lk.is_null() {
                    let m = *(lk as *const *mut u8);
                    darwin_pthread_mutex_unlock(m);
                    *lk.add(8) = 0; // unique_lock::__owns_ = false
                }
                let vt = *(this as *const *const usize);
                let exec_fn: extern "C" fn(*mut u8) = std::mem::transmute(*vt.add(3));
                exec_fn(this);
            } else {
                let m = if !lk.is_null() { *(lk as *const *mut u8) } else { this.add(ASSOC_MUT_OFF) };
                while (*st & ASSOC_READY) == 0 {
                    darwin_pthread_cond_wait(this.add(ASSOC_CV_OFF), m);
                }
            }
        }
    }
}

pub extern "C" fn libcxx_assoc_wait(this: *mut u8) {
    if this.is_null() { return; }
    unsafe {
        let mut_p = this.add(ASSOC_MUT_OFF);
        darwin_pthread_mutex_lock(mut_p);
        #[repr(C)]
        struct FakeUniqueLock { m: *mut u8, owns: u8 }
        let mut lk = FakeUniqueLock { m: mut_p, owns: 1 };
        libcxx_assoc_sub_wait(this, (&mut lk as *mut FakeUniqueLock) as *mut u8);
        if lk.owns != 0 {
            darwin_pthread_mutex_unlock(mut_p);
        }
    }
}

pub extern "C" fn libcxx_assoc_copy(this: *mut u8) {
    libcxx_assoc_wait(this);
}

pub extern "C" fn libcxx_assoc_execute(_this: *mut u8) {}

pub extern "C" fn libcxx_future_void_ctor(this: *mut *mut u8, state: *mut u8) {
    if this.is_null() { return; }
    unsafe {
        *this = state;
        if !state.is_null() {
            let mut_p = state.add(ASSOC_MUT_OFF);
            darwin_pthread_mutex_lock(mut_p);
            *assoc_state_ptr(state) |= ASSOC_FUTURE_ATTACHED;
            let owners = &*(state.add(8) as *const AtomicIsize);
            owners.fetch_add(1, Ordering::Relaxed);
            darwin_pthread_mutex_unlock(mut_p);
        }
    }
}

#[repr(C)]
struct DarwinAssocSubState {
    vptr: *const usize,
    shared_owners: AtomicIsize,
    exception: *mut c_void,
    mut_bytes: [u8; 64],
    cv_bytes: [u8; 48],
    state: u32,
    _pad: u32,
}

const _: () = assert!(std::mem::offset_of!(DarwinAssocSubState, state) == ASSOC_STATE_OFF);

extern "C" fn assoc_vtable_noop(_this: *mut u8) {}
extern "C" fn assoc_vtable_on_zero_shared(this: *mut u8) {
    if !this.is_null() {
        unsafe { drop(Box::from_raw(this as *mut DarwinAssocSubState)); }
    }
}

#[repr(C)]
struct AssocVtable([*const (); 6]);
unsafe impl Sync for AssocVtable {}

static DARWIN_ASSOC_VTABLE: AssocVtable = AssocVtable([
    std::ptr::null(),
    std::ptr::null(),
    assoc_vtable_noop as *const (),           // slot 0: complete dtor
    assoc_vtable_noop as *const (),           // slot 1: deleting dtor
    assoc_vtable_on_zero_shared as *const (), // slot 2 (+0x10): __on_zero_shared
    libcxx_assoc_execute as *const (),        // slot 3 (+0x18): __execute
]);

fn alloc_darwin_assoc_sub_state() -> *mut u8 {
    let mut b = Box::new(DarwinAssocSubState {
        vptr: unsafe { DARWIN_ASSOC_VTABLE.0.as_ptr().add(2) as *const usize },
        shared_owners: AtomicIsize::new(0),
        exception: std::ptr::null_mut(),
        mut_bytes: [0u8; 64],
        cv_bytes: [0u8; 48],
        state: 0,
        _pad: 0,
    });
    darwin_pthread_mutex_init(b.mut_bytes.as_mut_ptr(), std::ptr::null());
    darwin_pthread_cond_init(b.cv_bytes.as_mut_ptr(), std::ptr::null());
    Box::into_raw(b) as *mut u8
}

#[inline]
unsafe fn assoc_release(state: *mut u8) {
    if state.is_null() { return; }
    unsafe {
        let owners = &*(state.add(8) as *const AtomicIsize);
        if owners.fetch_sub(1, Ordering::AcqRel) == 0 {
            let vt = *(state as *const *const usize);
            let on_zero: extern "C" fn(*mut u8) = std::mem::transmute(*vt.add(2));
            on_zero(state);
        }
    }
}

pub extern "C" fn libcxx_promise_void_ctor(this: *mut *mut u8) {
    if !this.is_null() {
        unsafe { *this = alloc_darwin_assoc_sub_state(); }
    }
}

pub extern "C" fn libcxx_promise_void_dtor(this: *mut *mut u8) {
    if this.is_null() { return; }
    unsafe {
        let st = *this;
        if !st.is_null() {
            if (*assoc_state_ptr(st) & ASSOC_CONSTRUCTED) == 0 {
                libcxx_assoc_make_ready(st);
            }
            assoc_release(st);
            *this = std::ptr::null_mut();
        }
    }
}

/// `std::future<void> std::promise<void>::get_future()`:
/// `std::future<void>` has a non-trivial destructor, so x86_64 SysV ABI passes hidden `sret` in `rdi`
/// and `this` (`promise<void>*`) in `rsi`, returning `sret` in `rax`.
pub extern "C" fn libcxx_promise_void_get_future(sret: *mut *mut u8, this: *mut *mut u8) -> *mut *mut u8 {
    if sret.is_null() { return std::ptr::null_mut(); }
    if this.is_null() {
        unsafe { *sret = std::ptr::null_mut(); }
        return sret;
    }
    unsafe {
        let st = *this;
        if !st.is_null() {
            let mut_p = st.add(ASSOC_MUT_OFF);
            darwin_pthread_mutex_lock(mut_p);
            *assoc_state_ptr(st) |= ASSOC_FUTURE_ATTACHED;
            let owners = &*(st.add(8) as *const AtomicIsize);
            owners.fetch_add(1, Ordering::Relaxed);
            darwin_pthread_mutex_unlock(mut_p);
        }
        *sret = st;
        sret
    }
}

pub extern "C" fn libcxx_promise_void_set_value(this: *mut *mut u8) {
    if !this.is_null() {
        unsafe { libcxx_assoc_set_value(*this); }
    }
}

pub extern "C" fn libcxx_promise_void_set_exception(this: *mut *mut u8, exc: *mut c_void) {
    if !this.is_null() {
        unsafe { libcxx_assoc_set_exception(*this, exc); }
    }
}

pub extern "C" fn libcxx_future_void_get(this: *mut *mut u8) {
    if this.is_null() { return; }
    unsafe {
        let st = *this;
        *this = std::ptr::null_mut();
        if !st.is_null() {
            libcxx_assoc_wait(st);
            assoc_release(st);
        }
    }
}

pub extern "C" fn libcxx_future_void_dtor(this: *mut *mut u8) {
    if this.is_null() { return; }
    unsafe {
        let st = *this;
        if !st.is_null() {
            assoc_release(st);
            *this = std::ptr::null_mut();
        }
    }
}

pub extern "C" fn libcxx_shared_future_void_assign(this: *mut *mut u8, rhs: *const *mut u8) -> *mut *mut u8 {
    if !this.is_null() && !rhs.is_null() {
        unsafe {
            let n = *rhs;
            if !n.is_null() {
                let owners = &*(n.add(8) as *const AtomicIsize);
                owners.fetch_add(1, Ordering::Relaxed);
            }
            let old = *this;
            *this = n;
            if !old.is_null() {
                assoc_release(old);
            }
        }
    }
    this
}

pub fn register_pthread_sync_symbols(syms: &mut HashMap<&'static str, usize>) {
    syms.insert("_pthread_mutexattr_init", darwin_pthread_mutexattr_init as *const () as usize);
    syms.insert("_pthread_mutexattr_destroy", darwin_pthread_mutexattr_destroy as *const () as usize);
    syms.insert("_pthread_mutexattr_settype", darwin_pthread_mutexattr_settype as *const () as usize);
    syms.insert("_pthread_mutexattr_gettype", darwin_pthread_mutexattr_gettype as *const () as usize);
    syms.insert("_pthread_mutexattr_setpolicy_np", darwin_pthread_mutexattr_setpolicy_np as *const () as usize);
    syms.insert("_pthread_attr_setdetachstate", darwin_pthread_attr_setdetachstate as *const () as usize);
    syms.insert("_pthread_attr_getdetachstate", darwin_pthread_attr_getdetachstate as *const () as usize);
    syms.insert("_pthread_mutex_init", darwin_pthread_mutex_init as *const () as usize);
    syms.insert("_pthread_mutex_lock", darwin_pthread_mutex_lock as *const () as usize);
    syms.insert("_pthread_mutex_trylock", darwin_pthread_mutex_trylock as *const () as usize);
    syms.insert("_pthread_mutex_unlock", darwin_pthread_mutex_unlock as *const () as usize);
    syms.insert("_pthread_mutex_destroy", darwin_pthread_mutex_destroy as *const () as usize);
    syms.insert("_pthread_cond_init", darwin_pthread_cond_init as *const () as usize);
    syms.insert("_pthread_cond_destroy", darwin_pthread_cond_destroy as *const () as usize);
    syms.insert("_pthread_cond_signal", darwin_pthread_cond_signal as *const () as usize);
    syms.insert("_pthread_cond_broadcast", darwin_pthread_cond_broadcast as *const () as usize);
    syms.insert("_pthread_cond_wait", darwin_pthread_cond_wait as *const () as usize);
    syms.insert("_pthread_cond_timedwait", darwin_pthread_cond_timedwait as *const () as usize);
    syms.insert("_pthread_cond_timedwait_relative_np", darwin_pthread_cond_timedwait_relative_np as *const () as usize);
    syms.insert("_pthread_override_qos_class_start_np", darwin_pthread_override_qos_class_start_np as *const () as usize);
    syms.insert("_pthread_override_qos_class_end_np", darwin_pthread_override_qos_class_end_np as *const () as usize);
    syms.insert("_pthread_rwlock_init", darwin_pthread_rwlock_init as *const () as usize);
    syms.insert("_pthread_rwlock_destroy", darwin_pthread_rwlock_destroy as *const () as usize);
    syms.insert("_pthread_rwlock_rdlock", darwin_pthread_rwlock_rdlock as *const () as usize);
    syms.insert("_pthread_rwlock_tryrdlock", darwin_pthread_rwlock_tryrdlock as *const () as usize);
    syms.insert("_pthread_rwlock_wrlock", darwin_pthread_rwlock_wrlock as *const () as usize);
    syms.insert("_pthread_rwlock_trywrlock", darwin_pthread_rwlock_trywrlock as *const () as usize);
    syms.insert("_pthread_rwlock_unlock", darwin_pthread_rwlock_unlock as *const () as usize);
    // Apple libc++ std::__1 synchronization overrides (preventing Darwin->glibc struct mismatch!)
    syms.insert("__ZNSt3__15mutex4lockEv", libcxx_mutex_lock as *const () as usize);
    syms.insert("__ZNSt3__15mutex8try_lockEv", libcxx_mutex_try_lock as *const () as usize);
    syms.insert("__ZNSt3__15mutex6unlockEv", libcxx_mutex_unlock as *const () as usize);
    syms.insert("__ZNSt3__15mutexD1Ev", libcxx_mutex_destroy as *const () as usize);
    syms.insert("__ZNSt3__15mutexD2Ev", libcxx_mutex_destroy as *const () as usize);
    syms.insert("__ZNSt3__115recursive_mutexC1Ev", libcxx_rec_mutex_ctor as *const () as usize);
    syms.insert("__ZNSt3__115recursive_mutexC2Ev", libcxx_rec_mutex_ctor as *const () as usize);
    syms.insert("__ZNSt3__115recursive_mutex4lockEv", libcxx_mutex_lock as *const () as usize);
    syms.insert("__ZNSt3__115recursive_mutex8try_lockEv", libcxx_mutex_try_lock as *const () as usize);
    syms.insert("__ZNSt3__115recursive_mutex6unlockEv", libcxx_mutex_unlock as *const () as usize);
    syms.insert("__ZNSt3__115recursive_mutexD1Ev", libcxx_mutex_destroy as *const () as usize);
    syms.insert("__ZNSt3__115recursive_mutexD2Ev", libcxx_mutex_destroy as *const () as usize);
    syms.insert("__ZNSt3__118condition_variable4waitERNS_11unique_lockINS_5mutexEEE", libcxx_cv_wait as *const () as usize);
    syms.insert("__ZNSt3__118condition_variable15__do_timed_waitERNS_11unique_lockINS_5mutexEEENS_6chrono10time_pointINS5_12system_clockENS5_8durationIxNS_5ratioILl1ELl1000000000EEEEEEE", libcxx_cv_timed_wait as *const () as usize);
    syms.insert("__ZNSt3__118condition_variable10notify_oneEv", libcxx_cv_notify_one as *const () as usize);
    syms.insert("__ZNSt3__118condition_variable10notify_allEv", libcxx_cv_notify_all as *const () as usize);
    syms.insert("__ZNSt3__118condition_variableD1Ev", libcxx_cv_destroy as *const () as usize);
    syms.insert("__ZNSt3__118condition_variableD2Ev", libcxx_cv_destroy as *const () as usize);
    syms.insert("__ZNSt3__119__shared_mutex_baseC1Ev", libcxx_shared_mutex_ctor as *const () as usize);
    syms.insert("__ZNSt3__119__shared_mutex_baseC2Ev", libcxx_shared_mutex_ctor as *const () as usize);
    // `shared_timed_mutex` holds a `__shared_mutex_base` as its only member.
    syms.insert("__ZNSt3__118shared_timed_mutexC1Ev", libcxx_shared_mutex_ctor as *const () as usize);
    syms.insert("__ZNSt3__118shared_timed_mutexC2Ev", libcxx_shared_mutex_ctor as *const () as usize);
    syms.insert("__ZNSt3__118shared_timed_mutex4lockEv", libcxx_shared_mutex_lock as *const () as usize);
    syms.insert("__ZNSt3__118shared_timed_mutex8try_lockEv", libcxx_shared_mutex_try_lock as *const () as usize);
    syms.insert("__ZNSt3__118shared_timed_mutex6unlockEv", libcxx_shared_mutex_unlock as *const () as usize);
    syms.insert("__ZNSt3__118shared_timed_mutex11lock_sharedEv", libcxx_shared_mutex_lock_shared as *const () as usize);
    syms.insert("__ZNSt3__118shared_timed_mutex15try_lock_sharedEv", libcxx_shared_mutex_try_lock_shared as *const () as usize);
    syms.insert("__ZNSt3__118shared_timed_mutex13unlock_sharedEv", libcxx_shared_mutex_unlock_shared as *const () as usize);
    syms.insert("__ZNSt3__111timed_mutexC1Ev", libcxx_timed_mutex_ctor as *const () as usize);
    syms.insert("__ZNSt3__111timed_mutexC2Ev", libcxx_timed_mutex_ctor as *const () as usize);
    syms.insert("__ZNSt3__111timed_mutexD1Ev", libcxx_timed_mutex_dtor as *const () as usize);
    syms.insert("__ZNSt3__111timed_mutexD2Ev", libcxx_timed_mutex_dtor as *const () as usize);
    syms.insert("__ZNSt3__111timed_mutex4lockEv", libcxx_timed_mutex_lock as *const () as usize);
    syms.insert("__ZNSt3__111timed_mutex8try_lockEv", libcxx_timed_mutex_try_lock as *const () as usize);
    syms.insert("__ZNSt3__111timed_mutex6unlockEv", libcxx_timed_mutex_unlock as *const () as usize);
    syms.insert("__ZNSt3__119__shared_mutex_base4lockEv", libcxx_shared_mutex_lock as *const () as usize);
    syms.insert("__ZNSt3__119__shared_mutex_base8try_lockEv", libcxx_shared_mutex_try_lock as *const () as usize);
    syms.insert("__ZNSt3__119__shared_mutex_base6unlockEv", libcxx_shared_mutex_unlock as *const () as usize);
    syms.insert("__ZNSt3__119__shared_mutex_base11lock_sharedEv", libcxx_shared_mutex_lock_shared as *const () as usize);
    syms.insert("__ZNSt3__119__shared_mutex_base15try_lock_sharedEv", libcxx_shared_mutex_try_lock_shared as *const () as usize);
    syms.insert("__ZNSt3__119__shared_mutex_base13unlock_sharedEv", libcxx_shared_mutex_unlock_shared as *const () as usize);
    syms.insert("__ZNSt3__16__call_onceERVmPvPFvS2_E", libcxx_call_once as *const () as usize);
    // Apple libc++ 136-byte fpos<__mbstate_t> stream seek/tell ABI overrides
    syms.insert("__ZNSt3__113basic_istreamIcNS_11char_traitsIcEEE5tellgEv", libcxx_istream_tellg as *const () as usize);
    syms.insert("__ZNSt3__113basic_istreamIcNS_11char_traitsIcEEE5seekgENS_4fposI11__mbstate_tEE", libcxx_istream_seekg_pos as *const () as usize);
    syms.insert("__ZNSt3__113basic_istreamIcNS_11char_traitsIcEEE5seekgExNS_8ios_base7seekdirE", libcxx_istream_seekg_off as *const () as usize);
    syms.insert("__ZNSt3__113basic_ostreamIcNS_11char_traitsIcEEE5tellpEv", libcxx_ostream_tellp as *const () as usize);
    syms.insert("__ZNSt3__113basic_ostreamIcNS_11char_traitsIcEEE5seekpENS_4fposI11__mbstate_tEE", libcxx_ostream_seekp_pos as *const () as usize);
    syms.insert("__ZNSt3__113basic_ostreamIcNS_11char_traitsIcEEE5seekpExNS_8ios_base7seekdirE", libcxx_ostream_seekp_off as *const () as usize);
    syms.insert("__ZNSt3__113basic_filebufIcNS_11char_traitsIcEEEC1Ev", libcxx_filebuf_ctor as *const () as usize);
    syms.insert("__ZNSt3__113basic_filebufIcNS_11char_traitsIcEEEC2Ev", libcxx_filebuf_ctor as *const () as usize);
    syms.insert("__ZNSt3__113basic_filebufIcNS_11char_traitsIcEEE7seekoffExNS_8ios_base7seekdirEj", libcxx_filebuf_seekoff_darwin as *const () as usize);
    syms.insert("__ZNSt3__113basic_filebufIcNS_11char_traitsIcEEE7seekposENS_4fposI11__mbstate_tEEj", libcxx_filebuf_seekpos_darwin as *const () as usize);
    // Apple libc++ Darwin-layout std::__1::__assoc_sub_state & future<void> overrides
    syms.insert("__ZNSt3__117__assoc_sub_state9set_valueEv", libcxx_assoc_set_value as *const () as usize);
    syms.insert("__ZNSt3__117__assoc_sub_state24set_value_at_thread_exitEv", libcxx_assoc_set_value as *const () as usize);
    syms.insert("__ZNSt3__117__assoc_sub_state13set_exceptionESt13exception_ptr", libcxx_assoc_set_exception as *const () as usize);
    syms.insert("__ZNSt3__117__assoc_sub_state28set_exception_at_thread_exitESt13exception_ptr", libcxx_assoc_set_exception as *const () as usize);
    syms.insert("__ZNSt3__117__assoc_sub_state12__make_readyEv", libcxx_assoc_make_ready as *const () as usize);
    syms.insert("__ZNSt3__117__assoc_sub_state10__sub_waitERNS_11unique_lockINS_5mutexEEE", libcxx_assoc_sub_wait as *const () as usize);
    syms.insert("__ZNSt3__117__assoc_sub_state4waitEv", libcxx_assoc_wait as *const () as usize);
    syms.insert("__ZNSt3__117__assoc_sub_state4copyEv", libcxx_assoc_copy as *const () as usize);
    syms.insert("__ZNSt3__117__assoc_sub_state9__executeEv", libcxx_assoc_execute as *const () as usize);
    syms.insert("__ZNSt3__16futureIvEC1EPNS_17__assoc_sub_stateE", libcxx_future_void_ctor as *const () as usize);
    syms.insert("__ZNSt3__16futureIvEC2EPNS_17__assoc_sub_stateE", libcxx_future_void_ctor as *const () as usize);
    syms.insert("__ZNSt3__16futureIvE3getEv", libcxx_future_void_get as *const () as usize);
    syms.insert("__ZNSt3__16futureIvED1Ev", libcxx_future_void_dtor as *const () as usize);
    syms.insert("__ZNSt3__16futureIvED2Ev", libcxx_future_void_dtor as *const () as usize);
    syms.insert("__ZNSt3__17promiseIvEC1Ev", libcxx_promise_void_ctor as *const () as usize);
    syms.insert("__ZNSt3__17promiseIvEC2Ev", libcxx_promise_void_ctor as *const () as usize);
    syms.insert("__ZNSt3__17promiseIvED1Ev", libcxx_promise_void_dtor as *const () as usize);
    syms.insert("__ZNSt3__17promiseIvED2Ev", libcxx_promise_void_dtor as *const () as usize);
    syms.insert("__ZNSt3__17promiseIvE10get_futureEv", libcxx_promise_void_get_future as *const () as usize);
    syms.insert("__ZNSt3__17promiseIvE9set_valueEv", libcxx_promise_void_set_value as *const () as usize);
    syms.insert("__ZNSt3__17promiseIvE24set_value_at_thread_exitEv", libcxx_promise_void_set_value as *const () as usize);
    syms.insert("__ZNSt3__17promiseIvE13set_exceptionESt13exception_ptr", libcxx_promise_void_set_exception as *const () as usize);
    syms.insert("__ZNSt3__17promiseIvE28set_exception_at_thread_exitESt13exception_ptr", libcxx_promise_void_set_exception as *const () as usize);
    syms.insert("__ZNSt3__113shared_futureIvED1Ev", libcxx_future_void_dtor as *const () as usize);
    syms.insert("__ZNSt3__113shared_futureIvED2Ev", libcxx_future_void_dtor as *const () as usize);
    syms.insert("__ZNSt3__113shared_futureIvEaSERKS1_", libcxx_shared_future_void_assign as *const () as usize);
}

#[cfg(test)]
mod libcxx_layout_tests {
    use super::*;

    #[test]
    fn shared_mutex_stays_inside_its_168_bytes_and_excludes_writers() {
        let mut buf = [0xa5u8; 168 + 32];
        let sm = buf.as_mut_ptr();
        libcxx_shared_mutex_ctor(sm);
        assert!(buf[168..].iter().all(|&b| b == 0xa5), "constructor wrote past __shared_mutex_base");
        libcxx_shared_mutex_lock_shared(sm);
        libcxx_shared_mutex_lock_shared(sm);
        assert!(!libcxx_shared_mutex_try_lock(sm));
        libcxx_shared_mutex_unlock_shared(sm);
        libcxx_shared_mutex_unlock_shared(sm);
        assert!(libcxx_shared_mutex_try_lock(sm));
        assert!(!libcxx_shared_mutex_try_lock_shared(sm));
        libcxx_shared_mutex_unlock(sm);
        assert!(libcxx_shared_mutex_try_lock_shared(sm));
        libcxx_shared_mutex_unlock_shared(sm);
        assert!(buf[168..].iter().all(|&b| b == 0xa5));
    }

    #[test]
    fn timed_mutex_uses_the_darwin_layout() {
        let mut buf = [0xa5u8; 120 + 16];
        let tm = buf.as_mut_ptr();
        libcxx_timed_mutex_ctor(tm);
        assert!(buf[113..].iter().all(|&b| b == 0xa5));
        libcxx_timed_mutex_lock(tm);
        assert_eq!(buf[112], 1);
        assert!(!libcxx_timed_mutex_try_lock(tm));
        libcxx_timed_mutex_unlock(tm);
        assert!(libcxx_timed_mutex_try_lock(tm));
        libcxx_timed_mutex_unlock(tm);
        libcxx_timed_mutex_dtor(tm);
    }
}

#[cfg(test)]
mod kind_tests {
    use super::*;

    #[test]
    fn a_lock_is_of_the_kind_its_first_bytes_say() {
        let new = |sig: u64| {
            let mut m = [0u64; 8];
            m[0] = sig;
            m
        };
        let mut again = new(0x32AA_ABA2);
        let p = again.as_mut_ptr().cast::<u8>();
        assert_eq!([darwin_pthread_mutex_lock(p), darwin_pthread_mutex_lock(p), darwin_pthread_mutex_unlock(p)], [0; 3]);
        let other = p as usize;
        assert_eq!(std::thread::spawn(move || darwin_pthread_mutex_trylock(other as *mut u8)).join().unwrap(), DARWIN_EBUSY, "once more to go");
        assert_eq!(darwin_pthread_mutex_unlock(p), 0);
        let mut strict = new(0x32AA_ABA1);
        let p = strict.as_mut_ptr().cast::<u8>();
        assert_eq!([darwin_pthread_mutex_lock(p), darwin_pthread_mutex_lock(p)], [0, 11]);
        assert_eq!([darwin_pthread_mutex_unlock(p), darwin_pthread_mutex_unlock(p)], [0, 1]);
    }
}
