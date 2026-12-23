//! Darwin synchronization primitives (`os_unfair_lock`, `__ulock_wait`/`wake` on Linux `futex`),
//! `libdispatch` (Grand Central Dispatch) queues, barriers, `dispatch_apply_f`, semaphores,
//! groups, `dispatch_once`, timers/sources, and `os_log`.

use std::collections::VecDeque;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::Duration;

const SYS_FUTEX: i64 = 202;
const FUTEX_WAIT_PRIVATE: i32 = 128;
const FUTEX_WAKE_PRIVATE: i32 = 129;

const DISPATCH_QUEUE_MAGIC: u64 = 0x4743_4451_5545_5545; // "GCDQUEUE"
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
}

#[repr(C)]
struct DispatchMeta {
    magic: u64,
    refcount: AtomicUsize,
    context: AtomicUsize,
    finalizer: AtomicUsize,
}

impl DispatchMeta {
    const fn new(magic: u64) -> Self {
        Self {
            magic,
            refcount: AtomicUsize::new(1),
            context: AtomicUsize::new(0),
            finalizer: AtomicUsize::new(0),
        }
    }

    const fn new_static(magic: u64) -> Self {
        Self {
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
        let f: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(fin) };
        f(ctx);
    }
}

#[inline]
fn is_valid_ptr(p: *const c_void) -> bool {
    let addr = p as usize;
    addr >= 0x1000 && (addr & 7) == 0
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

pub extern "C" fn ulock_wait(_op: u32, addr: *const AtomicU32, value: u64, timeout_us: u32) -> i32 {
    if addr.is_null() { return -1; }
    unsafe { futex_wait(addr, value as u32, timeout_us) as i32 }
}

pub extern "C" fn ulock_wake(op: u32, addr: *const AtomicU32, _wake_val: u64) -> i32 {
    if addr.is_null() { return -1; }
    let wake_all = (op & 0x100) != 0;
    unsafe { futex_wake(addr, if wake_all { i32::MAX } else { 1 }) as i32 }
}

// --- libdispatch (GCD) ---

pub extern "C" fn dispatch_once_f(
    predicate: *mut AtomicI64,
    context: *mut c_void,
    function: extern "C" fn(*mut c_void),
) {
    if predicate.is_null() { return; }
    let p = unsafe { &*predicate };
    if p.load(Ordering::Acquire) == -1 {
        return;
    }
    match p.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => {
            function(context);
            p.store(-1, Ordering::Release);
            unsafe { futex_wake(predicate as *const AtomicU32, i32::MAX); }
        }
        Err(_) => {
            while p.load(Ordering::Acquire) != -1 {
                std::hint::spin_loop();
            }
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

struct SerialFifoState {
    tasks: VecDeque<(usize, usize)>,
    worker_started: bool,
    worker_tid: Option<std::thread::ThreadId>,
    closed: bool,
}

struct SerialFifo {
    state: Mutex<SerialFifoState>,
    cv: Condvar,
    exec_lock: Mutex<()>,
}

impl SerialFifo {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(SerialFifoState {
                tasks: VecDeque::new(),
                worker_started: false,
                worker_tid: None,
                closed: false,
            }),
            cv: Condvar::new(),
            exec_lock: Mutex::new(()),
        })
    }

    fn ensure_worker_locked(self: &Arc<Self>, st: &mut SerialFifoState) {
        if !st.worker_started {
            st.worker_started = true;
            let worker_fifo = Arc::clone(self);
            let _ = crate::gs_tls::spawn_named("gcd-serial", move || {
                {
                    let mut s = worker_fifo.state.lock().unwrap();
                    s.worker_tid = Some(std::thread::current().id());
                }
                loop {
                    let task = {
                        let mut s = worker_fifo.state.lock().unwrap();
                        while s.tasks.is_empty() && !s.closed {
                            s = worker_fifo.cv.wait(s).unwrap();
                        }
                        match s.tasks.pop_front() {
                            Some(t) => t,
                            None => break,
                        }
                    };
                    let _exec = worker_fifo.exec_lock.lock().unwrap();
                    let f: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(task.0) };
                    f(task.1 as *mut c_void);
                }
            });
        }
    }

    fn enqueue(self: &Arc<Self>, fn_addr: usize, ctx_addr: usize) {
        let mut st = self.state.lock().unwrap();
        st.tasks.push_back((fn_addr, ctx_addr));
        self.ensure_worker_locked(&mut st);
        self.cv.notify_one();
    }

    fn run_sync(self: &Arc<Self>, work: extern "C" fn(*mut c_void), ctx: *mut c_void) {
        let cur_tid = std::thread::current().id();
        {
            let mut st = self.state.lock().unwrap();
            if st.worker_tid == Some(cur_tid) {
                drop(st);
                work(ctx);
                return;
            }
            if !st.worker_started && st.tasks.is_empty() {
                drop(st);
                let _exec = self.exec_lock.lock().unwrap();
                work(ctx);
                return;
            }
            struct SyncTask {
                work: extern "C" fn(*mut c_void),
                ctx: usize,
                done: Mutex<bool>,
                cv: Condvar,
            }
            extern "C" fn exec_sync_task(ptr: *mut c_void) {
                let t = unsafe { &*(ptr as *const SyncTask) };
                (t.work)(t.ctx as *mut c_void);
                let mut d = t.done.lock().unwrap();
                *d = true;
                t.cv.notify_one();
            }
            let sync_task = SyncTask {
                work,
                ctx: ctx as usize,
                done: Mutex::new(false),
                cv: Condvar::new(),
            };
            st.tasks.push_back((exec_sync_task as *const () as usize, &sync_task as *const SyncTask as usize));
            self.ensure_worker_locked(&mut st);
            self.cv.notify_one();
            drop(st);
            let mut d = sync_task.done.lock().unwrap();
            while !*d {
                d = sync_task.cv.wait(d).unwrap();
            }
        }
    }

    fn close(&self) {
        if let Ok(mut st) = self.state.lock() {
            st.closed = true;
            self.cv.notify_all();
        }
    }
}

#[repr(C)]
pub struct DispatchQueue {
    meta: DispatchMeta,
    pub serial: bool,
    pub label: String,
    label_cstr: CString,
    target: AtomicUsize,
    lock: RwLock<()>,
    suspend_count: AtomicI64,
    fifo: Option<Arc<SerialFifo>>,
}

impl Drop for DispatchQueue {
    fn drop(&mut self) {
        if let Some(fifo) = &self.fifo {
            fifo.close();
        }
    }
}

static MAIN_QUEUE: std::sync::OnceLock<Box<DispatchQueue>> = std::sync::OnceLock::new();
static GLOBAL_QUEUE: std::sync::OnceLock<Box<DispatchQueue>> = std::sync::OnceLock::new();

pub extern "C" fn dispatch_get_main_queue() -> *mut c_void {
    let q = MAIN_QUEUE.get_or_init(|| {
        Box::new(DispatchQueue {
            meta: DispatchMeta::new_static(DISPATCH_QUEUE_MAGIC),
            serial: true,
            label: "com.apple.main-thread".into(),
            label_cstr: CString::new("com.apple.main-thread").unwrap(),
            target: AtomicUsize::new(0),
            lock: RwLock::new(()),
            suspend_count: AtomicI64::new(0),
            fifo: None,
        })
    });
    q.as_ref() as *const DispatchQueue as *mut c_void
}

pub extern "C" fn dispatch_get_global_queue(_ident: isize, _flags: usize) -> *mut c_void {
    let q = GLOBAL_QUEUE.get_or_init(|| {
        Box::new(DispatchQueue {
            meta: DispatchMeta::new_static(DISPATCH_QUEUE_MAGIC),
            serial: false,
            label: "com.apple.root.default-qos".into(),
            label_cstr: CString::new("com.apple.root.default-qos").unwrap(),
            target: AtomicUsize::new(0),
            lock: RwLock::new(()),
            suspend_count: AtomicI64::new(0),
            fifo: None,
        })
    });
    q.as_ref() as *const DispatchQueue as *mut c_void
}

pub extern "C" fn dispatch_queue_create_with_target(
    label: *const c_char,
    attr: *const c_void,
    target: *mut c_void,
) -> *mut c_void {
    let name = if label.is_null() {
        "com.obuntu.queue".to_owned()
    } else {
        unsafe { CStr::from_ptr(label).to_string_lossy().into_owned() }
    };
    let clean_cstr = CString::new(name.replace('\0', "")).unwrap_or_else(|_| CString::new("").unwrap());
    let concurrent = !attr.is_null();
    let serial = !concurrent;
    Box::into_raw(Box::new(DispatchQueue {
        meta: DispatchMeta::new(DISPATCH_QUEUE_MAGIC),
        serial,
        label: name,
        label_cstr: clean_cstr,
        target: AtomicUsize::new(target as usize),
        lock: RwLock::new(()),
        suspend_count: AtomicI64::new(0),
        fifo: if serial { Some(SerialFifo::new()) } else { None },
    })) as *mut c_void
}

pub extern "C" fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut c_void {
    dispatch_queue_create_with_target(label, attr, std::ptr::null_mut())
}

pub extern "C" fn dispatch_queue_get_label(queue: *const c_void) -> *const c_char {
    if queue.is_null() {
        return if crate::runloop::is_main_thread() {
            b"com.apple.main-thread\0".as_ptr() as *const c_char
        } else {
            b"com.apple.root.default-qos\0".as_ptr() as *const c_char
        };
    }
    if (queue as usize) == (std::ptr::addr_of!(crate::mach_sys::DISPATCH_MAIN_Q) as usize) {
        return b"com.apple.main-thread\0".as_ptr() as *const c_char;
    }
    if is_valid_ptr(queue) {
        let q = unsafe { &*(queue as *const DispatchQueue) };
        if q.meta.magic == DISPATCH_QUEUE_MAGIC {
            return q.label_cstr.as_ptr();
        }
    }
    b"\0".as_ptr() as *const c_char
}

pub(crate) fn is_main_queue(queue: *const c_void) -> bool {
    if queue.is_null() {
        return false;
    }
    let addr = queue as usize;
    if addr == (std::ptr::addr_of!(crate::mach_sys::DISPATCH_MAIN_Q) as usize) {
        return true;
    }
    if let Some(q) = MAIN_QUEUE.get() {
        if addr == (q.as_ref() as *const DispatchQueue as usize) {
            return true;
        }
    }
    false
}

pub extern "C" fn dispatch_sync_f(queue: *mut c_void, context: *mut c_void, work: extern "C" fn(*mut c_void)) {
    if is_main_queue(queue) {
        if crate::runloop::is_main_thread() {
            work(context);
        } else {
            struct SyncMain {
                work: extern "C" fn(*mut c_void),
                ctx: usize,
                done: Mutex<bool>,
                cv: Condvar,
            }
            extern "C" fn run_sync_main(ptr: *mut c_void) {
                let s = unsafe { &*(ptr as *const SyncMain) };
                (s.work)(s.ctx as *mut c_void);
                let mut d = s.done.lock().unwrap();
                *d = true;
                s.cv.notify_one();
            }
            let sync = SyncMain {
                work,
                ctx: context as usize,
                done: Mutex::new(false),
                cv: Condvar::new(),
            };
            crate::runloop::cf_runloop_enqueue_main_fn(
                &sync as *const SyncMain as *mut c_void,
                run_sync_main,
            );
            let mut d = sync.done.lock().unwrap();
            while !*d {
                d = sync.cv.wait(d).unwrap();
            }
        }
        return;
    }
    if is_valid_ptr(queue) {
        let q = unsafe { &*(queue as *const DispatchQueue) };
        if q.meta.magic == DISPATCH_QUEUE_MAGIC {
            if q.serial {
                if let Some(fifo) = &q.fifo {
                    fifo.run_sync(work, context);
                } else {
                    let _g = q.lock.write().unwrap();
                    work(context);
                }
            } else {
                let _g = q.lock.read().unwrap();
                work(context);
            }
            return;
        }
    }
    work(context);
}

/// `OBUNTU_MAC_TRACE_DISPATCH=1`: logs concurrent-queue work items as they start and end.
fn trace_dispatch() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OBUNTU_MAC_TRACE_DISPATCH").is_some())
}

/// Runs `f` on the main queue, later.
pub fn on_main_queue(f: impl FnOnce() + Send + 'static) {
    type Job = Box<dyn FnOnce() + Send>;
    extern "C" fn run(job: *mut c_void) {
        let job = unsafe { Box::from_raw(job as *mut Job) };
        job();
    }
    let job: Job = Box::new(f);
    dispatch_async_f(dispatch_get_main_queue(), Box::into_raw(Box::new(job)) as *mut c_void, run);
}

pub extern "C" fn dispatch_async_f(queue: *mut c_void, context: *mut c_void, work: extern "C" fn(*mut c_void)) {
    if is_main_queue(queue) {
        crate::runloop::cf_runloop_enqueue_main_fn(context, work);
        return;
    }
    if is_valid_ptr(queue) {
        let q = unsafe { &*(queue as *const DispatchQueue) };
        if q.meta.magic == DISPATCH_QUEUE_MAGIC && q.serial {
            if let Some(fifo) = &q.fifo {
                fifo.enqueue(work as *const () as usize, context as usize);
                return;
            }
        }
    }
    dispatch_retain(queue);
    let q_addr = queue as usize;
    let ctx_addr = context as usize;
    let fn_addr = work as *const () as usize;
    let trace = trace_dispatch();
    if trace {
        eprintln!("[dispatch] async q={q_addr:#x} fn={fn_addr:#x} ctx={ctx_addr:#x}");
    }
    let spawned = crate::gs_tls::spawn_named("gcd-worker", move || {
        let f: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(fn_addr) };
        dispatch_sync_f(q_addr as *mut c_void, ctx_addr as *mut c_void, f);
        dispatch_release(q_addr as *mut c_void);
        if trace {
            eprintln!("[dispatch] done  q={q_addr:#x} fn={fn_addr:#x} ctx={ctx_addr:#x}");
        }
    });
    if let Err(e) = spawned {
        eprintln!("[dispatch] could not start a worker thread: {e}");
    }
}

pub extern "C" fn dispatch_barrier_sync_f(
    queue: *mut c_void,
    context: *mut c_void,
    work: extern "C" fn(*mut c_void),
) {
    if is_main_queue(queue) {
        dispatch_sync_f(queue, context, work);
        return;
    }
    if is_valid_ptr(queue) {
        let q = unsafe { &*(queue as *const DispatchQueue) };
        if q.meta.magic == DISPATCH_QUEUE_MAGIC {
            if q.serial {
                if let Some(fifo) = &q.fifo {
                    fifo.run_sync(work, context);
                    return;
                }
            }
            let _g = q.lock.write().unwrap();
            work(context);
            return;
        }
    }
    work(context);
}

pub extern "C" fn dispatch_barrier_async_f(
    queue: *mut c_void,
    context: *mut c_void,
    work: extern "C" fn(*mut c_void),
) {
    if is_main_queue(queue) {
        crate::runloop::cf_runloop_enqueue_main_fn(context, work);
        return;
    }
    if is_valid_ptr(queue) {
        let q = unsafe { &*(queue as *const DispatchQueue) };
        if q.meta.magic == DISPATCH_QUEUE_MAGIC && q.serial {
            if let Some(fifo) = &q.fifo {
                fifo.enqueue(work as *const () as usize, context as usize);
                return;
            }
        }
    }
    dispatch_retain(queue);
    let q_addr = queue as usize;
    let ctx_addr = context as usize;
    let fn_addr = work as *const () as usize;
    let _ = crate::gs_tls::spawn_named("gcd-barrier", move || {
        let f: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(fn_addr) };
        dispatch_barrier_sync_f(q_addr as *mut c_void, ctx_addr as *mut c_void, f);
        dispatch_release(q_addr as *mut c_void);
    });
}

pub extern "C" fn dispatch_apply_f(
    iterations: usize,
    queue: *mut c_void,
    context: *mut c_void,
    work: extern "C" fn(*mut c_void, usize),
) {
    if iterations == 0 {
        return;
    }
    let is_serial = if is_valid_ptr(queue) {
        let q = unsafe { &*(queue as *const DispatchQueue) };
        q.meta.magic == DISPATCH_QUEUE_MAGIC && q.serial
    } else {
        false
    };

    if is_serial || iterations == 1 {
        if is_serial {
            let q = unsafe { &*(queue as *const DispatchQueue) };
            let _g = q.lock.write().unwrap();
            for i in 0..iterations {
                work(context, i);
            }
        } else {
            for i in 0..iterations {
                work(context, i);
            }
        }
        return;
    }

    let n_threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(16)
        .min(iterations);
    let next_idx = AtomicUsize::new(0);
    let ctx_addr = context as usize;
    let fn_addr = work as *const () as usize;

    std::thread::scope(|s| {
        for _ in 0..n_threads {
            let next_ref = &next_idx;
            s.spawn(move || {
                let f: extern "C" fn(*mut c_void, usize) = unsafe { std::mem::transmute(fn_addr) };
                loop {
                    let idx = next_ref.fetch_add(1, Ordering::Relaxed);
                    if idx >= iterations {
                        break;
                    }
                    f(ctx_addr as *mut c_void, idx);
                }
            });
        }
    });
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
    _queue: *mut c_void,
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
    let f: extern "C" fn(*mut c_void, *mut c_void, usize, *const c_void, usize) -> bool =
        unsafe { std::mem::transmute(invoke) };
    f(applier, data, 0, d.bytes.as_ptr() as *const c_void, d.bytes.len())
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
            let dst = unsafe { malloc(desc.size) };
            if !dst.is_null() {
                unsafe { std::ptr::copy_nonoverlapping(block as *const u8, dst as *mut u8, desc.size); }
                let new_flags = (flags & !(BLOCK_REFCOUNT_MASK | BLOCK_DEALLOCATING))
                    | BLOCK_NEEDS_FREE
                    | 2;
                unsafe { (*(dst as *mut AppleBlockLiteral)).flags = new_flags; }
                if (flags & BLOCK_HAS_COPY_DISPOSE) != 0 {
                    if let Some(copy_fn) = desc.copy_helper {
                        copy_fn(dst, block as *const c_void);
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
                        dispose_fn(block);
                    }
                }
                unsafe { free(block); }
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

pub extern "C" fn dispatch_block_create(_flags: usize, block: *mut c_void) -> *mut c_void {
    block_copy(block)
}

pub extern "C" fn dispatch_after_f(when: u64, queue: *mut c_void, context: *mut c_void, work: extern "C" fn(*mut c_void)) {
    let now = crate::mach_ipc::mach_absolute_time();
    let delay_ns = when.saturating_sub(now);
    dispatch_retain(queue);
    let q_addr = queue as usize;
    let ctx_addr = context as usize;
    let fn_addr = work as *const () as usize;
    let _ = crate::gs_tls::spawn_named("gcd-timer", move || {
        if delay_ns > 0 {
            std::thread::sleep(Duration::from_nanos(delay_ns.min(10_000_000_000)));
        }
        let f: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(fn_addr) };
        let q = q_addr as *mut c_void;
        if is_main_queue(q) {
            crate::runloop::cf_runloop_enqueue_main_fn(ctx_addr as *mut c_void, f);
        } else {
            dispatch_async_f(q, ctx_addr as *mut c_void, f);
        }
        dispatch_release(q);
    });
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
fn invoke_source_block(block: *mut c_void) {
    if !is_valid_ptr(block) {
        return;
    }
    let hdr = unsafe { &*(block as *const AppleBlockLiteral) };
    if !hdr.invoke.is_null() {
        let f: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(hdr.invoke) };
        f(block);
    }
}

extern "C" fn run_source_block_and_release(block: *mut c_void) {
    invoke_source_block(block);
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
            drop(st);
            if eb != 0 {
                block_release(eb as *mut c_void);
            }
            if cb != 0 {
                block_release(cb as *mut c_void);
            }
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
                        dispatch_block_create(0, st.event_block as *mut c_void) as usize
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
            let pr = unsafe { poll(pfds.as_mut_ptr(), nfds, 100) };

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
                    dispatch_block_create(0, st.event_block as *mut c_void) as usize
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
                        dispatch_block_create(0, st.event_block as *mut c_void) as usize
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

fn maybe_start_source_worker(raw: *const DispatchSource, st: &mut DispatchSourceState) {
    let src = unsafe { &*raw };
    if st.suspend_count != 0 || st.worker_started || src.cancelled.load(Ordering::Acquire) {
        return;
    }
    let has_handler = st.event_fn.is_some() || st.event_block != 0;
    let should_start = match src.kind {
        DispatchSourceKind::Timer => st.timer.is_some() && has_handler,
        DispatchSourceKind::MachRecv | DispatchSourceKind::Read | DispatchSourceKind::Write => has_handler,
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
        DispatchSourceKind::MachRecv | DispatchSourceKind::Read | DispatchSourceKind::Write => {
            unsafe { eventfd(0, EFD_NONBLOCK | EFD_CLOEXEC) }
        }
        _ => -1,
    };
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
        dispatch_block_create(0, block) as usize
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
        dispatch_block_create(0, block) as usize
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
    let magic = unsafe { *(obj as *const u64) };
    if magic == DISPATCH_SOURCE_MAGIC {
        let raw = obj as *const DispatchSource;
        let src = unsafe { &*raw };
        let mut st = src.state.lock().unwrap();
        if !st.activated {
            st.activated = true;
            if st.suspend_count > 0 {
                st.suspend_count -= 1;
            }
            maybe_start_source_worker(raw, &mut st);
            src.cv.notify_all();
            source_poke_evfd(src.wake_evfd);
        }
    } else {
        dispatch_resume(obj);
    }
}

pub extern "C" fn dispatch_set_target_queue(obj: *mut c_void, target: *mut c_void) {
    if !is_valid_ptr(obj) || target.is_null() { return; }
    let magic = unsafe { *(obj as *const u64) };
    if magic == DISPATCH_SOURCE_MAGIC {
        let src = unsafe { &*(obj as *const DispatchSource) };
        src.queue.store(target as usize, Ordering::Release);
    }
}

pub extern "C" fn dispatch_resume(obj: *mut c_void) {
    if !is_valid_ptr(obj) { return; }
    let magic = unsafe { *(obj as *const u64) };
    if magic == DISPATCH_SOURCE_MAGIC {
        let raw = obj as *const DispatchSource;
        let src = unsafe { &*raw };
        let mut st = src.state.lock().unwrap();
        st.activated = true;
        if st.suspend_count > 0 {
            st.suspend_count -= 1;
        }
        maybe_start_source_worker(raw, &mut st);
        src.cv.notify_all();
        source_poke_evfd(src.wake_evfd);
    } else if magic == DISPATCH_QUEUE_MAGIC {
        let q = unsafe { &*(obj as *const DispatchQueue) };
        let mut cur = q.suspend_count.load(Ordering::Acquire);
        while cur > 0 {
            match q.suspend_count.compare_exchange_weak(
                cur,
                cur - 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => cur = actual,
            }
        }
    }
}

pub extern "C" fn dispatch_suspend(obj: *mut c_void) {
    if !is_valid_ptr(obj) { return; }
    let magic = unsafe { *(obj as *const u64) };
    if magic == DISPATCH_SOURCE_MAGIC {
        let src = unsafe { &*(obj as *const DispatchSource) };
        let mut st = src.state.lock().unwrap();
        st.suspend_count += 1;
        src.cv.notify_all();
        source_poke_evfd(src.wake_evfd);
    } else if magic == DISPATCH_QUEUE_MAGIC {
        let q = unsafe { &*(obj as *const DispatchQueue) };
        q.suspend_count.fetch_add(1, Ordering::AcqRel);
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
                dispatch_block_create(0, st.cancel_block as *mut c_void) as usize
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

pub extern "C" fn os_log_type_enabled(_oslog: *const c_void, log_type: u8) -> bool {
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
