//! Publisher classes: `PassthroughSubject`, `CurrentValueSubject`, `Future`,
//! `ObservableObjectPublisher`, `Publishers.Share`, `Publishers.Multicast`,
//! `Publishers.Autoconnect`, `Timer.TimerPublisher`; `AnyPublisher` (with the `PublisherBox`
//! the app's own inlined code may build); and `@Published`.
//!
//! Every instance keeps its engine state in a side box at +16 (subclasses' fields follow at
//! +48): the generic argument types are at +24 / +32 for quick access.

use super::super::abi::{self, rd64, wr64};
use super::super::{arena, conformance, desc, generic, gtype, heap, interop, keypath, metadata, stdlib};
use super::core::*;
use super::types::*;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, Weak};

const INSTANCE: u32 = 48;

// ---------------------------------------------------------------- the subject core

struct SubSlot {
    id: u64,
    down: Arc<dyn Subscriber>,
    demand: Demand,
    /// CurrentValueSubject: the latest value waiting for demand
    pending: Option<Val>,
}

/// Shared state of a subject (and of `Share`, `Future`, timers and `@Published`).
pub struct Core {
    st: Mutex<CoreState>,
    /// keeps the latest value and hands it to new subscribers (CurrentValueSubject)
    current_value: bool,
    serial: super::relay::Serial,
}
struct CoreState {
    subs: Vec<SubSlot>,
    next: u64,
    done: Option<Completion>,
    current: Option<Val>,
    upstreams: Vec<Arc<dyn Subscription>>,
}

impl Core {
    pub fn new(current_value: bool, initial: Option<Val>) -> Arc<Core> {
        Arc::new(Core {
            st: Mutex::new(CoreState { subs: Vec::new(), next: 1, done: None, current: initial, upstreams: Vec::new() }),
            current_value,
            serial: super::relay::Serial::default(),
        })
    }
    pub fn current(&self) -> Option<Val> {
        lock(&self.st).current.as_ref().map(|v| v.dup())
    }
    pub fn set_current(&self, v: Val) {
        lock(&self.st).current = Some(v);
    }
    /// Subject.send(_:)
    pub fn send(self: &Arc<Core>, v: Val) {
        check_value(&v, "subject send");
        let targets: Vec<(u64, Arc<dyn Subscriber>)> = {
            let mut st = lock(&self.st);
            if st.done.is_some() {
                return;
            }
            if self.current_value {
                st.current = Some(v.dup());
            }
            let cv = self.current_value;
            st.subs
                .iter_mut()
                .filter_map(|s| {
                    if s.demand > 0 {
                        s.demand = sub1(s.demand);
                        s.pending = None;
                        Some((s.id, s.down.clone()))
                    } else {
                        if cv {
                            s.pending = Some(v.dup());
                        }
                        None
                    }
                })
                .collect()
        };
        for (id, t) in targets {
            let more = t.receive(v.dup());
            if more > 0 {
                let mut st = lock(&self.st);
                if let Some(s) = st.subs.iter_mut().find(|s| s.id == id) {
                    s.demand = add(s.demand, more);
                }
            }
        }
    }
    /// Subject.send(completion:)
    pub fn complete(self: &Arc<Core>, c: Completion) {
        let targets: Vec<Arc<dyn Subscriber>> = {
            let mut st = lock(&self.st);
            if st.done.is_some() {
                return;
            }
            st.done = Some(c.clone());
            st.upstreams.clear();
            st.subs.drain(..).map(|s| s.down).collect()
        };
        for t in targets {
            t.receive_completion(c.clone());
        }
    }
    /// Subject.send(subscription:): requests everything from an upstream the subject listens to.
    pub fn add_upstream(&self, s: Arc<dyn Subscription>) {
        lock(&self.st).upstreams.push(s.clone());
        s.request(UNLIMITED);
    }
    pub fn subscribe(self: &Arc<Core>, down: Arc<dyn Subscriber>) {
        let done = lock(&self.st).done.clone();
        if let Some(c) = done {
            down.receive_subscription(done_subscription());
            down.receive_completion(c);
            return;
        }
        let id = {
            let mut st = lock(&self.st);
            let id = st.next;
            st.next += 1;
            let pending = if self.current_value { st.current.as_ref().map(|v| v.dup()) } else { None };
            st.subs.push(SubSlot { id, down: down.clone(), demand: 0, pending });
            id
        };
        down.receive_subscription(Arc::new(CoreSub { core: Arc::downgrade(self), id }));
    }
    fn request(self: &Arc<Core>, id: u64, d: Demand) {
        let deliver = {
            let mut st = lock(&self.st);
            let Some(s) = st.subs.iter_mut().find(|s| s.id == id) else { return };
            s.demand = add(s.demand, d);
            if s.demand > 0 {
                s.pending.take().map(|v| {
                    s.demand = sub1(s.demand);
                    (v, s.down.clone())
                })
            } else {
                None
            }
        };
        if let Some((v, t)) = deliver {
            let me = self.clone();
            self.serial.run(move || {
                let more = t.receive(v);
                if more > 0 {
                    me.request(id, more);
                }
            });
        }
    }
    fn cancel(&self, id: u64) {
        lock(&self.st).subs.retain(|s| s.id != id);
    }
    pub fn has_subscribers(&self) -> bool {
        !lock(&self.st).subs.is_empty()
    }
}

fn done_subscription() -> Arc<dyn Subscription> {
    done()
}

struct CoreSub {
    core: Weak<Core>,
    id: u64,
}
impl Subscription for CoreSub {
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

struct CorePub(Arc<Core>);
impl Pub for CorePub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        self.0.subscribe(s);
    }
}

// ---------------------------------------------------------------- instances

/// What an instance of one of our classes holds.
pub enum Obj {
    Subject(Arc<Core>),
    Future(Arc<Core>),
    Share(Arc<ShareState>),
    Multicast(Arc<MulticastState>),
    Autoconnect(Arc<AutoState>),
    Timer(Arc<TimerState>),
}

fn instance_state(obj: u64) -> Option<&'static Obj> {
    if obj < 0x1000 {
        return None;
    }
    let b = rd64(obj + 16);
    if b == 0 || !is_ours(rd64(obj)) {
        return None;
    }
    Some(unsafe { &*(b as *const Obj) })
}
fn set_instance(obj: u64, o: Obj, a: u64, b: u64) {
    wr64(obj + 16, Box::into_raw(Box::new(o)) as u64);
    wr64(obj + 24, a);
    wr64(obj + 32, b);
    wr64(obj + 40, 0);
}

extern "C" fn body_destroy(f: &mut abi::Frame) {
    let obj = f.self_;
    let b = rd64(obj + 16);
    if b != 0 {
        unsafe { drop(Box::from_raw(b as *mut Obj)) };
    }
    let md = rd64(obj);
    let size = (metadata::class_instance_size(md) as usize).max(INSTANCE as usize);
    heap::swift_deallocObject(obj, size, 15);
}
crate::swift_entry!(obuntu_comb_class_destroy, body_destroy);

/// Combine's generic classes: `(name, parameters, requirements)`.
fn class_desc(stem: &str) -> u64 {
    let publishers = namespace("Publishers");
    let combine = stdlib::module_desc("Combine");
    let (publisher, error) = (proto_publisher(), stdlib::proto_error());
    let (parent, name, params, reqs) = match stem {
        "_$s7Combine18PassthroughSubjectC" => (combine, "PassthroughSubject", 2, vec![(1, error)]),
        "_$s7Combine19CurrentValueSubjectC" => (combine, "CurrentValueSubject", 2, vec![(1, error)]),
        "_$s7Combine6FutureC" => (combine, "Future", 2, vec![(1, error)]),
        "_$s7Combine10PublishersO5ShareC" => (publishers, "Share", 1, vec![(0, publisher)]),
        "_$s7Combine10PublishersO9MulticastC" => (publishers, "Multicast", 2, vec![(0, publisher), (1, proto("Subject"))]),
        "_$s7Combine10PublishersO11AutoconnectC" => (publishers, "Autoconnect", 1, vec![(0, proto("ConnectablePublisher"))]),
        _ => abi::fatal(&format!("unknown Combine class {stem}")),
    };
    let d = gtype::class_desc(parent, name, params, &reqs);
    generic::register_runtime_class_layout(d, INSTANCE, crate::entry_addr!(obuntu_comb_class_destroy));
    d
}
macro_rules! class_type {
    ($desc:ident, $stem:expr) => {
        fn $desc() -> u64 {
            static D: OnceLock<u64> = OnceLock::new();
            *D.get_or_init(|| class_desc($stem))
        }
    };
}
class_type!(desc_passthrough, "_$s7Combine18PassthroughSubjectC");
class_type!(desc_current_value, "_$s7Combine19CurrentValueSubjectC");
class_type!(desc_future, "_$s7Combine6FutureC");
class_type!(desc_share, "_$s7Combine10PublishersO5ShareC");
class_type!(desc_multicast, "_$s7Combine10PublishersO9MulticastC");
class_type!(desc_autoconnect, "_$s7Combine10PublishersO11AutoconnectC");

fn ours() -> &'static Mutex<Vec<u64>> {
    static M: OnceLock<Mutex<Vec<u64>>> = OnceLock::new();
    M.get_or_init(|| {
        Mutex::new(vec![
            desc_passthrough(),
            desc_current_value(),
            desc_future(),
            desc_share(),
            desc_multicast(),
            desc_autoconnect(),
            timer_type().0,
            oop_type().0,
        ])
    })
}
/// The class (or a superclass of it) is one of ours.
fn is_ours(md: u64) -> bool {
    let list = lock(ours()).clone();
    let mut m = md;
    for _ in 0..16 {
        if m < 0x1000 {
            return false;
        }
        if list.contains(&generic::descriptor_of(m)) {
            return true;
        }
        m = metadata::class_superclass(m);
    }
    false
}

/// Engine publisher of an instance of one of our classes.
pub fn native_class_publisher(obj: u64) -> Option<Arc<dyn Pub>> {
    match instance_state(obj)? {
        Obj::Subject(c) => Some(Arc::new(CorePub(c.clone()))),
        Obj::Future(c) => Some(Arc::new(FuturePub(c.clone()))),
        Obj::Share(s) => Some(Arc::new(SharePub(s.clone()))),
        Obj::Multicast(m) => Some(Arc::new(MulticastPub(m.clone()))),
        Obj::Autoconnect(a) => Some(Arc::new(AutoPub(a.clone()))),
        Obj::Timer(t) => Some(Arc::new(CorePub(t.core.clone()))),
    }
}

fn generic_arg(md: u64, i: u64) -> u64 {
    rd64(generic::generic_args_ptr(md) + 8 * i)
}
/// The `Combine` class in `obj`'s ancestry whose generic arguments we read.
fn our_class(md: u64) -> u64 {
    let list = lock(ours()).clone();
    let mut m = md;
    for _ in 0..16 {
        if list.contains(&generic::descriptor_of(m)) {
            return m;
        }
        m = metadata::class_superclass(m);
    }
    md
}

// ---------------------------------------------------------------- subjects

fn new_subject(obj: u64, initial: Option<u64>) -> u64 {
    let md = our_class(rd64(obj));
    let (out, fail) = (generic_arg(md, 0), generic_arg(md, 1));
    let cv = generic::descriptor_of(md) == desc_current_value();
    let core = Core::new(cv, initial.map(|p| Val::take(out, p)));
    set_instance(obj, Obj::Subject(core), out, fail);
    obj
}
fn alloc(md: u64) -> u64 {
    let size = (metadata::class_instance_size(md) as usize).max(INSTANCE as usize);
    heap::swift_allocObject(md, size, 15)
}
fn subject_core(obj: u64) -> Option<Arc<Core>> {
    match instance_state(obj)? {
        Obj::Subject(c) | Obj::Future(c) => Some(c.clone()),
        Obj::Timer(t) => Some(t.core.clone()),
        _ => None,
    }
}

// PassthroughSubject() allocating (self = metadata) / initializing (self = object)
extern "C" fn body_pts_alloc(f: &mut abi::Frame) {
    let obj = alloc(f.self_);
    f.ret1(new_subject(obj, None));
}
crate::swift_entry!(obuntu_comb_pts_alloc, body_pts_alloc);
extern "C" fn body_pts_init(f: &mut abi::Frame) {
    f.ret1(new_subject(f.self_, None));
}
crate::swift_entry!(obuntu_comb_pts_init, body_pts_init);
// CurrentValueSubject(_ value): arg0 = &value (+1)
extern "C" fn body_cvs_alloc(f: &mut abi::Frame) {
    let obj = alloc(f.self_);
    f.ret1(new_subject(obj, Some(f.arg(0))));
}
crate::swift_entry!(obuntu_comb_cvs_alloc, body_cvs_alloc);
extern "C" fn body_cvs_init(f: &mut abi::Frame) {
    f.ret1(new_subject(f.self_, Some(f.arg(0))));
}
crate::swift_entry!(obuntu_comb_cvs_init, body_cvs_init);

// send(_ value): self = subject, arg0 = &value
extern "C" fn body_send(f: &mut abi::Frame) {
    let obj = f.self_;
    if let Some(c) = subject_core(obj) {
        c.send(Val::copy(rd64(obj + 24), f.arg(0)));
    }
}
crate::swift_entry!(obuntu_comb_send, body_send);
// send(completion:): arg0 = &completion
extern "C" fn body_send_completion(f: &mut abi::Frame) {
    let obj = f.self_;
    if let Some(c) = subject_core(obj) {
        c.complete(completion_from_swift(f.arg(0), rd64(obj + 32)));
    }
}
crate::swift_entry!(obuntu_comb_send_completion, body_send_completion);
// send(subscription:): arg0 = &(any Subscription)
extern "C" fn body_send_subscription(f: &mut abi::Frame) {
    let obj = f.self_;
    if let Some(c) = subject_core(obj) {
        c.add_upstream(Arc::new(SwiftSubscription::copy(f.arg(0))));
    }
}
crate::swift_entry!(obuntu_comb_send_subscription, body_send_subscription);
// CurrentValueSubject.value get: out = indirect
extern "C" fn body_cvs_get(f: &mut abi::Frame) {
    let obj = f.self_;
    match subject_core(obj).and_then(|c| c.current()) {
        Some(v) => v.move_into(f.indirect),
        None => abi::fatal("CurrentValueSubject.value read before it had a value"),
    }
}
crate::swift_entry!(obuntu_comb_cvs_get, body_cvs_get);
// value set: arg0 = &new (+1): stores and sends
extern "C" fn body_cvs_set(f: &mut abi::Frame) {
    let obj = f.self_;
    let v = Val::take(rd64(obj + 24), f.arg(0));
    if let Some(c) = subject_core(obj) {
        c.send(v);
    }
}
crate::swift_entry!(obuntu_comb_cvs_set, body_cvs_set);
// value _modify: arg0 = coroutine buffer; yields the address of a copy, sends it on resume
extern "C" fn body_cvs_modify(f: &mut abi::Frame) {
    let (buf, obj) = (f.arg(0), f.self_);
    let Some(v) = subject_core(obj).and_then(|c| c.current()) else { abi::fatal("CurrentValueSubject.value modified before it had a value") };
    let p = v.p;
    wr64(buf, obj);
    wr64(buf + 8, Box::into_raw(Box::new(v)) as u64);
    f.ret2(crate::entry_addr!(obuntu_comb_cvs_modify_resume), p);
}
crate::swift_entry!(obuntu_comb_cvs_modify, body_cvs_modify);
extern "C" fn body_cvs_modify_resume(f: &mut abi::Frame) {
    let buf = f.arg(0);
    let obj = rd64(buf);
    let v = unsafe { Box::from_raw(rd64(buf + 8) as *mut Val) };
    if let Some(c) = subject_core(obj) {
        c.send(*v);
    }
}
crate::swift_entry!(obuntu_comb_cvs_modify_resume, body_cvs_modify_resume);
// receive(subscriber:) on a subject class: self = object, arg0 = &subscriber, arg1 = S, arg2 = S wt
extern "C" fn body_class_receive(f: &mut abi::Frame) {
    let obj = f.self_;
    if let Some(p) = native_class_publisher(obj) {
        p.subscribe(subscriber_from_swift(f.arg(1), f.arg(0), f.arg(2)));
    }
}
crate::swift_entry!(obuntu_comb_class_receive, body_class_receive);
// Subject.send() where Output == Void: self = subject (class-bound), arg0 = Self, arg1 = wt
extern "C" fn body_send_void(f: &mut abi::Frame) {
    let obj = f.self_;
    if let Some(c) = subject_core(obj) {
        c.send(Val::build(metadata::empty_tuple(), |_| true).unwrap());
        return;
    }
    let wt = f.arg(1);
    let send = witness(wt, proto("Subject"), SUBJECT_SEND);
    if send != 0 {
        let unit = [0u64; 2];
        abi::call_self(send, obj, &[unit.as_ptr() as u64, f.arg(0), wt]);
    }
}
crate::swift_entry!(obuntu_comb_send_void, body_send_void);

const SUBJECT_SEND: &str = "_$s7Combine7SubjectP4sendyy6OutputQzFTq";
const SUBJECT_SEND_COMPLETION: &str = "_$s7Combine7SubjectP4send10completionyAA11SubscribersO10CompletionOy_7FailureQzG_tFTq";
const SUBJECT_SEND_SUBSCRIPTION: &str = "_$s7Combine7SubjectP4send12subscriptionyAA12Subscription_p_tFTq";
const SUBJECT_BASE_PUBLISHER: &str = "_$s7Combine7SubjectPAA9PublisherTb";

/// Witnesses of `Subject` (class-bound: self is the object).
extern "C" fn body_subject_w_send(f: &mut abi::Frame) {
    body_send(f)
}
crate::swift_entry!(obuntu_comb_subject_w_send, body_subject_w_send);

/// Publisher (and Subject) witness tables of a generic class `desc<Output, Failure>`.
extern "C" fn inst_class_publisher(wt: u64, ty: u64, _: u64) {
    let md = our_class(ty);
    let (out, fail) = class_output_failure(md);
    let p = proto_publisher();
    wr64(slot(wt, p, PUB_OUTPUT), out);
    wr64(slot(wt, p, PUB_FAILURE), fail);
    wr64(slot(wt, p, PUB_FAILURE_ERROR), conformance::swift_conformsToProtocol2(fail, stdlib::proto_error()));
    wr64(slot(wt, p, PUB_RECEIVE), crate::entry_addr!(obuntu_comb_class_receive_w));
}
extern "C" fn inst_class_subject(wt: u64, ty: u64, _: u64) {
    let s = proto("Subject");
    let pwt = conformance::swift_conformsToProtocol2(ty, proto_publisher());
    wr64(slot(wt, s, SUBJECT_BASE_PUBLISHER), pwt);
    wr64(slot(wt, s, SUBJECT_SEND), crate::entry_addr!(obuntu_comb_subject_w_send));
    wr64(slot(wt, s, SUBJECT_SEND_COMPLETION), crate::entry_addr!(obuntu_comb_send_completion));
    wr64(slot(wt, s, SUBJECT_SEND_SUBSCRIPTION), crate::entry_addr!(obuntu_comb_send_subscription));
}
// Publisher.receive witness for classes: self = &object
extern "C" fn body_class_receive_w(f: &mut abi::Frame) {
    let obj = rd64(f.self_);
    if let Some(p) = native_class_publisher(obj) {
        p.subscribe(subscriber_from_swift(f.arg(1), f.arg(0), f.arg(2)));
    }
}
crate::swift_entry!(obuntu_comb_class_receive_w, body_class_receive_w);

fn class_output_failure(md: u64) -> (u64, u64) {
    let d = generic::descriptor_of(md);
    if d == desc_share() || d == desc_autoconnect() {
        let up = generic_arg(md, 0);
        let wt = publisher_wt(up);
        return (output_of(up, wt), failure_of(up, wt));
    }
    if d == desc_multicast() {
        let subj = generic_arg(md, 1);
        let wt = publisher_wt(subj);
        return (output_of(subj, wt), failure_of(subj, wt));
    }
    (generic_arg(md, 0), generic_arg(md, 1))
}

fn class_conformance(d: u64, subject: bool) -> u64 {
    static M: OnceLock<Mutex<HashMap<(u64, bool), u64>>> = OnceLock::new();
    let m = M.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(&c) = lock(m).get(&(d, subject)) {
        return c;
    }
    let c = if subject {
        stdlib::make_generic_conformance_desc(proto("Subject"), d, inst_class_subject)
    } else {
        stdlib::make_generic_conformance_desc(proto_publisher(), d, inst_class_publisher)
    };
    *lock(m).entry((d, subject)).or_insert(c)
}

// ---------------------------------------------------------------- Future

// Future(_ attemptToFulfill: (@escaping Promise) -> Void): arg0/1 = closure (+1)
fn future_init(obj: u64, func: u64, ctx: u64) -> u64 {
    let md = our_class(rd64(obj));
    let (out, fail) = (generic_arg(md, 0), generic_arg(md, 1));
    let core = Core::new(false, None);
    set_instance(obj, Obj::Future(core.clone()), out, fail);
    let result_md = stdlib::md_result(out, fail, 0);
    // values wait for demand: a Future keeps its result and hands it to every subscriber
    let resolved: Arc<Mutex<Option<Completion>>> = Arc::new(Mutex::new(None));
    let r2 = resolved.clone();
    let c2 = core.clone();
    let (pf, pctx) = swift_closure(move |cf: &mut abi::Frame| {
        // Promise: (Result<Output, Failure>) -> Void, arg0 = &result
        if lock(&r2).is_some() {
            return;
        }
        let tmp = Val::copy(result_md, cf.arg(0));
        let tag = metadata::vwt_get_enum_tag(result_md, tmp.p);
        metadata::vwt_project_enum(result_md, tmp.p);
        let p = tmp.p;
        std::mem::forget(tmp);
        let (value, completion) = if tag == 0 {
            (Some(Val::take(out, p)), Completion::Finished)
        } else {
            (None, Completion::Failure(Val::take(fail, p)))
        };
        heap::swift_slowDealloc(p, 0, 0);
        *lock(&r2) = Some(completion.clone());
        c2.resolve_future(value, completion);
    });
    let attempt = Closure { f: func, ctx };
    attempt.call(&[pf, pctx], 0);
    heap::swift_release(pctx);
    obj
}
impl Core {
    /// A Future's result: kept for later subscribers, sent to the current ones as demand allows.
    fn resolve_future(self: &Arc<Core>, value: Option<Val>, c: Completion) {
        let subs: Vec<(u64, Arc<dyn Subscriber>, Demand)> = {
            let mut st = lock(&self.st);
            st.current = value.as_ref().map(|v| v.dup());
            st.done = Some(c.clone());
            st.subs.iter().map(|s| (s.id, s.down.clone(), s.demand)).collect()
        };
        for (id, down, demand) in subs {
            if value.is_some() && demand == 0 {
                continue; // delivered when demand arrives (request)
            }
            if let Some(v) = &value {
                down.receive(v.dup());
            }
            lock(&self.st).subs.retain(|s| s.id != id);
            down.receive_completion(c.clone());
        }
    }
    fn future_subscribe(self: &Arc<Core>, down: Arc<dyn Subscriber>) {
        let id = {
            let mut st = lock(&self.st);
            let id = st.next;
            st.next += 1;
            st.subs.push(SubSlot { id, down: down.clone(), demand: 0, pending: None });
            id
        };
        down.receive_subscription(Arc::new(FutureSub { core: Arc::downgrade(self), id }));
        // already failed (or finished without a value): complete at once
        let done = {
            let st = lock(&self.st);
            match (&st.done, &st.current) {
                (Some(c), None) => Some(c.clone()),
                _ => None,
            }
        };
        if let Some(c) = done {
            lock(&self.st).subs.retain(|s| s.id != id);
            down.receive_completion(c);
        }
    }
}
struct FutureSub {
    core: Weak<Core>,
    id: u64,
}
impl Subscription for FutureSub {
    fn request(&self, d: Demand) {
        let Some(core) = self.core.upgrade() else { return };
        let ready = {
            let mut st = lock(&core.st);
            let Some(s) = st.subs.iter_mut().find(|s| s.id == self.id) else { return };
            s.demand = add(s.demand, d);
            match (&st.done, &st.current) {
                (Some(c), Some(v)) => Some((v.dup(), c.clone())),
                _ => None,
            }
        };
        if let Some((v, c)) = ready {
            let down = {
                let mut st = lock(&core.st);
                let i = st.subs.iter().position(|s| s.id == self.id);
                i.map(|i| st.subs.remove(i).down)
            };
            if let Some(down) = down {
                down.receive(v);
                down.receive_completion(c);
            }
        }
    }
    fn cancel(&self) {
        if let Some(c) = self.core.upgrade() {
            c.cancel(self.id);
        }
    }
}
struct FuturePub(Arc<Core>);
impl Pub for FuturePub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        self.0.future_subscribe(s);
    }
}
extern "C" fn body_future_alloc(f: &mut abi::Frame) {
    let obj = alloc(f.self_);
    f.ret1(future_init(obj, f.arg(0), f.arg(1)));
}
crate::swift_entry!(obuntu_comb_future_alloc, body_future_alloc);
extern "C" fn body_future_init(f: &mut abi::Frame) {
    f.ret1(future_init(f.self_, f.arg(0), f.arg(1)));
}
crate::swift_entry!(obuntu_comb_future_init, body_future_init);

// ---------------------------------------------------------------- Share / Multicast / Autoconnect

pub struct ShareState {
    up: AnyPub,
    core: Mutex<Option<Arc<Core>>>,
}
struct SharePub(Arc<ShareState>);
/// Forwards an upstream into a subject core.
struct IntoCore(Arc<Core>);
impl Subscriber for IntoCore {
    fn receive_subscription(&self, s: Arc<dyn Subscription>) {
        self.0.add_upstream(s);
    }
    fn receive(&self, v: Val) -> Demand {
        self.0.send(v);
        0
    }
    fn receive_completion(&self, c: Completion) {
        self.0.complete(c);
    }
}
impl Pub for SharePub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        // one upstream subscription while anyone listens; a new one after it completed
        let (core, fresh) = {
            let mut g = lock(&self.0.core);
            match g.as_ref() {
                Some(c) if lock(&c.st).done.is_none() => (c.clone(), false),
                _ => {
                    let c = Core::new(false, None);
                    *g = Some(c.clone());
                    (c, true)
                }
            }
        };
        core.subscribe(s);
        if fresh {
            self.0.up.subscribe(Arc::new(IntoCore(core)));
        }
    }
}
// share(): self = &upstream, arg0 = Self; returns the class instance
extern "C" fn body_share(f: &mut abi::Frame) {
    let self_md = f.arg(0);
    let args = [self_md];
    let md = gtype::instantiate(desc_share(), &args);
    let obj = alloc(md);
    let st = Arc::new(ShareState { up: AnyPub::copy(self_md, f.self_, f.arg(1)), core: Mutex::new(None) });
    set_instance(obj, Obj::Share(st), self_md, 0);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_comb_share, body_share);

pub struct MulticastState {
    up: AnyPub,
    subject: AnyPub,
}
struct MulticastPub(Arc<MulticastState>);
impl Pub for MulticastPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        self.0.subject.subscribe(s);
    }
}
// multicast(subject:): arg0 = &subject, arg1 = Self, arg2 = S
extern "C" fn body_multicast(f: &mut abi::Frame) {
    let (subj, self_md, s_md) = (f.arg(0), f.arg(1), f.arg(2));
    let args = [self_md, s_md];
    let md = gtype::instantiate(desc_multicast(), &args);
    let obj = alloc(md);
    let st = Arc::new(MulticastState { up: AnyPub::copy(self_md, f.self_, 0), subject: AnyPub::copy(s_md, subj, 0) });
    set_instance(obj, Obj::Multicast(st), self_md, s_md);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_comb_multicast, body_multicast);
/// Sends what the upstream gives to a Swift subject through its witnesses.
struct IntoSubject {
    subject: AnyPub,
}
impl Subscriber for IntoSubject {
    fn receive_subscription(&self, s: Arc<dyn Subscription>) {
        s.request(UNLIMITED);
        if let Some(obj) = (metadata::is_class_kind(self.subject.val.md)).then(|| rd64(self.subject.val.p)) {
            if let Some(c) = subject_core(obj) {
                c.add_upstream(s);
            }
        }
    }
    fn receive(&self, v: Val) -> Demand {
        let obj = rd64(self.subject.val.p);
        if let Some(c) = subject_core(obj) {
            c.send(v);
        } else {
            let wt = conformance::swift_conformsToProtocol2(self.subject.val.md, proto("Subject"));
            let f = witness(wt, proto("Subject"), SUBJECT_SEND);
            if f != 0 {
                abi::call_self(f, obj, &[v.p, self.subject.val.md, wt]);
            }
        }
        0
    }
    fn receive_completion(&self, c: Completion) {
        let obj = rd64(self.subject.val.p);
        if let Some(core) = subject_core(obj) {
            core.complete(c);
        } else {
            let wt = conformance::swift_conformsToProtocol2(self.subject.val.md, proto("Subject"));
            let f = witness(wt, proto("Subject"), SUBJECT_SEND_COMPLETION);
            if f != 0 {
                let v = completion_to_swift(&c, self.subject.failure());
                abi::call_self(f, obj, &[v.p, self.subject.val.md, wt]);
            }
        }
    }
}
// Multicast.connect() -> Cancellable: self = object; the existential is returned indirectly
extern "C" fn body_multicast_connect(f: &mut abi::Frame) {
    let Some(Obj::Multicast(m)) = instance_state(f.self_) else { return };
    let cancel = connect_upstream(&m.up, Arc::new(IntoSubject { subject: m.subject.dup() }));
    super::subscribers::write_cancellable_existential(f.indirect, cancel);
}
crate::swift_entry!(obuntu_comb_multicast_connect, body_multicast_connect);

/// Subscribes `target` to `up` and returns an `AnyCancellable` that cancels it.
fn connect_upstream(up: &AnyPub, target: Arc<dyn Subscriber>) -> u64 {
    let slot: Arc<Mutex<Option<Arc<dyn Subscription>>>> = Arc::new(Mutex::new(None));
    struct Grab {
        inner: Arc<dyn Subscriber>,
        slot: Arc<Mutex<Option<Arc<dyn Subscription>>>>,
    }
    impl Subscriber for Grab {
        fn receive_subscription(&self, s: Arc<dyn Subscription>) {
            *lock(&self.slot) = Some(s.clone());
            self.inner.receive_subscription(s);
        }
        fn receive(&self, v: Val) -> Demand {
            self.inner.receive(v)
        }
        fn receive_completion(&self, c: Completion) {
            self.inner.receive_completion(c)
        }
    }
    up.subscribe(Arc::new(Grab { inner: target, slot: slot.clone() }));
    super::subscribers::cancellable_with(move || {
        if let Some(s) = lock(&slot).take() {
            s.cancel();
        }
    })
}

pub struct AutoState {
    up: AnyPub,
    connection: Mutex<Option<u64>>,
}
struct AutoPub(Arc<AutoState>);
const CONNECT: &str = "_$s7Combine20ConnectablePublisherP7connectAA11Cancellable_pyFTq";
impl Pub for AutoPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        self.0.up.subscribe(s);
        let mut c = lock(&self.0.connection);
        if c.is_none() {
            // connect the upstream once, on the first subscriber
            let up = &self.0.up;
            let wt = conformance::swift_conformsToProtocol2(up.val.md, proto("ConnectablePublisher"));
            let f = witness(wt, proto("ConnectablePublisher"), CONNECT);
            if f != 0 {
                let ex = [0u64; 5];
                let mut call = abi::SwiftCall { func: f, self_: up.val.p, indirect: ex.as_ptr() as u64, ..Default::default() };
                call.gpr[..2].copy_from_slice(&[up.val.md, wt]);
                abi::invoke(&mut call);
                *c = Some(ex[0]);
            }
        }
    }
}
// ConnectablePublisher.autoconnect(): self = &upstream, arg0 = Self
extern "C" fn body_autoconnect(f: &mut abi::Frame) {
    let self_md = f.arg(0);
    let args = [self_md];
    let md = gtype::instantiate(desc_autoconnect(), &args);
    let obj = alloc(md);
    let st = Arc::new(AutoState { up: AnyPub::copy(self_md, f.self_, 0), connection: Mutex::new(None) });
    set_instance(obj, Obj::Autoconnect(st), self_md, 0);
    f.ret1(obj);
}
crate::swift_entry!(obuntu_comb_autoconnect, body_autoconnect);

// ---------------------------------------------------------------- Timer.TimerPublisher

pub struct TimerState {
    core: Arc<Core>,
    interval: f64,
    run_loop: u64,
    running: Arc<std::sync::atomic::AtomicBool>,
}
fn timer_type() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| {
        let (d, md) = stdlib::make_class_type("Foundation", "NSTimer.TimerPublisher", INSTANCE, crate::entry_addr!(obuntu_comb_class_destroy));
        let date = super::super::overlays::md_date();
        let wt = publisher_wt_for(d, date, never());
        wr64(slot(wt, proto_publisher(), PUB_RECEIVE), crate::entry_addr!(obuntu_comb_class_receive_w));
        conformance::register_direct_conformance(md, proto_publisher(), wt);
        let cwt = stdlib::make_witness_table_unregistered(proto("ConnectablePublisher"), d, &[]);
        wr64(slot(cwt, proto("ConnectablePublisher"), "_$s7Combine20ConnectablePublisherPAA0B0Tb"), wt);
        wr64(slot(cwt, proto("ConnectablePublisher"), CONNECT), crate::entry_addr!(obuntu_comb_timer_connect_w));
        conformance::register_direct_conformance(md, proto("ConnectablePublisher"), cwt);
        (d, md)
    })
}
// Timer.publish(every:tolerance:on:in:options:): xmm0 = interval, arg0/1 = tolerance?, arg2 = run loop,
// arg3 = mode, arg4 = options?
extern "C" fn body_timer_publish(f: &mut abi::Frame) {
    let interval = f64::from_bits(f.xmm[0]).max(0.001);
    let run_loop = f.arg(2);
    let (_, md) = timer_type();
    let obj = alloc(md);
    let st = Arc::new(TimerState { core: Core::new(false, None), interval, run_loop: interop::objc_retain(run_loop), running: Arc::new(std::sync::atomic::AtomicBool::new(false)) });
    set_instance(obj, Obj::Timer(st), super::super::overlays::md_date(), never());
    f.ret1(obj);
}
crate::swift_entry!(obuntu_comb_timer_publish, body_timer_publish);
fn timer_connect(obj: u64) -> u64 {
    let Some(Obj::Timer(t)) = instance_state(obj) else { return super::subscribers::cancellable_with(|| {}) };
    let t = t.clone();
    if t.running.swap(true, std::sync::atomic::Ordering::AcqRel) {
        let r = t.running.clone();
        return super::subscribers::cancellable_with(move || r.store(false, std::sync::atomic::Ordering::Release));
    }
    fn tick(t: Arc<TimerState>) {
        let every = std::time::Duration::from_secs_f64(t.interval);
        super::time::after(every, move || {
            if !t.running.load(std::sync::atomic::Ordering::Acquire) {
                return;
            }
            let t2 = t.clone();
            let on_main = t.run_loop == 0 || t.run_loop == unsafe { crate::frameworks::objc::msg_send(crate::frameworks::objc::class_by_name("NSRunLoop"), "mainRunLoop", &[]) };
            let fire = move || {
                let now = crate::frameworks::corefoundation::cf::bridge::date_now();
                let v = Val::build(super::super::overlays::md_date(), |p| {
                    wr64(p, now.to_bits());
                    true
                })
                .unwrap();
                t2.core.send(v);
            };
            if on_main {
                crate::frameworks::dispatch::run_on_main(fire);
            } else {
                fire();
            }
            tick(t);
        });
    }
    tick(t.clone());
    let r = t.running.clone();
    super::subscribers::cancellable_with(move || r.store(false, std::sync::atomic::Ordering::Release))
}
// connect(): self = object (direct method) / &object (witness)
extern "C" fn body_timer_connect(f: &mut abi::Frame) {
    let c = timer_connect(f.self_);
    super::subscribers::write_cancellable_existential(f.indirect, c);
}
crate::swift_entry!(obuntu_comb_timer_connect, body_timer_connect);
extern "C" fn body_timer_connect_w(f: &mut abi::Frame) {
    let c = timer_connect(rd64(f.self_));
    super::subscribers::write_cancellable_existential(f.indirect, c);
}
crate::swift_entry!(obuntu_comb_timer_connect_w, body_timer_connect_w);

// ---------------------------------------------------------------- ObservableObjectPublisher

fn oop_type() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| {
        let (d, md) = stdlib::make_class_type("Combine", "ObservableObjectPublisher", INSTANCE, crate::entry_addr!(obuntu_comb_class_destroy));
        let wt = publisher_wt_for(d, metadata::empty_tuple(), never());
        wr64(slot(wt, proto_publisher(), PUB_RECEIVE), crate::entry_addr!(obuntu_comb_class_receive_w));
        conformance::register_direct_conformance(md, proto_publisher(), wt);
        let s = proto("Subject");
        let swt = stdlib::make_witness_table_unregistered(s, d, &[]);
        wr64(slot(swt, s, SUBJECT_BASE_PUBLISHER), wt);
        wr64(slot(swt, s, SUBJECT_SEND), crate::entry_addr!(obuntu_comb_subject_w_send));
        wr64(slot(swt, s, SUBJECT_SEND_COMPLETION), crate::entry_addr!(obuntu_comb_send_completion));
        wr64(slot(swt, s, SUBJECT_SEND_SUBSCRIPTION), crate::entry_addr!(obuntu_comb_send_subscription));
        conformance::register_direct_conformance(md, s, swt);
        (d, md)
    })
}
fn new_oop() -> u64 {
    let (_, md) = oop_type();
    let obj = alloc(md);
    set_instance(obj, Obj::Subject(Core::new(false, None)), metadata::empty_tuple(), never());
    obj
}
extern "C" fn body_oop_alloc(f: &mut abi::Frame) {
    f.ret1(new_oop());
}
crate::swift_entry!(obuntu_comb_oop_alloc, body_oop_alloc);
extern "C" fn body_oop_send(f: &mut abi::Frame) {
    if let Some(c) = subject_core(f.self_) {
        c.send(Val::build(metadata::empty_tuple(), |_| true).unwrap());
    }
}
crate::swift_entry!(obuntu_comb_oop_send, body_oop_send);

/// The `objectWillChange` publisher of each observable object (created on first use; the
/// publisher lives as long as the object).
fn will_change_map() -> &'static Mutex<HashMap<u64, u64>> {
    static M: OnceLock<Mutex<HashMap<u64, u64>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}
pub fn object_will_change(instance: u64) -> u64 {
    let mut m = lock(will_change_map());
    *m.entry(instance).or_insert_with(new_oop)
}
/// `@Published` properties call this before they change.
pub fn notify_object_will_change(instance: u64) {
    let p = lock(will_change_map()).get(&instance).copied();
    if let Some(p) = p {
        if let Some(c) = subject_core(p) {
            c.send(Val::build(metadata::empty_tuple(), |_| true).unwrap());
        }
    }
    super::super::swiftui::schedule_recompute_all();
}
/// The object went away: its publisher with it.
pub fn forget_object(instance: u64) {
    let p = lock(will_change_map()).remove(&instance);
    if let Some(p) = p {
        heap::swift_release(p);
    }
}
// ObservableObject.objectWillChange (default): self = object (class-bound); returns +1
extern "C" fn body_object_will_change(f: &mut abi::Frame) {
    let p = object_will_change(f.self_);
    f.ret1(heap::swift_retain(p));
}
crate::swift_entry!(obuntu_comb_object_will_change, body_object_will_change);

// ---------------------------------------------------------------- AnyPublisher

static PUBLISHER_BOX_MO: u64 = 80;

extern "C" fn body_publisher_box_destroy(f: &mut abi::Frame) {
    let obj = f.self_;
    let md = rd64(obj);
    let (base_md, field_off) = (rd64(md + 80), rd64(md + 96));
    if base_md != 0 && field_off >= 16 {
        metadata::vwt_destroy(base_md, obj + field_off);
    }
    let sz = metadata::class_instance_size(md);
    let am = metadata::class_instance_align_mask(md);
    heap::swift_deallocObject(obj, (sz as usize).max(16), (am as usize).max(7));
}
crate::swift_entry!(obuntu_comb_publisher_box_destroy, body_publisher_box_destroy);

/// `PublisherBox<P>`: Combine's private class behind `AnyPublisher` (apps' inlined
/// `eraseToAnyPublisher` builds these too): `base: P` at the offset in the field vector.
pub fn desc_publisher_box() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        let m = stdlib::module_desc("Combine");
        let pat = arena::alloc(32, 8);
        arena::set_rel(pat, 0);
        arena::set_rel(pat + 4, 0);
        abi::wr32(pat + 8, 0);
        let cache = arena::alloc(128, 8);
        let d = arena::alloc(68, 8);
        abi::wr32(d, desc::CK_CLASS | 0x80 | 0x40);
        arena::set_rel(d + 4, m);
        arena::set_rel(d + 8, arena::cstr("PublisherBox"));
        abi::wr32(d + 24, 2);
        abi::wr32(d + 28, 13);
        abi::wr32(d + 32, 3);
        abi::wr32(d + 36, 1);
        abi::wr32(d + 40, 12);
        arena::set_rel(d + 44, cache);
        arena::set_rel(d + 48, pat);
        abi::wr16(d + 52, 1);
        abi::wr16(d + 54, 0);
        abi::wr16(d + 56, 1);
        abi::wr16(d + 58, 0);
        abi::wr8(d + 60, desc::GP_HAS_KEY | desc::GP_KIND_TYPE);
        super::super::sections::register_type_descriptor(d);
        d
    })
}
pub fn publisher_box_metadata_for(base_md: u64, base_wt: u64) -> u64 {
    static CACHE: OnceLock<Mutex<HashMap<(u64, u64), u64>>> = OnceLock::new();
    let wt = if base_wt != 0 { base_wt } else { publisher_wt(base_md) };
    let mut g = lock(CACHE.get_or_init(|| Mutex::new(HashMap::new())));
    if let Some(&m) = g.get(&(base_md, wt)) {
        return m;
    }
    let am = metadata::align_mask_of(base_md);
    let bsz = metadata::size_of(base_md);
    let field_off = (16 + am) & !am;
    let inst_am = am.max(7);
    let inst_size = ((field_off + bsz + inst_am) & !inst_am).max(16);
    let full = arena::alloc(16 + 104, 16);
    wr64(full, crate::entry_addr!(obuntu_comb_publisher_box_destroy));
    wr64(full + 8, metadata::builtins().native);
    let md = full + 16;
    wr64(md, interop::swift_object_metaclass());
    wr64(md + 8, interop::swift_object_class());
    wr64(md + 32, 2);
    abi::wr32(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING);
    abi::wr32(md + 48, inst_size as u32);
    abi::wr16(md + 52, inst_am as u16);
    abi::wr32(md + 56, 120);
    abi::wr32(md + 60, 16);
    wr64(md + 64, desc_publisher_box());
    wr64(md + 80, base_md);
    wr64(md + 88, wt);
    wr64(md + 96, field_off as u64);
    g.insert((base_md, wt), md);
    md
}
extern "C" fn ma_publisher_box(_req: u64, base_md: u64, base_wt: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: publisher_box_metadata_for(base_md, base_wt), state: metadata::STATE_COMPLETE }
}
/// A new box holding a copy of the publisher at `p` (+1).
pub fn box_publisher(md: u64, p: u64, wt: u64) -> u64 {
    let bmd = publisher_box_metadata_for(md, wt);
    let obj = heap::swift_allocObject(bmd, metadata::class_instance_size(bmd) as usize, metadata::class_instance_align_mask(bmd) as usize);
    metadata::vwt_init_with_copy(md, obj + rd64(bmd + 96), p);
    obj
}
/// The publisher a box holds.
pub fn unbox(obj: u64) -> Option<AnyPub> {
    if obj < 0x1000 {
        return None;
    }
    let md = rd64(obj);
    if generic::descriptor_of(md) != desc_publisher_box() {
        return None;
    }
    let (base, wt, off) = (rd64(md + 80), rd64(md + 88), rd64(md + 96));
    Some(AnyPub::copy(base, obj + off, wt))
}

fn make_any_publisher(i: &Inst) -> Arc<dyn Pub> {
    let b = rd64(i.field(0));
    match unbox(b) {
        Some(p) => Arc::new(p),
        None => abi::fatal(&format!(
            "AnyPublisher<{}> at {:#x} holds {:#x} (isa {:#x}: {}), not a publisher box",
            generic::type_name(i.md, true),
            i.p,
            b,
            if b > 0x1000 { rd64(b) } else { 0 },
            if b > 0x1000 { generic::type_name(rd64(b), true) } else { "nothing".into() }
        )),
    }
}
pub static ANY_PUBLISHER: Spec = Spec {
    stem: "_$s7Combine12AnyPublisherV",
    name: "AnyPublisher",
    params: 2,
    fields: |_| vec![l_native()],
    output: Some(|a| a[0]),
    failure: Some(|a| a[1]),
    make: Some(make_any_publisher),
    abi_args: 3,
    ma: ma_any_publisher,
};
crate::combine_ma!(ma_any_publisher, ANY_PUBLISHER);
fn is_any_publisher(md: u64) -> bool {
    generic::descriptor_of(md) == descriptor(&ANY_PUBLISHER)
}
// eraseToAnyPublisher(): self = &publisher, arg0 = Self, arg1 = Self wt; returns the box (+1)
extern "C" fn body_erase(f: &mut abi::Frame) {
    let (md, wt) = (f.arg(0), f.arg(1));
    if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
        eprintln!("combine: eraseToAnyPublisher {} at {:#x} first word {:#x} from {}", generic::type_name(md, true), f.self_, rd64(f.self_), crate::loader::describe(crate::rosetta::current_guest_lr()));
    }
    if is_any_publisher(md) {
        return f.ret1(heap::swift_retain(rd64(f.self_)));
    }
    let b = box_publisher(md, f.self_, wt);
    if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
        eprintln!("combine:   -> box {b:#x} isa {:#x}", rd64(b));
    }
    f.ret1(b);
}
crate::swift_entry!(obuntu_comb_erase, body_erase);
// AnyPublisher(_ publisher: P): arg0 = &P (+1), arg1 = Output, arg2 = Failure, arg3 = P, arg4 = P wt
extern "C" fn body_any_publisher_init(f: &mut abi::Frame) {
    let (p, md, wt) = (f.arg(0), f.arg(3), f.arg(4));
    let b = if is_any_publisher(md) { heap::swift_retain(rd64(p)) } else { box_publisher(md, p, wt) };
    metadata::vwt_destroy(md, p);
    f.ret1(b);
}
crate::swift_entry!(obuntu_comb_any_publisher_init, body_any_publisher_init);

// ---------------------------------------------------------------- @Published

/// `Published<Value>` storage: one reference to a box (`PublishedBox`) holding a subject core
/// with the current value and the object it belongs to.
struct PublishedBox {
    core: Arc<Core>,
    owner: Mutex<u64>,
    value: u64,
}
fn md_published_box() -> u64 {
    static M: OnceLock<u64> = OnceLock::new();
    *M.get_or_init(|| stdlib::make_class_type("Combine", "_PublishedBox", 24, crate::entry_addr!(obuntu_comb_published_box_destroy)).1)
}
extern "C" fn body_published_box_destroy(f: &mut abi::Frame) {
    let obj = f.self_;
    let b = rd64(obj + 16);
    if b != 0 {
        unsafe { drop(Box::from_raw(b as *mut PublishedBox)) };
    }
    heap::swift_deallocObject(obj, 24, 7);
}
crate::swift_entry!(obuntu_comb_published_box_destroy, body_published_box_destroy);
fn published_box(obj: u64) -> Option<&'static PublishedBox> {
    if obj < 0x1000 || rd64(obj) != md_published_box() {
        return None;
    }
    Some(unsafe { &*(rd64(obj + 16) as *const PublishedBox) })
}
fn new_published_box(value_md: u64, v: Val) -> u64 {
    let obj = heap::swift_allocObject(md_published_box(), 24, 7);
    let b = PublishedBox { core: Core::new(true, Some(v)), owner: Mutex::new(0), value: value_md };
    wr64(obj + 16, Box::into_raw(Box::new(b)) as u64);
    obj
}

pub static PUBLISHED: Spec = Spec {
    stem: "_$s7Combine9PublishedV",
    name: "Published",
    params: 1,
    fields: |_| vec![l_native()],
    output: None,
    failure: None,
    make: None,
    abi_args: 1,
    ma: ma_published,
};
crate::combine_ma!(ma_published, PUBLISHED);
fn make_published_publisher(i: &Inst) -> Arc<dyn Pub> {
    match published_box(rd64(i.field(0))) {
        Some(b) => Arc::new(CorePub(b.core.clone())),
        None => abi::fatal("Published.Publisher holds no @Published storage"),
    }
}
pub static PUBLISHED_PUBLISHER: Spec = Spec {
    stem: "_$s7Combine9PublishedV9PublisherV",
    name: "Published.Publisher",
    params: 1,
    fields: |_| vec![l_native()],
    output: Some(|a| a[0]),
    failure: Some(|_| never()),
    make: Some(make_published_publisher),
    abi_args: 1,
    ma: ma_published_publisher,
};
crate::combine_ma!(ma_published_publisher, PUBLISHED_PUBLISHER);

// Published(initialValue:) / Published(wrappedValue:): arg0 = &value (+1), arg1 = Value
extern "C" fn body_published_init(f: &mut abi::Frame) {
    let (p, t) = (f.arg(0), f.arg(1));
    let b = new_published_box(t, Val::take(t, p));
    super::ops::build(&PUBLISHED, &[t], f.indirect, |at| wr64(at(0), b));
}
crate::swift_entry!(obuntu_comb_published_init, body_published_init);

/// The box of the `@Published` storage of `instance` (the storage key path reads it).
fn storage_box(instance: u64, storage_kp: u64) -> Option<&'static PublishedBox> {
    let mut storage = [0u64; 2];
    let root = [instance];
    keypath::get(storage.as_mut_ptr() as u64, root.as_ptr() as u64, storage_kp);
    let b = storage[0];
    // the read copied the storage (+1): the instance keeps the box alive
    heap::swift_release(b);
    let pb = published_box(b)?;
    let mut o = lock(&pb.owner);
    if *o == 0 {
        *o = instance;
    }
    Some(pb)
}
// static subscript(_enclosingInstance:wrapped:storage:) get: out = indirect,
// arg0 = instance, arg1 = wrapped key path, arg2 = storage key path
extern "C" fn body_published_get(f: &mut abi::Frame) {
    let (instance, storage_kp) = (f.arg(0), f.arg(2));
    match storage_box(instance, storage_kp).and_then(|b| b.core.current()) {
        Some(v) => v.move_into(f.indirect),
        None => abi::fatal("@Published property read before it was initialized"),
    }
}
crate::swift_entry!(obuntu_comb_published_get, body_published_get);
// set: arg0 = &new (+1), arg1 = instance, arg2 = wrapped, arg3 = storage
extern "C" fn body_published_set(f: &mut abi::Frame) {
    let (new, instance, storage_kp) = (f.arg(0), f.arg(1), f.arg(3));
    let Some(b) = storage_box(instance, storage_kp) else { abi::fatal("@Published property set before it was initialized") };
    let v = Val::take(b.value, new);
    // objectWillChange, then the property's own publisher (willSet order), then the store
    notify_object_will_change(instance);
    b.core.send(v);
}
crate::swift_entry!(obuntu_comb_published_set, body_published_set);
// modify: arg0 = coroutine buffer, arg1 = instance, arg2 = wrapped, arg3 = storage
extern "C" fn body_published_modify(f: &mut abi::Frame) {
    let (buf, instance, storage_kp) = (f.arg(0), f.arg(1), f.arg(3));
    let Some(b) = storage_box(instance, storage_kp) else { abi::fatal("@Published property modified before it was initialized") };
    let v = b.core.current().unwrap();
    let p = v.p;
    wr64(buf, b as *const PublishedBox as u64);
    wr64(buf + 8, Box::into_raw(Box::new(v)) as u64);
    wr64(buf + 16, instance);
    f.ret2(crate::entry_addr!(obuntu_comb_published_modify_resume), p);
}
crate::swift_entry!(obuntu_comb_published_modify, body_published_modify);
extern "C" fn body_published_modify_resume(f: &mut abi::Frame) {
    let buf = f.arg(0);
    let b = unsafe { &*(rd64(buf) as *const PublishedBox) };
    let v = unsafe { Box::from_raw(rd64(buf + 8) as *mut Val) };
    notify_object_will_change(rd64(buf + 16));
    b.core.send(*v);
}
crate::swift_entry!(obuntu_comb_published_modify_resume, body_published_modify_resume);
// projectedValue get: self = &Published, arg0 = Published<Value>; out = &Published.Publisher
extern "C" fn body_published_projected(f: &mut abi::Frame) {
    let b = heap::swift_retain(rd64(f.self_));
    let t = rd64(generic::generic_args_ptr(f.arg(0)));
    super::ops::build(&PUBLISHED_PUBLISHER, &[t], f.indirect, |at| wr64(at(0), b));
}
crate::swift_entry!(obuntu_comb_published_projected, body_published_projected);
// projectedValue set: arg0 = &publisher (+1), self = &Published
extern "C" fn body_published_projected_set(f: &mut abi::Frame) {
    let nb = rd64(f.arg(0));
    let old = rd64(f.self_);
    wr64(f.self_, nb);
    heap::swift_release(old);
}
crate::swift_entry!(obuntu_comb_published_projected_set, body_published_projected_set);

/// Sets a `@Published` value through its publisher (`assign(to: &$value)`).
pub fn published_publisher_send(p: u64, v: Val) {
    if let Some(b) = published_box(rd64(p)) {
        let owner = *lock(&b.owner);
        if owner != 0 {
            notify_object_will_change(owner);
        }
        b.core.send(v);
    }
}

// ---------------------------------------------------------------- resolution

pub static SPECS: &[&Spec] = &[&ANY_PUBLISHER, &PUBLISHED, &PUBLISHED_PUBLISHER];

pub fn resolve(name: &str) -> Option<u64> {
    let d = |f: fn() -> u64| f();
    Some(match name {
        "_$s7Combine18PassthroughSubjectCMn" => d(desc_passthrough),
        "_$s7Combine19CurrentValueSubjectCMn" => d(desc_current_value),
        "_$s7Combine6FutureCMn" => d(desc_future),
        "_$s7Combine10PublishersO5ShareCMn" => d(desc_share),
        "_$s7Combine10PublishersO9MulticastCMn" => d(desc_multicast),
        "_$s7Combine10PublishersO11AutoconnectCMn" => d(desc_autoconnect),
        "_$s7Combine18PassthroughSubjectCMa" => ma_class2::<0> as *const () as u64,
        "_$s7Combine19CurrentValueSubjectCMa" => ma_class2::<1> as *const () as u64,
        "_$s7Combine6FutureCMa" => ma_class2::<2> as *const () as u64,
        "_$s7Combine10PublishersO5ShareCMa" => ma_class1::<3> as *const () as u64,
        "_$s7Combine10PublishersO11AutoconnectCMa" => ma_class1::<5> as *const () as u64,
        "_$s7Combine18PassthroughSubjectCyxq_GAA9PublisherAAMc" => class_conformance(desc_passthrough(), false),
        "_$s7Combine19CurrentValueSubjectCyxq_GAA9PublisherAAMc" => class_conformance(desc_current_value(), false),
        "_$s7Combine18PassthroughSubjectCyxq_GAA0C0AAMc" => class_conformance(desc_passthrough(), true),
        "_$s7Combine19CurrentValueSubjectCyxq_GAA0C0AAMc" => class_conformance(desc_current_value(), true),
        "_$s7Combine6FutureCyxq_GAA9PublisherAAMc" => class_conformance(desc_future(), false),
        "_$s7Combine10PublishersO5ShareCy_xGAA9PublisherAAMc" => class_conformance(desc_share(), false),
        "_$s7Combine10PublishersO9MulticastCy_xq_GAA9PublisherAAMc" => class_conformance(desc_multicast(), false),
        "_$s7Combine10PublishersO11AutoconnectCy_xGAA9PublisherAAMc" => class_conformance(desc_autoconnect(), false),
        "_$s7Combine10PublishersO9MulticastCy_xq_GAA20ConnectablePublisherAAMc" => multicast_connectable(),
        "_$s7Combine18PassthroughSubjectCACyxq_GycfC" => crate::entry_addr!(obuntu_comb_pts_alloc),
        "_$s7Combine18PassthroughSubjectCACyxq_Gycfc" => crate::entry_addr!(obuntu_comb_pts_init),
        "_$s7Combine19CurrentValueSubjectCyACyxq_GxcfC" => crate::entry_addr!(obuntu_comb_cvs_alloc),
        "_$s7Combine19CurrentValueSubjectCyACyxq_Gxcfc" => crate::entry_addr!(obuntu_comb_cvs_init),
        "_$s7Combine18PassthroughSubjectC4sendyyxF" | "_$s7Combine19CurrentValueSubjectC4sendyyxF" => crate::entry_addr!(obuntu_comb_send),
        "_$s7Combine18PassthroughSubjectC4send10completionyAA11SubscribersO10CompletionOy_q_G_tF"
        | "_$s7Combine19CurrentValueSubjectC4send10completionyAA11SubscribersO10CompletionOy_q_G_tF" => crate::entry_addr!(obuntu_comb_send_completion),
        "_$s7Combine18PassthroughSubjectC4send12subscriptionyAA12Subscription_p_tF"
        | "_$s7Combine19CurrentValueSubjectC4send12subscriptionyAA12Subscription_p_tF" => crate::entry_addr!(obuntu_comb_send_subscription),
        "_$s7Combine19CurrentValueSubjectC5valuexvg" => crate::entry_addr!(obuntu_comb_cvs_get),
        "_$s7Combine19CurrentValueSubjectC5valuexvs" => crate::entry_addr!(obuntu_comb_cvs_set),
        "_$s7Combine19CurrentValueSubjectC5valuexvM" => crate::entry_addr!(obuntu_comb_cvs_modify),
        "_$s7Combine19CurrentValueSubjectC7receive10subscriberyqd___t5InputQyd__Rsz7FailureQyd__Rs_AA10SubscriberRd__lF"
        | "_$s7Combine18PassthroughSubjectC7receive10subscriberyqd___t5InputQyd__Rsz7FailureQyd__Rs_AA10SubscriberRd__lF" => {
            crate::entry_addr!(obuntu_comb_class_receive)
        }
        "_$s7Combine7SubjectPAAyt6OutputRtzrlE4sendyyF" => crate::entry_addr!(obuntu_comb_send_void),
        "_$s7Combine6FutureCyACyxq_Gyys6ResultOyxq_GcccfC" => crate::entry_addr!(obuntu_comb_future_alloc),
        "_$s7Combine6FutureCyACyxq_Gyys6ResultOyxq_Gcccfc" => crate::entry_addr!(obuntu_comb_future_init),
        "_$s7Combine9PublisherPAAE5shareAA10PublishersO5ShareCy_xGyF" => crate::entry_addr!(obuntu_comb_share),
        "_$s7Combine9PublisherPAAE9multicast7subjectAA10PublishersO9MulticastCy_xqd__Gqd___tAA7SubjectRd__7FailureQyd__ALRtz6OutputQyd__AORtzlF" => {
            crate::entry_addr!(obuntu_comb_multicast)
        }
        "_$s7Combine10PublishersO9MulticastC7connectAA11Cancellable_pyF" => crate::entry_addr!(obuntu_comb_multicast_connect),
        "_$s7Combine20ConnectablePublisherPAAE11autoconnectAA10PublishersO11AutoconnectCy_xGyF" => crate::entry_addr!(obuntu_comb_autoconnect),
        "_$sSo7NSTimerC10FoundationE7publish5every9tolerance2on2in7optionsAbCE14TimerPublisherCSd_SdSgSo9NSRunLoopCSo0kL4ModeaAnCE16SchedulerOptionsVSgtFZ" => {
            crate::entry_addr!(obuntu_comb_timer_publish)
        }
        "_$sSo7NSTimerC10FoundationE14TimerPublisherC7connect7Combine11Cancellable_pyF" => crate::entry_addr!(obuntu_comb_timer_connect),
        "_$sSo7NSTimerC10FoundationE14TimerPublisherCMn" => timer_type().0,
        "_$sSo7NSTimerC10FoundationE14TimerPublisherCMa" => ma_timer as *const () as u64,
        "_$sSo7NSTimerC10FoundationE14TimerPublisherC7Combine011ConnectableD0ACMc" => timer_connectable(),
        "_$s7Combine25ObservableObjectPublisherCMn" => oop_type().0,
        "_$s7Combine25ObservableObjectPublisherCMa" => ma_oop as *const () as u64,
        "_$s7Combine25ObservableObjectPublisherCN" => oop_type().1,
        "_$s7Combine25ObservableObjectPublisherCACycfC" => crate::entry_addr!(obuntu_comb_oop_alloc),
        "_$s7Combine25ObservableObjectPublisherC4sendyyF" => crate::entry_addr!(obuntu_comb_oop_send),
        "_$s7Combine25ObservableObjectPublisherCAA0D0AAWP" => conformance::swift_conformsToProtocol2(oop_type().1, proto("Subject")),
        "_$s7Combine25ObservableObjectPublisherCAA9PublisherAAMc" => rd64(conformance::swift_conformsToProtocol2(oop_type().1, proto_publisher())),
        "_$s7Combine16ObservableObjectPA2A0bC9PublisherC0c10WillChangeD0RtzrlE06objecteF0AEvg" => crate::entry_addr!(obuntu_comb_object_will_change),
        "_$s7Combine12PublisherBoxCMn" => desc_publisher_box(),
        "_$s7Combine12PublisherBoxCMo" => &PUBLISHER_BOX_MO as *const u64 as u64,
        "_$s7Combine12PublisherBoxCMa" => ma_publisher_box as *const () as u64,
        "_$s7Combine9PublisherPAAE010eraseToAnyB0AA0eB0Vy6OutputQz7FailureQzGyF" => crate::entry_addr!(obuntu_comb_erase),
        "_$s7Combine12AnyPublisherVyACyxq_Gqd__c6OutputQyd__Rsz7FailureQyd__Rs_AA0C0Rd__lufC" => crate::entry_addr!(obuntu_comb_any_publisher_init),
        "_$s7Combine9PublishedV12initialValueACyxGx_tcfC" | "_$s7Combine9PublishedV12wrappedValueACyxGx_tcfC" => crate::entry_addr!(obuntu_comb_published_init),
        "_$s7Combine9PublishedV14projectedValueAC9PublisherVyx_Gvg" => crate::entry_addr!(obuntu_comb_published_projected),
        "_$s7Combine9PublishedV14projectedValueAC9PublisherVyx_Gvs" => crate::entry_addr!(obuntu_comb_published_projected_set),
        "_$s7Combine9PublishedV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAHyqd__ACyxGGtcRld__CluigZ" => {
            crate::entry_addr!(obuntu_comb_published_get)
        }
        "_$s7Combine9PublishedV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAHyqd__ACyxGGtcRld__CluisZ" => {
            crate::entry_addr!(obuntu_comb_published_set)
        }
        "_$s7Combine9PublishedV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAHyqd__ACyxGGtcRld__CluiMZ" => {
            crate::entry_addr!(obuntu_comb_published_modify)
        }
        _ => return None,
    })
}

const DESCS: [fn() -> u64; 6] = [desc_passthrough, desc_current_value, desc_future, desc_share, desc_multicast, desc_autoconnect];
extern "C" fn ma_class2<const K: usize>(req: u64, a: u64, b: u64, c: u64) -> metadata::MetadataResponse {
    gtype::access(req, DESCS[K](), [a, b, c])
}
extern "C" fn ma_class1<const K: usize>(req: u64, a: u64, b: u64, c: u64) -> metadata::MetadataResponse {
    gtype::access(req, DESCS[K](), [a, b, c])
}
extern "C" fn ma_timer(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: timer_type().1, state: metadata::STATE_COMPLETE }
}
extern "C" fn ma_oop(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: oop_type().1, state: metadata::STATE_COMPLETE }
}
fn timer_connectable() -> u64 {
    rd64(conformance::swift_conformsToProtocol2(timer_type().1, proto("ConnectablePublisher")))
}
extern "C" fn inst_multicast_connectable(wt: u64, ty: u64, _: u64) {
    let c = proto("ConnectablePublisher");
    wr64(slot(wt, c, "_$s7Combine20ConnectablePublisherPAA0B0Tb"), conformance::swift_conformsToProtocol2(ty, proto_publisher()));
    wr64(slot(wt, c, CONNECT), crate::entry_addr!(obuntu_comb_multicast_connect_w));
}
extern "C" fn body_multicast_connect_w(f: &mut abi::Frame) {
    let mut g = abi::Frame { ..*f };
    g.self_ = rd64(f.self_);
    body_multicast_connect(&mut g);
}
crate::swift_entry!(obuntu_comb_multicast_connect_w, body_multicast_connect_w);
fn multicast_connectable() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| stdlib::make_generic_conformance_desc(proto("ConnectablePublisher"), desc_multicast(), inst_multicast_connectable))
}

/// Engine publisher behind a `Future` class instance.
pub fn future_publisher(obj: u64) -> Option<Arc<dyn Pub>> {
    match instance_state(obj)? {
        Obj::Future(c) => Some(Arc::new(FuturePub(c.clone()))),
        _ => None,
    }
}
