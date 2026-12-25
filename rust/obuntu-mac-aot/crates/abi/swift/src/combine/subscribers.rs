//! Subscribers and cancellation: `sink`, `assign(to:on:)`, `assign(to:)`, `AnyCancellable`
//! (with its `Hashable` identity), `AnySubscriber` and the `AnySubscriberBox` apps build,
//! `Subscribers.Demand` and `CombineIdentifier`.

use super::classes::SUBSCRIBER_BOX;
use super::core::*;
use super::protocols::*;
use super::types::*;
use crate::metadata::{self, MetadataResponse};
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use crate::{collections, conformance, gtype, hash_table, keypath};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

// ---------------------------------------------------------------- AnyCancellable

/// What an `AnyCancellable` does, once: on `cancel()`, or when it goes away.
struct Cancellation(Mutex<Option<Box<dyn FnOnce() + Send>>>);
impl Cancellation {
    fn new(run: impl FnOnce() + Send + 'static) -> Cancellation {
        Cancellation(Mutex::new(Some(Box::new(run))))
    }
    fn cancel(&self) {
        let run = lock(&self.0).take();
        if let Some(run) = run {
            run();
        }
    }
}
impl Drop for Cancellation {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn cancellable_class() -> &'static BoxClass<Cancellation> {
    static C: OnceLock<BoxClass<Cancellation>> = OnceLock::new();
    C.get_or_init(|| {
        let c = BoxClass::new("AnyCancellable");
        metadata::register_mangled_type("7Combine14AnyCancellableC", c.md as *const c_void);
        let d = descriptor_of(c.md);
        conformance::define(d, proto_cancellable(), None, |_| {
            vec![(slot(CANCELLABLE_CANCEL), crate::swift_entry_addr!(obuntu_aot_comb_cancel_w) as u64)]
        });
        conformance::define(d, known_protocol("SQ"), None, |_| {
            vec![(1, crate::swift_entry_addr!(obuntu_aot_comb_reference_eq) as u64)]
        });
        conformance::define(d, known_protocol("SH"), None, |ty| {
            vec![
                (1, conforms(ty, known_protocol("SQ"))),
                (2, crate::swift_entry_addr!(obuntu_aot_comb_reference_hash) as u64),
                (3, crate::swift_entry_addr!(obuntu_aot_comb_reference_hash_into) as u64),
                (4, crate::swift_entry_addr!(obuntu_aot_comb_reference_raw_hash) as u64),
            ]
        });
        c
    })
}
pub fn cancellable_type() -> u64 {
    cancellable_class().md
}

/// A new `AnyCancellable` (+1) that runs `run` once, on `cancel()` or when it goes away.
pub fn cancellable_with(run: impl FnOnce() + Send + 'static) -> u64 {
    cancellable_class().make(Cancellation::new(run))
}
fn cancel(obj: u64) {
    match cancellable_class().get(obj) {
        Some(c) => c.cancel(),
        None => fatal(&format!("{obj:#x} is not an AnyCancellable")),
    }
}
/// An `any Cancellable` holding the `AnyCancellable` `obj` (+1, taken).
pub fn cancellable_existential(obj: u64) -> Val {
    let ty = cancellable_type();
    let words = [obj, 0, 0, ty, conforms(ty, proto_cancellable())];
    Val::take(existential_of(proto_cancellable()), words.as_ptr() as u64)
}

/// `init`s are called on the class (allocating) or on a new object (initializing).
fn cancellable_init(self_: u64, c: Cancellation) -> u64 {
    let class = cancellable_class();
    if self_ == class.md {
        return class.make(c);
    }
    wr64(self_ + 16, Box::into_raw(Box::new(c)) as u64);
    self_
}
// AnyCancellable(_ cancel: @escaping () -> Void): arg0/1 = closure (+1)
extern "C" fn body_cancellable_init(f: &mut SwiftFrame) {
    let c = Closure::owned(f.arg(0), f.arg(1));
    f.ret1(cancellable_init(f.self_, Cancellation::new(move || {
        let _ = c.call(&[], 0);
    })));
}
crate::swift_entry!(obuntu_aot_comb_cancellable_init, body_cancellable_init);
/// Cancels a value of any `Cancellable` type.
fn cancel_value(v: Val, wt: u64) -> Cancellation {
    Cancellation::new(move || {
        call(witness(wt, CANCELLABLE_CANCEL), v.p(), 0, &[v.md(), wt]);
    })
}
// AnyCancellable<C: Cancellable>(_ canceller: C): arg0 = &C (+1), arg1 = C, arg2 = C: Cancellable
extern "C" fn body_cancellable_init_c(f: &mut SwiftFrame) {
    let c = cancel_value(Val::take(f.arg(1), f.arg(0)), f.arg(2));
    f.ret1(cancellable_init(f.self_, c));
}
crate::swift_entry!(obuntu_aot_comb_cancellable_init_c, body_cancellable_init_c);
// cancel(): self = object (method) / &object (witness)
extern "C" fn body_cancel(f: &mut SwiftFrame) {
    cancel(f.self_);
}
crate::swift_entry!(obuntu_aot_comb_cancel, body_cancel);
extern "C" fn body_cancel_w(f: &mut SwiftFrame) {
    cancel(rd64(f.self_));
}
crate::swift_entry!(obuntu_aot_comb_cancel_w, body_cancel_w);

/// Puts the `AnyCancellable` `obj` (+1, taken) into the `Set<AnyCancellable>` at `set`.
fn store_in_set(set: u64, obj: u64) {
    let v = [obj];
    hash_table::insert_into_set(set, cancellable_type(), v.as_ptr() as u64);
}
// store(in: &Set<AnyCancellable>): self = object, arg0 = &set
extern "C" fn body_store_set(f: &mut SwiftFrame) {
    store_in_set(f.arg(0), retain(f.self_));
}
crate::swift_entry!(obuntu_aot_comb_store_set, body_store_set);
// Cancellable.store(in: &Set<AnyCancellable>): self = &value, arg0 = &set, arg1 = Self, arg2 = its table
extern "C" fn body_proto_store_set(f: &mut SwiftFrame) {
    let ty = f.arg(1);
    let obj = if ty == cancellable_type() {
        retain(rd64(f.self_))
    } else {
        cancellable_class().make(cancel_value(Val::copy(ty, f.self_), f.arg(2)))
    };
    store_in_set(f.arg(0), obj);
}
crate::swift_entry!(obuntu_aot_comb_proto_store_set, body_proto_store_set);
// store<C: RangeReplaceableCollection>(in: &C): self = object, arg0 = &collection, arg1 = C
extern "C" fn body_store_collection(f: &mut SwiftFrame) {
    let ty = f.arg(1);
    if ty != array_of(cancellable_type()) {
        fatal(&format!("AnyCancellable.store(in:) is only implemented for arrays and sets, not {}", type_name(ty)));
    }
    let v = [retain(f.self_)];
    collections::array_append(f.arg(0), v.as_ptr() as u64, cancellable_type() as *const c_void);
}
crate::swift_entry!(obuntu_aot_comb_store_collection, body_store_collection);

// Equatable / Hashable by identity; operands and self by address.
extern "C" fn body_reference_eq(f: &mut SwiftFrame) {
    f.ret1((rd64(f.arg(0)) == rd64(f.arg(1))) as u64);
}
crate::swift_entry!(obuntu_aot_comb_reference_eq, body_reference_eq);
extern "C" fn body_reference_hash_into(f: &mut SwiftFrame) {
    crate::hasher::hasher_mix_u64(f.arg(0) as *mut _, rd64(f.self_));
}
crate::swift_entry!(obuntu_aot_comb_reference_hash_into, body_reference_hash_into);
extern "C" fn body_reference_hash(f: &mut SwiftFrame) {
    f.ret1(crate::hasher::hash_u64(0, rd64(f.self_)));
}
crate::swift_entry!(obuntu_aot_comb_reference_hash, body_reference_hash);
extern "C" fn body_reference_raw_hash(f: &mut SwiftFrame) {
    f.ret1(crate::hasher::hash_u64(f.arg(0), rd64(f.self_)));
}
crate::swift_entry!(obuntu_aot_comb_reference_raw_hash, body_reference_raw_hash);

// ---------------------------------------------------------------- sink / assign

/// `Subscribers.Sink`: everything requested; values and the completion to closures.
struct Sink {
    up: Upstream,
    value: Mutex<Option<Closure>>,
    completion: Mutex<Option<Closure>>,
    failure: u64,
}
impl Subscriber for Sink {
    fn receive_subscription(&self, s: Arc<dyn Subscription>) {
        if self.up.set(s) {
            self.up.request(UNLIMITED);
        }
    }
    fn receive(&self, v: Val) -> Demand {
        let f = lock(&self.value).clone();
        if let Some(f) = f {
            let _ = f.call(&[v.p()], 0);
        }
        0
    }
    fn receive_completion(&self, c: Completion) {
        self.up.clear();
        let f = lock(&self.completion).take();
        let value = lock(&self.value).take();
        drop(value);
        if let Some(f) = f {
            let _ = f.call(&[completion_to_swift(&c, self.failure).p()], 0);
        }
    }
}
fn sink(md: u64, p: u64, value: Closure, completion: Option<Closure>) -> u64 {
    let publisher = AnyPub::copy(md, p);
    let s = Arc::new(Sink {
        up: Upstream::default(),
        value: Mutex::new(Some(value)),
        completion: Mutex::new(completion),
        failure: publisher.failure(),
    });
    let target = s.clone();
    publisher.subscribe(s);
    cancellable_with(move || {
        target.up.cancel();
        // Closures may own what is being cancelled: they go after the locks.
        let closures = (lock(&target.value).take(), lock(&target.completion).take());
        drop(closures);
    })
}
// sink(receiveValue:) where Failure == Never: arg0/1 = closure, arg2 = Self
extern "C" fn body_sink_value(f: &mut SwiftFrame) {
    f.ret1(sink(f.arg(2), f.self_, Closure::borrowed(f.arg(0), f.arg(1)), None));
}
crate::swift_entry!(obuntu_aot_comb_sink_value, body_sink_value);
// sink(receiveCompletion:receiveValue:): arg0/1 = completion, arg2/3 = value, arg4 = Self
extern "C" fn body_sink(f: &mut SwiftFrame) {
    let completion = Closure::borrowed(f.arg(0), f.arg(1));
    f.ret1(sink(f.arg(4), f.self_, Closure::borrowed(f.arg(2), f.arg(3)), Some(completion)));
}
crate::swift_entry!(obuntu_aot_comb_sink, body_sink);

/// `assign(to:on:)`: each value is written through the key path. The subscription keeps the
/// object, as Combine's does.
struct Assign {
    up: Upstream,
    /// The root value and the key path (one reference).
    target: Mutex<Option<Arc<(Val, Val)>>>,
}
impl Subscriber for Assign {
    fn receive_subscription(&self, s: Arc<dyn Subscription>) {
        if self.up.set(s) {
            self.up.request(UNLIMITED);
        }
    }
    fn receive(&self, v: Val) -> Demand {
        let target = lock(&self.target).clone();
        if let Some(t) = target {
            v.consume(|p| keypath::set(t.0.p(), rd64(t.1.p()), p));
        }
        0
    }
    fn receive_completion(&self, _c: Completion) {
        self.up.clear();
        let target = lock(&self.target).take();
        drop(target);
    }
}
// assign(to:on:) where Failure == Never: arg0 = key path, arg1 = &root, arg2 = Self; the
// root's type is the key path's
extern "C" fn body_assign(f: &mut SwiftFrame) {
    let kp = [f.arg(0)];
    let root = Val::copy(keypath::root_type(kp[0]), f.arg(1));
    let a = Arc::new(Assign {
        up: Upstream::default(),
        target: Mutex::new(Some(Arc::new((root, Val::copy(l_object(), kp.as_ptr() as u64))))),
    });
    AnyPub::copy(f.arg(2), f.self_).subscribe(a.clone());
    f.ret1(cancellable_with(move || {
        a.up.cancel();
        let target = lock(&a.target).take();
        drop(target);
    }));
}
crate::swift_entry!(obuntu_aot_comb_assign, body_assign);

/// `assign(to: &$published)`: values go into the property for as long as it exists.
struct AssignPublished {
    target: Val,
}
impl Subscriber for AssignPublished {
    fn receive_subscription(&self, s: Arc<dyn Subscription>) {
        s.request(UNLIMITED);
    }
    fn receive(&self, v: Val) -> Demand {
        super::published::assign_through_publisher(&self.target, v);
        0
    }
    fn receive_completion(&self, _c: Completion) {}
}
// assign(to: inout Published<Output>.Publisher): arg0 = &publisher, arg1 = Self
extern "C" fn body_assign_published(f: &mut SwiftFrame) {
    let publisher = metadata_for(&super::published::PUBLISHED_PUBLISHER, &[output_of(f.arg(1))]);
    let target = Val::copy(publisher, f.arg(0));
    AnyPub::copy(f.arg(1), f.self_).subscribe(Arc::new(AssignPublished { target }));
}
crate::swift_entry!(obuntu_aot_comb_assign_published, body_assign_published);

// ---------------------------------------------------------------- Demand & CombineIdentifier

extern "C" fn body_demand_unlimited(f: &mut SwiftFrame) {
    f.ret1(UNLIMITED);
}
crate::swift_entry!(obuntu_aot_comb_demand_unlimited, body_demand_unlimited);
extern "C" fn body_demand_none(f: &mut SwiftFrame) {
    f.ret1(0);
}
crate::swift_entry!(obuntu_aot_comb_demand_none, body_demand_none);
// Demand.max(_ value: Int) (requires value >= 0)
extern "C" fn body_demand_max(f: &mut SwiftFrame) {
    let n = f.arg(0) as i64;
    if n < 0 {
        fatal("Subscribers.Demand.max: negative value");
    }
    f.ret1(n as u64);
}
crate::swift_entry!(obuntu_aot_comb_demand_max, body_demand_max);
extern "C" fn body_demand_eq(f: &mut SwiftFrame) {
    f.ret1((f.arg(0) == f.arg(1)) as u64);
}
crate::swift_entry!(obuntu_aot_comb_demand_eq, body_demand_eq);
extern "C" fn body_demand_add(f: &mut SwiftFrame) {
    f.ret1(add(f.arg(0), f.arg(1)));
}
crate::swift_entry!(obuntu_aot_comb_demand_add, body_demand_add);

/// `CombineIdentifier` and `Demand`: one word.
fn word_types() -> &'static [(u64, u64); 2] {
    static T: OnceLock<[(u64, u64); 2]> = OnceLock::new();
    T.get_or_init(|| {
        [(module(), "CombineIdentifier", "7Combine17CombineIdentifierV"), (namespace("Subscribers"), "Demand", "7Combine11SubscribersO6DemandV")].map(
            |(parent, name, mangled)| {
                let d = gtype::plain_descriptor(parent, name, false);
                let md = crate::tuple_meta::host_struct_metadata(d as *const c_void, &[], &[known_type("Si") as usize]);
                metadata::register_mangled_type(mangled, md);
                (d, md as u64)
            },
        )
    })
}
extern "C" fn word_accessor<const I: usize>(_request: usize) -> MetadataResponse {
    MetadataResponse { value: word_types()[I].1 as *const c_void, state: 0 }
}

// CombineIdentifier() -> a new identity. The struct is resilient: returned indirectly.
extern "C" fn body_new_identifier(f: &mut SwiftFrame) {
    // Odd, so never an object's address.
    static NEXT: AtomicU64 = AtomicU64::new(1);
    wr64(f.indirect, NEXT.fetch_add(2, Ordering::Relaxed));
}
crate::swift_entry!(obuntu_aot_comb_new_id, body_new_identifier);
// CombineIdentifier(_ obj: AnyObject): the object's identity; arg0 = object (+1)
extern "C" fn body_object_identifier(f: &mut SwiftFrame) {
    wr64(f.indirect, f.arg(0));
    release(f.arg(0));
}
crate::swift_entry!(obuntu_aot_comb_id_obj, body_object_identifier);
// CustomCombineIdentifierConvertible.combineIdentifier where Self: AnyObject: self = object
extern "C" fn body_self_identifier(f: &mut SwiftFrame) {
    wr64(f.indirect, f.self_);
}
crate::swift_entry!(obuntu_aot_comb_id_self, body_self_identifier);

// ---------------------------------------------------------------- AnySubscriber

/// `AnySubscriber<Input, Failure>` (frozen): `{ box, descriptionThunk, customMirrorThunk,
/// playgroundDescriptionThunk, combineIdentifier }`; the box is an `AnySubscriberBox<Base>`
/// holding the subscriber.
pub static ANY_SUBSCRIBER: Spec = Spec {
    stem: "_$s7Combine13AnySubscriberV",
    name: "AnySubscriber",
    params: 2,
    fields: |_| vec![l_object(), l_closure(), l_closure(), l_closure(), l_int()],
    output: None,
    failure: None,
    make: None,
    ma: ma_any_subscriber,
};
combine_accessor!(ma_any_subscriber, ANY_SUBSCRIBER);
pub static SPECS: &[&Spec] = &[&ANY_SUBSCRIBER];

/// The engine subscriber behind an `AnySubscriber` value.
pub fn any_subscriber_target(md: u64, p: u64) -> Option<Arc<dyn Subscriber>> {
    (descriptor_of(md) == descriptor(&ANY_SUBSCRIBER)).then(|| boxed_subscriber(rd64(p)))
}
/// The subscriber in an `AnySubscriberBox`: another reference to the same one.
fn boxed_subscriber(obj: u64) -> Arc<dyn Subscriber> {
    let Some((md, p, wt)) = SUBSCRIBER_BOX.open(obj) else {
        fatal("an AnySubscriber does not hold a subscriber box");
    };
    if is_class(md) {
        return subscriber_from_swift(md, p, wt);
    }
    // A struct subscriber lives in the box and may change there: use it in place.
    Arc::new(InBox { holder: Val::make(l_object(), |q| wr64(q, retain(obj))), md, p, wt })
}
struct InBox {
    /// Keeps the box.
    holder: Val,
    md: u64,
    p: u64,
    wt: u64,
}
impl InBox {
    fn call(&self, requirement: &str, argument: u64) -> u64 {
        debug_assert_ne!(rd64(self.holder.p()), 0);
        call(witness(self.wt, requirement), self.p, 0, &[argument, self.md, self.wt]).ints[0]
    }
}
impl Subscriber for InBox {
    fn receive_subscription(&self, s: Arc<dyn Subscription>) {
        self.call(SUB_RECEIVE_SUBSCRIPTION, subscription_existential(s).p());
    }
    fn receive(&self, v: Val) -> Demand {
        self.call(SUB_RECEIVE, v.p())
    }
    fn receive_completion(&self, c: Completion) {
        let failure = assoc(self.md, self.wt, SUB_FAILURE);
        self.call(SUB_RECEIVE_COMPLETION, completion_to_swift(&c, failure).p());
    }
}

// AnySubscriberBox(_ base: Base), allocating: self = metadata, arg0 = &base (+1)
extern "C" fn body_subscriber_box_init(f: &mut SwiftFrame) {
    let base = generic_arg(f.self_, 0);
    f.ret1(SUBSCRIBER_BOX.make_of(f.self_, |at| init_take(base, at, f.arg(0))));
}
crate::swift_entry!(obuntu_aot_comb_subscriber_box_init, body_subscriber_box_init);
extern "C" fn subscriber_box_accessor(_request: usize, a: usize, b: usize, c: usize) -> MetadataResponse {
    gtype::access(SUBSCRIBER_BOX.descriptor(), [a, b, c])
}

// The box's methods (self = box) and `AnySubscriber`'s witnesses (self = &AnySubscriber,
// whose first field is the box) forward to the subscriber.
extern "C" fn body_box_subscription(f: &mut SwiftFrame) {
    boxed_subscriber(f.self_).receive_subscription(Arc::new(SwiftSubscription::copy(f.arg(0))));
}
crate::swift_entry!(obuntu_aot_comb_box_subscription, body_box_subscription);
extern "C" fn body_box_value(f: &mut SwiftFrame) {
    let (md, p, wt) = SUBSCRIBER_BOX.open(f.self_).unwrap_or_else(|| fatal("not a subscriber box"));
    f.ret1(call(witness(wt, SUB_RECEIVE), p, 0, &[f.arg(0), md, wt]).ints[0]);
}
crate::swift_entry!(obuntu_aot_comb_box_value, body_box_value);
extern "C" fn body_box_completion(f: &mut SwiftFrame) {
    let (md, p, wt) = SUBSCRIBER_BOX.open(f.self_).unwrap_or_else(|| fatal("not a subscriber box"));
    call(witness(wt, SUB_RECEIVE_COMPLETION), p, 0, &[f.arg(0), md, wt]);
}
crate::swift_entry!(obuntu_aot_comb_box_completion, body_box_completion);
extern "C" fn body_any_subscription(f: &mut SwiftFrame) {
    f.self_ = rd64(f.self_);
    body_box_subscription(f);
}
crate::swift_entry!(obuntu_aot_comb_any_subscription, body_any_subscription);
extern "C" fn body_any_value(f: &mut SwiftFrame) {
    f.self_ = rd64(f.self_);
    body_box_value(f);
}
crate::swift_entry!(obuntu_aot_comb_any_value, body_any_value);
extern "C" fn body_any_completion(f: &mut SwiftFrame) {
    f.self_ = rd64(f.self_);
    body_box_completion(f);
}
crate::swift_entry!(obuntu_aot_comb_any_completion, body_any_completion);
// combineIdentifier: the one the value was made with. arg0 = Self
extern "C" fn body_any_identifier(f: &mut SwiftFrame) {
    wr64(f.indirect, rd64(f.self_ + gtype::field_offset(f.arg(0), 4)));
}
crate::swift_entry!(obuntu_aot_comb_any_identifier, body_any_identifier);

fn any_subscriber_conformance() -> u64 {
    let d = descriptor(&ANY_SUBSCRIBER);
    conformance::define(d, proto("CustomCombineIdentifierConvertible"), None, |_| {
        vec![(slot(ID_GET), crate::swift_entry_addr!(obuntu_aot_comb_any_identifier) as u64)]
    });
    conformance::define(d, proto_subscriber(), None, |ty| {
        subscriber_witnesses(ty, [
            crate::swift_entry_addr!(obuntu_aot_comb_any_subscription),
            crate::swift_entry_addr!(obuntu_aot_comb_any_value),
            crate::swift_entry_addr!(obuntu_aot_comb_any_completion),
        ])
    })
}

// ---------------------------------------------------------------- symbols

extern "C" fn cancellable_accessor(_request: usize) -> MetadataResponse {
    MetadataResponse { value: cancellable_type() as *const c_void, state: 0 }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let ty = cancellable_type();
    let d = descriptor_of(ty);
    // A table starts with its conformance descriptor.
    let descriptor_of_table = |p: u64| rd64(conforms(ty, p)) as usize;
    syms.extend([
        ("_$s7Combine14AnyCancellableCyACyyccfc", crate::swift_entry_addr!(obuntu_aot_comb_cancellable_init)),
        ("_$s7Combine14AnyCancellableCyACyyccfC", crate::swift_entry_addr!(obuntu_aot_comb_cancellable_init)),
        ("_$s7Combine14AnyCancellableCyACxcAA0C0RzlufC", crate::swift_entry_addr!(obuntu_aot_comb_cancellable_init_c)),
        ("_$s7Combine14AnyCancellableCyACxcAA0C0Rzlufc", crate::swift_entry_addr!(obuntu_aot_comb_cancellable_init_c)),
        ("_$s7Combine14AnyCancellableC6cancelyyF", crate::swift_entry_addr!(obuntu_aot_comb_cancel)),
        ("_$s7Combine14AnyCancellableC5store2inyShyACGz_tF", crate::swift_entry_addr!(obuntu_aot_comb_store_set)),
        ("_$s7Combine11CancellablePAAE5store2inyShyAA03AnyB0CGz_tF", crate::swift_entry_addr!(obuntu_aot_comb_proto_store_set)),
        ("_$s7Combine14AnyCancellableC5store2inyxz_tSmRzAC7ElementRtzlF", crate::swift_entry_addr!(obuntu_aot_comb_store_collection)),
        ("_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE4sink12receiveValueAA14AnyCancellableCy6OutputQzc_tF", crate::swift_entry_addr!(obuntu_aot_comb_sink_value)),
        ("_$s7Combine9PublisherPAAE4sink17receiveCompletion0D5ValueAA14AnyCancellableCyAA11SubscribersO0E0Oy_7FailureQzGc_y6OutputQzctF", crate::swift_entry_addr!(obuntu_aot_comb_sink)),
        ("_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE6assign2to2onAA14AnyCancellableCs24ReferenceWritableKeyPathCyqd__6OutputQzG_qd__tlF", crate::swift_entry_addr!(obuntu_aot_comb_assign)),
        ("_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE6assign2toyAA9PublishedVABVy6OutputQz_Gz_tF", crate::swift_entry_addr!(obuntu_aot_comb_assign_published)),
        ("_$s7Combine11SubscribersO6DemandV9unlimitedAEvgZ", crate::swift_entry_addr!(obuntu_aot_comb_demand_unlimited)),
        ("_$s7Combine11SubscribersO6DemandV4noneAEvgZ", crate::swift_entry_addr!(obuntu_aot_comb_demand_none)),
        ("_$s7Combine11SubscribersO6DemandV3maxyAESiFZ", crate::swift_entry_addr!(obuntu_aot_comb_demand_max)),
        ("_$s7Combine11SubscribersO6DemandV2eeoiySbAE_AEtFZ", crate::swift_entry_addr!(obuntu_aot_comb_demand_eq)),
        ("_$s7Combine11SubscribersO6DemandV1poiyA2E_AEtFZ", crate::swift_entry_addr!(obuntu_aot_comb_demand_add)),
        ("_$s7Combine17CombineIdentifierVACycfC", crate::swift_entry_addr!(obuntu_aot_comb_new_id)),
        ("_$s7Combine17CombineIdentifierVyACyXlcfC", crate::swift_entry_addr!(obuntu_aot_comb_id_obj)),
        ("_$s7Combine06CustomA21IdentifierConvertiblePAARlzCrlE07combineC0AA0aC0Vvg", crate::swift_entry_addr!(obuntu_aot_comb_id_self)),
        ("_$s7Combine16AnySubscriberBoxCyACyxGxcfC", crate::swift_entry_addr!(obuntu_aot_comb_subscriber_box_init)),
        ("_$s7Combine14AnyCancellableCN", ty as usize),
        ("_$s7Combine14AnyCancellableCMn", d as usize),
        ("_$s7Combine14AnyCancellableCMa", cancellable_accessor as *const () as usize),
        ("_$s7Combine14AnyCancellableCAA0C0AAWP", conforms(ty, proto_cancellable()) as usize),
        ("_$s7Combine14AnyCancellableCAA0C0AAMc", descriptor_of_table(proto_cancellable())),
        ("_$s7Combine14AnyCancellableCSHAAMc", descriptor_of_table(known_protocol("SH"))),
        ("_$s7Combine14AnyCancellableCSQAAMc", descriptor_of_table(known_protocol("SQ"))),
        ("_$s7Combine17CombineIdentifierVMa", word_accessor::<0> as *const () as usize),
        ("_$s7Combine17CombineIdentifierVMn", word_types()[0].0 as usize),
        ("_$s7Combine17CombineIdentifierVN", word_types()[0].1 as usize),
        ("_$s7Combine11SubscribersO6DemandVMa", word_accessor::<1> as *const () as usize),
        ("_$s7Combine11SubscribersO6DemandVMn", word_types()[1].0 as usize),
        ("_$s7Combine11SubscribersO6DemandVN", word_types()[1].1 as usize),
        ("_$s7Combine13AnySubscriberVyxq_GAA0C0AAMc", any_subscriber_conformance() as usize),
        ("_$s7Combine16AnySubscriberBoxCMn", SUBSCRIBER_BOX.descriptor() as usize),
        ("_$s7Combine16AnySubscriberBoxCMa", subscriber_box_accessor as *const () as usize),
        (
            "_$s7Combine17AnySubscriberBaseC7receive12subscriptionyAA12Subscription_p_tFTj",
            crate::swift_entry_addr!(obuntu_aot_comb_box_subscription),
        ),
        ("_$s7Combine17AnySubscriberBaseC7receiveyAA11SubscribersO6DemandVxFTj", crate::swift_entry_addr!(obuntu_aot_comb_box_value)),
        (
            "_$s7Combine17AnySubscriberBaseC7receive10completionyAA11SubscribersO10CompletionOy_q_G_tFTj",
            crate::swift_entry_addr!(obuntu_aot_comb_box_completion),
        ),
        (
            "_$s7Combine06CustomA21IdentifierConvertiblePAARlzCrlE07combineC0AA0aC0Vvg",
            crate::swift_entry_addr!(obuntu_aot_comb_id_self),
        ),
    ]);
}
