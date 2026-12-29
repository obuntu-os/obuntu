//! Single-upstream operators share one driver: `Relay` subscribes upstream, hands each value
//! and the completion to the operator's `Logic`, and carries out what it asks for (values
//! downstream, completing early, more demand upstream) under Combine's rules.

use super::core::*;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, Weak};

/// What an operator wants done after seeing a value or the completion.
#[derive(Default)]
pub struct Emit {
    pub values: Vec<Val>,
    pub finish: Option<Completion>,
    /// demand to add upstream (e.g. 1 for a value that was dropped)
    pub more: Demand,
}
impl Emit {
    pub fn value(&mut self, v: Val) {
        self.values.push(v);
    }
    pub fn finish(&mut self, c: Completion) {
        self.finish = Some(c);
    }
    pub fn fail_with_error(&mut self, err: u64) {
        self.finish = Some(Completion::Failure(failure_from_error(err)));
    }
    pub fn drop_one(&mut self) {
        self.more = add(self.more, 1);
    }
}

pub trait Logic: Send + Sync + 'static {
    fn value(&self, v: Val, e: &mut Emit);
    fn completion(&self, c: Completion, e: &mut Emit) {
        e.finish(c);
    }
    /// Upstream demand for this much downstream demand.
    fn upstream_demand(&self, d: Demand) -> Demand {
        d
    }
    /// Called with the upstream subscription before the downstream gets its own.
    fn subscribed_with(&self, _s: &Arc<dyn Subscription>) {}
    fn cancelled(&self) {}
}

pub struct Relay<L: Logic> {
    logic: L,
    down: Arc<dyn Subscriber>,
    up: Upstream,
    done: Mutex<bool>,
    me: Mutex<Option<Weak<Relay<L>>>>,
}

impl<L: Logic> Relay<L> {
    pub fn attach(upstream: &dyn Pub, logic: L, down: Arc<dyn Subscriber>) {
        let r = Arc::new(Relay { logic, down, up: Upstream::default(), done: Mutex::new(false), me: Mutex::new(None) });
        *lock(&r.me) = Some(Arc::downgrade(&r));
        upstream.subscribe(r);
    }
    fn act(&self, e: Emit) -> Demand {
        let mut more = e.more;
        for v in e.values {
            if *lock(&self.done) {
                break;
            }
            more = add(more, self.down.receive(v));
        }
        if let Some(c) = e.finish {
            let first = {
                let mut d = lock(&self.done);
                let f = !*d;
                *d = true;
                f
            };
            if first {
                self.up.cancel();
                self.down.receive_completion(c);
            }
            return 0;
        }
        more
    }
}

impl<L: Logic> Subscriber for Relay<L> {
    fn receive_subscription(&self, s: Arc<dyn Subscription>) {
        if !self.up.set(s.clone()) {
            return;
        }
        self.logic.subscribed_with(&s);
        let me = lock(&self.me).as_ref().and_then(|w| w.upgrade());
        if let Some(me) = me {
            self.down.receive_subscription(me);
        }
    }
    fn receive(&self, v: Val) -> Demand {
        if *lock(&self.done) {
            return 0;
        }
        let mut e = Emit::default();
        self.logic.value(v, &mut e);
        self.act(e)
    }
    fn receive_completion(&self, c: Completion) {
        if *lock(&self.done) {
            return;
        }
        self.up.clear();
        let mut e = Emit::default();
        self.logic.completion(c, &mut e);
        for v in e.values {
            // The upstream has finished: there is nothing left to ask it for.
            self.down.receive(v);
        }
        let c = e.finish.unwrap_or(Completion::Finished);
        let first = {
            let mut d = lock(&self.done);
            let f = !*d;
            *d = true;
            f
        };
        if first {
            self.down.receive_completion(c);
        }
    }
}

impl<L: Logic> Subscription for Relay<L> {
    fn request(&self, d: Demand) {
        if *lock(&self.done) {
            return;
        }
        self.up.request(self.logic.upstream_demand(d));
    }
    fn cancel(&self) {
        *lock(&self.done) = true;
        self.logic.cancelled();
        self.up.cancel();
        lock(&self.me).take();
    }
}

/// A publisher made of an upstream and a logic factory (one logic per subscription).
pub struct RelayPub<F: Fn() -> L + Send + Sync, L: Logic> {
    pub upstream: Box<dyn Pub>,
    pub make: F,
}
impl<F: Fn() -> L + Send + Sync, L: Logic> Pub for RelayPub<F, L> {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        Relay::attach(self.upstream.as_ref(), (self.make)(), s);
    }
}

/// Serialises calls into one downstream subscriber from several threads or upstreams without
/// holding a lock across the call: whoever arrives first drains what the others queued.
pub struct Serial {
    state: Mutex<(bool, VecDeque<Box<dyn FnOnce() + Send>>)>,
}
impl Default for Serial {
    fn default() -> Serial {
        Serial { state: Mutex::new((false, VecDeque::new())) }
    }
}
impl Serial {
    pub fn run(&self, job: impl FnOnce() + Send + 'static) {
        {
            let mut g = lock(&self.state);
            g.1.push_back(Box::new(job));
            if g.0 {
                return;
            }
            g.0 = true;
        }
        loop {
            let next = {
                let mut g = lock(&self.state);
                match g.1.pop_front() {
                    Some(j) => j,
                    None => {
                        g.0 = false;
                        return;
                    }
                }
            };
            next();
        }
    }
}

/// Hands events on in the order they came, each from its own job, however the scheduler that
/// runs the jobs orders them.
pub struct InOrder<T> {
    waiting: Mutex<VecDeque<T>>,
    serial: Serial,
}
impl<T: Send + 'static> InOrder<T> {
    pub fn new() -> Arc<InOrder<T>> {
        Arc::new(InOrder { waiting: Mutex::new(VecDeque::new()), serial: Serial::default() })
    }
    pub fn push(&self, event: T) {
        lock(&self.waiting).push_back(event);
    }
    /// Delivers the oldest waiting event.
    pub fn deliver(self: &Arc<Self>, to: impl FnOnce(T) + Send + 'static) {
        let me = self.clone();
        self.serial.run(move || {
            let next = lock(&me.waiting).pop_front();
            if let Some(e) = next {
                to(e);
            }
        });
    }
}
