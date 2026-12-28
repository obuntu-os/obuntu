//! Shared type-checked payload-backed Objective-C class helpers for Foundation types.

use obuntu_abi_objc::runtime::{
    class_addMethod, class_add_class_method, class_createInstance, class_getInstanceSize,
    is_objc_instance, objc_allocateClassPair, objc_getClass, objc_msgSend, objc_registerClassPair,
    object_getClass, ObjcClass, ObjcObject,
};
use obuntu_abi_objc::selector::intern_sel;
use std::any::TypeId;
use std::ffi::{c_char, c_void, CString};

const PAYLOAD_MAGIC: u64 = 0x5041_594c_4f41_4431; // "PAYLOAD1"

#[repr(C)]
struct PayloadHeader {
    magic: u64,
    type_id: TypeId,
}

#[repr(C)]
struct PayloadBox<T> {
    header: PayloadHeader,
    value: T,
}

#[repr(C)]
pub struct PayloadObject<T = c_void> {
    pub header: ObjcObject,
    pub payload: *mut T,
}

#[inline]
fn has_payload_slot(obj: *const c_void) -> bool {
    if !is_objc_instance(obj) {
        return false;
    }
    let cls = object_getClass(obj);
    !cls.is_null() && class_getInstanceSize(cls) >= std::mem::size_of::<PayloadObject<c_void>>()
}

#[inline]
fn is_valid_payload_ptr(ptr: *const c_void) -> bool {
    let addr = ptr as usize;
    addr >= 0x1000 && addr < 0x0000_8000_0000_0000 && (addr & 7) == 0
}

pub fn define_class<T: 'static>(name: &str, superclass: *const ObjcClass) -> *mut ObjcClass {
    let cname = CString::new(name).unwrap();
    let existing = objc_getClass(cname.as_ptr());
    if !existing.is_null() {
        return existing as *mut ObjcClass;
    }
    let extra = if superclass.is_null() {
        std::mem::size_of::<*mut c_void>()
    } else {
        let base_min = std::mem::size_of::<PayloadObject<c_void>>();
        let sup_sz = unsafe { (*superclass).instance_size };
        base_min.saturating_sub(sup_sz)
    };
    let cls = objc_allocateClassPair(superclass, cname.as_ptr(), extra);
    add_method(cls, "dealloc", drop_payload_dealloc::<T> as *const c_void);
    objc_registerClassPair(cls);
    cls
}

pub fn add_method(cls: *mut ObjcClass, sel: &str, imp: *const c_void) {
    class_addMethod(cls, intern_sel(sel), imp, std::ptr::null());
}

/// Installs `imp` for `sel`, replacing an implementation the class already has (for
/// modules that supersede an earlier, less complete one).
pub fn override_method(cls: *mut ObjcClass, sel: &str, imp: *const c_void) {
    obuntu_abi_objc::runtime::class_replaceMethod(cls, intern_sel(sel), imp, std::ptr::null());
}

/// Class-method counterpart of `override_method`.
pub fn override_class_method(cls: *mut ObjcClass, sel: &str, imp: *const c_void) {
    if cls.is_null() {
        return;
    }
    let meta = unsafe { (*cls).isa as *mut ObjcClass };
    obuntu_abi_objc::runtime::class_replaceMethod(meta, intern_sel(sel), imp, std::ptr::null());
}

pub fn add_class_method(cls: *mut ObjcClass, sel: &str, imp: *const c_void) {
    class_add_class_method(cls, intern_sel(sel), imp);
}

fn box_payload<T: 'static>(value: T) -> *mut c_void {
    let boxed = Box::new(PayloadBox {
        header: PayloadHeader {
            magic: PAYLOAD_MAGIC,
            type_id: TypeId::of::<T>(),
        },
        value,
    });
    Box::into_raw(boxed) as *mut c_void
}

pub fn alloc_with_payload<T: 'static>(cls: *const ObjcClass, value: T) -> *mut c_void {
    let raw = class_createInstance(cls, 0);
    if raw.is_null() {
        return std::ptr::null_mut();
    }
    let boxed = box_payload(value);
    unsafe {
        (*(raw as *mut PayloadObject<c_void>)).payload = boxed;
    }
    raw
}

/// Replace or attach a type-checked `PayloadBox<T>` on an existing Foundation `ObjcObject`.
/// Safely drops any previous `PayloadBox<T>` with matching `TypeId`.
pub fn set_payload<T: 'static>(obj: *mut c_void, value: T) -> bool {
    if !has_payload_slot(obj) {
        return false;
    }
    let slot = unsafe { &mut (*(obj as *mut PayloadObject<c_void>)).payload };
    let prev = *slot;
    if is_valid_payload_ptr(prev) {
        let hdr = unsafe { &*(prev as *const PayloadHeader) };
        if hdr.magic == PAYLOAD_MAGIC && hdr.type_id == TypeId::of::<T>() {
            *slot = std::ptr::null_mut();
            unsafe {
                drop(Box::from_raw(prev as *mut PayloadBox<T>));
            }
        }
    }
    *slot = box_payload(value);
    true
}

/// Pin an ObjC instance's reference count to an immortal value so global singletons
/// (`___NSArray0__struct`, `___NSDictionary0__struct`, `NSProcessInfo.processInfo`, etc.) are never freed.
pub fn pin_immortal(obj: *mut c_void) -> *mut c_void {
    obuntu_abi_objc::runtime::pin_objc_immortal(obj)
}

/// Runtime-checked immutable reference to a Foundation object's `PayloadBox<T>`.
/// Returns `None` if `obj` is not a valid Foundation payload object or its stored `TypeId` != `T`.
///
/// # Safety
/// `obj` must be null or a readable pointer to a live object for lifetime `'a`.
pub unsafe fn payload_ref<'a, T: 'static>(obj: *const c_void) -> Option<&'a T> {
    if !has_payload_slot(obj) {
        // One of Core Foundation's objects: what is asked for is in its mirror.
        return crate::toll_free::mirror_of(obj).and_then(|m| unsafe { payload_ref::<T>(m) });
    }
    let ptr = unsafe { (*(obj as *const PayloadObject<c_void>)).payload };
    if !is_valid_payload_ptr(ptr) {
        return None;
    }
    let hdr = unsafe { &*(ptr as *const PayloadHeader) };
    if hdr.magic != PAYLOAD_MAGIC || hdr.type_id != TypeId::of::<T>() {
        return None;
    }
    Some(unsafe { &(*(ptr as *const PayloadBox<T>)).value })
}

/// Runtime-checked mutable reference to a Foundation object's `PayloadBox<T>`.
/// Returns `None` if `obj` is not a valid Foundation payload object or its stored `TypeId` != `T`.
///
/// # Safety
/// Caller must ensure exclusive mutable access to `obj`'s payload for lifetime `'a`.
pub unsafe fn payload_mut<'a, T: 'static>(obj: *mut c_void) -> Option<&'a mut T> {
    if !has_payload_slot(obj) {
        // One of Core Foundation's objects: what is asked for is in its mirror.
        return crate::toll_free::mirror_of(obj).and_then(|m| unsafe { payload_mut::<T>(m) });
    }
    let ptr = unsafe { (*(obj as *mut PayloadObject<c_void>)).payload };
    if !is_valid_payload_ptr(ptr) {
        return None;
    }
    let hdr = unsafe { &*(ptr as *const PayloadHeader) };
    if hdr.magic != PAYLOAD_MAGIC || hdr.type_id != TypeId::of::<T>() {
        return None;
    }
    Some(unsafe { &mut (*(ptr as *mut PayloadBox<T>)).value })
}

/// # Safety
/// Caller must ensure `obj` was allocated for a class whose payload type is `T`.
pub unsafe fn payload_init_if_null<T: Default + 'static>(obj: *mut c_void) -> Option<&'static T> {
    if !has_payload_slot(obj) {
        // One of Core Foundation's objects: what is asked for is in its mirror.
        return crate::toll_free::mirror_of(obj).and_then(|m| unsafe { payload_init_if_null::<T>(m) });
    }
    let slot = unsafe { &mut (*(obj as *mut PayloadObject<c_void>)).payload };
    if slot.is_null() {
        *slot = box_payload(T::default());
    }
    let ptr = *slot;
    if !is_valid_payload_ptr(ptr) {
        return None;
    }
    let hdr = unsafe { &*(ptr as *const PayloadHeader) };
    if hdr.magic != PAYLOAD_MAGIC || hdr.type_id != TypeId::of::<T>() {
        return None;
    }
    Some(unsafe { &(*(ptr as *const PayloadBox<T>)).value })
}

pub extern "C-unwind" fn drop_payload_dealloc<T: 'static>(obj: *mut c_void, _sel: *const c_char) {
    if !has_payload_slot(obj) {
        return;
    }
    let slot = unsafe { &mut (*(obj as *mut PayloadObject<c_void>)).payload };
    let p = *slot;
    if is_valid_payload_ptr(p) {
        let hdr = unsafe { &*(p as *const PayloadHeader) };
        if hdr.magic == PAYLOAD_MAGIC && hdr.type_id == TypeId::of::<T>() {
            *slot = std::ptr::null_mut();
            unsafe {
                drop(Box::from_raw(p as *mut PayloadBox<T>));
            }
        }
    }
}

pub fn get_class(name: &str) -> *const ObjcClass {
    let cname = CString::new(name).unwrap();
    objc_getClass(cname.as_ptr())
}

pub fn get_metaclass(name: &str) -> *const ObjcClass {
    let cls = get_class(name);
    if cls.is_null() {
        std::ptr::null()
    } else {
        unsafe { (*cls).isa }
    }
}

/// Invoke `isEqual:` on two ObjC objects with fast pointer equality.
pub fn objc_objects_equal(lhs: *mut c_void, rhs: *mut c_void) -> bool {
    if lhs == rhs {
        return true;
    }
    if lhs.is_null() || rhs.is_null() {
        return false;
    }
    let eq_sel = intern_sel("isEqual:");
    (objc_msgSend(lhs, eq_sel, rhs as usize, 0, 0, 0) as usize & 0xff) != 0
}


/// A class with nothing of its own, below one that keeps its state elsewhere.
pub fn subclass(name: &str, parent: &str) -> *mut c_void {
    let name = CString::new(name).unwrap();
    let existing = objc_getClass(name.as_ptr());
    if !existing.is_null() {
        return existing as *mut c_void;
    }
    let c = objc_allocateClassPair(get_class(parent), name.as_ptr(), 0);
    objc_registerClassPair(c);
    c as *mut c_void
}
/// The name of an object's class.
pub fn class_name_of(obj: *const c_void) -> String {
    let c = object_getClass(obj);
    if c.is_null() { "?".into() } else { unsafe { std::ffi::CStr::from_ptr(obuntu_abi_objc::runtime::class_getName(c)) }.to_string_lossy().into_owned() }
}
