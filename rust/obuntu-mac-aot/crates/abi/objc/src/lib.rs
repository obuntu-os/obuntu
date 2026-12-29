#![allow(non_snake_case)]
//! Thin Objective-C 2.0 runtime (`libobjc.A.dylib`) & Blocks ABI for Obuntu Mac AOT.

pub mod assoc;
pub mod block_method;
pub mod cache;
pub mod blocks;
pub mod dispatch;
pub mod forward;
pub mod exceptions;
pub mod introspection;
pub mod ivar;
pub mod macho_init;
mod macho_parse;
pub mod method;
pub mod protocol;
pub mod reflect;
pub mod runtime;
pub mod selector;
pub mod sync_eh;
pub mod variadic;
pub mod weak;

use std::collections::HashMap;

/// Global ObjC2 empty method cache data symbol (`__objc_empty_cache`).
#[repr(C, align(16))]
pub struct ObjcEmptyCache([usize; 2]);
pub static OBJC_EMPTY_CACHE: ObjcEmptyCache = ObjcEmptyCache([0, 0]);
pub static OBJC_EMPTY_VTABLE: usize = 0;

extern "C" fn class_get_ivar_layout(_cls: *const runtime::ObjcClass) -> *const std::ffi::c_char {
    std::ptr::null()
}

extern "C" fn objc_load_classref(cls_ref: *mut *const runtime::ObjcClass) -> *const runtime::ObjcClass {
    if cls_ref.is_null() {
        return std::ptr::null();
    }
    unsafe { *cls_ref }
}

extern "C" fn objc_initialize_class_pair(
    superclass: *const runtime::ObjcClass,
    name: *const std::ffi::c_char,
    _cls: *mut runtime::ObjcClass,
    _meta: *mut runtime::ObjcClass,
) -> *mut runtime::ObjcClass {
    runtime::objc_allocateClassPair(superclass, name, 0)
}

fn ensure_root_subclass(name: &std::ffi::CStr) -> (*const runtime::ObjcClass, *const runtime::ObjcClass) {
    let existing = runtime::objc_getClass(name.as_ptr());
    if !existing.is_null() {
        return (existing, runtime::objc_getMetaClass(name.as_ptr()));
    }
    let ns_obj = runtime::ns_object_class();
    let cls = runtime::objc_allocateClassPair(ns_obj, name.as_ptr(), 0);
    if !cls.is_null() {
        runtime::objc_registerClassPair(cls);
    }
    (cls as *const runtime::ObjcClass, runtime::objc_getMetaClass(name.as_ptr()))
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    obuntu_abi_darwin::queues::set_autorelease_pools(dispatch::objc_autoreleasePoolPush, dispatch::objc_autoreleasePoolPop);
    obuntu_abi_darwin::work_blocks::set_heap_block_class(blocks::_NSConcreteMallocBlock.as_ptr() as usize);
    #[cfg(target_arch = "x86_64")]
    obuntu_abi_darwin::guest_call::set_caught_exception_handler(exceptions::handle_escaped_exception);
    let entries: &[(&'static str, usize)] = &[
        ("_sel_registerName", selector::sel_registerName as *const () as usize),
        ("_sel_getName", selector::sel_getName as *const () as usize),
        ("_sel_isEqual", selector::sel_isEqual as *const () as usize),
        ("_objc_getClass", runtime::objc_getClass as *const () as usize),
        ("_objc_lookUpClass", runtime::objc_getClass as *const () as usize),
        ("_objc_getRequiredClass", runtime::objc_getClass as *const () as usize),
        ("_objc_getMetaClass", runtime::objc_getMetaClass as *const () as usize),
        ("_objc_allocateClassPair", runtime::objc_allocateClassPair as *const () as usize),
        ("_objc_registerClassPair", runtime::objc_registerClassPair as *const () as usize),
        ("_class_setSuperclass", runtime::class_setSuperclass as *const () as usize),
        ("_objc_setHook_getClass", runtime::objc_setHook_getClass as *const () as usize),
        ("_objc_setHook_getImageName", runtime::objc_setHook_getImageName as *const () as usize),
        ("_objc_setHook_lazyClassNamer", runtime::objc_setHook_lazyClassNamer as *const () as usize),
        ("_objc_readClassPair", macho_init::objc_readClassPair as *const () as usize),
        ("__objc_realizeClassFromSwift", macho_init::objc_realizeClassFromSwift as *const () as usize),
        ("__objc_rootAutorelease", runtime::objc_rootAutorelease as *const () as usize),
        ("_class_addMethod", runtime::class_addMethod as *const () as usize),
        ("_class_replaceMethod", runtime::class_replaceMethod as *const () as usize),
        ("_class_getName", runtime::class_getName as *const () as usize),
        ("_class_getSuperclass", runtime::class_getSuperclass as *const () as usize),
        ("_class_isMetaClass", runtime::class_isMetaClass as *const () as usize),
        ("_class_getInstanceSize", runtime::class_getInstanceSize as *const () as usize),
        ("_class_createInstance", runtime::class_createInstance as *const () as usize),
        ("_objc_destructInstance", runtime::objc_destructInstance as *const () as usize),
        ("_objc_constructInstance", runtime::objc_constructInstance as *const () as usize),
        ("_object_dispose", runtime::object_dispose as *const () as usize),
        ("_class_getMethodImplementation", runtime::class_getMethodImplementation as *const () as usize),
        ("_class_getInstanceMethod", method::class_getInstanceMethod as *const () as usize),
        ("_class_getClassMethod", method::class_getClassMethod as *const () as usize),
        ("_class_copyMethodList", method::class_copyMethodList as *const () as usize),
        ("_method_getImplementation", method::method_getImplementation as *const () as usize),
        ("_method_setImplementation", method::method_setImplementation as *const () as usize),
        ("_method_exchangeImplementations", method::method_exchangeImplementations as *const () as usize),
        ("_method_getName", method::method_getName as *const () as usize),
        ("_method_getTypeEncoding", method::method_getTypeEncoding as *const () as usize),
        ("_objc_getClassList", method::objc_getClassList as *const () as usize),
        ("_objc_copyClassList", method::objc_copyClassList as *const () as usize),
        ("_object_setClass", method::object_setClass as *const () as usize),
        ("_class_respondsToSelector", runtime::class_respondsToSelector as *const () as usize),
        ("_class_addIvar", ivar::class_addIvar as *const () as usize),
        ("_class_getInstanceVariable", ivar::class_getInstanceVariable as *const () as usize),
        ("_ivar_getOffset", ivar::ivar_getOffset as *const () as usize),
        ("_ivar_getName", ivar::ivar_getName as *const () as usize),
        ("_ivar_getTypeEncoding", ivar::ivar_getTypeEncoding as *const () as usize),
        ("_object_getIvar", ivar::object_getIvar as *const () as usize),
        ("_object_setIvar", ivar::object_setIvar as *const () as usize),
        ("_class_getProperty", ivar::class_getProperty as *const () as usize),
        ("_property_getName", ivar::property_getName as *const () as usize),
        ("_property_getAttributes", ivar::property_getAttributes as *const () as usize),
        ("_objc_getProtocol", protocol::objc_getProtocol as *const () as usize),
        ("_objc_allocateProtocol", protocol::objc_allocateProtocol as *const () as usize),
        ("_objc_registerProtocol", protocol::objc_registerProtocol as *const () as usize),
        ("_protocol_getName", protocol::protocol_getName as *const () as usize),
        ("_protocol_addProtocol", protocol::protocol_addProtocol as *const () as usize),
        ("_protocol_conformsToProtocol", protocol::protocol_conformsToProtocol as *const () as usize),
        ("_class_addProtocol", protocol::class_addProtocol as *const () as usize),
        ("_class_conformsToProtocol", protocol::class_conformsToProtocol as *const () as usize),
        ("_objc_setAssociatedObject", assoc::objc_setAssociatedObject as *const () as usize),
        ("_objc_getAssociatedObject", assoc::objc_getAssociatedObject as *const () as usize),
        ("_objc_removeAssociatedObjects", assoc::objc_removeAssociatedObjects as *const () as usize),
        ("_objc_initWeak", weak::objc_initWeak as *const () as usize),
        ("_objc_storeWeak", weak::objc_storeWeak as *const () as usize),
        ("_objc_loadWeakRetained", weak::objc_loadWeakRetained as *const () as usize),
        ("_objc_loadWeak", weak::objc_loadWeak as *const () as usize),
        ("_objc_destroyWeak", weak::objc_destroyWeak as *const () as usize),
        ("_objc_copyWeak", weak::objc_copyWeak as *const () as usize),
        ("_objc_moveWeak", weak::objc_moveWeak as *const () as usize),
        ("_object_getClassName", runtime::object_getClassName as *const () as usize),
        ("_object_getIndexedIvars", runtime::object_getIndexedIvars as *const () as usize),
        ("_object_getClass", runtime::object_getClass as *const () as usize),
        ("_objc_msgSend", {
            #[cfg(target_arch = "x86_64")]
            { dispatch::objc_msgSend_x64_trampoline as *const () as usize }
            #[cfg(not(target_arch = "x86_64"))]
            { dispatch::objc_msgSend_abi as *const () as usize }
        }),
        ("_objc_msgSend_stret", {
            #[cfg(target_arch = "x86_64")]
            { dispatch::objc_msgSend_stret_x64_trampoline as *const () as usize }
            #[cfg(not(target_arch = "x86_64"))]
            { dispatch::objc_msgSend_stret as *const () as usize }
        }),
        ("_objc_msgSend_fpret", {
            #[cfg(target_arch = "x86_64")]
            { dispatch::objc_msgSend_fpret_x64_trampoline as *const () as usize }
            #[cfg(not(target_arch = "x86_64"))]
            { dispatch::objc_msgSend_abi as *const () as usize }
        }),
        ("_objc_msgSendSuper", {
            #[cfg(target_arch = "x86_64")]
            { dispatch::objc_msgSendSuper_x64_trampoline as *const () as usize }
            #[cfg(not(target_arch = "x86_64"))]
            { runtime::objc_msgSendSuper as *const () as usize }
        }),
        ("_objc_msgSendSuper2", {
            #[cfg(target_arch = "x86_64")]
            { dispatch::objc_msgSendSuper2_x64_trampoline as *const () as usize }
            #[cfg(not(target_arch = "x86_64"))]
            { runtime::objc_msgSendSuper2 as *const () as usize }
        }),
        ("_objc_msgSendSuper_stret", {
            #[cfg(target_arch = "x86_64")]
            { dispatch::objc_msgSendSuper_stret_x64_trampoline as *const () as usize }
            #[cfg(not(target_arch = "x86_64"))]
            { dispatch::objc_msgSendSuper_stret as *const () as usize }
        }),
        ("_objc_msgSendSuper2_stret", {
            #[cfg(target_arch = "x86_64")]
            { dispatch::objc_msgSendSuper2_stret_x64_trampoline as *const () as usize }
            #[cfg(not(target_arch = "x86_64"))]
            { dispatch::objc_msgSendSuper2_stret as *const () as usize }
        }),
        ("__objc_empty_cache", (&OBJC_EMPTY_CACHE as *const ObjcEmptyCache) as usize),
        ("__objc_empty_vtable", (&OBJC_EMPTY_VTABLE as *const usize) as usize),
        ("__objc_msgForward", forward::msg_forward_addr()),
        ("__objc_msgForward_stret", forward::msg_forward_stret_addr()),
        ("_class_getIvarLayout", class_get_ivar_layout as *const () as usize),
        ("_objc_loadClassref", objc_load_classref as *const () as usize),
        ("_objc_initializeClassPair", objc_initialize_class_pair as *const () as usize),
        ("_objc_retain", runtime::objc_retain as *const () as usize),
        ("_objc_release", runtime::objc_release as *const () as usize),
        ("_objc_retainBlock", sync_eh::objc_retainBlock as *const () as usize),
        ("_objc_autorelease", runtime::objc_autorelease as *const () as usize),
        ("_objc_autoreleaseReturnValue", runtime::objc_autorelease as *const () as usize),
        ("_objc_retainAutoreleasedReturnValue", runtime::objc_retain as *const () as usize),
        ("_objc_retainAutorelease", sync_eh::objc_retainAutorelease as *const () as usize),
        ("_objc_retainAutoreleaseReturnValue", sync_eh::objc_retainAutoreleaseReturnValue as *const () as usize),
        ("_objc_unsafeClaimAutoreleasedReturnValue", sync_eh::objc_unsafeClaimAutoreleasedReturnValue as *const () as usize),
        ("_objc_storeStrong", sync_eh::objc_storeStrong as *const () as usize),
        ("_objc_autoreleasePoolPush", runtime::objc_autoreleasePoolPush as *const () as usize),
        ("_objc_autoreleasePoolPop", runtime::objc_autoreleasePoolPop as *const () as usize),
        ("__objc_autoreleasePoolPush", runtime::objc_autoreleasePoolPush as *const () as usize),
        ("__objc_autoreleasePoolPop", runtime::objc_autoreleasePoolPop as *const () as usize),
        ("_objc_alloc", runtime::objc_alloc as *const () as usize),
        ("_objc_allocWithZone", runtime::objc_alloc as *const () as usize),
        ("_objc_alloc_init", runtime::objc_alloc_init as *const () as usize),
        ("_objc_opt_new", runtime::objc_alloc_init as *const () as usize),
        ("_objc_opt_self", sync_eh::objc_opt_self as *const () as usize),
        ("_objc_opt_class", runtime::objc_opt_class as *const () as usize),
        ("_objc_opt_isKindOfClass", runtime::objc_opt_isKindOfClass as *const () as usize),
        ("_objc_opt_respondsToSelector", runtime::objc_opt_respondsToSelector as *const () as usize),
        ("_objc_getProperty", sync_eh::objc_getProperty as *const () as usize),
        ("_objc_setProperty_atomic", sync_eh::objc_setProperty_nonatomic as *const () as usize),
        ("_objc_setProperty_nonatomic", sync_eh::objc_setProperty_nonatomic as *const () as usize),
        ("_objc_setProperty_atomic_copy", sync_eh::objc_setProperty_copy as *const () as usize),
        ("_objc_setProperty_nonatomic_copy", sync_eh::objc_setProperty_copy as *const () as usize),
        ("_objc_enumerationMutation", sync_eh::objc_enumerationMutation as *const () as usize),
        ("_objc_exception_throw", sync_eh::objc_exception_throw as *const () as usize),
        ("_objc_setUncaughtExceptionHandler", exceptions::objc_set_uncaught_exception_handler as *const () as usize),
        ("_objc_setExceptionPreprocessor", exceptions::objc_set_exception_preprocessor as *const () as usize),
        ("_objc_ehtype_vtable", exceptions::vtable_address() as usize - 2 * std::mem::size_of::<usize>()),
        ("_objc_exception_rethrow", sync_eh::objc_exception_rethrow as *const () as usize),
        ("_objc_terminate", sync_eh::objc_terminate as *const () as usize),
        ("_objc_begin_catch", sync_eh::objc_begin_catch as *const () as usize),
        ("_objc_end_catch", sync_eh::objc_end_catch as *const () as usize),
        ("___objc_personality_v0", sync_eh::objc_personality_v0 as *const () as usize),
        ("_objc_sync_enter", sync_eh::objc_sync_enter as *const () as usize),
        ("_objc_sync_exit", sync_eh::objc_sync_exit as *const () as usize),
        ("__Block_copy", blocks::block_copy as *const () as usize),
        ("__Block_release", blocks::block_release as *const () as usize),
        ("__Block_object_assign", blocks::block_object_assign as *const () as usize),
        ("__Block_object_dispose", blocks::block_object_dispose as *const () as usize),
        ("__NSConcreteGlobalBlock", blocks::_NSConcreteGlobalBlock.as_ptr() as usize),
        ("__NSConcreteStackBlock", blocks::_NSConcreteStackBlock.as_ptr() as usize),
        ("__NSConcreteMallocBlock", blocks::_NSConcreteMallocBlock.as_ptr() as usize),
        ("_OBJC_CLASS_$_NSObject", runtime::ns_object_class() as usize),
        ("_OBJC_METACLASS_$_NSObject", runtime::ns_object_metaclass() as usize),
    ];
    for &(k, v) in entries {
        syms.insert(k, v);
    }
    introspection::register(syms);
    reflect::register(syms);
    blocks::register_block_classes();
    for (cname, csym, msym) in [
        (c"_TtCs12_SwiftObject", "_OBJC_CLASS_$__TtCs12_SwiftObject", "_OBJC_METACLASS_$__TtCs12_SwiftObject"),
        (c"OS_object", "_OBJC_CLASS_$_OS_object", "_OBJC_METACLASS_$_OS_object"),
        (c"OS_dispatch_queue", "_OBJC_CLASS_$_OS_dispatch_queue", "_OBJC_METACLASS_$_OS_dispatch_queue"),
        (c"OS_dispatch_source", "_OBJC_CLASS_$_OS_dispatch_source", "_OBJC_METACLASS_$_OS_dispatch_source"),
        (c"OS_dispatch_group", "_OBJC_CLASS_$_OS_dispatch_group", "_OBJC_METACLASS_$_OS_dispatch_group"),
        (c"OS_dispatch_semaphore", "_OBJC_CLASS_$_OS_dispatch_semaphore", "_OBJC_METACLASS_$_OS_dispatch_semaphore"),
        (c"OS_dispatch_data", "_OBJC_CLASS_$_OS_dispatch_data", "_OBJC_METACLASS_$_OS_dispatch_data"),
        (c"OS_os_log", "_OBJC_CLASS_$_OS_os_log", "_OBJC_METACLASS_$_OS_os_log"),
    ] {
        let (cls, meta) = ensure_root_subclass(cname);
        if !cls.is_null() {
            syms.insert(csym, cls as usize);
        }
        if !meta.is_null() {
            syms.insert(msym, meta as usize);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::{c_char, c_void, CString};

    extern "C-unwind" fn custom_add(_obj: *mut c_void, _sel: *const c_char, a: usize, b: usize) -> *mut c_void {
        (a + b) as *mut c_void
    }

    extern "C-unwind" fn base_val(_obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
        100 as *mut c_void
    }

    extern "C-unwind" fn sub_val(obj: *mut c_void, sel: *const c_char) -> *mut c_void {
        let sub_cls = runtime::object_getClass(obj);
        let sup = runtime::ObjcSuper { receiver: obj, super_class: sub_cls };
        let parent = runtime::objc_msgSendSuper2(&sup, sel, 0, 0, 0, 0) as usize;
        (parent + 23) as *mut c_void
    }

    extern "C-unwind" fn class_magic(_cls: *mut c_void, _sel: *const c_char) -> *mut c_void {
        0xCAFE as *mut c_void
    }

    #[test]
    fn objc_class_dispatch_and_autorelease_pool_work() {
        let pool = runtime::objc_autoreleasePoolPush();
        let cname = CString::new("ObuntuCalc").unwrap();
        let cls = runtime::objc_allocateClassPair(std::ptr::null(), cname.as_ptr(), 16);
        let sel = selector::intern_sel("add:with:");
        assert!(runtime::class_addMethod(cls, sel, custom_add as *const c_void, std::ptr::null()));
        runtime::objc_registerClassPair(cls);

        let found = runtime::objc_getClass(cname.as_ptr());
        assert_eq!(found, cls as *const runtime::ObjcClass);

        let inst = runtime::objc_alloc_init(found);
        assert!(!inst.is_null());
        let sum = runtime::objc_msgSend(inst, sel, 19, 23, 0, 0) as usize;
        assert_eq!(sum, 42);
        runtime::objc_autorelease(inst);
        runtime::objc_autoreleasePoolPop(pool);
    }

    #[test]
    fn metaclass_super2_ivars_protocols_assoc_weak_and_sync_work() {
        let base_name = CString::new("ObuntuBase").unwrap();
        let base = runtime::objc_allocateClassPair(std::ptr::null(), base_name.as_ptr(), 0);
        let val_sel = selector::intern_sel("value");
        runtime::class_addMethod(base, val_sel, base_val as *const c_void, std::ptr::null());
        let iv_name = CString::new("_tag").unwrap();
        assert!(ivar::class_addIvar(base, iv_name.as_ptr(), 8, 3, std::ptr::null()));
        runtime::objc_registerClassPair(base);

        let sub_name = CString::new("ObuntuSub").unwrap();
        let sub = runtime::objc_allocateClassPair(base, sub_name.as_ptr(), 0);
        runtime::class_addMethod(sub, val_sel, sub_val as *const c_void, std::ptr::null());
        let magic_sel = selector::intern_sel("magic");
        assert!(runtime::class_add_class_method(sub, magic_sel, class_magic as *const c_void));
        let proto_name = CString::new("ObuntuProto").unwrap();
        let proto = protocol::objc_allocateProtocol(proto_name.as_ptr());
        protocol::objc_registerProtocol(proto);
        assert_eq!(protocol::objc_getProtocol(proto_name.as_ptr()), proto as *const _);
        assert!(protocol::class_addProtocol(sub, proto));
        runtime::objc_registerClassPair(sub);

        assert!(runtime::class_isMetaClass(runtime::objc_getMetaClass(sub_name.as_ptr())));
        assert_eq!(runtime::objc_msgSend(sub as *mut c_void, magic_sel, 0, 0, 0, 0) as usize, 0xCAFE);
        assert!(protocol::class_conformsToProtocol(sub, proto));

        let inst = runtime::objc_alloc_init(sub);
        assert_eq!(runtime::objc_msgSend(inst, val_sel, 0, 0, 0, 0) as usize, 123);

        let iv = ivar::class_getInstanceVariable(sub, iv_name.as_ptr());
        assert!(!iv.is_null());
        ivar::object_setIvar(inst, iv, 0x999usize as *mut c_void);
        assert_eq!(ivar::object_getIvar(inst, iv) as usize, 0x999);

        // Associated object + weak reference zeroing + storeStrong + sync
        let key = 0x1010usize as *const c_void;
        let assoc_val = runtime::objc_alloc_init(base);
        assoc::objc_setAssociatedObject(inst, key, assoc_val, assoc::OBJC_ASSOCIATION_RETAIN);
        assert_eq!(assoc::objc_getAssociatedObject(inst, key), assoc_val);

        let mut weak_slot: *mut c_void = std::ptr::null_mut();
        weak::objc_initWeak(&mut weak_slot, inst);
        let loaded = weak::objc_loadWeakRetained(&mut weak_slot);
        assert_eq!(loaded, inst);
        runtime::objc_release(loaded);

        assert_eq!(sync_eh::objc_sync_enter(inst), 0);
        assert_eq!(sync_eh::objc_sync_enter(inst), 0);
        assert_eq!(sync_eh::objc_sync_exit(inst), 0);
        assert_eq!(sync_eh::objc_sync_exit(inst), 0);

        let mut strong_slot: *mut c_void = std::ptr::null_mut();
        sync_eh::objc_storeStrong(&mut strong_slot, assoc_val);
        assert_eq!(strong_slot, assoc_val);
        sync_eh::objc_storeStrong(&mut strong_slot, std::ptr::null_mut());
        assert!(strong_slot.is_null());

        // Release inst -> zeros weak_slot and removes associated objects
        runtime::objc_release(inst);
        assert!(weak_slot.is_null());
        assert!(weak::objc_loadWeakRetained(&mut weak_slot).is_null());
        weak::objc_destroyWeak(&mut weak_slot);
        runtime::objc_release(assoc_val);
    }

    #[test]
    fn macho_objc_sections_intern_selrefs_and_register_classes_and_categories() {
        // Construct a synthetic in-memory Mach-O ObjC2 image buffer.
        let mut buf = vec![0u8; 4096];
        let base = buf.as_mut_ptr() as usize;
        let write_str = |off: usize, s: &str| -> usize {
            let p = base + off;
            unsafe {
                std::ptr::copy_nonoverlapping(s.as_ptr(), p as *mut u8, s.len());
                *((p + s.len()) as *mut u8) = 0;
            }
            p
        };
        let write_u64 = |off: usize, v: usize| unsafe {
            *((base + off) as *mut u64) = v as u64;
        };
        let write_u32 = |off: usize, v: u32| unsafe {
            *((base + off) as *mut u32) = v;
        };

        let sel_str = write_str(0x100, "machoPing");
        let cls_name = write_str(0x140, "MachoSyntheticCls");
        let proto_name = write_str(0x180, "MachoSyntheticProto");
        let cat_sel_str = write_str(0x1c0, "machoCatPing");

        // __objc_selrefs at 0x200
        write_u64(0x200, sel_str);

        // protocol_t at 0x240
        write_u64(0x240 + 8, proto_name);
        // __objc_protolist at 0x280
        write_u64(0x280, base + 0x240);

        // method_list_t for class at 0x300 (1 absolute method, entsize=24)
        write_u32(0x300, 24);
        write_u32(0x304, 1);
        write_u64(0x308, sel_str);
        write_u64(0x310, 0);
        write_u64(0x318, base_val as *const () as usize);

        // class_ro_t at 0x400
        write_u32(0x400, 0);
        write_u32(0x404, 8);
        write_u32(0x408, 32);
        write_u64(0x400 + 24, cls_name);
        write_u64(0x400 + 32, base + 0x300);

        // class_t at 0x500
        write_u64(0x500 + 32, base + 0x400);

        // __objc_classlist at 0x580 & __objc_classrefs at 0x5a0
        write_u64(0x580, base + 0x500);
        write_u64(0x5a0, base + 0x500);

        // category method_list_t at 0x600
        write_u32(0x600, 24);
        write_u32(0x604, 1);
        write_u64(0x608, cat_sel_str);
        write_u64(0x610, 0);
        write_u64(0x618, class_magic as *const () as usize);

        // category_t at 0x680
        write_u64(0x680 + 8, base + 0x500);
        write_u64(0x680 + 16, base + 0x600);
        // __objc_catlist at 0x700
        write_u64(0x700, base + 0x680);

        let secs = vec![
            macho_init::MachoSection { segname: "__DATA".into(), sectname: "__objc_selrefs".into(), addr: base + 0x200, size: 8 },
            macho_init::MachoSection { segname: "__DATA".into(), sectname: "__objc_protolist".into(), addr: base + 0x280, size: 8 },
            macho_init::MachoSection { segname: "__DATA".into(), sectname: "__objc_classlist".into(), addr: base + 0x580, size: 8 },
            macho_init::MachoSection { segname: "__DATA".into(), sectname: "__objc_classrefs".into(), addr: base + 0x5a0, size: 8 },
            macho_init::MachoSection { segname: "__DATA".into(), sectname: "__objc_catlist".into(), addr: base + 0x700, size: 8 },
        ];
        let report = macho_init::register_macho_objc_sections(base, base + buf.len(), &secs);
        assert_eq!(report.selrefs_interned, 1);
        assert_eq!(report.protocols_registered, 1);
        assert_eq!(report.classes_registered, 1);
        assert_eq!(report.classrefs_resolved, 1);
        assert_eq!(report.categories_attached, 1);

        // Verify selref was interned in place
        let patched_sel = unsafe { *((base + 0x200) as *const u64) as usize };
        assert_eq!(patched_sel, selector::intern_sel("machoPing") as usize);

        let cname = CString::new("MachoSyntheticCls").unwrap();
        let cls = runtime::objc_getClass(cname.as_ptr());
        assert!(!cls.is_null());
        let patched_cls = unsafe { *((base + 0x5a0) as *const u64) as usize };
        assert_eq!(patched_cls, cls as usize);

        let inst = runtime::objc_alloc_init(cls);
        assert_eq!(runtime::objc_msgSend(inst, selector::intern_sel("machoPing"), 0, 0, 0, 0) as usize, 100);
        assert_eq!(runtime::objc_msgSend(inst, selector::intern_sel("machoCatPing"), 0, 0, 0, 0) as usize, 0xCAFE);
        runtime::objc_release(inst);

        let pname = CString::new("MachoSyntheticProto").unwrap();
        assert!(!protocol::objc_getProtocol(pname.as_ptr()).is_null());

        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        assert!(syms.len() >= 80);
        assert!(syms.contains_key("_OBJC_CLASS_$_NSObject"));
        assert!(syms.contains_key("_OBJC_METACLASS_$_NSObject"));
        assert!(syms.contains_key("_objc_msgSendSuper2"));
        assert!(syms.contains_key("___objc_personality_v0"));
        assert!(syms.contains_key("_objc_exception_throw"));
        assert!(syms.contains_key("_objc_begin_catch"));
        assert!(syms.contains_key("_objc_end_catch"));
        assert!(syms.contains_key("_objc_exception_rethrow"));
    }

    #[test]
    fn objc_personality_and_exception_lifecycle_work() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        assert_eq!(syms["___objc_personality_v0"], sync_eh::objc_personality_v0 as *const () as usize);
        assert!(sync_eh::host_gxx_personality_ptr().is_some());
        // Safe fallback when called with null unwind context
        assert_eq!(sync_eh::objc_personality_v0(1, 0, 0, std::ptr::null_mut(), std::ptr::null_mut()), 8);

        let exc = runtime::objc_alloc_init(runtime::ns_object_class());
        sync_eh::objc_exception_throw(exc);
        assert_eq!(sync_eh::objc_begin_catch(std::ptr::null_mut()), exc);
        sync_eh::objc_exception_rethrow();
        assert_eq!(sync_eh::last_exception(), exc);
        sync_eh::objc_end_catch();
        assert!(sync_eh::last_exception().is_null());
        runtime::objc_release(exc);
    }

    #[test]
    fn objc_msg_send_super2_canonicalizes_raw_macho_and_dynamic_swift_class_pointers() {
        // Construct a synthetic Mach-O image with a Base ObjC class and a Swift `@objc` Subclass.
        let mut buf = vec![0u8; 4096];
        let base = buf.as_mut_ptr() as usize;
        let write_str = |off: usize, s: &str| -> usize {
            let p = base + off;
            unsafe {
                std::ptr::copy_nonoverlapping(s.as_ptr(), p as *mut u8, s.len());
                *((p + s.len()) as *mut u8) = 0;
            }
            p
        };
        let write_u64 = |off: usize, v: usize| unsafe {
            *((base + off) as *mut u64) = v as u64;
        };
        let write_u32 = |off: usize, v: u32| unsafe {
            *((base + off) as *mut u32) = v;
        };

        let sel_str = write_str(0x100, "superCheck");
        let base_cls_name = write_str(0x140, "MachoSuperBase");
        let swift_sub_name = write_str(0x180, "_TtC6Sketch11MSLogAction");

        // method_list_t for MachoSuperBase at 0x200
        write_u32(0x200, 24);
        write_u32(0x204, 1);
        write_u64(0x208, sel_str);
        write_u64(0x210, 0);
        write_u64(0x218, base_val as *const () as usize);

        // class_ro_t for MachoSuperBase at 0x300
        write_u32(0x300, 0);
        write_u32(0x304, 8);
        write_u32(0x308, 32);
        write_u64(0x300 + 24, base_cls_name);
        write_u64(0x300 + 32, base + 0x200);

        // raw class_t for MachoSuperBase at 0x400 (super = 0 -> NSObject)
        write_u64(0x400 + 32, base + 0x300);

        // class_ro_t for Swift subclass at 0x500
        write_u32(0x500, 0);
        write_u32(0x504, 32);
        write_u32(0x508, 48);
        write_u64(0x500 + 24, swift_sub_name);

        // raw Swift class_t at 0x600: superclass = raw MachoSuperBase (base + 0x400),
        // data = (base + 0x500) | 0x2 (Swift class bit!)
        write_u64(0x600 + 8, base + 0x400);
        write_u64(0x600 + 32, (base + 0x500) | 0x2);

        // __objc_classlist at 0x700 containing both classes
        write_u64(0x700, base + 0x400);
        write_u64(0x708, base + 0x600);

        let secs = vec![macho_init::MachoSection {
            segname: "__DATA".into(),
            sectname: "__objc_classlist".into(),
            addr: base + 0x700,
            size: 16,
        }];
        let report = macho_init::register_macho_objc_sections(base, base + buf.len(), &secs);
        assert_eq!(report.classes_registered, 2);

        let raw_base_cls = (base + 0x400) as *const runtime::ObjcClass;
        let raw_swift_sub_cls = (base + 0x600) as *const runtime::ObjcClass;

        // Allocate an instance of the Swift subclass via its raw Swift class pointer
        let inst = runtime::class_createInstance(raw_swift_sub_cls, 0);
        assert!(!inst.is_null());

        // 1) objc_msgSendSuper2 with raw Swift class pointer -> calls MachoSuperBase's method & NSObject's init!
        let sup_swift = runtime::ObjcSuper { receiver: inst, super_class: raw_swift_sub_cls };
        let init_ret = runtime::objc_msgSendSuper2(&sup_swift, selector::intern_sel("init"), 0, 0, 0, 0);
        assert_eq!(init_ret, inst);
        let val_ret = runtime::objc_msgSendSuper2(&sup_swift, selector::intern_sel("superCheck"), 0, 0, 0, 0) as usize;
        assert_eq!(val_ret, 100);

        // 2) objc_msgSendSuper directly targeting raw MachoSuperBase pointer
        let sup_direct = runtime::ObjcSuper { receiver: inst, super_class: raw_base_cls };
        assert_eq!(
            runtime::objc_msgSendSuper(&sup_direct, selector::intern_sel("superCheck"), 0, 0, 0, 0) as usize,
            100
        );

        // 3) Unregistered dynamically-allocated Swift metadata whose +0x08 holds raw_swift_sub_cls
        #[repr(C)]
        struct DynSwiftMeta {
            isa: usize,
            superclass: usize,
        }
        let dyn_meta = DynSwiftMeta { isa: 0, superclass: raw_swift_sub_cls as usize };
        let sup_dyn = runtime::ObjcSuper {
            receiver: inst,
            super_class: &dyn_meta as *const DynSwiftMeta as *const runtime::ObjcClass,
        };
        assert_eq!(runtime::objc_msgSendSuper2(&sup_dyn, selector::intern_sel("init"), 0, 0, 0, 0), inst);
        assert_eq!(
            runtime::objc_msgSendSuper2(&sup_dyn, selector::intern_sel("superCheck"), 0, 0, 0, 0) as usize,
            100
        );

        runtime::objc_release(inst);
    }

    extern "C-unwind" fn looping_super2_imp(obj: *mut c_void, sel: *const c_char) -> *mut c_void {
        // Simulates a miswired super2 call that loops back into the same IMP on the same receiver
        let cls = runtime::object_getClass(obj);
        let sup = runtime::ObjcSuper { receiver: obj, super_class: cls };
        let res = runtime::objc_msgSendSuper2(&sup, sel, 0, 0, 0, 0) as usize;
        (res + 1) as *mut c_void
    }

    #[test]
    fn objc_msg_send_super2_cycle_and_recursion_guards_prevent_stack_overflow() {
        let base_name = CString::new("ObuntuCycleBase").unwrap();
        let base = runtime::objc_allocateClassPair(std::ptr::null(), base_name.as_ptr(), 0);
        let loop_sel = selector::intern_sel("loopSuper");
        runtime::class_addMethod(base, loop_sel, looping_super2_imp as *const c_void, std::ptr::null());
        runtime::objc_registerClassPair(base);

        let sub_name = CString::new("ObuntuCycleSub").unwrap();
        let sub = runtime::objc_allocateClassPair(base, sub_name.as_ptr(), 0);
        runtime::class_addMethod(sub, loop_sel, looping_super2_imp as *const c_void, std::ptr::null());
        runtime::objc_registerClassPair(sub);

        // Even when both sub and base share the exact same looping_super2_imp, the cycle guard
        // terminates cleanly instead of overflowing the stack.
        let inst = runtime::objc_alloc_init(sub);
        let count = runtime::objc_msgSend(inst, loop_sel, 0, 0, 0, 0) as usize;
        assert!(count >= 1 && count <= 64);

        // Self-superclass cycle (`cls->superclass == cls`) must also terminate safely on `init`.
        let self_name = CString::new("ObuntuSelfLoopCls").unwrap();
        let self_cls = runtime::objc_allocateClassPair(std::ptr::null(), self_name.as_ptr(), 0);
        runtime::objc_registerClassPair(self_cls);
        unsafe { (*self_cls).superclass = self_cls; }
        let self_inst = runtime::class_createInstance(self_cls, 0);
        let sup = runtime::ObjcSuper { receiver: self_inst, super_class: self_cls };
        let init_ret = runtime::objc_msgSendSuper2(&sup, selector::intern_sel("init"), 0, 0, 0, 0);
        assert_eq!(init_ret, self_inst);

        // Restore valid superclass before release
        unsafe { (*self_cls).superclass = runtime::ns_object_class(); }
        runtime::objc_release(self_inst);
        runtime::objc_release(inst);
    }

    static REENTRANT_DEALLOC_COUNT: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);

    extern "C-unwind" fn reentrant_dealloc(obj: *mut c_void, _sel: *const c_char) {
        REENTRANT_DEALLOC_COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // Simulate ARC/Swift helper retaining & releasing `self` while inside `dealloc`!
        runtime::objc_retain(obj);
        runtime::objc_release(obj);
        // Must still pass `is_objc_instance` during dealloc so ivar/payload cleanup works
        assert!(runtime::is_objc_instance(obj));
    }

    #[test]
    fn reentrant_dealloc_and_stack_constructed_instance_never_double_free() {
        let cname = CString::new("ObuntuReentrantDeallocCls").unwrap();
        let cls = runtime::objc_allocateClassPair(std::ptr::null(), cname.as_ptr(), 16);
        runtime::class_addMethod(cls, selector::intern_sel("dealloc"), reentrant_dealloc as *const c_void, std::ptr::null());
        runtime::objc_registerClassPair(cls);

        let before = REENTRANT_DEALLOC_COUNT.load(std::sync::atomic::Ordering::SeqCst);
        let inst = runtime::objc_alloc_init(cls);
        runtime::objc_release(inst);
        // Dealloc must run exactly once and NOT double-free!
        assert_eq!(REENTRANT_DEALLOC_COUNT.load(std::sync::atomic::Ordering::SeqCst), before + 1);

        // Stack-allocated object via `objc_constructInstance` must run dealloc without calling `free()`
        let mut stack_buf = [0usize; 8];
        let stack_obj = runtime::objc_constructInstance(cls, stack_buf.as_mut_ptr() as *mut c_void);
        assert!(runtime::is_objc_instance(stack_obj));
        runtime::objc_release(stack_obj);
        assert_eq!(REENTRANT_DEALLOC_COUNT.load(std::sync::atomic::Ordering::SeqCst), before + 2);
        assert!(!runtime::is_objc_instance(stack_obj));
        // Second release on dead stack object must be a safe no-op
        runtime::objc_release(stack_obj);
        assert_eq!(REENTRANT_DEALLOC_COUNT.load(std::sync::atomic::Ordering::SeqCst), before + 2);
    }

    #[test]
    fn apple_8byte_objc_object_abi_and_side_table_leave_guest_ivars_untouched() {
        assert_eq!(std::mem::size_of::<runtime::ObjcObject>(), 8);
        assert_eq!(runtime::class_getInstanceSize(runtime::ns_object_class()), 8);

        let cname = CString::new("ObuntuBugsnagMetadataTest").unwrap();
        let cls = runtime::objc_allocateClassPair(std::ptr::null(), cname.as_ptr(), 16);
        runtime::objc_registerClassPair(cls);
        assert_eq!(runtime::class_getInstanceSize(cls), 24);

        let inst = runtime::class_createInstance(cls, 0);
        assert!(runtime::is_objc_instance(inst));
        assert!(runtime::is_objc_object(inst));
        assert_eq!(runtime::objc_retain_count(inst), 1);

        // Guest Clang writes ivars directly at +0x08 and +0x10 (no header overlap!)
        unsafe {
            *((inst as *mut usize).add(1)) = 0xDEAD_BEEF_1111_2222;
            *((inst as *mut usize).add(2)) = 0xCAFE_BABE_3333_4444;
        }
        runtime::objc_retain(inst);
        assert_eq!(runtime::objc_retain_count(inst), 2);
        runtime::objc_release(inst);
        assert_eq!(runtime::objc_retain_count(inst), 1);
        unsafe {
            assert_eq!(*((inst as *const usize).add(1)), 0xDEAD_BEEF_1111_2222);
            assert_eq!(*((inst as *const usize).add(2)), 0xCAFE_BABE_3333_4444);
        }

        // Pinning immortal must not touch guest ivar bytes either
        runtime::pin_objc_immortal(inst);
        for _ in 0..4 {
            runtime::objc_release(inst);
        }
        assert!(runtime::is_objc_object(inst));
        unsafe {
            assert_eq!(*((inst as *const usize).add(1)), 0xDEAD_BEEF_1111_2222);
            assert_eq!(*((inst as *const usize).add(2)), 0xCAFE_BABE_3333_4444);
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn x64_stret_and_super_trampolines_preserve_stack_rect_and_sret() {
        #[repr(C)]
        #[derive(Clone, Copy, Debug, PartialEq)]
        struct TestRect {
            x: f64,
            y: f64,
            w: f64,
            h: f64,
        }

        // Base IMP: receives 32-byte `TestRect` by value on the x86_64 stack AND returns a 32-byte `TestRect` via sret!
        extern "C-unwind" fn base_convert_rect(
            _self: *mut c_void,
            _sel: *const c_char,
            rect: TestRect,
            extra_tag: usize,
        ) -> TestRect {
            let off = extra_tag as f64;
            TestRect {
                x: rect.x + off,
                y: rect.y + off * 2.0,
                w: rect.w * 2.0,
                h: rect.h * 3.0,
            }
        }

        extern "C-unwind" fn sub_convert_rect(
            self_obj: *mut c_void,
            sel: *const c_char,
            rect: TestRect,
            extra_tag: usize,
        ) -> TestRect {
            let sub_cls = runtime::object_getClass(self_obj);
            let sup = runtime::ObjcSuper { receiver: self_obj, super_class: sub_cls };
            let super2_stret: extern "C" fn(*const runtime::ObjcSuper, *const c_char, TestRect, usize) -> TestRect =
                unsafe { std::mem::transmute(dispatch::objc_msgSendSuper2_stret_x64_trampoline as *const () as usize) };
            let mut out = super2_stret(&sup, sel, rect, extra_tag);
            out.x += 100.0;
            out
        }

        extern "C-unwind" fn sum_8_doubles(
            _self: *mut c_void,
            _sel: *const c_char,
            d0: f64,
            d1: f64,
            d2: f64,
            d3: f64,
            d4: f64,
            d5: f64,
            d6: f64,
            d7: f64,
        ) -> f64 {
            d0 + d1 + d2 + d3 + d4 + d5 + d6 + d7
        }

        let base_name = CString::new("ObuntuStretBaseView").unwrap();
        let base_cls = runtime::objc_allocateClassPair(std::ptr::null(), base_name.as_ptr(), 0);
        let conv_sel = selector::intern_sel("convertRect:withTag:");
        let sum_sel = selector::intern_sel("sumEightDoubles:");
        runtime::class_addMethod(base_cls, conv_sel, base_convert_rect as *const c_void, std::ptr::null());
        runtime::class_addMethod(base_cls, sum_sel, sum_8_doubles as *const c_void, std::ptr::null());
        runtime::objc_registerClassPair(base_cls);

        let sub_name = CString::new("ObuntuStretSubView").unwrap();
        let sub_cls = runtime::objc_allocateClassPair(base_cls, sub_name.as_ptr(), 0);
        runtime::class_addMethod(sub_cls, conv_sel, sub_convert_rect as *const c_void, std::ptr::null());
        runtime::objc_registerClassPair(sub_cls);

        let base_inst = runtime::objc_alloc_init(base_cls);
        let sub_inst = runtime::objc_alloc_init(sub_cls);

        let input = TestRect { x: 10.5, y: 20.25, w: 640.0, h: 480.0 };

        // 1. Direct `_objc_msgSend_stret` with stack `TestRect` + extra integer register arg
        let msg_stret: extern "C-unwind" fn(*mut c_void, *const c_char, TestRect, usize) -> TestRect =
            unsafe { std::mem::transmute(dispatch::objc_msgSend_stret_x64_trampoline as *const () as usize) };
        let res_base = msg_stret(base_inst, conv_sel, input, 5);
        assert_eq!(res_base, TestRect { x: 15.5, y: 30.25, w: 1280.0, h: 1440.0 });

        // 2. Subclass `_objc_msgSend_stret` chaining into `_objc_msgSendSuper2_stret` with stack `TestRect`!
        let res_sub = msg_stret(sub_inst, conv_sel, input, 5);
        assert_eq!(res_sub, TestRect { x: 115.5, y: 30.25, w: 1280.0, h: 1440.0 });

        // 3. Direct `_objc_msgSendSuper_stret` targeting `base_cls` directly
        let sup_direct = runtime::ObjcSuper { receiver: sub_inst, super_class: base_cls };
        let super_stret: extern "C" fn(*const runtime::ObjcSuper, *const c_char, TestRect, usize) -> TestRect =
            unsafe { std::mem::transmute(dispatch::objc_msgSendSuper_stret_x64_trampoline as *const () as usize) };
        let res_super = super_stret(&sup_direct, conv_sel, input, 3);
        assert_eq!(res_super, TestRect { x: 13.5, y: 26.25, w: 1280.0, h: 1440.0 });

        // 4. Nil receiver and missing selector on `_objc_msgSend_stret` MUST zero all 32 bytes (no NaN/garbage!)
        let res_nil = msg_stret(std::ptr::null_mut(), conv_sel, input, 5);
        assert_eq!(res_nil, TestRect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 });
        let res_missing = msg_stret(base_inst, selector::intern_sel("noSuchRectMethod:"), input, 5);
        assert_eq!(res_missing, TestRect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 });

        // 5. All 8 XMM registers (`xmm0..xmm7`) preserved through `_objc_msgSend`, `_objc_msgSend_fpret`, and `_objc_msgSendSuper2`
        let msg_fpret: extern "C-unwind" fn(*mut c_void, *const c_char, f64, f64, f64, f64, f64, f64, f64, f64) -> f64 =
            unsafe { std::mem::transmute(dispatch::objc_msgSend_fpret_x64_trampoline as *const () as usize) };
        let sum = msg_fpret(base_inst, sum_sel, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0);
        assert_eq!(sum, 36.0);
        assert_eq!(msg_fpret(std::ptr::null_mut(), sum_sel, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0), 0.0);

        let sup2 = runtime::ObjcSuper { receiver: sub_inst, super_class: sub_cls };
        let msg_super2_fp: extern "C" fn(*const runtime::ObjcSuper, *const c_char, f64, f64, f64, f64, f64, f64, f64, f64) -> f64 =
            unsafe { std::mem::transmute(dispatch::objc_msgSendSuper2_x64_trampoline as *const () as usize) };
        assert_eq!(msg_super2_fp(&sup2, sum_sel, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0), 36.0);

        // Verify register_symbols binds all 7 symbols to the x86_64 naked trampolines
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        assert_eq!(syms["_objc_msgSend"], dispatch::objc_msgSend_x64_trampoline as *const () as usize);
        assert_eq!(syms["_objc_msgSend_fpret"], dispatch::objc_msgSend_fpret_x64_trampoline as *const () as usize);
        assert_eq!(syms["_objc_msgSend_stret"], dispatch::objc_msgSend_stret_x64_trampoline as *const () as usize);
        assert_eq!(syms["_objc_msgSendSuper"], dispatch::objc_msgSendSuper_x64_trampoline as *const () as usize);
        assert_eq!(syms["_objc_msgSendSuper2"], dispatch::objc_msgSendSuper2_x64_trampoline as *const () as usize);
        assert_eq!(syms["_objc_msgSendSuper_stret"], dispatch::objc_msgSendSuper_stret_x64_trampoline as *const () as usize);
        assert_eq!(syms["_objc_msgSendSuper2_stret"], dispatch::objc_msgSendSuper2_stret_x64_trampoline as *const () as usize);

        runtime::objc_release(sub_inst);
        runtime::objc_release(base_inst);
    }

    #[test]
    fn method_type_encodings_are_stored_inherited_and_returned_accurately() {
        extern "C-unwind" fn stub_imp(_self: *mut c_void, _sel: *const c_char) -> *mut c_void {
            std::ptr::null_mut()
        }

        let cname = CString::new("ObuntuRemoteLayerHostTest").unwrap();
        let cls = runtime::objc_allocateClassPair(std::ptr::null(), cname.as_ptr(), 0);
        let ctx_sel = selector::intern_sel("contextWithCGSConnection:options:");
        let get_sel = selector::intern_sel("contextId");
        let set_sel = selector::intern_sel("setContextId:");
        let untyped_sel = selector::intern_sel("untypedMethod");

        let enc_cls = CString::new("@@:I@").unwrap();
        let enc_get = CString::new("I@:").unwrap();
        let enc_set = CString::new("v@:I").unwrap();

        assert!(runtime::class_add_class_method_with_types(
            cls,
            ctx_sel,
            stub_imp as *const c_void,
            enc_cls.as_ptr(),
        ));
        assert!(runtime::class_addMethod(cls, get_sel, stub_imp as *const c_void, enc_get.as_ptr()));
        assert!(runtime::class_addMethod(cls, set_sel, stub_imp as *const c_void, enc_set.as_ptr()));
        assert!(runtime::class_addMethod(cls, untyped_sel, stub_imp as *const c_void, std::ptr::null()));
        runtime::objc_registerClassPair(cls);

        let sub_name = CString::new("ObuntuRemoteLayerHostSubTest").unwrap();
        let sub_cls = runtime::objc_allocateClassPair(cls, sub_name.as_ptr(), 0);
        runtime::objc_registerClassPair(sub_cls);

        let read_enc = |m: *mut method::ObjcMethod| -> String {
            assert!(!m.is_null());
            let p = method::method_getTypeEncoding(m);
            assert!(!p.is_null());
            unsafe { std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned() }
        };

        assert_eq!(read_enc(method::class_getClassMethod(cls, ctx_sel)), "@@:I@");
        assert_eq!(read_enc(method::class_getInstanceMethod(cls, get_sel)), "I@:");
        assert_eq!(read_enc(method::class_getInstanceMethod(cls, set_sel)), "v@:I");
        assert_eq!(read_enc(method::class_getInstanceMethod(cls, untyped_sel)), "v@:");

        // Subclass inherits exact type encodings from superclass
        assert_eq!(read_enc(method::class_getClassMethod(sub_cls, ctx_sel)), "@@:I@");
        assert_eq!(read_enc(method::class_getInstanceMethod(sub_cls, get_sel)), "I@:");

        // class_replaceMethod updates the stored type encoding
        let enc_new = CString::new("Q@:").unwrap();
        let _ = runtime::class_replaceMethod(cls, get_sel, stub_imp as *const c_void, enc_new.as_ptr());
        assert_eq!(read_enc(method::class_getInstanceMethod(cls, get_sel)), "Q@:");
    }

    static CUSTOM_RETAIN_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static CUSTOM_RELEASE_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static SELF_FREE_DEALLOC_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    extern "C-unwind" fn custom_rr_retain(obj: *mut c_void, sel: *const c_char) -> *mut c_void {
        CUSTOM_RETAIN_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // Simulate `[super retain]` calling NSObject's default retain without recursing.
        dispatch::nsobject_retain(obj, sel)
    }

    extern "C-unwind" fn custom_rr_release(obj: *mut c_void, sel: *const c_char) {
        CUSTOM_RELEASE_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        dispatch::nsobject_release(obj, sel);
    }

    extern "C-unwind" fn self_freeing_dealloc(obj: *mut c_void, _sel: *const c_char) {
        SELF_FREE_DEALLOC_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        runtime::objc_destructInstance(obj);
        // Simulate `-[__SwiftValue dealloc]` freeing caller-managed storage itself.
        unsafe {
            extern "C" { fn free(ptr: *mut c_void); }
            free(obj);
        }
    }

    #[test]
    fn custom_retain_release_and_self_freeing_constructed_dealloc() {
        let cname = CString::new("ObuntuCustomRRTestCls").unwrap();
        let cls = runtime::objc_allocateClassPair(std::ptr::null(), cname.as_ptr(), 0);
        runtime::class_addMethod(cls, selector::intern_sel("retain"), custom_rr_retain as *const c_void, std::ptr::null());
        runtime::class_addMethod(cls, selector::intern_sel("release"), custom_rr_release as *const c_void, std::ptr::null());
        runtime::objc_registerClassPair(cls);

        let r0 = CUSTOM_RETAIN_CALLS.load(std::sync::atomic::Ordering::SeqCst);
        let d0 = CUSTOM_RELEASE_CALLS.load(std::sync::atomic::Ordering::SeqCst);
        let inst = runtime::objc_alloc_init(cls);
        assert_eq!(runtime::objc_retain_count(inst), 1);
        runtime::objc_retain(inst);
        assert_eq!(CUSTOM_RETAIN_CALLS.load(std::sync::atomic::Ordering::SeqCst), r0 + 1);
        assert_eq!(runtime::objc_retain_count(inst), 2);
        runtime::objc_release(inst);
        assert_eq!(CUSTOM_RELEASE_CALLS.load(std::sync::atomic::Ordering::SeqCst), d0 + 1);
        assert_eq!(runtime::objc_retain_count(inst), 1);
        runtime::objc_release(inst);
        assert_eq!(CUSTOM_RELEASE_CALLS.load(std::sync::atomic::Ordering::SeqCst), d0 + 2);
        assert!(!runtime::is_objc_instance(inst));

        // Caller-managed `objc_constructInstance` whose `dealloc` frees `obj` itself
        // (matching `libswiftCore.dylib`'s `-[__SwiftValue dealloc]`) must not touch `*obj`
        // or double-free after `dealloc` returns.
        let sv_name = CString::new("ObuntuSelfFreeingConstructedCls").unwrap();
        let sv_cls = runtime::objc_allocateClassPair(std::ptr::null(), sv_name.as_ptr(), 32);
        runtime::class_addMethod(sv_cls, selector::intern_sel("dealloc"), self_freeing_dealloc as *const c_void, std::ptr::null());
        runtime::objc_registerClassPair(sv_cls);

        let f0 = SELF_FREE_DEALLOC_CALLS.load(std::sync::atomic::Ordering::SeqCst);
        extern "C" { fn calloc(nmemb: usize, size: usize) -> *mut c_void; }
        let raw = unsafe { calloc(1, 48) };
        let obj = runtime::objc_constructInstance(sv_cls, raw);
        assert!(runtime::is_objc_instance(obj));
        runtime::objc_release(obj);
        assert_eq!(SELF_FREE_DEALLOC_CALLS.load(std::sync::atomic::Ordering::SeqCst), f0 + 1);
        assert!(!runtime::is_objc_instance(obj));
    }
}
