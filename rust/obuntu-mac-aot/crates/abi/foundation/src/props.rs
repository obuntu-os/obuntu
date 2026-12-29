//! Declared-property storage for Foundation/AppKit classes whose state is a set of
//! `@property` values (activities, configurations, descriptors).
//!
//! A class defined with `props::define_class` gets real synthesized accessors:
//! object properties are retained (or copied) on set and released on dealloc, scalar
//! properties are stored as integers or doubles, and the getter/setter pair shares one key
//! exactly as clang's `@synthesize` does. Defaults apply until a setter runs.
//!
//! Classes that keep their own payload (AppKit views, menu items) can still declare
//! properties here: their values live in a holder object attached as an associated
//! object, which the runtime releases when the owner deallocates.

use crate::payload::payload_init_if_null;
use obuntu_abi_objc::dispatch::{objc_release, objc_retain};
use obuntu_abi_objc::runtime::{objc_msgSend, ObjcClass};
use obuntu_abi_objc::selector::{intern_sel, sel_getName};
use obuntu_abi_darwin::fast::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Copy)]
enum Val {
    Obj(usize),
    Int(u64),
    Real(f64),
}

#[derive(Default)]
pub struct PropBag {
    vals: Mutex<HashMap<&'static str, Val>>,
}

impl Drop for PropBag {
    fn drop(&mut self) {
        for (_, v) in self.vals.get_mut().unwrap().drain() {
            if let Val::Obj(p) = v {
                if p != 0 {
                    objc_release(p as *mut c_void);
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// Strong object reference (`retain`).
    Strong,
    /// `copy` object property (strings, blocks, collections).
    Copy,
    /// Non-owning object reference (`weak`/`assign` delegates).
    Assign,
    /// Integer-class scalar (`BOOL`, `NSInteger`, enums, pointers).
    Int,
    /// Floating-point scalar (`double`, `CGFloat`, `NSTimeInterval`).
    Real,
}

struct Accessor {
    key: &'static str,
    kind: Kind,
    default: u64,
}

/// Selector name -> property key, shared across classes (a selector always names one
/// property within a class hierarchy, and classes using the same selector agree on kind).
fn accessors() -> &'static Mutex<HashMap<(usize, String), Accessor>> {
    static A: OnceLock<Mutex<HashMap<(usize, String), Accessor>>> = OnceLock::new();
    A.get_or_init(|| Mutex::new(HashMap::default()))
}

static HOLDER_KEY: u8 = 0;

/// Classes defined with a `PropBag` payload slot (and so their subclasses).
fn prop_classes() -> &'static Mutex<obuntu_abi_darwin::fast::HashSet<usize>> {
    static S: OnceLock<Mutex<obuntu_abi_darwin::fast::HashSet<usize>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(std::collections::HashSet::default()))
}

/// Defines a class whose instances keep their declared properties in their own payload.
pub fn define_class(name: &str, superclass: *const ObjcClass) -> *mut ObjcClass {
    let cls = crate::payload::define_class::<PropBag>(name, superclass);
    prop_classes().lock().unwrap().insert(cls as usize);
    cls
}

fn has_prop_payload(obj: *mut c_void) -> bool {
    let set = prop_classes().lock().unwrap();
    let mut cls = obuntu_abi_objc::runtime::object_getClass(obj) as *const ObjcClass;
    while !cls.is_null() {
        if set.contains(&(cls as usize)) {
            return true;
        }
        cls = unsafe { (*cls).superclass };
    }
    false
}

fn holder_class() -> *const ObjcClass {
    static C: OnceLock<usize> = OnceLock::new();
    *C.get_or_init(|| define_class("_OBPropertyStorage", crate::payload::get_class("NSObject")) as usize) as *const ObjcClass
}

/// The property storage of `obj`: its own payload when its class reserves one, otherwise a
/// holder attached as an associated object. Objects of other classes are never written
/// into, since the word after their header belongs to their own instance variables.
pub fn bag(obj: *mut c_void) -> Option<&'static PropBag> {
    if obj.is_null() {
        return None;
    }
    if has_prop_payload(obj) {
        return unsafe { payload_init_if_null::<PropBag>(obj) };
    }
    use obuntu_abi_objc::assoc::{objc_getAssociatedObject, objc_setAssociatedObject, OBJC_ASSOCIATION_RETAIN};
    let key = &HOLDER_KEY as *const u8 as *const c_void;
    let mut holder = objc_getAssociatedObject(obj, key);
    if holder.is_null() {
        holder = obuntu_abi_objc::runtime::objc_alloc_init(holder_class());
        if holder.is_null() {
            return None;
        }
        objc_setAssociatedObject(obj, key, holder, OBJC_ASSOCIATION_RETAIN);
        objc_release(holder);
    }
    unsafe { payload_init_if_null::<PropBag>(holder) }
}

fn sel_str(sel: *const c_char) -> String {
    if sel.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(sel_getName(sel)) }.to_string_lossy().into_owned()
}

/// Finds the accessor registered for `sel` on the object's class or a superclass.
fn lookup(obj: *mut c_void, sel: *const c_char) -> Option<(&'static str, Kind, u64)> {
    let name = sel_str(sel);
    let map = accessors().lock().unwrap();
    let mut cls = obuntu_abi_objc::runtime::object_getClass(obj) as *const ObjcClass;
    while !cls.is_null() {
        if let Some(a) = map.get(&(cls as usize, name.clone())) {
            return Some((a.key, a.kind, a.default));
        }
        cls = unsafe { (*cls).superclass };
    }
    None
}

fn get_raw(obj: *mut c_void, sel: *const c_char) -> Option<(Val, Kind)> {
    let (key, kind, default) = lookup(obj, sel)?;
    let b = bag(obj)?;
    let v = b.vals.lock().unwrap().get(key).copied();
    Some((
        v.unwrap_or(match kind {
            Kind::Real => Val::Real(f64::from_bits(default)),
            Kind::Int => Val::Int(default),
            _ => Val::Obj(default as usize),
        }),
        kind,
    ))
}

extern "C-unwind" fn get_obj(obj: *mut c_void, sel: *const c_char) -> usize {
    match get_raw(obj, sel) {
        Some((Val::Obj(p), _)) => p,
        Some((Val::Int(v), _)) => v as usize,
        _ => 0,
    }
}

extern "C-unwind" fn get_real(obj: *mut c_void, sel: *const c_char) -> f64 {
    match get_raw(obj, sel) {
        Some((Val::Real(v), _)) => v,
        _ => 0.0,
    }
}

/// Stores `val` for the property behind `sel` with its declared ownership semantics.
pub fn store(obj: *mut c_void, key: &'static str, kind: Kind, val: u64) {
    let Some(b) = bag(obj) else { return };
    let new = match kind {
        Kind::Strong => {
            if val != 0 {
                objc_retain(val as *mut c_void);
            }
            Val::Obj(val as usize)
        }
        Kind::Copy => {
            let c = if val != 0 { objc_msgSend(val as *mut c_void, intern_sel("copy"), 0, 0, 0, 0) as usize } else { 0 };
            Val::Obj(c)
        }
        Kind::Assign => Val::Int(val),
        Kind::Int => Val::Int(val),
        Kind::Real => Val::Real(f64::from_bits(val)),
    };
    let old = b.vals.lock().unwrap().insert(key, new);
    if matches!(kind, Kind::Strong | Kind::Copy) {
        if let Some(Val::Obj(p)) = old {
            if p != 0 {
                objc_release(p as *mut c_void);
            }
        }
    }
}

/// Reads a stored property by key (object pointer or integer bits) for native methods.
pub fn load(obj: *mut c_void, key: &'static str) -> u64 {
    let Some(b) = bag(obj) else { return 0 };
    match b.vals.lock().unwrap().get(key) {
        Some(Val::Obj(p)) => *p as u64,
        Some(Val::Int(v)) => *v,
        Some(Val::Real(v)) => v.to_bits(),
        None => 0,
    }
}

/// The same, or `usual` when nothing was stored.
pub fn load_or(obj: *mut c_void, key: &'static str, usual: u64) -> u64 {
    let known = bag(obj).is_some_and(|b| b.vals.lock().unwrap().contains_key(key));
    if known { load(obj, key) } else { usual }
}
/// An object that keeps a `T` for `obj`, whose own class has no room for one.
pub fn companion<T: Default + 'static>(obj: *mut c_void, key: &'static str) -> *mut c_void {
    let there = load(obj, key) as *mut c_void;
    if !there.is_null() {
        return there;
    }
    let class = crate::support::define::<T>(&format!("_Obuntu.{key}"), "NSObject");
    let new = crate::support::make(class, T::default());
    store(obj, key, Kind::Strong, new as u64);
    new
}

extern "C-unwind" fn set_val(obj: *mut c_void, sel: *const c_char, val: u64) {
    if let Some((key, kind, _)) = lookup(obj, sel) {
        if kind != Kind::Real {
            store(obj, key, kind, val);
        }
    }
}

extern "C-unwind" fn set_real(obj: *mut c_void, sel: *const c_char, val: f64) {
    if let Some((key, kind, _)) = lookup(obj, sel) {
        store(obj, key, kind, val.to_bits());
    }
}

fn setter_name(key: &str) -> String {
    let mut c = key.chars();
    let first = c.next().map(|f| f.to_ascii_uppercase()).unwrap_or_default();
    format!("set{first}{}:", c.as_str())
}

/// Declares `@property key` on `cls`. `getter` overrides the getter name (`isFoo`).
pub fn property(cls: *mut ObjcClass, key: &'static str, kind: Kind, getter: Option<&str>, default: u64) {
    let getter = getter.unwrap_or(key).to_string();
    let setter = setter_name(key);
    {
        let mut map = accessors().lock().unwrap();
        map.insert((cls as usize, getter.clone()), Accessor { key, kind, default });
        map.insert((cls as usize, setter.clone()), Accessor { key, kind, default });
    }
    let _ = intern_sel(&getter);
    if kind == Kind::Real {
        typed(cls, &getter, get_real as *const c_void, c"d16@0:8");
        typed(cls, &setter, set_real as *const c_void, c"v24@0:8d16");
    } else {
        // Whether a whole number stands for yes or no is not known here.
        let types = if kind == Kind::Int { (c"", c"") } else { (c"@16@0:8", c"v24@0:8@16") };
        typed(cls, &getter, get_obj as *const c_void, types.0);
        typed(cls, &setter, set_val as *const c_void, types.1);
    }
}

fn typed(cls: *mut ObjcClass, sel: &str, f: *const c_void, types: &'static CStr) {
    let types = if types.is_empty() { std::ptr::null() } else { types.as_ptr() };
    obuntu_abi_objc::runtime::class_replaceMethod(cls, intern_sel(sel), f, types);
}

/// Declares several properties of one kind with no custom getter and zero default.
pub fn properties(cls: *mut ObjcClass, kind: Kind, keys: &[&'static str]) {
    for k in keys {
        property(cls, k, kind, None, 0);
    }
}

/// Declares `BOOL` properties whose getter is `is<Key>` (`eligibleForHandoff` ->
/// `isEligibleForHandoff`), with the given default.
pub fn bool_is_properties(cls: *mut ObjcClass, keys: &[(&'static str, bool)]) {
    for &(k, def) in keys {
        let mut c = k.chars();
        let first = c.next().map(|f| f.to_ascii_uppercase()).unwrap_or_default();
        let getter = format!("is{first}{}", c.as_str());
        property(cls, k, Kind::Int, Some(&getter), def as u64);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::payload::get_class;
    use crate::strings::{nsstring_from_str, nsstring_to_string};
    use obuntu_abi_objc::runtime::objc_alloc_init;

    #[test]
    fn synthesized_accessors_store_values() {
        crate::init_foundation_classes();
        let cls = define_class("OBPropsTestClass", get_class("NSObject"));
        property(cls, "title", Kind::Copy, None, 0);
        property(cls, "count", Kind::Int, None, 7);
        property(cls, "ratio", Kind::Real, None, 0.5f64.to_bits());
        bool_is_properties(cls, &[("enabled", true)]);
        let o = objc_alloc_init(cls);
        assert_eq!(objc_msgSend(o, intern_sel("count"), 0, 0, 0, 0) as u64, 7);
        assert_eq!(objc_msgSend(o, intern_sel("isEnabled"), 0, 0, 0, 0) as u8, 1);
        assert_eq!(get_real(o, intern_sel("ratio")), 0.5);
        set_real(o, intern_sel("setRatio:"), 2.25);
        assert_eq!(get_real(o, intern_sel("ratio")), 2.25);
        let s = nsstring_from_str("hello");
        objc_msgSend(o, intern_sel("setTitle:"), s as usize, 0, 0, 0);
        objc_msgSend(o, intern_sel("setEnabled:"), 0, 0, 0, 0);
        let t = objc_msgSend(o, intern_sel("title"), 0, 0, 0, 0) as *mut c_void;
        assert_eq!(nsstring_to_string(t).as_deref(), Some("hello"));
        assert_eq!(objc_msgSend(o, intern_sel("isEnabled"), 0, 0, 0, 0) as u8, 0);
    }
}
