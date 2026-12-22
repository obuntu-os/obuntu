//! GameController (`GCController`, `GCExtendedGamepad`, `GCXboxGamepad`, `GCDualShockGamepad`,
//! `GCDualSenseGamepad`, `GCDeviceHaptics`, `GCDeviceBattery`), CoreHaptics (`CHHapticEngine`,
//! `CHHapticPattern`, `CHHapticEvent`, `CHHapticEventParameter`, `CHHapticDynamicParameter`),
//! and ForceFeedback (`FF*`), backed by Linux `libevdev.so.2` (`dlopen`) and kernel `EVIOCSFF`
//! force-feedback / rumble ioctls.

use super::dl::cstr;
use super::objc_util::{self as ou, States};
use crate::frameworks::services::constant_str;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

extern "C" {
    fn open(path: *const c_char, flags: c_int, ...) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
    fn ioctl(fd: c_int, req: c_ulong, ...) -> c_int;
}

const O_RDONLY: c_int = 0;
const O_RDWR: c_int = 2;
const O_NONBLOCK: c_int = 0x800;

// Linux input event types & codes
const EV_KEY: u16 = 0x01;
const EV_ABS: u16 = 0x03;
const EV_FF: u16 = 0x15;

const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_Z: u16 = 0x02;
const ABS_RX: u16 = 0x03;
const ABS_RY: u16 = 0x04;
const ABS_RZ: u16 = 0x05;
const ABS_HAT0X: u16 = 0x10;
const ABS_HAT0Y: u16 = 0x11;

const BTN_JOYSTICK: u16 = 0x120;
const BTN_SOUTH: u16 = 0x130; // A / Cross
const BTN_EAST: u16 = 0x131;  // B / Circle
const BTN_NORTH: u16 = 0x133; // X / Square (or North)
const BTN_WEST: u16 = 0x134;  // Y / Triangle
const BTN_TL: u16 = 0x136;    // L1 / LB
const BTN_TR: u16 = 0x137;    // R1 / RB
const BTN_TL2: u16 = 0x138;   // L2 digital
const BTN_TR2: u16 = 0x139;   // R2 digital
const BTN_SELECT: u16 = 0x13a;
const BTN_START: u16 = 0x13b;
const BTN_MODE: u16 = 0x13c;
const BTN_THUMBL: u16 = 0x13d;
const BTN_THUMBR: u16 = 0x13e;
const BTN_DPAD_UP: u16 = 0x220;
const BTN_DPAD_DOWN: u16 = 0x221;
const BTN_DPAD_LEFT: u16 = 0x222;
const BTN_DPAD_RIGHT: u16 = 0x223;

// Linux force-feedback types & ioctls (sizeof(struct ff_effect) == 48 on x86_64)
const FF_RUMBLE: u16 = 0x50;
const FF_PERIODIC: u16 = 0x51;
const FF_CONSTANT: u16 = 0x52;
const FF_SPRING: u16 = 0x53;
const FF_FRICTION: u16 = 0x54;
const FF_DAMPER: u16 = 0x55;
const FF_INERTIA: u16 = 0x56;
const FF_RAMP: u16 = 0x57;
const FF_SINE: u16 = 0x5a;
const FF_GAIN: u16 = 0x60;

const EVIOCSFF: c_ulong = 0x4030_4580;
const EVIOCRMFF: c_ulong = 0x4004_4581;
const EVIOCGEFFECTS: c_ulong = 0x8004_4584;

const LIBEVDEV_READ_FLAG_NORMAL: c_uint = 2;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct InputEvent {
    pub tv_sec: i64,
    pub tv_usec: i64,
    pub type_: u16,
    pub code: u16,
    pub value: i32,
}

/// Exact 48-byte `struct ff_effect` on 64-bit Linux (`<linux/input.h>`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FfEffect {
    pub type_: u16,
    pub id: i16,
    pub direction: u16,
    pub trigger_button: u16,
    pub trigger_interval: u16,
    pub replay_length: u16,
    pub replay_delay: u16,
    pub _pad: u16,
    pub u: [u64; 4], // 8-byte aligned 32-byte union
}

impl FfEffect {
    pub fn rumble(id: i16, strong: u16, weak: u16, duration_ms: u16, delay_ms: u16) -> Self {
        let mut u = [0u64; 4];
        let mut b = [0u8; 8];
        b[0..2].copy_from_slice(&strong.to_le_bytes());
        b[2..4].copy_from_slice(&weak.to_le_bytes());
        u[0] = u64::from_le_bytes(b);
        FfEffect {
            type_: FF_RUMBLE,
            id,
            direction: 0,
            trigger_button: 0,
            trigger_interval: 0,
            replay_length: duration_ms,
            replay_delay: delay_ms,
            _pad: 0,
            u,
        }
    }

    pub fn constant(id: i16, level: i16, duration_ms: u16, delay_ms: u16) -> Self {
        let mut u = [0u64; 4];
        let mut b = [0u8; 8];
        b[0..2].copy_from_slice(&level.to_le_bytes());
        u[0] = u64::from_le_bytes(b);
        FfEffect {
            type_: FF_CONSTANT,
            id,
            direction: 0x4000,
            trigger_button: 0,
            trigger_interval: 0,
            replay_length: duration_ms,
            replay_delay: delay_ms,
            _pad: 0,
            u,
        }
    }
}

dyn_lib! { Evdev, ["libevdev.so.2", "libevdev.so"], {
    fn libevdev_new() -> *mut c_void;
    fn libevdev_new_from_fd(c_int, *mut *mut c_void) -> c_int;
    fn libevdev_free(*mut c_void);
    fn libevdev_get_fd(*mut c_void) -> c_int;
    fn libevdev_get_name(*mut c_void) -> *const c_char;
    fn libevdev_get_phys(*mut c_void) -> *const c_char;
    fn libevdev_get_uniq(*mut c_void) -> *const c_char;
    fn libevdev_get_id_vendor(*mut c_void) -> c_int;
    fn libevdev_get_id_product(*mut c_void) -> c_int;
    fn libevdev_get_id_bustype(*mut c_void) -> c_int;
    fn libevdev_has_event_type(*mut c_void, c_uint) -> c_int;
    fn libevdev_has_event_code(*mut c_void, c_uint, c_uint) -> c_int;
    fn libevdev_get_event_value(*mut c_void, c_uint, c_uint) -> c_int;
    fn libevdev_get_abs_minimum(*mut c_void, c_uint) -> c_int;
    fn libevdev_get_abs_maximum(*mut c_void, c_uint) -> c_int;
    fn libevdev_next_event(*mut c_void, c_uint, *mut InputEvent) -> c_int;
} }

/// Normalize an `EV_ABS` axis value into `[-1.0, 1.0]` (for sticks) or `[0.0, 1.0]` (for triggers).
pub fn normalize_axis(val: i32, min: i32, max: i32, zero_to_one: bool) -> f32 {
    if max <= min {
        return 0.0;
    }
    let t = ((val - min) as f32 / (max - min) as f32).clamp(0.0, 1.0);
    if zero_to_one {
        t
    } else {
        (t * 2.0 - 1.0).clamp(-1.0, 1.0)
    }
}

unsafe fn is_gamepad_evdev(e: &Evdev, dev: *mut c_void) -> bool {
    let has_abs = unsafe {
        (e.libevdev_has_event_type)(dev, EV_ABS as c_uint) != 0
            && ((e.libevdev_has_event_code)(dev, EV_ABS as c_uint, ABS_X as c_uint) != 0
                || (e.libevdev_has_event_code)(dev, EV_ABS as c_uint, ABS_HAT0X as c_uint) != 0)
    };
    let has_btn = unsafe {
        (e.libevdev_has_event_type)(dev, EV_KEY as c_uint) != 0
            && ((e.libevdev_has_event_code)(dev, EV_KEY as c_uint, BTN_SOUTH as c_uint) != 0
                || (e.libevdev_has_event_code)(dev, EV_KEY as c_uint, BTN_JOYSTICK as c_uint) != 0)
    };
    has_abs && has_btn
}

fn open_evdev_node(path: &str, want_write: bool) -> Option<(c_int, *mut c_void, bool)> {
    let e = Evdev::get()?;
    let c = super::dl::cs(path);
    let mut writable = false;
    let mut fd = -1;
    if want_write {
        fd = unsafe { open(c.as_ptr(), O_RDWR | O_NONBLOCK) };
        if fd >= 0 {
            writable = true;
        }
    }
    if fd < 0 {
        fd = unsafe { open(c.as_ptr(), O_RDONLY | O_NONBLOCK) };
    }
    if fd < 0 {
        return None;
    }
    let mut dev: *mut c_void = std::ptr::null_mut();
    if unsafe { (e.libevdev_new_from_fd)(fd, &mut dev) } < 0 || dev.is_null() {
        unsafe { close(fd) };
        return None;
    }
    Some((fd, dev, writable))
}

// ------------------------------------------------------------------ GameController inputs

#[derive(Default)]
struct ButtonState {
    value: f32,
    pressed: bool,
    val_handler: u64,
    press_handler: u64,
}
static BUTTONS: States<ButtonState> = States::new();

#[derive(Default)]
struct AxisState {
    value: f32,
    handler: u64,
}
static AXES: States<AxisState> = States::new();

#[derive(Default)]
struct DpadState {
    x_axis: u64,
    y_axis: u64,
    up: u64,
    down: u64,
    left: u64,
    right: u64,
    handler: u64,
}
static DPADS: States<DpadState> = States::new();

#[derive(Default)]
struct GamepadState {
    controller: u64, // weak
    dpad: u64,
    button_a: u64,
    button_b: u64,
    button_x: u64,
    button_y: u64,
    button_menu: u64,
    button_options: u64,
    button_home: u64,
    left_shoulder: u64,
    right_shoulder: u64,
    left_trigger: u64,
    right_trigger: u64,
    left_thumbstick: u64,
    right_thumbstick: u64,
    left_thumbstick_btn: u64,
    right_thumbstick_btn: u64,
    val_handler: u64,
}
static GAMEPADS: States<GamepadState> = States::new();

struct EvdevHandle {
    fd: c_int,
    dev: *mut c_void,
    writable: bool,
    has_rumble: bool,
}
unsafe impl Send for EvdevHandle {}

impl Drop for EvdevHandle {
    fn drop(&mut self) {
        if !self.dev.is_null() {
            if let Some(e) = Evdev::get() {
                unsafe { (e.libevdev_free)(self.dev) };
            }
        }
        if self.fd >= 0 {
            unsafe { close(self.fd) };
        }
    }
}

struct ControllerState {
    dev_node: String,
    vendor_name: String,
    category: String,
    vendor_id: i32,
    product_id: i32,
    uniq: String,
    player_index: i64,
    queue: u64,
    gamepad: u64,
    haptics: u64,
    battery: u64,
    ev: Arc<Mutex<EvdevHandle>>,
    abs_ranges: HashMap<u16, (i32, i32)>,
    stop: Arc<AtomicBool>,
}
static CONTROLLERS: Mutex<Option<HashMap<u64, Arc<Mutex<ControllerState>>>>> = Mutex::new(None);
static DISCOVERED_BY_NODE: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);
static MONITOR_BG: AtomicBool = AtomicBool::new(false);

fn make_button() -> u64 {
    ou::alloc_init("GCControllerButtonInput")
}

fn make_axis() -> u64 {
    ou::alloc_init("GCControllerAxisInput")
}

fn make_dpad() -> u64 {
    let d = ou::alloc_init("GCControllerDirectionPad");
    let st = DPADS.of(d);
    let mut g = ou::lock(&st);
    g.x_axis = make_axis();
    g.y_axis = make_axis();
    g.up = make_button();
    g.down = make_button();
    g.left = make_button();
    g.right = make_button();
    d
}

fn make_gamepad(controller: u64, vendor_id: i32, product_id: i32) -> (u64, &'static str) {
    let (cls_name, cat) = match (vendor_id, product_id) {
        (0x045e, _) => ("GCXboxGamepad", "Xbox One"),
        (0x054c, 0x0ce6 | 0x0df2) => ("GCDualSenseGamepad", "DualSense"),
        (0x054c, _) => ("GCDualShockGamepad", "DualShock 4"),
        _ => ("GCExtendedGamepad", "Generic"),
    };
    let gp = ou::alloc_init(cls_name);
    let st = GAMEPADS.of(gp);
    let mut g = ou::lock(&st);
    g.controller = controller;
    g.dpad = make_dpad();
    g.button_a = make_button();
    g.button_b = make_button();
    g.button_x = make_button();
    g.button_y = make_button();
    g.button_menu = make_button();
    g.button_options = make_button();
    g.button_home = make_button();
    g.left_shoulder = make_button();
    g.right_shoulder = make_button();
    g.left_trigger = make_button();
    g.right_trigger = make_button();
    g.left_thumbstick = make_dpad();
    g.right_thumbstick = make_dpad();
    g.left_thumbstick_btn = make_button();
    g.right_thumbstick_btn = make_button();
    (gp, cat)
}

fn update_button(btn: u64, val: f32, pressed: bool, queue: u64) {
    let Some(st) = BUTTONS.peek(btn) else { return };
    let (vh, ph, changed_p) = {
        let mut g = ou::lock(&st);
        let cp = g.pressed != pressed;
        g.value = val;
        g.pressed = pressed;
        (g.val_handler, g.press_handler, cp)
    };
    if vh != 0 || (changed_p && ph != 0) {
        ou::run_on(queue, move || {
            // Note: float arguments in blocks use XMM0 on x86_64; button ptr & pressed bool go in GPRs.
            if vh != 0 {
                call_button_block(vh, btn, val, pressed);
            }
            if changed_p && ph != 0 {
                call_button_block(ph, btn, val, pressed);
            }
        });
    }
}

fn call_button_block(block: u64, btn: u64, val: f32, pressed: bool) {
    if block == 0 {
        return;
    }
    let fp = unsafe { ((block as *const u8).add(16) as *const u64).read_unaligned() };
    if fp != 0 {
        let fp = crate::rosetta::bridge::ensure_host_callable(fp);
        let f: extern "C" fn(u64, u64, f32, u8) = unsafe { std::mem::transmute(fp) };
        f(block, btn, val, u8::from(pressed));
    }
}

fn update_dpad_axis(dpad: u64, is_x: bool, val: f32, queue: u64) {
    let Some(st) = DPADS.peek(dpad) else { return };
    let (ax, pos_btn, neg_btn, x_ax, y_ax, dh) = {
        let g = ou::lock(&st);
        if is_x {
            (g.x_axis, g.right, g.left, g.x_axis, g.y_axis, g.handler)
        } else {
            (g.y_axis, g.up, g.down, g.x_axis, g.y_axis, g.handler)
        }
    };
    if let Some(ast) = AXES.peek(ax) {
        ou::lock(&ast).value = val;
    }
    update_button(pos_btn, val.max(0.0), val > 0.25, queue);
    update_button(neg_btn, (-val).max(0.0), val < -0.25, queue);
    let xv = AXES.peek(x_ax).map(|a| ou::lock(&a).value).unwrap_or(0.0);
    let yv = AXES.peek(y_ax).map(|a| ou::lock(&a).value).unwrap_or(0.0);
    if dh != 0 {
        ou::run_on(queue, move || {
            let fp = unsafe { ((dh as *const u8).add(16) as *const u64).read_unaligned() };
            if fp != 0 {
                let f: extern "C" fn(u64, u64, f32, f32) = unsafe { std::mem::transmute(fp) };
                f(dh, dpad, xv, yv);
            }
        });
    }
}

fn process_evdev_event(cs: &ControllerState, ev: InputEvent) {
    let Some(gp_st) = GAMEPADS.peek(cs.gamepad) else { return };
    let gp = ou::lock(&gp_st);
    let (dpad, ls, rs, lt, rt) = (gp.dpad, gp.left_thumbstick, gp.right_thumbstick, gp.left_trigger, gp.right_trigger);
    let (ba, bb, bx, by, lb, rb, bm, bo, bh, lsb, rsb, gvh) = (
        gp.button_a,
        gp.button_b,
        gp.button_x,
        gp.button_y,
        gp.left_shoulder,
        gp.right_shoulder,
        gp.button_menu,
        gp.button_options,
        gp.button_home,
        gp.left_thumbstick_btn,
        gp.right_thumbstick_btn,
        gp.val_handler,
    );
    drop(gp);
    let q = cs.queue;
    let mut element = 0u64;
    match ev.type_ {
        EV_KEY => {
            let p = ev.value != 0;
            let v = if p { 1.0 } else { 0.0 };
            let btn = match ev.code {
                BTN_SOUTH => ba,
                BTN_EAST => bb,
                BTN_NORTH => bx,
                BTN_WEST => by,
                BTN_TL => lb,
                BTN_TR => rb,
                BTN_TL2 => lt,
                BTN_TR2 => rt,
                BTN_START => bm,
                BTN_SELECT => bo,
                BTN_MODE => bh,
                BTN_THUMBL => lsb,
                BTN_THUMBR => rsb,
                BTN_DPAD_UP => {
                    update_dpad_axis(dpad, false, if p { 1.0 } else { 0.0 }, q);
                    dpad
                }
                BTN_DPAD_DOWN => {
                    update_dpad_axis(dpad, false, if p { -1.0 } else { 0.0 }, q);
                    dpad
                }
                BTN_DPAD_LEFT => {
                    update_dpad_axis(dpad, true, if p { -1.0 } else { 0.0 }, q);
                    dpad
                }
                BTN_DPAD_RIGHT => {
                    update_dpad_axis(dpad, true, if p { 1.0 } else { 0.0 }, q);
                    dpad
                }
                _ => 0,
            };
            if btn != 0 && btn != dpad {
                update_button(btn, v, p, q);
            }
            element = btn;
        }
        EV_ABS => {
            let (min, max) = cs.abs_ranges.get(&ev.code).copied().unwrap_or((-32768, 32767));
            match ev.code {
                ABS_X => {
                    update_dpad_axis(ls, true, normalize_axis(ev.value, min, max, false), q);
                    element = ls;
                }
                ABS_Y => {
                    // Evdev Y is positive down; Mac thumbstick Y is positive up.
                    update_dpad_axis(ls, false, -normalize_axis(ev.value, min, max, false), q);
                    element = ls;
                }
                ABS_RX => {
                    update_dpad_axis(rs, true, normalize_axis(ev.value, min, max, false), q);
                    element = rs;
                }
                ABS_RY => {
                    update_dpad_axis(rs, false, -normalize_axis(ev.value, min, max, false), q);
                    element = rs;
                }
                ABS_Z => {
                    let v = normalize_axis(ev.value, min, max, true);
                    update_button(lt, v, v > 0.1, q);
                    element = lt;
                }
                ABS_RZ => {
                    let v = normalize_axis(ev.value, min, max, true);
                    update_button(rt, v, v > 0.1, q);
                    element = rt;
                }
                ABS_HAT0X => {
                    update_dpad_axis(dpad, true, (ev.value as f32).clamp(-1.0, 1.0), q);
                    element = dpad;
                }
                ABS_HAT0Y => {
                    update_dpad_axis(dpad, false, -(ev.value as f32).clamp(-1.0, 1.0), q);
                    element = dpad;
                }
                _ => {}
            }
        }
        _ => {}
    }
    if element != 0 && gvh != 0 {
        let gp_obj = cs.gamepad;
        ou::run_on(q, move || {
            ou::call_block(gvh, &[gp_obj, element]);
        });
    }
}

fn scan_controllers() -> Vec<u64> {
    let Some(e) = Evdev::get() else {
        return Vec::new();
    };
    let mut by_node = ou::lock(&DISCOVERED_BY_NODE);
    let map = by_node.get_or_insert_with(HashMap::new);
    let Ok(rd) = std::fs::read_dir("/dev/input") else {
        return map.values().copied().collect();
    };
    for ent in rd.flatten() {
        let fname = ent.file_name();
        let fname = fname.to_string_lossy();
        if !fname.starts_with("event") {
            continue;
        }
        let path = ent.path().to_string_lossy().into_owned();
        if map.contains_key(&path) {
            continue;
        }
        let Some((fd, dev, writable)) = open_evdev_node(&path, true) else {
            continue;
        };
        if !unsafe { is_gamepad_evdev(e, dev) } {
            unsafe {
                (e.libevdev_free)(dev);
                close(fd);
            }
            continue;
        }
        let name = unsafe { cstr((e.libevdev_get_name)(dev)) }.unwrap_or_else(|| "Gamepad".into());
        let uniq = unsafe { cstr((e.libevdev_get_uniq)(dev)) }.unwrap_or_default();
        let vid = unsafe { (e.libevdev_get_id_vendor)(dev) };
        let pid = unsafe { (e.libevdev_get_id_product)(dev) };
        let has_rumble = writable
            && unsafe {
                (e.libevdev_has_event_type)(dev, EV_FF as c_uint) != 0
                    && (e.libevdev_has_event_code)(dev, EV_FF as c_uint, FF_RUMBLE as c_uint) != 0
            };
        let mut abs_ranges = HashMap::new();
        for code in [ABS_X, ABS_Y, ABS_Z, ABS_RX, ABS_RY, ABS_RZ, ABS_HAT0X, ABS_HAT0Y] {
            if unsafe { (e.libevdev_has_event_code)(dev, EV_ABS as c_uint, code as c_uint) != 0 } {
                let min = unsafe { (e.libevdev_get_abs_minimum)(dev, code as c_uint) };
                let max = unsafe { (e.libevdev_get_abs_maximum)(dev, code as c_uint) };
                abs_ranges.insert(code, (min, max));
            }
        }
        let ctrl = ou::alloc_init("GCController");
        let (gp, cat) = make_gamepad(ctrl, vid, pid);
        let hap = ou::alloc_init("GCDeviceHaptics");
        let bat = ou::alloc_init("GCDeviceBattery");
        let ev_arc = Arc::new(Mutex::new(EvdevHandle { fd, dev, writable, has_rumble }));
        HAPTICS_DEV.of(hap);
        ou::lock(&HAPTICS_DEV.of(hap)).ev = Some(ev_arc.clone());
        ou::lock(&BATTERY_DEV.of(bat)).uniq = uniq.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let st = Arc::new(Mutex::new(ControllerState {
            dev_node: path.clone(),
            vendor_name: name,
            category: cat.to_string(),
            vendor_id: vid,
            product_id: pid,
            uniq,
            player_index: map.len() as i64,
            queue: 0,
            gamepad: gp,
            haptics: hap,
            battery: bat,
            ev: ev_arc.clone(),
            abs_ranges,
            stop: stop.clone(),
        }));
        ou::lock(&CONTROLLERS).get_or_insert_with(HashMap::new).insert(ctrl, st.clone());
        map.insert(path, ctrl);

        // Background event reader for this gamepad.
        std::thread::Builder::new()
            .name("obuntu-gc".into())
            .spawn(move || {
                crate::frameworks::tsd::ensure();
                let Some(e) = Evdev::get() else { return };
                loop {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let mut pending = Vec::new();
                    {
                        let g = ou::lock(&ev_arc);
                        let mut ie = InputEvent::default();
                        while unsafe { (e.libevdev_next_event)(g.dev, LIBEVDEV_READ_FLAG_NORMAL, &mut ie) } == 0 {
                            pending.push(ie);
                        }
                    }
                    if pending.is_empty() {
                        std::thread::sleep(std::time::Duration::from_millis(8));
                        continue;
                    }
                    let cs = ou::lock(&st);
                    for ie in pending {
                        process_evdev_event(&cs, ie);
                    }
                }
            })
            .ok();
    }
    map.values().copied().collect()
}

// ------------------------------------------------------------------ GCController ObjC methods

unsafe extern "C" fn gc_controllers(_cls: u64, _sel: u64) -> u64 {
    let list = scan_controllers();
    ou::ns_array(&list)
}
unsafe extern "C" fn gc_current(_cls: u64, _sel: u64) -> u64 {
    scan_controllers().first().copied().unwrap_or(0)
}
unsafe extern "C" fn gc_start_wireless(_cls: u64, _sel: u64, cb: u64) {
    let cb = ou::copy_block(cb);
    let _ = scan_controllers();
    if cb != 0 {
        ou::run_on(0, move || {
            ou::call_block(cb, &[]);
            ou::release_block(cb);
        });
    }
}
unsafe extern "C" fn gc_stop_wireless(_cls: u64, _sel: u64) {}
unsafe extern "C" fn gc_monitor_bg(_cls: u64, _sel: u64) -> u8 {
    u8::from(MONITOR_BG.load(Ordering::Relaxed))
}
unsafe extern "C" fn gc_set_monitor_bg(_cls: u64, _sel: u64, v: u8) {
    MONITOR_BG.store(v != 0, Ordering::Relaxed);
}

fn ctrl_state(this: u64) -> Option<Arc<Mutex<ControllerState>>> {
    ou::lock(&CONTROLLERS).as_ref().and_then(|m| m.get(&this).cloned())
}

unsafe extern "C" fn gc_vendor_name(this: u64, _sel: u64) -> u64 {
    ctrl_state(this).map(|s| ou::ns(&ou::lock(&s).vendor_name)).unwrap_or_else(|| ou::ns("Controller"))
}
unsafe extern "C" fn gc_category(this: u64, _sel: u64) -> u64 {
    ctrl_state(this).map(|s| ou::ns(&ou::lock(&s).category)).unwrap_or_else(|| ou::ns("Generic"))
}
unsafe extern "C" fn gc_attached(_this: u64, _sel: u64) -> u8 {
    0
}
unsafe extern "C" fn gc_player_idx(this: u64, _sel: u64) -> i64 {
    ctrl_state(this).map(|s| ou::lock(&s).player_index).unwrap_or(-1)
}
unsafe extern "C" fn gc_set_player_idx(this: u64, _sel: u64, idx: i64) {
    if let Some(s) = ctrl_state(this) {
        ou::lock(&s).player_index = idx;
    }
}
unsafe extern "C" fn gc_queue(this: u64, _sel: u64) -> u64 {
    ctrl_state(this).map(|s| ou::lock(&s).queue).unwrap_or(0)
}
unsafe extern "C" fn gc_set_queue(this: u64, _sel: u64, q: u64) {
    if let Some(s) = ctrl_state(this) {
        ou::lock(&s).queue = q;
    }
}
unsafe extern "C" fn gc_extended_gamepad(this: u64, _sel: u64) -> u64 {
    ctrl_state(this).map(|s| ou::lock(&s).gamepad).unwrap_or(0)
}
unsafe extern "C" fn gc_haptics(this: u64, _sel: u64) -> u64 {
    ctrl_state(this).map(|s| ou::lock(&s).haptics).unwrap_or(0)
}
unsafe extern "C" fn gc_battery(this: u64, _sel: u64) -> u64 {
    ctrl_state(this).map(|s| ou::lock(&s).battery).unwrap_or(0)
}

macro_rules! gp_getter {
    ($fn_name:ident, $field:ident) => {
        unsafe extern "C" fn $fn_name(this: u64, _sel: u64) -> u64 {
            ou::lock(&GAMEPADS.of(this)).$field
        }
    };
}
gp_getter!(gp_controller, controller);
gp_getter!(gp_dpad, dpad);
gp_getter!(gp_btn_a, button_a);
gp_getter!(gp_btn_b, button_b);
gp_getter!(gp_btn_x, button_x);
gp_getter!(gp_btn_y, button_y);
gp_getter!(gp_btn_menu, button_menu);
gp_getter!(gp_btn_opts, button_options);
gp_getter!(gp_btn_home, button_home);
gp_getter!(gp_l_shoulder, left_shoulder);
gp_getter!(gp_r_shoulder, right_shoulder);
gp_getter!(gp_l_trigger, left_trigger);
gp_getter!(gp_r_trigger, right_trigger);
gp_getter!(gp_l_stick, left_thumbstick);
gp_getter!(gp_r_stick, right_thumbstick);
gp_getter!(gp_l_stick_btn, left_thumbstick_btn);
gp_getter!(gp_r_stick_btn, right_thumbstick_btn);

unsafe extern "C" fn gp_set_val_handler(this: u64, _sel: u64, b: u64) {
    let st = GAMEPADS.of(this);
    let mut g = ou::lock(&st);
    ou::release_block(g.val_handler);
    g.val_handler = ou::copy_block(b);
}
unsafe extern "C" fn gp_val_handler(this: u64, _sel: u64) -> u64 {
    ou::lock(&GAMEPADS.of(this)).val_handler
}

unsafe extern "C" fn btn_value(this: u64, _sel: u64) -> f32 {
    ou::lock(&BUTTONS.of(this)).value
}
unsafe extern "C" fn btn_pressed(this: u64, _sel: u64) -> u8 {
    u8::from(ou::lock(&BUTTONS.of(this)).pressed)
}
unsafe extern "C" fn btn_set_val_h(this: u64, _sel: u64, b: u64) {
    let st = BUTTONS.of(this);
    let mut g = ou::lock(&st);
    ou::release_block(g.val_handler);
    g.val_handler = ou::copy_block(b);
}
unsafe extern "C" fn btn_set_press_h(this: u64, _sel: u64, b: u64) {
    let st = BUTTONS.of(this);
    let mut g = ou::lock(&st);
    ou::release_block(g.press_handler);
    g.press_handler = ou::copy_block(b);
}

unsafe extern "C" fn axis_value(this: u64, _sel: u64) -> f32 {
    ou::lock(&AXES.of(this)).value
}
unsafe extern "C" fn dpad_x(this: u64, _sel: u64) -> u64 {
    ou::lock(&DPADS.of(this)).x_axis
}
unsafe extern "C" fn dpad_y(this: u64, _sel: u64) -> u64 {
    ou::lock(&DPADS.of(this)).y_axis
}
unsafe extern "C" fn dpad_up(this: u64, _sel: u64) -> u64 {
    ou::lock(&DPADS.of(this)).up
}
unsafe extern "C" fn dpad_down(this: u64, _sel: u64) -> u64 {
    ou::lock(&DPADS.of(this)).down
}
unsafe extern "C" fn dpad_left(this: u64, _sel: u64) -> u64 {
    ou::lock(&DPADS.of(this)).left
}
unsafe extern "C" fn dpad_right(this: u64, _sel: u64) -> u64 {
    ou::lock(&DPADS.of(this)).right
}
unsafe extern "C" fn dpad_set_h(this: u64, _sel: u64, b: u64) {
    let st = DPADS.of(this);
    let mut g = ou::lock(&st);
    ou::release_block(g.handler);
    g.handler = ou::copy_block(b);
}

// ------------------------------------------------------------------ GCDeviceHaptics & GCDeviceBattery

#[derive(Default)]
struct HapticsDevState {
    ev: Option<Arc<Mutex<EvdevHandle>>>,
}
static HAPTICS_DEV: States<HapticsDevState> = States::new();

#[derive(Default)]
struct BatteryDevState {
    uniq: String,
}
static BATTERY_DEV: States<BatteryDevState> = States::new();

unsafe extern "C" fn gchap_supported_localities(_this: u64, _sel: u64) -> u64 {
    let c = ou::cls("NSSet");
    let arr = ou::ns_array(&[
        ou::ns("GCHapticsLocalityDefault"),
        ou::ns("GCHapticsLocalityLeftHandle"),
        ou::ns("GCHapticsLocalityRightHandle"),
    ]);
    ou::send(c, "setWithArray:", &[arr])
}

unsafe extern "C" fn gchap_create_engine(this: u64, _sel: u64, locality: u64) -> u64 {
    let ev = ou::lock(&HAPTICS_DEV.of(this)).ev.clone();
    let eng = ou::alloc_init("CHHapticEngine");
    {
        let est = ENGINES.of(eng);
        let mut g = ou::lock(&est);
        g.ev = ev;
        g.locality = ou::text(locality);
    }
    ou::autorelease(eng)
}

unsafe extern "C" fn gcbat_level(this: u64, _sel: u64) -> f32 {
    let uniq = ou::lock(&BATTERY_DEV.of(this)).uniq.to_ascii_lowercase();
    if let Ok(rd) = std::fs::read_dir("/sys/class/power_supply") {
        for ent in rd.flatten() {
            let p = ent.path();
            let name = ent.file_name().to_string_lossy().to_ascii_lowercase();
            if (!uniq.is_empty() && name.contains(&uniq)) || name.contains("controller") || name.contains("gamepad") || name.contains("ps-controller") {
                if let Ok(cap) = std::fs::read_to_string(p.join("capacity")) {
                    if let Ok(v) = cap.trim().parse::<f32>() {
                        return (v / 100.0).clamp(0.0, 1.0);
                    }
                }
            }
        }
    }
    1.0
}
unsafe extern "C" fn gcbat_state(_this: u64, _sel: u64) -> i64 {
    1 // GCDeviceBatteryStateDischarging
}

// ------------------------------------------------------------------ CoreHaptics over EVIOCSFF

#[derive(Default, Clone)]
struct ParamData {
    id: String,
    value: f32,
    rel_time: f64,
}
static PARAMS: States<ParamData> = States::new();

#[derive(Default, Clone)]
struct EventData {
    ty: String,
    rel_time: f64,
    duration: f64,
    intensity: f32,
    sharpness: f32,
    params: Vec<u64>,
}
static EVENTS: States<EventData> = States::new();

#[derive(Default, Clone)]
struct PatternData {
    events: Vec<EventData>,
}
static PATTERNS: States<PatternData> = States::new();

#[derive(Default)]
struct EngineData {
    ev: Option<Arc<Mutex<EvdevHandle>>>,
    locality: String,
    running: bool,
    uploaded_id: Option<i16>,
}
static ENGINES: States<EngineData> = States::new();

#[derive(Default)]
struct PlayerData {
    engine: u64,
    events: Vec<EventData>,
    dyn_intensity: f32,
}
static PLAYERS: States<PlayerData> = States::new();

fn find_any_rumble_evdev() -> Option<Arc<Mutex<EvdevHandle>>> {
    let _ = scan_controllers();
    if let Some(m) = ou::lock(&CONTROLLERS).as_ref() {
        for st in m.values() {
            let ev = ou::lock(st).ev.clone();
            if ou::lock(&ev).has_rumble {
                return Some(ev);
            }
        }
    }
    let e = Evdev::get()?;
    let rd = std::fs::read_dir("/dev/input").ok()?;
    for ent in rd.flatten() {
        if !ent.file_name().to_string_lossy().starts_with("event") {
            continue;
        }
        let path = ent.path().to_string_lossy().into_owned();
        let Some((fd, dev, writable)) = open_evdev_node(&path, true) else { continue };
        let has_rumble = writable
            && unsafe {
                (e.libevdev_has_event_type)(dev, EV_FF as c_uint) != 0
                    && (e.libevdev_has_event_code)(dev, EV_FF as c_uint, FF_RUMBLE as c_uint) != 0
            };
        if has_rumble {
            return Some(Arc::new(Mutex::new(EvdevHandle { fd, dev, writable, has_rumble })));
        }
        unsafe {
            (e.libevdev_free)(dev);
            close(fd);
        }
    }
    None
}

/// Convert CoreHaptics `(intensity 0..1, sharpness 0..1, locality)` to `(strong_motor, weak_motor)` `u16`.
pub fn haptics_to_rumble_motors(intensity: f32, sharpness: f32, locality: &str) -> (u16, u16) {
    let i = intensity.clamp(0.0, 1.0);
    let s = sharpness.clamp(0.0, 1.0);
    let mut strong = (i * (1.0 - 0.6 * s) * 65535.0).round().clamp(0.0, 65535.0) as u16;
    let mut weak = (i * (0.3 + 0.7 * s) * 65535.0).round().clamp(0.0, 65535.0) as u16;
    match locality {
        "GCHapticsLocalityLeftHandle" | "GCHapticsLocalityLeftTrigger" => weak = 0,
        "GCHapticsLocalityRightHandle" | "GCHapticsLocalityRightTrigger" => strong = 0,
        _ => {}
    }
    (strong, weak)
}

unsafe extern "C" fn ch_caps_hw(_cls: u64, _sel: u64) -> u64 {
    ou::new_inst("CHHapticHardwareCapabilities")
}
unsafe extern "C" fn ch_supports_haptics(_this: u64, _sel: u64) -> u8 {
    u8::from(find_any_rumble_evdev().is_some())
}
unsafe extern "C" fn ch_supports_audio(_this: u64, _sel: u64) -> u8 {
    0
}

unsafe extern "C" fn ch_eng_init_err(this: u64, _sel: u64, err: *mut u64) -> u64 {
    let ev = find_any_rumble_evdev();
    if ev.is_none() {
        ou::set_error(err, "com.apple.CoreHaptics", -4809, "No force-feedback / rumble evdev device available");
        ou::release(this);
        return 0;
    }
    ou::lock(&ENGINES.of(this)).ev = ev;
    this
}
unsafe extern "C" fn ch_eng_start_err(this: u64, _sel: u64, err: *mut u64) -> u8 {
    let st = ENGINES.of(this);
    let mut g = ou::lock(&st);
    if g.ev.is_none() {
        g.ev = find_any_rumble_evdev();
    }
    match &g.ev {
        Some(ev) if ou::lock(ev).has_rumble => {
            g.running = true;
            1
        }
        _ => {
            ou::set_error(err, "com.apple.CoreHaptics", -4809, "Haptic device does not support EV_FF rumble");
            0
        }
    }
}
unsafe extern "C" fn ch_eng_start_cb(this: u64, _sel: u64, cb: u64) {
    let mut err: u64 = 0;
    let ok = unsafe { ch_eng_start_err(this, 0, &mut err) };
    let cb = ou::copy_block(cb);
    if cb != 0 {
        ou::run_on(0, move || {
            ou::call_block(cb, &[if ok != 0 { 0 } else { err }]);
            ou::release_block(cb);
        });
    }
}
unsafe extern "C" fn ch_eng_stop_cb(this: u64, _sel: u64, cb: u64) {
    {
        let st = ENGINES.of(this);
        let mut g = ou::lock(&st);
        g.running = false;
        let old_id = g.uploaded_id.take();
        if let (Some(ev), Some(id)) = (&g.ev, old_id) {
            let fd = ou::lock(ev).fd;
            let stop_ev = InputEvent { tv_sec: 0, tv_usec: 0, type_: EV_FF, code: id as u16, value: 0 };
            unsafe {
                let _ = write(fd, &stop_ev as *const InputEvent as *const c_void, std::mem::size_of::<InputEvent>());
                let _ = ioctl(fd, EVIOCRMFF, id as c_int);
            }
        }
    }
    let cb = ou::copy_block(cb);
    if cb != 0 {
        ou::run_on(0, move || {
            ou::call_block(cb, &[0]);
            ou::release_block(cb);
        });
    }
}
unsafe extern "C" fn ch_eng_create_player(this: u64, _sel: u64, pat: u64, err: *mut u64) -> u64 {
    let Some(pst) = PATTERNS.peek(pat) else {
        ou::set_error(err, "com.apple.CoreHaptics", -4820, "Invalid CHHapticPattern");
        return 0;
    };
    let evs = ou::lock(&pst).events.clone();
    let pl = ou::new_inst("CHHapticPatternPlayer");
    let st = PLAYERS.of(pl);
    let mut g = ou::lock(&st);
    g.engine = ou::retain(this);
    g.events = evs;
    g.dyn_intensity = 1.0;
    pl
}

unsafe extern "C" fn ch_player_start(this: u64, _sel: u64, _time: f64, err: *mut u64) -> u8 {
    let Some(pst) = PLAYERS.peek(this) else { return 0 };
    let (eng, events, dyn_i) = {
        let g = ou::lock(&pst);
        (g.engine, g.events.clone(), g.dyn_intensity)
    };
    let Some(est) = ENGINES.peek(eng) else { return 0 };
    let mut eg = ou::lock(&est);
    let Some(ev_arc) = eg.ev.clone() else {
        ou::set_error(err, "com.apple.CoreHaptics", -4809, "No haptic device");
        return 0;
    };
    let first = events.first().cloned().unwrap_or(EventData {
        ty: "CHHapticEventTypeHapticTransient".into(),
        rel_time: 0.0,
        duration: 0.05,
        intensity: 1.0,
        sharpness: 0.5,
        params: Vec::new(),
    });
    let dur_ms = if first.duration.is_infinite() || first.duration > 30.0 {
        30_000u16
    } else if first.duration <= 0.0 {
        45u16
    } else {
        (first.duration * 1000.0).round().clamp(10.0, 30_000.0) as u16
    };
    let delay_ms = (first.rel_time.max(0.0) * 1000.0).round().min(10_000.0) as u16;
    let (strong, weak) = haptics_to_rumble_motors(first.intensity * dyn_i, first.sharpness, &eg.locality);
    let mut ff = FfEffect::rumble(eg.uploaded_id.unwrap_or(-1), strong, weak, dur_ms, delay_ms);
    let fd = ou::lock(&ev_arc).fd;
    if unsafe { ioctl(fd, EVIOCSFF, &mut ff as *mut FfEffect) } < 0 {
        ou::set_error(err, "com.apple.CoreHaptics", -4804, "EVIOCSFF upload failed");
        return 0;
    }
    eg.uploaded_id = Some(ff.id);
    let play_ev = InputEvent { tv_sec: 0, tv_usec: 0, type_: EV_FF, code: ff.id as u16, value: 1 };
    let wr = unsafe { write(fd, &play_ev as *const InputEvent as *const c_void, std::mem::size_of::<InputEvent>()) };
    u8::from(wr == std::mem::size_of::<InputEvent>() as isize)
}

unsafe extern "C" fn ch_player_stop(this: u64, _sel: u64, _time: f64, _err: *mut u64) -> u8 {
    let Some(pst) = PLAYERS.peek(this) else { return 0 };
    let eng = ou::lock(&pst).engine;
    let Some(est) = ENGINES.peek(eng) else { return 0 };
    let eg = ou::lock(&est);
    if let (Some(ev), Some(id)) = (&eg.ev, eg.uploaded_id) {
        let fd = ou::lock(ev).fd;
        let stop_ev = InputEvent { tv_sec: 0, tv_usec: 0, type_: EV_FF, code: id as u16, value: 0 };
        let _ = unsafe { write(fd, &stop_ev as *const InputEvent as *const c_void, std::mem::size_of::<InputEvent>()) };
    }
    1
}

unsafe extern "C" fn ch_player_send_params(this: u64, _sel: u64, params: u64, _time: f64, _err: *mut u64) -> u8 {
    let Some(pst) = PLAYERS.peek(this) else { return 0 };
    for p in ou::array_items(params) {
        if let Some(pd) = PARAMS.peek(p) {
            let g = ou::lock(&pd);
            if g.id.contains("Intensity") {
                ou::lock(&pst).dyn_intensity = g.value.clamp(0.0, 2.0);
            }
        }
    }
    1
}

unsafe extern "C" fn ch_param_init(this: u64, _sel: u64, id: u64, val: f32) -> u64 {
    let st = PARAMS.of(this);
    let mut g = ou::lock(&st);
    g.id = ou::text(id);
    g.value = val;
    this
}
unsafe extern "C" fn ch_dyn_param_init(this: u64, _sel: u64, id: u64, val: f32, time: f64) -> u64 {
    let st = PARAMS.of(this);
    let mut g = ou::lock(&st);
    g.id = ou::text(id);
    g.value = val;
    g.rel_time = time;
    this
}
unsafe extern "C" fn ch_param_id(this: u64, _sel: u64) -> u64 {
    ou::ns(&ou::lock(&PARAMS.of(this)).id)
}
unsafe extern "C" fn ch_param_val(this: u64, _sel: u64) -> f32 {
    ou::lock(&PARAMS.of(this)).value
}
unsafe extern "C" fn ch_param_set_val(this: u64, _sel: u64, v: f32) {
    ou::lock(&PARAMS.of(this)).value = v;
}
unsafe extern "C" fn ch_param_time(this: u64, _sel: u64) -> f64 {
    ou::lock(&PARAMS.of(this)).rel_time
}

unsafe extern "C" fn ch_event_init(this: u64, _sel: u64, ty: u64, params: u64, time: f64) -> u64 {
    unsafe { ch_event_init_dur(this, 0, ty, params, time, 0.0) }
}
unsafe extern "C" fn ch_event_init_dur(this: u64, _sel: u64, ty: u64, params: u64, time: f64, dur: f64) -> u64 {
    let mut intensity = 1.0f32;
    let mut sharpness = 0.5f32;
    let mut plist = Vec::new();
    for p in ou::array_items(params) {
        plist.push(ou::retain(p));
        if let Some(pd) = PARAMS.peek(p) {
            let g = ou::lock(&pd);
            if g.id.contains("Intensity") {
                intensity = g.value;
            } else if g.id.contains("Sharpness") {
                sharpness = g.value;
            }
        }
    }
    let st = EVENTS.of(this);
    let mut g = ou::lock(&st);
    g.ty = ou::text(ty);
    g.rel_time = time;
    g.duration = dur;
    g.intensity = intensity;
    g.sharpness = sharpness;
    g.params = plist;
    this
}
unsafe extern "C" fn ch_event_type(this: u64, _sel: u64) -> u64 {
    ou::ns(&ou::lock(&EVENTS.of(this)).ty)
}
unsafe extern "C" fn ch_event_time(this: u64, _sel: u64) -> f64 {
    ou::lock(&EVENTS.of(this)).rel_time
}
unsafe extern "C" fn ch_event_dur(this: u64, _sel: u64) -> f64 {
    ou::lock(&EVENTS.of(this)).duration
}

unsafe extern "C" fn ch_pattern_init(this: u64, _sel: u64, events: u64, _params: u64, _err: *mut u64) -> u64 {
    let mut evs = Vec::new();
    for e in ou::array_items(events) {
        if let Some(ed) = EVENTS.peek(e) {
            evs.push(ou::lock(&ed).clone());
        }
    }
    ou::lock(&PATTERNS.of(this)).events = evs;
    this
}
unsafe extern "C" fn ch_pattern_dur(this: u64, _sel: u64) -> f64 {
    ou::lock(&PATTERNS.of(this))
        .events
        .iter()
        .map(|e| e.rel_time + if e.duration.is_finite() { e.duration.max(0.0) } else { 0.0 })
        .fold(0.0, f64::max)
}

// ------------------------------------------------------------------ ForceFeedback.framework C API

const FF_OK: i32 = 0;
const FFERR_INVALIDPARAM: i32 = 0x8007_0057u32 as i32;
const FFERR_NOINTERFACE: i32 = 0x8000_4002u32 as i32;
const FFERR_DEVICEFULL: i32 = 0x8004_0201u32 as i32;

#[repr(C)]
pub struct FfCapabilities {
    pub ff_spec_ver: u32,
    pub supported_effects: u32,
    pub emulated_effects: u32,
    pub sub_type: u32,
    pub num_ff_axes: u32,
    pub ff_axes: [u8; 32],
    pub storage_capacity: u32,
    pub playback_capacity: u32,
    pub firmware_ver: [u32; 2],
    pub hardware_ver: [u32; 2],
    pub driver_ver: [u32; 2],
}

#[repr(C)]
pub struct MacFfEffect {
    pub dw_size: u32,
    pub dw_flags: u32,
    pub dw_duration: u32, // microseconds
    pub dw_sample_period: u32,
    pub dw_gain: u32, // 0..10000
    pub dw_trigger_button: u32,
    pub dw_trigger_repeat_interval: u32,
    pub c_axes: u32,
    pub rgdw_axes: *const u32,
    pub rgl_direction: *const i32,
    pub lp_envelope: *const c_void,
    pub cb_type_specific_params: u32,
    pub lpv_type_specific_params: *const c_void,
    pub dw_start_delay: u32, // microseconds
}

struct FfDevEntry {
    ev: Arc<Mutex<EvdevHandle>>,
    effects: Vec<usize>,
}
struct FfEffEntry {
    dev_id: usize,
    ev: Arc<Mutex<EvdevHandle>>,
    kernel_id: i16,
}

static NEXT_FF_ID: AtomicUsize = AtomicUsize::new(1);

fn ff_devs() -> &'static Mutex<HashMap<usize, FfDevEntry>> {
    static D: OnceLock<Mutex<HashMap<usize, FfDevEntry>>> = OnceLock::new();
    D.get_or_init(|| Mutex::new(HashMap::new()))
}
fn ff_effs() -> &'static Mutex<HashMap<usize, FfEffEntry>> {
    static E: OnceLock<Mutex<HashMap<usize, FfEffEntry>>> = OnceLock::new();
    E.get_or_init(|| Mutex::new(HashMap::new()))
}

extern "C" fn ff_is_force_feedback(_service: u32) -> i32 {
    if find_any_rumble_evdev().is_some() {
        FF_OK
    } else {
        FFERR_NOINTERFACE
    }
}

extern "C" fn ff_create_device(_service: u32, out: *mut usize) -> i32 {
    if out.is_null() {
        return FFERR_INVALIDPARAM;
    }
    unsafe { *out = 0 };
    let Some(ev) = find_any_rumble_evdev() else {
        return FFERR_NOINTERFACE;
    };
    let id = NEXT_FF_ID.fetch_add(1, Ordering::Relaxed);
    ou::lock(ff_devs()).insert(id, FfDevEntry { ev, effects: Vec::new() });
    unsafe { *out = id };
    FF_OK
}

extern "C" fn ff_release_device(dev_id: usize) -> i32 {
    let Some(entry) = ou::lock(ff_devs()).remove(&dev_id) else {
        return FFERR_INVALIDPARAM;
    };
    let fd = ou::lock(&entry.ev).fd;
    let mut effs = ou::lock(ff_effs());
    for eid in entry.effects {
        if let Some(ef) = effs.remove(&eid) {
            unsafe {
                let _ = ioctl(fd, EVIOCRMFF, ef.kernel_id as c_int);
            }
        }
    }
    FF_OK
}

extern "C" fn ff_device_get_capabilities(dev_id: usize, caps: *mut FfCapabilities) -> i32 {
    if caps.is_null() {
        return FFERR_INVALIDPARAM;
    }
    let devs = ou::lock(ff_devs());
    let Some(entry) = devs.get(&dev_id) else {
        return FFERR_INVALIDPARAM;
    };
    let Some(e) = Evdev::get() else {
        return FFERR_NOINTERFACE;
    };
    let g = ou::lock(&entry.ev);
    let mut sup = 0u32;
    unsafe {
        if (e.libevdev_has_event_code)(g.dev, EV_FF as c_uint, FF_CONSTANT as c_uint) != 0 {
            sup |= 1 << 0; // FFCAP_ET_CONSTANTFORCE
        }
        if (e.libevdev_has_event_code)(g.dev, EV_FF as c_uint, FF_RAMP as c_uint) != 0 {
            sup |= 1 << 1; // FFCAP_ET_RAMPFORCE
        }
        if (e.libevdev_has_event_code)(g.dev, EV_FF as c_uint, FF_PERIODIC as c_uint) != 0
            || (e.libevdev_has_event_code)(g.dev, EV_FF as c_uint, FF_RUMBLE as c_uint) != 0
        {
            sup |= (1 << 2) | (1 << 3); // square/sine
        }
        if (e.libevdev_has_event_code)(g.dev, EV_FF as c_uint, FF_SPRING as c_uint) != 0 {
            sup |= 1 << 7;
        }
        if (e.libevdev_has_event_code)(g.dev, EV_FF as c_uint, FF_DAMPER as c_uint) != 0 {
            sup |= 1 << 8;
        }
    }
    let mut max_eff: c_int = 16;
    unsafe {
        let _ = ioctl(g.fd, EVIOCGEFFECTS, &mut max_eff as *mut c_int);
    }
    let mut out: FfCapabilities = unsafe { std::mem::zeroed() };
    out.ff_spec_ver = 1;
    out.supported_effects = sup;
    out.sub_type = 1; // Kinesthetic / Rumble
    out.num_ff_axes = 2;
    out.ff_axes[0] = 0;
    out.ff_axes[1] = 1;
    out.storage_capacity = max_eff.max(1) as u32;
    out.playback_capacity = max_eff.max(1) as u32;
    unsafe { *caps = out };
    FF_OK
}

fn build_linux_ff_from_mac(id: i16, params: &MacFfEffect) -> FfEffect {
    let dur_ms = if params.dw_duration == u32::MAX || params.dw_duration > 30_000_000 {
        30_000u16
    } else {
        ((params.dw_duration / 1000).max(10)) as u16
    };
    let delay_ms = ((params.dw_start_delay / 1000).min(30_000)) as u16;
    let gain = (params.dw_gain.min(10_000) as f32) / 10_000.0;
    let mag = (gain * 65535.0).round().clamp(0.0, 65535.0) as u16;
    FfEffect::rumble(id, mag, mag, dur_ms, delay_ms)
}

extern "C" fn ff_device_create_effect(dev_id: usize, _uuid: usize, params: *const MacFfEffect, out: *mut usize) -> i32 {
    if params.is_null() || out.is_null() {
        return FFERR_INVALIDPARAM;
    }
    unsafe { *out = 0 };
    let ev = {
        let devs = ou::lock(ff_devs());
        let Some(d) = devs.get(&dev_id) else { return FFERR_INVALIDPARAM };
        d.ev.clone()
    };
    let mut ff = build_linux_ff_from_mac(-1, unsafe { &*params });
    let fd = ou::lock(&ev).fd;
    if unsafe { ioctl(fd, EVIOCSFF, &mut ff as *mut FfEffect) } < 0 {
        return FFERR_DEVICEFULL;
    }
    let eid = NEXT_FF_ID.fetch_add(1, Ordering::Relaxed);
    if let Some(d) = ou::lock(ff_devs()).get_mut(&dev_id) {
        d.effects.push(eid);
    }
    ou::lock(ff_effs()).insert(eid, FfEffEntry { dev_id, ev, kernel_id: ff.id });
    unsafe { *out = eid };
    FF_OK
}

extern "C" fn ff_device_release_effect(dev_id: usize, eff_id: usize) -> i32 {
    let Some(ef) = ou::lock(ff_effs()).remove(&eff_id) else {
        return FFERR_INVALIDPARAM;
    };
    if let Some(d) = ou::lock(ff_devs()).get_mut(&dev_id) {
        d.effects.retain(|x| *x != eff_id);
    }
    let fd = ou::lock(&ef.ev).fd;
    unsafe {
        let _ = ioctl(fd, EVIOCRMFF, ef.kernel_id as c_int);
    }
    FF_OK
}

extern "C" fn ff_effect_start(eff_id: usize, iterations: u32, _flags: u32) -> i32 {
    let effs = ou::lock(ff_effs());
    let Some(ef) = effs.get(&eff_id) else {
        return FFERR_INVALIDPARAM;
    };
    let fd = ou::lock(&ef.ev).fd;
    let ev = InputEvent {
        tv_sec: 0,
        tv_usec: 0,
        type_: EV_FF,
        code: ef.kernel_id as u16,
        value: iterations.clamp(1, i32::MAX as u32) as i32,
    };
    let wr = unsafe { write(fd, &ev as *const InputEvent as *const c_void, std::mem::size_of::<InputEvent>()) };
    if wr == std::mem::size_of::<InputEvent>() as isize { FF_OK } else { FFERR_DEVICEFULL }
}

extern "C" fn ff_effect_stop(eff_id: usize) -> i32 {
    let effs = ou::lock(ff_effs());
    let Some(ef) = effs.get(&eff_id) else {
        return FFERR_INVALIDPARAM;
    };
    let fd = ou::lock(&ef.ev).fd;
    let ev = InputEvent { tv_sec: 0, tv_usec: 0, type_: EV_FF, code: ef.kernel_id as u16, value: 0 };
    let _ = unsafe { write(fd, &ev as *const InputEvent as *const c_void, std::mem::size_of::<InputEvent>()) };
    FF_OK
}

extern "C" fn ff_effect_set_parameters(eff_id: usize, params: *const MacFfEffect, _flags: u32) -> i32 {
    if params.is_null() {
        return FFERR_INVALIDPARAM;
    }
    let effs = ou::lock(ff_effs());
    let Some(ef) = effs.get(&eff_id) else {
        return FFERR_INVALIDPARAM;
    };
    let mut ff = build_linux_ff_from_mac(ef.kernel_id, unsafe { &*params });
    let fd = ou::lock(&ef.ev).fd;
    if unsafe { ioctl(fd, EVIOCSFF, &mut ff as *mut FfEffect) } < 0 {
        return FFERR_DEVICEFULL;
    }
    FF_OK
}

// ------------------------------------------------------------------ Registration & symbol lookup

fn const_f32(v: f32) -> u64 {
    let cell: &'static mut [f32; 2] = Box::leak(Box::new([v, 0.0]));
    cell.as_mut_ptr() as u64
}

pub fn register() {
    ou::def_class(
        "GCControllerElement",
        "NSObject",
        &[],
    );
    ou::def_class(
        "GCControllerButtonInput",
        "GCControllerElement",
        &[
            ("value", btn_value as *const (), "f@:", false),
            ("isPressed", btn_pressed as *const (), "c@:", false),
            ("isTouched", btn_pressed as *const (), "c@:", false),
            ("setValueChangedHandler:", btn_set_val_h as *const (), "v@:@?", false),
            ("setPressedChangedHandler:", btn_set_press_h as *const (), "v@:@?", false),
        ],
    );
    ou::def_class(
        "GCControllerAxisInput",
        "GCControllerElement",
        &[("value", axis_value as *const (), "f@:", false)],
    );
    ou::def_class(
        "GCControllerDirectionPad",
        "GCControllerElement",
        &[
            ("xAxis", dpad_x as *const (), "@@:", false),
            ("yAxis", dpad_y as *const (), "@@:", false),
            ("up", dpad_up as *const (), "@@:", false),
            ("down", dpad_down as *const (), "@@:", false),
            ("left", dpad_left as *const (), "@@:", false),
            ("right", dpad_right as *const (), "@@:", false),
            ("setValueChangedHandler:", dpad_set_h as *const (), "v@:@?", false),
        ],
    );
    ou::def_class("GCPhysicalInputProfile", "NSObject", &[]);
    ou::def_class(
        "GCExtendedGamepad",
        "GCPhysicalInputProfile",
        &[
            ("controller", gp_controller as *const (), "@@:", false),
            ("dpad", gp_dpad as *const (), "@@:", false),
            ("buttonA", gp_btn_a as *const (), "@@:", false),
            ("buttonB", gp_btn_b as *const (), "@@:", false),
            ("buttonX", gp_btn_x as *const (), "@@:", false),
            ("buttonY", gp_btn_y as *const (), "@@:", false),
            ("buttonMenu", gp_btn_menu as *const (), "@@:", false),
            ("buttonOptions", gp_btn_opts as *const (), "@@:", false),
            ("buttonHome", gp_btn_home as *const (), "@@:", false),
            ("leftShoulder", gp_l_shoulder as *const (), "@@:", false),
            ("rightShoulder", gp_r_shoulder as *const (), "@@:", false),
            ("leftTrigger", gp_l_trigger as *const (), "@@:", false),
            ("rightTrigger", gp_r_trigger as *const (), "@@:", false),
            ("leftThumbstick", gp_l_stick as *const (), "@@:", false),
            ("rightThumbstick", gp_r_stick as *const (), "@@:", false),
            ("leftThumbstickButton", gp_l_stick_btn as *const (), "@@:", false),
            ("rightThumbstickButton", gp_r_stick_btn as *const (), "@@:", false),
            ("valueChangedHandler", gp_val_handler as *const (), "@?@:", false),
            ("setValueChangedHandler:", gp_set_val_handler as *const (), "v@:@?", false),
        ],
    );
    ou::def_class("GCXboxGamepad", "GCExtendedGamepad", &[]);
    ou::def_class("GCDualShockGamepad", "GCExtendedGamepad", &[]);
    ou::def_class("GCDualSenseGamepad", "GCExtendedGamepad", &[]);

    ou::def_class(
        "GCDeviceHaptics",
        "NSObject",
        &[
            ("supportedLocalities", gchap_supported_localities as *const (), "@@:", false),
            ("createEngineWithLocality:", gchap_create_engine as *const (), "@@:@", false),
        ],
    );
    ou::def_class(
        "GCDeviceBattery",
        "NSObject",
        &[
            ("batteryLevel", gcbat_level as *const (), "f@:", false),
            ("batteryState", gcbat_state as *const (), "q@:", false),
        ],
    );
    ou::def_class(
        "GCController",
        "NSObject",
        &[
            ("controllers", gc_controllers as *const (), "@@:", true),
            ("current", gc_current as *const (), "@@:", true),
            ("startWirelessControllerDiscoveryWithCompletionHandler:", gc_start_wireless as *const (), "v@:@?", true),
            ("stopWirelessControllerDiscovery", gc_stop_wireless as *const (), "v@:", true),
            ("shouldMonitorBackgroundEvents", gc_monitor_bg as *const (), "c@:", true),
            ("setShouldMonitorBackgroundEvents:", gc_set_monitor_bg as *const (), "v@:c", true),
            ("vendorName", gc_vendor_name as *const (), "@@:", false),
            ("productCategory", gc_category as *const (), "@@:", false),
            ("isAttachedToDevice", gc_attached as *const (), "c@:", false),
            ("playerIndex", gc_player_idx as *const (), "q@:", false),
            ("setPlayerIndex:", gc_set_player_idx as *const (), "v@:q", false),
            ("handlerQueue", gc_queue as *const (), "@@:", false),
            ("setHandlerQueue:", gc_set_queue as *const (), "v@:@", false),
            ("extendedGamepad", gc_extended_gamepad as *const (), "@@:", false),
            ("physicalInputProfile", gc_extended_gamepad as *const (), "@@:", false),
            ("haptics", gc_haptics as *const (), "@@:", false),
            ("battery", gc_battery as *const (), "@@:", false),
        ],
    );

    // CoreHaptics
    ou::def_class(
        "CHHapticHardwareCapabilities",
        "NSObject",
        &[
            ("supportsHaptics", ch_supports_haptics as *const (), "c@:", false),
            ("supportsAudio", ch_supports_audio as *const (), "c@:", false),
        ],
    );
    ou::def_class(
        "CHHapticEngine",
        "NSObject",
        &[
            ("capabilitiesForHardware", ch_caps_hw as *const (), "@@:", true),
            ("initAndReturnError:", ch_eng_init_err as *const (), "@@:^@", false),
            ("startAndReturnError:", ch_eng_start_err as *const (), "c@:^@", false),
            ("startWithCompletionHandler:", ch_eng_start_cb as *const (), "v@:@?", false),
            ("stopWithCompletionHandler:", ch_eng_stop_cb as *const (), "v@:@?", false),
            ("createPlayerWithPattern:error:", ch_eng_create_player as *const (), "@@:@^@", false),
            ("createAdvancedPlayerWithPattern:error:", ch_eng_create_player as *const (), "@@:@^@", false),
        ],
    );
    ou::def_class(
        "CHHapticPatternPlayer",
        "NSObject",
        &[
            ("startAtTime:error:", ch_player_start as *const (), "c@:d^@", false),
            ("stopAtTime:error:", ch_player_stop as *const (), "c@:d^@", false),
            ("sendParameters:atTime:error:", ch_player_send_params as *const (), "c@:@d^@", false),
            ("cancelAndReturnError:", ch_player_stop as *const (), "c@:^@", false),
        ],
    );
    ou::def_class(
        "CHHapticEventParameter",
        "NSObject",
        &[
            ("initWithParameterID:value:", ch_param_init as *const (), "@@:@f", false),
            ("parameterID", ch_param_id as *const (), "@@:", false),
            ("value", ch_param_val as *const (), "f@:", false),
            ("setValue:", ch_param_set_val as *const (), "v@:f", false),
        ],
    );
    ou::def_class(
        "CHHapticDynamicParameter",
        "NSObject",
        &[
            ("initWithParameterID:value:relativeTime:", ch_dyn_param_init as *const (), "@@:@fd", false),
            ("parameterID", ch_param_id as *const (), "@@:", false),
            ("value", ch_param_val as *const (), "f@:", false),
            ("setValue:", ch_param_set_val as *const (), "v@:f", false),
            ("relativeTime", ch_param_time as *const (), "d@:", false),
        ],
    );
    ou::def_class(
        "CHHapticEvent",
        "NSObject",
        &[
            ("initWithEventType:parameters:relativeTime:", ch_event_init as *const (), "@@:@@d", false),
            ("initWithEventType:parameters:relativeTime:duration:", ch_event_init_dur as *const (), "@@:@@dd", false),
            ("type", ch_event_type as *const (), "@@:", false),
            ("relativeTime", ch_event_time as *const (), "d@:", false),
            ("duration", ch_event_dur as *const (), "d@:", false),
        ],
    );
    ou::def_class(
        "CHHapticPattern",
        "NSObject",
        &[
            ("initWithEvents:parameters:error:", ch_pattern_init as *const (), "@@:@@^@", false),
            ("initWithEvents:parameterCurves:error:", ch_pattern_init as *const (), "@@:@@^@", false),
            ("duration", ch_pattern_dur as *const (), "d@:", false),
        ],
    );
}

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    if n == "GCHapticDurationInfinite" {
        static INF: OnceLock<u64> = OnceLock::new();
        return Some(*INF.get_or_init(|| const_f32(f32::INFINITY)));
    }
    let konst = match n {
        "GCControllerDidConnectNotification"
        | "GCControllerDidDisconnectNotification"
        | "GCControllerDidBecomeCurrentNotification"
        | "GCControllerDidStopBeingCurrentNotification"
        | "GCHapticsLocalityDefault"
        | "GCHapticsLocalityAll"
        | "GCHapticsLocalityHandles"
        | "GCHapticsLocalityLeftHandle"
        | "GCHapticsLocalityRightHandle"
        | "GCHapticsLocalityTriggers"
        | "GCHapticsLocalityLeftTrigger"
        | "GCHapticsLocalityRightTrigger"
        | "CHHapticEventTypeHapticTransient"
        | "CHHapticEventTypeHapticContinuous"
        | "CHHapticEventParameterIDHapticIntensity"
        | "CHHapticEventParameterIDHapticSharpness"
        | "CHHapticEventParameterIDAttackTime"
        | "CHHapticEventParameterIDDecayTime"
        | "CHHapticEventParameterIDReleaseTime"
        | "CHHapticDynamicParameterIDHapticIntensityControl"
        | "CHHapticDynamicParameterIDHapticSharpnessControl" => n,
        _ => "",
    };
    if !konst.is_empty() {
        return Some(constant_str(konst));
    }
    let p: *const () = match n {
        "FFIsForceFeedback" => ff_is_force_feedback as *const (),
        "FFCreateDevice" => ff_create_device as *const (),
        "FFReleaseDevice" => ff_release_device as *const (),
        "FFDeviceGetForceFeedbackCapabilities" => ff_device_get_capabilities as *const (),
        "FFDeviceCreateEffect" => ff_device_create_effect as *const (),
        "FFDeviceReleaseEffect" => ff_device_release_effect as *const (),
        "FFEffectStart" => ff_effect_start as *const (),
        "FFEffectStop" => ff_effect_stop as *const (),
        "FFEffectSetParameters" => ff_effect_set_parameters as *const (),
        _ => return None,
    };
    Some(p as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ff_effect_layout_and_evdev_axis_and_haptic_mapping() {
        assert_eq!(std::mem::size_of::<InputEvent>(), 24);
        assert_eq!(std::mem::size_of::<FfEffect>(), 48);
        assert_eq!(EVIOCSFF, 0x4030_4580);

        let ff = FfEffect::rumble(-1, 0x8000, 0x4000, 250, 10);
        assert_eq!(ff.type_, FF_RUMBLE);
        assert_eq!(ff.id, -1);
        assert_eq!(ff.replay_length, 250);
        assert_eq!(ff.u[0] & 0xffff, 0x8000);
        assert_eq!((ff.u[0] >> 16) & 0xffff, 0x4000);

        assert!((normalize_axis(0, -32768, 32767, false)).abs() < 0.001);
        assert_eq!(normalize_axis(255, 0, 255, true), 1.0);
        assert_eq!(normalize_axis(-32768, -32768, 32767, false), -1.0);

        let (s_left, w_left) = haptics_to_rumble_motors(1.0, 0.0, "GCHapticsLocalityLeftHandle");
        assert_eq!(s_left, 65535);
        assert_eq!(w_left, 0);
        let (s_right, w_right) = haptics_to_rumble_motors(1.0, 1.0, "GCHapticsLocalityRightHandle");
        assert_eq!(s_right, 0);
        assert_eq!(w_right, 65535);
    }

    #[test]
    fn libevdev_loads_and_gamecontroller_and_corehaptics_enumerate_cleanly() {
        crate::frameworks::foundation::ensure();
        register();

        if let Some(e) = Evdev::get() {
            let dev = unsafe { (e.libevdev_new)() };
            assert!(!dev.is_null());
            assert!(!unsafe { is_gamepad_evdev(e, dev) });
            unsafe { (e.libevdev_free)(dev) };
        } else {
            eprintln!("libevdev.so.2 not present; skipped live libevdev allocation check");
        }

        let gc = ou::cls("GCController");
        assert_ne!(gc, 0);
        let list = ou::send(gc, "controllers", &[]);
        assert_ne!(list, 0);

        // CoreHaptics pattern & event model + hardware capabilities query.
        let caps = ou::send(ou::cls("CHHapticEngine"), "capabilitiesForHardware", &[]);
        assert_ne!(caps, 0);
        let _ = ou::send(caps, "supportsHaptics", &[]);

        let ev_cls = ou::cls("CHHapticEvent");
        let ev_a = ou::send(ev_cls, "alloc", &[]);
        // float/double arguments in Objective-C msg_send: check duration via pattern with empty params
        let pat_cls = ou::cls("CHHapticPattern");
        let pat_a = ou::send(pat_cls, "alloc", &[]);
        let mut err: u64 = 0;
        let pat = ou::send(pat_a, "initWithEvents:parameters:error:", &[ou::ns_array(&[]), ou::ns_array(&[]), &mut err as *mut u64 as u64]);
        assert_ne!(pat, 0);
        assert_eq!(err, 0);
        ou::release(ev_a);
        ou::release(pat);
    }
}
