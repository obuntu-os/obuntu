//! Power, from the system's own sources: the batteries and chargers the kernel knows
//! (`IOPowerSources`), keeping the computer awake through the login manager
//! (`IOPMAssertion`), and word of it going to sleep and waking (`IORegisterForSystemPower`).

use crate::cf::*;
use crate::cf_extra::{new_cf_string_from_str, K_CF_TYPE_ARRAY_CALLBACKS, K_CF_TYPE_DICT_KEY_CALLBACKS, K_CF_TYPE_DICT_VALUE_CALLBACKS};
use crate::guest_call::call_c;
use std::collections::HashMap;
use std::ffi::{c_int, c_void};
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, Once};

const SUCCESS: i32 = 0;
const NO_RESOURCES: i32 = 0xe000_02be_u32 as i32;
const BAD_ARGUMENT: i32 = 0xe000_02c2_u32 as i32;

fn locked<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------- Batteries and chargers

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Battery {
    pub percent: i64,
    pub charging: bool,
    pub charged: bool,
    /// Milliamperes, less than nothing while it empties; millivolts; milliampere-hours.
    pub current: i64,
    pub voltage: i64,
    pub now: i64,
    pub full: i64,
    pub design: i64,
    pub cycles: i64,
    pub healthy: bool,
    pub ups: bool,
    pub serial: String,
}
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Power {
    /// Whether a charger is connected. A computer without a battery is always on mains.
    pub mains: bool,
    pub batteries: Vec<Battery>,
}
impl Battery {
    fn read(of: &HashMap<String, String>) -> Self {
        let n = |k: &str| of.get(k).and_then(|v| v.parse::<i64>().ok());
        let voltage = n("VOLTAGE_NOW").unwrap_or(0);
        // Some batteries count charge and some energy; the voltage turns one into the other.
        let charge = |charge: &str, energy: &str| n(charge).map(|c| c / 1000).or_else(|| (voltage > 0).then(|| n(energy).map(|e| e * 1000 / voltage)).flatten()).unwrap_or(0);
        let (now, full) = (charge("CHARGE_NOW", "ENERGY_NOW"), charge("CHARGE_FULL", "ENERGY_FULL"));
        let status = of.get("STATUS").map_or("", String::as_str);
        let current = charge("CURRENT_NOW", "POWER_NOW").abs();
        let percent = n("CAPACITY").unwrap_or(if full > 0 { now * 100 / full } else { 0 });
        Battery {
            percent,
            charging: status == "Charging",
            charged: status == "Full" || status == "Not charging" && percent >= 95,
            current: if status == "Discharging" { -current } else { current },
            voltage: voltage / 1000,
            now,
            full,
            design: charge("CHARGE_FULL_DESIGN", "ENERGY_FULL_DESIGN"),
            cycles: n("CYCLE_COUNT").unwrap_or(0),
            healthy: of.get("HEALTH").is_none_or(|h| matches!(h.as_str(), "Good" | "Unknown")),
            ups: of.get("TYPE").is_some_and(|t| t == "UPS"),
            serial: of.get("SERIAL_NUMBER").cloned().unwrap_or_default().trim().into(),
        }
    }
    /// Minutes until it is empty or full; -1 while that is not known.
    fn minutes(&self, to_full: bool) -> i64 {
        let left = if to_full { self.full - self.now } else { self.now };
        match self.current {
            c if to_full && self.charging && c > 0 => left * 60 / c,
            c if !to_full && c < 0 => left * 60 / -c,
            _ => -1,
        }
    }
}
/// The power supplies in a folder laid out as the kernel's is.
fn power_in(folder: &std::path::Path) -> Power {
    let mut p = Power::default();
    let mut chargers = 0;
    let mut all: Vec<_> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).collect();
    all.sort();
    for at in all {
        let Ok(t) = std::fs::read_to_string(at.join("uevent")) else { continue };
        let of: HashMap<String, String> = t.lines().filter_map(|l| l.strip_prefix("POWER_SUPPLY_")?.split_once('=')).map(|(k, v)| (k.into(), v.into())).collect();
        match of.get("TYPE").map(String::as_str) {
            // The battery of a mouse or a headset is not the computer's.
            Some("Battery" | "UPS") if of.get("SCOPE").is_none_or(|s| s != "Device") && of.get("PRESENT").is_none_or(|p| p == "1") => p.batteries.push(Battery::read(&of)),
            Some("Mains" | "USB") => {
                chargers += 1;
                p.mains |= of.get("ONLINE").is_some_and(|o| o != "0");
            }
            _ => {}
        }
    }
    if p.batteries.is_empty() || chargers == 0 && p.batteries.iter().all(|b| b.current >= 0) {
        p.mains = true;
    }
    p
}
pub fn power() -> Power {
    power_in(std::path::Path::new("/sys/class/power_supply"))
}

fn number(n: i64) -> *mut c_void {
    const LONG: isize = 4;
    cf_number_create(std::ptr::null(), LONG, (&raw const n).cast())
}
fn dictionary(of: Vec<(&str, *mut c_void)>) -> *mut c_void {
    let d = cf_dict_create_mutable(std::ptr::null(), 0, (&raw const K_CF_TYPE_DICT_KEY_CALLBACKS).cast(), (&raw const K_CF_TYPE_DICT_VALUE_CALLBACKS).cast());
    for (k, v) in of {
        let k = new_cf_string_from_str(k);
        cf_dict_set_value(d, k, v);
        crate::sysctl::cf_release(k);
        crate::sysctl::cf_release(v);
    }
    d
}
fn yes_no(b: bool) -> *mut c_void {
    crate::sysctl::cf_retain(cf_boolean(b) as *mut c_void)
}
extern "C" fn copy_sources() -> *mut c_void {
    let p = power();
    let all = cf_array_create_mutable(std::ptr::null(), 0, (&raw const K_CF_TYPE_ARRAY_CALLBACKS).cast());
    for (i, b) in p.batteries.iter().enumerate() {
        let s = |t: &str| new_cf_string_from_str(t);
        let kind = if b.ups { "UPS" } else { "InternalBattery" };
        let d = dictionary(vec![
            ("Name", s(&format!("{kind}-{i}"))),
            ("Type", s(kind)),
            ("Transport Type", s(if b.ups { "USB" } else { "Internal" })),
            ("Power Source ID", number(0x0100_0000 + i as i64)),
            ("Power Source State", s(if p.mains { "AC Power" } else { "Battery Power" })),
            ("Current Capacity", number(b.percent)),
            ("Max Capacity", number(100)),
            ("Is Present", yes_no(true)),
            ("Is Charging", yes_no(b.charging)),
            ("Is Charged", yes_no(b.charged)),
            ("Time to Empty", number(b.minutes(false))),
            ("Time to Full Charge", number(b.minutes(true))),
            ("Current", number(b.current)),
            ("Voltage", number(b.voltage)),
            ("BatteryHealth", s(if b.healthy { "Good" } else { "Poor" })),
            ("Hardware Serial Number", s(&b.serial)),
        ]);
        cf_array_append_value(all, d);
        crate::sysctl::cf_release(d);
    }
    all
}
extern "C" fn sources_list(blob: *const c_void) -> *mut c_void {
    if blob.is_null() { std::ptr::null_mut() } else { crate::cf_fd::cf_array_create_copy(std::ptr::null(), blob) }
}
extern "C" fn source_description(_blob: *const c_void, source: *const c_void) -> *const c_void {
    source
}
extern "C" fn providing(_blob: *const c_void) -> *const c_void {
    // Not given away, so there is one of each.
    static NAMES: std::sync::OnceLock<[usize; 3]> = std::sync::OnceLock::new();
    let n = NAMES.get_or_init(|| ["AC Power", "Battery Power", "UPS Power"].map(|t| new_cf_string_from_str(t) as usize));
    let p = power();
    n[if p.mains { 0 } else if p.batteries.iter().all(|b| b.ups) { 2 } else { 1 }] as *const c_void
}
extern "C" fn time_remaining() -> f64 {
    const UNKNOWN: f64 = -1.0;
    const UNLIMITED: f64 = -2.0;
    let p = power();
    if p.mains {
        return UNLIMITED;
    }
    let (now, use_): (i64, i64) = p.batteries.iter().fold((0, 0), |a, b| (a.0 + b.now, a.1 - b.current.min(0)));
    if use_ > 0 { now as f64 * 3600.0 / use_ as f64 } else { UNKNOWN }
}
extern "C" fn battery_warning() -> i32 {
    let p = power();
    let least = p.batteries.iter().map(|b| b.percent).min().unwrap_or(100);
    match least {
        _ if p.mains => 1,
        // Final, early and none, as macOS warns: ten minutes or a fifth left.
        n if n <= 5 => 3,
        n if n <= 20 => 2,
        _ => 1,
    }
}
extern "C" fn adapter() -> *mut c_void {
    let p = power();
    if !p.mains || p.batteries.is_empty() {
        return std::ptr::null_mut();
    }
    let mut about = vec![("IsWireless", yes_no(false))];
    let supplies = std::fs::read_dir("/sys/class/power_supply").into_iter().flatten().flatten();
    for at in supplies.map(|e| e.path()) {
        let n = |k: &str| std::fs::read_to_string(at.join(k)).ok().and_then(|t| t.trim().parse::<i64>().ok());
        if n("online").unwrap_or(0) != 0 && n("current_max").unwrap_or(0) > 0 {
            let (v, a) = (n("voltage_now").unwrap_or(0) / 1000, n("current_max").unwrap_or(0) / 1000);
            about.extend([("Watts", number(v * a / 1_000_000)), ("Voltage", number(v)), ("Current", number(a))]);
            break;
        }
    }
    dictionary(about)
}

/// One who wants to know of changes: what to call, and whether only of the charger.
struct Ear {
    callback: usize,
    info: usize,
    limited: bool,
    source: usize,
}
static LISTENING: Mutex<Vec<usize>> = Mutex::new(Vec::new());

fn source(perform: usize, info: *mut c_void, release: usize) -> *mut c_void {
    // version, info, retain, release, description, equal, hash, schedule, cancel, perform
    let context = [0, info as usize, 0, release, 0, 0, 0, 0, 0, perform];
    crate::runloop::cf_runloop_source_create(std::ptr::null(), 0, context.as_ptr().cast())
}
fn listen(callback: *const c_void, info: *mut c_void, limited: bool) -> *mut c_void {
    extern "C" fn tell(e: *mut c_void) {
        // SAFETY: the source's own, as long as there is one.
        let e = unsafe { &*e.cast::<Ear>() };
        call_c(e.callback, &[e.info as u64]);
    }
    extern "C" fn over(e: *mut c_void) {
        locked(&LISTENING).retain(|x| *x != e as usize);
        // SAFETY: its source is done with it, and it is in the list no more.
        drop(unsafe { Box::from_raw(e.cast::<Ear>()) });
    }
    if callback.is_null() {
        return std::ptr::null_mut();
    }
    let e = Box::into_raw(Box::new(Ear { callback: callback as usize, info: info as usize, limited, source: 0 }));
    let s = source(tell as *const () as usize, e.cast(), over as *const () as usize);
    // SAFETY: not known to anybody else yet.
    unsafe { (*e).source = s as usize };
    locked(&LISTENING).push(e as usize);
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = std::thread::Builder::new().name("power-sources".into()).spawn(watch);
    });
    s
}
extern "C" fn listen_all(callback: *const c_void, info: *mut c_void) -> *mut c_void {
    listen(callback, info, false)
}
extern "C" fn listen_limited(callback: *const c_void, info: *mut c_void) -> *mut c_void {
    listen(callback, info, true)
}
extern "C" {
    fn socket(domain: c_int, kind: c_int, protocol: c_int) -> c_int;
    fn bind(fd: c_int, at: *const u8, size: u32) -> c_int;
    fn recv(fd: c_int, to: *mut c_void, size: usize, flags: c_int) -> isize;
    fn prctl(option: c_int, value: u64, a3: u64, a4: u64, a5: u64) -> c_int;
}
/// Hears of every change of a device from the kernel, and passes on those of power.
fn watch() {
    const AF_NETLINK: c_int = 16;
    const SOCK_DGRAM_CLOEXEC: c_int = 2 | 0o2_000_000;
    const KOBJECT_UEVENT: c_int = 15;
    // SAFETY: a socket of our own; the address is a `sockaddr_nl` for the kernel's group.
    let fd = unsafe { socket(AF_NETLINK, SOCK_DGRAM_CLOEXEC, KOBJECT_UEVENT) };
    let at: [u32; 3] = [AF_NETLINK as u32, 0, 1];
    if fd < 0 || unsafe { bind(fd, at.as_ptr().cast(), 12) } != 0 {
        return;
    }
    let mut last = power();
    let mut b = [0u8; 8192];
    loop {
        // SAFETY: room for the whole message.
        let n = unsafe { recv(fd, b.as_mut_ptr().cast(), b.len(), 0) };
        if n <= 0 {
            continue;
        }
        if !b[..n as usize].split(|&c| c == 0).any(|l| l == b"SUBSYSTEM=power_supply") {
            continue;
        }
        let now = power();
        let charger = now.mains != last.mains;
        if now == last {
            continue;
        }
        last = now;
        for e in locked(&LISTENING).iter() {
            // SAFETY: none is freed while it is in the list.
            let e = unsafe { &*(*e as *const Ear) };
            if charger || !e.limited {
                crate::runloop::cf_runloop_source_signal(e.source as *mut c_void);
            }
        }
    }
}

// ---------------------------------------------------------------- Staying awake

/// A lock of the login manager's. It lasts until this is dropped or the app is gone, however
/// it goes: its holder waits for our end of a pipe to close.
pub struct Inhibitor(Child);
impl Inhibitor {
    pub fn new(what: &str, why: &str, mode: &str) -> Option<Self> {
        let who = std::env::args().next().map(|a| a.rsplit('/').next().unwrap_or("").to_owned()).unwrap_or_default();
        let c = Command::new("systemd-inhibit")
            .args([format!("--what={what}"), format!("--who={who}"), format!("--why={why}"), format!("--mode={mode}"), "cat".into()])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        Some(Self(c))
    }
}
impl Drop for Inhibitor {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}
struct Assertion {
    kind: String,
    why: String,
    uses: u32,
    held: Option<Inhibitor>,
}
impl Assertion {
    fn hold(&mut self, on: bool) -> bool {
        if !on {
            self.held = None;
        } else if self.held.is_none() {
            // The desktop locks, blanks and suspends when nobody does anything: that is what
            // "idle" is, for the display as for the computer.
            let what = if self.kind == "PreventSystemSleep" { "idle:sleep" } else { "idle" };
            self.held = Inhibitor::new(what, &self.why, "block");
            return self.held.is_some();
        }
        true
    }
}
static ASSERTIONS: Mutex<Option<HashMap<u32, Assertion>>> = Mutex::new(None);
static NEXT: AtomicU32 = AtomicU32::new(1);

fn assert_that(kind: *const c_void, on: bool, why: *const c_void, id: *mut u32) -> i32 {
    let Some(kind) = crate::cf_extra::cf_string_to_rust(kind) else { return BAD_ARGUMENT };
    if id.is_null() {
        return BAD_ARGUMENT;
    }
    let mut a = Assertion { kind, why: crate::cf_extra::cf_string_to_rust(why).unwrap_or_default(), uses: 1, held: None };
    if !a.hold(on) {
        return NO_RESOURCES;
    }
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    locked(&ASSERTIONS).get_or_insert_default().insert(n, a);
    // SAFETY: the caller's variable.
    unsafe { *id = n };
    SUCCESS
}
const LEVEL_ON: u32 = 255;
extern "C" fn assertion_named(kind: *const c_void, level: u32, why: *const c_void, id: *mut u32) -> i32 {
    assert_that(kind, level == LEVEL_ON, why, id)
}
extern "C" fn assertion_plain(kind: *const c_void, level: u32, id: *mut u32) -> i32 {
    assert_that(kind, level == LEVEL_ON, std::ptr::null(), id)
}
#[allow(clippy::too_many_arguments)]
extern "C" fn assertion_described(kind: *const c_void, name: *const c_void, _details: *const c_void, _readable: *const c_void, _bundle: *const c_void, timeout: f64, _action: *const c_void, id: *mut u32) -> i32 {
    let r = assert_that(kind, true, name, id);
    if r == SUCCESS && timeout > 0.0 {
        // SAFETY: written just now.
        let n = unsafe { *id };
        let _ = std::thread::Builder::new().spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs_f64(timeout));
            assertion_level(n, false);
        });
    }
    r
}
fn assertion_level(id: u32, on: bool) -> i32 {
    match locked(&ASSERTIONS).as_mut().and_then(|a| a.get_mut(&id)) {
        Some(a) => if a.hold(on) { SUCCESS } else { NO_RESOURCES },
        None => BAD_ARGUMENT,
    }
}
extern "C" fn assertion_set(id: u32, key: *const c_void, value: *const c_void) -> i32 {
    if crate::cf_extra::cf_string_to_rust(key).as_deref() != Some("AssertLevel") {
        return if locked(&ASSERTIONS).as_ref().is_some_and(|a| a.contains_key(&id)) { SUCCESS } else { BAD_ARGUMENT };
    }
    let mut n = 0i64;
    cf_number_get_value(value, 4, (&raw mut n).cast());
    assertion_level(id, n == LEVEL_ON as i64)
}
extern "C" fn assertion_retain(id: u32) {
    if let Some(a) = locked(&ASSERTIONS).as_mut().and_then(|a| a.get_mut(&id)) {
        a.uses += 1;
    }
}
extern "C" fn assertion_release(id: u32) -> i32 {
    let gone = {
        let mut all = locked(&ASSERTIONS);
        let Some(all) = all.as_mut() else { return BAD_ARGUMENT };
        let Some(a) = all.get_mut(&id) else { return BAD_ARGUMENT };
        a.uses -= 1;
        if a.uses == 0 { all.remove(&id) } else { None }
    };
    drop(gone);
    SUCCESS
}

// ---------------------------------------------------------------- Heat

/// How hot it is: 0 as usual, 1 warm, 2 so hot that it goes slower, 3 about to end.
fn heat_in(folder: &std::path::Path) -> u8 {
    let read = |p: std::path::PathBuf| std::fs::read_to_string(p).ok().map(|s| s.trim().to_owned());
    let of = |zone: std::path::PathBuf| {
        let number = |n: &str| read(zone.join(n))?.parse::<i64>().ok();
        let now = number("temp")?;
        // Where it is too hot to go on, which a zone without one does not say.
        let end = (0..12).filter(|i| read(zone.join(format!("trip_point_{i}_type"))).is_some_and(|t| t == "critical")).find_map(|i| number(&format!("trip_point_{i}_temp"))).filter(|t| *t > 40_000)?;
        const DEGREES: i64 = 1000;
        Some(match end - now {
            ..=2_000 => 3,
            ..=8_000 => 2,
            left if left <= 14 * DEGREES => 1,
            _ => 0,
        })
    };
    std::fs::read_dir(folder).into_iter().flatten().flatten().filter_map(|z| of(z.path())).max().unwrap_or(0)
}
pub fn heat() -> u8 {
    heat_in(std::path::Path::new("/sys/class/thermal"))
}
const NOT_FOUND: i32 = 0xe000_02f0_u32 as i32;
extern "C" fn thermal_warning(out: *mut u32) -> i32 {
    let Some(out) = (unsafe { out.as_mut() }) else { return BAD_ARGUMENT };
    *out = match heat() {
        // Nothing was ever wrong, which has an answer of its own.
        0 => return NOT_FOUND,
        3 => 10,
        _ => 5,
    };
    SUCCESS
}
/// What the processors are held to: nothing was said of it, as on most Macs.
extern "C" fn processor_limits(out: *mut *mut c_void) -> i32 {
    if !out.is_null() {
        unsafe { *out = std::ptr::null_mut() };
    }
    NOT_FOUND
}

// ---------------------------------------------------------------- Going to sleep and waking

/// Where a driver's news goes: a run loop, a queue, or both.
struct Port {
    source: AtomicUsize,
    queue: AtomicUsize,
    waiting: Mutex<Vec<News>>,
}
#[derive(Clone, Copy)]
struct News {
    callback: usize,
    info: usize,
    from: u32,
    what: u32,
    id: usize,
}
extern "C" fn port_new(_: u32) -> *mut c_void {
    let p = Box::into_raw(Box::new(Port { source: AtomicUsize::new(0), queue: AtomicUsize::new(0), waiting: Mutex::default() }));
    // SAFETY: made just now.
    unsafe { (*p).source.store(source(deliver as *const () as usize, p.cast(), 0) as usize, Ordering::Release) };
    p.cast()
}
extern "C" fn port_source(p: *mut c_void) -> *mut c_void {
    // SAFETY: a port made above.
    unsafe { p.cast::<Port>().as_ref() }.map_or(std::ptr::null_mut(), |p| p.source.load(Ordering::Acquire) as *mut c_void)
}
extern "C" fn port_queue(p: *mut c_void, queue: *mut c_void) {
    // SAFETY: as above.
    if let Some(p) = unsafe { p.cast::<Port>().as_ref() } {
        p.queue.store(queue as usize, Ordering::Release);
    }
}
extern "C" fn port_end(p: *mut c_void) {
    locked(&SLEEPERS).retain(|s| s.port != p as usize);
    // News may be on its way to it, so what is left of a port stays.
    let s = port_source(p);
    if !s.is_null() {
        // SAFETY: a port made above.
        unsafe { &*p.cast::<Port>() }.source.store(0, Ordering::Release);
        crate::runloop::cf_runloop_source_invalidate(s);
        crate::sysctl::cf_release(s);
    }
}
extern "C" fn deliver(p: *mut c_void) {
    // SAFETY: as above.
    let Some(p) = (unsafe { p.cast::<Port>().as_ref() }) else { return };
    let news = std::mem::take(&mut *locked(&p.waiting));
    for n in news {
        call_c(n.callback, &[n.info as u64, n.from as u64, n.what as u64, n.id as u64]);
    }
}
fn send(port: usize, n: News) {
    let at = port as *mut c_void;
    // SAFETY: ports are kept.
    let Some(p) = (unsafe { at.cast::<Port>().as_ref() }) else { return };
    locked(&p.waiting).push(n);
    match p.queue.load(Ordering::Acquire) {
        0 => crate::runloop::cf_runloop_source_signal(port_source(at)),
        q => crate::queues::dispatch_async_f(q as *mut c_void, at, deliver),
    }
}
/// Tells a port's app something of a device.
pub fn tell(port: usize, callback: usize, info: usize, from: u32, what: u32) {
    if callback != 0 && port != 0 {
        send(port, News { callback, info, from, what, id: 0 });
    }
}
struct Sleeper {
    id: u32,
    port: usize,
    callback: usize,
    info: usize,
}
static SLEEPERS: Mutex<Vec<Sleeper>> = Mutex::new(Vec::new());
/// Keeps the computer up for the moment apps need before it sleeps.
static DELAY: Mutex<Option<Inhibitor>> = Mutex::new(None);
/// The notices apps have yet to answer.
static UNANSWERED: Mutex<Vec<usize>> = Mutex::new(Vec::new());
const WILL_SLEEP: u32 = 0xe000_0280;
const WILL_WAKE: u32 = 0xe000_0320;
const AWAKE: u32 = 0xe000_0300;

/// Called from a thread of its own with whether the computer goes to sleep.
type Told = fn(bool);
static ALSO: Mutex<Vec<Told>> = Mutex::new(Vec::new());
/// Has a function told of sleep and waking.
pub fn on_sleep(f: Told) {
    locked(&ALSO).push(f);
    watch_sleep();
}
fn slept(asleep: bool) {
    for f in locked(&ALSO).clone() {
        f(asleep);
    }
    static NOTICE: AtomicUsize = AtomicUsize::new(1);
    if asleep {
        let mut waiting = locked(&UNANSWERED);
        for s in locked(&SLEEPERS).iter() {
            let id = NOTICE.fetch_add(1, Ordering::Relaxed);
            waiting.push(id);
            send(s.port, News { callback: s.callback, info: s.info, from: s.id, what: WILL_SLEEP, id });
        }
        if waiting.is_empty() {
            drop(waiting);
            *locked(&DELAY) = None;
        }
    } else {
        locked(&UNANSWERED).clear();
        for s in locked(&SLEEPERS).iter() {
            for what in [WILL_WAKE, AWAKE] {
                send(s.port, News { callback: s.callback, info: s.info, from: s.id, what, id: 0 });
            }
        }
        *locked(&DELAY) = Inhibitor::new("sleep", "Getting ready to sleep", "delay");
    }
}
extern "C" fn may_sleep(_: u32, id: isize) -> i32 {
    let mut waiting = locked(&UNANSWERED);
    waiting.retain(|&w| w != id as usize);
    if waiting.is_empty() {
        drop(waiting);
        *locked(&DELAY) = None;
    }
    SUCCESS
}
/// Listens to the login manager.
fn watch_sleep() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = std::thread::Builder::new().name("sleep-watch".into()).spawn(|| {
            use std::os::unix::process::CommandExt;
            let mut c = Command::new("gdbus");
            c.args(["monitor", "--system", "--dest", "org.freedesktop.login1", "--object-path", "/org/freedesktop/login1"]);
            c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
            const SET_DEATH_SIGNAL: c_int = 1;
            const SIGTERM: u64 = 15;
            // SAFETY: only a call to the kernel, so that the listener does not outlive us.
            unsafe {
                c.pre_exec(|| {
                    prctl(SET_DEATH_SIGNAL, SIGTERM, 0, 0, 0);
                    Ok(())
                })
            };
            let Ok(mut c) = c.spawn() else { return };
            *locked(&DELAY) = Inhibitor::new("sleep", "Getting ready to sleep", "delay");
            for l in BufReader::new(c.stdout.take().unwrap()).lines().map_while(Result::ok) {
                if let Some(asleep) = sleep_in(&l) {
                    slept(asleep);
                }
            }
            let _ = c.wait();
        });
    });
}
/// What a line of the listener's says of sleep.
fn sleep_in(line: &str) -> Option<bool> {
    line.split_once("Manager.PrepareForSleep (").map(|l| l.1.starts_with("true"))
}
extern "C" fn sleep_register(info: *mut c_void, port: *mut *mut c_void, callback: *const c_void, notifier: *mut u32) -> u32 {
    if port.is_null() || callback.is_null() {
        return 0;
    }
    static ID: AtomicU32 = AtomicU32::new(0x5001);
    let (id, p) = (ID.fetch_add(1, Ordering::Relaxed), port_new(0));
    locked(&SLEEPERS).push(Sleeper { id, port: p as usize, callback: callback as usize, info: info as usize });
    // SAFETY: the caller's variables.
    unsafe {
        *port = p;
        if !notifier.is_null() {
            *notifier = id;
        }
    }
    watch_sleep();
    id
}
extern "C" fn sleep_deregister(notifier: *mut u32) -> i32 {
    if notifier.is_null() {
        return BAD_ARGUMENT;
    }
    // SAFETY: the caller's variable.
    let id = unsafe { std::mem::take(&mut *notifier) };
    locked(&SLEEPERS).retain(|s| s.id != id);
    SUCCESS
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    type P = *const c_void;
    let all: [(&'static str, P); 25] = [
        ("_IOPSCopyPowerSourcesInfo", copy_sources as P),
        ("_IOPSCopyPowerSourcesList", sources_list as P),
        ("_IOPSGetPowerSourceDescription", source_description as P),
        ("_IOPSGetProvidingPowerSourceType", providing as P),
        ("_IOPSGetTimeRemainingEstimate", time_remaining as P),
        ("_IOPSGetBatteryWarningLevel", battery_warning as P),
        ("_IOPSCopyExternalPowerAdapterDetails", adapter as P),
        ("_IOPSNotificationCreateRunLoopSource", listen_all as P),
        ("_IOPSCreateLimitedPowerNotification", listen_limited as P),
        ("_IOPMAssertionCreate", assertion_plain as P),
        ("_IOPMAssertionCreateWithName", assertion_named as P),
        ("_IOPMAssertionCreateWithDescription", assertion_described as P),
        ("_IOPMAssertionSetProperty", assertion_set as P),
        ("_IOPMAssertionRetain", assertion_retain as P),
        ("_IOPMGetThermalWarningLevel", thermal_warning as P),
        ("_IOPMCopyCPUPowerStatus", processor_limits as P),
        ("_IOPMAssertionRelease", assertion_release as P),
        ("_IONotificationPortCreate", port_new as P),
        ("_IONotificationPortDestroy", port_end as P),
        ("_IONotificationPortGetRunLoopSource", port_source as P),
        ("_IONotificationPortSetDispatchQueue", port_queue as P),
        ("_IORegisterForSystemPower", sleep_register as P),
        ("_IODeregisterForSystemPower", sleep_deregister as P),
        ("_IOAllowPowerChange", may_sleep as P),
        // Sleep the user asked for cannot be refused, only that of an idle computer, which
        // is asked for by what keeps it awake.
        ("_IOCancelPowerChange", may_sleep as P),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_battery_is_read_in_charge_or_energy() {
        let d = std::env::temp_dir().join(format!("oc-power-{}", std::process::id()));
        let write = |n: &str, t: &str| {
            std::fs::create_dir_all(d.join(n)).unwrap();
            std::fs::write(d.join(n).join("uevent"), t).unwrap();
        };
        write("AC", "POWER_SUPPLY_TYPE=Mains\nPOWER_SUPPLY_ONLINE=0\n");
        write("BAT0", "POWER_SUPPLY_TYPE=Battery\nPOWER_SUPPLY_STATUS=Discharging\nPOWER_SUPPLY_VOLTAGE_NOW=10000000\nPOWER_SUPPLY_ENERGY_NOW=40000000\nPOWER_SUPPLY_ENERGY_FULL=50000000\nPOWER_SUPPLY_POWER_NOW=20000000\nPOWER_SUPPLY_CAPACITY=80\n");
        write("mouse", "POWER_SUPPLY_TYPE=Battery\nPOWER_SUPPLY_SCOPE=Device\nPOWER_SUPPLY_CAPACITY=10\n");
        let p = power_in(&d);
        std::fs::remove_dir_all(&d).unwrap();
        assert!(!p.mains);
        assert_eq!(p.batteries.len(), 1);
        let b = &p.batteries[0];
        assert_eq!((b.percent, b.now, b.full, b.current), (80, 4000, 5000, -2000));
        assert_eq!((b.minutes(false), b.minutes(true)), (120, -1));
    }
    #[test]
    fn heat_is_told_by_how_near_the_end_is() {
        let d = std::env::temp_dir().join(format!("oc-heat-{}", std::process::id()));
        let write = |n: &str, t: &str| {
            std::fs::create_dir_all(d.join("a")).unwrap();
            std::fs::write(d.join("a").join(n), t).unwrap();
        };
        write("trip_point_0_type", "passive");
        write("trip_point_1_type", "critical");
        write("trip_point_1_temp", "100000");
        let at = |t: &str| {
            write("temp", t);
            heat_in(&d)
        };
        assert_eq!(["70000", "88000", "93000", "99000"].map(at), [0, 1, 2, 3]);
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn without_a_battery_it_is_the_mains() {
        assert!(power_in(std::path::Path::new("/nonexistent")).mains);
    }
    #[test]
    fn sleep_is_told_from_other_news() {
        assert_eq!(sleep_in("/org/freedesktop/login1: org.freedesktop.login1.Manager.PrepareForSleep (true,)"), Some(true));
        assert_eq!(sleep_in("/org/freedesktop/login1: org.freedesktop.login1.Manager.PrepareForSleep (false,)"), Some(false));
        assert_eq!(sleep_in("/org/freedesktop/login1: org.freedesktop.login1.Manager.SessionNew ('3', objectpath '/x')"), None);
    }
}
