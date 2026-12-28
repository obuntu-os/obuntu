//! `GameController`: controllers as Linux tells of them, which knows what each button is.
//!
//! Not provided: rumble (`haptics` is nil, as for a controller without it), battery, lights,
//! movement, and controllers with one hand or none.

use obuntu_abi_darwin::guest_call::call_c_fp;
use obuntu_abi_darwin::queues;
use obuntu_abi_foundation::notifications;
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_ulong, c_void, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

extern "C" {
    fn open(path: *const c_char, flags: c_int, ...) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn read(fd: c_int, at: *mut c_void, n: usize) -> isize;
    fn ioctl(fd: c_int, what: c_ulong, ...) -> c_int;
}

/// What a controller has, in the order of [`NAMES`].
const NAMES: [&str; 19] = [
    "buttonA", "buttonB", "buttonX", "buttonY", "leftShoulder", "rightShoulder", "leftTrigger", "rightTrigger", "leftThumbstickButton", "rightThumbstickButton", "buttonOptions", "buttonMenu", "buttonHome", "buttonShare", "up", "down",
    "left", "right", "touchpadButton",
];
const PADS: [&str; 3] = ["dpad", "leftThumbstick", "rightThumbstick"];
const LEFT_TRIGGER: usize = 6;
const RIGHT_TRIGGER: usize = 7;
const UP: usize = 14;

#[derive(Clone, Debug, Default, PartialEq)]
struct About {
    node: PathBuf,
    name: String,
    vendor: u32,
    product: u32,
    axes: u64,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct State {
    buttons: [f32; NAMES.len()],
    /// Each stick across and up, from -1 to 1.
    sticks: [[f32; 2]; 2],
}

fn text_of(p: PathBuf) -> String {
    std::fs::read_to_string(p).unwrap_or_default().trim().to_owned()
}
/// Whether a bit is set in one of the system's lists of words, the highest first.
fn has_bit(words: &str, bit: usize) -> bool {
    let w = words.split_whitespace().rev().nth(bit / 64);
    w.and_then(|w| u64::from_str_radix(w, 16).ok()).is_some_and(|w| w >> (bit % 64) & 1 != 0)
}
const A: usize = 0x130;
/// The controllers in a folder like `/sys/class/input`.
fn all(class: &Path) -> Vec<About> {
    let events = std::fs::read_dir(class).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("event"));
    let mut found: Vec<About> = events
        .filter_map(|e| {
            let d = e.path().join("device");
            let (keys, axes) = (text_of(d.join("capabilities/key")), text_of(d.join("capabilities/abs")));
            // One with its main button and a stick.
            (has_bit(&keys, A) && has_bit(&axes, 0) && has_bit(&axes, 1)).then(|| About {
                node: Path::new("/dev/input").join(e.file_name()),
                name: text_of(d.join("name")),
                vendor: u32::from_str_radix(&text_of(d.join("id/vendor")), 16).unwrap_or(0),
                product: u32::from_str_radix(&text_of(d.join("id/product")), 16).unwrap_or(0),
                axes: u64::from_str_radix(axes.split_whitespace().last().unwrap_or("0"), 16).unwrap_or(0),
            })
        })
        .collect();
    found.sort_by(|a, b| a.node.cmp(&b.node));
    found
}
const SONY: u32 = 0x054c;
const NINTENDO: u32 = 0x057e;
const MICROSOFT: u32 = 0x045e;
impl About {
    /// Its class of `GCExtendedGamepad` and what Apple calls its kind.
    fn kind(&self) -> (&'static str, &'static str) {
        const DUALSENSE: [u32; 2] = [0x0ce6, 0x0df2];
        match self.vendor {
            SONY if DUALSENSE.contains(&self.product) => ("GCDualSenseGamepad", "DualSense"),
            SONY => ("GCDualShockGamepad", "DualShock 4"),
            MICROSOFT => ("GCXboxGamepad", "Xbox One"),
            NINTENDO => ("GCExtendedGamepad", "Switch Pro Controller"),
            _ => ("GCExtendedGamepad", "MFi"),
        }
    }
    fn has(&self, axis: u16) -> bool {
        self.axes >> axis & 1 != 0
    }
}

/// How far each axis goes.
type Ranges = HashMap<u16, (i32, i32)>;
fn ranges(fd: c_int, about: &About) -> Ranges {
    const AXES: u16 = 0x18;
    (0..AXES)
        .filter(|a| about.has(*a))
        .map(|a| {
            // `EVIOCGABS`: now, least, most, and three more.
            let mut r = [0i32; 6];
            let what: c_ulong = 2 << 30 | 24 << 16 | (b'E' as c_ulong) << 8 | (0x40 + a as c_ulong);
            unsafe { ioctl(fd, what, r.as_mut_ptr()) };
            (a, if r[2] > r[1] { (r[1], r[2]) } else { (-32768, 32767) })
        })
        .collect()
}
/// Takes in what a controller says.
fn take(s: &mut State, about: &About, ranges: &Ranges, kind: u16, code: u16, value: i32) {
    const KEY: u16 = 1;
    const AXIS: u16 = 3;
    let (least, most) = ranges.get(&code).copied().unwrap_or((-1, 1));
    let part = ((value - least) as f32 / (most - least).max(1) as f32).clamp(0.0, 1.0);
    match (kind, code) {
        (KEY, _) => {
            // By where they are on some, by what is written on them on others.
            let places = matches!(about.vendor, SONY | NINTENDO);
            let i = match code {
                0x130 => 0,
                0x131 => 1,
                0x133 => if places { 3 } else { 2 },
                0x134 => if places { 2 } else { 3 },
                0x136 => 4,
                0x137 => 5,
                // Told of with how far they are pressed as well.
                0x138 if about.has(2) => return,
                0x139 if about.has(5) => return,
                0x138 => LEFT_TRIGGER,
                0x139 => RIGHT_TRIGGER,
                0x13d => 8,
                0x13e => 9,
                0x13a => 10,
                0x13b => 11,
                0x13c => 12,
                0xa7 => 13,
                0x220..=0x223 => UP + code as usize - 0x220,
                _ => return,
            };
            s.buttons[i] = (value != 0) as u8 as f32;
        }
        (AXIS, _) => {
            // Some have their triggers as pedals and the right stick where others have those.
            const GAS: u16 = 9;
            const BRAKE: u16 = 10;
            let pedals = about.has(GAS) && about.has(BRAKE);
            // Up is up here, and an axis that rests in the middle does so exactly.
            let way = |up: bool| {
                let v = part * 2.0 - 1.0;
                let v = if v.abs() < 0.01 { 0.0 } else { v };
                if up { -v } else { v }
            };
            match code {
                0 => s.sticks[0][0] = way(false),
                1 => s.sticks[0][1] = way(true),
                3 => s.sticks[1][0] = way(false),
                4 => s.sticks[1][1] = way(true),
                2 if pedals => s.sticks[1][0] = way(false),
                5 if pedals => s.sticks[1][1] = way(true),
                2 | BRAKE => s.buttons[LEFT_TRIGGER] = part,
                5 | GAS => s.buttons[RIGHT_TRIGGER] = part,
                0x10 => (s.buttons[UP + 2], s.buttons[UP + 3]) = ((value < 0) as u8 as f32, (value > 0) as u8 as f32),
                0x11 => (s.buttons[UP], s.buttons[UP + 1]) = ((value < 0) as u8 as f32, (value > 0) as u8 as f32),
                _ => {}
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------- Objects

/// A controller, whose parts ask it.
#[derive(Default)]
struct Pad {
    about: About,
    now: State,
    /// What apps were told last.
    told: State,
    gone: bool,
}
#[derive(Default)]
struct Part {
    pad: Weak,
    /// Which button, or which stick and way; the way 2 is of all of it.
    button: Option<usize>,
    stick: usize,
    way: usize,
}
fn pads() -> MutexGuard<'static, Vec<Held>> {
    static P: OnceLock<Mutex<Vec<Held>>> = OnceLock::new();
    P.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}
static IN_BACKGROUND: AtomicBool = AtomicBool::new(false);
/// Whether an app may hear controllers now: when it is the one in front, or asked for more.
fn may_hear() -> bool {
    let app = class("NSApplication");
    IN_BACKGROUND.load(Ordering::Acquire) || app.is_null() || asks(send(app, "sharedApplication", &[]), "isActive", &[])
}
fn state(pad: Id) -> State {
    let s = if pad.is_null() { State::default() } else { with::<Pad, _>(pad, |p| if p.gone { State::default() } else { p.now }) };
    if may_hear() { s } else { State::default() }
}
fn part<R>(o: Id, f: impl FnOnce(&Part) -> R) -> R {
    with::<Part, _>(o, |p| f(p))
}
fn read_part(o: Id) -> f32 {
    let (pad, button, stick, way) = part(o, |p| (p.pad.held(), p.button, p.stick, p.way));
    let s = state(pad.get());
    value_of(&s, button, stick, way)
}
/// Of a button; of a stick an axis (0, 1), or how far it is up, down, left or right (2 to 5).
fn value_of(s: &State, button: Option<usize>, stick: usize, way: usize) -> f32 {
    if let Some(b) = button {
        return s.buttons[b];
    }
    let [x, y] = match stick {
        0 => [s.buttons[UP + 3] - s.buttons[UP + 2], s.buttons[UP] - s.buttons[UP + 1]],
        n => s.sticks[n - 1],
    };
    match way {
        0 => x,
        1 => y,
        2 => y.max(0.0),
        3 => (-y).max(0.0),
        4 => (-x).max(0.0),
        _ => x.max(0.0),
    }
}
const PRESSED: f32 = 0.0;
extern "C-unwind" fn p_value(o: Id, _: Sel) -> f32 {
    read_part(o)
}
extern "C-unwind" fn p_pressed(o: Id, _: Sel) -> bool {
    read_part(o) > PRESSED
}
extern "C-unwind" fn p_analog(o: Id, _: Sel) -> bool {
    part(o, |p| p.button.is_none_or(|b| b == LEFT_TRIGGER || b == RIGHT_TRIGGER))
}

fn new_part(name: &str, pad: Id, button: Option<usize>, stick: usize, way: usize, called: &str) -> Id {
    let o = make(class(name), Part { pad: Weak::new(pad), button, stick, way });
    props::store(o, "localizedName", Kind::Copy, text(called) as u64);
    props::store(o, "unmappedLocalizedName", Kind::Copy, text(called) as u64);
    o
}
fn new_pad(about: About) -> Held {
    let (class_name, kind) = about.kind();
    let name = about.name.clone();
    let xbox = about.vendor == MICROSOFT;
    let c = make(class("GCController"), Pad { about, ..Default::default() });
    let g = objc_autorelease(send(class(class_name), "new", &[]));
    let set = |o: Id, k: &'static str, v: Id| props::store(o, k, Kind::Strong, v as u64);
    for (i, n) in NAMES.iter().enumerate() {
        // Those not every controller has are nil on the others.
        if (UP..UP + 4).contains(&i) || *n == "touchpadButton" || *n == "buttonShare" && !xbox {
            continue;
        }
        set(g, n, new_part("GCControllerButtonInput", c, Some(i), 0, 0, n));
    }
    for (stick, n) in PADS.iter().enumerate() {
        let p = new_part("GCControllerDirectionPad", c, None, stick, 0, n);
        for (way, k) in ["xAxis", "yAxis"].into_iter().enumerate() {
            set(p, k, new_part("GCControllerAxisInput", c, None, stick, way, k));
        }
        for (i, k) in ["up", "down", "left", "right"].into_iter().enumerate() {
            set(p, k, new_part("GCControllerButtonInput", c, None, stick, i + 2, k));
        }
        set(g, n, p);
    }
    props::store(g, "controller", Kind::Assign, c as u64);
    set(c, "extendedGamepad", g);
    set(c, "physicalInputProfile", g);
    props::store(c, "vendorName", Kind::Copy, text(&name) as u64);
    props::store(c, "productCategory", Kind::Copy, text(kind) as u64);
    Held::new(c)
}

/// Tells an app's blocks what is other than they were told last. On the main queue.
fn tell(c: Id) {
    let now = state(c);
    let before = with::<Pad, _>(c, |p| std::mem::replace(&mut p.told, now));
    if before == now {
        return;
    }
    let g = props::load(c, "extendedGamepad") as Id;
    let get = |o: Id, k: &'static str| props::load(o, k) as Id;
    let real = |n: f32| f64::from_bits(n.to_bits() as u64);
    let run = |block: Id, ints: &[u64], reals: &[f64]| {
        if !block.is_null() {
            let all: Vec<u64> = std::iter::once(block as u64).chain(ints.iter().copied()).collect();
            call_c_fp(unsafe { *(block as *const usize).add(2) }, &all, reals);
        }
    };
    let changed = |button: Option<usize>, stick: usize, way: usize| {
        let (a, b) = (value_of(&before, button, stick, way), value_of(&now, button, stick, way));
        (a != b).then_some((a, b))
    };
    let button = |o: Id, a: f32, b: f32| {
        let pressed = b > PRESSED;
        run(get(o, "valueChangedHandler"), &[o as u64, pressed as u64], &[real(b)]);
        if (a > PRESSED) != pressed {
            run(get(o, "pressedChangedHandler"), &[o as u64, pressed as u64], &[real(b)]);
        }
    };
    let of_all = |o: Id| run(get(g, "valueChangedHandler"), &[g as u64, o as u64], &[]);
    for (i, n) in NAMES.iter().enumerate() {
        let o = get(g, n);
        if let (false, Some((a, b))) = (o.is_null(), changed(Some(i), 0, 0)) {
            button(o, a, b);
            of_all(o);
        }
    }
    for (stick, n) in PADS.iter().enumerate() {
        let p = get(g, n);
        let mut any = false;
        for (way, k) in ["xAxis", "yAxis"].into_iter().enumerate() {
            if let Some((_, b)) = changed(None, stick, way) {
                run(get(get(p, k), "valueChangedHandler"), &[get(p, k) as u64], &[real(b)]);
                any = true;
            }
        }
        for (i, k) in ["up", "down", "left", "right"].into_iter().enumerate() {
            if let Some((a, b)) = changed(None, stick, i + 2) {
                button(get(p, k), a, b);
            }
        }
        if any {
            let [x, y] = [0, 1].map(|w| real(value_of(&now, None, stick, w)));
            run(get(p, "valueChangedHandler"), &[p as u64], &[x, y]);
            of_all(p);
        }
    }
}

/// Reads one until it is gone.
fn listen(fd: c_int, about: About, c: Weak) {
    let ranges = ranges(fd, &about);
    // A time of 16 bytes, what kind, which, and how much.
    const EVENT: usize = 24;
    let mut b = [0u8; EVENT * 64];
    let mut new: Option<State> = None;
    loop {
        let n = unsafe { read(fd, b.as_mut_ptr() as *mut c_void, b.len()) };
        if n <= 0 {
            break;
        }
        for e in b[..n as usize].chunks_exact(EVENT) {
            let (kind, code, value) = (u16::from_ne_bytes([e[16], e[17]]), u16::from_ne_bytes([e[18], e[19]]), i32::from_ne_bytes([e[20], e[21], e[22], e[23]]));
            let o = c.held();
            if o.get().is_null() {
                unsafe { close(fd) };
                return;
            }
            let s = new.get_or_insert_with(|| with::<Pad, _>(o.get(), |p| p.now));
            if kind != 0 {
                take(s, &about, &ranges, kind, code, value);
                continue;
            }
            // All of what belongs together has come.
            with::<Pad, _>(o.get(), |p| p.now = *s);
            new = None;
            queues::on_main_queue(move || pooled(|| tell(o.get())));
        }
    }
    unsafe { close(fd) };
    let o = c.held();
    if !o.get().is_null() {
        left(o);
    }
}
fn say(name: &'static str, c: Held) {
    queues::on_main_queue(move || {
        pooled(|| {
            let center = send(class("NSNotificationCenter"), "defaultCenter", &[]);
            send(center, "postNotification:", &[notifications::notification(name, c.get(), NIL) as usize]);
        })
    });
}
fn left(c: Held) {
    if with::<Pad, _>(c.get(), |p| std::mem::replace(&mut p.gone, true)) {
        return;
    }
    let kept: Vec<Held> = {
        let mut all = pads();
        let kept = all.iter().filter(|p| p.get() != c.get()).cloned().collect();
        std::mem::replace(&mut *all, kept)
    };
    drop(kept);
    say("GCControllerDidDisconnectNotification", c);
}
fn came(fd: c_int, about: About) {
    let c = new_pad(about.clone());
    pads().push(c.clone());
    let weak = Weak::new(c.get());
    if obuntu_abi_darwin::gs_tls::spawn_named("controller", move || listen(fd, about, weak)).is_err() {
        return left(c);
    }
    say("GCControllerDidConnectNotification", c);
}
/// Finds those that are new; each says itself when it is gone.
fn look(class: &Path) {
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    for a in all(class) {
        if pads().iter().any(|p| with::<Pad, _>(p.get(), |p| p.about.node == a.node)) {
            continue;
        }
        const READ_AND_CLOSED_BY_EXEC: c_int = 0o2000000;
        let Ok(path) = CString::new(a.node.to_string_lossy().as_bytes()) else { continue };
        // One that may not be opened yet is looked at again when that changes.
        let fd = unsafe { open(path.as_ptr(), READ_AND_CLOSED_BY_EXEC) };
        if fd >= 0 {
            came(fd, a);
        }
    }
}
/// Starts to look for controllers, when an app first asks for them.
fn start() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let class = Path::new("/sys/class/input");
        pooled(|| look(class));
        crate::devices::watch(Path::new("/dev/input"), "event", move || pooled(|| look(class)));
    });
}

extern "C-unwind" fn c_all(_: Id, _: Sel) -> Id {
    start();
    let all = pads().clone();
    array(all.iter().map(Held::get).collect())
}
extern "C-unwind" fn c_current(_: Id, _: Sel) -> Id {
    start();
    let first = pads().first().cloned();
    first.map_or(NIL, |c| objc_autorelease(objc_retain(c.get())))
}
extern "C-unwind" fn c_discover(_: Id, _: Sel, block: Id) {
    start();
    // The desktop pairs them; those that are there are found already.
    let block = keep_block(block);
    queues::on_main_queue(move || {
        call(block.get(), &[]);
    });
}
extern "C-unwind" fn c_stop(_: Id, _: Sel) {}
extern "C-unwind" fn c_background(_: Id, _: Sel) -> bool {
    IN_BACKGROUND.load(Ordering::Acquire)
}
extern "C-unwind" fn c_set_background(_: Id, _: Sel, on: bool) {
    IN_BACKGROUND.store(on, Ordering::Release);
}
extern "C-unwind" fn no(_: Id, _: Sel) -> bool {
    false
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    use Kind::{Assign, Copy, Int, Strong};
    let c = define::<Pad>("GCController", "NSObject");
    class_methods(c, &[
        ("controllers", c_all as P),
        ("current", c_current as P),
        ("startWirelessControllerDiscoveryWithCompletionHandler:", c_discover as P),
        ("stopWirelessControllerDiscovery", c_stop as P),
        ("shouldMonitorBackgroundEvents", c_background as P),
        ("setShouldMonitorBackgroundEvents:", c_set_background as P),
    ]);
    const UNSET: u64 = -1i64 as u64;
    props::property(c as _, "playerIndex", Int, None, UNSET);
    props::properties(c as _, Copy, &["vendorName", "productCategory", "controllerPausedHandler"]);
    props::properties(c as _, Strong, &["extendedGamepad", "microGamepad", "gamepad", "physicalInputProfile", "motion", "battery", "light", "haptics", "handlerQueue"]);
    methods(c, &[("isAttachedToDevice", no as P), ("isSnapshot", no as P)]);

    // Its parts keep what they are of themselves, and their properties beside it.
    let element = obuntu_abi_foundation::payload::subclass("GCControllerElement", "NSObject");
    props::properties(element as _, Copy, &["localizedName", "unmappedLocalizedName", "sfSymbolsName", "unmappedSfSymbolsName"]);
    for (name, more) in [
        ("GCControllerButtonInput", &[("value", p_value as P), ("isPressed", p_pressed as P), ("isTouched", p_pressed as P)][..]),
        ("GCControllerAxisInput", &[("value", p_value as P)]),
        ("GCControllerDirectionPad", &[]),
    ] {
        let c = define::<Part>(name, "GCControllerElement");
        methods(c, more);
        methods(c, &[("isAnalog", p_analog as P)]);
        props::properties(c as _, Copy, &["valueChangedHandler", "pressedChangedHandler", "touchedChangedHandler"]);
        props::properties(c as _, Strong, &["xAxis", "yAxis", "up", "down", "left", "right"]);
    }
    let profile = props::define_class("GCPhysicalInputProfile", class("NSObject") as _);
    props::properties(profile, Assign, &["controller"]);
    let g = props::define_class("GCExtendedGamepad", profile as _);
    props::properties(g, Copy, &["valueChangedHandler"]);
    let own: Vec<&'static str> = NAMES[..13].iter().chain(&PADS).copied().collect();
    props::properties(g, Strong, &own);
    let x = props::define_class("GCXboxGamepad", g as _);
    props::properties(x, Strong, &["buttonShare", "paddleButton1", "paddleButton2", "paddleButton3", "paddleButton4"]);
    for name in ["GCDualShockGamepad", "GCDualSenseGamepad"] {
        let s = props::define_class(name, g as _);
        props::properties(s, Strong, &["touchpadButton", "touchpadPrimary", "touchpadSecondary"]);
    }
    for name in ["GCController", "GCControllerElement", "GCControllerButtonInput", "GCControllerAxisInput", "GCControllerDirectionPad", "GCPhysicalInputProfile", "GCExtendedGamepad", "GCXboxGamepad", "GCDualShockGamepad", "GCDualSenseGamepad"] {
        let c = class(name);
        syms.insert(format!("_OBJC_CLASS_$_{name}").leak(), c as usize);
        syms.insert(format!("_OBJC_METACLASS_$_{name}").leak(), obuntu_abi_objc::runtime::object_getClass(c) as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_darwin::runloop;
    use std::io::Write;
    use std::os::fd::IntoRawFd;

    fn event(kind: u16, code: u16, value: i32) -> Vec<u8> {
        [&[0; 16][..], &kind.to_ne_bytes(), &code.to_ne_bytes(), &value.to_ne_bytes()].concat()
    }
    fn until(what: &str, f: impl Fn() -> bool) {
        let from = std::time::Instant::now();
        while !f() {
            assert!(from.elapsed().as_secs() < 10, "still waits for {what}");
            runloop::cf_runloop_pump_once(runloop::cf_runloop_get_main());
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    static TOLD: Mutex<Vec<(usize, u32, bool)>> = Mutex::new(Vec::new());
    extern "C" fn button_changed(_: Id, o: Id, value: f32, pressed: bool) {
        TOLD.lock().unwrap().push((o as usize, value.to_bits(), pressed));
    }

    #[test]
    fn controllers_are_told_from_keyboards() {
        let dir = std::env::temp_dir().join(format!("pads-{}", std::process::id()));
        for (n, keys, axes, vendor) in [("event1", "7cdb000000000000 0 0 0 0", "3003f", "045e"), ("event2", "fffffffffffffffe", "0", "1"), ("mouse0", "1", "3", "2")] {
            std::fs::create_dir_all(dir.join(n).join("device/capabilities")).unwrap();
            std::fs::create_dir_all(dir.join(n).join("device/id")).unwrap();
            for (f, t) in [("capabilities/key", keys), ("capabilities/abs", axes), ("id/vendor", vendor), ("id/product", "028e"), ("name", "Pad")] {
                std::fs::write(dir.join(n).join("device").join(f), format!("{t}\n")).unwrap();
            }
        }
        let found = all(&dir);
        assert_eq!(found, [About { node: "/dev/input/event1".into(), name: "Pad".into(), vendor: MICROSOFT, product: 0x28e, axes: 0x3003f }]);
        assert_eq!(found[0].kind().0, "GCXboxGamepad");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_app_reads_a_controller() {
        obuntu_abi_foundation::init_foundation_classes();
        obuntu_abi_objc::blocks::register_block_classes();
        register(&mut HashMap::new());
        let (theirs, mut ours) = std::io::pipe().unwrap();
        came(theirs.into_raw_fd(), About { node: "/test".into(), name: "Test Pad".into(), vendor: MICROSOFT, product: 1, axes: 0x3003f });
        let c = pads().first().unwrap().clone();
        let g = send(c.get(), "extendedGamepad", &[]);
        let get = |o: Id, k: &str| send(o, k, &[]);
        assert_eq!((string(get(c.get(), "vendorName")).as_deref(), get(c.get(), "playerIndex") as isize), (Some("Test Pad"), -1));
        assert!(is_a(g, "GCXboxGamepad") && !get(g, "buttonShare").is_null() && get(g, "paddleButton1").is_null());
        let about = Box::leak(Box::new([0usize, 32]));
        let b = Box::leak(Box::new([obuntu_abi_objc::blocks::_NSConcreteGlobalBlock.as_ptr() as usize, 1 << 28, button_changed as *const () as usize, about.as_ptr() as usize]));
        let a = get(g, "buttonA");
        send(a, "setPressedChangedHandler:", &[b.as_ptr() as usize]);
        assert_eq!(get(a, "pressedChangedHandler"), b.as_ptr() as Id);
        // A down, X as it is written on it, the left stick up and the pad to the left.
        for e in [event(1, 0x130, 1), event(1, 0x133, 1), event(3, 1, -32768), event(3, 0x10, -1), event(3, 2, 32767), event(0, 0, 0)] {
            ours.write_all(&e).unwrap();
        }
        until("the button", || !TOLD.lock().unwrap().is_empty());
        assert_eq!(*TOLD.lock().unwrap(), [(a as usize, 1f32.to_bits(), true)]);
        let value = |o: Id| p_value(o, std::ptr::null());
        assert!(asks(get(g, "buttonX"), "isPressed", &[]) && !asks(get(g, "buttonY"), "isPressed", &[]));
        assert_eq!((value(get(get(g, "leftThumbstick"), "yAxis")), value(get(get(g, "leftThumbstick"), "up")), value(get(get(g, "dpad"), "xAxis"))), (1.0, 1.0, -1.0));
        assert_eq!(value(get(g, "leftTrigger")), 1.0);
        drop(ours);
        until("its end", || pads().is_empty());
        assert_eq!(value(a), 0.0);
    }
}
