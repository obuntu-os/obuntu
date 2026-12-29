//! `NSOperationQueue`: starts operations when they are ready, most important first and no more at
//! once than it may, and knows them until they have finished, however they do that.

use crate::payload::{add_class_method, add_method, alloc_with_payload, define_class, get_class, payload_init_if_null, pin_immortal};
use crate::support::*;
use obuntu_abi_darwin::queues::dispatch_async_f;
use obuntu_abi_darwin::sync::{dispatch_get_global_queue, dispatch_get_main_queue, dispatch_release, dispatch_retain};
use obuntu_abi_objc::runtime::{class_getMethodImplementation, objc_release, object_getClass};
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::c_void;
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};

struct Item {
    op: Held,
    started: bool,
    /// Runs alone: after all before it, and before all after it.
    barrier: bool,
    /// What it, or something it waits for, is observed for.
    watched: Vec<(Held, &'static str)>,
}
#[derive(Default)]
struct State {
    items: Vec<Item>,
    running: usize,
    most: isize,
    suspended: bool,
    quality: isize,
    name: Option<String>,
    underlying: usize,
    watcher: Held,
}
struct Queue {
    state: Mutex<State>,
    empty: Condvar,
    main: bool,
}
const AS_MANY_AS_GOOD: isize = -1;
impl Default for Queue {
    fn default() -> Self {
        Self { state: Mutex::new(State { most: AS_MANY_AS_GOOD, quality: -1, ..Default::default() }), empty: Condvar::new(), main: false }
    }
}
impl Drop for Queue {
    fn drop(&mut self) {
        let u = self.state.get_mut().unwrap_or_else(|e| e.into_inner()).underlying;
        if u != 0 {
            dispatch_release(u as *mut c_void);
        }
    }
}
fn queue(q: Id) -> Option<&'static Queue> {
    // SAFETY: a queue is kept by what is in it, and by who calls.
    unsafe { payload_init_if_null::<Queue>(q) }.map(|q| &*q)
}
fn state(q: &Queue) -> MutexGuard<'_, State> {
    q.state.lock().unwrap_or_else(|e| e.into_inner())
}

thread_local!(static CURRENT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

/// Whether an operation is over once `start` returns, as those are that do not say otherwise.
fn is_plain(op: Id) -> bool {
    let of = |c, m: &str| class_getMethodImplementation(c, intern_sel(m));
    let (mine, base) = (object_getClass(op), get_class("NSOperation"));
    ["start", "isFinished", "isReady", "isAsynchronous", "isConcurrent"].iter().all(|m| of(mine, m) == of(base, m))
}
fn watch(q: Id, at: &Queue, o: Id, key: &'static str) -> (Held, &'static str) {
    let w = {
        let mut s = state(at);
        if s.watcher.get().is_null() {
            let w = send(class("_ObuntuQueueWatcher"), "new", &[]);
            with::<Weak, _>(w, |to| *to = Weak::new(q));
            s.watcher = Held::new(w);
            objc_release(w);
        }
        s.watcher.get()
    };
    send(o, "addObserver:forKeyPath:options:context:", &[w as usize, text(key) as usize, 0, 0]);
    (Held::new(o), key)
}
extern "C-unwind" fn saw(w: Id, _: Sel, key: Id, of: Id, _change: Id, _context: P) {
    let q = with::<Weak, _>(w, |q| q.get());
    let Some(at) = queue(q) else { return };
    let finished = string(key).as_deref() == Some("isFinished") && state(at).items.iter().any(|i| i.op.get() == of && i.started) && asks(of, "isFinished", &[]);
    if finished {
        done(q, at, of);
    }
    pump(q, at);
}
fn enter(q: Id, op: Id, barrier: bool) {
    let Some(at) = queue(q) else { return };
    let mut watched = Vec::new();
    if !is_plain(op) {
        watched.extend(["isFinished", "isReady"].map(|k| watch(q, at, op, k)));
    }
    for d in list(send(op, "dependencies", &[])) {
        if !asks(d, "isFinished", &[]) {
            watched.push(watch(q, at, d, "isFinished"));
        }
    }
    crate::kvc::changes(q, "operationCount");
    state(at).items.push(Item { op: Held::new(op), started: false, barrier, watched });
    // For as long as there is something in it.
    objc_retain(q);
    crate::kvc::changed(q, "operationCount");
    pump(q, at);
}
/// Starts what may start.
fn pump(q: Id, at: &Queue) {
    loop {
        let candidates: Vec<Held> = {
            let s = state(at);
            if s.suspended || s.most >= 0 && s.running as isize >= s.most {
                return;
            }
            let free = s.items.iter().position(|i| i.barrier).unwrap_or(s.items.len());
            let first = s.items.first().is_some_and(|i| i.barrier && !i.started) as usize;
            s.items[..free.max(first)].iter().filter(|i| !i.started).map(|i| i.op.clone()).collect()
        };
        // Asked without the lock: an app's own operation may answer with anything.
        let mut best: Option<(isize, Held)> = None;
        for op in candidates {
            if asks(op.get(), "isReady", &[]) || asks(op.get(), "isCancelled", &[]) {
                let p = send(op.get(), "queuePriority", &[]) as isize;
                if best.as_ref().is_none_or(|b| p > b.0) {
                    best = Some((p, op));
                }
            }
        }
        let Some((_, op)) = best else { return };
        let to = {
            let mut s = state(at);
            if s.suspended || s.most >= 0 && s.running as isize >= s.most {
                return;
            }
            // Another thread may have been quicker.
            let Some(i) = s.items.iter_mut().find(|i| i.op.get() == op.get() && !i.started) else { continue };
            i.started = true;
            s.running += 1;
            match (s.underlying, at.main) {
                (0, true) => dispatch_get_main_queue(),
                (0, false) => dispatch_get_global_queue(quality(s.quality, send(op.get(), "qualityOfService", &[]) as isize), 0),
                (u, _) => u as *mut c_void,
            }
        };
        let work = Box::into_raw(Box::new((Held::new(q), op)));
        dispatch_async_f(to, work.cast(), run);
    }
}
/// `NSQualityOfService` is `qos_class_t` but for what is not said.
fn quality(of_queue: isize, of_op: isize) -> isize {
    [of_op, of_queue].into_iter().find(|&q| q > 0).unwrap_or(0)
}
extern "C" fn run(work: *mut c_void) {
    // SAFETY: made by `pump`, once.
    let (q, op) = *unsafe { Box::from_raw(work.cast::<(Held, Held)>()) };
    let _ = obuntu_abi_darwin::gs_tls::ensure_darwin_gs_tls();
    pooled(|| {
        let (q, op) = (q.get(), op.get());
        let before = CURRENT.with(|c| c.replace(q as usize));
        send(op, "start", &[]);
        CURRENT.with(|c| c.set(before));
        let Some(at) = queue(q) else { return };
        if asks(op, "isFinished", &[]) {
            done(q, at, op);
            pump(q, at);
        }
    });
}
fn done(q: Id, at: &Queue, op: Id) {
    crate::kvc::changes(q, "operationCount");
    let gone = {
        let mut s = state(at);
        match s.items.iter().position(|i| i.op.get() == op && i.started) {
            Some(i) => {
                s.running -= 1;
                Some((s.items.remove(i), s.watcher.clone()))
            }
            None => None,
        }
    };
    crate::kvc::changed(q, "operationCount");
    let Some((item, w)) = gone else { return };
    crate::operation::ended(op);
    for (o, k) in &item.watched {
        send(o.get(), "removeObserver:forKeyPath:", &[w.get() as usize, text(k) as usize]);
    }
    if state(at).items.is_empty() {
        at.empty.notify_all();
    }
    drop(item);
    objc_autorelease(q);
}

extern "C-unwind" fn add_op(q: Id, _: Sel, op: Id) {
    if !op.is_null() {
        enter(q, op, false);
    }
}
extern "C-unwind" fn add_block(q: Id, _: Sel, block: Id) {
    if !block.is_null() {
        enter(q, send(class("NSBlockOperation"), "blockOperationWithBlock:", &[block as usize]), false);
    }
}
extern "C-unwind" fn add_barrier(q: Id, _: Sel, block: Id) {
    if !block.is_null() {
        enter(q, send(class("NSBlockOperation"), "blockOperationWithBlock:", &[block as usize]), true);
    }
}
extern "C-unwind" fn add_all(q: Id, _: Sel, ops: Id, wait: bool) {
    let all = list(ops);
    all.iter().for_each(|&o| enter(q, o, false));
    if wait {
        for &o in &all {
            send(o, "waitUntilFinished", &[]);
        }
    }
}
extern "C-unwind" fn wait_all(q: Id, _: Sel) {
    let Some(at) = queue(q) else { return };
    if at.main && obuntu_abi_darwin::runloop::is_main_thread() {
        // Only this thread can do them.
        while !state(at).items.is_empty() {
            obuntu_abi_darwin::runloop::cf_runloop_run_in_mode(std::ptr::null(), 0.005, true);
        }
        return;
    }
    let mut s = state(at);
    while !s.items.is_empty() {
        s = at.empty.wait(s).unwrap_or_else(|e| e.into_inner());
    }
}
extern "C-unwind" fn cancel_all(q: Id, s: Sel) {
    for o in list(operations(q, s)) {
        send(o, "cancel", &[]);
    }
    if let Some(at) = queue(q) {
        pump(q, at);
    }
}
extern "C-unwind" fn operations(q: Id, _: Sel) -> Id {
    array(queue(q).map_or(Vec::new(), |at| state(at).items.iter().map(|i| i.op.get()).collect()))
}
extern "C-unwind" fn count(q: Id, _: Sel) -> usize {
    queue(q).map_or(0, |at| state(at).items.len())
}
extern "C-unwind" fn most(q: Id, _: Sel) -> isize {
    queue(q).map_or(AS_MANY_AS_GOOD, |at| state(at).most)
}
extern "C-unwind" fn set_most(q: Id, _: Sel, n: isize) {
    if let Some(at) = queue(q).filter(|q| !q.main) {
        state(at).most = n;
        pump(q, at);
    }
}
extern "C-unwind" fn suspended(q: Id, _: Sel) -> bool {
    queue(q).is_some_and(|at| state(at).suspended)
}
extern "C-unwind" fn set_suspended(q: Id, _: Sel, on: bool) {
    if let Some(at) = queue(q) {
        state(at).suspended = on;
        pump(q, at);
    }
}
extern "C-unwind" fn quality_of(q: Id, _: Sel) -> isize {
    queue(q).map_or(-1, |at| state(at).quality)
}
extern "C-unwind" fn set_quality(q: Id, _: Sel, n: isize) {
    if let Some(at) = queue(q) {
        state(at).quality = n;
    }
}
extern "C-unwind" fn name(q: Id, _: Sel) -> Id {
    let n = queue(q).and_then(|at| state(at).name.clone());
    text(&n.unwrap_or_else(|| format!("NSOperationQueue {q:p}")))
}
extern "C-unwind" fn set_name(q: Id, _: Sel, n: Id) {
    if let Some(at) = queue(q) {
        state(at).name = string(n);
    }
}
extern "C-unwind" fn underlying(q: Id, _: Sel) -> *mut c_void {
    queue(q).map_or(NIL, |at| if at.main { dispatch_get_main_queue() } else { state(at).underlying as *mut c_void })
}
extern "C-unwind" fn set_underlying(q: Id, _: Sel, to: *mut c_void) {
    let Some(at) = queue(q) else { return };
    if !to.is_null() {
        dispatch_retain(to);
    }
    let old = std::mem::replace(&mut state(at).underlying, to as usize);
    if old != 0 {
        dispatch_release(old as *mut c_void);
    }
}
extern "C-unwind" fn queue_init(q: Id, _: Sel) -> Id {
    let _ = queue(q);
    q
}
extern "C-unwind" fn main_queue(_: Id, _: Sel) -> Id {
    static MAIN: OnceLock<usize> = OnceLock::new();
    *MAIN.get_or_init(|| {
        let mut q = Queue::default();
        q.main = true;
        {
            let mut s = state(&q);
            (s.most, s.name) = (1, Some("NSOperationQueue Main Queue".into()));
        }
        pin_immortal(alloc_with_payload(get_class("NSOperationQueue"), q)) as usize
    }) as Id
}
extern "C-unwind" fn current_queue(c: Id, s: Sel) -> Id {
    match CURRENT.with(|c| c.get()) {
        0 if obuntu_abi_darwin::runloop::is_main_thread() => main_queue(c, s),
        q => q as Id,
    }
}

pub(crate) fn register() {
    let c = define_class::<Queue>("NSOperationQueue", std::ptr::null());
    add_class_method(c, "mainQueue", main_queue as P);
    add_class_method(c, "currentQueue", current_queue as P);
    for (s, f) in [
        ("init", queue_init as P),
        ("addOperation:", add_op as P),
        ("addOperationWithBlock:", add_block as P),
        ("addBarrierBlock:", add_barrier as P),
        ("addOperations:waitUntilFinished:", add_all as P),
        ("waitUntilAllOperationsAreFinished", wait_all as P),
        ("cancelAllOperations", cancel_all as P),
        ("operations", operations as P),
        ("operationCount", count as P),
        ("maxConcurrentOperationCount", most as P),
        ("setMaxConcurrentOperationCount:", set_most as P),
        ("isSuspended", suspended as P),
        ("setSuspended:", set_suspended as P),
        ("qualityOfService", quality_of as P),
        ("setQualityOfService:", set_quality as P),
        ("name", name as P),
        ("setName:", set_name as P),
        ("underlyingQueue", underlying as P),
        ("setUnderlyingQueue:", set_underlying as P),
    ] {
        add_method(c, s, f);
    }
    let w = define::<Weak>("_ObuntuQueueWatcher", "NSObject");
    methods(w, &[("observeValueForKeyPath:ofObject:change:context:", saw as P)]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::props::{properties, Kind};
    use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};
    use std::time::Duration;

    static ORDER: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    static NOW: AtomicIsize = AtomicIsize::new(0);
    static MOST: AtomicIsize = AtomicIsize::new(0);
    extern "C-unwind" fn note(o: Id, _: Sel) {
        MOST.fetch_max(NOW.fetch_add(1, Ordering::AcqRel) + 1, Ordering::AcqRel);
        std::thread::sleep(Duration::from_millis(3));
        ORDER.lock().unwrap().push(send(o, "number", &[]) as usize);
        NOW.fetch_sub(1, Ordering::AcqRel);
    }
    /// One that goes on after `start` returns.
    static LATER_DONE: AtomicUsize = AtomicUsize::new(0);
    extern "C-unwind" fn later_start(o: Id, _: Sel) {
        let (kept, at) = (Held::new(o), o as usize);
        std::thread::spawn(move || {
            let _kept = kept;
            std::thread::sleep(Duration::from_millis(30));
            let o = at as Id;
            pooled(|| {
                send(o, "willChangeValueForKey:", &[text("isFinished") as usize]);
                send(o, "setOver:", &[1]);
                LATER_DONE.fetch_add(1, Ordering::AcqRel);
                send(o, "didChangeValueForKey:", &[text("isFinished") as usize]);
            });
        });
    }
    extern "C-unwind" fn later_finished(o: Id, _: Sel) -> bool {
        asks(o, "over", &[])
    }
    #[test]
    fn dependencies_limits_and_late_ends_are_kept() {
        crate::init_foundation_classes();
        let c = define::<()>("_ObuntuTestOp", "NSOperation");
        methods(c, &[("main", note as P)]);
        properties(c as *mut _, Kind::Int, &["number"]);
        let l = define::<()>("_ObuntuTestLaterOp", "NSOperation");
        methods(l, &[("start", later_start as P), ("isFinished", later_finished as P)]);
        properties(l as *mut _, Kind::Int, &["over"]);
        pooled(|| {
            let q = objc_autorelease(send(class("NSOperationQueue"), "new", &[]));
            send(q, "setMaxConcurrentOperationCount:", &[2]);
            let op = |n| {
                let o = objc_autorelease(send(c, "new", &[]));
                send(o, "setNumber:", &[n]);
                o
            };
            let all: Vec<Id> = (0..8).map(op).collect();
            let late = objc_autorelease(send(l, "new", &[]));
            // The first waits for the last, and that for one that ends late.
            send(all[0], "addDependency:", &[all[7] as usize]);
            send(all[7], "addDependency:", &[late as usize]);
            for &o in &all {
                send(q, "addOperation:", &[o as usize]);
            }
            send(q, "addOperation:", &[late as usize]);
            assert_eq!(asks(all[7], "isFinished", &[]), false);
            send(q, "waitUntilAllOperationsAreFinished", &[]);
            let o = ORDER.lock().unwrap().clone();
            assert_eq!((o.len(), o[6], o[7], LATER_DONE.load(Ordering::Acquire)), (8, 7, 0, 1), "{o:?}");
            assert!(MOST.load(Ordering::Acquire) <= 2);
            assert_eq!(send(q, "operationCount", &[]) as usize, 0);
        });
    }
}
