//! JavaScriptCore on QuickJS (Ubuntu package libquickjs, linked statically).
//!
//! The C API (`JSContextRef`, `JSValueRef`, `JSObjectRef`, `JSStringRef`, `JSClassRef` ...)
//! sits in `mod.rs` (groups, contexts, strings, values) and `object.rs` (classes, objects,
//! properties, typed arrays); the Objective-C `JSContext` / `JSValue` classes sit in `objc.rs`.
//!
//! Values: QuickJS values are reference counted, JavaScriptCore's are garbage collected, so a
//! `JSValueRef` is either an immediate (int32, double, null, undefined, booleans are encoded in the
//! word) or a pointer to a `Cell` that the context group owns (one counted reference per distinct
//! heap value). Cells live until the group dies, except that a very large arena sheds its oldest
//! unprotected cells when the thread enters the API with nothing on its stack (`JSValueProtect`
//! keeps a cell). One thread at a time per group (re-entrant lock), microtasks run when the
//! outermost API call returns.
//!
//! QuickJS is a plain interpreter, so no JIT and no W^X concerns; ES2023.

#![allow(non_snake_case, clippy::missing_safety_doc)]

macro_rules! table {
    ($name:ident, $($f:ident),* $(,)?) => {
        fn $name(name: &str) -> Option<u64> {
            $( if name == concat!("_", stringify!($f)) { return Some($f as usize as u64); } )*
            None
        }
    };
}


pub mod qjs;
mod object;
mod objc;

use qjs::*;
use std::cell::Cell as StdCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::atomic::{AtomicU64, Ordering};

pub type Ref = u64;

const SPECIAL_NULL: u64 = 2;
const SPECIAL_UNDEF: u64 = 3;
const SPECIAL_FALSE: u64 = 4;
const SPECIAL_TRUE: u64 = 5;
const INT_TAG: u64 = 0xFFFE;
const DOUBLE_OFFSET: u64 = 1 << 49;
/// Arena size beyond which the oldest cells are released (see module doc).
const ARENA_LIMIT: usize = 2_000_000;

pub struct Cell {
    pub v: JSValue,
}

pub struct Group {
    pub rt: *mut JSRuntime,
    pub rc: usize,
    pub nctx: usize,
    pub cells: HashMap<u64, *mut Cell>,
    pub order: VecDeque<*mut Cell>,
    pub protect: HashMap<usize, usize>,
    lock_owner: AtomicU64,
    lock_count: StdCell<u32>,
}

pub struct Ctx {
    pub q: *mut JSContext,
    pub group: *mut Group,
    pub rc: usize,
    pub helpers: JSValue,
    pub protos: HashMap<usize, JSValue>,
    pub name: Option<*mut JsStr>,
    pub inspectable: bool,
}

pub struct JsStr {
    pub rc: StdCell<usize>,
    pub v: Vec<u16>,
}

// ----- helpers -----

pub fn thread_id() -> u64 {
    thread_local!(static T: u8 = const { 0 });
    T.with(|t| t as *const u8 as u64)
}

pub unsafe fn grp(c: *mut Ctx) -> &'static mut Group {
    &mut *(*c).group
}
pub unsafe fn cx(c: *mut Ctx) -> &'static mut Ctx {
    &mut *c
}

pub struct Guard {
    g: *mut Group,
}

pub unsafe fn enter(c: *mut Ctx) -> Guard {
    enter_group((*c).group)
}

pub unsafe fn enter_group(g: *mut Group) -> Guard {
    let me = thread_id();
    let gr = &mut *g;
    loop {
        if gr.lock_owner.load(Ordering::Acquire) == me {
            gr.lock_count.set(gr.lock_count.get() + 1);
            break;
        }
        if gr.lock_owner.compare_exchange(0, me, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
            gr.lock_count.set(1);
            JS_UpdateStackTop(gr.rt);
            if gr.order.len() > ARENA_LIMIT {
                gr.shed();
            }
            break;
        }
        std::thread::yield_now();
    }
    Guard { g }
}

impl Drop for Guard {
    fn drop(&mut self) {
        unsafe {
            let gr = &mut *self.g;
            if gr.lock_count.get() == 1 {
                gr.run_jobs();
            }
            let n = gr.lock_count.get() - 1;
            gr.lock_count.set(n);
            if n == 0 {
                gr.lock_owner.store(0, Ordering::Release);
            }
        }
    }
}

impl Group {
    fn new() -> *mut Group {
        let rt = unsafe { JS_NewRuntime() };
        unsafe { JS_SetMaxStackSize(rt, 1 << 20) };
        Box::into_raw(Box::new(Group {
            rt,
            rc: 1,
            nctx: 0,
            cells: HashMap::new(),
            order: VecDeque::new(),
            protect: HashMap::new(),
            lock_owner: AtomicU64::new(0),
            lock_count: StdCell::new(0),
        }))
    }

    unsafe fn run_jobs(&mut self) {
        let mut n = 0;
        while JS_IsJobPending(self.rt) != 0 && n < 100_000 {
            let mut c: *mut JSContext = std::ptr::null_mut();
            let r = JS_ExecutePendingJob(self.rt, &mut c);
            if r < 0 && !c.is_null() {
                let e = JS_GetException(c);
                free(c, e);
            }
            if r == 0 {
                break;
            }
            n += 1;
        }
    }

    /// Release the oldest half of the arena (not protected cells).
    unsafe fn shed(&mut self) {
        let n = self.order.len() / 2;
        for _ in 0..n {
            let Some(cell) = self.order.pop_front() else { break };
            if self.protect.contains_key(&(cell as usize)) {
                self.order.push_back(cell);
                continue;
            }
            self.drop_cell(cell);
        }
    }

    unsafe fn drop_cell(&mut self, cell: *mut Cell) {
        let b = Box::from_raw(cell);
        if has_ref(b.v) {
            self.cells.remove(&b.v.u);
            free_rt(self.rt, b.v);
        }
    }

    /// Take ownership of `v` and give back a `JSValueRef`.
    pub unsafe fn r(&mut self, v: JSValue) -> Ref {
        match v.tag {
            TAG_INT => (INT_TAG << 48) | (v.u as u32 as u64),
            TAG_FLOAT64 => {
                let d = f64::from_bits(v.u);
                let bits = if d.is_nan() { 0x7ff8_0000_0000_0000u64 } else { v.u };
                bits.wrapping_add(DOUBLE_OFFSET)
            }
            TAG_NULL => SPECIAL_NULL,
            TAG_UNDEFINED | TAG_UNINITIALIZED | TAG_EXCEPTION => SPECIAL_UNDEF,
            TAG_BOOL => {
                if v.u & 1 != 0 {
                    SPECIAL_TRUE
                } else {
                    SPECIAL_FALSE
                }
            }
            TAG_SHORT_BIG_INT => {
                let cell = Box::into_raw(Box::new(Cell { v }));
                self.order.push_back(cell);
                cell as u64
            }
            _ => {
                if let Some(&c) = self.cells.get(&v.u) {
                    free_rt(self.rt, v);
                    return c as u64;
                }
                let cell = Box::into_raw(Box::new(Cell { v }));
                self.cells.insert(v.u, cell);
                self.order.push_back(cell);
                cell as u64
            }
        }
    }

    /// The value behind a ref (borrowed, not duplicated).
    pub unsafe fn d(&self, r: Ref) -> JSValue {
        decode(r)
    }
}

pub unsafe fn decode(r: Ref) -> JSValue {
    if r == 0 {
        return UNDEFINED;
    }
    let top = r >> 48;
    if top == INT_TAG {
        return int32(r as u32 as i32);
    }
    if top != 0 {
        return JSValue { u: r.wrapping_sub(DOUBLE_OFFSET), tag: TAG_FLOAT64 };
    }
    match r {
        SPECIAL_NULL => NULL,
        SPECIAL_UNDEF => UNDEFINED,
        SPECIAL_FALSE => FALSE,
        SPECIAL_TRUE => TRUE,
        _ => (*(r as *mut Cell)).v,
    }
}

/// Duplicated JS value for a ref (the caller owns the new reference).
pub unsafe fn dupd(r: Ref) -> JSValue {
    dup(decode(r))
}

/// Pull a pending exception out of the context and store it in `exc`.
pub unsafe fn take_exception(c: *mut Ctx, exc: *mut Ref) {
    let e = JS_GetException((*c).q);
    if exc.is_null() {
        free((*c).q, e);
    } else {
        *exc = grp(c).r(e);
    }
}

/// `Some(v)` unless `v` is the exception marker (then fills `exc`).
pub unsafe fn ok(c: *mut Ctx, v: JSValue, exc: *mut Ref) -> Option<JSValue> {
    if is_exception(v) {
        take_exception(c, exc);
        None
    } else {
        Some(v)
    }
}

// ----- strings -----

fn cesu8(v: &[u16]) -> Vec<u8> {
    let mut o = Vec::with_capacity(v.len() * 2);
    for &u in v {
        let c = u as u32;
        if c < 0x80 {
            o.push(c as u8);
        } else if c < 0x800 {
            o.push(0xC0 | (c >> 6) as u8);
            o.push(0x80 | (c & 0x3F) as u8);
        } else {
            o.push(0xE0 | (c >> 12) as u8);
            o.push(0x80 | ((c >> 6) & 0x3F) as u8);
            o.push(0x80 | (c & 0x3F) as u8);
        }
    }
    o
}

fn from_cesu8(b: &[u8]) -> Vec<u16> {
    let mut o = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c < 0x80 {
            o.push(c as u16);
            i += 1;
        } else if c & 0xE0 == 0xC0 && i + 1 < b.len() {
            o.push((((c & 0x1F) as u16) << 6) | (b[i + 1] & 0x3F) as u16);
            i += 2;
        } else if c & 0xF0 == 0xE0 && i + 2 < b.len() {
            o.push((((c & 0x0F) as u16) << 12) | (((b[i + 1] & 0x3F) as u16) << 6) | (b[i + 2] & 0x3F) as u16);
            i += 3;
        } else if c & 0xF8 == 0xF0 && i + 3 < b.len() {
            let cp = (((c & 7) as u32) << 18)
                | (((b[i + 1] & 0x3F) as u32) << 12)
                | (((b[i + 2] & 0x3F) as u32) << 6)
                | (b[i + 3] & 0x3F) as u32;
            let cp = cp - 0x10000;
            o.push(0xD800 + (cp >> 10) as u16);
            o.push(0xDC00 + (cp & 0x3FF) as u16);
            i += 4;
        } else {
            o.push(0xFFFD);
            i += 1;
        }
    }
    o
}

pub fn jstr_new(v: Vec<u16>) -> *mut JsStr {
    Box::into_raw(Box::new(JsStr { rc: StdCell::new(1), v }))
}
pub fn jstr_from_str(s: &str) -> *mut JsStr {
    jstr_new(s.encode_utf16().collect())
}
pub unsafe fn jstr<'a>(s: *const JsStr) -> &'a [u16] {
    if s.is_null() {
        &[]
    } else {
        &(*s).v
    }
}
pub unsafe fn jstr_string(s: *const JsStr) -> String {
    String::from_utf16_lossy(jstr(s))
}

/// A new JS string value from UTF-16 units.
pub unsafe fn js_string(c: *mut Ctx, v: &[u16]) -> JSValue {
    let b = cesu8(v);
    JS_NewStringLen((*c).q, b.as_ptr() as *const c_char, b.len())
}

/// UTF-16 units of a JS string value (borrowed value, e.g. an atom string).
pub unsafe fn string_units(c: *mut Ctx, v: JSValue) -> Option<Vec<u16>> {
    let mut len = 0usize;
    let p = JS_ToCStringLen2((*c).q, &mut len, v, 1);
    if p.is_null() {
        return None;
    }
    let out = from_cesu8(std::slice::from_raw_parts(p as *const u8, len));
    JS_FreeCString((*c).q, p);
    Some(out)
}

/// `JS_ToString` then UTF-16; clears an exception from a failing conversion into `exc`.
pub unsafe fn to_units(c: *mut Ctx, v: JSValue, exc: *mut Ref) -> Option<Vec<u16>> {
    let s = JS_ToString((*c).q, v);
    let s = ok(c, s, exc)?;
    let u = string_units(c, s);
    free((*c).q, s);
    u
}

pub unsafe fn atom_for(c: *mut Ctx, name: *const JsStr) -> JSAtom {
    let b = cesu8(jstr(name));
    JS_NewAtomLen((*c).q, b.as_ptr() as *const c_char, b.len())
}

const HELPERS_SRC: &str = r#"({
 eq:(a,b)=>a==b,
 kind:(v)=>Object.prototype.toString.call(v),
 obj:(v)=>Object(v),
 sym:(d)=>d===undefined?Symbol():Symbol(d),
 err:(m)=>m===undefined?new Error():new Error(m),
 date:(...a)=>new Date(...a),
 regexp:(...a)=>new RegExp(...a),
 fn:(name,params,body)=>new Function(...params,body),
 ta:(v)=>{
   const names=['Int8Array','Int16Array','Int32Array','Uint8Array','Uint8ClampedArray','Uint16Array','Uint32Array','Float32Array','Float64Array','ArrayBuffer','','BigInt64Array','BigUint64Array'];
   if(v===null||typeof v!=='object')return 10;
   const TA=Object.getPrototypeOf(Uint8Array.prototype);
   const g=Object.getOwnPropertyDescriptor(TA,Symbol.toStringTag).get;
   const n=g.call(v);
   if(n!==undefined){const i=names.indexOf(n);return i<0?10:i;}
   return (v instanceof ArrayBuffer)?9:10;
 },
 keys:(o)=>{const r=[];const seen=new Set();for(let p=o;p!==null&&p!==undefined;p=Object.getPrototypeOf(p)){for(const k of Object.keys(p)){if(!seen.has(k)){seen.add(k);r.push(k);}}}return r;},
 isbig:(v)=>typeof v==='bigint',
 big:(s)=>BigInt(s),
 cmp:(a,b)=>a<b?-1:(a>b?1:(a==b?0:2)),
 defprop:(o,k,d)=>Object.defineProperty(o,k,d),
})"#;

/// Cached bag of small helper functions written in JS (loose equality, Date checks ...).
pub unsafe fn helpers(c: *mut Ctx) -> JSValue {
    let cc = cx(c);
    if cc.helpers.tag == TAG_OBJECT {
        return cc.helpers;
    }
    let mut src = HELPERS_SRC.as_bytes().to_vec();
    let n = src.len();
    src.push(0);
    let v = JS_Eval(cc.q, src.as_ptr() as *const c_char, n, c"<obuntu-jsc>".as_ptr(), EVAL_GLOBAL);
    if is_exception(v) {
        let e = JS_GetException(cc.q);
        if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
            eprintln!("obuntu-mac: JavaScriptCore helper script failed: {:?}", string_units(c, e).map(|u| String::from_utf16_lossy(&u)));
        }
        free(cc.q, e);
        return UNDEFINED;
    }
    cc.helpers = v;
    v
}

pub unsafe fn helper_call(c: *mut Ctx, name: &CStr, args: &mut [JSValue]) -> JSValue {
    let h = helpers(c);
    let f = JS_GetPropertyStr((*c).q, h, name.as_ptr());
    let r = JS_Call((*c).q, f, UNDEFINED, args.len() as c_int, args.as_mut_ptr());
    free((*c).q, f);
    r
}

// ----- context groups and contexts -----

pub extern "C" fn JSContextGroupCreate() -> *mut Group {
    Group::new()
}
pub unsafe extern "C" fn JSContextGroupRetain(g: *mut Group) -> *mut Group {
    if !g.is_null() {
        let _l = enter_group(g);
        (*g).rc += 1;
    }
    g
}
pub unsafe extern "C" fn JSContextGroupRelease(g: *mut Group) {
    if g.is_null() {
        return;
    }
    (*g).rc = (*g).rc.saturating_sub(1);
    maybe_free_group(g);
}

/// QuickJS asserts the runtime is empty when freed; contexts are freed first and every cell
/// is released, so this is normally clean. If anything is still alive the runtime is leaked
/// instead of aborting the app.
unsafe fn maybe_free_group(g: *mut Group) {
    let gr = &mut *g;
    if gr.rc != 0 || gr.nctx != 0 {
        return;
    }
    while let Some(c) = gr.order.pop_front() {
        gr.drop_cell(c);
    }
    JS_RunGC(gr.rt);
    // The runtime itself is intentionally leaked (see doc comment): JS_FreeRuntime aborts on any
    // leftover object. The Group box stays too so stale refs never touch freed memory.
}

pub unsafe fn new_context(g: *mut Group) -> *mut Ctx {
    let _l = enter_group(g);
    let q = JS_NewContext((*g).rt);
    let c = Box::into_raw(Box::new(Ctx {
        q,
        group: g,
        rc: 1,
        helpers: UNDEFINED,
        protos: HashMap::new(),
        name: None,
        inspectable: false,
    }));
    JS_SetContextOpaque(q, c as *mut c_void);
    (*g).nctx += 1;
    (*g).rc += 1;
    c
}

/// A custom global object class (`globalObjectClass`) cannot be honoured: the QuickJS global object has
/// a fixed class. Such a request returns NULL instead of a context that silently lacks its callbacks.
pub unsafe extern "C" fn JSGlobalContextCreate(class: *mut object::Class) -> *mut Ctx {
    if !class.is_null() {
        return std::ptr::null_mut();
    }
    new_context(Group::new_owned_by_context())
}
pub unsafe extern "C" fn JSGlobalContextCreateInGroup(g: *mut Group, class: *mut object::Class) -> *mut Ctx {
    if !class.is_null() {
        return std::ptr::null_mut();
    }
    let g = if g.is_null() { Group::new_owned_by_context() } else { g };
    new_context(g)
}
impl Group {
    /// A group that dies with its last context (rc is the contexts' own claim).
    fn new_owned_by_context() -> *mut Group {
        let g = Group::new();
        unsafe { (*g).rc = 0 };
        g
    }
}
pub unsafe extern "C" fn JSGlobalContextRetain(c: *mut Ctx) -> *mut Ctx {
    if !c.is_null() {
        (*c).rc += 1;
    }
    c
}
pub unsafe extern "C" fn JSGlobalContextRelease(c: *mut Ctx) {
    if c.is_null() {
        return;
    }
    (*c).rc -= 1;
    if (*c).rc > 0 {
        return;
    }
    let g = (*c).group;
    {
        let _l = enter_group(g);
        let q = (*c).q;
        free(q, (*c).helpers);
        (*c).helpers = UNDEFINED;
        for (_, v) in (*c).protos.drain() {
            free(q, v);
        }
        if let Some(n) = (*c).name.take() {
            JSStringRelease(n);
        }
        JS_FreeContext(q);
        (*g).nctx -= 1;
        (*g).rc = (*g).rc.saturating_sub(1);
    }
    // `c` stays allocated: values the app still holds never point into it, but late callbacks might.
    maybe_free_group(g);
}
pub unsafe extern "C" fn JSContextGetGlobalObject(c: *mut Ctx) -> Ref {
    let _l = enter(c);
    let g = JS_GetGlobalObject((*c).q);
    grp(c).r(g)
}
pub unsafe extern "C" fn JSContextGetGroup(c: *mut Ctx) -> *mut Group {
    (*c).group
}
pub unsafe extern "C" fn JSContextGetGlobalContext(c: *mut Ctx) -> *mut Ctx {
    c
}
pub unsafe extern "C" fn JSGlobalContextCopyName(c: *mut Ctx) -> *mut JsStr {
    match (*c).name {
        Some(n) => JSStringRetain(n),
        None => std::ptr::null_mut(),
    }
}
pub unsafe extern "C" fn JSGlobalContextSetName(c: *mut Ctx, name: *mut JsStr) {
    if let Some(old) = (*c).name.take() {
        JSStringRelease(old);
    }
    (*c).name = if name.is_null() { None } else { Some(JSStringRetain(name)) };
}
pub unsafe extern "C" fn JSGlobalContextSetInspectable(c: *mut Ctx, v: bool) {
    (*c).inspectable = v;
}
pub unsafe extern "C" fn JSGlobalContextIsInspectable(c: *mut Ctx) -> bool {
    (*c).inspectable
}
pub unsafe extern "C" fn JSGarbageCollect(c: *mut Ctx) {
    if c.is_null() {
        return;
    }
    let _l = enter(c);
    JS_RunGC((*grp(c)).rt);
}
pub extern "C" fn JSReportExtraMemoryCost(_c: *mut Ctx, _n: usize) {}

// ----- script evaluation -----

pub unsafe extern "C" fn JSEvaluateScript(c: *mut Ctx, script: *mut JsStr, this: Ref, url: *mut JsStr, _line: c_int, exc: *mut Ref) -> Ref {
    let _l = enter(c);
    let src = jstr_string(script);
    let mut b = src.into_bytes();
    let n = b.len();
    b.push(0);
    let file = if url.is_null() { "<anonymous>".to_string() } else { jstr_string(url) };
    let file = std::ffi::CString::new(file).unwrap_or_default();
    let v = if this != 0 && is_object(decode(this)) {
        JS_EvalThis((*c).q, decode(this), b.as_ptr() as *const c_char, n, file.as_ptr(), EVAL_GLOBAL)
    } else {
        JS_Eval((*c).q, b.as_ptr() as *const c_char, n, file.as_ptr(), EVAL_GLOBAL)
    };
    match ok(c, v, exc) {
        Some(v) => grp(c).r(v),
        None => 0,
    }
}

pub unsafe extern "C" fn JSCheckScriptSyntax(c: *mut Ctx, script: *mut JsStr, url: *mut JsStr, _line: c_int, exc: *mut Ref) -> bool {
    let _l = enter(c);
    let mut b = jstr_string(script).into_bytes();
    let n = b.len();
    b.push(0);
    let file = std::ffi::CString::new(if url.is_null() { "<anonymous>".to_string() } else { jstr_string(url) }).unwrap_or_default();
    let v = JS_Eval((*c).q, b.as_ptr() as *const c_char, n, file.as_ptr(), EVAL_COMPILE_ONLY);
    match ok(c, v, exc) {
        Some(v) => {
            free((*c).q, v);
            true
        }
        None => false,
    }
}

// ----- JSString -----

pub unsafe extern "C" fn JSStringCreateWithCharacters(p: *const u16, n: usize) -> *mut JsStr {
    let v = if p.is_null() { Vec::new() } else { std::slice::from_raw_parts(p, n).to_vec() };
    jstr_new(v)
}
pub unsafe extern "C" fn JSStringCreateWithUTF8CString(p: *const c_char) -> *mut JsStr {
    if p.is_null() {
        return jstr_new(Vec::new());
    }
    let s = CStr::from_ptr(p).to_string_lossy();
    jstr_from_str(&s)
}
pub unsafe extern "C" fn JSStringCreateWithCharactersNoCopy(p: *const u16, n: usize) -> *mut JsStr {
    JSStringCreateWithCharacters(p, n)
}
pub unsafe extern "C" fn JSStringCreateWithCFString(s: crate::frameworks::corefoundation::cf::CFTypeRef) -> *mut JsStr {
    let text = crate::frameworks::corefoundation::cf::bridge::str_text(s).unwrap_or_default();
    let u16s: Vec<u16> = text.encode_utf16().collect();
    JSStringCreateWithCharacters(u16s.as_ptr(), u16s.len())
}
pub unsafe extern "C" fn JSStringCopyCFString(_alloc: crate::frameworks::corefoundation::cf::CFTypeRef, js: *mut JsStr) -> crate::frameworks::corefoundation::cf::CFTypeRef {
    if js.is_null() {
        return crate::frameworks::corefoundation::cf::bridge::str_new("", false);
    }
    let len = JSStringGetLength(js);
    let ptr = JSStringGetCharactersPtr(js);
    let slice = if ptr.is_null() || len == 0 { &[][..] } else { std::slice::from_raw_parts(ptr, len) };
    let text = String::from_utf16_lossy(slice);
    crate::frameworks::corefoundation::cf::bridge::str_new(&text, false)
}
// JSClassDefinition is 112 bytes (14 pointers/words) on 64-bit platforms; empty is all zeros.
static K_JS_CLASS_DEF_EMPTY: [u64; 16] = [0; 16];
pub unsafe extern "C" fn JSStringRetain(s: *mut JsStr) -> *mut JsStr {
    if !s.is_null() {
        (*s).rc.set((*s).rc.get() + 1);
    }
    s
}
pub unsafe extern "C" fn JSStringRelease(s: *mut JsStr) {
    if s.is_null() {
        return;
    }
    let n = (*s).rc.get().saturating_sub(1);
    (*s).rc.set(n);
    if n == 0 {
        drop(Box::from_raw(s));
    }
}
pub unsafe extern "C" fn JSStringGetLength(s: *mut JsStr) -> usize {
    jstr(s).len()
}
pub unsafe extern "C" fn JSStringGetCharactersPtr(s: *mut JsStr) -> *const u16 {
    if s.is_null() {
        return std::ptr::null();
    }
    (*s).v.as_ptr()
}
pub unsafe extern "C" fn JSStringGetMaximumUTF8CStringSize(s: *mut JsStr) -> usize {
    jstr(s).len() * 3 + 1
}
pub unsafe extern "C" fn JSStringGetUTF8CString(s: *mut JsStr, buf: *mut c_char, size: usize) -> usize {
    if buf.is_null() || size == 0 {
        return 0;
    }
    let text = jstr_string(s);
    let mut n = 0;
    for ch in text.chars() {
        let mut tmp = [0u8; 4];
        let e = ch.encode_utf8(&mut tmp).as_bytes();
        if n + e.len() + 1 > size {
            break;
        }
        std::ptr::copy_nonoverlapping(e.as_ptr(), (buf as *mut u8).add(n), e.len());
        n += e.len();
    }
    *buf.add(n) = 0;
    n + 1
}
pub unsafe extern "C" fn JSStringIsEqual(a: *mut JsStr, b: *mut JsStr) -> bool {
    jstr(a) == jstr(b)
}
pub unsafe extern "C" fn JSStringIsEqualToUTF8CString(a: *mut JsStr, p: *const c_char) -> bool {
    if p.is_null() {
        return false;
    }
    let s = CStr::from_ptr(p).to_string_lossy();
    jstr(a) == s.encode_utf16().collect::<Vec<u16>>().as_slice()
}

// ----- JSValue -----

const T_UNDEFINED: c_int = 0;
const T_NULL: c_int = 1;
const T_BOOLEAN: c_int = 2;
const T_NUMBER: c_int = 3;
const T_STRING: c_int = 4;
const T_OBJECT: c_int = 5;
const T_SYMBOL: c_int = 6;
const T_BIGINT: c_int = 7;

pub fn type_of(v: JSValue) -> c_int {
    match v.tag {
        TAG_UNDEFINED | TAG_UNINITIALIZED | TAG_EXCEPTION => T_UNDEFINED,
        TAG_NULL => T_NULL,
        TAG_BOOL => T_BOOLEAN,
        TAG_INT | TAG_FLOAT64 => T_NUMBER,
        TAG_STRING | TAG_STRING_ROPE => T_STRING,
        TAG_SYMBOL => T_SYMBOL,
        TAG_BIG_INT | TAG_SHORT_BIG_INT => T_BIGINT,
        _ => T_OBJECT,
    }
}

pub unsafe extern "C" fn JSValueGetType(_c: *mut Ctx, v: Ref) -> c_int {
    type_of(decode(v))
}
pub unsafe extern "C" fn JSValueIsUndefined(_c: *mut Ctx, v: Ref) -> bool {
    type_of(decode(v)) == T_UNDEFINED
}
pub unsafe extern "C" fn JSValueIsNull(_c: *mut Ctx, v: Ref) -> bool {
    type_of(decode(v)) == T_NULL
}
pub unsafe extern "C" fn JSValueIsBoolean(_c: *mut Ctx, v: Ref) -> bool {
    type_of(decode(v)) == T_BOOLEAN
}
pub unsafe extern "C" fn JSValueIsNumber(_c: *mut Ctx, v: Ref) -> bool {
    type_of(decode(v)) == T_NUMBER
}
pub unsafe extern "C" fn JSValueIsString(_c: *mut Ctx, v: Ref) -> bool {
    type_of(decode(v)) == T_STRING
}
pub unsafe extern "C" fn JSValueIsSymbol(_c: *mut Ctx, v: Ref) -> bool {
    type_of(decode(v)) == T_SYMBOL
}
pub unsafe extern "C" fn JSValueIsBigInt(_c: *mut Ctx, v: Ref) -> bool {
    type_of(decode(v)) == T_BIGINT
}
pub unsafe extern "C" fn JSValueIsObject(_c: *mut Ctx, v: Ref) -> bool {
    type_of(decode(v)) == T_OBJECT
}
pub unsafe extern "C" fn JSValueIsArray(c: *mut Ctx, v: Ref) -> bool {
    let _l = enter(c);
    let x = decode(v);
    is_object(x) && JS_IsArray((*c).q, x) > 0
}
pub unsafe extern "C" fn JSValueIsDate(c: *mut Ctx, v: Ref) -> bool {
    let _l = enter(c);
    let x = decode(v);
    if !is_object(x) {
        return false;
    }
    let mut a = [x];
    let r = helper_call(c, c"kind", &mut a);
    let s = string_units(c, r).map(|u| String::from_utf16_lossy(&u)).unwrap_or_default();
    free((*c).q, r);
    s == "[object Date]"
}

pub unsafe extern "C" fn JSValueMakeUndefined(_c: *mut Ctx) -> Ref {
    SPECIAL_UNDEF
}
pub unsafe extern "C" fn JSValueMakeNull(_c: *mut Ctx) -> Ref {
    SPECIAL_NULL
}
pub unsafe extern "C" fn JSValueMakeBoolean(_c: *mut Ctx, b: bool) -> Ref {
    if b {
        SPECIAL_TRUE
    } else {
        SPECIAL_FALSE
    }
}
pub unsafe extern "C" fn JSValueMakeNumber(c: *mut Ctx, n: f64) -> Ref {
    grp(c).r(float64(n))
}
pub unsafe extern "C" fn JSValueMakeString(c: *mut Ctx, s: *mut JsStr) -> Ref {
    let _l = enter(c);
    let v = js_string(c, jstr(s));
    grp(c).r(v)
}
pub unsafe extern "C" fn JSValueMakeSymbol(c: *mut Ctx, desc: *mut JsStr) -> Ref {
    let _l = enter(c);
    let mut a = [if desc.is_null() { UNDEFINED } else { js_string(c, jstr(desc)) }];
    let r = helper_call(c, c"sym", &mut a);
    free((*c).q, a[0]);
    if is_exception(r) {
        take_exception(c, std::ptr::null_mut());
        return SPECIAL_UNDEF;
    }
    grp(c).r(r)
}
pub unsafe extern "C" fn JSValueMakeBigInt(c: *mut Ctx, n: i64) -> Ref {
    let _l = enter(c);
    let v = JS_NewBigInt64((*c).q, n);
    grp(c).r(v)
}
pub unsafe extern "C" fn JSValueMakeFromJSONString(c: *mut Ctx, s: *mut JsStr) -> Ref {
    let _l = enter(c);
    let b = jstr_string(s).into_bytes();
    let mut z = b.clone();
    z.push(0);
    let v = JS_ParseJSON((*c).q, z.as_ptr() as *const c_char, b.len(), c"<json>".as_ptr());
    if is_exception(v) {
        take_exception(c, std::ptr::null_mut());
        return 0;
    }
    grp(c).r(v)
}
pub unsafe extern "C" fn JSValueCreateJSONString(c: *mut Ctx, v: Ref, indent: u32, exc: *mut Ref) -> *mut JsStr {
    let _l = enter(c);
    let sp = if indent == 0 { UNDEFINED } else { int32(indent.min(10) as i32) };
    let r = JS_JSONStringify((*c).q, decode(v), UNDEFINED, sp);
    let Some(r) = ok(c, r, exc) else { return std::ptr::null_mut() };
    if !is_string(r) {
        free((*c).q, r);
        return std::ptr::null_mut();
    }
    let u = string_units(c, r).unwrap_or_default();
    free((*c).q, r);
    jstr_new(u)
}

pub unsafe extern "C" fn JSValueToBoolean(c: *mut Ctx, v: Ref) -> bool {
    let _l = enter(c);
    JS_ToBool((*c).q, decode(v)) > 0
}
pub unsafe extern "C" fn JSValueToNumber(c: *mut Ctx, v: Ref, exc: *mut Ref) -> f64 {
    let _l = enter(c);
    let x = decode(v);
    if is_number(x) {
        return float_of(x);
    }
    let mut d = 0f64;
    if JS_ToFloat64((*c).q, &mut d, x) < 0 {
        take_exception(c, exc);
        return f64::NAN;
    }
    d
}
pub unsafe extern "C" fn JSValueToStringCopy(c: *mut Ctx, v: Ref, exc: *mut Ref) -> *mut JsStr {
    let _l = enter(c);
    match to_units(c, decode(v), exc) {
        Some(u) => jstr_new(u),
        None => std::ptr::null_mut(),
    }
}
pub unsafe extern "C" fn JSValueToObject(c: *mut Ctx, v: Ref, exc: *mut Ref) -> Ref {
    let _l = enter(c);
    let x = decode(v);
    if is_object(x) {
        return v;
    }
    if is_undefined(x) || is_null(x) {
        let e = JS_ThrowTypeError((*c).q, c"Cannot convert undefined or null to object".as_ptr());
        let _ = e;
        take_exception(c, exc);
        return 0;
    }
    let mut a = [x];
    let r = helper_call(c, c"obj", &mut a);
    match ok(c, r, exc) {
        Some(r) => grp(c).r(r),
        None => 0,
    }
}
pub unsafe extern "C" fn JSValueIsStrictEqual(c: *mut Ctx, a: Ref, b: Ref) -> bool {
    let _l = enter(c);
    JS_StrictEq((*c).q, decode(a), decode(b)) > 0
}
pub unsafe extern "C" fn JSValueIsEqual(c: *mut Ctx, a: Ref, b: Ref, exc: *mut Ref) -> bool {
    let _l = enter(c);
    let mut args = [decode(a), decode(b)];
    let r = helper_call(c, c"eq", &mut args);
    match ok(c, r, exc) {
        Some(r) => r.u & 1 != 0 && r.tag == TAG_BOOL,
        None => false,
    }
}
pub unsafe extern "C" fn JSValueIsInstanceOfConstructor(c: *mut Ctx, v: Ref, ctor: Ref, exc: *mut Ref) -> bool {
    let _l = enter(c);
    let r = JS_IsInstanceOf((*c).q, decode(v), decode(ctor));
    if r < 0 {
        take_exception(c, exc);
        return false;
    }
    r > 0
}
pub unsafe extern "C" fn JSValueProtect(c: *mut Ctx, v: Ref) {
    if v > 0xFFFF && (v >> 48) == 0 && v > 5 {
        let _l = enter(c);
        *grp(c).protect.entry(v as usize).or_insert(0) += 1;
    }
}
pub unsafe extern "C" fn JSValueUnprotect(c: *mut Ctx, v: Ref) {
    if v > 0xFFFF && (v >> 48) == 0 && v > 5 {
        let _l = enter(c);
        let g = grp(c);
        if let Some(n) = g.protect.get_mut(&(v as usize)) {
            *n -= 1;
            if *n == 0 {
                g.protect.remove(&(v as usize));
            }
        }
    }
}

// ----- registration with the symbol resolver -----

table!(
    resolve_core,
    JSContextGroupCreate, JSContextGroupRetain, JSContextGroupRelease, JSGlobalContextCreate,
    JSGlobalContextCreateInGroup, JSGlobalContextRetain, JSGlobalContextRelease, JSContextGetGlobalObject,
    JSContextGetGroup, JSContextGetGlobalContext, JSGlobalContextCopyName, JSGlobalContextSetName,
    JSGlobalContextSetInspectable, JSGlobalContextIsInspectable, JSGarbageCollect, JSReportExtraMemoryCost,
    JSEvaluateScript, JSCheckScriptSyntax,
    JSStringCreateWithCharacters, JSStringCreateWithUTF8CString, JSStringCreateWithCharactersNoCopy,
    JSStringCreateWithCFString, JSStringCopyCFString,
    JSStringRetain, JSStringRelease, JSStringGetLength, JSStringGetCharactersPtr,
    JSStringGetMaximumUTF8CStringSize, JSStringGetUTF8CString, JSStringIsEqual, JSStringIsEqualToUTF8CString,
    JSValueGetType, JSValueIsUndefined, JSValueIsNull, JSValueIsBoolean, JSValueIsNumber, JSValueIsString,
    JSValueIsSymbol, JSValueIsBigInt, JSValueIsObject, JSValueIsArray, JSValueIsDate, JSValueMakeUndefined,
    JSValueMakeNull, JSValueMakeBoolean, JSValueMakeNumber, JSValueMakeString, JSValueMakeSymbol,
    JSValueMakeBigInt, JSValueMakeFromJSONString, JSValueCreateJSONString, JSValueToBoolean, JSValueToNumber,
    JSValueToStringCopy, JSValueToObject, JSValueIsStrictEqual, JSValueIsEqual, JSValueIsInstanceOfConstructor,
    JSValueProtect, JSValueUnprotect,
);

pub fn resolve(name: &str) -> Option<u64> {
    if name == "_kJSClassDefinitionEmpty" {
        return Some(&raw const K_JS_CLASS_DEF_EMPTY as u64);
    }
    if !name.starts_with("_JS") && !name.starts_with("_OBJC_") && !name.starts_with("_kJS") {
        return None;
    }
    resolve_core(name).or_else(|| object::resolve(name)).or_else(|| objc::resolve(name))
}

/// Registers the Objective-C classes (called once from Foundation's `ensure`).
pub fn register() {
    objc::register();
}

#[cfg(test)]
mod tests;
