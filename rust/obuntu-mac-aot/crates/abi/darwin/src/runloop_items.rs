//! What a run loop is given: `CFRunLoopSource`, `CFRunLoopTimer` and `CFRunLoopObserver`.

use crate::counted::{self, Counted, Hold, Kind, Uses};
use crate::guest_call;
use crate::runloop::{cf_absolute_time_now, locked, take_off, What};
use std::collections::HashMap;
use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

type P = *const ();

/// Calls a function of the app from a run loop. Nothing above can catch, so an exception that
/// escapes goes to what the program does with those nobody catches.
pub(crate) fn callout(f: usize, args: &[usize]) -> usize {
    if f < 0x1000 {
        return 0;
    }
    let all: Vec<u64> = args.iter().map(|a| *a as u64).collect();
    if let Some(r) = guest_call::try_foreign(f, &all) {
        return r as usize;
    }
    struct Call(usize, [usize; 4], usize);
    unsafe extern "C-unwind" fn go(c: *mut c_void) {
        // SAFETY: the call below, and a function that takes at most as many.
        unsafe {
            let c = &mut *c.cast::<Call>();
            let f: unsafe extern "C-unwind" fn(usize, usize, usize, usize) -> usize = std::mem::transmute(c.0);
            c.2 = f(c.1[0], c.1[1], c.1[2], c.1[3]);
        }
    }
    let a = |i: usize| args.get(i).copied().unwrap_or(0);
    let mut c = Call(f, [a(0), a(1), a(2), a(3)], 0);
    #[cfg(target_arch = "x86_64")]
    guest_call::call_catching(go, (&raw mut c).cast());
    #[cfg(not(target_arch = "x86_64"))]
    unsafe {
        go((&raw mut c).cast())
    };
    c.2
}

// ---------------------------------------------------------------- What an app gives with them

const VERSION: usize = 0;
const INFO: usize = 1;
const RETAIN: usize = 2;
const RELEASE: usize = 3;
/// A context: its version, the app's own value, how that is kept, let go of and described, and
/// for a source what more it does.
pub(crate) struct Context<const N: usize> {
    words: [usize; N],
    info: AtomicUsize,
    gone: AtomicBool,
}
impl<const N: usize> Context<N> {
    /// Reads as many words as there are in it.
    pub fn new(at: *const c_void, size: impl Fn(usize) -> usize) -> Self {
        let mut words = [0; N];
        if !at.is_null() {
            let at = at.cast::<usize>();
            // SAFETY: a context the caller gives, of the size its version says.
            unsafe {
                let n = size(*at).min(N);
                std::ptr::copy_nonoverlapping(at, words.as_mut_ptr(), n);
            }
        }
        let info = if words[RETAIN] != 0 { callout(words[RETAIN], &[words[INFO]]) } else { words[INFO] };
        Context { words, info: AtomicUsize::new(info), gone: AtomicBool::new(false) }
    }
    pub fn info(&self) -> usize {
        self.info.load(Ordering::Acquire)
    }
    pub fn write(&self, to: *mut c_void, size: impl Fn(usize) -> usize) {
        if !to.is_null() {
            let mut w = self.words;
            w[INFO] = self.info();
            // SAFETY: room for one of this version, as the caller says.
            unsafe { std::ptr::copy_nonoverlapping(w.as_ptr(), to.cast::<usize>(), size(w[VERSION]).min(N)) };
        }
    }
    /// The app's value is not used any more.
    pub fn let_go(&self) {
        if !self.gone.swap(true, Ordering::AcqRel) && self.words[RELEASE] != 0 {
            callout(self.words[RELEASE], &[self.info()]);
        }
    }
}
impl<const N: usize> Drop for Context<N> {
    fn drop(&mut self) {
        self.let_go();
    }
}
pub(crate) const SIMPLE: fn(usize) -> usize = |_| 5;

/// A block an item calls, until it is no longer valid.
struct Block(AtomicUsize);
impl Block {
    fn new(b: *mut c_void) -> Block {
        Block(AtomicUsize::new(if (b as usize) > 0x1000 { crate::sync::block_copy(b) as usize } else { 0 }))
    }
    /// Calls it with itself first; false if there is none.
    fn call(&self, args: &[usize]) -> bool {
        let b = self.0.load(Ordering::Acquire);
        if b == 0 {
            return false;
        }
        let b = crate::sync::block_copy(b as *mut c_void);
        let all: Vec<usize> = std::iter::once(b as usize).chain(args.iter().copied()).collect();
        // SAFETY: a block, whose code is its third word.
        callout(unsafe { *b.cast::<usize>().add(2) }, &all);
        crate::sync::block_release(b);
        true
    }
    fn let_go(&self) {
        let b = self.0.swap(0, Ordering::AcqRel);
        if b != 0 {
            crate::sync::block_release(b as *mut c_void);
        }
    }
}
impl Drop for Block {
    fn drop(&mut self) {
        self.let_go();
    }
}

fn address<T: Uses>(v: &T) -> *mut c_void {
    v as *const T as *mut c_void
}
macro_rules! item {
    ($t:ident, $id:expr, $at:ident) => {
        impl Counted for $t {
            const KIND: &'static Kind = {
                static KIND: Kind = Kind { type_id: $id, retain: counted::retain::<$t>, release: counted::release::<$t> };
                &KIND
            };
        }
        impl Uses for $t {
            fn uses(&self) -> &AtomicUsize {
                &self.uses
            }
        }
        impl $t {
            pub fn is_valid(&self) -> bool {
                self.valid.load(Ordering::Acquire)
            }
        }
        pub(crate) fn $at(p: *const c_void) -> Option<Hold<$t>> {
            Hold::of(p)
        }
    };
}

// ---------------------------------------------------------------- Sources

const SOURCE_TYPE: usize = 35;
const OBSERVER_TYPE: usize = 36;
const TIMER_TYPE: usize = 37;
/// The words of a source's context that do something.
const SCHEDULE: usize = 7;
const CANCEL: usize = 8;
const PERFORM: usize = 9;
const PORT: usize = 7;
const PERFORM_PORT: usize = 8;
fn source_size(version: usize) -> usize {
    if version == 1 { 9 } else { 10 }
}

enum From {
    /// Whoever signals it.
    Signals,
    /// A `CFFileDescriptor`, which is kept.
    File(usize),
    /// A `CFMachPort`, which is kept.
    Port(usize),
}
pub(crate) struct Source {
    uses: AtomicUsize,
    valid: AtomicBool,
    pub order: isize,
    from: From,
    context: Context<10>,
    signalled: AtomicBool,
    /// The run loops it is on.
    on: Mutex<Vec<usize>>,
}
item!(Source, SOURCE_TYPE, source_at);
impl Drop for Source {
    fn drop(&mut self) {
        if let From::File(o) | From::Port(o) = self.from {
            crate::sysctl::cf_release(o as *mut c_void);
        }
    }
}
fn new_source(order: isize, from: From, context: *const c_void) -> *mut c_void {
    if let From::File(o) | From::Port(o) = from {
        crate::sysctl::cf_retain(o as *mut c_void);
    }
    counted::own(Source {
        uses: AtomicUsize::new(1),
        valid: AtomicBool::new(true),
        order,
        from,
        context: Context::new(context, source_size),
        signalled: AtomicBool::new(false),
        on: Mutex::new(Vec::new()),
    })
}
impl Source {
    fn port(&self) -> u32 {
        match self.from {
            From::Port(p) => crate::cf_mach_port::cf_mach_port_get_port(p as *const c_void),
            From::Signals if self.context.words[VERSION] == 1 => callout(self.context.words[PORT], &[self.context.info()]) as u32,
            _ => 0,
        }
    }
    /// The descriptor that is ready when there is news, and for what it is asked.
    pub fn waits_for(&self) -> Option<(c_int, i16)> {
        if let From::File(f) = self.from {
            return crate::cf_fd::wanted(f as *const c_void);
        }
        match self.port() {
            0 => None,
            p => Some((crate::mach_ipc::mach_port_evfd(p)?, crate::cf_fd::POLLIN)),
        }
    }
    pub fn is_signalled(&self) -> bool {
        self.is_valid() && self.signalled.load(Ordering::Acquire)
    }
    /// Does what there is for it to do; false for nothing.
    pub fn look(&self) -> bool {
        let info = self.context.info();
        match self.from {
            From::File(f) => crate::cf_fd::poll_and_dispatch(f as *mut c_void),
            From::Port(p) => crate::cf_mach_port::receive(p as *mut c_void),
            From::Signals if self.context.words[VERSION] == 1 => {
                let Some(mut m) = crate::cf_mach_port::message(self.port()) else { return false };
                let reply = callout(self.context.words[PERFORM_PORT], &[m.as_mut_ptr() as usize, m.len(), 0, info]);
                if reply != 0 {
                    extern "C" {
                        fn free(p: *mut c_void);
                    }
                    let _ = crate::mach_ipc::mach_msg_send(reply as *mut crate::mach_ipc::MachMsgHeader);
                    // SAFETY: an answer is the receiver's to free.
                    unsafe { free(reply as *mut c_void) };
                }
                true
            }
            From::Signals => {
                let was = self.signalled.swap(false, Ordering::AcqRel);
                if was {
                    callout(self.context.words[PERFORM], &[info]);
                }
                was
            }
        }
    }
    pub fn came_on(&self, l: usize) {
        let mut on = locked(&self.on);
        if !on.contains(&l) {
            on.push(l);
        }
    }
    pub fn went_off(&self, l: usize) {
        locked(&self.on).retain(|x| *x != l);
    }
    fn when(&self, what: usize, l: *mut c_void, mode: *const c_void) {
        if self.context.words[VERSION] == 0 {
            callout(self.context.words[what], &[self.context.info(), l as usize, mode as usize]);
        }
    }
    pub fn scheduled(&self, l: *mut c_void, mode: *const c_void) {
        self.when(SCHEDULE, l, mode);
    }
    pub fn cancelled(&self, l: *mut c_void, mode: *const c_void) {
        self.when(CANCEL, l, mode);
    }
    fn wake(&self) {
        let on = locked(&self.on).clone();
        on.into_iter().for_each(|l| crate::runloop::cf_runloop_wake_up(l as *mut c_void));
    }
}
pub extern "C" fn cf_runloop_source_create(_alloc: *const c_void, order: isize, context: *const c_void) -> *mut c_void {
    new_source(order, From::Signals, context)
}
pub(crate) fn source_of_file(file: *mut c_void, order: isize) -> *mut c_void {
    new_source(order, From::File(file as usize), std::ptr::null())
}
pub(crate) fn source_of_port(port: *mut c_void, order: isize) -> *mut c_void {
    new_source(order, From::Port(port as usize), std::ptr::null())
}
pub extern "C" fn cf_runloop_source_signal(s: *mut c_void) {
    if let Some(s) = source_at(s) {
        if s.is_valid() {
            s.signalled.store(true, Ordering::Release);
            s.wake();
        }
    }
}
/// Something about what a source is behind has changed.
pub(crate) fn source_changed(s: *mut c_void) {
    if let Some(s) = source_at(s) {
        s.wake();
    }
}
pub extern "C" fn cf_runloop_source_invalidate(s: *mut c_void) {
    let Some(src) = source_at(s) else { return };
    if src.valid.swap(false, Ordering::AcqRel) {
        let on = std::mem::take(&mut *locked(&src.on));
        on.into_iter().for_each(|l| take_off(l, What::Source, s));
        src.context.let_go();
    }
}
extern "C" fn source_order(s: *const c_void) -> isize {
    source_at(s).map_or(0, |s| s.order)
}
extern "C" fn source_valid(s: *const c_void) -> bool {
    source_at(s).is_some_and(|s| s.is_valid())
}
extern "C" fn source_context(s: *const c_void, to: *mut c_void) {
    if let Some(s) = source_at(s) {
        s.context.write(to, source_size);
    }
}
extern "C" fn source_type() -> usize {
    SOURCE_TYPE
}

/// A run loop that had it is no more.
pub(crate) fn forget(item: *const c_void, l: usize) {
    if let Some(s) = source_at(item) {
        s.went_off(l);
    } else if let Some(t) = timer_at(item) {
        t.went_off();
    } else if let Some(o) = observer_at(item) {
        o.went_off();
    }
}

// ---------------------------------------------------------------- Timers

pub(crate) struct Timer {
    uses: AtomicUsize,
    valid: AtomicBool,
    pub order: isize,
    interval: f64,
    /// When it is due, and how much later it may be: numbers by their bits.
    next: AtomicU64,
    slack: AtomicU64,
    code: usize,
    block: Block,
    context: Context<5>,
    fires: AtomicBool,
    on: AtomicUsize,
}
item!(Timer, TIMER_TYPE, timer_at);
impl Timer {
    fn repeats(&self) -> bool {
        self.interval > 0.0
    }
    /// When it fires next; never while it does so.
    pub fn next(&self) -> f64 {
        if !self.is_valid() || self.fires.load(Ordering::Acquire) { f64::INFINITY } else { self.date() }
    }
    fn date(&self) -> f64 {
        f64::from_bits(self.next.load(Ordering::Acquire))
    }
    /// The latest it may fire, for others to be done with it.
    pub fn latest(&self) -> f64 {
        self.next() + f64::from_bits(self.slack.load(Ordering::Acquire))
    }
    pub fn came_on(&self, l: usize) -> bool {
        self.on.compare_exchange(0, l, Ordering::AcqRel, Ordering::Acquire).is_ok_and(|_| true) || self.on.load(Ordering::Acquire) == l
    }
    pub fn went_off(&self) {
        self.on.store(0, Ordering::Release);
    }
    /// Fires if it is due; false if it is not.
    pub fn fire(&self, now: f64) -> bool {
        let due = self.next();
        if due > now {
            return false;
        }
        self.fires.store(true, Ordering::Release);
        if !self.block.call(&[address(self) as usize]) {
            callout(self.code, &[address(self) as usize, self.context.info()]);
        }
        if !self.repeats() {
            cf_runloop_timer_invalidate(address(self));
        } else if self.date() == due {
            // At its own pace, without those that were missed.
            let now = cf_absolute_time_now();
            let missed = ((now - due) / self.interval).floor().max(0.0);
            let mut next = due + (missed + 1.0) * self.interval;
            if next <= now {
                next = now + self.interval;
            }
            let _ = self.next.compare_exchange(due.to_bits(), next.to_bits(), Ordering::AcqRel, Ordering::Acquire);
        }
        self.fires.store(false, Ordering::Release);
        true
    }
}
fn new_timer(at: f64, interval: f64, order: isize, code: usize, block: *mut c_void, context: *const c_void) -> *mut c_void {
    counted::own(Timer {
        uses: AtomicUsize::new(1),
        valid: AtomicBool::new(true),
        order,
        interval: if interval.is_nan() { 0.0 } else { interval.max(0.0) },
        next: AtomicU64::new(at.to_bits()),
        slack: AtomicU64::new(0),
        code,
        block: Block::new(block),
        context: Context::new(context, SIMPLE),
        fires: AtomicBool::new(false),
        on: AtomicUsize::new(0),
    })
}

/// Finds the timer behind an `NSTimer`, which may be used as one.
static BEHIND: OnceLock<fn(*const c_void) -> usize> = OnceLock::new();
pub fn set_timer_behind(f: fn(*const c_void) -> usize) {
    let _ = BEHIND.set(f);
}
pub(crate) fn behind(t: *const c_void) -> *mut c_void {
    if t.is_null() || timer_at(t).is_some() {
        return t as *mut c_void;
    }
    BEHIND.get().map_or(0, |f| f(t)) as *mut c_void
}
fn timer(t: *const c_void) -> Option<Hold<Timer>> {
    timer_at(behind(t))
}

pub extern "C" fn cf_runloop_timer_create(_alloc: *const c_void, at: f64, interval: f64, _flags: usize, order: isize, f: *const c_void, context: *const c_void) -> *mut c_void {
    new_timer(at, interval, order, f as usize, std::ptr::null_mut(), context)
}
pub extern "C" fn cf_runloop_timer_create_with_handler(_alloc: *const c_void, at: f64, interval: f64, _flags: usize, order: isize, block: *mut c_void) -> *mut c_void {
    new_timer(at, interval, order, 0, block, std::ptr::null())
}
pub extern "C" fn cf_runloop_timer_set_next_fire(t: *mut c_void, at: f64) {
    let Some(t) = timer(t) else { return };
    t.next.store(at.to_bits(), Ordering::Release);
    crate::runloop::cf_runloop_wake_up(t.on.load(Ordering::Acquire) as *mut c_void);
}
pub extern "C" fn cf_runloop_timer_invalidate(t: *mut c_void) {
    let Some(t) = timer(t) else { return };
    if t.valid.swap(false, Ordering::AcqRel) {
        let l = t.on.swap(0, Ordering::AcqRel);
        if l != 0 {
            take_off(l, What::Timer, t.at());
        }
        t.block.let_go();
        t.context.let_go();
    }
}
pub extern "C" fn cf_runloop_timer_set_tolerance(t: *mut c_void, s: f64) {
    if let Some(t) = timer(t) {
        // One that repeats is never so late that it misses a time.
        let most = if t.repeats() { t.interval / 2.0 } else { f64::MAX };
        t.slack.store(if s > 0.0 { s.min(most) } else { 0.0 }.to_bits(), Ordering::Release);
    }
}
pub extern "C" fn cf_runloop_timer_tolerance(t: *const c_void) -> f64 {
    timer(t).map_or(0.0, |t| f64::from_bits(t.slack.load(Ordering::Acquire)))
}
pub extern "C" fn cf_runloop_timer_get_interval(t: *const c_void) -> f64 {
    timer(t).map_or(0.0, |t| t.interval)
}
/// When a timer fires next.
pub extern "C" fn cf_runloop_timer_next(t: *const c_void) -> f64 {
    timer(t).filter(|t| t.is_valid()).map_or(0.0, |t| t.date())
}
/// The run loop a timer is on; null if none.
pub fn cf_runloop_timer_loop(t: *const c_void) -> *mut c_void {
    timer(t).map_or(0, |t| t.on.load(Ordering::Acquire)) as *mut c_void
}
extern "C" fn timer_repeats(t: *const c_void) -> bool {
    timer(t).is_some_and(|t| t.repeats())
}
extern "C" fn timer_order(t: *const c_void) -> isize {
    timer(t).map_or(0, |t| t.order)
}
extern "C" fn timer_valid(t: *const c_void) -> bool {
    timer(t).is_some_and(|t| t.is_valid())
}
extern "C" fn timer_context(t: *const c_void, to: *mut c_void) {
    if let Some(t) = timer(t) {
        t.context.write(to, SIMPLE);
    }
}
extern "C" fn timer_type() -> usize {
    TIMER_TYPE
}

// ---------------------------------------------------------------- Observers

pub(crate) struct Observer {
    uses: AtomicUsize,
    valid: AtomicBool,
    pub order: isize,
    activities: usize,
    repeats: bool,
    code: usize,
    block: Block,
    context: Context<5>,
    tells: AtomicBool,
    on: AtomicUsize,
}
item!(Observer, OBSERVER_TYPE, observer_at);
impl Observer {
    pub fn came_on(&self, l: usize) -> bool {
        self.on.compare_exchange(0, l, Ordering::AcqRel, Ordering::Acquire).is_ok() || self.on.load(Ordering::Acquire) == l
    }
    pub fn went_off(&self) {
        self.on.store(0, Ordering::Release);
    }
    pub fn tell(&self, activity: usize) {
        // One that is told of something is not told of what a run inside of that does.
        if self.activities & activity == 0 || !self.is_valid() || self.tells.swap(true, Ordering::AcqRel) {
            return;
        }
        if !self.block.call(&[address(self) as usize, activity]) {
            callout(self.code, &[address(self) as usize, activity, self.context.info()]);
        }
        if !self.repeats {
            cf_runloop_observer_invalidate(address(self));
        }
        self.tells.store(false, Ordering::Release);
    }
}
fn new_observer(activities: usize, repeats: bool, order: isize, code: usize, block: *mut c_void, context: *const c_void) -> *mut c_void {
    counted::own(Observer {
        uses: AtomicUsize::new(1),
        valid: AtomicBool::new(true),
        order,
        activities,
        repeats,
        code,
        block: Block::new(block),
        context: Context::new(context, SIMPLE),
        tells: AtomicBool::new(false),
        on: AtomicUsize::new(0),
    })
}
pub extern "C" fn cf_runloop_observer_create(_alloc: *const c_void, activities: usize, repeats: bool, order: isize, f: *const c_void, context: *const c_void) -> *mut c_void {
    new_observer(activities, repeats, order, f as usize, std::ptr::null_mut(), context)
}
pub extern "C" fn cf_runloop_observer_create_with_handler(_alloc: *const c_void, activities: usize, repeats: u8, order: isize, block: *mut c_void) -> *mut c_void {
    new_observer(activities, repeats != 0, order, 0, block, std::ptr::null())
}
pub extern "C" fn cf_runloop_observer_invalidate(o: *mut c_void) {
    let Some(ob) = observer_at(o) else { return };
    if ob.valid.swap(false, Ordering::AcqRel) {
        let l = ob.on.swap(0, Ordering::AcqRel);
        if l != 0 {
            take_off(l, What::Observer, o);
        }
        ob.block.let_go();
        ob.context.let_go();
    }
}
extern "C" fn observer_activities(o: *const c_void) -> usize {
    observer_at(o).map_or(0, |o| o.activities)
}
extern "C" fn observer_repeats(o: *const c_void) -> bool {
    observer_at(o).is_some_and(|o| o.repeats)
}
extern "C" fn observer_order(o: *const c_void) -> isize {
    observer_at(o).map_or(0, |o| o.order)
}
extern "C" fn observer_valid(o: *const c_void) -> bool {
    observer_at(o).is_some_and(|o| o.is_valid())
}
extern "C" fn observer_context(o: *const c_void, to: *mut c_void) {
    if let Some(o) = observer_at(o) {
        o.context.write(to, SIMPLE);
    }
}
extern "C" fn observer_type() -> usize {
    OBSERVER_TYPE
}

pub(crate) fn register(syms: &mut HashMap<&'static str, usize>) {
    for (name, f) in [
        ("_CFRunLoopSourceCreate", cf_runloop_source_create as P),
        ("_CFRunLoopSourceSignal", cf_runloop_source_signal as P),
        ("_CFRunLoopSourceInvalidate", cf_runloop_source_invalidate as P),
        ("_CFRunLoopSourceIsValid", source_valid as P),
        ("_CFRunLoopSourceGetOrder", source_order as P),
        ("_CFRunLoopSourceGetContext", source_context as P),
        ("_CFRunLoopSourceGetTypeID", source_type as P),
        ("_CFRunLoopTimerCreate", cf_runloop_timer_create as P),
        ("_CFRunLoopTimerCreateWithHandler", cf_runloop_timer_create_with_handler as P),
        ("_CFRunLoopTimerSetNextFireDate", cf_runloop_timer_set_next_fire as P),
        ("_CFRunLoopTimerGetNextFireDate", cf_runloop_timer_next as P),
        ("_CFRunLoopTimerGetInterval", cf_runloop_timer_get_interval as P),
        ("_CFRunLoopTimerSetTolerance", cf_runloop_timer_set_tolerance as P),
        ("_CFRunLoopTimerGetTolerance", cf_runloop_timer_tolerance as P),
        ("_CFRunLoopTimerDoesRepeat", timer_repeats as P),
        ("_CFRunLoopTimerGetOrder", timer_order as P),
        ("_CFRunLoopTimerInvalidate", cf_runloop_timer_invalidate as P),
        ("_CFRunLoopTimerIsValid", timer_valid as P),
        ("_CFRunLoopTimerGetContext", timer_context as P),
        ("_CFRunLoopTimerGetTypeID", timer_type as P),
        ("_CFRunLoopObserverCreate", cf_runloop_observer_create as P),
        ("_CFRunLoopObserverCreateWithHandler", cf_runloop_observer_create_with_handler as P),
        ("_CFRunLoopObserverGetActivities", observer_activities as P),
        ("_CFRunLoopObserverDoesRepeat", observer_repeats as P),
        ("_CFRunLoopObserverGetOrder", observer_order as P),
        ("_CFRunLoopObserverInvalidate", cf_runloop_observer_invalidate as P),
        ("_CFRunLoopObserverIsValid", observer_valid as P),
        ("_CFRunLoopObserverGetContext", observer_context as P),
        ("_CFRunLoopObserverGetTypeID", observer_type as P),
    ] {
        syms.insert(name, f as usize);
    }
}
