//! Task groups: child tasks whose results are taken in the order they finish.

use super::abi::*;
use super::executor::current_task;
use super::task::{self, Parked};
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub struct Group {
    result_type: u64,
    cancelled: AtomicBool,
    state: Mutex<GroupState>,
    /// The task that made the group, and the group's record in it.
    owner: u64,
    record: AtomicU64,
}

#[derive(Default)]
struct GroupState {
    /// Tasks added whose results have not been taken.
    pending: usize,
    /// Finished ones (+1).
    ready: VecDeque<u64>,
    /// Tasks that have not finished.
    running: Vec<u64>,
    waiting: Option<Parked>,
}

/// The group in the storage at `p`.
pub fn at(p: u64) -> Arc<Group> {
    let g = rd64(p) as *const Group;
    unsafe {
        Arc::increment_strong_count(g);
        Arc::from_raw(g)
    }
}

impl Group {
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
    pub fn add_pending(&self, always: bool) -> bool {
        if self.is_cancelled() && !always {
            return false;
        }
        self.state.lock().unwrap().pending += 1;
        true
    }
    pub fn cancel_all(&self) {
        if self.cancelled.swap(true, Ordering::AcqRel) {
            return;
        }
        let running: Vec<u64> = self.state.lock().unwrap().running.iter().map(|&t| retain(t)).collect();
        for t in running {
            task::cancel(t);
            release(t);
        }
    }
    pub fn started(&self, task: u64) {
        self.state.lock().unwrap().running.push(task);
    }
    /// Called by each of its tasks as it finishes.
    pub fn offer(&self, task: u64) {
        let waiting = {
            let mut s = self.state.lock().unwrap();
            s.running.retain(|&t| t != task);
            s.ready.push_back(retain(task));
            s.waiting.take()
        };
        if let Some(w) = waiting {
            w.wake();
        }
    }
}

/// Waits for the next task of the group to finish: `after` gets it (+1), or 0 when there is none.
fn next(g: Arc<Group>, after: Box<dyn FnOnce(u64)>) {
    let mut s = g.state.lock().unwrap();
    if let Some(task) = s.ready.pop_front() {
        s.pending -= 1;
        drop(s);
        return after(task);
    }
    if s.pending == 0 {
        drop(s);
        return after(0);
    }
    let again = g.clone();
    s.waiting = Some(task::park(move || next(again, after)));
}

/// Stores the next result at `result` as an optional; `after` gets the error (+1), if any.
fn next_result(g: Arc<Group>, result: u64, after: impl FnOnce(u64) + 'static) {
    let ty = g.result_type;
    next(g, Box::new(move |task| {
        if task == 0 {
            store_nil(ty, result, true);
            return after(0);
        }
        let error = task::copy_result(task, task::outcome(task), result);
        if error == 0 {
            store_nil(ty, result, false);
        }
        release(task);
        after(error);
    }));
}

/// Waits until every task is done and forgets their results; `after` gets the first error (+1).
fn wait_all(g: Arc<Group>, first: u64, after: Box<dyn FnOnce(u64)>) {
    let again = g.clone();
    next(g, Box::new(move |task| {
        if task == 0 {
            return after(first);
        }
        let first = match task::outcome(task) {
            Err(e) if first == 0 => retain(e),
            _ => first,
        };
        release(task);
        wait_all(again, first, after);
    }));
}

pub extern "C" fn initialize(storage: u64, result_type: u64) {
    let owner = current_task();
    if owner == 0 {
        fatal("a task group was made outside a task");
    }
    let g = Arc::new(Group { result_type, cancelled: AtomicBool::new(false), state: Mutex::default(), owner, record: AtomicU64::new(0) });
    let s = task::state(owner);
    g.record.store(s.add_group(g.clone()), Ordering::Relaxed);
    if s.is_cancelled() {
        g.cancel_all();
    }
    wr64(storage, Arc::into_raw(g) as u64);
}
pub extern "C" fn destroy_group(storage: u64) {
    let g = unsafe { Arc::from_raw(rd64(storage) as *const Group) };
    task::state(g.owner).remove_group(g.record.load(Ordering::Relaxed));
    if g.state.lock().unwrap().pending != 0 {
        fatal("a task group ended before its tasks");
    }
}
pub extern "C" fn add_pending(storage: u64, always: bool) -> bool {
    at(storage).add_pending(always)
}
pub extern "C" fn cancel_all(storage: u64) {
    at(storage).cancel_all();
}
pub extern "C" fn is_cancelled(storage: u64) -> bool {
    at(storage).is_cancelled()
}
pub extern "C" fn is_empty(storage: u64) -> bool {
    at(storage).state.lock().unwrap().pending == 0
}

// swift_taskGroup_wait_next_throwing(result, group, resume, context)
extern "C" fn body_wait_next(f: &mut SwiftFrame) {
    let (resume, ctx) = (f.arg(2), f.async_ctx);
    next_result(at(f.arg(1)), f.arg(0), move |error| resume_with(resume, ctx, error));
}
crate::swift_entry!(obuntu_aot_group_wait_next, body_wait_next);

// ---------------------------------------------------------------- the group types' methods

// TaskGroup is one word, the storage's address; its methods that change it get its address.

// next(), next(isolation:): self = &group, arg0 = result
extern "C" fn body_next(f: &mut SwiftFrame) {
    let ctx = f.async_ctx;
    next_result(at(rd64(f.self_)), f.arg(0), move |error| finish(ctx, &[], error));
}
crate::swift_entry!(obuntu_aot_group_next, body_next);
// awaitAllRemainingTasks() of a group that throws ignores errors too: it is how one is left
extern "C" fn body_await_all(f: &mut SwiftFrame) {
    let ctx = f.async_ctx;
    wait_all(at(rd64(f.self_)), 0, Box::new(move |error| {
        release(error);
        finish(ctx, &[], 0);
    }));
}
crate::swift_entry!(obuntu_aot_group_await_all, body_await_all);
// nextResult() of a throwing group: self = &group, arg0 = result, arg1 = its type
extern "C" fn body_next_result(f: &mut SwiftFrame) {
    let (ctx, to, md) = (f.async_ctx, f.arg(0), f.arg(1));
    let g = at(rd64(f.self_));
    let result = result_of(generic_arg(md, 0), generic_arg(md, 1));
    next(g, Box::new(move |task| {
        if task != 0 {
            store_result(result, to, task, task::outcome(task));
            release(task);
        }
        store_nil(result, to, task == 0);
        finish(ctx, &[], 0);
    }));
}
crate::swift_entry!(obuntu_aot_group_next_result, body_next_result);
/// Stores how `task` ended as a `Result` of type `md`.
pub fn store_result(md: u64, to: u64, task: u64, r: Result<u64, u64>) {
    match r {
        Ok(_) => {
            task::copy_result(task, r, to);
            enum_inject(md, to, 0);
        }
        Err(e) => {
            task::store_failure(generic_arg(md, 1), to, e);
            enum_inject(md, to, 1);
        }
    }
}

// The methods that only read it get the group itself as an argument.
extern "C" fn body_cancel_all(f: &mut SwiftFrame) {
    cancel_all(f.arg(0));
}
crate::swift_entry!(obuntu_aot_group_cancel_all, body_cancel_all);
extern "C" fn body_is_empty(f: &mut SwiftFrame) {
    f.ret1(is_empty(f.arg(0)) as u64);
}
crate::swift_entry!(obuntu_aot_group_is_empty, body_is_empty);

/// `with[Throwing]TaskGroup(of:returning:isolation:body:)`: arg0 = result, arg5-6 = body,
/// arg7 = the children's result type.
fn with_group(f: &mut SwiftFrame, throws: bool) {
    let (ctx, result) = (f.async_ctx, f.arg(0));
    // The storage, then the `TaskGroup` value the body gets.
    let storage = task_alloc(32 * 8 + 16);
    let value = storage + 32 * 8;
    initialize(storage, f.arg(7));
    wr64(value, storage);
    call_async(f.arg(5), ctx, f.arg(6), &[result, value], Box::new(move |r| {
        let g = at(storage);
        if throws && r.error != 0 {
            g.cancel_all();
        }
        wait_all(g, 0, Box::new(move |unasked| {
            release(unasked);
            destroy_group(storage);
            task_dealloc(storage);
            finish(ctx, &[], r.error);
        }));
    }));
}
extern "C" fn body_with_group(f: &mut SwiftFrame) {
    with_group(f, false);
}
crate::swift_entry!(obuntu_aot_with_group, body_with_group);
extern "C" fn body_with_throwing_group(f: &mut SwiftFrame) {
    with_group(f, true);
}
crate::swift_entry!(obuntu_aot_with_throwing_group, body_with_throwing_group);

/// One step of a group's async iterator, at `it`: the group, then whether it has ended.
pub fn iterator_next(it: u64, result: u64, after: impl FnOnce(u64) + 'static) {
    const FINISHED: u64 = 8;
    let g = at(rd64(it));
    let ty = g.result_type;
    if rd8(it + FINISHED) != 0 {
        store_nil(ty, result, true);
        return after(0);
    }
    next_result(g, result, move |error| {
        if error != 0 || is_nil(ty, result) {
            wr8(it + FINISHED, 1);
        }
        after(error);
    });
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    syms.extend([
        ("_swift_taskGroup_initialize", initialize as *const () as usize),
        ("_swift_taskGroup_destroy", destroy_group as *const () as usize),
        ("_swift_taskGroup_addPending", add_pending as *const () as usize),
        ("_swift_taskGroup_cancelAll", cancel_all as *const () as usize),
        ("_swift_taskGroup_isCancelled", is_cancelled as *const () as usize),
        ("_swift_taskGroup_isEmpty", is_empty as *const () as usize),
        ("_swift_taskGroup_wait_next_throwing", crate::swift_entry_addr!(obuntu_aot_group_wait_next)),
        ("_$sScG9cancelAllyyF", crate::swift_entry_addr!(obuntu_aot_group_cancel_all)),
        ("_$sScg9cancelAllyyF", crate::swift_entry_addr!(obuntu_aot_group_cancel_all)),
        ("_$sScG7isEmptySbvg", crate::swift_entry_addr!(obuntu_aot_group_is_empty)),
        ("_$sScg7isEmptySbvg", crate::swift_entry_addr!(obuntu_aot_group_is_empty)),
    ]);
    let next = crate::swift_entry_addr!(obuntu_aot_group_next);
    let all = crate::swift_entry_addr!(obuntu_aot_group_await_all);
    for (name, code) in [
        ("_$sScG4next9isolationxSgScA_pSgYi_tYaF", next),
        ("_$sScg4next9isolationxSgScA_pSgYi_tYaKF", next),
        ("_$sScG22awaitAllRemainingTasksyyYaF", all),
        ("_$sScG22awaitAllRemainingTasks9isolationyScA_pSgYi_tYaF", all),
        ("_$sScg22awaitAllRemainingTasksyyYaF", all),
        ("_$sScg10nextResults0B0Oyxq_GSgyYaKF", crate::swift_entry_addr!(obuntu_aot_group_next_result)),
        ("_$ss13withTaskGroup2of9returning9isolation4bodyq_xm_q_mScA_pSgYiq_ScGyxGzYaXEtYas8SendableRzr0_lF", crate::swift_entry_addr!(obuntu_aot_with_group)),
        ("_$ss21withThrowingTaskGroup2of9returning9isolation4bodyq_xm_q_mScA_pSgYiq_Scgyxs5Error_pGzYaKXEtYaKs8SendableRzr0_lF", crate::swift_entry_addr!(obuntu_aot_with_throwing_group)),
    ] {
        super::async_symbol(syms, name, code);
    }
}
