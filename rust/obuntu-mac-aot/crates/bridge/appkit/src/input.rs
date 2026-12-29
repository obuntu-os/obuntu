//! Keyboard and mouse input: compositor input becomes `NSEvent`s on the application's
//! event queue, and AppKit's dispatch delivers them — `-[NSApplication sendEvent:]`
//! (key equivalents first), `-[NSWindow sendEvent:]` (hit testing, mouse tracking, the
//! first responder), the responder chain, and the standard control behaviours (buttons
//! click, text fields edit through `-interpretKeyEvents:`).
//!
//! Modifier keys: by default the Linux Control key acts as Command (the shortcut key on
//! Linux keyboards, while the Super key belongs to the desktop), Super as Control, Alt as
//! Option. `OBUNTU_MAC_KEYS=physical` keeps Control as Control and Super as Command.

use crate::events::{make_event, EventSpec};
use crate::extra_classes::{override_class_method as add_class_method, override_method as add_method};
use obuntu_abi_objc::runtime::{class_getMethodImplementation, class_respondsToSelector, objc_getClass, objc_msgSend, object_getClass, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CGPoint, CGRect};
use obuntu_bridge_wayland::{KeyInput, Modifiers, WaylandEvent};
use std::ffi::{c_char, c_void};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

// NSEventType
pub const LEFT_MOUSE_DOWN: usize = 1;
pub const LEFT_MOUSE_UP: usize = 2;
pub const RIGHT_MOUSE_DOWN: usize = 3;
pub const RIGHT_MOUSE_UP: usize = 4;
pub const MOUSE_MOVED: usize = 5;
pub const LEFT_MOUSE_DRAGGED: usize = 6;
pub const RIGHT_MOUSE_DRAGGED: usize = 7;
pub const MOUSE_ENTERED: usize = 8;
pub const MOUSE_EXITED: usize = 9;
pub const KEY_DOWN: usize = 10;
pub const KEY_UP: usize = 11;
pub const FLAGS_CHANGED: usize = 12;
pub const SCROLL_WHEEL: usize = 22;
pub const OTHER_MOUSE_DOWN: usize = 25;
pub const OTHER_MOUSE_UP: usize = 26;
pub const OTHER_MOUSE_DRAGGED: usize = 27;

// NSEventModifierFlags
pub const FLAG_CAPS_LOCK: usize = 1 << 16;
pub const FLAG_SHIFT: usize = 1 << 17;
pub const FLAG_CONTROL: usize = 1 << 18;
pub const FLAG_OPTION: usize = 1 << 19;
pub const FLAG_COMMAND: usize = 1 << 20;
pub const FLAG_NUMERIC_PAD: usize = 1 << 21;
pub const FLAG_FUNCTION: usize = 1 << 23;
const DEVICE_INDEPENDENT: usize = 0xffff_0000;

/// Linux evdev key code -> macOS virtual key code (`kVK_*`).
pub fn mac_keycode(evdev: u32) -> u16 {
    match evdev {
        30 => 0x00, 31 => 0x01, 32 => 0x02, 33 => 0x03, 35 => 0x04, 34 => 0x05, 44 => 0x06, 45 => 0x07,
        46 => 0x08, 47 => 0x09, 86 => 0x0A, 48 => 0x0B, 16 => 0x0C, 17 => 0x0D, 18 => 0x0E, 19 => 0x0F,
        21 => 0x10, 20 => 0x11, 2 => 0x12, 3 => 0x13, 4 => 0x14, 5 => 0x15, 7 => 0x16, 6 => 0x17,
        13 => 0x18, 10 => 0x19, 8 => 0x1A, 12 => 0x1B, 9 => 0x1C, 11 => 0x1D, 27 => 0x1E, 24 => 0x1F,
        22 => 0x20, 26 => 0x21, 23 => 0x22, 25 => 0x23, 28 => 0x24, 38 => 0x25, 36 => 0x26, 40 => 0x27,
        37 => 0x28, 39 => 0x29, 43 => 0x2A, 51 => 0x2B, 53 => 0x2C, 49 => 0x2D, 50 => 0x2E, 52 => 0x2F,
        15 => 0x30, 57 => 0x31, 41 => 0x32, 14 => 0x33, 1 => 0x35, 126 => 0x36, 125 => 0x37, 42 => 0x38,
        58 => 0x39, 56 => 0x3A, 29 => 0x3B, 54 => 0x3C, 100 => 0x3D, 97 => 0x3E, 83 => 0x41, 55 => 0x43,
        78 => 0x45, 69 => 0x47, 98 => 0x4B, 96 => 0x4C, 74 => 0x4E, 117 => 0x51, 82 => 0x52, 79 => 0x53,
        80 => 0x54, 81 => 0x55, 75 => 0x56, 76 => 0x57, 77 => 0x58, 71 => 0x59, 72 => 0x5B, 73 => 0x5C,
        63 => 0x60, 64 => 0x61, 65 => 0x62, 61 => 0x63, 66 => 0x64, 67 => 0x65, 87 => 0x67, 183 => 0x69,
        184 => 0x6B, 68 => 0x6D, 88 => 0x6F, 185 => 0x71, 110 => 0x72, 102 => 0x73, 104 => 0x74, 111 => 0x75,
        62 => 0x76, 107 => 0x77, 60 => 0x78, 109 => 0x79, 59 => 0x7A, 105 => 0x7B, 106 => 0x7C, 108 => 0x7D,
        103 => 0x7E,
        _ => 0xFF,
    }
}

/// The characters AppKit reports for keys whose text is not a printable character
/// (`NSUpArrowFunctionKey` and friends, Delete as DEL, Return as CR).
fn special_characters(evdev: u32) -> Option<char> {
    let c = match evdev {
        103 => 0xF700, 108 => 0xF701, 105 => 0xF702, 106 => 0xF703,
        59..=68 => 0xF704 + (evdev - 59),
        87 => 0xF70E, 88 => 0xF70F,
        110 => 0xF727, 111 => 0xF728, 102 => 0xF729, 107 => 0xF72B, 104 => 0xF72C, 109 => 0xF72D,
        14 => 0x7F, 28 => 0x0D, 96 => 0x03, 15 => 0x09, 1 => 0x1B,
        _ => return None,
    };
    char::from_u32(c)
}

/// The position on a standard keyboard of the key that means `keysym`, for keys known by
/// what they do rather than the character they type.
fn position_of_keysym(keysym: u32) -> Option<u32> {
    Some(match keysym {
        0xff08 => 14,
        0xff09 | 0xfe20 => 15,
        0xff0d => 28,
        0xff1b => 1,
        0xff50..=0xff57 => [102, 105, 103, 106, 108, 104, 109, 107][(keysym - 0xff50) as usize],
        0xff63 => 110,
        0xffff => 111,
        0xff7f => 69,
        0xff8d => 96,
        // The keypad: its keys as digits, then what they do without Num Lock.
        0xffb0..=0xffb9 => [82, 79, 80, 81, 75, 76, 77, 71, 72, 73][(keysym - 0xffb0) as usize],
        0xff95..=0xff9f => [71, 75, 72, 77, 80, 73, 81, 79, 76, 82, 83][(keysym - 0xff95) as usize],
        0xffaa => 55,
        0xffab => 78,
        0xffad => 74,
        0xffae => 83,
        0xffaf => 98,
        0xffbd => 117,
        0xffbe..=0xffc7 => 59 + (keysym - 0xffbe),
        0xffc8 => 87,
        0xffc9 => 88,
        0xffca..=0xffcc => 183 + (keysym - 0xffca),
        0xffe1 => 42,
        0xffe2 => 54,
        0xffe3 => 29,
        0xffe4 => 97,
        0xffe5 => 58,
        0xffe7 | 0xffe9 => 56,
        0xffe8 | 0xffea | 0xfe03 => 100,
        0xffeb => 125,
        0xffec => 126,
        _ => return None,
    })
}

/// The standard position of the key that types `c`.
fn position_of_character(c: char) -> Option<u32> {
    const ROWS: [(&str, u32); 4] = [("1234567890-=", 2), ("qwertyuiop[]", 16), ("asdfghjkl;'`", 30), ("\\zxcvbnm,./", 43)];
    let c = c.to_ascii_lowercase();
    if c == ' ' {
        return Some(57);
    }
    ROWS.iter().find_map(|(row, first)| row.find(c).map(|i| first + i as u32))
}

/// The standard position of a pressed key. A key number only says where a key is on an
/// ordinary keyboard: virtual keyboards number keys freely and layouts move Escape or
/// Control, so what the keymap says the key means comes first.
fn key_position(k: &KeyInput) -> u32 {
    if k.keysym == 0 {
        return k.keycode;
    }
    if let Some(p) = position_of_keysym(k.keysym) {
        return p;
    }
    let types_text = |e: u32| matches!(e, 2..=13 | 16..=27 | 30..=41 | 43..=53 | 57 | 86);
    if types_text(k.keycode) {
        return k.keycode;
    }
    // 0 is no key: the character still arrives, with no position to report.
    k.text_unmodified.chars().next().and_then(position_of_character).unwrap_or(0)
}

fn is_function_key(evdev: u32) -> bool {
    matches!(evdev, 59..=68 | 87 | 88 | 103 | 105 | 106 | 108 | 102 | 104 | 107 | 109 | 110 | 111 | 183..=185)
}

fn is_modifier_key(evdev: u32) -> bool {
    matches!(evdev, 29 | 42 | 54 | 56 | 58 | 97 | 100 | 125 | 126)
}

pub fn physical_keys() -> bool {
    static P: OnceLock<bool> = OnceLock::new();
    *P.get_or_init(|| std::env::var("OBUNTU_MAC_KEYS").is_ok_and(|v| v.eq_ignore_ascii_case("physical")))
}

fn flags_for(m: Modifiers) -> usize {
    let (cmd, ctrl) = if physical_keys() { (m.logo, m.control) } else { (m.control, m.logo) };
    let mut f = 0;
    if m.shift {
        f |= FLAG_SHIFT;
    }
    if cmd {
        f |= FLAG_COMMAND;
    }
    if ctrl {
        f |= FLAG_CONTROL;
    }
    if m.alt {
        f |= FLAG_OPTION;
    }
    if m.caps_lock {
        f |= FLAG_CAPS_LOCK;
    }
    f
}

struct HeldKey {
    key: KeyInput,
    window: usize,
    next: Instant,
}

struct InputState {
    flags: usize,
    pointer: (f64, f64),
    pointer_window: usize,
    buttons: usize,
    last_click: Option<(Instant, f64, f64, u32, isize)>,
    click_count: isize,
    repeat_rate: i32,
    repeat_delay: i32,
    held: Option<HeldKey>,
    /// View receiving the current mouse drag, per window.
    tracking: std::collections::HashMap<usize, usize>,
}

fn state() -> &'static Mutex<InputState> {
    static S: OnceLock<Mutex<InputState>> = OnceLock::new();
    S.get_or_init(|| {
        Mutex::new(InputState {
            flags: 0,
            pointer: (0.0, 0.0),
            pointer_window: 0,
            buttons: 0,
            last_click: None,
            click_count: 0,
            repeat_rate: 25,
            repeat_delay: 600,
            held: None,
            tracking: Default::default(),
        })
    })
}

fn window_number(win: usize) -> isize {
    objc_msgSend(win as *mut c_void, intern_sel("windowNumber"), 0, 0, 0, 0) as isize
}

fn post(spec: EventSpec) {
    use obuntu_bridge_cg::input_state;
    input_state::record_event(spec.ty);
    input_state::set_flags(spec.modifier_flags as u64 & DEVICE_INDEPENDENT as u64);
    match spec.ty {
        KEY_DOWN => input_state::set_key(spec.key_code, true),
        KEY_UP => input_state::set_key(spec.key_code, false),
        _ => {}
    }
    let ev = make_event(&spec);
    let ev = if ev.is_null() { ev } else { crate::events::through_taps(ev) };
    if !ev.is_null() {
        crate::events::app_post_event(std::ptr::null_mut(), std::ptr::null(), ev, false);
    }
}

fn button_index(button: u32) -> isize {
    match button {
        0x110 => 0,
        0x111 => 1,
        0x112 => 2,
        b => (b as isize - 0x110).max(3),
    }
}

/// Turns one compositor event for window `win` (content height `height`) into NSEvents.
pub fn handle(win: usize, height: f64, ev: &WaylandEvent) {
    if crate::dragging::told(win, ev) || crate::dragging::is_followed_here() && crate::dragging::follow(win, ev) {
        return;
    }
    let menu_open = crate::menus::is_open();
    if !menu_open {
        if let WaylandEvent::PopupDone { popup } = ev {
            return crate::panels::done(win, *popup);
        }
        // What is over the window gets what is meant for it.
        if let Some((over, ev)) = crate::panels::route(win, ev) {
            let height = crate::window::windows().lock().unwrap().get(&over).map_or(height, |w| w.frame.size.height);
            return handle_in(over, height, &ev);
        }
        if let WaylandEvent::PointerButton { pressed: true, .. } = ev {
            let (x, y) = state().lock().unwrap().pointer;
            crate::panels::pressed_outside(win, x, height - y);
        }
    }
    handle_in(win, height, ev)
}
/// The view at a point of a window.
pub(crate) fn hit(win: usize, p: CGPoint) -> *mut c_void {
    let all = frame_view(win as *mut c_void);
    if all.is_null() { std::ptr::null_mut() } else { call_hit_test(all, p) }
}
pub(crate) fn flags() -> usize {
    state().lock().unwrap().flags
}
/// What was pressed goes on as something dragged, whose end the view is not told as a click.
pub(crate) fn drag_began() {
    state().lock().unwrap().tracking.clear();
}
/// The compositor keeps the end of a press that became a drag to itself.
pub(crate) fn let_go_of_buttons() {
    state().lock().unwrap().buttons = 0;
    obuntu_bridge_cg::input_state::set_buttons(0);
}
pub(crate) fn is_pressed() -> bool {
    state().lock().unwrap().buttons != 0
}
fn handle_in(win: usize, height: f64, ev: &WaylandEvent) {
    let mut st = state().lock().unwrap();
    let to_cocoa = |x: f64, y: f64| (x, height - y);
    if crate::menus::take(ev) {
        // An open menu gets it; what is held is kept up all the same.
        match ev {
            WaylandEvent::PointerEnter { x, y } | WaylandEvent::PointerMotion { x, y } => (st.pointer, st.pointer_window) = (to_cocoa(*x, *y), win),
            WaylandEvent::PointerButton { button, pressed } => {
                let bit = 1usize << button_index(*button).min(31);
                st.buttons = if *pressed { st.buttons | bit } else { st.buttons & !bit };
                obuntu_bridge_cg::input_state::set_buttons(st.buttons as u64);
            }
            WaylandEvent::Key(_) => st.held = None,
            _ => {}
        }
        return;
    }
    let base = |ty: usize, loc: (f64, f64), flags: usize| EventSpec {
        ty,
        location: loc,
        modifier_flags: flags,
        window: win,
        window_number: window_number(win),
        ..Default::default()
    };
    match ev {
        WaylandEvent::PointerEnter { x, y } => {
            st.pointer = to_cocoa(*x, *y);
            st.pointer_window = win;
            let s = base(MOUSE_ENTERED, st.pointer, st.flags);
            drop(st);
            post(s);
        }
        WaylandEvent::PointerLeave => {
            let s = base(MOUSE_EXITED, st.pointer, st.flags);
            if st.pointer_window == win {
                st.pointer_window = 0;
            }
            drop(st);
            post(s);
        }
        WaylandEvent::PointerMotion { x, y } => {
            st.pointer = to_cocoa(*x, *y);
            st.pointer_window = win;
            let ty = if st.buttons & 1 != 0 {
                LEFT_MOUSE_DRAGGED
            } else if st.buttons & 2 != 0 {
                RIGHT_MOUSE_DRAGGED
            } else if st.buttons != 0 {
                OTHER_MOUSE_DRAGGED
            } else {
                MOUSE_MOVED
            };
            let mut s = base(ty, st.pointer, st.flags);
            s.click_count = if ty == MOUSE_MOVED { 0 } else { st.click_count };
            drop(st);
            post(s);
        }
        WaylandEvent::PointerButton { button, pressed } => {
            let idx = button_index(*button);
            let bit = 1usize << idx.min(31);
            let (ty_down, ty_up) = match idx {
                0 => (LEFT_MOUSE_DOWN, LEFT_MOUSE_UP),
                1 => (RIGHT_MOUSE_DOWN, RIGHT_MOUSE_UP),
                _ => (OTHER_MOUSE_DOWN, OTHER_MOUSE_UP),
            };
            if *pressed {
                st.buttons |= bit;
                let now = Instant::now();
                let interval = crate::events::double_click_interval();
                let (px, py) = st.pointer;
                st.click_count = match st.last_click {
                    Some((t, lx, ly, b, n)) if b == *button && now.duration_since(t).as_secs_f64() <= interval && (lx - px).abs() <= 4.0 && (ly - py).abs() <= 4.0 => n + 1,
                    _ => 1,
                };
                st.last_click = Some((now, px, py, *button, st.click_count));
            } else {
                st.buttons &= !bit;
            }
            obuntu_bridge_cg::input_state::set_buttons(st.buttons as u64);
            let mut s = base(if *pressed { ty_down } else { ty_up }, st.pointer, st.flags);
            s.click_count = st.click_count;
            s.button_number = idx;
            drop(st);
            post(s);
        }
        WaylandEvent::Scroll { dx, dy, discrete } => {
            // Positive scrolling deltas move content down/right in AppKit; compositor deltas
            // are positive towards the bottom/right of the content.
            let mut s = base(SCROLL_WHEEL, st.pointer, st.flags);
            let scale = if *discrete { 0.1 } else { 1.0 };
            s.delta = (-dx * scale, -dy * scale);
            s.precise_scrolling = !*discrete;
            drop(st);
            post(s);
        }
        WaylandEvent::Modifiers(m) => {
            let flags = flags_for(*m);
            if flags != st.flags {
                st.flags = flags;
                let s = base(FLAGS_CHANGED, st.pointer, flags);
                drop(st);
                post(s);
                let told = FLAGS_HEARD.lock().unwrap_or_else(|e| e.into_inner()).clone();
                told.iter().for_each(|f| f());
            }
        }
        WaylandEvent::RepeatInfo { rate, delay } => {
            st.repeat_rate = *rate;
            st.repeat_delay = *delay;
        }
        WaylandEvent::KeyboardLeave => {
            st.held = None;
            obuntu_bridge_cg::input_state::release_keys();
            drop(st);
            crate::running_apps::set_frontmost(false);
            crate::focus::keys_left(win);
        }
        WaylandEvent::KeyboardEnter => {
            drop(st);
            crate::running_apps::set_frontmost(true);
            crate::focus::keys_entered(win);
        }
        WaylandEvent::Key(k) => {
            let k = &KeyInput { keycode: key_position(k), ..k.clone() };
            if is_modifier_key(k.keycode) {
                // Modifier keys arrive as flagsChanged: from the modifiers event.
                return;
            }
            if k.pressed {
                if k.repeats && st.repeat_rate > 0 {
                    st.held = Some(HeldKey {
                        key: k.clone(),
                        window: win,
                        next: Instant::now() + std::time::Duration::from_millis(st.repeat_delay.max(1) as u64),
                    });
                }
            } else if st.held.as_ref().is_some_and(|h| h.key.keycode == k.keycode) {
                st.held = None;
            }
            let s = key_spec(win, k, st.flags, st.pointer, false);
            drop(st);
            post(s);
        }
        _ => {}
    }
}

fn key_spec(win: usize, k: &KeyInput, flags: usize, pointer: (f64, f64), repeat: bool) -> EventSpec {
    let special = special_characters(k.keycode);
    let chars = special.map(|c| c.to_string()).unwrap_or_else(|| k.text.clone());
    let unmod = special.map(|c| c.to_string()).unwrap_or_else(|| k.text_unmodified.clone());
    let mut f = flags;
    if is_function_key(k.keycode) {
        f |= FLAG_FUNCTION;
    }
    if (71..=83).contains(&k.keycode) || k.keycode == 96 || k.keycode == 98 || k.keycode == 55 || k.keycode == 117 || (103..=108).contains(&k.keycode) {
        f |= FLAG_NUMERIC_PAD;
    }
    EventSpec {
        ty: if k.pressed { KEY_DOWN } else { KEY_UP },
        location: pointer,
        modifier_flags: f,
        window: win,
        window_number: window_number(win),
        key_code: mac_keycode(k.keycode),
        characters: Some(chars),
        characters_ignoring_modifiers: Some(unmod),
        is_repeat: repeat,
        ..Default::default()
    }
}

/// Generates key repeats for a held key at the compositor's rate.
/// Whether a key is held, which is to repeat.
pub fn is_key_held() -> bool {
    state().lock().unwrap().held.is_some()
}
pub fn tick() {
    let mut st = state().lock().unwrap();
    let rate = st.repeat_rate.max(1) as f64;
    let (flags, pointer) = (st.flags, st.pointer);
    let Some(h) = st.held.as_mut() else { return };
    let now = Instant::now();
    if now < h.next {
        return;
    }
    h.next = now + std::time::Duration::from_secs_f64(1.0 / rate);
    let s = key_spec(h.window, &h.key, flags, pointer, true);
    drop(st);
    post(s);
}

/// Input for runs without a desktop: `OBUNTU_MAC_INPUT="20:click 383,506; 25:type hello"`,
/// each step after that many seconds, positions in points from the window's top-left corner.
/// It goes to the window that has the keyboard; `shots name` takes a picture of every window
/// (`name-1.png` and so on), and `tray` presses the app's item on the desktop's bar.
/// The steps go in where the compositor's events do.
struct ScriptedInput {
    steps: std::collections::VecDeque<(f64, String)>,
}

impl ScriptedInput {
    fn parse(script: &str) -> Self {
        let mut steps: Vec<(f64, String)> = script
            .split(';')
            .filter_map(|s| s.trim().split_once(':'))
            .filter_map(|(t, what)| Some((t.trim().parse().ok()?, what.trim().to_owned())))
            .collect();
        steps.sort_by(|a, b| a.0.total_cmp(&b.0));
        Self { steps: steps.into() }
    }

    fn events(step: &str) -> Vec<WaylandEvent> {
        let (verb, rest) = step.split_once(' ').unwrap_or((step, ""));
        let point = || rest.split_once(',').and_then(|(x, y)| Some((x.trim().parse::<f64>().ok()?, y.trim().parse::<f64>().ok()?)));
        match (verb, point()) {
            ("move", Some((x, y))) => vec![WaylandEvent::PointerMotion { x, y }],
            ("click", Some((x, y))) => vec![
                WaylandEvent::PointerEnter { x, y },
                WaylandEvent::PointerMotion { x, y },
                WaylandEvent::PointerButton { button: 0x110, pressed: true },
                WaylandEvent::PointerButton { button: 0x110, pressed: false },
            ],
            // `key ctrl+shift+left`, with the names the desktop's keyboard has.
            ("key", _) => {
                let mut held = Modifiers::default();
                let mut code = 0;
                for part in rest.split('+') {
                    match part.trim() {
                        "ctrl" => held.control = true,
                        "shift" => held.shift = true,
                        "alt" => held.alt = true,
                        "super" => held.logo = true,
                        "left" => code = 105,
                        "right" => code = 106,
                        "up" => code = 103,
                        "down" => code = 108,
                        "home" => code = 102,
                        "end" => code = 107,
                        "enter" => code = 28,
                        "tab" => code = 15,
                        "escape" => code = 1,
                        "backspace" => code = 14,
                        "delete" => code = 111,
                        c => code = c.chars().next().and_then(position_of_character).unwrap_or(0),
                    }
                }
                let letter = rest.rsplit('+').next().map(str::trim).filter(|c| c.chars().count() == 1).unwrap_or_default().to_owned();
                let press = |pressed| WaylandEvent::Key(KeyInput { keycode: code, pressed, text: letter.clone(), text_unmodified: letter.clone(), ..Default::default() });
                vec![WaylandEvent::Modifiers(held), press(true), press(false), WaylandEvent::Modifiers(Modifiers::default())]
            }
            // Half a click, to drag or to hold a menu open.
            ("press" | "release" | "menu", Some((x, y))) => vec![
                WaylandEvent::PointerMotion { x, y },
                WaylandEvent::PointerButton { button: if verb == "menu" { 0x111 } else { 0x110 }, pressed: verb != "release" },
            ],
            ("scroll", Some((dx, dy))) => vec![WaylandEvent::Scroll { dx, dy, discrete: false }],
            ("type", _) => rest
                .chars()
                .flat_map(|c| [true, false].map(|pressed| (c, pressed)))
                .map(|(c, pressed)| {
                    WaylandEvent::Key(KeyInput {
                        keycode: position_of_character(c).unwrap_or(0),
                        text: c.to_string(),
                        text_unmodified: c.to_string(),
                        pressed,
                        ..Default::default()
                    })
                })
                .collect(),
            _ => {
                eprintln!("[input] not understood: {step}");
                Vec::new()
            }
        }
    }
}

/// Presses an app's first item on the bar, which another part of the engine has.
static PRESS_ITEM: std::sync::Mutex<Option<fn()>> = std::sync::Mutex::new(None);
pub fn set_press_item(f: fn()) {
    *PRESS_ITEM.lock().unwrap_or_else(|e| e.into_inner()) = Some(f);
}
/// The windows on show, the one that input goes to first.
fn on_show() -> Vec<(usize, f64)> {
    let mut all: Vec<(usize, f64)> = crate::window::windows().lock().unwrap().iter().filter(|(_, w)| w.visible && !w.closed).map(|(&id, w)| (id, w.frame.size.height)).collect();
    all.sort_unstable_by_key(|w| w.0);
    let app = send(objc_getClass(c"NSApplication".as_ptr()) as *mut c_void, "sharedApplication", 0);
    for asked in ["modalWindow", "keyWindow"] {
        let w = send(app, asked, 0) as usize;
        if let Some(i) = all.iter().position(|a| a.0 == w) {
            let first = all.remove(i);
            all.insert(0, first);
            break;
        }
    }
    all
}

/// Delivers the scripted steps that are due to the first window on show. Time counts from
/// when the app first looked for input.
pub fn run_script() {
    static SCRIPT: OnceLock<Option<(Instant, Mutex<ScriptedInput>)>> = OnceLock::new();
    let Some((started, script)) = SCRIPT.get_or_init(|| std::env::var("OBUNTU_MAC_INPUT").ok().map(|s| (Instant::now(), Mutex::new(ScriptedInput::parse(&s))))) else { return };
    loop {
        let windows = if script.lock().unwrap().steps.is_empty() { return } else { on_show() };
        let step = {
            let mut s = script.lock().unwrap();
            match s.steps.front() {
                // One for a window waits until there is one.
                Some((_, what)) if windows.is_empty() && what != "tray" && !what.starts_with("shots ") => return,
                Some((t, _)) if *t <= started.elapsed().as_secs_f64() => s.steps.pop_front().unwrap().1,
                _ => return,
            }
        };
        if step == "tray" {
            match *PRESS_ITEM.lock().unwrap_or_else(|e| e.into_inner()) {
                Some(f) => f(),
                None => eprintln!("[input] the app has nothing on the bar"),
            }
            continue;
        }
        if let Some(name) = step.strip_prefix("shots ") {
            for (i, w) in windows.iter().enumerate() {
                if let Err(e) = crate::window::save_window_screenshot(w.0, std::path::Path::new(&format!("{name}-{}.png", i + 1))) {
                    eprintln!("[input] {name}: {e}");
                }
            }
            eprintln!("[input] {} windows at {name}", windows.len());
            continue;
        }
        let Some(&(win, height)) = windows.first() else { return };
        // A picture of the window as it is then, an open menu with it.
        if let Some(path) = step.strip_prefix("shot ") {
            if let Err(e) = crate::window::save_window_screenshot(win, std::path::Path::new(path)) {
                eprintln!("[input] {path}: {e}");
            }
            continue;
        }
        for ev in ScriptedInput::events(&step) {
            handle(win, height, &ev);
        }
    }
}

/// `OBUNTU_MAC_TRACE_INPUT=1`: which object each event reaches.
fn trace_delivery(ty: usize, at: (f64, f64), target: *mut c_void) {
    static ON: OnceLock<bool> = OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("OBUNTU_MAC_TRACE_INPUT").is_some()) {
        let name = obuntu_abi_objc::runtime::class_getName(object_getClass(target as *const c_void));
        let name = if name.is_null() { "nil".into() } else { unsafe { std::ffi::CStr::from_ptr(name) }.to_string_lossy() };
        eprintln!("[input] type {ty} at {:.1},{:.1} -> {name} {target:p}", at.0, at.1);
    }
}

static FLAGS_HEARD: Mutex<Vec<fn()>> = Mutex::new(Vec::new());
/// Has `f` called on the main thread when other modifier keys are held down than before.
pub fn on_flags_changed(f: fn()) {
    let mut all = FLAGS_HEARD.lock().unwrap_or_else(|e| e.into_inner());
    if !all.iter().any(|&g| std::ptr::fn_addr_eq(g, f)) {
        all.push(f);
    }
}
pub fn current_flags() -> usize {
    state().lock().unwrap().flags
}

// --- Responder chain and dispatch ---

fn send(obj: *mut c_void, sel: &str, a: usize) -> *mut c_void {
    objc_msgSend(obj, intern_sel(sel), a, 0, 0, 0)
}

fn responds(obj: *mut c_void, sel: &str) -> bool {
    obuntu_abi_objc::dispatch::objc_opt_respondsToSelector(obj, intern_sel(sel))
}

fn truthy(v: *mut c_void) -> bool {
    v as usize & 0xff != 0
}

pub(crate) fn location_in_window(ev: *mut c_void) -> (f64, f64) {
    let f: extern "C-unwind" fn(*mut c_void, *const c_char) -> CGPoint =
        unsafe { std::mem::transmute(class_getMethodImplementation(object_getClass(ev as *const c_void), intern_sel("locationInWindow"))) };
    let p = f(ev, intern_sel("locationInWindow"));
    (p.x, p.y)
}

/// `-[NSView hitTest:]` with a point in the superview's coordinates.
extern "C-unwind" fn view_hit_test(view: *mut c_void, _: *const c_char, pt: CGPoint) -> *mut c_void {
    let (frame, hidden, subviews) = {
        let st = crate::state::store().lock().unwrap();
        match st.views.get(&(view as usize)) {
            Some(v) => (v.frame, v.hidden, v.subviews.clone()),
            None => return std::ptr::null_mut(),
        }
    };
    if hidden || pt.x < frame.origin.x || pt.y < frame.origin.y || pt.x >= frame.origin.x + frame.size.width || pt.y >= frame.origin.y + frame.size.height {
        return std::ptr::null_mut();
    }
    let local = crate::views::convert_point(pt, send(view, "superview", 0) as usize, view as usize);
    for sub in subviews.into_iter().rev() {
        let hit = call_hit_test(sub as *mut c_void, local);
        if !hit.is_null() {
            return hit;
        }
    }
    view
}

/// Sends `hitTest:` honouring app overrides.
fn call_hit_test(view: *mut c_void, p: CGPoint) -> *mut c_void {
    let cls = object_getClass(view as *const c_void);
    if cls.is_null() {
        return std::ptr::null_mut();
    }
    let sel = intern_sel("hitTest:");
    let imp = class_getMethodImplementation(cls, sel) as usize;
    if imp == 0 {
        return std::ptr::null_mut();
    }
    if imp == view_hit_test as *const () as usize {
        return view_hit_test(view, sel, p);
    }
    obuntu_abi_darwin::guest_call::call_c_fp(imp, &[view as u64, sel as u64], &[p.x, p.y]) as *mut c_void
}

fn frame_view(win: *mut c_void) -> *mut c_void {
    crate::window::windows().lock().unwrap().get(&(win as usize)).map_or(0, |w| w.frame_view) as *mut c_void
}

fn first_responder(win: *mut c_void) -> *mut c_void {
    send(win, "firstResponder", 0)
}

/// `-[NSWindow makeFirstResponder:]`: the old responder must agree to resign and the new
/// one to become first responder; a refusal leaves the window itself first responder.
extern "C-unwind" fn win_make_first_responder(win: *mut c_void, _: *const c_char, resp: *mut c_void) -> usize {
    let old = first_responder(win);
    if old == resp {
        return 1;
    }
    if !old.is_null() && old != win && responds(old, "resignFirstResponder") && !truthy(send(old, "resignFirstResponder", 0)) {
        return 0;
    }
    let new = if !resp.is_null() && responds(resp, "becomeFirstResponder") && !truthy(send(resp, "becomeFirstResponder", 0)) {
        win
    } else if resp.is_null() {
        win
    } else {
        resp
    };
    if let Some(ws) = crate::window::windows().lock().unwrap().get_mut(&(win as usize)) {
        ws.first_responder = new as usize;
    }
    if std::env::var_os("OBUNTU_MAC_TRACE_INPUT").is_some() {
        let cname = |p: *mut c_void| -> String {
            if p.is_null() { return "nil".into(); }
            let n = obuntu_abi_objc::runtime::class_getName(object_getClass(p as *const c_void));
            if n.is_null() { "?".into() } else { unsafe { std::ffi::CStr::from_ptr(n) }.to_string_lossy().into_owned() }
        };
        eprintln!("[input] makeFirstResponder({win:p}, {} {resp:p}) -> {} {new:p}", cname(resp), cname(new));
    }
    // A field gives the keys to what it is written in.
    let editor = if new == resp && !resp.is_null() { crate::field_editor::of(resp) } else { std::ptr::null_mut() };
    if !editor.is_null() {
        send(editor, "becomeFirstResponder", 0);
        if let Some(ws) = crate::window::windows().lock().unwrap().get_mut(&(win as usize)) {
            ws.first_responder = editor as usize;
        }
    }
    (new == resp) as usize
}

extern "C-unwind" fn win_first_responder(win: *mut c_void, _: *const c_char) -> *mut c_void {
    crate::window::windows().lock().unwrap().get(&(win as usize)).map(|w| w.first_responder).filter(|&r| r != 0).unwrap_or(win as usize) as *mut c_void
}

fn mouse_selectors(ty: usize) -> Option<&'static str> {
    Some(match ty {
        LEFT_MOUSE_DOWN => "mouseDown:",
        LEFT_MOUSE_UP => "mouseUp:",
        RIGHT_MOUSE_DOWN => "rightMouseDown:",
        RIGHT_MOUSE_UP => "rightMouseUp:",
        OTHER_MOUSE_DOWN => "otherMouseDown:",
        OTHER_MOUSE_UP => "otherMouseUp:",
        LEFT_MOUSE_DRAGGED => "mouseDragged:",
        RIGHT_MOUSE_DRAGGED => "rightMouseDragged:",
        OTHER_MOUSE_DRAGGED => "otherMouseDragged:",
        MOUSE_MOVED => "mouseMoved:",
        SCROLL_WHEEL => "scrollWheel:",
        KEY_DOWN => "keyDown:",
        KEY_UP => "keyUp:",
        FLAGS_CHANGED => "flagsChanged:",
        MOUSE_ENTERED => "mouseEntered:",
        MOUSE_EXITED => "mouseExited:",
        _ => return None,
    })
}

/// `-[NSWindow sendEvent:]`.
extern "C-unwind" fn win_send_event(win: *mut c_void, _: *const c_char, ev: *mut c_void) {
    let ty = crate::events::event_type(ev);
    let Some(sel) = mouse_selectors(ty) else { return };
    const ESCAPE: usize = 0x35;
    if ty == KEY_DOWN && send(ev, "keyCode", 0) as usize & 0xffff == ESCAPE && crate::panels::escaped(win as usize) {
        return;
    }
    if matches!(ty, KEY_DOWN | LEFT_MOUSE_DOWN | RIGHT_MOUSE_DOWN | OTHER_MOUSE_DOWN) && crate::appkit_ext::is_waiting(win) {
        let sheet = crate::sheets::attached(win as usize);
        if sheet != 0 {
            send(sheet as *mut c_void, "makeKeyAndOrderFront:", 0);
        }
        return crate::extra_classes::beep();
    }
    match ty {
        KEY_DOWN if offers_key_equivalent(win, ev) && (view_perform_key_equivalent_in(win, ev) || main_menu_performs(ev)) => {}
        KEY_DOWN | KEY_UP | FLAGS_CHANGED => {
            let r = first_responder(win);
            let target = if r.is_null() { win } else { r };
            if ty == KEY_DOWN {
                trace_delivery(ty, (0.0, 0.0), target);
            }
            send(target, sel, ev as usize);
        }
        LEFT_MOUSE_DOWN | RIGHT_MOUSE_DOWN | OTHER_MOUSE_DOWN | SCROLL_WHEEL => {
            let frame_view = frame_view(win);
            let (x, y) = location_in_window(ev);
            let mut target = if frame_view.is_null() { std::ptr::null_mut() } else { call_hit_test(frame_view, CGPoint { x, y }) };
            if target.is_null() || target == frame_view {
                target = win;
            }
            if ty == LEFT_MOUSE_DOWN {
                send(win, "makeKeyAndOrderFront:", 0);
                if target != win && target != first_responder(win) && responds(target, "acceptsFirstResponder") && truthy(send(target, "acceptsFirstResponder", 0)) {
                    win_make_first_responder(win, std::ptr::null(), target);
                }
            }
            if ty != SCROLL_WHEEL {
                state().lock().unwrap().tracking.insert(win as usize, target as usize);
            }
            trace_delivery(ty, (x, y), target);
            const CONTROL: usize = 1 << 18;
            let for_menu = ty == LEFT_MOUSE_DOWN && send(ev, "modifierFlags", 0) as usize & CONTROL != 0 && crate::menus::opens_for(target, ev);
            let sel = if for_menu { "rightMouseDown:" } else { sel };
            if ty == SCROLL_WHEEL || !crate::gestures::down(target, ev, sel) {
                send(target, sel, ev as usize);
            }
        }
        LEFT_MOUSE_UP | RIGHT_MOUSE_UP | OTHER_MOUSE_UP | LEFT_MOUSE_DRAGGED | RIGHT_MOUSE_DRAGGED | OTHER_MOUSE_DRAGGED => {
            let target = {
                let mut st = state().lock().unwrap();
                let t = st.tracking.get(&(win as usize)).copied().unwrap_or(win as usize);
                if matches!(ty, LEFT_MOUSE_UP | RIGHT_MOUSE_UP | OTHER_MOUSE_UP) && st.buttons == 0 {
                    st.tracking.remove(&(win as usize));
                }
                t
            };
            trace_delivery(ty, location_in_window(ev), target as *mut c_void);
            if !crate::gestures::goes_on(ev, sel) {
                send(target as *mut c_void, sel, ev as usize);
            }
        }
        MOUSE_MOVED => {
            if truthy(send(win, "acceptsMouseMovedEvents", 0)) {
                let r = first_responder(win);
                send(if r.is_null() { win } else { r }, sel, ev as usize);
            }
            update_tracking_areas(win, ev);
            let (x, y) = location_in_window(ev);
            let at = CGPoint { x, y };
            crate::cursor::pointer_moved(call_hit_test(frame_view(win), at), at);
        }
        MOUSE_ENTERED | MOUSE_EXITED => update_tracking_areas(win, ev),
        _ => {}
    }
}

/// Tracking areas: views get `mouseEntered:`/`mouseExited:` (and `mouseMoved:` when they
/// ask) as the pointer crosses the rectangles they track.
fn update_tracking_areas(win: *mut c_void, ev: *mut c_void) {
    let (x, y) = location_in_window(ev);
    let inside_window = crate::events::event_type(ev) != MOUSE_EXITED;
    let mut areas = Vec::new();
    collect_tracking(frame_view(win) as usize, &mut areas);
    for (area, rect, owner, opts) in areas {
        let now_in = inside_window && x >= rect.origin.x && y >= rect.origin.y && x < rect.origin.x + rect.size.width && y < rect.origin.y + rect.size.height;
        let was_in = TRACK_INSIDE.lock().unwrap().contains(&area);
        let owner = owner as *mut c_void;
        if now_in && !was_in {
            TRACK_INSIDE.lock().unwrap().push(area);
            if opts & 0x01 != 0 && responds(owner, "mouseEntered:") {
                trace_delivery(MOUSE_ENTERED, (x, y), owner);
                send(owner, "mouseEntered:", ev as usize);
            }
        } else if !now_in && was_in {
            TRACK_INSIDE.lock().unwrap().retain(|&a| a != area);
            if opts & 0x01 != 0 && responds(owner, "mouseExited:") {
                send(owner, "mouseExited:", ev as usize);
            }
        } else if now_in && opts & 0x02 != 0 && crate::events::event_type(ev) == MOUSE_MOVED && responds(owner, "mouseMoved:") {
            trace_delivery(MOUSE_MOVED, (x, y), owner);
            send(owner, "mouseMoved:", ev as usize);
        }
    }
}

static TRACK_INSIDE: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// `(area, rect in window coordinates, owner, options)` for every tracking area under `view`.
fn collect_tracking(view: usize, out: &mut Vec<(usize, CGRect, usize, usize)>) {
    let Some((subs, areas, hidden)) = crate::state::store().lock().unwrap().views.get(&view).map(|v| (v.subviews.clone(), v.tracking_areas.clone(), v.hidden)) else { return };
    if hidden {
        return;
    }
    for a in areas {
        let area = a as *mut c_void;
        let opts = send(area, "options", 0) as usize;
        // NSTrackingInVisibleRect (0x200) tracks the whole visible area of the view.
        let r = if opts & 0x200 != 0 { crate::views::view_bounds_rect(view) } else { crate::extra_classes::tracking_area_rect(a) };
        let owner = send(area, "owner", 0) as usize;
        if owner != 0 {
            out.push((a, crate::views::convert_rect(r, view, 0), owner, opts));
        }
    }
    for s in subs {
        collect_tracking(s, out);
    }
}

// NSResponder defaults: pass the event along the responder chain.
macro_rules! forward {
    ($name:ident, $sel:literal) => {
        extern "C-unwind" fn $name(obj: *mut c_void, _: *const c_char, ev: *mut c_void) {
            let next = send(obj, "nextResponder", 0);
            if !next.is_null() && next != obj {
                send(next, $sel, ev as usize);
            } else if $sel == "keyDown:" {
                let app = crate::app::shared_application();
                if !app.is_null() && responds(app, "noResponderFor:") {
                    send(app, "noResponderFor:", intern_sel($sel) as usize);
                }
            }
        }
    };
}
forward!(resp_mouse_down, "mouseDown:");
forward!(resp_mouse_up, "mouseUp:");
forward!(resp_mouse_dragged, "mouseDragged:");
forward!(resp_right_down, "rightMouseDown:");
forward!(resp_right_up, "rightMouseUp:");
forward!(resp_right_dragged, "rightMouseDragged:");
forward!(resp_other_down, "otherMouseDown:");
forward!(resp_other_up, "otherMouseUp:");
forward!(resp_other_dragged, "otherMouseDragged:");
forward!(resp_mouse_moved, "mouseMoved:");
forward!(resp_mouse_entered, "mouseEntered:");
forward!(resp_mouse_exited, "mouseExited:");
forward!(resp_scroll, "scrollWheel:");
forward!(resp_key_down, "keyDown:");
forward!(resp_key_up, "keyUp:");
forward!(resp_flags_changed, "flagsChanged:");

extern "C-unwind" fn resp_no(_: *mut c_void, _: *const c_char) -> bool {
    false
}
extern "C-unwind" fn resp_yes(_: *mut c_void, _: *const c_char) -> bool {
    true
}
extern "C-unwind" fn resp_no_arg(_: *mut c_void, _: *const c_char, _: *mut c_void) -> bool {
    false
}

/// `-[NSApplication noResponderFor:]` sounds the alert for an unhandled key press.
extern "C-unwind" fn app_no_responder(_: *mut c_void, _: *const c_char, _sel: *const c_char) {
    crate::extra_classes::beep();
}

/// Whether a key-down is first offered to the window's views as a key equivalent: with
/// Command or Control held, and Return / Escape (default and cancel buttons) unless a
/// text view is taking the keystroke.
fn offers_key_equivalent(win: *mut c_void, ev: *mut c_void) -> bool {
    const COMMAND: usize = 1 << 20;
    const CONTROL: usize = 1 << 18;
    let flags = send(ev, "modifierFlags", 0) as usize;
    if flags & (COMMAND | CONTROL) != 0 {
        return true;
    }
    let chars = send(ev, "charactersIgnoringModifiers", 0);
    let c = obuntu_abi_foundation::strings::nsstring_to_string(chars).unwrap_or_default();
    if c != "\r" && c != "\u{1b}" {
        return false;
    }
    let r = first_responder(win);
    let text_view = obuntu_abi_objc::runtime::objc_getClass(c"NSTextView".as_ptr());
    r.is_null() || text_view.is_null() || !truthy(send(r, "isKindOfClass:", text_view as usize))
}

/// Offers `ev` to the content view hierarchy of `win` as a key equivalent.
fn view_perform_key_equivalent_in(win: *mut c_void, ev: *mut c_void) -> bool {
    let content = send(win, "contentView", 0);
    !content.is_null() && truthy(send(content, "performKeyEquivalent:", ev as usize))
}

/// Offers a key to the app's menus, after its views had their turn.
fn main_menu_performs(ev: *mut c_void) -> bool {
    let menu = send(crate::app::shared_application(), "mainMenu", 0);
    !menu.is_null() && truthy(send(menu, "performKeyEquivalent:", ev as usize))
}

/// `-[NSView performKeyEquivalent:]`: offered to every subview until one handles it.
extern "C-unwind" fn view_perform_key_equivalent(view: *mut c_void, _: *const c_char, ev: *mut c_void) -> bool {
    let subs = crate::state::store().lock().unwrap().views.get(&(view as usize)).map(|v| v.subviews.clone()).unwrap_or_default();
    subs.into_iter().any(|s| truthy(send(s as *mut c_void, "performKeyEquivalent:", ev as usize)))
}

/// `-[NSMenu performKeyEquivalent:]`: finds an enabled item (in any submenu) whose key
/// equivalent and modifiers match the event, and sends its action.
extern "C-unwind" fn menu_perform_key_equivalent(menu: *mut c_void, _: *const c_char, ev: *mut c_void) -> bool {
    let chars = crate::state::extract_string(send(ev, "charactersIgnoringModifiers", 0)).to_lowercase();
    let flags = objc_msgSend(ev, intern_sel("modifierFlags"), 0, 0, 0, 0) as usize & (FLAG_COMMAND | FLAG_OPTION | FLAG_CONTROL | FLAG_SHIFT);
    if chars.is_empty() {
        return false;
    }
    send(menu, "update", 0);
    let items = obuntu_abi_foundation::collections::nsarray_to_vec(send(menu, "itemArray", 0)).unwrap_or_default();
    for item in items {
        let sub = send(item, "submenu", 0);
        if !sub.is_null() {
            if menu_perform_key_equivalent(sub, std::ptr::null(), ev) {
                return true;
            }
            continue;
        }
        let key = crate::state::extract_string(send(item, "keyEquivalent", 0));
        if key.is_empty() {
            continue;
        }
        let mut mask = objc_msgSend(item, intern_sel("keyEquivalentModifierMask"), 0, 0, 0, 0) as usize & DEVICE_INDEPENDENT;
        if key.chars().any(|c| c.is_uppercase()) {
            mask |= FLAG_SHIFT;
        }
        let mask = mask & (FLAG_COMMAND | FLAG_OPTION | FLAG_CONTROL | FLAG_SHIFT);
        if key.to_lowercase() != chars || mask != flags {
            continue;
        }
        let can = truthy(send(item, "isEnabled", 0));
        if std::env::var_os("OBUNTU_MAC_TRACE_INPUT").is_some() {
            let name = |m: &str| obuntu_abi_foundation::support::string(send(item, m, 0)).unwrap_or_default();
            // SAFETY: a selector is a string that stays.
            let action = Some(send(item, "action", 0)).filter(|a| !a.is_null()).map(|a| unsafe { std::ffi::CStr::from_ptr(a as *const c_char) }.to_string_lossy().into_owned());
            eprintln!("[input] the key of menu item {:?}: {action:?}, enabled {can}", name("title"));
        }
        if !can {
            return false;
        }
        crate::bindings::chosen(item);
        let action = send(item, "action", 0);
        let target = send(item, "target", 0);
        let app = crate::app::shared_application();
        objc_msgSend(app, intern_sel("sendAction:to:from:"), action as usize, target as usize, item as usize, 0);
        return true;
    }
    false
}

/// Keyboard handling AppKit gives every responder: key bindings map special keys to
/// action messages; other keys insert their text.
extern "C-unwind" fn resp_interpret_key_events(obj: *mut c_void, _: *const c_char, events: *mut c_void) {
    for ev in obuntu_abi_foundation::collections::nsarray_to_vec(events).unwrap_or_default() {
        let code = objc_msgSend(ev, intern_sel("keyCode"), 0, 0, 0, 0) as u16;
        let flags = objc_msgSend(ev, intern_sel("modifierFlags"), 0, 0, 0, 0) as usize;
        let shift = flags & FLAG_SHIFT != 0;
        let cmd = flags & FLAG_COMMAND != 0;
        let opt = flags & FLAG_OPTION != 0;
        let command = match code {
            0x33 => Some(if opt { "deleteWordBackward:" } else if cmd { "deleteToBeginningOfLine:" } else { "deleteBackward:" }),
            0x75 => Some(if opt { "deleteWordForward:" } else { "deleteForward:" }),
            0x24 | 0x4C => Some("insertNewline:"),
            0x30 => Some(if shift { "insertBacktab:" } else { "insertTab:" }),
            0x35 => Some("cancelOperation:"),
            0x7B => Some(match (cmd, opt, shift) {
                (true, _, false) => "moveToBeginningOfLine:",
                (true, _, true) => "moveToBeginningOfLineAndModifySelection:",
                (_, true, false) => "moveWordLeft:",
                (_, true, true) => "moveWordLeftAndModifySelection:",
                (_, _, true) => "moveLeftAndModifySelection:",
                _ => "moveLeft:",
            }),
            0x7C => Some(match (cmd, opt, shift) {
                (true, _, false) => "moveToEndOfLine:",
                (true, _, true) => "moveToEndOfLineAndModifySelection:",
                (_, true, false) => "moveWordRight:",
                (_, true, true) => "moveWordRightAndModifySelection:",
                (_, _, true) => "moveRightAndModifySelection:",
                _ => "moveRight:",
            }),
            0x7E => Some(if cmd { "moveToBeginningOfDocument:" } else if shift { "moveUpAndModifySelection:" } else { "moveUp:" }),
            0x7D => Some(if cmd { "moveToEndOfDocument:" } else if shift { "moveDownAndModifySelection:" } else { "moveDown:" }),
            0x73 => Some("scrollToBeginningOfDocument:"),
            0x77 => Some("scrollToEndOfDocument:"),
            0x74 => Some("scrollPageUp:"),
            0x79 => Some("scrollPageDown:"),
            _ => None,
        };
        match command {
            Some(sel) => {
                let s = intern_sel(sel);
                if responds(obj, "doCommandBySelector:") {
                    objc_msgSend(obj, intern_sel("doCommandBySelector:"), s as usize, 0, 0, 0);
                }
            }
            None => {
                // A shortcut that nobody took is not something to write.
                if flags & (FLAG_COMMAND | FLAG_CONTROL) != 0 {
                    crate::extra_classes::beep();
                    continue;
                }
                let text = send(ev, "characters", 0);
                if !crate::state::extract_string(text).is_empty() {
                    crate::text_input::insert(obj, text);
                }
            }
        }
    }
}

/// `-doCommandBySelector:` performs the action if the responder implements it, else passes
/// it up the responder chain.
extern "C-unwind" fn resp_do_command(obj: *mut c_void, _: *const c_char, sel: *const c_char) {
    let mut r = obj;
    for _ in 0..64 {
        if r.is_null() {
            break;
        }
        let cls = object_getClass(r as *const c_void);
        if !cls.is_null() && class_respondsToSelector(cls, sel) {
            objc_msgSend(r, sel, 0, 0, 0, 0);
            return;
        }
        r = send(r, "nextResponder", 0);
    }
}

// --- Controls ---

/// `-[NSButton mouseDown:]`: highlights while pressed; releasing inside clicks it.
extern "C-unwind" fn button_mouse_down(btn: *mut c_void, _: *const c_char, _ev: *mut c_void) {
    if !truthy(send(btn, "isEnabled", 0)) {
        return;
    }
    send(btn, "highlight:", 1);
    if crate::small_calls::acts_when_pressed(btn) {
        send(btn, "performClick:", btn as usize);
    }
}

extern "C-unwind" fn button_mouse_up(btn: *mut c_void, _: *const c_char, ev: *mut c_void) {
    send(btn, "highlight:", 0);
    if !truthy(send(btn, "isEnabled", 0)) {
        return;
    }
    let win = send(btn, "window", 0);
    let (x, y) = location_in_window(ev);
    let all = frame_view(win);
    let hit = if all.is_null() { std::ptr::null_mut() } else { call_hit_test(all, CGPoint { x, y }) };
    if hit == btn && crate::small_calls::acts_when_let_go(btn) {
        send(btn, "performClick:", btn as usize);
    }
}

extern "C-unwind" fn button_highlight(btn: *mut c_void, _: *const c_char, on: bool) {
    obuntu_abi_foundation::props::store(btn, "highlighted", obuntu_abi_foundation::props::Kind::Int, on as u64);
    crate::views::mark_window_of_view_dirty(btn as usize);
}

// --- NSEvent class state ---

extern "C-unwind" fn ev_cls_modifier_flags(_: *mut c_void, _: *const c_char) -> usize {
    current_flags()
}

extern "C-unwind" fn ev_cls_pressed_buttons(_: *mut c_void, _: *const c_char) -> usize {
    state().lock().unwrap().buttons
}

/// `+[NSEvent mouseLocation]` in screen coordinates (the window's origin plus the pointer).
extern "C-unwind" fn ev_cls_mouse_location(_: *mut c_void, _: *const c_char) -> CGPoint {
    pointer_position()
}
/// Where the pointer is on the screen, as far as this app was told.
pub(crate) fn pointer_position() -> CGPoint {
    let (p, win) = {
        let st = state().lock().unwrap();
        (st.pointer, st.pointer_window)
    };
    let origin = crate::window::windows().lock().unwrap().get(&win).map(|w| w.frame.origin).unwrap_or(CGPoint { x: 0.0, y: 0.0 });
    CGPoint { x: origin.x + p.0, y: origin.y + p.1 }
}

pub fn register() {
    let responder = objc_getClass(c"NSResponder".as_ptr()) as *mut ObjcClass;
    for (sel, imp) in [
        ("mouseDown:", resp_mouse_down as *const c_void),
        ("mouseUp:", resp_mouse_up as *const c_void),
        ("mouseDragged:", resp_mouse_dragged as *const c_void),
        ("rightMouseDown:", resp_right_down as *const c_void),
        ("rightMouseUp:", resp_right_up as *const c_void),
        ("rightMouseDragged:", resp_right_dragged as *const c_void),
        ("otherMouseDown:", resp_other_down as *const c_void),
        ("otherMouseUp:", resp_other_up as *const c_void),
        ("otherMouseDragged:", resp_other_dragged as *const c_void),
        ("mouseMoved:", resp_mouse_moved as *const c_void),
        ("mouseEntered:", resp_mouse_entered as *const c_void),
        ("mouseExited:", resp_mouse_exited as *const c_void),
        ("scrollWheel:", resp_scroll as *const c_void),
        ("keyDown:", resp_key_down as *const c_void),
        ("keyUp:", resp_key_up as *const c_void),
        ("flagsChanged:", resp_flags_changed as *const c_void),
        ("acceptsFirstResponder", resp_no as *const c_void),
        ("becomeFirstResponder", resp_yes as *const c_void),
        ("resignFirstResponder", resp_yes as *const c_void),
        ("performKeyEquivalent:", resp_no_arg as *const c_void),
        ("interpretKeyEvents:", resp_interpret_key_events as *const c_void),
        ("doCommandBySelector:", resp_do_command as *const c_void),
    ] {
        add_method(responder, sel, imp);
    }
    let view = objc_getClass(c"NSView".as_ptr()) as *mut ObjcClass;
    add_method(view, "hitTest:", view_hit_test as *const c_void);
    add_method(view, "performKeyEquivalent:", view_perform_key_equivalent as *const c_void);

    let window = objc_getClass(c"NSWindow".as_ptr()) as *mut ObjcClass;
    add_method(window, "sendEvent:", win_send_event as *const c_void);
    add_method(window, "makeFirstResponder:", win_make_first_responder as *const c_void);
    add_method(window, "firstResponder", win_first_responder as *const c_void);
    add_method(window, "acceptsFirstResponder", resp_yes as *const c_void);
    obuntu_abi_foundation::props::property(window, "acceptsMouseMovedEvents", obuntu_abi_foundation::props::Kind::Int, None, 0);

    let app = objc_getClass(c"NSApplication".as_ptr()) as *mut ObjcClass;
    add_method(app, "noResponderFor:", app_no_responder as *const c_void);

    let menu = objc_getClass(c"NSMenu".as_ptr()) as *mut ObjcClass;
    add_method(menu, "performKeyEquivalent:", menu_perform_key_equivalent as *const c_void);

    let button = objc_getClass(c"NSButton".as_ptr()) as *mut ObjcClass;
    add_method(button, "mouseDown:", button_mouse_down as *const c_void);
    add_method(button, "mouseUp:", button_mouse_up as *const c_void);
    add_method(button, "highlight:", button_highlight as *const c_void);
    obuntu_abi_foundation::props::property(button, "highlighted", obuntu_abi_foundation::props::Kind::Int, Some("isHighlighted"), 0);

    let field = objc_getClass(c"NSTextField".as_ptr()) as *mut ObjcClass;
    obuntu_abi_foundation::props::bool_is_properties(field, &[("editable", true), ("selectable", true)]);

    let event = objc_getClass(c"NSEvent".as_ptr()) as *mut ObjcClass;
    add_class_method(event, "modifierFlags", ev_cls_modifier_flags as *const c_void);
    add_class_method(event, "pressedMouseButtons", ev_cls_pressed_buttons as *const c_void);
    add_class_method(event, "mouseLocation", ev_cls_mouse_location as *const c_void);
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_objc::runtime::objc_alloc_init;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn drain() {
        let app = crate::app::shared_application();
        loop {
            let ev = crate::events::take_queued_event(u64::MAX, true);
            if ev.is_null() {
                break;
            }
            crate::events::app_send_event(app, std::ptr::null(), ev);
        }
    }

    fn key(code: u32, text: &str, pressed: bool) -> WaylandEvent {
        WaylandEvent::Key(KeyInput { keycode: code, pressed, text: text.into(), text_unmodified: text.into(), keysym: 0, repeats: false })
    }

    #[test]
    fn clicks_reach_buttons_and_typing_edits_the_focused_field() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        static CLICKS: AtomicUsize = AtomicUsize::new(0);
        extern "C-unwind" fn on_click(_: *mut c_void, _: *const c_char, _: usize) {
            CLICKS.fetch_add(1, Ordering::SeqCst);
        }
        crate::init_appkit_classes();
        let tcls = obuntu_abi_objc::runtime::objc_allocateClassPair(objc_getClass(c"NSObject".as_ptr()), c"OBInputTestTarget".as_ptr(), 0);
        obuntu_abi_objc::runtime::class_addMethod(tcls, intern_sel("clicked:"), on_click as *const c_void, std::ptr::null());
        obuntu_abi_objc::runtime::objc_registerClassPair(tcls);
        let target = objc_alloc_init(tcls);

        let win = crate::window::create_window("Input", 300, 200);
        let content = crate::views::make_view_with_frame(CGRect::new(0.0, 0.0, 300.0, 200.0));
        send(win, "setContentView:", content as usize);
        let btn = crate::views::make_button("Go", CGRect::new(20.0, 20.0, 100.0, 30.0));
        send(btn, "setTarget:", target as usize);
        send(btn, "setAction:", intern_sel("clicked:") as usize);
        send(content, "addSubview:", btn as usize);
        let field = crate::views::make_text_field("", CGRect::new(20.0, 100.0, 200.0, 24.0));
        send(content, "addSubview:", field as usize);

        // Cocoa y = content height - surface y.
        let h = crate::window::windows().lock().unwrap().get(&(win as usize)).map(|w| w.frame.size.height).unwrap();
        let cf = crate::state::store().lock().unwrap().views.get(&(content as usize)).map(|v| v.frame).unwrap();
        assert_eq!(cf.size.height, h);
        let sy = |cocoa_y: f64| h - cocoa_y;
        handle(win as usize, h, &WaylandEvent::PointerEnter { x: 50.0, y: sy(35.0) });
        handle(win as usize, h, &WaylandEvent::PointerButton { button: 0x110, pressed: true });
        handle(win as usize, h, &WaylandEvent::PointerButton { button: 0x110, pressed: false });
        drain();
        assert_eq!(CLICKS.load(Ordering::SeqCst), 1);

        handle(win as usize, h, &WaylandEvent::PointerMotion { x: 60.0, y: sy(112.0) });
        handle(win as usize, h, &WaylandEvent::PointerButton { button: 0x110, pressed: true });
        handle(win as usize, h, &WaylandEvent::PointerButton { button: 0x110, pressed: false });
        drain();
        assert_eq!(send(first_responder(win), "delegate", 0), field, "the keys go to what the field is written in");
        for (c, t) in [(35, "h"), (23, "i"), (2, "!")] {
            handle(win as usize, h, &key(c, t, true));
            handle(win as usize, h, &key(c, t, false));
        }
        handle(win as usize, h, &key(14, "\u{8}", true));
        drain();
        assert_eq!(crate::state::extract_string(send(field, "stringValue", 0)), "hi");
    }

    #[test]
    fn keys_are_known_by_what_they_mean() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        let k = |keycode, keysym, t: &str| {
            key_position(&KeyInput { keycode, pressed: true, text: t.into(), text_unmodified: t.into(), keysym, repeats: false })
        };
        // A virtual keyboard that numbers its keys from 1.
        assert_eq!(k(1, 't' as u32, "t"), 20);
        assert_eq!(k(14, '@' as u32, "@"), 0);
        assert_eq!(k(3, 0xff0d, "\r"), 28);
        // An ordinary keyboard: a French layout's A stays where it is.
        assert_eq!(k(16, 'a' as u32, "a"), 16);
        assert_eq!(k(1, 0xff1b, "\u{1b}"), 1);
        // Caps Lock made to be Escape.
        assert_eq!(k(58, 0xff1b, "\u{1b}"), 1);
        assert_eq!(k(103, 0xff52, ""), 103);
    }

    #[test]
    fn keycodes_characters_and_modifiers_follow_macos() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(mac_keycode(30), 0x00); // A
        assert_eq!(mac_keycode(28), 0x24); // Return
        assert_eq!(mac_keycode(103), 0x7E); // Up
        assert_eq!(special_characters(103), char::from_u32(0xF700));
        assert_eq!(special_characters(14), Some('\u{7f}'));
        let m = Modifiers { control: true, shift: true, ..Default::default() };
        if !physical_keys() {
            assert_eq!(flags_for(m), FLAG_COMMAND | FLAG_SHIFT);
        }
    }
}

#[cfg(test)]
mod point_tests {
    use super::*;
    use crate::state::{store, ViewKind, ViewState};
    use obuntu_abi_objc::runtime::class_createInstance;

    extern "C-unwind" fn yes(_: *mut c_void, _: *const c_char) -> usize {
        1
    }

    fn view(class: &std::ffi::CStr, frame: CGRect, sup: usize) -> usize {
        let v = class_createInstance(objc_getClass(class.as_ptr()), 0) as usize;
        let mut st = store().lock().unwrap();
        st.views.insert(v, ViewState { superview: sup, ..ViewState::new(ViewKind::Plain, frame) });
        if let Some(p) = st.views.get_mut(&sup) {
            p.subviews.push(v);
        }
        v
    }

    #[test]
    fn clicks_reach_the_view_under_them_and_convert_both_ways() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        crate::init_appkit_classes();
        let flipped = obuntu_abi_objc::runtime::objc_allocateClassPair(objc_getClass(c"NSView".as_ptr()), c"PointTestFlipped".as_ptr(), 0);
        obuntu_abi_objc::runtime::objc_registerClassPair(flipped);
        add_method(flipped, "isFlipped", yes as *const c_void);

        let win = crate::window::create_window("Points", 400, 300);
        let content = send(win, "contentView", 0) as usize;
        // An app may ask the content view's superview to convert, so there has to be one.
        let frame_view = send(content as *mut c_void, "superview", 0);
        assert!(!frame_view.is_null());
        assert_eq!(send(frame_view, "nextResponder", 0), win);
        let p = crate::views::convert_point(CGPoint { x: 200.0, y: 170.0 }, 0, frame_view as usize);
        assert_eq!((p.x, p.y), (200.0, 170.0));

        let list = view(c"PointTestFlipped", CGRect::new(100.0, 50.0, 200.0, 200.0), content);
        let row = view(c"NSView", CGRect::new(10.0, 20.0, 100.0, 30.0), list);
        // 20 below the top of the list, whose top is at 250 in the window.
        let r = crate::views::convert_rect(CGRect::new(0.0, 0.0, 100.0, 30.0), row, 0);
        assert_eq!((r.origin.x, r.origin.y, r.size.width, r.size.height), (110.0, 200.0, 100.0, 30.0));
        assert_eq!(call_hit_test(frame_view, CGPoint { x: 120.0, y: 205.0 }) as usize, row);
        assert_eq!(call_hit_test(frame_view, CGPoint { x: 120.0, y: 60.0 }) as usize, list);

        // Scrolled down by 15, the row moves up by as much.
        store().lock().unwrap().views.get_mut(&list).unwrap().bounds = Some(CGRect::new(0.0, 15.0, 200.0, 200.0));
        let p = crate::views::convert_point(CGPoint { x: 0.0, y: 0.0 }, row, 0);
        assert_eq!((p.x, p.y), (110.0, 215.0));
        let back = crate::views::convert_point(p, 0, row);
        assert_eq!((back.x, back.y), (0.0, 0.0));
    }

    #[test]
    fn scripted_input_is_read_in_order() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        let s = ScriptedInput::parse("3: type hi; 1:click 5,6");
        assert_eq!(s.steps, [(1.0, "click 5,6".to_owned()), (3.0, "type hi".to_owned())]);
        assert_eq!(ScriptedInput::events("click 5,6").len(), 4);
        assert_eq!(ScriptedInput::events("type hi").len(), 4);
    }
}
