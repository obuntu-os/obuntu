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
    if obuntu_abi_objc::runtime::is_objc_instance(obj)
        || obuntu_abi_objc::runtime::is_cf_bridged_object(obj)
    {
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
    if obuntu_abi_objc::runtime::is_known_objc_class(isa) {
        let raw_swift = unsafe { (*(isa as *const obuntu_abi_objc::runtime::ObjcClass)).raw_swift_cls };
        if raw_swift >= 0x10000 && raw_swift < 0x0000_8000_0000_0000 {
            return raw_swift as *const c_void;
        }
        return crate::metadata::swift_getObjCClassMetadata(isa as *const c_void);
    }
    // Static Mach-O constant strings (`CFConstantString`), toll-free bridged CF objects
    // (`CF_MAGIC` / `CF_EXT_MAGIC`), and Mach-O-backed ObjC instances are not in `SIDE_TABLE`,
    // so ask `object_getClass` unless `isa` is already a Swift class metadata record.
    let is_swift_class_meta = isa >= 0x10000
        && isa < 0x0000_8000_0000_0000
        && (isa & 7) == 0
        && (unsafe { *((isa + 0x20) as *const usize) } & 3) != 0;
    if !is_swift_class_meta {
        let cls = obuntu_abi_objc::runtime::object_getClass(obj);
        if !cls.is_null() {
            let raw_swift = unsafe { (*cls).raw_swift_cls };
            if raw_swift >= 0x10000 && raw_swift < 0x0000_8000_0000_0000 {
                return raw_swift as *const c_void;
            }
            return crate::metadata::swift_getObjCClassMetadata(cls as *const c_void);
        }
    }
    if isa < 0x10000 || isa >= 0x0000_8000_0000_0000 {
        return std::ptr::null();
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

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[repr(C)]
    struct TestConstCfString {
        isa: *const [usize; 32],
        flags: i32,
        pad: i32,
        data: *const u8,
        length: isize,
    }

    #[test]
    fn static_cfconstant_string_bridges_to_any_hashable_and_swift_string() {
        obuntu_abi_foundation::init_foundation_classes();
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);

        static ZERO_ISA: [usize; 32] = [0; 32];
        let text = b"NSFontAttributeName\0";
        let cfstr = TestConstCfString {
            isa: &ZERO_ISA,
            flags: 0x07c8,
            pad: 0,
            data: text.as_ptr(),
            length: (text.len() - 1) as isize,
        };
        let obj = &cfstr as *const TestConstCfString as *const c_void;

        // `swift_getObjectType` must return NSString's ObjC class wrapper, not raw `ZERO_ISA`.
        let ty = swift_getObjectType(obj);
        assert_eq!(
            unsafe { *(ty as *const usize) },
            crate::metadata::KIND_OBJC_CLASS_WRAPPER
        );

        // Bridging to `AnyHashable` must succeed via inherited `NSObject: Hashable`.
        let mut any_hashable_buf = [0u64; 5];
        assert!(crate::from_objc::bridge(
            obj as u64,
            crate::any_hashable::any_hashable_type(),
            any_hashable_buf.as_mut_ptr() as u64,
        ));
    }

    #[test]
    fn swift_legacy_class_data_bit_resolves_type_context_descriptor() {
        let fake_desc: usize = 0x1234_5678;
        let fake_meta_cls: usize = 0x1000_0000;
        let mut class_meta = [0usize; 10];
        class_meta[0] = fake_meta_cls; // metaclass (> 0xffff)
        class_meta[4] = 0x1000_0001; // FAST_IS_SWIFT_LEGACY (bit 0)
        class_meta[8] = fake_desc; // TargetClassDescriptor* at +0x40
        let got = crate::metadata::swift_getTypeContextDescriptor(class_meta.as_ptr() as *const c_void);
        assert_eq!(got as usize, fake_desc);
    }

    #[test]
    fn dealloc_partial_class_instance_does_not_invoke_objc_dealloc() {
        use obuntu_abi_objc::runtime::{
            class_addMethod, class_createInstance, is_objc_instance, ns_object_class,
            objc_allocateClassPair, objc_registerClassPair,
        };
        use obuntu_abi_objc::selector::intern_sel;
        use std::sync::atomic::{AtomicBool, Ordering};

        static DEALLOC_CALLED: AtomicBool = AtomicBool::new(false);
        extern "C-unwind" fn fail_dealloc(_obj: *mut c_void, _sel: *const std::ffi::c_char) {
            DEALLOC_CALLED.store(true, Ordering::SeqCst);
        }
        let cls = objc_allocateClassPair(ns_object_class(), c"PartialInitDeallocGuard".as_ptr(), 0);
        class_addMethod(cls, intern_sel("dealloc"), fail_dealloc as *const c_void, c"v@:".as_ptr());
        objc_registerClassPair(cls);

        let inst = class_createInstance(cls, 0);
        assert!(is_objc_instance(inst));
        crate::heap::swift_deallocPartialClassInstance(
            inst as *mut crate::heap::SwiftHeapObject,
            cls as *const c_void,
            16,
            7,
        );
        assert!(!DEALLOC_CALLED.load(Ordering::SeqCst), "dealloc must not run on partially initialized object");
        assert!(!is_objc_instance(inst), "partial instance must be disposed");
    }
}
