//! What classes, methods, properties and protocols are made of, as `objc/runtime.h` tells it:
//! the lists of a class, the parts of a method's types and of a property's attributes, and all
//! that is in a protocol.

use crate::introspection::malloc_list;
use crate::ivar::{property_getAttributes, ObjcIvar, ObjcProperty};
use crate::method::{method_getTypeEncoding, ObjcMethod};
use crate::protocol::{ObjcProtocol, ProtocolMethod, ProtocolProperty};
use crate::runtime::{is_known_objc_class, ObjcClass};
use crate::selector::{intern_sel, sel_registerName};
use std::collections::HashMap;
use std::ffi::{c_char, c_uint, c_void, CStr};

fn text(s: *const c_char) -> String {
    if s.is_null() { String::new() } else { unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned() }
}
/// A copy the caller frees.
fn copied(s: &str) -> *mut c_char {
    extern "C" {
        fn strndup(s: *const c_char, n: usize) -> *mut c_char;
    }
    unsafe { strndup(s.as_ptr().cast(), s.len()) }
}
/// Puts as much of `s` in a buffer as there is room for, and zeros after it.
fn put(s: &str, to: *mut c_char, room: usize) {
    if !to.is_null() {
        let b = s.as_bytes();
        for i in 0..room {
            unsafe { to.add(i).write(b.get(i).map_or(0, |&c| c as c_char)) };
        }
    }
}
fn known<'a>(c: *const ObjcClass) -> Option<&'a ObjcClass> {
    is_known_objc_class(c as usize).then(|| unsafe { &*c })
}
fn proto<'a>(p: *const ObjcProtocol) -> Option<&'a ObjcProtocol> {
    unsafe { p.as_ref() }
}

// --- Classes ---

pub extern "C" fn class_copy_ivar_list(c: *const ObjcClass, count: *mut c_uint) -> *mut *const ObjcIvar {
    let all: Vec<*const ObjcIvar> = known(c).map_or(Vec::new(), |c| c.ivars.read().unwrap_or_else(|e| e.into_inner()).iter().map(|i| &**i as *const _).collect());
    malloc_list(&all, count)
}
pub extern "C" fn class_copy_property_list(c: *const ObjcClass, count: *mut c_uint) -> *mut *const ObjcProperty {
    let all: Vec<*const ObjcProperty> = known(c).map_or(Vec::new(), |c| c.properties.read().unwrap_or_else(|e| e.into_inner()).iter().map(|p| &**p as *const _).collect());
    malloc_list(&all, count)
}
pub extern "C" fn class_copy_protocol_list(c: *const ObjcClass, count: *mut c_uint) -> *mut *const c_void {
    let all: Vec<*const c_void> = known(c).map_or(Vec::new(), |c| c.protocols.read().unwrap_or_else(|e| e.into_inner()).iter().map(|&p| p as *const _).collect());
    malloc_list(&all, count)
}
/// The file of the image a class is in; null for one made as the app runs.
pub extern "C" fn class_get_image_name(c: *const ObjcClass) -> *const c_char {
    known(c).map_or(std::ptr::null(), |c| crate::introspection::image_of_class(&c.name))
}

// --- Properties ---

/// `objc_property_attribute_t`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Attribute {
    name: *const c_char,
    value: *const c_char,
}
/// The attributes a property's text has: one letter and its value, or a longer name in quotes.
fn attributes(s: &str) -> Vec<(&str, &str)> {
    let one = |a: &'_ str| -> Option<(usize, usize)> {
        match a.strip_prefix('"') {
            Some(rest) => rest.find('"').map(|end| (1, end + 1)),
            None => a.chars().next().map(|c| (0, c.len_utf8())),
        }
    };
    s.split(',')
        .filter_map(|a| {
            let (from, to) = one(a)?;
            Some((&a[from..to], &a[to + from..]))
        })
        .collect()
}
fn joined(a: *const Attribute, n: c_uint) -> String {
    let all = if a.is_null() { &[][..] } else { unsafe { std::slice::from_raw_parts(a, n as usize) } };
    let one = |a: &Attribute| {
        let (name, value) = (text(a.name), text(a.value));
        if name.chars().count() == 1 { name + &value } else { format!("\"{name}\"{value}") }
    };
    all.iter().filter(|a| !a.name.is_null()).map(one).collect::<Vec<_>>().join(",")
}
fn attributes_of(p: *const ObjcProperty) -> String {
    text(property_getAttributes(p))
}
pub extern "C" fn property_copy_attribute_list(p: *const ObjcProperty, count: *mut c_uint) -> *mut Attribute {
    let s = attributes_of(p);
    // The array is the caller's to free, all at once: its text is kept elsewhere.
    let all: Vec<Attribute> = attributes(&s).iter().map(|a| Attribute { name: intern_sel(a.0), value: intern_sel(a.1) }).collect();
    malloc_list(&all, count)
}
pub extern "C-unwind" fn property_copy_attribute_value(p: *const ObjcProperty, name: *const c_char) -> *mut c_char {
    let (s, name) = (attributes_of(p), text(name));
    attributes(&s).iter().find(|a| a.0 == name).map_or(std::ptr::null_mut(), |a| copied(a.1))
}
fn set_property(c: *const ObjcClass, name: *const c_char, a: *const Attribute, n: c_uint, replace: bool) -> bool {
    let Some(c) = known(c).filter(|_| !name.is_null()) else { return false };
    let (name, attributes) = (text(name), joined(a, n));
    let mut all = c.properties.write().unwrap_or_else(|e| e.into_inner());
    match all.iter_mut().find(|p| p.name == name) {
        Some(p) if replace => p.attributes = attributes,
        Some(_) => return false,
        None => all.push(Box::new(ObjcProperty { name, attributes })),
    }
    true
}
pub extern "C-unwind" fn class_add_property(c: *mut ObjcClass, name: *const c_char, a: *const Attribute, n: c_uint) -> bool {
    set_property(c, name, a, n, false)
}
pub extern "C-unwind" fn class_replace_property(c: *mut ObjcClass, name: *const c_char, a: *const Attribute, n: c_uint) {
    set_property(c, name, a, n, true);
}

// --- Methods ---

/// The types in an encoding such as `v24@0:8@"NSString"16`, without where they are.
pub fn types(s: &str) -> Vec<&str> {
    let b = s.as_bytes();
    let group = |mut i: usize, open: u8, close: u8| {
        let mut depth = 0;
        while i < b.len() {
            depth += (b[i] == open) as i32 - (b[i] == close) as i32;
            i += 1;
            if depth == 0 {
                break;
            }
        }
        i
    };
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let from = i;
        while i < b.len() && matches!(b[i], b'r' | b'n' | b'N' | b'o' | b'O' | b'R' | b'V' | b'A' | b'j' | b'^') {
            i += 1;
        }
        i = match b.get(i) {
            Some(b'{') => group(i, b'{', b'}'),
            Some(b'(') => group(i, b'(', b')'),
            Some(b'[') => group(i, b'[', b']'),
            Some(b'b') => i + 1 + b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count(),
            Some(b'@') => match b.get(i + 1) {
                Some(b'"') => i + 2 + b[i + 2..].iter().position(|&c| c == b'"').map_or(0, |n| n + 1),
                Some(b'?') if b.get(i + 2) == Some(&b'<') => group(i + 2, b'<', b'>'),
                Some(b'?') => i + 2,
                _ => i + 1,
            },
            _ => i + 1,
        }
        .min(b.len());
        out.push(&s[from..i]);
        i += b[i..].iter().take_while(|c| c.is_ascii_digit() || matches!(c, b'+' | b'-')).count();
    }
    out
}
fn type_of(m: *const ObjcMethod, which: usize) -> Option<String> {
    if m.is_null() {
        return None;
    }
    types(&text(method_getTypeEncoding(m))).get(which).map(|s| (*s).to_owned())
}
pub extern "C" fn method_get_number_of_arguments(m: *const ObjcMethod) -> c_uint {
    if m.is_null() { 0 } else { types(&text(method_getTypeEncoding(m))).len().saturating_sub(1) as c_uint }
}
pub extern "C" fn method_copy_return_type(m: *const ObjcMethod) -> *mut c_char {
    type_of(m, 0).map_or(std::ptr::null_mut(), |t| copied(&t))
}
pub extern "C" fn method_copy_argument_type(m: *const ObjcMethod, i: c_uint) -> *mut c_char {
    type_of(m, i as usize + 1).map_or(std::ptr::null_mut(), |t| copied(&t))
}
pub extern "C" fn method_get_return_type(m: *const ObjcMethod, to: *mut c_char, room: usize) {
    put(&type_of(m, 0).unwrap_or_default(), to, room);
}
pub extern "C" fn method_get_argument_type(m: *const ObjcMethod, i: c_uint, to: *mut c_char, room: usize) {
    put(&type_of(m, i as usize + 1).unwrap_or_default(), to, room);
}

// --- Protocols ---

/// `struct objc_method_description`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct MethodDescription {
    pub name: *const c_char,
    pub types: *const c_char,
}
const NOTHING: MethodDescription = MethodDescription { name: std::ptr::null(), types: std::ptr::null() };

/// The first thing in a protocol or those it takes in that `f` finds.
fn anywhere<R>(p: *const ObjcProtocol, seen: &mut Vec<usize>, f: &mut dyn FnMut(&ObjcProtocol) -> Option<R>) -> Option<R> {
    if p.is_null() || seen.contains(&(p as usize)) {
        return None;
    }
    seen.push(p as usize);
    let p = proto(p)?;
    if let Some(r) = f(p) {
        return Some(r);
    }
    let others = p.adopted.read().unwrap_or_else(|e| e.into_inner()).clone();
    others.into_iter().find_map(|o| anywhere(o as *const ObjcProtocol, seen, f))
}
fn method(p: *const ObjcProtocol, sel: *const c_char, required: bool, instance: bool) -> Option<ProtocolMethod> {
    let sel = if sel.is_null() { return None } else { sel_registerName(sel) as usize };
    anywhere(p, &mut Vec::new(), &mut |p| p.methods.read().unwrap_or_else(|e| e.into_inner()).iter().find(|m| m.sel == sel && m.required == required && m.instance == instance).cloned())
}
pub extern "C-unwind" fn protocol_get_method_description(p: *const ObjcProtocol, sel: *const c_char, required: bool, instance: bool) -> MethodDescription {
    method(p, sel, required, instance).map_or(NOTHING, |m| MethodDescription { name: m.sel as *const c_char, types: intern_sel(&m.types) })
}
/// The types with the classes and blocks in them named, which only protocols have.
pub extern "C-unwind" fn protocol_get_method_type_encoding(p: *const ObjcProtocol, sel: *const c_char, required: bool, instance: bool) -> *const c_char {
    method(p, sel, required, instance).and_then(|m| m.full_types).map_or(std::ptr::null(), |t| intern_sel(&t))
}
pub extern "C" fn protocol_copy_method_description_list(p: *const ObjcProtocol, required: bool, instance: bool, count: *mut c_uint) -> *mut MethodDescription {
    let all: Vec<MethodDescription> = proto(p).map_or(Vec::new(), |p| {
        let all = p.methods.read().unwrap_or_else(|e| e.into_inner());
        all.iter().filter(|m| m.required == required && m.instance == instance).map(|m| MethodDescription { name: m.sel as *const c_char, types: intern_sel(&m.types) }).collect()
    });
    malloc_list(&all, count)
}
pub extern "C" fn protocol_copy_property_list2(p: *const ObjcProtocol, count: *mut c_uint, required: bool, instance: bool) -> *mut *const ObjcProperty {
    let all: Vec<*const ObjcProperty> = proto(p).map_or(Vec::new(), |p| {
        let all = p.properties.read().unwrap_or_else(|e| e.into_inner());
        all.iter().filter(|m| m.required == required && m.instance == instance).map(|m| &*m.property as *const _).collect()
    });
    malloc_list(&all, count)
}
pub extern "C" fn protocol_copy_property_list(p: *const ObjcProtocol, count: *mut c_uint) -> *mut *const ObjcProperty {
    protocol_copy_property_list2(p, count, true, true)
}
pub extern "C-unwind" fn protocol_get_property(p: *const ObjcProtocol, name: *const c_char, required: bool, instance: bool) -> *const ObjcProperty {
    let name = text(name);
    let find = &mut |p: &ObjcProtocol| {
        let all = p.properties.read().unwrap_or_else(|e| e.into_inner());
        all.iter().find(|q| q.property.name == name && q.required == required && q.instance == instance).map(|q| &*q.property as *const ObjcProperty)
    };
    anywhere(p, &mut Vec::new(), find).unwrap_or(std::ptr::null())
}
pub extern "C" fn protocol_copy_protocol_list(p: *const ObjcProtocol, count: *mut c_uint) -> *mut *const c_void {
    let all: Vec<*const c_void> = proto(p).map_or(Vec::new(), |p| p.adopted.read().unwrap_or_else(|e| e.into_inner()).iter().map(|&p| p as *const _).collect());
    malloc_list(&all, count)
}
pub extern "C" fn protocol_is_equal(a: *const ObjcProtocol, b: *const ObjcProtocol) -> bool {
    a == b || matches!((proto(a), proto(b)), (Some(a), Some(b)) if a.name == b.name)
}
pub extern "C-unwind" fn protocol_add_method_description(p: *mut ObjcProtocol, sel: *const c_char, types: *const c_char, required: bool, instance: bool) {
    if let Some(p) = proto(p).filter(|_| !sel.is_null()) {
        p.add_method(ProtocolMethod { sel: sel_registerName(sel) as usize, types: text(types), full_types: None, required, instance });
    }
}
pub extern "C-unwind" fn protocol_add_property(p: *mut ObjcProtocol, name: *const c_char, a: *const Attribute, n: c_uint, required: bool, instance: bool) {
    if let Some(p) = proto(p).filter(|_| !name.is_null()) {
        p.add_property(ProtocolProperty { property: Box::new(ObjcProperty { name: text(name), attributes: joined(a, n) }), required, instance });
    }
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    type P = *const ();
    for (name, f) in [
        ("_class_copyIvarList", class_copy_ivar_list as P),
        ("_class_copyPropertyList", class_copy_property_list as P),
        ("_class_copyProtocolList", class_copy_protocol_list as P),
        ("_class_getImageName", class_get_image_name as P),
        ("_class_addProperty", class_add_property as P),
        ("_class_replaceProperty", class_replace_property as P),
        ("_property_copyAttributeList", property_copy_attribute_list as P),
        ("_property_copyAttributeValue", property_copy_attribute_value as P),
        ("_method_getNumberOfArguments", method_get_number_of_arguments as P),
        ("_method_copyReturnType", method_copy_return_type as P),
        ("_method_copyArgumentType", method_copy_argument_type as P),
        ("_method_getReturnType", method_get_return_type as P),
        ("_method_getArgumentType", method_get_argument_type as P),
        ("_protocol_getMethodDescription", protocol_get_method_description as P),
        ("__protocol_getMethodTypeEncoding", protocol_get_method_type_encoding as P),
        ("_protocol_copyMethodDescriptionList", protocol_copy_method_description_list as P),
        ("_protocol_copyPropertyList", protocol_copy_property_list as P),
        ("_protocol_copyPropertyList2", protocol_copy_property_list2 as P),
        ("_protocol_getProperty", protocol_get_property as P),
        ("_protocol_copyProtocolList", protocol_copy_protocol_list as P),
        ("_protocol_isEqual", protocol_is_equal as P),
        ("_protocol_addMethodDescription", protocol_add_method_description as P),
        ("_protocol_addProperty", protocol_add_property as P),
        ("_sel_getUid", crate::selector::sel_registerName as P),
        ("_objc_claimAutoreleasedReturnValue", crate::runtime::objc_retain as P),
        ("_objc_disposeClassPair", crate::runtime::objc_disposeClassPair as P),
        ("_imp_implementationWithBlock", crate::block_method::imp_implementation_with_block as P),
        ("_imp_getBlock", crate::block_method::imp_get_block as P),
        ("_imp_removeBlock", crate::block_method::imp_remove_block as P),
    ] {
        syms.insert(name, f as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{class_addMethod, objc_allocateClassPair, objc_getClass, objc_registerClassPair};

    extern "C" {
        fn free(p: *mut c_void);
    }

    #[test]
    fn types_are_taken_apart() {
        assert_eq!(types("v24@0:8@\"NSString\"16"), ["v", "@", ":", "@\"NSString\""]);
        assert_eq!(types("{CGRect={CGPoint=dd}{CGSize=dd}}28@0:8r^{x=i}16B24"), ["{CGRect={CGPoint=dd}{CGSize=dd}}", "@", ":", "r^{x=i}", "B"]);
        assert_eq!(types("@?<v@?@\"NSError\">16@0:8@?16"), ["@?<v@?@\"NSError\">", "@", ":", "@?"]);
    }

    #[test]
    fn a_class_and_its_method_tell_what_they_are() {
        let c = objc_allocateClassPair(objc_getClass(c"NSObject".as_ptr()), c"ReflectTest".as_ptr(), 0);
        objc_registerClassPair(c);
        class_addMethod(c, intern_sel("take:"), 0x1000 as *const c_void, c"v24@0:8@16".as_ptr());
        let m = crate::method::class_getInstanceMethod(c, intern_sel("take:"));
        assert_eq!(method_get_number_of_arguments(m), 3);
        let t = method_copy_argument_type(m, 2);
        assert_eq!(text(t), "@");
        unsafe { free(t.cast()) };
        assert!(method_copy_argument_type(m, 3).is_null());

        let given = [Attribute { name: c"T".as_ptr(), value: c"@\"NSString\"".as_ptr() }, Attribute { name: c"C".as_ptr(), value: c"".as_ptr() }, Attribute { name: c"own".as_ptr(), value: c"x".as_ptr() }];
        assert!(class_add_property(c, c"title".as_ptr(), given.as_ptr(), 3));
        assert!(!class_add_property(c, c"title".as_ptr(), given.as_ptr(), 3));
        let mut n = 0;
        let list = class_copy_property_list(c, &mut n);
        assert_eq!(n, 1);
        let p = unsafe { *list };
        assert_eq!(attributes_of(p), "T@\"NSString\",C,\"own\"x");
        let all = property_copy_attribute_list(p, &mut n);
        assert_eq!(n, 3);
        assert_eq!(unsafe { (text((*all.add(2)).name), text((*all.add(2)).value)) }, ("own".into(), "x".into()));
        let v = property_copy_attribute_value(p, c"T".as_ptr());
        assert_eq!(text(v), "@\"NSString\"");
        unsafe { (free(all.cast()), free(v.cast()), free(list.cast())) };
        crate::runtime::objc_disposeClassPair(c);
        assert!(objc_getClass(c"ReflectTest".as_ptr()).is_null());
    }

    #[test]
    fn a_protocol_tells_what_is_in_it_and_in_those_it_takes_in() {
        let (a, b) = (crate::protocol::objc_allocateProtocol(c"ReflectA".as_ptr()), crate::protocol::objc_allocateProtocol(c"ReflectB".as_ptr()));
        protocol_add_method_description(a, c"go:".as_ptr(), c"v@:@".as_ptr(), false, true);
        crate::protocol::protocol_addProtocol(b, a);
        let d = protocol_get_method_description(b, c"go:".as_ptr(), false, true);
        assert_eq!((text(d.name), text(d.types)), ("go:".into(), "v@:@".into()));
        assert!(protocol_get_method_description(b, c"go:".as_ptr(), true, true).name.is_null());
        let mut n = 9;
        assert!(protocol_copy_method_description_list(b, false, true, &mut n).is_null());
        assert_eq!(n, 0);
        let l = protocol_copy_protocol_list(b, &mut n);
        assert_eq!((n, unsafe { *l }), (1, a as *const c_void));
        unsafe { free(l.cast()) };
        assert!(protocol_is_equal(a, a) && !protocol_is_equal(a, b));
    }
}
