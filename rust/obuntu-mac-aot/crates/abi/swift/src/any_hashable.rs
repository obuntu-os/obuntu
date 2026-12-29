//! `AnyHashable`: a value of any `Hashable` type.
//!
//! It is one existential container: three words for the value (or its box), the value's
//! type and its `Hashable` table. Values that mean the same are equal whatever their types:
//! numbers by value, and `NSString`s and `NSNumber`s like the Swift values they bridge to.

use crate::container_eq;
use crate::gtype;
use crate::hasher::{compare_strings, SwiftHasher};
use crate::metadata::{self, MetadataResponse};
use crate::rt::*;
use crate::stdlib::{stdlib_types, SwiftString};
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::strings::nsstring_to_string;
use obuntu_abi_foundation::values::{nsnumber_to_val, NumberVal};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

const TYPE: u64 = 24;
const TABLE: u64 = 32;

struct Types {
    /// `any Hashable`, whose layout `AnyHashable` has.
    existential: u64,
    descriptor: u64,
    metadata: u64,
}
fn types() -> &'static Types {
    static T: OnceLock<Types> = OnceLock::new();
    T.get_or_init(|| {
        stdlib_types();
        let hashable = [known_protocol("SH") as *const c_void];
        // Class constraint 1: any type.
        let existential = metadata::swift_getExistentialTypeMetadata(1, std::ptr::null(), 1, hashable.as_ptr()) as u64;
        let descriptor = gtype::plain_descriptor(gtype::module_descriptor("Swift"), "AnyHashable", false);
        let md = crate::tuple_meta::host_struct_metadata(descriptor as *const c_void, &[], &[existential as usize]);
        metadata::register_mangled_type("s11AnyHashableV", md);
        Types { existential, descriptor, metadata: md as u64 }
    })
}
/// `AnyHashable`'s metadata.
pub fn any_hashable_type() -> u64 {
    types().metadata
}

/// Where the value of a container is, or will be: `(address, box to allocate)`.
fn payload(container: u64, ty: u64) -> u64 {
    if !metadata::metadata_is_non_inline(ty as *const c_void) {
        return container;
    }
    let mask = align_mask_of(ty) as u64;
    rd64(container) + (16 + mask & !mask)
}
/// The value in the `AnyHashable` at `p` and its type.
pub fn project(p: u64) -> (u64, u64) {
    let ty = rd64(p + TYPE);
    (payload(p, ty), ty)
}
/// Puts the value at `value` of type `ty`, taking it, into the `AnyHashable` at `out`.
pub fn wrap(out: u64, value: u64, ty: u64, hashable: u64) {
    if ty == any_hashable_type() {
        return init_take(ty, out, value);
    }
    if metadata::metadata_is_non_inline(ty as *const c_void) {
        let mask = align_mask_of(ty) as u64;
        let size = (16 + mask & !mask) as usize + size_of(ty);
        wr64(out, crate::heap::swift_allocObject(ty as *const c_void, size, (mask as usize).max(15)) as u64);
    }
    wr64(out + TYPE, ty);
    wr64(out + TABLE, hashable);
    init_take(ty, payload(out, ty), value);
}

/// What a value is compared and hashed as when its type does not matter.
#[derive(PartialEq, Debug)]
enum Canonical {
    /// Any integer, and any floating-point number equal to one.
    Integer(i128),
    /// Bits of a floating-point number that is not an integer.
    Fraction(u64),
    Bool(bool),
    String(String),
}
fn canonical_number(v: f64) -> Canonical {
    // Whole numbers a 64-bit integer holds; the bounds are exact.
    if v.fract() == 0.0 && (-9_223_372_036_854_775_808.0..18_446_744_073_709_551_616.0).contains(&v) {
        Canonical::Integer(v as i128)
    } else {
        Canonical::Fraction(v.to_bits())
    }
}
fn canonical(p: u64, ty: u64) -> Option<Canonical> {
    let st = stdlib_types();
    let is = |t: &crate::stdlib::StdlibTypeRecord| t.meta as u64 == ty;
    let other = |name: &str| metadata::lookup_known_mangled_type(name).is_some_and(|t| t as u64 == ty);
    let read = |size: usize| {
        let mut b = [0u8; 8];
        unsafe { std::ptr::copy_nonoverlapping(p as *const u8, b.as_mut_ptr(), size) };
        i64::from_le_bytes(b)
    };
    Some(match () {
        _ if is(&st.t_string) => {
            Canonical::String(SwiftString { count_and_flags: rd64(p), object: rd64(p + 8) }.to_utf8_string())
        }
        _ if is(&st.t_int) || is(&st.t_int64) => Canonical::Integer(read(8) as i128),
        _ if is(&st.t_uint) || is(&st.t_uint64) => Canonical::Integer(read(8) as u64 as i128),
        _ if is(&st.t_int32) => Canonical::Integer(read(4) as i32 as i128),
        _ if is(&st.t_uint32) => Canonical::Integer(read(4) as i128),
        _ if is(&st.t_int8) => Canonical::Integer(read(1) as i8 as i128),
        _ if is(&st.t_uint8) => Canonical::Integer(read(1) as i128),
        _ if is(&st.t_bool) => Canonical::Bool(rd8(p) & 1 != 0),
        _ if is(&st.t_double) || other("12CoreGraphics7CGFloatV") => canonical_number(f64::from_bits(rd64(p))),
        _ if is(&st.t_float) => canonical_number(f32::from_bits(rd32(p)) as f64),
        _ if other("s5Int16V") => Canonical::Integer(read(2) as i16 as i128),
        _ if other("s6UInt16V") => Canonical::Integer(read(2) as i128),
        _ if is_class(ty) => {
            let object = rd64(p) as *const c_void;
            if obuntu_abi_objc::runtime::object_getClass(object).is_null() {
                return None;
            }
            match nsnumber_to_val(object) {
                Some(NumberVal::Bool(b)) => Canonical::Bool(b),
                Some(NumberVal::Int(i)) => Canonical::Integer(i as i128),
                Some(NumberVal::UInt(u)) => Canonical::Integer(u as i128),
                Some(NumberVal::Double(d)) => canonical_number(d),
                None => Canonical::String(nsstring_to_string(object)?),
            }
        }
        _ => return None,
    })
}

fn equal(a: u64, b: u64) -> bool {
    let ((x, t), (y, u)) = (project(a), project(b));
    match (canonical(x, t), canonical(y, u)) {
        (Some(Canonical::String(x)), Some(Canonical::String(y))) => return compare_strings(&x, &y).is_eq(),
        (Some(x), Some(y)) => return x == y,
        (None, None) => {}
        _ => return false,
    }
    // Objects of different classes compare when they share the conformance.
    let (wt, other) = (rd64(a + TABLE), rd64(b + TABLE));
    let comparable = t == u || is_class(t) && is_class(u) && rd64(wt) == rd64(other);
    comparable && container_eq::equal(t, container_eq::equatable_of_hashable(wt), x, y)
}
fn hash(p: u64, hasher: u64) {
    let (value, ty) = project(p);
    let h = SwiftHasher::at(hasher);
    match canonical(value, ty) {
        Some(Canonical::Integer(i)) => h.u64(i as u64),
        Some(Canonical::Fraction(bits)) => h.u64(bits),
        Some(Canonical::Bool(b)) => h.u8(b as u8),
        Some(Canonical::String(s)) => h.string(&s),
        None => container_eq::hash_into(ty, rd64(p + TABLE), value, hasher),
    }
}
fn seeded(p: u64, seed: u64) -> u64 {
    let mut h = SwiftHasher::new(seed);
    let at = &raw mut h as u64;
    hash(p, at);
    SwiftHasher::at(at).finish()
}

/// Puts the object `object` (+1, taken) into the `AnyHashable` at `out`.
pub fn wrap_object(out: u64, object: u64) {
    let ty = crate::concurrency::swift_getObjectType(object as *const c_void) as u64;
    let holder = [object];
    wrap(out, holder.as_ptr() as u64, ty, crate::hash_table::hashable(ty));
}

extern "C" fn accessor(_request: usize) -> MetadataResponse {
    MetadataResponse { value: any_hashable_type() as *const c_void, state: 0 }
}
// init<H: Hashable>(_:): arg0 = &value (+1), arg1 = H, arg2 = its table
extern "C" fn body_init(f: &mut SwiftFrame) {
    wrap(f.indirect, f.arg(0), f.arg(1), f.arg(2));
}
crate::swift_entry!(obuntu_aot_any_hashable_init, body_init);
// _convertToAnyHashable<H: Hashable>(_:): the same with a borrowed value
extern "C" fn body_convert(f: &mut SwiftFrame) {
    let ty = f.arg(1);
    let copy = alloc(size_of(ty).max(1), align_mask_of(ty));
    init_copy(ty, copy, f.arg(0));
    wrap(f.indirect, copy, ty, f.arg(2));
    dealloc(copy);
}
crate::swift_entry!(obuntu_aot_any_hashable_convert, body_convert);
// ==: arg0/1 = &lhs, &rhs
extern "C" fn body_eq(f: &mut SwiftFrame) {
    f.ret1(equal(f.arg(0), f.arg(1)) as u64);
}
crate::swift_entry!(obuntu_aot_any_hashable_eq, body_eq);
// hash(into:): self = &value, arg0 = &hasher
extern "C" fn body_hash_into(f: &mut SwiftFrame) {
    hash(f.self_, f.arg(0));
}
crate::swift_entry!(obuntu_aot_any_hashable_hash_into, body_hash_into);
// hashValue: self = &value
extern "C" fn body_hash_value(f: &mut SwiftFrame) {
    f.ret1(seeded(f.self_, 0));
}
crate::swift_entry!(obuntu_aot_any_hashable_hash_value, body_hash_value);
// _rawHashValue(seed:): self = &value, arg0 = seed
extern "C" fn body_raw_hash(f: &mut SwiftFrame) {
    f.ret1(seeded(f.self_, f.arg(0)));
}
crate::swift_entry!(obuntu_aot_any_hashable_raw_hash, body_raw_hash);
// base: self = &value, an Any
extern "C" fn body_base(f: &mut SwiftFrame) {
    let any = f.indirect;
    // The container without its table is an Any; boxes are shared.
    let (_, ty) = project(f.self_);
    if metadata::metadata_is_non_inline(ty as *const c_void) {
        wr64(any, retain(rd64(f.self_)));
    } else {
        init_copy(ty, any, f.self_);
    }
    wr64(any + TYPE, ty);
}
crate::swift_entry!(obuntu_aot_any_hashable_base, body_base);
// description: self = &value
extern "C" fn body_description(f: &mut SwiftFrame) {
    let (value, ty) = project(f.self_);
    let s = SwiftString::from_bytes(crate::protocols::describe_value(value, ty, false).as_bytes());
    f.ret2(s.count_and_flags, s.object);
}
crate::swift_entry!(obuntu_aot_any_hashable_description, body_description);
// _bridgeToObjectiveC(): self = &value
extern "C" fn body_to_objc(f: &mut SwiftFrame) {
    let (value, ty) = project(f.self_);
    f.ret1(crate::bridge_values::bridge_value_at(value as *const c_void, ty as *const c_void) as u64);
}
crate::swift_entry!(obuntu_aot_any_hashable_to_objc, body_to_objc);
// static _unconditionallyBridgeFromObjectiveC(_:): arg0 = NSObject?
extern "C" fn body_from_objc(f: &mut SwiftFrame) {
    if f.arg(0) == 0 {
        fatal("nil cannot become an AnyHashable");
    }
    wrap_object(f.indirect, retain(f.arg(0)));
}
crate::swift_entry!(obuntu_aot_any_hashable_from_objc, body_from_objc);

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    use crate::swift_entry_addr as addr;
    let t = types();
    let (eq, hash) = (known_protocol("SQ"), known_protocol("SH"));
    crate::conformance::define(t.descriptor, eq, None, |_| vec![(1, addr!(obuntu_aot_any_hashable_eq) as u64)]);
    crate::conformance::define(t.descriptor, hash, None, |ty| {
        vec![
            (1, conforms(ty, known_protocol("SQ"))),
            (2, addr!(obuntu_aot_any_hashable_hash_value) as u64),
            (3, addr!(obuntu_aot_any_hashable_hash_into) as u64),
            (4, addr!(obuntu_aot_any_hashable_raw_hash) as u64),
        ]
    });
    debug_assert_eq!(size_of(t.metadata), size_of(t.existential));
    syms.extend([
        ("_$ss11AnyHashableVMa", accessor as *const () as usize),
        ("_$ss11AnyHashableVMn", t.descriptor as usize),
        ("_$ss11AnyHashableVN", t.metadata as usize),
        ("_$ss11AnyHashableVSQsWP", conforms(t.metadata, eq) as usize),
        ("_$ss11AnyHashableVSHsWP", conforms(t.metadata, hash) as usize),
        ("_$ss11AnyHashableVyABxcSHRzlufC", addr!(obuntu_aot_any_hashable_init)),
        ("_$ss21_convertToAnyHashableys0cD0VxSHRzlF", addr!(obuntu_aot_any_hashable_convert)),
        ("_$ss11AnyHashableV2eeoiySbAB_ABtFZ", addr!(obuntu_aot_any_hashable_eq)),
        ("_$ss11AnyHashableV4hash4intoys6HasherVz_tF", addr!(obuntu_aot_any_hashable_hash_into)),
        ("_$ss11AnyHashableV9hashValueSivg", addr!(obuntu_aot_any_hashable_hash_value)),
        ("_$ss11AnyHashableV13_rawHashValue4seedS2i_tF", addr!(obuntu_aot_any_hashable_raw_hash)),
        ("_$ss11AnyHashableV4baseypvg", addr!(obuntu_aot_any_hashable_base)),
        ("_$ss11AnyHashableV11descriptionSSvg", addr!(obuntu_aot_any_hashable_description)),
        ("_$ss11AnyHashableV10FoundationE19_bridgeToObjectiveCSo8NSObjectCyF", addr!(obuntu_aot_any_hashable_to_objc)),
        (
            "_$ss11AnyHashableV10FoundationE36_unconditionallyBridgeFromObjectiveCyABSo8NSObjectCSgFZ",
            addr!(obuntu_aot_any_hashable_from_objc),
        ),
    ]);
}
