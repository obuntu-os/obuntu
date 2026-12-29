//! View state: `@State`, `Binding`, and the storage that keeps state alive between
//! evaluations of a view's `body`.
//!
//! `State<Value>` is frozen as `{ _value: Value; _location: AnyLocation<Value>? }` and
//! `Binding<Value>` as `{ transaction: Transaction; location: AnyLocation<Value>; _value:
//! Value }`. Before a view's `body` runs, every `State` property of the view value is
//! linked to a location owned by the hosting view and keyed by the view's position in the
//! tree, so the value survives the view struct being rebuilt. Writes through a location
//! mark the hosting view for re-evaluation.

use crate::boxes::{get, new_box, retain};
use crate::swift::{Closure, Value};
use crate::types::{arg, define, generic, object_t, type_of, Layout};
use obuntu_abi_swift::swiftcc::SwiftFrame;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

pub const STATE: &str = "7SwiftUI5StateV";
pub const BINDING: &str = "7SwiftUI7BindingV";

pub const LAZY_STATE: &str = "7SwiftUI9LazyStateV";
const LAZY_STATE_STORAGE: &str = "7SwiftUI9LazyStateV7StorageO";
pub const FOCUS_STATE: &str = "7SwiftUI10FocusStateV";
pub const APP_STORAGE: &str = "7SwiftUI10AppStorageV";
pub const BINDABLE: &str = "7SwiftUI8BindableV";
const FOCUS_BINDING: &str = "7SwiftUI10FocusStateV7BindingV";
pub const AX_FOCUS_STATE: &str = "7SwiftUI23AccessibilityFocusStateV";
const AX_FOCUS_BINDING: &str = "7SwiftUI23AccessibilityFocusStateV7BindingV";
pub const SCALED_METRIC: &str = "7SwiftUI12ScaledMetricV";
pub const GESTURE_STATE: &str = "7SwiftUI12GestureStateV";

pub fn define_types() {
    define(STATE, "State", Layout::Generic(1, |a| vec![a[0], object_t()]));
    define(LAZY_STATE_STORAGE, "Storage", Layout::GenericEnum(1, |a| vec![a[0], crate::types::closure_t()], 0));
    define(LAZY_STATE, "LazyState", Layout::Generic(1, |a| vec![generic(LAZY_STATE_STORAGE, a), object_t()]));
    define(APP_STORAGE, "AppStorage", Layout::Generic(1, |_| vec![object_t()]));
    define(BINDABLE, "Bindable", Layout::Generic(1, |a| vec![a[0]]));
    // `FocusState<Value>`: `{ value: Value; location: AnyLocation<Value>?; resetValue: Value }`.
    // `FocusState<Value>.Binding`: wraps `Binding<Value>` (`{ transaction, location, _value }`).
    define(FOCUS_STATE, "FocusState", Layout::Generic(1, |a| vec![a[0], object_t(), a[0]]));
    define(FOCUS_BINDING, "Binding", Layout::Generic(1, |a| vec![generic(BINDING, a)]));
    define(AX_FOCUS_STATE, "AccessibilityFocusState", Layout::Generic(1, |a| vec![a[0], object_t(), a[0]]));
    define(AX_FOCUS_BINDING, "Binding", Layout::Generic(1, |a| vec![generic(BINDING, a)]));
    define(SCALED_METRIC, "ScaledMetric", Layout::Generic(1, |a| vec![a[0]]));
    define(GESTURE_STATE, "GestureState", Layout::Generic(1, |a| vec![a[0], object_t(), crate::types::closure_t()]));
    define("7SwiftUI012GestureStateC0V", "GestureStateGesture", Layout::Generic(2, |a| vec![a[0], a[1]]));
    define("7SwiftUI9LazyStateV7StorageO", "Storage", Layout::GenericEnum(1, |a| vec![a[0], crate::types::closure_t()], 0));
    define(BINDING, "Binding", Layout::Generic(1, |a| vec![object_t(), object_t(), a[0]]));
}

#[derive(Clone, Copy)]
pub enum AppStorageKind {
    Bool,
    Int,
    Double,
    String,
    OptString,
    OptDouble,
    OptData,
    RawInt(usize),
    RawString(usize),
}

/// Where a `State` or `Binding` reads and writes its value.
pub enum Location {
    /// Storage owned by a hosting view.
    Stored { value: RefCell<Value>, host: u64 },
    /// `@AppStorage`: backed by `NSUserDefaults`.
    AppStorage { key: String, defaults: usize, default_val: RefCell<Value>, kind: AppStorageKind },
    /// `Binding(get:set:)`.
    Computed { get: Closure, set: Closure, value_type: usize },
    /// `Binding.constant(_:)`.
    Constant(Value),
    /// `$model.property`: a property of a reference-type model, through a key path.
    ObjectMember { object: usize, keypath: usize, value_type: usize },
    /// `$binding.property`: part of another location's value, through a key path.
    Member { parent: usize, parent_type: usize, keypath: usize, value_type: usize },
}

impl Drop for Location {
    fn drop(&mut self) {
        match self {
            Location::AppStorage { defaults, .. } => {
                if *defaults != 0 {
                    obuntu_abi_objc::runtime::objc_release(*defaults as *mut c_void);
                }
            }
            Location::ObjectMember { object, keypath, .. } => {
                crate::swift::release_object(*object);
                crate::swift::release_object(*keypath);
            }
            Location::Member { parent, keypath, .. } => {
                crate::swift::release_object(*parent);
                crate::swift::release_object(*keypath);
            }
            _ => {}
        }
    }
}

/// Reads through key path `kp` from the root at `root` into `dst`. A key path the runtime
/// cannot follow leaves a zeroed value and says so in the trace.
fn keypath_read(kp: usize, root: usize, root_is_object: bool, dst: usize, value_type: usize) {
    if !obuntu_abi_swift::keypath::read(kp, root, root_is_object, dst, value_type) {
        if crate::trace() {
            eprintln!("[swiftui] key path {kp:#x} could not be read");
        }
        let size = obuntu_abi_swift::metadata::metadata_size(value_type as *const c_void);
        unsafe { std::ptr::write_bytes(dst as *mut u8, 0, size) };
    }
}

/// Monotonic generation bumped by every state write; hosting views re-evaluate when it
/// moves past what they last drew.
static GENERATION: AtomicU64 = AtomicU64::new(1);

fn dirty_hosts() -> &'static Mutex<Vec<u64>> {
    static V: OnceLock<Mutex<Vec<u64>>> = OnceLock::new();
    V.get_or_init(|| Mutex::new(Vec::new()))
}

/// Marks a hosting view as needing a new evaluation.
pub fn invalidate(host: u64) {
    GENERATION.fetch_add(1, Ordering::AcqRel);
    let mut d = dirty_hosts().lock().unwrap();
    if !d.contains(&host) {
        d.push(host);
    }
    crate::host::schedule_update(host);
}

/// Takes the set of hosting views invalidated since the last call.
pub fn take_dirty() -> Vec<u64> {
    std::mem::take(&mut *dirty_hosts().lock().unwrap())
}

impl Location {
    /// Copies the current value into uninitialized `dst`.
    pub fn read(&self, dst: usize) {
        match self {
            Location::Stored { value, .. } => value.borrow().copy_to(dst),
            Location::AppStorage { key, defaults, default_val, kind } => {
                app_storage_read(key, *defaults, &default_val.borrow(), *kind, dst);
            }
            Location::Constant(v) => v.copy_to(dst),
            Location::Computed { get, .. } => {
                get.call(dst, &[], &[]);
            }
            Location::ObjectMember { object, keypath, value_type } => {
                let root = [*object];
                keypath_read(*keypath, root.as_ptr() as usize, true, dst, *value_type);
            }
            Location::Member { parent, parent_type, keypath, value_type } => {
                let mut whole = Value::init_with(*parent_type, |p| location(*parent).expect("parent location").read(p));
                keypath_read(*keypath, whole.ptr(), false, dst, *value_type);
            }
        }
    }

    /// Stores the value at `src` (copied).
    pub fn write(&self, src: usize) {
        match self {
            Location::Stored { value, host } => {
                let meta = value.borrow().meta;
                *value.borrow_mut() = Value::copy_from(meta, src);
                invalidate(*host);
            }
            Location::AppStorage { key, defaults, default_val, kind } => {
                let meta = default_val.borrow().meta;
                app_storage_write(key, *defaults, meta, *kind, src);
                *default_val.borrow_mut() = Value::copy_from(meta, src);
                crate::host::invalidate_all();
            }
            Location::Constant(_) => {}
            Location::Computed { set, .. } => {
                set.call(0, &[src as u64], &[]);
                crate::host::invalidate_all();
            }
            Location::ObjectMember { object, keypath, value_type } => {
                let root = [*object];
                let mut v = Value::copy_from(*value_type, src);
                if obuntu_abi_swift::keypath::write(*keypath, root.as_ptr() as usize, true, v.ptr(), *value_type) {
                    v.discard();
                }
                crate::host::invalidate_all();
            }
            Location::Member { parent, parent_type, keypath, value_type } => {
                let Some(p) = location(*parent) else { return };
                let mut whole = Value::init_with(*parent_type, |w| p.read(w));
                let mut v = Value::copy_from(*value_type, src);
                if obuntu_abi_swift::keypath::write(*keypath, whole.ptr(), false, v.ptr(), *value_type) {
                    v.discard();
                    p.write(whole.ptr());
                }
            }
        }
    }
}

/// Persistent state storage: `(host, view path, owner type, field offset, value type)` → location object.
fn storage() -> &'static Mutex<HashMap<(u64, Vec<u32>, usize, usize, usize), usize>> {
    static M: OnceLock<Mutex<HashMap<(u64, Vec<u32>, usize, usize, usize), usize>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Drops the state of a hosting view that went away.
pub fn forget_host(host: u64) {
    storage().lock().unwrap().retain(|k, _| k.0 != host);
}

/// The stored properties of an app struct: `(offset, type metadata)`, cached per type.
fn fields_of(meta: usize) -> Vec<(usize, usize)> {
    static CACHE: OnceLock<Mutex<HashMap<usize, Vec<(usize, usize)>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(v) = cache.lock().unwrap().get(&meta) {
        return v.clone();
    }
    let v = crate::reflect::struct_fields(meta);
    cache.lock().unwrap().insert(meta, v.clone());
    v
}

/// Links the `State` properties of the app view at `ptr` (type `meta`) at `path` in
/// `host` to their persistent storage.
pub fn link_state(host: u64, path: &[u32], ptr: usize, meta: usize) {
    for (offset, field_meta) in fields_of(meta) {
        if type_of(field_meta) == Some(crate::env_values::ENVIRONMENT) {
            crate::env_values::link_environment(ptr + offset, field_meta);
            continue;
        }
        if type_of(field_meta) == Some(crate::observed::STATE_OBJECT) {
            crate::observed::link_state_object(host, path, meta, offset, ptr + offset);
            continue;
        }
        if type_of(field_meta) == Some(LAZY_STATE) {
            link_lazy_state(host, path, meta, offset, ptr + offset, arg(field_meta, 0));
            continue;
        }
        let is_focus = type_of(field_meta) == Some(FOCUS_STATE);
        if type_of(field_meta) != Some(STATE) && !is_focus {
            continue;
        }
        let value_type = arg(field_meta, 0);
        let offs = crate::core_types::field_offsets(field_meta);
        let (value_off, loc_off) = (offs[0], offs[1]);
        let state_ptr = ptr + offset;
        let key = (host, path.to_vec(), meta, offset, value_type);
        let loc = {
            let mut st = storage().lock().unwrap();
            *st.entry(key).or_insert_with(|| {
                let initial = Value::copy_from(value_type, state_ptr + value_off);
                new_box(Location::Stored { value: RefCell::new(initial), host })
            })
        };
        let slot = (state_ptr + loc_off) as *mut usize;
        let old = unsafe { *slot };
        if old != loc {
            retain(loc);
            unsafe { *slot = loc };
            crate::swift::release_object(old);
        }
    }
}

fn location(obj: usize) -> Option<&'static Location> {
    get::<Location>(obj)
}

// --- LazyState ---
//
// `@State` with an initial value expression: frozen as `{ storage: Storage; location:
// AnyLocation<Value>? }` where `Storage` is `.value(Value)` (tag 0) or `.thunk(() -> Value)`
// (tag 1).

fn lazy_eval_initial(ptr: usize, value_type: usize) -> Value {
    let storage_meta = generic(LAZY_STATE_STORAGE, &[value_type]);
    let tag = obuntu_abi_swift::metadata::value_enum_tag(storage_meta as *const c_void, ptr as *const u8);
    if tag == 0 {
        Value::copy_from(value_type, ptr)
    } else {
        let func = unsafe { *(ptr as *const usize) };
        let ctx = unsafe { *((ptr + 8) as *const usize) };
        if func != 0 {
            let c = Closure::new(func, ctx);
            Value::init_with(value_type, |buf| {
                c.call(buf, &[], &[]);
            })
        } else {
            Value::init_with(value_type, |_| {})
        }
    }
}

fn lazy_loc_slot(ptr: usize, value_type: usize) -> usize {
    let ls_meta = generic(LAZY_STATE, &[value_type]);
    let offs = crate::core_types::field_offsets(ls_meta);
    ptr + offs[1]
}

fn link_lazy_state(host: u64, path: &[u32], owner_meta: usize, offset: usize, ptr: usize, value_type: usize) {
    let loc_slot = lazy_loc_slot(ptr, value_type);
    if unsafe { *(loc_slot as *const usize) } != 0 {
        return;
    }
    let key = (host, path.to_vec(), owner_meta, offset, value_type);
    let loc = {
        let existing = storage().lock().unwrap().get(&key).copied();
        match existing {
            Some(l) => l,
            None => {
                let initial = lazy_eval_initial(ptr, value_type);
                let l = new_box(Location::Stored { value: RefCell::new(initial), host });
                storage().lock().unwrap().insert(key, l);
                l
            }
        }
    };
    unsafe { *(loc_slot as *mut usize) = retain(loc) };
}

/// `LazyState(wrappedValue:)`: the initial-value autoclosure (owned), `Value`.
extern "C" fn lazy_state_init(f: &mut SwiftFrame) {
    let value_type = f.arg(2) as usize;
    let dst = f.indirect as usize;
    let storage_meta = generic(LAZY_STATE_STORAGE, &[value_type]);
    let loc_slot = lazy_loc_slot(dst, value_type);
    unsafe {
        *(dst as *mut usize) = f.arg(0) as usize;
        *((dst + 8) as *mut usize) = f.arg(1) as usize;
        obuntu_abi_swift::metadata::value_inject_enum_tag(storage_meta as *const c_void, dst as *mut u8, 1);
        *(loc_slot as *mut usize) = 0;
    }
}

/// The location of a lazy state, made on first use when the view was never linked.
fn lazy_location(ptr: usize, value_type: usize) -> Option<&'static Location> {
    let loc_slot = lazy_loc_slot(ptr, value_type);
    let cur = unsafe { *(loc_slot as *const usize) };
    if cur != 0 {
        return location(cur);
    }
    let initial = lazy_eval_initial(ptr, value_type);
    let l = new_box(Location::Constant(initial));
    unsafe { *(loc_slot as *mut usize) = l };
    location(l)
}

extern "C" fn lazy_state_get(f: &mut SwiftFrame) {
    let value_type = arg(f.arg(0) as usize, 0);
    if let Some(l) = lazy_location(f.self_ as usize, value_type) {
        l.read(f.indirect as usize);
    }
}

extern "C" fn lazy_state_set(f: &mut SwiftFrame) {
    let value_type = arg(f.arg(1) as usize, 0);
    if let Some(l) = lazy_location(f.self_ as usize, value_type) {
        l.write(f.arg(0) as usize);
    }
    obuntu_abi_swift::metadata::value_destroy(value_type as *const c_void, f.arg(0) as *mut u8);
}

extern "C" fn lazy_state_projected(f: &mut SwiftFrame) {
    let value_type = arg(f.arg(0) as usize, 0);
    let _ = lazy_location(f.self_ as usize, value_type);
    let loc = unsafe { *(lazy_loc_slot(f.self_ as usize, value_type) as *const usize) };
    make_binding(f.indirect as usize, value_type, loc);
}

// --- FocusState ---
//
// Focus follows the native text fields; the wrapper stores the value apps assign (which
// field should have focus) in per-position storage like `@State`.

fn focus_parts(ptr: usize, meta: usize) -> (usize, usize, Option<&'static Location>) {
    let offs = crate::core_types::field_offsets(meta);
    let loc = unsafe { *((ptr + offs[1]) as *const usize) };
    (ptr + offs[0], arg(meta, 0), location(loc))
}

/// `FocusState<Bool>()`: `(false, nil, false)`.
extern "C" fn focus_init_bool(f: &mut SwiftFrame) {
    f.ret4(0, 0, 0, 0);
}

/// `FocusState<T?>()`: value and reset value `nil`; indirect result, `T`.
extern "C" fn focus_init_optional(f: &mut SwiftFrame) {
    let opt = obuntu_abi_swift::metadata::make_optional_metadata(f.arg(0) as *const c_void) as usize;
    let meta = generic(FOCUS_STATE, &[opt]);
    let offs = crate::core_types::field_offsets(meta);
    let wrapped = f.arg(0) as *const c_void;
    let v = obuntu_abi_swift::metadata::metadata_vwt(wrapped);
    for o in [offs[0], offs[2]] {
        if !v.is_null() {
            unsafe { ((*v).store_enum_tag_single_payload)((f.indirect as usize + o) as *mut c_void, 1, 1, wrapped) };
        }
    }
    unsafe { *((f.indirect as usize + offs[1]) as *mut usize) = 0 };
}

extern "C" fn focus_get(f: &mut SwiftFrame) {
    let (value_ptr, value_type, loc) = focus_parts(f.self_ as usize, f.arg(0) as usize);
    match loc {
        Some(l) => l.read(f.indirect as usize),
        None => obuntu_abi_swift::metadata::value_copy(value_type as *const c_void, f.indirect as *mut u8, value_ptr as *const u8),
    }
}

extern "C" fn focus_set(f: &mut SwiftFrame) {
    let meta = f.arg(1) as usize;
    let (_, value_type, loc) = focus_parts(f.self_ as usize, meta);
    if let Some(l) = loc {
        l.write(f.arg(0) as usize);
    }
    obuntu_abi_swift::metadata::value_destroy(value_type as *const c_void, f.arg(0) as *mut u8);
}

/// `FocusState.projectedValue`: a `FocusState.Binding` wrapping a `Binding<Value>` to the
/// state's location.
extern "C" fn focus_projected(f: &mut SwiftFrame) {
    let state_meta = f.arg(0) as usize;
    let (value_ptr, value_type, loc) = focus_parts(f.self_ as usize, state_meta);
    let offs = crate::core_types::field_offsets(state_meta);
    let (obj, temp) = match loc {
        Some(_) => (unsafe { *((f.self_ as usize + offs[1]) as *const usize) }, false),
        None => (new_box(Location::Constant(Value::copy_from(value_type, value_ptr))), true),
    };
    make_binding(f.indirect as usize, value_type, obj);
    if temp {
        crate::swift::release_object(obj);
    }
}

/// `FocusState.Binding.projectedValue`: a copy of the binding itself.
extern "C" fn focus_binding_projected(f: &mut SwiftFrame) {
    let meta = f.arg(0) as usize;
    obuntu_abi_swift::metadata::value_copy(meta as *const c_void, f.indirect as *mut u8, f.self_ as *const u8);
}

/// Reads the value of the `FocusState<V>.Binding` at `ptr` (type `binding_meta`).
pub fn focus_binding_read(ptr: usize, binding_meta: usize, dst: usize) {
    let b_meta = generic(BINDING, &[arg(binding_meta, 0)]);
    binding_read(ptr, b_meta, dst);
}

/// Writes (copies) `src` through the `FocusState<V>.Binding` at `ptr`.
pub fn focus_binding_write(ptr: usize, binding_meta: usize, src: usize) {
    let b_meta = generic(BINDING, &[arg(binding_meta, 0)]);
    binding_write(ptr, b_meta, src);
}

/// Stores the focus state's reset value (`false` / `nil`: nothing focused).
pub fn focus_binding_reset(ptr: usize, binding_meta: usize) {
    let value_type = arg(binding_meta, 0);
    let reset = Value::init_with(value_type, |p| {
        if value_type == crate::types::bool_t() {
            unsafe { *(p as *mut u8) = 0 };
        } else if obuntu_abi_swift::metadata::metadata_kind(value_type as *const c_void)
            == obuntu_abi_swift::metadata::KIND_OPTIONAL
        {
            let inner = arg(value_type, 0) as u64;
            obuntu_abi_swift::rt::store_nil(inner, p as u64, true);
        }
    });
    focus_binding_write(ptr, binding_meta, reset.addr());
}

/// `FocusState.Binding.wrappedValue` get/set: through the wrapped `Binding<Value>`.
extern "C" fn focus_binding_get(f: &mut SwiftFrame) {
    focus_binding_read(f.self_ as usize, f.arg(0) as usize, f.indirect as usize);
}

extern "C" fn focus_binding_set(f: &mut SwiftFrame) {
    let binding_meta = f.arg(1) as usize;
    let value_type = arg(binding_meta, 0);
    focus_binding_write(f.self_ as usize, binding_meta, f.arg(0) as usize);
    obuntu_abi_swift::metadata::value_destroy(value_type as *const c_void, f.arg(0) as *mut u8);
}

// --- State ---

/// `State.init(wrappedValue:)` / `init(initialValue:)`: value (indirect, owned), `Value`.
extern "C" fn state_init(f: &mut SwiftFrame) {
    let value_type = f.arg(1) as usize;
    let meta = generic(STATE, &[value_type]);
    let offs = crate::core_types::field_offsets(meta);
    obuntu_abi_swift::metadata::value_take(value_type as *const c_void, (f.indirect as usize + offs[0]) as *mut u8, f.arg(0) as *mut u8);
    unsafe { *((f.indirect as usize + offs[1]) as *mut usize) = 0 };
}

fn state_parts(f: &SwiftFrame) -> (usize, usize, Option<&'static Location>) {
    let meta = f.arg_meta_after(0);
    let offs = crate::core_types::field_offsets(meta);
    let loc = unsafe { *((f.self_ as usize + offs[1]) as *const usize) };
    (f.self_ as usize + offs[0], arg(meta, 0), location(loc))
}

trait MetaArg {
    fn arg_meta_after(&self, n: usize) -> usize;
}
impl MetaArg for SwiftFrame {
    /// Generic methods of `State`/`Binding` receive `Self`'s metadata after their `n`
    /// argument words.
    fn arg_meta_after(&self, n: usize) -> usize {
        self.arg(n) as usize
    }
}

/// `State.wrappedValue` getter: indirect result, self in the context register, `Self`.
extern "C" fn state_get(f: &mut SwiftFrame) {
    let (value_ptr, value_type, loc) = state_parts(f);
    match loc {
        Some(l) => l.read(f.indirect as usize),
        None => obuntu_abi_swift::metadata::value_copy(value_type as *const c_void, f.indirect as *mut u8, value_ptr as *const u8),
    }
}

/// `State.wrappedValue` setter: new value (indirect, owned), `Self`.
extern "C" fn state_set(f: &mut SwiftFrame) {
    let meta = f.arg(1) as usize;
    let offs = crate::core_types::field_offsets(meta);
    let loc = unsafe { *((f.self_ as usize + offs[1]) as *const usize) };
    let value_type = arg(meta, 0);
    match location(loc) {
        Some(l) => {
            l.write(f.arg(0) as usize);
            obuntu_abi_swift::metadata::value_destroy(value_type as *const c_void, f.arg(0) as *mut u8);
        }
        None => {
            let dst = (f.self_ as usize + offs[0]) as *mut u8;
            obuntu_abi_swift::metadata::value_destroy(value_type as *const c_void, dst);
            obuntu_abi_swift::metadata::value_take(value_type as *const c_void, dst, f.arg(0) as *mut u8);
        }
    }
}

/// Fills a `Binding<Value>` at `dst` reading through `loc`.
fn make_binding(dst: usize, value_type: usize, loc: usize) {
    let meta = generic(BINDING, &[value_type]);
    let offs = crate::core_types::field_offsets(meta);
    unsafe {
        *((dst + offs[0]) as *mut usize) = 0;
        *((dst + offs[1]) as *mut usize) = retain(loc);
    }
    location(loc).expect("binding location").read(dst + offs[2]);
}

/// `State.projectedValue` (`$state`): a binding to the state's location.
extern "C" fn state_projected(f: &mut SwiftFrame) {
    let (value_ptr, value_type, loc) = state_parts(f);
    let obj = match loc {
        Some(_) => {
            let meta = f.arg(0) as usize;
            let offs = crate::core_types::field_offsets(meta);
            unsafe { *((f.self_ as usize + offs[1]) as *const usize) }
        }
        None => new_box(Location::Constant(Value::copy_from(value_type, value_ptr))),
    };
    make_binding(f.indirect as usize, value_type, obj);
}

// --- Binding ---

fn binding_meta(ty: usize) -> (usize, usize) {
    if type_of(ty) == Some(BINDING) {
        (ty, arg(ty, 0))
    } else {
        (generic(BINDING, &[ty]), ty)
    }
}

fn binding_location(ptr: usize, meta: usize) -> (usize, usize, Option<&'static Location>) {
    let (self_meta, value_type) = binding_meta(meta);
    let offs = crate::core_types::field_offsets(self_meta);
    let loc = unsafe { *((ptr + offs[1]) as *const usize) };
    (ptr + offs[2], value_type, location(loc))
}

/// Reads a `Binding` value's current value into `dst`.
pub fn binding_read(ptr: usize, meta: usize, dst: usize) {
    let (value_ptr, value_type, loc) = binding_location(ptr, meta);
    match loc {
        Some(l) => l.read(dst),
        None => obuntu_abi_swift::metadata::value_copy(value_type as *const c_void, dst as *mut u8, value_ptr as *const u8),
    }
}

/// Writes through a `Binding` value.
pub fn binding_write(ptr: usize, meta: usize, src: usize) {
    if let (_, _, Some(l)) = binding_location(ptr, meta) {
        l.write(src);
    }
}

/// `Binding.init(get:set:)`: two closures (owned), `Value`.
extern "C" fn binding_init_get_set(f: &mut SwiftFrame) {
    let value_type = f.arg(4) as usize;
    let get = Closure { func: f.arg(0) as usize, ctx: f.arg(1) as usize };
    let set = Closure { func: f.arg(2) as usize, ctx: f.arg(3) as usize };
    let obj = new_box(Location::Computed { get, set, value_type });
    make_binding(f.indirect as usize, value_type, obj);
    crate::swift::release_object(obj);
}

/// `ScaledMetric<Value>.init(wrappedValue:)` (`arg(0)=&val, arg(1)=Value`).
extern "C" fn scaled_metric_init(f: &mut SwiftFrame) {
    let val_ty = f.arg(1) as usize;
    if f.indirect >= 0x1000 && f.arg(0) >= 0x1000 && val_ty >= 0x1000 {
        obuntu_abi_swift::metadata::value_take(val_ty as *const c_void, f.indirect as *mut u8, f.arg(0) as *mut u8);
    }
}

/// `ScaledMetric<Value>.init(wrappedValue:relativeTo:)` (`arg(0)=&val, arg(1)=textStyle, arg(2)=Value`).
extern "C" fn scaled_metric_init_rel(f: &mut SwiftFrame) {
    let val_ty = f.arg(2) as usize;
    if f.indirect >= 0x1000 && f.arg(0) >= 0x1000 && val_ty >= 0x1000 {
        obuntu_abi_swift::metadata::value_take(val_ty as *const c_void, f.indirect as *mut u8, f.arg(0) as *mut u8);
    }
}

/// `ScaledMetric<Value>.wrappedValue` / `GestureState<Value>.wrappedValue`:
/// `f.self_` = `&self`, `arg(0)` = `Self` metadata, indirect result in `f.indirect`.
extern "C" fn first_generic_field_get(f: &mut SwiftFrame) {
    let self_meta = f.arg(0) as usize;
    if f.indirect >= 0x1000 && f.self_ >= 0x1000 && self_meta >= 0x1000 {
        let val_ty = arg(self_meta, 0);
        if val_ty >= 0x1000 {
            obuntu_abi_swift::metadata::value_copy(val_ty as *const c_void, f.indirect as *mut u8, f.self_ as *const u8);
        }
    }
}

/// `GestureState<Value>.init(wrappedValue:)`: `arg(0)=&val, arg(1)=Value`.
extern "C" fn gesture_state_init(f: &mut SwiftFrame) {
    let val_ty = f.arg(1) as usize;
    if f.indirect >= 0x1000 && val_ty >= 0x1000 {
        let gs_meta = generic(GESTURE_STATE, &[val_ty]);
        let sz = obuntu_abi_swift::metadata::metadata_size(gs_meta as *const c_void);
        unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, sz) };
        if f.arg(0) >= 0x1000 {
            obuntu_abi_swift::metadata::value_take(val_ty as *const c_void, f.indirect as *mut u8, f.arg(0) as *mut u8);
        }
    }
}

/// `GestureState<Value>.init(wrappedValue:resetTransaction:)`: `arg(0)=&val, arg(1)=tx, arg(2)=Value`.
extern "C" fn gesture_state_init_tx(f: &mut SwiftFrame) {
    let val_ty = f.arg(2) as usize;
    if f.indirect >= 0x1000 && val_ty >= 0x1000 {
        let gs_meta = generic(GESTURE_STATE, &[val_ty]);
        let sz = obuntu_abi_swift::metadata::metadata_size(gs_meta as *const c_void);
        unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, sz) };
        if f.arg(0) >= 0x1000 {
            obuntu_abi_swift::metadata::value_take(val_ty as *const c_void, f.indirect as *mut u8, f.arg(0) as *mut u8);
        }
    }
}

/// `GestureState<Value>.projectedValue`: returns copy of `self`.
extern "C" fn gesture_state_projected(f: &mut SwiftFrame) {
    let self_meta = f.arg(0) as usize;
    if f.indirect >= 0x1000 && f.self_ >= 0x1000 && self_meta >= 0x1000 {
        obuntu_abi_swift::metadata::value_copy(self_meta as *const c_void, f.indirect as *mut u8, f.self_ as *const u8);
    }
}

/// `Bindable<Value>.init(wrappedValue:)` where `Value: AnyObject & Observable`:
/// resilient struct returned indirectly via `f.indirect`, `arg(0)` = owned object.
extern "C" fn bindable_init(f: &mut SwiftFrame) {
    let obj = f.arg(0);
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut u64) = obj };
    }
    f.ret1(obj);
}

/// `Bindable<Value>.wrappedValue`: resilient getter with `f.self_` = `&self`,
/// `arg(0)` = `Value` metadata, indirect return in `f.indirect` (or direct object return).
extern "C" fn bindable_get(f: &mut SwiftFrame) {
    let val_meta = f.arg(0) as usize;
    if f.indirect >= 0x1000 && f.self_ >= 0x1000 && val_meta >= 0x1000 {
        obuntu_abi_swift::metadata::value_copy(val_meta as *const c_void, f.indirect as *mut u8, f.self_ as *const u8);
    } else if f.self_ >= 0x1000 {
        let obj = unsafe { *(f.self_ as *const usize) };
        crate::swift::retain_object(obj);
        f.ret1(obj as u64);
    }
}

extern "C" fn bindable_projected(f: &mut SwiftFrame) {
    let obj = if f.self_ >= 0x1000 { unsafe { *(f.self_ as *const usize) } } else { f.self_ as usize };
    crate::swift::retain_object(obj);
    f.write_indirect_u64(obj as u64);
}

fn make_object_member_binding(f: &mut SwiftFrame, kp: usize, object: usize) {
    let Some(value_type) = obuntu_abi_swift::keypath::leaf_type(kp) else {
        eprintln!("[obuntu-mac-aot] SwiftUI: key path {kp:#x} for a binding has no resolvable value type");
        std::process::abort()
    };
    crate::swift::retain_object(kp);
    crate::swift::retain_object(object);
    let obj = new_box(Location::ObjectMember { object, keypath: kp, value_type });
    make_binding(f.indirect as usize, value_type, obj);
    crate::swift::release_object(obj);
}

/// `ObservedObject.Wrapper[dynamicMember:]` getter: `@frozen` wrapper arrives by value
/// (`arg(0)` = key path, `arg(1)` = model object). The key path carries the types.
extern "C" fn object_member_binding(f: &mut SwiftFrame) {
    make_object_member_binding(f, f.arg(0) as usize, f.arg(1) as usize);
}

/// `Bindable[dynamicMember:]` getter: resilient `Bindable<Value>` arrives by address in
/// `f.self_` (`arg(0)` = key path, `arg(1)` = `Value.Type`, `*f.self_` = model object).
extern "C" fn bindable_member_binding(f: &mut SwiftFrame) {
    let object = if f.self_ >= 0x1000 { unsafe { *(f.self_ as *const usize) } } else { f.self_ as usize };
    make_object_member_binding(f, f.arg(0) as usize, object);
}

/// `Binding[dynamicMember:]` getter: a binding to part of this binding's value. Key path
/// (`arg(0)`), `Value` or `Binding<Value>` (`arg(1)`), self (`&Binding<Value>`) in `f.self_`.
/// (`Subject` is carried by `WritableKeyPath<Value, Subject>`, so Swift omits `Subject.Type`.)
extern "C" fn binding_member(f: &mut SwiftFrame) {
    let kp = f.arg(0) as usize;
    let (self_meta, parent_type) = binding_meta(f.arg(1) as usize);
    let value_type = obuntu_abi_swift::keypath::leaf_type(kp).unwrap_or_else(|| f.arg(2) as usize);
    let offs = crate::core_types::field_offsets(self_meta);
    let parent = unsafe { *((f.self_ as usize + offs[1]) as *const usize) };
    let parent = if location(parent).is_some() {
        retain(parent)
    } else {
        new_box(Location::Constant(Value::copy_from(parent_type, f.self_ as usize + offs[2])))
    };
    crate::swift::retain_object(kp);
    let obj = new_box(Location::Member { parent, parent_type, keypath: kp, value_type });
    make_binding(f.indirect as usize, value_type, obj);
    crate::swift::release_object(obj);
}

/// `Binding.constant(_:)`: value (indirect), `Value`.
extern "C" fn binding_constant(f: &mut SwiftFrame) {
    let value_type = f.arg(1) as usize;
    let obj = new_box(Location::Constant(Value::copy_from(value_type, f.arg(0) as usize)));
    make_binding(f.indirect as usize, value_type, obj);
    crate::swift::release_object(obj);
}

extern "C" fn binding_get(f: &mut SwiftFrame) {
    binding_read(f.self_ as usize, f.arg(0) as usize, f.indirect as usize);
}

extern "C" fn binding_set(f: &mut SwiftFrame) {
    let (self_meta, value_type) = binding_meta(f.arg(1) as usize);
    binding_write(f.self_ as usize, self_meta, f.arg(0) as usize);
    obuntu_abi_swift::metadata::value_destroy(value_type as *const c_void, f.arg(0) as *mut u8);
}

/// `Binding.projectedValue`: the binding itself.
extern "C" fn binding_projected(f: &mut SwiftFrame) {
    let (self_meta, _) = binding_meta(f.arg(0) as usize);
    obuntu_abi_swift::metadata::value_copy(self_meta as *const c_void, f.indirect as *mut u8, f.self_ as *const u8);
}

// --- @AppStorage ---

fn defaults_obj(defaults: usize) -> *mut c_void {
    if defaults != 0 {
        return defaults as *mut c_void;
    }
    obuntu_abi_foundation::init_foundation_classes();
    let cls = obuntu_abi_objc::runtime::objc_getClass(c"NSUserDefaults".as_ptr());
    obuntu_abi_objc::runtime::objc_msgSend(cls as *mut c_void, obuntu_abi_objc::selector::intern_sel("standardUserDefaults"), 0, 0, 0, 0)
}

fn app_storage_read(key: &str, defaults: usize, default_val: &Value, kind: AppStorageKind, dst: usize) {
    let ud = defaults_obj(defaults);
    let ns_key = obuntu_abi_foundation::strings::nsstring_from_str(key);
    let obj = if !ud.is_null() {
        obuntu_abi_objc::runtime::objc_msgSend(ud, obuntu_abi_objc::selector::intern_sel("objectForKey:"), ns_key as usize, 0, 0, 0)
    } else {
        std::ptr::null_mut()
    };
    obuntu_abi_objc::runtime::objc_release(ns_key);
    if obj.is_null() {
        default_val.copy_to(dst);
        return;
    }
    match kind {
        AppStorageKind::Bool => {
            let b = obuntu_abi_objc::runtime::objc_msgSend(obj, obuntu_abi_objc::selector::intern_sel("boolValue"), 0, 0, 0, 0) as usize & 1;
            unsafe { *(dst as *mut u8) = b as u8 };
        }
        AppStorageKind::Int => {
            let v = obuntu_abi_objc::runtime::objc_msgSend(obj, obuntu_abi_objc::selector::intern_sel("integerValue"), 0, 0, 0, 0) as i64;
            unsafe { *(dst as *mut i64) = v };
        }
        AppStorageKind::Double => {
            let f: extern "C-unwind" fn(*mut c_void, *const std::ffi::c_char) -> f64 =
                unsafe { std::mem::transmute(obuntu_abi_objc::runtime::objc_msgSend as *const ()) };
            let v = f(obj, obuntu_abi_objc::selector::intern_sel("doubleValue"));
            unsafe { *(dst as *mut f64) = v };
        }
        AppStorageKind::String => {
            if let Some(s) = obuntu_abi_foundation::strings::nsstring_to_string(obj) {
                let sw = obuntu_abi_swift::stdlib::SwiftString::from_bytes(s.as_bytes());
                unsafe {
                    *(dst as *mut u64) = sw.count_and_flags;
                    *((dst + 8) as *mut u64) = sw.object;
                }
            } else {
                default_val.copy_to(dst);
            }
        }
        AppStorageKind::OptString => {
            if let Some(s) = obuntu_abi_foundation::strings::nsstring_to_string(obj) {
                let sw = obuntu_abi_swift::stdlib::SwiftString::from_bytes(s.as_bytes());
                unsafe {
                    *(dst as *mut u64) = sw.count_and_flags;
                    *((dst + 8) as *mut u64) = sw.object;
                }
            } else {
                default_val.copy_to(dst);
            }
        }
        AppStorageKind::OptDouble => {
            let f: extern "C-unwind" fn(*mut c_void, *const std::ffi::c_char) -> f64 =
                unsafe { std::mem::transmute(obuntu_abi_objc::runtime::objc_msgSend as *const ()) };
            let v = f(obj, obuntu_abi_objc::selector::intern_sel("doubleValue"));
            unsafe { *(dst as *mut f64) = v };
            let dbl_ty = obuntu_abi_swift::rt::known_type("Sd");
            obuntu_abi_swift::rt::store_nil(dbl_ty, dst as u64, false);
        }
        AppStorageKind::OptData => {
            let len = obuntu_abi_objc::runtime::objc_msgSend(obj, obuntu_abi_objc::selector::intern_sel("length"), 0, 0, 0, 0) as usize;
            let bytes_ptr = obuntu_abi_objc::runtime::objc_msgSend(obj, obuntu_abi_objc::selector::intern_sel("bytes"), 0, 0, 0, 0) as *const u8;
            let slice = if !bytes_ptr.is_null() && len > 0 {
                unsafe { std::slice::from_raw_parts(bytes_ptr, len) }
            } else {
                &[]
            };
            let sw = obuntu_abi_swift::data_overlay::SwiftData::from_bytes(slice);
            unsafe {
                *(dst as *mut u64) = sw.w0;
                *((dst + 8) as *mut u64) = sw.w1;
            }
            let data_ty = obuntu_abi_swift::rt::known_type("10Foundation4DataV");
            obuntu_abi_swift::rt::store_nil(data_ty, dst as u64, false);
        }
        AppStorageKind::RawInt(wt) => {
            let raw = obuntu_abi_objc::runtime::objc_msgSend(obj, obuntu_abi_objc::selector::intern_sel("integerValue"), 0, 0, 0, 0) as u64;
            let ty = default_val.meta as u64;
            let opt = obuntu_abi_swift::rt::optional_of(ty);
            let made = obuntu_abi_swift::rt::alloc(obuntu_abi_swift::rt::size_of(opt).max(8), obuntu_abi_swift::rt::align_mask_of(opt).max(7));
            let raw_buf = [raw];
            obuntu_abi_swift::rt::call(obuntu_abi_swift::stdlib_collections::raw_value_init(wt as u64), ty, made, &[raw_buf.as_ptr() as u64, ty, wt as u64]);
            if obuntu_abi_swift::rt::is_nil(ty, made) {
                default_val.copy_to(dst);
            } else {
                obuntu_abi_swift::rt::init_take(ty, dst as u64, made);
            }
            obuntu_abi_swift::rt::dealloc(made);
        }
        AppStorageKind::RawString(wt) => {
            if let Some(s) = obuntu_abi_foundation::strings::nsstring_to_string(obj) {
                let sw = obuntu_abi_swift::stdlib::SwiftString::from_bytes(s.as_bytes());
                let raw_buf = [sw.count_and_flags, sw.object];
                let ty = default_val.meta as u64;
                let opt = obuntu_abi_swift::rt::optional_of(ty);
                let made = obuntu_abi_swift::rt::alloc(obuntu_abi_swift::rt::size_of(opt).max(8), obuntu_abi_swift::rt::align_mask_of(opt).max(7));
                obuntu_abi_swift::rt::call(obuntu_abi_swift::stdlib_collections::raw_value_init(wt as u64), ty, made, &[raw_buf.as_ptr() as u64, ty, wt as u64]);
                if obuntu_abi_swift::rt::is_nil(ty, made) {
                    default_val.copy_to(dst);
                } else {
                    obuntu_abi_swift::rt::init_take(ty, dst as u64, made);
                }
                obuntu_abi_swift::rt::dealloc(made);
            } else {
                default_val.copy_to(dst);
            }
        }
    }
}

fn app_storage_write(key: &str, defaults: usize, meta: usize, kind: AppStorageKind, src: usize) {
    let ud = defaults_obj(defaults);
    if ud.is_null() {
        return;
    }
    let ns_key = obuntu_abi_foundation::strings::nsstring_from_str(key);
    let obj: *mut c_void = match kind {
        AppStorageKind::Bool => {
            let b = unsafe { *(src as *const u8) & 1 != 0 };
            obuntu_abi_foundation::values::nsnumber_bool(b)
        }
        AppStorageKind::Int => {
            let v = unsafe { *(src as *const i64) };
            obuntu_abi_foundation::values::nsnumber_int(v)
        }
        AppStorageKind::Double => {
            let v = unsafe { *(src as *const f64) };
            obuntu_abi_foundation::values::nsnumber_double(v)
        }
        AppStorageKind::String => {
            let sw = obuntu_abi_swift::stdlib::SwiftString {
                count_and_flags: unsafe { *(src as *const u64) },
                object: unsafe { *((src + 8) as *const u64) },
            };
            obuntu_abi_foundation::strings::nsstring_from_str(&sw.to_utf8_string())
        }
        AppStorageKind::OptString => {
            let obj_w = unsafe { *((src + 8) as *const u64) };
            if obj_w == 0 {
                std::ptr::null_mut()
            } else {
                let sw = obuntu_abi_swift::stdlib::SwiftString {
                    count_and_flags: unsafe { *(src as *const u64) },
                    object: obj_w,
                };
                obuntu_abi_foundation::strings::nsstring_from_str(&sw.to_utf8_string())
            }
        }
        AppStorageKind::OptDouble => {
            let dbl_ty = obuntu_abi_swift::rt::known_type("Sd");
            if obuntu_abi_swift::rt::is_nil(dbl_ty, src as u64) {
                std::ptr::null_mut()
            } else {
                obuntu_abi_foundation::values::nsnumber_double(unsafe { *(src as *const f64) })
            }
        }
        AppStorageKind::OptData => {
            let data_ty = obuntu_abi_swift::rt::known_type("10Foundation4DataV");
            if obuntu_abi_swift::rt::is_nil(data_ty, src as u64) {
                std::ptr::null_mut()
            } else {
                let bytes = obuntu_abi_swift::data_overlay::SwiftData {
                    w0: unsafe { *(src as *const u64) },
                    w1: unsafe { *((src + 8) as *const u64) },
                }
                .to_vec();
                obuntu_abi_foundation::collections::nsdata_from_bytes(&bytes)
            }
        }
        AppStorageKind::RawInt(wt) => {
            let mut raw = 0i64;
            obuntu_abi_swift::rt::call(obuntu_abi_swift::stdlib_collections::raw_value_getter(wt as u64), src as u64, &raw mut raw as u64, &[meta as u64, wt as u64]);
            obuntu_abi_foundation::values::nsnumber_int(raw)
        }
        AppStorageKind::RawString(wt) => {
            let mut raw = [0u64; 2];
            obuntu_abi_swift::rt::call(obuntu_abi_swift::stdlib_collections::raw_value_getter(wt as u64), src as u64, raw.as_mut_ptr() as u64, &[meta as u64, wt as u64]);
            let sw = obuntu_abi_swift::stdlib::SwiftString { count_and_flags: raw[0], object: raw[1] };
            let ns = obuntu_abi_foundation::strings::nsstring_from_str(&sw.to_utf8_string());
            obuntu_abi_swift::heap::swift_bridgeObjectRelease(raw[1] as *mut c_void);
            ns
        }
    };
    if obj.is_null() {
        obuntu_abi_objc::runtime::objc_msgSend(ud, obuntu_abi_objc::selector::intern_sel("removeObjectForKey:"), ns_key as usize, 0, 0, 0);
    } else {
        obuntu_abi_objc::runtime::objc_msgSend(ud, obuntu_abi_objc::selector::intern_sel("setObject:forKey:"), obj as usize, ns_key as usize, 0, 0);
    }
    obuntu_abi_objc::runtime::objc_release(ns_key);
}

fn finish_app_storage_init(f: &mut SwiftFrame, key: String, defaults: usize, default_val: Value, kind: AppStorageKind) {
    if defaults != 0 {
        obuntu_abi_objc::runtime::objc_retain(defaults as *mut c_void);
    }
    let loc = new_box(Location::AppStorage {
        key,
        defaults,
        default_val: RefCell::new(default_val),
        kind,
    });
    f.ret1(loc as u64);
}

extern "C" fn app_storage_init_bool(f: &mut SwiftFrame) {
    let val = (f.arg(0) & 1) as u8;
    let key = obuntu_abi_swift::stdlib::SwiftString { count_and_flags: f.arg(1), object: f.arg(2) }.to_utf8_string();
    obuntu_abi_swift::heap::swift_bridgeObjectRelease(f.arg(2) as *mut c_void);
    let ty = obuntu_abi_swift::rt::known_type("Sb") as usize;
    let default_val = Value::init_with(ty, |p| unsafe { *(p as *mut u8) = val });
    finish_app_storage_init(f, key, f.arg(3) as usize, default_val, AppStorageKind::Bool);
}

extern "C" fn app_storage_init_int(f: &mut SwiftFrame) {
    let val = f.arg(0) as i64;
    let key = obuntu_abi_swift::stdlib::SwiftString { count_and_flags: f.arg(1), object: f.arg(2) }.to_utf8_string();
    obuntu_abi_swift::heap::swift_bridgeObjectRelease(f.arg(2) as *mut c_void);
    let ty = obuntu_abi_swift::rt::known_type("Si") as usize;
    let default_val = Value::init_with(ty, |p| unsafe { *(p as *mut i64) = val });
    finish_app_storage_init(f, key, f.arg(3) as usize, default_val, AppStorageKind::Int);
}

extern "C" fn app_storage_init_double(f: &mut SwiftFrame) {
    let val = f.f64_arg(0);
    let key = obuntu_abi_swift::stdlib::SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    obuntu_abi_swift::heap::swift_bridgeObjectRelease(f.arg(1) as *mut c_void);
    let ty = obuntu_abi_swift::rt::known_type("Sd") as usize;
    let default_val = Value::init_with(ty, |p| unsafe { *(p as *mut f64) = val });
    finish_app_storage_init(f, key, f.arg(2) as usize, default_val, AppStorageKind::Double);
}

extern "C" fn app_storage_init_string(f: &mut SwiftFrame) {
    let (w0, w1) = (f.arg(0), f.arg(1));
    let key = obuntu_abi_swift::stdlib::SwiftString { count_and_flags: f.arg(2), object: f.arg(3) }.to_utf8_string();
    obuntu_abi_swift::heap::swift_bridgeObjectRelease(f.arg(3) as *mut c_void);
    let ty = obuntu_abi_swift::rt::known_type("SS") as usize;
    let default_val = Value::init_with(ty, |p| unsafe {
        *(p as *mut u64) = w0;
        *((p + 8) as *mut u64) = w1;
    });
    finish_app_storage_init(f, key, f.arg(4) as usize, default_val, AppStorageKind::String);
}

extern "C" fn app_storage_init_raw_int(f: &mut SwiftFrame) {
    let key = obuntu_abi_swift::stdlib::SwiftString { count_and_flags: f.arg(1), object: f.arg(2) }.to_utf8_string();
    obuntu_abi_swift::heap::swift_bridgeObjectRelease(f.arg(2) as *mut c_void);
    let ty = f.arg(4) as usize;
    let wt = f.arg(5) as usize;
    let default_val = Value::take_from(ty, f.arg(0) as usize);
    finish_app_storage_init(f, key, f.arg(3) as usize, default_val, AppStorageKind::RawInt(wt));
}

extern "C" fn app_storage_init_raw_string(f: &mut SwiftFrame) {
    let key = obuntu_abi_swift::stdlib::SwiftString { count_and_flags: f.arg(1), object: f.arg(2) }.to_utf8_string();
    obuntu_abi_swift::heap::swift_bridgeObjectRelease(f.arg(2) as *mut c_void);
    let ty = f.arg(4) as usize;
    let wt = f.arg(5) as usize;
    let default_val = Value::take_from(ty, f.arg(0) as usize);
    finish_app_storage_init(f, key, f.arg(3) as usize, default_val, AppStorageKind::RawString(wt));
}

extern "C" fn app_storage_init_opt_string(f: &mut SwiftFrame) {
    let key = obuntu_abi_swift::stdlib::SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    obuntu_abi_swift::heap::swift_bridgeObjectRelease(f.arg(1) as *mut c_void);
    let inner = obuntu_abi_swift::rt::known_type("SS");
    let opt = obuntu_abi_swift::rt::optional_of(inner) as usize;
    let default_val = Value::init_with(opt, |p| obuntu_abi_swift::rt::store_nil(inner, p as u64, true));
    finish_app_storage_init(f, key, f.arg(2) as usize, default_val, AppStorageKind::OptString);
}

extern "C" fn app_storage_init_opt_double(f: &mut SwiftFrame) {
    let key = obuntu_abi_swift::stdlib::SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    obuntu_abi_swift::heap::swift_bridgeObjectRelease(f.arg(1) as *mut c_void);
    let inner = obuntu_abi_swift::rt::known_type("Sd");
    let opt = obuntu_abi_swift::rt::optional_of(inner) as usize;
    let default_val = Value::init_with(opt, |p| obuntu_abi_swift::rt::store_nil(inner, p as u64, true));
    finish_app_storage_init(f, key, f.arg(2) as usize, default_val, AppStorageKind::OptDouble);
}

extern "C" fn app_storage_init_opt_data(f: &mut SwiftFrame) {
    let key = obuntu_abi_swift::stdlib::SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    obuntu_abi_swift::heap::swift_bridgeObjectRelease(f.arg(1) as *mut c_void);
    let inner = obuntu_abi_swift::rt::known_type("10Foundation4DataV");
    let opt = obuntu_abi_swift::rt::optional_of(inner) as usize;
    let default_val = Value::init_with(opt, |p| obuntu_abi_swift::rt::store_nil(inner, p as u64, true));
    finish_app_storage_init(f, key, f.arg(2) as usize, default_val, AppStorageKind::OptData);
}

extern "C" fn app_storage_get(f: &mut SwiftFrame) {
    // `AppStorage<Value>` is a 1-word frozen struct passed by value in `arg(0)` (`%rdi`),
    // with `Value.Type` in `arg(1)` (`%rsi`) and indirect result in `f.indirect` (`%rax`).
    let loc = f.arg(0) as usize;
    if let Some(l) = location(loc) {
        l.read(f.indirect as usize);
    }
}

extern "C" fn app_storage_set(f: &mut SwiftFrame) {
    // `nonmutating set`: `&newValue` in `arg(0)`, `self` (1-word `loc`) in `arg(1)`, `Value.Type` in `arg(2)`.
    let loc = f.arg(1) as usize;
    let value_type = f.arg(2) as usize;
    if let Some(l) = location(loc) {
        l.write(f.arg(0) as usize);
    }
    obuntu_abi_swift::metadata::value_destroy(value_type as *const c_void, f.arg(0) as *mut u8);
}

extern "C" fn app_storage_projected(f: &mut SwiftFrame) {
    // `self` (1-word `loc`) in `arg(0)`, `Value.Type` in `arg(1)`, indirect `Binding<Value>` in `f.indirect`.
    let loc = f.arg(0) as usize;
    let value_type = f.arg(1) as usize;
    if location(loc).is_some() {
        make_binding(f.indirect as usize, value_type, loc);
    }
}

crate::swift_fns! {
    "_$s7SwiftUI10AppStorageV12wrappedValue_5storeACySbGSb_SSSo14NSUserDefaultsCSgtcSbRszlufC" => obuntu_sui_as_init_bool: app_storage_init_bool,
    "_$s7SwiftUI10AppStorageV12wrappedValue_5storeACySiGSi_SSSo14NSUserDefaultsCSgtcSiRszlufC" => obuntu_sui_as_init_int: app_storage_init_int,
    "_$s7SwiftUI10AppStorageV12wrappedValue_5storeACySdGSd_SSSo14NSUserDefaultsCSgtcSdRszlufC" => obuntu_sui_as_init_double: app_storage_init_double,
    "_$s7SwiftUI10AppStorageV12wrappedValue_5storeACySSGSS_SSSo14NSUserDefaultsCSgtcSSRszlufC" => obuntu_sui_as_init_string: app_storage_init_string,
    "_$s7SwiftUI10AppStorageV12wrappedValue_5storeACyxGx_SSSo14NSUserDefaultsCSgtcSYRzSi03RawF0RtzlufC" => obuntu_sui_as_init_raw_int: app_storage_init_raw_int,
    "_$s7SwiftUI10AppStorageV12wrappedValue_5storeACyxGx_SSSo14NSUserDefaultsCSgtcSYRzSS03RawF0RtzlufC" => obuntu_sui_as_init_raw_string: app_storage_init_raw_string,
    "_$s7SwiftUI10AppStorageVAAs23ExpressibleByNilLiteralRzlE_5storeACySSSgGSS_So14NSUserDefaultsCSgtcAFRszrlufC" => obuntu_sui_as_init_opt_string: app_storage_init_opt_string,
    "_$s7SwiftUI10AppStorageVAAs23ExpressibleByNilLiteralRzlE_5storeACySdSgGSS_So14NSUserDefaultsCSgtcAFRszrlufC" => obuntu_sui_as_init_opt_double: app_storage_init_opt_double,
    "_$s7SwiftUI10AppStorageVAAs23ExpressibleByNilLiteralRzlE_5storeACy10Foundation4DataVSgGSS_So14NSUserDefaultsCSgtcAIRszrlufC" => obuntu_sui_as_init_opt_data: app_storage_init_opt_data,
    "_$s7SwiftUI10AppStorageV12wrappedValuexvg" => obuntu_sui_as_get: app_storage_get,
    "_$s7SwiftUI10AppStorageV12wrappedValuexvs" => obuntu_sui_as_set: app_storage_set,
    "_$s7SwiftUI10AppStorageV14projectedValueAA7BindingVyxGvg" => obuntu_sui_as_projected: app_storage_projected,
    "_$s7SwiftUI14ObservedObjectV7WrapperV13dynamicMemberAA7BindingVyqd__Gs24ReferenceWritableKeyPathCyxqd__G_tcluig" => obuntu_sui_obs_member: object_member_binding,
    "_$s7SwiftUI8BindableVAARlzC11Observation10ObservableRzlE12wrappedValueACyxGx_tcfC" => obuntu_sui_bindable_init: bindable_init,
    "_$s7SwiftUI8BindableV12wrappedValuexvg" => obuntu_sui_bindable_get: bindable_get,
    "_$s7SwiftUI8BindableV14projectedValueACyxGvg" => obuntu_sui_bindable_projected: bindable_projected,
    "_$s7SwiftUI8BindableVAARlzClE13dynamicMemberAA7BindingVyqd__Gs24ReferenceWritableKeyPathCyxqd__G_tcluig" => obuntu_sui_bindable_member: bindable_member_binding,
    "_$s7SwiftUI12ScaledMetricV12wrappedValueACyxGx_tcfC" => obuntu_sui_scaled_init: scaled_metric_init,
    "_$s7SwiftUI12ScaledMetricV12wrappedValue10relativeToACyxGx_AA4FontV9TextStyleOtcfC" => obuntu_sui_scaled_init_rel: scaled_metric_init_rel,
    "_$s7SwiftUI12ScaledMetricV12wrappedValuexvg" => obuntu_sui_scaled_get: first_generic_field_get,
    "_$s7SwiftUI12GestureStateV12wrappedValueACyxGx_tcfC" => obuntu_sui_gstate_init: gesture_state_init,
    "_$s7SwiftUI12GestureStateV12wrappedValue16resetTransactionACyxGx_AA0H0VtcfC" => obuntu_sui_gstate_init_tx: gesture_state_init_tx,
    "_$s7SwiftUI12GestureStateV12wrappedValuexvg" => obuntu_sui_gstate_get: first_generic_field_get,
    "_$s7SwiftUI12GestureStateV14projectedValueACyxGvg" => obuntu_sui_gstate_proj: gesture_state_projected,
    "_$s7SwiftUI7BindingV13dynamicMemberACyqd__Gs15WritableKeyPathCyxqd__G_tcluig" => obuntu_sui_binding_member: binding_member,
    "_$s7SwiftUI5StateV12wrappedValueACyxGx_tcfC" => obuntu_sui_state_init: state_init,
    "_$s7SwiftUI9LazyStateV12wrappedValueACyxGxyXA_tcfC" => obuntu_sui_lazy_init: lazy_state_init,
    "_$s7SwiftUI10FocusStateVACySbGycSbRszrlufC" => obuntu_sui_focus_init_bool: focus_init_bool,
    "_$s7SwiftUI10FocusStateVACyqd__SgGycADRszSHRd__lufC" => obuntu_sui_focus_init_opt: focus_init_optional,
    "_$s7SwiftUI10FocusStateV12wrappedValuexvg" => obuntu_sui_focus_get: focus_get,
    "_$s7SwiftUI10FocusStateV12wrappedValuexvs" => obuntu_sui_focus_set: focus_set,
    "_$s7SwiftUI10FocusStateV14projectedValueAC7BindingVyx_Gvg" => obuntu_sui_focus_projected: focus_projected,
    "_$s7SwiftUI10FocusStateV7BindingV12wrappedValuexvg" => obuntu_sui_focus_binding_get: focus_binding_get,
    "_$s7SwiftUI10FocusStateV7BindingV12wrappedValuexvs" => obuntu_sui_focus_binding_set: focus_binding_set,
    "_$s7SwiftUI10FocusStateV7BindingV14projectedValueAEyx_Gvg" => obuntu_sui_focus_binding_projected: focus_binding_projected,
    "_$s7SwiftUI23AccessibilityFocusStateVACySbGycSbRszrlufC" => obuntu_sui_axfocus_init_bool: focus_init_bool,
    "_$s7SwiftUI23AccessibilityFocusStateVACyqd__SgGycADRszSHRd__lufC" => obuntu_sui_axfocus_init_opt: focus_init_optional,
    "_$s7SwiftUI23AccessibilityFocusStateV12wrappedValuexvg" => obuntu_sui_axfocus_get: focus_get,
    "_$s7SwiftUI23AccessibilityFocusStateV12wrappedValuexvs" => obuntu_sui_axfocus_set: focus_set,
    "_$s7SwiftUI23AccessibilityFocusStateV14projectedValueAC7BindingVyx_Gvg" => obuntu_sui_axfocus_projected: focus_projected,
    "_$s7SwiftUI23AccessibilityFocusStateV7BindingV12wrappedValuexvg" => obuntu_sui_axfocus_binding_get: focus_binding_get,
    "_$s7SwiftUI23AccessibilityFocusStateV7BindingV12wrappedValuexvs" => obuntu_sui_axfocus_binding_set: focus_binding_set,
    "_$s7SwiftUI23AccessibilityFocusStateV7BindingV14projectedValueAEyx_Gvg" => obuntu_sui_axfocus_binding_projected: focus_binding_projected,
    "_$s7SwiftUI9LazyStateV12wrappedValuexvg" => obuntu_sui_lazy_get: lazy_state_get,
    "_$s7SwiftUI9LazyStateV12wrappedValuexvs" => obuntu_sui_lazy_set: lazy_state_set,
    "_$s7SwiftUI9LazyStateV14projectedValueAA7BindingVyxGvg" => obuntu_sui_lazy_projected: lazy_state_projected,
    "_$s7SwiftUI5StateV12initialValueACyxGx_tcfC" => obuntu_sui_state_init_initial: state_init,
    "_$s7SwiftUI5StateV12wrappedValuexvg" => obuntu_sui_state_get: state_get,
    "_$s7SwiftUI5StateV12wrappedValuexvs" => obuntu_sui_state_set: state_set,
    "_$s7SwiftUI5StateV14projectedValueAA7BindingVyxGvg" => obuntu_sui_state_projected: state_projected,
    "_$s7SwiftUI7BindingV3get3setACyxGxyc_yxctcfC" => obuntu_sui_binding_get_set: binding_init_get_set,
    "_$s7SwiftUI7BindingV8constantyACyxGxFZ" => obuntu_sui_binding_constant: binding_constant,
    "_$s7SwiftUI7BindingV12wrappedValuexvg" => obuntu_sui_binding_get: binding_get,
    "_$s7SwiftUI7BindingV12wrappedValuexvs" => obuntu_sui_binding_set: binding_set,
    "_$s7SwiftUI7BindingV14projectedValueACyxGvg" => obuntu_sui_binding_projected: binding_projected,
}
