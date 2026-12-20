//! Shared AppKit object state tables, string bridge, and 2D Cocoa view tree compositor.

use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_objc::runtime::{
    class_addMethod, class_createInstance, class_respondsToSelector, is_objc_object,
    objc_allocateClassPair, objc_getClass, objc_msgSend, objc_registerClassPair, objc_release,
    objc_retain, object_getClass, ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::text::{draw_text_in_context, CTFont, CTLine};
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
    pub needs_display: bool,
    pub wants_layer: bool,
    pub layer: Option<CALayer>,
    pub objc_layer: usize,
    pub posts_frame_changed_notifications: bool,
    pub posts_bounds_changed_notifications: bool,
    pub autoresizing_mask: usize,
    pub clips_to_bounds: bool,
    pub tracking_areas: Vec<usize>,
    pub dragged_types: Vec<String>,
    pub next_key_view: usize,
    pub allowed_touch_types: usize,
    pub text: String,
    pub font_family: String,
    pub font_size: f64,
    pub text_color: [f32; 4],
    pub bg_color: [f32; 4],
    pub border_color: [f32; 4],
    pub corner_radius: f64,
    pub draws_background: bool,
    pub target: usize,
    pub action_sel: usize,
    pub document_view: usize,
    pub enabled: bool,
    pub control_state: isize,
    pub button_type: usize,
    pub bezel_style: usize,
}

impl ViewState {
    pub fn new(kind: ViewKind, frame: CGRect) -> Self {
        let (bg, border, radius, draws_bg) = match kind {
            ViewKind::Button => ([0.18, 0.48, 0.96, 1.0], [0.28, 0.58, 1.0, 1.0], 7.0, true),
            ViewKind::Box => ([0.16, 0.18, 0.22, 1.0], [0.28, 0.31, 0.38, 1.0], 8.0, true),
            ViewKind::TextField => ([0.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.0], 0.0, false),
            ViewKind::ScrollView => ([0.12, 0.13, 0.16, 1.0], [0.25, 0.27, 0.32, 1.0], 4.0, true),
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
            needs_display: true,
            wants_layer: false,
            layer: None,
            objc_layer: 0,
            posts_frame_changed_notifications: true,
            posts_bounds_changed_notifications: false,
            autoresizing_mask: 0,
            clips_to_bounds: false,
            tracking_areas: Vec::new(),
            dragged_types: Vec::new(),
            next_key_view: 0,
            allowed_touch_types: 0,
            text: String::new(),
            font_family: "SF Pro".into(),
            font_size: 14.0,
            text_color: [0.95, 0.96, 0.98, 1.0],
            bg_color: bg,
            border_color: border,
            corner_radius: radius,
            draws_background: draws_bg,
            target: 0,
            action_sel: 0,
            document_view: 0,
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

extern "C" fn obuntu_notif_name(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let n = notif_records()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .map(|(s, _)| s.clone())
        .unwrap_or_default();
    init_foundation_classes();
    nsstring_from_str(&n)
}

extern "C" fn obuntu_notif_object(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    notif_records()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .map(|(_, o)| *o)
        .unwrap_or(0) as *mut c_void
}

extern "C" fn obuntu_notif_user_info(_obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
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
pub fn render_view_tree(view_ptr: usize, ctx: &mut CGContext) {
    let view = {
        let Ok(st) = store().lock() else { return; };
        st.views.get(&view_ptr).cloned()
    };
    let Some(v) = view else { return; };
    if v.hidden {
        return;
    }

    ctx.save_gstate();
    ctx.translate_ctm(v.frame.origin.x, v.frame.origin.y);
    let local = CGRect::new(0.0, 0.0, v.frame.size.width, v.frame.size.height);

    if let Some(ref layer) = v.layer {
        layer.composite(ctx);
    }
    if v.objc_layer != 0 {
        obuntu_bridge_cg::composite_objc_layer(v.objc_layer as *const c_void, ctx);
    }

    if v.draws_background && v.bg_color[3] > 0.0 {
        ctx.gstate.fill_color = v.bg_color;
        if v.corner_radius > 0.5 {
            ctx.fill_rounded_rect(local, v.corner_radius);
        } else {
            ctx.fill_rect(local);
        }
    }
    if v.border_color[3] > 0.0 && matches!(v.kind, ViewKind::Box | ViewKind::Button | ViewKind::ScrollView) {
        ctx.gstate.stroke_color = v.border_color;
        ctx.set_line_width(1.0);
        ctx.stroke_rect(local);
    }

    match v.kind {
        ViewKind::TextField if !v.text.is_empty() => {
            let baseline_y = (v.frame.size.height * 0.5 + v.font_size * 0.35).max(v.font_size);
            draw_text_in_context(ctx, &v.text, &v.font_family, v.font_size, v.text_color, 4.0, baseline_y);
        }
        ViewKind::Button if !v.text.is_empty() => {
            let font = CTFont::new(&v.font_family, v.font_size);
            let line = CTLine::new(&v.text, font, Some(v.text_color));
            let text_w = line.measure_width();
            let tx = ((v.frame.size.width - text_w) * 0.5).max(6.0);
            let ty = (v.frame.size.height * 0.5 + v.font_size * 0.35).max(v.font_size);
            line.draw_at(ctx, tx, ty);
        }
        ViewKind::Box if !v.text.is_empty() => {
            draw_text_in_context(ctx, &v.text, &v.font_family, v.font_size, v.text_color, 12.0, v.font_size + 8.0);
        }
        _ => {}
    }

    if v.document_view != 0 {
        render_view_tree(v.document_view, ctx);
    }
    for sub in v.subviews {
        render_view_tree(sub, ctx);
    }
    ctx.restore_gstate();
}
