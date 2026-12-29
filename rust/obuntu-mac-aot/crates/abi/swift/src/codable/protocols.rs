//! The coding protocols: `CodingKey`, `Encodable`, `Decodable`, `Encoder`, `Decoder` and the
//! containers' protocols, with their requirements, dispatch thunks and defaults.

use crate::metadata::{self, REQ_ASSOCIATED_CONFORMANCE, REQ_ASSOCIATED_TYPE, REQ_BASE_PROTOCOL, REQ_GETTER, REQ_INIT, REQ_INSTANCE, REQ_METHOD};
use crate::rt::*;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

/// The types containers have methods of their own for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Prim {
    Bool,
    String,
    Double,
    Float,
    /// An integer: its size in bytes and whether it has a sign.
    Int(u8, bool),
}

/// Every such type, by its number in the entry points: `(mangled, type)`.
pub const PRIMS: [(&str, Prim); 14] = [
    ("Sb", Prim::Bool),
    ("SS", Prim::String),
    ("Sd", Prim::Double),
    ("Sf", Prim::Float),
    ("Si", Prim::Int(8, true)),
    ("s4Int8V", Prim::Int(1, true)),
    ("s5Int16V", Prim::Int(2, true)),
    ("s5Int32V", Prim::Int(4, true)),
    ("s5Int64V", Prim::Int(8, true)),
    ("Su", Prim::Int(8, false)),
    ("s5UInt8V", Prim::Int(1, false)),
    ("s6UInt16V", Prim::Int(2, false)),
    ("s6UInt32V", Prim::Int(4, false)),
    ("s6UInt64V", Prim::Int(8, false)),
];
/// Types outside the standard library that documents write as single values.
pub const FOUNDATION: [&str; 5] = ["10Foundation4DateV", "10Foundation3URLV", "10Foundation4UUIDV", "10Foundation4DataV", "12CoreGraphics7CGFloatV"];
/// C structs written as arrays: their names, and as symbols have them.
pub const GEOMETRY: [(&str, &str); 4] = [("CGPoint", "So7CGPointV"), ("CGSize", "So6CGSizeV"), ("CGVector", "So8CGVectorV"), ("CGRect", "So6CGRectV")];

/// Whether `ty` is `Foundation.Decimal` / `NSDecimal` (either host-interned or app foreign metadata).
pub fn is_decimal(ty: u64) -> bool {
    if metadata::lookup_known_mangled_type("So9NSDecimala").is_some_and(|t| t as u64 == ty) {
        return true;
    }
    if kind(ty) != metadata::KIND_STRUCT {
        return false;
    }
    let desc = descriptor_of(ty);
    if matches!(
        crate::conformance::c_type_name(desc).as_deref(),
        Some("Decimal" | "NSDecimal")
    ) {
        return true;
    }
    matches!(crate::rt::type_name(ty).as_str(), "Decimal" | "NSDecimal")
}

/// How many pairs of doubles such a struct is: a rectangle is two, each an array of its own.
pub fn geometry(ty: u64) -> Option<u64> {
    if kind(ty) != metadata::KIND_STRUCT {
        return None;
    }
    let name = crate::conformance::c_type_name(descriptor_of(ty))?;
    GEOMETRY.iter().any(|(n, _)| *n == name).then(|| if name == "CGRect" { 2 } else { 1 })
}

/// Required too, but the standard library's own versions of these end the program.
const WIDE: [&str; 2] = ["s6Int128V", "s7UInt128V"];

pub fn prim_type(n: usize) -> u64 {
    known_type(PRIMS[n].0)
}

pub fn is_array_desc(d: u64) -> bool {
    let ext = crate::stdlib::external_stdlib().array_desc;
    d == crate::stdlib::stdlib_types().t_array.desc as u64
        || d == crate::array_ext::contiguous_array_desc() as u64
        || (ext != 0 && d == ext)
}
pub fn is_set_desc(d: u64) -> bool {
    let ext = crate::stdlib::external_stdlib().set_desc;
    d == crate::stdlib::stdlib_types().t_set.desc as u64 || (ext != 0 && d == ext)
}
pub fn is_dict_desc(d: u64) -> bool {
    let ext = crate::stdlib::external_stdlib().dict_desc;
    d == crate::stdlib::stdlib_types().t_dict.desc as u64 || (ext != 0 && d == ext)
}
pub fn is_string_meta(m: u64) -> bool {
    let ext = crate::stdlib::external_stdlib().string_meta;
    m == crate::stdlib::stdlib_types().t_string.meta as u64 || (ext != 0 && m == ext)
}
pub fn is_int_meta(m: u64) -> bool {
    let ext = crate::stdlib::external_stdlib().int_meta;
    m == crate::stdlib::stdlib_types().t_int.meta as u64 || (ext != 0 && m == ext)
}
pub fn string_meta() -> u64 {
    let ext = crate::stdlib::external_stdlib().string_meta;
    if ext != 0 { ext } else { crate::stdlib::stdlib_types().t_string.meta as u64 }
}

/// Whether mangling abbreviates a second mention of the type (`S2b`) or refers back to it.
fn is_short(t: &str) -> bool {
    t.starts_with('S')
}
/// `<label><T><T.Type>`: `back` is how the mangling refers back to a long name.
fn returning(label: &str, t: &str, back: &str, rest: &str) -> String {
    if is_short(t) { format!("{label}S2{}m{rest}", &t[1..]) } else { format!("{label}{t}{back}m{rest}") }
}
fn returning_optional(label: &str, t: &str, back: &str, rest: &str) -> String {
    if is_short(t) { format!("{label}{t}Sg{t}m{rest}") } else { format!("{label}{t}Sg{back}m{rest}") }
}

/// Names of the methods the containers have for each type, without the type they belong to.
pub fn decode_name(t: &str) -> String {
    returning("6decodey", t, "AE", "KF")
}
pub fn decode_if_present_name(t: &str) -> String {
    returning_optional("15decodeIfPresenty", t, "AE", "KF")
}
pub fn encode_name(t: &str) -> String {
    format!("6encodeyy{t}KF")
}
pub fn keyed_decode_name(t: &str, key: &str) -> String {
    returning("6decode_6forKey", t, "AF", key)
}
pub fn keyed_decode_if_present_name(t: &str, key: &str) -> String {
    returning_optional("15decodeIfPresent_6forKey", t, "AF", key)
}
pub fn keyed_encode_name(t: &str, key: &str) -> String {
    format!("6encode_6forKeyy{t}{key}")
}
pub fn keyed_encode_if_present_name(t: &str, key: &str) -> String {
    format!("15encodeIfPresent_6forKeyy{t}Sg{key}")
}

/// Integer argument words a value of the type takes.
pub fn words(p: Prim) -> usize {
    match p {
        Prim::String => 2,
        Prim::Double | Prim::Float => 0,
        _ => 1,
    }
}
/// The same for an optional one.
pub fn optional_words(p: Prim) -> usize {
    match p {
        Prim::String | Prim::Double | Prim::Int(8, _) => 2,
        _ => 1,
    }
}

struct Req {
    name: String,
    flags: u32,
    /// The argument word the witness table is in; unused for requirements without a thunk.
    table_at: usize,
}

const G: u32 = REQ_GETTER | REQ_INSTANCE;
const M: u32 = REQ_METHOD | REQ_INSTANCE;

fn r(name: &str, flags: u32, table_at: usize) -> Req {
    Req { name: name.to_owned(), flags, table_at }
}

/// A coding protocol: where each requirement is in its witness tables.
pub struct Proto {
    pub descriptor: u64,
    key: &'static str,
    prefix: &'static str,
    slots: HashMap<String, usize>,
    defaults: Vec<u64>,
}

impl Proto {
    /// Returns the active protocol descriptor (the canonical `libswiftCore.dylib`
    /// `*Mp` when adopted, otherwise the host fallback descriptor).
    pub fn current_descriptor(&self) -> u64 {
        metadata::lookup_known_protocol(self.key).map(|p| p as u64).unwrap_or(self.descriptor)
    }
    pub fn slot(&self, name: &str) -> usize {
        *self.slots.get(name).unwrap_or_else(|| fatal(&format!("{} has no requirement {name}", self.prefix)))
    }
    pub fn names(&self) -> impl Iterator<Item = (&str, usize)> {
        self.slots.iter().map(|(n, &s)| (n.as_str(), s))
    }
    /// The function that fulfils requirement `name` in witness table `table`.
    pub fn witness(&self, table: u64, name: &str) -> u64 {
        let slot = self.slot(name);
        let w = if table < 0x1000 { 0 } else { rd64(table + 8 * slot as u64) };
        match if w < 0x1000 { self.defaults[slot - 1] } else { w } {
            0 => fatal(&format!("a type does not implement {}{name}", self.prefix)),
            w => w,
        }
    }
}

type Symbols = Vec<(String, usize)>;
static SYMBOLS: Mutex<Symbols> = Mutex::new(Vec::new());

/// Entry points standing in for requirements a conformance leaves out, by requirement name.
type Defaults = fn(&str) -> usize;

fn define(name: &'static str, prefix: &'static str, key: &'static str, reqs: Vec<Req>, assoc: &[&str], default: Defaults) -> Proto {
    let list: Vec<(u32, usize)> = reqs.iter().map(|q| (q.flags, default(&q.name))).collect();
    let (proto, addrs) = metadata::alloc_protocol_with_requirements(name, &list, assoc);
    metadata::register_known_protocol(key, proto);
    let mut syms = SYMBOLS.lock().unwrap();
    // `SE` and `Se` have short names; the rest end in P.
    let base = prefix.strip_suffix('P').filter(|b| b.len() > 6).unwrap_or(prefix);
    syms.push((format!("{base}Mp"), proto as usize));
    syms.push((format!("{prefix}TL"), addrs[0] - 8));
    for (i, q) in reqs.iter().enumerate() {
        let kind = q.flags & 0xf;
        if q.name.starts_with("_$") {
            // Associated types, and conformances, are spelled in full.
            syms.push((q.name.clone(), addrs[i]));
            continue;
        }
        syms.push((format!("{prefix}{}Tq", q.name), addrs[i]));
        if kind != REQ_BASE_PROTOCOL {
            syms.push((format!("{prefix}{}Tj", q.name), crate::dispatch_thunks::thunk(q.table_at, i + 1)));
        }
    }
    Proto {
        descriptor: proto as u64,
        key,
        prefix,
        slots: reqs.iter().enumerate().map(|(i, q)| (q.name.clone(), i + 1)).collect(),
        defaults: list.iter().map(|&(_, d)| d as u64).collect(),
    }
}

fn no_defaults(_: &str) -> usize {
    0
}

macro_rules! once {
    ($name:ident, $body:expr) => {
        pub fn $name() -> &'static Proto {
            static P: OnceLock<Proto> = OnceLock::new();
            P.get_or_init(|| $body)
        }
    };
}

once!(coding_key, define("CodingKey", "_$ss9CodingKeyP", "s9CodingKeyP", vec![
    r("_$ss9CodingKeyPs28CustomDebugStringConvertibleTb", REQ_BASE_PROTOCOL, 0),
    r("_$ss9CodingKeyPs23CustomStringConvertibleTb", REQ_BASE_PROTOCOL, 0),
    r(KEY_STRING, G, 1),
    r(KEY_FROM_STRING, REQ_INIT, 3),
    r(KEY_INT, G, 1),
    r(KEY_FROM_INT, REQ_INIT, 2),
], &[], no_defaults));
pub const KEY_STRING: &str = "11stringValueSSvg";
pub const KEY_FROM_STRING: &str = "11stringValuexSgSS_tcfC";
pub const KEY_INT: &str = "8intValueSiSgvg";
pub const KEY_FROM_INT: &str = "8intValuexSgSi_tcfC";

once!(encodable, define("Encodable", "_$sSE", "SE", vec![r("6encode2toys7Encoder_p_tKF", M, 2)], &[], no_defaults));
once!(decodable, define("Decodable", "_$sSe", "Se", vec![r("4fromxs7Decoder_p_tKcfC", REQ_INIT, 2)], &[], no_defaults));

pub const CODING_PATH: &str = "10codingPathSays9CodingKey_pGvg";

once!(decoder, define("Decoder", "_$ss7DecoderP", "s7DecoderP", vec![
    r(CODING_PATH, G, 1),
    r("8userInfoSDys010CodingUserC3KeyVypGvg", G, 1),
    r("9container7keyedBys22KeyedDecodingContainerVyqd__Gqd__m_tKs9CodingKeyRd__lF", M, 4),
    r("16unkeyedContainers015UnkeyedDecodingC0_pyKF", M, 1),
    r("20singleValueContainers06Singlec8DecodingD0_pyKF", M, 1),
], &[], no_defaults));

once!(encoder, define("Encoder", "_$ss7EncoderP", "s7EncoderP", vec![
    r(CODING_PATH, G, 1),
    r("8userInfoSDys010CodingUserC3KeyVypGvg", G, 1),
    r("9container7keyedBys22KeyedEncodingContainerVyqd__Gqd__m_ts9CodingKeyRd__lF", M, 4),
    r("16unkeyedContainers015UnkeyedEncodingC0_pyF", M, 1),
    r("20singleValueContainers06Singlec8EncodingD0_pyF", M, 1),
], &[], no_defaults));

/// One requirement per type (matching Swift 6.2 stdlib order: `Int128` after `Int64`,
/// `UInt128` after `UInt64`), then the generic one.
fn each(reqs: &mut Vec<Req>, name: impl Fn(&str) -> String, table_at: impl Fn(Option<Prim>) -> usize, generic: (&str, usize)) {
    for (t, p) in PRIMS {
        reqs.push(r(&name(t), M, table_at(Some(p))));
        if t == "s5Int64V" {
            reqs.push(r(&name(WIDE[0]), M, table_at(None)));
        } else if t == "s6UInt64V" {
            reqs.push(r(&name(WIDE[1]), M, table_at(None)));
        }
    }
    reqs.push(r(generic.0, M, generic.1));
}
/// Where the table is after `value` words and `more` others: `Self` comes between.
fn after(value: fn(Prim) -> usize, more: usize) -> impl Fn(Option<Prim>) -> usize {
    move |p| p.map_or(2, value) + more + 1
}

pub const DECODE_ANY: &str = "6decodeyqd__qd__mKSeRd__lF";
pub const DECODE_ANY_IF_PRESENT: &str = "15decodeIfPresentyqd__Sgqd__mKSeRd__lF";
pub const ENCODE_ANY: &str = "6encodeyyqd__KSERd__lF";

once!(single_value_decoding, {
    let mut q = vec![r(CODING_PATH, G, 1), r("9decodeNilSbyF", M, 1)];
    each(&mut q, decode_name, |_| 1, (DECODE_ANY, 4));
    define("SingleValueDecodingContainer", "_$ss28SingleValueDecodingContainerP", "s28SingleValueDecodingContainerP", q, &[], super::decode::unkeyed_default)
});

once!(unkeyed_decoding, {
    let mut q = vec![r(CODING_PATH, G, 1), r("5countSiSgvg", G, 1), r("7isAtEndSbvg", G, 1), r("12currentIndexSivg", G, 1), r("9decodeNilSbyKF", M, 1)];
    each(&mut q, decode_name, |_| 1, (DECODE_ANY, 4));
    each(&mut q, decode_if_present_name, |_| 1, (DECODE_ANY_IF_PRESENT, 4));
    q.push(r("06nestedC07keyedBys05KeyedbC0Vyqd__Gqd__m_tKs9CodingKeyRd__lF", M, 4));
    q.push(r("06nestedaC0sAA_pyKF", M, 1));
    q.push(r("12superDecoders0E0_pyKF", M, 1));
    define("UnkeyedDecodingContainer", "_$ss24UnkeyedDecodingContainerP", "s24UnkeyedDecodingContainerP", q, &[], super::decode::unkeyed_default)
});

pub const KEYED_DECODE_ANY: &str = "6decode_6forKeyqd__qd__m_0G0QztKSeRd__lF";
pub const KEYED_DECODE_ANY_IF_PRESENT: &str = "15decodeIfPresent_6forKeyqd__Sgqd__m_0I0QztKSeRd__lF";

once!(keyed_decoding, {
    let mut q = vec![
        r("_$ss30KeyedDecodingContainerProtocolP3KeyAB_s06CodingE0Tn", REQ_ASSOCIATED_CONFORMANCE, 0),
        r("_$s3Keys30KeyedDecodingContainerProtocolPTl", REQ_ASSOCIATED_TYPE, 0),
        r(CODING_PATH, G, 1),
        r("7allKeysSay3KeyQzGvg", G, 1),
        r("8containsySb3KeyQzF", M, 2),
        r("9decodeNil6forKeySb0H0Qz_tKF", M, 2),
    ];
    each(&mut q, |t| keyed_decode_name(t, "_0G0QztKF"), |_| 2, (KEYED_DECODE_ANY, 5));
    each(&mut q, |t| keyed_decode_if_present_name(t, "_0I0QztKF"), |_| 2, (KEYED_DECODE_ANY_IF_PRESENT, 5));
    q.push(r("06nestedC07keyedBy6forKeys0abC0Vyqd__Gqd__m_0I0QztKs06CodingI0Rd__lF", M, 5));
    q.push(r("013nestedUnkeyedC06forKeys0fbC0_p0H0Qz_tKF", M, 2));
    q.push(r("12superDecoders0F0_pyKF", M, 1));
    q.push(r("12superDecoder6forKeys0F0_p0H0Qz_tKF", M, 2));
    let p = define("KeyedDecodingContainerProtocol", "_$ss30KeyedDecodingContainerProtocolP", "s30KeyedDecodingContainerProtocolP", q, &["Key"], super::decode::keyed_default);
    associate_key(&p, "_$ss30KeyedDecodingContainerProtocolP3KeyAB_s06CodingE0Tn");
    p
});

once!(single_value_encoding, {
    let mut q = vec![r(CODING_PATH, G, 1), r("9encodeNilyyKF", M, 1)];
    each(&mut q, encode_name, after(words, 0), (ENCODE_ANY, 4));
    define("SingleValueEncodingContainer", "_$ss28SingleValueEncodingContainerP", "s28SingleValueEncodingContainerP", q, &[], super::encode::unkeyed_default)
});

pub const CONDITIONAL: &str = "17encodeConditionalyyqd__KRld__CSERd__lF";

once!(unkeyed_encoding, {
    let mut q = vec![r(CODING_PATH, G, 1), r("5countSivg", G, 1), r("9encodeNilyyKF", M, 1)];
    each(&mut q, encode_name, after(words, 0), (ENCODE_ANY, 4));
    q.push(r(CONDITIONAL, M, 4));
    // `encode(contentsOf:)`: `(sequence, S, S: Sequence, (S.Element: Encodable,) Self, table)`.
    for (t, _) in PRIMS {
        q.push(r(&format!("6encode10contentsOfyqd___tKSTRd__{t}7ElementRtd__lF"), M, 4));
        if t == "s5Int64V" {
            q.push(r(&format!("6encode10contentsOfyqd___tKSTRd__{}7ElementRtd__lF", WIDE[0]), M, 4));
        } else if t == "s6UInt64V" {
            q.push(r(&format!("6encode10contentsOfyqd___tKSTRd__{}7ElementRtd__lF", WIDE[1]), M, 4));
        }
    }
    q.push(r("6encode10contentsOfyqd___tKSTRd__SE7ElementRpd__lF", M, 5));
    q.push(r("06nestedC07keyedBys05KeyedbC0Vyqd__Gqd__m_ts9CodingKeyRd__lF", M, 4));
    q.push(r("06nestedaC0sAA_pyF", M, 1));
    q.push(r("12superEncoders0E0_pyF", M, 1));
    define("UnkeyedEncodingContainer", "_$ss24UnkeyedEncodingContainerP", "s24UnkeyedEncodingContainerP", q, &[], super::encode::unkeyed_default)
});

pub const KEYED_ENCODE_ANY: &str = "6encode_6forKeyyqd___0G0QztKSERd__lF";
pub const KEYED_ENCODE_ANY_IF_PRESENT: &str = "15encodeIfPresent_6forKeyyqd__Sg_0I0QztKSERd__lF";
pub const KEYED_CONDITIONAL: &str = "17encodeConditional_6forKeyyqd___0H0QztKRld__CSERd__lF";

once!(keyed_encoding, {
    let mut q = vec![
        r("_$ss30KeyedEncodingContainerProtocolP3KeyAB_s06CodingE0Tn", REQ_ASSOCIATED_CONFORMANCE, 0),
        r("_$s3Keys30KeyedEncodingContainerProtocolPTl", REQ_ASSOCIATED_TYPE, 0),
        r(CODING_PATH, G, 1),
        r("9encodeNil6forKeyy0H0Qz_tKF", M, 2),
    ];
    each(&mut q, |t| keyed_encode_name(t, "_0G0QztKF"), after(words, 1), (KEYED_ENCODE_ANY, 5));
    q.push(r(KEYED_CONDITIONAL, M, 5));
    each(&mut q, |t| keyed_encode_if_present_name(t, "_0I0QztKF"), after(optional_words, 1), (KEYED_ENCODE_ANY_IF_PRESENT, 5));
    q.push(r("06nestedC07keyedBy6forKeys0abC0Vyqd__Gqd__m_0I0Qzts06CodingI0Rd__lF", M, 5));
    q.push(r("013nestedUnkeyedC06forKeys0fbC0_p0H0Qz_tF", M, 2));
    q.push(r("12superEncoders0F0_pyF", M, 1));
    q.push(r("12superEncoder6forKeys0F0_p0H0Qz_tF", M, 2));
    let p = define("KeyedEncodingContainerProtocol", "_$ss30KeyedEncodingContainerProtocolP", "s30KeyedEncodingContainerProtocolP", q, &["Key"], super::encode::keyed_default);
    associate_key(&p, "_$ss30KeyedEncodingContainerProtocolP3KeyAB_s06CodingE0Tn");
    p
});

fn associate_key(p: &Proto, requirement: &str) {
    let syms = SYMBOLS.lock().unwrap();
    let at = syms.iter().find(|(n, _)| n == requirement).map_or(0, |s| s.1);
    debug_assert!(p.slot(requirement) != 0);
    metadata::set_associated_conformance_protocol(at, coding_key().descriptor as *const metadata::ProtocolDescriptor);
}

/// `any CodingKey`.
pub fn any_coding_key() -> u64 {
    let p = [coding_key().current_descriptor() as *const c_void];
    metadata::swift_getExistentialTypeMetadata(1, std::ptr::null(), 1, p.as_ptr()) as u64
}

/// Puts a copy of the value at `value`, of type `ty`, into the existential at `out`.
pub fn wrap(out: u64, value: u64, ty: u64, table: u64) {
    let mut room = out;
    if metadata::metadata_is_non_inline(ty as *const c_void) {
        let mask = align_mask_of(ty) as u64;
        let header = (16 + mask) & !mask;
        let boxed = crate::heap::swift_allocObject(ty as *const c_void, header as usize + size_of(ty), (mask as usize).max(15)) as u64;
        wr64(out, boxed);
        room = boxed + header;
    }
    init_copy(ty, room, value);
    wr64(out + 24, ty);
    if table != 0 {
        wr64(out + 32, table);
    }
}

/// The value inside the existential at `p`: `(address, type, witness table)`.
pub fn open(p: u64) -> (u64, u64, u64) {
    let ty = rd64(p + 24);
    let value = if metadata::metadata_is_non_inline(ty as *const c_void) {
        let mask = align_mask_of(ty) as u64;
        rd64(p) + ((16 + mask) & !mask)
    } else {
        p
    };
    (value, ty, rd64(p + 32))
}

/// Destroys the existential at `p`.
pub fn close(p: u64) {
    let ty = rd64(p + 24);
    if metadata::metadata_is_non_inline(ty as *const c_void) {
        release(rd64(p));
    } else {
        destroy(ty, p);
    }
}

/// A struct of the runtime's holding one object reference.
pub fn reference_struct(name: &'static str, key: &str) -> u64 {
    let d = metadata::alloc_nominal_descriptor(0x51, name) as *const c_void;
    let md = metadata::alloc_type_metadata_with_vwt_args(metadata::make_class_existential_vwt(8), metadata::KIND_STRUCT, d, [0; 4]);
    metadata::register_mangled_type(key, md);
    md as u64
}

/// Defines everything, for lookups by name before any symbol is asked for.
pub fn ensure() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        for p in [coding_key(), encodable(), decodable(), decoder(), encoder(), single_value_decoding(), unkeyed_decoding(), keyed_decoding(), single_value_encoding(), unkeyed_encoding(), keyed_encoding()] {
            debug_assert!(p.descriptor != 0);
        }
    });
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    ensure();
    for (name, at) in SYMBOLS.lock().unwrap().iter() {
        syms.insert(Box::leak(name.clone().into_boxed_str()), *at);
    }
}
