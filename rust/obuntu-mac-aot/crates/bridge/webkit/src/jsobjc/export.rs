//! Objective-C classes and objects in JavaScript.
//!
//! Every class an app hands over gets a constructor and a prototype object, chained like the
//! class hierarchy. The methods and properties of protocols that adopt `JSExport` become
//! functions and accessors on them; everything else about the class stays hidden.

use super::managed;
use super::native::{Constructor, Method};
use super::signature::Signature;
use crate::jsc::class::{define_hidden, native_function, objc_wrapper, Kind};
use crate::jsc::engine::*;
use crate::jsc::qjs::*;
use crate::objc::*;
use obuntu_abi_objc::protocol::{objc_getProtocol, protocol_conformsToProtocol, ObjcProtocol};
use obuntu_abi_objc::runtime::{canonicalize_class_ptr, class_getMethodImplementation, class_getSuperclass, objc_retain, object_getClass, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{c_char, CStr};

const RENAME_MARK: &str = "__JS_EXPORT_AS__";

fn jsexport() -> *const ObjcProtocol {
    objc_getProtocol(c"JSExport".as_ptr())
}

/// The protocols a class itself adopts that export something, with the ones they include.
fn export_protocols(class: *const ObjcClass) -> Vec<*const ObjcProtocol> {
    let mut todo: Vec<usize> = unsafe { &*class }.protocols.read().unwrap_or_else(|e| e.into_inner()).clone();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    while let Some(p) = todo.pop() {
        let proto = p as *const ObjcProtocol;
        if proto == jsexport() || !seen.insert(p) || !protocol_conformsToProtocol(proto, jsexport()) {
            continue;
        }
        todo.extend(unsafe { &*proto }.adopted.read().unwrap_or_else(|e| e.into_inner()).iter());
        out.push(proto);
    }
    out
}

/// Does the class or an ancestor adopt a `JSExport` protocol?
pub fn exports(class: *const ObjcClass) -> bool {
    let mut k = canonicalize_class_ptr(class);
    while !k.is_null() {
        if !export_protocols(k).is_empty() {
            return true;
        }
        k = class_getSuperclass(k);
    }
    false
}

/// Every exported selector with its type encoding, and the names `JSExportAs` chose.
fn exported_methods(class: *const ObjcClass) -> (BTreeMap<String, String>, HashMap<String, String>) {
    let mut methods = BTreeMap::new();
    let mut renames = HashMap::new();
    for p in export_protocols(class) {
        for m in unsafe { &*p }.methods.read().unwrap_or_else(|e| e.into_inner()).iter() {
            let types = m.full_types.as_ref().unwrap_or(&m.types);
            let sel = unsafe { CStr::from_ptr(m.sel as *const c_char) }.to_string_lossy().into_owned();
            match sel.split_once(RENAME_MARK) {
                Some((real, name)) => {
                    renames.insert(real.to_owned(), name.trim_end_matches(':').to_owned());
                }
                // Those that may be left out are only there to tell names.
                None if m.required => {
                    methods.insert(sel, types.clone());
                }
                None => {}
            }
        }
    }
    (methods, renames)
}

/// `initWithFoo:bar:` -> `initWithFooBar`.
fn property_name(sel: &str) -> String {
    let mut parts = sel.split(':').filter(|p| !p.is_empty());
    let mut out = parts.next().unwrap_or_default().to_owned();
    for p in parts {
        let mut ch = p.chars();
        out.extend(ch.next().map(|c| c.to_ascii_uppercase()));
        out.push_str(ch.as_str());
    }
    out
}

struct Property {
    name: String,
    getter: String,
    setter: String,
}

/// Declared properties of the class hierarchy, with custom accessor names resolved.
fn declared_properties(class: *const ObjcClass) -> Vec<Property> {
    let mut out = Vec::new();
    let mut k = class;
    while !k.is_null() {
        for p in unsafe { &*k }.properties.read().unwrap_or_else(|e| e.into_inner()).iter() {
            let custom = |tag: char| p.attributes.split(',').find_map(|a| a.strip_prefix(tag).map(str::to_owned));
            let mut ch = p.name.chars();
            let upper: String = ch.next().map(|c| c.to_ascii_uppercase()).into_iter().chain(ch).collect();
            out.push(Property {
                name: p.name.clone(),
                getter: custom('G').unwrap_or_else(|| p.name.clone()),
                setter: custom('S').unwrap_or_else(|| format!("set{upper}:")),
            });
        }
        k = class_getSuperclass(k);
    }
    out
}

unsafe fn method_function(c: *mut Ctx, class: *const ObjcClass, sel: &str, types: &str, is_class_method: bool, name: &str) -> Option<JSValue> {
    let signature = Signature::of_method(types)?;
    let m = Method { class, sel: intern_sel(sel), signature, is_class_method };
    let v = unsafe { native_function(c, Kind::Host(Box::new(m)), std::ptr::null_mut(), name, false) };
    is_object(v).then_some(v)
}

unsafe fn build_class(context: Id, c: *mut Ctx, class: *const ObjcClass) -> (JSValue, JSValue) {
    unsafe {
        let q = (*c).q;
        let parent = class_getSuperclass(class);
        let parent_proto = if parent.is_null() { NULL } else { dup(class_objects(context, c, parent).1) };
        let proto = if is_object(parent_proto) { JS_NewObjectProto(q, parent_proto) } else { JS_NewObject(q) };
        free(q, parent_proto);

        let (mut methods, renames) = exported_methods(class);
        let implements = |k: *const ObjcClass, sel: &str| !class_getMethodImplementation(k, intern_sel(sel)).is_null();
        let meta = (*class).isa;
        let name = (*class).name.clone();

        let is_init = |s: &str| s.strip_prefix("init").is_some_and(|r| !r.starts_with(|ch: char| ch.is_ascii_lowercase()));
        let init = methods.iter().find(|(s, _)| is_init(s) && implements(class, s));
        let init = init.and_then(|(s, t)| Some((intern_sel(s), Signature::of_method(t)?)));
        methods.retain(|s, _| !is_init(s));
        let ctor = native_function(c, Kind::Host(Box::new(Constructor { class, init })), std::ptr::null_mut(), &name, true);
        define_hidden(c, proto, "constructor", dup(ctor), PROP_WRITABLE | PROP_CONFIGURABLE);
        define_hidden(c, ctor, "prototype", dup(proto), 0);

        for p in declared_properties(class) {
            let Some(types) = methods.remove(&p.getter) else { continue };
            let setter_types = methods.remove(&p.setter);
            let Some(getter) = method_function(c, class, &p.getter, &types, false, &p.name) else { continue };
            let setter = setter_types.and_then(|t| method_function(c, class, &p.setter, &t, false, &p.name));
            let a = JS_NewAtomLen(q, p.name.as_ptr() as *const c_char, p.name.len());
            JS_DefinePropertyGetSet(q, proto, a, getter, setter.unwrap_or(UNDEFINED), PROP_ENUMERABLE | PROP_CONFIGURABLE);
            JS_FreeAtom(q, a);
        }
        for (sel, types) in &methods {
            let name = renames.get(sel).cloned().unwrap_or_else(|| property_name(sel));
            for (k, target, is_class_method) in [(class, proto, false), (meta, ctor, true)] {
                if implements(k, sel) {
                    if let Some(f) = method_function(c, class, sel, types, is_class_method, &name) {
                        define_hidden(c, target, &name, f, PROP_WRITABLE | PROP_CONFIGURABLE);
                    }
                    break;
                }
            }
        }
        (ctor, proto)
    }
}

/// The constructor and prototype objects for a class (borrowed from the context).
unsafe fn class_objects(context: Id, c: *mut Ctx, class: *const ObjcClass) -> (JSValue, JSValue) {
    unsafe {
        // Private subclasses (KVO and the like) show up as the class they stand in for.
        let mut k = class;
        while (*k).name.starts_with('_') && !class_getSuperclass(k).is_null() {
            k = class_getSuperclass(k);
        }
        if let Some(&v) = (*c).objc_classes.get(&(k as usize)) {
            return v;
        }
        let v = build_class(context, c, k);
        (*c).objc_classes.insert(k as usize, v);
        v
    }
}

/// The constructor object for a class.
pub unsafe fn constructor(context: Id, c: *mut Ctx, class: Id) -> Ref {
    unsafe {
        let k = canonicalize_class_ptr(class as *const ObjcClass);
        grp(c).wrap(dup(class_objects(context, c, k).0))
    }
}

/// The object standing for `o`: always the same one while JavaScript still has it. It keeps `o`
/// alive.
pub unsafe fn wrapper(context: Id, c: *mut Ctx, o: Id) -> Ref {
    unsafe {
        if let Some(&u) = (*c).wrappers.get(&(o as usize)) {
            // Zero means QuickJS is about to run its finalizer.
            if *(u as *const i32) > 0 {
                return grp(c).wrap(dup(JSValue { u, tag: TAG_OBJECT }));
            }
        }
        let class = canonicalize_class_ptr(object_getClass(o));
        let proto = if class.is_null() { JS_NewObject((*c).q) } else { dup(class_objects(context, c, class).1) };
        objc_retain(o);
        let v = objc_wrapper(c, proto, o as usize);
        free((*c).q, proto);
        let r = give(c, v, std::ptr::null_mut());
        managed::refresh(grp(c));
        r
    }
}
