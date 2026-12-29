//! JavaScriptCore C API: context groups, contexts, script evaluation, strings and values.

use super::class::Class;
use super::engine::*;
use super::qjs::*;
use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_swift::swiftcc::SwiftFrame;
use obuntu_abi_swift::{swift_entry, swift_entry_addr};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::atomic::{AtomicUsize, Ordering};

/// C `bool` results, widened: callers on either architecture then see clean upper bits.
pub type Bool = u64;

// ----- JSStringRef -----

pub struct JsStr {
    rc: AtomicUsize,
    pub v: Vec<u16>,
}

pub fn jstr_new(v: Vec<u16>) -> *mut JsStr {
    Box::into_raw(Box::new(JsStr { rc: AtomicUsize::new(1), v }))
}
pub fn jstr_from_str(s: &str) -> *mut JsStr {
    jstr_new(s.encode_utf16().collect())
}
pub unsafe fn jstr<'a>(s: *const JsStr) -> &'a [u16] {
    if s.is_null() { &[] } else { unsafe { &(*s).v } }
}
pub unsafe fn jstr_string(s: *const JsStr) -> String {
    String::from_utf16_lossy(unsafe { jstr(s) })
}

/// UTF-16 to the encoding QuickJS uses: UTF-8 in which lone surrogates are allowed.
pub fn to_wtf8(v: &[u16]) -> Vec<u8> {
    let mut o = Vec::with_capacity(v.len() * 2);
    for r in char::decode_utf16(v.iter().copied()) {
        match r {
            Ok(ch) => o.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes()),
            Err(e) => {
                let u = e.unpaired_surrogate();
                o.extend_from_slice(&[0xE0 | (u >> 12) as u8, 0x80 | ((u >> 6) & 0x3F) as u8, 0x80 | (u & 0x3F) as u8]);
            }
        }
    }
    o
}

/// The inverse; also takes surrogate pairs written as two three-byte sequences (CESU-8).
fn from_wtf8(b: &[u8]) -> Vec<u16> {
    let mut o = Vec::with_capacity(b.len());
    let mut i = 0;
    let cont = |i: usize| b.get(i).map_or(0, |c| (c & 0x3F) as u32);
    while i < b.len() {
        let c = b[i] as u32;
        let (cp, n) = match c {
            0..=0x7F => (c, 1),
            0xC0..=0xDF => ((c & 0x1F) << 6 | cont(i + 1), 2),
            0xE0..=0xEF => ((c & 0x0F) << 12 | cont(i + 1) << 6 | cont(i + 2), 3),
            0xF0..=0xF7 => ((c & 7) << 18 | cont(i + 1) << 12 | cont(i + 2) << 6 | cont(i + 3), 4),
            _ => (0xFFFD, 1),
        };
        if cp >= 0x10000 {
            o.push(0xD800 + ((cp - 0x10000) >> 10) as u16);
            o.push(0xDC00 + ((cp - 0x10000) & 0x3FF) as u16);
        } else {
            o.push(cp as u16);
        }
        i += n;
    }
    o
}

/// A new JS string value.
pub unsafe fn js_string(c: *mut Ctx, v: &[u16]) -> JSValue {
    let b = to_wtf8(v);
    unsafe { JS_NewStringLen((*c).q, b.as_ptr() as *const c_char, b.len()) }
}

/// UTF-16 units of a JS string value (borrowed).
pub unsafe fn string_units(c: *mut Ctx, v: JSValue) -> Option<Vec<u16>> {
    unsafe {
        let mut len = 0usize;
        let p = JS_ToCStringLen2((*c).q, &mut len, v, 0);
        if p.is_null() {
            return None;
        }
        let out = from_wtf8(std::slice::from_raw_parts(p as *const u8, len));
        JS_FreeCString((*c).q, p);
        Some(out)
    }
}

/// `String(v)` in UTF-16; a failing conversion goes to `exc`.
pub unsafe fn to_units(c: *mut Ctx, v: JSValue, exc: *mut Ref) -> Option<Vec<u16>> {
    unsafe {
        let s = ok(c, JS_ToString((*c).q, v), exc)?;
        let u = string_units(c, s);
        free((*c).q, s);
        u
    }
}

pub unsafe fn atom_for(c: *mut Ctx, name: *const JsStr) -> JSAtom {
    let b = to_wtf8(unsafe { jstr(name) });
    unsafe { JS_NewAtomLen((*c).q, b.as_ptr() as *const c_char, b.len()) }
}

pub unsafe extern "C" fn JSStringCreateWithCharacters(p: *const u16, n: usize) -> *mut JsStr {
    jstr_new(if p.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(p, n) }.to_vec() })
}
pub unsafe extern "C" fn JSStringCreateWithUTF8CString(p: *const c_char) -> *mut JsStr {
    if p.is_null() { jstr_new(Vec::new()) } else { jstr_from_str(&unsafe { CStr::from_ptr(p) }.to_string_lossy()) }
}
pub unsafe extern "C" fn JSStringCreateWithCFString(s: *const c_void) -> *mut JsStr {
    jstr_from_str(&nsstring_to_string(s).unwrap_or_default())
}
pub unsafe extern "C" fn JSStringCopyCFString(_alloc: *const c_void, s: *mut JsStr) -> *mut c_void {
    nsstring_from_str(&unsafe { jstr_string(s) })
}
pub unsafe extern "C" fn JSStringRetain(s: *mut JsStr) -> *mut JsStr {
    if !s.is_null() {
        unsafe { (*s).rc.fetch_add(1, Ordering::Relaxed) };
    }
    s
}
pub unsafe extern "C" fn JSStringRelease(s: *mut JsStr) {
    if !s.is_null() && unsafe { (*s).rc.fetch_sub(1, Ordering::AcqRel) } == 1 {
        drop(unsafe { Box::from_raw(s) });
    }
}
pub unsafe extern "C" fn JSStringGetLength(s: *mut JsStr) -> usize {
    unsafe { jstr(s) }.len()
}
pub unsafe extern "C" fn JSStringGetCharactersPtr(s: *mut JsStr) -> *const u16 {
    if s.is_null() { std::ptr::null() } else { unsafe { jstr(s) }.as_ptr() }
}
pub unsafe extern "C" fn JSStringGetMaximumUTF8CStringSize(s: *mut JsStr) -> usize {
    unsafe { jstr(s) }.len() * 3 + 1
}
/// Copies as many whole characters as fit; returns the bytes written including the NUL.
pub unsafe extern "C" fn JSStringGetUTF8CString(s: *mut JsStr, buf: *mut c_char, size: usize) -> usize {
    if buf.is_null() || size == 0 {
        return 0;
    }
    let text = unsafe { jstr_string(s) };
    let mut n = text.len().min(size - 1);
    while !text.is_char_boundary(n) {
        n -= 1;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(text.as_ptr(), buf as *mut u8, n);
        *buf.add(n) = 0;
    }
    n + 1
}
pub unsafe extern "C" fn JSStringIsEqual(a: *mut JsStr, b: *mut JsStr) -> Bool {
    (unsafe { jstr(a) == jstr(b) }) as Bool
}
pub unsafe extern "C-unwind" fn JSStringIsEqualToUTF8CString(a: *mut JsStr, p: *const c_char) -> Bool {
    if p.is_null() {
        return 0;
    }
    let s = unsafe { CStr::from_ptr(p) }.to_string_lossy();
    unsafe { jstr(a) }.iter().copied().eq(s.encode_utf16()) as Bool
}

// ----- groups and contexts -----

pub extern "C" fn JSContextGroupCreate() -> *mut Group {
    Group::create(1)
}
pub unsafe extern "C" fn JSContextGroupRetain(g: *mut Group) -> *mut Group {
    if !g.is_null() {
        unsafe { retain_group(g) };
    }
    g
}
pub unsafe extern "C" fn JSContextGroupRelease(g: *mut Group) {
    if !g.is_null() {
        unsafe { release_group(g) };
    }
}
pub unsafe extern "C" fn JSGlobalContextCreate(class: *mut Class) -> *mut Ctx {
    unsafe { new_context(Group::create(0), class) }
}
pub unsafe extern "C" fn JSGlobalContextCreateInGroup(g: *mut Group, class: *mut Class) -> *mut Ctx {
    unsafe { new_context(if g.is_null() { Group::create(0) } else { g }, class) }
}
pub unsafe extern "C" fn JSGlobalContextRetain(c: *mut Ctx) -> *mut Ctx {
    if !c.is_null() {
        unsafe { retain_context(c) };
    }
    c
}
pub unsafe extern "C" fn JSGlobalContextRelease(c: *mut Ctx) {
    if !c.is_null() {
        unsafe { release_context(c) };
    }
}
pub unsafe extern "C" fn JSContextGetGlobalObject(c: *mut Ctx) -> Ref {
    unsafe {
        let _l = enter(c);
        grp(c).wrap(JS_GetGlobalObject((*c).q))
    }
}
pub unsafe extern "C" fn JSContextGetGroup(c: *mut Ctx) -> *mut Group {
    unsafe { (*c).group }
}
/// Every context handed out here is a global context.
pub unsafe extern "C" fn JSContextGetGlobalContext(c: *mut Ctx) -> *mut Ctx {
    c
}
pub unsafe extern "C" fn JSGlobalContextCopyName(c: *mut Ctx) -> *mut JsStr {
    unsafe {
        let _l = enter(c);
        JSStringRetain((*c).name)
    }
}
pub unsafe extern "C" fn JSGlobalContextSetName(c: *mut Ctx, name: *mut JsStr) {
    unsafe {
        let _l = enter(c);
        let old = std::mem::replace(&mut (*c).name, JSStringRetain(name));
        JSStringRelease(old);
    }
}
pub unsafe extern "C" fn JSGlobalContextSetInspectable(c: *mut Ctx, v: Bool) {
    unsafe { (*c).inspectable = v as u8 != 0 };
}
pub unsafe extern "C" fn JSGlobalContextIsInspectable(c: *mut Ctx) -> Bool {
    unsafe { (*c).inspectable as Bool }
}
pub unsafe extern "C" fn JSGarbageCollect(c: *mut Ctx) {
    if c.is_null() {
        return;
    }
    unsafe {
        let _l = enter(c);
        let g = grp(c);
        g.collect();
        JS_RunGC(g.rt);
    }
}
pub unsafe extern "C" fn JSReportExtraMemoryCost(c: *mut Ctx, bytes: usize) {
    unsafe {
        let _l = enter(c);
        grp(c).report_extra_cost(bytes);
    }
}

// ----- scripts -----

/// Source text moved down so that its first line is `line` in error positions.
pub fn source_at_line(src: &str, line: c_int) -> CString0 {
    let pad = (line.max(1) - 1).min(1 << 20) as usize;
    CString0::new("\n".repeat(pad) + src)
}

pub unsafe fn source_name(url: *const JsStr) -> std::ffi::CString {
    let s = if url.is_null() { "<anonymous>".into() } else { unsafe { jstr_string(url) } };
    std::ffi::CString::new(s.replace('\0', "")).unwrap_or_default()
}

pub unsafe extern "C" fn JSEvaluateScript(c: *mut Ctx, script: *mut JsStr, this: Ref, url: *mut JsStr, line: c_int, exc: *mut Ref) -> Ref {
    unsafe {
        let _l = enter(c);
        let src = source_at_line(&jstr_string(script), line);
        let file = source_name(url);
        let this = decode(this);
        let v = if is_object(this) {
            JS_EvalThis((*c).q, this, src.ptr(), src.len(), file.as_ptr(), EVAL_GLOBAL)
        } else {
            JS_Eval((*c).q, src.ptr(), src.len(), file.as_ptr(), EVAL_GLOBAL)
        };
        give(c, v, exc)
    }
}

pub unsafe extern "C" fn JSCheckScriptSyntax(c: *mut Ctx, script: *mut JsStr, url: *mut JsStr, line: c_int, exc: *mut Ref) -> Bool {
    unsafe {
        let _l = enter(c);
        let src = source_at_line(&jstr_string(script), line);
        let file = source_name(url);
        let v = JS_Eval((*c).q, src.ptr(), src.len(), file.as_ptr(), EVAL_COMPILE_ONLY);
        match ok(c, v, exc) {
            Some(v) => {
                free((*c).q, v);
                1
            }
            None => 0,
        }
    }
}

// ----- values -----

pub const T_UNDEFINED: c_int = 0;
pub const T_NULL: c_int = 1;
pub const T_BOOLEAN: c_int = 2;
pub const T_NUMBER: c_int = 3;
pub const T_STRING: c_int = 4;
pub const T_OBJECT: c_int = 5;
pub const T_SYMBOL: c_int = 6;
pub const T_BIGINT: c_int = 7;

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
    type_of(unsafe { decode(v) })
}

macro_rules! type_checks {
    ($($name:ident $t:ident),*) => {$(
        pub unsafe extern "C" fn $name(_c: *mut Ctx, v: Ref) -> Bool {
            (type_of(unsafe { decode(v) }) == $t) as Bool
        }
    )*};
}
type_checks!(
    JSValueIsUndefined T_UNDEFINED, JSValueIsNull T_NULL, JSValueIsBoolean T_BOOLEAN,
    JSValueIsNumber T_NUMBER, JSValueIsString T_STRING, JSValueIsSymbol T_SYMBOL,
    JSValueIsBigInt T_BIGINT, JSValueIsObject T_OBJECT
);

pub unsafe extern "C" fn JSValueIsArray(c: *mut Ctx, v: Ref) -> Bool {
    unsafe {
        let _l = enter(c);
        let x = decode(v);
        (is_object(x) && JS_IsArray((*c).q, x) > 0) as Bool
    }
}
pub unsafe extern "C" fn JSValueIsDate(c: *mut Ctx, v: Ref) -> Bool {
    unsafe {
        let _l = enter(c);
        let x = decode(v);
        (is_object(x) && helper(c, c"isdate", &mut [x]).u & 1 != 0) as Bool
    }
}

pub unsafe extern "C" fn JSValueMakeUndefined(_c: *mut Ctx) -> Ref {
    REF_UNDEFINED
}
pub unsafe extern "C" fn JSValueMakeNull(_c: *mut Ctx) -> Ref {
    REF_NULL
}
pub unsafe extern "C" fn JSValueMakeBoolean(_c: *mut Ctx, b: Bool) -> Ref {
    if b as u8 != 0 { REF_TRUE } else { REF_FALSE }
}
/// Numbers are immediates, so no context is needed.
pub fn number(n: f64) -> Ref {
    let v = float64(n);
    if v.tag == TAG_INT {
        return (0xFFFE << 48) | (v.u as u32 as u64);
    }
    (if n.is_nan() { 0x7ff8_0000_0000_0000 } else { v.u }).wrapping_add(1 << 49)
}
pub unsafe fn string(c: *mut Ctx, s: &str) -> Ref {
    let u: Vec<u16> = s.encode_utf16().collect();
    unsafe {
        let _l = enter(c);
        grp(c).wrap(js_string(c, &u))
    }
}
pub unsafe extern "C" fn JSValueMakeString(c: *mut Ctx, s: *mut JsStr) -> Ref {
    unsafe {
        let _l = enter(c);
        grp(c).wrap(js_string(c, jstr(s)))
    }
}
pub unsafe extern "C" fn JSValueMakeSymbol(c: *mut Ctx, desc: *mut JsStr) -> Ref {
    unsafe {
        let _l = enter(c);
        let mut a = [if desc.is_null() { UNDEFINED } else { js_string(c, jstr(desc)) }];
        let r = helper(c, c"sym", &mut a);
        free((*c).q, a[0]);
        give(c, r, std::ptr::null_mut())
    }
}
pub unsafe extern "C" fn JSBigIntCreateWithInt64(c: *mut Ctx, n: i64, exc: *mut Ref) -> Ref {
    unsafe {
        let _l = enter(c);
        give(c, JS_NewBigInt64((*c).q, n), exc)
    }
}
pub unsafe extern "C" fn JSBigIntCreateWithUInt64(c: *mut Ctx, n: u64, exc: *mut Ref) -> Ref {
    unsafe {
        let _l = enter(c);
        give(c, JS_NewBigUint64((*c).q, n), exc)
    }
}
pub unsafe extern "C" fn JSBigIntCreateWithString(c: *mut Ctx, s: *mut JsStr, exc: *mut Ref) -> Ref {
    unsafe {
        let _l = enter(c);
        let mut a = [js_string(c, jstr(s))];
        let r = helper(c, c"big", &mut a);
        free((*c).q, a[0]);
        give(c, r, exc)
    }
}
pub unsafe extern "C" fn JSValueMakeFromJSONString(c: *mut Ctx, s: *mut JsStr) -> Ref {
    unsafe {
        let _l = enter(c);
        let b = CString0::new(to_wtf8(jstr(s)));
        give(c, JS_ParseJSON((*c).q, b.ptr(), b.len(), c"<json>".as_ptr()), std::ptr::null_mut())
    }
}
pub unsafe extern "C" fn JSValueCreateJSONString(c: *mut Ctx, v: Ref, indent: u32, exc: *mut Ref) -> *mut JsStr {
    unsafe {
        let _l = enter(c);
        let space = if indent == 0 { UNDEFINED } else { int32(indent.min(10) as i32) };
        let Some(r) = ok(c, JS_JSONStringify((*c).q, decode(v), UNDEFINED, space), exc) else {
            return std::ptr::null_mut();
        };
        let u = if is_string(r) { string_units(c, r) } else { None };
        free((*c).q, r);
        u.map_or(std::ptr::null_mut(), jstr_new)
    }
}

pub unsafe extern "C" fn JSValueToBoolean(c: *mut Ctx, v: Ref) -> Bool {
    unsafe {
        let _l = enter(c);
        (JS_ToBool((*c).q, decode(v)) > 0) as Bool
    }
}
/// `JSValueToNumber`: NaN when the conversion throws.
pub unsafe fn to_number(c: *mut Ctx, v: Ref, exc: *mut Ref) -> f64 {
    unsafe {
        let x = decode(v);
        if is_number(x) {
            return float_of(x);
        }
        let _l = enter(c);
        let mut d = 0f64;
        if JS_ToFloat64((*c).q, &mut d, x) < 0 {
            take_exception(c, exc);
            return f64::NAN;
        }
        d
    }
}

/// ECMAScript `ToInt32`/`ToUint32` of a number (same bits).
pub fn wrap_to_u32(d: f64) -> u32 {
    if d.is_finite() { d.trunc().rem_euclid(4294967296.0) as u32 } else { 0 }
}
/// `ToInt64`/`ToUint64` of a number (same bits).
pub fn wrap_to_u64(d: f64) -> u64 {
    if d.is_finite() { d.trunc().rem_euclid(18446744073709551616.0) as u64 } else { 0 }
}
/// The low 64 bits of a number or BigInt.
pub unsafe fn to_u64(c: *mut Ctx, v: Ref, exc: *mut Ref) -> u64 {
    unsafe {
        if !is_bigint(decode(v)) {
            return wrap_to_u64(to_number(c, v, exc));
        }
        let _l = enter(c);
        let mut n = 0i64;
        if JS_ToBigInt64((*c).q, &mut n, decode(v)) < 0 {
            take_exception(c, exc);
        }
        n as u64
    }
}
pub unsafe extern "C" fn JSValueToInt32(c: *mut Ctx, v: Ref, exc: *mut Ref) -> i32 {
    unsafe {
        if is_bigint(decode(v)) { to_u64(c, v, exc) as i32 } else { wrap_to_u32(to_number(c, v, exc)) as i32 }
    }
}
pub unsafe extern "C" fn JSValueToUInt32(c: *mut Ctx, v: Ref, exc: *mut Ref) -> u32 {
    unsafe { JSValueToInt32(c, v, exc) as u32 }
}
pub unsafe extern "C" fn JSValueToInt64(c: *mut Ctx, v: Ref, exc: *mut Ref) -> i64 {
    unsafe { to_u64(c, v, exc) as i64 }
}
pub unsafe extern "C" fn JSValueToUInt64(c: *mut Ctx, v: Ref, exc: *mut Ref) -> u64 {
    unsafe { to_u64(c, v, exc) }
}

pub unsafe extern "C" fn JSValueToStringCopy(c: *mut Ctx, v: Ref, exc: *mut Ref) -> *mut JsStr {
    unsafe {
        let _l = enter(c);
        to_units(c, decode(v), exc).map_or(std::ptr::null_mut(), jstr_new)
    }
}
pub unsafe extern "C" fn JSValueToObject(c: *mut Ctx, v: Ref, exc: *mut Ref) -> Ref {
    unsafe {
        let _l = enter(c);
        let x = decode(v);
        if is_object(x) {
            return v;
        }
        if is_undefined(x) || is_null(x) {
            JS_ThrowTypeError((*c).q, c"Cannot convert undefined or null to object".as_ptr());
            take_exception(c, exc);
            return 0;
        }
        give(c, helper(c, c"obj", &mut [x]), exc)
    }
}
pub unsafe extern "C" fn JSValueIsStrictEqual(c: *mut Ctx, a: Ref, b: Ref) -> Bool {
    unsafe {
        let _l = enter(c);
        (JS_StrictEq((*c).q, decode(a), decode(b)) > 0) as Bool
    }
}
pub unsafe extern "C" fn JSValueIsEqual(c: *mut Ctx, a: Ref, b: Ref, exc: *mut Ref) -> Bool {
    unsafe {
        let _l = enter(c);
        let r = helper(c, c"eq", &mut [decode(a), decode(b)]);
        ok(c, r, exc).map_or(0, |r| r.u & 1)
    }
}
pub unsafe extern "C" fn JSValueIsInstanceOfConstructor(c: *mut Ctx, v: Ref, ctor: Ref, exc: *mut Ref) -> Bool {
    unsafe {
        let _l = enter(c);
        let r = JS_IsInstanceOf((*c).q, decode(v), decode(ctor));
        if r < 0 {
            take_exception(c, exc);
        }
        (r > 0) as Bool
    }
}
pub unsafe extern "C" fn JSValueProtect(c: *mut Ctx, v: Ref) {
    unsafe {
        let _l = enter(c);
        grp(c).protect(v);
    }
}
pub unsafe extern "C" fn JSValueUnprotect(c: *mut Ctx, v: Ref) {
    unsafe {
        let _l = enter(c);
        grp(c).unprotect(v);
    }
}

// ----- functions with floating-point arguments or results -----
//
// Apple-chip callers pass and expect these in `v` registers, which only entries of this kind
// see; Intel callers use them like any C function.

extern "C" fn body_make_number(f: &mut SwiftFrame) {
    f.ret1(number(f.f64_arg(0)));
}
extern "C" fn body_to_number(f: &mut SwiftFrame) {
    let d = unsafe { to_number(f.arg(0) as *mut Ctx, f.arg(1), f.arg(2) as *mut Ref) };
    f.ret_f64(&[d]);
}
extern "C" fn body_bigint_from_double(f: &mut SwiftFrame) {
    let (c, exc) = (f.arg(0) as *mut Ctx, f.arg(1) as *mut Ref);
    let r = unsafe {
        let _l = enter(c);
        let v = helper(c, c"big", &mut [float64(f.f64_arg(0))]);
        give(c, v, exc)
    };
    f.ret1(r);
}
swift_entry!(obuntu_jsc_make_number, body_make_number);
swift_entry!(obuntu_jsc_to_number, body_to_number);
swift_entry!(obuntu_jsc_bigint_from_double, body_bigint_from_double);

/// `kJSClassDefinitionEmpty`: `JSClassDefinition` is 16 words, all zero.
static CLASS_DEFINITION_EMPTY: [u64; 16] = [0; 16];

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    syms.insert("_kJSClassDefinitionEmpty", &raw const CLASS_DEFINITION_EMPTY as usize);
    syms.insert("_JSValueMakeNumber", swift_entry_addr!(obuntu_jsc_make_number));
    syms.insert("_JSValueToNumber", swift_entry_addr!(obuntu_jsc_to_number));
    syms.insert("_JSBigIntCreateWithDouble", swift_entry_addr!(obuntu_jsc_bigint_from_double));
    // The characters are copied, which the no-copy contract allows.
    syms.insert("_JSStringCreateWithCharactersNoCopy", JSStringCreateWithCharacters as *const () as usize);
    export!(
        syms, JSStringCreateWithCharacters, JSStringCreateWithUTF8CString, JSStringCreateWithCFString,
        JSStringCopyCFString, JSStringRetain, JSStringRelease, JSStringGetLength, JSStringGetCharactersPtr,
        JSStringGetMaximumUTF8CStringSize, JSStringGetUTF8CString, JSStringIsEqual, JSStringIsEqualToUTF8CString,
        JSContextGroupCreate, JSContextGroupRetain, JSContextGroupRelease, JSGlobalContextCreate,
        JSGlobalContextCreateInGroup, JSGlobalContextRetain, JSGlobalContextRelease, JSContextGetGlobalObject,
        JSContextGetGroup, JSContextGetGlobalContext, JSGlobalContextCopyName, JSGlobalContextSetName,
        JSGlobalContextSetInspectable, JSGlobalContextIsInspectable, JSGarbageCollect, JSReportExtraMemoryCost,
        JSEvaluateScript, JSCheckScriptSyntax, JSValueGetType, JSValueIsUndefined, JSValueIsNull, JSValueIsBoolean,
        JSValueIsNumber, JSValueIsString, JSValueIsSymbol, JSValueIsBigInt, JSValueIsObject, JSValueIsArray,
        JSValueIsDate, JSValueMakeUndefined, JSValueMakeNull, JSValueMakeBoolean, JSValueMakeString,
        JSValueMakeSymbol, JSBigIntCreateWithInt64, JSBigIntCreateWithUInt64, JSBigIntCreateWithString,
        JSValueMakeFromJSONString, JSValueCreateJSONString, JSValueToBoolean, JSValueToInt32, JSValueToUInt32,
        JSValueToInt64, JSValueToUInt64, JSValueToStringCopy, JSValueToObject, JSValueIsStrictEqual,
        JSValueIsEqual, JSValueIsInstanceOfConstructor, JSValueProtect, JSValueUnprotect,
    );
}
