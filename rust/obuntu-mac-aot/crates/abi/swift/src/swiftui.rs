//! SwiftUI runtime overlay: `SwiftUI.App.main()`, `WindowGroup`, `View`, `Text`,
//! `VStack`/`HStack`/`ZStack`, `Button`, `Color`, `Image`, `NSHostingController`,
//! `NSHostingView`, `Environment`, `StateObject`, `ObservedObject`, `State`, `Binding`,
//! `FocusState`, `DeveloperToolsSupport`, and AppKit `NSApplication`/`NSWindow` bridging.

use crate::heap::{is_swift_allocated_object, swift_allocObject, swift_retain, SwiftHeapObject};
use crate::metadata::{
    alloc_nominal_descriptor, alloc_protocol_descriptor, alloc_type_metadata_with_vwt,
    make_class_existential_vwt, make_pod_vwt, metadata_size, metadata_vwt, register_mangled_type,
    swift_getGenericMetadata, MetadataResponse, NominalTypeDescriptor, ProtocolDescriptor,
    KIND_CLASS, KIND_STRUCT,
};
use crate::stdlib::SwiftString;
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_objc::runtime::{is_objc_instance, objc_getClass, objc_msgSend, objc_retain};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

#[inline]
pub(crate) fn sui_valid_ptr(addr: u64) -> bool {
    addr >= 0x10000 && addr < 0x0000_8000_0000_0000 && (addr & 7) == 0
}

fn retain_any_object(addr: u64) {
    if !sui_valid_ptr(addr) {
        return;
    }
    let p = addr as *mut c_void;
    if is_objc_instance(p) {
        objc_retain(p);
    } else if is_swift_allocated_object(p) {
        swift_retain(p as *mut SwiftHeapObject);
    }
}

// --- SwiftUI Hosting Descriptors ---

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum HostingKind {
    Controller = 1,
    View = 2,
}

pub struct HostingDescriptor {
    pub kind: HostingKind,
    pub root_view_type: String,
    pub title: Mutex<String>,
    pub width: Mutex<f64>,
    pub height: Mutex<f64>,
    pub state_slots: Mutex<Vec<usize>>,
    pub dirty: AtomicBool,
}

/// Metadata recorded for real AppKit `NSView` / `NSViewController` instances backing
/// `SwiftUI.NSHostingView<Content>` and `SwiftUI.NSHostingController<Content>`.
struct HostingRecord {
    root_view_bytes: Vec<u8>,
}

static HOSTING_RECORDS: OnceLock<Mutex<HashMap<usize, HostingRecord>>> = OnceLock::new();

fn hosting_records() -> &'static Mutex<HashMap<usize, HostingRecord>> {
    HOSTING_RECORDS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn create_hosting(
    kind: HostingKind,
    root_view_name: *const c_char,
    width: f64,
    height: f64,
) -> *mut HostingDescriptor {
    let view_type = if root_view_name.is_null() {
        "AnyView".to_owned()
    } else {
        unsafe { CStr::from_ptr(root_view_name).to_string_lossy().into_owned() }
    };
    Box::into_raw(Box::new(HostingDescriptor {
        kind,
        root_view_type: view_type,
        title: Mutex::new(String::new()),
        width: Mutex::new(width.max(0.0)),
        height: Mutex::new(height.max(0.0)),
        state_slots: Mutex::new(Vec::new()),
        dirty: AtomicBool::new(true),
    }))
}

pub extern "C" fn swiftui_hosting_controller_create(
    root_view_name: *const c_char,
    width: f64,
    height: f64,
) -> *mut HostingDescriptor {
    create_hosting(HostingKind::Controller, root_view_name, width, height)
}

pub extern "C" fn swiftui_hosting_view_create(
    root_view_name: *const c_char,
    width: f64,
    height: f64,
) -> *mut HostingDescriptor {
    create_hosting(HostingKind::View, root_view_name, width, height)
}

pub extern "C" fn swiftui_hosting_set_size(
    desc: *mut HostingDescriptor,
    width: f64,
    height: f64,
) {
    if desc.is_null() {
        return;
    }
    let d = unsafe { &*desc };
    *d.width.lock().unwrap() = width.max(0.0);
    *d.height.lock().unwrap() = height.max(0.0);
    d.dirty.store(true, Ordering::Release);
}

pub extern "C" fn swiftui_hosting_mark_dirty(desc: *mut HostingDescriptor, dirty: bool) {
    if !desc.is_null() {
        unsafe {
            (*desc).dirty.store(dirty, Ordering::Release);
        }
    }
}

pub extern "C" fn swiftui_hosting_is_dirty(desc: *const HostingDescriptor) -> bool {
    !desc.is_null() && unsafe { (*desc).dirty.load(Ordering::Acquire) }
}

pub extern "C" fn swiftui_hosting_release(desc: *mut HostingDescriptor) {
    if !desc.is_null() {
        unsafe {
            drop(Box::from_raw(desc));
        }
    }
}

// --- Real AppKit NSView / NSViewController Backing for NSHostingView / NSHostingController ---

fn alloc_objc_nsview() -> *mut c_void {
    let cls = objc_getClass(c"NSView".as_ptr()) as *mut c_void;
    if cls.is_null() {
        return std::ptr::null_mut();
    }
    let obj = objc_msgSend(cls, intern_sel("alloc"), 0, 0, 0, 0);
    if obj.is_null() {
        return std::ptr::null_mut();
    }
    objc_msgSend(obj, intern_sel("init"), 0, 0, 0, 0)
}

fn alloc_objc_nsview_controller() -> *mut c_void {
    let cls = objc_getClass(c"NSViewController".as_ptr()) as *mut c_void;
    if cls.is_null() {
        return std::ptr::null_mut();
    }
    let obj = objc_msgSend(cls, intern_sel("alloc"), 0, 0, 0, 0);
    if obj.is_null() {
        return std::ptr::null_mut();
    }
    let vc = objc_msgSend(obj, intern_sel("init"), 0, 0, 0, 0);
    if !vc.is_null() {
        let view = alloc_objc_nsview();
        if !view.is_null() {
            objc_msgSend(vc, intern_sel("setView:"), view as usize, 0, 0, 0);
        }
    }
    vc
}

fn root_view_meta_from_hosting_class(cls_meta: u64) -> usize {
    if !sui_valid_ptr(cls_meta) {
        return 0;
    }
    let arg0 = unsafe { *((cls_meta as usize + 0x10) as *const usize) };
    if sui_valid_ptr(arg0 as u64) {
        return arg0;
    }
    let arg_cls = unsafe { *((cls_meta as usize + 0x50) as *const usize) };
    if sui_valid_ptr(arg_cls as u64) {
        return arg_cls;
    }
    0
}

fn store_hosting_root_view(host_ptr: usize, root_view_ptr: u64, root_view_meta: usize) {
    let sz = if sui_valid_ptr(root_view_meta as u64) {
        metadata_size(root_view_meta as *const c_void).clamp(0, 4096)
    } else {
        16
    };
    let mut bytes = vec![0u8; sz];
    if sz > 0 && sui_valid_ptr(root_view_ptr) {
        unsafe {
            std::ptr::copy_nonoverlapping(root_view_ptr as *const u8, bytes.as_mut_ptr(), sz);
        }
    }
    hosting_records().lock().unwrap().insert(
        host_ptr,
        HostingRecord {
            root_view_bytes: bytes,
        },
    );
}

/// `NSHostingView.init(rootView:)` allocating (`tcfC`): returns a real AppKit `NSView*`
/// (falls back to `HostingDescriptor` only in unit tests without AppKit registered).
extern "C" fn body_hosting_view_init_alloc(f: &mut SwiftFrame) {
    let root_view_ptr = f.arg(0);
    let root_meta = root_view_meta_from_hosting_class(f.self_);
    let view = alloc_objc_nsview();
    let res = if !view.is_null() {
        store_hosting_root_view(view as usize, root_view_ptr, root_meta);
        view as u64
    } else {
        let name = CString::new("NSHostingView").unwrap();
        let h = swiftui_hosting_view_create(name.as_ptr(), 1024.0, 768.0) as u64;
        store_hosting_root_view(h as usize, root_view_ptr, root_meta);
        h
    };
    f.ret1(res);
}

/// `NSHostingView.init(rootView:)` designated (`tcfc`): initializes `self_` if already an
/// ObjC `NSView` subclass instance, otherwise allocates a real `NSView`.
extern "C" fn body_hosting_view_init_cfc(f: &mut SwiftFrame) {
    let root_view_ptr = f.arg(0);
    if sui_valid_ptr(f.self_) && is_objc_instance(f.self_ as *const c_void) {
        let inited = objc_msgSend(f.self_ as *mut c_void, intern_sel("init"), 0, 0, 0, 0);
        let ptr = if !inited.is_null() { inited as u64 } else { f.self_ };
        store_hosting_root_view(ptr as usize, root_view_ptr, 0);
        f.ret1(ptr);
        return;
    }
    body_hosting_view_init_alloc(f);
}

/// `NSHostingView.init(coder:rootView:)` (`tcfc`/`tcfC`): `arg(0)` = `NSCoder*`, `arg(1)` = `*const RootView`.
extern "C" fn body_hosting_view_init_coder(f: &mut SwiftFrame) {
    let root_view_ptr = f.arg(1);
    if sui_valid_ptr(f.self_) && is_objc_instance(f.self_ as *const c_void) {
        store_hosting_root_view(f.self_ as usize, root_view_ptr, 0);
        f.ret1(f.self_);
        return;
    }
    let view = alloc_objc_nsview();
    let res = if !view.is_null() {
        store_hosting_root_view(view as usize, root_view_ptr, 0);
        view as u64
    } else {
        0
    };
    f.ret1(res);
}

/// `NSHostingView.rootView` setter (`xvsTj`) / getter (`xvgTj`) / modify (`xvMTj`).
extern "C" fn body_hosting_view_set_root(f: &mut SwiftFrame) {
    if sui_valid_ptr(f.self_) {
        store_hosting_root_view(f.self_ as usize, f.arg(0), 0);
    }
}

extern "C" fn body_hosting_view_get_root(f: &mut SwiftFrame) {
    if sui_valid_ptr(f.self_) && sui_valid_ptr(f.indirect) {
        if let Some(rec) = hosting_records().lock().unwrap().get(&(f.self_ as usize)) {
            if !rec.root_view_bytes.is_empty() {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        rec.root_view_bytes.as_ptr(),
                        f.indirect as *mut u8,
                        rec.root_view_bytes.len(),
                    );
                }
            }
        }
    }
}

extern "C" fn body_hosting_view_modify_resume(_buf: *mut c_void, _abort: bool) {}

extern "C" fn body_hosting_view_modify_root(f: &mut SwiftFrame) {
    // Coroutine `modify` accessor returns `(resume_fn, value_ptr)` in `(rax, rdx)`.
    let value_ptr = if sui_valid_ptr(f.self_) {
        let mut map = hosting_records().lock().unwrap();
        let rec = map.entry(f.self_ as usize).or_insert_with(|| HostingRecord {
            root_view_bytes: vec![0u8; 64],
        });
        if rec.root_view_bytes.len() < 64 {
            rec.root_view_bytes.resize(64, 0);
        }
        rec.root_view_bytes.as_mut_ptr() as u64
    } else {
        static mut SCRATCH: [u64; 8] = [0; 8];
        (&raw mut SCRATCH) as u64
    };
    f.ret2(body_hosting_view_modify_resume as *const () as usize as u64, value_ptr);
}

/// `NSHostingController.init(rootView:)` allocating (`tcfC`): returns a real `NSViewController*`.
extern "C" fn body_hosting_controller_init_alloc(f: &mut SwiftFrame) {
    let root_view_ptr = f.arg(0);
    let root_meta = root_view_meta_from_hosting_class(f.self_);
    let vc = alloc_objc_nsview_controller();
    let res = if !vc.is_null() {
        store_hosting_root_view(vc as usize, root_view_ptr, root_meta);
        vc as u64
    } else {
        let name = CString::new("NSHostingController").unwrap();
        let h = swiftui_hosting_controller_create(name.as_ptr(), 1024.0, 768.0) as u64;
        store_hosting_root_view(h as usize, root_view_ptr, root_meta);
        h
    };
    f.ret1(res);
}

extern "C" fn body_hosting_controller_init_cfc(f: &mut SwiftFrame) {
    let root_view_ptr = f.arg(0);
    if sui_valid_ptr(f.self_) && is_objc_instance(f.self_ as *const c_void) {
        let inited = objc_msgSend(f.self_ as *mut c_void, intern_sel("init"), 0, 0, 0, 0);
        let ptr = if !inited.is_null() { inited as u64 } else { f.self_ };
        store_hosting_root_view(ptr as usize, root_view_ptr, 0);
        f.ret1(ptr);
        return;
    }
    body_hosting_controller_init_alloc(f);
}

extern "C" fn body_hosting_controller_init_coder(f: &mut SwiftFrame) {
    let root_view_ptr = f.arg(1);
    if sui_valid_ptr(f.self_) && is_objc_instance(f.self_ as *const c_void) {
        store_hosting_root_view(f.self_ as usize, root_view_ptr, 0);
        f.ret1(f.self_);
        return;
    }
    let vc = alloc_objc_nsview_controller();
    let res = if !vc.is_null() {
        store_hosting_root_view(vc as usize, root_view_ptr, 0);
        vc as u64
    } else {
        0
    };
    f.ret1(res);
}

// --- SwiftUI Property Wrappers: ObservedObject, StateObject, State, LazyState, Binding, FocusState, Environment ---

const STATE_BOX_MAGIC: u64 = 0x5355_4953_5441_5445; // "SUISTATE"
const BINDING_BOX_MAGIC: u64 = 0x5355_4942_494e_4447; // "SUIBINDG"

#[repr(C)]
struct SwiftUIStateBox {
    header: SwiftHeapObject,
    magic: u64,
    value_size: usize,
    value_meta: *const c_void,
    value_buf: *mut u8,
}

#[repr(C)]
struct SwiftUIBindingBox {
    header: SwiftHeapObject,
    magic: u64,
    value_size: usize,
    value_meta: *const c_void,
    value_buf: *mut u8,
    get_fn: u64,
    get_ctx: u64,
    set_fn: u64,
    set_ctx: u64,
}

fn alloc_state_box(val_ptr: u64, val_meta: *const c_void) -> *mut SwiftUIStateBox {
    let sz = if sui_valid_ptr(val_meta as u64) {
        metadata_size(val_meta).clamp(1, 65536)
    } else {
        16
    };
    let box_obj = swift_allocObject(
        swiftui_types().t_state.meta,
        std::mem::size_of::<SwiftUIStateBox>(),
        std::mem::align_of::<SwiftUIStateBox>() - 1,
    ) as *mut SwiftUIStateBox;
    if !box_obj.is_null() {
        let mut buf = vec![0u8; sz].into_boxed_slice();
        if sui_valid_ptr(val_ptr) {
            unsafe {
                std::ptr::copy_nonoverlapping(val_ptr as *const u8, buf.as_mut_ptr(), sz);
            }
        }
        let raw_buf = Box::into_raw(buf) as *mut u8;
        unsafe {
            (*box_obj).magic = STATE_BOX_MAGIC;
            (*box_obj).value_size = sz;
            (*box_obj).value_meta = val_meta;
            (*box_obj).value_buf = raw_buf;
        }
    }
    box_obj
}

fn alloc_binding_box(
    val_ptr: u64,
    val_meta: *const c_void,
    get_fn: u64,
    get_ctx: u64,
    set_fn: u64,
    set_ctx: u64,
) -> *mut SwiftUIBindingBox {
    let sz = if sui_valid_ptr(val_meta as u64) {
        metadata_size(val_meta).clamp(1, 65536)
    } else {
        16
    };
    let box_obj = swift_allocObject(
        swiftui_types().t_binding.meta,
        std::mem::size_of::<SwiftUIBindingBox>(),
        std::mem::align_of::<SwiftUIBindingBox>() - 1,
    ) as *mut SwiftUIBindingBox;
    if !box_obj.is_null() {
        let mut buf = vec![0u8; sz].into_boxed_slice();
        if sui_valid_ptr(val_ptr) {
            unsafe {
                std::ptr::copy_nonoverlapping(val_ptr as *const u8, buf.as_mut_ptr(), sz);
            }
        }
        let raw_buf = Box::into_raw(buf) as *mut u8;
        unsafe {
            (*box_obj).magic = BINDING_BOX_MAGIC;
            (*box_obj).value_size = sz;
            (*box_obj).value_meta = val_meta;
            (*box_obj).value_buf = raw_buf;
            (*box_obj).get_fn = get_fn;
            (*box_obj).get_ctx = get_ctx;
            (*box_obj).set_fn = set_fn;
            (*box_obj).set_ctx = set_ctx;
        }
    }
    box_obj
}

/// `ObservedObject.init(wrappedValue:)` (`_$s7SwiftUI14ObservedObjectV12wrappedValueACyxGx_tcfC`).
/// Verified in Sketch `0x1001cfc46`: `arg(0)` = object (`ObservableObject` class ref),
/// `arg(1)` = `ObjectType` meta, `arg(2)` = `ObservableObject` WT.
/// Returns 16B direct in `(rax, rdx)` — NEVER writes to `f.indirect`!
extern "C" fn body_observed_object_init(f: &mut SwiftFrame) {
    let obj = f.arg(0);
    let meta = f.arg(1);
    retain_any_object(obj);
    f.ret2(obj, meta);
}

/// `ObservedObject.wrappedValue.getter` (`_$s7SwiftUI14ObservedObjectV12wrappedValuexvg`).
/// Non-mutating getter on 2-word `ObservedObject`: `self` is `(arg(0), arg(1))` = `(obj, meta)`.
extern "C" fn body_observed_object_wrapped_get(f: &mut SwiftFrame) {
    let obj = f.arg(0);
    retain_any_object(obj);
    f.ret1(obj);
}

/// `ObservedObject.projectedValue.getter` (`_$s7SwiftUI14ObservedObjectV14projectedValueAC7WrapperVyx_Gvg`).
/// Verified in Sketch `0x1002d35cb`: `arg(0)` = `obj`, `arg(1)` = `word1`, `arg(2)` = `meta`, `arg(3)` = `wt`.
/// Returns 1-word `ObservedObject.Wrapper` (`obj`) directly in `rax`.
extern "C" fn body_observed_object_projected_get(f: &mut SwiftFrame) {
    let obj = f.arg(0);
    retain_any_object(obj);
    f.ret1(obj);
}

/// `ObservedObject.Wrapper.subscript(dynamicMember:)` / `Bindable.subscript(dynamicMember:)`:
/// `arg(0)` = `ReferenceWritableKeyPath`, `self` = `obj` (in `arg(1)` or `f.self_`).
/// Returns `Binding<Subject>` (24B direct or indirect).
extern "C" fn body_wrapper_dynamic_member(f: &mut SwiftFrame) {
    let kp = f.arg(0);
    let obj = if sui_valid_ptr(f.self_) { f.self_ } else { f.arg(1) };
    let b = alloc_binding_box(0, std::ptr::null(), obj, kp, 0, 0) as u64;
    f.ret4(b, 0, 0, 0);
}

/// `StateObject.init(wrappedValue: @autoclosure () -> ObjectType)`:
/// `arg(0)` = thunk fn, `arg(1)` = thunk ctx, `arg(2)` = meta, `arg(3)` = WT.
/// Evaluates the autoclosure immediately so `wrappedValue` holds the real object!
/// Returns 24B `(obj, meta, 0)` in `(rax, rdx, rcx)`.
extern "C" fn body_state_object_init(f: &mut SwiftFrame) {
    let thunk_fn = f.arg(0);
    let thunk_ctx = f.arg(1);
    let meta = f.arg(2);
    let mut obj = 0u64;
    #[cfg(target_arch = "x86_64")]
    if sui_valid_ptr(thunk_fn) {
        let (r0, _, _) = crate::swiftcc::call_swift_closure(thunk_fn, thunk_ctx, 0, 0);
        obj = r0;
    }
    retain_any_object(obj);
    f.ret4(obj, meta, 0, 0);
}

/// `StateObject.wrappedValue.getter` (`_$s7SwiftUI11StateObjectV12wrappedValuexvg`):
/// Verified in Sketch `0x1002f8689`: `arg(0..3)` = 3 words of `StateObject`, `arg(3)` = meta, `arg(4)` = wt.
/// Returns `ObjectType` class ref in `rax`.
extern "C" fn body_state_object_wrapped_get(f: &mut SwiftFrame) {
    let obj = f.arg(0);
    retain_any_object(obj);
    f.ret1(obj);
}

/// `StateObject.projectedValue.getter`: returns `ObservedObject.Wrapper` (`obj`) in `rax`.
extern "C" fn body_state_object_projected_get(f: &mut SwiftFrame) {
    let obj = f.arg(0);
    retain_any_object(obj);
    f.ret1(obj);
}

/// `State.init(wrappedValue:)` / `State.init(initialValue:)` / `GestureState.init(wrappedValue:)`:
/// `arg(0)` = `*const Value`, `arg(1)` = `Value` metadata.
/// Returns 16B `(box_ptr, val_meta)` directly in `(rax, rdx)` (or writes to `f.indirect` if generic).
extern "C" fn body_state_init(f: &mut SwiftFrame) {
    let val_ptr = f.arg(0);
    let val_meta = f.arg(1) as *const c_void;
    let bx = alloc_state_box(val_ptr, val_meta) as u64;
    if sui_valid_ptr(f.indirect) {
        unsafe {
            let out = f.indirect as *mut [u64; 2];
            (*out)[0] = bx;
            (*out)[1] = val_meta as u64;
        }
    }
    f.ret2(bx, val_meta as u64);
}

/// `LazyState.init(wrappedValue: @autoclosure () -> Value)`
extern "C" fn body_lazy_state_init(f: &mut SwiftFrame) {
    let bx = alloc_state_box(0, f.arg(2) as *const c_void) as u64;
    if sui_valid_ptr(f.indirect) {
        unsafe {
            let out = f.indirect as *mut [u64; 2];
            (*out)[0] = bx;
            (*out)[1] = f.arg(2);
        }
    }
    f.ret2(bx, f.arg(2));
}

fn extract_state_box(f: &SwiftFrame) -> Option<&'static SwiftUIStateBox> {
    for cand in [f.self_, f.arg(0)] {
        if sui_valid_ptr(cand) {
            // Check direct pointer to box
            let direct = unsafe { &*(cand as *const SwiftUIStateBox) };
            if direct.magic == STATE_BOX_MAGIC {
                return Some(direct);
            }
            // Check indirect pointer to State struct whose word0 is box ptr
            let inner = unsafe { *(cand as *const u64) };
            if sui_valid_ptr(inner) {
                let boxed = unsafe { &*(inner as *const SwiftUIStateBox) };
                if boxed.magic == STATE_BOX_MAGIC {
                    return Some(boxed);
                }
            }
        }
    }
    None
}

/// `State.wrappedValue.getter` / `LazyState.wrappedValue.getter`
extern "C" fn body_state_wrapped_get(f: &mut SwiftFrame) {
    if let Some(bx) = extract_state_box(f) {
        if sui_valid_ptr(bx.value_buf as u64) && bx.value_size > 0 {
            if sui_valid_ptr(f.indirect) {
                unsafe {
                    std::ptr::copy_nonoverlapping(bx.value_buf, f.indirect as *mut u8, bx.value_size);
                }
            }
            let w0 = if bx.value_size >= 8 {
                unsafe { *(bx.value_buf as *const u64) }
            } else {
                unsafe { *bx.value_buf as u64 }
            };
            f.ret1(w0);
            return;
        }
    }
    if sui_valid_ptr(f.indirect) {
        unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, 16); }
    }
    f.ret1(0);
}

/// `State.wrappedValue.setter` / `LazyState.wrappedValue.setter`
extern "C" fn body_state_wrapped_set(f: &mut SwiftFrame) {
    let new_val_ptr = f.arg(0);
    if let Some(bx) = extract_state_box(f) {
        if sui_valid_ptr(bx.value_buf as u64) && sui_valid_ptr(new_val_ptr) && bx.value_size > 0 {
            unsafe {
                std::ptr::copy_nonoverlapping(new_val_ptr as *const u8, bx.value_buf, bx.value_size);
            }
        }
    }
}

/// `State.projectedValue.getter` / `LazyState.projectedValue.getter` -> `Binding<Value>`
extern "C" fn body_state_projected_get(f: &mut SwiftFrame) {
    let bx_ptr = extract_state_box(f).map(|b| b as *const SwiftUIStateBox as u64).unwrap_or(0);
    let b = if bx_ptr != 0 {
        let st = unsafe { &*(bx_ptr as *const SwiftUIStateBox) };
        alloc_binding_box(st.value_buf as u64, st.value_meta, bx_ptr, 0, 0, 0) as u64
    } else {
        alloc_binding_box(0, std::ptr::null(), 0, 0, 0, 0) as u64
    };
    f.ret4(b, 0, 0, 0);
}

/// `Binding.init(get:set:)` (`_$s7SwiftUI7BindingV3get3setACyxGxyc_yxctcfC`)
extern "C" fn body_binding_init_get_set(f: &mut SwiftFrame) {
    let b = alloc_binding_box(0, f.arg(4) as *const c_void, f.arg(0), f.arg(1), f.arg(2), f.arg(3)) as u64;
    f.ret4(b, 0, 0, 0);
}

/// `Binding.constant(_:)` (`_$s7SwiftUI7BindingV8constantyACyxGxFZ`)
extern "C" fn body_binding_constant(f: &mut SwiftFrame) {
    let b = alloc_binding_box(f.arg(0), f.arg(1) as *const c_void, 0, 0, 0, 0) as u64;
    f.ret4(b, 0, 0, 0);
}

fn extract_binding_box(f: &SwiftFrame) -> Option<&'static SwiftUIBindingBox> {
    for cand in [f.self_, f.arg(0), f.arg(1)] {
        if sui_valid_ptr(cand) {
            let direct = unsafe { &*(cand as *const SwiftUIBindingBox) };
            if direct.magic == BINDING_BOX_MAGIC {
                return Some(direct);
            }
            let inner = unsafe { *(cand as *const u64) };
            if sui_valid_ptr(inner) {
                let boxed = unsafe { &*(inner as *const SwiftUIBindingBox) };
                if boxed.magic == BINDING_BOX_MAGIC {
                    return Some(boxed);
                }
            }
        }
    }
    None
}

/// `Binding.wrappedValue.getter`
extern "C" fn body_binding_wrapped_get(f: &mut SwiftFrame) {
    if let Some(bx) = extract_binding_box(f) {
        if sui_valid_ptr(bx.value_buf as u64) && bx.value_size > 0 {
            if sui_valid_ptr(f.indirect) {
                unsafe {
                    std::ptr::copy_nonoverlapping(bx.value_buf, f.indirect as *mut u8, bx.value_size);
                }
            }
            let w0 = if bx.value_size >= 8 {
                unsafe { *(bx.value_buf as *const u64) }
            } else {
                unsafe { *bx.value_buf as u64 }
            };
            f.ret1(w0);
            return;
        }
    }
    if sui_valid_ptr(f.indirect) {
        unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, 16); }
    }
    f.ret1(0);
}

/// `Binding.wrappedValue.setter`
extern "C" fn body_binding_wrapped_set(f: &mut SwiftFrame) {
    let new_val_ptr = f.arg(0);
    if let Some(bx) = extract_binding_box(f) {
        if sui_valid_ptr(bx.value_buf as u64) && sui_valid_ptr(new_val_ptr) && bx.value_size > 0 {
            unsafe {
                std::ptr::copy_nonoverlapping(new_val_ptr as *const u8, bx.value_buf, bx.value_size);
            }
        }
    }
}

/// `Binding.projectedValue.getter` -> returns self binding
extern "C" fn body_binding_projected_get(f: &mut SwiftFrame) {
    f.ret4(f.arg(0), f.arg(1), f.arg(2), 0);
}

/// `FocusState.init()` (verified in Sketch `0x10034b087`: returns `(al=0, rdx=0, cl=0)`).
extern "C" fn body_focus_state_init(f: &mut SwiftFrame) {
    f.ret4(0, 0, 0, 0);
}

extern "C" fn body_focus_state_get(f: &mut SwiftFrame) {
    if sui_valid_ptr(f.indirect) {
        unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, 16); }
    }
    f.ret1(0);
}

extern "C" fn body_focus_state_set(_f: &mut SwiftFrame) {}

/// `Environment.init(_:)` (verified in Sketch `0x100aa45e9`: returns `(rax=arg(0), edx=0)`).
extern "C" fn body_environment_init(f: &mut SwiftFrame) {
    f.ret2(f.arg(0), 0);
}

extern "C" fn body_environment_wrapped_get(f: &mut SwiftFrame) {
    if sui_valid_ptr(f.indirect) {
        unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, 16); }
    }
    f.ret1(0);
}

/// `Bindable.init(wrappedValue:)` -> returns `arg(0)`
extern "C" fn body_bindable_init(f: &mut SwiftFrame) {
    let obj = f.arg(0);
    retain_any_object(obj);
    f.ret1(obj);
}

// --- SwiftUI App.main() & AppKit NSApplication/NSWindow Bridge ---

static APP_LAUNCH_COUNT: AtomicUsize = AtomicUsize::new(0);
static LAST_APP_META: AtomicUsize = AtomicUsize::new(0);
static ACTIVE_APP_HOST: AtomicUsize = AtomicUsize::new(0);

/// `SwiftUI.App.main()` (`_$s7SwiftUI3AppPAAE4mainyyFZ`).
/// Bootstraps an `NSHostingController`/`NSHostingView` scene into AppKit's
/// `NSApplication` and `NSWindow` when AppKit classes are registered in `obuntu-abi-objc`.
pub extern "C" fn swiftui_app_main(app_meta: *const c_void, _app_witness_table: *const c_void) {
    LAST_APP_META.store(app_meta as usize, Ordering::Release);
    APP_LAUNCH_COUNT.fetch_add(1, Ordering::AcqRel);

    let root_name = CString::new("SwiftUIAppRoot").unwrap();
    let host = swiftui_hosting_controller_create(root_name.as_ptr(), 1024.0, 768.0);
    let prev = ACTIVE_APP_HOST.swap(host as usize, Ordering::AcqRel);
    if prev != 0 {
        swiftui_hosting_release(prev as *mut HostingDescriptor);
    }

    let app_cls_name = CString::new("NSApplication").unwrap();
    let app_cls = objc_getClass(app_cls_name.as_ptr()) as *mut c_void;
    if app_cls.is_null() {
        return;
    }

    let app = objc_msgSend(app_cls, intern_sel("sharedApplication"), 0, 0, 0, 0);
    if app.is_null() {
        return;
    }
    objc_msgSend(app, intern_sel("setActivationPolicy:"), 0, 0, 0, 0);

    let win_cls_name = CString::new("NSWindow").unwrap();
    let win_cls = objc_getClass(win_cls_name.as_ptr()) as *mut c_void;
    if !win_cls.is_null() {
        let win_alloc = objc_msgSend(win_cls, intern_sel("alloc"), 0, 0, 0, 0);
        let win = objc_msgSend(win_alloc, intern_sel("init"), 0, 0, 0, 0);
        if !win.is_null() {
            objc_msgSend(win, intern_sel("makeKeyAndOrderFront:"), 0, 0, 0, 0);
        }
    }

    objc_msgSend(app, intern_sel("finishLaunching"), 0, 0, 0, 0);
    objc_msgSend(app, intern_sel("run"), 0, 0, 0, 0);
}

pub fn swiftui_app_launch_count() -> usize {
    APP_LAUNCH_COUNT.load(Ordering::Acquire)
}

pub fn swiftui_last_launched_app_meta() -> *const c_void {
    LAST_APP_META.load(Ordering::Acquire) as *const c_void
}

// --- Core SwiftUI Value Representations ---

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwiftUIColor {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SwiftUIText {
    pub content: SwiftString,
}

pub extern "C" fn swiftui_text_init_string(s: SwiftString) -> SwiftUIText {
    SwiftUIText { content: s }
}

pub extern "C" fn swiftui_color_red() -> SwiftUIColor {
    SwiftUIColor { r: 1.0, g: 0.23, b: 0.19, a: 1.0 }
}
pub extern "C" fn swiftui_color_blue() -> SwiftUIColor {
    SwiftUIColor { r: 0.0, g: 0.48, b: 1.0, a: 1.0 }
}
pub extern "C" fn swiftui_color_green() -> SwiftUIColor {
    SwiftUIColor { r: 0.20, g: 0.78, b: 0.35, a: 1.0 }
}
pub extern "C" fn swiftui_color_black() -> SwiftUIColor {
    SwiftUIColor { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }
}
pub extern "C" fn swiftui_color_white() -> SwiftUIColor {
    SwiftUIColor { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }
}
pub extern "C" fn swiftui_color_clear() -> SwiftUIColor {
    SwiftUIColor { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }
}
pub extern "C" fn swiftui_color_accent() -> SwiftUIColor {
    SwiftUIColor { r: 0.0, g: 0.48, b: 1.0, a: 1.0 }
}
pub extern "C" fn swiftui_color_primary() -> SwiftUIColor {
    SwiftUIColor { r: 0.1, g: 0.1, b: 0.1, a: 1.0 }
}
pub extern "C" fn swiftui_color_secondary() -> SwiftUIColor {
    SwiftUIColor { r: 0.5, g: 0.5, b: 0.5, a: 1.0 }
}
pub extern "C" fn swiftui_color_gray() -> SwiftUIColor {
    SwiftUIColor { r: 0.56, g: 0.56, b: 0.58, a: 1.0 }
}
pub extern "C" fn swiftui_color_orange() -> SwiftUIColor {
    SwiftUIColor { r: 1.0, g: 0.58, b: 0.0, a: 1.0 }
}
pub extern "C" fn swiftui_color_yellow() -> SwiftUIColor {
    SwiftUIColor { r: 1.0, g: 0.80, b: 0.0, a: 1.0 }
}

pub extern "C" fn swiftui_window_group_init(
    _content_fn: *const c_void,
    _content_ctx: *mut c_void,
    _content_meta: *const c_void,
) -> *mut HostingDescriptor {
    let name = CString::new("WindowGroup").unwrap();
    swiftui_hosting_controller_create(name.as_ptr(), 1024.0, 768.0)
}

pub extern "C" fn swiftui_hosting_controller_init_root(
    _root_view: *const c_void,
    _view_meta: *const c_void,
) -> *mut HostingDescriptor {
    let name = CString::new("NSHostingController").unwrap();
    swiftui_hosting_controller_create(name.as_ptr(), 1024.0, 768.0)
}

pub extern "C" fn swiftui_hosting_view_init_root(
    _root_view: *const c_void,
    _view_meta: *const c_void,
) -> *mut HostingDescriptor {
    let name = CString::new("NSHostingView").unwrap();
    swiftui_hosting_view_create(name.as_ptr(), 1024.0, 768.0)
}

// --- SwiftUI Type Metadata & Protocol Descriptors ---

#[derive(Clone, Copy)]
pub struct SwiftUITypeRecord {
    pub meta: *const c_void,
    pub desc: *const NominalTypeDescriptor,
}

unsafe impl Sync for SwiftUITypeRecord {}
unsafe impl Send for SwiftUITypeRecord {}

pub struct SwiftUITypes {
    pub p_app: *const ProtocolDescriptor,
    pub p_scene: *const ProtocolDescriptor,
    pub p_view: *const ProtocolDescriptor,
    pub p_view_modifier: *const ProtocolDescriptor,
    pub t_window_group: SwiftUITypeRecord,
    pub t_text: SwiftUITypeRecord,
    pub t_vstack: SwiftUITypeRecord,
    pub t_hstack: SwiftUITypeRecord,
    pub t_zstack: SwiftUITypeRecord,
    pub t_button: SwiftUITypeRecord,
    pub t_color: SwiftUITypeRecord,
    pub t_image: SwiftUITypeRecord,
    pub t_hosting_controller: SwiftUITypeRecord,
    pub t_hosting_view: SwiftUITypeRecord,
    pub t_environment: SwiftUITypeRecord,
    pub t_state_object: SwiftUITypeRecord,
    pub t_observed_object: SwiftUITypeRecord,
    pub t_state: SwiftUITypeRecord,
    pub t_binding: SwiftUITypeRecord,
    pub t_any_view: SwiftUITypeRecord,
    pub t_empty_view: SwiftUITypeRecord,
    pub t_tuple_view: SwiftUITypeRecord,
    pub t_group: SwiftUITypeRecord,
    pub t_modified_content: SwiftUITypeRecord,
    pub t_image_resource: SwiftUITypeRecord,
    pub t_color_resource: SwiftUITypeRecord,
}

unsafe impl Sync for SwiftUITypes {}
unsafe impl Send for SwiftUITypes {}

pub(crate) fn make_sui_type(
    mangled: &str,
    name: &'static str,
    kind: usize,
    size: usize,
    align: usize,
) -> SwiftUITypeRecord {
    let flags = if kind == KIND_CLASS { 0x0000_0050 } else { 0x0000_0051 };
    let desc = alloc_nominal_descriptor(flags, name);
    let vwt = if kind == KIND_CLASS {
        make_class_existential_vwt(8)
    } else {
        make_pod_vwt(size, align)
    };
    let meta = alloc_type_metadata_with_vwt(vwt, kind, desc as *const c_void, 0, 0);
    register_mangled_type(mangled, meta);
    SwiftUITypeRecord { meta, desc }
}

static SWIFTUI_TYPES: OnceLock<SwiftUITypes> = OnceLock::new();

pub fn swiftui_types() -> &'static SwiftUITypes {
    SWIFTUI_TYPES.get_or_init(|| SwiftUITypes {
        p_app: alloc_protocol_descriptor("App", 3),
        p_scene: alloc_protocol_descriptor("Scene", 2),
        p_view: alloc_protocol_descriptor("View", 5),
        p_view_modifier: alloc_protocol_descriptor("ViewModifier", 3),
        t_window_group: make_sui_type("7SwiftUI11WindowGroupV", "WindowGroup", KIND_STRUCT, 24, 8),
        t_text: make_sui_type("7SwiftUI4TextV", "Text", KIND_STRUCT, 32, 8),
        t_vstack: make_sui_type("7SwiftUI6VStackV", "VStack", KIND_STRUCT, 24, 8),
        t_hstack: make_sui_type("7SwiftUI6HStackV", "HStack", KIND_STRUCT, 24, 8),
        t_zstack: make_sui_type("7SwiftUI6ZStackV", "ZStack", KIND_STRUCT, 24, 8),
        t_button: make_sui_type("7SwiftUI6ButtonV", "Button", KIND_STRUCT, 24, 8),
        t_color: make_sui_type("7SwiftUI5ColorV", "Color", KIND_STRUCT, 16, 4),
        t_image: make_sui_type("7SwiftUI5ImageV", "Image", KIND_STRUCT, 16, 8),
        t_hosting_controller: make_sui_type("7SwiftUI19NSHostingControllerC", "NSHostingController", KIND_CLASS, 32, 8),
        t_hosting_view: make_sui_type("7SwiftUI13NSHostingViewC", "NSHostingView", KIND_CLASS, 32, 8),
        t_environment: make_sui_type("7SwiftUI11EnvironmentV", "Environment", KIND_STRUCT, 16, 8),
        t_state_object: make_sui_type("7SwiftUI11StateObjectV", "StateObject", KIND_STRUCT, 24, 8),
        t_observed_object: make_sui_type("7SwiftUI14ObservedObjectV", "ObservedObject", KIND_STRUCT, 16, 8),
        t_state: make_sui_type("7SwiftUI5StateV", "State", KIND_STRUCT, 16, 8),
        t_binding: make_sui_type("7SwiftUI7BindingV", "Binding", KIND_STRUCT, 24, 8),
        t_any_view: make_sui_type("7SwiftUI7AnyViewV", "AnyView", KIND_STRUCT, 16, 8),
        t_empty_view: make_sui_type("7SwiftUI9EmptyViewV", "EmptyView", KIND_STRUCT, 0, 1),
        t_tuple_view: make_sui_type("7SwiftUI9TupleViewV", "TupleView", KIND_STRUCT, 24, 8),
        t_group: make_sui_type("7SwiftUI5GroupV", "Group", KIND_STRUCT, 16, 8),
        t_modified_content: make_sui_type("7SwiftUI15ModifiedContentV", "ModifiedContent", KIND_STRUCT, 32, 8),
        t_image_resource: make_sui_type("21DeveloperToolsSupport13ImageResourceV", "ImageResource", KIND_STRUCT, 24, 8),
        t_color_resource: make_sui_type("21DeveloperToolsSupport13ColorResourceV", "ColorResource", KIND_STRUCT, 24, 8),
    })
}

macro_rules! def_sui_accessor {
    ($fn_name:ident, $field:ident) => {
        pub extern "C" fn $fn_name(_request: usize) -> MetadataResponse {
            MetadataResponse {
                value: swiftui_types().$field.meta,
                state: 0,
            }
        }
    };
}

macro_rules! def_sui_gen1_accessor {
    ($fn_name:ident, $field:ident) => {
        pub extern "C" fn $fn_name(request: usize, arg0: *const c_void) -> MetadataResponse {
            if arg0.is_null() {
                return MetadataResponse {
                    value: swiftui_types().$field.meta,
                    state: 0,
                };
            }
            let args = [arg0, std::ptr::null()];
            swift_getGenericMetadata(
                request,
                args.as_ptr(),
                swiftui_types().$field.desc as *const c_void,
            )
        }
    };
}

def_sui_accessor!(ma_text, t_text);
def_sui_accessor!(ma_color, t_color);
def_sui_accessor!(ma_image, t_image);
def_sui_accessor!(ma_any_view, t_any_view);
def_sui_accessor!(ma_empty_view, t_empty_view);
def_sui_accessor!(ma_image_resource, t_image_resource);
def_sui_accessor!(ma_color_resource, t_color_resource);

def_sui_gen1_accessor!(ma_window_group, t_window_group);
def_sui_gen1_accessor!(ma_vstack, t_vstack);
def_sui_gen1_accessor!(ma_hstack, t_hstack);
def_sui_gen1_accessor!(ma_zstack, t_zstack);
def_sui_gen1_accessor!(ma_button, t_button);
def_sui_gen1_accessor!(ma_environment, t_environment);
def_sui_gen1_accessor!(ma_state_object, t_state_object);
def_sui_gen1_accessor!(ma_observed_object, t_observed_object);
def_sui_gen1_accessor!(ma_tuple_view, t_tuple_view);
def_sui_gen1_accessor!(ma_group, t_group);

pub extern "C" fn ma_modified_content(
    request: usize,
    content: *const c_void,
    modifier: *const c_void,
) -> MetadataResponse {
    if content.is_null() && modifier.is_null() {
        return MetadataResponse {
            value: swiftui_types().t_modified_content.meta,
            state: 0,
        };
    }
    let args = [content, modifier];
    swift_getGenericMetadata(
        request,
        args.as_ptr(),
        swiftui_types().t_modified_content.desc as *const c_void,
    )
}

pub extern "C" fn swiftui_hosting_controller_meta_accessor(
    request: usize,
    root_view: *const c_void,
) -> MetadataResponse {
    if !sui_valid_ptr(root_view as u64) {
        return MetadataResponse {
            value: swiftui_types().t_hosting_controller.meta,
            state: 0,
        };
    }
    let args = [root_view, std::ptr::null()];
    swift_getGenericMetadata(
        request,
        args.as_ptr(),
        swiftui_types().t_hosting_controller.desc as *const c_void,
    )
}

pub extern "C" fn swiftui_hosting_view_meta_accessor(
    request: usize,
    root_view: *const c_void,
) -> MetadataResponse {
    if !sui_valid_ptr(root_view as u64) {
        return MetadataResponse {
            value: swiftui_types().t_hosting_view.meta,
            state: 0,
        };
    }
    let args = [root_view, std::ptr::null()];
    swift_getGenericMetadata(
        request,
        args.as_ptr(),
        swiftui_types().t_hosting_view.desc as *const c_void,
    )
}

pub extern "C" fn swiftui_state_meta_accessor(
    request: usize,
    arg0: *const c_void,
) -> MetadataResponse {
    if !sui_valid_ptr(arg0 as u64) {
        return MetadataResponse {
            value: swiftui_types().t_state.meta,
            state: 0,
        };
    }
    let args = [arg0, std::ptr::null()];
    swift_getGenericMetadata(
        request,
        args.as_ptr(),
        swiftui_types().t_state.desc as *const c_void,
    )
}

pub extern "C" fn swiftui_binding_meta_accessor(
    request: usize,
    arg0: *const c_void,
) -> MetadataResponse {
    if !sui_valid_ptr(arg0 as u64) {
        return MetadataResponse {
            value: swiftui_types().t_binding.meta,
            state: 0,
        };
    }
    let args = [arg0, std::ptr::null()];
    swift_getGenericMetadata(
        request,
        args.as_ptr(),
        swiftui_types().t_binding.desc as *const c_void,
    )
}

fn make_conformance_stub(proto: *const ProtocolDescriptor, desc: *const NominalTypeDescriptor) -> usize {
    Box::into_raw(Box::new([proto as usize, desc as usize, 0usize, 0usize])) as usize
}

fn register_sui_triple(
    syms: &mut HashMap<&'static str, usize>,
    ma_sym: &'static str,
    mn_sym: &'static str,
    n_sym: &'static str,
    rec: SwiftUITypeRecord,
    ma_addr: usize,
) {
    syms.insert(ma_sym, ma_addr);
    syms.insert(mn_sym, rec.desc as usize);
    syms.insert(n_sym, rec.meta as usize);
}

pub fn register_swiftui_symbols(syms: &mut HashMap<&'static str, usize>) {
    let st = swiftui_types();

    // Protocols & protocol requirements
    syms.insert("_$s7SwiftUI3AppMp", st.p_app as usize);
    syms.insert("_$s7SwiftUI5SceneMp", st.p_scene as usize);
    syms.insert("_$s7SwiftUI4ViewMp", st.p_view as usize);
    syms.insert("_$s7SwiftUI12ViewModifierMp", st.p_view_modifier as usize);
    syms.insert("_$s7SwiftUI4ViewP4BodyAC_AaBTn", st.p_view as usize);
    syms.insert("_$s7SwiftUI4ViewP4body4BodyQzvgTq", st.p_view as usize);

    // App.main() entry point
    syms.insert("_$s7SwiftUI3AppPAAE4mainyyFZ", swiftui_app_main as *const () as usize);

    // Type metadata (*Ma, *Mn, *N)
    register_sui_triple(syms, "_$s7SwiftUI11WindowGroupVMa", "_$s7SwiftUI11WindowGroupVMn", "_$s7SwiftUI11WindowGroupVN", st.t_window_group, ma_window_group as *const () as usize);
    register_sui_triple(syms, "_$s7SwiftUI4TextVMa", "_$s7SwiftUI4TextVMn", "_$s7SwiftUI4TextVN", st.t_text, ma_text as *const () as usize);
    register_sui_triple(syms, "_$s7SwiftUI6VStackVMa", "_$s7SwiftUI6VStackVMn", "_$s7SwiftUI6VStackVN", st.t_vstack, ma_vstack as *const () as usize);
    register_sui_triple(syms, "_$s7SwiftUI6HStackVMa", "_$s7SwiftUI6HStackVMn", "_$s7SwiftUI6HStackVN", st.t_hstack, ma_hstack as *const () as usize);
    register_sui_triple(syms, "_$s7SwiftUI6ZStackVMa", "_$s7SwiftUI6ZStackVMn", "_$s7SwiftUI6ZStackVN", st.t_zstack, ma_zstack as *const () as usize);
    register_sui_triple(syms, "_$s7SwiftUI6ButtonVMa", "_$s7SwiftUI6ButtonVMn", "_$s7SwiftUI6ButtonVN", st.t_button, ma_button as *const () as usize);
    register_sui_triple(syms, "_$s7SwiftUI5ColorVMa", "_$s7SwiftUI5ColorVMn", "_$s7SwiftUI5ColorVN", st.t_color, ma_color as *const () as usize);
    register_sui_triple(syms, "_$s7SwiftUI5ImageVMa", "_$s7SwiftUI5ImageVMn", "_$s7SwiftUI5ImageVN", st.t_image, ma_image as *const () as usize);
    register_sui_triple(syms, "_$s7SwiftUI19NSHostingControllerCMa", "_$s7SwiftUI19NSHostingControllerCMn", "_$s7SwiftUI19NSHostingControllerCN", st.t_hosting_controller, swiftui_hosting_controller_meta_accessor as *const () as usize);
    register_sui_triple(syms, "_$s7SwiftUI13NSHostingViewCMa", "_$s7SwiftUI13NSHostingViewCMn", "_$s7SwiftUI13NSHostingViewCN", st.t_hosting_view, swiftui_hosting_view_meta_accessor as *const () as usize);
    register_sui_triple(syms, "_$s7SwiftUI11EnvironmentVMa", "_$s7SwiftUI11EnvironmentVMn", "_$s7SwiftUI11EnvironmentVN", st.t_environment, ma_environment as *const () as usize);
    register_sui_triple(syms, "_$s7SwiftUI11StateObjectVMa", "_$s7SwiftUI11StateObjectVMn", "_$s7SwiftUI11StateObjectVN", st.t_state_object, ma_state_object as *const () as usize);
    register_sui_triple(syms, "_$s7SwiftUI14ObservedObjectVMa", "_$s7SwiftUI14ObservedObjectVMn", "_$s7SwiftUI14ObservedObjectVN", st.t_observed_object, ma_observed_object as *const () as usize);
    register_sui_triple(syms, "_$s7SwiftUI5StateVMa", "_$s7SwiftUI5StateVMn", "_$s7SwiftUI5StateVN", st.t_state, swiftui_state_meta_accessor as *const () as usize);
    register_sui_triple(syms, "_$s7SwiftUI7BindingVMa", "_$s7SwiftUI7BindingVMn", "_$s7SwiftUI7BindingVN", st.t_binding, swiftui_binding_meta_accessor as *const () as usize);
    register_sui_triple(syms, "_$s7SwiftUI7AnyViewVMa", "_$s7SwiftUI7AnyViewVMn", "_$s7SwiftUI7AnyViewVN", st.t_any_view, ma_any_view as *const () as usize);
    register_sui_triple(syms, "_$s7SwiftUI9EmptyViewVMa", "_$s7SwiftUI9EmptyViewVMn", "_$s7SwiftUI9EmptyViewVN", st.t_empty_view, ma_empty_view as *const () as usize);
    register_sui_triple(syms, "_$s7SwiftUI9TupleViewVMa", "_$s7SwiftUI9TupleViewVMn", "_$s7SwiftUI9TupleViewVN", st.t_tuple_view, ma_tuple_view as *const () as usize);
    register_sui_triple(syms, "_$s7SwiftUI5GroupVMa", "_$s7SwiftUI5GroupVMn", "_$s7SwiftUI5GroupVN", st.t_group, ma_group as *const () as usize);
    register_sui_triple(syms, "_$s7SwiftUI15ModifiedContentVMa", "_$s7SwiftUI15ModifiedContentVMn", "_$s7SwiftUI15ModifiedContentVN", st.t_modified_content, ma_modified_content as *const () as usize);

    // Conformance descriptors
    static VIEW_CONFS: OnceLock<(usize, usize, usize, usize)> = OnceLock::new();
    let &(c_vstack, c_hstack, c_zstack, c_wg) = VIEW_CONFS.get_or_init(|| {
        (
            make_conformance_stub(st.p_view, st.t_vstack.desc),
            make_conformance_stub(st.p_view, st.t_hstack.desc),
            make_conformance_stub(st.p_view, st.t_zstack.desc),
            make_conformance_stub(st.p_scene, st.t_window_group.desc),
        )
    });
    syms.insert("_$s7SwiftUI6VStackVyxGAA4ViewAAMc", c_vstack);
    syms.insert("_$s7SwiftUI6HStackVyxGAA4ViewAAMc", c_hstack);
    syms.insert("_$s7SwiftUI6ZStackVyxGAA4ViewAAMc", c_zstack);
    syms.insert("_$s7SwiftUI11WindowGroupVyxGAA5SceneAAMc", c_wg);

    // SwiftUI C-ABI view & color helpers
    let funcs: &[(&'static str, usize)] = &[
        ("_$s7SwiftUI11WindowGroupV7contentACyxGxyXE_tcfC", swiftui_window_group_init as *const () as usize),
        ("_$s7SwiftUI4TextVyACSScfC", swiftui_text_init_string as *const () as usize),
        ("_$s7SwiftUI5ColorV3redACvgZ", swiftui_color_red as *const () as usize),
        ("_$s7SwiftUI5ColorV4blueACvgZ", swiftui_color_blue as *const () as usize),
        ("_$s7SwiftUI5ColorV5greenACvgZ", swiftui_color_green as *const () as usize),
        ("_$s7SwiftUI5ColorV5blackACvgZ", swiftui_color_black as *const () as usize),
        ("_$s7SwiftUI5ColorV5whiteACvgZ", swiftui_color_white as *const () as usize),
        ("_$s7SwiftUI5ColorV5clearACvgZ", swiftui_color_clear as *const () as usize),
        ("_$s7SwiftUI5ColorV06accentC0ACvgZ", swiftui_color_accent as *const () as usize),
        ("_$s7SwiftUI5ColorV7primaryACvgZ", swiftui_color_primary as *const () as usize),
        ("_$s7SwiftUI5ColorV9secondaryACvgZ", swiftui_color_secondary as *const () as usize),
        ("_$s7SwiftUI5ColorV4grayACvgZ", swiftui_color_gray as *const () as usize),
        ("_$s7SwiftUI5ColorV6orangeACvgZ", swiftui_color_orange as *const () as usize),
        ("_$s7SwiftUI5ColorV6yellowACvgZ", swiftui_color_yellow as *const () as usize),
    ];
    for &(k, v) in funcs {
        syms.insert(k, v);
    }

    // Property wrappers & real AppKit NSHostingView / NSHostingController (`swiftcc`)
    #[cfg(target_arch = "x86_64")]
    {
        let sui_entries: &[(&'static str, usize)] = &[
            // ObservedObject
            ("_$s7SwiftUI14ObservedObjectV12wrappedValueACyxGx_tcfC", crate::swift_entry_addr!(obuntu_aot_sui_obs_init)),
            ("_$s7SwiftUI14ObservedObjectV12initialValueACyxGx_tcfC", crate::swift_entry_addr!(obuntu_aot_sui_obs_init)),
            ("_$s7SwiftUI14ObservedObjectV12wrappedValuexvg", crate::swift_entry_addr!(obuntu_aot_sui_obs_wrapped_get)),
            ("_$s7SwiftUI14ObservedObjectV14projectedValueAC7WrapperVyx_Gvg", crate::swift_entry_addr!(obuntu_aot_sui_obs_projected_get)),
            ("_$s7SwiftUI14ObservedObjectV7WrapperV13dynamicMemberAA7BindingVyqd__Gs24ReferenceWritableKeyPathCyxqd__G_tcluig", crate::swift_entry_addr!(obuntu_aot_sui_wrapper_dyn_member)),
            // StateObject
            ("_$s7SwiftUI11StateObjectV12wrappedValueACyxGxyXA_tcfC", crate::swift_entry_addr!(obuntu_aot_sui_state_obj_init)),
            ("_$s7SwiftUI11StateObjectV12wrappedValuexvg", crate::swift_entry_addr!(obuntu_aot_sui_state_obj_wrapped_get)),
            ("_$s7SwiftUI11StateObjectV14projectedValueAA08ObservedD0V7WrapperVyx_Gvg", crate::swift_entry_addr!(obuntu_aot_sui_state_obj_projected_get)),
            // State & LazyState & GestureState
            ("_$s7SwiftUI5StateV12wrappedValueACyxGx_tcfC", crate::swift_entry_addr!(obuntu_aot_sui_state_init)),
            ("_$s7SwiftUI5StateV12initialValueACyxGx_tcfC", crate::swift_entry_addr!(obuntu_aot_sui_state_init)),
            ("_$s7SwiftUI5StateV12wrappedValuexvg", crate::swift_entry_addr!(obuntu_aot_sui_state_wrapped_get)),
            ("_$s7SwiftUI5StateV12wrappedValuexvs", crate::swift_entry_addr!(obuntu_aot_sui_state_wrapped_set)),
            ("_$s7SwiftUI5StateV14projectedValueAA7BindingVyxGvg", crate::swift_entry_addr!(obuntu_aot_sui_state_projected_get)),
            ("_$s7SwiftUI9LazyStateV12wrappedValueACyxGxyXA_tcfC", crate::swift_entry_addr!(obuntu_aot_sui_lazy_state_init)),
            ("_$s7SwiftUI9LazyStateV12wrappedValuexvg", crate::swift_entry_addr!(obuntu_aot_sui_state_wrapped_get)),
            ("_$s7SwiftUI9LazyStateV12wrappedValuexvs", crate::swift_entry_addr!(obuntu_aot_sui_state_wrapped_set)),
            ("_$s7SwiftUI9LazyStateV14projectedValueAA7BindingVyxGvg", crate::swift_entry_addr!(obuntu_aot_sui_state_projected_get)),
            ("_$s7SwiftUI12GestureStateV12wrappedValueACyxGx_tcfC", crate::swift_entry_addr!(obuntu_aot_sui_state_init)),
            ("_$s7SwiftUI12GestureStateV14projectedValueACyxGvg", crate::swift_entry_addr!(obuntu_aot_sui_state_wrapped_get)),
            // Binding
            ("_$s7SwiftUI7BindingV3get3setACyxGxyc_yxctcfC", crate::swift_entry_addr!(obuntu_aot_sui_binding_init_gs)),
            ("_$s7SwiftUI7BindingV8constantyACyxGxFZ", crate::swift_entry_addr!(obuntu_aot_sui_binding_const)),
            ("_$s7SwiftUI7BindingV12wrappedValuexvg", crate::swift_entry_addr!(obuntu_aot_sui_binding_wrapped_get)),
            ("_$s7SwiftUI7BindingV12wrappedValuexvs", crate::swift_entry_addr!(obuntu_aot_sui_binding_wrapped_set)),
            ("_$s7SwiftUI7BindingV14projectedValueACyxGvg", crate::swift_entry_addr!(obuntu_aot_sui_binding_projected_get)),
            // FocusState
            ("_$s7SwiftUI10FocusStateVACySbGycSbRszrlufC", crate::swift_entry_addr!(obuntu_aot_sui_focus_init)),
            ("_$s7SwiftUI10FocusStateVACyqd__SgGycADRszSHRd__lufC", crate::swift_entry_addr!(obuntu_aot_sui_focus_init)),
            ("_$s7SwiftUI10FocusStateV12wrappedValuexvg", crate::swift_entry_addr!(obuntu_aot_sui_focus_get)),
            ("_$s7SwiftUI10FocusStateV12wrappedValuexvs", crate::swift_entry_addr!(obuntu_aot_sui_focus_set)),
            ("_$s7SwiftUI10FocusStateV14projectedValueAC7BindingVyx_Gvg", crate::swift_entry_addr!(obuntu_aot_sui_focus_init)),
            // Environment & Bindable
            ("_$s7SwiftUI11EnvironmentVyACyxGs7KeyPathCyAA0C6ValuesVxGcfC", crate::swift_entry_addr!(obuntu_aot_sui_env_init)),
            ("_$s7SwiftUI11EnvironmentVyACyxGxmcRlzC11Observation10ObservableRzlufC", crate::swift_entry_addr!(obuntu_aot_sui_env_init)),
            ("_$s7SwiftUI11EnvironmentV12wrappedValuexvg", crate::swift_entry_addr!(obuntu_aot_sui_env_get)),
            ("_$s7SwiftUI8BindableVAARlzC11Observation10ObservableRzlE12wrappedValueACyxGx_tcfC", crate::swift_entry_addr!(obuntu_aot_sui_bindable_init)),
            ("_$s7SwiftUI8BindableV12wrappedValuexvg", crate::swift_entry_addr!(obuntu_aot_sui_obs_wrapped_get)),
            ("_$s7SwiftUI8BindableV14projectedValueACyxGvg", crate::swift_entry_addr!(obuntu_aot_sui_obs_wrapped_get)),
            ("_$s7SwiftUI8BindableVAARlzClE13dynamicMemberAA7BindingVyqd__Gs24ReferenceWritableKeyPathCyxqd__G_tcluig", crate::swift_entry_addr!(obuntu_aot_sui_wrapper_dyn_member)),
            // Real AppKit-backed NSHostingView & NSHostingController
            ("_$s7SwiftUI13NSHostingViewC04rootD0ACyxGx_tcfC", crate::swift_entry_addr!(obuntu_aot_sui_hv_init_alloc)),
            ("_$s7SwiftUI13NSHostingViewC04rootD0ACyxGx_tcfc", crate::swift_entry_addr!(obuntu_aot_sui_hv_init_cfc)),
            ("_$s7SwiftUI13NSHostingViewC5coder04rootD0ACyxGSgSo7NSCoderC_xtcfc", crate::swift_entry_addr!(obuntu_aot_sui_hv_init_coder)),
            ("_$s7SwiftUI13NSHostingViewC5coder04rootD0ACyxGSgSo7NSCoderC_xtcfC", crate::swift_entry_addr!(obuntu_aot_sui_hv_init_coder)),
            ("_$s7SwiftUI13NSHostingViewC04rootD0xvgTj", crate::swift_entry_addr!(obuntu_aot_sui_hv_get_root)),
            ("_$s7SwiftUI13NSHostingViewC04rootD0xvsTj", crate::swift_entry_addr!(obuntu_aot_sui_hv_set_root)),
            ("_$s7SwiftUI13NSHostingViewC04rootD0xvMTj", crate::swift_entry_addr!(obuntu_aot_sui_hv_modify_root)),
            ("_$s7SwiftUI19NSHostingControllerC8rootViewACyxGx_tcfC", crate::swift_entry_addr!(obuntu_aot_sui_hc_init_alloc)),
            ("_$s7SwiftUI19NSHostingControllerC8rootViewACyxGx_tcfc", crate::swift_entry_addr!(obuntu_aot_sui_hc_init_cfc)),
            ("_$s7SwiftUI19NSHostingControllerC5coder8rootViewACyxGSgSo7NSCoderC_xtcfc", crate::swift_entry_addr!(obuntu_aot_sui_hc_init_coder)),
            ("_$s7SwiftUI19NSHostingControllerC5coder8rootViewACyxGSgSo7NSCoderC_xtcfC", crate::swift_entry_addr!(obuntu_aot_sui_hc_init_coder)),
        ];
        for &(k, v) in sui_entries {
            syms.insert(k, v);
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        syms.insert("_$s7SwiftUI19NSHostingControllerC8rootViewACyxGx_tcfC", swiftui_hosting_controller_init_root as *const () as usize);
        syms.insert("_$s7SwiftUI13NSHostingViewC04rootD0ACyxGx_tcfC", swiftui_hosting_view_init_root as *const () as usize);
        syms.insert("_$s7SwiftUI13NSHostingViewC04rootD0ACyxGx_tcfc", swiftui_hosting_view_init_root as *const () as usize);
    }

    // DeveloperToolsSupport.ImageResource & ColorResource (24B resilient structs)
    register_sui_triple(
        syms,
        "_$s21DeveloperToolsSupport13ImageResourceVMa",
        "_$s21DeveloperToolsSupport13ImageResourceVMn",
        "_$s21DeveloperToolsSupport13ImageResourceVN",
        st.t_image_resource,
        ma_image_resource as *const () as usize,
    );
    syms.insert(
        "_$s21DeveloperToolsSupport13ImageResourceVWV",
        metadata_vwt(st.t_image_resource.meta) as usize,
    );
    register_sui_triple(
        syms,
        "_$s21DeveloperToolsSupport13ColorResourceVMa",
        "_$s21DeveloperToolsSupport13ColorResourceVMn",
        "_$s21DeveloperToolsSupport13ColorResourceVN",
        st.t_color_resource,
        ma_color_resource as *const () as usize,
    );
    syms.insert(
        "_$s21DeveloperToolsSupport13ColorResourceVWV",
        metadata_vwt(st.t_color_resource.meta) as usize,
    );

    #[cfg(target_arch = "x86_64")]
    let dts_entries: &[(&'static str, usize)] = &[
        (
            "_$s21DeveloperToolsSupport13ImageResourceV4name6bundleACSS_So8NSBundleCtcfC",
            crate::swift_entry_addr!(obuntu_aot_dts_resource_init),
        ),
        (
            "_$s21DeveloperToolsSupport13ColorResourceV4name6bundleACSS_So8NSBundleCtcfC",
            crate::swift_entry_addr!(obuntu_aot_dts_resource_init),
        ),
        (
            "_$sSo7NSImageC6AppKitE8resourceAB21DeveloperToolsSupport13ImageResourceV_tcfC",
            crate::swift_entry_addr!(obuntu_aot_appkit_nsimage_resource),
        ),
        (
            "_$sSo7NSColorC6AppKitE8resourceAB21DeveloperToolsSupport13ColorResourceV_tcfC",
            crate::swift_entry_addr!(obuntu_aot_appkit_nscolor_resource),
        ),
        (
            "_$s7SwiftUI5ImageVyAC21DeveloperToolsSupport0C8ResourceVcfC",
            crate::swift_entry_addr!(obuntu_aot_sui_image_resource),
        ),
        (
            "_$s7SwiftUI5ColorVyAC21DeveloperToolsSupport0C8ResourceVcfC",
            crate::swift_entry_addr!(obuntu_aot_sui_color_resource),
        ),
    ];
    #[cfg(not(target_arch = "x86_64"))]
    let dts_entries: &[(&'static str, usize)] = &[];
    for &(k, v) in dts_entries {
        syms.insert(k, v);
    }

    // Register extended SwiftUI views, modifiers, environments, shapes, and descriptors
    crate::swiftui_views::register_swiftui_view_symbols(syms);
}

// --- DeveloperToolsSupport (`ImageResource`, `ColorResource`) & AppKit/SwiftUI initializers ---

/// `ImageResource.init(name:bundle:)` / `ColorResource.init(name:bundle:)`:
/// Verified in Sketch `0x100d6b069`: `rax`/`x8` (`f.indirect`) = 24B output `[cnt, obj, bundle]`,
/// `arg(0..1)` = `SwiftString` name, `arg(2)` = `NSBundle*`.
extern "C" fn body_dts_resource_init(f: &mut SwiftFrame) {
    let w0 = f.arg(0);
    let w1 = f.arg(1);
    let w2 = f.arg(2);
    if sui_valid_ptr(f.indirect) {
        unsafe {
            let out = f.indirect as *mut [u64; 3];
            (*out)[0] = w0;
            (*out)[1] = w1;
            (*out)[2] = w2;
        }
    }
    f.ret2(w0, w1);
}

fn read_dts_resource(ptr: u64) -> (String, *mut c_void) {
    if !sui_valid_ptr(ptr) {
        return (String::new(), std::ptr::null_mut());
    }
    let words = unsafe { *(ptr as *const [u64; 3]) };
    let name = SwiftString {
        count_and_flags: words[0],
        object: words[1],
    }
    .to_utf8_string();
    let bundle = if sui_valid_ptr(words[2]) {
        words[2] as *mut c_void
    } else {
        std::ptr::null_mut()
    };
    (name, bundle)
}

/// `NSImage(resource: ImageResource)` (`0x1001c4532`: `arg(0)` = `*const ImageResource`, `self_` = `NSImage` class)
extern "C" fn body_appkit_nsimage_resource(f: &mut SwiftFrame) {
    let (name, bundle) = read_dts_resource(f.arg(0));
    let ns_name = nsstring_from_str(&name);
    if !bundle.is_null() && is_objc_instance(bundle) {
        let img = objc_msgSend(bundle, intern_sel("imageForResource:"), ns_name as usize, 0, 0, 0);
        if !img.is_null() {
            f.ret1(img as u64);
            return;
        }
    }
    let cls = if sui_valid_ptr(f.self_) {
        f.self_ as *mut c_void
    } else {
        objc_getClass(c"NSImage".as_ptr()) as *mut c_void
    };
    if !cls.is_null() {
        let img = objc_msgSend(cls, intern_sel("imageNamed:"), ns_name as usize, 0, 0, 0);
        if !img.is_null() {
            f.ret1(img as u64);
            return;
        }
        let alloced = objc_msgSend(cls, intern_sel("alloc"), 0, 0, 0, 0);
        if !alloced.is_null() {
            let inited = objc_msgSend(alloced, intern_sel("init"), 0, 0, 0, 0);
            f.ret1(inited as u64);
            return;
        }
    }
    f.ret1(0);
}

/// `NSColor(resource: ColorResource)` (`arg(0)` = `*const ColorResource`, `self_` = `NSColor` class)
extern "C" fn body_appkit_nscolor_resource(f: &mut SwiftFrame) {
    let (name, bundle) = read_dts_resource(f.arg(0));
    let ns_name = nsstring_from_str(&name);
    let cls = if sui_valid_ptr(f.self_) {
        f.self_ as *mut c_void
    } else {
        objc_getClass(c"NSColor".as_ptr()) as *mut c_void
    };
    if !cls.is_null() {
        let col = objc_msgSend(
            cls,
            intern_sel("colorNamed:bundle:"),
            ns_name as usize,
            bundle as usize,
            0,
            0,
        );
        if !col.is_null() {
            f.ret1(col as u64);
            return;
        }
        let fallback = objc_msgSend(cls, intern_sel("labelColor"), 0, 0, 0, 0);
        f.ret1(fallback as u64);
        return;
    }
    f.ret1(0);
}

extern "C" fn body_sui_image_resource(f: &mut SwiftFrame) {
    let (w0, w1) = if sui_valid_ptr(f.arg(0)) {
        let words = unsafe { *(f.arg(0) as *const [u64; 3]) };
        (words[0], words[1])
    } else {
        (0, 0)
    };
    if sui_valid_ptr(f.indirect) {
        unsafe {
            let out = f.indirect as *mut [u64; 2];
            (*out)[0] = w0;
            (*out)[1] = w1;
        }
    }
    f.ret2(w0, w1);
}

extern "C" fn body_sui_color_resource(f: &mut SwiftFrame) {
    let (r, g, b, a) = (0.5f32, 0.5f32, 0.5f32, 1.0f32);
    let w0 = (r.to_bits() as u64) | ((g.to_bits() as u64) << 32);
    let w1 = (b.to_bits() as u64) | ((a.to_bits() as u64) << 32);
    if sui_valid_ptr(f.indirect) {
        unsafe {
            let out = f.indirect as *mut [u64; 2];
            (*out)[0] = w0;
            (*out)[1] = w1;
        }
    }
    f.ret2(w0, w1);
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_obs_init, body_observed_object_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_obs_wrapped_get, body_observed_object_wrapped_get);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_obs_projected_get, body_observed_object_projected_get);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_wrapper_dyn_member, body_wrapper_dynamic_member);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_state_obj_init, body_state_object_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_state_obj_wrapped_get, body_state_object_wrapped_get);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_state_obj_projected_get, body_state_object_projected_get);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_state_init, body_state_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_lazy_state_init, body_lazy_state_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_state_wrapped_get, body_state_wrapped_get);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_state_wrapped_set, body_state_wrapped_set);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_state_projected_get, body_state_projected_get);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_binding_init_gs, body_binding_init_get_set);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_binding_const, body_binding_constant);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_binding_wrapped_get, body_binding_wrapped_get);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_binding_wrapped_set, body_binding_wrapped_set);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_binding_projected_get, body_binding_projected_get);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_focus_init, body_focus_state_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_focus_get, body_focus_state_get);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_focus_set, body_focus_state_set);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_env_init, body_environment_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_env_get, body_environment_wrapped_get);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_bindable_init, body_bindable_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_hv_init_alloc, body_hosting_view_init_alloc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_hv_init_cfc, body_hosting_view_init_cfc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_hv_init_coder, body_hosting_view_init_coder);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_hv_get_root, body_hosting_view_get_root);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_hv_set_root, body_hosting_view_set_root);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_hv_modify_root, body_hosting_view_modify_root);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_hc_init_alloc, body_hosting_controller_init_alloc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_hc_init_cfc, body_hosting_controller_init_cfc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_hc_init_coder, body_hosting_controller_init_coder);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_dts_resource_init, body_dts_resource_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_appkit_nsimage_resource, body_appkit_nsimage_resource);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_appkit_nscolor_resource, body_appkit_nscolor_resource);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_image_resource, body_sui_image_resource);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sui_color_resource, body_sui_color_resource);

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use crate::metadata::swift_int_metadata;
    use crate::swiftcc::call_swift_thunk;

    #[test]
    fn swiftui_observed_object_state_binding_and_views_work() {
        let mut syms = HashMap::new();
        register_swiftui_symbols(&mut syms);

        // Verify all core Sketch authentication / SwiftUI symbols are registered
        for req in [
            "_$s7SwiftUI14ObservedObjectV12wrappedValueACyxGx_tcfC",
            "_$s7SwiftUI14ObservedObjectV12wrappedValuexvg",
            "_$s7SwiftUI14ObservedObjectV14projectedValueAC7WrapperVyx_Gvg",
            "_$s7SwiftUI14ObservedObjectV7WrapperV13dynamicMemberAA7BindingVyqd__Gs24ReferenceWritableKeyPathCyxqd__G_tcluig",
            "_$s7SwiftUI11StateObjectV12wrappedValueACyxGxyXA_tcfC",
            "_$s7SwiftUI11StateObjectV12wrappedValuexvg",
            "_$s7SwiftUI11StateObjectV14projectedValueAA08ObservedD0V7WrapperVyx_Gvg",
            "_$s7SwiftUI10FocusStateVACySbGycSbRszrlufC",
            "_$s7SwiftUI11EnvironmentVyACyxGxmcRlzC11Observation10ObservableRzlufC",
            "_$s7SwiftUI13NSHostingViewC04rootD0ACyxGx_tcfC",
            "_$s7SwiftUI19NSHostingControllerC8rootViewACyxGx_tcfC",
            "_$s7SwiftUI18LocalizedStringKeyV13stringLiteralACSS_tcfC",
            "_$s7SwiftUI4TextV_9tableName6bundle7commentAcA18LocalizedStringKeyV_SSSgSo8NSBundleCSgs06StaticI0VSgtcfC",
            "_$s7SwiftUI6ButtonV6action5labelACyxGyyc_xyXEtcfC",
            "_$s7SwiftUI6ZStackV9alignment7contentACyxGAA9AlignmentV_xyXEtcfC",
            "_$s7SwiftUI10ScrollViewV_15showsIndicators7contentACyxGAA4AxisO3SetV_SbxyXEtcfC",
        ] {
            assert!(syms.contains_key(req), "missing SwiftUI symbol: {req}");
            assert_ne!(syms[req], 0);
        }

        // 1. ObservedObject.init(wrappedValue:) returns direct (obj, meta) without touching f.indirect
        let int_meta = swift_int_metadata();
        let vm_obj = swift_allocObject(int_meta, 32, 7);
        let mut canary: u64 = 0x1122_3344_5566_7788;
        let (obs0, obs1, _) = call_swift_thunk(
            syms["_$s7SwiftUI14ObservedObjectV12wrappedValueACyxGx_tcfC"] as u64,
            0,
            &mut canary as *mut u64 as u64,
            vm_obj as u64,
            int_meta as u64,
            0,
            0,
        );
        assert_eq!(obs0, vm_obj as u64);
        assert_eq!(obs1, int_meta as u64);
        assert_eq!(canary, 0x1122_3344_5566_7788, "ObservedObject.init must not clobber rax");

        // 2. ObservedObject.projectedValue returns Wrapper (obj)
        let (wrapper, _, _) = call_swift_thunk(
            syms["_$s7SwiftUI14ObservedObjectV14projectedValueAC7WrapperVyx_Gvg"] as u64,
            0,
            0,
            obs0,
            obs1,
            int_meta as u64,
            0,
        );
        assert_eq!(wrapper, vm_obj as u64);

        // 3. State<Int> init, get, set round-trip
        let mut init_val: u64 = 123;
        let (st_box, _, _) = call_swift_thunk(
            syms["_$s7SwiftUI5StateV12wrappedValueACyxGx_tcfC"] as u64,
            0,
            0,
            &mut init_val as *mut u64 as u64,
            int_meta as u64,
            0,
            0,
        );
        let mut out_val: u64 = 0;
        call_swift_thunk(
            syms["_$s7SwiftUI5StateV12wrappedValuexvg"] as u64,
            st_box,
            &mut out_val as *mut u64 as u64,
            0,
            0,
            0,
            0,
        );
        assert_eq!(out_val, 123);

        let mut new_val: u64 = 456;
        call_swift_thunk(
            syms["_$s7SwiftUI5StateV12wrappedValuexvs"] as u64,
            st_box,
            0,
            &mut new_val as *mut u64 as u64,
            0,
            0,
            0,
        );
        call_swift_thunk(
            syms["_$s7SwiftUI5StateV12wrappedValuexvg"] as u64,
            st_box,
            &mut out_val as *mut u64 as u64,
            0,
            0,
            0,
            0,
        );
        assert_eq!(out_val, 456);
    }
}
