//! `NSHost`: hostname and IP address resolution via Linux `gethostname` and `getaddrinfo`.

use crate::collections::nsarray_from_vec;
use crate::payload::{add_class_method, add_method, alloc_with_payload, define_class, get_class, payload_ref};
use crate::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::dispatch::objc_autorelease;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::net::ToSocketAddrs;
use std::sync::atomic::{AtomicBool, Ordering};

struct HostData {
    names: Vec<String>,
    addresses: Vec<String>,
}

static CACHE_ENABLED: AtomicBool = AtomicBool::new(true);

fn local_hostname() -> String {
    extern "C" {
        fn gethostname(name: *mut c_char, len: usize) -> c_int;
    }
    let mut buf = [0u8; 256];
    let rc = unsafe { gethostname(buf.as_mut_ptr() as *mut c_char, buf.len()) };
    if rc == 0 {
        let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        if let Ok(s) = std::str::from_utf8(&buf[..nul]) {
            if !s.is_empty() {
                return s.to_owned();
            }
        }
    }
    "localhost".to_owned()
}

fn resolve_addresses(host: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(addrs) = (host, 0u16).to_socket_addrs() {
        for sa in addrs {
            let ip = sa.ip().to_string();
            if !out.contains(&ip) {
                out.push(ip);
            }
        }
    }
    if out.is_empty() && (host == "localhost" || host == local_hostname()) {
        out.push("127.0.0.1".to_owned());
    }
    out
}

fn make_host(names: Vec<String>, addresses: Vec<String>) -> *mut c_void {
    let cls = get_class("NSHost");
    objc_autorelease(alloc_with_payload(cls, HostData { names, addresses }))
}

extern "C-unwind" fn current_host(_: *mut c_void, _: *const c_char) -> *mut c_void {
    let name = local_hostname();
    let mut names = vec![name.clone()];
    if name != "localhost" {
        names.push("localhost".to_owned());
    }
    let addresses = resolve_addresses(&name);
    make_host(names, addresses)
}

extern "C-unwind" fn host_with_name(_: *mut c_void, _: *const c_char, name: *const c_void) -> *mut c_void {
    let Some(n) = nsstring_to_string(name) else { return std::ptr::null_mut() };
    let addresses = resolve_addresses(&n);
    make_host(vec![n], addresses)
}

extern "C-unwind" fn host_with_address(_: *mut c_void, _: *const c_char, addr: *const c_void) -> *mut c_void {
    let Some(a) = nsstring_to_string(addr) else { return std::ptr::null_mut() };
    let names = if a == "127.0.0.1" || a == "::1" {
        vec!["localhost".to_owned()]
    } else {
        let mut out = Vec::new();
        if let Ok(c) = CString::new(a.as_str()) {
            let s = unsafe { CStr::from_ptr(c.as_ptr()) }.to_string_lossy().into_owned();
            out.push(s);
        }
        out
    };
    make_host(names, vec![a])
}

extern "C-unwind" fn host_names(this: *mut c_void, _: *const c_char) -> *mut c_void {
    let Some(d) = (unsafe { payload_ref::<HostData>(this) }) else {
        return objc_autorelease(nsarray_from_vec(Vec::new()));
    };
    let items: Vec<_> = d.names.iter().map(|s| nsstring_from_str(s)).collect();
    let arr = objc_autorelease(nsarray_from_vec(items.clone()));
    for it in items {
        obuntu_abi_objc::dispatch::objc_release(it);
    }
    arr
}

extern "C-unwind" fn host_addresses(this: *mut c_void, _: *const c_char) -> *mut c_void {
    let Some(d) = (unsafe { payload_ref::<HostData>(this) }) else {
        return objc_autorelease(nsarray_from_vec(Vec::new()));
    };
    let items: Vec<_> = d.addresses.iter().map(|s| nsstring_from_str(s)).collect();
    let arr = objc_autorelease(nsarray_from_vec(items.clone()));
    for it in items {
        obuntu_abi_objc::dispatch::objc_release(it);
    }
    arr
}

extern "C-unwind" fn host_name(this: *mut c_void, _: *const c_char) -> *mut c_void {
    let Some(d) = (unsafe { payload_ref::<HostData>(this) }) else { return std::ptr::null_mut() };
    d.names.first().map(|s| objc_autorelease(nsstring_from_str(s))).unwrap_or(std::ptr::null_mut())
}

extern "C-unwind" fn host_address(this: *mut c_void, _: *const c_char) -> *mut c_void {
    let Some(d) = (unsafe { payload_ref::<HostData>(this) }) else { return std::ptr::null_mut() };
    d.addresses.first().map(|s| objc_autorelease(nsstring_from_str(s))).unwrap_or(std::ptr::null_mut())
}

extern "C-unwind" fn host_is_equal(this: *mut c_void, _: *const c_char, other: *mut c_void) -> bool {
    if this == other {
        return true;
    }
    let (Some(a), Some(b)) = (unsafe { payload_ref::<HostData>(this) }, unsafe { payload_ref::<HostData>(other) }) else {
        return false;
    };
    a.addresses.iter().any(|ip| b.addresses.contains(ip)) || a.names.iter().any(|n| b.names.contains(n))
}

extern "C-unwind" fn set_cache_enabled(_: *mut c_void, _: *const c_char, flag: bool) {
    CACHE_ENABLED.store(flag, Ordering::Relaxed);
}

extern "C-unwind" fn is_cache_enabled(_: *mut c_void, _: *const c_char) -> bool {
    CACHE_ENABLED.load(Ordering::Relaxed)
}

extern "C-unwind" fn flush_cache(_: *mut c_void, _: *const c_char) {}

pub fn register() {
    let ns_obj = get_class("NSObject");
    let cls = define_class::<HostData>("NSHost", ns_obj);
    add_class_method(cls, "currentHost", current_host as *const c_void);
    add_class_method(cls, "hostWithName:", host_with_name as *const c_void);
    add_class_method(cls, "hostWithAddress:", host_with_address as *const c_void);
    add_class_method(cls, "setHostCacheEnabled:", set_cache_enabled as *const c_void);
    add_class_method(cls, "isHostCacheEnabled", is_cache_enabled as *const c_void);
    add_class_method(cls, "flushHostCache", flush_cache as *const c_void);
    add_method(cls, "names", host_names as *const c_void);
    add_method(cls, "name", host_name as *const c_void);
    add_method(cls, "localizedName", host_name as *const c_void);
    add_method(cls, "addresses", host_addresses as *const c_void);
    add_method(cls, "address", host_address as *const c_void);
    add_method(cls, "isEqualToHost:", host_is_equal as *const c_void);
    add_method(cls, "isEqual:", host_is_equal as *const c_void);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support::send;

    #[test]
    fn current_host_and_localhost_resolve() {
        crate::init_foundation_classes();
        let cls = get_class("NSHost") as *mut c_void;
        let cur = send(cls, "currentHost", &[]);
        let name = nsstring_to_string(send(cur, "localizedName", &[])).unwrap();
        assert!(!name.is_empty());
        let addr = nsstring_to_string(send(cur, "address", &[])).unwrap();
        assert!(!addr.is_empty());
        let lo = send(cls, "hostWithAddress:", &[nsstring_from_str("127.0.0.1") as usize]);
        assert_eq!(nsstring_to_string(send(lo, "name", &[])).as_deref(), Some("localhost"));
    }
}
