//! `NSHostingView` and `NSHostingController`: AppKit views that show a SwiftUI view.
//!
//! The hosting view is an `NSView` subclass. On `drawRect:` it evaluates its root view
//! (again whenever state changed), lays it out in its bounds and draws the result with the
//! CoreGraphics bridge; app-made `NSView`s and text fields become real subviews. Mouse
//! clicks run button actions, toggles and links.

use crate::model::Node;
use crate::eval::Evaluator;
use crate::layout::{layout, HitTarget, Item, Rect};
use crate::lifetimes::Running;
use crate::swift::Value;
use obuntu_abi_objc::runtime::{
    class_addMethod, class_createInstance, objc_allocateClassPair, objc_getClass, objc_msgSend, objc_registerClassPair,
    ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_abi_swift::metadata::MetadataResponse;
use obuntu_abi_swift::swiftcc::SwiftFrame;
use obuntu_bridge_appkit::state::{store, ViewKind, ViewState};
use obuntu_bridge_cg::{CGContext, CGRect};
use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, c_void, CString};
use std::sync::{Mutex, OnceLock};

struct Host {
    root: Value,
    items: Vec<Item>,
    size: (f64, f64),
    dirty: bool,
    pressed: Option<usize>,
    /// Native text fields by their index among the text inputs, with the text last synced.
    fields: Vec<(usize, String)>,
    platform: HashSet<usize>,
    appeared: HashSet<usize>,
    /// The values `onChange` modifiers watch, by `(position, value type)`, as of the last evaluation.
    watched: HashMap<(Vec<u32>, usize), Value>,
    /// Whether one of them watches the modifier keys.
    watches_keys: bool,
    tasks: HashMap<Vec<u32>, Running>,
    presentations: HashMap<Vec<u32>, crate::present::Presented>,
    /// What `onGeometryChange` measured last, by position.
    measured: HashMap<Vec<u32>, Value>,
    /// Per native text field with a focus binding: (had focus, focus state wanted it) at
    /// the last sync.
    focus: HashMap<usize, (bool, bool)>,
    /// Hover actions (closure function, context) the pointer is currently inside.
    hovered: HashSet<(usize, usize)>,
    /// Whether the view tracks the pointer (made once it has hover areas).
    tracking: bool,
    sizing_options: u64,
    safe_area_regions: u64,
    scene_bridging_options: u64,
    last_ideal: (f64, f64),
    last_min: (f64, f64),
}

thread_local! {
    static HOSTS: std::cell::RefCell<HashMap<usize, Host>> = std::cell::RefCell::new(HashMap::new());
    static NEXT_DISMISS_TOKEN: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
    /// Active SwiftUI presentations (from `NSWindow.beginSheet`, `.sheet`, `.popover`)
    /// that `@Environment(\.dismiss)` can close.
    static DISMISS_STACK: std::cell::RefCell<Vec<(u64, Box<dyn FnOnce()>)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

fn with_host<R>(view: usize, f: impl FnOnce(&mut Host) -> R) -> Option<R> {
    HOSTS.with(|h| h.borrow_mut().get_mut(&view).map(f))
}

/// Marks a hosting view for re-evaluation and redraw.
pub fn schedule_update(host: u64) {
    with_host(host as usize, |h| h.dirty = true);
    if host >= 0x1000 {
        objc_msgSend(host as usize as *mut c_void, intern_sel("setNeedsLayout:"), 1, 0, 0, 0);
    }
    obuntu_bridge_appkit::views::mark_window_of_view_dirty(host as usize);
}

/// Re-evaluates every hosting view (after a write through a binding the engine can't
/// attribute to one host).
pub fn invalidate_all() {
    let views: Vec<usize> = HOSTS.with(|h| h.borrow().keys().copied().collect());
    for v in views {
        schedule_update(v as u64);
    }
}

/// Other modifier keys are held down than before: views that watch those look again.
pub fn keys_changed() {
    let views: Vec<usize> = HOSTS.with(|h| h.borrow().iter().filter(|(_, h)| h.watches_keys).map(|(&v, _)| v).collect());
    views.into_iter().for_each(|v| schedule_update(v as u64));
}

/// `EventModifiers` for `NSEventModifierFlags`: caps lock 1, shift 2, control 4, option 8,
/// command 16, number pad 32, function 64.
pub fn event_modifiers(flags: u64) -> u64 {
    [16u32, 17, 18, 19, 20, 21, 23].iter().enumerate().fold(0, |m, (i, at)| m | (flags >> at & 1) << i)
}

// --- Classes ---

fn base_class() -> usize {
    static C: OnceLock<usize> = OnceLock::new();
    *C.get_or_init(|| {
        let sup = objc_getClass(c"NSView".as_ptr());
        let cls = objc_allocateClassPair(sup, c"SwiftUI.NSHostingView".as_ptr(), 0) as *mut ObjcClass;
        let add = |sel: &str, imp: usize| {
            // Selectors are unique pointers: methods must be keyed by the interned one.
            class_addMethod(cls, intern_sel(sel), imp as *const c_void, std::ptr::null());
        };
        add("drawRect:", host_draw_rect as *const () as usize);
        add("layout", host_layout as *const () as usize);
        add("isFlipped", host_is_flipped as *const () as usize);
        add("intrinsicContentSize", host_size as *const () as usize);
        add("fittingSize", host_size as *const () as usize);
        add("obuntuContentBounds", host_bounds as *const () as usize);
        add("mouseDown:", host_mouse_down as *const () as usize);
        add("mouseUp:", host_mouse_up as *const () as usize);
        add("acceptsFirstMouse:", host_is_flipped as *const () as usize);
        add("performKeyEquivalent:", host_perform_key_equivalent as *const () as usize);
        add("mouseMoved:", host_mouse_moved as *const () as usize);
        add("mouseEntered:", host_mouse_moved as *const () as usize);
        add("mouseExited:", host_mouse_exited as *const () as usize);
        objc_registerClassPair(cls);
        cls as usize
    })
}

fn controller_class() -> usize {
    static C: OnceLock<usize> = OnceLock::new();
    *C.get_or_init(|| {
        let sup = objc_getClass(c"NSViewController".as_ptr());
        let cls = objc_allocateClassPair(sup, c"SwiftUI.NSHostingController".as_ptr(), 0) as *mut ObjcClass;
        objc_registerClassPair(cls);
        cls as usize
    })
}

/// `NSHostingView<Content>` / `NSHostingController<Content>` classes per content type.
fn classes() -> &'static Mutex<HashMap<(bool, usize), usize>> {
    static M: OnceLock<Mutex<HashMap<(bool, usize), usize>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn content_types() -> &'static Mutex<HashMap<usize, usize>> {
    static M: OnceLock<Mutex<HashMap<usize, usize>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn hosting_descs() -> (usize, usize) {
    *HOSTING_DESCS.get_or_init(|| {
        let swiftui = obuntu_abi_swift::gtype::module_descriptor("SwiftUI");
        let v = obuntu_abi_swift::gtype::class_descriptor(
            swiftui,
            "NSHostingView",
            1,
            &[],
            instantiate_hosting,
        ) as usize;
        let c = obuntu_abi_swift::gtype::class_descriptor(
            swiftui,
            "NSHostingController",
            1,
            &[],
            instantiate_hosting,
        ) as usize;
        (v, c)
    })
}

fn class_for(controller: bool, content: usize) -> usize {
    let mut m = classes().lock().unwrap();
    if let Some(&c) = m.get(&(controller, content)) {
        return c;
    }
    let base = if controller { controller_class() } else { base_class() };
    let name = format!(
        "SwiftUI.{}<{}>",
        if controller { "NSHostingController" } else { "NSHostingView" },
        crate::eval::type_name(content)
    );
    let cname = CString::new(name).unwrap();
    let existing = objc_getClass(cname.as_ptr()) as usize;
    let objc_cls = if existing != 0 {
        existing
    } else {
        let c = objc_allocateClassPair(base as *const ObjcClass, cname.as_ptr(), 0);
        objc_registerClassPair(c);
        c as usize
    };
    let (v_desc, c_desc) = hosting_descs();
    let desc = if controller { c_desc } else { v_desc };
    let arg_ptr = content as *const c_void;
    let swift_meta = obuntu_abi_swift::generic_class::allocate(desc, &arg_ptr, 1, 0, 0);
    unsafe {
        // Point Darwin `TargetClassMetadata::Superclass` at the ObjC base class (`NSView` /
        // `NSViewController` subclass) and record its instance size so Swift subclasses
        // (like `InspectorPaneHostingController: NSHostingController<...>`) compute valid
        // superclass bounds and ivar offsets in `libswiftCore.dylib`.
        *((swift_meta + 0x08) as *mut usize) = base;
        *((swift_meta + 0x30) as *mut u32) = 16;
        let oc = objc_cls as *mut ObjcClass;
        (*oc).raw_swift_cls = swift_meta;
        (*oc).instance_size = (*oc).instance_size.max(16);
    }
    obuntu_abi_objc::macho_init::register_swift_class_alias(swift_meta, objc_cls);
    m.insert((controller, content), swift_meta);
    let mut ct = content_types().lock().unwrap();
    ct.insert(swift_meta, content);
    ct.insert(objc_cls, content);
    swift_meta
}

/// The content type a hosting class (or a subclass of one) was made for.
fn content_type_of_class(mut cls: usize) -> usize {
    for _ in 0..32 {
        if cls == 0 {
            break;
        }
        if let Some(&t) = content_types().lock().unwrap().get(&cls) {
            return t;
        }
        cls = obuntu_abi_objc::runtime::class_getSuperclass(cls as *const ObjcClass) as usize;
    }
    0
}

extern "C" fn ma_hosting_view(_request: usize, content: usize) -> MetadataResponse {
    MetadataResponse { value: class_for(false, content) as *const c_void, state: 0 }
}

extern "C" fn ma_hosting_controller(_request: usize, content: usize) -> MetadataResponse {
    MetadataResponse { value: class_for(true, content) as *const c_void, state: 0 }
}

// --- Instances ---

fn ensure_view_state(view: usize) {
    store().lock().unwrap().views.entry(view).or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 0.0, 0.0)));
}

/// Creates a standalone `SwiftUI.NSHostingView` hosting `root` (used by `WindowGroup` scenes).
pub fn make_hosting_view(root: Value) -> *mut c_void {
    let view = class_createInstance(base_class() as *const ObjcClass, 0);
    if !view.is_null() {
        install_root(view as usize, root);
    }
    view
}

fn install_root(view: usize, root: Value) {
    let (size, min_sz) = {
        let mut ev = Evaluator::new(view as u64);
        let node = ev.eval(root.addr(), root.meta);
        (crate::layout::ideal_size(&node), crate::layout::min_size(&node))
    };
    let ideal = (size.0.ceil(), size.1.ceil());
    let min_sz = (min_sz.0.ceil(), min_sz.1.ceil());
    ensure_view_state(view);
    {
        let mut st = store().lock().unwrap();
        if let Some(v) = st.views.get_mut(&view) {
            if v.frame.size.width < 1.0 && v.frame.size.height < 1.0 {
                v.frame.size.width = ideal.0;
                v.frame.size.height = ideal.1;
            }
        }
    }
    HOSTS.with(|h| {
        h.borrow_mut().insert(
            view,
            Host {
                root,
                items: Vec::new(),
                size: (0.0, 0.0),
                dirty: true,
                pressed: None,
                fields: Vec::new(),
                platform: HashSet::new(),
                appeared: HashSet::new(),
                watched: HashMap::new(),
                watches_keys: false,
                tasks: HashMap::new(),
                presentations: HashMap::new(),
                measured: HashMap::new(),
                focus: HashMap::new(),
                hovered: HashSet::new(),
                tracking: false,
                sizing_options: 7,
                safe_area_regions: 3,
                scene_bridging_options: 0,
                last_ideal: ideal,
                last_min: min_sz,
            },
        )
    });
    if crate::trace() {
        eprintln!("[swiftui] hosting view {view:#x}: ideal size {size:?} min size {min_sz:?}");
    }
    objc_msgSend(view as *mut c_void, intern_sel("setNeedsLayout:"), 1, 0, 0, 0);
    obuntu_bridge_appkit::views::mark_window_of_view_dirty(view);
}

/// A new hosting view instance of `cls` showing the root view at `root_ptr` (taken).
fn new_hosting_view(cls: usize, root_ptr: usize) -> usize {
    let content = content_type_of_class(cls);
    let view = class_createInstance(cls as *const ObjcClass, 0) as usize;
    install_root(view, Value::take_from(content, root_ptr));
    view
}

/// `NSHostingView.init(rootView:)` allocating: class in the context register, root view
/// (indirect, owned).
extern "C" fn hv_init_alloc(f: &mut SwiftFrame) {
    let v = new_hosting_view(f.self_ as usize, f.arg(0) as usize);
    f.ret1(v as u64);
}

/// `NSHostingView.init(rootView:)` on an instance a subclass allocated.
extern "C" fn hv_init_instance(f: &mut SwiftFrame) {
    let view = f.self_ as usize;
    let content = content_type_of_class(obuntu_abi_objc::runtime::object_getClass(view as *const c_void) as usize);
    install_root(view, Value::take_from(content, f.arg(0) as usize));
    f.ret1(view as u64);
}

/// `init?(coder:rootView:)`: hosting views are not archived; the coder path fails.
extern "C" fn hv_init_coder(f: &mut SwiftFrame) {
    f.ret1(0);
}

fn host_root_ptr(view: usize) -> Option<(usize, usize)> {
    with_host(view, |h| (h.root.addr(), h.root.meta))
}

/// `rootView` getter (dispatch thunk): indirect result, self.
extern "C" fn hv_root_get(f: &mut SwiftFrame) {
    if let Some((ptr, meta)) = host_root_ptr(f.self_ as usize) {
        obuntu_abi_swift::metadata::value_copy(meta as *const c_void, f.indirect as *mut u8, ptr as *const u8);
    }
}

/// `rootView` setter: new value (indirect, owned).
extern "C" fn hv_root_set(f: &mut SwiftFrame) {
    let view = f.self_ as usize;
    let meta = host_root_ptr(view).map(|r| r.1);
    if let Some(meta) = meta {
        let v = Value::take_from(meta, f.arg(0) as usize);
        with_host(view, |h| h.root = v);
        schedule_update(view as u64);
    }
}

thread_local! {
    static MODIFYING: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

extern "C" fn hv_root_modify_resume(_buf: *mut c_void, _unwind: bool) {
    let view = MODIFYING.with(|m| m.replace(0));
    if view != 0 {
        schedule_update(view as u64);
    }
}

/// `rootView` modify coroutine: `(resume, address of the stored value)`.
extern "C" fn hv_root_modify(f: &mut SwiftFrame) {
    let view = f.self_ as usize;
    let ptr = host_root_ptr(view).map(|r| r.0).unwrap_or(0);
    MODIFYING.with(|m| m.set(view));
    f.ret2(hv_root_modify_resume as *const () as usize as u64, ptr as u64);
}

/// `NSHostingController.init(rootView:)` allocating: a controller whose view is a hosting
/// view for the same content.
extern "C" fn hc_init_alloc(f: &mut SwiftFrame) {
    let cls = f.self_ as usize;
    let content = content_type_of_class(cls);
    let vc = class_createInstance(cls as *const ObjcClass, 0);
    let vc = objc_msgSend(vc, intern_sel("init"), 0, 0, 0, 0);
    let view = new_hosting_view(class_for(false, content), f.arg(0) as usize);
    objc_msgSend(vc, intern_sel("setView:"), view, 0, 0, 0);
    f.ret1(vc as u64);
}

/// `NSHostingController.init(rootView:)` on an instance a subclass allocated.
extern "C" fn hc_init_instance(f: &mut SwiftFrame) {
    let vc = f.self_ as usize as *mut c_void;
    let content = content_type_of_class(obuntu_abi_objc::runtime::object_getClass(vc) as usize);
    let vc = objc_msgSend(vc, intern_sel("init"), 0, 0, 0, 0);
    let view = new_hosting_view(class_for(false, content), f.arg(0) as usize);
    objc_msgSend(vc, intern_sel("setView:"), view, 0, 0, 0);
    f.ret1(vc as u64);
}

fn controller_view(vc: usize) -> usize {
    if vc < 0x1000 {
        return 0;
    }
    objc_msgSend(vc as *mut c_void, intern_sel("view"), 0, 0, 0, 0) as usize
}

fn read_resilient_opt_u64(raw: u64) -> u64 {
    if raw >= 0x1000 && raw < 0x0000_8000_0000_0000 && (raw & 7) == 0 {
        unsafe { *(raw as *const u64) }
    } else {
        raw
    }
}

extern "C" fn hv_get_sizing_options(f: &mut SwiftFrame) {
    let view = f.self_ as usize;
    let opts = with_host(view, |h| h.sizing_options).unwrap_or(0xf);
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut u64) = opts };
    }
    f.ret1(opts);
}

extern "C" fn hv_set_sizing_options(f: &mut SwiftFrame) {
    let view = f.self_ as usize;
    let opts = read_resilient_opt_u64(f.arg(0));
    if crate::trace() {
        eprintln!("[swiftui] hosting view {view:#x}: sizingOptions = {opts:#x}");
    }
    with_host(view, |h| h.sizing_options = opts);
    schedule_update(view as u64);
}

extern "C" fn hv_get_safe_area_regions(f: &mut SwiftFrame) {
    let view = f.self_ as usize;
    let regions = with_host(view, |h| h.safe_area_regions).unwrap_or(0x7);
    f.ret1(regions);
}

extern "C" fn hv_set_safe_area_regions(f: &mut SwiftFrame) {
    let view = f.self_ as usize;
    with_host(view, |h| h.safe_area_regions = f.arg(0));
}

extern "C" fn hc_get_sizing_options(f: &mut SwiftFrame) {
    let view = controller_view(f.self_ as usize);
    let opts = with_host(view, |h| h.sizing_options).unwrap_or(0xf);
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut u64) = opts };
    }
    f.ret1(opts);
}

extern "C" fn hc_set_sizing_options(f: &mut SwiftFrame) {
    let opts = read_resilient_opt_u64(f.arg(0));
    let view = controller_view(f.self_ as usize);
    if crate::trace() {
        eprintln!("[swiftui] hosting controller -> view {view:#x}: sizingOptions = {opts:#x}");
    }
    with_host(view, |h| h.sizing_options = opts);
    if view != 0 {
        schedule_update(view as u64);
    }
}

extern "C" fn hc_get_safe_area_regions(f: &mut SwiftFrame) {
    let view = controller_view(f.self_ as usize);
    let regions = with_host(view, |h| h.safe_area_regions).unwrap_or(0x7);
    f.ret1(regions);
}

extern "C" fn hc_set_safe_area_regions(f: &mut SwiftFrame) {
    let regions = f.arg(0);
    let view = controller_view(f.self_ as usize);
    with_host(view, |h| h.safe_area_regions = regions);
}

extern "C" fn hc_set_scene_bridging_options(f: &mut SwiftFrame) {
    let opts = read_resilient_opt_u64(f.arg(0));
    let view = controller_view(f.self_ as usize);
    with_host(view, |h| h.scene_bridging_options = opts);
}

extern "C" fn hc_root_get(f: &mut SwiftFrame) {
    let view = controller_view(f.self_ as usize);
    if let Some((ptr, meta)) = host_root_ptr(view) {
        obuntu_abi_swift::metadata::value_copy(meta as *const c_void, f.indirect as *mut u8, ptr as *const u8);
    }
}

extern "C" fn hc_root_set(f: &mut SwiftFrame) {
    let view = controller_view(f.self_ as usize);
    let meta = host_root_ptr(view).map(|r| r.1);
    if let Some(meta) = meta {
        let v = Value::take_from(meta, f.arg(0) as usize);
        with_host(view, |h| h.root = v);
        schedule_update(view as u64);
    }
}

extern "C" fn hc_root_modify(f: &mut SwiftFrame) {
    let view = controller_view(f.self_ as usize);
    let ptr = host_root_ptr(view).map(|r| r.0).unwrap_or(0);
    MODIFYING.with(|m| m.set(view));
    f.ret2(hv_root_modify_resume as *const () as usize as u64, ptr as u64);
}

extern "C" fn hc_size_that_fits(f: &mut SwiftFrame) {
    let prop_w = f64::from_bits(f.xmm[0]);
    let prop_h = f64::from_bits(f.xmm[1]);
    let view = controller_view(f.self_ as usize);
    let (iw, ih) = fitting_size(view).unwrap_or((0.0, 0.0));
    let w = if prop_w.is_finite() && prop_w > 0.0 && prop_w < 1e10 { iw.min(prop_w) } else { iw };
    let h = if prop_h.is_finite() && prop_h > 0.0 && prop_h < 1e10 { ih.min(prop_h) } else { ih };
    f.ret_f64(&[w.ceil(), h.ceil()]);
}

// --- Drawing and events ---

extern "C-unwind" fn host_is_flipped(_v: *mut c_void, _s: *const c_char) -> usize {
    1
}

fn view_size(view: usize) -> (f64, f64) {
    store().lock().ok().and_then(|s| s.views.get(&view).map(|v| (v.frame.size.width, v.frame.size.height))).unwrap_or((0.0, 0.0))
}

extern "C-unwind" fn host_layout(view: *mut c_void, _sel: *const c_char) {
    update_inner(view as usize, true);
}

/// How far down the content of a view inside a window begins: under the toolbar, unless the app
/// said it does not mind. The view that is all of a window's content is left to its app.
fn safe_top(view: usize) -> f64 {
    const CONTAINER: u64 = 1;
    if with_host(view, |h| h.safe_area_regions & CONTAINER == 0).unwrap_or(true) {
        return 0.0;
    }
    let win = objc_msgSend(view as *mut c_void, intern_sel("window"), 0, 0, 0, 0);
    if win.is_null() || objc_msgSend(win, intern_sel("contentView"), 0, 0, 0, 0) as usize == view {
        return 0.0;
    }
    obuntu_bridge_appkit::toolbar::covers(view)
}
fn below(node: Node, top: f64) -> Node {
    if top <= 0.0 {
        return node;
    }
    let over = crate::model::Insets { top, leading: 0.0, bottom: 0.0, trailing: 0.0 };
    Node::Modified(std::rc::Rc::new(node), crate::model::Modifier::Padding(over))
}

/// Evaluates and lays out a hosting view if its state or size changed.
fn update(view: usize) {
    update_inner(view, false);
}

fn update_inner(view: usize, allow_resize: bool) {
    let mut size = view_size(view);
    let needs = with_host(view, |h| h.dirty || h.size != size).unwrap_or(false);
    if !needs {
        return;
    }
    let Some((ptr, meta)) = host_root_ptr(view) else { return };
    let mut ev = Evaluator::with_size(view as u64, size);
    let mut node = ev.eval(ptr, meta);
    let ideal = {
        let s = crate::layout::ideal_size(&node);
        (s.0.ceil(), s.1.ceil())
    };
    let min_sz = {
        let s = crate::layout::min_size(&node);
        (s.0.ceil(), s.1.ceil())
    };
    let sizing_change = with_host(view, |h| {
        let opts = h.sizing_options;
        let ideal_changed = (ideal.0 - h.last_ideal.0).abs() > 0.5 || (ideal.1 - h.last_ideal.1).abs() > 0.5;
        let min_changed = (min_sz.0 - h.last_min.0).abs() > 0.5 || (min_sz.1 - h.last_min.1).abs() > 0.5;
        h.last_ideal = ideal;
        h.last_min = min_sz;
        (opts, ideal_changed, min_changed)
    });
    if let Some((opts, ideal_changed, _min_changed)) = sizing_change {
        if ideal_changed && (opts & 2) != 0 {
            objc_msgSend(view as *mut c_void, intern_sel("invalidateIntrinsicContentSize"), 0, 0, 0, 0);
        }
        if allow_resize && (opts & (1 | 8)) != 0 {
            let win = objc_msgSend(view as *mut c_void, intern_sel("window"), 0, 0, 0, 0);
            if !win.is_null() && objc_msgSend(win, intern_sel("contentView"), 0, 0, 0, 0) as usize == view {
                let target = if (opts & 8) != 0 && ideal.0 >= 1.0 && ideal.1 >= 1.0 {
                    (ideal.0.min(1920.0), ideal.1.min(1080.0))
                } else if (opts & 1) != 0 {
                    (min_sz.0.min(1920.0).max(size.0), min_sz.1.min(1080.0).max(size.1))
                } else {
                    size
                };
                if (target.0 - size.0).abs() > 0.5 || (target.1 - size.1).abs() > 0.5 {
                    if crate::trace() {
                        eprintln!(
                            "[swiftui] hosting view {view:#x}: resizing window {win:?} from {size:?} to {target:?} (opts={opts:#x}, ideal={ideal:?}, min={min_sz:?})"
                        );
                    }
                    let sel = intern_sel("setContentSize:");
                    let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(
                        obuntu_abi_objc::runtime::object_getClass(win as *const c_void),
                        sel,
                    ) as usize;
                    if imp != 0 {
                        obuntu_abi_darwin::guest_call::call_c_fp(imp, &[win as u64, sel as u64], &[target.0, target.1]);
                        let new_size = view_size(view);
                        if (new_size.0 - size.0).abs() > 0.5 || (new_size.1 - size.1).abs() > 0.5 {
                            size = new_size;
                            ev = Evaluator::with_size(view as u64, size);
                            node = ev.eval(ptr, meta);
                        }
                    }
                }
            }
        }
    }
    let items = layout(&below(node, safe_top(view)), size.0, size.1);
    // Views that are gone are forgotten, so that they start afresh when they come back.
    let mut before = with_host(view, |h| std::mem::take(&mut h.watched)).unwrap_or_default();
    let changes: Vec<Box<dyn FnOnce()>> = ev
        .watched
        .iter()
        .filter_map(|w| w.call(before.remove(&(w.path.clone(), w.value.meta))))
        .collect();
    let watches_keys = ev.watches_keys;
    let wanted = std::mem::take(&mut ev.tasks);
    let wanted_presentations = std::mem::take(&mut ev.presentations);
    let measured = with_host(view, |h| std::mem::take(&mut h.measured)).unwrap_or_default();
    let (measured, measurements) = crate::lifetimes::measure(&items, &measured);
    let now = ev.watched.into_iter().map(|w| ((w.path, w.value.meta), w.value)).collect();
    let appear: Vec<std::rc::Rc<crate::swift::Closure>> = with_host(view, |h| {
        h.dirty = false;
        h.watched = now;
        h.watches_keys = watches_keys;
        h.measured = measured;
        h.size = size;
        let mut fresh = Vec::new();
        for it in &items {
            if let Item::Appear(c) = it {
                if h.appeared.insert(c.func) {
                    fresh.push(c.clone());
                }
            }
        }
        h.items = items;
        fresh
    })
    .unwrap_or_default();
    objc_msgSend(view as *mut c_void, intern_sel("setNeedsLayout:"), 0, 0, 0, 0);
    sync_subviews(view);
    for c in appear {
        if crate::trace() {
            eprintln!("[swiftui] appear {view:#x}: fn={:#x} ctx={:#x}", c.func, c.ctx);
        }
        c.call0();
    }
    let tasks = with_host(view, |h| std::mem::take(&mut h.tasks)).unwrap_or_default();
    let tasks = crate::lifetimes::settle(tasks, wanted);
    // Without a host any more they are called off here.
    let mut tasks = Some(tasks);
    with_host(view, |h| h.tasks = tasks.take().unwrap_or_default());
    drop(tasks);
    let prev_pres = with_host(view, |h| std::mem::take(&mut h.presentations)).unwrap_or_default();
    let mut next_pres = Some(crate::present::settle(view, prev_pres, wanted_presentations));
    with_host(view, |h| h.presentations = next_pres.take().unwrap_or_default());
    drop(next_pres);
    measurements.into_iter().for_each(|call| call());
    for (i, call) in changes.into_iter().enumerate() {
        if crate::trace() {
            eprintln!("[swiftui] change {view:#x}: #{i}");
        }
        call();
    }
}

/// Places app `NSView`s and native text fields where layout put them.
fn sync_subviews(view: usize) {
    let items = with_host(view, |h| h.items.clone()).unwrap_or_default();
    if has_hover(&items) && with_host(view, |h| !std::mem::replace(&mut h.tracking, true)).unwrap_or(false) {
        // NSTrackingMouseEnteredAndExited | MouseMoved | ActiveAlways | InVisibleRect.
        let cls = objc_getClass(c"NSTrackingArea".as_ptr()) as *mut c_void;
        let area = objc_msgSend(cls, intern_sel("alloc"), 0, 0, 0, 0);
        let area = objc_msgSend(area, intern_sel("initWithRect:options:owner:userInfo:"), 0x01 | 0x02 | 0x80 | 0x200, view, 0, 0);
        objc_msgSend(view as *mut c_void, intern_sel("addTrackingArea:"), area as usize, 0, 0, 0);
    }
    let mut field_index = 0usize;
    sync_items(view, &items, &mut field_index);
}

fn has_hover(items: &[Item]) -> bool {
    items.iter().any(|i| match i {
        Item::Hover { .. } => true,
        Item::Masked { content, mask } => has_hover(content) || has_hover(mask),
        Item::Filtered { content, .. } | Item::Blended { content, .. } => has_hover(content),
        _ => false,
    })
}

fn sync_items(view: usize, items: &[Item], field_index: &mut usize) {
    for it in items {
        match it {
            Item::Platform { rect, view: sub } => {
                let known = with_host(view, |h| !h.platform.insert(*sub)).unwrap_or(true);
                if !known {
                    obuntu_bridge_appkit::views::view_add_subview(view as *mut c_void, *sub as *mut c_void);
                }
                obuntu_bridge_appkit::views::set_view_frame(*sub as *mut c_void, CGRect::new(rect.x, rect.y, rect.w, rect.h));
                if crate::trace() {
                    let st = store().lock().unwrap();
                    let cls_name = |p: usize| -> String {
                        let c = obuntu_abi_objc::runtime::object_getClass(p as *const c_void);
                        if c.is_null() {
                            return "nil".into();
                        }
                        let n = obuntu_abi_objc::runtime::class_getName(c);
                        if n.is_null() { "?".into() } else { unsafe { std::ffi::CStr::from_ptr(n) }.to_string_lossy().into_owned() }
                    };
                    let mut desc = format!("{}({sub:#x}) rect=({:.1},{:.1},{:.1},{:.1})", cls_name(*sub), rect.x, rect.y, rect.w, rect.h);
                    if let Some(v) = st.views.get(sub) {
                        for &c1 in &v.subviews {
                            if let Some(cv) = st.views.get(&c1) {
                                desc.push_str(&format!(" -> {}({c1:#x} f={:?} m={:#x})", cls_name(c1), (cv.frame.origin.x, cv.frame.origin.y, cv.frame.size.width, cv.frame.size.height), cv.autoresizing_mask));
                                for &c2 in &cv.subviews {
                                    if let Some(dv) = st.views.get(&c2) {
                                        desc.push_str(&format!(" -> {}({c2:#x} f={:?} m={:#x})", cls_name(c2), (dv.frame.origin.x, dv.frame.origin.y, dv.frame.size.width, dv.frame.size.height), dv.autoresizing_mask));
                                    }
                                }
                            }
                        }
                    }
                    eprintln!("[swiftui] platform: {desc}");
                }
            }
            Item::TextInput { rect, binding, prompt, focus, .. } => {
                let idx = *field_index;
                let current = read_string_binding(binding);
                let existing = with_host(view, |h| h.fields.get(idx).cloned()).flatten();
                let field = match existing {
                    Some((field, last)) => {
                        let shown = field_text(field);
                        if shown != last {
                            write_string_binding(binding, &shown);
                            with_host(view, |h| h.fields[idx].1 = shown.clone());
                        } else if current != last {
                            set_field_text(field, &current);
                            with_host(view, |h| h.fields[idx].1 = current.clone());
                        }
                        field
                    }
                    None => {
                        let field = obuntu_bridge_appkit::views::make_text_field(&current, CGRect::new(rect.x, rect.y, rect.w, rect.h)) as usize;
                        let ph = obuntu_abi_foundation::strings::nsstring_from_str(prompt);
                        objc_msgSend(field as *mut c_void, intern_sel("setPlaceholderString:"), ph as usize, 0, 0, 0);
                        objc_msgSend(field as *mut c_void, intern_sel("setEditable:"), 1, 0, 0, 0);
                        obuntu_bridge_appkit::views::view_add_subview(view as *mut c_void, field as *mut c_void);
                        with_host(view, |h| h.fields.push((field, current.clone())));
                        field
                    }
                };
                obuntu_bridge_appkit::views::set_view_frame(field as *mut c_void, CGRect::new(rect.x, rect.y, rect.w, rect.h));
                if let Some(spec) = focus {
                    sync_focus(view, field, spec);
                }
                *field_index += 1;
            }
            Item::Masked { content, mask } => {
                sync_items(view, content, field_index);
                sync_items(view, mask, field_index);
            }
            Item::Filtered { content, .. } | Item::Blended { content, .. } => {
                sync_items(view, content, field_index);
            }
            _ => {}
        }
    }
}

/// Whether native text field `field` is being edited (it, or the field editor working for
/// it, is its window's first responder).
fn field_has_focus(field: usize) -> bool {
    let win = objc_msgSend(field as *mut c_void, intern_sel("window"), 0, 0, 0, 0);
    if win.is_null() {
        return false;
    }
    let fr = objc_msgSend(win, intern_sel("firstResponder"), 0, 0, 0, 0) as usize;
    if fr == field {
        return true;
    }
    if fr == 0 || objc_msgSend(fr as *mut c_void, intern_sel("respondsToSelector:"), intern_sel("delegate") as usize, 0, 0, 0).is_null() {
        return false;
    }
    objc_msgSend(fr as *mut c_void, intern_sel("delegate"), 0, 0, 0, 0) as usize == field
}

/// Keeps a text field's focus and its `@FocusState` in step: focus the user moves is
/// stored in the state; focus the app assigns moves the field.
fn sync_focus(view: usize, field: usize, spec: &crate::model::FocusSpec) {
    let native = field_has_focus(field);
    let wanted = spec.is_focused();
    let (last_native, last_wanted) = with_host(view, |h| h.focus.get(&field).copied()).flatten().unwrap_or((native, !wanted));
    if native != last_native {
        spec.set_focused(native);
    } else if wanted != last_wanted && wanted != native {
        let win = objc_msgSend(field as *mut c_void, intern_sel("window"), 0, 0, 0, 0);
        if !win.is_null() {
            let target = if wanted { field } else { 0 };
            objc_msgSend(win, intern_sel("makeFirstResponder:"), target, 0, 0, 0);
        }
    }
    let state = (field_has_focus(field), spec.is_focused());
    with_host(view, |h| h.focus.insert(field, state));
}

fn field_text(field: usize) -> String {
    let s = objc_msgSend(field as *mut c_void, intern_sel("stringValue"), 0, 0, 0, 0);
    obuntu_abi_foundation::strings::nsstring_to_string(s).unwrap_or_default()
}

fn set_field_text(field: usize, text: &str) {
    let s = obuntu_abi_foundation::strings::nsstring_from_str(text);
    objc_msgSend(field as *mut c_void, intern_sel("setStringValue:"), s as usize, 0, 0, 0);
}

fn read_string_binding(b: &crate::model::Binding) -> String {
    let mut out = [0u64; 2];
    crate::state::binding_read(b.value.addr(), b.value.meta, out.as_mut_ptr() as usize);
    crate::swift::string_from_words(out[0], out[1])
}

fn write_string_binding(b: &crate::model::Binding, s: &str) {
    let w = crate::swift::make_string(s);
    crate::state::binding_write(b.value.addr(), b.value.meta, w.as_ptr() as usize);
}

/// The current `CGContext` of `NSGraphicsContext`.
fn current_cg_context() -> *mut CGContext {
    let cls = objc_getClass(c"NSGraphicsContext".as_ptr()) as *mut c_void;
    let gc = objc_msgSend(cls, intern_sel("currentContext"), 0, 0, 0, 0);
    if gc.is_null() {
        return std::ptr::null_mut();
    }
    objc_msgSend(gc, intern_sel("CGContext"), 0, 0, 0, 0) as *mut CGContext
}

extern "C-unwind" fn host_draw_rect(view: *mut c_void, _sel: *const c_char, _x: f64, _y: f64, _w: f64, _h: f64) {
    let view = view as usize;
    update(view);
    let ctx = current_cg_context();
    if ctx.is_null() {
        return;
    }
    let (items, fields, host_height) = with_host(view, |h| {
        let fields: Vec<usize> = h.fields.iter().map(|(f, _)| *f).collect();
        (h.items.clone(), fields, h.size.1)
    })
    .unwrap_or_default();
    if crate::trace() {
        let kinds: Vec<&str> = items.iter().map(crate::layout::item_kind).collect();
        eprintln!("[swiftui] draw {view:#x}: {} items {:?}", items.len(), kinds.iter().take(40).collect::<Vec<_>>());
        if std::env::var_os("OBUNTU_MAC_TRACE_SWIFTUI_ITEMS").is_some() {
            trace_items(&items, 1);
        }
    }
    let mut host_draw = crate::render::HostDraw { host_height, fields: &fields, field_idx: 0 };
    crate::render::draw_in_host(unsafe { &mut *ctx }, &items, &mut host_draw);
}

/// Lists what is drawn, and what is inside of it.
fn trace_items(items: &[Item], depth: usize) {
    let pad = "  ".repeat(depth);
    for it in items {
        match it {
            Item::Text { rect, lines, .. } => {
                let t: Vec<String> = lines.iter().flatten().map(|r| format!("{:?} {:?} {:?}", r.text, r.paint, r.font.size)).collect();
                eprintln!("[swiftui] {pad}text {rect:?} {t:?}");
            }
            Item::Image { rect, src, tint, .. } => eprintln!("[swiftui] {pad}image {rect:?} {src:?} {tint:?}"),
            Item::Fill { rect, paint, .. } => eprintln!("[swiftui] {pad}fill {rect:?} {paint:?}"),
            Item::Bezel { rect, style, .. } => eprintln!("[swiftui] {pad}bezel {rect:?} {style:?}"),
            Item::PushOpacity(o) => eprintln!("[swiftui] {pad}opacity {o}"),
            Item::Blended { content, mode } => {
                eprintln!("[swiftui] {pad}blended with {mode}:");
                trace_items(content, depth + 1);
            }
            Item::Masked { content, mask } => {
                eprintln!("[swiftui] {pad}masked:");
                trace_items(content, depth + 1);
                eprintln!("[swiftui] {pad}by:");
                trace_items(mask, depth + 1);
            }
            Item::Filtered { content, .. } => {
                eprintln!("[swiftui] {pad}filtered:");
                trace_items(content, depth + 1);
            }
            other => eprintln!("[swiftui] {pad}{}", crate::layout::item_kind(other)),
        }
    }
}

/// The event's location in `view`'s coordinates (top-left origin).
fn local_point(view: usize, ev: *mut c_void) -> (f64, f64) {
    let f: extern "C-unwind" fn(*mut c_void, *const c_char) -> obuntu_bridge_cg::CGPoint = unsafe {
        std::mem::transmute(obuntu_abi_objc::runtime::class_getMethodImplementation(
            obuntu_abi_objc::runtime::object_getClass(ev as *const c_void),
            intern_sel("locationInWindow"),
        ))
    };
    let p = f(ev, intern_sel("locationInWindow"));
    let q = obuntu_bridge_appkit::views::convert_point(p, 0, view);
    (q.x, q.y)
}

fn hit_at(view: usize, x: f64, y: f64) -> Option<(usize, HitTarget)> {
    with_host(view, |h| {
        h.items.iter().enumerate().rev().find_map(|(i, it)| match it {
            Item::Hit { rect, target } if rect.contains(x, y) => Some((i, target.clone())),
            _ => None,
        })
    })
    .flatten()
}

extern "C-unwind" fn host_mouse_down(view: *mut c_void, _sel: *const c_char, ev: *mut c_void) {
    let (x, y) = local_point(view as usize, ev);
    let hit = hit_at(view as usize, x, y);
    with_host(view as usize, |h| h.pressed = hit.as_ref().map(|h| h.0));
    if let Some((_, HitTarget::Button(_, id))) = hit {
        // The button redraws pressed, and an app style sees `configuration.isPressed`.
        PRESSED.with(|p| *p.borrow_mut() = Some((view as u64, id)));
        schedule_update(view as u64);
    }
}

/// Calls hover actions whose area the pointer entered or left; `None` means it left the view.
fn update_hover(view: usize, point: Option<(f64, f64)>) {
    let areas: Vec<(Rect, std::rc::Rc<crate::swift::Closure>)> = with_host(view, |h| {
        h.items.iter().filter_map(|i| match i {
            Item::Hover { rect, action } => Some((*rect, action.clone())),
            _ => None,
        }).collect()
    })
    .unwrap_or_default();
    let mut changes = Vec::new();
    with_host(view, |h| {
        for (rect, action) in &areas {
            let key = (action.func, action.ctx);
            let inside = point.is_some_and(|(x, y)| rect.contains(x, y));
            if inside != h.hovered.contains(&key) {
                if inside {
                    h.hovered.insert(key);
                } else {
                    h.hovered.remove(&key);
                }
                changes.push((action.clone(), inside));
            }
        }
    });
    if changes.is_empty() {
        return;
    }
    for (action, inside) in changes {
        action.call(0, &[inside as u64], &[]);
    }
    schedule_update(view as u64);
}

extern "C-unwind" fn host_mouse_moved(view: *mut c_void, _sel: *const c_char, ev: *mut c_void) {
    let p = local_point(view as usize, ev);
    update_hover(view as usize, Some(p));
}

extern "C-unwind" fn host_mouse_exited(view: *mut c_void, _sel: *const c_char, _ev: *mut c_void) {
    update_hover(view as usize, None);
}

thread_local! {
    /// The button the mouse is held down on: hosting view and position.
    static PRESSED: std::cell::RefCell<Option<(u64, std::rc::Rc<[u32]>)>> = const { std::cell::RefCell::new(None) };
}

/// Whether the mouse is held down on the button at position `id` of `host`.
pub fn is_pressed(host: u64, id: &[u32]) -> bool {
    PRESSED.with(|p| p.borrow().as_ref().is_some_and(|(h, i)| *h == host && **i == *id))
}

/// `performKeyEquivalent:`: runs the action of a `.keyboardShortcut` matching the event.
extern "C-unwind" fn host_perform_key_equivalent(view: *mut c_void, _sel: *const c_char, ev: *mut c_void) -> bool {
    let view = view as usize;
    let chars = objc_msgSend(ev, intern_sel("charactersIgnoringModifiers"), 0, 0, 0, 0);
    let key = obuntu_abi_foundation::strings::nsstring_to_string(chars).unwrap_or_default().to_lowercase();
    let flags = objc_msgSend(ev, intern_sel("modifierFlags"), 0, 0, 0, 0) as u64;
    // `EventModifiers`: shift 2, control 4, option 8, command 16.
    let held = event_modifiers(flags) & 0x1e;
    let target = with_host(view, |h| {
        h.items.iter().find_map(|it| match it {
            Item::Shortcut { key: k, modifiers, target } if k.to_lowercase() == key && modifiers & 0x1e == held => Some(target.clone()),
            _ => None,
        })
    })
    .flatten();
    let Some(target) = target else { return false };
    run_target(target);
    schedule_update(view as u64);
    true
}

fn run_target(target: HitTarget) {
    match target {
        HitTarget::Button(c, _) | HitTarget::Tap(c, _) => c.call0(),
        HitTarget::Toggle(b) => {
            let on = crate::render::read_bool_binding(&b);
            crate::render::write_bool_binding(&b, !on);
        }
        HitTarget::Link(url) => crate::environment::open_url(&url),
    }
}

extern "C-unwind" fn host_mouse_up(view: *mut c_void, _sel: *const c_char, ev: *mut c_void) {
    let view = view as usize;
    let (x, y) = local_point(view, ev);
    let pressed = with_host(view, |h| h.pressed.take()).flatten();
    let button = PRESSED.with(|p| p.borrow_mut().take());
    if button.is_some() {
        schedule_update(view as u64);
    }
    let Some((i, target)) = hit_at(view, x, y) else { return };
    // Items move when the pressed look differs, so buttons are matched by position.
    let same = match (&button, &target) {
        (Some((_, down)), HitTarget::Button(_, up)) => down == up,
        (None, HitTarget::Button(..)) | (Some(_), _) => false,
        _ => pressed == Some(i),
    };
    if !same {
        return;
    }
    run_target(target);
    schedule_update(view as u64);
}

extern "C-unwind" fn host_size(view: *mut c_void, _: *const c_char) -> obuntu_bridge_cg::CGSize {
    let (w, h) = fitting_size(view as usize).unwrap_or((-1.0, -1.0));
    obuntu_bridge_cg::CGSize { width: w.ceil(), height: h.ceil() }
}

/// The least and the most room the content can use, for what lays the view out beside others.
extern "C-unwind" fn host_bounds(view: *mut c_void, _: *const c_char) -> obuntu_bridge_cg::CGRect {
    const ENDLESS: f64 = 1e6;
    let Some((ptr, meta)) = host_root_ptr(view as usize) else { return obuntu_bridge_cg::CGRect::new(0.0, 0.0, f64::INFINITY, f64::INFINITY) };
    let node = below(Evaluator::new(view as u64).eval(ptr, meta), safe_top(view as usize));
    let (least, most) = (crate::layout::min_size(&node), crate::layout::size(&node, crate::layout::Proposal::new(ENDLESS, ENDLESS), &Default::default()));
    let up_to = |n: f64| if n >= ENDLESS * 0.5 { f64::INFINITY } else { n.ceil() };
    obuntu_bridge_cg::CGRect::new(least.0.ceil(), least.1.ceil(), up_to(most.0), up_to(most.1))
}
/// The ideal size of a hosting view's content.
pub fn fitting_size(view: usize) -> Option<(f64, f64)> {
    let (ptr, meta) = host_root_ptr(view)?;
    let mut ev = Evaluator::new(view as u64);
    Some(crate::layout::ideal_size(&ev.eval(ptr, meta)))
}

/// Area of the display list; used by tests.
pub fn items_of(view: usize) -> Vec<Item> {
    with_host(view, |h| h.items.clone()).unwrap_or_default()
}

pub fn rect_of(item: &Item) -> Option<Rect> {
    match item {
        Item::Text { rect, .. } | Item::Fill { rect, .. } | Item::Image { rect, .. } | Item::Bezel { rect, .. } => Some(*rect),
        _ => None,
    }
}

/// Registers a presentation's dismiss handler so `@Environment(\.dismiss)` can close it.
pub(crate) fn register_dismiss(action: Box<dyn FnOnce()>) -> u64 {
    let token = NEXT_DISMISS_TOKEN.with(|n| {
        let v = n.get();
        n.set(v + 1);
        v
    });
    DISMISS_STACK.with(|s| s.borrow_mut().push((token, action)));
    token
}

/// Removes a dismiss handler when a presentation is dismissed programmatically.
pub(crate) fn unregister_dismiss(token: u64) {
    DISMISS_STACK.with(|s| {
        let mut stack = s.borrow_mut();
        if let Some(pos) = stack.iter().rposition(|(t, _)| *t == token) {
            let _ = stack.remove(pos);
        }
    });
}

/// Dismisses the topmost SwiftUI presentation (sheet or popover), or the key window's
/// AppKit sheet if presented directly via AppKit.
pub fn dismiss_current() {
    let popped = DISMISS_STACK.with(|s| s.borrow_mut().pop());
    if let Some((_, action)) = popped {
        action();
        return;
    }
    let app = objc_msgSend(objc_getClass(c"NSApplication".as_ptr()) as *mut c_void, intern_sel("sharedApplication"), 0, 0, 0, 0);
    if !app.is_null() {
        let key = objc_msgSend(app, intern_sel("keyWindow"), 0, 0, 0, 0);
        if !key.is_null() {
            let parent = objc_msgSend(key, intern_sel("sheetParent"), 0, 0, 0, 0);
            if !parent.is_null() {
                objc_msgSend(parent, intern_sel("endSheet:"), key as usize, 0, 0, 0);
            }
        }
    }
}

/// `NSWindow.beginSheet(content:completionHandler:) -> HostingSheetRepresentation<Content>`.
/// arg0 = content_fn, arg1 = content_ctx, arg2 = completion_fn, arg3 = completion_ctx,
/// arg4 = Content.Type, arg5 = Content: View, self_ = NSWindow.
extern "C" fn window_begin_sheet(f: &mut SwiftFrame) {
    let parent = f.self_ as usize;
    let content_fn = f.arg(0) as usize;
    let content_ctx = f.arg(1) as usize;
    let comp_fn = f.arg(2) as usize;
    let comp_ctx = f.arg(3) as usize;
    let content_ty = f.arg(4) as usize;
    let completion = (comp_fn >= 0x1000).then(|| crate::swift::Closure::new(comp_fn, comp_ctx));
    let mut sheet_win = 0usize;
    if parent >= 0x1000 && content_fn >= 0x1000 && content_ty >= 0x1000 {
        let root = Value::init_with(content_ty, |buf| {
            crate::swift::call(content_fn, content_ctx, buf, &[]);
        });
        let hv = make_hosting_view(root);
        if !hv.is_null() {
            let ideal = with_host(hv as usize, |h| h.last_ideal).unwrap_or((320.0, 120.0));
            let w = ideal.0.max(240.0);
            let h = ideal.1.max(80.0);
            let ns_win = objc_getClass(c"NSWindow".as_ptr()) as *mut c_void;
            let raw = objc_msgSend(ns_win, intern_sel("alloc"), 0, 0, 0, 0);
            let win = objc_msgSend(raw, intern_sel("init"), 0, 0, 0, 0);
            if !win.is_null() {
                obuntu_bridge_appkit::views::set_view_frame(hv, CGRect::new(0.0, 0.0, w, h));
                objc_msgSend(win, intern_sel("setContentView:"), hv as usize, 0, 0, 0);
                if let Some(ws) = obuntu_bridge_appkit::window::windows().lock().unwrap().get_mut(&(win as usize)) {
                    ws.frame.size.width = w;
                    ws.frame.size.height = h;
                }
                sheet_win = win as usize;
                register_dismiss(Box::new(move || {
                    objc_msgSend(parent as *mut c_void, intern_sel("endSheet:"), sheet_win, 0, 0, 0);
                    if let Some(cb) = completion {
                        cb.call(0, &[], &[]);
                    }
                }));
                objc_msgSend(parent as *mut c_void, intern_sel("beginSheet:completionHandler:"), sheet_win, 0, 0, 0);
            }
        }
    }
    f.ret1(crate::boxes::new_box((parent, sheet_win)) as u64);
}

crate::swift_fns! {
    "_$sSo8NSWindowC7SwiftUIE10beginSheet7content17completionHandlerAbCE07HostingE14RepresentationCy_xGxyXE_yycSgtAC4ViewRzlF" => obuntu_sui_win_begin_sheet: window_begin_sheet,
    "_$s7SwiftUI13NSHostingViewC04rootD0ACyxGx_tcfC" => obuntu_sui_hv_init_alloc: hv_init_alloc,
    "_$s7SwiftUI13NSHostingViewC04rootD0ACyxGx_tcfc" => obuntu_sui_hv_init_instance: hv_init_instance,
    "_$s7SwiftUI13NSHostingViewC5coder04rootD0ACyxGSgSo7NSCoderC_xtcfC" => obuntu_sui_hv_init_coder_alloc: hv_init_coder,
    "_$s7SwiftUI13NSHostingViewC5coder04rootD0ACyxGSgSo7NSCoderC_xtcfc" => obuntu_sui_hv_init_coder: hv_init_coder,
    "_$s7SwiftUI13NSHostingViewC04rootD0xvgTj" => obuntu_sui_hv_root_get: hv_root_get,
    "_$s7SwiftUI13NSHostingViewC04rootD0xvsTj" => obuntu_sui_hv_root_set: hv_root_set,
    "_$s7SwiftUI13NSHostingViewC04rootD0xvMTj" => obuntu_sui_hv_root_modify: hv_root_modify,
    "_$s7SwiftUI13NSHostingViewC13sizingOptionsAA0c6SizingF0VvgTj" => obuntu_sui_hv_get_sizing: hv_get_sizing_options,
    "_$s7SwiftUI13NSHostingViewC13sizingOptionsAA0c6SizingF0VvsTj" => obuntu_sui_hv_set_sizing: hv_set_sizing_options,
    "_$s7SwiftUI13NSHostingViewC15safeAreaRegionsAA04SafefG0VvgTj" => obuntu_sui_hv_get_sar: hv_get_safe_area_regions,
    "_$s7SwiftUI13NSHostingViewC15safeAreaRegionsAA04SafefG0VvsTj" => obuntu_sui_hv_set_sar: hv_set_safe_area_regions,
    "_$s7SwiftUI19NSHostingControllerC8rootViewACyxGx_tcfC" => obuntu_sui_hc_init_alloc: hc_init_alloc,
    "_$s7SwiftUI19NSHostingControllerC8rootViewACyxGx_tcfc" => obuntu_sui_hc_init_instance: hc_init_instance,
    "_$s7SwiftUI19NSHostingControllerC5coder8rootViewACyxGSgSo7NSCoderC_xtcfC" => obuntu_sui_hc_init_coder_alloc: hv_init_coder,
    "_$s7SwiftUI19NSHostingControllerC5coder8rootViewACyxGSgSo7NSCoderC_xtcfc" => obuntu_sui_hc_init_coder: hv_init_coder,
    "_$s7SwiftUI19NSHostingControllerC8rootViewxvgTj" => obuntu_sui_hc_root_get: hc_root_get,
    "_$s7SwiftUI19NSHostingControllerC8rootViewxvsTj" => obuntu_sui_hc_root_set: hc_root_set,
    "_$s7SwiftUI19NSHostingControllerC8rootViewxvMTj" => obuntu_sui_hc_root_modify: hc_root_modify,
    "_$s7SwiftUI19NSHostingControllerC13sizingOptionsAA0c6SizingF0VvgTj" => obuntu_sui_hc_get_sizing: hc_get_sizing_options,
    "_$s7SwiftUI19NSHostingControllerC13sizingOptionsAA0c6SizingF0VvsTj" => obuntu_sui_hc_set_sizing: hc_set_sizing_options,
    "_$s7SwiftUI19NSHostingControllerC15safeAreaRegionsAA04SafefG0VvgTj" => obuntu_sui_hc_get_safe_area: hc_get_safe_area_regions,
    "_$s7SwiftUI19NSHostingControllerC15safeAreaRegionsAA04SafefG0VvsTj" => obuntu_sui_hc_set_safe_area: hc_set_safe_area_regions,
    "_$s7SwiftUI19NSHostingControllerC20sceneBridgingOptionsAA0c5ScenefG0VvsTj" => obuntu_sui_hc_set_bridging: hc_set_scene_bridging_options,
    "_$s7SwiftUI19NSHostingControllerC12sizeThatFits2inSo6CGSizeVAG_tFTj" => obuntu_sui_hc_size_that_fits: hc_size_that_fits,
}

fn instantiate_hosting(desc: *const c_void, args: &[usize]) -> *const c_void {
    let controller = HOSTING_DESCS.get().map(|d| d.1 == desc as usize).unwrap_or(false);
    let content = args.first().copied().unwrap_or(0);
    class_for(controller, content) as *const c_void
}

static HOSTING_DESCS: OnceLock<(usize, usize)> = OnceLock::new();

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    register_swift_fns(syms);
    let (view_desc, controller_desc) = hosting_descs();
    syms.insert("_$s7SwiftUI13NSHostingViewCMn", view_desc);
    syms.insert("_$s7SwiftUI19NSHostingControllerCMn", controller_desc);
    syms.insert("_$s7SwiftUI13NSHostingViewCMa", ma_hosting_view as *const () as usize);
    syms.insert("_$s7SwiftUI19NSHostingControllerCMa", ma_hosting_controller as *const () as usize);
}

#[cfg(test)]
mod key_tests {
    #[test]
    fn modifier_flags_become_event_modifiers() {
        let of = super::event_modifiers;
        assert_eq!((of(1 << 16), of(1 << 17), of(1 << 18), of(1 << 19), of(1 << 20)), (1, 2, 4, 8, 16));
        assert_eq!((of(1 << 21), of(1 << 22), of(1 << 23)), (32, 0, 64));
        assert_eq!(of(1 << 17 | 1 << 20 | 0x108), 18);
    }
}
