//! Schedulers and the operators that use them: `receive(on:)`, `debounce`, `throttle`, `delay`
//! and `timeout`, plus `DispatchQueue`, `RunLoop` and `OperationQueue` as `Scheduler`s.
//!
//! A dispatch queue runs work on that queue, a run loop on its thread, an operation queue as
//! an operation. Any other scheduler (an app's own, like a type-erased one) is driven through
//! its `Scheduler` witnesses, on its own clock.

use super::core::*;
use super::multi::{fail0, out0, Hub, Port};
use super::protocols::*;
use super::relay::InOrder;
use super::sources::message;
use super::subscribers::{cancellable_existential, cancellable_with};
use super::types::*;
use crate::metadata::{self, MetadataResponse};
use crate::rt::*;
use crate::stdlib_collections as stdlib_protocols;
use crate::swiftcc::SwiftFrame;
use crate::{conformance, gtype};
use obuntu_abi_darwin::{gs_tls, runloop, sync};
use obuntu_abi_objc::runtime::{class_getName, class_getSuperclass, objc_allocateClassPair, objc_getClass, objc_registerClassPair, ObjcClass};
use std::collections::{BinaryHeap, HashMap};
use std::ffi::{c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

type Job = Box<dyn FnOnce() + Send>;

// ---------------------------------------------------------------- timer thread

struct Timed {
    at: Instant,
    seq: u64,
    job: Job,
}
impl PartialEq for Timed {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o).is_eq()
    }
}
impl Eq for Timed {}
impl PartialOrd for Timed {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Timed {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        // A max-heap: the earliest deadline is the greatest.
        o.at.cmp(&self.at).then(o.seq.cmp(&self.seq))
    }
}

struct Timers {
    waiting: Mutex<(BinaryHeap<Timed>, u64)>,
    changed: Condvar,
}

fn timers() -> &'static Timers {
    static T: OnceLock<&'static Timers> = OnceLock::new();
    T.get_or_init(|| {
        let t: &'static Timers = Box::leak(Box::new(Timers { waiting: Mutex::new((BinaryHeap::new(), 0)), changed: Condvar::new() }));
        // The jobs may run app code, so the thread has what app threads have.
        let started = gs_tls::spawn_named("combine-timers", move || loop {
            let job = {
                let mut g = lock(&t.waiting);
                loop {
                    let now = Instant::now();
                    match g.0.peek() {
                        Some(next) if next.at <= now => break,
                        Some(next) => {
                            let wait = next.at - now;
                            g = t.changed.wait_timeout(g, wait).unwrap_or_else(|e| e.into_inner()).0;
                        }
                        None => g = t.changed.wait(g).unwrap_or_else(|e| e.into_inner()),
                    }
                }
                g.0.pop().map(|timed| timed.job)
            };
            if let Some(job) = job {
                job();
            }
        });
        if let Err(e) = started {
            fatal(&format!("cannot start the timer thread: {e}"));
        }
        t
    })
}

/// Runs `job` on the timer thread once `delay` has passed.
pub fn after(delay: Duration, job: impl FnOnce() + Send + 'static) {
    let t = timers();
    let mut g = lock(&t.waiting);
    g.1 += 1;
    let seq = g.1;
    g.0.push(Timed { at: Instant::now() + delay, seq, job: Box::new(job) });
    t.changed.notify_one();
}

// ---------------------------------------------------------------- native schedulers

/// Runs `job` on dispatch queue `queue`.
fn on_queue(queue: u64, job: impl FnOnce() + Send + 'static) {
    extern "C" fn run(context: *mut c_void) {
        let job = unsafe { Box::from_raw(context as *mut Job) };
        job();
    }
    let job: Box<Job> = Box::new(Box::new(job));
    sync::dispatch_async_f(queue as *mut c_void, Box::into_raw(job) as *mut c_void, run);
}
/// An Objective-C block that runs `job` once.
fn with_block(job: impl FnOnce() + Send + 'static, use_: impl FnOnce(u64)) {
    let job = Mutex::new(Some(job));
    let block = obuntu_abi_objc::blocks::host_block(0, move |_| {
        let job = lock(&job).take();
        if let Some(job) = job {
            job();
        }
    });
    use_(block as u64);
    obuntu_abi_objc::blocks::block_release(block);
}
/// Runs `job` on run loop `run_loop` (an `NSRunLoop`).
pub fn on_run_loop(run_loop: u64, job: impl FnOnce() + Send + 'static) {
    let cf = match run_loop {
        0 => runloop::cf_runloop_get_main() as u64,
        rl => message(rl, "getCFRunLoop", [0; 4]),
    };
    with_block(job, |block| runloop::cf_runloop_perform_block(cf as *mut c_void, std::ptr::null(), block as *mut c_void));
}
fn on_operation_queue(queue: u64, job: impl FnOnce() + Send + 'static) {
    with_block(job, |block| {
        message(queue, "addOperationWithBlock:", [block, 0, 0, 0]);
    });
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Dispatch,
    RunLoop,
    Operations,
}
const KINDS: [(Kind, &str); 3] = [(Kind::Dispatch, "OS_dispatch_queue"), (Kind::RunLoop, "NSRunLoop"), (Kind::Operations, "NSOperationQueue")];

impl Kind {
    /// Which native scheduler type `ty` is (or derives from).
    fn of(ty: u64) -> Option<Kind> {
        if kind(ty) != metadata::KIND_OBJC_CLASS_WRAPPER {
            return None;
        }
        let mut class = rd64(ty + 8) as *const ObjcClass;
        while !class.is_null() {
            let name = unsafe { CStr::from_ptr(class_getName(class)) }.to_string_lossy();
            if let Some(k) = KINDS.iter().find(|k| k.1 == name) {
                return Some(k.0);
            }
            class = class_getSuperclass(class);
        }
        None
    }
    fn run(self, object: u64, job: impl FnOnce() + Send + 'static) {
        match self {
            Kind::Dispatch => on_queue(object, job),
            Kind::RunLoop => on_run_loop(object, job),
            Kind::Operations => on_operation_queue(object, job),
        }
    }
    /// The scheduler's current time as its `SchedulerTimeType` stores it: a `DispatchTime`, or
    /// a `Date`'s seconds.
    fn now(self) -> u64 {
        match self {
            Kind::Dispatch => sync::dispatch_time(0, 0),
            _ => runloop::cf_absolute_time_now().to_bits(),
        }
    }
    /// How long until the scheduler time at `date`.
    fn until(self, date: u64) -> Duration {
        match self {
            Kind::Dispatch => Duration::from_nanos(rd64(date).saturating_sub(self.now())),
            _ => seconds(f64::from_bits(rd64(date)) - runloop::cf_absolute_time_now()),
        }
    }
    /// The duration of the `Stride` at `p`: nanoseconds, or seconds.
    fn stride(self, p: u64) -> Duration {
        match self {
            Kind::Dispatch => Duration::from_nanos((rd64(p) as i64).max(0) as u64),
            _ => seconds(f64::from_bits(rd64(p))),
        }
    }
}
fn seconds(s: f64) -> Duration {
    // Dates far in the future stay far in the future.
    Duration::from_secs_f64(if s.is_nan() { 0.0 } else { s.clamp(0.0, 1e9) })
}

// ---------------------------------------------------------------- any scheduler

/// A scheduler value the engine can run work on.
struct Sched {
    kind: Option<Kind>,
    value: Val,
    wt: u64,
}

impl Sched {
    fn new(ty: u64, p: u64, wt: u64) -> Arc<Sched> {
        let wt = if wt != 0 { wt } else { conforms(ty, proto_scheduler()) };
        let kind = Kind::of(ty);
        if kind == Some(Kind::Dispatch) {
            sync::dispatch_retain(rd64(p) as *mut c_void);
        }
        Arc::new(Sched { kind, value: Val::copy(ty, p), wt })
    }
    fn call(&self, requirement: &str, args: &[u64], out: u64) {
        let mut all = args.to_vec();
        all.extend([self.value.md(), self.wt]);
        call(witness(self.wt, requirement), self.value.p(), out, &all);
    }
    /// Runs `job` as soon as the scheduler can.
    fn run(&self, job: impl FnOnce() + Send + 'static) {
        match self.kind {
            Some(k) => k.run(rd64(self.value.p()), job),
            None => with_closure(job, |f, ctx| self.call(SCHED_RUN, &[self.no_options().p(), f, ctx], 0)),
        }
    }
    /// Runs `job` after the time the stride `delay` stands for on this scheduler.
    fn run_after(self: &Arc<Self>, delay: &Val, job: impl FnOnce() + Send + 'static) {
        if let Some(k) = self.kind {
            let me = self.clone();
            return after(k.stride(delay.p()), move || me.run(job));
        }
        let t = Times::of(self.value.md(), self.wt);
        let now = Val::make(t.time, |out| self.call(SCHED_NOW, &[], out));
        let when = Val::make(t.time, |out| {
            call(t.advanced, now.p(), out, &[delay.p(), t.time, t.strideable]);
        });
        let tolerance = Val::make(t.stride, |out| self.call(SCHED_MIN_TOLERANCE, &[], out));
        with_closure(job, |f, ctx| self.after(&when, &tolerance, f, ctx));
    }
    /// The scheduler's own `schedule(after:tolerance:options:_:)`.
    fn after(&self, when: &Val, tolerance: &Val, f: u64, ctx: u64) {
        self.call(SCHED_AFTER, &[when.p(), tolerance.p(), self.no_options().p(), f, ctx], 0);
    }
    /// `SchedulerOptions?.none`.
    fn no_options(&self) -> Val {
        let options = assoc(self.value.md(), self.wt, SCHED_OPTIONS);
        Val::make(optional_of(options), |p| store_nil(options, p, true))
    }
}
impl Drop for Sched {
    fn drop(&mut self) {
        if self.kind == Some(Kind::Dispatch) {
            sync::dispatch_release(rd64(self.value.p()) as *mut c_void);
        }
    }
}

/// Gives `use_` a Swift `() -> Void` that runs `job` the first time it is called.
fn with_closure(job: impl FnOnce() + Send + 'static, use_: impl FnOnce(u64, u64)) {
    let job = Mutex::new(Some(job));
    let (f, ctx) = swift_closure(move |_| {
        let job = lock(&job).take();
        if let Some(job) = job {
            job();
        }
    });
    use_(f, ctx);
    release(ctx);
}

/// A scheduler's time types.
struct Times {
    time: u64,
    stride: u64,
    strideable: u64,
    /// `advanced(by:)` of the time type.
    advanced: u64,
}
impl Times {
    fn of(ty: u64, wt: u64) -> Times {
        let time = assoc(ty, wt, SCHED_TIME);
        let strideable = assoc_conformance(ty, wt, time, SCHED_TIME_STRIDEABLE);
        if strideable == 0 {
            fatal(&format!("the time type of {} is not Strideable", type_name(ty)));
        }
        let requirement = stdlib_protocols::requirement("_$s6StrideSxTl");
        let base = requirement - 8 * stdlib_protocols::slot("_$s6StrideSxTl");
        let stride = metadata::swift_getAssociatedTypeWitness(0, strideable as _, time as _, base as _, requirement as _).value as u64;
        let advanced = rd64(strideable + 8 * stdlib_protocols::slot("_$sSx8advanced2byx6StrideQz_tFTq") as u64);
        Times { time, stride, strideable, advanced }
    }
}
/// `S.SchedulerTimeType.Stride` of scheduler type `ty`.
fn stride_type(ty: u64) -> u64 {
    Times::of(ty, conforms(ty, proto_scheduler())).stride
}

// ---------------------------------------------------------------- operators

enum Event {
    Value(Val),
    End(Completion),
}
fn give(hub: &Arc<Hub>, e: Event) {
    match e {
        Event::Value(v) => hub.emit(v),
        Event::End(c) => hub.finish(c),
    }
}

/// `receive(on:)` (no `delay`) and `delay`: every event, in order, on the scheduler.
struct MovedPub {
    up: AnyPub,
    sched: Arc<Sched>,
    delay: Option<Val>,
}
impl Pub for MovedPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        let hub = Hub::new(s);
        let queue = InOrder::new();
        let (hub2, sched, delay) = (hub.clone(), self.sched.clone(), self.delay.clone());
        let pass = Arc::new(move |e: Event| {
            queue.push(e);
            let (queue, hub) = (queue.clone(), hub2.clone());
            let job = move || queue.deliver(move |e| give(&hub, e));
            match &delay {
                Some(d) => sched.run_after(d, job),
                None => sched.run(job),
            }
        });
        let pass2 = pass.clone();
        Port::attach(&hub, &self.up, UNLIMITED, move |v| pass(Event::Value(v)), move |c| pass2(Event::End(c)));
        hub.start();
    }
}

/// `debounce`: a value goes out once the interval passed without a newer one.
struct DebouncePub {
    up: AnyPub,
    sched: Arc<Sched>,
    due: Val,
}
impl Pub for DebouncePub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        let hub = Hub::new(s);
        // The latest value, and its number.
        let latest: Arc<Mutex<(u64, Option<Val>)>> = Arc::new(Mutex::new((0, None)));
        let (h1, h2, l1, l2) = (hub.clone(), hub.clone(), latest.clone(), latest);
        let (s1, s2, due) = (self.sched.clone(), self.sched.clone(), self.due.clone());
        Port::attach(
            &hub,
            &self.up,
            UNLIMITED,
            move |v| {
                let (mine, old) = {
                    let mut g = lock(&l1);
                    g.0 += 1;
                    (g.0, g.1.replace(v))
                };
                drop(old);
                let (hub, latest) = (h1.clone(), l1.clone());
                s1.run_after(&due, move || {
                    let v = {
                        let mut g = lock(&latest);
                        if g.0 == mine { g.1.take() } else { None }
                    };
                    if let Some(v) = v {
                        hub.emit(v);
                    }
                });
            },
            move |c| {
                // A value still waiting goes out before finishing.
                let waiting = {
                    let mut g = lock(&l2);
                    g.0 += 1;
                    g.1.take()
                };
                let hub = h2.clone();
                s2.run(move || {
                    if let (Some(v), Completion::Finished) = (waiting, &c) {
                        hub.emit(v);
                    }
                    hub.finish(c);
                });
            },
        );
        hub.start();
    }
}

/// `throttle`: a value opens an interval; of those arriving during it, the first or the
/// latest goes out at its end (and opens the next).
struct Throttle {
    hub: Arc<Hub>,
    sched: Arc<Sched>,
    interval: Val,
    latest: bool,
    /// Whether an interval is running, and what waits for its end.
    state: Mutex<(bool, Option<Val>)>,
}
impl Throttle {
    fn value(self: &Arc<Self>, v: Val) {
        let mut g = lock(&self.state);
        if g.0 {
            if self.latest || g.1.is_none() {
                let old = g.1.replace(v);
                drop(g);
                drop(old);
            }
            return;
        }
        g.0 = true;
        drop(g);
        let me = self.clone();
        self.sched.run(move || me.hub.emit(v));
        self.interval_starts();
    }
    fn interval_starts(self: &Arc<Self>) {
        let me = self.clone();
        self.sched.run_after(&self.interval, move || {
            let waiting = {
                let mut g = lock(&me.state);
                g.0 = g.1.is_some();
                g.1.take()
            };
            if let Some(v) = waiting {
                me.hub.emit(v);
                me.interval_starts();
            }
        });
    }
}
struct ThrottlePub {
    up: AnyPub,
    sched: Arc<Sched>,
    interval: Val,
    latest: bool,
}
impl Pub for ThrottlePub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        let hub = Hub::new(s);
        let t = Arc::new(Throttle {
            hub: hub.clone(),
            sched: self.sched.clone(),
            interval: self.interval.clone(),
            latest: self.latest,
            state: Mutex::new((false, None)),
        });
        let t2 = t.clone();
        Port::attach(&hub, &self.up, UNLIMITED, move |v| t.value(v), move |c| {
            let waiting = lock(&t2.state).1.take();
            let hub = t2.hub.clone();
            t2.sched.run(move || {
                if let (Some(v), Completion::Finished) = (waiting, &c) {
                    hub.emit(v);
                }
                hub.finish(c);
            });
        });
        hub.start();
    }
}

/// `timeout`: ends when no event arrives within the interval.
struct Timeout {
    hub: Arc<Hub>,
    sched: Arc<Sched>,
    within: Val,
    custom: Closure,
    failure: u64,
    /// Number of the newest event: an older alarm means nothing.
    latest: Mutex<u64>,
}
impl Timeout {
    fn arm(self: &Arc<Self>) {
        let mine = {
            let mut g = lock(&self.latest);
            *g += 1;
            *g
        };
        let me = self.clone();
        self.sched.run_after(&self.within, move || {
            if *lock(&me.latest) != mine {
                return;
            }
            let failure = me.custom.is_some().then(|| me.custom.map(&[], me.failure).ok()).flatten();
            me.hub.finish(failure.map_or(Completion::Finished, Completion::Failure));
        });
    }
}
struct TimeoutPub {
    up: AnyPub,
    sched: Arc<Sched>,
    within: Val,
    custom: Closure,
}
impl Pub for TimeoutPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        let hub = Hub::new(s);
        let t = Arc::new(Timeout {
            hub: hub.clone(),
            sched: self.sched.clone(),
            within: self.within.clone(),
            custom: self.custom.clone(),
            failure: self.up.failure(),
            latest: Mutex::new(0),
        });
        let queue = InOrder::new();
        let (sched, h) = (self.sched.clone(), hub.clone());
        let pass = Arc::new(move |e: Event| {
            queue.push(e);
            let (queue, hub) = (queue.clone(), h.clone());
            sched.run(move || queue.deliver(move |e| give(&hub, e)));
        });
        let (t1, t2, pass2) = (t.clone(), t.clone(), pass.clone());
        t.arm();
        Port::attach(
            &hub,
            &self.up,
            UNLIMITED,
            move |v| {
                t1.arm();
                pass(Event::Value(v));
            },
            move |c| {
                *lock(&t2.latest) += 1;
                pass2(Event::End(c));
            },
        );
        hub.start();
    }
}

fn sched_of(i: &Inst) -> Arc<Sched> {
    Sched::new(i.arg(1), i.field(1), 0)
}
fn stride_of_field(i: &Inst) -> Val {
    i.val(2, stride_type(i.arg(1)))
}
fn upstream(i: &Inst) -> AnyPub {
    i.publisher(0, i.arg(0))
}

pub static RECEIVE_ON: Spec = Spec {
    stem: "_$s7Combine10PublishersO9ReceiveOnV",
    name: "Publishers.ReceiveOn",
    params: 2,
    fields: |a| vec![a[0], a[1]],
    output: Some(out0),
    failure: Some(fail0),
    make: Some(|i| Arc::new(MovedPub { up: upstream(i), sched: sched_of(i), delay: None })),
    ma: ma_receive_on,
};
combine_accessor!(ma_receive_on, RECEIVE_ON);
pub static DEBOUNCE: Spec = Spec {
    stem: "_$s7Combine10PublishersO8DebounceV",
    name: "Publishers.Debounce",
    params: 2,
    fields: |a| vec![a[0], a[1], stride_type(a[1])],
    output: Some(out0),
    failure: Some(fail0),
    make: Some(|i| Arc::new(DebouncePub { up: upstream(i), sched: sched_of(i), due: stride_of_field(i) })),
    ma: ma_debounce,
};
combine_accessor!(ma_debounce, DEBOUNCE);
pub static THROTTLE: Spec = Spec {
    stem: "_$s7Combine10PublishersO8ThrottleV",
    name: "Publishers.Throttle",
    params: 2,
    fields: |a| vec![a[0], a[1], stride_type(a[1]), l_bool()],
    output: Some(out0),
    failure: Some(fail0),
    make: Some(|i| {
        Arc::new(ThrottlePub { up: upstream(i), sched: sched_of(i), interval: stride_of_field(i), latest: i.byte(3) & 1 != 0 })
    }),
    ma: ma_throttle,
};
combine_accessor!(ma_throttle, THROTTLE);
pub static DELAY: Spec = Spec {
    stem: "_$s7Combine10PublishersO5DelayV",
    name: "Publishers.Delay",
    params: 2,
    fields: |a| vec![a[0], a[1], stride_type(a[1])],
    output: Some(out0),
    failure: Some(fail0),
    make: Some(|i| Arc::new(MovedPub { up: upstream(i), sched: sched_of(i), delay: Some(stride_of_field(i)) })),
    ma: ma_delay,
};
combine_accessor!(ma_delay, DELAY);
pub static TIMEOUT: Spec = Spec {
    stem: "_$s7Combine10PublishersO7TimeoutV",
    name: "Publishers.Timeout",
    params: 2,
    fields: |a| vec![a[0], a[1], stride_type(a[1]), l_closure()],
    output: Some(out0),
    failure: Some(fail0),
    make: Some(|i| {
        Arc::new(TimeoutPub { up: upstream(i), sched: sched_of(i), within: stride_of_field(i), custom: i.closure(3) })
    }),
    ma: ma_timeout,
};
combine_accessor!(ma_timeout, TIMEOUT);
pub static SPECS: &[&Spec] = &[&RECEIVE_ON, &DEBOUNCE, &THROTTLE, &DELAY, &TIMEOUT];

/// Builds an operator with the upstream at `self`, a scheduler and (at `stride`) an interval.
fn timed(f: &SwiftFrame, spec: &'static Spec, [ty, sched_type]: [u64; 2], sched: u64, stride: u64, rest: impl FnOnce(&dyn Fn(usize) -> u64)) {
    build(spec, &[ty, sched_type], f.indirect, |at| {
        init_copy(ty, at(0), f.self_);
        init_copy(sched_type, at(1), sched);
        if stride != 0 {
            init_copy(stride_type(sched_type), at(2), stride);
        }
        rest(at);
    });
}
// receive(on:options:): arg0 = &scheduler, arg1 = &options, arg2 = Self, arg3 = S
extern "C" fn body_receive_on(f: &mut SwiftFrame) {
    timed(f, &RECEIVE_ON, [f.arg(2), f.arg(3)], f.arg(0), 0, |_| {});
}
crate::swift_entry!(obuntu_aot_comb_receive_on, body_receive_on);
// debounce(for:scheduler:options:): arg0 = &stride, arg1 = &scheduler, arg2 = &options, arg3 = Self, arg4 = S
extern "C" fn body_debounce(f: &mut SwiftFrame) {
    timed(f, &DEBOUNCE, [f.arg(3), f.arg(4)], f.arg(1), f.arg(0), |_| {});
}
crate::swift_entry!(obuntu_aot_comb_debounce, body_debounce);
// throttle(for:scheduler:latest:): arg0 = &stride, arg1 = &scheduler, arg2 = latest, arg3 = Self, arg4 = S
extern "C" fn body_throttle(f: &mut SwiftFrame) {
    timed(f, &THROTTLE, [f.arg(3), f.arg(4)], f.arg(1), f.arg(0), |at| wr8(at(3), f.arg(2) as u8 & 1));
}
crate::swift_entry!(obuntu_aot_comb_throttle, body_throttle);
// delay(for:tolerance:scheduler:options:): arg0 = &stride, arg1 = &tolerance?, arg2 = &scheduler,
// arg3 = &options, arg4 = Self, arg5 = S
extern "C" fn body_delay(f: &mut SwiftFrame) {
    timed(f, &DELAY, [f.arg(4), f.arg(5)], f.arg(2), f.arg(0), |_| {});
}
crate::swift_entry!(obuntu_aot_comb_delay, body_delay);
// timeout(_:scheduler:options:customError:): arg0 = &stride, arg1 = &scheduler, arg2 = &options,
// arg3/4 = (() -> Failure)?, arg5 = Self, arg6 = S
extern "C" fn body_timeout(f: &mut SwiftFrame) {
    timed(f, &TIMEOUT, [f.arg(5), f.arg(6)], f.arg(1), f.arg(0), |at| put_closure(at(3), f.arg(3), f.arg(4)));
}
crate::swift_entry!(obuntu_aot_comb_timeout, body_timeout);

// Scheduler.schedule(_ action:): arg0/1 = action, arg2 = Self, arg3 = Self: Scheduler
extern "C" fn body_schedule(f: &mut SwiftFrame) {
    let action = Closure::borrowed(f.arg(0), f.arg(1));
    Sched::new(f.arg(2), f.self_, f.arg(3)).run(move || {
        let _ = action.call(&[], 0);
    });
}
crate::swift_entry!(obuntu_aot_comb_schedule, body_schedule);
// Scheduler.schedule(after:tolerance:_:): arg0 = &date, arg1 = &tolerance, arg2/3 = action, arg4 = Self, arg5 = its table
extern "C" fn body_schedule_after(f: &mut SwiftFrame) {
    let s = Sched::new(f.arg(4), f.self_, f.arg(5));
    if let Some(k) = s.kind {
        return run_at(k, rd64(f.self_), f.arg(0), Closure::borrowed(f.arg(2), f.arg(3)));
    }
    let t = Times::of(s.value.md(), s.wt);
    s.after(&Val::copy(t.time, f.arg(0)), &Val::copy(t.stride, f.arg(1)), f.arg(2), f.arg(3));
}
crate::swift_entry!(obuntu_aot_comb_schedule_after, body_schedule_after);

// ---------------------------------------------------------------- the native schedulers' types and conformances

fn run_at(kind: Kind, object: u64, date: u64, action: Closure) {
    after(kind.until(date), move || {
        kind.run(object, move || {
            let _ = action.call(&[], 0);
        })
    });
}
/// A repeating schedule: the returned `AnyCancellable` (+1) stops it.
fn repeat(kind: Kind, object: u64, date: u64, interval: u64, action: Closure) -> u64 {
    // No scheduler repeats without pause.
    let every = kind.stride(interval).max(Duration::from_micros(1));
    let live = Arc::new(AtomicBool::new(true));
    fn tick(kind: Kind, object: u64, due: Instant, every: Duration, action: Closure, live: Arc<AtomicBool>) {
        after(due.saturating_duration_since(Instant::now()), move || {
            if !live.load(Ordering::Acquire) {
                return;
            }
            let (a, l) = (action.clone(), live.clone());
            kind.run(object, move || {
                if l.load(Ordering::Acquire) {
                    let _ = a.call(&[], 0);
                }
            });
            tick(kind, object, due + every, every, action, live);
        });
    }
    tick(kind, object, Instant::now() + kind.until(date), every, action, live.clone());
    cancellable_with(move || live.store(false, Ordering::Release))
}

const DISPATCH: usize = 0;
const RUN_LOOP: usize = 1;
const OPERATIONS: usize = 2;

/// Values of these types are passed and returned by address: other modules do not know their
/// layout. The witnesses get the scheduler's address, the methods the scheduler itself.
fn scheduler_object<const METHOD: bool>(f: &SwiftFrame) -> u64 {
    if METHOD { f.self_ } else { rd64(f.self_) }
}
extern "C" fn body_now<const K: usize>(f: &mut SwiftFrame) {
    wr64(f.indirect, KINDS[K].0.now());
}
/// No tolerance: zero, as an integer or a `Double`.
extern "C" fn body_minimum_tolerance(f: &mut SwiftFrame) {
    wr64(f.indirect, 0);
}
crate::swift_entry!(obuntu_aot_comb_no_tolerance, body_minimum_tolerance);
// schedule(options:_:): arg0 = &options?, arg1/2 = action
extern "C" fn body_native_run<const K: usize, const METHOD: bool>(f: &mut SwiftFrame) {
    let action = Closure::borrowed(f.arg(1), f.arg(2));
    KINDS[K].0.run(scheduler_object::<METHOD>(f), move || {
        let _ = action.call(&[], 0);
    });
}
// schedule(after:tolerance:options:_:): arg0 = &date, arg1 = &tolerance, arg2 = &options?, arg3/4 = action
extern "C" fn body_native_after<const K: usize, const METHOD: bool>(f: &mut SwiftFrame) {
    run_at(KINDS[K].0, scheduler_object::<METHOD>(f), f.arg(0), Closure::borrowed(f.arg(3), f.arg(4)));
}
// schedule(after:interval:tolerance:options:_:) -> any Cancellable: arg0 = &date, arg1 = &interval,
// arg2 = &tolerance, arg3 = &options?, arg4/5 = action
extern "C" fn body_native_repeat<const K: usize, const METHOD: bool>(f: &mut SwiftFrame) {
    let object = scheduler_object::<METHOD>(f);
    let c = repeat(KINDS[K].0, object, f.arg(0), f.arg(1), Closure::borrowed(f.arg(4), f.arg(5)));
    cancellable_existential(c).move_into(f.indirect);
}

// Strides: arg0 = a count of units, or a Double in the first vector register.
extern "C" fn body_stride_count<const NANOS: bool, const PER_SECOND: i64>(f: &mut SwiftFrame) {
    let n = f.arg(0) as i64;
    let v = if NANOS { n.saturating_mul(1_000_000_000 / PER_SECOND) as u64 } else { (n as f64 / PER_SECOND as f64).to_bits() };
    wr64(f.indirect, v);
}
extern "C" fn body_stride_seconds<const NANOS: bool>(f: &mut SwiftFrame) {
    let s = f.f64_arg(0);
    // `as` saturates, as DispatchTimeInterval's conversion does.
    wr64(f.indirect, if NANOS { (s * 1e9) as i64 as u64 } else { s.to_bits() });
}

/// How time types and strides compare and add: unsigned times, signed strides, or `Double`s.
const UNSIGNED: u8 = 0;
const SIGNED: u8 = 1;
const FLOATING: u8 = 2;
fn order<const REPR: u8>(a: u64, b: u64) -> Option<std::cmp::Ordering> {
    let (a, b) = (rd64(a), rd64(b));
    match REPR {
        UNSIGNED => a.partial_cmp(&b),
        SIGNED => (a as i64).partial_cmp(&(b as i64)),
        _ => f64::from_bits(a).partial_cmp(&f64::from_bits(b)),
    }
}
/// `==`, `<`, `<=`, `>=`, `>`: arg0 = &lhs, arg1 = &rhs.
extern "C" fn body_compare<const REPR: u8, const OP: u8>(f: &mut SwiftFrame) {
    let o = order::<REPR>(f.arg(0), f.arg(1));
    f.ret1(o.is_some_and(|o| match OP {
        0 => o.is_eq(),
        1 => o.is_lt(),
        2 => o.is_le(),
        3 => o.is_ge(),
        _ => o.is_gt(),
    }) as u64);
}
// distance(to:): self = &from, arg0 = &to
extern "C" fn body_distance<const FLOAT: bool>(f: &mut SwiftFrame) {
    let (from, to) = (rd64(f.self_), rd64(f.arg(0)));
    wr64(f.indirect, if FLOAT { (f64::from_bits(to) - f64::from_bits(from)).to_bits() } else { to.wrapping_sub(from) });
}
// advanced(by:): self = &time, arg0 = &stride
extern "C" fn body_advanced<const FLOAT: bool>(f: &mut SwiftFrame) {
    let (time, by) = (rd64(f.self_), rd64(f.arg(0)));
    wr64(
        f.indirect,
        if FLOAT { (f64::from_bits(time) + f64::from_bits(by)).to_bits() } else { time.saturating_add_signed(by as i64) },
    );
}
/// `SchedulerTimeType(_ date:)` of a run loop or operation queue, and its `date`: the same word.
extern "C" fn body_same_word(f: &mut SwiftFrame) {
    wr64(f.indirect, f.f64_arg(0).to_bits());
}
crate::swift_entry!(obuntu_aot_comb_time_of_date, body_same_word);

macro_rules! native_entries {
    ($k:expr, $now:ident, $run:ident, $run_m:ident, $after:ident, $after_m:ident, $repeat:ident, $repeat_m:ident) => {
        crate::swift_entry!($now, body_now::<{ $k }>);
        crate::swift_entry!($run, body_native_run::<{ $k }, false>);
        crate::swift_entry!($run_m, body_native_run::<{ $k }, true>);
        crate::swift_entry!($after, body_native_after::<{ $k }, false>);
        crate::swift_entry!($after_m, body_native_after::<{ $k }, true>);
        crate::swift_entry!($repeat, body_native_repeat::<{ $k }, false>);
        crate::swift_entry!($repeat_m, body_native_repeat::<{ $k }, true>);
    };
}
native_entries!(DISPATCH, obuntu_aot_dq_now, obuntu_aot_dq_run_w, obuntu_aot_dq_run, obuntu_aot_dq_after_w, obuntu_aot_dq_after_m, obuntu_aot_dq_repeat_w, obuntu_aot_dq_repeat);
native_entries!(RUN_LOOP, obuntu_aot_rl_now, obuntu_aot_rl_run_w, obuntu_aot_rl_run, obuntu_aot_rl_after_w, obuntu_aot_rl_after, obuntu_aot_rl_repeat_w, obuntu_aot_rl_repeat);
native_entries!(OPERATIONS, obuntu_aot_oq_now, obuntu_aot_oq_run_w, obuntu_aot_oq_run, obuntu_aot_oq_after_w, obuntu_aot_oq_after, obuntu_aot_oq_repeat_w, obuntu_aot_oq_repeat);

/// `[now, run witness, run, after witness, after, repeat witness, repeat]` by scheduler.
fn native_functions(k: usize) -> [usize; 7] {
    match k {
        DISPATCH => [
            crate::swift_entry_addr!(obuntu_aot_dq_now),
            crate::swift_entry_addr!(obuntu_aot_dq_run_w),
            crate::swift_entry_addr!(obuntu_aot_dq_run),
            crate::swift_entry_addr!(obuntu_aot_dq_after_w),
            crate::swift_entry_addr!(obuntu_aot_dq_after_m),
            crate::swift_entry_addr!(obuntu_aot_dq_repeat_w),
            crate::swift_entry_addr!(obuntu_aot_dq_repeat),
        ],
        RUN_LOOP => [
            crate::swift_entry_addr!(obuntu_aot_rl_now),
            crate::swift_entry_addr!(obuntu_aot_rl_run_w),
            crate::swift_entry_addr!(obuntu_aot_rl_run),
            crate::swift_entry_addr!(obuntu_aot_rl_after_w),
            crate::swift_entry_addr!(obuntu_aot_rl_after),
            crate::swift_entry_addr!(obuntu_aot_rl_repeat_w),
            crate::swift_entry_addr!(obuntu_aot_rl_repeat),
        ],
        _ => [
            crate::swift_entry_addr!(obuntu_aot_oq_now),
            crate::swift_entry_addr!(obuntu_aot_oq_run_w),
            crate::swift_entry_addr!(obuntu_aot_oq_run),
            crate::swift_entry_addr!(obuntu_aot_oq_after_w),
            crate::swift_entry_addr!(obuntu_aot_oq_after),
            crate::swift_entry_addr!(obuntu_aot_oq_repeat_w),
            crate::swift_entry_addr!(obuntu_aot_oq_repeat),
        ],
    }
}

crate::swift_entry!(obuntu_aot_stride_i_s, body_stride_count::<true, 1>);
crate::swift_entry!(obuntu_aot_stride_i_ms, body_stride_count::<true, 1_000>);
crate::swift_entry!(obuntu_aot_stride_i_us, body_stride_count::<true, 1_000_000>);
crate::swift_entry!(obuntu_aot_stride_i_ns, body_stride_count::<true, 1_000_000_000>);
crate::swift_entry!(obuntu_aot_stride_i_d, body_stride_seconds::<true>);
crate::swift_entry!(obuntu_aot_stride_f_s, body_stride_count::<false, 1>);
crate::swift_entry!(obuntu_aot_stride_f_ms, body_stride_count::<false, 1_000>);
crate::swift_entry!(obuntu_aot_stride_f_us, body_stride_count::<false, 1_000_000>);
crate::swift_entry!(obuntu_aot_stride_f_ns, body_stride_count::<false, 1_000_000_000>);
crate::swift_entry!(obuntu_aot_stride_f_d, body_stride_seconds::<false>);

/// `[seconds(Int), seconds(Double), milliseconds, microseconds, nanoseconds]` by representation.
fn stride_functions(nanos: bool) -> [usize; 5] {
    if nanos {
        [
            crate::swift_entry_addr!(obuntu_aot_stride_i_s),
            crate::swift_entry_addr!(obuntu_aot_stride_i_d),
            crate::swift_entry_addr!(obuntu_aot_stride_i_ms),
            crate::swift_entry_addr!(obuntu_aot_stride_i_us),
            crate::swift_entry_addr!(obuntu_aot_stride_i_ns),
        ]
    } else {
        [
            crate::swift_entry_addr!(obuntu_aot_stride_f_s),
            crate::swift_entry_addr!(obuntu_aot_stride_f_d),
            crate::swift_entry_addr!(obuntu_aot_stride_f_ms),
            crate::swift_entry_addr!(obuntu_aot_stride_f_us),
            crate::swift_entry_addr!(obuntu_aot_stride_f_ns),
        ]
    }
}

macro_rules! comparisons {
    ($repr:expr, $eq:ident, $lt:ident, $le:ident, $ge:ident, $gt:ident) => {
        crate::swift_entry!($eq, body_compare::<{ $repr }, 0>);
        crate::swift_entry!($lt, body_compare::<{ $repr }, 1>);
        crate::swift_entry!($le, body_compare::<{ $repr }, 2>);
        crate::swift_entry!($ge, body_compare::<{ $repr }, 3>);
        crate::swift_entry!($gt, body_compare::<{ $repr }, 4>);
    };
}
comparisons!(UNSIGNED, obuntu_aot_cmp_u_eq, obuntu_aot_cmp_u_lt, obuntu_aot_cmp_u_le, obuntu_aot_cmp_u_ge, obuntu_aot_cmp_u_gt);
comparisons!(SIGNED, obuntu_aot_cmp_s_eq, obuntu_aot_cmp_s_lt, obuntu_aot_cmp_s_le, obuntu_aot_cmp_s_ge, obuntu_aot_cmp_s_gt);
comparisons!(FLOATING, obuntu_aot_cmp_f_eq, obuntu_aot_cmp_f_lt, obuntu_aot_cmp_f_le, obuntu_aot_cmp_f_ge, obuntu_aot_cmp_f_gt);
fn comparison_functions(repr: u8) -> [usize; 5] {
    match repr {
        UNSIGNED => [
            crate::swift_entry_addr!(obuntu_aot_cmp_u_eq),
            crate::swift_entry_addr!(obuntu_aot_cmp_u_lt),
            crate::swift_entry_addr!(obuntu_aot_cmp_u_le),
            crate::swift_entry_addr!(obuntu_aot_cmp_u_ge),
            crate::swift_entry_addr!(obuntu_aot_cmp_u_gt),
        ],
        SIGNED => [
            crate::swift_entry_addr!(obuntu_aot_cmp_s_eq),
            crate::swift_entry_addr!(obuntu_aot_cmp_s_lt),
            crate::swift_entry_addr!(obuntu_aot_cmp_s_le),
            crate::swift_entry_addr!(obuntu_aot_cmp_s_ge),
            crate::swift_entry_addr!(obuntu_aot_cmp_s_gt),
        ],
        _ => [
            crate::swift_entry_addr!(obuntu_aot_cmp_f_eq),
            crate::swift_entry_addr!(obuntu_aot_cmp_f_lt),
            crate::swift_entry_addr!(obuntu_aot_cmp_f_le),
            crate::swift_entry_addr!(obuntu_aot_cmp_f_ge),
            crate::swift_entry_addr!(obuntu_aot_cmp_f_gt),
        ],
    }
}
crate::swift_entry!(obuntu_aot_time_distance_i, body_distance::<false>);
crate::swift_entry!(obuntu_aot_time_distance_f, body_distance::<true>);
crate::swift_entry!(obuntu_aot_time_advanced_i, body_advanced::<false>);
crate::swift_entry!(obuntu_aot_time_advanced_f, body_advanced::<true>);

/// A native scheduler's class and types: descriptors and metadata of `SchedulerTimeType`, its
/// `Stride`, and `SchedulerOptions`.
struct Native {
    class: u64,
    time: (u64, u64),
    stride: (u64, u64),
    options: (u64, u64),
}

fn natives() -> &'static [Native; 3] {
    static N: OnceLock<[Native; 3]> = OnceLock::new();
    N.get_or_init(|| {
        obuntu_abi_foundation::init_foundation_classes();
        [DISPATCH, RUN_LOOP, OPERATIONS].map(|k| {
            let class = scheduler_class(KINDS[k].1);
            if k == DISPATCH {
                let t = crate::dispatch_overlay::dispatch_types();
                let pair = |r: &crate::dispatch_overlay::DispatchTypeRecord| (r.desc as u64, r.meta as u64);
                return Native {
                    class,
                    time: pair(&t.t_scheduler_time),
                    stride: pair(&t.t_scheduler_stride),
                    options: pair(&t.t_scheduler_options),
                };
            }
            let owner = namespace(KINDS[k].1);
            let double = known_type("Sd");
            let make = |parent: u64, name: &str, path: &str, fields: &[u64]| {
                let d = gtype::plain_descriptor(parent, name, false);
                let fields: Vec<usize> = fields.iter().map(|&f| f as usize).collect();
                let md = crate::tuple_meta::host_struct_metadata(d as *const c_void, &[], &fields);
                metadata::register_mangled_type(&format!("So{}{}C10FoundationE{path}", KINDS[k].1.len(), KINDS[k].1), md);
                (d, md as u64)
            };
            let time = make(owner, "SchedulerTimeType", "17SchedulerTimeTypeV", &[double]);
            Native {
                class,
                time,
                stride: make(time.0, "Stride", "17SchedulerTimeTypeV6StrideV", &[double]),
                options: make(owner, "SchedulerOptions", "16SchedulerOptionsV", &[]),
            }
        })
    })
}
/// The Objective-C class of a scheduler. Dispatch queues are not Objective-C objects here, but
/// their class still names their type.
fn scheduler_class(name: &str) -> u64 {
    let c_name = CString::new(name).expect("a class name");
    let existing = objc_getClass(c_name.as_ptr());
    if !existing.is_null() {
        return existing as u64;
    }
    let class = objc_allocateClassPair(obuntu_abi_objc::runtime::ns_object_class(), c_name.as_ptr(), 0);
    objc_registerClassPair(class);
    class as u64
}
fn native_of(find: impl Fn(&Native) -> bool) -> usize {
    natives().iter().position(find).expect("a native scheduler type")
}

/// Defines the conformances of native scheduler `k` and of its types; returns the
/// descriptors of `Scheduler`, the time type's `Strideable`, and the stride's `Comparable` and
/// `SchedulerTimeIntervalConvertible`.
fn define_conformances(k: usize) -> [u64; 4] {
    let n = &natives()[k];
    let (equatable, comparable) = (known_protocol("SQ"), known_protocol("SL"));
    let repr_of = |ty: u64| match native_of(|n| n.time.1 == ty || n.stride.1 == ty) {
        DISPATCH if natives()[DISPATCH].time.1 == ty => UNSIGNED,
        DISPATCH => SIGNED,
        _ => FLOATING,
    };
    static REPR: OnceLock<fn(u64) -> u8> = OnceLock::new();
    let _ = REPR.set(repr_of);
    let mut stride_comparable = 0;
    for d in [n.time.0, n.stride.0] {
        conformance::define(d, equatable, None, |ty| vec![(1, comparison_functions(REPR.get().unwrap()(ty))[0] as u64)]);
        stride_comparable = conformance::define(d, comparable, None, |ty| {
            let f = comparison_functions(REPR.get().unwrap()(ty));
            let mut w = vec![(1, conforms(ty, known_protocol("SQ")))];
            w.extend((1..5).map(|i| (i + 1, f[i] as u64)));
            w
        });
    }
    let strideable = conformance::define(n.time.0, known_protocol("Sx"), None, |ty| {
        let k = native_of(|n| n.time.1 == ty);
        let stride = natives()[k].stride.1;
        let (distance, advanced) = if k == DISPATCH {
            (crate::swift_entry_addr!(obuntu_aot_time_distance_i), crate::swift_entry_addr!(obuntu_aot_time_advanced_i))
        } else {
            (crate::swift_entry_addr!(obuntu_aot_time_distance_f), crate::swift_entry_addr!(obuntu_aot_time_advanced_f))
        };
        let slot = stdlib_protocols::slot;
        vec![
            (slot("_$sSxSLTb"), conforms(ty, known_protocol("SL"))),
            (slot("_$s6StrideSxTl"), stride),
            (slot("_$sSx6StrideSx_SLTn"), conforms(stride, known_protocol("SL"))),
            (slot("_$sSx8distance2to6StrideQzx_tFTq"), distance as u64),
            (slot("_$sSx8advanced2byx6StrideQz_tFTq"), advanced as u64),
        ]
    });
    let convertible = conformance::define(n.stride.0, proto("SchedulerTimeIntervalConvertible"), None, |ty| {
        let f = stride_functions(ty == natives()[DISPATCH].stride.1);
        (0..5).map(|i| (i + 1, f[i] as u64)).collect()
    });
    let scheduler = conformance::define(n.class, proto_scheduler(), None, |ty| {
        let k = KINDS.iter().position(|k| Some(k.0) == Kind::of(ty)).expect("a native scheduler");
        let (n, f) = (&natives()[k], native_functions(k));
        vec![
            (slot(SCHED_TIME), n.time.1),
            (slot(SCHED_OPTIONS), n.options.1),
            (slot(SCHED_TIME_STRIDEABLE), conforms(n.time.1, known_protocol("Sx"))),
            (slot(SCHED_STRIDE_CONVERTIBLE), conforms(n.stride.1, proto("SchedulerTimeIntervalConvertible"))),
            (slot(SCHED_NOW), f[0] as u64),
            (slot(SCHED_MIN_TOLERANCE), crate::swift_entry_addr!(obuntu_aot_comb_no_tolerance) as u64),
            (slot(SCHED_RUN), f[1] as u64),
            (slot(SCHED_AFTER), f[3] as u64),
            (slot(SCHED_REPEAT), f[5] as u64),
        ]
    });
    [scheduler, strideable, stride_comparable, convertible]
}

// ---------------------------------------------------------------- symbols

extern "C" fn type_accessor<const K: usize, const T: usize>(_request: usize) -> MetadataResponse {
    let n = &natives()[K];
    let md = [n.time, n.stride, n.options][T].1;
    MetadataResponse { value: md as *const c_void, state: 0 }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let mut add = |name: String, v: usize| {
        syms.insert(Box::leak(name.into_boxed_str()), v);
    };
    const PREFIXES: [(&str, &str, &str); 3] = [
        ("_$sSo17OS_dispatch_queueC8DispatchE", "_$sSo17OS_dispatch_queueC7Combine9Scheduler8DispatchMc", "I"),
        ("_$sSo9NSRunLoopC10FoundationE", "_$sSo9NSRunLoopC7Combine9Scheduler10FoundationMc", "H"),
        ("_$sSo16NSOperationQueueC10FoundationE", "_$sSo16NSOperationQueueC7Combine9Scheduler10FoundationMc", "H"),
    ];
    let accessors = [
        [type_accessor::<1, 0> as *const () as usize, type_accessor::<1, 1> as *const () as usize, type_accessor::<1, 2> as *const () as usize],
        [type_accessor::<2, 0> as *const () as usize, type_accessor::<2, 1> as *const () as usize, type_accessor::<2, 2> as *const () as usize],
    ];
    for (k, (prefix, scheduler, word)) in PREFIXES.into_iter().enumerate() {
        let n = &natives()[k];
        let conformances = define_conformances(k);
        let f = native_functions(k);
        add(scheduler.into(), conformances[0] as usize);
        add(format!("{prefix}17SchedulerTimeTypeVSxACMc"), conformances[1] as usize);
        add(format!("{prefix}17SchedulerTimeTypeV6StrideVSLACMc"), conformances[2] as usize);
        add(format!("{prefix}17SchedulerTimeTypeV6StrideV7Combine0eF19IntervalConvertibleACMc"), conformances[3] as usize);
        add(format!("{prefix}3nowAbCE17SchedulerTimeTypeVvg"), f[0]);
        add(format!("{prefix}16minimumToleranceAbCE17SchedulerTimeTypeV6StrideVvg"), crate::swift_entry_addr!(obuntu_aot_comb_no_tolerance));
        add(format!("{prefix}8schedule7options_yAbCE16SchedulerOptionsVSg_yyctF"), f[2]);
        add(format!("{prefix}8schedule5after9tolerance7options_yAbCE17SchedulerTimeTypeV_AI6StrideVAbCE0{word}7OptionsVSgyyctF"), f[4]);
        let word = if k == DISPATCH { "L" } else { "K" };
        add(
            format!("{prefix}8schedule5after8interval9tolerance7options_7Combine11Cancellable_pAbCE17SchedulerTimeTypeV_AL6StrideVAnbCE0{word}7OptionsVSgyyctF"),
            f[6],
        );
        let s = stride_functions(k == DISPATCH);
        let stride = format!("{prefix}17SchedulerTimeTypeV6StrideV");
        add(format!("{stride}7secondsyAGSiFZ"), s[0]);
        add(format!("{stride}7secondsyAGSdFZ"), s[1]);
        add(format!("{stride}12millisecondsyAGSiFZ"), s[2]);
        add(format!("{stride}12microsecondsyAGSiFZ"), s[3]);
        add(format!("{stride}11nanosecondsyAGSiFZ"), s[4]);
        // Literals are seconds.
        add(format!("{stride}14integerLiteralAGSi_tcfC"), s[0]);
        add(format!("{stride}12floatLiteralAGSd_tcfC"), s[1]);
        if k == DISPATCH {
            continue;
        }
        add(format!("{prefix}17SchedulerTimeTypeVyAeC4DateVcfC"), crate::swift_entry_addr!(obuntu_aot_comb_time_of_date));
        for (t, (name, ty)) in
            [("17SchedulerTimeTypeV", n.time), ("17SchedulerTimeTypeV6StrideV", n.stride), ("16SchedulerOptionsV", n.options)].into_iter().enumerate()
        {
            add(format!("{prefix}{name}Mn"), ty.0 as usize);
            add(format!("{prefix}{name}N"), ty.1 as usize);
            add(format!("{prefix}{name}Ma"), accessors[k - 1][t]);
        }
    }
    syms.extend([
        ("_$s7Combine9SchedulerPAAE8scheduleyyyycF", crate::swift_entry_addr!(obuntu_aot_comb_schedule)),
        ("_$s7Combine9SchedulerPAAE8schedule5after9tolerance_y0B8TimeTypeQz_AG_6StrideQZyyctF", crate::swift_entry_addr!(obuntu_aot_comb_schedule_after)),
        ("_$s7Combine9PublisherPAAE7receive2on7optionsAA10PublishersO9ReceiveOnVy_xqd__Gqd___16SchedulerOptionsQyd__SgtAA0I0Rd__lF", crate::swift_entry_addr!(obuntu_aot_comb_receive_on)),
        ("_$s7Combine9PublisherPAAE8debounce3for9scheduler7optionsAA10PublishersO8DebounceVy_xqd__G17SchedulerTimeType_6StrideQYd___qd__0I7OptionsQyd__SgtAA0I0Rd__lF", crate::swift_entry_addr!(obuntu_aot_comb_debounce)),
        ("_$s7Combine9PublisherPAAE8throttle3for9scheduler6latestAA10PublishersO8ThrottleVy_xqd__G17SchedulerTimeType_6StrideQYd___qd__SbtAA0I0Rd__lF", crate::swift_entry_addr!(obuntu_aot_comb_throttle)),
        ("_$s7Combine9PublisherPAAE5delay3for9tolerance9scheduler7optionsAA10PublishersO5DelayVy_xqd__G17SchedulerTimeType_6StrideQYd___APSgqd__0J7OptionsQyd__SgtAA0J0Rd__lF", crate::swift_entry_addr!(obuntu_aot_comb_delay)),
        ("_$s7Combine9PublisherPAAE7timeout_9scheduler7options11customErrorAA10PublishersO7TimeoutVy_xqd__G17SchedulerTimeType_6StrideQYd___qd__0J7OptionsQyd__Sg7FailureQzycSgtAA0J0Rd__lF", crate::swift_entry_addr!(obuntu_aot_comb_timeout)),
    ]);
}
