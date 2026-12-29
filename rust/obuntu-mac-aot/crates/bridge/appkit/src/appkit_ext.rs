//! AppKit properties and behaviours the core classes lacked: window, view, button and
//! menu-item properties; `NSView` subview hooks and `setFrameOrigin:`;
//! `-[NSMenu menuBarHeight]`; application hiding, `-updateWindows`, the application icon,
//! accessibility attributes and Services registration; `NSRunningApplication`
//! architecture.

use crate::extra_classes::override_method as add_method;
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

extern "C-unwind" fn view_is_flipped(_: *mut c_void, _: *const c_char) -> bool {
    false
}

/// The subview/window-move notifications are overridable hooks whose base
/// implementations do nothing.
extern "C-unwind" fn view_hook(_: *mut c_void, _: *const c_char, _: *mut c_void) {}
extern "C-unwind" fn view_hook0(_: *mut c_void, _: *const c_char) {}

extern "C-unwind" fn view_set_needs_display_in_rect(obj: *mut c_void, _: *const c_char, _r: CGRect) {
    send(obj, "setNeedsDisplay:", 1);
}

extern "C-unwind" fn view_display(obj: *mut c_void, _: *const c_char) {
    send(obj, "setNeedsDisplay:", 1);
}

extern "C-unwind" fn view_set_frame_origin(obj: *mut c_void, _: *const c_char, x: f64, y: f64) {
    let size = {
        let st = crate::state::store().lock().unwrap();
        st.views.get(&(obj as usize)).map(|v| v.frame.size)
    };
    if let Some(sz) = size {
        crate::views::set_view_frame(obj, CGRect::new(x, y, sz.width, sz.height));
    }
}

// --- NSMenu ---

extern "C-unwind" fn menu_bar_height(obj: *mut c_void, _: *const c_char) -> f64 {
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

extern "C-unwind" fn app_hide(app: *mut c_void, _: *const c_char, _sender: *mut c_void) {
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

extern "C-unwind" fn app_unhide(app: *mut c_void, _: *const c_char, _sender: *mut c_void) {
    unhide(app, true);
}

extern "C-unwind" fn app_unhide_without_activation(app: *mut c_void, _: *const c_char) {
    unhide(app, false);
}

extern "C-unwind" fn app_is_hidden(_: *mut c_void, _: *const c_char) -> bool {
    HIDDEN.load(Ordering::Acquire)
}

/// `-updateWindows`: `NSApplicationWillUpdateNotification`, `-update` to every window,
/// then `NSApplicationDidUpdateNotification`.
extern "C-unwind" fn app_update_windows(app: *mut c_void, _: *const c_char) {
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
extern "C-unwind" fn app_icon_image(app: *mut c_void, _: *const c_char) -> *mut c_void {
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
    // A bundle without an icon shows the system's generic application icon.
    if let Some(path) = theme_icon_path("application-x-executable") {
        let p = nsstring_from_str(&path);
        let img = send(send(image_cls, "alloc", 0), "initWithContentsOfFile:", p as usize);
        objc_release(p);
        if !img.is_null() {
            store(app, "applicationIconImage", Kind::Strong, img as u64);
            objc_release(img);
            return load(app, "applicationIconImage") as *mut c_void;
        }
    }
    std::ptr::null_mut()
}

/// The desktop icon theme's icon `name` for an application, file type or folder (freedesktop
/// icon naming), largest available rendition first.
pub(crate) fn theme_icon_path(name: &str) -> Option<String> {
    let mut themes: Vec<String> = Vec::new();
    if let Ok(t) = std::process::Command::new("gsettings").args(["get", "org.gnome.desktop.interface", "icon-theme"]).output() {
        let theme = String::from_utf8_lossy(&t.stdout).trim().trim_matches('\'').to_string();
        if !theme.is_empty() {
            themes.push(theme);
        }
    }
    themes.extend(["Adwaita", "hicolor"].map(String::from));
    let mut roots: Vec<std::path::PathBuf> = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(std::path::Path::new(&home).join(".local/share/icons"));
    }
    roots.push("/usr/share/icons".into());
    for theme in &themes {
        for root in &roots {
            for size in ["512x512", "256x256", "scalable", "128x128", "96x96", "64x64", "48x48", "32x32", "16x16"] {
                for ctx in ["apps", "mimetypes", "places"] {
                    for ext in ["png", "svg"] {
                        let p = root.join(theme).join(size).join(ctx).join(format!("{name}.{ext}"));
                        if p.is_file() {
                            return Some(p.to_string_lossy().into_owned());
                        }
                    }
                }
            }
        }
    }
    None
}

extern "C-unwind" fn app_set_icon_image(app: *mut c_void, _: *const c_char, img: *mut c_void) {
    store(app, "applicationIconImage", Kind::Strong, img as u64);
}

/// The informal `NSAccessibility` attribute protocol on the application element.
extern "C-unwind" fn app_accessibility_value(app: *mut c_void, _: *const c_char, attr: *mut c_void) -> *mut c_void {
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

extern "C-unwind" fn app_accessibility_names(_: *mut c_void, _: *const c_char) -> *mut c_void {
    let names = ["AXRole", "AXRoleDescription", "AXTitle", "AXWindows", "AXChildren", "AXFocusedWindow", "AXMainWindow", "AXFrontmost", "AXHidden", "AXMenuBar"];
    objc_autorelease(obuntu_abi_foundation::collections::nsarray_from_vec(names.iter().map(|n| nsstring_from_str(n)).collect()))
}

/// Services registration records the pasteboard types the app can send and receive.
/// No Services provider exists outside macOS, so nothing ever requests them.
extern "C-unwind" fn app_register_services(app: *mut c_void, _: *const c_char, send_types: *mut c_void, return_types: *mut c_void) {
    store(app, "servicesSendTypes", Kind::Copy, send_types as u64);
    store(app, "servicesReturnTypes", Kind::Copy, return_types as u64);
}

// --- Actions and the responder chain ---

fn responds(obj: *mut c_void, sel: *const c_char) -> bool {
    if obj.is_null() {
        return false;
    }
    let cls = obuntu_abi_objc::runtime::object_getClass(obj as *const c_void);
    !cls.is_null() && obuntu_abi_objc::runtime::class_respondsToSelector(cls, sel)
}

/// The object that handles `action` when no target is given: the key window's first
/// responder and its `nextResponder` chain, the key window and its delegate, the main
/// window likewise, then the application and its delegate.
pub fn target_for_action(action: *const c_char) -> *mut c_void {
    let app = crate::app::shared_application();
    let mut seen = Vec::new();
    for win_sel in ["keyWindow", "mainWindow"] {
        let win = send(app, win_sel, 0);
        if win.is_null() || seen.contains(&(win as usize)) {
            continue;
        }
        seen.push(win as usize);
        let mut r = send(win, "firstResponder", 0);
        for _ in 0..64 {
            if r.is_null() {
                break;
            }
            if responds(r, action) {
                return r;
            }
            r = send(r, "nextResponder", 0);
        }
        if responds(win, action) {
            return win;
        }
        let del = send(win, "delegate", 0);
        if responds(del, action) {
            return del;
        }
        let wc = send(win, "windowController", 0);
        if responds(wc, action) {
            return wc;
        }
        let doc = crate::documents::of_window(win);
        if responds(doc, action) {
            return doc;
        }
    }
    if responds(app, action) {
        return app;
    }
    let del = send(app, "delegate", 0);
    if responds(del, action) {
        return del;
    }
    let documents = crate::documents::controller();
    if responds(documents, action) {
        return documents;
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn app_target_for_action(_: *mut c_void, _: *const c_char, action: *const c_char) -> *mut c_void {
    target_for_action(action)
}

extern "C-unwind" fn app_target_for_action_to_from(_: *mut c_void, _: *const c_char, action: *const c_char, to: *mut c_void, _from: *mut c_void) -> *mut c_void {
    if !to.is_null() {
        return if responds(to, action) { to } else { std::ptr::null_mut() };
    }
    target_for_action(action)
}

/// `-sendAction:to:from:`: sends `action` with `sender` to `target`, or along the
/// responder chain when `target` is nil. Returns whether anyone handled it.
extern "C-unwind" fn app_send_action(_: *mut c_void, _: *const c_char, action: *const c_char, to: *mut c_void, from: *mut c_void) -> bool {
    if action.is_null() {
        return false;
    }
    let target = if to.is_null() { target_for_action(action) } else { to };
    if target.is_null() || !responds(target, action) {
        return false;
    }
    objc_msgSend(target, action, from as usize, 0, 0, 0);
    true
}

extern "C-unwind" fn app_try_to_perform(app: *mut c_void, _: *const c_char, action: *const c_char, obj: *mut c_void) -> bool {
    for t in [app, send(app, "delegate", 0)] {
        if responds(t, action) {
            objc_msgSend(t, action, obj as usize, 0, 0, 0);
            return true;
        }
    }
    false
}

// --- Menu validation ---

/// `-[NSMenu update]`: when the menu auto-enables items, enables each item whose action
/// has a handler that accepts it via `validateMenuItem:` / `validateUserInterfaceItem:`.
/// (The delegate's `menuNeedsUpdate:` belongs to opening the menu, not to `-update`.)
extern "C-unwind" fn menu_update(menu: *mut c_void, _: *const c_char) {
    let auto = objc_msgSend(menu, intern_sel("autoenablesItems"), 0, 0, 0, 0) as usize & 0xff != 0;
    let items = obuntu_abi_foundation::collections::nsarray_to_vec(send(menu, "itemArray", 0)).unwrap_or_default();
    for item in items {
        let sub = send(item, "submenu", 0);
        if !sub.is_null() {
            menu_update(sub, std::ptr::null());
        }
        if !auto {
            continue;
        }
        let action = send(item, "action", 0) as *const c_char;
        if action.is_null() {
            continue;
        }
        let explicit = send(item, "target", 0);
        let target = if explicit.is_null() { target_for_action(action) } else { explicit };
        let mut enabled = !target.is_null() && responds(target, action);
        if enabled {
            for v in ["validateMenuItem:", "validateUserInterfaceItem:"] {
                let vs = intern_sel(v);
                if responds(target, vs) {
                    enabled = objc_msgSend(target, vs, item as usize, 0, 0, 0) as usize & 0xff != 0;
                    break;
                }
            }
        }
        send(item, "setEnabled:", enabled as usize);
    }
}

// --- Modal sessions ---

pub const NS_MODAL_RESPONSE_STOP: isize = -1000;
pub const NS_MODAL_RESPONSE_ABORT: isize = -1001;
pub const NS_MODAL_RESPONSE_CONTINUE: isize = -1002;

struct ModalSession {
    window: usize,
    response: Option<isize>,
}

// They belong to the thread that runs the app.
thread_local!(static MODAL: std::cell::RefCell<Vec<ModalSession>> = const { std::cell::RefCell::new(Vec::new()) });
fn modals<R>(f: impl FnOnce(&mut Vec<ModalSession>) -> R) -> R {
    MODAL.with_borrow_mut(f)
}

fn stop_top_modal(code: isize) {
    modals(|m| {
        if let Some(top) = m.last_mut() {
            top.response.get_or_insert(code);
        }
    });
}

extern "C-unwind" fn app_begin_modal(_: *mut c_void, _: *const c_char, win: *mut c_void) -> *mut c_void {
    if win.is_null() {
        return std::ptr::null_mut();
    }
    send(win, "center", 0);
    send(win, "makeKeyAndOrderFront:", 0);
    // The session token is the stack depth, which identifies it for runModalSession:.
    modals(|m| {
        m.push(ModalSession { window: win as usize, response: None });
        m.len() as *mut c_void
    })
}

/// Processes pending events and run-loop work once; `NSModalResponseContinue` until the
/// session is stopped.
extern "C-unwind" fn app_run_modal_session(app: *mut c_void, _: *const c_char, session: *mut c_void) -> isize {
    pump_events_once(app, 0.0, MODAL_MODE);
    modals(|m| m.get((session as usize).wrapping_sub(1)).and_then(|s| s.response)).unwrap_or(NS_MODAL_RESPONSE_CONTINUE)
}

extern "C-unwind" fn app_end_modal(_: *mut c_void, _: *const c_char, session: *mut c_void) {
    let depth = session as usize;
    modals(|m| {
        if depth >= 1 && depth <= m.len() {
            m.truncate(depth - 1);
        }
    });
}

/// Dispatches queued events and services the run loop for up to `wait` seconds.
fn pump_events_once(app: *mut c_void, wait: f64, mode: &str) {
    let mode = obuntu_abi_foundation::support::text(mode);
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    let until = obuntu_abi_foundation::url_date::nsdate_from_unix_secs(unix + wait);
    let ev = objc_msgSend(app, intern_sel("nextEventMatchingMask:untilDate:inMode:dequeue:"), usize::MAX, until as usize, mode as usize, 1);
    objc_release(until);
    if !ev.is_null() {
        send(app, "sendEvent:", ev as usize);
    }
}

/// The run loop modes of an app while a window has it to itself, and while the mouse does.
pub const MODAL_MODE: &str = "NSModalPanelRunLoopMode";
pub const TRACKING_MODE: &str = "NSEventTrackingRunLoopMode";

/// Lets the app work for up to `wait` seconds, in one of its modes.
pub fn turn_app(wait: f64, mode: &str) {
    pump_events_once(crate::app::shared_application(), wait, mode);
}

/// Whether a window takes no clicks or keys for now: it waits for a sheet, or another window
/// has the app to itself.
pub(crate) fn is_waiting(win: *mut c_void) -> bool {
    if crate::sheets::attached(win as usize) != 0 {
        return true;
    }
    let modal = modals(|m| m.last().map_or(0, |s| s.window));
    if modal == 0 || modal == win as usize {
        return false;
    }
    let yes = |o: *mut c_void, m: &str| responds(o, intern_sel(m)) && send(o, m, 0) as usize & 0xff != 0;
    !yes(win, "worksWhenModal") && send(win, "sheetParent", 0) as usize != modal
}

/// `-runModalForWindow:`: shows the window and runs events until `-stopModal`,
/// `-abortModal` or `-stopModalWithCode:`; returns that code.
extern "C-unwind" fn app_run_modal_for_window(app: *mut c_void, sel: *const c_char, win: *mut c_void) -> isize {
    let session = app_begin_modal(app, sel, win);
    if session.is_null() {
        return NS_MODAL_RESPONSE_ABORT;
    }
    let code = loop {
        let r = app_run_modal_session(app, sel, session);
        if r != NS_MODAL_RESPONSE_CONTINUE {
            break r;
        }
        pump_events_once(app, 0.016, MODAL_MODE);
        let gone = send(win, "isVisible", 0) as usize & 0xff == 0;
        if gone && modals(|m| m.len()) >= session as usize {
            // Closing the window without a response stops the session as -stopModal would.
            stop_top_modal(NS_MODAL_RESPONSE_STOP);
        }
    };
    app_end_modal(app, sel, session);
    code
}

extern "C-unwind" fn app_stop_modal(_: *mut c_void, _: *const c_char) {
    stop_top_modal(NS_MODAL_RESPONSE_STOP);
}
extern "C-unwind" fn app_abort_modal(_: *mut c_void, _: *const c_char) {
    stop_top_modal(NS_MODAL_RESPONSE_ABORT);
}
extern "C-unwind" fn app_stop_modal_with_code(_: *mut c_void, _: *const c_char, code: isize) {
    stop_top_modal(code);
}
extern "C-unwind" fn app_modal_window(_: *mut c_void, _: *const c_char) -> *mut c_void {
    modals(|m| m.last().map_or(0, |s| s.window)) as *mut c_void
}

// --- NSBundle images ---

/// `-[NSBundle imageForResource:]`: the named image from the bundle's resources (any image
/// extension, or an asset), as `+[NSImage imageNamed:]` resolves it for the main bundle.
extern "C-unwind" fn bundle_image_for_resource(bundle: *mut c_void, _: *const c_char, name: *mut c_void) -> *mut c_void {
    let n = crate::state::extract_string(name);
    if n.is_empty() {
        return std::ptr::null_mut();
    }
    let asset = crate::image::catalog_image(bundle, &n);
    if !asset.is_null() {
        return objc_autorelease(asset);
    }
    let image_cls = class("NSImage") as *mut c_void;
    let base = std::path::Path::new(&n);
    let candidates: Vec<(String, String)> = if base.extension().is_some() {
        vec![(base.file_stem().unwrap_or_default().to_string_lossy().into_owned(), base.extension().unwrap_or_default().to_string_lossy().into_owned())]
    } else {
        ["png", "pdf", "tiff", "jpg", "icns", "gif", "heic"].iter().map(|e| (n.clone(), e.to_string())).collect()
    };
    for (stem, ext) in candidates {
        let (s, e) = (nsstring_from_str(&stem), nsstring_from_str(&ext));
        let path = objc_msgSend(bundle, intern_sel("pathForResource:ofType:"), s as usize, e as usize, 0, 0);
        objc_release(s);
        objc_release(e);
        if !path.is_null() {
            let img = send(send(image_cls, "alloc", 0), "initWithContentsOfFile:", path as usize);
            if !img.is_null() {
                return objc_autorelease(img);
            }
        }
    }
    let main = send(class("NSBundle") as *mut c_void, "mainBundle", 0);
    if main == bundle {
        return send(image_cls, "imageNamed:", name as usize);
    }
    std::ptr::null_mut()
}

// --- Exceptions in the run loop ---

/// `-[NSApplication reportException:]`: logs the exception, as AppKit does for exceptions
/// raised while it runs the event loop.
extern "C-unwind" fn app_report_exception(_: *mut c_void, _: *const c_char, exc: *mut c_void) {
    let text = |sel: &str| crate::state::extract_string(send(exc, sel, 0));
    eprintln!("[NSApplication reportException:] *** {}: {}", text("name"), text("reason"));
}

/// Reporter for exceptions escaping run-loop callouts on the main thread while
/// `-[NSApplication run]` is active.
fn report_runloop_exception(obj: *mut c_void) -> bool {
    extern "C" {
        fn gettid() -> i32;
        fn getpid() -> i32;
    }
    if unsafe { gettid() != getpid() } || !crate::app::is_running() {
        return false;
    }
    let app = crate::app::shared_application();
    if app.is_null() {
        return false;
    }
    send(app, "reportException:", obj as usize);
    true
}

// --- NSRunningApplication ---

/// The CPU type this process executes: the x86_64 slice runs natively, arm64 is
/// translated only when the bundle has no x86_64 code.
extern "C-unwind" fn running_app_arch(obj: *mut c_void, _: *const c_char) -> isize {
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

pub fn register() {
    let window = class("NSWindow");
    property(window, "sharingType", Kind::Int, None, 1);
    property(window, "opaque", Kind::Int, Some("isOpaque"), 1);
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
    for sel in ["display", "displayIfNeeded"] {
        add_method(view, sel, view_display as *const c_void);
    }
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

    add_method(app, "reportException:", app_report_exception as *const c_void);
    obuntu_abi_objc::exceptions::set_runloop_exception_reporter(report_runloop_exception);
    add_method(app, "targetForAction:", app_target_for_action as *const c_void);
    add_method(app, "targetForAction:to:from:", app_target_for_action_to_from as *const c_void);
    add_method(app, "sendAction:to:from:", app_send_action as *const c_void);
    add_method(app, "tryToPerform:with:", app_try_to_perform as *const c_void);
    add_method(app, "beginModalSessionForWindow:", app_begin_modal as *const c_void);
    add_method(app, "runModalSession:", app_run_modal_session as *const c_void);
    add_method(app, "endModalSession:", app_end_modal as *const c_void);
    add_method(app, "runModalForWindow:", app_run_modal_for_window as *const c_void);
    add_method(app, "stopModal", app_stop_modal as *const c_void);
    add_method(app, "abortModal", app_abort_modal as *const c_void);
    add_method(app, "stopModalWithCode:", app_stop_modal_with_code as *const c_void);
    add_method(app, "modalWindow", app_modal_window as *const c_void);
    add_method(menu, "update", menu_update as *const c_void);
    add_method(class("NSBundle"), "imageForResource:", bundle_image_for_resource as *const c_void);
    bool_is_properties(window, &[("movableByWindowBackground", false)]);
    property(window, "preventsApplicationTerminationWhenModal", Kind::Int, None, 1);

    for name in ["NSURLRequest", "NSMutableURLRequest"] {
        let req = class(name);
        property(req, "cachePolicy", Kind::Int, None, 0);
        property(req, "networkServiceType", Kind::Int, None, 0);
        property(req, "timeoutInterval", Kind::Real, None, 60.0f64.to_bits());
        property(req, "HTTPShouldHandleCookies", Kind::Int, None, 1);
        property(req, "HTTPShouldUsePipelining", Kind::Int, None, 0);
        property(req, "allowsCellularAccess", Kind::Int, None, 1);
        property(req, "allowsExpensiveNetworkAccess", Kind::Int, None, 1);
        property(req, "allowsConstrainedNetworkAccess", Kind::Int, None, 1);
        properties(req, Kind::Copy, &["mainDocumentURL"]);
    }

    let running = class("NSRunningApplication");
    add_method(running, "executableArchitecture", running_app_arch as *const c_void);
    crate::running_apps::register();
    crate::workspace::register();
    crate::cursor::register();
}
