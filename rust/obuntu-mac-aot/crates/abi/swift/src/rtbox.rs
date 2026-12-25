//! Runtime objects behind resilient framework values.
//!
//! A resilient value whose layout apps never see (SwiftUI's `Color`, `Font`, `AnyView`,
//! Foundation's `AttributedString`, ...) is one strong reference to a Swift heap object
//! whose payload is a Rust value. Copies of the value retain the object; when the last
//! copy goes away the payload is dropped.

use crate::heap::{register_heap_destroyer, swift_allocObject, swift_retain, SwiftHeapObject};
use crate::metadata::{alloc_nominal_descriptor, alloc_type_metadata_with_vwt, make_class_existential_vwt, KIND_CLASS};
use std::any::Any;
use std::ffi::c_void;
use std::sync::OnceLock;

#[repr(C)]
struct BoxObject {
    header: SwiftHeapObject,
    payload: *mut Box<dyn Any>,
}

fn box_metadata() -> usize {
    static META: OnceLock<usize> = OnceLock::new();
    *META.get_or_init(|| {
        let desc = alloc_nominal_descriptor(0x50, "_OBRuntimeBox");
        let meta = alloc_type_metadata_with_vwt(make_class_existential_vwt(8), KIND_CLASS, desc as *const c_void, 0, 0);
        register_heap_destroyer(meta, destroy_box);
        meta as usize
    })
}

fn destroy_box(obj: *mut SwiftHeapObject) {
    let b = obj as *mut BoxObject;
    let payload = unsafe { (*b).payload };
    if !payload.is_null() {
        unsafe {
            (*b).payload = std::ptr::null_mut();
            drop(Box::from_raw(payload));
        }
    }
}

/// Allocates a runtime object holding `value` (+1 reference).
pub fn new_box<T: Any>(value: T) -> usize {
    let obj = swift_allocObject(box_metadata() as *const c_void, std::mem::size_of::<BoxObject>(), 7) as *mut BoxObject;
    let payload: Box<Box<dyn Any>> = Box::new(Box::new(value));
    unsafe { (*obj).payload = Box::into_raw(payload) };
    obj as usize
}

/// The payload of a runtime object, if `obj` is one holding a `T`.
pub fn get<T: Any>(obj: usize) -> Option<&'static T> {
    if !is_box(obj) {
        return None;
    }
    let payload = unsafe { (*(obj as *const BoxObject)).payload };
    if payload.is_null() {
        return None;
    }
    unsafe { (**payload).downcast_ref::<T>() }
}

pub fn is_box(obj: usize) -> bool {
    obj >= 0x10000
        && obj < 0x0000_8000_0000_0000
        && obj & 7 == 0
        && unsafe { (*(obj as *const SwiftHeapObject)).metadata } as usize == box_metadata()
}

/// +1 on a runtime object (or any Swift object).
pub fn retain(obj: usize) -> usize {
    if obj >= 0x10000 && obj < 0x0000_8000_0000_0000 && obj & 7 == 0 {
        swift_retain(obj as *mut SwiftHeapObject);
    }
    obj
}
