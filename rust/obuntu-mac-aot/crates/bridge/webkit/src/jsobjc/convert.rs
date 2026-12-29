//! Converting values between JavaScript and Foundation, following the table in Apple's
//! `JSValue.h`: undefined/nil, null/NSNull, boolean and number/NSNumber, string/NSString,
//! Array/NSArray, Date/NSDate, other objects/NSDictionary, functions/blocks, wrapper
//! objects/any other Objective-C object. Containers are converted with a work list, so depth is
//! not limited by the stack and shared or cyclic containers stay shared.

use super::export;
use super::native;
use super::signature::type_error;
use super::value::{new_value, ref_of};
use crate::jsc::api::*;
use crate::jsc::class::{obj_data, Kind};
use crate::jsc::engine::*;
use crate::jsc::object::*;
use crate::jsc::qjs::*;
use crate::objc::*;
use obuntu_abi_foundation::collections::{nsarray_to_vec, nsdict_to_pairs, nsmutablearray_from_vec, nsmutabledict_empty};
use obuntu_abi_foundation::json::nsnull_singleton;
use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_foundation::url_date::{nsdate_from_unix_secs, nsdate_to_unix_secs};
use obuntu_abi_foundation::values::{nsnumber_bool, nsnumber_double, nsnumber_to_val, NumberVal};
use obuntu_abi_objc::blocks::block_kind;
use obuntu_abi_objc::runtime::{canonicalize_class_ptr, objc_release, object_getClass};
use std::collections::HashMap;

// ----- JavaScript -> Objective-C -----

/// The Objective-C object a wrapper or class constructor stands for.
pub unsafe fn unwrap(v: JSValue) -> Option<Id> {
    match &unsafe { obj_data(v) }?.kind {
        Kind::Wrapper(w) => Some(w.obj as Id),
        Kind::Host(h) if h.objc_class() != 0 => Some(h.objc_class() as Id),
        _ => None,
    }
}

struct Container {
    source: JSValue,
    target: Id,
    is_array: bool,
}

struct ToObjc {
    c: *mut Ctx,
    made: HashMap<u64, Id>,
    todo: Vec<usize>,
    containers: Vec<Container>,
}

impl ToObjc {
    /// Converts a value (borrowed); containers are created empty and queued.
    unsafe fn convert(&mut self, v: JSValue, force_array: Option<bool>) -> Id {
        unsafe {
            let c = self.c;
            match type_of(v) {
                T_UNDEFINED | T_SYMBOL => return NIL,
                T_NULL => return nsnull_singleton(),
                T_BOOLEAN => return auto(nsnumber_bool(v.u & 1 != 0)),
                T_NUMBER => return auto(nsnumber_double(float_of(v))),
                T_STRING | T_BIGINT => {
                    let u = to_units(c, v, std::ptr::null_mut()).unwrap_or_default();
                    return ns(&String::from_utf16_lossy(&u));
                }
                _ => {}
            }
            if let Some(o) = unwrap(v) {
                return o;
            }
            if force_array.is_none() && helper(c, c"isdate", &mut [v]).u & 1 != 0 {
                return auto(nsdate_from_unix_secs(float_of(helper(c, c"time", &mut [v])) / 1000.0));
            }
            if let Some(&o) = self.made.get(&v.u) {
                return o;
            }
            let is_array = force_array.unwrap_or_else(|| JS_IsArray((*c).q, v) > 0);
            let target = auto(if is_array { nsmutablearray_from_vec(Vec::new()) } else { nsmutabledict_empty() });
            self.made.insert(v.u, target);
            self.todo.push(self.containers.len());
            // The reference keeps `v.u` from being reused while it is a key of `made`.
            self.containers.push(Container { source: dup(v), target, is_array });
            target
        }
    }

    unsafe fn fill(&mut self, i: usize, exc: *mut Ref) -> bool {
        let Container { source, target, is_array } = self.containers[i];
        unsafe {
            let c = self.c;
            let q = (*c).q;
            if is_array {
                let Some(n) = ok(c, JS_GetPropertyStr(q, source, c"length".as_ptr()), exc) else { return false };
                let len = if is_number(n) { float_of(n).max(0.0) as u32 } else { 0 };
                free(q, n);
                for i in 0..len {
                    let Some(v) = ok(c, JS_GetPropertyUint32(q, source, i), exc) else { return false };
                    let o = self.convert(v, None);
                    send(target, "addObject:", &[if o.is_null() { nsnull_singleton() } else { o } as usize]);
                    free(q, v);
                }
                return true;
            }
            let Some(keys) = ok(c, helper(c, c"keys", &mut [source]), exc) else { return false };
            let len = float_of(JS_GetPropertyStr(q, keys, c"length".as_ptr())) as u32;
            let mut fine = true;
            for i in 0..len {
                let k = JS_GetPropertyUint32(q, keys, i);
                let a = JS_ValueToAtom(q, k);
                let v = ok(c, get_property(q, source, a), exc);
                JS_FreeAtom(q, a);
                if let Some(v) = v {
                    let o = self.convert(v, None);
                    if !o.is_null() {
                        let key = self.convert(k, None);
                        send(target, "setObject:forKey:", &[o as usize, key as usize]);
                    }
                    free(q, v);
                } else {
                    fine = false;
                }
                free(q, k);
                if !fine {
                    break;
                }
            }
            free(q, keys);
            fine
        }
    }
}

unsafe fn to_objc_as(c: *mut Ctx, r: Ref, force_array: Option<bool>, exc: *mut Ref) -> Id {
    unsafe {
        let v = decode(r);
        let _l = enter(c);
        let mut w = ToObjc { c, made: HashMap::new(), todo: Vec::new(), containers: Vec::new() };
        let mut out = w.convert(v, force_array);
        while let Some(i) = w.todo.pop() {
            if !w.fill(i, exc) {
                out = NIL;
                break;
            }
        }
        for t in w.containers {
            free((*c).q, t.source);
        }
        out
    }
}

/// `-[JSValue toObject]`: autoreleased, nil for undefined.
pub unsafe fn to_objc(c: *mut Ctx, r: Ref, exc: *mut Ref) -> Id {
    unsafe { to_objc_as(c, r, None, exc) }
}

unsafe fn to_container(c: *mut Ctx, r: Ref, class: &str, exc: *mut Ref) -> Id {
    unsafe {
        let v = decode(r);
        if is_undefined(v) || is_null(v) {
            return NIL;
        }
        if let Some(o) = unwrap(v).filter(|&o| is_kind(o, class)) {
            return o;
        }
        if !is_object(v) {
            *exc = type_error(c, &format!("Cannot convert primitive to {class}"));
            return NIL;
        }
        to_objc_as(c, r, Some(class == "NSArray"), exc)
    }
}

/// Converts to a particular class, as a parameter of that type or `toObjectOfClass:` asks for.
pub unsafe fn to_class(context: Id, c: *mut Ctx, r: Ref, class: Option<&str>, exc: *mut Ref) -> Id {
    unsafe {
        match class {
            None => to_objc(c, r, exc),
            Some("JSValue") => new_value(context, r),
            Some("NSString") => to_nsstring(c, r, exc),
            Some("NSNumber") => to_nsnumber(c, r, exc),
            Some("NSDate") => to_nsdate(c, r, exc),
            Some(k @ ("NSArray" | "NSDictionary")) => to_container(c, r, k, exc),
            Some(k) => {
                let v = decode(r);
                if is_undefined(v) || is_null(v) {
                    return NIL;
                }
                if let Some(o) = unwrap(v).filter(|&o| cls(k).is_null() || is_kind(o, k)) {
                    return o;
                }
                *exc = type_error(c, "Argument does not match Objective-C Class");
                NIL
            }
        }
    }
}

pub unsafe fn to_nsstring(c: *mut Ctx, r: Ref, exc: *mut Ref) -> Id {
    unsafe {
        if let Some(o) = unwrap(decode(r)).filter(|&o| is_kind(o, "NSString")) {
            return o;
        }
        let _l = enter(c);
        to_units(c, decode(r), exc).map_or(NIL, |u| ns(&String::from_utf16_lossy(&u)))
    }
}

pub unsafe fn to_nsnumber(c: *mut Ctx, r: Ref, exc: *mut Ref) -> Id {
    unsafe {
        let v = decode(r);
        if let Some(o) = unwrap(v).filter(|&o| is_kind(o, "NSNumber")) {
            return o;
        }
        if type_of(v) == T_BOOLEAN {
            return auto(nsnumber_bool(v.u & 1 != 0));
        }
        let mut e: Ref = 0;
        let d = to_number(c, r, &mut e);
        if e != 0 {
            *exc = e;
            return NIL;
        }
        auto(nsnumber_double(d))
    }
}

pub unsafe fn to_nsdate(c: *mut Ctx, r: Ref, exc: *mut Ref) -> Id {
    unsafe {
        if let Some(o) = unwrap(decode(r)).filter(|&o| is_kind(o, "NSDate")) {
            return o;
        }
        let mut e: Ref = 0;
        let ms = to_number(c, r, &mut e);
        if e != 0 {
            *exc = e;
            return NIL;
        }
        auto(nsdate_from_unix_secs(ms / 1000.0))
    }
}

/// Numeric fields of an object (`{x, y}` for a `CGPoint` and so on).
pub unsafe fn fields(c: *mut Ctx, r: Ref, names: [&str; 2], exc: *mut Ref) -> [f64; 2] {
    names.map(|n| unsafe {
        let _l = enter(c);
        let o = JSValueToObject(c, r, exc);
        if o == 0 {
            return f64::NAN;
        }
        let s = jstr_from_str(n);
        let v = JSObjectGetProperty(c, o, s, exc);
        JSStringRelease(s);
        if v == 0 { f64::NAN } else { to_number(c, v, exc) }
    })
}

// ----- Objective-C -> JavaScript -----

struct ToJs {
    context: Id,
    c: *mut Ctx,
    rooted: Rooted,
    made: HashMap<usize, Ref>,
    todo: Vec<(Id, Ref, bool)>,
}

impl ToJs {
    unsafe fn convert(&mut self, o: Id) -> Ref {
        unsafe {
            let c = self.c;
            if o.is_null() {
                return REF_UNDEFINED;
            }
            if let Some(&r) = self.made.get(&(o as usize)) {
                return r;
            }
            if block_kind(o).is_some() {
                let f = native::function_for_block(c, o);
                return f.unwrap_or_else(|| export::wrapper(self.context, c, o));
            }
            if !canonicalize_class_ptr(o as *const _).is_null() {
                return export::constructor(self.context, c, o);
            }
            if let Some(r) = ref_of(o) {
                return r;
            }
            if let Some(r) = super::managed::ref_of(o) {
                return r;
            }
            if let Some(s) = nsstring_to_string(o) {
                return string(c, &s);
            }
            if let Some(n) = nsnumber_to_val(o) {
                return match n {
                    NumberVal::Bool(b) => JSValueMakeBoolean(c, b as Bool),
                    NumberVal::Int(i) => number(i as f64),
                    NumberVal::UInt(u) => number(u as f64),
                    NumberVal::Double(d) => number(d),
                };
            }
            if let Some(s) = nsdate_to_unix_secs(o) {
                return JSObjectMakeDate(c, 1, &number(s * 1000.0), std::ptr::null_mut());
            }
            if o == nsnull_singleton() || is_kind(o, "NSNull") {
                return REF_NULL;
            }
            let is_array = is_kind(o, "NSArray");
            if !is_array && !is_kind(o, "NSDictionary") || export::exports(object_getClass(o)) {
                return export::wrapper(self.context, c, o);
            }
            let q = (*c).q;
            let r = grp(c).wrap(if is_array { JS_NewArray(q) } else { JS_NewObject(q) });
            self.made.insert(o as usize, self.rooted.add(r));
            self.todo.push((o, r, is_array));
            r
        }
    }
}

/// Elements of any NSArray, including an app's own subclass.
pub fn array_items(a: Id) -> Vec<Id> {
    nsarray_to_vec(a).unwrap_or_else(|| {
        let n = if a.is_null() { 0 } else { send(a, "count", &[]) as usize };
        (0..n).map(|i| send(a, "objectAtIndex:", &[i])).collect()
    })
}

fn dictionary_items(d: Id) -> Vec<(Id, Id)> {
    nsdict_to_pairs(d).unwrap_or_else(|| {
        array_items(send(d, "allKeys", &[])).into_iter().map(|k| (k, send(d, "objectForKey:", &[k as usize]))).collect()
    })
}

/// Any Objective-C object as a JavaScript value.
pub unsafe fn to_js(context: Id, c: *mut Ctx, o: Id) -> Ref {
    unsafe {
        let _l = enter(c);
        let mut w = ToJs { context, c, rooted: Rooted::new(c), made: HashMap::new(), todo: Vec::new() };
        let out = w.convert(o);
        while let Some((src, target, is_array)) = w.todo.pop() {
            if is_array {
                for (i, item) in array_items(src).into_iter().enumerate() {
                    let v = w.convert(item);
                    JSObjectSetPropertyAtIndex(c, target, i as u32, v, std::ptr::null_mut());
                }
            } else {
                // Only string keys can be property names.
                for (k, item) in dictionary_items(src).into_iter().filter(|(k, _)| is_kind(*k, "NSString")) {
                    let v = w.convert(item);
                    let name = JSStringCreateWithCFString(k);
                    JSObjectSetProperty(c, target, name, v, 0, std::ptr::null_mut());
                    JSStringRelease(name);
                }
            }
        }
        out
    }
}

/// A plain object with numeric properties.
pub unsafe fn object_with(c: *mut Ctx, fields: &[(&str, f64)]) -> Ref {
    unsafe {
        let _l = enter(c);
        let o = grp(c).wrap(JS_NewObject((*c).q));
        for (name, d) in fields {
            let s = jstr_from_str(name);
            JSObjectSetProperty(c, o, s, number(*d), 0, std::ptr::null_mut());
            JSStringRelease(s);
        }
        o
    }
}

/// The JavaScript property key for a subscript object (a string, a number, a `JSValue` ...).
pub unsafe fn key(context: Id, c: *mut Ctx, k: Id) -> Ref {
    unsafe { to_js(context, c, k) }
}

/// Releases an object this module created with a +1 reference.
pub fn release(o: Id) {
    objc_release(o);
}

/// A retained `NSString` for constants.
pub fn constant_string(s: &str) -> Id {
    obuntu_abi_foundation::payload::pin_immortal(nsstring_from_str(s))
}
