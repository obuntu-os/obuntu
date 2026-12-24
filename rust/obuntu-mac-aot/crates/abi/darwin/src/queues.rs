//! Dispatch queues: work done in order or side by side, on threads that are kept for it.
//!
//! A queue hands its work to the queue it targets, and that one to its own target, until the
//! work is at a root: the threads here, or the main thread's run loop. A serial queue gives its
//! target one piece at a time, "do what I have", and so nothing of two queues that target a
//! serial one ever runs at once.

use crate::guest_call;
use crate::sync::{dispatch_release, dispatch_retain, is_main_queue, DispatchMeta, DISPATCH_QUEUE_MAGIC};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

pub type Function = extern "C" fn(*mut c_void);

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// --- What a queue is ---

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Main,
    /// One of the global queues.
    Root,
    Serial,
    Concurrent,
}

pub const QOS_INTERACTIVE: u32 = 0x21;
pub const QOS_INITIATED: u32 = 0x19;
pub const QOS_DEFAULT: u32 = 0x15;
pub const QOS_UTILITY: u32 = 0x11;
pub const QOS_BACKGROUND: u32 = 0x09;

#[repr(C)]
pub struct DispatchQueue {
    meta: DispatchMeta,
    kind: Kind,
    label: CString,
    qos: (u32, c_int),
    /// The queue it hands its work to, which it keeps; none is the threads'.
    target: AtomicUsize,
    state: Mutex<State>,
    /// What apps keep with it: by key, a value and what to call with it at the end.
    specific: Mutex<HashMap<usize, (usize, usize)>>,
}

#[derive(Default)]
struct State {
    items: VecDeque<Item>,
    /// How many run side by side.
    running: usize,
    /// One runs that no other may run beside.
    alone: bool,
    /// A serial queue has asked its target for a turn.
    asked: bool,
    suspended: usize,
    /// It was made not to start, and counts as suspended, until it is activated.
    inactive: bool,
}

struct Item {
    work: Work,
    barrier: bool,
}
enum Work {
    Call(usize, usize),
    /// A thread that waits for its turn to do its work itself.
    Turn(Arc<Turn>),
    Job(Job),
}
/// What a queue asks of its target, which keeps the queue for that long.
enum Job {
    Drain(Kept),
    One(Kept, Box<Item>),
    /// Something for the threads themselves.
    Help(Box<dyn FnOnce() + Send>),
}
/// A queue that is kept.
struct Kept(usize);
impl Kept {
    fn new(q: &DispatchQueue) -> Kept {
        let at = q as *const DispatchQueue as *mut c_void;
        dispatch_retain(at);
        Kept(at as usize)
    }
    fn queue(&self) -> &DispatchQueue {
        unsafe { &*(self.0 as *const DispatchQueue) }
    }
}
impl Drop for Kept {
    fn drop(&mut self) {
        dispatch_release(self.0 as *mut c_void);
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Phase {
    Waits,
    Goes,
    Done,
}
struct Turn(Mutex<Phase>, Condvar);
impl Turn {
    fn set(&self, p: Phase) {
        *locked(&self.0) = p;
        self.1.notify_all();
    }
    fn wait(&self, p: Phase) {
        let mut now = locked(&self.0);
        while *now != p {
            now = self.1.wait(now).unwrap_or_else(|e| e.into_inner());
        }
    }
}

fn new_queue(meta: DispatchMeta, kind: Kind, label: &CStr, qos: (u32, c_int), target: usize) -> DispatchQueue {
    DispatchQueue { meta, kind, label: label.to_owned(), qos, target: AtomicUsize::new(target), state: Mutex::default(), specific: Mutex::default() }
}
/// The queue at an address, the main one by either of its addresses.
fn queue<'a>(q: *const c_void) -> Option<&'a DispatchQueue> {
    if is_main_queue(q) {
        return Some(main_queue());
    }
    if (q as usize) < 0x1000 || q as usize & 7 != 0 {
        return None;
    }
    let q = unsafe { &*(q as *const DispatchQueue) };
    (q.meta.magic == DISPATCH_QUEUE_MAGIC).then_some(q)
}
fn main_queue() -> &'static DispatchQueue {
    static MAIN: OnceLock<Box<DispatchQueue>> = OnceLock::new();
    MAIN.get_or_init(|| Box::new(new_queue(DispatchMeta::new_static(DISPATCH_QUEUE_MAGIC), Kind::Main, c"com.apple.main-thread", (QOS_INTERACTIVE, 0), 0)))
}
pub extern "C" fn dispatch_get_main_queue() -> *mut c_void {
    main_queue() as *const DispatchQueue as *mut c_void
}

/// Which of the global queues an identifier means: a class of work, or one of the old priorities.
fn root(which: isize) -> &'static DispatchQueue {
    static ROOTS: OnceLock<[Box<DispatchQueue>; 5]> = OnceLock::new();
    let roots = ROOTS.get_or_init(|| {
        [
            (c"com.apple.root.user-interactive-qos", QOS_INTERACTIVE),
            (c"com.apple.root.user-initiated-qos", QOS_INITIATED),
            (c"com.apple.root.default-qos", QOS_DEFAULT),
            (c"com.apple.root.utility-qos", QOS_UTILITY),
            (c"com.apple.root.background-qos", QOS_BACKGROUND),
        ]
        .map(|(name, qos)| Box::new(new_queue(DispatchMeta::new_static(DISPATCH_QUEUE_MAGIC), Kind::Root, name, (qos, 0), 0)))
    });
    &roots[match which {
        0x21 => 0,
        0x19 | 2 => 1,
        0x11 | -2 => 3,
        0x09 | -32768 => 4,
        _ => 2,
    }]
}
pub extern "C" fn dispatch_get_global_queue(which: isize, _flags: usize) -> *mut c_void {
    root(which) as *const DispatchQueue as *mut c_void
}

// --- How a queue is asked for ---

const ATTRIBUTE_MAGIC: u64 = 0x4743_4451_4154_5452;
#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
struct Attribute {
    magic: u64,
    concurrent: bool,
    inactive: bool,
    qos: (u32, c_int),
}
/// No attribute is a serial queue, and any that is not known here is the concurrent one.
fn attribute(a: *const c_void) -> Attribute {
    let plain = Attribute { magic: ATTRIBUTE_MAGIC, concurrent: false, inactive: false, qos: (0, 0) };
    if a.is_null() {
        return plain;
    }
    let made = locked(attributes()).iter().any(|k| std::ptr::eq(&**k, a.cast()));
    if made { unsafe { *(a as *const Attribute) } } else { Attribute { concurrent: true, ..plain } }
}
/// Attributes are never freed, and there is one of each.
#[allow(clippy::vec_box)] // They are known by their addresses.
fn attributes() -> &'static Mutex<Vec<Box<Attribute>>> {
    static MADE: Mutex<Vec<Box<Attribute>>> = Mutex::new(Vec::new());
    &MADE
}
fn attribute_like(a: Attribute) -> *mut c_void {
    let mut all = locked(attributes());
    let at = all.iter().position(|k| **k == a).unwrap_or_else(|| {
        all.push(Box::new(a));
        all.len() - 1
    });
    &*all[at] as *const Attribute as *mut c_void
}
pub extern "C" fn dispatch_queue_attr_make_with_qos_class(a: *const c_void, qos: u32, priority: c_int) -> *mut c_void {
    attribute_like(Attribute { qos: (qos, priority), ..attribute(a) })
}
pub extern "C" fn dispatch_queue_attr_make_initially_inactive(a: *const c_void) -> *mut c_void {
    attribute_like(Attribute { inactive: true, ..attribute(a) })
}
/// Every piece of work has what it autoreleased let go when it is done, whatever is asked for.
pub extern "C" fn dispatch_queue_attr_make_with_autorelease_frequency(a: *const c_void, _frequency: usize) -> *mut c_void {
    a as *mut c_void
}

pub extern "C" fn dispatch_queue_create_with_target(label: *const c_char, attr: *const c_void, target: *mut c_void) -> *mut c_void {
    let label = if label.is_null() { c"" } else { unsafe { CStr::from_ptr(label) } };
    let a = attribute(attr);
    // On the main thread there is only one at a time.
    let side_by_side = a.concurrent && !queue(target).is_some_and(|t| t.chain().any(|q| q.kind == Kind::Main));
    let kind = if side_by_side { Kind::Concurrent } else { Kind::Serial };
    let target = queue(target).map_or(0, |t| {
        dispatch_retain(t as *const DispatchQueue as *mut c_void);
        t as *const DispatchQueue as usize
    });
    let q = new_queue(DispatchMeta::new(DISPATCH_QUEUE_MAGIC), kind, label, a.qos, target);
    {
        let mut s = locked(&q.state);
        (s.inactive, s.suspended) = (a.inactive, a.inactive as usize);
    }
    Box::into_raw(Box::new(q)) as *mut c_void
}
pub extern "C" fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut c_void {
    dispatch_queue_create_with_target(label, attr, std::ptr::null_mut())
}
pub(crate) fn set_target(q: *mut c_void, target: *mut c_void) {
    let Some(q) = queue(q).filter(|q| matches!(q.kind, Kind::Serial | Kind::Concurrent)) else { return };
    let new = Kept::new(queue(target).unwrap_or_else(|| root(0)));
    // What is asked already is done where it was asked.
    let old = q.target.swap(new.0, Ordering::AcqRel);
    std::mem::forget(new);
    if old != 0 {
        drop(Kept(old));
    }
}
impl Drop for DispatchQueue {
    fn drop(&mut self) {
        for (_, (value, end)) in locked(&self.specific).drain() {
            end_specific(value, end);
        }
        let target = *self.target.get_mut();
        if target != 0 {
            drop(Kept(target));
        }
    }
}
pub extern "C" fn dispatch_queue_get_label(q: *const c_void) -> *const c_char {
    // No queue asks for the one that runs.
    let q = if q.is_null() { Some(current().unwrap_or_else(|| root(0))) } else { queue(q) };
    q.map_or(c"".as_ptr(), |q| q.label.as_ptr())
}
pub extern "C" fn dispatch_queue_get_qos_class(q: *const c_void, priority: *mut c_int) -> u32 {
    let (qos, p) = queue(q).map_or((0, 0), |q| q.qos);
    if !priority.is_null() {
        unsafe { *priority = p };
    }
    qos
}

// --- Which queue runs ---

thread_local! {
    /// The queues whose work this thread is in, the innermost last.
    static INSIDE: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}
struct Inside;
impl Inside {
    fn of(q: &DispatchQueue) -> Inside {
        let _ = INSIDE.try_with(|i| i.borrow_mut().push(q as *const DispatchQueue as usize));
        Inside
    }
}
impl Drop for Inside {
    fn drop(&mut self) {
        let _ = INSIDE.try_with(|i| i.borrow_mut().pop());
    }
}
fn current<'a>() -> Option<&'a DispatchQueue> {
    let q = INSIDE.try_with(|i| i.borrow().last().copied()).ok().flatten();
    match q {
        Some(q) => Some(unsafe { &*(q as *const DispatchQueue) }),
        None => crate::runloop::is_main_thread().then(main_queue),
    }
}
impl DispatchQueue {
    fn target(&self) -> Option<&DispatchQueue> {
        let t = self.target.load(Ordering::Acquire);
        (t != 0).then(|| unsafe { &*(t as *const DispatchQueue) })
    }
    /// It and all it hands its work to.
    fn chain(&self) -> impl Iterator<Item = &DispatchQueue> {
        std::iter::successors(Some(self), |q| q.target())
    }
}
/// Whether this thread does work of a queue, or of one that hands it its work.
fn is_inside(q: &DispatchQueue) -> bool {
    let all = INSIDE.try_with(|i| i.borrow().clone()).unwrap_or_default();
    all.iter().any(|&i| unsafe { &*(i as *const DispatchQueue) }.chain().any(|c| std::ptr::eq(c, q))) || q.kind == Kind::Main && crate::runloop::is_main_thread()
}
pub extern "C" fn dispatch_get_current_queue() -> *mut c_void {
    current().unwrap_or_else(|| root(0)) as *const DispatchQueue as *mut c_void
}

fn end_specific(value: usize, end: usize) {
    if end != 0 && value != 0 {
        POOL.submit(Job::Help(Box::new(move || {
            guest_call::call_c(end, &[value as u64]);
        })), QOS_DEFAULT, false);
    }
}
pub extern "C" fn dispatch_queue_set_specific(q: *mut c_void, key: *const c_void, value: *mut c_void, end: *const c_void) {
    let Some(q) = queue(q).filter(|_| !key.is_null()) else { return };
    let mut all = locked(&q.specific);
    let old = if value.is_null() { all.remove(&(key as usize)) } else { all.insert(key as usize, (value as usize, end as usize)) };
    drop(all);
    if let Some((value, end)) = old {
        end_specific(value, end);
    }
}
fn specific(q: &DispatchQueue, key: *const c_void) -> Option<*mut c_void> {
    locked(&q.specific).get(&(key as usize)).map(|v| v.0 as *mut c_void)
}
pub extern "C" fn dispatch_queue_get_specific(q: *mut c_void, key: *const c_void) -> *mut c_void {
    queue(q).and_then(|q| specific(q, key)).unwrap_or(std::ptr::null_mut())
}
/// The value of the queue that runs, or of the nearest it hands its work to that has one.
pub extern "C" fn dispatch_get_specific(key: *const c_void) -> *mut c_void {
    current().and_then(|q| q.chain().find_map(|q| specific(q, key))).unwrap_or(std::ptr::null_mut())
}

/// Ends the program, as is promised, when a thread is where it should not be.
fn assert_inside(q: *mut c_void, wanted: bool) {
    let Some(q) = queue(q) else { return };
    if is_inside(q) != wanted {
        eprintln!("[obuntu-mac-aot] BUG IN CLIENT OF LIBDISPATCH: Assertion failed: Block was {}expected to execute on queue [{}]", if wanted { "" } else { "not " }, q.label.to_string_lossy());
        std::process::abort();
    }
}
pub extern "C" fn dispatch_assert_queue(q: *mut c_void) {
    assert_inside(q, true);
}
pub extern "C" fn dispatch_assert_queue_not(q: *mut c_void) {
    assert_inside(q, false);
}

// --- Doing the work ---

/// What makes and drains autorelease pools, which the Objective-C runtime has.
static POOL_PUSH: AtomicUsize = AtomicUsize::new(0);
static POOL_POP: AtomicUsize = AtomicUsize::new(0);
pub fn set_autorelease_pools(push: extern "C" fn() -> *mut c_void, pop: extern "C" fn(*mut c_void)) {
    POOL_POP.store(pop as *const () as usize, Ordering::Release);
    POOL_PUSH.store(push as *const () as usize, Ordering::Release);
}
fn pooled(f: impl FnOnce()) {
    let (push, pop) = (POOL_PUSH.load(Ordering::Acquire), POOL_POP.load(Ordering::Acquire));
    if push == 0 || pop == 0 {
        return f();
    }
    let push: extern "C" fn() -> *mut c_void = unsafe { std::mem::transmute(push) };
    let pop: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(pop) };
    let token = push();
    f();
    pop(token);
}
/// Calls an app's function, whichever processor it is for, or one of the engine's.
pub(crate) fn call(f: usize, context: usize) {
    if guest_call::try_foreign(f, &[context as u64]).is_none() {
        let f: Function = unsafe { std::mem::transmute(f) };
        f(context as *mut c_void);
    }
}

fn perform(q: &DispatchQueue, item: Item) {
    let _inside = Inside::of(q);
    match item.work {
        Work::Call(f, context) => pooled(|| call(f, context)),
        // The thread that waits has this one's turn, which lasts until it is done.
        Work::Turn(t) => {
            t.set(Phase::Goes);
            t.wait(Phase::Done);
        }
        Work::Job(j) => run(j),
    }
}
fn run(j: Job) {
    match j {
        Job::Help(f) => pooled(f),
        Job::Drain(q) => drain(q.queue()),
        Job::One(q, item) => {
            let (q, barrier) = (q.queue(), item.barrier);
            perform(q, *item);
            leave(q, barrier);
        }
    }
}
/// Does all a serial queue has. After many pieces others that wait for its target get a turn.
fn drain(q: &DispatchQueue) {
    const MANY: usize = 256;
    let mut s = locked(&q.state);
    s.asked = false;
    if s.alone {
        // Its work is being done; whoever does it asks again if there is more.
        return;
    }
    s.alone = true;
    for _ in 0..MANY {
        if s.suspended > 0 {
            break;
        }
        let Some(item) = s.items.pop_front() else { break };
        drop(s);
        perform(q, item);
        s = locked(&q.state);
    }
    s.alone = false;
    ask(q, &mut s);
}
/// Asks a queue's target for what it needs to go on.
fn ask(q: &DispatchQueue, s: &mut State) {
    if q.kind == Kind::Serial {
        if s.suspended == 0 && !s.alone && !s.asked && !s.items.is_empty() {
            s.asked = true;
            hand_on(q, Job::Drain(Kept::new(q)), true);
        }
        return;
    }
    while s.suspended == 0 && !s.alone {
        let Some(barrier) = s.items.front().map(|i| i.barrier) else { return };
        if barrier && s.running > 0 {
            return;
        }
        let Some(item) = s.items.pop_front() else { return };
        if barrier {
            s.alone = true;
        } else {
            s.running += 1;
        }
        hand_on(q, Job::One(Kept::new(q), Box::new(item)), barrier);
    }
}
fn hand_on(q: &DispatchQueue, j: Job, at_once: bool) {
    match q.target() {
        None => POOL.submit(j, q.qos.0, at_once),
        Some(t) => match t.kind {
            Kind::Root => POOL.submit(j, if q.qos.0 != 0 { q.qos.0 } else { t.qos.0 }, at_once),
            Kind::Main => on_main(Box::new(move || run(j))),
            Kind::Serial | Kind::Concurrent => add(t, Item { work: Work::Job(j), barrier: false }),
        },
    }
}
fn on_main(f: Box<dyn FnOnce() + Send>) {
    extern "C" fn go(f: *mut c_void) {
        let f = unsafe { Box::from_raw(f as *mut Box<dyn FnOnce() + Send>) };
        f();
    }
    crate::runloop::cf_runloop_enqueue_main_fn(Box::into_raw(Box::new(f)) as *mut c_void, go);
}
fn add(q: &DispatchQueue, item: Item) {
    let mut s = locked(&q.state);
    s.items.push_back(item);
    ask(q, &mut s);
}
fn later(q: *mut c_void, context: *mut c_void, work: Function, barrier: bool) {
    let q = queue(q).unwrap_or_else(|| root(0));
    let (f, context) = (work as *const () as usize, context as usize);
    match q.kind {
        Kind::Main => crate::runloop::cf_runloop_enqueue_main_fn(context as *mut c_void, work),
        Kind::Root => POOL.submit(Job::Help(Box::new(move || {
            let _inside = Inside::of(q);
            call(f, context);
        })), q.qos.0, false),
        _ => add(q, Item { work: Work::Call(f, context), barrier }),
    }
}
pub extern "C" fn dispatch_async_f(q: *mut c_void, context: *mut c_void, work: Function) {
    later(q, context, work, false);
}
pub extern "C" fn dispatch_barrier_async_f(q: *mut c_void, context: *mut c_void, work: Function) {
    later(q, context, work, true);
}
/// Runs `f` on the main queue, later.
pub fn on_main_queue(f: impl FnOnce() + Send + 'static) {
    on_main(Box::new(f));
}

/// Goes into a queue, and all it hands its work to, if nothing is in the way.
fn enter(q: &DispatchQueue, barrier: bool) -> bool {
    if is_inside(q) && q.kind != Kind::Concurrent {
        return true;
    }
    match q.kind {
        Kind::Root => return true,
        Kind::Main => return false,
        _ => {}
    }
    let alone = barrier || q.kind == Kind::Serial;
    let mut s = locked(&q.state);
    if s.suspended > 0 || s.alone || s.asked || !s.items.is_empty() || alone && s.running > 0 {
        return false;
    }
    if alone {
        s.alone = true;
    } else {
        s.running += 1;
    }
    drop(s);
    if q.target().is_none_or(|t| enter(t, false)) {
        return true;
    }
    leave(q, barrier);
    false
}
/// Leaves a queue alone; what came meanwhile goes on.
fn leave(q: &DispatchQueue, barrier: bool) {
    let mut s = locked(&q.state);
    if barrier || q.kind == Kind::Serial {
        s.alone = false;
    } else {
        s.running -= 1;
    }
    ask(q, &mut s);
}
/// Leaves all that `enter` went into; what the thread was inside of before, it stays in.
fn leave_all(q: &DispatchQueue, barrier: bool) {
    let mut barrier = barrier;
    for q in q.chain() {
        if matches!(q.kind, Kind::Root | Kind::Main) || is_inside(q) && q.kind != Kind::Concurrent {
            return;
        }
        leave(q, barrier);
        barrier = false;
    }
}
/// Does `f` in its turn on a queue, on this thread.
fn now(q: &DispatchQueue, barrier: bool, f: impl FnOnce()) {
    let _kept = Kept::new(q);
    if is_inside(q) && q.kind != Kind::Concurrent || q.kind == Kind::Root {
        let _inside = Inside::of(q);
        return f();
    }
    if enter(q, barrier) {
        {
            let _inside = Inside::of(q);
            f();
        }
        return leave_all(q, barrier);
    }
    if crate::runloop::is_main_thread() && q.chain().any(|q| q.kind == Kind::Main) {
        // Its work is only done here, so what is before this is done first.
        while !enter(q, barrier) {
            if !q.chain().any(drain_here) {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        {
            let _inside = Inside::of(q);
            f();
        }
        return leave_all(q, barrier);
    }
    let turn = Arc::new(Turn(Mutex::new(Phase::Waits), Condvar::new()));
    add(q, Item { work: Work::Turn(turn.clone()), barrier });
    turn.wait(Phase::Goes);
    {
        let _inside = Inside::of(q);
        f();
    }
    turn.set(Phase::Done);
}
/// Does one piece of what a queue that ends at the main thread has; false if it cannot now.
fn drain_here(q: &DispatchQueue) -> bool {
    if matches!(q.kind, Kind::Main | Kind::Root) {
        return false;
    }
    let mut s = locked(&q.state);
    if s.alone || s.suspended > 0 {
        return false;
    }
    let Some(item) = s.items.pop_front() else {
        // It has asked, and there is nothing left to do then.
        return std::mem::take(&mut s.asked);
    };
    s.alone = true;
    drop(s);
    perform(q, item);
    let mut s = locked(&q.state);
    s.alone = false;
    if s.items.is_empty() {
        s.asked = false;
    }
    true
}
fn synchronously(q: *mut c_void, context: *mut c_void, work: Function, barrier: bool) {
    let (f, context) = (work as *const () as usize, context as usize);
    let q = queue(q).unwrap_or_else(|| root(0));
    if q.kind != Kind::Main || crate::runloop::is_main_thread() {
        return now(q, barrier, || call(f, context));
    }
    // The main queue's work is done by the main thread, whoever asks.
    let turn = Arc::new(Turn(Mutex::new(Phase::Waits), Condvar::new()));
    let theirs = turn.clone();
    on_main(Box::new(move || {
        call(f, context);
        theirs.set(Phase::Done);
    }));
    turn.wait(Phase::Done);
}
pub extern "C" fn dispatch_sync_f(q: *mut c_void, context: *mut c_void, work: Function) {
    synchronously(q, context, work, false);
}
pub extern "C" fn dispatch_barrier_sync_f(q: *mut c_void, context: *mut c_void, work: Function) {
    synchronously(q, context, work, true);
}

pub(crate) fn suspend(q: *mut c_void) {
    if let Some(q) = queue(q).filter(|q| matches!(q.kind, Kind::Serial | Kind::Concurrent)) {
        locked(&q.state).suspended += 1;
    }
}
pub(crate) fn activate(q: *mut c_void) {
    if queue(q).is_some_and(|q| std::mem::take(&mut locked(&q.state).inactive)) {
        resume(q);
    }
}
pub(crate) fn resume(q: *mut c_void) {
    if let Some(q) = queue(q) {
        let mut s = locked(&q.state);
        s.suspended = s.suspended.saturating_sub(1);
        ask(q, &mut s);
    }
}

// --- One piece of work, many times ---

pub extern "C" fn dispatch_apply_f(times: usize, q: *mut c_void, context: *mut c_void, work: extern "C" fn(*mut c_void, usize)) {
    let (f, context) = (work as *const () as usize, context as usize);
    apply(times, q, move |i| {
        guest_call::call_c(f, &[context as u64, i as u64]);
    });
}
pub extern "C" fn dispatch_apply(times: usize, q: *mut c_void, block: *mut c_void) {
    if block.is_null() {
        return;
    }
    let (f, block) = (unsafe { *(block as *const usize).add(2) }, block as usize);
    apply(times, q, move |i| {
        guest_call::call_c(f, &[block as u64, i as u64]);
    });
}
/// This thread does its share, and those that come in time help.
fn apply(times: usize, q: *mut c_void, each: impl Fn(usize) + Send + Sync + Copy + 'static) {
    let q = queue(q).unwrap_or_else(|| root(0));
    let cores = cores();
    if times <= 1 || cores == 1 || q.chain().any(|q| matches!(q.kind, Kind::Serial | Kind::Main)) {
        return now(q, false, || (0..times).for_each(each));
    }
    struct Shared {
        next: AtomicUsize,
        done: Mutex<usize>,
        all: Condvar,
    }
    let shared = Arc::new(Shared { next: AtomicUsize::new(0), done: Mutex::new(0), all: Condvar::new() });
    let share = move |s: &Shared| {
        let mut mine = 0;
        loop {
            let i = s.next.fetch_add(1, Ordering::Relaxed);
            if i >= times {
                break;
            }
            each(i);
            mine += 1;
        }
        *locked(&s.done) += mine;
        s.all.notify_all();
    };
    now(q, false, || {
        for _ in 1..cores.min(times) {
            let (theirs, queue) = (shared.clone(), Kept::new(q));
            POOL.submit(Job::Help(Box::new(move || {
                let _inside = Inside::of(queue.queue());
                share(&theirs);
            })), q.qos.0, false);
        }
        share(&shared);
        let mut done = locked(&shared.done);
        while *done < times {
            done = shared.all.wait(done).unwrap_or_else(|e| e.into_inner());
        }
    });
}

// --- The threads ---

fn cores() -> usize {
    static CORES: OnceLock<usize> = OnceLock::new();
    *CORES.get_or_init(|| std::thread::available_parallelism().map_or(4, |n| n.get()))
}
/// More would not be let run by the system either.
const MOST: usize = 512;
/// How long a thread waits for more to do before it ends.
const PATIENCE: Duration = Duration::from_secs(5);

struct Pool {
    state: Mutex<Threads>,
    work: Condvar,
    /// Wakes the one that watches for threads that all wait for something.
    stuck: Condvar,
}
struct Threads {
    /// By class of work, the most urgent first.
    jobs: [VecDeque<Job>; 5],
    waiting: usize,
    idle: usize,
    /// The threads there are, by their number at the system.
    ids: Vec<i32>,
    /// Those asked for that are not among them yet.
    coming: usize,
    taken: u64,
    watched: bool,
}
static POOL: Pool = Pool {
    state: Mutex::new(Threads { jobs: [const { VecDeque::new() }; 5], waiting: 0, idle: 0, ids: Vec::new(), coming: 0, taken: 0, watched: false }),
    work: Condvar::new(),
    stuck: Condvar::new(),
};

fn gettid() -> i32 {
    unsafe extern "C" {
        fn gettid() -> i32;
    }
    unsafe { gettid() }
}
/// Whether a thread of this process has something to compute, and is not waiting.
fn runs(id: i32) -> bool {
    let stat = std::fs::read_to_string(format!("/proc/self/task/{id}/stat")).unwrap_or_default();
    stat.rsplit_once(") ").is_some_and(|(_, rest)| rest.starts_with('R'))
}

impl Pool {
    /// Gives the threads something to do. `at_once` is for what others wait for in turn: it gets a
    /// thread even when there are as many as there are processors.
    fn submit(&'static self, j: Job, qos: u32, at_once: bool) {
        let class = match qos {
            QOS_INTERACTIVE => 0,
            QOS_INITIATED => 1,
            QOS_UTILITY => 3,
            QOS_BACKGROUND => 4,
            _ => 2,
        };
        let mut s = locked(&self.state);
        s.jobs[class].push_back(j);
        s.waiting += 1;
        if s.idle >= s.waiting {
            self.work.notify_one();
        } else if s.coming + s.idle < s.waiting && (at_once && s.ids.len() + s.coming < MOST || s.ids.len() + s.coming < cores()) {
            self.start(&mut s);
        } else if !s.watched {
            s.watched = crate::gs_tls::spawn_named("gcd-manager", move || self.watch()).is_ok();
        } else {
            self.stuck.notify_one();
        }
    }
    fn start(&'static self, s: &mut Threads) {
        match crate::gs_tls::spawn_named("gcd-worker", move || self.serve()) {
            Ok(_) => s.coming += 1,
            Err(e) if s.ids.is_empty() => eprintln!("[dispatch] could not start a worker thread: {e}"),
            Err(_) => {}
        }
    }
    fn serve(&'static self) {
        let me = gettid();
        let mut s = locked(&self.state);
        s.coming -= 1;
        s.ids.push(me);
        loop {
            if let Some(j) = s.jobs.iter_mut().find_map(|q| q.pop_front()) {
                s.waiting -= 1;
                s.taken += 1;
                drop(s);
                run(j);
                s = locked(&self.state);
                continue;
            }
            s.idle += 1;
            let (back, late) = self.work.wait_timeout(s, PATIENCE).unwrap_or_else(|e| e.into_inner());
            s = back;
            s.idle -= 1;
            if late.timed_out() && s.waiting == 0 {
                s.ids.retain(|&i| i != me);
                return;
            }
        }
    }
    /// Adds threads when there is something to do and those there are wait for other things.
    fn watch(&'static self) {
        const LOOK: Duration = Duration::from_millis(5);
        let mut s = locked(&self.state);
        loop {
            if s.waiting == 0 {
                s = self.stuck.wait(s).unwrap_or_else(|e| e.into_inner());
                continue;
            }
            let before = s.taken;
            s = self.stuck.wait_timeout_while(s, LOOK, |s| s.waiting > 0 && s.taken == before).unwrap_or_else(|e| e.into_inner()).0;
            if s.waiting == 0 || s.taken != before {
                continue;
            }
            let ids = s.ids.clone();
            drop(s);
            let busy = ids.iter().filter(|&&i| runs(i)).count();
            s = locked(&self.state);
            let room = cores().saturating_sub(busy + s.coming).min(s.waiting.saturating_sub(s.coming)).min(MOST.saturating_sub(s.ids.len() + s.coming));
            for _ in 0..room {
                self.start(&mut s);
            }
        }
    }
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    type P = *const ();
    for (name, f) in [
        ("_dispatch_get_main_queue", dispatch_get_main_queue as P),
        ("_dispatch_get_global_queue", dispatch_get_global_queue as P),
        ("_dispatch_get_current_queue", dispatch_get_current_queue as P),
        ("_dispatch_queue_create", dispatch_queue_create as P),
        ("_dispatch_queue_create_with_target", dispatch_queue_create_with_target as P),
        ("_dispatch_queue_create_with_target$V2", dispatch_queue_create_with_target as P),
        ("_dispatch_queue_attr_make_with_qos_class", dispatch_queue_attr_make_with_qos_class as P),
        ("_dispatch_queue_attr_make_initially_inactive", dispatch_queue_attr_make_initially_inactive as P),
        ("_dispatch_queue_attr_make_with_autorelease_frequency", dispatch_queue_attr_make_with_autorelease_frequency as P),
        ("_dispatch_queue_get_label", dispatch_queue_get_label as P),
        ("_dispatch_queue_get_qos_class", dispatch_queue_get_qos_class as P),
        ("_dispatch_queue_set_specific", dispatch_queue_set_specific as P),
        ("_dispatch_queue_get_specific", dispatch_queue_get_specific as P),
        ("_dispatch_get_specific", dispatch_get_specific as P),
        ("_dispatch_assert_queue", dispatch_assert_queue as P),
        ("_dispatch_assert_queue$V2", dispatch_assert_queue as P),
        ("_dispatch_assert_queue_barrier", dispatch_assert_queue as P),
        ("_dispatch_assert_queue_not", dispatch_assert_queue_not as P),
        ("_dispatch_assert_queue_not$V2", dispatch_assert_queue_not as P),
        ("_dispatch_async_f", dispatch_async_f as P),
        ("_dispatch_sync_f", dispatch_sync_f as P),
        ("_dispatch_async_and_wait_f", dispatch_sync_f as P),
        ("_dispatch_barrier_async_f", dispatch_barrier_async_f as P),
        ("_dispatch_barrier_sync_f", dispatch_barrier_sync_f as P),
        ("_dispatch_barrier_async_and_wait_f", dispatch_barrier_sync_f as P),
        ("_dispatch_apply_f", dispatch_apply_f as P),
        ("_dispatch_apply", dispatch_apply as P),
    ] {
        syms.insert(name, f as usize);
    }
}

#[cfg(test)]
mod tests;
