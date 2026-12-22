//! Swift-visible Combine types: generic metadata laid out field by field, `Publisher`
//! conformances whose `receive(subscriber:)` hands the value to the engine, the bridge types
//! (a subscriber the engine owns, a subscription Swift code can hold), `Subscribers.Completion`
//! and closures made from Rust.

use super::core::*;
use super::protocols::*;
use crate::metadata::MetadataResponse;
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use crate::{conformance, gtype, metadata};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock};

// ---------------------------------------------------------------- field types

/// A strong reference to an object, Swift's or Objective-C's.
pub fn l_object() -> u64 {
    metadata::swift_getExistentialTypeMetadata(0, std::ptr::null(), 0, std::ptr::null()) as u64
}
/// A closure.
pub fn l_closure() -> u64 {
    known_type("__thick_fn")
}
pub fn l_int() -> u64 {
    known_type("Si")
}
pub fn l_bool() -> u64 {
    known_type("Sb")
}
pub fn never() -> u64 {
    known_type("s5NeverO")
}

// ---------------------------------------------------------------- type specs

/// What the engine needs to know about one of our generic Combine value types.
pub struct Spec {
    /// Mangled stem, e.g. `_$s7Combine10PublishersO3MapV`.
    pub stem: &'static str,
    /// Name in its module, e.g. `Publishers.Map`.
    pub name: &'static str,
    pub params: u16,
    /// Field types for the generic arguments.
    pub fields: fn(&[u64]) -> Vec<u64>,
    /// `Output` and `Failure` (`None`: the type is no publisher).
    pub output: Option<fn(&[u64]) -> u64>,
    pub failure: Option<fn(&[u64]) -> u64>,
    /// The engine publisher for a value of this type.
    pub make: Option<fn(&Inst) -> Arc<dyn Pub>>,
    pub ma: Accessor,
}

pub type Accessor = extern "C" fn(usize, usize, usize, usize) -> MetadataResponse;

/// Metadata accessor of a spec'd type.
macro_rules! combine_accessor {
    ($name:ident, $spec:path) => {
        extern "C" fn $name(_request: usize, a: usize, b: usize, c: usize) -> $crate::metadata::MetadataResponse {
            $crate::gtype::access($crate::combine::types::descriptor(&$spec), [a, b, c])
        }
    };
}
pub(crate) use combine_accessor;

/// Protocol requirements on a type's parameters, in the order their tables are passed.
fn requirements(spec: &Spec) -> Vec<(u16, u64)> {
    let publisher = proto_publisher();
    let error = known_protocol("s5ErrorP");
    match spec.name {
        "Just" | "Published" | "Published.Publisher" | "NSObject.KeyValueObservingPublisher" => vec![],
        "AnyPublisher" | "Empty" | "Fail" | "Result.Publisher" | "AnySubscriber" | "_EngineSubscriber" => vec![(1, error)],
        "Publishers.Sequence" => vec![(0, known_protocol("ST")), (1, error)],
        "Publishers.SetFailureType" => vec![(0, publisher), (1, error)],
        "Publishers.ReceiveOn" | "Publishers.SubscribeOn" | "Publishers.Debounce" | "Publishers.Throttle" | "Publishers.Delay"
        | "Publishers.Timeout" => vec![(0, publisher), (1, proto_scheduler())],
        "Publishers.Map" | "Publishers.TryMap" | "Publishers.CompactMap" | "Publishers.TryCompactMap" | "Publishers.MapKeyPath"
        | "Publishers.Scan" | "Publishers.TryScan" => vec![(0, publisher)],
        // Everything else is generic over publishers only.
        _ => (0..spec.params).map(|i| (i, publisher)).collect(),
    }
}

/// A value of one of our types: its metadata, address and generic arguments.
pub struct Inst {
    pub md: u64,
    pub p: u64,
    pub args: Vec<u64>,
}

impl Inst {
    pub fn arg(&self, i: usize) -> u64 {
        self.args[i]
    }
    pub fn field(&self, i: usize) -> u64 {
        self.p + gtype::field_offset(self.md, i)
    }
    pub fn val(&self, i: usize, md: u64) -> Val {
        Val::copy(md, self.field(i))
    }
    pub fn publisher(&self, i: usize, md: u64) -> AnyPub {
        AnyPub::copy(md, self.field(i))
    }
    pub fn closure(&self, i: usize) -> Closure {
        Closure::at(self.field(i)).unwrap_or_else(Closure::none)
    }
    pub fn int(&self, i: usize) -> i64 {
        rd64(self.field(i)) as i64
    }
    pub fn byte(&self, i: usize) -> u8 {
        rd8(self.field(i))
    }
}

#[derive(Default)]
struct Descriptors {
    by_stem: HashMap<&'static str, u64>,
    specs: HashMap<u64, &'static Spec>,
}
fn descriptors() -> &'static Mutex<Descriptors> {
    static D: OnceLock<Mutex<Descriptors>> = OnceLock::new();
    D.get_or_init(|| Mutex::new(Descriptors::default()))
}

fn build_metadata(desc: *const c_void, key: &[usize]) -> *const c_void {
    let spec = lock(descriptors()).specs[&(desc as u64)];
    let args: Vec<u64> = key[..spec.params as usize].iter().map(|&a| a as u64).collect();
    let fields: Vec<usize> = (spec.fields)(&args).into_iter().map(|f| f as usize).collect();
    crate::tuple_meta::host_struct_metadata(desc, key, &fields)
}

/// The name type manglings spell a type's stem with, without word substitutions.
fn spelled_name(stem: &str) -> Option<String> {
    let text = stem.strip_prefix("_$s")?.as_bytes();
    crate::type_names::nominal_key(&crate::type_names::parse_type_name(text, text.as_ptr() as usize)?)
}

/// Descriptor of a spec'd struct (made once).
pub fn descriptor(spec: &'static Spec) -> u64 {
    if let Some(&d) = lock(descriptors()).by_stem.get(spec.stem) {
        return d;
    }
    let (parent, inner) = match spec.name.rsplit_once('.') {
        Some((outer, inner)) => (namespace(outer), inner),
        None => (module(), spec.name),
    };
    let reqs = requirements(spec);
    let d = gtype::struct_descriptor(parent, inner, spec.params, &reqs, 0, build_metadata);
    let mut all = lock(descriptors());
    let d = *all.by_stem.entry(spec.stem).or_insert(d);
    all.specs.insert(d, spec);
    drop(all);
    if let Some(name) = spelled_name(spec.stem) {
        metadata::register_host_generic_name(&name, d as *const c_void);
    }
    d
}

/// The `Combine` module context.
pub fn module() -> u64 {
    static M: OnceLock<u64> = OnceLock::new();
    *M.get_or_init(|| gtype::module_descriptor("Combine"))
}

/// The type a nested Combine type is declared in: the `Publishers` / `Subscribers` namespaces,
/// `Published` (for `Published.Publisher`), `Result`, or the Foundation classes overlays extend.
pub fn namespace(outer: &str) -> u64 {
    static M: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    match outer {
        "Published" => return descriptor(&super::published::PUBLISHED),
        "Result" => return crate::stdlib::result_descriptor() as u64,
        _ => {}
    }
    let is_enum = matches!(outer, "Publishers" | "Subscribers");
    let parent = if is_enum { module() } else { gtype::module_descriptor("Foundation") };
    let mut m = lock(M.get_or_init(|| Mutex::new(HashMap::new())));
    *m.entry(outer.to_string()).or_insert_with(|| gtype::plain_descriptor(parent, outer, is_enum))
}

pub fn metadata_for(spec: &'static Spec, args: &[u64]) -> u64 {
    match gtype::instantiate(descriptor(spec), args) {
        0 => fatal(&format!("cannot make {}", spec.name)),
        md => md,
    }
}

pub fn spec_of(md: u64) -> Option<&'static Spec> {
    let d = descriptor_of(md);
    lock(descriptors()).specs.get(&d).copied()
}

pub fn inst(md: u64, p: u64) -> Option<(Inst, &'static Spec)> {
    let spec = spec_of(md)?;
    let args = (0..spec.params as usize).map(|i| generic_arg(md, i)).collect();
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
    if is_class(md) {
        return super::classes::native_class_publisher(rd64(p));
    }
    None
}

/// Writes a new value of `spec<args>` at `out`; `fill(field)` gives each field's address.
pub fn build(spec: &'static Spec, args: &[u64], out: u64, fill: impl FnOnce(&dyn Fn(usize) -> u64)) -> u64 {
    let md = metadata_for(spec, args);
    fill(&|i| out + gtype::field_offset(md, i));
    md
}
/// Stores a borrowed closure (retaining its context).
pub fn put_closure(at: u64, f: u64, ctx: u64) {
    wr64(at, f);
    wr64(at + 8, retain(ctx));
}

// ---------------------------------------------------------------- Publisher conformances

/// Witnesses of a `Publisher` with these associated types.
pub fn publisher_witnesses(output: u64, failure: u64) -> Vec<(usize, u64)> {
    vec![
        (slot(PUB_OUTPUT), output),
        (slot(PUB_FAILURE), failure),
        (slot(PUB_FAILURE_ERROR), conforms(failure, known_protocol("s5ErrorP"))),
        (slot(PUB_RECEIVE), crate::swift_entry_addr!(obuntu_aot_comb_receive) as u64),
    ]
}

/// `Publisher` conformance descriptor of a spec'd type.
pub fn publisher_conformance(spec: &'static Spec) -> u64 {
    conformance::define(descriptor(spec), proto_publisher(), None, |ty| {
        let (i, spec) = inst(ty, 0).expect("a Combine type");
        publisher_witnesses((spec.output.unwrap())(&i.args), (spec.failure.unwrap())(&i.args))
    })
}

// `Publisher.receive(subscriber:)` witness for every type of ours.
// self = &publisher, arg0 = &subscriber, arg1 = S, arg2 = S: Subscriber, arg3 = Self
extern "C" fn body_receive(f: &mut SwiftFrame) {
    receive_subscriber(f.arg(3), f.self_, f.arg(1), f.arg(0), f.arg(2));
}
crate::swift_entry!(obuntu_aot_comb_receive, body_receive);

/// Subscribes the Swift subscriber at `sub` to the publisher at `p`.
pub fn receive_subscriber(pub_md: u64, p: u64, s_md: u64, sub: u64, s_wt: u64) {
    let target = subscriber_from_swift(s_md, sub, s_wt);
    match native_publisher(pub_md, p) {
        Some(publisher) => publisher.subscribe(target),
        None => AnyPub::copy(pub_md, p).subscribe(target),
    }
}

/// The engine subscriber for a Swift subscriber value: our own bridge unwraps to what it wraps.
pub fn subscriber_from_swift(s_md: u64, sub: u64, s_wt: u64) -> Arc<dyn Subscriber> {
    if descriptor_of(s_md) == descriptor(&BRIDGE) {
        if let Some(s) = bridge_class().get(rd64(sub)) {
            return s.clone();
        }
    }
    if let Some(s) = super::subscribers::any_subscriber_target(s_md, sub) {
        return s;
    }
    SwiftSub::new(s_md, sub, s_wt)
}

// ---------------------------------------------------------------- Subscribers.Completion

fn completion_descriptor() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        // Laid out like `Failure?`: the failure is the payload, `finished` the empty case.
        fn instantiate(desc: *const c_void, key: &[usize]) -> *const c_void {
            metadata::single_payload_enum_metadata(desc, key)
        }
        let error = known_protocol("s5ErrorP");
        let d = gtype::enum_descriptor(namespace("Subscribers"), "Completion", 1, &[(0, error)], [1, 1], instantiate);
        metadata::register_host_generic_name("7Combine11SubscribersO10CompletionO", d as *const c_void);
        d
    })
}
pub fn completion_type(failure: u64) -> u64 {
    gtype::instantiate(completion_descriptor(), &[failure])
}
extern "C" fn completion_accessor(_request: usize, a: usize, b: usize, c: usize) -> MetadataResponse {
    gtype::access(completion_descriptor(), [a, b, c])
}

// ---------------------------------------------------------------- closures made in Rust

type RustFn = Box<dyn Fn(&mut SwiftFrame) + Send + Sync>;

fn closure_class() -> &'static BoxClass<RustFn> {
    static C: OnceLock<BoxClass<RustFn>> = OnceLock::new();
    C.get_or_init(|| BoxClass::new("_RustClosure"))
}
extern "C" fn body_rust_closure(f: &mut SwiftFrame) {
    match closure_class().get(f.self_) {
        Some(body) => body(f),
        None => fatal("a runtime closure was called without its context"),
    }
}
crate::swift_entry!(obuntu_aot_comb_rust_closure, body_rust_closure);

/// A Swift closure value `(function, context +1)` that runs `body` with the call's frame.
pub fn swift_closure(body: impl Fn(&mut SwiftFrame) + Send + Sync + 'static) -> (u64, u64) {
    (crate::swift_entry_addr!(obuntu_aot_comb_rust_closure) as u64, closure_class().make(Box::new(body)))
}

// ---------------------------------------------------------------- bridge subscriber

/// `Combine._EngineSubscriber<Input, Failure>`: one reference to an engine subscriber; what
/// Swift publishers' `receive(subscriber:)` is given.
static BRIDGE: Spec = Spec {
    stem: "_$s7Combine17_EngineSubscriberV",
    name: "_EngineSubscriber",
    params: 2,
    fields: |_| vec![l_object()],
    output: None,
    failure: None,
    make: None,
    ma: bridge_accessor,
};
combine_accessor!(bridge_accessor, BRIDGE);

fn bridge_class() -> &'static BoxClass<Arc<dyn Subscriber>> {
    static C: OnceLock<BoxClass<Arc<dyn Subscriber>>> = OnceLock::new();
    C.get_or_init(|| BoxClass::new("_EngineSubscriberBox"))
}

/// The bridge type for a subscriber of `input` and `failure`, and its `Subscriber` table.
pub fn bridge_type(input: u64, failure: u64) -> (u64, u64) {
    let md = metadata_for(&BRIDGE, &[input, failure]);
    conformance::define(descriptor(&BRIDGE), proto_subscriber(), None, |ty| {
        subscriber_witnesses(ty, [
            crate::swift_entry_addr!(obuntu_aot_comb_bridge_subscription),
            crate::swift_entry_addr!(obuntu_aot_comb_bridge_value),
            crate::swift_entry_addr!(obuntu_aot_comb_bridge_completion),
        ])
    });
    (md, conforms(md, proto_subscriber()))
}
pub fn bridge_value(s: Arc<dyn Subscriber>) -> u64 {
    bridge_class().make(s)
}

/// `Subscriber` witnesses of a type generic over `<Input, Failure>` whose identity is the
/// reference it starts with; `receive` = for the subscription, a value and the completion.
pub fn subscriber_witnesses(ty: u64, receive: [usize; 3]) -> Vec<(usize, u64)> {
    let (input, failure) = (generic_arg(ty, 0), generic_arg(ty, 1));
    vec![
        (slot(SUB_INPUT), input),
        (slot(SUB_FAILURE), failure),
        (slot(SUB_FAILURE_ERROR), conforms(failure, known_protocol("s5ErrorP"))),
        (slot(SUB_BASE_ID), identity_table(descriptor_of(ty), ty)),
        (slot(SUB_RECEIVE_SUBSCRIPTION), receive[0] as u64),
        (slot(SUB_RECEIVE), receive[1] as u64),
        (slot(SUB_RECEIVE_COMPLETION), receive[2] as u64),
    ]
}

fn bridge_target(self_: u64) -> Arc<dyn Subscriber> {
    match bridge_class().get(rd64(self_)) {
        Some(s) => s.clone(),
        None => fatal("an engine subscriber lost its target"),
    }
}
// receive(subscription:): self = &bridge, arg0 = &(any Subscription)
extern "C" fn body_bridge_subscription(f: &mut SwiftFrame) {
    bridge_target(f.self_).receive_subscription(Arc::new(SwiftSubscription::copy(f.arg(0))));
}
crate::swift_entry!(obuntu_aot_comb_bridge_subscription, body_bridge_subscription);
// receive(_:) -> Demand: arg0 = &input, arg1 = Self
extern "C" fn body_bridge_value(f: &mut SwiftFrame) {
    let v = Val::copy(generic_arg(f.arg(1), 0), f.arg(0));
    f.ret1(bridge_target(f.self_).receive(v));
}
crate::swift_entry!(obuntu_aot_comb_bridge_value, body_bridge_value);
// receive(completion:): arg0 = &completion, arg1 = Self
extern "C" fn body_bridge_completion(f: &mut SwiftFrame) {
    let c = completion_from_swift(f.arg(0), generic_arg(f.arg(1), 1));
    bridge_target(f.self_).receive_completion(c);
}
crate::swift_entry!(obuntu_aot_comb_bridge_completion, body_bridge_completion);

// ---------------------------------------------------------------- CustomCombineIdentifierConvertible

/// `combineIdentifier` of a value that starts with its identity: a reference.
/// self = &value; `CombineIdentifier` is resilient, so it is returned indirectly.
extern "C" fn body_identifier(f: &mut SwiftFrame) {
    wr64(f.indirect, rd64(f.self_));
}
crate::swift_entry!(obuntu_aot_comb_identifier, body_identifier);

/// The `CustomCombineIdentifierConvertible` table of `ty`, whose values start with a reference.
pub fn identity_table(type_descriptor: u64, ty: u64) -> u64 {
    let p = proto("CustomCombineIdentifierConvertible");
    conformance::define(type_descriptor, p, None, |_| {
        vec![(slot(ID_GET), crate::swift_entry_addr!(obuntu_aot_comb_identifier) as u64)]
    });
    conforms(ty, p)
}

// ---------------------------------------------------------------- subscriptions Swift can hold

/// `Combine._EngineSubscription`: a class holding an engine subscription.
fn subscription_class() -> &'static BoxClass<Arc<dyn Subscription>> {
    static C: OnceLock<BoxClass<Arc<dyn Subscription>>> = OnceLock::new();
    C.get_or_init(|| {
        let c = BoxClass::new("_EngineSubscription");
        let d = descriptor_of(c.md);
        conformance::define(d, proto_cancellable(), None, |_| {
            vec![(slot(CANCELLABLE_CANCEL), crate::swift_entry_addr!(obuntu_aot_comb_subscription_cancel) as u64)]
        });
        identity_table(d, c.md);
        conformance::define(d, proto_subscription(), None, |ty| {
            vec![
                (slot(SUBSCRIPTION_BASE_CANCELLABLE), conforms(ty, proto_cancellable())),
                (slot(SUBSCRIPTION_BASE_ID), conforms(ty, proto("CustomCombineIdentifierConvertible"))),
                (slot(SUBSCRIPTION_REQUEST), crate::swift_entry_addr!(obuntu_aot_comb_subscription_request) as u64),
            ]
        });
        c
    })
}
fn engine_subscription(self_: u64) -> Arc<dyn Subscription> {
    match subscription_class().get(rd64(self_)) {
        Some(s) => s.clone(),
        None => fatal("a subscription lost its engine side"),
    }
}
// request(_ demand): self = &subscription, arg0 = demand
extern "C" fn body_subscription_request(f: &mut SwiftFrame) {
    engine_subscription(f.self_).request(f.arg(0));
}
crate::swift_entry!(obuntu_aot_comb_subscription_request, body_subscription_request);
extern "C" fn body_subscription_cancel(f: &mut SwiftFrame) {
    engine_subscription(f.self_).cancel();
}
crate::swift_entry!(obuntu_aot_comb_subscription_cancel, body_subscription_cancel);

/// The type `any P`.
pub fn existential_of(protocol: u64) -> u64 {
    let p = protocol as *const c_void;
    metadata::swift_getExistentialTypeMetadata(1, std::ptr::null(), 1, &p) as u64
}

/// An `any Subscription` holding an engine subscription.
pub fn subscription_existential(s: Arc<dyn Subscription>) -> Val {
    let c = subscription_class();
    let words = [c.make(s), 0, 0, c.md, conforms(c.md, proto_subscription())];
    Val::take(existential_of(proto_subscription()), words.as_ptr() as u64)
}

/// The value inside an existential container (inline or boxed), its type, and its table.
pub fn open_existential(container: u64) -> (u64, u64, u64) {
    let (md, wt) = (rd64(container + 24), rd64(container + 32));
    if !metadata::metadata_is_non_inline(md as *const c_void) {
        return (container, md, wt);
    }
    let mask = align_mask_of(md) as u64;
    (rd64(container) + ((16 + mask) & !mask), md, wt)
}

/// A Swift `any Subscription` the engine can request from and cancel.
pub struct SwiftSubscription {
    container: Val,
}
impl SwiftSubscription {
    pub fn copy(p: u64) -> SwiftSubscription {
        SwiftSubscription { container: Val::copy(existential_of(proto_subscription()), p) }
    }
}
impl Subscription for SwiftSubscription {
    fn request(&self, d: Demand) {
        let (v, md, wt) = open_existential(self.container.p());
        if md == subscription_class().md {
            return engine_subscription(v).request(d);
        }
        call(witness(wt, SUBSCRIPTION_REQUEST), v, 0, &[d, md, wt]);
    }
    fn cancel(&self) {
        let (v, md, wt) = open_existential(self.container.p());
        if md == subscription_class().md {
            return engine_subscription(v).cancel();
        }
        let base = rd64(wt + 8 * slot(SUBSCRIPTION_BASE_CANCELLABLE) as u64);
        call(witness(base, CANCELLABLE_CANCEL), v, 0, &[md, base]);
    }
}

// ---------------------------------------------------------------- symbols

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let mut add = |name: String, v: usize| {
        syms.insert(Box::leak(name.into_boxed_str()), v);
    };
    for spec in super::all_specs() {
        add(format!("{}Mn", spec.stem), descriptor(spec) as usize);
        add(format!("{}Ma", spec.stem), spec.ma as *const () as usize);
        if spec.output.is_none() {
            continue;
        }
        // The conforming type is spelled with its parameters; `Publisher` with a
        // substitution when the name before it already has the word.
        let list: String = (0..spec.params).map(|i| match i { 0 => "x".into(), 1 => "q_".into(), _ => format!("q{}_", i - 2) }).collect();
        let suffix = match spec.name {
            "AnyPublisher" => format!("y{list}GAA0C0AAMc"),
            "Published.Publisher" => "yx_GAadAMc".into(),
            "Result.Publisher" => "yxq__GAcdCMc".into(),
            "NSObject.KeyValueObservingPublisher" => "y_xq_G7Combine0F0ACMc".into(),
            n if n.contains('.') => format!("y_{list}GAA9PublisherAAMc"),
            _ => format!("y{list}GAA9PublisherAAMc"),
        };
        add(format!("{}{suffix}", spec.stem), publisher_conformance(spec) as usize);
    }
    syms.extend([
        ("_$s7Combine11SubscribersO10CompletionOMa", completion_accessor as *const () as usize),
        ("_$s7Combine11SubscribersO10CompletionOMn", completion_descriptor() as usize),
        ("_$s7Combine10PublishersOMn", namespace("Publishers") as usize),
        ("_$s7Combine11SubscribersOMn", namespace("Subscribers") as usize),
    ]);
}
