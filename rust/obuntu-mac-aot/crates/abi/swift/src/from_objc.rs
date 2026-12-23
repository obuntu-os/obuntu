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
    let is = |t: &stdlib::StdlibTypeRecord| t.meta as u64 == ty;
    let other = |name: &str| metadata::lookup_known_mangled_type(name).is_some_and(|t| t as u64 == ty);
    let integer = |size, signed| whole.is_some_and(|w| put_integer(out, w, size, signed));
    Some(match () {
        _ if is(&st.t_int) || is(&st.t_int64) => integer(8, true),
        _ if is(&st.t_uint) || is(&st.t_uint64) => integer(8, false),
        _ if is(&st.t_int32) => integer(4, true),
        _ if is(&st.t_uint32) => integer(4, false),
        _ if other("s5Int16V") => integer(2, true),
        _ if other("s6UInt16V") => integer(2, false),
        _ if is(&st.t_int8) => integer(1, true),
        _ if is(&st.t_uint8) => integer(1, false),
        _ if is(&st.t_bool) => matches!(whole, Some(0 | 1)) && integer(1, false),
        _ if is(&st.t_double) || other("12CoreGraphics7CGFloatV") => {
            // An integer must survive the trip.
            let exact = whole.is_none_or(|w| float as i128 == w);
            if exact {
                wr64(out, float.to_bits());
            }
            exact
        }
        _ if is(&st.t_float) => {
            let exact = float.is_nan() || (float as f32) as f64 == float;
            if exact {
                wr32(out, (float as f32).to_bits());
            }
            exact
        }
        _ => return None,
    })
}

/// Casts the object to `ty` (a class, an existential or a bridged type) at `out`.
fn element(object: u64, ty: u64, out: u64) -> bool {
    let holder = [object];
    cast::swift_dynamicCast(out as _, holder.as_ptr() as _, stdlib_types().t_any_object_meta, ty as _, 0)
}

/// Native array storage of the objects in `items` as values of type `ty` (+1).
fn array(items: &[u64], ty: u64) -> Result<u64, u64> {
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
            return Err(item);
        }
    }
    Ok(storage)
}
/// Native storage of the keys (and values, unless `value` is 0) in `pairs` (+1).
fn table(pairs: &[(u64, u64)], key: u64, value: u64, hashable: u64) -> Result<u64, u64> {
    let table = Table::new(key, value, hashable, pairs.len());
    let slot = |ty: u64| alloc(if ty == 0 { 1 } else { size_of(ty).max(1) }, if ty == 0 { 0 } else { align_mask_of(ty) });
    let (k, v) = (slot(key), slot(value));
    let mut bad = None;
    for &(a, b) in pairs {
        if !element(a, key, k) {
            bad = Some(a);
            break;
        }
        if value != 0 && !element(b, value, v) {
            destroy(key, k);
            bad = Some(b);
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
        Some(object) => {
            release(table.storage);
            Err(object)
        }
    }
}
fn array_items(array: u64) -> Vec<u64> {
    nsarray_to_vec(array as *const c_void).unwrap_or_default().into_iter().map(|o| o as u64).collect()
}
fn dictionary_items(dictionary: u64) -> Vec<(u64, u64)> {
    nsdict_to_pairs(dictionary as *const c_void).unwrap_or_default().into_iter().map(|(k, v)| (k as u64, v as u64)).collect()
}
fn set_items(set: u64) -> Vec<(u64, u64)> {
    let all = objc_msgSend(set as *mut c_void, intern_sel("allObjects"), 0, 0, 0, 0);
    array_items(all as u64).into_iter().map(|o| (o, 0)).collect()
}

/// Bridges `object` (borrowed) to the Swift type `ty`, which is not a class or an
/// existential, at `out`. False, with nothing written, when it is not such a value.
pub fn bridge(object: u64, ty: u64, out: u64) -> bool {
    if !is_objc_instance(object as *const c_void) {
        return false;
    }
    let st = stdlib_types();
    if ty == st.t_string.meta as u64 {
        let Some(s) = nsstring_to_string(object as *const c_void) else { return false };
        let s = SwiftString::from_bytes(s.as_bytes());
        wr64(out, s.count_and_flags);
        wr64(out + 8, s.object);
        return true;
    }
    if let Some(done) = nsnumber_to_val(object as *const c_void).and_then(|v| put_number(v, ty, out)) {
        return done;
    }
    if ty == any_hashable::any_hashable_type() {
        let held = crate::concurrency::swift_getObjectType(object as *const c_void) as u64;
        if conforms(held, known_protocol("SH")) == 0 {
            return false;
        }
        any_hashable::wrap_object(out, retain(object));
        return true;
    }
    let descriptor = if metadata::KIND_OPTIONAL == kind(ty) { 0 } else { descriptor_of(ty) };
    let collection = if descriptor == st.t_array.desc as u64 && is_kind(object, c"NSArray") {
        Some(array(&array_items(object), generic_arg(ty, 0)))
    } else if descriptor == st.t_dict.desc as u64 && is_kind(object, c"NSDictionary") {
        let (k, v) = (generic_arg(ty, 0), generic_arg(ty, 1));
        Some(table(&dictionary_items(object), k, v, hashable(k)))
    } else if descriptor == st.t_set.desc as u64 && is_kind(object, c"NSSet") {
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
    let is = |name: &str| metadata::lookup_known_mangled_type(name).is_some_and(|t| t as u64 == ty);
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
const OBJECT_BACKED: [(&str, &CStr); 11] = [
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
    let of = requirement(OBJC_TYPE);
    let class = metadata::swift_getAssociatedTypeWitness(0, wt as _, ty as _, (of - 8) as _, of as _).value;
    if class.is_null() || cast::swift_dynamicCastClass(object as _, class).is_null() {
        return false;
    }
    let witness = rd64(wt + 8 * slot(CONDITIONALLY) as u64);
    if witness < 0x1000 {
        fatal(&format!("{} cannot be bridged from Objective-C", type_name(ty)));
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
/// `_ObjectiveCBridgeable._ObjectiveCType`.
pub const OBJC_TYPE: &str = "_$s15_ObjectiveCTypes01_A11CBridgeablePTl";

// --- `_unconditionallyBridgeFromObjectiveC` and `_conditionallyBridgeFromObjectiveC` ---

fn must(result: Result<u64, u64>, what: &str, ty: u64) -> u64 {
    result.unwrap_or_else(|object| {
        let found = crate::concurrency::swift_getObjectType(object as *const c_void) as u64;
        fatal(&format!("an element of an {what} is a {}, which is not a {}", type_name(found), type_name(ty)))
    })
}
/// Which collection a function is about, its number of type arguments and how to convert it.
const ARRAY: usize = 0;
const DICTIONARY: usize = 1;
const SET: usize = 2;
fn convert<const C: usize>(object: u64, types: [u64; 3]) -> Result<u64, u64> {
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
    f.ret1(must(convert::<C>(f.arg(0), [f.arg(1), f.arg(2), f.arg(3)]), what, f.arg(1)));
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
