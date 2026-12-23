//! Transactions, animations and the display link. The clock is the connected
//! panel's refresh rate (EDID), defaulting to 60 Hz.

#![allow(non_snake_case, dead_code)]

use super::layer::{self, Anim};
use crate::frameworks::blocks;
use crate::frameworks::objc;
use std::cell::RefCell;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

struct Txn {
    duration: f64,
    disable: bool,
    completion: u64,
    timing: u64,
    commit_handlers: Vec<(u64, u64)>,
}

impl Txn {
    fn new() -> Self {
        Self { duration: 0.25, disable: false, completion: 0, timing: 0, commit_handlers: Vec::new() }
    }
}

thread_local! {
    static STACK: RefCell<Vec<Txn>> = const { RefCell::new(Vec::new()) };
}

fn current_mut<R>(f: impl FnOnce(&mut Txn) -> R) -> R {
    STACK.with(|s| {
        let mut s = s.borrow_mut();
        if s.is_empty() {
            s.push(Txn::new());
        }
        f(s.last_mut().unwrap())
    })
}

pub fn actions_disabled() -> bool {
    STACK.with(|s| s.borrow().last().map(|t| t.disable).unwrap_or(false))
}

pub fn note_anim(layer: u64, key: &str, from: f64, to: f64) {
    let (duration, spring) = current_mut(|t| (t.duration, false));
    let _ = spring;
    layer::with_mut(layer, |l| {
        l.anims.retain(|a| a.key != key);
        l.anims.push(Anim {
            key: key.into(), from, to, begin: 0.0, duration,
            spring: false, mass: 1.0, stiffness: 100.0, damping: 10.0,
        });
    });
}

pub fn presentation(layer: u64, key: &str, model: f64, now: f64) -> f64 {
    let Some(l) = layer::get(layer) else { return model };
    let Some(a) = l.anims.iter().rev().find(|a| a.key == key && a.begin > 0.0) else { return model };
    if a.duration <= 0.0 {
        return a.to;
    }
    let t = ((now - a.begin) / a.duration).clamp(0.0, 1.0);
    let u = ease(t);
    if a.spring {
        spring_mix(a.from, a.to, now - a.begin, a.mass, a.stiffness, a.damping)
    } else {
        a.from + (a.to - a.from) * u
    }
}

fn ease(t: f64) -> f64 {
    // ease-in-ease-out cubic
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn spring_mix(from: f64, to: f64, time: f64, mass: f64, stiffness: f64, damping: f64) -> f64 {
    let mass = mass.max(0.01);
    let w0 = (stiffness.max(0.0) / mass).sqrt();
    let zeta = damping / (2.0 * (stiffness.max(0.01) * mass).sqrt());
    let x = if zeta < 1.0 {
        let wd = w0 * (1.0 - zeta * zeta).sqrt();
        (zeta * w0 * time).exp() * ((-zeta * w0 * time).exp()) * (wd * time).cos()
        // underdamped displacement from 1 toward 0: e^{-zeta w t} cos(wd t)
    } else {
        (-w0 * time).exp()
    };
    // x is remaining fraction of (from-to) roughly. Recompute cleanly.
    let remain = if zeta < 1.0 {
        let wd = w0 * (1.0 - zeta * zeta).max(0.0).sqrt();
        (-zeta * w0 * time).exp() * (wd * time).cos()
    } else {
        (-w0 * time).exp()
    };
    let _ = x;
    to + (from - to) * remain
}

pub fn refresh_hz() -> f64 {
    static HZ: OnceLock<f64> = OnceLock::new();
    *HZ.get_or_init(|| {
        if let Ok(v) = std::env::var("OBUNTU_MAC_FPS") {
            if let Ok(hz) = v.trim().parse::<f64>() {
                if hz >= 15.0 && hz <= 360.0 {
                    return hz;
                }
            }
        }
        let mut best = 0.0f64;
        // Prefer live compositor refresh rate (handles 120Hz/144Hz/240Hz Wayland outputs).
        for m in crate::frameworks::coregraphics::cg::display::monitors() {
            if m.hz > best && m.hz < 500.0 {
                best = m.hz;
            }
        }
        let root = "/sys/class/drm";
        if let Ok(rd) = std::fs::read_dir(root) {
            for ent in rd.flatten() {
                let p = ent.path();
                let status = std::fs::read_to_string(p.join("status")).unwrap_or_default();
                if !status.starts_with("connected") {
                    continue;
                }
                let Ok(edid) = std::fs::read(p.join("edid")) else { continue };
                if edid.len() < 54 + 18 {
                    continue;
                }
                let d = &edid[54..72];
                let pix = u16::from_le_bytes([d[0], d[1]]) as f64;
                if pix == 0.0 {
                    continue;
                }
                let ha = d[2] as u32 | ((d[4] as u32 & 0xF0) << 4);
                let hbl = d[3] as u32 | ((d[4] as u32 & 0x0F) << 8);
                let va = d[5] as u32 | ((d[7] as u32 & 0xF0) << 4);
                let vbl = d[6] as u32 | ((d[7] as u32 & 0x0F) << 8);
                let ht = ha + hbl;
                let vt = va + vbl;
                if ht == 0 || vt == 0 {
                    continue;
                }
                let hz = (pix * 10_000.0) / (ht as f64 * vt as f64);
                if hz > best && hz < 500.0 {
                    best = hz;
                }
            }
        }
        if best < 1.0 { 60.0 } else { best }
    })
}

struct Link {
    target: u64,
    sel: u64,
    paused: bool,
    dead: bool,
    cb: u64,
    user: u64,
    timer: u64,
    fps: i64,
    range: [f32; 3],
}

impl Default for Link {
    fn default() -> Self {
        Self {
            target: 0,
            sel: 0,
            paused: false,
            dead: false,
            cb: 0,
            user: 0,
            timer: 0,
            fps: 60,
            range: [60.0, 60.0, 60.0],
        }
    }
}

static LINKS: Mutex<Vec<(u64, Link)>> = Mutex::new(Vec::new());
static CLOCK: OnceLock<Instant> = OnceLock::new();

pub fn media_time() -> f64 {
    CLOCK.get_or_init(Instant::now).elapsed().as_secs_f64()
}

fn with_link(id: u64, f: impl FnOnce(&mut Link)) {
    let mut g = LINKS.lock().unwrap_or_else(|e| e.into_inner());
    if !g.iter().any(|(i, _)| *i == id) {
        g.push((id, Link::default()));
    }
    if let Some((_, l)) = g.iter_mut().find(|(i, _)| *i == id) {
        f(l);
    }
}

extern "C" fn ca_link_timer_cb(_timer: *const std::ffi::c_void, info: *mut std::ffi::c_void) {
    let id = info as u64;
    let call = {
        let g = LINKS.lock().unwrap_or_else(|e| e.into_inner());
        g.iter()
            .find(|(i, _)| *i == id)
            .and_then(|(_, l)| (!l.dead && !l.paused && l.target != 0 && l.sel != 0).then_some((l.target, l.sel)))
    };
    if let Some((target, sel)) = call {
        unsafe { objc::msg_send_sel(target, sel, &[id]) };
    }
}

pub fn create_display_link(target: u64, sel: u64) -> u64 {
    let id = unsafe { objc::msg_send(objc::class_by_name("CADisplayLink"), "new", &[]) };
    if target != 0 {
        objc::retain_object(target);
    }
    let hz = refresh_hz().max(1.0);
    LINKS.lock().unwrap_or_else(|e| e.into_inner()).push((
        id,
        Link { target, sel, fps: hz.round() as i64, range: [hz as f32; 3], ..Link::default() },
    ));
    if std::env::var_os("OBUNTU_MAC_CA").is_some() {
        eprintln!("CADisplayLink({id:#x}) created target={target:#x} pid={}", std::process::id());
    }
    objc::push_autorelease(id)
}

pub unsafe extern "C" fn link_set_target(this: u64, _: u64, target: u64) {
    with_link(this, |l| l.target = target);
}
pub unsafe extern "C" fn link_add(this: u64, _: u64, rl: u64, mode: u64) {
    use crate::frameworks::corefoundation::cf::{self, bridge};
    use std::ffi::c_void;
    let cf_rl = if rl != 0 {
        let p = objc::msg_send(rl, "getCFRunLoop", &[]);
        if p != 0 { p as *const c_void } else {
            let f: unsafe extern "C" fn() -> *const c_void = std::mem::transmute(cf::resolve("CFRunLoopGetCurrent").unwrap());
            f()
        }
    } else {
        let f: unsafe extern "C" fn() -> *const c_void = std::mem::transmute(cf::resolve("CFRunLoopGetCurrent").unwrap());
        f()
    };
    let cf_mode = if mode != 0 {
        mode as *const c_void
    } else {
        let sym = cf::resolve("kCFRunLoopDefaultMode").unwrap() as *const *const c_void;
        *sym
    };
    let mut timer = 0u64;
    with_link(this, |l| {
        if l.timer == 0 {
            #[repr(C)]
            struct TimerCtx { version: i64, info: *mut c_void, retain: u64, release: u64, copy_desc: u64 }
            let ctx = TimerCtx { version: 0, info: this as *mut c_void, retain: 0, release: 0, copy_desc: 0 };
            let interval = 1.0 / refresh_hz().clamp(15.0, 240.0);
            let fire = bridge::date_now() + interval;
            let create: unsafe extern "C" fn(*const c_void, f64, f64, usize, i64, extern "C" fn(*const c_void, *mut c_void), *const TimerCtx) -> *const c_void =
                std::mem::transmute(cf::resolve("CFRunLoopTimerCreate").unwrap());
            let t = create(std::ptr::null(), fire, interval, 0, 0, ca_link_timer_cb, &ctx);
            l.timer = t as u64;
        }
        timer = l.timer;
    });
    if timer != 0 && !cf_rl.is_null() {
        let add_t: unsafe extern "C" fn(*const c_void, *const c_void, *const c_void) =
            std::mem::transmute(cf::resolve("CFRunLoopAddTimer").unwrap());
        add_t(cf_rl, timer as *const c_void, cf_mode);
        if std::env::var_os("OBUNTU_MAC_CA").is_some() {
            eprintln!("CADisplayLink({this:#x}) addToRunLoop cf_rl={cf_rl:?} timer={timer:#x} pid={}", std::process::id());
        }
    }
}
pub unsafe extern "C" fn link_remove(this: u64, _: u64, rl: u64, mode: u64) {
    use crate::frameworks::corefoundation::cf;
    use std::ffi::c_void;
    let timer = LINKS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(i, _)| *i == this).map(|(_, l)| l.timer).unwrap_or(0);
    if timer != 0 && rl != 0 {
        let cf_rl = objc::msg_send(rl, "getCFRunLoop", &[]) as *const c_void;
        if !cf_rl.is_null() {
            if let Some(addr) = cf::resolve("CFRunLoopRemoveTimer") {
                let rm: unsafe extern "C" fn(*const c_void, *const c_void, *const c_void) = std::mem::transmute(addr);
                rm(cf_rl, timer as *const c_void, mode as *const c_void);
            }
        }
    }
}
pub unsafe extern "C" fn link_invalidate(this: u64, _: u64) {
    use crate::frameworks::corefoundation::cf;
    use std::ffi::c_void;
    let (mut timer, mut target) = (0u64, 0u64);
    with_link(this, |l| {
        l.dead = true;
        timer = l.timer;
        l.timer = 0;
        target = l.target;
        l.target = 0;
    });
    if timer != 0 {
        if let Some(addr) = cf::resolve("CFRunLoopTimerInvalidate") {
            let inv: unsafe extern "C" fn(*const c_void) = std::mem::transmute(addr);
            inv(timer as *const c_void);
        }
        cf::release(timer as *const c_void);
    }
    if target != 0 {
        objc::release_object(target);
    }
}
pub unsafe extern "C" fn link_pause(this: u64, _: u64, v: u8) {
    with_link(this, |l| l.paused = v != 0);
}
pub unsafe extern "C" fn link_is_paused(this: u64, _: u64) -> u8 {
    let p = LINKS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(i, _)| *i == this).map(|(_, l)| l.paused).unwrap_or(true);
    u8::from(p)
}
#[repr(C)]
struct CAFrameRateRange { min: f32, max: f32, pref: f32 }
unsafe extern "C" fn link_set_range(this: u64, _: u64, r: CAFrameRateRange) {
    with_link(this, |l| l.range = [r.min, r.max, r.pref]);
}
unsafe extern "C" fn link_get_range(this: u64, _: u64) -> CAFrameRateRange {
    let r = LINKS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(i, _)| *i == this).map(|(_, l)| l.range).unwrap_or([60.0; 3]);
    CAFrameRateRange { min: r[0], max: r[1], pref: r[2] }
}
unsafe extern "C" fn link_set_fps(this: u64, _: u64, fps: i64) {
    with_link(this, |l| l.fps = fps);
}
unsafe extern "C" fn link_get_fps(this: u64, _: u64) -> i64 {
    LINKS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(i, _)| *i == this).map(|(_, l)| l.fps).unwrap_or(60)
}

pub fn register() {
    let c = objc::define_class("CATransaction", 0, 0);
    objc::add_method(c, "begin", txn_begin as u64, "v@:", true);
    objc::add_method(c, "commit", txn_commit as u64, "v@:", true);
    objc::add_method(c, "flush", txn_flush as u64, "v@:", true);
    objc::add_method(c, "setAnimationDuration:", txn_set_dur as u64, "v@:d", true);
    objc::add_method(c, "animationDuration", txn_dur as u64, "d@:", true);
    objc::add_method(c, "setDisableActions:", txn_disable as u64, "v@:c", true);
    objc::add_method(c, "disableActions", txn_disabled as u64, "c@:", true);
    objc::add_method(c, "setCompletionBlock:", txn_comp as u64, "v@:@", true);
    objc::add_method(c, "completionBlock", txn_get_comp as u64, "@@:", true);
    objc::add_method(c, "addCommitHandler:forPhase:", txn_add_commit_handler as u64, "v@:@i", true);
    objc::add_method(c, "setAnimationTimingFunction:", txn_set_timing as u64, "v@:@", true);
    objc::add_method(c, "animationTimingFunction", txn_get_timing as u64, "@@:", true);
    objc::add_method(c, "setValue:forKey:", txn_set_value as u64, "v@:@@", true);
    objc::add_method(c, "valueForKey:", txn_get_value as u64, "@@:@", true);
    objc::add_method(c, "synchronize", txn_flush as u64, "v@:", true);
    objc::add_method(c, "lock", noop as u64, "v@:", true);
    objc::add_method(c, "unlock", noop as u64, "v@:", true);
    let a = objc::define_class("CAAnimation", 0, 0);
    objc::add_method(a, "animation", anim_default as u64, "@@:", true);
    objc::add_method(a, "setDuration:", anim_dur as u64, "v@:d", false);
    objc::add_method(a, "duration", anim_get_dur as u64, "d@:", false);
    objc::add_method(a, "setBeginTime:", anim_set_f64 as u64, "v@:d", false);
    objc::add_method(a, "beginTime", anim_get_zero_f64 as u64, "d@:", false);
    objc::add_method(a, "setTimeOffset:", anim_set_f64 as u64, "v@:d", false);
    objc::add_method(a, "timeOffset", anim_get_zero_f64 as u64, "d@:", false);
    objc::add_method(a, "setSpeed:", anim_set_f32 as u64, "v@:f", false);
    objc::add_method(a, "speed", anim_get_one_f32 as u64, "f@:", false);
    objc::add_method(a, "setRepeatCount:", anim_set_repeat as u64, "v@:f", false);
    objc::add_method(a, "repeatCount", anim_get_repeat as u64, "f@:", false);
    objc::add_method(a, "setRepeatDuration:", anim_set_f64 as u64, "v@:d", false);
    objc::add_method(a, "repeatDuration", anim_get_zero_f64 as u64, "d@:", false);
    objc::add_method(a, "setAutoreverses:", anim_set_autorev as u64, "v@:B", false);
    objc::add_method(a, "autoreverses", anim_get_autorev as u64, "B@:", false);
    objc::add_method(a, "setFillMode:", anim_set_fill as u64, "v@:@", false);
    objc::add_method(a, "fillMode", anim_get_fill as u64, "@@:", false);
    objc::add_method(a, "setTimingFunction:", anim_set_timing as u64, "v@:@", false);
    objc::add_method(a, "timingFunction", anim_get_timing as u64, "@@:", false);
    objc::add_method(a, "setRemovedOnCompletion:", anim_set_removed as u64, "v@:B", false);
    objc::add_method(a, "isRemovedOnCompletion", anim_get_removed as u64, "B@:", false);
    objc::add_method(a, "setDelegate:", anim_set_del as u64, "v@:@", false);
    objc::add_method(a, "delegate", anim_get_del as u64, "@@:", false);
    objc::add_method(a, "copyWithZone:", anim_copy as u64, "@@:^v", false);
    let pa = objc::define_class("CAPropertyAnimation", a, 0);
    objc::add_method(pa, "animationWithKeyPath:", anim_new as u64, "@@:@", true);
    objc::add_method(pa, "setKeyPath:", anim_set_keypath as u64, "v@:@", false);
    objc::add_method(pa, "keyPath", anim_get_keypath as u64, "@@:", false);
    objc::add_method(pa, "setAdditive:", noop1 as u64, "v@:B", false);
    objc::add_method(pa, "isAdditive", ret_no as u64, "B@:", false);
    objc::add_method(pa, "setCumulative:", noop1 as u64, "v@:B", false);
    objc::add_method(pa, "isCumulative", ret_no as u64, "B@:", false);
    for (name, sup) in [
        ("CABasicAnimation", pa),
        ("CAKeyframeAnimation", pa),
        ("CASpringAnimation", objc::class_by_name("CABasicAnimation")),
        ("CAAnimationGroup", a),
        ("CATransition", a),
    ] {
        let sup = if sup != 0 { sup } else { pa };
        let c = objc::define_class(name, sup, 0);
        objc::add_method(c, "animationWithKeyPath:", anim_new as u64, "@@:@", true);
        objc::add_method(c, "init", anim_init as u64, "@@:", false);
    }
    objc::add_method(objc::class_by_name("CABasicAnimation"), "setFromValue:", anim_from as u64, "v@:@", false);
    objc::add_method(objc::class_by_name("CABasicAnimation"), "setToValue:", anim_to as u64, "v@:@", false);
    objc::add_method(objc::class_by_name("CABasicAnimation"), "setByValue:", noop1 as u64, "v@:@", false);
    objc::add_method(objc::class_by_name("CAKeyframeAnimation"), "setValues:", anim_values as u64, "v@:@", false);
    objc::add_method(objc::class_by_name("CAKeyframeAnimation"), "setKeyTimes:", noop1 as u64, "v@:@", false);
    objc::add_method(objc::class_by_name("CAKeyframeAnimation"), "setTimingFunctions:", noop1 as u64, "v@:@", false);
    objc::add_method(objc::class_by_name("CAKeyframeAnimation"), "setCalculationMode:", noop1 as u64, "v@:@", false);
    objc::add_method(objc::class_by_name("CASpringAnimation"), "setMass:", anim_mass as u64, "v@:d", false);
    objc::add_method(objc::class_by_name("CASpringAnimation"), "setStiffness:", anim_stiff as u64, "v@:d", false);
    objc::add_method(objc::class_by_name("CASpringAnimation"), "setDamping:", anim_damp as u64, "v@:d", false);
    objc::add_method(objc::class_by_name("CASpringAnimation"), "setInitialVelocity:", anim_set_f64 as u64, "v@:d", false);
    objc::add_method(objc::class_by_name("CASpringAnimation"), "settlingDuration", anim_get_dur as u64, "d@:", false);
    objc::add_method(objc::class_by_name("CAAnimationGroup"), "setAnimations:", anim_group as u64, "v@:@", false);
    objc::add_method(objc::class_by_name("CATransition"), "setType:", noop1 as u64, "v@:@", false);
    objc::add_method(objc::class_by_name("CATransition"), "setSubtype:", noop1 as u64, "v@:@", false);
    let d = objc::define_class("CADisplayLink", 0, 0);
    objc::add_method(d, "displayLinkWithTarget:selector:", link_new as u64, "@@:@:", true);
    objc::add_method(d, "addToRunLoop:forMode:", link_add as u64, "v@:@@", false);
    objc::add_method(d, "removeFromRunLoop:forMode:", link_remove as u64, "v@:@@", false);
    objc::add_method(d, "invalidate", link_invalidate as u64, "v@:", false);
    objc::add_method(d, "setPaused:", link_pause as u64, "v@:B", false);
    objc::add_method(d, "isPaused", link_is_paused as u64, "B@:", false);
    objc::add_method(d, "timestamp", link_time as u64, "d@:", false);
    objc::add_method(d, "duration", link_dur as u64, "d@:", false);
    objc::add_method(d, "targetTimestamp", link_target_time as u64, "d@:", false);
    objc::add_method(d, "setPreferredFrameRateRange:", link_set_range as u64, "v@:{CAFrameRateRange=fff}", false);
    objc::add_method(d, "preferredFrameRateRange", link_get_range as u64, "{CAFrameRateRange=fff}@:", false);
    objc::add_method(d, "setPreferredFramesPerSecond:", link_set_fps as u64, "v@:q", false);
    objc::add_method(d, "preferredFramesPerSecond", link_get_fps as u64, "q@:", false);
    let f = objc::define_class("CAMediaTimingFunction", 0, 0);
    objc::add_method(f, "functionWithName:", timing_new as u64, "@@:@", true);
    objc::add_method(f, "functionWithControlPoints::::", timing_new_pts as u64, "@@:ffff", true);
    objc::add_method(f, "initWithControlPoints::::", timing_init_pts as u64, "@@:ffff", false);
}

#[derive(Clone)]
struct AnimObj {
    key: String,
    from: f64,
    to: f64,
    duration: f64,
    spring: bool,
    mass: f64,
    stiffness: f64,
    damping: f64,
    values: Vec<f64>,
    autoreverses: bool,
    repeat_count: f32,
    removed: bool,
    fill_mode: u64,
    timing: u64,
    delegate: u64,
}
static ANIMS: Mutex<Vec<(u64, AnimObj)>> = Mutex::new(Vec::new());

unsafe extern "C" fn noop(_: u64, _: u64) {}
pub fn in_transaction() -> bool {
    STACK.with(|s| s.borrow().len() > 1)
}

unsafe extern "C" fn txn_begin(_: u64, _: u64) {
    STACK.with(|s| s.borrow_mut().push(Txn::new()));
}
static SEEN_TXN_COMMIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn has_seen_transaction_commit() -> bool {
    SEEN_TXN_COMMIT.load(std::sync::atomic::Ordering::Acquire)
}

unsafe extern "C" fn txn_commit(_: u64, _: u64) {
    SEEN_TXN_COMMIT.store(true, std::sync::atomic::Ordering::Release);
    if std::env::var_os("OBUNTU_MAC_CA").is_some() {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if n < 20 {
            eprintln!("CATransaction commit #{n} pid={}", std::process::id());
        }
    }
    let (done, is_outermost) = STACK.with(|s| {
        let mut s = s.borrow_mut();
        if s.len() > 1 {
            let popped = s.pop();
            (popped, s.len() <= 1)
        } else {
            let t = s.last_mut().map(|t| {
                let c = t.completion;
                t.completion = 0;
                let h = std::mem::take(&mut t.commit_handlers);
                Txn { duration: t.duration, disable: t.disable, completion: c, timing: t.timing, commit_handlers: h }
            });
            (t, true)
        }
    });
    if let Some(ref t) = done {
        // Phase 0 (PreLayout) and Phase 1 (PreCommit)
        for &(phase, blk) in &t.commit_handlers {
            if phase <= 1 && blk != 0 {
                blocks::invoke(blk as *mut u8);
            }
        }
    }
    // Start any animation that was recorded and not yet given a begin time.
    let now = media_time();
    start_pending(now);
    if is_outermost {
        layer::flush_ca_contexts();
    }
    if let Some(t) = done {
        // Phase 2+ (PostCommit)
        for &(phase, blk) in &t.commit_handlers {
            if phase >= 2 && blk != 0 {
                blocks::invoke(blk as *mut u8);
            }
        }
        for &(_, blk) in &t.commit_handlers {
            if blk != 0 {
                blocks::release(blk as *mut u8);
            }
        }
        if t.completion != 0 {
            blocks::invoke(t.completion as *mut u8);
            blocks::release(t.completion as *mut u8);
        }
    }
}
fn start_pending(now: f64) {
    // layer store is private to mutation through with_mut per id. We expose ids via a scan function.
    for id in layer::ids() {
        layer::with_mut(id, |l| {
            for a in &mut l.anims {
                if a.begin <= 0.0 {
                    a.begin = now;
                }
            }
        });
    }
}
pub fn flush_implicit_commit_handlers() {
    let has = STACK.with(|s| {
        let s = s.borrow();
        s.len() == 1 && (!s[0].commit_handlers.is_empty() || s[0].completion != 0)
    });
    if has {
        unsafe { txn_commit(0, 0) };
    }
}
unsafe extern "C" fn txn_flush(c: u64, s: u64) { txn_commit(c, s); }
unsafe extern "C" fn txn_set_dur(_: u64, _: u64, d: f64) { current_mut(|t| t.duration = d.max(0.0)); }
unsafe extern "C" fn txn_dur(_: u64, _: u64) -> f64 { current_mut(|t| t.duration) }
unsafe extern "C" fn txn_disable(_: u64, _: u64, v: u8) { current_mut(|t| t.disable = v != 0); }
unsafe extern "C" fn txn_disabled(_: u64, _: u64) -> u8 { u8::from(current_mut(|t| t.disable)) }
unsafe extern "C" fn txn_comp(_: u64, _: u64, block: u64) {
    let copied = if block != 0 { blocks::copy(block as *const u8) as u64 } else { 0 };
    current_mut(|t| {
        if t.completion != 0 {
            blocks::release(t.completion as *mut u8);
        }
        t.completion = copied;
    });
}
unsafe extern "C" fn txn_get_comp(_: u64, _: u64) -> u64 { current_mut(|t| t.completion) }
unsafe extern "C" fn txn_add_commit_handler(_: u64, _: u64, block: u64, phase: u64) {
    if block == 0 {
        return;
    }
    let copied = blocks::copy(block as *const u8) as u64;
    if in_transaction() {
        current_mut(|t| t.commit_handlers.push((phase, copied)));
    } else {
        // Implicit transaction: run on next commit or immediately when flushed
        current_mut(|t| t.commit_handlers.push((phase, copied)));
    }
}
unsafe extern "C" fn txn_set_timing(_: u64, _: u64, tf: u64) { current_mut(|t| t.timing = tf); }
unsafe extern "C" fn txn_get_timing(_: u64, _: u64) -> u64 { current_mut(|t| t.timing) }
unsafe extern "C" fn txn_get_value(_: u64, _: u64, key: u64) -> u64 {
    let k = crate::frameworks::corefoundation::cf::bridge::str_text(key as _).unwrap_or_default();
    match k.as_str() {
        "kCATransactionDisableActions" => crate::frameworks::corefoundation::cf::bridge::num_bool(current_mut(|t| t.disable)) as u64,
        "kCATransactionAnimationDuration" => crate::frameworks::corefoundation::cf::bridge::num_f64(current_mut(|t| t.duration)) as u64,
        _ => 0,
    }
}
unsafe extern "C" fn txn_set_value(_: u64, _: u64, value: u64, key: u64) {
    let k = crate::frameworks::corefoundation::cf::bridge::str_text(key as _).unwrap_or_default();
    if k == "kCATransactionDisableActions" {
        let off = crate::frameworks::corefoundation::cf::bridge::num_as_i64(value as _).unwrap_or(0) != 0
            || crate::frameworks::corefoundation::cf::bridge::str_text(value as _).as_deref() == Some("1");
        current_mut(|t| t.disable = off);
    }
}

unsafe extern "C" fn noop1(_: u64, _: u64, _: u64) {}
unsafe extern "C" fn ret_no(_: u64, _: u64) -> u8 { 0 }
unsafe extern "C" fn anim_default(cls: u64, _: u64) -> u64 {
    objc::push_autorelease(unsafe { objc::msg_send(cls, "new", &[]) })
}
unsafe extern "C" fn anim_init(this: u64, _: u64) -> u64 {
    // An animation that has gone may have been at this address.
    ANIMS.lock().unwrap_or_else(|e| e.into_inner()).retain(|(i, _)| *i != this);
    ANIMS.lock().unwrap_or_else(|e| e.into_inner()).push((this, AnimObj {
        key: String::new(), from: 0.0, to: 1.0, duration: 0.25, spring: false, mass: 1.0, stiffness: 100.0, damping: 10.0, values: Vec::new(),
        autoreverses: false, repeat_count: 0.0, removed: true, fill_mode: 0, timing: 0, delegate: 0,
    }));
    this
}
unsafe extern "C" fn anim_get_dur(this: u64, _: u64) -> f64 {
    ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(i, _)| *i == this).map(|(_, a)| a.duration).unwrap_or(0.25)
}
unsafe extern "C" fn anim_set_f64(_: u64, _: u64, _: f64) {}
unsafe extern "C" fn anim_get_zero_f64(_: u64, _: u64) -> f64 { 0.0 }
unsafe extern "C" fn anim_set_f32(_: u64, _: u64, _: f32) {}
unsafe extern "C" fn anim_get_one_f32(_: u64, _: u64) -> f32 { 1.0 }
unsafe extern "C" fn anim_set_repeat(this: u64, _: u64, v: f32) {
    if let Some((_, a)) = ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|(i, _)| *i == this) { a.repeat_count = v; }
}
unsafe extern "C" fn anim_get_repeat(this: u64, _: u64) -> f32 {
    ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(i, _)| *i == this).map(|(_, a)| a.repeat_count).unwrap_or(0.0)
}
unsafe extern "C" fn anim_set_autorev(this: u64, _: u64, v: u8) {
    if let Some((_, a)) = ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|(i, _)| *i == this) { a.autoreverses = v != 0; }
}
unsafe extern "C" fn anim_get_autorev(this: u64, _: u64) -> u8 {
    u8::from(ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(i, _)| *i == this).map(|(_, a)| a.autoreverses).unwrap_or(false))
}
unsafe extern "C" fn anim_set_fill(this: u64, _: u64, v: u64) {
    if let Some((_, a)) = ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|(i, _)| *i == this) { a.fill_mode = v; }
}
unsafe extern "C" fn anim_get_fill(this: u64, _: u64) -> u64 {
    ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(i, _)| *i == this).map(|(_, a)| a.fill_mode).unwrap_or(0)
}
unsafe extern "C" fn anim_set_timing(this: u64, _: u64, v: u64) {
    if let Some((_, a)) = ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|(i, _)| *i == this) { a.timing = v; }
}
unsafe extern "C" fn anim_get_timing(this: u64, _: u64) -> u64 {
    ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(i, _)| *i == this).map(|(_, a)| a.timing).unwrap_or(0)
}
unsafe extern "C" fn anim_set_removed(this: u64, _: u64, v: u8) {
    if let Some((_, a)) = ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|(i, _)| *i == this) { a.removed = v != 0; }
}
unsafe extern "C" fn anim_get_removed(this: u64, _: u64) -> u8 {
    u8::from(ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(i, _)| *i == this).map(|(_, a)| a.removed).unwrap_or(true))
}
unsafe extern "C" fn anim_set_del(this: u64, _: u64, v: u64) {
    if let Some((_, a)) = ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|(i, _)| *i == this) { a.delegate = v; }
}
unsafe extern "C" fn anim_get_del(this: u64, _: u64) -> u64 {
    ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(i, _)| *i == this).map(|(_, a)| a.delegate).unwrap_or(0)
}
unsafe extern "C" fn anim_set_keypath(this: u64, _: u64, k: u64) {
    let name = crate::frameworks::corefoundation::cf::bridge::str_text(k as _).unwrap_or_default();
    if let Some((_, a)) = ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|(i, _)| *i == this) { a.key = name; }
}
unsafe extern "C" fn anim_get_keypath(this: u64, _: u64) -> u64 {
    let name = ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(i, _)| *i == this).map(|(_, a)| a.key.clone()).unwrap_or_default();
    objc::push_autorelease(crate::frameworks::corefoundation::cf::bridge::str_new(&name, false) as u64)
}
unsafe extern "C" fn anim_copy(this: u64, _: u64, _: u64) -> u64 {
    objc::retain_object(this);
    this
}
unsafe extern "C" fn timing_new_pts(_: u64, _: u64, _: f32, _: f32, _: f32, _: f32) -> u64 {
    objc::push_autorelease(unsafe { objc::msg_send(objc::class_by_name("CAMediaTimingFunction"), "new", &[]) })
}
unsafe extern "C" fn timing_init_pts(this: u64, _: u64, _: f32, _: f32, _: f32, _: f32) -> u64 { this }
unsafe extern "C" fn anim_new(cls: u64, _: u64, key: u64) -> u64 {
    let id = unsafe { objc::msg_send(cls, "new", &[]) };
    let name = crate::frameworks::corefoundation::cf::bridge::str_text(key as _).unwrap_or_default();
    if let Some((_, a)) = ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|(i, _)| *i == id) {
        a.key = name;
        a.spring = objc::object_get_class(id) == objc::class_by_name("CASpringAnimation");
    }
    objc::push_autorelease(id)
}
unsafe extern "C" fn anim_dur(this: u64, _: u64, d: f64) {
    if let Some((_, a)) = ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|(i, _)| *i == this) { a.duration = d; }
}
unsafe extern "C" fn anim_from(this: u64, _: u64, v: u64) {
    if let Some((_, a)) = ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|(i, _)| *i == this) {
        a.from = crate::frameworks::corefoundation::cf::bridge::num_as_f64(v as _).unwrap_or(0.0);
    }
}
unsafe extern "C" fn anim_to(this: u64, _: u64, v: u64) {
    if let Some((_, a)) = ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|(i, _)| *i == this) {
        a.to = crate::frameworks::corefoundation::cf::bridge::num_as_f64(v as _).unwrap_or(0.0);
    }
}
unsafe extern "C" fn anim_values(this: u64, _: u64, arr: u64) {
    let vals = crate::frameworks::corefoundation::cf::bridge::arr_values(arr as _);
    let nums: Vec<f64> = vals.iter().filter_map(|v| crate::frameworks::corefoundation::cf::bridge::num_as_f64(*v)).collect();
    if let Some((_, a)) = ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|(i, _)| *i == this) {
        a.values = nums;
    }
}
unsafe extern "C" fn anim_mass(this: u64, _: u64, v: f64) { if let Some((_, a)) = ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|(i, _)| *i == this) { a.mass = v; a.spring = true; } }
unsafe extern "C" fn anim_stiff(this: u64, _: u64, v: f64) { if let Some((_, a)) = ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|(i, _)| *i == this) { a.stiffness = v; a.spring = true; } }
unsafe extern "C" fn anim_damp(this: u64, _: u64, v: f64) { if let Some((_, a)) = ANIMS.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|(i, _)| *i == this) { a.damping = v; a.spring = true; } }
unsafe extern "C" fn anim_group(_: u64, _: u64, _: u64) {}

unsafe extern "C" fn link_new(_c: u64, _: u64, target: u64, sel: u64) -> u64 {
    create_display_link(target, sel)
}
unsafe extern "C" fn link_time(_: u64, _: u64) -> f64 { media_time() }
unsafe extern "C" fn link_dur(_: u64, _: u64) -> f64 { 1.0 / refresh_hz() }
unsafe extern "C" fn link_target_time(_: u64, _: u64) -> f64 { media_time() + 1.0 / refresh_hz() }
unsafe extern "C" fn timing_new(_: u64, _: u64, _name: u64) -> u64 {
    objc::push_autorelease(unsafe { objc::msg_send(objc::class_by_name("CAMediaTimingFunction"), "new", &[]) })
}

/// Exact macOS 80-byte `CVTimeStamp` layout (including 24-byte `CVSMPTETime`).
#[repr(C)]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct CVTimeStamp {
    pub version: u32,
    pub video_time_scale: i32,
    pub video_time: i64,
    pub host_time: u64,
    pub rate_scalar: f64,
    pub video_refresh_period: i64,
    pub smpte: [u8; 24],
    pub flags: u64,
    pub reserved: u64,
}

fn monotonic_ns() -> u64 {
    extern "C" {
        fn clock_gettime(id: i32, ts: *mut [i64; 2]) -> i32;
    }
    let mut ts = [0i64; 2];
    unsafe { clock_gettime(1 /* CLOCK_MONOTONIC */, &mut ts) };
    (ts[0].max(0) as u64).saturating_mul(1_000_000_000).saturating_add(ts[1].max(0) as u64)
}

pub fn make_cv_timestamp(add_ns: u64) -> CVTimeStamp {
    let hz = refresh_hz().max(1.0);
    let period_ns = (1_000_000_000.0 / hz).round() as i64;
    let now = monotonic_ns().saturating_add(add_ns);
    CVTimeStamp {
        version: 0,
        video_time_scale: 1_000_000_000,
        video_time: now as i64,
        host_time: now,
        rate_scalar: 1.0,
        video_refresh_period: period_ns,
        smpte: [0u8; 24],
        // kCVTimeStampVideoTimeValid(1) | HostTimeValid(2) | VideoRefreshPeriodValid(8) | RateScalarValid(16)
        flags: 0x1b,
        reserved: 0,
    }
}

fn fire_cv_callbacks() -> usize {
    let cbs: Vec<(u64, u64, u64)> = {
        let g = LINKS.lock().unwrap_or_else(|e| e.into_inner());
        g.iter().filter(|(_, l)| !l.dead && !l.paused && l.cb != 0).map(|(id, l)| (*id, l.cb, l.user)).collect()
    };
    if cbs.is_empty() {
        return 0;
    }
    let hz = refresh_hz().max(1.0);
    let period_ns = (1_000_000_000.0 / hz).round() as u64;
    let now_ts = make_cv_timestamp(0);
    let out_ts = make_cv_timestamp(period_ns);
    for (link, cb, user) in &cbs {
        let f: extern "C" fn(u64, *const CVTimeStamp, *const CVTimeStamp, u64, *mut u64, u64) -> i32 = unsafe { std::mem::transmute(*cb) };
        let mut flags = 0u64;
        let _ = f(*link, &now_ts, &out_ts, 0, &mut flags, *user);
    }
    cbs.len()
}

fn ensure_cv_thread() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("cv-displaylink".into()).spawn(|| {
            extern "C" {
                fn clock_nanosleep(clk: i32, flags: i32, req: *const [i64; 2], rem: *mut [i64; 2]) -> i32;
            }
            crate::frameworks::tsd::ensure();
            let mut next_ns: u64 = 0;
            loop {
                let has_active = LINKS
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .any(|(_, l)| !l.dead && !l.paused && l.cb != 0);
                if !has_active {
                    next_ns = 0;
                    std::thread::sleep(std::time::Duration::from_millis(16));
                    continue;
                }
                let hz = refresh_hz().clamp(15.0, 360.0);
                let period_ns = (1_000_000_000.0 / hz).round() as u64;
                let now = monotonic_ns();
                if next_ns == 0 || next_ns + period_ns * 2 < now {
                    next_ns = now.saturating_add(period_ns);
                } else {
                    next_ns = next_ns.saturating_add(period_ns);
                }
                if next_ns > now {
                    let ts = [(next_ns / 1_000_000_000) as i64, (next_ns % 1_000_000_000) as i64];
                    unsafe { clock_nanosleep(1 /* CLOCK_MONOTONIC */, 1 /* TIMER_ABSTIME */, &ts, std::ptr::null_mut()) };
                }
                let _ = fire_cv_callbacks();
            }
        });
    });
}

/// Advance display links and return how many callbacks ran.
pub fn pump_display_links() -> usize {
    let now_sel_targets: Vec<(u64, u64, u64)> = {
        let g = LINKS.lock().unwrap_or_else(|e| e.into_inner());
        g.iter().filter(|(_, l)| !l.dead && !l.paused && l.target != 0 && l.sel != 0).map(|(id, l)| (*id, l.target, l.sel)).collect()
    };
    let n = now_sel_targets.len();
    for (id, target, sel) in now_sel_targets {
        unsafe { objc::msg_send_sel(target, sel, &[id]) };
    }
    let extra = fire_cv_callbacks();
    n + extra
}

pub fn set_cv_callback(link: u64, cb: u64, user: u64) {
    let mut g = LINKS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, l)) = g.iter_mut().find(|(i, _)| *i == link) {
        l.cb = cb;
        l.user = user;
        l.paused = true;
    } else {
        g.push((link, Link { paused: true, cb, user, ..Link::default() }));
    }
}
pub fn set_cv_running(link: u64, running: bool) {
    if std::env::var_os("OBUNTU_MAC_CA").is_some() {
        eprintln!("CVDisplayLink({link:#x}) running={running} pid={}", std::process::id());
    }
    if let Some((_, l)) = LINKS.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|(i, _)| *i == link) {
        l.paused = !running;
        l.dead = false;
    }
    if running {
        ensure_cv_thread();
    }
}

pub fn lookup(n: &str) -> Option<u64> {
    Some(match n {
        "CACurrentMediaTime" => CACurrentMediaTime as u64,
        _ => return None,
    })
}
unsafe extern "C" fn CACurrentMediaTime() -> f64 { media_time() }

/// The `touch` helpers above return the whole map so the caller can find the link.
/// Fix the setters to index after ensuring the row exists.
pub fn ensure_link_row(id: u64) {
    let mut g = LINKS.lock().unwrap_or_else(|e| e.into_inner());
    if !g.iter().any(|(i, _)| *i == id) {
        g.push((id, Link::default()));
    }
}
