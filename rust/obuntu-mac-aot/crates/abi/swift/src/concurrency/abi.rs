//! How Swift's async functions are called and how they go on.
//!
//! An async function gets a context (`r14` / `x22`): its caller's context, then the function
//! to go on with. It never returns to its caller. It finishes by jumping to that function
//! with its results as arguments, its own context as the async context and the error it threw
//! (or 0) as `self`. A function that has to wait just returns, all the way out to whoever is
//! running the task.
//!
//! The runtime's own async functions therefore say what comes next with [`then`] and return:
//! the task runner makes that call. Nothing builds up on the stack however long a chain of
//! async calls gets.

use crate::rt::*;
use crate::swiftcc::{swift_call, SwiftCall, SwiftFrame};
use std::cell::{Cell, RefCell};

/// Context fields: the caller's context, and where the caller goes on.
pub const PARENT: u64 = 0;
pub const RESUME: u64 = 8;
/// Bytes of context the runtime's own async functions ask their callers for; they keep their
/// state elsewhere.
pub const HOST_CONTEXT_SIZE: u32 = 32;

#[repr(C)]
#[derive(Default)]
pub struct AsyncTail {
    pub func: u64,
    pub ints: [u64; 4],
    pub self_: u64,
    pub async_ctx: u64,
}

thread_local! {
    static NEXT: RefCell<Option<Box<SwiftCall>>> = const { RefCell::new(None) };
    static IN_RUN_CHAIN: Cell<bool> = const { Cell::new(false) };
    static ASYNC_ENTRY_DEPTH: Cell<usize> = const { Cell::new(0) };
}

#[no_mangle]
pub extern "C" fn obuntu_aot_enter_async_entry() {
    ASYNC_ENTRY_DEPTH.with(|d| d.set(d.get() + 1));
}

#[no_mangle]
pub extern "C" fn obuntu_aot_take_async_tail(out: *mut AsyncTail) -> u64 {
    ASYNC_ENTRY_DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
    if IN_RUN_CHAIN.with(|c| c.get()) {
        return 0;
    }
    if let Some(call) = NEXT.with(|n| n.borrow_mut().take()) {
        if !out.is_null() {
            unsafe {
                *out = AsyncTail {
                    func: call.func,
                    ints: [call.ints[0], call.ints[1], call.ints[2], call.ints[3]],
                    self_: call.self_,
                    async_ctx: call.async_ctx,
                };
            }
        }
        return 1;
    }
    if crate::stdlib::external_stdlib().has_concurrency {
        return 2;
    }
    0
}

#[cfg(target_arch = "x86_64")]
extern "C" {
    fn obuntu_aot_swift_tail_call(tail: *const AsyncTail);
}

/// Makes `call` what this thread's task does when the current function has returned.
pub fn then(call: SwiftCall) {
    let in_chain = IN_RUN_CHAIN.with(|c| c.get());
    let in_entry = ASYNC_ENTRY_DEPTH.with(|d| d.get() > 0);
    if !in_chain && !in_entry && crate::stdlib::external_stdlib().has_concurrency {
        #[cfg(target_arch = "x86_64")]
        {
            let tail = AsyncTail {
                func: call.func,
                ints: [call.ints[0], call.ints[1], call.ints[2], call.ints[3]],
                self_: call.self_,
                async_ctx: call.async_ctx,
            };
            unsafe { obuntu_aot_swift_tail_call(&tail) };
            return;
        }
    }
    let earlier = NEXT.with(|n| n.borrow_mut().replace(Box::new(call)));
    if earlier.is_some() {
        fatal("an async function finished twice");
    }
}

/// Runs what [`then`] set up, and what that sets up, until the task has nothing to do now.
pub fn run_chain(first: SwiftCall) {
    let prev = IN_RUN_CHAIN.with(|c| c.replace(true));
    let outer = NEXT.with(|n| n.borrow_mut().replace(Box::new(first)));
    while let Some(call) = NEXT.with(|n| n.borrow_mut().take()) {
        swift_call(&call);
    }
    NEXT.with(|n| *n.borrow_mut() = outer);
    IN_RUN_CHAIN.with(|c| c.set(prev));
}

/// Finishes the async function whose context is `ctx`.
pub fn finish(ctx: u64, results: &[u64], error: u64) {
    let mut call = SwiftCall { func: rd64(ctx + RESUME), async_ctx: ctx, self_: error, ..Default::default() };
    call.ints[..results.len()].copy_from_slice(results);
    then(call);
}

/// Goes on with `resume` in context `ctx`: how the runtime functions that are given both finish.
pub fn resume_with(resume: u64, ctx: u64, error: u64) {
    then(SwiftCall { func: resume, async_ctx: ctx, self_: error, ..Default::default() });
}

/// An `AsyncFunctionPointer`: a relative reference to the code, then the context size.
pub fn unpack(pointer: u64) -> (u64, usize) {
    if pointer < 0x1000 {
        fatal("called an async function that does not exist");
    }
    (rel(pointer), rd32(pointer + 4) as usize)
}

/// What an async function finished with.
pub struct Outcome {
    pub ints: [u64; 4],
    pub error: u64,
}

pub type AfterCall = Box<dyn FnOnce(Outcome)>;

/// Calls async function `pointer` for the function whose context is `caller`; `after` runs
/// when it has finished.
pub fn call_async(pointer: u64, caller: u64, self_: u64, args: &[u64], after: AfterCall) {
    let (func, size) = unpack(pointer);
    // The continuation is kept in front of the callee's context.
    let block = task_alloc(size.max(16) + 16);
    wr64(block, Box::into_raw(Box::new(after)) as u64);
    let ctx = block + 16;
    wr64(ctx + PARENT, caller);
    wr64(ctx + RESUME, crate::swift_entry_addr!(obuntu_aot_async_after_call) as u64);
    let mut call = SwiftCall { func, self_, async_ctx: ctx, ..Default::default() };
    for (i, &a) in args.iter().enumerate() {
        if i < 6 {
            call.ints[i] = a;
        } else {
            call.more[i - 6] = a;
        }
    }
    then(call);
}
extern "C" fn body_after_call(f: &mut SwiftFrame) {
    let block = f.async_ctx - 16;
    let after = unsafe { Box::from_raw(rd64(block) as *mut AfterCall) };
    task_dealloc(block);
    after(Outcome { ints: [f.arg(0), f.arg(1), f.arg(2), f.arg(3)], error: f.self_ });
}
crate::swift_entry!(obuntu_aot_async_after_call, body_after_call);

unsafe extern "C" {
    fn malloc(size: usize) -> *mut std::ffi::c_void;
    fn free(p: *mut std::ffi::c_void);
}

/// `swift_task_alloc`: memory for the current task, 16-byte aligned.
pub extern "C" fn task_alloc(size: usize) -> u64 {
    use obuntu_abi_darwin::marks;
    let p = unsafe { malloc(marks::room(size.max(16))) } as u64;
    if p == 0 {
        fatal("out of memory for an async function");
    }
    marks::put(p as usize, size.max(16), "task memory");
    p
}
pub extern "C" fn task_dealloc(p: u64) {
    obuntu_abi_darwin::marks::take(p as usize);
    unsafe { free(p as *mut std::ffi::c_void) };
}

/// The `…Tu` symbol of a runtime async function whose code is at `code`.
pub fn function_pointer(code: usize) -> usize {
    let p = crate::arena::alloc(8, 8);
    crate::arena::set_rel(p, code as u64);
    wr32(p + 4, HOST_CONTEXT_SIZE);
    p as usize
}
