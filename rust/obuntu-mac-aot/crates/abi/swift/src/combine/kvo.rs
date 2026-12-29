//! Key-value observing through key paths: `NSObject.publisher(for:options:)` and
//! `observe(_:options:changeHandler:)`.
//!
//! Both observe the key path's Objective-C name with an observer object made here. Values are
//! read through the key path, so they have the property's Swift type; the old value of a
//! change is read when the observer is told a change is coming.

use super::core::*;
use super::sources::message;
use super::types::*;
use crate::metadata::{self, MetadataResponse};
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use crate::{gtype, keypath};
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_objc::runtime::{class_addMethod, objc_allocateClassPair, objc_registerClassPair};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock};

/// `NSKeyValueObservingOptions`.
const NEW: u64 = 1;
const OLD: u64 = 2;
const INITIAL: u64 = 4;
const PRIOR: u64 = 8;

type Handler = Arc<dyn Fn(bool) + Send + Sync>;

/// What each observer object calls; the argument says whether the change is still to come.
fn handlers() -> &'static Mutex<HashMap<u64, Handler>> {
    static H: OnceLock<Mutex<HashMap<u64, Handler>>> = OnceLock::new();
    H.get_or_init(|| Mutex::new(HashMap::new()))
}

extern "C" fn observe_value(this: u64, _sel: u64, _path: u64, _object: u64, change: u64, _context: u64) {
    let handler = lock(handlers()).get(&this).cloned();
    if let Some(h) = handler {
        let key = nsstring_from_str("notificationIsPrior") as u64;
        let prior = change != 0 && message(change, "objectForKey:", [key, 0, 0, 0]) != 0;
        release(key);
        h(prior);
    }
}
fn observer_class() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        let c = objc_allocateClassPair(obuntu_abi_objc::runtime::ns_object_class(), c"_OBKeyPathObserver".as_ptr(), 0);
        let selector = intern_sel("observeValueForKeyPath:ofObject:change:context:");
        class_addMethod(c, selector, observe_value as *const c_void, c"v@:@@@^v".as_ptr());
        objc_registerClassPair(c);
        c as u64
    })
}

/// An observation of `key` of an object, ended when this is dropped.
struct Observation {
    /// The object and the observer (one reference each).
    object: Val,
    observer: u64,
    key: String,
}
impl Observation {
    /// Starts observing `object` (which is kept) through key path `kp`.
    fn start(object: u64, kp: u64, options: u64, handler: Handler) -> Observation {
        let Some(key) = keypath::kvc_string(kp) else {
            fatal("a key path to a property without an Objective-C name cannot be observed");
        };
        let observer = message(message(observer_class(), "alloc", [0; 4]), "init", [0; 4]);
        lock(handlers()).insert(observer, handler);
        let holder = [object];
        let o = Observation { object: Val::copy(l_object(), holder.as_ptr() as u64), observer, key };
        o.with_key("addObserver:forKeyPath:options:context:", options);
        o
    }
    fn with_key(&self, selector: &str, options: u64) {
        let key = nsstring_from_str(&self.key) as u64;
        message(rd64(self.object.p()), selector, [self.observer, key, options, 0]);
        release(key);
    }
}
impl Drop for Observation {
    fn drop(&mut self) {
        self.with_key("removeObserver:forKeyPath:", 0);
        lock(handlers()).remove(&self.observer);
        release(self.observer);
    }
}

/// The value at key path `kp` of `object`.
fn value_at(object: u64, kp: u64) -> Val {
    let root = [object];
    Val::make(keypath::value_type(kp), |p| keypath::get(p, root.as_ptr() as u64, kp))
}

// ---------------------------------------------------------------- KeyValueObservingPublisher

/// `KeyValueObservingPublisher<Subject, Value> { object, keyPath, options }`.
pub static KVO: Spec = Spec {
    stem: "_$sSo8NSObjectC10FoundationE26KeyValueObservingPublisherV",
    name: "NSObject.KeyValueObservingPublisher",
    params: 2,
    fields: |_| vec![l_object(), l_object(), l_int()],
    output: Some(|a| a[1]),
    failure: Some(|_| never()),
    make: Some(|i| {
        Arc::new(KvoPub { object: i.val(0, l_object()), key_path: i.val(1, l_object()), options: i.int(2) as u64 })
    }),
    ma: publisher_accessor,
};
combine_accessor!(publisher_accessor, KVO);
pub static SPECS: &[&Spec] = &[&KVO];

struct KvoPub {
    object: Val,
    key_path: Val,
    options: u64,
}
struct KvoSub {
    down: Arc<dyn Subscriber>,
    object: Val,
    key_path: Val,
    /// The demand, and whether the initial value still has to go out.
    state: Mutex<(Demand, bool)>,
    observation: Mutex<Option<Observation>>,
    cancelled: std::sync::atomic::AtomicBool,
}
impl KvoSub {
    fn send_current(&self) {
        {
            let mut st = lock(&self.state);
            if st.0 == 0 || self.cancelled.load(std::sync::atomic::Ordering::Acquire) {
                return;
            }
            st.0 = sub1(st.0);
        }
        let more = self.down.receive(value_at(rd64(self.object.p()), rd64(self.key_path.p())));
        let mut st = lock(&self.state);
        st.0 = add(st.0, more);
    }
}
impl Subscription for KvoSub {
    fn request(&self, d: Demand) {
        let initial = {
            let mut st = lock(&self.state);
            st.0 = add(st.0, d);
            st.0 > 0 && std::mem::take(&mut st.1)
        };
        if initial {
            self.send_current();
        }
    }
    fn cancel(&self) {
        self.cancelled.store(true, std::sync::atomic::Ordering::Release);
        let observation = lock(&self.observation).take();
        drop(observation);
    }
}
impl Pub for KvoPub {
    fn subscribe(&self, s: Arc<dyn Subscriber>) {
        let sub = Arc::new(KvoSub {
            down: s.clone(),
            object: self.object.clone(),
            key_path: self.key_path.clone(),
            state: Mutex::new((0, self.options & INITIAL != 0)),
            observation: Mutex::new(None),
            cancelled: Default::default(),
        });
        s.receive_subscription(sub.clone());
        let target = Arc::downgrade(&sub);
        let wants_prior = self.options & PRIOR != 0;
        let handler: Handler = Arc::new(move |prior| {
            if let Some(sub) = target.upgrade().filter(|_| !prior || wants_prior) {
                sub.send_current();
            }
        });
        let observation = Observation::start(rd64(self.object.p()), rd64(self.key_path.p()), self.options & !INITIAL, handler);
        *lock(&sub.observation) = Some(observation);
        if sub.cancelled.load(std::sync::atomic::Ordering::Acquire) {
            sub.cancel();
        }
    }
}
// publisher(for:options:): self = the object (`Self: NSObject` is a class), arg0 = key path,
// arg1 = options; the types are the key path's
extern "C" fn body_publisher(f: &mut SwiftFrame) {
    make_publisher(f, f.arg(1));
}
crate::swift_entry!(obuntu_aot_comb_kvo_publisher, body_publisher);
// publisher(for:): the options default to `[.initial, .new]`
extern "C" fn body_publisher_default(f: &mut SwiftFrame) {
    make_publisher(f, INITIAL | NEW);
}
crate::swift_entry!(obuntu_aot_comb_kvo_publisher_default, body_publisher_default);
fn make_publisher(f: &mut SwiftFrame, options: u64) {
    let kp = f.arg(0);
    build(&KVO, &[keypath::root_type(kp), keypath::value_type(kp)], f.indirect, |at| {
        wr64(at(0), retain(f.self_));
        wr64(at(1), retain(kp));
        wr64(at(2), options);
    });
}

// ---------------------------------------------------------------- observe(_:options:changeHandler:)

/// `NSKeyValueObservation`: observes until it is invalidated or goes away.
fn observation_class() -> &'static BoxClass<Mutex<Option<Observation>>> {
    static C: OnceLock<BoxClass<Mutex<Option<Observation>>>> = OnceLock::new();
    C.get_or_init(|| {
        let c = BoxClass::new("NSKeyValueObservation");
        metadata::register_mangled_type("10Foundation21NSKeyValueObservationC", c.md as *const c_void);
        c
    })
}
extern "C" fn observation_accessor(_request: usize) -> MetadataResponse {
    MetadataResponse { value: observation_class().md as *const c_void, state: 0 }
}

/// `NSKeyValueObservedChange<Value> { kind, newValue: Value?, oldValue: Value?, isPrior }`.
static CHANGE: Spec = Spec {
    stem: "_$s10Foundation24NSKeyValueObservedChangeV",
    name: "NSKeyValueObservedChange",
    params: 1,
    fields: |a| vec![l_int(), optional_of(a[0]), optional_of(a[0]), l_bool()],
    output: None,
    failure: None,
    make: None,
    ma: change_accessor,
};
combine_accessor!(change_accessor, CHANGE);
/// `NSKeyValueChangeSetting`.
const SETTING: u64 = 1;

fn put_optional(value: u64, at: u64, v: Option<Val>) {
    let none = v.is_none();
    if let Some(v) = v {
        v.move_into(at);
    }
    store_nil(value, at, none);
}

// observe(_:options:changeHandler:): self = &object, arg0 = key path, arg1 = options,
// arg2/3 = (Self, NSKeyValueObservedChange<Value>) -> Void; returns the observation
extern "C" fn body_observe(f: &mut SwiftFrame) {
    let (object, options) = (rd64(f.self_), f.arg(1));
    let kp = [f.arg(0)];
    let key_path = Val::copy(l_object(), kp.as_ptr() as u64);
    let handler = Closure::borrowed(f.arg(2), f.arg(3));
    let value = keypath::value_type(kp[0]);
    // The value before the change in progress.
    let old: Mutex<Option<Val>> = Mutex::new(None);
    let notify: Handler = Arc::new(move |prior| {
        let kp = rd64(key_path.p());
        if prior && options & OLD != 0 {
            *lock(&old) = Some(value_at(object, kp));
        }
        if prior && options & PRIOR == 0 {
            return;
        }
        let new = (!prior && options & NEW != 0).then(|| value_at(object, kp));
        let before = if prior { lock(&old).clone() } else { lock(&old).take() };
        let change = Val::make(metadata_for(&CHANGE, &[value]), |p| {
            let at = |i| p + gtype::field_offset(metadata_for(&CHANGE, &[value]), i);
            wr64(at(0), SETTING);
            put_optional(value, at(1), new);
            put_optional(value, at(2), before);
            wr8(at(3), prior as u8);
        });
        let root = [object];
        let _ = handler.call(&[root.as_ptr() as u64, change.p()], 0);
    });
    // Being told beforehand is how the old value is known.
    let asked = options | if options & OLD != 0 { PRIOR } else { 0 };
    let observation = Observation::start(object, kp[0], asked, notify);
    f.ret1(observation_class().make(Mutex::new(Some(observation))));
}
crate::swift_entry!(obuntu_aot_comb_kvo_observe, body_observe);
// NSKeyValueObservation.invalidate(): self = the observation
extern "C" fn body_invalidate(f: &mut SwiftFrame) {
    if let Some(o) = observation_class().get(f.self_) {
        let observation = lock(o).take();
        drop(observation);
    }
}
crate::swift_entry!(obuntu_aot_comb_kvo_invalidate, body_invalidate);
// NSKeyValueObservedChange.newValue / oldValue: self = &change, arg0 = Value.Type (or Change<Value>.Type)
extern "C" fn body_change_value<const FIELD: usize>(f: &mut SwiftFrame) {
    let ty = f.arg(0);
    let (change_ty, val_ty) = if metadata::swift_getTypeContextDescriptor(ty as *const c_void) as u64 == descriptor(&CHANGE) {
        (ty, generic_arg(ty, 0))
    } else {
        (metadata_for(&CHANGE, &[ty]), ty)
    };
    init_copy(optional_of(val_ty), f.indirect, f.self_ + gtype::field_offset(change_ty, FIELD));
}
crate::swift_entry!(obuntu_aot_comb_kvo_new_value, body_change_value::<1>);
crate::swift_entry!(obuntu_aot_comb_kvo_old_value, body_change_value::<2>);

// willChangeValue(for:) / didChangeValue(for:): self = &object, arg0 = owned key path
extern "C" fn body_kvo_change<const DID: bool>(f: &mut SwiftFrame) {
    let object = rd64(f.self_);
    let kp = f.arg(0);
    if object >= 0x1000 && kp >= 0x1000 {
        if let Some(key) = keypath::kvc_string(kp) {
            let ns_key = nsstring_from_str(&key) as u64;
            let sel = if DID { "didChangeValueForKey:" } else { "willChangeValueForKey:" };
            message(object, sel, [ns_key, 0, 0, 0]);
            release(ns_key);
        }
    }
    if kp >= 0x1000 {
        release(kp);
    }
}
crate::swift_entry!(obuntu_aot_comb_kvo_will_change, body_kvo_change::<false>);
crate::swift_entry!(obuntu_aot_comb_kvo_did_change, body_kvo_change::<true>);

static NSOBJECT_KVCO_WP: [usize; 1] = [0];

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let publisher = crate::swift_entry_addr!(obuntu_aot_comb_kvo_publisher);
    syms.extend([
        (
            "_$s10Foundation27_KeyValueCodingAndObservingPAAE010willChangeC03forys0B4PathCyxqd__Gn_tlF",
            crate::swift_entry_addr!(obuntu_aot_comb_kvo_will_change),
        ),
        (
            "_$s10Foundation27_KeyValueCodingAndObservingPAAE09didChangeC03forys0B4PathCyxqd__Gn_tlF",
            crate::swift_entry_addr!(obuntu_aot_comb_kvo_did_change),
        ),
        (
            "_$sSo8NSObjectC10Foundation27_KeyValueCodingAndObservingACWP",
            NSOBJECT_KVCO_WP.as_ptr() as usize,
        ),
        (
            "_$s10Foundation37_KeyValueCodingAndObservingPublishingPAASo8NSObjectCRbzrlE9publisher3for7optionsAeAE0bcF9PublisherVy_xqd__Gs0B4PathCyxqd__G_So05NSKeycF7OptionsVtlF",
            publisher,
        ),
        (
            "_$s10Foundation37_KeyValueCodingAndObservingPublishingPAASo8NSObjectCRbzrlE9publisher3forAeAE0bcF9PublisherVy_xqd__Gs0B4PathCyxqd__G_tlF",
            crate::swift_entry_addr!(obuntu_aot_comb_kvo_publisher_default),
        ),
        (
            "_$s10Foundation27_KeyValueCodingAndObservingPAAE7observe_7options13changeHandlerAA05NSKeyC11ObservationCs0B4PathCyxqd__G_So0kcF7OptionsVyx_AA0kC14ObservedChangeVyqd__GtctlF",
            crate::swift_entry_addr!(obuntu_aot_comb_kvo_observe),
        ),
        ("_$s10Foundation21NSKeyValueObservationCMa", observation_accessor as *const () as usize),
        ("_$s10Foundation21NSKeyValueObservationCMn", descriptor_of(observation_class().md) as usize),
        ("_$s10Foundation21NSKeyValueObservationCN", observation_class().md as usize),
        ("_$s10Foundation21NSKeyValueObservationC10invalidateyyF", crate::swift_entry_addr!(obuntu_aot_comb_kvo_invalidate)),
        ("_$s10Foundation21NSKeyValueObservationC10invalidateyyFTj", crate::swift_entry_addr!(obuntu_aot_comb_kvo_invalidate)),
        ("_$s10Foundation24NSKeyValueObservedChangeVMa", change_accessor as *const () as usize),
        ("_$s10Foundation24NSKeyValueObservedChangeVMn", descriptor(&CHANGE) as usize),
        ("_$s10Foundation24NSKeyValueObservedChangeV03newC0xSgvg", crate::swift_entry_addr!(obuntu_aot_comb_kvo_new_value)),
        ("_$s10Foundation24NSKeyValueObservedChangeV03oldC0xSgvg", crate::swift_entry_addr!(obuntu_aot_comb_kvo_old_value)),
    ]);
}
