//! Shared Objective-C helpers for the system frameworks (`sys::*`): class registration,
//! per-instance side tables, Foundation string/collection/error builders, dispatch queue & block
//! invocation.

use crate::frameworks::corefoundation::cf::{self, bridge, CFTypeRef};
use crate::frameworks::objc;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn cls(name: &str) -> u64 {
    objc::class_by_name(name)
}

pub fn def_class(name: &str, sup: &str, methods: &[(&str, *const (), &str, bool)]) -> u64 {
    let s = objc::class_by_name(sup);
    let c = objc::define_class(name, s, 0);
    for &(sel, imp, enc, is_cls) in methods {
        objc::add_method(c, sel, imp as u64, enc, is_cls);
    }
    c
}

pub fn alloc_init(class_name: &str) -> u64 {
    let c = cls(class_name);
    if c == 0 {
        return 0;
    }
    let a = send(c, "alloc", &[]);
    send(a, "init", &[])
}

pub fn new_inst(class_name: &str) -> u64 {
    autorelease(alloc_init(class_name))
}

pub fn autorelease(o: u64) -> u64 {
    if o == 0 { 0 } else { objc::push_autorelease(o) }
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

pub fn send(o: u64, sel: &str, args: &[u64]) -> u64 {
    if o == 0 { 0 } else { unsafe { objc::msg_send(o, sel, args) } }
}

pub fn responds(o: u64, sel: &str) -> bool {
    o != 0 && (send(o, "respondsToSelector:", &[objc::selector(sel)]) & 0xff) != 0
}

pub fn ns(s: &str) -> u64 {
    autorelease(bridge::str_new(s, false) as u64)
}

pub fn text(o: u64) -> String {
    if o == 0 { String::new() } else { bridge::str_text(o as CFTypeRef).unwrap_or_default() }
}

pub fn ns_data(bytes: &[u8]) -> u64 {
    autorelease(bridge::data_new(bytes, false) as u64)
}

pub fn data_bytes(o: u64) -> Option<Vec<u8>> {
    if o == 0 { None } else { bridge::data_bytes(o as CFTypeRef) }
}

pub fn ns_array(items: &[u64]) -> u64 {
    let v: Vec<CFTypeRef> = items.iter().map(|x| *x as CFTypeRef).collect();
    autorelease(bridge::arr_new(&v, false) as u64)
}

pub fn array_items(a: u64) -> Vec<u64> {
    if a == 0 { Vec::new() } else { bridge::arr_values(a as CFTypeRef).into_iter().map(|p| p as u64).collect() }
}

pub fn ns_num_i(v: i64) -> u64 {
    autorelease(bridge::num_i64(v) as u64)
}

pub fn ns_num_f(v: f64) -> u64 {
    autorelease(bridge::num_f64(v) as u64)
}

pub fn ns_bool(v: bool) -> u64 {
    autorelease(bridge::num_bool(v) as u64)
}

pub fn num_f64(o: u64) -> Option<f64> {
    if o == 0 { None } else { bridge::num_as_f64(o as CFTypeRef) }
}

pub fn num_i64(o: u64) -> Option<i64> {
    if o == 0 { None } else { bridge::num_as_i64(o as CFTypeRef) }
}

pub fn ns_dict(pairs: &[(&str, u64)]) -> u64 {
    let keys: Vec<CFTypeRef> = pairs.iter().map(|(k, _)| bridge::str_new(k, false)).collect();
    let vals: Vec<CFTypeRef> = pairs.iter().map(|(_, v)| *v as CFTypeRef).collect();
    let d = bridge::dict_from(&keys, &vals, false);
    for k in keys {
        cf::release(k);
    }
    autorelease(d as u64)
}

pub fn ns_dict_obj(pairs: &[(u64, u64)]) -> u64 {
    let keys: Vec<CFTypeRef> = pairs.iter().map(|(k, _)| *k as CFTypeRef).collect();
    let vals: Vec<CFTypeRef> = pairs.iter().map(|(_, v)| *v as CFTypeRef).collect();
    autorelease(bridge::dict_from(&keys, &vals, false) as u64)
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

pub fn make_error(domain: &str, code: i64, desc: &str) -> u64 {
    let d = ns(domain);
    let info = ns_dict(&[("NSLocalizedDescription", ns(desc))]);
    send(cls("NSError"), "errorWithDomain:code:userInfo:", &[d, code as u64, info])
}

pub fn set_error(slot: *mut u64, domain: &str, code: i64, desc: &str) {
    if !slot.is_null() {
        unsafe { *slot = make_error(domain, code, desc) };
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

pub fn run_on(queue: u64, f: impl FnOnce() + Send + 'static) {
    let b: Box<Box<dyn FnOnce() + Send>> = Box::new(Box::new(f));
    crate::frameworks::dispatch::async_raw(queue as *mut std::ffi::c_void, tramp as usize, Box::into_raw(b) as usize);
}

pub fn copy_block(b: u64) -> u64 {
    if b == 0 { 0 } else { crate::frameworks::blocks::copy(b as *const u8) as u64 }
}

pub fn release_block(b: u64) {
    if b != 0 {
        crate::frameworks::blocks::release(b as *mut u8);
    }
}

pub fn call_block(b: u64, args: &[u64]) {
    if b != 0 {
        crate::frameworks::blocks::invoke_args(b as *mut u8, args);
    }
}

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
