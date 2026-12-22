//! JavaScriptCore C API: objects, properties, functions, promises and weak references.

use super::api::*;
use super::class::{property_flags, NameArray};
use super::engine::*;
use super::qjs::*;
use std::collections::HashMap;
use std::ffi::{c_int, CStr};
use std::sync::atomic::{AtomicUsize, Ordering};

unsafe fn borrowed(n: usize, args: *const Ref) -> Vec<JSValue> {
    (0..n).map(|i| unsafe { decode(*args.add(i)) }).collect()
}

pub unsafe extern "C" fn JSObjectMakeFunction(
    c: *mut Ctx,
    name: *mut JsStr,
    n: u32,
    params: *const *mut JsStr,
    body: *mut JsStr,
    url: *mut JsStr,
    line: c_int,
    exc: *mut Ref,
) -> Ref {
    unsafe {
        let _l = enter(c);
        let params: Vec<String> = (0..n as usize).map(|i| jstr_string(*params.add(i))).collect();
        let name = if name.is_null() { "anonymous".into() } else { jstr_string(name) };
        let text = format!("(function {name}({}) {{{}\n}})", params.join(","), jstr_string(body));
        let src = source_at_line(&text, line);
        give(c, JS_Eval((*c).q, src.ptr(), src.len(), source_name(url).as_ptr(), EVAL_GLOBAL), exc)
    }
}

pub unsafe extern "C" fn JSObjectMakeArray(c: *mut Ctx, n: usize, args: *const Ref, exc: *mut Ref) -> Ref {
    unsafe {
        let _l = enter(c);
        let q = (*c).q;
        let a = JS_NewArray(q);
        for i in 0..n {
            if JS_SetPropertyUint32(q, a, i as u32, dup_ref(*args.add(i))) < 0 {
                free(q, a);
                return give(c, EXCEPTION, exc);
            }
        }
        give(c, a, exc)
    }
}

unsafe fn construct(c: *mut Ctx, helper_name: &CStr, n: usize, args: *const Ref, exc: *mut Ref) -> Ref {
    unsafe {
        let _l = enter(c);
        give(c, helper(c, helper_name, &mut borrowed(n, args)), exc)
    }
}
pub unsafe extern "C" fn JSObjectMakeDate(c: *mut Ctx, n: usize, args: *const Ref, exc: *mut Ref) -> Ref {
    unsafe { construct(c, c"date", n, args, exc) }
}
pub unsafe extern "C" fn JSObjectMakeError(c: *mut Ctx, n: usize, args: *const Ref, exc: *mut Ref) -> Ref {
    unsafe { construct(c, c"err", n, args, exc) }
}
pub unsafe extern "C" fn JSObjectMakeRegExp(c: *mut Ctx, n: usize, args: *const Ref, exc: *mut Ref) -> Ref {
    unsafe { construct(c, c"regexp", n, args, exc) }
}

pub unsafe extern "C" fn JSObjectMakeDeferredPromise(c: *mut Ctx, resolve: *mut Ref, reject: *mut Ref, exc: *mut Ref) -> Ref {
    unsafe {
        let _l = enter(c);
        let mut settle = [UNDEFINED; 2];
        let Some(p) = ok(c, JS_NewPromiseCapability((*c).q, settle.as_mut_ptr()), exc) else { return 0 };
        for (out, f) in [resolve, reject].into_iter().zip(settle) {
            match out.as_mut() {
                Some(out) => *out = grp(c).wrap(f),
                None => free((*c).q, f),
            }
        }
        grp(c).wrap(p)
    }
}

pub unsafe extern "C" fn JSObjectGetPrototype(c: *mut Ctx, o: Ref) -> Ref {
    unsafe {
        let _l = enter(c);
        match give(c, JS_GetPrototype((*c).q, decode(o)), std::ptr::null_mut()) {
            0 => REF_NULL,
            p => p,
        }
    }
}
pub unsafe extern "C" fn JSObjectSetPrototype(c: *mut Ctx, o: Ref, p: Ref) {
    unsafe {
        let _l = enter(c);
        let p = decode(p);
        if JS_SetPrototype((*c).q, decode(o), if is_object(p) { p } else { NULL }) < 0 {
            take_exception(c, std::ptr::null_mut());
        }
    }
}

// ----- properties, by name or by key value -----

unsafe fn get(c: *mut Ctx, o: Ref, a: JSAtom, exc: *mut Ref) -> Ref {
    unsafe {
        let v = get_property((*c).q, decode(o), a);
        JS_FreeAtom((*c).q, a);
        give(c, v, exc)
    }
}
unsafe fn has(c: *mut Ctx, o: Ref, a: JSAtom, exc: *mut Ref) -> Bool {
    unsafe {
        let r = JS_HasProperty((*c).q, decode(o), a);
        JS_FreeAtom((*c).q, a);
        if r < 0 {
            take_exception(c, exc);
        }
        (r > 0) as Bool
    }
}
/// Attributes only apply when this creates the property, as in JavaScriptCore.
unsafe fn set(c: *mut Ctx, o: Ref, a: JSAtom, v: Ref, attributes: u32, exc: *mut Ref) {
    unsafe {
        let q = (*c).q;
        let o = decode(o);
        let r = if property_flags(attributes) != PROP_C_W_E && JS_HasProperty(q, o, a) == 0 {
            JS_DefinePropertyValue(q, o, a, dup_ref(v), property_flags(attributes) | PROP_THROW)
        } else {
            set_property(q, o, a, dup_ref(v))
        };
        JS_FreeAtom(q, a);
        if r < 0 {
            take_exception(c, exc);
        }
    }
}
unsafe fn delete(c: *mut Ctx, o: Ref, a: JSAtom, exc: *mut Ref) -> Bool {
    unsafe {
        let r = JS_DeleteProperty((*c).q, decode(o), a, 0);
        JS_FreeAtom((*c).q, a);
        if r < 0 {
            take_exception(c, exc);
        }
        (r > 0) as Bool
    }
}
/// The property key for a value; 0 after an exception (from the key's `toString`).
unsafe fn key(c: *mut Ctx, k: Ref, exc: *mut Ref) -> JSAtom {
    unsafe {
        let a = JS_ValueToAtom((*c).q, decode(k));
        if a == 0 {
            take_exception(c, exc);
        }
        a
    }
}

pub unsafe extern "C" fn JSObjectHasProperty(c: *mut Ctx, o: Ref, name: *mut JsStr) -> Bool {
    unsafe {
        let _l = enter(c);
        has(c, o, atom_for(c, name), std::ptr::null_mut())
    }
}
pub unsafe extern "C" fn JSObjectGetProperty(c: *mut Ctx, o: Ref, name: *mut JsStr, exc: *mut Ref) -> Ref {
    unsafe {
        let _l = enter(c);
        get(c, o, atom_for(c, name), exc)
    }
}
pub unsafe extern "C" fn JSObjectSetProperty(c: *mut Ctx, o: Ref, name: *mut JsStr, v: Ref, attributes: u32, exc: *mut Ref) {
    unsafe {
        let _l = enter(c);
        set(c, o, atom_for(c, name), v, attributes, exc)
    }
}
pub unsafe extern "C" fn JSObjectDeleteProperty(c: *mut Ctx, o: Ref, name: *mut JsStr, exc: *mut Ref) -> Bool {
    unsafe {
        let _l = enter(c);
        delete(c, o, atom_for(c, name), exc)
    }
}
pub unsafe extern "C" fn JSObjectHasPropertyForKey(c: *mut Ctx, o: Ref, k: Ref, exc: *mut Ref) -> Bool {
    unsafe {
        let _l = enter(c);
        match key(c, k, exc) {
            0 => 0,
            a => has(c, o, a, exc),
        }
    }
}
pub unsafe extern "C" fn JSObjectGetPropertyForKey(c: *mut Ctx, o: Ref, k: Ref, exc: *mut Ref) -> Ref {
    unsafe {
        let _l = enter(c);
        match key(c, k, exc) {
            0 => 0,
            a => get(c, o, a, exc),
        }
    }
}
pub unsafe extern "C" fn JSObjectSetPropertyForKey(c: *mut Ctx, o: Ref, k: Ref, v: Ref, attributes: u32, exc: *mut Ref) {
    unsafe {
        let _l = enter(c);
        match key(c, k, exc) {
            0 => {}
            a => set(c, o, a, v, attributes, exc),
        }
    }
}
pub unsafe extern "C" fn JSObjectDeletePropertyForKey(c: *mut Ctx, o: Ref, k: Ref, exc: *mut Ref) -> Bool {
    unsafe {
        let _l = enter(c);
        match key(c, k, exc) {
            0 => 0,
            a => delete(c, o, a, exc),
        }
    }
}
pub unsafe extern "C" fn JSObjectGetPropertyAtIndex(c: *mut Ctx, o: Ref, i: u32, exc: *mut Ref) -> Ref {
    unsafe {
        let _l = enter(c);
        give(c, JS_GetPropertyUint32((*c).q, decode(o), i), exc)
    }
}
pub unsafe extern "C" fn JSObjectSetPropertyAtIndex(c: *mut Ctx, o: Ref, i: u32, v: Ref, exc: *mut Ref) {
    unsafe {
        let _l = enter(c);
        if JS_SetPropertyUint32((*c).q, decode(o), i, dup_ref(v)) < 0 {
            take_exception(c, exc);
        }
    }
}

/// Enumerable names of the object and its prototypes, as `for...in` visits them.
pub unsafe extern "C" fn JSObjectCopyPropertyNames(c: *mut Ctx, o: Ref) -> *mut NameArray {
    unsafe {
        let _l = enter(c);
        let q = (*c).q;
        let mut names = Vec::new();
        if let Some(list) = ok(c, helper(c, c"keys", &mut [decode(o)]), std::ptr::null_mut()) {
            for i in 0..float_of(JS_GetPropertyStr(q, list, c"length".as_ptr())) as u32 {
                let s = JS_GetPropertyUint32(q, list, i);
                names.extend(string_units(c, s).map(jstr_new));
                free(q, s);
            }
            free(q, list);
        }
        NameArray::create(names)
    }
}

// ----- calls -----

pub unsafe extern "C" fn JSObjectIsFunction(c: *mut Ctx, o: Ref) -> Bool {
    unsafe {
        let _l = enter(c);
        (is_object(decode(o)) && JS_IsFunction((*c).q, decode(o)) > 0) as Bool
    }
}
pub unsafe extern "C" fn JSObjectIsConstructor(c: *mut Ctx, o: Ref) -> Bool {
    unsafe {
        let _l = enter(c);
        (is_object(decode(o)) && JS_IsConstructor((*c).q, decode(o)) > 0) as Bool
    }
}
/// Without a `this` the function runs on the global object. Null if `f` is not a function.
pub unsafe extern "C" fn JSObjectCallAsFunction(c: *mut Ctx, f: Ref, this: Ref, n: usize, args: *const Ref, exc: *mut Ref) -> Ref {
    unsafe {
        let _l = enter(c);
        let q = (*c).q;
        if JSObjectIsFunction(c, f) == 0 {
            return 0;
        }
        let this = if this == 0 { JS_GetGlobalObject(q) } else { dup_ref(this) };
        let r = JS_Call(q, decode(f), this, n as c_int, borrowed(n, args).as_mut_ptr());
        free(q, this);
        give(c, r, exc)
    }
}
pub unsafe extern "C" fn JSObjectCallAsConstructor(c: *mut Ctx, f: Ref, n: usize, args: *const Ref, exc: *mut Ref) -> Ref {
    unsafe {
        let _l = enter(c);
        if JSObjectIsConstructor(c, f) == 0 {
            return 0;
        }
        give(c, JS_CallConstructor((*c).q, decode(f), n as c_int, borrowed(n, args).as_mut_ptr()), exc)
    }
}

// ----- weak references (JSWeakPrivate.h) -----

/// A JavaScript `WeakRef` owned by native code.
pub struct Weak {
    c: *mut Ctx,
    value: JSValue,
    rc: AtomicUsize,
}

impl Weak {
    pub unsafe fn new(c: *mut Ctx, v: JSValue) -> Weak {
        let w = unsafe { ok(c, helper(c, c"weak", &mut [v]), std::ptr::null_mut()) };
        Weak { c, value: w.unwrap_or(UNDEFINED), rc: AtomicUsize::new(1) }
    }
    pub fn context(&self) -> *mut Ctx {
        self.c
    }
    /// The referenced value (owned), or undefined once it has been collected.
    pub unsafe fn get(&self) -> JSValue {
        if !is_object(self.value) || unsafe { (*self.c).closed.load(Ordering::Acquire) } {
            return UNDEFINED;
        }
        unsafe { ok(self.c, helper(self.c, c"deref", &mut [self.value]), std::ptr::null_mut()) }.unwrap_or(UNDEFINED)
    }
    pub unsafe fn free(&mut self, rt: *mut JSRuntime) {
        unsafe { free_rt(rt, std::mem::replace(&mut self.value, UNDEFINED)) };
    }
}

pub unsafe extern "C" fn JSWeakCreate(g: *mut Group, o: Ref) -> *mut Weak {
    unsafe {
        let _l = enter_group(g);
        let Some(&c) = (*g).contexts.iter().find(|c| !(***c).closed.load(Ordering::Acquire)) else {
            return std::ptr::null_mut();
        };
        Box::into_raw(Box::new(Weak::new(c, decode(o))))
    }
}
pub unsafe extern "C" fn JSWeakRetain(_g: *mut Group, w: *mut Weak) {
    unsafe { (*w).rc.fetch_add(1, Ordering::Relaxed) };
}
pub unsafe extern "C" fn JSWeakRelease(g: *mut Group, w: *mut Weak) {
    unsafe {
        let _l = enter_group(g);
        if (*w).rc.fetch_sub(1, Ordering::AcqRel) == 1 {
            Box::from_raw(w).free((*g).rt);
        }
    }
}
pub unsafe extern "C" fn JSWeakGetObject(w: *mut Weak) -> Ref {
    unsafe {
        let _l = enter((*w).c);
        let v = (*w).get();
        if is_object(v) { grp((*w).c).wrap(v) } else { 0 }
    }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    export!(
        syms, JSObjectMakeFunction, JSObjectMakeArray, JSObjectMakeDate, JSObjectMakeError, JSObjectMakeRegExp,
        JSObjectMakeDeferredPromise, JSObjectGetPrototype, JSObjectSetPrototype, JSObjectHasProperty,
        JSObjectGetProperty, JSObjectSetProperty, JSObjectDeleteProperty, JSObjectHasPropertyForKey,
        JSObjectGetPropertyForKey, JSObjectSetPropertyForKey, JSObjectDeletePropertyForKey,
        JSObjectGetPropertyAtIndex, JSObjectSetPropertyAtIndex, JSObjectCopyPropertyNames, JSObjectIsFunction,
        JSObjectIsConstructor, JSObjectCallAsFunction, JSObjectCallAsConstructor, JSWeakCreate, JSWeakRetain,
        JSWeakRelease, JSWeakGetObject,
    );
}
