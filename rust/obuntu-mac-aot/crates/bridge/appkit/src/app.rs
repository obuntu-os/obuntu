//! AppKit `NSApplication` singleton, main Wayland runloop, delegate notifications, and `NSApplicationMain`.

use crate::state::{extract_string, post_notification_and_delegate, release_objc, retain_objc, store};
use crate::window::{attach_and_present_wayland, pump_all_windows, save_window_screenshot, windows};
use obuntu_abi_foundation::collections::nsarray_from_vec;
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_objc::runtime::{
    class_addMethod, class_createInstance, objc_allocateClassPair, objc_getClass, objc_msgSend,
    objc_registerClassPair, object_getClass, ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::{c_char, c_int, c_void, CString};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// `NSApplicationOcclusionStateVisible` (`1 << 13` = `8192`).
pub const NS_APPLICATION_OCCLUSION_STATE_VISIBLE: usize = 1 << 13;

/// Exported global `NSApp` symbol (`_NSApp`).
pub static NS_APP: AtomicUsize = AtomicUsize::new(0);

static APP_DELEGATE: AtomicUsize = AtomicUsize::new(0);
static APP_MAIN_MENU: AtomicUsize = AtomicUsize::new(0);
static APP_APPEARANCE: AtomicUsize = AtomicUsize::new(0);
static APP_TOUCH_BAR: AtomicUsize = AtomicUsize::new(0);
static APP_DOCK_TILE: AtomicUsize = AtomicUsize::new(0);
static APP_ACTIVATION_POLICY: AtomicIsize = AtomicIsize::new(0);

#[derive(Default)]
struct DockTileState {
    badge_label: String,
    content_view: usize,
}

static DOCK_TILE_STATE: OnceLock<Mutex<DockTileState>> = OnceLock::new();
fn dock_tile_state() -> &'static Mutex<DockTileState> {
    DOCK_TILE_STATE.get_or_init(|| Mutex::new(DockTileState::default()))
}

extern "C" fn dock_tile_set_badge(_: *mut c_void, _: *const c_char, label: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = extract_string(label as *const c_void);
    dock_tile_state().lock().unwrap().badge_label = s;
    std::ptr::null_mut()
}

extern "C" fn dock_tile_badge(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = dock_tile_state().lock().unwrap().badge_label.clone();
    init_foundation_classes();
    nsstring_from_str(&s)
}

extern "C" fn dock_tile_display(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}

extern "C" fn dock_tile_content_view(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    dock_tile_state().lock().unwrap().content_view as *mut c_void
}

extern "C" fn dock_tile_set_content_view(_: *mut c_void, _: *const c_char, view: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    dock_tile_state().lock().unwrap().content_view = view;
    std::ptr::null_mut()
}
static APP_RUNNING: AtomicBool = AtomicBool::new(false);
static APP_ACTIVE: AtomicBool = AtomicBool::new(false);
static APP_FINISHED_LAUNCHING: AtomicBool = AtomicBool::new(false);

/// Retrieve or lazily instantiate the process-wide `NSApplication` (or subclass) singleton.
pub fn shared_application_for_class(requested_cls: *const ObjcClass) -> *mut c_void {
    let existing = NS_APP.load(Ordering::Acquire);
    if existing != 0 {
        return existing as *mut c_void;
    }
    let ns_app_cls = objc_getClass(b"NSApplication\0".as_ptr() as *const c_char);
    let cls = if !requested_cls.is_null() { requested_cls } else { ns_app_cls };
    if cls.is_null() {
        return std::ptr::null_mut();
    }
    let inst = class_createInstance(cls, 0);
    if inst.is_null() && !ns_app_cls.is_null() && cls != ns_app_cls {
        let fallback = class_createInstance(ns_app_cls, 0);
        let addr = fallback as usize;
        return match NS_APP.compare_exchange(0, addr, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => fallback,
            Err(prev) => prev as *mut c_void,
        };
    }
    let addr = inst as usize;
    match NS_APP.compare_exchange(0, addr, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => inst,
        Err(prev) => prev as *mut c_void,
    }
}

/// Retrieve or lazily instantiate the process-wide `NSApplication` singleton.
pub fn shared_application() -> *mut c_void {
    shared_application_for_class(std::ptr::null())
}

extern "C" fn app_shared(cls: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    shared_application_for_class(cls as *const ObjcClass)
}

extern "C" fn app_set_policy(_: *mut c_void, _: *const c_char, policy: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    APP_ACTIVATION_POLICY.store(policy as isize, Ordering::Release);
    1usize as *mut c_void
}

extern "C" fn app_get_policy(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    APP_ACTIVATION_POLICY.load(Ordering::Acquire) as *mut c_void
}

extern "C" fn app_set_delegate(_: *mut c_void, _: *const c_char, del: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    APP_DELEGATE.store(del, Ordering::Release);
    std::ptr::null_mut()
}

extern "C" fn app_delegate(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    APP_DELEGATE.load(Ordering::Acquire) as *mut c_void
}

pub(crate) fn set_app_delegate_raw(del: usize) {
    APP_DELEGATE.store(del, Ordering::Release);
}

pub(crate) fn get_app_delegate_raw() -> usize {
    APP_DELEGATE.load(Ordering::Acquire)
}

extern "C" fn app_set_main_menu(_: *mut c_void, _: *const c_char, menu: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    retain_objc(menu);
    let old = APP_MAIN_MENU.swap(menu, Ordering::AcqRel);
    release_objc(old);
    std::ptr::null_mut()
}

extern "C" fn app_main_menu(app: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let m = APP_MAIN_MENU.load(Ordering::Acquire);
    if m != 0 {
        return m as *mut c_void;
    }
    let del = APP_DELEGATE.load(Ordering::Acquire) as *mut c_void;
    let _ = crate::nib::load_main_nib_for_app(app, del);
    let m = APP_MAIN_MENU.load(Ordering::Acquire);
    if m != 0 {
        return m as *mut c_void;
    }
    let menu_cls = objc_getClass(b"NSMenu\0".as_ptr() as *const c_char);
    if !menu_cls.is_null() {
        let menu = obuntu_abi_objc::runtime::pin_objc_immortal(class_createInstance(menu_cls, 0)) as usize;
        if APP_MAIN_MENU.compare_exchange(0, menu, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            return menu as *mut c_void;
        }
        return APP_MAIN_MENU.load(Ordering::Acquire) as *mut c_void;
    }
    std::ptr::null_mut()
}

extern "C" fn app_set_windows_menu(_: *mut c_void, _: *const c_char, menu: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    retain_objc(menu);
    let old = {
        let mut st = store().lock().unwrap();
        std::mem::replace(&mut st.windows_menu, menu)
    };
    release_objc(old);
    std::ptr::null_mut()
}

extern "C" fn app_windows_menu(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().windows_menu as *mut c_void
}

extern "C" fn app_set_help_menu(_: *mut c_void, _: *const c_char, menu: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    retain_objc(menu);
    let old = {
        let mut st = store().lock().unwrap();
        std::mem::replace(&mut st.help_menu, menu)
    };
    release_objc(old);
    std::ptr::null_mut()
}

extern "C" fn app_help_menu(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().help_menu as *mut c_void
}

extern "C" fn app_set_services_menu(_: *mut c_void, _: *const c_char, menu: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    retain_objc(menu);
    let old = {
        let mut st = store().lock().unwrap();
        std::mem::replace(&mut st.services_menu, menu)
    };
    release_objc(old);
    std::ptr::null_mut()
}

extern "C" fn app_services_menu(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().services_menu as *mut c_void
}

extern "C" fn app_ordered_documents(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    init_foundation_classes();
    nsarray_from_vec(Vec::new())
}

extern "C" fn app_document_window_restored(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}

extern "C" fn app_register_search_handler(_: *mut c_void, _: *const c_char, handler: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if handler != 0 {
        let mut st = store().lock().unwrap();
        if !st.search_handlers.contains(&handler) {
            st.search_handlers.push(handler);
        }
    }
    std::ptr::null_mut()
}

extern "C" fn app_unregister_search_handler(_: *mut c_void, _: *const c_char, handler: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().search_handlers.retain(|&h| h != handler);
    std::ptr::null_mut()
}

extern "C" fn app_activate(app: *mut c_void, _: *const c_char, _flag: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let was_active = APP_ACTIVE.swap(true, Ordering::AcqRel);
    if !was_active {
        let del = APP_DELEGATE.load(Ordering::Acquire) as *mut c_void;
        post_notification_and_delegate(
            "NSApplicationWillBecomeActiveNotification",
            app,
            del,
            "applicationWillBecomeActive:",
        );
        post_notification_and_delegate(
            "NSApplicationDidBecomeActiveNotification",
            app,
            del,
            "applicationDidBecomeActive:",
        );
        post_notification_and_delegate(
            "NSApplicationDidChangeOcclusionStateNotification",
            app,
            del,
            "applicationDidChangeOcclusionState:",
        );
    }
    std::ptr::null_mut()
}

extern "C" fn app_finish_launching(app: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if APP_FINISHED_LAUNCHING.swap(true, Ordering::AcqRel) {
        return std::ptr::null_mut();
    }
    let existing_del = APP_DELEGATE.load(Ordering::Acquire) as *mut c_void;
    let _ = crate::nib::load_main_nib_for_app(app, existing_del);
    APP_ACTIVE.store(true, Ordering::Release);
    let del = APP_DELEGATE.load(Ordering::Acquire) as *mut c_void;
    post_notification_and_delegate(
        "NSApplicationWillFinishLaunchingNotification",
        app,
        del,
        "applicationWillFinishLaunching:",
    );
    post_notification_and_delegate(
        "NSApplicationDidFinishLaunchingNotification",
        app,
        del,
        "applicationDidFinishLaunching:",
    );
    post_notification_and_delegate(
        "NSApplicationWillBecomeActiveNotification",
        app,
        del,
        "applicationWillBecomeActive:",
    );
    post_notification_and_delegate(
        "NSApplicationDidBecomeActiveNotification",
        app,
        del,
        "applicationDidBecomeActive:",
    );
    post_notification_and_delegate(
        "NSApplicationDidChangeOcclusionStateNotification",
        app,
        del,
        "applicationDidChangeOcclusionState:",
    );
    std::ptr::null_mut()
}

extern "C" fn app_run(app: *mut c_void, sel: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    APP_RUNNING.store(true, Ordering::Release);
    instantiate_nib_app_delegate(app);
    let rl = obuntu_abi_darwin::runloop::cf_runloop_get_current();
    obuntu_abi_darwin::runloop::cf_runloop_notify_observers(rl, obuntu_abi_darwin::runloop::K_CF_RUN_LOOP_ENTRY);
    // Pump any pre-signaled CFRunLoop sources/timers (e.g. Chromium/CEF initialization)
    obuntu_abi_darwin::runloop::cf_runloop_pump_current(32);
    app_finish_launching(app, sel, 0, 0, 0, 0);

    // Attach any visible NSWindows not yet attached to native Hyprland Wayland surfaces
    let (visible_ids, first_win): (Vec<usize>, Option<usize>) = {
        let map = windows().lock().unwrap();
        let first = map.iter().find(|(_, w)| w.visible && !w.closed).map(|(&id, _)| id);
        let need_wl = map.iter().filter(|(_, w)| w.visible && !w.closed && w.wayland.is_none()).map(|(&id, _)| id).collect();
        (need_wl, first)
    };
    for id in visible_ids {
        let _ = attach_and_present_wayland(id);
    }

    let auto_close = std::env::var("OBUNTU_MAC_AUTO_CLOSE_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map(Duration::from_millis);
    let shot_path = std::env::var("OBUNTU_MAC_SCREENSHOT").ok();
    let mut shot_saved = false;
    let mut last_shot = Instant::now() - Duration::from_secs(10);
    let mut had_active_window = false;
    let started = Instant::now();

    while APP_RUNNING.load(Ordering::Acquire) {
        let cf_work = obuntu_abi_darwin::runloop::cf_runloop_pump_current(16);
        let active = pump_all_windows(if cf_work { 0 } else { 16 });
        if active > 0 {
            had_active_window = true;
        }
        let (need_wl, current_first): (Vec<usize>, Option<usize>) = {
            let map = windows().lock().unwrap();
            let first = map.iter().find(|(_, w)| w.visible && !w.closed).map(|(&id, _)| id);
            let need = map.iter().filter(|(_, w)| w.visible && !w.closed && w.wayland.is_none()).map(|(&id, _)| id).collect();
            (need, first)
        };
        for id in need_wl {
            let _ = attach_and_present_wayland(id);
        }
        if let (Some(ref p), Some(wid)) = (&shot_path, current_first.or(first_win)) {
            if !shot_saved || last_shot.elapsed() >= Duration::from_millis(750) {
                if save_window_screenshot(wid, Path::new(p)).is_ok() {
                    shot_saved = true;
                    last_shot = Instant::now();
                }
            }
        }
        if let Some(limit) = auto_close {
            if started.elapsed() >= limit {
                app_terminate(app, sel, 0, 0, 0, 0);
                break;
            }
        }
        if active == 0 && !cf_work {
            if had_active_window && auto_close.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(8));
        }
    }
    if !shot_saved {
        if let (Some(ref p), Some(wid)) = (&shot_path, first_win) {
            let _ = save_window_screenshot(wid, Path::new(p));
        }
    }
    obuntu_abi_darwin::runloop::cf_runloop_notify_observers(rl, obuntu_abi_darwin::runloop::K_CF_RUN_LOOP_EXIT);
    APP_RUNNING.store(false, Ordering::Release);
    std::ptr::null_mut()
}

extern "C" fn app_stop(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    APP_RUNNING.store(false, Ordering::Release);
    std::ptr::null_mut()
}

extern "C" fn app_terminate(app: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let del = APP_DELEGATE.load(Ordering::Acquire) as *mut c_void;
    if !del.is_null() {
        objc_msgSend(del, intern_sel("applicationWillTerminate:"), app as usize, 0, 0, 0);
    }
    APP_RUNNING.store(false, Ordering::Release);
    let ids: Vec<usize> = windows().lock().unwrap().keys().copied().collect();
    for id in ids {
        if let Some(ws) = windows().lock().unwrap().get_mut(&id) {
            ws.closed = true;
            ws.visible = false;
            ws.wayland = None;
        }
    }
    std::ptr::null_mut()
}

extern "C" fn app_is_running(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    (APP_RUNNING.load(Ordering::Acquire) as usize) as *mut c_void
}

static EVENT_LOOP_STARTED: OnceLock<Instant> = OnceLock::new();
static EVENT_LOOP_SHOT_SAVED: AtomicBool = AtomicBool::new(false);

extern "C" fn app_next_event(app: *mut c_void, sel: *const c_char, _mask: usize, _until: usize, _mode: usize, _deq: usize) -> *mut c_void {
    let started = EVENT_LOOP_STARTED.get_or_init(Instant::now);
    let _ = obuntu_abi_darwin::runloop::cf_runloop_pump_current(16);
    // Ensure any visible NSWindows are attached to live native Wayland surfaces
    let need_wl: Vec<usize> = {
        let map = windows().lock().unwrap();
        map.iter().filter(|(_, w)| w.visible && !w.closed && w.wayland.is_none()).map(|(&id, _)| id).collect()
    };
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        for id in need_wl {
            let _ = attach_and_present_wayland(id);
        }
    }
    let _ = pump_all_windows(0);
    if !EVENT_LOOP_SHOT_SAVED.load(Ordering::Acquire) {
        if let Ok(shot_path) = std::env::var("OBUNTU_MAC_SCREENSHOT") {
            let first_win = windows().lock().unwrap().iter().find(|(_, w)| !w.closed).map(|(&id, _)| id);
            if let Some(wid) = first_win {
                if save_window_screenshot(wid, Path::new(&shot_path)).is_ok() {
                    EVENT_LOOP_SHOT_SAVED.store(true, Ordering::Release);
                }
            }
        }
    }
    if let Ok(ms_s) = std::env::var("OBUNTU_MAC_AUTO_CLOSE_MS") {
        if let Ok(ms) = ms_s.parse::<u64>() {
            if started.elapsed() >= Duration::from_millis(ms) {
                app_terminate(app, sel, 0, 0, 0, 0);
                std::process::exit(0);
            }
        }
    }
    std::ptr::null_mut()
}

extern "C" fn app_is_active(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let active = APP_ACTIVE.load(Ordering::Acquire)
        || APP_RUNNING.load(Ordering::Acquire)
        || APP_FINISHED_LAUNCHING.load(Ordering::Acquire);
    (active as usize) as *mut c_void
}

extern "C" fn app_occlusion_state(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let active = APP_ACTIVE.load(Ordering::Acquire)
        || APP_RUNNING.load(Ordering::Acquire)
        || APP_FINISHED_LAUNCHING.load(Ordering::Acquire)
        || windows().lock().unwrap().values().any(|w| w.visible && !w.closed && !w.miniaturized);
    (if active { NS_APPLICATION_OCCLUSION_STATE_VISIBLE } else { 0 }) as *mut c_void
}

extern "C" fn app_key_window(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let map = windows().lock().unwrap();
    map.iter()
        .find(|(_, w)| w.is_key && !w.closed)
        .or_else(|| map.iter().find(|(_, w)| w.visible && !w.closed))
        .map(|(&id, _)| id)
        .unwrap_or(0) as *mut c_void
}

extern "C" fn app_main_window(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let map = windows().lock().unwrap();
    map.iter()
        .find(|(_, w)| (w.is_main || w.is_key) && !w.closed)
        .or_else(|| map.iter().find(|(_, w)| w.visible && !w.closed))
        .map(|(&id, _)| id)
        .unwrap_or(0) as *mut c_void
}

extern "C" fn app_windows(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let wins: Vec<*mut c_void> = windows()
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, w)| !w.closed)
        .map(|(&id, _)| id as *mut c_void)
        .collect();
    init_foundation_classes();
    nsarray_from_vec(wins)
}

extern "C" fn app_ordered_windows(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let wins: Vec<*mut c_void> = {
        let map = windows().lock().unwrap();
        let mut vis: Vec<*mut c_void> = map
            .iter()
            .filter(|(_, w)| w.visible && !w.closed)
            .map(|(&id, _)| id as *mut c_void)
            .collect();
        if vis.is_empty() {
            vis = map
                .iter()
                .filter(|(_, w)| !w.closed)
                .map(|(&id, _)| id as *mut c_void)
                .collect();
        }
        vis
    };
    init_foundation_classes();
    nsarray_from_vec(wins)
}

extern "C" fn app_appearance(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    APP_APPEARANCE.load(Ordering::Acquire) as *mut c_void
}

extern "C" fn app_set_appearance(_: *mut c_void, _: *const c_char, ap: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    APP_APPEARANCE.store(ap, Ordering::Release);
    std::ptr::null_mut()
}

extern "C" fn app_effective_appearance(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let ap = APP_APPEARANCE.load(Ordering::Acquire);
    if ap != 0 {
        ap as *mut c_void
    } else {
        crate::extra_classes::current_appearance()
    }
}

extern "C" fn app_dock_tile(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let existing = APP_DOCK_TILE.load(Ordering::Acquire);
    if existing != 0 {
        return existing as *mut c_void;
    }
    let cls = objc_getClass(b"NSDockTile\0".as_ptr() as *const c_char);
    if cls.is_null() {
        return std::ptr::null_mut();
    }
    let inst = class_createInstance(cls, 0);
    match APP_DOCK_TILE.compare_exchange(0, inst as usize, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => inst,
        Err(prev) => prev as *mut c_void,
    }
}

extern "C" fn app_set_touch_bar(_: *mut c_void, _: *const c_char, tb: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    APP_TOUCH_BAR.store(tb, Ordering::Release);
    std::ptr::null_mut()
}

extern "C" fn app_touch_bar(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    APP_TOUCH_BAR.load(Ordering::Acquire) as *mut c_void
}

pub fn register_application_class(responder: *const ObjcClass) -> *const ObjcClass {
    let cname = CString::new("NSApplication").unwrap();
    let cls = objc_allocateClassPair(responder, cname.as_ptr(), 0);
    let meta = object_getClass(cls as *const c_void) as *mut ObjcClass;
    let class_target = if meta.is_null() { cls } else { meta };
    class_addMethod(class_target, intern_sel("sharedApplication"), app_shared as *const c_void, std::ptr::null());
    let methods: [(&str, *const c_void); 15] = [
        ("sharedApplication", app_shared as *const c_void),
        ("setActivationPolicy:", app_set_policy as *const c_void),
        ("activationPolicy", app_get_policy as *const c_void),
        ("setDelegate:", app_set_delegate as *const c_void),
        ("delegate", app_delegate as *const c_void),
        ("setMainMenu:", app_set_main_menu as *const c_void),
        ("mainMenu", app_main_menu as *const c_void),
        ("activateIgnoringOtherApps:", app_activate as *const c_void),
        ("finishLaunching", app_finish_launching as *const c_void),
        ("run", app_run as *const c_void),
        ("stop:", app_stop as *const c_void),
        ("terminate:", app_terminate as *const c_void),
        ("isRunning", app_is_running as *const c_void),
        ("keyWindow", app_key_window as *const c_void),
        ("nextEventMatchingMask:untilDate:inMode:dequeue:", app_next_event as *const c_void),
    ];
    for (sel, imp) in methods {
        class_addMethod(cls, intern_sel(sel), imp, std::ptr::null());
    }
    class_addMethod(cls, intern_sel("isFullKeyboardAccessEnabled"), app_is_running as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("isActive"), app_is_active as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("occlusionState"), app_occlusion_state as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("mainWindow"), app_main_window as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("windows"), app_windows as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("orderedWindows"), app_ordered_windows as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("appearance"), app_appearance as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setAppearance:"), app_set_appearance as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("effectiveAppearance"), app_effective_appearance as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("dockTile"), app_dock_tile as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setTouchBar:"), app_set_touch_bar as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("touchBar"), app_touch_bar as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setWindowsMenu:"), app_set_windows_menu as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("windowsMenu"), app_windows_menu as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setHelpMenu:"), app_set_help_menu as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("helpMenu"), app_help_menu as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setServicesMenu:"), app_set_services_menu as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("servicesMenu"), app_services_menu as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("orderedDocuments"), app_ordered_documents as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("documentWindowRestored"), app_document_window_restored as *const c_void, std::ptr::null());
    class_addMethod(
        cls,
        intern_sel("registerUserInterfaceItemSearchHandler:"),
        app_register_search_handler as *const c_void,
        std::ptr::null(),
    );
    class_addMethod(
        cls,
        intern_sel("unregisterUserInterfaceItemSearchHandler:"),
        app_unregister_search_handler as *const c_void,
        std::ptr::null(),
    );
    objc_registerClassPair(cls);

    // Register NSDockTile
    let ns_obj = objc_getClass(b"NSObject\0".as_ptr() as *const c_char);
    let dt_name = CString::new("NSDockTile").unwrap();
    if objc_getClass(dt_name.as_ptr()).is_null() {
        let dt = objc_allocateClassPair(ns_obj, dt_name.as_ptr(), 0);
        class_addMethod(dt, intern_sel("setBadgeLabel:"), dock_tile_set_badge as *const c_void, std::ptr::null());
        class_addMethod(dt, intern_sel("badgeLabel"), dock_tile_badge as *const c_void, std::ptr::null());
        class_addMethod(dt, intern_sel("display"), dock_tile_display as *const c_void, std::ptr::null());
        class_addMethod(dt, intern_sel("contentView"), dock_tile_content_view as *const c_void, std::ptr::null());
        class_addMethod(dt, intern_sel("setContentView:"), dock_tile_set_content_view as *const c_void, std::ptr::null());
        objc_registerClassPair(dt);
    }

    // Register AppKit Services menu classes queried by Chromium/AppKit apps
    extern "C" fn service_entry_bundle_id(_self: *mut c_void, _sel: *const c_char) -> *mut c_void {
        obuntu_abi_foundation::strings::nsstring_from_str("")
    }
    extern "C" fn services_menu_noop(_self: *mut c_void, _sel: *const c_char, _a: usize, _b: usize, _c: usize) {}
    let se_name = CString::new("_NSServiceEntry").unwrap();
    if objc_getClass(se_name.as_ptr()).is_null() {
        let se = objc_allocateClassPair(std::ptr::null(), se_name.as_ptr(), 0);
        class_addMethod(se, intern_sel("bundleIdentifier"), service_entry_bundle_id as *const c_void, std::ptr::null());
        objc_registerClassPair(se);
    }
    let smu_name = CString::new("_NSServicesMenuUpdater").unwrap();
    if objc_getClass(smu_name.as_ptr()).is_null() {
        let smu = objc_allocateClassPair(std::ptr::null(), smu_name.as_ptr(), 0);
        class_addMethod(smu, intern_sel("populateMenu:withServiceEntries:forDisplay:"), services_menu_noop as *const c_void, std::ptr::null());
        class_addMethod(smu, intern_sel("plugMenu:intoMenu:"), services_menu_noop as *const c_void, std::ptr::null());
        objc_registerClassPair(smu);
    }

    cls
}

/// Instantiate the main NIB's menus and `AppDelegate` (from `Info.plist` `NSMainNibFile` or
/// registered guest delegate class) just like macOS `NSApplicationMain` does before `[NSApp run]`.
fn instantiate_nib_app_delegate(app: *mut c_void) {
    let existing = APP_DELEGATE.load(Ordering::Acquire) as *mut c_void;
    if let Some(loaded) = crate::nib::load_main_nib_for_app(app, existing) {
        if existing.is_null() && !loaded.delegate.is_null() {
            objc_msgSend(loaded.delegate, intern_sel("awakeFromNib"), 0, 0, 0, 0);
            return;
        }
    }
    if APP_DELEGATE.load(Ordering::Acquire) != 0 {
        return;
    }
    let candidates = ["AppDelegate", "NSAppDelegate", "AppController", "ApplicationDelegate", "SPTAppDelegate"];
    for name in candidates {
        if let Ok(cs) = CString::new(name) {
            let cls = objc_getClass(cs.as_ptr());
            if !cls.is_null() {
                let raw = objc_msgSend(cls as *mut c_void, intern_sel("alloc"), 0, 0, 0, 0);
                let del = if raw.is_null() {
                    class_createInstance(cls, 0)
                } else {
                    objc_msgSend(raw, intern_sel("init"), 0, 0, 0, 0)
                };
                if !del.is_null() {
                    APP_DELEGATE.store(del as usize, Ordering::Release);
                    objc_msgSend(app, intern_sel("setDelegate:"), del as usize, 0, 0, 0);
                    objc_msgSend(del, intern_sel("awakeFromNib"), 0, 0, 0, 0);
                    return;
                }
            }
        }
    }
}

/// Entry point for standard macOS Cocoa binaries (`_NSApplicationMain`).
pub extern "C" fn ns_application_main(_argc: c_int, _argv: *const *const c_char) -> c_int {
    let trace = std::env::var_os("OBUNTU_MAC_TRACE_APP").is_some();
    crate::init_appkit_classes();
    let app = shared_application();
    instantiate_nib_app_delegate(app);
    if trace {
        eprintln!("[appkit] NSApplicationMain app={app:p} delegate={:#x}", APP_DELEGATE.load(Ordering::Acquire));
    }
    objc_msgSend(app, intern_sel("run"), 0, 0, 0, 0);
    0
}
