//! Publisher classes: `PassthroughSubject`, `CurrentValueSubject`, `Future`,
//! `ObservableObjectPublisher`, `Publishers.Share`, `Publishers.Multicast`,
//! `Publishers.Autoconnect` and `Timer.TimerPublisher`; and `AnyPublisher` with the
//! `PublisherBox` apps' own inlined code builds.
//!
//! An instance keeps its engine state in a Rust value at +16.

use super::core::*;
use super::protocols::*;
use super::subject::*;
use super::subscribers::{cancellable_existential, cancellable_with};
use super::types::*;
use crate::metadata::MetadataResponse;
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use crate::{conformance, generic_class, gtype, heap, metadata};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const INSTANCE_BYTES: u32 = 32;

/// What an instance of one of our classes holds.
pub enum Obj {
    Subject(Arc<Core>),
    Future(Arc<Core>),
    Share(Arc<ShareState>),
    Multicast(Arc<MulticastState>),
    Autoconnect(Arc<AutoState>),
    Timer(Arc<TimerState>),
}

/// The state of `obj`, an instance of one of our classes.
fn state<'a>(obj: u64) -> Option<&'a Obj> {
    if obj < 0x1000 || obj & 7 != 0 || !lock(classes()).contains(&rd64(obj)) {
        return None;
    }
    match rd64(obj + 16) {
        0 => fatal("a Combine object was used before it was initialized"),
        b => Some(unsafe { &*(b as *const Obj) }),
    }
}
fn set_state(obj: u64, o: Obj) -> u64 {
    wr64(obj + 16, Box::into_raw(Box::new(o)) as u64);
    obj
}

/// Metadata of every class instance type made here.
fn classes() -> &'static Mutex<std::collections::HashSet<u64>> {
    static C: OnceLock<Mutex<std::collections::HashSet<u64>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

fn class_metadata(desc: *const c_void, key: &[usize]) -> *const c_void {
    let args: Vec<*const c_void> = key.iter().map(|&a| a as *const c_void).collect();
    let md = generic_class::allocate(desc as usize, args.as_ptr(), args.len(), 0, 0) as u64;
    wr32(md + 0x30, INSTANCE_BYTES);
    heap::register_heap_destroyer(md as *const c_void, |obj| {
        let b = rd64(obj as u64 + 16);
        if b != 0 {
            wr64(obj as u64 + 16, 0);
            drop(unsafe { Box::from_raw(b as *mut Obj) });
        }
    });
    lock(classes()).insert(md);
    md as *const c_void
}

/// The classes: mangled stem, declaring namespace, name, parameters, their requirements.
type Class = (&'static str, Option<&'static str>, &'static str, u16);
const PASSTHROUGH: usize = 0;
const CURRENT_VALUE: usize = 1;
const FUTURE: usize = 2;
const SHARE: usize = 3;
const MULTICAST: usize = 4;
const AUTOCONNECT: usize = 5;
const OBSERVABLE: usize = 6;
const TIMER: usize = 7;
const CLASSES: [Class; 8] = [
    ("7Combine18PassthroughSubjectC", None, "PassthroughSubject", 2),
    ("7Combine19CurrentValueSubjectC", None, "CurrentValueSubject", 2),
    ("7Combine6FutureC", None, "Future", 2),
    ("7Combine10PublishersO5ShareC", Some("Publishers"), "Share", 1),
    ("7Combine10PublishersO9MulticastC", Some("Publishers"), "Multicast", 2),
    ("7Combine10PublishersO11AutoconnectC", Some("Publishers"), "Autoconnect", 1),
    ("7Combine25ObservableObjectPublisherC", None, "ObservableObjectPublisher", 0),
    ("So7NSTimerC10FoundationE14TimerPublisherC", Some("NSTimer"), "TimerPublisher", 0),
];

fn descriptors() -> &'static [u64; 8] {
    static D: OnceLock<[u64; 8]> = OnceLock::new();
    D.get_or_init(|| {
        let (publisher, error) = (proto_publisher(), known_protocol("s5ErrorP"));
        std::array::from_fn(|i| {
            let (stem, outer, name, params) = CLASSES[i];
            let reqs = match i {
                PASSTHROUGH | CURRENT_VALUE | FUTURE => vec![(1, error)],
                SHARE => vec![(0, publisher)],
                MULTICAST => vec![(0, publisher), (1, proto("Subject"))],
                AUTOCONNECT => vec![(0, proto("ConnectablePublisher"))],
                _ => vec![],
            };
            let parent = outer.map_or_else(module, namespace);
            let d = gtype::class_descriptor(parent, name, params, &reqs, class_metadata);
            metadata::register_host_generic_name(stem, d as *const c_void);
            if params == 0 {
                metadata::register_mangled_type(stem, gtype::instantiate(d, &[]) as *const c_void);
            }
            d
        })
    })
}
fn class_type(class: usize, args: &[u64]) -> u64 {
    gtype::instantiate(descriptors()[class], args)
}
fn new_object(md: u64) -> u64 {
    alloc_object(md, INSTANCE_BYTES as usize)
}
extern "C" fn class_accessor<const CLASS: usize>(_request: usize, a: usize, b: usize, c: usize) -> MetadataResponse {
    gtype::access(descriptors()[CLASS], [a, b, c])
}

/// Engine publisher of an instance of one of our classes.
pub fn native_class_publisher(obj: u64) -> Option<Arc<dyn Pub>> {
    Some(match state(obj)? {
        Obj::Subject(c) => Arc::new(CorePub(c.clone())),
        Obj::Future(c) => Arc::new(FuturePub(c.clone())),
        Obj::Share(s) => Arc::new(SharePub(s.clone())),
        Obj::Multicast(m) => Arc::new(MulticastPub(m.clone())),
        Obj::Autoconnect(a) => Arc::new(AutoPub(a.clone())),
        Obj::Timer(t) => Arc::new(CorePub(t.core.clone())),
    })
}

// ---------------------------------------------------------------- subjects

fn new_subject(obj: u64, initial: Option<u64>) -> u64 {
    let output = generic_arg(rd64(obj), 0);
    set_state(obj, Obj::Subject(Core::new(initial.map(|p| Val::take(output, p)))))
}
/// The core of a subject; anything else is an app's own subject.
fn subject_core(obj: u64) -> Option<Arc<Core>> {
    match state(obj)? {
        Obj::Subject(c) => Some(c.clone()),
        _ => None,
    }
}
fn our_subject(obj: u64) -> Arc<Core> {
    subject_core(obj).unwrap_or_else(|| fatal(&format!("{obj:#x} is not a Combine subject")))
}

// PassthroughSubject(): allocating (self = metadata) and initializing (self = object)
extern "C" fn body_pts_alloc(f: &mut SwiftFrame) {
    f.ret1(new_subject(new_object(f.self_), None));
}
crate::swift_entry!(obuntu_aot_comb_pts_alloc, body_pts_alloc);
extern "C" fn body_pts_init(f: &mut SwiftFrame) {
    f.ret1(new_subject(f.self_, None));
}
crate::swift_entry!(obuntu_aot_comb_pts_init, body_pts_init);
// CurrentValueSubject(_ value): arg0 = &value (+1)
extern "C" fn body_cvs_alloc(f: &mut SwiftFrame) {
    f.ret1(new_subject(new_object(f.self_), Some(f.arg(0))));
}
crate::swift_entry!(obuntu_aot_comb_cvs_alloc, body_cvs_alloc);
extern "C" fn body_cvs_init(f: &mut SwiftFrame) {
    f.ret1(new_subject(f.self_, Some(f.arg(0))));
}
crate::swift_entry!(obuntu_aot_comb_cvs_init, body_cvs_init);

// send(_ value): self = subject, arg0 = &value. `Subject` is class-bound, so its witness
// gets the object too.
extern "C" fn body_send(f: &mut SwiftFrame) {
    let v = Val::copy(generic_arg(rd64(f.self_), 0), f.arg(0));
    our_subject(f.self_).send(v);
}
crate::swift_entry!(obuntu_aot_comb_send, body_send);
// send(completion:): arg0 = &completion
extern "C" fn body_send_completion(f: &mut SwiftFrame) {
    let c = completion_from_swift(f.arg(0), generic_arg(rd64(f.self_), 1));
    our_subject(f.self_).complete(c);
}
crate::swift_entry!(obuntu_aot_comb_send_completion, body_send_completion);
// send(subscription:): arg0 = &(any Subscription)
extern "C" fn body_send_subscription(f: &mut SwiftFrame) {
    our_subject(f.self_).add_upstream(Arc::new(SwiftSubscription::copy(f.arg(0))));
}
crate::swift_entry!(obuntu_aot_comb_send_subscription, body_send_subscription);

fn current_value(obj: u64) -> Val {
    our_subject(obj).current().unwrap_or_else(|| fatal("a subject without a current value was read"))
}
// CurrentValueSubject.value get: out = indirect
extern "C" fn body_cvs_get(f: &mut SwiftFrame) {
    current_value(f.self_).move_into(f.indirect);
}
crate::swift_entry!(obuntu_aot_comb_cvs_get, body_cvs_get);
// value set: arg0 = &new (+1): stores and sends
extern "C" fn body_cvs_set(f: &mut SwiftFrame) {
    let v = Val::take(generic_arg(rd64(f.self_), 0), f.arg(0));
    our_subject(f.self_).send(v);
}
crate::swift_entry!(obuntu_aot_comb_cvs_set, body_cvs_set);
// value _modify: arg0 = coroutine buffer; yields the address of a copy, sends it on resume
extern "C" fn body_cvs_modify(f: &mut SwiftFrame) {
    let v = Box::new((our_subject(f.self_), current_value(f.self_)));
    let address = v.1.p();
    wr64(f.arg(0), Box::into_raw(v) as u64);
    f.ret2(cvs_modify_resume as *const () as u64, address);
}
crate::swift_entry!(obuntu_aot_comb_cvs_modify, body_cvs_modify);
extern "C" fn cvs_modify_resume(buffer: u64, _abort: u64) {
    let (core, v) = *unsafe { Box::from_raw(rd64(buffer) as *mut (Arc<Core>, Val)) };
    core.send(v);
}

// receive(subscriber:) on a class: self = object, arg0 = &subscriber, arg1 = S, then tables.
// S's own conformance is looked up: the tables before it depend on the class.
extern "C" fn body_class_receive(f: &mut SwiftFrame) {
    subscribe_swift(f.self_, f.arg(1), f.arg(0));
}
crate::swift_entry!(obuntu_aot_comb_class_receive, body_class_receive);
// `Publisher.receive` witness for classes: self = &object
extern "C" fn body_class_receive_w(f: &mut SwiftFrame) {
    subscribe_swift(rd64(f.self_), f.arg(1), f.arg(0));
}
crate::swift_entry!(obuntu_aot_comb_class_receive_w, body_class_receive_w);
fn subscribe_swift(obj: u64, subscriber_type: u64, subscriber: u64) {
    match native_class_publisher(obj) {
        Some(p) => p.subscribe(subscriber_from_swift(subscriber_type, subscriber, 0)),
        None => fatal(&format!("{obj:#x} is not a Combine publisher")),
    }
}

// Subject.send() where Output == Void: self = subject, arg0 = Self, arg1 = Self: Subject
extern "C" fn body_send_void(f: &mut SwiftFrame) {
    match subject_core(f.self_) {
        Some(c) => c.send(Val::void()),
        None => {
            let unit = Val::void();
            call(witness(f.arg(1), SUBJECT_SEND), f.self_, 0, &[unit.p(), f.arg(0), f.arg(1)]);
        }
    }
}
crate::swift_entry!(obuntu_aot_comb_send_void, body_send_void);

fn output_failure(ty: u64) -> (u64, u64) {
    let d = descriptor_of(ty);
    let class = descriptors().iter().position(|&x| x == d).expect("a Combine class");
    match class {
        SHARE | AUTOCONNECT => (output_of(generic_arg(ty, 0)), failure_of(generic_arg(ty, 0))),
        MULTICAST => (output_of(generic_arg(ty, 1)), failure_of(generic_arg(ty, 1))),
        OBSERVABLE => (known_type("yt"), never()),
        TIMER => (known_type("10Foundation4DateV"), never()),
        _ => (generic_arg(ty, 0), generic_arg(ty, 1)),
    }
}
fn publisher_conformance_of(class: usize) -> u64 {
    conformance::define(descriptors()[class], proto_publisher(), None, |ty| {
        let (output, failure) = output_failure(ty);
        let mut w = publisher_witnesses(output, failure);
        w.push((slot(PUB_RECEIVE), crate::swift_entry_addr!(obuntu_aot_comb_class_receive_w) as u64));
        w
    })
}
fn subject_conformance_of(class: usize) -> u64 {
    conformance::define(descriptors()[class], proto("Subject"), None, |ty| {
        vec![
            (slot(SUBJECT_BASE_PUBLISHER), publisher_wt(ty)),
            (slot(SUBJECT_SEND), crate::swift_entry_addr!(obuntu_aot_comb_send) as u64),
            (slot(SUBJECT_SEND_COMPLETION), crate::swift_entry_addr!(obuntu_aot_comb_send_completion) as u64),
            (slot(SUBJECT_SEND_SUBSCRIPTION), crate::swift_entry_addr!(obuntu_aot_comb_send_subscription) as u64),
        ]
    })
}
fn connectable_conformance_of(class: usize) -> u64 {
    conformance::define(descriptors()[class], proto("ConnectablePublisher"), None, |ty| {
        vec![
            (slot(CONNECTABLE_BASE_PUBLISHER), publisher_wt(ty)),
            (slot(CONNECT), crate::swift_entry_addr!(obuntu_aot_comb_connect_w) as u64),
        ]
    })
}

// ---------------------------------------------------------------- Future

// Future(_ attemptToFulfill: (@escaping Promise) -> Void): arg0/1 = closure (+1)
fn future_init(obj: u64, attempt: Closure) -> u64 {
    let md = rd64(obj);
    let (output, failure) = (generic_arg(md, 0), generic_arg(md, 1));
    let core = Core::new(None);
    set_state(obj, Obj::Future(core.clone()));
    let result = result_of(output, failure);
    let resolved = AtomicBool::new(false);
    // Promise: (Result<Output, Failure>) -> Void, arg0 = &result; only the first call counts
    let (promise, context) = swift_closure(move |f| {
        if resolved.swap(true, Ordering::AcqRel) {
            return;
        }
        let r = Val::copy(result, f.arg(0));
        let failed = enum_case(result, r.p()) != 0;
        r.consume(|p| {
            enum_project(result, p);
            if failed {
                core.fulfil(None, Completion::Failure(Val::take(failure, p)));
            } else {
                core.fulfil(Some(Val::take(output, p)), Completion::Finished);
            }
        });
    });
    let _ = attempt.call(&[promise, context], 0);
    release(context);
    obj
}
extern "C" fn body_future_alloc(f: &mut SwiftFrame) {
    f.ret1(future_init(new_object(f.self_), Closure::owned(f.arg(0), f.arg(1))));
}
crate::swift_entry!(obuntu_aot_comb_future_alloc, body_future_alloc);
extern "C" fn body_future_init(f: &mut SwiftFrame) {
    f.ret1(future_init(f.self_, Closure::owned(f.arg(0), f.arg(1))));
}
crate::swift_entry!(obuntu_aot_comb_future_init, body_future_init);

// ---------------------------------------------------------------- Share / Multicast / Autoconnect

/// `share()`: one upstream subscription while anyone listens.
pub struct ShareState {
    upstream: AnyPub,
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
        let (core, fresh) = {
            let mut g = lock(&self.0.core);
            match g.as_ref().filter(|c| !c.is_done()) {
                Some(c) => (c.clone(), false),
                None => {
                    let c = Core::new(None);
                    // When the last subscriber leaves, the upstream is cancelled and the next
                    // one starts over.
                    let state = Arc::downgrade(&self.0);
                    c.when_idle(move |core| {
                        if let Some(state) = state.upgrade() {
                            let mut g = lock(&state.core);
                            if g.as_ref().is_some_and(|c| std::ptr::eq(&**c, core)) {
                                *g = None;
                            }
                        }
                        core.cancel_upstreams();
                    });
                    *g = Some(c.clone());
                    (c, true)
                }
            }
        };
        core.subscribe(s);
        if fresh {
            self.0.upstream.subscribe(Arc::new(IntoCore(core)));
        }
    }
}
// share(): self = &upstream, arg0 = Self; returns the class instance
extern "C" fn body_share(f: &mut SwiftFrame) {
    let upstream = AnyPub::copy(f.arg(0), f.self_);
    let obj = new_object(class_type(SHARE, &[f.arg(0)]));
    f.ret1(set_state(obj, Obj::Share(Arc::new(ShareState { upstream, core: Mutex::new(None) }))));
}
crate::swift_entry!(obuntu_aot_comb_share, body_share);

pub struct MulticastState {
    upstream: AnyPub,
    /// The subject: one reference.
    subject: AnyPub,
}
struct MulticastPub(Arc<MulticastState>);
impl Pub for MulticastPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        self.0.subject.subscribe(s);
    }
}
// multicast(subject:): arg0 = the subject (class-bound), arg1 = Self, arg2 = S
extern "C" fn body_multicast(f: &mut SwiftFrame) {
    let (subject, self_md, s_md) = ([f.arg(0)], f.arg(1), f.arg(2));
    let state = MulticastState {
        upstream: AnyPub::copy(self_md, f.self_),
        subject: AnyPub::copy(s_md, subject.as_ptr() as u64),
    };
    let obj = new_object(class_type(MULTICAST, &[self_md, s_md]));
    f.ret1(set_state(obj, Obj::Multicast(Arc::new(state))));
}
crate::swift_entry!(obuntu_aot_comb_multicast, body_multicast);

/// Sends what the upstream gives to an app's own subject through its witnesses.
struct IntoSubject {
    subject: AnyPub,
    wt: u64,
}
impl IntoSubject {
    fn send(&self, requirement: &str, argument: &Val) {
        let v = &self.subject.val;
        call(witness(self.wt, requirement), rd64(v.p()), 0, &[argument.p(), v.md(), self.wt]);
    }
}
impl Subscriber for IntoSubject {
    fn receive_subscription(&self, s: Arc<dyn Subscription>) {
        self.send(SUBJECT_SEND_SUBSCRIPTION, &subscription_existential(s));
    }
    fn receive(&self, v: Val) -> Demand {
        self.send(SUBJECT_SEND, &v);
        0
    }
    fn receive_completion(&self, c: Completion) {
        self.send(SUBJECT_SEND_COMPLETION, &completion_to_swift(&c, self.subject.failure()));
    }
}
fn multicast_connect(m: &MulticastState) -> u64 {
    let subject = m.subject.clone();
    let target: Arc<dyn Subscriber> = match subject_core(rd64(subject.val.p())) {
        Some(core) => Arc::new(IntoCore(core)),
        None => Arc::new(IntoSubject { wt: conforms(subject.val.md(), proto("Subject")), subject }),
    };
    /// Keeps the connection's subscription for the `Cancellable` `connect()` returns.
    struct Connection {
        target: Arc<dyn Subscriber>,
        upstream: Arc<Upstream>,
    }
    impl Subscriber for Connection {
        fn receive_subscription(&self, s: Arc<dyn Subscription>) {
            if self.upstream.set(s.clone()) {
                self.target.receive_subscription(s);
            }
        }
        fn receive(&self, v: Val) -> Demand {
            self.target.receive(v)
        }
        fn receive_completion(&self, c: Completion) {
            self.upstream.clear();
            self.target.receive_completion(c)
        }
    }
    let upstream = Arc::new(Upstream::default());
    m.upstream.subscribe(Arc::new(Connection { target, upstream: upstream.clone() }));
    cancellable_with(move || upstream.cancel())
}

/// `connect()` of our connectable classes: an `AnyCancellable` (+1).
fn connect(obj: u64) -> u64 {
    match state(obj) {
        Some(Obj::Multicast(m)) => multicast_connect(m),
        Some(Obj::Timer(t)) => timer_connect(t),
        _ => fatal("connect() on something that is not connectable"),
    }
}
// connect() -> any Cancellable, returned indirectly: self = object (method) / &object (witness)
extern "C" fn body_connect(f: &mut SwiftFrame) {
    cancellable_existential(connect(f.self_)).move_into(f.indirect);
}
crate::swift_entry!(obuntu_aot_comb_connect, body_connect);
extern "C" fn body_connect_w(f: &mut SwiftFrame) {
    cancellable_existential(connect(rd64(f.self_))).move_into(f.indirect);
}
crate::swift_entry!(obuntu_aot_comb_connect_w, body_connect_w);

/// `autoconnect()`: connected while anyone listens.
pub struct AutoState {
    upstream: AnyPub,
    /// Subscribers, and the connection (`any Cancellable`) while there are any.
    connection: Mutex<(usize, Option<Val>)>,
}
impl AutoState {
    fn left(&self) {
        let connection = {
            let mut g = lock(&self.connection);
            g.0 -= 1;
            if g.0 == 0 { g.1.take() } else { None }
        };
        if let Some(c) = connection {
            let (v, md, wt) = open_existential(c.p());
            call(witness(wt, CANCELLABLE_CANCEL), v, 0, &[md, wt]);
        }
    }
}
struct AutoPub(Arc<AutoState>);
/// One subscriber of an `Autoconnect`, counted until it cancels or completes.
struct Counted {
    down: Arc<dyn Subscriber>,
    upstream: Upstream,
    state: Arc<AutoState>,
    gone: AtomicBool,
}
impl Counted {
    fn leave(&self) {
        if !self.gone.swap(true, Ordering::AcqRel) {
            self.state.left();
        }
    }
}
struct CountedSubscription(Arc<Counted>);
impl Subscription for CountedSubscription {
    fn request(&self, d: Demand) {
        self.0.upstream.request(d);
    }
    fn cancel(&self) {
        self.0.upstream.cancel();
        self.0.leave();
    }
}
struct CountedSubscriber(Arc<Counted>);
impl Subscriber for CountedSubscriber {
    fn receive_subscription(&self, s: Arc<dyn Subscription>) {
        if self.0.upstream.set(s) {
            self.0.down.receive_subscription(Arc::new(CountedSubscription(self.0.clone())));
        }
    }
    fn receive(&self, v: Val) -> Demand {
        self.0.down.receive(v)
    }
    fn receive_completion(&self, c: Completion) {
        self.0.upstream.clear();
        self.0.leave();
        self.0.down.receive_completion(c);
    }
}
impl Pub for AutoPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        lock(&self.0.connection).0 += 1;
        let counted = Counted { down: s, upstream: Upstream::default(), state: self.0.clone(), gone: AtomicBool::new(false) };
        self.0.upstream.subscribe(Arc::new(CountedSubscriber(Arc::new(counted))));
        let connect_now = {
            let g = lock(&self.0.connection);
            g.0 == 1 && g.1.is_none()
        };
        if connect_now {
            let up = &self.0.upstream.val;
            let wt = conforms(up.md(), proto("ConnectablePublisher"));
            let c = Val::make(existential_of(proto_cancellable()), |out| {
                call(witness(wt, CONNECT), up.p(), out, &[up.md(), wt]);
            });
            lock(&self.0.connection).1 = Some(c);
        }
    }
}
// ConnectablePublisher.autoconnect(): self = &upstream, arg0 = Self
extern "C" fn body_autoconnect(f: &mut SwiftFrame) {
    let upstream = AnyPub::copy(f.arg(0), f.self_);
    let obj = new_object(class_type(AUTOCONNECT, &[f.arg(0)]));
    f.ret1(set_state(obj, Obj::Autoconnect(Arc::new(AutoState { upstream, connection: Mutex::new((0, None)) }))));
}
crate::swift_entry!(obuntu_aot_comb_autoconnect, body_autoconnect);

// ---------------------------------------------------------------- Timer.TimerPublisher

pub struct TimerState {
    core: Arc<Core>,
    interval: Duration,
    run_loop: Val,
}
// Timer.publish(every:tolerance:on:in:options:): xmm0 = interval, arg0/1 = tolerance?,
// arg2 = run loop, arg3 = mode, arg4 = options?
extern "C" fn body_timer_publish(f: &mut SwiftFrame) {
    let run_loop = [f.arg(2)];
    let state = TimerState {
        core: Core::new(None),
        // Timers never fire more often than this.
        interval: Duration::from_secs_f64(f.f64_arg(0).max(0.0001)),
        run_loop: Val::copy(l_object(), run_loop.as_ptr() as u64),
    };
    let obj = new_object(class_type(TIMER, &[]));
    f.ret1(set_state(obj, Obj::Timer(Arc::new(state))));
}
crate::swift_entry!(obuntu_aot_comb_timer_publish, body_timer_publish);
fn timer_connect(t: &Arc<TimerState>) -> u64 {
    let live = Arc::new(AtomicBool::new(true));
    fn arm(t: Arc<TimerState>, live: Arc<AtomicBool>, due: std::time::Instant) {
        let wait = due.saturating_duration_since(std::time::Instant::now());
        super::time::after(wait, move || {
            if !live.load(Ordering::Acquire) {
                return;
            }
            let (t2, live2) = (t.clone(), live.clone());
            super::time::on_run_loop(rd64(t.run_loop.p()), move || {
                if live2.load(Ordering::Acquire) {
                    let now = obuntu_abi_darwin::runloop::cf_absolute_time_now();
                    t2.core.send(Val::make(known_type("10Foundation4DateV"), |p| wr64(p, now.to_bits())));
                }
            });
            // Times are multiples of the interval from the start, so delays do not add up.
            let mut next = due + t.interval;
            let now = std::time::Instant::now();
            while next <= now {
                next += t.interval;
            }
            arm(t, live, next);
        });
    }
    arm(t.clone(), live.clone(), std::time::Instant::now() + t.interval);
    cancellable_with(move || live.store(false, Ordering::Release))
}

// ---------------------------------------------------------------- ObservableObjectPublisher

/// A new `ObservableObjectPublisher` (+1).
pub fn new_observable_publisher() -> u64 {
    new_subject(new_object(class_type(OBSERVABLE, &[])), None)
}
/// `ObservableObjectPublisher.send()`.
pub fn send_change(publisher: u64) {
    our_subject(publisher).send(Val::void());
}
extern "C" fn body_oop_alloc(f: &mut SwiftFrame) {
    f.ret1(new_observable_publisher());
}
crate::swift_entry!(obuntu_aot_comb_oop_alloc, body_oop_alloc);
extern "C" fn body_oop_send(f: &mut SwiftFrame) {
    send_change(f.self_);
}
crate::swift_entry!(obuntu_aot_comb_oop_send, body_oop_send);

// ---------------------------------------------------------------- boxes with a value of generic type

/// A class `Name<Base>` holding `base: Base`, laid out as apps' inlined code expects: after
/// the header come `Base`, its witness table, and the offset of `base`.
pub struct ValueBox {
    name: &'static str,
    protocol: &'static str,
    descriptor: OnceLock<u64>,
}
/// Position of a value box's own members in its metadata (`…Mo`).
static BOX_MEMBERS: [usize; 3] = [generic_class::HEADER_BYTES, 2, 13];
const BASE_OFFSET: u64 = generic_class::HEADER_BYTES as u64 + 16;

/// `PublisherBox<P>`: what `AnyPublisher` refers to.
pub static PUBLISHER_BOX: ValueBox = ValueBox { name: "PublisherBox", protocol: "Publisher", descriptor: OnceLock::new() };
/// `AnySubscriberBox<S>`: what `AnySubscriber` refers to.
pub static SUBSCRIBER_BOX: ValueBox = ValueBox { name: "AnySubscriberBox", protocol: "Subscriber", descriptor: OnceLock::new() };

impl ValueBox {
    pub fn descriptor(&self) -> u64 {
        fn instantiate(desc: *const c_void, key: &[usize]) -> *const c_void {
            let args: Vec<*const c_void> = key.iter().map(|&a| a as *const c_void).collect();
            let md = generic_class::allocate(desc as usize, args.as_ptr(), args.len(), 0, 1) as u64;
            let (base, mask) = (key[0] as u64, align_mask_of(key[0] as u64) as u64);
            let offset = (16 + mask) & !mask;
            wr64(md + BASE_OFFSET, offset);
            wr32(md + 0x30, (offset as usize + size_of(base)) as u32);
            wr16(md + 0x34, mask.max(7) as u16);
            heap::register_heap_destroyer(md as *const c_void, |obj| {
                let md = rd64(obj as u64);
                destroy(generic_arg(md, 0), obj as u64 + rd64(md + BASE_OFFSET));
            });
            md as *const c_void
        }
        *self.descriptor.get_or_init(|| {
            let d = gtype::class_descriptor(module(), self.name, 1, &[(0, proto(self.protocol))], instantiate);
            let name = format!("7Combine{}{}C", self.name.len(), self.name);
            metadata::register_host_generic_name(&name, d as *const c_void);
            d
        })
    }
    /// A new box (+1) whose value `fill` initialises.
    pub fn make(&self, base: u64, fill: impl FnOnce(u64)) -> u64 {
        let md = gtype::instantiate(self.descriptor(), &[base]);
        self.make_of(md, fill)
    }
    pub fn make_of(&self, md: u64, fill: impl FnOnce(u64)) -> u64 {
        let obj = heap::swift_allocObject(md as *const c_void, rd32(md + 0x30) as usize, align_mask_of(generic_arg(md, 0)).max(15)) as u64;
        fill(obj + rd64(md + BASE_OFFSET));
        obj
    }
    /// The type, address and witness table of the value in `obj`, if it is such a box.
    pub fn open(&self, obj: u64) -> Option<(u64, u64, u64)> {
        let md = if obj < 0x1000 { 0 } else { rd64(obj) };
        if md < 0x1000 || descriptor_of(md) != self.descriptor() {
            return None;
        }
        Some((generic_arg(md, 0), obj + rd64(md + BASE_OFFSET), generic_arg(md, 1)))
    }
}

// ---------------------------------------------------------------- AnyPublisher

fn make_any_publisher(i: &Inst) -> Arc<dyn Pub> {
    match PUBLISHER_BOX.open(rd64(i.field(0))) {
        Some((md, p, _)) => Arc::new(AnyPub::copy(md, p)),
        None => fatal(&format!("{} does not hold a publisher box", type_name(i.md))),
    }
}
pub static ANY_PUBLISHER: Spec = Spec {
    stem: "_$s7Combine12AnyPublisherV",
    name: "AnyPublisher",
    params: 2,
    fields: |_| vec![l_object()],
    output: Some(|a| a[0]),
    failure: Some(|a| a[1]),
    make: Some(make_any_publisher),
    ma: ma_any_publisher,
};
combine_accessor!(ma_any_publisher, ANY_PUBLISHER);
/// The box (+1) of an `AnyPublisher` for the publisher at `p`; erasing twice adds nothing.
fn erase(md: u64, p: u64) -> u64 {
    if descriptor_of(md) == descriptor(&ANY_PUBLISHER) {
        return retain(rd64(p));
    }
    PUBLISHER_BOX.make(md, |at| init_copy(md, at, p))
}
// eraseToAnyPublisher(): self = &publisher, arg0 = Self; the one-word struct comes back
// directly (the indirect-result register belongs to the caller)
extern "C" fn body_erase(f: &mut SwiftFrame) {
    f.ret1(erase(f.arg(0), f.self_));
}
crate::swift_entry!(obuntu_aot_comb_erase, body_erase);
// AnyPublisher(_ publisher: P): arg0 = &P (+1), arg1 = Output, arg2 = Failure, arg3 = P
extern "C" fn body_any_publisher_init(f: &mut SwiftFrame) {
    let publisher = Val::take(f.arg(3), f.arg(0));
    f.ret1(erase(publisher.md(), publisher.p()));
}
crate::swift_entry!(obuntu_aot_comb_any_publisher_init, body_any_publisher_init);

// ---------------------------------------------------------------- symbols

pub static SPECS: &[&Spec] = &[&ANY_PUBLISHER];

extern "C" fn publisher_box_accessor(_request: usize, a: usize, b: usize, c: usize) -> MetadataResponse {
    gtype::access(PUBLISHER_BOX.descriptor(), [a, b, c])
}
/// Position of the classes' own members in their metadata, and its extents.
static MEMBERS: [usize; 3] = [generic_class::HEADER_BYTES, 2, 13];

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let observable = class_type(OBSERVABLE, &[]);
    for class in [PASSTHROUGH, CURRENT_VALUE, FUTURE, SHARE, MULTICAST, AUTOCONNECT, OBSERVABLE, TIMER] {
        publisher_conformance_of(class);
    }
    syms.extend([
        ("_$s7Combine18PassthroughSubjectCACyxq_GycfC", crate::swift_entry_addr!(obuntu_aot_comb_pts_alloc)),
        ("_$s7Combine18PassthroughSubjectCACyxq_Gycfc", crate::swift_entry_addr!(obuntu_aot_comb_pts_init)),
        ("_$s7Combine19CurrentValueSubjectCyACyxq_GxcfC", crate::swift_entry_addr!(obuntu_aot_comb_cvs_alloc)),
        ("_$s7Combine19CurrentValueSubjectCyACyxq_Gxcfc", crate::swift_entry_addr!(obuntu_aot_comb_cvs_init)),
        ("_$s7Combine18PassthroughSubjectC4sendyyxF", crate::swift_entry_addr!(obuntu_aot_comb_send)),
        ("_$s7Combine19CurrentValueSubjectC4sendyyxF", crate::swift_entry_addr!(obuntu_aot_comb_send)),
        ("_$s7Combine18PassthroughSubjectC4send10completionyAA11SubscribersO10CompletionOy_q_G_tF", crate::swift_entry_addr!(obuntu_aot_comb_send_completion)),
        ("_$s7Combine19CurrentValueSubjectC4send10completionyAA11SubscribersO10CompletionOy_q_G_tF", crate::swift_entry_addr!(obuntu_aot_comb_send_completion)),
        ("_$s7Combine18PassthroughSubjectC4send12subscriptionyAA12Subscription_p_tF", crate::swift_entry_addr!(obuntu_aot_comb_send_subscription)),
        ("_$s7Combine19CurrentValueSubjectC4send12subscriptionyAA12Subscription_p_tF", crate::swift_entry_addr!(obuntu_aot_comb_send_subscription)),
        ("_$s7Combine19CurrentValueSubjectC5valuexvg", crate::swift_entry_addr!(obuntu_aot_comb_cvs_get)),
        ("_$s7Combine19CurrentValueSubjectC5valuexvs", crate::swift_entry_addr!(obuntu_aot_comb_cvs_set)),
        ("_$s7Combine19CurrentValueSubjectC5valuexvM", crate::swift_entry_addr!(obuntu_aot_comb_cvs_modify)),
        ("_$s7Combine19CurrentValueSubjectC7receive10subscriberyqd___t5InputQyd__Rsz7FailureQyd__Rs_AA10SubscriberRd__lF", crate::swift_entry_addr!(obuntu_aot_comb_class_receive)),
        ("_$s7Combine18PassthroughSubjectC7receive10subscriberyqd___t5InputQyd__Rsz7FailureQyd__Rs_AA10SubscriberRd__lF", crate::swift_entry_addr!(obuntu_aot_comb_class_receive)),
        ("_$s7Combine7SubjectPAAyt6OutputRtzrlE4sendyyF", crate::swift_entry_addr!(obuntu_aot_comb_send_void)),
        ("_$s7Combine6FutureCyACyxq_Gyys6ResultOyxq_GcccfC", crate::swift_entry_addr!(obuntu_aot_comb_future_alloc)),
        ("_$s7Combine6FutureCyACyxq_Gyys6ResultOyxq_Gcccfc", crate::swift_entry_addr!(obuntu_aot_comb_future_init)),
        ("_$s7Combine9PublisherPAAE5shareAA10PublishersO5ShareCy_xGyF", crate::swift_entry_addr!(obuntu_aot_comb_share)),
        ("_$s7Combine9PublisherPAAE9multicast7subjectAA10PublishersO9MulticastCy_xqd__Gqd___tAA7SubjectRd__7FailureQyd__ALRtz6OutputQyd__AORtzlF", crate::swift_entry_addr!(obuntu_aot_comb_multicast)),
        ("_$s7Combine10PublishersO9MulticastC7connectAA11Cancellable_pyF", crate::swift_entry_addr!(obuntu_aot_comb_connect)),
        ("_$s7Combine20ConnectablePublisherPAAE11autoconnectAA10PublishersO11AutoconnectCy_xGyF", crate::swift_entry_addr!(obuntu_aot_comb_autoconnect)),
        ("_$sSo7NSTimerC10FoundationE7publish5every9tolerance2on2in7optionsAbCE14TimerPublisherCSd_SdSgSo9NSRunLoopCSo0kL4ModeaAnCE16SchedulerOptionsVSgtFZ", crate::swift_entry_addr!(obuntu_aot_comb_timer_publish)),
        ("_$sSo7NSTimerC10FoundationE14TimerPublisherC7connect7Combine11Cancellable_pyF", crate::swift_entry_addr!(obuntu_aot_comb_connect)),
        ("_$s7Combine9PublisherPAAE010eraseToAnyB0AA0eB0Vy6OutputQz7FailureQzGyF", crate::swift_entry_addr!(obuntu_aot_comb_erase)),
        ("_$s7Combine12AnyPublisherVyACyxq_Gqd__c6OutputQyd__Rsz7FailureQyd__Rs_AA0C0Rd__lufC", crate::swift_entry_addr!(obuntu_aot_comb_any_publisher_init)),
        ("_$s7Combine18PassthroughSubjectCMn", descriptors()[PASSTHROUGH] as usize),
        ("_$s7Combine18PassthroughSubjectCMo", MEMBERS.as_ptr() as usize),
        ("_$s7Combine18PassthroughSubjectCMa", class_accessor::<PASSTHROUGH> as *const () as usize),
        ("_$s7Combine19CurrentValueSubjectCMn", descriptors()[CURRENT_VALUE] as usize),
        ("_$s7Combine19CurrentValueSubjectCMo", MEMBERS.as_ptr() as usize),
        ("_$s7Combine19CurrentValueSubjectCMa", class_accessor::<CURRENT_VALUE> as *const () as usize),
        ("_$s7Combine6FutureCMn", descriptors()[FUTURE] as usize),
        ("_$s7Combine6FutureCMo", MEMBERS.as_ptr() as usize),
        ("_$s7Combine6FutureCMa", class_accessor::<FUTURE> as *const () as usize),
        ("_$s7Combine10PublishersO5ShareCMn", descriptors()[SHARE] as usize),
        ("_$s7Combine10PublishersO5ShareCMo", MEMBERS.as_ptr() as usize),
        ("_$s7Combine10PublishersO5ShareCMa", class_accessor::<SHARE> as *const () as usize),
        ("_$s7Combine10PublishersO9MulticastCMn", descriptors()[MULTICAST] as usize),
        ("_$s7Combine10PublishersO9MulticastCMo", MEMBERS.as_ptr() as usize),
        ("_$s7Combine10PublishersO9MulticastCMa", class_accessor::<MULTICAST> as *const () as usize),
        ("_$s7Combine10PublishersO11AutoconnectCMn", descriptors()[AUTOCONNECT] as usize),
        ("_$s7Combine10PublishersO11AutoconnectCMo", MEMBERS.as_ptr() as usize),
        ("_$s7Combine10PublishersO11AutoconnectCMa", class_accessor::<AUTOCONNECT> as *const () as usize),
        ("_$s7Combine25ObservableObjectPublisherC4sendyyF", crate::swift_entry_addr!(obuntu_aot_comb_send_void)),
        // A property descriptor of zero: key paths use the accessors above, as compiled in them.
        ("_$s7Combine19CurrentValueSubjectC5valuexvpMV", &crate::keypath::PLAIN_PROPERTY as *const u32 as usize),
        ("_$s7Combine25ObservableObjectPublisherCMn", descriptors()[OBSERVABLE] as usize),
        ("_$s7Combine25ObservableObjectPublisherCMo", MEMBERS.as_ptr() as usize),
        ("_$s7Combine25ObservableObjectPublisherCMa", class_accessor::<OBSERVABLE> as *const () as usize),
        ("_$sSo7NSTimerC10FoundationE14TimerPublisherCMn", descriptors()[TIMER] as usize),
        ("_$sSo7NSTimerC10FoundationE14TimerPublisherCMo", MEMBERS.as_ptr() as usize),
        ("_$sSo7NSTimerC10FoundationE14TimerPublisherCMa", class_accessor::<TIMER> as *const () as usize),
        ("_$s7Combine18PassthroughSubjectCyxq_GAA9PublisherAAMc", publisher_conformance_of(PASSTHROUGH) as usize),
        ("_$s7Combine19CurrentValueSubjectCyxq_GAA9PublisherAAMc", publisher_conformance_of(CURRENT_VALUE) as usize),
        ("_$s7Combine18PassthroughSubjectCyxq_GAA0C0AAMc", subject_conformance_of(PASSTHROUGH) as usize),
        ("_$s7Combine19CurrentValueSubjectCyxq_GAA0C0AAMc", subject_conformance_of(CURRENT_VALUE) as usize),
        ("_$s7Combine6FutureCyxq_GAA9PublisherAAMc", publisher_conformance_of(FUTURE) as usize),
        ("_$s7Combine10PublishersO5ShareCy_xGAA9PublisherAAMc", publisher_conformance_of(SHARE) as usize),
        ("_$s7Combine10PublishersO9MulticastCy_xq_GAA9PublisherAAMc", publisher_conformance_of(MULTICAST) as usize),
        ("_$s7Combine10PublishersO11AutoconnectCy_xGAA9PublisherAAMc", publisher_conformance_of(AUTOCONNECT) as usize),
        ("_$s7Combine10PublishersO9MulticastCy_xq_GAA20ConnectablePublisherAAMc", connectable_conformance_of(MULTICAST) as usize),
        ("_$s7Combine25ObservableObjectPublisherCAA0D0AAMc", publisher_conformance_of(OBSERVABLE) as usize),
        ("_$sSo7NSTimerC10FoundationE14TimerPublisherC7Combine0D0ACMc", publisher_conformance_of(TIMER) as usize),
        ("_$sSo7NSTimerC10FoundationE14TimerPublisherC7Combine011ConnectableD0ACMc", connectable_conformance_of(TIMER) as usize),
        ("_$s7Combine25ObservableObjectPublisherCN", observable as usize),
        ("_$s7Combine25ObservableObjectPublisherCAA0D0AAWP", conforms(observable, proto_publisher()) as usize),
        ("_$s7Combine12PublisherBoxCMn", PUBLISHER_BOX.descriptor() as usize),
        ("_$s7Combine12PublisherBoxCMo", BOX_MEMBERS.as_ptr() as usize),
        ("_$s7Combine12PublisherBoxCMa", publisher_box_accessor as *const () as usize),
    ]);
}

