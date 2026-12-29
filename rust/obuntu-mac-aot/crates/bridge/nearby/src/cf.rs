//! `CFNetService` and `CFNetServiceBrowser`.

use crate::engine::{News, Service};
use crate::net::{hear, host_name, kind, socket_address, Work};
use obuntu_abi_darwin::guest_call::call_c;
use obuntu_abi_darwin::runloop::{attach, cf_runloop_bring, cf_runloop_get_main, Attached};
use std::sync::Arc;
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::blocks::host_block;
use std::collections::HashMap;
use std::sync::mpsc;
use std::time::Duration;

const SERVICE: &str = "OBCFNetService";
const BROWSER: &str = "OBCFNetServiceBrowser";
const DOMAIN_OF_ERRORS: i32 = 10;
const COLLISION: i32 = -72001;
const BAD_ARGUMENT: i32 = -72004;
const CANCELLED: i32 = -72005;
const TIMEOUT: i32 = -72007;

#[repr(C)]
struct Trouble {
    domain: isize,
    code: i32,
}
#[repr(C)]
struct Context {
    version: isize,
    info: usize,
    retain: usize,
    release: usize,
    describe: usize,
}
/// Whom to tell, and the loop it is told on.
#[derive(Default)]
struct Client {
    function: usize,
    info: usize,
    release: usize,
    run_loop: Option<Arc<Attached>>,
}
impl Client {
    fn set(&mut self, function: usize, c: *const Context) -> usize {
        let c = unsafe { c.as_ref() };
        let info = c.map_or(0, |c| match c.retain {
            0 => c.info,
            _ if c.info == 0 => 0,
            retain => call_c(retain, &[c.info as u64]) as usize,
        });
        let old = std::mem::replace(self, Client { function, info, release: c.map_or(0, |c| c.release), run_loop: self.run_loop.clone() });
        // The new one is held first, as they may be the same.
        old.let_go();
        self.info
    }
    fn let_go(&self) {
        if self.release != 0 && self.info != 0 {
            call_c(self.release, &[self.info as u64]);
        }
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        self.let_go();
        self.release = 0;
    }
}
#[derive(Default)]
struct Net {
    service: Service,
    known: bool,
    client: Client,
    work: Option<Work>,
    turn: u64,
}
#[derive(Default)]
struct Browser {
    client: Client,
    work: Option<Work>,
    found: HashMap<String, Held>,
}
fn retained<T: 'static>(name: &str, state: T) -> Id {
    objc_retain(make(class(name), state))
}
fn copy(s: &str) -> Id {
    objc_autorelease(objc_retain(text(s)))
}
fn trouble(out: *mut Trouble, code: i32) -> bool {
    if !out.is_null() {
        unsafe { *out = Trouble { domain: if code == 0 { 0 } else { DOMAIN_OF_ERRORS as isize }, code } };
    }
    code == 0
}
fn on(run_loop: Option<Arc<Attached>>, f: impl Fn() + Send + Sync + 'static) {
    let b = host_block(0, move |_| pooled(&f));
    match run_loop {
        Some(l) => l.bring(b),
        None => cf_runloop_bring(cf_runloop_get_main(), text("kCFRunLoopCommonModes"), b),
    }
    obuntu_abi_objc::blocks::block_release(b);
}
/// Tells a service's client, of work it still does.
fn tell(o: &Held, turn: u64, code: i32) {
    let run_loop = with::<Net, _>(o.get(), |n| n.client.run_loop.clone());
    let o = o.clone();
    on(run_loop, move || {
        let (f, info, now) = with::<Net, _>(o.get(), |n| (n.client.function, n.client.info, n.turn));
        if f != 0 && now == turn {
            let mut t = Trouble { domain: 0, code: 0 };
            trouble(&mut t, code);
            call_c(f, &[o.get() as u64, &raw const t as u64, info as u64]);
        }
    });
}

extern "C" fn create(_alloc: Id, _domain: Id, of: Id, name: Id, port: i32) -> Id {
    let name = string(name).filter(|n| !n.is_empty()).unwrap_or_else(host_name);
    let service = Service { name, kind: kind(&string(of).unwrap_or_default()), port: port.clamp(0, 65535) as u16, ..Default::default() };
    if service.kind.is_empty() { NIL } else { retained(SERVICE, Net { service, ..Default::default() }) }
}
extern "C" fn create_copy(_alloc: Id, o: Id) -> Id {
    if !is_a(o, SERVICE) {
        return NIL;
    }
    let (service, known) = with::<Net, _>(o, |n| (n.service.clone(), n.known));
    retained(SERVICE, Net { service, known, ..Default::default() })
}
extern "C" fn set_client(o: Id, f: usize, c: *const Context) -> bool {
    if !is_a(o, SERVICE) {
        return false;
    }
    let mut client = with::<Net, _>(o, |n| Client { run_loop: n.client.run_loop.clone(), ..Default::default() });
    client.set(f, c);
    // Outside of the object, as letting go calls the app.
    let old = with::<Net, _>(o, |n| std::mem::replace(&mut n.client, client));
    drop(old);
    true
}
extern "C" fn schedule(o: Id, run_loop: Id, mode: Id) {
    seat(o, Some(attach(run_loop, mode).into()));
}
fn seat(o: Id, l: Option<Arc<Attached>>) {
    let old = match () {
        _ if is_a(o, SERVICE) => with::<Net, _>(o, |n| std::mem::replace(&mut n.client.run_loop, l)),
        _ if is_a(o, BROWSER) => with::<Browser, _>(o, |b| std::mem::replace(&mut b.client.run_loop, l)),
        _ => None,
    };
    drop(old);
}
extern "C" fn unschedule(o: Id, _run_loop: Id, _mode: Id) {
    seat(o, None);
}
/// Does some work: with a client it goes on by itself, and without one this waits for it.
fn begin(o: Id, out: *mut Trouble, seconds: Option<f64>, start: impl FnOnce(&Service, crate::engine::Hear) -> Work) -> bool {
    let (s, asks, turn) = with::<Net, _>(o, |n| {
        n.turn += 1;
        (n.service.clone(), n.client.function != 0, n.turn)
    });
    let (weak, (t, r)) = (Weak::new(o), mpsc::channel());
    let t = std::sync::Mutex::new(t);
    let done = move |n: &News| {
        let o = weak.held();
        let (News::Resolved(s) | News::Published(s)) = n else { return };
        if o.get().is_null() {
            return;
        }
        let first = with::<Net, _>(o.get(), |n| {
            n.service = s.clone();
            !std::mem::replace(&mut n.known, true)
        });
        if asks {
            tell(&o, turn, 0);
        } else if first {
            let _ = t.lock().unwrap_or_else(|e| e.into_inner()).send(());
        }
    };
    with::<Net, _>(o, |n| n.known = false);
    let work = start(&s, hear(done));
    let old = with::<Net, _>(o, |n| n.work.replace(work));
    drop(old);
    if asks {
        if let Some(seconds) = seconds {
            let weak = Weak::new(o);
            let _ = obuntu_abi_darwin::gs_tls::spawn_named("service timeout", move || {
                std::thread::sleep(Duration::from_secs_f64(seconds));
                let o = weak.held();
                if !o.get().is_null() && with::<Net, _>(o.get(), |n| n.turn == turn && !n.known) {
                    tell(&o, turn, TIMEOUT);
                }
            });
        }
        return trouble(out, 0);
    }
    const LONG: f64 = 86_400.0;
    if r.recv_timeout(Duration::from_secs_f64(seconds.unwrap_or(LONG))).is_ok() {
        return trouble(out, 0);
    }
    let cancelled = with::<Net, _>(o, |n| n.turn != turn);
    trouble(out, if cancelled { CANCELLED } else { TIMEOUT })
}
extern "C" fn register_with(o: Id, options: usize, out: *mut Trouble) -> bool {
    if !is_a(o, SERVICE) || with::<Net, _>(o, |n| n.service.port == 0) {
        return trouble(out, BAD_ARGUMENT);
    }
    // One that must have its own name does not get another.
    const NO_OTHER_NAME: usize = 1;
    let wanted = with::<Net, _>(o, |n| n.service.name.clone());
    let ok = begin(o, out, None, |s, h| Work::publish(s.clone(), h));
    if ok && options & NO_OTHER_NAME != 0 && with::<Net, _>(o, |n| n.known && n.service.name != wanted) {
        cancel(o);
        return trouble(out, COLLISION);
    }
    ok
}
extern "C" fn resolve(o: Id, seconds: f64, out: *mut Trouble) -> bool {
    if !is_a(o, SERVICE) {
        return trouble(out, BAD_ARGUMENT);
    }
    const LONG: f64 = 86_400.0;
    let seconds = if seconds > 0.0 { Some(seconds.min(LONG)) } else { None };
    begin(o, out, seconds, Work::resolve)
}
extern "C" fn cancel(o: Id) {
    if is_a(o, SERVICE) {
        let w = with::<Net, _>(o, |n| {
            n.turn += 1;
            n.work.take()
        });
        drop(w);
    }
}
fn of(o: Id, f: impl FnOnce(&Net) -> Option<String>) -> Id {
    if is_a(o, SERVICE) { with::<Net, _>(o, |n| f(n)).map_or(NIL, |s| copy(&s)) } else { NIL }
}
extern "C" fn name(o: Id) -> Id {
    of(o, |n| Some(n.service.name.clone()))
}
extern "C" fn kind_of(o: Id) -> Id {
    of(o, |n| Some(format!("{}.", n.service.kind)))
}
extern "C" fn domain(o: Id) -> Id {
    of(o, |_| Some("local.".into()))
}
extern "C" fn host(o: Id) -> Id {
    of(o, |n| (!n.service.host.is_empty()).then(|| format!("{}.", n.service.host)))
}
extern "C" fn port(o: Id) -> i32 {
    if is_a(o, SERVICE) { with::<Net, _>(o, |n| n.service.port as i32) } else { -1 }
}
fn data(b: &[u8]) -> Id {
    send(class("NSData"), "dataWithBytes:length:", &[b.as_ptr() as usize, b.len()])
}
extern "C" fn addresses(o: Id) -> Id {
    if !is_a(o, SERVICE) {
        return NIL;
    }
    let s = with::<Net, _>(o, |n| n.service.clone());
    if s.addresses.is_empty() { NIL } else { array(s.addresses.iter().map(|a| data(&socket_address(*a, s.port))).collect()) }
}
extern "C" fn said(o: Id) -> Id {
    if !is_a(o, SERVICE) {
        return NIL;
    }
    let t = with::<Net, _>(o, |n| n.service.text.clone());
    if t.is_empty() { NIL } else { data(&t) }
}
extern "C" fn set_said(o: Id, d: Id) -> bool {
    if !is_a(o, SERVICE) || d.is_null() {
        return false;
    }
    let (at, n) = (send(d, "bytes", &[]) as *const u8, send(d, "length", &[]) as usize);
    let b = if n == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(at, n) }.to_vec() };
    with::<Net, _>(o, |n| {
        n.service.text = b.clone();
        if let Some(w) = &n.work {
            w.change_text(b);
        }
    });
    true
}

extern "C" fn b_create(_alloc: Id, f: usize, c: *const Context) -> Id {
    let mut client = Client::default();
    client.set(f, c);
    retained(BROWSER, Browser { client, ..Default::default() })
}
extern "C" fn b_search(o: Id, _domain: Id, of: Id, out: *mut Trouble) -> bool {
    let k = kind(&string(of).unwrap_or_default());
    if !is_a(o, BROWSER) || k.is_empty() {
        return trouble(out, BAD_ARGUMENT);
    }
    let weak = Weak::new(o);
    let w = Work::browse(&k, hear(move |n| {
        const REMOVED: u64 = 2;
        let o = weak.held();
        if o.get().is_null() {
            return;
        }
        let (s, flags) = match n {
            News::Found(s) => {
                let held = Held::new(make(class(SERVICE), Net { service: s.clone(), ..Default::default() }));
                with::<Browser, _>(o.get(), |b| b.found.insert(s.name.clone(), held.clone()));
                (held, 0)
            }
            News::Lost(s) => match with::<Browser, _>(o.get(), |b| b.found.remove(&s.name)) {
                Some(held) => (held, REMOVED),
                None => return,
            },
            _ => return,
        };
        on(with::<Browser, _>(o.get(), |b| b.client.run_loop.clone()), move || {
            let (f, info, goes) = with::<Browser, _>(o.get(), |b| (b.client.function, b.client.info, b.work.is_some()));
            if f != 0 && goes {
                let t = Trouble { domain: 0, code: 0 };
                call_c(f, &[o.get() as u64, flags, s.get() as u64, &raw const t as u64, info as u64]);
            }
        });
    }));
    let old = with::<Browser, _>(o, |b| b.work.replace(w));
    drop(old);
    trouble(out, 0)
}
extern "C" fn b_stop(o: Id, _why: *const Trouble) {
    if is_a(o, BROWSER) {
        let w = with::<Browser, _>(o, |b| (b.work.take(), std::mem::take(&mut b.found)));
        drop(w);
    }
}
extern "C" fn b_invalidate(o: Id) {
    b_stop(o, std::ptr::null());
    if is_a(o, BROWSER) {
        let c = with::<Browser, _>(o, |b| std::mem::take(&mut b.client));
        drop(c);
    }
}
const SERVICE_TYPE: usize = 341;
const BROWSER_TYPE: usize = 342;
extern "C" fn type_id() -> usize {
    SERVICE_TYPE
}
extern "C" fn b_type_id() -> usize {
    BROWSER_TYPE
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    define::<Net>(SERVICE, "NSObject");
    define::<Browser>(BROWSER, "NSObject");
    obuntu_abi_foundation::toll_free::add_type(SERVICE, SERVICE_TYPE);
    obuntu_abi_foundation::toll_free::add_type(BROWSER, BROWSER_TYPE);
    let functions: &[(&'static str, P)] = &[
        ("_CFNetServiceGetTypeID", type_id as P),
        ("_CFNetServiceCreate", create as P),
        ("_CFNetServiceCreateCopy", create_copy as P),
        ("_CFNetServiceSetClient", set_client as P),
        ("_CFNetServiceScheduleWithRunLoop", schedule as P),
        ("_CFNetServiceUnscheduleFromRunLoop", unschedule as P),
        ("_CFNetServiceRegisterWithOptions", register_with as P),
        ("_CFNetServiceResolveWithTimeout", resolve as P),
        ("_CFNetServiceCancel", cancel as P),
        ("_CFNetServiceGetName", name as P),
        ("_CFNetServiceGetType", kind_of as P),
        ("_CFNetServiceGetDomain", domain as P),
        ("_CFNetServiceGetTargetHost", host as P),
        ("_CFNetServiceGetPortNumber", port as P),
        ("_CFNetServiceGetAddressing", addresses as P),
        ("_CFNetServiceGetTXTData", said as P),
        ("_CFNetServiceSetTXTData", set_said as P),
        ("_CFNetServiceBrowserGetTypeID", b_type_id as P),
        ("_CFNetServiceBrowserCreate", b_create as P),
        ("_CFNetServiceBrowserSearchForServices", b_search as P),
        ("_CFNetServiceBrowserStopSearch", b_stop as P),
        ("_CFNetServiceBrowserInvalidate", b_invalidate as P),
        ("_CFNetServiceBrowserScheduleWithRunLoop", schedule as P),
        ("_CFNetServiceBrowserUnscheduleFromRunLoop", unschedule as P),
    ];
    syms.extend(functions.iter().map(|&(n, f)| (n, f as usize)));
}
