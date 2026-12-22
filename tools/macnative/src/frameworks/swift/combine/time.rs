//! Schedulers and the operators that use them: `receive(on:)`, `debounce`, `throttle`, `delay`
//! and `timeout`, plus `DispatchQueue`, `RunLoop` and `OperationQueue` as Combine `Scheduler`s.
//!
//! A dispatch queue runs work on that queue, a run loop on its thread (the main run loop on the
//! main thread), an operation queue through its underlying queue. Any other scheduler (an app's
//! own, like a type-erased one) is driven through its `Scheduler` witness table. Delays come
//! from one timer thread that hands each job to its scheduler when it is due.

use super::super::abi::{self, rd64, wr64};
use super::super::{conformance, desc, heap, metadata, protocols, stdlib};
use super::core::*;
use super::multi::{Hub, Port};
use super::ops::{build, put_closure, put_copy, upstream_failure_of};
use super::types::*;
use crate::frameworks::objc;
use std::collections::BinaryHeap;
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
        self.at == o.at && self.seq == o.seq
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
        // a max-heap: the earliest deadline is the greatest
        o.at.cmp(&self.at).then(o.seq.cmp(&self.seq))
    }
}

struct Timers {
    heap: Mutex<(BinaryHeap<Timed>, u64)>,
    cv: Condvar,
}

fn timers() -> &'static Timers {
    static T: OnceLock<&'static Timers> = OnceLock::new();
    T.get_or_init(|| {
        let t: &'static Timers = Box::leak(Box::new(Timers { heap: Mutex::new((BinaryHeap::new(), 0)), cv: Condvar::new() }));
        std::thread::Builder::new()
            .name("combine-timers".into())
            .spawn(move || {
                crate::frameworks::tsd::ensure();
                loop {
                    let job = {
                        let mut g = lock(&t.heap);
                        loop {
                            let now = Instant::now();
                            match g.0.peek() {
                                Some(top) if top.at <= now => break g.0.pop().unwrap().job,
                                Some(top) => {
                                    let wait = top.at - now;
                                    g = t.cv.wait_timeout(g, wait).unwrap_or_else(|e| e.into_inner()).0;
                                }
                                None => g = t.cv.wait(g).unwrap_or_else(|e| e.into_inner()),
                            }
                        }
                    };
                    job();
                }
            })
            .expect("timer thread");
        t
    })
}

/// Runs `job` on the timer thread once `delay` has passed.
pub fn after(delay: Duration, job: impl FnOnce() + Send + 'static) {
    let t = timers();
    let mut g = lock(&t.heap);
    g.1 += 1;
    let seq = g.1;
    g.0.push(Timed { at: Instant::now() + delay, seq, job: Box::new(job) });
    t.cv.notify_one();
}

// ---------------------------------------------------------------- schedulers

pub const SCHED_TIME: &str = "_$s17SchedulerTimeType7Combine0A0PTl";
pub const SCHED_OPTIONS: &str = "_$s16SchedulerOptions7Combine0A0PTl";
pub const SCHED_TIME_STRIDEABLE: &str = "_$s7Combine9SchedulerP0B8TimeTypeAC_SxTn";
pub const SCHED_STRIDE_CONVERTIBLE: &str = "_$s7Combine9SchedulerP0B8TimeTypeAC_6StrideSxAA0bC19IntervalConvertibleTn";
pub const SCHED_NOW: &str = "_$s7Combine9SchedulerP3now0B8TimeTypeQzvgTq";
pub const SCHED_MIN_TOLERANCE: &str = "_$s7Combine9SchedulerP16minimumTolerance0B8TimeTypeQz6StrideQzvgTq";
pub const SCHED_RUN: &str = "_$s7Combine9SchedulerP8schedule7optionsy0B7OptionsQzSg_yyctFTq";
pub const SCHED_AFTER: &str = "_$s7Combine9SchedulerP8schedule5after9tolerance7optionsy0B8TimeTypeQz_AH6StrideQzAG0B7OptionsQzSgyyctFTq";
pub const SCHED_REPEAT: &str = "_$s7Combine9SchedulerP8schedule5after8interval9tolerance7optionsAA11Cancellable_p0B8TimeTypeQz_AI6StrideQzAkF0B7OptionsQzSgyyctFTq";
const STRIDE_ASSOC: &str = "_$s6StrideSxTl";
const ADVANCED: &str = "_$sSx8advanced2byx6StrideQz_tFTq";

pub fn proto_scheduler() -> u64 {
    proto("Scheduler")
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Dispatch,
    RunLoop,
    OpQueue,
    Foreign,
}

/// A scheduler value the engine can run work on.
pub struct Sched {
    pub kind: Kind,
    /// the queue / run loop / operation queue object for the native kinds
    obj: u64,
    val: Val,
    wt: u64,
}

fn class_name(obj: u64) -> String {
    if obj < 0x1000 {
        return String::new();
    }
    objc::class_name_of_object(obj)
}

pub fn kind_of(md: u64, p: u64) -> Kind {
    if !metadata::is_class_kind(md) && metadata::kind(md) != metadata::K_OBJC_WRAPPER {
        return Kind::Foreign;
    }
    let n = class_name(rd64(p));
    if n.contains("dispatch_queue") || n.starts_with("OS_dispatch") {
        Kind::Dispatch
    } else if n.contains("RunLoop") {
        Kind::RunLoop
    } else if n.contains("OperationQueue") {
        Kind::OpQueue
    } else {
        Kind::Foreign
    }
}

extern "C" fn run_job(ctx: *mut std::ffi::c_void) {
    let job = unsafe { Box::from_raw(ctx as *mut Job) };
    job();
}

/// Runs `job` on dispatch queue `q` (async).
pub fn on_queue(q: u64, job: impl FnOnce() + Send + 'static) {
    let b: Box<Job> = Box::new(Box::new(job));
    crate::frameworks::dispatch::async_raw(q as *mut std::ffi::c_void, run_job as usize, Box::into_raw(b) as usize);
}

fn main_run_loop() -> u64 {
    unsafe { objc::msg_send(objc::class_by_name("NSRunLoop"), "mainRunLoop", &[]) }
}

/// Runs `job` on run loop `rl` (an `NSRunLoop`) in its common modes.
fn on_run_loop(rl: u64, job: impl FnOnce() + Send + 'static) {
    if rl == main_run_loop() {
        return crate::frameworks::dispatch::run_on_main(job);
    }
    let cf = unsafe { objc::msg_send(rl, "getCFRunLoop", &[]) };
    let perform = crate::frameworks::corefoundation::cf::resolve("CFRunLoopPerformBlock");
    let wake = crate::frameworks::corefoundation::cf::resolve("CFRunLoopWakeUp");
    let common = crate::frameworks::corefoundation::cf::bridge::str_new("kCFRunLoopCommonModes", true) as u64;
    match (perform, wake) {
        (Some(perform), Some(wake)) if cf != 0 => {
            let block = crate::frameworks::webkit::make_block(move |_| job());
            let perform: extern "C" fn(u64, u64, u64) = unsafe { std::mem::transmute(perform) };
            let wake: extern "C" fn(u64) = unsafe { std::mem::transmute(wake) };
            perform(cf, common, block);
            wake(cf);
        }
        _ => crate::frameworks::dispatch::run_on_main(job),
    }
}

/// Runs `job` on operation queue `oq` (main queue → main thread, else its underlying queue).
fn on_op_queue(oq: u64, job: impl FnOnce() + Send + 'static) {
    let main = unsafe { objc::msg_send(objc::class_by_name("NSOperationQueue"), "mainQueue", &[]) };
    if oq == main {
        return crate::frameworks::dispatch::run_on_main(job);
    }
    let block = crate::frameworks::webkit::make_block(move |_| job());
    unsafe { objc::msg_send(oq, "addOperationWithBlock:", &[block]) };
}

impl Sched {
    pub fn new(md: u64, p: u64, wt: u64) -> Sched {
        let kind = kind_of(md, p);
        let wt = if wt != 0 { wt } else { conformance::swift_conformsToProtocol2(md, proto_scheduler()) };
        Sched { kind, obj: if kind == Kind::Foreign { 0 } else { rd64(p) }, val: Val::copy(md, p), wt }
    }
    pub fn md(&self) -> u64 {
        self.val.md
    }
    /// Runs `job` on the scheduler as soon as it can.
    pub fn run(&self, job: impl FnOnce() + Send + 'static) {
        match self.kind {
            Kind::Dispatch => on_queue(self.obj, job),
            Kind::RunLoop => on_run_loop(self.obj, job),
            Kind::OpQueue => on_op_queue(self.obj, job),
            Kind::Foreign => self.foreign_run(job),
        }
    }
    /// Runs `job` on the scheduler after `delay`.
    pub fn run_after(self: &Arc<Self>, delay: Duration, job: impl FnOnce() + Send + 'static) {
        if self.kind == Kind::Foreign {
            return self.foreign_after(delay, job);
        }
        let me = self.clone();
        after(delay, move || me.run(job));
    }
    fn options_none(&self) -> Val {
        let base = desc::protocol_requirements_base(proto_scheduler());
        let opts = conformance::swift_getAssociatedTypeWitness(0, self.wt, self.val.md, base, protocols::requirement(SCHED_OPTIONS).unwrap_or(0)).value;
        let opt_md = stdlib::md_optional(opts);
        Val::build(opt_md, |p| {
            metadata::vwt_store_tag_sp(opts, p, 1, 1);
            true
        })
        .unwrap()
    }
    fn foreign_run(&self, job: impl FnOnce() + Send + 'static) {
        let f = witness(self.wt, proto_scheduler(), SCHED_RUN);
        if f == 0 {
            return;
        }
        let job = Mutex::new(Some(Box::new(job) as Job));
        let (cf, ctx) = swift_closure(move |_| {
            if let Some(j) = lock(&job).take() {
                j();
            }
        });
        let opts = self.options_none();
        abi::call_self(f, self.val.p, &[opts.p, cf, ctx, self.val.md, self.wt]);
        heap::swift_release(ctx);
    }
    fn foreign_after(&self, delay: Duration, job: impl FnOnce() + Send + 'static) {
        let p = proto_scheduler();
        let base = desc::protocol_requirements_base(p);
        let time = conformance::swift_getAssociatedTypeWitness(0, self.wt, self.val.md, base, protocols::requirement(SCHED_TIME).unwrap_or(0)).value;
        let strideable = conformance::swift_getAssociatedConformanceWitness(self.wt, self.val.md, time, base, protocols::requirement(SCHED_TIME_STRIDEABLE).unwrap_or(0));
        let sbase = desc::protocol_requirements_base(stdlib::proto_strideable());
        let stride = conformance::swift_getAssociatedTypeWitness(0, strideable, time, sbase, protocols::requirement(STRIDE_ASSOC).unwrap_or(0)).value;
        let conv = conformance::swift_getAssociatedConformanceWitness(self.wt, self.val.md, stride, base, protocols::requirement(SCHED_STRIDE_CONVERTIBLE).unwrap_or(0));
        let (now_f, adv_f, after_f, tol_f) = (
            witness(self.wt, p, SCHED_NOW),
            super::super::sequence::witness(strideable, stdlib::proto_strideable(), ADVANCED),
            witness(self.wt, p, SCHED_AFTER),
            witness(self.wt, p, SCHED_MIN_TOLERANCE),
        );
        let secs = witness(conv, proto("SchedulerTimeIntervalConvertible"), "_$s7Combine32SchedulerTimeIntervalConvertibleP7secondsyxSdFZTq");
        if now_f == 0 || adv_f == 0 || after_f == 0 || secs == 0 {
            // the scheduler cannot take a date: wait here, then run on it
            let me = Sched { kind: self.kind, obj: self.obj, val: self.val.dup(), wt: self.wt };
            return after(delay, move || me.foreign_run(job));
        }
        let call_out = |func: u64, self_: u64, md: u64, args: &[u64]| -> Val {
            Val::build(md, |out| {
                let mut c = abi::SwiftCall { func, self_, indirect: out, ..Default::default() };
                c.gpr[..args.len()].copy_from_slice(args);
                c.xmm[0] = delay.as_secs_f64().to_bits();
                abi::invoke(&mut c);
                true
            })
            .unwrap()
        };
        let now = call_out(now_f, self.val.p, time, &[self.val.md, self.wt]);
        // Stride.seconds(_: Double) is static: self is the metatype
        let d = call_out(secs, stride, stride, &[stride, conv]);
        let when = call_out(adv_f, now.p, time, &[d.p, time, strideable]);
        let tol = call_out(tol_f, self.val.p, stride, &[self.val.md, self.wt]);
        let job = Mutex::new(Some(Box::new(job) as Job));
        let (cf, ctx) = swift_closure(move |_| {
            if let Some(j) = lock(&job).take() {
                j();
            }
        });
        let opts = self.options_none();
        abi::call_self(after_f, self.val.p, &[when.p, tol.p, opts.p, cf, ctx, self.val.md, self.wt]);
        heap::swift_release(ctx);
    }
}

/// Seconds in a stride value of scheduler kind `kind` (`Foreign`: through its
/// `SchedulerTimeIntervalConvertible`-free representation is unknown, so the caller passes the
/// stride on to the scheduler instead).
pub fn stride_duration(kind: Kind, p: u64) -> Duration {
    match kind {
        Kind::Dispatch => Duration::from_nanos((rd64(p) as i64).max(0) as u64),
        Kind::RunLoop | Kind::OpQueue => Duration::from_secs_f64(f64::from_bits(rd64(p)).max(0.0)),
        Kind::Foreign => Duration::ZERO,
    }
}

/// `C.SchedulerTimeType.Stride` of a scheduler type.
pub fn stride_md(sched: u64) -> u64 {
    let wt = conformance::swift_conformsToProtocol2(sched, proto_scheduler());
    let base = desc::protocol_requirements_base(proto_scheduler());
    let time = conformance::swift_getAssociatedTypeWitness(0, wt, sched, base, protocols::requirement(SCHED_TIME).unwrap_or(0)).value;
    let strideable = conformance::swift_getAssociatedConformanceWitness(wt, sched, time, base, protocols::requirement(SCHED_TIME_STRIDEABLE).unwrap_or(0));
    let sbase = desc::protocol_requirements_base(stdlib::proto_strideable());
    conformance::swift_getAssociatedTypeWitness(0, strideable, time, sbase, protocols::requirement(STRIDE_ASSOC).unwrap_or(0)).value
}

// ---------------------------------------------------------------- operators

/// `receive(on:)`: every event, in order, on the scheduler.
struct ReceiveOnPub {
    up: AnyPub,
    sched: Arc<Sched>,
}
impl Pub for ReceiveOnPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        let hub = Hub::new(s);
        // one chain per subscription keeps the order even on concurrent schedulers
        let chain = Arc::new(super::relay::Serial::default());
        let (h1, h2, s1, s2, c1, c2) = (hub.clone(), hub.clone(), self.sched.clone(), self.sched.clone(), chain.clone(), chain.clone());
        Port::attach(
            &hub,
            &self.up,
            UNLIMITED,
            move |v| {
                let (h, c) = (h1.clone(), c1.clone());
                s1.run(move || c.run(move || h.emit(v)));
            },
            move |c| {
                let (h, ch) = (h2.clone(), c2.clone());
                s2.run(move || ch.run(move || h.finish(c)));
            },
        );
        hub.start();
    }
}

/// `debounce`: a value goes out once `due` passed without a newer one.
struct DebouncePub {
    up: AnyPub,
    sched: Arc<Sched>,
    due: Duration,
}
impl Pub for DebouncePub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        let hub = Hub::new(s);
        let gen = Arc::new(Mutex::new((0u64, None::<Val>)));
        let (h1, h2, g1, g2, s1, s2, due) = (hub.clone(), hub.clone(), gen.clone(), gen.clone(), self.sched.clone(), self.sched.clone(), self.due);
        Port::attach(
            &hub,
            &self.up,
            UNLIMITED,
            move |v| {
                let my = {
                    let mut g = lock(&g1);
                    g.0 += 1;
                    g.1 = Some(v);
                    g.0
                };
                let (h, g) = (h1.clone(), g1.clone());
                s1.run_after(due, move || {
                    let v = {
                        let mut gg = lock(&g);
                        if gg.0 != my {
                            return;
                        }
                        gg.1.take()
                    };
                    if let Some(v) = v {
                        h.emit(v);
                    }
                });
            },
            move |c| {
                // a pending value goes out before finishing
                let pending = lock(&g2).1.take();
                lock(&g2).0 += 1;
                let h = h2.clone();
                s2.run(move || {
                    if let (Some(v), Completion::Finished) = (pending, &c) {
                        h.emit(v);
                    }
                    h.finish(c);
                });
            },
        );
        hub.start();
    }
}

/// `throttle`: at most one value per interval (the first or the latest of each interval).
struct ThrottlePub {
    up: AnyPub,
    sched: Arc<Sched>,
    interval: Duration,
    latest: bool,
}
impl Pub for ThrottlePub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        let hub = Hub::new(s);
        // (window open until, value held for the end of the window, a window timer running)
        let st: Arc<Mutex<(Option<Instant>, Option<Val>, bool)>> = Arc::new(Mutex::new((None, None, false)));
        let (h1, h2, st1, st2, s1, s2, iv, latest) =
            (hub.clone(), hub.clone(), st.clone(), st.clone(), self.sched.clone(), self.sched.clone(), self.interval, self.latest);
        Port::attach(
            &hub,
            &self.up,
            UNLIMITED,
            move |v| {
                let now = Instant::now();
                let mut g = lock(&st1);
                let open = g.0.map(|t| now < t).unwrap_or(false);
                if !open {
                    // first value of a new window goes out at once
                    g.0 = Some(now + iv);
                    drop(g);
                    let h = h1.clone();
                    s1.run(move || h.emit(v));
                    return;
                }
                if latest || g.1.is_none() {
                    g.1 = Some(v);
                }
                if !g.2 {
                    g.2 = true;
                    let wait = g.0.unwrap().saturating_duration_since(now);
                    drop(g);
                    let (h, st) = (h1.clone(), st1.clone());
                    s1.run_after(wait, move || {
                        let v = {
                            let mut g = lock(&st);
                            g.2 = false;
                            g.0 = Some(Instant::now() + iv);
                            g.1.take()
                        };
                        if let Some(v) = v {
                            h.emit(v);
                        }
                    });
                }
            },
            move |c| {
                let pending = lock(&st2).1.take();
                let h = h2.clone();
                s2.run(move || {
                    if let (Some(v), Completion::Finished) = (pending, &c) {
                        h.emit(v);
                    }
                    h.finish(c);
                });
            },
        );
        hub.start();
    }
}

/// `delay`: every event moved later by the interval.
struct DelayPub {
    up: AnyPub,
    sched: Arc<Sched>,
    by: Duration,
}
impl Pub for DelayPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        let hub = Hub::new(s);
        let chain = Arc::new(super::relay::Serial::default());
        let (h1, h2, s1, s2, by, c1, c2) = (hub.clone(), hub.clone(), self.sched.clone(), self.sched.clone(), self.by, chain.clone(), chain.clone());
        Port::attach(
            &hub,
            &self.up,
            UNLIMITED,
            move |v| {
                let (h, c) = (h1.clone(), c1.clone());
                s1.run_after(by, move || c.run(move || h.emit(v)));
            },
            move |c| {
                let (h, ch) = (h2.clone(), c2.clone());
                s2.run_after(by, move || ch.run(move || h.finish(c)));
            },
        );
        hub.start();
    }
}

/// `timeout`: fails (or finishes) when no event arrives within the interval.
struct TimeoutPub {
    up: AnyPub,
    sched: Arc<Sched>,
    within: Duration,
    custom: Arc<Closure>,
    failure: u64,
}
impl Pub for TimeoutPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        let hub = Hub::new(s);
        let gen = Arc::new(Mutex::new(0u64));
        let arm = {
            let (hub, gen, sched, within, custom, failure) = (hub.clone(), gen.clone(), self.sched.clone(), self.within, self.custom.clone(), self.failure);
            Arc::new(move || {
                let my = {
                    let mut g = lock(&gen);
                    *g += 1;
                    *g
                };
                let (h, g, c) = (hub.clone(), gen.clone(), custom.clone());
                sched.run_after(within, move || {
                    if *lock(&g) != my {
                        return;
                    }
                    let completion = if c.is_some() {
                        Val::build(failure, |p| c.call(&[], p).1 == 0).map(Completion::Failure).unwrap_or(Completion::Finished)
                    } else {
                        Completion::Finished
                    };
                    h.finish(completion);
                });
            })
        };
        let (h1, h2, a1, s1, s2, g2) = (hub.clone(), hub.clone(), arm.clone(), self.sched.clone(), self.sched.clone(), gen.clone());
        arm();
        Port::attach(
            &hub,
            &self.up,
            UNLIMITED,
            move |v| {
                a1();
                let h = h1.clone();
                s1.run(move || h.emit(v));
            },
            move |c| {
                *lock(&g2) += 1;
                let h = h2.clone();
                s2.run(move || h.finish(c));
            },
        );
        hub.start();
    }
}

fn sched_of(i: &Inst, field: u64) -> Arc<Sched> {
    Arc::new(Sched::new(i.arg(1), i.field(field), 0))
}
fn make_receive_on(i: &Inst) -> Arc<dyn Pub> {
    Arc::new(ReceiveOnPub { up: i.publisher(0, i.arg(0)), sched: sched_of(i, 1) })
}
fn make_debounce(i: &Inst) -> Arc<dyn Pub> {
    let s = sched_of(i, 1);
    Arc::new(DebouncePub { up: i.publisher(0, i.arg(0)), due: stride_duration(s.kind, i.field(2)), sched: s })
}
fn make_throttle(i: &Inst) -> Arc<dyn Pub> {
    let s = sched_of(i, 1);
    Arc::new(ThrottlePub { up: i.publisher(0, i.arg(0)), interval: stride_duration(s.kind, i.field(2)), latest: i.byte(3) & 1 != 0, sched: s })
}
fn make_delay(i: &Inst) -> Arc<dyn Pub> {
    let s = sched_of(i, 1);
    Arc::new(DelayPub { up: i.publisher(0, i.arg(0)), by: stride_duration(s.kind, i.field(2)), sched: s })
}
fn make_timeout(i: &Inst) -> Arc<dyn Pub> {
    let s = sched_of(i, 1);
    Arc::new(TimeoutPub {
        up: i.publisher(0, i.arg(0)),
        within: stride_duration(s.kind, i.field(2)),
        custom: Arc::new(i.closure(3)),
        failure: upstream_failure_of(i.arg(0)),
        sched: s,
    })
}

fn out0(a: &[u64]) -> u64 {
    output_of(a[0], publisher_wt(a[0]))
}
fn fail0(a: &[u64]) -> u64 {
    upstream_failure_of(a[0])
}

pub static RECEIVE_ON: Spec = Spec {
    stem: "_$s7Combine10PublishersO9ReceiveOnV",
    name: "Publishers.ReceiveOn",
    params: 2,
    fields: |a| vec![layout_md(a[0]), layout_md(a[1])],
    output: Some(out0),
    failure: Some(fail0),
    make: Some(make_receive_on),
    abi_args: 4,
    ma: ma_receive_on,
};
crate::combine_ma!(ma_receive_on, RECEIVE_ON);
pub static DEBOUNCE: Spec = Spec {
    stem: "_$s7Combine10PublishersO8DebounceV",
    name: "Publishers.Debounce",
    params: 2,
    fields: |a| vec![layout_md(a[0]), layout_md(a[1]), layout_md(stride_md(a[1]))],
    output: Some(out0),
    failure: Some(fail0),
    make: Some(make_debounce),
    abi_args: 4,
    ma: ma_debounce,
};
crate::combine_ma!(ma_debounce, DEBOUNCE);
pub static THROTTLE: Spec = Spec {
    stem: "_$s7Combine10PublishersO8ThrottleV",
    name: "Publishers.Throttle",
    params: 2,
    fields: |a| vec![layout_md(a[0]), layout_md(a[1]), layout_md(stride_md(a[1])), l_bool()],
    output: Some(out0),
    failure: Some(fail0),
    make: Some(make_throttle),
    abi_args: 4,
    ma: ma_throttle,
};
crate::combine_ma!(ma_throttle, THROTTLE);
pub static DELAY: Spec = Spec {
    stem: "_$s7Combine10PublishersO5DelayV",
    name: "Publishers.Delay",
    params: 2,
    fields: |a| vec![layout_md(a[0]), layout_md(a[1]), layout_md(stride_md(a[1]))],
    output: Some(out0),
    failure: Some(fail0),
    make: Some(make_delay),
    abi_args: 4,
    ma: ma_delay,
};
crate::combine_ma!(ma_delay, DELAY);
pub static TIMEOUT: Spec = Spec {
    stem: "_$s7Combine10PublishersO7TimeoutV",
    name: "Publishers.Timeout",
    params: 2,
    fields: |a| vec![layout_md(a[0]), layout_md(a[1]), layout_md(stride_md(a[1])), l_closure()],
    output: Some(out0),
    failure: Some(fail0),
    make: Some(make_timeout),
    abi_args: 4,
    ma: ma_timeout,
};
crate::combine_ma!(ma_timeout, TIMEOUT);

pub static SPECS: &[&Spec] = &[&RECEIVE_ON, &DEBOUNCE, &THROTTLE, &DELAY, &TIMEOUT];

// receive(on:options:): arg0 = &scheduler, arg1 = &options, arg2 = Self, arg3 = S
extern "C" fn body_receive_on(f: &mut abi::Frame) {
    let (sched, self_md, s_md) = (f.arg(0), f.arg(2), f.arg(3));
    let me = f.self_;
    build(&RECEIVE_ON, &[self_md, s_md], f.indirect, |at| {
        put_copy(self_md, at(0), me);
        put_copy(s_md, at(1), sched);
    });
}
crate::swift_entry!(obuntu_comb_receive_on, body_receive_on);
// debounce(for:scheduler:options:): arg0 = &stride, arg1 = &scheduler, arg2 = &options, arg3 = Self, arg4 = S
extern "C" fn body_debounce(f: &mut abi::Frame) {
    let (stride, sched, self_md, s_md) = (f.arg(0), f.arg(1), f.arg(3), f.arg(4));
    let me = f.self_;
    build(&DEBOUNCE, &[self_md, s_md], f.indirect, |at| {
        put_copy(self_md, at(0), me);
        put_copy(s_md, at(1), sched);
        put_copy(stride_md(s_md), at(2), stride);
    });
}
crate::swift_entry!(obuntu_comb_debounce, body_debounce);
// throttle(for:scheduler:latest:): arg0 = &stride, arg1 = &scheduler, arg2 = latest, arg3 = Self, arg4 = S
extern "C" fn body_throttle(f: &mut abi::Frame) {
    let (stride, sched, latest, self_md, s_md) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4));
    let me = f.self_;
    build(&THROTTLE, &[self_md, s_md], f.indirect, |at| {
        put_copy(self_md, at(0), me);
        put_copy(s_md, at(1), sched);
        put_copy(stride_md(s_md), at(2), stride);
        abi::wr8(at(3), (latest & 1) as u8);
    });
}
crate::swift_entry!(obuntu_comb_throttle, body_throttle);
// delay(for:tolerance:scheduler:options:): arg0 = &stride, arg1 = &tolerance?, arg2 = &scheduler, arg3 = &options, arg4 = Self, arg5 = S
extern "C" fn body_delay(f: &mut abi::Frame) {
    let (stride, sched, self_md, s_md) = (f.arg(0), f.arg(2), f.arg(4), f.arg(5));
    let me = f.self_;
    build(&DELAY, &[self_md, s_md], f.indirect, |at| {
        put_copy(self_md, at(0), me);
        put_copy(s_md, at(1), sched);
        put_copy(stride_md(s_md), at(2), stride);
    });
}
crate::swift_entry!(obuntu_comb_delay, body_delay);
// timeout(_:scheduler:options:customError:): arg0 = &stride, arg1 = &scheduler, arg2 = &options,
// arg3/4 = (() -> Failure)?, arg5 = Self, arg6 = S
extern "C" fn body_timeout(f: &mut abi::Frame) {
    let (stride, sched, func, ctx, self_md, s_md) = (f.arg(0), f.arg(1), f.arg(3), f.arg(4), f.arg(5), f.arg(6));
    let me = f.self_;
    build(&TIMEOUT, &[self_md, s_md], f.indirect, |at| {
        put_copy(self_md, at(0), me);
        put_copy(s_md, at(1), sched);
        put_copy(stride_md(s_md), at(2), stride);
        put_closure(at(3), func, ctx);
    });
}
crate::swift_entry!(obuntu_comb_timeout, body_timeout);

// Scheduler.schedule(_ action:): arg0/1 = action, arg2 = Self, arg3 = Self: Scheduler
extern "C" fn body_sched_run(f: &mut abi::Frame) {
    let action = Closure::borrowed(f.arg(0), f.arg(1));
    Sched::new(f.arg(2), f.self_, f.arg(3)).run(move || {
        action.call(&[], 0);
    });
}
crate::swift_entry!(obuntu_comb_sched_run, body_sched_run);
// Scheduler.schedule(after:tolerance:_:): arg0 = &date, arg1 = &tolerance, arg2/3 = action, arg4 = Self, arg5 = wt
extern "C" fn body_sched_after_ext(f: &mut abi::Frame) {
    let (date, tol, func, ctx, md, wt) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4), f.arg(5));
    let s = Sched::new(md, f.self_, wt);
    let fw = witness(s.wt, proto_scheduler(), SCHED_AFTER);
    if fw == 0 {
        return;
    }
    let opts = s.options_none();
    abi::call_self(fw, s.val.p, &[date, tol, opts.p, func, ctx, md, s.wt]);
}
crate::swift_entry!(obuntu_comb_sched_after_ext, body_sched_after_ext);

// ---------------------------------------------------------------- DispatchQueue, RunLoop and OperationQueue as Schedulers

fn uptime_ns() -> u64 {
    crate::frameworks::mach::absolute_time()
}
fn date_now() -> f64 {
    crate::frameworks::corefoundation::cf::bridge::date_now()
}

/// Which native scheduler `self` is, for the overlay methods (self = the object).
fn native(obj: u64) -> (Kind, u64) {
    let n = class_name(obj);
    let k = if n.contains("RunLoop") {
        Kind::RunLoop
    } else if n.contains("OperationQueue") {
        Kind::OpQueue
    } else {
        Kind::Dispatch
    };
    (k, obj)
}
fn native_run(obj: u64, job: impl FnOnce() + Send + 'static) {
    match native(obj).0 {
        Kind::RunLoop => on_run_loop(obj, job),
        Kind::OpQueue => on_op_queue(obj, job),
        _ => on_queue(obj, job),
    }
}
/// Delay until a scheduler date: uptime nanoseconds (dispatch) or reference-date seconds.
fn until(kind: Kind, date: u64) -> Duration {
    match kind {
        Kind::Dispatch => Duration::from_nanos(date.saturating_sub(uptime_ns())),
        _ => Duration::from_secs_f64((f64::from_bits(date) - date_now()).max(0.0)),
    }
}

fn now_raw(kind: Kind) -> u64 {
    match kind {
        Kind::Dispatch => uptime_ns(),
        _ => date_now().to_bits(),
    }
}
fn run_action_after(obj: u64, kind: Kind, date: u64, action: Closure) {
    after(until(kind, date), move || native_run(obj, move || {
        action.call(&[], 0);
    }));
}
/// A repeating schedule: the returned `AnyCancellable` (+1) stops it.
fn schedule_repeat(obj: u64, kind: Kind, date: u64, interval: Duration, action: Closure) -> u64 {
    let action = Arc::new(action);
    let live = Arc::new(std::sync::atomic::AtomicBool::new(true));
    fn tick(obj: u64, wait: Duration, every: Duration, action: Arc<Closure>, live: Arc<std::sync::atomic::AtomicBool>) {
        after(wait, move || {
            if !live.load(std::sync::atomic::Ordering::Acquire) {
                return;
            }
            let (a, l) = (action.clone(), live.clone());
            native_run(obj, move || {
                if l.load(std::sync::atomic::Ordering::Acquire) {
                    a.call(&[], 0);
                }
            });
            tick(obj, every, every, action, live);
        });
    }
    tick(obj, until(kind, date), interval, action, live.clone());
    super::subscribers::cancellable_with(move || live.store(false, std::sync::atomic::Ordering::Release))
}
fn stride_raw(kind: Kind, raw: u64) -> Duration {
    match kind {
        Kind::Dispatch => Duration::from_nanos((raw as i64).max(1) as u64),
        _ => Duration::from_secs_f64(f64::from_bits(raw).max(0.001)),
    }
}

// The overlays' direct methods (self = the object). A dispatch queue's SchedulerTimeType and
// Stride are integers (nanoseconds) and its options are passed by address; a run loop's and an
// operation queue's are Doubles (seconds, in the vector registers) and its options are a byte.

// now: SchedulerTimeType
extern "C" fn body_native_now(f: &mut abi::Frame) {
    let v = now_raw(native(f.self_).0);
    f.ret1(v);
    f.fret[0] = v;
}
crate::swift_entry!(obuntu_comb_native_now, body_native_now);
// minimumTolerance: no stride
extern "C" fn body_native_min_tolerance(f: &mut abi::Frame) {
    f.ret1(0);
    f.fret[0] = 0;
}
crate::swift_entry!(obuntu_comb_native_min_tolerance, body_native_min_tolerance);
// schedule(options:_:): arg0 = options, arg1/2 = action
extern "C" fn body_native_schedule(f: &mut abi::Frame) {
    let action = Closure::borrowed(f.arg(1), f.arg(2));
    native_run(f.self_, move || {
        action.call(&[], 0);
    });
}
crate::swift_entry!(obuntu_comb_native_schedule, body_native_schedule);
// schedule(after:tolerance:options:_:)
//   dispatch: arg0 = date, arg1 = tolerance, arg2 = &options, arg3/4 = action
//   run loop / operation queue: xmm0 = date, xmm1 = tolerance, arg0 = options, arg1/2 = action
extern "C" fn body_native_schedule_after(f: &mut abi::Frame) {
    let obj = f.self_;
    let kind = native(obj).0;
    let (date, action) = if kind == Kind::Dispatch {
        (f.arg(0), Closure::borrowed(f.arg(3), f.arg(4)))
    } else {
        (f.xmm[0], Closure::borrowed(f.arg(1), f.arg(2)))
    };
    run_action_after(obj, kind, date, action);
}
crate::swift_entry!(obuntu_comb_native_schedule_after, body_native_schedule_after);
// schedule(after:interval:tolerance:options:_:) -> Cancellable (existential returned indirectly)
//   dispatch: arg0 = date, arg1 = interval, arg2 = tolerance, arg3 = &options, arg4/5 = action
//   run loop / operation queue: xmm0..2 = date, interval, tolerance, arg0 = options, arg1/2 = action
extern "C" fn body_native_schedule_repeat(f: &mut abi::Frame) {
    let obj = f.self_;
    let kind = native(obj).0;
    let c = if kind == Kind::Dispatch {
        schedule_repeat(obj, kind, f.arg(0), stride_raw(kind, f.arg(1)), Closure::borrowed(f.arg(4), f.arg(5)))
    } else {
        schedule_repeat(obj, kind, f.xmm[0], stride_raw(kind, f.xmm[1]), Closure::borrowed(f.arg(1), f.arg(2)))
    };
    super::subscribers::write_cancellable_existential(f.indirect, c);
}
crate::swift_entry!(obuntu_comb_native_schedule_repeat, body_native_schedule_repeat);

// Scheduler conformances of the native schedulers.
fn native_scheduler_wt(type_desc: u64, time: u64, stride: u64, options: u64) -> u64 {
    let p = proto_scheduler();
    let wt = stdlib::make_witness_table_unregistered(p, type_desc, &[]);
    wr64(slot(wt, p, SCHED_TIME), time);
    wr64(slot(wt, p, SCHED_OPTIONS), options);
    wr64(slot(wt, p, SCHED_NOW), crate::entry_addr!(obuntu_comb_native_now_w));
    wr64(slot(wt, p, SCHED_MIN_TOLERANCE), crate::entry_addr!(obuntu_comb_native_min_tolerance_w));
    wr64(slot(wt, p, SCHED_RUN), crate::entry_addr!(obuntu_comb_native_schedule_w));
    wr64(slot(wt, p, SCHED_AFTER), crate::entry_addr!(obuntu_comb_native_schedule_after_w));
    wr64(slot(wt, p, SCHED_REPEAT), crate::entry_addr!(obuntu_comb_native_schedule_repeat_w));
    let _ = stride;
    wt
}
// Witness forms: self = &object; associated-type values by address:
// now / minimumTolerance: out = indirect
extern "C" fn body_native_now_w(f: &mut abi::Frame) {
    wr64(f.indirect, now_raw(native(rd64(f.self_)).0));
}
crate::swift_entry!(obuntu_comb_native_now_w, body_native_now_w);
extern "C" fn body_native_min_tolerance_w(f: &mut abi::Frame) {
    wr64(f.indirect, 0);
}
crate::swift_entry!(obuntu_comb_native_min_tolerance_w, body_native_min_tolerance_w);
// schedule(options:_:): arg0 = &options?, arg1/2 = action
extern "C" fn body_native_schedule_w(f: &mut abi::Frame) {
    let obj = rd64(f.self_);
    let action = Closure::borrowed(f.arg(1), f.arg(2));
    native_run(obj, move || {
        action.call(&[], 0);
    });
}
crate::swift_entry!(obuntu_comb_native_schedule_w, body_native_schedule_w);
// schedule(after:tolerance:options:_:): arg0 = &date, arg1 = &tolerance, arg2 = &options, arg3/4 = action
extern "C" fn body_native_schedule_after_w(f: &mut abi::Frame) {
    let obj = rd64(f.self_);
    let kind = native(obj).0;
    run_action_after(obj, kind, rd64(f.arg(0)), Closure::borrowed(f.arg(3), f.arg(4)));
}
crate::swift_entry!(obuntu_comb_native_schedule_after_w, body_native_schedule_after_w);
// schedule(after:interval:tolerance:options:_:): arg0 = &date, arg1 = &interval, arg2 = &tol, arg3 = &options, arg4/5 = action
extern "C" fn body_native_schedule_repeat_w(f: &mut abi::Frame) {
    let obj = rd64(f.self_);
    let kind = native(obj).0;
    let c = schedule_repeat(obj, kind, rd64(f.arg(0)), stride_raw(kind, rd64(f.arg(1))), Closure::borrowed(f.arg(4), f.arg(5)));
    super::subscribers::write_cancellable_existential(f.indirect, c);
}
crate::swift_entry!(obuntu_comb_native_schedule_repeat_w, body_native_schedule_repeat_w);

/// `RunLoop` / `OperationQueue` scheduler types: `SchedulerTimeType { date: Date }`,
/// `Stride { magnitude: TimeInterval }`, empty `SchedulerOptions`.
fn foundation_types(owner: &str) -> (u64, u64, u64) {
    let f64_vwt = metadata::builtins().f64;
    let t = stdlib::make_value_type("Foundation", &format!("{owner}.SchedulerTimeType"), false, f64_vwt);
    let s = stdlib::make_value_type("Foundation", &format!("{owner}.SchedulerTimeType.Stride"), false, f64_vwt);
    let o = stdlib::make_value_type("Foundation", &format!("{owner}.SchedulerOptions"), false, metadata::builtins().empty_tuple);
    (t.1, s.1, o.1)
}
fn run_loop_types() -> (u64, u64, u64) {
    static T: OnceLock<(u64, u64, u64)> = OnceLock::new();
    *T.get_or_init(|| foundation_types("NSRunLoop"))
}
fn op_queue_types() -> (u64, u64, u64) {
    static T: OnceLock<(u64, u64, u64)> = OnceLock::new();
    *T.get_or_init(|| foundation_types("NSOperationQueue"))
}
fn dispatch_md(stem: &str) -> u64 {
    super::super::dispatch_overlay::resolve(&format!("{stem}N")).unwrap_or(0)
}
fn conformance_desc(obj_class: &str, time: u64, stride: u64, options: u64) -> u64 {
    let cls = objc::class_by_name(obj_class);
    let wt = native_scheduler_wt(0, time, stride, options);
    if cls != 0 {
        let md = super::super::interop::swift_getObjCClassMetadata(cls);
        conformance::register_direct_conformance(md, proto_scheduler(), wt);
    }
    rd64(wt)
}
fn dispatch_conformance() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        let s = "_$sSo17OS_dispatch_queueC8DispatchE";
        conformance_desc(
            "OS_dispatch_queue",
            dispatch_md(&format!("{s}17SchedulerTimeTypeV")),
            dispatch_md(&format!("{s}17SchedulerTimeTypeV6StrideV")),
            dispatch_md(&format!("{s}16SchedulerOptionsV")),
        )
    })
}
fn run_loop_conformance() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        let (t, s, o) = run_loop_types();
        conformance_desc("NSRunLoop", t, s, o)
    })
}
fn op_queue_conformance() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        let (t, s, o) = op_queue_types();
        conformance_desc("NSOperationQueue", t, s, o)
    })
}

// SchedulerTimeType(Date) for RunLoop / OperationQueue: the date's seconds (xmm0)
extern "C" fn body_date_time(f: &mut abi::Frame) {
    f.fret[0] = f.xmm[0];
}
crate::swift_entry!(obuntu_comb_date_time, body_date_time);
// Stride.seconds(Int) / Stride(integerLiteral:) for RunLoop / OperationQueue: Double seconds
extern "C" fn body_stride_seconds_int(f: &mut abi::Frame) {
    f.fret[0] = (f.arg(0) as i64 as f64).to_bits();
}
crate::swift_entry!(obuntu_comb_stride_seconds_int, body_stride_seconds_int);

pub fn resolve(name: &str) -> Option<u64> {
    let rl = "_$sSo9NSRunLoopC10FoundationE";
    let oq = "_$sSo16NSOperationQueueC10FoundationE";
    for (prefix, types) in [(rl, run_loop_types as fn() -> (u64, u64, u64)), (oq, op_queue_types)] {
        if let Some(rest) = name.strip_prefix(prefix) {
            let r = match rest {
                "3nowAbCE17SchedulerTimeTypeVvg" => crate::entry_addr!(obuntu_comb_native_now),
                "16minimumToleranceAbCE17SchedulerTimeTypeV6StrideVvg" => crate::entry_addr!(obuntu_comb_native_min_tolerance),
                "8schedule7options_yAbCE16SchedulerOptionsVSg_yyctF" => crate::entry_addr!(obuntu_comb_native_schedule),
                "8schedule5after9tolerance7options_yAbCE17SchedulerTimeTypeV_AI6StrideVAbCE0H7OptionsVSgyyctF" => {
                    crate::entry_addr!(obuntu_comb_native_schedule_after)
                }
                "8schedule5after8interval9tolerance7options_7Combine11Cancellable_pAbCE17SchedulerTimeTypeV_AL6StrideVAnbCE0K7OptionsVSgyyctF" => {
                    crate::entry_addr!(obuntu_comb_native_schedule_repeat)
                }
                "17SchedulerTimeTypeVyAeC4DateVcfC" => crate::entry_addr!(obuntu_comb_date_time),
                "17SchedulerTimeTypeV6StrideV7secondsyAGSiFZ" | "17SchedulerTimeTypeV6StrideV14integerLiteralAGSi_tcfC" => {
                    crate::entry_addr!(obuntu_comb_stride_seconds_int)
                }
                "17SchedulerTimeTypeVN" => types().0,
                "17SchedulerTimeTypeV6StrideVN" => types().1,
                "16SchedulerOptionsVN" => types().2,
                "17SchedulerTimeTypeVMn" | "17SchedulerTimeTypeV6StrideVMn" | "16SchedulerOptionsVMn" => {
                    let md = match rest {
                        "17SchedulerTimeTypeVMn" => types().0,
                        "16SchedulerOptionsVMn" => types().2,
                        _ => types().1,
                    };
                    super::super::generic::descriptor_of(md)
                }
                "17SchedulerTimeTypeVMa" => ma_rl_time as *const () as u64,
                "17SchedulerTimeTypeV6StrideVMa" => ma_rl_stride as *const () as u64,
                "16SchedulerOptionsVMa" => ma_rl_options as *const () as u64,
                _ => return None,
            };
            return Some(r);
        }
    }
    let dq = "_$sSo17OS_dispatch_queueC8DispatchE";
    if let Some(rest) = name.strip_prefix(dq) {
        return Some(match rest {
            "8schedule7options_yAbCE16SchedulerOptionsVSg_yyctF" => crate::entry_addr!(obuntu_comb_native_schedule),
            "8schedule5after9tolerance7options_yAbCE17SchedulerTimeTypeV_AI6StrideVAbCE0I7OptionsVSgyyctF" => {
                crate::entry_addr!(obuntu_comb_native_schedule_after)
            }
            "8schedule5after8interval9tolerance7options_7Combine11Cancellable_pAbCE17SchedulerTimeTypeV_AL6StrideVAnbCE0L7OptionsVSgyyctF" => {
                crate::entry_addr!(obuntu_comb_native_schedule_repeat)
            }
            "3nowAbCE17SchedulerTimeTypeVvg" => crate::entry_addr!(obuntu_comb_native_now),
            "16minimumToleranceAbCE17SchedulerTimeTypeV6StrideVvg" => crate::entry_addr!(obuntu_comb_native_min_tolerance),
            _ => return None,
        });
    }
    Some(match name {
        "_$sSo17OS_dispatch_queueC7Combine9Scheduler8DispatchMc" => dispatch_conformance(),
        "_$sSo9NSRunLoopC7Combine9Scheduler10FoundationMc" => run_loop_conformance(),
        "_$sSo16NSOperationQueueC7Combine9Scheduler10FoundationMc" => op_queue_conformance(),
        "_$s7Combine9SchedulerPAAE8scheduleyyyycF" => crate::entry_addr!(obuntu_comb_sched_run),
        "_$s7Combine9SchedulerPAAE8schedule5after9tolerance_y0B8TimeTypeQz_AG_6StrideQZyyctF" => crate::entry_addr!(obuntu_comb_sched_after_ext),
        "_$s7Combine9PublisherPAAE7receive2on7optionsAA10PublishersO9ReceiveOnVy_xqd__Gqd___16SchedulerOptionsQyd__SgtAA0I0Rd__lF" => {
            crate::entry_addr!(obuntu_comb_receive_on)
        }
        "_$s7Combine9PublisherPAAE8debounce3for9scheduler7optionsAA10PublishersO8DebounceVy_xqd__G17SchedulerTimeType_6StrideQYd___qd__0I7OptionsQyd__SgtAA0I0Rd__lF" => {
            crate::entry_addr!(obuntu_comb_debounce)
        }
        "_$s7Combine9PublisherPAAE8throttle3for9scheduler6latestAA10PublishersO8ThrottleVy_xqd__G17SchedulerTimeType_6StrideQYd___qd__SbtAA0I0Rd__lF" => {
            crate::entry_addr!(obuntu_comb_throttle)
        }
        "_$s7Combine9PublisherPAAE5delay3for9tolerance9scheduler7optionsAA10PublishersO5DelayVy_xqd__G17SchedulerTimeType_6StrideQYd___APSgqd__0J7OptionsQyd__SgtAA0J0Rd__lF" => {
            crate::entry_addr!(obuntu_comb_delay)
        }
        "_$s7Combine9PublisherPAAE7timeout_9scheduler7options11customErrorAA10PublishersO7TimeoutVy_xqd__G17SchedulerTimeType_6StrideQYd___qd__0J7OptionsQyd__Sg7FailureQzycSgtAA0J0Rd__lF" => {
            crate::entry_addr!(obuntu_comb_timeout)
        }
        _ => return None,
    })
}


// Metadata accessors of the RunLoop / OperationQueue scheduler types (the same layouts for both).
extern "C" fn ma_rl_time(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: run_loop_types().0, state: metadata::STATE_COMPLETE }
}
extern "C" fn ma_rl_stride(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: run_loop_types().1, state: metadata::STATE_COMPLETE }
}
extern "C" fn ma_rl_options(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: run_loop_types().2, state: metadata::STATE_COMPLETE }
}
