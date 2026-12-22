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
pub const FOCUS_STATE: &str = "7SwiftUI10FocusStateV";
const FOCUS_BINDING: &str = "7SwiftUI10FocusStateV7BindingV";

pub fn define_types() {
    define(STATE, "State", Layout::Generic(1, |a| vec![a[0], object_t()]));
    define(LAZY_STATE, "LazyState", Layout::Generic(1, |_| vec![object_t()]));
    // `FocusState<Value>`: `{ value: Value; location: AnyLocation<Value>?; resetValue: Value }`.
    define(FOCUS_STATE, "FocusState", Layout::Generic(1, |a| vec![a[0], object_t(), a[0]]));
    define(FOCUS_BINDING, "Binding", Layout::Generic(1, |a| vec![generic(FOCUS_STATE, a)]));
    define("7SwiftUI9LazyStateV7StorageO", "Storage", Layout::GenericEnum(1, |a| vec![a[0], crate::types::closure_t()], 0));
    define(BINDING, "Binding", Layout::Generic(1, |a| vec![object_t(), object_t(), a[0]]));
}

/// Where a `State` or `Binding` reads and writes its value.
pub enum Location {
    /// Storage owned by a hosting view.
    Stored { value: RefCell<Value>, host: u64 },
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

/// Persistent state storage: `(host, view path, field offset)` → location object.
fn storage() -> &'static Mutex<HashMap<(u64, Vec<u32>, usize), usize>> {
    static M: OnceLock<Mutex<HashMap<(u64, Vec<u32>, usize), usize>>> = OnceLock::new();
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
            crate::observed::link_state_object(host, path, offset, ptr + offset);
            continue;
        }
        if type_of(field_meta) == Some(LAZY_STATE) {
            link_lazy_state(host, path, offset, ptr + offset, arg(field_meta, 0));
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
        let key = (host, path.to_vec(), offset);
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
// `@State` with an initial value expression: a runtime object holding the closure that
// makes the first value, and once linked, the location the value lives in.

pub struct LazyState {
    initial: Closure,
    location: std::cell::Cell<usize>,
}

fn lazy(ptr: usize) -> Option<&'static LazyState> {
    get::<LazyState>(unsafe { *(ptr as *const usize) })
}

fn link_lazy_state(host: u64, path: &[u32], offset: usize, ptr: usize, value_type: usize) {
    let Some(ls) = lazy(ptr) else { return };
    if ls.location.get() != 0 {
        return;
    }
    let key = (host, path.to_vec(), offset);
    let loc = {
        let existing = storage().lock().unwrap().get(&key).copied();
        match existing {
            Some(l) => l,
            None => {
                let initial = Value::init_with(value_type, |buf| {
                    ls.initial.call(buf, &[], &[]);
                });
                let l = new_box(Location::Stored { value: RefCell::new(initial), host });
                storage().lock().unwrap().insert(key, l);
                l
            }
        }
    };
    ls.location.set(retain(loc));
}

/// `LazyState(wrappedValue:)`: the initial-value autoclosure (owned), `Value`.
extern "C" fn lazy_state_init(f: &mut SwiftFrame) {
    let initial = Closure { func: f.arg(0) as usize, ctx: f.arg(1) as usize };
    let obj = new_box(LazyState { initial, location: std::cell::Cell::new(0) });
    unsafe { *(f.indirect as *mut usize) = obj };
}

/// The location of a lazy state, made on first use when the view was never linked.
fn lazy_location(ptr: usize, value_type: usize) -> Option<&'static Location> {
    let ls = lazy(ptr)?;
    if ls.location.get() == 0 {
        let initial = Value::init_with(value_type, |buf| {
            ls.initial.call(buf, &[], &[]);
        });
        ls.location.set(new_box(Location::Constant(initial)));
    }
    location(ls.location.get())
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
    let loc = lazy(f.self_ as usize).map(|l| l.location.get()).unwrap_or(0);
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

/// `FocusState.projectedValue`: a `FocusState.Binding` wrapping a copy of the state.
extern "C" fn focus_projected(f: &mut SwiftFrame) {
    let meta = f.arg(0) as usize;
    obuntu_abi_swift::metadata::value_copy(meta as *const c_void, f.indirect as *mut u8, f.self_ as *const u8);
}

/// Reads the value of the `FocusState<V>.Binding` at `ptr` (type `binding_meta`).
pub fn focus_binding_read(ptr: usize, binding_meta: usize, dst: usize) {
    let state_meta = generic(FOCUS_STATE, &[arg(binding_meta, 0)]);
    let (value_ptr, value_type, loc) = focus_parts(ptr, state_meta);
    match loc {
        Some(l) => l.read(dst),
        None => obuntu_abi_swift::metadata::value_copy(value_type as *const c_void, dst as *mut u8, value_ptr as *const u8),
    }
}

/// Writes (copies) `src` through the `FocusState<V>.Binding` at `ptr`.
pub fn focus_binding_write(ptr: usize, binding_meta: usize, src: usize) {
    let state_meta = generic(FOCUS_STATE, &[arg(binding_meta, 0)]);
    if let (_, _, Some(l)) = focus_parts(ptr, state_meta) {
        l.write(src);
    }
}

/// Stores the focus state's reset value (`false` / `nil`: nothing focused).
pub fn focus_binding_reset(ptr: usize, binding_meta: usize) {
    let state_meta = generic(FOCUS_STATE, &[arg(binding_meta, 0)]);
    let offs = crate::core_types::field_offsets(state_meta);
    focus_binding_write(ptr, binding_meta, ptr + offs[2]);
}

/// `FocusState.Binding.wrappedValue` get/set: through the wrapped state.
extern "C" fn focus_binding_get(f: &mut SwiftFrame) {
    let state_meta = generic(FOCUS_STATE, &[arg(f.arg(0) as usize, 0)]);
    let (value_ptr, value_type, loc) = focus_parts(f.self_ as usize, state_meta);
    match loc {
        Some(l) => l.read(f.indirect as usize),
        None => obuntu_abi_swift::metadata::value_copy(value_type as *const c_void, f.indirect as *mut u8, value_ptr as *const u8),
    }
}

extern "C" fn focus_binding_set(f: &mut SwiftFrame) {
    let state_meta = generic(FOCUS_STATE, &[arg(f.arg(1) as usize, 0)]);
    let (_, value_type, loc) = focus_parts(f.self_ as usize, state_meta);
    if let Some(l) = loc {
        l.write(f.arg(0) as usize);
    }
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

fn binding_location(ptr: usize, meta: usize) -> (usize, usize, Option<&'static Location>) {
    let offs = crate::core_types::field_offsets(meta);
    let loc = unsafe { *((ptr + offs[1]) as *const usize) };
    (ptr + offs[2], arg(meta, 0), location(loc))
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

/// `ObservedObject.Wrapper[dynamicMember:]` / `Bindable[dynamicMember:]` getter: a binding
/// to a property of the model object. Key path, then the wrapper by value, which is just the
/// object. The key path carries the types, so none are passed.
extern "C" fn object_member_binding(f: &mut SwiftFrame) {
    let (kp, object) = (f.arg(0) as usize, f.arg(1) as usize);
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

/// `Binding[dynamicMember:]` getter: a binding to part of this binding's value. Key path,
/// `Self` (`Binding<Value>`), `Subject`; self by address.
extern "C" fn binding_member(f: &mut SwiftFrame) {
    let (kp, self_meta, value_type) = (f.arg(0) as usize, f.arg(1) as usize, f.arg(2) as usize);
    let offs = crate::core_types::field_offsets(self_meta);
    let parent_type = arg(self_meta, 0);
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
    let meta = f.arg(1) as usize;
    binding_write(f.self_ as usize, meta, f.arg(0) as usize);
    obuntu_abi_swift::metadata::value_destroy(arg(meta, 0) as *const c_void, f.arg(0) as *mut u8);
}

/// `Binding.projectedValue`: the binding itself.
extern "C" fn binding_projected(f: &mut SwiftFrame) {
    let meta = f.arg(0) as usize;
    obuntu_abi_swift::metadata::value_copy(meta as *const c_void, f.indirect as *mut u8, f.self_ as *const u8);
}

crate::swift_fns! {
    "_$s7SwiftUI14ObservedObjectV7WrapperV13dynamicMemberAA7BindingVyqd__Gs24ReferenceWritableKeyPathCyxqd__G_tcluig" => obuntu_sui_obs_member: object_member_binding,
    "_$s7SwiftUI8BindableVAARlzClE13dynamicMemberAA7BindingVyqd__Gs24ReferenceWritableKeyPathCyxqd__G_tcluig" => obuntu_sui_bindable_member: object_member_binding,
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
    "_$s7SwiftUI10FocusStateV7BindingV14projectedValueAEyx_Gvg" => obuntu_sui_focus_binding_projected: focus_projected,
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
