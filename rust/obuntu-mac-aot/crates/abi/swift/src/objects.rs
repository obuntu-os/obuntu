//! Objects and their types: what class an object is of, statically allocated objects and
//! class metadata entry points.

use std::ffi::c_void;

/// `swift_isaMask`: the bits of an object's first word that are its class.
pub static SWIFT_ISA_MASK: usize = 0xffff_ffff_ffff_fff8;

pub extern "C" fn swift_getObjectType(obj: *const c_void) -> *const c_void {
    let addr = obj as usize;
    if addr < 0x10000 || addr >= 0x0000_8000_0000_0000 || !addr.is_multiple_of(8) {
        return std::ptr::null();
    }
    if obuntu_abi_objc::runtime::is_objc_instance(obj) {
        let cls = obuntu_abi_objc::runtime::object_getClass(obj);
        if !cls.is_null() {
            let raw_swift = unsafe { (*cls).raw_swift_cls };
            if raw_swift >= 0x10000 && raw_swift < 0x0000_8000_0000_0000 {
                return raw_swift as *const c_void;
            }
            // An Objective-C class is not type metadata; its wrapper is.
            return crate::metadata::swift_getObjCClassMetadata(cls as *const c_void);
        }
    }
    let isa = unsafe { *(obj as *const usize) } & SWIFT_ISA_MASK;
    if isa < 0x10000 || isa >= 0x0000_8000_0000_0000 {
        return std::ptr::null();
    }
    if obuntu_abi_objc::runtime::is_known_objc_class(isa) {
        let raw_swift = unsafe { (*(isa as *const obuntu_abi_objc::runtime::ObjcClass)).raw_swift_cls };
        if raw_swift >= 0x10000 && raw_swift < 0x0000_8000_0000_0000 {
            return raw_swift as *const c_void;
        }
    }
    isa as *const c_void
}

pub extern "C" fn swift_initStaticObject(meta: *const c_void, obj: *mut c_void) -> *mut c_void {
    if !obj.is_null() { unsafe { *(obj as *mut *const c_void) = meta; } }
    obj
}

pub extern "C" fn swift_initStructMetadata(
    meta: *mut c_void,
    layout: usize,
    num_fields: usize,
    types: *const *const c_void,
    offsets: *mut u32,
) {
    crate::metadata::swift_initStructMetadata(meta, layout, num_fields, types, offsets);
}

pub extern "C" fn swift_updateClassMetadata2(
    meta: *mut c_void,
    layout: usize,
    num_fields: usize,
    types: *const *const c_void,
    offsets: *mut usize,
) -> crate::metadata::MetadataResponse {
    crate::metadata::swift_updateClassMetadata2(meta, layout, num_fields, types, offsets)
}
pub extern "C" fn swift_deletedMethodError() -> ! { std::process::abort() }
