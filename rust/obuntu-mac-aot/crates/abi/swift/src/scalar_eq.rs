//! `Equatable`, `Hashable` and `Comparable` of the types that are not containers: numbers,
//! strings, pointers and the small structs of Foundation and Core Graphics.
//!
//! Each hashes exactly the pieces the standard library's own definition does, because
//! compiled code has those definitions inlined and must find what this code stored.

use crate::conformance::{self, Witnesses};
use crate::hasher::{compare_strings, SwiftHasher};
use crate::rt::*;
use crate::stdlib::SwiftString;
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::strings::nsstring_to_string;
use obuntu_abi_objc::runtime::objc_msgSend;
use obuntu_abi_objc::selector::intern_sel;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{OnceLock, RwLock};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Scalar {
    /// An integer of so many bytes.
    Signed(u8),
    Unsigned(u8),
    Half,
    Float,
    Double,
    /// `Double`s in a row (points, sizes, rectangles).
    Doubles(u8),
    Bool,
    /// A `String`, or a struct around just one.
    String,
    /// `String.Index`: the position is above 14 bits of cached facts about it.
    StringIndex,
    /// Seconds and attoseconds in one 128-bit integer, low word first.
    Duration,
    /// Two words, hashed one after the other.
    Words2,
    /// Sixteen bytes.
    Bytes16,
    Data,
    /// An object that these messages describe: strings, or integers when followed by `#`.
    Described(&'static [&'static str]),
    /// `DispatchTimeInterval`: a count and, in the next byte, its unit or that it never ends.
    Interval,
    /// No values.
    Never,
}
use Scalar::*;

const EQUATABLE: u8 = 1;
const HASHABLE: u8 = 3;
const ALL: u8 = 7;

/// `(mangled type, what it is, its conformances)`. The conformances of types outside the
/// standard library have the module of the type in their symbols, given last.
const TYPES: &[(&str, Scalar, u8, &str)] = &[
    ("Si", Signed(8), ALL, "s"),
    ("Su", Unsigned(8), ALL, "s"),
    ("s4Int8V", Signed(1), ALL, "s"),
    ("s5Int16V", Signed(2), ALL, "s"),
    ("s5Int32V", Signed(4), ALL, "s"),
    ("s5Int64V", Signed(8), ALL, "s"),
    ("s5UInt8V", Unsigned(1), ALL, "s"),
    ("s6UInt16V", Unsigned(2), ALL, "s"),
    ("s6UInt32V", Unsigned(4), ALL, "s"),
    ("s6UInt64V", Unsigned(8), ALL, "s"),
    ("s7Float16V", Half, ALL, "s"),
    ("Sf", Float, ALL, "s"),
    ("Sd", Double, ALL, "s"),
    ("12CoreGraphics7CGFloatV", Double, ALL, "AA"),
    ("Sb", Bool, HASHABLE, "s"),
    ("SS", String, ALL, "s"),
    ("SJ", String, ALL, "s"),
    ("s7UnicodeO6ScalarV", Unsigned(4), ALL, "s"),
    ("SS5IndexV", StringIndex, ALL, "s"),
    ("SO", Unsigned(8), ALL, "s"),
    ("s13OpaquePointerV", Unsigned(8), HASHABLE, "s"),
    ("SV", Unsigned(8), ALL, "s"),
    ("Sv", Unsigned(8), ALL, "s"),
    ("s8DurationV", Duration, ALL, "s"),
    ("s15ContinuousClockV7InstantV", Duration, ALL, "s"),
    ("s15SuspendingClockV7InstantV", Duration, ALL, "s"),
    ("s17CodingUserInfoKeyV", String, HASHABLE, "s"),
    ("s5NeverO", Never, ALL, "s"),
    ("10Foundation4DateV", Double, ALL, "AA"),
    ("10Foundation4UUIDV", Bytes16, HASHABLE, "AA"),
    ("10Foundation4DataV", Data, HASHABLE, "AA"),
    ("10Foundation3URLV", URL, HASHABLE, "AA"),
    ("10Foundation6LocaleV", LOCALE, HASHABLE, "AA"),
    ("10Foundation8TimeZoneV", TIME_ZONE, HASHABLE, "AA"),
    ("10Foundation8CalendarV", CALENDAR, HASHABLE, "AA"),
    ("SS10FoundationE8EncodingV", Unsigned(8), HASHABLE, "AA"),
    ("7Network6NWPathV6StatusO", Unsigned(1), HASHABLE, "AA"),
    ("10Foundation6LocaleV6RegionV", TEXT, HASHABLE, "AA"),
    ("10Foundation6LocaleV12LanguageCodeV", TEXT, HASHABLE, "AA"),
    (crate::uttype_overlay::TYPE, Described(&["identifier"]), HASHABLE, "AA"),
    (crate::uttype_overlay::TAG_CLASS, String, HASHABLE, "AA"),
    ("8Dispatch0A12TimeIntervalO", Interval, EQUATABLE, "AA"),
];
const TEXT: Scalar = Described(&["self"]);
const URL: Scalar = Described(&["absoluteString"]);
const LOCALE: Scalar = Described(&["localeIdentifier"]);
const TIME_ZONE: Scalar = Described(&["name"]);
const CALENDAR: Scalar = Described(&["calendarIdentifier", "timeZone.name", "firstWeekday#"]);

/// C structs: `(name, mangled type, what it is, conformances, module they are in)`.
const C_TYPES: &[(&str, &str, Scalar, u8, &str)] = &[
    ("CGPoint", "So7CGPointV", Doubles(2), EQUATABLE, "12CoreGraphics"),
    ("CGSize", "So6CGSizeV", Doubles(2), EQUATABLE, "12CoreGraphics"),
    ("CGRect", "So6CGRectV", Doubles(4), EQUATABLE, "12CoreGraphics"),
    ("_NSRange", "So8_NSRangeV", Words2, HASHABLE, "10Foundation"),
];

/// Typed pointers, which every instance of the generic type is: `(mangled, bound symbol)`.
const POINTERS: [(&str, &str); 2] = [("SP", "SPyxG"), ("Sp", "SpyxG")];

/// What each type is, by descriptor.
fn scalars() -> &'static RwLock<HashMap<u64, Scalar>> {
    static S: OnceLock<RwLock<HashMap<u64, Scalar>>> = OnceLock::new();
    S.get_or_init(Default::default)
}
fn scalar_of(ty: u64) -> Scalar {
    let descriptor = descriptor_of(ty);
    if let Some(&s) = scalars().read().unwrap().get(&descriptor) {
        return s;
    }
    let name = conformance::c_type_name(descriptor);
    match C_TYPES.iter().find(|t| Some(t.0) == name.as_deref()) {
        Some(t) => {
            scalars().write().unwrap().insert(descriptor, t.2);
            t.2
        }
        None => fatal(&format!("{} is not a type this witness is for", type_name(ty))),
    }
}

fn rd16(p: u64) -> u16 {
    unsafe { *(p as *const u16) }
}
fn string_at(p: u64) -> SwiftString {
    SwiftString { count_and_flags: rd64(p), object: rd64(p + 8) }
}
fn signed(p: u64, size: u8) -> i64 {
    match size {
        1 => rd8(p) as i8 as i64,
        2 => rd16(p) as i16 as i64,
        4 => rd32(p) as i32 as i64,
        _ => rd64(p) as i64,
    }
}
fn double(p: u64) -> f64 {
    f64::from_bits(rd64(p))
}
fn half(p: u64) -> f32 {
    let bits = rd16(p) as u32;
    let (sign, exponent, fraction) = (bits >> 15 << 31, bits >> 10 & 0x1f, bits & 0x3ff);
    match exponent {
        0 => f32::from_bits(sign | 0x3380_0000) * fraction as f32,
        31 => f32::from_bits(sign | 0x7f80_0000 | fraction << 13),
        _ => f32::from_bits(sign | (exponent + 112) << 23 | fraction << 13),
    }
}

/// What the messages say about the object at `p`; an empty text for no object.
fn description(p: u64, messages: &[&str]) -> Vec<std::string::String> {
    let ask = |object: u64, message: &str| match object {
        0 => 0,
        o => objc_msgSend(o as *mut c_void, intern_sel(message), 0, 0, 0, 0) as u64,
    };
    let describe = |path: &&str| match path.strip_suffix('#') {
        Some(message) => ask(rd64(p), message).to_string(),
        None => nsstring_to_string(path.split('.').fold(rd64(p), ask) as *const c_void).unwrap_or_default(),
    };
    messages.iter().map(describe).collect()
}
/// Nanoseconds of the `DispatchTimeInterval` at `p`, or none for `.never`.
fn nanoseconds(p: u64) -> Option<i64> {
    let unit = [1_000_000_000, 1_000_000, 1000, 1].get(rd8(p + 8) as usize)?;
    Some((rd64(p) as i64).saturating_mul(*unit))
}

/// The order of the values at `a` and `b`; none when they are unordered or only comparable
/// for equality and differ.
fn compare(s: Scalar, a: u64, b: u64) -> Option<Ordering> {
    let same = |equal: bool| equal.then_some(Ordering::Equal);
    match s {
        Signed(n) => signed(a, n).partial_cmp(&signed(b, n)),
        Unsigned(n) => {
            let mask = u64::MAX >> (64 - 8 * n as u32);
            (signed(a, n) as u64 & mask).partial_cmp(&(signed(b, n) as u64 & mask))
        }
        Half => half(a).partial_cmp(&half(b)),
        Float => f32::from_bits(rd32(a)).partial_cmp(&f32::from_bits(rd32(b))),
        Double => double(a).partial_cmp(&double(b)),
        Doubles(n) => same((0..n as u64).all(|i| double(a + 8 * i) == double(b + 8 * i))),
        Bool => same(rd8(a) & 1 == rd8(b) & 1),
        String => {
            let (a, b) = (string_at(a), string_at(b));
            if (a.count_and_flags, a.object) == (b.count_and_flags, b.object) {
                return Some(Ordering::Equal);
            }
            Some(compare_strings(&a.to_utf8_string(), &b.to_utf8_string()))
        }
        StringIndex => (rd64(a) >> 14).partial_cmp(&(rd64(b) >> 14)),
        Duration => (rd64(a + 8) as i64, rd64(a)).partial_cmp(&(rd64(b + 8) as i64, rd64(b))),
        Words2 | Bytes16 => same(rd64(a) == rd64(b) && rd64(a + 8) == rd64(b + 8)),
        Data => same(crate::data_overlay::bytes_at(a) == crate::data_overlay::bytes_at(b)),
        Described(by) => same(rd64(a) == rd64(b) || description(a, by) == description(b, by)),
        Interval => same(nanoseconds(a) == nanoseconds(b)),
        Never => fatal("a value of type Never"),
    }
}

/// `hash(into:)` of the value at `p`.
fn hash(s: Scalar, h: &mut SwiftHasher, p: u64) {
    // 0.0 and -0.0 are equal.
    let zero_sign = |v: f64| if v == 0.0 { 0 } else { v.to_bits() };
    match s {
        Signed(1) | Unsigned(1) => h.u8(rd8(p)),
        Signed(2) | Unsigned(2) => h.u16(rd16(p)),
        Signed(4) | Unsigned(4) => h.u32(rd32(p)),
        Signed(_) | Unsigned(_) => h.u64(rd64(p)),
        Half => h.u16(if rd16(p) & 0x7fff == 0 { 0 } else { rd16(p) }),
        Float => h.u32(if rd32(p) & 0x7fff_ffff == 0 { 0 } else { rd32(p) }),
        Double => h.u64(zero_sign(double(p))),
        Doubles(n) => (0..n as u64).for_each(|i| h.u64(zero_sign(double(p + 8 * i)))),
        Bool => h.u8(rd8(p) & 1),
        String => h.string(&string_at(p).to_utf8_string()),
        StringIndex => h.u64(rd64(p) >> 14),
        Duration | Words2 => {
            h.u64(rd64(p));
            h.u64(rd64(p + 8));
        }
        Bytes16 => h.bytes(unsafe { &*(p as *const [u8; 16]) }),
        Data => hash_data(h, &crate::data_overlay::bytes_at(p)),
        Described(by) => description(p, by).iter().for_each(|d| h.string(d)),
        Interval => h.u64(nanoseconds(p).unwrap_or(i64::MAX) as u64),
        Never => fatal("a value of type Never"),
    }
}
/// `Data` hashes its count and its first 80 bytes.
fn hash_data(h: &mut SwiftHasher, bytes: &[u8]) {
    h.u64(bytes.len() as u64);
    h.bytes(&bytes[..bytes.len().min(80)]);
}
fn seeded(s: Scalar, p: u64, seed: u64) -> u64 {
    let mut h = SwiftHasher::new(seed);
    hash(s, &mut h, p);
    h.finish()
}

// --- Witnesses: values by address, `Self` and the table after the arguments ---

// ==: arg0/1 = &lhs, &rhs, arg2 = Self
extern "C" fn body_eq(f: &mut SwiftFrame) {
    f.ret1((compare(scalar_of(f.arg(2)), f.arg(0), f.arg(1)) == Some(Ordering::Equal)) as u64);
}
crate::swift_entry!(obuntu_aot_scalar_eq, body_eq);
const LT: u8 = 0;
const LE: u8 = 1;
const GE: u8 = 2;
const GT: u8 = 3;
// <, <=, >=, >
extern "C" fn body_order<const OP: u8>(f: &mut SwiftFrame) {
    let r = compare(scalar_of(f.arg(2)), f.arg(0), f.arg(1)).is_some_and(|o| match OP {
        LT => o.is_lt(),
        LE => o.is_le(),
        GE => o.is_ge(),
        _ => o.is_gt(),
    });
    f.ret1(r as u64);
}
crate::swift_entry!(obuntu_aot_scalar_lt, body_order::<LT>);
crate::swift_entry!(obuntu_aot_scalar_le, body_order::<LE>);
crate::swift_entry!(obuntu_aot_scalar_ge, body_order::<GE>);
crate::swift_entry!(obuntu_aot_scalar_gt, body_order::<GT>);
// hashValue: self = &value, arg0 = Self
extern "C" fn body_hash_value(f: &mut SwiftFrame) {
    f.ret1(seeded(scalar_of(f.arg(0)), f.self_, 0));
}
crate::swift_entry!(obuntu_aot_scalar_hash_value, body_hash_value);
// hash(into:): self = &value, arg0 = &hasher, arg1 = Self
extern "C" fn body_hash_into(f: &mut SwiftFrame) {
    hash(scalar_of(f.arg(1)), SwiftHasher::at(f.arg(0)), f.self_);
}
crate::swift_entry!(obuntu_aot_scalar_hash_into, body_hash_into);
// _rawHashValue(seed:): self = &value, arg0 = seed, arg1 = Self
extern "C" fn body_raw_hash(f: &mut SwiftFrame) {
    f.ret1(seeded(scalar_of(f.arg(1)), f.self_, f.arg(0)));
}
crate::swift_entry!(obuntu_aot_scalar_raw_hash, body_raw_hash);

// --- The methods themselves: `self` is by value, after the arguments ---

/// The kinds with methods apps call directly.
const DIRECT: [Scalar; 6] = [Unsigned(8), Bool, String, Data, Double, Float];

/// Puts `self`, a `DIRECT[K]` starting at integer argument `at`, in memory.
fn direct<const K: usize>(f: &SwiftFrame, at: usize) -> [u64; 2] {
    match DIRECT[K] {
        Double | Float => [f.xmm[0], 0],
        String | Data => [f.arg(at), f.arg(at + 1)],
        _ => [f.arg(at), 0],
    }
}
extern "C" fn body_direct_hash_into<const K: usize>(f: &mut SwiftFrame) {
    let v = direct::<K>(f, 1);
    hash(DIRECT[K], SwiftHasher::at(f.arg(0)), v.as_ptr() as u64);
}
crate::swift_entry!(obuntu_aot_scalar_word_hash_into, body_direct_hash_into::<0>);
crate::swift_entry!(obuntu_aot_scalar_bool_hash_into, body_direct_hash_into::<1>);
crate::swift_entry!(obuntu_aot_scalar_string_hash_into, body_direct_hash_into::<2>);
crate::swift_entry!(obuntu_aot_scalar_data_hash_into, body_direct_hash_into::<3>);
crate::swift_entry!(obuntu_aot_scalar_double_hash_into, body_direct_hash_into::<4>);
crate::swift_entry!(obuntu_aot_scalar_float_hash_into, body_direct_hash_into::<5>);
extern "C" fn body_direct_hash_value<const K: usize>(f: &mut SwiftFrame) {
    let v = direct::<K>(f, 0);
    f.ret1(seeded(DIRECT[K], v.as_ptr() as u64, 0));
}
crate::swift_entry!(obuntu_aot_scalar_word_hash, body_direct_hash_value::<0>);
crate::swift_entry!(obuntu_aot_scalar_bool_hash, body_direct_hash_value::<1>);
crate::swift_entry!(obuntu_aot_scalar_string_hash, body_direct_hash_value::<2>);
crate::swift_entry!(obuntu_aot_scalar_data_hash, body_direct_hash_value::<3>);
crate::swift_entry!(obuntu_aot_scalar_double_hash, body_direct_hash_value::<4>);
crate::swift_entry!(obuntu_aot_scalar_float_hash, body_direct_hash_value::<5>);
// Duration.==: both by value, two words each
extern "C" fn body_duration_eq(f: &mut SwiftFrame) {
    f.ret1(((f.arg(0), f.arg(1)) == (f.arg(2), f.arg(3))) as u64);
}
crate::swift_entry!(obuntu_aot_scalar_duration_eq, body_duration_eq);
// Duration.hash(into:): arg0 = &hasher, arg1/2 = self
extern "C" fn body_duration_hash_into(f: &mut SwiftFrame) {
    let v = [f.arg(1), f.arg(2)];
    hash(Duration, SwiftHasher::at(f.arg(0)), v.as_ptr() as u64);
}
crate::swift_entry!(obuntu_aot_scalar_duration_hash_into, body_duration_hash_into);

/// Foundation's own structs are resilient, so their methods take them by address.
const BY_ADDRESS: [Scalar; 4] = [URL, LOCALE, TIME_ZONE, CALENDAR];
// ==: arg0/1 = &lhs, &rhs
extern "C" fn body_address_eq<const K: usize>(f: &mut SwiftFrame) {
    f.ret1(compare(BY_ADDRESS[K], f.arg(0), f.arg(1)).is_some() as u64);
}
crate::swift_entry!(obuntu_aot_scalar_url_eq, body_address_eq::<0>);
crate::swift_entry!(obuntu_aot_scalar_locale_eq, body_address_eq::<1>);
crate::swift_entry!(obuntu_aot_scalar_time_zone_eq, body_address_eq::<2>);
crate::swift_entry!(obuntu_aot_scalar_calendar_eq, body_address_eq::<3>);
// hash(into:): self = &value, arg0 = &hasher
extern "C" fn body_address_hash_into<const K: usize>(f: &mut SwiftFrame) {
    hash(BY_ADDRESS[K], SwiftHasher::at(f.arg(0)), f.self_);
}
crate::swift_entry!(obuntu_aot_scalar_url_hash_into, body_address_hash_into::<0>);
crate::swift_entry!(obuntu_aot_scalar_locale_hash_into, body_address_hash_into::<1>);
crate::swift_entry!(obuntu_aot_scalar_time_zone_hash_into, body_address_hash_into::<2>);
crate::swift_entry!(obuntu_aot_scalar_calendar_hash_into, body_address_hash_into::<3>);

// --- Conformances ---

fn equatable_witnesses(_: u64) -> Vec<(usize, u64)> {
    vec![(1, crate::swift_entry_addr!(obuntu_aot_scalar_eq) as u64)]
}
fn hashable_witnesses(ty: u64) -> Vec<(usize, u64)> {
    vec![
        (1, conforms(ty, known_protocol("SQ"))),
        (2, crate::swift_entry_addr!(obuntu_aot_scalar_hash_value) as u64),
        (3, crate::swift_entry_addr!(obuntu_aot_scalar_hash_into) as u64),
        (4, crate::swift_entry_addr!(obuntu_aot_scalar_raw_hash) as u64),
    ]
}
fn comparable_witnesses(ty: u64) -> Vec<(usize, u64)> {
    vec![
        (1, conforms(ty, known_protocol("SQ"))),
        (2, crate::swift_entry_addr!(obuntu_aot_scalar_lt) as u64),
        (3, crate::swift_entry_addr!(obuntu_aot_scalar_le) as u64),
        (4, crate::swift_entry_addr!(obuntu_aot_scalar_ge) as u64),
        (5, crate::swift_entry_addr!(obuntu_aot_scalar_gt) as u64),
    ]
}
/// `(protocol, bit in a type's conformances, witnesses)`.
const PROTOCOLS: [(&str, u8, Witnesses); 3] =
    [("SQ", 1, equatable_witnesses), ("SH", 2, hashable_witnesses), ("SL", 4, comparable_witnesses)];

/// Defines the conformances and returns their symbols.
fn conformances() -> Vec<(&'static str, usize)> {
    let mut out = Vec::new();
    let leak = |s: std::string::String| &*Box::leak(s.into_boxed_str());
    for &(name, scalar, which, module) in TYPES {
        let Some(ty) = crate::metadata::lookup_known_mangled_type(name).map(|t| t as u64) else { continue };
        let descriptor = descriptor_of(ty);
        scalars().write().unwrap().insert(descriptor, scalar);
        for (proto, bit, witnesses) in PROTOCOLS {
            if which & bit != 0 {
                let d = conformance::define(descriptor, known_protocol(proto), None, witnesses);
                out.push((leak(format!("_$s{name}{proto}{module}Mc")), d as usize));
            }
        }
        for (proto, bit, _) in PROTOCOLS {
            if which & bit != 0 {
                out.push((leak(format!("_$s{name}{proto}{module}WP")), conforms(ty, known_protocol(proto)) as usize));
            }
        }
    }
    for &(name, mangled, _, which, module) in C_TYPES {
        let retro = match module {
            "12CoreGraphics" => Some("CoreGraphics"),
            "10Foundation" => Some("Foundation"),
            _ => None,
        };
        for (proto, bit, witnesses) in PROTOCOLS {
            if which & bit != 0 {
                let d = conformance::define_for_c_type_in(name, known_protocol(proto), retro, witnesses);
                out.push((leak(format!("_$s{mangled}{proto}{module}Mc")), d as usize));
            }
        }
    }
    for (name, bound) in POINTERS {
        let Some(descriptor) = crate::metadata::lookup_known_mangled_type(name).map(|t| descriptor_of(t as u64)) else { continue };
        scalars().write().unwrap().insert(descriptor, Unsigned(8));
        for (proto, _, witnesses) in PROTOCOLS {
            let d = conformance::define(descriptor, known_protocol(proto), None, witnesses);
            out.push((leak(format!("_$s{bound}{proto}sMc")), d as usize));
        }
    }
    out
}

/// Registers the conformances (once the types are) and the methods.
pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    use crate::swift_entry_addr as addr;
    static C: OnceLock<Vec<(&'static str, usize)>> = OnceLock::new();
    syms.extend(C.get_or_init(conformances).iter().copied());
    let word = (addr!(obuntu_aot_scalar_word_hash_into), addr!(obuntu_aot_scalar_word_hash));
    let string = (addr!(obuntu_aot_scalar_string_hash_into), addr!(obuntu_aot_scalar_string_hash));
    syms.extend([
        ("_$sSi4hash4intoys6HasherVz_tF", word.0),
        ("_$sSi9hashValueSivg", word.1),
        ("_$sSu4hash4intoys6HasherVz_tF", word.0),
        ("_$sSu9hashValueSivg", word.1),
        ("_$sSO4hash4intoys6HasherVz_tF", word.0),
        ("_$sSO9hashValueSivg", word.1),
        ("_$sSv4hash4intoys6HasherVz_tF", word.0),
        ("_$sSv9hashValueSivg", word.1),
        ("_$sSV4hash4intoys6HasherVz_tF", word.0),
        ("_$sSV9hashValueSivg", word.1),
        ("_$sSb4hash4intoys6HasherVz_tF", addr!(obuntu_aot_scalar_bool_hash_into)),
        ("_$sSb9hashValueSivg", addr!(obuntu_aot_scalar_bool_hash)),
        ("_$sSS4hash4intoys6HasherVz_tF", string.0),
        ("_$sSS9hashValueSivg", string.1),
        ("_$sSJ4hash4intoys6HasherVz_tF", string.0),
        ("_$sSJ9hashValueSivg", string.1),
        ("_$sSd4hash4intoys6HasherVz_tF", addr!(obuntu_aot_scalar_double_hash_into)),
        ("_$sSd9hashValueSivg", addr!(obuntu_aot_scalar_double_hash)),
        ("_$sSf4hash4intoys6HasherVz_tF", addr!(obuntu_aot_scalar_float_hash_into)),
        ("_$sSf9hashValueSivg", addr!(obuntu_aot_scalar_float_hash)),
        ("_$s10Foundation4DataV4hash4intoys6HasherVz_tF", addr!(obuntu_aot_scalar_data_hash_into)),
        ("_$s10Foundation4DataV9hashValueSivg", addr!(obuntu_aot_scalar_data_hash)),
        ("_$s10Foundation3URLV2eeoiySbAC_ACtFZ", addr!(obuntu_aot_scalar_url_eq)),
        ("_$s10Foundation3URLV4hash4intoys6HasherVz_tF", addr!(obuntu_aot_scalar_url_hash_into)),
        ("_$s10Foundation6LocaleV2eeoiySbAC_ACtFZ", addr!(obuntu_aot_scalar_locale_eq)),
        ("_$s10Foundation6LocaleV4hash4intoys6HasherVz_tF", addr!(obuntu_aot_scalar_locale_hash_into)),
        ("_$s10Foundation8TimeZoneV2eeoiySbAC_ACtFZ", addr!(obuntu_aot_scalar_time_zone_eq)),
        ("_$s10Foundation8TimeZoneV4hash4intoys6HasherVz_tF", addr!(obuntu_aot_scalar_time_zone_hash_into)),
        ("_$s10Foundation8CalendarV2eeoiySbAC_ACtFZ", addr!(obuntu_aot_scalar_calendar_eq)),
        ("_$s10Foundation8CalendarV4hash4intoys6HasherVz_tF", addr!(obuntu_aot_scalar_calendar_hash_into)),
        ("_$ss8DurationV2eeoiySbAB_ABtFZ", addr!(obuntu_aot_scalar_duration_eq)),
        ("_$ss8DurationV4hash4intoys6HasherVz_tF", addr!(obuntu_aot_scalar_duration_hash_into)),
    ]);
}
