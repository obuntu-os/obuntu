//! `NSOperation` and `NSBlockOperation`.
//!
//! The base class keeps Foundation's state machine: an operation is ready when its
//! dependencies have finished; `-start` runs `-main` unless it was cancelled, then marks
//! the operation finished, wakes `-waitUntilFinished` callers and runs the completion block
//! on a background queue. Subclasses that override `-start` (asynchronous operations)
//! manage their own state, as on macOS.

use crate::collections::nsarray_from_vec;
use crate::payload::{add_class_method, add_method, define_class, payload_init_if_null};
use crate::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::blocks::{block_copy, block_release};
use obuntu_abi_objc::dispatch::{objc_autorelease, objc_msgSend, objc_release, objc_retain};
use obuntu_abi_objc::runtime::{objc_getClass, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::{c_char, c_void};
use std::sync::{Condvar, Mutex};

#[derive(Default)]
struct OpState {
    cancelled: bool,
    executing: bool,
    finished: bool,
    completion: usize,
    name: Option<String>,
    qos: isize,
    priority: isize,
    dependencies: Vec<usize>,
    blocks: Vec<usize>,
}

#[derive(Default)]
pub struct OpData {
    state: Mutex<OpState>,
    done: Condvar,
}

impl Drop for OpData {
    fn drop(&mut self) {
        let st = self.state.get_mut().unwrap();
        for d in st.dependencies.drain(..) {
            objc_release(d as *mut c_void);
        }
        for b in st.blocks.drain(..).chain((st.completion != 0).then_some(st.completion)) {
            block_release(b as *mut c_void);
        }
    }
}

fn data(obj: *mut c_void) -> Option<&'static OpData> {
    unsafe { payload_init_if_null::<OpData>(obj) }
}

fn call_block(block: usize, args: &[u64]) {
    if block < 0x1000 {
        return;
    }
    let invoke = unsafe { *((block as *const usize).add(2)) };
    if invoke >= 0x1000 {
        let mut all = vec![block as u64];
        all.extend_from_slice(args);
        obuntu_abi_darwin::guest_call::call_c(invoke, &all);
    }
}

fn key_change(obj: *mut c_void, key: &str, will: bool) {
    let k = nsstring_from_str(key);
    let sel = if will { "willChangeValueForKey:" } else { "didChangeValueForKey:" };
    objc_msgSend(obj, intern_sel(sel), k as usize, 0, 0, 0);
    objc_release(k);
}

fn get_bool(obj: *mut c_void, f: impl Fn(&OpState) -> bool) -> bool {
    data(obj).is_some_and(|d| f(&d.state.lock().unwrap()))
}

extern "C-unwind" fn op_init(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let _ = data(obj);
    obj
}

extern "C-unwind" fn op_main(_obj: *mut c_void, _sel: *const c_char) {}

extern "C" fn completion_trampoline(ctx: *mut c_void) {
    call_block(ctx as usize, &[]);
    block_release(ctx);
}

extern "C-unwind" fn op_start(obj: *mut c_void, _sel: *const c_char) {
    let Some(d) = data(obj) else { return };
    let cancelled = {
        let st = d.state.lock().unwrap();
        if st.finished || st.executing {
            return;
        }
        st.cancelled
    };
    if !cancelled {
        key_change(obj, "isExecuting", true);
        d.state.lock().unwrap().executing = true;
        key_change(obj, "isExecuting", false);
        objc_msgSend(obj, intern_sel("main"), 0, 0, 0, 0);
    }
    key_change(obj, "isExecuting", true);
    key_change(obj, "isFinished", true);
    let completion = {
        let mut st = d.state.lock().unwrap();
        st.executing = false;
        st.finished = true;
        std::mem::take(&mut st.completion)
    };
    d.done.notify_all();
    key_change(obj, "isFinished", false);
    key_change(obj, "isExecuting", false);
    if completion != 0 {
        complete_with(completion);
    }
}
fn complete_with(block: usize) {
    let q = obuntu_abi_darwin::sync::dispatch_get_global_queue(0, 0);
    obuntu_abi_darwin::sync::dispatch_async_f(q, block as *mut c_void, completion_trampoline);
}
/// An operation that ran by its own `start` has finished: runs what is to follow it.
pub(crate) fn ended(op: *mut c_void) {
    let Some(d) = data(op) else { return };
    let c = std::mem::take(&mut d.state.lock().unwrap().completion);
    d.done.notify_all();
    if c != 0 {
        complete_with(c);
    }
}

extern "C-unwind" fn op_cancel(obj: *mut c_void, _sel: *const c_char) {
    let Some(d) = data(obj) else { return };
    if d.state.lock().unwrap().cancelled {
        return;
    }
    key_change(obj, "isCancelled", true);
    d.state.lock().unwrap().cancelled = true;
    key_change(obj, "isCancelled", false);
}

extern "C-unwind" fn op_is_cancelled(obj: *mut c_void, _sel: *const c_char) -> bool {
    get_bool(obj, |s| s.cancelled)
}
extern "C-unwind" fn op_is_executing(obj: *mut c_void, _sel: *const c_char) -> bool {
    get_bool(obj, |s| s.executing)
}
extern "C-unwind" fn op_is_finished(obj: *mut c_void, _sel: *const c_char) -> bool {
    get_bool(obj, |s| s.finished)
}
extern "C-unwind" fn op_is_ready(obj: *mut c_void, _sel: *const c_char) -> bool {
    let deps = data(obj).map(|d| d.state.lock().unwrap().dependencies.clone()).unwrap_or_default();
    deps.into_iter().all(|dep| objc_msgSend(dep as *mut c_void, intern_sel("isFinished"), 0, 0, 0, 0) as usize & 0xff != 0)
}
extern "C-unwind" fn op_no(_obj: *mut c_void, _sel: *const c_char) -> bool {
    false
}

extern "C-unwind" fn op_wait(obj: *mut c_void, _sel: *const c_char) {
    let Some(d) = data(obj) else { return };
    // One with states of its own does not say here when it ends, and is asked now and then.
    let over = || objc_msgSend(obj, intern_sel("isFinished"), 0, 0, 0, 0) as usize & 0xff != 0;
    while !over() {
        let st = d.state.lock().unwrap();
        if !st.finished {
            drop(d.done.wait_timeout(st, std::time::Duration::from_millis(5)));
        }
    }
}

extern "C-unwind" fn op_completion(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    data(obj).map_or(std::ptr::null_mut(), |d| d.state.lock().unwrap().completion as *mut c_void)
}
extern "C-unwind" fn op_set_completion(obj: *mut c_void, _sel: *const c_char, block: *mut c_void) {
    let Some(d) = data(obj) else { return };
    let new = if block.is_null() { 0 } else { block_copy(block) as usize };
    let old = std::mem::replace(&mut d.state.lock().unwrap().completion, new);
    if old != 0 {
        block_release(old as *mut c_void);
    }
}

extern "C-unwind" fn op_name(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    match data(obj).and_then(|d| d.state.lock().unwrap().name.clone()) {
        Some(n) => objc_autorelease(nsstring_from_str(&n)),
        None => std::ptr::null_mut(),
    }
}
extern "C-unwind" fn op_set_name(obj: *mut c_void, _sel: *const c_char, name: *const c_void) {
    if let Some(d) = data(obj) {
        d.state.lock().unwrap().name = nsstring_to_string(name);
    }
}
extern "C-unwind" fn op_qos(obj: *mut c_void, _sel: *const c_char) -> isize {
    data(obj).map_or(-1, |d| d.state.lock().unwrap().qos)
}
extern "C-unwind" fn op_set_qos(obj: *mut c_void, _sel: *const c_char, v: isize) {
    if let Some(d) = data(obj) {
        d.state.lock().unwrap().qos = v;
    }
}
extern "C-unwind" fn op_priority(obj: *mut c_void, _sel: *const c_char) -> isize {
    data(obj).map_or(0, |d| d.state.lock().unwrap().priority)
}
extern "C-unwind" fn op_set_priority(obj: *mut c_void, _sel: *const c_char, v: isize) {
    if let Some(d) = data(obj) {
        d.state.lock().unwrap().priority = v;
    }
}
extern "C-unwind" fn op_add_dependency(obj: *mut c_void, _sel: *const c_char, dep: *mut c_void) {
    if let (Some(d), false) = (data(obj), dep.is_null()) {
        let mut st = d.state.lock().unwrap();
        if !st.dependencies.contains(&(dep as usize)) {
            st.dependencies.push(objc_retain(dep) as usize);
        }
    }
}
extern "C-unwind" fn op_remove_dependency(obj: *mut c_void, _sel: *const c_char, dep: *mut c_void) {
    if let Some(d) = data(obj) {
        let mut st = d.state.lock().unwrap();
        if let Some(i) = st.dependencies.iter().position(|&x| x == dep as usize) {
            st.dependencies.remove(i);
            drop(st);
            objc_release(dep);
        }
    }
}
extern "C-unwind" fn op_dependencies(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let deps = data(obj).map(|d| d.state.lock().unwrap().dependencies.clone()).unwrap_or_default();
    objc_autorelease(nsarray_from_vec(deps.into_iter().map(|p| p as *mut c_void).collect()))
}

// --- NSBlockOperation ---

extern "C-unwind" fn blockop_with_block(cls: *const ObjcClass, _sel: *const c_char, block: *mut c_void) -> *mut c_void {
    let op = objc_msgSend(cls as *mut c_void, intern_sel("alloc"), 0, 0, 0, 0);
    let op = objc_msgSend(op, intern_sel("init"), 0, 0, 0, 0);
    blockop_add(op, std::ptr::null(), block);
    objc_autorelease(op)
}
extern "C-unwind" fn blockop_add(obj: *mut c_void, _sel: *const c_char, block: *mut c_void) {
    if let (Some(d), false) = (data(obj), block.is_null()) {
        d.state.lock().unwrap().blocks.push(block_copy(block) as usize);
    }
}
extern "C-unwind" fn blockop_main(obj: *mut c_void, _sel: *const c_char) {
    let blocks = data(obj).map(|d| d.state.lock().unwrap().blocks.clone()).unwrap_or_default();
    for b in blocks {
        call_block(b, &[]);
    }
}
extern "C-unwind" fn blockop_blocks(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let blocks = data(obj).map(|d| d.state.lock().unwrap().blocks.clone()).unwrap_or_default();
    objc_autorelease(nsarray_from_vec(blocks.into_iter().map(|p| p as *mut c_void).collect()))
}

pub fn register() {
    let nsobject = objc_getClass(c"NSObject".as_ptr()) as *const ObjcClass;
    let op = define_class::<OpData>("NSOperation", nsobject);
    for (sel, imp) in [
        ("init", op_init as *const c_void),
        ("start", op_start as *const c_void),
        ("main", op_main as *const c_void),
        ("cancel", op_cancel as *const c_void),
        ("isCancelled", op_is_cancelled as *const c_void),
        ("isExecuting", op_is_executing as *const c_void),
        ("isFinished", op_is_finished as *const c_void),
        ("isReady", op_is_ready as *const c_void),
        ("isConcurrent", op_no as *const c_void),
        ("isAsynchronous", op_no as *const c_void),
        ("waitUntilFinished", op_wait as *const c_void),
        ("completionBlock", op_completion as *const c_void),
        ("setCompletionBlock:", op_set_completion as *const c_void),
        ("name", op_name as *const c_void),
        ("setName:", op_set_name as *const c_void),
        ("qualityOfService", op_qos as *const c_void),
        ("setQualityOfService:", op_set_qos as *const c_void),
        ("queuePriority", op_priority as *const c_void),
        ("setQueuePriority:", op_set_priority as *const c_void),
        ("addDependency:", op_add_dependency as *const c_void),
        ("removeDependency:", op_remove_dependency as *const c_void),
        ("dependencies", op_dependencies as *const c_void),
    ] {
        add_method(op, sel, imp);
    }
    let bop = define_class::<OpData>("NSBlockOperation", op);
    add_class_method(bop, "blockOperationWithBlock:", blockop_with_block as *const c_void);
    add_method(bop, "addExecutionBlock:", blockop_add as *const c_void);
    add_method(bop, "executionBlocks", blockop_blocks as *const c_void);
    add_method(bop, "main", blockop_main as *const c_void);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operations_run_cancel_and_finish() {
        crate::init_foundation_classes();
        let cls = objc_getClass(c"NSOperation".as_ptr()) as *mut c_void;
        let op = objc_msgSend(objc_msgSend(cls, intern_sel("alloc"), 0, 0, 0, 0), intern_sel("init"), 0, 0, 0, 0);
        assert!(!op_is_finished(op, std::ptr::null()));
        let other = objc_msgSend(objc_msgSend(cls, intern_sel("alloc"), 0, 0, 0, 0), intern_sel("init"), 0, 0, 0, 0);
        op_add_dependency(op, std::ptr::null(), other);
        assert!(!op_is_ready(op, std::ptr::null()));
        objc_msgSend(other, intern_sel("start"), 0, 0, 0, 0);
        assert!(op_is_ready(op, std::ptr::null()));
        op_cancel(op, std::ptr::null());
        objc_msgSend(op, intern_sel("start"), 0, 0, 0, 0);
        assert!(op_is_cancelled(op, std::ptr::null()) && op_is_finished(op, std::ptr::null()));
        op_wait(op, std::ptr::null());
    }
}
