//! Objective-C interoperability for the Swift runtime:
//! - `SwiftObject` (`_TtCs12_SwiftObject`): the root Objective-C class of pure
//!   Swift classes, forwarding ObjC retain/release/autorelease/isDeallocating
//!   to Swift native reference counting.
//! - Object classification (`is_native_object`) so `swift_unknownObject*`,
//!   `swift_bridgeObject*`, and ObjC ARC agree on every object.
//! - ObjC class metadata wrapping (`swift_getObjCClassMetadata`,
//!   `swift_getObjCClassFromMetadata`, `swift_getObjCClassFromObject`,
//!   `swift_getInitializedObjCClass`).
//! - Registering dynamically constructed Swift classes in Obuntu's ObjC runtime.

#![allow(non_snake_case, dead_code)]

use super::abi::{rd64, wr64};
use super::{heap, metadata};
use crate::frameworks::objc;
use std::sync::OnceLock;

// ---------------------------------------------------------------- SwiftObject root class

extern "C" fn swiftobj_retain(this: u64, _cmd: u64) -> u64 {
    heap::swift_retain(this)
}
extern "C" fn swiftobj_release(this: u64, _cmd: u64) {
    heap::swift_release(this);
}
extern "C" fn swiftobj_autorelease(this: u64, _cmd: u64) -> u64 {
    objc::push_autorelease(this)
}
extern "C" fn swiftobj_try_retain(this: u64, _cmd: u64) -> u64 {
    (heap::swift_tryRetain(this) != 0) as u64
}
extern "C" fn swiftobj_is_deallocating(this: u64, _cmd: u64) -> u64 {
    heap::is_deiniting(this) as u64
}
extern "C" fn swiftobj_retain_count(this: u64, _cmd: u64) -> u64 {
    heap::swift_retainCount(this) as u64
}
extern "C" fn swiftobj_dealloc(this: u64, _cmd: u64) {
    // Pure Swift classes are destroyed via their heap destroyer; if ObjC calls
    // -dealloc directly on a SwiftObject, release through Swift dealloc.
    heap::swift_deallocObject(this, 0, 0);
}
extern "C" fn swiftobj_class(this: u64, _cmd: u64) -> u64 {
    rd64(this)
}
extern "C" fn swiftobj_self(this: u64, _cmd: u64) -> u64 {
    this
}
extern "C" fn swiftobj_is_equal(this: u64, _cmd: u64, other: u64) -> u64 {
    (this == other) as u64
}
extern "C" fn swiftobj_hash(this: u64, _cmd: u64) -> u64 {
    this
}
extern "C" fn swiftobj_allows_weak(this: u64, _cmd: u64) -> u64 {
    (!heap::is_deiniting(this)) as u64
}
extern "C" fn swiftobj_retain_weak(this: u64, _cmd: u64) -> u64 {
    (heap::swift_tryRetain(this) != 0) as u64
}

/// The `SwiftObject` (`_TtCs12_SwiftObject`) root class.
/// Instance size is 16 bytes (isa + Swift refCounts word).
pub fn swift_object_class() -> u64 {
    static CLS: OnceLock<u64> = OnceLock::new();
    *CLS.get_or_init(|| {
        let ns = objc::nsobject();
        // NSObject has instance_size 8; +8 extra gives 16 bytes (isa + refCounts).
        let cls = objc::define_class("_TtCs12_SwiftObject", ns, 8);
        objc::replace_method(cls, "retain", swiftobj_retain as *const () as u64, "@@:", false);
        objc::replace_method(cls, "release", swiftobj_release as *const () as u64, "v@:", false);
        objc::replace_method(cls, "autorelease", swiftobj_autorelease as *const () as u64, "@@:", false);
        objc::replace_method(cls, "_tryRetain", swiftobj_try_retain as *const () as u64, "B@:", false);
        objc::replace_method(cls, "_isDeallocating", swiftobj_is_deallocating as *const () as u64, "B@:", false);
        objc::replace_method(cls, "retainCount", swiftobj_retain_count as *const () as u64, "Q@:", false);
        objc::replace_method(cls, "dealloc", swiftobj_dealloc as *const () as u64, "v@:", false);
        objc::replace_method(cls, "class", swiftobj_class as *const () as u64, "#@:", false);
        objc::replace_method(cls, "self", swiftobj_self as *const () as u64, "@@:", false);
        objc::replace_method(cls, "isEqual:", swiftobj_is_equal as *const () as u64, "B@:@", false);
        objc::replace_method(cls, "hash", swiftobj_hash as *const () as u64, "Q@:", false);
        objc::replace_method(cls, "allowsWeakReference", swiftobj_allows_weak as *const () as u64, "B@:", false);
        objc::replace_method(cls, "retainWeakReference", swiftobj_retain_weak as *const () as u64, "B@:", false);
        // Also alias `SwiftObject` and `_SwiftObject` to the same class object.
        objc::alias_class_name("SwiftObject", cls);
        objc::alias_class_name("_SwiftObject", cls);
        cls
    })
}

pub fn swift_object_metaclass() -> u64 {
    objc::class_metaclass(swift_object_class())
}

// ---------------------------------------------------------------- native vs ObjC classification

/// True when `obj` uses Swift inline/side-table refcounting rather than ObjC
/// side-table refcounting.
#[inline]
pub fn is_native_object(obj: u64) -> bool {
    if obj < 0x10000 || obj >= 0x0000_8000_0000_0000 || (obj & heap::OBJC_TAG_BITS) != 0 {
        return false;
    }
    if obj < 0x1_0000_0000 && crate::loader::segment_prot(obj).is_none() {
        if std::env::var_os("OBUNTU_MAC_SWIFT_GUARD").is_some() {
            let lr = crate::rosetta::current_guest_lr();
            eprintln!(
                "!!! is_native_object LOW/UNMAPPED obj={obj:#x} guest_lr={} !!!",
                if lr != 0 { crate::loader::describe(lr) } else { "host".into() }
            );
        }
        return false;
    }
    if crate::frameworks::dispatch::is_static_sentinel(obj) {
        return false;
    }
    if crate::frameworks::corefoundation::cf::type_id(obj as _) != 0 {
        return false;
    }
    let md = rd64(obj);
    if md < 0x10000 || md >= 0x0000_8000_0000_0000 || (md & 7) != 0 {
        return false;
    }
    if md == super::errors::native_nserror_class() || md == swift_object_class() {
        return true;
    }
    let md_is_objc = objc::class_is_registered(md);
    if !md_is_objc
        && crate::loader::segment_prot(md).is_none()
        && !super::arena::contains(md)
    {
        return false;
    }
    let k = rd64(md);
    if matches!(
        k,
        metadata::K_HEAP_LOCAL
            | metadata::K_HEAP_GENERIC_LOCAL
            | metadata::K_ERROR_OBJECT
            | metadata::K_TASK
            | metadata::K_JOB
    ) {
        return true;
    }
    metadata::class_uses_swift_refcounting(md)
}

/// Called by `swift_deallocObject` right before a native Swift object is freed.
/// Releases any Objective-C associated objects attached to it.
pub fn will_free_native(obj: u64) {
    objc::remove_associated_objects(obj);
    super::combine::classes::forget_object(obj);
}

/// For a Swift class whose ObjC ancestor uses ObjC reference counting:
/// run `objc_destructInstance`-equivalent cleanup (associated objects + ObjC
/// weak slots) and free the instance.
pub fn objc_destruct_and_free(obj: u64) {
    super::combine::classes::forget_object(obj);
    objc::destruct_and_free_object(obj);
}

// ---------------------------------------------------------------- ObjC runtime bridge helpers

#[inline]
pub fn objc_retain(obj: u64) -> u64 {
    if obj == 0 || (obj & heap::OBJC_TAG_BITS) != 0 {
        return obj;
    }
    if is_native_object(obj) {
        return heap::swift_retain(obj);
    }
    objc::retain_object(obj)
}

#[inline]
pub fn objc_release(obj: u64) {
    if obj == 0 || (obj & heap::OBJC_TAG_BITS) != 0 {
        return;
    }
    if is_native_object(obj) {
        heap::swift_release(obj);
        return;
    }
    objc::release_object(obj);
}

#[inline]
pub fn objc_autorelease(obj: u64) -> u64 {
    if obj == 0 || (obj & heap::OBJC_TAG_BITS) != 0 {
        return obj;
    }
    objc::autorelease_object(obj)
}

#[inline]
pub fn objc_init_weak(slot: u64, obj: u64) {
    unsafe { objc::init_weak_slot(slot as *mut u64, obj) };
}

#[inline]
pub fn objc_load_weak_retained(slot: u64) -> u64 {
    unsafe { objc::load_weak_retained_slot(slot as *mut u64) }
}

#[inline]
pub fn objc_destroy_weak(slot: u64) {
    unsafe { objc::destroy_weak_slot(slot as *mut u64) };
}

#[inline]
pub fn objc_copy_weak(dst: u64, src: u64) {
    unsafe { objc::copy_weak_slot(dst as *mut u64, src as *mut u64) };
}

#[inline]
pub fn objc_move_weak(dst: u64, src: u64) {
    unsafe { objc::move_weak_slot(dst as *mut u64, src as *mut u64) };
}

/// Register a Swift class metadata pointer with the ObjC runtime so
/// `objc_msgSend`, `isKindOfClass:`, `class_getName`, and `NSClassFromString`
/// recognize it seamlessly.
pub fn register_swift_class_with_objc(cls: u64, superclass: u64, name: &str, instance_size: u32, uses_swift_rc: bool) {
    if cls == 0 {
        return;
    }
    let meta = rd64(cls);
    let sup = if superclass != 0 { superclass } else { swift_object_class() };
    objc::register_external_class(cls, meta, sup, name, instance_size, !uses_swift_rc);
}

/// True if `sub_cls` is `super_cls` or inherits from it (works for both Swift
/// class metadata and ObjC classes).
pub fn is_subclass_of(sub_cls: u64, super_cls: u64) -> bool {
    let valid_ptr = |p: u64| p >= 0x10000 && p < 0x0000_8000_0000_0000 && (p & 7) == 0;
    if !valid_ptr(sub_cls) || super_cls == 0 {
        return false;
    }
    let mut c = sub_cls;
    for _ in 0..128 {
        if c == super_cls {
            return true;
        }
        let next = rd64(c + 8);
        if !valid_ptr(next) || next == c {
            break;
        }
        c = next;
    }
    false
}

// ---------------------------------------------------------------- Swift runtime C entry points

/// `swift_getObjCClassMetadata(theClass)`: returns Swift metadata for an ObjC
/// or Swift class object. Swift classes are their own metadata; pure ObjC
/// classes are wrapped in `K_OBJC_WRAPPER`.
pub extern "C" fn swift_getObjCClassMetadata(cls: u64) -> u64 {
    if cls == 0 {
        return 0;
    }
    if metadata::is_swift_class(cls) {
        return cls;
    }
    metadata::objc_wrapper(cls)
}

/// `swift_getObjCClassFromMetadata(metadata)`: extracts the ObjC Class pointer
/// from a class or ObjC-wrapper metadata (or 0 if not a class).
pub extern "C" fn swift_getObjCClassFromMetadata(md: u64) -> u64 {
    if md == 0 {
        return 0;
    }
    metadata::class_object_of(md)
}

/// `swift_getObjCClassFromObject(object)`: ObjC Class of an instance (handles
/// tagged pointers and nil).
pub extern "C" fn swift_getObjCClassFromObject(obj: u64) -> u64 {
    if obj == 0 {
        return 0;
    }
    objc::object_get_class(obj)
}

/// `swift_getInitializedObjCClass(c)`: ensures `+initialize` has run for `c`
/// and returns `c`.
pub extern "C" fn swift_getInitializedObjCClass(cls: u64) -> u64 {
    if cls == 0 {
        return 0;
    }
    // Sending `self` triggers lazy `+initialize` in Obuntu's ObjC runtime for
    // ObjC classes; pure Swift classes with no ObjC registration can be returned directly.
    if objc::class_is_registered(cls) {
        let _ = unsafe { objc::msg_send(cls, "self", &[]) };
    }
    cls
}

/// `swift_getObjectType(object)`: returns the Swift type metadata of any class
/// instance (Swift or ObjC, including tagged pointers).
pub extern "C" fn swift_getObjectType(obj: u64) -> u64 {
    if obj == 0 {
        return 0;
    }
    let cls = objc::object_get_class(obj);
    swift_getObjCClassMetadata(cls)
}

/// `swift_isaMask`: on x86_64 Obuntu uses plain pointer isas (no non-pointer isa).
#[no_mangle]
pub static OBUNTU_SWIFT_ISA_MASK: u64 = !0u64;

pub fn isa_mask_addr() -> u64 {
    &raw const OBUNTU_SWIFT_ISA_MASK as u64
}

/// Set isa on a newly minted class object cleanly (helper).
pub fn set_isa(obj: u64, cls: u64) {
    wr64(obj, cls);
}
