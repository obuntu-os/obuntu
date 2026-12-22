//! Helpers for the Objective-C classes written in Rust: strings, arrays, errors, notifications,
//! running blocks on dispatch queues, per-object state tables.

#![allow(dead_code)]

use crate::frameworks::corefoundation::cf::{self, bridge, CFTypeRef};
use crate::frameworks::objc;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn cls(name: &str) -> u64 {
    objc::class_by_name(name)
}

pub fn autorelease(o: u64) -> u64 {
    if o == 0 { 0 } else { objc::push_autorelease(o) }
}

/// New NSString (autoreleased).
pub fn ns(s: &str) -> u64 {
    autorelease(bridge::str_new(s, false) as u64)
}
/// Plain Rust string of an NSString / CFString.
pub fn text(o: u64) -> String {
    if o == 0 { String::new() } else { bridge::str_text(o as CFTypeRef).unwrap_or_default() }
}
/// New NSArray (autoreleased) holding `items` (retained by the array).
pub fn ns_array(items: &[u64]) -> u64 {
    let v: Vec<CFTypeRef> = items.iter().map(|x| *x as CFTypeRef).collect();
    autorelease(bridge::arr_new(&v, false) as u64)
}
pub fn array_items(a: u64) -> Vec<u64> {
    if a == 0 {
        return Vec::new();
    }
    bridge::arr_values(a as CFTypeRef).into_iter().map(|p| p as u64).collect()
}
pub fn ns_number_i(v: i64) -> u64 {
    autorelease(bridge::num_i64(v) as u64)
}
pub fn ns_number_f(v: f64) -> u64 {
    autorelease(bridge::num_f64(v) as u64)
}
pub fn ns_bool(v: bool) -> u64 {
    autorelease(bridge::num_bool(v) as u64)
}
pub fn dict_get(d: u64, key: &str) -> u64 {
    if d == 0 {
        return 0;
    }
    let k = bridge::str_new(key, false);
    let v = bridge::dict_get(d as CFTypeRef, k);
    cf::release(k);
    v as u64
}
pub fn dict_pairs_text(d: u64) -> Vec<(String, u64)> {
    if d == 0 {
        return Vec::new();
    }
    bridge::dict_pairs(d as CFTypeRef).into_iter().filter_map(|(k, v)| bridge::str_text(k).map(|s| (s, v as u64))).collect()
}
/// New immutable NSDictionary (autoreleased) from text keys.
pub fn ns_dict(pairs: &[(&str, u64)]) -> u64 {
    let keys: Vec<CFTypeRef> = pairs.iter().map(|(k, _)| bridge::str_new(k, false)).collect();
    let vals: Vec<CFTypeRef> = pairs.iter().map(|(_, v)| *v as CFTypeRef).collect();
    let d = bridge::dict_from(&keys, &vals, false);
    for k in keys {
        cf::release(k);
    }
    autorelease(d as u64)
}

pub fn retain(o: u64) -> u64 {
    if o != 0 {
        objc::root_retain(o);
    }
    o
}
pub fn release(o: u64) {
    if o != 0 {
        objc::root_release(o);
    }
}

pub fn send(o: u64, name: &str, args: &[u64]) -> u64 {
    unsafe { objc::msg_send(o, name, args) }
}
pub fn responds(o: u64, name: &str) -> bool {
    o != 0 && (send(o, "respondsToSelector:", &[objc::selector(name)]) & 0xff) != 0
}

pub fn make_error(domain: &str, code: i64, desc: &str) -> u64 {
    let d = ns(domain);
    let info = ns_dict(&[("NSLocalizedDescription", ns(desc))]);
    send(cls("NSError"), "errorWithDomain:code:userInfo:", &[d, code as u64, info])
}
/// Write an NSError to `*err` when the caller passed a place for it.
pub fn set_error(slot: u64, domain: &str, code: i64, desc: &str) {
    if slot != 0 {
        unsafe { *(slot as *mut u64) = make_error(domain, code, desc) };
    }
}

pub fn post_notification(name: &str, object: u64, info: u64) {
    let center = send(cls("NSNotificationCenter"), "defaultCenter", &[]);
    send(center, "postNotificationName:object:userInfo:", &[ns(name), object, info]);
}

extern "C" fn tramp(ctx: *mut std::ffi::c_void) {
    crate::frameworks::tsd::ensure();
    let f: Box<Box<dyn FnOnce() + Send>> = unsafe { Box::from_raw(ctx as *mut Box<dyn FnOnce() + Send>) };
    f();
}

/// Run `f` asynchronously on a libdispatch queue (0 = a global queue).
pub fn run_on(queue: u64, f: impl FnOnce() + Send + 'static) {
    let b: Box<Box<dyn FnOnce() + Send>> = Box::new(Box::new(f));
    crate::frameworks::dispatch::async_raw(queue as *mut std::ffi::c_void, tramp as usize, Box::into_raw(b) as usize);
}

/// Call a block with up to four integer arguments.
pub fn call_block(block: u64, args: &[u64]) {
    if block != 0 {
        crate::frameworks::blocks::invoke_args(block as *mut u8, args);
    }
}
pub fn copy_block(block: u64) -> u64 {
    crate::frameworks::blocks::copy(block as *const u8) as u64
}

/// Per-object Rust state, keyed by the Objective-C instance address.
pub struct States<T> {
    m: Mutex<Option<HashMap<u64, Arc<Mutex<T>>>>>,
}
impl<T: Default> States<T> {
    pub const fn new() -> Self {
        States { m: Mutex::new(None) }
    }
    pub fn of(&self, obj: u64) -> Arc<Mutex<T>> {
        let mut g = lock(&self.m);
        g.get_or_insert_with(HashMap::new).entry(obj).or_default().clone()
    }
    pub fn peek(&self, obj: u64) -> Option<Arc<Mutex<T>>> {
        lock(&self.m).as_ref().and_then(|m| m.get(&obj).cloned())
    }
    pub fn remove(&self, obj: u64) -> Option<Arc<Mutex<T>>> {
        lock(&self.m).as_mut().and_then(|m| m.remove(&obj))
    }
    pub fn all(&self) -> Vec<(u64, Arc<Mutex<T>>)> {
        lock(&self.m).as_ref().map(|m| m.iter().map(|(k, v)| (*k, v.clone())).collect()).unwrap_or_default()
    }
}

pub type Imp = *const ();

/// Define `name` (subclass of `sup`) and add instance (`false`) / class (`true`) methods.
pub fn define(name: &str, sup: &str, methods: &[(&str, Imp, &str, bool)]) -> u64 {
    let sc = if sup.is_empty() || sup == "NSObject" { 0 } else { objc::class_by_name(sup) };
    let c = objc::define_class(name, sc, 0);
    for (sel, imp, ty, meta) in methods {
        objc::add_method(c, sel, *imp as u64, ty, *meta);
    }
    c
}

pub fn fcc(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}
