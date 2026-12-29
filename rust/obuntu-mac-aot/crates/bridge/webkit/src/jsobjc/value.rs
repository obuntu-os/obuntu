//! `JSValue`.

use super::context::{ctx_of, report_exception};
use super::convert::{self, array_items, constant_string, to_js};
use crate::jsc::api::*;
use crate::jsc::engine::*;
use crate::jsc::object::*;
use crate::jsc::qjs::{free, is_object, JS_ToBool};
use crate::objc::*;
use obuntu_abi_darwin::guest_call::call_c;
use obuntu_abi_foundation::geometry::{NSPoint, NSRect, NSSize};
use obuntu_abi_foundation::payload::{alloc_with_payload, define_class, get_class, payload_ref};
use obuntu_abi_foundation::strings::NSRange;
use obuntu_abi_objc::blocks::BlockLiteral;
use obuntu_abi_objc::dispatch::{msg_f64, msg_rect};
use obuntu_abi_objc::runtime::{objc_release, objc_retain};
use std::collections::HashMap;

struct Value {
    context: usize,
    ctx: *mut Ctx,
    r: Ref,
}

impl Drop for Value {
    fn drop(&mut self) {
        unsafe { Group::unprotect_soon((*self.ctx).group, self.r) };
        objc_release(self.context as Id);
    }
}

/// An autoreleased `JSValue` for a ref; nil without a value or context.
pub fn new_value(context: Id, r: Ref) -> Id {
    let ctx = ctx_of(context);
    if ctx.is_null() || r == 0 {
        return NIL;
    }
    unsafe { JSValueProtect(ctx, r) };
    auto(alloc_with_payload(get_class("JSValue"), Value { context: objc_retain(context) as usize, ctx, r }))
}

/// The ref inside a `JSValue` object.
pub fn ref_of(o: Id) -> Option<Ref> {
    unsafe { payload_ref::<Value>(o) }.map(|v| v.r)
}

/// The outcome of a script or call: exceptions are reported to the context and give undefined.
pub fn result(context: Id, r: Ref, exc: Ref) -> Id {
    if exc != 0 {
        report_exception(context, exc);
        return new_value(context, REF_UNDEFINED);
    }
    new_value(context, r)
}

/// Runs `f` on the parts of a `JSValue`, reporting the exception it leaves behind.
fn with<R>(this: Id, none: R, f: impl FnOnce(Id, *mut Ctx, Ref, *mut Ref) -> R) -> R {
    let Some(v) = (unsafe { payload_ref::<Value>(this) }) else { return none };
    let (context, c, r) = (v.context as Id, v.ctx, v.r);
    let _l = unsafe { enter(c) };
    let mut exc: Ref = 0;
    let out = f(context, c, r, &mut exc);
    if exc != 0 {
        report_exception(context, exc);
    }
    out
}

/// Creates a value with `f`, reporting its exception.
fn make(context: Id, f: impl FnOnce(*mut Ctx, *mut Ref) -> Ref) -> Id {
    let c = ctx_of(context);
    if c.is_null() {
        return NIL;
    }
    let _l = unsafe { enter(c) };
    let mut exc: Ref = 0;
    let r = f(c, &mut exc);
    result(context, r, exc)
}

// ----- creation -----

extern "C-unwind" fn with_object(_: Id, _: Sel, o: Id, context: Id) -> Id {
    make(context, |c, _| unsafe { to_js(context, c, o) })
}
extern "C-unwind" fn with_ref(_: Id, _: Sel, r: Ref, context: Id) -> Id {
    new_value(context, r)
}
extern "C-unwind" fn with_bool(_: Id, _: Sel, b: Bool, context: Id) -> Id {
    make(context, |c, _| unsafe { JSValueMakeBoolean(c, b) })
}
extern "C-unwind" fn with_int32(_: Id, _: Sel, i: i32, context: Id) -> Id {
    new_value(context, number(i as f64))
}
extern "C-unwind" fn with_uint32(_: Id, _: Sel, i: u32, context: Id) -> Id {
    new_value(context, number(i as f64))
}
// Floating-point arguments do not take up integer registers: the context is the first of those.
extern "C-unwind" fn with_double(_: Id, _: Sel, context: Id) -> Id {
    new_value(context, number(msg_f64(0, 0)))
}
extern "C-unwind" fn with_point(_: Id, _: Sel, context: Id) -> Id {
    make(context, |c, _| unsafe { convert::object_with(c, &[("x", msg_f64(0, 0)), ("y", msg_f64(1, 0))]) })
}
extern "C-unwind" fn with_size(_: Id, _: Sel, context: Id) -> Id {
    make(context, |c, _| unsafe { convert::object_with(c, &[("width", msg_f64(0, 0)), ("height", msg_f64(1, 0))]) })
}
extern "C-unwind" fn with_range(_: Id, _: Sel, location: usize, length: usize, context: Id) -> Id {
    make(context, |c, _| unsafe { convert::object_with(c, &[("location", location as f64), ("length", length as f64)]) })
}
extern "C-unwind" fn with_rect(_: Id, _: Sel, context: Id) -> Id {
    let [x, y, w, h] = msg_rect([0; 4]);
    make(context, |c, _| unsafe { convert::object_with(c, &[("x", x), ("y", y), ("width", w), ("height", h)]) })
}
extern "C-unwind" fn with_null(_: Id, _: Sel, context: Id) -> Id {
    new_value(context, REF_NULL)
}
extern "C-unwind" fn with_undefined(_: Id, _: Sel, context: Id) -> Id {
    new_value(context, REF_UNDEFINED)
}
extern "C-unwind" fn new_object(_: Id, _: Sel, context: Id) -> Id {
    make(context, |c, _| unsafe { convert::object_with(c, &[]) })
}
extern "C-unwind" fn new_array(_: Id, _: Sel, context: Id) -> Id {
    make(context, |c, e| unsafe { JSObjectMakeArray(c, 0, std::ptr::null(), e) })
}
extern "C-unwind" fn new_error(_: Id, _: Sel, message: Id, context: Id) -> Id {
    make(context, |c, e| unsafe { JSObjectMakeError(c, 1, &string(c, &text(message)), e) })
}
extern "C-unwind" fn new_regexp(_: Id, _: Sel, pattern: Id, flags: Id, context: Id) -> Id {
    make(context, |c, e| unsafe {
        let args = [string(c, &text(pattern)), string(c, &text(flags))];
        JSObjectMakeRegExp(c, 2, args.as_ptr(), e)
    })
}
extern "C-unwind" fn new_symbol(_: Id, _: Sel, description: Id, context: Id) -> Id {
    make(context, |c, _| unsafe {
        let s = JSStringCreateWithCFString(description);
        let r = JSValueMakeSymbol(c, s);
        JSStringRelease(s);
        r
    })
}

/// `executor` is `void (^)(JSValue *resolve, JSValue *reject)`; an exception it leaves in the
/// context rejects the promise.
extern "C-unwind" fn new_promise(_: Id, _: Sel, context: Id, executor: Id) -> Id {
    make(context, |c, e| unsafe {
        let (mut resolve, mut reject) = (0, 0);
        let p = JSObjectMakeDeferredPromise(c, &mut resolve, &mut reject, e);
        if p == 0 || executor.is_null() {
            return p;
        }
        let args = [resolve, reject];
        let mut thrown: Ref = 0;
        super::context::in_callback(c, resolve, REF_UNDEFINED, &args, &mut thrown, |context| {
            let invoke = (*(executor as *const BlockLiteral)).invoke as usize;
            call_c(invoke, &[executor as u64, new_value(context, resolve) as u64, new_value(context, reject) as u64]);
            0
        });
        if thrown != 0 {
            JSObjectCallAsFunction(c, reject, 0, 1, &thrown, e);
        }
        p
    })
}
fn settled(how: &'static std::ffi::CStr, value: Id, context: Id) -> Id {
    make(context, |c, e| unsafe {
        let v = to_js(context, c, value);
        give(c, helper(c, how, &mut [decode(v)]), e)
    })
}
extern "C-unwind" fn promise_resolved(_: Id, _: Sel, value: Id, context: Id) -> Id {
    settled(c"resolved", value, context)
}
extern "C-unwind" fn promise_rejected(_: Id, _: Sel, reason: Id, context: Id) -> Id {
    settled(c"rejected", reason, context)
}

// ----- conversion -----

extern "C-unwind" fn value_ref(this: Id, _: Sel) -> Ref {
    ref_of(this).unwrap_or(0)
}
extern "C-unwind" fn value_context(this: Id, _: Sel) -> Id {
    unsafe { payload_ref::<Value>(this) }.map_or(NIL, |v| v.context as Id)
}
extern "C-unwind" fn to_object(this: Id, _: Sel) -> Id {
    with(this, NIL, |_, c, r, e| unsafe { convert::to_objc(c, r, e) })
}
extern "C-unwind" fn to_object_of_class(this: Id, _: Sel, class: Id) -> Id {
    let o = to_object(this, std::ptr::null());
    if !o.is_null() && send_bool(o, "isKindOfClass:", &[class as usize]) { o } else { NIL }
}
extern "C-unwind" fn to_bool(this: Id, _: Sel) -> Bool {
    with(this, 0, |_, c, r, _| unsafe { (JS_ToBool((*c).q, decode(r)) > 0) as Bool })
}
extern "C-unwind" fn to_double(this: Id, _: Sel) -> f64 {
    with(this, f64::NAN, |_, c, r, e| unsafe { to_number(c, r, e) })
}
extern "C-unwind" fn to_int32(this: Id, _: Sel) -> i32 {
    with(this, 0, |_, c, r, e| unsafe { JSValueToInt32(c, r, e) })
}
extern "C-unwind" fn to_uint32(this: Id, _: Sel) -> u32 {
    to_int32(this, std::ptr::null()) as u32
}
extern "C-unwind" fn to_int64(this: Id, _: Sel) -> u64 {
    with(this, 0, |_, c, r, e| unsafe { to_u64(c, r, e) })
}
macro_rules! conversions {
    ($($name:ident $f:expr),*) => {$(
        extern "C-unwind" fn $name(this: Id, _: Sel) -> Id {
            with(this, NIL, |context, c, r, e| unsafe { $f(context, c, r, e) })
        }
    )*};
}
conversions!(
    to_number_object |_, c, r, e| convert::to_nsnumber(c, r, e),
    to_string |_, c, r, e| convert::to_nsstring(c, r, e),
    to_date |_, c, r, e| convert::to_nsdate(c, r, e),
    to_array |x, c, r, e| convert::to_class(x, c, r, Some("NSArray"), e),
    to_dictionary |x, c, r, e| convert::to_class(x, c, r, Some("NSDictionary"), e)
);
fn pair(this: Id, names: [&str; 2]) -> [f64; 2] {
    with(this, [f64::NAN; 2], |_, c, r, e| unsafe { convert::fields(c, r, names, e) })
}
extern "C-unwind" fn to_point(this: Id, _: Sel) -> NSPoint {
    let [x, y] = pair(this, ["x", "y"]);
    NSPoint { x, y }
}
extern "C-unwind" fn to_size(this: Id, _: Sel) -> NSSize {
    let [width, height] = pair(this, ["width", "height"]);
    NSSize { width, height }
}
extern "C-unwind" fn to_rect(this: Id, s: Sel) -> NSRect {
    let (p, z) = (to_point(this, s), to_size(this, s));
    NSRect::new(p.x, p.y, z.width, z.height)
}
extern "C-unwind" fn to_range(this: Id, _: Sel) -> NSRange {
    let [location, length] = pair(this, ["location", "length"]).map(|d| wrap_to_u32(d) as usize);
    NSRange { location, length }
}

macro_rules! tests {
    ($($name:ident $f:ident),*) => {$(
        extern "C-unwind" fn $name(this: Id, _: Sel) -> Bool {
            with(this, 0, |_, c, r, _| unsafe { $f(c, r) })
        }
    )*};
}
tests!(
    is_undefined JSValueIsUndefined, is_null JSValueIsNull, is_boolean JSValueIsBoolean, is_number JSValueIsNumber,
    is_string JSValueIsString, is_object_value JSValueIsObject, is_array JSValueIsArray, is_date JSValueIsDate,
    is_symbol JSValueIsSymbol, is_bigint JSValueIsBigInt
);
extern "C-unwind" fn is_equal(this: Id, _: Sel, o: Id) -> Bool {
    with(this, 0, |x, c, r, _| unsafe { JSValueIsStrictEqual(c, r, to_js(x, c, o)) })
}
extern "C-unwind" fn is_loosely_equal(this: Id, _: Sel, o: Id) -> Bool {
    with(this, 0, |x, c, r, e| unsafe { JSValueIsEqual(c, r, to_js(x, c, o), e) })
}
extern "C-unwind" fn is_instance_of(this: Id, _: Sel, o: Id) -> Bool {
    with(this, 0, |x, c, r, e| unsafe {
        let ctor = JSValueToObject(c, to_js(x, c, o), e);
        if ctor == 0 { 0 } else { JSValueIsInstanceOfConstructor(c, r, ctor, e) }
    })
}
extern "C-unwind" fn description(this: Id, s: Sel) -> Id {
    match ref_of(this).and_then(|r| unsafe { convert::unwrap(decode(r)) }) {
        Some(o) => send(o, "description", &[]),
        None => to_string(this, s),
    }
}

// ----- properties -----

fn get(this: Id, key: impl FnOnce(Id, *mut Ctx) -> Ref) -> Id {
    let Some(v) = (unsafe { payload_ref::<Value>(this) }) else { return NIL };
    let context = v.context as Id;
    let r = v.r;
    make(context, |c, e| unsafe {
        let o = JSValueToObject(c, r, e);
        if o == 0 { 0 } else { JSObjectGetPropertyForKey(c, o, key(context, c), e) }
    })
}
fn set(this: Id, value: Id, key: impl FnOnce(Id, *mut Ctx) -> Ref) {
    with(this, (), |x, c, r, e| unsafe {
        let o = JSValueToObject(c, r, e);
        if o != 0 {
            JSObjectSetPropertyForKey(c, o, key(x, c), to_js(x, c, value), 0, e);
        }
    })
}
extern "C-unwind" fn value_for_property(this: Id, _: Sel, key: Id) -> Id {
    get(this, |x, c| unsafe { convert::key(x, c, key) })
}
extern "C-unwind" fn set_value_for_property(this: Id, _: Sel, value: Id, key: Id) {
    set(this, value, |x, c| unsafe { convert::key(x, c, key) })
}
extern "C-unwind" fn value_at_index(this: Id, _: Sel, i: usize) -> Id {
    get(this, |_, _| number(i as f64))
}
extern "C-unwind" fn set_value_at_index(this: Id, _: Sel, value: Id, i: usize) {
    set(this, value, |_, _| number(i as f64))
}
extern "C-unwind" fn delete_property(this: Id, _: Sel, key: Id) -> Bool {
    with(this, 0, |x, c, r, e| unsafe {
        let o = JSValueToObject(c, r, e);
        if o == 0 { 0 } else { JSObjectDeletePropertyForKey(c, o, convert::key(x, c, key), e) }
    })
}
extern "C-unwind" fn has_property(this: Id, _: Sel, key: Id) -> Bool {
    with(this, 0, |x, c, r, e| unsafe {
        let o = JSValueToObject(c, r, e);
        if o == 0 { 0 } else { JSObjectHasPropertyForKey(c, o, convert::key(x, c, key), e) }
    })
}
extern "C-unwind" fn define_property(this: Id, _: Sel, key: Id, descriptor: Id) {
    with(this, (), |x, c, r, e| unsafe {
        let (k, d) = (convert::key(x, c, key), to_js(x, c, descriptor));
        if let Some(v) = ok(c, helper(c, c"defprop", &mut [decode(r), decode(k), decode(d)]), e) {
            free((*c).q, v);
        }
    })
}

// ----- calls -----

unsafe fn arguments(context: Id, c: *mut Ctx, rooted: &Rooted, array: Id) -> Vec<Ref> {
    array_items(array).into_iter().map(|a| rooted.add(unsafe { to_js(context, c, a) })).collect()
}
fn call(this: Id, args: Id, f: impl FnOnce(*mut Ctx, Ref, &[Ref], *mut Ref) -> Ref) -> Id {
    let Some(v) = (unsafe { payload_ref::<Value>(this) }) else { return NIL };
    let (context, r) = (v.context as Id, v.r);
    make(context, |c, e| unsafe {
        let rooted = Rooted::new(c);
        let args = arguments(context, c, &rooted, args);
        let o = JSValueToObject(c, r, e);
        if o == 0 { 0 } else { f(c, o, &args, e) }
    })
}
extern "C-unwind" fn call_with_arguments(this: Id, _: Sel, args: Id) -> Id {
    call(this, args, |c, f, a, e| unsafe { JSObjectCallAsFunction(c, f, 0, a.len(), a.as_ptr(), e) })
}
extern "C-unwind" fn construct_with_arguments(this: Id, _: Sel, args: Id) -> Id {
    call(this, args, |c, f, a, e| unsafe { JSObjectCallAsConstructor(c, f, a.len(), a.as_ptr(), e) })
}
extern "C-unwind" fn invoke_method(this: Id, _: Sel, name: Id, args: Id) -> Id {
    call(this, args, |c, o, a, e| unsafe {
        let s = JSStringCreateWithCFString(name);
        let f = JSObjectGetProperty(c, o, s, e);
        JSStringRelease(s);
        let f = if f == 0 { 0 } else { JSValueToObject(c, f, e) };
        if f == 0 || !is_object(decode(f)) { 0 } else { JSObjectCallAsFunction(c, f, o, a.len(), a.as_ptr(), e) }
    })
}

/// `extern NSString * const` property-descriptor keys.
pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    for (sym, key) in [
        ("_JSPropertyDescriptorWritableKey", "writable"),
        ("_JSPropertyDescriptorEnumerableKey", "enumerable"),
        ("_JSPropertyDescriptorConfigurableKey", "configurable"),
        ("_JSPropertyDescriptorValueKey", "value"),
        ("_JSPropertyDescriptorGetKey", "get"),
        ("_JSPropertyDescriptorSetKey", "set"),
    ] {
        syms.insert(sym, Box::leak(Box::new(constant_string(key) as usize)) as *const usize as usize);
    }
}

pub fn register() {
    let v = define_class::<Value>("JSValue", get_class("NSObject"));
    class_methods(v, &[
        ("valueWithObject:inContext:", with_object as _),
        ("valueWithJSValueRef:inContext:", with_ref as _),
        ("valueWithBool:inContext:", with_bool as _),
        ("valueWithDouble:inContext:", with_double as _),
        ("valueWithInt32:inContext:", with_int32 as _),
        ("valueWithUInt32:inContext:", with_uint32 as _),
        ("valueWithPoint:inContext:", with_point as _),
        ("valueWithSize:inContext:", with_size as _),
        ("valueWithRange:inContext:", with_range as _),
        ("valueWithRect:inContext:", with_rect as _),
        ("valueWithNullInContext:", with_null as _),
        ("valueWithUndefinedInContext:", with_undefined as _),
        ("valueWithNewObjectInContext:", new_object as _),
        ("valueWithNewArrayInContext:", new_array as _),
        ("valueWithNewErrorFromMessage:inContext:", new_error as _),
        ("valueWithNewRegularExpressionFromPattern:flags:inContext:", new_regexp as _),
        ("valueWithNewSymbolFromDescription:inContext:", new_symbol as _),
        ("valueWithNewPromiseInContext:fromExecutor:", new_promise as _),
        ("valueWithNewPromiseResolvedWithResult:inContext:", promise_resolved as _),
        ("valueWithNewPromiseRejectedWithReason:inContext:", promise_rejected as _),
    ]);
    methods(v, &[
        ("JSValueRef", value_ref as _),
        ("context", value_context as _),
        ("toObject", to_object as _),
        ("toObjectOfClass:", to_object_of_class as _),
        ("toBool", to_bool as _),
        ("toDouble", to_double as _),
        ("toInt32", to_int32 as _),
        ("toUInt32", to_uint32 as _),
        ("toInt64", to_int64 as _),
        ("toUInt64", to_int64 as _),
        ("toNumber", to_number_object as _),
        ("toString", to_string as _),
        ("toDate", to_date as _),
        ("toArray", to_array as _),
        ("toDictionary", to_dictionary as _),
        ("toPoint", to_point as _),
        ("toSize", to_size as _),
        ("toRect", to_rect as _),
        ("toRange", to_range as _),
        ("isUndefined", is_undefined as _),
        ("isNull", is_null as _),
        ("isBoolean", is_boolean as _),
        ("isNumber", is_number as _),
        ("isString", is_string as _),
        ("isObject", is_object_value as _),
        ("isArray", is_array as _),
        ("isDate", is_date as _),
        ("isSymbol", is_symbol as _),
        ("isBigInt", is_bigint as _),
        ("isEqualToObject:", is_equal as _),
        ("isEqualWithTypeCoercionToObject:", is_loosely_equal as _),
        ("isInstanceOf:", is_instance_of as _),
        ("description", description as _),
        ("valueForProperty:", value_for_property as _),
        ("setValue:forProperty:", set_value_for_property as _),
        ("deleteProperty:", delete_property as _),
        ("hasProperty:", has_property as _),
        ("defineProperty:descriptor:", define_property as _),
        ("valueAtIndex:", value_at_index as _),
        ("setValue:atIndex:", set_value_at_index as _),
        ("objectForKeyedSubscript:", value_for_property as _),
        ("setObject:forKeyedSubscript:", set_value_for_property as _),
        ("objectAtIndexedSubscript:", value_at_index as _),
        ("setObject:atIndexedSubscript:", set_value_at_index as _),
        ("callWithArguments:", call_with_arguments as _),
        ("constructWithArguments:", construct_with_arguments as _),
        ("invokeMethod:withArguments:", invoke_method as _),
    ]);
}
