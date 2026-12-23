//! JavaScriptCore C API: classes (`JSClassRef`), objects, properties, functions, typed arrays.

use super::qjs::*;
use super::*;

type InitializeCb = unsafe extern "C" fn(*mut Ctx, Ref);
type FinalizeCb = unsafe extern "C" fn(Ref);
type HasPropertyCb = unsafe extern "C" fn(*mut Ctx, Ref, *mut JsStr) -> bool;
type GetPropertyCb = unsafe extern "C" fn(*mut Ctx, Ref, *mut JsStr, *mut Ref) -> Ref;
type SetPropertyCb = unsafe extern "C" fn(*mut Ctx, Ref, *mut JsStr, Ref, *mut Ref) -> bool;
type DeletePropertyCb = unsafe extern "C" fn(*mut Ctx, Ref, *mut JsStr, *mut Ref) -> bool;
type GetPropertyNamesCb = unsafe extern "C" fn(*mut Ctx, Ref, *mut NameArray);
type CallAsFunctionCb = unsafe extern "C" fn(*mut Ctx, Ref, Ref, usize, *const Ref, *mut Ref) -> Ref;
type CallAsConstructorCb = unsafe extern "C" fn(*mut Ctx, Ref, usize, *const Ref, *mut Ref) -> Ref;
type HasInstanceCb = unsafe extern "C" fn(*mut Ctx, Ref, Ref, *mut Ref) -> bool;
type ConvertToTypeCb = unsafe extern "C" fn(*mut Ctx, Ref, c_int, *mut Ref) -> Ref;

#[repr(C)]
pub struct StaticValueC {
    pub(super) name: *const c_char,
    pub(super) get: Option<GetPropertyCb>,
    pub(super) set: Option<SetPropertyCb>,
    pub(super) attrs: u32,
}
#[repr(C)]
pub struct StaticFunctionC {
    pub(super) name: *const c_char,
    pub(super) call: Option<CallAsFunctionCb>,
    pub(super) attrs: u32,
}
#[repr(C)]
pub struct ClassDefC {
    pub(super) version: c_int,
    pub(super) attributes: u32,
    pub(super) class_name: *const c_char,
    pub(super) parent: *mut Class,
    pub(super) static_values: *const StaticValueC,
    pub(super) static_functions: *const StaticFunctionC,
    pub(super) initialize: Option<InitializeCb>,
    pub(super) finalize: Option<FinalizeCb>,
    pub(super) has_property: Option<HasPropertyCb>,
    pub(super) get_property: Option<GetPropertyCb>,
    pub(super) set_property: Option<SetPropertyCb>,
    pub(super) delete_property: Option<DeletePropertyCb>,
    pub(super) get_property_names: Option<GetPropertyNamesCb>,
    pub(super) call_as_function: Option<CallAsFunctionCb>,
    pub(super) call_as_constructor: Option<CallAsConstructorCb>,
    pub(super) has_instance: Option<HasInstanceCb>,
    pub(super) convert_to_type: Option<ConvertToTypeCb>,
}

pub struct StaticValue {
    name: String,
    get: Option<GetPropertyCb>,
    set: Option<SetPropertyCb>,
    attrs: u32,
}
pub struct StaticFunction {
    name: String,
    call: CallAsFunctionCb,
    attrs: u32,
}

pub struct Class {
    rc: usize,
    name: std::ffi::CString,
    parent: *mut Class,
    values: Vec<StaticValue>,
    funcs: Vec<StaticFunction>,
    initialize: Option<InitializeCb>,
    finalize: Option<FinalizeCb>,
    has_property: Option<HasPropertyCb>,
    get_property: Option<GetPropertyCb>,
    set_property: Option<SetPropertyCb>,
    delete_property: Option<DeletePropertyCb>,
    get_property_names: Option<GetPropertyNamesCb>,
    call_as_function: Option<CallAsFunctionCb>,
    call_as_constructor: Option<CallAsConstructorCb>,
    has_instance: Option<HasInstanceCb>,
    convert_to_type: Option<ConvertToTypeCb>,
    /// QuickJS class id (allocated once, registered per runtime on demand).
    id: StdCell<JSClassID>,
}

/// What a native object does when called.
enum Kind {
    Plain,
    Function(CallAsFunctionCb),
    Constructor(Option<CallAsConstructorCb>),
    StaticGet(GetPropertyCb, *mut JsStr),
    StaticSet(SetPropertyCb, *mut JsStr),
    HasInstance(HasInstanceCb),
    ToPrimitive(ConvertToTypeCb),
}

struct ObjData {
    class: *mut Class,
    private: *mut c_void,
    kind: Kind,
}

pub struct NameArray {
    pub(super) rc: usize,
    pub(super) names: Vec<*mut JsStr>,
}

static FN_CLASS: AtomicU64 = AtomicU64::new(0);
static MY_CLASSES: std::sync::Mutex<Vec<JSClassID>> = std::sync::Mutex::new(Vec::new());

fn note_class(id: JSClassID) {
    MY_CLASSES.lock().unwrap_or_else(|e| e.into_inner()).push(id);
}
fn is_my_class(id: JSClassID) -> bool {
    MY_CLASSES.lock().unwrap_or_else(|e| e.into_inner()).contains(&id)
}

unsafe fn chain(mut c: *mut Class) -> Vec<*mut Class> {
    let mut v = Vec::new();
    while !c.is_null() && v.len() < 64 {
        v.push(c);
        c = (*c).parent;
    }
    v
}

fn leak_cstr(s: &CStr) -> *const c_char {
    Box::leak(s.to_owned().into_boxed_c_str()).as_ptr()
}

unsafe fn plain_class_id(rt: *mut JSRuntime) -> JSClassID {
    let mut id = FN_CLASS.load(Ordering::Relaxed) as JSClassID;
    if id == 0 {
        let mut n: JSClassID = 0;
        JS_NewClassID(&mut n);
        FN_CLASS.store(n as u64, Ordering::Relaxed);
        note_class(n);
        id = n;
    }
    if JS_IsRegisteredClass(rt, id) == 0 {
        let def = JSClassDef {
            class_name: c"Function".as_ptr(),
            finalizer: Some(finalizer),
            gc_mark: None,
            call: Some(call_tramp),
            exotic: std::ptr::null_mut(),
        };
        JS_NewClass(rt, id, &def);
    }
    id
}

unsafe fn class_id(rt: *mut JSRuntime, cls: *mut Class) -> JSClassID {
    let c = &*cls;
    let mut id = c.id.get();
    if id == 0 {
        JS_NewClassID(&mut id);
        c.id.set(id);
        note_class(id);
    }
    if JS_IsRegisteredClass(rt, id) == 0 {
        let ch = chain(cls);
        let callable = ch.iter().any(|k| (**k).call_as_function.is_some() || (**k).call_as_constructor.is_some());
        let exotic = ch.iter().any(|k| {
            let k = &**k;
            k.has_property.is_some() || k.get_property.is_some() || k.set_property.is_some() || k.delete_property.is_some() || k.get_property_names.is_some()
        });
        let em: *mut JSClassExoticMethods = if exotic {
            Box::into_raw(Box::new(JSClassExoticMethods {
                get_own_property: Some(exotic_own),
                get_own_property_names: Some(exotic_names),
                delete_property: Some(exotic_delete),
                define_own_property: None,
                has_property: Some(exotic_has),
                get_property: Some(exotic_get),
                set_property: Some(exotic_set),
                get_prototype: None,
                set_prototype: None,
                is_extensible: None,
                prevent_extensions: None,
            }))
        } else {
            std::ptr::null_mut()
        };
        let def = JSClassDef {
            class_name: leak_cstr(&c.name),
            finalizer: Some(finalizer),
            gc_mark: None,
            call: if callable { Some(call_tramp) } else { None },
            exotic: em,
        };
        JS_NewClass(rt, id, &def);
    }
    id
}

unsafe fn rt_of(c: *mut Ctx) -> *mut JSRuntime {
    (*grp(c)).rt
}

/// A stack cell that stands for an object inside a finalizer or callback (no refcount change).
struct Temp(Cell);
impl Temp {
    fn new(v: JSValue) -> Temp {
        Temp(Cell { v })
    }
    fn r(&mut self) -> Ref {
        &mut self.0 as *mut Cell as Ref
    }
}

unsafe extern "C" fn finalizer(_rt: *mut JSRuntime, val: JSValue) {
    let mut id: JSClassID = 0;
    let p = JS_GetAnyOpaque(val, &mut id);
    if p.is_null() || !is_my_class(id) {
        return;
    }
    let d = Box::from_raw(p as *mut ObjData);
    if let Kind::StaticGet(_, n) | Kind::StaticSet(_, n) = d.kind {
        JSStringRelease(n);
    }
    if !d.class.is_null() {
        let mut t = Temp::new(val);
        for k in chain(d.class) {
            if let Some(f) = (*k).finalize {
                f(t.r());
            }
        }
    }
}

unsafe fn obj_data(v: JSValue) -> Option<&'static mut ObjData> {
    if !is_object(v) {
        return None;
    }
    let mut id: JSClassID = 0;
    let p = JS_GetAnyOpaque(v, &mut id);
    if p.is_null() || !is_my_class(id) {
        None
    } else {
        Some(&mut *(p as *mut ObjData))
    }
}

unsafe fn ctx_of(q: *mut JSContext) -> *mut Ctx {
    JS_GetContextOpaque(q) as *mut Ctx
}

unsafe extern "C" fn call_tramp(q: *mut JSContext, func: JSValue, this: JSValue, argc: c_int, argv: *mut JSValue, flags: c_int) -> JSValue {
    let c = ctx_of(q);
    let Some(d) = obj_data(func) else { return UNDEFINED };
    let g = grp(c);
    let is_new = flags & CALL_FLAG_CONSTRUCTOR != 0;
    let mut args: Vec<Ref> = Vec::with_capacity(argc.max(0) as usize);
    for i in 0..argc.max(0) as usize {
        args.push(g.r(dup(*argv.add(i))));
    }
    let mut exc: Ref = 0;
    let mut tf = Temp::new(func);
    let f = tf.r();
    let result: Ref;
    match d.kind {
        Kind::Function(cb) if !is_new => {
            let this_r = g.r(dup(this));
            result = cb(c, f, this_r, args.len(), args.as_ptr(), &mut exc);
        }
        Kind::StaticGet(cb, name) => {
            let this_r = g.r(dup(this));
            result = cb(c, this_r, name, &mut exc);
        }
        Kind::HasInstance(cb) => {
            let this_r = g.r(dup(this));
            let inst = args.first().copied().unwrap_or(0);
            let yes = cb(c, this_r, inst, &mut exc);
            result = g.r(boolean(yes));
        }
        Kind::ToPrimitive(cb) => {
            let this_r = g.r(dup(this));
            let hint = args.first().map(|&h| string_units(c, decode(h)).map(|u| String::from_utf16_lossy(&u)).unwrap_or_default()).unwrap_or_default();
            let ty = if hint == "string" { 4 } else { 3 };
            let r = cb(c, this_r, ty, &mut exc);
            if r != 0 || exc != 0 {
                result = r;
            } else {
                // callback declined: ordinary conversion
                let order: [&CStr; 2] = if hint == "string" { [c"toString", c"valueOf"] } else { [c"valueOf", c"toString"] };
                let mut out = EXCEPTION;
                for m in order {
                    let f = JS_GetPropertyStr(q, this, m.as_ptr());
                    if JS_IsFunction(q, f) > 0 {
                        let v = JS_Call(q, f, this, 0, std::ptr::null_mut());
                        free(q, f);
                        if is_exception(v) {
                            return v;
                        }
                        if !is_object(v) {
                            out = v;
                            break;
                        }
                        free(q, v);
                    } else {
                        free(q, f);
                    }
                }
                if is_exception(out) {
                    JS_ThrowTypeError(q, c"Cannot convert object to primitive value".as_ptr());
                    return EXCEPTION;
                }
                return out;
            }
        }
        Kind::StaticSet(cb, name) => {
            let this_r = g.r(dup(this));
            let v = args.first().copied().unwrap_or(0);
            let _ = cb(c, this_r, name, v, &mut exc);
            result = 0;
        }
        _ => {
            let mut handled = false;
            let mut res: Ref = 0;
            if is_new {
                let cb = match d.kind {
                    Kind::Constructor(cb) => cb,
                    _ => None,
                }
                .or_else(|| chain(d.class).iter().find_map(|k| (**k).call_as_constructor));
                if let Some(cb) = cb {
                    res = cb(c, f, args.len(), args.as_ptr(), &mut exc);
                    handled = true;
                } else if matches!(d.kind, Kind::Constructor(None)) {
                    // default constructor: an instance of the class (or a plain object)
                    let o = make_instance(c, d.class, std::ptr::null_mut());
                    res = g.r(o);
                    handled = true;
                }
            } else if let Some(cb) = chain(d.class).iter().find_map(|k| (**k).call_as_function) {
                let this_r = g.r(dup(this));
                res = cb(c, f, this_r, args.len(), args.as_ptr(), &mut exc);
                handled = true;
            }
            if !handled {
                JS_ThrowTypeError(q, c"object is not callable".as_ptr());
                return EXCEPTION;
            }
            result = res;
        }
    }
    if exc != 0 {
        JS_Throw(q, dupd(exc));
        return EXCEPTION;
    }
    if result == 0 {
        UNDEFINED
    } else {
        dupd(result)
    }
}

// ----- exotic property hooks (classes with property callbacks) -----

unsafe fn name_of_atom(c: *mut Ctx, atom: JSAtom) -> Option<*mut JsStr> {
    let v = JS_AtomToString((*c).q, atom);
    if is_exception(v) {
        return None;
    }
    let u = string_units(c, v);
    free((*c).q, v);
    u.map(jstr_new)
}

unsafe fn is_symbol_atom(c: *mut Ctx, atom: JSAtom) -> bool {
    let v = JS_AtomToValue((*c).q, atom);
    let s = v.tag == TAG_SYMBOL;
    free((*c).q, v);
    s
}

thread_local!(static SKIP_HOOK: StdCell<bool> = const { StdCell::new(false) });

/// `JS_GetOwnProperty` without the class's own-property hook (the callbacks already ran).
unsafe fn own_plain(q: *mut JSContext, desc: *mut JSPropertyDescriptor, obj: JSValue, atom: JSAtom) -> c_int {
    SKIP_HOOK.with(|f| f.set(true));
    let r = JS_GetOwnProperty(q, desc, obj, atom);
    SKIP_HOOK.with(|f| f.set(false));
    r
}

/// Own-property fallback for names the class's callbacks answer (needed for `Object.keys`, `in`).
unsafe extern "C" fn exotic_own(q: *mut JSContext, desc: *mut JSPropertyDescriptor, obj: JSValue, atom: JSAtom) -> c_int {
    if SKIP_HOOK.with(|f| f.get()) {
        return 0;
    }
    let c = ctx_of(q);
    let Some(d) = obj_data(obj) else { return 0 };
    if d.class.is_null() || is_symbol_atom(c, atom) {
        return 0;
    }
    let Some(name) = name_of_atom(c, atom) else { return 0 };
    let mut t = Temp::new(obj);
    let mut found: Option<Ref> = None;
    let mut present = false;
    for k in chain(d.class) {
        let k = &*k;
        if let Some(f) = k.get_property {
            let mut exc: Ref = 0;
            let r = f(c, t.r(), name, &mut exc);
            if exc != 0 {
                free(q, dupd(exc));
            }
            if r != 0 {
                found = Some(r);
                break;
            }
        }
        if let Some(f) = k.has_property {
            if f(c, t.r(), name) {
                present = true;
            }
        }
    }
    JSStringRelease(name);
    if found.is_none() && !present {
        return 0;
    }
    if !desc.is_null() {
        *desc = JSPropertyDescriptor {
            flags: PROP_C_W_E,
            value: found.map(|r| dupd(r)).unwrap_or(UNDEFINED),
            getter: UNDEFINED,
            setter: UNDEFINED,
        };
    }
    1
}

unsafe extern "C" fn exotic_get(q: *mut JSContext, obj: JSValue, atom: JSAtom, receiver: JSValue) -> JSValue {
    let c = ctx_of(q);
    if let Some(d) = obj_data(obj) {
        if !d.class.is_null() && !is_symbol_atom(c, atom) {
            if let Some(name) = name_of_atom(c, atom) {
                let ks = chain(d.class);
                let mut t = Temp::new(obj);
                let mut out = None;
                for k in &ks {
                    let k = &**k;
                    let mut exc: Ref = 0;
                    if let Some(f) = k.get_property {
                        let r = f(c, t.r(), name, &mut exc);
                        if exc != 0 {
                            JSStringRelease(name);
                            JS_Throw(q, dupd(exc));
                            return EXCEPTION;
                        }
                        if r != 0 {
                            out = Some(dupd(r));
                            break;
                        }
                    }
                }
                JSStringRelease(name);
                if let Some(v) = out {
                    return v;
                }
            }
        }
    }
    ordinary_get(q, obj, atom, receiver)
}

/// Own property, then the prototype chain (what QuickJS would do without the hook).
unsafe fn ordinary_get(q: *mut JSContext, obj: JSValue, atom: JSAtom, receiver: JSValue) -> JSValue {
    let mut desc: JSPropertyDescriptor = std::mem::zeroed();
    let r = own_plain(q, &mut desc, obj, atom);
    if r < 0 {
        return EXCEPTION;
    }
    if r > 0 {
        if desc.flags & (1 << 4) != 0 {
            // accessor
            free(q, desc.setter);
            let g = desc.getter;
            let out = if is_undefined(g) { UNDEFINED } else { JS_Call(q, g, receiver, 0, std::ptr::null_mut()) };
            free(q, g);
            return out;
        }
        free(q, desc.getter);
        free(q, desc.setter);
        return desc.value;
    }
    let proto = JS_GetPrototype(q, obj);
    if !is_object(proto) {
        free(q, proto);
        return UNDEFINED;
    }
    let v = JS_GetPropertyInternal(q, proto, atom, receiver, 0);
    free(q, proto);
    v
}

unsafe extern "C" fn exotic_has(q: *mut JSContext, obj: JSValue, atom: JSAtom) -> c_int {
    let c = ctx_of(q);
    if let Some(d) = obj_data(obj) {
        if !d.class.is_null() && !is_symbol_atom(c, atom) {
            if let Some(name) = name_of_atom(c, atom) {
                let mut t = Temp::new(obj);
                for k in chain(d.class) {
                    let k = &*k;
                    if let Some(f) = k.has_property {
                        if f(c, t.r(), name) {
                            JSStringRelease(name);
                            return 1;
                        }
                    } else if let Some(f) = k.get_property {
                        let mut exc: Ref = 0;
                        if f(c, t.r(), name, &mut exc) != 0 {
                            JSStringRelease(name);
                            return 1;
                        }
                        if exc != 0 {
                            let e = dupd(exc);
                            free(q, e);
                        }
                    }
                }
                JSStringRelease(name);
            }
        }
    }
    let mut desc: JSPropertyDescriptor = std::mem::zeroed();
    let r = own_plain(q, &mut desc, obj, atom);
    if r > 0 {
        free(q, desc.value);
        free(q, desc.getter);
        free(q, desc.setter);
        return 1;
    }
    let proto = JS_GetPrototype(q, obj);
    let out = if is_object(proto) { JS_HasProperty(q, proto, atom) } else { 0 };
    free(q, proto);
    out
}

unsafe extern "C" fn exotic_set(q: *mut JSContext, obj: JSValue, atom: JSAtom, value: JSValue, receiver: JSValue, _flags: c_int) -> c_int {
    let c = ctx_of(q);
    if let Some(d) = obj_data(obj) {
        if !d.class.is_null() && !is_symbol_atom(c, atom) {
            if let Some(name) = name_of_atom(c, atom) {
                let g = grp(c);
                let mut t = Temp::new(obj);
                let vr = g.r(dup(value));
                for k in chain(d.class) {
                    let k = &*k;
                    if let Some(f) = k.set_property {
                        let mut exc: Ref = 0;
                        let handled = f(c, t.r(), name, vr, &mut exc);
                        if exc != 0 {
                            JSStringRelease(name);
                            JS_Throw(q, dupd(exc));
                            return -1;
                        }
                        if handled {
                            JSStringRelease(name);
                            return 1;
                        }
                    }
                }
                JSStringRelease(name);
            }
        }
    }
    // setters on the prototype chain (static values) or the own data property
    let mut cur = dup(obj);
    for _ in 0..64 {
        let mut desc: JSPropertyDescriptor = std::mem::zeroed();
        let r = own_plain(q, &mut desc, cur, atom);
        if r > 0 {
            if desc.flags & (1 << 4) != 0 {
                free(q, desc.getter);
                let s = desc.setter;
                let mut a = [value];
                let rr = if is_undefined(s) { UNDEFINED } else { JS_Call(q, s, receiver, 1, a.as_mut_ptr()) };
                free(q, s);
                free(q, cur);
                if is_exception(rr) {
                    return -1;
                }
                free(q, rr);
                return 1;
            }
            free(q, desc.value);
            free(q, desc.getter);
            free(q, desc.setter);
            break;
        }
        let proto = JS_GetPrototype(q, cur);
        free(q, cur);
        if !is_object(proto) {
            free(q, proto);
            cur = UNDEFINED;
            break;
        }
        cur = proto;
    }
    free(q, cur);
    let r = JS_DefinePropertyValue(q, obj, atom, dup(value), PROP_C_W_E);
    if r < 0 {
        -1
    } else {
        1
    }
}

unsafe extern "C" fn exotic_delete(q: *mut JSContext, obj: JSValue, atom: JSAtom) -> c_int {
    let c = ctx_of(q);
    if let Some(d) = obj_data(obj) {
        if !d.class.is_null() && !is_symbol_atom(c, atom) {
            if let Some(name) = name_of_atom(c, atom) {
                let mut t = Temp::new(obj);
                for k in chain(d.class) {
                    if let Some(f) = (*k).delete_property {
                        let mut exc: Ref = 0;
                        let done = f(c, t.r(), name, &mut exc);
                        if exc != 0 {
                            JSStringRelease(name);
                            JS_Throw(q, dupd(exc));
                            return -1;
                        }
                        if done {
                            JSStringRelease(name);
                            return 1;
                        }
                    }
                }
                JSStringRelease(name);
            }
        }
    }
    // not deletable through the hook: ordinary properties of native objects stay
    let mut desc: JSPropertyDescriptor = std::mem::zeroed();
    if own_plain(q, &mut desc, obj, atom) > 0 {
        free(q, desc.value);
        free(q, desc.getter);
        free(q, desc.setter);
        return 0;
    }
    1
}

unsafe extern "C" fn exotic_names(q: *mut JSContext, ptab: *mut *mut JSPropertyEnum, plen: *mut u32, obj: JSValue) -> c_int {
    *ptab = std::ptr::null_mut();
    *plen = 0;
    let c = ctx_of(q);
    let Some(d) = obj_data(obj) else { return 0 };
    if d.class.is_null() {
        return 0;
    }
    let mut acc = NameArray { rc: 1, names: Vec::new() };
    let mut t = Temp::new(obj);
    for k in chain(d.class).into_iter().rev() {
        if let Some(f) = (*k).get_property_names {
            f(c, t.r(), &mut acc);
        }
    }
    if acc.names.is_empty() {
        return 0;
    }
    let n = acc.names.len();
    let mem = js_alloc(q, n * std::mem::size_of::<JSPropertyEnum>()) as *mut JSPropertyEnum;
    if mem.is_null() {
        return -1;
    }
    for (i, s) in acc.names.iter().enumerate() {
        let b = cesu8(jstr(*s));
        let atom = JS_NewAtomLen(q, b.as_ptr() as *const c_char, b.len());
        *mem.add(i) = JSPropertyEnum { is_enumerable: 1, atom };
        JSStringRelease(*s);
    }
    *ptab = mem;
    *plen = n as u32;
    0
}

unsafe fn js_alloc(q: *mut JSContext, n: usize) -> *mut c_void {
    extern "C" {
        fn js_malloc(ctx: *mut JSContext, size: usize) -> *mut c_void;
    }
    js_malloc(q, n)
}

// ----- class API -----

pub unsafe extern "C" fn JSClassCreate(def: *const ClassDefC) -> *mut Class {
    if def.is_null() {
        return std::ptr::null_mut();
    }
    let d = &*def;
    let mut values = Vec::new();
    if !d.static_values.is_null() {
        let mut p = d.static_values;
        while !(*p).name.is_null() {
            values.push(StaticValue { name: CStr::from_ptr((*p).name).to_string_lossy().into_owned(), get: (*p).get, set: (*p).set, attrs: (*p).attrs });
            p = p.add(1);
        }
    }
    let mut funcs = Vec::new();
    if !d.static_functions.is_null() {
        let mut p = d.static_functions;
        while !(*p).name.is_null() {
            if let Some(call) = (*p).call {
                funcs.push(StaticFunction { name: CStr::from_ptr((*p).name).to_string_lossy().into_owned(), call, attrs: (*p).attrs });
            }
            p = p.add(1);
        }
    }
    let name = if d.class_name.is_null() { c"Object".to_owned() } else { CStr::from_ptr(d.class_name).to_owned() };
    if !d.parent.is_null() {
        (*d.parent).rc += 1;
    }
    Box::into_raw(Box::new(Class {
        rc: 1,
        name,
        parent: d.parent,
        values,
        funcs,
        initialize: d.initialize,
        finalize: d.finalize,
        has_property: d.has_property,
        get_property: d.get_property,
        set_property: d.set_property,
        delete_property: d.delete_property,
        get_property_names: d.get_property_names,
        call_as_function: d.call_as_function,
        call_as_constructor: d.call_as_constructor,
        has_instance: d.has_instance,
        convert_to_type: d.convert_to_type,
        id: StdCell::new(0),
    }))
}
pub unsafe extern "C" fn JSClassRetain(c: *mut Class) -> *mut Class {
    if !c.is_null() {
        (*c).rc += 1;
    }
    c
}
pub unsafe extern "C" fn JSClassRelease(_c: *mut Class) {
    // Classes stay alive for the process: instances and QuickJS class records point at them.
}

fn prop_flags(attrs: u32) -> c_int {
    let mut f = 0;
    if attrs & 2 == 0 {
        f |= PROP_WRITABLE;
    }
    if attrs & 4 == 0 {
        f |= PROP_ENUMERABLE;
    }
    if attrs & 8 == 0 {
        f |= PROP_CONFIGURABLE;
    }
    f
}

unsafe fn native_fn(c: *mut Ctx, kind: Kind, name: &str, length: c_int) -> JSValue {
    let q = (*c).q;
    let id = plain_class_id(rt_of(c));
    let fproto = function_proto(c);
    let o = JS_NewObjectProtoClass(q, fproto, id);
    free(q, fproto);
    if is_exception(o) {
        return o;
    }
    let is_ctor = matches!(kind, Kind::Constructor(_));
    let d = Box::new(ObjData { class: std::ptr::null_mut(), private: std::ptr::null_mut(), kind });
    JS_SetOpaque(o, Box::into_raw(d) as *mut c_void);
    if is_ctor {
        JS_SetConstructorBit(q, o, 1);
    }
    let nm = std::ffi::CString::new(name).unwrap_or_default();
    let a = JS_NewAtomLen(q, c"name".as_ptr(), 4);
    JS_DefinePropertyValue(q, o, a, JS_NewStringLen(q, nm.as_ptr(), name.len()), PROP_CONFIGURABLE);
    JS_FreeAtom(q, a);
    let a = JS_NewAtomLen(q, c"length".as_ptr(), 6);
    JS_DefinePropertyValue(q, o, a, int32(length), PROP_CONFIGURABLE);
    JS_FreeAtom(q, a);
    o
}

unsafe fn function_proto(c: *mut Ctx) -> JSValue {
    let q = (*c).q;
    let g = JS_GetGlobalObject(q);
    let f = JS_GetPropertyStr(q, g, c"Function".as_ptr());
    let p = JS_GetPropertyStr(q, f, c"prototype".as_ptr());
    free(q, f);
    free(q, g);
    p
}

/// The prototype object that carries a class's static functions and values (cached per context).
unsafe fn class_proto(c: *mut Ctx, cls: *mut Class) -> JSValue {
    if let Some(v) = (*c).protos.get(&(cls as usize)) {
        return *v;
    }
    let q = (*c).q;
    let proto = if (*cls).parent.is_null() {
        JS_NewObject(q)
    } else {
        let pp = class_proto(c, (*cls).parent);
        JS_NewObjectProto(q, pp)
    };
    (*c).protos.insert(cls as usize, proto);
    for f in &(*cls).funcs {
        let fo = native_fn(c, Kind::Function(f.call), &f.name, 0);
        let nm = std::ffi::CString::new(f.name.as_str()).unwrap_or_default();
        let a = JS_NewAtomLen(q, nm.as_ptr(), f.name.len());
        JS_DefinePropertyValue(q, proto, a, fo, prop_flags(f.attrs));
        JS_FreeAtom(q, a);
    }
    for v in &(*cls).values {
        let nm = std::ffi::CString::new(v.name.as_str()).unwrap_or_default();
        let a = JS_NewAtomLen(q, nm.as_ptr(), v.name.len());
        let name_js = jstr_from_str(&v.name);
        let getter = match v.get {
            Some(g) => {
                (*name_js).rc.set((*name_js).rc.get() + 1);
                native_fn(c, Kind::StaticGet(g, name_js), &v.name, 0)
            }
            None => UNDEFINED,
        };
        let setter = match v.set {
            Some(s) if v.attrs & 2 == 0 => {
                (*name_js).rc.set((*name_js).rc.get() + 1);
                native_fn(c, Kind::StaticSet(s, name_js), &v.name, 1)
            }
            _ => UNDEFINED,
        };
        JSStringRelease(name_js);
        let mut fl = 0;
        if v.attrs & 4 == 0 {
            fl |= PROP_ENUMERABLE;
        }
        if v.attrs & 8 == 0 {
            fl |= PROP_CONFIGURABLE;
        }
        JS_DefinePropertyGetSet(q, proto, a, getter, setter, fl);
        JS_FreeAtom(q, a);
    }
    let chain_cls = chain(cls);
    if let Some(cb) = chain_cls.iter().find_map(|k| (**k).has_instance) {
        let f = native_fn(c, Kind::HasInstance(cb), "[Symbol.hasInstance]", 1);
        define_symbol_property(c, proto, "hasInstance", f);
    }
    if let Some(cb) = chain_cls.iter().find_map(|k| (**k).convert_to_type) {
        let f = native_fn(c, Kind::ToPrimitive(cb), "[Symbol.toPrimitive]", 1);
        define_symbol_property(c, proto, "toPrimitive", f);
    }
    proto
}

unsafe fn define_symbol_property(c: *mut Ctx, obj: JSValue, symbol: &str, value: JSValue) {
    let q = (*c).q;
    let g = JS_GetGlobalObject(q);
    let sym_ctor = JS_GetPropertyStr(q, g, c"Symbol".as_ptr());
    let nm = std::ffi::CString::new(symbol).unwrap_or_default();
    let sym = JS_GetPropertyStr(q, sym_ctor, nm.as_ptr());
    let atom = JS_ValueToAtom(q, sym);
    JS_DefinePropertyValue(q, obj, atom, value, PROP_WRITABLE | PROP_CONFIGURABLE);
    JS_FreeAtom(q, atom);
    free(q, sym);
    free(q, sym_ctor);
    free(q, g);
}

unsafe fn make_instance(c: *mut Ctx, cls: *mut Class, private: *mut c_void) -> JSValue {
    let q = (*c).q;
    if cls.is_null() {
        return JS_NewObject(q);
    }
    let id = class_id(rt_of(c), cls);
    let proto = class_proto(c, cls);
    let o = JS_NewObjectProtoClass(q, proto, id);
    if is_exception(o) {
        return o;
    }
    let ctor = chain(cls).iter().any(|k| (**k).call_as_constructor.is_some());
    JS_SetOpaque(o, Box::into_raw(Box::new(ObjData { class: cls, private, kind: Kind::Plain })) as *mut c_void);
    if ctor {
        JS_SetConstructorBit(q, o, 1);
    }
    // initialize: base class first
    let mut t = Temp::new(o);
    for k in chain(cls).into_iter().rev() {
        if let Some(f) = (*k).initialize {
            f(c, t.r());
        }
    }
    o
}

pub unsafe extern "C" fn JSObjectMake(c: *mut Ctx, cls: *mut Class, data: *mut c_void) -> Ref {
    let _l = enter(c);
    let o = make_instance(c, cls, data);
    grp(c).r(o)
}

pub unsafe extern "C" fn JSObjectMakeFunctionWithCallback(c: *mut Ctx, name: *mut JsStr, cb: Option<CallAsFunctionCb>) -> Ref {
    let _l = enter(c);
    let Some(cb) = cb else { return 0 };
    let nm = if name.is_null() { String::new() } else { jstr_string(name) };
    let o = native_fn(c, Kind::Function(cb), &nm, 0);
    grp(c).r(o)
}

pub unsafe extern "C" fn JSObjectMakeConstructor(c: *mut Ctx, cls: *mut Class, cb: Option<CallAsConstructorCb>) -> Ref {
    let _l = enter(c);
    let q = (*c).q;
    let name = if cls.is_null() { String::new() } else { (*cls).name.to_string_lossy().into_owned() };
    let o = native_fn(c, Kind::Constructor(cb), &name, 0);
    if let Some(d) = obj_data(o) {
        d.class = cls;
    }
    let proto = if cls.is_null() { JS_NewObject(q) } else { dup(class_proto(c, cls)) };
    JS_DefinePropertyValue(q, proto, JS_NewAtomLen(q, c"constructor".as_ptr(), 11), dup(o), PROP_WRITABLE | PROP_CONFIGURABLE);
    let a = JS_NewAtomLen(q, c"prototype".as_ptr(), 9);
    JS_DefinePropertyValue(q, o, a, proto, 0);
    JS_FreeAtom(q, a);
    grp(c).r(o)
}

pub unsafe extern "C" fn JSObjectMakeFunction(
    c: *mut Ctx,
    name: *mut JsStr,
    n: u32,
    params: *const *mut JsStr,
    body: *mut JsStr,
    url: *mut JsStr,
    _line: c_int,
    exc: *mut Ref,
) -> Ref {
    let _l = enter(c);
    let q = (*c).q;
    let nm = if name.is_null() { String::new() } else { jstr_string(name) };
    let plist: Vec<String> = (0..n as usize).map(|i| jstr_string(*params.add(i))).collect();
    let src = format!("(function {}({}) {{\n{}\n}})", nm, plist.join(","), jstr_string(body));
    let mut b = src.into_bytes();
    let len = b.len();
    b.push(0);
    let file = std::ffi::CString::new(if url.is_null() { "<anonymous>".to_string() } else { jstr_string(url) }).unwrap_or_default();
    let v = JS_Eval(q, b.as_ptr() as *const c_char, len, file.as_ptr(), EVAL_GLOBAL);
    match ok(c, v, exc) {
        Some(v) => grp(c).r(v),
        None => 0,
    }
}

pub unsafe extern "C" fn JSObjectMakeArray(c: *mut Ctx, n: usize, args: *const Ref, _exc: *mut Ref) -> Ref {
    let _l = enter(c);
    let q = (*c).q;
    let a = JS_NewArray(q);
    for i in 0..n {
        JS_SetPropertyUint32(q, a, i as u32, dupd(*args.add(i)));
    }
    grp(c).r(a)
}

pub unsafe extern "C" fn JSObjectMakeDate(c: *mut Ctx, n: usize, args: *const Ref, exc: *mut Ref) -> Ref {
    let _l = enter(c);
    let mut a: Vec<JSValue> = (0..n).map(|i| decode(*args.add(i))).collect();
    let h = helpers(c);
    let f = JS_GetPropertyStr((*c).q, h, c"date".as_ptr());
    let r = JS_Call((*c).q, f, UNDEFINED, a.len() as c_int, a.as_mut_ptr());
    free((*c).q, f);
    match ok(c, r, exc) {
        Some(v) => grp(c).r(v),
        None => 0,
    }
}

pub unsafe extern "C" fn JSObjectMakeError(c: *mut Ctx, n: usize, args: *const Ref, exc: *mut Ref) -> Ref {
    let _l = enter(c);
    let mut a = [if n > 0 { decode(*args) } else { UNDEFINED }];
    let r = helper_call(c, c"err", &mut a);
    match ok(c, r, exc) {
        Some(v) => grp(c).r(v),
        None => 0,
    }
}

pub unsafe extern "C" fn JSObjectMakeRegExp(c: *mut Ctx, n: usize, args: *const Ref, exc: *mut Ref) -> Ref {
    let _l = enter(c);
    let mut a: Vec<JSValue> = (0..n).map(|i| decode(*args.add(i))).collect();
    let h = helpers(c);
    let f = JS_GetPropertyStr((*c).q, h, c"regexp".as_ptr());
    let r = JS_Call((*c).q, f, UNDEFINED, a.len() as c_int, a.as_mut_ptr());
    free((*c).q, f);
    match ok(c, r, exc) {
        Some(v) => grp(c).r(v),
        None => 0,
    }
}

pub unsafe extern "C" fn JSObjectMakeDeferredPromise(c: *mut Ctx, resolve: *mut Ref, reject: *mut Ref, exc: *mut Ref) -> Ref {
    let _l = enter(c);
    let mut funcs = [UNDEFINED; 2];
    let p = JS_NewPromiseCapability((*c).q, funcs.as_mut_ptr());
    let Some(p) = ok(c, p, exc) else { return 0 };
    let g = grp(c);
    if !resolve.is_null() {
        *resolve = g.r(funcs[0]);
    } else {
        free((*c).q, funcs[0]);
    }
    if !reject.is_null() {
        *reject = g.r(funcs[1]);
    } else {
        free((*c).q, funcs[1]);
    }
    g.r(p)
}

pub unsafe extern "C" fn JSObjectGetPrototype(c: *mut Ctx, o: Ref) -> Ref {
    let _l = enter(c);
    let p = JS_GetPrototype((*c).q, decode(o));
    if is_exception(p) {
        take_exception(c, std::ptr::null_mut());
        return SPECIAL_NULL_REF;
    }
    grp(c).r(p)
}
const SPECIAL_NULL_REF: Ref = 2;

pub unsafe extern "C" fn JSObjectSetPrototype(c: *mut Ctx, o: Ref, p: Ref) {
    let _l = enter(c);
    if JS_SetPrototype((*c).q, decode(o), decode(p)) < 0 {
        take_exception(c, std::ptr::null_mut());
    }
}

pub unsafe extern "C" fn JSObjectHasProperty(c: *mut Ctx, o: Ref, name: *mut JsStr) -> bool {
    let _l = enter(c);
    let a = atom_for(c, name);
    let r = JS_HasProperty((*c).q, decode(o), a);
    JS_FreeAtom((*c).q, a);
    if r < 0 {
        take_exception(c, std::ptr::null_mut());
    }
    r > 0
}

pub unsafe extern "C" fn JSObjectGetProperty(c: *mut Ctx, o: Ref, name: *mut JsStr, exc: *mut Ref) -> Ref {
    let _l = enter(c);
    let a = atom_for(c, name);
    let v = get_prop(c, decode(o), a);
    JS_FreeAtom((*c).q, a);
    match ok(c, v, exc) {
        Some(v) => grp(c).r(v),
        None => 0,
    }
}

unsafe fn get_prop(c: *mut Ctx, o: JSValue, atom: JSAtom) -> JSValue {
    if !is_object(o) {
        // primitives: look the property up on the wrapper
        let mut a = [o];
        let w = helper_call(c, c"obj", &mut a);
        if is_exception(w) {
            return w;
        }
        let v = get_property((*c).q, w, atom);
        free((*c).q, w);
        return v;
    }
    get_property((*c).q, o, atom)
}

pub unsafe extern "C" fn JSObjectSetProperty(c: *mut Ctx, o: Ref, name: *mut JsStr, v: Ref, attrs: u32, exc: *mut Ref) {
    let _l = enter(c);
    let q = (*c).q;
    let a = atom_for(c, name);
    let r = if attrs & 0xE == 0 {
        set_property(q, decode(o), a, dupd(v))
    } else {
        JS_DefinePropertyValue(q, decode(o), a, dupd(v), prop_flags(attrs))
    };
    JS_FreeAtom(q, a);
    if r < 0 {
        take_exception(c, exc);
    }
}

pub unsafe extern "C" fn JSObjectDeleteProperty(c: *mut Ctx, o: Ref, name: *mut JsStr, exc: *mut Ref) -> bool {
    let _l = enter(c);
    let a = atom_for(c, name);
    let r = JS_DeleteProperty((*c).q, decode(o), a, 0);
    JS_FreeAtom((*c).q, a);
    if r < 0 {
        take_exception(c, exc);
        return false;
    }
    r > 0
}

unsafe fn key_atom(c: *mut Ctx, key: Ref) -> JSAtom {
    JS_ValueToAtom((*c).q, decode(key))
}

pub unsafe extern "C" fn JSObjectHasPropertyForKey(c: *mut Ctx, o: Ref, key: Ref, exc: *mut Ref) -> bool {
    let _l = enter(c);
    let a = key_atom(c, key);
    let r = JS_HasProperty((*c).q, decode(o), a);
    JS_FreeAtom((*c).q, a);
    if r < 0 {
        take_exception(c, exc);
        return false;
    }
    r > 0
}
pub unsafe extern "C" fn JSObjectGetPropertyForKey(c: *mut Ctx, o: Ref, key: Ref, exc: *mut Ref) -> Ref {
    let _l = enter(c);
    let a = key_atom(c, key);
    let v = get_prop(c, decode(o), a);
    JS_FreeAtom((*c).q, a);
    match ok(c, v, exc) {
        Some(v) => grp(c).r(v),
        None => 0,
    }
}
pub unsafe extern "C" fn JSObjectSetPropertyForKey(c: *mut Ctx, o: Ref, key: Ref, v: Ref, attrs: u32, exc: *mut Ref) {
    let _l = enter(c);
    let q = (*c).q;
    let a = key_atom(c, key);
    let r = if attrs & 0xE == 0 {
        set_property(q, decode(o), a, dupd(v))
    } else {
        JS_DefinePropertyValue(q, decode(o), a, dupd(v), prop_flags(attrs))
    };
    JS_FreeAtom(q, a);
    if r < 0 {
        take_exception(c, exc);
    }
}
pub unsafe extern "C" fn JSObjectDeletePropertyForKey(c: *mut Ctx, o: Ref, key: Ref, exc: *mut Ref) -> bool {
    let _l = enter(c);
    let a = key_atom(c, key);
    let r = JS_DeleteProperty((*c).q, decode(o), a, 0);
    JS_FreeAtom((*c).q, a);
    if r < 0 {
        take_exception(c, exc);
        return false;
    }
    r > 0
}
pub unsafe extern "C" fn JSObjectGetPropertyAtIndex(c: *mut Ctx, o: Ref, i: u32, exc: *mut Ref) -> Ref {
    let _l = enter(c);
    let v = JS_GetPropertyUint32((*c).q, decode(o), i);
    match ok(c, v, exc) {
        Some(v) => grp(c).r(v),
        None => 0,
    }
}
pub unsafe extern "C" fn JSObjectSetPropertyAtIndex(c: *mut Ctx, o: Ref, i: u32, v: Ref, exc: *mut Ref) {
    let _l = enter(c);
    if JS_SetPropertyUint32((*c).q, decode(o), i, dupd(v)) < 0 {
        take_exception(c, exc);
    }
}

pub unsafe extern "C" fn JSObjectGetPrivate(o: Ref) -> *mut c_void {
    match obj_data(decode(o)) {
        Some(d) => d.private,
        None => std::ptr::null_mut(),
    }
}
pub unsafe extern "C" fn JSObjectSetPrivate(o: Ref, data: *mut c_void) -> bool {
    match obj_data(decode(o)) {
        Some(d) if !d.class.is_null() => {
            d.private = data;
            true
        }
        _ => false,
    }
}

pub unsafe extern "C" fn JSObjectIsFunction(c: *mut Ctx, o: Ref) -> bool {
    let _l = enter(c);
    let v = decode(o);
    is_object(v) && JS_IsFunction((*c).q, v) > 0
}
pub unsafe extern "C" fn JSObjectIsConstructor(c: *mut Ctx, o: Ref) -> bool {
    let _l = enter(c);
    let v = decode(o);
    is_object(v) && JS_IsConstructor((*c).q, v) > 0
}

pub unsafe extern "C" fn JSObjectCallAsFunction(c: *mut Ctx, f: Ref, this: Ref, argc: usize, argv: *const Ref, exc: *mut Ref) -> Ref {
    let _l = enter(c);
    let fv = decode(f);
    if !is_object(fv) || JS_IsFunction((*c).q, fv) <= 0 {
        return 0;
    }
    let mut a: Vec<JSValue> = (0..argc).map(|i| decode(*argv.add(i))).collect();
    let t = if this == 0 { UNDEFINED } else { decode(this) };
    let r = JS_Call((*c).q, fv, t, argc as c_int, a.as_mut_ptr());
    match ok(c, r, exc) {
        Some(v) => grp(c).r(v),
        None => 0,
    }
}
pub unsafe extern "C" fn JSObjectCallAsConstructor(c: *mut Ctx, f: Ref, argc: usize, argv: *const Ref, exc: *mut Ref) -> Ref {
    let _l = enter(c);
    let fv = decode(f);
    if !is_object(fv) || JS_IsConstructor((*c).q, fv) <= 0 {
        return 0;
    }
    let mut a: Vec<JSValue> = (0..argc).map(|i| decode(*argv.add(i))).collect();
    let r = JS_CallConstructor((*c).q, fv, argc as c_int, a.as_mut_ptr());
    match ok(c, r, exc) {
        Some(v) => grp(c).r(v),
        None => 0,
    }
}

pub unsafe extern "C" fn JSValueIsObjectOfClass(c: *mut Ctx, v: Ref, cls: *mut Class) -> bool {
    let _l = enter(c);
    let _ = c;
    match obj_data(decode(v)) {
        Some(d) => chain(d.class).contains(&cls),
        None => false,
    }
}

// ----- property name arrays -----

pub unsafe extern "C" fn JSObjectCopyPropertyNames(c: *mut Ctx, o: Ref) -> *mut NameArray {
    let _l = enter(c);
    let mut names = Vec::new();
    let mut a = [decode(o)];
    let r = helper_call(c, c"keys", &mut a);
    if !is_exception(r) {
        let q = (*c).q;
        let n = JS_GetPropertyStr(q, r, c"length".as_ptr());
        let len = float_of(n) as u32;
        for i in 0..len {
            let s = JS_GetPropertyUint32(q, r, i);
            if let Some(u) = string_units(c, s) {
                names.push(jstr_new(u));
            }
            free(q, s);
        }
        free(q, r);
    } else {
        take_exception(c, std::ptr::null_mut());
    }
    Box::into_raw(Box::new(NameArray { rc: 1, names }))
}
pub unsafe extern "C" fn JSPropertyNameArrayRetain(a: *mut NameArray) -> *mut NameArray {
    if !a.is_null() {
        (*a).rc += 1;
    }
    a
}
pub unsafe extern "C" fn JSPropertyNameArrayRelease(a: *mut NameArray) {
    if a.is_null() {
        return;
    }
    (*a).rc -= 1;
    if (*a).rc == 0 {
        let b = Box::from_raw(a);
        for s in &b.names {
            JSStringRelease(*s);
        }
    }
}
pub unsafe extern "C" fn JSPropertyNameArrayGetCount(a: *mut NameArray) -> usize {
    if a.is_null() {
        0
    } else {
        (&(*a).names).len()
    }
}
pub unsafe extern "C" fn JSPropertyNameArrayGetNameAtIndex(a: *mut NameArray, i: usize) -> *mut JsStr {
    if a.is_null() {
        return std::ptr::null_mut();
    }
    (&(*a).names).get(i).copied().unwrap_or(std::ptr::null_mut())
}
pub unsafe extern "C" fn JSPropertyNameAccumulatorAddName(a: *mut NameArray, name: *mut JsStr) {
    if !a.is_null() && !name.is_null() {
        (*a).names.push(JSStringRetain(name));
    }
}

// ----- weak references (kept strongly) -----

pub unsafe extern "C" fn JSWeakCreate(c: *mut Ctx, o: Ref) -> *mut Ref {
    JSValueProtect(c, o);
    Box::into_raw(Box::new(o))
}
pub unsafe extern "C" fn JSWeakRetain(_c: *mut Ctx, w: *mut Ref) {
    let _ = w;
}
pub unsafe extern "C" fn JSWeakRelease(c: *mut Ctx, w: *mut Ref) {
    if !w.is_null() {
        let b = Box::from_raw(w);
        JSValueUnprotect(c, *b);
    }
}
pub unsafe extern "C" fn JSWeakGetObject(w: *mut Ref) -> Ref {
    if w.is_null() {
        0
    } else {
        *w
    }
}

// ----- typed arrays and array buffers -----

fn jsc_to_qjs(t: c_int) -> Option<c_int> {
    Some(match t {
        0 => 1,  // Int8
        1 => 3,  // Int16
        2 => 5,  // Int32
        3 => 2,  // Uint8
        4 => 0,  // Uint8Clamped
        5 => 4,  // Uint16
        6 => 6,  // Uint32
        7 => 9,  // Float32
        8 => 10, // Float64
        11 => 7, // BigInt64
        12 => 8, // BigUint64
        _ => return None,
    })
}

pub unsafe extern "C" fn JSValueGetTypedArrayType(c: *mut Ctx, v: Ref, _exc: *mut Ref) -> c_int {
    let _l = enter(c);
    let x = decode(v);
    if !is_object(x) {
        return 10;
    }
    let mut a = [x];
    let r = helper_call(c, c"ta", &mut a);
    if is_exception(r) {
        take_exception(c, std::ptr::null_mut());
        return 10;
    }
    float_of(r) as c_int
}

pub unsafe extern "C" fn JSObjectMakeTypedArray(c: *mut Ctx, t: c_int, len: usize, exc: *mut Ref) -> Ref {
    let _l = enter(c);
    if t == 9 {
        let mut buf = vec![0u8; len];
        let v = JS_NewArrayBufferCopy((*c).q, buf.as_mut_ptr(), len);
        return match ok(c, v, exc) {
            Some(v) => grp(c).r(v),
            None => 0,
        };
    }
    let Some(k) = jsc_to_qjs(t) else { return 0 };
    let mut arg = [float64(len as f64)];
    let v = JS_NewTypedArray((*c).q, 1, arg.as_mut_ptr(), k);
    match ok(c, v, exc) {
        Some(v) => grp(c).r(v),
        None => 0,
    }
}

type BytesDeallocator = Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>;

struct Dealloc {
    f: unsafe extern "C" fn(*mut c_void, *mut c_void),
    ctx: *mut c_void,
}
unsafe extern "C" fn free_buffer(_rt: *mut JSRuntime, opaque: *mut c_void, ptr: *mut c_void) {
    let d = Box::from_raw(opaque as *mut Dealloc);
    (d.f)(ptr, d.ctx);
}
unsafe extern "C" fn free_nothing(_rt: *mut JSRuntime, _opaque: *mut c_void, _ptr: *mut c_void) {}

unsafe fn array_buffer_nocopy(c: *mut Ctx, bytes: *mut c_void, len: usize, dealloc: BytesDeallocator, dctx: *mut c_void) -> JSValue {
    match dealloc {
        Some(f) => {
            let d = Box::into_raw(Box::new(Dealloc { f, ctx: dctx }));
            JS_NewArrayBuffer((*c).q, bytes as *mut u8, len, Some(free_buffer), d as *mut c_void, 0)
        }
        None => JS_NewArrayBuffer((*c).q, bytes as *mut u8, len, Some(free_nothing), std::ptr::null_mut(), 0),
    }
}

pub unsafe extern "C" fn JSObjectMakeTypedArrayWithBytesNoCopy(
    c: *mut Ctx,
    t: c_int,
    bytes: *mut c_void,
    len: usize,
    dealloc: BytesDeallocator,
    dctx: *mut c_void,
    exc: *mut Ref,
) -> Ref {
    let _l = enter(c);
    let buf = array_buffer_nocopy(c, bytes, len, dealloc, dctx);
    let Some(buf) = ok(c, buf, exc) else { return 0 };
    let r = typed_over(c, t, buf, 0, None, exc);
    free((*c).q, buf);
    r
}

unsafe fn typed_over(c: *mut Ctx, t: c_int, buf: JSValue, off: usize, len: Option<usize>, exc: *mut Ref) -> Ref {
    let Some(k) = jsc_to_qjs(t) else { return 0 };
    let mut a = vec![buf, float64(off as f64)];
    if let Some(l) = len {
        a.push(float64(l as f64));
    }
    let v = JS_NewTypedArray((*c).q, a.len() as c_int, a.as_mut_ptr(), k);
    match ok(c, v, exc) {
        Some(v) => grp(c).r(v),
        None => 0,
    }
}

pub unsafe extern "C" fn JSObjectMakeTypedArrayWithArrayBuffer(c: *mut Ctx, t: c_int, buffer: Ref, exc: *mut Ref) -> Ref {
    let _l = enter(c);
    typed_over(c, t, decode(buffer), 0, None, exc)
}
pub unsafe extern "C" fn JSObjectMakeTypedArrayWithArrayBufferAndOffset(c: *mut Ctx, t: c_int, buffer: Ref, off: usize, len: usize, exc: *mut Ref) -> Ref {
    let _l = enter(c);
    typed_over(c, t, decode(buffer), off, Some(len), exc)
}

pub unsafe extern "C" fn JSObjectMakeArrayBufferWithBytesNoCopy(
    c: *mut Ctx,
    bytes: *mut c_void,
    len: usize,
    dealloc: BytesDeallocator,
    dctx: *mut c_void,
    exc: *mut Ref,
) -> Ref {
    let _l = enter(c);
    let v = array_buffer_nocopy(c, bytes, len, dealloc, dctx);
    match ok(c, v, exc) {
        Some(v) => grp(c).r(v),
        None => 0,
    }
}

struct TaInfo {
    base: *mut u8,
    offset: usize,
    byte_len: usize,
    bpe: usize,
    buffer: JSValue,
}
unsafe fn ta_info(c: *mut Ctx, o: Ref, exc: *mut Ref) -> Option<TaInfo> {
    let q = (*c).q;
    let (mut off, mut len, mut bpe) = (0usize, 0usize, 0usize);
    let buf = JS_GetTypedArrayBuffer(q, decode(o), &mut off, &mut len, &mut bpe);
    let buf = ok(c, buf, exc)?;
    let mut size = 0usize;
    let base = JS_GetArrayBuffer(q, &mut size, buf);
    if base.is_null() {
        free(q, buf);
        take_exception(c, std::ptr::null_mut());
        return None;
    }
    Some(TaInfo { base, offset: off, byte_len: len, bpe, buffer: buf })
}
pub unsafe extern "C" fn JSObjectGetTypedArrayBytesPtr(c: *mut Ctx, o: Ref, exc: *mut Ref) -> *mut c_void {
    let _l = enter(c);
    match ta_info(c, o, exc) {
        Some(i) => {
            let p = i.base.add(i.offset) as *mut c_void;
            grp(c).r(i.buffer);
            p
        }
        None => std::ptr::null_mut(),
    }
}
pub unsafe extern "C" fn JSObjectGetTypedArrayLength(c: *mut Ctx, o: Ref, exc: *mut Ref) -> usize {
    let _l = enter(c);
    match ta_info(c, o, exc) {
        Some(i) => {
            let n = i.byte_len / i.bpe.max(1);
            grp(c).r(i.buffer);
            n
        }
        None => 0,
    }
}
pub unsafe extern "C" fn JSObjectGetTypedArrayByteLength(c: *mut Ctx, o: Ref, exc: *mut Ref) -> usize {
    let _l = enter(c);
    match ta_info(c, o, exc) {
        Some(i) => {
            grp(c).r(i.buffer);
            i.byte_len
        }
        None => 0,
    }
}
pub unsafe extern "C" fn JSObjectGetTypedArrayByteOffset(c: *mut Ctx, o: Ref, exc: *mut Ref) -> usize {
    let _l = enter(c);
    match ta_info(c, o, exc) {
        Some(i) => {
            grp(c).r(i.buffer);
            i.offset
        }
        None => 0,
    }
}
pub unsafe extern "C" fn JSObjectGetTypedArrayBuffer(c: *mut Ctx, o: Ref, exc: *mut Ref) -> Ref {
    let _l = enter(c);
    match ta_info(c, o, exc) {
        Some(i) => grp(c).r(i.buffer),
        None => 0,
    }
}
pub unsafe extern "C" fn JSObjectGetArrayBufferBytesPtr(c: *mut Ctx, o: Ref, _exc: *mut Ref) -> *mut c_void {
    let _l = enter(c);
    let mut size = 0usize;
    let p = JS_GetArrayBuffer((*c).q, &mut size, decode(o));
    if p.is_null() {
        take_exception(c, std::ptr::null_mut());
    }
    p as *mut c_void
}
pub unsafe extern "C" fn JSObjectGetArrayBufferByteLength(c: *mut Ctx, o: Ref, _exc: *mut Ref) -> usize {
    let _l = enter(c);
    let mut size = 0usize;
    let p = JS_GetArrayBuffer((*c).q, &mut size, decode(o));
    if p.is_null() {
        take_exception(c, std::ptr::null_mut());
        return 0;
    }
    size
}

table!(
    resolve_objects,
    JSClassCreate, JSClassRetain, JSClassRelease, JSObjectMake, JSObjectMakeFunctionWithCallback,
    JSObjectMakeConstructor, JSObjectMakeFunction, JSObjectMakeArray, JSObjectMakeDate, JSObjectMakeError,
    JSObjectMakeRegExp, JSObjectMakeDeferredPromise, JSObjectGetPrototype, JSObjectSetPrototype,
    JSObjectHasProperty, JSObjectGetProperty, JSObjectSetProperty, JSObjectDeleteProperty,
    JSObjectHasPropertyForKey, JSObjectGetPropertyForKey, JSObjectSetPropertyForKey, JSObjectDeletePropertyForKey,
    JSObjectGetPropertyAtIndex, JSObjectSetPropertyAtIndex, JSObjectGetPrivate, JSObjectSetPrivate,
    JSObjectIsFunction, JSObjectIsConstructor, JSObjectCallAsFunction, JSObjectCallAsConstructor,
    JSValueIsObjectOfClass, JSObjectCopyPropertyNames, JSPropertyNameArrayRetain, JSPropertyNameArrayRelease,
    JSPropertyNameArrayGetCount, JSPropertyNameArrayGetNameAtIndex, JSPropertyNameAccumulatorAddName,
    JSWeakCreate, JSWeakRetain, JSWeakRelease, JSWeakGetObject,
    JSValueGetTypedArrayType, JSObjectMakeTypedArray, JSObjectMakeTypedArrayWithBytesNoCopy,
    JSObjectMakeTypedArrayWithArrayBuffer, JSObjectMakeTypedArrayWithArrayBufferAndOffset,
    JSObjectMakeArrayBufferWithBytesNoCopy, JSObjectGetTypedArrayBytesPtr, JSObjectGetTypedArrayLength,
    JSObjectGetTypedArrayByteLength, JSObjectGetTypedArrayByteOffset, JSObjectGetTypedArrayBuffer,
    JSObjectGetArrayBufferBytesPtr, JSObjectGetArrayBufferByteLength,
);

pub fn resolve(name: &str) -> Option<u64> {
    resolve_objects(name)
}

// ----- used by objc.rs -----

pub unsafe fn private_of(v: JSValue) -> *mut c_void {
    match obj_data(v) {
        Some(d) => d.private,
        None => std::ptr::null_mut(),
    }
}

pub unsafe fn instance_of(v: JSValue, cls: *mut Class) -> bool {
    match obj_data(v) {
        Some(d) => chain(d.class).contains(&cls),
        None => false,
    }
}
