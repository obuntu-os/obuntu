//! NSHost: the local machine (`+currentHost`) or a resolved host name / address.
//! Backed by gethostname(), getifaddrs() and the system resolver (std `ToSocketAddrs`).

use super::super::corefoundation::cf::bridge;
use super::super::objc;
use super::support::*;
use std::collections::HashMap;
use std::net::{Ipv6Addr, ToSocketAddrs};
use std::sync::{LazyLock, Mutex};

#[derive(Clone, Default)]
struct HostInfo {
    names: Vec<String>,
    addresses: Vec<String>,
    local: bool,
}

static HOSTS: LazyLock<Mutex<HashMap<u64, HostInfo>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static CURRENT: LazyLock<Mutex<u64>> = LazyLock::new(|| Mutex::new(0));

pub fn register() {
    let _ = Class::new("NSHost", "NSObject")
        .meta("currentHost", host_current as *const (), "@@:")
        .meta("hostWithName:", host_with_name as *const (), "@@:@")
        .meta("hostWithAddress:", host_with_address as *const (), "@@:@")
        .meta("flushHostCache", host_flush as *const (), "v@:")
        .meta("isHostCacheEnabled", host_cache_enabled as *const (), "B@:")
        .meta("setHostCacheEnabled:", host_set_cache_enabled as *const (), "v@:B")
        .inst("name", host_name as *const (), "@@:")
        .inst("names", host_names as *const (), "@@:")
        .inst("address", host_address as *const (), "@@:")
        .inst("addresses", host_addresses as *const (), "@@:")
        .inst("localizedName", host_localized_name as *const (), "@@:")
        .inst("isEqualToHost:", host_is_equal as *const (), "B@:@")
        .inst("isEqual:", host_is_equal as *const (), "B@:@")
        .inst("hash", host_hash as *const (), "Q@:")
        .inst("description", host_description as *const (), "@@:")
        .inst("dealloc", host_dealloc as *const (), "v@:");
}

fn hostname() -> String {
    extern "C" {
        fn gethostname(b: *mut i8, n: usize) -> i32;
    }
    let mut buf = [0u8; 256];
    let rc = unsafe { gethostname(buf.as_mut_ptr() as *mut i8, buf.len()) };
    if rc != 0 {
        return "localhost".into();
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let h = String::from_utf8_lossy(&buf[..end]).into_owned();
    if h.is_empty() { "localhost".into() } else { h }
}

#[repr(C)]
struct IfAddrs {
    next: *mut IfAddrs,
    name: *const std::ffi::c_char,
    flags: u32,
    addr: *const u8, // sockaddr
    netmask: *const u8,
    ifu: *const u8,
    data: *const u8,
}

/// Every address of every network interface, as text (`127.0.0.1`, `::1`, `fe80::1%eth0`).
fn interface_addresses() -> Vec<String> {
    extern "C" {
        fn getifaddrs(ifap: *mut *mut IfAddrs) -> i32;
        fn freeifaddrs(ifa: *mut IfAddrs);
    }
    let mut out: Vec<String> = Vec::new();
    let mut head: *mut IfAddrs = std::ptr::null_mut();
    if unsafe { getifaddrs(&mut head) } != 0 {
        return out;
    }
    let mut cur = head;
    while !cur.is_null() {
        let ifa = unsafe { &*cur };
        if !ifa.addr.is_null() {
            let family = unsafe { *(ifa.addr as *const u16) };
            let text = match family {
                2 => {
                    // AF_INET: sockaddr_in { family u16, port u16, addr [u8; 4] }
                    let a = unsafe { std::slice::from_raw_parts(ifa.addr.add(4), 4) };
                    Some(format!("{}.{}.{}.{}", a[0], a[1], a[2], a[3]))
                }
                10 => {
                    // AF_INET6: sockaddr_in6 { family u16, port u16, flowinfo u32, addr [u8; 16], scope u32 }
                    let mut raw = [0u8; 16];
                    raw.copy_from_slice(unsafe { std::slice::from_raw_parts(ifa.addr.add(8), 16) });
                    let ip = Ipv6Addr::from(raw);
                    let mut s = ip.to_string();
                    if (raw[0] == 0xfe) && (raw[1] & 0xc0 == 0x80) && !ifa.name.is_null() {
                        let n = unsafe { std::ffi::CStr::from_ptr(ifa.name) }.to_string_lossy().into_owned();
                        s.push('%');
                        s.push_str(&n);
                    }
                    Some(s)
                }
                _ => None,
            };
            if let Some(t) = text {
                if !out.contains(&t) {
                    out.push(t);
                }
            }
        }
        cur = ifa.next;
    }
    unsafe { freeifaddrs(head) };
    out
}

fn local_info() -> HostInfo {
    let full = hostname();
    let mut names = vec![full.clone()];
    if let Some((short, _)) = full.split_once('.') {
        if !short.is_empty() {
            names.push(short.to_string());
        }
    }
    if !names.iter().any(|n| n == "localhost") {
        names.push("localhost".into());
    }
    HostInfo { names, addresses: interface_addresses(), local: true }
}

fn new_host(info: HostInfo) -> u64 {
    let obj = unsafe { objc::msg_send(class("NSHost"), "alloc", &[]) };
    let obj = unsafe { objc::msg_send(obj, "init", &[]) };
    if obj != 0 {
        HOSTS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, info);
    }
    obj
}

fn info_of(obj: u64) -> HostInfo {
    HOSTS.lock().unwrap_or_else(|e| e.into_inner()).get(&obj).cloned().unwrap_or_default()
}

fn str_array(items: &[String]) -> u64 {
    let objs: Vec<_> = items.iter().map(|s| bridge::str_new(s, false)).collect();
    let arr = bridge::arr_new(&objs, false);
    for o in objs {
        bridge::release(o);
    }
    autorelease(arr as u64)
}

unsafe extern "C" fn host_current(_c: u64, _: u64) -> u64 {
    let mut g = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    if *g == 0 {
        *g = new_host(local_info()); // kept for the life of the process, like Foundation's cached current host
    }
    *g
}
unsafe extern "C" fn host_with_name(_c: u64, _: u64, name: u64) -> u64 {
    let n = text(name);
    let cur = info_of(host_current(0, 0));
    if cur.names.iter().any(|x| x.eq_ignore_ascii_case(&n)) {
        return autorelease(new_host(HostInfo { names: cur.names, addresses: cur.addresses, local: true }));
    }
    let mut addrs: Vec<String> = Vec::new();
    if let Ok(it) = (n.as_str(), 0u16).to_socket_addrs() {
        for a in it {
            let s = a.ip().to_string();
            if !addrs.contains(&s) {
                addrs.push(s);
            }
        }
    }
    autorelease(new_host(HostInfo { names: vec![n], addresses: addrs, local: false }))
}
unsafe extern "C" fn host_with_address(_c: u64, _: u64, address: u64) -> u64 {
    let a = text(address);
    let cur = info_of(host_current(0, 0));
    if cur.addresses.iter().any(|x| *x == a) {
        return autorelease(new_host(HostInfo { names: cur.names, addresses: cur.addresses, local: true }));
    }
    autorelease(new_host(HostInfo { names: Vec::new(), addresses: vec![a], local: false }))
}
unsafe extern "C" fn host_flush(_c: u64, _: u64) {
    let mut g = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    *g = 0; // the next +currentHost re-reads the machine's names and interface addresses
}
static CACHE_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
unsafe extern "C" fn host_cache_enabled(_c: u64, _: u64) -> u64 {
    yes(CACHE_ON.load(std::sync::atomic::Ordering::Relaxed))
}
unsafe extern "C" fn host_set_cache_enabled(_c: u64, _: u64, on: u64) {
    CACHE_ON.store(on & 0xff != 0, std::sync::atomic::Ordering::Relaxed);
}
unsafe extern "C" fn host_name(this: u64, _: u64) -> u64 {
    match info_of(this).names.first() {
        Some(n) => ns(n),
        None => 0,
    }
}
unsafe extern "C" fn host_names(this: u64, _: u64) -> u64 {
    str_array(&info_of(this).names)
}
unsafe extern "C" fn host_address(this: u64, _: u64) -> u64 {
    // like Foundation: the first IPv4 address when there is one
    let info = info_of(this);
    match info.addresses.iter().find(|a| !a.contains(':')).or(info.addresses.first()) {
        Some(a) => ns(a),
        None => 0,
    }
}
unsafe extern "C" fn host_addresses(this: u64, _: u64) -> u64 {
    str_array(&info_of(this).addresses)
}
unsafe extern "C" fn host_localized_name(this: u64, _: u64) -> u64 {
    let info = info_of(this);
    if !info.local {
        return 0; // only the current host has a user-visible computer name
    }
    let h = info.names.first().cloned().unwrap_or_else(hostname);
    ns(h.split('.').next().unwrap_or(&h))
}
unsafe extern "C" fn host_is_equal(this: u64, _: u64, other: u64) -> u64 {
    if this == other {
        return 1;
    }
    if other == 0 || !HOSTS.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&other) {
        return 0;
    }
    let (a, b) = (info_of(this), info_of(other));
    // two hosts are equal when they share a name or an address
    yes(a.names.iter().any(|n| b.names.contains(n)) || a.addresses.iter().any(|x| b.addresses.contains(x)))
}
unsafe extern "C" fn host_hash(this: u64, _: u64) -> u64 {
    let info = info_of(this);
    let mut h: u64 = 1469598103934665603;
    for b in info.names.first().map(|s| s.as_bytes()).unwrap_or(b"") {
        h = (h ^ *b as u64).wrapping_mul(1099511628211);
    }
    h
}
unsafe extern "C" fn host_description(this: u64, _: u64) -> u64 {
    let info = info_of(this);
    ns(&format!("<NSHost {:#x}> {}", this, info.names.first().cloned().unwrap_or_default()))
}
unsafe extern "C" fn host_dealloc(this: u64, _: u64) {
    HOSTS.lock().unwrap_or_else(|e| e.into_inner()).remove(&this);
    objc::call_super_dealloc(this, host_dealloc as *const ());
}
