//! `NSTimer`, `NSRunLoop` and `NSThread`, on Core Foundation's run loops: a timer or a run loop
//! is one of those too, whichever way an app came by it.

use crate::extras::raise;
use crate::support::*;
use obuntu_abi_darwin::runloop as cf;
use obuntu_abi_objc::dispatch::objc_release;
use obuntu_abi_objc::runtime::{objc_msgSend, pin_objc_immortal};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::OnceLock;

const DEFAULT: &str = "kCFRunLoopDefaultMode";
const DISTANT: f64 = 63_113_904_000.0;

fn seconds_of(date: Id) -> f64 {
    if date.is_null() { 0.0 } else { asks_real(date, "timeIntervalSinceReferenceDate") }
}
fn date(at: f64) -> Id {
    objc_autorelease(crate::url_date::nsdate_from_reference(at))
}

// ---------------------------------------------------------------- Timers

#[derive(Default)]
struct Timer {
    cf: usize,
    target: Held,
    selector: usize,
    invocation: Held,
    block: Held,
    info: Held,
    fires: f64,
    every: f64,
    repeats: bool,
    ended: bool,
}
impl Drop for Timer {
    fn drop(&mut self) {
        obuntu_abi_darwin::sysctl::cf_release(self.cf as Id);
    }
}
#[repr(C)]
struct Context {
    version: isize,
    info: Id,
    others: [usize; 3],
}
extern "C-unwind" fn due(_: Id, timer: Id) {
    objc_retain(timer);
    pooled(|| fire(timer, std::ptr::null()));
    objc_release(timer);
}
/// Fills in a timer that was only just allocated.
fn set_up(t: Id, state: Timer) -> Id {
    let context = Context { version: 0, info: t, others: [0; 3] };
    let fires = state.fires;
    let every = if state.repeats { state.every.max(0.0001) } else { 0.0 };
    let made = cf::cf_runloop_timer_create(std::ptr::null(), fires, every, 0, 0, due as P, (&raw const context).cast()) as usize;
    with::<Timer, _>(t, |s| {
        *s = state;
        s.every = if s.repeats { every } else { 0.0 };
        s.cf = made;
    });
    t
}
fn new_timer(c: Id, state: Timer) -> Id {
    objc_autorelease(set_up(send(c, "alloc", &[]), state))
}
fn on_loop(t: Id) -> Id {
    add_timer(current_loop(NIL, std::ptr::null()), std::ptr::null(), t, NIL);
    t
}
fn by_target(at: f64, every: f64, target: Id, what: Sel, info: Id, repeats: bool) -> Timer {
    let mut t = Timer::default();
    (t.target, t.selector, t.info) = (Held::new(target), what as usize, Held::new(info));
    (t.fires, t.every, t.repeats) = (at, every, repeats);
    t
}
fn by_block(at: f64, every: f64, repeats: bool, block: Id) -> Timer {
    let mut t = Timer::default();
    (t.block, t.fires, t.every, t.repeats) = (keep_block(block), at, every, repeats);
    t
}
fn by_invocation(every: f64, call: Id, repeats: bool) -> Timer {
    send(call, "retainArguments", &[]);
    let mut t = Timer::default();
    (t.invocation, t.fires, t.every, t.repeats) = (Held::new(call), after(every), every, repeats);
    t
}
fn after(s: f64) -> f64 {
    cf::cf_absolute_time_now() + s.max(0.0)
}
extern "C-unwind" fn with_target(c: Id, _: Sel, every: f64, target: Id, what: Sel, info: Id, repeats: bool) -> Id {
    new_timer(c, by_target(after(every), every, target, what, info, repeats))
}
extern "C-unwind" fn scheduled_target(c: Id, s: Sel, every: f64, target: Id, what: Sel, info: Id, repeats: bool) -> Id {
    on_loop(with_target(c, s, every, target, what, info, repeats))
}
extern "C-unwind" fn with_block(c: Id, _: Sel, every: f64, repeats: bool, block: Id) -> Id {
    new_timer(c, by_block(after(every), every, repeats, block))
}
extern "C-unwind" fn scheduled_block(c: Id, s: Sel, every: f64, repeats: bool, block: Id) -> Id {
    on_loop(with_block(c, s, every, repeats, block))
}
extern "C-unwind" fn with_invocation(c: Id, _: Sel, every: f64, call: Id, repeats: bool) -> Id {
    new_timer(c, by_invocation(every, call, repeats))
}
extern "C-unwind" fn scheduled_invocation(c: Id, s: Sel, every: f64, call: Id, repeats: bool) -> Id {
    on_loop(with_invocation(c, s, every, call, repeats))
}
extern "C-unwind" fn init_target(t: Id, _: Sel, at: Id, every: f64, target: Id, what: Sel, info: Id, repeats: bool) -> Id {
    set_up(t, by_target(seconds_of(at), every, target, what, info, repeats))
}
extern "C-unwind" fn init_block(t: Id, _: Sel, at: Id, every: f64, repeats: bool, block: Id) -> Id {
    set_up(t, by_block(seconds_of(at), every, repeats, block))
}
extern "C-unwind" fn fire(t: Id, s: Sel) {
    let (target, what, call_, block, repeats, ended) = with::<Timer, _>(t, |s| (s.target.clone(), s.selector, s.invocation.clone(), s.block.clone(), s.repeats, s.ended));
    if ended {
        return;
    }
    if !block.get().is_null() {
        call(block.get(), &[t as u64]);
    } else if !call_.get().is_null() {
        send(call_.get(), "invoke", &[]);
    } else if !target.get().is_null() {
        objc_msgSend(target.get(), what as Sel, t as usize, 0, 0, 0);
    }
    if !repeats {
        invalidate(t, s);
    }
}
extern "C-unwind" fn invalidate(t: Id, _: Sel) {
    let gone = with::<Timer, _>(t, |s| {
        (!std::mem::replace(&mut s.ended, true)).then(|| (s.cf, std::mem::take(&mut s.target), std::mem::take(&mut s.block), std::mem::take(&mut s.invocation)))
    });
    let Some((timer, ..)) = gone else { return };
    // The run loop had it, until now.
    objc_autorelease(objc_retain(t));
    cf::cf_runloop_timer_invalidate(timer as Id);
}
extern "C-unwind" fn is_valid(t: Id, _: Sel) -> bool {
    with::<Timer, _>(t, |s| !s.ended)
}
extern "C-unwind" fn info(t: Id, _: Sel) -> Id {
    with::<Timer, _>(t, |s| s.info.get())
}
extern "C-unwind" fn every(t: Id, _: Sel) -> f64 {
    with::<Timer, _>(t, |s| s.every)
}
extern "C-unwind" fn fire_date(t: Id, _: Sel) -> Id {
    let timer = with::<Timer, _>(t, |s| s.cf);
    date(cf::cf_runloop_timer_next(timer as Id).min(DISTANT))
}
extern "C-unwind" fn set_fire_date(t: Id, _: Sel, at: Id) {
    let timer = with::<Timer, _>(t, |s| s.cf);
    cf::cf_runloop_timer_set_next_fire(timer as Id, seconds_of(at));
}
extern "C-unwind" fn slack(t: Id, _: Sel) -> f64 {
    let timer = with::<Timer, _>(t, |s| s.cf);
    cf::cf_runloop_timer_tolerance(timer as Id)
}
extern "C-unwind" fn set_slack(t: Id, _: Sel, v: f64) {
    let timer = with::<Timer, _>(t, |s| s.cf);
    cf::cf_runloop_timer_set_tolerance(timer as Id, v);
}
/// The run loop's own timer behind a timer object.
fn behind(o: *const c_void) -> usize {
    if is_a(o as Id, "NSTimer") { with::<Timer, _>(o as Id, |s| s.cf) } else { 0 }
}

// ---------------------------------------------------------------- Run loops

struct Soon {
    target: Held,
    selector: usize,
    argument: Held,
    order: usize,
    modes: Vec<usize>,
}
#[derive(Default)]
struct Loop {
    cf: usize,
    /// Messages to send when it next goes round.
    soon: Vec<Soon>,
}
fn loop_for(of: Id) -> Id {
    fn gone(o: usize) {
        with::<Loop, _>(o as Id, |l| l.cf = 0);
        objc_release(o as Id);
    }
    let new = || {
        let o = objc_retain(make(class("NSRunLoop"), Loop { cf: of as usize, ..Default::default() }));
        // The main one is there as long as the app.
        (if of == cf::cf_runloop_get_main() { pin_objc_immortal(o) } else { o }) as usize
    };
    cf::cf_runloop_object(of, new, gone) as Id
}
extern "C-unwind" fn main_loop(_: Id, _: Sel) -> Id {
    loop_for(cf::cf_runloop_get_main())
}
extern "C-unwind" fn current_loop(_: Id, _: Sel) -> Id {
    loop_for(cf::cf_runloop_get_current())
}
extern "C-unwind" fn cf_of(l: Id, _: Sel) -> Id {
    with::<Loop, _>(l, |l| l.cf) as Id
}
extern "C-unwind" fn add_timer(l: Id, s: Sel, t: Id, mode: Id) {
    // It is kept there itself, as what the run loop's own timer calls.
    cf::cf_runloop_add_timer(cf_of(l, s), t, mode);
}
extern "C-unwind" fn current_mode(l: Id, s: Sel) -> Id {
    // None outside of a run.
    string(cf::cf_runloop_copy_current_mode(cf_of(l, s))).map_or(NIL, |m| text(&m))
}
/// Runs until there was news from a source, or it is late enough. False if there is nothing in
/// the mode that could bring any.
extern "C-unwind" fn run_mode(l: Id, s: Sel, mode: Id, until: Id) -> bool {
    let on = cf_of(l, s);
    if on != cf::cf_runloop_get_current() || cf::cf_runloop_is_idle(on, mode) {
        return false;
    }
    let left = seconds_of(until) - cf::cf_absolute_time_now();
    pooled(|| cf::cf_runloop_run_in_mode(mode, left, true));
    true
}
extern "C-unwind" fn accept_input(l: Id, s: Sel, mode: Id, until: Id) {
    run_mode(l, s, mode, until);
}
extern "C-unwind" fn run_until(l: Id, s: Sel, until: Id) {
    let end = seconds_of(until);
    while run_mode(l, s, text(DEFAULT), until) && cf::cf_absolute_time_now() < end {}
}
extern "C-unwind" fn run(l: Id, s: Sel) {
    run_until(l, s, date(DISTANT));
}
extern "C-unwind" fn limit_date(l: Id, s: Sel, mode: Id) -> Id {
    if !run_mode(l, s, mode, date(0.0)) {
        return NIL;
    }
    date(cf::cf_runloop_next_timer(cf_of(l, s), mode).min(DISTANT))
}
extern "C-unwind" fn perform_block(l: Id, s: Sel, block: Id) {
    cf::cf_runloop_perform_block(cf_of(l, s), std::ptr::null(), block);
}
extern "C-unwind" fn perform_in_modes(l: Id, s: Sel, modes: Id, block: Id) {
    cf::cf_runloop_perform_block(cf_of(l, s), modes, block);
}
extern "C-unwind" fn send_soon(l: Id) {
    let on = with::<Loop, _>(l, |l| l.cf);
    let mut all: Vec<Soon> = with::<Loop, _>(l, |l| {
        l.soon.extract_if(.., |m| cf::is_running_in(on as Id, &m.modes.iter().map(|m| *m as *const c_void).collect::<Vec<_>>())).collect()
    });
    all.sort_by_key(|m| m.order);
    for m in all {
        pooled(|| objc_msgSend(m.target.get(), m.selector as Sel, m.argument.get() as usize, 0, 0, 0));
    }
}
extern "C-unwind" fn perform_once(l: Id, s: Sel, what: Sel, target: Id, argument: Id, order: usize, modes: Id) {
    let names = cf::mode_names(modes).into_iter().map(|m| m as usize).collect();
    with::<Loop, _>(l, |l| l.soon.push(Soon { target: Held::new(target), selector: what as usize, argument: Held::new(argument), order, modes: names }));
    cf::cf_runloop_enqueue_fn_in(cf_of(l, s), modes, l, send_soon as *const () as usize);
}
extern "C-unwind" fn cancel_one(l: Id, _: Sel, what: Sel, target: Id, argument: Id) {
    let gone = with::<Loop, _>(l, |l| {
        l.soon.extract_if(.., |m| m.target.get() == target && m.selector == what as usize && m.argument.get() == argument).collect::<Vec<_>>()
    });
    drop(gone);
}
extern "C-unwind" fn cancel_all(l: Id, _: Sel, target: Id) {
    let gone = with::<Loop, _>(l, |l| {
        l.soon.extract_if(.., |m| m.target.get() == target).collect::<Vec<_>>()
    });
    drop(gone);
}
extern "C-unwind" fn add_port(l: Id, _: Sel, port: Id, mode: Id) {
    send(port, "scheduleInRunLoop:forMode:", &[l as usize, mode as usize]);
}
extern "C-unwind" fn remove_port(l: Id, _: Sel, port: Id, mode: Id) {
    send(port, "removeFromRunLoop:forMode:", &[l as usize, mode as usize]);
}

// ---------------------------------------------------------------- Threads

#[derive(Default)]
struct Thread {
    target: Held,
    selector: usize,
    argument: Held,
    block: Held,
    name: String,
    stack: usize,
    quality: isize,
    priority: Option<f64>,
    details: Held,
}
/// What is asked of a thread from others, by number: its run loop and how far it is.
struct Life {
    run_loop: AtomicUsize,
    begun: AtomicBool,
    ended: AtomicBool,
    cancelled: AtomicBool,
}
#[derive(Default)]
struct Whole {
    life: Option<std::sync::Arc<Life>>,
    thread: Thread,
}
fn life(t: Id) -> std::sync::Arc<Life> {
    with::<Whole, _>(t, |w| w.life.get_or_insert_with(|| std::sync::Arc::new(Life { run_loop: AtomicUsize::new(0), begun: AtomicBool::new(false), ended: AtomicBool::new(false), cancelled: AtomicBool::new(false) })).clone())
}
fn thread<R>(t: Id, f: impl FnOnce(&mut Thread) -> R) -> R {
    with::<Whole, _>(t, |w| f(&mut w.thread))
}
static MANY: AtomicBool = AtomicBool::new(false);
static COUNT: AtomicU64 = AtomicU64::new(1);
/// The object of a thread, let go of when the thread is over.
struct Mine(std::cell::Cell<usize>);
impl Drop for Mine {
    fn drop(&mut self) {
        // The thread's own object may still be asked about; its end is all that is new.
        let t = self.0.get() as Id;
        if !t.is_null() {
            life(t).ended.store(true, Ordering::Release);
            objc_release(t);
        }
    }
}
thread_local!(static MINE: Mine = const { Mine(std::cell::Cell::new(0)) });

extern "C-unwind" fn main_thread(_: Id, _: Sel) -> Id {
    static MAIN: OnceLock<usize> = OnceLock::new();
    *MAIN.get_or_init(|| {
        let t = pin_objc_immortal(objc_retain(make(class("NSThread"), Whole::default())));
        let l = life(t);
        l.begun.store(true, Ordering::Release);
        l.run_loop.store(cf::cf_runloop_get_main() as usize, Ordering::Release);
        t as usize
    }) as Id
}
extern "C-unwind" fn current_thread(c: Id, s: Sel) -> Id {
    if cf::is_main_thread() {
        return main_thread(c, s);
    }
    // Asked as the thread is ending, there is only a new one to give.
    MINE.try_with(|m| {
        if m.0.get() == 0 {
            let t = objc_retain(make(class("NSThread"), Whole::default()));
            life(t).begun.store(true, Ordering::Release);
            life(t).run_loop.store(cf::cf_runloop_get_current() as usize, Ordering::Release);
            m.0.set(t as usize);
        }
        m.0.get() as Id
    })
    .unwrap_or_else(|_| make(class("NSThread"), Whole::default()))
}
extern "C-unwind" fn is_main(_: Id, _: Sel) -> bool {
    cf::is_main_thread()
}
extern "C-unwind" fn is_the_main(t: Id, s: Sel) -> bool {
    t == main_thread(NIL, s)
}
extern "C-unwind" fn many(_: Id, _: Sel) -> bool {
    MANY.load(Ordering::Acquire)
}
extern "C-unwind" fn init_thread(t: Id, _: Sel, target: Id, what: Sel, argument: Id) -> Id {
    thread(t, |s| (s.target, s.selector, s.argument) = (Held::new(target), what as usize, Held::new(argument)));
    t
}
extern "C-unwind" fn init_thread_block(t: Id, _: Sel, block: Id) -> Id {
    thread(t, |s| s.block = keep_block(block));
    t
}
extern "C-unwind" fn thread_main(t: Id, _: Sel) {
    let (target, what, argument, block) = thread(t, |s| (s.target.clone(), s.selector, s.argument.clone(), s.block.clone()));
    if !block.get().is_null() {
        call(block.get(), &[]);
    } else if !target.get().is_null() {
        objc_msgSend(target.get(), what as Sel, argument.get() as usize, 0, 0, 0);
    }
}
/// What `+[NSThread exit]` leaves a thread by.
struct Exit;
extern "C-unwind" fn thread_start(t: Id, _: Sel) {
    let l = life(t);
    if l.begun.swap(true, Ordering::AcqRel) {
        return raise("NSInvalidArgumentException", "*** -[NSThread start]: attempt to start the thread again");
    }
    if !MANY.swap(true, Ordering::AcqRel) {
        notify("NSWillBecomeMultiThreadedNotification", NIL, NIL);
    }
    let (name, stack) = thread(t, |s| (s.name.clone(), s.stack));
    let name = if name.is_empty() { format!("NSThread {}", COUNT.fetch_add(1, Ordering::Relaxed)) } else { name };
    let at = objc_retain(t) as usize;
    let work = move || {
        let t = at as Id;
        MINE.with(|m| m.0.set(at));
        l.run_loop.store(cf::cf_runloop_get_current() as usize, Ordering::Release);
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if !l.cancelled.load(Ordering::Acquire) {
                pooled(|| send(t, "main", &[]));
            }
        }));
        pooled(|| notify("NSThreadWillExitNotification", t, NIL));
        l.ended.store(true, Ordering::Release);
        // It is kept by whom it was given to, not by its thread.
        thread(t, |s| drop((std::mem::take(&mut s.target), std::mem::take(&mut s.argument), std::mem::take(&mut s.block))));
        if let Err(e) = r {
            if !e.is::<Exit>() {
                std::panic::resume_unwind(e);
            }
        }
    };
    if obuntu_abi_darwin::gs_tls::spawn_sized(&name, stack, work).is_err() {
        objc_release(at as Id);
        raise("NSObjectInaccessibleException", "*** -[NSThread start]: could not make a new thread");
    }
}
extern "C-unwind" fn thread_cancel(t: Id, _: Sel) {
    life(t).cancelled.store(true, Ordering::Release);
}
extern "C-unwind" fn is_cancelled(t: Id, _: Sel) -> bool {
    life(t).cancelled.load(Ordering::Acquire)
}
extern "C-unwind" fn is_finished(t: Id, _: Sel) -> bool {
    life(t).ended.load(Ordering::Acquire)
}
extern "C-unwind" fn is_executing(t: Id, _: Sel) -> bool {
    let l = life(t);
    l.begun.load(Ordering::Acquire) && !l.ended.load(Ordering::Acquire)
}
extern "C-unwind" fn detach(c: Id, _: Sel, what: Sel, target: Id, argument: Id) {
    let t = objc_autorelease(init_thread(send(c, "alloc", &[]), std::ptr::null(), target, what, argument));
    send(t, "start", &[]);
}
extern "C-unwind" fn detach_block(c: Id, _: Sel, block: Id) {
    let t = objc_autorelease(init_thread_block(send(c, "alloc", &[]), std::ptr::null(), block));
    send(t, "start", &[]);
}
extern "C-unwind" fn exit(_: Id, _: Sel) {
    std::panic::resume_unwind(Box::new(Exit));
}
extern "C-unwind" fn sleep_for(_: Id, _: Sel, s: f64) {
    if s > 0.0 {
        std::thread::sleep(std::time::Duration::try_from_secs_f64(s).unwrap_or(std::time::Duration::MAX));
    }
}
extern "C-unwind" fn sleep_until(c: Id, s: Sel, until: Id) {
    sleep_for(c, s, seconds_of(until) - cf::cf_absolute_time_now());
}
extern "C-unwind" fn details(t: Id, _: Sel) -> Id {
    let had = thread(t, |s| s.details.get());
    if !had.is_null() {
        return had;
    }
    let new = send(class("NSMutableDictionary"), "dictionary", &[]);
    thread(t, |s| s.details = Held::new(new));
    new
}
extern "C-unwind" fn thread_name(t: Id, _: Sel) -> Id {
    text(&thread(t, |s| s.name.clone()))
}
extern "C-unwind" fn set_thread_name(t: Id, s: Sel, name: Id) {
    let n = string(name).unwrap_or_default();
    if t == current_thread(NIL, s) && !cf::is_main_thread() {
        let c = std::ffi::CString::new(n.replace('\0', "")).unwrap_or_default();
        obuntu_abi_darwin::mach_sys::darwin_pthread_setname_np(c.as_ptr());
    }
    thread(t, |s| s.name = n);
}
extern "C-unwind" fn stack_size(t: Id, _: Sel) -> usize {
    let own = thread(t, |s| s.stack);
    if own == 0 { 512 << 10 } else { own }
}
extern "C-unwind" fn set_stack_size(t: Id, _: Sel, n: usize) {
    thread(t, |s| s.stack = n);
}
extern "C-unwind" fn quality(t: Id, _: Sel) -> isize {
    const DEFAULT: isize = -1;
    match thread(t, |s| s.quality) {
        0 => DEFAULT,
        q => q,
    }
}
extern "C-unwind" fn set_quality(t: Id, _: Sel, q: isize) {
    thread(t, |s| s.quality = q);
}
extern "C-unwind" fn priority(t: Id, _: Sel) -> f64 {
    thread(t, |s| s.priority).unwrap_or(0.5)
}
extern "C-unwind" fn set_priority(t: Id, _: Sel, p: f64) {
    thread(t, |s| s.priority = Some(p.clamp(0.0, 1.0)));
}
extern "C-unwind" fn current_priority(c: Id, s: Sel) -> f64 {
    priority(current_thread(c, s), s)
}
extern "C-unwind" fn set_current_priority(c: Id, s: Sel, p: f64) -> bool {
    set_priority(current_thread(c, s), s, p);
    true
}

/// A message to be sent on another thread, by its run loop.
struct Message {
    target: Held,
    selector: usize,
    argument: Held,
    done: Option<std::sync::mpsc::Sender<()>>,
}
extern "C-unwind" fn deliver(at: Id) {
    // SAFETY: made by `perform_on`, for this call only.
    let m = unsafe { Box::from_raw(at.cast::<Message>()) };
    pooled(|| objc_msgSend(m.target.get(), m.selector as Sel, m.argument.get() as usize, 0, 0, 0));
    if let Some(d) = &m.done {
        let _ = d.send(());
    }
}
extern "C-unwind" fn perform_on(o: Id, s: Sel, what: Sel, on: Id, argument: Id, wait: bool) {
    perform_on_in(o, s, what, on, argument, wait, cf::common_modes() as Id);
}
extern "C-unwind" fn perform_on_in(o: Id, s: Sel, what: Sel, on: Id, argument: Id, wait: bool, modes: Id) {
    if on == current_thread(NIL, s) && wait {
        objc_msgSend(o, what, argument as usize, 0, 0, 0);
        return;
    }
    let l = life(on);
    // One that has only just begun has no run loop for a moment.
    while l.run_loop.load(Ordering::Acquire) == 0 && l.begun.load(Ordering::Acquire) && !l.ended.load(Ordering::Acquire) {
        std::thread::yield_now();
    }
    let to = l.run_loop.load(Ordering::Acquire) as Id;
    if to.is_null() || l.ended.load(Ordering::Acquire) {
        return raise("NSDestinationInvalidException", &format!("*** -[NSObject performSelector:onThread:withObject:waitUntilDone:modes:]: target thread {on:p} is not running"));
    }
    let (done, wait_for) = std::sync::mpsc::channel();
    let m = Message { target: Held::new(o), selector: what as usize, argument: Held::new(argument), done: wait.then_some(done) };
    cf::cf_runloop_enqueue_fn_in(to, modes, Box::into_raw(Box::new(m)).cast(), deliver as *const () as usize);
    if wait {
        let _ = wait_for.recv();
    }
}

pub(crate) fn register() {
    cf::set_timer_behind(behind);
    let t = define::<Timer>("NSTimer", "NSObject");
    class_methods(t, &[
        ("timerWithTimeInterval:target:selector:userInfo:repeats:", with_target as P),
        ("scheduledTimerWithTimeInterval:target:selector:userInfo:repeats:", scheduled_target as P),
        ("timerWithTimeInterval:repeats:block:", with_block as P),
        ("scheduledTimerWithTimeInterval:repeats:block:", scheduled_block as P),
        ("timerWithTimeInterval:invocation:repeats:", with_invocation as P),
        ("scheduledTimerWithTimeInterval:invocation:repeats:", scheduled_invocation as P),
    ]);
    methods(t, &[
        ("initWithFireDate:interval:target:selector:userInfo:repeats:", init_target as P),
        ("initWithFireDate:interval:repeats:block:", init_block as P),
        ("fire", fire as P),
        ("invalidate", invalidate as P),
        ("isValid", is_valid as P),
        ("userInfo", info as P),
        ("timeInterval", every as P),
        ("fireDate", fire_date as P),
        ("setFireDate:", set_fire_date as P),
        ("tolerance", slack as P),
        ("setTolerance:", set_slack as P),
    ]);
    let l = define::<Loop>("NSRunLoop", "NSObject");
    class_methods(l, &[("mainRunLoop", main_loop as P), ("currentRunLoop", current_loop as P)]);
    methods(l, &[
        ("addTimer:forMode:", add_timer as P),
        ("runMode:beforeDate:", run_mode as P),
        ("acceptInputForMode:beforeDate:", accept_input as P),
        ("runUntilDate:", run_until as P),
        ("run", run as P),
        ("limitDateForMode:", limit_date as P),
        ("getCFRunLoop", cf_of as P),
        ("currentMode", current_mode as P),
        ("performBlock:", perform_block as P),
        ("performInModes:block:", perform_in_modes as P),
        ("performSelector:target:argument:order:modes:", perform_once as P),
        ("cancelPerformSelector:target:argument:", cancel_one as P),
        ("cancelPerformSelectorsWithTarget:", cancel_all as P),
        ("addPort:forMode:", add_port as P),
        ("removePort:forMode:", remove_port as P),
    ]);
    let t = define::<Whole>("NSThread", "NSObject");
    class_methods(t, &[
        ("mainThread", main_thread as P),
        ("currentThread", current_thread as P),
        ("isMainThread", is_main as P),
        ("isMultiThreaded", many as P),
        ("detachNewThreadSelector:toTarget:withObject:", detach as P),
        ("detachNewThreadWithBlock:", detach_block as P),
        ("sleepForTimeInterval:", sleep_for as P),
        ("sleepUntilDate:", sleep_until as P),
        ("exit", exit as P),
        ("threadPriority", current_priority as P),
        ("setThreadPriority:", set_current_priority as P),
    ]);
    methods(t, &[
        ("initWithTarget:selector:object:", init_thread as P),
        ("initWithBlock:", init_thread_block as P),
        ("start", thread_start as P),
        ("main", thread_main as P),
        ("cancel", thread_cancel as P),
        ("isCancelled", is_cancelled as P),
        ("isFinished", is_finished as P),
        ("isExecuting", is_executing as P),
        ("isMainThread", is_the_main as P),
        ("threadDictionary", details as P),
        ("name", thread_name as P),
        ("setName:", set_thread_name as P),
        ("stackSize", stack_size as P),
        ("setStackSize:", set_stack_size as P),
        ("qualityOfService", quality as P),
        ("setQualityOfService:", set_quality as P),
        ("threadPriority", priority as P),
        ("setThreadPriority:", set_priority as P),
    ]);
    methods(class("NSObject"), &[
        ("performSelector:onThread:withObject:waitUntilDone:", perform_on as P),
        ("performSelector:onThread:withObject:waitUntilDone:modes:", perform_on_in as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_objc::runtime::{class_addMethod, objc_alloc_init, objc_allocateClassPair, objc_registerClassPair, ObjcClass};
    use obuntu_abi_objc::selector::intern_sel;

    static RUNG: AtomicUsize = AtomicUsize::new(0);
    static ON_MAIN: AtomicUsize = AtomicUsize::new(9);
    extern "C-unwind" fn ring(_: Id, _: Sel, _: Id) {
        RUNG.fetch_add(1, Ordering::SeqCst);
    }
    extern "C-unwind" fn work(_: Id, _: Sel, _: Id) {
        let l = send(class("NSRunLoop"), "currentRunLoop", &[]);
        let me = send(class("NSThread"), "currentThread", &[]);
        while !asks(me, "isCancelled", &[]) {
            run_until(l, std::ptr::null(), date(after(0.02)));
        }
    }
    extern "C-unwind" fn say(_: Id, _: Sel, _: Id) {
        ON_MAIN.store(cf::is_main_thread() as usize, Ordering::SeqCst);
    }

    #[test]
    fn timers_wait_their_time_and_threads_take_messages() {
        crate::init_foundation_classes();
        let c = objc_allocateClassPair(class("NSObject") as *const ObjcClass, c"RunLoopTestThing".as_ptr(), 0);
        for (s, f) in [("ring:", ring as P), ("work:", work as P), ("say:", say as P)] {
            class_addMethod(c, intern_sel(s), f, c"v@:@".as_ptr());
        }
        objc_registerClassPair(c);
        // On a thread of its own, whose run loop nothing else uses.
        let c = c as usize;
        std::thread::spawn(move || {
            let o = objc_alloc_init(c as *const ObjcClass);
            let l = send(class("NSRunLoop"), "currentRunLoop", &[]);
            let (ring, say) = (intern_sel("ring:"), intern_sel("say:"));
            let t = scheduled_target(class("NSTimer"), std::ptr::null(), 0.03, o, ring, NIL, true);
            run_mode(l, std::ptr::null(), text(DEFAULT), date(after(0.0)));
            assert_eq!(RUNG.load(Ordering::SeqCst), 0, "a timer does not fire before its time");
            run_until(l, std::ptr::null(), date(after(0.25)));
            let n = RUNG.load(Ordering::SeqCst);
            assert!((3..=9).contains(&n), "{n}");
            send(t, "invalidate", &[]);
            run_until(l, std::ptr::null(), date(after(0.07)));
            assert_eq!(RUNG.load(Ordering::SeqCst), n);
            assert!(!asks(t, "isValid", &[]));

            let other = objc_autorelease(send(send(class("NSThread"), "alloc", &[]), "initWithTarget:selector:object:", &[o as usize, intern_sel("work:") as usize, 0]));
            send(other, "start", &[]);
            send(o, "performSelector:onThread:withObject:waitUntilDone:", &[say as usize, other as usize, 0, 1]);
            assert_eq!(ON_MAIN.load(Ordering::SeqCst), 0);
            assert!(asks(other, "isExecuting", &[]));
            send(other, "cancel", &[]);
            while !asks(other, "isFinished", &[]) {
                std::thread::yield_now();
            }
        })
        .join()
        .unwrap();
    }
}
