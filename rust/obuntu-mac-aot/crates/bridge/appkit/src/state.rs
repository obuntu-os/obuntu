//! Shared AppKit object state tables, string bridge, and 2D Cocoa view tree compositor.

use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_objc::runtime::{
    class_addMethod, class_createInstance, class_respondsToSelector, is_objc_object,
    objc_allocateClassPair, objc_getClass, objc_msgSend, objc_registerClassPair, objc_release,
    objc_retain, object_getClass, ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CALayer, CGContext, CGRect};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewKind {
    Plain,
    TextField,
    Button,
    Box,
    ScrollView,
}

#[derive(Debug, Clone)]
pub struct ViewState {
    pub kind: ViewKind,
    pub frame: CGRect,
    pub bounds: Option<CGRect>,
    pub subviews: Vec<usize>,
    pub superview: usize,
    pub window: usize,
    pub hidden: bool,
    /// How solid the view is, with all in it.
    pub alpha: f64,
    pub needs_display: bool,
    pub wants_layer: bool,
    pub layer: Option<CALayer>,
    pub objc_layer: usize,
    pub posts_frame_changed_notifications: bool,
    pub posts_bounds_changed_notifications: bool,
    pub autoresizing_mask: usize,
    pub autoresizes_subviews: bool,
    pub clips_to_bounds: bool,
    pub tracking_areas: Vec<usize>,
    pub dragged_types: Vec<String>,
    pub next_key_view: usize,
    pub allowed_touch_types: usize,
    pub text: String,
    pub font_family: String,
    pub font_size: f64,
    pub font_bold: bool,
    pub text_color: [f32; 4],
    /// Where the ink and the background are from, if they are others in the dark.
    pub text_from: usize,
    pub bg_from: usize,
    pub bg_color: [f32; 4],
    pub border_color: [f32; 4],
    pub corner_radius: f64,
    pub draws_background: bool,
    pub target: usize,
    pub action_sel: usize,
    pub enabled: bool,
    pub control_state: isize,
    pub button_type: usize,
    pub bezel_style: usize,
}

impl ViewState {
    pub fn new(kind: ViewKind, frame: CGRect) -> Self {
        let (bg, border, radius, draws_bg) = match kind {
            // These draw themselves; see `controls` and `indicators`.
            ViewKind::Button | ViewKind::Box | ViewKind::ScrollView => ([0.0; 4], [0.0; 4], 0.0, false),
            ViewKind::TextField => ([0.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.0], 0.0, false),
            ViewKind::Plain => ([0.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.0], 0.0, false),
        };
        Self {
            kind,
            frame,
            bounds: None,
            subviews: Vec::new(),
            superview: 0,
            window: 0,
            hidden: false,
            alpha: 1.0,
            needs_display: true,
            wants_layer: false,
            layer: None,
            objc_layer: 0,
            posts_frame_changed_notifications: true,
            posts_bounds_changed_notifications: false,
            autoresizing_mask: 0,
            autoresizes_subviews: true,
            clips_to_bounds: false,
            tracking_areas: Vec::new(),
            dragged_types: Vec::new(),
            next_key_view: 0,
            allowed_touch_types: 0,
            text: String::new(),
            font_family: "SF Pro".into(),
            font_size: 13.0,
            font_bold: false,
            text_color: [0.95, 0.96, 0.98, 1.0],
            text_from: crate::color::USUAL_INK,
            bg_from: 0,
            bg_color: bg,
            border_color: border,
            corner_radius: radius,
            draws_background: draws_bg,
            target: 0,
            action_sel: 0,
            enabled: true,
            control_state: 0,
            button_type: 0,
            bezel_style: 1,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FontState {
    pub family: String,
    pub font_name: String,
    pub display_name: String,
    pub size: f64,
    pub weight: f64,
    pub fixed_pitch: bool,
    pub symbolic_traits: u32,
    pub descriptor: usize,
}

impl FontState {
    pub fn new(family: &str, size: f64) -> Self {
        let sz = if size.is_finite() && size > 0.0 { size } else { 13.0 };
        Self {
            family: family.to_owned(),
            font_name: family.to_owned(),
            display_name: family.to_owned(),
            size: sz,
            weight: 0.0,
            fixed_pitch: false,
            symbolic_traits: 0,
            descriptor: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MenuItemState {
    pub title: String,
    pub action_sel: usize,
    pub key_equivalent: String,
    pub submenu: usize,
    pub target: usize,
    pub enabled: bool,
    pub state: isize,
    pub tag: isize,
    pub represented_object: usize,
    pub key_equivalent_modifier_mask: usize,
    pub is_separator: bool,
    pub hidden: bool,
    pub parent_menu: usize,
}

impl Default for MenuItemState {
    fn default() -> Self {
        Self {
            title: String::new(),
            action_sel: 0,
            key_equivalent: String::new(),
            submenu: 0,
            target: 0,
            enabled: true,
            state: 0,
            tag: 0,
            represented_object: 0,
            key_equivalent_modifier_mask: 1 << 20, // NSEventModifierFlagCommand
            is_separator: false,
            hidden: false,
            parent_menu: 0,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct MenuState {
    pub title: String,
    pub items: Vec<usize>,
    pub delegate: usize,
    pub supermenu: usize,
}

#[derive(Default)]
pub struct AppKitStore {
    pub views: HashMap<usize, ViewState>,
    pub colors: HashMap<usize, [f32; 4]>,
    pub fonts: HashMap<usize, FontState>,
    pub images: HashMap<usize, (f64, f64)>,
    pub menus: HashMap<usize, MenuState>,
    pub menu_items: HashMap<usize, MenuItemState>,
    pub windows_menu: usize,
    pub help_menu: usize,
    pub services_menu: usize,
    pub search_handlers: Vec<usize>,
    pub strings: HashMap<usize, String>,
}

static STORE: OnceLock<Mutex<AppKitStore>> = OnceLock::new();

pub fn store() -> &'static Mutex<AppKitStore> {
    STORE.get_or_init(|| Mutex::new(AppKitStore::default()))
}

// --- NSNotificationCenter & Delegate Notification Dispatch ---

static NOTIF_RECORDS: OnceLock<Mutex<HashMap<usize, (String, usize)>>> = OnceLock::new();
static OBUNTU_NOTIF_CLS: OnceLock<usize> = OnceLock::new();

fn notif_records() -> &'static Mutex<HashMap<usize, (String, usize)>> {
    NOTIF_RECORDS.get_or_init(|| Mutex::new(HashMap::new()))
}

extern "C-unwind" fn obuntu_notif_name(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let n = notif_records()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .map(|(s, _)| s.clone())
        .unwrap_or_default();
    init_foundation_classes();
    nsstring_from_str(&n)
}

extern "C-unwind" fn obuntu_notif_object(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    notif_records()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .map(|(_, o)| *o)
        .unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn obuntu_notif_user_info(_obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    std::ptr::null_mut()
}

fn make_appkit_notification(name: &str, obj: *mut c_void) -> *mut c_void {
    init_foundation_classes();
    let cls_addr = *OBUNTU_NOTIF_CLS.get_or_init(|| {
        let cname = CString::new("_ObuntuAppKitNotification").unwrap();
        let existing = objc_getClass(cname.as_ptr());
        if !existing.is_null() {
            return existing as usize;
        }
        let super_cls = objc_getClass(b"NSNotification\0".as_ptr() as *const c_char);
        let cls = objc_allocateClassPair(super_cls, cname.as_ptr(), 0);
        class_addMethod(cls, intern_sel("name"), obuntu_notif_name as *const c_void, std::ptr::null());
        class_addMethod(cls, intern_sel("object"), obuntu_notif_object as *const c_void, std::ptr::null());
        class_addMethod(cls, intern_sel("userInfo"), obuntu_notif_user_info as *const c_void, std::ptr::null());
        objc_registerClassPair(cls);
        cls as usize
    });
    let inst = class_createInstance(cls_addr as *const ObjcClass, 0);
    if !inst.is_null() {
        notif_records().lock().unwrap().insert(inst as usize, (name.to_owned(), obj as usize));
    }
    inst
}

/// Post a notification to `[NSNotificationCenter defaultCenter]`.
/// Callers MUST NOT hold any AppKit mutex locks when invoking this function.
pub fn post_notification(name: &str, obj: *mut c_void) {
    init_foundation_classes();
    let nc_cls = objc_getClass(b"NSNotificationCenter\0".as_ptr() as *const c_char);
    if nc_cls.is_null() {
        return;
    }
    let center = objc_msgSend(nc_cls as *mut c_void, intern_sel("defaultCenter"), 0, 0, 0, 0);
    if center.is_null() {
        return;
    }
    let ns_name = nsstring_from_str(name);
    objc_msgSend(
        center,
        intern_sel("postNotificationName:object:"),
        ns_name as usize,
        obj as usize,
        0,
        0,
    );
}

/// Post a notification to `[NSNotificationCenter defaultCenter]` AND invoke the matching
/// `NSWindowDelegate` / `NSApplicationDelegate` selector if `delegate` responds to it.
/// Callers MUST NOT hold any AppKit mutex locks when invoking this function.
pub fn post_notification_and_delegate(
    name: &str,
    obj: *mut c_void,
    delegate: *mut c_void,
    delegate_sel: &str,
) {
    post_notification(name, obj);
    if !delegate.is_null() && !delegate_sel.is_empty() {
        let del_cls = object_getClass(delegate as *const c_void);
        let sel = intern_sel(delegate_sel);
        if !del_cls.is_null() && class_respondsToSelector(del_cls, sel) {
            let notif = make_appkit_notification(name, obj);
            objc_msgSend(delegate, sel, notif as usize, 0, 0, 0);
        }
    }
}

/// Safely retain an ObjC object handle if non-null and valid.
/// Callers MUST NOT hold any AppKit mutex locks when invoking this function.
pub fn retain_objc(ptr: usize) {
    if ptr != 0 && is_objc_object(ptr as *const c_void) {
        objc_retain(ptr as *mut c_void);
    }
}

/// Safely release an ObjC object handle if non-null and valid.
/// Callers MUST NOT hold any AppKit mutex locks when invoking this function.
pub fn release_objc(ptr: usize) {
    if ptr != 0 && is_objc_object(ptr as *const c_void) {
        objc_release(ptr as *mut c_void);
    }
}

/// Extract a Rust `String` from an AppKit string handle, an ObjC `NSString` (`UTF8String`),
/// or a raw NUL-terminated C string pointer.
pub fn extract_string(ptr: *const c_void) -> String {
    if ptr.is_null() {
        return String::new();
    }
    if let Ok(st) = store().lock() {
        if let Some(s) = st.strings.get(&(ptr as usize)) {
            return s.clone();
        }
    }
    if let Some(s) = obuntu_abi_foundation::strings::nsstring_to_string(ptr) {
        return s;
    }
    if is_objc_object(ptr) {
        let utf8 = objc_msgSend(ptr as *mut c_void, intern_sel("UTF8String"), 0, 0, 0, 0);
        if !utf8.is_null() {
            return unsafe { CStr::from_ptr(utf8 as *const c_char).to_string_lossy().into_owned() };
        }
        return String::new();
    }
    unsafe { CStr::from_ptr(ptr as *const c_char).to_string_lossy().into_owned() }
}

/// Render an `NSView` hierarchy recursively onto `ctx` using CoreGraphics + FreeType/HarfBuzz.
/// Composites a window's content view and its subtree into `ctx` (top-left origin,
/// y down). The root fills the window from its top-left corner.
pub fn render_view_tree(view_ptr: usize, ctx: &mut CGContext) {
    render_view(view_ptr, ctx, None);
}

/// `OBUNTU_MAC_TRACE_VIEWS`: prints a view subtree (class, frame, layer, drawRect override).
pub fn dump_view_tree(view_ptr: usize, depth: usize) {
    let v = store().lock().ok().and_then(|st| st.views.get(&view_ptr).cloned());
    let cls = object_getClass(view_ptr as *const c_void);
    let name = if cls.is_null() {
        "?".into()
    } else {
        unsafe { CStr::from_ptr(obuntu_abi_objc::runtime::class_getName(cls)) }.to_string_lossy().into_owned()
    };
    let imp = if cls.is_null() { 0 } else { obuntu_abi_objc::runtime::class_getMethodImplementation(cls, intern_sel("drawRect:")) as usize };
    let draws = imp != 0 && imp != view_draw_rect_base as *const () as usize;
    match v {
        Some(v) => eprintln!(
            "[views] {:indent$}{name} {view_ptr:#x} frame=({:.0},{:.0} {:.0}x{:.0}) hidden={} layer={:#x} wantsLayer={} drawRect={draws} subviews={}",
            "",
            v.frame.origin.x,
            v.frame.origin.y,
            v.frame.size.width,
            v.frame.size.height,
            v.hidden,
            v.objc_layer,
            v.wants_layer,
            v.subviews.len(),
            indent = depth * 2
        ),
        None => eprintln!("[views] {:indent$}{name} {view_ptr:#x} (untracked) drawRect={draws}", "", indent = depth * 2),
    }
    let subs = store().lock().ok().and_then(|st| st.views.get(&view_ptr).map(|v| v.subviews.clone())).unwrap_or_default();
    for s in subs {
        dump_view_tree(s, depth + 1);
    }
}

/// `drawRect:` that `NSView` itself implements: drawing nothing.
pub extern "C-unwind" fn view_draw_rect_base(_: *mut c_void, _: *const c_char, _r: CGRect) {}

pub(crate) fn view_is_flipped(view: usize) -> bool {
    objc_msgSend(view as *mut c_void, intern_sel("isFlipped"), 0, 0, 0, 0) as usize & 0xff != 0
}

/// Calls the view's own `-drawRect:` (an app override) with an `NSGraphicsContext` for
/// `ctx` current, in the view's coordinate system: origin at the bottom-left and y up, or
/// top-left and y down when the view is flipped, clipped to its bounds.
fn call_draw_rect(view: usize, ctx: &mut CGContext, w: f64, h: f64, flipped: bool, bounds: Option<CGRect>) {
    let sel = intern_sel("drawRect:");
    let cls = object_getClass(view as *const c_void);
    if cls.is_null() {
        return;
    }
    // A view that looks after its layer is asked for that instead of drawing.
    if store().lock().is_ok_and(|s| s.views.get(&view).is_some_and(|v| v.objc_layer != 0)) {
        let ask = |m: &str| objc_msgSend(view as *mut c_void, intern_sel(m), 0, 0, 0, 0);
        if ask("wantsUpdateLayer") as usize & 0xff != 0 {
            ask("updateLayer");
            return;
        }
    }
    crate::opengl::before_draw(view as *mut c_void);
    let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(cls, sel) as usize;
    if imp == 0 || imp == view_draw_rect_base as *const () as usize || !class_respondsToSelector(cls, sel) {
        return;
    }
    ctx.save_gstate();
    ctx.clip_to_rect(CGRect::new(0.0, 0.0, w, h));
    if !flipped {
        ctx.translate_ctm(0.0, h);
        ctx.scale_ctm(1.0, -1.0);
    }
    let mut rect = obuntu_abi_darwin::guest_call::GuestRect { x: 0.0, y: 0.0, w, h };
    if let Some(b) = bounds.filter(|b| b.size.width > 0.0 && b.size.height > 0.0) {
        ctx.scale_ctm(w / b.size.width, h / b.size.height);
        ctx.translate_ctm(-b.origin.x, -b.origin.y);
        rect = obuntu_abi_darwin::guest_call::GuestRect { x: b.origin.x, y: b.origin.y, w: b.size.width, h: b.size.height };
    }
    let gfx_cls = objc_getClass(c"NSGraphicsContext".as_ptr()) as *mut c_void;
    let gfx = objc_msgSend(gfx_cls, intern_sel("graphicsContextWithCGContext:flipped:"), ctx as *mut CGContext as usize, flipped as usize, 0, 0);
    let prev = objc_msgSend(gfx_cls, intern_sel("currentContext"), 0, 0, 0, 0);
    objc_msgSend(gfx_cls, intern_sel("setCurrentContext:"), gfx as usize, 0, 0, 0);
    if !crate::cell_objects::draws(view) {
        obuntu_abi_darwin::guest_call::call_c_with_rect(imp, &[view as u64, sel as u64], rect);
    }
    objc_msgSend(gfx_cls, intern_sel("setCurrentContext:"), prev as usize, 0, 0, 0);
    ctx.restore_gstate();
}

/// A class by its name, or nil.
pub(crate) fn class_named(name: &str) -> *mut c_void {
    std::ffi::CString::new(name).map_or(std::ptr::null_mut(), |n| objc_getClass(n.as_ptr()) as *mut c_void)
}

/// Renders one view. `parent` is the superview's (height, flipped); `None` for the root.
fn render_view(view_ptr: usize, ctx: &mut CGContext, parent: Option<(f64, bool)>) {
    let look = crate::appearance::of(view_ptr);
    crate::appearance::drawing(look, || {
        crate::appearance::refresh(view_ptr);
        render_as_it_is(view_ptr, ctx, parent)
    })
}
fn render_as_it_is(view_ptr: usize, ctx: &mut CGContext, parent: Option<(f64, bool)>) {
    let view = {
        let Ok(st) = store().lock() else { return; };
        st.views.get(&view_ptr).cloned()
    };
    let Some(v) = view else { return; };
    if v.hidden || v.alpha <= 0.0 {
        return;
    }
    if v.alpha < 1.0 {
        // All of it is drawn on a sheet of its own, so that what overlaps in it stays so.
        ctx.save_gstate();
        ctx.gstate.alpha *= v.alpha as f32;
        ctx.begin_layer();
        render_solid(view_ptr, &v, ctx, parent);
        ctx.end_layer();
        return ctx.restore_gstate();
    }
    render_solid(view_ptr, &v, ctx, parent);
}
thread_local! {
    static INLINE_DRAWN: std::cell::RefCell<Vec<std::collections::HashSet<usize>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

struct InlineScope;
impl InlineScope {
    fn enter() -> Self {
        INLINE_DRAWN.with(|s| s.borrow_mut().push(std::collections::HashSet::new()));
        Self
    }
}
impl Drop for InlineScope {
    fn drop(&mut self) {
        INLINE_DRAWN.with(|s| {
            s.borrow_mut().pop();
        });
    }
}

/// Renders a direct subview of the currently drawing view inline at its exact Z-order
/// (for example an `NSViewRepresentable` or native text field hosted by `SwiftUI.NSHostingView`)
/// and records it so the parent's post-`drawRect:` subview pass does not draw it a second time.
pub fn render_subview_inline(sub_ptr: usize, parent_height: f64, parent_flipped: bool, ctx: &mut CGContext) {
    if sub_ptr < 0x1000 {
        return;
    }
    INLINE_DRAWN.with(|s| {
        if let Some(top) = s.borrow_mut().last_mut() {
            top.insert(sub_ptr);
        }
    });
    render_view(sub_ptr, ctx, Some((parent_height, parent_flipped)));
}

/// What a view draws, or else the views in it.
fn draw_inside(view_ptr: usize, v: &ViewState, ctx: &mut CGContext, views: bool, asked: bool) {
    let (w, h) = (v.frame.size.width, v.frame.size.height);
    let local = CGRect::new(0.0, 0.0, w, h);
    ctx.save_gstate();
    let flipped = view_is_flipped(view_ptr);
    if !views {
        if v.draws_background && v.bg_color[3] > 0.0 {
            ctx.gstate.fill_color = v.bg_color;
            if v.corner_radius > 0.5 {
                ctx.fill_rounded_rect(local, v.corner_radius);
            } else {
                ctx.fill_rect(local);
            }
        }

        // One that shows what its own renderer made still has that, and is only to draw when it
        // was asked to. Asked every time, it would answer each frame it shows with another.
        let own = obuntu_bridge_cg::frames::last(view_ptr);
        if asked || own.is_none() && (v.objc_layer == 0 || obuntu_bridge_cg::frames::last(v.objc_layer).is_none()) {
            call_draw_rect(view_ptr, ctx, w, h, flipped, v.bounds);
        }
        if let Some(p) = obuntu_bridge_cg::frames::last(view_ptr).or(own) {
            ctx.draw_image(local, &p);
        }
        return ctx.restore_gstate();
    }
    if v.clips_to_bounds {
        ctx.clip_to_rect(local);
    }
    // Bounds that start elsewhere scroll what is inside.
    let mut inner = h;
    if let Some(b) = v.bounds {
        if b.size.width > 0.0 && b.size.height > 0.0 {
            ctx.scale_ctm(w / b.size.width, h / b.size.height);
            inner = b.size.height;
        }
        ctx.translate_ctm(-b.origin.x, if flipped { -b.origin.y } else { b.origin.y });
    }
    let drawn: std::collections::HashSet<usize> = INLINE_DRAWN.with(|s| s.borrow().last().cloned().unwrap_or_default());
    for &sub in &v.subviews {
        if drawn.contains(&sub) {
            continue;
        }
        render_view(sub, ctx, Some((inner, flipped)));
    }
    ctx.restore_gstate();
}
/// Has a view that fills its own layer do that, when it was asked to be drawn again; whether it was.
fn fill_layer(view: usize, v: &ViewState) -> bool {
    let asked = store().lock().is_ok_and(|mut s| s.views.get_mut(&view).is_some_and(|v| std::mem::replace(&mut v.needs_display, false)));
    if asked && v.objc_layer != 0 && v.wants_layer && class_respondsToSelector(object_getClass(view as *const c_void), intern_sel("displayLayer:")) {
        objc_msgSend(view as *mut c_void, intern_sel("displayLayer:"), v.objc_layer, 0, 0, 0);
    }
    asked
}
fn render_solid(view_ptr: usize, v: &ViewState, ctx: &mut CGContext, parent: Option<(f64, bool)>) {
    let _inline_scope = InlineScope::enter();
    let asked = fill_layer(view_ptr, v);
    let (w, h) = (v.frame.size.width, v.frame.size.height);
    // Cocoa frames are in the superview's coordinates: measured from its bottom edge unless
    // the superview is flipped.
    let top = match parent {
        None => 0.0,
        Some((_, true)) => v.frame.origin.y,
        Some((ph, false)) => ph - v.frame.origin.y - h,
    };

    ctx.save_gstate();
    ctx.translate_ctm(if parent.is_some() { v.frame.origin.x } else { 0.0 }, top);
    let local = CGRect::new(0.0, 0.0, w, h);

    if v.objc_layer != 0 {
        // The view and all in it are part of its layer: rounded, faded and turned with it.
        let layer = v.objc_layer as *const c_void;
        let b = v.bounds.filter(|b| b.size.width > 0.0 && b.size.height > 0.0).unwrap_or(local);
        // One an app made itself keeps the scale it was given.
        obuntu_bridge_cg::fit_view_layer(layer, v.frame, b, if v.wants_layer { ctx.scale() } else { 1.0 });
        let down = view_is_flipped(view_ptr);
        obuntu_bridge_cg::ca_show::paint_view_layer(layer, ctx, v.frame.size, down, &mut |ctx, views| draw_inside(view_ptr, v, ctx, views, asked));
    } else {
        if let Some(ref layer) = v.layer {
            layer.composite(ctx);
        }
        draw_inside(view_ptr, v, ctx, false, asked);
        draw_inside(view_ptr, v, ctx, true, asked);
    }
    ctx.restore_gstate();
}

#[cfg(test)]
mod own_picture_tests {
    use super::*;
    use obuntu_abi_foundation::support::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static DRAWN: AtomicUsize = AtomicUsize::new(0);
    extern "C-unwind" fn draw(_: Id, _: Sel, _: CGRect) {
        DRAWN.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn a_view_with_a_renderer_of_its_own_draws_when_asked_only() {
        crate::init_appkit_classes();
        let _l = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        let kind = define::<u8>("ObuntuTestOwnRenderer", "NSView");
        methods(kind, &[("drawRect:", draw as P)]);
        let v = obuntu_abi_objc::runtime::class_createInstance(kind as _, 0) as Id;
        store().lock().unwrap().views.insert(v as usize, ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 20.0, 10.0)));
        let mut c = CGContext::new(20, 10);
        let mut drawn = || {
            let before = DRAWN.load(Ordering::SeqCst);
            render_view(v as usize, &mut c, None);
            DRAWN.load(Ordering::SeqCst) - before
        };
        assert_eq!((drawn(), drawn()), (1, 1), "one that draws itself does so each time");
        obuntu_bridge_cg::frames::keep(v as usize, std::sync::Arc::new(obuntu_bridge_cg::CGImage { width: 20, height: 10, rgba: vec![255; 800] }));
        assert_eq!(drawn(), 0);
        send(v, "setNeedsDisplay:", &[1]);
        assert_eq!((drawn(), drawn()), (1, 0));
        send(v, "display", &[]);
        assert_eq!(drawn(), 1);
    }

    static INLINE_CHILD_DRAWN: AtomicUsize = AtomicUsize::new(0);
    static INLINE_CHILD_PTR: AtomicUsize = AtomicUsize::new(0);

    extern "C-unwind" fn draw_inline_child(_: Id, _: Sel, _: CGRect) {
        INLINE_CHILD_DRAWN.fetch_add(1, Ordering::SeqCst);
        if let Some(c) = crate::drawing::context() {
            c.set_rgb_fill_color(0.0, 0.0, 1.0, 1.0);
            c.fill_rect(CGRect::new(0.0, 0.0, 20.0, 10.0));
        }
    }

    extern "C-unwind" fn draw_inline_parent(_: Id, _: Sel, _: CGRect) {
        let child = INLINE_CHILD_PTR.load(Ordering::SeqCst);
        if let Some(c) = crate::drawing::context() {
            // Draw background child inline first, then paint red foreground on top.
            render_subview_inline(child, 10.0, true, c);
            c.set_rgb_fill_color(1.0, 0.0, 0.0, 1.0);
            c.fill_rect(CGRect::new(0.0, 0.0, 20.0, 10.0));
        }
    }

    extern "C-unwind" fn flipped_yes(_: Id, _: Sel) -> bool {
        true
    }

    #[test]
    fn render_subview_inline_preserves_z_order_without_double_draw() {
        crate::init_appkit_classes();
        let _l = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        let parent_cls = define::<u8>("ObuntuTestInlineParent", "NSView");
        methods(parent_cls, &[("drawRect:", draw_inline_parent as P), ("isFlipped", flipped_yes as P)]);
        let child_cls = define::<u8>("ObuntuTestInlineChild", "NSView");
        methods(child_cls, &[("drawRect:", draw_inline_child as P)]);

        let parent = obuntu_abi_objc::runtime::class_createInstance(parent_cls as _, 0) as Id;
        let child = obuntu_abi_objc::runtime::class_createInstance(child_cls as _, 0) as Id;
        INLINE_CHILD_PTR.store(child as usize, Ordering::SeqCst);
        INLINE_CHILD_DRAWN.store(0, Ordering::SeqCst);

        {
            let mut st = store().lock().unwrap();
            let mut pv = ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 20.0, 10.0));
            pv.subviews.push(child as usize);
            st.views.insert(parent as usize, pv);
            let mut cv = ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 20.0, 10.0));
            cv.superview = parent as usize;
            st.views.insert(child as usize, cv);
        }

        let mut ctx = CGContext::new(20, 10);
        render_view(parent as usize, &mut ctx, None);

        assert_eq!(INLINE_CHILD_DRAWN.load(Ordering::SeqCst), 1, "inline child must be drawn exactly once");
        let px = ctx.pixels();
        let mid = 5 * ctx.bytes_per_row + 10 * 4;
        assert_eq!((px[mid], px[mid + 1], px[mid + 2], px[mid + 3]), (255, 0, 0, 255), "foreground drawn after inline subview must stay on top");
    }
}
