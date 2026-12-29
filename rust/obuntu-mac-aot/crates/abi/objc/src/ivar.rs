//! Objective-C instance variable (ivar) and property metadata & accessors.

use crate::runtime::{ObjcClass, ObjcObject};
use crate::selector::intern_sel;
use std::ffi::{c_char, c_void, CStr};

pub struct ObjcIvar {
    pub name: String,
    pub offset: usize,
    pub size: usize,
    pub encoding: String,
}

pub struct ObjcProperty {
    pub name: String,
    pub attributes: String,
}

pub extern "C-unwind" fn class_addIvar(
    cls: *mut ObjcClass,
    name: *const c_char,
    size: usize,
    alignment: u8,
    types: *const c_char,
) -> bool {
    if cls.is_null() || name.is_null() || size == 0 {
        return false;
    }
    let ivar_name = unsafe { CStr::from_ptr(name).to_string_lossy().into_owned() };
    let enc = if types.is_null() {
        "@".to_owned()
    } else {
        unsafe { CStr::from_ptr(types).to_string_lossy().into_owned() }
    };
    let align = (1usize << (alignment.min(4) as usize)).max(1);
    let mut ivars = unsafe { (*cls).ivars.write().unwrap() };
    if ivars.iter().any(|iv| iv.name == ivar_name) {
        return false;
    }
    let cur_size = unsafe { (*cls).instance_size.max(std::mem::size_of::<ObjcObject>()) };
    let offset = (cur_size + align - 1) & !(align - 1);
    unsafe {
        (*cls).instance_size = offset + size;
    }
    ivars.push(Box::new(ObjcIvar {
        name: ivar_name,
        offset,
        size,
        encoding: enc,
    }));
    true
}

/// Record a Mach-O ivar at its exact already-slid offset without recomputing or inflating offsets.
pub(crate) fn class_add_ivar_at_offset(
    cls: *mut ObjcClass,
    name: String,
    offset: usize,
    size: usize,
    encoding: String,
) {
    if cls.is_null() || name.is_empty() {
        return;
    }
    let mut ivars = unsafe { (*cls).ivars.write().unwrap() };
    let end = offset.saturating_add(size.max(1));
    unsafe {
        if end > (*cls).instance_size {
            (*cls).instance_size = end;
        }
    }
    if let Some(existing) = ivars.iter_mut().find(|iv| iv.name == name) {
        existing.offset = offset;
        existing.size = size.max(1);
        return;
    }
    ivars.push(Box::new(ObjcIvar {
        name,
        offset,
        size: size.max(1),
        encoding,
    }));
}

pub extern "C-unwind" fn class_getInstanceVariable(
    cls: *const ObjcClass,
    name: *const c_char,
) -> *const ObjcIvar {
    if cls.is_null() || name.is_null() {
        return std::ptr::null();
    }
    let target = unsafe { CStr::from_ptr(name).to_string_lossy() };
    let mut cur = cls;
    let mut depth = 0;
    while !cur.is_null() && depth < 64 {
        let ivars = unsafe { (*cur).ivars.read().unwrap() };
        for iv in ivars.iter() {
            if iv.name == target.as_ref() {
                return &**iv as *const ObjcIvar;
            }
        }
        cur = unsafe { (*cur).superclass };
        depth += 1;
    }
    std::ptr::null()
}

pub extern "C" fn ivar_getOffset(ivar: *const ObjcIvar) -> isize {
    if ivar.is_null() {
        0
    } else {
        unsafe { (*ivar).offset as isize }
    }
}

pub extern "C" fn ivar_getName(ivar: *const ObjcIvar) -> *const c_char {
    if ivar.is_null() {
        return std::ptr::null();
    }
    intern_sel(unsafe { &(*ivar).name })
}

pub extern "C" fn ivar_getTypeEncoding(ivar: *const ObjcIvar) -> *const c_char {
    if ivar.is_null() {
        return std::ptr::null();
    }
    intern_sel(unsafe { &(*ivar).encoding })
}

pub extern "C" fn object_getIvar(obj: *const c_void, ivar: *const ObjcIvar) -> *mut c_void {
    if obj.is_null() || ivar.is_null() {
        return std::ptr::null_mut();
    }
    let off = unsafe { (*ivar).offset };
    unsafe { *((obj as *const u8).add(off) as *const *mut c_void) }
}

pub extern "C" fn object_setIvar(obj: *mut c_void, ivar: *const ObjcIvar, value: *mut c_void) {
    if obj.is_null() || ivar.is_null() {
        return;
    }
    let off = unsafe { (*ivar).offset };
    unsafe {
        *((obj as *mut u8).add(off) as *mut *mut c_void) = value;
    }
}

pub fn add_property(cls: *mut ObjcClass, name: String, attributes: String) {
    if cls.is_null() {
        return;
    }
    let mut props = unsafe { (*cls).properties.write().unwrap() };
    if props.iter().any(|p| p.name == name) {
        return;
    }
    props.push(Box::new(ObjcProperty { name, attributes }));
}

pub extern "C-unwind" fn class_getProperty(
    cls: *const ObjcClass,
    name: *const c_char,
) -> *const ObjcProperty {
    if cls.is_null() || name.is_null() {
        return std::ptr::null();
    }
    let target = unsafe { CStr::from_ptr(name).to_string_lossy() };
    let mut cur = cls;
    let mut depth = 0;
    while !cur.is_null() && depth < 64 {
        let props = unsafe { (*cur).properties.read().unwrap() };
        for p in props.iter() {
            if p.name == target.as_ref() {
                return &**p as *const ObjcProperty;
            }
        }
        cur = unsafe { (*cur).superclass };
        depth += 1;
    }
    std::ptr::null()
}

pub extern "C" fn property_getName(prop: *const ObjcProperty) -> *const c_char {
    if prop.is_null() {
        return std::ptr::null();
    }
    intern_sel(unsafe { &(*prop).name })
}

pub extern "C" fn property_getAttributes(prop: *const ObjcProperty) -> *const c_char {
    if prop.is_null() {
        return std::ptr::null();
    }
    intern_sel(unsafe { &(*prop).attributes })
}
