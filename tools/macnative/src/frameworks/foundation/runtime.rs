//! Threads, locks, operations, the run loop, timers, notifications, exceptions and pools.

use super::super::corefoundation::cf::{self, bridge};
use super::super::objc;
use super::support::*;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::Duration;

pub fn register() {
    reg_pool();
    reg_thread();
    reg_locks();
    reg_ops();
    reg_runloop();
    reg_timer();
    reg_note();
    reg_exception();
}

struct PoolSlot { token: u64 }
static POOLS: LazyLock<Mutex<HashMap<u64, PoolSlot>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn reg_pool() {
    let _ = Class::new("NSAutoreleasePool", "NSObject")
        .meta("alloc", pool_alloc as *const (), "@@:")
        .inst("init", pool_init as *const (), "@@:")
        .inst("drain", pool_drain as *const (), "v@:")
        .inst("dealloc", pool_dealloc as *const (), "v@:");
}

unsafe extern "C" fn pool_alloc(cls: u64, _: u64) -> u64 {
    // `allocWithZone:` is still NSObject's, so this does not recurse into `pool_alloc`.
    objc::msg_send(cls, "allocWithZone:", &[0])
}

// The pool class overrides alloc, so calling alloc would recurse. Use NSObject's alloc IMP via a fresh class size.
unsafe extern "C" fn pool_init(this: u64, _: u64) -> u64 {
    let token = objc::pool_push_token();
    POOLS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, PoolSlot { token });
    this
}
fn take_pool(this: u64) -> Option<u64> {
    POOLS.lock().unwrap_or_else(|e| e.into_inner()).remove(&this).map(|s| s.token)
}
unsafe extern "C" fn pool_drain(this: u64, _: u64) {
    if let Some(token) = take_pool(this) {
        objc::pool_pop_token(token);
    }
    objc::msg_send(this, "release", &[]);
}
unsafe extern "C" fn pool_dealloc(this: u64, _: u64) {
    if let Some(token) = take_pool(this) {
        objc::pool_pop_token(token);
    }
    objc::call_super_dealloc(this, pool_dealloc as *const ());
}

fn reg_thread() {
    let _ = Class::new("NSThread", "NSObject")
        .meta("currentThread", thr_current as *const (), "@@:")
        .meta("mainThread", thr_main as *const (), "@@:")
        .meta("isMainThread", thr_is_main_c as *const (), "B@:")
        .meta("isMultiThreaded", thr_yes as *const (), "B@:")
        .meta("threadPriority", thr_prio as *const (), "d@:")
        .meta("setThreadPriority:", thr_set_prio as *const (), "B@:d")
        .meta("sleepForTimeInterval:", thr_sleep as *const (), "v@:d")
        .meta("detachNewThreadSelector:toTarget:withObject:", thr_detach as *const (), "v@:@@@")
        .inst("isMainThread", thr_is_main as *const (), "B@:")
        .inst("name", thr_name as *const (), "@@:")
        .inst("setName:", thr_set_name as *const (), "v@:@")
        .inst("threadDictionary", thr_dict as *const (), "@@:")
        .inst("isExecuting", thr_yes as *const (), "B@:")
        .inst("isFinished", thr_no as *const (), "B@:")
        .inst("isCancelled", thr_no as *const (), "B@:")
        .inst("threadPriority", thr_prio as *const (), "d@:")
        .inst("setThreadPriority:", thr_set_prio as *const (), "v@:d")
        .inst("qualityOfService", thr_qos as *const (), "q@:")
        .inst("setQualityOfService:", thr_set_qos as *const (), "v@:q");
}

extern "C" fn thr_prio(_: u64, _: u64) -> f64 { 0.5 }
extern "C" fn thr_set_prio(_: u64, _: u64, _: f64) -> u64 { 1 }
extern "C" fn thr_qos(_: u64, _: u64) -> i64 { 0x21 }
extern "C" fn thr_set_qos(_: u64, _: u64, _: i64) {}

struct Thr {
    name: String,
    dict: u64,
    main: bool,
}
thread_local! {
    static CURRENT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
static THREADS: LazyLock<Mutex<HashMap<u64, Thr>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static MAIN_THREAD: OnceLock<u64> = OnceLock::new();

fn is_os_main_thread() -> bool {
    if crate::frameworks::dispatch::on_main_thread() {
        return true;
    }
    extern "C" {
        fn getpid() -> i32;
        fn syscall(num: i64, ...) -> i64;
    }
    const SYS_GETTID: i64 = 186;
    unsafe { syscall(SYS_GETTID) as i32 == getpid() }
}

fn make_thread(main: bool) -> u64 {
    let obj = unsafe { objc::msg_send(class("NSThread"), "new", &[]) };
    let dict = bridge::dict_new(true) as u64;
    THREADS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, Thr { name: String::new(), dict, main });
    obj
}
unsafe extern "C" fn thr_current(_c: u64, _: u64) -> u64 {
    CURRENT.with(|c| {
        if c.get() == 0 {
            let main = is_os_main_thread();
            let obj = if main {
                *MAIN_THREAD.get_or_init(|| make_thread(true))
            } else {
                make_thread(false)
            };
            c.set(obj);
        }
        c.get()
    })
}
unsafe extern "C" fn thr_main(_c: u64, _: u64) -> u64 {
    *MAIN_THREAD.get_or_init(|| make_thread(true))
}
unsafe extern "C" fn thr_is_main_c(_c: u64, _: u64) -> u64 {
    yes(is_os_main_thread())
}
unsafe extern "C" fn thr_is_main(this: u64, _: u64) -> u64 {
    yes(THREADS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.main).unwrap_or(false))
}
unsafe extern "C" fn thr_sleep(_c: u64, _: u64, secs: f64) {
    if secs > 0.0 {
        std::thread::sleep(Duration::from_secs_f64(secs));
    }
}
unsafe extern "C" fn thr_detach(_c: u64, _: u64, sel: u64, target: u64, obj: u64) {
    let name = cstr(sel);
    std::thread::spawn(move || { crate::frameworks::tsd::ensure();
        let _ = objc::msg_send(target, &name, &[obj]);
    });
}
unsafe extern "C" fn thr_name(this: u64, _: u64) -> u64 {
    let n = THREADS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.name.clone()).unwrap_or_default();
    ns(&n)
}
unsafe extern "C" fn thr_set_name(this: u64, _: u64, name: u64) {
    if let Some(t) = THREADS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) {
        t.name = text(name);
    }
}
unsafe extern "C" fn thr_dict(this: u64, _: u64) -> u64 {
    THREADS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.dict).unwrap_or(0)
}
unsafe extern "C" fn thr_yes(_t: u64, _: u64) -> u64 { 1 }
unsafe extern "C" fn thr_no(_t: u64, _: u64) -> u64 { 0 }

fn reg_locks() {
    let _ = Class::new("NSLock", "NSObject")
        .inst("init", lock_init as *const (), "@@:")
        .inst("lock", lock_lock as *const (), "v@:")
        .inst("unlock", lock_unlock as *const (), "v@:")
        .inst("tryLock", lock_try as *const (), "B@:")
        .inst("name", lock_name as *const (), "@@:")
        .inst("setName:", lock_set_name as *const (), "v@:@")
        .inst("dealloc", lock_dealloc as *const (), "v@:");
    let _ = Class::new("NSRecursiveLock", "NSObject")
        .inst("init", rlock_init as *const (), "@@:")
        .inst("lock", lock_lock as *const (), "v@:")
        .inst("unlock", lock_unlock as *const (), "v@:")
        .inst("tryLock", lock_try as *const (), "B@:")
        .inst("name", lock_name as *const (), "@@:")
        .inst("setName:", lock_set_name as *const (), "v@:@")
        .inst("dealloc", lock_dealloc as *const (), "v@:");
    let _ = Class::new("NSCondition", "NSObject")
        .inst("init", cond_init as *const (), "@@:")
        .inst("lock", lock_lock as *const (), "v@:")
        .inst("unlock", lock_unlock as *const (), "v@:")
        .inst("wait", cond_wait as *const (), "v@:")
        .inst("signal", cond_signal as *const (), "v@:")
        .inst("broadcast", cond_broadcast as *const (), "v@:")
        .inst("name", lock_name as *const (), "@@:")
        .inst("setName:", lock_set_name as *const (), "v@:@")
        .inst("dealloc", lock_dealloc as *const (), "v@:");
    let _ = Class::new("NSConditionLock", "NSLock")
        .inst("initWithCondition:", lock_init as *const (), "@@:q")
        .inst("lock", lock_lock as *const (), "v@:")
        .inst("unlock", lock_unlock as *const (), "v@:")
        .inst("unlockWithCondition:", lock_unlock as *const (), "v@:q")
        .inst("condition", cond_zero as *const (), "q@:");
}

struct LockSlot {
    mutex: *mut libc_mutex,
    cond: *mut libc_mutex,
    name: String,
    kind: u8,
}
unsafe impl Send for LockSlot {}
const KIND_LOCK: u8 = 1;
const KIND_RECUR: u8 = 2;
const KIND_COND: u8 = 3;
static LOCKS: LazyLock<Mutex<HashMap<u64, LockSlot>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

#[repr(C)]
struct libc_mutex {
    opaque: [u8; 64],
}

extern "C" {
    fn pthread_mutex_init(m: *mut libc_mutex, a: *const u8) -> i32;
    fn pthread_mutex_destroy(m: *mut libc_mutex) -> i32;
    fn pthread_mutex_lock(m: *mut libc_mutex) -> i32;
    fn pthread_mutex_unlock(m: *mut libc_mutex) -> i32;
    fn pthread_mutex_trylock(m: *mut libc_mutex) -> i32;
    fn pthread_mutexattr_init(a: *mut u8) -> i32;
    fn pthread_mutexattr_settype(a: *mut u8, t: i32) -> i32;
    fn pthread_mutexattr_destroy(a: *mut u8) -> i32;
    fn pthread_cond_init(c: *mut libc_mutex, a: *const u8) -> i32;
    fn pthread_cond_destroy(c: *mut libc_mutex) -> i32;
    fn pthread_cond_wait(c: *mut libc_mutex, m: *mut libc_mutex) -> i32;
    fn pthread_cond_signal(c: *mut libc_mutex) -> i32;
    fn pthread_cond_broadcast(c: *mut libc_mutex) -> i32;
    fn malloc(n: usize) -> *mut u8;
    fn free(p: *mut u8);
}

fn new_mutex(recursive: bool) -> *mut libc_mutex {
    unsafe {
        let m = malloc(std::mem::size_of::<libc_mutex>()) as *mut libc_mutex;
        if recursive {
            let mut attr = [0u8; 64];
            pthread_mutexattr_init(attr.as_mut_ptr());
            pthread_mutexattr_settype(attr.as_mut_ptr(), 1);
            pthread_mutex_init(m, attr.as_ptr());
            pthread_mutexattr_destroy(attr.as_mut_ptr());
        } else {
            pthread_mutex_init(m, std::ptr::null());
        }
        m
    }
}
fn new_cond() -> *mut libc_mutex {
    unsafe {
        let c = malloc(std::mem::size_of::<libc_mutex>()) as *mut libc_mutex;
        pthread_cond_init(c, std::ptr::null());
        c
    }
}
unsafe extern "C" fn lock_init(this: u64, _: u64) -> u64 {
    LOCKS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, LockSlot { mutex: new_mutex(false), cond: std::ptr::null_mut(), name: String::new(), kind: KIND_LOCK });
    this
}
unsafe extern "C" fn rlock_init(this: u64, _: u64) -> u64 {
    LOCKS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, LockSlot { mutex: new_mutex(true), cond: std::ptr::null_mut(), name: String::new(), kind: KIND_RECUR });
    this
}
unsafe extern "C" fn cond_init(this: u64, _: u64) -> u64 {
    LOCKS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, LockSlot { mutex: new_mutex(false), cond: new_cond(), name: String::new(), kind: KIND_COND });
    this
}
fn with_lock<T>(this: u64, f: impl FnOnce(&LockSlot) -> T) -> Option<T> {
    let g = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    g.get(&this).map(f)
}
unsafe extern "C" fn lock_lock(this: u64, _: u64) {
    if let Some(m) = with_lock(this, |s| s.mutex) {
        pthread_mutex_lock(m);
    }
}
unsafe extern "C" fn lock_unlock(this: u64, _: u64) {
    if let Some(m) = with_lock(this, |s| s.mutex) {
        pthread_mutex_unlock(m);
    }
}
unsafe extern "C" fn lock_try(this: u64, _: u64) -> u64 {
    let m = with_lock(this, |s| s.mutex);
    yes(m.is_some_and(|m| unsafe { pthread_mutex_trylock(m) == 0 }))
}
unsafe extern "C" fn lock_name(this: u64, _: u64) -> u64 {
    ns(&with_lock(this, |s| s.name.clone()).unwrap_or_default())
}
unsafe extern "C" fn lock_set_name(this: u64, _: u64, name: u64) {
    if let Some(s) = LOCKS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) {
        s.name = text(name);
    }
}
unsafe extern "C" fn lock_dealloc(this: u64, _: u64) {
    if let Some(s) = LOCKS.lock().unwrap_or_else(|e| e.into_inner()).remove(&this) {
        pthread_mutex_destroy(s.mutex);
        free(s.mutex as *mut u8);
        if !s.cond.is_null() {
            pthread_cond_destroy(s.cond);
            free(s.cond as *mut u8);
        }
    }
    objc::call_super_dealloc(this, lock_dealloc as *const ());
}
unsafe extern "C" fn cond_wait(this: u64, _: u64) {
    if let Some((c, m)) = with_lock(this, |s| (s.cond, s.mutex)) {
        if !c.is_null() {
            pthread_cond_wait(c, m);
        }
    }
}
unsafe extern "C" fn cond_signal(this: u64, _: u64) {
    if let Some(c) = with_lock(this, |s| s.cond) {
        if !c.is_null() {
            pthread_cond_signal(c);
        }
    }
}
unsafe extern "C" fn cond_broadcast(this: u64, _: u64) {
    if let Some(c) = with_lock(this, |s| s.cond) {
        if !c.is_null() {
            pthread_cond_broadcast(c);
        }
    }
}
unsafe extern "C" fn cond_zero(_t: u64, _: u64) -> u64 { 0 }

fn reg_ops() {
    let _ = Class::new("NSOperation", "NSObject")
        .inst("start", op_start as *const (), "v@:")
        .inst("main", op_main as *const (), "v@:")
        .inst("isFinished", op_finished as *const (), "B@:")
        .inst("isExecuting", op_exec as *const (), "B@:")
        .inst("isCancelled", op_cancel_get as *const (), "B@:")
        .inst("isReady", op_ready as *const (), "B@:")
        .inst("isAsynchronous", op_no as *const (), "B@:")
        .inst("isConcurrent", op_no as *const (), "B@:")
        .inst("cancel", op_cancel as *const (), "v@:")
        .inst("addDependency:", op_dep as *const (), "v@:@")
        .inst("removeDependency:", op_rem_dep as *const (), "v@:@")
        .inst("dependencies", op_deps as *const (), "@@:")
        .inst("waitUntilFinished", op_wait as *const (), "v@:")
        .inst("setQualityOfService:", op_set_qos as *const (), "v@:q")
        .inst("qualityOfService", op_qos as *const (), "q@:")
        .inst("setQueuePriority:", op_set_prio as *const (), "v@:q")
        .inst("queuePriority", op_prio as *const (), "q@:")
        .inst("setName:", op_set_name as *const (), "v@:@")
        .inst("name", op_name as *const (), "@@:")
        .inst("setCompletionBlock:", op_set_comp as *const (), "v@:@?")
        .inst("completionBlock", op_comp as *const (), "@?@:");
    let _ = Class::new("NSBlockOperation", "NSOperation")
        .meta("blockOperationWithBlock:", block_op as *const (), "@@:@")
        .inst("addExecutionBlock:", block_add as *const (), "v@:@");
    let _ = Class::new("NSOperationQueue", "NSObject")
        .meta("mainQueue", q_main as *const (), "@@:")
        .meta("currentQueue", q_main as *const (), "@@:")
        .inst("addOperation:", q_add as *const (), "v@:@")
        .inst("addOperations:waitUntilFinished:", q_add_ops as *const (), "v@:@B")
        .inst("addOperationWithBlock:", q_add_block as *const (), "v@:@")
        .inst("addBarrierBlock:", q_add_block as *const (), "v@:@")
        .inst("operationCount", q_count as *const (), "Q@:")
        .inst("waitUntilAllOperationsAreFinished", q_wait as *const (), "v@:")
        .inst("setMaxConcurrentOperationCount:", q_set_max as *const (), "v@:q")
        .inst("maxConcurrentOperationCount", q_max as *const (), "q@:")
        .inst("setSuspended:", q_suspend as *const (), "v@:B")
        .inst("isSuspended", q_is_sus as *const (), "B@:")
        .inst("setName:", q_set_name as *const (), "v@:@")
        .inst("name", q_name as *const (), "@@:")
        .inst("setQualityOfService:", q_set_qos as *const (), "v@:q")
        .inst("qualityOfService", q_qos as *const (), "q@:")
        .inst("setUnderlyingQueue:", q_set_uq as *const (), "v@:@")
        .inst("underlyingQueue", q_uq as *const (), "@@:")
        .inst("cancelAllOperations", q_cancel_all as *const (), "v@:")
        .inst("operations", q_ops as *const (), "@@:");
}

struct OpSlot {
    blocks: Vec<u64>,
    deps: Vec<u64>,
    done: bool,
    running: bool,
    cancelled: bool,
    qos: i64,
    prio: i64,
    name: u64,
    completion: u64,
}
impl Default for OpSlot {
    fn default() -> Self {
        Self { blocks: Vec::new(), deps: Vec::new(), done: false, running: false, cancelled: false, qos: -1, prio: 0, name: 0, completion: 0 }
    }
}
static OPS: LazyLock<Mutex<HashMap<u64, OpSlot>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
struct QueueSlot {
    pending: Vec<u64>,
    max: i64,
    suspended: bool,
    name: u64,
    qos: i64,
    underlying: u64,
}
static QUEUES: LazyLock<Mutex<HashMap<u64, QueueSlot>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn run_op(op: u64) {
    {
        let mut g = OPS.lock().unwrap_or_else(|e| e.into_inner());
        let s = g.entry(op).or_default();
        if s.cancelled {
            s.done = true;
            return;
        }
        s.running = true;
    }
    let blocks = OPS.lock().unwrap_or_else(|e| e.into_inner()).get(&op).map(|s| s.blocks.clone()).unwrap_or_default();
    for b in blocks {
        unsafe { call_block3(b, 0, 0, 0) };
    }
    unsafe { objc::msg_send(op, "main", &[]) };
    let comp = {
        let mut g = OPS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = g.get_mut(&op) {
            s.running = false;
            s.done = true;
            s.completion
        } else {
            0
        }
    };
    if comp != 0 {
        unsafe { call_block3(comp, 0, 0, 0) };
    }
}
unsafe extern "C" fn op_start(this: u64, _: u64) {
    run_op(this);
}
unsafe extern "C" fn op_main(_t: u64, _: u64) {}
unsafe extern "C" fn op_finished(this: u64, _: u64) -> u64 {
    yes(OPS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.done).unwrap_or(false))
}
unsafe extern "C" fn op_exec(this: u64, _: u64) -> u64 {
    yes(OPS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.running).unwrap_or(false))
}
unsafe extern "C" fn op_cancel_get(this: u64, _: u64) -> u64 {
    yes(OPS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.cancelled).unwrap_or(false))
}
unsafe extern "C" fn op_ready(_this: u64, _: u64) -> u64 { 1 }
unsafe extern "C" fn op_no(_this: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn op_cancel(this: u64, _: u64) {
    OPS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().cancelled = true;
}
unsafe extern "C" fn op_dep(this: u64, _: u64, d: u64) {
    if d != 0 {
        OPS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().deps.push(d);
    }
}
unsafe extern "C" fn op_rem_dep(this: u64, _: u64, d: u64) {
    if let Some(s) = OPS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) {
        s.deps.retain(|&x| x != d);
    }
}
unsafe extern "C" fn op_deps(this: u64, _: u64) -> u64 {
    let vals: Vec<_> = OPS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.deps.iter().map(|&d| d as bridge::Obj).collect()).unwrap_or_default();
    autorelease(bridge::arr_new(&vals, false) as u64)
}
unsafe extern "C" fn op_set_qos(this: u64, _: u64, q: i64) {
    OPS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().qos = q;
}
unsafe extern "C" fn op_qos(this: u64, _: u64) -> u64 {
    OPS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.qos as u64).unwrap_or(-1i64 as u64)
}
unsafe extern "C" fn op_set_prio(this: u64, _: u64, p: i64) {
    OPS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().prio = p;
}
unsafe extern "C" fn op_prio(this: u64, _: u64) -> u64 {
    OPS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.prio as u64).unwrap_or(0)
}
unsafe extern "C" fn op_set_name(this: u64, _: u64, name: u64) {
    if name != 0 { bridge::retain(name as _); }
    let mut g = OPS.lock().unwrap_or_else(|e| e.into_inner());
    let slot = g.entry(this).or_default();
    if slot.name != 0 { bridge::release(slot.name as _); }
    slot.name = name;
}
unsafe extern "C" fn op_name(this: u64, _: u64) -> u64 {
    OPS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.name).unwrap_or(0)
}
unsafe extern "C" fn op_set_comp(this: u64, _: u64, blk: u64) {
    let copy = if blk != 0 { crate::frameworks::blocks::copy(blk as *const u8) as u64 } else { 0 };
    let mut g = OPS.lock().unwrap_or_else(|e| e.into_inner());
    let slot = g.entry(this).or_default();
    if slot.completion != 0 { crate::frameworks::blocks::release(slot.completion as *mut u8); }
    slot.completion = copy;
}
unsafe extern "C" fn op_comp(this: u64, _: u64) -> u64 {
    OPS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.completion).unwrap_or(0)
}
unsafe extern "C" fn op_wait(this: u64, _: u64) {
    let done = OPS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.done).unwrap_or(false);
    if !done {
        unsafe { objc::msg_send(this, "start", &[]) };
    }
}
unsafe extern "C" fn block_op(_c: u64, _: u64, block: u64) -> u64 {
    let obj = objc::msg_send(class("NSBlockOperation"), "new", &[]);
    let copy = if block != 0 { crate::frameworks::blocks::copy(block as *const u8) as u64 } else { 0 };
    OPS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, OpSlot { blocks: if copy != 0 { vec![copy] } else { Vec::new() }, ..Default::default() });
    autorelease(obj)
}
unsafe extern "C" fn block_add(this: u64, _: u64, block: u64) {
    if block != 0 {
        let copy = crate::frameworks::blocks::copy(block as *const u8) as u64;
        OPS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().blocks.push(copy);
    }
}
fn default_qslot() -> QueueSlot {
    QueueSlot { pending: Vec::new(), max: -1, suspended: false, name: 0, qos: -1, underlying: 0 }
}
fn queue_obj() -> u64 {
    static Q: OnceLock<u64> = OnceLock::new();
    *Q.get_or_init(|| {
        let o = unsafe { objc::msg_send(class("NSOperationQueue"), "new", &[]) };
        QUEUES.lock().unwrap_or_else(|e| e.into_inner()).insert(o, default_qslot());
        o
    })
}
unsafe extern "C" fn q_main(_c: u64, _: u64) -> u64 { queue_obj() }
unsafe extern "C" fn q_add(_t: u64, _: u64, op: u64) {
    if op == 0 { return; }
    objc::retain_object(op);
    std::thread::spawn(move || {
        crate::frameworks::tsd::ensure();
        let pool = crate::frameworks::objc::pool_push_token();
        unsafe { objc::msg_send(op, "start", &[]) };
        crate::frameworks::objc::pool_pop_token(pool);
        objc::release_object(op);
    });
}
unsafe extern "C" fn q_add_ops(this: u64, _: u64, ops: u64, wait: u8) {
    if ops == 0 { return; }
    let vals = bridge::arr_values(ops as _);
    if wait != 0 {
        for op in vals {
            let op = op as u64;
            if op != 0 {
                unsafe { objc::msg_send(op, "start", &[]) };
            }
        }
    } else {
        for op in vals {
            q_add(this, 0, op as u64);
        }
    }
}
unsafe extern "C" fn q_add_block(_t: u64, _: u64, block: u64) {
    let blk = crate::frameworks::blocks::copy(block as *const u8) as u64;
    std::thread::spawn(move || {
        crate::frameworks::tsd::ensure();
        unsafe { call_block3(blk, 0, 0, 0) };
        crate::frameworks::blocks::release(blk as *mut u8);
    });
}
unsafe extern "C" fn q_count(_t: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn q_wait(_t: u64, _: u64) {}
unsafe extern "C" fn q_set_max(this: u64, _: u64, n: i64) {
    QUEUES.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_insert_with(default_qslot).max = n;
}
unsafe extern "C" fn q_max(this: u64, _: u64) -> u64 {
    QUEUES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|q| q.max as u64).unwrap_or(-1i64 as u64)
}
unsafe extern "C" fn q_suspend(this: u64, _: u64, v: u64) {
    QUEUES.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_insert_with(default_qslot).suspended = v != 0;
}
unsafe extern "C" fn q_is_sus(this: u64, _: u64) -> u64 {
    yes(QUEUES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|q| q.suspended).unwrap_or(false))
}
unsafe extern "C" fn q_set_name(this: u64, _: u64, name: u64) {
    if name != 0 { bridge::retain(name as _); }
    let mut g = QUEUES.lock().unwrap_or_else(|e| e.into_inner());
    let slot = g.entry(this).or_insert_with(default_qslot);
    if slot.name != 0 { bridge::release(slot.name as _); }
    slot.name = name;
}
unsafe extern "C" fn q_name(this: u64, _: u64) -> u64 {
    QUEUES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|q| q.name).unwrap_or(0)
}
unsafe extern "C" fn q_set_qos(this: u64, _: u64, qos: i64) {
    QUEUES.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_insert_with(default_qslot).qos = qos;
}
unsafe extern "C" fn q_qos(this: u64, _: u64) -> u64 {
    QUEUES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|q| q.qos as u64).unwrap_or(-1i64 as u64)
}
unsafe extern "C" fn q_set_uq(this: u64, _: u64, uq: u64) {
    QUEUES.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_insert_with(default_qslot).underlying = uq;
}
unsafe extern "C" fn q_uq(this: u64, _: u64) -> u64 {
    QUEUES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|q| q.underlying).unwrap_or(0)
}
unsafe extern "C" fn q_cancel_all(this: u64, _: u64) {
    let ops: Vec<u64> = QUEUES.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this).map(|q| std::mem::take(&mut q.pending)).unwrap_or_default();
    for op in ops { objc::msg_send(op, "cancel", &[]); }
}
unsafe extern "C" fn q_ops(_t: u64, _: u64) -> u64 {
    autorelease(bridge::arr_new(&[], false) as u64)
}

fn reg_runloop() {
    let _ = Class::new("NSRunLoop", "NSObject")
        .toll()
        .meta("currentRunLoop", rl_current as *const (), "@@:")
        .meta("mainRunLoop", rl_main as *const (), "@@:")
        .inst("currentMode", rl_current_mode as *const (), "@@:")
        .inst("run", rl_run as *const (), "v@:")
        .inst("runMode:beforeDate:", rl_run_mode as *const (), "B@:@@")
        .inst("runUntilDate:", rl_until as *const (), "v@:@")
        .inst("addTimer:forMode:", rl_add_timer as *const (), "v@:@@")
        .inst("addPort:forMode:", rl_nop2 as *const (), "v@:@@")
        .inst("removePort:forMode:", rl_nop2 as *const (), "v@:@@")
        .inst("performBlock:", rl_perform_block as *const (), "v@:@?")
        .inst("performInModes:block:", rl_perform_modes_block as *const (), "v@:@@?")
        .inst("performSelector:target:argument:order:modes:", rl_perform_sel as *const (), "v@::@@Q@")
        .inst("cancelPerformSelector:target:argument:", rl_nop3 as *const (), "v@::@@")
        .inst("cancelPerformSelectorsWithTarget:", rl_nop1 as *const (), "v@:@")
        .inst("getCFRunLoop", rl_cf as *const (), "^v@:")
        .inst("limitDateForMode:", rl_limit as *const (), "@@:@");
}
unsafe extern "C" fn rl_current_mode(_this: u64, _: u64) -> u64 {
    bridge::str_immortal("kCFRunLoopDefaultMode") as u64
}
unsafe extern "C" fn rl_nop1(_this: u64, _: u64, _: u64) {}
unsafe extern "C" fn rl_nop2(_this: u64, _: u64, _: u64, _: u64) {}
unsafe extern "C" fn rl_nop3(_this: u64, _: u64, _: u64, _: u64, _: u64) {}
extern "C" fn rl_run_blk(ctx: *mut std::ffi::c_void) {
    let blk = ctx as u64;
    if blk != 0 {
        unsafe { call_block3(blk, 0, 0, 0) };
        crate::frameworks::blocks::release(blk as *mut u8);
    }
}
unsafe extern "C" fn rl_perform_block(_this: u64, _: u64, block: u64) {
    if block == 0 { return; }
    let copy = crate::frameworks::blocks::copy(block as *const u8) as usize;
    if let Some(q) = crate::frameworks::dispatch::resolve("__dispatch_main_q") {
        crate::frameworks::dispatch::async_raw(q as *mut std::ffi::c_void, rl_run_blk as usize, copy);
    } else {
        rl_run_blk(copy as *mut std::ffi::c_void);
    }
}
unsafe extern "C" fn rl_perform_modes_block(this: u64, _: u64, _modes: u64, block: u64) {
    rl_perform_block(this, 0, block);
}
unsafe extern "C" fn rl_perform_sel(_this: u64, _: u64, sel: u64, target: u64, arg: u64, _order: u64, _modes: u64) {
    if target == 0 || sel == 0 { return; }
    let _ = objc::msg_send_sel(target, sel, &[arg]);
}
unsafe extern "C" fn rl_current(_c: u64, _: u64) -> u64 {
    stamp(bridge::rl_current() as u64, class("NSRunLoop"))
}
unsafe extern "C" fn rl_main(_c: u64, _: u64) -> u64 {
    stamp(bridge::rl_main() as u64, class("NSRunLoop"))
}
unsafe extern "C" fn rl_run(this: u64, _: u64) {
    let _ = this;
    bridge::rl_run();
}
unsafe extern "C" fn rl_run_mode(_t: u64, _: u64, mode: u64, date: u64) -> u64 {
    let mode = if mode == 0 { bridge::rl_default_mode() } else { mode as _ };
    let secs = (bridge::date_abs(date as _) - bridge::date_now()).max(0.0);
    let _ = bridge::rl_run_mode(mode, secs, true);
    1
}
unsafe extern "C" fn rl_until(_t: u64, _: u64, date: u64) {
    let secs = (bridge::date_abs(date as _) - bridge::date_now()).max(0.0);
    let _ = bridge::rl_run_mode(bridge::rl_default_mode(), secs, true);
}
unsafe extern "C" fn rl_add_timer(this: u64, _: u64, timer: u64, mode: u64) {
    let rl = if this != 0 { this as cf::CFTypeRef } else { bridge::rl_current() };
    let mode = if mode == 0 { bridge::rl_default_mode() } else { mode as _ };
    bridge::timer_add(rl, timer as _, mode);
}
unsafe extern "C" fn rl_cf(this: u64, _: u64) -> u64 { this }
unsafe extern "C" fn rl_limit(_t: u64, _: u64, _mode: u64) -> u64 {
    autorelease(bridge::date_new(bridge::date_now() + 1.0) as u64)
}

struct TimerInfo { target: u64, sel: u64, user: u64, block: u64, interval: f64, tolerance: f64, repeats: bool }
static TIMERS: LazyLock<Mutex<HashMap<u64, TimerInfo>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn reg_timer() {
    let _ = Class::new("NSTimer", "NSObject")
        .toll()
        .meta("scheduledTimerWithTimeInterval:target:selector:userInfo:repeats:", timer_sched as *const (), "@@:d@:@:B")
        .meta("timerWithTimeInterval:target:selector:userInfo:repeats:", timer_make as *const (), "@@:d@:@:B")
        .meta("scheduledTimerWithTimeInterval:repeats:block:", timer_sched_block as *const (), "@@:dB@?")
        .meta("timerWithTimeInterval:repeats:block:", timer_make_block as *const (), "@@:dB@?")
        .inst("initWithFireDate:interval:target:selector:userInfo:repeats:", timer_init_target as *const (), "@@:@d@:@B")
        .inst("initWithFireDate:interval:repeats:block:", timer_init_block as *const (), "@@:@dB@?")
        .inst("invalidate", timer_inv as *const (), "v@:")
        .inst("fire", timer_fire as *const (), "v@:")
        .inst("isValid", timer_valid as *const (), "B@:")
        .inst("timeInterval", timer_interval as *const (), "d@:")
        .inst("tolerance", timer_tolerance as *const (), "d@:")
        .inst("setTolerance:", timer_set_tolerance as *const (), "v@:d")
        .inst("fireDate", timer_fire_date as *const (), "@@:")
        .inst("setFireDate:", timer_set_fire_date as *const (), "v@:@")
        .inst("userInfo", timer_user as *const (), "@@:");
}

extern "C" fn timer_cb(timer: cf::CFTypeRef, _: *mut std::ffi::c_void) {
    let key = timer as u64;
    let info = {
        let g = TIMERS.lock().unwrap_or_else(|e| e.into_inner());
        g.get(&key).map(|t| {
            let held_block = if t.block != 0 {
                crate::frameworks::blocks::copy(t.block as *const u8) as u64
            } else {
                0
            };
            if t.target != 0 {
                retain_msg(t.target);
            }
            if t.user != 0 {
                retain_msg(t.user);
            }
            (t.target, t.sel, t.user, held_block, t.repeats)
        })
    };
    if let Some((target, sel, user, block, repeats)) = info {
        if block != 0 {
            crate::frameworks::blocks::invoke_args(block as *mut u8, &[key]);
            crate::frameworks::blocks::release(block as *mut u8);
        } else {
            let name = cstr(sel);
            if !name.is_empty() && target != 0 {
                unsafe { objc::msg_send(target, &name, &[key, user]) };
            }
        }
        if target != 0 {
            release_msg(target);
        }
        if user != 0 {
            release_msg(user);
        }
        if !repeats {
            unsafe { timer_inv(key, 0) };
        }
    }
}
fn make_timer_at(fire: f64, interval: f64, target: u64, sel: u64, user: u64, block: u64, repeats: bool, schedule: bool) -> u64 {
    let every = if repeats { interval.max(0.0001) } else { 0.0 };
    let t = bridge::timer_create(fire, every, timer_cb) as u64;
    let blk = if block != 0 { crate::frameworks::blocks::copy(block as *const u8) as u64 } else { 0 };
    if target != 0 {
        retain_msg(target);
    }
    if user != 0 {
        retain_msg(user);
    }
    TIMERS.lock().unwrap_or_else(|e| e.into_inner()).insert(t, TimerInfo { target, sel, user, block: blk, interval, tolerance: 0.0, repeats });
    if schedule {
        bridge::timer_add(bridge::rl_current(), t as _, bridge::rl_default_mode());
    }
    t
}
fn make_timer(interval: f64, target: u64, sel: u64, user: u64, repeats: bool, schedule: bool) -> u64 {
    make_timer_at(bridge::date_now() + interval, interval, target, sel, user, 0, repeats, schedule)
}
unsafe extern "C" fn timer_sched(_c: u64, _: u64, interval: f64, target: u64, sel: u64, user: u64, repeats: u64) -> u64 {
    autorelease(make_timer(interval, target, sel, user, repeats != 0, true))
}
unsafe extern "C" fn timer_make(_c: u64, _: u64, interval: f64, target: u64, sel: u64, user: u64, repeats: u64) -> u64 {
    autorelease(make_timer(interval, target, sel, user, repeats != 0, false))
}
unsafe extern "C" fn timer_sched_block(_c: u64, _: u64, interval: f64, repeats: u64, block: u64) -> u64 {
    autorelease(make_timer_at(bridge::date_now() + interval, interval, 0, 0, 0, block, repeats != 0, true))
}
unsafe extern "C" fn timer_make_block(_c: u64, _: u64, interval: f64, repeats: u64, block: u64) -> u64 {
    autorelease(make_timer_at(bridge::date_now() + interval, interval, 0, 0, 0, block, repeats != 0, false))
}
unsafe extern "C" fn timer_init_target(_this: u64, _: u64, date: u64, interval: f64, target: u64, sel: u64, user: u64, repeats: u64) -> u64 {
    let fire = if date != 0 { bridge::date_abs(date as _) } else { bridge::date_now() + interval };
    make_timer_at(fire, interval, target, sel, user, 0, repeats != 0, false)
}
unsafe extern "C" fn timer_init_block(_this: u64, _: u64, date: u64, interval: f64, repeats: u64, block: u64) -> u64 {
    let fire = if date != 0 { bridge::date_abs(date as _) } else { bridge::date_now() + interval };
    make_timer_at(fire, interval, 0, 0, 0, block, repeats != 0, false)
}
unsafe extern "C" fn timer_inv(this: u64, _: u64) {
    bridge::timer_invalidate(this as _);
    let removed = TIMERS.lock().unwrap_or_else(|e| e.into_inner()).remove(&this);
    if let Some(info) = removed {
        if info.block != 0 {
            crate::frameworks::blocks::release(info.block as *mut u8);
        }
        if info.target != 0 {
            release_msg(info.target);
        }
        if info.user != 0 {
            release_msg(info.user);
        }
    }
}
unsafe extern "C" fn timer_fire(this: u64, _: u64) {
    timer_cb(this as _, std::ptr::null_mut());
}
unsafe extern "C" fn timer_valid(this: u64, _: u64) -> u64 {
    yes(bridge::timer_valid(this as _))
}
unsafe extern "C" fn timer_interval(this: u64, _: u64) -> f64 {
    TIMERS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.interval).unwrap_or(0.0)
}
unsafe extern "C" fn timer_tolerance(this: u64, _: u64) -> f64 {
    TIMERS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.tolerance).unwrap_or(0.0)
}
unsafe extern "C" fn timer_set_tolerance(this: u64, _: u64, tol: f64) {
    if let Some(t) = TIMERS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) {
        t.tolerance = tol;
    }
}
unsafe extern "C" fn timer_fire_date(_this: u64, _: u64) -> u64 {
    autorelease(bridge::date_new(bridge::date_now()) as u64)
}
unsafe extern "C" fn timer_set_fire_date(_this: u64, _: u64, _date: u64) {}
unsafe extern "C" fn timer_user(this: u64, _: u64) -> u64 {
    TIMERS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.user).unwrap_or(0)
}

struct Obs { observer: u64, sel: u64, block: u64, queue: u64, name: String, object: u64 }
static CENTER: OnceLock<u64> = OnceLock::new();
static OBS: Mutex<Vec<Obs>> = Mutex::new(Vec::new());
struct Note { name: u64, object: u64, info: u64 }
static NOTES: LazyLock<Mutex<HashMap<u64, Note>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn reg_note() {
    let _ = Class::new("NSNotification", "NSObject")
        .meta("notificationWithName:object:", note_make2 as *const (), "@@:@@")
        .meta("notificationWithName:object:userInfo:", note_make as *const (), "@@:@@@")
        .inst("name", note_name as *const (), "@@:")
        .inst("object", note_obj as *const (), "@@:")
        .inst("userInfo", note_info as *const (), "@@:");
    let _ = Class::new("NSNotificationCenter", "NSObject")
        .meta("defaultCenter", center_default as *const (), "@@:")
        .inst("addObserver:selector:name:object:", center_add as *const (), "v@:@@@@")
        .inst("addObserver:selector:name:object:suspensionBehavior:", center_add_susp as *const (), "v@:@@@@Q")
        .inst("addObserverForName:object:queue:usingBlock:", center_add_block as *const (), "@@:@@@@")
        .inst("postNotification:", center_post_obj as *const (), "v@:@")
        .inst("postNotificationName:object:", center_post2 as *const (), "v@:@@")
        .inst("postNotificationName:object:userInfo:", center_post as *const (), "v@:@@@")
        .inst("postNotificationName:object:userInfo:deliverImmediately:", center_post_imm as *const (), "v@:@@@B")
        .inst("postNotificationName:object:userInfo:options:", center_post_opts as *const (), "v@:@@@Q")
        .inst("removeObserver:", center_rm as *const (), "v@:@")
        .inst("removeObserver:name:object:", center_rm3 as *const (), "v@:@@@");
}
fn make_note(name: u64, object: u64, info: u64) -> u64 {
    let obj = unsafe { objc::msg_send(class("NSNotification"), "new", &[]) };
    NOTES.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, Note { name, object, info });
    obj
}
unsafe extern "C" fn note_make2(c: u64, cmd: u64, name: u64, object: u64) -> u64 {
    note_make(c, cmd, name, object, 0)
}
unsafe extern "C" fn note_make(_c: u64, _: u64, name: u64, object: u64, info: u64) -> u64 {
    autorelease(make_note(name, object, info))
}
unsafe extern "C" fn note_name(this: u64, _: u64) -> u64 {
    NOTES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|n| n.name).unwrap_or(0)
}
unsafe extern "C" fn center_add_susp(this: u64, cmd: u64, obs: u64, sel: u64, name: u64, obj: u64, _beh: u64) {
    center_add(this, cmd, obs, sel, name, obj);
}
unsafe extern "C" fn center_post_imm(this: u64, cmd: u64, name: u64, obj: u64, info: u64, _imm: u64) {
    center_post(this, cmd, name, obj, info);
}
unsafe extern "C" fn center_post_opts(this: u64, cmd: u64, name: u64, obj: u64, info: u64, _opts: u64) {
    center_post(this, cmd, name, obj, info);
}
unsafe extern "C" fn note_obj(this: u64, _: u64) -> u64 {
    NOTES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|n| n.object).unwrap_or(0)
}
unsafe extern "C" fn note_info(this: u64, _: u64) -> u64 {
    NOTES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|n| n.info).unwrap_or(0)
}
unsafe extern "C" fn center_default(_c: u64, _: u64) -> u64 {
    *CENTER.get_or_init(|| unsafe { objc::msg_send(class("NSNotificationCenter"), "new", &[]) })
}
unsafe extern "C" fn center_add(_t: u64, _: u64, observer: u64, sel: u64, name: u64, object: u64) {
    OBS.lock().unwrap_or_else(|e| e.into_inner()).push(Obs { observer, sel, block: 0, queue: 0, name: text(name), object });
}
unsafe extern "C" fn center_add_block(_t: u64, _: u64, name: u64, object: u64, queue: u64, block: u64) -> u64 {
    let token = unsafe { objc::msg_send(class("NSObject"), "new", &[]) };
    let copied = if block != 0 { crate::frameworks::blocks::copy(block as *const u8) as u64 } else { 0 };
    if queue != 0 {
        unsafe { objc::msg_send(queue, "retain", &[]) };
    }
    OBS.lock().unwrap_or_else(|e| e.into_inner()).push(Obs {
        observer: token,
        sel: 0,
        block: copied,
        queue,
        name: text(name),
        object,
    });
    autorelease(token)
}
fn post(name: u64, object: u64, info: u64) {
    let note = make_note(name, object, info);
    let want = text(name);
    let list: Vec<(u64, u64, u64, u64)> = {
        let g = OBS.lock().unwrap_or_else(|e| e.into_inner());
        g.iter()
            .filter(|o| (o.name.is_empty() || o.name == want) && (o.object == 0 || o.object == object))
            .map(|o| {
                let held_blk = if o.block != 0 {
                    crate::frameworks::blocks::copy(o.block as *const u8) as u64
                } else {
                    0
                };
                (o.observer, o.sel, held_blk, o.queue)
            })
            .collect()
    };
    for (obs, sel, blk, _queue) in list {
        if blk != 0 {
            let invoke = unsafe { *((blk as *const u8).add(16) as *const u64) };
            if invoke != 0 {
                let invoke = crate::rosetta::bridge::ensure_host_callable(invoke);
                let f: extern "C" fn(u64, u64) = unsafe { std::mem::transmute(invoke) };
                f(blk, note);
            }
            crate::frameworks::blocks::release(blk as *mut u8);
        } else {
            let n = cstr(sel);
            if !n.is_empty() {
                unsafe { objc::msg_send(obs, &n, &[note]) };
            }
        }
    }
    release_msg(note);
}
unsafe extern "C" fn center_post_obj(_t: u64, _: u64, note: u64) {
    let (name, object, info) = NOTES.lock().unwrap_or_else(|e| e.into_inner()).get(&note).map(|n| (n.name, n.object, n.info)).unwrap_or((0, 0, 0));
    post(name, object, info);
}
unsafe extern "C" fn center_post2(this: u64, cmd: u64, name: u64, object: u64) {
    center_post(this, cmd, name, object, 0);
}
unsafe extern "C" fn center_post(_t: u64, _: u64, name: u64, object: u64, info: u64) {
    post(name, object, info);
}
unsafe extern "C" fn center_rm(_t: u64, _: u64, observer: u64) {
    let mut removed = Vec::new();
    {
        let mut g = OBS.lock().unwrap_or_else(|e| e.into_inner());
        let mut i = 0;
        while i < g.len() {
            if g[i].observer == observer {
                removed.push(g.remove(i));
            } else {
                i += 1;
            }
        }
    }
    for o in removed {
        if o.block != 0 { crate::frameworks::blocks::release(o.block as *mut u8); }
        if o.queue != 0 { release_msg(o.queue); }
    }
}
unsafe extern "C" fn center_rm3(_t: u64, _: u64, observer: u64, name: u64, object: u64) {
    let want = text(name);
    let mut removed = Vec::new();
    {
        let mut g = OBS.lock().unwrap_or_else(|e| e.into_inner());
        let mut i = 0;
        while i < g.len() {
            let remove = g[i].observer == observer
                && (want.is_empty() || g[i].name == want)
                && (object == 0 || g[i].object == object);
            if remove {
                removed.push(g.remove(i));
            } else {
                i += 1;
            }
        }
    }
    for o in removed {
        if o.block != 0 { crate::frameworks::blocks::release(o.block as *mut u8); }
        if o.queue != 0 { release_msg(o.queue); }
    }
}

struct Exc { name: u64, reason: u64, info: u64, addrs: Vec<u64> }
static EXC: LazyLock<Mutex<HashMap<u64, Exc>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
/// The return addresses of the creating thread, walked with the unwinder that also knows the Mac
/// images' unwind tables (glibc `backtrace` stops at the first Mac frame).
fn capture_backtrace() -> Vec<u64> {
    extern "C" {
        fn _Unwind_Backtrace(f: extern "C" fn(*mut std::ffi::c_void, *mut Vec<u64>) -> i32, arg: *mut Vec<u64>) -> i32;
        fn _Unwind_GetIP(ctx: *mut std::ffi::c_void) -> u64;
    }
    extern "C" fn frame(ctx: *mut std::ffi::c_void, out: *mut Vec<u64>) -> i32 {
        let out = unsafe { &mut *out };
        out.push(unsafe { _Unwind_GetIP(ctx) });
        // _URC_NO_REASON keeps walking; _URC_FATAL_PHASE1_ERROR (3) stops at 64 frames.
        if out.len() < 64 { 0 } else { 3 }
    }
    let mut frames = Vec::with_capacity(64);
    unsafe { _Unwind_Backtrace(frame, &mut frames) };
    frames
}
fn reg_exception() {
    let _ = Class::new("NSException", "NSObject")
        .meta("exceptionWithName:reason:userInfo:", exc_make as *const (), "@@:@@@")
        .meta("raise:format:", exc_raise_fmt as *const (), "v@:@@")
        .inst("initWithName:reason:userInfo:", exc_init as *const (), "@@:@@@")
        .inst("name", exc_name as *const (), "@@:")
        .inst("reason", exc_reason as *const (), "@@:")
        .inst("userInfo", exc_info as *const (), "@@:")
        .inst("callStackReturnAddresses", exc_addrs as *const (), "@@:")
        .inst("callStackSymbols", exc_syms as *const (), "@@:")
        .inst("raise", exc_raise as *const (), "v@:")
        .inst("description", exc_desc as *const (), "@@:");
}
/// `OBUNTU_MAC_TRACE_EXIT=1`: when the process ends through `exit()` (not `_exit()` or a
/// signal), print the pid and the calling thread's stack, Mac frames included. Tells a program
/// that quits on purpose from one that dies.
pub(super) fn install_exit_trace() {
    if std::env::var_os("OBUNTU_MAC_TRACE_EXIT").is_none() {
        return;
    }
    extern "C" {
        fn atexit(f: extern "C" fn()) -> i32;
    }
    extern "C" fn report_exit() {
        eprintln!("obuntu-mac: [exit pid={}] exit() called", std::process::id());
        for (i, a) in capture_backtrace().iter().enumerate() {
            eprintln!("obuntu-mac:   {i:2} {}", crate::loader::describe(*a));
        }
    }
    unsafe { atexit(report_exit) };
}

fn store_exc(obj: u64, name: u64, reason: u64, info: u64) {
    let addrs = capture_backtrace();
    if std::env::var_os("OBUNTU_MAC_TRACE_EXC").is_some() {
        let reason_text = crate::frameworks::corefoundation::cf::bridge::str_text(reason as *const std::ffi::c_void).unwrap_or_default();
        eprintln!("obuntu-mac: [exception pid={}] {reason_text}", std::process::id());
        for (i, a) in addrs.iter().enumerate() {
            eprintln!("obuntu-mac:   {i:2} {}", crate::loader::describe(*a));
        }
    }
    EXC.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, Exc { name, reason, info, addrs });
}
unsafe extern "C" fn exc_addrs(this: u64, _: u64) -> u64 {
    let addrs = EXC.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|e| e.addrs.clone()).unwrap_or_default();
    let arr = objc::msg_send(class("NSMutableArray"), "arrayWithCapacity:", &[addrs.len() as u64]);
    let num_cls = class("NSNumber");
    for a in addrs {
        let n = objc::msg_send(num_cls, "numberWithUnsignedLongLong:", &[a]);
        objc::msg_send(arr, "addObject:", &[n]);
    }
    arr
}
unsafe extern "C" fn exc_syms(this: u64, _: u64) -> u64 {
    let addrs = EXC.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|e| e.addrs.clone()).unwrap_or_default();
    let arr = objc::msg_send(class("NSMutableArray"), "arrayWithCapacity:", &[addrs.len() as u64]);
    for (i, a) in addrs.iter().enumerate() {
        let s = ns(&format!("{i:<3} 0x{a:016x}"));
        objc::msg_send(arr, "addObject:", &[s]);
    }
    arr
}
unsafe extern "C" fn exc_make(_c: u64, _: u64, name: u64, reason: u64, info: u64) -> u64 {
    let obj = objc::msg_send(class("NSException"), "new", &[]);
    store_exc(obj, name, reason, info);
    autorelease(obj)
}
unsafe extern "C" fn exc_init(this: u64, _: u64, name: u64, reason: u64, info: u64) -> u64 {
    store_exc(this, name, reason, info);
    this
}
unsafe extern "C" fn exc_name(this: u64, _: u64) -> u64 {
    EXC.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|e| e.name).unwrap_or(0)
}
unsafe extern "C" fn exc_reason(this: u64, _: u64) -> u64 {
    EXC.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|e| e.reason).unwrap_or(0)
}
unsafe extern "C" fn exc_info(this: u64, _: u64) -> u64 {
    EXC.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|e| e.info).unwrap_or(0)
}
unsafe extern "C" fn exc_desc(this: u64, _: u64) -> u64 {
    let reason = exc_reason(this, 0);
    if reason == 0 { ns("NSException") } else { reason }
}
unsafe extern "C" fn exc_raise(this: u64, _: u64) -> ! {
    objc::throw_exception(this)
}
unsafe extern "C" fn exc_raise_fmt(_c: u64, _: u64, name: u64, fmt: u64, mut ap: ...) -> ! {
    let reason = bridge::str_format(fmt as _, &mut ap) as u64;
    let obj = objc::msg_send(class("NSException"), "new", &[]);
    store_exc(obj, name, reason, 0);
    objc::throw_exception(obj)
}

// silence unused import if cf is only used as a type via bridge
const _: fn() = || {
    let _ = cf::type_id;
};

#[cfg(test)]
mod timer_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static FIRED: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "C" fn on_tick(_this: u64, _sel: u64, _timer: u64) {
        FIRED.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn nstimer_retains_target_and_invalidates_cleanly() {
        crate::frameworks::foundation::ensure();
        let target_cls = objc::define_class("ObuntuTimerRetainTargetTest", objc::class_by_name("NSObject"), 0);
        objc::add_method(target_cls, "tick:", on_tick as usize as u64, "v@:@", false);
        let target = unsafe { objc::msg_send(objc::msg_send(target_cls, "alloc", &[]), "init", &[]) };
        let timer = make_timer(0.01, target, objc::selector("tick:"), 0, false, false);
        assert_ne!(timer, 0);
        // Caller releases its own ref to target; NSTimer must still hold a strong retain.
        unsafe { objc::msg_send(target, "release", &[]) };
        let before = FIRED.load(Ordering::SeqCst);
        unsafe { objc::msg_send(timer, "fire", &[]) };
        assert_eq!(FIRED.load(Ordering::SeqCst), before + 1);
        unsafe { objc::msg_send(timer, "invalidate", &[]) };
        assert_eq!(unsafe { objc::msg_send(timer, "isValid", &[]) } & 1, 0);
    }
}
