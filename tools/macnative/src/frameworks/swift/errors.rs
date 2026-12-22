//! Swift error boxes (`SwiftError`) and `Error` <-> `NSError` toll-free bridging.
//!
//! A native Swift error box is a heap object whose `isa` is `_SwiftNativeNSError`
//! (a subclass of `NSError` that uses Swift reference counting):
//!   +0  isa = _SwiftNativeNSError
//!   +8  refCounts (Swift inline/side-table word)
//!   +16 concrete type metadata (`*const Metadata`)
//!   +24 `Swift.Error` witness table (`*const WitnessTable`)
//!   +32 (aligned to type alignment) boxed Swift error value
//!
//! Because `_SwiftNativeNSError` subclasses `NSError`, any Swift error box can
//! be passed straight into Objective-C as an `NSError *`, and any existing
//! `NSError *` can be held directly in a Swift `any Error` existential.

#![allow(non_snake_case, dead_code)]

use super::abi::{self, fatal, rd64, wr64};
use super::{heap, interop, metadata};
use crate::frameworks::objc;
use std::sync::OnceLock;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ErrorPair {
    pub error: u64,
    pub value: u64,
}

/// Offset of the boxed error value inside a `SwiftError` object.
#[inline]
pub fn error_value_offset(ty: u64) -> usize {
    let am = metadata::align_mask_of(ty);
    (32 + am) & !am
}

/// Concrete type stored inside a native `SwiftError` box.
#[inline]
pub fn box_type(err: u64) -> u64 {
    rd64(err + 16)
}

/// `Error` witness table stored inside a native `SwiftError` box.
#[inline]
pub fn box_witness_table(err: u64) -> u64 {
    rd64(err + 24)
}

/// Address of the boxed value inside a native `SwiftError` box.
#[inline]
pub fn box_value_ptr(err: u64) -> u64 {
    let ty = box_type(err);
    err + error_value_offset(ty) as u64
}

/// True when `err` is a runtime-allocated native `SwiftError` box rather than
/// a plain Objective-C `NSError`.
#[inline]
pub fn is_native_error_box(err: u64) -> bool {
    if err < 4096 || (err & heap::OBJC_TAG_BITS) != 0 {
        return false;
    }
    let isa = rd64(err);
    isa == native_nserror_class() || isa == error_box_metadata()
}

// ---------------------------------------------------------------- _SwiftNativeNSError ObjC class & metadata

extern "C" fn err_retain(this: u64, _cmd: u64) -> u64 {
    heap::swift_retain(this)
}
extern "C" fn err_release(this: u64, _cmd: u64) {
    heap::swift_release(this);
}
extern "C" fn err_autorelease(this: u64, _cmd: u64) -> u64 {
    objc::push_autorelease(this)
}
extern "C" fn err_domain(this: u64, _cmd: u64) -> u64 {
    if is_native_error_box(this) {
        let ty = box_type(this);
        let name = super::generic::type_name(ty, true);
        let dom = if name.is_empty() { "Swift.Error".to_string() } else { name };
        return crate::frameworks::corefoundation::cf::bridge::str_new(&dom, false) as u64;
    }
    0
}
extern "C" fn err_code(this: u64, _cmd: u64) -> u64 {
    if is_native_error_box(this) {
        // For enum errors with a 1-byte tag, expose the tag as the NSError code.
        let ty = box_type(this);
        if metadata::kind(ty) == metadata::K_ENUM {
            return metadata::vwt_get_enum_tag(ty, box_value_ptr(this)) as u64;
        }
    }
    1
}
extern "C" fn err_user_info(_this: u64, _cmd: u64) -> u64 {
    unsafe { objc::msg_send(objc::class_by_name("NSDictionary"), "dictionary", &[]) }
}
extern "C" fn err_localized_desc(this: u64, _cmd: u64) -> u64 {
    err_domain(this, 0)
}

extern "C" fn error_box_destroy_body(f: &mut abi::Frame) {
    let err = f.self_;
    let ty = box_type(err);
    if ty != 0 {
        metadata::vwt_destroy(ty, box_value_ptr(err));
    }
    heap::swift_deallocObject(err, 0, 0);
}
crate::swift_entry!(obuntu_swift_error_destroy, error_box_destroy_body);

/// Metadata pointer with the heap destroyer at `-16` and VWT at `-8`.
pub fn error_box_metadata() -> u64 {
    static M: OnceLock<u64> = OnceLock::new();
    *M.get_or_init(|| {
        let full = super::arena::alloc(16 + 80, 16);
        wr64(full, crate::entry_addr!(obuntu_swift_error_destroy));
        wr64(full + 8, metadata::builtins().native);
        let md = full + 16;
        let ns_err = objc::class_by_name("NSError");
        let meta = objc::class_metaclass(if ns_err != 0 { ns_err } else { objc::nsobject() });
        wr64(md, meta);
        wr64(md + 8, ns_err);
        wr64(md + 32, 2); // Swift class bit
        wr64(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING as u64);
        wr64(md + 48, 32);
        objc::register_external_class(md, meta, if ns_err != 0 { ns_err } else { objc::nsobject() }, "_SwiftNativeNSError", 32, false);
        objc::replace_method(md, "retain", err_retain as *const () as u64, "@@:", false);
        objc::replace_method(md, "release", err_release as *const () as u64, "v@:", false);
        objc::replace_method(md, "autorelease", err_autorelease as *const () as u64, "@@:", false);
        objc::replace_method(md, "domain", err_domain as *const () as u64, "@@:", false);
        objc::replace_method(md, "code", err_code as *const () as u64, "q@:", false);
        objc::replace_method(md, "userInfo", err_user_info as *const () as u64, "@@:", false);
        objc::replace_method(md, "localizedDescription", err_localized_desc as *const () as u64, "@@:", false);
        md
    })
}

pub fn native_nserror_class() -> u64 {
    error_box_metadata()
}

// ---------------------------------------------------------------- Runtime entry points

/// `swift_allocError(type, errorConformance, initialValue, isTake) -> (error, valuePtr)`
pub extern "C" fn swift_allocError(ty: u64, wt: u64, initial_value: u64, is_take: u8) -> ErrorPair {
    let vwt = metadata::vwt_of(ty);
    let size = metadata::vwt_size(vwt);
    let am = metadata::vwt_align_mask(vwt);
    let off = (32 + am) & !am;
    let obj = heap::swift_allocObject(error_box_metadata(), off + size, am.max(7));
    wr64(obj + 16, ty);
    wr64(obj + 24, wt);
    let val_ptr = obj + off as u64;
    if initial_value != 0 {
        if is_take != 0 {
            metadata::vwt_init_with_take(ty, val_ptr, initial_value);
        } else {
            metadata::vwt_init_with_copy(ty, val_ptr, initial_value);
        }
    }
    ErrorPair { error: obj, value: val_ptr }
}

/// `swift_deallocError(error, type)`: free an uninitialized error box without
/// running the value destructor.
pub extern "C" fn swift_deallocError(err: u64, _ty: u64) {
    if err != 0 {
        heap::swift_deallocObject(err, 0, 0);
    }
}

/// `swift_errorRetain(error) -> error`
pub extern "C" fn swift_errorRetain(err: u64) -> u64 {
    if err == 0 {
        return 0;
    }
    if is_native_error_box(err) {
        heap::swift_retain(err)
    } else {
        interop::objc_retain(err)
    }
}

/// `swift_errorRelease(error)`
pub extern "C" fn swift_errorRelease(err: u64) {
    if err == 0 {
        return;
    }
    if is_native_error_box(err) {
        heap::swift_release(err);
    } else {
        interop::objc_release(err);
    }
}

/// `swift_getErrorValue(errorObject, scratch, out)`
/// `out` is a 3-word struct `{ value: *const (), type: *const Metadata, witnessTable: *const WitnessTable }`.
pub extern "C" fn swift_getErrorValue(err: u64, scratch: u64, out: u64) {
    if err == 0 || out == 0 {
        return;
    }
    if is_native_error_box(err) {
        let ty = box_type(err);
        let wt = box_witness_table(err);
        wr64(out, box_value_ptr(err));
        wr64(out + 8, ty);
        wr64(out + 16, wt);
    } else {
        // Plain NSError bridged directly into `any Error`.
        if scratch != 0 {
            wr64(scratch, err);
        }
        let ns_err = objc::class_by_name("NSError");
        let md = metadata::objc_wrapper(if ns_err != 0 { ns_err } else { objc::object_get_class(err) });
        let wt = super::stdlib::nserror_error_witness_table();
        wr64(out, scratch);
        wr64(out + 8, md);
        wr64(out + 16, wt);
    }
}

/// `swift_willThrow`: debugger hook called in `swiftcc` with the thrown error in `r12`.
extern "C" fn will_throw_body(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_swift_willThrow, will_throw_body);
pub fn will_throw_addr() -> u64 {
    crate::entry_addr!(obuntu_swift_willThrow)
}

/// `swift_willThrowTypedImpl(value, type, errorConformance)`: debugger hook for typed throws.
pub extern "C" fn swift_willThrowTypedImpl(_value: u64, _ty: u64, _wt: u64) {}

/// `swift_unexpectedError(error, filename, filenameLen, isAscii, line)`
pub extern "C" fn swift_unexpectedError(err: u64, file: u64, file_len: isize, _is_ascii: u8, line: usize) -> ! {
    let f = if file != 0 && file_len > 0 {
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(file as *const u8, file_len as usize) }).into_owned()
    } else {
        String::from("<unknown>")
    };
    let ty_name = if is_native_error_box(err) {
        super::generic::type_name(box_type(err), true)
    } else {
        format!("NSError({err:#x})")
    };
    fatal(&format!("'try!' expression unexpectedly raised an error ({ty_name}) at {f}:{line}"));
}

/// `swift_errorInMain(error)`
pub extern "C" fn swift_errorInMain(err: u64) -> ! {
    swift_unexpectedError(err, 0, 0, 1, 0)
}
