//! `@Published` and `ObservableObject`.
//!
//! `Published<Value>` is one reference to its storage: a subject core with the value, and the
//! `ObservableObjectPublisher` of the object it belongs to, which `objectWillChange` installs
//! in every `@Published` property of the object. Changing a property tells the object's
//! publisher, then the property's own subscribers, and only then stores the new value.

use super::classes::{new_observable_publisher, send_change};
use super::core::*;
use super::subject::{Core, CorePub};
use super::types::*;
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use crate::type_names::{parse_type_name, TypeNode};
use crate::{heap, keypath};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

struct Storage {
    core: Arc<Core>,
    value_type: u64,
    /// The object's publisher (+1), once it has one.
    will_change: Mutex<Option<u64>>,
}
impl Drop for Storage {
    fn drop(&mut self) {
        if let Some(p) = lock(&self.will_change).take() {
            release(p);
        }
    }
}
impl Storage {
    /// Changes the value the way assigning the property does.
    fn assign(&self, v: Val) {
        let publisher = lock(&self.will_change).map(retain);
        if let Some(p) = publisher {
            send_change(p);
            release(p);
        }
        self.core.publish(v.clone());
        self.core.set_current(v);
        notify_change_observer();
    }
    fn value(&self) -> Val {
        self.core.current().unwrap_or_else(|| fatal("a @Published property has no value"))
    }
}

fn storage_class() -> &'static BoxClass<Storage> {
    static C: OnceLock<BoxClass<Storage>> = OnceLock::new();
    C.get_or_init(|| BoxClass::new("_PublishedStorage"))
}
/// The storage a `Published` or `Published.Publisher` value at `p` refers to.
fn storage<'a>(p: u64) -> &'a Storage {
    storage_class().get(rd64(p)).unwrap_or_else(|| fatal("a @Published property was used before it was initialized"))
}

static CHANGE_OBSERVER: AtomicUsize = AtomicUsize::new(0);

/// Registers a function called after any `@Published` property changes (UI frameworks
/// re-evaluate views that read observable objects).
pub fn set_published_change_observer(observer: fn()) {
    CHANGE_OBSERVER.store(observer as usize, Ordering::Release);
}
/// Calls that function: something an interface may show has changed.
pub fn notify_change_observer() {
    let f = CHANGE_OBSERVER.load(Ordering::Acquire);
    if f != 0 {
        unsafe { std::mem::transmute::<usize, fn()>(f)() };
    }
}

pub static PUBLISHED: Spec = Spec {
    stem: "_$s7Combine9PublishedV",
    name: "Published",
    params: 1,
    fields: |_| vec![l_object()],
    output: None,
    failure: None,
    make: None,
    ma: published_accessor,
};
combine_accessor!(published_accessor, PUBLISHED);
pub static PUBLISHED_PUBLISHER: Spec = Spec {
    stem: "_$s7Combine9PublishedV9PublisherV",
    name: "Published.Publisher",
    params: 1,
    fields: |_| vec![l_object()],
    output: Some(|a| a[0]),
    failure: Some(|_| never()),
    make: Some(|i| Arc::new(CorePub(storage(i.field(0)).core.clone()))),
    ma: publisher_accessor,
};
combine_accessor!(publisher_accessor, PUBLISHED_PUBLISHER);
pub static SPECS: &[&Spec] = &[&PUBLISHED, &PUBLISHED_PUBLISHER];

// Published(initialValue:) / Published(wrappedValue:): arg0 = &value (+1), arg1 = Value
extern "C" fn body_init(f: &mut SwiftFrame) {
    let value_type = f.arg(1);
    let core = Core::new(Some(Val::take(value_type, f.arg(0))));
    wr64(f.indirect, storage_class().make(Storage { core, value_type, will_change: Mutex::new(None) }));
}
crate::swift_entry!(obuntu_aot_comb_published_init, body_init);

/// Runs `use_` with the storage of the property whose storage key path is `kp`.
fn with_storage<R>(object: u64, kp: u64, use_: impl FnOnce(&Storage) -> R) -> R {
    let root = [object];
    let published = Val::make(keypath::value_type(kp), |p| keypath::get(p, root.as_ptr() as u64, kp));
    use_(storage(published.p()))
}
// static subscript(_enclosingInstance:wrapped:storage:): the object and key paths carry the
// types, so none are passed.
// get: out = indirect, arg0 = object, arg1 = wrapped key path, arg2 = storage key path
extern "C" fn body_get(f: &mut SwiftFrame) {
    with_storage(f.arg(0), f.arg(2), Storage::value).move_into(f.indirect);
}
crate::swift_entry!(obuntu_aot_comb_published_get, body_get);
// set: arg0 = &new (+1), arg1 = object, arg2 = wrapped, arg3 = storage
extern "C" fn body_set(f: &mut SwiftFrame) {
    with_storage(f.arg(1), f.arg(3), |s| s.assign(Val::take(s.value_type, f.arg(0))));
}
crate::swift_entry!(obuntu_aot_comb_published_set, body_set);

/// A property being modified in place: its storage (+1) and the value handed out.
struct Modification {
    storage: u64,
    value: Val,
}
// modify: arg0 = coroutine buffer, arg1 = object, arg2 = wrapped, arg3 = storage
extern "C" fn body_modify(f: &mut SwiftFrame) {
    let root = [f.arg(1)];
    let published = Val::make(keypath::value_type(f.arg(3)), |p| keypath::get(p, root.as_ptr() as u64, f.arg(3)));
    let m = Box::new(Modification { storage: retain(rd64(published.p())), value: storage(published.p()).value() });
    let address = m.value.p();
    wr64(f.arg(0), Box::into_raw(m) as u64);
    f.ret2(modify_resume as *const () as u64, address);
}
crate::swift_entry!(obuntu_aot_comb_published_modify, body_modify);
extern "C" fn modify_resume(buffer: u64, _abort: u64) {
    let m = unsafe { Box::from_raw(rd64(buffer) as *mut Modification) };
    let holder = [m.storage];
    storage(holder.as_ptr() as u64).assign(m.value);
    release(m.storage);
}

// projectedValue get: self = &Published, arg0 = Published<Value>; out = &Published.Publisher
extern "C" fn body_projected_get(f: &mut SwiftFrame) {
    storage(f.self_);
    wr64(f.indirect, retain(rd64(f.self_)));
}
crate::swift_entry!(obuntu_aot_comb_published_projected, body_projected_get);
// projectedValue set: arg0 = &publisher (+1), self = &Published
extern "C" fn body_projected_set(f: &mut SwiftFrame) {
    let old = rd64(f.self_);
    wr64(f.self_, rd64(f.arg(0)));
    release(old);
}
crate::swift_entry!(obuntu_aot_comb_published_projected_set, body_projected_set);

/// `assign(to: &$property)`: gives the property a value through its publisher.
pub fn assign_through_publisher(publisher: &Val, v: Val) {
    storage(publisher.p()).assign(v);
}

// ---------------------------------------------------------------- ObservableObject

/// Addresses of the `@Published` properties of `object`, from its class's (and superclasses')
/// field descriptors.
fn published_properties(object: u64) -> Vec<u64> {
    let mut found = Vec::new();
    let mut class = crate::concurrency::swift_getObjectType(object as *const c_void) as u64;
    while class >= 0x1000 && rd64(class + 0x20) & 3 != 0 {
        let desc = descriptor_of(class);
        if desc == 0 || rd32(desc) & 0x1f != 16 {
            break;
        }
        let (fields, first_offset) = (rel(desc + 16), rd32(desc + 40) as u64);
        if fields != 0 && first_offset != 0 {
            // A resilient superclass makes the vector's position relative.
            let base = if rd32(desc) & 1 << 29 != 0 {
                crate::generic_class::immediate_members_offset(desc as usize) as u64
            } else {
                0
            };
            let (record_size, count) = ((rd32(fields + 8) >> 16) as u64, rd32(fields + 12) as u64);
            for i in 0..count {
                if is_published(rel(fields + 16 + i * record_size + 4)) {
                    found.push(object + rd64(class + base + 8 * (first_offset + i)));
                }
            }
        }
        class = rd64(class + 8);
    }
    found
}
/// Whether the mangled type name at `name` is a `Published<...>`.
fn is_published(name: u64) -> bool {
    if name == 0 {
        return false;
    }
    let len = crate::type_names::mangled_name_len(name as *const u8);
    let text = unsafe { std::slice::from_raw_parts(name as *const u8, len) };
    let Some(TypeNode::Bound { base, .. }) = parse_type_name(text, name as usize) else { return false };
    match *base {
        TypeNode::Symbolic(d) => d as u64 == descriptor(&PUBLISHED),
        ref named => crate::type_names::nominal_key(named).as_deref() == Some("7Combine9PublishedV"),
    }
}

/// Publishers of objects without `@Published` properties: a weak reference to the object,
/// and its publisher (+1).
type Unpublished = HashMap<u64, (WeakReference, u64)>;
/// A weak reference at a fixed address, as the runtime needs it.
struct WeakReference(Box<*mut c_void>);
unsafe impl Send for WeakReference {}
fn unpublished() -> &'static Mutex<Unpublished> {
    static M: OnceLock<Mutex<Unpublished>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}
fn publisher_of_unpublished(object: u64) -> u64 {
    let mut m = lock(unpublished());
    // Objects that went away take their publishers with them (and an address may be reused).
    m.retain(|_, (weak, publisher)| {
        let live = heap::swift_weakLoadStrong(&mut *weak.0) as u64;
        if live != 0 {
            release(live);
        } else {
            heap::swift_weakDestroy(&mut *weak.0);
            release(*publisher);
        }
        live != 0
    });
    m.entry(object).or_insert_with(|| {
        let mut weak = WeakReference(Box::new(std::ptr::null_mut()));
        heap::swift_weakInit(&mut *weak.0, object as *mut _);
        (weak, new_observable_publisher())
    }).1
}

/// The `objectWillChange` publisher of `object` (not retained for the caller).
fn will_change_publisher(object: u64) -> u64 {
    let properties = published_properties(object);
    if properties.is_empty() {
        return publisher_of_unpublished(object);
    }
    let installed = properties.iter().find_map(|&p| *lock(&storage(p).will_change));
    let publisher = installed.map(retain).unwrap_or_else(new_observable_publisher);
    for p in properties {
        lock(&storage(p).will_change).get_or_insert_with(|| retain(publisher));
    }
    // The properties hold it now.
    release(publisher);
    publisher
}
// ObservableObject.objectWillChange (default): self = the object (class-bound); returns +1
extern "C" fn body_will_change(f: &mut SwiftFrame) {
    f.ret1(retain(will_change_publisher(f.self_)));
}
crate::swift_entry!(obuntu_aot_comb_object_will_change, body_will_change);

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    macro_rules! subscript {
        ($suffix:literal) => {
            concat!("_$s7Combine9PublishedV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAHyqd__ACyxGGtcRld__Clui", $suffix, "Z")
        };
    }
    syms.extend([
        ("_$s7Combine9PublishedV12initialValueACyxGx_tcfC", crate::swift_entry_addr!(obuntu_aot_comb_published_init)),
        ("_$s7Combine9PublishedV12wrappedValueACyxGx_tcfC", crate::swift_entry_addr!(obuntu_aot_comb_published_init)),
        ("_$s7Combine9PublishedV14projectedValueAC9PublisherVyx_Gvg", crate::swift_entry_addr!(obuntu_aot_comb_published_projected)),
        ("_$s7Combine9PublishedV14projectedValueAC9PublisherVyx_Gvs", crate::swift_entry_addr!(obuntu_aot_comb_published_projected_set)),
        (subscript!("g"), crate::swift_entry_addr!(obuntu_aot_comb_published_get)),
        (subscript!("s"), crate::swift_entry_addr!(obuntu_aot_comb_published_set)),
        (subscript!("M"), crate::swift_entry_addr!(obuntu_aot_comb_published_modify)),
        (
            "_$s7Combine16ObservableObjectPA2A0bC9PublisherC0c10WillChangeD0RtzrlE06objecteF0AEvg",
            crate::swift_entry_addr!(obuntu_aot_comb_object_will_change),
        ),
    ]);
}
