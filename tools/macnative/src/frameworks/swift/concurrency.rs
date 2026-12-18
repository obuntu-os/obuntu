//! `libswift_Concurrency`: Swift Structured Concurrency runtime built on top of
//! Obuntu's Grand Central Dispatch (`frameworks::dispatch`).
//!
//! Implements:
//! - Tasks (`AsyncTask`), task-local bump/heap allocation (`swift_task_alloc` /
//!   `swift_task_dealloc`), task creation (`swift_task_create`), future waiting
//!   (`swift_task_future_wait*`), cancellation & cancellation handlers.
//! - Executors (`swift_task_getMainExecutor`, `swift_task_enqueueMainExecutor`,
//!   `swift_task_enqueueGlobal`, `swift_task_enqueueGlobalWithDelay`,
//!   `swift_task_switch`, `swift_task_isCurrentExecutor`).
//! - Default Actors (`swift_defaultActor_initialize`, `destroy`, `deallocate`,
//!   `enqueue`) backed by per-actor serial GCD queues.
//! - Continuations (`swift_continuation_init`, `await`, `resume`,
//!   `throwingResume`, `throwingResumeWithError`).
//! - `async let` (`swift_asyncLet_begin`, `get`, `finish`) & Task Groups
//!   (`swift_taskGroup_*`).
//! - Concurrency stdlib descriptors & entry points (`MainActor`, `Task`,
//!   `TaskPriority`, `CancellationError`, `AsyncStream`, `Actor`).

#![allow(non_snake_case, dead_code)]

use super::abi::{self, rd64, wr32, wr64};
use super::{arena, desc, errors, generic, heap, metadata, stdlib};
use crate::frameworks::{dispatch, tsd};
use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

// ---------------------------------------------------------------- Thread-local task & executor state

const MAIN_EXECUTOR_ID: u64 = 0x4d41_494e_4558_4543; // "MAINEXEC"

thread_local! {
    static CURRENT_TASK: Cell<u64> = const { Cell::new(0) };
    static CURRENT_EXECUTOR: Cell<u64> = const { Cell::new(0) };
}

pub fn current_task() -> u64 {
    CURRENT_TASK.with(|c| c.get())
}

// ---------------------------------------------------------------- AsyncTask runtime state

struct TaskState {
    completed: bool,
    result_bytes: Vec<u8>,
    error: u64,
    waiters: Vec<Box<dyn FnOnce(&[u8], u64) + Send>>,
    cancel_handlers: Vec<(u64, u64)>, // (record_ptr, fn_ptr)
}

struct TaskRecord {
    cancelled: AtomicBool,
    result_md: u64,
    state: Mutex<TaskState>,
    cv: Condvar,
}

fn task_records() -> &'static Mutex<HashMap<u64, Arc<TaskRecord>>> {
    static M: OnceLock<Mutex<HashMap<u64, Arc<TaskRecord>>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

extern "C" fn task_destroy_body(f: &mut abi::Frame) {
    let obj = f.self_;
    if let Some(rec) = task_records().lock().unwrap().remove(&obj) {
        let err = rec.state.lock().unwrap().error;
        if err != 0 {
            errors::swift_errorRelease(err);
        }
    }
    heap::swift_deallocObject(obj, 64, 7);
}
crate::swift_entry!(obuntu_swift_task_destroy, task_destroy_body);

pub fn task_metadata() -> u64 {
    static M: OnceLock<u64> = OnceLock::new();
    *M.get_or_init(|| {
        let full = arena::alloc(16 + 32, 16);
        wr64(full, crate::entry_addr!(obuntu_swift_task_destroy));
        wr64(full + 8, metadata::builtins().native);
        let md = full + 16;
        wr64(md, metadata::K_TASK);
        md
    })
}

fn alloc_task_object(result_md: u64) -> (u64, Arc<TaskRecord>) {
    let obj = heap::swift_allocObject(task_metadata(), 64, 7);
    let rec = Arc::new(TaskRecord {
        cancelled: AtomicBool::new(false),
        result_md,
        state: Mutex::new(TaskState {
            completed: false,
            result_bytes: Vec::new(),
            error: 0,
            waiters: Vec::new(),
            cancel_handlers: Vec::new(),
        }),
        cv: Condvar::new(),
    });
    task_records().lock().unwrap().insert(obj, rec.clone());
    (obj, rec)
}

pub fn complete_task(task: u64, result: &[u8], error: u64) {
    if std::env::var_os("OBUNTU_MAC_SUI_TRACE").is_some() {
        eprintln!("obuntu-mac: [task] complete task={task:#x} len={} err={error:#x}", result.len());
    }
    let rec = task_records().lock().unwrap().get(&task).cloned();
    let Some(rec) = rec else { return };
    let waiters = {
        let mut st = rec.state.lock().unwrap();
        if st.completed {
            return;
        }
        st.completed = true;
        st.result_bytes = result.to_vec();
        st.error = error;
        rec.cv.notify_all();
        std::mem::take(&mut st.waiters)
    };
    for w in waiters {
        w(result, error);
    }
}

/// Synchronously wait for `task` to finish (used by tests and bridging callers).
pub fn wait_task_blocking(task: u64) -> Result<Vec<u8>, u64> {
    let rec = task_records().lock().unwrap().get(&task).cloned();
    let Some(rec) = rec else { return Ok(Vec::new()) };
    let mut st = rec.state.lock().unwrap();
    while !st.completed {
        st = rec.cv.wait(st).unwrap();
    }
    if st.error != 0 {
        Err(st.error)
    } else {
        Ok(st.result_bytes.clone())
    }
}

// ---------------------------------------------------------------- Dispatch executor plumbing

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SerialExecutorRef {
    pub identity: u64,
    pub witness: u64,
}

fn dispatch_async_fn(queue: u64, f: Box<dyn FnOnce() + Send + 'static>) {
    extern "C" fn trampoline(ctx: *mut c_void) {
        tsd::ensure();
        let b: Box<Box<dyn FnOnce() + Send + 'static>> = unsafe { Box::from_raw(ctx as *mut _) };
        b();
    }
    let boxed: Box<Box<dyn FnOnce() + Send + 'static>> = Box::new(f);
    let raw = Box::into_raw(boxed) as *mut c_void;
    let async_f: extern "C" fn(u64, *mut c_void, extern "C" fn(*mut c_void)) =
        unsafe { std::mem::transmute(dispatch::resolve("_dispatch_async_f").unwrap()) };
    async_f(queue, raw, trampoline);
}

fn global_queue() -> u64 {
    let get_q: extern "C" fn(isize, usize) -> u64 =
        unsafe { std::mem::transmute(dispatch::resolve("_dispatch_get_global_queue").unwrap()) };
    get_q(0, 0)
}

fn main_queue() -> u64 {
    dispatch::resolve("__dispatch_main_q").unwrap_or(0)
}

fn invoke_async_resume(resume_fn: u64, async_ctx: u64, err: u64, task: u64, exec_id: u64) {
    if resume_fn == 0 {
        return;
    }
    let prev_task = CURRENT_TASK.with(|c| c.replace(task));
    let prev_exec = CURRENT_EXECUTOR.with(|c| c.replace(exec_id));
    let mut call = abi::SwiftCall { func: resume_fn, async_ctx, error: err, ..Default::default() };
    abi::invoke(&mut call);
    CURRENT_EXECUTOR.with(|c| c.set(prev_exec));
    CURRENT_TASK.with(|c| c.set(prev_task));
}

/// Run a Swift `Job` (heap object with `+16 = flags`, `+24 = resumeFn` or `swift_job_run`).
fn run_job_object(job: u64, exec_id: u64) {
    if job == 0 {
        return;
    }
    let resume_fn = rd64(job + 24);
    let ctx = rd64(job + 32);
    if resume_fn != 0 {
        invoke_async_resume(resume_fn, if ctx != 0 { ctx } else { job }, 0, job, exec_id);
    }
}

// ---------------------------------------------------------------- Task allocation

pub extern "C" fn swift_task_alloc(size: usize) -> u64 {
    heap::swift_slowAlloc(size.max(16), 15)
}

pub extern "C" fn swift_task_dealloc(ptr: u64) {
    heap::swift_slowDealloc(ptr, 0, 15);
}

// ---------------------------------------------------------------- Executors & swift_task_switch

pub extern "C" fn swift_task_getMainExecutor() -> SerialExecutorRef {
    SerialExecutorRef { identity: MAIN_EXECUTOR_ID, witness: 0 }
}

pub extern "C" fn swift_task_getCurrentExecutor() -> SerialExecutorRef {
    SerialExecutorRef { identity: CURRENT_EXECUTOR.with(|c| c.get()), witness: 0 }
}

pub extern "C" fn swift_task_getCurrent() -> u64 {
    current_task()
}

pub extern "C" fn swift_task_isCurrentExecutor(identity: u64, _witness: u64) -> bool {
    if identity == 0 {
        return true;
    }
    let cur = CURRENT_EXECUTOR.with(|c| c.get());
    if cur == identity {
        return true;
    }
    // If checking MainActor on the main thread, return true.
    if identity == MAIN_EXECUTOR_ID && cur == 0 {
        return true;
    }
    false
}

pub extern "C" fn swift_task_reportUnexpectedExecutor(
    _file: u64,
    _file_len: isize,
    _is_ascii: u8,
    _line: usize,
    _executor_id: u64,
    _executor_wt: u64,
) {
    // Diagnostic check (warning-only, matching macOS default enforcement).
}

pub extern "C" fn swift_task_enqueueMainExecutor(job: u64) {
    dispatch_async_fn(main_queue(), Box::new(move || run_job_object(job, MAIN_EXECUTOR_ID)));
}

pub extern "C" fn swift_task_enqueueGlobal(job: u64) {
    dispatch_async_fn(global_queue(), Box::new(move || run_job_object(job, 0)));
}

pub extern "C" fn swift_task_enqueueGlobalWithDelay(delay_ns: u64, job: u64) {
    let dt: extern "C" fn(u64, i64) -> u64 =
        unsafe { std::mem::transmute(dispatch::resolve("_dispatch_time").unwrap()) };
    let when = dt(0, delay_ns as i64);
    extern "C" fn run_delayed(ctx: *mut c_void) {
        tsd::ensure();
        run_job_object(ctx as u64, 0);
    }
    let after_f: extern "C" fn(u64, u64, *mut c_void, extern "C" fn(*mut c_void)) =
        unsafe { std::mem::transmute(dispatch::resolve("_dispatch_after_f").unwrap()) };
    after_f(when, global_queue(), job as *mut c_void, run_delayed);
}

/// `swift_task_switch(resume_ctx: r14, resume_fn: rdi, new_exec_id: rsi, new_exec_wt: rdx)`
extern "C" fn body_task_switch(f: &mut abi::Frame) {
    let ctx = f.async_ctx;
    let resume_fn = f.arg(0);
    let new_exec = f.arg(1);
    let task = current_task();
    let cur_exec = CURRENT_EXECUTOR.with(|c| c.get());

    if new_exec == cur_exec || (new_exec == 0 && cur_exec == 0) {
        invoke_async_resume(resume_fn, ctx, 0, task, new_exec);
        return;
    }
    let target_queue = if new_exec == MAIN_EXECUTOR_ID {
        main_queue()
    } else if let Some(q) = actor_queue_of(new_exec) {
        q
    } else {
        global_queue()
    };
    dispatch_async_fn(
        target_queue,
        Box::new(move || invoke_async_resume(resume_fn, ctx, 0, task, new_exec)),
    );
}
crate::swift_entry!(obuntu_swift_task_switch, body_task_switch);

// ---------------------------------------------------------------- Task creation & future wait

#[repr(C)]
pub struct CreatedTask {
    pub task: u64,
    pub initial_ctx: u64,
}

/// `swift_task_create_common(flags, options, futureResultType, closureEntry, closureContext, initialSlabSize)`
pub extern "C" fn swift_task_create_common(
    _flags: usize,
    _options: u64,
    result_md: u64,
    closure_entry: u64,
    closure_ctx: u64,
    _slab_size: usize,
) -> CreatedTask {
    let (task, _rec) = alloc_task_object(result_md);
    let rsize = if result_md != 0 { metadata::size_of(result_md).max(16) } else { 16 };
    // Separate parent_ctx (holds task bookkeeping + result buffer) from child_ctx
    // (the closure's own AsyncContext frame, sized from AsyncFunctionPointer::expectedContextSize).
    let (fn_ptr, is_afp, child_ctx_size) = if closure_entry != 0 {
        let target = abi::rel(closure_entry);
        if target >= 0x1000 && target < 0x0000_8000_0000_0000 {
            let sz = abi::rd32(closure_entry + 4) as usize;
            let clamped = if (16..=1024 * 1024).contains(&sz) { sz } else { 256 };
            (target, true, clamped.max(64))
        } else {
            (closure_entry, false, 64)
        }
    } else {
        (0, false, 64)
    };
    let parent_ctx = swift_task_alloc(48 + rsize);
    unsafe { std::ptr::write_bytes(parent_ctx as *mut u8, 0, 48 + rsize) };
    let child_ctx = swift_task_alloc(child_ctx_size);
    unsafe { std::ptr::write_bytes(child_ctx as *mut u8, 0, child_ctx_size) };
    wr64(parent_ctx + 16, task);
    wr64(parent_ctx + 24, result_md);
    wr64(parent_ctx + 32, parent_ctx + 48); // result buffer
    wr64(parent_ctx + 40, child_ctx);
    wr64(child_ctx, parent_ctx);
    wr64(child_ctx + 8, crate::entry_addr!(obuntu_task_finish_resume));
    // Darwin FutureAsyncContext stores the indirect result pointer at +16.
    wr64(child_ctx + 16, parent_ctx + 48);
    if fn_ptr != 0 {
        if std::env::var_os("OBUNTU_MAC_SUI_TRACE").is_some() {
            eprintln!(
                "obuntu-mac: [task] create task={task:#x} fn={} is_afp={is_afp} ctx={closure_ctx:#x}",
                crate::loader::describe_mac_only(fn_ptr)
            );
        }
        heap::swift_retain(task);
        dispatch_async_fn(
            global_queue(),
            Box::new(move || {
                let prev = CURRENT_TASK.with(|c| c.replace(task));
                let prev_exec = CURRENT_EXECUTOR.with(|c| c.replace(0));
                let mut call = abi::SwiftCall {
                    func: fn_ptr,
                    self_: closure_ctx,
                    async_ctx: child_ctx,
                    indirect: parent_ctx + 48,
                    ..Default::default()
                };
                call.gpr[0] = parent_ctx + 48;
                abi::invoke(&mut call);
                CURRENT_EXECUTOR.with(|c| c.set(prev_exec));
                CURRENT_TASK.with(|c| c.set(prev));
                // Real Swift async functions (AsyncFunctionPointer) ALWAYS complete by
                // tail-calling child_ctx->resumeParent (`obuntu_task_finish_resume`);
                // returning from `abi::invoke` without calling it means the task suspended.
                if !is_afp {
                    let bytes = unsafe { std::slice::from_raw_parts((parent_ctx + 48) as *const u8, rsize) };
                    complete_task(task, bytes, call.error);
                    heap::swift_release(task);
                }
            }),
        );
    } else {
        complete_task(task, &[], 0);
        swift_task_dealloc(child_ctx);
        swift_task_dealloc(parent_ctx);
    }
    CreatedTask { task, initial_ctx: child_ctx }
}

fn is_error_object(ptr: u64) -> bool {
    if ptr < 0x10000 || (ptr & heap::OBJC_TAG_BITS) != 0 {
        return false;
    }
    let Some(isa) = abi::try_rd64(ptr) else {
        return false;
    };
    if isa == errors::native_nserror_class() || isa == errors::error_box_metadata() {
        return true;
    }
    let ns_err = crate::frameworks::objc::class_by_name("NSError");
    ns_err != 0 && super::interop::is_subclass_of(isa, ns_err)
}

extern "C" fn body_task_finish_resume(f: &mut abi::Frame) {
    let ctx = f.async_ctx;
    if ctx == 0 {
        return;
    }
    let parent_ctx = rd64(ctx);
    let info = if parent_ctx != 0 { parent_ctx } else { ctx };
    let task = rd64(info + 16);
    let result_md = rd64(info + 24);
    let rbuf = rd64(info + 32);
    let child_ctx_saved = rd64(info + 40);
    let rsize = if result_md != 0 { metadata::size_of(result_md) } else { 0 };
    let bytes = if rbuf != 0 && rsize > 0 {
        unsafe { std::slice::from_raw_parts(rbuf as *const u8, rsize) }
    } else {
        &[]
    };
    // Under Swift 5 swifttailcc, throwing async resume functions pass the thrown
    // SwiftError* / NSError* in swiftself (r13/x20) or swifterror (r12/x21).
    let err = if f.error != 0 {
        f.error
    } else if is_error_object(f.self_) {
        f.self_
    } else {
        0
    };
    complete_task(task, bytes, err);
    if child_ctx_saved != 0 && child_ctx_saved != info {
        swift_task_dealloc(child_ctx_saved);
    }
    if info != 0 {
        swift_task_dealloc(info);
    }
    if task != 0 {
        heap::swift_release(task);
    }
}
crate::swift_entry!(obuntu_task_finish_resume, body_task_finish_resume);

/// `swift_task_create(flags, options, futureResultType, closureEntry, closureContext)`
pub extern "C" fn swift_task_create(
    flags: usize,
    options: u64,
    result_md: u64,
    closure_entry: u64,
    closure_ctx: u64,
) -> CreatedTask {
    swift_task_create_common(flags, options, result_md, closure_entry, closure_ctx, 0)
}

fn copy_task_value_out(result_out: u64, bytes: &[u8], val_md: u64) {
    if result_out == 0 {
        return;
    }
    let sz = if val_md != 0 { metadata::size_of(val_md) } else { bytes.len() };
    if sz == 0 {
        return;
    }
    if val_md != 0 && bytes.len() >= sz {
        metadata::vwt_init_with_copy(val_md, result_out, bytes.as_ptr() as u64);
    } else if !bytes.is_empty() {
        let n = sz.min(bytes.len());
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), result_out as *mut u8, n) };
    }
}

fn write_task_result_enum(
    result_out: u64,
    bytes: &[u8],
    err: u64,
    success_md: u64,
    failure_md: u64,
    failure_wt: u64,
) {
    if result_out == 0 {
        return;
    }
    let res_md = stdlib::md_result(success_md, failure_md, failure_wt);
    let res_sz = metadata::size_of(res_md);
    if res_sz > 0 {
        unsafe { std::ptr::write_bytes(result_out as *mut u8, 0, res_sz) };
    }
    if err == 0 {
        copy_task_value_out(result_out, bytes, success_md);
        generic::swift_storeEnumTagMultiPayload(result_out, res_md, 0);
    } else {
        if failure_md == 0 || metadata::kind(failure_md) == metadata::K_EXISTENTIAL {
            errors::swift_errorRetain(err);
            wr64(result_out, err);
        } else if errors::is_native_error_box(err) {
            metadata::vwt_init_with_copy(failure_md, result_out, errors::box_value_ptr(err));
        } else {
            errors::swift_errorRetain(err);
            wr64(result_out, err);
        }
        generic::swift_storeEnumTagMultiPayload(result_out, res_md, 1);
    }
}

/// `swift_task_future_wait_throwing(result: rdi, caller_ctx: r14, task: rsi, resume_fn: rdx, ...)`
extern "C" fn body_task_future_wait(f: &mut abi::Frame) {
    let result_out = f.arg(0);
    let target_task = f.arg(1);
    let caller_ctx = f.async_ctx;
    let resume_fn = if caller_ctx != 0 { rd64(caller_ctx + 8) } else { 0 };
    let caller_task = current_task();
    let caller_exec = CURRENT_EXECUTOR.with(|c| c.get());

    let rec = task_records().lock().unwrap().get(&target_task).cloned();
    let Some(rec) = rec else {
        invoke_async_resume(resume_fn, caller_ctx, 0, caller_task, caller_exec);
        return;
    };
    let val_md = rec.result_md;
    let mut st = rec.state.lock().unwrap();
    if st.completed {
        let bytes = st.result_bytes.clone();
        let err = st.error;
        drop(st);
        if err == 0 {
            copy_task_value_out(result_out, &bytes, val_md);
            invoke_async_resume(resume_fn, caller_ctx, 0, caller_task, caller_exec);
        } else {
            errors::swift_errorRetain(err);
            invoke_async_resume_throwing(resume_fn, caller_ctx, err, caller_task, caller_exec);
        }
        return;
    }
    st.waiters.push(Box::new(move |bytes, err| {
        if err == 0 {
            copy_task_value_out(result_out, bytes, val_md);
            invoke_async_resume(resume_fn, caller_ctx, 0, caller_task, caller_exec);
        } else {
            errors::swift_errorRetain(err);
            invoke_async_resume_throwing(resume_fn, caller_ctx, err, caller_task, caller_exec);
        }
    }));
}
crate::swift_entry!(obuntu_swift_task_future_wait, body_task_future_wait);

/// `Task<Success, Failure>.result` async getter (`_$sScT6results6ResultOyxq_Gvg`).
/// swifttailcc: rdi = *mut Result<Success, Failure>, rsi = task, rdx = Success,
/// rcx = Failure, r8 = Failure:Error wt, r14 = child async context.
extern "C" fn body_task_result_get(f: &mut abi::Frame) {
    let result_out = f.arg(0);
    let target_task = f.arg(1);
    let success_md = f.arg(2);
    let failure_md = f.arg(3);
    let failure_wt = f.arg(4);
    let caller_ctx = f.async_ctx;
    let resume_fn = if caller_ctx != 0 { rd64(caller_ctx + 8) } else { 0 };
    let caller_task = current_task();
    let caller_exec = CURRENT_EXECUTOR.with(|c| c.get());

    let rec = task_records().lock().unwrap().get(&target_task).cloned();
    let Some(rec) = rec else {
        write_task_result_enum(result_out, &[], 0, success_md, failure_md, failure_wt);
        invoke_async_resume(resume_fn, caller_ctx, 0, caller_task, caller_exec);
        return;
    };
    let eff_success = if success_md != 0 { success_md } else { rec.result_md };
    let mut st = rec.state.lock().unwrap();
    if st.completed {
        let bytes = st.result_bytes.clone();
        let err = st.error;
        drop(st);
        write_task_result_enum(result_out, &bytes, err, eff_success, failure_md, failure_wt);
        invoke_async_resume(resume_fn, caller_ctx, 0, caller_task, caller_exec);
        return;
    }
    st.waiters.push(Box::new(move |bytes, err| {
        write_task_result_enum(result_out, bytes, err, eff_success, failure_md, failure_wt);
        invoke_async_resume(resume_fn, caller_ctx, 0, caller_task, caller_exec);
    }));
}
crate::swift_entry!(obuntu_task_result_get, body_task_result_get);

fn task_result_get_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_fn_ptr(crate::entry_addr!(obuntu_task_result_get), 64))
}

/// `Task<Success, Never>.value` / `Task<Success, Error>.value` async getter.
/// swifttailcc: rdi = *mut Success, rsi = task, rdx = Success, r14 = child async context.
extern "C" fn body_task_value_get(f: &mut abi::Frame) {
    let result_out = f.arg(0);
    let target_task = f.arg(1);
    let success_md = f.arg(2);
    let caller_ctx = f.async_ctx;
    let resume_fn = if caller_ctx != 0 { rd64(caller_ctx + 8) } else { 0 };
    let caller_task = current_task();
    let caller_exec = CURRENT_EXECUTOR.with(|c| c.get());

    let rec = task_records().lock().unwrap().get(&target_task).cloned();
    let Some(rec) = rec else {
        invoke_async_resume(resume_fn, caller_ctx, 0, caller_task, caller_exec);
        return;
    };
    let eff_md = if success_md != 0 { success_md } else { rec.result_md };
    let mut st = rec.state.lock().unwrap();
    if st.completed {
        let bytes = st.result_bytes.clone();
        let err = st.error;
        drop(st);
        if err == 0 {
            copy_task_value_out(result_out, &bytes, eff_md);
            invoke_async_resume(resume_fn, caller_ctx, 0, caller_task, caller_exec);
        } else {
            errors::swift_errorRetain(err);
            invoke_async_resume_throwing(resume_fn, caller_ctx, err, caller_task, caller_exec);
        }
        return;
    }
    st.waiters.push(Box::new(move |bytes, err| {
        if err == 0 {
            copy_task_value_out(result_out, bytes, eff_md);
            invoke_async_resume(resume_fn, caller_ctx, 0, caller_task, caller_exec);
        } else {
            errors::swift_errorRetain(err);
            invoke_async_resume_throwing(resume_fn, caller_ctx, err, caller_task, caller_exec);
        }
    }));
}
crate::swift_entry!(obuntu_task_value_get, body_task_value_get);

fn task_value_get_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_fn_ptr(crate::entry_addr!(obuntu_task_value_get), 64))
}

/// `Task.yield()` async static method (`_$sScTss5NeverORszABRs_rlE5yieldyyYaFZ`).
extern "C" fn body_task_yield(f: &mut abi::Frame) {
    let caller_ctx = f.async_ctx;
    let resume_fn = if caller_ctx != 0 { rd64(caller_ctx + 8) } else { 0 };
    let caller_task = current_task();
    let caller_exec = CURRENT_EXECUTOR.with(|c| c.get());
    let target_queue = if caller_exec == MAIN_EXECUTOR_ID {
        main_queue()
    } else if let Some(q) = actor_queue_of(caller_exec) {
        q
    } else {
        global_queue()
    };
    dispatch_async_fn(
        target_queue,
        Box::new(move || invoke_async_resume(resume_fn, caller_ctx, 0, caller_task, caller_exec)),
    );
}
crate::swift_entry!(obuntu_task_yield, body_task_yield);

fn task_yield_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_fn_ptr(crate::entry_addr!(obuntu_task_yield), 64))
}

/// `Task.sleep(until:tolerance:clock:)` (`_$sScTss5NeverORszABRs_rlE5sleep5until9tolerance5clocky...`).
/// arg0 = *const Instant, arg1 = *const Optional<Duration>, arg2 = *const Clock,
/// arg3 = Clock metadata, arg4 = Clock: Clock witness table.
extern "C" fn body_task_sleep_clock(f: &mut abi::Frame) {
    let clk_self = f.arg(2);
    let clk_md = f.arg(3);
    let clk_wt = f.arg(4);
    if clk_md == stdlib::md_continuous_clock() {
        clock_sleep_impl(f, CLOCK_BOOTTIME);
        return;
    }
    if clk_md == stdlib::md_suspending_clock() {
        clock_sleep_impl(f, CLOCK_MONOTONIC);
        return;
    }
    if clk_wt >= 0x1000 {
        let afp = rd64(clk_wt + 8 * (1 + 5));
        if afp >= 0x1000 {
            let target = abi::rel(afp);
            let func = if target != 0 { target } else { afp };
            let mut call = abi::SwiftCall {
                func,
                self_: clk_self,
                error: f.error,
                async_ctx: f.async_ctx,
                indirect: f.indirect,
                gpr: [f.arg(0), f.arg(1), clk_md, clk_wt, 0, 0],
                xmm: f.xmm,
                ..Default::default()
            };
            abi::invoke(&mut call);
            f.ret = call.ret;
            f.fret = call.fret;
            f.error = call.error;
            return;
        }
    }
    clock_sleep_impl(f, CLOCK_BOOTTIME);
}
crate::swift_entry!(obuntu_task_sleep_clock, body_task_sleep_clock);

fn task_sleep_clock_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_fn_ptr(crate::entry_addr!(obuntu_task_sleep_clock), 64))
}

extern "C" fn body_task_eq(f: &mut abi::Frame) {
    f.ret1((f.arg(0) == f.arg(1)) as u64);
}
crate::swift_entry!(obuntu_task_eq, body_task_eq);

extern "C" fn body_task_is_cancelled_static(f: &mut abi::Frame) {
    f.ret1(swift_task_isCancelled(0) as u64);
}
crate::swift_entry!(obuntu_task_is_cancelled_static, body_task_is_cancelled_static);

// ---------------------------------------------------------------- Cancellation

pub extern "C" fn swift_task_cancel(task: u64) {
    let rec = task_records().lock().unwrap().get(&task).cloned();
    let Some(rec) = rec else { return };
    if rec.cancelled.swap(true, Ordering::AcqRel) {
        return;
    }
    let handlers = {
        let mut st = rec.state.lock().unwrap();
        std::mem::take(&mut st.cancel_handlers)
    };
    for (record_ptr, fn_ptr) in handlers {
        if fn_ptr != 0 {
            let f: extern "C" fn(u64) =
                unsafe { std::mem::transmute(crate::rosetta::bridge::ensure_host_callable(fn_ptr)) };
            f(record_ptr);
        }
    }
}

pub extern "C" fn swift_task_isCancelled(task: u64) -> bool {
    let t = if task != 0 { task } else { current_task() };
    task_records()
        .lock()
        .unwrap()
        .get(&t)
        .map(|r| r.cancelled.load(Ordering::Acquire))
        .unwrap_or(false)
}

pub extern "C" fn swift_task_isCancelledWithFlags(task: u64, _flags: usize) -> bool {
    swift_task_isCancelled(task)
}

pub extern "C" fn swift_task_addCancellationHandler(handler: u64, context: u64) -> u64 {
    let t = current_task();
    let rec = task_records().lock().unwrap().get(&t).cloned();
    if let Some(r) = rec {
        if r.cancelled.load(Ordering::Acquire) {
            if handler != 0 {
                let f: extern "C" fn(u64) =
                    unsafe { std::mem::transmute(crate::rosetta::bridge::ensure_host_callable(handler)) };
                f(context);
            }
            return 0;
        }
        r.state.lock().unwrap().cancel_handlers.push((context, handler));
        context
    } else {
        0
    }
}

pub extern "C" fn swift_task_removeCancellationHandler(record: u64) {
    let t = current_task();
    if let Some(r) = task_records().lock().unwrap().get(&t).cloned() {
        r.state.lock().unwrap().cancel_handlers.retain(|&(ctx, _)| ctx != record);
    }
}

// ---------------------------------------------------------------- DefaultActor (serial GCD queue per actor)

fn actor_queues() -> &'static Mutex<HashMap<u64, u64>> {
    static M: OnceLock<Mutex<HashMap<u64, u64>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn actor_queue_of(actor: u64) -> Option<u64> {
    if actor == 0 {
        return None;
    }
    actor_queues().lock().unwrap().get(&actor).copied()
}

pub extern "C" fn swift_defaultActor_initialize(actor: u64) {
    if actor == 0 {
        return;
    }
    let create: extern "C" fn(*const i8, u64) -> u64 =
        unsafe { std::mem::transmute(dispatch::resolve("_dispatch_queue_create").unwrap()) };
    let label = std::ffi::CString::new(format!("swift.actor.{actor:#x}")).unwrap();
    let q = create(label.as_ptr(), 0);
    actor_queues().lock().unwrap().insert(actor, q);
}

pub extern "C" fn swift_defaultActor_destroy(actor: u64) {
    if let Some(q) = actor_queues().lock().unwrap().remove(&actor) {
        let rel_q: extern "C" fn(u64) =
            unsafe { std::mem::transmute(dispatch::resolve("_dispatch_release").unwrap()) };
        rel_q(q);
    }
}

pub extern "C" fn swift_defaultActor_deallocate(actor: u64) {
    swift_defaultActor_destroy(actor);
    heap::swift_deallocObject(actor, 0, 0);
}

pub extern "C" fn swift_defaultActor_enqueue(job: u64, actor: u64) {
    let q = actor_queue_of(actor).unwrap_or_else(global_queue);
    dispatch_async_fn(q, Box::new(move || run_job_object(job, actor)));
}

// ---------------------------------------------------------------- Continuations (Unsafe/CheckedContinuation)

struct ContState {
    resumed: bool,
    awaiting: bool,
    resume_fn: u64,
    async_ctx: u64,
    error: u64,
    task: u64,
    exec_id: u64,
}

fn cont_table() -> &'static Mutex<HashMap<u64, Arc<Mutex<ContState>>>> {
    static M: OnceLock<Mutex<HashMap<u64, Arc<Mutex<ContState>>>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Maps Darwin `swift_continuation_init` return handle (`AsyncTask*` with `*(handle + 0x40) == cont_ctx`)
/// back to the underlying `ContinuationAsyncContext`.
fn cont_handle_map() -> &'static Mutex<HashMap<u64, u64>> {
    static M: OnceLock<Mutex<HashMap<u64, u64>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn resolve_cont_ctx(handle_or_ctx: u64) -> u64 {
    if handle_or_ctx == 0 {
        return 0;
    }
    if let Some(&ctx) = cont_handle_map().lock().unwrap().get(&handle_or_ctx) {
        return ctx;
    }
    handle_or_ctx
}

fn release_cont_handle(cont_ctx: u64) {
    let mut map = cont_handle_map().lock().unwrap();
    let handles: Vec<u64> = map.iter().filter_map(|(&h, &c)| (c == cont_ctx).then_some(h)).collect();
    for h in handles {
        map.remove(&h);
        unsafe { drop(Box::from_raw(h as *mut [u64; 10])) };
    }
}

pub extern "C" fn swift_continuation_init(cont: u64, _flags: usize) -> u64 {
    if std::env::var_os("OBUNTU_MAC_SUI_TRACE").is_some() {
        eprintln!("obuntu-mac: [cont] init cont={cont:#x} task={:#x}", current_task());
    }
    if cont == 0 {
        return 0;
    }
    // Zero ContinuationAsyncContext::ErrorResult at cont + 0x20 (parent_ctx + 0x30).
    wr64(cont + 0x20, 0);
    // Darwin Swift 5.9+ ABI: `swift_continuation_init` returns an `AsyncTask*` whose
    // `ResumeContext` at offset `+0x40` points to `ContinuationAsyncContext` (`cont`).
    // Inlined `UnsafeContinuation.resume(returning:)` reads `ctx = *(ret + 0x40)` and
    // `normal_result = *(ctx + 0x28)`.
    let mut task_stub = Box::new([0u64; 10]);
    task_stub[8] = cont; // offset 0x40 = ResumeContext
    let handle = Box::into_raw(task_stub) as u64;
    let st = Arc::new(Mutex::new(ContState {
        resumed: false,
        awaiting: false,
        resume_fn: 0,
        async_ctx: 0,
        error: 0,
        task: current_task(),
        exec_id: CURRENT_EXECUTOR.with(|c| c.get()),
    }));
    cont_table().lock().unwrap().insert(cont, st);
    cont_handle_map().lock().unwrap().insert(handle, cont);
    handle
}

extern "C" fn body_continuation_await(f: &mut abi::Frame) {
    let cont = resolve_cont_ctx(f.arg(0));
    let ctx = f.async_ctx;
    // On Darwin Swift 5.9+, `cont` is a ContinuationAsyncContext whose +0 is parent_ctx
    // and +8 is the resume function; fall back to `ctx` if `cont + 8` is unset (tests).
    let (resume_fn, resume_ctx) = if cont != 0 && rd64(cont + 8) >= 0x1000 {
        (rd64(cont + 8), cont)
    } else {
        (if ctx != 0 { rd64(ctx + 8) } else { 0 }, ctx)
    };
    let entry = cont_table().lock().unwrap().get(&cont).cloned();
    let Some(entry) = entry else {
        invoke_async_resume(resume_fn, resume_ctx, 0, current_task(), CURRENT_EXECUTOR.with(|c| c.get()));
        return;
    };
    let mut st = entry.lock().unwrap();
    if st.resumed {
        let err = st.error;
        let task = st.task;
        let exec = st.exec_id;
        drop(st);
        cont_table().lock().unwrap().remove(&cont);
        release_cont_handle(cont);
        if err != 0 {
            invoke_async_resume_throwing(resume_fn, resume_ctx, err, task, exec);
        } else {
            invoke_async_resume(resume_fn, resume_ctx, 0, task, exec);
        }
    } else {
        st.awaiting = true;
        st.resume_fn = resume_fn;
        st.async_ctx = resume_ctx;
    }
}
crate::swift_entry!(obuntu_swift_continuation_await, body_continuation_await);

fn resume_continuation_impl(handle_or_cont: u64, err: u64) {
    let cont = resolve_cont_ctx(handle_or_cont);
    if cont != 0 {
        wr64(cont + 0x20, err);
    }
    let entry = cont_table().lock().unwrap().get(&cont).cloned();
    let Some(entry) = entry else { return };
    let mut st = entry.lock().unwrap();
    st.resumed = true;
    st.error = err;
    if st.awaiting {
        let (rfn, actx, task, exec) = (st.resume_fn, st.async_ctx, st.task, st.exec_id);
        drop(st);
        cont_table().lock().unwrap().remove(&cont);
        release_cont_handle(cont);
        let q = if exec == MAIN_EXECUTOR_ID {
            main_queue()
        } else if let Some(aq) = actor_queue_of(exec) {
            aq
        } else {
            global_queue()
        };
        dispatch_async_fn(
            q,
            Box::new(move || {
                if err != 0 {
                    invoke_async_resume_throwing(rfn, actx, err, task, exec);
                } else {
                    invoke_async_resume(rfn, actx, 0, task, exec);
                }
            }),
        );
    }
}

pub extern "C" fn swift_continuation_resume(cont: u64) {
    resume_continuation_impl(cont, 0);
}

pub extern "C" fn swift_continuation_throwingResume(cont: u64) {
    resume_continuation_impl(cont, 0);
}

pub extern "C" fn swift_continuation_throwingResumeWithError(cont: u64, err: u64) {
    resume_continuation_impl(cont, err);
}

// ---------------------------------------------------------------- AsyncLet & TaskGroup

pub extern "C" fn swift_asyncLet_begin(
    alet: u64,
    options: u64,
    future_md: u64,
    closure_entry: u64,
    closure_ctx: u64,
    result_buf: u64,
) {
    let created = swift_task_create(0, options, future_md, closure_entry, closure_ctx);
    if alet != 0 {
        wr64(alet, created.task);
        wr64(alet + 8, result_buf);
    }
}

extern "C" fn body_asyncLet_get(f: &mut abi::Frame) {
    let alet = f.arg(0);
    let result_buf = f.arg(1);
    let ctx = f.async_ctx;
    let resume_fn = if ctx != 0 { rd64(ctx + 8) } else { 0 };
    let task = if alet != 0 { rd64(alet) } else { 0 };
    let res = wait_task_blocking(task);
    match res {
        Ok(bytes) => {
            if result_buf != 0 && !bytes.is_empty() {
                unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), result_buf as *mut u8, bytes.len()) };
            }
            invoke_async_resume(resume_fn, ctx, 0, current_task(), CURRENT_EXECUTOR.with(|c| c.get()));
        }
        Err(err) => {
            invoke_async_resume(resume_fn, ctx, err, current_task(), CURRENT_EXECUTOR.with(|c| c.get()));
        }
    }
}
crate::swift_entry!(obuntu_swift_asyncLet_get, body_asyncLet_get);

extern "C" fn body_asyncLet_finish(f: &mut abi::Frame) {
    let alet = f.arg(0);
    let ctx = f.async_ctx;
    let resume_fn = if ctx != 0 { rd64(ctx + 8) } else { 0 };
    if alet != 0 {
        let task = rd64(alet);
        if task != 0 {
            swift_task_cancel(task);
            let _ = wait_task_blocking(task);
            heap::swift_release(task);
            wr64(alet, 0);
        }
    }
    invoke_async_resume(resume_fn, ctx, 0, current_task(), CURRENT_EXECUTOR.with(|c| c.get()));
}
crate::swift_entry!(obuntu_swift_asyncLet_finish, body_asyncLet_finish);

struct GroupState {
    tasks: VecDeque<u64>,
    pending: usize,
    cancelled: bool,
}

fn group_table() -> &'static Mutex<HashMap<u64, Arc<Mutex<GroupState>>>> {
    static M: OnceLock<Mutex<HashMap<u64, Arc<Mutex<GroupState>>>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

pub extern "C" fn swift_taskGroup_initialize(_flags: usize, group: u64) {
    if group != 0 {
        group_table().lock().unwrap().insert(
            group,
            Arc::new(Mutex::new(GroupState { tasks: VecDeque::new(), pending: 0, cancelled: false })),
        );
    }
}

pub extern "C" fn swift_taskGroup_destroy(group: u64) {
    group_table().lock().unwrap().remove(&group);
}

pub extern "C" fn swift_taskGroup_addPending(group: u64, unconditionally: bool) -> bool {
    if let Some(g) = group_table().lock().unwrap().get(&group).cloned() {
        let mut st = g.lock().unwrap();
        if st.cancelled && !unconditionally {
            return false;
        }
        st.pending += 1;
        return true;
    }
    unconditionally
}

pub extern "C" fn swift_taskGroup_isEmpty(group: u64) -> bool {
    group_table()
        .lock()
        .unwrap()
        .get(&group)
        .map(|g| {
            let st = g.lock().unwrap();
            st.tasks.is_empty() && st.pending == 0
        })
        .unwrap_or(true)
}

pub extern "C" fn swift_taskGroup_isCancelled(group: u64) -> bool {
    group_table()
        .lock()
        .unwrap()
        .get(&group)
        .map(|g| g.lock().unwrap().cancelled)
        .unwrap_or(false)
}

pub extern "C" fn swift_taskGroup_cancelAll(group: u64) {
    if let Some(g) = group_table().lock().unwrap().get(&group).cloned() {
        let mut st = g.lock().unwrap();
        st.cancelled = true;
        for &t in &st.tasks {
            swift_task_cancel(t);
        }
    }
}

extern "C" fn body_taskGroup_wait_next(f: &mut abi::Frame) {
    let out = f.arg(0);
    let group = f.arg(1);
    let ctx = f.async_ctx;
    let resume_fn = if ctx != 0 { rd64(ctx + 8) } else { 0 };
    let next_task = group_table()
        .lock()
        .unwrap()
        .get(&group)
        .and_then(|g| g.lock().unwrap().tasks.pop_front());
    if let Some(t) = next_task {
        match wait_task_blocking(t) {
            Ok(bytes) => {
                if out != 0 && !bytes.is_empty() {
                    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out as *mut u8, bytes.len()) };
                }
                invoke_async_resume(resume_fn, ctx, 0, current_task(), CURRENT_EXECUTOR.with(|c| c.get()));
            }
            Err(err) => {
                invoke_async_resume(resume_fn, ctx, err, current_task(), CURRENT_EXECUTOR.with(|c| c.get()));
            }
        }
    } else {
        // Empty group -> nil (tag 1)
        if out != 0 {
            wr64(out, 0);
        }
        invoke_async_resume(resume_fn, ctx, 0, current_task(), CURRENT_EXECUTOR.with(|c| c.get()));
    }
}
crate::swift_entry!(obuntu_swift_taskGroup_wait_next, body_taskGroup_wait_next);

// ---------------------------------------------------------------- Concurrency stdlib types & protocols

pub fn proto_actor() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("_Concurrency", "Actor", 1, true, 0))
}

pub fn proto_async_sequence() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("_Concurrency", "AsyncSequence", 8, false, 0))
}

pub fn proto_async_iterator() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("_Concurrency", "AsyncIteratorProtocol", 8, false, 0))
}

/// Resolve `AsyncSequence.Element` (or `AsyncIteratorProtocol.Element`) for built-in
/// `_Concurrency` and `Combine` async sequence types.
pub fn resolve_async_seq_element(ty: u64) -> u64 {
    fn go(ty: u64, depth: usize) -> u64 {
        if ty == 0 || depth > 8 {
            return 0;
        }
        let td = generic::descriptor_of(ty);
        if td == 0 {
            return 0;
        }
        let name = desc::name(td);
        let ga = generic::generic_args_ptr(ty);
        let arg = |i: usize| if ga != 0 { rd64(ga + (i as u64) * 8) } else { 0 };
        match name.as_str() {
            "AsyncStream" | "AsyncThrowingStream" => arg(0),
            "AsyncMapSequence"
            | "AsyncThrowingMapSequence"
            | "AsyncCompactMapSequence"
            | "AsyncThrowingCompactMapSequence" => arg(1),
            "AsyncFilterSequence"
            | "AsyncThrowingFilterSequence"
            | "AsyncPrefixSequence"
            | "AsyncDropFirstSequence"
            | "AsyncPrefixWhileSequence"
            | "AsyncDropWhileSequence" => go(arg(0), depth + 1),
            "AsyncPublisher" | "AsyncThrowingPublisher" => {
                super::combine::resolve_publisher_assoc(arg(0), "Output")
            }
            "Iterator" => {
                let p = desc::parent(td);
                let pname = if p != 0 { desc::name(p) } else { String::new() };
                match pname.as_str() {
                    "AsyncStream" | "AsyncThrowingStream" => arg(0),
                    "AsyncMapSequence"
                    | "AsyncThrowingMapSequence"
                    | "AsyncCompactMapSequence"
                    | "AsyncThrowingCompactMapSequence" => arg(1),
                    "AsyncPublisher" | "AsyncThrowingPublisher" => {
                        super::combine::resolve_publisher_assoc(arg(0), "Output")
                    }
                    _ => arg(0),
                }
            }
            _ => arg(0),
        }
    }
    go(ty, 0)
}

/// Resolve `AsyncSequence.AsyncIterator` for built-in `_Concurrency` async streams.
pub fn resolve_async_seq_iterator(ty: u64) -> u64 {
    if ty == 0 {
        return 0;
    }
    let td = generic::descriptor_of(ty);
    if td == 0 {
        return 0;
    }
    let ga = generic::generic_args_ptr(ty);
    let arg = |i: usize| if ga != 0 { rd64(ga + (i as u64) * 8) } else { 0 };
    if td == desc_async_stream() || td == desc_async_throwing_stream() {
        let a = [arg(0)];
        return generic::swift_getGenericMetadata(0, a.as_ptr() as u64, desc_async_stream_iter()).value;
    }
    0
}

pub fn ensure() {
    static INIT: OnceLock<()> = OnceLock::new();
    INIT.get_or_init(|| {
        let _ = (
            proto_actor(),
            proto_async_sequence(),
            proto_async_iterator(),
            t_task_priority(),
            t_main_actor(),
            t_cancel_err(),
            desc_async_stream(),
            desc_async_stream_cont(),
            desc_async_stream_buf(),
            desc_async_stream_iter(),
            desc_async_stream_yield_res(),
            desc_task_type(),
            desc_unsafe_cont(),
            desc_async_throwing_stream(),
            desc_task_group(),
            desc_throwing_task_group(),
            desc_checked_cont(),
            desc_task_local(),
            desc_async_map_seq(),
            desc_async_map_iter(),
            desc_async_filter_seq(),
            desc_async_filter_iter(),
            desc_async_drop_first_seq(),
            desc_async_drop_first_iter(),
            desc_async_compact_map_seq(),
            desc_async_compact_map_iter(),
            desc_async_throwing_compact_map_seq(),
            desc_async_throwing_compact_map_iter(),
            desc_task_group_iter(),
            desc_throwing_task_group_iter(),
            cd_async_stream_sci(),
            cd_async_stream_iter_sci(),
            cd_async_throwing_stream_sci(),
            cd_async_throwing_stream_iter_sci(),
            cd_task_group_sci(),
            cd_task_group_iter_sci(),
            cd_throwing_task_group_sci(),
            cd_throwing_task_group_iter_sci(),
        );
    });
}

fn t_task_priority() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("_Concurrency", "TaskPriority", false, metadata::builtins().i8))
}
fn t_main_actor() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("_Concurrency", "MainActor", false, metadata::builtins().native))
}
fn t_cancel_err() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("_Concurrency", "CancellationError", false, metadata::builtins().empty_tuple))
}
fn desc_async_stream() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("_Concurrency", "AsyncStream", false, 1, metadata::builtins().native, 0))
}
fn desc_async_stream_cont() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("_Concurrency", "AsyncStream.Continuation", false, 1, metadata::builtins().native, 0))
}
fn desc_async_stream_buf() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("_Concurrency", "AsyncStream.Continuation.BufferingPolicy", true, 1, metadata::builtins().i64, 0))
}
fn desc_async_stream_iter() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("_Concurrency", "AsyncStream.Iterator", false, 1, metadata::builtins().native, 0))
}
fn desc_async_stream_yield_res() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("_Concurrency", "AsyncStream.Continuation.YieldResult", true, 1, metadata::builtins().i64, 0))
}

// ----- Real Swift.AsyncStream<Element> -----

struct AsyncStreamWaiter {
    resume_fn: u64,
    ctx: u64,
    out_ptr: u64,
    task: u64,
    exec: u64,
}

struct AsyncStreamState {
    elem_md: u64,
    queue: VecDeque<Vec<u8>>,
    finished: bool,
    error: u64,
    on_termination: Option<(u64, u64)>,
    waiters: VecDeque<AsyncStreamWaiter>,
}

fn async_streams() -> &'static Mutex<HashMap<u64, AsyncStreamState>> {
    static M: OnceLock<Mutex<HashMap<u64, AsyncStreamState>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

static NEXT_ASYNC_STREAM_ID: AtomicU64 = AtomicU64::new(1);

extern "C" fn body_async_stream_destroy(f: &mut abi::Frame) {
    let obj = f.self_;
    if obj == 0 {
        return;
    }
    let sid = rd64(obj + 16);
    if sid != 0 {
        let on_term = async_streams().lock().unwrap().remove(&sid).and_then(|s| s.on_termination);
        if let Some((_, ctx)) = on_term {
            if ctx >= 0x10000 {
                heap::swift_release(ctx);
            }
        }
    }
    heap::swift_deallocObject(obj, 32, 7);
}
crate::swift_entry!(obuntu_async_stream_destroy, body_async_stream_destroy);

fn async_stream_box_md() -> u64 {
    static MD: OnceLock<u64> = OnceLock::new();
    *MD.get_or_init(|| {
        let full = arena::alloc(16 + 80, 16);
        wr64(full, crate::entry_addr!(obuntu_async_stream_destroy));
        wr64(full + 8, metadata::builtins().native);
        let md = full + 16;
        wr64(md, super::interop::swift_object_metaclass());
        wr64(md + 8, super::interop::swift_object_class());
        wr64(md + 32, 2);
        wr32(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING);
        wr32(md + 48, 32);
        abi::wr16(md + 52, 7);
        wr32(md + 56, 80);
        wr32(md + 60, 16);
        md
    })
}

/// Create a real `AsyncStream<Element>` storage heap object (refcount = 1).
pub fn async_stream_create(elem_md: u64) -> u64 {
    let obj = heap::swift_allocObject(async_stream_box_md(), 32, 7);
    let sid = NEXT_ASYNC_STREAM_ID.fetch_add(1, Ordering::Relaxed);
    wr64(obj + 16, sid);
    wr64(obj + 24, elem_md);
    async_streams().lock().unwrap().insert(
        sid,
        AsyncStreamState {
            elem_md,
            queue: VecDeque::new(),
            finished: false,
            error: 0,
            on_termination: None,
            waiters: VecDeque::new(),
        },
    );
    obj
}

fn write_optional_some(elem_md: u64, dst: u64, bytes: &[u8]) {
    if dst < 0x1000 || elem_md < 0x1000 {
        return;
    }
    let sz = metadata::size_of(elem_md);
    let n = bytes.len().min(sz);
    if n > 0 {
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst as *mut u8, n) };
    }
    metadata::vwt_store_tag_sp(elem_md, dst, 0, 1);
}

fn write_optional_none(elem_md: u64, dst: u64) {
    if dst < 0x1000 || elem_md < 0x1000 {
        return;
    }
    metadata::vwt_store_tag_sp(elem_md, dst, 1, 1);
}

/// Push raw element bytes into an `AsyncStream` (waking any parked waiter immediately).
pub fn async_stream_push_bytes(stream_obj: u64, bytes: &[u8]) -> bool {
    if stream_obj < 0x10000 {
        return false;
    }
    let sid = rd64(stream_obj + 16);
    let waiter_opt = {
        let mut map = async_streams().lock().unwrap();
        let Some(st) = map.get_mut(&sid) else { return false };
        if st.finished {
            return false;
        }
        if let Some(w) = st.waiters.pop_front() {
            Some((st.elem_md, w))
        } else {
            st.queue.push_back(bytes.to_vec());
            None
        }
    };
    if let Some((elem_md, w)) = waiter_opt {
        write_optional_some(elem_md, w.out_ptr, bytes);
        invoke_async_resume(w.resume_fn, w.ctx, 0, w.task, w.exec);
    }
    true
}

/// Mark an `AsyncStream` / `AsyncThrowingStream` finished (with optional error) and wake waiters.
pub fn async_stream_finish_throwing(stream_obj: u64, err: u64) {
    if stream_obj < 0x10000 {
        return;
    }
    let sid = rd64(stream_obj + 16);
    let (elem_md, waiters, on_term) = {
        let mut map = async_streams().lock().unwrap();
        let Some(st) = map.get_mut(&sid) else { return };
        if st.finished {
            return;
        }
        st.finished = true;
        st.error = err;
        if err != 0 {
            errors::swift_errorRetain(err);
        }
        let ws: Vec<_> = st.waiters.drain(..).collect();
        (st.elem_md, ws, st.on_termination.take())
    };
    for w in waiters {
        if err != 0 {
            errors::swift_errorRetain(err);
            invoke_async_resume_throwing(w.resume_fn, w.ctx, err, w.task, w.exec);
        } else {
            write_optional_none(elem_md, w.out_ptr);
            invoke_async_resume_throwing(w.resume_fn, w.ctx, 0, w.task, w.exec);
        }
    }
    if let Some((fn_ptr, ctx)) = on_term {
        if fn_ptr >= 0x10000 {
            abi::call_self(fn_ptr, ctx, &[0]);
        }
        if ctx >= 0x10000 {
            heap::swift_release(ctx);
        }
    }
}

/// Mark an `AsyncStream` finished and wake any suspended waiters with `nil`.
pub fn async_stream_finish(stream_obj: u64) {
    async_stream_finish_throwing(stream_obj, 0);
}

fn unwrap_async_stream_obj(p: u64) -> u64 {
    let is_canon = |a: u64| a >= 0x10000 && a < 0x0000_8000_0000_0000 && (a & 7) == 0;
    if !is_canon(p) {
        return 0;
    }
    let box_md = async_stream_box_md();
    if rd64(p) == box_md {
        return p;
    }
    let inner = rd64(p);
    if is_canon(inner) && rd64(inner) == box_md {
        return inner;
    }
    0
}

/// `AsyncStream.makeStream(of:bufferingPolicy:) -> (stream: AsyncStream<T>, continuation: Continuation)`
/// Both tuple elements are resilient structs, so Swift ABI passes two out pointers in `arg(0)` and `arg(1)`.
extern "C" fn body_async_stream_make_stream(f: &mut abi::Frame) {
    let out_stream = f.arg(0);
    let out_cont = f.arg(1);
    let elem_md = if f.arg(4) >= 0x10000 { f.arg(4) } else { f.arg(2) };
    let obj = async_stream_create(elem_md);
    heap::swift_retain(obj);
    if out_stream >= 0x10000 && out_stream < 0x0000_8000_0000_0000 {
        wr64(out_stream, obj);
    }
    if out_cont >= 0x10000 && out_cont < 0x0000_8000_0000_0000 {
        wr64(out_cont, obj);
    }
}
crate::swift_entry!(obuntu_async_stream_make_stream, body_async_stream_make_stream);

/// `AsyncStream.init(_:bufferingPolicy:_:)`
extern "C" fn body_async_stream_init(f: &mut abi::Frame) {
    let elem_md = if f.arg(4) >= 0x10000 { f.arg(4) } else { f.arg(0) };
    let build_fn = f.arg(2);
    let build_ctx = f.arg(3);
    let obj = async_stream_create(elem_md);
    if build_fn >= 0x10000 {
        heap::swift_retain(obj);
        let mut cont_slot: u64 = obj;
        abi::call_self(build_fn, build_ctx, &[&mut cont_slot as *mut u64 as u64]);
    }
    if f.indirect >= 0x10000 && f.indirect < 0x0000_8000_0000_0000 {
        wr64(f.indirect, obj);
    }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_async_stream_init, body_async_stream_init);

/// `AsyncStream.Continuation.yield(_ value: sending Element) -> YieldResult`
extern "C" fn body_async_stream_yield(f: &mut abi::Frame) {
    let obj = unwrap_async_stream_obj(f.self_);
    let val_ptr = f.arg(0);
    let mut tag = 2u64; // terminated
    if obj != 0 && val_ptr >= 0x10000 {
        let elem_md = rd64(obj + 24);
        let sz = if elem_md >= 0x10000 { metadata::size_of(elem_md) } else { 8 };
        let bytes = if sz > 0 {
            unsafe { std::slice::from_raw_parts(val_ptr as *const u8, sz) }.to_vec()
        } else {
            Vec::new()
        };
        if async_stream_push_bytes(obj, &bytes) {
            tag = 0; // enqueued
        }
    }
    if f.indirect >= 0x10000 && f.indirect < 0x0000_8000_0000_0000 {
        wr64(f.indirect, tag);
    }
    f.ret1(tag);
}
crate::swift_entry!(obuntu_async_stream_yield, body_async_stream_yield);

/// `AsyncStream.Continuation.finish()` / `AsyncThrowingStream.Continuation.finish(throwing:)`
extern "C" fn body_async_stream_finish(f: &mut abi::Frame) {
    let obj = unwrap_async_stream_obj(f.self_);
    if obj != 0 {
        async_stream_finish(obj);
    }
}
crate::swift_entry!(obuntu_async_stream_finish, body_async_stream_finish);

extern "C" fn body_async_throwing_stream_finish(f: &mut abi::Frame) {
    let obj = unwrap_async_stream_obj(f.self_);
    let err = f.arg(0);
    if obj != 0 {
        async_stream_finish_throwing(obj, err);
    }
}
crate::swift_entry!(obuntu_async_throwing_stream_finish, body_async_throwing_stream_finish);

extern "C" fn body_async_stream_yield_void(f: &mut abi::Frame) {
    let obj = unwrap_async_stream_obj(f.self_);
    let mut tag = 2u64;
    if obj != 0 && async_stream_push_bytes(obj, &[]) {
        tag = 0;
    }
    if f.indirect >= 0x10000 && f.indirect < 0x0000_8000_0000_0000 {
        wr64(f.indirect, tag);
    }
    f.ret1(tag);
}
crate::swift_entry!(obuntu_async_stream_yield_void, body_async_stream_yield_void);

extern "C" fn body_async_stream_unfolding(f: &mut abi::Frame) {
    // AsyncStream(unfolding:onCancel:) / AsyncThrowingStream(unfolding:)
    // Last metadata argument is Element; create a live stream box.
    let elem_md = (0..6)
        .rev()
        .map(|i| f.arg(i))
        .find(|&a| a >= 0x10000 && a < 0x0000_8000_0000_0000 && (a & 7) == 0 && metadata::kind(a) <= 0x400)
        .unwrap_or_else(metadata::empty_tuple);
    let obj = async_stream_create(elem_md);
    if f.indirect >= 0x10000 && f.indirect < 0x0000_8000_0000_0000 {
        wr64(f.indirect, obj);
    }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_async_stream_unfolding, body_async_stream_unfolding);

/// `AsyncStream.Continuation.onTermination.setter`
extern "C" fn body_async_stream_set_on_term(f: &mut abi::Frame) {
    let obj = unwrap_async_stream_obj(f.self_);
    let fn_ptr = f.arg(0);
    let ctx = f.arg(1);
    if obj != 0 {
        let sid = rd64(obj + 16);
        if let Some(st) = async_streams().lock().unwrap().get_mut(&sid) {
            if let Some((_, old_ctx)) = st.on_termination.take() {
                if old_ctx >= 0x10000 {
                    heap::swift_release(old_ctx);
                }
            }
            if fn_ptr >= 0x10000 {
                if ctx >= 0x10000 {
                    heap::swift_retain(ctx);
                }
                st.on_termination = Some((fn_ptr, ctx));
            }
        }
    }
}
crate::swift_entry!(obuntu_async_stream_set_on_term, body_async_stream_set_on_term);

/// `AsyncStream.makeAsyncIterator() -> AsyncStream.Iterator`
extern "C" fn body_async_stream_make_iter(f: &mut abi::Frame) {
    let obj = unwrap_async_stream_obj(f.self_);
    if obj != 0 {
        heap::swift_retain(obj);
    }
    if f.indirect >= 0x10000 && f.indirect < 0x0000_8000_0000_0000 {
        wr64(f.indirect, obj);
    }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_async_stream_make_iter, body_async_stream_make_iter);

/// `AsyncStream.Iterator.next(isolation:) async -> Element?`
/// and `AsyncThrowingStream.Iterator.next() async throws -> Element?`
extern "C" fn body_async_stream_iter_next(f: &mut abi::Frame) {
    let ctx = f.async_ctx;
    let resume_fn = if ctx != 0 { rd64(ctx + 8) } else { 0 };
    let task = current_task();
    let exec = CURRENT_EXECUTOR.with(|c| c.get());
    // Under swifttailcc, async indirect return slots are passed in arg(0) (x0/rdi);
    // never clobber `ctx` or `parent_ctx` if `f.indirect` (x8/rax) holds one.
    let out_ptr = if f.arg(0) >= 0x1000 && f.arg(0) != ctx {
        f.arg(0)
    } else if f.indirect >= 0x1000 && f.indirect != ctx && (ctx == 0 || f.indirect != rd64(ctx)) {
        f.indirect
    } else {
        0
    };
    let obj = unwrap_async_stream_obj(f.self_);
    if obj == 0 {
        invoke_async_resume_throwing(resume_fn, ctx, 0, task, exec);
        return;
    }
    let sid = rd64(obj + 16);
    let elem_md = rd64(obj + 24);
    let action = {
        let mut map = async_streams().lock().unwrap();
        if let Some(st) = map.get_mut(&sid) {
            if let Some(bytes) = st.queue.pop_front() {
                Some(Ok(Some(bytes)))
            } else if st.finished {
                let err = st.error;
                st.error = 0;
                if err != 0 { Some(Err(err)) } else { Some(Ok(None)) }
            } else {
                st.waiters.push_back(AsyncStreamWaiter { resume_fn, ctx, out_ptr, task, exec });
                None
            }
        } else {
            Some(Ok(None))
        }
    };
    match action {
        Some(Ok(Some(bytes))) => {
            write_optional_some(elem_md, out_ptr, &bytes);
            invoke_async_resume_throwing(resume_fn, ctx, 0, task, exec);
        }
        Some(Ok(None)) => {
            write_optional_none(elem_md, out_ptr);
            invoke_async_resume_throwing(resume_fn, ctx, 0, task, exec);
        }
        Some(Err(err)) => {
            invoke_async_resume_throwing(resume_fn, ctx, err, task, exec);
        }
        None => {}
    }
}
crate::swift_entry!(obuntu_async_stream_iter_next, body_async_stream_iter_next);

/// `Task.sleep(nanoseconds: UInt64) async throws`
extern "C" fn body_task_sleep_nanoseconds(f: &mut abi::Frame) {
    let ns = f.arg(0);
    let ctx = f.async_ctx;
    let resume_fn = if ctx != 0 { rd64(ctx + 8) } else { 0 };
    let task = current_task();
    let exec = CURRENT_EXECUTOR.with(|c| c.get());
    if swift_task_isCancelled(task) {
        let err = alloc_cancellation_error();
        invoke_async_resume_throwing(resume_fn, ctx, err, task, exec);
        return;
    }
    let target_queue = if exec == MAIN_EXECUTOR_ID {
        main_queue()
    } else if let Some(q) = actor_queue_of(exec) {
        q
    } else {
        global_queue()
    };
    dispatch_after_fn(
        ns,
        target_queue,
        Box::new(move || {
            let err = if task != 0
                && task_records()
                    .lock()
                    .unwrap()
                    .get(&task)
                    .map(|r| r.cancelled.load(Ordering::Acquire))
                    .unwrap_or(false)
            {
                alloc_cancellation_error()
            } else {
                0
            };
            invoke_async_resume_throwing(resume_fn, ctx, err, task, exec);
        }),
    );
}
crate::swift_entry!(obuntu_task_sleep_nanoseconds, body_task_sleep_nanoseconds);

fn task_sleep_nanoseconds_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_fn_ptr(crate::entry_addr!(obuntu_task_sleep_nanoseconds), 64))
}

extern "C" fn body_task_hash_into(f: &mut abi::Frame) {
    let hasher = f.arg(0);
    if hasher >= 0x1000 {
        stdlib::hasher_combine_u64(hasher, f.self_);
    }
}
crate::swift_entry!(obuntu_task_hash_into, body_task_hash_into);

extern "C" fn body_task_priority_init_raw(f: &mut abi::Frame) {
    f.ret1(f.arg(0) & 0xff);
}
crate::swift_entry!(obuntu_task_priority_init_raw, body_task_priority_init_raw);

fn desc_task_type() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("_Concurrency", "Task", false, 2, metadata::builtins().native, 0))
}
fn desc_unsafe_cont() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("_Concurrency", "UnsafeContinuation", false, 2, metadata::builtins().raw_ptr, 0))
}
fn desc_async_throwing_stream() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("_Concurrency", "AsyncThrowingStream", false, 2, metadata::builtins().native, 0))
}
fn desc_task_group() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("_Concurrency", "TaskGroup", false, 1, metadata::builtins().raw_ptr, 0))
}
fn desc_throwing_task_group() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("_Concurrency", "ThrowingTaskGroup", false, 2, metadata::builtins().raw_ptr, 0))
}

extern "C" fn ma_concurrency_g2<const TAG: u8>(req: u64, a: u64, b: u64) -> metadata::MetadataResponse {
    let d = match TAG {
        0 => desc_task_type(),
        1 => desc_unsafe_cont(),
        2 => desc_async_throwing_stream(),
        _ => desc_throwing_task_group(),
    };
    let args = [a, b];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, d)
}
extern "C" fn ma_task_group(req: u64, a: u64) -> metadata::MetadataResponse {
    let args = [a];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, desc_task_group())
}

extern "C" fn body_tg_init_group(f: &mut abi::Frame) {
    f.ret1(f.arg(0));
}
crate::swift_entry!(obuntu_tg_init_group, body_tg_init_group);

extern "C" fn body_tg_is_empty(f: &mut abi::Frame) {
    let g = if f.self_ >= 0x1000 { f.self_ } else { f.arg(0) };
    f.ret1(swift_taskGroup_isEmpty(g) as u64);
}
crate::swift_entry!(obuntu_tg_is_empty, body_tg_is_empty);

extern "C" fn body_tg_cancel_all(f: &mut abi::Frame) {
    let g = if f.self_ >= 0x1000 { f.self_ } else { f.arg(0) };
    swift_taskGroup_cancelAll(g);
}
crate::swift_entry!(obuntu_tg_cancel_all, body_tg_cancel_all);

extern "C" fn body_tg_make_iter(f: &mut abi::Frame) {
    let g = if f.self_ >= 0x1000 { f.self_ } else { f.arg(0) };
    if f.indirect >= 0x1000 {
        wr64(f.indirect, g);
    }
    f.ret1(g);
}
crate::swift_entry!(obuntu_tg_make_iter, body_tg_make_iter);

extern "C" fn body_tg_iter_next(f: &mut abi::Frame) {
    let ctx = f.async_ctx;
    let resume_fn = if ctx != 0 { rd64(ctx + 8) } else { 0 };
    let task = current_task();
    let exec = CURRENT_EXECUTOR.with(|c| c.get());
    let out = if f.arg(0) >= 0x1000 && f.arg(0) != ctx { f.arg(0) } else { 0 };
    let g = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    let elem_md = if f.arg(1) >= 0x10000 { f.arg(1) } else { 0 };
    let next_task = group_table()
        .lock()
        .unwrap()
        .get(&g)
        .and_then(|st| st.lock().unwrap().tasks.pop_front());
    if let Some(t) = next_task {
        match wait_task_blocking(t) {
            Ok(bytes) => {
                write_optional_some(elem_md, out, &bytes);
                invoke_async_resume_throwing(resume_fn, ctx, 0, task, exec);
            }
            Err(err) => {
                invoke_async_resume_throwing(resume_fn, ctx, err, task, exec);
            }
        }
    } else {
        write_optional_none(elem_md, out);
        invoke_async_resume_throwing(resume_fn, ctx, 0, task, exec);
    }
}
crate::swift_entry!(obuntu_tg_iter_next, body_tg_iter_next);

fn tg_iter_next_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_fn_ptr(crate::entry_addr!(obuntu_tg_iter_next), 64))
}

extern "C" fn body_tg_await_all(f: &mut abi::Frame) {
    let ctx = f.async_ctx;
    let resume_fn = if ctx != 0 { rd64(ctx + 8) } else { 0 };
    let g = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    loop {
        let next_task = group_table()
            .lock()
            .unwrap()
            .get(&g)
            .and_then(|st| st.lock().unwrap().tasks.pop_front());
        let Some(t) = next_task else { break };
        let _ = wait_task_blocking(t);
    }
    invoke_async_resume_throwing(resume_fn, ctx, 0, current_task(), CURRENT_EXECUTOR.with(|c| c.get()));
}
crate::swift_entry!(obuntu_tg_await_all, body_tg_await_all);

fn tg_await_all_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_fn_ptr(crate::entry_addr!(obuntu_tg_await_all), 64))
}

pub(crate) fn async_stream_iter_next_entry() -> u64 {
    crate::entry_addr!(obuntu_async_stream_iter_next)
}

pub(crate) fn async_stream_iter_next_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_fn_ptr(crate::entry_addr!(obuntu_async_stream_iter_next), 64))
}

fn tag_async_stream_unbounded() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        let cell = arena::alloc(8, 8);
        wr32(cell, 0);
        cell
    })
}
fn desc_checked_cont() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("_Concurrency", "CheckedContinuation", false, 2, metadata::builtins().native, 0))
}

// ----- Swift.TaskLocal<Value> -----
// Object layout: 16B HeapObject + 8B value_type_md + inline/boxed default value (we store a heap-allocated copy at +24)
// Thread-local binding stack: maps TaskLocal object addr -> stack of bound value pointers.
thread_local! {
    static TASK_LOCAL_STACK: std::cell::RefCell<HashMap<u64, Vec<u64>>> = std::cell::RefCell::new(HashMap::new());
}
static TASK_LOCAL_MO: u64 = 16;

extern "C" fn body_task_local_destroy(f: &mut abi::Frame) {
    let obj = f.self_;
    if obj == 0 {
        return;
    }
    let ty = rd64(obj + 16);
    let buf = rd64(obj + 24);
    if ty != 0 && buf != 0 {
        metadata::vwt_destroy(ty, buf);
        heap::swift_slowDealloc(buf, metadata::size_of(ty).max(1), metadata::align_mask_of(ty));
    }
    heap::swift_deallocObject(obj, 32, 7);
}
crate::swift_entry!(obuntu_task_local_destroy, body_task_local_destroy);

extern "C" fn task_local_instantiate(_desc: u64, args: u64, _pat: u64) -> u64 {
    let val_ty = if args != 0 { rd64(args) } else { 0 };
    let full = super::arena::alloc(16 + 104, 16);
    wr64(full, crate::entry_addr!(obuntu_task_local_destroy));
    wr64(full + 8, metadata::builtins().native);
    let md = full + 16;
    wr64(md, super::interop::swift_object_metaclass());
    wr64(md + 8, super::interop::swift_object_class());
    wr64(md + 32, 2);
    wr32(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING);
    wr32(md + 48, 32); // instanceSize
    abi::wr16(md + 52, 7); // instanceAlignMask
    wr32(md + 56, 104); // classSize
    wr32(md + 60, 16); // classAddressPoint
    wr64(md + 64, desc_task_local());
    wr64(md + 80, val_ty);
    md
}

fn desc_task_local() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        let m = stdlib::module_desc("Swift");
        // GenericClassMetadataPattern: inst_fn(4), comp_fn(4), flags(4), ...
        let pat = super::arena::alloc(32, 8);
        super::arena::set_rel(pat, task_local_instantiate as *const () as u64);
        super::arena::set_rel(pat + 4, 0);
        wr32(pat + 8, 0);

        let cache = super::arena::alloc(128, 8);
        let d = super::arena::alloc(80, 8);
        wr32(d, desc::CK_CLASS | 0x80 | 0x40); // generic + unique
        super::arena::set_rel(d + 4, m);
        super::arena::set_rel(d + 8, super::arena::cstr("TaskLocal"));
        super::arena::set_rel(d + 12, 0);
        super::arena::set_rel(d + 16, 0);
        super::arena::set_rel(d + 20, 0); // superclass
        wr32(d + 24, 2); // metadata_neg_size
        wr32(d + 28, 13); // metadata_pos_size
        wr32(d + 32, 0);
        wr32(d + 36, 0);
        wr32(d + 40, 0);
        // TypeGenericContextDescriptorHeader at d + 44 (ClassDescriptor is 44 bytes? Wait: check generic.rs!)
        super::arena::set_rel(d + 44, cache);
        super::arena::set_rel(d + 48, pat);
        abi::wr16(d + 52, 1); // num_params
        abi::wr16(d + 54, 0); // num_requirements
        abi::wr16(d + 56, 1); // num_key_arguments
        abi::wr16(d + 58, 0); // num_extra_arguments
        abi::wr8(d + 60, desc::GP_HAS_KEY | desc::GP_KIND_TYPE);
        super::sections::register_type_descriptor(d);
        d
    })
}

// TaskLocal.init(wrappedValue: Value)
// rdi = *const Value (owned/consumed), r13 = allocated self
extern "C" fn body_task_local_init(f: &mut abi::Frame) {
    let obj = f.self_;
    let val_ptr = f.arg(0);
    if obj != 0 {
        let md = rd64(obj);
        let ty = if md != 0 { rd64(md + 80) } else { 0 };
        wr64(obj + 16, ty);
        if ty != 0 && val_ptr != 0 {
            let sz = metadata::size_of(ty).max(1);
            let am = metadata::align_mask_of(ty);
            let buf = heap::swift_slowAlloc(sz, am);
            metadata::vwt_init_with_take(ty, buf, val_ptr);
            wr64(obj + 24, buf);
        } else {
            wr64(obj + 24, 0);
        }
    }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_task_local_init, body_task_local_init);

// TaskLocal.get() -> Value (indirect result in rax, self in r13)
extern "C" fn body_task_local_get(f: &mut abi::Frame) {
    let obj = f.self_;
    let out = f.indirect;
    if obj == 0 || out == 0 {
        return;
    }
    let ty = rd64(obj + 16);
    if ty == 0 {
        return;
    }
    let bound = TASK_LOCAL_STACK.with(|s| s.borrow().get(&obj).and_then(|v| v.last().copied()));
    let src = bound.unwrap_or_else(|| rd64(obj + 24));
    if src != 0 {
        metadata::vwt_init_with_copy(ty, out, src);
    } else {
        let sz = metadata::size_of(ty);
        unsafe { std::ptr::write_bytes(out as *mut u8, 0, sz) };
    }
}
crate::swift_entry!(obuntu_task_local_get, body_task_local_get);

// TaskLocal.withValue<R>(_ value: Value, operation: () throws -> R, file: String, line: UInt) throws -> R
// indirect R in rax, arg0=*const Value, arg1=op_fn, arg2=op_ctx, ..., self in r13
extern "C" fn body_task_local_with_val(f: &mut abi::Frame) {
    let obj = f.self_;
    let val_ptr = f.arg(0);
    let op_fn = f.arg(1);
    let op_ctx = f.arg(2);
    let pushed = obj != 0 && val_ptr != 0;
    if pushed {
        TASK_LOCAL_STACK.with(|s| s.borrow_mut().entry(obj).or_default().push(val_ptr));
    }
    if op_fn != 0 {
        let mut call = abi::SwiftCall {
            func: op_fn,
            self_: op_ctx,
            indirect: f.indirect,
            ..Default::default()
        };
        abi::invoke(&mut call);
        f.ret = call.ret;
        f.fret = call.fret;
        f.error = call.error;
    }
    if pushed {
        TASK_LOCAL_STACK.with(|s| {
            if let Some(v) = s.borrow_mut().get_mut(&obj) {
                v.pop();
            }
        });
    }
}
crate::swift_entry!(obuntu_task_local_with_val, body_task_local_with_val);

thread_local! {
    static TASK_LOCAL_OWNED_STACK: std::cell::RefCell<Vec<(u64, u64, u64)>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub extern "C" fn swift_task_localValuePush(key: u64, value: u64, value_type: u64) {
    if key == 0 {
        return;
    }
    let buf = if value != 0 && value_type != 0 {
        let sz = metadata::size_of(value_type).max(1);
        let am = metadata::align_mask_of(value_type);
        let b = heap::swift_slowAlloc(sz, am);
        metadata::vwt_init_with_take(value_type, b, value);
        b
    } else {
        value
    };
    TASK_LOCAL_STACK.with(|s| s.borrow_mut().entry(key).or_default().push(buf));
    TASK_LOCAL_OWNED_STACK.with(|s| s.borrow_mut().push((key, buf, value_type)));
}

pub extern "C" fn swift_task_localValuePop() {
    if let Some((key, buf, value_type)) = TASK_LOCAL_OWNED_STACK.with(|s| s.borrow_mut().pop()) {
        TASK_LOCAL_STACK.with(|s| {
            if let Some(v) = s.borrow_mut().get_mut(&key) {
                v.pop();
            }
        });
        if buf != 0 && value_type != 0 {
            metadata::vwt_destroy(value_type, buf);
            heap::swift_slowDealloc(buf, metadata::size_of(value_type).max(1), metadata::align_mask_of(value_type));
        }
    }
}

pub extern "C" fn swift_task_localValueGet(key: u64) -> u64 {
    if key == 0 {
        return 0;
    }
    TASK_LOCAL_STACK.with(|s| s.borrow().get(&key).and_then(|v| v.last().copied())).unwrap_or(0)
}

static MAIN_ACTOR_SINGLETON: [u64; 4] = [0, heap::IMMORTAL, 0, 0];

extern "C" fn body_main_actor_shared(f: &mut abi::Frame) {
    f.ret1(&raw const MAIN_ACTOR_SINGLETON as u64);
}
crate::swift_entry!(obuntu_main_actor_shared, body_main_actor_shared);

extern "C" fn body_actor_unowned_exec(f: &mut abi::Frame) {
    let actor = f.self_;
    if actor == &raw const MAIN_ACTOR_SINGLETON as u64 {
        f.ret2(MAIN_EXECUTOR_ID, 0);
    } else {
        f.ret2(actor, 0);
    }
}
crate::swift_entry!(obuntu_actor_unowned_exec, body_actor_unowned_exec);

extern "C" fn body_task_priority_raw(f: &mut abi::Frame) {
    f.ret1(f.arg(0) & 0xff);
}
crate::swift_entry!(obuntu_task_priority_raw, body_task_priority_raw);

extern "C" fn body_task_priority_bg(f: &mut abi::Frame) {
    f.ret1(9); // QoS background
}
crate::swift_entry!(obuntu_task_priority_bg, body_task_priority_bg);

extern "C" fn body_task_priority_low(f: &mut abi::Frame) {
    f.ret1(17); // QoS utility / low
}
crate::swift_entry!(obuntu_task_priority_low, body_task_priority_low);

extern "C" fn body_task_priority_medium(f: &mut abi::Frame) {
    f.ret1(21); // QoS default / medium
}
crate::swift_entry!(obuntu_task_priority_medium, body_task_priority_medium);

extern "C" fn body_task_priority_high(f: &mut abi::Frame) {
    f.ret1(25); // QoS userInitiated / high
}
crate::swift_entry!(obuntu_task_priority_high, body_task_priority_high);

// ----- CheckedContinuation<T, E> -----
// Heap canary box (48 bytes): +0 isa, +8 rc, +16 cont, +24 T_md, +32 E_md, +40 E_wt.
extern "C" fn body_checked_cont_canary_destroy(f: &mut abi::Frame) {
    if f.self_ != 0 {
        heap::swift_deallocObject(f.self_, 48, 7);
    }
}
crate::swift_entry!(obuntu_checked_cont_canary_destroy, body_checked_cont_canary_destroy);

fn checked_cont_canary_md() -> u64 {
    static M: OnceLock<u64> = OnceLock::new();
    *M.get_or_init(|| {
        let full = arena::alloc(16 + 32, 16);
        wr64(full, crate::entry_addr!(obuntu_checked_cont_canary_destroy));
        wr64(full + 8, metadata::builtins().native);
        let md = full + 16;
        wr64(md, metadata::K_HEAP_LOCAL);
        md
    })
}

/// `CheckedContinuation.init(continuation: UnsafeContinuation<T, E>, function: String)`
/// indirect = *mut CheckedContinuation, arg0 = cont, arg1..arg2 = function String,
/// arg3 = T_md, arg4 = E_md, arg5 = E:Error wt.
extern "C" fn body_checked_cont_init(f: &mut abi::Frame) {
    let cont = f.arg(0);
    let fn_s0 = f.arg(1);
    let fn_s1 = f.arg(2);
    let t_md = f.arg(3);
    let e_md = f.arg(4);
    let e_wt = f.arg(5);
    stdlib::string_release(fn_s0, fn_s1);
    let canary = heap::swift_allocObject(checked_cont_canary_md(), 48, 7);
    wr64(canary + 16, cont);
    wr64(canary + 24, t_md);
    wr64(canary + 32, e_md);
    wr64(canary + 40, e_wt);
    if f.indirect != 0 {
        wr64(f.indirect, canary);
    }
    f.ret1(canary);
}
crate::swift_entry!(obuntu_checked_cont_init, body_checked_cont_init);

/// `CheckedContinuation.resume(returning value: consuming T)`
/// arg0 = *const T (owned), arg1 = CheckedContinuation<T, E> md, self = *const CheckedContinuation.
extern "C" fn body_checked_cont_resume_returning(f: &mut abi::Frame) {
    let val_ptr = f.arg(0);
    let canary = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    if canary < 0x1000 {
        return;
    }
    let cont = resolve_cont_ctx(rd64(canary + 16));
    let t_md = rd64(canary + 24);
    let normal_res = if cont >= 0x1000 { rd64(cont + 0x28) } else { 0 };
    if normal_res >= 0x1000 && t_md != 0 && val_ptr >= 0x1000 {
        metadata::vwt_init_with_take(t_md, normal_res, val_ptr);
    }
    swift_continuation_resume(cont);
}
crate::swift_entry!(obuntu_checked_cont_resume_returning, body_checked_cont_resume_returning);

/// `CheckedContinuation.resume(throwing error: consuming E)`
/// arg0 = *const E (owned), arg1 = CheckedContinuation<T, E> md, self = *const CheckedContinuation.
extern "C" fn body_checked_cont_resume_throwing(f: &mut abi::Frame) {
    let err_ptr = f.arg(0);
    let canary = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    if canary < 0x1000 {
        return;
    }
    let cont = rd64(canary + 16);
    let e_md = rd64(canary + 32);
    let e_wt = rd64(canary + 40);
    let err_box = if err_ptr < 0x1000 {
        0
    } else if e_md == 0 || metadata::kind(e_md) == metadata::K_EXISTENTIAL {
        rd64(err_ptr)
    } else {
        let pair = errors::swift_allocError(e_md, e_wt, 0, 0);
        metadata::vwt_init_with_take(e_md, pair.value, err_ptr);
        pair.error
    };
    swift_continuation_throwingResumeWithError(cont, err_box);
}
crate::swift_entry!(obuntu_checked_cont_resume_throwing, body_checked_cont_resume_throwing);

// ----- Swift 6 isolated async helpers (`withChecked[Throwing]Continuation`, `withTaskCancellationHandler`, `with[Throwing]TaskGroup`, `TaskLocal.withValue` async, `TaskGroup.next(isolation:)`) -----

fn resolve_async_closure_target(entry: u64) -> (u64, usize) {
    if entry < 0x1000 {
        return (0, 64);
    }
    let rel_target = abi::rel(entry);
    if rel_target >= 0x1000 && rel_target < 0x0000_8000_0000_0000 {
        let sz = (abi::rd32(entry + 4) as usize).clamp(64, 1 << 20);
        (rel_target, sz)
    } else {
        (entry, 256)
    }
}

fn invoke_async_child(
    parent_ctx: u64,
    resume_entry: u64,
    entry: u64,
    self_: u64,
    gpr: [u64; 6],
) {
    let (func, sz) = resolve_async_closure_target(entry);
    if func == 0 {
        let parent_resume = if parent_ctx != 0 { rd64(parent_ctx + 8) } else { 0 };
        invoke_async_resume_throwing(
            parent_resume,
            parent_ctx,
            0,
            current_task(),
            CURRENT_EXECUTOR.with(|c| c.get()),
        );
        return;
    }
    let sub_ctx = swift_task_alloc(sz);
    wr64(sub_ctx, parent_ctx);
    wr64(sub_ctx + 8, resume_entry);
    let mut call = abi::SwiftCall {
        func,
        self_,
        async_ctx: sub_ctx,
        gpr,
        ..Default::default()
    };
    abi::invoke(&mut call);
}

fn body_with_checked_cont_impl(f: &mut abi::Frame, throwing: bool) {
    // Swift 6 `withChecked[Throwing]Continuation(isolation:function:_:)`:
    // async_ctx = sub_ctx (size 128: +0 parent, +8 resume_fn, +0x20 ErrorResult, +0x28 NormalResult)
    // arg0 = out_ptr (*mut T), arg1..arg2 = isolation, arg3..arg4 = function String (borrowed),
    // arg5 = body_fn, arg6 = body_ctx, arg7 = T_md.
    let ctx = f.async_ctx;
    let out_ptr = f.arg(0);
    let body_fn = f.arg(5);
    let body_ctx = f.arg(6);
    let t_md = f.arg(7);
    if ctx == 0 {
        return;
    }
    wr64(ctx + 0x28, out_ptr);
    let handle = swift_continuation_init(ctx, usize::from(throwing));
    let canary = heap::swift_allocObject(checked_cont_canary_md(), 48, 7);
    wr64(canary + 16, handle);
    wr64(canary + 24, t_md);
    wr64(
        canary + 32,
        if throwing {
            metadata::existential_metadata(false, 0, &[stdlib::proto_error()])
        } else {
            stdlib::md_never()
        },
    );
    wr64(canary + 40, if throwing { 0 } else { stdlib::never_error_wt() });
    let mut cc_slot: u64 = canary;
    if body_fn != 0 {
        let mut call = abi::SwiftCall {
            func: body_fn,
            self_: body_ctx,
            gpr: [&mut cc_slot as *mut u64 as u64, 0, 0, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut call);
    }
    heap::swift_release(canary);
    let resume_fn = rd64(ctx + 8);
    let entry = cont_table().lock().unwrap().get(&ctx).cloned();
    let Some(entry) = entry else {
        invoke_async_resume(resume_fn, ctx, 0, current_task(), CURRENT_EXECUTOR.with(|c| c.get()));
        return;
    };
    let mut st = entry.lock().unwrap();
    if st.resumed {
        let err = st.error;
        let task = st.task;
        let exec = st.exec_id;
        drop(st);
        cont_table().lock().unwrap().remove(&ctx);
        release_cont_handle(ctx);
        if err != 0 {
            invoke_async_resume_throwing(resume_fn, ctx, err, task, exec);
        } else {
            invoke_async_resume(resume_fn, ctx, 0, task, exec);
        }
    } else {
        st.awaiting = true;
        st.resume_fn = resume_fn;
        st.async_ctx = ctx;
    }
}

extern "C" fn body_with_checked_cont(f: &mut abi::Frame) {
    body_with_checked_cont_impl(f, false);
}
crate::swift_entry!(obuntu_with_checked_cont, body_with_checked_cont);

fn with_checked_cont_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_fn_ptr(crate::entry_addr!(obuntu_with_checked_cont), 128))
}

extern "C" fn body_with_checked_throwing_cont(f: &mut abi::Frame) {
    body_with_checked_cont_impl(f, true);
}
crate::swift_entry!(obuntu_with_checked_throwing_cont, body_with_checked_throwing_cont);

fn with_checked_throwing_cont_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_fn_ptr(crate::entry_addr!(obuntu_with_checked_throwing_cont), 128))
}

extern "C" fn cancel_closure_trampoline(rec: u64) {
    if rec >= 0x1000 {
        let fptr = rd64(rec);
        let fctx = rd64(rec + 8);
        if fptr != 0 {
            abi::call_self(fptr, fctx, &[]);
        }
    }
}

extern "C" fn body_with_cancel_handler_resume(f: &mut abi::Frame) {
    let sub_ctx = f.async_ctx;
    let err = f.error;
    if sub_ctx == 0 {
        return;
    }
    let parent_ctx = rd64(sub_ctx);
    swift_task_dealloc(sub_ctx);
    if parent_ctx >= 0x1000 {
        let rec = rd64(parent_ctx + 0x30);
        if rec != 0 {
            swift_task_removeCancellationHandler(rec);
            wr64(parent_ctx + 0x30, 0);
        }
        let parent_resume = rd64(parent_ctx + 8);
        invoke_async_resume_throwing(
            parent_resume,
            parent_ctx,
            err,
            current_task(),
            CURRENT_EXECUTOR.with(|c| c.get()),
        );
    }
}
crate::swift_entry!(obuntu_with_cancel_handler_resume, body_with_cancel_handler_resume);

extern "C" fn body_with_task_cancel_handler(f: &mut abi::Frame) {
    // arg0 = out_ptr, arg1 = op_afp, arg2 = op_ctx, arg3 = onCancel_fn, arg4 = onCancel_ctx, ...
    let ctx = f.async_ctx;
    let out_ptr = f.arg(0);
    let op_afp = f.arg(1);
    let op_ctx = f.arg(2);
    let cancel_fn = f.arg(3);
    let cancel_ctx = f.arg(4);
    if ctx >= 0x1000 {
        wr64(ctx + 0x20, cancel_fn);
        wr64(ctx + 0x28, cancel_ctx);
        let rec = if cancel_fn != 0 {
            swift_task_addCancellationHandler(
                cancel_closure_trampoline as *const () as u64,
                ctx + 0x20,
            )
        } else {
            0
        };
        wr64(ctx + 0x30, rec);
    }
    invoke_async_child(
        ctx,
        crate::entry_addr!(obuntu_with_cancel_handler_resume),
        op_afp,
        op_ctx,
        [out_ptr, 0, 0, 0, 0, 0],
    );
}
crate::swift_entry!(obuntu_with_task_cancel_handler, body_with_task_cancel_handler);

fn with_task_cancel_handler_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_fn_ptr(crate::entry_addr!(obuntu_with_task_cancel_handler), 128))
}

extern "C" fn body_with_tg_resume(f: &mut abi::Frame) {
    let sub_ctx = f.async_ctx;
    let err = f.error;
    if sub_ctx == 0 {
        return;
    }
    let parent_ctx = rd64(sub_ctx);
    swift_task_dealloc(sub_ctx);
    if parent_ctx >= 0x1000 {
        let group_ptr = parent_ctx + 0x20;
        loop {
            let next_task = group_table()
                .lock()
                .unwrap()
                .get(&group_ptr)
                .and_then(|st| st.lock().unwrap().tasks.pop_front());
            let Some(t) = next_task else { break };
            let _ = wait_task_blocking(t);
        }
        swift_taskGroup_destroy(group_ptr);
        let parent_resume = rd64(parent_ctx + 8);
        invoke_async_resume_throwing(
            parent_resume,
            parent_ctx,
            err,
            current_task(),
            CURRENT_EXECUTOR.with(|c| c.get()),
        );
    }
}
crate::swift_entry!(obuntu_with_tg_resume, body_with_tg_resume);

extern "C" fn body_with_task_group(f: &mut abi::Frame) {
    // arg0 = out_ptr, arg1 = child_md, arg2 = ret_md, arg3 = iso_actor, arg4 = iso_wt, arg5 = body_afp, arg6 = body_ctx
    let ctx = f.async_ctx;
    let out_ptr = f.arg(0);
    let body_afp = f.arg(5);
    let body_ctx = f.arg(6);
    let group_ptr = if ctx >= 0x1000 { ctx + 0x20 } else { 0 };
    if group_ptr != 0 {
        swift_taskGroup_initialize(0, group_ptr);
    }
    invoke_async_child(
        ctx,
        crate::entry_addr!(obuntu_with_tg_resume),
        body_afp,
        body_ctx,
        [out_ptr, group_ptr, 0, 0, 0, 0],
    );
}
crate::swift_entry!(obuntu_with_task_group, body_with_task_group);

fn with_task_group_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_fn_ptr(crate::entry_addr!(obuntu_with_task_group), 160))
}

extern "C" fn body_tg_next_isolated(f: &mut abi::Frame) {
    // TaskGroup.next(isolation:) / ThrowingTaskGroup.next(isolation:)
    // arg0 = out, arg1..arg2 = isolation, arg3 = elem_md, self_ = *mut TaskGroup
    let ctx = f.async_ctx;
    let resume_fn = if ctx != 0 { rd64(ctx + 8) } else { 0 };
    let task = current_task();
    let exec = CURRENT_EXECUTOR.with(|c| c.get());
    let out = if f.arg(0) >= 0x1000 && f.arg(0) != ctx { f.arg(0) } else { 0 };
    let g = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    let elem_md = if f.arg(3) >= 0x10000 { f.arg(3) } else { 0 };
    let next_task = group_table()
        .lock()
        .unwrap()
        .get(&g)
        .and_then(|st| st.lock().unwrap().tasks.pop_front());
    if let Some(t) = next_task {
        match wait_task_blocking(t) {
            Ok(bytes) => {
                write_optional_some(elem_md, out, &bytes);
                invoke_async_resume_throwing(resume_fn, ctx, 0, task, exec);
            }
            Err(err) => {
                invoke_async_resume_throwing(resume_fn, ctx, err, task, exec);
            }
        }
    } else {
        write_optional_none(elem_md, out);
        invoke_async_resume_throwing(resume_fn, ctx, 0, task, exec);
    }
}
crate::swift_entry!(obuntu_tg_next_isolated, body_tg_next_isolated);

fn tg_next_isolated_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_fn_ptr(crate::entry_addr!(obuntu_tg_next_isolated), 64))
}

extern "C" fn body_task_local_async_resume(f: &mut abi::Frame) {
    let sub_ctx = f.async_ctx;
    let err = f.error;
    if sub_ctx == 0 {
        return;
    }
    let parent_ctx = rd64(sub_ctx);
    swift_task_dealloc(sub_ctx);
    if parent_ctx >= 0x1000 {
        let obj = rd64(parent_ctx + 0x20);
        if obj != 0 {
            TASK_LOCAL_STACK.with(|s| {
                if let Some(v) = s.borrow_mut().get_mut(&obj) {
                    v.pop();
                }
            });
            wr64(parent_ctx + 0x20, 0);
        }
        let parent_resume = rd64(parent_ctx + 8);
        invoke_async_resume_throwing(
            parent_resume,
            parent_ctx,
            err,
            current_task(),
            CURRENT_EXECUTOR.with(|c| c.get()),
        );
    }
}
crate::swift_entry!(obuntu_task_local_async_resume, body_task_local_async_resume);

extern "C" fn body_task_local_with_val_async(f: &mut abi::Frame) {
    // TaskLocal.withValue<R>(_ value: Value, operation: () async throws -> R, isolation:, file:, line:)
    // self_ = TaskLocal, arg0 = out_ptr, arg1 = val_ptr, arg2 = op_afp, arg3 = op_ctx
    let ctx = f.async_ctx;
    let obj = f.self_;
    let out_ptr = f.arg(0);
    let val_ptr = f.arg(1);
    let op_afp = f.arg(2);
    let op_ctx = f.arg(3);
    if ctx >= 0x1000 {
        if obj != 0 && val_ptr != 0 {
            TASK_LOCAL_STACK.with(|s| s.borrow_mut().entry(obj).or_default().push(val_ptr));
            wr64(ctx + 0x20, obj);
        } else {
            wr64(ctx + 0x20, 0);
        }
    }
    invoke_async_child(
        ctx,
        crate::entry_addr!(obuntu_task_local_async_resume),
        op_afp,
        op_ctx,
        [out_ptr, 0, 0, 0, 0, 0],
    );
}
crate::swift_entry!(obuntu_task_local_with_val_async, body_task_local_with_val_async);

fn task_local_with_val_async_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_fn_ptr(crate::entry_addr!(obuntu_task_local_with_val_async), 128))
}

extern "C" fn body_deleted_async_method(f: &mut abi::Frame) {
    let ctx = f.async_ctx;
    let resume_fn = if ctx != 0 { rd64(ctx + 8) } else { 0 };
    invoke_async_resume_throwing(resume_fn, ctx, 0, current_task(), CURRENT_EXECUTOR.with(|c| c.get()));
}
crate::swift_entry!(obuntu_deleted_async_method, body_deleted_async_method);

fn deleted_async_method_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_fn_ptr(crate::entry_addr!(obuntu_deleted_async_method), 64))
}

extern "C" fn body_task_cancel_method(f: &mut abi::Frame) {
    swift_task_cancel(f.arg(0));
}
crate::swift_entry!(obuntu_task_cancel_method, body_task_cancel_method);

extern "C" fn body_task_check_cancel(f: &mut abi::Frame) {
    if swift_task_isCancelled(0) {
        let wt = cancel_err_error_wt();
        let pair = errors::swift_allocError(t_cancel_err().1, wt, 0, 0);
        f.error = pair.error;
    }
}
crate::swift_entry!(obuntu_task_check_cancel, body_task_check_cancel);

fn cancel_err_error_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| stdlib::make_witness_table(stdlib::proto_error(), t_cancel_err().0, &[0, 0, 0, 0]))
}

pub fn alloc_cancellation_error() -> u64 {
    errors::swift_allocError(t_cancel_err().1, cancel_err_error_wt(), 0, 0).error
}

// ---------------------------------------------------------------- Swift Clocks & async sleep

#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

pub const CLOCK_MONOTONIC: i32 = 1;
pub const CLOCK_BOOTTIME: i32 = 7;
const ATTOS_PER_SEC: i128 = 1_000_000_000_000_000_000;
const ATTOS_PER_NS: i128 = 1_000_000_000;

pub fn clock_now_attos(clk_id: i32) -> i128 {
    extern "C" {
        fn clock_gettime(clk_id: i32, tp: *mut Timespec) -> i32;
    }
    let mut ts = Timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { clock_gettime(clk_id, &mut ts) };
    (ts.tv_sec as i128)
        .saturating_mul(ATTOS_PER_SEC)
        .saturating_add((ts.tv_nsec as i128).saturating_mul(ATTOS_PER_NS))
}

pub fn clock_res_attos(clk_id: i32) -> i128 {
    extern "C" {
        fn clock_getres(clk_id: i32, res: *mut Timespec) -> i32;
    }
    let mut ts = Timespec { tv_sec: 0, tv_nsec: 0 };
    if unsafe { clock_getres(clk_id, &mut ts) } == 0 && (ts.tv_sec > 0 || ts.tv_nsec > 0) {
        (ts.tv_sec as i128)
            .saturating_mul(ATTOS_PER_SEC)
            .saturating_add((ts.tv_nsec as i128).saturating_mul(ATTOS_PER_NS))
    } else {
        ATTOS_PER_NS
    }
}

pub(crate) fn resume_async_throwing(ctx: u64, err: u64) {
    let resume_fn = if ctx != 0 { rd64(ctx + 8) } else { 0 };
    invoke_async_resume_throwing(resume_fn, ctx, err, current_task(), CURRENT_EXECUTOR.with(|c| c.get()));
}

pub(crate) fn resume_async_with_vals(ctx: u64, gpr: [u64; 6], err: u64, task: u64, exec_id: u64) {
    let resume_fn = if ctx != 0 { rd64(ctx + 8) } else { 0 };
    if resume_fn == 0 {
        return;
    }
    let prev_task = CURRENT_TASK.with(|c| c.replace(task));
    let prev_exec = CURRENT_EXECUTOR.with(|c| c.replace(exec_id));
    let mut call = abi::SwiftCall {
        func: resume_fn,
        self_: err,
        error: err,
        async_ctx: ctx,
        gpr,
        ..Default::default()
    };
    abi::invoke(&mut call);
    CURRENT_EXECUTOR.with(|c| c.set(prev_exec));
    CURRENT_TASK.with(|c| c.set(prev_task));
}

pub(crate) fn current_task_and_exec() -> (u64, u64) {
    (current_task(), CURRENT_EXECUTOR.with(|c| c.get()))
}

fn invoke_async_resume_throwing(resume_fn: u64, async_ctx: u64, err: u64, task: u64, exec_id: u64) {
    if resume_fn == 0 {
        return;
    }
    let prev_task = CURRENT_TASK.with(|c| c.replace(task));
    let prev_exec = CURRENT_EXECUTOR.with(|c| c.replace(exec_id));
    // Swift throwing async resume functions carry the error in swiftself (x20/r13) as well as swifterror (x21/r12).
    let mut call = abi::SwiftCall {
        func: resume_fn,
        self_: err,
        error: err,
        async_ctx,
        ..Default::default()
    };
    abi::invoke(&mut call);
    CURRENT_EXECUTOR.with(|c| c.set(prev_exec));
    CURRENT_TASK.with(|c| c.set(prev_task));
}

fn dispatch_after_fn(delay_ns: u64, queue: u64, f: Box<dyn FnOnce() + Send + 'static>) {
    extern "C" fn trampoline(ctx: *mut c_void) {
        tsd::ensure();
        let b: Box<Box<dyn FnOnce() + Send + 'static>> = unsafe { Box::from_raw(ctx as *mut _) };
        b();
    }
    let dt: extern "C" fn(u64, i64) -> u64 =
        unsafe { std::mem::transmute(dispatch::resolve("_dispatch_time").unwrap()) };
    let when = dt(0, delay_ns.min(i64::MAX as u64) as i64);
    let boxed: Box<Box<dyn FnOnce() + Send + 'static>> = Box::new(f);
    let raw = Box::into_raw(boxed) as *mut c_void;
    let after_f: extern "C" fn(u64, u64, *mut c_void, extern "C" fn(*mut c_void)) =
        unsafe { std::mem::transmute(dispatch::resolve("_dispatch_after_f").unwrap()) };
    after_f(when, queue, raw, trampoline);
}

fn read_instant_attos(ptr: u64) -> i128 {
    if ptr < 0x1000 {
        return 0;
    }
    let lo = rd64(ptr);
    let hi = rd64(ptr + 8);
    ((hi as i128) << 64) | (lo as u128 as i128)
}

fn clock_sleep_impl(f: &mut abi::Frame, clk_id: i32) {
    let ctx = f.async_ctx;
    let resume_fn = if ctx != 0 { rd64(ctx + 8) } else { 0 };
    let task = current_task();
    let exec = CURRENT_EXECUTOR.with(|c| c.get());

    if swift_task_isCancelled(task) {
        let err = alloc_cancellation_error();
        invoke_async_resume_throwing(resume_fn, ctx, err, task, exec);
        return;
    }

    let deadline = read_instant_attos(f.arg(0));
    let now = clock_now_attos(clk_id);
    let rem = deadline.saturating_sub(now);
    if rem <= 0 {
        invoke_async_resume_throwing(resume_fn, ctx, 0, task, exec);
        return;
    }

    let delay_ns = ((rem + ATTOS_PER_NS - 1) / ATTOS_PER_NS).clamp(1, i64::MAX as i128) as u64;
    let target_queue = if exec == MAIN_EXECUTOR_ID {
        main_queue()
    } else if let Some(q) = actor_queue_of(exec) {
        q
    } else {
        global_queue()
    };
    dispatch_after_fn(
        delay_ns,
        target_queue,
        Box::new(move || {
            let err = if swift_task_isCancelled(task) { alloc_cancellation_error() } else { 0 };
            invoke_async_resume_throwing(resume_fn, ctx, err, task, exec);
        }),
    );
}

extern "C" fn body_continuous_clock_sleep(f: &mut abi::Frame) {
    clock_sleep_impl(f, CLOCK_BOOTTIME);
}
crate::swift_entry!(obuntu_continuous_clock_sleep, body_continuous_clock_sleep);

extern "C" fn body_suspending_clock_sleep(f: &mut abi::Frame) {
    clock_sleep_impl(f, CLOCK_MONOTONIC);
}
crate::swift_entry!(obuntu_suspending_clock_sleep, body_suspending_clock_sleep);

/// Protocol dispatch thunk for `Clock.sleep(until:tolerance:)`.
/// `f.arg(0)` = `*const Instant`, `f.arg(1)` = `*const Optional<Duration>`,
/// `f.arg(2)` = `Self` metadata, `f.arg(3)` = `Self: Clock` witness table.
extern "C" fn body_clock_proto_sleep(f: &mut abi::Frame) {
    let ty = f.arg(2);
    let wt = f.arg(3);
    if ty == stdlib::md_continuous_clock() {
        clock_sleep_impl(f, CLOCK_BOOTTIME);
        return;
    }
    if ty == stdlib::md_suspending_clock() {
        clock_sleep_impl(f, CLOCK_MONOTONIC);
        return;
    }
    // Custom Clock conformance: look up the `sleep` witness slot (slot 5) in `wt`.
    if wt >= 0x1000 {
        let afp = rd64(wt + 8 * (1 + 5));
        if afp >= 0x1000 {
            let target = abi::rel(afp);
            let func = if target != 0 { target } else { afp };
            let mut call = abi::SwiftCall {
                func,
                self_: f.self_,
                error: f.error,
                async_ctx: f.async_ctx,
                indirect: f.indirect,
                gpr: f.gpr,
                xmm: f.xmm,
                ..Default::default()
            };
            abi::invoke(&mut call);
            f.ret = call.ret;
            f.fret = call.fret;
            f.error = call.error;
            return;
        }
    }
    clock_sleep_impl(f, CLOCK_BOOTTIME);
}
crate::swift_entry!(obuntu_clock_proto_sleep, body_clock_proto_sleep);

pub(crate) fn make_async_fn_ptr(entry: u64, ctx_size: u32) -> u64 {
    let p = arena::alloc(16, 8);
    arena::set_rel(p, entry);
    wr32(p + 4, ctx_size);
    p
}

pub fn continuous_clock_sleep_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_fn_ptr(crate::entry_addr!(obuntu_continuous_clock_sleep), 64))
}

pub fn suspending_clock_sleep_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_fn_ptr(crate::entry_addr!(obuntu_suspending_clock_sleep), 64))
}

pub fn clock_proto_sleep_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_fn_ptr(crate::entry_addr!(obuntu_clock_proto_sleep), 64))
}

// ---------------------------------------------------------------- AsyncSequence wrappers
// Generic resilient structs (`AsyncMapSequence`, `AsyncFilterSequence`, `AsyncDropFirstSequence`,
// `AsyncCompactMapSequence`, `AsyncThrowingCompactMapSequence` and their `Iterator`s) are backed
// by a single-word ARC HeapObject (`VWT = metadata::builtins().native`):
//   +0  isa (async_seq_box_metadata)
//   +8  refcount
//   +16 payload_md (Base or Base.AsyncIterator metadata)
//   +24 aux0 (transform/isIncluded fn ptr, or count)
//   +32 aux1 (closure context, or 0)
//   +40 has_closure (1 if aux1 is retainable Swift closure context, else 0)
//   +48 payload_bytes (inline Base or Base.AsyncIterator value)

const ASYNC_BOX_HDR: usize = 48;

extern "C" fn body_async_box_destroy(f: &mut abi::Frame) {
    let obj = f.self_;
    if obj == 0 {
        return;
    }
    let payload_md = rd64(obj + 16);
    let ctx = rd64(obj + 32);
    let has_closure = rd64(obj + 40);
    let payload_sz = if payload_md != 0 { metadata::size_of(payload_md) } else { 0 };
    if payload_md != 0 && payload_sz > 0 {
        metadata::vwt_destroy(payload_md, obj + ASYNC_BOX_HDR as u64);
    }
    if has_closure != 0 && ctx != 0 {
        heap::swift_release(ctx);
    }
    heap::swift_deallocObject(obj, ASYNC_BOX_HDR + payload_sz, 7);
}
crate::swift_entry!(obuntu_async_box_destroy, body_async_box_destroy);

fn async_box_metadata() -> u64 {
    static M: OnceLock<u64> = OnceLock::new();
    *M.get_or_init(|| {
        let full = arena::alloc(16 + 32, 16);
        wr64(full, crate::entry_addr!(obuntu_async_box_destroy));
        wr64(full + 8, metadata::builtins().native);
        let md = full + 16;
        wr64(md, metadata::K_HEAP_LOCAL);
        md
    })
}

fn alloc_async_box(
    payload_md: u64,
    src_payload: u64,
    take: bool,
    aux0: u64,
    aux1: u64,
    has_closure: bool,
) -> u64 {
    let payload_sz = if payload_md != 0 { metadata::size_of(payload_md) } else { 0 };
    let obj = heap::swift_allocObject(async_box_metadata(), ASYNC_BOX_HDR + payload_sz, 7);
    wr64(obj + 16, payload_md);
    wr64(obj + 24, aux0);
    wr64(obj + 32, aux1);
    wr64(obj + 40, has_closure as u64);
    if payload_md != 0 && payload_sz > 0 && src_payload >= 0x1000 {
        if take {
            metadata::vwt_init_with_take(payload_md, obj + ASYNC_BOX_HDR as u64, src_payload);
        } else {
            metadata::vwt_init_with_copy(payload_md, obj + ASYNC_BOX_HDR as u64, src_payload);
        }
    }
    obj
}

fn resolve_base_async_iterator_md(base_md: u64, base_wt: u64) -> u64 {
    let proto = proto_async_sequence();
    let req_base = desc::protocol_requirements_base(proto);
    let assoc = super::protocols::requirement("_$s13AsyncIteratorSciTl").unwrap_or(0);
    super::conformance::swift_getAssociatedTypeWitness(0, base_wt, base_md, req_base, assoc).value
}

fn resolve_base_async_element_md(base_md: u64, base_wt: u64) -> u64 {
    let proto = proto_async_sequence();
    let req_base = desc::protocol_requirements_base(proto);
    let assoc = super::protocols::requirement("_$s7ElementSciTl").unwrap_or(0);
    super::conformance::swift_getAssociatedTypeWitness(0, base_wt, base_md, req_base, assoc).value
}

// Generic descriptors for Async*Sequence and their Iterators
fn desc_async_map_seq() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("Swift", "AsyncMapSequence", false, 2, metadata::builtins().native, 0))
}
fn desc_async_map_iter() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("Swift", "AsyncMapSequence.Iterator", false, 2, metadata::builtins().native, 0))
}
fn desc_async_filter_seq() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("Swift", "AsyncFilterSequence", false, 1, metadata::builtins().native, 0))
}
fn desc_async_filter_iter() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("Swift", "AsyncFilterSequence.Iterator", false, 1, metadata::builtins().native, 0))
}
fn desc_async_drop_first_seq() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("Swift", "AsyncDropFirstSequence", false, 1, metadata::builtins().native, 0))
}
fn desc_async_drop_first_iter() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("Swift", "AsyncDropFirstSequence.Iterator", false, 1, metadata::builtins().native, 0))
}
fn desc_async_compact_map_seq() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("Swift", "AsyncCompactMapSequence", false, 2, metadata::builtins().native, 0))
}
fn desc_async_compact_map_iter() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("Swift", "AsyncCompactMapSequence.Iterator", false, 2, metadata::builtins().native, 0))
}
fn desc_async_throwing_compact_map_seq() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        stdlib::make_generic_value_desc("Swift", "AsyncThrowingCompactMapSequence", false, 2, metadata::builtins().native, 0)
    })
}
fn desc_async_throwing_compact_map_iter() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        stdlib::make_generic_value_desc("Swift", "AsyncThrowingCompactMapSequence.Iterator", false, 2, metadata::builtins().native, 0)
    })
}

extern "C" fn ma_async_generic1<const TAG: u8>(req: u64, base: u64) -> metadata::MetadataResponse {
    let d = match TAG {
        0 => desc_async_filter_seq(),
        1 => desc_async_filter_iter(),
        2 => desc_async_drop_first_seq(),
        3 => desc_async_drop_first_iter(),
        _ => return metadata::MetadataResponse { value: 0, state: metadata::STATE_COMPLETE },
    };
    let args = [base];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, d)
}

extern "C" fn ma_async_generic2<const TAG: u8>(req: u64, base: u64, elem: u64) -> metadata::MetadataResponse {
    let d = match TAG {
        0 => desc_async_map_seq(),
        1 => desc_async_map_iter(),
        2 => desc_async_compact_map_seq(),
        3 => desc_async_compact_map_iter(),
        4 => desc_async_throwing_compact_map_seq(),
        5 => desc_async_throwing_compact_map_iter(),
        _ => return metadata::MetadataResponse { value: 0, state: metadata::STATE_COMPLETE },
    };
    let args = [base, elem];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, d)
}

// Initializers & property accessors
// `init(_ base: Base, transform/isIncluded: (Element) async -> R)` where Base is 2-param generic (arg3=Base, arg4=R, arg5=Base:Sci)
extern "C" fn body_async_seq2_init(f: &mut abi::Frame) {
    let base_ptr = f.arg(0);
    let fn_ptr = f.arg(1);
    let ctx_ptr = f.arg(2);
    let base_md = f.arg(3);
    let obj = alloc_async_box(base_md, base_ptr, true, fn_ptr, ctx_ptr, true);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, obj);
    }
}
crate::swift_entry!(obuntu_async_seq2_init, body_async_seq2_init);

// `AsyncSequence.map` / `AsyncSequence.compactMap` extension:
// f.self_ = *const Base (borrowed), f.arg(0) = fn, f.arg(1) = ctx, f.arg(2) = Base md
extern "C" fn body_async_seq_ext_map(f: &mut abi::Frame) {
    let fn_ptr = f.arg(0);
    let ctx_ptr = f.arg(1);
    let base_md = f.arg(2);
    let obj = alloc_async_box(base_md, f.self_, false, fn_ptr, ctx_ptr, true);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, obj);
    }
}
crate::swift_entry!(obuntu_async_seq_ext_map, body_async_seq_ext_map);

// `Iterator.init(_ baseIterator: Base.AsyncIterator, transform: fn, ctx)` for 2-param generic (arg3=Base, arg4=R, arg5=Base:Sci)
extern "C" fn body_async_iter2_init(f: &mut abi::Frame) {
    let iter_ptr = f.arg(0);
    let fn_ptr = f.arg(1);
    let ctx_ptr = f.arg(2);
    let base_md = f.arg(3);
    let base_wt = f.arg(5);
    let iter_md = resolve_base_async_iterator_md(base_md, base_wt);
    let obj = alloc_async_box(iter_md, iter_ptr, true, fn_ptr, ctx_ptr, true);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, obj);
    }
}
crate::swift_entry!(obuntu_async_iter2_init, body_async_iter2_init);

// `AsyncFilterSequence.init(_ base: Base, isIncluded: fn, ctx)` (1-param generic: arg3=Base, arg4=Base:Sci)
extern "C" fn body_async_filter_init(f: &mut abi::Frame) {
    let base_ptr = f.arg(0);
    let fn_ptr = f.arg(1);
    let ctx_ptr = f.arg(2);
    let base_md = f.arg(3);
    let obj = alloc_async_box(base_md, base_ptr, true, fn_ptr, ctx_ptr, true);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, obj);
    }
}
crate::swift_entry!(obuntu_async_filter_init, body_async_filter_init);

// `AsyncFilterSequence.Iterator.init(_ baseIterator:, isIncluded:)` (arg3=Base, arg4=Base:Sci)
extern "C" fn body_async_filter_iter_init(f: &mut abi::Frame) {
    let iter_ptr = f.arg(0);
    let fn_ptr = f.arg(1);
    let ctx_ptr = f.arg(2);
    let base_md = f.arg(3);
    let base_wt = f.arg(4);
    let iter_md = resolve_base_async_iterator_md(base_md, base_wt);
    let obj = alloc_async_box(iter_md, iter_ptr, true, fn_ptr, ctx_ptr, true);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, obj);
    }
}
crate::swift_entry!(obuntu_async_filter_iter_init, body_async_filter_iter_init);

// `AsyncDropFirstSequence.init(_ base: Base, dropping count: Int)` (arg0=&base, arg1=count, arg2=Base md, arg3=Base:Sci)
extern "C" fn body_async_drop_first_init(f: &mut abi::Frame) {
    let base_ptr = f.arg(0);
    let count = f.arg(1);
    let base_md = f.arg(2);
    let obj = alloc_async_box(base_md, base_ptr, true, count, 0, false);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, obj);
    }
}
crate::swift_entry!(obuntu_async_drop_first_init, body_async_drop_first_init);

// `AsyncDropFirstSequence.Iterator.init(_ baseIterator:, count: Int)` (arg0=&iter, arg1=count, arg2=Base md, arg3=Base:Sci)
extern "C" fn body_async_drop_first_iter_init(f: &mut abi::Frame) {
    let iter_ptr = f.arg(0);
    let count = f.arg(1);
    let base_md = f.arg(2);
    let base_wt = f.arg(3);
    let iter_md = resolve_base_async_iterator_md(base_md, base_wt);
    let obj = alloc_async_box(iter_md, iter_ptr, true, count, 0, false);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, obj);
    }
}
crate::swift_entry!(obuntu_async_drop_first_iter_init, body_async_drop_first_iter_init);

// Shared `base` getter (`f.self_` = *const Self, `f.indirect` = *mut Base)
extern "C" fn body_async_box_base_get(f: &mut abi::Frame) {
    if f.self_ < 0x1000 || f.indirect < 0x1000 {
        return;
    }
    let obj = rd64(f.self_);
    if obj < 0x1000 {
        return;
    }
    let payload_md = rd64(obj + 16);
    if payload_md != 0 && metadata::size_of(payload_md) > 0 {
        metadata::vwt_init_with_copy(payload_md, f.indirect, obj + ASYNC_BOX_HDR as u64);
    }
}
crate::swift_entry!(obuntu_async_box_base_get, body_async_box_base_get);

// Shared closure getter (`transform` / `isIncluded`): returns owned (fn_ptr, retained ctx_ptr)
extern "C" fn body_async_box_closure_get(f: &mut abi::Frame) {
    let obj = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    if obj < 0x1000 {
        f.ret2(0, 0);
        return;
    }
    let fn_ptr = rd64(obj + 24);
    let ctx_ptr = rd64(obj + 32);
    if ctx_ptr != 0 {
        heap::swift_retain(ctx_ptr);
    }
    f.ret2(fn_ptr, ctx_ptr);
}
crate::swift_entry!(obuntu_async_box_closure_get, body_async_box_closure_get);

// Shared `count` getter/setter for AsyncDropFirstSequence & Iterator
extern "C" fn body_async_box_count_get(f: &mut abi::Frame) {
    let obj = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    f.ret1(if obj >= 0x1000 { rd64(obj + 24) } else { 0 });
}
crate::swift_entry!(obuntu_async_box_count_get, body_async_box_count_get);

extern "C" fn body_async_box_count_set(f: &mut abi::Frame) {
    if f.self_ < 0x1000 {
        return;
    }
    let mut obj = rd64(f.self_);
    if obj < 0x1000 {
        return;
    }
    if !heap::swift_isUniquelyReferenced_nonNull_native(obj) {
        let payload_md = rd64(obj + 16);
        let new_obj = alloc_async_box(payload_md, obj + ASYNC_BOX_HDR as u64, false, f.arg(0), 0, false);
        wr64(f.self_, new_obj);
        heap::swift_release(obj);
        obj = new_obj;
    }
    wr64(obj + 24, f.arg(0));
}
crate::swift_entry!(obuntu_async_box_count_set, body_async_box_count_set);

// No-op modify coroutine continuation: `resume(coro_buf, is_abort)`
extern "C" fn body_coro_noop_resume(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_coro_noop_resume, body_coro_noop_resume);

// `Iterator.baseIterator.modify` (`vM` coroutine): ensures uniqueness (CoW) and yields pointer to
// inline `Base.AsyncIterator` storage inside the HeapObject.
extern "C" fn body_async_box_base_iter_modify(f: &mut abi::Frame) {
    if f.self_ < 0x1000 {
        f.ret2(crate::entry_addr!(obuntu_coro_noop_resume), 0);
        return;
    }
    let mut obj = rd64(f.self_);
    if obj < 0x1000 {
        f.ret2(crate::entry_addr!(obuntu_coro_noop_resume), 0);
        return;
    }
    if !heap::swift_isUniquelyReferenced_nonNull_native(obj) {
        let payload_md = rd64(obj + 16);
        let aux0 = rd64(obj + 24);
        let aux1 = rd64(obj + 32);
        let has_closure = rd64(obj + 40) != 0;
        if has_closure && aux1 != 0 {
            heap::swift_retain(aux1);
        }
        let new_obj = alloc_async_box(payload_md, obj + ASYNC_BOX_HDR as u64, false, aux0, aux1, has_closure);
        wr64(f.self_, new_obj);
        heap::swift_release(obj);
        obj = new_obj;
    }
    f.ret2(crate::entry_addr!(obuntu_coro_noop_resume), obj + ASYNC_BOX_HDR as u64);
}
crate::swift_entry!(obuntu_async_box_base_iter_modify, body_async_box_base_iter_modify);

// Generic witness table constructor helper with `HasGenericWitnessTable` + instantiator
pub(crate) fn make_generic_conformance_desc(
    proto: u64,
    type_desc: u64,
    instantiator: extern "C" fn(u64, u64, u64),
) -> u64 {
    let nreq = desc::protocol_num_requirements(proto) as u16;
    let wt_words = 1 + nreq;
    let pattern = arena::alloc(wt_words as usize * 8, 8);
    // ProtocolConformanceDescriptor (16 bytes) + GenericWitnessTable (12 bytes) = 28 bytes
    let cd = arena::alloc(32, 8);
    arena::set_rel_indirect(cd, proto);
    arena::set_rel(cd + 4, type_desc);
    arena::set_rel(cd + 8, pattern);
    wr32(cd + 12, 1 << 17); // HasGenericWitnessTable
    abi::wr16(cd + 16, wt_words);
    abi::wr16(cd + 18, 1); // RequiresInstantiation = bit 0
    arena::set_rel(cd + 20, instantiator as *const () as u64);
    arena::set_rel(cd + 24, 0);
    super::sections::register_conformance_descriptor(cd);
    cd
}

extern "C" fn body_async_dispatch_resume(f: &mut abi::Frame) {
    let sub_ctx = f.async_ctx;
    let err = f.error;
    if sub_ctx == 0 {
        return;
    }
    let parent_ctx = rd64(sub_ctx);
    swift_task_dealloc(sub_ctx);
    let parent_resume = if parent_ctx != 0 { rd64(parent_ctx + 8) } else { 0 };
    invoke_async_resume_throwing(
        parent_resume,
        parent_ctx,
        err,
        current_task(),
        CURRENT_EXECUTOR.with(|c| c.get()),
    );
}
crate::swift_entry!(obuntu_async_dispatch_resume, body_async_dispatch_resume);

fn async_iter_store_nil(wt: u64, self_md: u64, out: u64) {
    if out < 0x1000 {
        return;
    }
    let mut elem_md = if wt >= 0x1000 { rd64(wt + 8) } else { 0 };
    if (elem_md & 1) != 0 && self_md >= 0x1000 {
        let base = desc::protocol_requirements_base(proto_async_iterator());
        elem_md = super::conformance::swift_getAssociatedTypeWitness(0, wt, self_md, base, base).value;
    }
    if elem_md >= 0x1000 && (elem_md & 1) == 0 {
        metadata::vwt_store_tag_sp(elem_md, out, 1, 1);
    } else {
        if std::env::var_os("OBUNTU_MAC_SWIFT_GUARD").is_some() {
            eprintln!(
                "!!! async_iter_store_nil: elem_md={elem_md:#x} wt={wt:#x} self_md={self_md:#x} ({}) out={out:#x} !!!",
                if self_md >= 0x1000 { generic::type_name(self_md, true) } else { "0".into() }
            );
        }
        abi::wr8(out, 1);
    }
}

// Generic `AsyncIteratorProtocol.next()` dispatch thunk (`_$sScI4next7ElementQzSgyYaKFTj` / `Tu`)
extern "C" fn body_async_iter_proto_next(f: &mut abi::Frame) {
    let proto = proto_async_iterator();
    let self_entry = crate::entry_addr!(obuntu_async_iter_proto_next);
    let mut wt = 0u64;
    let mut self_md = 0u64;
    let mut wt_idx = 0usize;
    for i in 1..6 {
        let cand = f.arg(i);
        if super::protocols::is_witness_table_for(cand, proto) {
            wt = cand;
            wt_idx = i;
            self_md = f.arg(i - 1);
            break;
        }
    }
    // Under swifttailcc, async indirect return slots are passed in arg(0) (x0/rdi),
    // while `f.indirect` (x8/rax) is a scratch register that often still holds the async context.
    let ctx = f.async_ctx;
    let out = if wt_idx >= 2 && f.arg(0) >= 0x1000 {
        f.arg(0)
    } else if f.indirect >= 0x1000 && f.indirect != ctx && (ctx == 0 || f.indirect != rd64(ctx)) {
        f.indirect
    } else {
        0
    };
    if wt != 0 {
        // Slot 3 is `next() async throws -> Element?`, slot 4 is `next(isolation:)`
        let mut afp = rd64(wt + 8 * (1 + 3));
        if afp == 0 {
            afp = rd64(wt + 8 * (1 + 4));
        }
        if afp >= 0x1000 {
            let target = abi::rel(afp);
            let func = if target != 0 { target } else { afp };
            if func != 0 && func != self_entry {
                let expected_sz = if target != 0 {
                    (abi::rd32(afp + 4) as usize).clamp(64, 1 << 20)
                } else {
                    64
                };
                let sub_ctx = swift_task_alloc(expected_sz);
                wr64(sub_ctx, f.async_ctx);
                wr64(sub_ctx + 8, crate::entry_addr!(obuntu_async_dispatch_resume));
                let mut call = abi::SwiftCall {
                    func,
                    self_: f.self_,
                    error: f.error,
                    async_ctx: sub_ctx,
                    indirect: f.indirect,
                    gpr: f.gpr,
                    xmm: f.xmm,
                    ..Default::default()
                };
                abi::invoke(&mut call);
                f.ret = call.ret;
                f.fret = call.fret;
                f.error = call.error;
                return;
            }
        }
        // No distinct witness impl: store nil (tag 1) for Optional<Element> and resume cleanly.
        async_iter_store_nil(wt, self_md, out);
    }
    let ctx = f.async_ctx;
    let resume_fn = if ctx != 0 { rd64(ctx + 8) } else { 0 };
    invoke_async_resume_throwing(resume_fn, ctx, 0, current_task(), CURRENT_EXECUTOR.with(|c| c.get()));
}
crate::swift_entry!(obuntu_async_iter_proto_next, body_async_iter_proto_next);

fn async_iter_proto_next_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_fn_ptr(crate::entry_addr!(obuntu_async_iter_proto_next), 64))
}

// Concrete witness `next()` for `AsyncMap/Filter/DropFirst/CompactMapSequence.Iterator` when
// dispatched dynamically via `AsyncIteratorProtocol`. Never recurses back to `obuntu_async_iter_proto_next`.
extern "C" fn body_async_wrapper_iter_next(f: &mut abi::Frame) {
    let ctx = f.async_ctx;
    let resume_fn = if ctx != 0 { rd64(ctx + 8) } else { 0 };
    let task = current_task();
    let exec = CURRENT_EXECUTOR.with(|c| c.get());
    let proto = proto_async_iterator();
    let mut wt = 0u64;
    let mut self_md = 0u64;
    let mut wt_idx = 0usize;
    for i in 1..6 {
        let cand = f.arg(i);
        if super::protocols::is_witness_table_for(cand, proto) {
            wt = cand;
            wt_idx = i;
            self_md = f.arg(i - 1);
            break;
        }
    }
    // Under swifttailcc, async indirect return slots are passed in arg(0) (x0/rdi),
    // never `f.indirect` (x8/rax, which may still hold `parent_ctx`).
    let out = if wt_idx >= 2 && f.arg(0) >= 0x1000 {
        f.arg(0)
    } else if f.indirect >= 0x1000 && f.indirect != ctx && (ctx == 0 || f.indirect != rd64(ctx)) {
        f.indirect
    } else {
        0
    };
    async_iter_store_nil(wt, self_md, out);
    invoke_async_resume_throwing(resume_fn, ctx, 0, task, exec);
}
crate::swift_entry!(obuntu_async_wrapper_iter_next, body_async_wrapper_iter_next);

fn async_wrapper_iter_next_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_fn_ptr(crate::entry_addr!(obuntu_async_wrapper_iter_next), 64))
}

extern "C" fn body_async_wrapper_make_iter(f: &mut abi::Frame) {
    // Generic makeAsyncIterator() witness on AsyncMap/Filter/DropFirst/CompactMapSequence:
    // invokes Base.makeAsyncIterator() via Base: AsyncSequence witness table, then wraps in Iterator box.
    if f.self_ < 0x1000 || f.indirect < 0x1000 {
        return;
    }
    let obj = rd64(f.self_);
    if obj < 0x1000 {
        return;
    }
    let base_md = rd64(obj + 16);
    let aux0 = rd64(obj + 24);
    let aux1 = rd64(obj + 32);
    let has_closure = rd64(obj + 40) != 0;
    let base_wt = super::conformance::swift_conformsToProtocol(base_md, proto_async_sequence());
    let iter_md = if base_wt != 0 { resolve_base_async_iterator_md(base_md, base_wt) } else { 0 };
    let iter_sz = if iter_md != 0 { metadata::size_of(iter_md) } else { 0 };
    let mut tmp = vec![0u8; iter_sz.max(16)];
    if base_wt != 0 {
        let make_fn = rd64(base_wt + 8 * (1 + 4)); // slot 4 = makeAsyncIterator
        if make_fn != 0 {
            let mut call = abi::SwiftCall {
                func: make_fn,
                self_: obj + ASYNC_BOX_HDR as u64,
                indirect: tmp.as_mut_ptr() as u64,
                ..Default::default()
            };
            call.gpr[0] = base_md;
            call.gpr[1] = base_wt;
            abi::invoke(&mut call);
        }
    }
    if has_closure && aux1 != 0 {
        heap::swift_retain(aux1);
    }
    let iter_obj = alloc_async_box(iter_md, tmp.as_ptr() as u64, true, aux0, aux1, has_closure);
    wr64(f.indirect, iter_obj);
}
crate::swift_entry!(obuntu_async_wrapper_make_iter, body_async_wrapper_make_iter);

extern "C" fn instantiate_async_seq2_wt<const ITER_TAG: u8>(wt: u64, ty: u64, _inst_args: u64) {
    let ga = generic::generic_args_ptr(ty);
    let base_md = if ga != 0 { rd64(ga) } else { 0 };
    let elem_md = if ga != 0 { rd64(ga + 8) } else { 0 };
    let iter_md = ma_async_generic2::<ITER_TAG>(0, base_md, elem_md).value;
    let iter_cd = match ITER_TAG {
        1 => cd_async_map_iter_sci(),
        3 => cd_async_compact_map_iter_sci(),
        _ => cd_async_throwing_compact_map_iter_sci(),
    };
    let iter_wt = super::conformance::swift_getWitnessTable(iter_cd, iter_md, 0);
    wr64(wt + 8 * 1, elem_md);
    wr64(wt + 8 * 2, stdlib::md_never());
    wr64(wt + 8 * 3, iter_md);
    wr64(wt + 8 * 4, iter_wt);
    wr64(wt + 8 * 5, crate::entry_addr!(obuntu_async_wrapper_make_iter));
}

extern "C" fn instantiate_async_iter2_wt(wt: u64, ty: u64, _inst_args: u64) {
    let ga = generic::generic_args_ptr(ty);
    let elem_md = if ga != 0 { rd64(ga + 8) } else { 0 };
    wr64(wt + 8 * 1, elem_md);
    wr64(wt + 8 * 2, stdlib::md_never());
    wr64(wt + 8 * 3, stdlib::never_error_wt());
    wr64(wt + 8 * 4, async_wrapper_iter_next_tu());
    wr64(wt + 8 * 5, async_wrapper_iter_next_tu());
}

extern "C" fn instantiate_async_seq1_wt<const ITER_TAG: u8>(wt: u64, ty: u64, _inst_args: u64) {
    let ga = generic::generic_args_ptr(ty);
    let base_md = if ga != 0 { rd64(ga) } else { 0 };
    let base_wt = super::conformance::swift_conformsToProtocol(base_md, proto_async_sequence());
    let elem_md = if base_wt != 0 { resolve_base_async_element_md(base_md, base_wt) } else { 0 };
    let iter_md = ma_async_generic1::<ITER_TAG>(0, base_md).value;
    let iter_cd = match ITER_TAG {
        1 => cd_async_filter_iter_sci(),
        _ => cd_async_drop_first_iter_sci(),
    };
    let iter_wt = super::conformance::swift_getWitnessTable(iter_cd, iter_md, 0);
    wr64(wt + 8 * 1, elem_md);
    wr64(wt + 8 * 2, stdlib::md_never());
    wr64(wt + 8 * 3, iter_md);
    wr64(wt + 8 * 4, iter_wt);
    wr64(wt + 8 * 5, crate::entry_addr!(obuntu_async_wrapper_make_iter));
}

extern "C" fn instantiate_async_iter1_wt(wt: u64, ty: u64, _inst_args: u64) {
    let ga = generic::generic_args_ptr(ty);
    let base_md = if ga != 0 { rd64(ga) } else { 0 };
    let base_wt = super::conformance::swift_conformsToProtocol(base_md, proto_async_sequence());
    let elem_md = if base_wt != 0 { resolve_base_async_element_md(base_md, base_wt) } else { 0 };
    wr64(wt + 8 * 1, elem_md);
    wr64(wt + 8 * 2, stdlib::md_never());
    wr64(wt + 8 * 3, stdlib::never_error_wt());
    wr64(wt + 8 * 4, async_wrapper_iter_next_tu());
    wr64(wt + 8 * 5, async_wrapper_iter_next_tu());
}

fn cd_async_map_seq_sci() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_generic_conformance_desc(proto_async_sequence(), desc_async_map_seq(), instantiate_async_seq2_wt::<1>))
}
fn cd_async_map_iter_sci() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_generic_conformance_desc(proto_async_iterator(), desc_async_map_iter(), instantiate_async_iter2_wt))
}
fn cd_async_filter_seq_sci() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_generic_conformance_desc(proto_async_sequence(), desc_async_filter_seq(), instantiate_async_seq1_wt::<1>))
}
fn cd_async_filter_iter_sci() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_generic_conformance_desc(proto_async_iterator(), desc_async_filter_iter(), instantiate_async_iter1_wt))
}
fn cd_async_drop_first_seq_sci() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_generic_conformance_desc(proto_async_sequence(), desc_async_drop_first_seq(), instantiate_async_seq1_wt::<3>))
}
fn cd_async_drop_first_iter_sci() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_generic_conformance_desc(proto_async_iterator(), desc_async_drop_first_iter(), instantiate_async_iter1_wt))
}
fn cd_async_compact_map_seq_sci() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_generic_conformance_desc(proto_async_sequence(), desc_async_compact_map_seq(), instantiate_async_seq2_wt::<3>))
}
fn cd_async_compact_map_iter_sci() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_generic_conformance_desc(proto_async_iterator(), desc_async_compact_map_iter(), instantiate_async_iter2_wt))
}
fn cd_async_throwing_compact_map_seq_sci() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        make_generic_conformance_desc(proto_async_sequence(), desc_async_throwing_compact_map_seq(), instantiate_async_seq2_wt::<5>)
    })
}
fn cd_async_throwing_compact_map_iter_sci() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        make_generic_conformance_desc(proto_async_iterator(), desc_async_throwing_compact_map_iter(), instantiate_async_iter2_wt)
    })
}

fn desc_task_group_iter() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("_Concurrency", "TaskGroup.Iterator", false, 1, metadata::builtins().native, 0))
}
fn desc_throwing_task_group_iter() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        stdlib::make_generic_value_desc("_Concurrency", "ThrowingTaskGroup.Iterator", false, 2, metadata::builtins().native, 0)
    })
}

extern "C" fn instantiate_async_stream_sci_wt(wt: u64, ty: u64, _inst_args: u64) {
    let ga = generic::generic_args_ptr(ty);
    let elem_md = if ga != 0 { rd64(ga) } else { metadata::empty_tuple() };
    let a = [elem_md];
    let iter_md = generic::swift_getGenericMetadata(0, a.as_ptr() as u64, desc_async_stream_iter()).value;
    let iter_wt = super::conformance::swift_getWitnessTable(cd_async_stream_iter_sci(), iter_md, 0);
    wr64(wt + 8 * 1, elem_md);
    wr64(wt + 8 * 2, stdlib::md_never());
    wr64(wt + 8 * 3, iter_md);
    wr64(wt + 8 * 4, iter_wt);
    wr64(wt + 8 * 5, crate::entry_addr!(obuntu_async_stream_make_iter));
}
extern "C" fn instantiate_async_stream_iter_sci_wt(wt: u64, ty: u64, _inst_args: u64) {
    let ga = generic::generic_args_ptr(ty);
    let elem_md = if ga != 0 { rd64(ga) } else { metadata::empty_tuple() };
    wr64(wt + 8 * 1, elem_md);
    wr64(wt + 8 * 2, stdlib::md_never());
    wr64(wt + 8 * 3, stdlib::never_error_wt());
    wr64(wt + 8 * 4, async_stream_iter_next_tu());
    wr64(wt + 8 * 5, async_stream_iter_next_tu());
}
extern "C" fn instantiate_async_throwing_stream_sci_wt(wt: u64, ty: u64, _inst_args: u64) {
    let ga = generic::generic_args_ptr(ty);
    let elem_md = if ga != 0 { rd64(ga) } else { metadata::empty_tuple() };
    let err_md = if ga != 0 { rd64(ga + 8) } else { stdlib::md_never() };
    let a = [elem_md];
    let iter_md = generic::swift_getGenericMetadata(0, a.as_ptr() as u64, desc_async_stream_iter()).value;
    let iter_wt = super::conformance::swift_getWitnessTable(cd_async_throwing_stream_iter_sci(), iter_md, 0);
    wr64(wt + 8 * 1, elem_md);
    wr64(wt + 8 * 2, err_md);
    wr64(wt + 8 * 3, iter_md);
    wr64(wt + 8 * 4, iter_wt);
    wr64(wt + 8 * 5, crate::entry_addr!(obuntu_async_stream_make_iter));
}
extern "C" fn instantiate_task_group_sci_wt(wt: u64, ty: u64, _inst_args: u64) {
    let ga = generic::generic_args_ptr(ty);
    let elem_md = if ga != 0 { rd64(ga) } else { metadata::empty_tuple() };
    let a = [elem_md];
    let iter_md = generic::swift_getGenericMetadata(0, a.as_ptr() as u64, desc_task_group_iter()).value;
    let iter_wt = super::conformance::swift_getWitnessTable(cd_task_group_iter_sci(), iter_md, 0);
    wr64(wt + 8 * 1, elem_md);
    wr64(wt + 8 * 2, stdlib::md_never());
    wr64(wt + 8 * 3, iter_md);
    wr64(wt + 8 * 4, iter_wt);
    wr64(wt + 8 * 5, crate::entry_addr!(obuntu_tg_make_iter));
}
extern "C" fn instantiate_task_group_iter_sci_wt(wt: u64, ty: u64, _inst_args: u64) {
    let ga = generic::generic_args_ptr(ty);
    let elem_md = if ga != 0 { rd64(ga) } else { metadata::empty_tuple() };
    wr64(wt + 8 * 1, elem_md);
    wr64(wt + 8 * 2, stdlib::md_never());
    wr64(wt + 8 * 3, stdlib::never_error_wt());
    wr64(wt + 8 * 4, tg_iter_next_tu());
    wr64(wt + 8 * 5, tg_iter_next_tu());
}
extern "C" fn instantiate_throwing_task_group_sci_wt(wt: u64, ty: u64, _inst_args: u64) {
    let ga = generic::generic_args_ptr(ty);
    let elem_md = if ga != 0 { rd64(ga) } else { metadata::empty_tuple() };
    let err_md = if ga != 0 { rd64(ga + 8) } else { stdlib::md_never() };
    let a = [elem_md, err_md];
    let iter_md = generic::swift_getGenericMetadata(0, a.as_ptr() as u64, desc_throwing_task_group_iter()).value;
    let iter_wt = super::conformance::swift_getWitnessTable(cd_throwing_task_group_iter_sci(), iter_md, 0);
    wr64(wt + 8 * 1, elem_md);
    wr64(wt + 8 * 2, err_md);
    wr64(wt + 8 * 3, iter_md);
    wr64(wt + 8 * 4, iter_wt);
    wr64(wt + 8 * 5, crate::entry_addr!(obuntu_tg_make_iter));
}

fn cd_async_stream_sci() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_generic_conformance_desc(proto_async_sequence(), desc_async_stream(), instantiate_async_stream_sci_wt))
}
fn cd_async_stream_iter_sci() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_generic_conformance_desc(proto_async_iterator(), desc_async_stream_iter(), instantiate_async_stream_iter_sci_wt))
}
fn cd_async_throwing_stream_sci() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        make_generic_conformance_desc(proto_async_sequence(), desc_async_throwing_stream(), instantiate_async_throwing_stream_sci_wt)
    })
}
fn cd_async_throwing_stream_iter_sci() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_generic_conformance_desc(proto_async_iterator(), desc_async_stream_iter(), instantiate_async_stream_iter_sci_wt))
}
fn cd_task_group_sci() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_generic_conformance_desc(proto_async_sequence(), desc_task_group(), instantiate_task_group_sci_wt))
}
fn cd_task_group_iter_sci() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_generic_conformance_desc(proto_async_iterator(), desc_task_group_iter(), instantiate_task_group_iter_sci_wt))
}
fn cd_throwing_task_group_sci() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        make_generic_conformance_desc(proto_async_sequence(), desc_throwing_task_group(), instantiate_throwing_task_group_sci_wt)
    })
}
fn cd_throwing_task_group_iter_sci() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        make_generic_conformance_desc(proto_async_iterator(), desc_throwing_task_group_iter(), instantiate_task_group_iter_sci_wt)
    })
}

fn main_actor_actor_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        stdlib::make_witness_table(proto_actor(), t_main_actor().0, &[crate::entry_addr!(obuntu_actor_unowned_exec)])
    })
}

extern "C" fn ma_concurrency<const TAG: u8>(_req: u64) -> metadata::MetadataResponse {
    let v = match TAG {
        0 => t_task_priority().1,
        1 => t_main_actor().1,
        2 => t_cancel_err().1,
        _ => 0,
    };
    metadata::MetadataResponse { value: v, state: metadata::STATE_COMPLETE }
}

extern "C" fn ma_generic1<const TAG: u8>(req: u64, t: u64) -> metadata::MetadataResponse {
    let d = match TAG {
        0 => desc_async_stream(),
        1 => desc_async_stream_cont(),
        2 => desc_async_stream_buf(),
        3 => desc_async_stream_iter(),
        4 => desc_async_stream_yield_res(),
        _ => return metadata::MetadataResponse { value: 0, state: metadata::STATE_COMPLETE },
    };
    let args = [t];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, d)
}

extern "C" fn ma_checked_cont(req: u64, t: u64, e: u64) -> metadata::MetadataResponse {
    let args = [t, e];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, desc_checked_cont())
}

extern "C" fn swift_job_run_c(job: u64, exec_id: u64, _exec_witness: u64) {
    if job != 0 {
        run_job_object(job, exec_id);
    }
}

extern "C" fn swift_task_async_main_drain_queue() -> ! {
    // Drain main dispatch queue forever (like swift_task_asyncMainDrainQueue -> dispatch_main).
    loop {
        crate::frameworks::dispatch::drain_main_queue();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

extern "C" fn swift_task_deinit_on_executor(obj: u64, work: u64, _exec_id: u64, _exec_witness: u64, _flags: usize) {
    if obj != 0 && work != 0 {
        let f: extern "C" fn(u64) = unsafe { std::mem::transmute(crate::rosetta::bridge::ensure_host_callable(work)) };
        f(obj);
    }
}

extern "C" fn body_async_seq_first_where(f: &mut abi::Frame) {
    // AsyncSequence.first(where:) -> Element? : write nil (no matching element) and resume
    let out = f.arg(0);
    let ctx = f.async_ctx;
    if out >= 0x1000 {
        // Optional<Element>.none fallback
        wr64(out, 0);
    }
    if ctx >= 0x1000 {
        let resume = rd64(ctx + 8);
        if resume != 0 {
            let mut c = abi::SwiftCall { func: resume, async_ctx: ctx, ..Default::default() };
            abi::invoke(&mut c);
        }
    }
}
crate::swift_entry!(obuntu_async_seq_first_where, body_async_seq_first_where);

fn async_seq_first_where_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| make_async_fn_ptr(crate::entry_addr!(obuntu_async_seq_first_where), 64))
}

pub fn resolve(name: &str) -> Option<u64> {
    let hit = match name {
        // C/ABI runtime functions
        "_swift_task_alloc" => swift_task_alloc as *const () as u64,
        "_swift_task_dealloc" => swift_task_dealloc as *const () as u64,
        "_swift_task_create" => swift_task_create as *const () as u64,
        "_swift_task_create_common" => swift_task_create_common as *const () as u64,
        "_swift_task_switch" => crate::entry_addr!(obuntu_swift_task_switch),
        "_swift_task_getMainExecutor" => swift_task_getMainExecutor as *const () as u64,
        "_swift_task_getCurrentExecutor" => swift_task_getCurrentExecutor as *const () as u64,
        "_swift_task_getCurrent" => swift_task_getCurrent as *const () as u64,
        "_swift_task_enqueueMainExecutor" => swift_task_enqueueMainExecutor as *const () as u64,
        "_swift_task_enqueueGlobal" => swift_task_enqueueGlobal as *const () as u64,
        "_swift_task_enqueueGlobalWithDelay" => swift_task_enqueueGlobalWithDelay as *const () as u64,
        "_swift_task_isCurrentExecutor" => {
            extern "C" fn w(identity: u64, witness: u64) -> u64 { swift_task_isCurrentExecutor(identity, witness) as u64 }
            w as *const () as u64
        }
        "_swift_task_isCurrentExecutorWithFlags" => {
            extern "C" fn w(identity: u64, witness: u64, _flags: usize) -> u64 { swift_task_isCurrentExecutor(identity, witness) as u64 }
            w as *const () as u64
        }
        "_swift_async_extendedFramePointerFlags" => {
            extern "C" fn w() -> u64 { 0 }
            w as *const () as u64
        }
        "_swift_stdlib_isStackAllocationSafe" => {
            extern "C" fn w(_byte_size: usize, _align_mask: usize) -> u8 { 1 }
            w as *const () as u64
        }
        "_swift_job_run" => swift_job_run_c as *const () as u64,
        "_swift_task_asyncMainDrainQueue" => swift_task_async_main_drain_queue as *const () as u64,
        "_swift_task_deinitOnExecutor" => swift_task_deinit_on_executor as *const () as u64,
        "_swift_task_immediate" => swift_task_create as *const () as u64,
        "_swift_task_reportUnexpectedExecutor" => swift_task_reportUnexpectedExecutor as *const () as u64,
        "_swift_task_cancel" => swift_task_cancel as *const () as u64,
        "_swift_task_isCancelled" => {
            extern "C" fn w(task: u64) -> u64 { swift_task_isCancelled(task) as u64 }
            w as *const () as u64
        }
        "_swift_task_isCancelledWithFlags" => {
            extern "C" fn w(task: u64, flags: usize) -> u64 { swift_task_isCancelledWithFlags(task, flags) as u64 }
            w as *const () as u64
        }
        "_swift_task_addCancellationHandler" => swift_task_addCancellationHandler as *const () as u64,
        "_swift_task_removeCancellationHandler" => swift_task_removeCancellationHandler as *const () as u64,
        "_swift_task_future_wait" | "_swift_task_future_wait_throwing" => crate::entry_addr!(obuntu_swift_task_future_wait),
        "_swift_defaultActor_initialize" => swift_defaultActor_initialize as *const () as u64,
        "_swift_defaultActor_destroy" => swift_defaultActor_destroy as *const () as u64,
        "_swift_defaultActor_deallocate" | "_swift_defaultActor_deallocateResilient" => {
            swift_defaultActor_deallocate as *const () as u64
        }
        "_swift_defaultActor_enqueue" => swift_defaultActor_enqueue as *const () as u64,
        "_swift_continuation_init" => swift_continuation_init as *const () as u64,
        "_swift_continuation_await" => crate::entry_addr!(obuntu_swift_continuation_await),
        "_swift_continuation_resume" => swift_continuation_resume as *const () as u64,
        "_swift_continuation_throwingResume" => swift_continuation_throwingResume as *const () as u64,
        "_swift_continuation_throwingResumeWithError" => swift_continuation_throwingResumeWithError as *const () as u64,
        "_swift_asyncLet_begin" => swift_asyncLet_begin as *const () as u64,
        "_swift_asyncLet_get" | "_swift_asyncLet_get_throwing" => crate::entry_addr!(obuntu_swift_asyncLet_get),
        "_swift_asyncLet_finish" | "_swift_asyncLet_end" => crate::entry_addr!(obuntu_swift_asyncLet_finish),
        "_swift_taskGroup_initialize" => swift_taskGroup_initialize as *const () as u64,
        "_swift_taskGroup_destroy" => swift_taskGroup_destroy as *const () as u64,
        "_swift_taskGroup_addPending" => {
            extern "C" fn w(group: u64, unconditionally: bool) -> u64 { swift_taskGroup_addPending(group, unconditionally) as u64 }
            w as *const () as u64
        }
        "_swift_taskGroup_isEmpty" => {
            extern "C" fn w(group: u64) -> u64 { swift_taskGroup_isEmpty(group) as u64 }
            w as *const () as u64
        }
        "_swift_taskGroup_isCancelled" => {
            extern "C" fn w(group: u64) -> u64 { swift_taskGroup_isCancelled(group) as u64 }
            w as *const () as u64
        }
        "_swift_taskGroup_cancelAll" => swift_taskGroup_cancelAll as *const () as u64,
        "_swift_taskGroup_wait_next_throwing" => crate::entry_addr!(obuntu_swift_taskGroup_wait_next),
        "_swift_task_localValuePush" => swift_task_localValuePush as *const () as u64,
        "_swift_task_localValuePop" => swift_task_localValuePop as *const () as u64,
        "_swift_task_localValueGet" => swift_task_localValueGet as *const () as u64,
        // Concurrency stdlib mangled symbols
        "_$sScAMp" => proto_actor(),
        "_$sScA15unownedExecutorScevgTq" => desc::protocol_requirements_start(proto_actor()),
        "_$sScA15unownedExecutorScevgTj" => crate::entry_addr!(obuntu_actor_unowned_exec),
        "_$sScPMa" => ma_concurrency::<0> as *const () as u64,
        "_$sScP8rawValues5UInt8Vvg" => crate::entry_addr!(obuntu_task_priority_raw),
        "_$sScP8rawValueScPs5UInt8V_tcfC" => crate::entry_addr!(obuntu_task_priority_init_raw),
        "_$sScP10backgroundScPvgZ" => crate::entry_addr!(obuntu_task_priority_bg),
        "_$sScP3lowScPvgZ" | "_$sScP7utilityScPvgZ" => crate::entry_addr!(obuntu_task_priority_low),
        "_$sScP6mediumScPvgZ" => crate::entry_addr!(obuntu_task_priority_medium),
        "_$sScP4highScPvgZ" | "_$sScP13userInitiatedScPvgZ" => crate::entry_addr!(obuntu_task_priority_high),
        "_$sScMMa" => ma_concurrency::<1> as *const () as u64,
        "_$sScM6sharedScMvgZ" => crate::entry_addr!(obuntu_main_actor_shared),
        "_$sScMScAsWP" => main_actor_actor_wt(),
        "_$sScMScAsMc" => rd64(main_actor_actor_wt()),
        "_$sScEMa" => ma_concurrency::<2> as *const () as u64,
        "_$sScEMn" => t_cancel_err().0,
        "_$sScEs5ErrorsMc" => rd64(cancel_err_error_wt()),
        "_$sScTMn" => desc_task_type(),
        "_$sScTMa" => ma_concurrency_g2::<0> as *const () as u64,
        "_$sSccMa" => ma_concurrency_g2::<1> as *const () as u64,
        "_$sScT2eeoiySbScTyxq_G_ABtFZ" => crate::entry_addr!(obuntu_task_eq),
        "_$sScT4hash4intoys6HasherVz_tF" => crate::entry_addr!(obuntu_task_hash_into),
        "_$sScT6cancelyyF" => crate::entry_addr!(obuntu_task_cancel_method),
        "_$sScT6results6ResultOyxq_Gvg" => crate::entry_addr!(obuntu_task_result_get),
        "_$sScT6results6ResultOyxq_GvgTu" => task_result_get_tu(),
        "_$sScT5valuexvg"
        | "_$sScTss5NeverORs_rlE5valuexvg"
        | "_$sScTss5Error_pRs_rlE5valuexvg" => {
            crate::entry_addr!(obuntu_task_value_get)
        }
        "_$sScT5valuexvgTu"
        | "_$sScTss5NeverORs_rlE5valuexvgTu"
        | "_$sScTss5Error_pRs_rlE5valuexvgTu" => {
            task_value_get_tu()
        }
        "_$sScTss5NeverORszABRs_rlE11isCancelledSbvgZ" => {
            crate::entry_addr!(obuntu_task_is_cancelled_static)
        }
        "_$sScTss5NeverORszABRs_rlE17checkCancellationyyKFZ" => crate::entry_addr!(obuntu_task_check_cancel),
        "_$sScTss5NeverORszABRs_rlE5yieldyyYaFZ" => crate::entry_addr!(obuntu_task_yield),
        "_$sScTss5NeverORszABRs_rlE5yieldyyYaFZTu" => task_yield_tu(),
        "_$sScTss5NeverORszABRs_rlE5sleep11nanosecondsys6UInt64V_tYaKFZ" => {
            crate::entry_addr!(obuntu_task_sleep_nanoseconds)
        }
        "_$sScTss5NeverORszABRs_rlE5sleep11nanosecondsys6UInt64V_tYaKFZTu" => {
            task_sleep_nanoseconds_tu()
        }
        "_$sScTss5NeverORszABRs_rlE5sleep5until9tolerance5clocky7InstantQyd___8DurationQyd__Sgqd__tYaKs5ClockRd__lFZ" => {
            crate::entry_addr!(obuntu_task_sleep_clock)
        }
        "_$sScTss5NeverORszABRs_rlE5sleep5until9tolerance5clocky7InstantQyd___8DurationQyd__Sgqd__tYaKs5ClockRd__lFZTu" => {
            task_sleep_clock_tu()
        }
        "_$sScSMa" => ma_generic1::<0> as *const () as u64,
        "_$sScSMn" => desc_async_stream(),
        "_$sScS12ContinuationVMa" => ma_generic1::<1> as *const () as u64,
        "_$sScS12ContinuationVMn" => desc_async_stream_cont(),
        "_$sScS12ContinuationV15BufferingPolicyOMa" => ma_generic1::<2> as *const () as u64,
        "_$sScS12ContinuationV15BufferingPolicyOMn" => desc_async_stream_buf(),
        "_$sScS12ContinuationV15BufferingPolicyO9unboundedyADyx__GAFmlFWC" => tag_async_stream_unbounded(),
        "_$sScS12ContinuationV11YieldResultOMa" => ma_generic1::<4> as *const () as u64,
        "_$sScS12ContinuationV11YieldResultOMn" => desc_async_stream_yield_res(),
        "_$sScS8IteratorVMa" => ma_generic1::<3> as *const () as u64,
        "_$sScS8IteratorVMn" => desc_async_stream_iter(),
        "_$sScS10makeStream2of15bufferingPolicyScSyxG6stream_ScS12ContinuationVyx_G12continuationtxm_AG09BufferingE0Oyx__GtFZ"
        | "_$sScs10makeStream2of8throwing15bufferingPolicyScsyxs5Error_pG6stream_Scs12ContinuationVyxsAE_p_G12continuationtxm_sAE_pmAI09BufferingF0OyxsAE_p__GtsAE_pRs_rlFZ" => {
            crate::entry_addr!(obuntu_async_stream_make_stream)
        }
        "_$sScS_15bufferingPolicy_ScSyxGxm_ScS12ContinuationV09BufferingB0Oyx__GyADyx_GXEtcfC"
        | "_$sScs_15bufferingPolicy_Scsyxs5Error_pGxm_Scs12ContinuationV09BufferingB0OyxsAB_p__GyAEyxsAB_p_GXEtcsAB_pRs_rlufC" => {
            crate::entry_addr!(obuntu_async_stream_init)
        }
        "_$sScS9unfolding8onCancelScSyxGxSgyYac_yyYbcSgtcfC"
        | "_$sScs9unfoldingScsyxs5Error_pGxSgyYaKc_tcsAB_pRs_rlufC" => {
            crate::entry_addr!(obuntu_async_stream_unfolding)
        }
        "_$sScS12ContinuationV5yieldyAB11YieldResultOyx__GxnF"
        | "_$sScs12ContinuationV5yieldyAB11YieldResultOyxq___GxnF" => {
            crate::entry_addr!(obuntu_async_stream_yield)
        }
        "_$sScs12ContinuationV5yieldAB11YieldResultOyytq___GyytRszrlF" => {
            crate::entry_addr!(obuntu_async_stream_yield_void)
        }
        "_$sScS12ContinuationV6finishyyF" => crate::entry_addr!(obuntu_async_stream_finish),
        "_$sScs12ContinuationV6finish8throwingyq_Sgn_tF" => {
            crate::entry_addr!(obuntu_async_throwing_stream_finish)
        }
        "_$sScS12ContinuationV13onTerminationyAB0C0Oyx__GYbcSgvs"
        | "_$sScs12ContinuationV13onTerminationyAB0C0Oyxq___GYbcSgvs" => {
            crate::entry_addr!(obuntu_async_stream_set_on_term)
        }
        "_$sScS17makeAsyncIteratorScS0C0Vyx_GyF"
        | "_$sScs17makeAsyncIteratorScs0C0Vyxq__GyF" => crate::entry_addr!(obuntu_async_stream_make_iter),
        "_$sScS8IteratorV4next9isolationxSgScA_pSgYi_tYaF"
        | "_$sScS8IteratorV4nextxSgyYaF"
        | "_$sScs8IteratorV4nextxSgyYaKF" => {
            crate::entry_addr!(obuntu_async_stream_iter_next)
        }
        "_$sScS8IteratorV4next9isolationxSgScA_pSgYi_tYaFTu"
        | "_$sScS8IteratorV4nextxSgyYaFTu"
        | "_$sScs8IteratorV4nextxSgyYaKFTu" => {
            async_stream_iter_next_tu()
        }
        "_$sScsMa" => ma_concurrency_g2::<2> as *const () as u64,
        "_$sScsMn" => desc_async_throwing_stream(),
        "_$sScSyxGScisMc" => cd_async_stream_sci(),
        "_$sScS8IteratorVyx_GScIsMc" => cd_async_stream_iter_sci(),
        "_$sScsyxq_GScisMc" => cd_async_throwing_stream_sci(),
        "_$sScs8IteratorVyxq__GScIsMc" => cd_async_throwing_stream_iter_sci(),
        // TaskGroup & ThrowingTaskGroup
        "_$sScGMa" => ma_task_group as *const () as u64,
        "_$sScgMa" => ma_concurrency_g2::<3> as *const () as u64,
        "_$sScGyxGScisMc" => cd_task_group_sci(),
        "_$sScG8IteratorVyx_GScIsMc" => cd_task_group_iter_sci(),
        "_$sScgyxq_GScisMc" => cd_throwing_task_group_sci(),
        "_$sScg8IteratorVyxq__GScIsMc" => cd_throwing_task_group_iter_sci(),
        "_$sScG5groupScGyxGBp_tcfC" | "_$sScg5groupScgyxq_GBp_tcfC" => {
            crate::entry_addr!(obuntu_tg_init_group)
        }
        "_$sScg7isEmptySbvg" | "_$sScG7isEmptySbvg" => crate::entry_addr!(obuntu_tg_is_empty),
        "_$sScg9cancelAllyyF" | "_$sScG9cancelAllyyF" => crate::entry_addr!(obuntu_tg_cancel_all),
        "_$sScG17makeAsyncIteratorScG0C0Vyx_GyF" | "_$sScg17makeAsyncIteratorScg0C0Vyxq__GyF" => {
            crate::entry_addr!(obuntu_tg_make_iter)
        }
        "_$sScG8IteratorV4nextxSgyYaF"
        | "_$sScg8IteratorV4nextxSgyYaKF"
        | "_$sScg10nextResults0B0Oyxq_GSgyYaKF" => crate::entry_addr!(obuntu_tg_iter_next),
        "_$sScG8IteratorV4nextxSgyYaFTu"
        | "_$sScg8IteratorV4nextxSgyYaKFTu"
        | "_$sScg10nextResults0B0Oyxq_GSgyYaKFTu" => tg_iter_next_tu(),
        "_$sScG4next9isolationxSgScA_pSgYi_tYaF"
        | "_$sScg4next9isolationxSgScA_pSgYi_tYaKF" => crate::entry_addr!(obuntu_tg_next_isolated),
        "_$sScG4next9isolationxSgScA_pSgYi_tYaFTu"
        | "_$sScg4next9isolationxSgScA_pSgYi_tYaKFTu" => tg_next_isolated_tu(),
        "_$sScG22awaitAllRemainingTasksyyYaF"
        | "_$sScg22awaitAllRemainingTasksyyYaF"
        | "_$sScG22awaitAllRemainingTasks9isolationyScA_pSgYi_tYaF"
        | "_$sScg22awaitAllRemainingTasks9isolationyScA_pSgYi_tYaF" => {
            crate::entry_addr!(obuntu_tg_await_all)
        }
        "_$sScG22awaitAllRemainingTasksyyYaFTu"
        | "_$sScg22awaitAllRemainingTasksyyYaFTu"
        | "_$sScG22awaitAllRemainingTasks9isolationyScA_pSgYi_tYaFTu"
        | "_$sScg22awaitAllRemainingTasks9isolationyScA_pSgYi_tYaFTu" => {
            tg_await_all_tu()
        }
        "_$ss13withTaskGroup2of9returning9isolation4bodyq_xm_q_mScA_pSgYiq_ScGyxGzYaXEtYas8SendableRzr0_lF"
        | "_$ss21withThrowingTaskGroup2of9returning9isolation4bodyq_xm_q_mScA_pSgYiq_Scgyxs5Error_pGzYaKXEtYaKs8SendableRzr0_lF" => {
            crate::entry_addr!(obuntu_with_task_group)
        }
        "_$ss13withTaskGroup2of9returning9isolation4bodyq_xm_q_mScA_pSgYiq_ScGyxGzYaXEtYas8SendableRzr0_lFTu"
        | "_$ss21withThrowingTaskGroup2of9returning9isolation4bodyq_xm_q_mScA_pSgYiq_Scgyxs5Error_pGzYaKXEtYaKs8SendableRzr0_lFTu" => {
            with_task_group_tu()
        }
        "_$ss23withCheckedContinuation9isolation8function_xScA_pSgYi_SSyScCyxs5NeverOGXEtYalF" => {
            crate::entry_addr!(obuntu_with_checked_cont)
        }
        "_$ss23withCheckedContinuation9isolation8function_xScA_pSgYi_SSyScCyxs5NeverOGXEtYalFTu" => {
            with_checked_cont_tu()
        }
        "_$ss31withCheckedThrowingContinuation9isolation8function_xScA_pSgYi_SSyScCyxs5Error_pGXEtYaKlF" => {
            crate::entry_addr!(obuntu_with_checked_throwing_cont)
        }
        "_$ss31withCheckedThrowingContinuation9isolation8function_xScA_pSgYi_SSyScCyxs5Error_pGXEtYaKlFTu" => {
            with_checked_throwing_cont_tu()
        }
        "_$ss27withTaskCancellationHandler9operation8onCancel9isolationxxyYaKXE_yyYbXEScA_pSgYitYaKlF" => {
            crate::entry_addr!(obuntu_with_task_cancel_handler)
        }
        "_$ss27withTaskCancellationHandler9operation8onCancel9isolationxxyYaKXE_yyYbXEScA_pSgYitYaKlFTu" => {
            with_task_cancel_handler_tu()
        }
        "_swift_deletedAsyncMethodErrorTu" => deleted_async_method_tu(),
        "_$sScCMa" => ma_checked_cont as *const () as u64,
        "_$sScC12continuation8functionScCyxq_GSccyxq_G_SStcfC" => {
            crate::entry_addr!(obuntu_checked_cont_init)
        }
        "_$sScC6resume9returningyxn_tF" => crate::entry_addr!(obuntu_checked_cont_resume_returning),
        "_$sScC6resume8throwingyq_n_tF" => crate::entry_addr!(obuntu_checked_cont_resume_throwing),
        // TaskLocal<Value>
        "_$ss9TaskLocalCMn" => desc_task_local(),
        "_$ss9TaskLocalCMo" => &TASK_LOCAL_MO as *const u64 as u64,
        "_$ss9TaskLocalC12wrappedValueAByxGx_tcfc" => crate::entry_addr!(obuntu_task_local_init),
        "_$ss9TaskLocalC3getxyF" | "_$ss9TaskLocalC12wrappedValuexvg" => crate::entry_addr!(obuntu_task_local_get),
        "_$ss9TaskLocalC9withValue_9operation4file4lineqd__x_qd__yKXESSSutKlF" => {
            crate::entry_addr!(obuntu_task_local_with_val)
        }
        "_$ss9TaskLocalC9withValue_9operation9isolation4file4lineqd__x_qd__yYaKXEScA_pSgYiSSSutYaKlF"
        | "_$ss9TaskLocalC13withValueImpl_9operation9isolation4file4lineqd__xn_qd__yYaKXEScA_pSgYiSSSutYaKlF" => {
            crate::entry_addr!(obuntu_task_local_with_val_async)
        }
        "_$ss9TaskLocalC9withValue_9operation9isolation4file4lineqd__x_qd__yYaKXEScA_pSgYiSSSutYaKlFTu"
        | "_$ss9TaskLocalC13withValueImpl_9operation9isolation4file4lineqd__xn_qd__yYaKXEScA_pSgYiSSSutYaKlFTu" => {
            task_local_with_val_async_tu()
        }
        "_$sScisE5first5where7ElementQzSgSbADYaKXE_tYaKF" => crate::entry_addr!(obuntu_async_seq_first_where),
        "_$sScisE5first5where7ElementQzSgSbADYaKXE_tYaKFTu" => async_seq_first_where_tu(),
        // Clock async sleep entry points & async function pointers (*Tu)
        "_$ss15ContinuousClockV5sleep5until9toleranceyAB7InstantV_s8DurationVSgtYaKF" => {
            crate::entry_addr!(obuntu_continuous_clock_sleep)
        }
        "_$ss15ContinuousClockV5sleep5until9toleranceyAB7InstantV_s8DurationVSgtYaKFTu" => {
            continuous_clock_sleep_tu()
        }
        "_$ss15SuspendingClockV5sleep5until9toleranceyAB7InstantV_s8DurationVSgtYaKF" => {
            crate::entry_addr!(obuntu_suspending_clock_sleep)
        }
        "_$ss15SuspendingClockV5sleep5until9toleranceyAB7InstantV_s8DurationVSgtYaKFTu" => {
            suspending_clock_sleep_tu()
        }
        "_$ss5ClockP5sleep5until9tolerancey7InstantQz_8DurationQzSgtYaKFTj" => {
            crate::entry_addr!(obuntu_clock_proto_sleep)
        }
        "_$ss5ClockP5sleep5until9tolerancey7InstantQz_8DurationQzSgtYaKFTjTu" => {
            clock_proto_sleep_tu()
        }
        // AsyncSequence & AsyncIteratorProtocol
        "_$sSciMp" => proto_async_sequence(),
        "_$sSciTL" => desc::protocol_requirements_base(proto_async_sequence()),
        "_$sScIMp" => proto_async_iterator(),
        "_$sScITL" => desc::protocol_requirements_base(proto_async_iterator()),
        "_$sScI4next7ElementQzSgyYaKFTj"
        | "_$sScI4next9isolation7ElementQzSgScA_pSgYi_tYa7FailureQzYKFTj"
        | "_$sScIsE4next9isolation7ElementQzSgScA_pSgYi_tYa7FailureQzYKF" => {
            crate::entry_addr!(obuntu_async_iter_proto_next)
        }
        "_$sScI4next7ElementQzSgyYaKFTjTu"
        | "_$sScI4next9isolation7ElementQzSgScA_pSgYi_tYa7FailureQzYKFTjTu"
        | "_$sScIsE4next9isolation7ElementQzSgScA_pSgYi_tYa7FailureQzYKFTu" => {
            async_iter_proto_next_tu()
        }
        "_$sScisE3mapys16AsyncMapSequenceVyxqd__Gqd__7ElementQzYaclF"
        | "_$sScisE10compactMapys020AsyncThrowingCompactB8SequenceVyxqd__Gqd__Sg7ElementQzYaKclF" => {
            crate::entry_addr!(obuntu_async_seq_ext_map)
        }
        // AsyncMapSequence
        "_$ss16AsyncMapSequenceVMn" => desc_async_map_seq(),
        "_$ss16AsyncMapSequenceVMa" => ma_async_generic2::<0> as *const () as u64,
        "_$ss16AsyncMapSequenceVyxq_GScisMc" => cd_async_map_seq_sci(),
        "_$ss16AsyncMapSequenceV_9transformAByxq_Gx_q_7ElementQzYactcfC" => {
            crate::entry_addr!(obuntu_async_seq2_init)
        }
        "_$ss16AsyncMapSequenceV4basexvg" => crate::entry_addr!(obuntu_async_box_base_get),
        "_$ss16AsyncMapSequenceV9transformyq_7ElementQzYacvg"
        | "_$ss16AsyncMapSequenceV8IteratorV9transformyq_7ElementQzYacvg" => {
            crate::entry_addr!(obuntu_async_box_closure_get)
        }
        "_$ss16AsyncMapSequenceV8IteratorVMn" => desc_async_map_iter(),
        "_$ss16AsyncMapSequenceV8IteratorVMa" => ma_async_generic2::<1> as *const () as u64,
        "_$ss16AsyncMapSequenceV8IteratorVyxq__GScIsMc" => cd_async_map_iter_sci(),
        "_$ss16AsyncMapSequenceV8IteratorV_9transformADyxq__G0aD0Qz_q_7ElementQzYactcfC" => {
            crate::entry_addr!(obuntu_async_iter2_init)
        }
        "_$ss16AsyncMapSequenceV8IteratorV04baseD00aD0QzvM" => {
            crate::entry_addr!(obuntu_async_box_base_iter_modify)
        }
        // AsyncFilterSequence
        "_$ss19AsyncFilterSequenceVMn" => desc_async_filter_seq(),
        "_$ss19AsyncFilterSequenceVMa" => ma_async_generic1::<0> as *const () as u64,
        "_$ss19AsyncFilterSequenceVyxGScisMc" => cd_async_filter_seq_sci(),
        "_$ss19AsyncFilterSequenceV_10isIncludedAByxGx_Sb7ElementQzYactcfC" => {
            crate::entry_addr!(obuntu_async_filter_init)
        }
        "_$ss19AsyncFilterSequenceV4basexvg" => crate::entry_addr!(obuntu_async_box_base_get),
        "_$ss19AsyncFilterSequenceV10isIncludedySb7ElementQzYacvg"
        | "_$ss19AsyncFilterSequenceV8IteratorV10isIncludedySb7ElementQzYacvg" => {
            crate::entry_addr!(obuntu_async_box_closure_get)
        }
        "_$ss19AsyncFilterSequenceV8IteratorVMn" => desc_async_filter_iter(),
        "_$ss19AsyncFilterSequenceV8IteratorVMa" => ma_async_generic1::<1> as *const () as u64,
        "_$ss19AsyncFilterSequenceV8IteratorVyx_GScIsMc" => cd_async_filter_iter_sci(),
        "_$ss19AsyncFilterSequenceV8IteratorV_10isIncludedADyx_G0aD0Qz_Sb7ElementQzYactcfC" => {
            crate::entry_addr!(obuntu_async_filter_iter_init)
        }
        "_$ss19AsyncFilterSequenceV8IteratorV04baseD00aD0QzvM" => {
            crate::entry_addr!(obuntu_async_box_base_iter_modify)
        }
        // AsyncDropFirstSequence
        "_$ss22AsyncDropFirstSequenceVMn" => desc_async_drop_first_seq(),
        "_$ss22AsyncDropFirstSequenceVMa" => ma_async_generic1::<2> as *const () as u64,
        "_$ss22AsyncDropFirstSequenceVyxGScisMc" => cd_async_drop_first_seq_sci(),
        "_$ss22AsyncDropFirstSequenceV_8droppingAByxGx_SitcfC" => {
            crate::entry_addr!(obuntu_async_drop_first_init)
        }
        "_$ss22AsyncDropFirstSequenceV4basexvg" => crate::entry_addr!(obuntu_async_box_base_get),
        "_$ss22AsyncDropFirstSequenceV5countSivg"
        | "_$ss22AsyncDropFirstSequenceV8IteratorV5countSivg" => {
            crate::entry_addr!(obuntu_async_box_count_get)
        }
        "_$ss22AsyncDropFirstSequenceV8IteratorV5countSivs" => {
            crate::entry_addr!(obuntu_async_box_count_set)
        }
        "_$ss22AsyncDropFirstSequenceV8IteratorVMn" => desc_async_drop_first_iter(),
        "_$ss22AsyncDropFirstSequenceV8IteratorVMa" => ma_async_generic1::<3> as *const () as u64,
        "_$ss22AsyncDropFirstSequenceV8IteratorVyx_GScIsMc" => cd_async_drop_first_iter_sci(),
        "_$ss22AsyncDropFirstSequenceV8IteratorV_5countADyx_G0aE0Qz_SitcfC" => {
            crate::entry_addr!(obuntu_async_drop_first_iter_init)
        }
        "_$ss22AsyncDropFirstSequenceV8IteratorV04baseE00aE0QzvM" => {
            crate::entry_addr!(obuntu_async_box_base_iter_modify)
        }
        // AsyncCompactMapSequence & AsyncThrowingCompactMapSequence
        "_$ss23AsyncCompactMapSequenceVMn" => desc_async_compact_map_seq(),
        "_$ss23AsyncCompactMapSequenceVMa" => ma_async_generic2::<2> as *const () as u64,
        "_$ss23AsyncCompactMapSequenceVyxq_GScisMc" => cd_async_compact_map_seq_sci(),
        "_$ss23AsyncCompactMapSequenceV_9transformAByxq_Gx_q_Sg7ElementQzYactcfC" => {
            crate::entry_addr!(obuntu_async_seq2_init)
        }
        "_$ss23AsyncCompactMapSequenceV4basexvg" => crate::entry_addr!(obuntu_async_box_base_get),
        "_$ss23AsyncCompactMapSequenceV9transformyq_Sg7ElementQzYacvg"
        | "_$ss23AsyncCompactMapSequenceV8IteratorV9transformyq_Sg7ElementQzYacvg" => {
            crate::entry_addr!(obuntu_async_box_closure_get)
        }
        "_$ss23AsyncCompactMapSequenceV8IteratorVMn" => desc_async_compact_map_iter(),
        "_$ss23AsyncCompactMapSequenceV8IteratorVMa" => ma_async_generic2::<3> as *const () as u64,
        "_$ss23AsyncCompactMapSequenceV8IteratorVyxq__GScIsMc" => cd_async_compact_map_iter_sci(),
        "_$ss23AsyncCompactMapSequenceV8IteratorV_9transformADyxq__G0aD0Qz_q_Sg7ElementQzYactcfC" => {
            crate::entry_addr!(obuntu_async_iter2_init)
        }
        "_$ss23AsyncCompactMapSequenceV8IteratorV04baseD00aD0QzvM" => {
            crate::entry_addr!(obuntu_async_box_base_iter_modify)
        }
        "_$ss31AsyncThrowingCompactMapSequenceVMn" => desc_async_throwing_compact_map_seq(),
        "_$ss31AsyncThrowingCompactMapSequenceVMa" => ma_async_generic2::<4> as *const () as u64,
        "_$ss31AsyncThrowingCompactMapSequenceVyxq_GScisMc" => cd_async_throwing_compact_map_seq_sci(),
        "_$ss31AsyncThrowingCompactMapSequenceV8IteratorVMn" => desc_async_throwing_compact_map_iter(),
        "_$ss31AsyncThrowingCompactMapSequenceV8IteratorVMa" => ma_async_generic2::<5> as *const () as u64,
        "_$ss31AsyncThrowingCompactMapSequenceV8IteratorVyxq__GScIsMc" => cd_async_throwing_compact_map_iter_sci(),
        _ => return None,
    };
    Some(hit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_group_add_pending_and_task_local_push_pop() {
        super::super::ensure();
        let mut g = [0u64; 8];
        let gp = g.as_mut_ptr() as u64;
        swift_taskGroup_initialize(0, gp);
        assert!(swift_taskGroup_isEmpty(gp));
        assert!(swift_taskGroup_addPending(gp, false));
        assert!(!swift_taskGroup_isEmpty(gp));
        swift_taskGroup_cancelAll(gp);
        assert!(!swift_taskGroup_addPending(gp, false));
        assert!(swift_taskGroup_addPending(gp, true));
        swift_taskGroup_destroy(gp);

        let key = 0xdead_beef_u64;
        let mut val = 12345u64;
        swift_task_localValuePush(key, &mut val as *mut u64 as u64, stdlib::md_int());
        let p = swift_task_localValueGet(key);
        assert_ne!(p, 0);
        assert_eq!(rd64(p), 12345);
        swift_task_localValuePop();
        assert_eq!(swift_task_localValueGet(key), 0);
    }

    #[test]
    fn async_sequence_wrappers_and_clock_sleep_tu() {
        super::super::ensure();
        assert!(resolve("_$ss15ContinuousClockV5sleep5until9toleranceyAB7InstantV_s8DurationVSgtYaKFTu").is_some());
        assert!(resolve("_$ss15SuspendingClockV5sleep5until9toleranceyAB7InstantV_s8DurationVSgtYaKFTu").is_some());
        assert!(resolve("_$ss5ClockP5sleep5until9tolerancey7InstantQz_8DurationQzSgtYaKFTjTu").is_some());
        assert!(clock_now_attos(CLOCK_BOOTTIME) > 0);
        assert!(clock_now_attos(CLOCK_MONOTONIC) > 0);

        // AsyncDropFirstSequence init + base get + count get/set + modify CoW
        let mut base_val = 777u64;
        let mut seq_slot = 0u64;
        let mut f: abi::Frame = unsafe { std::mem::zeroed() };
        f.indirect = &mut seq_slot as *mut u64 as u64;
        f.gpr[0] = &mut base_val as *mut u64 as u64;
        f.gpr[1] = 3; // dropping: 3
        f.gpr[2] = stdlib::md_int();
        body_async_drop_first_init(&mut f);
        assert_ne!(seq_slot, 0);

        let mut f: abi::Frame = unsafe { std::mem::zeroed() };
        f.self_ = &seq_slot as *const u64 as u64;
        body_async_box_count_get(&mut f);
        assert_eq!(f.ret[0], 3);

        let mut out_base = 0u64;
        let mut f: abi::Frame = unsafe { std::mem::zeroed() };
        f.self_ = &seq_slot as *const u64 as u64;
        f.indirect = &mut out_base as *mut u64 as u64;
        body_async_box_base_get(&mut f);
        assert_eq!(out_base, 777);

        let mut f: abi::Frame = unsafe { std::mem::zeroed() };
        f.self_ = &mut seq_slot as *mut u64 as u64;
        f.gpr[0] = 1;
        body_async_box_count_set(&mut f);
        let mut f: abi::Frame = unsafe { std::mem::zeroed() };
        f.self_ = &seq_slot as *const u64 as u64;
        body_async_box_count_get(&mut f);
        assert_eq!(f.ret[0], 1);

        let mut f: abi::Frame = unsafe { std::mem::zeroed() };
        f.self_ = &mut seq_slot as *mut u64 as u64;
        body_async_box_base_iter_modify(&mut f);
        assert_ne!(f.ret[0], 0);
        assert_eq!(rd64(f.ret[1]), 777);

        heap::swift_release(seq_slot);
    }

    #[test]
    fn async_stream_make_stream_yield_and_finish() {
        super::super::ensure();
        let mut stream_slot: u64 = 0;
        let mut cont_slot: u64 = 0;
        let mut sc = abi::SwiftCall {
            func: resolve("_$sScS10makeStream2of15bufferingPolicyScSyxG6stream_ScS12ContinuationVyx_G12continuationtxm_AG09BufferingE0Oyx__GtFZ").unwrap(),
            // Intentionally set indirect to a bogus non-writable address to verify makeStream does NOT touch x8/rax!
            indirect: 0xdead_beef,
            gpr: [
                &mut stream_slot as *mut u64 as u64,
                &mut cont_slot as *mut u64 as u64,
                stdlib::md_int(),
                0,
                stdlib::md_int(),
                0,
            ],
            ..Default::default()
        };
        abi::invoke(&mut sc);
        assert_ne!(stream_slot, 0);
        assert_eq!(stream_slot, cont_slot);

        let mut val: u64 = 42;
        let mut yield_res: u64 = 99;
        let mut sc = abi::SwiftCall {
            func: resolve("_$sScS12ContinuationV5yieldyAB11YieldResultOyx__GxnF").unwrap(),
            self_: &cont_slot as *const u64 as u64,
            indirect: &mut yield_res as *mut u64 as u64,
            gpr: [&mut val as *mut u64 as u64, stdlib::md_int(), 0, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut sc);
        assert_eq!(yield_res, 0); // enqueued

        let mut sc = abi::SwiftCall {
            func: resolve("_$sScS12ContinuationV6finishyyF").unwrap(),
            self_: &cont_slot as *const u64 as u64,
            ..Default::default()
        };
        abi::invoke(&mut sc);

        // Yielding after finish returns terminated (2)
        let mut sc = abi::SwiftCall {
            func: resolve("_$sScS12ContinuationV5yieldyAB11YieldResultOyx__GxnF").unwrap(),
            self_: &cont_slot as *const u64 as u64,
            indirect: &mut yield_res as *mut u64 as u64,
            gpr: [&mut val as *mut u64 as u64, stdlib::md_int(), 0, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut sc);
        assert_eq!(yield_res, 2);

        heap::swift_release(stream_slot);
        heap::swift_release(cont_slot);
    }

    #[test]
    fn task_result_value_priorities_and_checked_continuation() {
        super::super::ensure();
        assert!(resolve("_$sScT6results6ResultOyxq_Gvg").is_some());
        assert!(resolve("_$sScT6results6ResultOyxq_GvgTu").is_some());
        assert!(resolve("_$sScTss5NeverORs_rlE5valuexvg").is_some());
        assert!(resolve("_$sScTss5NeverORs_rlE5valuexvgTu").is_some());
        assert!(resolve("_$sScTss5NeverORszABRs_rlE5yieldyyYaFZTu").is_some());
        assert!(resolve("_$sScSMn").is_some());

        // TaskPriority static getters
        let mut sc = abi::SwiftCall {
            func: resolve("_$sScP13userInitiatedScPvgZ").unwrap(),
            ..Default::default()
        };
        abi::invoke(&mut sc);
        assert_eq!(sc.ret[0], 25);

        // Task.result on a completed task with Int payload
        let (task, _rec) = alloc_task_object(stdlib::md_int());
        let val_bytes = 0x55aa_1234_u64.to_le_bytes();
        complete_task(task, &val_bytes, 0);

        let mut res_buf = [0u8; 16];
        let mut child_ctx = [0u64; 8];
        let mut f: abi::Frame = unsafe { std::mem::zeroed() };
        f.async_ctx = child_ctx.as_mut_ptr() as u64;
        f.gpr[0] = res_buf.as_mut_ptr() as u64;
        f.gpr[1] = task;
        f.gpr[2] = stdlib::md_int();
        f.gpr[3] = stdlib::md_never();
        f.gpr[4] = stdlib::never_error_wt();
        body_task_result_get(&mut f);
        let res_md = stdlib::md_result(stdlib::md_int(), stdlib::md_never(), stdlib::never_error_wt());
        assert_eq!(metadata::vwt_get_enum_tag(res_md, res_buf.as_ptr() as u64), 0);
        assert_eq!(rd64(res_buf.as_ptr() as u64), 0x55aa_1234);

        // Task.value on the same completed task
        let mut val_out = 0u64;
        let mut f: abi::Frame = unsafe { std::mem::zeroed() };
        f.async_ctx = child_ctx.as_mut_ptr() as u64;
        f.gpr[0] = &mut val_out as *mut u64 as u64;
        f.gpr[1] = task;
        f.gpr[2] = stdlib::md_int();
        body_task_value_get(&mut f);
        assert_eq!(val_out, 0x55aa_1234);

        // Task.==
        let mut f: abi::Frame = unsafe { std::mem::zeroed() };
        f.gpr[0] = task;
        f.gpr[1] = task;
        body_task_eq(&mut f);
        assert_eq!(f.ret[0], 1);
        heap::swift_release(task);

        // CheckedContinuation init + resume(returning:) writes to ContinuationAsyncContext::NormalResult (+0x28)
        let mut cont_ctx = [0u64; 8];
        let mut normal_result = 0u64;
        cont_ctx[5] = &mut normal_result as *mut u64 as u64; // +0x28 = NormalResult
        let cont_ptr = swift_continuation_init(cont_ctx.as_mut_ptr() as u64, 1);
        assert_eq!(rd64(cont_ptr + 0x20), 0);

        let mut cc_slot = 0u64;
        let mut f: abi::Frame = unsafe { std::mem::zeroed() };
        f.indirect = &mut cc_slot as *mut u64 as u64;
        f.gpr[0] = cont_ptr;
        f.gpr[1] = 0; // empty small string
        f.gpr[2] = 0xE000_0000_0000_0000;
        f.gpr[3] = stdlib::md_int();
        f.gpr[4] = stdlib::md_never();
        f.gpr[5] = stdlib::never_error_wt();
        body_checked_cont_init(&mut f);
        assert_ne!(cc_slot, 0);

        let mut ret_val = 987654u64;
        let mut f: abi::Frame = unsafe { std::mem::zeroed() };
        f.self_ = &cc_slot as *const u64 as u64;
        f.gpr[0] = &mut ret_val as *mut u64 as u64;
        body_checked_cont_resume_returning(&mut f);
        assert_eq!(normal_result, 987654);
        assert_eq!(rd64(cont_ptr + 0x20), 0);
        heap::swift_release(cc_slot);
    }

    #[test]
    fn async_wrapper_iter_next_uses_arg0_not_indirect_ctx() {
        super::super::ensure();
        let iter_md = ma_async_generic2::<1>(0, stdlib::md_int(), metadata::empty_tuple()).value;
        let wt = super::super::conformance::swift_getWitnessTable(cd_async_map_iter_sci(), iter_md, 0);
        assert_ne!(wt, 0);

        let mut out_byte = 0u8;
        let mut parent_ctx = [0x1122_3344_5566_7788u64; 4];
        let mut sub_ctx = [parent_ctx.as_mut_ptr() as u64, 0, 0, 0];

        let mut f: abi::Frame = unsafe { std::mem::zeroed() };
        f.async_ctx = sub_ctx.as_mut_ptr() as u64;
        // Simulate arm64 swifttailcc where x8 (`f.indirect`) still holds `parent_ctx`!
        f.indirect = parent_ctx.as_mut_ptr() as u64;
        f.gpr[0] = &mut out_byte as *mut u8 as u64;
        f.gpr[1] = iter_md;
        f.gpr[2] = wt;
        body_async_wrapper_iter_next(&mut f);

        assert_eq!(out_byte, 1, "Optional<()>.none tag must be stored to arg(0)");
        assert_eq!(parent_ctx[0], 0x1122_3344_5566_7788, "parent_ctx must not be clobbered via f.indirect");
    }

    #[test]
    fn concurrency_missing_tu_symbols_and_throwing_stream_work() {
        super::super::ensure();
        for sym in [
            "_$sScT5valuexvg",
            "_$sScT5valuexvgTu",
            "_$sScTss5NeverORszABRs_rlE5sleep11nanosecondsys6UInt64V_tYaKFZ",
            "_$sScTss5NeverORszABRs_rlE5sleep11nanosecondsys6UInt64V_tYaKFZTu",
            "_$sScs8IteratorV4nextxSgyYaKF",
            "_$sScs8IteratorV4nextxSgyYaKFTu",
            "_$sScG8IteratorV4nextxSgyYaFTu",
            "_$sScg8IteratorV4nextxSgyYaKFTu",
            "_$sScg10nextResults0B0Oyxq_GSgyYaKFTu",
            "_$sScG22awaitAllRemainingTasksyyYaFTu",
            "_$sScg22awaitAllRemainingTasksyyYaFTu",
            "_$sScG22awaitAllRemainingTasks9isolationyScA_pSgYi_tYaFTu",
            "_$sScG4next9isolationxSgScA_pSgYi_tYaFTu",
            "_$sScg4next9isolationxSgScA_pSgYi_tYaKFTu",
            "_$ss13withTaskGroup2of9returning9isolation4bodyq_xm_q_mScA_pSgYiq_ScGyxGzYaXEtYas8SendableRzr0_lFTu",
            "_$ss21withThrowingTaskGroup2of9returning9isolation4bodyq_xm_q_mScA_pSgYiq_Scgyxs5Error_pGzYaKXEtYaKs8SendableRzr0_lFTu",
            "_$ss23withCheckedContinuation9isolation8function_xScA_pSgYi_SSyScCyxs5NeverOGXEtYalFTu",
            "_$ss31withCheckedThrowingContinuation9isolation8function_xScA_pSgYi_SSyScCyxs5Error_pGXEtYaKlFTu",
            "_$ss27withTaskCancellationHandler9operation8onCancel9isolationxxyYaKXE_yyYbXEScA_pSgYitYaKlFTu",
            "_$ss9TaskLocalC9withValue_9operation9isolation4file4lineqd__x_qd__yYaKXEScA_pSgYiSSSutYaKlFTu",
            "_$ss9TaskLocalC13withValueImpl_9operation9isolation4file4lineqd__xn_qd__yYaKXEScA_pSgYiSSSutYaKlFTu",
            "_swift_deletedAsyncMethodErrorTu",
        ] {
            assert!(resolve(sym).is_some(), "missing concurrency symbol {sym}");
        }

        // Demangling `CheckedContinuation<(), Int>` (`ScCyytSiG`) succeeds via ensure()
        let mangled = b"ScCyytSiG";
        let cc_md = super::super::demangle::resolve_mangled_type(mangled.as_ptr() as u64, mangled.len(), 0, 0);
        assert_ne!(cc_md, 0, "CheckedContinuation<(), Int> must demangle cleanly");

        // AsyncStream / AsyncThrowingStream next() writes Optional<Int> to arg(0) without clobbering indirect
        let obj = async_stream_create(stdlib::md_int());
        let val = 0x1234_5678_u64.to_le_bytes();
        assert!(async_stream_push_bytes(obj, &val));
        async_stream_finish(obj);

        let mut out_opt = [0u64; 2];
        let mut parent_ctx = [0x9988_7766_5544_3322u64; 2];
        let mut ctx = [parent_ctx.as_mut_ptr() as u64, 0, 0, 0];
        let mut f: abi::Frame = unsafe { std::mem::zeroed() };
        f.self_ = obj;
        f.async_ctx = ctx.as_mut_ptr() as u64;
        f.indirect = parent_ctx.as_mut_ptr() as u64;
        f.gpr[0] = out_opt.as_mut_ptr() as u64;
        body_async_stream_iter_next(&mut f);
        assert_eq!(out_opt[0], 0x1234_5678);
        assert_eq!(metadata::vwt_get_tag_sp(stdlib::md_int(), out_opt.as_ptr() as u64, 1), 0);
        assert_eq!(parent_ctx[0], 0x9988_7766_5544_3322);

        // Second next() returns nil (tag 1)
        body_async_stream_iter_next(&mut f);
        assert_eq!(metadata::vwt_get_tag_sp(stdlib::md_int(), out_opt.as_ptr() as u64, 1), 1);
        heap::swift_release(obj);
    }
}
