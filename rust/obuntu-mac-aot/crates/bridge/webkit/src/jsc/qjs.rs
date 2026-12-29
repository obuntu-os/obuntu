//! Hand-written FFI for QuickJS (Ubuntu package libquickjs, `libquickjs.a`, 64-bit non-NaN-boxed
//! values). Only what the JavaScriptCore layer needs. The `static inline` helpers of quickjs.h
//! (`JS_NewInt32`, `JS_FreeValue`, `JS_GetProperty` ...) are reimplemented here.
#![allow(non_camel_case_types, non_snake_case, dead_code, clippy::missing_safety_doc)]

use std::ffi::{c_char, c_int, c_void};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct JSValue {
    pub u: u64,
    pub tag: i64,
}

pub const TAG_BIG_INT: i64 = -9;
pub const TAG_SYMBOL: i64 = -8;
pub const TAG_STRING: i64 = -7;
pub const TAG_STRING_ROPE: i64 = -6;
pub const TAG_OBJECT: i64 = -1;
pub const TAG_INT: i64 = 0;
pub const TAG_BOOL: i64 = 1;
pub const TAG_NULL: i64 = 2;
pub const TAG_UNDEFINED: i64 = 3;
pub const TAG_UNINITIALIZED: i64 = 4;
pub const TAG_EXCEPTION: i64 = 6;
pub const TAG_SHORT_BIG_INT: i64 = 7;
pub const TAG_FLOAT64: i64 = 8;

pub const UNDEFINED: JSValue = JSValue { u: 0, tag: TAG_UNDEFINED };
pub const NULL: JSValue = JSValue { u: 0, tag: TAG_NULL };
pub const FALSE: JSValue = JSValue { u: 0, tag: TAG_BOOL };
pub const TRUE: JSValue = JSValue { u: 1, tag: TAG_BOOL };
pub const EXCEPTION: JSValue = JSValue { u: 0, tag: TAG_EXCEPTION };

pub type JSAtom = u32;
pub type JSClassID = u32;
pub enum JSRuntime {}
pub enum JSContext {}

pub const PROP_CONFIGURABLE: c_int = 1;
pub const PROP_WRITABLE: c_int = 2;
pub const PROP_ENUMERABLE: c_int = 4;
pub const PROP_C_W_E: c_int = 7;
pub const PROP_THROW: c_int = 1 << 14;
pub const GPN_STRING: c_int = 1;
pub const GPN_SYMBOL: c_int = 2;
pub const GPN_ENUM_ONLY: c_int = 1 << 4;
pub const EVAL_GLOBAL: c_int = 0;
pub const EVAL_COMPILE_ONLY: c_int = 1 << 5;
pub const CALL_FLAG_CONSTRUCTOR: c_int = 1;

#[repr(C)]
pub struct JSPropertyEnum {
    pub is_enumerable: c_int,
    pub atom: JSAtom,
}

#[repr(C)]
pub struct JSPropertyDescriptor {
    pub flags: c_int,
    pub value: JSValue,
    pub getter: JSValue,
    pub setter: JSValue,
}

pub type JSClassFinalizer = unsafe extern "C" fn(rt: *mut JSRuntime, val: JSValue);
pub type JSClassCall =
    unsafe extern "C" fn(ctx: *mut JSContext, func: JSValue, this: JSValue, argc: c_int, argv: *mut JSValue, flags: c_int) -> JSValue;
pub type JSFreeArrayBufferData = unsafe extern "C" fn(rt: *mut JSRuntime, opaque: *mut c_void, ptr: *mut c_void);

#[repr(C)]
pub struct JSClassExoticMethods {
    pub get_own_property: Option<unsafe extern "C" fn(*mut JSContext, *mut JSPropertyDescriptor, JSValue, JSAtom) -> c_int>,
    pub get_own_property_names:
        Option<unsafe extern "C" fn(*mut JSContext, *mut *mut JSPropertyEnum, *mut u32, JSValue) -> c_int>,
    pub delete_property: Option<unsafe extern "C" fn(*mut JSContext, JSValue, JSAtom) -> c_int>,
    pub define_own_property:
        Option<unsafe extern "C" fn(*mut JSContext, JSValue, JSAtom, JSValue, JSValue, JSValue, c_int) -> c_int>,
    pub has_property: Option<unsafe extern "C" fn(*mut JSContext, JSValue, JSAtom) -> c_int>,
    pub get_property: Option<unsafe extern "C" fn(*mut JSContext, JSValue, JSAtom, JSValue) -> JSValue>,
    pub set_property: Option<unsafe extern "C" fn(*mut JSContext, JSValue, JSAtom, JSValue, JSValue, c_int) -> c_int>,
    pub get_prototype: Option<unsafe extern "C" fn(*mut JSContext, JSValue) -> JSValue>,
    pub set_prototype: Option<unsafe extern "C" fn(*mut JSContext, JSValue, JSValue) -> c_int>,
    pub is_extensible: Option<unsafe extern "C" fn(*mut JSContext, JSValue) -> c_int>,
    pub prevent_extensions: Option<unsafe extern "C" fn(*mut JSContext, JSValue) -> c_int>,
}

#[repr(C)]
pub struct JSClassDef {
    pub class_name: *const c_char,
    pub finalizer: Option<JSClassFinalizer>,
    pub gc_mark: Option<unsafe extern "C" fn(*mut JSRuntime, JSValue, JSMarkFunc)>,
    pub call: Option<JSClassCall>,
    pub exotic: *mut JSClassExoticMethods,
}

extern "C" {
    pub fn JS_NewRuntime() -> *mut JSRuntime;
    pub fn JS_FreeRuntime(rt: *mut JSRuntime);
    pub fn JS_SetMemoryLimit(rt: *mut JSRuntime, limit: usize);
    pub fn JS_SetMaxStackSize(rt: *mut JSRuntime, size: usize);
    pub fn JS_UpdateStackTop(rt: *mut JSRuntime);
    pub fn JS_RunGC(rt: *mut JSRuntime);
    pub fn JS_NewContext(rt: *mut JSRuntime) -> *mut JSContext;
    pub fn JS_FreeContext(ctx: *mut JSContext);
    pub fn JS_GetRuntime(ctx: *mut JSContext) -> *mut JSRuntime;
    pub fn JS_SetContextOpaque(ctx: *mut JSContext, opaque: *mut c_void);
    pub fn JS_GetContextOpaque(ctx: *mut JSContext) -> *mut c_void;
    pub fn JS_ExecutePendingJob(rt: *mut JSRuntime, pctx: *mut *mut JSContext) -> c_int;
    pub fn JS_IsJobPending(rt: *mut JSRuntime) -> c_int;

    pub fn JS_NewClassID(pclass_id: *mut JSClassID) -> JSClassID;
    pub fn JS_NewClass(rt: *mut JSRuntime, class_id: JSClassID, def: *const JSClassDef) -> c_int;
    pub fn JS_IsRegisteredClass(rt: *mut JSRuntime, class_id: JSClassID) -> c_int;
    pub fn JS_GetClassID(v: JSValue) -> JSClassID;
    pub fn JS_SetOpaque(obj: JSValue, opaque: *mut c_void);
    pub fn JS_GetOpaque(obj: JSValue, class_id: JSClassID) -> *mut c_void;
    pub fn JS_GetAnyOpaque(obj: JSValue, class_id: *mut JSClassID) -> *mut c_void;
    pub fn JS_NewObjectProtoClass(ctx: *mut JSContext, proto: JSValue, class_id: JSClassID) -> JSValue;
    pub fn JS_NewObject(ctx: *mut JSContext) -> JSValue;
    pub fn JS_NewObjectProto(ctx: *mut JSContext, proto: JSValue) -> JSValue;
    pub fn JS_SetConstructorBit(ctx: *mut JSContext, func: JSValue, val: c_int) -> c_int;

    pub fn __JS_FreeValue(ctx: *mut JSContext, v: JSValue);
    pub fn __JS_FreeValueRT(rt: *mut JSRuntime, v: JSValue);
    pub fn JS_FreeAtom(ctx: *mut JSContext, a: JSAtom);
    pub fn JS_DupAtom(ctx: *mut JSContext, a: JSAtom) -> JSAtom;
    pub fn JS_NewAtomLen(ctx: *mut JSContext, s: *const c_char, len: usize) -> JSAtom;
    pub fn JS_NewAtomUInt32(ctx: *mut JSContext, n: u32) -> JSAtom;
    pub fn JS_AtomToValue(ctx: *mut JSContext, a: JSAtom) -> JSValue;
    pub fn JS_AtomToString(ctx: *mut JSContext, a: JSAtom) -> JSValue;
    pub fn JS_ValueToAtom(ctx: *mut JSContext, v: JSValue) -> JSAtom;

    pub fn JS_Throw(ctx: *mut JSContext, obj: JSValue) -> JSValue;
    pub fn JS_GetException(ctx: *mut JSContext) -> JSValue;
    pub fn JS_HasException(ctx: *mut JSContext) -> c_int;
    pub fn JS_IsError(ctx: *mut JSContext, v: JSValue) -> c_int;
    pub fn JS_NewError(ctx: *mut JSContext) -> JSValue;
    pub fn JS_ThrowTypeError(ctx: *mut JSContext, fmt: *const c_char, ...) -> JSValue;

    pub fn JS_ToBool(ctx: *mut JSContext, v: JSValue) -> c_int;
    pub fn JS_ToFloat64(ctx: *mut JSContext, pres: *mut f64, v: JSValue) -> c_int;
    pub fn JS_ToString(ctx: *mut JSContext, v: JSValue) -> JSValue;
    pub fn JS_ToCStringLen2(ctx: *mut JSContext, plen: *mut usize, v: JSValue, cesu8: c_int) -> *const c_char;
    pub fn JS_FreeCString(ctx: *mut JSContext, p: *const c_char);
    pub fn JS_NewStringLen(ctx: *mut JSContext, s: *const c_char, len: usize) -> JSValue;
    pub fn JS_NewBigInt64(ctx: *mut JSContext, v: i64) -> JSValue;
    pub fn JS_NewBigUint64(ctx: *mut JSContext, v: u64) -> JSValue;
    pub fn JS_StrictEq(ctx: *mut JSContext, a: JSValue, b: JSValue) -> c_int;
    pub fn JS_SameValue(ctx: *mut JSContext, a: JSValue, b: JSValue) -> c_int;

    pub fn JS_GetPropertyInternal(ctx: *mut JSContext, obj: JSValue, prop: JSAtom, receiver: JSValue, throw_ref: c_int) -> JSValue;
    pub fn JS_GetPropertyStr(ctx: *mut JSContext, obj: JSValue, prop: *const c_char) -> JSValue;
    pub fn JS_GetPropertyUint32(ctx: *mut JSContext, obj: JSValue, idx: u32) -> JSValue;
    pub fn JS_SetPropertyInternal(ctx: *mut JSContext, obj: JSValue, prop: JSAtom, val: JSValue, this: JSValue, flags: c_int) -> c_int;
    pub fn JS_SetPropertyUint32(ctx: *mut JSContext, obj: JSValue, idx: u32, val: JSValue) -> c_int;
    pub fn JS_SetPropertyStr(ctx: *mut JSContext, obj: JSValue, prop: *const c_char, val: JSValue) -> c_int;
    pub fn JS_HasProperty(ctx: *mut JSContext, obj: JSValue, prop: JSAtom) -> c_int;
    pub fn JS_DeleteProperty(ctx: *mut JSContext, obj: JSValue, prop: JSAtom, flags: c_int) -> c_int;
    pub fn JS_DefinePropertyValue(ctx: *mut JSContext, obj: JSValue, prop: JSAtom, val: JSValue, flags: c_int) -> c_int;
    pub fn JS_DefinePropertyGetSet(ctx: *mut JSContext, obj: JSValue, prop: JSAtom, getter: JSValue, setter: JSValue, flags: c_int) -> c_int;
    pub fn JS_GetOwnProperty(ctx: *mut JSContext, desc: *mut JSPropertyDescriptor, obj: JSValue, prop: JSAtom) -> c_int;
    pub fn JS_GetOwnPropertyNames(ctx: *mut JSContext, ptab: *mut *mut JSPropertyEnum, plen: *mut u32, obj: JSValue, flags: c_int) -> c_int;
    pub fn JS_SetPrototype(ctx: *mut JSContext, obj: JSValue, proto: JSValue) -> c_int;
    pub fn JS_GetPrototype(ctx: *mut JSContext, v: JSValue) -> JSValue;
    pub fn JS_IsInstanceOf(ctx: *mut JSContext, v: JSValue, ctor: JSValue) -> c_int;
    pub fn JS_IsFunction(ctx: *mut JSContext, v: JSValue) -> c_int;
    pub fn JS_IsConstructor(ctx: *mut JSContext, v: JSValue) -> c_int;
    pub fn JS_IsArray(ctx: *mut JSContext, v: JSValue) -> c_int;
    pub fn JS_NewArray(ctx: *mut JSContext) -> JSValue;
    pub fn JS_NewDate(ctx: *mut JSContext, ms: f64) -> JSValue;
    pub fn JS_GetGlobalObject(ctx: *mut JSContext) -> JSValue;

    pub fn JS_Call(ctx: *mut JSContext, func: JSValue, this: JSValue, argc: c_int, argv: *mut JSValue) -> JSValue;
    pub fn JS_CallConstructor(ctx: *mut JSContext, func: JSValue, argc: c_int, argv: *mut JSValue) -> JSValue;
    pub fn JS_Eval(ctx: *mut JSContext, input: *const c_char, len: usize, filename: *const c_char, flags: c_int) -> JSValue;
    pub fn JS_EvalThis(ctx: *mut JSContext, this: JSValue, input: *const c_char, len: usize, filename: *const c_char, flags: c_int) -> JSValue;
    pub fn JS_ParseJSON(ctx: *mut JSContext, buf: *const c_char, len: usize, filename: *const c_char) -> JSValue;
    pub fn JS_JSONStringify(ctx: *mut JSContext, obj: JSValue, replacer: JSValue, space: JSValue) -> JSValue;

    pub fn JS_NewArrayBuffer(ctx: *mut JSContext, buf: *mut u8, len: usize, free_func: Option<JSFreeArrayBufferData>, opaque: *mut c_void, shared: c_int) -> JSValue;
    pub fn JS_NewArrayBufferCopy(ctx: *mut JSContext, buf: *const u8, len: usize) -> JSValue;
    pub fn JS_GetArrayBuffer(ctx: *mut JSContext, psize: *mut usize, obj: JSValue) -> *mut u8;
    pub fn JS_NewTypedArray(ctx: *mut JSContext, argc: c_int, argv: *mut JSValue, kind: c_int) -> JSValue;
    pub fn JS_GetTypedArrayBuffer(ctx: *mut JSContext, obj: JSValue, off: *mut usize, len: *mut usize, bpe: *mut usize) -> JSValue;
    pub fn JS_NewPromiseCapability(ctx: *mut JSContext, resolving_funcs: *mut JSValue) -> JSValue;
    pub fn js_free(ctx: *mut JSContext, p: *mut c_void);
    pub fn js_malloc(ctx: *mut JSContext, size: usize) -> *mut c_void;

    pub fn JS_SetRuntimeOpaque(rt: *mut JSRuntime, opaque: *mut c_void);
    pub fn JS_GetRuntimeOpaque(rt: *mut JSRuntime) -> *mut c_void;
    pub fn JS_MarkValue(rt: *mut JSRuntime, v: JSValue, mark: JSMarkFunc);
    pub fn JS_ComputeMemoryUsage(rt: *mut JSRuntime, usage: *mut JSMemoryUsage);
    pub fn JS_ToBigInt64(ctx: *mut JSContext, out: *mut i64, v: JSValue) -> c_int;
}

/// `JS_MarkFunc`, handed to `gc_mark` hooks and passed on to `JS_MarkValue`.
pub type JSMarkFunc = *mut c_void;

/// `JSMemoryUsage`: 26 `int64_t` counters, of which only the live object count is read.
#[repr(C)]
#[derive(Default)]
pub struct JSMemoryUsage {
    head: [i64; 9],
    pub obj_count: i64,
    tail: [i64; 16],
}

// ----- inline helpers from quickjs.h -----

#[inline]
pub fn has_ref(v: JSValue) -> bool {
    (v.tag as i32 as u32) >= (TAG_BIG_INT as i32 as u32)
}
#[inline]
pub unsafe fn free(ctx: *mut JSContext, v: JSValue) {
    unsafe {
        if has_ref(v) {
            let rc = v.u as *mut i32;
            *rc -= 1;
            if *rc <= 0 {
                __JS_FreeValue(ctx, v);
            }
        }
    }
}
#[inline]
pub unsafe fn free_rt(rt: *mut JSRuntime, v: JSValue) {
    unsafe {
        if has_ref(v) {
            let rc = v.u as *mut i32;
            *rc -= 1;
            if *rc <= 0 {
                __JS_FreeValueRT(rt, v);
            }
        }
    }
}
#[inline]
pub unsafe fn dup(v: JSValue) -> JSValue {
    unsafe {
        if has_ref(v) {
            *(v.u as *mut i32) += 1;
        }
        v
    }
}
#[inline]
pub fn int32(i: i32) -> JSValue {
    JSValue { u: i as u32 as u64, tag: TAG_INT }
}
#[inline]
pub fn boolean(b: bool) -> JSValue {
    JSValue { u: b as u64, tag: TAG_BOOL }
}
#[inline]
pub fn float64(d: f64) -> JSValue {
    let i = d as i32;
    if d >= i32::MIN as f64 && d <= i32::MAX as f64 && (i as f64).to_bits() == d.to_bits() {
        return int32(i);
    }
    JSValue { u: d.to_bits(), tag: TAG_FLOAT64 }
}
#[inline]
pub fn is_exception(v: JSValue) -> bool {
    v.tag == TAG_EXCEPTION
}
#[inline]
pub fn is_object(v: JSValue) -> bool {
    v.tag == TAG_OBJECT
}
#[inline]
pub fn is_string(v: JSValue) -> bool {
    v.tag == TAG_STRING || v.tag == TAG_STRING_ROPE
}
#[inline]
pub fn is_undefined(v: JSValue) -> bool {
    v.tag == TAG_UNDEFINED
}
#[inline]
pub fn is_null(v: JSValue) -> bool {
    v.tag == TAG_NULL
}
#[inline]
pub fn is_number(v: JSValue) -> bool {
    v.tag == TAG_INT || v.tag == TAG_FLOAT64
}
#[inline]
pub fn is_bigint(v: JSValue) -> bool {
    v.tag == TAG_BIG_INT || v.tag == TAG_SHORT_BIG_INT
}
#[inline]
pub fn float_of(v: JSValue) -> f64 {
    if v.tag == TAG_INT {
        v.u as u32 as i32 as f64
    } else {
        f64::from_bits(v.u)
    }
}
#[inline]
pub fn ptr_value(tag: i64, p: u64) -> JSValue {
    JSValue { u: p, tag }
}
/// The runtime pointer behind an object value (identity key).
#[inline]
pub fn ident(v: JSValue) -> u64 {
    v.u
}
#[inline]
pub unsafe fn get_property(ctx: *mut JSContext, obj: JSValue, atom: JSAtom) -> JSValue {
    unsafe {
        JS_GetPropertyInternal(ctx, obj, atom, obj, 0)
    }
}
#[inline]
pub unsafe fn set_property(ctx: *mut JSContext, obj: JSValue, atom: JSAtom, val: JSValue) -> c_int {
    unsafe {
        JS_SetPropertyInternal(ctx, obj, atom, val, obj, PROP_THROW)
    }
}
/// The `JS_FreePropertyEnum` helper.
pub unsafe fn free_property_enum(ctx: *mut JSContext, tab: *mut JSPropertyEnum, len: u32) {
    unsafe {
        if tab.is_null() {
            return;
        }
        for i in 0..len as usize {
            JS_FreeAtom(ctx, (*tab.add(i)).atom);
        }
        js_free(ctx, tab as *mut c_void);
    }
}
