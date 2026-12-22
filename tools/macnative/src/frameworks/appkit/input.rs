//! Backend input → NSEvent. The Wayland seat and the tests both enter here, so
//! the same path (queue → -[NSApplication sendEvent:] → -[NSWindow sendEvent:])
//! is exercised either way.
//!
//! Positions are surface-local logical pixels with the origin at the top left
//! (Wayland's convention); they become AppKit window coordinates here.

use super::event::{self, Ev};
use super::keys;
use super::support::*;
use super::window;
use std::sync::Mutex;

struct Pointer {
    win: u64,
    x: f64,
    y: f64,
    buttons: u64,
    last_down: (f64, f64, f64, i64, u64),
}
static PTR: Mutex<Pointer> = Mutex::new(Pointer { win: 0, x: 0.0, y: 0.0, buttons: 0, last_down: (0.0, 0.0, 0.0, 0, 0) });

/// Linux evdev button codes.
pub const BTN_LEFT: u32 = 0x110;
pub const BTN_RIGHT: u32 = 0x111;
pub const BTN_MIDDLE: u32 = 0x112;

/// Use Ctrl as Command (Linux muscle memory: Ctrl+C copies). On by default;
/// `OBUNTU_MAC_CTRL_IS_COMMAND=0` keeps the physical mapping.
fn ctrl_is_command() -> bool {
    std::env::var("OBUNTU_MAC_CTRL_IS_COMMAND").map(|v| v != "0").unwrap_or(true)
}

/// Translate Linux modifier state (shift, ctrl, alt, super, caps) into AppKit flags.
pub fn mac_mods(shift: bool, ctrl: bool, alt: bool, logo: bool, caps: bool) -> u64 {
    let mut m = 0;
    if shift {
        m |= keys::SHIFT;
    }
    if caps {
        m |= keys::CAPS;
    }
    if alt {
        m |= keys::OPTION;
    }
    if ctrl_is_command() {
        if ctrl {
            m |= keys::COMMAND;
        }
        if logo {
            m |= keys::CONTROL;
        }
    } else {
        if ctrl {
            m |= keys::CONTROL;
        }
        if logo {
            m |= keys::COMMAND;
        }
    }
    m
}

fn win_point(win: u64, x: f64, y: f64) -> (f64, f64) {
    let f = window::frame_of(win);
    (x, f.size.height - y)
}

fn update_screen_mouse(win: u64, x: f64, y: f64) {
    let f = window::frame_of(win);
    let (wx, wy) = win_point(win, x, y);
    event::set_mouse_screen(f.origin.x + wx, f.origin.y + wy);
}

pub fn pointer_enter(win: u64, x: f64, y: f64) {
    {
        let mut p = PTR.lock().unwrap_or_else(|e| e.into_inner());
        p.win = win;
        p.x = x;
        p.y = y;
    }
    update_screen_mouse(win, x, y);
    let (wx, wy) = win_point(win, x, y);
    if let Some(w) = window::ws(win) {
        w.mouse_inside = true;
    }
    post(Ev { ty: event::MOUSE_MOVED, x: wx, y: wy, window: win, window_number: window::number_of(win), mods: event::mods(), ..Default::default() });
}

pub fn pointer_leave(win: u64) {
    {
        let mut p = PTR.lock().unwrap_or_else(|e| e.into_inner());
        if p.win == win {
            p.win = 0;
        }
    }
    if let Some(w) = window::ws(win) {
        w.mouse_inside = false;
    }
    post(Ev { ty: event::MOUSE_EXITED, x: -1.0e9, y: -1.0e9, window: win, window_number: window::number_of(win), ..Default::default() });
}

pub fn pointer_motion(win: u64, x: f64, y: f64) {
    let (buttons, dx, dy) = {
        let mut p = PTR.lock().unwrap_or_else(|e| e.into_inner());
        let dx = x - p.x;
        let dy = y - p.y;
        p.win = win;
        p.x = x;
        p.y = y;
        (p.buttons, dx, dy)
    };
    update_screen_mouse(win, x, y);
    let (wx, wy) = win_point(win, x, y);
    let ty = if buttons & 1 != 0 {
        event::LEFT_DRAGGED
    } else if buttons & 2 != 0 {
        event::RIGHT_DRAGGED
    } else if buttons != 0 {
        event::OTHER_DRAGGED
    } else {
        event::MOUSE_MOVED
    };
    post(Ev { ty, x: wx, y: wy, dx, dy, window: win, window_number: window::number_of(win), mods: event::mods(), button: if ty == event::RIGHT_DRAGGED { 1 } else if ty == event::OTHER_DRAGGED { 2 } else { 0 }, ..Default::default() });
}

pub fn pointer_button(win: u64, button: u32, pressed: bool) {
    let bit = match button {
        BTN_LEFT => 1,
        BTN_RIGHT => 2,
        BTN_MIDDLE => 4,
        b => 1u64 << (b.saturating_sub(BTN_LEFT).min(30)),
    };
    let (x, y, click) = {
        let mut p = PTR.lock().unwrap_or_else(|e| e.into_inner());
        if pressed {
            p.buttons |= bit;
        } else {
            p.buttons &= !bit;
        }
        event::set_buttons(p.buttons);
        let t = now();
        let mut click = 1;
        if pressed {
            let (lx, ly, lt, lc, lb) = p.last_down;
            if lb == bit && t - lt < event::double_click_interval() && (lx - p.x).abs() < 4.0 && (ly - p.y).abs() < 4.0 {
                click = lc + 1;
            }
            p.last_down = (p.x, p.y, t, click, bit);
        } else {
            click = p.last_down.3.max(1);
        }
        (p.x, p.y, click)
    };
    let (wx, wy) = win_point(win, x, y);
    let mods = event::mods();
    let ty = match (button, pressed) {
        (BTN_LEFT, true) => event::LEFT_DOWN,
        (BTN_LEFT, false) => event::LEFT_UP,
        (BTN_RIGHT, true) => event::RIGHT_DOWN,
        (BTN_RIGHT, false) => event::RIGHT_UP,
        (_, true) => event::OTHER_DOWN,
        (_, false) => event::OTHER_UP,
    };
    let num = match button {
        BTN_LEFT => 0,
        BTN_RIGHT => 1,
        BTN_MIDDLE => 2,
        b => (b - BTN_LEFT) as i64,
    };
    post(Ev { ty, x: wx, y: wy, window: win, window_number: window::number_of(win), mods, click, button: num, pressure: if pressed { 1.0 } else { 0.0 }, ..Default::default() });
}

/// Scroll. `dx`/`dy` in logical pixels (precise) or wheel lines; positive y = content moves down
/// (AppKit sign: scrolling the wheel towards the user gives negative deltaY).
pub fn pointer_axis(win: u64, dx: f64, dy: f64, precise: bool, phase: u64, momentum: u64) {
    let (x, y) = {
        let p = PTR.lock().unwrap_or_else(|e| e.into_inner());
        (p.x, p.y)
    };
    let (wx, wy) = win_point(win, x, y);
    // Wayland: positive = down/right. AppKit: positive deltaY = up.
    // Standard desktop mouse wheel click is ~3 lines (~108 px); precise touchpad events arrive in px.
    let (sx, sy) = if precise { (-dx, -dy) } else { (-dx * 36.0, -dy * 36.0) };
    let (line_x, line_y) = if precise { (sx / 10.0, sy / 10.0) } else { (-dx, -dy) };
    post(Ev {
        ty: event::SCROLL,
        x: wx,
        y: wy,
        window: win,
        window_number: window::number_of(win),
        mods: event::mods(),
        dx: line_x,
        dy: line_y,
        scroll_x: sx,
        scroll_y: sy,
        precise,
        phase,
        momentum,
        ..Default::default()
    });
}

pub fn modifiers(mods: u64) {
    let old = event::mods();
    event::set_mods(mods);
    if old != mods {
        let win = window::key_window();
        if win != 0 {
            let changed = old ^ mods;
            let code: u16 = if changed & keys::SHIFT != 0 {
                0x38
            } else if changed & keys::COMMAND != 0 {
                0x37
            } else if changed & keys::OPTION != 0 {
                0x3A
            } else if changed & keys::CONTROL != 0 {
                0x3B
            } else {
                0x39
            };
            post(Ev { ty: event::FLAGS_CHANGED, key: code, mods, window: win, window_number: window::number_of(win), ..Default::default() });
        }
    }
}

/// A key press or release. `text` is what the keymap produced (None = use the US table).
pub fn key(win: u64, evdev: u32, pressed: bool, text: Option<&str>, repeat: bool) {
    let code = keys::mac_keycode(evdev);
    if code == 0xFF {
        return;
    }
    if keys::is_modifier_code(code) {
        return; // modifiers arrive through `modifiers`
    }
    let mods = event::mods();
    let shift = mods & keys::SHIFT != 0;
    let chars: String = if let Some(c) = keys::function_chars(code) {
        c.to_string()
    } else if let Some(t) = text.filter(|t| !t.is_empty()) {
        // Return/Backspace from xkb come as \r / \x08; AppKit uses \r and \x7f.
        if t == "\u{8}" { "\u{7f}".into() } else { t.to_string() }
    } else {
        keys::chars_for_mac(code, shift).to_string()
    };
    let ign = if let Some(c) = keys::function_chars(code) {
        c.to_string()
    } else {
        let base = keys::chars_for_mac(code, false);
        if base.is_empty() { chars.clone() } else if shift { keys::chars_for_mac(code, true).to_string() } else { base.to_string() }
    };
    let mods_out = if keys::function_chars(code).is_some() { mods | keys::FUNCTION | if (0x7B..=0x7E).contains(&code) { keys::NUMERIC } else { 0 } } else { mods };
    let target = if win != 0 { win } else { window::key_window() };
    post(Ev {
        ty: if pressed { event::KEY_DOWN } else { event::KEY_UP },
        key: code,
        chars,
        chars_ign: ign,
        mods: mods_out,
        repeat,
        window: target,
        window_number: window::number_of(target),
        ..Default::default()
    });
}

pub fn focus(win: u64, focused: bool) {
    window::on_focus(win, focused);
}

fn post(ev: Ev) {
    let obj = event::make(ev);
    event::post(obj, false);
}
