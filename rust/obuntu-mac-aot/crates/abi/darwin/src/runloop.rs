//! Spec-accurate CoreFoundation `CFRunLoop` backed by Linux `epoll` + `eventfd`.
//!
//! Supports per-thread `CFRunLoopGetCurrent()`, `CFRunLoopGetMain()`, version-0
//! `CFRunLoopSource` (`perform` callbacks + signaling), `CFRunLoopTimer` (absolute
//! fire dates & intervals), `CFRunLoopObserver`, `CFRunLoopPerformBlock`, and
//! low-latency `eventfd` wakeups so AppKit and Chromium/CEF message pumps run natively.

use std::collections::HashMap;
use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicU64, AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const CF_EPOCH_OFFSET: f64 = 978_307_200.0; // seconds from 1970-01-01 to 2001-01-01
const RL_MAGIC: u64 = 0x4346_524c_504f_424a; // "CFRLPOBJ"
const SRC_MAGIC: u64 = 0x4346_524c_5352_4330; // "CFRLSRC0"
const TMR_MAGIC: u64 = 0x4346_524c_544d_5230; // "CFRLTMR0"
const OBS_MAGIC: u64 = 0x4346_524c_4f42_5330; // "CFRLOBS0"

use crate::kqueue::{epoll_create1, epoll_ctl, epoll_wait, EpollEvent};

const EFD_NONBLOCK: c_int = 0o0004000;
const EFD_CLOEXEC: c_int = 0o2000000;
const EPOLL_CLOEXEC: c_int = 0o2000000;
const EPOLL_CTL_ADD: c_int = 1;
const EPOLL_CTL_DEL: c_int = 2;
const EPOLL_CTL_MOD: c_int = 3;
const EPOLLIN: u32 = 1;
const EPOLLOUT: u32 = 4;
const EPOLLONESHOT: u32 = 1 << 30;

pub const K_CF_RUN_LOOP_ENTRY: usize = 1 << 0;
pub const K_CF_RUN_LOOP_BEFORE_TIMERS: usize = 1 << 1;
pub const K_CF_RUN_LOOP_BEFORE_SOURCES: usize = 1 << 2;
pub const K_CF_RUN_LOOP_BEFORE_WAITING: usize = 1 << 5;
pub const K_CF_RUN_LOOP_AFTER_WAITING: usize = 1 << 6;
pub const K_CF_RUN_LOOP_EXIT: usize = 1 << 7;

extern "C" {
    fn eventfd(initval: u32, flags: c_int) -> c_int;
    fn write(fd: c_int, buf: *const c_void, n: usize) -> isize;
    fn read(fd: c_int, buf: *mut c_void, n: usize) -> isize;
}

/// Darwin 64-bit `CFRunLoopSourceContext` (version 0).
#[repr(C)]
struct CfRunLoopSourceContext {
    version: isize,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    copy_description: *const c_void,
    equal: *const c_void,
    hash: *const c_void,
    schedule: Option<extern "C" fn(*mut c_void, *mut c_void, *const c_void)>,
    cancel: Option<extern "C" fn(*mut c_void, *mut c_void, *const c_void)>,
    perform: Option<extern "C" fn(*mut c_void)>,
}

/// Darwin 64-bit `CFRunLoopSourceContext1` (version 1 — Mach port source).
#[repr(C)]
struct CfRunLoopSourceContext1 {
    version: isize,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    copy_description: *const c_void,
    equal: *const c_void,
    hash: *const c_void,
    get_port: Option<extern "C" fn(*mut c_void) -> u32>,
    perform: Option<extern "C" fn(*mut c_void, isize, *const c_void, *mut c_void) -> *mut c_void>,
}

/// Darwin 64-bit `CFRunLoopTimerContext` / `CFRunLoopObserverContext`.
#[repr(C)]
struct CfRunLoopSimpleContext {
    version: isize,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    copy_description: *const c_void,
}

#[repr(C)]
pub struct CfRunLoop {
    magic: u64,
    epfd: c_int,
    wake_fd: c_int,
    running: AtomicBool,
    stopped: AtomicBool,
    entered_depth: AtomicUsize,
    did_before_wait: AtomicBool,
    current_mode: AtomicUsize,
    state: Mutex<RunLoopState>,
}

struct RunLoopState {
    sources: Vec<usize>,
    timers: Vec<usize>,
    observers: Vec<usize>,
    blocks: Vec<usize>,
    callbacks: Vec<(usize, usize)>,
}

#[repr(C)]
struct CfRunLoopSource {
    magic: u64,
    version: isize,
    info: usize,
    schedule: Option<extern "C" fn(*mut c_void, *mut c_void, *const c_void)>,
    cancel: Option<extern "C" fn(*mut c_void, *mut c_void, *const c_void)>,
    perform: Option<extern "C" fn(*mut c_void)>,
    get_port: Option<extern "C" fn(*mut c_void) -> u32>,
    perform_v1: Option<extern "C" fn(*mut c_void, isize, *const c_void, *mut c_void) -> *mut c_void>,
    signaled: AtomicBool,
    invalidated: AtomicBool,
    attached_rl: AtomicUsize,
    fd_obj: AtomicUsize,
    mach_port_obj: AtomicUsize,
}

#[repr(C)]
struct CfRunLoopTimer {
    magic: u64,
    next_fire: Mutex<f64>,
    interval: f64,
    cb: Option<extern "C" fn(*mut c_void, *mut c_void)>,
    block: AtomicUsize,
    info: usize,
    invalidated: AtomicBool,
    attached_rl: AtomicUsize,
}

#[repr(C)]
struct CfRunLoopObserver {
    magic: u64,
    activities: usize,
    repeats: bool,
    order: isize,
    cb: Option<extern "C" fn(*mut c_void, usize, *mut c_void)>,
    block: AtomicUsize,
    info: usize,
    invalidated: AtomicBool,
}

static BEFORE_WAITING_HOOKS: OnceLock<Mutex<Vec<fn()>>> = OnceLock::new();

/// Counts writes to any shared picture (`IOSurface`) in this process. What is drawn from one
/// can land after the app has handed it over, so a new count means drawing again.
pub static SURFACE_WRITES: AtomicU64 = AtomicU64::new(0);

/// Register a process-wide hook invoked on every `kCFRunLoopBeforeWaiting` transition
/// (e.g. for `obuntu-bridge-cg` to flush implicit `CATransaction` / `publish_all_ca_contexts()`).
pub fn register_before_waiting_hook(cb: fn()) {
    let hooks = BEFORE_WAITING_HOOKS.get_or_init(|| Mutex::new(Vec::new()));
    if let Ok(mut list) = hooks.lock() {
        let addr = cb as usize;
        if !list.iter().any(|&f| f as usize == addr) {
            list.push(cb);
        }
    }
}

fn run_before_waiting_hooks() {
    let Some(hooks) = BEFORE_WAITING_HOOKS.get() else { return; };
    let snapshot: Vec<fn()> = hooks.lock().map(|l| l.clone()).unwrap_or_default();
    for cb in snapshot {
        cb();
    }
}

pub fn cf_absolute_time_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64() - CF_EPOCH_OFFSET)
        .unwrap_or(0.0)
}

fn new_runloop_ptr() -> usize {
    let epfd = unsafe { epoll_create1(EPOLL_CLOEXEC) };
    let wake_fd = unsafe { eventfd(0, EFD_NONBLOCK | EFD_CLOEXEC) };
    if epfd >= 0 && wake_fd >= 0 {
        let mut ev = EpollEvent { events: EPOLLIN, data: wake_fd as u64 };
        unsafe { epoll_ctl(epfd, EPOLL_CTL_ADD, wake_fd, &mut ev); }
    }
    Box::into_raw(Box::new(CfRunLoop {
        magic: RL_MAGIC,
        epfd,
        wake_fd,
        running: AtomicBool::new(false),
        stopped: AtomicBool::new(false),
        entered_depth: AtomicUsize::new(0),
        did_before_wait: AtomicBool::new(false),
        current_mode: AtomicUsize::new(0),
        state: Mutex::new(RunLoopState {
            sources: Vec::new(),
            timers: Vec::new(),
            observers: Vec::new(),
            blocks: Vec::new(),
            callbacks: Vec::new(),
        }),
    })) as usize
}

static MAIN_RUNLOOP: OnceLock<usize> = OnceLock::new();
static MAIN_THREAD_ID: OnceLock<std::thread::ThreadId> = OnceLock::new();

thread_local! {
    static CURRENT_RUNLOOP: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn mark_main_thread() {
    let _ = MAIN_THREAD_ID.set(std::thread::current().id());
}

pub fn is_main_thread() -> bool {
    if let Some(main_id) = MAIN_THREAD_ID.get() {
        return *main_id == std::thread::current().id();
    }
    unsafe extern "C" {
        fn syscall(num: i64, ...) -> i64;
        fn getpid() -> c_int;
    }
    #[cfg(target_arch = "x86_64")]
    const SYS_GETTID: i64 = 186;
    #[cfg(target_arch = "aarch64")]
    const SYS_GETTID: i64 = 178;
    unsafe { (syscall(SYS_GETTID) as c_int) == getpid() }
}

pub extern "C" fn darwin_pthread_main_np() -> c_int {
    c_int::from(is_main_thread())
}

pub extern "C" fn cf_runloop_get_main() -> *mut c_void {
    *MAIN_RUNLOOP.get_or_init(new_runloop_ptr) as *mut c_void
}

pub extern "C" fn cf_runloop_get_current() -> *mut c_void {
    if is_main_thread() {
        return cf_runloop_get_main();
    }
    CURRENT_RUNLOOP.with(|cell| {
        let cur = cell.get();
        if cur != 0 {
            cur as *mut c_void
        } else {
            let ptr = new_runloop_ptr();
            cell.set(ptr);
            ptr as *mut c_void
        }
    })
}

fn as_runloop<'a>(ptr: *const c_void) -> Option<&'a CfRunLoop> {
    if (ptr as usize) < 0x1000 {
        return None;
    }
    let rl = unsafe { &*(ptr as *const CfRunLoop) };
    (rl.magic == RL_MAGIC).then_some(rl)
}

fn as_source<'a>(ptr: *const c_void) -> Option<&'a CfRunLoopSource> {
    if (ptr as usize) < 0x1000 {
        return None;
    }
    let s = unsafe { &*(ptr as *const CfRunLoopSource) };
    (s.magic == SRC_MAGIC).then_some(s)
}

fn as_timer<'a>(ptr: *const c_void) -> Option<&'a CfRunLoopTimer> {
    if (ptr as usize) < 0x1000 {
        return None;
    }
    let t = unsafe { &*(ptr as *const CfRunLoopTimer) };
    (t.magic == TMR_MAGIC).then_some(t)
}

fn as_observer<'a>(ptr: *const c_void) -> Option<&'a CfRunLoopObserver> {
    if (ptr as usize) < 0x1000 {
        return None;
    }
    let o = unsafe { &*(ptr as *const CfRunLoopObserver) };
    (o.magic == OBS_MAGIC).then_some(o)
}

pub extern "C" fn cf_runloop_wake_up(rl_ptr: *mut c_void) {
    let Some(rl) = as_runloop(rl_ptr) else { return; };
    if rl.wake_fd >= 0 {
        let one = 1u64;
        unsafe { write(rl.wake_fd, &one as *const u64 as *const c_void, 8); }
    }
}

pub extern "C" fn cf_runloop_stop(rl_ptr: *mut c_void) {
    let Some(rl) = as_runloop(rl_ptr) else { return; };
    rl.stopped.store(true, Ordering::Release);
    rl.running.store(false, Ordering::Release);
    cf_runloop_wake_up(rl_ptr);
}

pub extern "C" fn cf_runloop_source_create(
    _alloc: *const c_void,
    _order: isize,
    ctx: *const c_void,
) -> *mut c_void {
    let (version, info, schedule, cancel, perform, get_port, perform_v1) = if (ctx as usize) > 0x1000 {
        let ver = unsafe { *(ctx as *const isize) };
        if ver == 1 {
            let c1 = unsafe { &*(ctx as *const CfRunLoopSourceContext1) };
            (1, c1.info as usize, None, None, None, c1.get_port, c1.perform)
        } else {
            let c0 = unsafe { &*(ctx as *const CfRunLoopSourceContext) };
            (0, c0.info as usize, c0.schedule, c0.cancel, c0.perform, None, None)
        }
    } else {
        (0, 0, None, None, None, None, None)
    };
    Box::into_raw(Box::new(CfRunLoopSource {
        magic: SRC_MAGIC,
        version,
        info,
        schedule,
        cancel,
        perform,
        get_port,
        perform_v1,
        signaled: AtomicBool::new(false),
        invalidated: AtomicBool::new(false),
        attached_rl: AtomicUsize::new(0),
        fd_obj: AtomicUsize::new(0),
        mach_port_obj: AtomicUsize::new(0),
    })) as *mut c_void
}

pub(crate) fn create_fd_runloop_source(fd_obj: *mut c_void) -> *mut c_void {
    Box::into_raw(Box::new(CfRunLoopSource {
        magic: SRC_MAGIC,
        version: 0,
        info: 0,
        schedule: None,
        cancel: None,
        perform: None,
        get_port: None,
        perform_v1: None,
        signaled: AtomicBool::new(false),
        invalidated: AtomicBool::new(false),
        attached_rl: AtomicUsize::new(0),
        fd_obj: AtomicUsize::new(fd_obj as usize),
        mach_port_obj: AtomicUsize::new(0),
    })) as *mut c_void
}

fn epoll_watch_port_evfd(rl: &CfRunLoop, port: u32, add: bool) {
    if rl.epfd < 0 || port == 0 {
        return;
    }
    let Some(evfd) = crate::mach_ipc::mach_port_evfd(port) else { return; };
    if add {
        let mut ev = EpollEvent { events: EPOLLIN, data: evfd as u64 };
        let rc = unsafe { epoll_ctl(rl.epfd, EPOLL_CTL_ADD, evfd, &mut ev) };
        if rc != 0 {
            unsafe { epoll_ctl(rl.epfd, EPOLL_CTL_MOD, evfd, &mut ev); }
        }
    } else {
        unsafe { epoll_ctl(rl.epfd, EPOLL_CTL_DEL, evfd, std::ptr::null_mut()); }
    }
}

pub(crate) fn epoll_sync_fd(rl_ptr: *mut c_void, fd: c_int, cb_mask: usize) {
    let Some(rl) = as_runloop(rl_ptr) else { return; };
    if rl.epfd < 0 || fd < 0 {
        return;
    }
    let mut ev_bits = 0u32;
    if (cb_mask & 1) != 0 {
        ev_bits |= EPOLLIN;
    }
    if (cb_mask & 2) != 0 {
        ev_bits |= EPOLLOUT;
    }
    if ev_bits == 0 {
        unsafe { epoll_ctl(rl.epfd, EPOLL_CTL_DEL, fd, std::ptr::null_mut()); }
    } else {
        let mut ev = EpollEvent { events: ev_bits | EPOLLONESHOT, data: fd as u64 };
        let rc = unsafe { epoll_ctl(rl.epfd, EPOLL_CTL_ADD, fd, &mut ev) };
        if rc != 0 {
            unsafe { epoll_ctl(rl.epfd, EPOLL_CTL_MOD, fd, &mut ev); }
        }
        cf_runloop_wake_up(rl_ptr);
    }
}

pub extern "C" fn cf_runloop_source_signal(src_ptr: *mut c_void) {
    let Some(src) = as_source(src_ptr) else { return; };
    if src.invalidated.load(Ordering::Acquire) {
        return;
    }
    src.signaled.store(true, Ordering::Release);
    let rl = src.attached_rl.load(Ordering::Acquire);
    if rl != 0 {
        cf_runloop_wake_up(rl as *mut c_void);
    }
}

pub extern "C" fn cf_runloop_source_invalidate(src_ptr: *mut c_void) {
    let Some(src) = as_source(src_ptr) else { return; };
    src.invalidated.store(true, Ordering::Release);
}

pub extern "C" fn cf_runloop_add_source(rl_ptr: *mut c_void, src_ptr: *mut c_void, mode: *const c_void) {
    let Some(rl) = as_runloop(rl_ptr) else { return; };
    let Some(src) = as_source(src_ptr) else { return; };
    src.attached_rl.store(rl_ptr as usize, Ordering::Release);
    let inserted = if let Ok(mut st) = rl.state.lock() {
        let p = src_ptr as usize;
        if !st.sources.contains(&p) {
            st.sources.push(p);
            true
        } else {
            false
        }
    } else {
        false
    };
    let fd_obj = src.fd_obj.load(Ordering::Acquire);
    if fd_obj != 0 {
        crate::cf_fd::on_attach_runloop(fd_obj as *mut c_void, rl_ptr);
    }
    let mp_obj = src.mach_port_obj.load(Ordering::Acquire);
    if mp_obj != 0 {
        if let Some(mp) = as_mach_port(mp_obj as *const c_void) {
            epoll_watch_port_evfd(rl, mp.port, true);
        }
    } else if src.version == 1 {
        if let Some(get_port) = src.get_port {
            let port = get_port(src.info as *mut c_void);
            epoll_watch_port_evfd(rl, port, true);
        }
    } else if inserted {
        if let Some(sched) = src.schedule {
            sched(src.info as *mut c_void, rl_ptr, mode);
        }
    }
    if src.signaled.load(Ordering::Acquire) {
        cf_runloop_wake_up(rl_ptr);
    }
}

pub extern "C" fn cf_runloop_remove_source(rl_ptr: *mut c_void, src_ptr: *mut c_void, mode: *const c_void) {
    let Some(rl) = as_runloop(rl_ptr) else { return; };
    let removed = if let Ok(mut st) = rl.state.lock() {
        let before = st.sources.len();
        st.sources.retain(|&p| p != src_ptr as usize);
        st.sources.len() < before
    } else {
        false
    };
    if let Some(src) = as_source(src_ptr) {
        let fd_obj = src.fd_obj.load(Ordering::Acquire);
        if fd_obj != 0 {
            crate::cf_fd::on_detach_runloop(fd_obj as *mut c_void, rl_ptr);
        }
        let mp_obj = src.mach_port_obj.load(Ordering::Acquire);
        if mp_obj != 0 {
            if let Some(mp) = as_mach_port(mp_obj as *const c_void) {
                epoll_watch_port_evfd(rl, mp.port, false);
            }
        } else if src.version == 1 {
            if let Some(get_port) = src.get_port {
                let port = get_port(src.info as *mut c_void);
                epoll_watch_port_evfd(rl, port, false);
            }
        } else if removed {
            if let Some(cancel) = src.cancel {
                cancel(src.info as *mut c_void, rl_ptr, mode);
            }
        }
    }
}

pub extern "C" fn cf_runloop_contains_source(rl_ptr: *const c_void, src_ptr: *const c_void, _mode: *const c_void) -> bool {
    let Some(rl) = as_runloop(rl_ptr) else { return false; };
    rl.state.lock().map(|st| st.sources.contains(&(src_ptr as usize))).unwrap_or(false)
}

pub extern "C" fn cf_runloop_timer_create(
    _alloc: *const c_void,
    fire_date: f64,
    interval: f64,
    _flags: usize,
    _order: isize,
    cb: *const c_void,
    ctx: *const c_void,
) -> *mut c_void {
    let info = if (ctx as usize) > 0x1000 {
        unsafe { (*(ctx as *const CfRunLoopSimpleContext)).info as usize }
    } else {
        0
    };
    let cb_fn = if (cb as usize) > 0x1000 {
        Some(unsafe { std::mem::transmute::<*const c_void, extern "C" fn(*mut c_void, *mut c_void)>(cb) })
    } else {
        None
    };
    Box::into_raw(Box::new(CfRunLoopTimer {
        magic: TMR_MAGIC,
        next_fire: Mutex::new(fire_date),
        interval,
        cb: cb_fn,
        block: AtomicUsize::new(0),
        info,
        invalidated: AtomicBool::new(false),
        attached_rl: AtomicUsize::new(0),
    })) as *mut c_void
}

pub extern "C" fn cf_runloop_timer_create_with_handler(
    _alloc: *const c_void,
    fire_date: f64,
    interval: f64,
    _flags: usize,
    _order: isize,
    block: *mut c_void,
) -> *mut c_void {
    let copied = if (block as usize) > 0x1000 {
        crate::sync::block_copy(block) as usize
    } else {
        0
    };
    Box::into_raw(Box::new(CfRunLoopTimer {
        magic: TMR_MAGIC,
        next_fire: Mutex::new(fire_date),
        interval,
        cb: None,
        block: AtomicUsize::new(copied),
        info: 0,
        invalidated: AtomicBool::new(false),
        attached_rl: AtomicUsize::new(0),
    })) as *mut c_void
}

pub extern "C" fn cf_runloop_timer_set_next_fire(timer_ptr: *mut c_void, fire_date: f64) {
    let Some(tmr) = as_timer(timer_ptr) else { return; };
    if let Ok(mut nf) = tmr.next_fire.lock() {
        *nf = fire_date;
    }
    let rl = tmr.attached_rl.load(Ordering::Acquire);
    if rl != 0 {
        cf_runloop_wake_up(rl as *mut c_void);
    }
}

pub extern "C" fn cf_runloop_timer_invalidate(timer_ptr: *mut c_void) {
    let Some(tmr) = as_timer(timer_ptr) else { return; };
    tmr.invalidated.store(true, Ordering::Release);
    let blk = tmr.block.swap(0, Ordering::AcqRel);
    if blk != 0 {
        crate::sync::block_release(blk as *mut c_void);
    }
}

pub extern "C" fn cf_runloop_timer_set_tolerance(_timer_ptr: *mut c_void, _tolerance: f64) {}

pub extern "C" fn cf_runloop_add_timer(rl_ptr: *mut c_void, timer_ptr: *mut c_void, _mode: *const c_void) {
    let Some(rl) = as_runloop(rl_ptr) else { return; };
    let Some(tmr) = as_timer(timer_ptr) else { return; };
    tmr.attached_rl.store(rl_ptr as usize, Ordering::Release);
    if let Ok(mut st) = rl.state.lock() {
        let p = timer_ptr as usize;
        if !st.timers.contains(&p) {
            st.timers.push(p);
        }
    }
    cf_runloop_wake_up(rl_ptr);
}

pub extern "C" fn cf_runloop_remove_timer(rl_ptr: *mut c_void, timer_ptr: *mut c_void, _mode: *const c_void) {
    let Some(rl) = as_runloop(rl_ptr) else { return; };
    if let Ok(mut st) = rl.state.lock() {
        st.timers.retain(|&p| p != timer_ptr as usize);
    }
}

pub extern "C" fn cf_runloop_contains_timer(rl_ptr: *const c_void, timer_ptr: *const c_void, _mode: *const c_void) -> bool {
    let Some(rl) = as_runloop(rl_ptr) else { return false; };
    rl.state.lock().map(|st| st.timers.contains(&(timer_ptr as usize))).unwrap_or(false)
}

pub extern "C" fn cf_runloop_observer_create(
    _alloc: *const c_void,
    activities: usize,
    repeats: bool,
    order: isize,
    cb: *const c_void,
    ctx: *const c_void,
) -> *mut c_void {
    let info = if (ctx as usize) > 0x1000 {
        unsafe { (*(ctx as *const CfRunLoopSimpleContext)).info as usize }
    } else {
        0
    };
    let cb_fn = if (cb as usize) > 0x1000 {
        Some(unsafe { std::mem::transmute::<*const c_void, extern "C" fn(*mut c_void, usize, *mut c_void)>(cb) })
    } else {
        None
    };
    Box::into_raw(Box::new(CfRunLoopObserver {
        magic: OBS_MAGIC,
        activities,
        repeats,
        order,
        cb: cb_fn,
        block: AtomicUsize::new(0),
        info,
        invalidated: AtomicBool::new(false),
    })) as *mut c_void
}

pub extern "C" fn cf_runloop_observer_create_with_handler(
    _alloc: *const c_void,
    activities: usize,
    repeats: u8,
    order: isize,
    block: *mut c_void,
) -> *mut c_void {
    let copied = if (block as usize) > 0x1000 {
        crate::sync::block_copy(block) as usize
    } else {
        0
    };
    Box::into_raw(Box::new(CfRunLoopObserver {
        magic: OBS_MAGIC,
        activities,
        repeats: repeats != 0,
        order,
        cb: None,
        block: AtomicUsize::new(copied),
        info: 0,
        invalidated: AtomicBool::new(false),
    })) as *mut c_void
}

pub extern "C" fn cf_runloop_observer_invalidate(obs_ptr: *mut c_void) {
    let Some(obs) = as_observer(obs_ptr) else { return; };
    obs.invalidated.store(true, Ordering::Release);
    let blk = obs.block.swap(0, Ordering::AcqRel);
    if blk != 0 {
        crate::sync::block_release(blk as *mut c_void);
    }
}

pub extern "C" fn cf_runloop_add_observer(rl_ptr: *mut c_void, obs_ptr: *mut c_void, _mode: *const c_void) {
    let Some(rl) = as_runloop(rl_ptr) else { return; };
    let Some(new_obs) = as_observer(obs_ptr) else {
        return;
    };
    if let Ok(mut st) = rl.state.lock() {
        let p = obs_ptr as usize;
        if !st.observers.contains(&p) {
            let new_ord = new_obs.order;
            let pos = st
                .observers
                .iter()
                .position(|&existing| {
                    as_observer(existing as *const c_void).is_some_and(|o| o.order > new_ord)
                })
                .unwrap_or(st.observers.len());
            st.observers.insert(pos, p);
        }
    }
}

pub extern "C" fn cf_runloop_remove_observer(rl_ptr: *mut c_void, obs_ptr: *mut c_void, _mode: *const c_void) {
    let Some(rl) = as_runloop(rl_ptr) else { return; };
    if let Ok(mut st) = rl.state.lock() {
        st.observers.retain(|&p| p != obs_ptr as usize);
    }
}

pub extern "C" fn cf_runloop_contains_observer(rl_ptr: *const c_void, obs_ptr: *const c_void, _mode: *const c_void) -> bool {
    let Some(rl) = as_runloop(rl_ptr) else { return false; };
    rl.state.lock().map(|st| st.observers.contains(&(obs_ptr as usize))).unwrap_or(false)
}

pub extern "C" fn cf_runloop_perform_block(rl_ptr: *mut c_void, _mode: *const c_void, block: *mut c_void) {
    if (block as usize) <= 0x1000 {
        return;
    }
    if let Some(rl) = as_runloop(rl_ptr) {
        let copied = crate::sync::dispatch_block_create(0, block);
        if let Ok(mut st) = rl.state.lock() {
            st.blocks.push(copied as usize);
        }
        cf_runloop_wake_up(rl_ptr);
        return;
    }
    let invoke = unsafe { *((block as *const usize).add(2)) };
    if invoke > 0x1000 {
        let f: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(invoke) };
        f(block);
    }
}

/// Enqueue a `(work, context)` function callback onto the main thread's `CFRunLoop`
/// (used by `libdispatch` when work is submitted to `dispatch_get_main_queue()`).
pub fn cf_runloop_enqueue_main_fn(context: *mut c_void, work: extern "C" fn(*mut c_void)) {
    let rl_ptr = cf_runloop_get_main();
    if let Some(rl) = as_runloop(rl_ptr) {
        if let Ok(mut st) = rl.state.lock() {
            st.callbacks.push((work as *const () as usize, context as usize));
        }
        cf_runloop_wake_up(rl_ptr);
        return;
    }
    work(context);
}

/// Return the current mode of `rl_ptr` (+1 retained per CoreFoundation Copy rule).
pub extern "C" fn cf_runloop_copy_current_mode(rl_ptr: *mut c_void) -> *mut c_void {
    if let Some(rl) = as_runloop(rl_ptr) {
        let mode = rl.current_mode.load(Ordering::Acquire);
        if mode > 0x1000 {
            return crate::sysctl::cf_retain(mode as *mut c_void);
        }
    }
    crate::sysctl::cf_retain(crate::cf_extra::K_CF_RUNLOOP_DEFAULT_MODE.0 as *mut c_void)
}

/// Fire all non-invalidated observers registered on `rl_ptr` matching `activity`.
pub fn cf_runloop_notify_observers(rl_ptr: *mut c_void, activity: usize) {
    let Some(rl) = as_runloop(rl_ptr) else { return; };
    if activity == K_CF_RUN_LOOP_EXIT && rl.did_before_wait.swap(false, Ordering::AcqRel) {
        // Ensure any prior BeforeWaiting from cf_runloop_pump_current is strictly paired with
        // AfterWaiting before EXIT fires (Chromium EnterExitObserver asserts this!).
        cf_runloop_notify_observers(rl_ptr, K_CF_RUN_LOOP_AFTER_WAITING);
    }
    if activity == K_CF_RUN_LOOP_ENTRY {
        rl.entered_depth.fetch_add(1, Ordering::AcqRel);
    } else if activity == K_CF_RUN_LOOP_EXIT {
        let mut cur = rl.entered_depth.load(Ordering::Acquire);
        while cur > 0 {
            match rl.entered_depth.compare_exchange_weak(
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
    let observers: Vec<usize> = rl
        .state
        .lock()
        .map(|st| st.observers.clone())
        .unwrap_or_default();
    for op in observers {
        let Some(obs) = as_observer(op as *const c_void) else { continue; };
        if obs.invalidated.load(Ordering::Acquire) {
            continue;
        }
        if (obs.activities & activity) != 0 {
            if !obs.repeats {
                obs.invalidated.store(true, Ordering::Release);
            }
            let blk_addr = if !obs.repeats {
                obs.block.swap(0, Ordering::AcqRel)
            } else {
                obs.block.load(Ordering::Acquire)
            };
            if blk_addr > 0x1000 {
                // Retain a temporary ref across invocation for repeating observers; for one-shot
                // observers we took ownership via `swap(0)` and release after invocation.
                let blk_ptr = if obs.repeats {
                    crate::sync::block_copy(blk_addr as *mut c_void)
                } else {
                    blk_addr as *mut c_void
                };
                let invoke = unsafe { *((blk_ptr as *const usize).add(2)) };
                if invoke > 0x1000 {
                    let f: extern "C" fn(*mut c_void, *mut c_void, usize) =
                        unsafe { std::mem::transmute(invoke) };
                    f(blk_ptr, op as *mut c_void, activity);
                }
                crate::sync::block_release(blk_ptr);
            } else if let Some(cb) = obs.cb {
                cb(op as *mut c_void, activity, obs.info as *mut c_void);
            }
        }
    }
    if activity == K_CF_RUN_LOOP_BEFORE_WAITING {
        run_before_waiting_hooks();
    }
}

fn poll_mach_port_source(port: u32) -> Option<Vec<u8>> {
    use crate::mach_ipc::{mach_msg, MachMsgHeader, MACH_MSG_SUCCESS, MACH_RCV_TOO_LARGE};
    use crate::mach_ipc_broker::{MACH_RCV_LARGE, MACH_RCV_MSG, MACH_RCV_TIMEOUT};
    if port == 0 {
        return None;
    }
    let mut buf = vec![0u8; 4096];
    let opt = MACH_RCV_MSG | MACH_RCV_TIMEOUT | MACH_RCV_LARGE;
    let rc = mach_msg(
        buf.as_mut_ptr() as *mut MachMsgHeader,
        opt,
        0,
        buf.len() as u32,
        port,
        0,
        0,
    );
    if rc == MACH_MSG_SUCCESS {
        let sz = u32::from_le_bytes(buf[4..8].try_into().unwrap_or([0; 4])) as usize;
        buf.truncate(sz.clamp(24, buf.len()));
        return Some(buf);
    }
    if rc == MACH_RCV_TOO_LARGE {
        let needed = u32::from_le_bytes(buf[4..8].try_into().unwrap_or([0; 4])) as usize;
        if needed > buf.len() && needed <= (4 << 20) {
            buf.resize(needed + 64, 0);
            let rc2 = mach_msg(
                buf.as_mut_ptr() as *mut MachMsgHeader,
                MACH_RCV_MSG | MACH_RCV_TIMEOUT,
                0,
                buf.len() as u32,
                port,
                0,
                0,
            );
            if rc2 == MACH_MSG_SUCCESS {
                buf.truncate(needed.clamp(24, buf.len()));
                return Some(buf);
            }
        }
    }
    None
}

fn has_immediate_work(rl: &CfRunLoop) -> bool {
    let now = cf_absolute_time_now();
    let Ok(st) = rl.state.lock() else { return false; };
    if !st.blocks.is_empty() || !st.callbacks.is_empty() {
        return true;
    }
    for &sp in &st.sources {
        if let Some(src) = as_source(sp as *const c_void) {
            if !src.invalidated.load(Ordering::Acquire) && src.signaled.load(Ordering::Acquire) {
                return true;
            }
        }
    }
    for &tp in &st.timers {
        if let Some(tmr) = as_timer(tp as *const c_void) {
            if !tmr.invalidated.load(Ordering::Acquire) {
                if let Ok(nf) = tmr.next_fire.lock() {
                    if *nf <= now {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// Pump all signaled sources, queued blocks, Mach ports, FDs, and due timers on `rl_ptr` once.
/// Returns `true` if any source, block, or timer fired.
pub fn cf_runloop_pump_once(rl_ptr: *mut c_void) -> bool {
    let Some(rl) = as_runloop(rl_ptr) else { return false; };
    let mut did_work = false;

    cf_runloop_notify_observers(rl_ptr, K_CF_RUN_LOOP_BEFORE_TIMERS);

    // 1. Drain blocks queued via CFRunLoopPerformBlock and main-queue GCD callbacks
    let (blocks, callbacks): (Vec<usize>, Vec<(usize, usize)>) = rl
        .state
        .lock()
        .map(|mut st| (std::mem::take(&mut st.blocks), std::mem::take(&mut st.callbacks)))
        .unwrap_or_default();
    for b in blocks {
        let invoke = unsafe { *((b as *const usize).add(2)) };
        if invoke > 0x1000 {
            let f: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(invoke) };
            f(b as *mut c_void);
            did_work = true;
        }
        crate::sync::block_release(b as *mut c_void);
    }
    for (fn_addr, ctx_addr) in callbacks {
        if fn_addr > 0x1000 {
            let f: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(fn_addr) };
            f(ctx_addr as *mut c_void);
            did_work = true;
        }
    }

    cf_runloop_notify_observers(rl_ptr, K_CF_RUN_LOOP_BEFORE_SOURCES);

    // 2. Fire signaled version-0 CFRunLoopSources, CFFileDescriptors, CFMachPorts & version-1 sources
    let sources: Vec<usize> = rl
        .state
        .lock()
        .map(|st| st.sources.clone())
        .unwrap_or_default();
    for sp in sources {
        let Some(src) = as_source(sp as *const c_void) else { continue; };
        if src.invalidated.load(Ordering::Acquire) {
            continue;
        }
        let fd_obj = src.fd_obj.load(Ordering::Acquire);
        if fd_obj != 0 {
            if crate::cf_fd::poll_and_dispatch(fd_obj as *mut c_void) {
                did_work = true;
            }
            continue;
        }
        let mp_obj = src.mach_port_obj.load(Ordering::Acquire);
        if mp_obj != 0 {
            if let Some(mp) = as_mach_port(mp_obj as *const c_void) {
                if !mp.invalidated.load(Ordering::Acquire) {
                    if let Some(mut msg) = poll_mach_port_source(mp.port) {
                        if mp.callout > 0x1000 {
                            let cb: extern "C" fn(*mut c_void, *mut c_void, isize, *mut c_void) =
                                unsafe { std::mem::transmute(mp.callout) };
                            cb(mp_obj as *mut c_void, msg.as_mut_ptr() as *mut c_void, msg.len() as isize, mp.info as *mut c_void);
                        }
                        did_work = true;
                    }
                }
            }
            continue;
        }
        if src.version == 1 {
            if let (Some(get_port), Some(perform_v1)) = (src.get_port, src.perform_v1) {
                let port = get_port(src.info as *mut c_void);
                if let Some(mut msg) = poll_mach_port_source(port) {
                    let reply = perform_v1(
                        msg.as_mut_ptr() as *mut c_void,
                        msg.len() as isize,
                        std::ptr::null(),
                        src.info as *mut c_void,
                    );
                    if !reply.is_null() {
                        let _ = crate::mach_ipc::mach_msg_send(reply as *mut crate::mach_ipc::MachMsgHeader);
                        unsafe extern "C" { fn free(p: *mut c_void); }
                        unsafe { free(reply); }
                    }
                    did_work = true;
                }
            }
            continue;
        }
        if src.signaled.swap(false, Ordering::AcqRel) {
            if let Some(perform) = src.perform {
                perform(src.info as *mut c_void);
                did_work = true;
            }
        }
    }

    // 3. Fire due CFRunLoopTimers
    let now = cf_absolute_time_now();
    let timers: Vec<usize> = rl
        .state
        .lock()
        .map(|st| st.timers.clone())
        .unwrap_or_default();
    for tp in timers {
        let Some(tmr) = as_timer(tp as *const c_void) else { continue; };
        if tmr.invalidated.load(Ordering::Acquire) {
            continue;
        }
        let due = {
            let Ok(mut nf) = tmr.next_fire.lock() else { continue; };
            if *nf <= now {
                if tmr.interval > 0.0 && tmr.interval.is_finite() {
                    *nf = now + tmr.interval;
                } else {
                    *nf = f64::INFINITY;
                }
                true
            } else {
                false
            }
        };
        if due {
            let blk_addr = tmr.block.load(Ordering::Acquire);
            if blk_addr > 0x1000 {
                let blk_ptr = crate::sync::block_copy(blk_addr as *mut c_void);
                let invoke = unsafe { *((blk_ptr as *const usize).add(2)) };
                if invoke > 0x1000 {
                    let f: extern "C" fn(*mut c_void, *mut c_void) =
                        unsafe { std::mem::transmute(invoke) };
                    f(blk_ptr, tp as *mut c_void);
                    did_work = true;
                }
                crate::sync::block_release(blk_ptr);
            } else if let Some(cb) = tmr.cb {
                cb(tp as *mut c_void, tmr.info as *mut c_void);
                did_work = true;
            }
        }
    }

    did_work
}

/// Pump the current thread's `CFRunLoop` up to `max_passes` times until quiescent,
/// strictly maintaining Apple's `ENTRY`/`BEFORE_WAITING`/`AFTER_WAITING`/`EXIT` observer
/// pairing invariant required by Chromium's `MessagePumpCFRunLoopBase`.
pub fn cf_runloop_pump_current(max_passes: usize) -> bool {
    let rl_ptr = cf_runloop_get_current();
    let Some(rl) = as_runloop(rl_ptr) else { return false; };

    if rl.did_before_wait.swap(false, Ordering::AcqRel) {
        cf_runloop_notify_observers(rl_ptr, K_CF_RUN_LOOP_AFTER_WAITING);
    } else if rl.entered_depth.load(Ordering::Acquire) == 0 {
        cf_runloop_notify_observers(rl_ptr, K_CF_RUN_LOOP_ENTRY);
    }

    let mut any = false;
    for _ in 0..max_passes.max(1) {
        if !cf_runloop_pump_once(rl_ptr) {
            break;
        }
        any = true;
    }

    // Notify kCFRunLoopBeforeWaiting observers (Chromium PreWaitObserver / DoIdleWork)
    // and implicit CATransaction flush hooks. If they queued new work, we MUST fire
    // kCFRunLoopAfterWaiting BEFORE running any follow-up source/timer pass!
    cf_runloop_notify_observers(rl_ptr, K_CF_RUN_LOOP_BEFORE_WAITING);
    if has_immediate_work(rl) {
        cf_runloop_notify_observers(rl_ptr, K_CF_RUN_LOOP_AFTER_WAITING);
        if cf_runloop_pump_once(rl_ptr) {
            any = true;
        }
        cf_runloop_notify_observers(rl_ptr, K_CF_RUN_LOOP_BEFORE_WAITING);
    }
    rl.did_before_wait.store(true, Ordering::Release);
    any
}

fn next_timer_wait_ms(rl: &CfRunLoop, cap_ms: c_int) -> c_int {
    let now = cf_absolute_time_now();
    let mut wait_ms = cap_ms;
    if let Ok(st) = rl.state.lock() {
        for &tp in &st.timers {
            if let Some(tmr) = as_timer(tp as *const c_void) {
                if !tmr.invalidated.load(Ordering::Acquire) {
                    if let Ok(nf) = tmr.next_fire.lock() {
                        if nf.is_finite() {
                            let rem = ((*nf - now).max(0.0) * 1000.0) as c_int;
                            if rem < wait_ms {
                                wait_ms = rem;
                            }
                        }
                    }
                }
            }
        }
    }
    wait_ms.max(0)
}

/// Blocks the current thread's run loop for up to `max_ms` until a source signals, a timer
/// is due or the loop is woken, with the BeforeWaiting/AfterWaiting observer pairing a real
/// wait has. Returns immediately when work is already pending.
pub fn cf_runloop_wait_current(max_ms: i32) {
    let rl_ptr = cf_runloop_get_current();
    let Some(rl) = as_runloop(rl_ptr) else { return };
    cf_runloop_notify_observers(rl_ptr, K_CF_RUN_LOOP_BEFORE_WAITING);
    let wait_ms = if rl.stopped.load(Ordering::Acquire) || has_immediate_work(rl) {
        0
    } else {
        next_timer_wait_ms(rl, max_ms.max(0))
    };
    if wait_ms > 0 && rl.epfd >= 0 {
        let mut evs = [EpollEvent::default(); 4];
        let n = unsafe { epoll_wait(rl.epfd, evs.as_mut_ptr(), 4, wait_ms) };
        if n > 0 && rl.wake_fd >= 0 {
            let mut drain = 0u64;
            unsafe { read(rl.wake_fd, &mut drain as *mut u64 as *mut c_void, 8); }
        }
    }
    cf_runloop_notify_observers(rl_ptr, K_CF_RUN_LOOP_AFTER_WAITING);
}

pub extern "C" fn cf_runloop_run_in_mode(
    mode: *const c_void,
    seconds: f64,
    return_after_source: bool,
) -> i32 {
    let rl_ptr = cf_runloop_get_current();
    let Some(rl) = as_runloop(rl_ptr) else { return 3; };
    let prev_mode = rl.current_mode.swap(mode as usize, Ordering::AcqRel);
    let prev_did_before_wait = rl.did_before_wait.swap(false, Ordering::AcqRel);
    rl.stopped.store(false, Ordering::Release);
    rl.running.store(true, Ordering::Release);
    cf_runloop_notify_observers(rl_ptr, K_CF_RUN_LOOP_ENTRY);

    let deadline = cf_absolute_time_now() + seconds.clamp(0.0, 60.0);
    let mut result = 3; // kCFRunLoopRunTimedOut

    loop {
        if cf_runloop_pump_once(rl_ptr) {
            if rl.stopped.load(Ordering::Acquire) {
                result = 2; // kCFRunLoopRunStopped
                break;
            }
            if return_after_source {
                result = 4; // kCFRunLoopRunHandledSource
                break;
            }
            continue;
        }
        if rl.stopped.load(Ordering::Acquire) {
            result = 2;
            break;
        }
        let rem_secs = deadline - cf_absolute_time_now();
        if rem_secs <= 0.0 {
            // Non-blocking poll (seconds == 0.0) or expired deadline: flush implicit CATransaction
            // hooks without emitting an unpaired BeforeWaiting before EXIT.
            run_before_waiting_hooks();
            result = 3;
            break;
        }
        let cap_ms = (rem_secs.min(0.25) * 1000.0) as c_int;
        // Strict 1:1 Apple CFRunLoop invariant: EVERY BeforeWaiting MUST be followed by
        // AfterWaiting before ANY subsequent source, timer, or EXIT observer runs!
        cf_runloop_notify_observers(rl_ptr, K_CF_RUN_LOOP_BEFORE_WAITING);
        let wait_ms = if rl.stopped.load(Ordering::Acquire) || has_immediate_work(rl) {
            0
        } else {
            next_timer_wait_ms(rl, cap_ms)
        };
        if wait_ms > 0 && rl.epfd >= 0 {
            let mut evs = [EpollEvent::default(); 4];
            let n = unsafe { epoll_wait(rl.epfd, evs.as_mut_ptr(), 4, wait_ms) };
            if n > 0 && rl.wake_fd >= 0 {
                let mut drain = 0u64;
                unsafe { read(rl.wake_fd, &mut drain as *mut u64 as *mut c_void, 8); }
            }
        }
        cf_runloop_notify_observers(rl_ptr, K_CF_RUN_LOOP_AFTER_WAITING);
        if rl.stopped.load(Ordering::Acquire) {
            result = 2;
            break;
        }
        if rl.epfd < 0 {
            break;
        }
    }

    cf_runloop_notify_observers(rl_ptr, K_CF_RUN_LOOP_EXIT);
    rl.running.store(false, Ordering::Release);
    rl.did_before_wait.store(prev_did_before_wait, Ordering::Release);
    rl.current_mode.store(prev_mode, Ordering::Release);
    result
}

pub extern "C" fn cf_runloop_run() {
    let rl_ptr = cf_runloop_get_current();
    let Some(rl) = as_runloop(rl_ptr) else { return; };
    rl.stopped.store(false, Ordering::Release);
    while !rl.stopped.load(Ordering::Acquire) {
        let rc = cf_runloop_run_in_mode(std::ptr::null(), 0.25, false);
        if rc == 2 {
            break;
        }
    }
}

#[repr(C)]
pub(crate) struct CfMachPortObj {
    pub(crate) hdr: crate::cf::CfExtHeader,
    pub(crate) port: u32,
    pub(crate) callout: usize,
    pub(crate) info: usize,
    pub(crate) invalidated: AtomicBool,
    pub(crate) runloop_source: AtomicUsize,
}

fn as_mach_port<'a>(ptr: *const c_void) -> Option<&'a CfMachPortObj> {
    if !crate::sysctl::is_valid_ptr(ptr) {
        return None;
    }
    let mp = unsafe { &*(ptr as *const CfMachPortObj) };
    (mp.hdr.magic == crate::cf::CF_EXT_MAGIC && mp.hdr.kind == crate::cf::KIND_MACH_PORT)
        .then_some(mp)
}

pub extern "C" fn cf_mach_port_create(
    _alloc: *const c_void,
    callout: *const c_void,
    ctx: *const c_void,
    should_free_info: *mut bool,
) -> *mut c_void {
    if !should_free_info.is_null() {
        unsafe { *should_free_info = false; }
    }
    let info = if (ctx as usize) > 0x1000 {
        unsafe { (*(ctx as *const CfRunLoopSimpleContext)).info as usize }
    } else {
        0
    };
    let mut port = 0u32;
    let _ = crate::mach_ipc::mach_port_allocate(1, 1, &mut port);
    Box::into_raw(Box::new(CfMachPortObj {
        hdr: crate::cf::CfExtHeader {
            magic: crate::cf::CF_EXT_MAGIC,
            kind: crate::cf::KIND_MACH_PORT,
            refcount: AtomicUsize::new(1),
        },
        port,
        callout: callout as usize,
        info,
        invalidated: AtomicBool::new(false),
        runloop_source: AtomicUsize::new(0),
    })) as *mut c_void
}

pub extern "C" fn cf_mach_port_get_port(mp_ptr: *const c_void) -> u32 {
    as_mach_port(mp_ptr).map(|mp| mp.port).unwrap_or(0)
}

pub extern "C" fn cf_mach_port_invalidate(mp_ptr: *mut c_void) {
    let Some(mp) = as_mach_port(mp_ptr) else { return; };
    if !mp.invalidated.swap(true, Ordering::AcqRel) {
        let src = mp.runloop_source.load(Ordering::Acquire);
        if src != 0 {
            if let Some(s) = as_source(src as *const c_void) {
                let rl_addr = s.attached_rl.load(Ordering::Acquire);
                if let Some(rl) = as_runloop(rl_addr as *const c_void) {
                    epoll_watch_port_evfd(rl, mp.port, false);
                }
            }
            cf_runloop_source_invalidate(src as *mut c_void);
        }
        if mp.port != 0 {
            let _ = crate::mach_ipc::mach_port_destruct(1, mp.port, -1, 0);
        }
    }
}

pub extern "C" fn cf_mach_port_create_runloop_source(
    alloc: *const c_void,
    mp_ptr: *mut c_void,
    order: isize,
) -> *mut c_void {
    let Some(mp) = as_mach_port(mp_ptr) else { return std::ptr::null_mut(); };
    if mp.invalidated.load(Ordering::Acquire) {
        return std::ptr::null_mut();
    }
    let src = cf_runloop_source_create(alloc, order, std::ptr::null());
    if let Some(s) = as_source(src) {
        s.mach_port_obj.store(mp_ptr as usize, Ordering::Release);
    }
    mp.runloop_source.store(src as usize, Ordering::Release);
    src
}

pub fn register_runloop_symbols(syms: &mut HashMap<&'static str, usize>) {
    syms.insert("_CFRunLoopGetMain", cf_runloop_get_main as *const () as usize);
    syms.insert("_CFRunLoopGetCurrent", cf_runloop_get_current as *const () as usize);
    syms.insert("_CFRunLoopCopyCurrentMode", cf_runloop_copy_current_mode as *const () as usize);
    syms.insert("_CFRunLoopRunInMode", cf_runloop_run_in_mode as *const () as usize);
    syms.insert("_CFRunLoopRun", cf_runloop_run as *const () as usize);
    syms.insert("_CFRunLoopStop", cf_runloop_stop as *const () as usize);
    syms.insert("_CFRunLoopWakeUp", cf_runloop_wake_up as *const () as usize);
    syms.insert("_CFRunLoopSourceCreate", cf_runloop_source_create as *const () as usize);
    syms.insert("_CFRunLoopSourceSignal", cf_runloop_source_signal as *const () as usize);
    syms.insert("_CFRunLoopSourceInvalidate", cf_runloop_source_invalidate as *const () as usize);
    syms.insert("_CFRunLoopAddSource", cf_runloop_add_source as *const () as usize);
    syms.insert("_CFRunLoopRemoveSource", cf_runloop_remove_source as *const () as usize);
    syms.insert("_CFRunLoopContainsSource", cf_runloop_contains_source as *const () as usize);
    syms.insert("_CFRunLoopTimerCreate", cf_runloop_timer_create as *const () as usize);
    syms.insert("_CFRunLoopTimerCreateWithHandler", cf_runloop_timer_create_with_handler as *const () as usize);
    syms.insert("_CFRunLoopTimerSetNextFireDate", cf_runloop_timer_set_next_fire as *const () as usize);
    syms.insert("_CFRunLoopTimerSetTolerance", cf_runloop_timer_set_tolerance as *const () as usize);
    syms.insert("_CFRunLoopTimerInvalidate", cf_runloop_timer_invalidate as *const () as usize);
    syms.insert("_CFRunLoopAddTimer", cf_runloop_add_timer as *const () as usize);
    syms.insert("_CFRunLoopRemoveTimer", cf_runloop_remove_timer as *const () as usize);
    syms.insert("_CFRunLoopContainsTimer", cf_runloop_contains_timer as *const () as usize);
    syms.insert("_CFRunLoopObserverCreate", cf_runloop_observer_create as *const () as usize);
    syms.insert("_CFRunLoopObserverCreateWithHandler", cf_runloop_observer_create_with_handler as *const () as usize);
    syms.insert("_CFRunLoopObserverInvalidate", cf_runloop_observer_invalidate as *const () as usize);
    syms.insert("_CFRunLoopAddObserver", cf_runloop_add_observer as *const () as usize);
    syms.insert("_CFRunLoopRemoveObserver", cf_runloop_remove_observer as *const () as usize);
    syms.insert("_CFRunLoopContainsObserver", cf_runloop_contains_observer as *const () as usize);
    syms.insert("_CFRunLoopPerformBlock", cf_runloop_perform_block as *const () as usize);
    syms.insert("_CFMachPortCreate", cf_mach_port_create as *const () as usize);
    syms.insert("_CFMachPortGetPort", cf_mach_port_get_port as *const () as usize);
    syms.insert("_CFMachPortInvalidate", cf_mach_port_invalidate as *const () as usize);
    syms.insert("_CFMachPortCreateRunLoopSource", cf_mach_port_create_runloop_source as *const () as usize);
    syms.insert("_pthread_main_np", darwin_pthread_main_np as *const () as usize);
}
