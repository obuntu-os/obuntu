//! Showing, hiding and closing windows, and which one is key and main.
//!
//! As in AppKit, every way of showing or hiding a window goes through
//! `-orderWindow:relativeTo:`, and becoming or ceasing to be key or main through
//! `-becomeKeyWindow` and its relatives. Apps override those to follow a window's state.

use crate::state::post_notification_and_delegate;
use crate::window::{attach_and_present_wayland, composite_window, windows, WindowState};
use obuntu_abi_objc::runtime::{class_addMethod, objc_msgSend, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::{c_char, c_void};

const ORDER_ABOVE: isize = 1;
const ORDER_OUT: isize = 0;
const ORDER_BELOW: isize = -1;

type Window = *mut c_void;

fn send(win: Window, sel: &str) -> *mut c_void {
    objc_msgSend(win, intern_sel(sel), 0, 0, 0, 0)
}

fn order(win: Window, place: isize) {
    objc_msgSend(win, intern_sel("orderWindow:relativeTo:"), place as usize, 0, 0, 0);
}

fn with<R>(win: Window, f: impl FnOnce(&mut WindowState) -> R) -> Option<R> {
    windows().lock().unwrap().get_mut(&(win as usize)).map(f)
}

fn notify(win: Window, name: &str, delegate_sel: &str) {
    let delegate = with(win, |w| w.delegate).unwrap_or(0);
    post_notification_and_delegate(name, win, delegate as *mut c_void, delegate_sel);
}

/// `-orderWindow:relativeTo:`: puts the window on screen, or takes it off.
extern "C-unwind" fn order_window(win: Window, _: *const c_char, place: isize, _other: isize) {
    let show = place != ORDER_OUT;
    let Some(was_visible) = with(win, |w| {
        let was = w.visible;
        w.visible = show;
        if show {
            w.miniaturized = false;
            w.closed = false;
            w.dirty = true;
        } else {
            // Taking away its surface is what hides a window on Wayland.
            w.wayland = None;
        }
        was
    }) else {
        return;
    };
    if show {
        // One without a frame of its own goes over the window it belongs to.
        let over = crate::panels::wants_host(win as usize).filter(|_| with(win, |w| w.wayland.is_none()) == Some(true));
        if crate::panels::is_seated(win as usize) || over.is_some_and(|o| crate::panels::sit(win as usize, o, false)) {
            crate::panels::moved(win as usize);
        } else if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            let _ = attach_and_present_wayland(win as usize);
        } else {
            composite_window(win as usize);
        }
    } else {
        crate::panels::leave(win as usize);
        resign(win);
    }
    if show != was_visible {
        notify(win, "NSWindowDidChangeOcclusionStateNotification", "windowDidChangeOcclusionState:");
        if show {
            notify(win, "NSWindowDidExposeNotification", "windowDidExpose:");
        }
    }
}

fn resign(win: Window) {
    let (key, main) = with(win, |w| (w.is_key, w.is_main)).unwrap_or_default();
    if key {
        send(win, "resignKeyWindow");
    }
    if main {
        send(win, "resignMainWindow");
    }
}

extern "C-unwind" fn make_key_and_order_front(win: Window, _: *const c_char, _sender: usize) {
    order(win, ORDER_ABOVE);
    send(win, "makeKeyWindow");
    send(win, "makeMainWindow");
}
extern "C-unwind" fn order_front(win: Window, _: *const c_char, _sender: usize) {
    order(win, ORDER_ABOVE);
}
extern "C-unwind" fn order_back(win: Window, _: *const c_char, _sender: usize) {
    order(win, ORDER_BELOW);
}
extern "C-unwind" fn order_out(win: Window, _: *const c_char, _sender: usize) {
    order(win, ORDER_OUT);
}

extern "C-unwind" fn can_become_key(win: Window, _: *const c_char) -> bool {
    const TITLED: usize = 1;
    const RESIZABLE: usize = 1 << 3;
    let is_popover = obuntu_abi_foundation::props::load(win, "popover") != 0;
    is_popover || with(win, |w| w.style_mask & (TITLED | RESIZABLE) != 0).unwrap_or(false)
}
extern "C-unwind" fn can_become_main(win: Window, sel: *const c_char) -> bool {
    can_become_key(win, sel) && with(win, |w| w.visible).unwrap_or(false)
}

fn holder(is: impl Fn(&WindowState) -> bool) -> Option<usize> {
    windows().lock().unwrap().iter().find(|(_, w)| is(w)).map(|(&id, _)| id)
}

extern "C-unwind" fn make_key(win: Window, _: *const c_char) {
    if send(win, "canBecomeKeyWindow") as usize & 0xff == 0 || with(win, |w| w.is_key) != Some(false) {
        return;
    }
    if let Some(previous) = holder(|w| w.is_key) {
        send(previous as Window, "resignKeyWindow");
    }
    let first = with(win, |w| {
        w.is_key = true;
        if w.first_responder == 0 { w.initial_first_responder } else { 0 }
    });
    if let Some(view @ 1..) = first {
        objc_msgSend(win, intern_sel("makeFirstResponder:"), view, 0, 0, 0);
    }
    send(win, "becomeKeyWindow");
}

extern "C-unwind" fn make_main(win: Window, _: *const c_char) {
    if send(win, "canBecomeMainWindow") as usize & 0xff == 0 || with(win, |w| w.is_main) != Some(false) {
        return;
    }
    if let Some(previous) = holder(|w| w.is_main) {
        send(previous as Window, "resignMainWindow");
    }
    with(win, |w| w.is_main = true);
    send(win, "becomeMainWindow");
}

extern "C-unwind" fn become_key(win: Window, _: *const c_char) {
    notify(win, "NSWindowDidBecomeKeyNotification", "windowDidBecomeKey:");
}
extern "C-unwind" fn become_main(win: Window, _: *const c_char) {
    notify(win, "NSWindowDidBecomeMainNotification", "windowDidBecomeMain:");
}
extern "C-unwind" fn resign_key(win: Window, _: *const c_char) {
    with(win, |w| w.is_key = false);
    notify(win, "NSWindowDidResignKeyNotification", "windowDidResignKey:");
}
extern "C-unwind" fn resign_main(win: Window, _: *const c_char) {
    with(win, |w| w.is_main = false);
    notify(win, "NSWindowDidResignMainNotification", "windowDidResignMain:");
}

extern "C-unwind" fn close(win: Window, _: *const c_char) {
    if with(win, |w| w.closed) != Some(false) {
        return;
    }
    notify(win, "NSWindowWillCloseNotification", "windowWillClose:");
    order(win, ORDER_OUT);
    with(win, |w| w.closed = true);
    crate::documents::window_closed(win);
}

/// `-performClose:`, also what the desktop's close button does: the app may refuse.
extern "C-unwind" fn perform_close(win: Window, _: *const c_char, _sender: usize) {
    let should = intern_sel("windowShouldClose:");
    let delegate = with(win, |w| w.delegate).unwrap_or(0) as *mut c_void;
    for asked in [delegate, win] {
        if !asked.is_null() && objc_msgSend(asked, intern_sel("respondsToSelector:"), should as usize, 0, 0, 0) as usize & 0xff != 0 {
            if objc_msgSend(asked, should, win as usize, 0, 0, 0) as usize & 0xff == 0 {
                return;
            }
            break;
        }
    }
    if crate::documents::may_close(win) {
        send(win, "close");
    }
}

pub fn register(cls: *mut ObjcClass) {
    let methods: [(&str, *const c_void); 16] = [
        ("orderWindow:relativeTo:", order_window as *const c_void),
        ("makeKeyAndOrderFront:", make_key_and_order_front as *const c_void),
        ("orderFront:", order_front as *const c_void),
        ("orderFrontRegardless", order_front as *const c_void),
        ("orderBack:", order_back as *const c_void),
        ("orderOut:", order_out as *const c_void),
        ("canBecomeKeyWindow", can_become_key as *const c_void),
        ("canBecomeMainWindow", can_become_main as *const c_void),
        ("makeKeyWindow", make_key as *const c_void),
        ("makeMainWindow", make_main as *const c_void),
        ("becomeKeyWindow", become_key as *const c_void),
        ("becomeMainWindow", become_main as *const c_void),
        ("resignKeyWindow", resign_key as *const c_void),
        ("resignMainWindow", resign_main as *const c_void),
        ("close", close as *const c_void),
        ("performClose:", perform_close as *const c_void),
    ];
    for (sel, imp) in methods {
        class_addMethod(cls, intern_sel(sel), imp, std::ptr::null());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::create_window_for_class;
    use obuntu_abi_objc::runtime::{objc_allocateClassPair, objc_getClass, objc_registerClassPair};
    use obuntu_bridge_cg::CGRect;
    use std::sync::Mutex;

    static CALLS: Mutex<Vec<(usize, String)>> = Mutex::new(Vec::new());

    fn log(win: Window, what: &str) {
        CALLS.lock().unwrap().push((win as usize, what.into()));
    }
    extern "C-unwind" fn watched_order(win: Window, sel: *const c_char, place: isize, other: isize) {
        log(win, &format!("order {place}"));
        order_window(win, sel, place, other);
    }
    extern "C-unwind" fn watched_become_key(win: Window, sel: *const c_char) {
        log(win, "key");
        become_key(win, sel);
    }
    extern "C-unwind" fn watched_resign_key(win: Window, sel: *const c_char) {
        log(win, "not key");
        resign_key(win, sel);
    }

    /// Chromium starts drawing when its override of `orderWindow:relativeTo:` runs.
    #[test]
    fn every_way_of_showing_a_window_reaches_the_override() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        obuntu_abi_foundation::init_foundation_classes();
        crate::init_appkit_classes();
        let base = objc_getClass(c"NSWindow".as_ptr());
        let cls = objc_allocateClassPair(base, c"OrderTestWindow".as_ptr(), 0);
        for (sel, imp) in [
            ("orderWindow:relativeTo:", watched_order as *const c_void),
            ("becomeKeyWindow", watched_become_key as *const c_void),
            ("resignKeyWindow", watched_resign_key as *const c_void),
        ] {
            class_addMethod(cls, intern_sel(sel), imp, std::ptr::null());
        }
        objc_registerClassPair(cls);
        let frame = CGRect::new(0.0, 0.0, 200.0, 100.0);
        let (a, b) = (create_window_for_class(cls, "a", frame, 1), create_window_for_class(cls, "b", frame, 1));
        let borderless = create_window_for_class(cls, "c", frame, 0);
        let calls = |w: Window| -> Vec<String> { CALLS.lock().unwrap().iter().filter(|(o, _)| *o == w as usize).map(|(_, c)| c.clone()).collect() };
        send(a, "makeKeyAndOrderFront:");
        assert_eq!(calls(a), ["order 1", "key"]);
        assert_ne!(send(a, "isVisible") as usize & 0xff, 0);
        send(b, "makeKeyAndOrderFront:");
        assert_eq!(calls(a), ["order 1", "key", "not key"]);
        send(b, "orderOut:");
        assert_eq!(calls(b), ["order 1", "key", "order 0", "not key"]);
        assert_eq!(send(b, "isVisible") as usize & 0xff, 0);
        send(borderless, "makeKeyAndOrderFront:");
        assert_eq!(calls(borderless), ["order 1"], "a window with no title bar cannot be key");
        send(a, "close");
        assert_eq!(calls(a).last().unwrap(), "order 0");
    }
}
