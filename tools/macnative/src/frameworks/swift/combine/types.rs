//! Swift-visible Combine types: generic metadata laid out field by field, `Publisher`
//! conformances whose `receive(subscriber:)` hands the value to the engine, the bridge types
//! (a subscriber the engine owns, a subscription Swift code can hold), `Subscribers.Completion`
//! and closures made from Rust.

use super::super::abi::{self, rd32, rd64, wr64};
use super::super::{conformance, desc, generic, gtype, heap, metadata, stdlib};
use super::core::*;
use super::ops;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

// ---------------------------------------------------------------- field types

/// A stored property of type `md` (completed first).
pub fn layout_md(md: u64) -> u64 {
    generic::swift_checkMetadataState(0, md);
    md
}
/// A strong reference to a native object (`Builtin.NativeObject`).
pub fn l_native() -> u64 {
    metadata::opaque_metadata(metadata::builtins().native)
}
/// A closure (thick function).
pub fn l_closure() -> u64 {
    metadata::opaque_metadata(metadata::builtins().thick_func)
}
pub fn l_int() -> u64 {
    stdlib::md_int()
}
pub fn l_bool() -> u64 {
    stdlib::md_bool()
}
/// A reference to an object of unknown (Swift or Objective-C) kind.
pub fn l_unknown() -> u64 {
    metadata::opaque_metadata(metadata::builtins().unknown)
}

// ---------------------------------------------------------------- type specs

/// What the engine needs to know about one of our generic Combine value types.
pub struct Spec {
    /// mangled stem, e.g. `_$s7Combine10PublishersO3MapV`
    pub stem: &'static str,
    /// name in the `Combine` module, e.g. `Publishers.Map`
    pub name: &'static str,
    pub params: u16,
    /// field types for the generic arguments
    pub fields: fn(&[u64]) -> Vec<u64>,
    /// `Output` and `Failure` (`None`: the type is no publisher)
    pub output: Option<fn(&[u64]) -> u64>,
    pub failure: Option<fn(&[u64]) -> u64>,
    /// the engine publisher for a value of this type
    pub make: Option<fn(&Inst) -> Arc<dyn Pub>>,
    /// how many generic arguments Swift passes to the accessor (type parameters and their
    /// conformances; over three come as a pointer to them)
    pub abi_args: u16,
    pub ma: Ma,
}

pub type Ma = extern "C" fn(u64, u64, u64, u64) -> metadata::MetadataResponse;

/// Metadata accessor of a spec'd type.
#[macro_export]
macro_rules! combine_ma {
    ($fname:ident, $spec:path) => {
        pub extern "C" fn $fname(req: u64, a: u64, b: u64, c: u64) -> $crate::frameworks::swift::metadata::MetadataResponse {
            $crate::frameworks::swift::combine::types::access(req, &$spec, [a, b, c])
        }
    };
}

pub fn access(req: u64, spec: &'static Spec, regs: [u64; 3]) -> metadata::MetadataResponse {
    gtype::access(req, descriptor(spec), regs)
}

/// Protocol requirements on a Combine type's parameters, in the order their tables are passed.
fn requirements(spec: &Spec) -> Vec<(u16, u64)> {
    let publisher = proto_publisher();
    let error = stdlib::proto_error();
    let reqs = match spec.name {
        "Just" | "Published" | "Published.Publisher" | "NSObject.KeyValueObservingPublisher" => vec![],
        "AnyPublisher" | "Empty" | "Fail" | "Result.Publisher" | "AnySubscriber" | "_EngineSubscriber" => vec![(1, error)],
        "Publishers.Sequence" => vec![(0, stdlib::proto_sequence()), (1, error)],
        "Publishers.SetFailureType" => vec![(0, publisher), (1, error)],
        "Publishers.ReceiveOn" | "Publishers.Debounce" | "Publishers.Throttle" | "Publishers.Delay" | "Publishers.Timeout" => {
            vec![(0, publisher), (1, proto("Scheduler"))]
        }
        "Publishers.Map" | "Publishers.TryMap" | "Publishers.CompactMap" | "Publishers.TryCompactMap" | "Publishers.MapKeyPath"
        | "Publishers.Scan" | "Publishers.TryScan" => vec![(0, publisher)],
        // everything else is generic over publishers only
        _ => (0..spec.params).map(|i| (i, publisher)).collect(),
    };
    debug_assert_eq!(spec.params as usize + reqs.len(), spec.abi_args as usize, "{}", spec.name);
    reqs
}

/// A value of one of our types: its metadata, address and fields.
pub struct Inst {
    pub md: u64,
    pub p: u64,
    pub args: Vec<u64>,
}

impl Inst {
    pub fn arg(&self, i: usize) -> u64 {
        self.args[i]
    }
    pub fn field(&self, i: u64) -> u64 {
        self.p + gtype::field_offset(self.md, i)
    }
    pub fn val(&self, i: u64, md: u64) -> Val {
        Val::copy(md, self.field(i))
    }
    pub fn publisher(&self, i: u64, md: u64) -> AnyPub {
        AnyPub::copy(md, self.field(i), 0)
    }
    pub fn closure(&self, i: u64) -> Closure {
        Closure::at(self.field(i)).unwrap_or_else(Closure::none)
    }
    pub fn int(&self, i: u64) -> i64 {
        rd64(self.field(i)) as i64
    }
    pub fn byte(&self, i: u64) -> u8 {
        abi::rd8(self.field(i))
    }
}

fn specs() -> &'static Mutex<HashMap<u64, &'static Spec>> {
    static M: OnceLock<Mutex<HashMap<u64, &'static Spec>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}
fn stems() -> &'static Mutex<HashMap<&'static str, u64>> {
    static M: OnceLock<Mutex<HashMap<&'static str, u64>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

extern "C" fn comp_struct(md: u64, _: u64, _: u64) -> generic::MetadataDependency {
    let d = generic::descriptor_of(md);
    if let Some(spec) = lock(specs()).get(&d).copied() {
        let args: Vec<u64> = (0..spec.params as u64).map(|i| rd64(md + 16 + 8 * i)).collect();
        let fields = (spec.fields)(&args);
        metadata::init_generic_struct(md, 2 + desc::num_key_arguments(d) as u64, &fields);
    }
    generic::MetadataDependency { metadata: 0, required_state: 0 }
}

/// Descriptor of a spec'd struct (made once).
pub fn descriptor(spec: &'static Spec) -> u64 {
    if let Some(&d) = lock(stems()).get(spec.stem) {
        return d;
    }
    let n_fields = (spec.fields)(&vec![metadata::empty_tuple(); spec.params as usize]).len() as u32;
    let (parent, inner) = match spec.name.rsplit_once('.') {
        Some((outer, inner)) => (namespace(outer), inner),
        None => (stdlib::module_desc("Combine"), spec.name),
    };
    let reqs = requirements(spec);
    let mut st = lock(stems());
    if let Some(&d0) = st.get(spec.stem) {
        return d0;
    }
    let d = gtype::struct_desc(parent, inner, spec.params, &reqs, n_fields, comp_struct as usize as u64);
    st.insert(spec.stem, d);
    lock(specs()).insert(d, spec);
    d
}

/// The type a nested Combine type is declared in: the `Publishers` / `Subscribers` namespaces,
/// `Published` (for `Published.Publisher`), the async publishers (for their iterators), or the
/// Foundation classes the overlays extend.
pub fn namespace(outer: &str) -> u64 {
    static M: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    let m = M.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(&d) = lock(m).get(outer) {
        return d;
    }
    let d = match outer {
        "Published" => descriptor(&super::classes::PUBLISHED),
        "AsyncPublisher" => descriptor(&super::subscribers::ASYNC_PUBLISHER),
        "AsyncThrowingPublisher" => descriptor(&super::subscribers::ASYNC_THROWING_PUBLISHER),
        "NSObject" | "NSNotificationCenter" => stdlib::module_desc("Foundation"),
        _ => stdlib::make_value_type("Combine", outer, true, metadata::builtins().empty_tuple).0,
    };
    *lock(m).entry(outer.to_string()).or_insert(d)
}

pub fn metadata_for(spec: &'static Spec, args: &[u64]) -> u64 {
    gtype::instantiate(descriptor(spec), args)
}

pub fn spec_of(md: u64) -> Option<&'static Spec> {
    let d = generic::descriptor_of(md);
    lock(specs()).get(&d).copied()
}

pub fn inst(md: u64, p: u64) -> Option<(Inst, &'static Spec)> {
    let spec = spec_of(md)?;
    let args = (0..spec.params as u64).map(|i| rd64(generic::generic_args_ptr(md) + 8 * i)).collect();
    Some((Inst { md, p, args }, spec))
}

/// The engine publisher for a value of one of our types (structs or classes).
pub fn native_publisher(md: u64, p: u64) -> Option<Arc<dyn Pub>> {
    if let Some((i, spec)) = inst(md, p) {
        return spec.make.map(|m| m(&i));
    }
    if let Some(n) = super::sources::plain_publisher(md, p) {
        return Some(n);
    }
    if metadata::is_class_kind(md) {
        return super::classes::native_class_publisher(rd64(p));
    }
    None
}

// ---------------------------------------------------------------- Publisher conformances

fn fill_publisher_wt(wt: u64, output: u64, failure: u64) {
    let p = proto_publisher();
    wr64(slot(wt, p, PUB_OUTPUT), output);
    wr64(slot(wt, p, PUB_FAILURE), failure);
    wr64(slot(wt, p, PUB_FAILURE_ERROR), conformance::swift_conformsToProtocol2(failure, stdlib::proto_error()));
    wr64(slot(wt, p, PUB_RECEIVE), crate::entry_addr!(obuntu_comb_receive));
}

extern "C" fn inst_publisher_wt(wt: u64, ty: u64, _: u64) {
    if let Some((i, spec)) = inst(ty, 0) {
        let out = spec.output.map(|f| f(&i.args)).unwrap_or(0);
        let fail = spec.failure.map(|f| f(&i.args)).unwrap_or(0);
        fill_publisher_wt(wt, out, fail);
    }
}

/// `Publisher` conformance descriptor of a spec'd type.
pub fn publisher_conformance(spec: &'static Spec) -> u64 {
    static M: OnceLock<Mutex<HashMap<&'static str, u64>>> = OnceLock::new();
    let m = M.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(&c) = lock(m).get(spec.stem) {
        return c;
    }
    let c = stdlib::make_generic_conformance_desc(proto_publisher(), descriptor(spec), inst_publisher_wt);
    *lock(m).entry(spec.stem).or_insert(c)
}

/// `Publisher` witness table of a non-generic or class type with these associated types.
pub fn publisher_wt_for(type_desc: u64, output: u64, failure: u64) -> u64 {
    let wt = stdlib::make_witness_table_unregistered(proto_publisher(), type_desc, &[]);
    fill_publisher_wt(wt, output, failure);
    wt
}

// `Publisher.receive(subscriber:)` witness for every type of ours.
// self = &publisher, arg0 = &subscriber, arg1 = S, arg2 = S: Subscriber, arg3 = Self, arg4 = Self: Publisher
extern "C" fn body_receive(f: &mut abi::Frame) {
    let (sub, s_md, s_wt, self_md) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    receive_subscriber(self_md, f.self_, s_md, sub, s_wt);
}
crate::swift_entry!(obuntu_comb_receive, body_receive);

/// Subscribes the Swift subscriber at `sub` to the publisher at `p`.
pub fn receive_subscriber(pub_md: u64, p: u64, s_md: u64, sub: u64, s_wt: u64) {
    let target = subscriber_from_swift(s_md, sub, s_wt);
    match native_publisher(pub_md, p) {
        Some(publisher) => publisher.subscribe(target),
        None => AnyPub::copy(pub_md, p, 0).subscribe(target),
    }
}

/// The engine subscriber for a Swift subscriber value: our own bridge unwraps to what it wraps.
pub fn subscriber_from_swift(s_md: u64, sub: u64, s_wt: u64) -> Arc<dyn Subscriber> {
    if generic::descriptor_of(s_md) == desc_bridge_subscriber() {
        if let Some(s) = bridge_box_get(rd64(sub)) {
            return s;
        }
    }
    if let Some(s) = super::subscribers::any_subscriber_target(s_md, sub) {
        return s;
    }
    SwiftSub::new(s_md, sub, s_wt)
}

// ---------------------------------------------------------------- Subscribers.Completion

fn desc_completion() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        let d = stdlib::make_generic_value_desc("Combine", "Completion", true, 1, metadata::builtins().i64, stdlib::complete_optional as *const () as u64);
        super::super::arena::set_rel(d + 4, namespace("Subscribers"));
        d
    })
}
pub fn md_completion(failure: u64) -> u64 {
    let a = [failure];
    generic::swift_getGenericMetadata(metadata::STATE_COMPLETE, a.as_ptr() as u64, desc_completion()).value
}
extern "C" fn ma_completion(req: u64, failure: u64) -> metadata::MetadataResponse {
    let a = [failure];
    generic::swift_getGenericMetadata(req, a.as_ptr() as u64, desc_completion())
}

// ---------------------------------------------------------------- closures made in Rust

type RustFn = Box<dyn Fn(&mut abi::Frame) + Send + Sync>;

fn md_rust_closure() -> u64 {
    static M: OnceLock<u64> = OnceLock::new();
    *M.get_or_init(|| stdlib::make_class_type("Combine", "_RustClosure", 24, crate::entry_addr!(obuntu_comb_rust_closure_destroy)).1)
}
extern "C" fn body_rust_closure_destroy(f: &mut abi::Frame) {
    let obj = f.self_;
    let b = rd64(obj + 16);
    if b != 0 {
        unsafe { drop(Box::from_raw(b as *mut RustFn)) };
    }
    heap::swift_deallocObject(obj, 24, 7);
}
crate::swift_entry!(obuntu_comb_rust_closure_destroy, body_rust_closure_destroy);

extern "C" fn body_rust_closure(f: &mut abi::Frame) {
    let ctx = f.self_;
    let b = rd64(ctx + 16) as *const RustFn;
    if !b.is_null() {
        unsafe { (*b)(f) };
    }
}
crate::swift_entry!(obuntu_comb_rust_closure, body_rust_closure);

/// A Swift closure value `(fn, context +1)` that runs `body` with the call's frame (the context
/// register holds the closure's own context).
pub fn swift_closure(body: impl Fn(&mut abi::Frame) + Send + Sync + 'static) -> (u64, u64) {
    let obj = heap::swift_allocObject(md_rust_closure(), 24, 7);
    let b: RustFn = Box::new(body);
    wr64(obj + 16, Box::into_raw(Box::new(b)) as u64);
    (crate::entry_addr!(obuntu_comb_rust_closure), obj)
}

// ---------------------------------------------------------------- bridge subscriber

/// `Combine._EngineSubscriber<Input, Failure>`: one reference to a box holding an engine
/// subscriber; what we pass to Swift publishers' `receive(subscriber:)`.
fn md_bridge_box() -> u64 {
    static M: OnceLock<u64> = OnceLock::new();
    *M.get_or_init(|| stdlib::make_class_type("Combine", "_EngineSubscriberBox", 24, crate::entry_addr!(obuntu_comb_bridge_box_destroy)).1)
}
extern "C" fn body_bridge_box_destroy(f: &mut abi::Frame) {
    let obj = f.self_;
    let b = rd64(obj + 16);
    if b != 0 {
        unsafe { drop(Box::from_raw(b as *mut Arc<dyn Subscriber>)) };
    }
    heap::swift_deallocObject(obj, 24, 7);
}
crate::swift_entry!(obuntu_comb_bridge_box_destroy, body_bridge_box_destroy);

pub fn bridge_box_new(s: Arc<dyn Subscriber>) -> u64 {
    let obj = heap::swift_allocObject(md_bridge_box(), 24, 7);
    wr64(obj + 16, Box::into_raw(Box::new(s)) as u64);
    obj
}
fn bridge_box_get(obj: u64) -> Option<Arc<dyn Subscriber>> {
    if obj < 0x1000 || rd64(obj) != md_bridge_box() {
        return None;
    }
    let b = rd64(obj + 16) as *const Arc<dyn Subscriber>;
    (!b.is_null()).then(|| unsafe { (*b).clone() })
}

static BRIDGE_SPEC: Spec = Spec {
    stem: "_$s7Combine17_EngineSubscriberV",
    name: "_EngineSubscriber",
    params: 2,
    fields: |_| vec![l_native()],
    output: None,
    failure: None,
    make: None,
    abi_args: 3,
    ma: ma_bridge,
};
crate::combine_ma!(ma_bridge, BRIDGE_SPEC);
fn desc_bridge_subscriber() -> u64 {
    descriptor(&BRIDGE_SPEC)
}
pub fn md_bridge_subscriber(input: u64, failure: u64) -> u64 {
    metadata_for(&BRIDGE_SPEC, &[input, failure])
}

extern "C" fn inst_bridge_wt(wt: u64, ty: u64, _: u64) {
    let p = proto_subscriber();
    let args = generic::generic_args_ptr(ty);
    let (input, failure) = (rd64(args), rd64(args + 8));
    wr64(slot(wt, p, SUB_INPUT), input);
    wr64(slot(wt, p, SUB_FAILURE), failure);
    wr64(slot(wt, p, SUB_FAILURE_ERROR), conformance::swift_conformsToProtocol2(failure, stdlib::proto_error()));
    wr64(slot(wt, p, SUB_BASE_ID), identifiable_wt(desc_bridge_subscriber(), true));
    wr64(slot(wt, p, SUB_RECEIVE_SUBSCRIPTION), crate::entry_addr!(obuntu_comb_bridge_recv_subscription));
    wr64(slot(wt, p, SUB_RECEIVE), crate::entry_addr!(obuntu_comb_bridge_recv));
    wr64(slot(wt, p, SUB_RECEIVE_COMPLETION), crate::entry_addr!(obuntu_comb_bridge_recv_completion));
}
fn bridge_conformance() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| stdlib::make_generic_conformance_desc(proto_subscriber(), desc_bridge_subscriber(), inst_bridge_wt))
}
pub fn bridge_subscriber_wt(md: u64) -> u64 {
    conformance::swift_getWitnessTable(bridge_conformance(), md, 0)
}

fn bridge_target(self_: u64) -> Option<Arc<dyn Subscriber>> {
    bridge_box_get(rd64(self_))
}
// receive(subscription:): self = &bridge, arg0 = &(any Subscription)
extern "C" fn body_bridge_recv_subscription(f: &mut abi::Frame) {
    if let Some(t) = bridge_target(f.self_) {
        t.receive_subscription(Arc::new(SwiftSubscription::copy(f.arg(0))));
    }
}
crate::swift_entry!(obuntu_comb_bridge_recv_subscription, body_bridge_recv_subscription);
// receive(_:) -> Demand: arg0 = &input, arg1 = Self
extern "C" fn body_bridge_recv(f: &mut abi::Frame) {
    let input = rd64(generic::generic_args_ptr(f.arg(1)));
    let d = match bridge_target(f.self_) {
        Some(t) => t.receive(Val::copy(input, f.arg(0))),
        None => 0,
    };
    f.ret1(d);
}
crate::swift_entry!(obuntu_comb_bridge_recv, body_bridge_recv);
// receive(completion:): arg0 = &completion, arg1 = Self
extern "C" fn body_bridge_recv_completion(f: &mut abi::Frame) {
    let failure = rd64(generic::generic_args_ptr(f.arg(1)) + 8);
    if let Some(t) = bridge_target(f.self_) {
        t.receive_completion(completion_from_swift(f.arg(0), failure));
    }
}
crate::swift_entry!(obuntu_comb_bridge_recv_completion, body_bridge_recv_completion);

// ---------------------------------------------------------------- CustomCombineIdentifierConvertible

/// `combineIdentifier`: unique per object (the reference, or the box a value holds).
extern "C" fn body_identifier_ref(f: &mut abi::Frame) {
    let id = rd64(f.self_);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_comb_identifier, body_identifier_ref);

fn identifiable_wt(type_desc: u64, _by_ref: bool) -> u64 {
    let wt = stdlib::make_witness_table_unregistered(proto_identifiable(), type_desc, &[]);
    wr64(slot(wt, proto_identifiable(), ID_GET), crate::entry_addr!(obuntu_comb_identifier));
    wt
}

// ---------------------------------------------------------------- subscriptions Swift can hold

/// `Combine._EngineSubscription`: a class holding an engine subscription, conforming to
/// `Subscription`, `Cancellable` and `CustomCombineIdentifierConvertible`.
fn subscription_class() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| {
        let (d, md) = stdlib::make_class_type("Combine", "_EngineSubscription", 24, crate::entry_addr!(obuntu_comb_subscription_destroy));
        let canc = stdlib::make_witness_table_unregistered(proto_cancellable(), d, &[]);
        wr64(slot(canc, proto_cancellable(), CANCELLABLE_CANCEL), crate::entry_addr!(obuntu_comb_subscription_cancel));
        let id = identifiable_wt(d, true);
        let s = stdlib::make_witness_table_unregistered(proto_subscription(), d, &[]);
        let p = proto_subscription();
        wr64(slot(s, p, SUBSCRIPTION_BASE_CANCELLABLE), canc);
        wr64(slot(s, p, SUBSCRIPTION_BASE_ID), id);
        wr64(slot(s, p, SUBSCRIPTION_REQUEST), crate::entry_addr!(obuntu_comb_subscription_request));
        conformance::register_direct_conformance(md, proto_cancellable(), canc);
        conformance::register_direct_conformance(md, proto_identifiable(), id);
        conformance::register_direct_conformance(md, p, s);
        (d, md)
    })
}
fn subscription_wt() -> u64 {
    conformance::swift_conformsToProtocol2(subscription_class().1, proto_subscription())
}
extern "C" fn body_subscription_destroy(f: &mut abi::Frame) {
    let obj = f.self_;
    let b = rd64(obj + 16);
    if b != 0 {
        unsafe { drop(Box::from_raw(b as *mut Arc<dyn Subscription>)) };
    }
    heap::swift_deallocObject(obj, 24, 7);
}
crate::swift_entry!(obuntu_comb_subscription_destroy, body_subscription_destroy);

fn subscription_of(self_: u64) -> Option<Arc<dyn Subscription>> {
    let obj = rd64(self_);
    if obj < 0x1000 || rd64(obj) != subscription_class().1 {
        return None;
    }
    let b = rd64(obj + 16) as *const Arc<dyn Subscription>;
    (!b.is_null()).then(|| unsafe { (*b).clone() })
}
// request(_ demand): self = &subscription, arg0 = demand
extern "C" fn body_subscription_request(f: &mut abi::Frame) {
    if let Some(s) = subscription_of(f.self_) {
        s.request(f.arg(0));
    }
}
crate::swift_entry!(obuntu_comb_subscription_request, body_subscription_request);
extern "C" fn body_subscription_cancel(f: &mut abi::Frame) {
    if let Some(s) = subscription_of(f.self_) {
        s.cancel();
    }
}
crate::swift_entry!(obuntu_comb_subscription_cancel, body_subscription_cancel);

/// An `any Subscription` existential container (+1 on the object) for an engine subscription.
pub fn subscription_existential(s: Arc<dyn Subscription>) -> [u64; 5] {
    let (_, md) = subscription_class();
    let obj = heap::swift_allocObject(md, 24, 7);
    wr64(obj + 16, Box::into_raw(Box::new(s)) as u64);
    [obj, 0, 0, md, subscription_wt()]
}
pub fn subscription_existential_release(ex: &[u64; 5]) {
    heap::swift_release(ex[0]);
}

/// Address of the value inside an existential container (inline or boxed).
pub fn project_existential(container: u64) -> (u64, u64) {
    let md = rd64(container + 24);
    let vwt = metadata::vwt_of(md);
    let inline = metadata::vwt_size(vwt) <= 24
        && metadata::vwt_align_mask(vwt) <= 7
        && metadata::vwt_flags(vwt) & metadata::F_NON_BITWISE_TAKABLE == 0;
    if inline {
        (container, md)
    } else {
        let am = metadata::vwt_align_mask(vwt) as u64;
        (rd64(container) + ((16 + am) & !am), md)
    }
}

/// A Swift `any Subscription` the engine can request from and cancel.
pub struct SwiftSubscription {
    container: Val,
}
impl SwiftSubscription {
    pub fn copy(p: u64) -> SwiftSubscription {
        let md = metadata::existential_metadata(false, 0, &[proto_subscription()]);
        SwiftSubscription { container: Val::copy(md, p) }
    }
}
impl Subscription for SwiftSubscription {
    fn request(&self, d: Demand) {
        let (v, md) = project_existential(self.container.p);
        if md == subscription_class().1 {
            if let Some(s) = subscription_of(v) {
                return s.request(d);
            }
        }
        let wt = rd64(self.container.p + 32);
        let f = witness(wt, proto_subscription(), SUBSCRIPTION_REQUEST);
        if f != 0 {
            abi::call_self(f, v, &[d, md, wt]);
        }
    }
    fn cancel(&self) {
        let (v, md) = project_existential(self.container.p);
        if md == subscription_class().1 {
            if let Some(s) = subscription_of(v) {
                return s.cancel();
            }
        }
        let wt = conformance::swift_conformsToProtocol2(md, proto_cancellable());
        let f = witness(wt, proto_cancellable(), CANCELLABLE_CANCEL);
        if f != 0 {
            abi::call_self(f, v, &[md, wt]);
        }
    }
}

// ---------------------------------------------------------------- resolution

pub fn resolve(name: &str) -> Option<u64> {
    Some(match name {
        "_$s7Combine11SubscribersO10CompletionOMa" => ma_completion as *const () as u64,
        "_$s7Combine11SubscribersO10CompletionOMn" => desc_completion(),
        "_$s7Combine10PublishersOMn" => namespace("Publishers"),
        "_$s7Combine11SubscribersOMn" => namespace("Subscribers"),
        _ => return ops::resolve_type(name),
    })
}
