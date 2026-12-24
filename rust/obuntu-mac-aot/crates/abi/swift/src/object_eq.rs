//! `Equatable` and `Hashable` of `NSObject` and `Selector`.
//!
//! Objects ask Objective-C: `isEqual:` and `hash`, which subclasses override.

use crate::conformance;
use crate::hasher::{hash_u64, SwiftHasher};
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use obuntu_abi_objc::runtime::{is_objc_instance, objc_msgSend};
use obuntu_abi_objc::selector::{intern_sel, sel_getName};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::sync::OnceLock;

fn equal(a: u64, b: u64) -> bool {
    if a == b || a == 0 || b == 0 {
        return a == b;
    }
    // A Swift object without an Objective-C class is equal to itself only.
    is_objc_instance(a as *const c_void)
        && objc_msgSend(a as *mut c_void, intern_sel("isEqual:"), b as usize, 0, 0, 0) as usize & 0xff != 0
}
fn hash(object: u64) -> u64 {
    if is_objc_instance(object as *const c_void) {
        objc_msgSend(object as *mut c_void, intern_sel("hash"), 0, 0, 0, 0) as u64
    } else {
        object
    }
}

// static NSObject.==: arg0/1 = the objects
extern "C" fn body_eq(f: &mut SwiftFrame) {
    f.ret1(equal(f.arg(0), f.arg(1)) as u64);
}
crate::swift_entry!(obuntu_aot_nsobject_eq, body_eq);
// NSObject.hash(into:): self = the object, arg0 = &hasher
extern "C" fn body_hash_into(f: &mut SwiftFrame) {
    SwiftHasher::at(f.arg(0)).u64(hash(f.self_));
}
crate::swift_entry!(obuntu_aot_nsobject_hash_into, body_hash_into);
// NSObject.hashValue
extern "C" fn body_hash_value(f: &mut SwiftFrame) {
    f.ret1(hash(f.self_));
}
crate::swift_entry!(obuntu_aot_nsobject_hash_value, body_hash_value);
// NSObject._rawHashValue(seed:): arg0 = seed
extern "C" fn body_raw_hash(f: &mut SwiftFrame) {
    f.ret1(hash_u64(f.arg(0), hash(f.self_)));
}
crate::swift_entry!(obuntu_aot_nsobject_raw_hash, body_raw_hash);

fn description_for(object: u64, sel: &str) -> String {
    if object != 0 && is_objc_instance(object as *const c_void) {
        let ns = objc_msgSend(object as *mut c_void, intern_sel(sel), 0, 0, 0, 0) as u64;
        if let Some(s) = crate::calendar_overlay::text_of(ns) {
            return s;
        }
        let cname = obuntu_abi_objc::runtime::object_getClassName(object as *const c_void);
        let name = if cname.is_null() {
            "NSObject".to_string()
        } else {
            unsafe { CStr::from_ptr(cname) }.to_string_lossy().into_owned()
        };
        return format!("<{name}: {object:#x}>");
    }
    format!("<object: {object:#x}>")
}

// Witnesses: the objects by address
extern "C" fn body_eq_w(f: &mut SwiftFrame) {
    f.ret1(equal(rd64(f.arg(0)), rd64(f.arg(1))) as u64);
}
crate::swift_entry!(obuntu_aot_nsobject_eq_w, body_eq_w);
extern "C" fn body_hash_into_w(f: &mut SwiftFrame) {
    SwiftHasher::at(f.arg(0)).u64(hash(rd64(f.self_)));
}
crate::swift_entry!(obuntu_aot_nsobject_hash_into_w, body_hash_into_w);
extern "C" fn body_hash_value_w(f: &mut SwiftFrame) {
    f.ret1(hash(rd64(f.self_)));
}
crate::swift_entry!(obuntu_aot_nsobject_hash_value_w, body_hash_value_w);
extern "C" fn body_raw_hash_w(f: &mut SwiftFrame) {
    f.ret1(hash_u64(f.arg(0), hash(rd64(f.self_))));
}
crate::swift_entry!(obuntu_aot_nsobject_raw_hash_w, body_raw_hash_w);
extern "C" fn body_description_w(f: &mut SwiftFrame) {
    let s = description_for(rd64(f.self_), "description");
    crate::calendar_overlay::give_string(f, Some(s));
}
crate::swift_entry!(obuntu_aot_nsobject_desc_w, body_description_w);
extern "C" fn body_debug_description_w(f: &mut SwiftFrame) {
    let s = description_for(rd64(f.self_), "debugDescription");
    crate::calendar_overlay::give_string(f, Some(s));
}
crate::swift_entry!(obuntu_aot_nsobject_debug_desc_w, body_debug_description_w);

/// The name of a selector, which is what identifies it.
pub fn selector_name<'a>(selector: u64) -> &'a [u8] {
    let name = if selector == 0 { std::ptr::null() } else { sel_getName(selector as *const c_char) };
    if name.is_null() {
        return b"";
    }
    unsafe { CStr::from_ptr(name) }.to_bytes()
}
fn hash_selector(h: &mut SwiftHasher, selector: u64) {
    h.bytes(selector_name(selector));
    h.u8(0xff);
}
fn seeded_selector(seed: u64, selector: u64) -> u64 {
    let mut h = SwiftHasher::new(seed);
    hash_selector(&mut h, selector);
    h.finish()
}
// static Selector.==: arg0/1 = the selectors
extern "C" fn body_selector_eq(f: &mut SwiftFrame) {
    f.ret1((selector_name(f.arg(0)) == selector_name(f.arg(1))) as u64);
}
crate::swift_entry!(obuntu_aot_selector_eq, body_selector_eq);
// Selector.hash(into:): arg0 = &hasher, arg1 = self
extern "C" fn body_selector_hash_into(f: &mut SwiftFrame) {
    hash_selector(SwiftHasher::at(f.arg(0)), f.arg(1));
}
crate::swift_entry!(obuntu_aot_selector_hash_into, body_selector_hash_into);
// Selector.hashValue: arg0 = self
extern "C" fn body_selector_hash_value(f: &mut SwiftFrame) {
    f.ret1(seeded_selector(0, f.arg(0)));
}
crate::swift_entry!(obuntu_aot_selector_hash_value, body_selector_hash_value);
extern "C" fn body_selector_eq_w(f: &mut SwiftFrame) {
    f.ret1((selector_name(rd64(f.arg(0))) == selector_name(rd64(f.arg(1)))) as u64);
}
crate::swift_entry!(obuntu_aot_selector_eq_w, body_selector_eq_w);
extern "C" fn body_selector_hash_into_w(f: &mut SwiftFrame) {
    hash_selector(SwiftHasher::at(f.arg(0)), rd64(f.self_));
}
crate::swift_entry!(obuntu_aot_selector_hash_into_w, body_selector_hash_into_w);
extern "C" fn body_selector_hash_value_w(f: &mut SwiftFrame) {
    f.ret1(seeded_selector(0, rd64(f.self_)));
}
crate::swift_entry!(obuntu_aot_selector_hash_value_w, body_selector_hash_value_w);
extern "C" fn body_selector_raw_hash_w(f: &mut SwiftFrame) {
    f.ret1(seeded_selector(f.arg(0), rd64(f.self_)));
}
crate::swift_entry!(obuntu_aot_selector_raw_hash_w, body_selector_raw_hash_w);

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    use crate::swift_entry_addr as addr;
    static C: OnceLock<[u64; 6]> = OnceLock::new();
    let [object_eq, object_hash, object_desc, object_debug_desc, selector_eq, selector_hash] = *C.get_or_init(|| {
        let (eq, hash) = (known_protocol("SQ"), known_protocol("SH"));
        let desc = known_protocol("s23CustomStringConvertibleP");
        let debug_desc = known_protocol("s28CustomDebugStringConvertibleP");
        let object = obuntu_abi_objc::runtime::ns_object_class() as u64;
        let selector = descriptor_of(known_type("10ObjectiveC8SelectorV"));
        [
            conformance::define(object, eq, None, |_| vec![(1, addr!(obuntu_aot_nsobject_eq_w) as u64)]),
            conformance::define(object, hash, None, |ty| {
                vec![
                    (1, conforms(ty, known_protocol("SQ"))),
                    (2, addr!(obuntu_aot_nsobject_hash_value_w) as u64),
                    (3, addr!(obuntu_aot_nsobject_hash_into_w) as u64),
                    (4, addr!(obuntu_aot_nsobject_raw_hash_w) as u64),
                ]
            }),
            conformance::define(object, desc, None, |_| vec![(1, addr!(obuntu_aot_nsobject_desc_w) as u64)]),
            conformance::define(object, debug_desc, None, |_| vec![(1, addr!(obuntu_aot_nsobject_debug_desc_w) as u64)]),
            conformance::define(selector, eq, None, |_| vec![(1, addr!(obuntu_aot_selector_eq_w) as u64)]),
            conformance::define(selector, hash, None, |ty| {
                vec![
                    (1, conforms(ty, known_protocol("SQ"))),
                    (2, addr!(obuntu_aot_selector_hash_value_w) as u64),
                    (3, addr!(obuntu_aot_selector_hash_into_w) as u64),
                    (4, addr!(obuntu_aot_selector_raw_hash_w) as u64),
                ]
            }),
        ]
    });
    syms.extend([
        ("_$sSo8NSObjectCSQ10ObjectiveCMc", object_eq as usize),
        ("_$sSo8NSObjectCSH10ObjectiveCMc", object_hash as usize),
        ("_$sSo8NSObjectCs23CustomStringConvertible10FoundationMc", object_desc as usize),
        ("_$sSo8NSObjectCs28CustomDebugStringConvertible10FoundationMc", object_debug_desc as usize),
        ("_$s10ObjectiveC8SelectorVSQAAMc", selector_eq as usize),
        ("_$s10ObjectiveC8SelectorVSHAAMc", selector_hash as usize),
        ("_$sSo8NSObjectC10ObjectiveCE2eeoiySbAB_ABtFZ", addr!(obuntu_aot_nsobject_eq)),
        ("_$sSo8NSObjectC10ObjectiveCE4hash4intoys6HasherVz_tF", addr!(obuntu_aot_nsobject_hash_into)),
        ("_$sSo8NSObjectC10ObjectiveCE9hashValueSivg", addr!(obuntu_aot_nsobject_hash_value)),
        ("_$sSo8NSObjectC10ObjectiveCE13_rawHashValue4seedS2i_tF", addr!(obuntu_aot_nsobject_raw_hash)),
        ("_$s10ObjectiveC8SelectorV2eeoiySbAC_ACtFZ", addr!(obuntu_aot_selector_eq)),
        ("_$s10ObjectiveC8SelectorV4hash4intoys6HasherVz_tF", addr!(obuntu_aot_selector_hash_into)),
        ("_$s10ObjectiveC8SelectorV9hashValueSivg", addr!(obuntu_aot_selector_hash_value)),
    ]);
}
