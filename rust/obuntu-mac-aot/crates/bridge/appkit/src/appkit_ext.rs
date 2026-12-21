//! AppKit properties and behaviours the core classes lacked: window, view, button and
//! menu-item properties; `NSView` subview hooks and `setFrameOrigin:`;
//! `-[NSMenu menuBarHeight]`; application hiding, `-updateWindows`, the application icon,
//! accessibility attributes and Services registration; `NSRunningApplication`
//! architecture.

use crate::extra_classes::add_method;
use obuntu_abi_foundation::props::{bool_is_properties, load, properties, property, store, Kind};
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_objc::dispatch::{objc_autorelease, objc_release};
use obuntu_abi_objc::runtime::{objc_getClass, objc_msgSend, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::CGRect;
use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

fn class(name: &str) -> *mut ObjcClass {
    let c = std::ffi::CString::new(name).unwrap();
    objc_getClass(c.as_ptr()) as *mut ObjcClass
}

fn send(obj: *mut c_void, sel: &str, a: usize) -> *mut c_void {
    objc_msgSend(obj, intern_sel(sel), a, 0, 0, 0)
}

fn app_windows() -> Vec<*mut c_void> {
    let app = crate::app::shared_application();
    if app.is_null() {
        return Vec::new();
    }
    obuntu_abi_foundation::collections::nsarray_to_vec(send(app, "windows", 0)).unwrap_or_default()
}

// --- NSView ---

extern "C" fn view_is_flipped(_: *mut c_void, _: *const c_char) -> bool {
    false
}

/// The subview/window-move notifications are overridable hooks whose base
/// implementations do nothing.
extern "C" fn view_hook(_: *mut c_void, _: *const c_char, _: *mut c_void) {}
extern "C" fn view_hook0(_: *mut c_void, _: *const c_char) {}

extern "C" fn view_set_needs_display_in_rect(obj: *mut c_void, _: *const c_char, _r: CGRect) {
    send(obj, "setNeedsDisplay:", 1);
}

extern "C" fn view_set_frame_origin(obj: *mut c_void, _: *const c_char, x: f64, y: f64) {
    let size = {
        let st = crate::state::store().lock().unwrap();
        st.views.get(&(obj as usize)).map(|v| v.frame.size)
    };
    if let Some(sz) = size {
        crate::views::set_view_frame(obj, CGRect::new(x, y, sz.width, sz.height));
    }
}

// --- NSMenu ---

extern "C" fn menu_bar_height(obj: *mut c_void, _: *const c_char) -> f64 {
    let app = crate::app::shared_application();
    if !app.is_null() && send(app, "mainMenu", 0) == obj {
        crate::extra_classes::SYSTEM_STATUS_BAR_THICKNESS
    } else {
        0.0
    }
}

// --- NSApplication ---

static HIDDEN: AtomicBool = AtomicBool::new(false);

fn hidden_windows() -> &'static Mutex<Vec<usize>> {
    static H: std::sync::OnceLock<Mutex<Vec<usize>>> = std::sync::OnceLock::new();
    H.get_or_init(|| Mutex::new(Vec::new()))
}

fn app_delegate(app: *mut c_void) -> *mut c_void {
    send(app, "delegate", 0)
}

extern "C" fn app_hide(app: *mut c_void, _: *const c_char, _sender: *mut c_void) {
    if HIDDEN.swap(true, Ordering::AcqRel) {
        return;
    }
    let delegate = app_delegate(app);
    crate::state::post_notification_and_delegate("NSApplicationWillHideNotification", app, delegate, "applicationWillHide:");
    let mut hidden = Vec::new();
    for w in app_windows() {
        if send(w, "isVisible", 0) as usize & 0xff != 0 {
            send(w, "orderOut:", 0);
            hidden.push(w as usize);
        }
    }
    *hidden_windows().lock().unwrap() = hidden;
    crate::state::post_notification_and_delegate("NSApplicationDidHideNotification", app, delegate, "applicationDidHide:");
}

fn unhide(app: *mut c_void, activate: bool) {
    if !HIDDEN.swap(false, Ordering::AcqRel) {
        return;
    }
    let delegate = app_delegate(app);
    crate::state::post_notification_and_delegate("NSApplicationWillUnhideNotification", app, delegate, "applicationWillUnhide:");
    let wins: Vec<usize> = std::mem::take(&mut *hidden_windows().lock().unwrap());
    for w in wins {
        send(w as *mut c_void, "orderFront:", 0);
    }
    if activate {
        send(app, "activateIgnoringOtherApps:", 1);
    }
    crate::state::post_notification_and_delegate("NSApplicationDidUnhideNotification", app, delegate, "applicationDidUnhide:");
}

extern "C" fn app_unhide(app: *mut c_void, _: *const c_char, _sender: *mut c_void) {
    unhide(app, true);
}

extern "C" fn app_unhide_without_activation(app: *mut c_void, _: *const c_char) {
    unhide(app, false);
}

extern "C" fn app_is_hidden(_: *mut c_void, _: *const c_char) -> bool {
    HIDDEN.load(Ordering::Acquire)
}

/// `-updateWindows`: `NSApplicationWillUpdateNotification`, `-update` to every window,
/// then `NSApplicationDidUpdateNotification`.
extern "C" fn app_update_windows(app: *mut c_void, _: *const c_char) {
    let delegate = app_delegate(app);
    crate::state::post_notification_and_delegate("NSApplicationWillUpdateNotification", app, delegate, "applicationWillUpdate:");
    let sel = intern_sel("update");
    for w in app_windows() {
        let cls = obuntu_abi_objc::runtime::object_getClass(w as *const c_void);
        if !cls.is_null() && obuntu_abi_objc::runtime::class_respondsToSelector(cls, sel) {
            objc_msgSend(w, sel, 0, 0, 0, 0);
        }
    }
    crate::state::post_notification_and_delegate("NSApplicationDidUpdateNotification", app, delegate, "applicationDidUpdate:");
}

/// The default application icon is the bundle's `CFBundleIconFile` (or the asset named by
/// `CFBundleIconName`).
extern "C" fn app_icon_image(app: *mut c_void, _: *const c_char) -> *mut c_void {
    let cur = load(app, "applicationIconImage") as *mut c_void;
    if !cur.is_null() {
        return cur;
    }
    let bundle = send(class("NSBundle") as *mut c_void, "mainBundle", 0);
    let image_cls = class("NSImage") as *mut c_void;
    for key in ["CFBundleIconName", "CFBundleIconFile"] {
        let k = nsstring_from_str(key);
        let name = send(bundle, "objectForInfoDictionaryKey:", k as usize);
        objc_release(k);
        if name.is_null() {
            continue;
        }
        let mut img = send(image_cls, "imageNamed:", name as usize);
        if img.is_null() {
            let icns = nsstring_from_str("icns");
            let path = objc_msgSend(bundle, intern_sel("pathForResource:ofType:"), name as usize, icns as usize, 0, 0);
            objc_release(icns);
            if !path.is_null() {
                img = objc_autorelease(send(send(image_cls, "alloc", 0), "initWithContentsOfFile:", path as usize));
            }
        }
        if !img.is_null() {
            store(app, "applicationIconImage", Kind::Strong, img as u64);
            return img;
        }
    }
    std::ptr::null_mut()
}

extern "C" fn app_set_icon_image(app: *mut c_void, _: *const c_char, img: *mut c_void) {
    store(app, "applicationIconImage", Kind::Strong, img as u64);
}

/// The informal `NSAccessibility` attribute protocol on the application element.
extern "C" fn app_accessibility_value(app: *mut c_void, _: *const c_char, attr: *mut c_void) -> *mut c_void {
    let name = crate::state::extract_string(attr);
    let s = |v: &str| objc_autorelease(nsstring_from_str(v));
    match name.as_str() {
        "AXRole" => s("AXApplication"),
        "AXRoleDescription" => s("application"),
        "AXTitle" => {
            let pi = send(class("NSProcessInfo") as *mut c_void, "processInfo", 0);
            send(pi, "processName", 0)
        }
        "AXWindows" | "AXChildren" => send(app, "windows", 0),
        "AXFocusedWindow" | "AXMainWindow" => send(app, "keyWindow", 0),
        "AXFrontmost" => send(app, "isActive", 0),
        "AXHidden" => obuntu_abi_foundation::values::nsnumber_bool(HIDDEN.load(Ordering::Acquire)),
        "AXMenuBar" => send(app, "mainMenu", 0),
        _ => std::ptr::null_mut(),
    }
}

extern "C" fn app_accessibility_names(_: *mut c_void, _: *const c_char) -> *mut c_void {
    let names = ["AXRole", "AXRoleDescription", "AXTitle", "AXWindows", "AXChildren", "AXFocusedWindow", "AXMainWindow", "AXFrontmost", "AXHidden", "AXMenuBar"];
    objc_autorelease(obuntu_abi_foundation::collections::nsarray_from_vec(names.iter().map(|n| nsstring_from_str(n)).collect()))
}

/// Services registration records the pasteboard types the app can send and receive.
/// No Services provider exists outside macOS, so nothing ever requests them.
extern "C" fn app_register_services(app: *mut c_void, _: *const c_char, send_types: *mut c_void, return_types: *mut c_void) {
    store(app, "servicesSendTypes", Kind::Copy, send_types as u64);
    store(app, "servicesReturnTypes", Kind::Copy, return_types as u64);
}

// --- NSRunningApplication ---

/// The CPU type this process executes: the x86_64 slice runs natively, arm64 is
/// translated only when the bundle has no x86_64 code.
extern "C" fn running_app_arch(obj: *mut c_void, _: *const c_char) -> isize {
    let url = send(obj, "executableURL", 0);
    let path = if url.is_null() {
        std::env::current_exe().ok().map(|p| p.to_string_lossy().into_owned())
    } else {
        obuntu_abi_foundation::url_date::nsurl_to_path(url)
    };
    let types = path.map(|p| obuntu_abi_foundation::foundation_ext::macho_cpu_types(&p)).unwrap_or_default();
    if types.contains(&obuntu_abi_foundation::foundation_ext::CPU_TYPE_X86_64) {
        obuntu_abi_foundation::foundation_ext::CPU_TYPE_X86_64 as isize
    } else if types.contains(&obuntu_abi_foundation::foundation_ext::CPU_TYPE_ARM64) {
        obuntu_abi_foundation::foundation_ext::CPU_TYPE_ARM64 as isize
    } else {
        obuntu_abi_foundation::foundation_ext::CPU_TYPE_X86_64 as isize
    }
}

extern "C" fn running_app_exec_url(_: *mut c_void, _: *const c_char) -> *mut c_void {
    let bundle = send(class("NSBundle") as *mut c_void, "mainBundle", 0);
    send(bundle, "executableURL", 0)
}

extern "C" fn running_app_bundle_url(_: *mut c_void, _: *const c_char) -> *mut c_void {
    let bundle = send(class("NSBundle") as *mut c_void, "mainBundle", 0);
    send(bundle, "bundleURL", 0)
}

pub fn register() {
    let window = class("NSWindow");
    property(window, "sharingType", Kind::Int, None, 1);
    property(window, "opaque", Kind::Int, Some("isOpaque"), 1);
    bool_is_properties(window, &[("documentEdited", false)]);
    properties(window, Kind::Assign, &["appearanceSource"]);
    property(window, "alphaValue", Kind::Real, None, 1.0f64.to_bits());
    properties(window, Kind::Copy, &["identifier", "representedURL", "representedFilename", "subtitle", "tabbingIdentifier", "frameAutosaveName"]);

    let view = class("NSView");
    add_method(view, "isFlipped", view_is_flipped as *const c_void);
    for hook in ["willRemoveSubview:", "didAddSubview:", "viewWillMoveToWindow:", "viewWillMoveToSuperview:"] {
        add_method(view, hook, view_hook as *const c_void);
    }
    for hook in ["viewDidMoveToWindow", "viewDidMoveToSuperview", "viewWillDraw", "updateLayer", "layout"] {
        add_method(view, hook, view_hook0 as *const c_void);
    }
    add_method(view, "setNeedsDisplayInRect:", view_set_needs_display_in_rect as *const c_void);
    add_method(view, "setFrameOrigin:", view_set_frame_origin as *const c_void);
    properties(view, Kind::Copy, &["identifier", "toolTip"]);

    let button = class("NSButton");
    properties(button, Kind::Strong, &["image", "alternateImage"]);
    properties(button, Kind::Int, &["imagePosition", "imageScaling"]);
    property(button, "imageHugsTitle", Kind::Int, None, 0);

    let item = class("NSMenuItem");
    properties(item, Kind::Strong, &["image", "onStateImage", "offStateImage", "mixedStateImage", "badge", "view"]);
    properties(item, Kind::Copy, &["toolTip", "attributedTitle", "identifier", "userKeyEquivalent"]);
    properties(item, Kind::Int, &["indentationLevel", "allowsKeyEquivalentWhenHidden", "preferredImageVisibility"]);
    bool_is_properties(item, &[("alternate", false)]);

    let menu = class("NSMenu");
    add_method(menu, "menuBarHeight", menu_bar_height as *const c_void);
    property(menu, "autoenablesItems", Kind::Int, None, 1);
    property(menu, "showsStateColumn", Kind::Int, None, 1);
    properties(menu, Kind::Copy, &["identifier"]);

    let app = class("NSApplication");
    add_method(app, "hide:", app_hide as *const c_void);
    add_method(app, "unhide:", app_unhide as *const c_void);
    add_method(app, "unhideWithoutActivation", app_unhide_without_activation as *const c_void);
    add_method(app, "isHidden", app_is_hidden as *const c_void);
    add_method(app, "updateWindows", app_update_windows as *const c_void);
    add_method(app, "applicationIconImage", app_icon_image as *const c_void);
    add_method(app, "setApplicationIconImage:", app_set_icon_image as *const c_void);
    add_method(app, "accessibilityAttributeValue:", app_accessibility_value as *const c_void);
    add_method(app, "accessibilityAttributeNames", app_accessibility_names as *const c_void);
    add_method(app, "registerServicesMenuSendTypes:returnTypes:", app_register_services as *const c_void);

    let running = class("NSRunningApplication");
    add_method(running, "executableArchitecture", running_app_arch as *const c_void);
    add_method(running, "executableURL", running_app_exec_url as *const c_void);
    add_method(running, "bundleURL", running_app_bundle_url as *const c_void);
}
