//! Object plumbing shared by the Metal classes: per-instance Rust state, class
//! definition, descriptor property bags, errors and blocks.
#![allow(dead_code)]

use crate::frameworks::blocks;
use crate::frameworks::corefoundation::cf::{self, bridge, CFTypeRef};
use crate::frameworks::objc;
use std::any::Any;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

pub fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

type Obj = Arc<dyn Any + Send + Sync>;

fn registry() -> &'static Mutex<HashMap<u64, Obj>> {
    static R: OnceLock<Mutex<HashMap<u64, Obj>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Attach Rust state to an Objective-C instance.
pub fn put<T: Any + Send + Sync>(id: u64, v: T) -> Arc<T> {
    let a = Arc::new(v);
    lock(registry()).insert(id, a.clone() as Obj);
    a
}

/// The state attached to `id`, if it is a `T`.
pub fn get<T: Any + Send + Sync>(id: u64) -> Option<Arc<T>> {
    if id == 0 {
        return None;
    }
    let o = lock(registry()).get(&id).cloned()?;
    o.downcast::<T>().ok()
}

/// State for a descriptor-like object made with alloc/init: created on first use.
pub fn get_or<T: Any + Send + Sync>(id: u64, make: impl FnOnce() -> T) -> Arc<T> {
    let mut g = lock(registry());
    if let Some(o) = g.get(&id) {
        if let Ok(a) = o.clone().downcast::<T>() {
            return a;
        }
    }
    let a = Arc::new(make());
    g.insert(id, a.clone() as Obj);
    a
}

pub fn forget(id: u64) -> Option<Obj> {
    lock(registry()).remove(&id)
}

unsafe extern "C" fn dealloc_imp(this: u64, _: u64) {
    if let Some(o) = forget(this) {
        if let Some(b) = o.downcast_ref::<Bag>() {
            b.release_all();
        }
        drop(o);
    }
    objc::call_super_dealloc(this, dealloc_imp as *const ());
}

/// Define (or fetch) a Metal class; its instances drop their Rust state on dealloc.
pub fn class(name: &str) -> u64 {
    class_sub(name, 0)
}

pub fn class_sub(name: &str, sup: u64) -> u64 {
    let c = objc::define_class(name, sup, 0);
    objc::add_method(c, "dealloc", dealloc_imp as *const () as u64, "v@:", false);
    c
}

pub fn m(c: u64, sel: &str, imp: *const (), types: &str) {
    objc::replace_method(c, sel, imp as u64, types, false);
}
pub fn cm(c: u64, sel: &str, imp: *const (), types: &str) {
    objc::replace_method(c, sel, imp as u64, types, true);
}

/// New +1 instance of a class.
pub fn fresh(class_name: &str) -> u64 {
    let c = objc::class_by_name(class_name);
    unsafe { objc::msg_send(c, "new", &[]) }
}

pub fn autorelease(obj: u64) -> u64 {
    if obj == 0 { 0 } else { objc::push_autorelease(obj) }
}
pub fn retain(obj: u64) -> u64 {
    if obj == 0 { 0 } else { unsafe { objc::msg_send(obj, "retain", &[]) } }
}
pub fn release(obj: u64) {
    if obj != 0 {
        unsafe { objc::msg_send(obj, "release", &[]) };
    }
}
pub fn copy_obj(obj: u64) -> u64 {
    if obj == 0 { 0 } else { unsafe { objc::msg_send(obj, "copy", &[]) } }
}

pub fn nsstr(s: &str) -> u64 {
    autorelease(bridge::str_new(s, false) as u64)
}
pub fn text(s: u64) -> String {
    if s == 0 {
        return String::new();
    }
    bridge::str_text(s as CFTypeRef).unwrap_or_default()
}

pub fn sel_name(sel: u64) -> &'static str {
    // Selectors are interned C strings that live forever.
    let s = unsafe { std::ffi::CStr::from_ptr(sel as *const std::ffi::c_char) };
    s.to_str().unwrap_or("")
}

/// NSError in MTLLibraryErrorDomain (or another domain) written to `slot`.
pub fn set_error(slot: *mut u64, domain: &str, code: i64, msg: &str) {
    if slot.is_null() {
        return;
    }
    unsafe { *slot = make_error(domain, code, msg) };
}

pub fn make_error(domain: &str, code: i64, msg: &str) -> u64 {
    if std::env::var_os("OBUNTU_MAC_MTL").is_some() {
        eprintln!("obuntu-mac mtl error [{domain}:{code}]: {msg}");
    }
    let d = bridge::str_new(domain, false);
    let desc = bridge::str_new(msg, false);
    let key = bridge::str_new("NSLocalizedDescription", false);
    let info = bridge::dict_from(&[key], &[desc], false);
    let err = bridge::err_new(d, code, info);
    cf::release(d);
    cf::release(desc);
    cf::release(key);
    cf::release(info);
    autorelease(err as u64)
}

/// A retained copy of an Objective-C block, released on drop.
pub struct Block(pub u64);
unsafe impl Send for Block {}
unsafe impl Sync for Block {}
impl Block {
    pub fn new(b: u64) -> Option<Block> {
        if b == 0 {
            return None;
        }
        Some(Block(blocks::copy(b as *const u8) as u64))
    }
    pub fn call(&self, args: &[u64]) {
        blocks::invoke_args(self.0 as *mut u8, args);
    }
}
impl Drop for Block {
    fn drop(&mut self) {
        blocks::release(self.0 as *mut u8);
    }
}

// ---------------------------------------------------------------- property bags

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum K {
    /// NSUInteger / NSInteger / enum.
    U,
    /// BOOL.
    B,
    /// double / CGFloat.
    F64,
    /// float.
    F32,
    /// Strong object reference.
    O,
    /// Copied object (NSString, NSArray, NSDictionary).
    C,
    /// Child object created on first access (sub-descriptor or descriptor array).
    Child(&'static str),
}

struct PropDef {
    kind: K,
    default: u64,
}

fn defs() -> &'static Mutex<HashMap<(u64, &'static str), PropDef>> {
    static D: OnceLock<Mutex<HashMap<(u64, &'static str), PropDef>>> = OnceLock::new();
    D.get_or_init(|| Mutex::new(HashMap::new()))
}

fn intern(s: &str) -> &'static str {
    static I: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let mut g = lock(I.get_or_init(|| Mutex::new(HashMap::new())));
    if let Some(v) = g.get(s) {
        return v;
    }
    let v: &'static str = Box::leak(s.to_string().into_boxed_str());
    g.insert(s.to_string(), v);
    v
}

/// Key/value state of a descriptor object. Values are raw 64-bit: integers,
/// float bits or object ids (retained by the bag).
pub struct Bag {
    vals: Mutex<HashMap<&'static str, u64>>,
    class: u64,
}

impl Bag {
    fn release_all(&self) {
        let vals = std::mem::take(&mut *lock(&self.vals));
        for (k, v) in vals {
            if v != 0 && is_obj_kind(self.class, k) {
                release(v);
            }
        }
    }
}

fn kind_of(class: u64, key: &str) -> Option<K> {
    let g = lock(defs());
    g.get(&(class, intern(key))).map(|d| d.kind)
}

fn is_obj_kind(class: u64, key: &str) -> bool {
    if key.starts_with('#') {
        return true;
    }
    matches!(kind_of(class, key), Some(K::O | K::C | K::Child(_)))
}

fn bag(id: u64) -> Arc<Bag> {
    get_or(id, || Bag { vals: Mutex::new(HashMap::new()), class: objc::object_get_class(id) })
}

fn default_of(class: u64, key: &'static str) -> u64 {
    lock(defs()).get(&(class, key)).map(|d| d.default).unwrap_or(0)
}

/// Raw stored value or the registered default.
pub fn raw(id: u64, key: &str) -> u64 {
    if id == 0 {
        return 0;
    }
    let key = intern(key);
    let b = bag(id);
    let v = lock(&b.vals).get(key).copied();
    v.unwrap_or_else(|| default_of(b.class, key))
}
pub fn u(id: u64, key: &str) -> u64 {
    raw(id, key)
}
pub fn f64v(id: u64, key: &str) -> f64 {
    f64::from_bits(raw(id, key))
}
pub fn f32v(id: u64, key: &str) -> f32 {
    f32::from_bits(raw(id, key) as u32)
}
pub fn bv(id: u64, key: &str) -> bool {
    raw(id, key) & 0xff != 0
}
/// Object value; children are created on first access.
pub fn obj(id: u64, key: &str) -> u64 {
    if id == 0 {
        return 0;
    }
    let key = intern(key);
    let b = bag(id);
    if let Some(v) = lock(&b.vals).get(key).copied() {
        return v;
    }
    if let Some(K::Child(cls)) = kind_of(b.class, key) {
        let child = fresh(cls);
        let mut g = lock(&b.vals);
        if let Some(v) = g.get(key).copied() {
            drop(g);
            release(child);
            return v;
        }
        g.insert(key, child);
        return child;
    }
    0
}
/// Element `i` of a descriptor array (created on first access).
pub fn elem(arr: u64, i: u64) -> u64 {
    if arr == 0 {
        return 0;
    }
    let key = intern(&format!("#{i}"));
    let b = bag(arr);
    if let Some(v) = lock(&b.vals).get(key).copied() {
        return v;
    }
    let ecls = lock(&ELEM_CLASS).get(&b.class).copied();
    let Some(ecls) = ecls else { return 0 };
    let child = fresh(ecls);
    lock(&b.vals).insert(key, child);
    child
}
/// Element `i` only if it was set or touched.
pub fn elem_if(arr: u64, i: u64) -> u64 {
    if arr == 0 {
        return 0;
    }
    let key = intern(&format!("#{i}"));
    lock(&bag(arr).vals).get(key).copied().unwrap_or(0)
}
/// Highest touched index + 1 of a descriptor array.
pub fn elem_count(arr: u64) -> u64 {
    if arr == 0 {
        return 0;
    }
    lock(&bag(arr).vals).keys().filter_map(|k| k.strip_prefix('#').and_then(|n| n.parse::<u64>().ok())).map(|n| n + 1).max().unwrap_or(0)
}
pub fn set_raw(id: u64, key: &str, v: u64) {
    let key = intern(key);
    let b = bag(id);
    let objk = is_obj_kind(b.class, key);
    let old = lock(&b.vals).insert(key, v);
    if objk {
        if let Some(o) = old {
            if o != v {
                release(o);
            }
        }
    }
}
pub fn set_obj(id: u64, key: &str, v: u64) {
    let v = retain(v);
    set_raw(id, key, v);
}

unsafe extern "C" fn get_u_imp(this: u64, sel: u64) -> u64 {
    u(this, sel_name(sel))
}
unsafe extern "C" fn get_b_imp(this: u64, sel: u64) -> u8 {
    bv(this, sel_name(sel)) as u8
}
unsafe extern "C" fn get_f64_imp(this: u64, sel: u64) -> f64 {
    f64v(this, sel_name(sel))
}
unsafe extern "C" fn get_f32_imp(this: u64, sel: u64) -> f32 {
    f32v(this, sel_name(sel))
}
unsafe extern "C" fn get_o_imp(this: u64, sel: u64) -> u64 {
    obj(this, sel_name(sel))
}
fn setter_key(sel: u64) -> String {
    let n = sel_name(sel);
    let body = n.strip_prefix("set").unwrap_or(n).trim_end_matches(':');
    let mut c = body.chars();
    match c.next() {
        Some(f) => {
            // `setRAddressMode:` -> `rAddressMode`, `setLodMinClamp:` -> `lodMinClamp`; keep acronyms like `setMTLX` rare.
            f.to_lowercase().collect::<String>() + c.as_str()
        }
        None => String::new(),
    }
}
unsafe extern "C" fn set_u_imp(this: u64, sel: u64, v: u64) {
    set_raw(this, &setter_key(sel), v);
}
unsafe extern "C" fn set_b_imp(this: u64, sel: u64, v: u8) {
    set_raw(this, &setter_key(sel), (v != 0) as u64);
}
unsafe extern "C" fn set_f64_imp(this: u64, sel: u64, v: f64) {
    set_raw(this, &setter_key(sel), v.to_bits());
}
unsafe extern "C" fn set_f32_imp(this: u64, sel: u64, v: f32) {
    set_raw(this, &setter_key(sel), v.to_bits() as u64);
}
unsafe extern "C" fn set_o_imp(this: u64, sel: u64, v: u64) {
    set_obj(this, &setter_key(sel), v);
}
unsafe extern "C" fn set_c_imp(this: u64, sel: u64, v: u64) {
    let c = copy_obj(v);
    set_raw(this, &setter_key(sel), c);
}

static ELEM_CLASS: Mutex<Vec<(u64, &'static str)>> = Mutex::new(Vec::new());
trait VecMap {
    fn get(&self, k: &u64) -> Option<&&'static str>;
}
impl VecMap for Vec<(u64, &'static str)> {
    fn get(&self, k: &u64) -> Option<&&'static str> {
        self.iter().find(|(c, _)| c == k).map(|(_, v)| v)
    }
}

/// Getter/setter name pair for a property: `foo` / `setFoo:`; BOOL properties may
/// also have an `isFoo` getter.
fn setter_name(p: &str) -> String {
    let mut c = p.chars();
    let f = c.next().unwrap();
    format!("set{}{}:", f.to_uppercase(), c.as_str())
}

/// Register a descriptor class with properties `(name, kind, default)`.
pub fn bag_class(name: &str, props: &[(&'static str, K, u64)]) -> u64 {
    let c = class(name);
    m(c, "copyWithZone:", bag_copy as *const (), "@@:^v");
    m(c, "copy", bag_copy0 as *const (), "@@:");
    add_props(c, props);
    c
}

pub fn add_props(c: u64, props: &[(&'static str, K, u64)]) {
    for (p, k, d) in props {
        lock(defs()).insert((c, intern(p)), PropDef { kind: *k, default: *d });
        let setn = setter_name(p);
        match k {
            K::U => {
                m(c, p, get_u_imp as *const (), "Q@:");
                m(c, &setn, set_u_imp as *const (), "v@:Q");
            }
            K::B => {
                m(c, p, get_b_imp as *const (), "B@:");
                let mut cs = p.chars();
                let f = cs.next().unwrap();
                m(c, &format!("is{}{}", f.to_uppercase(), cs.as_str()), get_is_imp as *const (), "B@:");
                m(c, &setn, set_b_imp as *const (), "v@:B");
            }
            K::F64 => {
                m(c, p, get_f64_imp as *const (), "d@:");
                m(c, &setn, set_f64_imp as *const (), "v@:d");
            }
            K::F32 => {
                m(c, p, get_f32_imp as *const (), "f@:");
                m(c, &setn, set_f32_imp as *const (), "v@:f");
            }
            K::O | K::Child(_) => {
                m(c, p, get_o_imp as *const (), "@@:");
                m(c, &setn, set_o_imp as *const (), "v@:@");
            }
            K::C => {
                m(c, p, get_o_imp as *const (), "@@:");
                m(c, &setn, set_c_imp as *const (), "v@:@");
            }
        }
    }
}

unsafe extern "C" fn get_is_imp(this: u64, sel: u64) -> u8 {
    let n = sel_name(sel);
    let body = n.strip_prefix("is").unwrap_or(n);
    let mut c = body.chars();
    let key = match c.next() {
        Some(f) => f.to_lowercase().collect::<String>() + c.as_str(),
        None => String::new(),
    };
    bv(this, &key) as u8
}

/// Descriptor array class whose elements are `elem_class` instances.
pub fn array_class(name: &str, elem_class: &'static str) -> u64 {
    let c = bag_class(name, &[]);
    lock(&ELEM_CLASS).push((c, elem_class));
    m(c, "objectAtIndexedSubscript:", arr_get as *const (), "@@:Q");
    m(c, "setObject:atIndexedSubscript:", arr_set as *const (), "v@:@Q");
    c
}
unsafe extern "C" fn arr_get(this: u64, _: u64, i: u64) -> u64 {
    elem(this, i)
}
unsafe extern "C" fn arr_set(this: u64, _: u64, v: u64, i: u64) {
    let c = copy_obj(v);
    set_raw(this, &format!("#{i}"), c);
}

/// Deep copy of a bag: objects are retained, children and array elements copied.
fn clone_bag(this: u64) -> u64 {
    let cls = objc::object_get_class(this);
    let nu = unsafe { objc::msg_send(cls, "new", &[]) };
    let src = bag(this);
    let vals: Vec<(&'static str, u64)> = lock(&src.vals).iter().map(|(k, v)| (*k, *v)).collect();
    let dst = bag(nu);
    for (k, v) in vals {
        let nv = if k.starts_with('#') {
            copy_obj(v)
        } else {
            match kind_of(src.class, k) {
                Some(K::Child(_)) => copy_obj(v),
                Some(K::O) | Some(K::C) => retain(v),
                _ => v,
            }
        };
        lock(&dst.vals).insert(k, nv);
    }
    nu
}
unsafe extern "C" fn bag_copy(this: u64, _: u64, _zone: u64) -> u64 {
    clone_bag(this)
}
unsafe extern "C" fn bag_copy0(this: u64, _: u64) -> u64 {
    clone_bag(this)
}

/// Common `label` / `device` accessors for runtime objects.
pub struct Labelled {
    pub label: Mutex<u64>,
}

pub fn ns_array(ids: &[u64]) -> u64 {
    let refs: Vec<CFTypeRef> = ids.iter().map(|i| *i as CFTypeRef).collect();
    autorelease(bridge::arr_new(&refs, false) as u64)
}

pub fn ns_array_items(arr: u64) -> Vec<u64> {
    if arr == 0 {
        return Vec::new();
    }
    let n = unsafe { objc::msg_send(arr, "count", &[]) };
    (0..n).map(|i| unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) }).collect()
}

/// FNV-1a over bytes, for cache keys.
pub fn fnv(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}
