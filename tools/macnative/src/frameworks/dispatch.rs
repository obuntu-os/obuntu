//! Grand Central Dispatch on ordinary threads.
//! Queues, groups, semaphores, sources, once, and dispatch_after.

use super::abi::fp;
use super::blocks;
use super::mach;
use std::collections::VecDeque;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::ThreadId;
use std::time::Duration;

static MAIN_TID: Mutex<Option<ThreadId>> = Mutex::new(None);

pub fn mark_main_thread() {
    *MAIN_TID.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::thread::current().id());
}

fn is_main() -> bool {
    MAIN_TID.lock().unwrap_or_else(|e| e.into_inner()).map(|t| t == std::thread::current().id()).unwrap_or(false)
}

struct Job {
    block: usize,
    func: usize,
    ctx: usize,
    barrier: bool,
    done: Option<Arc<(Mutex<bool>, Condvar)>>,
}

struct QState {
    jobs: VecDeque<Job>,
    running: usize,
    barrier: bool,
    suspended: i32,
    dead: bool,
}

struct Queue {
    label: CString,
    main: bool,
    concurrent: bool,
    state: Mutex<QState>,
    cv: Condvar,
    specifics: Mutex<std::collections::HashMap<usize, (usize, usize)>>,
}

struct Group {
    left: Mutex<usize>,
    cv: Condvar,
    notify: Mutex<Vec<(usize, usize, usize, bool)>>, // (queue, func, ctx, is_block)
}
struct Sem {
    n: Mutex<isize>,
    cv: Condvar,
}
struct Source {
    queue: usize,
    timer: Mutex<(u64, u64)>,
    timer_gen: AtomicU64,
    handler: Mutex<usize>,
    handler_f: Mutex<usize>,
    cancel_h: Mutex<usize>,
    cancel_f: Mutex<usize>,
    reg_h: Mutex<usize>,
    reg_f: Mutex<usize>,
    cancelled: AtomicBool,
    suspended: AtomicUsize,
    started: AtomicBool,
    ty: usize,
    handle: usize,
    mask: usize,
    pending_data: AtomicUsize,
    owner: AtomicUsize,
    inflight: AtomicBool,
}

struct QueueAttr {
    concurrent: bool,
    inactive: bool,
    qos: u32,
    rel_prio: i32,
}

struct IoChannel {
    fd: Mutex<i32>,
    kind: u64, // 0 = DISPATCH_IO_STREAM, 1 = DISPATCH_IO_RANDOM
    owns_fd: bool,
    closed: AtomicBool,
    cleanup_q: usize,
    cleanup_blk: Mutex<usize>,
    low_water: AtomicUsize,
    high_water: AtomicUsize,
}

enum Kind {
    Queue(Queue),
    QueueAttr(QueueAttr),
    Group(Group),
    Sem(Sem),
    Source(Source),
    Data(Arc<Vec<u8>>),
    Io(IoChannel),
}

static DATA_REGISTRY: std::sync::OnceLock<Mutex<std::collections::HashMap<usize, Arc<Vec<u8>>>>> = std::sync::OnceLock::new();
fn data_reg() -> &'static Mutex<std::collections::HashMap<usize, Arc<Vec<u8>>>> {
    DATA_REGISTRY.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// Safely extract bytes if `p` is a `dispatch_data_t` (safe to call on any pointer, including NSData/CFData).
pub fn data_bytes(p: *const c_void) -> Option<Vec<u8>> {
    if p.is_null() {
        return None;
    }
    if p as usize == &DATA_EMPTY_SENTINEL as *const u8 as usize {
        return Some(Vec::new());
    }
    data_reg().lock().unwrap_or_else(|e| e.into_inner()).get(&(p as usize)).map(|v| (**v).clone())
}

static DATA_EMPTY_SENTINEL: u8 = 0;
static DATA_DESTRUCTOR_FREE: u8 = 0;
static DATA_DESTRUCTOR_MUNMAP: u8 = 0;

/// True if `addr` is one of libdispatch's immortal static sentinel objects (`_dispatch_main_q`,
/// `_dispatch_queue_attr_concurrent`, `_dispatch_data_empty`, `_dispatch_source_type_*`, etc.).
#[inline]
pub fn is_static_sentinel(addr: u64) -> bool {
    let a = addr as usize;
    a == &MAIN_SENTINEL as *const u8 as usize
        || a == &ATTR_CONCURRENT as *const u8 as usize
        || a == &DATA_EMPTY_SENTINEL as *const u8 as usize
        || a == &DATA_DESTRUCTOR_FREE as *const u8 as usize
        || a == &DATA_DESTRUCTOR_MUNMAP as *const u8 as usize
        || a == &SRC_TIMER as *const u8 as usize
        || a == &SRC_PROC as *const u8 as usize
        || a == &SRC_MACH as *const u8 as usize
        || a == &SRC_MEMORYPRESSURE as *const u8 as usize
        || a == &SRC_READ as *const u8 as usize
        || a == &SRC_WRITE as *const u8 as usize
        || a == &SRC_VNODE as *const u8 as usize
        || a == &SRC_SIGNAL as *const u8 as usize
}

#[inline]
fn is_global_queue(addr: u64) -> bool {
    GQ.iter().any(|g| {
        let p = g.load(Ordering::Acquire);
        p != 0 && p == addr
    })
}

struct DispatchClasses {
    queue: u64,
    queue_attr: u64,
    group: u64,
    sem: u64,
    source: u64,
    data: u64,
    io: u64,
}

extern "C" fn objc_dispatch_retain(obj: u64, _: u64) -> u64 {
    retain(obj as *mut c_void);
    obj
}
extern "C" fn objc_dispatch_release(obj: u64, _: u64) {
    release(obj as *mut c_void);
}

fn dispatch_classes() -> &'static DispatchClasses {
    static CLASSES: std::sync::OnceLock<DispatchClasses> = std::sync::OnceLock::new();
    CLASSES.get_or_init(|| {
        let nsobj = super::objc::class_by_name("NSObject");
        let os_obj = super::objc::define_class("OS_object", nsobj, 0);
        super::objc::add_method(os_obj, "retain", objc_dispatch_retain as *const () as u64, "@@:", false);
        super::objc::add_method(os_obj, "release", objc_dispatch_release as *const () as u64, "v@:", false);
        let base = super::objc::define_class("OS_dispatch_object", os_obj, 0);
        DispatchClasses {
            queue: super::objc::define_class("OS_dispatch_queue", base, 0),
            queue_attr: super::objc::define_class("OS_dispatch_queue_attr", base, 0),
            group: super::objc::define_class("OS_dispatch_group", base, 0),
            sem: super::objc::define_class("OS_dispatch_semaphore", base, 0),
            source: super::objc::define_class("OS_dispatch_source", base, 0),
            data: super::objc::define_class("OS_dispatch_data", base, 0),
            io: super::objc::define_class("OS_dispatch_io", base, 0),
        }
    })
}

const DISPATCH_OBJ_MAGIC: u64 = 0x4449_5350_4154_4348; // "DISPATCH"

#[repr(C)]
struct Obj {
    isa: u64,
    magic: u64,
    refs: AtomicUsize,
    live: AtomicUsize,
    context: AtomicU64,
    finalizer: AtomicU64,
    kind: Kind,
}

const _: () = assert!(std::mem::offset_of!(Obj, isa) == 0);
const _: () = assert!(std::mem::offset_of!(Obj, magic) == 8);

fn leak(kind: Kind) -> *mut Obj {
    let cs = dispatch_classes();
    let isa = match &kind {
        Kind::Queue(_) => cs.queue,
        Kind::QueueAttr(_) => cs.queue_attr,
        Kind::Group(_) => cs.group,
        Kind::Sem(_) => cs.sem,
        Kind::Source(_) => cs.source,
        Kind::Data(_) => cs.data,
        Kind::Io(_) => cs.io,
    };
    let o = Box::new(Obj {
        isa,
        magic: DISPATCH_OBJ_MAGIC,
        refs: AtomicUsize::new(1),
        live: AtomicUsize::new(1),
        context: AtomicU64::new(0),
        finalizer: AtomicU64::new(0),
        kind,
    });
    Box::into_raw(o)
}

fn obj<'a>(p: *mut c_void) -> Option<&'a Obj> {
    if p.is_null() || is_static_sentinel(p as u64) {
        None
    } else {
        let o = unsafe { &*(p as *const Obj) };
        if o.magic == DISPATCH_OBJ_MAGIC { Some(o) } else { None }
    }
}

fn hold_live(p: *mut c_void) -> bool {
    if let Some(o) = obj(p) {
        o.live.fetch_add(1, Ordering::Relaxed);
        true
    } else {
        false
    }
}

fn drop_live(p: *mut c_void) {
    let Some(o) = obj(p) else { return };
    if o.live.fetch_sub(1, Ordering::Release) == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        unsafe { drop(Box::from_raw(p as *mut Obj)) };
    }
}

fn retain(p: *mut c_void) {
    if is_global_queue(p as u64) {
        return;
    }
    if let Some(o) = obj(p) {
        o.refs.fetch_add(1, Ordering::Relaxed);
    }
}
fn release(p: *mut c_void) {
    if is_global_queue(p as u64) {
        return;
    }
    let Some(o) = obj(p) else { return };
    if o.refs.fetch_sub(1, Ordering::Release) == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        let fin = o.finalizer.load(Ordering::Relaxed);
        let ctx = o.context.load(Ordering::Relaxed) as *mut c_void;
        if fin != 0 {
            let fin = crate::rosetta::bridge::ensure_host_callable(fin);
            let f: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(fin) };
            f(ctx);
        }
        match &o.kind {
            Kind::Queue(q) => {
                let specs = std::mem::take(&mut *q.specifics.lock().unwrap_or_else(|e| e.into_inner()));
                for (_, (val, dtor)) in specs {
                    if dtor != 0 {
                        let f_addr = crate::rosetta::bridge::ensure_host_callable(dtor as u64);
                        let f: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(f_addr) };
                        f(val as *mut c_void);
                    }
                }
                let mut st = q.state.lock().unwrap_or_else(|e| e.into_inner());
                st.dead = true;
                q.cv.notify_all();
            }
            Kind::Source(s) => {
                s.cancelled.store(true, Ordering::Release);
                let h = std::mem::take(&mut *s.handler.lock().unwrap_or_else(|e| e.into_inner()));
                if h != 0 {
                    blocks::release(h as *mut u8);
                }
                let ch = std::mem::take(&mut *s.cancel_h.lock().unwrap_or_else(|e| e.into_inner()));
                if ch != 0 {
                    blocks::release(ch as *mut u8);
                }
                let rh = std::mem::take(&mut *s.reg_h.lock().unwrap_or_else(|e| e.into_inner()));
                if rh != 0 {
                    blocks::release(rh as *mut u8);
                }
                release(s.queue as *mut c_void);
            }
            Kind::Data(_) => {
                data_reg().lock().unwrap_or_else(|e| e.into_inner()).remove(&(p as usize));
            }
            Kind::Io(ch) => {
                let blk = std::mem::take(&mut *ch.cleanup_blk.lock().unwrap_or_else(|e| e.into_inner()));
                if blk != 0 {
                    blocks::release(blk as *mut u8);
                }
                release(ch.cleanup_q as *mut c_void);
            }
            _ => {}
        }
        drop_live(p);
    }
}

fn queue_of(p: *mut c_void) -> Option<&'static Queue> {
    match &obj(p)?.kind {
        Kind::Queue(q) => Some(unsafe { &*(q as *const Queue) }),
        _ => None,
    }
}

thread_local! { static CURRENT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

fn run_job(job: &Job) {
    if job.block != 0 {
        if !is_block_cancelled(job.block) {
            blocks::invoke(job.block as *mut u8);
        }
        blocks::release(job.block as *mut u8);
    } else if job.func != 0 {
        let f_addr = crate::rosetta::bridge::ensure_host_callable(job.func as u64);
        let f: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(f_addr) };
        f(job.ctx as *mut c_void);
    }
    if let Some(done) = &job.done {
        let mut g = done.0.lock().unwrap_or_else(|e| e.into_inner());
        *g = true;
        done.1.notify_all();
    }
}

fn pump(q: &Queue, id: usize) {
    loop {
        let job = {
            let mut st = q.state.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if st.dead && st.jobs.is_empty() {
                    return;
                }
                if st.suspended > 0 {
                    st = q.cv.wait(st).unwrap_or_else(|e| e.into_inner());
                    continue;
                }
                let barrier_blocked = st.barrier || st.running > 0;
                let pos = st.jobs.iter().position(|j| !j.barrier || !barrier_blocked);
                if let Some(i) = pos {
                    if st.jobs[i].barrier && st.running > 0 {
                        st = q.cv.wait(st).unwrap_or_else(|e| e.into_inner());
                        continue;
                    }
                    let job = st.jobs.remove(i).unwrap();
                    if job.barrier { st.barrier = true; }
                    st.running += 1;
                    break job;
                } else if q.main || st.dead {
                    return;
                } else {
                    st = q.cv.wait(st).unwrap_or_else(|e| e.into_inner());
                }
            }
        };
        let prev = CURRENT.with(|c| {
            let p = c.get();
            c.set(id);
            p
        });
        run_job(&job);
        CURRENT.with(|c| c.set(prev));
        let is_main_q = {
            let mut st = q.state.lock().unwrap_or_else(|e| e.into_inner());
            st.running -= 1;
            if job.barrier { st.barrier = false; }
            q.cv.notify_all();
            q.main
        };
        release(id as *mut c_void);
        if is_main_q {
            return;
        }
    }
}

fn start_workers(qptr: *mut c_void, n: usize) {
    for _ in 0..n {
        if !hold_live(qptr) {
            continue;
        }
        let id = qptr as usize;
        if std::thread::Builder::new().name("dispatch".into()).spawn(move || {
            crate::frameworks::tsd::ensure();
            if let Some(q) = queue_of(id as *mut c_void) {
                pump(q, id);
            }
            drop_live(id as *mut c_void);
        }).is_err() {
            drop_live(qptr);
        }
    }
}

fn enqueue(qp: *mut c_void, job: Job) {
    let Some(q) = queue_of(qp) else { return };
    retain(qp);
    {
        let mut st = q.state.lock().unwrap_or_else(|e| e.into_inner());
        st.jobs.push_back(job);
    }
    q.cv.notify_one();
    // Never run it here, even on the main thread with no run loop active: that is the case
    // in every event handler, and the caller relies on the job running after it returns.
    if q.main {
        crate::frameworks::corefoundation::cf::wake_main_runloop();
    }
}

/// True if the main dispatch queue currently has queued work.
pub fn run_on_main<F: FnOnce() + Send + 'static>(f: F) {
    extern "C" fn tramp<F: FnOnce()>(ctx: *mut c_void) {
        let boxed = unsafe { Box::from_raw(ctx as *mut F) };
        boxed();
    }
    let mq = ensure_main() as *mut c_void;
    let ptr = Box::into_raw(Box::new(f)) as usize;
    enqueue(mq, Job { block: 0, func: tramp::<F> as usize, ctx: ptr, barrier: false, done: None });
}

pub fn has_main_queue_jobs() -> bool {
    let cur = MAIN_SLOT.load(Ordering::Acquire);
    if cur == 0 {
        return false;
    }
    queue_of(cur as *mut c_void)
        .map(|q| {
            let st = q.state.lock().unwrap_or_else(|e| e.into_inner());
            st.suspended <= 0 && !st.jobs.is_empty()
        })
        .unwrap_or(false)
}

/// Drain pending jobs on the main dispatch queue (called from the main CFRunLoop).
pub fn drain_main_queue() -> bool {
    let cur = MAIN_SLOT.load(Ordering::Acquire);
    if cur == 0 {
        return false;
    }
    let Some(q) = queue_of(cur as *mut c_void) else { return false };
    let mut ran = false;
    for _ in 0..64 {
        let has_more = {
            let st = q.state.lock().unwrap_or_else(|e| e.into_inner());
            st.suspended <= 0 && !st.jobs.is_empty()
        };
        if !has_more {
            break;
        }
        pump(q, cur as usize);
        ran = true;
    }
    ran
}

static MAIN_SLOT: AtomicU64 = AtomicU64::new(0);
static GQ: [AtomicU64; 4] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
pub static MAIN_SENTINEL: u8 = 0;
pub static ATTR_CONCURRENT: u8 = 0;
pub static SRC_TIMER: u8 = 1;
pub static SRC_PROC: u8 = 2;
pub static SRC_MACH: u8 = 3;
pub static SRC_MEMORYPRESSURE: u8 = 4;
pub static SRC_READ: u8 = 5;
pub static SRC_WRITE: u8 = 6;
pub static SRC_VNODE: u8 = 7;
pub static SRC_SIGNAL: u8 = 8;

pub fn on_main_thread() -> bool {
    is_main()
}

fn ensure_main() -> *mut c_void {
    let cur = MAIN_SLOT.load(Ordering::Acquire);
    if cur != 0 {
        return cur as *mut c_void;
    }
    let p = leak(Kind::Queue(Queue {
        label: CString::new("com.apple.main-thread").unwrap(),
        main: true,
        concurrent: false,
        state: Mutex::new(QState { jobs: VecDeque::new(), running: 0, barrier: false, suspended: 0, dead: false }),
        cv: Condvar::new(),
        specifics: Mutex::new(std::collections::HashMap::new()),
    }));
    if MAIN_SLOT.compare_exchange(0, p as u64, Ordering::Release, Ordering::Relaxed).is_err() {
        release(p as *mut c_void);
    }
    MAIN_SLOT.load(Ordering::Acquire) as *mut c_void
}

fn canonical(q: *mut c_void) -> *mut c_void {
    if q as usize == &MAIN_SENTINEL as *const u8 as usize {
        ensure_main()
    } else {
        q
    }
}

fn global(idx: usize) -> *mut c_void {
    let cur = GQ[idx].load(Ordering::Acquire);
    if cur != 0 {
        return cur as *mut c_void;
    }
    let p = leak(Kind::Queue(Queue {
        label: CString::new("com.apple.root.default").unwrap(),
        main: false,
        concurrent: true,
        state: Mutex::new(QState { jobs: VecDeque::new(), running: 0, barrier: false, suspended: 0, dead: false }),
        cv: Condvar::new(),
        specifics: Mutex::new(std::collections::HashMap::new()),
    }));
    // Mark global queues immortal before publishing so concurrent retain/release can never free them.
    unsafe {
        (*p).refs.store(usize::MAX / 2, Ordering::Relaxed);
        (*p).live.store(usize::MAX / 2, Ordering::Relaxed);
    }
    if GQ[idx].compare_exchange(0, p as u64, Ordering::Release, Ordering::Relaxed).is_ok() {
        let n = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(2, 8);
        start_workers(p as *mut c_void, n);
    } else {
        unsafe { drop(Box::from_raw(p)) };
    }
    GQ[idx].load(Ordering::Acquire) as *mut c_void
}

pub fn global_queue() -> *mut c_void {
    dispatch_get_global_queue(0, 0)
}

pub fn async_raw(queue: *mut c_void, func: usize, ctx: usize) {
    let q = if queue.is_null() { global_queue() } else { queue };
    async_f(q, ctx as *mut c_void, func);
}

extern "C" fn dispatch_get_global_queue(ident: isize, _flags: usize) -> *mut c_void {
    let idx = match ident {
        2 | 0x21 | 0x19 => 0,
        -2 | 0x11 => 2,
        i if i < -2 || i == 0x09 => 3,
        _ => 1,
    };
    global(idx)
}

extern "C" fn dispatch_main_q_ptr() -> *mut c_void {
    &MAIN_SENTINEL as *const u8 as *mut c_void
}

fn attr_flags(attr: *const u8) -> (bool, bool, u32, i32) {
    if attr.is_null() {
        return (false, false, 0, 0);
    }
    if attr as usize == &ATTR_CONCURRENT as *const u8 as usize {
        return (true, false, 0, 0);
    }
    if let Some(o) = obj(attr as *mut c_void) {
        if let Kind::QueueAttr(a) = &o.kind {
            return (a.concurrent, a.inactive, a.qos, a.rel_prio);
        }
    }
    (false, false, 0, 0)
}

extern "C" fn queue_create(label: *const c_char, attr: *const u8) -> *mut c_void {
    let name = if label.is_null() { "queue".into() } else { unsafe { CStr::from_ptr(label) }.to_string_lossy().into_owned() };
    let (concurrent, inactive, _qos, _rel) = attr_flags(attr);
    let p = leak(Kind::Queue(Queue {
        label: CString::new(name).unwrap_or_else(|_| CString::new("queue").unwrap()),
        main: false,
        concurrent,
        state: Mutex::new(QState { jobs: VecDeque::new(), running: 0, barrier: false, suspended: if inactive { 1 } else { 0 }, dead: false }),
        cv: Condvar::new(),
        specifics: Mutex::new(std::collections::HashMap::new()),
    }));
    start_workers(p as *mut c_void, if concurrent { 4 } else { 1 });
    p as *mut c_void
}

extern "C" fn queue_create_target(label: *const c_char, attr: *const u8, target: *mut c_void) -> *mut c_void {
    let target = canonical(target);
    let (concurrent, inactive, _, _) = attr_flags(attr);
    if let Some(t) = queue_of(target) {
        if t.main || (!concurrent && !inactive && !t.concurrent) {
            // Serial queues targeting main or another serial queue must serialize with the target.
            retain(target);
            return target;
        }
    }
    queue_create(label, attr)
}

extern "C" fn queue_attr_qos(attr: *const u8, qos: u32, rel: i32) -> *const u8 {
    let (concurrent, inactive, _, _) = attr_flags(attr);
    leak(Kind::QueueAttr(QueueAttr { concurrent, inactive, qos, rel_prio: rel })) as *const u8
}

extern "C" fn queue_attr_inactive(attr: *const u8) -> *const u8 {
    let (concurrent, _, qos, rel_prio) = attr_flags(attr);
    leak(Kind::QueueAttr(QueueAttr { concurrent, inactive: true, qos, rel_prio })) as *const u8
}

extern "C" fn queue_attr_autorelease(attr: *const u8, _freq: usize) -> *const u8 {
    let (concurrent, inactive, qos, rel_prio) = attr_flags(attr);
    leak(Kind::QueueAttr(QueueAttr { concurrent, inactive, qos, rel_prio })) as *const u8
}

extern "C" fn queue_label(q: *mut c_void) -> *const c_char {
    queue_of(canonical(q)).map(|q| q.label.as_ptr()).unwrap_or(c"queue".as_ptr())
}

fn submit(q: *mut c_void, block: *mut u8, func: usize, ctx: usize, barrier: bool, wait: bool) {
    let q = canonical(q);
    let here = CURRENT.with(|c| c.get());
    if wait && (here == q as usize || (queue_of(q).map(|qq| qq.main).unwrap_or(false) && is_main())) {
        let job = Job { block: block as usize, func, ctx, barrier, done: None };
        run_job(&job);
        return;
    }
    let done = if wait { Some(Arc::new((Mutex::new(false), Condvar::new()))) } else { None };
    let waiter = done.clone();
    enqueue(q, Job { block: block as usize, func, ctx, barrier, done });
    if let Some(done) = waiter {
        let mut g = done.0.lock().unwrap_or_else(|e| e.into_inner());
        while !*g {
            g = done.1.wait(g).unwrap_or_else(|e| e.into_inner());
        }
    }
}

extern "C" fn async_f(q: *mut c_void, ctx: *mut c_void, f: usize) { submit(q, std::ptr::null_mut(), f, ctx as usize, false, false); }
extern "C" fn sync_f(q: *mut c_void, ctx: *mut c_void, f: usize) { submit(q, std::ptr::null_mut(), f, ctx as usize, false, true); }
extern "C" fn async_b(q: *mut c_void, block: *mut u8) { submit(q, blocks::copy(block), 0, 0, false, false); }
extern "C" fn sync_b(q: *mut c_void, block: *mut u8) { submit(q, blocks::copy(block), 0, 0, false, true); }
extern "C" fn barrier_async(q: *mut c_void, block: *mut u8) { submit(q, blocks::copy(block), 0, 0, true, false); }
extern "C" fn barrier_sync(q: *mut c_void, block: *mut u8) { submit(q, blocks::copy(block), 0, 0, true, true); }

extern "C" fn dispatch_after(when: u64, q: *mut c_void, block: *mut u8) {
    dispatch_after_f(when, q, blocks::copy(block) as *mut c_void, invoke_block as usize);
}
extern "C" fn invoke_block(ctx: *mut c_void) {
    if !is_block_cancelled(ctx as usize) {
        blocks::invoke(ctx as *mut u8);
    }
    blocks::release(ctx as *mut u8);
}

extern "C" fn dispatch_after_f(when: u64, q: *mut c_void, ctx: *mut c_void, f: usize) {
    let q_ptr = canonical(q);
    retain(q_ptr);
    let q = q_ptr as usize;
    let ctx = ctx as usize;
    std::thread::spawn(move || { crate::frameworks::tsd::ensure();
        let now = mach::absolute_time();
        if when > now && when != u64::MAX {
            std::thread::sleep(Duration::from_nanos(when - now));
        }
        submit(q as *mut c_void, std::ptr::null_mut(), f, ctx, false, false);
        release(q as *mut c_void);
    });
}

extern "C" fn dispatch_time(when: u64, delta: i64) -> u64 {
    if when == u64::MAX { return u64::MAX; }
    let base = if when == 0 { mach::absolute_time() } else { when };
    if delta < 0 { base.saturating_sub((-delta) as u64) } else { base.saturating_add(delta as u64) }
}

extern "C" fn once_f(pred: *mut usize, ctx: *mut c_void, f: usize) {
    if pred.is_null() || f == 0 { return; }
    let a = unsafe { &*(pred as *const AtomicUsize) };
    if a.load(Ordering::Acquire) == usize::MAX { return; }
    match a.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => {
            let func: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(f) };
            func(ctx);
            a.store(usize::MAX, Ordering::Release);
        }
        Err(v) if v == usize::MAX => {}
        Err(_) => {
            while a.load(Ordering::Acquire) != usize::MAX {
                std::thread::yield_now();
            }
        }
    }
}
extern "C" fn once_b(pred: *mut usize, block: *mut u8) {
    once_f(pred, block as *mut c_void, invoke_only as usize);
}
extern "C" fn invoke_only(ctx: *mut c_void) { blocks::invoke(ctx as *mut u8); }

extern "C" fn group_create() -> *mut c_void {
    leak(Kind::Group(Group {
        left: Mutex::new(0),
        cv: Condvar::new(),
        notify: Mutex::new(Vec::new()),
    })) as *mut c_void
}
extern "C" fn group_enter(g: *mut c_void) {
    if let Some(Kind::Group(gr)) = obj(g).map(|o| &o.kind) {
        retain(g);
        *gr.left.lock().unwrap_or_else(|e| e.into_inner()) += 1;
    }
}
extern "C" fn group_leave(g: *mut c_void) {
    let (did_leave, fire) = if let Some(Kind::Group(gr)) = obj(g).map(|o| &o.kind) {
        let mut n = gr.left.lock().unwrap_or_else(|e| e.into_inner());
        if *n == 0 {
            (false, Vec::new())
        } else {
            *n -= 1;
            if *n == 0 {
                gr.cv.notify_all();
                (true, std::mem::take(&mut *gr.notify.lock().unwrap_or_else(|e| e.into_inner())))
            } else {
                (true, Vec::new())
            }
        }
    } else {
        (false, Vec::new())
    };
    for (q, f, ctx, is_blk) in fire {
        if is_blk {
            async_b(q as *mut c_void, ctx as *mut u8);
            blocks::release(ctx as *mut u8);
        } else {
            async_f(q as *mut c_void, ctx as *mut c_void, f);
        }
        release(q as *mut c_void);
    }
    if did_leave {
        release(g);
    }
}
extern "C" fn group_notify_f(g: *mut c_void, q: *mut c_void, ctx: *mut c_void, f: usize) {
    let qp = canonical(q);
    let fire_now = if let Some(Kind::Group(gr)) = obj(g).map(|o| &o.kind) {
        let n = gr.left.lock().unwrap_or_else(|e| e.into_inner());
        if *n == 0 {
            true
        } else {
            retain(qp);
            gr.notify.lock().unwrap_or_else(|e| e.into_inner()).push((qp as usize, f, ctx as usize, false));
            false
        }
    } else {
        true
    };
    if fire_now {
        async_f(qp, ctx, f);
    }
}
extern "C" fn group_notify(g: *mut c_void, q: *mut c_void, block: *mut u8) {
    if block.is_null() {
        return;
    }
    let qp = canonical(q);
    let copied = blocks::copy(block);
    let fire_now = if let Some(Kind::Group(gr)) = obj(g).map(|o| &o.kind) {
        let n = gr.left.lock().unwrap_or_else(|e| e.into_inner());
        if *n == 0 {
            true
        } else {
            retain(qp);
            gr.notify.lock().unwrap_or_else(|e| e.into_inner()).push((qp as usize, 0, copied as usize, true));
            false
        }
    } else {
        true
    };
    if fire_now {
        async_b(qp, copied);
        blocks::release(copied);
    }
}
struct GroupTaskCtx {
    group: usize,
    func: usize,
    ctx: usize,
    is_block: bool,
}
extern "C" fn group_async_trampoline(raw: *mut c_void) {
    let task = unsafe { Box::from_raw(raw as *mut GroupTaskCtx) };
    if task.is_block {
        blocks::invoke(task.ctx as *mut u8);
        blocks::release(task.ctx as *mut u8);
    } else if task.func != 0 {
        let f: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(task.func) };
        f(task.ctx as *mut c_void);
    }
    group_leave(task.group as *mut c_void);
}
extern "C" fn group_async_f(g: *mut c_void, q: *mut c_void, ctx: *mut c_void, f: usize) {
    group_enter(g);
    let raw = Box::into_raw(Box::new(GroupTaskCtx {
        group: g as usize,
        func: f,
        ctx: ctx as usize,
        is_block: false,
    })) as *mut c_void;
    async_f(q, raw, group_async_trampoline as usize);
}
extern "C" fn group_async(g: *mut c_void, q: *mut c_void, block: *mut u8) {
    if block.is_null() {
        return;
    }
    let copied = blocks::copy(block);
    group_enter(g);
    let raw = Box::into_raw(Box::new(GroupTaskCtx {
        group: g as usize,
        func: 0,
        ctx: copied as usize,
        is_block: true,
    })) as *mut c_void;
    async_f(q, raw, group_async_trampoline as usize);
}
extern "C" fn group_wait(g: *mut c_void, timeout: u64) -> isize {
    let Some(Kind::Group(g)) = obj(g).map(|o| &o.kind) else { return 0 };
    let mut n = g.left.lock().unwrap_or_else(|e| e.into_inner());
    let deadline = if timeout == 0 || timeout == u64::MAX { None } else { Some(timeout) };
    while *n != 0 {
        if let Some(dl) = deadline {
            let now = mach::absolute_time();
            if now >= dl { return 1; }
            let (guard, t) = g.cv.wait_timeout(n, Duration::from_nanos(dl - now)).unwrap_or_else(|e| e.into_inner());
            n = guard;
            if t.timed_out() && *n != 0 { return 1; }
        } else {
            n = g.cv.wait(n).unwrap_or_else(|e| e.into_inner());
        }
    }
    0
}

extern "C" fn sem_create(value: isize) -> *mut c_void {
    leak(Kind::Sem(Sem { n: Mutex::new(value), cv: Condvar::new() })) as *mut c_void
}
extern "C" fn sem_wait(s: *mut c_void, timeout: u64) -> isize {
    let Some(Kind::Sem(s)) = obj(s).map(|o| &o.kind) else { return 0 };
    let mut n = s.n.lock().unwrap_or_else(|e| e.into_inner());
    let deadline = if timeout == 0 { Some(mach::absolute_time()) } else if timeout == u64::MAX { None } else { Some(timeout) };
    while *n <= 0 {
        if let Some(dl) = deadline {
            let now = mach::absolute_time();
            if now >= dl { return 49; }
            let (guard, t) = s.cv.wait_timeout(n, Duration::from_nanos(dl - now)).unwrap_or_else(|e| e.into_inner());
            n = guard;
            if t.timed_out() && *n <= 0 { return 49; }
        } else {
            n = s.cv.wait(n).unwrap_or_else(|e| e.into_inner());
        }
    }
    *n -= 1;
    0
}
extern "C" fn sem_signal(s: *mut c_void) -> isize {
    let Some(Kind::Sem(s)) = obj(s).map(|o| &o.kind) else { return 0 };
    let mut n = s.n.lock().unwrap_or_else(|e| e.into_inner());
    *n += 1;
    let woke = *n <= 1;
    s.cv.notify_one();
    if woke { 1 } else { 0 }
}

fn source_of(p: *mut c_void) -> Option<&'static Source> {
    match &obj(p)?.kind {
        Kind::Source(s) => Some(unsafe { &*(s as *const Source) }),
        _ => None,
    }
}

extern "C" fn source_create(ty: *const u8, handle: usize, mask: usize, queue: *mut c_void) -> *mut c_void {
    let qp = if queue.is_null() { global_queue() } else { canonical(queue) };
    retain(qp);
    let p = leak(Kind::Source(Source {
        queue: qp as usize,
        timer: Mutex::new((0, u64::MAX)),
        timer_gen: AtomicU64::new(0),
        handler: Mutex::new(0),
        handler_f: Mutex::new(0),
        cancel_h: Mutex::new(0),
        cancel_f: Mutex::new(0),
        reg_h: Mutex::new(0),
        reg_f: Mutex::new(0),
        cancelled: AtomicBool::new(false),
        suspended: AtomicUsize::new(1),
        started: AtomicBool::new(false),
        ty: ty as usize,
        handle,
        mask,
        pending_data: AtomicUsize::new(0),
        owner: AtomicUsize::new(0),
        inflight: AtomicBool::new(false),
    }));
    if let Some(s) = source_of(p as *mut c_void) {
        s.owner.store(p as usize, Ordering::Release);
    }
    if std::env::var_os("OBUNTU_MAC_IPC").is_some() && ty as usize == &SRC_MACH as *const u8 as usize {
        eprintln!("obuntu-mac dispatch: source_create MACH_RECV port={handle} src={p:p}");
    }
    p as *mut c_void
}

extern "C" fn source_set_timer(s: *mut c_void, start: u64, interval: u64, _leeway: u64) {
    if let Some(s) = source_of(s) {
        *s.timer.lock().unwrap_or_else(|e| e.into_inner()) = (start, interval);
        s.timer_gen.fetch_add(1, Ordering::Release);
    }
}
extern "C" fn source_set_event(s: *mut c_void, block: *mut u8) {
    if let Some(s) = source_of(s) {
        let new_h = if block.is_null() { 0 } else { blocks::copy(block) as usize };
        let old = std::mem::replace(&mut *s.handler.lock().unwrap_or_else(|e| e.into_inner()), new_h);
        *s.handler_f.lock().unwrap_or_else(|e| e.into_inner()) = 0;
        if old != 0 {
            blocks::release(old as *mut u8);
        }
    }
}
extern "C" fn source_set_event_f(s: *mut c_void, func: usize) {
    if let Some(s) = source_of(s) {
        *s.handler_f.lock().unwrap_or_else(|e| e.into_inner()) = func;
        let old = std::mem::take(&mut *s.handler.lock().unwrap_or_else(|e| e.into_inner()));
        if old != 0 {
            blocks::release(old as *mut u8);
        }
    }
}
extern "C" fn source_set_cancel(s: *mut c_void, block: *mut u8) {
    if let Some(s) = source_of(s) {
        let new_h = if block.is_null() { 0 } else { blocks::copy(block) as usize };
        let old = std::mem::replace(&mut *s.cancel_h.lock().unwrap_or_else(|e| e.into_inner()), new_h);
        *s.cancel_f.lock().unwrap_or_else(|e| e.into_inner()) = 0;
        if old != 0 {
            blocks::release(old as *mut u8);
        }
    }
}
extern "C" fn source_set_cancel_f(s: *mut c_void, func: usize) {
    if let Some(s) = source_of(s) {
        *s.cancel_f.lock().unwrap_or_else(|e| e.into_inner()) = func;
        let old = std::mem::take(&mut *s.cancel_h.lock().unwrap_or_else(|e| e.into_inner()));
        if old != 0 {
            blocks::release(old as *mut u8);
        }
    }
}
extern "C" fn source_set_reg(s: *mut c_void, block: *mut u8) {
    if let Some(s) = source_of(s) {
        let new_h = if block.is_null() { 0 } else { blocks::copy(block) as usize };
        let old = std::mem::replace(&mut *s.reg_h.lock().unwrap_or_else(|e| e.into_inner()), new_h);
        *s.reg_f.lock().unwrap_or_else(|e| e.into_inner()) = 0;
        if old != 0 {
            blocks::release(old as *mut u8);
        }
    }
}
extern "C" fn source_set_reg_f(s: *mut c_void, func: usize) {
    if let Some(s) = source_of(s) {
        *s.reg_f.lock().unwrap_or_else(|e| e.into_inner()) = func;
        let old = std::mem::take(&mut *s.reg_h.lock().unwrap_or_else(|e| e.into_inner()));
        if old != 0 {
            blocks::release(old as *mut u8);
        }
    }
}
extern "C" fn source_get_handle(s: *mut c_void) -> usize {
    source_of(s).map(|s| s.handle).unwrap_or(0)
}
extern "C" fn source_get_mask(s: *mut c_void) -> usize {
    source_of(s).map(|s| s.mask).unwrap_or(0)
}
extern "C" fn source_get_data(s: *mut c_void) -> usize {
    source_of(s)
        .map(|s| {
            let d = s.pending_data.load(Ordering::Acquire);
            if d != 0 {
                d
            } else if s.ty == &SRC_MACH as *const u8 as usize {
                1
            } else {
                0
            }
        })
        .unwrap_or(0)
}
extern "C" fn source_testcancel(s: *mut c_void) -> isize {
    source_of(s).map(|s| s.cancelled.load(Ordering::Acquire) as isize).unwrap_or(0)
}
extern "C" fn source_cancel(s: *mut c_void) {
    if let Some(s) = source_of(s) {
        if s.cancelled.swap(true, Ordering::AcqRel) {
            return;
        }
        let h = std::mem::take(&mut *s.cancel_h.lock().unwrap_or_else(|e| e.into_inner()));
        let hf = std::mem::take(&mut *s.cancel_f.lock().unwrap_or_else(|e| e.into_inner()));
        if h != 0 {
            submit(s.queue as *mut c_void, h as *mut u8, 0, 0, false, false);
        } else if hf != 0 {
            let ctx = get_context(s.owner.load(Ordering::Acquire) as *mut c_void) as usize;
            submit(s.queue as *mut c_void, std::ptr::null_mut(), hf, ctx, false, false);
        }
    }
}

struct SourceFire {
    owner: usize,
    clear_inflight: bool,
}
extern "C" fn fire_source_event(ctx: *mut c_void) {
    let f = unsafe { Box::from_raw(ctx as *mut SourceFire) };
    if let Some(s) = source_of(f.owner as *mut c_void) {
        if !s.cancelled.load(Ordering::Acquire) && s.suspended.load(Ordering::Acquire) == 0 {
            let (h, hf) = {
                let h_guard = s.handler.lock().unwrap_or_else(|e| e.into_inner());
                let raw_h = *h_guard;
                let h = if raw_h != 0 { blocks::copy(raw_h as *const u8) as usize } else { 0 };
                let hf = *s.handler_f.lock().unwrap_or_else(|e| e.into_inner());
                (h, hf)
            };
            if h != 0 {
                blocks::invoke(h as *mut u8);
                blocks::release(h as *mut u8);
            } else if hf != 0 {
                let c = get_context(f.owner as *mut c_void) as usize;
                let f_addr = crate::rosetta::bridge::ensure_host_callable(hf as u64);
                let func: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(f_addr) };
                func(c as *mut c_void);
            }
        }
        if f.clear_inflight {
            s.inflight.store(false, Ordering::Release);
        }
    }
    drop_live(f.owner as *mut c_void);
}

fn arm_mach(s: &'static Source) {
    if std::env::var_os("OBUNTU_MAC_IPC").is_some() {
        eprintln!("obuntu-mac dispatch: arm_mach port={}", s.handle);
    }
    let owner = s.owner.load(Ordering::Acquire);
    if !hold_live(owner as *mut c_void) {
        return;
    }
    if std::thread::Builder::new().name("dispatch-mach".into()).spawn(move || { crate::frameworks::tsd::ensure();
        while !s.cancelled.load(Ordering::Acquire) {
            if s.suspended.load(Ordering::Acquire) > 0 {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            if !super::ipc::wait_notify(s.handle as u32, 500) {
                continue;
            }
            if s.cancelled.load(Ordering::Acquire) || s.suspended.load(Ordering::Acquire) > 0 {
                continue;
            }
            if s.inflight.swap(true, Ordering::AcqRel) {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            if !hold_live(owner as *mut c_void) {
                s.inflight.store(false, Ordering::Release);
                continue;
            }
            let ctx = Box::into_raw(Box::new(SourceFire { owner, clear_inflight: true }));
            submit(s.queue as *mut c_void, std::ptr::null_mut(), fire_source_event as usize, ctx as usize, false, false);
        }
        drop_live(owner as *mut c_void);
    }).is_err() {
        drop_live(owner as *mut c_void);
    }
}

fn fire_source_once(s: &'static Source, data: usize) {
    if s.cancelled.load(Ordering::Acquire) || s.suspended.load(Ordering::Acquire) > 0 {
        return;
    }
    s.pending_data.store(data, Ordering::Release);
    let owner = s.owner.load(Ordering::Acquire);
    if !hold_live(owner as *mut c_void) {
        return;
    }
    let ctx = Box::into_raw(Box::new(SourceFire { owner, clear_inflight: false }));
    submit(s.queue as *mut c_void, std::ptr::null_mut(), fire_source_event as usize, ctx as usize, false, false);
}

fn arm_proc(s: &'static Source) {
    // DISPATCH_PROC_EXIT = 0x80000000. Wait for real process exit via Linux pidfd_open + poll.
    let pid = s.handle as i32;
    if pid <= 0 {
        return;
    }
    let owner = s.owner.load(Ordering::Acquire) as *mut c_void;
    if !hold_live(owner) {
        return;
    }
    let owner_addr = owner as usize;
    if std::thread::Builder::new().name("dispatch-proc".into()).spawn(move || {
        crate::frameworks::tsd::ensure();
        #[repr(C)]
        struct PollFd { fd: i32, events: i16, revents: i16 }
        extern "C" {
            fn syscall(num: i64, ...) -> i64;
            fn poll(fds: *mut PollFd, nfds: u64, timeout: i32) -> i32;
            fn close(fd: i32) -> i32;
            fn kill(pid: i32, sig: i32) -> i32;
        }
        const SYS_PIDFD_OPEN: i64 = 434;
        const POLLIN: i16 = 0x0001;
        let pfd = unsafe { syscall(SYS_PIDFD_OPEN, pid as i64, 0i64) as i32 };
        if pfd >= 0 {
            while !s.cancelled.load(Ordering::Acquire) {
                let mut fds = PollFd { fd: pfd, events: POLLIN, revents: 0 };
                let r = unsafe { poll(&mut fds, 1, 100) };
                if r > 0 && (fds.revents & POLLIN) != 0 {
                    unsafe { close(pfd) };
                    if !s.cancelled.load(Ordering::Acquire) {
                        let flag = if s.mask != 0 { s.mask & 0x8000_0000 } else { 0x8000_0000 };
                        fire_source_once(s, if flag != 0 { flag } else { 0x8000_0000 });
                    }
                    drop_live(owner_addr as *mut c_void);
                    return;
                }
            }
            unsafe { close(pfd) };
        } else {
            // Process may already have exited or pidfd unavailable; probe with kill(pid, 0) + /proc/<pid>/stat.
            while !s.cancelled.load(Ordering::Acquire) {
                let alive = unsafe { kill(pid, 0) == 0 };
                let zombie = std::fs::read_to_string(format!("/proc/{pid}/stat"))
                    .ok()
                    .and_then(|st| st.rsplit_once(')').map(|(_, rest)| rest.trim_start().starts_with('Z')))
                    .unwrap_or(false);
                if !alive || zombie {
                    if !s.cancelled.load(Ordering::Acquire) {
                        fire_source_once(s, 0x8000_0000);
                    }
                    drop_live(owner_addr as *mut c_void);
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        drop_live(owner_addr as *mut c_void);
    }).is_err() {
        drop_live(owner);
    }
}

fn arm_memorypressure(s: &'static Source) {
    // Monitor real Linux /proc/meminfo; only fire WARN(2)/CRITICAL(4) under real memory pressure.
    let owner = s.owner.load(Ordering::Acquire) as *mut c_void;
    if !hold_live(owner) {
        return;
    }
    let owner_addr = owner as usize;
    if std::thread::Builder::new().name("dispatch-mem".into()).spawn(move || {
        crate::frameworks::tsd::ensure();
        let mut last_level: usize = 1; // NORMAL
        while !s.cancelled.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_secs(5));
            if s.cancelled.load(Ordering::Acquire) || s.suspended.load(Ordering::Acquire) > 0 {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string("/proc/meminfo") {
                let mut total = 0u64;
                let mut avail = 0u64;
                for line in text.lines() {
                    if let Some(rest) = line.strip_prefix("MemTotal:") {
                        total = rest.split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
                        avail = rest.split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    }
                }
                if total > 0 {
                    let pct = (avail * 100) / total;
                    let level: usize = if pct < 3 { 4 } else if pct < 7 { 2 } else { 1 };
                    if level != last_level && (s.mask == 0 || (s.mask & level) != 0) {
                        last_level = level;
                        fire_source_once(s, level);
                    } else {
                        last_level = level;
                    }
                }
            }
        }
        drop_live(owner_addr as *mut c_void);
    }).is_err() {
        drop_live(owner);
    }
}

fn arm_fd(s: &'static Source, is_write: bool) {
    let fd = s.handle as i32;
    if fd < 0 {
        return;
    }
    let owner = s.owner.load(Ordering::Acquire) as *mut c_void;
    if !hold_live(owner) {
        return;
    }
    let owner_addr = owner as usize;
    if std::thread::Builder::new().name("dispatch-fd".into()).spawn(move || {
        crate::frameworks::tsd::ensure();
        #[repr(C)]
        struct PollFd { fd: i32, events: i16, revents: i16 }
        extern "C" {
            fn poll(fds: *mut PollFd, nfds: u64, timeout: i32) -> i32;
            fn ioctl(fd: i32, req: u64, ...) -> i32;
        }
        const POLLIN: i16 = 0x0001;
        const POLLOUT: i16 = 0x0004;
        const POLLNVAL: i16 = 0x0020;
        const FIONREAD: u64 = 0x541B;
        let ev = if is_write { POLLOUT } else { POLLIN };
        while !s.cancelled.load(Ordering::Acquire) {
            if s.suspended.load(Ordering::Acquire) > 0 || s.inflight.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            let mut pfd = PollFd { fd, events: ev, revents: 0 };
            let r = unsafe { poll(&mut pfd, 1, 100) };
            if r <= 0 {
                continue;
            }
            if (pfd.revents & POLLNVAL) != 0 {
                break;
            }
            if s.cancelled.load(Ordering::Acquire) || s.suspended.load(Ordering::Acquire) > 0 {
                continue;
            }
            let mut avail: i32 = 0;
            let bytes = if !is_write && unsafe { ioctl(fd, FIONREAD, &mut avail) } == 0 && avail > 0 {
                avail as usize
            } else {
                1
            };
            s.pending_data.store(bytes, Ordering::Release);
            if !s.inflight.swap(true, Ordering::AcqRel) {
                if hold_live(owner_addr as *mut c_void) {
                    let ctx = Box::into_raw(Box::new(SourceFire { owner: owner_addr, clear_inflight: true }));
                    submit(s.queue as *mut c_void, std::ptr::null_mut(), fire_source_event as usize, ctx as usize, false, false);
                } else {
                    s.inflight.store(false, Ordering::Release);
                }
            }
        }
        drop_live(owner_addr as *mut c_void);
    }).is_err() {
        drop_live(owner);
    }
}

fn arm_source(s: &'static Source) {
    if s.started.swap(true, Ordering::AcqRel) {
        return;
    }
    if !s.cancelled.load(Ordering::Acquire) {
        let rh = std::mem::take(&mut *s.reg_h.lock().unwrap_or_else(|e| e.into_inner()));
        let rf = std::mem::take(&mut *s.reg_f.lock().unwrap_or_else(|e| e.into_inner()));
        if rh != 0 {
            submit(s.queue as *mut c_void, rh as *mut u8, 0, 0, false, false);
        } else if rf != 0 {
            let ctx = get_context(s.owner.load(Ordering::Acquire) as *mut c_void) as usize;
            submit(s.queue as *mut c_void, std::ptr::null_mut(), rf, ctx, false, false);
        }
    }
    if s.ty == &SRC_MACH as *const u8 as usize {
        arm_mach(s);
        return;
    }
    if s.ty == &SRC_PROC as *const u8 as usize {
        arm_proc(s);
        return;
    }
    if s.ty == &SRC_MEMORYPRESSURE as *const u8 as usize {
        arm_memorypressure(s);
        return;
    }
    if s.ty == &SRC_READ as *const u8 as usize {
        arm_fd(s, false);
        return;
    }
    if s.ty == &SRC_WRITE as *const u8 as usize {
        arm_fd(s, true);
        return;
    }
    if s.ty != &SRC_TIMER as *const u8 as usize {
        return;
    }
    let owner = s.owner.load(Ordering::Acquire) as *mut c_void;
    if !hold_live(owner) {
        return;
    }
    let owner_addr = owner as usize;
    if std::thread::Builder::new().name("dispatch-tmr".into()).spawn(move || { crate::frameworks::tsd::ensure();
        let mut gen = s.timer_gen.load(Ordering::Acquire);
        let (mut when, mut interval) = *s.timer.lock().unwrap_or_else(|e| e.into_inner());
        let mut fired_oneshot = false;
        loop {
            if s.cancelled.load(Ordering::Acquire) {
                break;
            }
            let cur_gen = s.timer_gen.load(Ordering::Acquire);
            if cur_gen != gen {
                gen = cur_gen;
                let (w, iv) = *s.timer.lock().unwrap_or_else(|e| e.into_inner());
                when = w;
                interval = iv;
                fired_oneshot = false;
            }
            if s.suspended.load(Ordering::Acquire) > 0 || when == u64::MAX || fired_oneshot {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            let now = mach::absolute_time();
            if when > now {
                std::thread::sleep(Duration::from_nanos((when - now).min(20_000_000)));
                continue;
            }
            if !s.cancelled.load(Ordering::Acquire) && s.suspended.load(Ordering::Acquire) == 0 {
                s.pending_data.fetch_add(1, Ordering::AcqRel);
                if !s.inflight.swap(true, Ordering::AcqRel) {
                    if hold_live(owner_addr as *mut c_void) {
                        let ctx = Box::into_raw(Box::new(SourceFire { owner: owner_addr, clear_inflight: true }));
                        submit(s.queue as *mut c_void, std::ptr::null_mut(), fire_source_event as usize, ctx as usize, false, false);
                    } else {
                        s.inflight.store(false, Ordering::Release);
                    }
                }
            }
            if interval == 0 || interval == u64::MAX {
                fired_oneshot = true;
            } else {
                when = when.saturating_add(interval);
                let after = mach::absolute_time();
                if when < after {
                    when = after.saturating_add(interval);
                }
            }
        }
        drop_live(owner_addr as *mut c_void);
    }).is_err() {
        drop_live(owner);
    }
}

extern "C" fn resume(p: *mut c_void) {
    let p = canonical(p);
    if let Some(q) = queue_of(p) {
        let mut st = q.state.lock().unwrap_or_else(|e| e.into_inner());
        st.suspended -= 1;
        q.cv.notify_all();
        return;
    }
    if let Some(s) = source_of(p) {
        if s.suspended.fetch_sub(1, Ordering::AcqRel) == 1 {
            arm_source(s);
        }
    }
}
extern "C" fn suspend(p: *mut c_void) {
    let p = canonical(p);
    if let Some(q) = queue_of(p) {
        q.state.lock().unwrap_or_else(|e| e.into_inner()).suspended += 1;
        return;
    }
    if let Some(s) = source_of(p) {
        s.suspended.fetch_add(1, Ordering::AcqRel);
    }
}

extern "C" fn d_retain(p: *mut c_void) { retain(canonical_keep(p)); }
extern "C" fn d_release(p: *mut c_void) { release(canonical_keep(p)); }
fn canonical_keep(p: *mut c_void) -> *mut c_void {
    if p as usize == &MAIN_SENTINEL as *const u8 as usize { ensure_main() } else { p }
}

extern "C" fn set_context(p: *mut c_void, ctx: *mut c_void) {
    if let Some(o) = obj(canonical_keep(p)) { o.context.store(ctx as u64, Ordering::Relaxed); }
}
extern "C" fn get_context(p: *mut c_void) -> *mut c_void {
    obj(canonical_keep(p)).map(|o| o.context.load(Ordering::Relaxed) as *mut c_void).unwrap_or(std::ptr::null_mut())
}
extern "C" fn set_finalizer(p: *mut c_void, f: usize) {
    if let Some(o) = obj(canonical_keep(p)) { o.finalizer.store(f as u64, Ordering::Relaxed); }
}

fn make_data_obj(bytes: Vec<u8>) -> *mut c_void {
    let arc = Arc::new(bytes);
    let obj = leak(Kind::Data(Arc::clone(&arc)));
    data_reg().lock().unwrap_or_else(|e| e.into_inner()).insert(obj as usize, arc);
    obj as *mut c_void
}

extern "C" fn dispatch_data_create(buf: *const u8, size: usize, queue: *mut c_void, destructor: *mut u8) -> *mut c_void {
    let bytes = if !buf.is_null() && size > 0 {
        unsafe { std::slice::from_raw_parts(buf, size) }.to_vec()
    } else {
        Vec::new()
    };
    // We copied the bytes, so run any non-default destructor cleanly.
    if !destructor.is_null() {
        let d = destructor as usize;
        if d == &DATA_DESTRUCTOR_FREE as *const u8 as usize {
            extern "C" { fn free(p: *mut c_void); }
            if !buf.is_null() { unsafe { free(buf as *mut c_void) }; }
        } else if d == &DATA_DESTRUCTOR_MUNMAP as *const u8 as usize {
            extern "C" { fn munmap(a: *mut c_void, l: usize) -> i32; }
            if !buf.is_null() && size > 0 { unsafe { munmap(buf as *mut c_void, size) }; }
        } else {
            let blk = blocks::copy(destructor);
            if !queue.is_null() {
                submit(canonical(queue), blk, 0, 0, false, false);
            } else {
                blocks::invoke(blk);
                blocks::release(blk);
            }
        }
    }
    make_data_obj(bytes)
}

extern "C" fn dispatch_data_get_size(data: *const c_void) -> usize {
    data_bytes(data).map(|v| v.len()).unwrap_or(0)
}

extern "C" fn dispatch_data_create_map(data: *const c_void, buf_ptr: *mut *const c_void, size_ptr: *mut usize) -> *mut c_void {
    let bytes = data_bytes(data).unwrap_or_default();
    let mapped = make_data_obj(bytes);
    if let Some(arc) = data_reg().lock().unwrap_or_else(|e| e.into_inner()).get(&(mapped as usize)).cloned() {
        if !buf_ptr.is_null() {
            unsafe { *buf_ptr = arc.as_ptr() as *const c_void };
        }
        if !size_ptr.is_null() {
            unsafe { *size_ptr = arc.len() };
        }
    }
    mapped
}

extern "C" fn dispatch_data_create_concat(d1: *const c_void, d2: *const c_void) -> *mut c_void {
    let mut b = data_bytes(d1).unwrap_or_default();
    b.extend_from_slice(&data_bytes(d2).unwrap_or_default());
    make_data_obj(b)
}

extern "C" fn dispatch_data_create_subrange(data: *const c_void, offset: usize, length: usize) -> *mut c_void {
    let b = data_bytes(data).unwrap_or_default();
    let start = offset.min(b.len());
    let end = start.saturating_add(length).min(b.len());
    make_data_obj(b[start..end].to_vec())
}

extern "C" fn dispatch_data_apply(data: *const c_void, applier: *mut u8) -> bool {
    if applier.is_null() {
        return true;
    }
    let Some(arc) = data_reg().lock().unwrap_or_else(|e| e.into_inner()).get(&(data as usize)).cloned() else {
        return true;
    };
    if arc.is_empty() {
        return true;
    }
    let f = blocks::invoke_ptr(applier);
    if f == 0 {
        return true;
    }
    let func: extern "C" fn(*mut u8, *const c_void, usize, *const c_void, usize) -> bool = unsafe { std::mem::transmute(f) };
    func(applier, data, 0, arc.as_ptr() as *const c_void, arc.len())
}

extern "C" fn dispatch_walltime(when: *const i64, delta: i64) -> u64 {
    let base_ns: i128 = if when.is_null() {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as i128)
            .unwrap_or(0)
    } else {
        let sec = unsafe { *when } as i128;
        let nsec = unsafe { *when.add(1) } as i128;
        sec * 1_000_000_000 + nsec
    };
    let target = (base_ns + delta as i128).max(0) as u64;
    // Encode as positive wallclock/monotonic offset from now
    let now_ns = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let diff = target.saturating_sub(now_ns);
    dispatch_time(0, diff as i64)
}

static CANCELLED_BLOCKS: std::sync::OnceLock<Mutex<std::collections::HashSet<usize>>> = std::sync::OnceLock::new();
fn cancelled_blocks() -> &'static Mutex<std::collections::HashSet<usize>> {
    CANCELLED_BLOCKS.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}
pub(crate) fn is_block_cancelled(block: usize) -> bool {
    block != 0 && cancelled_blocks().lock().unwrap_or_else(|e| e.into_inner()).contains(&block)
}
pub(crate) fn forget_cancelled_block(block: usize) {
    if let Some(m) = CANCELLED_BLOCKS.get() {
        m.lock().unwrap_or_else(|e| e.into_inner()).remove(&block);
    }
}

extern "C" fn dispatch_block_create(_flags: usize, block: *const u8) -> *mut u8 {
    blocks::copy(block)
}
extern "C" fn dispatch_block_wait(_block: *mut u8, _timeout: u64) -> isize {
    0
}
extern "C" fn dispatch_queue_get_qos_class(_q: *mut u8, rel_prio: *mut i32) -> u32 {
    if !rel_prio.is_null() {
        unsafe { *rel_prio = 0 };
    }
    0x15 // QOS_CLASS_DEFAULT
}

extern "C" fn dispatch_block_cancel(block: *mut u8) {
    if !block.is_null() {
        cancelled_blocks().lock().unwrap_or_else(|e| e.into_inner()).insert(block as usize);
    }
}

extern "C" fn dispatch_block_testcancel(block: *mut u8) -> isize {
    if is_block_cancelled(block as usize) { 1 } else { 0 }
}

extern "C" fn queue_set_specific(q: *mut c_void, key: *const c_void, ctx: *mut c_void, dtor: usize) {
    if key.is_null() {
        return;
    }
    let Some(queue) = queue_of(canonical(q)) else { return };
    let old = {
        let mut map = queue.specifics.lock().unwrap_or_else(|e| e.into_inner());
        if ctx.is_null() {
            map.remove(&(key as usize))
        } else {
            map.insert(key as usize, (ctx as usize, dtor))
        }
    };
    if let Some((old_val, old_dtor)) = old {
        if old_dtor != 0 {
            let f_addr = crate::rosetta::bridge::ensure_host_callable(old_dtor as u64);
            let f: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(f_addr) };
            f(old_val as *mut c_void);
        }
    }
}

extern "C" fn queue_get_specific(q: *mut c_void, key: *const c_void) -> *mut c_void {
    if key.is_null() {
        return std::ptr::null_mut();
    }
    let Some(queue) = queue_of(canonical(q)) else { return std::ptr::null_mut() };
    queue
        .specifics
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&(key as usize))
        .map(|&(v, _)| v as *mut c_void)
        .unwrap_or(std::ptr::null_mut())
}

extern "C" fn dispatch_get_specific(key: *const c_void) -> *mut c_void {
    if key.is_null() {
        return std::ptr::null_mut();
    }
    let cur = CURRENT.with(|c| c.get());
    let qp = if cur != 0 {
        cur as *mut c_void
    } else if is_main() {
        ensure_main()
    } else {
        return std::ptr::null_mut();
    };
    queue_get_specific(qp, key)
}

extern "C" fn dispatch_apply_f(iterations: usize, queue: *mut c_void, ctx: *mut c_void, work: usize) {
    if iterations == 0 || work == 0 {
        return;
    }
    let f_addr = crate::rosetta::bridge::ensure_host_callable(work as u64);
    let func: extern "C" fn(*mut c_void, usize) = unsafe { std::mem::transmute(f_addr) };
    let qp = if queue.is_null() { global_queue() } else { canonical(queue) };
    let concurrent = queue_of(qp).map(|q| q.concurrent).unwrap_or(false);
    if !concurrent || iterations == 1 {
        let prev = CURRENT.with(|c| {
            let p = c.get();
            c.set(qp as usize);
            p
        });
        for i in 0..iterations {
            func(ctx, i);
        }
        CURRENT.with(|c| c.set(prev));
        return;
    }
    let nthreads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2)
        .clamp(2, 8)
        .min(iterations);
    let next = AtomicUsize::new(0);
    let ctx_addr = ctx as usize;
    let q_id = qp as usize;
    std::thread::scope(|s| {
        for _ in 0..nthreads {
            s.spawn(|| {
                crate::frameworks::tsd::ensure();
                let prev = CURRENT.with(|c| {
                    let p = c.get();
                    c.set(q_id);
                    p
                });
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= iterations {
                        break;
                    }
                    func(ctx_addr as *mut c_void, i);
                }
                CURRENT.with(|c| c.set(prev));
            });
        }
    });
}

extern "C" fn dispatch_apply(iterations: usize, queue: *mut c_void, block: *mut u8) {
    if iterations == 0 || block.is_null() {
        return;
    }
    extern "C" fn run_block_idx(ctx: *mut c_void, idx: usize) {
        let blk = ctx as *mut u8;
        let inv = blocks::invoke_ptr(blk);
        if inv != 0 {
            let f: extern "C" fn(*mut u8, usize) = unsafe { std::mem::transmute(inv) };
            f(blk, idx);
        }
    }
    dispatch_apply_f(iterations, queue, block as *mut c_void, run_block_idx as usize);
}

pub fn resolve(name: &str) -> Option<u64> {
    Some(match name {
        "_dispatch_get_global_queue" => fp(dispatch_get_global_queue as *const ()),
        "_dispatch_queue_create" => fp(queue_create as *const ()),
        "_dispatch_queue_create_with_target$V2" => fp(queue_create_target as *const ()),
        "_dispatch_queue_attr_make_with_qos_class" => fp(queue_attr_qos as *const ()),
        "_dispatch_queue_attr_make_initially_inactive" => fp(queue_attr_inactive as *const ()),
        "_dispatch_queue_attr_make_with_autorelease_frequency" => fp(queue_attr_autorelease as *const ()),
        "_dispatch_queue_get_label" => fp(queue_label as *const ()),
        "_dispatch_queue_get_qos_class" => fp(dispatch_queue_get_qos_class as *const ()),
        "_dispatch_async" => fp(async_b as *const ()),
        "_dispatch_async_f" => fp(async_f as *const ()),
        "_dispatch_sync" => fp(sync_b as *const ()),
        "_dispatch_sync_f" => fp(sync_f as *const ()),
        "_dispatch_barrier_async" => fp(barrier_async as *const ()),
        "_dispatch_barrier_sync" => fp(barrier_sync as *const ()),
        "_dispatch_apply" => fp(dispatch_apply as *const ()),
        "_dispatch_apply_f" => fp(dispatch_apply_f as *const ()),
        "_dispatch_queue_set_specific" => fp(queue_set_specific as *const ()),
        "_dispatch_queue_get_specific" => fp(queue_get_specific as *const ()),
        "_dispatch_get_specific" => fp(dispatch_get_specific as *const ()),
        "_dispatch_after" => fp(dispatch_after as *const ()),
        "_dispatch_after_f" => fp(dispatch_after_f as *const ()),
        "_dispatch_time" => fp(dispatch_time as *const ()),
        "_dispatch_walltime" => fp(dispatch_walltime as *const ()),
        "_dispatch_block_create" => fp(dispatch_block_create as *const ()),
        "_dispatch_block_wait" => fp(dispatch_block_wait as *const ()),
        "_dispatch_block_cancel" => fp(dispatch_block_cancel as *const ()),
        "_dispatch_block_testcancel" => fp(dispatch_block_testcancel as *const ()),
        "_dispatch_once" => fp(once_b as *const ()),
        "_dispatch_once_f" => fp(once_f as *const ()),
        "_dispatch_group_create" => fp(group_create as *const ()),
        "_dispatch_group_enter" => fp(group_enter as *const ()),
        "_dispatch_group_leave" => fp(group_leave as *const ()),
        "_dispatch_group_wait" => fp(group_wait as *const ()),
        "_dispatch_group_notify" => fp(group_notify as *const ()),
        "_dispatch_group_notify_f" => fp(group_notify_f as *const ()),
        "_dispatch_group_async" => fp(group_async as *const ()),
        "_dispatch_group_async_f" => fp(group_async_f as *const ()),
        "_dispatch_semaphore_create" => fp(sem_create as *const ()),
        "_dispatch_semaphore_wait" => fp(sem_wait as *const ()),
        "_dispatch_semaphore_signal" => fp(sem_signal as *const ()),
        "_dispatch_source_create" => fp(source_create as *const ()),
        "_dispatch_source_set_timer" => fp(source_set_timer as *const ()),
        "_dispatch_source_set_event_handler" => fp(source_set_event as *const ()),
        "_dispatch_source_set_event_handler_f" => fp(source_set_event_f as *const ()),
        "_dispatch_source_set_cancel_handler" => fp(source_set_cancel as *const ()),
        "_dispatch_source_set_cancel_handler_f" => fp(source_set_cancel_f as *const ()),
        "_dispatch_source_set_registration_handler" => fp(source_set_reg as *const ()),
        "_dispatch_source_set_registration_handler_f" => fp(source_set_reg_f as *const ()),
        "_dispatch_source_get_handle" => fp(source_get_handle as *const ()),
        "_dispatch_source_get_mask" => fp(source_get_mask as *const ()),
        "_dispatch_source_get_data" => fp(source_get_data as *const ()),
        "_dispatch_source_get_extended_data" => fp(source_get_data as *const ()),
        "_dispatch_source_cancel" => fp(source_cancel as *const ()),
        "_dispatch_source_testcancel" => fp(source_testcancel as *const ()),
        "_dispatch_resume" | "_dispatch_activate" => fp(resume as *const ()),
        "_dispatch_suspend" => fp(suspend as *const ()),
        "_dispatch_retain" => fp(d_retain as *const ()),
        "_dispatch_release" => fp(d_release as *const ()),
        "_dispatch_set_context" => fp(set_context as *const ()),
        "_dispatch_get_context" => fp(get_context as *const ()),
        "_dispatch_set_finalizer_f" => fp(set_finalizer as *const ()),
        "__dispatch_main_q" => &MAIN_SENTINEL as *const u8 as u64,
        "__dispatch_queue_attr_concurrent" => &ATTR_CONCURRENT as *const u8 as u64,
        "__dispatch_source_type_timer" => &SRC_TIMER as *const u8 as u64,
        "__dispatch_source_type_proc" => &SRC_PROC as *const u8 as u64,
        "__dispatch_source_type_mach_recv" => &SRC_MACH as *const u8 as u64,
        "__dispatch_source_type_memorypressure" => &SRC_MEMORYPRESSURE as *const u8 as u64,
        "__dispatch_source_type_read" => &SRC_READ as *const u8 as u64,
        "__dispatch_source_type_write" => &SRC_WRITE as *const u8 as u64,
        "__dispatch_source_type_vnode" => &SRC_VNODE as *const u8 as u64,
        "__dispatch_source_type_signal" => &SRC_SIGNAL as *const u8 as u64,
        "_dispatch_data_create" => fp(dispatch_data_create as *const ()),
        "_dispatch_data_get_size" => fp(dispatch_data_get_size as *const ()),
        "_dispatch_data_create_map" => fp(dispatch_data_create_map as *const ()),
        "_dispatch_data_create_concat" => fp(dispatch_data_create_concat as *const ()),
        "_dispatch_data_create_subrange" => fp(dispatch_data_create_subrange as *const ()),
        "_dispatch_data_apply" => fp(dispatch_data_apply as *const ()),
        "__dispatch_data_empty" => &DATA_EMPTY_SENTINEL as *const u8 as u64,
        "__dispatch_data_destructor_free" => &DATA_DESTRUCTOR_FREE as *const u8 as u64,
        "__dispatch_data_destructor_munmap" => &DATA_DESTRUCTOR_MUNMAP as *const u8 as u64,
        "_dispatch_io_create" => fp(dispatch_io_create as *const ()),
        "_dispatch_io_create_with_path" => fp(dispatch_io_create_with_path as *const ()),
        "_dispatch_io_create_with_io" => fp(dispatch_io_create_with_io as *const ()),
        "_dispatch_io_read" => fp(dispatch_io_read as *const ()),
        "_dispatch_io_write" => fp(dispatch_io_write as *const ()),
        "_dispatch_io_close" => fp(dispatch_io_close as *const ()),
        "_dispatch_io_set_low_water" => fp(dispatch_io_set_low_water as *const ()),
        "_dispatch_io_set_high_water" => fp(dispatch_io_set_high_water as *const ()),
        "_dispatch_io_set_interval" => fp(dispatch_io_set_interval as *const ()),
        "_dispatch_io_barrier" => fp(dispatch_io_barrier as *const ()),
        "_dispatch_io_get_descriptor" => fp(dispatch_io_get_descriptor as *const ()),
        "_dispatch_read" => fp(dispatch_read_fd as *const ()),
        "_dispatch_write" => fp(dispatch_write_fd as *const ()),
        _ => return None,
    })
}

extern "C" {
    #[link_name = "open"]
    fn c_open(path: *const c_char, flags: i32, ...) -> i32;
    fn close(fd: i32) -> i32;
    fn read(fd: i32, buf: *mut c_void, n: usize) -> isize;
    fn pread(fd: i32, buf: *mut c_void, n: usize, off: i64) -> isize;
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn pwrite(fd: i32, buf: *const c_void, n: usize, off: i64) -> isize;
}

fn invoke_io_cleanup(blk: usize, err: i32) {
    if blk == 0 {
        return;
    }
    unsafe {
        let invoke = *((blk as *const u64).add(2));
        if invoke != 0 {
            let invoke = crate::rosetta::bridge::ensure_host_callable(invoke);
            let f: unsafe extern "C" fn(u64, i32) = std::mem::transmute(invoke);
            f(blk as u64, err);
        }
        blocks::release(blk as *mut u8);
    }
}

fn invoke_io_handler(blk: usize, done: bool, data: *mut c_void, err: i32) {
    if blk == 0 {
        return;
    }
    unsafe {
        let invoke = *((blk as *const u64).add(2));
        if invoke != 0 {
            let invoke = crate::rosetta::bridge::ensure_host_callable(invoke);
            let f: unsafe extern "C" fn(u64, u8, *mut c_void, i32) = std::mem::transmute(invoke);
            f(blk as u64, done as u8, data, err);
        }
    }
}

extern "C" fn dispatch_io_create(kind: u64, fd: i32, queue: *mut c_void, cleanup: *mut u8) -> *mut c_void {
    let qp = if queue.is_null() { global_queue() } else { canonical(queue) };
    retain(qp);
    let cb = if cleanup.is_null() { 0 } else { blocks::copy(cleanup) as usize };
    leak(Kind::Io(IoChannel {
        fd: Mutex::new(fd),
        kind,
        owns_fd: false,
        closed: AtomicBool::new(false),
        cleanup_q: qp as usize,
        cleanup_blk: Mutex::new(cb),
        low_water: AtomicUsize::new(1),
        high_water: AtomicUsize::new(usize::MAX),
    })) as *mut c_void
}

extern "C" fn dispatch_io_create_with_path(
    kind: u64,
    path: *const c_char,
    oflag: i32,
    mode: u32,
    queue: *mut c_void,
    cleanup: *mut u8,
) -> *mut c_void {
    if path.is_null() {
        return std::ptr::null_mut();
    }
    // Map Darwin open flags (O_CREAT=0x200, O_TRUNC=0x400, O_EXCL=0x800, O_NONBLOCK=0x4, O_APPEND=0x8) to Linux
    let mut lf = oflag & 3;
    if oflag & 0x0008 != 0 { lf |= 0x0400; } // O_APPEND
    if oflag & 0x0004 != 0 { lf |= 0x0800; } // O_NONBLOCK
    if oflag & 0x0200 != 0 { lf |= 0x0040; } // O_CREAT
    if oflag & 0x0400 != 0 { lf |= 0x0200; } // O_TRUNC
    if oflag & 0x0800 != 0 { lf |= 0x0080; } // O_EXCL
    let fd = unsafe { c_open(path, lf, mode) };
    if fd < 0 {
        return std::ptr::null_mut();
    }
    let qp = if queue.is_null() { global_queue() } else { canonical(queue) };
    retain(qp);
    let cb = if cleanup.is_null() { 0 } else { blocks::copy(cleanup) as usize };
    leak(Kind::Io(IoChannel {
        fd: Mutex::new(fd),
        kind,
        owns_fd: true,
        closed: AtomicBool::new(false),
        cleanup_q: qp as usize,
        cleanup_blk: Mutex::new(cb),
        low_water: AtomicUsize::new(1),
        high_water: AtomicUsize::new(usize::MAX),
    })) as *mut c_void
}

extern "C" fn dispatch_io_create_with_io(
    kind: u64,
    other: *mut c_void,
    queue: *mut c_void,
    cleanup: *mut u8,
) -> *mut c_void {
    let fd = if let Some(Kind::Io(ch)) = obj(other).map(|o| &o.kind) {
        *ch.fd.lock().unwrap_or_else(|e| e.into_inner())
    } else {
        -1
    };
    dispatch_io_create(kind, fd, queue, cleanup)
}

extern "C" fn dispatch_io_get_descriptor(channel: *mut c_void) -> i32 {
    if let Some(Kind::Io(ch)) = obj(channel).map(|o| &o.kind) {
        *ch.fd.lock().unwrap_or_else(|e| e.into_inner())
    } else {
        -1
    }
}

extern "C" fn dispatch_io_set_low_water(channel: *mut c_void, low: usize) {
    if let Some(Kind::Io(ch)) = obj(channel).map(|o| &o.kind) {
        ch.low_water.store(low, Ordering::Relaxed);
    }
}

extern "C" fn dispatch_io_set_high_water(channel: *mut c_void, high: usize) {
    if let Some(Kind::Io(ch)) = obj(channel).map(|o| &o.kind) {
        ch.high_water.store(high, Ordering::Relaxed);
    }
}

extern "C" fn dispatch_io_set_interval(_channel: *mut c_void, _interval: u64, _flags: u64) {}

extern "C" fn dispatch_io_barrier(channel: *mut c_void, block: *mut u8) {
    if block.is_null() {
        return;
    }
    let q = if let Some(Kind::Io(ch)) = obj(channel).map(|o| &o.kind) {
        ch.cleanup_q as *mut c_void
    } else {
        std::ptr::null_mut()
    };
    async_b(q, block);
}

struct IoCleanupCtx {
    blk: usize,
    err: i32,
}
extern "C" fn io_cleanup_trampoline(raw: *mut c_void) {
    let c = unsafe { Box::from_raw(raw as *mut IoCleanupCtx) };
    invoke_io_cleanup(c.blk, c.err);
}

extern "C" fn dispatch_io_close(channel: *mut c_void, _flags: u64) {
    let Some(Kind::Io(ch)) = obj(channel).map(|o| &o.kind) else { return };
    if ch.closed.swap(true, Ordering::AcqRel) {
        return;
    }
    let fd = {
        let mut g = ch.fd.lock().unwrap_or_else(|e| e.into_inner());
        let f = *g;
        *g = -1;
        f
    };
    if ch.owns_fd && fd >= 0 {
        unsafe { close(fd) };
    }
    let blk = {
        let mut g = ch.cleanup_blk.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *g)
    };
    if blk != 0 {
        let ctx = Box::into_raw(Box::new(IoCleanupCtx { blk, err: 0 })) as *mut c_void;
        async_f(ch.cleanup_q as *mut c_void, ctx, io_cleanup_trampoline as usize);
    }
}

struct IoHandlerCtx {
    blk: usize,
    done: bool,
    data: usize,
    err: i32,
    release_blk: bool,
}
extern "C" fn io_handler_trampoline(raw: *mut c_void) {
    let c = unsafe { Box::from_raw(raw as *mut IoHandlerCtx) };
    invoke_io_handler(c.blk, c.done, c.data as *mut c_void, c.err);
    if c.release_blk && c.blk != 0 {
        blocks::release(c.blk as *mut u8);
    }
}

extern "C" fn dispatch_io_read(
    channel: *mut c_void,
    offset: i64,
    length: usize,
    queue: *mut c_void,
    handler: *mut u8,
) {
    if handler.is_null() {
        return;
    }
    let blk = blocks::copy(handler) as usize;
    let (fd, is_random) = if let Some(Kind::Io(ch)) = obj(channel).map(|o| &o.kind) {
        (*ch.fd.lock().unwrap_or_else(|e| e.into_inner()), ch.kind == 1)
    } else {
        (-1, false)
    };
    let q_addr = queue as usize;
    std::thread::spawn(move || {
        if fd < 0 {
            let empty = &DATA_EMPTY_SENTINEL as *const u8 as usize;
            let ctx = Box::into_raw(Box::new(IoHandlerCtx { blk, done: true, data: empty, err: 9, release_blk: true })) as *mut c_void;
            async_f(q_addr as *mut c_void, ctx, io_handler_trampoline as usize);
            return;
        }
        let max_len = length.min(16 * 1024 * 1024);
        let mut out = Vec::new();
        let mut buf = vec![0u8; max_len.min(65536).max(1)];
        let mut cur_off = offset;
        let mut err = 0i32;
        while out.len() < max_len {
            let want = (max_len - out.len()).min(buf.len());
            let n = unsafe {
                if is_random {
                    pread(fd, buf.as_mut_ptr() as *mut c_void, want, cur_off)
                } else {
                    read(fd, buf.as_mut_ptr() as *mut c_void, want)
                }
            };
            if n < 0 {
                err = super::abi::linux_errno();
                break;
            }
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n as usize]);
            cur_off += n as i64;
            if !is_random {
                break;
            }
        }
        let data = if out.is_empty() {
            &DATA_EMPTY_SENTINEL as *const u8 as usize
        } else {
            dispatch_data_create(out.as_ptr(), out.len(), std::ptr::null_mut(), std::ptr::null_mut()) as usize
        };
        let ctx = Box::into_raw(Box::new(IoHandlerCtx { blk, done: true, data, err, release_blk: true })) as *mut c_void;
        async_f(q_addr as *mut c_void, ctx, io_handler_trampoline as usize);
    });
}

extern "C" fn dispatch_io_write(
    channel: *mut c_void,
    offset: i64,
    data: *mut c_void,
    queue: *mut c_void,
    handler: *mut u8,
) {
    let blk = if handler.is_null() { 0 } else { blocks::copy(handler) as usize };
    let bytes = data_bytes(data).unwrap_or_default();
    let (fd, is_random) = if let Some(Kind::Io(ch)) = obj(channel).map(|o| &o.kind) {
        (*ch.fd.lock().unwrap_or_else(|e| e.into_inner()), ch.kind == 1)
    } else {
        (-1, false)
    };
    let q_addr = queue as usize;
    std::thread::spawn(move || {
        let mut err = 0i32;
        let mut written = 0usize;
        if fd < 0 {
            err = 9;
        } else {
            let mut cur_off = offset;
            while written < bytes.len() {
                let n = unsafe {
                    if is_random {
                        pwrite(fd, bytes[written..].as_ptr() as *const c_void, bytes.len() - written, cur_off)
                    } else {
                        write(fd, bytes[written..].as_ptr() as *const c_void, bytes.len() - written)
                    }
                };
                if n < 0 {
                    err = super::abi::linux_errno();
                    break;
                }
                if n == 0 {
                    break;
                }
                written += n as usize;
                cur_off += n as i64;
            }
        }
        if blk != 0 {
            let rem = if written < bytes.len() {
                dispatch_data_create(bytes[written..].as_ptr(), bytes.len() - written, std::ptr::null_mut(), std::ptr::null_mut()) as usize
            } else {
                0
            };
            let ctx = Box::into_raw(Box::new(IoHandlerCtx { blk, done: true, data: rem, err, release_blk: true })) as *mut c_void;
            async_f(q_addr as *mut c_void, ctx, io_handler_trampoline as usize);
        }
    });
}

extern "C" fn dispatch_read_fd(fd: i32, length: usize, queue: *mut c_void, handler: *mut u8) {
    if handler.is_null() { return; }
    let blk = blocks::copy(handler) as usize;
    let q_addr = queue as usize;
    std::thread::spawn(move || {
        let max_len = length.min(16 * 1024 * 1024);
        let mut buf = vec![0u8; max_len.max(1)];
        let n = unsafe { read(fd, buf.as_mut_ptr() as *mut c_void, max_len) };
        let (data, err) = if n < 0 {
            (&DATA_EMPTY_SENTINEL as *const u8 as usize, super::abi::linux_errno())
        } else if n == 0 {
            (&DATA_EMPTY_SENTINEL as *const u8 as usize, 0)
        } else {
            (dispatch_data_create(buf.as_ptr(), n as usize, std::ptr::null_mut(), std::ptr::null_mut()) as usize, 0)
        };
        struct SimpleIo { blk: usize, data: usize, err: i32 }
        extern "C" fn run_simple(raw: *mut c_void) {
            let s = unsafe { Box::from_raw(raw as *mut SimpleIo) };
            unsafe {
                let invoke = *((s.blk as *const u64).add(2));
                if invoke != 0 {
                    let invoke = crate::rosetta::bridge::ensure_host_callable(invoke);
                    let f: unsafe extern "C" fn(u64, *mut c_void, i32) = std::mem::transmute(invoke);
                    f(s.blk as u64, s.data as *mut c_void, s.err);
                }
                blocks::release(s.blk as *mut u8);
            }
        }
        let ctx = Box::into_raw(Box::new(SimpleIo { blk, data, err })) as *mut c_void;
        async_f(q_addr as *mut c_void, ctx, run_simple as usize);
    });
}

extern "C" fn dispatch_write_fd(fd: i32, data: *mut c_void, queue: *mut c_void, handler: *mut u8) {
    let blk = if handler.is_null() { 0 } else { blocks::copy(handler) as usize };
    let bytes = data_bytes(data).unwrap_or_default();
    let q_addr = queue as usize;
    std::thread::spawn(move || {
        let mut written = 0usize;
        let mut err = 0i32;
        while written < bytes.len() {
            let n = unsafe { write(fd, bytes[written..].as_ptr() as *const c_void, bytes.len() - written) };
            if n <= 0 {
                err = if n < 0 { super::abi::linux_errno() } else { 0 };
                break;
            }
            written += n as usize;
        }
        if blk != 0 {
            let rem = if written < bytes.len() {
                dispatch_data_create(bytes[written..].as_ptr(), bytes.len() - written, std::ptr::null_mut(), std::ptr::null_mut()) as usize
            } else {
                0
            };
            struct SimpleIo { blk: usize, data: usize, err: i32 }
            extern "C" fn run_simple(raw: *mut c_void) {
                let s = unsafe { Box::from_raw(raw as *mut SimpleIo) };
                unsafe {
                    let invoke = *((s.blk as *const u64).add(2));
                    if invoke != 0 {
                        let invoke = crate::rosetta::bridge::ensure_host_callable(invoke);
                        let f: unsafe extern "C" fn(u64, *mut c_void, i32) = std::mem::transmute(invoke);
                        f(s.blk as u64, s.data as *mut c_void, s.err);
                    }
                    blocks::release(s.blk as *mut u8);
                }
            }
            let ctx = Box::into_raw(Box::new(SimpleIo { blk, data: rem, err })) as *mut c_void;
            async_f(q_addr as *mut c_void, ctx, run_simple as usize);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" fn add_one(p: *mut c_void) {
        unsafe { *(p as *mut i32) += 1 };
    }

    #[test]
    fn main_queue_work_waits_for_the_caller_to_return() {
        static RAN: AtomicUsize = AtomicUsize::new(0);
        drain_main_queue();
        run_on_main(|| {
            RAN.fetch_add(1, Ordering::SeqCst);
            run_on_main(|| {
                RAN.fetch_add(10, Ordering::SeqCst);
            });
            assert_eq!(RAN.load(Ordering::SeqCst), 1, "not inside another job either");
        });
        assert_eq!(RAN.load(Ordering::SeqCst), 0);
        assert!(has_main_queue_jobs());
        drain_main_queue();
        assert_eq!(RAN.load(Ordering::SeqCst), 11);
    }

    #[test]
    fn once_and_async() {
        let mut pred = 0usize;
        let mut n = 0i32;
        once_f(&mut pred, &mut n as *mut i32 as *mut c_void, add_one as usize);
        once_f(&mut pred, &mut n as *mut i32 as *mut c_void, add_one as usize);
        assert_eq!(n, 1);
        assert_eq!(pred, usize::MAX);
        let q = dispatch_get_global_queue(0, 0);
        let mut m = 0i32;
        sync_f(q, &mut m as *mut i32 as *mut c_void, add_one as usize);
        assert_eq!(m, 1);
    }

    #[test]
    fn release_queue_with_inflight_jobs_does_not_uaf() {
        use std::sync::atomic::AtomicUsize;
        static DONE: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn slow_inc(p: *mut c_void) {
            std::thread::sleep(Duration::from_millis(2));
            let label = queue_label(p);
            assert!(!label.is_null());
            DONE.fetch_add(1, Ordering::AcqRel);
        }
        DONE.store(0, Ordering::Release);
        for _ in 0..32 {
            let q = queue_create(c"com.microsoft.teams.ephemeral".as_ptr(), std::ptr::null());
            async_f(q, q, slow_inc as usize);
            // Release caller's reference immediately while worker thread is executing slow_inc.
            d_release(q);
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while DONE.load(Ordering::Acquire) < 32 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(DONE.load(Ordering::Acquire), 32);
    }

    #[test]
    fn cancelled_source_does_not_fire_queued_event() {
        use std::sync::atomic::AtomicUsize;
        static FIRED: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn on_fire(_ctx: *mut c_void) {
            FIRED.fetch_add(1, Ordering::AcqRel);
        }
        FIRED.store(0, Ordering::Release);
        let q = queue_create(c"com.obuntu.test.cancel".as_ptr(), std::ptr::null());
        suspend(q);
        let src = source_create(&SRC_TIMER as *const u8, 0, 0, q);
        source_set_event_f(src, on_fire as usize);
        source_set_timer(src, 0, u64::MAX, 0);
        resume(src);
        std::thread::sleep(Duration::from_millis(30));
        source_cancel(src);
        resume(q);
        let mut marker = 0i32;
        sync_f(q, &mut marker as *mut i32 as *mut c_void, add_one as usize);
        assert_eq!(marker, 1);
        assert_eq!(FIRED.load(Ordering::Acquire), 0, "cancelled timer source must not fire queued event");
        d_release(src);
        d_release(q);
    }

    #[test]
    fn dispatch_block_cancel_suppresses_queued_block() {
        let b = 0x1234_5678usize as *mut u8;
        assert_eq!(dispatch_block_testcancel(b), 0);
        dispatch_block_cancel(b);
        assert_eq!(dispatch_block_testcancel(b), 1);
        forget_cancelled_block(b as usize);
        assert_eq!(dispatch_block_testcancel(b), 0);
    }

    #[test]
    fn queue_specific_and_apply_f() {
        let q = queue_create(c"com.obuntu.test.spec".as_ptr(), std::ptr::null());
        let key: usize = 0xCAFE;
        let val: usize = 0xBEEF;
        queue_set_specific(q, key as *const c_void, val as *mut c_void, 0);
        assert_eq!(queue_get_specific(q, key as *const c_void) as usize, val);

        let sum = AtomicUsize::new(0);
        extern "C" fn add_idx(ctx: *mut c_void, idx: usize) {
            let a = unsafe { &*(ctx as *const AtomicUsize) };
            a.fetch_add(idx + 1, Ordering::Relaxed);
        }
        dispatch_apply_f(16, dispatch_get_global_queue(0, 0), &sum as *const AtomicUsize as *mut c_void, add_idx as usize);
        assert_eq!(sum.load(Ordering::Acquire), 16 * 17 / 2);
        d_release(q);
    }
}
