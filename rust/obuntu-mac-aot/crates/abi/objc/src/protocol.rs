//! Objective-C Protocol registry (`objc_getProtocol`, `class_addProtocol`, `class_conformsToProtocol`).

use crate::runtime::ObjcClass;
use crate::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_char, CStr};
use std::sync::{OnceLock, RwLock};

#[repr(C)]
pub struct ObjcProtocol {
    pub isa: *const ObjcClass,
    pub name: String,
    pub adopted: RwLock<Vec<usize>>,
    pub methods: RwLock<HashMap<usize, String>>,
}

unsafe impl Send for ObjcProtocol {}
unsafe impl Sync for ObjcProtocol {}

static PROTO_REGISTRY: OnceLock<RwLock<HashMap<String, usize>>> = OnceLock::new();

fn proto_registry() -> &'static RwLock<HashMap<String, usize>> {
    PROTO_REGISTRY.get_or_init(|| RwLock::new(HashMap::new()))
}

pub fn register_named_protocol(name: &str) -> *const ObjcProtocol {
    {
        let reg = proto_registry().read().unwrap();
        if let Some(&ptr) = reg.get(name) {
            return ptr as *const ObjcProtocol;
        }
    }
    let proto = Box::into_raw(Box::new(ObjcProtocol {
        isa: std::ptr::null(),
        name: name.to_owned(),
        adopted: RwLock::new(Vec::new()),
        methods: RwLock::new(HashMap::new()),
    }));
    let mut reg = proto_registry().write().unwrap();
    let ptr = *reg.entry(name.to_owned()).or_insert(proto as usize);
    if ptr != proto as usize {
        unsafe {
            drop(Box::from_raw(proto));
        }
    }
    ptr as *const ObjcProtocol
}

/// Every registered protocol (for `objc_copyProtocolList`).
pub fn all_protocols() -> Vec<*const std::ffi::c_void> {
    proto_registry().read().unwrap().values().map(|&p| p as *const std::ffi::c_void).collect()
}

pub extern "C" fn objc_getProtocol(name: *const c_char) -> *const ObjcProtocol {
    if name.is_null() {
        return std::ptr::null();
    }
    let s = unsafe { CStr::from_ptr(name).to_string_lossy() };
    let reg = proto_registry().read().unwrap();
    reg.get(s.as_ref()).copied().unwrap_or(0) as *const ObjcProtocol
}

pub extern "C" fn objc_allocateProtocol(name: *const c_char) -> *mut ObjcProtocol {
    let pname = if name.is_null() {
        "AnonymousProtocol".to_owned()
    } else {
        unsafe { CStr::from_ptr(name).to_string_lossy().into_owned() }
    };
    Box::into_raw(Box::new(ObjcProtocol {
        isa: std::ptr::null(),
        name: pname,
        adopted: RwLock::new(Vec::new()),
        methods: RwLock::new(HashMap::new()),
    }))
}

pub extern "C" fn objc_registerProtocol(proto: *mut ObjcProtocol) {
    if proto.is_null() {
        return;
    }
    let name = unsafe { (*proto).name.clone() };
    let mut reg = proto_registry().write().unwrap();
    reg.entry(name).or_insert(proto as usize);
}

pub extern "C" fn protocol_getName(proto: *const ObjcProtocol) -> *const c_char {
    if proto.is_null() {
        return b"\0".as_ptr() as *const c_char;
    }
    let name = unsafe { &(*proto).name };
    intern_sel(name)
}

pub extern "C" fn protocol_addProtocol(proto: *mut ObjcProtocol, addition: *const ObjcProtocol) {
    if proto.is_null() || addition.is_null() || proto as *const ObjcProtocol == addition {
        return;
    }
    let mut adopted = unsafe { (*proto).adopted.write().unwrap() };
    let addr = addition as usize;
    if !adopted.contains(&addr) {
        adopted.push(addr);
    }
}

pub extern "C" fn protocol_conformsToProtocol(
    proto: *const ObjcProtocol,
    other: *const ObjcProtocol,
) -> bool {
    if proto.is_null() || other.is_null() {
        return false;
    }
    if proto == other {
        return true;
    }
    let pname = unsafe { &(*proto).name };
    let oname = unsafe { &(*other).name };
    if pname == oname {
        return true;
    }
    let adopted = unsafe { (*proto).adopted.read().unwrap().clone() };
    for p in adopted {
        if protocol_conformsToProtocol(p as *const ObjcProtocol, other) {
            return true;
        }
    }
    false
}

pub extern "C" fn class_addProtocol(cls: *mut ObjcClass, proto: *const ObjcProtocol) -> bool {
    if cls.is_null() || proto.is_null() {
        return false;
    }
    let mut protos = unsafe { (*cls).protocols.write().unwrap() };
    let addr = proto as usize;
    if protos.contains(&addr) {
        return false;
    }
    protos.push(addr);
    true
}

pub extern "C" fn class_conformsToProtocol(
    cls: *const ObjcClass,
    proto: *const ObjcProtocol,
) -> bool {
    if cls.is_null() || proto.is_null() {
        return false;
    }
    let mut cur = cls;
    let mut depth = 0;
    while !cur.is_null() && depth < 64 {
        let protos = unsafe { (*cur).protocols.read().unwrap().clone() };
        for p in protos {
            if protocol_conformsToProtocol(p as *const ObjcProtocol, proto) {
                return true;
            }
        }
        cur = unsafe { (*cur).superclass };
        depth += 1;
    }
    false
}
