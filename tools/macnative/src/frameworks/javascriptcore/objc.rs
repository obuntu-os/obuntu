//! Objective-C `JSContext`, `JSValue`, `JSVirtualMachine`, `JSManagedValue` on top of the C API.
//!
//! Conversions follow Apple's table: undefined->nil, null->NSNull, boolean/number->NSNumber,
//! string->NSString, Array->NSArray, Date->NSDate, other objects->NSDictionary; the other way
//! round blocks become JavaScript functions (arguments converted by the block's type signature)
//! and any other Objective-C object becomes an opaque wrapper object. `JSExport` method export
//! is not implemented yet.

use super::object::{self, ClassDefC};
use super::qjs::*;
use super::*;
use crate::frameworks::corefoundation::cf::{self, bridge};
use crate::frameworks::objc as rt;
use std::sync::{LazyLock, Mutex};

struct CtxRec {
    ctx: *mut Ctx,
    exception: Ref,
    handler: u64,
}
struct ValRec {
    jsctx: u64,
    r: Ref,
}
unsafe impl Send for CtxRec {}
unsafe impl Send for ValRec {}

#[derive(Default)]
struct State {
    ctxs: HashMap<u64, CtxRec>,
    by_ctx: HashMap<usize, u64>,
    vals: HashMap<u64, ValRec>,
    vms: HashMap<u64, usize>,
}
static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State::default()));
fn st() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

thread_local! {
    static CURRENT: std::cell::RefCell<Vec<(u64, u64, u64, u64)>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn cls(name: &str) -> u64 {
    rt::class_by_name(name)
}
unsafe fn send(recv: u64, sel: &str, args: &[u64]) -> u64 {
    rt::msg_send(recv, sel, args)
}
fn auto(obj: u64) -> u64 {
    if obj == 0 {
        0
    } else {
        rt::push_autorelease(obj)
    }
}
fn ns_string(s: &str) -> u64 {
    auto(bridge::str_new(s, false) as u64)
}
fn text(obj: u64) -> String {
    if obj == 0 {
        return String::new();
    }
    bridge::str_text(obj as _).unwrap_or_else(|| unsafe {
        let d = send(obj, "description", &[]);
        bridge::str_text(d as _).unwrap_or_default()
    })
}
unsafe fn kind_of(obj: u64, class: &str) -> bool {
    let c = cls(class);
    obj != 0 && c != 0 && send(obj, "isKindOfClass:", &[c]) & 0xFF != 0
}

// ----- JSContext / JSValue object plumbing -----

unsafe fn ctx_of(jsctx: u64) -> *mut Ctx {
    st().ctxs.get(&jsctx).map(|r| r.ctx).unwrap_or(std::ptr::null_mut())
}

/// The JSContext object for a context (made on first use, kept forever).
unsafe fn context_object(c: *mut Ctx) -> u64 {
    if let Some(&o) = st().by_ctx.get(&(c as usize)) {
        return o;
    }
    let o = rt::alloc_object(cls("JSContext"));
    let mut s = st();
    s.ctxs.insert(o, CtxRec { ctx: c, exception: 0, handler: 0 });
    s.by_ctx.insert(c as usize, o);
    JSGlobalContextRetain(c);
    o
}

unsafe fn new_value(jsctx: u64, r: Ref) -> u64 {
    let c = ctx_of(jsctx);
    if c.is_null() {
        return 0;
    }
    JSValueProtect(c, r);
    let o = rt::alloc_object(cls("JSValue"));
    st().vals.insert(o, ValRec { jsctx, r });
    auto(o)
}

unsafe fn val_of(v: u64) -> Option<(u64, *mut Ctx, Ref)> {
    let (jc, r) = {
        let s = st();
        let rec = s.vals.get(&v)?;
        (rec.jsctx, rec.r)
    };
    Some((jc, ctx_of(jc), r))
}

// ----- JavaScript -> Objective-C -----

unsafe fn to_obj(jsctx: u64, c: *mut Ctx, r: Ref, depth: u32) -> u64 {
    let v = decode(r);
    match type_of(v) {
        0 => 0,
        1 => send(cls("NSNull"), "null", &[]),
        2 => auto(bridge::num_bool(v.u & 1 != 0) as u64),
        3 => auto(bridge::num_f64(float_of(v)) as u64),
        4 => {
            let u = string_units(c, v).unwrap_or_default();
            ns_string(&String::from_utf16_lossy(&u))
        }
        7 => {
            let mut e: Ref = 0;
            let s = JSValueToStringCopy(c, r, &mut e);
            let t = jstr_string(s);
            JSStringRelease(s);
            ns_string(&t)
        }
        6 => new_value(jsctx, r),
        _ => {
            let p = object::private_of(v);
            if !p.is_null() && is_wrapper(v) {
                return p as u64;
            }
            if depth > 16 {
                return 0;
            }
            if JSValueIsArray(c, r) {
                let n = {
                    let l = JS_GetPropertyStr((*c).q, v, c"length".as_ptr());
                    let n = float_of(l) as u32;
                    free((*c).q, l);
                    n
                };
                let mut items: Vec<u64> = Vec::new();
                for i in 0..n {
                    let mut e: Ref = 0;
                    let el = object::JSObjectGetPropertyAtIndex(c, r, i, &mut e);
                    let o = to_obj(jsctx, c, el, depth + 1);
                    items.push(if o == 0 { send(cls("NSNull"), "null", &[]) } else { o });
                }
                let arr = bridge::arr_new(&items.iter().map(|&x| x as _).collect::<Vec<_>>(), false);
                return auto(arr as u64);
            }
            if JSValueIsDate(c, r) {
                let ms = {
                    let mut a = [v];
                    let t = JS_GetPropertyStr((*c).q, v, c"getTime".as_ptr());
                    let n = JS_Call((*c).q, t, v, 0, a.as_mut_ptr().add(1));
                    free((*c).q, t);
                    let d = float_of(n);
                    free((*c).q, n);
                    d
                };
                return auto(bridge::date_new(ms / 1000.0 - 978_307_200.0) as u64);
            }
            // plain object -> dictionary of its enumerable own properties
            let names = object::JSObjectCopyPropertyNames(c, r);
            let n = object::JSPropertyNameArrayGetCount(names);
            let mut keys: Vec<u64> = Vec::new();
            let mut vals: Vec<u64> = Vec::new();
            for i in 0..n {
                let name = object::JSPropertyNameArrayGetNameAtIndex(names, i);
                let mut e: Ref = 0;
                let pv = object::JSObjectGetProperty(c, r, name, &mut e);
                let o = to_obj(jsctx, c, pv, depth + 1);
                if o == 0 {
                    continue;
                }
                keys.push(ns_string(&jstr_string(name)));
                vals.push(o);
            }
            object::JSPropertyNameArrayRelease(names);
            let d = bridge::dict_from(&keys.iter().map(|&x| x as _).collect::<Vec<_>>(), &vals.iter().map(|&x| x as _).collect::<Vec<_>>(), false);
            auto(d as u64)
        }
    }
}

// ----- Objective-C -> JavaScript -----

static WRAPPER: LazyLock<usize> = LazyLock::new(|| {
    let def = ClassDefC {
        version: 1,
        attributes: 0,
        class_name: c"ObjCWrapper".as_ptr(),
        parent: std::ptr::null_mut(),
        static_values: std::ptr::null(),
        static_functions: std::ptr::null(),
        initialize: None,
        finalize: Some(wrapper_finalize),
        has_property: None,
        get_property: None,
        set_property: None,
        delete_property: None,
        get_property_names: None,
        call_as_function: None,
        call_as_constructor: None,
        has_instance: None,
        convert_to_type: None,
    };
    unsafe { object::JSClassCreate(&def) as usize }
});

unsafe extern "C" fn wrapper_finalize(o: Ref) {
    let p = object::JSObjectGetPrivate(o);
    if !p.is_null() {
        send(p as u64, "release", &[]);
    }
}
unsafe fn is_wrapper(v: JSValue) -> bool {
    object::instance_of(v, *WRAPPER as *mut object::Class)
}

static BLOCK_CLASS: LazyLock<usize> = LazyLock::new(|| {
    let def = ClassDefC {
        version: 1,
        attributes: 0,
        class_name: c"ObjCBlockFunction".as_ptr(),
        parent: std::ptr::null_mut(),
        static_values: std::ptr::null(),
        static_functions: std::ptr::null(),
        initialize: None,
        finalize: Some(block_finalize),
        has_property: None,
        get_property: None,
        set_property: None,
        delete_property: None,
        get_property_names: None,
        call_as_function: Some(block_call),
        call_as_constructor: None,
        has_instance: None,
        convert_to_type: None,
    };
    unsafe { object::JSClassCreate(&def) as usize }
});

unsafe extern "C" fn block_finalize(o: Ref) {
    let p = object::JSObjectGetPrivate(o);
    if !p.is_null() {
        crate::frameworks::blocks::release(p as *mut u8);
    }
}

/// Parsed type signature of a block: (return, args after the block itself).
struct Sig {
    ret: u8,
    args: Vec<(u8, bool)>,
}

unsafe fn block_signature(block: *const u8) -> Option<Sig> {
    let flags = (block.add(8) as *const i32).read_unaligned();
    if flags & (1 << 30) == 0 {
        return None;
    }
    let desc = (block.add(24) as *const *const u8).read_unaligned();
    let off = if flags & (1 << 25) != 0 { 32 } else { 16 };
    let sp = (desc.add(off) as *const *const c_char).read_unaligned();
    if sp.is_null() {
        return None;
    }
    let s = CStr::from_ptr(sp).to_bytes().to_vec();
    let mut i = 0;
    let mut items: Vec<(u8, bool)> = Vec::new();
    while i < s.len() {
        while i < s.len() && matches!(s[i], b'r' | b'n' | b'N' | b'o' | b'O' | b'R' | b'V') {
            i += 1;
        }
        if i >= s.len() {
            break;
        }
        let t = s[i];
        i += 1;
        let mut is_jsvalue = false;
        if t == b'@' && i < s.len() {
            if s[i] == b'?' {
                i += 1;
            } else if s[i] == b'"' {
                let end = s[i + 1..].iter().position(|&b| b == b'"').map(|p| p + i + 1).unwrap_or(s.len());
                is_jsvalue = &s[i + 1..end] == b"JSValue";
                i = (end + 1).min(s.len());
            }
        } else if t == b'^' {
            while i < s.len() && !s[i].is_ascii_digit() && s[i] != b'"' {
                i += 1;
            }
        } else if t == b'{' || t == b'(' {
            let mut depth = 1;
            while i < s.len() && depth > 0 {
                if s[i] == b'{' || s[i] == b'(' {
                    depth += 1;
                } else if s[i] == b'}' || s[i] == b')' {
                    depth -= 1;
                }
                i += 1;
            }
        }
        while i < s.len() && s[i].is_ascii_digit() {
            i += 1;
        }
        items.push((t, is_jsvalue));
    }
    if items.is_empty() {
        return None;
    }
    let ret = items[0].0;
    let args = items.into_iter().skip(2).collect();
    Some(Sig { ret, args })
}

/// Calls a block with the System V x86_64 convention: integer-class arguments in order (up to 5 after
/// the block pointer), floating-point arguments in order (up to 8). `ret` is the return type char.
unsafe fn call_block(block: *mut u8, ints: &[u64], floats: &[f64], ret: u8) -> (u64, f64) {
    let fp = (block.add(16) as *const u64).read_unaligned();
    let fp = crate::rosetta::bridge::ensure_host_callable(fp);
    let i = |k: usize| ints.get(k).copied().unwrap_or(0);
    let d = |k: usize| floats.get(k).copied().unwrap_or(0.0);
    type FnInt = extern "C" fn(*mut u8, u64, u64, u64, u64, u64, f64, f64, f64, f64, f64, f64, f64, f64) -> u64;
    type FnDbl = extern "C" fn(*mut u8, u64, u64, u64, u64, u64, f64, f64, f64, f64, f64, f64, f64, f64) -> f64;
    if ret == b'd' || ret == b'f' {
        let f: FnDbl = std::mem::transmute(fp);
        let r = f(block, i(0), i(1), i(2), i(3), i(4), d(0), d(1), d(2), d(3), d(4), d(5), d(6), d(7));
        let r = if ret == b'f' { f32::from_bits(r.to_bits() as u32) as f64 } else { r };
        return (0, r);
    }
    let f: FnInt = std::mem::transmute(fp);
    (f(block, i(0), i(1), i(2), i(3), i(4), d(0), d(1), d(2), d(3), d(4), d(5), d(6), d(7)), 0.0)
}

/// Block signatures this layer can call (scalars and objects within the register budget).
fn supported(sig: &Sig) -> Result<(), String> {
    let int_like = |t: u8| matches!(t, b'@' | b'#' | b':' | b'B' | b'c' | b'C' | b's' | b'S' | b'i' | b'I' | b'l' | b'L' | b'q' | b'Q' | b'^' | b'*' | b'?');
    if !(sig.ret == b'v' || sig.ret == b'd' || sig.ret == b'f' || int_like(sig.ret)) {
        return Err(format!("unsupported block return type '{}'", sig.ret as char));
    }
    let (mut ni, mut nf) = (0, 0);
    for (t, _) in &sig.args {
        match *t {
            b'd' | b'f' => nf += 1,
            t if int_like(t) => ni += 1,
            t => return Err(format!("unsupported block parameter type '{}'", t as char)),
        }
    }
    if ni > 5 || nf > 8 {
        return Err("block has too many parameters".into());
    }
    Ok(())
}

unsafe extern "C" fn block_call(c: *mut Ctx, func: Ref, this: Ref, argc: usize, argv: *const Ref, exc: *mut Ref) -> Ref {
    let block = object::JSObjectGetPrivate(func) as *mut u8;
    if block.is_null() {
        return 0;
    }
    let jsctx = context_object(c);
    let sig = block_signature(block);
    if let Some(s) = &sig {
        if let Err(msg) = supported(s) {
            let m = jstr_from_str(&msg);
            let mut a = [JSValueMakeString(c, m)];
            JSStringRelease(m);
            if !exc.is_null() {
                *exc = object::JSObjectMakeError(c, 1, a.as_mut_ptr(), std::ptr::null_mut());
            }
            return 0;
        }
    }
    let (ret, params): (u8, Vec<(u8, bool)>) = match &sig {
        Some(s) => (s.ret, s.args.clone()),
        None => (b'@', (0..argc).map(|_| (b'@', false)).collect()),
    };
    let mut ints: Vec<u64> = Vec::new();
    let mut floats: Vec<f64> = Vec::new();
    for (i, (t, is_val)) in params.iter().enumerate() {
        let r = if i < argc { *argv.add(i) } else { SPECIAL_UNDEFINED };
        match *t {
            b'@' => ints.push(if *is_val { new_value(jsctx, r) } else { to_obj(jsctx, c, r, 0) }),
            b'B' | b'c' | b'C' => ints.push(JSValueToBoolean(c, r) as u64),
            b'd' => floats.push(JSValueToNumber(c, r, std::ptr::null_mut())),
            b'f' => floats.push(f64::from_bits((JSValueToNumber(c, r, std::ptr::null_mut()) as f32).to_bits() as u64)),
            b'Q' | b'L' | b'I' | b'S' => ints.push(JSValueToNumber(c, r, std::ptr::null_mut()) as u64),
            _ => ints.push(JSValueToNumber(c, r, std::ptr::null_mut()) as i64 as u64),
        }
    }
    CURRENT.with(|s| s.borrow_mut().push((jsctx, this, func, 0)));
    let pool = rt::pool_push_token();
    let (rv, rd) = call_block(block, &ints, &floats, ret);
    let out = match ret {
        b'v' => 0,
        b'@' => {
            if rv == 0 {
                SPECIAL_UNDEFINED
            } else {
                to_js(jsctx, c, rv)
            }
        }
        b'B' | b'c' | b'C' => JSValueMakeBoolean(c, rv & 0xFF != 0),
        b'd' | b'f' => JSValueMakeNumber(c, rd),
        b's' => JSValueMakeNumber(c, rv as i16 as f64),
        b'i' => JSValueMakeNumber(c, rv as i32 as f64),
        b'l' | b'q' => JSValueMakeNumber(c, rv as i64 as f64),
        b'S' => JSValueMakeNumber(c, rv as u16 as f64),
        b'I' => JSValueMakeNumber(c, rv as u32 as f64),
        _ => JSValueMakeNumber(c, rv as f64),
    };
    rt::pool_pop_token(pool);
    CURRENT.with(|s| {
        s.borrow_mut().pop();
    });
    out
}
const SPECIAL_UNDEFINED: Ref = 3;

unsafe fn to_js(jsctx: u64, c: *mut Ctx, o: u64) -> Ref {
    if o == 0 {
        return SPECIAL_UNDEFINED;
    }
    if let Some((_, _, r)) = val_of(o) {
        return r;
    }
    let isa = *(o as *const u64);
    let block_isas = [
        rt::malloc_block_isa(),
        &crate::frameworks::blocks::NS_GLOBAL as *const u8 as u64,
        &crate::frameworks::blocks::NS_STACK as *const u8 as u64,
        &crate::frameworks::blocks::NS_MALLOC as *const u8 as u64,
    ];
    if block_isas.contains(&isa) {
        let b = crate::frameworks::blocks::copy(o as *const u8);
        return object::JSObjectMake(c, *BLOCK_CLASS as *mut object::Class, b as *mut c_void);
    }
    if kind_of(o, "NSNull") {
        return 2;
    }
    if kind_of(o, "NSString") {
        let s = text(o);
        let js = jstr_from_str(&s);
        let r = JSValueMakeString(c, js);
        JSStringRelease(js);
        return r;
    }
    if kind_of(o, "NSNumber") {
        if cf::type_id(o as _) == cf::TYPE_BOOLEAN as usize {
            return JSValueMakeBoolean(c, bridge::bool_of(o as _));
        }
        return JSValueMakeNumber(c, bridge::num_as_f64(o as _).unwrap_or(0.0));
    }
    if kind_of(o, "NSDate") {
        let ms = (bridge::date_abs(o as _) + 978_307_200.0) * 1000.0;
        let mut a = [JSValueMakeNumber(c, ms)];
        return object::JSObjectMakeDate(c, 1, a.as_mut_ptr(), std::ptr::null_mut());
    }
    if kind_of(o, "NSArray") {
        let items = bridge::arr_values(o as _);
        let refs: Vec<Ref> = items.iter().map(|&i| to_js(jsctx, c, i as u64)).collect();
        return object::JSObjectMakeArray(c, refs.len(), refs.as_ptr(), std::ptr::null_mut());
    }
    if kind_of(o, "NSDictionary") {
        let obj = object::JSObjectMake(c, std::ptr::null_mut(), std::ptr::null_mut());
        for (k, v) in bridge::dict_pairs(o as _) {
            let name = jstr_from_str(&text(k as u64));
            let r = to_js(jsctx, c, v as u64);
            object::JSObjectSetProperty(c, obj, name, r, 0, std::ptr::null_mut());
            JSStringRelease(name);
        }
        return obj;
    }
    // any other object: opaque wrapper that keeps it alive
    send(o, "retain", &[]);
    object::JSObjectMake(c, *WRAPPER as *mut object::Class, o as *mut c_void)
}

// ----- JSContext methods -----

extern "C" fn ctx_init(this: u64, _s: u64) -> u64 {
    unsafe {
        let c = JSGlobalContextCreate(std::ptr::null_mut());
        let mut s = st();
        s.ctxs.insert(this, CtxRec { ctx: c, exception: 0, handler: 0 });
        s.by_ctx.insert(c as usize, this);
        this
    }
}
extern "C" fn ctx_init_vm(this: u64, _s: u64, vm: u64) -> u64 {
    unsafe {
        let g = st().vms.get(&vm).copied().unwrap_or(0) as *mut Group;
        let c = JSGlobalContextCreateInGroup(g, std::ptr::null_mut());
        let mut s = st();
        s.ctxs.insert(this, CtxRec { ctx: c, exception: 0, handler: 0 });
        s.by_ctx.insert(c as usize, this);
        this
    }
}
extern "C" fn ctx_dealloc(this: u64, _s: u64) {
    unsafe {
        let rec = st().ctxs.remove(&this);
        if let Some(r) = rec {
            st().by_ctx.remove(&(r.ctx as usize));
            JSGlobalContextRelease(r.ctx);
        }
        rt::call_super_dealloc(this, ctx_dealloc as *const ());
    }
}

unsafe fn report_exception(jsctx: u64, c: *mut Ctx, exc: Ref) {
    let ev = new_value(jsctx, exc);
    let handler = st().ctxs.get(&jsctx).map(|r| r.handler).unwrap_or(0);
    if handler != 0 {
        let block = handler as *mut u8;
        let pool = rt::pool_push_token();
        call_block(block, &[jsctx, ev], &[], b'v');
        rt::pool_pop_token(pool);
    } else {
        let _ = c;
        send(jsctx, "setException:", &[ev]);
    }
}

unsafe fn eval_in(jsctx: u64, src: u64, url: u64) -> u64 {
    let c = ctx_of(jsctx);
    if c.is_null() {
        return 0;
    }
    let s = jstr_from_str(&text(src));
    let u = if url == 0 { std::ptr::null_mut() } else { jstr_from_str(&text(url)) };
    let mut exc: Ref = 0;
    let r = JSEvaluateScript(c, s, 0, u, 1, &mut exc);
    JSStringRelease(s);
    if !u.is_null() {
        JSStringRelease(u);
    }
    if exc != 0 {
        report_exception(jsctx, c, exc);
        return new_value(jsctx, SPECIAL_UNDEFINED);
    }
    new_value(jsctx, r)
}
extern "C" fn ctx_eval(this: u64, _s: u64, src: u64) -> u64 {
    unsafe { eval_in(this, src, 0) }
}
extern "C" fn ctx_eval_url(this: u64, _s: u64, src: u64, url: u64) -> u64 {
    unsafe { eval_in(this, src, url) }
}
extern "C" fn ctx_global(this: u64, _s: u64) -> u64 {
    unsafe {
        let c = ctx_of(this);
        if c.is_null() {
            return 0;
        }
        new_value(this, JSContextGetGlobalObject(c))
    }
}
extern "C" fn ctx_set_subscript(this: u64, _s: u64, value: u64, key: u64) {
    unsafe {
        let c = ctx_of(this);
        if c.is_null() {
            return;
        }
        let g = JSContextGetGlobalObject(c);
        let name = jstr_from_str(&text(key));
        let r = to_js(this, c, value);
        object::JSObjectSetProperty(c, g, name, r, 0, std::ptr::null_mut());
        JSStringRelease(name);
    }
}
extern "C" fn ctx_get_subscript(this: u64, _s: u64, key: u64) -> u64 {
    unsafe {
        let c = ctx_of(this);
        if c.is_null() {
            return 0;
        }
        let g = JSContextGetGlobalObject(c);
        let name = jstr_from_str(&text(key));
        let mut e: Ref = 0;
        let r = object::JSObjectGetProperty(c, g, name, &mut e);
        JSStringRelease(name);
        new_value(this, r)
    }
}
extern "C" fn ctx_exception(this: u64, _s: u64) -> u64 {
    unsafe {
        let e = st().ctxs.get(&this).map(|r| r.exception).unwrap_or(0);
        if e == 0 {
            0
        } else {
            new_value(this, e)
        }
    }
}
extern "C" fn ctx_set_exception(this: u64, _s: u64, v: u64) {
    unsafe {
        let r = val_of(v).map(|(_, _, r)| r).unwrap_or(0);
        if let Some(rec) = st().ctxs.get_mut(&this) {
            rec.exception = r;
        }
    }
}
extern "C" fn ctx_handler(this: u64, _s: u64) -> u64 {
    st().ctxs.get(&this).map(|r| r.handler).unwrap_or(0)
}
extern "C" fn ctx_set_handler(this: u64, _s: u64, block: u64) {
    let b = if block == 0 { 0 } else { crate::frameworks::blocks::copy(block as *const u8) as u64 };
    if let Some(rec) = st().ctxs.get_mut(&this) {
        rec.handler = b;
    }
}
extern "C" fn ctx_name(this: u64, _s: u64) -> u64 {
    unsafe {
        let c = ctx_of(this);
        if c.is_null() || (*c).name.is_none() {
            return 0;
        }
        ns_string(&jstr_string((*c).name.unwrap()))
    }
}
extern "C" fn ctx_set_name(this: u64, _s: u64, n: u64) {
    unsafe {
        let c = ctx_of(this);
        if c.is_null() {
            return;
        }
        let s = if n == 0 { std::ptr::null_mut() } else { jstr_from_str(&text(n)) };
        JSGlobalContextSetName(c, s);
        if !s.is_null() {
            JSStringRelease(s);
        }
    }
}
extern "C" fn ctx_inspectable(this: u64, _s: u64) -> u64 {
    unsafe { ctx_of(this).as_ref().map(|c| c.inspectable as u64).unwrap_or(0) }
}
extern "C" fn ctx_set_inspectable(this: u64, _s: u64, v: u64) {
    unsafe {
        if let Some(c) = ctx_of(this).as_mut() {
            c.inspectable = v & 0xFF != 0;
        }
    }
}
extern "C" fn ctx_vm(this: u64, _s: u64) -> u64 {
    unsafe {
        let c = ctx_of(this);
        if c.is_null() {
            return 0;
        }
        let g = (*c).group as usize;
        let existing = st().vms.iter().find(|(_, &v)| v == g).map(|(&k, _)| k);
        if let Some(e) = existing {
            return e;
        }
        let vm = rt::alloc_object(cls("JSVirtualMachine"));
        st().vms.insert(vm, g);
        vm
    }
}
extern "C" fn ctx_ref(this: u64, _s: u64) -> u64 {
    unsafe { ctx_of(this) as u64 }
}
extern "C" fn ctx_with_ref(_cls: u64, _s: u64, r: u64) -> u64 {
    unsafe { auto(context_object(r as *mut Ctx)) }
}
extern "C" fn ctx_current(_cls: u64, _s: u64) -> u64 {
    CURRENT.with(|s| s.borrow().last().map(|t| t.0).unwrap_or(0))
}
extern "C" fn ctx_current_this(_cls: u64, _s: u64) -> u64 {
    unsafe {
        let Some((jc, this, _, _)) = CURRENT.with(|s| s.borrow().last().copied()) else { return 0 };
        new_value(jc, this)
    }
}
extern "C" fn ctx_current_callee(_cls: u64, _s: u64) -> u64 {
    unsafe {
        let Some((jc, _, f, _)) = CURRENT.with(|s| s.borrow().last().copied()) else { return 0 };
        new_value(jc, f)
    }
}

// virtual machine
extern "C" fn vm_init(this: u64, _s: u64) -> u64 {
    let grp = JSContextGroupCreate() as usize;
    st().vms.insert(this, grp);
    this
}
extern "C" fn vm_add_ref(_cls: u64, _s: u64, _o: u64, _owner: u64) {}

// ----- JSValue class and instance methods -----

unsafe fn with_val<T>(v: u64, dflt: T, f: impl FnOnce(u64, *mut Ctx, Ref) -> T) -> T {
    match val_of(v) {
        Some((jc, c, r)) if !c.is_null() => f(jc, c, r),
        _ => dflt,
    }
}

extern "C" fn val_with_object(_cls: u64, _s: u64, obj: u64, jsctx: u64) -> u64 {
    unsafe {
        let c = ctx_of(jsctx);
        if c.is_null() {
            return 0;
        }
        let r = to_js(jsctx, c, obj);
        new_value(jsctx, r)
    }
}
extern "C" fn val_with_bool(_cls: u64, _s: u64, b: u64, jsctx: u64) -> u64 {
    unsafe { new_value(jsctx, if b & 0xFF != 0 { 5 } else { 4 }) }
}
extern "C" fn val_with_double(_cls: u64, _s: u64, d: f64, jsctx: u64) -> u64 {
    unsafe {
        let c = ctx_of(jsctx);
        new_value(jsctx, JSValueMakeNumber(c, d))
    }
}
extern "C" fn val_with_int32(_cls: u64, _s: u64, i: u64, jsctx: u64) -> u64 {
    unsafe {
        let c = ctx_of(jsctx);
        new_value(jsctx, JSValueMakeNumber(c, i as i32 as f64))
    }
}
extern "C" fn val_with_uint32(_cls: u64, _s: u64, i: u64, jsctx: u64) -> u64 {
    unsafe {
        let c = ctx_of(jsctx);
        new_value(jsctx, JSValueMakeNumber(c, i as u32 as f64))
    }
}
extern "C" fn val_null(_cls: u64, _s: u64, jsctx: u64) -> u64 {
    unsafe { new_value(jsctx, 2) }
}
extern "C" fn val_undefined(_cls: u64, _s: u64, jsctx: u64) -> u64 {
    unsafe { new_value(jsctx, SPECIAL_UNDEFINED) }
}
extern "C" fn val_new_object(_cls: u64, _s: u64, jsctx: u64) -> u64 {
    unsafe {
        let c = ctx_of(jsctx);
        new_value(jsctx, object::JSObjectMake(c, std::ptr::null_mut(), std::ptr::null_mut()))
    }
}
extern "C" fn val_new_array(_cls: u64, _s: u64, jsctx: u64) -> u64 {
    unsafe {
        let c = ctx_of(jsctx);
        new_value(jsctx, object::JSObjectMakeArray(c, 0, std::ptr::null(), std::ptr::null_mut()))
    }
}
extern "C" fn val_new_error(_cls: u64, _s: u64, msg: u64, jsctx: u64) -> u64 {
    unsafe {
        let c = ctx_of(jsctx);
        let s = jstr_from_str(&text(msg));
        let mut a = [JSValueMakeString(c, s)];
        JSStringRelease(s);
        new_value(jsctx, object::JSObjectMakeError(c, 1, a.as_mut_ptr(), std::ptr::null_mut()))
    }
}
extern "C" fn val_new_regexp(_cls: u64, _s: u64, pat: u64, flags: u64, jsctx: u64) -> u64 {
    unsafe {
        let c = ctx_of(jsctx);
        let p = jstr_from_str(&text(pat));
        let f = jstr_from_str(&text(flags));
        let mut a = [JSValueMakeString(c, p), JSValueMakeString(c, f)];
        JSStringRelease(p);
        JSStringRelease(f);
        new_value(jsctx, object::JSObjectMakeRegExp(c, 2, a.as_mut_ptr(), std::ptr::null_mut()))
    }
}
extern "C" fn val_new_symbol(_cls: u64, _s: u64, desc: u64, jsctx: u64) -> u64 {
    unsafe {
        let c = ctx_of(jsctx);
        let d = jstr_from_str(&text(desc));
        let r = JSValueMakeSymbol(c, d);
        JSStringRelease(d);
        new_value(jsctx, r)
    }
}
extern "C" fn val_with_ref(_cls: u64, _s: u64, r: u64, jsctx: u64) -> u64 {
    unsafe { new_value(jsctx, r) }
}
extern "C" fn val_dealloc(this: u64, _s: u64) {
    unsafe {
        let rec = st().vals.remove(&this);
        if let Some(r) = rec {
            let c = ctx_of(r.jsctx);
            if !c.is_null() {
                JSValueUnprotect(c, r.r);
            }
        }
        rt::call_super_dealloc(this, val_dealloc as *const ());
    }
}
extern "C" fn val_context(this: u64, _s: u64) -> u64 {
    val_of_ctx(this)
}
fn val_of_ctx(v: u64) -> u64 {
    st().vals.get(&v).map(|r| r.jsctx).unwrap_or(0)
}
extern "C" fn val_ref(this: u64, _s: u64) -> u64 {
    st().vals.get(&this).map(|r| r.r).unwrap_or(0)
}
extern "C" fn val_to_object(this: u64, _s: u64) -> u64 {
    unsafe { with_val(this, 0, |jc, c, r| to_obj(jc, c, r, 0)) }
}
extern "C" fn val_to_object_of_class(this: u64, _s: u64, class: u64) -> u64 {
    unsafe {
        let o = val_to_object(this, 0);
        if o != 0 && class != 0 && send(o, "isKindOfClass:", &[class]) & 0xFF != 0 {
            o
        } else {
            0
        }
    }
}
extern "C" fn val_to_bool(this: u64, _s: u64) -> u64 {
    unsafe { with_val(this, 0, |_, c, r| JSValueToBoolean(c, r) as u64) }
}
extern "C" fn val_to_double(this: u64, _s: u64) -> f64 {
    unsafe { with_val(this, f64::NAN, |_, c, r| JSValueToNumber(c, r, std::ptr::null_mut())) }
}
fn to_i32(d: f64) -> i32 {
    if !d.is_finite() {
        return 0;
    }
    let m = d.trunc().rem_euclid(4294967296.0);
    (m as u64 as u32) as i32
}
extern "C" fn val_to_int32(this: u64, _s: u64) -> u64 {
    to_i32(val_to_double(this, 0)) as u32 as u64
}
extern "C" fn val_to_uint32(this: u64, _s: u64) -> u64 {
    to_i32(val_to_double(this, 0)) as u32 as u64
}
extern "C" fn val_to_number(this: u64, _s: u64) -> u64 {
    unsafe {
        with_val(this, 0, |_, c, r| {
            let mut e: Ref = 0;
            let d = JSValueToNumber(c, r, &mut e);
            auto(bridge::num_f64(d) as u64)
        })
    }
}
extern "C" fn val_to_string(this: u64, _s: u64) -> u64 {
    unsafe {
        with_val(this, 0, |_, c, r| {
            let mut e: Ref = 0;
            let s = JSValueToStringCopy(c, r, &mut e);
            if s.is_null() {
                return 0;
            }
            let t = jstr_string(s);
            JSStringRelease(s);
            ns_string(&t)
        })
    }
}
extern "C" fn val_to_date(this: u64, _s: u64) -> u64 {
    unsafe {
        with_val(this, 0, |jc, c, r| {
            if JSValueIsDate(c, r) {
                to_obj(jc, c, r, 0)
            } else {
                0
            }
        })
    }
}
extern "C" fn val_to_array(this: u64, _s: u64) -> u64 {
    unsafe {
        with_val(this, 0, |jc, c, r| {
            if JSValueIsArray(c, r) {
                to_obj(jc, c, r, 0)
            } else {
                0
            }
        })
    }
}
extern "C" fn val_to_dict(this: u64, _s: u64) -> u64 {
    unsafe {
        with_val(this, 0, |jc, c, r| {
            if JSValueIsObject(c, r) && !JSValueIsArray(c, r) {
                to_obj(jc, c, r, 0)
            } else {
                0
            }
        })
    }
}

macro_rules! is_fn {
    ($name:ident, $call:ident) => {
        extern "C" fn $name(this: u64, _s: u64) -> u64 {
            unsafe { with_val(this, 0, |_, c, r| $call(c, r) as u64) }
        }
    };
}
is_fn!(val_is_undefined, JSValueIsUndefined);
is_fn!(val_is_null, JSValueIsNull);
is_fn!(val_is_boolean, JSValueIsBoolean);
is_fn!(val_is_number, JSValueIsNumber);
is_fn!(val_is_string, JSValueIsString);
is_fn!(val_is_object, JSValueIsObject);
is_fn!(val_is_array, JSValueIsArray);
is_fn!(val_is_date, JSValueIsDate);
is_fn!(val_is_symbol, JSValueIsSymbol);

unsafe fn other_ref(o: u64) -> Option<Ref> {
    val_of(o).map(|(_, _, r)| r)
}
extern "C" fn val_is_equal_object(this: u64, _s: u64, other: u64) -> u64 {
    unsafe {
        with_val(this, 0, |jc, c, r| {
            let o = match other_ref(other) {
                Some(o) => o,
                None => to_js(jc, c, other),
            };
            JSValueIsStrictEqual(c, r, o) as u64
        })
    }
}
extern "C" fn val_is_equal_coerce(this: u64, _s: u64, other: u64) -> u64 {
    unsafe {
        with_val(this, 0, |jc, c, r| {
            let o = match other_ref(other) {
                Some(o) => o,
                None => to_js(jc, c, other),
            };
            JSValueIsEqual(c, r, o, std::ptr::null_mut()) as u64
        })
    }
}
extern "C" fn val_is_instance_of(this: u64, _s: u64, other: u64) -> u64 {
    unsafe {
        with_val(this, 0, |jc, c, r| {
            let o = match other_ref(other) {
                Some(o) => o,
                None => to_js(jc, c, other),
            };
            JSValueIsInstanceOfConstructor(c, r, o, std::ptr::null_mut()) as u64
        })
    }
}

unsafe fn key_ref(jc: u64, c: *mut Ctx, key: u64) -> Ref {
    to_js(jc, c, key)
}
extern "C" fn val_value_for_property(this: u64, _s: u64, key: u64) -> u64 {
    unsafe {
        with_val(this, 0, |jc, c, r| {
            let k = key_ref(jc, c, key);
            let mut e: Ref = 0;
            let v = object::JSObjectGetPropertyForKey(c, r, k, &mut e);
            if e != 0 {
                report_exception(jc, c, e);
                return new_value(jc, SPECIAL_UNDEFINED);
            }
            new_value(jc, v)
        })
    }
}
extern "C" fn val_set_value_for_property(this: u64, _s: u64, value: u64, key: u64) {
    unsafe {
        with_val(this, (), |jc, c, r| {
            let k = key_ref(jc, c, key);
            let v = to_js(jc, c, value);
            let mut e: Ref = 0;
            object::JSObjectSetPropertyForKey(c, r, k, v, 0, &mut e);
            if e != 0 {
                report_exception(jc, c, e);
            }
        })
    }
}
extern "C" fn val_delete_property(this: u64, _s: u64, key: u64) -> u64 {
    unsafe {
        with_val(this, 0, |jc, c, r| {
            let k = key_ref(jc, c, key);
            object::JSObjectDeletePropertyForKey(c, r, k, std::ptr::null_mut()) as u64
        })
    }
}
extern "C" fn val_has_property(this: u64, _s: u64, key: u64) -> u64 {
    unsafe {
        with_val(this, 0, |jc, c, r| {
            let k = key_ref(jc, c, key);
            object::JSObjectHasPropertyForKey(c, r, k, std::ptr::null_mut()) as u64
        })
    }
}
extern "C" fn val_define_property(this: u64, _s: u64, key: u64, desc: u64) {
    unsafe {
        with_val(this, (), |jc, c, r| {
            let k = key_ref(jc, c, key);
            let d = to_js(jc, c, desc);
            let mut a = [decode(r), decode(k), decode(d)];
            let res = helper_call(c, c"defprop", &mut a);
            if is_exception(res) {
                take_exception(c, std::ptr::null_mut());
            } else {
                free((*c).q, res);
            }
        })
    }
}
extern "C" fn val_at_index(this: u64, _s: u64, i: u64) -> u64 {
    unsafe {
        with_val(this, 0, |jc, c, r| {
            let mut e: Ref = 0;
            let v = object::JSObjectGetPropertyAtIndex(c, r, i as u32, &mut e);
            new_value(jc, v)
        })
    }
}
extern "C" fn val_set_at_index(this: u64, _s: u64, value: u64, i: u64) {
    unsafe {
        with_val(this, (), |jc, c, r| {
            let v = to_js(jc, c, value);
            object::JSObjectSetPropertyAtIndex(c, r, i as u32, v, std::ptr::null_mut());
        })
    }
}

unsafe fn args_of(jc: u64, c: *mut Ctx, arr: u64) -> Vec<Ref> {
    if arr == 0 {
        return Vec::new();
    }
    bridge::arr_values(arr as _).iter().map(|&a| to_js(jc, c, a as u64)).collect()
}
unsafe fn finish_call(jc: u64, c: *mut Ctx, r: Ref, e: Ref) -> u64 {
    if e != 0 {
        report_exception(jc, c, e);
        return new_value(jc, SPECIAL_UNDEFINED);
    }
    new_value(jc, if r == 0 { SPECIAL_UNDEFINED } else { r })
}
extern "C" fn val_call(this: u64, _s: u64, args: u64) -> u64 {
    unsafe {
        with_val(this, 0, |jc, c, r| {
            let a = args_of(jc, c, args);
            let mut e: Ref = 0;
            let out = object::JSObjectCallAsFunction(c, r, 0, a.len(), a.as_ptr(), &mut e);
            finish_call(jc, c, out, e)
        })
    }
}
extern "C" fn val_construct(this: u64, _s: u64, args: u64) -> u64 {
    unsafe {
        with_val(this, 0, |jc, c, r| {
            let a = args_of(jc, c, args);
            let mut e: Ref = 0;
            let out = object::JSObjectCallAsConstructor(c, r, a.len(), a.as_ptr(), &mut e);
            finish_call(jc, c, out, e)
        })
    }
}
extern "C" fn val_invoke(this: u64, _s: u64, method: u64, args: u64) -> u64 {
    unsafe {
        with_val(this, 0, |jc, c, r| {
            let name = jstr_from_str(&text(method));
            let mut e: Ref = 0;
            let f = object::JSObjectGetProperty(c, r, name, &mut e);
            JSStringRelease(name);
            if e != 0 {
                return finish_call(jc, c, 0, e);
            }
            let a = args_of(jc, c, args);
            let out = object::JSObjectCallAsFunction(c, f, r, a.len(), a.as_ptr(), &mut e);
            finish_call(jc, c, out, e)
        })
    }
}
extern "C" fn val_description(this: u64, _s: u64) -> u64 {
    val_to_string(this, 0)
}

// JSManagedValue: a strong wrapper
extern "C" fn mv_with_value(_cls: u64, _s: u64, v: u64) -> u64 {
    unsafe {
        let o = rt::alloc_object(cls("JSManagedValue"));
        send(v, "retain", &[]);
        MANAGED.lock().unwrap_or_else(|e| e.into_inner()).insert(o, v);
        auto(o)
    }
}
extern "C" fn mv_with_value_owner(_cls: u64, _s: u64, v: u64, _owner: u64) -> u64 {
    mv_with_value(0, 0, v)
}
extern "C" fn mv_value(this: u64, _s: u64) -> u64 {
    MANAGED.lock().unwrap_or_else(|e| e.into_inner()).get(&this).copied().unwrap_or(0)
}
static MANAGED: LazyLock<Mutex<HashMap<u64, u64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn constant_cell(name: &str) -> u64 {
    static CELLS: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
    let mut g = CELLS.lock().unwrap_or_else(|e| e.into_inner());
    *g.entry(name.to_string()).or_insert_with(|| {
        let s = bridge::str_immortal(name) as u64;
        Box::into_raw(Box::new(s)) as u64
    })
}

pub fn resolve(name: &str) -> Option<u64> {
    for (sym, text) in [
        ("_JSPropertyDescriptorWritableKey", "writable"),
        ("_JSPropertyDescriptorEnumerableKey", "enumerable"),
        ("_JSPropertyDescriptorConfigurableKey", "configurable"),
        ("_JSPropertyDescriptorValueKey", "value"),
        ("_JSPropertyDescriptorGetKey", "get"),
        ("_JSPropertyDescriptorSetKey", "set"),
    ] {
        if name == sym {
            return Some(constant_cell(text));
        }
    }
    None
}

pub fn register() {
    macro_rules! meth {
        ($c:expr, $sel:expr, $f:expr, $ty:expr) => {
            rt::add_method($c, $sel, $f as usize as u64, $ty, false);
        };
    }
    macro_rules! cmeth {
        ($c:expr, $sel:expr, $f:expr, $ty:expr) => {
            rt::add_method($c, $sel, $f as usize as u64, $ty, true);
        };
    }
    let vm = rt::define_class("JSVirtualMachine", 0, 0);
    meth!(vm, "init", vm_init, "@@:");
    cmeth!(vm, "addManagedReference:withOwner:", vm_add_ref, "v@:@@");
    cmeth!(vm, "removeManagedReference:withOwner:", vm_add_ref, "v@:@@");

    let c = rt::define_class("JSContext", 0, 0);
    meth!(c, "init", ctx_init, "@@:");
    meth!(c, "initWithVirtualMachine:", ctx_init_vm, "@@:@");
    meth!(c, "dealloc", ctx_dealloc, "v@:");
    meth!(c, "evaluateScript:", ctx_eval, "@@:@");
    meth!(c, "evaluateScript:withSourceURL:", ctx_eval_url, "@@:@@");
    meth!(c, "globalObject", ctx_global, "@@:");
    meth!(c, "setObject:forKeyedSubscript:", ctx_set_subscript, "v@:@@");
    meth!(c, "objectForKeyedSubscript:", ctx_get_subscript, "@@:@");
    meth!(c, "exception", ctx_exception, "@@:");
    meth!(c, "setException:", ctx_set_exception, "v@:@");
    meth!(c, "exceptionHandler", ctx_handler, "@?@:");
    meth!(c, "setExceptionHandler:", ctx_set_handler, "v@:@?");
    meth!(c, "name", ctx_name, "@@:");
    meth!(c, "setName:", ctx_set_name, "v@:@");
    meth!(c, "isInspectable", ctx_inspectable, "B@:");
    meth!(c, "setInspectable:", ctx_set_inspectable, "v@:B");
    meth!(c, "virtualMachine", ctx_vm, "@@:");
    meth!(c, "JSGlobalContextRef", ctx_ref, "^v@:");
    cmeth!(c, "contextWithJSGlobalContextRef:", ctx_with_ref, "@@:^v");
    cmeth!(c, "currentContext", ctx_current, "@@:");
    cmeth!(c, "currentThis", ctx_current_this, "@@:");
    cmeth!(c, "currentCallee", ctx_current_callee, "@@:");

    let v = rt::define_class("JSValue", 0, 0);
    cmeth!(v, "valueWithObject:inContext:", val_with_object, "@@:@@");
    cmeth!(v, "valueWithBool:inContext:", val_with_bool, "@@:B@");
    cmeth!(v, "valueWithDouble:inContext:", val_with_double, "@@:d@");
    cmeth!(v, "valueWithInt32:inContext:", val_with_int32, "@@:i@");
    cmeth!(v, "valueWithUInt32:inContext:", val_with_uint32, "@@:I@");
    cmeth!(v, "valueWithNullInContext:", val_null, "@@:@");
    cmeth!(v, "valueWithUndefinedInContext:", val_undefined, "@@:@");
    cmeth!(v, "valueWithNewObjectInContext:", val_new_object, "@@:@");
    cmeth!(v, "valueWithNewArrayInContext:", val_new_array, "@@:@");
    cmeth!(v, "valueWithNewErrorFromMessage:inContext:", val_new_error, "@@:@@");
    cmeth!(v, "valueWithNewRegularExpressionFromPattern:flags:inContext:", val_new_regexp, "@@:@@@");
    cmeth!(v, "valueWithNewSymbolFromDescription:inContext:", val_new_symbol, "@@:@@");
    cmeth!(v, "valueWithJSValueRef:inContext:", val_with_ref, "@@:^v@");
    meth!(v, "dealloc", val_dealloc, "v@:");
    meth!(v, "context", val_context, "@@:");
    meth!(v, "JSValueRef", val_ref, "^v@:");
    meth!(v, "toObject", val_to_object, "@@:");
    meth!(v, "toObjectOfClass:", val_to_object_of_class, "@@:#");
    meth!(v, "toBool", val_to_bool, "B@:");
    meth!(v, "toDouble", val_to_double, "d@:");
    meth!(v, "toInt32", val_to_int32, "i@:");
    meth!(v, "toUInt32", val_to_uint32, "I@:");
    meth!(v, "toNumber", val_to_number, "@@:");
    meth!(v, "toString", val_to_string, "@@:");
    meth!(v, "toDate", val_to_date, "@@:");
    meth!(v, "toArray", val_to_array, "@@:");
    meth!(v, "toDictionary", val_to_dict, "@@:");
    meth!(v, "isUndefined", val_is_undefined, "B@:");
    meth!(v, "isNull", val_is_null, "B@:");
    meth!(v, "isBoolean", val_is_boolean, "B@:");
    meth!(v, "isNumber", val_is_number, "B@:");
    meth!(v, "isString", val_is_string, "B@:");
    meth!(v, "isObject", val_is_object, "B@:");
    meth!(v, "isArray", val_is_array, "B@:");
    meth!(v, "isDate", val_is_date, "B@:");
    meth!(v, "isSymbol", val_is_symbol, "B@:");
    meth!(v, "isEqualToObject:", val_is_equal_object, "B@:@");
    meth!(v, "isEqualWithTypeCoercionToObject:", val_is_equal_coerce, "B@:@");
    meth!(v, "isInstanceOf:", val_is_instance_of, "B@:@");
    meth!(v, "valueForProperty:", val_value_for_property, "@@:@");
    meth!(v, "setValue:forProperty:", val_set_value_for_property, "v@:@@");
    meth!(v, "deleteProperty:", val_delete_property, "B@:@");
    meth!(v, "hasProperty:", val_has_property, "B@:@");
    meth!(v, "defineProperty:descriptor:", val_define_property, "v@:@@");
    meth!(v, "valueAtIndex:", val_at_index, "@@:Q");
    meth!(v, "setValue:atIndex:", val_set_at_index, "v@:@Q");
    meth!(v, "objectForKeyedSubscript:", val_value_for_property, "@@:@");
    meth!(v, "setObject:forKeyedSubscript:", val_set_value_for_property, "v@:@@");
    meth!(v, "objectAtIndexedSubscript:", val_at_index, "@@:Q");
    meth!(v, "setObject:atIndexedSubscript:", val_set_at_index, "v@:@Q");
    meth!(v, "callWithArguments:", val_call, "@@:@");
    meth!(v, "constructWithArguments:", val_construct, "@@:@");
    meth!(v, "invokeMethod:withArguments:", val_invoke, "@@:@@");
    meth!(v, "description", val_description, "@@:");

    let mv = rt::define_class("JSManagedValue", 0, 0);
    cmeth!(mv, "managedValueWithValue:", mv_with_value, "@@:@");
    cmeth!(mv, "managedValueWithValue:andOwner:", mv_with_value_owner, "@@:@@");
    meth!(mv, "value", mv_value, "@@:");
}
