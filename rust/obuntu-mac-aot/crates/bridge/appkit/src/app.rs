//! AppKit `NSApplication` singleton, main Wayland runloop, delegate notifications, and `NSApplicationMain`.

use obuntu_abi_darwin::runloop;
use crate::state::{extract_string, post_notification_and_delegate, release_objc, retain_objc, store};
use crate::window::{attach_and_present_wayland, pump_all_windows, save_window_screenshot, windows};
use obuntu_abi_foundation::collections::nsarray_from_vec;
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_objc::runtime::{
    class_addMethod, class_createInstance, objc_allocateClassPair, objc_getClass, objc_msgSend,
    class_respondsToSelector, objc_registerClassPair, object_getClass, ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::{c_char, c_int, c_void, CString};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// `NSApplicationOcclusionStateVisible`, with a bit that is set beside it.
pub const NS_APPLICATION_OCCLUSION_STATE_VISIBLE: usize = 1 << 1 | 1 << 13;

/// Exported global `NSApp` symbol (`_NSApp`).
pub static NS_APP: AtomicUsize = AtomicUsize::new(0);

pub(crate) static APP_DELEGATE: AtomicUsize = AtomicUsize::new(0);
static APP_MAIN_MENU: AtomicUsize = AtomicUsize::new(0);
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

extern "C-unwind" fn dock_tile_set_badge(_: *mut c_void, _: *const c_char, label: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = extract_string(label as *const c_void);
    crate::effects::mark_icon(&s);
    dock_tile_state().lock().unwrap().badge_label = s;
    std::ptr::null_mut()
}

extern "C-unwind" fn dock_tile_badge(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = dock_tile_state().lock().unwrap().badge_label.clone();
    init_foundation_classes();
    nsstring_from_str(&s)
}

extern "C-unwind" fn dock_tile_display(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}

extern "C-unwind" fn dock_tile_content_view(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    dock_tile_state().lock().unwrap().content_view as *mut c_void
}

extern "C-unwind" fn dock_tile_set_content_view(_: *mut c_void, _: *const c_char, view: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    retain_objc(view);
    let old = std::mem::replace(&mut dock_tile_state().lock().unwrap().content_view, view);
    release_objc(old);
    std::ptr::null_mut()
}
static APP_RUNNING: AtomicBool = AtomicBool::new(false);

/// Whether `-[NSApplication run]` is running its event loop.
pub fn is_running() -> bool {
    APP_RUNNING.load(Ordering::Acquire)
}
pub(crate) static APP_ACTIVE: AtomicBool = AtomicBool::new(false);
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
    // What goes on in all of an app's modes does so while a panel or the mouse has it, too.
    for mode in [crate::appkit_ext::MODAL_MODE, crate::appkit_ext::TRACKING_MODE] {
        runloop::cf_runloop_add_common_mode(runloop::cf_runloop_get_main(), obuntu_abi_foundation::support::text(mode));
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
        // Its own `init` may ask for the shared one, which it is by now.
        Ok(_) => {
            if class_respondsToSelector(cls, intern_sel("init")) {
                objc_msgSend(inst, intern_sel("init"), 0, 0, 0, 0);
            }
            inst
        }
        Err(prev) => prev as *mut c_void,
    }
}

/// Retrieve or lazily instantiate the process-wide `NSApplication` singleton.
pub fn shared_application() -> *mut c_void {
    shared_application_for_class(std::ptr::null())
}

extern "C-unwind" fn app_shared(cls: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    shared_application_for_class(cls as *const ObjcClass)
}

/// The app object, if there is one: a part of an app without windows has none, and does not get
/// one by being asked about.
pub(crate) fn application_if_any() -> *mut c_void {
    NS_APP.load(Ordering::Acquire) as *mut c_void
}
pub(crate) fn set_policy(policy: isize) {
    APP_ACTIVATION_POLICY.store(policy, Ordering::Release);
}
extern "C-unwind" fn app_set_policy(_: *mut c_void, _: *const c_char, policy: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    APP_ACTIVATION_POLICY.store(policy as isize, Ordering::Release);
    1usize as *mut c_void
}

extern "C-unwind" fn app_get_policy(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    APP_ACTIVATION_POLICY.load(Ordering::Acquire) as *mut c_void
}

extern "C-unwind" fn app_set_delegate(_: *mut c_void, _: *const c_char, del: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    APP_DELEGATE.store(del, Ordering::Release);
    std::ptr::null_mut()
}

extern "C-unwind" fn app_delegate(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    APP_DELEGATE.load(Ordering::Acquire) as *mut c_void
}

pub(crate) fn get_app_delegate_raw() -> usize {
    APP_DELEGATE.load(Ordering::Acquire)
}

extern "C-unwind" fn app_set_main_menu(_: *mut c_void, _: *const c_char, menu: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    retain_objc(menu);
    let old = APP_MAIN_MENU.swap(menu, Ordering::AcqRel);
    release_objc(old);
    std::ptr::null_mut()
}

extern "C-unwind" fn app_main_menu(app: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn app_set_windows_menu(_: *mut c_void, _: *const c_char, menu: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    retain_objc(menu);
    let old = {
        let mut st = store().lock().unwrap();
        std::mem::replace(&mut st.windows_menu, menu)
    };
    release_objc(old);
    std::ptr::null_mut()
}

extern "C-unwind" fn app_windows_menu(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().windows_menu as *mut c_void
}

extern "C-unwind" fn app_set_help_menu(_: *mut c_void, _: *const c_char, menu: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    retain_objc(menu);
    let old = {
        let mut st = store().lock().unwrap();
        std::mem::replace(&mut st.help_menu, menu)
    };
    release_objc(old);
    std::ptr::null_mut()
}

extern "C-unwind" fn app_help_menu(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().help_menu as *mut c_void
}

extern "C-unwind" fn app_set_services_menu(_: *mut c_void, _: *const c_char, menu: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    retain_objc(menu);
    let old = {
        let mut st = store().lock().unwrap();
        std::mem::replace(&mut st.services_menu, menu)
    };
    release_objc(old);
    std::ptr::null_mut()
}

extern "C-unwind" fn app_services_menu(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().services_menu as *mut c_void
}

extern "C-unwind" fn app_document_window_restored(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}

extern "C-unwind" fn app_register_search_handler(_: *mut c_void, _: *const c_char, handler: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if handler != 0 {
        let mut st = store().lock().unwrap();
        if !st.search_handlers.contains(&handler) {
            st.search_handlers.push(handler);
        }
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn app_unregister_search_handler(_: *mut c_void, _: *const c_char, handler: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().search_handlers.retain(|&h| h != handler);
    std::ptr::null_mut()
}

extern "C-unwind" fn app_activate(_: *mut c_void, _: *const c_char, _flag: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    crate::focus::become_active();
    crate::focus::hopes_for_keys();
    std::ptr::null_mut()
}

extern "C-unwind" fn app_finish_launching(app: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if APP_FINISHED_LAUNCHING.swap(true, Ordering::AcqRel) {
        return std::ptr::null_mut();
    }
    crate::running_apps::announce();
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
    // Files the app was given come before it is told that it is up, as on a Mac.
    let given = crate::documents::open_given();
    post_notification_and_delegate(
        "NSApplicationDidFinishLaunchingNotification",
        app,
        del,
        "applicationDidFinishLaunching:",
    );
    if !crate::documents::controller().is_null() {
        crate::documents::fill_recent_menu();
        if crate::documents::open_what_was_kept() || given {
            trace_app(format_args!("opened what was given or kept"));
        } else {
            open_untitled_document_if_needed(app, del);
        }
    } else if !given {
        open_untitled_document_if_needed(app, del);
    }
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

fn open_untitled_document_if_needed(app: *mut c_void, del: *mut c_void) {
    let has_visible_window = windows().lock().unwrap().values().any(|w| w.visible && !w.closed);
    let has_doc_types = crate::documents::makes_documents();
    trace_app(format_args!("open_untitled: has_visible={has_visible_window} has_doc_types={has_doc_types}"));
    // An app that keeps its own documents is asked too, if it answers to that.
    let asks_itself = obuntu_abi_foundation::support::responds(del, "applicationOpenUntitledFile:");
    if has_visible_window || !has_doc_types && !asks_itself {
        return;
    }
    let should_open = if !del.is_null() {
        let sel = intern_sel("applicationShouldOpenUntitledFile:");
        let resp = objc_msgSend(del, intern_sel("respondsToSelector:"), sel as usize, 0, 0, 0) as usize;
        if (resp & 1) != 0 {
            (objc_msgSend(del, sel, app as usize, 0, 0, 0) as usize & 1) != 0
        } else {
            true
        }
    } else {
        true
    };
    trace_app(format_args!("open_untitled: should_open={should_open}"));
    if !should_open {
        return;
    }
    if !del.is_null() {
        let sel = intern_sel("applicationOpenUntitledFile:");
        let resp = objc_msgSend(del, intern_sel("respondsToSelector:"), sel as usize, 0, 0, 0) as usize;
        if (resp & 1) != 0 {
            let handled = (objc_msgSend(del, sel, app as usize, 0, 0, 0) as usize & 1) != 0;
            trace_app(format_args!("open_untitled: delegate handled={handled}"));
            if handled {
                return;
            }
        }
    }
    if !has_doc_types {
        return;
    }
    let dc_cls = objc_getClass(b"NSDocumentController\0".as_ptr() as *const c_char);
    if dc_cls.is_null() {
        return;
    }
    let ctrl = objc_msgSend(dc_cls as *mut c_void, intern_sel("sharedDocumentController"), 0, 0, 0, 0);
    trace_app(format_args!("open_untitled: ctrl={ctrl:p}"));
    if !ctrl.is_null() {
        let mut err: *mut c_void = std::ptr::null_mut();
        let doc = objc_msgSend(ctrl, intern_sel("openUntitledDocumentAndDisplay:error:"), 1, &mut err as *mut *mut c_void as usize, 0, 0);
        let win_count = windows().lock().unwrap().len();
        let vis_count = windows().lock().unwrap().values().filter(|w| w.visible && !w.closed).count();
        trace_app(format_args!("open_untitled: doc={doc:p} err={err:p} wins={win_count} visible={vis_count}"));
    }
}

/// `OBUNTU_MAC_TRACE_APP=1`: logs the application lifecycle (run, stop, terminate protocol).
fn trace_app(what: std::fmt::Arguments) {
    static ON: OnceLock<bool> = OnceLock::new();
    static T0: OnceLock<Instant> = OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("OBUNTU_MAC_TRACE_APP").is_some()) {
        let t = T0.get_or_init(Instant::now).elapsed().as_secs_f32();
        eprintln!("[appkit] {t:8.3}s {what}");
    }
}

extern "C-unwind" fn app_run(app: *mut c_void, _sel: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    trace_app(format_args!("-run (nested={})", APP_RUNNING.load(Ordering::Acquire)));
    APP_RUNNING.store(true, Ordering::Release);
    instantiate_nib_app_delegate(app);
    let rl = runloop::cf_runloop_get_current();
    runloop::cf_runloop_notify_observers(rl, runloop::K_CF_RUN_LOOP_ENTRY);
    // Pump any pre-signaled CFRunLoop sources/timers (e.g. Chromium/CEF initialization)
    runloop::cf_runloop_pump_current(32);
    // The app has launched before its loop first wakes from a wait.
    runloop::cf_runloop_end_wait();
    // Dispatch through Objective-C so NSApplication subclasses that override
    // `-finishLaunching` (to build menus/windows before `[super finishLaunching]`) run.
    static FINISH_LAUNCHING_SENT: AtomicBool = AtomicBool::new(false);
    if !APP_FINISHED_LAUNCHING.load(Ordering::Acquire)
        && !FINISH_LAUNCHING_SENT.swap(true, Ordering::AcqRel)
    {
        objc_msgSend(app, intern_sel("finishLaunching"), 0, 0, 0, 0);
    }

    // Attach any visible NSWindows not yet attached to native Hyprland Wayland surfaces
    let (visible_ids, first_win): (Vec<usize>, Option<usize>) = {
        let map = windows().lock().unwrap();
        let first = map.iter().find(|(_, w)| w.visible && !w.closed).map(|(&id, _)| id);
        let need_wl = map.iter().filter(|(id, w)| w.visible && !w.closed && w.wayland.is_none() && !crate::panels::is_seated(**id)).map(|(&id, _)| id).collect();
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
    let started = *EVENT_LOOP_STARTED.get_or_init(Instant::now);

    quit_on_sigterm();
    crate::pace::begin();

    while APP_RUNNING.load(Ordering::Acquire) {
        if QUIT_REQUESTED.load(Ordering::Acquire) && !QUIT_SENT.swap(true, Ordering::AcqRel) {
            trace_app(format_args!("SIGTERM: sending -terminate:"));
            objc_msgSend(app, intern_sel("terminate:"), 0, 0, 0, 0);
        }
        loop {
            let ev = crate::events::take_queued_event(u64::MAX, true);
            if ev.is_null() {
                break;
            }
            objc_msgSend(app, intern_sel("sendEvent:"), ev as usize, 0, 0, 0);
        }
        let cf_work = runloop::cf_runloop_pump_current(16);
        let active = pump_all_windows(0);
        if active > 0 {
            had_active_window = true;
        }
        let (need_wl, current_first): (Vec<usize>, Option<usize>) = {
            let map = windows().lock().unwrap();
            let first = map.iter().find(|(_, w)| w.visible && !w.closed).map(|(&id, _)| id);
            let need = map.iter().filter(|(id, w)| w.visible && !w.closed && w.wayland.is_none() && !crate::panels::is_seated(**id)).map(|(&id, _)| id).collect();
            (need, first)
        };
        // Without a compositor there is nothing to attach to; trying would re-render every
        // window on every loop pass.
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            for id in need_wl {
                let _ = attach_and_present_wayland(id);
            }
        }
        if let (Some(ref p), Some(wid)) = (&shot_path, current_first.or(first_win)) {
            // An app that has been asked to quit is taking its windows down.
            let quitting = auto_close.is_some_and(|limit| started.elapsed() >= limit);
            if !quitting && (!shot_saved || last_shot.elapsed() >= Duration::from_millis(750)) {
                if save_window_screenshot(wid, Path::new(p)).is_ok() {
                    shot_saved = true;
                    last_shot = Instant::now();
                }
            }
        }
        if let Some(limit) = auto_close {
            auto_close_tick(app, started.elapsed(), limit);
        }
        if active == 0 && !cf_work && had_active_window && auto_close.is_none() {
            break;
        }
        if !cf_work && !crate::events::has_queued_events() {
            runloop::cf_runloop_wait_current(crate::pace::rest());
        }
    }
    if !shot_saved {
        if let (Some(ref p), Some(wid)) = (&shot_path, first_win) {
            let _ = save_window_screenshot(wid, Path::new(p));
        }
    }
    runloop::cf_runloop_notify_observers(rl, runloop::K_CF_RUN_LOOP_EXIT);
    APP_RUNNING.store(false, Ordering::Release);
    trace_app(format_args!("-run returns"));
    std::ptr::null_mut()
}

extern "C-unwind" fn app_stop(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    trace_app(format_args!("-stop:"));
    APP_RUNNING.store(false, Ordering::Release);
    std::ptr::null_mut()
}

/// Set by SIGTERM, which is how a Linux desktop asks programs to quit when the user logs out.
static QUIT_REQUESTED: AtomicBool = AtomicBool::new(false);
static QUIT_SENT: AtomicBool = AtomicBool::new(false);
const SIGTERM: i32 = 15;

/// glibc's `struct sigaction`.
#[repr(C)]
#[derive(Clone, Copy)]
struct SigAction {
    handler: usize,
    mask: [u64; 16],
    flags: i32,
    restorer: usize,
}

unsafe extern "C" {
    fn sigaction(sig: i32, new: *const SigAction, old: *mut SigAction) -> i32;
    fn raise(sig: i32) -> i32;
}

static APPS_OWN_SIGTERM: OnceLock<SigAction> = OnceLock::new();

extern "C" fn on_sigterm(_: i32) {
    if QUIT_REQUESTED.swap(true, Ordering::AcqRel) {
        // Asked again: the app is not getting round to quitting. What it does about the
        // signal itself, or the default, is next, once this handler returns.
        if let Some(own) = APPS_OWN_SIGTERM.get() {
            unsafe {
                sigaction(SIGTERM, own, std::ptr::null_mut());
                raise(SIGTERM);
            }
        }
    }
}

/// Makes the first SIGTERM quit the app as its Quit command does, so it can save what it
/// needs to. macOS logs out in this order too: a request to quit first, signals after.
fn quit_on_sigterm() {
    let ours = SigAction { handler: on_sigterm as *const () as usize, mask: [0; 16], flags: 0, restorer: 0 };
    let mut before = SigAction { handler: 0, ..ours };
    if unsafe { sigaction(SIGTERM, &ours, &mut before) } == 0 && before.handler != ours.handler {
        let _ = APPS_OWN_SIGTERM.set(before);
    }
}

/// `NSApplicationTerminateReply` values returned by `applicationShouldTerminate:`.
const NS_TERMINATE_CANCEL: usize = 0;
const NS_TERMINATE_LATER: usize = 2;

/// Set while the delegate answered `NSTerminateLater` and the run loop keeps
/// running until `replyToApplicationShouldTerminate:` arrives.
static TERMINATE_PENDING: AtomicBool = AtomicBool::new(false);
/// Guards against re-entrant `terminate:` while the will-terminate phase runs.
static TERMINATING: AtomicBool = AtomicBool::new(false);
static APP_INSTANCE: AtomicUsize = AtomicUsize::new(0);

/// Final phase of Cocoa termination: `NSApplicationWillTerminateNotification`
/// (and the delegate's `applicationWillTerminate:`), then process exit, as
/// `-[NSApplication terminate:]` never returns once termination is approved.
fn finish_termination(app: *mut c_void) -> ! {
    thread_local! {
        static IN_TERMINATION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    let reentered = IN_TERMINATION.with(|c| c.replace(true));
    trace_app(format_args!(
        "terminating: applicationWillTerminate, exit(0) (thread {:?}{})",
        std::thread::current().name().unwrap_or("?"),
        if reentered { ", re-entered" } else { "" }
    ));
    TERMINATE_PENDING.store(false, Ordering::Release);
    if !TERMINATING.swap(true, Ordering::AcqRel) {
        let del = APP_DELEGATE.load(Ordering::Acquire) as *mut c_void;
        post_notification_and_delegate(
            "NSApplicationWillTerminateNotification",
            app,
            del,
            "applicationWillTerminate:",
        );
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
    end_in_any_case();
    obuntu_abi_darwin::signals::end(0)
}
/// The app is done, and its windows are gone. What the C library still runs at the end, or
/// another thread, must not keep it from ending.
fn end_in_any_case() {
    const PATIENCE: Duration = Duration::from_secs(10);
    unsafe extern "C" {
        fn _exit(code: i32) -> !;
    }
    let _ = std::thread::Builder::new().name("last resort".into()).spawn(|| {
        std::thread::sleep(PATIENCE);
        eprintln!("[obuntu-mac-aot] The app was done but did not end within {PATIENCE:?}; ending it.");
        // SAFETY: ends the process, running nothing more of it.
        unsafe { _exit(0) }
    });
}

/// `-[NSApplication terminate:]`: asks the delegate `applicationShouldTerminate:`;
/// Cancel returns, Later defers to `replyToApplicationShouldTerminate:`, Now exits.
extern "C-unwind" fn app_terminate(app: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if TERMINATING.load(Ordering::Acquire) || TERMINATE_PENDING.load(Ordering::Acquire) {
        trace_app(format_args!("-terminate: ignored (termination already in progress)"));
        return std::ptr::null_mut();
    }
    APP_INSTANCE.store(app as usize, Ordering::Release);
    // Changes that are not saved are asked about before the app's delegate is.
    if !crate::documents::may_quit() {
        return std::ptr::null_mut();
    }
    let del = APP_DELEGATE.load(Ordering::Acquire) as *mut c_void;
    let mut reply = 1usize;
    if !del.is_null() {
        let sel = intern_sel("applicationShouldTerminate:");
        let cls = object_getClass(del as *const c_void);
        if !cls.is_null() && class_respondsToSelector(cls, sel) {
            reply = objc_msgSend(del, sel, app as usize, 0, 0, 0) as usize;
        }
    }
    trace_app(format_args!("-terminate: applicationShouldTerminate: -> {reply}"));
    match reply {
        NS_TERMINATE_CANCEL => std::ptr::null_mut(),
        NS_TERMINATE_LATER => {
            TERMINATE_PENDING.store(true, Ordering::Release);
            std::ptr::null_mut()
        }
        _ => finish_termination(app),
    }
}

/// `-[NSApplication replyToApplicationShouldTerminate:]`.
extern "C-unwind" fn app_reply_should_terminate(app: *mut c_void, _: *const c_char, should: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    trace_app(format_args!("-replyToApplicationShouldTerminate:{}", should & 0xff));
    if !TERMINATE_PENDING.swap(false, Ordering::AcqRel) {
        return std::ptr::null_mut();
    }
    if should & 0xff != 0 {
        let app = if app.is_null() { APP_INSTANCE.load(Ordering::Acquire) as *mut c_void } else { app };
        finish_termination(app);
    }
    std::ptr::null_mut()
}

/// Test-harness auto close (`OBUNTU_MAC_AUTO_CLOSE_MS`): requests a normal
/// `terminate:` once, then lets the app finish its deferred shutdown; only if
/// it never replies within the grace period is termination completed for it.
fn auto_close_tick(app: *mut c_void, elapsed: Duration, limit: Duration) {
    static REQUESTED: AtomicBool = AtomicBool::new(false);
    const GRACE: Duration = Duration::from_secs(20);
    if elapsed < limit {
        return;
    }
    if !REQUESTED.swap(true, Ordering::AcqRel) {
        // Dispatched, not called: NSApplication subclasses (CEF/Chromium apps) override
        // `terminate:` to run their own shutdown before calling super.
        trace_app(format_args!("auto-close: sending -terminate: after {elapsed:?}"));
        objc_msgSend(app, intern_sel("terminate:"), 0, 0, 0, 0);
        return;
    }
    if elapsed >= limit + GRACE && TERMINATE_PENDING.load(Ordering::Acquire) {
        eprintln!("[appkit] auto-close: no replyToApplicationShouldTerminate: within {GRACE:?}; finishing termination");
        finish_termination(app);
    }
}

extern "C-unwind" fn app_is_running(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    (APP_RUNNING.load(Ordering::Acquire) as usize) as *mut c_void
}

static EVENT_LOOP_STARTED: OnceLock<Instant> = OnceLock::new();
static EVENT_LOOP_SHOT_SAVED: AtomicBool = AtomicBool::new(false);

/// `-nextEventMatchingMask:untilDate:inMode:dequeue:`: services the run loop and windows
/// until an event matching `mask` is queued or `until` passes (nil `until` polls once).
extern "C-unwind" fn app_next_event(app: *mut c_void, _sel: *const c_char, mask: u64, until: *mut c_void, mode: *const c_void, dequeue: bool) -> *mut c_void {
    let deadline = obuntu_abi_foundation::url_date::nsdate_to_unix_secs(until).map(|unix| {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
        Instant::now() + Duration::from_secs_f64((unix - now).clamp(0.0, 3600.0 * 24.0))
    });
    loop {
        // Give the current run loop (and main dispatch queue) a non-blocking turn between
        // events so a continuous stream of queued events never starves main-queue work.
        if runloop::is_default_mode(mode) {
            runloop::cf_runloop_pump_once(runloop::cf_runloop_get_current());
        } else {
            runloop::cf_runloop_run_in_mode(mode, 0.0, true);
        }
        let ev = crate::events::take_queued_event(mask, dequeue);
        if !ev.is_null() {
            return ev;
        }
        service_app_once(app, mode);
        let ev = crate::events::take_queued_event(mask, dequeue);
        if !ev.is_null() {
            return ev;
        }
        let now = Instant::now();
        match deadline {
            Some(d) if d > now => {
                let ms = (d - now).as_millis().min(crate::pace::rest() as u128) as i32;
                wait_in(mode, ms.max(1));
            }
            _ => return std::ptr::null_mut(),
        }
        if !APP_RUNNING.load(Ordering::Acquire) && TERMINATING.load(Ordering::Acquire) {
            return std::ptr::null_mut();
        }
    }
}

/// Waits for something to do in a mode, for so many milliseconds at most.
fn wait_in(mode: *const c_void, ms: i32) {
    const FINISHED: i32 = 1;
    if runloop::is_default_mode(mode) {
        runloop::cf_runloop_wait_current(ms);
    } else if runloop::cf_runloop_run_in_mode(mode, f64::from(ms) / 1000.0, true) == FINISHED {
        // Nothing is in this mode, but events may still come.
        std::thread::sleep(Duration::from_millis(ms as u64));
    }
}

/// One pass of the work `-nextEventMatchingMask:` does between checks of the queue: run
/// loop sources and timers, window input and presentation, test screenshots, auto-close.
fn service_app_once(app: *mut c_void, mode: *const c_void) {
    let started = EVENT_LOOP_STARTED.get_or_init(Instant::now);
    if runloop::is_default_mode(mode) {
        runloop::cf_runloop_pump_current(16);
    } else {
        // A run of its own, inside of the app's.
        runloop::cf_runloop_run_in_mode(mode, 0.0, false);
    }
    // Ensure any visible NSWindows are attached to live native Wayland surfaces
    let need_wl: Vec<usize> = {
        let map = windows().lock().unwrap();
        map.iter().filter(|(id, w)| w.visible && !w.closed && w.wayland.is_none() && !crate::panels::is_seated(**id)).map(|(&id, _)| id).collect()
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
            auto_close_tick(app, started.elapsed(), Duration::from_millis(ms));
        }
    }
}

extern "C-unwind" fn app_is_active(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    APP_ACTIVE.load(Ordering::Acquire) as usize as *mut c_void
}

extern "C-unwind" fn app_occlusion_state(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let active = APP_ACTIVE.load(Ordering::Acquire)
        || APP_RUNNING.load(Ordering::Acquire)
        || APP_FINISHED_LAUNCHING.load(Ordering::Acquire)
        || windows().lock().unwrap().values().any(|w| w.visible && !w.closed && !w.miniaturized);
    (if active { NS_APPLICATION_OCCLUSION_STATE_VISIBLE } else { 0 }) as *mut c_void
}

extern "C-unwind" fn app_key_window(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if !APP_ACTIVE.load(Ordering::Acquire) && APP_FINISHED_LAUNCHING.load(Ordering::Acquire) {
        return std::ptr::null_mut();
    }
    let map = windows().lock().unwrap();
    map.iter()
        .find(|(_, w)| w.is_key && !w.closed)
        .or_else(|| map.iter().find(|(_, w)| w.visible && !w.closed))
        .map(|(&id, _)| id)
        .unwrap_or(0) as *mut c_void
}

fn is_live_nswindow(id: usize) -> bool {
    let ptr = id as *const c_void;
    if !obuntu_abi_objc::runtime::is_objc_instance(ptr) {
        return false;
    }
    let ns_win = obuntu_abi_objc::runtime::objc_getClass(c"NSWindow".as_ptr());
    !ns_win.is_null() && obuntu_abi_objc::runtime::objc_opt_isKindOfClass(ptr as *mut c_void, ns_win)
}

extern "C-unwind" fn app_main_window(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if !APP_ACTIVE.load(Ordering::Acquire) && APP_FINISHED_LAUNCHING.load(Ordering::Acquire) {
        return std::ptr::null_mut();
    }
    let map = windows().lock().unwrap();
    map.iter()
        .find(|(&id, w)| (w.is_main || w.is_key) && !w.closed && is_live_nswindow(id))
        .or_else(|| map.iter().find(|(&id, w)| w.visible && !w.closed && is_live_nswindow(id)))
        .map(|(&id, _)| id)
        .unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn app_windows(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let wins: Vec<*mut c_void> = {
        let mut map = windows().lock().unwrap();
        map.retain(|&id, _| is_live_nswindow(id));
        map.iter()
            .filter(|(_, w)| !w.closed)
            .map(|(&id, _)| id as *mut c_void)
            .collect()
    };
    init_foundation_classes();
    nsarray_from_vec(wins)
}

extern "C-unwind" fn app_ordered_windows(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let wins: Vec<*mut c_void> = {
        let mut map = windows().lock().unwrap();
        map.retain(|&id, _| is_live_nswindow(id));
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

extern "C-unwind" fn app_dock_tile(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn app_set_touch_bar(_: *mut c_void, _: *const c_char, tb: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    APP_TOUCH_BAR.store(tb, Ordering::Release);
    std::ptr::null_mut()
}

extern "C-unwind" fn app_touch_bar(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    APP_TOUCH_BAR.load(Ordering::Acquire) as *mut c_void
}

pub fn register_application_class(responder: *const ObjcClass) -> *const ObjcClass {
    let cname = CString::new("NSApplication").unwrap();
    let cls = objc_allocateClassPair(responder, cname.as_ptr(), 0);
    let meta = object_getClass(cls as *const c_void) as *mut ObjcClass;
    let class_target = if meta.is_null() { cls } else { meta };
    class_addMethod(class_target, intern_sel("sharedApplication"), app_shared as *const c_void, std::ptr::null());
    let methods: [(&str, *const c_void); 16] = [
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
        ("replyToApplicationShouldTerminate:", app_reply_should_terminate as *const c_void),
        ("isRunning", app_is_running as *const c_void),
        ("keyWindow", app_key_window as *const c_void),
        ("nextEventMatchingMask:untilDate:inMode:dequeue:", app_next_event as *const c_void),
    ];
    class_addMethod(cls, intern_sel("postEvent:atStart:"), crate::events::app_post_event as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("discardEventsMatchingMask:beforeEvent:"), crate::events::app_discard_events as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("currentEvent"), crate::events::app_current_event as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("sendEvent:"), crate::events::app_send_event as *const c_void, std::ptr::null());
    for (sel, imp) in methods {
        class_addMethod(cls, intern_sel(sel), imp, std::ptr::null());
    }
    class_addMethod(cls, intern_sel("isFullKeyboardAccessEnabled"), app_is_running as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("isActive"), app_is_active as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("occlusionState"), app_occlusion_state as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("mainWindow"), app_main_window as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("windows"), app_windows as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("orderedWindows"), app_ordered_windows as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("dockTile"), app_dock_tile as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setTouchBar:"), app_set_touch_bar as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("touchBar"), app_touch_bar as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setWindowsMenu:"), app_set_windows_menu as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("windowsMenu"), app_windows_menu as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setHelpMenu:"), app_set_help_menu as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("helpMenu"), app_help_menu as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setServicesMenu:"), app_set_services_menu as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("servicesMenu"), app_services_menu as *const c_void, std::ptr::null());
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
        extern "C-unwind" fn dock_tile_size(_: *mut c_void, _: *const c_char) -> obuntu_bridge_cg::CGSize {
            obuntu_bridge_cg::CGSize { width: 128.0, height: 128.0 }
        }
        class_addMethod(dt, intern_sel("size"), dock_tile_size as *const c_void, std::ptr::null());
        class_addMethod(dt, intern_sel("badgeLabel"), dock_tile_badge as *const c_void, std::ptr::null());
        class_addMethod(dt, intern_sel("display"), dock_tile_display as *const c_void, std::ptr::null());
        class_addMethod(dt, intern_sel("contentView"), dock_tile_content_view as *const c_void, std::ptr::null());
        class_addMethod(dt, intern_sel("setContentView:"), dock_tile_set_content_view as *const c_void, std::ptr::null());
        objc_registerClassPair(dt);
    }

    // Register AppKit Services menu classes queried by Chromium/AppKit apps
    extern "C-unwind" fn service_entry_bundle_id(_self: *mut c_void, _sel: *const c_char) -> *mut c_void {
        obuntu_abi_foundation::strings::nsstring_from_str("")
    }
    extern "C-unwind" fn services_menu_noop(_self: *mut c_void, _sel: *const c_char, _a: usize, _b: usize, _c: usize) {}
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
/// Loads the bundle's main nib (`NSMainNibFile`) once, as `NSApplicationMain` does before the
/// first `-run`; its app delegate connection is awoken. Nested `-run` calls (CEF/Chromium
/// shutdown loops) and apps that set their delegate in code are left untouched.
fn instantiate_nib_app_delegate(app: *mut c_void) {
    static MAIN_NIB_LOADED: AtomicBool = AtomicBool::new(false);
    if MAIN_NIB_LOADED.swap(true, Ordering::AcqRel) {
        return;
    }
    let existing = APP_DELEGATE.load(Ordering::Acquire) as *mut c_void;
    let _ = crate::nib::load_main_nib_for_app(app, existing);
    crate::storyboard::load_main_menu_scene();
}

/// The app's own kind of `NSApplication`, if its `Info.plist` names one.
fn principal_class() -> *const ObjcClass {
    use obuntu_abi_foundation::support::{class, send, string, text};
    let name = send(send(class("NSBundle"), "mainBundle", &[]), "objectForInfoDictionaryKey:", &[text("NSPrincipalClass") as usize]);
    let own = string(name).and_then(|n| CString::new(n).ok()).map_or(std::ptr::null(), |n| objc_getClass(n.as_ptr()));
    let app = objc_getClass(c"NSApplication".as_ptr());
    let mut up = own;
    while !up.is_null() && up != app {
        // SAFETY: a class's superclass is a class, or null.
        up = unsafe { (*up).superclass };
    }
    if up.is_null() { std::ptr::null() } else { own }
}

/// Entry point for standard macOS Cocoa binaries (`_NSApplicationMain`).
pub extern "C" fn ns_application_main(_argc: c_int, _argv: *const *const c_char) -> c_int {
    let trace = std::env::var_os("OBUNTU_MAC_TRACE_APP").is_some();
    crate::init_appkit_classes();
    let app = shared_application_for_class(principal_class());
    instantiate_nib_app_delegate(app);
    if trace {
        eprintln!("[appkit] NSApplicationMain app={app:p} delegate={:#x}", APP_DELEGATE.load(Ordering::Acquire));
    }
    objc_msgSend(app, intern_sel("run"), 0, 0, 0, 0);
    0
}
