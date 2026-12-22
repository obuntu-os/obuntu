//! Subscribers and cancellation: `sink`, `assign(to:on:)`, `assign(to:)`, `AnyCancellable`
//! (with its `Hashable` identity), `AnySubscriber` and the `AnySubscriberBox` apps build,
//! `Subscribers.Demand`, `CombineIdentifier`, and `values` (`AsyncPublisher` /
//! `AsyncThrowingPublisher`).

use super::super::abi::{self, rd64, wr32, wr64};
use super::super::{arena, conformance, generic, heap, interop, keypath, metadata, stdlib};
use super::core::*;
use super::types::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

// ---------------------------------------------------------------- AnyCancellable

struct CancellableInner {
    cancelled: AtomicBool,
    on_cancel: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

fn cancellables() -> &'static Mutex<HashMap<u64, Arc<CancellableInner>>> {
    static M: OnceLock<Mutex<HashMap<u64, Arc<CancellableInner>>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

/// `deinit`: an `AnyCancellable` cancels when it goes away.
extern "C" fn cancellable_destroy_body(f: &mut abi::Frame) {
    let obj = f.self_;
    cancel(obj);
    lock(cancellables()).remove(&obj);
    heap::swift_deallocObject(obj, 32, 7);
}
crate::swift_entry!(obuntu_comb_cancellable_destroy, cancellable_destroy_body);

pub fn desc_any_cancellable() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        let m = stdlib::module_desc("Combine");
        let d = arena::alloc(64, 8);
        wr32(d, super::super::desc::CK_CLASS | 0x40);
        arena::set_rel(d + 4, m);
        arena::set_rel(d + 8, arena::cstr("AnyCancellable"));
        super::super::sections::register_type_descriptor(d);
        d
    })
}
pub fn md_any_cancellable() -> u64 {
    static M: OnceLock<u64> = OnceLock::new();
    *M.get_or_init(|| {
        let full = arena::alloc(16 + 80, 16);
        wr64(full, crate::entry_addr!(obuntu_comb_cancellable_destroy));
        wr64(full + 8, metadata::builtins().native);
        let md = full + 16;
        wr64(md, interop::swift_object_metaclass());
        wr64(md + 8, interop::swift_object_class());
        wr64(md + 32, 2);
        wr32(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING);
        wr32(md + 48, 32);
        wr64(md + 64, desc_any_cancellable());
        generic::register_descriptor_metadata(desc_any_cancellable(), md);
        conformance::register_direct_conformance(md, proto_cancellable(), cancellable_wt());
        conformance::register_direct_conformance(md, stdlib::proto_hashable(), hashable_wt());
        conformance::register_direct_conformance(md, stdlib::proto_equatable(), equatable_wt());
        md
    })
}

/// A new `AnyCancellable` (+1) that runs `on_cancel` once, on `cancel()` or when it goes away.
pub fn cancellable_with(on_cancel: impl FnOnce() + Send + 'static) -> u64 {
    let obj = heap::swift_allocObject(md_any_cancellable(), 32, 7);
    let inner = Arc::new(CancellableInner { cancelled: AtomicBool::new(false), on_cancel: Mutex::new(Some(Box::new(on_cancel))) });
    lock(cancellables()).insert(obj, inner);
    obj
}
pub fn cancel(obj: u64) {
    let inner = lock(cancellables()).get(&obj).cloned();
    if let Some(c) = inner {
        if !c.cancelled.swap(true, Ordering::AcqRel) {
            let f = lock(&c.on_cancel).take();
            if let Some(f) = f {
                f();
            }
        }
    }
}
/// Writes an `any Cancellable` existential holding `obj` (+1, taken) to `out`.
pub fn write_cancellable_existential(out: u64, obj: u64) {
    wr64(out, obj);
    wr64(out + 8, 0);
    wr64(out + 16, 0);
    wr64(out + 24, md_any_cancellable());
    wr64(out + 32, cancellable_wt());
}

// AnyCancellable(_ cancel: @escaping () -> Void): arg0/1 = closure (+1)
extern "C" fn body_cancellable_init(f: &mut abi::Frame) {
    let c = Closure { f: f.arg(0), ctx: f.arg(1) };
    f.ret1(cancellable_with(move || {
        c.call(&[], 0);
    }));
}
crate::swift_entry!(obuntu_comb_cancellable_init, body_cancellable_init);
// AnyCancellable<C: Cancellable>(_ canceller: C): arg0 = &C (+1), arg1 = C, arg2 = C wt
extern "C" fn body_cancellable_init_c(f: &mut abi::Frame) {
    let (md, wt) = (f.arg(1), f.arg(2));
    let v = Val::take(md, f.arg(0));
    let wt = if wt != 0 { wt } else { conformance::swift_conformsToProtocol2(md, proto_cancellable()) };
    f.ret1(cancellable_with(move || {
        let func = witness(wt, proto_cancellable(), CANCELLABLE_CANCEL);
        if func != 0 {
            abi::call_self(func, v.p, &[v.md, wt]);
        }
    }));
}
crate::swift_entry!(obuntu_comb_cancellable_init_c, body_cancellable_init_c);
// cancel(): self = object (class method) / &object (witness)
extern "C" fn body_cancel(f: &mut abi::Frame) {
    cancel(f.self_);
}
crate::swift_entry!(obuntu_comb_cancel, body_cancel);
extern "C" fn body_cancel_w(f: &mut abi::Frame) {
    cancel(rd64(f.self_));
}
crate::swift_entry!(obuntu_comb_cancel_w, body_cancel_w);

// store(in: &Set<AnyCancellable>): self = object, arg0 = &set
extern "C" fn body_store_set(f: &mut abi::Frame) {
    let mut v = heap::swift_retain(f.self_);
    stdlib::set_insert_element(f.arg(0), md_any_cancellable(), 0, &mut v as *mut u64 as u64, 0);
}
crate::swift_entry!(obuntu_comb_store_set, body_store_set);
// Cancellable.store(in: &Set<AnyCancellable>) for any Cancellable: self = &value, arg0 = &set, arg1 = Self, arg2 = wt
extern "C" fn body_proto_store_set(f: &mut abi::Frame) {
    let (md, wt) = (f.arg(1), f.arg(2));
    let obj = if md == md_any_cancellable() {
        heap::swift_retain(rd64(f.self_))
    } else {
        let v = Val::copy(md, f.self_);
        cancellable_with(move || {
            let func = witness(wt, proto_cancellable(), CANCELLABLE_CANCEL);
            if func != 0 {
                abi::call_self(func, v.p, &[v.md, wt]);
            }
        })
    };
    let mut v = obj;
    stdlib::set_insert_element(f.arg(0), md_any_cancellable(), 0, &mut v as *mut u64 as u64, 0);
}
crate::swift_entry!(obuntu_comb_proto_store_set, body_proto_store_set);
// store<C: RangeReplaceableCollection>(in: &C) where C.Element == AnyCancellable: self = object, arg0 = &collection, arg1 = C, arg2 = C wt
extern "C" fn body_store_collection(f: &mut abi::Frame) {
    let mut v = heap::swift_retain(f.self_);
    let (coll, c_md, c_wt) = (f.arg(0), f.arg(1), f.arg(2));
    let append = super::super::sequence::witness(c_wt, stdlib::proto_range_replaceable_collection(), "_$sSm6appendyy7ElementQzFTq");
    if append != 0 {
        abi::call_self(append, coll, &[&mut v as *mut u64 as u64, c_md, c_wt]);
    } else {
        abi::call_self(crate::entry_addr!(obuntu_array_append), coll, &[&mut v as *mut u64 as u64, md_any_cancellable()]);
    }
}
crate::swift_entry!(obuntu_comb_store_collection, body_store_collection);

fn cancellable_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        let wt = stdlib::make_witness_table_unregistered(proto_cancellable(), desc_any_cancellable(), &[]);
        wr64(slot(wt, proto_cancellable(), CANCELLABLE_CANCEL), crate::entry_addr!(obuntu_comb_cancel_w));
        wt
    })
}

// Equatable / Hashable: identity (self = &object)
extern "C" fn body_eq(f: &mut abi::Frame) {
    f.ret1((rd64(f.arg(0)) == rd64(f.arg(1))) as u64);
}
crate::swift_entry!(obuntu_comb_cancellable_eq, body_eq);
extern "C" fn body_hash_into(f: &mut abi::Frame) {
    stdlib::hasher_combine_bytes(f.arg(0), &rd64(f.self_).to_le_bytes());
}
crate::swift_entry!(obuntu_comb_cancellable_hash_into, body_hash_into);
fn hash_word(seed: u64, w: u64) -> u64 {
    let mut h = [0u64; 12];
    let hp = h.as_mut_ptr() as u64;
    stdlib::hasher_init(hp, seed);
    stdlib::hasher_combine_bytes(hp, &w.to_le_bytes());
    stdlib::hasher_finalize(hp)
}
extern "C" fn body_hash_value(f: &mut abi::Frame) {
    f.ret1(hash_word(0, rd64(f.self_)));
}
crate::swift_entry!(obuntu_comb_cancellable_hash_value, body_hash_value);
extern "C" fn body_raw_hash(f: &mut abi::Frame) {
    f.ret1(hash_word(f.arg(0), rd64(f.self_)));
}
crate::swift_entry!(obuntu_comb_cancellable_raw_hash, body_raw_hash);
fn equatable_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        let p = stdlib::proto_equatable();
        let wt = stdlib::make_witness_table_unregistered(p, desc_any_cancellable(), &[]);
        wr64(slot(wt, p, "_$sSQ2eeoiySbx_xtFZTq"), crate::entry_addr!(obuntu_comb_cancellable_eq));
        wt
    })
}
fn hashable_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        let p = stdlib::proto_hashable();
        let wt = stdlib::make_witness_table_unregistered(p, desc_any_cancellable(), &[]);
        wr64(slot(wt, p, "_$sSHSQTb"), equatable_wt());
        wr64(slot(wt, p, "_$sSH9hashValueSivgTq"), crate::entry_addr!(obuntu_comb_cancellable_hash_value));
        wr64(slot(wt, p, "_$sSH4hash4intoys6HasherVz_tFTq"), crate::entry_addr!(obuntu_comb_cancellable_hash_into));
        wr64(slot(wt, p, "_$sSH13_rawHashValue4seedS2i_tFTq"), crate::entry_addr!(obuntu_comb_cancellable_raw_hash));
        wt
    })
}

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
        check_value(&v, "sink");
        let f = lock(&self.value).clone();
        if let Some(f) = f {
            f.call(&[v.p], 0);
        }
        0
    }
    fn receive_completion(&self, c: Completion) {
        self.up.clear();
        let f = lock(&self.completion).take();
        lock(&self.value).take();
        if let Some(f) = f {
            let s = completion_to_swift(&c, self.failure);
            f.call(&[s.p], 0);
        }
    }
}
fn sink(md: u64, p: u64, wt: u64, value: Closure, completion: Option<Closure>) -> u64 {
    let publisher = AnyPub::copy(md, p, wt);
    let s = Arc::new(Sink { up: Upstream::default(), value: Mutex::new(Some(value)), completion: Mutex::new(completion), failure: publisher.failure() });
    let s2 = s.clone();
    let c = cancellable_with(move || {
        s2.up.cancel();
        lock(&s2.value).take();
        lock(&s2.completion).take();
    });
    publisher.subscribe(s);
    c
}
// sink(receiveValue:) where Failure == Never: arg0/1 = closure, arg2 = Self, arg3 = wt
extern "C" fn body_sink_value(f: &mut abi::Frame) {
    let v = Closure::borrowed(f.arg(0), f.arg(1));
    f.ret1(sink(f.arg(2), f.self_, f.arg(3), v, None));
}
crate::swift_entry!(obuntu_comb_sink_value, body_sink_value);
// sink(receiveCompletion:receiveValue:): arg0/1 = completion, arg2/3 = value, arg4 = Self, arg5 = wt
extern "C" fn body_sink(f: &mut abi::Frame) {
    let c = Closure::borrowed(f.arg(0), f.arg(1));
    let v = Closure::borrowed(f.arg(2), f.arg(3));
    f.ret1(sink(f.arg(4), f.self_, f.arg(5), v, Some(c)));
}
crate::swift_entry!(obuntu_comb_sink, body_sink);

struct Assign {
    up: Upstream,
    target: Mutex<Option<(u64, u64)>>,
}
unsafe impl Send for Assign {}
unsafe impl Sync for Assign {}
impl Subscriber for Assign {
    fn receive_subscription(&self, s: Arc<dyn Subscription>) {
        if self.up.set(s) {
            self.up.request(UNLIMITED);
        }
    }
    fn receive(&self, v: Val) -> Demand {
        if let Some((root, kp)) = *lock(&self.target) {
            let r = [root];
            let tmp = v.dup();
            keypath::set(r.as_ptr() as u64, kp, tmp.p);
            tmp.forget_contents();
        }
        0
    }
    fn receive_completion(&self, _c: Completion) {
        self.up.clear();
        self.release();
    }
}
impl Assign {
    fn release(&self) {
        if let Some((root, kp)) = lock(&self.target).take() {
            heap::swift_unknownObjectRelease(root);
            heap::swift_release(kp);
        }
    }
}
// assign(to:on:) where Failure == Never: arg0 = key path, arg1 = root, arg2 = Self, arg3 = Root, arg4 = wt
extern "C" fn body_assign(f: &mut abi::Frame) {
    let (kp, root, md, wt) = (f.arg(0), f.arg(1), f.arg(2), f.arg(4));
    heap::swift_retain(kp);
    heap::swift_unknownObjectRetain(root);
    let a = Arc::new(Assign { up: Upstream::default(), target: Mutex::new(Some((root, kp))) });
    let a2 = a.clone();
    let c = cancellable_with(move || {
        a2.up.cancel();
        a2.release();
    });
    AnyPub::copy(md, f.self_, wt).subscribe(a);
    f.ret1(c);
}
crate::swift_entry!(obuntu_comb_assign, body_assign);

/// `assign(to: &$published)`: values go into the `@Published` property; lives as long as it.
struct AssignPublished {
    target: Val,
}
impl Subscriber for AssignPublished {
    fn receive_subscription(&self, s: Arc<dyn Subscription>) {
        s.request(UNLIMITED);
    }
    fn receive(&self, v: Val) -> Demand {
        super::classes::published_publisher_send(self.target.p, v);
        0
    }
    fn receive_completion(&self, _c: Completion) {}
}
// assign(to: inout Published<Output>.Publisher): arg0 = &publisher, arg1 = Self, arg2 = wt
extern "C" fn body_assign_published(f: &mut abi::Frame) {
    let (target, md, wt) = (f.arg(0), f.arg(1), f.arg(2));
    let out = output_of(md, wt);
    let pmd = metadata_for(&super::classes::PUBLISHED_PUBLISHER, &[out]);
    AnyPub::copy(md, f.self_, wt).subscribe(Arc::new(AssignPublished { target: Val::copy(pmd, target) }));
}
crate::swift_entry!(obuntu_comb_assign_published, body_assign_published);

// ---------------------------------------------------------------- Demand & CombineIdentifier

extern "C" fn body_demand_unlimited(f: &mut abi::Frame) {
    f.ret1(UNLIMITED);
}
crate::swift_entry!(obuntu_comb_demand_unlimited, body_demand_unlimited);
extern "C" fn body_demand_none(f: &mut abi::Frame) {
    f.ret1(0);
}
crate::swift_entry!(obuntu_comb_demand_none, body_demand_none);
// Demand.max(_ value: Int) (requires value >= 0)
extern "C" fn body_demand_max(f: &mut abi::Frame) {
    let n = f.arg(0) as i64;
    if n < 0 {
        abi::fatal("Subscribers.Demand.max: negative value");
    }
    f.ret1(n as u64);
}
crate::swift_entry!(obuntu_comb_demand_max, body_demand_max);
extern "C" fn body_demand_eq(f: &mut abi::Frame) {
    f.ret1((f.arg(0) == f.arg(1)) as u64);
}
crate::swift_entry!(obuntu_comb_demand_eq, body_demand_eq);
extern "C" fn body_demand_add(f: &mut abi::Frame) {
    f.ret1(add(f.arg(0), f.arg(1)));
}
crate::swift_entry!(obuntu_comb_demand_add, body_demand_add);
// CombineIdentifier(): unique per call
static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
extern "C" fn body_combine_id(f: &mut abi::Frame) {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    put_id(f, id);
}
crate::swift_entry!(obuntu_comb_new_id, body_combine_id);
// CombineIdentifier(_ obj: AnyObject): the object's address
extern "C" fn body_combine_id_obj(f: &mut abi::Frame) {
    let id = f.arg(0);
    put_id(f, id);
}
crate::swift_entry!(obuntu_comb_id_obj, body_combine_id_obj);
// CustomCombineIdentifierConvertible.combineIdentifier where Self: AnyObject: self = object
extern "C" fn body_combine_id_self(f: &mut abi::Frame) {
    let id = f.self_;
    put_id(f, id);
}
crate::swift_entry!(obuntu_comb_id_self, body_combine_id_self);

// CustomCombineIdentifierConvertible.combineIdentifier dispatch thunk: self = &value,
// arg0 = Self, arg1 = Self: CustomCombineIdentifierConvertible
extern "C" fn body_id_thunk(f: &mut abi::Frame) {
    let (md, wt) = (f.arg(0), f.arg(1));
    let w = witness(wt, proto_identifiable(), ID_GET);
    if w != 0 {
        let mut c = abi::SwiftCall { func: w, self_: f.self_, indirect: f.indirect, ..Default::default() };
        c.gpr[..2].copy_from_slice(&[md, wt]);
        abi::invoke(&mut c);
        f.ret = c.ret;
        return;
    }
    // the protocol's default for classes: the object's identity
    put_id(f, rd64(f.self_));
}
/// `CombineIdentifier` is resilient: returned through the indirect result.
fn put_id(f: &mut abi::Frame, id: u64) {
    if f.indirect >= 0x1000 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_comb_id_thunk, body_id_thunk);

// ---------------------------------------------------------------- AnySubscriber

/// `AnySubscriber<Input, Failure>` (frozen): `{ box, descriptionThunk, customMirrorThunk,
/// playgroundDescriptionThunk, combineIdentifier }`; the box is an `AnySubscriberBox<Base>` holding the subscriber.
pub static ANY_SUBSCRIBER: Spec = Spec {
    stem: "_$s7Combine13AnySubscriberV",
    name: "AnySubscriber",
    params: 2,
    fields: |_| vec![l_native(), l_closure(), l_closure(), l_closure(), l_int()],
    output: None,
    failure: None,
    make: None,
    abi_args: 3,
    ma: ma_any_subscriber,
};
crate::combine_ma!(ma_any_subscriber, ANY_SUBSCRIBER);

/// `AnySubscriberBox<Base>`: `{ base: Base }` after the header, with Base's metadata and
/// `Subscriber` table kept in the class metadata.
fn box_md(base: u64, wt: u64) -> u64 {
    static C: OnceLock<Mutex<HashMap<u64, u64>>> = OnceLock::new();
    let mut g = lock(C.get_or_init(|| Mutex::new(HashMap::new())));
    if let Some(&m) = g.get(&base) {
        return m;
    }
    let am = metadata::align_mask_of(base);
    let off = (16 + am) & !am;
    let size = (off + metadata::size_of(base) + 7) & !7;
    let full = arena::alloc(16 + 104, 16);
    wr64(full, crate::entry_addr!(obuntu_comb_subscriber_box_destroy));
    wr64(full + 8, metadata::builtins().native);
    let md = full + 16;
    wr64(md, interop::swift_object_metaclass());
    wr64(md + 8, interop::swift_object_class());
    wr64(md + 32, 2);
    wr32(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING);
    wr32(md + 48, size.max(24) as u32);
    abi::wr16(md + 52, am.max(7) as u16);
    wr32(md + 56, 120);
    wr32(md + 60, 16);
    wr64(md + 64, desc_subscriber_box());
    wr64(md + 80, base);
    wr64(md + 88, wt);
    wr64(md + 96, off as u64);
    g.insert(base, md);
    md
}
fn desc_subscriber_box() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| super::super::meta_synth::synth_type_descriptor("_$s7Combine16AnySubscriberBoxC", b'C'))
}
extern "C" fn body_subscriber_box_destroy(f: &mut abi::Frame) {
    let obj = f.self_;
    let md = rd64(obj);
    metadata::vwt_destroy(rd64(md + 80), obj + rd64(md + 96));
    heap::swift_deallocObject(obj, metadata::class_instance_size(md) as usize, 7);
}
crate::swift_entry!(obuntu_comb_subscriber_box_destroy, body_subscriber_box_destroy);
extern "C" fn ma_subscriber_box(_req: u64, base: u64, wt: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: box_md(base, wt), state: metadata::STATE_COMPLETE }
}
// AnySubscriberBox(_ base: Base) allocating init: self = metadata, arg0 = &base (+1)
extern "C" fn body_subscriber_box_init(f: &mut abi::Frame) {
    let md = f.self_;
    let obj = heap::swift_allocObject(md, metadata::class_instance_size(md) as usize, 7);
    metadata::vwt_init_with_take(rd64(md + 80), obj + rd64(md + 96), f.arg(0));
    f.ret1(obj);
}
crate::swift_entry!(obuntu_comb_subscriber_box_init, body_subscriber_box_init);

/// The engine subscriber behind an `AnySubscriber` value (its box's base).
pub fn any_subscriber_target(md: u64, p: u64) -> Option<Arc<dyn Subscriber>> {
    if generic::descriptor_of(md) != descriptor(&ANY_SUBSCRIBER) {
        return None;
    }
    box_target(rd64(p))
}
fn box_target(obj: u64) -> Option<Arc<dyn Subscriber>> {
    if obj < 0x1000 {
        return None;
    }
    let md = rd64(obj);
    if generic::descriptor_of(md) != desc_subscriber_box() {
        return None;
    }
    let (base, wt, off) = (rd64(md + 80), rd64(md + 88), rd64(md + 96));
    Some(subscriber_from_swift(base, obj + off, wt))
}
// AnySubscriberBase.receive(completion:) dispatch thunk: self = box, arg0 = &completion
extern "C" fn body_box_receive_completion(f: &mut abi::Frame) {
    let obj = f.self_;
    let md = rd64(obj);
    let base = rd64(md + 80);
    let wt = conformance::swift_conformsToProtocol2(base, proto_subscriber());
    let fail = {
        let b = super::super::desc::protocol_requirements_base(proto_subscriber());
        conformance::swift_getAssociatedTypeWitness(0, wt, base, b, super::super::protocols::requirement(SUB_FAILURE).unwrap_or(0)).value
    };
    if let Some(t) = box_target(obj) {
        t.receive_completion(completion_from_swift(f.arg(0), fail));
    }
}
crate::swift_entry!(obuntu_comb_box_receive_completion, body_box_receive_completion);

// AnySubscriber's Subscriber witnesses: self = &AnySubscriber (box first)
extern "C" fn body_anysub_recv_subscription(f: &mut abi::Frame) {
    if let Some(t) = box_target(rd64(f.self_)) {
        t.receive_subscription(Arc::new(SwiftSubscription::copy(f.arg(0))));
    }
}
crate::swift_entry!(obuntu_comb_anysub_recv_subscription, body_anysub_recv_subscription);
extern "C" fn body_anysub_recv(f: &mut abi::Frame) {
    let input = rd64(generic::generic_args_ptr(f.arg(1)));
    let d = box_target(rd64(f.self_)).map(|t| t.receive(Val::copy(input, f.arg(0)))).unwrap_or(0);
    f.ret1(d);
}
crate::swift_entry!(obuntu_comb_anysub_recv, body_anysub_recv);
extern "C" fn body_anysub_recv_completion(f: &mut abi::Frame) {
    let failure = rd64(generic::generic_args_ptr(f.arg(1)) + 8);
    if let Some(t) = box_target(rd64(f.self_)) {
        t.receive_completion(completion_from_swift(f.arg(0), failure));
    }
}
crate::swift_entry!(obuntu_comb_anysub_recv_completion, body_anysub_recv_completion);
extern "C" fn inst_anysub_wt(wt: u64, ty: u64, _: u64) {
    let p = proto_subscriber();
    let args = generic::generic_args_ptr(ty);
    let (input, failure) = (rd64(args), rd64(args + 8));
    wr64(slot(wt, p, SUB_INPUT), input);
    wr64(slot(wt, p, SUB_FAILURE), failure);
    wr64(slot(wt, p, SUB_FAILURE_ERROR), conformance::swift_conformsToProtocol2(failure, stdlib::proto_error()));
    let id = stdlib::make_witness_table_unregistered(proto_identifiable(), descriptor(&ANY_SUBSCRIBER), &[]);
    wr64(slot(id, proto_identifiable(), ID_GET), crate::entry_addr!(obuntu_comb_identifier));
    wr64(slot(wt, p, SUB_BASE_ID), id);
    wr64(slot(wt, p, SUB_RECEIVE_SUBSCRIPTION), crate::entry_addr!(obuntu_comb_anysub_recv_subscription));
    wr64(slot(wt, p, SUB_RECEIVE), crate::entry_addr!(obuntu_comb_anysub_recv));
    wr64(slot(wt, p, SUB_RECEIVE_COMPLETION), crate::entry_addr!(obuntu_comb_anysub_recv_completion));
}
fn anysub_conformance() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| stdlib::make_generic_conformance_desc(proto_subscriber(), descriptor(&ANY_SUBSCRIBER), inst_anysub_wt))
}

// ---------------------------------------------------------------- values (AsyncPublisher)

/// `AsyncPublisher<P>` / `AsyncThrowingPublisher<P>`: `{ publisher: P }`; the iterator holds an
/// async stream the subscription fills.
fn make_none(_: &Inst) -> Arc<dyn Pub> {
    abi::fatal("AsyncPublisher is not a publisher")
}
pub static ASYNC_PUBLISHER: Spec = Spec {
    stem: "_$s7Combine14AsyncPublisherV",
    name: "AsyncPublisher",
    params: 1,
    fields: |a| vec![layout_md(a[0])],
    output: None,
    failure: None,
    make: None,
    abi_args: 2,
    ma: ma_async_publisher,
};
crate::combine_ma!(ma_async_publisher, ASYNC_PUBLISHER);
pub static ASYNC_THROWING_PUBLISHER: Spec = Spec {
    stem: "_$s7Combine22AsyncThrowingPublisherV",
    name: "AsyncThrowingPublisher",
    params: 1,
    fields: |a| vec![layout_md(a[0])],
    output: None,
    failure: None,
    make: None,
    abi_args: 2,
    ma: ma_async_throwing_publisher,
};
crate::combine_ma!(ma_async_throwing_publisher, ASYNC_THROWING_PUBLISHER);
pub static ASYNC_ITERATOR: Spec = Spec {
    stem: "_$s7Combine14AsyncPublisherV8IteratorV",
    name: "AsyncPublisher.Iterator",
    params: 1,
    fields: |_| vec![l_native()],
    output: None,
    failure: None,
    make: None,
    abi_args: 2,
    ma: ma_async_iterator,
};
crate::combine_ma!(ma_async_iterator, ASYNC_ITERATOR);
pub static ASYNC_THROWING_ITERATOR: Spec = Spec {
    stem: "_$s7Combine22AsyncThrowingPublisherV8IteratorV",
    name: "AsyncThrowingPublisher.Iterator",
    params: 1,
    fields: |_| vec![l_native()],
    output: None,
    failure: None,
    make: None,
    abi_args: 2,
    ma: ma_async_throwing_iterator,
};
crate::combine_ma!(ma_async_throwing_iterator, ASYNC_THROWING_ITERATOR);

/// Fills an async stream from a publisher.
struct IntoStream {
    stream: u64,
    up: Upstream,
    throwing: bool,
}
unsafe impl Send for IntoStream {}
unsafe impl Sync for IntoStream {}
impl Subscriber for IntoStream {
    fn receive_subscription(&self, s: Arc<dyn Subscription>) {
        if self.up.set(s) {
            self.up.request(UNLIMITED);
        }
    }
    fn receive(&self, v: Val) -> Demand {
        // the stream takes the value's bytes (and with them its ownership)
        if super::super::concurrency::async_stream_push_bytes(self.stream, v.bytes()) {
            v.forget_contents();
        }
        0
    }
    fn receive_completion(&self, c: Completion) {
        self.up.clear();
        match c {
            Completion::Failure(e) if self.throwing => super::super::concurrency::async_stream_finish_throwing(self.stream, error_box(&e)),
            _ => super::super::concurrency::async_stream_finish(self.stream),
        }
    }
}
impl Drop for IntoStream {
    fn drop(&mut self) {
        heap::swift_release(self.stream);
    }
}

// values: self = &publisher, arg0 = Self
fn values_of(f: &mut abi::Frame, spec: &'static Spec) {
    let md = f.arg(0);
    let me = f.self_;
    super::ops::build(spec, &[md], f.indirect, |at| super::ops::put_copy(md, at(0), me));
}
extern "C" fn body_values(f: &mut abi::Frame) {
    values_of(f, &ASYNC_PUBLISHER)
}
crate::swift_entry!(obuntu_comb_values, body_values);
extern "C" fn body_values_throwing(f: &mut abi::Frame) {
    values_of(f, &ASYNC_THROWING_PUBLISHER)
}
crate::swift_entry!(obuntu_comb_values_throwing, body_values_throwing);
// AsyncPublisher(_ publisher): arg0 = &P (+1), arg1 = P
extern "C" fn body_async_publisher_init(f: &mut abi::Frame) {
    let (p, md) = (f.arg(0), f.arg(1));
    super::ops::build(&ASYNC_PUBLISHER, &[md], f.indirect, |at| {
        metadata::vwt_init_with_take(md, at(0), p);
    });
}
crate::swift_entry!(obuntu_comb_async_publisher_init, body_async_publisher_init);

// makeAsyncIterator(): self = &AsyncPublisher, arg0 = Self (AsyncPublisher<P>)
fn make_iterator(f: &mut abi::Frame, throwing: bool) {
    let self_md = f.arg(0);
    let p_md = rd64(generic::generic_args_ptr(self_md));
    let wt = publisher_wt(p_md);
    let field = f.self_ + super::super::gtype::field_offset(self_md, 0);
    let publisher = AnyPub::copy(p_md, field, wt);
    let stream = super::super::concurrency::async_stream_create(publisher.output());
    heap::swift_retain(stream);
    let sub = Arc::new(IntoStream { stream, up: Upstream::default(), throwing });
    publisher.subscribe(sub);
    let spec = if throwing { &ASYNC_THROWING_ITERATOR } else { &ASYNC_ITERATOR };
    super::ops::build(spec, &[p_md], f.indirect, |at| wr64(at(0), stream));
}
extern "C" fn body_make_iterator(f: &mut abi::Frame) {
    make_iterator(f, false)
}
crate::swift_entry!(obuntu_comb_make_iterator, body_make_iterator);
extern "C" fn body_make_iterator_throwing(f: &mut abi::Frame) {
    make_iterator(f, true)
}
crate::swift_entry!(obuntu_comb_make_iterator_throwing, body_make_iterator_throwing);

fn element_and_failure(ty: u64) -> (u64, u64) {
    let p = rd64(generic::generic_args_ptr(ty));
    let wt = publisher_wt(p);
    (output_of(p, wt), failure_of(p, wt))
}
extern "C" fn inst_async_seq<const THROWING: bool>(wt: u64, ty: u64, _: u64) {
    let (el, fail) = element_and_failure(ty);
    let p = rd64(generic::generic_args_ptr(ty));
    let spec = if THROWING { &ASYNC_THROWING_ITERATOR } else { &ASYNC_ITERATOR };
    let iter_md = metadata_for(spec, &[p]);
    let iter_cd = if THROWING { iterator_conformance::<true>() } else { iterator_conformance::<false>() };
    let iter_wt = conformance::swift_getWitnessTable(iter_cd, iter_md, 0);
    wr64(wt + 8, el);
    wr64(wt + 16, if THROWING { error_existential() } else { fail });
    wr64(wt + 24, iter_md);
    wr64(wt + 32, iter_wt);
    wr64(wt + 40, if THROWING { crate::entry_addr!(obuntu_comb_make_iterator_throwing) } else { crate::entry_addr!(obuntu_comb_make_iterator) });
}
extern "C" fn inst_async_iter<const THROWING: bool>(wt: u64, ty: u64, _: u64) {
    let (el, fail) = element_and_failure(ty);
    wr64(wt + 8, el);
    wr64(wt + 16, if THROWING { error_existential() } else { fail });
    wr64(wt + 24, if THROWING { conformance::swift_conformsToProtocol2(error_existential(), stdlib::proto_error()) } else { stdlib::never_error_wt() });
    wr64(wt + 32, super::super::concurrency::async_stream_iter_next_tu());
    wr64(wt + 40, super::super::concurrency::async_stream_iter_next_tu());
}
fn sequence_conformance<const THROWING: bool>() -> u64 {
    static C: [OnceLock<u64>; 2] = [OnceLock::new(), OnceLock::new()];
    *C[THROWING as usize].get_or_init(|| {
        let spec = if THROWING { &ASYNC_THROWING_PUBLISHER } else { &ASYNC_PUBLISHER };
        super::super::concurrency::make_generic_conformance_desc(super::super::concurrency::proto_async_sequence(), descriptor(spec), inst_async_seq::<THROWING>)
    })
}
fn iterator_conformance<const THROWING: bool>() -> u64 {
    static C: [OnceLock<u64>; 2] = [OnceLock::new(), OnceLock::new()];
    *C[THROWING as usize].get_or_init(|| {
        let spec = if THROWING { &ASYNC_THROWING_ITERATOR } else { &ASYNC_ITERATOR };
        super::super::concurrency::make_generic_conformance_desc(super::super::concurrency::proto_async_iterator(), descriptor(spec), inst_async_iter::<THROWING>)
    })
}

// ---------------------------------------------------------------- resolution

pub static SPECS: &[&Spec] = &[&ANY_SUBSCRIBER, &ASYNC_PUBLISHER, &ASYNC_THROWING_PUBLISHER, &ASYNC_ITERATOR, &ASYNC_THROWING_ITERATOR];

pub fn resolve(name: &str) -> Option<u64> {
    let _ = make_none;
    Some(match name {
        "_$s7Combine14AnyCancellableCN" => md_any_cancellable(),
        "_$s7Combine14AnyCancellableCMn" => desc_any_cancellable(),
        "_$s7Combine14AnyCancellableCMa" => ma_any_cancellable as *const () as u64,
        "_$s7Combine14AnyCancellableCAA0C0AAWP" => cancellable_wt(),
        "_$s7Combine14AnyCancellableCAA0C0AAMc" => rd64(cancellable_wt()),
        "_$s7Combine14AnyCancellableCSHAAMc" => {
            md_any_cancellable();
            rd64(hashable_wt())
        }
        "_$s7Combine14AnyCancellableCSQAAMc" => {
            md_any_cancellable();
            rd64(equatable_wt())
        }
        "_$s7Combine14AnyCancellableCyACyyccfc" | "_$s7Combine14AnyCancellableCyACyyccfC" => crate::entry_addr!(obuntu_comb_cancellable_init),
        "_$s7Combine14AnyCancellableCyACxcAA0C0RzlufC" | "_$s7Combine14AnyCancellableCyACxcAA0C0Rzlufc" => crate::entry_addr!(obuntu_comb_cancellable_init_c),
        "_$s7Combine14AnyCancellableC6cancelyyF" => crate::entry_addr!(obuntu_comb_cancel),
        "_$s7Combine14AnyCancellableC5store2inyShyACGz_tF" => crate::entry_addr!(obuntu_comb_store_set),
        "_$s7Combine11CancellablePAAE5store2inyShyAA03AnyB0CGz_tF" => crate::entry_addr!(obuntu_comb_proto_store_set),
        "_$s7Combine14AnyCancellableC5store2inyxz_tSmRzAC7ElementRtzlF" => crate::entry_addr!(obuntu_comb_store_collection),
        "_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE4sink12receiveValueAA14AnyCancellableCy6OutputQzc_tF" => crate::entry_addr!(obuntu_comb_sink_value),
        "_$s7Combine9PublisherPAAE4sink17receiveCompletion0D5ValueAA14AnyCancellableCyAA11SubscribersO0E0Oy_7FailureQzGc_y6OutputQzctF" => {
            crate::entry_addr!(obuntu_comb_sink)
        }
        "_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE6assign2to2onAA14AnyCancellableCs24ReferenceWritableKeyPathCyqd__6OutputQzG_qd__tlF" => {
            crate::entry_addr!(obuntu_comb_assign)
        }
        "_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE6assign2toyAA9PublishedVABVy6OutputQz_Gz_tF" => crate::entry_addr!(obuntu_comb_assign_published),
        "_$s7Combine11SubscribersO6DemandV9unlimitedAEvgZ" => crate::entry_addr!(obuntu_comb_demand_unlimited),
        "_$s7Combine11SubscribersO6DemandV4noneAEvgZ" => crate::entry_addr!(obuntu_comb_demand_none),
        "_$s7Combine11SubscribersO6DemandV3maxyAESiFZ" => crate::entry_addr!(obuntu_comb_demand_max),
        "_$s7Combine11SubscribersO6DemandV2eeoiySbAE_AEtFZ" => crate::entry_addr!(obuntu_comb_demand_eq),
        "_$s7Combine11SubscribersO6DemandV1poiyA2E_AEtFZ" => crate::entry_addr!(obuntu_comb_demand_add),
        "_$s7Combine17CombineIdentifierVACycfC" => crate::entry_addr!(obuntu_comb_new_id),
        "_$s7Combine06CustomA21IdentifierConvertibleP07combineC0AA0aC0VvgTj" => crate::entry_addr!(obuntu_comb_id_thunk),
        "_$s7Combine17CombineIdentifierVyACyXlcfC" => crate::entry_addr!(obuntu_comb_id_obj),
        "_$s7Combine06CustomA21IdentifierConvertiblePAARlzCrlE07combineC0AA0aC0Vvg" => crate::entry_addr!(obuntu_comb_id_self),
        "_$s7Combine13AnySubscriberVyxq_GAA0C0AAMc" => anysub_conformance(),
        "_$s7Combine16AnySubscriberBoxCMn" => desc_subscriber_box(),
        "_$s7Combine16AnySubscriberBoxCMa" => ma_subscriber_box as *const () as u64,
        "_$s7Combine16AnySubscriberBoxCyACyxGxcfC" => crate::entry_addr!(obuntu_comb_subscriber_box_init),
        "_$s7Combine17AnySubscriberBaseC7receive10completionyAA11SubscribersO10CompletionOy_q_G_tFTj" => crate::entry_addr!(obuntu_comb_box_receive_completion),
        "_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE6valuesAA05AsyncB0VyxGvg" => crate::entry_addr!(obuntu_comb_values),
        "_$s7Combine9PublisherPAAE6valuesAA013AsyncThrowingB0VyxGvg" => crate::entry_addr!(obuntu_comb_values_throwing),
        "_$s7Combine14AsyncPublisherVyACyxGxcfC" => crate::entry_addr!(obuntu_comb_async_publisher_init),
        "_$s7Combine14AsyncPublisherV04makeB8IteratorAC0E0Vyx_GyF" => crate::entry_addr!(obuntu_comb_make_iterator),
        "_$s7Combine22AsyncThrowingPublisherV04makeB8IteratorAC0F0Vyx_GyF" => crate::entry_addr!(obuntu_comb_make_iterator_throwing),
        "_$s7Combine14AsyncPublisherVyxGSciAAMc" => sequence_conformance::<false>(),
        "_$s7Combine22AsyncThrowingPublisherVyxGSciAAMc" => sequence_conformance::<true>(),
        "_$s7Combine14AsyncPublisherV8IteratorVyx_GScIAAMc" => iterator_conformance::<false>(),
        "_$s7Combine22AsyncThrowingPublisherV8IteratorVyx_GScIAAMc" => iterator_conformance::<true>(),
        "_$s7Combine14AsyncPublisherV8IteratorV4next6OutputQzSgyYaF"
        | "_$s7Combine22AsyncThrowingPublisherV8IteratorV4next6OutputQzSgyYaKF" => super::super::concurrency::async_stream_iter_next_entry(),
        "_$s7Combine14AsyncPublisherV8IteratorV4next6OutputQzSgyYaFTu"
        | "_$s7Combine22AsyncThrowingPublisherV8IteratorV4next6OutputQzSgyYaKFTu" => super::super::concurrency::async_stream_iter_next_tu(),
        _ => return None,
    })
}
extern "C" fn ma_any_cancellable(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: md_any_cancellable(), state: metadata::STATE_COMPLETE }
}
