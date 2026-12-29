//! `NSNetServiceBrowser` and `NSNetService`.

use crate::engine::{text_pairs, text_record, News, Service};
use crate::net::{hear, host_name, kind, socket_address, Work};
use obuntu_abi_darwin::runloop::{attach, cf_runloop_get_current, Attached};
use obuntu_abi_foundation::props::{define_class, load, properties, store, Kind};
use obuntu_abi_foundation::support::*;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

/// What each object has going on, by its address.
fn works() -> MutexGuard<'static, HashMap<usize, Work>> {
    static W: OnceLock<Mutex<HashMap<usize, Work>>> = OnceLock::new();
    W.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}
fn set_work(o: Id, w: Option<Work>) -> bool {
    if w.is_some() {
        seated(o);
    }
    let old = match w {
        Some(w) => works().insert(o as usize, w),
        None => works().remove(&(o as usize)),
    };
    old.is_some()
}
fn get(o: Id, k: &'static str) -> Id {
    load(o, k) as Id
}
fn word(o: Id, k: &'static str) -> String {
    string(get(o, k)).unwrap_or_default()
}
fn tell(o: Id, message: &str, a: &[usize]) {
    let d = get(o, "delegate");
    if responds(d, message) {
        let all: Vec<usize> = std::iter::once(o as usize).chain(a.iter().copied()).collect();
        send(d, message, &all);
    }
}
/// The run loops each object tells of its news on, by its address.
fn seats() -> MutexGuard<'static, HashMap<usize, Vec<Attached>>> {
    static S: OnceLock<Mutex<HashMap<usize, Vec<Attached>>>> = OnceLock::new();
    S.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}
/// One that was given none is on that of the thread it is used on first, in the default mode.
fn seated(o: Id) {
    seats().entry(o as usize).or_insert_with(|| vec![attach(cf_runloop_get_current(), std::ptr::null())]);
}
fn loop_of(l: Id) -> Id {
    send(l, "getCFRunLoop", &[])
}
extern "C-unwind" fn schedule(o: Id, _: Sel, l: Id, mode: Id) {
    seated(o);
    let new = attach(loop_of(l), mode);
    if let Some(s) = seats().get_mut(&(o as usize)) {
        s.retain(|x| !x.is(loop_of(l), mode));
        s.push(new);
    }
}
extern "C-unwind" fn unschedule(o: Id, _: Sel, l: Id, mode: Id) {
    seated(o);
    if let Some(s) = seats().get_mut(&(o as usize)) {
        s.retain(|x| !x.is(loop_of(l), mode));
    }
}
/// Does something for an object where it is told of news, if it is there still.
fn later(o: &Weak, f: impl FnOnce(Id) + Send + 'static) {
    type Job = Box<dyn FnOnce() + Send>;
    extern "C" fn go(job: *mut std::ffi::c_void) {
        // SAFETY: made below, for this call.
        let job = unsafe { Box::from_raw(job.cast::<Job>()) };
        pooled(job);
    }
    let o = o.held();
    if o.get().is_null() {
        return;
    }
    let at = o.get() as usize;
    let job: Job = Box::new(move || f(o.get()));
    if let Some(l) = seats().get(&at).and_then(|s| s.first()) {
        l.call(Box::into_raw(Box::new(job)).cast(), go as *const () as usize);
    }
}
fn data(b: &[u8]) -> Id {
    send(class("NSData"), "dataWithBytes:length:", &[b.as_ptr() as usize, b.len()])
}
fn bytes(d: Id) -> Vec<u8> {
    if d.is_null() {
        return Vec::new();
    }
    let (at, n) = (send(d, "bytes", &[]) as *const u8, send(d, "length", &[]) as usize);
    if at.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(at, n) }.to_vec() }
}
fn number(n: isize) -> Id {
    send(class("NSNumber"), "numberWithInteger:", &[n as usize])
}
fn trouble(code: isize) -> Id {
    let t = send(class("NSMutableDictionary"), "dictionary", &[]);
    const OF_ITS_OWN: isize = 10;
    for (k, n) in [("NSNetServicesErrorCode", code), ("NSNetServicesErrorDomain", OF_ITS_OWN)] {
        send(t, "setObject:forKey:", &[number(n) as usize, text(k) as usize]);
    }
    t
}
const TIMEOUT: isize = -72007;
const BAD_ARGUMENT: isize = -72004;

fn service(s: &Service) -> Id {
    let o = objc_autorelease(send(class("NSNetService"), "new", &[]));
    for (k, v) in [("name", s.name.as_str()), ("type", &format!("{}.", s.kind)), ("domain", "local.")] {
        store(o, k, Kind::Copy, text(v) as u64);
    }
    // Not known until it is looked up.
    store(o, "port", Kind::Int, -1i64 as u64);
    o
}
extern "C-unwind" fn b_search(this: Id, _: Sel, of: Id, _domain: Id) {
    let k = kind(&string(of).unwrap_or_default());
    if k.is_empty() {
        return tell(this, "netServiceBrowser:didNotSearch:", &[trouble(BAD_ARGUMENT) as usize]);
    }
    tell(this, "netServiceBrowserWillSearch:", &[]);
    store(this, "found", Kind::Strong, send(class("NSMutableArray"), "array", &[]) as u64);
    let weak = Weak::new(this);
    let w = Work::browse(&k, hear(move |n| match n.clone() {
        News::Found(s) => later(&weak, move |this| {
            let o = service(&s);
            send(get(this, "found"), "addObject:", &[o as usize]);
            tell(this, "netServiceBrowser:didFindService:moreComing:", &[o as usize, 0]);
        }),
        News::Lost(s) => later(&weak, move |this| {
            // The object it was told with.
            let had = list(get(this, "found")).into_iter().find(|o| word(*o, "name") == s.name);
            if let Some(o) = had {
                let o = Held::new(o);
                send(get(this, "found"), "removeObject:", &[o.get() as usize]);
                tell(this, "netServiceBrowser:didRemoveService:moreComing:", &[o.get() as usize, 0]);
            }
        }),
        _ => {}
    }));
    set_work(this, Some(w));
}
extern "C-unwind" fn b_domains(this: Id, _: Sel) {
    tell(this, "netServiceBrowserWillSearch:", &[]);
    tell(this, "netServiceBrowser:didFindDomain:moreComing:", &[text("local.") as usize, 0]);
}
extern "C-unwind" fn b_stop(this: Id, _: Sel) {
    if set_work(this, None) {
        tell(this, "netServiceBrowserDidStopSearch:", &[]);
    }
}
extern "C-unwind" fn gone(this: Id, _: Sel) {
    set_work(this, None);
    let old = seats().remove(&(this as usize));
    drop(old);
}

extern "C-unwind" fn s_init_port(this: Id, _: Sel, domain: Id, of: Id, name: Id, port: i32) -> Id {
    store(this, "domain", Kind::Copy, if string(domain).unwrap_or_default().is_empty() { text("local.") } else { domain } as u64);
    store(this, "type", Kind::Copy, of as u64);
    let name = if string(name).unwrap_or_default().is_empty() { text(&host_name()) } else { name };
    store(this, "name", Kind::Copy, name as u64);
    store(this, "port", Kind::Int, port as i64 as u64);
    this
}
extern "C-unwind" fn s_init(this: Id, s: Sel, domain: Id, of: Id, name: Id) -> Id {
    s_init_port(this, s, domain, of, name, -1)
}
extern "C-unwind" fn s_port(this: Id, _: Sel) -> isize {
    load(this, "port") as i64 as isize
}
fn plain(this: Id) -> Service {
    Service { name: word(this, "name"), kind: kind(&word(this, "type")), port: s_port(this, std::ptr::null()).clamp(0, 65535) as u16, text: bytes(get(this, "TXT")), ..Default::default() }
}
extern "C-unwind" fn s_publish(this: Id, s: Sel) {
    s_publish_with(this, s, 0);
}
extern "C-unwind" fn s_publish_with(this: Id, _: Sel, _options: usize) {
    let s = plain(this);
    if s.kind.is_empty() || s.port == 0 {
        return tell(this, "netService:didNotPublish:", &[trouble(BAD_ARGUMENT) as usize]);
    }
    tell(this, "netServiceWillPublish:", &[]);
    let weak = Weak::new(this);
    let w = Work::publish(s, hear(move |n| {
        if let News::Published(s) = n.clone() {
            later(&weak, move |this| {
                store(this, "name", Kind::Copy, text(&s.name) as u64);
                tell(this, "netServiceDidPublish:", &[]);
            });
        }
    }));
    set_work(this, Some(w));
}
fn resolve(this: Id) {
    let weak = Weak::new(this);
    let w = Work::resolve(&plain(this), hear(move |n| {
        if let News::Resolved(s) = n.clone() {
            later(&weak, move |this| {
                let told = !get(this, "hostName").is_null();
                let old = bytes(get(this, "TXT"));
                store(this, "hostName", Kind::Copy, text(&format!("{}.", s.host)) as u64);
                store(this, "port", Kind::Int, s.port as u64);
                let at = array(s.addresses.iter().map(|a| data(&socket_address(*a, s.port))).collect());
                store(this, "at", Kind::Copy, at as u64);
                store(this, "TXT", Kind::Copy, data(&s.text) as u64);
                if old != s.text && load(this, "monitors") != 0 {
                    tell(this, "netService:didUpdateTXTRecordData:", &[get(this, "TXT") as usize]);
                }
                if !told || load(this, "resolving") != 0 {
                    store(this, "resolving", Kind::Int, 0);
                    tell(this, "netServiceDidResolveAddress:", &[]);
                }
            });
        }
    }));
    set_work(this, Some(w));
}
extern "C-unwind" fn s_resolve_in(this: Id, _: Sel, seconds: f64) {
    tell(this, "netServiceWillResolve:", &[]);
    store(this, "resolving", Kind::Int, 1);
    resolve(this);
    if seconds > 0.0 {
        let weak = Weak::new(this);
        let _ = obuntu_abi_darwin::gs_tls::spawn_named("resolve timeout", move || {
            std::thread::sleep(Duration::from_secs_f64(seconds.min(3600.0)));
            later(&weak, |this| {
                if load(this, "resolving") != 0 {
                    store(this, "resolving", Kind::Int, 0);
                    set_work(this, None);
                    tell(this, "netService:didNotResolve:", &[trouble(TIMEOUT) as usize]);
                }
            });
        });
    }
}
extern "C-unwind" fn s_resolve(this: Id, s: Sel) {
    s_resolve_in(this, s, 5.0);
}
extern "C-unwind" fn s_stop(this: Id, _: Sel) {
    store(this, "resolving", Kind::Int, 0);
    if set_work(this, None) {
        tell(this, "netServiceDidStop:", &[]);
    }
}
extern "C-unwind" fn s_addresses(this: Id, _: Sel) -> Id {
    let a = get(this, "at");
    if a.is_null() { array(Vec::new()) } else { a }
}
extern "C-unwind" fn s_text(this: Id, _: Sel) -> Id {
    get(this, "TXT")
}
extern "C-unwind" fn s_set_text(this: Id, _: Sel, d: Id) -> bool {
    store(this, "TXT", Kind::Copy, d as u64);
    if let Some(w) = works().get(&(this as usize)) {
        w.change_text(bytes(d));
    }
    true
}
extern "C-unwind" fn s_monitor(this: Id, _: Sel) {
    store(this, "monitors", Kind::Int, 1);
    if !works().contains_key(&(this as usize)) {
        resolve(this);
    }
}
extern "C-unwind" fn s_no_monitor(this: Id, _: Sel) {
    store(this, "monitors", Kind::Int, 0);
}
extern "C-unwind" fn s_from_text(_: Id, _: Sel, d: Id) -> Id {
    let t = send(class("NSMutableDictionary"), "dictionary", &[]);
    for (k, v) in text_pairs(&bytes(d)) {
        let v = v.map_or_else(|| send(class("NSNull"), "null", &[]), |v| data(&v));
        send(t, "setObject:forKey:", &[v as usize, text(&k) as usize]);
    }
    t
}
extern "C-unwind" fn s_to_text(_: Id, _: Sel, t: Id) -> Id {
    let pairs: Vec<(String, Option<Vec<u8>>)> = list(send(t, "allKeys", &[]))
        .into_iter()
        .filter_map(|k| {
            let v = send(t, "objectForKey:", &[k as usize]);
            Some((string(k)?, if is_a(v, "NSString") { string(v).map(String::into_bytes) } else if is_a(v, "NSData") { Some(bytes(v)) } else { None }))
        })
        .collect();
    data(&text_record(&pairs))
}
extern "C-unwind" fn s_equal(this: Id, _: Sel, o: Id) -> bool {
    this == o || is_a(o, "NSNetService") && ["name", "type", "domain"].iter().all(|k| word(this, k).eq_ignore_ascii_case(&word(o, k)))
}
extern "C-unwind" fn s_hash(this: Id, _: Sel) -> usize {
    word(this, "name").to_lowercase().bytes().fold(5381, |h: usize, b| h.wrapping_mul(33) ^ b as usize)
}
/// They tell on the main thread, which every app looks after.
pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let c = define_class("NSNetServiceBrowser", class("NSObject") as _);
    properties(c, Kind::Assign, &["delegate"]);
    properties(c, Kind::Int, &["includesPeerToPeer"]);
    methods(c as Id, &[
        ("searchForServicesOfType:inDomain:", b_search as P),
        ("searchForBrowsableDomains", b_domains as P),
        ("searchForRegistrationDomains", b_domains as P),
        ("stop", b_stop as P),
        ("scheduleInRunLoop:forMode:", schedule as P),
        ("removeFromRunLoop:forMode:", unschedule as P),
        (".cxx_destruct", gone as P),
    ]);
    let c = define_class("NSNetService", class("NSObject") as _);
    properties(c, Kind::Assign, &["delegate"]);
    properties(c, Kind::Copy, &["name", "type", "domain", "hostName"]);
    properties(c, Kind::Int, &["includesPeerToPeer"]);
    class_methods(c as Id, &[("dictionaryFromTXTRecordData:", s_from_text as P), ("dataFromTXTRecordDictionary:", s_to_text as P)]);
    methods(c as Id, &[
        ("initWithDomain:type:name:", s_init as P),
        ("initWithDomain:type:name:port:", s_init_port as P),
        ("port", s_port as P),
        ("addresses", s_addresses as P),
        ("publish", s_publish as P),
        ("publishWithOptions:", s_publish_with as P),
        ("resolve", s_resolve as P),
        ("resolveWithTimeout:", s_resolve_in as P),
        ("stop", s_stop as P),
        ("TXTRecordData", s_text as P),
        ("setTXTRecordData:", s_set_text as P),
        ("startMonitoring", s_monitor as P),
        ("stopMonitoring", s_no_monitor as P),
        ("isEqual:", s_equal as P),
        ("hash", s_hash as P),
        ("scheduleInRunLoop:forMode:", schedule as P),
        ("removeFromRunLoop:forMode:", unschedule as P),
        (".cxx_destruct", gone as P),
    ]);
    for name in ["NSNetService", "NSNetServiceBrowser"] {
        let c = class(name);
        syms.insert(format!("_OBJC_CLASS_$_{name}").leak(), c as usize);
        syms.insert(format!("_OBJC_METACLASS_$_{name}").leak(), obuntu_abi_objc::runtime::object_getClass(c) as usize);
    }
}
