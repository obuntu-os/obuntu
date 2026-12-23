//! NSApplication, NSApplicationMain, the main event loop, NSRunningApplication and
//! the AppKit half of NSWorkspace.
//!
//! The event loop is the CFRunLoop: `nextEventMatchingMask:` runs the run loop in
//! the requested mode until an NSEvent is queued (input from the window backend,
//! `postEvent:`), so CFRunLoop sources and timers (Chromium's message pump,
//! dispatch's main queue, NSTimer) run exactly as on macOS. A run-loop observer
//! performs the display pass before the loop sleeps.

use super::backend;
use super::event::{self, Ev};
use super::keys;
use super::support::*;
use super::window;
use crate::frameworks::corefoundation::cf::bridge;
use crate::frameworks::objc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

/// Exported `_NSApp` cell. The symbol address is this cell; it holds the application object.
pub static NS_APP: AtomicU64 = AtomicU64::new(0);
static TERMINATING: AtomicBool = AtomicBool::new(false);

pub struct AppState {
    pub delegate: u64,
    pub main_menu: u64,
    pub windows_menu: u64,
    pub services_menu: u64,
    pub help_menu: u64,
    pub policy: i64,
    pub running: bool,
    pub launched: bool,
    pub did_finish: bool,
    pub active: bool,
    pub hidden: bool,
    pub current: u64,
    pub icon: u64,
    pub presentation: u64,
    pub appearance: u64,
    pub modal: Vec<(u64, i64, bool)>,
    pub stop_requested: bool,
    pub windows_need_update: bool,
}
impl Default for AppState {
    fn default() -> Self {
        Self {
            delegate: 0,
            main_menu: 0,
            windows_menu: 0,
            services_menu: 0,
            help_menu: 0,
            policy: 0,
            running: false,
            launched: false,
            did_finish: false,
            active: false,
            hidden: false,
            current: 0,
            icon: 0,
            presentation: 0,
            appearance: 0,
            modal: Vec::new(),
            stop_requested: false,
            windows_need_update: false,
        }
    }
}

pub fn app_state() -> Option<&'static mut AppState> {
    let a = NS_APP.load(Ordering::SeqCst);
    st_of::<AppState>(a, "NSApplication")
}

/// The shared application (created as plain NSApplication when nobody asked yet).
pub fn shared() -> u64 {
    let a = NS_APP.load(Ordering::SeqCst);
    if a != 0 {
        return a;
    }
    unsafe { objc::msg_send(class("NSApplication"), "sharedApplication", &[]) }
}

pub fn delegate() -> u64 {
    app_state().map(|s| s.delegate).unwrap_or(0)
}

pub fn current_event() -> u64 {
    app_state().map(|s| s.current).unwrap_or(0)
}

// ---------------------------------------------------------------------------
// CoreFoundation glue (through the C API, like a Mac program would).

fn cf_fn(name: &str) -> u64 {
    crate::frameworks::corefoundation::resolve(name).unwrap_or(0)
}
fn cf_cell(name: &str) -> u64 {
    let a = cf_fn(name);
    if a == 0 { 0 } else { unsafe { *(a as *const u64) } }
}

#[repr(C)]
struct SourceCtx {
    version: i64,
    info: u64,
    retain: u64,
    release: u64,
    desc: u64,
    equal: u64,
    hash: u64,
    schedule: u64,
    cancel: u64,
    perform: Option<extern "C" fn(u64)>,
}

struct Loop {
    rl: u64,
    wake_src: u64,
}
static LOOP: OnceLock<Loop> = OnceLock::new();
static DISPLAY_PENDING: AtomicBool = AtomicBool::new(false);

extern "C" fn wake_perform(_: u64) {}

extern "C" fn before_waiting(_obs: u64, _activity: u64, _info: u64) {
    if DISPLAY_PENDING.swap(false, Ordering::SeqCst) {
        window::display_pending();
    }
    backend::flush();
}

/// Set up the main run loop hooks (idempotent; must run on the main thread).
pub fn ensure_loop() -> &'static Loop {
    LOOP.get_or_init(|| {
        let get_main: extern "C" fn() -> u64 = unsafe { std::mem::transmute(cf_fn("_CFRunLoopGetMain")) };
        let rl = get_main();
        let common = cf_cell("_kCFRunLoopCommonModes");
        let add_common: extern "C" fn(u64, u64) = unsafe { std::mem::transmute(cf_fn("_CFRunLoopAddCommonMode")) };
        for m in ["NSEventTrackingRunLoopMode", "NSModalPanelRunLoopMode"] {
            add_common(rl, ns_kept(m));
        }
        let create: extern "C" fn(u64, i64, *const SourceCtx) -> u64 = unsafe { std::mem::transmute(cf_fn("_CFRunLoopSourceCreate")) };
        let ctx = SourceCtx { version: 0, info: 0, retain: 0, release: 0, desc: 0, equal: 0, hash: 0, schedule: 0, cancel: 0, perform: Some(wake_perform) };
        let src = create(0, -1, &ctx);
        let add_src: extern "C" fn(u64, u64, u64) = unsafe { std::mem::transmute(cf_fn("_CFRunLoopAddSource")) };
        add_src(rl, src, common);
        let obs_create: extern "C" fn(u64, u64, u8, i64, extern "C" fn(u64, u64, u64), u64) -> u64 = unsafe { std::mem::transmute(cf_fn("_CFRunLoopObserverCreate")) };
        let obs = obs_create(0, 0x20 | 0x80, 1, 2_000_000, before_waiting, 0);
        let add_obs: extern "C" fn(u64, u64, u64) = unsafe { std::mem::transmute(cf_fn("_CFRunLoopAddObserver")) };
        add_obs(rl, obs, common);
        backend::attach_to_run_loop(rl, common);
        Loop { rl, wake_src: src }
    })
}

/// Wake the main run loop (any thread).
pub fn wake() {
    let Some(l) = LOOP.get() else { return };
    let signal: extern "C" fn(u64) = unsafe { std::mem::transmute(cf_fn("_CFRunLoopSourceSignal")) };
    let wakeup: extern "C" fn(u64) = unsafe { std::mem::transmute(cf_fn("_CFRunLoopWakeUp")) };
    signal(l.wake_src);
    wakeup(l.rl);
}

pub fn schedule_display() {
    if !DISPLAY_PENDING.swap(true, Ordering::SeqCst) {
        if let Some(l) = LOOP.get() {
            let wakeup: extern "C" fn(u64) = unsafe { std::mem::transmute(cf_fn("_CFRunLoopWakeUp")) };
            wakeup(l.rl);
        }
    }
}

fn run_loop_once(mode: u64, seconds: f64) -> i32 {
    let run: extern "C" fn(u64, f64, u8) -> i32 = unsafe { std::mem::transmute(cf_fn("_CFRunLoopRunInMode")) };
    run(mode, seconds, 1)
}

/// Default mode string object.
fn default_mode() -> u64 {
    cf_cell("_kCFRunLoopDefaultMode")
}

/// Core of `nextEventMatchingMask:untilDate:inMode:dequeue:`.
pub fn next_event(mask: u64, until_abs: f64, mode: u64, dequeue: bool) -> u64 {
    ensure_loop();
    let mode = if mode == 0 { default_mode() } else { mode };
    let mask = if mask == 0 { u64::MAX } else { mask };
    static LAST_HOSTED_FRAME: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    loop {
        if crate::frameworks::quartzcore::poll_hosted_updates() {
            *LAST_HOSTED_FRAME.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
            window::invalidate_all_visible();
        }
        if DISPLAY_PENDING.swap(false, Ordering::SeqCst) {
            window::display_pending();
        }
        backend::dispatch_pending();
        // Work queued by the last handler gets its turn even while events keep coming.
        if dequeue && crate::frameworks::dispatch::has_main_queue_jobs() {
            run_loop_once(mode, 0.0);
        }
        let ev = if dequeue { event::take(mask) } else { event::peek(mask) };
        if ev != 0 {
            if !dequeue {
                return ev;
            }
            objc::push_autorelease(ev);
            let ev2 = event::run_monitors(ev);
            if ev2 == 0 {
                continue;
            }
            if let Some(s) = app_state() {
                let old = s.current;
                s.current = ev2;
                retain_obj(ev2);
                release_obj(old);
            }
            return ev2;
        }
        let now = bridge::date_now();
        let remain = until_abs - now;
        if remain <= 0.0 {
            // One non-blocking pass so sources still get serviced.
            run_loop_once(mode, 0.0);
            let ev = if dequeue { event::take(mask) } else { event::peek(mask) };
            if ev != 0 {
                if dequeue {
                    objc::push_autorelease(ev);
                }
                return ev;
            }
            return 0;
        }
        if TERMINATING.load(Ordering::SeqCst) {
            return 0;
        }
        let wait_cap = if crate::frameworks::quartzcore::has_hosted_layers() {
            let idle = LAST_HOSTED_FRAME
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .map(|t| t.elapsed())
                .unwrap_or(std::time::Duration::from_secs(10));
            if idle < std::time::Duration::from_millis(250) {
                0.004
            } else if idle < std::time::Duration::from_secs(1) {
                0.016
            } else {
                0.040
            }
        } else {
            1.0e10
        };
        run_loop_once(mode, remain.min(wait_cap));
    }
}

fn date_abs(date: u64) -> f64 {
    if date == 0 {
        return bridge::date_now();
    }
    let f = unsafe { get_f(date, "timeIntervalSinceReferenceDate") };
    if f.is_finite() { f } else { f64::MAX }
}

// ---------------------------------------------------------------------------
// Launch, activation, termination

const LAUNCH_SUBTYPE: i64 = 0x0b0b;

pub fn finish_launching(app: u64) {
    let Some(s) = app_state() else { return };
    if s.launched {
        return;
    }
    s.launched = true;
    ensure_loop();
    backend::init();
    let d = s.delegate;
    notify(d, "applicationWillFinishLaunching:", "NSApplicationWillFinishLaunchingNotification", app);
    // On macOS, finishLaunching completes launch notification synchronously before returning.
    did_finish_launching();
}

fn did_finish_launching() {
    let app = shared();
    let Some(s) = app_state() else { return };
    if s.did_finish {
        return;
    }
    s.did_finish = true;
    let d = s.delegate;
    // Documents and URLs given on the command line.
    let args: Vec<String> = std::env::args().skip(3).filter(|a| !a.starts_with('-')).collect();
    if !args.is_empty() && d != 0 {
        let urls: Vec<String> = args.iter().filter(|a| a.contains("://")).cloned().collect();
        if !urls.is_empty() && responds(d, "application:openURLs:") {
            let objs: Vec<u64> = urls.iter().map(|u| unsafe { objc::msg_send(class("NSURL"), "URLWithString:", &[ns(u)]) }).filter(|o| *o != 0).collect();
            unsafe { objc::msg_send(d, "application:openURLs:", &[app, array_of(&objs)]) };
        }
    }
    notify(d, "applicationDidFinishLaunching:", "NSApplicationDidFinishLaunchingNotification", app);
    activate(app);
    // Document-based apps (e.g. Sketch) open their welcome/untitled document via
    // applicationShouldOpenUntitledFile: / applicationOpenUntitledFile: or NSDocumentController
    // when launched with no file arguments and no window already visible.
    if args.is_empty() && window::all().is_empty() {
        let should_open = if d != 0 && responds(d, "applicationShouldOpenUntitledFile:") {
            unsafe { objc::msg_send(d, "applicationShouldOpenUntitledFile:", &[app]) & 0xff != 0 }
        } else {
            d != 0 && responds(d, "applicationOpenUntitledFile:")
        };
        if should_open {
            let opened = if d != 0 && responds(d, "applicationOpenUntitledFile:") {
                unsafe { objc::msg_send(d, "applicationOpenUntitledFile:", &[app]) & 0xff != 0 }
            } else {
                false
            };
            if !opened {
                let dc_cls = class("NSDocumentController");
                if dc_cls != 0 {
                    let dc = unsafe { objc::msg_send(dc_cls, "sharedDocumentController", &[]) };
                    if dc != 0 && responds(dc, "openUntitledDocumentAndDisplay:error:") {
                        let mut err: u64 = 0;
                        unsafe {
                            objc::msg_send(
                                dc,
                                "openUntitledDocumentAndDisplay:error:",
                                &[1, &mut err as *mut u64 as u64],
                            );
                        }
                    }
                }
            }
        }
    }
}

fn activate(app: u64) {
    let Some(s) = app_state() else { return };
    if s.active {
        return;
    }
    let d = s.delegate;
    notify(d, "applicationWillBecomeActive:", "NSApplicationWillBecomeActiveNotification", app);
    if let Some(s) = app_state() {
        s.active = true;
    }
    notify(d, "applicationDidBecomeActive:", "NSApplicationDidBecomeActiveNotification", app);
    crate::frameworks::swift::swiftui::schedule_recompute_all();
}

/// SwiftUI `ScenePhase` of the app as its tag (`background` 0, `inactive` 1, `active` 2): active
/// while the app is frontmost, inactive while it has a visible window but no focus, and
/// background when hidden or windowless.
pub fn scene_phase() -> u8 {
    let Some(s) = app_state() else { return 0 };
    let visible = !s.hidden && window::all().into_iter().any(|w| window::ws(w).map(|ws| ws.visible).unwrap_or(false));
    match (visible, s.active) {
        (false, _) => 0,
        (true, false) => 1,
        (true, true) => 2,
    }
}

fn deactivate(app: u64) {
    let Some(s) = app_state() else { return };
    if !s.active {
        return;
    }
    let d = s.delegate;
    notify(d, "applicationWillResignActive:", "NSApplicationWillResignActiveNotification", app);
    if let Some(s) = app_state() {
        s.active = false;
    }
    notify(d, "applicationDidResignActive:", "NSApplicationDidResignActiveNotification", app);
    crate::frameworks::swift::swiftui::schedule_recompute_all();
}

pub fn activate_for_window() {
    let a = NS_APP.load(Ordering::SeqCst);
    if a != 0 && app_state().map(|s| s.did_finish).unwrap_or(false) {
        activate(a);
    }
}
pub fn activate_from_backend() {
    let a = NS_APP.load(Ordering::SeqCst);
    if a != 0 {
        activate(a);
    }
}
pub fn deactivate_from_backend() {
    let a = NS_APP.load(Ordering::SeqCst);
    if a != 0 {
        deactivate(a);
    }
}
pub fn window_became_key(_win: u64) {}
pub fn window_closed(win: u64) {
    if let Some(s) = app_state() {
        for m in s.modal.iter_mut() {
            if m.0 == win && !m.2 {
                m.1 = -1001; // NSModalResponseAbort
                m.2 = true;
            }
        }
    }
    let app = NS_APP.load(Ordering::SeqCst);
    if app == 0 {
        return;
    }
    let d = delegate();
    let any_visible = window::all().into_iter().any(|w| window::ws(w).map(|s| s.visible).unwrap_or(false));
    if !any_visible && d != 0 && responds(d, "applicationShouldTerminateAfterLastWindowClosed:") {
        if unsafe { objc::msg_send(d, "applicationShouldTerminateAfterLastWindowClosed:", &[app]) } & 0xff != 0 {
            unsafe { objc::msg_send(app, "terminate:", &[0]) };
        }
    }
}

/// Called when the Wayland compositor closes the app's last visible window.
/// On Linux/Hyprland there is no macOS top menu bar to Cmd+Q hidden apps, so cleanly
/// invoke `[NSApp terminate:]` unless `OBUNTU_MAC_KEEP_IN_BACKGROUND=1` is set.
pub fn terminate_after_compositor_close() {
    if TERMINATING.load(Ordering::SeqCst) || std::env::var_os("OBUNTU_MAC_KEEP_IN_BACKGROUND").is_some() {
        return;
    }
    let app = NS_APP.load(Ordering::SeqCst);
    if app == 0 {
        return;
    }
    unsafe { objc::msg_send(app, "terminate:", &[0]) };
}

fn really_terminate(app: u64) -> ! {
    TERMINATING.store(true, Ordering::SeqCst);
    let d = delegate();
    notify(d, "applicationWillTerminate:", "NSApplicationWillTerminateNotification", app);
    extern "C" {
        fn exit(code: i32) -> !;
    }
    unsafe { exit(0) }
}

// ---------------------------------------------------------------------------
// Dispatch

fn send_event(app: u64, ev: u64) {
    let Some(e) = event::get(ev) else { return };
    match e.ty {
        event::APP_KIT_DEFINED if e.subtype == LAUNCH_SUBTYPE => did_finish_launching(),
        event::APP_KIT_DEFINED | event::APPLICATION_DEFINED | event::SYSTEM_DEFINED | event::PERIODIC => {}
        event::KEY_DOWN => {
            let kw = window::key_window();
            if e.mods & (keys::COMMAND | keys::CONTROL) != 0 || keys::function_chars(e.key).is_some() {
                if kw != 0 && unsafe { objc::msg_send(kw, "performKeyEquivalent:", &[ev]) } != 0 {
                    return;
                }
                let menu = app_state().map(|s| s.main_menu).unwrap_or(0);
                if menu != 0 && e.mods & (keys::COMMAND | keys::CONTROL) != 0 && unsafe { objc::msg_send(menu, "performKeyEquivalent:", &[ev]) } != 0 {
                    return;
                }
            }
            let target = if kw != 0 { kw } else { event_window(&e) };
            if target != 0 {
                unsafe { objc::msg_send(target, "sendEvent:", &[ev]) };
            }
        }
        event::KEY_UP | event::FLAGS_CHANGED => {
            let kw = window::key_window();
            let target = if kw != 0 { kw } else { event_window(&e) };
            if target != 0 {
                unsafe { objc::msg_send(target, "sendEvent:", &[ev]) };
            }
        }
        _ => {
            let w = event_window(&e);
            if w != 0 && !window::ws(w).map(|s| s.ignores_mouse).unwrap_or(false) {
                unsafe { objc::msg_send(w, "sendEvent:", &[ev]) };
            }
        }
    }
    let _ = app;
}

fn event_window(e: &Ev) -> u64 {
    let w = event::window_of(e);
    // Only an event for no window in particular goes to the key window.
    if w != 0 || e.window != 0 || e.window_number > 0 { w } else { window::key_window() }
}

/// Deliver every queued event now (used by tests and nested loops).
pub fn dispatch_pending() {
    let app = shared();
    for _ in 0..10000 {
        let ev = event::take(u64::MAX);
        if ev == 0 {
            break;
        }
        objc::push_autorelease(ev);
        let ev = event::run_monitors(ev);
        if ev != 0 {
            unsafe { objc::msg_send(app, "sendEvent:", &[ev]) };
        }
    }
}

// ---------------------------------------------------------------------------
// Action dispatch

/// The object that would receive `action` (responder chain of the key window, then the
/// main window, the app and its delegate).
pub fn target_for_action(app: u64, action: u64, to: u64) -> u64 {
    if action == 0 {
        return 0;
    }
    let responds_sel = |o: u64| o != 0 && unsafe { objc::msg_send(o, "respondsToSelector:", &[action]) } != 0;
    if to != 0 {
        return if responds_sel(to) { to } else { 0 };
    }
    let mut chain = Vec::new();
    for w in [window::key_window(), window::main_window()] {
        if w == 0 || chain.contains(&w) {
            continue;
        }
        let mut r = window::first_responder(w);
        for _ in 0..128 {
            if r == 0 || chain.contains(&r) {
                break;
            }
            chain.push(r);
            r = unsafe { objc::msg_send(r, "nextResponder", &[]) };
        }
        if !chain.contains(&w) {
            chain.push(w);
        }
        let wd = window::ws(w).map(|s| s.delegate).unwrap_or(0);
        if wd != 0 {
            chain.push(wd);
        }
        let wc = window::ws(w).map(|s| s.controller).unwrap_or(0);
        if wc != 0 {
            chain.push(wc);
        }
    }
    chain.push(app);
    let d = delegate();
    if d != 0 {
        chain.push(d);
    }
    chain.into_iter().find(|o| responds_sel(*o)).unwrap_or(0)
}

pub fn send_action(action: u64, to: u64, from: u64) -> bool {
    let app = shared();
    let t = target_for_action(app, action, to);
    if t == 0 {
        return false;
    }
    unsafe { objc::msg_send_sel(t, action, &[from]) };
    true
}

// ---------------------------------------------------------------------------
// Modal loops

pub fn run_modal(win: u64) -> i64 {
    let app = shared();
    if let Some(s) = app_state() {
        s.modal.push((win, 0, false));
    }
    if win != 0 {
        unsafe { objc::msg_send(win, "makeKeyAndOrderFront:", &[0]) };
    }
    let mode = ns_kept("NSModalPanelRunLoopMode");
    loop {
        let done = app_state().and_then(|s| s.modal.last().map(|m| m.2)).unwrap_or(true);
        if done || TERMINATING.load(Ordering::SeqCst) {
            break;
        }
        let pool = objc::pool_push_token();
        let ev = next_event(u64::MAX, bridge::date_now() + 0.25, mode, true);
        if ev != 0 {
            unsafe { objc::msg_send(app, "sendEvent:", &[ev]) };
        }
        objc::pool_pop_token(pool);
    }
    let code = app_state().and_then(|s| s.modal.pop()).map(|m| m.1).unwrap_or(0);
    code
}

/// True once the app has started quitting.
pub fn terminating() -> bool {
    TERMINATING.load(Ordering::SeqCst)
}

/// The app's name, as its menus and alerts show it.
pub fn app_name_pub() -> String {
    app_name()
}

pub fn stop_modal(code: i64) {
    if let Some(s) = app_state() {
        if let Some(m) = s.modal.last_mut() {
            m.1 = code;
            m.2 = true;
        }
    }
    wake();
}

// ---------------------------------------------------------------------------
// Registration

pub fn register() {
    let _ = sub("NSApplication", "NSResponder")
        .meta("sharedApplication", a_shared as *const (), "@@:")
        .meta("detachDrawingThread:toTarget:withObject:", a_detach as *const (), "v@::@@")
        .inst("init", a_init as *const (), "@@:")
        .inst("setDelegate:", a_set_del as *const (), "v@:@")
        .inst("registerUserInterfaceItemSearchHandler:", a_reg_search as *const (), "v@:@")
        .inst("unregisterUserInterfaceItemSearchHandler:", a_unreg_search as *const (), "v@:@")
        .inst("delegate", a_del as *const (), "@@:")
        .inst("setActivationPolicy:", a_set_policy as *const (), "B@:q")
        .inst("activationPolicy", a_policy as *const (), "q@:")
        .inst("activateIgnoringOtherApps:", a_activate as *const (), "v@:B")
        .inst("activate", a_activate0 as *const (), "v@:")
        .inst("deactivate", a_deactivate as *const (), "v@:")
        .inst("isActive", a_active as *const (), "B@:")
        .inst("isHidden", a_hidden as *const (), "B@:")
        .inst("hide:", a_hide as *const (), "v@:@")
        .inst("unhide:", a_unhide as *const (), "v@:@")
        .inst("unhideWithoutActivation", a_unhide0 as *const (), "v@:")
        .inst("run", a_run as *const (), "v@:")
        .inst("finishLaunching", a_finish as *const (), "v@:")
        .inst("isRunning", a_running as *const (), "B@:")
        .inst("stop:", a_stop as *const (), "v@:@")
        .inst("terminate:", a_terminate as *const (), "v@:@")
        .inst("_documentController:didReviewAll:contextInfo:", a_did_review as *const (), "v@:@B^v")
        .inst("replyToApplicationShouldTerminate:", a_reply_terminate as *const (), "v@:B")
        .inst("setMainMenu:", a_set_menu as *const (), "v@:@")
        .inst("mainMenu", a_menu as *const (), "@@:")
        .inst("setWindowsMenu:", a_set_windows_menu as *const (), "v@:@")
        .inst("windowsMenu", a_windows_menu as *const (), "@@:")
        .inst("setServicesMenu:", a_set_services_menu as *const (), "v@:@")
        .inst("servicesMenu", a_services_menu as *const (), "@@:")
        .inst("registerServicesMenuSendTypes:returnTypes:", a_reg_services as *const (), "v@:@@")
        .inst("servicesProvider", a_services_provider as *const (), "@@:")
        .inst("setServicesProvider:", a_set_services_provider as *const (), "v@:@")
        .inst("validRequestorForSendType:returnType:", ret_zero2 as *const (), "@@:@@")
        .inst("orderFrontStandardAboutPanel:", nop1 as *const (), "v@:@")
        .inst("orderFrontStandardAboutPanelWithOptions:", nop1 as *const (), "v@:@")
        .inst("orderFrontColorPanel:", nop1 as *const (), "v@:@")
        .inst("orderFrontCharacterPalette:", nop1 as *const (), "v@:@")
        .inst("hideOtherApplications:", nop1 as *const (), "v@:@")
        .inst("unhideAllApplications:", nop1 as *const (), "v@:@")
        .inst("preventWindowOrdering", nop as *const (), "v@:")
        .inst("cancelUserAttentionRequest:", nop1 as *const (), "v@:q")
        .inst("isRegisteredForRemoteNotifications", ret_no as *const (), "B@:")
        .inst("registerForRemoteNotifications", nop as *const (), "v@:")
        .inst("unregisterForRemoteNotifications", nop as *const (), "v@:")
        .inst("enabledRemoteNotificationTypes", ret_zero as *const (), "Q@:")
        .inst("setHelpMenu:", a_set_help_menu as *const (), "v@:@")
        .inst("helpMenu", a_help_menu as *const (), "@@:")
        .inst("windows", a_windows as *const (), "@@:")
        .inst("orderedWindows", a_ordered as *const (), "@@:")
        .inst("keyWindow", a_key as *const (), "@@:")
        .inst("mainWindow", a_main as *const (), "@@:")
        .inst("windowWithWindowNumber:", a_by_num as *const (), "@@:q")
        .inst("makeWindowsPerform:inOrder:", a_make_windows_perform as *const (), "@@::B")
        .inst("enumerateWindowsWithOptions:usingBlock:", a_enum_windows as *const (), "v@:q@?")
        .inst("dockTile", a_dock as *const (), "@@:")
        .inst("setApplicationIconImage:", a_set_icon as *const (), "v@:@")
        .inst("applicationIconImage", a_icon as *const (), "@@:")
        .inst("currentEvent", a_current as *const (), "@@:")
        .inst("nextEventMatchingMask:untilDate:inMode:dequeue:", a_next as *const (), "@@:Q@@B")
        .inst("sendEvent:", a_send as *const (), "v@:@")
        .inst("isHandlingSendEvent", a_is_handling_send_event as *const (), "B@:")
        .inst("setHandlingSendEvent:", a_set_handling_send_event as *const (), "v@:B")
        .inst("postEvent:atStart:", a_post as *const (), "v@:@B")
        .inst("discardEventsMatchingMask:beforeEvent:", a_discard as *const (), "v@:Q@")
        .inst("sendAction:to:from:", a_send_action as *const (), "B@::@@")
        .inst("targetForAction:", a_target1 as *const (), "@@::")
        .inst("targetForAction:to:from:", a_target3 as *const (), "@@::@@")
        .inst("tryToPerform:with:", a_try as *const (), "B@::@")
        .inst("setWindowsNeedUpdate:", a_need_update as *const (), "v@:B")
        .inst("updateWindows", a_update as *const (), "v@:")
        .inst("requestUserAttention:", a_attention as *const (), "q@:Q")
        .inst("setPresentationOptions:", a_set_presentation as *const (), "v@:Q")
        .inst("presentationOptions", a_presentation as *const (), "Q@:")
        .inst("currentSystemPresentationOptions", a_presentation as *const (), "Q@:")
        .inst("effectiveAppearance", a_eff_appearance as *const (), "@@:")
        .inst("appearance", a_appearance as *const (), "@@:")
        .inst("setAppearance:", a_set_appearance as *const (), "v@:@")
        .inst("runModalForWindow:", a_run_modal as *const (), "q@:@")
        .inst("stopModal", a_stop_modal as *const (), "v@:")
        .inst("stopModalWithCode:", a_stop_modal_code as *const (), "v@:q")
        .inst("abortModal", a_stop_modal as *const (), "v@:")
        .inst("modalWindow", a_modal_window as *const (), "@@:")
        .inst("beginModalSessionForWindow:", a_begin_session as *const (), "^v@:@")
        .inst("runModalSession:", a_run_session as *const (), "q@:^v")
        .inst("endModalSession:", a_end_session as *const (), "v@:^v")
        .inst("beginSheet:modalForWindow:modalDelegate:didEndSelector:contextInfo:", a_begin_sheet as *const (), "v@:@@@:^v")
        .inst("endSheet:", a_end_sheet as *const (), "v@:@")
        .inst("endSheet:returnCode:", a_end_sheet_code as *const (), "v@:@q")
        .inst("arrangeInFront:", nop1 as *const (), "v@:@")
        .inst("miniaturizeAll:", nop1 as *const (), "v@:@")
        .inst("isFullKeyboardAccessEnabled", ret_no as *const (), "B@:")
        .inst("userInterfaceLayoutDirection", ret_zero as *const (), "q@:")
        .inst("occlusionState", a_occlusion as *const (), "Q@:")
        .inst("isProtectedDataAvailable", ret_yes as *const (), "B@:")
        .inst("setAccessibilityRoleDescription:", nop1 as *const (), "v@:@")
        .inst("accessibilityRoleDescription", a_ax_role_desc as *const (), "@@:")
        .inst("accessibilityRole", a_ax_role as *const (), "@@:")
        .inst("setAccessibilityTitle:", nop1 as *const (), "v@:@")
        .inst("accessibilityAttributeNames", a_ax_attr_names as *const (), "@@:")
        .inst("accessibilityAttributeValue:", a_ax_attr_val as *const (), "@@:@")
        .inst("accessibilityIsAttributeSettable:", a_ax_attr_settable as *const (), "B@:@")
        .inst("accessibilitySetValue:forAttribute:", a_ax_set_attr as *const (), "v@:@@")
        .inst("accessibilityIsIgnored", ret_no as *const (), "B@:")
        .inst("accessibilityActionNames", a_ax_empty_arr as *const (), "@@:")
        .inst("accessibilityPerformAction:", nop1 as *const (), "v@:@")
        .inst("accessibilityFocusedUIElement", a_ax_focused as *const (), "@@:")
        .inst("accessibilityHitTest:", a_ax_hit as *const (), "@@:{CGPoint=dd}")
        .inst("orderedDocuments", a_ordered_docs as *const (), "@@:");

    let ns_obj = class("NSObject");
    if ns_obj != 0 {
        objc::add_method(ns_obj, "accessibilityAttributeNames", a_ax_empty_arr as *const () as u64, "@@:", false);
        objc::add_method(ns_obj, "accessibilityAttributeValue:", obj_ax_attr_val as *const () as u64, "@@:@", false);
        objc::add_method(ns_obj, "accessibilityIsAttributeSettable:", ret_no as *const () as u64, "B@:@", false);
        objc::add_method(ns_obj, "accessibilitySetValue:forAttribute:", a_ax_nop2 as *const () as u64, "v@:@@", false);
        objc::add_method(ns_obj, "accessibilityIsIgnored", ret_yes as *const () as u64, "B@:", false);
        objc::add_method(ns_obj, "accessibilityActionNames", a_ax_empty_arr as *const () as u64, "@@:", false);
        objc::add_method(ns_obj, "accessibilityPerformAction:", nop1 as *const () as u64, "v@:@", false);
        objc::add_method(ns_obj, "accessibilityFocusedUIElement", ret_zero as *const () as u64, "@@:", false);
        for (get_sel, set_sel) in [
            ("accessibilityIdentifier", "setAccessibilityIdentifier:"),
            ("accessibilityLabel", "setAccessibilityLabel:"),
            ("accessibilityTitle", "setAccessibilityTitle:"),
            ("accessibilityHelp", "setAccessibilityHelp:"),
            ("accessibilityRole", "setAccessibilityRole:"),
            ("accessibilityRoleDescription", "setAccessibilityRoleDescription:"),
            ("accessibilitySubrole", "setAccessibilitySubrole:"),
            ("accessibilityValue", "setAccessibilityValue:"),
            ("accessibilityParent", "setAccessibilityParent:"),
            ("accessibilityChildren", "setAccessibilityChildren:"),
            ("accessibilityTitleUIElement", "setAccessibilityTitleUIElement:"),
            ("accessibilityLinkedUIElements", "setAccessibilityLinkedUIElements:"),
            ("accessibilityWindow", "setAccessibilityWindow:"),
            ("accessibilityTopLevelUIElement", "setAccessibilityTopLevelUIElement:"),
        ] {
            objc::add_method(ns_obj, get_sel, obj_ax_prop_get as *const () as u64, "@@:", false);
            objc::add_method(ns_obj, set_sel, obj_ax_prop_set as *const () as u64, "v@:@", false);
        }
        for (get_sel, is_sel, set_sel) in [
            ("accessibilityElement", "isAccessibilityElement", "setAccessibilityElement:"),
            ("accessibilityEnabled", "isAccessibilityEnabled", "setAccessibilityEnabled:"),
            ("accessibilityFocused", "isAccessibilityFocused", "setAccessibilityFocused:"),
            ("accessibilityHidden", "isAccessibilityHidden", "setAccessibilityHidden:"),
            ("accessibilitySelected", "isAccessibilitySelected", "setAccessibilitySelected:"),
        ] {
            objc::add_method(ns_obj, get_sel, obj_ax_bool_get as *const () as u64, "B@:", false);
            objc::add_method(ns_obj, is_sel, obj_ax_bool_get as *const () as u64, "B@:", false);
            objc::add_method(ns_obj, set_sel, obj_ax_bool_set as *const () as u64, "v@:B", false);
        }
    }

    let _ = sub("NSDocument", "NSObject")
        .inst("init", doc_init as *const (), "@@:")
        .inst("initWithType:error:", doc_init_type as *const (), "@@:@^@")
        .inst("initWithContentsOfURL:ofType:error:", doc_init_url as *const (), "@@:@@^@")
        .inst("fileURL", doc_file_url as *const (), "@@:")
        .inst("setFileURL:", doc_set_file_url as *const (), "v@:@")
        .inst("fileType", doc_file_type as *const (), "@@:")
        .inst("setFileType:", doc_set_file_type as *const (), "v@:@")
        .inst("displayName", doc_display_name as *const (), "@@:")
        .inst("setDisplayName:", doc_set_display_name as *const (), "v@:@")
        .inst("windowControllers", doc_wcs as *const (), "@@:")
        .inst("addWindowController:", doc_add_wc as *const (), "v@:@")
        .inst("removeWindowController:", doc_rm_wc as *const (), "v@:@")
        .inst("makeWindowControllers", nop as *const (), "v@:")
        .inst("showWindows", doc_show_windows as *const (), "v@:")
        .inst("close", doc_close as *const (), "v@:");

    let _ = sub("NSDocumentController", "NSObject")
        .meta("sharedDocumentController", dc_shared as *const (), "@@:")
        .inst("init", dc_init as *const (), "@@:")
        .inst("initWithCoder:", dc_init_coder as *const (), "@@:@")
        .inst("documents", dc_docs as *const (), "@@:")
        .inst("currentDocument", dc_current as *const (), "@@:")
        .inst("addDocument:", dc_add as *const (), "v@:@")
        .inst("removeDocument:", dc_rm as *const (), "v@:@")
        .inst("noteNewRecentDocumentURL:", nop1 as *const (), "v@:@")
        .inst("recentDocumentURLs", dc_empty_arr as *const (), "@@:")
        .inst("clearRecentDocuments:", nop1 as *const (), "v@:@")
        .inst("autosavingDelay", dc_zero_f as *const (), "d@:")
        .inst("setAutosavingDelay:", nop1 as *const (), "v@:d")
        .inst("defaultType", dc_default_type as *const (), "@@:")
        .inst("documentClassNames", dc_doc_class_names as *const (), "@@:")
        .inst("documentClassForType:", dc_doc_class_for_type as *const (), "#@:@")
        .inst("makeUntitledDocumentOfType:error:", dc_make_untitled as *const (), "@@:@^@")
        .inst("openUntitledDocumentAndDisplay:error:", dc_open_untitled as *const (), "@@:B^@");

    let _ = sub("NSSpeechSynthesizer", "NSObject")
        .meta("defaultVoice", ss_default_voice as *const (), "@@:")
        .meta("availableVoices", ss_available_voices as *const (), "@@:")
        .meta("attributesForVoice:", ss_attributes_for_voice as *const (), "@@:@")
        .meta("isAnyApplicationSpeaking", ret_no as *const (), "B@:")
        .inst("init", ss_init as *const (), "@@:")
        .inst("initWithVoice:", ss_init_voice as *const (), "@@:@")
        .inst("startSpeakingString:", ss_start as *const (), "B@:@")
        .inst("startSpeakingString:toURL:", ss_start2 as *const (), "B@:@@")
        .inst("stopSpeaking", ss_stop as *const (), "v@:")
        .inst("stopSpeakingAtBoundary:", ss_stop_b as *const (), "v@:Q")
        .inst("pauseSpeakingAtBoundary:", ss_pause_b as *const (), "v@:Q")
        .inst("continueSpeaking", ss_continue as *const (), "v@:")
        .inst("isSpeaking", ss_is_speaking as *const (), "B@:")
        .inst("delegate", ss_delegate as *const (), "@@:")
        .inst("setDelegate:", ss_set_delegate as *const (), "v@:@")
        .inst("voice", ss_voice as *const (), "@@:")
        .inst("setVoice:", ss_set_voice as *const (), "B@:@")
        .inst("rate", ss_rate as *const (), "f@:")
        .inst("setRate:", ss_set_rate as *const (), "v@:f")
        .inst("volume", ss_volume as *const (), "f@:")
        .inst("setVolume:", ss_set_volume as *const (), "v@:f")
        .inst("usesFeedbackWindow", ret_no as *const (), "B@:")
        .inst("setUsesFeedbackWindow:", nop1 as *const (), "v@:B")
        .inst("objectForProperty:error:", ss_obj_prop as *const (), "@@:@^@")
        .inst("setObject:forProperty:error:", ss_set_obj_prop as *const (), "B@:@@^@");
    super::screen::touch();

    let _ = root("NSController")
        .inst("init", udc_init as *const (), "@@:")
        .inst("isEditing", ret_no as *const (), "B@:")
        .inst("commitEditing", ret_yes as *const (), "B@:")
        .inst("discardEditing", nop as *const (), "v@:");

    let _ = sub("NSUserDefaultsController", "NSController")
        .meta("sharedUserDefaultsController", udc_shared as *const (), "@@:")
        .inst("initWithDefaults:initialValues:", udc_init_with as *const (), "@@:@@")
        .inst("defaults", udc_defaults as *const (), "@@:")
        .inst("values", udc_defaults as *const (), "@@:")
        .inst("initialValues", udc_initial as *const (), "@@:")
        .inst("setInitialValues:", udc_set_initial as *const (), "v@:@")
        .inst("appliesImmediately", ret_yes as *const (), "B@:")
        .inst("setAppliesImmediately:", nop1 as *const (), "v@:B")
        .inst("hasUnappliedChanges", ret_no as *const (), "B@:")
        .inst("revert:", nop1 as *const (), "v@:@")
        .inst("revertToInitialValues:", nop1 as *const (), "v@:@")
        .inst("save:", nop1 as *const (), "v@:@");

    let _ = root("NSRunningApplication")
        .meta("currentApplication", r_current as *const (), "@@:")
        .meta("runningApplicationsWithBundleIdentifier:", r_with_id as *const (), "@@:@")
        .meta("runningApplicationWithProcessIdentifier:", r_with_pid as *const (), "@@:i")
        .inst("bundleIdentifier", r_bundle as *const (), "@@:")
        .inst("localizedName", r_name as *const (), "@@:")
        .inst("isActive", r_active as *const (), "B@:")
        .inst("isHidden", r_hidden as *const (), "B@:")
        .inst("isTerminated", ret_no as *const (), "B@:")
        .inst("isFinishedLaunching", ret_yes as *const (), "B@:")
        .inst("activationPolicy", r_policy as *const (), "q@:")
        .inst("processIdentifier", r_pid as *const (), "i@:")
        .inst("executableURL", r_exec_url as *const (), "@@:")
        .inst("bundleURL", r_bundle_url as *const (), "@@:")
        .inst("executableArchitecture", r_arch as *const (), "q@:")
        .inst("launchDate", r_launch_date as *const (), "@@:")
        .inst("activateWithOptions:", r_activate as *const (), "B@:Q")
        .inst("activateFromApplication:options:", r_activate2 as *const (), "B@:@Q")
        .inst("terminate", r_terminate as *const (), "B@:")
        .inst("forceTerminate", r_terminate as *const (), "B@:");

    let ws = class("NSWorkspace");
    if ws != 0 {
        let add = |n: &str, f: *const (), t: &str| {
            objc::add_method(ws, n, f as u64, t, false);
        };
        add("notificationCenter", ws_notes as *const (), "@@:");
        add("runningApplications", ws_running as *const (), "@@:");
        add("frontmostApplication", ws_front as *const (), "@@:");
        add("menuBarOwningApplication", ws_front as *const (), "@@:");
        add("URLForApplicationWithBundleIdentifier:", ws_app_url as *const (), "@@:@");
        add("URLForApplicationToOpenURL:", ws_app_for_url as *const (), "@@:@");
        add("URLsForApplicationsToOpenURL:", ws_apps_for_url as *const (), "@@:@");
        add("URLForApplicationToOpenContentType:", ws_app_for_uttype as *const (), "@@:@");
        add("URLsForApplicationsToOpenContentType:", ws_apps_for_uttype as *const (), "@@:@");
        add("setDefaultApplicationAtURL:toOpenURLsWithScheme:completionHandler:", ws_set_default_scheme as *const (), "v@:@@?");
        add("absolutePathForAppBundleWithIdentifier:", ws_app_url as *const (), "@@:@");
        add("fullPathForApplication:", ws_app_url as *const (), "@@:@");
        add("openURL:configuration:completionHandler:", ws_open_url_cfg as *const (), "v@:@@@?");
        add("openURLs:withApplicationAtURL:configuration:completionHandler:", ws_open_urls_app as *const (), "v@:@@@@?");
        add("openURLs:withAppBundleIdentifier:options:additionalEventParamDescriptor:launchIdentifiers:", ws_open_urls_legacy as *const (), "B@:@@Q@^@");
        add("openApplicationAtURL:configuration:completionHandler:", ws_open_app as *const (), "v@:@@@?");
        add("launchApplication:", ws_launch as *const (), "B@:@");
        add("launchApplicationAtURL:options:configuration:error:", ws_launch_url as *const (), "@@:@Q@^@");
        add("openFile:withApplication:", ws_open_file_app as *const (), "B@:@@");
        add("activateFileViewerSelectingURLs:", ws_reveal as *const (), "v@:@");
        add("selectFile:inFileViewerRootedAtPath:", ws_select_file as *const (), "B@:@@");
        add("recycleURLs:completionHandler:", ws_recycle as *const (), "v@:@@?");
        add("isFilePackageAtPath:", ws_is_package as *const (), "B@:@");
        add("desktopImageURLForScreen:", ws_wallpaper as *const (), "@@:@");
        add("accessibilityDisplayShouldReduceMotion", ws_reduce_motion as *const (), "B@:");
        add("accessibilityDisplayShouldReduceTransparency", ret_no as *const (), "B@:");
        add("accessibilityDisplayShouldIncreaseContrast", ret_no as *const (), "B@:");
        add("accessibilityDisplayShouldInvertColors", ret_no as *const (), "B@:");
        add("accessibilityDisplayShouldDifferentiateWithoutColor", ret_no as *const (), "B@:");
        add("isSwitchControlEnabled", ret_no as *const (), "B@:");
        add("isVoiceOverEnabled", ws_screen_reader as *const (), "B@:");
        add("mountedLocalVolumePaths", ws_volumes_real as *const (), "@@:");
    }

    let _ = root("NSWorkspaceOpenConfiguration")
        .meta("configuration", cfg_new as *const (), "@@:")
        .inst("init", init_self as *const (), "@@:")
        .inst("arguments", cfg_get_args as *const (), "@@:")
        .inst("setArguments:", cfg_set_args as *const (), "v@:@")
        .inst("environment", cfg_get_env as *const (), "@@:")
        .inst("setEnvironment:", cfg_set_env as *const (), "v@:@")
        .inst("createsNewApplicationInstance", cfg_get_new_inst as *const (), "B@:")
        .inst("setCreatesNewApplicationInstance:", cfg_set_new_inst as *const (), "v@:B")
        .inst("activates", cfg_get_activates as *const (), "B@:")
        .inst("setActivates:", cfg_set_activates as *const (), "v@:B")
        .inst("hides", cfg_get_hides as *const (), "B@:")
        .inst("setHides:", cfg_set_hides as *const (), "v@:B")
        .inst("addsToRecentItems", cfg_get_recent as *const (), "B@:")
        .inst("setAddsToRecentItems:", cfg_set_recent as *const (), "v@:B")
        .inst("promptsUserIfNeeded", cfg_get_prompts as *const (), "B@:")
        .inst("setPromptsUserIfNeeded:", cfg_set_prompts as *const (), "v@:B")
        .inst("allowsRunningApplicationSubstitution", cfg_get_subst as *const (), "B@:")
        .inst("setAllowsRunningApplicationSubstitution:", cfg_set_subst as *const (), "v@:B");
}

unsafe extern "C" fn ret_zero1(_: u64, _: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn empty_arr(_: u64, _: u64) -> u64 { empty_array() }

unsafe extern "C" fn a_shared(cls: u64, _: u64) -> u64 {
    let a = NS_APP.load(Ordering::SeqCst);
    if a != 0 {
        return a;
    }
    let obj = unsafe { objc::msg_send(cls, "alloc", &[]) };
    // init stores NSApp; a subclass's init calls [super init] which lands in a_init.
    let obj2 = unsafe { objc::msg_send(obj, "init", &[]) };
    let obj = if obj2 != 0 { obj2 } else { obj };
    NS_APP.store(obj, Ordering::SeqCst);
    obj
}
unsafe extern "C" fn a_init(this: u64, _: u64) -> u64 {
    let cur = NS_APP.load(Ordering::SeqCst);
    if cur == 0 {
        NS_APP.store(this, Ordering::SeqCst);
    }
    let _ = st_of::<AppState>(this, "NSApplication");
    ensure_loop();
    this
}
unsafe extern "C" fn a_detach(_: u64, _: u64, sel: u64, target: u64, arg: u64) {
    unsafe { objc::msg_send(class("NSThread"), "detachNewThreadSelector:toTarget:withObject:", &[sel, target, arg]) };
}
unsafe extern "C" fn a_set_del(_: u64, _: u64, d: u64) {
    if let Some(s) = app_state() {
        s.delegate = d;
    }
}
static SEARCH_HANDLERS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
unsafe extern "C" fn a_reg_search(_t: u64, _: u64, h: u64) {
    if h != 0 {
        let mut g = SEARCH_HANDLERS.lock().unwrap_or_else(|e| e.into_inner());
        if !g.contains(&h) { g.push(h); }
    }
}
unsafe extern "C" fn a_unreg_search(_t: u64, _: u64, h: u64) {
    SEARCH_HANDLERS.lock().unwrap_or_else(|e| e.into_inner()).retain(|&x| x != h);
}
unsafe extern "C" fn a_del(_: u64, _: u64) -> u64 { delegate() }
unsafe extern "C" fn a_set_policy(_: u64, _: u64, p: i64) -> u64 {
    if let Some(s) = app_state() {
        s.policy = p;
    }
    1
}
unsafe extern "C" fn a_policy(_: u64, _: u64) -> i64 { app_state().map(|s| s.policy).unwrap_or(0) }
unsafe extern "C" fn a_activate(this: u64, _: u64, _: u64) { activate(this); }
unsafe extern "C" fn a_activate0(this: u64, _: u64) { activate(this); }
unsafe extern "C" fn a_deactivate(this: u64, _: u64) { deactivate(this); }
unsafe extern "C" fn a_active(_: u64, _: u64) -> u64 { yes(app_state().map(|s| s.active).unwrap_or(false)) }
unsafe extern "C" fn a_hidden(_: u64, _: u64) -> u64 { yes(app_state().map(|s| s.hidden).unwrap_or(false)) }
unsafe extern "C" fn a_hide(this: u64, _: u64, _: u64) {
    let d = delegate();
    notify(d, "applicationWillHide:", "NSApplicationWillHideNotification", this);
    if let Some(s) = app_state() {
        s.hidden = true;
    }
    for w in window::all() {
        if window::ws(w).map(|s| s.visible && s.can_hide).unwrap_or(false) {
            window::order_out(w);
        }
    }
    notify(d, "applicationDidHide:", "NSApplicationDidHideNotification", this);
    crate::frameworks::swift::swiftui::schedule_recompute_all();
}
unsafe extern "C" fn a_unhide(this: u64, _: u64, _: u64) {
    let d = delegate();
    notify(d, "applicationWillUnhide:", "NSApplicationWillUnhideNotification", this);
    if let Some(s) = app_state() {
        s.hidden = false;
    }
    notify(d, "applicationDidUnhide:", "NSApplicationDidUnhideNotification", this);
    crate::frameworks::swift::swiftui::schedule_recompute_all();
}
unsafe extern "C" fn a_unhide0(this: u64, s: u64) { unsafe { a_unhide(this, s, 0) } }
unsafe extern "C" fn a_run(this: u64, _: u64) {
    if let Some(s) = app_state() {
        s.running = true;
        s.stop_requested = false;
    }
    unsafe { objc::msg_send(this, "finishLaunching", &[]) };
    let distant = bridge::date_now() + 1.0e9;
    loop {
        let pool = objc::pool_push_token();
        let df = unsafe { objc::msg_send(class("NSDate"), "dateWithTimeIntervalSinceReferenceDate:", &[]) };
        let _ = df;
        let ev = next_event(u64::MAX, distant, default_mode(), true);
        if ev != 0 {
            unsafe { objc::msg_send(this, "sendEvent:", &[ev]) };
        }
        let need_update = app_state().map(|s| std::mem::take(&mut s.windows_need_update)).unwrap_or(false);
        if need_update {
            unsafe { objc::msg_send(this, "updateWindows", &[]) };
        }
        objc::pool_pop_token(pool);
        if app_state().map(|s| s.stop_requested).unwrap_or(true) || TERMINATING.load(Ordering::SeqCst) {
            break;
        }
    }
    if let Some(s) = app_state() {
        s.running = false;
        s.stop_requested = false;
    }
}
unsafe extern "C" fn a_finish(this: u64, _: u64) { finish_launching(this); }
unsafe extern "C" fn a_running(_: u64, _: u64) -> u64 { yes(app_state().map(|s| s.running).unwrap_or(false)) }
unsafe extern "C" fn a_stop(_: u64, _: u64, _: u64) {
    let modal = app_state().map(|s| !s.modal.is_empty()).unwrap_or(false);
    if modal {
        stop_modal(-1000);
        return;
    }
    if let Some(s) = app_state() {
        s.stop_requested = true;
    }
    wake();
}
unsafe extern "C" fn a_terminate(this: u64, _: u64, _: u64) {
    let d = delegate();
    if d != 0 && responds(d, "applicationShouldTerminate:") {
        let r = unsafe { objc::msg_send(d, "applicationShouldTerminate:", &[this]) };
        match r {
            0 => return,  // NSTerminateCancel
            2 => return,  // NSTerminateLater: replyToApplicationShouldTerminate: decides
            _ => {}
        }
    } else if super::docclose::review_before_quit(this) {
        return; // answered through _documentController:didReviewAll:contextInfo:
    }
    really_terminate(this);
}
unsafe extern "C" fn a_did_review(this: u64, _: u64, _dc: u64, all: u64, _ctx: u64) {
    if all & 0xff != 0 {
        really_terminate(this);
    }
}
unsafe extern "C" fn a_reply_terminate(this: u64, _: u64, yes_: u64) {
    if yes_ & 0xff != 0 {
        really_terminate(this);
    }
}
unsafe extern "C" fn a_set_menu(_: u64, _: u64, m: u64) {
    retain_obj(m);
    if let Some(s) = app_state() {
        let old = std::mem::replace(&mut s.main_menu, m);
        if old != m {
            release_obj(old);
        }
    }
    super::menu::main_menu_changed(m);
}
unsafe extern "C" fn a_menu(_: u64, _: u64) -> u64 { app_state().map(|s| s.main_menu).unwrap_or(0) }
unsafe extern "C" fn a_set_windows_menu(_: u64, _: u64, m: u64) {
    retain_obj(m);
    if let Some(s) = app_state() { s.windows_menu = m; }
}
unsafe extern "C" fn a_windows_menu(_: u64, _: u64) -> u64 { app_state().map(|s| s.windows_menu).unwrap_or(0) }
unsafe extern "C" fn a_set_services_menu(_: u64, _: u64, m: u64) {
    retain_obj(m);
    if let Some(s) = app_state() { s.services_menu = m; }
}
unsafe extern "C" fn a_services_menu(_: u64, _: u64) -> u64 { app_state().map(|s| s.services_menu).unwrap_or(0) }
unsafe extern "C" fn a_set_help_menu(_: u64, _: u64, m: u64) {
    retain_obj(m);
    if let Some(s) = app_state() { s.help_menu = m; }
}
unsafe extern "C" fn a_help_menu(_: u64, _: u64) -> u64 { app_state().map(|s| s.help_menu).unwrap_or(0) }
unsafe extern "C" fn a_windows(_: u64, _: u64) -> u64 { array_of(&window::all()) }
unsafe extern "C" fn a_ordered(_: u64, _: u64) -> u64 {
    let v: Vec<u64> = window::ordered().into_iter().filter(|w| window::ws(*w).map(|s| s.visible).unwrap_or(false)).collect();
    array_of(&v)
}
unsafe extern "C" fn a_key(_: u64, _: u64) -> u64 { window::key_window() }
unsafe extern "C" fn a_main(_: u64, _: u64) -> u64 { window::main_window() }
unsafe extern "C" fn a_by_num(_: u64, _: u64, n: i64) -> u64 { window::by_number(n) }
unsafe extern "C" fn a_make_windows_perform(_: u64, _: u64, sel: u64, _ordered: u8) -> u64 {
    for w in window::ordered() {
        if unsafe { objc::msg_send(w, "respondsToSelector:", &[sel]) } != 0 && unsafe { objc::msg_send_sel(w, sel, &[]) } != 0 {
            return w;
        }
    }
    0
}
unsafe extern "C" fn a_enum_windows(_: u64, _: u64, _opts: i64, block: u64) {
    let mut stop: u8 = 0;
    for w in window::ordered() {
        super::call_block2(block, w, &mut stop as *mut u8 as u64);
        if stop != 0 {
            break;
        }
    }
}
unsafe extern "C" fn a_dock(_: u64, _: u64) -> u64 { dock_tile() }
pub fn dock_tile() -> u64 {
    static T: OnceLock<u64> = OnceLock::new();
    *T.get_or_init(|| unsafe { objc::msg_send(class("NSDockTile"), "new", &[]) })
}
unsafe extern "C" fn a_set_icon(_: u64, _: u64, img: u64) {
    retain_obj(img);
    if let Some(s) = app_state() { s.icon = img; }
}
unsafe extern "C" fn a_icon(_: u64, _: u64) -> u64 {
    let i = app_state().map(|s| s.icon).unwrap_or(0);
    if i != 0 { i } else { super::image::app_icon() }
}
unsafe extern "C" fn a_current(_: u64, _: u64) -> u64 { current_event() }
unsafe extern "C" fn a_next(_: u64, _: u64, mask: u64, until: u64, mode: u64, dequeue: u8) -> u64 {
    next_event(mask, date_abs(until), mode, dequeue != 0)
}
static HANDLING_SEND_EVENT: AtomicBool = AtomicBool::new(false);
unsafe extern "C" fn a_is_handling_send_event(_: u64, _: u64) -> u64 {
    yes(HANDLING_SEND_EVENT.load(Ordering::Relaxed))
}
unsafe extern "C" fn a_set_handling_send_event(_: u64, _: u64, v: u8) {
    HANDLING_SEND_EVENT.store(v != 0, Ordering::Relaxed);
}
unsafe extern "C" fn a_send(this: u64, _: u64, ev: u64) {
    let prev = HANDLING_SEND_EVENT.swap(true, Ordering::Relaxed);
    send_event(this, ev);
    HANDLING_SEND_EVENT.store(prev, Ordering::Relaxed);
}
unsafe extern "C" fn a_post(_: u64, _: u64, ev: u64, at_start: u8) { event::post(ev, at_start != 0); }
unsafe extern "C" fn a_discard(_: u64, _: u64, mask: u64, _before: u64) { event::discard(mask); }
unsafe extern "C" fn a_send_action(_: u64, _: u64, action: u64, to: u64, from: u64) -> u64 { yes(send_action(action, to, from)) }
unsafe extern "C" fn a_target1(this: u64, _: u64, action: u64) -> u64 { target_for_action(this, action, 0) }
unsafe extern "C" fn a_target3(this: u64, _: u64, action: u64, to: u64, _from: u64) -> u64 { target_for_action(this, action, to) }
unsafe extern "C" fn a_try(this: u64, _: u64, sel: u64, arg: u64) -> u64 {
    if unsafe { objc::msg_send(this, "respondsToSelector:", &[sel]) } != 0 {
        unsafe { objc::msg_send_sel(this, sel, &[arg]) };
        return 1;
    }
    let d = delegate();
    if d != 0 && unsafe { objc::msg_send(d, "respondsToSelector:", &[sel]) } != 0 {
        unsafe { objc::msg_send_sel(d, sel, &[arg]) };
        return 1;
    }
    0
}
unsafe extern "C" fn a_need_update(_: u64, _: u64, f: u64) {
    if let Some(s) = app_state() { s.windows_need_update = f != 0; }
}
unsafe extern "C" fn a_update(this: u64, _: u64) {
    post_notification("NSApplicationWillUpdateNotification", this);
    for w in window::all() {
        tell(w, "update", &[]);
    }
    post_notification("NSApplicationDidUpdateNotification", this);
}
unsafe extern "C" fn a_attention(_: u64, _: u64, _kind: u64) -> i64 {
    backend::request_attention();
    1
}
unsafe extern "C" fn a_set_presentation(_: u64, _: u64, o: u64) {
    if let Some(s) = app_state() { s.presentation = o; }
}
unsafe extern "C" fn a_presentation(_: u64, _: u64) -> u64 { app_state().map(|s| s.presentation).unwrap_or(0) }
unsafe extern "C" fn a_eff_appearance(_: u64, _: u64) -> u64 { super::appearance::app_effective() }
unsafe extern "C" fn a_appearance(_: u64, _: u64) -> u64 { app_state().map(|s| s.appearance).unwrap_or(0) }
unsafe extern "C" fn a_set_appearance(_: u64, _: u64, a: u64) {
    retain_obj(a);
    if let Some(s) = app_state() { s.appearance = a; }
    super::appearance::set_app_appearance(a);
}
unsafe extern "C" fn a_run_modal(_: u64, _: u64, w: u64) -> i64 { run_modal(w) }
unsafe extern "C" fn a_stop_modal(_: u64, _: u64) { stop_modal(-1000); }
unsafe extern "C" fn a_stop_modal_code(_: u64, _: u64, c: i64) { stop_modal(c); }
unsafe extern "C" fn a_modal_window(_: u64, _: u64) -> u64 { app_state().and_then(|s| s.modal.last().map(|m| m.0)).unwrap_or(0) }
unsafe extern "C" fn a_begin_session(_: u64, _: u64, w: u64) -> u64 {
    if let Some(s) = app_state() {
        s.modal.push((w, 0, false));
    }
    if w != 0 {
        unsafe { objc::msg_send(w, "makeKeyAndOrderFront:", &[0]) };
    }
    w | 1
}
unsafe extern "C" fn a_run_session(this: u64, _: u64, _session: u64) -> i64 {
    let ev = next_event(u64::MAX, bridge::date_now(), ns_kept("NSModalPanelRunLoopMode"), true);
    if ev != 0 {
        unsafe { objc::msg_send(this, "sendEvent:", &[ev]) };
    }
    let (done, code) = app_state().and_then(|s| s.modal.last().map(|m| (m.2, m.1))).unwrap_or((true, -1001));
    if done { code } else { -1002 } // NSModalResponseContinue
}
unsafe extern "C" fn a_end_session(_: u64, _: u64, _session: u64) {
    if let Some(s) = app_state() {
        s.modal.pop();
    }
}
unsafe extern "C" fn a_begin_sheet(_: u64, _: u64, sheet: u64, win: u64, del: u64, sel: u64, ctx: u64) {
    if win != 0 {
        unsafe { objc::msg_send(win, "beginSheet:completionHandler:", &[sheet, 0]) };
    } else {
        unsafe { objc::msg_send(sheet, "makeKeyAndOrderFront:", &[0]) };
    }
    SHEET_DELEGATES.lock().unwrap_or_else(|e| e.into_inner()).push((sheet, del, sel, ctx));
}
static SHEET_DELEGATES: Mutex<Vec<(u64, u64, u64, u64)>> = Mutex::new(Vec::new());
unsafe extern "C" fn a_end_sheet(this: u64, s: u64, sheet: u64) { unsafe { a_end_sheet_code(this, s, sheet, 0) } }
unsafe extern "C" fn a_end_sheet_code(_: u64, _: u64, sheet: u64, code: i64) {
    let parent = window::ws(sheet).map(|s| s.sheet_parent).unwrap_or(0);
    if parent != 0 {
        unsafe { objc::msg_send(parent, "endSheet:returnCode:", &[sheet, code as u64]) };
    } else {
        window::order_out(sheet);
    }
    let entry = {
        let mut g = SHEET_DELEGATES.lock().unwrap_or_else(|e| e.into_inner());
        let i = g.iter().position(|e| e.0 == sheet);
        i.map(|i| g.remove(i))
    };
    if let Some((_, del, sel, ctx)) = entry {
        if del != 0 && sel != 0 {
            unsafe { objc::msg_send_sel(del, sel, &[sheet, code as u64, ctx]) };
        }
    }
}
unsafe extern "C" fn a_occlusion(_: u64, _: u64) -> u64 {
    if window::all().iter().any(|w| window::ws(*w).map(|s| s.visible).unwrap_or(false)) { 2 } else { 0 }
}
static AX_ENHANCED_UI: AtomicBool = AtomicBool::new(false);

unsafe extern "C" fn a_ax_role_desc(_: u64, _: u64) -> u64 { ns("application") }
unsafe extern "C" fn a_ax_role(_: u64, _: u64) -> u64 { ns("AXApplication") }
unsafe extern "C" fn a_ax_empty_arr(_: u64, _: u64) -> u64 { array_of(&[]) }
unsafe extern "C" fn a_ax_attr_names(_: u64, _: u64) -> u64 {
    array_of(&[
        ns("AXRole"),
        ns("AXRoleDescription"),
        ns("AXTitle"),
        ns("AXWindows"),
        ns("AXMainWindow"),
        ns("AXFocusedWindow"),
        ns("AXChildren"),
        ns("AXHidden"),
        ns("AXFrontmost"),
        ns("AXEnhancedUserInterface"),
    ])
}
unsafe extern "C" fn a_ax_attr_val(this: u64, _: u64, attr: u64) -> u64 {
    let name = text(attr);
    match name.as_str() {
        "AXRole" => ns("AXApplication"),
        "AXRoleDescription" => ns("application"),
        "AXTitle" => ns(&app_name()),
        "AXWindows" | "AXChildren" => array_of(&window::ordered()),
        "AXMainWindow" => window::main_window(),
        "AXFocusedWindow" | "AXFocusedUIElement" => window::key_window(),
        "AXHidden" => unsafe {
            let h = app_state().map(|s| s.hidden).unwrap_or(false);
            objc::msg_send(class("NSNumber"), "numberWithBool:", &[yes(h)])
        },
        "AXFrontmost" => unsafe {
            let a = app_state().map(|s| s.active).unwrap_or(true);
            objc::msg_send(class("NSNumber"), "numberWithBool:", &[yes(a)])
        },
        "AXEnhancedUserInterface" => unsafe {
            objc::msg_send(class("NSNumber"), "numberWithBool:", &[yes(AX_ENHANCED_UI.load(Ordering::Relaxed))])
        },
        "AXMenuBar" => app_state().map(|s| s.main_menu).unwrap_or(0),
        _ => {
            let _ = this;
            0
        }
    }
}
unsafe extern "C" fn a_ax_attr_settable(_: u64, _: u64, attr: u64) -> u64 {
    let name = text(attr);
    yes(matches!(name.as_str(), "AXEnhancedUserInterface" | "AXHidden" | "AXFrontmost"))
}
unsafe extern "C" fn a_ax_set_attr(_: u64, _: u64, val: u64, attr: u64) {
    if text(attr) == "AXEnhancedUserInterface" {
        let b = val != 0 && unsafe { objc::msg_send(val, "boolValue", &[]) } != 0;
        AX_ENHANCED_UI.store(b, Ordering::Relaxed);
    }
}
unsafe extern "C" fn a_ax_focused(this: u64, _: u64) -> u64 {
    let w = window::key_window();
    if w != 0 { w } else { this }
}
unsafe extern "C" fn a_ax_hit(this: u64, _: u64, _x: f64, _y: f64) -> u64 { this }
unsafe extern "C" fn a_ax_nop2(_: u64, _: u64, _: u64, _: u64) {}
static AX_OBJ_PROPS: OnceLock<Mutex<std::collections::HashMap<(u64, String), u64>>> = OnceLock::new();
static AX_BOOL_PROPS: OnceLock<Mutex<std::collections::HashMap<(u64, String), u8>>> = OnceLock::new();

fn ax_prop_key(cmd: u64) -> String {
    if cmd == 0 {
        return String::new();
    }
    let raw = unsafe { std::ffi::CStr::from_ptr(cmd as *const std::ffi::c_char) }.to_string_lossy();
    let s = raw.strip_prefix("set").unwrap_or(&raw);
    let s = s.strip_prefix("is").unwrap_or(s);
    let s = s.strip_suffix(':').unwrap_or(s);
    s.to_ascii_lowercase()
}

unsafe extern "C" fn obj_ax_prop_get(this: u64, cmd: u64) -> u64 {
    if this == 0 {
        return 0;
    }
    let key = ax_prop_key(cmd);
    AX_OBJ_PROPS
        .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&(this, key))
        .copied()
        .unwrap_or(0)
}

unsafe extern "C" fn obj_ax_prop_set(this: u64, cmd: u64, val: u64) {
    if this == 0 {
        return;
    }
    let key = ax_prop_key(cmd);
    let new_v = if val != 0 { objc::retain_object(val) } else { 0 };
    let old = {
        let mut g = AX_OBJ_PROPS
            .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if new_v == 0 { g.remove(&(this, key)) } else { g.insert((this, key), new_v) }
    };
    if let Some(prev) = old {
        if prev != 0 {
            objc::release_object(prev);
        }
    }
}

unsafe extern "C" fn obj_ax_bool_get(this: u64, cmd: u64) -> u64 {
    if this == 0 {
        return 0;
    }
    let key = ax_prop_key(cmd);
    let default = if key == "accessibilityenabled" { 1 } else { 0 };
    AX_BOOL_PROPS
        .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&(this, key))
        .copied()
        .unwrap_or(default) as u64
}

unsafe extern "C" fn obj_ax_bool_set(this: u64, cmd: u64, val: u8) {
    if this == 0 {
        return;
    }
    let key = ax_prop_key(cmd);
    AX_BOOL_PROPS
        .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert((this, key), if val != 0 { 1 } else { 0 });
}

unsafe extern "C" fn obj_ax_attr_val(_: u64, _: u64, attr: u64) -> u64 {
    match text(attr).as_str() {
        "AXRole" => ns("AXUnknown"),
        "AXChildren" => array_of(&[]),
        _ => 0,
    }
}
unsafe extern "C" fn a_ordered_docs(_: u64, _: u64) -> u64 {
    let dc = unsafe { dc_shared(class("NSDocumentController"), 0) };
    unsafe { dc_docs(dc, 0) }
}

static SERVICES_PROVIDER: AtomicU64 = AtomicU64::new(0);
static SERVICES_SEND_TYPES: Mutex<Vec<String>> = Mutex::new(Vec::new());
static SERVICES_RETURN_TYPES: Mutex<Vec<String>> = Mutex::new(Vec::new());

unsafe extern "C" fn a_reg_services(_: u64, _: u64, send_types: u64, ret_types: u64) {
    let mut collect = |arr: u64| -> Vec<String> {
        if arr == 0 {
            return Vec::new();
        }
        let n = unsafe { objc::msg_send(arr, "count", &[]) };
        (0..n).map(|i| text(unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) })).collect()
    };
    *SERVICES_SEND_TYPES.lock().unwrap_or_else(|e| e.into_inner()) = collect(send_types);
    *SERVICES_RETURN_TYPES.lock().unwrap_or_else(|e| e.into_inner()) = collect(ret_types);
}
unsafe extern "C" fn a_services_provider(_: u64, _: u64) -> u64 {
    SERVICES_PROVIDER.load(Ordering::Acquire)
}
unsafe extern "C" fn a_set_services_provider(_: u64, _: u64, p: u64) {
    retain_obj(p);
    let old = SERVICES_PROVIDER.swap(p, Ordering::AcqRel);
    release_obj(old);
}
unsafe extern "C" fn ret_zero2(_: u64, _: u64, _: u64, _: u64) -> u64 { 0 }

// --- NSSpeechSynthesizer ----------------------------------------------------

#[derive(Default)]
struct SpeechSynthState {
    voice: String,
    delegate: u64,
    rate: f32,
    volume: f32,
    av_synth: u64,
}

fn ensure_av_synth(this: u64) -> u64 {
    if let Some(s) = st::<SpeechSynthState>(this) {
        if s.av_synth != 0 {
            return s.av_synth;
        }
    }
    crate::frameworks::avfoundation::ensure();
    let cls = class("AVSpeechSynthesizer");
    if cls == 0 {
        return 0;
    }
    let av = unsafe { objc::msg_send(cls, "new", &[]) };
    if let Some(s) = st::<SpeechSynthState>(this) {
        s.av_synth = av;
    }
    av
}

unsafe extern "C" fn ss_default_voice(_: u64, _: u64) -> u64 {
    ns("org.obuntu.flite.slt")
}
unsafe extern "C" fn ss_available_voices(_: u64, _: u64) -> u64 {
    array_of(&[
        ns("org.obuntu.flite.slt"),
        ns("org.obuntu.flite.rms"),
        ns("org.obuntu.flite.kal16"),
        ns("org.obuntu.flite.awb"),
    ])
}
unsafe extern "C" fn ss_attributes_for_voice(_: u64, _: u64, voice: u64) -> u64 {
    let id = text(voice);
    let (name, locale, gender) = match id.as_str() {
        "org.obuntu.flite.rms" => ("RMS", "en_US", "VoiceGenderMale"),
        "org.obuntu.flite.kal16" => ("Kal", "en_US", "VoiceGenderMale"),
        "org.obuntu.flite.awb" => ("AWB", "en_GB", "VoiceGenderMale"),
        _ => ("SLT", "en_US", "VoiceGenderFemale"),
    };
    let d = unsafe { objc::msg_send(class("NSMutableDictionary"), "dictionary", &[]) };
    let mut put = |k: &str, v: &str| {
        unsafe { objc::msg_send(d, "setObject:forKey:", &[ns(v), ns(k)]) };
    };
    put("VoiceIdentifier", if id.is_empty() { "org.obuntu.flite.slt" } else { &id });
    put("VoiceName", name);
    put("VoiceLocaleIdentifier", locale);
    put("VoiceLanguage", locale);
    put("VoiceGender", gender);
    put("VoiceDemoText", "Hello from Obuntu.");
    d
}
unsafe extern "C" fn ss_init(this: u64, _: u64) -> u64 {
    if let Some(s) = st::<SpeechSynthState>(this) {
        s.voice = "org.obuntu.flite.slt".into();
        s.rate = 180.0;
        s.volume = 1.0;
    }
    this
}
unsafe extern "C" fn ss_init_voice(this: u64, _: u64, voice: u64) -> u64 {
    ss_init(this, 0);
    let v = text(voice);
    if !v.is_empty() {
        if let Some(s) = st::<SpeechSynthState>(this) {
            s.voice = v;
        }
    }
    this
}
unsafe extern "C" fn ss_start(this: u64, _: u64, s: u64) -> u64 {
    let txt = text(s);
    if txt.is_empty() {
        return 0;
    }
    let av = ensure_av_synth(this);
    if av != 0 {
        let ucls = class("AVSpeechUtterance");
        let vcls = class("AVSpeechSynthesisVoice");
        if ucls != 0 {
            let utter = unsafe { objc::msg_send(ucls, "speechUtteranceWithString:", &[s]) };
            if utter != 0 {
                let (vid, vol) = st::<SpeechSynthState>(this)
                    .map(|st| (st.voice.clone(), st.volume))
                    .unwrap_or_else(|| ("org.obuntu.flite.slt".into(), 1.0));
                if vcls != 0 && !vid.is_empty() {
                    let v = unsafe { objc::msg_send(vcls, "voiceWithIdentifier:", &[ns(&vid)]) };
                    if v != 0 {
                        unsafe { objc::msg_send(utter, "setVoice:", &[v]) };
                    }
                }
                let set_vol: extern "C" fn(u64, u64, f32) = unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap()) };
                set_vol(utter, objc::selector("setVolume:"), vol.clamp(0.0, 1.0));
                unsafe { objc::msg_send(av, "speakUtterance:", &[utter]) };
                return 1;
            }
        }
    }
    0
}
unsafe extern "C" fn ss_stop(this: u64, _: u64) {
    let av = st::<SpeechSynthState>(this).map(|s| s.av_synth).unwrap_or(0);
    if av != 0 {
        unsafe { objc::msg_send(av, "stopSpeakingAtBoundary:", &[0]) };
    }
}
unsafe extern "C" fn ss_stop_b(this: u64, _: u64, b: u64) {
    let av = st::<SpeechSynthState>(this).map(|s| s.av_synth).unwrap_or(0);
    if av != 0 {
        unsafe { objc::msg_send(av, "stopSpeakingAtBoundary:", &[b]) };
    }
}
unsafe extern "C" fn ss_pause_b(this: u64, _: u64, b: u64) {
    let av = st::<SpeechSynthState>(this).map(|s| s.av_synth).unwrap_or(0);
    if av != 0 {
        unsafe { objc::msg_send(av, "pauseSpeakingAtBoundary:", &[b]) };
    }
}
unsafe extern "C" fn ss_continue(this: u64, _: u64) {
    let av = st::<SpeechSynthState>(this).map(|s| s.av_synth).unwrap_or(0);
    if av != 0 {
        unsafe { objc::msg_send(av, "continueSpeaking", &[]) };
    }
}
unsafe extern "C" fn ss_is_speaking(this: u64, _: u64) -> u64 {
    let av = st::<SpeechSynthState>(this).map(|s| s.av_synth).unwrap_or(0);
    if av != 0 {
        unsafe { objc::msg_send(av, "isSpeaking", &[]) & 1 }
    } else {
        0
    }
}
unsafe extern "C" fn ss_start2(this: u64, sel: u64, s: u64, _url: u64) -> u64 {
    ss_start(this, sel, s)
}
unsafe extern "C" fn ss_delegate(this: u64, _: u64) -> u64 {
    st::<SpeechSynthState>(this).map(|s| s.delegate).unwrap_or(0)
}
unsafe extern "C" fn ss_set_delegate(this: u64, _: u64, d: u64) {
    if let Some(s) = st::<SpeechSynthState>(this) {
        s.delegate = d;
    }
}
unsafe extern "C" fn ss_voice(this: u64, _: u64) -> u64 {
    let v = st::<SpeechSynthState>(this)
        .map(|s| s.voice.clone())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "org.obuntu.flite.slt".into());
    ns(&v)
}
unsafe extern "C" fn ss_set_voice(this: u64, _: u64, v: u64) -> u64 {
    let name = text(v);
    if let Some(s) = st::<SpeechSynthState>(this) {
        s.voice = if name.is_empty() { "org.obuntu.flite.slt".into() } else { name };
    }
    1
}
unsafe extern "C" fn ss_rate(this: u64, _: u64) -> f32 {
    st::<SpeechSynthState>(this).map(|s| if s.rate > 0.0 { s.rate } else { 180.0 }).unwrap_or(180.0)
}
unsafe extern "C" fn ss_set_rate(this: u64, _: u64, r: f32) {
    if let Some(s) = st::<SpeechSynthState>(this) { s.rate = r; }
}
unsafe extern "C" fn ss_volume(this: u64, _: u64) -> f32 {
    st::<SpeechSynthState>(this).map(|s| s.volume).unwrap_or(1.0)
}
unsafe extern "C" fn ss_set_volume(this: u64, _: u64, v: f32) {
    if let Some(s) = st::<SpeechSynthState>(this) { s.volume = v; }
}
unsafe extern "C" fn ss_obj_prop(_: u64, _: u64, _prop: u64, _err: u64) -> u64 { 0 }
unsafe extern "C" fn ss_set_obj_prop(_: u64, _: u64, _obj: u64, _prop: u64, _err: u64) -> u64 { 1 }

// --- NSDocument / NSDocumentController --------------------------------------
#[derive(Default)]
struct DocState {
    file_url: u64,
    file_type: u64,
    display_name: u64,
    wcs: Vec<u64>,
}
static DOC_STATES: std::sync::LazyLock<Mutex<std::collections::HashMap<u64, DocState>>> = std::sync::LazyLock::new(Default::default);
static SHARED_DC: AtomicU64 = AtomicU64::new(0);
static DC_DOCS: std::sync::LazyLock<Mutex<Vec<u64>>> = std::sync::LazyLock::new(Default::default);

unsafe extern "C" fn doc_init(this: u64, _: u64) -> u64 {
    DOC_STATES.lock().unwrap_or_else(|e| e.into_inner()).insert(this, DocState::default());
    super::docclose::forget(this); // a freed document may have had this address
    this
}
unsafe extern "C" fn doc_init_type(this: u64, _: u64, ty: u64, _err: u64) -> u64 {
    let d = doc_init(this, 0);
    doc_set_file_type(d, 0, ty);
    d
}
unsafe extern "C" fn doc_init_url(this: u64, _: u64, url: u64, ty: u64, _err: u64) -> u64 {
    let d = doc_init(this, 0);
    doc_set_file_url(d, 0, url);
    doc_set_file_type(d, 0, ty);
    d
}
unsafe extern "C" fn doc_file_url(this: u64, _: u64) -> u64 {
    DOC_STATES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|d| d.file_url).unwrap_or(0)
}
unsafe extern "C" fn doc_set_file_url(this: u64, _: u64, u: u64) {
    retain_obj(u);
    let old = {
        let mut g = DOC_STATES.lock().unwrap_or_else(|e| e.into_inner());
        let e = g.entry(this).or_default();
        std::mem::replace(&mut e.file_url, u)
    };
    release_obj(old);
}
unsafe extern "C" fn doc_file_type(this: u64, _: u64) -> u64 {
    DOC_STATES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|d| d.file_type).unwrap_or(0)
}
unsafe extern "C" fn doc_set_file_type(this: u64, _: u64, t: u64) {
    retain_obj(t);
    let old = {
        let mut g = DOC_STATES.lock().unwrap_or_else(|e| e.into_inner());
        let e = g.entry(this).or_default();
        std::mem::replace(&mut e.file_type, t)
    };
    release_obj(old);
}
unsafe extern "C" fn doc_display_name(this: u64, _: u64) -> u64 {
    let dn = DOC_STATES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|d| d.display_name).unwrap_or(0);
    if dn != 0 { dn } else { ns("Untitled") }
}
unsafe extern "C" fn doc_set_display_name(this: u64, _: u64, n: u64) {
    retain_obj(n);
    let old = {
        let mut g = DOC_STATES.lock().unwrap_or_else(|e| e.into_inner());
        let e = g.entry(this).or_default();
        std::mem::replace(&mut e.display_name, n)
    };
    release_obj(old);
}
unsafe extern "C" fn doc_wcs(this: u64, _: u64) -> u64 {
    let v = DOC_STATES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|d| d.wcs.clone()).unwrap_or_default();
    array_of(&v)
}
unsafe extern "C" fn doc_add_wc(this: u64, _: u64, wc: u64) {
    if wc == 0 { return; }
    retain_obj(wc);
    DOC_STATES.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().wcs.push(wc);
}
unsafe extern "C" fn doc_rm_wc(this: u64, _: u64, wc: u64) {
    let removed = {
        let mut g = DOC_STATES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(d) = g.get_mut(&this) {
            let before = d.wcs.len();
            d.wcs.retain(|&x| x != wc);
            d.wcs.len() < before
        } else { false }
    };
    if removed { release_obj(wc); }
}
unsafe extern "C" fn doc_show_windows(this: u64, _: u64) {
    let wcs = DOC_STATES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|d| d.wcs.clone()).unwrap_or_default();
    for wc in wcs {
        objc::msg_send(wc, "showWindow:", &[this]);
    }
}
unsafe extern "C" fn doc_close(this: u64, _: u64) {
    let dc = dc_shared(class("NSDocumentController"), 0);
    let open = DC_DOCS.lock().unwrap_or_else(|e| e.into_inner()).contains(&this);
    if open {
        retain_obj(this);
        dc_rm(dc, 0, this);
        let wcs = DOC_STATES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|d| d.wcs.clone()).unwrap_or_default();
        for wc in wcs {
            objc::msg_send(wc, "close", &[]);
        }
        super::docclose::forget(this);
        release_obj(this);
    }
}
unsafe extern "C" fn dc_init(this: u64, _: u64) -> u64 {
    // On macOS, the first NSDocumentController (and any app subclass like Sketch's
    // MSDocumentController if a base NSDocumentController was created earlier) becomes
    // the shared document controller.
    let base_cls = class("NSDocumentController");
    let this_cls = objc::object_get_class(this);
    let cur = SHARED_DC.load(Ordering::SeqCst);
    if cur == 0 || (this_cls != base_cls && objc::object_get_class(cur) == base_cls) {
        SHARED_DC.store(this, Ordering::SeqCst);
    }
    this
}
unsafe extern "C" fn dc_init_coder(this: u64, sel: u64, _coder: u64) -> u64 {
    dc_init(this, sel)
}
unsafe extern "C" fn dc_shared(cls: u64, _: u64) -> u64 {
    let base_cls = class("NSDocumentController");
    let cur = SHARED_DC.load(Ordering::SeqCst);
    if cur != 0 && !(cls != base_cls && objc::object_get_class(cur) == base_cls) {
        return cur;
    }
    let inst = objc::msg_send(cls, "alloc", &[]);
    let inst = objc::msg_send(inst, "init", &[]);
    let cur2 = SHARED_DC.load(Ordering::SeqCst);
    if cur2 == 0 || (cls != base_cls && objc::object_get_class(cur2) == base_cls) {
        SHARED_DC.store(inst, Ordering::SeqCst);
    }
    SHARED_DC.load(Ordering::SeqCst)
}
unsafe extern "C" fn dc_docs(_: u64, _: u64) -> u64 {
    let v = DC_DOCS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    array_of(&v)
}
unsafe extern "C" fn dc_current(_: u64, _: u64) -> u64 {
    DC_DOCS.lock().unwrap_or_else(|e| e.into_inner()).last().copied().unwrap_or(0)
}
unsafe extern "C" fn dc_add(_: u64, _: u64, doc: u64) {
    if doc == 0 { return; }
    retain_obj(doc);
    let mut g = DC_DOCS.lock().unwrap_or_else(|e| e.into_inner());
    if !g.contains(&doc) { g.push(doc); }
}
unsafe extern "C" fn dc_rm(_: u64, _: u64, doc: u64) {
    let removed = {
        let mut g = DC_DOCS.lock().unwrap_or_else(|e| e.into_inner());
        let before = g.len();
        g.retain(|&x| x != doc);
        g.len() < before
    };
    if removed { release_obj(doc); }
}
fn bundle_doc_types() -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let mb = unsafe { objc::msg_send(class("NSBundle"), "mainBundle", &[]) };
    if mb == 0 {
        return out;
    }
    let info = unsafe { objc::msg_send(mb, "infoDictionary", &[]) };
    if info == 0 {
        return out;
    }
    let arr = unsafe { objc::msg_send(info, "objectForKey:", &[ns("CFBundleDocumentTypes")]) };
    if arr == 0 {
        return out;
    }
    let n = unsafe { objc::msg_send(arr, "count", &[]) };
    for i in 0..n {
        let d = unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) };
        if d == 0 { continue; }
        let tname = text(unsafe { objc::msg_send(d, "objectForKey:", &[ns("CFBundleTypeName")]) });
        let cls_name = text(unsafe { objc::msg_send(d, "objectForKey:", &[ns("NSDocumentClass")]) });
        let role = text(unsafe { objc::msg_send(d, "objectForKey:", &[ns("CFBundleTypeRole")]) });
        if !cls_name.is_empty() {
            out.push((tname, cls_name, role));
        }
    }
    out
}
unsafe extern "C" fn dc_empty_arr(_: u64, _: u64) -> u64 { array_of(&[]) }
unsafe extern "C" fn dc_zero_f(_: u64, _: u64) -> f64 { 0.0 }
unsafe extern "C" fn dc_default_type(_: u64, _: u64) -> u64 {
    let types = bundle_doc_types();
    if let Some((t, _, _)) = types.iter().find(|(_, _, r)| r == "Editor").or_else(|| types.first()) {
        return ns(t);
    }
    ns("")
}
unsafe extern "C" fn dc_doc_class_names(_: u64, _: u64) -> u64 {
    let mut names: Vec<String> = Vec::new();
    for (_, c, _) in bundle_doc_types() {
        if !names.contains(&c) {
            names.push(c);
        }
    }
    let objs: Vec<u64> = names.iter().map(|s| ns(s)).collect();
    array_of(&objs)
}
unsafe extern "C" fn dc_doc_class_for_type(_: u64, _: u64, ty: u64) -> u64 {
    let want = text(ty);
    let types = bundle_doc_types();
    let cls_name = types
        .iter()
        .find(|(t, _, _)| t == &want)
        .or_else(|| types.iter().find(|(_, _, r)| r == "Editor"))
        .or_else(|| types.first())
        .map(|(_, c, _)| c.as_str());
    cls_name.map(|n| objc::class_by_name(n)).unwrap_or(0)
}
unsafe extern "C" fn dc_make_untitled(this: u64, _: u64, ty: u64, err: u64) -> u64 {
    let cls = unsafe { objc::msg_send(this, "documentClassForType:", &[ty]) };
    if cls == 0 {
        return 0;
    }
    let obj = unsafe { objc::msg_send(cls, "alloc", &[]) };
    if obj == 0 {
        return 0;
    }
    let doc = if responds(obj, "initWithType:error:") {
        unsafe { objc::msg_send(obj, "initWithType:error:", &[ty, err]) }
    } else {
        unsafe { objc::msg_send(obj, "init", &[]) }
    };
    doc
}
unsafe extern "C" fn dc_open_untitled(this: u64, _: u64, display: u8, err: u64) -> u64 {
    let ty = unsafe { objc::msg_send(this, "defaultType", &[]) };
    let doc = unsafe { objc::msg_send(this, "makeUntitledDocumentOfType:error:", &[ty, err]) };
    if doc == 0 {
        return 0;
    }
    unsafe { objc::msg_send(this, "addDocument:", &[doc]) };
    if responds(doc, "makeWindowControllers") {
        unsafe { objc::msg_send(doc, "makeWindowControllers", &[]) };
    }
    if display != 0 && responds(doc, "showWindows") {
        unsafe { objc::msg_send(doc, "showWindows", &[]) };
    }
    doc
}

// --- NSUserDefaultsController ---------------------------------------------------

static UDC_SHARED: OnceLock<u64> = OnceLock::new();
static UDC_INITIAL: std::sync::Mutex<Option<std::collections::HashMap<u64, u64>>> = std::sync::Mutex::new(None);
static UDC_DEFAULTS: std::sync::Mutex<Option<std::collections::HashMap<u64, u64>>> = std::sync::Mutex::new(None);

unsafe extern "C" fn udc_init(this: u64, _: u64) -> u64 { this }
unsafe extern "C" fn udc_shared(cls: u64, _: u64) -> u64 {
    *UDC_SHARED.get_or_init(|| {
        let obj = objc::msg_send(cls, "alloc", &[]);
        objc::msg_send(obj, "init", &[])
    })
}
unsafe extern "C" fn udc_init_with(this: u64, _: u64, defs: u64, init_vals: u64) -> u64 {
    if defs != 0 {
        UDC_DEFAULTS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(this, defs);
    }
    if init_vals != 0 {
        UDC_INITIAL.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(this, init_vals);
    }
    this
}
unsafe extern "C" fn udc_defaults(this: u64, _: u64) -> u64 {
    if let Some(&d) = UDC_DEFAULTS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&this)) {
        if d != 0 { return d; }
    }
    let cls = class("NSUserDefaults");
    if cls != 0 { objc::msg_send(cls, "standardUserDefaults", &[]) } else { 0 }
}
unsafe extern "C" fn udc_initial(this: u64, _: u64) -> u64 {
    UDC_INITIAL.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&this).copied()).unwrap_or(0)
}
unsafe extern "C" fn udc_set_initial(this: u64, _: u64, vals: u64) {
    UDC_INITIAL.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(this, vals);
}

// --- NSRunningApplication -------------------------------------------------------

pub fn current_running() -> u64 {
    static R: OnceLock<u64> = OnceLock::new();
    *R.get_or_init(|| unsafe { objc::msg_send(class("NSRunningApplication"), "new", &[]) })
}
fn app_name() -> String {
    let b = bridge::bundle_main();
    let name = bridge::bundle_info_value(b, bridge::str_new("CFBundleName", false));
    let n = bridge::str_text(name).unwrap_or_default();
    if !n.is_empty() {
        return n;
    }
    let dn = bridge::bundle_info_value(b, bridge::str_new("CFBundleDisplayName", false));
    let n = bridge::str_text(dn).unwrap_or_default();
    if !n.is_empty() {
        return n;
    }
    std::env::args().nth(2).map(|p| p.rsplit('/').next().unwrap_or("").to_string()).unwrap_or_default()
}
unsafe extern "C" fn r_current(_: u64, _: u64) -> u64 { current_running() }
unsafe extern "C" fn r_with_id(_: u64, _: u64, id: u64) -> u64 {
    if text(id) == bundle_id() { array_of(&[current_running()]) } else { empty_array() }
}
unsafe extern "C" fn r_with_pid(_: u64, _: u64, pid: i32) -> u64 {
    if pid as u32 == std::process::id() { current_running() } else { 0 }
}
unsafe extern "C" fn r_bundle(_: u64, _: u64) -> u64 { ns(&bundle_id()) }
unsafe extern "C" fn r_name(_: u64, _: u64) -> u64 { ns(&app_name()) }
unsafe extern "C" fn r_active(_: u64, _: u64) -> u64 { yes(app_state().map(|s| s.active).unwrap_or(false)) }
unsafe extern "C" fn r_hidden(_: u64, _: u64) -> u64 { yes(app_state().map(|s| s.hidden).unwrap_or(false)) }
unsafe extern "C" fn r_policy(_: u64, _: u64) -> i64 { app_state().map(|s| s.policy).unwrap_or(0) }
unsafe extern "C" fn r_pid(_: u64, _: u64) -> i32 { std::process::id() as i32 }
unsafe extern "C" fn r_exec_url(_: u64, _: u64) -> u64 {
    let b = bridge::bundle_main();
    bridge::bundle_exec_url(b) as u64
}
unsafe extern "C" fn r_bundle_url(_: u64, _: u64) -> u64 {
    let b = bridge::bundle_main();
    bridge::bundle_url(b) as u64
}
unsafe extern "C" fn r_arch(_: u64, _: u64) -> i64 { 0x01000007 }
unsafe extern "C" fn r_launch_date(_: u64, _: u64) -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| bridge::date_new(bridge::date_now()) as u64)
}
unsafe extern "C" fn r_activate(_: u64, _: u64, _: u64) -> u64 {
    activate_from_backend();
    1
}
unsafe extern "C" fn r_activate2(_: u64, _: u64, _: u64, _: u64) -> u64 {
    activate_from_backend();
    1
}
unsafe extern "C" fn r_terminate(_: u64, _: u64) -> u64 {
    let a = NS_APP.load(Ordering::SeqCst);
    if a != 0 {
        unsafe { objc::msg_send(a, "terminate:", &[0]) };
    }
    1
}
unsafe extern "C" fn r_icon(_: u64, _: u64) -> u64 { super::image::app_icon() }

// --- NSWorkspace ----------------------------------------------------------------

unsafe extern "C" fn ws_notes(_: u64, _: u64) -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| unsafe { objc::msg_send(class("NSNotificationCenter"), "new", &[]) })
}
unsafe extern "C" fn ws_running(_: u64, _: u64) -> u64 { array_of(&[current_running()]) }
unsafe extern "C" fn ws_front(_: u64, _: u64) -> u64 { current_running() }
unsafe extern "C" fn ws_set_icon(_: u64, _: u64, _: u64, _: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn ws_app_url(_: u64, _: u64, id: u64) -> u64 {
    if text(id) == bundle_id() {
        let b = bridge::bundle_main();
        return bridge::bundle_url(b) as u64;
    }
    0
}
unsafe extern "C" fn ws_app_for_url(_: u64, _: u64, url: u64) -> u64 {
    if url == 0 {
        return 0;
    }
    let s = url_target(url);
    if let Some((scheme, _)) = s.split_once(':') {
        let sl = scheme.to_ascii_lowercase();
        let bid = bundle_id().to_ascii_lowercase();
        if sl == "http" || sl == "https" {
            // Return default Linux browser path as file URL if available.
            for cand in ["/usr/bin/xdg-open", "/opt/zen/zen", "/usr/bin/firefox", "/opt/google/chrome/chrome"] {
                if std::path::Path::new(cand).exists() {
                    return unsafe { objc::msg_send(class("NSURL"), "fileURLWithPath:", &[ns(cand)]) };
                }
            }
        } else if !sl.is_empty() && bid.contains(&sl) {
            let b = bridge::bundle_main();
            return bridge::bundle_url(b) as u64;
        }
    }
    0
}
unsafe extern "C" fn ws_apps_for_url(this: u64, sel: u64, url: u64) -> u64 {
    let u = ws_app_for_url(this, sel, url);
    if u != 0 { array_of(&[u]) } else { empty_array() }
}
unsafe extern "C" fn ws_app_for_uttype(_: u64, _: u64, ut: u64) -> u64 {
    if ut == 0 {
        return 0;
    }
    let id = if responds(ut, "identifier") {
        text(unsafe { objc::msg_send(ut, "identifier", &[]) })
    } else {
        text(ut)
    };
    if id.contains("html") || id.contains("url") {
        for cand in ["/usr/bin/xdg-open", "/opt/zen/zen", "/usr/bin/firefox", "/opt/google/chrome/chrome"] {
            if std::path::Path::new(cand).exists() {
                return unsafe { objc::msg_send(class("NSURL"), "fileURLWithPath:", &[ns(cand)]) };
            }
        }
    }
    0
}
unsafe extern "C" fn ws_apps_for_uttype(this: u64, sel: u64, ut: u64) -> u64 {
    let u = ws_app_for_uttype(this, sel, ut);
    if u != 0 { array_of(&[u]) } else { empty_array() }
}
unsafe extern "C" fn ws_set_default_scheme(_: u64, _: u64, _app_url: u64, _scheme: u64, comp: u64) {
    if comp != 0 {
        crate::frameworks::blocks::invoke_args(comp as *mut u8, &[0]);
    }
}
fn url_target(url: u64) -> String {
    if url == 0 {
        return String::new();
    }
    if let Some(p) = bridge::url_fs_path(url as _) {
        let s = text(unsafe { objc::msg_send(url, "absoluteString", &[]) });
        if s.starts_with("file:") {
            return p;
        }
    }
    let s = text(unsafe { objc::msg_send(url, "absoluteString", &[]) });
    if s.is_empty() { text(url) } else { s }
}
unsafe extern "C" fn ws_open_url_cfg(_: u64, _: u64, url: u64, _cfg: u64, done: u64) {
    crate::desktop::open(&url_target(url));
    if done != 0 {
        super::call_block2(done, 0, 0);
    }
}
unsafe extern "C" fn ws_open_urls_app(_: u64, _: u64, urls: u64, _app: u64, _cfg: u64, done: u64) {
    let n = unsafe { objc::msg_send(urls, "count", &[]) };
    for i in 0..n {
        let u = unsafe { objc::msg_send(urls, "objectAtIndex:", &[i]) };
        crate::desktop::open(&url_target(u));
    }
    if done != 0 {
        super::call_block2(done, 0, 0);
    }
}
unsafe extern "C" fn ws_open_urls_legacy(_: u64, _: u64, urls: u64, _id: u64, _opts: u64, _desc: u64, _ids: u64) -> u64 {
    let n = unsafe { objc::msg_send(urls, "count", &[]) };
    for i in 0..n {
        let u = unsafe { objc::msg_send(urls, "objectAtIndex:", &[i]) };
        crate::desktop::open(&url_target(u));
    }
    1
}
fn is_mac_app_bundle(path: &str) -> bool {
    let p = std::path::Path::new(path);
    path.ends_with(".app") && p.is_dir() && p.join("Contents/Info.plist").is_file()
}

fn spawn_mac_bundle(bundle_path: &str, cfg: u64, legacy_dict: u64) -> Option<u32> {
    let exe = std::env::current_exe().ok()?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("open").arg(bundle_path);
    if cfg != 0 {
        let cfgs = OPEN_CFGS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(st) = cfgs.get(&cfg) {
            for a in &st.arguments {
                cmd.arg(a);
            }
            for (k, v) in &st.environment {
                cmd.env(k, v);
            }
        }
    }
    if legacy_dict != 0 {
        unsafe {
            let args_key = ns("NSWorkspaceLaunchConfigurationArguments");
            let args = objc::msg_send(legacy_dict, "objectForKey:", &[args_key]);
            if args != 0 {
                let n = objc::msg_send(args, "count", &[]);
                for i in 0..n {
                    let a = text(objc::msg_send(args, "objectAtIndex:", &[i]));
                    if !a.is_empty() {
                        cmd.arg(a);
                    }
                }
            }
            let env_key = ns("NSWorkspaceLaunchConfigurationEnvironment");
            let env = objc::msg_send(legacy_dict, "objectForKey:", &[env_key]);
            if env != 0 {
                for (k, v) in bridge::dict_pairs(env as _) {
                    cmd.env(text(k as u64), text(v as u64));
                }
            }
        }
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            extern "C" {
                fn syscall(num: i64, ...) -> i64;
            }
            // Never inherit flock'd instance.lock or IPC FDs into the relaunched app.
            const SYS_CLOSE_RANGE: i64 = 436;
            const CLOSE_RANGE_CLOEXEC: u32 = 1 << 2;
            let _ = syscall(SYS_CLOSE_RANGE, 3u32, u32::MAX, CLOSE_RANGE_CLOEXEC);
            Ok(())
        });
    }
    cmd.spawn().ok().map(|c| c.id())
}

fn launched_running_app() -> u64 {
    let o = unsafe { objc::msg_send(class("NSRunningApplication"), "new", &[]) };
    objc::push_autorelease(o)
}

/// Reopen the running application (Dock click / second-instance handoff):
/// notifies `applicationShouldHandleReopen:hasVisibleWindows:` and surfaces the main window.
pub fn reopen_app() -> bool {
    let app = NS_APP.load(Ordering::SeqCst);
    if app == 0 {
        return false;
    }
    extern "C" fn do_reopen(ctx: usize) {
        let app = ctx as u64;
        unsafe {
            let wins = window::all();
            let has_visible = wins.iter().any(|&w| window::ws(w).map(|s| s.visible).unwrap_or(false));
            let d = delegate();
            let mut should_show = true;
            if d != 0 && objc::msg_send(d, "respondsToSelector:", &[objc::selector("applicationShouldHandleReopen:hasVisibleWindows:")]) != 0 {
                should_show = objc::msg_send(d, "applicationShouldHandleReopen:hasVisibleWindows:", &[app, yes(has_visible)]) != 0;
            }
            activate(app);
            if should_show {
                if let Some(s) = app_state() {
                    s.hidden = false;
                }
                let target = window::all()
                    .into_iter()
                    .find(|&w| window::ws(w).map(|st| st.visible && st.frame.size.width > 10.0).unwrap_or(false))
                    .or_else(|| {
                        window::all()
                            .into_iter()
                            .find(|&w| window::ws(w).map(|st| !st.closed && st.frame.size.width > 10.0).unwrap_or(false))
                    });
                if let Some(w) = target {
                    objc::msg_send(w, "makeKeyAndOrderFront:", &[app]);
                    window::invalidate_all_visible();
                }
            }
        }
    }
    crate::frameworks::dispatch::async_raw(
        &crate::frameworks::dispatch::MAIN_SENTINEL as *const u8 as *mut std::ffi::c_void,
        do_reopen as usize,
        app as usize,
    );
    true
}

#[derive(Default)]
struct OpenCfg {
    arguments: Vec<String>,
    environment: Vec<(String, String)>,
    new_instance: bool,
    activates: bool,
    hides: bool,
    recent: bool,
    prompts: bool,
    subst: bool,
}
static OPEN_CFGS: std::sync::LazyLock<Mutex<std::collections::HashMap<u64, OpenCfg>>> =
    std::sync::LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));

unsafe extern "C" fn cfg_get_args(this: u64, _: u64) -> u64 {
    let g = OPEN_CFGS.lock().unwrap_or_else(|e| e.into_inner());
    let items: Vec<u64> = g.get(&this).map(|c| c.arguments.iter().map(|s| ns(s)).collect()).unwrap_or_default();
    array_of(&items)
}
unsafe extern "C" fn cfg_set_args(this: u64, _: u64, arr: u64) {
    let mut out = Vec::new();
    if arr != 0 {
        let n = objc::msg_send(arr, "count", &[]);
        for i in 0..n {
            out.push(text(objc::msg_send(arr, "objectAtIndex:", &[i])));
        }
    }
    OPEN_CFGS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().arguments = out;
}
unsafe extern "C" fn cfg_get_env(this: u64, _: u64) -> u64 {
    let g = OPEN_CFGS.lock().unwrap_or_else(|e| e.into_inner());
    let pairs = g.get(&this).map(|c| c.environment.clone()).unwrap_or_default();
    let ks: Vec<_> = pairs.iter().map(|(k, _)| bridge::str_new(k, false) as _).collect();
    let vs: Vec<_> = pairs.iter().map(|(_, v)| bridge::str_new(v, false) as _).collect();
    objc::push_autorelease(bridge::dict_from(&ks, &vs, false) as u64)
}
unsafe extern "C" fn cfg_set_env(this: u64, _: u64, dict: u64) {
    let mut out = Vec::new();
    if dict != 0 {
        for (k, v) in bridge::dict_pairs(dict as _) {
            out.push((text(k as u64), text(v as u64)));
        }
    }
    OPEN_CFGS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().environment = out;
}
unsafe extern "C" fn cfg_get_new_inst(this: u64, _: u64) -> u64 {
    yes(OPEN_CFGS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.new_instance).unwrap_or(false))
}
unsafe extern "C" fn cfg_set_new_inst(this: u64, _: u64, v: u64) {
    OPEN_CFGS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().new_instance = v != 0;
}
unsafe extern "C" fn cfg_get_activates(this: u64, _: u64) -> u64 {
    yes(OPEN_CFGS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.activates).unwrap_or(true))
}
unsafe extern "C" fn cfg_set_activates(this: u64, _: u64, v: u64) {
    OPEN_CFGS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().activates = v != 0;
}
unsafe extern "C" fn cfg_get_hides(this: u64, _: u64) -> u64 {
    yes(OPEN_CFGS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.hides).unwrap_or(false))
}
unsafe extern "C" fn cfg_set_hides(this: u64, _: u64, v: u64) {
    OPEN_CFGS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().hides = v != 0;
}
unsafe extern "C" fn cfg_get_recent(this: u64, _: u64) -> u64 {
    yes(OPEN_CFGS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.recent).unwrap_or(true))
}
unsafe extern "C" fn cfg_set_recent(this: u64, _: u64, v: u64) {
    OPEN_CFGS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().recent = v != 0;
}
unsafe extern "C" fn cfg_get_prompts(this: u64, _: u64) -> u64 {
    yes(OPEN_CFGS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.prompts).unwrap_or(true))
}
unsafe extern "C" fn cfg_set_prompts(this: u64, _: u64, v: u64) {
    OPEN_CFGS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().prompts = v != 0;
}
unsafe extern "C" fn cfg_get_subst(this: u64, _: u64) -> u64 {
    yes(OPEN_CFGS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.subst).unwrap_or(true))
}
unsafe extern "C" fn cfg_set_subst(this: u64, _: u64, v: u64) {
    OPEN_CFGS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().subst = v != 0;
}

unsafe extern "C" fn ws_open_app(_: u64, _: u64, url: u64, cfg: u64, done: u64) {
    let target = url_target(url);
    let app = if is_mac_app_bundle(&target) {
        if spawn_mac_bundle(&target, cfg, 0).is_some() { launched_running_app() } else { 0 }
    } else {
        crate::desktop::open(&target);
        launched_running_app()
    };
    if done != 0 {
        super::call_block2(done, app, 0);
    }
}
unsafe extern "C" fn ws_launch(_: u64, _: u64, name: u64) -> u64 {
    let target = text(name);
    if is_mac_app_bundle(&target) {
        yes(spawn_mac_bundle(&target, 0, 0).is_some())
    } else {
        crate::desktop::open(&target);
        1
    }
}
unsafe extern "C" fn ws_launch_url(_: u64, _: u64, url: u64, _o: u64, cfg_dict: u64, err_out: *mut u64) -> u64 {
    if !err_out.is_null() {
        *err_out = 0;
    }
    let target = url_target(url);
    if is_mac_app_bundle(&target) {
        if spawn_mac_bundle(&target, 0, cfg_dict).is_some() {
            return launched_running_app();
        }
        return 0;
    }
    crate::desktop::open(&target);
    launched_running_app()
}
unsafe extern "C" fn ws_open_file_app(_: u64, _: u64, path: u64, _app: u64) -> u64 {
    crate::desktop::open(&text(path));
    1
}
unsafe extern "C" fn ws_reveal(_: u64, _: u64, urls: u64) {
    if unsafe { objc::msg_send(urls, "count", &[]) } > 0 {
        let u = unsafe { objc::msg_send(urls, "objectAtIndex:", &[0]) };
        let p = url_target(u);
        let dir = std::path::Path::new(&p).parent().map(|d| d.display().to_string()).unwrap_or(p);
        crate::desktop::open(&dir);
    }
}
unsafe extern "C" fn ws_select_file(_: u64, _: u64, path: u64, root: u64) -> u64 {
    let p = text(path);
    let target = if p.is_empty() { text(root) } else { std::path::Path::new(&p).parent().map(|d| d.display().to_string()).unwrap_or(p) };
    crate::desktop::open(&target);
    1
}
unsafe extern "C" fn ws_recycle(_: u64, _: u64, urls: u64, done: u64) {
    let n = unsafe { objc::msg_send(urls, "count", &[]) };
    for i in 0..n {
        let u = unsafe { objc::msg_send(urls, "objectAtIndex:", &[i]) };
        let p = url_target(u);
        let _ = std::process::Command::new("gio").args(["trash", &p]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
    }
    if done != 0 {
        super::call_block2(done, 0, 0);
    }
}
unsafe extern "C" fn ws_is_package(_: u64, _: u64, path: u64) -> u64 {
    let p = text(path);
    yes([".app", ".bundle", ".framework", ".plugin", ".pkg"].iter().any(|s| p.ends_with(s)))
}
unsafe extern "C" fn ws_type_of_file(_: u64, _: u64, path: u64, _err: u64) -> u64 {
    let p = text(path);
    let t = if std::path::Path::new(&p).is_dir() { "public.folder" } else { "public.data" };
    ns(t)
}
unsafe extern "C" fn ws_volumes(_: u64, _: u64) -> u64 { array_of(&[ns("/")]) }
unsafe extern "C" fn cfg_new(cls: u64, _: u64) -> u64 {
    let o = unsafe { objc::msg_send(cls, "new", &[]) };
    objc::push_autorelease(o)
}

/// `NSApplicationMain`: principal class from Info.plist, main nib, then `-run`.
pub unsafe extern "C" fn NSApplicationMain(_argc: i32, _argv: *const *const i8) -> i32 {
    let b = bridge::bundle_main();
    let pc = bridge::str_text(bridge::bundle_info_value(b, bridge::str_new("NSPrincipalClass", false))).unwrap_or_default();
    let mut cls = if pc.is_empty() { 0 } else { super::nib::lookup_class(&pc) };
    if cls == 0 {
        cls = class("NSApplication");
    }
    let app = unsafe { objc::msg_send(cls, "sharedApplication", &[]) };
    let nib = bridge::str_text(bridge::bundle_info_value(b, bridge::str_new("NSMainNibFile", false))).unwrap_or_default();
    if !nib.is_empty() {
        if !super::nib::load_named(&nib, app, 0) && debug() {
            eprintln!("obuntu-mac: AppKit: main nib {nib} not loaded");
        }
    }
    unsafe { objc::msg_send(app, "run", &[]) };
    0
}

/// `NSApplicationLoad`: makes Cocoa usable from a non-AppKit program.
pub unsafe extern "C" fn NSApplicationLoad() -> u8 {
    let _ = shared();
    1
}

fn obuntu_appearance_json() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    std::fs::read_to_string(format!("{home}/.config/obuntu/appearance.json")).unwrap_or_default()
}
/// Obuntu's "animations off" switch (obuntu-toggle animations) writes reduce_motion.
unsafe extern "C" fn ws_reduce_motion(_: u64, _: u64) -> u64 {
    let t = obuntu_appearance_json();
    yes(t.contains("\"reduce_motion\": true") || t.contains("\"reduce_motion\":true"))
}
/// AT-SPI: org.a11y.Status.ScreenReaderEnabled on the session's org.a11y.Bus.
unsafe extern "C" fn ws_screen_reader(_: u64, _: u64) -> u64 {
    yes(super::access::screen_reader_enabled())
}
unsafe extern "C" fn ws_wallpaper(_: u64, _: u64, _screen: u64) -> u64 {
    let t = obuntu_appearance_json();
    let Some(i) = t.find("\"wallpaper\"") else { return 0 };
    let rest = &t[i + 11..];
    let Some(q) = rest.find('"') else { return 0 };
    let rest = &rest[q + 1..];
    let Some(e) = rest.find('"') else { return 0 };
    let path = &rest[..e];
    if path.is_empty() {
        return 0;
    }
    unsafe { objc::msg_send(class("NSURL"), "fileURLWithPath:", &[ns(path)]) }
}
unsafe extern "C" fn ws_volumes_real(_: u64, _: u64) -> u64 {
    let m = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    let mut v = Vec::new();
    for line in m.lines() {
        let mut f = line.split_whitespace();
        let (Some(dev), Some(mp)) = (f.next(), f.next()) else { continue };
        if dev.starts_with("/dev/") {
            v.push(ns(&mp.replace("\\040", " ")));
        }
    }
    array_of(&v)
}
