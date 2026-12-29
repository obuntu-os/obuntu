//! Tasks: creating them, running them, waiting for their results and cancelling them.

use super::abi::*;
use super::executor::{self, current_executor, current_task, enqueue, Executor, Work};
use super::group::Group;
use super::locals::{self, Local};
use crate::combine::core::{Closure, Val};
use crate::heap::{self, SwiftHeapObject};
use crate::rt::*;
use crate::swiftcc::{SwiftCall, SwiftFrame};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

// The `Job` part of a task is Swift's: apps may look at it.
/// `JobFlags`: the kind (0 for tasks), then the priority.
pub const FLAGS: u64 = 0x20;
const ID: u64 = 0x24;
/// What to run next, and in which context.
pub const RESUME_FN: u64 = 0x38;
pub const RESUME_CONTEXT: u64 = 0x40;
/// The runtime's own state.
const STATE: u64 = 0x50;
const OBJECT_SIZE: usize = 0x60;

const DEFAULT_PRIORITY: u8 = 0x15;
const USER_INTERACTIVE: u8 = 0x21;
const USER_INITIATED: u8 = 0x19;

/// Something tied to a task that hears of its cancellation.
enum Record {
    /// A `withTaskCancellationHandler` closure, not owned: it outlives the record.
    Handler { f: u64, ctx: u64 },
    Host(Arc<dyn Fn() + Send + Sync>),
    Child(u64),
    Group(Arc<Group>),
}

#[derive(Default)]
struct Records {
    next: u64,
    list: Vec<(u64, Record)>,
    /// The record whose handler runs now, and the thread it runs on.
    running: Option<(u64, std::thread::ThreadId)>,
}

/// How a task ended.
#[derive(Clone, Copy)]
enum Ending {
    Success,
    /// The error, which the task keeps a reference to.
    Error(u64),
}

#[derive(Default)]
struct Future {
    ending: Option<Ending>,
    waiting: Vec<Parked>,
}

pub struct State {
    priority: AtomicU8,
    cancelled: AtomicBool,
    /// Type and address of the result (0: it has none).
    result_type: u64,
    result: u64,
    future: Mutex<Future>,
    records: Mutex<Records>,
    handler_done: Condvar,
    pub locals: Mutex<Option<Arc<Local>>>,
    pub group: Option<Arc<Group>>,
    parent: Option<(u64, u64)>,
    /// The task's function, the closure it belongs to, and the context it started in.
    entry: u64,
    closure: u64,
    owns_closure: bool,
    context: u64,
    is_async_let: bool,
}

unsafe impl Send for State {}
unsafe impl Sync for State {}

/// The state of the task object `task`. Its owner keeps the object alive.
pub fn state(task: u64) -> &'static State {
    unsafe { &*(rd64(task + STATE) as *const State) }
}

fn task_metadata() -> u64 {
    static M: OnceLock<u64> = OnceLock::new();
    *M.get_or_init(|| {
        let desc = crate::metadata::alloc_nominal_descriptor(0x50, "_AsyncTask") as *const std::ffi::c_void;
        let md = crate::metadata::swift_allocateGenericClassMetadata(desc, std::ptr::null(), std::ptr::null()) as u64;
        wr32(md + 0x30, OBJECT_SIZE as u32);
        heap::register_heap_destroyer(md as *const std::ffi::c_void, |object: *mut SwiftHeapObject| {
            let mut s = unsafe { Box::from_raw(rd64(object as u64 + STATE) as *mut State) };
            match s.future.get_mut().unwrap().ending {
                Some(Ending::Success) if s.result != 0 => destroy(s.result_type, s.result),
                Some(Ending::Error(e)) => release(e),
                _ => {}
            }
            if s.result != 0 {
                dealloc(s.result);
            }
        });
        md
    })
}

// ---------------------------------------------------------------- creating

mod create {
    pub const IS_CHILD: u64 = 1 << 8;
    pub const COPY_LOCALS: u64 = 1 << 10;
    pub const INHERIT_CONTEXT: u64 = 1 << 11;
    pub const ENQUEUE: u64 = 1 << 12;
    pub const ADD_PENDING: u64 = 1 << 13;
    pub const DISCARDING: u64 = 1 << 14;
    pub const FUNCTION_CONSUMED: u64 = 1 << 15;
}

/// What the option records of a creation ask for.
#[derive(Default)]
struct Options {
    executor: Executor,
    group: u64,
}

fn read_options(mut record: u64) -> Options {
    let mut o = Options::default();
    while record >= 0x1000 {
        match rd8(record) {
            0 => o.executor = Executor { identity: rd64(record + 16), implementation: rd64(record + 24) },
            1 => o.group = rd64(record + 16),
            // A name for debuggers.
            7 => {}
            5 | 6 if rd64(record + 16) == 0 => {}
            5 | 6 => fatal("an app's own task executor is not supported yet"),
            k => fatal(&format!("unknown task option {k}")),
        }
        record = rd64(record + 8);
    }
    o
}

/// A task's code: a function with the size of the context it wants, and its closure object.
#[derive(Clone, Copy)]
struct Entry {
    function: u64,
    context_size: usize,
    closure: u64,
}

fn new_task(flags: u64, options: Options, result_type: u64, entry: Entry, is_async_let: bool) -> u64 {
    let current = current_task();
    let is_child = flags & create::IS_CHILD != 0 || options.group != 0 || is_async_let;
    let parent = if is_child { current } else { 0 };
    if is_child && parent == 0 {
        fatal("a child task was created outside a task");
    }
    let requested = flags as u8;
    let inherits = is_child || flags & create::INHERIT_CONTEXT != 0;
    let priority = match requested {
        0 if inherits && current != 0 => state(current).priority.load(Ordering::Relaxed),
        0 if inherits && obuntu_abi_darwin::runloop::is_main_thread() => USER_INITIATED,
        0 => DEFAULT_PRIORITY,
        p => p,
    };
    let priority = if priority == USER_INTERACTIVE { USER_INITIATED } else { priority };
    let group = (options.group != 0).then(|| super::group::at(options.group));
    if let (Some(g), true) = (&group, flags & create::ADD_PENDING != 0) {
        g.add_pending(true);
    }
    let result_type = if flags & create::DISCARDING != 0 { 0 } else { result_type };
    let result = if result_type != 0 { alloc(size_of(result_type).max(1), align_mask_of(result_type)) } else { 0 };
    let context = task_alloc(entry.context_size.max(32));
    let locals = if parent != 0 || flags & create::COPY_LOCALS != 0 { locals::current() } else { None };

    static IDS: AtomicU64 = AtomicU64::new(1);
    let id = IDS.fetch_add(1, Ordering::Relaxed);
    let task = alloc_object(task_metadata(), OBJECT_SIZE);
    let s = Box::new(State {
        priority: AtomicU8::new(priority),
        cancelled: AtomicBool::new(false),
        result_type,
        result,
        future: Mutex::default(),
        records: Mutex::default(),
        handler_done: Condvar::new(),
        locals: Mutex::new(locals),
        group: group.clone(),
        parent: None,
        entry: entry.function,
        closure: entry.closure,
        owns_closure: flags & create::FUNCTION_CONSUMED == 0 && !is_async_let,
        context,
        is_async_let,
    });
    let s = Box::leak(s);
    wr64(task + STATE, s as *const State as u64);
    wr32(task + FLAGS, (priority as u32) << 8 | (is_child as u32) << 24 | ((result_type != 0) as u32) << 25 | (group.is_some() as u32) << 26 | (is_async_let as u32) << 28);
    wr32(task + ID, id as u32);
    wr64(context + PARENT, 0);
    wr64(context + RESUME, crate::swift_entry_addr!(obuntu_aot_task_finished) as u64);
    wr64(task + RESUME_FN, crate::swift_entry_addr!(obuntu_aot_task_start) as u64);
    wr64(task + RESUME_CONTEXT, context);
    if let Some(g) = &group {
        g.started(task);
    }
    if parent != 0 {
        let record = state(parent).add_record(Record::Child(task));
        s.parent = Some((parent, record));
        if state(parent).cancelled.load(Ordering::Acquire) || group.is_some_and(|g| g.is_cancelled()) {
            cancel(task);
        }
    }
    if flags & create::ENQUEUE != 0 {
        retain(task);
        enqueue(Work::Job(task), options.executor);
    }
    task
}

#[repr(C)]
pub struct TaskAndContext {
    task: u64,
    context: u64,
}

/// `swift_task_create(flags, options, result type, function pointer, closure)`.
pub extern "C" fn task_create(flags: u64, options: u64, result_type: u64, function: u64, closure: u64) -> TaskAndContext {
    let (function, context_size) = unpack(function);
    task_create_common(flags, options, result_type, function, closure, context_size)
}
/// `swift_task_create_common`: the same with the function's code and context size apart.
pub extern "C" fn task_create_common(flags: u64, options: u64, result_type: u64, function: u64, closure: u64, context_size: usize) -> TaskAndContext {
    let task = new_task(flags, read_options(options), result_type, Entry { function, context_size, closure }, false);
    TaskAndContext { task, context: state(task).context }
}
/// The child task of an `async let` (+1), started on the generic executor.
pub fn create_async_let(options: u64, result_type: u64, function: u64, closure: u64) -> u64 {
    let (function, context_size) = unpack(function);
    new_task(create::ENQUEUE, read_options(options), result_type, Entry { function, context_size, closure }, true)
}
/// Takes a finished `async let` off its parent, which runs this.
pub fn detach_from_parent(child: u64) {
    if let Some((parent, record)) = state(child).parent {
        state(parent).remove_record(record);
    }
}
/// Starts `closure` (an async Swift closure without arguments or result) as a task of its own
/// that inherits from the current one, on `executor`.
pub fn spawn(closure: Closure, executor: Executor) {
    let (function, context_size) = unpack(closure.f());
    let entry = Entry { function, context_size, closure: retain(closure.ctx()) };
    let flags = create::INHERIT_CONTEXT | create::COPY_LOCALS | create::ENQUEUE;
    release(new_task(flags, Options { executor, group: 0 }, 0, entry, false));
}

/// Starts an async Swift closure without arguments or result on the main thread, as a task of its
/// own, which the caller gets (+1) to call it off with. Where Swift's own library runs the tasks
/// it has to be one of that library's.
pub fn start_on_main(function: u64, closure: u64, priority: u8) -> u64 {
    let flags = priority as u64 | create::ENQUEUE;
    let theirs = crate::stdlib::external_stdlib();
    if theirs.has_concurrency && theirs.task_main_executor != 0 {
        /// The option that says where a task begins.
        #[repr(C)]
        struct OnExecutor {
            kind: u64,
            next: u64,
            executor: [u64; 2],
        }
        #[repr(C)]
        struct Two(u64, u64);
        // SAFETY: the library's functions, with the arguments they are declared with; the Swift
        // convention passes these as C does.
        unsafe {
            let main: extern "C" fn() -> Two = std::mem::transmute(theirs.task_main_executor as usize);
            let new: extern "C" fn(u64, u64, u64, u64, u64) -> Two = std::mem::transmute(theirs.task_create as usize);
            let main = main();
            let option = OnExecutor { kind: 0, next: 0, executor: [main.0, main.1] };
            return new(flags, &raw const option as u64, theirs.void_meta + 8, function, retain(closure)).0;
        }
    }
    let (function, context_size) = unpack(function);
    let entry = Entry { function, context_size, closure: retain(closure) };
    new_task(flags, Options { executor: Executor::main(), group: 0 }, 0, entry, false)
}
/// Calls such a task off and lets go of it.
pub fn call_off(task: u64) {
    let theirs = crate::stdlib::external_stdlib();
    if theirs.has_concurrency && theirs.task_cancel != 0 {
        // SAFETY: as above.
        unsafe { std::mem::transmute::<usize, extern "C" fn(u64)>(theirs.task_cancel as usize)(task) };
    } else {
        cancel(task);
    }
    release(task);
}

extern "C" fn body_start(_: &mut SwiftFrame) {
    let s = state(current_task());
    let mut call = SwiftCall { func: s.entry, self_: s.closure, async_ctx: s.context, ..Default::default() };
    call.ints[0] = s.result;
    then(call);
}
crate::swift_entry!(obuntu_aot_task_start, body_start);

/// The task's function has finished: `self` is the error it threw.
extern "C" fn body_finished(f: &mut SwiftFrame) {
    let error = f.self_;
    let task = executor::clear_current_task();
    let s = state(task);
    task_dealloc(s.context);
    if s.owns_closure {
        release(s.closure);
    }
    if let Some((parent, record)) = s.parent {
        // An `async let` is taken off by its parent, which waits for it.
        if !s.is_async_let {
            state(parent).remove_record(record);
        }
    }
    let waiting = {
        let mut future = s.future.lock().unwrap();
        future.ending = Some(if error != 0 { Ending::Error(error) } else { Ending::Success });
        std::mem::take(&mut future.waiting)
    };
    if let Some(group) = &s.group {
        group.offer(task);
    }
    for w in waiting {
        w.wake();
    }
    release(task);
}
crate::swift_entry!(obuntu_aot_task_finished, body_finished);

// ---------------------------------------------------------------- waiting

/// A task that waits, and what it does when it is woken.
pub struct Parked {
    task: u64,
    executor: Executor,
    after: Box<dyn FnOnce()>,
}
unsafe impl Send for Parked {}

impl Parked {
    /// Has the task go on where it was running.
    pub fn wake(self) {
        let Parked { task, executor, after } = self;
        wr64(task + RESUME_FN, crate::swift_entry_addr!(obuntu_aot_task_woken) as u64);
        wr64(task + RESUME_CONTEXT, Box::into_raw(Box::new(after)) as u64);
        enqueue(Work::Job(task), executor);
    }
}
extern "C" fn body_woken(f: &mut SwiftFrame) {
    let after = unsafe { Box::from_raw(f.async_ctx as *mut Box<dyn FnOnce()>) };
    after();
}
crate::swift_entry!(obuntu_aot_task_woken, body_woken);

/// Parks the running task. The caller has to return without touching anything the task owns
/// once it has given the result away: the task may already be running elsewhere.
pub fn park(after: impl FnOnce() + 'static) -> Parked {
    let executor = current_executor();
    let task = executor::clear_current_task();
    if task == 0 {
        fatal("an async function ran outside a task");
    }
    Parked { task, executor, after: Box::new(after) }
}

/// Waits for `task` and calls `after` with where its result is, or its error (borrowed).
pub fn wait_for(task: u64, after: impl FnOnce(Result<u64, u64>) + 'static) {
    let s = state(task);
    let outcome = move |ending| match ending {
        Ending::Success => Ok(state(task).result),
        Ending::Error(e) => Err(e),
    };
    let mut future = s.future.lock().unwrap();
    if let Some(ending) = future.ending {
        drop(future);
        return after(outcome(ending));
    }
    future.waiting.push(park(move || {
        let ending = state(task).future.lock().unwrap().ending.expect("a finished task");
        after(outcome(ending));
    }));
}

/// Copies the result of `task` to `result` when it has one, then goes on with `resume`.
fn future_wait(f: &mut SwiftFrame) {
    let (result, task, resume, ctx) = (f.arg(0), f.arg(1), f.arg(2), f.async_ctx);
    wait_for(task, move |r| resume_with(resume, ctx, copy_result(task, r, result)));
}
/// Copies a result out; returns the error (+1) if there was one instead.
pub fn copy_result(task: u64, r: Result<u64, u64>, to: u64) -> u64 {
    match r {
        Ok(from) => {
            if from != 0 {
                init_copy(state(task).result_type, to, from);
            }
            0
        }
        Err(e) => retain(e),
    }
}
// swift_task_future_wait[_throwing](result, task, resume, context); async context = the caller's
extern "C" fn body_future_wait(f: &mut SwiftFrame) {
    future_wait(f);
}
crate::swift_entry!(obuntu_aot_task_future_wait, body_future_wait);

/// What a finished task ended with.
pub fn outcome(task: u64) -> Result<u64, u64> {
    let s = state(task);
    match s.future.lock().unwrap().ending {
        Some(Ending::Success) => Ok(s.result),
        Some(Ending::Error(e)) => Err(e),
        None => fatal("a task was read before it finished"),
    }
}

#[cfg(test)]
pub fn has_ended(task: u64) -> bool {
    state(task).future.lock().unwrap().ending.is_some()
}

// ---------------------------------------------------------------- cancelling

impl State {
    fn add_record(&self, r: Record) -> u64 {
        let mut records = self.records.lock().unwrap();
        records.next += 1;
        let id = records.next;
        records.list.push((id, r));
        id
    }
    /// Takes a record off. A handler that is running has finished when this returns.
    fn remove_record(&self, id: u64) {
        let me = std::thread::current().id();
        let mut records = self.records.lock().unwrap();
        records.list.retain(|r| r.0 != id);
        while records.running.is_some_and(|(r, thread)| r == id && thread != me) {
            records = self.handler_done.wait(records).unwrap();
        }
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
    pub fn add_group(&self, g: Arc<Group>) -> u64 {
        self.add_record(Record::Group(g))
    }
    pub fn remove_group(&self, record: u64) {
        self.remove_record(record);
    }
}

pub extern "C" fn cancel(task: u64) {
    let s = state(task);
    if s.cancelled.swap(true, Ordering::AcqRel) {
        return;
    }
    let me = std::thread::current().id();
    let mut records = s.records.lock().unwrap();
    // Newest first; the list can change while a handler runs.
    let mut below = u64::MAX;
    while let Some((id, record)) = records.list.iter().rev().find(|r| r.0 < below).map(|(id, r)| (*id, r)) {
        below = id;
        let once = matches!(record, Record::Handler { .. } | Record::Host(_));
        let run: Box<dyn FnOnce()> = match record {
            &Record::Handler { f, ctx } => Box::new(move || {
                call(f, ctx, 0, &[]);
            }),
            Record::Host(h) => {
                let h = h.clone();
                Box::new(move || h())
            }
            &Record::Child(task) => {
                retain(task);
                Box::new(move || {
                    cancel(task);
                    release(task);
                })
            }
            Record::Group(g) => {
                let g = g.clone();
                Box::new(move || g.cancel_all())
            }
        };
        records.running = Some((id, me));
        if once {
            records.list.retain(|r| r.0 != id);
        }
        drop(records);
        run();
        records = s.records.lock().unwrap();
        records.running = None;
        s.handler_done.notify_all();
    }
}

pub extern "C" fn is_cancelled(task: u64) -> bool {
    task != 0 && state(task).is_cancelled()
}
pub extern "C" fn is_cancelled_with_flags(task: u64, _flags: u64) -> bool {
    is_cancelled(task)
}

/// Runs `handler` when the current task is cancelled, at once if it already is. Returns what
/// [`remove_handler`] takes (0 when it ran).
fn add_handler(record: Record) -> u64 {
    let s = state(current_task());
    let run_now = |r: &Record| match r {
        Record::Handler { f, ctx } => {
            call(*f, *ctx, 0, &[]);
        }
        Record::Host(h) => h(),
        _ => {}
    };
    if s.is_cancelled() {
        run_now(&record);
        return 0;
    }
    let id = s.add_record(record);
    if s.is_cancelled() {
        // The cancellation may have been too early to see the record; then it is ours to run.
        let mut records = s.records.lock().unwrap();
        if let Some(at) = records.list.iter().position(|r| r.0 == id) {
            let (_, record) = records.list.remove(at);
            drop(records);
            run_now(&record);
            return 0;
        }
    }
    id
}
/// `swift_task_addCancellationHandler(function, context)`.
pub extern "C" fn add_cancellation_handler(f: u64, ctx: u64) -> u64 {
    add_handler(Record::Handler { f, ctx })
}
pub extern "C" fn remove_cancellation_handler(record: u64) {
    if record != 0 {
        state(current_task()).remove_record(record);
    }
}
/// The same for the runtime's own code. The handler may run on any thread.
pub fn on_cancel(handler: impl Fn() + Send + Sync + 'static) -> u64 {
    add_handler(Record::Host(Arc::new(handler)))
}

// ---------------------------------------------------------------- Task's own methods

pub fn escalate(task: u64, priority: u8) {
    state(task).priority.fetch_max(priority, Ordering::AcqRel);
    // Only a hint for whoever queues the task next.
    let flags = rd32(task + FLAGS);
    wr32(task + FLAGS, flags & !0xff00 | (state(task).priority.load(Ordering::Acquire) as u32) << 8);
}
pub fn current_priority() -> u8 {
    match current_task() {
        0 if obuntu_abi_darwin::runloop::is_main_thread() => USER_INITIATED,
        0 => DEFAULT_PRIORITY,
        t => state(t).priority.load(Ordering::Relaxed),
    }
}

/// The error a task's failure of type `failure` is, stored at `to`.
pub fn store_failure(failure: u64, to: u64, error: u64) {
    let any_error = crate::combine::core::error_existential();
    if failure == any_error {
        return wr64(to, retain(error));
    }
    let from = Val::make(any_error, |p| wr64(p, retain(error)));
    let ok = crate::cast::swift_dynamicCast(to as *mut _, from.p() as *mut _, any_error as *const _, failure as *const _, 0);
    if !ok {
        fatal(&format!("a task that fails with {} failed with something else", type_name(failure)));
    }
}
