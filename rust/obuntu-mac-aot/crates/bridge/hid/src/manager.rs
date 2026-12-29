//! `IOHIDManager`, `IOHIDDevice`, `IOHIDElement` and `IOHIDValue`.
//!
//! Every device is told of; whether one may be opened is the system's to say, and an app is
//! told when it may not. Not provided: queues of values, and devices by their IOKit service.

use crate::descriptor::{Descriptor, Element, Kind};
use crate::devices::{self, About, Port};
use obuntu_abi_darwin::guest_call::call_c;
use obuntu_abi_darwin::{mach_ipc, runloop};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::blocks::{block_release, host_block};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

const MANAGER: &str = "OBHIDManager";
const DEVICE: &str = "OBHIDDevice";
const ELEMENT: &str = "OBHIDElement";
const VALUE: &str = "OBHIDValue";
const TYPES: [(&str, usize); 4] = [(MANAGER, 320), (DEVICE, 321), (ELEMENT, 322), (VALUE, 323)];

const DONE: i32 = 0;
const FAILED: i32 = 0xe000_02bc_u32 as i32;
const NO_DEVICE: i32 = 0xe000_02c0_u32 as i32;
const BAD_ARGUMENT: i32 = 0xe000_02c2_u32 as i32;
const NOT_OPEN: i32 = 0xe000_02cd_u32 as i32;
const NOT_PERMITTED: i32 = 0xe000_02e2_u32 as i32;
const TOO_SMALL: i32 = 0xe000_02db_u32 as i32;
fn code(e: &std::io::Error) -> i32 {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => NOT_PERMITTED,
        std::io::ErrorKind::NotFound => NO_DEVICE,
        _ => FAILED,
    }
}

/// A run loop and its mode.
type Loop = std::sync::Arc<runloop::Attached>;
/// A function of an app's, and what it wants back.
type Hears = Option<(usize, u64)>;

#[derive(Default)]
struct Device {
    about: About,
    descriptor: Arc<Descriptor>,
    port: Option<Arc<Port>>,
    opened: usize,
    loops: Vec<Loop>,
    /// Where an app wants its reports, and how long that is.
    report: Option<(usize, usize, usize, u64)>,
    value: Hears,
    removed: Hears,
    /// By element: its number, or its bytes when it has many, and when it came.
    last: HashMap<usize, (i64, Vec<u8>, u64)>,
    elements: Vec<Held>,
    properties: Held,
}
#[derive(Default)]
struct Manager {
    /// Which devices, if it was said: any of these, or all.
    wants: Option<Vec<Held>>,
    loops: Vec<Loop>,
    is_open: bool,
    found: Hears,
    lost: Hears,
    value: Hears,
    known: Vec<Held>,
    told: Vec<usize>,
}
#[derive(Default)]
struct Part {
    device: Weak,
    index: usize,
    element: Option<Element>,
}
#[derive(Default)]
struct Value {
    element: Held,
    number: i64,
    bytes: Vec<u8>,
    at: u64,
}

fn on_loop(l: &Loop, f: impl Fn() + Send + Sync + 'static) {
    let b = host_block(0, move |_| pooled(&f));
    l.bring(b);
    block_release(b);
}
fn schedule(loops: &mut Vec<Loop>, l: Id, mode: Id) {
    if !l.is_null() && !loops.iter().any(|x| x.is(l, mode)) {
        loops.push(runloop::attach(l, mode).into());
    }
}

// ---------------------------------------------------------------- The devices there are

fn class_folder() -> &'static Mutex<PathBuf> {
    static F: OnceLock<Mutex<PathBuf>> = OnceLock::new();
    F.get_or_init(|| Mutex::new("/sys/class/hidraw".into()))
}
fn there() -> &'static Mutex<Vec<Held>> {
    static D: OnceLock<Mutex<Vec<Held>>> = OnceLock::new();
    D.get_or_init(Default::default)
}
fn managers() -> &'static Mutex<Vec<Weak>> {
    static M: OnceLock<Mutex<Vec<Weak>>> = OnceLock::new();
    M.get_or_init(Default::default)
}
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
/// The devices there are now: one object for each, for as long as it is there.
fn present() -> Vec<Held> {
    // One looks at a time, so that a device never has two objects.
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = lock(&TURN);
    let now = devices::all(&lock(class_folder()).clone());
    let old = lock(there()).clone();
    let same = |a: &About| old.iter().find(|o| with::<Device, _>(o.get(), |d| d.about == *a)).cloned();
    let new: Vec<Held> = now
        .into_iter()
        .map(|a| {
            same(&a).unwrap_or_else(|| {
                let descriptor = Arc::new(Descriptor::read(&a.descriptor));
                let properties = Held::new(properties(&a, &descriptor));
                Held::new(make(class(DEVICE), Device { about: a, descriptor, properties, ..Default::default() }))
            })
        })
        .collect();
    let before = std::mem::replace(&mut *lock(there()), new.clone());
    for o in before.iter().filter(|o| !new.iter().any(|n| n.get() == o.get())) {
        gone(o.get());
    }
    new
}
fn gone(device: Id) {
    let (port, removed, loops) = with::<Device, _>(device, |d| (d.port.take(), d.removed.take(), d.loops.clone()));
    drop(port);
    if let (Some((f, context)), Some(l)) = (removed, loops.first()) {
        let device = Held::new(device);
        on_loop(l, move || {
            call_c(f, &[context, DONE as u64, device.get() as u64]);
        });
    }
}
fn watch() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        devices::watch(std::path::Path::new("/dev"), "hidraw", || {
            // What the system says of a new one takes a moment to be there.
            std::thread::sleep(std::time::Duration::from_millis(200));
            pooled(look_again);
        });
    });
}
fn look_again() {
    let all: Vec<Held> = {
        let mut m = lock(managers());
        m.retain(|m| !m.is_gone());
        m.iter().map(Weak::held).collect()
    };
    all.iter().filter(|m| !m.get().is_null()).for_each(|m| refresh(m.get()));
}

fn number(n: i64) -> Id {
    send(class("NSNumber"), "numberWithLongLong:", &[n as usize])
}
fn table(all: Vec<(&str, Id)>) -> Id {
    let t = send(class("NSMutableDictionary"), "dictionary", &[]);
    for (k, v) in all.into_iter().filter(|x| !x.1.is_null()) {
        send(t, "setObject:forKey:", &[v as usize, text(k) as usize]);
    }
    t
}
fn properties(a: &About, d: &Descriptor) -> Id {
    let uses = d.uses();
    let (page, usage) = uses.first().copied().unwrap_or_default();
    let pairs = uses.iter().map(|u| table(vec![("DeviceUsagePage", number(u.0 as i64)), ("DeviceUsage", number(u.1 as i64))])).collect();
    let words = |s: &str| if s.is_empty() { NIL } else { text(s) };
    table(vec![
        ("VendorID", number(a.vendor as i64)),
        ("ProductID", number(a.product as i64)),
        ("VersionNumber", number(a.version as i64)),
        ("LocationID", number(a.location as i64)),
        ("CountryCode", number(0)),
        ("Transport", words(a.transport)),
        ("Product", words(&a.name)),
        ("Manufacturer", words(&a.maker)),
        ("SerialNumber", words(&a.serial)),
        ("PrimaryUsagePage", number(page as i64)),
        ("PrimaryUsage", number(usage as i64)),
        ("DeviceUsagePairs", array(pairs)),
        ("MaxInputReportSize", number(d.longest(Kind::Input).max(1) as i64)),
        ("MaxOutputReportSize", number(d.longest(Kind::Output).max(1) as i64)),
        ("MaxFeatureReportSize", number(d.longest(Kind::Feature).max(1) as i64)),
        ("ReportDescriptor", send(class("NSData"), "dataWithBytes:length:", &[a.descriptor.as_ptr() as usize, a.descriptor.len()])),
    ])
}
/// Whether something with these properties is what a dictionary wants.
fn fits(has: Id, wants: Id) -> bool {
    let same = |a: Id, b: Id| !a.is_null() && asks(a, "isEqual:", &[b as usize]);
    let of = |t: Id, k: &str| send(t, "objectForKey:", &[text(k) as usize]);
    let pairs = list(of(has, "DeviceUsagePairs"));
    // Each of the pairs has both.
    let one_of = |want: Id| pairs.iter().any(|p| ["DeviceUsagePage", "DeviceUsage"].iter().all(|k| of(want, k).is_null() || same(of(*p, k), of(want, k))));
    list(send(wants, "allKeys", &[])).into_iter().filter_map(string).all(|k| match k.as_str() {
        "DeviceUsagePage" | "DeviceUsage" => one_of(wants),
        "DeviceUsagePairs" => list(of(wants, &k)).into_iter().any(one_of),
        // Of the service, which all of these are.
        "IOProviderClass" => string(of(wants, &k)).is_some_and(|c| c == "IOHIDDevice" || c == "IOService"),
        k => same(of(has, k), of(wants, k)),
    })
}

// ---------------------------------------------------------------- What a device says

fn open_device(o: Id) -> i32 {
    let (port, d, node) = with::<Device, _>(o, |d| (d.port.clone(), d.descriptor.clone(), d.about.node.clone()));
    if port.is_none() {
        match Port::open(&node, &d) {
            Err(e) => return code(&e),
            Ok(p) => {
                let p = Arc::new(p);
                with::<Device, _>(o, |d| d.port = Some(p.clone()));
                let (weak, longest) = (Weak::new(o), d.longest(Kind::Input));
                let port = Arc::downgrade(&p);
                let work = move || {
                    // It listens for as long as the device is open.
                    while let Some(p) = port.upgrade() {
                        const A_WHILE: i32 = 250;
                        match p.next(longest, A_WHILE) {
                            Ok(None) => {}
                            Ok(Some((report, data))) => pooled(|| heard(&weak.held(), report, data)),
                            Err(_) => return,
                        }
                    }
                };
                if obuntu_abi_darwin::gs_tls::spawn_named("input device", work).is_err() {
                    with::<Device, _>(o, |d| d.port = None);
                    return FAILED;
                }
            }
        }
    }
    with::<Device, _>(o, |d| d.opened += 1);
    DONE
}
fn close_device(o: Id) -> i32 {
    with::<Device, _>(o, |d| {
        if d.opened == 0 {
            return NOT_OPEN;
        }
        d.opened -= 1;
        if d.opened == 0 {
            d.port = None;
        }
        DONE
    })
}
const MOST_WAITING: usize = 1024;
fn heard(device: &Held, report: u8, data: Vec<u8>) {
    let o = device.get();
    if o.is_null() {
        return;
    }
    let at = mach_ipc::mach_absolute_time();
    let d = with::<Device, _>(o, |d| d.descriptor.clone());
    let body = &data[d.numbered as usize..];
    let new: Vec<(usize, i64, Vec<u8>)> = d.values(Kind::Input, report, body).into_iter().map(|(i, n)| (i, n, bytes_of(&d.elements[i], body))).collect();
    const RELATIVE: u32 = 4;
    let (changed, loops, to_report, to_value) = with::<Device, _>(o, |s| {
        let changed: Vec<_> = new
            .into_iter()
            .filter(|(i, n, b)| {
                let old = s.last.insert(*i, (*n, b.clone(), at));
                // Of what was never heard of, only what is pressed is news.
                old.map_or(*n != 0, |(m, c, _)| m != *n || c != *b) || d.elements[*i].flags & RELATIVE != 0 && *n != 0
            })
            .collect();
        (changed, s.loops.clone(), s.report, s.value)
    });
    static WAITING: AtomicUsize = AtomicUsize::new(0);
    if WAITING.load(Ordering::Acquire) > MOST_WAITING {
        // Nobody listens any more.
        return;
    }
    let later = |l: &Loop, f: Box<dyn Fn() + Send + Sync>| {
        WAITING.fetch_add(1, Ordering::AcqRel);
        on_loop(l, move || {
            WAITING.fetch_sub(1, Ordering::AcqRel);
            f();
        });
    };
    if let (Some((buffer, room, f, context)), Some(l)) = (to_report, loops.first()) {
        let (device, data) = (device.clone(), data.clone());
        later(l, Box::new(move || {
            let n = data.len().min(room);
            unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), buffer as *mut u8, n) };
            call_c(f, &[context, DONE as u64, device.get() as u64, Kind::Input as u64, report as u64, buffer as u64, n as u64]);
        }));
    }
    let mut hears: Vec<(Loop, usize, u64)> = to_value.zip(loops.first()).map(|((f, c), l)| (l.clone(), f, c)).into_iter().collect();
    let all: Vec<Held> = lock(managers()).iter().map(Weak::held).collect();
    for m in all.iter().filter(|m| !m.get().is_null()) {
        let to = with::<Manager, _>(m.get(), |m| if m.known.iter().any(|d| d.get() == o) { m.value.zip(m.loops.first().cloned()) } else { None });
        hears.extend(to.map(|((f, c), l)| (l, f, c)));
    }
    if hears.is_empty() {
        return;
    }
    let elements = elements(o);
    for (index, n, bytes) in changed {
        let v = Held::new(make(class(VALUE), Value { element: elements[index].clone(), number: n, bytes, at }));
        for (l, f, context) in &hears {
            let (f, context, v, device) = (*f, *context, v.clone(), device.clone());
            later(l, Box::new(move || {
                call_c(f, &[context, DONE as u64, device.get() as u64, v.get() as u64]);
            }));
        }
    }
}
/// An element's own bytes of a report.
fn bytes_of(e: &Element, data: &[u8]) -> Vec<u8> {
    let whole = e.at % 8 == 0 && e.bits > 64;
    if whole { data.get(e.at / 8..(e.at + e.bits as usize).div_ceil(8)).unwrap_or_default().to_vec() } else { Vec::new() }
}
fn elements(device: Id) -> Vec<Held> {
    let (have, d) = with::<Device, _>(device, |d| (d.elements.clone(), d.descriptor.clone()));
    if have.len() == d.elements.len() {
        return have;
    }
    let new: Vec<Held> = d.elements.iter().enumerate().map(|(index, e)| Held::new(make(class(ELEMENT), Part { device: Weak::new(device), index, element: Some(e.clone()) }))).collect();
    with::<Device, _>(device, |d| {
        if d.elements.is_empty() {
            d.elements = new;
        }
        d.elements.clone()
    })
}

// ---------------------------------------------------------------- IOHIDManager

/// Finds what is new and what is gone, and tells.
fn refresh(o: Id) {
    let Some(wants) = with::<Manager, _>(o, |m| m.wants.clone()) else { return };
    let fits_one = |d: &Held| {
        let has = with::<Device, _>(d.get(), |d| d.properties.clone());
        wants.is_empty() || wants.iter().any(|w| fits(has.get(), w.get()))
    };
    let now: Vec<Held> = present().into_iter().filter(fits_one).collect();
    let (new, lost, is_open, loops) = with::<Manager, _>(o, |m| {
        let new: Vec<Held> = now.iter().filter(|d| !m.known.iter().any(|k| k.get() == d.get())).cloned().collect();
        let lost: Vec<Held> = m.known.iter().filter(|k| !now.iter().any(|d| d.get() == k.get())).cloned().collect();
        m.known = now.clone();
        (new, lost, m.is_open, m.loops.clone())
    });
    for d in &new {
        with::<Device, _>(d.get(), |d| {
            let new = loops.iter().filter(|l| !d.loops.iter().any(|x| std::sync::Arc::ptr_eq(x, l))).cloned().collect::<Vec<_>>();
            d.loops.extend(new);
        });
        if is_open {
            open_device(d.get());
        }
    }
    let Some(l) = loops.first() else { return };
    let tell = |f: usize, context: u64, d: Held| {
        let m = Held::new(o);
        on_loop(l, move || {
            call_c(f, &[context, DONE as u64, m.get() as u64, d.get() as u64]);
        });
    };
    let (found, news) = with::<Manager, _>(o, |m| {
        let news: Vec<Held> = if m.found.is_some() { now.iter().filter(|d| !m.told.contains(&(d.get() as usize))).cloned().collect() } else { Vec::new() };
        m.told.extend(news.iter().map(|d| d.get() as usize));
        m.told.retain(|t| now.iter().any(|d| d.get() as usize == *t));
        (m.found, news)
    });
    if let Some((f, context)) = found {
        news.into_iter().for_each(|d| tell(f, context, d));
    }
    if let Some((f, context)) = with::<Manager, _>(o, |m| m.lost) {
        lost.into_iter().for_each(|d| tell(f, context, d));
    }
}
extern "C" fn m_create(_: Id, _options: u32) -> Id {
    let m = objc_retain(make(class(MANAGER), Manager::default()));
    lock(managers()).push(Weak::new(m));
    watch();
    m
}
fn is_manager(o: Id) -> bool {
    is_a(o, MANAGER)
}
extern "C" fn m_open(o: Id, _options: u32) -> i32 {
    if !is_manager(o) {
        return BAD_ARGUMENT;
    }
    refresh(o);
    let was = with::<Manager, _>(o, |m| (std::mem::replace(&mut m.is_open, true), m.known.clone()));
    if !was.0 {
        // Those that may not be opened say so themselves.
        was.1.iter().for_each(|d| {
            open_device(d.get());
        });
    }
    DONE
}
extern "C" fn m_close(o: Id, _options: u32) -> i32 {
    if !is_manager(o) {
        return BAD_ARGUMENT;
    }
    let was = with::<Manager, _>(o, |m| (std::mem::replace(&mut m.is_open, false), m.known.clone()));
    if was.0 {
        was.1.iter().for_each(|d| {
            close_device(d.get());
        });
    }
    DONE
}
extern "C" fn m_match(o: Id, wants: Id) {
    if is_manager(o) {
        let all = if wants.is_null() { Vec::new() } else { vec![Held::new(wants)] };
        with::<Manager, _>(o, |m| m.wants = Some(all));
        refresh(o);
    }
}
extern "C" fn m_match_any(o: Id, wants: Id) {
    if is_manager(o) {
        let all = list(wants).into_iter().map(Held::new).collect();
        with::<Manager, _>(o, |m| m.wants = Some(all));
        refresh(o);
    }
}
extern "C" fn m_devices(o: Id) -> Id {
    if !is_manager(o) {
        return NIL;
    }
    refresh(o);
    let all: Vec<Id> = with::<Manager, _>(o, |m| m.known.iter().map(Held::get).collect());
    if all.is_empty() { NIL } else { objc_retain(send(class("NSSet"), "setWithArray:", &[array(all) as usize])) }
}
extern "C" fn m_schedule(o: Id, l: Id, mode: Id) {
    if is_manager(o) {
        let known = with::<Manager, _>(o, |m| {
            schedule(&mut m.loops, l, mode);
            m.known.clone()
        });
        known.iter().for_each(|d| d_schedule(d.get(), l, mode));
        refresh(o);
    }
}
extern "C" fn m_unschedule(o: Id, l: Id, mode: Id) {
    if is_manager(o) {
        let known = with::<Manager, _>(o, |m| {
            m.loops.retain(|x| !x.is(l, mode));
            m.known.clone()
        });
        known.iter().for_each(|d| d_unschedule(d.get(), l, mode));
    }
}
fn hears(f: usize, context: u64) -> Hears {
    (f != 0).then_some((f, context))
}
extern "C" fn m_found(o: Id, f: usize, context: u64) {
    if is_manager(o) {
        with::<Manager, _>(o, |m| m.found = hears(f, context));
        refresh(o);
    }
}
extern "C" fn m_lost(o: Id, f: usize, context: u64) {
    if is_manager(o) {
        with::<Manager, _>(o, |m| m.lost = hears(f, context));
    }
}
extern "C" fn m_value(o: Id, f: usize, context: u64) {
    if is_manager(o) {
        with::<Manager, _>(o, |m| m.value = hears(f, context));
    }
}

// ---------------------------------------------------------------- IOHIDDevice

fn is_device(o: Id) -> bool {
    is_a(o, DEVICE)
}
extern "C" fn d_create(_: Id, _service: u32) -> Id {
    // Services are not these devices' here.
    NIL
}
extern "C" fn d_open(o: Id, _options: u32) -> i32 {
    if is_device(o) { open_device(o) } else { BAD_ARGUMENT }
}
extern "C" fn d_close(o: Id, _options: u32) -> i32 {
    if is_device(o) { close_device(o) } else { BAD_ARGUMENT }
}
extern "C" fn d_property(o: Id, key: Id) -> Id {
    if !is_device(o) {
        return NIL;
    }
    let p = with::<Device, _>(o, |d| d.properties.clone());
    send(p.get(), "objectForKey:", &[key as usize])
}
extern "C" fn d_set_property(o: Id, key: Id, v: Id) -> bool {
    if !is_device(o) || key.is_null() || v.is_null() {
        return false;
    }
    let p = with::<Device, _>(o, |d| d.properties.clone());
    send(p.get(), "setObject:forKey:", &[v as usize, key as usize]);
    true
}
extern "C" fn d_conforms(o: Id, page: u32, usage: u32) -> bool {
    is_device(o) && with::<Device, _>(o, |d| d.descriptor.uses().contains(&(page, usage)))
}
extern "C" fn d_service(_: Id) -> u32 {
    0
}
extern "C" fn d_elements(o: Id, wants: Id, _options: u32) -> Id {
    if !is_device(o) {
        return NIL;
    }
    let fit = |e: &Id| {
        let Some(p) = part(*e) else { return false };
        let has = element_table(*e, &p);
        list(if wants.is_null() { NIL } else { send(wants, "allKeys", &[]) }).into_iter().all(|k| {
            let a = send(has, "objectForKey:", &[k as usize]);
            !a.is_null() && asks(a, "isEqual:", &[send(wants, "objectForKey:", &[k as usize]) as usize])
        })
    };
    objc_retain(array(elements(o).iter().map(Held::get).filter(fit).collect()))
}
extern "C" fn d_schedule(o: Id, l: Id, mode: Id) {
    if is_device(o) {
        with::<Device, _>(o, |d| schedule(&mut d.loops, l, mode));
    }
}
extern "C" fn d_unschedule(o: Id, l: Id, mode: Id) {
    if is_device(o) {
        with::<Device, _>(o, |d| d.loops.retain(|x| !x.is(l, mode)));
    }
}
extern "C" fn d_on_report(o: Id, buffer: usize, room: isize, f: usize, context: u64) {
    if is_device(o) {
        with::<Device, _>(o, |d| d.report = (f != 0 && buffer != 0).then_some((buffer, room.max(0) as usize, f, context)));
    }
}
extern "C" fn d_on_value(o: Id, f: usize, context: u64) {
    if is_device(o) {
        with::<Device, _>(o, |d| d.value = hears(f, context));
    }
}
extern "C" fn d_on_removal(o: Id, f: usize, context: u64) {
    if is_device(o) {
        with::<Device, _>(o, |d| d.removed = hears(f, context));
    }
}
fn kind(n: u32) -> Option<Kind> {
    [Kind::Input, Kind::Output, Kind::Feature].get(n as usize).copied()
}
fn port(o: Id) -> Result<Arc<Port>, i32> {
    if !is_device(o) {
        return Err(BAD_ARGUMENT);
    }
    with::<Device, _>(o, |d| d.port.clone()).ok_or(NOT_OPEN)
}
fn sent(o: Id, k: Kind, report: u8, data: &[u8]) -> i32 {
    match port(o).map(|p| p.send(k, report, data)) {
        Err(e) => e,
        Ok(Err(e)) => code(&e),
        Ok(Ok(())) => DONE,
    }
}
extern "C" fn d_set_report(o: Id, k: u32, report: isize, data: *const u8, n: isize) -> i32 {
    let (Some(k), false) = (kind(k), data.is_null() || n < 0) else { return BAD_ARGUMENT };
    sent(o, k, report as u8, unsafe { std::slice::from_raw_parts(data, n as usize) })
}
extern "C" fn d_get_report(o: Id, k: u32, report: isize, out: *mut u8, n: *mut isize) -> i32 {
    let (Some(k), false) = (kind(k), out.is_null() || n.is_null()) else { return BAD_ARGUMENT };
    let room = unsafe { *n }.max(0) as usize;
    match port(o).map(|p| p.ask(k, report as u8, room)) {
        Err(e) => e,
        Ok(Err(e)) => code(&e),
        Ok(Ok(b)) if b.len() > room => TOO_SMALL,
        Ok(Ok(b)) => {
            unsafe {
                std::ptr::copy_nonoverlapping(b.as_ptr(), out, b.len());
                *n = b.len() as isize;
            }
            DONE
        }
    }
}
extern "C" fn d_value(o: Id, element: Id, out: *mut Id) -> i32 {
    let (Some(p), true, false) = (part(element), is_device(o), out.is_null()) else { return BAD_ARGUMENT };
    let (Some(e), index) = (p.0, p.1) else { return BAD_ARGUMENT };
    if e.kind == Some(Kind::Feature) {
        let d = with::<Device, _>(o, |d| d.descriptor.clone());
        let b = match port(o).map(|p| p.ask(Kind::Feature, e.report, d.longest(Kind::Feature))) {
            Err(e) => return e,
            Ok(Err(e)) => return code(&e),
            Ok(Ok(b)) => b,
        };
        let body = b.get((e.report != 0) as usize..).unwrap_or_default();
        let n = d.values(Kind::Feature, e.report, body).into_iter().find(|v| v.0 == index).map_or(0, |v| v.1);
        with::<Device, _>(o, |s| s.last.insert(index, (n, bytes_of(&e, body), mach_ipc::mach_absolute_time())));
    }
    let (number, bytes, at) = with::<Device, _>(o, |d| d.last.get(&index).cloned()).unwrap_or_default();
    // The caller does not own it, so the element keeps it.
    let v = make(class(VALUE), Value { element: Held::new(element), number, bytes, at });
    obuntu_abi_foundation::props::store(element, "lastValue", obuntu_abi_foundation::props::Kind::Strong, v as u64);
    unsafe { *out = v };
    DONE
}
/// Sends numbers for elements of a device, those of a report together.
fn set_values(o: Id, all: Vec<(Id, Id)>) -> i32 {
    let d = with::<Device, _>(o, |d| d.descriptor.clone());
    let mut reports: Vec<(Kind, u8, Vec<u8>)> = Vec::new();
    for (element, value) in all {
        let Some((Some(e), index)) = part(element) else { return BAD_ARGUMENT };
        let Some(k) = e.kind.filter(|k| *k != Kind::Input) else { return BAD_ARGUMENT };
        let (n, bytes) = with::<Value, _>(value, |v| (v.number, v.bytes.clone()));
        let at = reports.iter().position(|r| (r.0, r.1) == (k, e.report)).unwrap_or_else(|| {
            // What was set before stays as it was.
            let mut b = vec![0; d.bits(k, e.report).div_ceil(8)];
            let old = with::<Device, _>(o, |s| s.last.clone());
            for (i, x) in d.elements.iter().enumerate().filter(|(_, x)| x.kind == Some(k) && x.report == e.report) {
                if let Some(v) = old.get(&i).filter(|_| !x.is_array()) {
                    d.put(i, v.0, &mut b);
                }
            }
            reports.push((k, e.report, b));
            reports.len() - 1
        });
        let b = &mut reports[at].2;
        if bytes.is_empty() {
            d.put(index, n, b);
        } else if let Some(to) = b.get_mut(e.at / 8..(e.at + e.bits as usize).div_ceil(8)) {
            let n = to.len().min(bytes.len());
            to[..n].copy_from_slice(&bytes[..n]);
        }
        with::<Device, _>(o, |s| s.last.insert(index, (n, bytes, mach_ipc::mach_absolute_time())));
    }
    // With its number in front, so that nothing in it is taken for that.
    let sends = |(k, r, b): &(Kind, u8, Vec<u8>)| if *r == 0 { sent(o, *k, 0, b) } else { sent(o, *k, *r, &[&[*r], &b[..]].concat()) };
    reports.iter().map(sends).find(|r| *r != DONE).unwrap_or(DONE)
}
extern "C" fn d_set_value(o: Id, element: Id, value: Id) -> i32 {
    if !is_device(o) || !is_a(value, VALUE) { BAD_ARGUMENT } else { set_values(o, vec![(element, value)]) }
}
extern "C" fn d_set_values(o: Id, all: Id) -> i32 {
    if !is_device(o) || all.is_null() {
        return BAD_ARGUMENT;
    }
    let pairs: Vec<(Id, Id)> = list(send(all, "allKeys", &[])).into_iter().map(|k| (k, send(all, "objectForKey:", &[k as usize]))).collect();
    if pairs.iter().any(|p| !is_a(p.1, VALUE)) { BAD_ARGUMENT } else { set_values(o, pairs) }
}

// ---------------------------------------------------------------- IOHIDElement

fn part(o: Id) -> Option<(Option<Element>, usize)> {
    is_a(o, ELEMENT).then(|| with::<Part, _>(o, |p| (p.element.clone(), p.index)))
}
fn cookie(index: usize) -> u32 {
    index as u32 + 1
}
fn element_table(o: Id, p: &(Option<Element>, usize)) -> Id {
    let had = obuntu_abi_foundation::props::load(o, "table") as Id;
    let (Some(e), true) = (&p.0, had.is_null()) else { return had };
    let flag = |b: bool| send(class("NSNumber"), "numberWithBool:", &[b as usize]);
    let mut all = vec![("ElementCookie", number(cookie(p.1) as i64)), ("Type", number(e.what as i64)), ("UsagePage", number(e.page as i64)), ("Usage", number(e.usage as i64))];
    match e.kind {
        None => all.push(("CollectionType", number(e.collection as i64))),
        Some(_) => all.extend([
            ("ReportID", number(e.report as i64)),
            ("ReportSize", number(e.bits as i64)),
            ("ReportCount", number(e.count as i64)),
            ("Size", number((e.bits * e.count) as i64)),
            ("Min", number(e.logical.0 as i64)),
            ("Max", number(e.logical.1 as i64)),
            ("ScaledMin", number(e.physical.0 as i64)),
            ("ScaledMax", number(e.physical.1 as i64)),
            ("Unit", number(e.unit as i64)),
            ("UnitExponent", number(e.exponent as i64)),
            ("IsArray", flag(e.is_array())),
            ("IsRelative", flag(e.flags & 4 != 0)),
            ("IsWrapping", flag(e.flags & 8 != 0)),
            ("IsNonLinear", flag(e.flags & 16 != 0)),
            ("HasPreferredState", flag(e.flags & 32 == 0)),
            ("HasNullState", flag(e.flags & 64 != 0)),
        ]),
    }
    let t = table(all);
    obuntu_abi_foundation::props::store(o, "table", obuntu_abi_foundation::props::Kind::Strong, t as u64);
    t
}
fn of<R: Default>(o: Id, f: impl FnOnce(&Element) -> R) -> R {
    part(o).and_then(|p| p.0).map(|e| f(&e)).unwrap_or_default()
}
extern "C" fn e_device(o: Id) -> Id {
    if part(o).is_none() { NIL } else { with::<Part, _>(o, |p| p.device.get()) }
}
extern "C" fn e_parent(o: Id) -> Id {
    let (up, device) = (of(o, |e| e.parent), e_device(o));
    match up {
        Some(i) if !device.is_null() => elements(device)[i].get(),
        _ => NIL,
    }
}
extern "C" fn e_children(o: Id) -> Id {
    let (Some((_, me)), device) = (part(o), e_device(o)) else { return NIL };
    if device.is_null() || of(o, |e| e.kind.is_some()) {
        return NIL;
    }
    let all = elements(device).into_iter().map(|e| e.get()).filter(|&e| of(e, |e| e.parent == Some(me))).collect();
    let a = array(all);
    obuntu_abi_foundation::props::store(o, "children", obuntu_abi_foundation::props::Kind::Strong, a as u64);
    a
}
extern "C" fn e_cookie(o: Id) -> u32 {
    part(o).map_or(0, |p| cookie(p.1))
}
extern "C" fn e_type(o: Id) -> u32 {
    of(o, |e| e.what)
}
extern "C" fn e_collection(o: Id) -> u32 {
    of(o, |e| e.collection)
}
extern "C" fn e_page(o: Id) -> u32 {
    of(o, |e| e.page)
}
extern "C" fn e_usage(o: Id) -> u32 {
    of(o, |e| e.usage)
}
extern "C" fn e_report(o: Id) -> u32 {
    of(o, |e| e.report as u32)
}
extern "C" fn e_size(o: Id) -> u32 {
    of(o, |e| e.bits)
}
extern "C" fn e_count(o: Id) -> u32 {
    of(o, |e| e.count)
}
extern "C" fn e_unit(o: Id) -> u32 {
    of(o, |e| e.unit)
}
extern "C" fn e_exponent(o: Id) -> u32 {
    of(o, |e| e.exponent)
}
extern "C" fn e_logical_min(o: Id) -> isize {
    of(o, |e| e.logical.0 as isize)
}
extern "C" fn e_logical_max(o: Id) -> isize {
    of(o, |e| e.logical.1 as isize)
}
extern "C" fn e_physical_min(o: Id) -> isize {
    of(o, |e| e.physical.0 as isize)
}
extern "C" fn e_physical_max(o: Id) -> isize {
    of(o, |e| e.physical.1 as isize)
}
extern "C" fn e_is_array(o: Id) -> bool {
    of(o, Element::is_array)
}
extern "C" fn e_is_relative(o: Id) -> bool {
    of(o, |e| e.flags & 4 != 0)
}
extern "C" fn e_is_wrapping(o: Id) -> bool {
    of(o, |e| e.flags & 8 != 0)
}
extern "C" fn e_is_non_linear(o: Id) -> bool {
    of(o, |e| e.flags & 16 != 0)
}
extern "C" fn e_has_preferred(o: Id) -> bool {
    of(o, |e| e.kind.is_some() && e.flags & 32 == 0)
}
extern "C" fn e_has_null(o: Id) -> bool {
    of(o, |e| e.flags & 64 != 0)
}
extern "C" fn e_is_virtual(_: Id) -> bool {
    false
}
extern "C" fn e_name(_: Id) -> Id {
    // Descriptors have none.
    NIL
}
extern "C" fn e_property(o: Id, key: Id) -> Id {
    let Some(p) = part(o) else { return NIL };
    let own = obuntu_abi_foundation::props::load(o, "said") as Id;
    let said = if own.is_null() { NIL } else { send(own, "objectForKey:", &[key as usize]) };
    if said.is_null() { send(element_table(o, &p), "objectForKey:", &[key as usize]) } else { said }
}
extern "C" fn e_set_property(o: Id, key: Id, v: Id) -> bool {
    if part(o).is_none() || key.is_null() || v.is_null() {
        return false;
    }
    let mut own = obuntu_abi_foundation::props::load(o, "said") as Id;
    if own.is_null() {
        own = send(class("NSMutableDictionary"), "dictionary", &[]);
        obuntu_abi_foundation::props::store(o, "said", obuntu_abi_foundation::props::Kind::Strong, own as u64);
    }
    send(own, "setObject:forKey:", &[v as usize, key as usize]);
    true
}

// ---------------------------------------------------------------- IOHIDValue

fn new_value(element: Id, at: u64, number: i64, bytes: Vec<u8>) -> Id {
    if part(element).is_none() {
        return NIL;
    }
    objc_retain(make(class(VALUE), Value { element: Held::new(element), number, bytes, at }))
}
extern "C" fn v_with_number(_: Id, element: Id, at: u64, n: isize) -> Id {
    new_value(element, at, n as i64, Vec::new())
}
extern "C" fn v_with_bytes(_: Id, element: Id, at: u64, b: *const u8, n: isize) -> Id {
    if b.is_null() || n < 0 {
        return NIL;
    }
    let b = unsafe { std::slice::from_raw_parts(b, n as usize) }.to_vec();
    let number = b.iter().take(8).rev().fold(0u64, |n, b| n << 8 | *b as u64) as i64;
    new_value(element, at, number, b)
}
fn value<R: Default>(o: Id, f: impl FnOnce(&mut Value) -> R) -> R {
    if is_a(o, VALUE) { with::<Value, _>(o, f) } else { R::default() }
}
extern "C" fn v_element(o: Id) -> Id {
    value(o, |v| v.element.clone()).get()
}
extern "C" fn v_at(o: Id) -> u64 {
    value(o, |v| v.at)
}
extern "C" fn v_number(o: Id) -> isize {
    value(o, |v| v.number) as isize
}
/// Its bytes, which are its number's when it has no others.
fn whole(v: &mut Value) -> usize {
    if v.bytes.is_empty() {
        let bits = part(v.element.get()).and_then(|p| p.0).map_or(8, |e| e.bits.clamp(1, 64));
        v.bytes = v.number.to_le_bytes()[..bits.div_ceil(8) as usize].to_vec();
    }
    v.bytes.len()
}
extern "C" fn v_length(o: Id) -> isize {
    value(o, whole) as isize
}
extern "C" fn v_bytes(o: Id) -> *const u8 {
    let at = value(o, |v| {
        whole(v);
        v.bytes.as_ptr() as usize
    });
    at as *const u8
}
extern "C" fn v_scaled(o: Id, how: u32) -> f64 {
    let (n, e) = value(o, |v| (v.number, v.element.clone()));
    const PHYSICAL: u32 = 1;
    of(e.get(), |e| {
        let room = (e.logical.1 as i64 - e.logical.0 as i64) as f64;
        if how != PHYSICAL || room == 0.0 {
            return n as f64;
        }
        (n - e.logical.0 as i64) as f64 * (e.physical.1 as f64 - e.physical.0 as f64) / room + e.physical.0 as f64
    })
}

/// `IOHIDCheckAccess`: the system says for each device, when it is opened.
extern "C" fn access(_what: u32) -> u32 {
    0
}
extern "C" fn request_access(_what: u32) -> bool {
    true
}
extern "C" fn type_of_manager() -> usize {
    TYPES[0].1
}
extern "C" fn type_of_device() -> usize {
    TYPES[1].1
}
extern "C" fn type_of_element() -> usize {
    TYPES[2].1
}
extern "C" fn type_of_value() -> usize {
    TYPES[3].1
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    static DEFINED: AtomicBool = AtomicBool::new(false);
    if !DEFINED.swap(true, Ordering::AcqRel) {
        define::<Manager>(MANAGER, "NSObject");
        define::<Device>(DEVICE, "NSObject");
        // They are keys of dictionaries, which copy those.
        methods(define::<Part>(ELEMENT, "NSObject"), &[("copyWithZone:", same as P)]);
        define::<Value>(VALUE, "NSObject");
        TYPES.iter().for_each(|(c, id)| obuntu_abi_foundation::toll_free::add_type(c, *id));
    }
    let functions: &[(&'static str, P)] = &[
        ("_IOHIDManagerCreate", m_create as P),
        ("_IOHIDManagerGetTypeID", type_of_manager as P),
        ("_IOHIDManagerOpen", m_open as P),
        ("_IOHIDManagerClose", m_close as P),
        ("_IOHIDManagerSetDeviceMatching", m_match as P),
        ("_IOHIDManagerSetDeviceMatchingMultiple", m_match_any as P),
        ("_IOHIDManagerCopyDevices", m_devices as P),
        ("_IOHIDManagerScheduleWithRunLoop", m_schedule as P),
        ("_IOHIDManagerUnscheduleFromRunLoop", m_unschedule as P),
        ("_IOHIDManagerRegisterDeviceMatchingCallback", m_found as P),
        ("_IOHIDManagerRegisterDeviceRemovalCallback", m_lost as P),
        ("_IOHIDManagerRegisterInputValueCallback", m_value as P),
        ("_IOHIDDeviceCreate", d_create as P),
        ("_IOHIDDeviceGetTypeID", type_of_device as P),
        ("_IOHIDDeviceOpen", d_open as P),
        ("_IOHIDDeviceClose", d_close as P),
        ("_IOHIDDeviceGetProperty", d_property as P),
        ("_IOHIDDeviceSetProperty", d_set_property as P),
        ("_IOHIDDeviceConformsTo", d_conforms as P),
        ("_IOHIDDeviceGetService", d_service as P),
        ("_IOHIDDeviceCopyMatchingElements", d_elements as P),
        ("_IOHIDDeviceScheduleWithRunLoop", d_schedule as P),
        ("_IOHIDDeviceUnscheduleFromRunLoop", d_unschedule as P),
        ("_IOHIDDeviceRegisterInputReportCallback", d_on_report as P),
        ("_IOHIDDeviceRegisterInputValueCallback", d_on_value as P),
        ("_IOHIDDeviceRegisterRemovalCallback", d_on_removal as P),
        ("_IOHIDDeviceSetReport", d_set_report as P),
        ("_IOHIDDeviceGetReport", d_get_report as P),
        ("_IOHIDDeviceGetValue", d_value as P),
        ("_IOHIDDeviceSetValue", d_set_value as P),
        ("_IOHIDDeviceSetValueMultiple", d_set_values as P),
        ("_IOHIDElementGetTypeID", type_of_element as P),
        ("_IOHIDElementGetDevice", e_device as P),
        ("_IOHIDElementGetParent", e_parent as P),
        ("_IOHIDElementGetChildren", e_children as P),
        ("_IOHIDElementGetCookie", e_cookie as P),
        ("_IOHIDElementGetType", e_type as P),
        ("_IOHIDElementGetCollectionType", e_collection as P),
        ("_IOHIDElementGetUsagePage", e_page as P),
        ("_IOHIDElementGetUsage", e_usage as P),
        ("_IOHIDElementGetReportID", e_report as P),
        ("_IOHIDElementGetReportSize", e_size as P),
        ("_IOHIDElementGetReportCount", e_count as P),
        ("_IOHIDElementGetUnit", e_unit as P),
        ("_IOHIDElementGetUnitExponent", e_exponent as P),
        ("_IOHIDElementGetLogicalMin", e_logical_min as P),
        ("_IOHIDElementGetLogicalMax", e_logical_max as P),
        ("_IOHIDElementGetPhysicalMin", e_physical_min as P),
        ("_IOHIDElementGetPhysicalMax", e_physical_max as P),
        ("_IOHIDElementGetName", e_name as P),
        ("_IOHIDElementGetProperty", e_property as P),
        ("_IOHIDElementSetProperty", e_set_property as P),
        ("_IOHIDElementIsArray", e_is_array as P),
        ("_IOHIDElementIsRelative", e_is_relative as P),
        ("_IOHIDElementIsWrapping", e_is_wrapping as P),
        ("_IOHIDElementIsNonLinear", e_is_non_linear as P),
        ("_IOHIDElementIsVirtual", e_is_virtual as P),
        ("_IOHIDElementHasPreferredState", e_has_preferred as P),
        ("_IOHIDElementHasNullState", e_has_null as P),
        ("_IOHIDValueGetTypeID", type_of_value as P),
        ("_IOHIDValueCreateWithIntegerValue", v_with_number as P),
        ("_IOHIDValueCreateWithBytes", v_with_bytes as P),
        ("_IOHIDValueGetElement", v_element as P),
        ("_IOHIDValueGetTimeStamp", v_at as P),
        ("_IOHIDValueGetIntegerValue", v_number as P),
        ("_IOHIDValueGetLength", v_length as P),
        ("_IOHIDValueGetBytePtr", v_bytes as P),
        ("_IOHIDValueGetScaledValue", v_scaled as P),
        ("_IOHIDCheckAccess", access as P),
        ("_IOHIDRequestAccess", request_access as P),
    ];
    syms.extend(functions.iter().map(|&(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::descriptor::tests::HEADSET;
    use std::io::{Read, Write};
    use std::os::unix::fs::OpenOptionsExt;

    static HEARD: Mutex<Vec<(u32, u32, isize)>> = Mutex::new(Vec::new());
    static REPORTS: Mutex<Vec<Vec<u8>>> = Mutex::new(Vec::new());
    static FOUND: AtomicUsize = AtomicUsize::new(0);
    static LOST: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn found(context: u64, result: i32, _: Id, device: Id) {
        assert_eq!((context, result), (7, 0));
        FOUND.store(device as usize, Ordering::SeqCst);
    }
    extern "C" fn lost(_: u64, _: i32, _: Id, device: Id) {
        LOST.store(device as usize, Ordering::SeqCst);
    }
    extern "C" fn value_came(_: u64, _: i32, _: Id, v: Id) {
        let e = v_element(v);
        lock(&HEARD).push((e_page(e), e_usage(e), v_number(v)));
    }
    extern "C" fn report_came(_: u64, _: i32, _: Id, kind: u32, id: u32, at: *const u8, n: isize) {
        let b = unsafe { std::slice::from_raw_parts(at, n as usize) };
        assert_eq!((kind, id), (0, b[0] as u32));
        lock(&REPORTS).push(b.to_vec());
    }
    fn until(what: &str, f: impl Fn() -> bool) {
        let from = std::time::Instant::now();
        while !f() {
            assert!(from.elapsed().as_secs() < 10, "still waits for {what}");
            runloop::cf_runloop_pump_once(runloop::cf_runloop_get_main());
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn an_app_hears_a_headsets_buttons_and_lights_its_lamps() {
        obuntu_abi_foundation::init_foundation_classes();
        register(&mut HashMap::new());
        // A device of the test's own: a pipe is where its reports go through, both ways.
        let dir = std::env::temp_dir().join(format!("hid-{}", std::process::id()));
        let device = dir.join("devices/usb1/hid1");
        std::fs::create_dir_all(&device).unwrap();
        std::fs::create_dir_all(dir.join("class/pipe0")).unwrap();
        std::fs::write(device.join("uevent"), "HID_ID=0003:00000B0E:00000422\nHID_NAME=Test Headset\nHID_UNIQ=77\n").unwrap();
        std::fs::write(device.join("report_descriptor"), HEADSET).unwrap();
        for (f, t) in [("busnum", "1"), ("devpath", "3.2"), ("bcdDevice", "0104"), ("manufacturer", "Tester"), ("product", "Talk 1")] {
            std::fs::write(dir.join("devices/usb1").join(f), t).unwrap();
        }
        std::os::unix::fs::symlink(&device, dir.join("class/pipe0/device")).unwrap();
        *lock(class_folder()) = dir.join("class");

        let m = m_create(NIL, 0);
        let wants = |usage: i64| table(vec![("DeviceUsagePage", number(0x0b)), ("DeviceUsage", number(usage))]);
        m_match(m, wants(9));
        assert!(m_devices(m).is_null());
        m_found(m, found as *const () as usize, 7);
        m_lost(m, lost as *const () as usize, 0);
        m_value(m, value_came as *const () as usize, 0);
        m_schedule(m, runloop::cf_runloop_get_main(), text("kCFRunLoopDefaultMode"));
        m_match_any(m, array(vec![wants(9), wants(5)]));
        until("the device", || FOUND.load(Ordering::SeqCst) != 0);
        let d = FOUND.load(Ordering::SeqCst) as Id;
        let says = |k: &str| d_property(d, text(k));
        assert_eq!((string(says("Product")).as_deref(), string(says("Manufacturer")).as_deref(), string(says("Transport")).as_deref()), (Some("Talk 1"), Some("Tester"), Some("USB")));
        assert_eq!((send(says("LocationID"), "longLongValue", &[]) as usize, send(says("ProductID"), "longLongValue", &[]) as usize), (0x0132_0000, 0x422));
        // It is not there to be opened yet, which is said.
        assert_eq!((d_open(d, 0), d_set_report(d, 1, 2, [1u8].as_ptr(), 1)), (NO_DEVICE, NOT_OPEN));

        let pipe = dir.join("pipe");
        assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
        with::<Device, _>(d, |d| d.about.node = pipe.clone());
        assert_eq!(d_open(d, 0), DONE);
        let mut buffer = [0u8; 8];
        d_on_report(d, buffer.as_mut_ptr() as usize, 8, report_came as *const () as usize, 0);
        let mut other = std::fs::OpenOptions::new().read(true).write(true).custom_flags(NON_BLOCKING_HERE).open(&pipe).unwrap();
        other.write_all(&[2, 0b11]).unwrap();
        until("both buttons", || lock(&HEARD).len() == 2);
        assert_eq!(*lock(&HEARD), [(0x0b, 0x20, 1), (0x0b, 0x2f, 1)]);
        assert_eq!(*lock(&REPORTS), [[2, 0b11]]);
        other.write_all(&[2, 0b01]).unwrap();
        until("one let go", || lock(&HEARD).len() == 3);
        assert_eq!(lock(&HEARD)[2], (0x0b, 0x2f, 0));

        // Its elements, and a lamp.
        let all = d_elements(d, table(vec![("UsagePage", number(8))]), 0);
        let lamps = list(all);
        assert_eq!((lamps.len(), e_type(lamps[0]), e_usage(e_parent(lamps[0])), e_device(lamps[0])), (2, 129, 5, d));
        let hook = list(d_elements(d, table(vec![("Usage", number(0x20))]), 0))[0];
        let mut v = NIL;
        assert_eq!((d_value(d, hook, &mut v), v_number(v), v_length(v)), (DONE, 1, 1));
        // What it is sent comes back through the pipe to whoever reads first.
        d_close(d, 0);
        std::thread::sleep(std::time::Duration::from_millis(300));
        let on = v_with_number(NIL, lamps[1], 0, 1);
        with::<Device, _>(d, |s| s.port = Some(Arc::new(Port::open(&pipe, &s.descriptor).unwrap())));
        assert_eq!(d_set_value(d, lamps[1], on), DONE);
        assert_eq!(d_set_value(d, hook, on), BAD_ARGUMENT);
        let mut got = [0u8; 8];
        assert_eq!((other.read(&mut got).unwrap(), got[0], got[1]), (2, 2, 0b10));

        std::fs::remove_dir_all(dir.join("class/pipe0")).unwrap();
        look_again();
        until("the end of it", || LOST.load(Ordering::SeqCst) == d as usize);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    const NON_BLOCKING_HERE: i32 = 0o4000;
}
