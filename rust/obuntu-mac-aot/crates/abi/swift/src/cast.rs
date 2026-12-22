//! Swift 5/6 dynamic casts (`swift_dynamicCast*`), dynamic type inspection, and KeyPath runtime.

use crate::concurrency::{swift_getObjectType, SWIFT_ISA_MASK};
use crate::heap::{swift_allocObject, swift_release, swift_retain, SwiftHeapObject};
use crate::metadata::{
    generic_type_num_key_args, lookup_existential_info, metadata_align, metadata_is_non_inline,
    metadata_kind, metadata_size, swift_conformsToProtocol,
    swift_getObjCClassFromMetadata, swift_storeEnumTagSinglePayloadGeneric, vwt_copy_or_take,
    vwt_destroy_value, KIND_CLASS, KIND_ENUM, KIND_EXISTENTIAL, KIND_OBJC_CLASS_WRAPPER,
    KIND_OPTIONAL, KIND_STRUCT,
};
use obuntu_abi_objc::macho_init::canonical_objc_class;
use obuntu_abi_objc::runtime::{
    class_getSuperclass, is_objc_instance, objc_opt_isKindOfClass, object_getClass, ObjcClass,
};
use std::ffi::{c_char, c_void};

fn types_equivalent(a: *const c_void, b: *const c_void) -> bool {
    if a == b {
        return true;
    }
    if a.is_null() || b.is_null() {
        return false;
    }
    let ka = metadata_kind(a);
    let kb = metadata_kind(b);
    if ka != kb {
        return false;
    }
    if ka == KIND_STRUCT || ka == KIND_ENUM {
        let da = unsafe { *((a as *const usize).add(1)) };
        let db = unsafe { *((b as *const usize).add(1)) };
        if da >= 0x1000 && da == db {
            let flags = unsafe { *(da as *const u32) };
            let is_generic = (flags & 0x80) != 0;
            if !is_generic {
                return true;
            }
            let Some(nargs) = generic_type_num_key_args(da as *const c_void) else {
                return false;
            };
            if nargs == 0 || nargs > 16 {
                return false;
            }
            for i in 0..nargs {
                let ai = unsafe { *((a as *const usize).add(2 + i)) };
                let bi = unsafe { *((b as *const usize).add(2 + i)) };
                if ai != bi {
                    return false;
                }
            }
            return true;
        }
    }
    false
}

/// Spec-accurate Swift 5/6 dynamic cast supporting protocol existentials (`Any` and `any P1 & P2`,
/// both opaque and class-constrained), `Optional<T>` unwrap & wrap, `TakeOnSuccess`/`DestroyOnFailure`,
/// Swift class hierarchies, and ObjC bridges.
pub extern "C" fn swift_dynamicCast(
    dest: *mut c_void,
    src: *mut c_void,
    src_type: *const c_void,
    target_type: *const c_void,
    flags: usize,
) -> bool {
    if dest.is_null() || src.is_null() || src_type.is_null() || target_type.is_null() {
        return false;
    }
    let take_on_success = (flags & 0x2) != 0;
    let destroy_on_failure = (flags & 0x4) != 0;

    let fail = || -> bool {
        if destroy_on_failure {
            vwt_destroy_value(src, src_type);
        }
        false
    };

    if types_equivalent(src_type, target_type) {
        vwt_copy_or_take(dest, src, target_type, take_on_success);
        return true;
    }

    let src_kind = metadata_kind(src_type);
    let dst_kind = metadata_kind(target_type);

    // 0. Unwrap source `Optional<T>` (`KIND_OPTIONAL`)
    if src_kind == KIND_OPTIONAL {
        let src_inner = unsafe { *((src_type as *const usize).add(2)) as *const c_void };
        if src_inner.is_null() || src_inner == src_type {
            return fail();
        }
        let is_none = crate::metadata::value_enum_tag_single_payload(src_inner, src as *const u8, 1) != 0;
        if is_none {
            if dst_kind == KIND_OPTIONAL {
                let dst_inner = unsafe { *((target_type as *const usize).add(2)) as *const c_void };
                if !dst_inner.is_null() {
                    crate::metadata::value_store_enum_tag_single_payload(dst_inner, dest as *mut u8, 1, 1);
                    return true;
                }
            }
            return fail();
        }
        return swift_dynamicCast(dest, src, src_inner, target_type, flags);
    }

    // The value in an `AnyHashable`, or an `AnyHashable` of any `Hashable` value
    let any_hashable = crate::any_hashable::any_hashable_type() as *const c_void;
    if src_type == any_hashable && dst_kind != KIND_EXISTENTIAL && dst_kind != KIND_OPTIONAL {
        let (value, ty) = crate::any_hashable::project(src as u64);
        // A box may be shared: copy out of it.
        if !swift_dynamicCast(dest, value as *mut c_void, ty as *const c_void, target_type, flags & !0x6) {
            return fail();
        }
        if take_on_success {
            vwt_destroy_value(src, src_type);
        }
        return true;
    }
    if target_type == any_hashable && src_kind != KIND_EXISTENTIAL {
        let table = swift_conformsToProtocol(src_type, crate::rt::known_protocol("SH") as *const c_void) as u64;
        if table != 0 {
            let ty = src_type as u64;
            let copy = crate::rt::alloc(metadata_size(src_type).max(1), metadata_align(src_type).saturating_sub(1));
            vwt_copy_or_take(copy as *mut c_void, src, src_type, take_on_success);
            crate::any_hashable::wrap(dest as u64, copy, ty, table);
            crate::rt::dealloc(copy);
            return true;
        }
    }

    // 1. Unwrap source existential (`Any` / `any Protocol`) and cast its dynamic concrete value
    if src_kind == KIND_EXISTENTIAL {
        if crate::metadata::is_error_existential(src_type) {
            // The value stays in its box, which other references may share: copy it out.
            let err = unsafe { *(src as *const *mut c_void) };
            if err.is_null() {
                return fail();
            }
            let mut scratch = std::ptr::null_mut();
            let mut v = std::mem::MaybeUninit::<crate::stdlib::ErrorValueResult>::uninit();
            crate::stdlib::swift_getErrorValue(err, &mut scratch, v.as_mut_ptr());
            let v = unsafe { v.assume_init() };
            if v.type_meta == src_type || !swift_dynamicCast(dest, v.value, v.type_meta, target_type, flags & !0x6) {
                return fail();
            }
            if take_on_success {
                vwt_destroy_value(src, src_type);
            }
            return true;
        }
        let is_class_bound = lookup_existential_info(src_type)
            .is_some_and(|info| info.class_constraint == 0);
        if is_class_bound {
            let obj = unsafe { *(src as *const *mut c_void) };
            if obj.is_null() {
                return fail();
            }
            let dyn_type = swift_getObjectType(obj);
            if dyn_type.is_null() || dyn_type == src_type {
                return fail();
            }
            let ok = swift_dynamicCast(dest, src, dyn_type, target_type, flags & !0x4);
            return if ok { true } else { fail() };
        } else {
            let inner_type = unsafe { *((src as *const usize).add(3)) as *const c_void };
            if inner_type.is_null() || inner_type == src_type {
                return fail();
            }
            if !metadata_is_non_inline(inner_type) {
                let ok = swift_dynamicCast(dest, src, inner_type, target_type, flags & !0x4);
                return if ok { true } else { fail() };
            } else {
                let boxed = unsafe { *(src as *const *mut u8) };
                if boxed.is_null() {
                    return fail();
                }
                let align_mask = metadata_align(inner_type).saturating_sub(1);
                let payload_off = (16 + align_mask) & !align_mask;
                let inner_ptr = unsafe { boxed.add(payload_off) as *mut c_void };
                // Copy out of the shared heap box (never take in-place from a shared box), then
                // release the outer box if TakeOnSuccess was requested.
                let ok = swift_dynamicCast(dest, inner_ptr, inner_type, target_type, flags & !0x6);
                if ok {
                    if take_on_success {
                        swift_release(boxed as *mut SwiftHeapObject);
                    }
                    return true;
                }
                return fail();
            }
        }
    }

    // 2. Box concrete value into existential (`Any` or `any P1 & P2...`)
    if dst_kind == KIND_EXISTENTIAL {
        let (class_constraint, superclass, protocols) = match lookup_existential_info(target_type) {
            Some(info) => (info.class_constraint, info.superclass, info.protocols),
            None => (1, 0, Vec::new()),
        };

        let is_src_class = src_kind == KIND_CLASS || src_kind >= 0x10000;
        let effective_src_type = if is_src_class {
            let obj = unsafe { *(src as *const *mut c_void) };
            if !obj.is_null() {
                let dyn_t = swift_getObjectType(obj);
                if !dyn_t.is_null() { dyn_t } else { src_type }
            } else {
                src_type
            }
        } else {
            src_type
        };

        if superclass != 0 {
            let obj = unsafe { *(src as *const *mut c_void) };
            if swift_dynamicCastClass(obj, superclass as *const c_void).is_null() {
                return fail();
            }
        }

        // Verify ALL protocol conformances before succeeding and populate witness tables.
        let mut wts = Vec::with_capacity(protocols.len());
        for proto in protocols {
            let mut wt = swift_conformsToProtocol(effective_src_type, proto as *const c_void);
            if wt.is_null() && effective_src_type != src_type {
                wt = swift_conformsToProtocol(src_type, proto as *const c_void);
            }
            if wt.is_null() {
                return fail();
            }
            wts.push(wt as usize);
        }

        if class_constraint == 0 {
            // Class-constrained existential container: `[obj_ptr, wt0, wt1, ...]`
            let obj = unsafe { *(src as *const usize) };
            if obj == 0 {
                return fail();
            }
            if !take_on_success {
                swift_retain(obj as *mut SwiftHeapObject);
            }
            unsafe {
                let out = dest as *mut usize;
                *out = obj;
                for (i, &wt) in wts.iter().enumerate() {
                    *out.add(1 + i) = wt;
                }
            }
            return true;
        }

        // Opaque existential container: `[val0, val1, val2, effective_src_type, wt0, wt1, ...]`
        let total_bytes = (4 + wts.len()) * std::mem::size_of::<usize>();
        unsafe {
            std::ptr::write_bytes(dest as *mut u8, 0, total_bytes);
            if is_src_class {
                let obj = *(src as *const usize);
                if !take_on_success && obj != 0 {
                    swift_retain(obj as *mut SwiftHeapObject);
                }
                *(dest as *mut usize) = obj;
            } else if !metadata_is_non_inline(effective_src_type) {
                vwt_copy_or_take(dest, src, effective_src_type, take_on_success);
            } else {
                let sz = metadata_size(effective_src_type);
                let align_mask = metadata_align(effective_src_type).saturating_sub(1);
                let payload_off = (16 + align_mask) & !align_mask;
                let boxed = swift_allocObject(effective_src_type, payload_off + sz, align_mask.max(15));
                if boxed.is_null() {
                    return fail();
                }
                vwt_copy_or_take(
                    (boxed as *mut u8).add(payload_off) as *mut c_void,
                    src,
                    effective_src_type,
                    take_on_success,
                );
                *(dest as *mut *mut SwiftHeapObject) = boxed;
            }
            let out = dest as *mut usize;
            *out.add(3) = effective_src_type as usize;
            for (i, &wt) in wts.iter().enumerate() {
                *out.add(4 + i) = wt;
            }
        }
        return true;
    }

    // 3. Cast into `Optional<U>` (`KIND_OPTIONAL`)
    if dst_kind == KIND_OPTIONAL {
        let inner = unsafe { *((target_type as *const usize).add(2)) as *const c_void };
        if !inner.is_null()
            && inner != target_type
            && swift_dynamicCast(dest, src, src_type, inner, flags & !0x4)
        {
            swift_storeEnumTagSinglePayloadGeneric(dest, 0, 1, inner, None);
            return true;
        }
        return fail();
    }

    // 4. ObjC class wrapper cast
    if dst_kind == KIND_OBJC_CLASS_WRAPPER {
        let obj = unsafe { *(src as *const *mut c_void) };
        let cls = swift_getObjCClassFromMetadata(target_type);
        if !swift_dynamicCastObjCClass(obj, cls).is_null() {
            if !take_on_success && !obj.is_null() {
                swift_retain(obj as *mut SwiftHeapObject);
            }
            unsafe {
                *(dest as *mut *mut c_void) = obj;
            }
            return true;
        }
        return fail();
    }

    // 5. Swift/ObjC class hierarchy cast
    if (src_kind == KIND_CLASS || src_kind >= 0x10000)
        && (dst_kind == KIND_CLASS || dst_kind >= 0x10000)
    {
        let obj = unsafe { *(src as *const *mut c_void) };
        if !swift_dynamicCastClass(obj, target_type).is_null() {
            if !take_on_success && !obj.is_null() {
                swift_retain(obj as *mut SwiftHeapObject);
            }
            unsafe {
                *(dest as *mut *mut c_void) = obj;
            }
            return true;
        }
    }

    // 6. A Swift value from the Objective-C object it bridges to
    if src_kind == KIND_CLASS || src_kind >= 0x10000 || src_kind == KIND_OBJC_CLASS_WRAPPER {
        let obj = unsafe { *(src as *const u64) };
        if crate::from_objc::bridge(obj, target_type as u64, dest as u64) {
            if take_on_success {
                crate::rt::release(obj);
            }
            return true;
        }
    }

    fail()
}

/// Resolve a raw Mach-O or Swift-wrapped class pointer to its canonical realized `ObjcClass*`.
fn canonicalize_target_class(target: *const c_void) -> *const c_void {
    if target.is_null() {
        return std::ptr::null();
    }
    if let Some(canon) = canonical_objc_class(target as usize) {
        return canon as *const c_void;
    }
    let unwrapped = swift_getObjCClassFromMetadata(target);
    if !unwrapped.is_null() {
        if let Some(canon) = canonical_objc_class(unwrapped as usize) {
            return canon as *const c_void;
        }
        return unwrapped;
    }
    target
}

/// Walk the Objective-C superclass chain (`object_getClass` -> `class_getSuperclass`)
/// checking whether `cls` is equal to or inherits from `target`.
fn objc_class_inherits_from(mut cls: *const ObjcClass, target: *const ObjcClass) -> bool {
    if cls.is_null() || target.is_null() {
        return false;
    }
    let canon_target = canonical_objc_class(target as usize).unwrap_or(target as usize);
    for _ in 0..64 {
        if cls.is_null() {
            break;
        }
        let cur = cls as usize;
        let canon_cur = canonical_objc_class(cur).unwrap_or(cur);
        if cur == target as usize || cur == canon_target || canon_cur == target as usize || canon_cur == canon_target {
            return true;
        }
        let sup = class_getSuperclass(cls);
        if sup == cls {
            break;
        }
        cls = sup;
    }
    false
}

pub extern "C" fn swift_dynamicCastClass(
    obj: *mut c_void,
    target_type: *const c_void,
) -> *mut c_void {
    if obj.is_null() || target_type.is_null() {
        return std::ptr::null_mut();
    }
    let canon_target = canonicalize_target_class(target_type);

    if is_objc_instance(obj) {
        let obj_cls = object_getClass(obj);
        if objc_class_inherits_from(obj_cls, canon_target as *const ObjcClass)
            || objc_class_inherits_from(obj_cls, target_type as *const ObjcClass)
        {
            return obj;
        }
        if !canon_target.is_null() && objc_opt_isKindOfClass(obj, canon_target as *const ObjcClass) {
            return obj;
        }
        return std::ptr::null_mut();
    }

    let isa = (unsafe { *(obj as *const usize) } & SWIFT_ISA_MASK) as *const c_void;
    let canon_isa = canonicalize_target_class(isa);
    if isa == target_type
        || isa == canon_target
        || (!canon_isa.is_null() && (canon_isa == target_type || canon_isa == canon_target))
    {
        return obj;
    }
    if !canon_isa.is_null()
        && obuntu_abi_objc::runtime::is_known_objc_class(canon_isa as usize)
        && objc_class_inherits_from(canon_isa as *const ObjcClass, canon_target as *const ObjcClass)
    {
        return obj;
    }
    std::ptr::null_mut()
}

pub extern "C" fn swift_dynamicCastClassUnconditional(
    obj: *mut c_void,
    target_type: *const c_void,
    _file: *const c_char,
    _line: u32,
    _col: u32,
) -> *mut c_void {
    let cast = swift_dynamicCastClass(obj, target_type);
    if !cast.is_null() {
        cast
    } else {
        obj
    }
}

pub extern "C" fn swift_dynamicCastObjCClass(
    obj: *mut c_void,
    target_class: *const c_void,
) -> *mut c_void {
    if obj.is_null() || target_class.is_null() {
        return std::ptr::null_mut();
    }
    let canon_target = canonicalize_target_class(target_class);
    let cls = canon_target as *const ObjcClass;
    if is_objc_instance(obj) {
        let obj_cls = object_getClass(obj);
        if objc_class_inherits_from(obj_cls, cls)
            || objc_class_inherits_from(obj_cls, target_class as *const ObjcClass)
            || (!cls.is_null() && objc_opt_isKindOfClass(obj, cls))
        {
            return obj;
        }
    }
    let isa = (unsafe { *(obj as *const usize) } & SWIFT_ISA_MASK) as *const c_void;
    let canon_isa = canonicalize_target_class(isa);
    if isa == target_class
        || isa == canon_target
        || (!canon_isa.is_null() && (canon_isa == target_class || canon_isa == canon_target))
    {
        obj
    } else {
        std::ptr::null_mut()
    }
}

pub extern "C" fn swift_dynamicCastObjCClassUnconditional(
    obj: *mut c_void,
    target_class: *const c_void,
    _file: *const c_char,
    _line: u32,
    _col: u32,
) -> *mut c_void {
    let cast = swift_dynamicCastObjCClass(obj, target_class);
    if !cast.is_null() {
        cast
    } else {
        obj
    }
}

pub extern "C" fn swift_dynamicCastObjCProtocolConditional(
    obj: *mut c_void,
    _num_protocols: usize,
    _protocols: *const *const c_void,
) -> *mut c_void {
    if obj.is_null() {
        std::ptr::null_mut()
    } else {
        obj
    }
}

pub extern "C" fn swift_dynamicCastObjCProtocolUnconditional(
    obj: *mut c_void,
    num_protocols: usize,
    protocols: *const *const c_void,
    _file: *const c_char,
    _line: u32,
    _col: u32,
) -> *mut c_void {
    swift_dynamicCastObjCProtocolConditional(obj, num_protocols, protocols)
}

pub extern "C" fn swift_dynamicCastForeignClass(
    obj: *mut c_void,
    target_type: *const c_void,
) -> *mut c_void {
    if obj.is_null() {
        return std::ptr::null_mut();
    }
    if target_type.is_null() {
        return obj;
    }
    if is_objc_instance(obj) {
        let cast = swift_dynamicCastObjCClass(obj, target_type);
        if !cast.is_null() {
            return cast;
        }
    }
    obj
}

pub extern "C" fn swift_dynamicCastMetatype(
    src_type: *const c_void,
    target_type: *const c_void,
) -> *const c_void {
    if src_type.is_null() || target_type.is_null() {
        return std::ptr::null();
    }
    if src_type == target_type {
        return src_type;
    }
    let src_cls = swift_getObjCClassFromMetadata(src_type);
    let dst_cls = swift_getObjCClassFromMetadata(target_type);
    if !src_cls.is_null() && src_cls == dst_cls {
        return src_type;
    }
    std::ptr::null()
}

pub extern "C" fn swift_dynamicCastMetatypeUnconditional(
    src_type: *const c_void,
    target_type: *const c_void,
    _file: *const c_char,
    _line: u32,
    _col: u32,
) -> *const c_void {
    let cast = swift_dynamicCastMetatype(src_type, target_type);
    if !cast.is_null() {
        cast
    } else {
        src_type
    }
}

pub extern "C" fn swift_dynamicCastUnknownClass(
    obj: *mut c_void,
    target_type: *const c_void,
) -> *mut c_void {
    if obj.is_null() || target_type.is_null() {
        return std::ptr::null_mut();
    }
    if is_objc_instance(obj) {
        return swift_dynamicCastObjCClass(obj, target_type);
    }
    swift_dynamicCastClass(obj, target_type)
}

pub extern "C" fn swift_dynamicCastUnknownClassUnconditional(
    obj: *mut c_void,
    target_type: *const c_void,
    file: *const c_char,
    line: u32,
    col: u32,
) -> *mut c_void {
    let cast = swift_dynamicCastUnknownClass(obj, target_type);
    if !cast.is_null() {
        cast
    } else {
        let _ = (file, line, col);
        obj
    }
}

pub extern "C" fn swift_getDynamicType(
    value: *const c_void,
    self_type: *const c_void,
    _existential_metatype: bool,
) -> *const c_void {
    if self_type.is_null() {
        return std::ptr::null();
    }
    let kind = metadata_kind(self_type);
    if kind == KIND_EXISTENTIAL && !value.is_null() {
        let inner = unsafe { *((value as *const usize).add(3)) as *const c_void };
        if !inner.is_null() {
            return inner;
        }
    }
    if !value.is_null() && (kind == 0 || kind >= 0x10000 || kind == KIND_OBJC_CLASS_WRAPPER) {
        let obj = unsafe { *(value as *const *const c_void) };
        if !obj.is_null() {
            if is_objc_instance(obj) {
                let cls = object_getClass(obj);
                if !cls.is_null() {
                    let raw_swift = unsafe { (*cls).raw_swift_cls };
                    if raw_swift >= 0x10000 && raw_swift < 0x0000_8000_0000_0000 {
                        return raw_swift as *const c_void;
                    }
                    return crate::metadata::swift_getObjCClassMetadata(cls as *const c_void);
                }
            }
            if (obj as usize) >= 0x1000 {
                let isa = swift_getObjectType(obj);
                if !isa.is_null() {
                    return isa;
                }
            }
        }
    }
    self_type
}

// --- KeyPath Runtime ---

pub use crate::keypath::{swift_getKeyPath, SwiftKeyPathObject};

pub extern "C" fn swift_copyKeyPathTrivialIndices(
    src: *const c_void,
    dst: *mut c_void,
    bytes: usize,
) {
    if !src.is_null() && !dst.is_null() && bytes > 0 {
        unsafe {
            std::ptr::copy_nonoverlapping(src as *const u8, dst as *mut u8, bytes);
        }
    }
}
