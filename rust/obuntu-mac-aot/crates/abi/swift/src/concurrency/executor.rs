//! Executors: where tasks run. The main one is the main thread's run loop, the generic one a
//! pool of threads, and every actor is one of its own that runs one thing at a time.

use super::abi::{run_chain, then};
use super::task;
use crate::rt::*;
use crate::swiftcc::{SwiftCall, SwiftFrame};
use std::cell::{Cell, RefCell};
use std::collections::{BinaryHeap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

/// `UnownedSerialExecutor`: an actor and how to reach it. No actor is the generic executor.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Executor {
    pub identity: u64,
    /// 0 for actors with the standard executor, else the executor's witness table.
    pub implementation: u64,
}

/// What stands for the main executor's witness table: apps only pass it along.
static MAIN_WITNESSES: [u64; 2] = [0; 2];

impl Executor {
    pub const GENERIC: Executor = Executor { identity: 0, implementation: 0 };
    pub fn main() -> Executor {
        Executor {
            identity: (&raw const obuntu_abi_darwin::mach_sys::DISPATCH_MAIN_Q) as u64,
            implementation: MAIN_WITNESSES.as_ptr() as u64,
        }
    }
    fn is_generic(self) -> bool {
        self.identity == 0
    }
    fn is_actor(self) -> bool {
        self.identity != 0 && self.implementation == 0
    }
}

/// Something to run on an executor: a job of the Swift ABI, or the runtime's own business.
pub enum Work {
    Job(u64),
    Call(Box<dyn FnOnce() + Send>),
}

impl Work {
    fn priority(&self) -> u8 {
        match self {
            Work::Job(job) => (rd32(job + task::FLAGS) >> 8) as u8,
            Work::Call(_) => 0x19,
        }
    }
}

// ---------------------------------------------------------------- what a thread is running

thread_local! {
    static CURRENT_TASK: Cell<u64> = const { Cell::new(0) };
    static CURRENT_EXECUTOR: Cell<Option<Executor>> = const { Cell::new(None) };
    /// The actor this thread runs for, kept alive until it is given up.
    static HELD_ACTOR: RefCell<Option<Arc<Actor>>> = const { RefCell::new(None) };
    static IN_POOL: Cell<bool> = const { Cell::new(false) };
}

pub fn current_task() -> u64 {
    CURRENT_TASK.with(|c| c.get())
}
pub extern "C" fn current_task_c() -> u64 {
    current_task()
}
/// Parks the running task: from here on this thread has none.
pub fn clear_current_task() -> u64 {
    CURRENT_TASK.with(|c| c.replace(0))
}
/// Takes back a task that turned out not to have to wait.
pub fn set_current_task(task: u64) {
    CURRENT_TASK.with(|c| c.set(task));
}
pub fn current_executor() -> Executor {
    match CURRENT_EXECUTOR.with(|c| c.get()) {
        Some(e) => e,
        None if obuntu_abi_darwin::runloop::is_main_thread() => Executor::main(),
        None => Executor::GENERIC,
    }
}

/// Runs `work` as a turn of `executor` on this thread; for an actor the caller has entered it
/// and gives `held`. Returns the actor this thread runs for at the end, which may be another.
fn run(work: Work, executor: Executor, held: Option<Arc<Actor>>) -> Option<Arc<Actor>> {
    let task = match work {
        Work::Job(job) if rd32(job + task::FLAGS) & 0xff == 0 => job,
        _ => 0,
    };
    let outer_task = CURRENT_TASK.with(|c| c.replace(task));
    let outer_executor = CURRENT_EXECUTOR.with(|c| c.replace(Some(executor)));
    let outer_actor = HELD_ACTOR.with(|a| a.replace(held));
    match work {
        Work::Job(job) if task != 0 => {
            run_chain(SwiftCall { func: rd64(job + task::RESUME_FN), async_ctx: rd64(job + task::RESUME_CONTEXT), ..Default::default() })
        }
        // Any other job is given itself.
        Work::Job(job) => {
            let mut call = SwiftCall { func: rd64(job + task::RESUME_FN), ..Default::default() };
            call.ints[0] = job;
            run_chain(call);
        }
        Work::Call(f) => f(),
    }
    CURRENT_TASK.with(|c| c.set(outer_task));
    CURRENT_EXECUTOR.with(|c| c.set(outer_executor));
    HELD_ACTOR.with(|a| a.replace(outer_actor))
}

/// Queues `work` on `executor`.
pub fn enqueue(work: Work, executor: Executor) {
    if executor.is_generic() {
        pool_push(work);
    } else if executor == Executor::main() {
        main_push(work);
    } else if executor.is_actor() {
        actor(executor.identity).push(work);
    } else {
        fatal(&format!("an app's own executor ({:#x}) is not supported yet", executor.identity));
    }
}

// ---------------------------------------------------------------- main thread

fn main_push(work: Work) {
    extern "C" fn turn(p: *mut std::ffi::c_void) {
        let work = unsafe { Box::from_raw(p as *mut Work) };
        run(*work, Executor::main(), None);
    }
    let p = Box::into_raw(Box::new(work)) as *mut std::ffi::c_void;
    obuntu_abi_darwin::runloop::cf_runloop_enqueue_main_fn(p, turn);
}

// ---------------------------------------------------------------- pool

struct Queued {
    work: Work,
    priority: u8,
    order: u64,
}
impl PartialEq for Queued {
    fn eq(&self, o: &Queued) -> bool {
        self.cmp(o).is_eq()
    }
}
impl Eq for Queued {}
impl PartialOrd for Queued {
    fn partial_cmp(&self, o: &Queued) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Queued {
    fn cmp(&self, o: &Queued) -> std::cmp::Ordering {
        self.priority.cmp(&o.priority).then(o.order.cmp(&self.order))
    }
}

#[derive(Default)]
struct PoolState {
    queue: BinaryHeap<Queued>,
    order: u64,
    idle: usize,
    threads: usize,
}
static POOL: Mutex<Option<PoolState>> = Mutex::new(None);
static POOL_WAKE: Condvar = Condvar::new();

fn pool_limit() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| std::thread::available_parallelism().map_or(4, |n| n.get()).max(4))
}

fn pool_push(work: Work) {
    let mut guard = POOL.lock().unwrap();
    let p = guard.get_or_insert_with(PoolState::default);
    p.order += 1;
    p.queue.push(Queued { priority: work.priority(), order: p.order, work });
    if p.idle >= p.queue.len() {
        POOL_WAKE.notify_one();
    } else if p.threads < pool_limit() {
        p.threads += 1;
        drop(guard);
        if let Err(e) = obuntu_abi_darwin::gs_tls::spawn_named("swift-task", pool_thread) {
            fatal(&format!("could not start a task thread: {e}"));
        }
    }
}

fn pool_thread() {
    IN_POOL.with(|p| p.set(true));
    let mut guard = POOL.lock().unwrap();
    loop {
        let p = guard.get_or_insert_with(PoolState::default);
        match p.queue.pop() {
            Some(q) => {
                drop(guard);
                if let Some(actor) = run(q.work, Executor::GENERIC, None) {
                    actor.drain();
                }
                guard = POOL.lock().unwrap();
            }
            None => {
                p.idle += 1;
                guard = POOL_WAKE.wait(guard).unwrap();
                guard.as_mut().unwrap().idle -= 1;
            }
        }
    }
}

// ---------------------------------------------------------------- actors

/// The state of an actor with the standard executor. Its object may be destroyed by the last
/// thing that runs on it, so whoever runs for it holds this.
pub struct Actor {
    identity: u64,
    state: Mutex<ActorState>,
}
#[derive(Default)]
struct ActorState {
    /// Some thread runs for the actor, or is about to.
    busy: bool,
    waiting: VecDeque<Work>,
}

/// The actor's storage follows its object header.
const STORAGE: u64 = 16;

fn actor(identity: u64) -> Arc<Actor> {
    let p = rd64(identity + STORAGE) as *const Actor;
    if p.is_null() {
        fatal(&format!("actor {identity:#x} was used before it was set up"));
    }
    unsafe {
        Arc::increment_strong_count(p);
        Arc::from_raw(p)
    }
}

impl Actor {
    fn executor(&self) -> Executor {
        Executor { identity: self.identity, implementation: 0 }
    }
    fn push(self: Arc<Self>, work: Work) {
        let mut s = self.state.lock().unwrap();
        s.waiting.push_back(work);
        if !std::mem::replace(&mut s.busy, true) {
            drop(s);
            self.schedule();
        }
    }
    /// Has a pool thread run for this actor, which is already marked busy.
    fn schedule(self: Arc<Self>) {
        pool_push(Work::Call(Box::new(move || self.drain())));
    }
    /// Runs what waits for the actor until nothing does or this thread leaves it.
    fn drain(self: Arc<Self>) {
        let mut actor = self;
        loop {
            let Some(work) = actor.next() else { return };
            let executor = actor.executor();
            match run(work, executor, Some(actor)) {
                Some(now) => actor = now,
                None => return,
            }
        }
    }
    fn next(&self) -> Option<Work> {
        let mut s = self.state.lock().unwrap();
        let work = s.waiting.pop_front();
        s.busy = work.is_some();
        work
    }
    /// Makes this thread run for the actor if nothing does.
    fn try_enter(&self) -> bool {
        let mut s = self.state.lock().unwrap();
        !std::mem::replace(&mut s.busy, true)
    }
    fn leave(self: Arc<Self>) {
        let mut s = self.state.lock().unwrap();
        s.busy = !s.waiting.is_empty();
        if s.busy {
            drop(s);
            self.schedule();
        }
    }
}

/// `swift_defaultActor_initialize`.
pub extern "C" fn default_actor_initialize(object: u64) {
    let a = Arc::new(Actor { identity: object, state: Mutex::default() });
    wr64(object + STORAGE, Arc::into_raw(a) as u64);
}
/// `swift_defaultActor_destroy`: the object goes; a thread still running for it keeps the state.
pub extern "C" fn default_actor_destroy(object: u64) {
    let p = rd64(object + STORAGE) as *const Actor;
    if !p.is_null() {
        wr64(object + STORAGE, 0);
        drop(unsafe { Arc::from_raw(p) });
    }
}
/// `swift_defaultActor_deallocate`: destroys the actor's state and frees the object.
pub extern "C" fn default_actor_deallocate(object: u64) {
    default_actor_destroy(object);
    crate::heap::swift_deallocObject(object as *mut _, 0, 0);
}
pub extern "C" fn default_actor_enqueue(job: u64, object: u64) {
    enqueue(Work::Job(job), Executor { identity: object, implementation: 0 });
}

// ---------------------------------------------------------------- switching

/// Moves the running task to `target` and goes on there with `resume(ctx)`.
pub fn switch(ctx: u64, resume: u64, target: Executor) {
    let current = current_executor();
    let go_on = SwiftCall { func: resume, async_ctx: ctx, ..Default::default() };
    if current == target {
        return then(go_on);
    }
    // A pool thread can take the task there itself when nobody is there.
    if IN_POOL.with(|p| p.get()) {
        let entered = target.is_actor().then(|| actor(target.identity)).filter(|a| a.try_enter());
        if target.is_generic() || entered.is_some() {
            if let Some(left) = HELD_ACTOR.with(|h| h.replace(entered)) {
                left.leave();
            }
            CURRENT_EXECUTOR.with(|c| c.set(Some(target)));
            return then(go_on);
        }
    }
    let task = clear_current_task();
    if task == 0 {
        fatal("an async function ran outside a task");
    }
    wr64(task + task::RESUME_FN, resume);
    wr64(task + task::RESUME_CONTEXT, ctx);
    enqueue(Work::Job(task), target);
}
// swift_task_switch(context, resume, executor)
extern "C" fn body_switch(f: &mut SwiftFrame) {
    switch(f.async_ctx, f.arg(0), Executor { identity: f.arg(1), implementation: f.arg(2) });
}
crate::swift_entry!(obuntu_aot_task_switch, body_switch);

/// `swift_job_run`: runs a job on this thread, which belongs to `executor`.
pub extern "C" fn job_run(job: u64, identity: u64, implementation: u64) {
    run_here(job, Executor { identity, implementation });
}
/// Runs a job within whatever this thread is doing; an actor it ends up in is let go.
fn run_here(job: u64, executor: Executor) {
    if let Some(actor) = run(Work::Job(job), executor, None) {
        actor.leave();
    }
}
/// `swift_task_immediate`: starts a task right here if this thread belongs to its executor.
pub extern "C" fn task_immediate(job: u64, identity: u64, implementation: u64) {
    let target = Executor { identity, implementation };
    if target.is_generic() || is_current(target) {
        run_here(job, current_executor());
    } else {
        enqueue(Work::Job(job), target);
    }
}

// ---------------------------------------------------------------- questions about executors

fn is_current(e: Executor) -> bool {
    e == current_executor() || (e == Executor::main() && obuntu_abi_darwin::runloop::is_main_thread())
}
pub extern "C" fn is_current_executor(identity: u64, implementation: u64) -> bool {
    is_current(Executor { identity, implementation })
}
pub extern "C" fn is_current_executor_with_flags(identity: u64, implementation: u64, _flags: u64) -> bool {
    is_current(Executor { identity, implementation })
}
#[repr(C)]
pub struct ExecutorWords(u64, u64);
pub extern "C" fn get_main_executor() -> ExecutorWords {
    let e = Executor::main();
    ExecutorWords(e.identity, e.implementation)
}
pub extern "C" fn get_current_executor() -> ExecutorWords {
    let e = current_executor();
    ExecutorWords(e.identity, e.implementation)
}
/// `swift_task_reportUnexpectedExecutor`: code marked for one actor was reached from elsewhere.
pub extern "C" fn report_unexpected_executor(file: *const u8, length: usize, _ascii: bool, line: usize, identity: u64, implementation: u64) {
    let file = if file.is_null() { "".into() } else { String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(file, length) }) };
    let where_ = if (Executor { identity, implementation }) == Executor::main() { "the main thread".to_owned() } else { format!("actor {identity:#x}") };
    eprintln!("[swift] warning: data race detected: {file}:{line} was not called on {where_}");
}

/// `swift_task_asyncMainDrainQueue`: an async `main` leaves the main thread to its tasks.
pub extern "C" fn async_main_drain_queue() -> ! {
    loop {
        obuntu_abi_darwin::runloop::cf_runloop_run();
    }
}
pub extern "C" fn enqueue_main(job: u64) {
    enqueue(Work::Job(job), Executor::main());
}
pub extern "C" fn enqueue_global(job: u64) {
    enqueue(Work::Job(job), Executor::GENERIC);
}

/// `swift_task_deinitOnExecutor(object, work, executor, flags)`: an isolated `deinit`.
pub extern "C" fn deinit_on_executor(object: u64, work: u64, identity: u64, implementation: u64) {
    let target = Executor { identity, implementation };
    let deinit = move || {
        call(work, 0, 0, &[object]);
    };
    if target.is_generic() || is_current(target) {
        deinit();
    } else {
        enqueue(Work::Call(Box::new(deinit)), target);
    }
}
