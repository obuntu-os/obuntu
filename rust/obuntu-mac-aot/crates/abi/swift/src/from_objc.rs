//! Turning Objective-C objects into the Swift values they bridge to.
//!
//! Collections are converted eagerly, element by element, into native storage.

use crate::foundation_overlay::{swift_data_bridge_from_objc, swift_date_bridge_from_objc, swift_url_bridge_from_objc};
use crate::hash_table::{hashable, Table};
use crate::rt::*;
use crate::stdlib::{self, stdlib_types, SwiftString};
use crate::stdlib_collections::{requirement, slot};
use crate::swiftcc::SwiftFrame;
use crate::{any_hashable, cast, metadata};
use obuntu_abi_foundation::collections::{nsarray_to_vec, nsdict_to_pairs};
use obuntu_abi_foundation::strings::nsstring_to_string;
use obuntu_abi_foundation::values::{nsnumber_to_val, NumberVal};
use obuntu_abi_objc::runtime::{is_objc_instance, objc_getClass, objc_msgSend, objc_opt_isKindOfClass};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_void, CStr};

fn is_kind(object: u64, class: &CStr) -> bool {
    let class = objc_getClass(class.as_ptr());
    !class.is_null() && objc_opt_isKindOfClass(object as *mut c_void, class as *const _)
}

/// The integer `v` as `size` bytes, when it fits.
fn put_integer(out: u64, v: i128, size: u32, signed: bool) -> bool {
    let bits = 8 * size;
    let fits = if signed { v >= -(1 << (bits - 1)) && v < 1 << (bits - 1) } else { v >= 0 && v < 1 << bits };
    if fits {
        unsafe { std::ptr::copy_nonoverlapping((v as u64).to_le_bytes().as_ptr(), out as *mut u8, size as usize) };
    }
    fits
}
/// A number as Swift type `ty`, when it is one and holds the value exactly. None for other types.
fn put_number(v: NumberVal, ty: u64, out: u64) -> Option<bool> {
    let st = stdlib_types();
    let ext = stdlib::external_stdlib();
    let whole = match v {
        NumberVal::Int(i) => Some(i as i128),
        NumberVal::UInt(u) => Some(u as i128),
        NumberVal::Bool(b) => Some(b as i128),
        NumberVal::Double(d) => (d.fract() == 0.0 && d.abs() < 1e20).then_some(d as i128),
    };
    let float = match v {
        NumberVal::Double(d) => d,
        _ => whole.unwrap_or(0) as f64,
    };
    let is = |t: &stdlib::StdlibTypeRecord, e: u64| t.meta as u64 == ty || (e != 0 && e == ty);
    let other = |name: &str, e: u64| {
        (e != 0 && e == ty) || metadata::lookup_known_mangled_type(name).is_some_and(|t| t as u64 == ty)
    };
    let integer = |size, signed| whole.is_some_and(|w| put_integer(out, w, size, signed));
    Some(match () {
        _ if is(&st.t_int, ext.int_meta) || is(&st.t_int64, ext.int64_meta) => integer(8, true),
        _ if is(&st.t_uint, ext.uint_meta) || is(&st.t_uint64, ext.uint64_meta) => integer(8, false),
        _ if is(&st.t_int32, ext.int32_meta) => integer(4, true),
        _ if is(&st.t_uint32, ext.uint32_meta) => integer(4, false),
        _ if other("s5Int16V", ext.int16_meta) => integer(2, true),
        _ if other("s6UInt16V", ext.uint16_meta) => integer(2, false),
        _ if is(&st.t_int8, ext.int8_meta) => integer(1, true),
        _ if is(&st.t_uint8, ext.uint8_meta) => integer(1, false),
        _ if is(&st.t_bool, ext.bool_meta) => matches!(whole, Some(0 | 1)) && integer(1, false),
        _ if is(&st.t_double, ext.double_meta) || other("12CoreGraphics7CGFloatV", 0) => {
            // An integer must survive the trip.
            let exact = whole.is_none_or(|w| float as i128 == w);
            if exact {
                wr64(out, float.to_bits());
            }
            exact
        }
        _ if is(&st.t_float, ext.float_meta) => {
            let exact = float.is_nan() || (float as f32) as f64 == float;
            if exact {
                wr32(out, (float as f32).to_bits());
            }
            exact
        }
        _ => return None,
    })
}

fn objc_class_for_metatype(meta: u64) -> Option<*const obuntu_abi_objc::runtime::ObjcClass> {
    if meta < 0x1000 {
        return None;
    }
    let mk = kind(meta);
    if mk == metadata::KIND_OBJC_CLASS_WRAPPER {
        let cls = metadata::swift_getObjCClassFromMetadata(meta as *const c_void);
        return (!cls.is_null()).then_some(cls as *const _);
    }
    if obuntu_abi_objc::runtime::is_known_objc_class(meta as usize)
        || obuntu_abi_objc::macho_init::canonical_objc_class(meta as usize).is_some()
        || mk == metadata::KIND_CLASS
    {
        return Some(meta as *const _);
    }
    None
}

fn write_metatype_to_target(held_type: u64, ty: u64, out: u64) -> bool {
    let k = kind(ty);
    if k == metadata::KIND_METATYPE && size_of(ty) == 8 {
        let expected = rd64(ty + 8);
        if held_type == expected {
            wr64(out, held_type);
            return true;
        }
        // Subclass metatype cast: check class hierarchy when both are classes.
        if let (Some(h_cls), Some(e_cls)) = (objc_class_for_metatype(held_type), objc_class_for_metatype(expected)) {
            let mut cur = h_cls;
            for _ in 0..32 {
                if cur.is_null() {
                    break;
                }
                if cur == e_cls {
                    wr64(out, held_type);
                    return true;
                }
                cur = obuntu_abi_objc::runtime::class_getSuperclass(cur);
            }
        }
        return false;
    }
    if k == metadata::KIND_EXISTENTIAL_METATYPE {
        let inst = rd64(ty + 8) as *const c_void;
        if let Some(info) = metadata::lookup_existential_info(inst) {
            let swift_protos: Vec<usize> = info
                .protocols
                .iter()
                .copied()
                .filter(|&p| p & metadata::OBJC_PROTOCOL_BIT == 0)
                .collect();
            if swift_protos.is_empty() && size_of(ty) == 8 {
                wr64(out, held_type);
                return true;
            }
            let type_meta = if obuntu_abi_objc::runtime::is_known_objc_class(held_type as usize) {
                let m = metadata::swift_getObjCClassMetadata(held_type as *const c_void) as u64;
                if m != 0 { m } else { held_type }
            } else {
                held_type
            };
            let mut wts = Vec::with_capacity(swift_protos.len());
            for p in swift_protos {
                let w = conforms(type_meta, p as u64);
                let wt = if w != 0 { w } else { conforms(held_type, p as u64) };
                if wt == 0 {
                    return false;
                }
                wts.push(wt);
            }
            if size_of(ty) == 8 + 8 * wts.len() {
                wr64(out, type_meta);
                for (i, wt) in wts.into_iter().enumerate() {
                    wr64(out + 8 + 8 * i as u64, wt);
                }
                return true;
            }
        } else if size_of(ty) == 8 {
            wr64(out, held_type);
            return true;
        }
    }
    false
}

/// Casts the object to `ty` (a class, an existential or a bridged type) at `out`.
fn element(object: u64, ty: u64, out: u64) -> bool {
    if let Some((inner_ptr, inner_meta)) = stdlib::unbox_swift_value(object as *const c_void) {
        let ik = kind(inner_meta as u64);
        let tk = kind(ty);
        if (ik == metadata::KIND_METATYPE || ik == metadata::KIND_EXISTENTIAL_METATYPE)
            && (tk == metadata::KIND_METATYPE || tk == metadata::KIND_EXISTENTIAL_METATYPE)
        {
            return write_metatype_to_target(rd64(inner_ptr as u64), ty, out);
        }
        return cast::swift_dynamicCast(
            out as _,
            inner_ptr as *mut c_void,
            inner_meta,
            ty as _,
            0,
        );
    }
    let k = kind(ty);
    if k == metadata::KIND_METATYPE || k == metadata::KIND_EXISTENTIAL_METATYPE {
        let is_cls = obuntu_abi_objc::runtime::is_known_objc_class(object as usize)
            || obuntu_abi_objc::macho_init::canonical_objc_class(object as usize).is_some()
            || kind(object) == metadata::KIND_CLASS
            || kind(object) == metadata::KIND_OBJC_CLASS_WRAPPER
            || (kind(object) >= 0x10000 && (rd64(object + 0x20) & 0x3) != 0);
        if is_cls && write_metatype_to_target(object, ty, out) {
            return true;
        }
    }
    let holder = [object];
    cast::swift_dynamicCast(out as _, holder.as_ptr() as _, stdlib_types().t_any_object_meta, ty as _, 0)
}

/// Native array storage of the objects in `items` as values of type `ty` (+1).
pub(crate) fn array(items: &[u64], ty: u64) -> Result<u64, (u64, u64)> {
    if items.is_empty() {
        return Ok(stdlib::empty_array_storage_ptr() as u64);
    }
    let new = stdlib::swift_allocate_uninitialized_array(items.len(), ty as *const c_void);
    let (storage, stride) = (new.array_storage as u64, stride_of(ty) as u64);
    for (i, &item) in items.iter().enumerate() {
        if !element(item, ty, new.elem_ptr as u64 + i as u64 * stride) {
            for j in 0..i as u64 {
                destroy(ty, new.elem_ptr as u64 + j * stride);
            }
            wr64(storage + 16, 0);
            release(storage);
            return Err((item, ty));
        }
    }
    Ok(storage)
}
/// Native storage of the keys (and values, unless `value` is 0) in `pairs` (+1).
pub(crate) fn table(pairs: &[(u64, u64)], key: u64, value: u64, hashable: u64) -> Result<u64, (u64, u64)> {
    let table = Table::new(key, value, hashable, pairs.len());
    let slot = |ty: u64| alloc(if ty == 0 { 1 } else { size_of(ty).max(1) }, if ty == 0 { 0 } else { align_mask_of(ty) });
    let (k, v) = (slot(key), slot(value));
    let mut bad = None;
    for &(a, b) in pairs {
        if !element(a, key, k) {
            bad = Some((a, key));
            break;
        }
        if value != 0 && !element(b, value, v) {
            destroy(key, k);
            bad = Some((b, value));
            break;
        }
        if !table.insert(k, v) {
            // Different objects, the same Swift key: one of them wins.
            destroy(key, k);
            if value != 0 {
                destroy(value, v);
            }
        }
    }
    dealloc(k);
    dealloc(v);
    match bad {
        None => Ok(table.storage),
        Some(pair) => {
            release(table.storage);
            Err(pair)
        }
    }
}
pub(crate) fn array_items(array: u64) -> Vec<u64> {
    nsarray_to_vec(array as *const c_void).unwrap_or_default().into_iter().map(|o| o as u64).collect()
}
pub(crate) fn dictionary_items(dictionary: u64) -> Vec<(u64, u64)> {
    nsdict_to_pairs(dictionary as *const c_void).unwrap_or_default().into_iter().map(|(k, v)| (k as u64, v as u64)).collect()
}
pub(crate) fn set_items(set: u64) -> Vec<(u64, u64)> {
    let all = objc_msgSend(set as *mut c_void, intern_sel("allObjects"), 0, 0, 0, 0);
    array_items(all as u64).into_iter().map(|o| (o, 0)).collect()
}

/// Bridges `object` (borrowed) to the Swift type `ty`, which is not a class or an
/// existential, at `out`. False, with nothing written, when it is not such a value.
pub fn bridge(object: u64, ty: u64, out: u64) -> bool {
    if !is_objc_instance(object as *const c_void)
        && !obuntu_abi_objc::runtime::is_cf_bridged_object(object as *const c_void)
        && obuntu_abi_objc::runtime::object_getClass(object as *const c_void).is_null()
    {
        return false;
    }
    let st = stdlib_types();
    let ext = stdlib::external_stdlib();
    let is = |name: &str| metadata::lookup_known_mangled_type(name).is_some_and(|t| t as u64 == ty);
    if ty == st.t_string.meta as u64 || (ext.string_meta != 0 && ty == ext.string_meta) || is(crate::uttype_overlay::TAG_CLASS) {
        let Some(s) = nsstring_to_string(object as *const c_void) else { return false };
        let s = SwiftString::from_bytes(s.as_bytes());
        wr64(out, s.count_and_flags);
        wr64(out + 8, s.object);
        return true;
    }
    if let Some(done) = nsnumber_to_val(object as *const c_void).and_then(|v| put_number(v, ty, out)) {
        return done;
    }
    if ty == any_hashable::any_hashable_type() || (ext.any_hashable_meta != 0 && ty == ext.any_hashable_meta) {
        let held = crate::concurrency::swift_getObjectType(object as *const c_void) as u64;
        if conforms(held, known_protocol("SH")) == 0 {
            return false;
        }
        any_hashable::wrap_object(out, retain(object));
        return true;
    }
    let descriptor = if metadata::KIND_OPTIONAL == kind(ty) { 0 } else { descriptor_of(ty) };
    let is_arr = descriptor == st.t_array.desc as u64 || (ext.array_desc != 0 && descriptor == ext.array_desc);
    let is_dict = descriptor == st.t_dict.desc as u64 || (ext.dict_desc != 0 && descriptor == ext.dict_desc);
    let is_set = descriptor == st.t_set.desc as u64 || (ext.set_desc != 0 && descriptor == ext.set_desc);
    let collection = if is_arr && is_kind(object, c"NSArray") {
        Some(array(&array_items(object), generic_arg(ty, 0)))
    } else if is_dict && is_kind(object, c"NSDictionary") {
        let (k, v) = (generic_arg(ty, 0), generic_arg(ty, 1));
        Some(table(&dictionary_items(object), k, v, hashable(k)))
    } else if is_set && is_kind(object, c"NSSet") {
        let k = generic_arg(ty, 0);
        Some(table(&set_items(object), k, 0, hashable(k)))
    } else {
        None
    };
    if let Some(storage) = collection {
        return match storage {
            Ok(s) => {
                wr64(out, s);
                true
            }
            Err(_) => false,
        };
    }
    if is("10Foundation4DateV") && is_kind(object, c"NSDate") {
        wr64(out, swift_date_bridge_from_objc(object as *const c_void).ref_secs.to_bits());
        return true;
    }
    if is("10Foundation3URLV") && is_kind(object, c"NSURL") {
        wr64(out, swift_url_bridge_from_objc(object as *mut c_void).nsurl as u64);
        return true;
    }
    if is("10Foundation4DataV") && is_kind(object, c"NSData") {
        let d = swift_data_bridge_from_objc(object as *const c_void);
        wr64(out, d.w0);
        wr64(out + 8, d.w1);
        return true;
    }
    if is("10Foundation4UUIDV") && is_kind(object, c"NSUUID") {
        objc_msgSend(object as *mut c_void, intern_sel("getUUIDBytes:"), out as usize, 0, 0, 0);
        return true;
    }
    if let Some(class) = object_backed_class(ty) {
        if !is_kind(object, class) {
            return false;
        }
        // Mutable ones are values once they are in Swift, so they get a copy of their own.
        let copy = match class {
            c if c == c"NSURLComponents" || c == c"NSCalendar" || c == c"NSDateComponents" => Some("copy"),
            c if c == c"NSURLRequest" => Some("mutableCopy"),
            _ => None,
        };
        let own = match copy {
            Some(message) => objc_msgSend(object as *mut c_void, intern_sel(message), 0, 0, 0, 0) as u64,
            None => retain(object),
        };
        wr64(out, own);
        return true;
    }
    through_conformance(object, ty, out)
}

/// Foundation's Swift structs that hold just the object they are bridged to.
const OBJECT_BACKED: [(&str, &CStr); 12] = [
    (crate::uttype_overlay::TYPE, c"UTType"),
    ("10Foundation10URLRequestV", c"NSURLRequest"),
    ("10Foundation12URLQueryItemV", c"NSURLQueryItem"),
    ("10Foundation13URLComponentsV", c"NSURLComponents"),
    ("10Foundation8CalendarV", c"NSCalendar"),
    ("10Foundation8TimeZoneV", c"NSTimeZone"),
    ("10Foundation6LocaleV", c"NSLocale"),
    ("10Foundation14DateComponentsV", c"NSDateComponents"),
    ("10Foundation12DateIntervalV", c"NSDateInterval"),
    ("10Foundation12CharacterSetV", c"NSCharacterSet"),
    ("10Foundation8IndexSetV", c"NSIndexSet"),
    ("10Foundation9IndexPathV", c"NSIndexPath"),
];

/// The Objective-C class behind such a struct.
pub fn object_backed_class(ty: u64) -> Option<&'static CStr> {
    OBJECT_BACKED.iter().find(|(name, _)| metadata::lookup_known_mangled_type(name).is_some_and(|t| t as u64 == ty)).map(|&(_, c)| c)
}

/// Bridges through the type's own `_ObjectiveCBridgeable` conformance (apps carry those of
/// the types they define or import from Objective-C).
fn through_conformance(object: u64, ty: u64, out: u64) -> bool {
    const CONDITIONALLY: &str = "_$ss21_ObjectiveCBridgeableP024_conditionallyBridgeFromA1C_6resultSb01_A5CTypeQz_xSgztFZTq";
    let wt = conforms(ty, known_protocol("s21_ObjectiveCBridgeableP"));
    if wt == 0 {
        return false;
    }
    let ext = stdlib::external_stdlib();
    let (base, of) = if ext.objc_bridgeable_tl != 0 && ext.objc_bridgeable_objc_type != 0 {
        (ext.objc_bridgeable_tl, ext.objc_bridgeable_objc_type)
    } else {
        let req = requirement(OBJC_TYPE) as u64;
        (req - 8, req)
    };
    let class = metadata::swift_getAssociatedTypeWitness(0, wt as _, ty as _, base as _, of as _).value;
    if class.is_null() || cast::swift_dynamicCastClass(object as _, class).is_null() {
        return false;
    }
    let witness = rd64(wt + 8 * slot(CONDITIONALLY) as u64);
    if witness < 0x1000 {
        fatal(&format!("{} cannot be bridged from Objective-C", type_name(ty)));
    }
    if is_host_bridge_witness(witness) {
        return false;
    }
    let optional = optional_of(ty);
    let result = alloc(size_of(optional).max(1), align_mask_of(optional));
    store_nil(ty, result, true);
    call(witness, ty, 0, &[object, result, ty, wt]);
    let made = !is_nil(ty, result);
    if made {
        init_take(ty, out, result);
    }
    dealloc(result);
    made
}
/// Bridge an `NSDictionary` to Swift `[AnyHashable: Any]` storage (returns 0 if null or empty fails).
pub fn nsdict_to_swift_any_hashable(object: u64) -> u64 {
    if object < 0x1000 || !is_kind(object, c"NSDictionary") {
        return 0;
    }
    let k = any_hashable::any_hashable_type();
    let v = stdlib_types().t_any.meta as u64;
    table(&dictionary_items(object), k, v, hashable(k)).unwrap_or(0)
}

/// `_ObjectiveCBridgeable._ObjectiveCType`.
pub const OBJC_TYPE: &str = "_$s15_ObjectiveCTypes01_A11CBridgeablePTl";

// --- `_unconditionallyBridgeFromObjectiveC` and `_conditionallyBridgeFromObjectiveC` ---

fn describe_bridge_ty(ty: u64) -> String {
    if obuntu_abi_objc::runtime::is_known_objc_class(ty as usize) {
        let cname = obuntu_abi_objc::runtime::class_getName(ty as *const obuntu_abi_objc::runtime::ObjcClass);
        if !cname.is_null() {
            return unsafe { std::ffi::CStr::from_ptr(cname) }.to_string_lossy().into_owned();
        }
    }
    if kind(ty) == metadata::KIND_OBJC_CLASS_WRAPPER {
        let cls = rd64(ty + 8) as *const obuntu_abi_objc::runtime::ObjcClass;
        if obuntu_abi_objc::runtime::is_known_objc_class(cls as usize) {
            let cname = obuntu_abi_objc::runtime::class_getName(cls);
            if !cname.is_null() {
                return unsafe { std::ffi::CStr::from_ptr(cname) }.to_string_lossy().into_owned();
            }
        }
    }
    if kind(ty) == metadata::KIND_EXISTENTIAL_METATYPE {
        let inst = rd64(ty + 8) as *const c_void;
        if let Some(info) = metadata::lookup_existential_info(inst) {
            let ps: Vec<String> = info
                .protocols
                .iter()
                .map(|&p| {
                    if p & metadata::OBJC_PROTOCOL_BIT != 0 {
                        let ptr = (p & !metadata::OBJC_PROTOCOL_BIT) as *const obuntu_abi_objc::protocol::ObjcProtocol;
                        let n = obuntu_abi_objc::protocol::protocol_getName(ptr);
                        if !n.is_null() {
                            format!("@objc {}", unsafe { CStr::from_ptr(n) }.to_string_lossy())
                        } else {
                            format!("@objc {ptr:#x?}")
                        }
                    } else {
                        metadata::protocol_name(p)
                    }
                })
                .collect();
            return format!("existential metatype [{}] (size={})", ps.join(" & "), size_of(ty));
        }
    }
    type_name(ty)
}

fn must(result: Result<u64, (u64, u64)>, what: &str) -> u64 {
    result.unwrap_or_else(|(object, ty)| {
        let found = crate::concurrency::swift_getObjectType(object as *const c_void) as u64;
        let is_objc = is_objc_instance(object as *const c_void);
        let obj_cls = if is_objc {
            let c = obuntu_abi_objc::runtime::object_getClass(object as *const c_void);
            if !c.is_null() {
                let n = obuntu_abi_objc::runtime::class_getName(c);
                if !n.is_null() { unsafe { std::ffi::CStr::from_ptr(n) }.to_string_lossy().into_owned() } else { String::new() }
            } else { String::new() }
        } else { String::new() };
        let wt = conforms(ty, known_protocol("s21_ObjectiveCBridgeableP"));
        fatal(&format!(
            "an element of an {what} is a {} (obj={object:#x} objc={is_objc} cls={obj_cls:?}), which is not a {} (ty={ty:#x} kind={:#x} wt={wt:#x})",
            describe_bridge_ty(found),
            describe_bridge_ty(ty),
            kind(ty),
        ))
    })
}
/// Which collection a function is about, its number of type arguments and how to convert it.
const ARRAY: usize = 0;
const DICTIONARY: usize = 1;
const SET: usize = 2;
fn convert<const C: usize>(object: u64, types: [u64; 3]) -> Result<u64, (u64, u64)> {
    let [t, u, v] = types;
    match C {
        ARRAY => array(&array_items(object), t),
        DICTIONARY => table(&dictionary_items(object), t, u, v),
        _ => table(&set_items(object), t, 0, u),
    }
}
// arg0 = the collection or nil, then its type arguments (and `Hashable` table); returns storage
extern "C" fn body_unconditionally<const C: usize>(f: &mut SwiftFrame) {
    let what = ["NSArray", "NSDictionary", "NSSet"][C];
    f.ret1(must(convert::<C>(f.arg(0), [f.arg(1), f.arg(2), f.arg(3)]), what));
}
crate::swift_entry!(obuntu_aot_array_from_objc, body_unconditionally::<ARRAY>);
crate::swift_entry!(obuntu_aot_dictionary_from_objc, body_unconditionally::<DICTIONARY>);
crate::swift_entry!(obuntu_aot_set_from_objc, body_unconditionally::<SET>);
// arg0 = the collection, arg1 = &result (an optional), then the same; returns whether it worked
extern "C" fn body_conditionally<const C: usize>(f: &mut SwiftFrame) {
    let storage = convert::<C>(f.arg(0), [f.arg(2), f.arg(3), f.arg(4)]);
    let old = rd64(f.arg(1));
    wr64(f.arg(1), storage.unwrap_or(0));
    release(old);
    f.ret1(storage.is_ok() as u64);
}
crate::swift_entry!(obuntu_aot_array_from_objc_if, body_conditionally::<ARRAY>);
crate::swift_entry!(obuntu_aot_dictionary_from_objc_if, body_conditionally::<DICTIONARY>);
crate::swift_entry!(obuntu_aot_set_from_objc_if, body_conditionally::<SET>);

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    use crate::swift_entry_addr as addr;
    syms.extend([
        ("_$sSa10FoundationE36_unconditionallyBridgeFromObjectiveCySayxGSo7NSArrayCSgFZ", addr!(obuntu_aot_array_from_objc)),
        ("_$sSD10FoundationE36_unconditionallyBridgeFromObjectiveCySDyxq_GSo12NSDictionaryCSgFZ", addr!(obuntu_aot_dictionary_from_objc)),
        ("_$sSh10FoundationE36_unconditionallyBridgeFromObjectiveCyShyxGSo5NSSetCSgFZ", addr!(obuntu_aot_set_from_objc)),
        ("_$sSa10FoundationE34_conditionallyBridgeFromObjectiveC_6resultSbSo7NSArrayC_SayxGSgztFZ", addr!(obuntu_aot_array_from_objc_if)),
        (
            "_$sSD10FoundationE34_conditionallyBridgeFromObjectiveC_6resultSbSo12NSDictionaryC_SDyxq_GSgztFZ",
            addr!(obuntu_aot_dictionary_from_objc_if),
        ),
        ("_$sSh10FoundationE34_conditionallyBridgeFromObjectiveC_6resultSbSo5NSSetC_ShyxGSgztFZ", addr!(obuntu_aot_set_from_objc_if)),
    ]);
}

// --- `_ObjectiveCBridgeable` protocol conformances registered with external `libswiftCore.dylib` ---

extern "C" fn body_objc_bridge_to(f: &mut SwiftFrame) {
    let val = f.self_;
    let meta = f.arg(0);
    f.ret1(crate::bridge_values::bridge_value_at(val as *const c_void, meta as *const c_void) as u64);
}
extern "C" fn body_objc_bridge_force(f: &mut SwiftFrame) {
    let (src, out, ty) = (f.arg(0), f.arg(1), f.arg(2));
    if bridge(src, ty, out) {
        store_nil(ty, out, false);
    } else {
        store_nil(ty, out, true);
    }
}
extern "C" fn body_objc_bridge_cond(f: &mut SwiftFrame) {
    let (src, out, ty) = (f.arg(0), f.arg(1), f.arg(2));
    if bridge(src, ty, out) {
        store_nil(ty, out, false);
        f.ret1(1);
    } else {
        store_nil(ty, out, true);
        f.ret1(0);
    }
}
extern "C" fn body_objc_bridge_uncond(f: &mut SwiftFrame) {
    let (src, ty, out) = (f.arg(0), f.arg(1), f.indirect);
    if !bridge(src, ty, out) {
        let sz = size_of(ty);
        if out >= 0x1000 && sz > 0 && sz <= 4096 {
            unsafe { std::ptr::write_bytes(out as *mut u8, 0, sz) };
        }
    }
}
crate::swift_entry!(obuntu_aot_objc_bridge_to, body_objc_bridge_to);
crate::swift_entry!(obuntu_aot_objc_bridge_force, body_objc_bridge_force);
crate::swift_entry!(obuntu_aot_objc_bridge_cond, body_objc_bridge_cond);
crate::swift_entry!(obuntu_aot_objc_bridge_uncond, body_objc_bridge_uncond);

pub(crate) fn is_host_bridge_witness(addr: u64) -> bool {
    let a = addr as usize;
    a == crate::swift_entry_addr!(obuntu_aot_objc_bridge_to)
        || a == crate::swift_entry_addr!(obuntu_aot_objc_bridge_force)
        || a == crate::swift_entry_addr!(obuntu_aot_objc_bridge_cond)
        || a == crate::swift_entry_addr!(obuntu_aot_objc_bridge_uncond)
}

/// Registers real Darwin `_ObjectiveCBridgeable` conformances for stdlib & Foundation overlay
/// types with a loaded `libswiftCore.dylib` via `_swift_registerProtocolConformances`.
pub fn register_external_objc_bridgeable_conformances() {
    use crate::swift_entry_addr as addr;
    let ext = stdlib::external_stdlib();
    if ext.register_conformances == 0 || ext.proto_objc_bridgeable == 0 {
        return;
    }
    obuntu_abi_foundation::init_foundation_classes();
    let fnd = crate::foundation_overlay::foundation_types();
    let cgfloat_desc = metadata::lookup_known_mangled_type("12CoreGraphics7CGFloatV")
        .map(|m| metadata::swift_getTypeContextDescriptor(m) as u64)
        .unwrap_or(0);
    let pairs: &[(u64, &CStr)] = &[
        (ext.string_desc, c"NSString"),
        (ext.int_desc, c"NSNumber"),
        (ext.uint_desc, c"NSNumber"),
        (ext.int64_desc, c"NSNumber"),
        (ext.uint64_desc, c"NSNumber"),
        (ext.int32_desc, c"NSNumber"),
        (ext.uint32_desc, c"NSNumber"),
        (ext.int16_desc, c"NSNumber"),
        (ext.uint16_desc, c"NSNumber"),
        (ext.int8_desc, c"NSNumber"),
        (ext.uint8_desc, c"NSNumber"),
        (ext.bool_desc, c"NSNumber"),
        (ext.double_desc, c"NSNumber"),
        (ext.float_desc, c"NSNumber"),
        (cgfloat_desc, c"NSNumber"),
        (ext.array_desc, c"NSArray"),
        (ext.dict_desc, c"NSDictionary"),
        (ext.set_desc, c"NSSet"),
        (fnd.t_date.desc as u64, c"NSDate"),
        (fnd.t_url.desc as u64, c"NSURL"),
        (fnd.t_data.desc as u64, c"NSData"),
        (fnd.t_uuid.desc as u64, c"NSUUID"),
    ];
    let entries: Vec<(u64, usize)> = pairs
        .iter()
        .filter_map(|&(desc, cname)| {
            if desc == 0 {
                return None;
            }
            let cls = objc_getClass(cname.as_ptr()) as usize;
            if cls == 0 {
                return None;
            }
            Some((desc, cls))
        })
        .collect();
    if entries.is_empty() {
        return;
    }

    const BLOCK_SZ: usize = 96;
    let n = entries.len();
    let rec_bytes = n * 4;
    let blocks_off = (rec_bytes + 7) & !7;
    let total = blocks_off + n * BLOCK_SZ;
    let slab = Box::leak(vec![0u8; total].into_boxed_slice());
    let base = slab.as_mut_ptr();

    for (i, &(type_desc, objc_cls)) in entries.iter().enumerate() {
        let blk_off = blocks_off + i * BLOCK_SZ;
        let rec_off = i * 4;
        let rel_to_desc = (blk_off as isize - rec_off as isize) as i32;
        unsafe {
            std::ptr::write_unaligned(base.add(rec_off) as *mut i32, rel_to_desc);
            let blk = base.add(blk_off);
            let proto_rel: i32 = (64 - 0) | 1;
            let type_rel: i32 = 72 - 4;
            let wt_rel: i32 = 16 - 8;
            let flags: u32 = 0x08;
            std::ptr::write_unaligned(blk.add(0) as *mut i32, proto_rel);
            std::ptr::write_unaligned(blk.add(4) as *mut i32, type_rel);
            std::ptr::write_unaligned(blk.add(8) as *mut i32, wt_rel);
            std::ptr::write_unaligned(blk.add(12) as *mut u32, flags);
            let wt: [usize; 6] = [
                blk as usize,
                objc_cls,
                addr!(obuntu_aot_objc_bridge_to),
                addr!(obuntu_aot_objc_bridge_force),
                addr!(obuntu_aot_objc_bridge_cond),
                addr!(obuntu_aot_objc_bridge_uncond),
            ];
            std::ptr::copy_nonoverlapping(wt.as_ptr() as *const u8, blk.add(16), 48);
            std::ptr::write_unaligned(blk.add(64) as *mut u64, ext.proto_objc_bridgeable);
            std::ptr::write_unaligned(blk.add(72) as *mut u64, type_desc);
        }
    }

    let begin = base as u64;
    let end = unsafe { base.add(rec_bytes) } as u64;
    let _ = obuntu_abi_darwin::guest_call::call_c(ext.register_conformances as usize, &[begin, end]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swift_value_boxes_and_unboxes_values_and_metatypes() {
        obuntu_abi_foundation::init_foundation_classes();
        let st = stdlib_types();
        let int_meta = st.t_int.meta;

        // 1. Arbitrary Swift value boxed in _SwiftValue unboxes via unbox_swift_value and dynamic cast.
        let val: i64 = 0x1122_3344_5566_7788;
        let boxed = stdlib::box_swift_value(&val as *const i64 as *const c_void, int_meta);
        assert!(!boxed.is_null());
        let (inner_ptr, inner_meta) = stdlib::unbox_swift_value(boxed as *const c_void).expect("unbox value");
        assert_eq!(inner_meta, int_meta);
        assert_eq!(unsafe { *(inner_ptr as *const i64) }, val);

        let mut out_val: i64 = 0;
        assert!(element(boxed as u64, int_meta as u64, &mut out_val as *mut i64 as u64));
        assert_eq!(out_val, val);

        // 2. Existential metatype (Any.Type) bridging round-trip for both ObjC class and Swift value type.
        let any_meta = metadata::swift_getExistentialTypeMetadata(
            1,
            std::ptr::null(),
            0,
            std::ptr::null(),
        );
        let any_type_meta = metadata::swift_getExistentialMetatypeMetadata(any_meta);
        let int_metatype = metadata::swift_getMetatypeMetadata(int_meta);

        // Swift struct metatype -> bridged via _SwiftValue -> unboxed back to Any.Type
        let mut held_int = int_meta as u64;
        let bridged_int_ty = stdlib::swift_bridge_anything_to_objc(
            &mut held_int as *mut u64 as *mut c_void,
            int_metatype,
        );
        assert!(!bridged_int_ty.is_null());
        let mut out_ty: u64 = 0;
        assert!(element(bridged_int_ty as u64, any_type_meta as u64, &mut out_ty as *mut u64 as u64));
        assert_eq!(out_ty, int_meta as u64);

        // ObjC Class metatype -> bridged directly as Class -> unboxed back to Any.Type
        let nsobj_cls = objc_getClass(c"NSObject".as_ptr()) as *const c_void;
        assert!(!nsobj_cls.is_null());
        let mut held_cls = nsobj_cls as u64;
        let bridged_cls_ty = stdlib::swift_bridge_anything_to_objc(
            &mut held_cls as *mut u64 as *mut c_void,
            any_type_meta,
        );
        assert_eq!(bridged_cls_ty as *const c_void, nsobj_cls);
        let mut out_cls: u64 = 0;
        assert!(element(bridged_cls_ty as u64, any_type_meta as u64, &mut out_cls as *mut u64 as u64));
        assert_eq!(out_cls, nsobj_cls as u64);
    }
}
