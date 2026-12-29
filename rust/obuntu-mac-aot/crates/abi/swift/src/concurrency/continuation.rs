//! Continuations: a task that waits until some other code gives it a value or an error.

use super::abi::*;
use super::executor::{self, current_task, enqueue, switch, Executor, Work};
use super::task::{RESUME_CONTEXT, RESUME_FN};
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

// `ContinuationAsyncContext`, which compiled code fills in and reads.
const CONTEXT_FLAGS: u64 = 0x10;
const STATUS: u64 = 0x18;
const ERROR: u64 = 0x20;
const RESULT: u64 = 0x28;
const EXECUTOR: u64 = 0x30;
const CONTEXT_BYTES: usize = 0x40;

const PENDING: u64 = 0;
const AWAITED: u64 = 1;
const RESUMED: u64 = 2;

/// Flags `swift_continuation_init` is given.
const CAN_THROW: u64 = 1;
const HAS_EXECUTOR: u64 = 2;
const IS_AWAITED: u64 = 4;
const SWITCH_FORCED: u64 = 8;
/// The one of them kept in the context, by its place there.
const CONTEXT_SWITCH_FORCED: u64 = 2;

fn status(ctx: u64) -> &'static AtomicU64 {
    unsafe { &*((ctx + STATUS) as *const AtomicU64) }
}

/// `swift_continuation_init(context, flags)`: returns the task, which is what an
/// `UnsafeContinuation` is.
pub extern "C" fn init(ctx: u64, flags: u64) -> u64 {
    let task = current_task();
    if task == 0 {
        fatal("a continuation was made outside a task");
    }
    let forced = if flags & SWITCH_FORCED != 0 { CONTEXT_SWITCH_FORCED } else { 0 };
    wr64(ctx + CONTEXT_FLAGS, flags & CAN_THROW | forced);
    wr64(ctx + ERROR, 0);
    if flags & HAS_EXECUTOR == 0 {
        let e = executor::current_executor();
        wr64(ctx + EXECUTOR, e.identity);
        wr64(ctx + EXECUTOR + 8, e.implementation);
    }
    status(ctx).store(if flags & IS_AWAITED != 0 { AWAITED } else { PENDING }, Ordering::Relaxed);
    wr64(task + RESUME_CONTEXT, ctx);
    wr64(task + RESUME_FN, rd64(ctx + RESUME));
    if flags & IS_AWAITED != 0 {
        executor::clear_current_task();
    }
    task
}

fn resume_executor(ctx: u64) -> Executor {
    Executor { identity: rd64(ctx + EXECUTOR), implementation: rd64(ctx + EXECUTOR + 8) }
}

fn await_continuation(ctx: u64) {
    let task = executor::clear_current_task();
    if status(ctx).compare_exchange(PENDING, AWAITED, Ordering::AcqRel, Ordering::Acquire).is_ok() {
        return;
    }
    // Resumed already.
    executor::set_current_task(task);
    if rd64(ctx + CONTEXT_FLAGS) & CONTEXT_SWITCH_FORCED != 0 {
        return switch(ctx, rd64(ctx + RESUME), resume_executor(ctx));
    }
    resume_with(rd64(ctx + RESUME), ctx, 0);
}
// swift_continuation_await(context): an ordinary argument. The async context register holds
// the context of the function that awaits, which is another one when it is on that
// function's stack or inside its context.
extern "C" fn body_await(f: &mut SwiftFrame) {
    await_continuation(f.arg(0));
}
crate::swift_entry!(obuntu_aot_continuation_await, body_await);

/// `swift_continuation_resume(task)`: the result is in place.
pub extern "C" fn resume(task: u64) {
    let ctx = rd64(task + RESUME_CONTEXT);
    let executor = resume_executor(ctx);
    match status(ctx).compare_exchange(PENDING, RESUMED, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => {}
        Err(AWAITED) => enqueue(Work::Job(task), executor),
        Err(_) => fatal("a continuation was resumed more than once"),
    }
}
/// `swift_continuation_throwingResumeWithError(task, error +1)`.
pub extern "C" fn resume_throwing(task: u64, error: u64) {
    wr64(rd64(task + RESUME_CONTEXT) + ERROR, error);
    resume(task);
}
/// Resumes with the value of type `ty` at `value`, which is taken.
fn resume_returning(task: u64, ty: u64, value: u64) {
    init_take(ty, rd64(rd64(task + RESUME_CONTEXT) + RESULT), value);
    resume(task);
}

// ---------------------------------------------------------------- CheckedContinuation

/// What a `CheckedContinuation` refers to: the task until it is resumed, and who made it.
struct Checked {
    task: AtomicU64,
    function: String,
}
impl Drop for Checked {
    fn drop(&mut self) {
        if *self.task.get_mut() != 0 {
            eprintln!("[swift] task continuation misuse: {} leaked its continuation without resuming it. This may cause tasks waiting on it to remain suspended forever.", self.function);
        }
    }
}
fn checked_class() -> &'static BoxClass<Checked> {
    static C: OnceLock<BoxClass<Checked>> = OnceLock::new();
    C.get_or_init(|| BoxClass::new("CheckedContinuationCanary"))
}
fn make_checked(task: u64, function: String) -> u64 {
    checked_class().make(Checked { task: AtomicU64::new(task), function })
}
/// The task of the checked continuation at `p`, which can only be resumed once.
fn take_checked(p: u64) -> u64 {
    let c = checked_class().get(rd64(p)).unwrap_or_else(|| fatal("not a checked continuation"));
    match c.task.swap(0, Ordering::AcqRel) {
        0 => fatal(&format!("task continuation misuse: {} tried to resume its continuation more than once", c.function)),
        t => t,
    }
}
fn string(f: &SwiftFrame, at: usize) -> String {
    crate::stdlib::SwiftString { count_and_flags: f.arg(at), object: f.arg(at + 1) }.to_utf8_string()
}

// init(continuation:function:): arg0 = the task, arg1-2 = function
extern "C" fn body_checked_init(f: &mut SwiftFrame) {
    wr64(f.indirect, make_checked(f.arg(0), string(f, 1)));
}
crate::swift_entry!(obuntu_aot_checked_init, body_checked_init);
// resume(returning:): self = &continuation, arg0 = &value (+1), arg1 = Self
extern "C" fn body_checked_return(f: &mut SwiftFrame) {
    resume_returning(take_checked(f.self_), generic_arg(f.arg(1), 0), f.arg(0));
}
crate::swift_entry!(obuntu_aot_checked_return, body_checked_return);
// resume(throwing:): the same with an error
extern "C" fn body_checked_throw(f: &mut SwiftFrame) {
    let task = take_checked(f.self_);
    let failure = generic_arg(f.arg(1), 1);
    let error = if failure == crate::combine::core::error_existential() {
        rd64(f.arg(0))
    } else {
        let e = super::box_error(failure, f.arg(0));
        destroy(failure, f.arg(0));
        e
    };
    resume_throwing(task, error);
}
crate::swift_entry!(obuntu_aot_checked_throw, body_checked_throw);

/// `withChecked[Throwing]Continuation(isolation:function:_:)`: arg0 = result, arg3-4 = the
/// calling function's name, arg5-6 = the closure that is given the continuation.
extern "C" fn body_with_checked(f: &mut SwiftFrame) {
    let (caller, result) = (f.async_ctx, f.arg(0));
    // Our own context for it, then the caller's, then the continuation value.
    let ctx = task_alloc(CONTEXT_BYTES + 16);
    wr64(ctx + PARENT, caller);
    wr64(ctx + RESUME, crate::swift_entry_addr!(obuntu_aot_with_checked_done) as u64);
    wr64(ctx + RESULT, result);
    let task = init(ctx, CAN_THROW);
    let continuation = ctx + CONTEXT_BYTES as u64;
    wr64(continuation, make_checked(task, string(f, 3)));
    call(f.arg(5), f.arg(6), 0, &[continuation]);
    release(rd64(continuation));
    await_continuation(ctx);
}
crate::swift_entry!(obuntu_aot_with_checked, body_with_checked);
extern "C" fn body_with_checked_done(f: &mut SwiftFrame) {
    let ctx = f.async_ctx;
    let (caller, error) = (rd64(ctx + PARENT), rd64(ctx + ERROR));
    task_dealloc(ctx);
    finish(caller, &[], error);
}
crate::swift_entry!(obuntu_aot_with_checked_done, body_with_checked_done);

pub fn register_symbols(syms: &mut std::collections::HashMap<&'static str, usize>) {
    syms.extend([
        ("_swift_continuation_init", init as *const () as usize),
        ("_swift_continuation_await", crate::swift_entry_addr!(obuntu_aot_continuation_await)),
        ("_swift_continuation_resume", resume as *const () as usize),
        ("_swift_continuation_throwingResume", resume as *const () as usize),
        ("_swift_continuation_throwingResumeWithError", resume_throwing as *const () as usize),
        ("_$sScC12continuation8functionScCyxq_GSccyxq_G_SStcfC", crate::swift_entry_addr!(obuntu_aot_checked_init)),
        ("_$sScC6resume9returningyxn_tF", crate::swift_entry_addr!(obuntu_aot_checked_return)),
        ("_$sScC6resume8throwingyq_n_tF", crate::swift_entry_addr!(obuntu_aot_checked_throw)),
    ]);
    let with = crate::swift_entry_addr!(obuntu_aot_with_checked);
    super::async_symbol(syms, "_$ss23withCheckedContinuation9isolation8function_xScA_pSgYi_SSyScCyxs5NeverOGXEtYalF", with);
    super::async_symbol(syms, "_$ss31withCheckedThrowingContinuation9isolation8function_xScA_pSgYi_SSyScCyxs5Error_pGXEtYaKlF", with);
}
