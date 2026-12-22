//! JavaScriptCore C API: typed arrays and array buffers (`JSTypedArray.h`).

use super::engine::*;
use super::qjs::*;
use obuntu_abi_darwin::guest_call::call_c;
use std::collections::HashMap;
use std::ffi::{c_int, c_void};

const TYPE_NONE: c_int = 10;

/// `JSTypedArrayType` -> QuickJS's `JSTypedArrayEnum`.
fn quickjs_kind(t: c_int) -> Option<c_int> {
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

pub unsafe extern "C" fn JSValueGetTypedArrayType(c: *mut Ctx, v: Ref, exc: *mut Ref) -> c_int {
    unsafe {
        let x = decode(v);
        if !is_object(x) {
            return TYPE_NONE;
        }
        let _l = enter(c);
        ok(c, helper(c, c"ta", &mut [x]), exc).map_or(TYPE_NONE, |r| float_of(r) as c_int)
    }
}

pub unsafe extern "C" fn JSObjectMakeTypedArray(c: *mut Ctx, t: c_int, len: usize, exc: *mut Ref) -> Ref {
    unsafe {
        let _l = enter(c);
        let Some(k) = quickjs_kind(t) else { return 0 };
        give(c, JS_NewTypedArray((*c).q, 1, &mut [float64(len as f64)] as *mut JSValue, k), exc)
    }
}

struct Deallocator {
    f: usize,
    ctx: *mut c_void,
}

unsafe extern "C" fn free_app_bytes(_rt: *mut JSRuntime, opaque: *mut c_void, bytes: *mut c_void) {
    if !opaque.is_null() {
        let d = unsafe { Box::from_raw(opaque as *mut Deallocator) };
        call_c(d.f, &[bytes as u64, d.ctx as u64]);
    }
}

/// An array buffer over the app's memory, handed back to `dealloc` when it is collected.
unsafe fn buffer_over(c: *mut Ctx, bytes: *mut c_void, len: usize, dealloc: usize, ctx: *mut c_void) -> JSValue {
    let d = if dealloc == 0 { std::ptr::null_mut() } else { Box::into_raw(Box::new(Deallocator { f: dealloc, ctx })) };
    unsafe { JS_NewArrayBuffer((*c).q, bytes as *mut u8, len, Some(free_app_bytes), d as *mut c_void, 0) }
}

unsafe fn array_over(c: *mut Ctx, t: c_int, buffer: JSValue, range: Option<(usize, usize)>, exc: *mut Ref) -> Ref {
    let Some(k) = quickjs_kind(t) else { return 0 };
    let mut args = vec![buffer];
    if let Some((offset, len)) = range {
        args.extend([float64(offset as f64), float64(len as f64)]);
    }
    unsafe { give(c, JS_NewTypedArray((*c).q, args.len() as c_int, args.as_mut_ptr(), k), exc) }
}

pub unsafe extern "C" fn JSObjectMakeTypedArrayWithBytesNoCopy(
    c: *mut Ctx, t: c_int, bytes: *mut c_void, len: usize, dealloc: usize, dctx: *mut c_void, exc: *mut Ref,
) -> Ref {
    unsafe {
        let _l = enter(c);
        let Some(b) = ok(c, buffer_over(c, bytes, len, dealloc, dctx), exc) else { return 0 };
        let r = array_over(c, t, b, None, exc);
        free((*c).q, b);
        r
    }
}
pub unsafe extern "C" fn JSObjectMakeTypedArrayWithArrayBuffer(c: *mut Ctx, t: c_int, buffer: Ref, exc: *mut Ref) -> Ref {
    unsafe {
        let _l = enter(c);
        array_over(c, t, decode(buffer), None, exc)
    }
}
pub unsafe extern "C" fn JSObjectMakeTypedArrayWithArrayBufferAndOffset(
    c: *mut Ctx, t: c_int, buffer: Ref, offset: usize, len: usize, exc: *mut Ref,
) -> Ref {
    unsafe {
        let _l = enter(c);
        array_over(c, t, decode(buffer), Some((offset, len)), exc)
    }
}
pub unsafe extern "C" fn JSObjectMakeArrayBufferWithBytesNoCopy(
    c: *mut Ctx, bytes: *mut c_void, len: usize, dealloc: usize, dctx: *mut c_void, exc: *mut Ref,
) -> Ref {
    unsafe {
        let _l = enter(c);
        give(c, buffer_over(c, bytes, len, dealloc, dctx), exc)
    }
}

#[derive(Default)]
struct View {
    bytes: usize,
    offset: usize,
    byte_len: usize,
    element: usize,
    buffer: Ref,
}

/// Where a typed array's elements are; all zero (and an exception) for anything else.
unsafe fn view(c: *mut Ctx, o: Ref, exc: *mut Ref) -> View {
    unsafe {
        let _l = enter(c);
        let q = (*c).q;
        let mut v = View::default();
        let b = JS_GetTypedArrayBuffer(q, decode(o), &mut v.offset, &mut v.byte_len, &mut v.element);
        let Some(b) = ok(c, b, exc) else { return View::default() };
        let mut size = 0;
        let base = JS_GetArrayBuffer(q, &mut size, b);
        if base.is_null() && size != 0 {
            take_exception(c, exc); // detached
        } else if !base.is_null() {
            v.bytes = base as usize + v.offset;
        }
        v.buffer = grp(c).wrap(b);
        v
    }
}

pub unsafe extern "C" fn JSObjectGetTypedArrayBytesPtr(c: *mut Ctx, o: Ref, exc: *mut Ref) -> *mut c_void {
    unsafe { view(c, o, exc) }.bytes as *mut c_void
}
pub unsafe extern "C" fn JSObjectGetTypedArrayLength(c: *mut Ctx, o: Ref, exc: *mut Ref) -> usize {
    let v = unsafe { view(c, o, exc) };
    v.byte_len / v.element.max(1)
}
pub unsafe extern "C" fn JSObjectGetTypedArrayByteLength(c: *mut Ctx, o: Ref, exc: *mut Ref) -> usize {
    unsafe { view(c, o, exc) }.byte_len
}
pub unsafe extern "C" fn JSObjectGetTypedArrayByteOffset(c: *mut Ctx, o: Ref, exc: *mut Ref) -> usize {
    unsafe { view(c, o, exc) }.offset
}
pub unsafe extern "C" fn JSObjectGetTypedArrayBuffer(c: *mut Ctx, o: Ref, exc: *mut Ref) -> Ref {
    unsafe { view(c, o, exc) }.buffer
}

unsafe fn buffer_bytes(c: *mut Ctx, o: Ref, exc: *mut Ref) -> (*mut u8, usize) {
    unsafe {
        let _l = enter(c);
        let mut size = 0;
        let p = JS_GetArrayBuffer((*c).q, &mut size, decode(o));
        if p.is_null() && JS_HasException((*c).q) != 0 {
            take_exception(c, exc);
            return (p, 0);
        }
        (p, size)
    }
}
pub unsafe extern "C" fn JSObjectGetArrayBufferBytesPtr(c: *mut Ctx, o: Ref, exc: *mut Ref) -> *mut c_void {
    unsafe { buffer_bytes(c, o, exc) }.0 as *mut c_void
}
pub unsafe extern "C" fn JSObjectGetArrayBufferByteLength(c: *mut Ctx, o: Ref, exc: *mut Ref) -> usize {
    unsafe { buffer_bytes(c, o, exc) }.1
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    export!(
        syms, JSValueGetTypedArrayType, JSObjectMakeTypedArray, JSObjectMakeTypedArrayWithBytesNoCopy,
        JSObjectMakeTypedArrayWithArrayBuffer, JSObjectMakeTypedArrayWithArrayBufferAndOffset,
        JSObjectMakeArrayBufferWithBytesNoCopy, JSObjectGetTypedArrayBytesPtr, JSObjectGetTypedArrayLength,
        JSObjectGetTypedArrayByteLength, JSObjectGetTypedArrayByteOffset, JSObjectGetTypedArrayBuffer,
        JSObjectGetArrayBufferBytesPtr, JSObjectGetArrayBufferByteLength,
    );
}
