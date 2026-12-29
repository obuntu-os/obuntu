//! The subject core: who is subscribed, what each asked for, the current value and the
//! completion. Subjects, `Share`, `Future`, timers and `@Published` are built on it.

use super::core::*;
use super::relay::Serial;
use std::sync::{Arc, Mutex, Weak};

struct Slot {
    id: u64,
    down: Arc<dyn Subscriber>,
    demand: Demand,
    /// A current value that waits for demand.
    pending: Option<Val>,
}

#[derive(Default)]
struct State {
    subscribers: Vec<Slot>,
    next_id: u64,
    done: Option<Completion>,
    current: Option<Val>,
    upstreams: Vec<Arc<dyn Subscription>>,
}

type IdleHook = Box<dyn Fn(&Core) + Send + Sync>;

pub struct Core {
    state: Mutex<State>,
    /// Keeps the latest value and hands it to new subscribers.
    keeps_value: bool,
    serial: Serial,
    /// Called when the last subscriber cancels.
    idle: Mutex<Option<IdleHook>>,
}

impl Core {
    /// A core that keeps a current value when it is given one.
    pub fn new(initial: Option<Val>) -> Arc<Core> {
        Arc::new(Core {
            keeps_value: initial.is_some(),
            state: Mutex::new(State { current: initial, ..Default::default() }),
            serial: Serial::default(),
            idle: Mutex::new(None),
        })
    }
    pub fn when_idle(&self, hook: impl Fn(&Core) + Send + Sync + 'static) {
        *lock(&self.idle) = Some(Box::new(hook));
    }
    pub fn current(&self) -> Option<Val> {
        lock(&self.state).current.clone()
    }
    pub fn set_current(&self, v: Val) {
        let old = lock(&self.state).current.replace(v);
        // Destroying the old value may run app code: not under the lock.
        drop(old);
    }
    pub fn is_done(&self) -> bool {
        lock(&self.state).done.is_some()
    }

    /// `Subject.send(_:)`: the value becomes current, then goes to everyone who asked.
    pub fn send(self: &Arc<Core>, v: Val) {
        if self.keeps_value && !self.is_done() {
            self.set_current(v.clone());
        }
        self.publish(v);
    }
    /// Gives `v` to the subscribers without making it the current value.
    pub fn publish(self: &Arc<Core>, v: Val) {
        let targets: Vec<u64> = {
            let mut st = lock(&self.state);
            if st.done.is_some() {
                return;
            }
            st.subscribers.iter_mut().filter_map(|s| {
                if s.demand > 0 {
                    s.pending = None;
                    return Some(s.id);
                }
                if self.keeps_value {
                    s.pending = Some(v.clone());
                }
                None
            }).collect()
        };
        for id in targets {
            // Someone earlier in the list may have cancelled this one.
            let down = {
                let mut st = lock(&self.state);
                let Some(s) = st.subscribers.iter_mut().find(|s| s.id == id && s.demand > 0) else { continue };
                s.demand = sub1(s.demand);
                s.down.clone()
            };
            let more = down.receive(v.clone());
            self.add_demand(id, more);
        }
    }
    fn add_demand(&self, id: u64, more: Demand) {
        if more > 0 {
            if let Some(s) = lock(&self.state).subscribers.iter_mut().find(|s| s.id == id) {
                s.demand = add(s.demand, more);
            }
        }
    }
    /// `Subject.send(completion:)`: ends everything, once.
    pub fn complete(&self, c: Completion) {
        let (targets, _upstreams) = {
            let mut st = lock(&self.state);
            if st.done.is_some() {
                return;
            }
            st.done = Some(c.clone());
            (std::mem::take(&mut st.subscribers), std::mem::take(&mut st.upstreams))
        };
        for t in targets {
            t.down.receive_completion(c.clone());
        }
    }
    /// `Subject.send(subscription:)`: asks an upstream the subject listens to for everything.
    pub fn add_upstream(&self, s: Arc<dyn Subscription>) {
        lock(&self.state).upstreams.push(s.clone());
        s.request(UNLIMITED);
    }
    pub fn cancel_upstreams(&self) {
        let all = std::mem::take(&mut lock(&self.state).upstreams);
        for s in all {
            s.cancel();
        }
    }

    fn enter(&self, down: Arc<dyn Subscriber>) -> u64 {
        let mut st = lock(&self.state);
        st.next_id += 1;
        let id = st.next_id;
        let pending = if self.keeps_value { st.current.clone() } else { None };
        st.subscribers.push(Slot { id, down, demand: 0, pending });
        id
    }
    pub fn subscribe(self: &Arc<Core>, down: Arc<dyn Subscriber>) {
        let finished = lock(&self.state).done.clone();
        if let Some(c) = finished {
            down.receive_subscription(done());
            down.receive_completion(c);
            return;
        }
        let id = self.enter(down.clone());
        down.receive_subscription(Arc::new(CoreSubscription { core: Arc::downgrade(self), id }));
    }
    fn request(self: &Arc<Core>, id: u64, d: Demand) {
        let deliver = {
            let mut st = lock(&self.state);
            let Some(s) = st.subscribers.iter_mut().find(|s| s.id == id) else { return };
            s.demand = add(s.demand, d);
            if s.demand == 0 {
                return;
            }
            s.pending.take().map(|v| {
                s.demand = sub1(s.demand);
                (v, s.down.clone())
            })
        };
        if let Some((v, down)) = deliver {
            let me = self.clone();
            self.serial.run(move || {
                let more = down.receive(v);
                me.add_demand(id, more);
            });
        }
    }
    fn cancel(&self, id: u64) {
        let (removed, idle) = {
            let mut st = lock(&self.state);
            let at = st.subscribers.iter().position(|s| s.id == id);
            let removed = at.map(|i| st.subscribers.remove(i));
            (removed.is_some(), st.subscribers.is_empty())
        };
        if removed && idle {
            if let Some(hook) = lock(&self.idle).as_ref() {
                hook(self);
            }
        }
    }

    // --- A future's core: one result, kept for every subscriber ---

    /// The result arrived: it goes to those who asked for it, and waits for the others.
    pub fn fulfil(self: &Arc<Core>, value: Option<Val>, c: Completion) {
        let ready: Vec<u64> = {
            let mut st = lock(&self.state);
            st.current = value;
            st.done = Some(c);
            let failed = st.current.is_none();
            st.subscribers.iter().filter(|s| failed || s.demand > 0).map(|s| s.id).collect()
        };
        for id in ready {
            self.deliver_result(id);
        }
    }
    fn deliver_result(&self, id: u64) {
        let (down, value, c) = {
            let mut st = lock(&self.state);
            let Some(c) = st.done.clone() else { return };
            let Some(i) = st.subscribers.iter().position(|s| s.id == id) else { return };
            (st.subscribers.remove(i).down, st.current.clone(), c)
        };
        if let Some(v) = value {
            down.receive(v);
        }
        down.receive_completion(c);
    }
    fn subscribe_to_result(self: &Arc<Core>, down: Arc<dyn Subscriber>) {
        let id = self.enter(down.clone());
        down.receive_subscription(Arc::new(ResultSubscription { core: self.clone(), id }));
        // A failure needs no demand.
        let failed = {
            let st = lock(&self.state);
            st.done.is_some() && st.current.is_none()
        };
        if failed {
            self.deliver_result(id);
        }
    }
}

struct CoreSubscription {
    core: Weak<Core>,
    id: u64,
}
impl Subscription for CoreSubscription {
    fn request(&self, d: Demand) {
        if let Some(c) = self.core.upgrade() {
            c.request(self.id, d);
        }
    }
    fn cancel(&self) {
        if let Some(c) = self.core.upgrade() {
            c.cancel(self.id);
        }
    }
}

struct ResultSubscription {
    core: Arc<Core>,
    id: u64,
}
impl Subscription for ResultSubscription {
    fn request(&self, d: Demand) {
        let ready = {
            let mut st = lock(&self.core.state);
            let done = st.done.is_some();
            let Some(s) = st.subscribers.iter_mut().find(|s| s.id == self.id) else { return };
            s.demand = add(s.demand, d);
            done && s.demand > 0
        };
        if ready {
            self.core.deliver_result(self.id);
        }
    }
    fn cancel(&self) {
        self.core.cancel(self.id);
    }
}

pub struct CorePub(pub Arc<Core>);
impl Pub for CorePub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        self.0.subscribe(s);
    }
}
pub struct FuturePub(pub Arc<Core>);
impl Pub for FuturePub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        self.0.subscribe_to_result(s);
    }
}
