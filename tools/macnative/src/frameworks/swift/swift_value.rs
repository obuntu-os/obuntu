//! Bridging any Swift value to an Objective-C object (`_bridgeAnythingToObjectiveC`), the
//! `__SwiftValue` box for values without an Objective-C counterpart, and the Foundation structs
//! that are a thin value-semantic wrapper around one Foundation object.

#![allow(non_snake_case)]

use super::abi::{self, rd64, wr64};
use super::{conformance, errors, generic, heap, interop, metadata, overlays, stdlib};
use crate::frameworks::corefoundation::cf::bridge;
use crate::frameworks::objc;
use std::collections::HashMap;
use std::sync::OnceLock;

// ---------------------------------------------------------------- Foundation structs over one object

struct Wrapper {
    name: &'static str,
    class: &'static str,
    /// The struct mutates its object, so copying the struct copies the object.
    mutable: bool,
}

const WRAPPERS: &[Wrapper] = &[
    Wrapper { name: "URLRequest", class: "NSURLRequest", mutable: true },
    Wrapper { name: "URLComponents", class: "NSURLComponents", mutable: true },
    Wrapper { name: "URLQueryItem", class: "NSURLQueryItem", mutable: false },
    Wrapper { name: "IndexSet", class: "NSIndexSet", mutable: true },
    Wrapper { name: "IndexPath", class: "NSIndexPath", mutable: false },
    Wrapper { name: "TimeZone", class: "NSTimeZone", mutable: false },
    Wrapper { name: "Calendar", class: "NSCalendar", mutable: true },
    Wrapper { name: "DateComponents", class: "NSDateComponents", mutable: true },
    Wrapper { name: "DateInterval", class: "NSDateInterval", mutable: false },
    Wrapper { name: "PersonNameComponents", class: "NSPersonNameComponents", mutable: true },
];

fn copy_object(o: u64) -> u64 {
    if o == 0 {
        return 0;
    }
    if unsafe { objc::msg_send(o, "respondsToSelector:", &[objc::selector("mutableCopyWithZone:")]) } & 0xff != 0 {
        return unsafe { objc::msg_send(o, "mutableCopy", &[]) };
    }
    if unsafe { objc::msg_send(o, "respondsToSelector:", &[objc::selector("copy")]) } & 0xff != 0 {
        let c = unsafe { objc::msg_send(o, "copy", &[]) };
        if c != 0 {
            return c;
        }
    }
    interop::objc_retain(o)
}

extern "C" fn vw_wrapper_init_copy(d: u64, s: u64, _md: u64) -> u64 {
    wr64(d, copy_object(rd64(s)));
    d
}
extern "C" fn vw_wrapper_assign_copy(d: u64, s: u64, _md: u64) -> u64 {
    let new = copy_object(rd64(s));
    let old = rd64(d);
    wr64(d, new);
    interop::objc_release(old);
    d
}

fn mutable_wrapper_vwt() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| {
        let base = metadata::builtins().unknown;
        metadata::make_vwt(metadata::VwtSpec {
            copy: vw_wrapper_init_copy as usize as u64,
            destroy: rd64(base + metadata::VW_DESTROY),
            assign_copy: vw_wrapper_assign_copy as usize as u64,
            take: rd64(base + metadata::VW_INIT_TAKE),
            assign_take: rd64(base + metadata::VW_ASSIGN_TAKE),
            get_tag: rd64(base + metadata::VW_GET_TAG_SP),
            store_tag: rd64(base + metadata::VW_STORE_TAG_SP),
            size: 8,
            align_mask: 7,
            flags_extra: metadata::F_NON_POD,
            xi: metadata::vwt_xi(base),
        })
    })
}

/// `(descriptor, metadata)` of each wrapper, in `WRAPPERS` order.
fn wrapper_types() -> &'static [(u64, u64)] {
    static T: OnceLock<Vec<(u64, u64)>> = OnceLock::new();
    T.get_or_init(|| {
        WRAPPERS
            .iter()
            .map(|w| stdlib::make_value_type("Foundation", w.name, false, if w.mutable { mutable_wrapper_vwt() } else { metadata::builtins().unknown }))
            .collect()
    })
}

/// The wrapper struct whose metadata is `ty`.
fn wrapper(ty: u64) -> Option<&'static Wrapper> {
    static BY_MD: OnceLock<HashMap<u64, usize>> = OnceLock::new();
    let m = BY_MD.get_or_init(|| wrapper_types().iter().enumerate().map(|(i, t)| (t.1, i)).collect());
    m.get(&ty).map(|&i| &WRAPPERS[i])
}

extern "C" fn ma_wrapper<const I: usize>(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: wrapper_types()[I].1, state: metadata::STATE_COMPLETE }
}

/// Imported `NSString *`-backed newtypes (`NSAttributedString.Key`, `Notification.Name`...): a
/// struct in the `__C` module holding the object, which declares `_ObjectiveCBridgeable`.
fn is_object_newtype(ty: u64) -> bool {
    if metadata::kind(ty) != metadata::K_STRUCT || metadata::size_of(ty) != 8 {
        return false;
    }
    let d = generic::descriptor_of(ty);
    let m = super::desc::module_of(d);
    m != 0 && super::desc::name(m) == "__C" && conformance::swift_conformsToProtocol2(ty, stdlib::proto_objc_bridgeable()) != 0
}

// ---------------------------------------------------------------- value -> object

/// Object with a natural Objective-C counterpart for the value at `src`, +1; `None` if the value
/// has to be boxed.
fn natural(src: u64, ty: u64) -> Option<u64> {
    match metadata::kind(ty) {
        metadata::K_OPTIONAL => {
            let wrapped = rd64(generic::generic_args_ptr(ty));
            if metadata::vwt_get_tag_sp(wrapped, src, 1) != 0 {
                return Some(interop::objc_retain(unsafe { objc::msg_send(objc::class_by_name("NSNull"), "null", &[]) }));
            }
            return Some(bridge_any(src, wrapped));
        }
        metadata::K_EXISTENTIAL => {
            return Some(match metadata::existential_repr(ty) {
                metadata::ExRepr::Class => heap::swift_unknownObjectRetain(rd64(src)),
                // errors are `NSError`s (or bridge to one lazily)
                metadata::ExRepr::Error => errors::swift_errorRetain(rd64(src)),
                metadata::ExRepr::Opaque => {
                    let dynamic = rd64(src + 24);
                    bridge_any(metadata::project_buffer(dynamic, src), dynamic)
                }
            });
        }
        metadata::K_METATYPE | metadata::K_EXISTENTIAL_METATYPE => {
            // a thin metatype value has no storage: its type is in the metadata
            let value = if metadata::size_of(ty) == 0 { rd64(ty + 8) } else { rd64(src) };
            let class = metadata::class_object_of(value);
            return (class != 0).then_some(class);
        }
        metadata::K_CLASS | metadata::K_OBJC_WRAPPER | metadata::K_FOREIGN_CLASS | metadata::K_FOREIGN_REF => {
            return Some(heap::swift_unknownObjectRetain(rd64(src)));
        }
        _ => {}
    }
    if ty == stdlib::md_any_hashable() {
        let (base, p, _) = stdlib::any_hashable_project(src);
        return Some(bridge_any(p, base));
    }
    if let Some(w) = wrapper(ty) {
        let o = rd64(src);
        return Some(if w.mutable { unsafe { objc::msg_send(o, "copy", &[]) } } else { interop::objc_retain(o) });
    }
    if is_object_newtype(ty) {
        return Some(interop::objc_retain(rd64(src)));
    }
    overlays::bridge_value_to_objc(src, ty)
}

/// `_bridgeAnythingToObjectiveC`: an object for any value, +1.
pub fn bridge_any(src: u64, ty: u64) -> u64 {
    natural(src, ty).unwrap_or_else(|| box_value(src, ty))
}

// ---------------------------------------------------------------- object -> value

/// Initialize `dst` (of type `ty`) from an object for the types handled in this module.
pub fn object_to_value(obj: u64, dst: u64, ty: u64) -> Option<bool> {
    if let Some((p, boxed)) = unbox(obj) {
        if boxed == ty {
            metadata::vwt_init_with_copy(ty, dst, p);
            return Some(true);
        }
    }
    let class = objc::object_get_class(obj);
    if ty == metadata::any_metadata() {
        wr64(dst, heap::swift_unknownObjectRetain(obj));
        wr64(dst + 24, interop::swift_getObjectType(obj));
        return Some(true);
    }
    if ty == stdlib::md_any_hashable() {
        // strings take their Swift form, so they equal and hash like `String` keys
        if interop::is_subclass_of(class, objc::class_by_name("NSString")) {
            let (w0, w1) = stdlib::rust_to_string(&overlays::nsstring_to_rust(obj));
            let s = [w0, w1];
            stdlib::any_hashable_init(dst, s.as_ptr() as u64, stdlib::md_string(), stdlib::string_hashable_wt(), true);
            return Some(true);
        }
        let dynamic = interop::swift_getObjectType(obj);
        let wt = hashable(dynamic);
        if wt == 0 {
            return Some(false);
        }
        stdlib::any_hashable_init(dst, &obj as *const u64 as u64, dynamic, wt, false);
        return Some(true);
    }
    if let Some(w) = wrapper(ty) {
        if !interop::is_subclass_of(class, objc::class_by_name(w.class)) {
            return Some(false);
        }
        wr64(dst, if w.mutable { copy_object(obj) } else { interop::objc_retain(obj) });
        return Some(true);
    }
    if is_object_newtype(ty) {
        if !interop::is_subclass_of(class, objc::class_by_name("NSString")) {
            return Some(false);
        }
        wr64(dst, interop::objc_retain(obj));
        return Some(true);
    }
    None
}

// ---------------------------------------------------------------- __SwiftValue

// { isa, refcount area, type metadata, value storage }
const BOX_TYPE: u64 = 16;
const BOX_VALUE: u64 = 24;

unsafe extern "C" fn box_dealloc(this: u64, _: u64) {
    let (ty, p) = (rd64(this + BOX_TYPE), rd64(this + BOX_VALUE));
    if p != 0 {
        metadata::vwt_destroy(ty, p);
        heap::swift_slowDealloc(p, metadata::size_of(ty), metadata::align_mask_of(ty));
    }
    objc::call_super_dealloc(this, box_dealloc as *const ());
}

fn hashable(ty: u64) -> u64 {
    conformance::swift_conformsToProtocol2(ty, stdlib::proto_hashable())
}

unsafe extern "C" fn box_equal(this: u64, _: u64, other: u64) -> u64 {
    if this == other {
        return 1;
    }
    let (Some((a, ty)), Some((b, other_ty))) = (unbox(this), unbox(other)) else { return 0 };
    let wt = if ty == other_ty { hashable(ty) } else { 0 };
    if wt == 0 {
        return 0;
    }
    // Hashable's first witness is its Equatable table; ==(lhs, rhs) takes both by address
    let eq = rd64(wt + 8);
    abi::call_self(rd64(eq + 8), ty, &[a, b, ty, eq]).0 & 1
}

unsafe extern "C" fn box_hash(this: u64, _: u64) -> u64 {
    match unbox(this) {
        Some((p, ty)) if hashable(ty) != 0 => stdlib::hash_swift_key(p, ty, hashable(ty), 0),
        _ => this >> 4,
    }
}

unsafe extern "C" fn box_description(this: u64, _: u64) -> u64 {
    let (p, ty) = unbox(this).unwrap_or((0, 0));
    let s = bridge::str_new(&stdlib::describe_value(p, ty), false) as u64;
    unsafe { objc::msg_send(s, "autorelease", &[]) }
}

unsafe extern "C" fn box_copy_with_zone(this: u64, _: u64, _zone: u64) -> u64 {
    interop::objc_retain(this)
}

fn box_class() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        let c = objc::define_class("__SwiftValue", objc::class_by_name("NSObject"), 24);
        objc::add_method(c, "dealloc", box_dealloc as *const () as u64, "v@:", false);
        objc::add_method(c, "copyWithZone:", box_copy_with_zone as *const () as u64, "@@:^{_NSZone=}", false);
        objc::add_method(c, "isEqual:", box_equal as *const () as u64, "B@:@", false);
        objc::add_method(c, "hash", box_hash as *const () as u64, "Q@:", false);
        objc::add_method(c, "description", box_description as *const () as u64, "@@:", false);
        c
    })
}

fn box_value(src: u64, ty: u64) -> u64 {
    let obj = unsafe { objc::msg_send(box_class(), "alloc", &[]) };
    let p = heap::swift_slowAlloc(metadata::size_of(ty), metadata::align_mask_of(ty));
    metadata::vwt_init_with_copy(ty, p, src);
    wr64(obj + BOX_TYPE, ty);
    wr64(obj + BOX_VALUE, p);
    obj
}

/// `(value address, type)` inside a `__SwiftValue`.
pub fn unbox(obj: u64) -> Option<(u64, u64)> {
    if obj == 0 || obj & heap::OBJC_TAG_BITS != 0 || objc::object_get_class(obj) != box_class() {
        return None;
    }
    Some((rd64(obj + BOX_VALUE), rd64(obj + BOX_TYPE)))
}

// _bridgeAnythingToObjectiveC<T>(_ x: T) -> AnyObject
extern "C" fn body_bridge_anything(f: &mut abi::Frame) {
    let o = bridge_any(f.arg(0), f.arg(1));
    f.ret1(o);
}
crate::swift_entry!(obuntu_bridge_anything, body_bridge_anything);

// _bridgeAnythingNonVerbatimToObjectiveC<T>(_ x: __owned T) -> AnyObject
extern "C" fn body_bridge_anything_owned(f: &mut abi::Frame) {
    let (src, ty) = (f.arg(0), f.arg(1));
    let o = bridge_any(src, ty);
    metadata::vwt_destroy(ty, src);
    f.ret1(o);
}
crate::swift_entry!(obuntu_bridge_anything_owned, body_bridge_anything_owned);

pub fn resolve(name: &str) -> Option<u64> {
    match name {
        "_$ss27_bridgeAnythingToObjectiveCyyXlxlF" => return Some(crate::entry_addr!(obuntu_bridge_anything)),
        "_$ss38_bridgeAnythingNonVerbatimToObjectiveCyyXlxnlF" => return Some(crate::entry_addr!(obuntu_bridge_anything_owned)),
        _ => {}
    }
    let rest = name.strip_prefix("_$s10Foundation")?;
    let (stem, what) = [("Ma", 0), ("Mn", 1), ("N", 2)].iter().find_map(|&(s, w)| rest.strip_suffix(s).map(|r| (r, w)))?;
    let i = WRAPPERS.iter().position(|w| stem == format!("{}{}V", w.name.len(), w.name))?;
    let accessors: [extern "C" fn(u64) -> metadata::MetadataResponse; 10] = [
        ma_wrapper::<0>, ma_wrapper::<1>, ma_wrapper::<2>, ma_wrapper::<3>, ma_wrapper::<4>,
        ma_wrapper::<5>, ma_wrapper::<6>, ma_wrapper::<7>, ma_wrapper::<8>, ma_wrapper::<9>,
    ];
    Some(match what {
        0 => accessors[i] as *const () as u64,
        1 => wrapper_types()[i].0,
        _ => wrapper_types()[i].1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_optional_and_metatype_elements() {
        super::super::ensure();
        // Optional<Int>.some(7) / .none
        let opt = stdlib::md_optional(stdlib::md_int());
        let some = [7u64, 0];
        let n = bridge_any(some.as_ptr() as u64, opt);
        assert_eq!(unsafe { objc::msg_send(n, "longLongValue", &[]) }, 7);
        let none = [0u64, 1];
        let z = bridge_any(none.as_ptr() as u64, opt);
        assert_eq!(objc::class_name_of_class(objc::object_get_class(z)), "NSNull");
        // Any holding an object bridges to that object
        let obj = unsafe { objc::msg_send(objc::class_by_name("NSObject"), "new", &[]) };
        let any = [obj, 0, 0, metadata::any_object_metadata()];
        assert_eq!(bridge_any(any.as_ptr() as u64, metadata::any_metadata()), obj);
        // AnyClass values are the class objects themselves
        let cls = objc::class_by_name("NSString");
        let mt = [metadata::objc_wrapper(cls)];
        let r = bridge_any(mt.as_ptr() as u64, metadata::metatype_metadata(mt[0]));
        assert_eq!(r, cls);
    }

    #[test]
    fn boxed_values_keep_type_and_value() {
        super::super::ensure();
        let ty = metadata::tuple_metadata(&[stdlib::md_int(), stdlib::md_bool()], 0);
        let v = [11u64, 1];
        let b = bridge_any(v.as_ptr() as u64, ty);
        let (p, t) = unbox(b).expect("boxed");
        assert_eq!((rd64(p), t), (11, ty));
        let mut out = [0u64; 2];
        assert_eq!(object_to_value(b, out.as_mut_ptr() as u64, ty), Some(true));
        assert_eq!(out[0], 11);
        assert_eq!(unsafe { objc::msg_send(b, "isEqual:", &[b]) } & 0xff, 1);
        interop::objc_release(b);
    }

    #[test]
    fn any_hashable_keys_round_trip() {
        super::super::ensure();
        let ah = stdlib::md_any_hashable();
        let (w0, w1) = stdlib::rust_to_string("release");
        let text = [w0, w1];
        let mut key = [0u64; 5];
        stdlib::any_hashable_init(key.as_mut_ptr() as u64, text.as_ptr() as u64, stdlib::md_string(), stdlib::string_hashable_wt(), false);
        let o = bridge_any(key.as_ptr() as u64, ah);
        assert_eq!(overlays::nsstring_to_rust(o), "release");
        let mut back = [0u64; 5];
        assert_eq!(object_to_value(o, back.as_mut_ptr() as u64, ah), Some(true));
        let (ty, p, _) = stdlib::any_hashable_project(back.as_ptr() as u64);
        assert_eq!((ty, stdlib::string_to_rust(rd64(p), rd64(p + 8)).as_str()), (stdlib::md_string(), "release"));
    }

    #[test]
    fn mutable_wrappers_copy_their_object() {
        super::super::ensure();
        let ty = wrapper_types()[0].1;
        let req = unsafe { objc::msg_send(objc::msg_send(objc::class_by_name("NSMutableURLRequest"), "alloc", &[]), "init", &[]) };
        let (a, mut b) = ([req], [0u64]);
        metadata::vwt_init_with_copy(ty, b.as_mut_ptr() as u64, a.as_ptr() as u64);
        assert_ne!(b[0], req);
        assert_ne!(b[0], 0);
        metadata::vwt_destroy(ty, b.as_ptr() as u64);
    }
}
