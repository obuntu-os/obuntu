//! Network's `nw_browser`, `nw_listener` and what goes with them.
//!
//! Not provided: what is said over a connection that comes in, TLS on it, and other sorts of
//! things to browse for.

use crate::engine::{text_pairs, text_record, News, Service};
use crate::net::{hear, host_name, kind, Work};
use obuntu_abi_darwin::queues;
use obuntu_abi_foundation::support::*;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

const BROWSE: &str = "OBNWBrowseDescriptor";
const BROWSER: &str = "OBNWBrowser";
const RESULT: &str = "OBNWBrowseResult";
const ENDPOINT: &str = "OBNWEndpoint";
const TOLD: &str = "OBNWTXTRecord";
const ADVERTISE: &str = "OBNWAdvertiseDescriptor";
const LISTENER: &str = "OBNWListener";
const CONNECTION: &str = "OBNWIncomingConnection";
const PARAMETERS: &str = "OBNWParameters";
const ERROR: &str = "OBNWError";

type Pairs = Vec<(String, Option<Vec<u8>>)>;
#[derive(Default, Clone)]
struct Browse {
    kind: String,
    with_text: bool,
}
#[derive(Default)]
struct Browser {
    what: Browse,
    queue: Held,
    state: Held,
    results: Held,
    work: Option<Work>,
    /// By name: the last that was told, and what looks it up.
    known: HashMap<String, Held>,
    looks: HashMap<String, Work>,
    ended: bool,
}
#[derive(Default)]
struct Found {
    endpoint: Held,
    text: Held,
}
#[derive(Default)]
struct Endpoint {
    name: CString,
    kind: CString,
    domain: CString,
}
#[derive(Default)]
struct Advertise {
    name: String,
    kind: String,
    text: Held,
}
#[derive(Default)]
struct Listener {
    port: u16,
    /// Asked to be encrypted.
    secret: bool,
    advertise: Held,
    queue: Held,
    state: Held,
    connection: Held,
    work: Option<Work>,
    stop: Stop,
    ended: bool,
}
/// Ends the thread that listens, when nobody has the listener any more too.
#[derive(Default)]
struct Stop(Arc<AtomicBool>);
impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}
#[derive(Default)]
struct Failure(i32);

fn new<T: 'static>(name: &str, state: T) -> Id {
    objc_retain(make(class(name), state))
}
fn words(p: *const c_char) -> String {
    if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
}
fn on(queue: &Held, f: impl FnOnce() + Send + 'static) {
    type Job = Box<dyn FnOnce() + Send>;
    extern "C" fn go(job: *mut c_void) {
        let job = unsafe { Box::from_raw(job as *mut Job) };
        pooled(job);
    }
    let q = if queue.get().is_null() { queues::dispatch_get_main_queue() } else { queue.get() };
    let job: Job = Box::new(f);
    queues::dispatch_async_f(q, Box::into_raw(Box::new(job)) as *mut c_void, go);
}
fn set<T: Default + 'static>(o: Id, name: &str, f: impl FnOnce(&mut T)) {
    if is_a(o, name) {
        with::<T, _>(o, f);
    }
}

// ---------------------------------------------------------------- Browsing

extern "C-unwind" fn b_describe(of: *const c_char, _domain: *const c_char) -> Id {
    new(BROWSE, Browse { kind: kind(&words(of)), with_text: false })
}
extern "C" fn b_with_text(o: Id, yes: bool) {
    set::<Browse>(o, BROWSE, |b| b.with_text = yes);
}
extern "C" fn b_create(what: Id, _parameters: Id) -> Id {
    if !is_a(what, BROWSE) {
        return NIL;
    }
    new(BROWSER, Browser { what: with::<Browse, _>(what, |b| b.clone()), ..Default::default() })
}
extern "C" fn b_queue(o: Id, q: Id) {
    let q = Held::new(q);
    set::<Browser>(o, BROWSER, |b| b.queue = q);
}
extern "C" fn b_on_state(o: Id, block: Id) {
    let f = keep_block(block);
    set::<Browser>(o, BROWSER, |b| b.state = f);
}
extern "C" fn b_on_results(o: Id, block: Id) {
    let f = keep_block(block);
    set::<Browser>(o, BROWSER, |b| b.results = f);
}
fn endpoint(s: &Service) -> Held {
    let c = |t: &str| CString::new(t.replace('\0', "")).unwrap_or_default();
    Held::new(make(class(ENDPOINT), Endpoint { name: c(&s.name), kind: c(&s.kind), domain: c("local") }))
}
fn result(s: &Service) -> Held {
    let text = Held::new(make(class(TOLD), text_pairs(&s.text)));
    Held::new(make(class(RESULT), Found { endpoint: endpoint(s), text }))
}
fn say_state(o: &Held, state: u64) {
    let (q, f) = with::<Browser, _>(o.get(), |b| (b.queue.clone(), b.state.clone()));
    if !f.get().is_null() {
        on(&q, move || {
            call(f.get(), &[state, 0]);
        });
    }
}
/// Tells of what a service was and is, either of which may be nothing.
fn say_result(o: &Held, old: Held, new: Held) {
    let (q, f, ended) = with::<Browser, _>(o.get(), |b| (b.queue.clone(), b.results.clone(), b.ended));
    if !f.get().is_null() && !ended {
        on(&q, move || {
            call(f.get(), &[old.get() as u64, new.get() as u64, 1]);
        });
    }
}
extern "C" fn b_start(o: Id) {
    if !is_a(o, BROWSER) || with::<Browser, _>(o, |b| b.work.is_some() || b.ended) {
        return;
    }
    let what = with::<Browser, _>(o, |b| b.what.clone());
    let weak = Weak::new(o);
    let with_text = what.with_text;
    let heard = move |n: &News| {
        let o = weak.held();
        if o.get().is_null() {
            return;
        }
        match n {
            News::Found(s) => {
                let r = result(s);
                let old = with::<Browser, _>(o.get(), |b| b.known.insert(s.name.clone(), r.clone()));
                say_result(&o, old.unwrap_or_default(), r);
                if with_text {
                    let weak = weak.clone();
                    let look = Work::resolve(s, hear(move |n| {
                        let (o, News::Resolved(s)) = (weak.held(), n) else { return };
                        if o.get().is_null() {
                            return;
                        }
                        let r = result(s);
                        let old = with::<Browser, _>(o.get(), |b| b.known.get_mut(&s.name).map(|k| std::mem::replace(k, r.clone())));
                        // Its place is looked up as well, which is no news here.
                        if let Some(old) = old.filter(|old| changes(old.get(), r.get()) != SAME) {
                            say_result(&o, old, r);
                        }
                    }));
                    with::<Browser, _>(o.get(), |b| b.looks.insert(s.name.clone(), look));
                }
            }
            News::Lost(s) => {
                let (old, look) = with::<Browser, _>(o.get(), |b| (b.known.remove(&s.name), b.looks.remove(&s.name)));
                drop(look);
                if let Some(old) = old {
                    say_result(&o, old, Held::default());
                }
            }
            _ => {}
        }
    };
    let w = Work::browse(&what.kind, hear(heard));
    with::<Browser, _>(o, |b| b.work = Some(w));
    const READY: u64 = 1;
    say_state(&Held::new(o), READY);
}
extern "C" fn b_cancel(o: Id) {
    if !is_a(o, BROWSER) || with::<Browser, _>(o, |b| std::mem::replace(&mut b.ended, true)) {
        return;
    }
    let gone = with::<Browser, _>(o, |b| (b.work.take(), std::mem::take(&mut b.looks), std::mem::take(&mut b.known)));
    drop(gone);
    const CANCELLED: u64 = 3;
    say_state(&Held::new(o), CANCELLED);
}
const SAME: u64 = 1;
/// What is other between two results, either of which may be nothing.
fn changes(old: Id, new: Id) -> u64 {
    const ADDED: u64 = 2;
    const REMOVED: u64 = 4;
    const TEXT: u64 = 0x20;
    let said = |r: Id| {
        let t = with::<Found, _>(r, |f| f.text.clone());
        with::<Pairs, _>(t.get(), |p| p.clone())
    };
    match (is_a(old, RESULT), is_a(new, RESULT)) {
        (false, false) => 0,
        (false, true) => ADDED,
        (true, false) => REMOVED,
        _ if said(old) != said(new) => TEXT,
        _ => SAME,
    }
}
extern "C" fn r_changes(old: Id, new: Id) -> u64 {
    changes(old, new)
}
extern "C" fn r_endpoint(o: Id) -> Id {
    if is_a(o, RESULT) { objc_retain(with::<Found, _>(o, |f| f.endpoint.get())) } else { NIL }
}
extern "C" fn r_text(o: Id) -> Id {
    if is_a(o, RESULT) { objc_retain(with::<Found, _>(o, |f| f.text.get())) } else { NIL }
}
fn of_endpoint(o: Id, f: impl FnOnce(&Endpoint) -> *const c_char) -> *const c_char {
    // The endpoint keeps the words.
    if is_a(o, ENDPOINT) { with::<Endpoint, _>(o, |e| f(e)) } else { std::ptr::null() }
}
extern "C" fn e_name(o: Id) -> *const c_char {
    of_endpoint(o, |e| e.name.as_ptr())
}
extern "C" fn e_kind(o: Id) -> *const c_char {
    of_endpoint(o, |e| e.kind.as_ptr())
}
extern "C" fn e_domain(o: Id) -> *const c_char {
    of_endpoint(o, |e| e.domain.as_ptr())
}

// ---------------------------------------------------------------- What a service says

extern "C" fn t_create() -> Id {
    new(TOLD, Pairs::new())
}
const NOT_THERE: u32 = 1;
const NO_VALUE: u32 = 2;
const EMPTY: u32 = 3;
const FILLED: u32 = 4;
extern "C-unwind" fn t_set(o: Id, key: *const c_char, how: u32, v: *const u8, n: usize) -> bool {
    let k = words(key);
    if !is_a(o, TOLD) || k.is_empty() || k.contains('=') {
        return false;
    }
    let v = match how {
        NO_VALUE => Some(None),
        EMPTY => Some(Some(Vec::new())),
        FILLED if !v.is_null() => Some(Some(unsafe { std::slice::from_raw_parts(v, n) }.to_vec())),
        _ => None,
    };
    with::<Pairs, _>(o, |p| {
        p.retain(|x| !x.0.eq_ignore_ascii_case(&k));
        p.extend(v.map(|v| (k, v)));
    });
    true
}
extern "C-unwind" fn t_access(o: Id, key: *const c_char, block: Id) -> bool {
    if !is_a(o, TOLD) || block.is_null() {
        return false;
    }
    let k = words(key);
    let v = with::<Pairs, _>(o, |p| p.iter().find(|x| x.0.eq_ignore_ascii_case(&k)).map(|x| x.1.clone()));
    let (how, b) = match v {
        None => (NOT_THERE, Vec::new()),
        Some(None) => (NO_VALUE, Vec::new()),
        Some(Some(b)) if b.is_empty() => (EMPTY, b),
        Some(Some(b)) => (FILLED, b),
    };
    call(block, &[key as u64, how as u64, if b.is_empty() { 0 } else { b.as_ptr() as u64 }, b.len() as u64]) & 0xff != 0
}

// ---------------------------------------------------------------- Listening

extern "C-unwind" fn a_create(name: *const c_char, of: *const c_char, _domain: *const c_char) -> Id {
    new(ADVERTISE, Advertise { name: words(name), kind: kind(&words(of)), text: Held::default() })
}
extern "C" fn a_text(o: Id, t: Id) {
    let t = Held::new(t);
    set::<Advertise>(o, ADVERTISE, |a| a.text = t);
}
/// The app's words for "as usual" and "without", which it gives in place of a block of its own.
fn usual(without: bool) -> usize {
    static BLOCKS: OnceLock<[usize; 2]> = OnceLock::new();
    BLOCKS.get_or_init(|| [0, 1].map(|_| obuntu_abi_objc::blocks::host_block(1, |_| ()) as usize))[without as usize]
}
extern "C" fn p_create(tls: Id, _tcp: Id) -> Id {
    new(PARAMETERS, tls as usize != usual(true))
}
fn is_secret(parameters: Id) -> bool {
    is_a(parameters, PARAMETERS) && with::<bool, _>(parameters, |s| *s)
}
extern "C" fn l_create(parameters: Id) -> Id {
    new(LISTENER, Listener { secret: is_secret(parameters), ..Default::default() })
}
extern "C" fn l_create_port(port: *const c_char, parameters: Id) -> Id {
    new(LISTENER, Listener { port: words(port).parse().unwrap_or(0), secret: is_secret(parameters), ..Default::default() })
}
extern "C" fn l_advertise(o: Id, a: Id) {
    let a = Held::new(a);
    set::<Listener>(o, LISTENER, |l| l.advertise = a);
}
extern "C" fn l_queue(o: Id, q: Id) {
    let q = Held::new(q);
    set::<Listener>(o, LISTENER, |l| l.queue = q);
}
extern "C" fn l_on_state(o: Id, block: Id) {
    let f = keep_block(block);
    set::<Listener>(o, LISTENER, |l| l.state = f);
}
extern "C" fn l_on_connection(o: Id, block: Id) {
    let f = keep_block(block);
    set::<Listener>(o, LISTENER, |l| l.connection = f);
}
extern "C" fn l_port(o: Id) -> u16 {
    if is_a(o, LISTENER) { with::<Listener, _>(o, |l| l.port) } else { 0 }
}
fn say(o: Id, state: u64, error: i32) {
    let (q, f) = with::<Listener, _>(o, |l| (l.queue.clone(), l.state.clone()));
    if !f.get().is_null() {
        on(&q, move || {
            let e = if error == 0 { NIL } else { make(class(ERROR), Failure(error)) };
            call(f.get(), &[state, e as u64]);
        });
    }
}
const READY: u64 = 2;
const FAILED: u64 = 3;
const CANCELLED: u64 = 4;
extern "C" fn l_start(o: Id) {
    if !is_a(o, LISTENER) {
        return;
    }
    let (port, advertise, stop) = with::<Listener, _>(o, |l| (l.port, l.advertise.clone(), l.stop.0.clone()));
    if with::<Listener, _>(o, |l| l.secret) {
        // Never in the open instead.
        const NOT_SUPPORTED: i32 = 45;
        eprintln!("[obuntu-mac-aot] An app wants to listen with TLS, which Network's listener does not do yet");
        return say(o, FAILED, NOT_SUPPORTED);
    }
    let s = match TcpListener::bind(("0.0.0.0", port)) {
        Ok(s) => s,
        Err(e) => {
            const REFUSED: i32 = 13;
            const IN_USE: i32 = 48;
            return say(o, FAILED, if e.kind() == std::io::ErrorKind::AddrInUse { IN_USE } else { REFUSED });
        }
    };
    let port = s.local_addr().map_or(port, |a| a.port());
    with::<Listener, _>(o, |l| l.port = port);
    let weak = Weak::new(o);
    let _ = s.set_nonblocking(true);
    let _ = obuntu_abi_darwin::gs_tls::spawn_named("listener", move || {
        while !stop.load(Ordering::Acquire) {
            match s.accept() {
                Ok((c, _)) => pooled(|| came(&weak, c)),
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    });
    if is_a(advertise.get(), ADVERTISE) {
        let s = with::<Advertise, _>(advertise.get(), |a| (a.name.clone(), a.kind.clone(), a.text.clone()));
        let text = if s.2.get().is_null() { Vec::new() } else { with::<Pairs, _>(s.2.get(), |p| text_record(p)) };
        let service = Service { name: if s.0.is_empty() { host_name() } else { s.0 }, kind: s.1, port, text, ..Default::default() };
        let w = Work::publish(service, hear(|_| ()));
        with::<Listener, _>(o, |l| l.work = Some(w));
    }
    say(o, READY, 0);
}
fn came(o: &Weak, c: TcpStream) {
    let o = o.held();
    if o.get().is_null() {
        return;
    }
    let (q, f) = with::<Listener, _>(o.get(), |l| (l.queue.clone(), l.connection.clone()));
    // Without somebody who wants it, it ends here.
    if !f.get().is_null() {
        let c = Held::new(make(class(CONNECTION), Some(c)));
        on(&q, move || {
            call(f.get(), &[c.get() as u64]);
        });
    }
}
extern "C" fn l_cancel(o: Id) {
    if !is_a(o, LISTENER) || with::<Listener, _>(o, |l| std::mem::replace(&mut l.ended, true)) {
        return;
    }
    let w = with::<Listener, _>(o, |l| {
        l.stop.0.store(true, Ordering::Release);
        l.work.take()
    });
    drop(w);
    say(o, CANCELLED, 0);
}
extern "C" fn x_code(o: Id) -> i32 {
    if is_a(o, ERROR) { with::<Failure, _>(o, |f| f.0) } else { 0 }
}
extern "C" fn x_domain(o: Id) -> u32 {
    // `nw_error_domain_posix`.
    is_a(o, ERROR) as u32
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    define::<Browse>(BROWSE, "NSObject");
    define::<Browser>(BROWSER, "NSObject");
    define::<Found>(RESULT, "NSObject");
    define::<Endpoint>(ENDPOINT, "NSObject");
    define::<Pairs>(TOLD, "NSObject");
    define::<Advertise>(ADVERTISE, "NSObject");
    define::<Listener>(LISTENER, "NSObject");
    define::<Option<TcpStream>>(CONNECTION, "NSObject");
    define::<bool>(PARAMETERS, "NSObject");
    define::<Failure>(ERROR, "NSObject");
    let functions: &[(&'static str, P)] = &[
        ("_nw_browse_descriptor_create_bonjour_service", b_describe as P),
        ("_nw_browse_descriptor_set_include_txt_record", b_with_text as P),
        ("_nw_browser_create", b_create as P),
        ("_nw_browser_set_queue", b_queue as P),
        ("_nw_browser_set_state_changed_handler", b_on_state as P),
        ("_nw_browser_set_browse_results_changed_handler", b_on_results as P),
        ("_nw_browser_start", b_start as P),
        ("_nw_browser_cancel", b_cancel as P),
        ("_nw_browse_result_get_changes", r_changes as P),
        ("_nw_browse_result_copy_endpoint", r_endpoint as P),
        ("_nw_browse_result_copy_txt_record_object", r_text as P),
        ("_nw_endpoint_get_bonjour_service_name", e_name as P),
        ("_nw_endpoint_get_bonjour_service_type", e_kind as P),
        ("_nw_endpoint_get_bonjour_service_domain", e_domain as P),
        ("_nw_txt_record_create_dictionary", t_create as P),
        ("_nw_txt_record_set_key", t_set as P),
        ("_nw_txt_record_access_key", t_access as P),
        ("_nw_advertise_descriptor_create_bonjour_service", a_create as P),
        ("_nw_advertise_descriptor_set_txt_record_object", a_text as P),
        ("_nw_listener_create", l_create as P),
        ("_nw_listener_create_with_port", l_create_port as P),
        ("_nw_listener_set_advertise_descriptor", l_advertise as P),
        ("_nw_listener_set_queue", l_queue as P),
        ("_nw_listener_set_state_changed_handler", l_on_state as P),
        ("_nw_listener_set_new_connection_handler", l_on_connection as P),
        ("_nw_listener_get_port", l_port as P),
        ("_nw_listener_start", l_start as P),
        ("_nw_listener_cancel", l_cancel as P),
        ("_nw_error_get_error_code", x_code as P),
        ("_nw_error_get_error_domain", x_domain as P),
    ];
    for &(n, f) in functions {
        syms.insert(n, f as usize);
    }
    syms.insert("_nw_parameters_create_secure_tcp", p_create as *const () as usize);
    for (name, without) in [("__nw_parameters_configure_protocol_default_configuration", false), ("__nw_parameters_configure_protocol_disable", true)] {
        // A variable with the block in it.
        syms.insert(name, Box::leak(Box::new(usual(without))) as *const usize as usize);
    }
}
