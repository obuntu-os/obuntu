//! Operators with several upstreams or inner publishers: `Merge*`, `MergeMany`,
//! `CombineLatest*`, `Zip`, `Concatenate`, `FlatMap`, `SwitchToLatest`, `Catch` and `Buffer`.
//!
//! They request everything from their upstreams and keep what the downstream has not asked
//! for yet in a queue (`Hub`), delivering in order, one call at a time.

use super::core::*;
use super::ops::{plain_enum, prefetch_type, ENUM_CASES};
use super::protocols::*;
use super::relay::Serial;
use super::sources::{array_elements, array_from, sequence_values};
use super::types::*;
use crate::metadata::MetadataResponse;
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock};

// ---------------------------------------------------------------- Hub

struct HubState {
    demand: Demand,
    queue: VecDeque<Val>,
    completion: Option<Completion>,
    done: bool,
    /// maximum queued values and what to do beyond it (Buffer)
    limit: Option<(usize, Overflow)>,
}

#[derive(Clone)]
pub enum Overflow {
    DropNewest,
    DropOldest,
    Error(Arc<Closure>, u64),
}

pub struct Hub {
    down: Arc<dyn Subscriber>,
    serial: Serial,
    st: Mutex<HubState>,
    ups: Mutex<Vec<Arc<Upstream>>>,
    cancel_hooks: Mutex<Vec<Box<dyn FnOnce() + Send>>>,
}

impl Hub {
    pub fn new(down: Arc<dyn Subscriber>) -> Arc<Hub> {
        Arc::new(Hub {
            down,
            serial: Serial::default(),
            st: Mutex::new(HubState { demand: 0, queue: VecDeque::new(), completion: None, done: false, limit: None }),
            ups: Mutex::new(Vec::new()),
            cancel_hooks: Mutex::new(Vec::new()),
        })
    }
    /// Gives the downstream its subscription (call once, after the upstreams are set up).
    pub fn start(self: &Arc<Hub>) {
        let s: Arc<dyn Subscription> = Arc::new(HubSub(self.clone()));
        self.down.receive_subscription(s);
    }
    pub fn upstream(&self) -> Arc<Upstream> {
        let u = Arc::new(Upstream::default());
        lock(&self.ups).push(u.clone());
        u
    }
    pub fn on_cancel(&self, f: impl FnOnce() + Send + 'static) {
        lock(&self.cancel_hooks).push(Box::new(f));
    }
    pub fn is_done(&self) -> bool {
        let st = lock(&self.st);
        st.done || st.completion.is_some()
    }
    pub fn emit(self: &Arc<Hub>, v: Val) {
        let mut overflow_error = None;
        {
            let mut st = lock(&self.st);
            if st.done || st.completion.is_some() {
                return;
            }
            match &st.limit {
                Some((max, rule)) if st.queue.len() >= *max && st.demand == 0 => match rule.clone() {
                    Overflow::DropNewest => return,
                    Overflow::DropOldest => {
                        st.queue.pop_front();
                        st.queue.push_back(v);
                    }
                    Overflow::Error(f, failure) => overflow_error = Some((f, failure)),
                },
                _ => st.queue.push_back(v),
            }
        }
        if let Some((f, failure)) = overflow_error {
            // The app's closure makes the failure.
            return self.finish(match f.map(&[], failure) {
                Ok(e) => Completion::Failure(e),
                Err(_) => Completion::Finished,
            });
        }
        self.drain();
    }
    pub fn finish(self: &Arc<Hub>, c: Completion) {
        {
            let mut st = lock(&self.st);
            if st.done || st.completion.is_some() {
                return;
            }
            // a failure ends at once; finishing waits for the queued values
            if matches!(c, Completion::Failure(_)) {
                st.queue.clear();
            }
            st.completion = Some(c);
        }
        self.cancel_upstreams();
        self.drain();
    }
    fn cancel_upstreams(&self) {
        let ups: Vec<_> = lock(&self.ups).drain(..).collect();
        for u in ups {
            u.cancel();
        }
    }
    fn drain(self: &Arc<Hub>) {
        let me = self.clone();
        self.serial.run(move || loop {
            let next = {
                let mut st = lock(&me.st);
                if st.done {
                    return;
                }
                if st.demand > 0 && !st.queue.is_empty() {
                    st.demand = sub1(st.demand);
                    Err(st.queue.pop_front().unwrap())
                } else if st.queue.is_empty() && st.completion.is_some() {
                    st.done = true;
                    Ok(st.completion.take().unwrap())
                } else {
                    return;
                }
            };
            match next {
                Err(v) => {
                    let more = me.down.receive(v);
                    let mut st = lock(&me.st);
                    st.demand = add(st.demand, more);
                }
                Ok(c) => {
                    me.down.receive_completion(c);
                    return;
                }
            }
        });
    }
    fn request(self: &Arc<Hub>, d: Demand) {
        {
            let mut st = lock(&self.st);
            st.demand = add(st.demand, d);
        }
        self.drain();
    }
    fn cancel(&self) {
        {
            let mut st = lock(&self.st);
            st.done = true;
            st.queue.clear();
        }
        self.cancel_upstreams();
        let hooks: Vec<_> = lock(&self.cancel_hooks).drain(..).collect();
        for h in hooks {
            h();
        }
    }
}

/// The downstream's subscription. It keeps the hub (and what is queued in it) after the
/// upstreams have finished and let go.
struct HubSub(Arc<Hub>);
impl Subscription for HubSub {
    fn request(&self, d: Demand) {
        self.0.request(d);
    }
    fn cancel(&self) {
        self.0.cancel();
    }
}

/// One upstream of a hub: everything is requested; values and the completion go to closures.
pub struct Port {
    up: Arc<Upstream>,
    on_value: Box<dyn Fn(Val) + Send + Sync>,
    on_done: Box<dyn Fn(Completion) + Send + Sync>,
    demand: Demand,
}
impl Port {
    pub fn attach(
        hub: &Arc<Hub>,
        publisher: &dyn Pub,
        demand: Demand,
        on_value: impl Fn(Val) + Send + Sync + 'static,
        on_done: impl Fn(Completion) + Send + Sync + 'static,
    ) -> Arc<Upstream> {
        let up = hub.upstream();
        Port::attach_to(&up, publisher, demand, on_value, on_done);
        up
    }
    /// Like [`Port::attach`], for closures that use the upstream themselves.
    fn attach_to(
        up: &Arc<Upstream>,
        publisher: &dyn Pub,
        demand: Demand,
        on_value: impl Fn(Val) + Send + Sync + 'static,
        on_done: impl Fn(Completion) + Send + Sync + 'static,
    ) {
        publisher.subscribe(Arc::new(Port { up: up.clone(), on_value: Box::new(on_value), on_done: Box::new(on_done), demand }));
    }
}
impl Subscriber for Port {
    fn receive_subscription(&self, s: Arc<dyn Subscription>) {
        if self.up.set(s) {
            self.up.request(self.demand);
        }
    }
    fn receive(&self, v: Val) -> Demand {
        if self.up.is_cancelled() {
            return 0;
        }
        (self.on_value)(v);
        0
    }
    fn receive_completion(&self, c: Completion) {
        self.up.clear();
        (self.on_done)(c);
    }
}

// ---------------------------------------------------------------- Merge / MergeMany

struct MergePub {
    ups: Vec<AnyPub>,
}
impl Pub for MergePub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        let hub = Hub::new(s);
        let left = Arc::new(Mutex::new(self.ups.len()));
        if self.ups.is_empty() {
            hub.start();
            hub.finish(Completion::Finished);
            return;
        }
        for u in &self.ups {
            let (h1, h2, left) = (hub.clone(), hub.clone(), left.clone());
            Port::attach(&hub, u, UNLIMITED, move |v| h1.emit(v), move |c| match c {
                Completion::Failure(_) => h2.finish(c),
                Completion::Finished => {
                    let mut n = lock(&left);
                    *n -= 1;
                    if *n == 0 {
                        drop(n);
                        h2.finish(Completion::Finished);
                    }
                }
            });
        }
        hub.start();
    }
}
fn make_merge(i: &Inst) -> Arc<dyn Pub> {
    Arc::new(MergePub { ups: (0..i.args.len()).map(|k| i.publisher(k, i.arg(k))).collect() })
}
fn make_merge_many(i: &Inst) -> Arc<dyn Pub> {
    let up = i.arg(0);
    let ups = array_elements(rd64(i.field(0)), up).into_iter().map(|val| AnyPub { val }).collect();
    Arc::new(MergePub { ups })
}
pub(super) fn out0(a: &[u64]) -> u64 {
    output_of(a[0])
}
pub(super) fn fail0(a: &[u64]) -> u64 {
    failure_of(a[0])
}
fn fields_all(a: &[u64]) -> Vec<u64> {
    a.iter().map(|&m| m).collect()
}

pub static MERGE: Spec = Spec { stem: "_$s7Combine10PublishersO5MergeV", name: "Publishers.Merge", params: 2, fields: fields_all, output: Some(out0), failure: Some(fail0), make: Some(make_merge), ma: ma_merge };
combine_accessor!(ma_merge, MERGE);
pub static MERGE3: Spec = Spec { stem: "_$s7Combine10PublishersO6Merge3V", name: "Publishers.Merge3", params: 3, fields: fields_all, output: Some(out0), failure: Some(fail0), make: Some(make_merge), ma: ma_merge3 };
combine_accessor!(ma_merge3, MERGE3);
pub static MERGE4: Spec = Spec { stem: "_$s7Combine10PublishersO6Merge4V", name: "Publishers.Merge4", params: 4, fields: fields_all, output: Some(out0), failure: Some(fail0), make: Some(make_merge), ma: ma_merge4 };
combine_accessor!(ma_merge4, MERGE4);
pub static MERGE5: Spec = Spec { stem: "_$s7Combine10PublishersO6Merge5V", name: "Publishers.Merge5", params: 5, fields: fields_all, output: Some(out0), failure: Some(fail0), make: Some(make_merge), ma: ma_merge5 };
combine_accessor!(ma_merge5, MERGE5);
pub static MERGE_MANY: Spec = Spec {
    stem: "_$s7Combine10PublishersO9MergeManyV",
    name: "Publishers.MergeMany",
    params: 1,
    fields: |a| vec![array_of(a[0])],
    output: Some(out0),
    failure: Some(fail0),
    make: Some(make_merge_many),
    ma: ma_merge_many,
};
combine_accessor!(ma_merge_many, MERGE_MANY);

// ---------------------------------------------------------------- CombineLatest / Zip

fn tuple_of(types: &[u64], values: &[&Val]) -> Val {
    let md = tuple(types);
    Val::make(md, |p| {
        for (k, v) in values.iter().enumerate() {
            init_copy(types[k], p + tuple_offset(md, k), v.p());
        }
    })
}

struct LatestPub {
    ups: Vec<AnyPub>,
    zip: bool,
}
impl Pub for LatestPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        let hub = Hub::new(s);
        let n = self.ups.len();
        let types: Arc<Vec<u64>> = Arc::new(self.ups.iter().map(|u| u.output()).collect());
        // latest value (CombineLatest) or queue (Zip) per upstream, and which have finished
        let state: Arc<Mutex<(Vec<VecDeque<Val>>, Vec<bool>)>> = Arc::new(Mutex::new(((0..n).map(|_| VecDeque::new()).collect(), vec![false; n])));
        let zip = self.zip;
        for (k, u) in self.ups.iter().enumerate() {
            let (h1, h2, st1, st2, types) = (hub.clone(), hub.clone(), state.clone(), state.clone(), types.clone());
            Port::attach(
                &hub,
                u,
                UNLIMITED,
                move |v| {
                    let out = {
                        let mut g = lock(&st1);
                        if zip {
                            g.0[k].push_back(v);
                            if g.0.iter().all(|q| !q.is_empty()) {
                                let vals: Vec<Val> = g.0.iter_mut().map(|q| q.pop_front().unwrap()).collect();
                                let refs: Vec<&Val> = vals.iter().collect();
                                Some(tuple_of(&types, &refs))
                            } else {
                                None
                            }
                        } else {
                            g.0[k].clear();
                            g.0[k].push_back(v);
                            if g.0.iter().all(|q| !q.is_empty()) {
                                let refs: Vec<&Val> = g.0.iter().map(|q| q.back().unwrap()).collect();
                                Some(tuple_of(&types, &refs))
                            } else {
                                None
                            }
                        }
                    };
                    if let Some(t) = out {
                        h1.emit(t);
                    }
                },
                move |c| match c {
                    Completion::Failure(_) => h2.finish(c),
                    Completion::Finished => {
                        let end = {
                            let mut g = lock(&st2);
                            g.1[k] = true;
                            // nothing more can be combined once a finished upstream has no value
                            // left to give (zip) or never gave one (combineLatest)
                            g.0[k].is_empty() || g.1.iter().all(|f| *f)
                        };
                        if end {
                            h2.finish(Completion::Finished);
                        }
                    }
                },
            );
        }
        hub.start();
    }
}
fn make_latest(i: &Inst) -> Arc<dyn Pub> {
    Arc::new(LatestPub { ups: (0..i.args.len()).map(|k| i.publisher(k, i.arg(k))).collect(), zip: false })
}
fn make_zip(i: &Inst) -> Arc<dyn Pub> {
    Arc::new(LatestPub { ups: (0..i.args.len()).map(|k| i.publisher(k, i.arg(k))).collect(), zip: true })
}
fn out_tuple(a: &[u64]) -> u64 {
    let types: Vec<u64> = a.iter().map(|&m| output_of(m)).collect();
    tuple(&types)
}

pub static LATEST: Spec = Spec { stem: "_$s7Combine10PublishersO0A6LatestV", name: "Publishers.CombineLatest", params: 2, fields: fields_all, output: Some(out_tuple), failure: Some(fail0), make: Some(make_latest), ma: ma_latest };
combine_accessor!(ma_latest, LATEST);
pub static LATEST3: Spec = Spec { stem: "_$s7Combine10PublishersO0A7Latest3V", name: "Publishers.CombineLatest3", params: 3, fields: fields_all, output: Some(out_tuple), failure: Some(fail0), make: Some(make_latest), ma: ma_latest3 };
combine_accessor!(ma_latest3, LATEST3);
pub static LATEST4: Spec = Spec { stem: "_$s7Combine10PublishersO0A7Latest4V", name: "Publishers.CombineLatest4", params: 4, fields: fields_all, output: Some(out_tuple), failure: Some(fail0), make: Some(make_latest), ma: ma_latest4 };
combine_accessor!(ma_latest4, LATEST4);
pub static ZIP: Spec = Spec { stem: "_$s7Combine10PublishersO3ZipV", name: "Publishers.Zip", params: 2, fields: fields_all, output: Some(out_tuple), failure: Some(fail0), make: Some(make_zip), ma: ma_zip };
combine_accessor!(ma_zip, ZIP);
pub static ZIP3: Spec = Spec { stem: "_$s7Combine10PublishersO4Zip3V", name: "Publishers.Zip3", params: 3, fields: fields_all, output: Some(out_tuple), failure: Some(fail0), make: Some(make_zip), ma: ma_zip3 };
combine_accessor!(ma_zip3, ZIP3);

// ---------------------------------------------------------------- Concatenate

struct ConcatPub {
    first: AnyPub,
    then: AnyPub,
}
impl Pub for ConcatPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        let hub = Hub::new(s);
        let (h1, h2, then) = (hub.clone(), hub.clone(), Arc::new(self.then.clone()));
        Port::attach(&hub, &self.first, UNLIMITED, move |v| h1.emit(v), move |c| match c {
            Completion::Failure(_) => h2.finish(c),
            Completion::Finished => {
                if h2.is_done() {
                    return;
                }
                let (h3, h4) = (h2.clone(), h2.clone());
                Port::attach(&h2, then.as_ref(), UNLIMITED, move |v| h3.emit(v), move |c| h4.finish(c));
            }
        });
        hub.start();
    }
}
fn make_concat(i: &Inst) -> Arc<dyn Pub> {
    Arc::new(ConcatPub { first: i.publisher(0, i.arg(0)), then: i.publisher(1, i.arg(1)) })
}
pub static CONCATENATE: Spec = Spec {
    stem: "_$s7Combine10PublishersO11ConcatenateV",
    name: "Publishers.Concatenate",
    params: 2,
    fields: fields_all,
    output: Some(out0),
    failure: Some(fail0),
    make: Some(make_concat),
    ma: ma_concat,
};
combine_accessor!(ma_concat, CONCATENATE);

// ---------------------------------------------------------------- FlatMap / SwitchToLatest / Catch

struct FlatMapPub {
    up: AnyPub,
    max: Demand,
    f: Arc<Closure>,
    inner: u64,
}
impl Pub for FlatMapPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        let hub = Hub::new(s);
        // (active inner publishers, upstream finished)
        let st = Arc::new(Mutex::new((0usize, false)));
        let (f, inner, max) = (self.f.clone(), self.inner, self.max);
        let up = hub.upstream();
        let (h1, h2, st1, st2, up1) = (hub.clone(), hub.clone(), st.clone(), st.clone(), up.clone());
        Port::attach_to(
            &up,
            &self.up,
            max,
            move |v| {
                let p = match f.map(&[v.p()], inner) {
                    Ok(p) => p,
                    Err(e) => return h1.finish(Completion::Failure(failure_from_error(e))),
                };
                lock(&st1).0 += 1;
                let (h3, h4, st3, up) = (h1.clone(), h1.clone(), st1.clone(), up1.clone());
                let inner_pub = AnyPub { val: p };
                Port::attach(&h1, &inner_pub, UNLIMITED, move |x| h3.emit(x), move |c| match c {
                    Completion::Failure(_) => h4.finish(c),
                    Completion::Finished => {
                        let end = {
                            let mut g = lock(&st3);
                            g.0 -= 1;
                            g.1 && g.0 == 0
                        };
                        if end {
                            h4.finish(Completion::Finished);
                        } else if max < UNLIMITED {
                            // Room for one more.
                            up.request(1);
                        }
                    }
                });
            },
            move |c| match c {
                Completion::Failure(_) => h2.finish(c),
                Completion::Finished => {
                    let end = {
                        let mut g = lock(&st2);
                        g.1 = true;
                        g.0 == 0
                    };
                    if end {
                        h2.finish(Completion::Finished);
                    }
                }
            },
        );
        hub.start();
    }
}
fn make_flat_map(i: &Inst) -> Arc<dyn Pub> {
    // FlatMap<NewPublisher, Upstream> { upstream, maxPublishers, transform }
    Arc::new(FlatMapPub { up: i.publisher(0, i.arg(1)), max: rd64(i.field(1)), f: Arc::new(i.closure(2)), inner: i.arg(0) })
}
pub static FLAT_MAP: Spec = Spec {
    stem: "_$s7Combine10PublishersO7FlatMapV",
    name: "Publishers.FlatMap",
    params: 2,
    fields: |a| vec![a[1], l_int(), l_closure()],
    output: Some(|a| output_of(a[0])),
    failure: Some(|a| failure_of(a[0])),
    make: Some(make_flat_map),
    ma: ma_flat_map,
};
combine_accessor!(ma_flat_map, FLAT_MAP);

struct SwitchPub {
    up: AnyPub,
}
impl Pub for SwitchPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        let hub = Hub::new(s);
        // (current inner, its generation, upstream finished, inner running)
        let st: Arc<Mutex<(Option<Arc<Upstream>>, u64, bool, bool)>> = Arc::new(Mutex::new((None, 0, false, false)));
        let (h1, h2, st1, st2) = (hub.clone(), hub.clone(), st.clone(), st.clone());
        Port::attach(
            &hub,
            &self.up,
            UNLIMITED,
            move |p| {
                let gen = {
                    let mut g = lock(&st1);
                    if let Some(old) = g.0.take() {
                        old.cancel();
                    }
                    g.1 += 1;
                    g.3 = true;
                    g.1
                };
                let (h3, h4, st3) = (h1.clone(), h1.clone(), st1.clone());
                let inner = AnyPub { val: p };
                let u = Port::attach(&h1, &inner, UNLIMITED, move |x| h3.emit(x), move |c| match c {
                    Completion::Failure(_) => h4.finish(c),
                    Completion::Finished => {
                        let end = {
                            let mut g = lock(&st3);
                            if g.1 == gen {
                                g.3 = false;
                                g.0 = None;
                            }
                            g.2 && !g.3
                        };
                        if end {
                            h4.finish(Completion::Finished);
                        }
                    }
                });
                let mut g = lock(&st1);
                if g.1 == gen && g.3 {
                    g.0 = Some(u);
                }
            },
            move |c| match c {
                Completion::Failure(_) => h2.finish(c),
                Completion::Finished => {
                    let end = {
                        let mut g = lock(&st2);
                        g.2 = true;
                        !g.3
                    };
                    if end {
                        h2.finish(Completion::Finished);
                    }
                }
            },
        );
        hub.start();
    }
}
fn make_switch(i: &Inst) -> Arc<dyn Pub> {
    Arc::new(SwitchPub { up: i.publisher(0, i.arg(1)) })
}
pub static SWITCH_TO_LATEST: Spec = Spec {
    stem: "_$s7Combine10PublishersO14SwitchToLatestV",
    name: "Publishers.SwitchToLatest",
    params: 2,
    fields: |a| vec![a[1]],
    output: Some(|a| output_of(a[0])),
    failure: Some(|a| failure_of(a[0])),
    make: Some(make_switch),
    ma: ma_switch,
};
combine_accessor!(ma_switch, SWITCH_TO_LATEST);

struct CatchPub {
    up: AnyPub,
    handler: Arc<Closure>,
    then: u64,
}
impl Pub for CatchPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        let hub = Hub::new(s);
        let (h1, h2, handler, then) = (hub.clone(), hub.clone(), self.handler.clone(), self.then);
        Port::attach(&hub, &self.up, UNLIMITED, move |v| h1.emit(v), move |c| match c {
            Completion::Finished => h2.finish(c),
            Completion::Failure(e) => {
                let p = match handler.map(&[e.p()], then) {
                    Ok(p) => p,
                    Err(err) => return h2.finish(Completion::Failure(failure_from_error(err))),
                };
                let (h3, h4) = (h2.clone(), h2.clone());
                let inner = AnyPub { val: p };
                Port::attach(&h2, &inner, UNLIMITED, move |x| h3.emit(x), move |c| h4.finish(c));
            }
        });
        hub.start();
    }
}
fn make_catch(i: &Inst) -> Arc<dyn Pub> {
    Arc::new(CatchPub { up: i.publisher(0, i.arg(0)), handler: Arc::new(i.closure(1)), then: i.arg(1) })
}
pub static CATCH: Spec = Spec {
    stem: "_$s7Combine10PublishersO5CatchV",
    name: "Publishers.Catch",
    params: 2,
    fields: |a| vec![a[0], l_closure()],
    output: Some(out0),
    failure: Some(|a| failure_of(a[1])),
    make: Some(make_catch),
    ma: ma_catch,
};
combine_accessor!(ma_catch, CATCH);

// ---------------------------------------------------------------- Buffer

/// `Publishers.BufferingStrategy<Failure>`: `customError(() -> Failure)` (case 0), then
/// `dropNewest` (1) and `dropOldest` (2); the layout does not depend on `Failure`.
fn buffering_type() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| plain_enum("7Combine10PublishersO17BufferingStrategyO", "BufferingStrategy", &[l_closure()], 2))
}
extern "C" fn buffering_accessor(_request: usize) -> MetadataResponse {
    MetadataResponse { value: buffering_type().1 as *const c_void, state: 0 }
}

struct BufferPub {
    up: AnyPub,
    size: usize,
    rule: Overflow,
}
impl Pub for BufferPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        let hub = Hub::new(s);
        lock(&hub.st).limit = Some((self.size.max(1), self.rule.clone()));
        let (h1, h2) = (hub.clone(), hub.clone());
        Port::attach(&hub, &self.up, UNLIMITED, move |v| h1.emit(v), move |c| h2.finish(c));
        hub.start();
    }
}
fn make_buffer(i: &Inst) -> Arc<dyn Pub> {
    let at = i.field(3);
    let rule = match enum_case(buffering_type().1, at) {
        1 => Overflow::DropNewest,
        2 => Overflow::DropOldest,
        _ => Overflow::Error(Arc::new(Closure::at(at).unwrap_or_else(Closure::none)), failure_of(i.arg(0))),
    };
    Arc::new(BufferPub { up: i.publisher(0, i.arg(0)), size: i.int(1).max(1) as usize, rule })
}
pub static BUFFER: Spec = Spec {
    stem: "_$s7Combine10PublishersO6BufferV",
    name: "Publishers.Buffer",
    params: 1,
    fields: |a| vec![a[0], l_int(), prefetch_type().1, buffering_type().1],
    output: Some(out0),
    failure: Some(fail0),
    make: Some(make_buffer),
    ma: ma_buffer,
};
combine_accessor!(ma_buffer, BUFFER);

// ---------------------------------------------------------------- operator methods

fn self_and(f: &SwiftFrame, spec: &'static Spec, args: &[u64], others: &[u64]) {
    let self_md = args[0];
    build(spec, args, f.indirect, |at| {
        init_copy(self_md, at(0), f.self_);
        for (k, &p) in others.iter().enumerate() {
            init_copy(args[k + 1], at(k + 1), p);
        }
    });
}

// combineLatest(_ other) / zip / merge(with:) / append: arg0 = &other, arg1 = Self, arg2 = P
extern "C" fn body_latest2(f: &mut SwiftFrame) {
    self_and(f, &LATEST, &[f.arg(1), f.arg(2)], &[f.arg(0)]);
}
crate::swift_entry!(obuntu_aot_comb_latest2, body_latest2);
extern "C" fn body_zip2(f: &mut SwiftFrame) {
    self_and(f, &ZIP, &[f.arg(1), f.arg(2)], &[f.arg(0)]);
}
crate::swift_entry!(obuntu_aot_comb_zip2, body_zip2);
extern "C" fn body_merge2(f: &mut SwiftFrame) {
    self_and(f, &MERGE, &[f.arg(1), f.arg(2)], &[f.arg(0)]);
}
crate::swift_entry!(obuntu_aot_comb_merge2, body_merge2);
extern "C" fn body_append(f: &mut SwiftFrame) {
    self_and(f, &CONCATENATE, &[f.arg(1), f.arg(2)], &[f.arg(0)]);
}
crate::swift_entry!(obuntu_aot_comb_append, body_append);
// prepend(_ publisher): Concatenate<P, Self>
extern "C" fn body_prepend_publisher(f: &mut SwiftFrame) {
    let (other, self_md, p) = (f.arg(0), f.arg(1), f.arg(2));
    let s = f.self_;
    build(&CONCATENATE, &[p, self_md], f.indirect, |at| {
        init_copy(p, at(0), other);
        init_copy(self_md, at(1), s);
    });
}
crate::swift_entry!(obuntu_aot_comb_prepend_publisher, body_prepend_publisher);
// combineLatest(b, c): arg0 = &b, arg1 = &c, arg2 = Self, arg3 = B, arg4 = C
extern "C" fn body_latest3(f: &mut SwiftFrame) {
    self_and(f, &LATEST3, &[f.arg(2), f.arg(3), f.arg(4)], &[f.arg(0), f.arg(1)]);
}
crate::swift_entry!(obuntu_aot_comb_latest3, body_latest3);
extern "C" fn body_merge3(f: &mut SwiftFrame) {
    self_and(f, &MERGE3, &[f.arg(2), f.arg(3), f.arg(4)], &[f.arg(0), f.arg(1)]);
}
crate::swift_entry!(obuntu_aot_comb_merge3, body_merge3);
// combineLatest(b, c, d): arg0..2 = &b, &c, &d, arg3 = Self, arg4..6 = B, C, D
extern "C" fn body_latest4(f: &mut SwiftFrame) {
    self_and(f, &LATEST4, &[f.arg(3), f.arg(4), f.arg(5), f.arg(6)], &[f.arg(0), f.arg(1), f.arg(2)]);
}
crate::swift_entry!(obuntu_aot_comb_latest4, body_latest4);
// merge(with: b, c, d, e): arg0..3 = &b..&e, arg4 = Self, arg5..8 = B..E
extern "C" fn body_merge5(f: &mut SwiftFrame) {
    self_and(f, &MERGE5, &[f.arg(4), f.arg(5), f.arg(6), f.arg(7), f.arg(8)], &[f.arg(0), f.arg(1), f.arg(2), f.arg(3)]);
}
crate::swift_entry!(obuntu_aot_comb_merge5, body_merge5);

// combineLatest(_ other, _ transform): Map<CombineLatest<Self, P>, T>
// arg0 = &other, arg1/2 = closure, arg3 = Self, arg4 = P, arg5 = T
extern "C" fn body_latest2_map(f: &mut SwiftFrame) {
    let (other, func, ctx, self_md, p, t) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4), f.arg(5));
    let s = f.self_;
    let latest_md = metadata_for(&LATEST, &[self_md, p]);
    let tmp = Val::make(latest_md, |out| {
        build(&LATEST, &[self_md, p], out, |at| {
            init_copy(self_md, at(0), s);
            init_copy(p, at(1), other);
        });
    });
    // the transform takes the two outputs separately; Map hands it the tuple
    let (a_out, b_out) = (output_of(self_md), output_of(p));
    let tuple = tuple(&[a_out, b_out]);
    let user = Closure::borrowed(func, ctx);
    let (tf, tctx) = swift_closure(move |cf| {
        let (input, out) = (cf.arg(0), cf.indirect);
        let b = input + tuple_offset(tuple, 1);
        cf.error = user.call(&[input, b], out).err().unwrap_or(0);
    });
    let out = f.indirect;
    build(&super::ops::MAP, &[latest_md, t], out, |at| {
        tmp.move_into(at(0));
        wr64(at(1), tf);
        wr64(at(1) + 8, tctx);
    });
}
crate::swift_entry!(obuntu_aot_comb_latest2_map, body_latest2_map);

// Publishers.CombineLatest(a, b) / Zip / Merge inits: values are taken.
// arg0..n-1 = &values, then the n types
fn init_taking(f: &mut SwiftFrame, spec: &'static Spec, n: usize) {
    let types: Vec<u64> = (0..n).map(|k| f.arg(n + k)).collect();
    let ptrs: Vec<u64> = (0..n).map(|k| f.arg(k)).collect();
    build(spec, &types, f.indirect, |at| {
        for k in 0..n {
            init_take(types[k], at(k), ptrs[k]);
        }
    });
}
extern "C" fn body_latest_init2(f: &mut SwiftFrame) {
    init_taking(f, &LATEST, 2)
}
crate::swift_entry!(obuntu_aot_comb_latest_init2, body_latest_init2);
extern "C" fn body_latest_init3(f: &mut SwiftFrame) {
    init_taking(f, &LATEST3, 3)
}
crate::swift_entry!(obuntu_aot_comb_latest_init3, body_latest_init3);
extern "C" fn body_latest_init4(f: &mut SwiftFrame) {
    init_taking(f, &LATEST4, 4)
}
crate::swift_entry!(obuntu_aot_comb_latest_init4, body_latest_init4);
extern "C" fn body_merge_init2(f: &mut SwiftFrame) {
    init_taking(f, &MERGE, 2)
}
crate::swift_entry!(obuntu_aot_comb_merge_init2, body_merge_init2);
extern "C" fn body_merge_init3(f: &mut SwiftFrame) {
    init_taking(f, &MERGE3, 3)
}
crate::swift_entry!(obuntu_aot_comb_merge_init3, body_merge_init3);

// MergeMany(_ upstream: Upstream...): arg0 = [Upstream] (+1), arg1 = Upstream
extern "C" fn body_merge_many_variadic(f: &mut SwiftFrame) {
    let (arr, up) = (f.arg(0), f.arg(1));
    build(&MERGE_MANY, &[up], f.indirect, |at| wr64(at(0), arr));
}
crate::swift_entry!(obuntu_aot_comb_merge_many_variadic, body_merge_many_variadic);
// MergeMany<S: Sequence>(_ upstream: S): arg0 = &S (+1), arg1 = Upstream, arg2 = S, arg3 = Upstream wt, arg4 = S wt
extern "C" fn body_merge_many_seq(f: &mut SwiftFrame) {
    let (seq, up, s_md, s_wt) = (f.arg(0), f.arg(1), f.arg(2), f.arg(4));
    let arr = array_from(up, &sequence_values(seq, s_md, s_wt));
    destroy(s_md, seq);
    build(&MERGE_MANY, &[up], f.indirect, |at| wr64(at(0), arr));
}
crate::swift_entry!(obuntu_aot_comb_merge_many_seq, body_merge_many_seq);
// merge(with other: Self) -> MergeMany<Self>: arg0 = &other, arg1 = Self
extern "C" fn body_merge_many_with(f: &mut SwiftFrame) {
    let (other, self_md) = (f.arg(0), f.arg(1));
    let arr = array_from(self_md, &[Val::copy(self_md, f.self_), Val::copy(self_md, other)]);
    build(&MERGE_MANY, &[self_md], f.indirect, |at| wr64(at(0), arr));
}
crate::swift_entry!(obuntu_aot_comb_merge_many_with, body_merge_many_with);

/// `FlatMap<P, Self>`: arg0 = demand, arg1/2 = closure.
fn flat_map(f: &mut SwiftFrame, self_md: u64, p: u64) {
    let (max, func, ctx, s) = (f.arg(0), f.arg(1), f.arg(2), f.self_);
    build(&FLAT_MAP, &[p, self_md], f.indirect, |at| {
        init_copy(self_md, at(0), s);
        wr64(at(1), max);
        put_closure(at(2), func, ctx);
    });
}
// flatMap<T, P>(maxPublishers:_:) where T == P.Output: arg3 = Self, arg4 = T, arg5 = P
extern "C" fn body_flat_map(f: &mut SwiftFrame) {
    flat_map(f, f.arg(3), f.arg(5));
}
crate::swift_entry!(obuntu_aot_comb_flat_map, body_flat_map);
// flatMap<P>(maxPublishers:_:) where both never fail: arg3 = Self, arg4 = P
extern "C" fn body_flat_map_never(f: &mut SwiftFrame) {
    flat_map(f, f.arg(3), f.arg(4));
}
crate::swift_entry!(obuntu_aot_comb_flat_map_never, body_flat_map_never);
// switchToLatest(): arg0 = Self, arg1 = Self wt
extern "C" fn body_switch_to_latest(f: &mut SwiftFrame) {
    let self_md = f.arg(0);
    let inner = output_of(self_md);
    let s = f.self_;
    build(&SWITCH_TO_LATEST, &[inner, self_md], f.indirect, |at| init_copy(self_md, at(0), s));
}
crate::swift_entry!(obuntu_aot_comb_switch_to_latest, body_switch_to_latest);
// catch(_:): arg0/1 = closure, arg2 = Self, arg3 = P
extern "C" fn body_catch(f: &mut SwiftFrame) {
    let (func, ctx, self_md, p) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let s = f.self_;
    build(&CATCH, &[self_md, p], f.indirect, |at| {
        init_copy(self_md, at(0), s);
        put_closure(at(1), func, ctx);
    });
}
crate::swift_entry!(obuntu_aot_comb_catch, body_catch);
// buffer(size:prefetch:whenFull:): arg0 = size, arg1 = &prefetch, arg2 = &strategy, arg3 = Self
extern "C" fn body_buffer(f: &mut SwiftFrame) {
    let (size, prefetch, strategy, self_md) = (f.arg(0), rd8(f.arg(1)), f.arg(2), f.arg(3));
    let s = f.self_;
    build(&BUFFER, &[self_md], f.indirect, |at| {
        init_copy(self_md, at(0), s);
        wr64(at(1), size);
        wr8(at(2), prefetch);
        init_copy(buffering_type().1, at(3), strategy);
    });
}
crate::swift_entry!(obuntu_aot_comb_buffer, body_buffer);

pub static SPECS: &[&Spec] = &[
    &MERGE, &MERGE3, &MERGE4, &MERGE5, &MERGE_MANY, &LATEST, &LATEST3, &LATEST4, &ZIP, &ZIP3, &CONCATENATE, &FLAT_MAP, &SWITCH_TO_LATEST, &CATCH,
    &BUFFER,
];

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    syms.extend([
        ("_$s7Combine9PublisherPAAE13combineLatestyAA10PublishersO0aD0Vy_xqd__Gqd__AaBRd__7FailureQyd__AJRtzlF", crate::swift_entry_addr!(obuntu_aot_comb_latest2)),
        ("_$s7Combine9PublisherPAAE13combineLatestyAA10PublishersO0A7Latest3Vy_xqd__qd_0_Gqd___qd_0_tAaBRd__AaBRd_0_7FailureQyd__AJRtzAJQyd_0_AKRSr0_lF", crate::swift_entry_addr!(obuntu_aot_comb_latest3)),
        ("_$s7Combine9PublisherPAAE13combineLatestyAA10PublishersO0A7Latest4Vy_xqd__qd_0_qd_1_Gqd___qd_0_qd_1_tAaBRd__AaBRd_0_AaBRd_1_7FailureQyd__AJRtzAJQyd_0_AKRSAJQyd_1_AMRSr1_lF", crate::swift_entry_addr!(obuntu_aot_comb_latest4)),
        ("_$s7Combine9PublisherPAAE13combineLatestyAA10PublishersO3MapVy_AF0aD0Vy_xqd__Gqd_0_Gqd___qd_0_6OutputQz_AMQyd__tctAaBRd__7FailureQyd__APRtzr0_lF", crate::swift_entry_addr!(obuntu_aot_comb_latest2_map)),
        ("_$s7Combine9PublisherPAAE3zipyAA10PublishersO3ZipVy_xqd__Gqd__AaBRd__7FailureQyd__AJRtzlF", crate::swift_entry_addr!(obuntu_aot_comb_zip2)),
        ("_$s7Combine9PublisherPAAE5merge4withAA10PublishersO5MergeVy_xqd__Gqd___tAaBRd__7FailureQyd__AKRtz6OutputQyd__ANRtzlF", crate::swift_entry_addr!(obuntu_aot_comb_merge2)),
        ("_$s7Combine9PublisherPAAE5merge4with_AA10PublishersO6Merge3Vy_xqd__qd_0_Gqd___qd_0_tAaBRd__AaBRd_0_7FailureQyd__AKRtz6OutputQyd__ANRtzAKQyd_0_ALRSANQyd_0_AORSr0_lF", crate::swift_entry_addr!(obuntu_aot_comb_merge3)),
        ("_$s7Combine9PublisherPAAE5merge4with___AA10PublishersO6Merge5Vy_xqd__qd_0_qd_1_qd_2_Gqd___qd_0_qd_1_qd_2_tAaBRd__AaBRd_0_AaBRd_1_AaBRd_2_7FailureQyd__AKRtz6OutputQyd__ANRtzAKQyd_0_ALRSANQyd_0_AORSAKQyd_1_AQRSANQyd_1_ARRSAKQyd_2_ASRSANQyd_2_ATRSr2_lF", crate::swift_entry_addr!(obuntu_aot_comb_merge5)),
        ("_$s7Combine9PublisherPAAE5merge4withAA10PublishersO9MergeManyVy_xGx_tF", crate::swift_entry_addr!(obuntu_aot_comb_merge_many_with)),
        ("_$s7Combine9PublisherPAAE6appendyAA10PublishersO11ConcatenateVy_xqd__Gqd__AaBRd__7FailureQyd__AJRtz6OutputQyd__AMRtzlF", crate::swift_entry_addr!(obuntu_aot_comb_append)),
        ("_$s7Combine9PublisherPAAE7prependyAA10PublishersO11ConcatenateVy_qd__xGqd__AaBRd__7FailureQyd__AJRtz6OutputQyd__AMRtzlF", crate::swift_entry_addr!(obuntu_aot_comb_prepend_publisher)),
        ("_$s7Combine10PublishersO0A6LatestVyAEy_xq_Gx_q_tcfC", crate::swift_entry_addr!(obuntu_aot_comb_latest_init2)),
        ("_$s7Combine10PublishersO0A7Latest3VyAEy_xq_q0_Gx_q_q0_tcfC", crate::swift_entry_addr!(obuntu_aot_comb_latest_init3)),
        ("_$s7Combine10PublishersO0A7Latest4VyAEy_xq_q0_q1_Gx_q_q0_q1_tcfC", crate::swift_entry_addr!(obuntu_aot_comb_latest_init4)),
        ("_$s7Combine10PublishersO5MergeVyAEy_xq_Gx_q_tcfC", crate::swift_entry_addr!(obuntu_aot_comb_merge_init2)),
        ("_$s7Combine10PublishersO6Merge3VyAEy_xq_q0_Gx_q_q0_tcfC", crate::swift_entry_addr!(obuntu_aot_comb_merge_init3)),
        ("_$s7Combine10PublishersO9MergeManyVyAEy_xGxd_tcfC", crate::swift_entry_addr!(obuntu_aot_comb_merge_many_variadic)),
        ("_$s7Combine10PublishersO9MergeManyVyAEy_xGqd__c7ElementQyd__RszSTRd__lufC", crate::swift_entry_addr!(obuntu_aot_comb_merge_many_seq)),
        ("_$s7Combine9PublisherPAAE7flatMap13maxPublishers_AA0F0O04FlatD0Vy_qd_0_xGAA11SubscribersO6DemandV_qd_0_6OutputQzctAOQyd_0_Rsd__AaBRd_0_7FailureQyd_0_ARRtzr0_lF", crate::swift_entry_addr!(obuntu_aot_comb_flat_map)),
        ("_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE7flatMap13maxPublishers_AA0H0O04FlatF0Vy_qd__xGAA11SubscribersO6DemandV_qd__6OutputQzctAaBRd__AeFRtd__lF", crate::swift_entry_addr!(obuntu_aot_comb_flat_map_never)),
        ("_$s7Combine9PublisherPAAs5NeverO7FailureRtzAaB6OutputRpzAeH_AFRTzrlE14switchToLatestAA10PublishersO06SwitchgH0Vy_AIxGyF", crate::swift_entry_addr!(obuntu_aot_comb_switch_to_latest)),
        ("_$s7Combine9PublisherPAAE5catchyAA10PublishersO5CatchVy_xqd__Gqd__7FailureQzcAaBRd__6OutputQyd__ALRtzlF", crate::swift_entry_addr!(obuntu_aot_comb_catch)),
        ("_$s7Combine9PublisherPAAE6buffer4size8prefetch8whenFullAA10PublishersO6BufferVy_xGSi_AI16PrefetchStrategyOAI09BufferingK0Oy_7FailureQzGtF", crate::swift_entry_addr!(obuntu_aot_comb_buffer)),
        ("_$s7Combine10PublishersO17BufferingStrategyO10dropNewestyAEy_xGAGms5ErrorRzlFWC", &ENUM_CASES[1] as *const u32 as usize),
        ("_$s7Combine10PublishersO17BufferingStrategyO10dropOldestyAEy_xGAGms5ErrorRzlFWC", &ENUM_CASES[2] as *const u32 as usize),
        ("_$s7Combine10PublishersO17BufferingStrategyO11customErroryAEy_xGxyccAGms5ErrorRzlFWC", &ENUM_CASES[0] as *const u32 as usize),
        ("_$s7Combine10PublishersO17BufferingStrategyOMn", buffering_type().0 as usize),
        ("_$s7Combine10PublishersO17BufferingStrategyOMa", buffering_accessor as *const () as usize),
    ]);
}
