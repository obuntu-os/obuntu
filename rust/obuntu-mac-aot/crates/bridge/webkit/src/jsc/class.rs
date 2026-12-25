//! `JSClassRef` and the native objects behind it.
//!
//! QuickJS has its own class table with fixed hooks per class, so every native object belongs to
//! one of a few QuickJS classes (`Shape`) and finds its `JSClassRef` through its `ObjData`.
//! App callbacks run through `guest_call`: they may be Intel or translated Apple-chip code.

use super::api::*;
use super::engine::*;
use super::qjs::*;
use obuntu_abi_darwin::guest_call::call_c;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{OnceLock, RwLock};

#[repr(C)]
pub struct StaticValueDef {
    pub name: *const c_char,
    pub get: usize,
    pub set: usize,
    pub attributes: u32,
}
#[repr(C)]
pub struct StaticFunctionDef {
    pub name: *const c_char,
    pub call: usize,
    pub attributes: u32,
}
/// `JSClassDefinition`; callbacks are kept as addresses.
#[repr(C)]
pub struct ClassDef {
    pub version: c_int,
    pub attributes: u32,
    pub class_name: *const c_char,
    pub parent: *mut Class,
    pub static_values: *const StaticValueDef,
    pub static_functions: *const StaticFunctionDef,
    pub initialize: usize,
    pub finalize: usize,
    pub has_property: usize,
    pub get_property: usize,
    pub set_property: usize,
    pub delete_property: usize,
    pub get_property_names: usize,
    pub call_as_function: usize,
    pub call_as_constructor: usize,
    pub has_instance: usize,
    pub convert_to_type: usize,
}

const ATTR_READ_ONLY: u32 = 1 << 1;
const ATTR_DONT_ENUM: u32 = 1 << 2;
const ATTR_DONT_DELETE: u32 = 1 << 3;
const CLASS_NO_AUTOMATIC_PROTOTYPE: u32 = 1 << 1;

struct Member {
    name: String,
    get: usize,
    set: usize,
    attributes: u32,
}

pub struct Class {
    rc: AtomicUsize,
    name: CString,
    parent: *mut Class,
    values: Vec<Member>,
    functions: Vec<Member>,
    cb: ClassDef,
}

/// A class and its ancestors, nearest first.
#[derive(Clone, Copy)]
struct Chain(*mut Class);

impl Iterator for Chain {
    type Item = &'static Class;
    fn next(&mut self) -> Option<&'static Class> {
        let c = unsafe { self.0.as_ref() }?;
        self.0 = c.parent;
        Some(c)
    }
}

impl Chain {
    fn has(self, f: impl Fn(&ClassDef) -> usize) -> bool {
        self.first(f) != 0
    }
    /// The nearest class's callback of one kind, or 0.
    fn first(self, f: impl Fn(&ClassDef) -> usize) -> usize {
        self.map(|k| f(&k.cb)).find(|&p| p != 0).unwrap_or(0)
    }
}

/// A function implemented by the Objective-C layer.
pub trait HostFn {
    unsafe fn call(&self, c: *mut Ctx, callee: Ref, this: Ref, args: &[Ref], exc: *mut Ref, is_new: bool) -> Ref;
    /// The object is gone: queue the release of what it held.
    fn finalize(&self, g: &mut Group);
    /// The Objective-C class this function is the constructor of, or 0.
    fn objc_class(&self) -> usize {
        0
    }
}

/// An Objective-C object seen from JavaScript.
pub struct Wrapper {
    pub obj: usize,
    pub ctx: *mut Ctx,
    /// Values this object keeps alive through managed references (counted and reported to the
    /// cycle collector, so a cycle through the object can still be freed).
    pub refs: Vec<JSValue>,
}

/// What a native object is and does when called.
pub enum Kind {
    Plain,
    Function(usize),
    Constructor(usize),
    StaticGet(usize, *mut JsStr),
    StaticSet(usize, *mut JsStr),
    HasInstance(usize),
    ToPrimitive(usize),
    Host(Box<dyn HostFn>),
    Wrapper(Wrapper),
}

pub struct ObjData {
    class: *mut Class,
    pub private: *mut c_void,
    pub kind: Kind,
    /// For the object that gives a global object its class: the global object itself.
    global: u64,
}

// ----- QuickJS classes -----

#[derive(Clone, Copy)]
enum Shape {
    Function,
    Object,
    CallableObject,
    HookedObject,
    CallableHookedObject,
    GlobalHooks,
    Wrapper,
}
const SHAPES: usize = 7;

fn shape_ids() -> &'static [JSClassID; SHAPES] {
    static IDS: OnceLock<[JSClassID; SHAPES]> = OnceLock::new();
    IDS.get_or_init(|| {
        let mut ids = [0; SHAPES];
        for id in &mut ids {
            unsafe { JS_NewClassID(id) };
        }
        ids
    })
}

const HOOKS: JSClassExoticMethods = JSClassExoticMethods {
    get_own_property: Some(hook_own_property),
    get_own_property_names: Some(hook_names),
    delete_property: Some(hook_delete),
    define_own_property: None,
    has_property: Some(hook_has),
    get_property: Some(hook_get),
    set_property: Some(hook_set),
    get_prototype: None,
    set_prototype: None,
    is_extensible: None,
    prevent_extensions: None,
};
static OBJECT_HOOKS: JSClassExoticMethods = HOOKS;
/// Without the `get` hook QuickJS asks for the own property and otherwise keeps looking, so
/// unknown globals still raise a ReferenceError.
static GLOBAL_HOOKS: JSClassExoticMethods = JSClassExoticMethods { get_property: None, has_property: None, ..HOOKS };

pub unsafe fn register_shapes(rt: *mut JSRuntime) {
    let ids = shape_ids();
    let add = |s: Shape, name: &CStr, callable: bool, hooks: Option<&'static JSClassExoticMethods>| {
        let def = JSClassDef {
            class_name: name.as_ptr(),
            finalizer: Some(finalizer),
            gc_mark: matches!(s, Shape::Wrapper).then_some(mark_wrapper as _),
            call: callable.then_some(call_native as _),
            exotic: hooks.map_or(std::ptr::null_mut(), |h| h as *const _ as *mut _),
        };
        unsafe { JS_NewClass(rt, ids[s as usize], &def) };
    };
    add(Shape::Function, c"Function", true, None);
    add(Shape::Object, c"Object", false, None);
    add(Shape::CallableObject, c"Object", true, None);
    add(Shape::HookedObject, c"Object", false, Some(&OBJECT_HOOKS));
    add(Shape::CallableHookedObject, c"Object", true, Some(&OBJECT_HOOKS));
    add(Shape::GlobalHooks, c"Object", false, Some(&GLOBAL_HOOKS));
    add(Shape::Wrapper, c"Object", false, None);
}

/// Global object -> `ObjData` of the object carrying its class.
fn globals() -> &'static RwLock<HashMap<u64, usize>> {
    static G: OnceLock<RwLock<HashMap<u64, usize>>> = OnceLock::new();
    G.get_or_init(Default::default)
}

pub unsafe fn obj_data(v: JSValue) -> Option<&'static mut ObjData> {
    if !is_object(v) {
        return None;
    }
    let mut id = 0;
    let p = unsafe { JS_GetAnyOpaque(v, &mut id) };
    if shape_ids().contains(&id) {
        return unsafe { (p as *mut ObjData).as_mut() };
    }
    let g = globals().read().unwrap_or_else(|e| e.into_inner());
    if g.is_empty() {
        return None;
    }
    g.get(&v.u).map(|&d| unsafe { &mut *(d as *mut ObjData) })
}

/// The object the app knows: the global object rather than the stand-in in its prototype chain.
fn public_object(d: &ObjData, v: JSValue) -> JSValue {
    if d.global != 0 { JSValue { u: d.global, tag: TAG_OBJECT } } else { v }
}

unsafe extern "C" fn finalizer(rt: *mut JSRuntime, val: JSValue) {
    let mut id = 0;
    let p = unsafe { JS_GetAnyOpaque(val, &mut id) } as *mut ObjData;
    if p.is_null() {
        return;
    }
    unsafe {
        let class = (*p).class;
        let mut obj = Borrowed::new(public_object(&*p, val));
        for k in Chain(class) {
            if k.cb.finalize != 0 {
                call_c(k.cb.finalize, &[obj.r()]);
            }
        }
        JS_SetOpaque(val, std::ptr::null_mut());
        let mut d = Box::from_raw(p);
        if d.global != 0 {
            globals().write().unwrap_or_else(|e| e.into_inner()).remove(&d.global);
        }
        let g = group_of_runtime(rt);
        match &mut d.kind {
            Kind::StaticGet(_, n) | Kind::StaticSet(_, n) => JSStringRelease(*n),
            Kind::Host(h) => h.finalize(g),
            Kind::Wrapper(w) => {
                let live = &mut (*w.ctx).wrappers;
                if live.get(&w.obj) == Some(&val.u) {
                    live.remove(&w.obj);
                }
                for v in w.refs.drain(..) {
                    free_rt(rt, v);
                }
                g.defer(Deferred::ReleaseObject(w.obj));
            }
            _ => {}
        }
        JSClassRelease(class);
    }
}

unsafe extern "C" fn mark_wrapper(rt: *mut JSRuntime, val: JSValue, mark: JSMarkFunc) {
    if let Some(ObjData { kind: Kind::Wrapper(w), .. }) = unsafe { obj_data(val) } {
        for &v in &w.refs {
            unsafe { JS_MarkValue(rt, v, mark) };
        }
    }
}

// ----- calling native objects -----

/// `this` as a JavaScriptCore callback sees it: always an object.
unsafe fn this_object(c: *mut Ctx, this: JSValue) -> JSValue {
    unsafe {
        if is_object(this) {
            dup(this)
        } else if is_undefined(this) || is_null(this) {
            JS_GetGlobalObject((*c).q)
        } else {
            helper(c, c"obj", &mut [this])
        }
    }
}

unsafe extern "C" fn call_native(q: *mut JSContext, func: JSValue, this: JSValue, argc: c_int, argv: *mut JSValue, flags: c_int) -> JSValue {
    unsafe {
        let c = ctx_of(q);
        let Some(d) = obj_data(func) else { return UNDEFINED };
        let g = grp(c);
        let is_new = flags & CALL_FLAG_CONSTRUCTOR != 0;
        let rooted = Rooted::new(c);
        let args: Vec<Ref> = (0..argc.max(0) as usize).map(|i| rooted.add(g.wrap(dup(*argv.add(i))))).collect();
        let callee = rooted.add(g.wrap(dup(func)));
        let this_ref = if is_new { REF_UNDEFINED } else { rooted.add(g.wrap(this_object(c, this))) };
        let arg = |i: usize| args.get(i).copied().unwrap_or(REF_UNDEFINED);
        let (n, a) = (args.len() as u64, args.as_ptr() as u64);
        let mut exc: Ref = 0;
        let e = &raw mut exc as u64;
        let cu = c as u64;
        let class = d.class;
        let result = match &d.kind {
            Kind::Host(h) => h.call(c, callee, this_ref, &args, &mut exc, is_new),
            Kind::Function(cb) if !is_new => call_c(*cb, &[cu, callee, this_ref, n, a, e]),
            Kind::StaticGet(cb, name) => call_c(*cb, &[cu, this_ref, *name as u64, e]),
            Kind::StaticSet(cb, name) => {
                call_c(*cb, &[cu, this_ref, *name as u64, arg(0), e]);
                REF_UNDEFINED
            }
            Kind::HasInstance(cb) => {
                let yes = call_c(*cb, &[cu, this_ref, arg(0), e]) as u8 != 0;
                JSValueMakeBoolean(c, yes as Bool)
            }
            Kind::ToPrimitive(cb) => {
                let hint = to_units(c, decode(arg(0)), std::ptr::null_mut()).unwrap_or_default();
                let to_string = String::from_utf16_lossy(&hint) == "string";
                let r = call_c(*cb, &[cu, this_ref, if to_string { T_STRING } else { T_NUMBER } as u64, e]);
                if r == 0 && exc == 0 {
                    return ordinary_to_primitive(q, this, to_string);
                }
                r
            }
            kind => {
                let cb = match kind {
                    Kind::Constructor(cb) if is_new && *cb != 0 => *cb,
                    _ if is_new => Chain(class).first(|k| k.call_as_constructor),
                    _ => Chain(class).first(|k| k.call_as_function),
                };
                if cb != 0 && is_new {
                    call_c(cb, &[cu, callee, n, a, e])
                } else if cb != 0 {
                    call_c(cb, &[cu, callee, this_ref, n, a, e])
                } else if is_new && matches!(kind, Kind::Constructor(_)) {
                    // No callback: an instance of the class.
                    return make_instance(c, class, std::ptr::null_mut());
                } else {
                    return JS_ThrowTypeError(q, c"object is not callable".as_ptr());
                }
            }
        };
        if exc != 0 {
            return JS_Throw(q, dup_ref(exc));
        }
        if result == 0 { UNDEFINED } else { dup_ref(result) }
    }
}

/// `OrdinaryToPrimitive`, for objects whose `convertToType` callback declined.
unsafe fn ordinary_to_primitive(q: *mut JSContext, this: JSValue, to_string: bool) -> JSValue {
    let order = if to_string { [c"toString", c"valueOf"] } else { [c"valueOf", c"toString"] };
    for name in order {
        unsafe {
            let f = JS_GetPropertyStr(q, this, name.as_ptr());
            if is_exception(f) {
                return f;
            }
            if JS_IsFunction(q, f) > 0 {
                let v = JS_Call(q, f, this, 0, std::ptr::null_mut());
                if !is_object(v) {
                    free(q, f);
                    return v;
                }
                free(q, v);
            }
            free(q, f);
        }
    }
    unsafe { JS_ThrowTypeError(q, c"Cannot convert object to primitive value".as_ptr()) }
}

// ----- property hooks -----

/// The name behind a string key; symbols never reach app callbacks.
unsafe fn key_name(c: *mut Ctx, atom: JSAtom) -> Option<*mut JsStr> {
    unsafe {
        let q = (*c).q;
        let v = JS_AtomToValue(q, atom);
        let symbol = v.tag == TAG_SYMBOL;
        free(q, v);
        if symbol {
            return None;
        }
        let s = JS_AtomToString(q, atom);
        let u = string_units(c, s);
        free(q, s);
        u.map(jstr_new)
    }
}

/// What the callbacks of an object's classes say about a property.
enum Answer {
    Value(JSValue),
    Present,
    Absent,
    Threw,
}

unsafe fn ask(c: *mut Ctx, obj: JSValue, atom: JSAtom, want_value: bool) -> Answer {
    unsafe {
        let Some(d) = obj_data(obj) else { return Answer::Absent };
        let class = Chain(d.class);
        if !class.has(|k| k.get_property) && !class.has(|k| k.has_property) && !class.has(|k| k.get_property_names) {
            return Answer::Absent;
        }
        let Some(name) = key_name(c, atom) else { return Answer::Absent };
        let mut this = Borrowed::new(public_object(d, obj));
        let mut answer = Answer::Absent;
        for k in class {
            let mut exc: Ref = 0;
            let has = k.cb.has_property;
            if has != 0 {
                if call_c(has, &[c as u64, this.r(), name as u64]) as u8 == 0 {
                    continue;
                }
                answer = Answer::Present;
                if !want_value {
                    break;
                }
            }
            if k.cb.get_property != 0 {
                let r = call_c(k.cb.get_property, &[c as u64, this.r(), name as u64, &raw mut exc as u64]);
                if exc != 0 {
                    JS_Throw((*c).q, dup_ref(exc));
                    answer = Answer::Threw;
                    break;
                }
                if r != 0 {
                    answer = Answer::Value(dup_ref(r));
                    break;
                }
            }
        }
        // A class that only lists names still has those properties.
        if matches!(answer, Answer::Absent) && !class.has(|k| k.get_property) && !class.has(|k| k.has_property) {
            let listed = listed_names(c, class, &mut this);
            if (*listed).names.iter().any(|&n| JSStringIsEqual(n, name) != 0) {
                answer = Answer::Present;
            }
            JSPropertyNameArrayRelease(listed);
        }
        JSStringRelease(name);
        answer
    }
}

thread_local!(static PLAIN_LOOKUP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

/// `JS_GetOwnProperty` without asking the callbacks (they already ran).
unsafe fn plain_own_property(q: *mut JSContext, desc: &mut JSPropertyDescriptor, obj: JSValue, atom: JSAtom) -> c_int {
    PLAIN_LOOKUP.set(true);
    let r = unsafe { JS_GetOwnProperty(q, desc, obj, atom) };
    PLAIN_LOOKUP.set(false);
    r
}

const EMPTY_DESCRIPTOR: JSPropertyDescriptor = JSPropertyDescriptor { flags: 0, value: UNDEFINED, getter: UNDEFINED, setter: UNDEFINED };
const DESC_ACCESSOR: c_int = 1 << 4;

unsafe extern "C" fn hook_own_property(q: *mut JSContext, desc: *mut JSPropertyDescriptor, obj: JSValue, atom: JSAtom) -> c_int {
    if PLAIN_LOOKUP.get() {
        return 0;
    }
    unsafe {
        let value = match ask(ctx_of(q), obj, atom, true) {
            Answer::Absent => return 0,
            Answer::Threw => return -1,
            Answer::Present => UNDEFINED,
            Answer::Value(v) => v,
        };
        if desc.is_null() {
            free(q, value);
        } else {
            *desc = JSPropertyDescriptor { flags: PROP_C_W_E, value, ..EMPTY_DESCRIPTOR };
        }
        1
    }
}

unsafe extern "C" fn hook_get(q: *mut JSContext, obj: JSValue, atom: JSAtom, receiver: JSValue) -> JSValue {
    unsafe {
        match ask(ctx_of(q), obj, atom, true) {
            Answer::Value(v) => return v,
            Answer::Threw => return EXCEPTION,
            Answer::Present | Answer::Absent => {}
        }
        let mut d = EMPTY_DESCRIPTOR;
        match plain_own_property(q, &mut d, obj, atom) {
            0 => {}
            r if r < 0 => return EXCEPTION,
            _ if d.flags & DESC_ACCESSOR != 0 => {
                let v = if is_undefined(d.getter) { UNDEFINED } else { JS_Call(q, d.getter, receiver, 0, std::ptr::null_mut()) };
                free(q, d.getter);
                free(q, d.setter);
                return v;
            }
            _ => return d.value,
        }
        let proto = JS_GetPrototype(q, obj);
        let v = if is_object(proto) { JS_GetPropertyInternal(q, proto, atom, receiver, 0) } else { UNDEFINED };
        free(q, proto);
        v
    }
}

unsafe fn free_descriptor(q: *mut JSContext, d: JSPropertyDescriptor) {
    unsafe {
        free(q, d.value);
        free(q, d.getter);
        free(q, d.setter);
    }
}

unsafe extern "C" fn hook_has(q: *mut JSContext, obj: JSValue, atom: JSAtom) -> c_int {
    unsafe {
        match ask(ctx_of(q), obj, atom, false) {
            Answer::Value(v) => {
                free(q, v);
                return 1;
            }
            Answer::Present => return 1,
            Answer::Threw => return -1,
            Answer::Absent => {}
        }
        let mut d = EMPTY_DESCRIPTOR;
        let r = plain_own_property(q, &mut d, obj, atom);
        if r != 0 {
            free_descriptor(q, d);
            return r;
        }
        let proto = JS_GetPrototype(q, obj);
        let r = if is_object(proto) { JS_HasProperty(q, proto, atom) } else { 0 };
        free(q, proto);
        r
    }
}

unsafe extern "C" fn hook_set(q: *mut JSContext, obj: JSValue, atom: JSAtom, value: JSValue, receiver: JSValue, _flags: c_int) -> c_int {
    unsafe {
        let c = ctx_of(q);
        if let Some(d) = obj_data(obj) {
            let class = Chain(d.class);
            let name = if class.has(|k| k.set_property) { key_name(c, atom) } else { None };
            if let Some(name) = name {
                let mut this = Borrowed::new(public_object(d, obj));
                let rooted = Rooted::new(c);
                let v = rooted.add(grp(c).wrap(dup(value)));
                let mut exc: Ref = 0;
                let handled = class.map(|k| k.cb.set_property).filter(|&f| f != 0).any(|f| {
                    let done = call_c(f, &[c as u64, this.r(), name as u64, v, &raw mut exc as u64]) as u8 != 0;
                    done || exc != 0
                });
                JSStringRelease(name);
                if exc != 0 {
                    JS_Throw(q, dup_ref(exc));
                    return -1;
                }
                if handled {
                    return 1;
                }
            }
        }
        // An accessor or read-only property on the way up decides, else the receiver gets it.
        let mut cur = dup(obj);
        while is_object(cur) {
            let mut d = EMPTY_DESCRIPTOR;
            let r = plain_own_property(q, &mut d, cur, atom);
            if r != 0 {
                free(q, cur);
                let (accessor, writable) = (d.flags & DESC_ACCESSOR != 0, d.flags & PROP_WRITABLE != 0);
                let setter = dup(d.setter);
                free_descriptor(q, d);
                if r > 0 && accessor {
                    let v = if is_undefined(setter) { UNDEFINED } else { JS_Call(q, setter, receiver, 1, &mut [value] as *mut JSValue) };
                    free(q, setter);
                    free(q, v);
                    return if is_exception(v) { -1 } else { 1 };
                }
                if r < 0 || !writable {
                    return r.min(0);
                }
                break;
            }
            let proto = JS_GetPrototype(q, cur);
            free(q, cur);
            cur = proto;
        }
        JS_DefinePropertyValue(q, receiver, atom, dup(value), PROP_C_W_E)
    }
}

unsafe extern "C" fn hook_delete(q: *mut JSContext, obj: JSValue, atom: JSAtom) -> c_int {
    unsafe {
        let c = ctx_of(q);
        let Some(d) = obj_data(obj) else { return 1 };
        let class = Chain(d.class);
        if !class.has(|k| k.delete_property) {
            return 1;
        }
        let Some(name) = key_name(c, atom) else { return 1 };
        let mut this = Borrowed::new(public_object(d, obj));
        let mut exc: Ref = 0;
        for f in class.map(|k| k.cb.delete_property).filter(|&f| f != 0) {
            if call_c(f, &[c as u64, this.r(), name as u64, &raw mut exc as u64]) as u8 != 0 || exc != 0 {
                break;
            }
        }
        JSStringRelease(name);
        if exc != 0 {
            JS_Throw(q, dup_ref(exc));
            return -1;
        }
        1
    }
}

unsafe fn listed_names(c: *mut Ctx, class: Chain, this: &mut Borrowed) -> *mut NameArray {
    let acc = NameArray::create(Vec::new());
    for f in class.map(|k| k.cb.get_property_names).filter(|&f| f != 0) {
        call_c(f, &[c as u64, this.r(), acc as u64]);
    }
    acc
}

unsafe extern "C" fn hook_names(q: *mut JSContext, tab: *mut *mut JSPropertyEnum, len: *mut u32, obj: JSValue) -> c_int {
    unsafe {
        *tab = std::ptr::null_mut();
        *len = 0;
        let c = ctx_of(q);
        let Some(d) = obj_data(obj) else { return 0 };
        let list = listed_names(c, Chain(d.class), &mut Borrowed::new(public_object(d, obj)));
        let names = &(*list).names;
        let mut status = 0;
        if !names.is_empty() {
            let mem = js_malloc(q, std::mem::size_of_val(names.as_slice())) as *mut JSPropertyEnum;
            if mem.is_null() {
                status = -1;
            } else {
                for (i, &s) in names.iter().enumerate() {
                    mem.add(i).write(JSPropertyEnum { is_enumerable: 1, atom: atom_for(c, s) });
                }
                *tab = mem;
                *len = names.len() as u32;
            }
        }
        JSPropertyNameArrayRelease(list);
        status
    }
}

// ----- property name arrays -----

pub struct NameArray {
    rc: AtomicUsize,
    names: Vec<*mut JsStr>,
}

impl NameArray {
    pub fn create(names: Vec<*mut JsStr>) -> *mut NameArray {
        Box::into_raw(Box::new(NameArray { rc: AtomicUsize::new(1), names }))
    }
}

pub unsafe extern "C" fn JSPropertyNameArrayRetain(a: *mut NameArray) -> *mut NameArray {
    if !a.is_null() {
        unsafe { (*a).rc.fetch_add(1, Ordering::Relaxed) };
    }
    a
}
pub unsafe extern "C" fn JSPropertyNameArrayRelease(a: *mut NameArray) {
    if !a.is_null() && unsafe { (*a).rc.fetch_sub(1, Ordering::AcqRel) } == 1 {
        for s in unsafe { Box::from_raw(a) }.names {
            unsafe { JSStringRelease(s) };
        }
    }
}
pub unsafe extern "C" fn JSPropertyNameArrayGetCount(a: *mut NameArray) -> usize {
    unsafe { a.as_ref() }.map_or(0, |a| a.names.len())
}
pub unsafe extern "C" fn JSPropertyNameArrayGetNameAtIndex(a: *mut NameArray, i: usize) -> *mut JsStr {
    unsafe { a.as_ref() }.and_then(|a| a.names.get(i).copied()).unwrap_or(std::ptr::null_mut())
}
pub unsafe extern "C" fn JSPropertyNameAccumulatorAddName(a: *mut NameArray, name: *mut JsStr) {
    if !a.is_null() && !name.is_null() {
        unsafe { (&mut (*a).names).push(JSStringRetain(name)) };
    }
}

// ----- classes -----

pub unsafe extern "C" fn JSClassCreate(def: *const ClassDef) -> *mut Class {
    unsafe fn members<T>(mut p: *const T, read: impl Fn(&T) -> (*const c_char, Member)) -> Vec<Member> {
        let mut out = Vec::new();
        while let Some(d) = unsafe { p.as_ref() } {
            let (name, m) = read(d);
            if name.is_null() {
                break;
            }
            out.push(Member { name: unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned(), ..m });
            p = unsafe { p.add(1) };
        }
        out
    }
    if def.is_null() {
        return std::ptr::null_mut();
    }
    unsafe {
        let cb = std::ptr::read(def);
        let member = |get, set, attributes| Member { name: String::new(), get, set, attributes };
        Box::into_raw(Box::new(Class {
            rc: AtomicUsize::new(1),
            name: if cb.class_name.is_null() { c"Object".to_owned() } else { CStr::from_ptr(cb.class_name).to_owned() },
            parent: JSClassRetain(cb.parent),
            values: members(cb.static_values, |d| (d.name, member(d.get, d.set, d.attributes))),
            functions: members(cb.static_functions, |d| (d.name, member(d.call, 0, d.attributes))),
            cb,
        }))
    }
}
pub unsafe extern "C" fn JSClassRetain(k: *mut Class) -> *mut Class {
    if !k.is_null() {
        unsafe { (*k).rc.fetch_add(1, Ordering::Relaxed) };
    }
    k
}
pub unsafe extern "C" fn JSClassRelease(k: *mut Class) {
    if !k.is_null() && unsafe { (*k).rc.fetch_sub(1, Ordering::AcqRel) } == 1 {
        let k = unsafe { Box::from_raw(k) };
        unsafe { JSClassRelease(k.parent) };
    }
}

/// JavaScriptCore property attributes as QuickJS flags.
pub fn property_flags(attributes: u32) -> c_int {
    let on = |attr: u32, flag: c_int| if attributes & attr == 0 { flag } else { 0 };
    on(ATTR_READ_ONLY, PROP_WRITABLE) | on(ATTR_DONT_ENUM, PROP_ENUMERABLE) | on(ATTR_DONT_DELETE, PROP_CONFIGURABLE)
}

// ----- making objects -----

unsafe fn new_native(c: *mut Ctx, proto: JSValue, shape: Shape, class: *mut Class, kind: Kind, private: *mut c_void) -> JSValue {
    unsafe {
        let o = JS_NewObjectProtoClass((*c).q, proto, shape_ids()[shape as usize]);
        if !is_exception(o) {
            let d = ObjData { class: JSClassRetain(class), private, kind, global: 0 };
            JS_SetOpaque(o, Box::into_raw(Box::new(d)) as *mut c_void);
        }
        o
    }
}

/// Defines a hidden (non-enumerable) property; takes ownership of `v`.
pub unsafe fn define_hidden(c: *mut Ctx, o: JSValue, name: &str, v: JSValue, flags: c_int) {
    unsafe {
        let q = (*c).q;
        let a = JS_NewAtomLen(q, name.as_ptr() as *const c_char, name.len());
        JS_DefinePropertyValue(q, o, a, v, flags);
        JS_FreeAtom(q, a);
    }
}

unsafe fn global_member(c: *mut Ctx, path: [&CStr; 2]) -> JSValue {
    unsafe {
        let q = (*c).q;
        let g = JS_GetGlobalObject(q);
        let a = JS_GetPropertyStr(q, g, path[0].as_ptr());
        let b = JS_GetPropertyStr(q, a, path[1].as_ptr());
        free(q, a);
        free(q, g);
        b
    }
}

/// A function object running `kind`, with `Function.prototype` as its prototype.
pub unsafe fn native_function(c: *mut Ctx, kind: Kind, class: *mut Class, name: &str, constructor: bool) -> JSValue {
    unsafe {
        let proto = global_member(c, [c"Function", c"prototype"]);
        let o = new_native(c, proto, Shape::Function, class, kind, std::ptr::null_mut());
        free((*c).q, proto);
        if is_exception(o) {
            return o;
        }
        if constructor {
            JS_SetConstructorBit((*c).q, o, 1);
        }
        let units: Vec<u16> = name.encode_utf16().collect();
        define_hidden(c, o, "name", js_string(c, &units), PROP_CONFIGURABLE);
        define_hidden(c, o, "length", int32(0), PROP_CONFIGURABLE);
        o
    }
}

/// An object standing for an Objective-C object (whose reference it takes over).
pub unsafe fn objc_wrapper(c: *mut Ctx, proto: JSValue, obj: usize) -> JSValue {
    unsafe {
        let w = Wrapper { obj, ctx: c, refs: Vec::new() };
        let o = new_native(c, proto, Shape::Wrapper, std::ptr::null_mut(), Kind::Wrapper(w), std::ptr::null_mut());
        if !is_exception(o) {
            (*c).wrappers.insert(obj, o.u);
        }
        o
    }
}

unsafe fn define_symbol(c: *mut Ctx, o: JSValue, symbol: &CStr, v: JSValue) {
    unsafe {
        let q = (*c).q;
        let s = global_member(c, [c"Symbol", symbol]);
        let a = JS_ValueToAtom(q, s);
        JS_DefinePropertyValue(q, o, a, v, PROP_WRITABLE | PROP_CONFIGURABLE);
        JS_FreeAtom(q, a);
        free(q, s);
    }
}

/// The prototype carrying a class's static functions and values (one per context; borrowed).
unsafe fn class_proto(c: *mut Ctx, class: *mut Class) -> JSValue {
    unsafe {
        if let Some(v) = (*c).class_protos.get(&(class as usize)) {
            return *v;
        }
        let q = (*c).q;
        let k = &*class;
        let parent = if k.parent.is_null() { global_member(c, [c"Object", c"prototype"]) } else { dup(class_proto(c, k.parent)) };
        let proto = JS_NewObjectProto(q, parent);
        free(q, parent);
        JSClassRetain(class); // released with the context, see `drop_class_protos`
        (*c).class_protos.insert(class as usize, proto);
        let hidden = std::ptr::null_mut();
        for f in &k.functions {
            let o = native_function(c, Kind::Function(f.get), hidden, &f.name, false);
            define_hidden(c, proto, &f.name, o, property_flags(f.attributes));
        }
        for v in &k.values {
            let accessor = |kind: fn(usize, *mut JsStr) -> Kind, cb: usize| {
                if cb == 0 { UNDEFINED } else { native_function(c, kind(cb, jstr_from_str(&v.name)), hidden, &v.name, false) }
            };
            let getter = accessor(Kind::StaticGet, v.get);
            let setter = accessor(Kind::StaticSet, if v.attributes & ATTR_READ_ONLY == 0 { v.set } else { 0 });
            let a = JS_NewAtomLen(q, v.name.as_ptr() as *const c_char, v.name.len());
            JS_DefinePropertyGetSet(q, proto, a, getter, setter, property_flags(v.attributes) & !PROP_WRITABLE);
            JS_FreeAtom(q, a);
        }
        if k.cb.has_instance != 0 {
            define_symbol(c, proto, c"hasInstance", native_function(c, Kind::HasInstance(k.cb.has_instance), hidden, "[Symbol.hasInstance]", false));
        }
        if k.cb.convert_to_type != 0 {
            define_symbol(c, proto, c"toPrimitive", native_function(c, Kind::ToPrimitive(k.cb.convert_to_type), hidden, "[Symbol.toPrimitive]", false));
        }
        let name: Vec<u16> = k.name.to_string_lossy().encode_utf16().collect();
        define_symbol(c, proto, c"toStringTag", js_string(c, &name));
        proto
    }
}

/// Lets go of the classes whose prototypes a closing context held.
pub unsafe fn drop_class_protos(c: *mut Ctx) {
    unsafe {
        for (class, v) in std::mem::take(&mut (*c).class_protos) {
            free((*c).q, v);
            JSClassRelease(class as *mut Class);
        }
    }
}

unsafe fn make_instance(c: *mut Ctx, class: *mut Class, private: *mut c_void) -> JSValue {
    unsafe {
        if class.is_null() {
            return JS_NewObject((*c).q);
        }
        let ch = Chain(class);
        let constructs = ch.has(|k| k.call_as_constructor);
        let callable = constructs || ch.has(|k| k.call_as_function);
        let shape = match (has_hooks(ch), callable) {
            (false, false) => Shape::Object,
            (false, true) => Shape::CallableObject,
            (true, false) => Shape::HookedObject,
            (true, true) => Shape::CallableHookedObject,
        };
        let proto = if (*class).cb.attributes & CLASS_NO_AUTOMATIC_PROTOTYPE != 0 && (*class).values.is_empty() && (*class).functions.is_empty() && (*class).parent.is_null() {
            global_member(c, [c"Object", c"prototype"])
        } else {
            dup(class_proto(c, class))
        };
        let o = new_native(c, proto, shape, class, Kind::Plain, private);
        free((*c).q, proto);
        if !is_exception(o) {
            if constructs {
                JS_SetConstructorBit((*c).q, o, 1);
            }
            run_initializers(c, class, o);
        }
        o
    }
}

fn has_hooks(ch: Chain) -> bool {
    ch.has(|k| k.has_property | k.get_property | k.set_property | k.delete_property | k.get_property_names)
}

/// `initialize` callbacks, base class first.
unsafe fn run_initializers(c: *mut Ctx, class: *mut Class, o: JSValue) {
    let mut this = Borrowed::new(o);
    let inits: Vec<usize> = Chain(class).map(|k| k.cb.initialize).filter(|&f| f != 0).collect();
    for f in inits.into_iter().rev() {
        call_c(f, &[c as u64, this.r()]);
    }
}

/// Gives the context's global object the behaviour of `class`. QuickJS creates the global object
/// itself with a fixed class, so an instance of `class` becomes its prototype: everything the
/// global object does not have of its own is looked up there, with the callbacks receiving the
/// real global object. (A `setProperty` callback is therefore not asked again for a global that
/// already exists as an ordinary property.)
pub unsafe fn install_global_class(c: *mut Ctx, class: *mut Class) {
    unsafe {
        let q = (*c).q;
        let shape = if has_hooks(Chain(class)) { Shape::GlobalHooks } else { Shape::Object };
        let o = new_native(c, class_proto(c, class), shape, class, Kind::Plain, std::ptr::null_mut());
        if is_exception(o) {
            take_exception(c, std::ptr::null_mut());
            return;
        }
        let g = JS_GetGlobalObject(q);
        if let Some(d) = obj_data(o) {
            d.global = g.u;
            globals().write().unwrap_or_else(|e| e.into_inner()).insert(g.u, d as *mut ObjData as usize);
        }
        JS_SetPrototype(q, g, o);
        run_initializers(c, class, g);
        free(q, o);
        free(q, g);
    }
}

pub unsafe extern "C" fn JSObjectMake(c: *mut Ctx, class: *mut Class, data: *mut c_void) -> Ref {
    unsafe {
        let _l = enter(c);
        give(c, make_instance(c, class, data), std::ptr::null_mut())
    }
}
pub unsafe extern "C" fn JSObjectMakeFunctionWithCallback(c: *mut Ctx, name: *mut JsStr, cb: usize) -> Ref {
    unsafe {
        let _l = enter(c);
        give(c, native_function(c, Kind::Function(cb), std::ptr::null_mut(), &jstr_string(name), false), std::ptr::null_mut())
    }
}
pub unsafe extern "C" fn JSObjectMakeConstructor(c: *mut Ctx, class: *mut Class, cb: usize) -> Ref {
    unsafe {
        let _l = enter(c);
        let q = (*c).q;
        let name = class.as_ref().map(|k| k.name.to_string_lossy().into_owned()).unwrap_or_default();
        let o = native_function(c, Kind::Constructor(cb), class, &name, true);
        if is_exception(o) {
            return give(c, o, std::ptr::null_mut());
        }
        let proto = if class.is_null() { JS_NewObject(q) } else { dup(class_proto(c, class)) };
        define_hidden(c, proto, "constructor", dup(o), PROP_WRITABLE | PROP_CONFIGURABLE);
        define_hidden(c, o, "prototype", proto, 0);
        grp(c).wrap(o)
    }
}
pub unsafe extern "C" fn JSObjectGetPrivate(o: Ref) -> *mut c_void {
    unsafe { obj_data(decode(o)) }.map_or(std::ptr::null_mut(), |d| d.private)
}
pub unsafe extern "C" fn JSObjectSetPrivate(o: Ref, data: *mut c_void) -> Bool {
    match unsafe { obj_data(decode(o)) } {
        Some(d) if !d.class.is_null() => {
            d.private = data;
            1
        }
        _ => 0,
    }
}
pub unsafe extern "C" fn JSValueIsObjectOfClass(_c: *mut Ctx, v: Ref, class: *mut Class) -> Bool {
    unsafe { obj_data(decode(v)) }.is_some_and(|d| Chain(d.class).any(|k| std::ptr::eq(k, class))) as Bool
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    export!(
        syms, JSClassCreate, JSClassRetain, JSClassRelease, JSObjectMake, JSObjectMakeFunctionWithCallback,
        JSObjectMakeConstructor, JSObjectGetPrivate, JSObjectSetPrivate, JSValueIsObjectOfClass,
        JSPropertyNameArrayRetain, JSPropertyNameArrayRelease, JSPropertyNameArrayGetCount,
        JSPropertyNameArrayGetNameAtIndex, JSPropertyNameAccumulatorAddName,
    );
}
