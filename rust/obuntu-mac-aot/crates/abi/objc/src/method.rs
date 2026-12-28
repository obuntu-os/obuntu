//! Objective-C 2.0 Method reflection, swizzling, and dynamic class inspection APIs.

use crate::runtime::{
    all_registered_classes, is_known_objc_class, is_objc_instance, object_getClass, ObjcClass,
    ObjcObject,
};
use crate::selector::sel_registerName;
use obuntu_abi_darwin::fast::HashMap;
use std::ffi::{c_char, c_int, c_uint, c_void};
use std::sync::{Mutex, OnceLock};

#[repr(C)]
pub struct ObjcMethod {
    pub cls: *mut ObjcClass,
    pub sel: *const c_char,
}

static METHOD_HANDLES: OnceLock<Mutex<HashMap<(usize, usize), usize>>> = OnceLock::new();

fn intern_method(cls: *mut ObjcClass, sel: *const c_char) -> *mut ObjcMethod {
    let map = METHOD_HANDLES.get_or_init(|| Mutex::new(HashMap::default()));
    let mut guard = map.lock().unwrap();
    let key = (cls as usize, sel as usize);
    if let Some(&ptr) = guard.get(&key) {
        return ptr as *mut ObjcMethod;
    }
    let ptr = Box::into_raw(Box::new(ObjcMethod { cls, sel })) as usize;
    guard.insert(key, ptr);
    ptr as *mut ObjcMethod
}

fn find_method_owner(cls: *const ObjcClass, sel: *const c_char) -> Option<(*mut ObjcClass, *const c_char)> {
    if !is_known_objc_class(cls as usize) || sel.is_null() {
        return None;
    }
    let canon = sel_registerName(sel);
    let sel_key = sel as usize;
    let canon_key = canon as usize;
    let mut cur = cls;
    let mut depth = 0;
    while is_known_objc_class(cur as usize) && depth < 64 {
        let methods = unsafe { (*cur).methods.read().unwrap() };
        if methods.contains_key(&sel_key) {
            return Some((cur as *mut ObjcClass, sel));
        }
        if canon_key != sel_key && methods.contains_key(&canon_key) {
            return Some((cur as *mut ObjcClass, canon));
        }
        cur = unsafe { (*cur).superclass };
        depth += 1;
    }
    None
}

pub extern "C-unwind" fn class_getInstanceMethod(cls: *const ObjcClass, sel: *const c_char) -> *mut ObjcMethod {
    match find_method_owner(cls, sel) {
        Some((owner, matched_sel)) => intern_method(owner, matched_sel),
        None => std::ptr::null_mut(),
    }
}

pub extern "C-unwind" fn class_getClassMethod(cls: *const ObjcClass, sel: *const c_char) -> *mut ObjcMethod {
    if !is_known_objc_class(cls as usize) || sel.is_null() {
        return std::ptr::null_mut();
    }
    let meta = unsafe { if (*cls).is_meta { cls } else { (*cls).isa } };
    class_getInstanceMethod(meta, sel)
}

pub extern "C" fn method_getImplementation(m: *const ObjcMethod) -> *const c_void {
    if m.is_null() {
        return std::ptr::null();
    }
    let (cls, sel) = unsafe { ((*m).cls, (*m).sel) };
    if !is_known_objc_class(cls as usize) {
        return std::ptr::null();
    }
    let methods = unsafe { (*cls).methods.read().unwrap() };
    methods.get(&(sel as usize)).copied().unwrap_or(0) as *const c_void
}

pub extern "C" fn method_setImplementation(m: *mut ObjcMethod, imp: *const c_void) -> *const c_void {
    if m.is_null() || imp.is_null() {
        return std::ptr::null();
    }
    let (cls, sel) = unsafe { ((*m).cls, (*m).sel) };
    if !is_known_objc_class(cls as usize) {
        return std::ptr::null();
    }
    let mut methods = unsafe { (*cls).methods.write().unwrap() };
    let was = methods.insert(sel as usize, imp as usize).unwrap_or(0) as *const c_void;
    drop(methods);
    crate::cache::forget();
    was
}

pub extern "C" fn method_exchangeImplementations(m1: *mut ObjcMethod, m2: *mut ObjcMethod) {
    if m1.is_null() || m2.is_null() || m1 == m2 {
        return;
    }
    let imp1 = method_getImplementation(m1);
    let imp2 = method_getImplementation(m2);
    if !imp1.is_null() && !imp2.is_null() {
        method_setImplementation(m1, imp2);
        method_setImplementation(m2, imp1);
    }
}

pub extern "C" fn method_getName(m: *const ObjcMethod) -> *const c_char {
    if m.is_null() { std::ptr::null() } else { unsafe { (*m).sel } }
}

pub extern "C" fn method_getTypeEncoding(m: *const ObjcMethod) -> *const c_char {
    if m.is_null() {
        return std::ptr::null();
    }
    recorded_type_encoding(m).unwrap_or(c"v@:".as_ptr())
}

/// The types `m` was added with, or those of the method it overrides; `None` when neither
/// has any.
pub fn recorded_type_encoding(m: *const ObjcMethod) -> Option<*const c_char> {
    let (cls, sel) = unsafe { ((*m).cls, (*m).sel) };
    if sel.is_null() {
        return None;
    }
    let keys = [sel as usize, sel_registerName(sel) as usize];
    let mut cur = cls as *const ObjcClass;
    let mut depth = 0;
    while is_known_objc_class(cur as usize) && depth < 64 {
        let types = unsafe { (*cur).method_types.read().unwrap() };
        if let Some(&enc) = keys.iter().find_map(|k| types.get(k)).filter(|&&enc| enc != 0) {
            return Some(enc as *const c_char);
        }
        cur = unsafe { (*cur).superclass };
        depth += 1;
    }
    None
}

pub extern "C" fn class_copyMethodList(
    cls: *const ObjcClass,
    out_count: *mut c_uint,
) -> *mut *mut ObjcMethod {
    if !is_known_objc_class(cls as usize) {
        if !out_count.is_null() {
            unsafe { *out_count = 0; }
        }
        return std::ptr::null_mut();
    }
    let sels: Vec<*const c_char> = unsafe {
        (*cls)
            .methods
            .read()
            .unwrap()
            .keys()
            .map(|&k| k as *const c_char)
            .collect()
    };
    let len = sels.len();
    if !out_count.is_null() {
        unsafe { *out_count = len as c_uint; }
    }
    if len == 0 {
        return std::ptr::null_mut();
    }
    unsafe extern "C" {
        fn malloc(size: usize) -> *mut c_void;
    }
    let bytes = (len + 1) * std::mem::size_of::<*mut ObjcMethod>();
    let buf = unsafe { malloc(bytes) as *mut *mut ObjcMethod };
    if buf.is_null() {
        return std::ptr::null_mut();
    }
    for (i, sel) in sels.into_iter().enumerate() {
        unsafe { *buf.add(i) = intern_method(cls as *mut ObjcClass, sel); }
    }
    unsafe { *buf.add(len) = std::ptr::null_mut(); }
    buf
}

pub extern "C" fn object_setClass(obj: *mut c_void, cls: *const ObjcClass) -> *const ObjcClass {
    if !is_objc_instance(obj) || !is_known_objc_class(cls as usize) {
        return object_getClass(obj);
    }
    unsafe {
        let inst = &mut *(obj as *mut ObjcObject);
        let prev = inst.isa;
        inst.isa = cls;
        prev
    }
}

pub extern "C" fn objc_getClassList(buffer: *mut *const ObjcClass, buffer_count: c_int) -> c_int {
    let classes = all_registered_classes();
    let total = classes.len() as c_int;
    if !buffer.is_null() && buffer_count > 0 {
        let n = (buffer_count as usize).min(classes.len());
        for (i, &cls) in classes.iter().take(n).enumerate() {
            unsafe { *buffer.add(i) = cls; }
        }
    }
    total
}

pub extern "C" fn objc_copyClassList(out_count: *mut c_uint) -> *mut *const ObjcClass {
    let classes = all_registered_classes();
    if !out_count.is_null() {
        unsafe { *out_count = classes.len() as c_uint; }
    }
    if classes.is_empty() {
        return std::ptr::null_mut();
    }
    unsafe extern "C" {
        fn malloc(size: usize) -> *mut c_void;
    }
    let bytes = (classes.len() + 1) * std::mem::size_of::<*const ObjcClass>();
    let buf = unsafe { malloc(bytes) as *mut *const ObjcClass };
    if buf.is_null() {
        return std::ptr::null_mut();
    }
    for (i, cls) in classes.iter().enumerate() {
        unsafe { *buf.add(i) = *cls; }
    }
    unsafe { *buf.add(classes.len()) = std::ptr::null(); }
    buf
}
