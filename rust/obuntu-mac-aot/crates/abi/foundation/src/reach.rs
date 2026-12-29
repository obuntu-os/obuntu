//! Whether something can be reached (`SCNetworkReachability`), and what the system knows of its
//! networks (`SCDynamicStore`), with word of each change.
//!
//! "Reachable" is what Apple says it is: that something sent there leaves this computer. A name
//! is not looked up for it.

use crate::support::*;
use obuntu_abi_darwin::{guest_call::call_c, queues, runloop, sysctl};
use std::collections::{BTreeMap, HashMap};
use std::ffi::{c_char, c_int, c_void, CStr};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Mutex, MutexGuard, OnceLock};

const TARGET: &str = "OBSCNetworkReachability";
const STORE: &str = "OBSCDynamicStore";
const TARGET_TYPE: usize = 360;
const STORE_TYPE: usize = 361;

// ---------------------------------------------------------------- The networks as they are

#[derive(Clone, Debug, Default, PartialEq)]
struct Interface {
    name: String,
    up: bool,
    /// Each with how many of its first bits are the network's.
    addresses: Vec<(IpAddr, u32)>,
}
/// Where what is for a network goes: through an interface, and to a router if there is one.
#[derive(Clone, Debug, PartialEq)]
struct Route {
    to: IpAddr,
    bits: u32,
    by: String,
    router: Option<IpAddr>,
}
#[derive(Clone, Debug, Default, PartialEq)]
struct Networks {
    interfaces: Vec<Interface>,
    routes: Vec<Route>,
}
fn is_in(a: IpAddr, net: IpAddr, bits: u32) -> bool {
    let same = |a: u128, b: u128, all: u32| bits == 0 || (a ^ b) >> (all - bits.min(all)) == 0;
    match (a, net) {
        (IpAddr::V4(a), IpAddr::V4(b)) => same(u32::from(a) as u128, u32::from(b) as u128, 32),
        (IpAddr::V6(a), IpAddr::V6(b)) => same(a.into(), b.into(), 128),
        _ => false,
    }
}
const REACHABLE: u32 = 1 << 1;
const IS_LOCAL: u32 = 1 << 16;
const IS_DIRECT: u32 = 1 << 17;
impl Networks {
    /// `/proc/net/route` and `/proc/net/ipv6_route`.
    fn routes(v4: &str, v6: &str) -> Vec<Route> {
        const UP: u32 = 1;
        const REFUSED: u32 = 0x200;
        let mut all = Vec::new();
        for l in v4.lines().skip(1) {
            let p: Vec<&str> = l.split_whitespace().collect();
            let n = |i: usize| p.get(i).and_then(|v| u32::from_str_radix(v, 16).ok()).unwrap_or(0);
            if p.len() < 8 || n(3) & UP == 0 || n(3) & REFUSED != 0 {
                continue;
            }
            // As they lie in memory.
            let address = |i| Ipv4Addr::from(n(i).to_le_bytes());
            let router = address(2);
            all.push(Route { to: address(1).into(), bits: n(7).count_ones(), by: p[0].into(), router: (!router.is_unspecified()).then_some(router.into()) });
        }
        for l in v6.lines() {
            let p: Vec<&str> = l.split_whitespace().collect();
            let address = |i: usize| p.get(i).and_then(|v| u128::from_str_radix(v, 16).ok()).map(Ipv6Addr::from);
            let n = |i: usize| p.get(i).and_then(|v| u32::from_str_radix(v, 16).ok()).unwrap_or(0);
            let (Some(to), Some(router), Some(by)) = (address(0), address(4), p.get(9)) else { continue };
            if n(8) & UP == 0 || n(8) & REFUSED != 0 || *by == "lo" {
                continue;
            }
            all.push(Route { to: to.into(), bits: n(1), by: (*by).into(), router: (!router.is_unspecified()).then_some(router.into()) });
        }
        all
    }
    fn now() -> Networks {
        #[repr(C)]
        struct Entry {
            next: *mut Entry,
            name: *const c_char,
            flags: u32,
            address: *const u8,
            mask: *const u8,
            other: *const u8,
            data: *const c_void,
        }
        extern "C" {
            fn getifaddrs(out: *mut *mut Entry) -> c_int;
            fn freeifaddrs(all: *mut Entry);
        }
        const RUNNING: u32 = 0x40;
        // SAFETY: the list is read before it is freed, and addresses are as long as their kind says.
        let address = |p: *const u8| unsafe {
            if p.is_null() {
                return None;
            }
            match u16::from_ne_bytes([*p, *p.add(1)]) {
                2 => Some(IpAddr::from(std::ptr::read(p.add(4) as *const [u8; 4]))),
                10 => Some(IpAddr::from(std::ptr::read(p.add(8) as *const [u8; 16]))),
                _ => None,
            }
        };
        let mut interfaces: BTreeMap<String, Interface> = BTreeMap::new();
        let mut all = std::ptr::null_mut();
        if unsafe { getifaddrs(&mut all) } == 0 {
            let mut at = all;
            while let Some(e) = unsafe { at.as_ref() } {
                let name = unsafe { CStr::from_ptr(e.name) }.to_string_lossy().into_owned();
                let i = interfaces.entry(name.clone()).or_insert_with(|| Interface { name, ..Default::default() });
                i.up |= e.flags & RUNNING != 0;
                if let Some(a) = address(e.address) {
                    let bits = match address(e.mask) {
                        Some(IpAddr::V4(m)) => u32::from(m).count_ones(),
                        Some(IpAddr::V6(m)) => u128::from(m).count_ones(),
                        None => 0,
                    };
                    i.addresses.push((a, bits));
                }
                at = e.next;
            }
            unsafe { freeifaddrs(all) };
        }
        let read = |p| std::fs::read_to_string(p).unwrap_or_default();
        Networks { interfaces: interfaces.into_values().collect(), routes: Self::routes(&read("/proc/net/route"), &read("/proc/net/ipv6_route")) }
    }
    /// The route that the most of an address fits.
    fn way(&self, a: IpAddr) -> Option<&Route> {
        self.routes.iter().filter(|r| is_in(a, r.to, r.bits)).max_by_key(|r| r.bits)
    }
    /// The way out for all that has no other.
    fn main(&self, v6: bool) -> Option<&Route> {
        self.routes.iter().find(|r| r.bits == 0 && r.to.is_ipv6() == v6)
    }
    fn flags(&self, to: &To) -> u32 {
        let a = match to {
            To::Anywhere => return if self.main(false).or(self.main(true)).is_some() { REACHABLE } else { 0 },
            To::Address(a) => *a,
        };
        if a.is_loopback() || self.interfaces.iter().any(|i| i.addresses.iter().any(|x| x.0 == a)) {
            return REACHABLE | IS_LOCAL | IS_DIRECT;
        }
        const NEAR: IpAddr = IpAddr::V4(Ipv4Addr::new(169, 254, 0, 0));
        if a == NEAR {
            // Only whether there is a network at all.
            return if self.interfaces.iter().any(|i| i.up && i.name != "lo" && !i.addresses.is_empty()) { REACHABLE | IS_DIRECT } else { 0 };
        }
        match self.way(a) {
            Some(r) if r.router.is_none() && r.bits > 0 => REACHABLE | IS_DIRECT,
            Some(_) => REACHABLE,
            None => 0,
        }
    }
}
/// The networks now, or those of a test.
fn networks() -> Networks {
    #[cfg(test)]
    if let Some(n) = tests::NOW.lock().unwrap().clone() {
        return n;
    }
    Networks::now()
}

#[derive(Clone, Debug, PartialEq)]
enum To {
    Anywhere,
    Address(IpAddr),
}
/// Of an address as Macs have it in memory.
fn address(p: *const u8) -> Option<To> {
    if p.is_null() {
        return None;
    }
    // SAFETY: the app's address, as long as its kind says.
    let a = unsafe {
        match *p.add(1) {
            2 => IpAddr::from(std::ptr::read(p.add(4) as *const [u8; 4])),
            30 => IpAddr::from(std::ptr::read(p.add(8) as *const [u8; 16])),
            _ => return None,
        }
    };
    Some(if a.is_unspecified() { To::Anywhere } else { To::Address(a) })
}

// ---------------------------------------------------------------- Whom to tell

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Context {
    version: isize,
    info: usize,
    retain: usize,
    release: usize,
    describe: usize,
}
#[derive(Default)]
struct Client {
    call: usize,
    context: Context,
    queue: usize,
    /// Its place in a run loop, made when the app wants one.
    source: usize,
}
impl Client {
    fn new(call: usize, c: *const Context) -> Client {
        let mut context = unsafe { c.as_ref() }.copied().unwrap_or_default();
        if context.retain != 0 && context.info != 0 {
            context.info = call_c(context.retain, &[context.info as u64]) as usize;
        }
        Client { call, context, ..Default::default() }
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        if self.context.release != 0 && self.context.info != 0 {
            call_c(self.context.release, &[self.context.info as u64]);
        }
        if self.source != 0 {
            runloop::cf_runloop_source_invalidate(self.source as *mut c_void);
            sysctl::cf_release(self.source as *mut c_void);
        }
    }
}
struct Target {
    to: To,
    client: Client,
    /// What was told last.
    flags: Option<u32>,
}
impl Default for Target {
    fn default() -> Self {
        Target { to: To::Anywhere, client: Client::default(), flags: None }
    }
}
#[derive(Default)]
struct Store {
    client: Client,
    keys: Vec<String>,
    patterns: Vec<String>,
    /// What each of those keys had when it was looked at last.
    seen: BTreeMap<String, String>,
    changed: Vec<String>,
}
/// All that wants to hear of changes, by a number that a run loop and a queue can carry.
fn watched() -> MutexGuard<'static, HashMap<usize, Weak>> {
    static W: OnceLock<Mutex<HashMap<usize, Weak>>> = OnceLock::new();
    W.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}
fn client<R>(o: Id, f: impl FnOnce(&mut Client) -> R) -> Option<R> {
    if is_a(o, TARGET) {
        Some(with::<Target, _>(o, |t| f(&mut t.client)))
    } else {
        is_a(o, STORE).then(|| with::<Store, _>(o, |s| f(&mut s.client)))
    }
}
fn listen(o: Id) {
    watched().insert(o as usize, Weak::new(o));
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let _ = obuntu_abi_darwin::gs_tls::spawn_named("network changes", || obuntu_abi_darwin::network_path::each_change(look));
    });
}
/// Looks at the networks again, and has those told for whom something is other.
fn look() {
    let all: Vec<Held> = {
        let mut w = watched();
        w.retain(|_, o| !o.is_gone());
        w.values().map(Weak::held).collect()
    };
    let now = networks();
    for o in all.iter().filter(|o| !o.get().is_null()) {
        let is_other = if is_a(o.get(), TARGET) {
            with::<Target, _>(o.get(), |t| t.flags.is_some_and(|f| f != now.flags(&t.to)))
        } else {
            pooled(|| look_at_store(o.get(), &now))
        };
        if is_other {
            wake(o.get());
        }
    }
}
/// Has an object's app told, where it wants to be.
fn wake(o: Id) {
    let Some((queue, source)) = client(o, |c| (c.queue, c.source)) else { return };
    if queue != 0 {
        queues::dispatch_async_f(queue as *mut c_void, o as *mut c_void, tell);
    }
    if source != 0 {
        runloop::cf_runloop_source_signal(source as *mut c_void);
    }
}
extern "C" fn tell(o: *mut c_void) {
    // It may be gone since.
    let Some(o) = watched().get(&(o as usize)).map(Weak::held).filter(|o| !o.get().is_null()) else { return };
    let Some((call, info)) = client(o.get(), |c| (c.call, c.context.info)) else { return };
    pooled(|| {
        if is_a(o.get(), TARGET) {
            let now = networks();
            let flags = with::<Target, _>(o.get(), |t| {
                let f = now.flags(&t.to);
                (t.flags.replace(f) != Some(f)).then_some(f)
            });
            if let (Some(f), true) = (flags, call != 0) {
                call_c(call, &[o.get() as u64, f as u64, info as u64]);
            }
            return;
        }
        let keys = with::<Store, _>(o.get(), |s| std::mem::take(&mut s.changed));
        if !keys.is_empty() && call != 0 {
            call_c(call, &[o.get() as u64, array(keys.iter().map(|k| text(k)).collect()) as u64, info as u64]);
        }
    });
}
fn source_of(o: Id, order: isize) -> *mut c_void {
    let had = client(o, |c| c.source).unwrap_or(0);
    if had != 0 {
        return had as *mut c_void;
    }
    let mut c = [0usize; 10];
    (c[1], c[9]) = (o as usize, tell as *const () as usize);
    let s = runloop::cf_runloop_source_create(std::ptr::null(), order, c.as_ptr().cast());
    client(o, |c| c.source = s as usize);
    s
}

// ---------------------------------------------------------------- SCNetworkReachability

fn target(to: To) -> Id {
    objc_retain(make(class(TARGET), Target { to, ..Default::default() }))
}
extern "C-unwind" fn t_name(_alloc: Id, name: *const c_char) -> Id {
    if name.is_null() {
        return NIL;
    }
    let n = unsafe { CStr::from_ptr(name) }.to_string_lossy();
    let n = n.trim_matches(['[', ']']);
    target(match n.parse::<IpAddr>() {
        Ok(a) if a.is_unspecified() => To::Anywhere,
        Ok(a) => To::Address(a),
        Err(_) if n.eq_ignore_ascii_case("localhost") => To::Address(Ipv4Addr::LOCALHOST.into()),
        Err(_) => To::Anywhere,
    })
}
extern "C" fn t_address(_alloc: Id, a: *const u8) -> Id {
    address(a).map_or(NIL, target)
}
extern "C" fn t_pair(_alloc: Id, own: *const u8, other: *const u8) -> Id {
    address(other).or_else(|| address(own)).map_or(NIL, target)
}
extern "C" fn t_flags(o: Id, out: *mut u32) -> bool {
    if out.is_null() || !is_a(o, TARGET) {
        return false;
    }
    let to = with::<Target, _>(o, |t| t.to.clone());
    unsafe { *out = networks().flags(&to) };
    true
}
extern "C" fn t_call(o: Id, call: usize, c: *const Context) -> bool {
    if !is_a(o, TARGET) {
        return false;
    }
    let mut new = Client::new(call, c);
    let old = with::<Target, _>(o, |t| {
        (new.queue, new.source) = (t.client.queue, std::mem::take(&mut t.client.source));
        std::mem::replace(&mut t.client, new)
    });
    drop(old);
    true
}
/// It hears how it is now, and then of each change.
fn begin(o: Id) {
    listen(o);
    with::<Target, _>(o, |t| t.flags = None);
    wake(o);
}
extern "C" fn t_schedule(o: Id, run_loop: *mut c_void, mode: *const c_void) -> bool {
    if !is_a(o, TARGET) || run_loop.is_null() {
        return false;
    }
    runloop::cf_runloop_add_source(run_loop, source_of(o, 0), mode);
    begin(o);
    true
}
extern "C" fn t_unschedule(o: Id, run_loop: *mut c_void, mode: *const c_void) -> bool {
    let s = client(o, |c| std::mem::take(&mut c.source)).unwrap_or(0) as *mut c_void;
    if s.is_null() {
        return false;
    }
    runloop::cf_runloop_remove_source(run_loop, s, mode);
    runloop::cf_runloop_source_invalidate(s);
    sysctl::cf_release(s);
    true
}
extern "C" fn t_queue(o: Id, queue: *mut c_void) -> bool {
    if !is_a(o, TARGET) {
        return false;
    }
    client(o, |c| c.queue = queue as usize);
    if queue.is_null() {
        return true;
    }
    begin(o);
    true
}

// ---------------------------------------------------------------- SCDynamicStore

fn number(n: i64) -> Id {
    send(class("NSNumber"), "numberWithLongLong:", &[n as usize])
}
fn table(all: Vec<(&str, Id)>) -> Id {
    let d = send(class("NSMutableDictionary"), "dictionary", &[]);
    for (k, v) in all.into_iter().filter(|a| !a.1.is_null()) {
        send(d, "setObject:forKey:", &[v as usize, text(k) as usize]);
    }
    d
}
fn texts(all: impl Iterator<Item = String>) -> Id {
    array(all.map(|t| text(&t)).collect())
}
fn keys_of(n: &Networks) -> Vec<String> {
    let mut all = vec!["State:/Network/Interface".to_owned(), "State:/Network/Global/DNS".into(), "State:/Network/Global/Proxies".into(), "State:/Users/ConsoleUser".into(), "Setup:/System".into(), "Setup:/Network/HostNames".into()];
    for (kind, v6) in [("IPv4", false), ("IPv6", true)] {
        if n.main(v6).is_some() {
            all.push(format!("State:/Network/Global/{kind}"));
        }
        for i in n.interfaces.iter().filter(|i| i.addresses.iter().any(|a| a.0.is_ipv6() == v6)) {
            all.push(format!("State:/Network/Interface/{}/{kind}", i.name));
        }
    }
    all.extend(n.interfaces.iter().map(|i| format!("State:/Network/Interface/{}/Link", i.name)));
    all.sort();
    all
}
fn value(key: &str, n: &Networks) -> Id {
    let host = || std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_owned();
    match key {
        "State:/Network/Interface" => return table(vec![("Interfaces", texts(n.interfaces.iter().map(|i| i.name.clone())))]),
        "State:/Network/Global/DNS" => return table(vec![("ServerAddresses", texts(obuntu_abi_darwin::resolv::system_dns_server_strings().into_iter()))]),
        "State:/Network/Global/Proxies" => return crate::proxies::table_now(),
        "State:/Users/ConsoleUser" => {
            extern "C" {
                fn getuid() -> u32;
                fn getgid() -> u32;
            }
            let (u, g) = unsafe { (getuid(), getgid()) };
            return table(vec![("Name", crate::system::ns_user_name() as Id), ("UID", number(u as i64)), ("GID", number(g as i64))]);
        }
        "Setup:/System" => return table(vec![("ComputerName", text(&host())), ("HostName", text(&host()))]),
        "Setup:/Network/HostNames" => return table(vec![("LocalHostName", text(host().split('.').next().unwrap_or_default()))]),
        _ => {}
    }
    if let Some(kind) = key.strip_prefix("State:/Network/Global/") {
        let Some(r) = (match kind {
            "IPv4" => n.main(false),
            "IPv6" => n.main(true),
            _ => None,
        }) else { return NIL };
        let router = r.router.map_or(NIL, |a| text(&a.to_string()));
        return table(vec![("PrimaryInterface", text(&r.by)), ("PrimaryService", text(&format!("OBUNTU-SVC-{}", r.by))), ("Router", router)]);
    }
    let Some((name, kind)) = key.strip_prefix("State:/Network/Interface/").and_then(|k| k.split_once('/')) else { return NIL };
    let Some(i) = n.interfaces.iter().find(|i| i.name == name) else { return NIL };
    let of = |v6: bool| i.addresses.iter().filter(move |a| a.0.is_ipv6() == v6);
    match kind {
        "Link" => table(vec![("Active", send(class("NSNumber"), "numberWithBool:", &[i.up as usize]))]),
        "IPv4" if of(false).next().is_some() => table(vec![
            ("Addresses", texts(of(false).map(|a| a.0.to_string()))),
            ("SubnetMasks", texts(of(false).map(|a| Ipv4Addr::from(u32::MAX.checked_shl(32 - a.1).unwrap_or(0)).to_string()))),
        ]),
        "IPv6" if of(true).next().is_some() => table(vec![("Addresses", texts(of(true).map(|a| a.0.to_string()))), ("PrefixLength", array(of(true).map(|a| number(a.1 as i64)).collect()))]),
        _ => NIL,
    }
}
/// Whether all of a key fits a pattern.
fn fits(key: &str, pattern: &str) -> bool {
    let p = send(class("NSPredicate"), "predicateWithFormat:argumentArray:", &[text("SELF MATCHES %@") as usize, array(vec![text(pattern)]) as usize]);
    !p.is_null() && asks(p, "evaluateWithObject:", &[text(key) as usize])
}
fn wanted(s: &Store, n: &Networks) -> Vec<String> {
    let mut all = s.keys.clone();
    if !s.patterns.is_empty() {
        all.extend(keys_of(n).into_iter().filter(|k| s.patterns.iter().any(|p| fits(k, p))));
    }
    all
}
fn seen(keys: &[String], n: &Networks) -> BTreeMap<String, String> {
    let words = |k: &str| {
        let v = value(k, n);
        if v.is_null() { None } else { string(send(v, "description", &[])) }
    };
    keys.iter().filter_map(|k| Some((k.clone(), words(k)?))).collect()
}
fn look_at_store(o: Id, n: &Networks) -> bool {
    let keys = with::<Store, _>(o, |s| wanted(s, n));
    let now = seen(&keys, n);
    with::<Store, _>(o, |s| {
        let old = std::mem::replace(&mut s.seen, now);
        let all: std::collections::BTreeSet<&String> = old.keys().chain(s.seen.keys()).collect();
        let other: Vec<String> = all.into_iter().filter(|k| old.get(*k) != s.seen.get(*k)).cloned().collect();
        for k in &other {
            if !s.changed.contains(k) {
                s.changed.push(k.clone());
            }
        }
        !other.is_empty()
    })
}
extern "C" fn s_new(_alloc: Id, _name: Id, call: usize, c: *const Context) -> Id {
    objc_retain(make(class(STORE), Store { client: Client::new(call, c), ..Default::default() }))
}
extern "C" fn s_new_with(alloc: Id, name: Id, _options: Id, call: usize, c: *const Context) -> Id {
    s_new(alloc, name, call, c)
}
extern "C" fn s_value(_store: Id, key: Id) -> Id {
    let k = string(key).unwrap_or_default();
    pooled(|| objc_retain(value(&k, &networks())))
}
extern "C" fn s_keys(_store: Id, pattern: Id) -> Id {
    let p = string(pattern).unwrap_or_default();
    pooled(|| objc_retain(texts(keys_of(&networks()).into_iter().filter(|k| fits(k, &p)))))
}
fn strings(a: Id) -> Vec<String> {
    list(a).into_iter().filter_map(string).collect()
}
extern "C" fn s_many(_store: Id, keys: Id, patterns: Id) -> Id {
    pooled(|| {
        let n = networks();
        let all = wanted(&Store { keys: strings(keys), patterns: strings(patterns), ..Default::default() }, &n);
        objc_retain(table(all.iter().map(|k| (k.as_str(), value(k, &n))).collect()))
    })
}
extern "C" fn s_watch(o: Id, keys: Id, patterns: Id) -> bool {
    if !is_a(o, STORE) {
        return false;
    }
    pooled(|| {
        let (k, p) = (strings(keys), strings(patterns));
        with::<Store, _>(o, |s| (s.keys, s.patterns) = (k, p));
        look_at_store(o, &networks());
        // It is told of changes, and this is how it is.
        with::<Store, _>(o, |s| s.changed.clear());
    });
    listen(o);
    true
}
extern "C" fn s_changed(o: Id) -> Id {
    if !is_a(o, STORE) {
        return NIL;
    }
    let all = with::<Store, _>(o, |s| std::mem::take(&mut s.changed));
    pooled(|| objc_retain(texts(all.into_iter())))
}
extern "C" fn s_source(_alloc: Id, o: Id, order: isize) -> *mut c_void {
    if !is_a(o, STORE) {
        return std::ptr::null_mut();
    }
    sysctl::cf_retain(source_of(o, order))
}
extern "C" fn s_queue(o: Id, queue: *mut c_void) -> bool {
    client(o, |c| c.queue = queue as usize).is_some()
}
extern "C" fn t_type() -> usize {
    TARGET_TYPE
}
extern "C" fn s_type() -> usize {
    STORE_TYPE
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    define::<Target>(TARGET, "NSObject");
    define::<Store>(STORE, "NSObject");
    crate::toll_free::add_type(TARGET, TARGET_TYPE);
    crate::toll_free::add_type(STORE, STORE_TYPE);
    let functions: &[(&'static str, P)] = &[
        ("_SCNetworkReachabilityCreateWithName", t_name as P),
        ("_SCNetworkReachabilityCreateWithAddress", t_address as P),
        ("_SCNetworkReachabilityCreateWithAddressPair", t_pair as P),
        ("_SCNetworkReachabilityGetFlags", t_flags as P),
        ("_SCNetworkReachabilitySetCallback", t_call as P),
        ("_SCNetworkReachabilityScheduleWithRunLoop", t_schedule as P),
        ("_SCNetworkReachabilityUnscheduleFromRunLoop", t_unschedule as P),
        ("_SCNetworkReachabilitySetDispatchQueue", t_queue as P),
        ("_SCNetworkReachabilityGetTypeID", t_type as P),
        ("_SCDynamicStoreCreate", s_new as P),
        ("_SCDynamicStoreCreateWithOptions", s_new_with as P),
        ("_SCDynamicStoreCopyValue", s_value as P),
        ("_SCDynamicStoreCopyKeyList", s_keys as P),
        ("_SCDynamicStoreCopyMultiple", s_many as P),
        ("_SCDynamicStoreSetNotificationKeys", s_watch as P),
        ("_SCDynamicStoreCopyNotifiedKeys", s_changed as P),
        ("_SCDynamicStoreCreateRunLoopSource", s_source as P),
        ("_SCDynamicStoreSetDispatchQueue", s_queue as P),
        ("_SCDynamicStoreGetTypeID", s_type as P),
    ];
    syms.extend(functions.iter().map(|&(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

    pub static NOW: Mutex<Option<Networks>> = Mutex::new(None);
    const V4: &str = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\nen5\t00000000\t0100000A\t0003\t0\t0\t100\t00000000\t0\t0\t0\nen5\t0000000A\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0\n";
    fn with_network(on: bool) -> Networks {
        let lo = Interface { name: "lo".into(), up: true, addresses: vec![(Ipv4Addr::LOCALHOST.into(), 8)] };
        let en = Interface { name: "en5".into(), up: on, addresses: if on { vec![(Ipv4Addr::new(10, 0, 0, 7).into(), 24)] } else { vec![] } };
        Networks { interfaces: vec![lo, en], routes: if on { Networks::routes(V4, "") } else { vec![] } }
    }
    #[test]
    fn what_can_be_reached_is_told_by_the_routes() {
        let (on, off) = (with_network(true), with_network(false));
        let to = |a: &str| To::Address(a.parse().unwrap());
        assert_eq!([To::Anywhere, to("8.8.8.8"), to("10.0.0.9"), to("10.0.0.7"), to("169.254.0.0"), to("2001:db8::1")].map(|t| on.flags(&t)), [2, 2, 2 | IS_DIRECT, 2 | IS_DIRECT | IS_LOCAL, 2 | IS_DIRECT, 0]);
        assert_eq!([To::Anywhere, to("8.8.8.8"), to("169.254.0.0"), to("127.0.0.1")].map(|t| off.flags(&t)), [0, 0, 0, 2 | IS_DIRECT | IS_LOCAL]);
        assert_eq!(address([16, 2, 0, 0, 10, 0, 0, 9].as_ptr()), Some(to("10.0.0.9")));
    }
    static FLAGS: AtomicU32 = AtomicU32::new(99);
    static KEYS: Mutex<Vec<String>> = Mutex::new(Vec::new());
    extern "C" fn flags_are(_o: Id, f: u32, info: usize) {
        assert_eq!(info, 5);
        FLAGS.store(f, SeqCst);
    }
    extern "C" fn keys_are(_o: Id, keys: Id, _info: usize) {
        KEYS.lock().unwrap().extend(strings(keys));
    }
    #[test]
    fn an_app_hears_when_the_network_goes_and_comes_back() {
        crate::init_foundation_classes();
        register(&mut HashMap::new());
        *NOW.lock().unwrap() = Some(with_network(true));
        let mode = text("kCFRunLoopDefaultMode");
        let turn = |what: &str, done: &dyn Fn() -> bool| {
            let from = std::time::Instant::now();
            while !done() {
                assert!(from.elapsed().as_secs() < 5, "{what}");
                runloop::cf_runloop_run_in_mode(mode as *const c_void, 0.01, true);
            }
        };
        let l = runloop::cf_runloop_get_current();
        let t = t_name(NIL, c"example.org".as_ptr());
        assert!(t_call(t, flags_are as *const () as usize, &Context { info: 5, ..Default::default() }) && t_schedule(t, l, mode as *const c_void));
        turn("how it is", &|| FLAGS.load(SeqCst) == 2);
        let s = s_new(NIL, NIL, keys_are as *const () as usize, std::ptr::null());
        let source = s_source(NIL, s, 0);
        runloop::cf_runloop_add_source(l, source, mode as *const c_void);
        pooled(|| assert!(s_watch(s, array(vec![text("State:/Network/Global/IPv4")]), array(vec![text("State:/Network/Interface/[^/]+/Link")]))));
        pooled(|| {
            let v = objc_autorelease(s_value(s, text("State:/Network/Global/IPv4")));
            assert_eq!(string(send(v, "objectForKey:", &[text("Router") as usize])).as_deref(), Some("10.0.0.1"));
        });
        *NOW.lock().unwrap() = Some(with_network(false));
        look();
        turn("that it went", &|| FLAGS.load(SeqCst) == 0 && KEYS.lock().unwrap().len() == 2);
        assert_eq!(std::mem::take(&mut *KEYS.lock().unwrap()), ["State:/Network/Global/IPv4", "State:/Network/Interface/en5/Link"]);
        *NOW.lock().unwrap() = Some(with_network(true));
        look();
        turn("that it is back", &|| FLAGS.load(SeqCst) == 2);
        assert!(t_unschedule(t, l, mode as *const c_void));
        sysctl::cf_release(source);
        for o in [t, s] {
            sysctl::cf_release(o as *mut c_void);
        }
        *NOW.lock().unwrap() = None;
    }
}
