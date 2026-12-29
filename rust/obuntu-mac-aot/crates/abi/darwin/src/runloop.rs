//! `CFRunLoop`: one for each thread, which waits for what it is given and calls who wants it.
//!
//! What it is given has modes, and a run is in one: only what has that mode is looked at. The
//! common modes are a list of modes, for what is to go on in all of them. A wait is a `poll` of
//! the descriptors behind the sources of the mode, and of an `eventfd` that wakes it.

use crate::cf_extra::{cf_string_to_rust, new_cf_string_from_str, CF_TYPE_ID_RUNLOOP, K_CF_RUNLOOP_COMMON_MODES, K_CF_RUNLOOP_DEFAULT_MODE};
use crate::counted::{self, Counted, Hold, Kind, Uses};
use crate::runloop_items::*;
use crate::sysctl::{cf_release, cf_retain};
use std::collections::{HashMap, VecDeque};
use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub use crate::cf_mach_port::*;
pub use crate::runloop_items::{
    cf_runloop_observer_create, cf_runloop_observer_create_with_handler, cf_runloop_observer_invalidate, cf_runloop_source_create, cf_runloop_source_invalidate, cf_runloop_source_signal,
    cf_runloop_timer_create, cf_runloop_timer_create_with_handler, cf_runloop_timer_get_interval, cf_runloop_timer_invalidate, cf_runloop_timer_loop, cf_runloop_timer_next, cf_runloop_timer_set_next_fire,
    cf_runloop_timer_set_tolerance, cf_runloop_timer_tolerance, set_timer_behind,
};

pub const K_CF_RUN_LOOP_ENTRY: usize = 1 << 0;
pub const K_CF_RUN_LOOP_BEFORE_TIMERS: usize = 1 << 1;
pub const K_CF_RUN_LOOP_BEFORE_SOURCES: usize = 1 << 2;
pub const K_CF_RUN_LOOP_BEFORE_WAITING: usize = 1 << 5;
pub const K_CF_RUN_LOOP_AFTER_WAITING: usize = 1 << 6;
pub const K_CF_RUN_LOOP_EXIT: usize = 1 << 7;

const FINISHED: i32 = 1;
const STOPPED: i32 = 2;
const TIMED_OUT: i32 = 3;
const HANDLED_SOURCE: i32 = 4;

extern "C" {
    fn eventfd(initval: u32, flags: c_int) -> c_int;
    fn write(fd: c_int, buf: *const c_void, n: usize) -> isize;
    fn read(fd: c_int, buf: *mut c_void, n: usize) -> isize;
    fn close(fd: c_int) -> c_int;
    fn ppoll(fds: *mut crate::cf_fd::PollFd, n: usize, until: *const [i64; 2], signals: *const c_void) -> c_int;
}

pub(crate) fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------- Modes

/// A mode, by its place among all names there were.
pub(crate) type Mode = u32;
const DEFAULT: Mode = 0;
/// Not one itself: all of a run loop's common modes.
pub(crate) const COMMON: Mode = 1;
/// The names, and a string of each that stays.
static NAMES: Mutex<Vec<(String, usize)>> = Mutex::new(Vec::new());

fn names() -> MutexGuard<'static, Vec<(String, usize)>> {
    let mut n = locked(&NAMES);
    if n.is_empty() {
        n.push(("kCFRunLoopDefaultMode".into(), K_CF_RUNLOOP_DEFAULT_MODE.0 as usize));
        n.push(("kCFRunLoopCommonModes".into(), K_CF_RUNLOOP_COMMON_MODES.0 as usize));
    }
    n
}
/// What a string says; none is the default mode.
pub(crate) fn mode_of(name: *const c_void) -> Mode {
    if name.is_null() || name == K_CF_RUNLOOP_DEFAULT_MODE.0 {
        return DEFAULT;
    }
    if name == K_CF_RUNLOOP_COMMON_MODES.0 {
        return COMMON;
    }
    let Some(name) = cf_string_to_rust(name) else { return DEFAULT };
    let mut all = names();
    let at = all.iter().position(|n| n.0 == name).unwrap_or_else(|| {
        let s = new_cf_string_from_str(&name) as usize;
        all.push((name, s));
        all.len() - 1
    });
    at as Mode
}
/// A mode's name, which stays.
pub(crate) fn name_of(m: Mode) -> *const c_void {
    names()[m as usize].1 as *const c_void
}
/// The modes that a string or a list of them says.
fn modes_of(v: *const c_void) -> Vec<Mode> {
    if !v.is_null() && crate::cf_extra::cf_get_type_id(v) == crate::cf_extra::CF_TYPE_ID_ARRAY {
        return (0..crate::cf::cf_array_get_count(v)).map(|i| mode_of(crate::cf::cf_array_get_value_at_index(v, i))).collect();
    }
    vec![mode_of(v)]
}

/// The names of the modes that a string or a list of them says; they stay.
pub fn mode_names(v: *const c_void) -> Vec<*const c_void> {
    modes_of(v).into_iter().map(name_of).collect()
}
pub fn common_modes() -> *const c_void {
    K_CF_RUNLOOP_COMMON_MODES.0
}

// ---------------------------------------------------------------- Run loops

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum What {
    Source,
    Timer,
    Observer,
}
/// A source, timer or observer on a run loop.
struct Entry {
    item: usize,
    /// What was given for it, which is kept as long: it, or the object it is behind.
    kept: usize,
    order: isize,
    common: bool,
    modes: Vec<Mode>,
}
enum Work {
    Block(usize),
    Call(usize, usize),
}
/// To be done once.
struct Job {
    number: u64,
    modes: Vec<Mode>,
    work: Work,
    /// Whether it counts as news from a source.
    news: bool,
}
#[derive(Default)]
struct Lists {
    items: [Vec<Entry>; 3],
    jobs: VecDeque<Job>,
    common: Vec<Mode>,
    /// The modes something was ever in.
    known: Vec<Mode>,
    /// Modes in which something that is no source brings news.
    held: Vec<Mode>,
}
impl Lists {
    fn has(&self, modes: &[Mode], m: Mode) -> bool {
        modes.contains(&m) || modes.contains(&COMMON) && self.common.contains(&m)
    }
    fn of(&self, what: What, m: Mode) -> impl Iterator<Item = &Entry> {
        self.items[what as usize].iter().filter(move |e| e.modes.contains(&m))
    }
}

pub(crate) struct RunLoop {
    uses: AtomicUsize,
    wake: c_int,
    waits: AtomicBool,
    stopped: AtomicBool,
    /// Runs that have begun and not ended.
    depth: AtomicUsize,
    /// A wait was announced, whose end is still to be told.
    announced: AtomicBool,
    /// The mode of the run there is, and one more; 0 for none.
    now: AtomicU32,
    count: AtomicU64,
    lists: Mutex<Lists>,
    /// The object an app sees for it, which has one use here.
    object: Mutex<usize>,
}
/// Lets go of such an object when its run loop is no more.
static OBJECT_GONE: OnceLock<fn(usize)> = OnceLock::new();
/// The object of a run loop, made the first time it is asked for.
pub fn cf_runloop_object(l: *const c_void, new: impl FnOnce() -> usize, gone: fn(usize)) -> usize {
    let _ = OBJECT_GONE.set(gone);
    let Some(l) = run_loop(l) else { return 0 };
    let mut o = locked(&l.object);
    if *o == 0 {
        *o = new();
    }
    *o
}
static KIND: Kind = Kind { type_id: CF_TYPE_ID_RUNLOOP, retain: counted::retain::<RunLoop>, release: counted::release::<RunLoop> };
impl Counted for RunLoop {
    const KIND: &'static Kind = &KIND;
}
impl Uses for RunLoop {
    fn uses(&self) -> &AtomicUsize {
        &self.uses
    }
}
impl Drop for RunLoop {
    fn drop(&mut self) {
        let left = std::mem::take(&mut *locked(&self.lists));
        for e in left.items.into_iter().flatten() {
            forget(e.item as *const c_void, self as *const RunLoop as usize);
            cf_release(e.kept as *mut c_void);
        }
        for j in left.jobs {
            if let Work::Block(b) = j.work {
                crate::sync::block_release(b as *mut c_void);
            }
        }
        if let (o @ 1.., Some(gone)) = (*locked(&self.object), OBJECT_GONE.get()) {
            gone(o);
        }
        // SAFETY: ours alone.
        unsafe { close(self.wake) };
    }
}

fn new_run_loop() -> usize {
    const NONBLOCK_CLOEXEC: c_int = 0o2004000;
    counted::own(RunLoop {
        uses: AtomicUsize::new(1),
        wake: unsafe { eventfd(0, NONBLOCK_CLOEXEC) },
        waits: AtomicBool::new(false),
        stopped: AtomicBool::new(false),
        depth: AtomicUsize::new(0),
        announced: AtomicBool::new(false),
        now: AtomicU32::new(0),
        count: AtomicU64::new(0),
        lists: Mutex::new(Lists { common: vec![DEFAULT], known: vec![DEFAULT], ..Default::default() }),
        object: Mutex::new(0),
    }) as usize
}
fn run_loop(p: *const c_void) -> Option<Hold<RunLoop>> {
    Hold::of(p)
}

static MAIN_RUNLOOP: OnceLock<usize> = OnceLock::new();
static MAIN_THREAD_ID: OnceLock<std::thread::ThreadId> = OnceLock::new();

/// A thread's run loop, let go of as the thread ends.
struct Own(std::cell::Cell<usize>);
impl Drop for Own {
    fn drop(&mut self) {
        if self.0.get() != 0 {
            cf_release(self.0.get() as *mut c_void);
        }
    }
}
thread_local!(static OWN: Own = const { Own(std::cell::Cell::new(0)) });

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
    *MAIN_RUNLOOP.get_or_init(new_run_loop) as *mut c_void
}
pub extern "C" fn cf_runloop_get_current() -> *mut c_void {
    if is_main_thread() {
        return cf_runloop_get_main();
    }
    // Asked as the thread ends, there is only a new one to give.
    OWN.try_with(|o| {
        if o.0.get() == 0 {
            o.0.set(new_run_loop());
        }
        o.0.get()
    })
    .unwrap_or_else(|_| new_run_loop()) as *mut c_void
}

pub extern "C" fn cf_runloop_wake_up(l: *mut c_void) {
    if let Some(l) = run_loop(l) {
        l.wake_up();
    }
}
pub extern "C" fn cf_runloop_stop(l: *mut c_void) {
    if let Some(l) = run_loop(l) {
        l.stopped.store(true, Ordering::Release);
        l.wake_up();
    }
}
extern "C" fn is_waiting(l: *mut c_void) -> bool {
    run_loop(l).is_some_and(|l| l.waits.load(Ordering::Acquire))
}

// ---------------------------------------------------------------- What is on them

impl RunLoop {
    fn wake_up(&self) {
        let one = 1u64;
        // SAFETY: a descriptor of ours, and eight bytes.
        unsafe { write(self.wake, (&raw const one).cast(), 8) };
    }
    fn at(&self) -> *mut c_void {
        self as *const RunLoop as *mut c_void
    }
    /// The modes it is new in.
    fn put(&self, what: What, item: usize, given: usize, order: isize, m: Mode) -> Vec<Mode> {
        let mut l = locked(&self.lists);
        let wanted = if m == COMMON { l.common.clone() } else { vec![m] };
        for m in &wanted {
            if !l.known.contains(m) {
                l.known.push(*m);
            }
        }
        let list = &mut l.items[what as usize];
        let at = list.iter().position(|e| e.item == item).unwrap_or_else(|| {
            let at = list.iter().position(|e| e.order > order).unwrap_or(list.len());
            list.insert(at, Entry { item, kept: cf_retain(given as *mut c_void) as usize, order, common: false, modes: Vec::new() });
            at
        });
        let e = &mut list[at];
        e.common |= m == COMMON;
        let new: Vec<Mode> = wanted.into_iter().filter(|m| !e.modes.contains(m)).collect();
        e.modes.extend(&new);
        new
    }
    /// The modes it was in, and whether it is in none now. `None` for the mode takes it out of all.
    fn take(&self, what: What, item: usize, m: Option<Mode>) -> (Vec<Mode>, bool) {
        let mut l = locked(&self.lists);
        let common = l.common.clone();
        let list = &mut l.items[what as usize];
        let Some(at) = list.iter().position(|e| e.item == item) else { return (Vec::new(), false) };
        let e = &mut list[at];
        let goes = |x: &Mode| match m {
            None => true,
            Some(COMMON) => common.contains(x),
            Some(m) => *x == m,
        };
        let gone = e.modes.iter().copied().filter(goes).collect();
        e.modes.retain(|x| !goes(x));
        e.common &= !matches!(m, None | Some(COMMON));
        if !e.modes.is_empty() || e.common {
            return (gone, false);
        }
        let kept = list.remove(at).kept;
        drop(l);
        cf_release(kept as *mut c_void);
        (gone, true)
    }
    fn contains(&self, what: What, item: usize, m: Mode) -> bool {
        let l = locked(&self.lists);
        let mut all = l.items[what as usize].iter();
        all.any(|e| e.item == item && if m == COMMON { e.common } else { e.modes.contains(&m) })
    }
}

pub extern "C" fn cf_runloop_add_source(l: *mut c_void, s: *mut c_void, mode: *const c_void) {
    let (Some(l), Some(src)) = (run_loop(l), source_at(s)) else { return };
    if !src.is_valid() {
        return;
    }
    let new = l.put(What::Source, s as usize, s as usize, src.order, mode_of(mode));
    src.came_on(l.at() as usize);
    for m in new {
        src.scheduled(l.at(), name_of(m));
    }
    l.wake_up();
}
pub extern "C" fn cf_runloop_remove_source(l: *mut c_void, s: *mut c_void, mode: *const c_void) {
    if let (Some(l), Some(src)) = (run_loop(l), source_at(s)) {
        take_source(&l, &src, Some(mode_of(mode)));
    }
}
fn take_source(l: &RunLoop, src: &Hold<Source>, m: Option<Mode>) {
    let (gone, all) = l.take(What::Source, src.at() as usize, m);
    if all {
        src.went_off(l.at() as usize);
    }
    for m in gone {
        src.cancelled(l.at(), name_of(m));
    }
}
pub extern "C" fn cf_runloop_contains_source(l: *const c_void, s: *const c_void, mode: *const c_void) -> bool {
    run_loop(l).is_some_and(|l| l.contains(What::Source, s as usize, mode_of(mode)))
}
pub extern "C" fn cf_runloop_add_timer(l: *mut c_void, given: *mut c_void, mode: *const c_void) {
    let t = behind(given);
    let (Some(l), Some(timer)) = (run_loop(l), timer_at(t)) else { return };
    // A timer is on one run loop only.
    if !timer.is_valid() || !timer.came_on(l.at() as usize) {
        return;
    }
    l.put(What::Timer, t as usize, given as usize, timer.order, mode_of(mode));
    l.wake_up();
}
pub extern "C" fn cf_runloop_remove_timer(l: *mut c_void, t: *mut c_void, mode: *const c_void) {
    let t = behind(t);
    let (Some(l), Some(timer)) = (run_loop(l), timer_at(t)) else { return };
    if l.take(What::Timer, t as usize, Some(mode_of(mode))).1 {
        timer.went_off();
    }
}
pub extern "C" fn cf_runloop_contains_timer(l: *const c_void, t: *const c_void, mode: *const c_void) -> bool {
    run_loop(l).is_some_and(|l| l.contains(What::Timer, behind(t) as usize, mode_of(mode)))
}
pub extern "C" fn cf_runloop_add_observer(l: *mut c_void, o: *mut c_void, mode: *const c_void) {
    let (Some(l), Some(ob)) = (run_loop(l), observer_at(o)) else { return };
    if ob.is_valid() && ob.came_on(l.at() as usize) {
        l.put(What::Observer, o as usize, o as usize, ob.order, mode_of(mode));
    }
}
pub extern "C" fn cf_runloop_remove_observer(l: *mut c_void, o: *mut c_void, mode: *const c_void) {
    let (Some(l), Some(ob)) = (run_loop(l), observer_at(o)) else { return };
    if l.take(What::Observer, o as usize, Some(mode_of(mode))).1 {
        ob.went_off();
    }
}
pub extern "C" fn cf_runloop_contains_observer(l: *const c_void, o: *const c_void, mode: *const c_void) -> bool {
    run_loop(l).is_some_and(|l| l.contains(What::Observer, o as usize, mode_of(mode)))
}
/// Takes what is no longer valid off a run loop, in all modes.
pub(crate) fn take_off(l: usize, what: What, item: *mut c_void) {
    let Some(l) = run_loop(l as *const c_void) else { return };
    match source_at(item) {
        Some(s) if what == What::Source => take_source(&l, &s, None),
        _ => drop(l.take(what, item as usize, None)),
    }
    l.wake_up();
}

pub extern "C" fn cf_runloop_add_common_mode(l: *mut c_void, mode: *const c_void) {
    let Some(l) = run_loop(l) else { return };
    let m = mode_of(mode);
    let mut news = Vec::new();
    {
        let mut all = locked(&l.lists);
        if m == COMMON || all.common.contains(&m) {
            return;
        }
        all.common.push(m);
        if !all.known.contains(&m) {
            all.known.push(m);
        }
        for (n, list) in all.items.iter_mut().enumerate() {
            for e in list.iter_mut().filter(|e| e.common && !e.modes.contains(&m)) {
                e.modes.push(m);
                if n == What::Source as usize {
                    news.extend(source_at(e.item as *const c_void));
                }
            }
        }
    }
    news.iter().for_each(|s| s.scheduled(l.at(), name_of(m)));
    l.wake_up();
}
extern "C" fn copy_all_modes(l: *mut c_void) -> *mut c_void {
    let Some(l) = run_loop(l) else { return std::ptr::null_mut() };
    let all = locked(&l.lists).known.clone();
    let list = crate::cf::cf_array_create_mutable(std::ptr::null(), 0, (&raw const crate::cf_extra::K_CF_TYPE_ARRAY_CALLBACKS).cast());
    all.into_iter().for_each(|m| crate::cf::cf_array_append_value(list, name_of(m)));
    list
}
/// The mode of the run there is; none outside of one.
pub extern "C" fn cf_runloop_copy_current_mode(l: *mut c_void) -> *mut c_void {
    match run_loop(l).map_or(0, |l| l.now.load(Ordering::Acquire)) {
        0 => std::ptr::null_mut(),
        m => cf_retain(name_of(m - 1) as *mut c_void),
    }
}

/// Keeps a run loop waiting in a mode, for what brings news there and is no source.
pub struct Attached(usize, Mode);
pub fn attach(l: *mut c_void, mode: *const c_void) -> Attached {
    let m = mode_of(mode);
    if let Some(l) = run_loop(l) {
        locked(&l.lists).held.push(m);
        l.wake_up();
    }
    Attached(l as usize, m)
}
impl Attached {
    pub fn is(&self, l: *const c_void, mode: *const c_void) -> bool {
        self.0 == l as usize && self.1 == mode_of(mode)
    }
    pub fn is_on(&self, l: *const c_void) -> bool {
        self.0 == l as usize
    }
    /// Has a block called there, as news.
    pub fn bring(&self, block: *mut c_void) {
        cf_runloop_bring(self.0 as *mut c_void, name_of(self.1), block);
    }
    /// The same with a function and a value for it.
    pub fn call(&self, context: *mut c_void, work: usize) {
        cf_runloop_enqueue_fn_in(self.0 as *mut c_void, name_of(self.1), context, work);
    }
}
impl Drop for Attached {
    fn drop(&mut self) {
        if let Some(l) = run_loop(self.0 as *const c_void) {
            let mut all = locked(&l.lists);
            if let Some(at) = all.held.iter().position(|m| *m == self.1) {
                all.held.swap_remove(at);
            }
            drop(all);
            l.wake_up();
        }
    }
}

// ---------------------------------------------------------------- Work to do once

impl RunLoop {
    fn add_job(&self, modes: Vec<Mode>, work: Work, news: bool) {
        let number = self.count.fetch_add(1, Ordering::Relaxed);
        locked(&self.lists).jobs.push_back(Job { number, modes, work, news });
        self.wake_up();
    }
}
fn add_block(l: *mut c_void, mode: *const c_void, block: *mut c_void, news: bool) {
    if (block as usize) > 0x1000 {
        if let Some(l) = run_loop(l) {
            l.add_job(modes_of(mode), Work::Block(crate::sync::block_copy(block) as usize), news);
        }
    }
}
pub extern "C" fn cf_runloop_perform_block(l: *mut c_void, mode: *const c_void, block: *mut c_void) {
    add_block(l, mode, block, false);
}
/// The same for news of something that is a source to the app.
pub fn cf_runloop_bring(l: *mut c_void, mode: *const c_void, block: *mut c_void) {
    add_block(l, mode, block, true);
}
/// Calls a function the next time a run loop goes round in one of the common modes.
pub fn cf_runloop_enqueue_fn(l: *mut c_void, context: *mut c_void, work: usize) {
    cf_runloop_enqueue_fn_in(l, K_CF_RUNLOOP_COMMON_MODES.0, context, work);
}
/// The same in a mode, or one of a list of them.
pub fn cf_runloop_enqueue_fn_in(l: *mut c_void, modes: *const c_void, context: *mut c_void, work: usize) {
    if let Some(l) = run_loop(l) {
        l.add_job(modes_of(modes), Work::Call(work, context as usize), true);
    }
}
/// What is given to the main queue.
pub fn cf_runloop_enqueue_main_fn(context: *mut c_void, work: extern "C" fn(*mut c_void)) {
    cf_runloop_enqueue_fn(cf_runloop_get_main(), context, work as *const () as usize);
}

// ---------------------------------------------------------------- Going round

static BEFORE_WAITING_HOOKS: Mutex<Vec<fn()>> = Mutex::new(Vec::new());
/// Counts writes to any shared picture (`IOSurface`) in this process. What is drawn from one
/// can land after the app has handed it over, so a new count means drawing again.
pub static SURFACE_WRITES: AtomicU64 = AtomicU64::new(0);

/// Has something called each time a run loop is about to wait, such as to show what was drawn.
pub fn register_before_waiting_hook(f: fn()) {
    let mut all = locked(&BEFORE_WAITING_HOOKS);
    if !all.iter().any(|&g| g as usize == f as usize) {
        all.push(f);
    }
}
fn run_before_waiting_hooks() {
    let all = locked(&BEFORE_WAITING_HOOKS).clone();
    all.into_iter().for_each(|f| f());
}
pub fn cf_absolute_time_now() -> f64 {
    const FROM_1970_TO_2001: f64 = 978_307_200.0;
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() - FROM_1970_TO_2001)
}

#[derive(Default, Clone, Copy)]
struct Did {
    anything: bool,
    news: bool,
}
impl RunLoop {
    fn mode(&self) -> Mode {
        self.now.load(Ordering::Acquire).saturating_sub(1)
    }
    fn tell(&self, activity: usize) {
        if activity == K_CF_RUN_LOOP_EXIT && self.announced.swap(false, Ordering::AcqRel) {
            // A wait that was told of is over before the run is.
            self.tell(K_CF_RUN_LOOP_AFTER_WAITING);
        }
        match activity {
            K_CF_RUN_LOOP_ENTRY => drop(self.depth.fetch_add(1, Ordering::AcqRel)),
            K_CF_RUN_LOOP_EXIT => drop(self.depth.try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1))),
            _ => {}
        }
        let all: Vec<Hold<Observer>> = locked(&self.lists).of(What::Observer, self.mode()).filter_map(|e| observer_at(e.item as *const c_void)).collect();
        for o in all {
            o.tell(activity);
        }
        if activity == K_CF_RUN_LOOP_BEFORE_WAITING {
            run_before_waiting_hooks();
        }
    }
    fn do_jobs(&self, m: Mode) -> Did {
        let mut did = Did::default();
        // What they add waits for the next round.
        let end = self.count.load(Ordering::Acquire);
        loop {
            let job = {
                let mut l = locked(&self.lists);
                let at = l.jobs.iter().position(|j| j.number < end && l.has(&j.modes, m));
                at.and_then(|at| l.jobs.remove(at))
            };
            let Some(job) = job else { return did };
            did.anything = true;
            did.news |= job.news;
            match job.work {
                Work::Block(b) => {
                    crate::work_blocks::run_block(b as *mut c_void);
                    crate::sync::block_release(b as *mut c_void);
                }
                Work::Call(f, context) => crate::queues::call(f, context),
            }
        }
    }
    /// Goes round once.
    fn round(&self) -> Did {
        let m = self.mode();
        self.tell(K_CF_RUN_LOOP_BEFORE_TIMERS);
        let mut did = self.do_jobs(m);
        self.tell(K_CF_RUN_LOOP_BEFORE_SOURCES);
        let all: Vec<Hold<Source>> = locked(&self.lists).of(What::Source, m).filter_map(|e| source_at(e.item as *const c_void)).collect();
        for s in all {
            // One before it may have taken it off.
            if s.is_valid() && self.contains(What::Source, s.at() as usize, m) && s.look() {
                (did.anything, did.news) = (true, true);
            }
        }
        let now = cf_absolute_time_now();
        let mut due: Vec<(f64, Hold<Timer>)> = locked(&self.lists).of(What::Timer, m).filter_map(|e| timer_at(e.item as *const c_void)).map(|t| (t.next(), t)).filter(|t| t.0 <= now).collect();
        due.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, t) in due {
            if self.contains(What::Timer, t.at() as usize, m) && t.fire(now) {
                did.anything = true;
            }
        }
        did
    }
    fn has_work(&self) -> bool {
        let (m, now) = (self.mode(), cf_absolute_time_now());
        let l = locked(&self.lists);
        l.jobs.iter().any(|j| l.has(&j.modes, m))
            || l.of(What::Source, m).any(|e| source_at(e.item as *const c_void).is_some_and(|s| s.is_signalled()))
            || l.of(What::Timer, m).any(|e| timer_at(e.item as *const c_void).is_some_and(|t| t.next() <= now))
    }
    /// Whether there is nothing in this mode that could ever happen.
    fn is_empty(&self, m: Mode) -> bool {
        let l = locked(&self.lists);
        let is_main = MAIN_RUNLOOP.get() == Some(&(self.at() as usize)) && l.common.contains(&m);
        !is_main && l.of(What::Source, m).next().is_none() && l.of(What::Timer, m).next().is_none() && !l.jobs.iter().any(|j| l.has(&j.modes, m)) && !l.held.iter().any(|h| l.has(&[*h], m))
    }
    /// Waits for something to do, but not after a time (in seconds from 2001).
    fn wait(&self, until: f64) {
        use crate::cf_fd::{PollFd, POLLIN};
        let m = self.mode();
        let mut fds = vec![PollFd { fd: self.wake, events: POLLIN, revents: 0 }];
        // From here on, whoever brings something wakes it.
        self.waits.store(true, Ordering::Release);
        if !self.stopped.load(Ordering::Acquire) && !self.has_work() {
            let mut first = until;
            {
                let l = locked(&self.lists);
                fds.extend(l.of(What::Source, m).filter_map(|e| source_at(e.item as *const c_void)?.waits_for()).map(|(fd, events)| PollFd { fd, events, revents: 0 }));
                for t in l.of(What::Timer, m).filter_map(|e| timer_at(e.item as *const c_void)) {
                    first = first.min(t.latest());
                }
            }
            if MAIN_RUNLOOP.get() == Some(&(self.at() as usize)) {
                fds.extend(ALSO.get().map(|f| f()).unwrap_or_default().into_iter().map(|fd| PollFd { fd, events: POLLIN, revents: 0 }));
            }
            const LONG: f64 = 1e8;
            let left = Duration::from_secs_f64((first - cf_absolute_time_now()).clamp(0.0, LONG));
            let time = [left.as_secs() as i64, left.subsec_nanos() as i64];
            // SAFETY: a list of descriptors with its length, and a time.
            unsafe { ppoll(fds.as_mut_ptr(), fds.len(), &time, std::ptr::null()) };
        }
        self.waits.store(false, Ordering::Release);
        let mut n = 0u64;
        // SAFETY: eight bytes; it has none when nobody woke it.
        unsafe { read(self.wake, (&raw mut n).cast(), 8) };
    }
    fn run(&self, m: Mode, seconds: f64, one_source: bool) -> i32 {
        if m == COMMON || self.is_empty(m) {
            return FINISHED;
        }
        let had = self.now.swap(m + 1, Ordering::AcqRel);
        let announced = self.announced.swap(false, Ordering::AcqRel);
        let stopped = self.stopped.swap(false, Ordering::AcqRel);
        let end = cf_absolute_time_now() + if seconds.is_nan() { 0.0 } else { seconds.max(0.0) };
        self.tell(K_CF_RUN_LOOP_ENTRY);
        let how = loop {
            let did = self.round();
            if did.news && one_source {
                break HANDLED_SOURCE;
            }
            if self.stopped.load(Ordering::Acquire) {
                break STOPPED;
            }
            if self.is_empty(m) {
                break FINISHED;
            }
            if cf_absolute_time_now() >= end {
                run_before_waiting_hooks();
                break TIMED_OUT;
            }
            if did.anything && self.has_work() {
                continue;
            }
            // Every wait that is told of is followed by its end, before anything else is done.
            self.tell(K_CF_RUN_LOOP_BEFORE_WAITING);
            self.wait(end);
            self.tell(K_CF_RUN_LOOP_AFTER_WAITING);
        };
        self.tell(K_CF_RUN_LOOP_EXIT);
        self.stopped.store(stopped, Ordering::Release);
        self.announced.store(announced, Ordering::Release);
        self.now.store(had, Ordering::Release);
        how
    }
}
fn current() -> Option<Hold<RunLoop>> {
    run_loop(cf_runloop_get_current())
}
pub extern "C" fn cf_runloop_run_in_mode(mode: *const c_void, seconds: f64, one_source: bool) -> i32 {
    current().map_or(FINISHED, |l| l.run(mode_of(mode), seconds, one_source))
}
pub extern "C" fn cf_runloop_run() {
    const FOR_EVER: f64 = 1e10;
    while !matches!(cf_runloop_run_in_mode(std::ptr::null(), FOR_EVER, false), STOPPED | FINISHED) {}
}

/// Goes round once in the mode there is. Says whether anything was done.
pub fn cf_runloop_pump_once(l: *mut c_void) -> bool {
    run_loop(l).is_some_and(|l| l.round().anything)
}
/// Tells who observes a run loop of what it does.
pub fn cf_runloop_notify_observers(l: *mut c_void, activity: usize) {
    if let Some(l) = run_loop(l) {
        l.tell(activity);
    }
}
/// For the app's own loop, which is a run in the default mode that lasts as long as the app does:
/// goes round until there is nothing left to do, at most so many times, and tells of a wait whose
/// end is told of when this is next called.
pub fn cf_runloop_pump_current(rounds: usize) -> bool {
    let Some(l) = current() else { return false };
    let had = l.now.swap(DEFAULT + 1, Ordering::AcqRel);
    if l.announced.swap(false, Ordering::AcqRel) {
        l.tell(K_CF_RUN_LOOP_AFTER_WAITING);
    } else if l.depth.load(Ordering::Acquire) == 0 {
        l.tell(K_CF_RUN_LOOP_ENTRY);
    }
    let mut any = false;
    for _ in 0..rounds.max(1) {
        if !l.round().anything {
            break;
        }
        any = true;
    }
    l.tell(K_CF_RUN_LOOP_BEFORE_WAITING);
    if l.has_work() {
        l.tell(K_CF_RUN_LOOP_AFTER_WAITING);
        any |= l.round().anything;
        l.tell(K_CF_RUN_LOOP_BEFORE_WAITING);
    }
    l.announced.store(true, Ordering::Release);
    l.now.store(had, Ordering::Release);
    any
}
/// Ends the wait the last pump left begun, for what comes next to be before the following one.
pub fn cf_runloop_end_wait() {
    if let Some(l) = current() {
        if l.announced.swap(false, Ordering::AcqRel) {
            l.tell(K_CF_RUN_LOOP_AFTER_WAITING);
        }
    }
}
/// Waits in the default mode until there is something to do, for so many milliseconds at most. It
/// is the wait that the last pump told of, whose end the next one tells.
pub fn cf_runloop_wait_current(ms: i32) {
    let Some(l) = current() else { return };
    let had = l.now.swap(DEFAULT + 1, Ordering::AcqRel);
    if !l.announced.swap(true, Ordering::AcqRel) {
        l.tell(K_CF_RUN_LOOP_BEFORE_WAITING);
    }
    l.wait(cf_absolute_time_now() + f64::from(ms.max(0)) / 1000.0);
    l.now.store(had, Ordering::Release);
}
/// What else ends the waits of the main run loop: the descriptors this gives.
pub fn wait_also_for(f: fn() -> Vec<c_int>) {
    let _ = ALSO.set(f);
}
static ALSO: OnceLock<fn() -> Vec<c_int>> = OnceLock::new();
/// Whether nothing in a mode could ever happen.
pub fn cf_runloop_is_idle(l: *const c_void, mode: *const c_void) -> bool {
    run_loop(l).is_none_or(|l| l.is_empty(mode_of(mode)))
}
/// Whether the run there is is in one of these modes, given by the names of [`mode_names`].
pub fn is_running_in(l: *const c_void, modes: &[*const c_void]) -> bool {
    let all: Vec<Mode> = modes.iter().map(|m| mode_of(*m)).collect();
    run_loop(l).is_some_and(|l| locked(&l.lists).has(&all, l.mode()))
}
/// Whether a mode is the default one, which the app's own loop is in.
pub fn is_default_mode(mode: *const c_void) -> bool {
    mode_of(mode) == DEFAULT
}
/// When the first timer of a run loop fires in a mode; endless for none.
pub fn cf_runloop_next_timer(l: *const c_void, mode: *const c_void) -> f64 {
    let Some(l) = run_loop(l) else { return f64::INFINITY };
    let all = locked(&l.lists);
    all.of(What::Timer, mode_of(mode)).filter_map(|e| timer_at(e.item as *const c_void)).map(|t| t.next()).fold(f64::INFINITY, f64::min)
}
extern "C" fn next_timer_date(l: *const c_void, mode: *const c_void) -> f64 {
    let at = cf_runloop_next_timer(l, mode);
    if at.is_finite() { at } else { 0.0 }
}
extern "C" fn type_id() -> usize {
    CF_TYPE_ID_RUNLOOP
}

pub fn register_runloop_symbols(syms: &mut HashMap<&'static str, usize>) {
    for (name, f) in [
        ("_CFRunLoopGetTypeID", type_id as *const ()),
        ("_CFRunLoopGetMain", cf_runloop_get_main as *const ()),
        ("_CFRunLoopGetCurrent", cf_runloop_get_current as *const ()),
        ("_CFRunLoopCopyCurrentMode", cf_runloop_copy_current_mode as *const ()),
        ("_CFRunLoopCopyAllModes", copy_all_modes as *const ()),
        ("_CFRunLoopAddCommonMode", cf_runloop_add_common_mode as *const ()),
        ("_CFRunLoopGetNextTimerFireDate", next_timer_date as *const ()),
        ("_CFRunLoopRunInMode", cf_runloop_run_in_mode as *const ()),
        ("_CFRunLoopRun", cf_runloop_run as *const ()),
        ("_CFRunLoopStop", cf_runloop_stop as *const ()),
        ("_CFRunLoopWakeUp", cf_runloop_wake_up as *const ()),
        ("_CFRunLoopIsWaiting", is_waiting as *const ()),
        ("_CFRunLoopAddSource", cf_runloop_add_source as *const ()),
        ("_CFRunLoopRemoveSource", cf_runloop_remove_source as *const ()),
        ("_CFRunLoopContainsSource", cf_runloop_contains_source as *const ()),
        ("_CFRunLoopAddTimer", cf_runloop_add_timer as *const ()),
        ("_CFRunLoopRemoveTimer", cf_runloop_remove_timer as *const ()),
        ("_CFRunLoopContainsTimer", cf_runloop_contains_timer as *const ()),
        ("_CFRunLoopAddObserver", cf_runloop_add_observer as *const ()),
        ("_CFRunLoopRemoveObserver", cf_runloop_remove_observer as *const ()),
        ("_CFRunLoopContainsObserver", cf_runloop_contains_observer as *const ()),
        ("_CFRunLoopPerformBlock", cf_runloop_perform_block as *const ()),
        ("_pthread_main_np", darwin_pthread_main_np as *const ()),
    ] {
        syms.insert(name, f as usize);
    }
    crate::runloop_items::register(syms);
    crate::cf_mach_port::register(syms);
}

#[cfg(test)]
mod tests {
    use super::*;

    static RUNG: AtomicUsize = AtomicUsize::new(0);
    static KEPT: AtomicUsize = AtomicUsize::new(0);
    static CAME: Mutex<Vec<(char, String)>> = Mutex::new(Vec::new());
    extern "C" fn ring(_t: *mut c_void, by: *mut c_void) {
        RUNG.fetch_add(by as usize, Ordering::SeqCst);
    }
    extern "C" fn add(by: *mut c_void) {
        RUNG.fetch_add(by as usize, Ordering::SeqCst);
    }
    extern "C" fn keep(v: *mut c_void) -> *mut c_void {
        KEPT.fetch_add(1, Ordering::SeqCst);
        v
    }
    extern "C" fn drop_it(_: *mut c_void) {
        KEPT.fetch_sub(1, Ordering::SeqCst);
    }
    extern "C" fn came(_: *mut c_void, _l: *mut c_void, m: *const c_void) {
        locked(&CAME).push(('+', cf_string_to_rust(m).unwrap()));
    }
    extern "C" fn went(_: *mut c_void, _l: *mut c_void, m: *const c_void) {
        locked(&CAME).push(('-', cf_string_to_rust(m).unwrap()));
    }
    fn alone(f: fn()) {
        std::thread::spawn(f).join().unwrap();
    }
    fn count() -> usize {
        RUNG.swap(0, Ordering::SeqCst)
    }

    #[test]
    fn only_what_has_the_mode_goes_on_in_it() {
        alone(|| {
            let l = cf_runloop_get_current();
            let (own, other) = (new_cf_string_from_str("test.Own"), new_cf_string_from_str("test.Other"));
            let common = K_CF_RUNLOOP_COMMON_MODES.0;
            // There is nothing to wait for.
            assert_eq!(cf_runloop_run_in_mode(own, 60.0, false), FINISHED);
            cf_runloop_run();
            let timer = |by: usize, every: f64| {
                let context = [0, by, keep as *const () as usize, drop_it as *const () as usize, 0];
                cf_runloop_timer_create(std::ptr::null(), 0.0, every, 0, 0, ring as *const c_void, context.as_ptr().cast())
            };
            let (a, b) = (timer(1, 1000.0), timer(10, 0.0));
            assert_eq!(KEPT.load(Ordering::SeqCst), 2);
            cf_runloop_add_timer(l, a, own);
            cf_runloop_add_timer(l, b, common);
            assert!(cf_runloop_contains_timer(l, b, common) && cf_runloop_contains_timer(l, b, std::ptr::null()) && !cf_runloop_contains_timer(l, b, own));
            assert_eq!((cf_runloop_run_in_mode(own, 0.0, false), count()), (TIMED_OUT, 1));
            assert!(cf_runloop_timer_next(a) > cf_absolute_time_now());
            // One that does not repeat goes once it fired, and with it what it had.
            assert_eq!((cf_runloop_run_in_mode(std::ptr::null(), 1.0, false), count()), (FINISHED, 10));
            assert!(!cf_runloop_contains_timer(l, b, common) && cf_runloop_timer_loop(b).is_null());
            assert_eq!(KEPT.load(Ordering::SeqCst), 1);
            cf_runloop_timer_invalidate(a);
            assert_eq!(KEPT.load(Ordering::SeqCst), 0);
            cf_release(a);
            cf_release(b);

            // A source is told of each mode, also of one that becomes common later.
            let context = [0, 5, 0, 0, 0, 0, 0, came as *const () as usize, went as *const () as usize, add as *const () as usize];
            let s = cf_runloop_source_create(std::ptr::null(), 0, context.as_ptr().cast());
            cf_runloop_add_source(l, s, common);
            cf_runloop_add_common_mode(l, other);
            assert_eq!(*locked(&CAME), [('+', "kCFRunLoopDefaultMode".to_owned()), ('+', "test.Other".to_owned())]);
            cf_runloop_source_signal(s);
            assert_eq!(cf_runloop_run_in_mode(own, 0.0, true), FINISHED);
            assert_eq!((cf_runloop_run_in_mode(other, 5.0, true), count()), (HANDLED_SOURCE, 5));
            cf_runloop_source_invalidate(s);
            assert_eq!(locked(&CAME).len(), 4);
            assert_eq!(cf_runloop_run_in_mode(other, 5.0, true), FINISHED);
            cf_release(s);
            // Something else may keep it waiting, and work given for a mode waits for that.
            let seat = attach(l, own);
            cf_runloop_enqueue_fn_in(l, other, 7 as *mut c_void, add as *const () as usize);
            assert_eq!((cf_runloop_run_in_mode(own, 0.02, true), count()), (TIMED_OUT, 0));
            assert_eq!((cf_runloop_run_in_mode(other, 0.02, true), count()), (HANDLED_SOURCE, 7));
            drop(seat);
            assert_eq!(cf_runloop_run_in_mode(own, 5.0, true), FINISHED);
            assert!(cf_runloop_copy_current_mode(l).is_null());
        });
    }
    #[test]
    fn a_timer_keeps_its_pace_and_may_be_late() {
        alone(|| {
            let l = cf_runloop_get_current();
            let context = [0usize, 0, 0, 0, 0];
            extern "C" fn nothing(_: *mut c_void, _: *mut c_void) {}
            let from = cf_absolute_time_now();
            let t = cf_runloop_timer_create(std::ptr::null(), from - 2.5, 1.0, 0, 0, nothing as *const c_void, context.as_ptr().cast());
            cf_runloop_add_timer(l, t, std::ptr::null());
            assert_eq!(cf_runloop_run_in_mode(std::ptr::null(), 0.0, false), TIMED_OUT);
            assert!((cf_runloop_timer_next(t) - (from + 0.5)).abs() < 1e-6);
            cf_runloop_timer_set_tolerance(t, 9.0);
            assert_eq!(cf_runloop_timer_tolerance(t), 0.5);
            cf_runloop_timer_invalidate(t);
            cf_release(t);
        });
    }
    #[test]
    fn a_run_loop_is_woken_and_stopped_by_others() {
        alone(|| {
            let l = cf_runloop_get_current();
            let seat = attach(l, std::ptr::null());
            let at = l as usize;
            let other = std::thread::spawn(move || {
                while !is_waiting(at as *mut c_void) {
                    std::thread::yield_now();
                }
                cf_runloop_stop(at as *mut c_void);
            });
            assert_eq!(cf_runloop_run_in_mode(std::ptr::null(), 60.0, false), STOPPED);
            other.join().unwrap();
            drop(seat);
        });
    }
}
