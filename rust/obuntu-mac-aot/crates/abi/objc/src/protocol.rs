//! Objective-C Protocol registry (`objc_getProtocol`, `class_addProtocol`, `class_conformsToProtocol`).

use crate::runtime::ObjcClass;
use crate::selector::intern_sel;
use obuntu_abi_darwin::fast::HashMap;
use std::ffi::{c_char, CStr};
use std::sync::{OnceLock, RwLock};

#[repr(C)]
pub struct ObjcProtocol {
    pub isa: *const ObjcClass,
    pub name: String,
    pub adopted: RwLock<Vec<usize>>,
    pub methods: RwLock<Vec<ProtocolMethod>>,
    pub properties: RwLock<Vec<ProtocolProperty>>,
}

#[derive(Clone, Debug)]
pub struct ProtocolMethod {
    pub sel: usize,
    pub types: String,
    /// The types with classes and blocks named, as a compiler writes them.
    pub full_types: Option<String>,
    pub required: bool,
    pub instance: bool,
}
pub struct ProtocolProperty {
    pub property: Box<crate::ivar::ObjcProperty>,
    pub required: bool,
    pub instance: bool,
}

impl ObjcProtocol {
    fn new(name: String) -> ObjcProtocol {
        ObjcProtocol { isa: protocol_class(), name, adopted: RwLock::default(), methods: RwLock::default(), properties: RwLock::default() }
    }
    /// Adds a method, unless it is there; each image that knows a protocol has a list of them.
    pub fn add_method(&self, m: ProtocolMethod) {
        let mut all = self.methods.write().unwrap_or_else(|e| e.into_inner());
        match all.iter_mut().find(|o| o.sel == m.sel && o.required == m.required && o.instance == m.instance) {
            Some(o) if o.full_types.is_none() => *o = m,
            Some(_) => {}
            None => all.push(m),
        }
    }
    pub fn add_property(&self, p: ProtocolProperty) {
        let mut all = self.properties.write().unwrap_or_else(|e| e.into_inner());
        if !all.iter().any(|o| o.property.name == p.property.name && o.required == p.required && o.instance == p.instance) {
            all.push(p);
        }
    }
}
/// The class that protocols are objects of.
fn protocol_class() -> *const ObjcClass {
    static CLASS: OnceLock<usize> = OnceLock::new();
    *CLASS.get_or_init(|| {
        use crate::runtime::{objc_allocateClassPair, objc_getClass, objc_registerClassPair};
        let known = objc_getClass(c"Protocol".as_ptr());
        if !known.is_null() {
            return known as usize;
        }
        let c = objc_allocateClassPair(objc_getClass(c"NSObject".as_ptr()), c"Protocol".as_ptr(), 0);
        objc_registerClassPair(c);
        c as usize
    }) as *const ObjcClass
}

unsafe impl Send for ObjcProtocol {}
unsafe impl Sync for ObjcProtocol {}

static PROTO_REGISTRY: OnceLock<RwLock<HashMap<String, usize>>> = OnceLock::new();

fn proto_registry() -> &'static RwLock<HashMap<String, usize>> {
    PROTO_REGISTRY.get_or_init(|| RwLock::new(HashMap::default()))
}

pub fn register_named_protocol(name: &str) -> *const ObjcProtocol {
    {
        let reg = proto_registry().read().unwrap();
        if let Some(&ptr) = reg.get(name) {
            return ptr as *const ObjcProtocol;
        }
    }
    let proto = Box::into_raw(Box::new(ObjcProtocol::new(name.to_owned())));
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
    Box::into_raw(Box::new(ObjcProtocol::new(pname)))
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

/// The protocol itself, for one that a library still has in its own form.
fn known(proto: *const ObjcProtocol) -> *const ObjcProtocol {
    if proto.is_null() || unsafe { *(proto as *const usize) } == protocol_class() as usize {
        return proto;
    }
    let name = unsafe { *(proto as *const *const c_char).add(1) };
    if name.is_null() { proto } else { register_named_protocol(&unsafe { CStr::from_ptr(name) }.to_string_lossy()) }
}
/// Whether objects of a class do what a protocol asks. The engine's own classes do not all say
/// which protocols they have, so those are judged by what they answer to.
pub fn class_keeps_to(cls: *const ObjcClass, proto: *const ObjcProtocol) -> bool {
    let proto = known(proto);
    if cls.is_null() || proto.is_null() {
        return false;
    }
    if class_conformsToProtocol(cls, proto) {
        return true;
    }
    // The nearest class that is the engine's; an app's own says what it is.
    let mut own = cls;
    while !own.is_null() && crate::introspection::is_of_an_image(unsafe { &(*own).name }) {
        own = unsafe { (*own).superclass };
    }
    !own.is_null() && answers_all(own, proto)
}
fn answers_all(cls: *const ObjcClass, proto: *const ObjcProtocol) -> bool {
    let (methods, adopted) = unsafe { ((*proto).methods.read().unwrap_or_else(|e| e.into_inner()).clone(), (*proto).adopted.read().unwrap_or_else(|e| e.into_inner()).clone()) };
    let asked = methods.iter().filter(|m| m.required && m.instance);
    asked.clone().all(|m| crate::runtime::class_respondsToSelector(cls, m.sel as *const c_char)) && adopted.iter().all(|&a| a == proto as usize || answers_all(cls, a as *const ObjcProtocol))
}

/// The types of a method a protocol or one it has adopted asks for, or null.
pub fn method_types(proto: *const ObjcProtocol, sel: *const c_char) -> *const c_char {
    fn look(proto: *const ObjcProtocol, sel: usize, deep: u32) -> Option<String> {
        const DEEPEST: u32 = 32;
        if proto.is_null() || deep > DEEPEST {
            return None;
        }
        let p = unsafe { &*proto };
        let own = p.methods.read().unwrap_or_else(|e| e.into_inner()).iter().find(|m| m.sel == sel && m.instance).map(|m| m.types.clone());
        own.filter(|t| !t.is_empty()).or_else(|| p.adopted.read().unwrap_or_else(|e| e.into_inner()).iter().find_map(|&a| look(a as *const ObjcProtocol, sel, deep + 1)))
    }
    look(known(proto), sel as usize, 0).map_or(std::ptr::null(), |t| intern_sel(&t))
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
