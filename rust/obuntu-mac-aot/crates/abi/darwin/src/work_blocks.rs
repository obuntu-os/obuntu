//! Blocks on dispatch queues, and blocks that can be waited for and called off
//! (`dispatch_block_create`).

use crate::guest_call;
use crate::sync::*;
use std::collections::HashMap;
use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

type Block = *mut c_void;

fn code(block: Block) -> usize {
    unsafe { *(block as *const usize).add(2) }
}
/// Runs a block. Nothing above a queue's callout can catch, so an exception that escapes goes to
/// what the program does with those nobody catches.
pub fn run_block(block: Block) {
    if block.is_null() || code(block) == 0 || guest_call::try_foreign(code(block), &[block as u64]).is_some() {
        return;
    }
    unsafe extern "C-unwind" fn go(block: *mut c_void) {
        let f: unsafe extern "C-unwind" fn(*mut c_void) = unsafe { std::mem::transmute(code(block)) };
        unsafe { f(block) };
    }
    #[cfg(target_arch = "x86_64")]
    guest_call::call_catching(go, block);
    #[cfg(not(target_arch = "x86_64"))]
    unsafe {
        go(block)
    };
}
extern "C" fn run_and_let_go(block: Block) {
    run_block(block);
    block_release(block);
}
extern "C" fn run_only(block: Block) {
    run_block(block);
}

pub extern "C" fn dispatch_async(queue: *mut c_void, block: Block) {
    if block.is_null() {
        return;
    }
    let submit = if is_barrier(block) { dispatch_barrier_async_f } else { dispatch_async_f };
    submit(queue, block_copy(block), run_and_let_go);
}
pub extern "C" fn dispatch_barrier_async(queue: *mut c_void, block: Block) {
    if !block.is_null() {
        dispatch_barrier_async_f(queue, block_copy(block), run_and_let_go);
    }
}
pub extern "C" fn dispatch_sync(queue: *mut c_void, block: Block) {
    if block.is_null() {
        return;
    }
    let submit = if is_barrier(block) { dispatch_barrier_sync_f } else { dispatch_sync_f };
    submit(queue, block, run_only);
}
pub extern "C" fn dispatch_barrier_sync(queue: *mut c_void, block: Block) {
    if !block.is_null() {
        dispatch_barrier_sync_f(queue, block, run_only);
    }
}
pub extern "C" fn dispatch_after(when: u64, queue: *mut c_void, block: Block) {
    if !block.is_null() {
        dispatch_after_f(when, queue, block_copy(block), run_and_let_go);
    }
}
pub extern "C" fn dispatch_group_async(group: *mut c_void, queue: *mut c_void, block: Block) {
    if block.is_null() {
        return;
    }
    if group.is_null() {
        return dispatch_async(queue, block);
    }
    extern "C" fn go(raw: *mut c_void) {
        let (group, block) = unsafe { *Box::from_raw(raw as *mut (usize, usize)) };
        run_and_let_go(block as Block);
        dispatch_group_leave(group as *mut c_void);
        dispatch_release(group as *mut c_void);
    }
    dispatch_retain(group);
    dispatch_group_enter(group);
    let submit = if is_barrier(block) { dispatch_barrier_async_f } else { dispatch_async_f };
    submit(queue, Box::into_raw(Box::new((group as usize, block_copy(block) as usize))) as *mut c_void, go);
}

// --- Blocks that can be waited for ---

/// Where the blocks that are on the heap say what they are, if there is an Objective-C runtime.
static HEAP_BLOCK: AtomicUsize = AtomicUsize::new(0);
pub fn set_heap_block_class(at: usize) {
    HEAP_BLOCK.store(at, Ordering::Release);
}
pub(crate) fn heap_block_class() -> usize {
    HEAP_BLOCK.load(Ordering::Acquire)
}

const NEEDS_FREE: i32 = 1 << 24;
const HAS_COPY_DISPOSE: i32 = 1 << 25;
/// `DISPATCH_BLOCK_BARRIER`.
const BARRIER: usize = 1;

/// A block that is known to have run, or to have been called off.
struct Watched {
    inner: usize,
    barrier: bool,
    cancelled: AtomicBool,
    done: Mutex<Done>,
    ran: Condvar,
}
#[derive(Default)]
struct Done {
    done: bool,
    /// Blocks to do then, and where.
    then: Vec<(usize, usize)>,
}
impl Drop for Watched {
    fn drop(&mut self) {
        block_release(self.inner as Block);
    }
}
#[repr(C)]
struct Literal {
    isa: usize,
    flags: AtomicI32,
    reserved: i32,
    code: extern "C" fn(*const Literal),
    about: &'static About,
    watched: Arc<Watched>,
}
#[repr(C)]
struct About {
    reserved: usize,
    size: usize,
    copy: extern "C" fn(*mut c_void, *const c_void),
    dispose: extern "C" fn(*mut Literal),
}
extern "C" fn never_copied(_: *mut c_void, _: *const c_void) {
    // It is on the heap from the start, where copying only counts.
}
extern "C" fn dispose(b: *mut Literal) {
    unsafe { std::ptr::drop_in_place(&raw mut (*b).watched) };
}
static ABOUT: About = About { reserved: 0, size: std::mem::size_of::<Literal>(), copy: never_copied, dispose };

extern "C" fn run_watched(b: *const Literal) {
    let w = unsafe { &*b }.watched.clone();
    if !w.cancelled.load(Ordering::Acquire) {
        run_block(w.inner as Block);
    }
    let then = {
        let mut d = w.done.lock().unwrap_or_else(|e| e.into_inner());
        d.done = true;
        std::mem::take(&mut d.then)
    };
    w.ran.notify_all();
    for (queue, block) in then {
        dispatch_async_f(queue as *mut c_void, block as Block, run_and_let_go);
        dispatch_release(queue as *mut c_void);
    }
}
fn watched<'a>(block: Block) -> Option<&'a Arc<Watched>> {
    let ours = !block.is_null() && block as usize & 7 == 0 && code(block) == run_watched as *const () as usize;
    ours.then(|| unsafe { &(*(block as *const Literal)).watched })
}
fn is_barrier(block: Block) -> bool {
    watched(block).is_some_and(|w| w.barrier)
}

pub extern "C" fn dispatch_block_create(flags: usize, block: Block) -> Block {
    extern "C" {
        fn malloc(size: usize) -> *mut c_void;
    }
    if block.is_null() {
        return std::ptr::null_mut();
    }
    let size = std::mem::size_of::<Literal>();
    let at = unsafe { malloc(crate::marks::room(size)) } as *mut Literal;
    if at.is_null() {
        return std::ptr::null_mut();
    }
    crate::marks::put(at as usize, size, "a dispatch block");
    let watched = Arc::new(Watched {
        inner: block_copy(block) as usize,
        barrier: flags & BARRIER != 0,
        cancelled: AtomicBool::new(false),
        done: Mutex::default(),
        ran: Condvar::new(),
    });
    let flags = AtomicI32::new(NEEDS_FREE | HAS_COPY_DISPOSE | 2);
    unsafe { at.write(Literal { isa: heap_block_class(), flags, reserved: 0, code: run_watched, about: &ABOUT, watched }) };
    at as Block
}
pub extern "C" fn dispatch_block_create_with_qos_class(flags: usize, _class: u32, _priority: c_int, block: Block) -> Block {
    dispatch_block_create(flags, block)
}
pub extern "C" fn dispatch_block_perform(_flags: usize, block: Block) {
    run_block(block);
}
pub extern "C" fn dispatch_block_cancel(block: Block) {
    if let Some(w) = watched(block) {
        w.cancelled.store(true, Ordering::Release);
    }
}
pub extern "C" fn dispatch_block_testcancel(block: Block) -> isize {
    watched(block).is_some_and(|w| w.cancelled.load(Ordering::Acquire)) as isize
}
/// Zero once it has run, something else when the time is up.
pub extern "C" fn dispatch_block_wait(block: Block, until: u64) -> isize {
    let Some(w) = watched(block) else { return 0 };
    let d = w.done.lock().unwrap_or_else(|e| e.into_inner());
    if until == u64::MAX {
        drop(w.ran.wait_while(d, |d| !d.done).unwrap_or_else(|e| e.into_inner()));
        return 0;
    }
    let (d, _) = w.ran.wait_timeout_while(d, dispatch_timeout_remaining(until), |d| !d.done).unwrap_or_else(|e| e.into_inner());
    !d.done as isize
}
pub extern "C" fn dispatch_block_notify(block: Block, queue: *mut c_void, then: Block) {
    let Some(w) = watched(block).filter(|_| !then.is_null()) else { return };
    let mut d = w.done.lock().unwrap_or_else(|e| e.into_inner());
    if d.done {
        drop(d);
        return dispatch_async(queue, then);
    }
    dispatch_retain(queue);
    d.then.push((queue as usize, block_copy(then) as usize));
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    type P = *const ();
    for (name, f) in [
        ("_dispatch_async", dispatch_async as P),
        ("_dispatch_barrier_async", dispatch_barrier_async as P),
        ("_dispatch_sync", dispatch_sync as P),
        ("_dispatch_async_and_wait", dispatch_sync as P),
        ("_dispatch_barrier_sync", dispatch_barrier_sync as P),
        ("_dispatch_barrier_async_and_wait", dispatch_barrier_sync as P),
        ("_dispatch_after", dispatch_after as P),
        ("_dispatch_group_async", dispatch_group_async as P),
        ("_dispatch_block_create", dispatch_block_create as P),
        ("_dispatch_block_create_with_qos_class", dispatch_block_create_with_qos_class as P),
        ("_dispatch_block_perform", dispatch_block_perform as P),
        ("_dispatch_block_cancel", dispatch_block_cancel as P),
        ("_dispatch_block_testcancel", dispatch_block_testcancel as P),
        ("_dispatch_block_wait", dispatch_block_wait as P),
        ("_dispatch_block_notify", dispatch_block_notify as P),
    ] {
        syms.insert(name, f as usize);
    }
}
