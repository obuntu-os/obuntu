//! CFRunLoop. The thread's run loop waits on epoll, with an eventfd so other threads can wake it.
//! Timers, version-0 sources and observers run in order: timers, sources, then the wait.

use super::{
    alloc_obj, export_cell, header, release, retain, CFTypeRef, TYPE_FILE_DESCRIPTOR, TYPE_RL_OBSERVER, TYPE_RL_SOURCE, TYPE_RL_TIMER,
    TYPE_RUNLOOP,
};
use std::cell::Cell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

const RUN_FINISHED: i32 = 1;
const RUN_STOPPED: i32 = 2;
const RUN_TIMED_OUT: i32 = 3;
const RUN_HANDLED: i32 = 4;

const ACT_ENTRY: usize = 1 << 0;
const ACT_BEFORE_TIMERS: usize = 1 << 1;
const ACT_BEFORE_SOURCES: usize = 1 << 2;
const ACT_BEFORE_WAITING: usize = 1 << 5;
const ACT_AFTER_WAITING: usize = 1 << 6;
const ACT_EXIT: usize = 1 << 7;

const EPOLLIN: u32 = 1;
const EPOLL_CTL_ADD: i32 = 1;

#[repr(C, packed)]
struct EpollEvent {
    events: u32,
    data: u64,
}

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

const POLLIN: i16 = 0x0001;
const POLLOUT: i16 = 0x0004;
const POLLERR: i16 = 0x0008;
const POLLHUP: i16 = 0x0010;
const POLLNVAL: i16 = 0x0020;

extern "C" {
    fn epoll_create1(flags: i32) -> i32;
    fn epoll_ctl(epfd: i32, op: i32, fd: i32, event: *mut EpollEvent) -> i32;
    fn epoll_wait(epfd: i32, events: *mut EpollEvent, maxevents: i32, timeout: i32) -> i32;
    fn eventfd(init: u32, flags: i32) -> i32;
    fn poll(fds: *mut PollFd, nfds: usize, timeout: i32) -> i32;
    fn read(fd: i32, buf: *mut c_void, count: usize) -> isize;
    fn write(fd: i32, buf: *const c_void, count: usize) -> isize;
    fn close(fd: i32) -> i32;
}

static GRAPH: Mutex<()> = Mutex::new(());

fn with_graph<T>(f: impl FnOnce() -> T) -> T {
    let _g = GRAPH.lock().unwrap_or_else(|e| e.into_inner());
    f()
}

#[repr(C)]
struct SourceCtx {
    version: i64,
    info: *mut c_void,
    retain: Option<extern "C" fn(*const c_void) -> *const c_void>,
    release: Option<extern "C" fn(*const c_void)>,
    copy_description: Option<extern "C" fn(*const c_void) -> CFTypeRef>,
    equal: Option<extern "C" fn(*const c_void, *const c_void) -> u8>,
    hash: Option<extern "C" fn(*const c_void) -> u64>,
    schedule: Option<extern "C" fn(*mut c_void, CFTypeRef, CFTypeRef)>,
    cancel: Option<extern "C" fn(*mut c_void, CFTypeRef, CFTypeRef)>,
    perform: Option<extern "C" fn(*mut c_void)>,
}

#[repr(C)]
pub(super) struct TimerCtx {
    version: i64,
    info: *mut c_void,
    retain: Option<extern "C" fn(*const c_void) -> *const c_void>,
    release: Option<extern "C" fn(*const c_void)>,
    copy_description: Option<extern "C" fn(*const c_void) -> CFTypeRef>,
}

#[repr(C)]
struct SourceObj {
    _hdr: super::Header,
    order: i64,
    valid: bool,
    signaled: bool,
    info: *mut c_void,
    perform: Option<extern "C" fn(*mut c_void)>,
    schedule: Option<extern "C" fn(*mut c_void, CFTypeRef, CFTypeRef)>,
    cancel: Option<extern "C" fn(*mut c_void, CFTypeRef, CFTypeRef)>,
    release_info: Option<extern "C" fn(*const c_void)>,
}

#[repr(C)]
struct TimerObj {
    _hdr: super::Header,
    fire: f64,
    interval: f64,
    valid: bool,
    order: i64,
    info: *mut c_void,
    callback: Option<extern "C" fn(CFTypeRef, *mut c_void)>,
    release_info: Option<extern "C" fn(*const c_void)>,
    tolerance: f64,
}

#[repr(C)]
struct ObsObj {
    _hdr: super::Header,
    activities: usize,
    repeats: bool,
    valid: bool,
    order: i64,
    info: *mut c_void,
    callback: Option<extern "C" fn(CFTypeRef, usize, *mut c_void)>,
    release_info: Option<extern "C" fn(*const c_void)>,
}

struct Reg {
    item: CFTypeRef,
    mode: String,
    common: bool,
}

#[repr(C)]
struct RlObj {
    _hdr: super::Header,
    epfd: i32,
    efd: i32,
    stopped: AtomicBool,
    depth: AtomicU64,
    sources: Vec<Reg>,
    timers: Vec<Reg>,
    observers: Vec<Reg>,
    common_modes: Vec<String>,
    current_mode: String,
}

thread_local! {
    static CURRENT: Cell<usize> = const { Cell::new(0) };
}
static MAIN: AtomicU64 = AtomicU64::new(0);

fn default_mode_name() -> &'static str {
    "kCFRunLoopDefaultMode"
}
fn common_modes_name() -> &'static str {
    "kCFRunLoopCommonModes"
}

fn mode_obj(name: &'static str) -> CFTypeRef {
    super::string::immortal(name)
}

pub(super) fn default_mode() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    *S.get_or_init(|| mode_obj(default_mode_name()) as usize) as CFTypeRef
}
fn common_mode() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    *S.get_or_init(|| mode_obj(common_modes_name()) as usize) as CFTypeRef
}

fn mode_name(mode: CFTypeRef) -> String {
    super::string::to_string(mode).unwrap_or_else(|| default_mode_name().into())
}

fn wake(fd: i32) {
    if fd < 0 {
        return;
    }
    let one: u64 = 1;
    unsafe { write(fd, &one as *const u64 as *const c_void, 8) };
}
fn drain(fd: i32) {
    if fd < 0 {
        return;
    }
    let mut buf = [0u8; 8];
    unsafe { read(fd, buf.as_mut_ptr() as *mut c_void, 8) };
}

fn make_rl() -> CFTypeRef {
    let (epfd, efd) = unsafe {
        let epfd = epoll_create1(0x80000);
        let efd = eventfd(0, 0x80000 | 0x800);
        if epfd >= 0 && efd >= 0 {
            let mut ev = EpollEvent { events: EPOLLIN, data: 1 };
            epoll_ctl(epfd, EPOLL_CTL_ADD, efd, &mut ev);
        }
        (epfd, efd)
    };
    alloc_obj(RlObj {
        _hdr: header(TYPE_RUNLOOP, true, false),
        epfd,
        efd,
        stopped: AtomicBool::new(false),
        depth: AtomicU64::new(0),
        sources: Vec::new(),
        timers: Vec::new(),
        observers: Vec::new(),
        common_modes: vec![default_mode_name().into()],
        current_mode: String::new(),
    }) as CFTypeRef
}

fn main_rl() -> CFTypeRef {
    let m = MAIN.load(Ordering::Acquire);
    if m != 0 {
        return m as CFTypeRef;
    }
    let fresh = make_rl();
    match MAIN.compare_exchange(0, fresh as u64, Ordering::SeqCst, Ordering::SeqCst) {
        Ok(_) => fresh,
        Err(existing) => existing as CFTypeRef,
    }
}

fn current_rl() -> CFTypeRef {
    CURRENT.with(|c| {
        let existing = c.get();
        if existing != 0 {
            return existing as CFTypeRef;
        }
        let rl = if crate::frameworks::dispatch::on_main_thread() {
            main_rl()
        } else {
            make_rl()
        };
        c.set(rl as usize);
        rl
    })
}

fn rl(p: CFTypeRef) -> Option<&'static mut RlObj> {
    if super::type_id(p) != TYPE_RUNLOOP as usize {
        return None;
    }
    Some(unsafe { &mut *(p as *mut RlObj) })
}
fn source(p: CFTypeRef) -> Option<&'static mut SourceObj> {
    if super::type_id(p) != TYPE_RL_SOURCE as usize {
        return None;
    }
    Some(unsafe { &mut *(p as *mut SourceObj) })
}
fn timer(p: CFTypeRef) -> Option<&'static mut TimerObj> {
    if super::type_id(p) != TYPE_RL_TIMER as usize {
        return None;
    }
    Some(unsafe { &mut *(p as *mut TimerObj) })
}
fn observer(p: CFTypeRef) -> Option<&'static mut ObsObj> {
    if super::type_id(p) != TYPE_RL_OBSERVER as usize {
        return None;
    }
    Some(unsafe { &mut *(p as *mut ObsObj) })
}

fn mode_matches(reg: &Reg, mode: &str, common: &[String]) -> bool {
    if reg.common {
        common.iter().any(|m| m == mode)
    } else {
        reg.mode == mode
    }
}

fn emit(rlp: CFTypeRef, mode: &str, activity: usize) {
    let calls = with_graph(|| {
        let Some(r) = rl(rlp) else { return Vec::new() };
        let mut calls: Vec<(CFTypeRef, extern "C" fn(CFTypeRef, usize, *mut c_void), *mut c_void, bool)> = Vec::new();
        for reg in r.observers.iter() {
            if !mode_matches(reg, mode, &r.common_modes) {
                continue;
            }
            if calls.iter().any(|(it, _, _, _)| *it == reg.item) {
                continue;
            }
            if let Some(o) = observer(reg.item) {
                if o.valid && o.activities & activity != 0 {
                    if let Some(cb) = o.callback {
                        calls.push((reg.item, cb, o.info, !o.repeats));
                    }
                }
            }
        }
        calls.sort_by_key(|(item, _, _, _)| observer(*item).map(|o| o.order).unwrap_or(0));
        calls
    });
    for (item, cb, info, once) in calls {
        cb(item, activity, info);
        if once {
            invalidate_observer(item);
        }
    }
}

fn fire_timers(rlp: CFTypeRef, mode: &str, now: f64) {
    let due = with_graph(|| {
        let Some(r) = rl(rlp) else { return Vec::new() };
        let mut due = Vec::new();
        for reg in r.timers.iter() {
            if !mode_matches(reg, mode, &r.common_modes) {
                continue;
            }
            if let Some(t) = timer(reg.item) {
                if t.valid && t.fire <= now {
                    if let Some(cb) = t.callback {
                        due.push((reg.item, cb, t.info, t.order, t.interval, t.fire));
                    }
                }
            }
        }
        due.sort_by(|a, b| a.3.cmp(&b.3).then(a.5.partial_cmp(&b.5).unwrap_or(std::cmp::Ordering::Equal)));
        for (item, _, _, _, interval, fire) in &due {
            if let Some(t) = timer(*item) {
                if *interval > 0.0 {
                    let mut next = *fire;
                    while next <= now {
                        next += *interval;
                    }
                    t.fire = next;
                } else {
                    t.valid = false;
                }
            }
        }
        due
    });
    for (item, cb, info, _, _, _) in due {
        cb(item, info);
    }
}

fn perform_sources(rlp: CFTypeRef, mode: &str) -> bool {
    let calls = with_graph(|| {
        let Some(r) = rl(rlp) else { return Vec::new() };
        let mut calls = Vec::new();
        for reg in r.sources.iter() {
            if !mode_matches(reg, mode, &r.common_modes) {
                continue;
            }
            if calls.iter().any(|c: &(CFTypeRef, extern "C" fn(*mut c_void), *mut c_void, i64)| c.0 == reg.item) {
                continue;
            }
            if let Some(s) = source(reg.item) {
                if s.valid && s.signaled {
                    s.signaled = false;
                    if let Some(perform) = s.perform {
                        calls.push((reg.item, perform, s.info, s.order));
                    }
                }
            }
        }
        calls.sort_by_key(|c| c.3);
        calls
    });
    let any = !calls.is_empty();
    for (_item, perform, info, _) in calls {
        perform(info);
    }
    any
}

fn next_timer(rlp: CFTypeRef, mode: &str, now: f64) -> Option<f64> {
    with_graph(|| {
        let r = rl(rlp)?;
        let mut best: Option<f64> = None;
        for reg in r.timers.iter() {
            if !mode_matches(reg, mode, &r.common_modes) {
                continue;
            }
            if let Some(t) = timer(reg.item) {
                if t.valid {
                    let wait = (t.fire - now).max(0.0);
                    best = Some(best.map(|b| b.min(wait)).unwrap_or(wait));
                }
            }
        }
        best
    })
}

fn has_waiters(rlp: CFTypeRef, mode: &str) -> bool {
    with_graph(|| {
        let Some(r) = rl(rlp) else { return false };
        let src = r.sources.iter().any(|reg| mode_matches(reg, mode, &r.common_modes) && source(reg.item).is_some_and(|s| s.valid));
        let tim = r.timers.iter().any(|reg| mode_matches(reg, mode, &r.common_modes) && timer(reg.item).is_some_and(|t| t.valid));
        src || tim || has_blocks(rlp, mode)
    })
}

/// Blocks queued with `CFRunLoopPerformBlock`: (run loop, modes, copied block).
/// An empty mode list means "common modes".
struct PendingBlock {
    rl: usize,
    modes: Vec<String>,
    block: usize,
}
static BLOCKS: Mutex<Vec<PendingBlock>> = Mutex::new(Vec::new());

fn block_matches(b: &PendingBlock, rlp: CFTypeRef, mode: &str, common: &[String]) -> bool {
    b.rl == rlp as usize && b.modes.iter().any(|m| m == mode || (m == common_modes_name() && common.iter().any(|c| c == mode)))
}
fn has_blocks(rlp: CFTypeRef, mode: &str) -> bool {
    let common = rl(rlp).map(|r| r.common_modes.clone()).unwrap_or_default();
    BLOCKS.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|b| block_matches(b, rlp, mode, &common))
}
/// Run (and release) the blocks queued for this run loop and mode, in order.
fn run_blocks(rlp: CFTypeRef, mode: &str) -> bool {
    let common = with_graph(|| rl(rlp).map(|r| r.common_modes.clone()).unwrap_or_default());
    let ready: Vec<usize> = {
        let mut g = BLOCKS.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Vec::new();
        g.retain(|b| {
            if block_matches(b, rlp, mode, &common) {
                out.push(b.block);
                false
            } else {
                true
            }
        });
        out
    };
    for b in &ready {
        crate::frameworks::blocks::invoke(*b as *mut u8);
        crate::frameworks::blocks::release(*b as *mut u8);
    }
    !ready.is_empty()
}

/// `CFRunLoopPerformBlock(rl, mode, block)`: `mode` is a mode name or an array of them.
pub(super) unsafe extern "C" fn cf_run_loop_perform_block(rlp: CFTypeRef, mode: CFTypeRef, block: *const u8) {
    if block.is_null() || rl(rlp).is_none() {
        return;
    }
    let modes: Vec<String> = if super::type_id(mode) == super::TYPE_ARRAY as usize {
        super::bridge::arr_values(mode).into_iter().filter_map(super::string::to_string).collect()
    } else if let Some(items) = super::foreign::array_items(mode) {
        let out: Vec<String> = items.into_iter().filter_map(super::string::to_string).collect();
        if out.is_empty() { vec![default_mode_name().into()] } else { out }
    } else {
        vec![mode_name(mode)]
    };
    let copy = crate::frameworks::blocks::copy(block);
    BLOCKS.lock().unwrap_or_else(|e| e.into_inner()).push(PendingBlock { rl: rlp as usize, modes, block: copy as usize });
    if let Some(r) = rl(rlp) {
        wake(r.efd);
    }
}
pub(super) unsafe extern "C" fn cf_run_loop_timer_set_tolerance(t: CFTypeRef, tol: f64) {
    with_graph(|| {
        if let Some(t) = timer(t) {
            t.tolerance = tol.max(0.0);
        }
    })
}
pub(super) unsafe extern "C" fn cf_run_loop_timer_get_tolerance(t: CFTypeRef) -> f64 {
    with_graph(|| timer(t).map(|t| t.tolerance).unwrap_or(0.0))
}
pub(super) unsafe extern "C" fn cf_run_loop_timer_get_interval(t: CFTypeRef) -> f64 {
    with_graph(|| timer(t).map(|t| t.interval).unwrap_or(0.0))
}
pub(super) unsafe extern "C" fn cf_run_loop_timer_does_repeat(t: CFTypeRef) -> u8 {
    with_graph(|| u8::from(timer(t).map(|t| t.interval > 0.0).unwrap_or(false)))
}
pub(super) unsafe extern "C" fn cf_run_loop_is_waiting(rlp: CFTypeRef) -> u8 {
    u8::from(rl(rlp).map(|r| r.depth.load(Ordering::SeqCst) > 0).unwrap_or(false))
}

pub fn wake_main() {
    let m = MAIN.load(Ordering::SeqCst);
    if m != 0 {
        if let Some(r) = rl(m as CFTypeRef) {
            wake(r.efd);
        }
    }
}

pub fn main_running() -> bool {
    let m = MAIN.load(Ordering::SeqCst);
    if m == 0 {
        return false;
    }
    rl(m as CFTypeRef).map(|r| r.depth.load(Ordering::SeqCst) > 0).unwrap_or(false)
}

fn wake_known_loops() {
    wake_main();
    CURRENT.with(|c| {
        let cur = c.get();
        if cur != 0 && cur as u64 != MAIN.load(Ordering::SeqCst) {
            if let Some(r) = rl(cur as CFTypeRef) {
                wake(r.efd);
            }
        }
    });
}

fn has_signaled_source(rlp: CFTypeRef, mode: &str) -> bool {
    with_graph(|| {
        let Some(r) = rl(rlp) else { return false };
        r.sources.iter().any(|reg| {
            mode_matches(reg, mode, &r.common_modes)
                && source(reg.item).is_some_and(|s| s.valid && s.signaled)
        })
    })
}

fn run_in_mode(rlp: CFTypeRef, mode: CFTypeRef, seconds: f64, return_after: bool) -> i32 {
    let name = mode_name(mode);
    let forever = seconds > 1.0e8;
    let start = super::date::absolute_now();
    let Some(r0) = rl(rlp) else { return RUN_FINISHED };
    let is_main_rl = rlp as u64 == MAIN.load(Ordering::SeqCst);
    r0.depth.fetch_add(1, Ordering::SeqCst);
    r0.stopped.store(false, Ordering::SeqCst);
    let prev_mode = with_graph(|| {
        if let Some(r) = rl(rlp) {
            std::mem::replace(&mut r.current_mode, name.clone())
        } else {
            String::new()
        }
    });
    emit(rlp, &name, ACT_ENTRY);
    let mut spins = 0;
    let result = loop {
        spins += 1;
        if spins > 100_000 {
            break RUN_TIMED_OUT;
        }
        if r0.stopped.load(Ordering::SeqCst) {
            break RUN_STOPPED;
        }
        let now = super::date::absolute_now();
        let elapsed = now - start;
        // Even a zero-second run makes one pass over timers, sources and the main queue.
        if spins > 1 && !forever && elapsed >= seconds {
            break RUN_TIMED_OUT;
        }
        emit(rlp, &name, ACT_BEFORE_TIMERS);
        fire_timers(rlp, &name, now);
        if r0.stopped.load(Ordering::SeqCst) {
            break RUN_STOPPED;
        }
        emit(rlp, &name, ACT_BEFORE_SOURCES);
        let ran_blocks = run_blocks(rlp, &name);
        let ran_dispatch = if is_main_rl { crate::frameworks::dispatch::drain_main_queue() } else { false };
        let handled = perform_sources(rlp, &name) || ran_blocks || ran_dispatch;
        if return_after && handled {
            break RUN_HANDLED;
        }
        if r0.stopped.load(Ordering::SeqCst) {
            break RUN_STOPPED;
        }
        if !has_waiters(rlp, &name) && !(is_main_rl && crate::frameworks::dispatch::has_main_queue_jobs()) {
            break RUN_FINISHED;
        }
        let now = super::date::absolute_now();
        let elapsed = now - start;
        if !forever && elapsed >= seconds {
            break RUN_TIMED_OUT;
        }
        if seconds <= 0.0 && !forever {
            break RUN_TIMED_OUT;
        }
        // Check for already-ready work BEFORE emitting ACT_BEFORE_WAITING.
        if has_signaled_source(rlp, &name)
            || has_blocks(rlp, &name)
            || (is_main_rl && crate::frameworks::dispatch::has_main_queue_jobs())
            || next_timer(rlp, &name, now).is_some_and(|w| w <= 0.0)
        {
            continue;
        }
        emit(rlp, &name, ACT_BEFORE_WAITING);
        // Observers (like Chromium's PreWaitObserver) expect ACT_BEFORE_WAITING and
        // ACT_AFTER_WAITING to always fire in matched pairs. If work became ready
        // during ACT_BEFORE_WAITING, skip epoll_wait (ms=0) and still emit ACT_AFTER_WAITING.
        let skip_wait = r0.stopped.load(Ordering::SeqCst)
            || has_signaled_source(rlp, &name)
            || has_blocks(rlp, &name)
            || (is_main_rl && crate::frameworks::dispatch::has_main_queue_jobs());
        let now2 = super::date::absolute_now();
        let remain = if forever { f64::MAX } else { (seconds - (now2 - start)).max(0.0) };
        let timer_wait = next_timer(rlp, &name, now2);
        let skip_wait = skip_wait || timer_wait.is_some_and(|w| w <= 0.0);
        if !skip_wait {
            let mut ms = if forever { i32::MAX } else { ((remain * 1000.0).ceil() as i64).clamp(0, i32::MAX as i64) as i32 };
            if let Some(t) = timer_wait {
                let tms = ((t * 1000.0).ceil() as i64).clamp(0, i32::MAX as i64) as i32;
                ms = ms.min(tms);
            }
            if forever && timer_wait.is_none() {
                ms = -1;
            }
            if r0.epfd >= 0 {
                let mut ev = EpollEvent { events: 0, data: 0 };
                let n = unsafe { epoll_wait(r0.epfd, &mut ev, 1, ms) };
                if n > 0 {
                    drain(r0.efd);
                }
            }
        }
        emit(rlp, &name, ACT_AFTER_WAITING);
    };
    emit(rlp, &name, ACT_EXIT);
    r0.stopped.store(false, Ordering::SeqCst);
    r0.depth.fetch_sub(1, Ordering::SeqCst);
    with_graph(|| {
        if let Some(r) = rl(rlp) {
            r.current_mode = prev_mode;
        }
    });
    super::drain_autorelease();
    result
}

fn invalidate_source(p: CFTypeRef) {
    let cancels = with_graph(|| {
        let Some(s) = source(p) else { return (None, std::ptr::null_mut(), Vec::new()) };
        s.valid = false;
        s.signaled = false;
        let info = s.info;
        let cancel = s.cancel;
        // Detach from every run loop. Run loops are few; scan the current and main.
        let mut found = Vec::new();
        for rl_ptr in [current_rl() as u64, MAIN.load(Ordering::SeqCst)] {
            if rl_ptr == 0 {
                continue;
            }
            if let Some(r) = rl(rl_ptr as CFTypeRef) {
                let mut i = 0;
                while i < r.sources.len() {
                    if r.sources[i].item == p {
                        let reg = r.sources.remove(i);
                        found.push((rl_ptr as CFTypeRef, reg.mode, reg.common));
                        release(p);
                    } else {
                        i += 1;
                    }
                }
            }
        }
        (cancel, info, found)
    });
    let (cancel, info, found) = cancels;
    if let Some(cancel) = cancel {
        for (rlp, mode, common) in found {
            let mode_ref = if common { common_mode() } else { super::string::from_str(&mode) };
            cancel(info, rlp, mode_ref);
            if !common {
                release(mode_ref);
            }
        }
    }
    with_graph(|| {
        if let Some(s) = source(p) {
            if let Some(rel) = s.release_info {
                let info = s.info;
                s.release_info = None;
                rel(info);
            }
        }
    });
}

fn invalidate_timer(p: CFTypeRef) {
    with_graph(|| {
        if let Some(t) = timer(p) {
            t.valid = false;
            if let Some(rel) = t.release_info {
                let info = t.info;
                t.release_info = None;
                rel(info);
            }
        }
        for rl_ptr in [current_rl() as u64, MAIN.load(Ordering::SeqCst)] {
            if rl_ptr == 0 {
                continue;
            }
            if let Some(r) = rl(rl_ptr as CFTypeRef) {
                let before = r.timers.len();
                r.timers.retain(|reg| reg.item != p);
                let removed = before - r.timers.len();
                for _ in 0..removed {
                    release(p);
                }
            }
        }
    });
}

fn invalidate_observer(p: CFTypeRef) {
    with_graph(|| {
        if let Some(o) = observer(p) {
            o.valid = false;
            if let Some(rel) = o.release_info {
                let info = o.info;
                o.release_info = None;
                rel(info);
            }
        }
        for rl_ptr in [current_rl() as u64, MAIN.load(Ordering::SeqCst)] {
            if rl_ptr == 0 {
                continue;
            }
            if let Some(r) = rl(rl_ptr as CFTypeRef) {
                let before = r.observers.len();
                r.observers.retain(|reg| reg.item != p);
                let removed = before - r.observers.len();
                for _ in 0..removed {
                    release(p);
                }
            }
        }
    });
}

pub(super) fn destroy(p: CFTypeRef) {
    match super::type_id(p) as u16 {
        TYPE_RUNLOOP => {
            let o = unsafe { Box::from_raw(p as *mut RlObj) };
            if o.epfd >= 0 {
                unsafe { close(o.epfd) };
            }
            if o.efd >= 0 {
                unsafe { close(o.efd) };
            }
        }
        TYPE_RL_SOURCE => unsafe { drop(Box::from_raw(p as *mut SourceObj)) },
        TYPE_RL_TIMER => unsafe { drop(Box::from_raw(p as *mut TimerObj)) },
        TYPE_RL_OBSERVER => unsafe { drop(Box::from_raw(p as *mut ObsObj)) },
        TYPE_FILE_DESCRIPTOR => destroy_file_desc(p),
        _ => {}
    }
}

fn cell(slot: &'static AtomicU64, obj: CFTypeRef) -> u64 {
    export_cell(slot, obj)
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    match n {
        "kCFRunLoopDefaultMode" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, default_mode()))
        }
        "kCFRunLoopCommonModes" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, common_mode()))
        }
        "CFRunLoopGetTypeID" => Some(cf_run_loop_get_type_id as u64),
        "CFRunLoopGetCurrent" => Some(cf_run_loop_get_current as u64),
        "CFRunLoopGetMain" => Some(cf_run_loop_get_main as u64),
        "CFRunLoopRun" => Some(cf_run_loop_run as u64),
        "CFRunLoopRunInMode" => Some(cf_run_loop_run_in_mode as u64),
        "CFRunLoopWakeUp" => Some(cf_run_loop_wake_up as u64),
        "CFRunLoopStop" => Some(cf_run_loop_stop as u64),
        "CFRunLoopCopyCurrentMode" => Some(cf_run_loop_copy_current_mode as u64),
        "CFRunLoopAddCommonMode" => Some(cf_run_loop_add_common_mode as u64),
        "CFRunLoopSourceGetTypeID" => Some(cf_run_loop_source_get_type_id as u64),
        "CFRunLoopSourceCreate" => Some(cf_run_loop_source_create as u64),
        "CFRunLoopAddSource" => Some(cf_run_loop_add_source as u64),
        "CFRunLoopRemoveSource" => Some(cf_run_loop_remove_source as u64),
        "CFRunLoopSourceSignal" => Some(cf_run_loop_source_signal as u64),
        "CFRunLoopSourceInvalidate" => Some(cf_run_loop_source_invalidate as u64),
        "CFRunLoopSourceIsValid" => Some(cf_run_loop_source_is_valid as u64),
        "CFRunLoopTimerGetTypeID" => Some(cf_run_loop_timer_get_type_id as u64),
        "CFRunLoopTimerCreate" => Some(cf_run_loop_timer_create as u64),
        "CFRunLoopTimerCreateWithHandler" => Some(cf_run_loop_timer_create_with_handler as u64),
        "CFRunLoopAddTimer" => Some(cf_run_loop_add_timer as u64),
        "CFRunLoopRemoveTimer" => Some(cf_run_loop_remove_timer as u64),
        "CFRunLoopTimerInvalidate" => Some(cf_run_loop_timer_invalidate as u64),
        "CFRunLoopTimerIsValid" => Some(cf_run_loop_timer_is_valid as u64),
        "CFRunLoopTimerGetNextFireDate" => Some(cf_run_loop_timer_get_next as u64),
        "CFRunLoopTimerSetNextFireDate" => Some(cf_run_loop_timer_set_next as u64),
        "CFRunLoopObserverGetTypeID" => Some(cf_run_loop_observer_get_type_id as u64),
        "CFRunLoopObserverCreate" => Some(cf_run_loop_observer_create as u64),
        "CFRunLoopObserverCreateWithHandler" => Some(cf_run_loop_observer_create_with_handler as u64),
        "CFRunLoopAddObserver" => Some(cf_run_loop_add_observer as u64),
        "CFRunLoopRemoveObserver" => Some(cf_run_loop_remove_observer as u64),
        "CFRunLoopContainsObserver" => Some(cf_run_loop_contains_observer as u64),
        "CFRunLoopContainsTimer" => Some(cf_run_loop_contains_timer as u64),
        "CFRunLoopContainsSource" => Some(cf_run_loop_contains_source as u64),
        "CFRunLoopObserverInvalidate" => Some(cf_run_loop_observer_invalidate as u64),
        "CFRunLoopObserverIsValid" => Some(cf_run_loop_observer_is_valid as u64),
        "CFRunLoopPerformBlock" => Some(cf_run_loop_perform_block as u64),
        "CFRunLoopTimerSetTolerance" => Some(cf_run_loop_timer_set_tolerance as u64),
        "CFRunLoopTimerGetTolerance" => Some(cf_run_loop_timer_get_tolerance as u64),
        "CFRunLoopTimerGetInterval" => Some(cf_run_loop_timer_get_interval as u64),
        "CFRunLoopTimerDoesRepeat" => Some(cf_run_loop_timer_does_repeat as u64),
        "CFRunLoopIsWaiting" => Some(cf_run_loop_is_waiting as u64),
        "CFFileDescriptorGetTypeID" => Some(cf_file_desc_get_type_id as u64),
        "CFFileDescriptorCreate" => Some(cf_file_desc_create as u64),
        "CFFileDescriptorGetNativeDescriptor" => Some(cf_file_desc_get_native as u64),
        "CFFileDescriptorGetContext" => Some(cf_file_desc_get_context as u64),
        "CFFileDescriptorEnableCallBacks" => Some(cf_file_desc_enable as u64),
        "CFFileDescriptorDisableCallBacks" => Some(cf_file_desc_disable as u64),
        "CFFileDescriptorInvalidate" => Some(cf_file_desc_invalidate as u64),
        "CFFileDescriptorIsValid" => Some(cf_file_desc_is_valid as u64),
        "CFFileDescriptorCreateRunLoopSource" => Some(cf_file_desc_create_source as u64),
        _ => None,
    }
}

pub(super) unsafe extern "C" fn cf_run_loop_get_type_id() -> usize {
    TYPE_RUNLOOP as usize
}
pub(super) unsafe extern "C" fn cf_run_loop_get_current() -> CFTypeRef {
    current_rl()
}
pub(super) unsafe extern "C" fn cf_run_loop_get_main() -> CFTypeRef {
    let m = main_rl();
    if crate::frameworks::dispatch::on_main_thread() {
        CURRENT.with(|c| c.set(m as usize));
    }
    m
}
pub(super) unsafe extern "C" fn cf_run_loop_run() {
    let rl = current_rl();
    loop {
        let r = run_in_mode(rl, default_mode(), f64::MAX, false);
        if r == RUN_STOPPED || r == RUN_FINISHED {
            break;
        }
    }
}
pub(super) unsafe extern "C" fn cf_run_loop_run_in_mode(mode: CFTypeRef, seconds: f64, return_after: u8) -> i32 {
    run_in_mode(current_rl(), mode, seconds, return_after != 0)
}
pub(super) unsafe extern "C" fn cf_run_loop_wake_up(p: CFTypeRef) {
    if let Some(r) = rl(p) {
        wake(r.efd);
    }
}
pub(super) unsafe extern "C" fn cf_run_loop_stop(p: CFTypeRef) {
    if let Some(r) = rl(p) {
        if r.depth.load(Ordering::SeqCst) > 0 {
            r.stopped.store(true, Ordering::SeqCst);
            wake(r.efd);
        }
    }
}
pub(super) unsafe extern "C" fn cf_run_loop_copy_current_mode(p: CFTypeRef) -> CFTypeRef {
    with_graph(|| {
        rl(p).and_then(|r| if r.current_mode.is_empty() { None } else { Some(super::string::from_str(&r.current_mode)) }).unwrap_or(std::ptr::null())
    })
}
pub(super) unsafe extern "C" fn cf_run_loop_add_common_mode(p: CFTypeRef, mode: CFTypeRef) {
    let name = mode_name(mode);
    with_graph(|| {
        if let Some(r) = rl(p) {
            if !r.common_modes.iter().any(|m| m == &name) {
                r.common_modes.push(name);
            }
        }
    });
}
pub(super) unsafe extern "C" fn cf_run_loop_source_get_type_id() -> usize {
    TYPE_RL_SOURCE as usize
}
/// A version-0 source whose perform function is `perform(info)`.
pub(super) fn source_with_perform(info: *mut std::ffi::c_void, perform: extern "C" fn(*mut std::ffi::c_void), order: i64) -> CFTypeRef {
    let ctx = Box::leak(Box::new(SourceCtx {
        version: 0,
        info,
        retain: None,
        release: None,
        copy_description: None,
        equal: None,
        hash: None,
        schedule: None,
        cancel: None,
        perform: Some(perform),
    }));
    unsafe { cf_run_loop_source_create(std::ptr::null(), order, ctx) }
}

pub(super) unsafe extern "C" fn cf_run_loop_source_create(_a: CFTypeRef, order: i64, ctx: *const SourceCtx) -> CFTypeRef {
    if ctx.is_null() {
        return std::ptr::null();
    }
    let ctx = std::ptr::read_unaligned(ctx);
    if ctx.version != 0 {
        return std::ptr::null();
    }
    let info = match ctx.retain {
        Some(f) => f(ctx.info) as *mut c_void,
        None => ctx.info,
    };
    alloc_obj(SourceObj {
        _hdr: header(TYPE_RL_SOURCE, false, false),
        order,
        valid: true,
        signaled: false,
        info,
        perform: ctx.perform,
        schedule: ctx.schedule,
        cancel: ctx.cancel,
        release_info: ctx.release,
    }) as CFTypeRef
}
pub(super) unsafe extern "C" fn cf_run_loop_add_source(rlp: CFTypeRef, src: CFTypeRef, mode: CFTypeRef) {
    let name = mode_name(mode);
    let common = name == common_modes_name();
    let schedule = with_graph(|| {
        let Some(r) = rl(rlp) else { return None };
        if source(src).is_none() {
            return None;
        }
        if r.sources.iter().any(|reg| reg.item == src && (reg.common == common) && (common || reg.mode == name)) {
            return None;
        }
        retain(src);
        r.sources.push(Reg { item: src, mode: if common { String::new() } else { name.clone() }, common });
        source(src).and_then(|s| s.schedule.map(|f| (f, s.info)))
    });
    if let Some((f, info)) = schedule {
        let mode_ref = if common { common_mode() } else { mode };
        f(info, rlp, mode_ref);
    }
}
pub(super) unsafe extern "C" fn cf_run_loop_remove_source(rlp: CFTypeRef, src: CFTypeRef, mode: CFTypeRef) {
    let name = mode_name(mode);
    let common = name == common_modes_name();
    let cancel = with_graph(|| {
        let Some(r) = rl(rlp) else { return None };
        if let Some(i) = r.sources.iter().position(|reg| reg.item == src && reg.common == common && (common || reg.mode == name)) {
            r.sources.remove(i);
            release(src);
            return source(src).and_then(|s| s.cancel.map(|f| (f, s.info)));
        }
        None
    });
    if let Some((f, info)) = cancel {
        f(info, rlp, mode);
    }
}
pub(super) unsafe extern "C" fn cf_run_loop_source_signal(src: CFTypeRef) {
    let mut signaled = false;
    with_graph(|| {
        if let Some(s) = source(src) {
            if s.valid {
                s.signaled = true;
                signaled = true;
            }
        }
    });
    if signaled {
        wake_known_loops();
    }
}
pub(super) unsafe extern "C" fn cf_run_loop_source_invalidate(src: CFTypeRef) {
    invalidate_source(src);
}
pub(super) unsafe extern "C" fn cf_run_loop_source_is_valid(src: CFTypeRef) -> u8 {
    u8::from(with_graph(|| source(src).is_some_and(|s| s.valid)))
}
pub(super) unsafe extern "C" fn cf_run_loop_timer_get_type_id() -> usize {
    TYPE_RL_TIMER as usize
}
pub(super) unsafe extern "C" fn cf_run_loop_timer_create(
    _a: CFTypeRef,
    fire: f64,
    interval: f64,
    _flags: usize,
    order: i64,
    callback: Option<extern "C" fn(CFTypeRef, *mut c_void)>,
    ctx: *const TimerCtx,
) -> CFTypeRef {
    let (info, release_info) = if ctx.is_null() {
        (std::ptr::null_mut(), None)
    } else {
        let ctx = std::ptr::read_unaligned(ctx);
        let info = match ctx.retain {
            Some(f) => f(ctx.info) as *mut c_void,
            None => ctx.info,
        };
        (info, ctx.release)
    };
    alloc_obj(TimerObj {
        _hdr: header(TYPE_RL_TIMER, false, false),
        fire,
        interval: interval.max(0.0),
        valid: true,
        order,
        info,
        callback,
        release_info,
        tolerance: 0.0,
    }) as CFTypeRef
}
extern "C" fn timer_block_trampoline(timer: CFTypeRef, info: *mut c_void) {
    if info.is_null() {
        return;
    }
    let fp = unsafe { ((info as *const u8).add(16) as *const u64).read_unaligned() };
    if fp != 0 {
        let fp = crate::rosetta::bridge::ensure_host_callable(fp);
        let f: extern "C" fn(*mut c_void, CFTypeRef) = unsafe { std::mem::transmute(fp) };
        f(info, timer);
    }
}

extern "C" fn block_release_trampoline(info: *const c_void) {
    if !info.is_null() {
        crate::frameworks::blocks::release(info as *mut u8);
    }
}

pub(super) unsafe extern "C" fn cf_run_loop_timer_create_with_handler(
    a: CFTypeRef,
    fire: f64,
    interval: f64,
    flags: usize,
    order: i64,
    block: *mut u8,
) -> CFTypeRef {
    let copied = if block.is_null() {
        std::ptr::null_mut()
    } else {
        crate::frameworks::blocks::copy(block) as *mut c_void
    };
    let ctx = TimerCtx {
        version: 0,
        info: copied,
        retain: None,
        release: if copied.is_null() { None } else { Some(block_release_trampoline) },
        copy_description: None,
    };
    cf_run_loop_timer_create(a, fire, interval, flags, order, Some(timer_block_trampoline), &ctx)
}

pub(super) unsafe extern "C" fn cf_run_loop_add_timer(rlp: CFTypeRef, t: CFTypeRef, mode: CFTypeRef) {
    let name = mode_name(mode);
    let common = name == common_modes_name();
    with_graph(|| {
        let Some(r) = rl(rlp) else { return };
        if timer(t).is_none() {
            return;
        }
        if r.timers.iter().any(|reg| reg.item == t && reg.common == common && (common || reg.mode == name)) {
            return;
        }
        retain(t);
        r.timers.push(Reg { item: t, mode: if common { String::new() } else { name }, common });
    });
    wake(rl(rlp).map(|r| r.efd).unwrap_or(-1));
}
pub(super) unsafe extern "C" fn cf_run_loop_remove_timer(rlp: CFTypeRef, t: CFTypeRef, mode: CFTypeRef) {
    let name = mode_name(mode);
    let common = name == common_modes_name();
    with_graph(|| {
        let Some(r) = rl(rlp) else { return };
        if let Some(i) = r.timers.iter().position(|reg| reg.item == t && reg.common == common && (common || reg.mode == name)) {
            r.timers.remove(i);
            release(t);
        }
    });
}
pub(super) unsafe extern "C" fn cf_run_loop_contains_observer(rlp: CFTypeRef, obs: CFTypeRef, mode: CFTypeRef) -> u8 {
    let name = mode_name(mode);
    let common = name == common_modes_name();
    let hit = with_graph(|| {
        let Some(r) = rl(rlp) else { return false };
        r.observers.iter().any(|reg| reg.item == obs && reg.common == common && (common || reg.mode == name))
    });
    u8::from(hit)
}
pub(super) unsafe extern "C" fn cf_run_loop_contains_timer(rlp: CFTypeRef, t: CFTypeRef, mode: CFTypeRef) -> u8 {
    let name = mode_name(mode);
    let common = name == common_modes_name();
    let hit = with_graph(|| {
        let Some(r) = rl(rlp) else { return false };
        r.timers.iter().any(|reg| reg.item == t && reg.common == common && (common || reg.mode == name))
    });
    u8::from(hit)
}
pub(super) unsafe extern "C" fn cf_run_loop_contains_source(rlp: CFTypeRef, src: CFTypeRef, mode: CFTypeRef) -> u8 {
    let name = mode_name(mode);
    let common = name == common_modes_name();
    let hit = with_graph(|| {
        let Some(r) = rl(rlp) else { return false };
        r.sources.iter().any(|reg| reg.item == src && reg.common == common && (common || reg.mode == name))
    });
    u8::from(hit)
}
pub(super) unsafe extern "C" fn cf_run_loop_timer_invalidate(t: CFTypeRef) {
    invalidate_timer(t);
}
pub(super) unsafe extern "C" fn cf_run_loop_timer_is_valid(t: CFTypeRef) -> u8 {
    u8::from(with_graph(|| timer(t).is_some_and(|t| t.valid)))
}
pub(super) unsafe extern "C" fn cf_run_loop_timer_get_next(t: CFTypeRef) -> f64 {
    with_graph(|| timer(t).map(|t| t.fire).unwrap_or(0.0))
}
pub(super) unsafe extern "C" fn cf_run_loop_timer_set_next(t: CFTypeRef, fire: f64) {
    with_graph(|| {
        if let Some(t) = timer(t) {
            t.fire = fire;
            t.valid = true;
        }
    });
    wake_known_loops();
}
pub(super) unsafe extern "C" fn cf_run_loop_observer_get_type_id() -> usize {
    TYPE_RL_OBSERVER as usize
}
pub(super) unsafe extern "C" fn cf_run_loop_observer_create(
    _a: CFTypeRef,
    activities: usize,
    repeats: u8,
    order: i64,
    callback: Option<extern "C" fn(CFTypeRef, usize, *mut c_void)>,
    ctx: *const TimerCtx,
) -> CFTypeRef {
    let (info, release_info) = if ctx.is_null() {
        (std::ptr::null_mut(), None)
    } else {
        let ctx = std::ptr::read_unaligned(ctx);
        let info = match ctx.retain {
            Some(f) => f(ctx.info) as *mut c_void,
            None => ctx.info,
        };
        (info, ctx.release)
    };
    alloc_obj(ObsObj {
        _hdr: header(TYPE_RL_OBSERVER, false, false),
        activities,
        repeats: repeats != 0,
        valid: true,
        order,
        info,
        callback,
        release_info,
    }) as CFTypeRef
}
extern "C" fn observer_block_trampoline(obs: CFTypeRef, activity: usize, info: *mut c_void) {
    if info.is_null() {
        return;
    }
    let fp = unsafe { ((info as *const u8).add(16) as *const u64).read_unaligned() };
    if fp != 0 {
        let fp = crate::rosetta::bridge::ensure_host_callable(fp);
        let f: extern "C" fn(*mut c_void, CFTypeRef, usize) = unsafe { std::mem::transmute(fp) };
        f(info, obs, activity);
    }
}

pub(super) unsafe extern "C" fn cf_run_loop_observer_create_with_handler(
    a: CFTypeRef,
    activities: usize,
    repeats: u8,
    order: i64,
    block: *mut u8,
) -> CFTypeRef {
    let copied = if block.is_null() {
        std::ptr::null_mut()
    } else {
        crate::frameworks::blocks::copy(block) as *mut c_void
    };
    let ctx = TimerCtx {
        version: 0,
        info: copied,
        retain: None,
        release: if copied.is_null() { None } else { Some(block_release_trampoline) },
        copy_description: None,
    };
    cf_run_loop_observer_create(a, activities, repeats, order, Some(observer_block_trampoline), &ctx)
}

pub(super) unsafe extern "C" fn cf_run_loop_add_observer(rlp: CFTypeRef, obs: CFTypeRef, mode: CFTypeRef) {
    let name = mode_name(mode);
    let common = name == common_modes_name();
    with_graph(|| {
        let Some(r) = rl(rlp) else { return };
        if observer(obs).is_none() {
            return;
        }
        if r.observers.iter().any(|reg| reg.item == obs && reg.common == common && (common || reg.mode == name)) {
            return;
        }
        retain(obs);
        r.observers.push(Reg { item: obs, mode: if common { String::new() } else { name }, common });
    });
}
pub(super) unsafe extern "C" fn cf_run_loop_remove_observer(rlp: CFTypeRef, obs: CFTypeRef, mode: CFTypeRef) {
    let name = mode_name(mode);
    let common = name == common_modes_name();
    with_graph(|| {
        let Some(r) = rl(rlp) else { return };
        if let Some(i) = r.observers.iter().position(|reg| reg.item == obs && reg.common == common && (common || reg.mode == name)) {
            r.observers.remove(i);
            release(obs);
        }
    });
}
pub(super) unsafe extern "C" fn cf_run_loop_observer_invalidate(obs: CFTypeRef) {
    invalidate_observer(obs);
}
pub(super) unsafe extern "C" fn cf_run_loop_observer_is_valid(obs: CFTypeRef) -> u8 {
    u8::from(with_graph(|| observer(obs).is_some_and(|o| o.valid)))
}

// ---------------------------------------------------------------------------
// CFFileDescriptor — poll()-backed one-shot read/write fd watcher integrated
// with CFRunLoopSource.

const FD_READ_CB: usize = 1 << 0;
const FD_WRITE_CB: usize = 1 << 1;

#[repr(C)]
struct FileDescObj {
    _hdr: super::Header,
    fd: i32,
    close_on_invalidate: bool,
    valid: bool,
    enabled: usize,
    pending: usize,
    callout: Option<extern "C" fn(CFTypeRef, usize, *mut c_void)>,
    info: *mut c_void,
    retain_info: Option<extern "C" fn(*const c_void) -> *const c_void>,
    release_info: Option<extern "C" fn(*const c_void)>,
    copy_desc: Option<extern "C" fn(*const c_void) -> CFTypeRef>,
    source: CFTypeRef,
    wake_efd: i32,
    watcher_running: bool,
}

fn file_desc(p: CFTypeRef) -> Option<&'static mut FileDescObj> {
    if super::type_id(p) != TYPE_FILE_DESCRIPTOR as usize {
        return None;
    }
    Some(unsafe { &mut *(p as *mut FileDescObj) })
}

extern "C" fn file_desc_perform(info: *mut c_void) {
    let f = info as CFTypeRef;
    let call = with_graph(|| {
        let o = file_desc(f)?;
        if !o.valid || o.pending == 0 {
            return None;
        }
        let types = o.pending;
        o.pending = 0;
        let cb = o.callout?;
        Some((cb, types, o.info))
    });
    if let Some((cb, types, uinfo)) = call {
        retain(f);
        cb(f, types, uinfo);
        release(f);
    }
}

fn ensure_file_desc_watcher(f: CFTypeRef) {
    let start = with_graph(|| {
        let Some(o) = file_desc(f) else { return false };
        if !o.valid || o.watcher_running || o.fd < 0 || o.enabled == 0 || o.source.is_null() {
            return false;
        }
        o.watcher_running = true;
        retain(f);
        true
    });
    if !start {
        return;
    }
    let addr = f as usize;
    let _ = std::thread::Builder::new().name("cf-fd-watch".into()).spawn(move || {
        let f = addr as CFTypeRef;
        loop {
            let (valid, fd, enabled, efd) = with_graph(|| {
                file_desc(f).map(|o| (o.valid, o.fd, o.enabled, o.wake_efd)).unwrap_or((false, -1, 0, -1))
            });
            if !valid || fd < 0 {
                break;
            }
            let mut pfds = [
                PollFd { fd: efd, events: POLLIN, revents: 0 },
                PollFd { fd, events: 0, revents: 0 },
            ];
            let nfds = if enabled != 0 {
                let mut ev: i16 = 0;
                if enabled & FD_READ_CB != 0 {
                    ev |= POLLIN;
                }
                if enabled & FD_WRITE_CB != 0 {
                    ev |= POLLOUT;
                }
                pfds[1].events = ev;
                2
            } else {
                1
            };
            let n = unsafe { poll(pfds.as_mut_ptr(), nfds, -1) };
            if n <= 0 {
                continue;
            }
            if pfds[0].revents & POLLIN != 0 {
                drain(efd);
            }
            if nfds == 2 && pfds[1].revents != 0 {
                let rev = pfds[1].revents;
                if rev & POLLNVAL != 0 {
                    break;
                }
                let mut ready = 0usize;
                if (enabled & FD_READ_CB != 0) && (rev & (POLLIN | POLLHUP | POLLERR) != 0) {
                    ready |= FD_READ_CB;
                }
                if (enabled & FD_WRITE_CB != 0) && (rev & (POLLOUT | POLLERR) != 0) {
                    ready |= FD_WRITE_CB;
                }
                if ready != 0 {
                    let src = with_graph(|| {
                        let o = file_desc(f)?;
                        if !o.valid {
                            return None;
                        }
                        // CFFileDescriptor callbacks are one-shot per Apple docs.
                        o.enabled &= !ready;
                        o.pending |= ready;
                        if o.source.is_null() { None } else { Some(o.source) }
                    });
                    if let Some(src) = src {
                        unsafe { cf_run_loop_source_signal(src) };
                    }
                }
            }
        }
        with_graph(|| {
            if let Some(o) = file_desc(f) {
                o.watcher_running = false;
            }
        });
        release(f);
    });
}

fn destroy_file_desc(p: CFTypeRef) {
    let o = unsafe { Box::from_raw(p as *mut FileDescObj) };
    if o.wake_efd >= 0 {
        unsafe { close(o.wake_efd) };
    }
    if o.close_on_invalidate && o.fd >= 0 {
        unsafe { close(o.fd) };
    }
}

pub(super) unsafe extern "C" fn cf_file_desc_get_type_id() -> usize {
    TYPE_FILE_DESCRIPTOR as usize
}

pub(super) unsafe extern "C" fn cf_file_desc_create(
    _a: CFTypeRef,
    fd: i32,
    close_on_invalidate: u8,
    callout: Option<extern "C" fn(CFTypeRef, usize, *mut c_void)>,
    ctx: *const TimerCtx,
) -> CFTypeRef {
    if fd < 0 {
        return std::ptr::null();
    }
    let (info, retain_info, release_info, copy_desc) = if ctx.is_null() {
        (std::ptr::null_mut(), None, None, None)
    } else {
        let c = std::ptr::read_unaligned(ctx);
        let info = match c.retain {
            Some(f) => f(c.info) as *mut c_void,
            None => c.info,
        };
        (info, c.retain, c.release, c.copy_description)
    };
    let wake_efd = eventfd(0, 0x80000 | 0x800);
    alloc_obj(FileDescObj {
        _hdr: header(TYPE_FILE_DESCRIPTOR, false, false),
        fd,
        close_on_invalidate: close_on_invalidate != 0,
        valid: true,
        enabled: 0,
        pending: 0,
        callout,
        info,
        retain_info,
        release_info,
        copy_desc,
        source: std::ptr::null(),
        wake_efd,
        watcher_running: false,
    }) as CFTypeRef
}

pub(super) unsafe extern "C" fn cf_file_desc_get_native(f: CFTypeRef) -> i32 {
    with_graph(|| file_desc(f).filter(|o| o.valid).map(|o| o.fd).unwrap_or(-1))
}

pub(super) unsafe extern "C" fn cf_file_desc_get_context(f: CFTypeRef, out: *mut TimerCtx) {
    if out.is_null() {
        return;
    }
    with_graph(|| {
        if let Some(o) = file_desc(f) {
            std::ptr::write_unaligned(
                out,
                TimerCtx {
                    version: 0,
                    info: o.info,
                    retain: o.retain_info,
                    release: o.release_info,
                    copy_description: o.copy_desc,
                },
            );
        }
    });
}

pub(super) unsafe extern "C" fn cf_file_desc_enable(f: CFTypeRef, cb_types: usize) {
    let efd = with_graph(|| {
        let Some(o) = file_desc(f) else { return -1 };
        if !o.valid {
            return -1;
        }
        o.enabled |= cb_types & (FD_READ_CB | FD_WRITE_CB);
        o.wake_efd
    });
    ensure_file_desc_watcher(f);
    wake(efd);
}

pub(super) unsafe extern "C" fn cf_file_desc_disable(f: CFTypeRef, cb_types: usize) {
    let efd = with_graph(|| {
        let Some(o) = file_desc(f) else { return -1 };
        o.enabled &= !(cb_types & (FD_READ_CB | FD_WRITE_CB));
        o.wake_efd
    });
    wake(efd);
}

pub(super) unsafe extern "C" fn cf_file_desc_invalidate(f: CFTypeRef) {
    let (src, efd, close_fd, rel) = with_graph(|| {
        let Some(o) = file_desc(f) else {
            return (std::ptr::null(), -1, -1, None);
        };
        if !o.valid {
            return (std::ptr::null(), -1, -1, None);
        }
        o.valid = false;
        o.enabled = 0;
        o.pending = 0;
        let src = o.source;
        o.source = std::ptr::null();
        let close_fd = if o.close_on_invalidate && o.fd >= 0 {
            let d = o.fd;
            o.fd = -1;
            d
        } else {
            o.fd = -1;
            -1
        };
        let rel = o.release_info.take().map(|r| (r, o.info));
        (src, o.wake_efd, close_fd, rel)
    });
    wake(efd);
    if !src.is_null() {
        invalidate_source(src);
        release(src);
    }
    if close_fd >= 0 {
        close(close_fd);
    }
    if let Some((r, info)) = rel {
        r(info);
    }
}

pub(super) unsafe extern "C" fn cf_file_desc_is_valid(f: CFTypeRef) -> u8 {
    u8::from(with_graph(|| file_desc(f).is_some_and(|o| o.valid)))
}

pub(super) unsafe extern "C" fn cf_file_desc_create_source(_a: CFTypeRef, f: CFTypeRef, order: i64) -> CFTypeRef {
    let existing = with_graph(|| {
        let o = file_desc(f)?;
        if !o.valid {
            return Some(std::ptr::null());
        }
        if !o.source.is_null() {
            retain(o.source);
            return Some(o.source);
        }
        None
    });
    if let Some(s) = existing {
        return s;
    }
    let ctx = SourceCtx {
        version: 0,
        info: f as *mut c_void,
        retain: None,
        release: None,
        copy_description: None,
        equal: None,
        hash: None,
        schedule: None,
        cancel: None,
        perform: Some(file_desc_perform),
    };
    let src = cf_run_loop_source_create(std::ptr::null(), order, &ctx);
    let efd = with_graph(|| {
        let Some(o) = file_desc(f) else { return -1 };
        if !o.valid {
            return -1;
        }
        retain(src);
        o.source = src;
        o.wake_efd
    });
    ensure_file_desc_watcher(f);
    wake(efd);
    src
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    static TIMER_HITS: AtomicUsize = AtomicUsize::new(0);
    static SOURCE_HITS: AtomicUsize = AtomicUsize::new(0);
    static OBS_HITS: AtomicUsize = AtomicUsize::new(0);

    extern "C" fn on_timer(_t: CFTypeRef, _info: *mut c_void) {
        TIMER_HITS.fetch_add(1, AtomicOrdering::SeqCst);
    }
    extern "C" fn on_perform(_info: *mut c_void) {
        SOURCE_HITS.fetch_add(1, AtomicOrdering::SeqCst);
    }
    extern "C" fn on_obs(_o: CFTypeRef, activity: usize, _info: *mut c_void) {
        if activity == ACT_BEFORE_TIMERS {
            OBS_HITS.fetch_add(1, AtomicOrdering::SeqCst);
        }
    }

    /// Apps that poll run the loop for zero seconds; due timers must still fire.
    #[test]
    fn a_zero_second_run_makes_one_pass() {
        static HITS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        extern "C" fn hit(_: CFTypeRef, _: *mut c_void) {
            HITS.fetch_add(1, AtomicOrdering::SeqCst);
        }
        let mode = default_mode();
        let past = super::super::date::absolute_now() - 1.0;
        unsafe {
            let timer = cf_run_loop_timer_create(std::ptr::null(), past, 0.0, 0, 0, Some(hit), std::ptr::null());
            cf_run_loop_add_timer(cf_run_loop_get_current(), timer, mode);
            cf_run_loop_run_in_mode(mode, 0.0, 1);
        }
        assert_eq!(HITS.load(AtomicOrdering::SeqCst), 1);
    }

    #[test]
    fn timer_source_and_observer() {
        TIMER_HITS.store(0, AtomicOrdering::SeqCst);
        SOURCE_HITS.store(0, AtomicOrdering::SeqCst);
        OBS_HITS.store(0, AtomicOrdering::SeqCst);
        let mode = default_mode();
        let addr = super::super::resolve("_kCFRunLoopDefaultMode").unwrap();
        let loaded = unsafe { *(addr as *const CFTypeRef) };
        assert!(super::super::equal(loaded, mode));
        let obs = unsafe { cf_run_loop_observer_create(std::ptr::null(), ACT_BEFORE_TIMERS, 1, 0, Some(on_obs), std::ptr::null()) };
        unsafe { cf_run_loop_add_observer(cf_run_loop_get_current(), obs, mode) };
        let past = super::super::date::absolute_now() - 1.0;
        let timer = unsafe { cf_run_loop_timer_create(std::ptr::null(), past, 0.0, 0, 0, Some(on_timer), std::ptr::null()) };
        unsafe { cf_run_loop_add_timer(cf_run_loop_get_current(), timer, mode) };
        let ctx = SourceCtx {
            version: 0,
            info: std::ptr::null_mut(),
            retain: None,
            release: None,
            copy_description: None,
            equal: None,
            hash: None,
            schedule: None,
            cancel: None,
            perform: Some(on_perform),
        };
        let src = unsafe { cf_run_loop_source_create(std::ptr::null(), 0, &ctx) };
        unsafe { cf_run_loop_add_source(cf_run_loop_get_current(), src, mode) };
        unsafe { cf_run_loop_source_signal(src) };
        let rc = unsafe { cf_run_loop_run_in_mode(mode, 0.5, 0) };
        assert!(TIMER_HITS.load(AtomicOrdering::SeqCst) >= 1, "timer did not fire ({rc})");
        assert!(SOURCE_HITS.load(AtomicOrdering::SeqCst) >= 1);
        assert!(OBS_HITS.load(AtomicOrdering::SeqCst) >= 1);
        assert!(rc == RUN_FINISHED || rc == RUN_HANDLED || rc == RUN_TIMED_OUT || rc == RUN_STOPPED);
        unsafe { cf_run_loop_source_invalidate(src) };
        unsafe { cf_run_loop_timer_invalidate(timer) };
        unsafe { cf_run_loop_observer_invalidate(obs) };
        super::super::release(src);
        super::super::release(timer);
        super::super::release(obs);
    }
}
