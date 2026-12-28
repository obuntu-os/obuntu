//! Whether the app is the one in use, which the desktop says by where the keys go.
//!
//! The keys leave one window before they enter the next, so an app only stops being the one in
//! use when they have been nowhere of its for a moment.

use crate::app::{APP_ACTIVE, APP_DELEGATE};
use crate::state::post_notification_and_delegate;
use crate::window::{windows, WindowState};
use obuntu_abi_darwin::sync;
use obuntu_abi_foundation::support::*;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// The window of ours that has the keys, or 0.
static HAS_KEYS: AtomicUsize = AtomicUsize::new(0);
/// Counts what happened, so that what waits knows whether something has since.
static CHANGES: AtomicU64 = AtomicU64::new(0);
/// The windows that were key and main when another app came into use.
static WAS_KEY: AtomicUsize = AtomicUsize::new(0);
static WAS_MAIN: AtomicUsize = AtomicUsize::new(0);

const A_MOMENT: i64 = 60_000_000;
/// How long a new window may take to be given the keys.
const AT_FIRST: i64 = 1_500_000_000;

fn tell(which: &str) {
    let app = send(class("NSApplication"), "sharedApplication", &[]);
    let delegate = APP_DELEGATE.load(Ordering::Acquire) as *mut c_void;
    post_notification_and_delegate(&format!("NSApplication{which}Notification"), app, delegate, &format!("application{which}:"));
}
fn holder(is: impl Fn(&WindowState) -> bool) -> usize {
    windows().lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(_, w)| !w.closed && is(w)).map_or(0, |(&id, _)| id)
}
fn is_there(w: usize) -> bool {
    windows().lock().unwrap_or_else(|e| e.into_inner()).get(&w).is_some_and(|w| w.visible && !w.closed)
}

pub fn keys_entered(window: usize) {
    HAS_KEYS.store(window, Ordering::Release);
    CHANGES.fetch_add(1, Ordering::AcqRel);
    become_active();
    // One that is over another has no keys of its own from the desktop, and stays the one in use.
    let key = holder(|w| w.is_key);
    if key == 0 || key != window && !crate::panels::is_seated(key) {
        send(window as Id, "makeKeyWindow", &[]);
        send(window as Id, "makeMainWindow", &[]);
    }
}
pub fn keys_left(window: usize) {
    if HAS_KEYS.compare_exchange(window, 0, Ordering::AcqRel, Ordering::Acquire).is_ok() {
        resign_after(A_MOMENT);
    }
}
/// A window was put on the desktop, or the app wants to be the one in use: it is, unless the
/// desktop does not give it the keys.
pub fn hopes_for_keys() {
    if HAS_KEYS.load(Ordering::Acquire) == 0 {
        resign_after(AT_FIRST);
    }
}
fn resign_after(time: i64) {
    let now = CHANGES.fetch_add(1, Ordering::AcqRel) + 1;
    extern "C" fn then(change: *mut c_void) {
        if CHANGES.load(Ordering::Acquire) == change as u64 && HAS_KEYS.load(Ordering::Acquire) == 0 {
            resign_active();
        }
    }
    sync::dispatch_after_f(sync::dispatch_time(0, time), sync::dispatch_get_main_queue(), now as *mut c_void, then);
}

fn resign_active() {
    if !APP_ACTIVE.load(Ordering::Acquire) {
        return;
    }
    tell("WillResignActive");
    let (key, main) = (holder(|w| w.is_key), holder(|w| w.is_main));
    APP_ACTIVE.store(false, Ordering::Release);
    WAS_KEY.store(key, Ordering::Release);
    WAS_MAIN.store(main, Ordering::Release);
    if key != 0 {
        send(key as Id, "resignKeyWindow", &[]);
    }
    if main != 0 {
        send(main as Id, "resignMainWindow", &[]);
    }
    tell("DidResignActive");
    crate::more_calls::activity(false);
    crate::events::post_own(crate::events::Own::Deactivated, 0);
}
pub fn become_active() {
    if APP_ACTIVE.swap(true, Ordering::AcqRel) {
        return;
    }
    tell("WillBecomeActive");
    let (key, main) = (WAS_KEY.swap(0, Ordering::AcqRel), WAS_MAIN.swap(0, Ordering::AcqRel));
    if is_there(key) && holder(|w| w.is_key) == 0 {
        send(key as Id, "makeKeyWindow", &[]);
    }
    if is_there(main) && holder(|w| w.is_main) == 0 {
        send(main as Id, "makeMainWindow", &[]);
    }
    tell("DidBecomeActive");
    crate::more_calls::activity(true);
    crate::events::post_own(crate::events::Own::Activated, 0);
}

/// Brings the app to the front for something the person did elsewhere, for which the desktop gave
/// a token.
pub fn bring_to_front(token: &str) {
    let last = WAS_KEY.load(Ordering::Acquire);
    let mut all = windows().lock().unwrap_or_else(|e| e.into_inner());
    let which = if all.get(&last).is_some_and(|w| w.wayland.is_some()) { Some(last) } else { all.iter().find(|(_, w)| w.visible && !w.closed && w.wayland.is_some()).map(|(&id, _)| id) };
    if let Some(w) = which.and_then(|id| all.get_mut(&id)).and_then(|w| w.wayland.as_mut()) {
        let _ = w.activate(token);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_darwin::runloop;
    use std::time::{Duration, Instant};

    #[test]
    fn an_app_is_in_use_while_one_of_its_windows_has_the_keys() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        crate::init_appkit_classes();
        static SAID: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
        extern "C-unwind" fn note(_: Id, _: Sel, n: Id) {
            SAID.lock().unwrap().push(string(send(n, "name", &[])).unwrap_or_default());
        }
        let watcher = obuntu_abi_foundation::payload::subclass("FocusTestWatcher", "NSObject");
        methods(watcher, &[("note:", note as P)]);
        let watcher = Held::new(objc_autorelease(send(watcher, "new", &[])));
        let center = send(class("NSNotificationCenter"), "defaultCenter", &[]);
        for n in ["NSApplicationDidBecomeActiveNotification", "NSApplicationDidResignActiveNotification"] {
            send(center, "addObserver:selector:name:object:", &[watcher.get() as usize, obuntu_abi_objc::selector::intern_sel("note:") as usize, text(n) as usize, 0]);
        }
        let app = send(class("NSApplication"), "sharedApplication", &[]);
        let window = || {
            let w = send(class("NSWindow"), "new", &[]);
            with_window(w, |w| (w.style_mask, w.visible) = (15, true));
            w as usize
        };
        fn with_window(w: Id, f: impl FnOnce(&mut WindowState)) {
            f(windows().lock().unwrap().get_mut(&(w as usize)).unwrap());
        }
        let is_key = |w: usize| asks(w as Id, "isKeyWindow", &[]);
        let run = |ms: u64| {
            let from = Instant::now();
            while from.elapsed() < Duration::from_millis(ms) {
                runloop::cf_runloop_pump_once(runloop::cf_runloop_get_main());
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        let (a, b) = (window(), window());
        keys_entered(a);
        assert!(asks(app, "isActive", &[]) && is_key(a));
        // From one window to another the app stays in use.
        SAID.lock().unwrap().clear();
        keys_left(a);
        keys_entered(b);
        run(150);
        assert!(is_key(b) && !is_key(a));
        assert!(SAID.lock().unwrap().is_empty());
        keys_left(b);
        run(150);
        assert!(!asks(app, "isActive", &[]) && !is_key(b));
        assert_eq!(*SAID.lock().unwrap(), ["NSApplicationDidResignActiveNotification"]);
        keys_entered(b);
        assert!(asks(app, "isActive", &[]) && is_key(b));
        assert_eq!(SAID.lock().unwrap().len(), 2);
        send(center, "removeObserver:", &[watcher.get() as usize]);
        for w in [a, b] {
            with_window(w as Id, |w| (w.visible, w.closed, w.is_key, w.is_main) = (false, true, false, false));
        }
        HAS_KEYS.store(0, Ordering::Release);
    }

    /// An app that waits for its next event goes on when its window has another size: Blender
    /// draws for the old one until then.
    #[test]
    fn an_app_that_waits_hears_of_its_windows_new_size() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        crate::init_appkit_classes();
        let app = send(class("NSApplication"), "sharedApplication", &[]);
        const APP_KIT_DEFINED: usize = 13;
        let next = || send(app, "nextEventMatchingMask:untilDate:inMode:dequeue:", &[1 << APP_KIT_DEFINED, 0, text("kCFRunLoopDefaultMode") as usize, 1]);
        while !next().is_null() {}
        let w = send(class("NSWindow"), "new", &[]);
        crate::window::resize_window(w, obuntu_bridge_cg::CGRect::new(0.0, 0.0, 321.0, 123.0));
        let e = next();
        assert_eq!((send(e, "type", &[]) as usize, send(e, "subtype", &[]) as usize as i16), (APP_KIT_DEFINED, crate::events::Own::WindowMoved as i16));
        crate::window::resize_window(w, obuntu_bridge_cg::CGRect::new(0.0, 0.0, 321.0, 123.0));
        assert!(next().is_null(), "nothing changed");
        windows().lock().unwrap().remove(&(w as usize));
    }
}
