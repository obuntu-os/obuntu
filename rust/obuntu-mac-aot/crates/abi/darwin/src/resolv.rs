//! Spec-accurate Darwin `libresolv.9` (`_res_9_ninit`, `_res_9_getservers`, `_res_9_ndestroy`,
//! `_res_9_nclose`, `_res_9_init`, `_res_9_query`/`_nquery`, `_res_9_search`/`_nsearch`,
//! `_res_9_dn_expand`) backed by `/etc/resolv.conf` and glibc `libresolv.so.2`/`libc.so.6`.

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_uint, c_void, CString};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::{Mutex, OnceLock};

const DARWIN_AF_INET: u8 = 2;
const DARWIN_AF_INET6: u8 = 30;

/// Exact macOS `sizeof(struct __res_9_state)` on x86_64/arm64 (0x228 = 552 bytes).
pub const RES_9_STATE_SIZE: usize = 552;

/// Exact macOS `sizeof(union res_9_sockaddr_union)` (0x80 = 128 bytes: `char __space[128]`).
pub const RES_9_SOCKADDR_UNION_SIZE: usize = 128;

const RES_INIT: u64 = 0x0000_0001;
const RES_RECURSE: u64 = 0x0000_0040;
const RES_DEFNAMES: u64 = 0x0000_0080;
const RES_DNSRCH: u64 = 0x0000_0200;
const RES_ROTATE: u64 = 0x0000_4000;
const RES_USE_EDNS0: u64 = 0x0010_0000;

unsafe extern "C" {
    fn if_nametoindex(ifname: *const c_char) -> c_uint;
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DnsServer {
    V4(Ipv4Addr, u16),
    V6(Ipv6Addr, u32, u16),
}

impl DnsServer {
    pub fn write_darwin_union(&self, out: &mut [u8; RES_9_SOCKADDR_UNION_SIZE]) {
        out.fill(0);
        match *self {
            DnsServer::V4(ip, port) => {
                out[0] = 16; // sin_len
                out[1] = DARWIN_AF_INET;
                out[2..4].copy_from_slice(&port.to_be_bytes());
                out[4..8].copy_from_slice(&ip.octets());
            }
            DnsServer::V6(ip, scope_id, port) => {
                out[0] = 28; // sin6_len
                out[1] = DARWIN_AF_INET6;
                out[2..4].copy_from_slice(&port.to_be_bytes());
                // sin6_flowinfo = 0 at 4..8
                out[8..24].copy_from_slice(&ip.octets());
                out[24..28].copy_from_slice(&scope_id.to_ne_bytes());
            }
        }
    }

    fn from_darwin_union(raw: &[u8; RES_9_SOCKADDR_UNION_SIZE]) -> Option<Self> {
        let fam = raw[1];
        let port = u16::from_be_bytes([raw[2], raw[3]]);
        match fam {
            DARWIN_AF_INET => {
                let ip = Ipv4Addr::new(raw[4], raw[5], raw[6], raw[7]);
                Some(DnsServer::V4(ip, if port == 0 { 53 } else { port }))
            }
            DARWIN_AF_INET6 => {
                let mut octets = [0u8; 16];
                octets.copy_from_slice(&raw[8..24]);
                let scope = u32::from_ne_bytes([raw[24], raw[25], raw[26], raw[27]]);
                Some(DnsServer::V6(Ipv6Addr::from(octets), scope, if port == 0 { 53 } else { port }))
            }
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
struct ResolvConf {
    servers: Vec<DnsServer>,
    search: Vec<String>,
    retrans: i32,
    retry: i32,
    ndots: u8,
    extra_options: u64,
}

fn iface_index(name: &str) -> u32 {
    if let Ok(n) = name.parse::<u32>() {
        return n;
    }
    CString::new(name)
        .ok()
        .map(|c| unsafe { if_nametoindex(c.as_ptr()) })
        .unwrap_or(0)
}

fn parse_resolv_conf(text: &str) -> ResolvConf {
    let mut cfg = ResolvConf {
        servers: Vec::new(),
        search: Vec::new(),
        retrans: 5,
        retry: 2,
        ndots: 1,
        extra_options: 0,
    };

    for raw in text.lines() {
        let line = raw.split(['#', ';']).next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else {
            continue;
        };
        match key {
            "nameserver" => {
                let Some(tok) = parts.next() else { continue };
                if let Ok(ip4) = tok.parse::<Ipv4Addr>() {
                    cfg.servers.push(DnsServer::V4(ip4, 53));
                    continue;
                }
                let (addr_s, scope) = match tok.split_once('%') {
                    Some((a, sc)) => (a, iface_index(sc)),
                    None => (tok, 0),
                };
                if let Ok(ip6) = addr_s.parse::<Ipv6Addr>() {
                    cfg.servers.push(DnsServer::V6(ip6, scope, 53));
                }
            }
            "search" => {
                cfg.search.clear();
                for dom in parts.take(6) {
                    cfg.search.push(dom.to_string());
                }
            }
            "domain" => {
                if let Some(dom) = parts.next() {
                    cfg.search.clear();
                    cfg.search.push(dom.to_string());
                }
            }
            "options" => {
                for opt in parts {
                    if let Some(v) = opt.strip_prefix("ndots:") {
                        if let Ok(n) = v.parse::<u8>() {
                            cfg.ndots = n.min(15);
                        }
                    } else if let Some(v) = opt.strip_prefix("timeout:") {
                        if let Ok(n) = v.parse::<i32>() {
                            cfg.retrans = n.clamp(1, 30);
                        }
                    } else if let Some(v) = opt.strip_prefix("attempts:") {
                        if let Ok(n) = v.parse::<i32>() {
                            cfg.retry = n.clamp(1, 5);
                        }
                    } else if opt == "rotate" {
                        cfg.extra_options |= RES_ROTATE;
                    } else if opt == "edns0" {
                        cfg.extra_options |= RES_USE_EDNS0;
                    }
                }
            }
            _ => {}
        }
    }

    if cfg.servers.is_empty() {
        cfg.servers.push(DnsServer::V4(Ipv4Addr::new(127, 0, 0, 53), 53));
        cfg.servers.push(DnsServer::V4(Ipv4Addr::new(1, 1, 1, 1), 53));
    }
    cfg
}

fn read_system_resolv_conf() -> ResolvConf {
    let text = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
    parse_resolv_conf(&text)
}

fn res_states() -> &'static Mutex<HashMap<usize, Vec<DnsServer>>> {
    static S: OnceLock<Mutex<HashMap<usize, Vec<DnsServer>>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Populate macOS 64-bit `struct __res_9_state` (552 bytes):
/// - `+0`: `retrans: i32`
/// - `+4`: `retry: i32`
/// - `+8`: `options: u64`
/// - `+16`: `nscount: i32`
/// - `+20`: `nsaddr_list[3]` (3 x 16-byte Darwin `sockaddr_in`)
/// - `+68`: `id: u16`
/// - `+72`: `dnsrch[7]` (7 x `*mut c_char`, NULL-terminated, pointing into `defdname`)
/// - `+128`: `defdname[256]`
/// - `+384`: `pfcode: u64`
/// - `+392`: `ndots:4 | nsort:4`
unsafe fn populate_res_9_state(statp: *mut u8, cfg: &ResolvConf) {
    if statp.is_null() {
        return;
    }
    unsafe {
        std::ptr::write_bytes(statp, 0, RES_9_STATE_SIZE);
        (statp as *mut i32).write_unaligned(cfg.retrans);
        (statp.add(4) as *mut i32).write_unaligned(cfg.retry);
        let opts = RES_INIT | RES_RECURSE | RES_DEFNAMES | RES_DNSRCH | cfg.extra_options;
        (statp.add(8) as *mut u64).write_unaligned(opts);

        let mut n4 = 0usize;
        for srv in &cfg.servers {
            if let DnsServer::V4(ip, port) = *srv {
                if n4 < 3 {
                    let slot = statp.add(20 + n4 * 16);
                    *slot = 16; // sin_len
                    *slot.add(1) = DARWIN_AF_INET;
                    std::ptr::copy_nonoverlapping(port.to_be_bytes().as_ptr(), slot.add(2), 2);
                    std::ptr::copy_nonoverlapping(ip.octets().as_ptr(), slot.add(4), 4);
                    n4 += 1;
                }
            }
        }
        (statp.add(16) as *mut i32).write_unaligned(n4 as i32);

        // Populate self-contained defdname[256] + dnsrch[7] pointers
        let defdname = statp.add(128);
        let dnsrch = statp.add(72) as *mut *mut c_char;
        let mut cursor = 0usize;
        let mut srch_idx = 0usize;
        for dom in &cfg.search {
            if srch_idx >= 6 {
                break;
            }
            let bytes = dom.as_bytes();
            if bytes.is_empty() || cursor + bytes.len() + 1 > 256 {
                continue;
            }
            let dst = defdname.add(cursor);
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
            *dst.add(bytes.len()) = 0;
            dnsrch.add(srch_idx).write_unaligned(dst as *mut c_char);
            cursor += bytes.len() + 1;
            srch_idx += 1;
        }
        dnsrch.add(srch_idx).write_unaligned(std::ptr::null_mut());

        *statp.add(392) = cfg.ndots & 0x0f; // ndots (low 4 bits), nsort = 0
    }
}

pub extern "C" fn res_9_init() -> c_int {
    let cfg = read_system_resolv_conf();
    res_states()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(0, cfg.servers);
    0
}

pub extern "C" fn res_9_ninit(statp: *mut u8) -> c_int {
    if statp.is_null() {
        return -1;
    }
    let cfg = read_system_resolv_conf();
    unsafe { populate_res_9_state(statp, &cfg) };
    res_states()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(statp as usize, cfg.servers);
    0
}

pub extern "C" fn res_9_ndestroy(statp: *mut u8) {
    if !statp.is_null() {
        res_states()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(statp as usize));
    }
}

pub extern "C" fn res_9_getservers(
    statp: *const u8,
    set: *mut [u8; RES_9_SOCKADDR_UNION_SIZE],
    cnt: c_int,
) -> c_int {
    if cnt <= 0 || set.is_null() {
        return 0;
    }
    let key = statp as usize;
    let servers = {
        let g = res_states().lock().unwrap_or_else(|e| e.into_inner());
        g.get(&key)
            .cloned()
            .unwrap_or_else(|| read_system_resolv_conf().servers)
    };
    let n = (cnt as usize).min(servers.len());
    for (i, srv) in servers.iter().take(n).enumerate() {
        srv.write_darwin_union(unsafe { &mut *set.add(i) });
    }
    n as c_int
}

pub extern "C" fn res_9_setservers(
    statp: *mut u8,
    set: *const [u8; RES_9_SOCKADDR_UNION_SIZE],
    cnt: c_int,
) {
    if statp.is_null() {
        return;
    }
    let mut parsed = Vec::new();
    if !set.is_null() && cnt > 0 {
        for i in 0..(cnt as usize).min(16) {
            let entry = unsafe { &*set.add(i) };
            if let Some(srv) = DnsServer::from_darwin_union(entry) {
                parsed.push(srv);
            }
        }
    }
    res_states()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(statp as usize, parsed);
}

// --- Dynamic lookup into host glibc/libresolv for res_query / res_search / dn_expand ---

type ResQueryFn = unsafe extern "C" fn(*const c_char, c_int, c_int, *mut u8, c_int) -> c_int;
type DnExpandFn = unsafe extern "C" fn(*const u8, *const u8, *const u8, *mut c_char, c_int) -> c_int;

type ResMkQueryFn = unsafe extern "C" fn(c_int, *const c_char, c_int, c_int, *const u8, c_int, *const u8, *mut u8, c_int) -> c_int;
type ResSendFn = unsafe extern "C" fn(*const u8, c_int, *mut u8, c_int) -> c_int;

struct HostResolv {
    res_mkquery: Option<ResMkQueryFn>,
    res_send: Option<ResSendFn>,
    res_query: Option<ResQueryFn>,
    res_search: Option<ResQueryFn>,
    dn_expand: Option<DnExpandFn>,
}

fn host_resolv() -> &'static HostResolv {
    static LIB: OnceLock<HostResolv> = OnceLock::new();
    LIB.get_or_init(|| {
        const RTLD_LAZY: c_int = 1;
        let libs = [b"libc.so.6\0".as_slice(), b"libresolv.so.2\0".as_slice()];
        let find = |names: &[&[u8]]| -> *mut c_void {
            for lib in libs {
                let h = unsafe { dlopen(lib.as_ptr() as *const c_char, RTLD_LAZY) };
                if h.is_null() {
                    continue;
                }
                for sym in names {
                    let p = unsafe { dlsym(h, sym.as_ptr() as *const c_char) };
                    if !p.is_null() {
                        return p;
                    }
                }
            }
            std::ptr::null_mut()
        };
        let q = find(&[b"res_query\0", b"__res_query\0"]);
        let s = find(&[b"res_search\0", b"__res_search\0"]);
        let e = find(&[b"dn_expand\0", b"__dn_expand\0"]);
        let m = find(&[b"res_mkquery\0", b"__res_mkquery\0"]);
        let d = find(&[b"res_send\0", b"__res_send\0"]);
        HostResolv {
            res_mkquery: if m.is_null() { None } else { Some(unsafe { std::mem::transmute(m) }) },
            res_send: if d.is_null() { None } else { Some(unsafe { std::mem::transmute(d) }) },
            res_query: if q.is_null() { None } else { Some(unsafe { std::mem::transmute(q) }) },
            res_search: if s.is_null() { None } else { Some(unsafe { std::mem::transmute(s) }) },
            dn_expand: if e.is_null() { None } else { Some(unsafe { std::mem::transmute(e) }) },
        }
    })
}

pub extern "C" fn res_9_query(
    dname: *const c_char,
    class: c_int,
    ty: c_int,
    answer: *mut u8,
    anslen: c_int,
) -> c_int {
    match host_resolv().res_query {
        Some(f) => unsafe { f(dname, class, ty, answer, anslen) },
        None => -1,
    }
}

pub extern "C" fn res_9_nquery(
    _statp: *mut u8,
    dname: *const c_char,
    class: c_int,
    ty: c_int,
    answer: *mut u8,
    anslen: c_int,
) -> c_int {
    res_9_query(dname, class, ty, answer, anslen)
}

#[allow(clippy::too_many_arguments)]
pub extern "C" fn res_9_mkquery(op: c_int, name: *const c_char, class: c_int, ty: c_int, data: *const u8, n: c_int, more: *const u8, to: *mut u8, room: c_int) -> c_int {
    host_resolv().res_mkquery.map_or(-1, |f| unsafe { f(op, name, class, ty, data, n, more, to, room) })
}
#[allow(clippy::too_many_arguments)]
pub extern "C" fn res_9_nmkquery(_statp: *mut u8, op: c_int, name: *const c_char, class: c_int, ty: c_int, data: *const u8, n: c_int, more: *const u8, to: *mut u8, room: c_int) -> c_int {
    res_9_mkquery(op, name, class, ty, data, n, more, to, room)
}
pub extern "C" fn res_9_send(message: *const u8, n: c_int, answer: *mut u8, room: c_int) -> c_int {
    host_resolv().res_send.map_or(-1, |f| unsafe { f(message, n, answer, room) })
}
pub extern "C" fn res_9_nsend(_statp: *mut u8, message: *const u8, n: c_int, answer: *mut u8, room: c_int) -> c_int {
    res_9_send(message, n, answer, room)
}

pub extern "C" fn res_9_search(
    dname: *const c_char,
    class: c_int,
    ty: c_int,
    answer: *mut u8,
    anslen: c_int,
) -> c_int {
    match host_resolv().res_search {
        Some(f) => unsafe { f(dname, class, ty, answer, anslen) },
        None => -1,
    }
}

pub extern "C" fn res_9_nsearch(
    _statp: *mut u8,
    dname: *const c_char,
    class: c_int,
    ty: c_int,
    answer: *mut u8,
    anslen: c_int,
) -> c_int {
    res_9_search(dname, class, ty, answer, anslen)
}

pub extern "C" fn res_9_dn_expand(
    msg: *const u8,
    eom: *const u8,
    comp_dn: *const u8,
    exp_dn: *mut c_char,
    length: c_int,
) -> c_int {
    match host_resolv().dn_expand {
        Some(f) => unsafe { f(msg, eom, comp_dn, exp_dn, length) },
        None => -1,
    }
}

pub fn system_dns_server_strings() -> Vec<String> {
    read_system_resolv_conf()
        .servers
        .into_iter()
        .map(|s| match s {
            DnsServer::V4(ip, _) => ip.to_string(),
            DnsServer::V6(ip, _, _) => ip.to_string(),
        })
        .collect()
}

// --- macOS `<dnsinfo.h>` `dns_configuration_*` (`#pragma pack(4)`) ---
// Required by Chromium `DnsConfigServicePosix::ReadConfigNow` via
// `dlopen("/usr/lib/libSystem.dylib", RTLD_LAZY | RTLD_NOLOAD)` + `dlsym`.

#[repr(C, packed(4))]
pub struct DarwinDnsResolver {
    pub domain: *mut c_char,
    pub n_nameserver: i32,
    pub nameserver: *mut *mut u8,
    pub port: u16,
    pub _pad0: u16,
    pub n_search: i32,
    pub search: *mut *mut c_char,
    pub n_sortaddr: i32,
    pub sortaddr: *mut *mut c_void,
    pub options: *mut c_char,
    pub timeout: u32,
    pub search_order: u32,
    pub if_index: u32,
    pub flags: u32,
    pub reach_flags: u32,
    pub reserved: [u32; 5],
}

#[repr(C, packed(4))]
pub struct DarwinDnsConfig {
    pub n_resolver: i32,
    pub resolver: *mut *mut DarwinDnsResolver,
    pub n_scoped_resolver: i32,
    pub scoped_resolver: *mut *mut DarwinDnsResolver,
    pub reserved: [u32; 5],
}

const _: () = assert!(std::mem::offset_of!(DarwinDnsConfig, n_resolver) == 0x00);
const _: () = assert!(std::mem::offset_of!(DarwinDnsConfig, resolver) == 0x04);
const _: () = assert!(std::mem::offset_of!(DarwinDnsResolver, n_nameserver) == 0x08);
const _: () = assert!(std::mem::offset_of!(DarwinDnsResolver, nameserver) == 0x0c);
const _: () = assert!(std::mem::offset_of!(DarwinDnsResolver, options) == 0x30);

struct OwnedDnsConfig {
    _sockaddrs: Vec<Box<[u8; 28]>>,
    _ns_ptrs: Box<[*mut u8]>,
    _resolver: Box<DarwinDnsResolver>,
    _resolver_ptrs: Box<[*mut DarwinDnsResolver]>,
}

unsafe impl Send for OwnedDnsConfig {}

fn dns_configs() -> &'static Mutex<HashMap<usize, OwnedDnsConfig>> {
    static M: OnceLock<Mutex<HashMap<usize, OwnedDnsConfig>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

pub extern "C" fn dns_configuration_notify_key() -> *const c_char {
    b"com.apple.system.SystemConfiguration.DNSConfiguration\0".as_ptr() as *const c_char
}

pub extern "C" fn dns_configuration_copy() -> *mut DarwinDnsConfig {
    let cfg = read_system_resolv_conf();
    let mut sockaddrs: Vec<Box<[u8; 28]>> = Vec::with_capacity(cfg.servers.len());
    let mut ns_ptrs_vec: Vec<*mut u8> = Vec::with_capacity(cfg.servers.len());
    for srv in &cfg.servers {
        let mut sa = Box::new([0u8; 28]);
        match *srv {
            DnsServer::V4(ip, port) => {
                sa[0] = 16;
                sa[1] = DARWIN_AF_INET;
                sa[2..4].copy_from_slice(&port.to_be_bytes());
                sa[4..8].copy_from_slice(&ip.octets());
            }
            DnsServer::V6(ip, scope, port) => {
                sa[0] = 28;
                sa[1] = DARWIN_AF_INET6;
                sa[2..4].copy_from_slice(&port.to_be_bytes());
                sa[8..24].copy_from_slice(&ip.octets());
                sa[24..28].copy_from_slice(&scope.to_ne_bytes());
            }
        }
        ns_ptrs_vec.push(sa.as_mut_ptr());
        sockaddrs.push(sa);
    }
    let mut ns_ptrs = ns_ptrs_vec.into_boxed_slice();
    let mut resolver = Box::new(DarwinDnsResolver {
        domain: std::ptr::null_mut(),
        n_nameserver: ns_ptrs.len() as i32,
        nameserver: if ns_ptrs.is_empty() { std::ptr::null_mut() } else { ns_ptrs.as_mut_ptr() },
        port: 53,
        _pad0: 0,
        n_search: 0,
        search: std::ptr::null_mut(),
        n_sortaddr: 0,
        sortaddr: std::ptr::null_mut(),
        options: std::ptr::null_mut(),
        timeout: cfg.retrans.max(1) as u32,
        search_order: 0,
        if_index: 0,
        flags: 0,
        reach_flags: 2, // kSCNetworkReachabilityFlagsReachable
        reserved: [0; 5],
    });
    let mut resolver_ptrs = vec![(&mut *resolver) as *mut DarwinDnsResolver].into_boxed_slice();
    let out = Box::into_raw(Box::new(DarwinDnsConfig {
        n_resolver: 1,
        resolver: resolver_ptrs.as_mut_ptr(),
        n_scoped_resolver: 0,
        scoped_resolver: std::ptr::null_mut(),
        reserved: [0; 5],
    }));
    dns_configs().lock().unwrap_or_else(|e| e.into_inner()).insert(
        out as usize,
        OwnedDnsConfig {
            _sockaddrs: sockaddrs,
            _ns_ptrs: ns_ptrs,
            _resolver: resolver,
            _resolver_ptrs: resolver_ptrs,
        },
    );
    out
}

pub extern "C" fn dns_configuration_free(cfg: *mut DarwinDnsConfig) {
    if cfg.is_null() {
        return;
    }
    let removed = dns_configs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&(cfg as usize));
    if removed.is_some() {
        unsafe { drop(Box::from_raw(cfg)); }
    }
}

pub fn register_resolv_symbols(syms: &mut HashMap<&'static str, usize>) {
    syms.insert("_res_9_init", res_9_init as *const () as usize);
    syms.insert("_res_init", res_9_init as *const () as usize);
    syms.insert("_res_9_ninit", res_9_ninit as *const () as usize);
    syms.insert("_res_ninit", res_9_ninit as *const () as usize);
    syms.insert("_res_9_ndestroy", res_9_ndestroy as *const () as usize);
    syms.insert("_res_9_nclose", res_9_ndestroy as *const () as usize);
    syms.insert("_res_nclose", res_9_ndestroy as *const () as usize);
    syms.insert("_res_9_getservers", res_9_getservers as *const () as usize);
    syms.insert("_res_9_setservers", res_9_setservers as *const () as usize);
    syms.insert("_res_9_query", res_9_query as *const () as usize);
    syms.insert("_res_query", res_9_query as *const () as usize);
    syms.insert("_res_9_nquery", res_9_nquery as *const () as usize);
    syms.insert("_res_nquery", res_9_nquery as *const () as usize);
    syms.insert("_res_9_mkquery", res_9_mkquery as *const () as usize);
    syms.insert("_res_9_nmkquery", res_9_nmkquery as *const () as usize);
    syms.insert("_res_9_send", res_9_send as *const () as usize);
    syms.insert("_res_9_nsend", res_9_nsend as *const () as usize);
    syms.insert("_res_9_search", res_9_search as *const () as usize);
    syms.insert("_res_search", res_9_search as *const () as usize);
    syms.insert("_res_9_nsearch", res_9_nsearch as *const () as usize);
    syms.insert("_res_nsearch", res_9_nsearch as *const () as usize);
    syms.insert("_res_9_dn_expand", res_9_dn_expand as *const () as usize);
    syms.insert("_dn_expand", res_9_dn_expand as *const () as usize);
    syms.insert("_dns_configuration_notify_key", dns_configuration_notify_key as *const () as usize);
    syms.insert("_dns_configuration_copy", dns_configuration_copy as *const () as usize);
    syms.insert("_dns_configuration_free", dns_configuration_free as *const () as usize);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;

    #[test]
    fn a_question_is_written_as_it_is_sent() {
        let mut b = [0u8; 64];
        let n = res_9_nmkquery(std::ptr::null_mut(), 0, c"ab.c".as_ptr(), 1, 1, std::ptr::null(), 0, std::ptr::null(), b.as_mut_ptr(), 64);
        assert_eq!(n, 22);
        assert_eq!(&b[4..22], b"\0\x01\0\0\0\0\0\0\x02ab\x01c\0\0\x01\0\x01");
    }

    #[test]
    fn res_9_ninit_getservers_ndestroy_and_parse_resolv_conf() {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        for sym in [
            "_res_9_ninit",
            "_res_9_getservers",
            "_res_9_ndestroy",
            "_res_9_nclose",
            "_res_9_init",
            "_res_9_dn_expand",
            "_res_9_nquery",
            "_res_9_nsearch",
            "_dns_configuration_notify_key",
            "_dns_configuration_copy",
            "_dns_configuration_free",
        ] {
            assert!(syms.contains_key(sym), "missing symbol {sym}");
        }

        // Verify macOS <dnsinfo.h> dns_configuration_* packed(4) layout matches Chromium DnsConfigServicePosix
        let nkey = dns_configuration_notify_key();
        assert!(!nkey.is_null());
        assert_eq!(
            unsafe { CStr::from_ptr(nkey).to_str().unwrap() },
            "com.apple.system.SystemConfiguration.DNSConfiguration"
        );
        let dcfg = dns_configuration_copy();
        assert!(!dcfg.is_null());
        unsafe {
            let n_res = std::ptr::addr_of!((*dcfg).n_resolver).read_unaligned();
            let res_arr = std::ptr::addr_of!((*dcfg).resolver).read_unaligned();
            assert_eq!(n_res, 1);
            assert!(!res_arr.is_null());
            let r0 = *res_arr;
            assert!(!r0.is_null());
            let n_ns = std::ptr::addr_of!((*r0).n_nameserver).read_unaligned();
            let opts = std::ptr::addr_of!((*r0).options).read_unaligned();
            assert!(n_ns >= 1);
            assert!(opts.is_null());
        }
        dns_configuration_free(dcfg);

        // 1. Live res_9_ninit -> res_9_getservers -> res_9_ndestroy (matching Chromium MAXNS = 3)
        let mut state = [0xAAu8; RES_9_STATE_SIZE];
        assert_eq!(res_9_ninit(state.as_mut_ptr()), 0);

        let retrans = i32::from_ne_bytes(state[0..4].try_into().unwrap());
        let retry = i32::from_ne_bytes(state[4..8].try_into().unwrap());
        let options = u64::from_ne_bytes(state[8..16].try_into().unwrap());
        assert!(retrans >= 1);
        assert!(retry >= 1);
        assert_ne!(options & RES_INIT, 0, "RES_INIT must be set at offset +8");

        let mut addrs = [[0u8; RES_9_SOCKADDR_UNION_SIZE]; 3];
        assert_eq!(std::mem::size_of_val(&addrs), 3 * 128);
        let n = res_9_getservers(state.as_ptr(), addrs.as_mut_ptr(), 3);
        assert!(n >= 1 && n <= 3, "expected 1..=3 servers, got {n}");

        let first = &addrs[0];
        assert!(first[1] == DARWIN_AF_INET || first[1] == DARWIN_AF_INET6);
        if first[1] == DARWIN_AF_INET {
            assert_eq!(first[0], 16); // sin_len
            assert_eq!(u16::from_be_bytes([first[2], first[3]]), 53);
            assert_ne!(&first[4..8], &[0, 0, 0, 0]);
        } else {
            assert_eq!(first[0], 28); // sin6_len
            assert_eq!(u16::from_be_bytes([first[2], first[3]]), 53);
        }

        res_9_ndestroy(state.as_mut_ptr());

        // 2. Parser + populated struct fields (search/dnsrch/ndots/timeout/attempts + IPv4 & IPv6)
        let sample = "\
            # comment\n\
            search corp.local example.com\n\
            options ndots:3 timeout:4 attempts:3 rotate\n\
            nameserver 1.1.1.1\n\
            nameserver 2606:4700:4700::1111\n\
            nameserver 8.8.8.8\n\
            nameserver 9.9.9.9\n";
        let cfg = parse_resolv_conf(sample);
        assert_eq!(cfg.servers.len(), 4);
        assert_eq!(cfg.retrans, 4);
        assert_eq!(cfg.retry, 3);
        assert_eq!(cfg.ndots, 3);
        assert_eq!(cfg.search, vec!["corp.local", "example.com"]);

        let mut st2 = [0u8; RES_9_STATE_SIZE];
        unsafe { populate_res_9_state(st2.as_mut_ptr(), &cfg) };
        assert_eq!(i32::from_ne_bytes(st2[16..20].try_into().unwrap()), 3); // 3 IPv4 slots filled
        assert_eq!(st2[392] & 0x0f, 3); // ndots == 3
        let dnsrch0 = unsafe { *(st2.as_ptr().add(72) as *const *const c_char) };
        let dnsrch1 = unsafe { *(st2.as_ptr().add(80) as *const *const c_char) };
        let dnsrch2 = unsafe { *(st2.as_ptr().add(88) as *const *const c_char) };
        assert_eq!(unsafe { CStr::from_ptr(dnsrch0).to_str().unwrap() }, "corp.local");
        assert_eq!(unsafe { CStr::from_ptr(dnsrch1).to_str().unwrap() }, "example.com");
        assert!(dnsrch2.is_null());

        // Verify getservers clamps to cnt=3 even when 4 servers are parsed (Chromium cmpl $4 check!)
        res_states().lock().unwrap().insert(st2.as_ptr() as usize, cfg.servers);
        let mut out3 = [[0u8; RES_9_SOCKADDR_UNION_SIZE]; 3];
        let got = res_9_getservers(st2.as_ptr(), out3.as_mut_ptr(), 3);
        assert_eq!(got, 3);
        assert_eq!(out3[0][0], 16);
        assert_eq!(out3[0][1], DARWIN_AF_INET);
        assert_eq!(&out3[0][4..8], &[1, 1, 1, 1]);
        assert_eq!(out3[1][0], 28);
        assert_eq!(out3[1][1], DARWIN_AF_INET6);
        assert_eq!(u16::from_be_bytes([out3[1][2], out3[1][3]]), 53);
        assert_eq!(&out3[2][4..8], &[8, 8, 8, 8]);
        res_9_ndestroy(st2.as_mut_ptr());
    }
}
