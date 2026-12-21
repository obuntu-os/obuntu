//! `libswiftCore` standard library:
//! - Synthesized Darwin-ABI nominal type descriptors, metadata, protocol
//!   descriptors, and witness tables (`Int`, `UInt`, `Bool`, `Double`, `Float`,
//!   `String`, `Substring`, `Character`, `Array`, `Dictionary`, `Set`,
//!   `Optional`, `Result`, `Range`, `ClosedRange`, `Never`, `StaticString`,
//!   `Unsafe*Pointer`, `Error`, `Equatable`, `Hashable`, `Comparable`,
//!   `Sequence`, `Collection`, `Codable`, `Sendable`, `CustomStringConvertible`, ...).
//! - Real Darwin 64-bit Swift 5 `String` ABI (`_StringGuts`: inline small UTF-8
//!   up to 15 bytes + heap `_StringStorage` + bridged `NSString`).
//! - Real `_ContiguousArrayStorage`, `_DictionaryStorage`, `_SetStorage` +
//!   immortal empty singletons.
//! - Real SipHash-1-3 (`Hasher`), Unicode/grapheme operations, numeric
//!   parsing/formatting, `print`, and `_assertionFailure`.

#![allow(non_snake_case, dead_code)]

use super::abi::{self, fatal, rd32, rd64, rd8, wr32, wr64, wr8};
use super::{arena, conformance, desc, generic, heap, interop, metadata, sections};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

// ---------------------------------------------------------------- Descriptor builders in arena

pub fn module_desc(name: &str) -> u64 {
    static MODS: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    let m = MODS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut g = m.lock().unwrap();
    if let Some(&d) = g.get(name) {
        return d;
    }
    let d = arena::alloc(16, 8);
    wr32(d, desc::CK_MODULE | 0x80); // unique
    arena::set_rel(d + 4, 0);
    arena::set_rel(d + 8, arena::cstr(name));
    g.insert(name.to_string(), d);
    d
}

/// Build a non-generic struct or enum descriptor + metadata in the arena and register it.
pub fn make_value_type(mod_name: &str, name: &str, is_enum: bool, vwt: u64) -> (u64, u64) {
    let m = module_desc(mod_name);
    let d = arena::alloc(32, 8);
    let full = arena::alloc(40, 16);
    let md = full + 16;
    wr64(full + 8, vwt);
    wr64(md, if is_enum { metadata::K_ENUM } else { metadata::K_STRUCT });
    wr64(md + 8, d);
    wr32(d, (if is_enum { desc::CK_ENUM } else { desc::CK_STRUCT }) | 0x40);
    arena::set_rel(d + 4, m);
    arena::set_rel(d + 8, arena::cstr(name));
    // Metadata access function not needed when singleton init isn't used; store md in cache via helper.
    arena::set_rel(d + 12, 0);
    arena::set_rel(d + 16, 0);
    sections::register_type_descriptor(d);
    generic::register_descriptor_metadata(d, md);
    (d, md)
}

/// Build a non-generic struct type with stored properties of types `fields` (real copy, destroy
/// and extra-inhabitant behaviour, unlike a bare bag of bytes).
pub fn make_struct_type(mod_name: &str, name: &str, fields: &[u64]) -> (u64, u64) {
    let (vwt, tuple) = metadata::struct_vwt(fields);
    let (d, md) = make_value_type(mod_name, name, false, vwt);
    wr64(md + 16, tuple);
    (d, md)
}

/// Build a non-generic enum type: `payloads` are the payload types of its payload cases in
/// declaration order, followed by `empty` cases without payload (numbered in that order).
pub fn make_enum_type(mod_name: &str, name: &str, payloads: &[u64], empty: usize) -> (u64, u64) {
    let (vwt, table) = metadata::enum_vwt(payloads, empty);
    let (d, md) = make_value_type(mod_name, name, true, vwt);
    wr64(md + 16, table);
    (d, md)
}

/// Address of the 32-bit case number a resilient enum case symbol (`...FWC`) stands for.
pub fn enum_case_cell(tag: u32) -> u64 {
    static CELLS: OnceLock<Vec<u64>> = OnceLock::new();
    CELLS.get_or_init(|| {
        (0..64u32)
            .map(|i| {
                let c = arena::alloc(8, 8);
                wr32(c, i);
                c
            })
            .collect()
    })[tag as usize]
}

/// Build a non-generic native Swift class with `instance_size`-byte instances, destroyed by `destroy`.
pub fn make_class_type(mod_name: &str, name: &str, instance_size: u32, destroy: u64) -> (u64, u64) {
    let d = arena::alloc(52, 8);
    wr32(d, desc::CK_CLASS | 0x40);
    arena::set_rel(d + 4, module_desc(mod_name));
    arena::set_rel(d + 8, arena::cstr(name));
    wr32(d + 24, 2);
    wr32(d + 28, 10);
    sections::register_type_descriptor(d);
    let full = arena::alloc(16 + 80, 16);
    let md = full + 16;
    wr64(full, destroy);
    wr64(full + 8, metadata::builtins().native);
    let meta = arena::alloc(40, 8);
    wr64(meta, interop::swift_object_metaclass());
    wr64(meta + 8, interop::swift_object_metaclass());
    wr64(md, meta);
    wr64(md + 8, interop::swift_object_class());
    wr64(md + 32, 2);
    wr32(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING);
    wr32(md + 48, instance_size);
    abi::wr16(md + 52, 15);
    wr32(md + 56, 96);
    wr32(md + 60, 16);
    wr64(md + 64, d);
    interop::register_swift_class_with_objc(md, interop::swift_object_class(), &format!("{mod_name}.{name}"), instance_size, true);
    generic::register_descriptor_metadata(d, md);
    (d, md)
}

/// Build a generic value type descriptor (1 or 2 type params) with a real pattern.
pub fn make_generic_value_desc(
    mod_name: &str,
    name: &str,
    is_enum: bool,
    num_params: u16,
    vwt: u64,
    comp_fn: u64,
) -> u64 {
    let m = module_desc(mod_name);
    // GenericValueMetadataPattern: inst(4), comp(4), flags(4), vwt(4)
    let pat = arena::alloc(24, 8);
    arena::set_rel(pat, 0);
    arena::set_rel(pat + 4, comp_fn);
    wr32(pat + 8, 0);
    arena::set_rel_indirect(pat + 12, vwt);

    let cache = arena::alloc(128, 8);
    let param_bytes = ((num_params as usize) + 3) & !3;
    let d = arena::alloc(28 + 16 + param_bytes, 8);
    wr32(d, (if is_enum { desc::CK_ENUM } else { desc::CK_STRUCT }) | 0x80 | 0x40);
    arena::set_rel(d + 4, m);
    arena::set_rel(d + 8, arena::cstr(name));
    arena::set_rel(d + 12, 0);
    arena::set_rel(d + 16, 0);
    wr32(d + 20, if is_enum { 1 } else { 0 });
    wr32(d + 24, if is_enum { 1 } else { 0 });
    // TypeGenericContextDescriptorHeader at d + 28
    arena::set_rel(d + 28, cache);
    arena::set_rel(d + 32, pat);
    // GenericContextDescriptorHeader at d + 36
    abi::wr16(d + 36, num_params);
    abi::wr16(d + 38, 0);
    abi::wr16(d + 40, num_params);
    abi::wr16(d + 42, 0);
    for i in 0..num_params as u64 {
        wr8(d + 44 + i, desc::GP_HAS_KEY | desc::GP_KIND_TYPE);
    }
    sections::register_type_descriptor(d);
    d
}

/// Build a generic Swift struct descriptor with an embedded `u32` field-offset vector
/// right after its `num_key_args` generic arguments and a completion function that calls
/// `swift_initStructMetadata`.
pub fn make_generic_struct_desc(
    mod_name: &str,
    name: &str,
    num_key_args: u16,
    num_fields: u32,
    comp_fn: u64,
) -> u64 {
    let m = module_desc(mod_name);
    let fo_words = 2 + num_key_args;
    let fo_size_words = ((num_fields + 1) / 2).max(1) as u16;
    let pat = arena::alloc(24, 8);
    arena::set_rel(pat, 0);
    arena::set_rel(pat + 4, comp_fn);
    wr32(pat + 8, 1); // has_extra = 1
    arena::set_rel_indirect(pat + 12, metadata::builtins().empty_tuple);
    abi::wr16(pat + 16, fo_words);
    abi::wr16(pat + 18, fo_size_words);

    let cache = arena::alloc(128, 8);
    let param_bytes = ((num_key_args as usize) + 3) & !3;
    let d = arena::alloc(28 + 16 + param_bytes, 8);
    wr32(d, desc::CK_STRUCT | 0x80 | 0x40);
    arena::set_rel(d + 4, m);
    arena::set_rel(d + 8, arena::cstr(name));
    arena::set_rel(d + 12, 0);
    arena::set_rel(d + 16, 0);
    wr32(d + 20, num_fields);
    wr32(d + 24, fo_words as u32);
    arena::set_rel(d + 28, cache);
    arena::set_rel(d + 32, pat);
    abi::wr16(d + 36, num_key_args);
    abi::wr16(d + 38, 0);
    abi::wr16(d + 40, num_key_args);
    abi::wr16(d + 42, 0);
    for i in 0..num_key_args as u64 {
        wr8(d + 44 + i, desc::GP_HAS_KEY | desc::GP_KIND_TYPE);
    }
    sections::register_type_descriptor(d);
    d
}

/// Build a Swift `ProtocolDescriptor` in the arena and register it.
pub fn make_protocol(mod_name: &str, name: &str, num_reqs: u32, class_bound: bool, special: u32) -> u64 {
    // one descriptor per protocol, whoever asks first
    if let Some(p) = sections::find_protocol(mod_name, name) {
        return p;
    }
    let m = module_desc(mod_name);
    let slots = num_reqs.max(96);
    let p = arena::alloc(24 + (slots as usize) * 8, 8);
    let mut kflags = 2u32; // resilient
    if !class_bound {
        kflags |= 1; // HasClassConstraint: 1 = any (not class-bound)
    }
    kflags |= (special & 0x3f) << 2;
    wr32(p, desc::CK_PROTOCOL | 0x40 | (kflags << 16));
    arena::set_rel(p + 4, m);
    arena::set_rel(p + 8, arena::cstr(name));
    wr32(p + 12, 0);
    wr32(p + 16, slots);
    arena::set_rel(p + 20, 0);
    sections::register_protocol_descriptor(p);
    p
}

/// Build a static witness table for `(proto, witnesses)` without registering
/// an unconditional conformance descriptor in `sections` (used for conditional
/// generic conformances handled by runtime factories).
pub fn make_witness_table_unregistered(proto: u64, type_desc: u64, witnesses: &[u64]) -> u64 {
    let cd = arena::alloc(24, 8);
    // a word for every requirement, so slots without a witness read as 0
    let slots = if proto != 0 { desc::protocol_num_requirements(proto) as usize } else { 0 };
    let wt = arena::alloc((1 + slots.max(witnesses.len())) * 8, 8);
    arena::set_rel_indirect(cd, proto);
    arena::set_rel(cd + 4, type_desc);
    arena::set_rel(cd + 8, wt);
    wr32(cd + 12, 0);
    wr64(wt, cd);
    for (i, &w) in witnesses.iter().enumerate() {
        wr64(wt + 8 * (1 + i as u64), w);
    }
    wt
}

/// Build a static witness table for `(proto, witnesses)`.
pub fn make_witness_table(proto: u64, type_desc: u64, witnesses: &[u64]) -> u64 {
    let wt = make_witness_table_unregistered(proto, type_desc, witnesses);
    sections::register_conformance_descriptor(rd64(wt));
    wt
}

/// Build a ProtocolConformanceDescriptor for a generic type conforming to a protocol.
pub fn make_conformance_desc(proto: u64, type_desc: u64, witnesses: &[u64]) -> u64 {
    let wt = make_witness_table(proto, type_desc, witnesses);
    rd64(wt)
}

// ---------------------------------------------------------------- Core stdlib protocols

pub fn proto_equatable() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "Equatable", 1, false, 0))
}
pub fn proto_hashable() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "Hashable", 4, false, 0))
}
pub fn proto_comparable() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "Comparable", 5, false, 0))
}
pub fn proto_error() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "Error", 4, false, 1))
}
pub fn proto_custom_string() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "CustomStringConvertible", 1, false, 0))
}
pub fn proto_custom_debug_string() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "CustomDebugStringConvertible", 1, false, 0))
}
pub fn proto_sequence() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "Sequence", 8, false, 0))
}
pub fn proto_collection() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "Collection", 14, false, 0))
}
pub fn proto_bidirectional_collection() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "BidirectionalCollection", 6, false, 0))
}
pub fn proto_random_access_collection() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "RandomAccessCollection", 4, false, 0))
}
pub fn proto_mutable_collection() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "MutableCollection", 4, false, 0))
}
pub fn proto_range_replaceable_collection() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "RangeReplaceableCollection", 10, false, 0))
}
pub fn proto_raw_representable() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "RawRepresentable", 3, false, 0))
}
pub fn proto_encodable() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "Encodable", 1, false, 0))
}
pub fn proto_decodable() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "Decodable", 1, false, 0))
}
pub fn proto_sendable() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "Sendable", 0, false, 0))
}
pub fn proto_identifiable() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "Identifiable", 2, false, 0))
}
pub fn proto_cvararg() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "CVarArg", 1, false, 0))
}
pub fn proto_lossless_string() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "LosslessStringConvertible", 2, false, 0))
}
pub fn proto_string_protocol() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "StringProtocol", 4, false, 0))
}
pub fn proto_set_algebra() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "SetAlgebra", 12, false, 0))
}
pub fn proto_option_set() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "OptionSet", 2, false, 0))
}
pub fn proto_case_iterable() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "CaseIterable", 2, false, 0))
}
pub fn proto_expr_string() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "ExpressibleByStringLiteral", 1, false, 0))
}
pub fn proto_expr_int() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "ExpressibleByIntegerLiteral", 1, false, 0))
}
pub fn proto_expr_array() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "ExpressibleByArrayLiteral", 1, false, 0))
}
pub fn proto_expr_dict() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "ExpressibleByDictionaryLiteral", 1, false, 0))
}
pub fn proto_expr_nil() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "ExpressibleByNilLiteral", 1, false, 0))
}
pub fn proto_clock() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "Clock", 8, false, 0))
}
pub fn proto_instant_protocol() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "InstantProtocol", 8, false, 0))
}
pub fn proto_duration_protocol() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "DurationProtocol", 8, false, 0))
}
pub fn proto_additive_arithmetic() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "AdditiveArithmetic", 8, false, 0))
}
pub fn proto_encoder() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "Encoder", 16, false, 0))
}
pub fn proto_decoder() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "Decoder", 16, false, 0))
}
pub fn proto_single_value_encoding_container() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "SingleValueEncodingContainer", 48, false, 0))
}
pub fn proto_single_value_decoding_container() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "SingleValueDecodingContainer", 48, false, 0))
}
pub fn proto_unkeyed_encoding_container() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "UnkeyedEncodingContainer", 48, false, 0))
}
pub fn proto_unkeyed_decoding_container() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "UnkeyedDecodingContainer", 48, false, 0))
}
pub fn proto_keyed_encoding_container_protocol() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "KeyedEncodingContainerProtocol", 64, false, 0))
}
pub fn proto_keyed_decoding_container_protocol() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "KeyedDecodingContainerProtocol", 64, false, 0))
}
pub fn proto_coding_key() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "CodingKey", 16, false, 0))
}

/// Protocol of the Swift module by name (one descriptor per protocol).
pub fn swift_protocol(name: &str) -> u64 {
    match name {
        "Equatable" => proto_equatable(),
        "Hashable" => proto_hashable(),
        "Comparable" => proto_comparable(),
        "Error" => proto_error(),
        "CustomStringConvertible" => proto_custom_string(),
        "CustomDebugStringConvertible" => proto_custom_debug_string(),
        "Sequence" => proto_sequence(),
        "Collection" => proto_collection(),
        "BidirectionalCollection" => proto_bidirectional_collection(),
        "RandomAccessCollection" => proto_random_access_collection(),
        "MutableCollection" => proto_mutable_collection(),
        "RangeReplaceableCollection" => proto_range_replaceable_collection(),
        "RawRepresentable" => proto_raw_representable(),
        "Encodable" => proto_encodable(),
        "Decodable" => proto_decodable(),
        "Sendable" => proto_sendable(),
        "Identifiable" => proto_identifiable(),
        "CVarArg" => proto_cvararg(),
        "LosslessStringConvertible" => proto_lossless_string(),
        "StringProtocol" => proto_string_protocol(),
        "SetAlgebra" => proto_set_algebra(),
        "OptionSet" => proto_option_set(),
        "CaseIterable" => proto_case_iterable(),
        "ExpressibleByStringLiteral" => proto_expr_string(),
        "ExpressibleByIntegerLiteral" => proto_expr_int(),
        "ExpressibleByArrayLiteral" => proto_expr_array(),
        "ExpressibleByDictionaryLiteral" => proto_expr_dict(),
        "ExpressibleByNilLiteral" => proto_expr_nil(),
        "IteratorProtocol" => proto_iterator(),
        "TextOutputStream" => proto_text_output_stream(),
        "_SwiftNewtypeWrapper" => proto_newtype_wrapper(),
        "_ObjectiveCBridgeable" => proto_objc_bridgeable(),
        "Strideable" => proto_strideable(),
        "SignedInteger" => proto_signed_integer(),
        "Clock" => proto_clock(),
        "InstantProtocol" => proto_instant_protocol(),
        "DurationProtocol" => proto_duration_protocol(),
        "AdditiveArithmetic" => proto_additive_arithmetic(),
        "Encoder" => proto_encoder(),
        "Decoder" => proto_decoder(),
        "SingleValueEncodingContainer" => proto_single_value_encoding_container(),
        "SingleValueDecodingContainer" => proto_single_value_decoding_container(),
        "UnkeyedEncodingContainer" => proto_unkeyed_encoding_container(),
        "UnkeyedDecodingContainer" => proto_unkeyed_decoding_container(),
        "KeyedEncodingContainerProtocol" => proto_keyed_encoding_container_protocol(),
        "KeyedDecodingContainerProtocol" => proto_keyed_decoding_container_protocol(),
        "CodingKey" => proto_coding_key(),
        _ => {
            static EXTRA: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
            let mut m = EXTRA.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
            *m.entry(name.to_string()).or_insert_with(|| make_protocol("Swift", name, 48, false, 0))
        }
    }
}

pub fn lookup_or_create_protocol(mod_name: &str, name: &str) -> u64 {
    if mod_name == "Swift" { swift_protocol(name) } else { make_protocol(mod_name, name, 0, false, 0) }
}

// ---------------------------------------------------------------- Core stdlib types & metadata

macro_rules! def_val_type {
    ($fn_desc:ident, $fn_md:ident, $mod:expr, $name:expr, $is_enum:expr, $vwt:expr) => {
        fn $fn_desc() -> (u64, u64) {
            static T: OnceLock<(u64, u64)> = OnceLock::new();
            *T.get_or_init(|| make_value_type($mod, $name, $is_enum, $vwt))
        }
        pub fn $fn_md() -> u64 {
            $fn_desc().1
        }
    };
}

def_val_type!(t_int, md_int, "Swift", "Int", false, metadata::builtins().i64);
def_val_type!(t_int8, md_int8, "Swift", "Int8", false, metadata::builtins().i8);
def_val_type!(t_int16, md_int16, "Swift", "Int16", false, metadata::builtins().i16);
def_val_type!(t_int32, md_int32, "Swift", "Int32", false, metadata::builtins().i32);
def_val_type!(t_int64, md_int64, "Swift", "Int64", false, metadata::builtins().i64);
def_val_type!(t_uint, md_uint, "Swift", "UInt", false, metadata::builtins().i64);
def_val_type!(t_uint8, md_uint8, "Swift", "UInt8", false, metadata::builtins().i8);
def_val_type!(t_uint16, md_uint16, "Swift", "UInt16", false, metadata::builtins().i16);
def_val_type!(t_uint32, md_uint32, "Swift", "UInt32", false, metadata::builtins().i32);
def_val_type!(t_uint64, md_uint64, "Swift", "UInt64", false, metadata::builtins().i64);
def_val_type!(t_bool, md_bool, "Swift", "Bool", false, metadata::builtins().i1);
def_val_type!(t_float, md_float, "Swift", "Float", false, metadata::builtins().f32);
def_val_type!(t_double, md_double, "Swift", "Double", false, metadata::builtins().f64);
def_val_type!(t_never, md_never, "Swift", "Never", true, metadata::builtins().empty_tuple);
def_val_type!(t_static_string, md_static_string, "Swift", "StaticString", false, metadata::make_vwt(metadata::pod_spec(24, 7)));
def_val_type!(t_obj_id, md_object_identifier, "Swift", "ObjectIdentifier", false, metadata::builtins().raw_ptr);
def_val_type!(t_unsafe_raw, md_unsafe_raw_pointer, "Swift", "UnsafeRawPointer", false, metadata::builtins().raw_ptr);
def_val_type!(t_unsafe_mut_raw, md_unsafe_mutable_raw_pointer, "Swift", "UnsafeMutableRawPointer", false, metadata::builtins().raw_ptr);
def_val_type!(t_unsafe_raw_buf, md_unsafe_raw_buffer_pointer, "Swift", "UnsafeRawBufferPointer", false, metadata::make_vwt(metadata::pod_spec(16, 7)));
def_val_type!(t_unsafe_mut_raw_buf, md_unsafe_mutable_raw_buffer_pointer, "Swift", "UnsafeMutableRawBufferPointer", false, metadata::make_vwt(metadata::pod_spec(16, 7)));
def_val_type!(t_unicode_scalar, md_unicode_scalar, "Swift", "Unicode.Scalar", false, metadata::builtins().i32);
def_val_type!(t_hasher, md_hasher, "Swift", "Hasher", false, metadata::make_vwt(metadata::pod_spec(64, 7)));

pub fn desc_int() -> u64 { t_int().0 }
pub fn desc_int8() -> u64 { t_int8().0 }
pub fn desc_int16() -> u64 { t_int16().0 }
pub fn desc_int32() -> u64 { t_int32().0 }
pub fn desc_int64() -> u64 { t_int64().0 }
pub fn desc_uint() -> u64 { t_uint().0 }
pub fn desc_uint8() -> u64 { t_uint8().0 }
pub fn desc_uint16() -> u64 { t_uint16().0 }
pub fn desc_uint32() -> u64 { t_uint32().0 }
pub fn desc_uint64() -> u64 { t_uint64().0 }
pub fn desc_bool() -> u64 { t_bool().0 }
pub fn desc_float() -> u64 { t_float().0 }
pub fn desc_double() -> u64 { t_double().0 }
pub fn desc_never() -> u64 { t_never().0 }

// ---------------------------------------------------------------- Swift 5 String ABI (_StringGuts)
//
// `_StringGuts` is 16 bytes: `(w0: u64, w1: u64)`.
// - Small inline UTF-8 (0..=15 bytes):
//     top nibble of w1 = 0xE (bit 63 = isImmortal, bit 62 = isObjC/small marker, bit 61 = isSmall = 1)
//     bits 56..59 of w1 = length (0..=15)
//     bytes 0..8 in w0 (little-endian), bytes 8..15 in low 7 bytes of w1.
// - Large native `_StringStorage`:
//     w1 bit 61 = 0, bit 63 = 1 (native bridge object), bit 62 = 0:
//     object pointer = w1 & !SPARE_BITS (with bit 63 cleared -> `w1 & 0x00ff_ffff_ffff_fff8`)
//     w0 low 48 bits = UTF-8 byte count.
//     `_StringStorage` object layout:
//       +0  isa = string_storage_metadata()
//       +8  refCounts
//       +16 capacityAndFlags
//       +24 countAndFlags
//       +32.. UTF-8 bytes + NUL
// - Bridged NSString (`w1` has bit 62 set and bit 61 clear -> Cocoa bridge object):
//     object pointer = `w1 & 0x00ff_ffff_ffff_fff8` (an NSString/CFString).

const STR_SMALL_MASK: u64 = 0x2000_0000_0000_0000;
const STR_IMMORTAL_BIT: u64 = 0x8000_0000_0000_0000;
const STR_BRIDGED_BIT: u64 = 0x4000_0000_0000_0000;
const STR_PTR_MASK: u64 = 0x00ff_ffff_ffff_ffff;
const STR_BRIDGED_PTR_MASK: u64 = 0x00ff_ffff_ffff_fff8;
const STR_COUNT_MASK: u64 = 0x0000_ffff_ffff_ffff;

extern "C" fn string_storage_destroy_body(f: &mut abi::Frame) {
    heap::swift_deallocObject(f.self_, 0, 0);
}
crate::swift_entry!(obuntu_swift_string_storage_destroy, string_storage_destroy_body);

pub fn string_storage_metadata() -> u64 {
    static M: OnceLock<u64> = OnceLock::new();
    *M.get_or_init(|| {
        let full = arena::alloc(16 + 80, 16);
        wr64(full, crate::entry_addr!(obuntu_swift_string_storage_destroy));
        wr64(full + 8, metadata::builtins().native);
        let md = full + 16;
        wr64(md, interop::swift_object_metaclass());
        wr64(md + 8, interop::swift_object_class());
        wr64(md + 32, 2);
        wr32(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING);
        wr32(md + 48, 32);
        md
    })
}

#[inline]
/// Address and length of a large string's UTF-8 when it is stored contiguously (not an `NSString`).
pub fn string_contiguous_utf8(w0: u64, w1: u64) -> Option<(u64, usize)> {
    let p = w1 & STR_PTR_MASK;
    (!string_is_small(w1) && w1 & STR_BRIDGED_BIT == 0 && p >= 4096).then(|| (p + 32, (w0 & STR_COUNT_MASK) as usize))
}

/// Swift string ordering: canonically equivalent strings are equal.
pub fn compare_strings(a: &str, b: &str) -> std::cmp::Ordering {
    let decomposed = |s: &str| !s.is_ascii() && s.chars().any(super::string_ext::extends);
    if !decomposed(a) && !decomposed(b) {
        return a.cmp(b);
    }
    let nfc = |s: &str| super::string_ext::compose(s, false);
    nfc(a).cmp(&nfc(b))
}

pub fn string_is_small(w1: u64) -> bool {
    (w1 & STR_SMALL_MASK) != 0
}

/// Retain a Swift `String` (`_StringGuts` pair).
pub fn string_retain(w0: u64, w1: u64) {
    let _ = w0;
    if w1 == 0 || string_is_small(w1) || (w1 & STR_IMMORTAL_BIT) != 0 {
        return;
    }
    heap::swift_bridgeObjectRetain(w1);
}

/// Release a Swift `String` (`_StringGuts` pair).
pub fn string_release(w0: u64, w1: u64) {
    let _ = w0;
    if w1 == 0 || string_is_small(w1) || (w1 & STR_IMMORTAL_BIT) != 0 {
        return;
    }
    heap::swift_bridgeObjectRelease(w1);
}

/// Decode a Darwin Swift 5 `String` `(w0, w1)` into a Rust `String`.
pub fn string_to_rust(w0: u64, w1: u64) -> String {
    if w1 == 0 {
        return String::new();
    }
    if string_is_small(w1) {
        let len = ((w1 >> 56) & 0x0f) as usize;
        let mut buf = [0u8; 16];
        buf[0..8].copy_from_slice(&w0.to_le_bytes());
        buf[8..16].copy_from_slice(&w1.to_le_bytes());
        return String::from_utf8_lossy(&buf[..len.min(15)]).into_owned();
    }
    let count = (w0 & STR_COUNT_MASK) as usize;
    if (w1 & STR_BRIDGED_BIT) != 0 {
        // Bridged NSString / CFString
        let ns = w1 & STR_BRIDGED_PTR_MASK;
        if ns != 0 {
            if let Some(s) = crate::frameworks::corefoundation::cf::bridge::str_text(ns as *const std::ffi::c_void) {
                return s;
            }
            let cptr = unsafe { crate::frameworks::objc::msg_send(ns, "UTF8String", &[]) };
            if cptr != 0 {
                return abi::cstr(cptr);
            }
        }
        return String::new();
    }
    let ptr = w1 & STR_PTR_MASK;
    if ptr < 4096 || ptr >= 0x0000_8000_0000_0000 || count == 0 {
        return String::new();
    }
    // Both heap `_StringStorage` and immortal static UTF-8 buffers (`(utf8_ptr - 32) | 0x8000_0000_0000_0000`)
    // place the UTF-8 bytes at `ptr + 32`.
    let data = ptr.wrapping_add(32);
    let slice = unsafe { std::slice::from_raw_parts(data as *const u8, count.min(64 << 20)) };
    String::from_utf8_lossy(slice).into_owned()
}

/// Encode a Rust `&str` into a Darwin Swift 5 `String` `(w0, w1)`.
/// Strings up to 15 bytes are encoded inline with zero heap allocation.
pub fn rust_to_string(s: &str) -> (u64, u64) {
    let b = s.as_bytes();
    if b.len() <= 15 {
        let mut raw = [0u8; 16];
        raw[..b.len()].copy_from_slice(b);
        let w0 = u64::from_le_bytes(raw[0..8].try_into().unwrap());
        let mut w1 = u64::from_le_bytes(raw[8..16].try_into().unwrap());
        let is_ascii = b.iter().all(|&c| c < 0x80);
        let tag: u8 = 0xE0 | (b.len() as u8);
        w1 = (w1 & 0x00ff_ffff_ffff_ffff) | ((tag as u64) << 56);
        let _ = is_ascii;
        return (w0, w1);
    }
    let cap = (b.len() + 1).next_power_of_two().max(32);
    let obj = heap::swift_allocObject(string_storage_metadata(), 32 + cap, 7);
    let is_ascii = b.iter().all(|&c| c < 0x80);
    let mut flags = (b.len() as u64) | (1u64 << 61) | (1u64 << 60); // native + tail
    if is_ascii {
        flags |= (1u64 << 63) | (1u64 << 62); // ASCII + NFC
    }
    wr64(obj + 16, cap as u64);
    wr64(obj + 24, flags);
    unsafe {
        std::ptr::copy_nonoverlapping(b.as_ptr(), (obj + 32) as *mut u8, b.len());
        wr8(obj + 32 + b.len() as u64, 0);
    }
    // Native heap `_StringStorage`: top tag bits are 0 so `swift_bridgeObjectRetain`/`Release` refcount `obj`.
    (flags, obj)
}

/// Pointer and byte length of a `String`'s UTF-8 storage when contiguous (allocating storage if small/bridged? No, returns inline copy if needed).
fn string_utf8_ptr_len(w0: u64, w1: u64) -> Option<(u64, usize)> {
    if w1 == 0 || string_is_small(w1) || (w1 & STR_BRIDGED_BIT) != 0 {
        return None;
    }
    let count = (w0 & STR_COUNT_MASK) as usize;
    let ptr = w1 & STR_PTR_MASK;
    if ptr < 4096 { None } else { Some((ptr + 32, count)) }
}

// String VWT (16-byte non-POD with bridge-object ownership on word 1)
extern "C" fn vw_str_destroy(p: u64, _md: u64) {
    string_release(rd64(p), rd64(p + 8));
}
extern "C" fn vw_str_init_copy(d: u64, s: u64, _md: u64) -> u64 {
    let (w0, w1) = (rd64(s), rd64(s + 8));
    string_retain(w0, w1);
    wr64(d, w0);
    wr64(d + 8, w1);
    d
}
extern "C" fn vw_str_assign_copy(d: u64, s: u64, _md: u64) -> u64 {
    let (w0, w1) = (rd64(s), rd64(s + 8));
    string_retain(w0, w1);
    let (o0, o1) = (rd64(d), rd64(d + 8));
    wr64(d, w0);
    wr64(d + 8, w1);
    string_release(o0, o1);
    d
}
extern "C" fn vw_str_take(d: u64, s: u64, _md: u64) -> u64 {
    wr64(d, rd64(s));
    wr64(d + 8, rd64(s + 8));
    d
}
extern "C" fn vw_str_assign_take(d: u64, s: u64, _md: u64) -> u64 {
    let (o0, o1) = (rd64(d), rd64(d + 8));
    wr64(d, rd64(s));
    wr64(d + 8, rd64(s + 8));
    string_release(o0, o1);
    d
}
fn str_xi_get(v: u64, count: u32) -> u32 {
    let w1 = rd64(v + 8);
    if w1 < count as u64 && w1 < 0x1_0000_0000 {
        w1 as u32 + 1
    } else {
        0
    }
}
fn str_xi_store(v: u64, tag: u32, _count: u32) {
    wr64(v, 0);
    wr64(v + 8, (tag - 1) as u64);
}
extern "C" fn vw_str_get_tag(v: u64, empty: u32, _md: u64) -> u32 {
    metadata::get_tag_sp_generic(v, empty, 16, metadata::MAX_XI, &str_xi_get)
}
extern "C" fn vw_str_store_tag(v: u64, which: u32, empty: u32, _md: u64) {
    metadata::store_tag_sp_generic(v, which, empty, 16, metadata::MAX_XI, &str_xi_store)
}

pub fn string_vwt() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| {
        metadata::make_vwt(metadata::VwtSpec {
            copy: vw_str_init_copy as usize as u64,
            destroy: vw_str_destroy as usize as u64,
            assign_copy: vw_str_assign_copy as usize as u64,
            take: vw_str_take as usize as u64,
            assign_take: vw_str_assign_take as usize as u64,
            get_tag: vw_str_get_tag as usize as u64,
            store_tag: vw_str_store_tag as usize as u64,
            size: 16,
            align_mask: 7,
            flags_extra: metadata::F_NON_POD,
            xi: metadata::MAX_XI,
        })
    })
}

def_val_type!(t_string, md_string, "Swift", "String", false, string_vwt());
def_val_type!(t_character, md_character, "Swift", "Character", false, string_vwt());
pub fn desc_string() -> u64 { t_string().0 }

// Substring = Slice<String> = { startIndex (8), endIndex (8), base: String (16) } = 32 bytes
extern "C" fn vw_substr_destroy(p: u64, _md: u64) { string_release(rd64(p + 16), rd64(p + 24)); }
extern "C" fn vw_substr_init_copy(d: u64, s: u64, _md: u64) -> u64 {
    string_retain(rd64(s + 16), rd64(s + 24));
    vw_substr_take(d, s, 0)
}
extern "C" fn vw_substr_assign_copy(d: u64, s: u64, _md: u64) -> u64 {
    string_retain(rd64(s + 16), rd64(s + 24));
    vw_substr_assign_take(d, s, 0)
}
extern "C" fn vw_substr_take(d: u64, s: u64, _md: u64) -> u64 {
    unsafe { std::ptr::copy(s as *const u8, d as *mut u8, 32) };
    d
}
extern "C" fn vw_substr_assign_take(d: u64, s: u64, _md: u64) -> u64 {
    let (o0, o1) = (rd64(d + 16), rd64(d + 24));
    unsafe { std::ptr::copy(s as *const u8, d as *mut u8, 32) };
    string_release(o0, o1);
    d
}
extern "C" fn vw_substr_get_tag(v: u64, empty: u32, _md: u64) -> u32 {
    metadata::get_tag_sp_generic(v, empty, 32, metadata::MAX_XI, &|p, n| str_xi_get(p + 16, n))
}
extern "C" fn vw_substr_store_tag(v: u64, which: u32, empty: u32, _md: u64) {
    metadata::store_tag_sp_generic(v, which, empty, 32, metadata::MAX_XI, &|p, t, n| str_xi_store(p + 16, t, n))
}
fn substr_vwt() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| {
        metadata::make_vwt(metadata::VwtSpec {
            copy: vw_substr_init_copy as usize as u64,
            destroy: vw_substr_destroy as usize as u64,
            assign_copy: vw_substr_assign_copy as usize as u64,
            take: vw_substr_take as usize as u64,
            assign_take: vw_substr_assign_take as usize as u64,
            get_tag: vw_substr_get_tag as usize as u64,
            store_tag: vw_substr_store_tag as usize as u64,
            size: 32,
            align_mask: 7,
            flags_extra: metadata::F_NON_POD | metadata::F_NON_INLINE,
            xi: metadata::MAX_XI,
        })
    })
}
def_val_type!(t_substring, md_substring, "Swift", "Substring", false, substr_vwt());

// ---------------------------------------------------------------- Generic stdlib containers

// ---- Real Darwin Swift 5 Optional<T> value witnesses ----

extern "C" fn vw_opt_destroy(p: u64, md: u64) {
    let elem = rd64(md + 16);
    if elem != 0 && metadata::vwt_get_tag_sp(elem, p, 1) == 0 {
        metadata::vwt_destroy(elem, p);
    }
}

extern "C" fn vw_opt_init_copy(dst: u64, src: u64, md: u64) -> u64 {
    let elem = rd64(md + 16);
    let opt_sz = metadata::size_of(md);
    let tag = if elem != 0 { metadata::vwt_get_tag_sp(elem, src, 1) } else { 1 };
    if std::env::var_os("OBUNTU_MAC_SWIFT_TRACE").is_some() && elem != 0 && opt_sz >= 80 {
        let fq = rd64(src);
        let (w0, w1, tn) = if fq >= 4096 && fq < 0x0000_7fff_ffff_0000 {
            let a = rd64(fq);
            let b = rd64(fq + 8);
            let t = if a >= 4096 && a < 0x0000_7fff_ffff_0000 { generic::type_name(a, true) } else { format!("bad_isa({a:#x})") };
            (a, b, t)
        } else {
            (0, 0, "null".into())
        };
        eprintln!("vw_opt_init_copy elem={} opt_sz={opt_sz} src={src:#x} fq={fq:#x} [fq]={w0:#x} ({tn}) [fq+8]={w1:#x} tag={tag}", generic::type_name(elem, true));
    }
    if elem != 0 && tag == 0 {
        metadata::vwt_init_with_copy(elem, dst, src);
        let elem_sz = metadata::size_of(elem);
        if opt_sz > elem_sz {
            unsafe { std::ptr::write_bytes((dst + elem_sz as u64) as *mut u8, 0, opt_sz - elem_sz) };
        }
    } else if dst != src && opt_sz > 0 && dst >= 0x1000 && src >= 0x1000 {
        unsafe { std::ptr::copy(src as *const u8, dst as *mut u8, opt_sz) };
    }
    dst
}

extern "C" fn vw_opt_assign_copy(dst: u64, src: u64, md: u64) -> u64 {
    if dst == src {
        return dst;
    }
    let elem = rd64(md + 16);
    let opt_sz = metadata::size_of(md);
    if elem == 0 {
        if opt_sz > 0 {
            unsafe { std::ptr::copy(src as *const u8, dst as *mut u8, opt_sz) };
        }
        return dst;
    }
    let dst_some = metadata::vwt_get_tag_sp(elem, dst, 1) == 0;
    let src_some = metadata::vwt_get_tag_sp(elem, src, 1) == 0;
    match (dst_some, src_some) {
        (true, true) => {
            metadata::vwt_assign_with_copy(elem, dst, src);
        }
        (true, false) => {
            metadata::vwt_destroy(elem, dst);
            if opt_sz > 0 {
                unsafe { std::ptr::copy(src as *const u8, dst as *mut u8, opt_sz) };
            }
        }
        (false, true) => {
            metadata::vwt_init_with_copy(elem, dst, src);
            let elem_sz = metadata::size_of(elem);
            if opt_sz > elem_sz {
                unsafe { std::ptr::write_bytes((dst + elem_sz as u64) as *mut u8, 0, opt_sz - elem_sz) };
            }
        }
        (false, false) => {
            if opt_sz > 0 {
                unsafe { std::ptr::copy(src as *const u8, dst as *mut u8, opt_sz) };
            }
        }
    }
    dst
}

extern "C" fn vw_opt_init_take(dst: u64, src: u64, md: u64) -> u64 {
    let elem = rd64(md + 16);
    let opt_sz = metadata::size_of(md);
    if elem != 0 && metadata::vwt_get_tag_sp(elem, src, 1) == 0 {
        metadata::vwt_init_with_take(elem, dst, src);
        let elem_sz = metadata::size_of(elem);
        if opt_sz > elem_sz {
            unsafe { std::ptr::write_bytes((dst + elem_sz as u64) as *mut u8, 0, opt_sz - elem_sz) };
        }
    } else if dst != src && opt_sz > 0 {
        unsafe { std::ptr::copy(src as *const u8, dst as *mut u8, opt_sz) };
    }
    dst
}

extern "C" fn vw_opt_assign_take(dst: u64, src: u64, md: u64) -> u64 {
    if dst == src {
        return dst;
    }
    let elem = rd64(md + 16);
    let opt_sz = metadata::size_of(md);
    if elem == 0 {
        if opt_sz > 0 {
            unsafe { std::ptr::copy(src as *const u8, dst as *mut u8, opt_sz) };
        }
        return dst;
    }
    let dst_some = metadata::vwt_get_tag_sp(elem, dst, 1) == 0;
    let src_some = metadata::vwt_get_tag_sp(elem, src, 1) == 0;
    match (dst_some, src_some) {
        (true, true) => {
            metadata::vwt_assign_with_take(elem, dst, src);
        }
        (true, false) => {
            metadata::vwt_destroy(elem, dst);
            if opt_sz > 0 {
                unsafe { std::ptr::copy(src as *const u8, dst as *mut u8, opt_sz) };
            }
        }
        (false, true) => {
            metadata::vwt_init_with_take(elem, dst, src);
            let elem_sz = metadata::size_of(elem);
            if opt_sz > elem_sz {
                unsafe { std::ptr::write_bytes((dst + elem_sz as u64) as *mut u8, 0, opt_sz - elem_sz) };
            }
        }
        (false, false) => {
            if opt_sz > 0 {
                unsafe { std::ptr::copy(src as *const u8, dst as *mut u8, opt_sz) };
            }
        }
    }
    dst
}

extern "C" fn vw_opt_get_tag_sp(val: u64, empty: u32, md: u64) -> u32 {
    let opt_vwt = metadata::vwt_of(md);
    let opt_sz = rd64(opt_vwt + metadata::VW_SIZE) as usize;
    let opt_xi = rd32(opt_vwt + metadata::VW_XI);
    let elem = rd64(md + 16);
    metadata::get_tag_sp_generic(val, empty, opt_sz, opt_xi, &|v, count| {
        if elem == 0 || count == 0 {
            return 0;
        }
        let t = metadata::vwt_get_tag_sp(elem, v, count.saturating_add(1));
        if t <= 1 { 0 } else { t - 1 }
    })
}

extern "C" fn vw_opt_store_tag_sp(val: u64, which: u32, empty: u32, md: u64) {
    let opt_vwt = metadata::vwt_of(md);
    let opt_sz = rd64(opt_vwt + metadata::VW_SIZE) as usize;
    let opt_xi = rd32(opt_vwt + metadata::VW_XI);
    let elem = rd64(md + 16);
    metadata::store_tag_sp_generic(val, which, empty, opt_sz, opt_xi, &|v, idx, count| {
        if elem != 0 {
            metadata::vwt_store_tag_sp(elem, v, idx.saturating_add(1), count.saturating_add(1));
        }
    });
}

extern "C" fn vw_opt_get_enum_tag(val: u64, md: u64) -> u32 {
    let elem = rd64(md + 16);
    if elem != 0 { metadata::vwt_get_tag_sp(elem, val, 1) } else { 0 }
}

extern "C" fn vw_opt_project_enum(_val: u64, _md: u64) {}

extern "C" fn vw_opt_inject_enum(val: u64, tag: u32, md: u64) {
    let elem = rd64(md + 16);
    if elem != 0 {
        metadata::vwt_store_tag_sp(elem, val, tag, 1);
    }
}

extern "C" fn complete_optional(md: u64, _ctx: u64, _pat: u64) -> generic::MetadataDependency {
    let elem = rd64(md + 16);
    if elem != 0 {
        generic::swift_checkMetadataState(0, elem);
        let new_vwt = arena::alloc(metadata::VWT_SIZE + 24, 16);
        metadata::write_vwt(new_vwt, metadata::VwtSpec {
            copy: vw_opt_init_copy as usize as u64,
            destroy: vw_opt_destroy as usize as u64,
            assign_copy: vw_opt_assign_copy as usize as u64,
            take: vw_opt_init_take as usize as u64,
            assign_take: vw_opt_assign_take as usize as u64,
            get_tag: vw_opt_get_tag_sp as usize as u64,
            store_tag: vw_opt_store_tag_sp as usize as u64,
            size: 0,
            align_mask: 0,
            flags_extra: metadata::F_HAS_ENUM_WITNESSES,
            xi: 0,
        });
        wr64(new_vwt + metadata::VW_GET_ENUM_TAG, vw_opt_get_enum_tag as usize as u64);
        wr64(new_vwt + metadata::VW_PROJECT_ENUM, vw_opt_project_enum as usize as u64);
        wr64(new_vwt + metadata::VW_INJECT_ENUM, vw_opt_inject_enum as usize as u64);
        wr64(md - 8, new_vwt);
        let vwt = metadata::vwt_of(elem);
        generic::swift_initEnumMetadataSinglePayload(md, 0, vwt + 64, 1);
    }
    generic::MetadataDependency { metadata: 0, required_state: 0 }
}

pub fn desc_optional() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        make_generic_value_desc("Swift", "Optional", true, 1, metadata::builtins().i64, complete_optional as *const () as u64)
    })
}

pub fn desc_array() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| make_generic_value_desc("Swift", "Array", false, 1, metadata::builtins().bridge, 0))
}

pub fn desc_contiguous_array() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| make_generic_value_desc("Swift", "ContiguousArray", false, 1, metadata::builtins().native, 0))
}

pub fn desc_dictionary() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| make_generic_value_desc("Swift", "Dictionary", false, 3, metadata::builtins().bridge, 0))
}

pub fn desc_set() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| make_generic_value_desc("Swift", "Set", false, 2, metadata::builtins().bridge, 0))
}

/// `_NativeDictionary<Key: Hashable, Value>`: one stored property, `_storage: __RawDictionaryStorage`
/// (a native Swift object reference). Key arguments: Key, Value, Key: Hashable.
pub fn desc_native_dictionary() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| make_generic_value_desc("Swift", "_NativeDictionary", false, 3, metadata::builtins().native, 0))
}

/// `_NativeSet<Element: Hashable>`: `_storage: __RawSetStorage`. Key arguments: Element, Element: Hashable.
pub fn desc_native_set() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| make_generic_value_desc("Swift", "_NativeSet", false, 2, metadata::builtins().native, 0))
}

#[cfg(test)]
pub fn desc_never_public() -> u64 {
    t_never().0
}

pub extern "C" fn ma_native_dictionary(req: u64, k: u64, v: u64, k_wt: u64) -> metadata::MetadataResponse {
    let k_wt = if k_wt == 0 && k != 0 { conformance::swift_conformsToProtocol2(k, proto_hashable()) } else { k_wt };
    let args = [k, v, k_wt];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, desc_native_dictionary())
}

pub extern "C" fn ma_native_set(req: u64, elem: u64, wt: u64) -> metadata::MetadataResponse {
    let wt = if wt == 0 && elem != 0 { conformance::swift_conformsToProtocol2(elem, proto_hashable()) } else { wt };
    let args = [elem, wt];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, desc_native_set())
}

// ---- Real Darwin Swift 5 Result<Success, Failure> value witnesses ----

#[inline]
fn result_payload_md(md: u64, tag: u32) -> u64 {
    if tag == 0 { rd64(md + 16) } else { rd64(md + 24) }
}

extern "C" fn vw_result_destroy(p: u64, md: u64) {
    let tag = generic::swift_getEnumCaseMultiPayload(p, md);
    let pty = result_payload_md(md, tag);
    if pty != 0 {
        metadata::vwt_destroy(pty, p);
    }
}

extern "C" fn vw_result_init_copy(dst: u64, src: u64, md: u64) -> u64 {
    let sz = metadata::size_of(md);
    if sz > 0 {
        unsafe { std::ptr::write_bytes(dst as *mut u8, 0, sz) };
    }
    let tag = generic::swift_getEnumCaseMultiPayload(src, md);
    let pty = result_payload_md(md, tag);
    if pty != 0 {
        metadata::vwt_init_with_copy(pty, dst, src);
    }
    generic::swift_storeEnumTagMultiPayload(dst, md, tag);
    dst
}

extern "C" fn vw_result_assign_copy(dst: u64, src: u64, md: u64) -> u64 {
    if dst == src {
        return dst;
    }
    vw_result_destroy(dst, md);
    vw_result_init_copy(dst, src, md)
}

extern "C" fn vw_result_init_take(dst: u64, src: u64, md: u64) -> u64 {
    if dst == src {
        return dst;
    }
    let sz = metadata::size_of(md);
    if sz > 0 {
        unsafe { std::ptr::write_bytes(dst as *mut u8, 0, sz) };
    }
    let tag = generic::swift_getEnumCaseMultiPayload(src, md);
    let pty = result_payload_md(md, tag);
    if pty != 0 {
        metadata::vwt_init_with_take(pty, dst, src);
    }
    generic::swift_storeEnumTagMultiPayload(dst, md, tag);
    dst
}

extern "C" fn vw_result_assign_take(dst: u64, src: u64, md: u64) -> u64 {
    if dst == src {
        return dst;
    }
    vw_result_destroy(dst, md);
    vw_result_init_take(dst, src, md)
}

extern "C" fn vw_result_project_enum(_val: u64, _md: u64) {}

extern "C" fn vw_result_inject_enum(val: u64, tag: u32, md: u64) {
    generic::swift_storeEnumTagMultiPayload(val, md, tag);
}

extern "C" fn complete_result(md: u64, _ctx: u64, _pat: u64) -> generic::MetadataDependency {
    let success_md = rd64(md + 16);
    let failure_md = rd64(md + 24);
    if success_md != 0 {
        generic::swift_checkMetadataState(0, success_md);
    }
    if failure_md != 0 {
        generic::swift_checkMetadataState(0, failure_md);
    }
    let new_vwt = arena::alloc(metadata::ENUM_VWT_SIZE, 16);
    metadata::write_vwt(new_vwt, metadata::VwtSpec {
        copy: vw_result_init_copy as usize as u64,
        destroy: vw_result_destroy as usize as u64,
        assign_copy: vw_result_assign_copy as usize as u64,
        take: vw_result_init_take as usize as u64,
        assign_take: vw_result_assign_take as usize as u64,
        get_tag: generic::swift_getMultiPayloadEnumTagSinglePayload as usize as u64,
        store_tag: generic::swift_storeMultiPayloadEnumTagSinglePayload as usize as u64,
        size: 0,
        align_mask: 0,
        flags_extra: metadata::F_HAS_ENUM_WITNESSES,
        xi: 0,
    });
    wr64(new_vwt + metadata::VW_GET_ENUM_TAG, generic::swift_getEnumCaseMultiPayload as usize as u64);
    wr64(new_vwt + metadata::VW_PROJECT_ENUM, vw_result_project_enum as usize as u64);
    wr64(new_vwt + metadata::VW_INJECT_ENUM, vw_result_inject_enum as usize as u64);
    wr64(md - 8, new_vwt);
    let empty_vwt = metadata::vwt_of(metadata::empty_tuple());
    let s_vwt = if success_md != 0 { metadata::vwt_of(success_md) } else { empty_vwt };
    let f_vwt = if failure_md != 0 { metadata::vwt_of(failure_md) } else { empty_vwt };
    let payload_tls = [s_vwt + 64, f_vwt + 64];
    generic::swift_initEnumMetadataMultiPayload(md, 0, 2, payload_tls.as_ptr() as u64);
    generic::MetadataDependency { metadata: 0, required_state: 0 }
}

pub fn desc_result() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        let d = make_generic_value_desc(
            "Swift",
            "Result",
            true,
            3,
            metadata::builtins().i64,
            complete_result as *const () as u64,
        );
        // 2 payload cases (.success, .failure), 0 empty cases.
        wr32(d + 20, 2);
        wr32(d + 24, 0);
        d
    })
}

pub fn md_result(success: u64, failure: u64, failure_err_wt: u64) -> u64 {
    let wt = if failure_err_wt == 0 && failure != 0 {
        conformance::swift_conformsToProtocol2(failure, proto_error())
    } else {
        failure_err_wt
    };
    let args = [success, failure, wt];
    generic::swift_getGenericMetadata(0, args.as_ptr() as u64, desc_result()).value
}

pub extern "C" fn ma_result(req: u64, success: u64, failure: u64, failure_err_wt: u64) -> metadata::MetadataResponse {
    let wt = if failure_err_wt == 0 && failure != 0 {
        conformance::swift_conformsToProtocol2(failure, proto_error())
    } else {
        failure_err_wt
    };
    let args = [success, failure, wt];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, desc_result())
}

pub fn desc_range() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| make_generic_value_desc("Swift", "Range", false, 1, metadata::make_vwt(metadata::pod_spec(16, 7)), 0))
}

pub fn desc_closed_range() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| make_generic_value_desc("Swift", "ClosedRange", false, 1, metadata::make_vwt(metadata::pod_spec(16, 7)), 0))
}

pub fn desc_unsafe_pointer() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| make_generic_value_desc("Swift", "UnsafePointer", false, 1, metadata::builtins().raw_ptr, 0))
}

pub fn desc_unsafe_mutable_pointer() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| make_generic_value_desc("Swift", "UnsafeMutablePointer", false, 1, metadata::builtins().raw_ptr, 0))
}

pub fn desc_unsafe_buffer_pointer() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| make_generic_value_desc("Swift", "UnsafeBufferPointer", false, 1, metadata::make_vwt(metadata::pod_spec(16, 7)), 0))
}

pub fn desc_unsafe_mutable_buffer_pointer() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| make_generic_value_desc("Swift", "UnsafeMutableBufferPointer", false, 1, metadata::make_vwt(metadata::pod_spec(16, 7)), 0))
}

/// `IndexingIterator<Elements: Collection> { _elements: Elements, _position: Elements.Index }`,
/// key arguments `(Elements, Elements: Collection)`.
pub fn desc_indexing_iterator() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| make_generic_struct_desc("Swift", "IndexingIterator", 2, 2, comp_indexing_iterator as usize as u64))
}

extern "C" fn comp_indexing_iterator(md: u64, _ctx: u64, _pat: u64) -> generic::MetadataDependency {
    let (elements, wt) = (rd64(md + 16), rd64(md + 24));
    let index = if wt >= 0x1000 {
        let base = desc::protocol_requirements_base(proto_collection());
        super::protocols::requirement("_$s5IndexSlTl")
            .map(|r| conformance::swift_getAssociatedTypeWitness(0, wt, elements, base, r).value)
            .unwrap_or(0)
    } else {
        0
    };
    let index = if index >= 0x1000 { index } else { md_int() };
    let tls = [metadata::vwt_of(elements) + 64, metadata::vwt_of(index) + 64];
    generic::swift_checkMetadataState(0, elements);
    generic::swift_initStructMetadata(md, 0, 2, tls.as_ptr() as u64, md + 32);
    generic::MetadataDependency { metadata: 0, required_state: 0 }
}

pub fn md_indexing_iterator(elements: u64) -> u64 {
    let args = [elements, conformance::swift_conformsToProtocol2(elements, proto_collection())];
    generic::swift_getGenericMetadata(0, args.as_ptr() as u64, desc_indexing_iterator()).value
}

pub extern "C" fn ma_indexing_iterator(req: u64, elements: u64, wt: u64) -> metadata::MetadataResponse {
    let wt = if wt >= 0x1000 { wt } else { conformance::swift_conformsToProtocol2(elements, proto_collection()) };
    let args = [elements, wt];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, desc_indexing_iterator())
}

extern "C" fn ma_generic1_desc<const TAG: u8>(req: u64, t: u64) -> metadata::MetadataResponse {
    let d = match TAG {
        0 => desc_range(),
        1 => desc_closed_range(),
        2 => desc_unsafe_pointer(),
        3 => desc_unsafe_mutable_pointer(),
        4 => desc_unsafe_buffer_pointer(),
        5 => desc_unsafe_mutable_buffer_pointer(),
        _ => return metadata::MetadataResponse { value: 0, state: metadata::STATE_COMPLETE },
    };
    let args = [t];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, d)
}

pub fn make_generic_conformance_desc(
    proto: u64,
    type_desc: u64,
    instantiator: extern "C" fn(u64, u64, u64),
) -> u64 {
    let nreq = desc::protocol_num_requirements(proto) as u16;
    let wt_words = 1 + nreq;
    let pattern = arena::alloc(wt_words as usize * 8, 8);
    let cd = arena::alloc(32, 8);
    arena::set_rel_indirect(cd, proto);
    arena::set_rel(cd + 4, type_desc);
    arena::set_rel(cd + 8, pattern);
    wr32(cd + 12, 1 << 17); // HasGenericWitnessTable
    abi::wr16(cd + 16, wt_words);
    abi::wr16(cd + 18, 1); // RequiresInstantiation
    arena::set_rel(cd + 20, instantiator as *const () as u64);
    arena::set_rel(cd + 24, 0);
    sections::register_conformance_descriptor(cd);
    cd
}

// Array<Element>.makeIterator() -> IndexingIterator<Array<Element>>
// f.self_ = *const Array<Element> (1-word storage), f.indirect = *mut IndexingIterator (16 bytes: { storage, pos })
extern "C" fn body_array_make_iter(f: &mut abi::Frame) {
    let storage = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    if storage != 0 && storage != empty_array_storage() {
        heap::swift_bridgeObjectRetain(storage);
    }
    if f.indirect >= 0x1000 {
        wr64(f.indirect, storage);
        wr64(f.indirect + 8, 0);
    }
}
crate::swift_entry!(obuntu_array_make_iter, body_array_make_iter);

// IndexingIterator<Elements>.next() -> Elements.Element?
// f.self_ = *mut IndexingIterator { storage/coll, pos }, f.indirect = *mut Optional<Element>, f.arg(0) = IndexingIterator<Elements> md
extern "C" fn body_indexing_iter_next(f: &mut abi::Frame) {
    let it = f.self_;
    let out = f.indirect;
    let it_md = f.arg(0);
    if it < 0x1000 || out < 0x1000 {
        return;
    }
    let ga = if it_md >= 0x1000 { generic::generic_args_ptr(it_md) } else { 0 };
    let coll_md = if ga != 0 { rd64(ga) } else { 0 };
    let coll_desc = if coll_md != 0 { generic::descriptor_of(coll_md) } else { 0 };

    if coll_md == md_string() {
        // String IndexingIterator: word0 = w0, word1 = byte offset? Handle UTF-8 cluster iteration cleanly.
        let s_ptr = rd64(it);
        let pos = rd64(it + 8) as usize;
        let s = if s_ptr >= 0x1000 {
            string_to_rust(rd64(s_ptr), rd64(s_ptr + 8))
        } else {
            String::new()
        };
        if pos < s.len() {
            let end = super::string_ext::cluster_end(&s, pos);
            let (w0, w1) = rust_to_string(&s[pos..end]);
            wr64(out, w0);
            wr64(out + 8, w1);
            metadata::vwt_store_tag_sp(md_character(), out, 0, 1);
            wr64(it + 8, end as u64);
        } else {
            metadata::vwt_store_tag_sp(md_character(), out, 1, 1);
        }
        return;
    }

    let elem_md = if coll_desc == desc_array() || coll_desc == desc_contiguous_array() {
        let cga = generic::generic_args_ptr(coll_md);
        if cga != 0 { rd64(cga) } else { 0 }
    } else if coll_desc == desc_set() {
        let cga = generic::generic_args_ptr(coll_md);
        if cga != 0 { rd64(cga) } else { 0 }
    } else {
        0
    };
    if elem_md == 0 {
        // Any other collection: walk it through its own Collection witnesses.
        let generic_next: extern "C" fn(&mut abi::Frame) = unsafe { std::mem::transmute(super::collections::indexing_next_body()) };
        generic_next(f);
        return;
    }

    let storage = rd64(it);
    let pos = rd64(it + 8) as usize;
    let count = array_count_of(storage);
    if pos < count {
        if heap::bridge_is_objc(storage) {
            let ns = heap::bridge_pointer(storage);
            let item = unsafe { crate::frameworks::objc::msg_send(ns, "objectAtIndex:", &[pos as u64]) };
            if !super::overlays::bridge_objc_to_value(item, out, elem_md) {
                heap::swift_unknownObjectRetain(item);
                wr64(out, item);
            }
        } else {
            let s = heap::bridge_pointer(storage);
            let stride = metadata::stride_of(elem_md);
            let src = array_storage_elems(s, elem_md) + (pos * stride) as u64;
            metadata::vwt_init_with_copy(elem_md, out, src);
        }
        metadata::vwt_store_tag_sp(elem_md, out, 0, 1);
        wr64(it + 8, (pos + 1) as u64);
    } else {
        metadata::vwt_store_tag_sp(elem_md, out, 1, 1);
    }
}
crate::swift_entry!(obuntu_indexing_iter_next, body_indexing_iter_next);

// Array Collection witnesses (startIndex, endIndex, index(after:), subscript, count)
extern "C" fn body_array_wt_start_index(f: &mut abi::Frame) {
    if f.indirect >= 0x1000 {
        wr64(f.indirect, 0);
    }
    f.ret1(0);
}
crate::swift_entry!(obuntu_array_wt_start_index, body_array_wt_start_index);

extern "C" fn body_array_wt_end_index(f: &mut abi::Frame) {
    let storage = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    let cnt = array_count_of(storage) as u64;
    if f.indirect >= 0x1000 {
        wr64(f.indirect, cnt);
    }
    f.ret1(cnt);
}
crate::swift_entry!(obuntu_array_wt_end_index, body_array_wt_end_index);

extern "C" fn body_array_wt_index_after(f: &mut abi::Frame) {
    let i = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { f.arg(0) };
    let next = i.wrapping_add(1);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, next);
    }
    f.ret1(next);
}
crate::swift_entry!(obuntu_array_wt_index_after, body_array_wt_index_after);

extern "C" fn body_array_wt_subscript(f: &mut abi::Frame) {
    let idx = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) as usize } else { f.arg(0) as usize };
    let arr_md = f.arg(1);
    let out = f.indirect;
    if f.self_ < 0x1000 || out < 0x1000 {
        return;
    }
    let ga = if arr_md >= 0x1000 { generic::generic_args_ptr(arr_md) } else { 0 };
    let elem_md = if ga != 0 { rd64(ga) } else { 0 };
    if elem_md == 0 {
        return;
    }
    let storage = rd64(f.self_);
    if idx < array_count_of(storage) {
        if heap::bridge_is_objc(storage) {
            let ns = heap::bridge_pointer(storage);
            let item = unsafe { crate::frameworks::objc::msg_send(ns, "objectAtIndex:", &[idx as u64]) };
            if !super::overlays::bridge_objc_to_value(item, out, elem_md) {
                heap::swift_unknownObjectRetain(item);
                wr64(out, item);
            }
        } else {
            let s = heap::bridge_pointer(storage);
            let stride = metadata::stride_of(elem_md);
            let src = array_storage_elems(s, elem_md) + (idx * stride) as u64;
            metadata::vwt_init_with_copy(elem_md, out, src);
        }
    }
}
crate::swift_entry!(obuntu_array_wt_subscript, body_array_wt_subscript);

// Set<Element>.makeIterator() -> converts Set elements into temporary Array storage for IndexingIterator
extern "C" fn body_set_make_iter(f: &mut abi::Frame) {
    let set_md = f.arg(0);
    let ga = if set_md >= 0x1000 { generic::generic_args_ptr(set_md) } else { 0 };
    let elem_md = if ga != 0 { rd64(ga) } else { 0 };
    let mut vals: Vec<u64> = Vec::new();
    let stride = if elem_md != 0 { metadata::stride_of(elem_md) } else { 8 };
    let mut raw_elems: Vec<u8> = Vec::new();
    if f.self_ >= 0x1000 && elem_md != 0 {
        let storage = rd64(f.self_);
        let count = if storage == 0 || storage == empty_set_singleton() {
            0
        } else if heap::bridge_is_objc(storage) {
            unsafe { crate::frameworks::objc::msg_send(heap::bridge_pointer(storage), "count", &[]) as usize }
        } else {
            let p = heap::bridge_pointer(storage);
            if p < 4096 { 0 } else { rd64(p + 16) as usize }
        };
        if count > 0 {
            let (arr_s, mut dst) = alloc_array_storage(elem_md, count, count);
            let mut copied = 0usize;
            if heap::bridge_is_objc(storage) {
                let all = unsafe { crate::frameworks::objc::msg_send(heap::bridge_pointer(storage), "allObjects", &[]) };
                let n = unsafe { crate::frameworks::objc::msg_send(all, "count", &[]) } as usize;
                for i in 0..n.min(count) {
                    let it = unsafe { crate::frameworks::objc::msg_send(all, "objectAtIndex:", &[i as u64]) };
                    if !super::overlays::bridge_objc_to_value(it, dst, elem_md) {
                        heap::swift_unknownObjectRetain(it);
                        wr64(dst, it);
                    }
                    dst += stride as u64;
                    copied += 1;
                }
            } else {
                let s = heap::bridge_pointer(storage);
                let buckets = 1usize << rd8(s + 32);
                let keys = rd64(s + 48);
                let words = s + 64;
                for b in 0..buckets {
                    if (rd64(words + ((b / 64) * 8) as u64) >> (b % 64)) & 1 != 0 && copied < count {
                        metadata::vwt_init_with_copy(elem_md, dst, keys + (b * stride) as u64);
                        dst += stride as u64;
                        copied += 1;
                    }
                }
            }
            wr64(arr_s + 16, copied as u64);
            if f.indirect >= 0x1000 {
                wr64(f.indirect, arr_s);
                wr64(f.indirect + 8, 0);
            }
            let _ = (&mut vals, &mut raw_elems);
            return;
        }
    }
    if f.indirect >= 0x1000 {
        wr64(f.indirect, empty_array_storage());
        wr64(f.indirect + 8, 0);
    }
}
crate::swift_entry!(obuntu_set_make_iter, body_set_make_iter);

extern "C" fn instantiate_indexing_iterator_st_wt(wt: u64, ty: u64, _inst_args: u64) {
    let ga = generic::generic_args_ptr(ty);
    let coll_md = if ga != 0 { rd64(ga) } else { 0 };
    let coll_desc = if coll_md != 0 { generic::descriptor_of(coll_md) } else { 0 };
    let elem_md = if coll_md == md_string() {
        md_character()
    } else if coll_desc == desc_array() || coll_desc == desc_contiguous_array() || coll_desc == desc_set() {
        let cga = generic::generic_args_ptr(coll_md);
        if cga != 0 { rd64(cga) } else { 0 }
    } else {
        let seq = conformance::swift_conformsToProtocol2(coll_md, proto_sequence());
        if seq != 0 { super::sequence::element_type(coll_md, seq) } else { 0 }
    };
    let proto = proto_iterator();
    let base = desc::protocol_requirements_start(proto);
    let set = |sym: &str, val: u64| {
        if let Some(req) = super::protocols::requirement(sym) {
            wr64(wt + 8 + (req - base), val);
        }
    };
    set("_$sSt4next7ElementQzSgyFTq", crate::entry_addr!(obuntu_indexing_iter_next));
    set("_$s7ElementStTl", elem_md);
}

fn cd_indexing_iterator_st() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        make_generic_conformance_desc(proto_iterator(), desc_indexing_iterator(), instantiate_indexing_iterator_st_wt)
    })
}

extern "C" fn instantiate_array_seq_wt(wt: u64, ty: u64, _inst_args: u64) {
    let ga = generic::generic_args_ptr(ty);
    let elem_md = if ga != 0 { rd64(ga) } else { 0 };
    let iter_md = md_indexing_iterator(ty);
    let iter_wt = conformance::swift_getWitnessTable(cd_indexing_iterator_st(), iter_md, 0);
    let proto = proto_sequence();
    let base = desc::protocol_requirements_start(proto);
    let set = |sym: &str, val: u64| {
        if let Some(req) = super::protocols::requirement(sym) {
            wr64(wt + 8 + (req - base), val);
        }
    };
    set("_$s7ElementSTTl", elem_md);
    set("_$sST12makeIterator0B0QzyFTq", crate::entry_addr!(obuntu_array_make_iter));
    set("_$s8IteratorSTTl", iter_md);
    set("_$sST8IteratorST_StTn", iter_wt);
}

fn cd_array_seq() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_generic_conformance_desc(proto_sequence(), desc_array(), instantiate_array_seq_wt))
}

fn cd_contiguous_array_seq() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_generic_conformance_desc(proto_sequence(), desc_contiguous_array(), instantiate_array_seq_wt))
}

extern "C" fn instantiate_set_seq_wt(wt: u64, ty: u64, _inst_args: u64) {
    let ga = generic::generic_args_ptr(ty);
    let elem_md = if ga != 0 { rd64(ga) } else { 0 };
    let iter_md = md_indexing_iterator(ty);
    let iter_wt = conformance::swift_getWitnessTable(cd_indexing_iterator_st(), iter_md, 0);
    let proto = proto_sequence();
    let base = desc::protocol_requirements_start(proto);
    let set = |sym: &str, val: u64| {
        if let Some(req) = super::protocols::requirement(sym) {
            wr64(wt + 8 + (req - base), val);
        }
    };
    set("_$s7ElementSTTl", elem_md);
    set("_$sST12makeIterator0B0QzyFTq", crate::entry_addr!(obuntu_set_make_iter));
    set("_$s8IteratorSTTl", iter_md);
    set("_$sST8IteratorST_StTn", iter_wt);
}

fn cd_set_seq() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_generic_conformance_desc(proto_sequence(), desc_set(), instantiate_set_seq_wt))
}

extern "C" fn instantiate_array_col_wt(wt: u64, ty: u64, _inst_args: u64) {
    let seq_wt = conformance::swift_getWitnessTable(cd_array_seq(), ty, 0);
    let proto = proto_collection();
    let base = desc::protocol_requirements_start(proto);
    let set = |sym: &str, val: u64| {
        if let Some(req) = super::protocols::requirement(sym) {
            wr64(wt + 8 + (req - base), val);
        }
    };
    set("_$sSlSTTb", seq_wt);
    set("_$s5IndexSlTl", md_int());
    set("_$s11SubSequenceSlTl", ty);
    set("_$sSl10startIndex0B0QzvgTq", crate::entry_addr!(obuntu_array_wt_start_index));
    set("_$sSl8endIndex0B0QzvgTq", crate::entry_addr!(obuntu_array_wt_end_index));
    set("_$sSly7ElementQz5IndexQzcigTq", crate::entry_addr!(obuntu_array_wt_subscript));
    set("_$sSl5index5after5IndexQzAD_tFTq", crate::entry_addr!(obuntu_array_wt_index_after));
    set("_$sSl5countSivgTq", crate::entry_addr!(obuntu_array_wt_end_index));
    set("_$sSl7isEmptySbvgTq", crate::entry_addr!(obuntu_col_is_empty));
    set("_$sSly11SubSequenceQzSny5IndexQzGcigTq", super::collections::array_range_get());
}

fn cd_array_col() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_generic_conformance_desc(proto_collection(), desc_array(), instantiate_array_col_wt))
}

fn cd_contiguous_array_col() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| make_generic_conformance_desc(proto_collection(), desc_contiguous_array(), instantiate_array_col_wt))
}

pub fn md_array(elem: u64) -> u64 {
    let args = [elem];
    generic::swift_getGenericMetadata(0, args.as_ptr() as u64, desc_array()).value
}
pub fn md_optional(elem: u64) -> u64 {
    let args = [elem];
    generic::swift_getGenericMetadata(0, args.as_ptr() as u64, desc_optional()).value
}
pub fn md_dictionary(key: u64, val: u64) -> u64 {
    let args = [key, val, hashable_wt_of(key)];
    generic::swift_getGenericMetadata(0, args.as_ptr() as u64, desc_dictionary()).value
}
pub fn md_set(elem: u64) -> u64 {
    let args = [elem, hashable_wt_of(elem)];
    generic::swift_getGenericMetadata(0, args.as_ptr() as u64, desc_set()).value
}

// Generic metadata accessors (`$sSaMa`, `$sSqMa`, `$sSDMa`, `$sShMa`, etc.)
pub extern "C" fn ma_optional(req: u64, elem: u64) -> metadata::MetadataResponse {
    let args = [elem];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, desc_optional())
}
pub extern "C" fn ma_array(req: u64, elem: u64) -> metadata::MetadataResponse {
    let args = [elem];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, desc_array())
}
pub extern "C" fn ma_contiguous_array(req: u64, elem: u64) -> metadata::MetadataResponse {
    let args = [elem];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, desc_contiguous_array())
}
pub extern "C" fn ma_dictionary(req: u64, k: u64, v: u64, k_wt: u64) -> metadata::MetadataResponse {
    let args = [k, v, k_wt];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, desc_dictionary())
}
pub extern "C" fn ma_set(req: u64, elem: u64, wt: u64) -> metadata::MetadataResponse {
    let args = [elem, wt];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, desc_set())
}
pub extern "C" fn ma_contiguous_array_storage(_req: u64, elem: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: array_storage_metadata_for(elem), state: metadata::STATE_COMPLETE }
}
pub extern "C" fn ma_contiguous_array_storage_base(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: array_storage_metadata_for(0), state: metadata::STATE_COMPLETE }
}
pub extern "C" fn ma_dictionary_storage(_req: u64, k: u64, v: u64) -> metadata::MetadataResponse {
    if v == 0 && std::env::var_os("OBUNTU_MAC_SWIFT_GUARD").is_some() {
        let kn = if k != 0 { generic::type_name(k, true) } else { "0".into() };
        eprintln!("  [ma_dictionary_storage] k={k:#x}({kn}) v=0! lr={:#x}", crate::rosetta::current_guest_lr());
    }
    metadata::MetadataResponse { value: dict_storage_metadata_for(k, v), state: metadata::STATE_COMPLETE }
}
pub extern "C" fn ma_set_storage(_req: u64, elem: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: set_storage_metadata_for(elem), state: metadata::STATE_COMPLETE }
}

// ---------------------------------------------------------------- Storage classes & empty singletons

extern "C" fn array_storage_destroy_body(f: &mut abi::Frame) {
    let obj = f.self_;
    let md = rd64(obj);
    let elem = rd64(md + 80);
    let count = rd64(obj + 16) as usize;
    if elem != 0 && count > 0 {
        let am = metadata::align_mask_of(elem).max(7);
        let elems_off = (32 + am) & !am;
        generic::swift_arrayDestroy(obj + elems_off as u64, count, elem);
    }
    heap::swift_deallocObject(obj, 0, 0);
}
crate::swift_entry!(obuntu_swift_array_storage_destroy, array_storage_destroy_body);

pub fn array_storage_metadata_for(elem: u64) -> u64 {
    static CACHE: OnceLock<Mutex<HashMap<u64, u64>>> = OnceLock::new();
    let mut g = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    if let Some(&m) = g.get(&elem) {
        return m;
    }
    let full = arena::alloc(16 + 96, 16);
    wr64(full, crate::entry_addr!(obuntu_swift_array_storage_destroy));
    wr64(full + 8, metadata::builtins().native);
    let md = full + 16;
    wr64(md, interop::swift_object_metaclass());
    wr64(md + 8, interop::swift_object_class());
    wr64(md + 32, 2);
    wr32(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING);
    wr32(md + 48, 32);
    wr32(md + 56, 112);
    wr32(md + 60, 16);
    wr64(md + 64, desc_contiguous_array_storage());
    wr64(md + 80, elem);
    g.insert(elem, md);
    md
}

pub fn desc_contiguous_array_storage() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        let m = module_desc("Swift");
        let d = arena::alloc(64, 8);
        wr32(d, desc::CK_CLASS | 0x80 | 0x40);
        arena::set_rel(d + 4, m);
        arena::set_rel(d + 8, arena::cstr("_ContiguousArrayStorage"));
        sections::register_type_descriptor(d);
        d
    })
}

pub fn desc_dictionary_storage() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        let m = module_desc("Swift");
        let d = arena::alloc(64, 8);
        wr32(d, desc::CK_CLASS | 0x80 | 0x40);
        arena::set_rel(d + 4, m);
        arena::set_rel(d + 8, arena::cstr("_DictionaryStorage"));
        sections::register_type_descriptor(d);
        d
    })
}

pub fn desc_set_storage() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        let m = module_desc("Swift");
        let d = arena::alloc(64, 8);
        wr32(d, desc::CK_CLASS | 0x80 | 0x40);
        arena::set_rel(d + 4, m);
        arena::set_rel(d + 8, arena::cstr("_SetStorage"));
        sections::register_type_descriptor(d);
        d
    })
}

/// Immortal empty singletons matching Darwin's `_swiftEmptyArrayStorage`,
/// `_swiftEmptyDictionarySingleton`, and `_swiftEmptySetSingleton`.
pub fn empty_array_storage() -> u64 {
    static S: OnceLock<u64> = OnceLock::new();
    *S.get_or_init(|| {
        let p = arena::alloc(64, 16);
        wr64(p, array_storage_metadata_for(0));
        wr64(p + 8, heap::IMMORTAL);
        wr64(p + 16, 0); // count
        wr64(p + 24, 0); // capacityAndFlags
        p
    })
}

pub fn empty_dict_singleton() -> u64 {
    static S: OnceLock<u64> = OnceLock::new();
    *S.get_or_init(|| {
        let p = arena::alloc(80, 16);
        wr64(p, dict_storage_metadata_for(0, 0));
        wr64(p + 8, heap::IMMORTAL);
        wr64(p + 16, 0); // count
        wr64(p + 24, 0); // capacity
        wr8(p + 32, 0); // scale
        p
    })
}

pub fn empty_set_singleton() -> u64 {
    static S: OnceLock<u64> = OnceLock::new();
    *S.get_or_init(|| {
        let p = arena::alloc(80, 16);
        wr64(p, set_storage_metadata_for(0));
        wr64(p + 8, heap::IMMORTAL);
        wr64(p + 16, 0); // count
        wr64(p + 24, 0); // capacity
        wr8(p + 32, 0); // scale
        p
    })
}

/// Allocate a `_ContiguousArrayStorage<elem>` with `count` elements and `capacity` slots.
/// Returns `(storage_obj, elements_ptr)`.
pub fn alloc_array_storage(elem: u64, count: usize, capacity: usize) -> (u64, u64) {
    let cap = capacity.max(count);
    if cap == 0 {
        let s = empty_array_storage();
        return (s, s + 32);
    }
    let stride = if elem != 0 { metadata::stride_of(elem) } else { 8 };
    let am = if elem != 0 { metadata::align_mask_of(elem).max(7) } else { 7 };
    let elems_off = (32 + am) & !am;
    let obj = heap::swift_allocObject(array_storage_metadata_for(elem), elems_off + cap * stride, am);
    wr64(obj + 16, count as u64);
    wr64(obj + 24, (cap as u64) << 1);
    (obj, obj + elems_off as u64)
}

/// Elements pointer of a `_ContiguousArrayStorage` object.
pub fn array_storage_elems(obj: u64, elem: u64) -> u64 {
    let am = if elem != 0 { metadata::align_mask_of(elem).max(7) } else { 7 };
    obj + ((32 + am) & !am) as u64
}

// Dictionary & Set storage (real open-addressing bitmap hash table matching Swift 5 ABI)
// Layout:
//   +0  isa
//   +8  refCounts
//   +16 count: usize
//   +24 capacity: usize
//   +32 scale: u8, +33 reservedScale: u8, +34 pad: u16, +36 age: i32
//   +40 seed: i64
//   +48 rawKeys: u64
//   +56 rawValues: u64 (dict only; 0 for set)
//   +64.. bitmap words (u64 each, ceil(bucketCount / 64) words)
//   followed by aligned keys array and aligned values array

fn dict_bucket_count(scale: u8) -> usize {
    if scale == 0 { 0 } else { 1usize << (scale as u32) }
}

fn dict_scale_for_capacity(cap: usize) -> u8 {
    if cap == 0 {
        return 0;
    }
    let mut buckets = 4usize;
    let mut scale = 2u8;
    // Max load factor 0.75
    while (buckets * 3) / 4 < cap && scale < 30 {
        buckets <<= 1;
        scale += 1;
    }
    scale
}

extern "C" fn dict_storage_destroy_body(f: &mut abi::Frame) {
    let obj = f.self_;
    let md = rd64(obj);
    let key_ty = rd64(md + 80);
    let val_ty = rd64(md + 88);
    let scale = rd8(obj + 32);
    let nbuckets = dict_bucket_count(scale);
    let raw_keys = rd64(obj + 48);
    let raw_vals = rd64(obj + 56);
    if nbuckets > 0 && raw_keys != 0 {
        let kstride = if key_ty != 0 { metadata::stride_of(key_ty) as u64 } else { 0 };
        let vstride = if val_ty != 0 { metadata::stride_of(val_ty) as u64 } else { 0 };
        for b in 0..nbuckets {
            let word = rd64(obj + 64 + ((b >> 6) as u64) * 8);
            if (word >> (b & 63)) & 1 != 0 {
                if key_ty != 0 {
                    metadata::vwt_destroy(key_ty, raw_keys + b as u64 * kstride);
                }
                if val_ty != 0 && raw_vals != 0 {
                    metadata::vwt_destroy(val_ty, raw_vals + b as u64 * vstride);
                }
            }
        }
    }
    heap::swift_deallocObject(obj, 0, 0);
}
crate::swift_entry!(obuntu_swift_dict_storage_destroy, dict_storage_destroy_body);

pub fn dict_storage_metadata_for(key: u64, val: u64) -> u64 {
    static CACHE: OnceLock<Mutex<HashMap<(u64, u64), u64>>> = OnceLock::new();
    let mut g = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    if let Some(&m) = g.get(&(key, val)) {
        return m;
    }
    let full = arena::alloc(16 + 104, 16);
    wr64(full, crate::entry_addr!(obuntu_swift_dict_storage_destroy));
    wr64(full + 8, metadata::builtins().native);
    let md = full + 16;
    wr64(md, interop::swift_object_metaclass());
    wr64(md + 8, interop::swift_object_class());
    wr64(md + 32, 2);
    wr32(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING);
    wr32(md + 48, 64);
    wr32(md + 56, 120);
    wr32(md + 60, 16);
    wr64(md + 64, desc_dictionary_storage());
    wr64(md + 80, key);
    wr64(md + 88, val);
    g.insert((key, val), md);
    md
}

pub fn set_storage_metadata_for(elem: u64) -> u64 {
    dict_storage_metadata_for(elem, 0)
}

pub fn alloc_dict_storage(key_ty: u64, val_ty: u64, min_cap: usize) -> u64 {
    alloc_dict_storage_ex(key_ty, val_ty, min_cap, val_ty == 0)
}

pub fn alloc_dict_storage_ex(key_ty: u64, val_ty: u64, min_cap: usize, is_set: bool) -> u64 {
    if min_cap == 0 {
        return if is_set { empty_set_singleton() } else { empty_dict_singleton() };
    }
    let scale = dict_scale_for_capacity(min_cap);
    alloc_dict_storage_with_scale(key_ty, val_ty, scale, 0, 0x736f_6d65_7073_6575u64, is_set)
}

#[inline]
fn clear_hash_bitmap(obj: u64, nbuckets: usize) {
    let words = (nbuckets + 63) / 64;
    for w in 0..words as u64 {
        wr64(obj + 64 + w * 8, 0);
    }
    // Swift's inlined `_HashTable` hole search (`bics` + `rbit`/`clz`) requires unused
    // trailing bits (`nbuckets..64`) in the bitmap word of small tables (`scale < 6`)
    // to be set to 1 so linear probing wraps around instead of stepping past `nbuckets`.
    if nbuckets > 0 && nbuckets < 64 {
        wr64(obj + 64, !0u64 << nbuckets);
    }
}

pub fn alloc_dict_storage_with_scale(key_ty: u64, val_ty: u64, scale: u8, age: u32, seed: u64, is_set: bool) -> u64 {
    if scale == 0 {
        return if is_set { empty_set_singleton() } else { empty_dict_singleton() };
    }
    if !is_set && val_ty == 0 && std::env::var_os("OBUNTU_MAC_SWIFT_GUARD").is_some() {
        let kn = if key_ty != 0 { generic::type_name(key_ty, true) } else { "0".into() };
        eprintln!("!!! alloc_dict_storage_with_scale(!is_set, val_ty=0!) key={kn} scale={scale} !!!");
    }
    let nbuckets = dict_bucket_count(scale);
    let cap = (nbuckets * 3) / 4;
    let bitmap_words = (nbuckets + 63) / 64;
    let kstride = if key_ty != 0 { metadata::stride_of(key_ty).max(1) } else { 8 };
    let kam = if key_ty != 0 { metadata::align_mask_of(key_ty) } else { 7 };
    let vstride = if is_set { 0 } else if val_ty != 0 { metadata::stride_of(val_ty).max(1) } else { 8 };
    let vam = if is_set { 0 } else if val_ty != 0 { metadata::align_mask_of(val_ty) } else { 7 };

    let keys_off = (64 + bitmap_words * 8 + kam) & !kam;
    let vals_off = if is_set { keys_off + nbuckets * kstride } else { (keys_off + nbuckets * kstride + vam) & !vam };
    let total = vals_off + nbuckets * vstride;
    let obj_align = kam.max(vam).max(7);
    let obj = heap::swift_allocObject(dict_storage_metadata_for(key_ty, if is_set { 0 } else { val_ty }), total, obj_align);
    if std::env::var_os("OBUNTU_MAC_SWIFT_TRACE").is_some() {
        let kn = if key_ty != 0 { generic::type_name(key_ty, true) } else { "0".into() };
        let vn = if val_ty != 0 { generic::type_name(val_ty, true) } else { "0".into() };
        if kn.contains("Factory") || vn.contains("Factory") || key_ty == 0 || (!is_set && val_ty == 0) {
            eprintln!("dict_storage alloc obj={obj:#x} scale={scale} nb={nbuckets} k={kn}(s={kstride}) v={vn}(s={vstride}) total={total}");
        }
    }
    unsafe { std::ptr::write_bytes((obj + 16) as *mut u8, 0, total - 16) };
    wr64(obj + 16, 0); // count
    wr64(obj + 24, cap as u64);
    wr8(obj + 32, scale);
    wr8(obj + 33, scale);
    wr32(obj + 36, age);
    wr64(obj + 40, seed);
    wr64(obj + 48, obj + keys_off as u64);
    wr64(obj + 56, if !is_set { obj + vals_off as u64 } else { 0 });
    clear_hash_bitmap(obj, nbuckets);
    obj
}

/// Insert `(key_ptr, val_ptr)` (moving or copying) into a `_DictionaryStorage` using SipHash-1-3.
pub fn dict_storage_insert(obj: u64, key_ty: u64, val_ty: u64, key_ptr: u64, val_ptr: u64, hash_val: u64, take: bool) {
    let scale = rd8(obj + 32);
    let nbuckets = dict_bucket_count(scale);
    if nbuckets == 0 {
        return;
    }
    let mask = nbuckets - 1;
    let raw_keys = rd64(obj + 48);
    let raw_vals = rd64(obj + 56);
    let kstride = metadata::stride_of(key_ty) as u64;
    let vstride = if val_ty != 0 { metadata::stride_of(val_ty) as u64 } else { 0 };
    let mut b = (hash_val as usize) & mask;
    for _ in 0..nbuckets {
        let waddr = obj + 64 + ((b >> 6) as u64) * 8;
        let word = rd64(waddr);
        let bit = 1u64 << (b & 63);
        if word & bit == 0 {
            wr64(waddr, word | bit);
            if take {
                metadata::vwt_init_with_take(key_ty, raw_keys + b as u64 * kstride, key_ptr);
                if val_ty != 0 && raw_vals != 0 && val_ptr != 0 {
                    metadata::vwt_init_with_take(val_ty, raw_vals + b as u64 * vstride, val_ptr);
                }
            } else {
                metadata::vwt_init_with_copy(key_ty, raw_keys + b as u64 * kstride, key_ptr);
                if val_ty != 0 && raw_vals != 0 && val_ptr != 0 {
                    metadata::vwt_init_with_copy(val_ty, raw_vals + b as u64 * vstride, val_ptr);
                }
            }
            wr64(obj + 16, rd64(obj + 16) + 1);
            return;
        }
        b = (b + 1) & mask;
    }
}

// ---------------------------------------------------------------- SipHash-1-3 (Swift.Hasher)
//
// Swift's `Hasher` struct is 64 bytes (4 * u64 SipHash state + tail buffer + byte count).
// State layout:
//   +0  v0: u64
//   +8  v1: u64
//   +16 v2: u64
//   +24 v3: u64
//   +32 tail: u64 (pending bytes)
//   +40 tail_len: u64 (0..7)
//   +48 total_len: u64

#[inline]
fn sip_round(v0: &mut u64, v1: &mut u64, v2: &mut u64, v3: &mut u64) {
    *v0 = v0.wrapping_add(*v1);
    *v1 = v1.rotate_left(13);
    *v1 ^= *v0;
    *v0 = v0.rotate_left(32);
    *v2 = v2.wrapping_add(*v3);
    *v3 = v3.rotate_left(16);
    *v3 ^= *v2;
    *v0 = v0.wrapping_add(*v3);
    *v3 = v3.rotate_left(21);
    *v3 ^= *v0;
    *v2 = v2.wrapping_add(*v1);
    *v1 = v1.rotate_left(17);
    *v1 ^= *v2;
    *v2 = v2.rotate_left(32);
}

pub fn siphash13(seed: u64, bytes: &[u8]) -> u64 {
    let k0 = seed;
    let k1 = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x517c_c1b7_2722_0a95;
    let mut v0 = 0x736f_6d65_7073_6575u64 ^ k0;
    let mut v1 = 0x646f_7261_6e64_6f6du64 ^ k1;
    let mut v2 = 0x6c79_6765_6e65_7261u64 ^ k0;
    let mut v3 = 0x7465_6462_7974_6573u64 ^ k1;

    let mut i = 0usize;
    while i + 8 <= bytes.len() {
        let m = u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        v3 ^= m;
        sip_round(&mut v0, &mut v1, &mut v2, &mut v3);
        v0 ^= m;
        i += 8;
    }
    let mut last = ((bytes.len() & 0xff) as u64) << 56;
    for (j, &b) in bytes[i..].iter().enumerate() {
        last |= (b as u64) << (8 * j);
    }
    v3 ^= last;
    sip_round(&mut v0, &mut v1, &mut v2, &mut v3);
    v0 ^= last;
    v2 ^= 0xff;
    sip_round(&mut v0, &mut v1, &mut v2, &mut v3);
    sip_round(&mut v0, &mut v1, &mut v2, &mut v3);
    sip_round(&mut v0, &mut v1, &mut v2, &mut v3);
    v0 ^ v1 ^ v2 ^ v3
}

pub fn hasher_init(dst: u64, seed: u64) {
    let k0 = seed;
    let k1 = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x517c_c1b7_2722_0a95;
    wr64(dst, 0x736f_6d65_7073_6575u64 ^ k0);
    wr64(dst + 8, 0x646f_7261_6e64_6f6du64 ^ k1);
    wr64(dst + 16, 0x6c79_6765_6e65_7261u64 ^ k0);
    wr64(dst + 24, 0x7465_6462_7974_6573u64 ^ k1);
    wr64(dst + 32, 0);
    wr64(dst + 40, 0);
    wr64(dst + 48, 0);
    wr64(dst + 56, 0);
}

pub fn hasher_combine_bytes(h: u64, bytes: &[u8]) {
    if h == 0 || bytes.is_empty() {
        return;
    }
    let mut v0 = rd64(h);
    let mut v1 = rd64(h + 8);
    let mut v2 = rd64(h + 16);
    let mut v3 = rd64(h + 24);
    let mut tail = rd64(h + 32);
    let mut tlen = rd64(h + 40) as usize;
    let mut total = rd64(h + 48);

    for &b in bytes {
        tail |= (b as u64) << (tlen * 8);
        tlen += 1;
        total = total.wrapping_add(1);
        if tlen == 8 {
            v3 ^= tail;
            sip_round(&mut v0, &mut v1, &mut v2, &mut v3);
            v0 ^= tail;
            tail = 0;
            tlen = 0;
        }
    }
    wr64(h, v0);
    wr64(h + 8, v1);
    wr64(h + 16, v2);
    wr64(h + 24, v3);
    wr64(h + 32, tail);
    wr64(h + 40, tlen as u64);
    wr64(h + 48, total);
}

pub fn hasher_combine_u64(h: u64, v: u64) {
    hasher_combine_bytes(h, &v.to_le_bytes());
}

pub fn hasher_finalize(h: u64) -> u64 {
    if h == 0 {
        return 0;
    }
    let mut v0 = rd64(h);
    let mut v1 = rd64(h + 8);
    let mut v2 = rd64(h + 16);
    let mut v3 = rd64(h + 24);
    let tail = rd64(h + 32);
    let total = rd64(h + 48);
    let last = tail | ((total & 0xff) << 56);
    v3 ^= last;
    sip_round(&mut v0, &mut v1, &mut v2, &mut v3);
    v0 ^= last;
    v2 ^= 0xff;
    sip_round(&mut v0, &mut v1, &mut v2, &mut v3);
    sip_round(&mut v0, &mut v1, &mut v2, &mut v3);
    sip_round(&mut v0, &mut v1, &mut v2, &mut v3);
    v0 ^ v1 ^ v2 ^ v3
}

// ---------------------------------------------------------------- swiftcc stdlib entry points

// Hasher.init(_seed:) -> indirect in rax (f.indirect), seed in rdi (f.arg(0))
extern "C" fn body_hasher_init_seed(f: &mut abi::Frame) {
    let dst = if f.indirect != 0 { f.indirect } else { f.arg(0) };
    let seed = if f.indirect != 0 { f.arg(0) } else { f.arg(1) };
    hasher_init(dst, seed);
}
crate::swift_entry!(obuntu_hasher_init_seed, body_hasher_init_seed);

// Hasher._combine(_ value: UInt) (mutating self in r13, value in rdi)
extern "C" fn body_hasher_combine_uint(f: &mut abi::Frame) {
    hasher_combine_u64(f.self_, f.arg(0));
}
crate::swift_entry!(obuntu_hasher_combine_uint, body_hasher_combine_uint);

// Hasher._combine(_ value: UInt8)
extern "C" fn body_hasher_combine_u8(f: &mut abi::Frame) {
    hasher_combine_bytes(f.self_, &[f.arg(0) as u8]);
}
crate::swift_entry!(obuntu_hasher_combine_u8, body_hasher_combine_u8);

// Hasher._combine(_ value: UInt32)
extern "C" fn body_hasher_combine_u32(f: &mut abi::Frame) {
    hasher_combine_bytes(f.self_, &(f.arg(0) as u32).to_le_bytes());
}
crate::swift_entry!(obuntu_hasher_combine_u32, body_hasher_combine_u32);

// Hasher._combine(bytes: UnsafeRawBufferPointer)
// Swift 5 UnsafeRawBufferPointer (`SW`) is `(start: UnsafeRawPointer?, end: UnsafeRawPointer?)`
// in (arg0, arg1), NOT `(base, count)`!
fn raw_buf_slice<'a>(start: u64, end: u64) -> &'a [u8] {
    if start == 0 || end <= start {
        return &[];
    }
    let len = (end - start) as usize;
    unsafe { std::slice::from_raw_parts(start as *const u8, len.min(64 << 20)) }
}

extern "C" fn body_hasher_combine_bytes(f: &mut abi::Frame) {
    let sl = raw_buf_slice(f.arg(0), f.arg(1));
    if !sl.is_empty() {
        hasher_combine_bytes(f.self_, sl);
    }
}
crate::swift_entry!(obuntu_hasher_combine_bytes, body_hasher_combine_bytes);

// Hasher._finalize() -> Int (mutating self in r13)
extern "C" fn body_hasher_finalize(f: &mut abi::Frame) {
    f.ret1(hasher_finalize(f.self_));
}
crate::swift_entry!(obuntu_hasher_finalize, body_hasher_finalize);

extern "C" fn body_hasher_combine_bytes_cnt(f: &mut abi::Frame) {
    let val = f.arg(0);
    let cnt = (f.arg(1) as usize).min(8);
    let bytes = val.to_le_bytes();
    hasher_combine_bytes(f.self_, &bytes[..cnt]);
}
crate::swift_entry!(obuntu_hasher_combine_bytes_cnt, body_hasher_combine_bytes_cnt);

fn hasher_one_shot(seed: u64, bytes: &[u8]) -> u64 {
    let mut state = [0u64; 8];
    let p = state.as_mut_ptr() as u64;
    let k0 = seed ^ 0x736f_6d65_7073_6575u64;
    let k1 = seed.rotate_left(32) ^ 0x646f_7261_6e64_6f6du64;
    wr64(p, k0);
    wr64(p + 8, k1);
    wr64(p + 16, seed ^ 0x6c79_6765_6e65_7261u64);
    wr64(p + 24, seed.rotate_left(32) ^ 0x7465_6462_7974_6573u64);
    hasher_combine_bytes(p, bytes);
    hasher_finalize(p)
}

extern "C" fn body_hasher_hash_u64(f: &mut abi::Frame) {
    f.ret1(hasher_one_shot(f.arg(0), &f.arg(1).to_le_bytes()));
}
crate::swift_entry!(obuntu_hasher_hash_u64, body_hasher_hash_u64);

extern "C" fn body_hasher_hash_u32(f: &mut abi::Frame) {
    f.ret1(hasher_one_shot(f.arg(0), &(f.arg(1) as u32).to_le_bytes()));
}
crate::swift_entry!(obuntu_hasher_hash_u32, body_hasher_hash_u32);

extern "C" fn body_hasher_hash_u8(f: &mut abi::Frame) {
    f.ret1(hasher_one_shot(f.arg(0), &[f.arg(1) as u8]));
}
crate::swift_entry!(obuntu_hasher_hash_u8, body_hasher_hash_u8);

extern "C" fn body_hasher_hash_bytes_cnt(f: &mut abi::Frame) {
    let cnt = (f.arg(2) as usize).min(8);
    let b = f.arg(1).to_le_bytes();
    f.ret1(hasher_one_shot(f.arg(0), &b[..cnt]));
}
crate::swift_entry!(obuntu_hasher_hash_bytes_cnt, body_hasher_hash_bytes_cnt);

extern "C" fn body_hasher_hash_raw_buf(f: &mut abi::Frame) {
    let slice = raw_buf_slice(f.arg(1), f.arg(2));
    f.ret1(hasher_one_shot(f.arg(0), slice));
}
crate::swift_entry!(obuntu_hasher_hash_raw_buf, body_hasher_hash_raw_buf);

// String.append(_ other: String) -> self pointer in r13, other in (rdi, rsi)
extern "C" fn body_string_append(f: &mut abi::Frame) {
    let sp = f.self_;
    let (a0, a1) = (rd64(sp), rd64(sp + 8));
    let mut s = string_to_rust(a0, a1);
    s.push_str(&string_to_rust(f.arg(0), f.arg(1)));
    let (n0, n1) = rust_to_string(&s);
    string_release(a0, a1);
    wr64(sp, n0);
    wr64(sp + 8, n1);
}
crate::swift_entry!(obuntu_string_append, body_string_append);

// _StringGuts.grow(_ minCapacity: Int) -> self pointer in r13, minCapacity in rdi
extern "C" fn body_string_grow(f: &mut abi::Frame) {
    let sp = f.self_;
    let (a0, a1) = (rd64(sp), rd64(sp + 8));
    let s = string_to_rust(a0, a1);
    let cap = (f.arg(0) as usize).max(s.len() + 1).next_power_of_two().max(32);
    let obj = heap::swift_allocObject(string_storage_metadata(), 32 + cap, 7);
    let b = s.as_bytes();
    let is_ascii = b.iter().all(|&c| c < 0x80);
    let mut flags = (b.len() as u64) | (1u64 << 61) | (1u64 << 60);
    if is_ascii {
        flags |= (1u64 << 63) | (1u64 << 62);
    }
    wr64(obj + 16, cap as u64);
    wr64(obj + 24, flags);
    unsafe {
        std::ptr::copy_nonoverlapping(b.as_ptr(), (obj + 32) as *mut u8, b.len());
        wr8(obj + 32 + b.len() as u64, 0);
    }
    string_release(a0, a1);
    wr64(sp, flags);
    wr64(sp + 8, obj);
}
crate::swift_entry!(obuntu_string_grow, body_string_grow);

// _stringCompareWithSmolCheck(lhs: (rdi, rsi), rhs: (rdx, rcx), expecting: r8) -> Bool
// _StringComparisonResult: 0 = equal, 1 = less
extern "C" fn body_string_compare(f: &mut abi::Frame) {
    let a = string_to_rust(f.arg(0), f.arg(1));
    let b = string_to_rust(f.arg(2), f.arg(3));
    let expecting = f.arg(4) & 0xff;
    let order = compare_strings(&a, &b);
    f.ret1(if expecting == 0 { order.is_eq() } else { order.is_lt() } as u64);
}
crate::swift_entry!(obuntu_string_compare, body_string_compare);

// String.hash(into hasher: inout Hasher) -> hasher in rdi, self in (rsi, rdx) or r13?
// Value-type non-mutating method passes self in (rdi, rsi) after args? Wait: in Swift ABI,
// `String.hash(into:)` takes `hasher` in rdi, self in (rsi, rdx) (direct value parameters)!
extern "C" fn body_string_hash_into(f: &mut abi::Frame) {
    let hasher = f.arg(0);
    let s = string_to_rust(f.arg(1), f.arg(2));
    hasher_combine_bytes(hasher, s.as_bytes());
    hasher_combine_bytes(hasher, &[0xff]);
}
crate::swift_entry!(obuntu_string_hash_into, body_string_hash_into);

// Pointer / ObjectIdentifier Hashable (1-word value types: self in arg(0) for hashValue,
// hasher in arg(0) + self in arg(1) for hash(into:)).
extern "C" fn body_ptr_hash_value(f: &mut abi::Frame) {
    let val = f.arg(0);
    let mut h = [0u64; 8];
    let hp = h.as_mut_ptr() as u64;
    hasher_init(hp, 0);
    hasher_combine_bytes(hp, &val.to_le_bytes());
    f.ret1(hasher_finalize(hp));
}
crate::swift_entry!(obuntu_ptr_hash_value, body_ptr_hash_value);

extern "C" fn body_ptr_hash_into(f: &mut abi::Frame) {
    let hasher = f.arg(0);
    let val = f.arg(1);
    hasher_combine_bytes(hasher, &val.to_le_bytes());
}
crate::swift_entry!(obuntu_ptr_hash_into, body_ptr_hash_into);

// String.hashValue getter -> self in (rdi, rsi)
extern "C" fn body_string_hash_value(f: &mut abi::Frame) {
    let s = string_to_rust(f.arg(0), f.arg(1));
    let mut h = [0u64; 8];
    let hp = h.as_mut_ptr() as u64;
    hasher_init(hp, 0);
    hasher_combine_bytes(hp, s.as_bytes());
    hasher_combine_bytes(hp, &[0xff]);
    f.ret1(hasher_finalize(hp));
}
crate::swift_entry!(obuntu_string_hash_value, body_string_hash_value);

// String._uncheckedFromUTF8(_ buf: UnsafeBufferPointer<UInt8>) -> String (rdi=ptr, rsi=count)
extern "C" fn body_string_from_utf8(f: &mut abi::Frame) {
    let ptr = f.arg(0);
    let len = f.arg(1) as usize;
    let s = if ptr != 0 && len > 0 {
        let sl = unsafe { std::slice::from_raw_parts(ptr as *const u8, len.min(64 << 20)) };
        String::from_utf8_lossy(sl).into_owned()
    } else {
        String::new()
    };
    let (w0, w1) = rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_string_from_utf8, body_string_from_utf8);

// String.count -> Int (number of extended grapheme clusters; for ASCII/BMP fast path)
extern "C" fn body_string_count(f: &mut abi::Frame) {
    let s = string_to_rust(f.arg(0), f.arg(1));
    f.ret1(grapheme_count(&s) as u64);
}
crate::swift_entry!(obuntu_string_count, body_string_count);

/// Count Unicode extended grapheme clusters (handles combining marks, CRLF, ZWJ sequences, regional indicators).
pub fn grapheme_count(s: &str) -> usize {
    if s.is_ascii() {
        let b = s.as_bytes();
        let mut count = 0usize;
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'\r' && i + 1 < b.len() && b[i + 1] == b'\n' {
                i += 2;
            } else {
                i += 1;
            }
            count += 1;
        }
        return count;
    }
    let (mut count, mut at) = (0usize, 0);
    while at < s.len() {
        at = super::string_ext::cluster_end(s, at);
        count += 1;
    }
    count
}

// String.lowercased() -> String
extern "C" fn body_string_lowercased(f: &mut abi::Frame) {
    let s = string_to_rust(f.arg(0), f.arg(1)).to_lowercase();
    let (w0, w1) = rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_string_lowercased, body_string_lowercased);

// String.uppercased() -> String
extern "C" fn body_string_uppercased(f: &mut abi::Frame) {
    let s = string_to_rust(f.arg(0), f.arg(1)).to_uppercase();
    let (w0, w1) = rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_string_uppercased, body_string_uppercased);

// String.init(repeating: String, count: Int) -> (rdi, rsi) = repeated, rdx = count
extern "C" fn body_string_repeating(f: &mut abi::Frame) {
    let unit = string_to_rust(f.arg(0), f.arg(1));
    let count = (f.arg(2) as isize).max(0) as usize;
    let s = unit.repeat(count);
    let (w0, w1) = rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_string_repeating, body_string_repeating);

// String.utf8CString -> ContiguousArray<Int8>
extern "C" fn body_string_utf8_cstr(f: &mut abi::Frame) {
    let s = string_to_rust(f.arg(0), f.arg(1));
    let b = s.as_bytes();
    let (storage, elems) = alloc_array_storage(md_int8(), b.len() + 1, b.len() + 1);
    unsafe {
        std::ptr::copy_nonoverlapping(b.as_ptr(), elems as *mut u8, b.len());
        wr8(elems + b.len() as u64, 0);
    }
    f.ret1(storage);
}
crate::swift_entry!(obuntu_string_utf8_cstr, body_string_utf8_cstr);

// String.init<Subject>(describing instance: Subject) -> rdi = value ptr, rsi = metadata
extern "C" fn body_string_describing(f: &mut abi::Frame) {
    let val = f.arg(0);
    let md = f.arg(1);
    let text = describe_value(val, md);
    let (w0, w1) = rust_to_string(&text);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_string_describing, body_string_describing);

pub fn describe_value(val: u64, md: u64) -> String {
    if val == 0 || md == 0 {
        return String::new();
    }
    if md == md_string() || md == md_character() {
        return string_to_rust(rd64(val), rd64(val + 8));
    }
    if md == md_int() || md == md_int64() {
        return (rd64(val) as i64).to_string();
    }
    if md == md_int32() {
        return (rd32(val) as i32).to_string();
    }
    if md == md_uint() || md == md_uint64() {
        return rd64(val).to_string();
    }
    if md == md_uint32() {
        return rd32(val).to_string();
    }
    if md == md_uint8() {
        return rd8(val).to_string();
    }
    if md == md_bool() {
        return if rd8(val) != 0 { "true" } else { "false" }.to_string();
    }
    if md == md_double() {
        return f64::from_bits(rd64(val)).to_string();
    }
    if md == md_float() {
        return f32::from_bits(rd32(val)).to_string();
    }
    if matches!(metadata::kind(md), metadata::K_CLASS | metadata::K_OBJC_WRAPPER) {
        let obj = rd64(val);
        if obj != 0 {
            let desc_ns = unsafe { crate::frameworks::objc::msg_send(obj, "description", &[]) };
            if desc_ns != 0 {
                if let Some(s) = crate::frameworks::corefoundation::cf::bridge::str_text(desc_ns as *const std::ffi::c_void) {
                    return s;
                }
            }
        }
    }
    generic::type_name(md, false)
}

// _StringObject.sharedUTF8 -> (ptr, count)
extern "C" fn body_string_shared_utf8(f: &mut abi::Frame) {
    let w0 = f.arg(0);
    let w1 = f.arg(1);
    if let Some((p, n)) = string_utf8_ptr_len(w0, w1) {
        f.ret2(p, n as u64);
    } else {
        let s = string_to_rust(w0, w1);
        let p = arena::bytes(s.as_bytes());
        f.ret2(p, s.len() as u64);
    }
}
crate::swift_entry!(obuntu_string_shared_utf8, body_string_shared_utf8);

// String.hasPrefix(_ prefix: String) -> Bool
extern "C" fn body_string_has_prefix(f: &mut abi::Frame) {
    let pre = string_to_rust(f.arg(0), f.arg(1));
    let s = string_to_rust(f.arg(2), f.arg(3));
    f.ret1(s.starts_with(&pre) as u64);
}
crate::swift_entry!(obuntu_string_has_prefix, body_string_has_prefix);

// String.hasSuffix(_ suffix: String) -> Bool
extern "C" fn body_string_has_suffix(f: &mut abi::Frame) {
    let suf = string_to_rust(f.arg(0), f.arg(1));
    let s = string_to_rust(f.arg(2), f.arg(3));
    f.ret1(s.ends_with(&suf) as u64);
}
crate::swift_entry!(obuntu_string_has_suffix, body_string_has_suffix);

// String.init(cString: UnsafePointer<CChar/UInt8>) -> String
extern "C" fn body_string_init_cstr(f: &mut abi::Frame) {
    let p = f.arg(0);
    let s = if p != 0 { abi::cstr(p) } else { String::new() };
    let (w0, w1) = rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_string_init_cstr, body_string_init_cstr);

// String.init?(validatingUTF8: UnsafePointer<CChar>) -> String?
extern "C" fn body_string_validating_utf8(f: &mut abi::Frame) {
    let p = f.arg(0);
    if p == 0 {
        f.ret2(0, 0);
        return;
    }
    let bytes = unsafe { std::ffi::CStr::from_ptr(p as *const i8) }.to_bytes();
    if let Ok(s) = std::str::from_utf8(bytes) {
        let (w0, w1) = rust_to_string(s);
        f.ret2(w0, w1);
    } else {
        f.ret2(0, 0);
    }
}
crate::swift_entry!(obuntu_string_validating_utf8, body_string_validating_utf8);

// String._tryFromUTF8(_ input: UnsafeBufferPointer<UInt8>) -> String?
extern "C" fn body_string_try_utf8(f: &mut abi::Frame) {
    let p = f.arg(0);
    let n = f.arg(1) as usize;
    if p == 0 || n == 0 {
        let (w0, w1) = rust_to_string("");
        f.ret2(w0, w1);
        return;
    }
    let bytes = unsafe { std::slice::from_raw_parts(p as *const u8, n.min(64 << 20)) };
    if let Ok(s) = std::str::from_utf8(bytes) {
        let (w0, w1) = rust_to_string(s);
        f.ret2(w0, w1);
    } else {
        f.ret2(0, 0);
    }
}
crate::swift_entry!(obuntu_string_try_utf8, body_string_try_utf8);

// String._fromUTF8Repairing(_ input: UnsafeBufferPointer<UInt8>) -> (result: String, repairsMade: Bool)
extern "C" fn body_string_repair_utf8(f: &mut abi::Frame) {
    let p = f.arg(0);
    let n = f.arg(1) as usize;
    if p == 0 || n == 0 {
        let (w0, w1) = rust_to_string("");
        f.ret = [w0, w1, 0, 0];
        return;
    }
    let bytes = unsafe { std::slice::from_raw_parts(p as *const u8, n.min(64 << 20)) };
    match std::str::from_utf8(bytes) {
        Ok(s) => {
            let (w0, w1) = rust_to_string(s);
            f.ret = [w0, w1, 0, 0];
        }
        Err(_) => {
            let s = String::from_utf8_lossy(bytes);
            let (w0, w1) = rust_to_string(&s);
            f.ret = [w0, w1, 1, 0];
        }
    }
}
crate::swift_entry!(obuntu_string_repair_utf8, body_string_repair_utf8);

// String.remove(at:) -> Character
extern "C" fn body_string_remove_at(f: &mut abi::Frame) {
    let idx = (f.arg(0) >> 16) as usize;
    let sp = f.self_;
    let (a0, a1) = (rd64(sp), rd64(sp + 8));
    let mut s = string_to_rust(a0, a1);
    let removed = if idx < s.len() && s.is_char_boundary(idx) {
        s.remove(idx).to_string()
    } else {
        String::new()
    };
    let (n0, n1) = rust_to_string(&s);
    string_release(a0, a1);
    wr64(sp, n0);
    wr64(sp + 8, n1);
    let (r0, r1) = rust_to_string(&removed);
    f.ret2(r0, r1);
}
crate::swift_entry!(obuntu_string_remove_at, body_string_remove_at);

// String.removeSubrange(Range<String.Index>)
extern "C" fn body_string_remove_subrange(f: &mut abi::Frame) {
    let lo = (f.arg(0) >> 16) as usize;
    let hi = (f.arg(1) >> 16) as usize;
    let sp = f.self_;
    let (a0, a1) = (rd64(sp), rd64(sp + 8));
    let mut s = string_to_rust(a0, a1);
    let lo = lo.min(s.len());
    let hi = hi.min(s.len()).max(lo);
    if s.is_char_boundary(lo) && s.is_char_boundary(hi) {
        s.replace_range(lo..hi, "");
    }
    let (n0, n1) = rust_to_string(&s);
    string_release(a0, a1);
    wr64(sp, n0);
    wr64(sp + 8, n1);
}
crate::swift_entry!(obuntu_string_remove_subrange, body_string_remove_subrange);

// String.removeAll(keepingCapacity:)
extern "C" fn body_string_remove_all(f: &mut abi::Frame) {
    let sp = f.self_;
    let (a0, a1) = (rd64(sp), rd64(sp + 8));
    let (n0, n1) = rust_to_string("");
    string_release(a0, a1);
    wr64(sp, n0);
    wr64(sp + 8, n1);
}
crate::swift_entry!(obuntu_string_remove_all, body_string_remove_all);

// String.debugDescription
extern "C" fn body_string_debug_desc(f: &mut abi::Frame) {
    let s = string_to_rust(f.arg(0), f.arg(1));
    let dbg = format!("{s:?}");
    let (w0, w1) = rust_to_string(&dbg);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_string_debug_desc, body_string_debug_desc);

// String.UTF8View._foreignIndex(after:/before:) / _foreignDistance(from:to:)
extern "C" fn body_utf8_index_after(f: &mut abi::Frame) {
    let idx = f.arg(0);
    let s = string_to_rust(f.arg(1), f.arg(2));
    let off = (((idx >> 16) as usize) + 1).min(s.len());
    f.ret1(((off as u64) << 16) | (idx & 0xffff));
}
crate::swift_entry!(obuntu_utf8_index_after, body_utf8_index_after);

extern "C" fn body_utf8_index_before(f: &mut abi::Frame) {
    let idx = f.arg(0);
    let off = ((idx >> 16) as usize).saturating_sub(1);
    f.ret1(((off as u64) << 16) | (idx & 0xffff));
}
crate::swift_entry!(obuntu_utf8_index_before, body_utf8_index_before);

extern "C" fn body_utf8_distance(f: &mut abi::Frame) {
    let a = (f.arg(0) >> 16) as isize;
    let b = (f.arg(1) >> 16) as isize;
    f.ret1((b - a) as u64);
}
crate::swift_entry!(obuntu_utf8_distance, body_utf8_distance);

// String.UTF16View methods
extern "C" fn body_utf16_count(f: &mut abi::Frame) {
    let s = string_to_rust(f.arg(0), f.arg(1));
    f.ret1(s.encode_utf16().count() as u64);
}
crate::swift_entry!(obuntu_utf16_count, body_utf16_count);

extern "C" fn body_utf16_native_offset(f: &mut abi::Frame) {
    let off = (f.arg(0) >> 16) as usize;
    let s = string_to_rust(f.arg(1), f.arg(2));
    let pre = s.get(..off.min(s.len())).unwrap_or("");
    f.ret1(pre.encode_utf16().count() as u64);
}
crate::swift_entry!(obuntu_utf16_native_offset, body_utf16_native_offset);

extern "C" fn body_utf16_sub(f: &mut abi::Frame) {
    let off = (f.arg(0) >> 16) as usize;
    let s = string_to_rust(f.arg(1), f.arg(2));
    let u = s.get(off..).and_then(|t| t.encode_utf16().next()).unwrap_or(0);
    f.ret1(u as u64);
}
crate::swift_entry!(obuntu_utf16_sub, body_utf16_sub);

extern "C" fn body_utf16_distance(f: &mut abi::Frame) {
    let a = (f.arg(0) >> 16) as usize;
    let b = (f.arg(1) >> 16) as usize;
    let s = string_to_rust(f.arg(2), f.arg(3));
    let ua = s.get(..a.min(s.len())).map(|t| t.encode_utf16().count() as isize).unwrap_or(0);
    let ub = s.get(..b.min(s.len())).map(|t| t.encode_utf16().count() as isize).unwrap_or(0);
    f.ret1((ub - ua) as u64);
}
crate::swift_entry!(obuntu_utf16_distance, body_utf16_distance);

extern "C" fn body_usv_append(f: &mut abi::Frame) {
    let cp = f.arg(0) as u32;
    let sp = f.self_;
    let (a0, a1) = (rd64(sp), rd64(sp + 8));
    let mut s = string_to_rust(a0, a1);
    if let Some(ch) = char::from_u32(cp) {
        s.push(ch);
    }
    let (n0, n1) = rust_to_string(&s);
    string_release(a0, a1);
    wr64(sp, n0);
    wr64(sp + 8, n1);
}
crate::swift_entry!(obuntu_usv_append, body_usv_append);

#[repr(C)]
struct SwiftOperatingSystemVersion {
    major: i64,
    minor: i64,
    patch: i64,
}

extern "C" fn swift_stdlib_strtod_clocale(nptr: *const i8, out: *mut f64) -> *const i8 {
    if nptr.is_null() {
        return std::ptr::null();
    }
    let mut end: *mut i8 = std::ptr::null_mut();
    extern "C" { fn strtod(nptr: *const i8, endptr: *mut *mut i8) -> f64; }
    let v = unsafe { strtod(nptr, &mut end) };
    if !out.is_null() {
        unsafe { *out = v };
    }
    if end == nptr as *mut i8 { std::ptr::null() } else { end }
}

extern "C" fn swift_stdlib_strtof_clocale(nptr: *const i8, out: *mut f32) -> *const i8 {
    if nptr.is_null() {
        return std::ptr::null();
    }
    let mut end: *mut i8 = std::ptr::null_mut();
    extern "C" { fn strtof(nptr: *const i8, endptr: *mut *mut i8) -> f32; }
    let v = unsafe { strtof(nptr, &mut end) };
    if !out.is_null() {
        unsafe { *out = v };
    }
    if end == nptr as *mut i8 { std::ptr::null() } else { end }
}

extern "C" fn swift_stdlib_os_version() -> SwiftOperatingSystemVersion {
    SwiftOperatingSystemVersion {
        major: crate::frameworks::macos_version::MAJOR,
        minor: crate::frameworks::macos_version::MINOR,
        patch: crate::frameworks::macos_version::PATCH,
    }
}

// String.UTF8View._foreignCount() -> Int
extern "C" fn body_string_utf8_count(f: &mut abi::Frame) {
    let s = string_to_rust(f.arg(0), f.arg(1));
    f.ret1(s.len() as u64);
}
crate::swift_entry!(obuntu_string_utf8_count, body_string_utf8_count);

// String.UTF8View._foreignSubscript(position:) -> UInt8
extern "C" fn body_string_utf8_sub(f: &mut abi::Frame) {
    let idx = (f.arg(0) >> 16) as usize;
    let s = string_to_rust(f.arg(1), f.arg(2));
    f.ret1(s.as_bytes().get(idx).copied().unwrap_or(0) as u64);
}
crate::swift_entry!(obuntu_string_utf8_sub, body_string_utf8_sub);

// Array._allocateUninitialized(_ count: Int) -> (Array<Element>, UnsafeMutablePointer<Element>)
// rdi = count, rsi = Element metadata
extern "C" fn body_array_alloc_uninit(f: &mut abi::Frame) {
    let count = f.arg(0) as usize;
    let elem = f.arg(1);
    let (storage, elems) = alloc_array_storage(elem, count, count);
    f.ret2(storage, elems);
}
crate::swift_entry!(obuntu_array_alloc_uninit, body_array_alloc_uninit);

// Array._allocateBufferUninitialized(minimumCapacity:) -> _ArrayBuffer (storage)
extern "C" fn body_array_alloc_buf_uninit(f: &mut abi::Frame) {
    let cap = f.arg(0) as usize;
    let elem = f.arg(1);
    let (storage, _) = alloc_array_storage(elem, 0, cap);
    f.ret1(storage);
}
crate::swift_entry!(obuntu_array_alloc_buf_uninit, body_array_alloc_buf_uninit);

// Array._adoptStorage(_ storage, count:) -> (Array, ptr)
extern "C" fn body_array_adopt_storage(f: &mut abi::Frame) {
    let storage = f.arg(0);
    let count = f.arg(1);
    let elem = f.arg(2);
    if storage != 0 {
        wr64(storage + 16, count);
    }
    let elems = if storage != 0 { array_storage_elems(storage, elem) } else { 0 };
    f.ret2(storage, elems);
}
crate::swift_entry!(obuntu_array_adopt_storage, body_array_adopt_storage);

// UnsafeBufferPointer / UnsafeMutableBufferPointer helpers
extern "C" fn body_ubp_init(f: &mut abi::Frame) {
    f.ret2(f.arg(0), f.arg(1));
}
crate::swift_entry!(obuntu_ubp_init, body_ubp_init);

extern "C" fn body_ubp_empty(f: &mut abi::Frame) {
    f.ret2(0, 0);
}
crate::swift_entry!(obuntu_ubp_empty, body_ubp_empty);

extern "C" fn body_umbp_allocate(f: &mut abi::Frame) {
    let count = (f.arg(0) as i64).max(0) as usize;
    let elem = f.arg(1);
    if count == 0 {
        f.ret2(0, 0);
        return;
    }
    let stride = if elem >= 0x1000 { metadata::stride_of(elem).max(1) } else { 8 };
    let align = if elem >= 0x1000 { metadata::align_mask_of(elem).max(7) } else { 7 };
    let ptr = heap::swift_slowAlloc(count.saturating_mul(stride).max(1), align);
    f.ret2(ptr, count as u64);
}
crate::swift_entry!(obuntu_umbp_allocate, body_umbp_allocate);

extern "C" fn body_umbp_deallocate(f: &mut abi::Frame) {
    let base = f.arg(0);
    let count = (f.arg(1) as i64).max(0) as usize;
    let elem = f.arg(2);
    if base >= 0x1000 {
        let stride = if elem >= 0x1000 { metadata::stride_of(elem).max(1) } else { 8 };
        let align = if elem >= 0x1000 { metadata::align_mask_of(elem).max(7) } else { 7 };
        heap::swift_slowDealloc(base, count.saturating_mul(stride), align);
    }
}
crate::swift_entry!(obuntu_umbp_deallocate, body_umbp_deallocate);

extern "C" fn body_umbp_init_repeating(f: &mut abi::Frame) {
    let rep = f.arg(0);
    let base = f.arg(1);
    let count = (f.arg(2) as i64).max(0) as usize;
    let elem = f.arg(3);
    if base >= 0x1000 && rep >= 0x1000 && elem >= 0x1000 && count > 0 {
        let stride = metadata::stride_of(elem);
        for i in 0..count {
            metadata::vwt_init_with_copy(elem, base + (i * stride) as u64, rep);
        }
    }
}
crate::swift_entry!(obuntu_umbp_init_repeating, body_umbp_init_repeating);

extern "C" fn body_umbp_swap_at(f: &mut abi::Frame) {
    let i = f.arg(0) as usize;
    let j = f.arg(1) as usize;
    let base = f.arg(2);
    let count = (f.arg(3) as i64).max(0) as usize;
    let elem = f.arg(4);
    if i == j || i >= count || j >= count || base < 0x1000 || elem < 0x1000 {
        return;
    }
    let stride = metadata::stride_of(elem);
    let sz = metadata::size_of(elem);
    let align = metadata::align_mask_of(elem).max(15);
    let pi = base + (i * stride) as u64;
    let pj = base + (j * stride) as u64;
    let tmp = heap::swift_slowAlloc(sz.max(16), align);
    metadata::vwt_init_with_take(elem, tmp, pi);
    metadata::vwt_init_with_take(elem, pi, pj);
    metadata::vwt_init_with_take(elem, pj, tmp);
    heap::swift_slowDealloc(tmp, sz.max(16), align);
}
crate::swift_entry!(obuntu_umbp_swap_at, body_umbp_swap_at);

extern "C" fn body_ubp_copy_contents(f: &mut abi::Frame) {
    let dst = f.arg(0);
    let dst_cnt = (f.arg(1) as i64).max(0) as usize;
    let src = f.arg(2);
    let src_cnt = (f.arg(3) as i64).max(0) as usize;
    let elem = f.arg(4);
    let n = src_cnt.min(dst_cnt);
    let stride = if elem >= 0x1000 { metadata::stride_of(elem) } else { 8 };
    if n > 0 && dst >= 0x1000 && src >= 0x1000 && elem >= 0x1000 {
        generic::swift_arrayInitWithCopy(dst, src, n, elem);
    }
    let it_pos = if src != 0 { src + (n * stride) as u64 } else { 0 };
    let it_end = if src != 0 { src + (src_cnt * stride) as u64 } else { 0 };
    f.ret = [it_pos, it_end, n as u64, 0];
}
crate::swift_entry!(obuntu_ubp_copy_contents, body_ubp_copy_contents);

// _ContiguousArrayBuffer.firstElementAddress getter -> storage in arg(0), elem md in arg(1)
extern "C" fn body_cab_first_elem(f: &mut abi::Frame) {
    let storage = heap::bridge_pointer(f.arg(0));
    let elem = f.arg(1);
    let elems = if storage >= 0x1000 { array_storage_elems(storage, elem) } else { 0 };
    f.ret1(elems);
}
crate::swift_entry!(obuntu_cab_first_elem, body_cab_first_elem);

// _ContiguousArrayBuffer.init(_ storage: __ContiguousArrayStorageBase) -> storage in arg(0)
extern "C" fn body_cab_init_storage(f: &mut abi::Frame) {
    f.ret1(f.arg(0));
}
crate::swift_entry!(obuntu_cab_init_storage, body_cab_init_storage);

// _ContiguousArrayBuffer<AnyObject>._consumeAndCreateNew(bufferIsUnique:minimumCapacity:growForAppend:)
// arg(0)=unique, arg(1)=minCap, arg(2)=growForAppend, arg(3)=self (old storage, consumed)
extern "C" fn body_cab_consume_and_create_new_anyobj(f: &mut abi::Frame) {
    let min_cap = (f.arg(1) as i64).max(0) as usize;
    let grow = (f.arg(2) & 1) != 0;
    let old = f.arg(3);
    let old_cnt = array_count_of(old);
    let old_cap = if old == 0 || old == empty_array_storage() || heap::bridge_is_objc(old) {
        0
    } else {
        (rd64(heap::bridge_pointer(old) + 24) >> 1) as usize
    };
    let mut new_cap = min_cap.max(old_cnt);
    if grow {
        new_cap = new_cap.max(old_cap.saturating_mul(2)).max(2);
    }
    let elem = metadata::any_object_metadata();
    let (ns, ne) = alloc_array_storage(elem, old_cnt, new_cap);
    if old_cnt > 0 && old != 0 {
        if heap::bridge_is_objc(old) {
            let ns_arr = heap::bridge_pointer(old);
            for i in 0..old_cnt as u64 {
                let it = unsafe { crate::frameworks::objc::msg_send(ns_arr, "objectAtIndex:", &[i]) };
                heap::swift_unknownObjectRetain(it);
                wr64(ne + i * 8, it);
            }
        } else {
            let oe = array_storage_elems(heap::bridge_pointer(old), elem);
            for i in 0..old_cnt as u64 {
                let it = rd64(oe + i * 8);
                heap::swift_unknownObjectRetain(it);
                wr64(ne + i * 8, it);
            }
        }
    }
    if old != 0 && old != empty_array_storage() {
        heap::swift_bridgeObjectRelease(old);
    }
    f.ret1(ns);
}
crate::swift_entry!(obuntu_cab_consume_and_create_new_anyobj, body_cab_consume_and_create_new_anyobj);

// Array.count getter -> self in rdi (bridge object or native storage)
extern "C" fn body_array_count(f: &mut abi::Frame) {
    let arr = f.arg(0);
    let cnt = array_count_of(arr);
    f.ret1(cnt as u64);
}
crate::swift_entry!(obuntu_array_count, body_array_count);

pub fn array_count_of(arr: u64) -> usize {
    if arr == 0 || arr == empty_array_storage() {
        return 0;
    }
    if heap::bridge_is_objc(arr) {
        let ns = heap::bridge_pointer(arr);
        return unsafe { crate::frameworks::objc::msg_send(ns, "count", &[]) } as usize;
    }
    let p = heap::bridge_pointer(arr);
    if p < 4096 { 0 } else { rd64(p + 16) as usize }
}

// Array.append(_ newElement: Element) -> newElement ptr in rdi, Array<Element> (or Element) md in rsi, inout self in r13
extern "C" fn body_array_append(f: &mut abi::Frame) {
    let new_elem = f.arg(0);
    let elem_ty = array_lvalue_elem(f.arg(1));
    let self_ptr = f.self_;
    if self_ptr == 0 || elem_ty == 0 {
        return;
    }
    let old = rd64(self_ptr);
    let old_cnt = array_count_of(old);
    let stride = metadata::stride_of(elem_ty);
    let old_cap = if old == 0 || old == empty_array_storage() || heap::bridge_is_objc(old) {
        0
    } else {
        (rd64(heap::bridge_pointer(old) + 24) >> 1) as usize
    };
    let need_grow = old == 0
        || old == empty_array_storage()
        || heap::bridge_is_objc(old)
        || old_cnt >= old_cap
        || !heap::swift_isUniquelyReferenced_native(heap::bridge_pointer(old));
    let storage = if need_grow {
        let new_cap = (old_cap * 2).max(old_cnt + 1).max(4);
        let (ns, ne) = alloc_array_storage(elem_ty, old_cnt, new_cap);
        if old_cnt > 0 && old != 0 {
            if heap::bridge_is_objc(old) {
                let ns_arr = heap::bridge_pointer(old);
                for i in 0..old_cnt as u64 {
                    let it = unsafe { crate::frameworks::objc::msg_send(ns_arr, "objectAtIndex:", &[i]) };
                    let slot = ne + i * stride as u64;
                    if !super::overlays::bridge_objc_to_value(it, slot, elem_ty) {
                        heap::swift_unknownObjectRetain(it);
                        wr64(slot, it);
                    }
                }
            } else {
                let oe = array_storage_elems(heap::bridge_pointer(old), elem_ty);
                generic::swift_arrayInitWithCopy(ne, oe, old_cnt, elem_ty);
            }
        }
        if old != 0 && old != empty_array_storage() {
            heap::swift_bridgeObjectRelease(old);
        }
        wr64(self_ptr, ns);
        ns
    } else {
        heap::bridge_pointer(old)
    };
    let dst = array_storage_elems(storage, elem_ty) + (old_cnt * stride) as u64;
    metadata::vwt_init_with_take(elem_ty, dst, new_elem);
    wr64(storage + 16, (old_cnt + 1) as u64);
}
crate::swift_entry!(obuntu_array_append, body_array_append);

extern "C" fn body_dict_init_min_cap(f: &mut abi::Frame) {
    let cap = f.arg(0) as usize;
    let a1 = f.arg(1);
    let is_canon = |p: u64| p >= 0x1000 && p < 0x0000_8000_0000_0000 && (p & 7) == 0;
    let (k, v) = if is_canon(a1) && rd64(a1 + 8) == desc_dictionary() {
        (rd64(a1 + 16), rd64(a1 + 24))
    } else if f.arg(2) == 0 && is_canon(f.self_) && rd64(f.self_ + 8) == desc_dictionary() {
        (rd64(f.self_ + 16), rd64(f.self_ + 24))
    } else {
        (a1, f.arg(2))
    };
    if v == 0 && std::env::var_os("OBUNTU_MAC_SWIFT_GUARD").is_some() {
        eprintln!("  [caller=body_dict_init_min_cap] cap={cap} a1={a1:#x} a2={:#x} a3={:#x} self={:#x}", f.arg(2), f.arg(3), f.self_);
    }
    f.ret1(alloc_dict_storage_ex(k, v, cap, false));
}
extern "C" fn body_dict_init_empty(f: &mut abi::Frame) {
    f.ret1(empty_dict_singleton());
}
crate::swift_entry!(obuntu_dict_init_empty, body_dict_init_empty);

extern "C" fn body_set_init_empty(f: &mut abi::Frame) {
    f.ret1(empty_set_singleton());
}
crate::swift_entry!(obuntu_set_init_empty, body_set_init_empty);

extern "C" fn body_array_init_empty(f: &mut abi::Frame) {
    f.ret1(empty_array_storage());
}
crate::swift_entry!(obuntu_array_init_empty, body_array_init_empty);

// ContiguousArray.init(arrayLiteral elements: Element...) -> ContiguousArray<Element>
// arg0 = owned Array<Element> storage, arg1 = Element metadata
extern "C" fn body_contiguous_array_init_literal(f: &mut abi::Frame) {
    let storage = f.arg(0);
    let elem_ty = f.arg(1);
    if storage == 0 {
        f.ret1(empty_array_storage());
    } else if heap::bridge_is_objc(storage) {
        let native = super::overlays::bridge_nsarray_to_array(heap::bridge_pointer(storage), elem_ty);
        heap::swift_bridgeObjectRelease(storage);
        f.ret1(native);
    } else {
        f.ret1(storage);
    }
}
crate::swift_entry!(obuntu_contiguous_array_init_literal, body_contiguous_array_init_literal);

// ContiguousArray._copyToContiguousArray() -> ContiguousArray<Element>
// arg0 = self storage (guaranteed)
extern "C" fn body_contiguous_array_copy_self(f: &mut abi::Frame) {
    let storage = f.arg(0);
    if storage != 0 && storage != empty_array_storage() {
        heap::swift_retain(storage);
    }
    f.ret1(if storage != 0 { storage } else { empty_array_storage() });
}
crate::swift_entry!(obuntu_contiguous_array_copy_self, body_contiguous_array_copy_self);

crate::swift_entry!(obuntu_dict_init_min_cap, body_dict_init_min_cap);

// _DictionaryStorage.allocate(capacity:) -> rdi = capacity, rsi = Key, rdx = Value (or r13 = metatype)
extern "C" fn body_dict_storage_alloc(f: &mut abi::Frame) {
    let cap = f.arg(0) as usize;
    let md = f.self_;
    let (k, v) = if md != 0 && metadata::is_swift_class(md) {
        if rd64(md + 64) == desc_dictionary_storage() {
            (rd64(md + 80), rd64(md + 88))
        } else {
            let ga = generic::generic_args_ptr(md);
            if ga != 0 { (rd64(ga), rd64(ga + 8)) } else { (rd64(md + 80), rd64(md + 88)) }
        }
    } else {
        (f.arg(1), f.arg(2))
    };
    if v == 0 && std::env::var_os("OBUNTU_MAC_SWIFT_GUARD").is_some() {
        eprintln!("  [caller=body_dict_storage_alloc] cap={cap} md={md:#x} a1={:#x} a2={:#x} k={k:#x} lr={}", f.arg(1), f.arg(2), crate::loader::describe_mac_only(crate::rosetta::current_guest_lr()));
    }
    f.ret1(alloc_dict_storage_ex(k, v, cap, false));
}
crate::swift_entry!(obuntu_dict_storage_alloc, body_dict_storage_alloc);

fn storage_key_val_types(self_md: u64, orig: u64, is_set: bool) -> (u64, u64) {
    let mut best_k = 0u64;
    let mut best_v = 0u64;
    for md in [self_md, if orig != 0 { rd64(orig) } else { 0 }] {
        if md != 0 && metadata::is_swift_class(md) {
            let (k, v) = if rd64(md + 64) == desc_dictionary_storage() {
                (rd64(md + 80), if is_set { 0 } else { rd64(md + 88) })
            } else {
                let ga = generic::generic_args_ptr(md);
                if ga != 0 {
                    (rd64(ga), if is_set { 0 } else { rd64(ga + 8) })
                } else {
                    (rd64(md + 80), if is_set { 0 } else { rd64(md + 88) })
                }
            };
            if best_k == 0 && k != 0 { best_k = k; }
            if best_v == 0 && v != 0 { best_v = v; }
            if best_k != 0 && (is_set || best_v != 0) {
                return (best_k, best_v);
            }
        }
    }
    (best_k, best_v)
}

// _DictionaryStorage.copy(original:) -> allocates empty storage matching original's scale/age/seed;
// Swift's inlined caller copies bitmap, count, keys, and values.
extern "C" fn body_dict_storage_copy(f: &mut abi::Frame) {
    let orig = f.arg(0);
    if orig == 0 || orig == empty_dict_singleton() || orig == empty_set_singleton() {
        f.ret1(empty_dict_singleton());
        return;
    }
    let (k, v) = storage_key_val_types(f.self_, orig, false);
    if v == 0 && std::env::var_os("OBUNTU_MAC_SWIFT_GUARD").is_some() {
        eprintln!("  [caller=body_dict_storage_copy] orig={orig:#x} self={:#x} k={k:#x} a3={:#x} a4={:#x}", f.self_, f.arg(3), f.arg(4));
    }
    let scale = rd8(orig + 32);
    let age = rd32(orig + 36);
    let seed = rd64(orig + 40);
    f.ret1(alloc_dict_storage_with_scale(k, v, scale, age, seed, false));
}
crate::swift_entry!(obuntu_dict_storage_copy, body_dict_storage_copy);

// _DictionaryStorage.resize(original:capacity:move:) -> allocates empty storage for new capacity;
// Swift's inlined _NativeDictionary.resize moves/rehashes elements out of `original`.
extern "C" fn body_dict_storage_resize(f: &mut abi::Frame) {
    let orig = f.arg(0);
    let new_cap = f.arg(1) as usize;
    let is_move = f.arg(2) != 0;
    let (k, v) = storage_key_val_types(f.self_, orig, false);
    if v == 0 && std::env::var_os("OBUNTU_MAC_SWIFT_GUARD").is_some() {
        eprintln!("  [caller=body_dict_storage_resize] orig={orig:#x} new_cap={new_cap} self={:#x} k={k:#x} a3={:#x} a4={:#x} lr={}", f.self_, f.arg(3), f.arg(4), crate::loader::describe_mac_only(crate::rosetta::current_guest_lr()));
    }
    if new_cap == 0 {
        f.ret1(empty_dict_singleton());
        return;
    }
    let scale = dict_scale_for_capacity(new_cap);
    let (age, seed) = if orig != 0 && orig != empty_dict_singleton() && orig != empty_set_singleton() {
        let a = if is_move { rd32(orig + 36).wrapping_add(1) } else { 0 };
        (a, rd64(orig + 40))
    } else {
        (0, 0x736f_6d65_7073_6575u64)
    };
    f.ret1(alloc_dict_storage_with_scale(k, v, scale, age, seed, false));
}
crate::swift_entry!(obuntu_dict_storage_resize, body_dict_storage_resize);

extern "C" fn body_set_storage_copy(f: &mut abi::Frame) {
    let orig = f.arg(0);
    if orig == 0 || orig == empty_set_singleton() || orig == empty_dict_singleton() {
        f.ret1(empty_set_singleton());
        return;
    }
    let (k, _) = storage_key_val_types(f.self_, orig, true);
    let scale = rd8(orig + 32);
    let age = rd32(orig + 36);
    let seed = rd64(orig + 40);
    f.ret1(alloc_dict_storage_with_scale(k, 0, scale, age, seed, true));
}
crate::swift_entry!(obuntu_set_storage_copy, body_set_storage_copy);

extern "C" fn body_set_storage_resize(f: &mut abi::Frame) {
    let orig = f.arg(0);
    let new_cap = f.arg(1) as usize;
    let is_move = f.arg(2) != 0;
    let (k, _) = storage_key_val_types(f.self_, orig, true);
    if new_cap == 0 {
        f.ret1(empty_set_singleton());
        return;
    }
    let scale = dict_scale_for_capacity(new_cap);
    let (age, seed) = if orig != 0 && orig != empty_set_singleton() && orig != empty_dict_singleton() {
        let a = if is_move { rd32(orig + 36).wrapping_add(1) } else { 0 };
        (a, rd64(orig + 40))
    } else {
        (0, 0x736f_6d65_7073_6575u64)
    };
    f.ret1(alloc_dict_storage_with_scale(k, 0, scale, age, seed, true));
}
crate::swift_entry!(obuntu_set_storage_resize, body_set_storage_resize);

pub fn hash_key_bytes(kp: u64, key_ty: u64) -> u64 {
    if key_ty == md_string() {
        let s = string_to_rust(rd64(kp), rd64(kp + 8));
        return siphash13(0x736f_6d65_7073_6575, s.as_bytes());
    }
    let sz = if key_ty != 0 { metadata::size_of(key_ty) } else { 8 };
    if sz == 0 || kp == 0 {
        return 0;
    }
    let sl = unsafe { std::slice::from_raw_parts(kp as *const u8, sz.min(1024)) };
    siphash13(0x736f_6d65_7073_6575, sl)
}

// _HashTable.previousHole(before:) -> rdi = bucket offset, self = (words_ptr, bucket_count)
extern "C" fn body_hashtable_prev_hole(f: &mut abi::Frame) {
    let mut b = f.arg(0) as usize;
    let words = f.arg(1);
    let mask = f.arg(2) as usize;
    if words == 0 || mask == 0 {
        f.ret1(0);
        return;
    }
    let n = mask + 1;
    for _ in 0..n {
        b = b.wrapping_sub(1) & mask;
        let w = rd64(words + ((b >> 6) as u64) * 8);
        if (w >> (b & 63)) & 1 == 0 {
            f.ret1(b as u64);
            return;
        }
    }
    f.ret1(0);
}
crate::swift_entry!(obuntu_hashtable_prev_hole, body_hashtable_prev_hole);

// _HashTable.nextHole(atOrAfter: Bucket) -> Bucket   (bucket, words, bucketMask)
extern "C" fn body_hashtable_next_hole(f: &mut abi::Frame) {
    let (words, mask) = (f.arg(1), f.arg(2));
    let mut b = f.arg(0);
    // a table always has an empty bucket; wrap around at the end
    while rd64(words + (b >> 6) * 8) >> (b & 63) & 1 != 0 {
        b = (b + 1) & mask;
    }
    f.ret1(b);
}
crate::swift_entry!(obuntu_hashtable_next_hole, body_hashtable_next_hole);

// _assertionFailure(_ prefix: StaticString, _ message: String, file: StaticString, line: UInt, flags: UInt32) -> Never
extern "C" fn body_assertion_failure(f: &mut abi::Frame) {
    let prefix = abi::cstr(f.arg(0));
    let msg = string_to_rust(f.arg(3), f.arg(4));
    let file = abi::cstr(f.arg(5));
    fatal(&format!("{prefix}: {msg} ({file})"));
}
crate::swift_entry!(obuntu_assertion_failure, body_assertion_failure);

// KEY_TYPE_OF_DICTIONARY_VIOLATES_HASHABLE_REQUIREMENTS
extern "C" fn body_dict_hashable_trap(f: &mut abi::Frame) {
    let ty = f.arg(0);
    fatal(&format!("Key type {} violates Hashable requirements", generic::type_name(ty, true)));
}
crate::swift_entry!(obuntu_dict_hashable_trap, body_dict_hashable_trap);


// _bridgeCocoaArray<T>(_ object: AnyObject) -> [T]
extern "C" fn body_bridge_cocoa_array(f: &mut abi::Frame) {
    let ns_arr = f.arg(0);
    let elem_ty = f.arg(1);
    if ns_arr == 0 {
        f.ret1(empty_array_storage());
        return;
    }
    let cnt = unsafe { crate::frameworks::objc::msg_send(ns_arr, "count", &[]) } as usize;
    if cnt == 0 {
        f.ret1(empty_array_storage());
        return;
    }
    let (storage, elems) = alloc_array_storage(elem_ty, cnt, cnt);
    let stride = metadata::stride_of(elem_ty) as u64;
    for i in 0..cnt {
        let obj = unsafe { crate::frameworks::objc::msg_send(ns_arr, "objectAtIndex:", &[i as u64]) };
        let dst = elems + (i as u64) * stride;
        if !super::overlays::bridge_objc_to_value(obj, dst, elem_ty) {
            wr64(dst, interop::objc_retain(obj));
        }
    }
    f.ret1(storage);
}
crate::swift_entry!(obuntu_bridge_cocoa_array, body_bridge_cocoa_array);

// ---------------------------------------------------------------- AnyHashable (40-byte existential box)

#[inline]
fn is_inline_ex(ty: u64) -> bool {
    ty != 0 && metadata::size_of(ty) <= 24 && (metadata::vwt_flags(ty) & metadata::F_NON_INLINE) == 0
}

unsafe extern "C" fn ah_destroy(obj: u64, _self_md: u64) {
    let dyn_ty = rd64(obj + 24);
    if dyn_ty != 0 {
        if is_inline_ex(dyn_ty) {
            metadata::vwt_destroy(dyn_ty, obj);
        } else {
            let bx = rd64(obj);
            if bx != 0 {
                heap::swift_release(bx);
            }
        }
    }
    wr64(obj + 24, 0);
    wr64(obj + 32, 0);
}

unsafe extern "C" fn ah_init_copy(dst: u64, src: u64, _self_md: u64) -> u64 {
    let dyn_ty = rd64(src + 24);
    let wt = rd64(src + 32);
    if dyn_ty != 0 {
        if is_inline_ex(dyn_ty) {
            metadata::vwt_init_with_copy(dyn_ty, dst, src);
        } else {
            let bx = rd64(src);
            if bx != 0 {
                heap::swift_retain(bx);
            }
            wr64(dst, bx);
            wr64(dst + 8, 0);
            wr64(dst + 16, 0);
        }
    } else {
        wr64(dst, 0);
        wr64(dst + 8, 0);
        wr64(dst + 16, 0);
    }
    wr64(dst + 24, dyn_ty);
    wr64(dst + 32, wt);
    dst
}

unsafe extern "C" fn ah_init_take(dst: u64, src: u64, _self_md: u64) -> u64 {
    let dyn_ty = rd64(src + 24);
    let wt = rd64(src + 32);
    if dyn_ty != 0 && is_inline_ex(dyn_ty) {
        metadata::vwt_init_with_take(dyn_ty, dst, src);
    } else {
        wr64(dst, rd64(src));
        wr64(dst + 8, rd64(src + 8));
        wr64(dst + 16, rd64(src + 16));
    }
    wr64(dst + 24, dyn_ty);
    wr64(dst + 32, wt);
    dst
}

unsafe extern "C" fn ah_assign_copy(dst: u64, src: u64, self_md: u64) -> u64 {
    if dst == src {
        return dst;
    }
    ah_destroy(dst, self_md);
    ah_init_copy(dst, src, self_md)
}

unsafe extern "C" fn ah_assign_take(dst: u64, src: u64, self_md: u64) -> u64 {
    if dst == src {
        return dst;
    }
    ah_destroy(dst, self_md);
    ah_init_take(dst, src, self_md)
}

unsafe extern "C" fn ah_get_xi(obj: u64, num: u32, _self_md: u64) -> u32 {
    if num == 0 {
        return 0;
    }
    if rd64(obj + 24) == 0 { 1 } else { 0 }
}

unsafe extern "C" fn ah_store_xi(obj: u64, tag: u32, _num: u32, _self_md: u64) {
    if tag != 0 {
        wr64(obj, 0);
        wr64(obj + 8, 0);
        wr64(obj + 16, 0);
        wr64(obj + 24, 0);
        wr64(obj + 32, 0);
    }
}

fn any_hashable_vwt() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| {
        metadata::make_vwt(metadata::VwtSpec {
            copy: ah_init_copy as usize as u64,
            destroy: ah_destroy as usize as u64,
            assign_copy: ah_assign_copy as usize as u64,
            take: ah_init_take as usize as u64,
            assign_take: ah_assign_take as usize as u64,
            get_tag: ah_get_xi as usize as u64,
            store_tag: ah_store_xi as usize as u64,
            size: 40,
            align_mask: 7,
            flags_extra: metadata::F_NON_POD | metadata::F_NON_BITWISE_TAKABLE,
            xi: 1,
        })
    })
}

def_val_type!(t_any_hashable, md_any_hashable, "Swift", "AnyHashable", false, any_hashable_vwt());
pub fn desc_any_hashable() -> u64 { t_any_hashable().0 }

pub fn any_hashable_init(dst: u64, src: u64, src_ty: u64, hash_wt: u64, take: bool) {
    if dst == 0 || src_ty == 0 {
        return;
    }
    if is_inline_ex(src_ty) {
        if take {
            metadata::vwt_init_with_take(src_ty, dst, src);
        } else {
            metadata::vwt_init_with_copy(src_ty, dst, src);
        }
    } else {
        let pair = heap::swift_allocBox(src_ty);
        if take {
            metadata::vwt_init_with_take(src_ty, pair.buffer, src);
        } else {
            metadata::vwt_init_with_copy(src_ty, pair.buffer, src);
        }
        wr64(dst, pair.object);
        wr64(dst + 8, 0);
        wr64(dst + 16, 0);
    }
    wr64(dst + 24, src_ty);
    wr64(dst + 32, hash_wt);
}

pub fn any_hashable_project(ah_ptr: u64) -> (u64, u64, u64) {
    if ah_ptr == 0 {
        return (0, 0, 0);
    }
    let dyn_ty = rd64(ah_ptr + 24);
    let wt = rd64(ah_ptr + 32);
    if dyn_ty == 0 {
        return (0, 0, 0);
    }
    let val_ptr = if is_inline_ex(dyn_ty) {
        ah_ptr
    } else {
        let bx = rd64(ah_ptr);
        if bx != 0 { bx + 16 } else { 0 }
    };
    (dyn_ty, val_ptr, wt)
}

extern "C" fn body_ah_init(f: &mut abi::Frame) {
    let out = f.indirect;
    let src = f.arg(0);
    let ty = f.arg(1);
    let wt = f.arg(2);
    any_hashable_init(out, src, ty, wt, true);
}
crate::swift_entry!(obuntu_ah_init, body_ah_init);

extern "C" fn body_ah_base(f: &mut abi::Frame) {
    let out_any = f.indirect;
    let ah_ptr = f.self_;
    let (dyn_ty, val_ptr, _) = any_hashable_project(ah_ptr);
    if out_any != 0 && dyn_ty != 0 && val_ptr != 0 {
        if is_inline_ex(dyn_ty) {
            metadata::vwt_init_with_copy(dyn_ty, out_any, val_ptr);
        } else {
            let pair = heap::swift_allocBox(dyn_ty);
            metadata::vwt_init_with_copy(dyn_ty, pair.buffer, val_ptr);
            wr64(out_any, pair.object);
        }
        wr64(out_any + 24, dyn_ty);
    }
}
crate::swift_entry!(obuntu_ah_base, body_ah_base);

extern "C" fn body_ah_eq(f: &mut abi::Frame) {
    let a = f.arg(0);
    let b = f.arg(1);
    let (ta, pa, wta) = any_hashable_project(a);
    let (tb, pb, _) = any_hashable_project(b);
    if ta == 0 || tb == 0 {
        f.ret1((ta == tb) as u64);
        return;
    }
    if ta != tb {
        f.ret1(0);
        return;
    }
    f.ret1(eq_swift_key(pa, pb, ta, wta) as u64);
}
crate::swift_entry!(obuntu_ah_eq, body_ah_eq);

extern "C" fn body_ah_hash_into(f: &mut abi::Frame) {
    let hasher_ptr = f.arg(0);
    let ah_ptr = f.self_;
    let (ty, vp, wt) = any_hashable_project(ah_ptr);
    if ty != 0 && vp != 0 && hasher_ptr != 0 {
        let h = hash_swift_key(vp, ty, wt, 0);
        let prev = rd64(hasher_ptr);
        wr64(hasher_ptr, prev.wrapping_mul(0x517c_c1b7_2722_0a95).wrapping_add(h));
    }
}
crate::swift_entry!(obuntu_ah_hash_into, body_ah_hash_into);

extern "C" fn body_ah_raw_hash(f: &mut abi::Frame) {
    let seed = f.arg(0);
    let ah_ptr = f.self_;
    let (ty, vp, wt) = any_hashable_project(ah_ptr);
    if ty != 0 && vp != 0 {
        f.ret1(hash_swift_key(vp, ty, wt, seed));
    } else {
        f.ret1(0);
    }
}
crate::swift_entry!(obuntu_ah_raw_hash, body_ah_raw_hash);

extern "C" fn body_ah_desc(f: &mut abi::Frame) {
    let (ty, vp, _) = any_hashable_project(f.self_);
    let s = if ty == md_string() && vp != 0 {
        string_to_rust(rd64(vp), rd64(vp + 8))
    } else if ty == metadata::builtins().i64 && vp != 0 {
        format!("{}", rd64(vp) as i64)
    } else {
        "AnyHashable".to_string()
    };
    let (w0, w1) = rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_ah_desc, body_ah_desc);

fn any_hashable_eq_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| make_witness_table(proto_equatable(), desc_any_hashable(), &[crate::entry_addr!(obuntu_ah_eq)]))
}

fn any_hashable_hashable_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        make_witness_table(
            proto_hashable(),
            desc_any_hashable(),
            &[any_hashable_eq_wt(), 0, crate::entry_addr!(obuntu_ah_hash_into), crate::entry_addr!(obuntu_ah_raw_hash)],
        )
    })
}

extern "C" fn ma_any_hashable(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: md_any_hashable(), state: 0 }
}

// _bridgeAnyObjectToAny(_ object: AnyObject?) -> Any (indirect result in rax, obj in rdi)
extern "C" fn body_bridge_anyobject_to_any(f: &mut abi::Frame) {
    let out = f.indirect;
    let obj = f.arg(0);
    if out == 0 {
        return;
    }
    if obj == 0 {
        wr64(out, 0);
        wr64(out + 8, 0);
        wr64(out + 16, 0);
        wr64(out + 24, md_optional(metadata::any_object_metadata()));
        return;
    }
    // If NSString, unbridge to String inside Any? Or keep as object with its dynamic type.
    let dyn_ty = interop::swift_getObjectType(obj);
    heap::swift_unknownObjectRetain(obj);
    wr64(out, obj);
    wr64(out + 8, 0);
    wr64(out + 16, 0);
    wr64(out + 24, dyn_ty);
}
crate::swift_entry!(obuntu_bridge_anyobject_to_any, body_bridge_anyobject_to_any);

// Swift.print(_ items: Any..., separator: String, terminator: String)
extern "C" fn body_swift_print(f: &mut abi::Frame) {
    let arr = f.arg(0);
    let sep = string_to_rust(f.arg(1), f.arg(2));
    let term = string_to_rust(f.arg(3), f.arg(4));
    let cnt = array_count_of(arr);
    let mut parts = Vec::with_capacity(cnt);
    if cnt > 0 && !heap::bridge_is_objc(arr) {
        let p = heap::bridge_pointer(arr);
        let elems = p + 32;
        for i in 0..cnt as u64 {
            let any_ptr = elems + i * 32;
            let (ty, vptr) = metadata::opaque_existential_project(any_ptr);
            parts.push(describe_value(vptr, ty));
        }
    }
    let out = format!("{}{}", parts.join(&sep), term);
    use std::io::Write;
    let _ = std::io::stdout().write_all(out.as_bytes());
}
crate::swift_entry!(obuntu_swift_print, body_swift_print);

// ---------------------------------------------------------------- Protocol witness tables & dispatch thunks

// Equatable.== dispatch thunk (`_$sSQ2eeoiySbx_xtFZTj`)
extern "C" fn body_equatable_eq_thunk(f: &mut abi::Frame) {
    let (lhs, rhs, ty, wt) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    if wt != 0 {
        let imp = rd64(wt + 8);
        if imp != 0 {
            let (r, _) = abi::call(imp, &[lhs, rhs, ty, wt]);
            f.ret1(r);
            return;
        }
    }
    let sz = if ty != 0 { metadata::size_of(ty) } else { 8 };
    let eq = unsafe {
        std::slice::from_raw_parts(lhs as *const u8, sz) == std::slice::from_raw_parts(rhs as *const u8, sz)
    };
    f.ret1(eq as u64);
}
crate::swift_entry!(obuntu_equatable_eq_thunk, body_equatable_eq_thunk);

// String == String
extern "C" fn body_string_eq(f: &mut abi::Frame) {
    let (lhs, rhs) = (f.arg(0), f.arg(1));
    let a = string_to_rust(rd64(lhs), rd64(lhs + 8));
    let b = string_to_rust(rd64(rhs), rd64(rhs + 8));
    f.ret1((a == b) as u64);
}
crate::swift_entry!(obuntu_string_eq, body_string_eq);

// Int == Int
extern "C" fn body_int_eq(f: &mut abi::Frame) {
    f.ret1((rd64(f.arg(0)) == rd64(f.arg(1))) as u64);
}
crate::swift_entry!(obuntu_int_eq, body_int_eq);

// Int.hash(into:)
extern "C" fn body_int_hash_into(f: &mut abi::Frame) {
    let hasher = f.arg(0);
    let val = rd64(f.self_);
    hasher_combine_u64(hasher, val);
}
crate::swift_entry!(obuntu_int_hash_into, body_int_hash_into);

// CustomStringConvertible.description dispatch thunk
extern "C" fn body_csc_desc_thunk(f: &mut abi::Frame) {
    let ty = f.arg(0);
    let wt = f.arg(1);
    if wt != 0 {
        let imp = rd64(wt + 8);
        if imp != 0 && imp != crate::entry_addr!(obuntu_csc_desc_thunk) {
            let (w0, w1) = abi::call_self(imp, f.self_, &[ty, wt]);
            f.ret2(w0, w1);
            return;
        }
    }
    let s = describe_value(f.self_, ty);
    let (w0, w1) = rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_csc_desc_thunk, body_csc_desc_thunk);

pub fn string_eq_wt() -> u64 {
    super::protocols::plain_table(md_string(), "Equatable")
}

pub fn string_hashable_wt() -> u64 {
    super::protocols::plain_table(md_string(), "Hashable")
}

pub fn int_eq_wt() -> u64 {
    super::protocols::plain_table(md_int(), "Equatable")
}

pub fn int_hashable_wt() -> u64 {
    super::protocols::plain_table(md_int(), "Hashable")
}

/// Register the runtime's built-in stdlib conformances (`String`/`Int`: `Equatable`, `Hashable`)
/// even when no image imported their witness-table symbols, so runtime lookups (e.g. the
/// `Key: Hashable` argument of `Dictionary` metadata built from a mangled name) find them.
pub fn register_builtin_conformances() {
    static DONE: OnceLock<()> = OnceLock::new();
    DONE.get_or_init(super::protocols::register_plain_tables);
}

pub fn never_error_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        let wt = make_witness_table(proto_error(), desc_never(), &[0, 0, 0, 0]);
        conformance::register_direct_conformance(md_never(), proto_error(), wt);
        wt
    })
}

pub fn nserror_error_witness_table() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        let wt = make_witness_table(proto_error(), 0, &[0, 0, 0, 0]);
        let cls = crate::frameworks::objc::class_by_name("NSError");
        if cls != 0 {
            conformance::register_direct_conformance(metadata::objc_wrapper(cls), proto_error(), wt);
        }
        wt
    })
}

// ---------------------------------------------------------------- C struct metadata lookup (for demangler `So...V`)

pub fn lookup_c_struct_metadata(name: &str) -> u64 {
    static MAP: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    let mut g = MAP.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    if let Some(&m) = g.get(name) {
        return m;
    }
    let (size, am) = match name {
        "CGPoint" | "CGSize" | "CGVector" | "_NSRange" | "NSRange" => (16, 7),
        "CGRect" | "NSEdgeInsets" => (32, 7),
        "CGAffineTransform" => (48, 7),
        "CATransform3D" => (128, 7),
        "CGFloat" => (8, 7),
        _ => (8, 7),
    };
    let (_, md) = make_value_type("__C", name, false, metadata::make_vwt(metadata::pod_spec(size, am)));
    g.insert(name.to_string(), md);
    md
}

/// Look up a built-in stdlib / overlay type metadata by `(module, name)`.
/// Nominal type descriptors this runtime builds for the Swift standard library (they register
/// themselves lazily, so name lookups must be able to create them on demand).
pub fn lookup_stdlib_descriptor(mod_name: &str, name: &str) -> Option<u64> {
    if mod_name != "Swift" {
        return None;
    }
    Some(match name {
        "Array" => desc_array(),
        "ContiguousArray" => desc_contiguous_array(),
        "Dictionary" => desc_dictionary(),
        "Set" => desc_set(),
        "Optional" => desc_optional(),
        "Result" => desc_result(),
        "Range" => desc_range(),
        "ClosedRange" => desc_closed_range(),
        "UnsafePointer" => desc_unsafe_pointer(),
        "UnsafeMutablePointer" => desc_unsafe_mutable_pointer(),
        "UnsafeBufferPointer" => desc_unsafe_buffer_pointer(),
        "UnsafeMutableBufferPointer" => desc_unsafe_mutable_buffer_pointer(),
        "IndexingIterator" => desc_indexing_iterator(),
        "_NativeDictionary" => desc_native_dictionary(),
        "_NativeSet" => desc_native_set(),
        "_DictionaryStorage" => desc_dictionary_storage(),
        "_SetStorage" => desc_set_storage(),
        "_ContiguousArrayStorage" => desc_contiguous_array_storage(),
        _ => return None,
    })
}

pub fn lookup_stdlib_type(mod_name: &str, name: &str) -> Option<u64> {
    match (mod_name, name) {
        ("Swift", "Int") => Some(md_int()),
        ("Swift", "Int8") => Some(md_int8()),
        ("Swift", "Int16") => Some(md_int16()),
        ("Swift", "Int32") => Some(md_int32()),
        ("Swift", "Int64") => Some(md_int64()),
        ("Swift", "UInt") => Some(md_uint()),
        ("Swift", "UInt8") => Some(md_uint8()),
        ("Swift", "UInt16") => Some(md_uint16()),
        ("Swift", "UInt32") => Some(md_uint32()),
        ("Swift", "UInt64") => Some(md_uint64()),
        ("Swift", "Bool") => Some(md_bool()),
        ("Swift", "Float") => Some(md_float()),
        ("Swift", "Double") => Some(md_double()),
        ("Swift", "String") => Some(md_string()),
        ("Swift", "Substring") => Some(md_substring()),
        ("Swift", "Character") => Some(md_character()),
        ("Swift", "Never") => Some(md_never()),
        ("Swift", "StaticString") => Some(md_static_string()),
        ("Swift", "ObjectIdentifier") => Some(md_object_identifier()),
        ("Swift", "UnsafeRawPointer") => Some(md_unsafe_raw_pointer()),
        ("Swift", "UnsafeMutableRawPointer") => Some(md_unsafe_mutable_raw_pointer()),
        ("Swift", "Hasher") => Some(md_hasher()),
        ("Foundation", "Data") => Some(super::overlays::md_data()),
        ("Foundation", "URL") => Some(super::overlays::md_url()),
        ("Foundation", "Date") => Some(super::overlays::md_date()),
        ("Foundation", "UUID") => Some(super::overlays::md_uuid()),
        ("Foundation", "Locale") => Some(super::overlays::md_locale()),
        ("Foundation", "CharacterSet") => Some(super::overlays::md_charset()),
        ("CoreGraphics", "CGFloat") => Some(md_double()),
        _ => None,
    }
}

/// Ensure core stdlib types, protocols, and conformances are registered.
pub fn ensure() {
    let _ = (
        md_int(),
        md_uint(),
        md_bool(),
        md_double(),
        md_float(),
        md_string(),
        md_substring(),
        md_character(),
        md_never(),
        desc_array(),
        desc_dictionary(),
        desc_set(),
        desc_optional(),
        string_eq_wt(),
        string_hashable_wt(),
        int_eq_wt(),
        int_hashable_wt(),
        never_error_wt(),
        nserror_error_witness_table(),
        duration_protocol_wt(),
        duration_hashable_wt(),
        duration_custom_string_wt(),
        continuous_clock_wt(),
        suspending_clock_wt(),
        cd_array_seq(),
        cd_array_col(),
        super::collections::array_conformances(),
        super::adaptors::conformances(),
        super::adaptors::repeated_sequence(),
        cd_set_seq(),
        cd_indexing_iterator_st(),
    );
}

// _stdlib_isOSVersionAtLeastOrVariantVersionAtLeast(major, minor, patch, ...) -> Bool
extern "C" fn body_os_version_at_least(f: &mut abi::Frame) {
    let maj = f.arg(0) as i64;
    let min = f.arg(1) as i64;
    let pat = f.arg(2) as i64;
    let cur = (
        crate::frameworks::macos_version::MAJOR,
        crate::frameworks::macos_version::MINOR,
        crate::frameworks::macos_version::PATCH,
    );
    f.ret1((cur >= (maj, min, pat)) as u64);
}
crate::swift_entry!(obuntu_os_version_at_least, body_os_version_at_least);

// _typeName(_ type: Any.Type, qualified: Bool) -> String
extern "C" fn body_type_name(f: &mut abi::Frame) {
    let ty = f.arg(0);
    let qual = (f.arg(1) & 1) != 0;
    let s = generic::type_name(ty, qual);
    let (w0, w1) = rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_type_name, body_type_name);

// _minimumMergeRunLength(_ n: Int) -> Int (TimSort minrun)
extern "C" fn body_min_merge_run(f: &mut abi::Frame) {
    let mut n = f.arg(0) as isize;
    let mut r = 0isize;
    while n >= 64 {
        r |= n & 1;
        n >>= 1;
    }
    f.ret1((n + r) as u64);
}
crate::swift_entry!(obuntu_min_merge_run, body_min_merge_run);

// _CocoaArrayWrapper.endIndex -> Int (NSArray.count)
extern "C" fn body_cocoa_array_end(f: &mut abi::Frame) {
    let ns = f.arg(0);
    let c = if ns != 0 { unsafe { crate::frameworks::objc::msg_send(ns, "count", &[]) } } else { 0 };
    f.ret1(c);
}
crate::swift_entry!(obuntu_cocoa_array_end, body_cocoa_array_end);

// _ArrayBuffer._getElementSlowPath(_ i: Int) -> AnyObject
extern "C" fn body_array_get_slow(f: &mut abi::Frame) {
    let idx = f.arg(0);
    let arr = f.arg(1);
    if arr == 0 {
        f.ret1(0);
        return;
    }
    if heap::bridge_is_objc(arr) {
        let ns = heap::bridge_pointer(arr);
        let obj = unsafe { crate::frameworks::objc::msg_send(ns, "objectAtIndex:", &[idx]) };
        f.ret1(heap::swift_unknownObjectRetain(obj));
    } else {
        let p = heap::bridge_pointer(arr);
        let elem = rd64(p + 32 + idx * 8);
        f.ret1(heap::swift_unknownObjectRetain(elem));
    }
}
crate::swift_entry!(obuntu_array_get_slow, body_array_get_slow);

// Array.subscript(_ index: Int) -> Element (indirect result in rax, index in rdi, arr in rsi, elem_md in rdx)
extern "C" fn body_array_subscript(f: &mut abi::Frame) {
    let out = f.indirect;
    let idx = f.arg(0) as usize;
    let arr = f.arg(1);
    let elem = f.arg(2);
    if arr == 0 || out == 0 || elem == 0 {
        return;
    }
    if heap::bridge_is_objc(arr) {
        let ns = heap::bridge_pointer(arr);
        let item = unsafe { crate::frameworks::objc::msg_send(ns, "objectAtIndex:", &[idx as u64]) };
        if !super::overlays::bridge_objc_to_value(item, out, elem) {
            heap::swift_unknownObjectRetain(item);
            wr64(out, item);
        }
        return;
    }
    let p = heap::bridge_pointer(arr);
    let elems = array_storage_elems(p, elem);
    let stride = metadata::stride_of(elem) as u64;
    metadata::vwt_init_with_copy(elem, out, elems + idx as u64 * stride);
}
crate::swift_entry!(obuntu_array_subscript, body_array_subscript);

// Array<AnyObject> / ContiguousArray<AnyObject> mutating helpers (`_makeUniqueAndReserveCapacityIfNotUnique`, `_endMutation`, `_createNewBuffer`, `_reserveCapacityAssumingUniqueBuffer`, `_appendElementAssumeUniqueAndCapacity`)
extern "C" fn body_array_noop(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_array_noop, body_array_noop);

extern "C" fn body_array_make_unique_anyobj(f: &mut abi::Frame) {
    let sp = f.self_;
    if sp == 0 {
        return;
    }
    let old = rd64(sp);
    let cnt = array_count_of(old);
    let cap = if old == 0 || old == empty_array_storage() || heap::bridge_is_objc(old) {
        0
    } else {
        (rd64(heap::bridge_pointer(old) + 24) >> 1) as usize
    };
    if old == 0 || old == empty_array_storage() || heap::bridge_is_objc(old) || cnt >= cap || !heap::swift_isUniquelyReferenced_native(heap::bridge_pointer(old)) {
        let new_cap = (cap * 2).max(cnt + 1).max(4);
        let elem = metadata::any_object_metadata();
        let (ns, ne) = alloc_array_storage(elem, cnt, new_cap);
        if cnt > 0 && old != 0 {
            if heap::bridge_is_objc(old) {
                let ns_arr = heap::bridge_pointer(old);
                for i in 0..cnt as u64 {
                    let it = unsafe { crate::frameworks::objc::msg_send(ns_arr, "objectAtIndex:", &[i]) };
                    wr64(ne + i * 8, heap::swift_unknownObjectRetain(it));
                }
            } else {
                let oe = array_storage_elems(heap::bridge_pointer(old), elem);
                generic::swift_arrayInitWithCopy(ne, oe, cnt, elem);
            }
        }
        if old != 0 {
            heap::swift_bridgeObjectRelease(old);
        }
        wr64(sp, ns);
    }
}
crate::swift_entry!(obuntu_array_make_unique_anyobj, body_array_make_unique_anyobj);

extern "C" fn body_array_append_assume_anyobj(f: &mut abi::Frame) {
    let old_cnt = f.arg(0) as usize;
    let new_obj = f.arg(1);
    let sp = f.self_;
    if sp == 0 {
        return;
    }
    let storage = heap::bridge_pointer(rd64(sp));
    if storage == 0 || storage == empty_array_storage() {
        return;
    }
    wr64(storage + 32 + old_cnt as u64 * 8, new_obj);
    wr64(storage + 16, (old_cnt + 1) as u64);
}
crate::swift_entry!(obuntu_array_append_assume_anyobj, body_array_append_assume_anyobj);

fn reserve_array_anyobj_impl(sp: u64, min_cap: usize, force_new: bool, grow_for_append: bool) {
    if sp == 0 {
        return;
    }
    let old = rd64(sp);
    let cnt = array_count_of(old);
    let old_cap = if old == 0 || old == empty_array_storage() || heap::bridge_is_objc(old) {
        0
    } else {
        (rd64(heap::bridge_pointer(old) + 24) >> 1) as usize
    };
    if !force_new
        && old_cap >= min_cap
        && old != 0
        && old != empty_array_storage()
        && !heap::bridge_is_objc(old)
        && heap::swift_isUniquelyReferenced_native(heap::bridge_pointer(old))
    {
        return;
    }
    let grown = if grow_for_append { (old_cap * 2).max(min_cap) } else { min_cap };
    let new_cap = grown.max(cnt).max(4);
    let elem = metadata::any_object_metadata();
    let (ns, ne) = alloc_array_storage(elem, cnt, new_cap);
    if cnt > 0 && old != 0 {
        if heap::bridge_is_objc(old) {
            let ns_arr = heap::bridge_pointer(old);
            for i in 0..cnt as u64 {
                let it = unsafe { crate::frameworks::objc::msg_send(ns_arr, "objectAtIndex:", &[i]) };
                wr64(ne + i * 8, heap::swift_unknownObjectRetain(it));
            }
        } else {
            let oe = array_storage_elems(heap::bridge_pointer(old), elem);
            generic::swift_arrayInitWithCopy(ne, oe, cnt, elem);
        }
    }
    if old != 0 {
        heap::swift_bridgeObjectRelease(old);
    }
    wr64(sp, ns);
}

extern "C" fn body_array_reserve_anyobj(f: &mut abi::Frame) {
    let min_cap = (f.arg(0) as usize).saturating_add(1);
    reserve_array_anyobj_impl(f.self_, min_cap, false, true);
}
crate::swift_entry!(obuntu_array_reserve_anyobj, body_array_reserve_anyobj);

extern "C" fn body_array_create_new_buf_anyobj(f: &mut abi::Frame) {
    let buffer_is_unique = (f.arg(0) & 1) != 0;
    let min_cap = f.arg(1) as usize;
    let grow_for_append = (f.arg(2) & 1) != 0;
    reserve_array_anyobj_impl(f.self_, min_cap, !buffer_is_unique, grow_for_append);
}
crate::swift_entry!(obuntu_array_create_new_buf_anyobj, body_array_create_new_buf_anyobj);

// _SetStorage.allocate(capacity:) -> r13 = _SetStorage<Element>.self metadata, rdi = capacity
extern "C" fn body_set_storage_alloc(f: &mut abi::Frame) {
    let cap = f.arg(0) as usize;
    let md = f.self_;
    let is_canon = md >= 0x1000 && md < 0x0000_8000_0000_0000 && (md & 7) == 0;
    let elem = if is_canon && metadata::is_swift_class(md) { rd64(md + 80) } else { f.arg(1) };
    f.ret1(alloc_dict_storage_ex(elem, 0, cap, true));
}
crate::swift_entry!(obuntu_set_storage_alloc, body_set_storage_alloc);

// Set<Element>.init(minimumCapacity:) -> rdi = capacity, rsi = Element metadata, rdx = Hashable WT (no self_!)
extern "C" fn body_set_init_min_cap(f: &mut abi::Frame) {
    let cap = f.arg(0) as usize;
    let elem = f.arg(1);
    f.ret1(alloc_dict_storage_ex(elem, 0, cap, true));
}
crate::swift_entry!(obuntu_set_init_min_cap, body_set_init_min_cap);

// Hashable._rawHashValue(seed:) dispatch thunk
extern "C" fn body_hashable_raw_hash_thunk(f: &mut abi::Frame) {
    let seed = f.arg(0);
    let ty = f.arg(1);
    let wt = f.arg(2);
    if wt != 0 {
        let imp = rd64(wt + 32);
        if imp != 0 && imp != crate::entry_addr!(obuntu_hashable_raw_hash_thunk) {
            let (r, _) = abi::call_self(imp, f.self_, &[seed, ty, wt]);
            f.ret1(r);
            return;
        }
    }
    f.ret1(hash_key_bytes(f.self_, ty) ^ seed);
}
crate::swift_entry!(obuntu_hashable_raw_hash_thunk, body_hashable_raw_hash_thunk);

// Sequence.makeIterator() & IteratorProtocol.next() dispatch thunks
extern "C" fn body_seq_make_iter_thunk(f: &mut abi::Frame) {
    let ty = f.arg(0);
    let wt = f.arg(1);
    if wt != 0 {
        let imp = rd64(wt + 16);
        if imp != 0 && imp != crate::entry_addr!(obuntu_seq_make_iter_thunk) {
            let mut c = abi::SwiftCall { func: imp, self_: f.self_, indirect: f.indirect, ..Default::default() };
            c.gpr[0] = ty;
            c.gpr[1] = wt;
            abi::invoke(&mut c);
            f.ret2(c.ret[0], c.ret[1]);
        }
    }
}
crate::swift_entry!(obuntu_seq_make_iter_thunk, body_seq_make_iter_thunk);

extern "C" fn body_iter_next_thunk(f: &mut abi::Frame) {
    let ty = f.arg(0);
    let wt = f.arg(1);
    if wt != 0 {
        let imp = rd64(wt + 8);
        if imp != 0 && imp != crate::entry_addr!(obuntu_iter_next_thunk) {
            let mut c = abi::SwiftCall { func: imp, self_: f.self_, indirect: f.indirect, ..Default::default() };
            c.gpr[0] = ty;
            c.gpr[1] = wt;
            abi::invoke(&mut c);
            f.ret2(c.ret[0], c.ret[1]);
        }
    }
}
crate::swift_entry!(obuntu_iter_next_thunk, body_iter_next_thunk);

// Collection.isEmpty default implementation

// Array's own `isEmpty` witness: self is the array buffer word.
extern "C" fn body_col_is_empty(f: &mut abi::Frame) {
    let arr = if f.self_ != 0 { rd64(f.self_) } else { f.arg(0) };
    f.ret1((array_count_of(arr) == 0) as u64);
}
crate::swift_entry!(obuntu_col_is_empty, body_col_is_empty);

// String.UTF8View._foreignIndex(_ i: Index, offsetBy: Int) -> Index
extern "C" fn body_string_utf8_offset(f: &mut abi::Frame) {
    let idx = f.arg(0);
    let delta = f.arg(1) as isize;
    let off = ((idx >> 16) as isize).saturating_add(delta).max(0) as u64;
    f.ret1((off << 16) | (idx & 0xffff));
}
crate::swift_entry!(obuntu_string_utf8_offset, body_string_utf8_offset);

// Additional protocols & generic types
pub fn proto_iterator() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "IteratorProtocol", 2, false, 0))
}
pub fn proto_text_output_stream() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "TextOutputStream", 1, false, 0))
}
pub fn proto_newtype_wrapper() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "_SwiftNewtypeWrapper", 2, false, 0))
}
pub fn proto_objc_bridgeable() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "_ObjectiveCBridgeable", 5, false, 0))
}
pub fn proto_strideable() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "Strideable", 4, false, 0))
}
pub fn proto_signed_integer() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| make_protocol("Swift", "SignedInteger", 2, false, 0))
}
pub fn desc_slice() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| make_generic_value_desc("Swift", "Slice", false, 1, metadata::make_vwt(metadata::pod_spec(32, 7)), 0))
}
fn t_default_str_interp() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| make_value_type("Swift", "DefaultStringInterpolation", false, string_vwt()))
}
pub fn md_cgfloat() -> u64 { t_cgfloat().1 }
fn t_cgfloat() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| make_value_type("CoreGraphics", "CGFloat", false, metadata::builtins().f64))
}

/// Resolve `libswiftCore` stdlib symbols (mangled `_$s...` and C-level stdlib symbols).
// CollectionOfOne.init(_: __owned Element): laid out as its element
extern "C" fn body_collection_of_one(f: &mut abi::Frame) {
    metadata::vwt_init_with_take(f.arg(1), f.indirect, f.arg(0));
}
crate::swift_entry!(obuntu_collection_of_one, body_collection_of_one);

// SetAlgebra.init(): the empty set
extern "C" fn body_set_algebra_init(f: &mut abi::Frame) {
    let self_md = f.self_;
    if generic::descriptor_of(self_md) == desc_set() {
        wr64(f.indirect, empty_set_singleton());
    } else {
        unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, metadata::size_of(self_md)) };
    }
}
crate::swift_entry!(obuntu_set_algebra_init, body_set_algebra_init);

// SetAlgebra.init<S: Sequence>(_ sequence: S) where S.Element == Self.Element
// Indirect return in rax (`f.indirect`), Self metatype in r13 (`f.self_`).
extern "C" fn body_set_algebra_init_seq(f: &mut abi::Frame) {
    let dst = f.indirect;
    let self_md = f.self_;
    if dst != 0 {
        let sz = if self_md != 0 { metadata::size_of(self_md).max(8) } else { 8 };
        unsafe { std::ptr::write_bytes(dst as *mut u8, 0, sz) };
    }
    // If Self is a known OptionSet/SetAlgebra with raw integer storage and S is Array<Self>,
    // OR the bits of each element into *dst; if Self is Swift.Set, allocate a Set storage.
    let seq_ptr = f.arg(0);
    let seq_md = f.arg(1);
    if dst != 0 && self_md != 0 && seq_ptr != 0 && seq_md != 0 {
        let self_sz = metadata::size_of(self_md);
        let seq_desc = generic::descriptor_of(seq_md);
        if seq_desc == desc_array() && (self_sz == 1 || self_sz == 2 || self_sz == 4 || self_sz == 8) {
            let elem_md = rd64(generic::generic_args_ptr(seq_md));
            let storage = rd64(seq_ptr);
            let elem_sz = if elem_md != 0 { metadata::size_of(elem_md) } else { self_sz };
            if storage != 0 && elem_sz == self_sz {
                let count = rd64(storage + 16) as usize;
                let align_mask = if elem_md != 0 { metadata::align_mask_of(elem_md) } else { 7 };
                let base = storage + ((32 + align_mask) & !align_mask) as u64;
                let stride = if elem_md != 0 { metadata::stride_of(elem_md).max(1) } else { self_sz };
                let mut bits = 0u64;
                for i in 0..count {
                    let ep = base + (i * stride) as u64;
                    let v = match self_sz {
                        1 => abi::rd8(ep) as u64,
                        2 => abi::rd16(ep) as u64,
                        4 => abi::rd32(ep) as u64,
                        _ => rd64(ep),
                    };
                    bits |= v;
                }
                match self_sz {
                    1 => abi::wr8(dst, bits as u8),
                    2 => abi::wr16(dst, bits as u16),
                    4 => abi::wr32(dst, bits as u32),
                    _ => wr64(dst, bits),
                }
            }
        } else if generic::descriptor_of(self_md) == desc_set() {
            wr64(dst, empty_set_singleton());
        }
    }
    f.ret1(dst);
}
crate::swift_entry!(obuntu_set_algebra_init_seq, body_set_algebra_init_seq);

// String.init<Subject>(reflecting:) -> rdi = *const Subject, rsi = Subject metadata -> (rax, rdx) = String
extern "C" fn body_string_reflecting(f: &mut abi::Frame) {
    let ptr = f.arg(0);
    let md = f.arg(1);
    let s = describe_value(ptr, md);
    let (w0, w1) = rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_string_reflecting, body_string_reflecting);

fn write_to_text_stream(s: &str, target_ptr: u64, target_md: u64, target_wt: u64) {
    if target_ptr == 0 {
        return;
    }
    if target_md == md_string() {
        let mut cur = string_to_rust(rd64(target_ptr), rd64(target_ptr + 8));
        string_release(rd64(target_ptr), rd64(target_ptr + 8));
        cur.push_str(s);
        let (w0, w1) = rust_to_string(&cur);
        wr64(target_ptr, w0);
        wr64(target_ptr + 8, w1);
        return;
    }
    if target_wt != 0 {
        let write_fn = rd64(target_wt + 8);
        if write_fn != 0 {
            let (w0, w1) = rust_to_string(s);
            abi::call_self(write_fn, target_ptr, &[w0, w1]);
        }
    }
}

// Swift._print_unlocked<T, Target: TextOutputStream>(_ value: T, _ target: inout Target)
extern "C" fn body_print_unlocked(f: &mut abi::Frame) {
    let val_ptr = f.arg(0);
    let target_ptr = f.arg(1);
    let t_md = f.arg(2);
    let target_md = f.arg(3);
    let target_wt = f.arg(4);
    let s = describe_value(val_ptr, t_md);
    write_to_text_stream(&s, target_ptr, target_md, target_wt);
}
crate::swift_entry!(obuntu_print_unlocked, body_print_unlocked);

extern "C" fn body_double_write_to(f: &mut abi::Frame) {
    let v = f64::from_bits(f.xmm[0]);
    write_to_text_stream(&format!("{v}"), f.arg(0), f.arg(1), f.arg(2));
}
crate::swift_entry!(obuntu_double_write_to, body_double_write_to);

extern "C" fn body_float_write_to(f: &mut abi::Frame) {
    let v = f32::from_bits(f.xmm[0] as u32);
    write_to_text_stream(&format!("{v}"), f.arg(0), f.arg(1), f.arg(2));
}
crate::swift_entry!(obuntu_float_write_to, body_float_write_to);

extern "C" fn body_char_write_to(f: &mut abi::Frame) {
    let s = string_to_rust(f.arg(0), f.arg(1));
    write_to_text_stream(&s, f.arg(2), f.arg(3), f.arg(4));
}
crate::swift_entry!(obuntu_char_write_to, body_char_write_to);

extern "C" fn body_double_desc(f: &mut abi::Frame) {
    let v = f64::from_bits(f.xmm[0]);
    let (w0, w1) = rust_to_string(&format!("{v}"));
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_double_desc, body_double_desc);

extern "C" fn body_float_desc(f: &mut abi::Frame) {
    let v = f32::from_bits(f.xmm[0] as u32);
    let (w0, w1) = rust_to_string(&format!("{v}"));
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_float_desc, body_float_desc);

extern "C" fn body_int_proto_desc(f: &mut abi::Frame) {
    let md = f.arg(0);
    let s = describe_value(f.self_, md);
    let (w0, w1) = rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_int_proto_desc, body_int_proto_desc);

extern "C" fn body_static_string_desc(f: &mut abi::Frame) {
    let ptr = f.arg(0);
    let len = f.arg(1) as usize;
    let s = if ptr != 0 && len > 0 {
        let sl = unsafe { std::slice::from_raw_parts(ptr as *const u8, len.min(1 << 20)) };
        String::from_utf8_lossy(sl).into_owned()
    } else {
        String::new()
    };
    let (w0, w1) = rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_static_string_desc, body_static_string_desc);

extern "C" fn body_interp_append_any(f: &mut abi::Frame) {
    let val_ptr = f.arg(0);
    let val_md = f.arg(1);
    let s = describe_value(val_ptr, val_md);
    if f.self_ != 0 {
        let mut cur = string_to_rust(rd64(f.self_), rd64(f.self_ + 8));
        string_release(rd64(f.self_), rd64(f.self_ + 8));
        cur.push_str(&s);
        let (w0, w1) = rust_to_string(&cur);
        wr64(f.self_, w0);
        wr64(f.self_ + 8, w1);
    }
}
crate::swift_entry!(obuntu_interp_append_any, body_interp_append_any);

/// Element count of a `Dictionary` / `Set` storage word (native or Cocoa-backed).
fn hashed_count(raw: u64) -> u64 {
    if raw == 0 || raw == empty_dict_singleton() || raw == empty_set_singleton() {
        return 0;
    }
    if heap::bridge_is_objc(raw) {
        return unsafe { crate::frameworks::objc::msg_send(heap::bridge_pointer(raw), "count", &[]) };
    }
    rd64(raw + 16)
}

// Dictionary.count / Set.count getters: x0 = self storage, then the generic arguments
extern "C" fn body_dict_count(f: &mut abi::Frame) {
    f.ret1(hashed_count(f.arg(0)));
}
crate::swift_entry!(obuntu_dict_count, body_dict_count);

extern "C" fn body_dict_is_empty(f: &mut abi::Frame) {
    f.ret1(u64::from(hashed_count(f.arg(0)) == 0));
}
crate::swift_entry!(obuntu_dict_is_empty, body_dict_is_empty);

extern "C" fn body_noop_swift(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_stdlib_noop, body_noop_swift);

extern "C" fn body_coll_description(f: &mut abi::Frame) {
    let (w0, w1) = rust_to_string("[]");
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_coll_description, body_coll_description);

pub fn hash_swift_key(key_ptr: u64, key_ty: u64, key_wt: u64, seed: u64) -> u64 {
    if key_ty == md_string() {
        let s = string_to_rust(rd64(key_ptr), rd64(key_ptr + 8));
        let mut h = [0u64; 8];
        let hp = h.as_mut_ptr() as u64;
        hasher_init(hp, seed);
        hasher_combine_bytes(hp, s.as_bytes());
        hasher_combine_bytes(hp, &[0xff]);
        return hasher_finalize(hp);
    }
    if key_wt >= 0x10000 && key_wt < 0x0000_8000_0000_0000 {
        let raw_hash_fn = rd64(key_wt + 32);
        if raw_hash_fn >= 0x10000 && raw_hash_fn < 0x0000_8000_0000_0000 {
            return abi::call_self(raw_hash_fn, key_ptr, &[seed, key_ty, key_wt]).0;
        }
        let hash_into_fn = rd64(key_wt + 24);
        if hash_into_fn >= 0x10000 && hash_into_fn < 0x0000_8000_0000_0000 {
            let mut h = [0u64; 8];
            let hp = h.as_mut_ptr() as u64;
            hasher_init(hp, seed);
            abi::call_self(hash_into_fn, key_ptr, &[hp, key_ty, key_wt]);
            return hasher_finalize(hp);
        }
    }
    let sz = if key_ty != 0 { metadata::size_of(key_ty).min(256) } else { 8 };
    let bytes = unsafe { std::slice::from_raw_parts(key_ptr as *const u8, sz) };
    siphash13(seed, bytes)
}

fn eq_swift_key(a: u64, b: u64, key_ty: u64, key_wt: u64) -> bool {
    if key_ty == md_string() {
        return string_to_rust(rd64(a), rd64(a + 8)) == string_to_rust(rd64(b), rd64(b + 8));
    }
    if key_wt >= 0x10000 && key_wt < 0x0000_8000_0000_0000 {
        let eq_wt = rd64(key_wt + 8);
        if eq_wt >= 0x10000 && eq_wt < 0x0000_8000_0000_0000 {
            let eq_fn = rd64(eq_wt + 8);
            if eq_fn >= 0x10000 && eq_fn < 0x0000_8000_0000_0000 {
                return abi::call_self(eq_fn, key_ty, &[a, b, key_ty, eq_wt]).0 & 1 != 0;
            }
        }
    }
    let sz = if key_ty != 0 { metadata::size_of(key_ty).min(256) } else { 8 };
    let sa = unsafe { std::slice::from_raw_parts(a as *const u8, sz) };
    let sb = unsafe { std::slice::from_raw_parts(b as *const u8, sz) };
    sa == sb
}

fn dict_find_bucket(storage: u64, key_ty: u64, key_wt: u64, key_ptr: u64) -> Option<usize> {
    if storage == 0 || storage == empty_dict_singleton() || storage == empty_set_singleton() {
        return None;
    }
    let scale = rd8(storage + 32);
    let nb = dict_bucket_count(scale);
    if nb == 0 {
        return None;
    }
    let seed = rd64(storage + 40);
    let h = hash_swift_key(key_ptr, key_ty, key_wt, seed);
    let mask = nb - 1;
    let raw_keys = rd64(storage + 48);
    let kstride = metadata::stride_of(key_ty).max(1) as u64;
    let mut b = (h as usize) & mask;
    for _ in 0..nb {
        let word = rd64(storage + 64 + ((b >> 6) as u64) * 8);
        let bit = 1u64 << (b & 63);
        if word & bit == 0 {
            return None;
        }
        if eq_swift_key(raw_keys + (b as u64) * kstride, key_ptr, key_ty, key_wt) {
            return Some(b);
        }
        b = (b + 1) & mask;
    }
    None
}

/// Iterate occupied bucket pointers `(key_ptr, val_ptr)` of a native `_DictionaryStorage` / `_SetStorage`.
pub fn dict_occupied_entries(storage: u64, key_ty: u64, val_ty: u64, is_set: bool) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    if storage < 0x1000 || storage == empty_dict_singleton() || storage == empty_set_singleton() {
        return out;
    }
    let scale = rd8(storage + 32);
    let nb = dict_bucket_count(scale);
    if nb == 0 {
        return out;
    }
    let raw_keys = rd64(storage + 48);
    let raw_vals = if is_set { 0 } else { rd64(storage + 56) };
    let kstride = metadata::stride_of(key_ty).max(1) as u64;
    let vstride = if is_set || val_ty == 0 { 0 } else { metadata::stride_of(val_ty).max(1) as u64 };
    for b in 0..nb {
        let word = rd64(storage + 64 + ((b >> 6) as u64) * 8);
        if word & (1u64 << (b & 63)) != 0 {
            let kp = raw_keys + (b as u64) * kstride;
            let vp = if is_set { 0 } else { raw_vals + (b as u64) * vstride };
            out.push((kp, vp));
        }
    }
    out
}

/// Insert a `(key, val)` (or `key` for `is_set`) into a freshly-allocated `_DictionaryStorage` / `_SetStorage`
/// with sufficient capacity, taking ownership of `key_ptr` and `val_ptr`.
pub fn dict_insert_take(storage: u64, key_ty: u64, val_ty: u64, key_wt: u64, key_ptr: u64, val_ptr: u64, is_set: bool) -> bool {
    if storage < 0x1000 || storage == empty_dict_singleton() || storage == empty_set_singleton() {
        return false;
    }
    let scale = rd8(storage + 32);
    let nb = dict_bucket_count(scale);
    if nb == 0 {
        return false;
    }
    let seed = rd64(storage + 40);
    let h = hash_swift_key(key_ptr, key_ty, key_wt, seed);
    let mask = nb - 1;
    let raw_keys = rd64(storage + 48);
    let raw_vals = if is_set { 0 } else { rd64(storage + 56) };
    let kstride = metadata::stride_of(key_ty).max(1) as u64;
    let vstride = if is_set || val_ty == 0 { 0 } else { metadata::stride_of(val_ty).max(1) as u64 };
    let mut b = (h as usize) & mask;
    for _ in 0..nb {
        let word_addr = storage + 64 + ((b >> 6) as u64) * 8;
        let word = rd64(word_addr);
        let bit = 1u64 << (b & 63);
        if word & bit == 0 {
            metadata::vwt_init_with_take(key_ty, raw_keys + (b as u64) * kstride, key_ptr);
            if !is_set && val_ty != 0 && val_ptr != 0 {
                metadata::vwt_init_with_take(val_ty, raw_vals + (b as u64) * vstride, val_ptr);
            }
            wr64(word_addr, word | bit);
            wr64(storage + 16, rd64(storage + 16) + 1);
            return true;
        }
        if eq_swift_key(raw_keys + (b as u64) * kstride, key_ptr, key_ty, key_wt) {
            metadata::vwt_destroy(key_ty, key_ptr);
            if !is_set && val_ty != 0 && val_ptr != 0 {
                metadata::vwt_assign_with_take(val_ty, raw_vals + (b as u64) * vstride, val_ptr);
            }
            return true;
        }
        b = (b + 1) & mask;
    }
    false
}

fn array_elements_base(obj: u64, am: usize) -> u64 {
    let a = am.max(7);
    obj + ((32 + a) & !a) as u64
}

// Dictionary.merge(_ other: [Key: Value], uniquingKeysWith combine: (Value, Value) throws -> Value) rethrows
// self (mutating &Dictionary) in f.self_, other in arg(0), combine_fn in arg(1), combine_ctx in arg(2),
// Key in arg(3), Value in arg(4), Key:Hashable wt in arg(5)
pub(crate) fn dict_merge_into(
    self_slot: u64,
    other: u64,
    combine_fn: u64,
    combine_ctx: u64,
    k_ty: u64,
    v_ty: u64,
    k_wt: u64,
) -> u64 {
    if std::env::var_os("OBUNTU_MAC_SWIFT_TRACE").is_some() {
        eprintln!("dict_merge_into self_slot={self_slot:#x} other={other:#x} fn={combine_fn:#x} ctx={combine_ctx:#x} k={k_ty:#x} v={v_ty:#x} wt={k_wt:#x}");
    }
    if self_slot < 0x1000 || other < 0x1000 || other == empty_dict_singleton() {
        return 0;
    }
    let other = if heap::bridge_is_objc(other) {
        super::overlays::bridge_nsdict_to_dict(heap::bridge_pointer(other), k_ty, v_ty)
    } else {
        heap::bridge_pointer(other)
    };
    if other < 0x1000 || other == empty_dict_singleton() {
        return 0;
    }
    let other_scale = rd8(other + 32);
    let other_nb = dict_bucket_count(other_scale);
    let other_count = rd64(other + 16) as usize;
    if other_nb == 0 || other_count == 0 {
        return 0;
    }
    let raw_dst = rd64(self_slot);
    let mut dst = if raw_dst >= 0x1000 && heap::bridge_is_objc(raw_dst) {
        let converted = super::overlays::bridge_nsdict_to_dict(heap::bridge_pointer(raw_dst), k_ty, v_ty);
        heap::swift_bridgeObjectRelease(raw_dst);
        wr64(self_slot, converted);
        converted
    } else {
        raw_dst
    };
    let cur_count = if dst >= 0x1000 && dst != empty_dict_singleton() { rd64(dst + 16) as usize } else { 0 };
    let need = cur_count + other_count;
    let dst_cap = if dst >= 0x1000 && dst != empty_dict_singleton() { rd64(dst + 24) as usize } else { 0 };
    if dst == 0 || dst == empty_dict_singleton() || need > dst_cap || !heap::swift_isUniquelyReferenced_nonNull_native(dst) {
        let new_dst = dict_rehash(dst, k_ty, v_ty, k_wt, need.max(4), false);
        if dst >= 0x1000 && dst != empty_dict_singleton() {
            heap::swift_bridgeObjectRelease(dst);
        }
        wr64(self_slot, new_dst);
        dst = new_dst;
    }
    let kstride = metadata::stride_of(k_ty).max(1) as u64;
    let vstride = metadata::stride_of(v_ty).max(1) as u64;
    let vsize = metadata::size_of(v_ty).max(8);
    let other_keys = rd64(other + 48);
    let other_vals = rd64(other + 56);
    let dst_vals = rd64(dst + 56);
    let dst_seed = rd64(dst + 40);
    for b in 0..other_nb {
        let word = rd64(other + 64 + ((b >> 6) as u64) * 8);
        if word & (1u64 << (b & 63)) == 0 {
            continue;
        }
        let kp = other_keys + (b as u64) * kstride;
        let vp = other_vals + (b as u64) * vstride;
        if let Some(existing_b) = dict_find_bucket(dst, k_ty, k_wt, kp) {
            let cur_vp = dst_vals + (existing_b as u64) * vstride;
            if combine_fn != 0 {
                let mut tmp = vec![0u8; vsize + 16];
                let mut c = abi::SwiftCall {
                    func: combine_fn,
                    self_: combine_ctx,
                    indirect: tmp.as_mut_ptr() as u64,
                    gpr: [cur_vp, vp, 0, 0, 0, 0],
                    ..Default::default()
                };
                abi::invoke(&mut c);
                if c.error != 0 {
                    return c.error;
                }
                metadata::vwt_destroy(v_ty, cur_vp);
                metadata::vwt_init_with_take(v_ty, cur_vp, tmp.as_mut_ptr() as u64);
            } else {
                metadata::vwt_destroy(v_ty, cur_vp);
                metadata::vwt_init_with_copy(v_ty, cur_vp, vp);
            }
        } else {
            let h = hash_swift_key(kp, k_ty, k_wt, dst_seed);
            dict_storage_insert(dst, k_ty, v_ty, kp, vp, h, false);
        }
    }
    0
}

fn unpack_dict_merge_types(f: &abi::Frame) -> (u64, u64, u64) {
    let a3 = f.arg(3);
    if a3 >= 0x1000 && rd64(a3 + 8) == desc_dictionary() {
        return (rd64(a3 + 16), rd64(a3 + 24), rd64(a3 + 32));
    }
    (a3, f.arg(4), f.arg(5))
}

extern "C" fn body_dict_merge(f: &mut abi::Frame) {
    let other = f.arg(0);
    let combine_fn = f.arg(1);
    let combine_ctx = f.arg(2);
    let (k_ty, v_ty, k_wt) = unpack_dict_merge_types(f);
    let err = dict_merge_into(f.self_, other, combine_fn, combine_ctx, k_ty, v_ty, k_wt);
    if err != 0 {
        f.error = err;
    }
}
crate::swift_entry!(obuntu_dict_merge, body_dict_merge);

extern "C" fn body_dict_merging(f: &mut abi::Frame) {
    let other = f.arg(0);
    let combine_fn = f.arg(1);
    let combine_ctx = f.arg(2);
    let (k_ty, v_ty, k_wt) = unpack_dict_merge_types(f);
    let mut copy = if f.self_ >= 0x1000 { heap::swift_retain(f.self_) } else { empty_dict_singleton() };
    let err = dict_merge_into(&mut copy as *mut u64 as u64, other, combine_fn, combine_ctx, k_ty, v_ty, k_wt);
    if err != 0 {
        f.error = err;
        f.ret1(empty_dict_singleton());
    } else {
        f.ret1(copy);
    }
}
crate::swift_entry!(obuntu_dict_merging, body_dict_merging);

// Dictionary.init(dictionaryLiteral: (Key, Value)...) -> Dictionary<Key, Value>
extern "C" fn body_dict_init_literal(f: &mut abi::Frame) {
    let arr_storage = f.arg(0);
    let k_ty = f.arg(1);
    let v_ty = f.arg(2);
    let k_wt = f.arg(3);
    if arr_storage == 0 || arr_storage == empty_array_storage() {
        f.ret1(empty_dict_singleton());
        return;
    }
    let n = rd64(arr_storage + 16) as usize;
    if n == 0 {
        f.ret1(empty_dict_singleton());
        return;
    }
    let storage = alloc_dict_storage(k_ty, v_ty, n.max(4));
    let seed = rd64(storage + 40);
    let ksize = metadata::size_of(k_ty);
    let kam = metadata::align_mask_of(k_ty);
    let vam = metadata::align_mask_of(v_ty);
    let v_off = (ksize + vam) & !vam;
    let pair_am = kam.max(vam);
    let pair_stride = ((v_off + metadata::size_of(v_ty)) + pair_am) & !pair_am;
    let base = array_elements_base(arr_storage, pair_am);
    for i in 0..n {
        let elt = base + (i * pair_stride) as u64;
        let k_ptr = elt;
        let v_ptr = elt + v_off as u64;
        let h = hash_swift_key(k_ptr, k_ty, k_wt, seed);
        dict_storage_insert(storage, k_ty, v_ty, k_ptr, v_ptr, h, false);
    }
    f.ret1(storage);
}
crate::swift_entry!(obuntu_dict_init_literal, body_dict_init_literal);

fn dict_rehash(old: u64, mut k_ty: u64, mut v_ty: u64, mut k_wt: u64, min_cap: usize, is_set: bool) -> u64 {
    if k_ty >= 0x1000 && rd64(k_ty + 8) == desc_dictionary() {
        let md = k_ty;
        k_ty = rd64(md + 16);
        v_ty = rd64(md + 24);
        k_wt = rd64(md + 32);
    } else if !is_set && v_ty == 0 && old >= 0x1000 && old != empty_dict_singleton() && old != empty_set_singleton() {
        let omd = rd64(old);
        if omd >= 0x1000 && rd64(omd + 64) == desc_dictionary_storage() {
            if k_ty == 0 { k_ty = rd64(omd + 80); }
            v_ty = rd64(omd + 88);
        }
    }
    let old_cap = if old == 0 || old == empty_dict_singleton() || old == empty_set_singleton() {
        0
    } else {
        rd64(old + 24) as usize
    };
    if !is_set && v_ty == 0 && std::env::var_os("OBUNTU_MAC_SWIFT_GUARD").is_some() {
        eprintln!("  [caller=dict_rehash] old={old:#x} k_ty={k_ty:#x} v_ty={v_ty:#x} k_wt={k_wt:#x} min_cap={min_cap} lr={}", crate::loader::describe_mac_only(crate::rosetta::current_guest_lr()));
    }
    let new_cap = min_cap.max(old_cap * 2).max(4);
    let fresh = alloc_dict_storage_ex(k_ty, v_ty, new_cap, is_set);
    if old != 0 && old != empty_dict_singleton() && old != empty_set_singleton() {
        let nb = dict_bucket_count(rd8(old + 32));
        let ok = rd64(old + 48);
        let ov = if is_set { 0 } else { rd64(old + 56) };
        let ks = metadata::stride_of(k_ty) as u64;
        let vs = if is_set { 0 } else { metadata::stride_of(v_ty) as u64 };
        let seed = rd64(fresh + 40);
        for b in 0..nb {
            let w = rd64(old + 64 + ((b >> 6) as u64) * 8);
            if (w & (1u64 << (b & 63))) != 0 {
                let kp = ok + (b as u64) * ks;
                let vp = if is_set { 0 } else { ov + (b as u64) * vs };
                let h = hash_swift_key(kp, k_ty, k_wt, seed);
                dict_storage_insert(fresh, k_ty, v_ty, kp, vp, h, false);
            }
        }
    }
    fresh
}

// ---------------------------------------------------------------- Native hashed-collection ABI
//
// Calling conventions (from Swift IRGen, confirmed against arm64 call sites):
// * struct `self` passed by value (non-mutating `Dictionary` / `_NativeDictionary` / `Set` methods)
//   is an ordinary argument after the formal parameters, followed by the generic arguments
//   `Key, Value, Key: Hashable` (or `Element, Element: Hashable`);
// * `mutating` methods take `inout self` in the context register and a single generic argument:
//   the metadata of the `inout` type itself (GenericLValueMetadata), e.g. `Dictionary<K, V>`;
// * a sole indirect result with no direct results goes in the indirect-result register (x8/rax);
//   otherwise indirect results are leading ordinary arguments.

fn hashable_wt_of(ty: u64) -> u64 {
    if ty == 0 { 0 } else { conformance::swift_conformsToProtocol2(ty, proto_hashable()) }
}

/// `(Key, Value, Key: Hashable)` of a mutating Dictionary/_NativeDictionary method from its
/// GenericLValueMetadata argument (falls back to three separate arguments).
fn dict_lvalue_types(a: u64, b: u64, c: u64) -> (u64, u64, u64) {
    if a >= 0x10000 && metadata::kind(a) == metadata::K_STRUCT {
        let d = rd64(a + 8);
        if d == desc_dictionary() || d == desc_native_dictionary() {
            let ga = generic::generic_args_ptr(a);
            let (k, v, wt) = (rd64(ga), rd64(ga + 8), rd64(ga + 16));
            return (k, v, if wt == 0 { hashable_wt_of(k) } else { wt });
        }
    }
    (a, b, if c == 0 { hashable_wt_of(a) } else { c })
}

/// `Element` of a mutating `Array`/`ContiguousArray` method: Swift's `inout` ABI
/// passes `Array<Element>`/`ContiguousArray<Element>` metadata rather than `Element` alone.
pub fn array_lvalue_elem(a: u64) -> u64 {
    if a >= 0x10000 && metadata::kind(a) == metadata::K_STRUCT {
        let d = rd64(a + 8);
        if d == desc_array() || d == desc_contiguous_array() {
            return rd64(generic::generic_args_ptr(a));
        }
    }
    a
}

/// `(Element, Element: Hashable)` of a mutating Set/_NativeSet method.
pub(crate) fn set_lvalue_types(a: u64, b: u64) -> (u64, u64) {
    if a >= 0x10000 && metadata::kind(a) == metadata::K_STRUCT {
        let d = rd64(a + 8);
        if d == desc_set() || d == desc_native_set() {
            let ga = generic::generic_args_ptr(a);
            let (e, wt) = (rd64(ga), rd64(ga + 8));
            return (e, if wt == 0 { hashable_wt_of(e) } else { wt });
        }
    }
    (a, if b == 0 { hashable_wt_of(a) } else { b })
}

fn is_empty_hashed_storage(s: u64) -> bool {
    s == 0 || s == empty_dict_singleton() || s == empty_set_singleton()
}

fn hashed_release(s: u64) {
    if !is_empty_hashed_storage(s) {
        heap::swift_bridgeObjectRelease(s);
    }
}

#[inline]
fn bucket_occupied(storage: u64, b: usize) -> bool {
    (rd64(storage + 64 + ((b >> 6) as u64) * 8) >> (b & 63)) & 1 != 0
}

#[inline]
fn bucket_set(storage: u64, b: usize, on: bool) {
    let a = storage + 64 + ((b >> 6) as u64) * 8;
    let bit = 1u64 << (b & 63);
    wr64(a, if on { rd64(a) | bit } else { rd64(a) & !bit });
}

/// `_HashTable.find`: the bucket holding `key`, or the hole where it would be inserted.
pub fn hashed_find(storage: u64, k_ty: u64, k_wt: u64, key_ptr: u64) -> (usize, bool) {
    if is_empty_hashed_storage(storage) {
        return (0, false);
    }
    let nb = dict_bucket_count(rd8(storage + 32));
    if nb == 0 {
        return (0, false);
    }
    let mask = nb - 1;
    let ks = metadata::stride_of(k_ty).max(1) as u64;
    let keys = rd64(storage + 48);
    let mut b = (hash_swift_key(key_ptr, k_ty, k_wt, rd64(storage + 40)) as usize) & mask;
    for _ in 0..nb {
        if !bucket_occupied(storage, b) {
            return (b, false);
        }
        if eq_swift_key(keys + b as u64 * ks, key_ptr, k_ty, k_wt) {
            return (b, true);
        }
        b = (b + 1) & mask;
    }
    (0, false)
}

/// `_DictionaryStorage.copy(original:)` + element copies: same scale, age and seed, every
/// element at the same bucket, so bucket indices computed on `old` stay valid.
fn hashed_clone(old: u64, k_ty: u64, v_ty: u64, is_set: bool) -> u64 {
    let scale = rd8(old + 32);
    let fresh = alloc_dict_storage_with_scale(k_ty, v_ty, scale, rd32(old + 36), rd64(old + 40), is_set);
    let nb = dict_bucket_count(scale);
    let words = (nb + 63) / 64;
    for w in 0..words as u64 {
        wr64(fresh + 64 + w * 8, rd64(old + 64 + w * 8));
    }
    let ks = metadata::stride_of(k_ty) as u64;
    let vs = if is_set { 0 } else { metadata::stride_of(v_ty) as u64 };
    let (ok, ov, fk, fv) = (rd64(old + 48), rd64(old + 56), rd64(fresh + 48), rd64(fresh + 56));
    for b in 0..nb {
        if bucket_occupied(old, b) {
            metadata::vwt_init_with_copy(k_ty, fk + b as u64 * ks, ok + b as u64 * ks);
            if !is_set {
                metadata::vwt_init_with_copy(v_ty, fv + b as u64 * vs, ov + b as u64 * vs);
            }
        }
    }
    wr64(fresh + 16, rd64(old + 16));
    fresh
}

/// `_NativeDictionary.ensureUnique(isUnique:capacity:)` / `_NativeSet.ensureUnique`:
/// unique + fits: nothing; unique: resize (`true`); shared + fits: same-layout copy (`false`);
/// shared: copy and resize (`true`). The storage slot is updated and the old reference released.
fn hashed_ensure_unique(slot: u64, is_unique: bool, capacity: usize, k_ty: u64, v_ty: u64, k_wt: u64, is_set: bool) -> bool {
    let old = rd64(slot);
    let empty = is_empty_hashed_storage(old);
    let cur_cap = if empty { 0 } else { rd64(old + 24) as usize };
    let is_unique = is_unique && !empty;
    if capacity <= cur_cap && is_unique {
        return false;
    }
    if !empty && capacity <= cur_cap {
        let fresh = hashed_clone(old, k_ty, v_ty, is_set);
        wr64(slot, fresh);
        hashed_release(old);
        return false;
    }
    let fresh = dict_rehash(old, k_ty, v_ty, k_wt, capacity.max(cur_cap), is_set);
    wr64(slot, fresh);
    hashed_release(old);
    true
}

/// `_HashTable.delete(at:with:)`: backward-shift deletion keeping every probe chain intact.
/// The element at `bucket` must already have been moved out or destroyed.
fn hashed_delete_at(storage: u64, bucket: usize, k_ty: u64, v_ty: u64, k_wt: u64, is_set: bool) {
    let nb = dict_bucket_count(rd8(storage + 32));
    if nb == 0 {
        return;
    }
    let mask = nb - 1;
    let ks = metadata::stride_of(k_ty) as u64;
    let vs = if is_set { 0 } else { metadata::stride_of(v_ty) as u64 };
    let (keys, vals, seed) = (rd64(storage + 48), rd64(storage + 56), rd64(storage + 40));
    let mut hole = bucket;
    let mut cand = (hole + 1) & mask;
    if bucket_occupied(storage, cand) {
        let mut p = (bucket + nb - 1) & mask;
        while bucket_occupied(storage, p) {
            p = (p + nb - 1) & mask;
        }
        let start = (p + 1) & mask;
        while bucket_occupied(storage, cand) {
            let ideal = (hash_swift_key(keys + cand as u64 * ks, k_ty, k_wt, seed) as usize) & mask;
            let c0 = ideal >= start;
            let c1 = ideal <= hole;
            if if start <= hole { c0 && c1 } else { c0 || c1 } {
                metadata::vwt_init_with_take(k_ty, keys + hole as u64 * ks, keys + cand as u64 * ks);
                if !is_set {
                    metadata::vwt_init_with_take(v_ty, vals + hole as u64 * vs, vals + cand as u64 * vs);
                }
                hole = cand;
            }
            cand = (cand + 1) & mask;
        }
    }
    bucket_set(storage, hole, false);
    wr64(storage + 16, rd64(storage + 16).saturating_sub(1));
}

/// The native storage of a mutable `Dictionary` / `Set` value: Cocoa-backed storage is
/// converted to native storage first (as `Dictionary._Variant.ensureUniqueNative` does).
fn hashed_native_slot(slot: u64, k_ty: u64, v_ty: u64, is_set: bool) -> u64 {
    let raw = rd64(slot);
    if raw >= 0x1000 && !is_empty_hashed_storage(raw) && heap::bridge_is_objc(raw) {
        let ns = heap::bridge_pointer(raw);
        let native = if is_set {
            super::overlays::bridge_nsset_to_set(ns, k_ty)
        } else {
            super::overlays::bridge_nsdict_to_dict(ns, k_ty, v_ty)
        };
        heap::swift_bridgeObjectRelease(raw);
        wr64(slot, native);
        return native;
    }
    if raw == 0 {
        let e = if is_set { empty_set_singleton() } else { empty_dict_singleton() };
        wr64(slot, e);
        return e;
    }
    // Strip any non-ObjC bridge spare/immortal tag bits so native storage dereferences stay canonical.
    let clean = raw & 0x0000_ffff_ffff_fff8;
    if clean != raw {
        if clean < 0x1000 {
            let e = if is_set { empty_set_singleton() } else { empty_dict_singleton() };
            wr64(slot, e);
            return e;
        }
        wr64(slot, clean);
        return clean;
    }
    raw
}

fn slot_is_unique(slot: u64) -> bool {
    let s = rd64(slot);
    !is_empty_hashed_storage(s) && !heap::bridge_is_objc(s) && heap::swift_isUniquelyReferenced_nonNull_native(heap::bridge_pointer(s))
}

// _NativeDictionary.ensureUnique(isUnique: Bool, capacity: Int) -> Bool   [mutating]
extern "C" fn body_ndict_ensure_unique(f: &mut abi::Frame) {
    let (k_ty, v_ty, k_wt) = dict_lvalue_types(f.arg(2), f.arg(3), f.arg(4));
    if f.self_ == 0 {
        f.ret1(0);
        return;
    }
    let r = hashed_ensure_unique(f.self_, f.arg(0) & 1 != 0, f.arg(1) as usize, k_ty, v_ty, k_wt, false);
    f.ret1(r as u64);
}
crate::swift_entry!(obuntu_ndict_ensure_unique, body_ndict_ensure_unique);

// _NativeDictionary.mutatingFind(_ key: Key, isUnique: Bool) -> (bucket: Bucket, found: Bool)   [mutating]
extern "C" fn body_ndict_mutating_find(f: &mut abi::Frame) {
    let key_ptr = f.arg(0);
    let is_unique = f.arg(1) & 1 != 0;
    let (k_ty, v_ty, k_wt) = dict_lvalue_types(f.arg(2), f.arg(3), f.arg(4));
    let sp = f.self_;
    if sp == 0 {
        f.ret2(0, 0);
        return;
    }
    let (bucket, found) = hashed_find(rd64(sp), k_ty, k_wt, key_ptr);
    let count = { let s = rd64(sp); if is_empty_hashed_storage(s) { 0 } else { rd64(s + 16) as usize } };
    let rehashed = hashed_ensure_unique(sp, is_unique, count + usize::from(!found), k_ty, v_ty, k_wt, false);
    if !rehashed {
        f.ret2(bucket as u64, found as u64);
        return;
    }
    let (b, f2) = hashed_find(rd64(sp), k_ty, k_wt, key_ptr);
    if f2 != found {
        fatal(&format!(
            "Fatal error: Duplicate keys of type '{}' were found in a Dictionary.\nThis usually means either that the type violates Hashable's requirements, or\nthat members of such a dictionary were mutated after insertion.",
            generic::type_name(k_ty, true)
        ));
    }
    f.ret2(b as u64, found as u64);
}
crate::swift_entry!(obuntu_ndict_mutating_find, body_ndict_mutating_find);

// _NativeDictionary._insert(at: Bucket, key: __owned Key, value: __owned Value)
// x0 bucket, x1 &key, x2 &value, x3 self storage, x4 Key, x5 Value, x6 Key: Hashable
extern "C" fn body_ndict_insert_at(f: &mut abi::Frame) {
    let bucket = f.arg(0) as usize;
    let (key_ptr, val_ptr, storage) = (f.arg(1), f.arg(2), f.arg(3));
    let (k_ty, v_ty) = (f.arg(4), f.arg(5));
    if is_empty_hashed_storage(storage) || bucket >= dict_bucket_count(rd8(storage + 32)) {
        return;
    }
    let ks = metadata::stride_of(k_ty) as u64;
    let vs = metadata::stride_of(v_ty) as u64;
    metadata::vwt_init_with_take(k_ty, rd64(storage + 48) + bucket as u64 * ks, key_ptr);
    metadata::vwt_init_with_take(v_ty, rd64(storage + 56) + bucket as u64 * vs, val_ptr);
    bucket_set(storage, bucket, true);
    wr64(storage + 16, rd64(storage + 16) + 1);
}
crate::swift_entry!(obuntu_ndict_insert_at, body_ndict_insert_at);

// _NativeDictionary.uncheckedRemove(at: Bucket, isUnique: Bool) -> (key: Key, value: Value)   [mutating]
// x0 &key result, x1 &value result, x2 bucket, x3 isUnique, x4 _NativeDictionary<Key, Value>
extern "C" fn body_ndict_unchecked_remove(f: &mut abi::Frame) {
    let (out_k, out_v) = (f.arg(0), f.arg(1));
    let bucket = f.arg(2) as usize;
    let is_unique = f.arg(3) & 1 != 0;
    let (k_ty, v_ty, k_wt) = dict_lvalue_types(f.arg(4), f.arg(5), 0);
    let sp = f.self_;
    if sp == 0 || is_empty_hashed_storage(rd64(sp)) {
        return;
    }
    let cap = rd64(rd64(sp) + 24) as usize;
    hashed_ensure_unique(sp, is_unique, cap, k_ty, v_ty, k_wt, false);
    let storage = rd64(sp);
    if bucket >= dict_bucket_count(rd8(storage + 32)) || !bucket_occupied(storage, bucket) {
        return;
    }
    let kp = rd64(storage + 48) + bucket as u64 * metadata::stride_of(k_ty) as u64;
    let vp = rd64(storage + 56) + bucket as u64 * metadata::stride_of(v_ty) as u64;
    if out_k != 0 { metadata::vwt_init_with_take(k_ty, out_k, kp); } else { metadata::vwt_destroy(k_ty, kp) }
    if out_v != 0 { metadata::vwt_init_with_take(v_ty, out_v, vp); } else { metadata::vwt_destroy(v_ty, vp) }
    hashed_delete_at(storage, bucket, k_ty, v_ty, k_wt, false);
}
crate::swift_entry!(obuntu_ndict_unchecked_remove, body_ndict_unchecked_remove);

// _NativeDictionary._keys / _NativeSet._elements / _NativeDictionary._values getters: x0 = self storage
extern "C" fn body_ndict_keys_ptr(f: &mut abi::Frame) {
    let storage = f.arg(0);
    f.ret1(if storage > 0x1000 { rd64(storage + 48) } else { 0 });
}
crate::swift_entry!(obuntu_ndict_keys_ptr, body_ndict_keys_ptr);

extern "C" fn body_ndict_vals_ptr(f: &mut abi::Frame) {
    let storage = f.arg(0);
    f.ret1(if storage > 0x1000 { rd64(storage + 56) } else { 0 });
}
crate::swift_entry!(obuntu_ndict_vals_ptr, body_ndict_vals_ptr);

/// `removeAll(isUnique:)` of _NativeDictionary / _NativeSet: a shared table is replaced by an
/// empty one of the same scale; a unique one has its elements destroyed in place.
fn hashed_remove_all(slot: u64, is_unique: bool, is_set: bool) {
    let old = rd64(slot);
    if is_empty_hashed_storage(old) || heap::bridge_is_objc(old) {
        hashed_release(old);
        wr64(slot, if is_set { empty_set_singleton() } else { empty_dict_singleton() });
        return;
    }
    let md = rd64(old);
    let (k_ty, v_ty) = (rd64(md + 80), if is_set { 0 } else { rd64(md + 88) });
    if k_ty == 0 || (!is_set && v_ty == 0) {
        hashed_release(old);
        wr64(slot, if is_set { empty_set_singleton() } else { empty_dict_singleton() });
        return;
    }
    let scale = rd8(old + 32);
    if !is_unique {
        let fresh = alloc_dict_storage_with_scale(k_ty, v_ty, scale, 0, rd64(old + 40), is_set);
        wr64(slot, fresh);
        hashed_release(old);
        return;
    }
    let nb = dict_bucket_count(scale);
    let ks = metadata::stride_of(k_ty) as u64;
    let vs = if is_set { 0 } else { metadata::stride_of(v_ty) as u64 };
    for b in 0..nb {
        if bucket_occupied(old, b) {
            metadata::vwt_destroy(k_ty, rd64(old + 48) + b as u64 * ks);
            if !is_set {
                metadata::vwt_destroy(v_ty, rd64(old + 56) + b as u64 * vs);
            }
        }
    }
    clear_hash_bitmap(old, nb);
    wr64(old + 16, 0);
    wr32(old + 36, rd32(old + 36).wrapping_add(1));
}

// _NativeDictionary.removeAll(isUnique: Bool)   [mutating]
extern "C" fn body_ndict_remove_all(f: &mut abi::Frame) {
    if f.self_ != 0 {
        hashed_remove_all(f.self_, f.arg(0) & 1 != 0, false);
    }
}
crate::swift_entry!(obuntu_ndict_remove_all, body_ndict_remove_all);

// _NativeSet.removeAll(isUnique: Bool)   [mutating]
extern "C" fn body_nset_remove_all(f: &mut abi::Frame) {
    if f.self_ != 0 {
        hashed_remove_all(f.self_, f.arg(0) & 1 != 0, true);
    }
}
crate::swift_entry!(obuntu_nset_remove_all, body_nset_remove_all);

// _NativeSet._unsafeInsertNew(_ element: __owned Element, at: Bucket)
// x0 &element, x1 bucket, x2 self storage, x3 Element, x4 Element: Hashable
extern "C" fn body_nset_unsafe_insert(f: &mut abi::Frame) {
    let (elem_ptr, bucket, storage, k_ty) = (f.arg(0), f.arg(1) as usize, f.arg(2), f.arg(3));
    if is_empty_hashed_storage(storage) || bucket >= dict_bucket_count(rd8(storage + 32)) {
        return;
    }
    let ks = metadata::stride_of(k_ty) as u64;
    metadata::vwt_init_with_take(k_ty, rd64(storage + 48) + bucket as u64 * ks, elem_ptr);
    bucket_set(storage, bucket, true);
    wr64(storage + 16, rd64(storage + 16) + 1);
}
crate::swift_entry!(obuntu_nset_unsafe_insert, body_nset_unsafe_insert);

extern "C" fn body_nset_init_cap(f: &mut abi::Frame) {
    let cap = f.arg(0) as usize;
    let k_ty = f.arg(1);
    f.ret1(alloc_dict_storage_ex(k_ty, 0, cap, true));
}
crate::swift_entry!(obuntu_nset_init_cap, body_nset_init_cap);

// Dictionary.subscript(key:).getter -> Value?
// x8 &result, x0 &key, x1 self storage, x2 Key, x3 Value, x4 Key: Hashable
extern "C" fn body_dict_sub_get(f: &mut abi::Frame) {
    let out_opt = f.indirect;
    let key_ptr = f.arg(0);
    let raw = f.arg(1);
    let (k_ty, v_ty, k_wt) = (f.arg(2), f.arg(3), f.arg(4));
    // `Optional<Value>` single-payload tags are computed by the payload's value witnesses
    let opt_md = v_ty;
    if raw >= 0x1000 && !is_empty_hashed_storage(raw) && heap::bridge_is_objc(raw) {
        // Cocoa-backed dictionary: look the bridged key up and bridge the value back.
        let ns = heap::bridge_pointer(raw);
        let found = super::overlays::bridge_value_to_objc(key_ptr, k_ty).and_then(|k| {
            let v = unsafe { crate::frameworks::objc::msg_send(ns, "objectForKey:", &[k]) };
            interop::objc_release(k);
            if v != 0 { Some(v) } else { None }
        });
        let ok = match found {
            Some(v) if out_opt != 0 => {
                let mut tmp = v;
                let any_obj = metadata::any_object_metadata();
                interop::objc_retain(v);
                super::cast::swift_dynamicCast(out_opt, &mut tmp as *mut u64 as u64, any_obj, v_ty, super::cast::DCF_TAKE_ON_SUCCESS | super::cast::DCF_DESTROY_ON_FAILURE)
            }
            _ => false,
        };
        if out_opt != 0 {
            metadata::vwt_store_tag_sp(opt_md, out_opt, if ok { 0 } else { 1 }, 1);
        }
        return;
    }
    let (b, found) = hashed_find(raw, k_ty, k_wt, key_ptr);
    if out_opt != 0 {
        if found {
            let vs = metadata::stride_of(v_ty) as u64;
            metadata::vwt_init_with_copy(v_ty, out_opt, rd64(raw + 56) + b as u64 * vs);
            metadata::vwt_store_tag_sp(opt_md, out_opt, 0, 1);
        } else {
            metadata::vwt_store_tag_sp(opt_md, out_opt, 1, 1);
        }
    }
}
crate::swift_entry!(obuntu_dict_sub_get, body_dict_sub_get);

/// Insert-or-assign shared by the subscript setter and `updateValue`: `val_ptr` is consumed,
/// `key_ptr` borrowed. Returns the replaced value moved into `old_out` (if any).
fn dict_upsert(slot: u64, key_ptr: u64, val_ptr: u64, k_ty: u64, v_ty: u64, k_wt: u64, old_out: u64) -> bool {
    hashed_native_slot(slot, k_ty, v_ty, false);
    let is_unique = slot_is_unique(slot);
    let (mut b, found) = hashed_find(rd64(slot), k_ty, k_wt, key_ptr);
    let count = { let s = rd64(slot); if is_empty_hashed_storage(s) { 0 } else { rd64(s + 16) as usize } };
    if hashed_ensure_unique(slot, is_unique, count + usize::from(!found), k_ty, v_ty, k_wt, false) {
        b = hashed_find(rd64(slot), k_ty, k_wt, key_ptr).0;
    }
    let storage = rd64(slot);
    let ks = metadata::stride_of(k_ty) as u64;
    let vs = metadata::stride_of(v_ty) as u64;
    let vp = rd64(storage + 56) + b as u64 * vs;
    if found {
        if old_out != 0 {
            metadata::vwt_init_with_take(v_ty, old_out, vp);
            metadata::vwt_init_with_take(v_ty, vp, val_ptr);
        } else {
            metadata::vwt_assign_with_take(v_ty, vp, val_ptr);
        }
    } else {
        metadata::vwt_init_with_copy(k_ty, rd64(storage + 48) + b as u64 * ks, key_ptr);
        metadata::vwt_init_with_take(v_ty, vp, val_ptr);
        bucket_set(storage, b, true);
        wr64(storage + 16, rd64(storage + 16) + 1);
    }
    found
}

/// Remove `key` (borrowed) from a mutable dictionary; the value is moved to `out_val` or destroyed.
fn dict_remove_key(slot: u64, key_ptr: u64, k_ty: u64, v_ty: u64, k_wt: u64, out_val: u64) -> bool {
    hashed_native_slot(slot, k_ty, v_ty, false);
    let (b, found) = hashed_find(rd64(slot), k_ty, k_wt, key_ptr);
    if !found {
        return false;
    }
    let cap = rd64(rd64(slot) + 24) as usize;
    let is_unique = slot_is_unique(slot);
    hashed_ensure_unique(slot, is_unique, cap, k_ty, v_ty, k_wt, false);
    let storage = rd64(slot);
    let kp = rd64(storage + 48) + b as u64 * metadata::stride_of(k_ty) as u64;
    let vp = rd64(storage + 56) + b as u64 * metadata::stride_of(v_ty) as u64;
    metadata::vwt_destroy(k_ty, kp);
    if out_val != 0 { metadata::vwt_init_with_take(v_ty, out_val, vp); } else { metadata::vwt_destroy(v_ty, vp) }
    hashed_delete_at(storage, b, k_ty, v_ty, k_wt, false);
    true
}

// Dictionary.subscript(key:).setter   [mutating]
// x0 &newValue (Value?, consumed), x1 &key, x2 Dictionary<Key, Value>, x20 &self
extern "C" fn body_dict_sub_set(f: &mut abi::Frame) {
    let opt_val_ptr = f.arg(0);
    let key_ptr = f.arg(1);
    let (k_ty, v_ty, k_wt) = dict_lvalue_types(f.arg(2), f.arg(3), f.arg(4));
    let slot = f.self_;
    if slot == 0 || k_ty == 0 || v_ty == 0 {
        return;
    }
    if metadata::vwt_get_tag_sp(v_ty, opt_val_ptr, 1) != 0 {
        dict_remove_key(slot, key_ptr, k_ty, v_ty, k_wt, 0);
    } else {
        // `Optional<Value>.some` keeps its payload at offset 0
        dict_upsert(slot, key_ptr, opt_val_ptr, k_ty, v_ty, k_wt, 0);
    }
}
crate::swift_entry!(obuntu_dict_sub_set, body_dict_sub_set);

// ---- Swift.ManagedBuffer<Header, Element> & ManagedBufferPointer<Header, Element> ----

extern "C" {
    fn malloc_usable_size(ptr: *mut std::ffi::c_void) -> usize;
}

static MANAGED_BUFFER_MO: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(80); // byte offset of generic args in ManagedBuffer<H, E> metadata

pub(super) fn desc_managed_buffer() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        let m = module_desc("Swift");
        let d = arena::alloc(96, 8);
        // CK_CLASS | unique | generic (0x80) | resilient/vtable
        wr32(d, desc::CK_CLASS | 0x80 | 0x40);
        arena::set_rel(d + 4, m);
        arena::set_rel(d + 8, arena::cstr("ManagedBuffer"));
        arena::set_rel(d + 12, ma_managed_buffer as usize as u64);
        wr32(d + 16, 0); // field descriptor
        wr32(d + 20, 0); // superclass
        wr32(d + 24, 2); // negative size in words
        wr32(d + 28, 12); // positive size in words (96 bytes)
        wr32(d + 32, 0); // num immediate members
        wr32(d + 36, 0); // num fields
        wr32(d + 40, 0); // field offset vector offset
        // GenericContextDescriptorHeader at +44: 2 params, 0 reqs, 2 key args, 0 extra
        abi::wr16(d + 44, 2);
        abi::wr16(d + 46, 0);
        abi::wr16(d + 48, 2);
        abi::wr16(d + 50, 0);
        d
    })
}

fn managed_buffer_type_args(md: u64) -> (u64, u64) {
    let mut cur = md;
    for _ in 0..8 {
        if cur < 0x1000 {
            break;
        }
        let d = rd64(cur + 64);
        if d == desc_managed_buffer() {
            return (rd64(cur + 80), rd64(cur + 88));
        }
        // Subclass of ManagedBuffer: check if superclass is ManagedBuffer; generic args of
        // ManagedBuffer live at offset 80 in the subclass metadata too when derived from our class.
        let sup = rd64(cur + 8);
        if sup < 0x1000 || sup == interop::swift_object_class() {
            break;
        }
        cur = sup;
    }
    // Fallback: read at offset 80/88 if valid metadata pointers
    let h = if md >= 0x1000 { rd64(md + 80) } else { 0 };
    let e = if md >= 0x1000 { rd64(md + 88) } else { 0 };
    (h, e)
}

fn mb_header_offset(header_ty: u64) -> usize {
    let am = if header_ty >= 0x1000 { metadata::align_mask_of(header_ty).max(7) } else { 7 };
    (16 + am) & !am
}

fn mb_elem_offset(md: u64, header_ty: u64, elem_ty: u64) -> usize {
    let h_off = mb_header_offset(header_ty);
    let h_sz = if header_ty >= 0x1000 { metadata::size_of(header_ty) } else { 0 };
    let inst_sz = if md >= 0x1000 { rd32(md + 48) as usize } else { 16 };
    let base = (h_off + h_sz).max(inst_sz);
    let e_am = if elem_ty >= 0x1000 { metadata::align_mask_of(elem_ty) } else { 0 };
    (base + e_am) & !e_am
}

extern "C" fn body_mb_deinit(f: &mut abi::Frame) {
    let obj = f.self_;
    if obj >= 0x1000 {
        let md = rd64(obj);
        let (h_ty, _) = managed_buffer_type_args(md);
        if h_ty >= 0x1000 {
            let h_off = mb_header_offset(h_ty) as u64;
            metadata::vwt_destroy(h_ty, obj + h_off);
        }
    }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_mb_deinit, body_mb_deinit);

extern "C" fn body_mb_destroy(f: &mut abi::Frame) {
    let obj = f.self_;
    if obj >= 0x1000 {
        let md = rd64(obj);
        let (h_ty, _) = managed_buffer_type_args(md);
        if h_ty >= 0x1000 {
            let h_off = mb_header_offset(h_ty) as u64;
            metadata::vwt_destroy(h_ty, obj + h_off);
        }
        heap::swift_deallocObject(obj, 0, 0);
    }
}
crate::swift_entry!(obuntu_mb_destroy, body_mb_destroy);

pub extern "C" fn ma_managed_buffer(_req: u64, h_ty: u64, e_ty: u64) -> metadata::MetadataResponse {
    static CACHE: OnceLock<Mutex<HashMap<(u64, u64), u64>>> = OnceLock::new();
    let mut g = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    if let Some(&m) = g.get(&(h_ty, e_ty)) {
        return metadata::MetadataResponse { value: m, state: metadata::STATE_COMPLETE };
    }
    let full = arena::alloc(16 + 112, 16);
    wr64(full, crate::entry_addr!(obuntu_mb_destroy));
    wr64(full + 8, metadata::builtins().native);
    let md = full + 16;
    wr64(md, interop::swift_object_metaclass());
    wr64(md + 8, interop::swift_object_class());
    wr64(md + 32, 2); // flags
    wr32(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING);
    let h_off = mb_header_offset(h_ty);
    let h_sz = if h_ty >= 0x1000 { metadata::size_of(h_ty) } else { 0 };
    let inst_sz = (h_off + h_sz).max(16) as u32;
    let inst_am = if h_ty >= 0x1000 { metadata::align_mask_of(h_ty).max(7) } else { 7 } as u16;
    wr32(md + 48, inst_sz);
    abi::wr16(md + 52, inst_am);
    wr32(md + 56, 112); // classSize
    wr32(md + 60, 16);  // classAddressPoint
    wr64(md + 64, desc_managed_buffer());
    wr64(md + 80, h_ty);
    wr64(md + 88, e_ty);
    wr64(md + 96, h_off as u64); // field offset of `var header: Header` (md + MANAGED_BUFFER_MO + 16)
    g.insert((h_ty, e_ty), md);
    metadata::MetadataResponse { value: md, state: metadata::STATE_COMPLETE }
}

extern "C" fn body_mb_header_address(f: &mut abi::Frame) {
    let obj = f.self_;
    let md = if obj >= 0x1000 { rd64(obj) } else { 0 };
    let (h_ty, _) = managed_buffer_type_args(md);
    let off = mb_header_offset(h_ty) as u64;
    if std::env::var_os("OBUNTU_MAC_LOCK_TRACE").is_some() {
        eprintln!("[mb] headerAddress obj={obj:#x} md={md:#x} h_ty={h_ty:#x} off={off} -> {:#x}", obj + off);
    }
    f.ret1(obj + off);
}
crate::swift_entry!(obuntu_mb_header_address, body_mb_header_address);

extern "C" fn body_mb_first_elem_address(f: &mut abi::Frame) {
    let obj = f.self_;
    let md = if obj >= 0x1000 { rd64(obj) } else { 0 };
    let (h_ty, e_ty) = managed_buffer_type_args(md);
    let off = mb_elem_offset(md, h_ty, e_ty) as u64;
    if std::env::var_os("OBUNTU_MAC_LOCK_TRACE").is_some() {
        let inst_sz = if md >= 0x1000 { rd32(md + 48) } else { 0 };
        let h_sz = if h_ty >= 0x1000 { metadata::size_of(h_ty) } else { 0 };
        let val = if obj >= 0x1000 { rd32(obj + off) } else { 0 };
        eprintln!("[mb] firstElemAddress obj={obj:#x} md={md:#x} h_ty={h_ty:#x}(sz={h_sz}) e_ty={e_ty:#x} inst_sz={inst_sz} off={off} -> {:#x} *u32={val:#x}", obj + off);
    }
    f.ret1(obj + off);
}
crate::swift_entry!(obuntu_mb_first_elem_address, body_mb_first_elem_address);

extern "C" fn body_mb_capacity(f: &mut abi::Frame) {
    let obj = f.self_;
    if obj < 0x1000 {
        f.ret1(0);
        return;
    }
    let md = rd64(obj);
    let (h_ty, e_ty) = managed_buffer_type_args(md);
    let e_off = mb_elem_offset(md, h_ty, e_ty);
    let e_stride = if e_ty >= 0x1000 { metadata::stride_of(e_ty) } else { 1 };
    let usable = unsafe { malloc_usable_size(obj as *mut std::ffi::c_void) };
    let cap = if e_stride == 0 {
        usize::MAX >> 1
    } else {
        usable.saturating_sub(e_off) / e_stride
    };
    f.ret1(cap as u64);
}
crate::swift_entry!(obuntu_mb_capacity, body_mb_capacity);

extern "C" fn body_mb_create(f: &mut abi::Frame) {
    let min_cap = (f.arg(0) as i64).max(0) as usize;
    let factory_fn = f.arg(1);
    let factory_ctx = f.arg(2);
    let md = f.self_;
    let (h_ty, e_ty) = managed_buffer_type_args(md);
    let h_off = mb_header_offset(h_ty);
    let e_off = mb_elem_offset(md, h_ty, e_ty);
    let e_stride = if e_ty >= 0x1000 { metadata::stride_of(e_ty) } else { 0 };
    let inst_sz = if md >= 0x1000 { rd32(md + 48) as usize } else { 16 };
    let h_am = if h_ty >= 0x1000 { metadata::align_mask_of(h_ty) } else { 7 };
    let e_am = if e_ty >= 0x1000 { metadata::align_mask_of(e_ty) } else { 7 };
    let align_mask = h_am.max(e_am).max(7);
    let total = (e_off.saturating_add(min_cap.saturating_mul(e_stride))).max(inst_sz).max(16);
    let obj = heap::swift_allocObject(md, total, align_mask);
    if factory_fn != 0 {
        let mut c = abi::SwiftCall {
            func: factory_fn,
            self_: factory_ctx,
            indirect: obj + h_off as u64,
            gpr: [obj, 0, 0, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut c);
        if c.error != 0 {
            heap::swift_deallocObject(obj, total, align_mask);
            f.error = c.error;
            f.ret1(0);
            return;
        }
    }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_mb_create, body_mb_create);

fn desc_managed_buffer_pointer() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        make_generic_value_desc("Swift", "ManagedBufferPointer", false, 2, metadata::builtins().native, 0)
    })
}

pub extern "C" fn ma_managed_buffer_pointer(req: u64, h_ty: u64, e_ty: u64) -> metadata::MetadataResponse {
    let args = [h_ty, e_ty];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, desc_managed_buffer_pointer())
}

extern "C" fn body_mbp_init_unsafe(f: &mut abi::Frame) {
    let obj = f.arg(0);
    f.ret1(heap::swift_retain(obj));
}
crate::swift_entry!(obuntu_mbp_init_unsafe, body_mbp_init_unsafe);

extern "C" fn body_mbp_header_ptr(f: &mut abi::Frame) {
    let obj = f.arg(0);
    let h_ty = f.arg(1);
    f.ret1(obj + mb_header_offset(h_ty) as u64);
}
crate::swift_entry!(obuntu_mbp_header_ptr, body_mbp_header_ptr);

extern "C" fn body_mbp_elem_ptr(f: &mut abi::Frame) {
    let obj = f.arg(0);
    let h_ty = f.arg(1);
    let e_ty = f.arg(2);
    let md = if obj >= 0x1000 { rd64(obj) } else { 0 };
    f.ret1(obj + mb_elem_offset(md, h_ty, e_ty) as u64);
}
crate::swift_entry!(obuntu_mbp_elem_ptr, body_mbp_elem_ptr);

extern "C" fn body_mbp_is_unique(f: &mut abi::Frame) {
    let obj = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    f.ret1(heap::swift_isUniquelyReferenced_nonNull_native(obj) as u64);
}
crate::swift_entry!(obuntu_mbp_is_unique, body_mbp_is_unique);

fn char_seq_to_rust(p: u64, ty: u64) -> String {
    if p < 0x1000 {
        return String::new();
    }
    let tname = if ty >= 0x1000 { generic::type_name(ty, false) } else { String::new() };
    if tname == "String" || ty == md_string() {
        return string_to_rust(rd64(p), rd64(p + 8));
    }
    if ty == md_substring() {
        return super::string_ext::substring_at(p);
    }
    // Array<Character> / ArraySlice<Character> / ContiguousArray<Character>
    let mut out = String::new();
    let storage = rd64(p);
    if storage >= 0x1000 && storage != empty_array_storage() {
        let count = (rd64(storage + 16) as usize).min(1 << 20);
        let base = array_elements_base(storage, 7);
        for i in 0..count {
            let w0 = rd64(base + (i as u64) * 16);
            let w1 = rd64(base + (i as u64) * 16 + 8);
            out.push_str(&string_to_rust(w0, w1));
        }
    }
    out
}

// String.init<S: LosslessStringConvertible & Sequence>(_ s: S) where S.Element == Character
extern "C" fn body_string_from_char_seq(f: &mut abi::Frame) {
    let out = char_seq_to_rust(f.arg(0), f.arg(1));
    let (w0, w1) = rust_to_string(&out);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_string_from_char_seq, body_string_from_char_seq);

// String.append<S: Sequence>(contentsOf newElements: S) where S.Element == Character
extern "C" fn body_string_append_char_seq(f: &mut abi::Frame) {
    let sp = f.self_;
    if sp < 0x1000 {
        return;
    }
    let (a0, a1) = (rd64(sp), rd64(sp + 8));
    let mut s = string_to_rust(a0, a1);
    s.push_str(&char_seq_to_rust(f.arg(0), f.arg(1)));
    let (n0, n1) = rust_to_string(&s);
    string_release(a0, a1);
    wr64(sp, n0);
    wr64(sp + 8, n1);
}
crate::swift_entry!(obuntu_string_append_char_seq, body_string_append_char_seq);

// Sequence<Element: StringProtocol>.joined(separator:) -> String
// self = &Self, arg0/arg1 = separator String, arg2 = Self metadata, arg3 = Self: Sequence wt, arg4 = Element: StringProtocol wt
extern "C" fn body_seq_string_joined(f: &mut abi::Frame) {
    let sep = string_to_rust(f.arg(0), f.arg(1));
    let self_ptr = f.self_;
    let ty = f.arg(2);
    let seq_wt = f.arg(3);
    let mut out = String::new();
    if self_ptr >= 0x1000 {
        if ty >= 0x1000 {
            let elem_ty = super::sequence::element_type(ty, seq_wt);
            let mut first = true;
            let mut count = 0usize;
            super::sequence::for_each(self_ptr, ty, seq_wt, &mut |e| {
                if count >= (1 << 20) {
                    return false;
                }
                if !first {
                    out.push_str(&sep);
                }
                first = false;
                count += 1;
                if let Some(s) = super::string_ext::string_protocol(e, elem_ty) {
                    out.push_str(&s);
                } else if elem_ty == 0 {
                    out.push_str(&string_to_rust(rd64(e), rd64(e + 8)));
                }
                true
            });
        } else {
            let storage = rd64(self_ptr);
            if storage >= 0x1000 && storage != empty_array_storage() {
                if !interop::is_native_object(storage) {
                    let n = unsafe { crate::frameworks::objc::msg_send(storage, "count", &[]) } as usize;
                    for i in 0..n.min(1 << 20) {
                        if i > 0 { out.push_str(&sep); }
                        let elem = unsafe { crate::frameworks::objc::msg_send(storage, "objectAtIndex:", &[i as u64]) };
                        if elem != 0 {
                            let utf8 = unsafe { crate::frameworks::objc::msg_send(elem, "UTF8String", &[]) };
                            out.push_str(&abi::cstr(utf8));
                        }
                    }
                } else {
                    let count = rd64(storage + 16) as usize;
                    let base = array_elements_base(storage, 7);
                    for i in 0..count.min(1 << 20) {
                        if i > 0 { out.push_str(&sep); }
                        let w0 = rd64(base + (i as u64) * 16);
                        let w1 = rd64(base + (i as u64) * 16 + 8);
                        out.push_str(&string_to_rust(w0, w1));
                    }
                }
            }
        }
    }
    let (r0, r1) = rust_to_string(&out);
    f.ret2(r0, r1);
}
crate::swift_entry!(obuntu_seq_string_joined, body_seq_string_joined);

// BidirectionalCollection<Element == String>.joined(separator:) -> String
// self = &Self, arg0/arg1 = separator String, arg2 = Self metadata, arg3 = Self: BidirectionalCollection wt
extern "C" fn body_collection_string_joined(f: &mut abi::Frame) {
    let sep = string_to_rust(f.arg(0), f.arg(1));
    let self_ptr = f.self_;
    let ty = f.arg(2);
    let mut out = String::new();
    if self_ptr >= 0x1000 {
        if ty >= 0x1000 {
            let seq_wt = super::conformance::swift_conformsToProtocol2(ty, proto_sequence());
            let mut first = true;
            let mut count = 0usize;
            super::sequence::for_each(self_ptr, ty, seq_wt, &mut |e| {
                if count >= (1 << 20) {
                    return false;
                }
                if !first {
                    out.push_str(&sep);
                }
                first = false;
                count += 1;
                out.push_str(&string_to_rust(rd64(e), rd64(e + 8)));
                true
            });
        } else {
            let storage = rd64(self_ptr);
            if storage >= 0x1000 && storage != empty_array_storage() {
                if !interop::is_native_object(storage) {
                    let n = unsafe { crate::frameworks::objc::msg_send(storage, "count", &[]) } as usize;
                    for i in 0..n.min(1 << 20) {
                        if i > 0 { out.push_str(&sep); }
                        let elem = unsafe { crate::frameworks::objc::msg_send(storage, "objectAtIndex:", &[i as u64]) };
                        if elem != 0 {
                            let utf8 = unsafe { crate::frameworks::objc::msg_send(elem, "UTF8String", &[]) };
                            out.push_str(&abi::cstr(utf8));
                        }
                    }
                } else {
                    let count = rd64(storage + 16) as usize;
                    let base = array_elements_base(storage, 7);
                    for i in 0..count.min(1 << 20) {
                        if i > 0 { out.push_str(&sep); }
                        let w0 = rd64(base + (i as u64) * 16);
                        let w1 = rd64(base + (i as u64) * 16 + 8);
                        out.push_str(&string_to_rust(w0, w1));
                    }
                }
            }
        }
    }
    let (r0, r1) = rust_to_string(&out);
    f.ret2(r0, r1);
}
crate::swift_entry!(obuntu_collection_string_joined, body_collection_string_joined);

// ---- Swift.Duration (@frozen 16-byte signed 128-bit attoseconds: { _low: u64, _high: i64 }) ----

const ATTOS_PER_SEC: i128 = 1_000_000_000_000_000_000;

#[inline]
fn dur_from_regs(lo: u64, hi: u64) -> i128 {
    ((hi as i128) << 64) | (lo as u128 as i128)
}

#[inline]
fn dur_to_regs(attos: i128) -> (u64, u64) {
    (attos as u64, (attos >> 64) as u64)
}

#[inline]
fn dur_load(ptr: u64) -> i128 {
    if ptr < 0x1000 {
        return 0;
    }
    dur_from_regs(rd64(ptr), rd64(ptr + 8))
}

#[inline]
fn dur_store(ptr: u64, attos: i128) {
    if ptr >= 0x1000 {
        let (lo, hi) = dur_to_regs(attos);
        wr64(ptr, lo);
        wr64(ptr + 8, hi);
    }
}

fn dur_components_to_attos(sec: i64, atto: i64) -> i128 {
    (sec as i128).saturating_mul(ATTOS_PER_SEC).saturating_add(atto as i128)
}

fn dur_attos_to_components(total: i128) -> (u64, u64) {
    let sec = (total / ATTOS_PER_SEC).clamp(i64::MIN as i128, i64::MAX as i128) as i64;
    let rem = (total % ATTOS_PER_SEC) as i64;
    (sec as u64, rem as u64)
}

fn dur_from_f64_attos(secs: f64) -> i128 {
    if !secs.is_finite() {
        return 0;
    }
    let s = secs.trunc();
    let frac = secs - s;
    let si = s.clamp(i64::MIN as f64, i64::MAX as f64) as i128;
    let ai = (frac * 1e18).round() as i128;
    si.saturating_mul(ATTOS_PER_SEC).saturating_add(ai)
}

fn dur_to_f64_secs(attos: i128) -> f64 {
    let sec = (attos / ATTOS_PER_SEC) as f64;
    let rem = (attos % ATTOS_PER_SEC) as f64;
    sec + rem * 1e-18
}

fn read_binary_int_arg(ptr: u64, md: u64) -> i128 {
    if ptr < 0x1000 {
        return ptr as i64 as i128;
    }
    if md == md_int8() {
        rd8(ptr) as i8 as i128
    } else if md == md_uint8() {
        rd8(ptr) as i128
    } else if md == md_int16() {
        abi::rd16(ptr) as i16 as i128
    } else if md == md_uint16() {
        abi::rd16(ptr) as i128
    } else if md == md_int32() {
        rd32(ptr) as i32 as i128
    } else if md == md_uint32() {
        rd32(ptr) as i128
    } else if md == md_uint() || md == md_uint64() {
        rd64(ptr) as i128
    } else {
        rd64(ptr) as i64 as i128
    }
}

fn t_duration() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| make_value_type("Swift", "Duration", false, metadata::builtins().i128))
}

pub fn md_duration() -> u64 {
    t_duration().1
}

extern "C" fn ma_duration(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: t_duration().1, state: metadata::STATE_COMPLETE }
}

extern "C" fn body_dur_zero(f: &mut abi::Frame) {
    f.ret2(0, 0);
}
crate::swift_entry!(obuntu_dur_zero, body_dur_zero);

extern "C" fn body_dur_init_comp(f: &mut abi::Frame) {
    let total = dur_components_to_attos(f.arg(0) as i64, f.arg(1) as i64);
    let (lo, hi) = dur_to_regs(total);
    f.ret2(lo, hi);
}
crate::swift_entry!(obuntu_dur_init_comp, body_dur_init_comp);

extern "C" fn body_dur_components(f: &mut abi::Frame) {
    let total = dur_from_regs(f.arg(0), f.arg(1));
    let (s, a) = dur_attos_to_components(total);
    f.ret2(s, a);
}
crate::swift_entry!(obuntu_dur_components, body_dur_components);

extern "C" fn body_dur_secs_f64(f: &mut abi::Frame) {
    let (lo, hi) = dur_to_regs(dur_from_f64_attos(f64::from_bits(f.xmm[0])));
    f.ret2(lo, hi);
}
crate::swift_entry!(obuntu_dur_secs_f64, body_dur_secs_f64);

extern "C" fn body_dur_ms_f64(f: &mut abi::Frame) {
    let (lo, hi) = dur_to_regs(dur_from_f64_attos(f64::from_bits(f.xmm[0]) * 1e-3));
    f.ret2(lo, hi);
}
crate::swift_entry!(obuntu_dur_ms_f64, body_dur_ms_f64);

extern "C" fn body_dur_us_f64(f: &mut abi::Frame) {
    let (lo, hi) = dur_to_regs(dur_from_f64_attos(f64::from_bits(f.xmm[0]) * 1e-6));
    f.ret2(lo, hi);
}
crate::swift_entry!(obuntu_dur_us_f64, body_dur_us_f64);

extern "C" fn body_dur_ns_f64(f: &mut abi::Frame) {
    let (lo, hi) = dur_to_regs(dur_from_f64_attos(f64::from_bits(f.xmm[0]) * 1e-9));
    f.ret2(lo, hi);
}
crate::swift_entry!(obuntu_dur_ns_f64, body_dur_ns_f64);

extern "C" fn body_dur_secs_int(f: &mut abi::Frame) {
    let v = read_binary_int_arg(f.arg(0), f.arg(1));
    let (lo, hi) = dur_to_regs(v.saturating_mul(ATTOS_PER_SEC));
    f.ret2(lo, hi);
}
crate::swift_entry!(obuntu_dur_secs_int, body_dur_secs_int);

extern "C" fn body_dur_ms_int(f: &mut abi::Frame) {
    let v = read_binary_int_arg(f.arg(0), f.arg(1));
    let (lo, hi) = dur_to_regs(v.saturating_mul(1_000_000_000_000_000));
    f.ret2(lo, hi);
}
crate::swift_entry!(obuntu_dur_ms_int, body_dur_ms_int);

extern "C" fn body_dur_us_int(f: &mut abi::Frame) {
    let v = read_binary_int_arg(f.arg(0), f.arg(1));
    let (lo, hi) = dur_to_regs(v.saturating_mul(1_000_000_000_000));
    f.ret2(lo, hi);
}
crate::swift_entry!(obuntu_dur_us_int, body_dur_us_int);

extern "C" fn body_dur_ns_int(f: &mut abi::Frame) {
    let v = read_binary_int_arg(f.arg(0), f.arg(1));
    let (lo, hi) = dur_to_regs(v.saturating_mul(1_000_000_000));
    f.ret2(lo, hi);
}
crate::swift_entry!(obuntu_dur_ns_int, body_dur_ns_int);

extern "C" fn body_dur_lt(f: &mut abi::Frame) {
    let lhs = dur_from_regs(f.arg(0), f.arg(1));
    let rhs = dur_from_regs(f.arg(2), f.arg(3));
    f.ret1((lhs < rhs) as u64);
}
crate::swift_entry!(obuntu_dur_lt, body_dur_lt);

extern "C" fn body_dur_eq(f: &mut abi::Frame) {
    let lhs = dur_from_regs(f.arg(0), f.arg(1));
    let rhs = dur_from_regs(f.arg(2), f.arg(3));
    f.ret1((lhs == rhs) as u64);
}
crate::swift_entry!(obuntu_dur_eq, body_dur_eq);

extern "C" fn body_dur_add(f: &mut abi::Frame) {
    let lhs = dur_from_regs(f.arg(0), f.arg(1));
    let rhs = dur_from_regs(f.arg(2), f.arg(3));
    let (lo, hi) = dur_to_regs(lhs.saturating_add(rhs));
    f.ret2(lo, hi);
}
crate::swift_entry!(obuntu_dur_add, body_dur_add);

extern "C" fn body_dur_sub(f: &mut abi::Frame) {
    let lhs = dur_from_regs(f.arg(0), f.arg(1));
    let rhs = dur_from_regs(f.arg(2), f.arg(3));
    let (lo, hi) = dur_to_regs(lhs.saturating_sub(rhs));
    f.ret2(lo, hi);
}
crate::swift_entry!(obuntu_dur_sub, body_dur_sub);

extern "C" fn body_dur_add_eq(f: &mut abi::Frame) {
    let p = f.arg(0);
    if p >= 0x1000 {
        let lhs = dur_load(p);
        let rhs = dur_from_regs(f.arg(1), f.arg(2));
        dur_store(p, lhs.saturating_add(rhs));
    }
}
crate::swift_entry!(obuntu_dur_add_eq, body_dur_add_eq);

extern "C" fn body_dur_sub_eq(f: &mut abi::Frame) {
    let p = f.arg(0);
    if p >= 0x1000 {
        let lhs = dur_load(p);
        let rhs = dur_from_regs(f.arg(1), f.arg(2));
        dur_store(p, lhs.saturating_sub(rhs));
    }
}
crate::swift_entry!(obuntu_dur_sub_eq, body_dur_sub_eq);

extern "C" fn body_dur_mul_f64(f: &mut abi::Frame) {
    let secs = dur_to_f64_secs(dur_from_regs(f.arg(0), f.arg(1)));
    let (lo, hi) = dur_to_regs(dur_from_f64_attos(secs * f64::from_bits(f.xmm[0])));
    f.ret2(lo, hi);
}
crate::swift_entry!(obuntu_dur_mul_f64, body_dur_mul_f64);

extern "C" fn body_dur_mul_int(f: &mut abi::Frame) {
    let lhs = dur_from_regs(f.arg(0), f.arg(1));
    let m = read_binary_int_arg(f.arg(2), f.arg(3));
    let (lo, hi) = dur_to_regs(lhs.saturating_mul(m));
    f.ret2(lo, hi);
}
crate::swift_entry!(obuntu_dur_mul_int, body_dur_mul_int);

extern "C" fn body_dur_div(f: &mut abi::Frame) {
    let a = dur_to_f64_secs(dur_from_regs(f.arg(0), f.arg(1)));
    let b = dur_to_f64_secs(dur_from_regs(f.arg(2), f.arg(3)));
    let q = if b != 0.0 { a / b } else { 0.0 };
    f.fret[0] = q.to_bits();
}
crate::swift_entry!(obuntu_dur_div, body_dur_div);

extern "C" fn body_dur_div_f64(f: &mut abi::Frame) {
    let a = dur_to_f64_secs(dur_from_regs(f.arg(0), f.arg(1)));
    let d = f64::from_bits(f.xmm[0]);
    let q = if d != 0.0 { a / d } else { 0.0 };
    let (lo, hi) = dur_to_regs(dur_from_f64_attos(q));
    f.ret2(lo, hi);
}
crate::swift_entry!(obuntu_dur_div_f64, body_dur_div_f64);

extern "C" fn body_dur_div_int(f: &mut abi::Frame) {
    let lhs = dur_from_regs(f.arg(0), f.arg(1));
    let d = read_binary_int_arg(f.arg(2), f.arg(3));
    let (lo, hi) = dur_to_regs(if d != 0 { lhs / d } else { 0 });
    f.ret2(lo, hi);
}
crate::swift_entry!(obuntu_dur_div_int, body_dur_div_int);

extern "C" fn body_dur_hash_into(f: &mut abi::Frame) {
    let hasher = f.arg(0);
    let lo = f.arg(1);
    let hi = f.arg(2);
    hasher_combine_u64(hasher, lo);
    hasher_combine_u64(hasher, hi);
}
crate::swift_entry!(obuntu_dur_hash_into, body_dur_hash_into);

extern "C" fn body_dur_desc(f: &mut abi::Frame) {
    let secs = dur_to_f64_secs(dur_from_regs(f.arg(0), f.arg(1)));
    let (w0, w1) = rust_to_string(&format!("{secs:.6} seconds"));
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_dur_desc, body_dur_desc);

// Indirect-pointer witness helpers shared by Duration and Clock.Instant (both 16-byte i128 attoseconds)
extern "C" fn body_i128_wt_eq(f: &mut abi::Frame) {
    f.ret1((dur_load(f.arg(0)) == dur_load(f.arg(1))) as u64);
}
crate::swift_entry!(obuntu_i128_wt_eq, body_i128_wt_eq);

extern "C" fn body_i128_wt_lt(f: &mut abi::Frame) {
    f.ret1((dur_load(f.arg(0)) < dur_load(f.arg(1))) as u64);
}
crate::swift_entry!(obuntu_i128_wt_lt, body_i128_wt_lt);

extern "C" fn body_i128_wt_le(f: &mut abi::Frame) {
    f.ret1((dur_load(f.arg(0)) <= dur_load(f.arg(1))) as u64);
}
crate::swift_entry!(obuntu_i128_wt_le, body_i128_wt_le);

extern "C" fn body_i128_wt_ge(f: &mut abi::Frame) {
    f.ret1((dur_load(f.arg(0)) >= dur_load(f.arg(1))) as u64);
}
crate::swift_entry!(obuntu_i128_wt_ge, body_i128_wt_ge);

extern "C" fn body_i128_wt_gt(f: &mut abi::Frame) {
    f.ret1((dur_load(f.arg(0)) > dur_load(f.arg(1))) as u64);
}
crate::swift_entry!(obuntu_i128_wt_gt, body_i128_wt_gt);

extern "C" fn body_i128_wt_hash_value(f: &mut abi::Frame) {
    let bytes = dur_load(f.self_).to_le_bytes();
    f.ret1(hasher_one_shot(0, &bytes));
}
crate::swift_entry!(obuntu_i128_wt_hash_value, body_i128_wt_hash_value);

extern "C" fn body_i128_wt_hash_into(f: &mut abi::Frame) {
    let hasher = f.arg(0);
    let p = f.self_;
    if p >= 0x1000 {
        hasher_combine_u64(hasher, rd64(p));
        hasher_combine_u64(hasher, rd64(p + 8));
    }
}
crate::swift_entry!(obuntu_i128_wt_hash_into, body_i128_wt_hash_into);

extern "C" fn body_i128_wt_raw_hash(f: &mut abi::Frame) {
    let bytes = dur_load(f.self_).to_le_bytes();
    f.ret1(hasher_one_shot(f.arg(0), &bytes));
}
crate::swift_entry!(obuntu_i128_wt_raw_hash, body_i128_wt_raw_hash);

extern "C" fn body_dur_wt_zero(f: &mut abi::Frame) {
    dur_store(f.indirect, 0);
}
crate::swift_entry!(obuntu_dur_wt_zero, body_dur_wt_zero);

extern "C" fn body_dur_wt_add(f: &mut abi::Frame) {
    dur_store(f.indirect, dur_load(f.arg(0)).saturating_add(dur_load(f.arg(1))));
}
crate::swift_entry!(obuntu_dur_wt_add, body_dur_wt_add);

extern "C" fn body_dur_wt_add_eq(f: &mut abi::Frame) {
    let p = f.arg(0);
    dur_store(p, dur_load(p).saturating_add(dur_load(f.arg(1))));
}
crate::swift_entry!(obuntu_dur_wt_add_eq, body_dur_wt_add_eq);

extern "C" fn body_dur_wt_sub(f: &mut abi::Frame) {
    dur_store(f.indirect, dur_load(f.arg(0)).saturating_sub(dur_load(f.arg(1))));
}
crate::swift_entry!(obuntu_dur_wt_sub, body_dur_wt_sub);

extern "C" fn body_dur_wt_sub_eq(f: &mut abi::Frame) {
    let p = f.arg(0);
    dur_store(p, dur_load(p).saturating_sub(dur_load(f.arg(1))));
}
crate::swift_entry!(obuntu_dur_wt_sub_eq, body_dur_wt_sub_eq);

extern "C" fn body_dur_wt_div_int(f: &mut abi::Frame) {
    let lhs = dur_load(f.arg(0));
    let rhs = f.arg(1) as i64 as i128;
    dur_store(f.indirect, if rhs != 0 { lhs / rhs } else { 0 });
}
crate::swift_entry!(obuntu_dur_wt_div_int, body_dur_wt_div_int);

extern "C" fn body_dur_wt_div_self(f: &mut abi::Frame) {
    let a = dur_to_f64_secs(dur_load(f.arg(0)));
    let b = dur_to_f64_secs(dur_load(f.arg(1)));
    let q = if b != 0.0 { a / b } else { 0.0 };
    f.fret[0] = q.to_bits();
}
crate::swift_entry!(obuntu_dur_wt_div_self, body_dur_wt_div_self);

extern "C" fn body_dur_wt_mul_int(f: &mut abi::Frame) {
    let lhs = dur_load(f.arg(0));
    let rhs = f.arg(1) as i64 as i128;
    dur_store(f.indirect, lhs.saturating_mul(rhs));
}
crate::swift_entry!(obuntu_dur_wt_mul_int, body_dur_wt_mul_int);

extern "C" fn body_dur_wt_desc(f: &mut abi::Frame) {
    let secs = dur_to_f64_secs(dur_load(f.self_));
    let (w0, w1) = rust_to_string(&format!("{secs:.6} seconds"));
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_dur_wt_desc, body_dur_wt_desc);

fn build_i128_comparable_wt(type_desc: u64, type_md: u64, eq_wt: u64) -> u64 {
    let p = proto_comparable();
    let w = make_witness_table(p, type_desc, &[eq_wt]);
    for (sym, entry) in [
        ("_$sSL1loiySbx_xtFZTq", crate::entry_addr!(obuntu_i128_wt_lt)),
        ("_$sSL2leoiySbx_xtFZTq", crate::entry_addr!(obuntu_i128_wt_le)),
        ("_$sSL2geoiySbx_xtFZTq", crate::entry_addr!(obuntu_i128_wt_ge)),
        ("_$sSL1goiySbx_xtFZTq", crate::entry_addr!(obuntu_i128_wt_gt)),
    ] {
        let slot = super::protocols::requirement(sym).unwrap() - desc::protocol_requirements_start(p);
        wr64(w + 8 + slot, entry);
    }
    conformance::register_direct_conformance(type_md, p, w);
    w
}

fn build_i128_hashable_wt(type_desc: u64, type_md: u64, eq_wt: u64) -> u64 {
    let p = proto_hashable();
    let w = make_witness_table(
        p,
        type_desc,
        &[
            eq_wt,
            crate::entry_addr!(obuntu_i128_wt_hash_value),
            crate::entry_addr!(obuntu_i128_wt_hash_into),
            crate::entry_addr!(obuntu_i128_wt_raw_hash),
        ],
    );
    conformance::register_direct_conformance(type_md, p, w);
    w
}

fn duration_eq_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        let w = make_witness_table(proto_equatable(), t_duration().0, &[crate::entry_addr!(obuntu_i128_wt_eq)]);
        conformance::register_direct_conformance(t_duration().1, proto_equatable(), w);
        w
    })
}

fn duration_comparable_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| build_i128_comparable_wt(t_duration().0, t_duration().1, duration_eq_wt()))
}

fn duration_hashable_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| build_i128_hashable_wt(t_duration().0, t_duration().1, duration_eq_wt()))
}

fn duration_additive_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        let w = make_witness_table(
            proto_additive_arithmetic(),
            t_duration().0,
            &[
                duration_eq_wt(),
                crate::entry_addr!(obuntu_dur_wt_zero),
                crate::entry_addr!(obuntu_dur_wt_add),
                crate::entry_addr!(obuntu_dur_wt_add_eq),
                crate::entry_addr!(obuntu_dur_wt_sub),
                crate::entry_addr!(obuntu_dur_wt_sub_eq),
            ],
        );
        conformance::register_direct_conformance(t_duration().1, proto_additive_arithmetic(), w);
        w
    })
}

fn duration_protocol_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        let w = make_witness_table(
            proto_duration_protocol(),
            t_duration().0,
            &[
                duration_comparable_wt(),
                duration_additive_wt(),
                crate::entry_addr!(obuntu_dur_wt_div_int),
                crate::entry_addr!(obuntu_dur_wt_div_self),
                crate::entry_addr!(obuntu_dur_wt_mul_int),
            ],
        );
        conformance::register_direct_conformance(t_duration().1, proto_duration_protocol(), w);
        w
    })
}

fn duration_custom_string_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        let w = make_witness_table(proto_custom_string(), t_duration().0, &[crate::entry_addr!(obuntu_dur_wt_desc)]);
        conformance::register_direct_conformance(t_duration().1, proto_custom_string(), w);
        w
    })
}

// ---- Swift.ContinuousClock & Swift.SuspendingClock (resilient structs) ----
// ContinuousClock / SuspendingClock are resilient 0-byte structs (`empty_tuple` VWT).
// ContinuousClock.Instant / SuspendingClock.Instant are resilient 16-byte structs storing signed
// 128-bit attoseconds since clock epoch (`CLOCK_BOOTTIME` for ContinuousClock, `CLOCK_MONOTONIC`
// for SuspendingClock). Because both Clock and Instant are resilient, all values are passed and
// returned indirectly via pointers (`f.indirect`, `f.self_`, `f.arg(n)`).

fn t_continuous_clock() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| make_value_type("Swift", "ContinuousClock", false, metadata::builtins().empty_tuple))
}

pub fn md_continuous_clock() -> u64 {
    t_continuous_clock().1
}

fn t_continuous_clock_instant() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| make_value_type("Swift", "ContinuousClock.Instant", false, metadata::builtins().i128))
}

fn t_suspending_clock() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| make_value_type("Swift", "SuspendingClock", false, metadata::builtins().empty_tuple))
}

pub fn md_suspending_clock() -> u64 {
    t_suspending_clock().1
}

fn t_suspending_clock_instant() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| make_value_type("Swift", "SuspendingClock.Instant", false, metadata::builtins().i128))
}

extern "C" fn ma_continuous_clock(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: t_continuous_clock().1, state: metadata::STATE_COMPLETE }
}

extern "C" fn ma_continuous_clock_instant(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: t_continuous_clock_instant().1, state: metadata::STATE_COMPLETE }
}

extern "C" fn ma_suspending_clock(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: t_suspending_clock().1, state: metadata::STATE_COMPLETE }
}

extern "C" fn ma_suspending_clock_instant(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: t_suspending_clock_instant().1, state: metadata::STATE_COMPLETE }
}

/// Resilient empty-struct initializer (`ContinuousClock.init()`, `SuspendingClock.init()`,
/// `Clock.continuous`, `Clock.suspending`): destination is in `f.indirect` (0 bytes).
extern "C" fn body_clock_init_empty(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_clock_init_empty, body_clock_init_empty);

extern "C" fn body_continuous_clock_now(f: &mut abi::Frame) {
    let now = super::concurrency::clock_now_attos(super::concurrency::CLOCK_BOOTTIME);
    dur_store(f.indirect, now);
}
crate::swift_entry!(obuntu_continuous_clock_now, body_continuous_clock_now);

extern "C" fn body_suspending_clock_now(f: &mut abi::Frame) {
    let now = super::concurrency::clock_now_attos(super::concurrency::CLOCK_MONOTONIC);
    dur_store(f.indirect, now);
}
crate::swift_entry!(obuntu_suspending_clock_now, body_suspending_clock_now);

extern "C" fn body_continuous_clock_min_res(f: &mut abi::Frame) {
    let res = super::concurrency::clock_res_attos(super::concurrency::CLOCK_BOOTTIME);
    let (lo, hi) = dur_to_regs(res);
    f.ret2(lo, hi);
}
crate::swift_entry!(obuntu_continuous_clock_min_res, body_continuous_clock_min_res);

extern "C" fn body_suspending_clock_min_res(f: &mut abi::Frame) {
    let res = super::concurrency::clock_res_attos(super::concurrency::CLOCK_MONOTONIC);
    let (lo, hi) = dur_to_regs(res);
    f.ret2(lo, hi);
}
crate::swift_entry!(obuntu_suspending_clock_min_res, body_suspending_clock_min_res);

extern "C" fn body_continuous_clock_wt_min_res(f: &mut abi::Frame) {
    let res = super::concurrency::clock_res_attos(super::concurrency::CLOCK_BOOTTIME);
    dur_store(f.indirect, res);
}
crate::swift_entry!(obuntu_continuous_clock_wt_min_res, body_continuous_clock_wt_min_res);

extern "C" fn body_suspending_clock_wt_min_res(f: &mut abi::Frame) {
    let res = super::concurrency::clock_res_attos(super::concurrency::CLOCK_MONOTONIC);
    dur_store(f.indirect, res);
}
crate::swift_entry!(obuntu_suspending_clock_wt_min_res, body_suspending_clock_wt_min_res);

// Concrete resilient Instant.advanced(by duration: Duration) -> Instant
// f.indirect = *mut Instant, f.self_ = *const Instant, (f.arg(0), f.arg(1)) = Duration by value
extern "C" fn body_clock_instant_advanced(f: &mut abi::Frame) {
    let base = dur_load(f.self_);
    let delta = dur_from_regs(f.arg(0), f.arg(1));
    dur_store(f.indirect, base.saturating_add(delta));
}
crate::swift_entry!(obuntu_clock_instant_advanced, body_clock_instant_advanced);

// Concrete resilient Instant.duration(to other: Instant) -> Duration
// f.self_ = *const Instant, f.arg(0) = *const Instant, returns Duration by value in (ret[0], ret[1])
extern "C" fn body_clock_instant_duration_to(f: &mut abi::Frame) {
    let other = dur_load(f.arg(0));
    let from = dur_load(f.self_);
    let (lo, hi) = dur_to_regs(other.saturating_sub(from));
    f.ret2(lo, hi);
}
crate::swift_entry!(obuntu_clock_instant_duration_to, body_clock_instant_duration_to);

// Protocol witness InstantProtocol.advanced(by duration: Self.Duration) -> Self
// f.indirect = *mut Instant, f.self_ = *const Instant, f.arg(0) = *const Duration (indirect!)
extern "C" fn body_clock_instant_wt_advanced(f: &mut abi::Frame) {
    let base = dur_load(f.self_);
    let delta = dur_load(f.arg(0));
    dur_store(f.indirect, base.saturating_add(delta));
}
crate::swift_entry!(obuntu_clock_instant_wt_advanced, body_clock_instant_wt_advanced);

// Protocol witness InstantProtocol.duration(to other: Self) -> Self.Duration
// f.indirect = *mut Duration (indirect!), f.self_ = *const Instant, f.arg(0) = *const Instant
extern "C" fn body_clock_instant_wt_duration_to(f: &mut abi::Frame) {
    let other = dur_load(f.arg(0));
    let from = dur_load(f.self_);
    dur_store(f.indirect, other.saturating_sub(from));
}
crate::swift_entry!(obuntu_clock_instant_wt_duration_to, body_clock_instant_wt_duration_to);

fn continuous_instant_eq_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        let w = make_witness_table(
            proto_equatable(),
            t_continuous_clock_instant().0,
            &[crate::entry_addr!(obuntu_i128_wt_eq)],
        );
        conformance::register_direct_conformance(t_continuous_clock_instant().1, proto_equatable(), w);
        w
    })
}

fn continuous_instant_comparable_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        build_i128_comparable_wt(
            t_continuous_clock_instant().0,
            t_continuous_clock_instant().1,
            continuous_instant_eq_wt(),
        )
    })
}

fn continuous_instant_hashable_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        build_i128_hashable_wt(
            t_continuous_clock_instant().0,
            t_continuous_clock_instant().1,
            continuous_instant_eq_wt(),
        )
    })
}

fn continuous_instant_protocol_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        let w = make_witness_table(
            proto_instant_protocol(),
            t_continuous_clock_instant().0,
            &[
                continuous_instant_comparable_wt(),
                continuous_instant_hashable_wt(),
                t_duration().1,
                duration_protocol_wt(),
                crate::entry_addr!(obuntu_clock_instant_wt_advanced),
                crate::entry_addr!(obuntu_clock_instant_wt_duration_to),
            ],
        );
        conformance::register_direct_conformance(t_continuous_clock_instant().1, proto_instant_protocol(), w);
        w
    })
}

fn continuous_clock_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        let w = make_witness_table(
            proto_clock(),
            t_continuous_clock().0,
            &[
                t_duration().1,
                t_continuous_clock_instant().1,
                continuous_instant_protocol_wt(),
                crate::entry_addr!(obuntu_continuous_clock_now),
                crate::entry_addr!(obuntu_continuous_clock_wt_min_res),
                super::concurrency::continuous_clock_sleep_tu(),
            ],
        );
        conformance::register_direct_conformance(t_continuous_clock().1, proto_clock(), w);
        w
    })
}

fn suspending_instant_eq_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        let w = make_witness_table(
            proto_equatable(),
            t_suspending_clock_instant().0,
            &[crate::entry_addr!(obuntu_i128_wt_eq)],
        );
        conformance::register_direct_conformance(t_suspending_clock_instant().1, proto_equatable(), w);
        w
    })
}

fn suspending_instant_comparable_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        build_i128_comparable_wt(
            t_suspending_clock_instant().0,
            t_suspending_clock_instant().1,
            suspending_instant_eq_wt(),
        )
    })
}

fn suspending_instant_hashable_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        build_i128_hashable_wt(
            t_suspending_clock_instant().0,
            t_suspending_clock_instant().1,
            suspending_instant_eq_wt(),
        )
    })
}

fn suspending_instant_protocol_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        let w = make_witness_table(
            proto_instant_protocol(),
            t_suspending_clock_instant().0,
            &[
                suspending_instant_comparable_wt(),
                suspending_instant_hashable_wt(),
                t_duration().1,
                duration_protocol_wt(),
                crate::entry_addr!(obuntu_clock_instant_wt_advanced),
                crate::entry_addr!(obuntu_clock_instant_wt_duration_to),
            ],
        );
        conformance::register_direct_conformance(t_suspending_clock_instant().1, proto_instant_protocol(), w);
        w
    })
}

fn suspending_clock_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        let w = make_witness_table(
            proto_clock(),
            t_suspending_clock().0,
            &[
                t_duration().1,
                t_suspending_clock_instant().1,
                suspending_instant_protocol_wt(),
                crate::entry_addr!(obuntu_suspending_clock_now),
                crate::entry_addr!(obuntu_suspending_clock_wt_min_res),
                super::concurrency::suspending_clock_sleep_tu(),
            ],
        );
        conformance::register_direct_conformance(t_suspending_clock().1, proto_clock(), w);
        w
    })
}

// __CocoaDictionary / __CocoaSet helpers over NSDictionary / NSSet
extern "C" fn body_cocoa_count(f: &mut abi::Frame) {
    let obj = f.arg(0);
    let n = if obj != 0 { unsafe { crate::frameworks::objc::msg_send(obj, "count", &[]) } } else { 0 };
    f.ret1(n);
}
crate::swift_entry!(obuntu_cocoa_count, body_cocoa_count);

extern "C" fn body_cocoa_dict_lookup(f: &mut abi::Frame) {
    let key = f.arg(0);
    let dict = f.arg(1);
    let v = if dict != 0 && key != 0 {
        let r = unsafe { crate::frameworks::objc::msg_send(dict, "objectForKey:", &[key]) };
        interop::objc_retain(r)
    } else {
        0
    };
    f.ret1(v);
}
crate::swift_entry!(obuntu_cocoa_dict_lookup, body_cocoa_dict_lookup);

extern "C" fn body_cocoa_set_member(f: &mut abi::Frame) {
    let key = f.arg(0);
    let set = f.arg(1);
    let v = if set != 0 && key != 0 {
        let r = unsafe { crate::frameworks::objc::msg_send(set, "member:", &[key]) };
        interop::objc_retain(r)
    } else {
        0
    };
    f.ret1(v);
}
crate::swift_entry!(obuntu_cocoa_set_member, body_cocoa_set_member);

extern "C" fn body_cocoa_set_contains(f: &mut abi::Frame) {
    let key = f.arg(0);
    let set = f.arg(1);
    let r = if set != 0 && key != 0 {
        unsafe { crate::frameworks::objc::msg_send(set, "containsObject:", &[key]) & 1 }
    } else {
        0
    };
    f.ret1(r);
}
crate::swift_entry!(obuntu_cocoa_set_contains, body_cocoa_set_contains);

extern "C" fn body_cocoa_is_equal(f: &mut abi::Frame) {
    let other = f.arg(0);
    let obj = f.arg(1);
    let r = if obj != 0 && other != 0 {
        unsafe { crate::frameworks::objc::msg_send(obj, "isEqual:", &[other]) & 1 }
    } else {
        (obj == other) as u64
    };
    f.ret1(r);
}
crate::swift_entry!(obuntu_cocoa_is_equal, body_cocoa_is_equal);

// Array.remove(at:) -> Element (indirect result in f.indirect, idx in arg(0), Array<Element> (or Element) md in arg(1), inout self in f.self_)
extern "C" fn body_array_remove_at(f: &mut abi::Frame) {
    let out = f.indirect;
    let idx = f.arg(0) as usize;
    let elem_ty = array_lvalue_elem(f.arg(1));
    let sp = f.self_;
    if sp == 0 || elem_ty == 0 { return; }
    let old = rd64(sp);
    if old == 0 || old == empty_array_storage() { return; }
    let cnt = array_count_of(old);
    if idx >= cnt { return; }
    let stride = metadata::stride_of(elem_ty);
    let storage = if heap::bridge_is_objc(old) || !heap::swift_isUniquelyReferenced_native(heap::bridge_pointer(old)) {
        let (ns, ne) = alloc_array_storage(elem_ty, cnt, cnt.max(4));
        if heap::bridge_is_objc(old) {
            let ns_arr = heap::bridge_pointer(old);
            for i in 0..cnt as u64 {
                let it = unsafe { crate::frameworks::objc::msg_send(ns_arr, "objectAtIndex:", &[i]) };
                let slot = ne + i * stride as u64;
                if !super::overlays::bridge_objc_to_value(it, slot, elem_ty) {
                    heap::swift_unknownObjectRetain(it);
                    wr64(slot, it);
                }
            }
        } else {
            let oe = array_storage_elems(heap::bridge_pointer(old), elem_ty);
            generic::swift_arrayInitWithCopy(ne, oe, cnt, elem_ty);
        }
        heap::swift_bridgeObjectRelease(old);
        wr64(sp, ns);
        ns
    } else {
        heap::bridge_pointer(old)
    };
    let base = array_storage_elems(storage, elem_ty);
    let slot = base + (idx * stride) as u64;
    if out != 0 {
        metadata::vwt_init_with_take(elem_ty, out, slot);
    } else {
        metadata::vwt_destroy(elem_ty, slot);
    }
    let tail = cnt - idx - 1;
    if tail > 0 && stride > 0 {
        unsafe {
            std::ptr::copy((slot + stride as u64) as *const u8, slot as *mut u8, tail * stride);
        }
    }
    wr64(storage + 16, (cnt - 1) as u64);
}
crate::swift_entry!(obuntu_array_remove_at, body_array_remove_at);

// Array.withUnsafeBytes / withUnsafeMutableBytes
// Args: body_fn=arg(0), body_ctx=arg(1), Element=arg(2), Result=arg(3), self_storage=arg(4) (or f.self_ for mutable)
extern "C" fn body_array_with_unsafe_bytes(f: &mut abi::Frame) {
    let body_fn = f.arg(0);
    let body_ctx = f.arg(1);
    let elem_ty = f.arg(2);
    let storage = if f.self_ != 0 { heap::bridge_pointer(rd64(f.self_)) } else { heap::bridge_pointer(f.arg(4)) };
    let (ptr, byte_len) = if storage == 0 || storage == empty_array_storage() {
        (0u64, 0u64)
    } else {
        let cnt = rd64(storage + 16) as usize;
        let stride = metadata::stride_of(elem_ty);
        (array_storage_elems(storage, elem_ty), (cnt * stride) as u64)
    };
    if body_fn != 0 {
        let mut sc = abi::SwiftCall {
            func: body_fn,
            self_: body_ctx,
            error: 0,
            async_ctx: 0,
            indirect: f.indirect,
            gpr: [ptr, byte_len, 0, 0, 0, 0],
            xmm: [0; 8],
            stack: 0,
            nstack: 0,
            ret: [0; 4],
            fret: [0; 4],
        };
        abi::invoke(&mut sc);
        f.ret = sc.ret;
        f.fret = sc.fret;
        f.error = sc.error;
    }
}
crate::swift_entry!(obuntu_array_with_unsafe_bytes, body_array_with_unsafe_bytes);

// Dictionary._native / Set._native (pass-through storage)
extern "C" fn body_dict_native_wrap(f: &mut abi::Frame) {
    f.ret1(f.arg(0));
}
crate::swift_entry!(obuntu_dict_native_wrap, body_dict_native_wrap);

// Dictionary.updateValue(_ value: __owned Value, forKey key: Key) -> Value?   [mutating]
// x8 &result, x0 &value, x1 &key, x2 Dictionary<Key, Value>, x20 &self
extern "C" fn body_dict_update_value(f: &mut abi::Frame) {
    let out_opt = f.indirect;
    let (val_ptr, key_ptr) = (f.arg(0), f.arg(1));
    let (k_ty, v_ty, k_wt) = dict_lvalue_types(f.arg(2), f.arg(3), f.arg(4));
    if f.self_ == 0 || k_ty == 0 || v_ty == 0 {
        return;
    }
    let found = dict_upsert(f.self_, key_ptr, val_ptr, k_ty, v_ty, k_wt, out_opt);
    if out_opt != 0 {
        metadata::vwt_store_tag_sp(v_ty, out_opt, if found { 0 } else { 1 }, 1);
    }
}
crate::swift_entry!(obuntu_dict_update_value, body_dict_update_value);

// Dictionary.removeValue(forKey:) -> Value?   [mutating]
// x8 &result, x0 &key, x1 Dictionary<Key, Value>, x20 &self
extern "C" fn body_dict_remove_value(f: &mut abi::Frame) {
    let out_opt = f.indirect;
    let key_ptr = f.arg(0);
    let (k_ty, v_ty, k_wt) = dict_lvalue_types(f.arg(1), f.arg(2), f.arg(3));
    if f.self_ == 0 || k_ty == 0 || v_ty == 0 {
        return;
    }
    let found = dict_remove_key(f.self_, key_ptr, k_ty, v_ty, k_wt, out_opt);
    if out_opt != 0 {
        metadata::vwt_store_tag_sp(v_ty, out_opt, if found { 0 } else { 1 }, 1);
    }
}
crate::swift_entry!(obuntu_dict_remove_value, body_dict_remove_value);

// Dictionary._Variant.removeAll(keepingCapacity: Bool)   [mutating]
extern "C" fn body_dict_remove_all(f: &mut abi::Frame) {
    let slot = f.self_;
    if slot == 0 {
        return;
    }
    if f.arg(0) & 1 != 0 && !heap::bridge_is_objc(rd64(slot)) {
        let unique = slot_is_unique(slot);
        hashed_remove_all(slot, unique, false);
    } else {
        hashed_release(rd64(slot));
        wr64(slot, empty_dict_singleton());
    }
}
crate::swift_entry!(obuntu_dict_remove_all, body_dict_remove_all);

// Dictionary._Variant.isUniquelyReferenced()   [mutating]
extern "C" fn body_dict_is_unique(f: &mut abi::Frame) {
    f.ret1(u64::from(f.self_ != 0 && slot_is_unique(f.self_)));
}
crate::swift_entry!(obuntu_dict_is_unique, body_dict_is_unique);

// Set.contains(_ member: Element) -> Bool
// x0 &member, x1 self storage, x2 Element, x3 Element: Hashable
extern "C" fn body_set_contains(f: &mut abi::Frame) {
    let key_ptr = f.arg(0);
    let raw = f.arg(1);
    let (k_ty, k_wt) = (f.arg(2), f.arg(3));
    if raw >= 0x1000 && !is_empty_hashed_storage(raw) && heap::bridge_is_objc(raw) {
        let ns = heap::bridge_pointer(raw);
        let r = super::overlays::bridge_value_to_objc(key_ptr, k_ty).map(|k| {
            let hit = unsafe { crate::frameworks::objc::msg_send(ns, "containsObject:", &[k]) } & 0xff != 0;
            interop::objc_release(k);
            hit
        });
        f.ret1(u64::from(r.unwrap_or(false)));
        return;
    }
    f.ret1(u64::from(hashed_find(raw, k_ty, k_wt, key_ptr).1));
}
crate::swift_entry!(obuntu_set_contains, body_set_contains);

/// Insert an owned element at `new_ptr` into a `Set<Element>` lvalue slot (handling
/// empty singletons, bridged `NSSet` conversion, COW uniqueness, capacity growth, and duplicates).
pub fn set_insert_element(slot: u64, k_ty: u64, k_wt: u64, new_ptr: u64, out_member: u64) -> bool {
    if slot == 0 || k_ty == 0 || new_ptr == 0 {
        return false;
    }
    let k_wt = if k_wt == 0 { hashable_wt_of(k_ty) } else { k_wt };
    hashed_native_slot(slot, k_ty, 0, true);
    let is_unique = slot_is_unique(slot);
    let (mut b, found) = hashed_find(rd64(slot), k_ty, k_wt, new_ptr);
    let ks = metadata::stride_of(k_ty) as u64;
    if found {
        if out_member != 0 {
            metadata::vwt_init_with_copy(k_ty, out_member, rd64(rd64(slot) + 48) + b as u64 * ks);
        }
        metadata::vwt_destroy(k_ty, new_ptr);
        return false;
    }
    let count = { let s = rd64(slot); if is_empty_hashed_storage(s) { 0 } else { rd64(s + 16) as usize } };
    if hashed_ensure_unique(slot, is_unique, count + 1, k_ty, 0, k_wt, true) {
        b = hashed_find(rd64(slot), k_ty, k_wt, new_ptr).0;
    }
    let storage = rd64(slot);
    let kp = rd64(storage + 48) + b as u64 * ks;
    metadata::vwt_init_with_take(k_ty, kp, new_ptr);
    bucket_set(storage, b, true);
    wr64(storage + 16, rd64(storage + 16) + 1);
    if out_member != 0 {
        metadata::vwt_init_with_copy(k_ty, out_member, kp);
    }
    true
}

// Set.insert(_ newMember: __owned Element) -> (inserted: Bool, memberAfterInsert: Element)   [mutating]
// x0 &memberAfterInsert, x1 &newMember, x2 Set<Element>, x20 &self
extern "C" fn body_set_insert(f: &mut abi::Frame) {
    let (out_member, new_ptr) = (f.arg(0), f.arg(1));
    let (k_ty, k_wt) = set_lvalue_types(f.arg(2), f.arg(3));
    f.ret1(u64::from(set_insert_element(f.self_, k_ty, k_wt, new_ptr, out_member)));
}
crate::swift_entry!(obuntu_set_insert, body_set_insert);

// Set.remove(_ member: Element) -> Element?   [mutating]
// x8 &result, x0 &member, x1 Set<Element>, x20 &self
extern "C" fn body_set_remove(f: &mut abi::Frame) {
    let out_opt = f.indirect;
    let key_ptr = f.arg(0);
    let (k_ty, k_wt) = set_lvalue_types(f.arg(1), f.arg(2));
    let slot = f.self_;
    if slot == 0 || k_ty == 0 {
        return;
    }
    let opt_md = k_ty;
    hashed_native_slot(slot, k_ty, 0, true);
    let (b, found) = hashed_find(rd64(slot), k_ty, k_wt, key_ptr);
    if !found {
        if out_opt != 0 {
            metadata::vwt_store_tag_sp(opt_md, out_opt, 1, 1);
        }
        return;
    }
    let cap = rd64(rd64(slot) + 24) as usize;
    let is_unique = slot_is_unique(slot);
    hashed_ensure_unique(slot, is_unique, cap, k_ty, 0, k_wt, true);
    let storage = rd64(slot);
    let kp = rd64(storage + 48) + b as u64 * metadata::stride_of(k_ty) as u64;
    if out_opt != 0 {
        metadata::vwt_init_with_take(k_ty, out_opt, kp);
        metadata::vwt_store_tag_sp(opt_md, out_opt, 0, 1);
    } else {
        metadata::vwt_destroy(k_ty, kp);
    }
    hashed_delete_at(storage, b, k_ty, 0, k_wt, true);
}
crate::swift_entry!(obuntu_set_remove, body_set_remove);

extern "C" fn body_array_remove_all(f: &mut abi::Frame) {
    if f.self_ != 0 {
        wr64(f.self_, empty_array_storage());
    }
}
crate::swift_entry!(obuntu_array_remove_all, body_array_remove_all);

extern "C" fn body_array_concat(f: &mut abi::Frame) {
    let a = f.arg(0);
    let b = f.arg(1);
    let elem_ty = f.arg(2);
    let na = if a != 0 && a != empty_array_storage() { rd64(a + 16) as usize } else { 0 };
    let nb = if b != 0 && b != empty_array_storage() { rd64(b + 16) as usize } else { 0 };
    if na + nb == 0 {
        f.ret1(empty_array_storage());
        return;
    }
    let am = metadata::align_mask_of(elem_ty);
    let stride = metadata::stride_of(elem_ty) as u64;
    let (out, dst) = alloc_array_storage(elem_ty, na + nb, na + nb);
    if na > 0 {
        let src = array_elements_base(a, am);
        for i in 0..na as u64 {
            metadata::vwt_init_with_copy(elem_ty, dst + i * stride, src + i * stride);
        }
    }
    if nb > 0 {
        let src = array_elements_base(b, am);
        for i in 0..nb as u64 {
            metadata::vwt_init_with_copy(elem_ty, dst + (na as u64 + i) * stride, src + i * stride);
        }
    }
    f.ret1(out);
}
crate::swift_entry!(obuntu_array_concat, body_array_concat);

// Swift.CommandLine (argc, unsafeArgv, arguments)
extern "C" fn body_cmdline_argc(f: &mut abi::Frame) {
    let (argc, _, _, _) = crate::libsystem::init_args();
    f.ret1(argc as u32 as u64);
}
crate::swift_entry!(obuntu_cmdline_argc, body_cmdline_argc);

extern "C" fn body_cmdline_argv(f: &mut abi::Frame) {
    let (_, argv, _, _) = crate::libsystem::init_args();
    f.ret1(argv as u64);
}
crate::swift_entry!(obuntu_cmdline_argv, body_cmdline_argv);

extern "C" fn body_cmdline_arguments(f: &mut abi::Frame) {
    let (argc, argv, _, _) = crate::libsystem::init_args();
    let n = argc.max(0) as usize;
    if n == 0 || argv.is_null() {
        f.ret1(empty_array_storage());
        return;
    }
    let (storage, base) = alloc_array_storage(md_string(), n, n);
    for i in 0..n {
        let p = unsafe { *argv.add(i) };
        let s = abi::cstr(p as u64);
        let (w0, w1) = rust_to_string(&s);
        wr64(base + (i as u64) * 16, w0);
        wr64(base + (i as u64) * 16 + 8, w1);
    }
    wr64(storage + 16, n as u64);
    f.ret1(storage);
}
crate::swift_entry!(obuntu_cmdline_arguments, body_cmdline_arguments);

pub fn resolve(name: &str) -> Option<u64> {
    let b = metadata::builtins();
    let hit = match name {
        // Empty collection singletons
        "__swiftEmptyArrayStorage" | "_swiftEmptyArrayStorage" => empty_array_storage(),
        "__swiftEmptyDictionarySingleton" | "_swiftEmptyDictionarySingleton" => empty_dict_singleton(),
        "__swiftEmptySetSingleton" | "_swiftEmptySetSingleton" => empty_set_singleton(),
        // Builtin & structural FullMetadata symbols (`FullMetadata` = `md - 8`; callers add +8 for address point!)
        "_$sytN" => metadata::empty_tuple() - 8,
        "_$sypN" => metadata::any_metadata() - 8,
        "_$syXlN" => metadata::any_object_metadata() - 8,
        "_$sBi1_N" => metadata::opaque_metadata(b.i1) - 8,
        "_$sBi8_N" => metadata::opaque_metadata(b.i8) - 8,
        "_$sBi16_N" => metadata::opaque_metadata(b.i16) - 8,
        "_$sBi32_N" => metadata::opaque_metadata(b.i32) - 8,
        "_$sBi64_N" => metadata::opaque_metadata(b.i64) - 8,
        "_$sBi128_N" => metadata::opaque_metadata(b.i128) - 8,
        "_$sBf32_N" => metadata::opaque_metadata(b.f32) - 8,
        "_$sBf64_N" => metadata::opaque_metadata(b.f64) - 8,
        "_$sBoN" => metadata::opaque_metadata(b.native) - 8,
        "_$sBON" => metadata::opaque_metadata(b.unknown) - 8,
        "_$sBbN" => metadata::opaque_metadata(b.bridge) - 8,
        "_$sBpN" => metadata::opaque_metadata(b.raw_ptr) - 8,
        // Builtin VWTs (`WV`)
        "_$sBi8_WV" => b.i8,
        "_$sBi16_WV" => b.i16,
        "_$sBi32_WV" => b.i32,
        "_$sBi64_WV" => b.i64,
        "_$sBoWV" => b.native,
        "_$sBOWV" => b.unknown,
        "_$sBbWV" => b.bridge,
        "_$sBpWV" => b.raw_ptr,
        "_$sytWV" => b.empty_tuple,
        "_$syycWV" => b.thick_func,
        // Nominal type metadata (`N`) & descriptors (`Mn`)
        "_$sSiN" => md_int(),
        "_$sSiMn" => desc_int(),
        "_$sSuN" => md_uint(),
        "_$sSuMn" => desc_uint(),
        "_$sSbN" => md_bool(),
        "_$sSbMn" => desc_bool(),
        "_$sSfN" => md_float(),
        "_$sSfMn" => desc_float(),
        "_$sSdN" => md_double(),
        "_$sSdMn" => desc_double(),
        "_$s12CoreGraphics7CGFloatVMn" => t_cgfloat().0,
        "_$s12CoreGraphics7CGFloatVN" => t_cgfloat().1,
        "_$sSSN" => md_string(),
        "_$sSSMn" => desc_string(),
        "_$ss11AnyHashableVN" => md_any_hashable(),
        "_$ss11AnyHashableVMn" => desc_any_hashable(),
        "_$ss11AnyHashableVMa" => ma_any_hashable as *const () as u64,
        "_$ss11AnyHashableVSHsWP" => any_hashable_hashable_wt(),
        "_$ss11AnyHashableVSQsWP" => any_hashable_eq_wt(),
        "_$ss11AnyHashableVyABxcSHRzlufC"
        | "_$ss21_convertToAnyHashableys0cD0VxSHRzlF" => crate::entry_addr!(obuntu_ah_init),
        "_$ss11AnyHashableV4baseypvg" => crate::entry_addr!(obuntu_ah_base),
        "_$ss11AnyHashableV2eeoiySbAB_ABtFZ" => crate::entry_addr!(obuntu_ah_eq),
        "_$ss11AnyHashableV4hash4intoys6HasherVz_tF" => crate::entry_addr!(obuntu_ah_hash_into),
        "_$ss11AnyHashableV13_rawHashValue4seedS2i_tF" => crate::entry_addr!(obuntu_ah_raw_hash),
        "_$ss11AnyHashableV11descriptionSSvg" => crate::entry_addr!(obuntu_ah_desc),
        "_$sSsN" => md_substring(),
        "_$sSJN" => md_character(),
        "_$ss4Int8VN" => md_int8(),
        "_$ss4Int8VMn" => desc_int8(),
        "_$ss5Int16VN" => md_int16(),
        "_$ss5Int16VMn" => desc_int16(),
        "_$ss5Int32VN" => md_int32(),
        "_$ss5Int32VMn" => desc_int32(),
        "_$ss5Int64VN" => md_int64(),
        "_$ss5Int64VMn" => desc_int64(),
        "_$ss5UInt8VN" => md_uint8(),
        "_$ss5UInt8VMn" => desc_uint8(),
        "_$ss6UInt16VN" => md_uint16(),
        "_$ss6UInt16VMn" => desc_uint16(),
        "_$ss6UInt32VN" => md_uint32(),
        "_$ss6UInt32VMn" => desc_uint32(),
        "_$ss6UInt64VN" => md_uint64(),
        "_$ss6UInt64VMn" => desc_uint64(),
        "_$ss5NeverON" => md_never(),
        "_$ss5NeverOMn" => desc_never(),
        "_$ss12StaticStringVN" => md_static_string(),
        "_$ss26DefaultStringInterpolationVN" => t_default_str_interp().1,
        "_$ss26DefaultStringInterpolationVs16TextOutputStreamsWP" => {
            make_witness_table(proto_text_output_stream(), t_default_str_interp().0, &[crate::entry_addr!(obuntu_string_append)])
        }
        "_$sSON" => md_object_identifier(),
        "_$sSOMn" => t_obj_id().0,
        "_$sSVN" => md_unsafe_raw_pointer(),
        "_$sSVMn" => t_unsafe_raw().0,
        "_$sSvN" => md_unsafe_mutable_raw_pointer(),
        "_$sSvMn" => t_unsafe_mut_raw().0,
        "_$sSWN" => md_unsafe_raw_buffer_pointer(),
        "_$sSWMn" => t_unsafe_raw_buf().0,
        "_$sSwN" => md_unsafe_mutable_raw_buffer_pointer(),
        "_$sSwMn" => t_unsafe_mut_raw_buf().0,
        "_$sSaMn" => desc_array(),
        "_$sSaMa" => ma_array as *const () as u64,
        "_$ss15ContiguousArrayVMn" => desc_contiguous_array(),
        "_$ss15ContiguousArrayVMa" => ma_contiguous_array as *const () as u64,
        "_$sSDMn" => desc_dictionary(),
        "_$sSDMa" => ma_dictionary as *const () as u64,
        "_$sShMn" => desc_set(),
        "_$sShMa" => ma_set as *const () as u64,
        "_$ss17_NativeDictionaryVMn" => desc_native_dictionary(),
        "_$ss17_NativeDictionaryVMa" => ma_native_dictionary as *const () as u64,
        "_$ss10_NativeSetVMn" => desc_native_set(),
        "_$ss10_NativeSetVMa" => ma_native_set as *const () as u64,
        "_$sSqMn" => desc_optional(),
        "_$sSqMa" => ma_optional as *const () as u64,
        "_$ss6ResultOMn" => desc_result(),
        "_$ss6ResultOMa" => ma_result as *const () as u64,
        "_$sSnMn" => desc_range(),
        "_$sSnMa" => ma_generic1_desc::<0> as *const () as u64,
        "_$sSNMn" => desc_closed_range(),
        "_$sSNMa" => ma_generic1_desc::<1> as *const () as u64,
        "_$sSPMn" => desc_unsafe_pointer(),
        "_$sSPMa" => ma_generic1_desc::<2> as *const () as u64,
        "_$sSpMn" => desc_unsafe_mutable_pointer(),
        "_$sSpMa" => ma_generic1_desc::<3> as *const () as u64,
        "_$sSRMn" => desc_unsafe_buffer_pointer(),
        "_$sSRMa" => ma_generic1_desc::<4> as *const () as u64,
        "_$sSrMn" => desc_unsafe_mutable_buffer_pointer(),
        "_$sSrMa" => ma_generic1_desc::<5> as *const () as u64,
        "_$sSR5start5countSRyxGSPyxGSg_SitcfC"
        | "_$sSr5start5countSryxGSpyxGSg_SitcfC"
        | "_$sSr8mutatingSryxGSRyxG_tcfC"
        | "_$sSRySRyxGSryxGcfC" => crate::entry_addr!(obuntu_ubp_init),
        "_$sSr6_emptySryxGyt_tcfC" => crate::entry_addr!(obuntu_ubp_empty),
        "_$sSr8allocate8capacitySryxGSi_tFZ" => crate::entry_addr!(obuntu_umbp_allocate),
        "_$sSr10deallocateyyF" => crate::entry_addr!(obuntu_umbp_deallocate),
        "_$sSr10initialize9repeatingyx_tF" => crate::entry_addr!(obuntu_umbp_init_repeating),
        "_$sSr6swapAtyySi_SitF" => crate::entry_addr!(obuntu_umbp_swap_at),
        "_$sSR13_copyContents12initializingSR8IteratorVyx_G_SitSryxG_tF" => crate::entry_addr!(obuntu_ubp_copy_contents),
        "_$ss16IndexingIteratorVMn" => desc_indexing_iterator(),
        "_$ss16IndexingIteratorVMa" => ma_indexing_iterator as *const () as u64,
        "_$ss5SliceVMn" => desc_slice(),
        "_$ss20__StaticArrayStorageCN" => array_storage_metadata_for(0),
        "_$ss23_ContiguousArrayStorageCMn" => desc_contiguous_array_storage(),
        "_$ss23_ContiguousArrayStorageCMa" => ma_contiguous_array_storage as *const () as u64,
        "_$ss28__ContiguousArrayStorageBaseCMa" => ma_contiguous_array_storage_base as *const () as u64,
        "_$ss18_DictionaryStorageCMn" => desc_dictionary_storage(),
        "_$ss18_DictionaryStorageCMa" => ma_dictionary_storage as *const () as u64,
        "_$ss11_SetStorageCMn" => desc_set_storage(),
        "_$ss11_SetStorageCMa" => ma_set_storage as *const () as u64,
        "_$ss12_SwiftObjectCMn" | "_$sBoMn" => module_desc("Swift"),
        // Protocols (`Mp`)
        "_$sSQMp" => proto_equatable(),
        "_$sSHMp" => proto_hashable(),
        "_$sSLMp" => proto_comparable(),
        "_$ss5ErrorMp" => proto_error(),
        "_$ss23CustomStringConvertibleMp" => proto_custom_string(),
        "_$ss28CustomDebugStringConvertibleMp" => proto_custom_debug_string(),
        "_$sSTMp" => proto_sequence(),
        "_$sSTTL" => desc::protocol_requirements_base(proto_sequence()),
        "_$sSlMp" => proto_collection(),
        "_$sSlTL" => desc::protocol_requirements_base(proto_collection()),
        "_$sSKMp" => proto_bidirectional_collection(),
        "_$sSkMp" => proto_random_access_collection(),
        "_$sSMMp" => proto_mutable_collection(),
        "_$sSmMp" => proto_range_replaceable_collection(),
        "_$sStMp" => proto_iterator(),
        "_$sSYMp" => proto_raw_representable(),
        "_$sSEMp" => proto_encodable(),
        "_$sSeMp" => proto_decodable(),
        "_$ss8SendableMp" => proto_sendable(),
        "_$ss12IdentifiableMp" => proto_identifiable(),
        "_$ss7CVarArgMp" => proto_cvararg(),
        "_$ss25LosslessStringConvertibleMp" => proto_lossless_string(),
        "_$sSyMp" => proto_string_protocol(),
        "_$sSS10reflectingSSx_tclufC" | "_$sSS10describingSSx_tclufC" => {
            crate::entry_addr!(obuntu_string_reflecting)
        }
        "_$ss15_print_unlockedyyx_q_zts16TextOutputStreamR_r0_lF" => {
            crate::entry_addr!(obuntu_print_unlocked)
        }
        "_$sSd5write2toyxz_ts16TextOutputStreamRzlF" => crate::entry_addr!(obuntu_double_write_to),
        "_$sSf5write2toyxz_ts16TextOutputStreamRzlF" => crate::entry_addr!(obuntu_float_write_to),
        "_$sSJ5write2toyxz_ts16TextOutputStreamRzlF" => crate::entry_addr!(obuntu_char_write_to),
        "_$sSd11descriptionSSvg" => crate::entry_addr!(obuntu_double_desc),
        "_$sSf11descriptionSSvg" => crate::entry_addr!(obuntu_float_desc),
        "_$sSzsE11descriptionSSvg" => crate::entry_addr!(obuntu_int_proto_desc),
        "_$ss12StaticStringV11descriptionSSvg" => crate::entry_addr!(obuntu_static_string_desc),
        "_$ss26DefaultStringInterpolationV06appendC0yyxlF"
        | "_$ss26DefaultStringInterpolationV06appendC0yyxs06CustomB11ConvertibleRzlF" => {
            crate::entry_addr!(obuntu_interp_append_any)
        }
        "_$sSD5countSivg" | "_$sSh5countSivg" => crate::entry_addr!(obuntu_dict_count),
        "_$sSD7isEmptySbvg" | "_$sSh7isEmptySbvg" => crate::entry_addr!(obuntu_dict_is_empty),
        "_$sSa15reserveCapacityyySiF"
        | "_$ss15ContiguousArrayV15reserveCapacityyySiF"
        | "_$sSD15reserveCapacityyySiF"
        | "_$sSh15reserveCapacityyySiF"
        | "_$sSa21_makeMutableAndUniqueyyF"
        | "_$ss15ContiguousArrayV21_makeMutableAndUniqueyyF" => crate::entry_addr!(obuntu_stdlib_noop),
        "_$sSa11descriptionSSvg"
        | "_$sSa16debugDescriptionSSvg"
        | "_$sSD11descriptionSSvg"
        | "_$sSh11descriptionSSvg" => crate::entry_addr!(obuntu_coll_description),
        "_$sS2Dyxq_GycfC" => crate::entry_addr!(obuntu_dict_init_empty),
        "_$sS2hyxGycfC" => crate::entry_addr!(obuntu_set_init_empty),
        "_$sS2ayxGycfC" => crate::entry_addr!(obuntu_array_init_empty),
        "_$sSD17dictionaryLiteralSDyxq_Gx_q_td_tcfC" => crate::entry_addr!(obuntu_dict_init_literal),
        "_$sSD5merge_16uniquingKeysWithySDyxq_Gn_q_q__q_tKXEtKF" => crate::entry_addr!(obuntu_dict_merge),
        "_$sSD7merging_16uniquingKeysWithSDyxq_GAE_q_q__q_tKXEtKF" => crate::entry_addr!(obuntu_dict_merging),
        "_$sSD7_nativeSDyxq_Gs17_NativeDictionaryVyxq_Gn_tcfC"
        | "_$sSh7_nativeShyxGs10_NativeSetVyxGn_tcfC" => crate::entry_addr!(obuntu_dict_native_wrap),
        "_$sSD11updateValue_6forKeyq_Sgq_n_xtF" => crate::entry_addr!(obuntu_dict_update_value),
        "_$sSD11removeValue6forKeyq_Sgx_tF" => crate::entry_addr!(obuntu_dict_remove_value),
        "_$sSD8_VariantV9removeAll15keepingCapacityySb_tF" => crate::entry_addr!(obuntu_dict_remove_all),
        "_$sSD8_VariantV20isUniquelyReferencedSbyF" => crate::entry_addr!(obuntu_dict_is_unique),
        "_$sSh8containsySbxF" => crate::entry_addr!(obuntu_set_contains),
        "_$sSh6insertySb8inserted_x17memberAfterInserttxnF" => crate::entry_addr!(obuntu_set_insert),
        "_$sSh6removeyxSgxF" => crate::entry_addr!(obuntu_set_remove),
        "_$sSa9removeAll15keepingCapacityySb_tF"
        | "_$ss15ContiguousArrayV9removeAll15keepingCapacityySb_tF" => crate::entry_addr!(obuntu_array_remove_all),
        "_$sSa1poiySayxGAB_ABtFZ" => crate::entry_addr!(obuntu_array_concat),
        "_$ss11CommandLineO4argcs5Int32VvgZ" | "_$ss11CommandLineO5_argcs5Int32VvgZ" => {
            crate::entry_addr!(obuntu_cmdline_argc)
        }
        "_$ss11CommandLineO10unsafeArgvSpySpys4Int8VGSgGvgZ"
        | "_$ss11CommandLineO11_unsafeArgvSpySpys4Int8VGSgGvgZ" => {
            crate::entry_addr!(obuntu_cmdline_argv)
        }
        "_$ss11CommandLineO9argumentsSaySSGvgZ" => crate::entry_addr!(obuntu_cmdline_arguments),
        "_$ss10SetAlgebraMp" => proto_set_algebra(),
        "_$ss10SetAlgebraPyxqd__ncSTRd__7ElementQyd__ACRtzlufCTj" => crate::entry_addr!(obuntu_set_algebra_init_seq),
        "_$ss15CollectionOfOneVyAByxGxcfC" => crate::entry_addr!(obuntu_collection_of_one),
        "_$ss10SetAlgebraPxycfCTj" => crate::entry_addr!(obuntu_set_algebra_init),
        "_$ss9OptionSetMp" => proto_option_set(),
        "_$ss12CaseIterableMp" => proto_case_iterable(),
        "_$ss25ExpressibleByArrayLiteralMp" => proto_expr_array(),
        "_$ss20_SwiftNewtypeWrapperMp" => proto_newtype_wrapper(),
        "_$ss5ErrorWS" => desc::protocol_requirements_start(proto_error()),
        // Witness tables (`WP`) & conformance descriptors (`Mc`)
        "_$sSSSHsWP" => string_hashable_wt(),
        "_$sSSSQWP" | "_$sSSSQsWP" => string_eq_wt(),
        "_$sSiSHsWP" => int_hashable_wt(),
        "_$sSiSQsWP" => int_eq_wt(),
        "_$sSiSLsWP" => super::protocols::plain_table(md_int(), "Comparable"),
        "_$sSiSxsWP" => make_witness_table(proto_strideable(), desc_int(), &[super::protocols::plain_table(md_int(), "Comparable")]),
        "_$sSiSZsMc" => make_conformance_desc(proto_signed_integer(), desc_int(), &[]),
        "_$sSis23CustomStringConvertiblesWP" => make_witness_table(proto_custom_string(), desc_int(), &[crate::entry_addr!(obuntu_csc_desc_thunk)]),
        "_$ss5NeverOs5ErrorsWP" => never_error_wt(),
        "_$sSayxGSTsMc" => cd_array_seq(),
        "_$sSayxGSlsMc" => cd_array_col(),
        "_$sSayxGSKsMc" => make_conformance_desc(proto_bidirectional_collection(), desc_array(), &[]),
        "_$sSayxGSksMc" => make_conformance_desc(proto_random_access_collection(), desc_array(), &[]),
        "_$sSayxGSMsMc" => make_conformance_desc(proto_mutable_collection(), desc_array(), &[]),
        "_$sSayxGSmsMc" => make_conformance_desc(proto_range_replaceable_collection(), desc_array(), &[]),
        "_$sSayxGSesSeRzlMc" => super::protocols::generic_codable_cd(desc_array(), false),
        "_$sSayxGSEsSERzlMc" => super::protocols::generic_codable_cd(desc_array(), true),
        "_$ss15ContiguousArrayVyxGSTsMc" => cd_contiguous_array_seq(),
        "_$ss15ContiguousArrayVyxGSlsMc" => cd_contiguous_array_col(),
        "_$ss15ContiguousArrayVyxGSKsMc" => make_conformance_desc(proto_bidirectional_collection(), desc_contiguous_array(), &[]),
        "_$ss15ContiguousArrayVyxGSksMc" => make_conformance_desc(proto_random_access_collection(), desc_contiguous_array(), &[]),
        "_$ss15ContiguousArrayVyxGSMsMc" => make_conformance_desc(proto_mutable_collection(), desc_contiguous_array(), &[]),
        "_$ss15ContiguousArrayVyxGSmsMc" => make_conformance_desc(proto_range_replaceable_collection(), desc_contiguous_array(), &[]),
        "_$ss15ContiguousArrayVyxGSesSeRzlMc" => super::protocols::generic_codable_cd(desc_contiguous_array(), false),
        "_$ss15ContiguousArrayVyxGSEsSERzlMc" => super::protocols::generic_codable_cd(desc_contiguous_array(), true),
        "_$sShyxGSesSeRzrlMc" => super::protocols::generic_codable_cd(desc_set(), false),
        "_$sShyxGSEsSERzrlMc" => super::protocols::generic_codable_cd(desc_set(), true),
        "_$sxSgSesSeRzlMc" => super::protocols::generic_codable_cd(desc_optional(), false),
        "_$sxSgSEsSERzlMc" => super::protocols::generic_codable_cd(desc_optional(), true),
        "_$sSDyxq_GSesSeRzSeR_SHRzrlMc" => super::protocols::generic_codable_cd(desc_dictionary(), false),
        "_$sSDyxq_GSEsSERzSER_SHRzrlMc" => super::protocols::generic_codable_cd(desc_dictionary(), true),
        "_$sShyxGSTsMc" => cd_set_seq(),
        "_$ss16IndexingIteratorVyxGStsMc" => cd_indexing_iterator_st(),
        "_$ss5SliceVyxGSlsMc" => make_conformance_desc(proto_collection(), desc_slice(), &[]),
        "_$ss5SliceVyxGSKsSKRzrlMc" => make_conformance_desc(proto_bidirectional_collection(), desc_slice(), &[]),
        "_$ss5SliceVyxGSksSkRzrlMc" => make_conformance_desc(proto_random_access_collection(), desc_slice(), &[]),
        "_$sSnyxGSlsSxRzSZ6StrideRpzrlMc" => make_conformance_desc(proto_collection(), desc_range(), &[]),
        "_$sSnyxGSKsSxRzSZ6StrideRpzrlMc" => make_conformance_desc(proto_bidirectional_collection(), desc_range(), &[]),
        "_$sSnyxGSksSxRzSZ6StrideRpzrlMc" => make_conformance_desc(proto_random_access_collection(), desc_range(), &[]),
        "_$sSSSysMc" => make_conformance_desc(proto_string_protocol(), desc_string(), &[]),
        "_$sSSSTsWP" => make_witness_table(proto_sequence(), desc_string(), &[]),
        "_$sSSs25LosslessStringConvertiblesWP" => make_witness_table(proto_lossless_string(), desc_string(), &[]),
        // Method dispatch thunks (`Tj`)
        "_$sSQ2eeoiySbx_xtFZTj" => crate::entry_addr!(obuntu_equatable_eq_thunk),
        "_$sSH13_rawHashValue4seedS2i_tFTj" => crate::entry_addr!(obuntu_hashable_raw_hash_thunk),
        "_$ss23CustomStringConvertibleP11descriptionSSvgTj" => crate::entry_addr!(obuntu_csc_desc_thunk),
        "_$sST12makeIterator0B0QzyFTj" => crate::entry_addr!(obuntu_seq_make_iter_thunk),
        "_$sSt4next7ElementQzSgyFTj" => crate::entry_addr!(obuntu_iter_next_thunk),
        // Hasher methods
        "_$ss6HasherV5_seedABSi_tcfC" => crate::entry_addr!(obuntu_hasher_init_seed),
        "_$ss6HasherV8_combineyySuF" | "_$ss6HasherV8_combineyys6UInt64VF" => crate::entry_addr!(obuntu_hasher_combine_uint),
        "_$ss6HasherV8_combineyys5UInt8VF" => crate::entry_addr!(obuntu_hasher_combine_u8),
        "_$ss6HasherV8_combineyys6UInt32VF" => crate::entry_addr!(obuntu_hasher_combine_u32),
        "_$ss6HasherV8_combine5bytesySW_tF" | "_$ss6HasherV7combine5bytesySW_tF" => {
            crate::entry_addr!(obuntu_hasher_combine_bytes)
        }
        "_$ss6HasherV8_combine5bytes5countys6UInt64V_SitF" => crate::entry_addr!(obuntu_hasher_combine_bytes_cnt),
        "_$ss6HasherV9_finalizeSiyF" => crate::entry_addr!(obuntu_hasher_finalize),
        "_$ss6HasherV5_hash4seed_S2i_s6UInt64VtFZ" | "_$ss6HasherV5_hash4seed_S2i_SuVtFZ" => {
            crate::entry_addr!(obuntu_hasher_hash_u64)
        }
        "_$ss6HasherV5_hash4seed_S2i_s6UInt32VtFZ" => crate::entry_addr!(obuntu_hasher_hash_u32),
        "_$ss6HasherV5_hash4seed_S2i_s5UInt8VtFZ" => crate::entry_addr!(obuntu_hasher_hash_u8),
        "_$ss6HasherV5_hash4seed5bytes5countS2i_s6UInt64VSitFZ" => crate::entry_addr!(obuntu_hasher_hash_bytes_cnt),
        "_$ss6HasherV5_hash4seed_S2i_SWtFZ" => crate::entry_addr!(obuntu_hasher_hash_raw_buf),
        // String methods
        "_$sSS6appendyySSF"
        | "_$sSS6appendyySJF"
        | "_$sSS6append10contentsOfySS_tF" => crate::entry_addr!(obuntu_string_append),
        "_$sSS6append10contentsOfyx_tSTRzSJ7ElementRtzlF" => crate::entry_addr!(obuntu_string_append_char_seq),
        "_$sSS15reserveCapacityyySiF" => crate::entry_addr!(obuntu_array_noop),
        "_$sSS9hasPrefixySbSSF" => crate::entry_addr!(obuntu_string_has_prefix),
        "_$sSS9hasSuffixySbSSF" => crate::entry_addr!(obuntu_string_has_suffix),
        "_$sSS7cStringSSSPys4Int8VG_tcfC"
        | "_$sSS7cStringSSSPys5UInt8VG_tcfC" => crate::entry_addr!(obuntu_string_init_cstr),
        "_$sSS14validatingUTF8SSSgSPys4Int8VG_tcfC" => crate::entry_addr!(obuntu_string_validating_utf8),
        "_$sSS12_tryFromUTF8ySSSgSRys5UInt8VGFZ" => crate::entry_addr!(obuntu_string_try_utf8),
        "_$sSS18_fromUTF8RepairingySS6result_Sb11repairsMadetSRys5UInt8VGFZ" => {
            crate::entry_addr!(obuntu_string_repair_utf8)
        }
        "_$sSS6remove2atSJSS5IndexV_tF" => crate::entry_addr!(obuntu_string_remove_at),
        "_$sSS14removeSubrangeyySnySS5IndexVGF" => crate::entry_addr!(obuntu_string_remove_subrange),
        "_$sSS9removeAll15keepingCapacityySb_tF" => crate::entry_addr!(obuntu_string_remove_all),
        "_$sSS16debugDescriptionSSvg" => crate::entry_addr!(obuntu_string_debug_desc),
        "_$sSS8UTF8ViewV13_foreignIndex5afterSS0D0VAF_tF" => crate::entry_addr!(obuntu_utf8_index_after),
        "_$sSS8UTF8ViewV13_foreignIndex6beforeSS0D0VAF_tF" => crate::entry_addr!(obuntu_utf8_index_before),
        "_$sSS8UTF8ViewV16_foreignDistance4from2toSiSS5IndexV_AGtF" => crate::entry_addr!(obuntu_utf8_distance),
        "_$sSS9UTF16ViewV5countSivg" | "_$sSS9UTF16ViewV13_foreignCountSiyF" => crate::entry_addr!(obuntu_utf16_count),
        "_$sSS9UTF16ViewV16_nativeGetOffset3forSiSS5IndexV_tF" => crate::entry_addr!(obuntu_utf16_native_offset),
        "_$sSS9UTF16ViewV17_foreignSubscript8positions6UInt16VSS5IndexV_tF" => crate::entry_addr!(obuntu_utf16_sub),
        "_$sSS9UTF16ViewV8distance4from2toSiSS5IndexV_AGtF" => crate::entry_addr!(obuntu_utf16_distance),
        "_$sSS17UnicodeScalarViewV6appendyys0A0O0B0VF" => crate::entry_addr!(obuntu_usv_append),
        "_$sSS9repeating5countSSSJ_SitcfC" => crate::entry_addr!(obuntu_string_repeating),
        "__swift_stdlib_operatingSystemVersion" => swift_stdlib_os_version as *const () as u64,
        "_$ss11_StringGutsV4growyySiF" => crate::entry_addr!(obuntu_string_grow),
        "_$ss27_stringCompareWithSmolCheck__9expectingSbs11_StringGutsV_ADs01_G16ComparisonResultOtF" => {
            crate::entry_addr!(obuntu_string_compare)
        }
        "_$sSS4hash4intoys6HasherVz_tF" => crate::entry_addr!(obuntu_string_hash_into),
        "_$sSS9hashValueSivg" => crate::entry_addr!(obuntu_string_hash_value),
        "_$sSv9hashValueSivg"
        | "_$sSV9hashValueSivg"
        | "_$sSp9hashValueSivg"
        | "_$sSP9hashValueSivg"
        | "_$sSO9hashValueSivg" => crate::entry_addr!(obuntu_ptr_hash_value),
        "_$sSv4hash4intoys6HasherVz_tF"
        | "_$sSV4hash4intoys6HasherVz_tF"
        | "_$sSp4hash4intoys6HasherVz_tF"
        | "_$sSP4hash4intoys6HasherVz_tF"
        | "_$sSO4hash4intoys6HasherVz_tF" => crate::entry_addr!(obuntu_ptr_hash_into),
        "_$sSS18_uncheckedFromUTF8ySSSRys5UInt8VGFZ" => crate::entry_addr!(obuntu_string_from_utf8),
        "_$sSS5countSivg" => crate::entry_addr!(obuntu_string_count),
        "_$sSS10lowercasedSSyF" => crate::entry_addr!(obuntu_string_lowercased),
        "_$sSS10uppercasedSSyF" => crate::entry_addr!(obuntu_string_uppercased),
        "_$sSS9repeating5countS2S_SitcfC" => crate::entry_addr!(obuntu_string_repeating),
        "_$sSS11utf8CStrings15ContiguousArrayVys4Int8VGvg" => crate::entry_addr!(obuntu_string_utf8_cstr),
        "_$sSKsSS7ElementRtzrlE6joined9separatorS2S_tF" => crate::entry_addr!(obuntu_collection_string_joined),
        "_$sSTsSy7ElementRpzrlE6joined9separatorS2S_tF" => crate::entry_addr!(obuntu_seq_string_joined),
        "_$sSS10describingSSx_tclufC" => crate::entry_addr!(obuntu_string_describing),
        "_$sSSySSxcs25LosslessStringConvertibleRzSTRzSJ7ElementSTRtzlufC" => {
            crate::entry_addr!(obuntu_string_from_char_seq)
        }
        "_$ss13_StringObjectV10sharedUTF8SRys5UInt8VGvg" => crate::entry_addr!(obuntu_string_shared_utf8),
        "_$sSS8UTF8ViewV13_foreignCountSiyF" => crate::entry_addr!(obuntu_string_utf8_count),
        "_$sSS8UTF8ViewV17_foreignSubscript8positions5UInt8VSS5IndexV_tF" => crate::entry_addr!(obuntu_string_utf8_sub),
        "_$sSS8UTF8ViewV13_foreignIndex_8offsetBySS0D0VAF_SitF" | "_$sSS9UTF16ViewV5index_8offsetBySS5IndexVAF_SitF" => {
            crate::entry_addr!(obuntu_string_utf8_offset)
        }
        // Array, ContiguousArray, Dictionary, Set storage methods
        "_$sSa22_allocateUninitializedySayxG_SpyxGtSiFZ"
        | "_$ss15ContiguousArrayV22_allocateUninitializedyAByxG_SpyxGtSiFZ" => crate::entry_addr!(obuntu_array_alloc_uninit),
        "_$ss15ContiguousArrayV12arrayLiteralAByxGxd_tcfC" => crate::entry_addr!(obuntu_contiguous_array_init_literal),
        "_$ss15ContiguousArrayVAByxGycfC" => crate::entry_addr!(obuntu_array_init_empty),
        "_$ss15ContiguousArrayV07_copyToaB0AByxGyF" => crate::entry_addr!(obuntu_contiguous_array_copy_self),
        "_$sSa28_allocateBufferUninitialized15minimumCapacitys06_ArrayB0VyxGSi_tFZ"
        | "_$ss15ContiguousArrayV28_allocateBufferUninitialized15minimumCapacitys01_abD0VyxGSi_tFZ" => {
            crate::entry_addr!(obuntu_array_alloc_buf_uninit)
        }
        "_$sSa13_adoptStorage_5countSayxG_SpyxGts016_ContiguousArrayB0CyxGn_SitFZ" => {
            crate::entry_addr!(obuntu_array_adopt_storage)
        }
        "_$sSa5countSivg" | "_$sSa8endIndexSivg" | "_$ss15ContiguousArrayV5countSivg" => crate::entry_addr!(obuntu_array_count),
        "_$sSa6appendyyxnF" | "_$ss15ContiguousArrayV6appendyyxnF" => crate::entry_addr!(obuntu_array_append),
        "_$sSayxSicig" | "_$ss15ContiguousArrayVyxSicig" => crate::entry_addr!(obuntu_array_subscript),
        "_$ss18_CocoaArrayWrapperV8endIndexSivg" => crate::entry_addr!(obuntu_cocoa_array_end),
        "_$ss12_ArrayBufferV19_getElementSlowPathyyXlSiFyXl_Ts5" => crate::entry_addr!(obuntu_array_get_slow),
        "_$ss22_ContiguousArrayBufferV19firstElementAddressSpyxGvg" => crate::entry_addr!(obuntu_cab_first_elem),
        "_$ss22_ContiguousArrayBufferV5countSivg" => crate::entry_addr!(obuntu_array_count),
        "_$ss22_ContiguousArrayBufferVyAByxGs02__aB11StorageBaseCcfC" => crate::entry_addr!(obuntu_cab_init_storage),
        "_$ss22_ContiguousArrayBufferV20_consumeAndCreateNew14bufferIsUnique15minimumCapacity13growForAppendAByxGSb_SiSbtFyXl_Ts5" => {
            crate::entry_addr!(obuntu_cab_consume_and_create_new_anyobj)
        }
        "_$sSa034_makeUniqueAndReserveCapacityIfNotB0yyFyXl_Ts5"
        | "_$ss15ContiguousArrayV034_makeUniqueAndReserveCapacityIfNotD0yyFyXl_Ts5" => {
            crate::entry_addr!(obuntu_array_make_unique_anyobj)
        }
        "_$sSa37_appendElementAssumeUniqueAndCapacity_03newB0ySi_xntFyXl_Ts5"
        | "_$ss15ContiguousArrayV37_appendElementAssumeUniqueAndCapacity_03newD0ySi_xntFyXl_Ts5" => {
            crate::entry_addr!(obuntu_array_append_assume_anyobj)
        }
        "_$ss15ContiguousArrayV15reserveCapacityyySiFyXl_Ts5"
        | "_$ss15ContiguousArrayV36_reserveCapacityAssumingUniqueBuffer8oldCountySi_tFyXl_Ts5" => {
            crate::entry_addr!(obuntu_array_reserve_anyobj)
        }
        "_$sSa16_createNewBuffer14bufferIsUnique15minimumCapacity13growForAppendySb_SiSbtFyXl_Ts5" => {
            crate::entry_addr!(obuntu_array_create_new_buf_anyobj)
        }
        "_$ss15ContiguousArrayV12_endMutationyyFyXl_Ts5" => crate::entry_addr!(obuntu_array_noop),
        "_$ss18_DictionaryStorageC8allocate8capacityAByxq_GSi_tFZ" => crate::entry_addr!(obuntu_dict_storage_alloc),
        "_$sSD15minimumCapacitySDyxq_GSi_tcfC" => crate::entry_addr!(obuntu_dict_init_min_cap),
        "_$ss18_DictionaryStorageC4copy8originalAByxq_Gs05__RawaB0C_tFZ" => crate::entry_addr!(obuntu_dict_storage_copy),
        "_$ss18_DictionaryStorageC6resize8original8capacity4moveAByxq_Gs05__RawaB0C_SiSbtFZ" => {
            crate::entry_addr!(obuntu_dict_storage_resize)
        }
        "_$ss11_SetStorageC8allocate8capacityAByxGSi_tFZ" => {
            crate::entry_addr!(obuntu_set_storage_alloc)
        }
        "_$sSh15minimumCapacityShyxGSi_tcfC" => {
            crate::entry_addr!(obuntu_set_init_min_cap)
        }
        "_$ss11_SetStorageC4copy8originalAByxGs05__RawaB0C_tFZ" => crate::entry_addr!(obuntu_set_storage_copy),
        "_$ss11_SetStorageC6resize8original8capacity4moveAByxGs05__RawaB0C_SiSbtFZ" => {
            crate::entry_addr!(obuntu_set_storage_resize)
        }
        "_$ss17_NativeDictionaryV12ensureUnique02isD08capacityS2b_SitF" => {
            crate::entry_addr!(obuntu_ndict_ensure_unique)
        }
        "_$ss17_NativeDictionaryV12mutatingFind_8isUniques10_HashTableV6BucketV6bucket_Sb5foundtx_SbtF" => {
            crate::entry_addr!(obuntu_ndict_mutating_find)
        }
        "_$ss17_NativeDictionaryV7_insert2at3key5valueys10_HashTableV6BucketV_xnq_ntF" => {
            crate::entry_addr!(obuntu_ndict_insert_at)
        }
        "_$ss17_NativeDictionaryV15uncheckedRemove2at8isUniquex3key_q_5valuets10_HashTableV6BucketV_SbtF" => {
            crate::entry_addr!(obuntu_ndict_unchecked_remove)
        }
        "_$ss17_NativeDictionaryV5_keysSpyxGvg" | "_$ss10_NativeSetV9_elementsSpyxGvg" => {
            crate::entry_addr!(obuntu_ndict_keys_ptr)
        }
        "_$ss17_NativeDictionaryV7_valuesSpyq_Gvg" => crate::entry_addr!(obuntu_ndict_vals_ptr),
        "_$ss17_NativeDictionaryV8capacityAByxq_GSi_tcfC" => crate::entry_addr!(obuntu_dict_init_min_cap),
        "_$ss17_NativeDictionaryVyAByxq_Gs05__RawB7StorageCncfC"
        | "_$sSD4keysSD4KeysVyxq__Gvg"
        | "_$sSD6valuesSD6ValuesVyxq__Gvg" => crate::entry_addr!(obuntu_dict_native_wrap),
        "_$ss17_NativeDictionaryV9removeAll8isUniqueySb_tF" => crate::entry_addr!(obuntu_ndict_remove_all),
        "_$ss10_NativeSetV9removeAll8isUniqueySb_tF" => crate::entry_addr!(obuntu_nset_remove_all),
        "_$ss10_NativeSetV16_unsafeInsertNew_2atyxn_s10_HashTableV6BucketVtF" => {
            crate::entry_addr!(obuntu_nset_unsafe_insert)
        }
        "_$ss10_NativeSetV8capacityAByxGSi_tcfC" => crate::entry_addr!(obuntu_nset_init_cap),
        "_$sSDyq_Sgxcig" => crate::entry_addr!(obuntu_dict_sub_get),
        "_$sSDyq_Sgxcis" => crate::entry_addr!(obuntu_dict_sub_set),
        "_$ss17__CocoaDictionaryV5countSivg" | "_$ss10__CocoaSetV5countSivg" => crate::entry_addr!(obuntu_cocoa_count),
        "_$ss17__CocoaDictionaryV6lookupyyXlSgyXlF" => crate::entry_addr!(obuntu_cocoa_dict_lookup),
        "_$ss10__CocoaSetV6member3foryXlSgyXl_tF" => crate::entry_addr!(obuntu_cocoa_set_member),
        "_$ss10__CocoaSetV8containsySbyXlF" => crate::entry_addr!(obuntu_cocoa_set_contains),
        "_$ss10__CocoaSetV7isEqual2toSbAB_tF" => crate::entry_addr!(obuntu_cocoa_is_equal),
        "_$sSa6remove2atxSi_tF" | "_$ss15ContiguousArrayV6remove2atxSi_tF" => crate::entry_addr!(obuntu_array_remove_at),
        "_$sSa15withUnsafeBytesyqd__qd__SWKXEKlF"
        | "_$ss15ContiguousArrayV15withUnsafeBytesyqd__qd__SWKXEKlF"
        | "_$sSa22withUnsafeMutableBytesyqd__qd__SwKXEKlF" => crate::entry_addr!(obuntu_array_with_unsafe_bytes),
        "_$ss10_HashTableV8nextHole9atOrAfterAB6BucketVAF_tF" => crate::entry_addr!(obuntu_hashtable_next_hole),
        "_$ss10_HashTableV12previousHole6beforeAB6BucketVAF_tF" => crate::entry_addr!(obuntu_hashtable_prev_hole),
        // Runtime/stdlib errors, availability, reflection & print
        "_$ss042_stdlib_isOSVersionAtLeastOrVariantVersiondE0yBi1_Bw_BwBwBwBwBwtF"
        | "_$ss26_stdlib_isOSVersionAtLeastyBi1_Bw_BwBwtF" => {
            crate::entry_addr!(obuntu_os_version_at_least)
        }
        "__swift_stdlib_strtod_clocale" => swift_stdlib_strtod_clocale as *const () as u64,
        "__swift_stdlib_strtof_clocale" => swift_stdlib_strtof_clocale as *const () as u64,
        "_$ss9_typeName_9qualifiedSSypXp_SbtF" => crate::entry_addr!(obuntu_type_name),
        "_$ss22_minimumMergeRunLengthyS2iF" => crate::entry_addr!(obuntu_min_merge_run),
        "_$ss17_assertionFailure__4file4line5flagss5NeverOs12StaticStringV_SSAHSus6UInt32VtF" => {
            crate::entry_addr!(obuntu_assertion_failure)
        }
        "_$ss53KEY_TYPE_OF_DICTIONARY_VIOLATES_HASHABLE_REQUIREMENTSys5NeverOypXpF" => {
            crate::entry_addr!(obuntu_dict_hashable_trap)
        }
        "_$ss018_bridgeAnyObjectToB0yypyXlSgF" => crate::entry_addr!(obuntu_bridge_anyobject_to_any),
        "_$ss17_bridgeCocoaArrayySayxGyXllF" => crate::entry_addr!(obuntu_bridge_cocoa_array),
        "_$ss5print_9separator10terminatoryypd_S2StF" => crate::entry_addr!(obuntu_swift_print),
        // ManagedBuffer & ManagedBufferPointer
        "_$ss13ManagedBufferCMn" => desc_managed_buffer(),
        "_$ss13ManagedBufferCMo" => &MANAGED_BUFFER_MO as *const std::sync::atomic::AtomicU64 as u64,
        "_$ss13ManagedBufferCMa" => ma_managed_buffer as usize as u64,
        "_$ss13ManagedBufferCfd" => crate::entry_addr!(obuntu_mb_deinit),
        "_$ss13ManagedBufferC13headerAddressSpyxGvg" => crate::entry_addr!(obuntu_mb_header_address),
        "_$ss13ManagedBufferC19firstElementAddressSpyq_Gvg" => crate::entry_addr!(obuntu_mb_first_elem_address),
        "_$ss13ManagedBufferC8capacitySivg" => crate::entry_addr!(obuntu_mb_capacity),
        "_$ss13ManagedBufferC6create15minimumCapacity16makingHeaderWithAByxq_GSi_xAFKXEtKFZ" => {
            crate::entry_addr!(obuntu_mb_create)
        }
        "_$ss20ManagedBufferPointerVMn" => desc_managed_buffer_pointer(),
        "_$ss20ManagedBufferPointerVMa" => ma_managed_buffer_pointer as usize as u64,
        "_$ss20ManagedBufferPointerV06unsafeB6ObjectAByxq_GyXl_tcfC" => crate::entry_addr!(obuntu_mbp_init_unsafe),
        "_$ss20ManagedBufferPointerV07_headerC0SpyxGvg" => crate::entry_addr!(obuntu_mbp_header_ptr),
        "_$ss20ManagedBufferPointerV08_elementC0Spyq_Gvg" => crate::entry_addr!(obuntu_mbp_elem_ptr),
        "_$ss20ManagedBufferPointerV17isUniqueReferenceSbyF" => crate::entry_addr!(obuntu_mbp_is_unique),
        // Swift.Duration, Swift.Clock, Swift.ContinuousClock, Swift.SuspendingClock
        "_$ss5ClockMp" => proto_clock(),
        "_$ss5ClockTL" => desc::protocol_requirements_base(proto_clock()),
        "_$ss15InstantProtocolMp" => proto_instant_protocol(),
        "_$ss15InstantProtocolTL" => desc::protocol_requirements_base(proto_instant_protocol()),
        "_$ss16DurationProtocolMp" => proto_duration_protocol(),
        "_$ss16DurationProtocolTL" => desc::protocol_requirements_base(proto_duration_protocol()),
        "_$ss18AdditiveArithmeticMp" => proto_additive_arithmetic(),
        "_$ss18AdditiveArithmeticTL" => desc::protocol_requirements_base(proto_additive_arithmetic()),
        "_$ss8DurationVMn" => t_duration().0,
        "_$ss8DurationVN" => t_duration().1,
        "_$ss8DurationVMa" => ma_duration as *const () as u64,
        "_$ss8DurationV4zeroABvgZ" => crate::entry_addr!(obuntu_dur_zero),
        "_$ss8DurationV16secondsComponent011attosecondsC0ABs5Int64V_AFtcfC" => crate::entry_addr!(obuntu_dur_init_comp),
        "_$ss8DurationV10componentss5Int64V7seconds_AE11attosecondstvg" => crate::entry_addr!(obuntu_dur_components),
        "_$ss8DurationV7secondsyABSdFZ" => crate::entry_addr!(obuntu_dur_secs_f64),
        "_$ss8DurationV12millisecondsyABSdFZ" => crate::entry_addr!(obuntu_dur_ms_f64),
        "_$ss8DurationV12microsecondsyABSdFZ" => crate::entry_addr!(obuntu_dur_us_f64),
        "_$ss8DurationV11nanosecondsyABSdFZ" => crate::entry_addr!(obuntu_dur_ns_f64),
        "_$ss8DurationV7secondsyABxSzRzlFZ" => crate::entry_addr!(obuntu_dur_secs_int),
        "_$ss8DurationV12millisecondsyABxSzRzlFZ" => crate::entry_addr!(obuntu_dur_ms_int),
        "_$ss8DurationV12microsecondsyABxSzRzlFZ" => crate::entry_addr!(obuntu_dur_us_int),
        "_$ss8DurationV11nanosecondsyABxSzRzlFZ" => crate::entry_addr!(obuntu_dur_ns_int),
        "_$ss8DurationV1loiySbAB_ABtFZ" => crate::entry_addr!(obuntu_dur_lt),
        "_$ss8DurationV2eeoiySbAB_ABtFZ" => crate::entry_addr!(obuntu_dur_eq),
        "_$ss8DurationV1poiyA2B_ABtFZ" => crate::entry_addr!(obuntu_dur_add),
        "_$ss8DurationV1soiyA2B_ABtFZ" => crate::entry_addr!(obuntu_dur_sub),
        "_$ss8DurationV2peoiyyABz_ABtFZ" => crate::entry_addr!(obuntu_dur_add_eq),
        "_$ss8DurationV2seoiyyABz_ABtFZ" => crate::entry_addr!(obuntu_dur_sub_eq),
        "_$ss8DurationV1moiyA2B_SdtFZ" => crate::entry_addr!(obuntu_dur_mul_f64),
        "_$ss8DurationV1moiyA2B_xtSzRzlFZ" => crate::entry_addr!(obuntu_dur_mul_int),
        "_$ss8DurationV1doiySdAB_ABtFZ" => crate::entry_addr!(obuntu_dur_div),
        "_$ss8DurationV1doiyA2B_SdtFZ" => crate::entry_addr!(obuntu_dur_div_f64),
        "_$ss8DurationV1doiyA2B_xtSzRzlFZ" => crate::entry_addr!(obuntu_dur_div_int),
        "_$ss8DurationV4hash4intoys6HasherVz_tF" => crate::entry_addr!(obuntu_dur_hash_into),
        "_$ss8DurationV11descriptionSSvg" => crate::entry_addr!(obuntu_dur_desc),
        "_$ss8DurationVSQsWP" => duration_eq_wt(),
        "_$ss8DurationVSQsMc" => rd64(duration_eq_wt()),
        "_$ss8DurationVSLsWP" => duration_comparable_wt(),
        "_$ss8DurationVSLsMc" => rd64(duration_comparable_wt()),
        "_$ss8DurationVSHsWP" => duration_hashable_wt(),
        "_$ss8DurationVSHsMc" => rd64(duration_hashable_wt()),
        "_$ss8DurationVs18AdditiveArithmeticsWP" => duration_additive_wt(),
        "_$ss8DurationVs18AdditiveArithmeticsMc" => rd64(duration_additive_wt()),
        "_$ss8DurationVs0A8ProtocolsWP" => duration_protocol_wt(),
        "_$ss8DurationVs0A8ProtocolsMc" => rd64(duration_protocol_wt()),
        "_$ss8DurationVs23CustomStringConvertiblesWP" => duration_custom_string_wt(),
        "_$ss8DurationVs23CustomStringConvertiblesMc" => rd64(duration_custom_string_wt()),
        "_$ss8DurationVSesWP" => super::protocols::plain_table(md_duration(), "Decodable"),
        "_$ss8DurationVSEsWP" => super::protocols::plain_table(md_duration(), "Encodable"),
        // Swift.ContinuousClock & ContinuousClock.Instant
        "_$ss15ContinuousClockVMn" => t_continuous_clock().0,
        "_$ss15ContinuousClockVN" => t_continuous_clock().1,
        "_$ss15ContinuousClockVMa" => ma_continuous_clock as *const () as u64,
        "_$ss15ContinuousClockVABycfC"
        | "_$ss5ClockPss010ContinuousA0VRszrlE10continuousADvgZ" => {
            crate::entry_addr!(obuntu_clock_init_empty)
        }
        "_$ss15ContinuousClockV3nowAB7InstantVvg"
        | "_$ss15ContinuousClockV3nowAB7InstantVvgZ"
        | "_$ss15ContinuousClockV7InstantV3nowADvgZ" => {
            crate::entry_addr!(obuntu_continuous_clock_now)
        }
        "_$ss15ContinuousClockV17minimumResolutions8DurationVvg" => {
            crate::entry_addr!(obuntu_continuous_clock_min_res)
        }
        "_$ss15ContinuousClockVs0B0sWP" => continuous_clock_wt(),
        "_$ss15ContinuousClockVs0B0sMc" => rd64(continuous_clock_wt()),
        "_$ss15ContinuousClockV7InstantVMn" => t_continuous_clock_instant().0,
        "_$ss15ContinuousClockV7InstantVN" => t_continuous_clock_instant().1,
        "_$ss15ContinuousClockV7InstantVMa" => ma_continuous_clock_instant as *const () as u64,
        "_$ss15ContinuousClockV7InstantV8advanced2byADs8DurationV_tF" => {
            crate::entry_addr!(obuntu_clock_instant_advanced)
        }
        "_$ss15ContinuousClockV7InstantV8duration2tos8DurationVAD_tF" => {
            crate::entry_addr!(obuntu_clock_instant_duration_to)
        }
        "_$ss15ContinuousClockV7InstantV1loiySbAD_ADtFZ" => crate::entry_addr!(obuntu_i128_wt_lt),
        "_$ss15ContinuousClockV7InstantV2eeoiySbAD_ADtFZ" => crate::entry_addr!(obuntu_i128_wt_eq),
        "_$ss15ContinuousClockV7InstantV4hash4intoys6HasherVz_tF" => crate::entry_addr!(obuntu_i128_wt_hash_into),
        "_$ss15ContinuousClockV7InstantVSQsWP" => continuous_instant_eq_wt(),
        "_$ss15ContinuousClockV7InstantVSQsMc" => rd64(continuous_instant_eq_wt()),
        "_$ss15ContinuousClockV7InstantVSLsWP" => continuous_instant_comparable_wt(),
        "_$ss15ContinuousClockV7InstantVSLsMc" => rd64(continuous_instant_comparable_wt()),
        "_$ss15ContinuousClockV7InstantVSHsWP" => continuous_instant_hashable_wt(),
        "_$ss15ContinuousClockV7InstantVSHsMc" => rd64(continuous_instant_hashable_wt()),
        "_$ss15ContinuousClockV7InstantVs0C8ProtocolsWP" => continuous_instant_protocol_wt(),
        "_$ss15ContinuousClockV7InstantVs0C8ProtocolsMc" => rd64(continuous_instant_protocol_wt()),
        // Swift.SuspendingClock & SuspendingClock.Instant
        "_$ss15SuspendingClockVMn" => t_suspending_clock().0,
        "_$ss15SuspendingClockVN" => t_suspending_clock().1,
        "_$ss15SuspendingClockVMa" => ma_suspending_clock as *const () as u64,
        "_$ss15SuspendingClockVABycfC"
        | "_$ss5ClockPss010SuspendingA0VRszrlE10suspendingADvgZ" => {
            crate::entry_addr!(obuntu_clock_init_empty)
        }
        "_$ss15SuspendingClockV3nowAB7InstantVvg"
        | "_$ss15SuspendingClockV3nowAB7InstantVvgZ"
        | "_$ss15SuspendingClockV7InstantV3nowADvgZ" => {
            crate::entry_addr!(obuntu_suspending_clock_now)
        }
        "_$ss15SuspendingClockV17minimumResolutions8DurationVvg" => {
            crate::entry_addr!(obuntu_suspending_clock_min_res)
        }
        "_$ss15SuspendingClockVs0B0sWP" => suspending_clock_wt(),
        "_$ss15SuspendingClockVs0B0sMc" => rd64(suspending_clock_wt()),
        "_$ss15SuspendingClockV7InstantVMn" => t_suspending_clock_instant().0,
        "_$ss15SuspendingClockV7InstantVN" => t_suspending_clock_instant().1,
        "_$ss15SuspendingClockV7InstantVMa" => ma_suspending_clock_instant as *const () as u64,
        "_$ss15SuspendingClockV7InstantV8advanced2byADs8DurationV_tF" => {
            crate::entry_addr!(obuntu_clock_instant_advanced)
        }
        "_$ss15SuspendingClockV7InstantV8duration2tos8DurationVAD_tF" => {
            crate::entry_addr!(obuntu_clock_instant_duration_to)
        }
        "_$ss15SuspendingClockV7InstantV1loiySbAD_ADtFZ" => crate::entry_addr!(obuntu_i128_wt_lt),
        "_$ss15SuspendingClockV7InstantV2eeoiySbAD_ADtFZ" => crate::entry_addr!(obuntu_i128_wt_eq),
        "_$ss15SuspendingClockV7InstantV4hash4intoys6HasherVz_tF" => crate::entry_addr!(obuntu_i128_wt_hash_into),
        "_$ss15SuspendingClockV7InstantVSQsWP" => suspending_instant_eq_wt(),
        "_$ss15SuspendingClockV7InstantVSQsMc" => rd64(suspending_instant_eq_wt()),
        "_$ss15SuspendingClockV7InstantVSLsWP" => suspending_instant_comparable_wt(),
        "_$ss15SuspendingClockV7InstantVSLsMc" => rd64(suspending_instant_comparable_wt()),
        "_$ss15SuspendingClockV7InstantVSHsWP" => suspending_instant_hashable_wt(),
        "_$ss15SuspendingClockV7InstantVSHsMc" => rd64(suspending_instant_hashable_wt()),
        "_$ss15SuspendingClockV7InstantVs0C8ProtocolsWP" => suspending_instant_protocol_wt(),
        "_$ss15SuspendingClockV7InstantVs0C8ProtocolsMc" => rd64(suspending_instant_protocol_wt()),
        _ => return None,
    };
    Some(hit)
}

#[cfg(test)]
mod hashed_abi_tests {
    use super::*;

    fn frame() -> abi::Frame {
        unsafe { std::mem::zeroed() }
    }

    fn s(v: &str) -> [u64; 2] {
        let (a, b) = rust_to_string(v);
        [a, b]
    }

    fn get(slot: u64, k_ty: u64, v_ty: u64, key: &str) -> Option<i64> {
        let mut f = frame();
        let key = s(key);
        let mut out = [0u64; 2];
        f.indirect = out.as_mut_ptr() as u64;
        f.gpr = [key.as_ptr() as u64, rd64(slot), k_ty, v_ty, hashable_wt_of(k_ty), 0];
        body_dict_sub_get(&mut f);
        if metadata::vwt_get_tag_sp(v_ty, out.as_ptr() as u64, 1) == 0 { Some(out[0] as i64) } else { None }
    }

    fn count(slot: u64) -> u64 {
        let mut f = frame();
        f.gpr[0] = rd64(slot);
        body_dict_count(&mut f);
        f.ret[0]
    }

    #[test]
    fn dictionary_mutations_use_lvalue_metadata_and_keep_probe_chains() {
        super::super::ensure();
        let (k_ty, v_ty) = (md_string(), md_int());
        let dict_md = md_dictionary(k_ty, v_ty);
        assert_ne!(rd64(generic::generic_args_ptr(dict_md) + 16), 0, "Dictionary metadata carries Key: Hashable");
        let mut slot = empty_dict_singleton();
        let sp = &mut slot as *mut u64 as u64;
        // updateValue(_:forKey:)  x8 &old, x0 &value, x1 &key, x2 Dictionary<String, Int>, x20 &self
        for i in 0..200i64 {
            let key = s(&format!("k{i}"));
            let mut val = [i as u64];
            let mut out = [0u64; 2];
            let mut f = frame();
            f.indirect = out.as_mut_ptr() as u64;
            f.gpr[0] = val.as_mut_ptr() as u64;
            f.gpr[1] = key.as_ptr() as u64;
            f.gpr[2] = dict_md;
            f.self_ = sp;
            body_dict_update_value(&mut f);
            assert_ne!(metadata::vwt_get_tag_sp(v_ty, out.as_ptr() as u64, 1), 0, "new key -> nil");
        }
        assert_eq!(count(sp), 200);
        assert_eq!(get(sp, k_ty, v_ty, "k123"), Some(123));
        // Copy-on-write: a second reference must not observe later mutations.
        let shared = heap::swift_retain(slot);
        // removeValue(forKey:) for every even key  x8 &old, x0 &key, x1 Dictionary<String, Int>
        for i in (0..200i64).step_by(2) {
            let key = s(&format!("k{i}"));
            let mut out = [0u64; 2];
            let mut f = frame();
            f.indirect = out.as_mut_ptr() as u64;
            f.gpr[0] = key.as_ptr() as u64;
            f.gpr[1] = dict_md;
            f.self_ = sp;
            body_dict_remove_value(&mut f);
            assert_eq!(out[0] as i64, i);
        }
        assert_eq!(count(sp), 100);
        let mut shared_slot = shared;
        let ssp = &mut shared_slot as *mut u64 as u64;
        assert_eq!(count(ssp), 200, "the shared copy is untouched");
        for i in 0..200i64 {
            let want = if i % 2 == 0 { None } else { Some(i) };
            assert_eq!(get(sp, k_ty, v_ty, &format!("k{i}")), want, "k{i} after backward-shift deletes");
            assert_eq!(get(ssp, k_ty, v_ty, &format!("k{i}")), Some(i));
        }
        // subscript setter: x0 &Optional<Int>, x1 &key, x2 Dictionary<String, Int>
        let key = s("k1");
        let mut none = [0u64, 1u64];
        let mut f = frame();
        f.gpr = [none.as_mut_ptr() as u64, key.as_ptr() as u64, dict_md, 0, 0, 0];
        f.self_ = sp;
        body_dict_sub_set(&mut f);
        assert_eq!(get(sp, k_ty, v_ty, "k1"), None);
        assert_eq!(count(sp), 99);
        heap::swift_release(shared_slot);
        heap::swift_release(slot);
    }

    #[test]
    fn native_dictionary_find_insert_remove_abi() {
        super::super::ensure();
        let (k_ty, v_ty) = (md_string(), md_int());
        let nd_md = ma_native_dictionary(0, k_ty, v_ty, 0).value;
        assert_eq!(rd64(nd_md + 8), desc_native_dictionary());
        let mut slot = empty_dict_singleton();
        let sp = &mut slot as *mut u64 as u64;
        for i in 0..50i64 {
            let key = s(&format!("n{i}"));
            // mutatingFind(_:isUnique:)  x0 &key, x1 isUnique, x2 _NativeDictionary<String, Int>
            let mut f = frame();
            f.gpr = [key.as_ptr() as u64, 1, nd_md, 0, 0, 0];
            f.self_ = sp;
            body_ndict_mutating_find(&mut f);
            let (bucket, found) = (f.ret[0], f.ret[1]);
            assert_eq!(found, 0);
            // _insert(at:key:value:)  x0 bucket, x1 &key, x2 &value, x3 self, x4 K, x5 V, x6 wt
            let mut key_owned = s(&format!("n{i}"));
            let mut val = [i as u64 * 10];
            let wt = [hashable_wt_of(k_ty)];
            let mut f = frame();
            f.gpr = [bucket, key_owned.as_mut_ptr() as u64, val.as_mut_ptr() as u64, rd64(sp), k_ty, v_ty];
            f.stack = wt.as_ptr() as u64;
            body_ndict_insert_at(&mut f);
        }
        assert_eq!(count(sp), 50);
        assert_eq!(get(sp, k_ty, v_ty, "n7"), Some(70));
        // uncheckedRemove(at:isUnique:)  x0 &key out, x1 &value out, x2 bucket, x3 isUnique, x4 metadata
        let key = s("n7");
        let mut f = frame();
        f.gpr = [key.as_ptr() as u64, 1, nd_md, 0, 0, 0];
        f.self_ = sp;
        body_ndict_mutating_find(&mut f);
        assert_eq!(f.ret[1], 1);
        let bucket = f.ret[0];
        let mut ok = [0u64; 2];
        let mut ov = [0u64; 1];
        let mut f = frame();
        f.gpr = [ok.as_mut_ptr() as u64, ov.as_mut_ptr() as u64, bucket, 1, nd_md, 0];
        f.self_ = sp;
        body_ndict_unchecked_remove(&mut f);
        assert_eq!(ov[0], 70);
        assert_eq!(string_to_rust(ok[0], ok[1]), "n7");
        assert_eq!(count(sp), 49);
        for i in 0..50i64 {
            assert_eq!(get(sp, k_ty, v_ty, &format!("n{i}")), if i == 7 { None } else { Some(i * 10) });
        }
        heap::swift_release(slot);
    }

    #[test]
    fn set_insert_contains_remove_abi() {
        super::super::ensure();
        let e_ty = md_string();
        let set_md = md_set(e_ty);
        let mut slot = empty_set_singleton();
        let sp = &mut slot as *mut u64 as u64;
        for i in 0..40 {
            // insert(_:)  x0 &memberAfterInsert, x1 &newMember, x2 Set<String>, x20 &self
            let mut nm = s(&format!("e{}", i % 30));
            let mut out = [0u64; 2];
            let mut f = frame();
            f.gpr = [out.as_mut_ptr() as u64, nm.as_mut_ptr() as u64, set_md, 0, 0, 0];
            f.self_ = sp;
            body_set_insert(&mut f);
            assert_eq!(f.ret[0], u64::from(i < 30));
            assert_eq!(string_to_rust(out[0], out[1]), format!("e{}", i % 30));
        }
        assert_eq!(count(sp), 30);
        let contains = |v: &str| {
            let k = s(v);
            let mut f = frame();
            f.gpr = [k.as_ptr() as u64, rd64(sp), e_ty, hashable_wt_of(e_ty), 0, 0];
            body_set_contains(&mut f);
            f.ret[0] == 1
        };
        assert!(contains("e29") && !contains("e30"));
        // remove(_:)  x8 &result, x0 &member, x1 Set<String>
        for i in (0..30).step_by(3) {
            let k = s(&format!("e{i}"));
            let mut out = [0u64; 2];
            let mut f = frame();
            f.indirect = out.as_mut_ptr() as u64;
            f.gpr = [k.as_ptr() as u64, set_md, 0, 0, 0, 0];
            f.self_ = sp;
            body_set_remove(&mut f);
            assert_eq!(string_to_rust(out[0], out[1]), format!("e{i}"));
        }
        assert_eq!(count(sp), 20);
        for i in 0..30 {
            assert_eq!(contains(&format!("e{i}")), i % 3 != 0);
        }
        heap::swift_release(slot);
    }

    #[test]
    fn array_append_and_remove_unwrap_array_metadata() {
        super::super::ensure();
        // Thick 16-byte function type (fn, ctx) — matches Swift's inout ABI where Array.append
        // and Array.remove(at:) receive Array<Element> metadata in arg(1).
        let fn_md = metadata::swift_getFunctionTypeMetadata0(metadata::FN_ESCAPING, metadata::tuple_metadata(&[], 0));
        assert_eq!(metadata::stride_of(fn_md), 16);
        let arr_md = md_array(fn_md);
        let mut slot = empty_array_storage();
        let sp = &mut slot as *mut u64 as u64;

        let pair1: [u64; 2] = [0x1111_0004, 0];
        let pair2: [u64; 2] = [0x2222_0008, 0];
        for pair in [pair1, pair2] {
            let mut f = frame();
            f.gpr = [pair.as_ptr() as u64, arr_md, 0, 0, 0, 0];
            f.self_ = sp;
            body_array_append(&mut f);
        }
        assert_eq!(array_count_of(slot), 2);
        let mut out = [0u64; 2];
        let mut f = frame();
        f.indirect = out.as_mut_ptr() as u64;
        f.gpr = [0, slot, fn_md, 0, 0, 0];
        body_array_subscript(&mut f);
        assert_eq!(out, pair1);

        let mut removed = [0u64; 2];
        let mut f = frame();
        f.indirect = removed.as_mut_ptr() as u64;
        f.gpr = [0, arr_md, 0, 0, 0, 0];
        f.self_ = sp;
        body_array_remove_at(&mut f);
        assert_eq!(removed, pair1);
        assert_eq!(array_count_of(slot), 1);

        let mut out2 = [0u64; 2];
        let mut f = frame();
        f.indirect = out2.as_mut_ptr() as u64;
        f.gpr = [0, slot, fn_md, 0, 0, 0];
        body_array_subscript(&mut f);
        assert_eq!(out2, pair2);
        heap::swift_bridgeObjectRelease(slot);
    }

    #[test]
    fn small_dict_storage_bitmap_sets_trailing_sentinel_bits() {
        super::super::ensure();
        let k_ty = md_int();
        let v_ty = md_int();
        // scale=3 -> 8 buckets: bits 8..63 must be 1 so inlined Swift _HashTable wraps around.
        let mut slot = alloc_dict_storage_with_scale(k_ty, v_ty, 3, 0, 0x1234, false);
        assert_eq!(rd64(slot + 64), !0u64 << 8);
        // Set bucket 7 occupied and call removeAll(isUnique: true) -> trailing sentinel bits preserved.
        bucket_set(slot, 7, true);
        assert_eq!(rd64(slot + 64), (!0u64 << 8) | (1u64 << 7));
        let sp = &mut slot as *mut u64 as u64;
        hashed_remove_all(sp, true, false);
        assert_eq!(rd64(slot + 64), !0u64 << 8);
        heap::swift_release(slot);
    }

    #[test]
    fn duration_and_clocks_darwin_abi_and_conformances() {
        super::super::ensure();
        // 10 seconds in Swift.Duration's @frozen 128-bit signed attoseconds layout:
        // _low = 0x8ac7_2304_89e8_0000, _high = 0
        let mut f = frame();
        f.xmm[0] = 10.0f64.to_bits();
        body_dur_secs_f64(&mut f);
        assert_eq!(f.ret[0], 0x8ac7_2304_89e8_0000u64);
        assert_eq!(f.ret[1], 0);

        // Duration.components -> (10, 0)
        let (lo10, hi10) = (f.ret[0], f.ret[1]);
        let mut f = frame();
        f.gpr[0] = lo10;
        f.gpr[1] = hi10;
        body_dur_components(&mut f);
        assert_eq!(f.ret[0] as i64, 10);
        assert_eq!(f.ret[1] as i64, 0);

        // ContinuousClock.now -> Instant.advanced(by: 10s) -> duration(to:) == 10s
        let mut t0 = [0u64; 2];
        let mut t1 = [0u64; 2];
        let mut f = frame();
        f.indirect = t0.as_mut_ptr() as u64;
        body_continuous_clock_now(&mut f);
        assert_ne!(t0, [0, 0]);

        let mut f = frame();
        f.indirect = t1.as_mut_ptr() as u64;
        f.self_ = t0.as_ptr() as u64;
        f.gpr[0] = lo10;
        f.gpr[1] = hi10;
        body_clock_instant_advanced(&mut f);

        let mut f = frame();
        f.gpr[0] = t0.as_ptr() as u64;
        f.gpr[1] = t1.as_ptr() as u64;
        body_i128_wt_lt(&mut f);
        assert_eq!(f.ret[0], 1);

        let mut f = frame();
        f.self_ = t0.as_ptr() as u64;
        f.gpr[0] = t1.as_ptr() as u64;
        body_clock_instant_duration_to(&mut f);
        assert_eq!((f.ret[0], f.ret[1]), (lo10, hi10));

        // Clock associated types & protocol conformances
        let clk_wt = continuous_clock_wt();
        let req_base = desc::protocol_requirements_base(proto_clock());
        let inst_req = super::super::protocols::requirement("_$s7Instants5ClockPTl").unwrap();
        let dur_req = super::super::protocols::requirement("_$s8Durations5ClockPTl").unwrap();
        let inst_md = conformance::swift_getAssociatedTypeWitness(0, clk_wt, md_continuous_clock(), req_base, inst_req).value;
        let dur_md = conformance::swift_getAssociatedTypeWitness(0, clk_wt, md_continuous_clock(), req_base, dur_req).value;
        assert_eq!(inst_md, t_continuous_clock_instant().1);
        assert_eq!(dur_md, md_duration());
    }

    #[test]
    fn array_sequence_conformance_and_indexing_iterator() {
        super::super::ensure();
        let arr_md = md_array(md_int());
        let seq_wt = conformance::swift_getWitnessTable(cd_array_seq(), arr_md, 0);
        let req_base = desc::protocol_requirements_base(proto_sequence());
        let elem_req = super::super::protocols::requirement("_$s7ElementSTTl").unwrap();
        let iter_req = super::super::protocols::requirement("_$s8IteratorSTTl").unwrap();
        assert_eq!(conformance::swift_getAssociatedTypeWitness(0, seq_wt, arr_md, req_base, elem_req).value, md_int());
        let iter_md = conformance::swift_getAssociatedTypeWitness(0, seq_wt, arr_md, req_base, iter_req).value;
        assert_ne!(iter_md, 0);

        let (storage, elems) = alloc_array_storage(md_int(), 2, 2);
        wr64(elems, 42);
        wr64(elems + 8, 99);
        let arr_slot = storage;
        let mut iter_buf = [0u64; 2];
        let mut f = frame();
        f.self_ = &arr_slot as *const u64 as u64;
        f.indirect = iter_buf.as_mut_ptr() as u64;
        body_array_make_iter(&mut f);

        let mut opt = [0u64; 2];
        let mut f = frame();
        f.self_ = iter_buf.as_mut_ptr() as u64;
        f.indirect = opt.as_mut_ptr() as u64;
        f.gpr[0] = iter_md;
        body_indexing_iter_next(&mut f);
        assert_eq!(metadata::vwt_get_tag_sp(md_int(), opt.as_ptr() as u64, 1), 0);
        assert_eq!(opt[0], 42);

        let mut f = frame();
        f.self_ = iter_buf.as_mut_ptr() as u64;
        f.indirect = opt.as_mut_ptr() as u64;
        f.gpr[0] = iter_md;
        body_indexing_iter_next(&mut f);
        assert_eq!(metadata::vwt_get_tag_sp(md_int(), opt.as_ptr() as u64, 1), 0);
        assert_eq!(opt[0], 99);

        let mut f = frame();
        f.self_ = iter_buf.as_mut_ptr() as u64;
        f.indirect = opt.as_mut_ptr() as u64;
        f.gpr[0] = iter_md;
        body_indexing_iter_next(&mut f);
        assert_eq!(metadata::vwt_get_tag_sp(md_int(), opt.as_ptr() as u64, 1), 1);

        heap::swift_bridgeObjectRelease(iter_buf[0]);
        heap::swift_bridgeObjectRelease(storage);
    }

    #[test]
    fn set_init_minimum_capacity_ignores_self_register() {
        ensure();
        let mut sc = abi::SwiftCall {
            func: resolve("_$sSh15minimumCapacityShyxGSi_tcfC").unwrap(),
            // Tagged non-canonical pointer in self_ (x20/r13) as happens on arm64 callers
            self_: 0xf000_0000_0000_002a,
            gpr: [4, md_int(), 0, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut sc);
        assert_ne!(sc.ret[0], 0);
        assert_ne!(sc.ret[0], empty_set_singleton());
        heap::swift_release(sc.ret[0]);
    }

    #[test]
    fn result_multi_payload_metadata_and_vwt() {
        ensure();
        let res_md = ma_result(0, md_int(), md_int(), 0).value;
        assert_ne!(res_md, 0);
        // 8-byte payload + 1-byte tag = 9 bytes, stride 16
        assert_eq!(metadata::size_of(res_md), 9);
        assert_eq!(metadata::stride_of(res_md), 16);

        let mut src = [0u8; 16];
        let mut dst = [0u8; 16];
        wr64(src.as_mut_ptr() as u64, 0x1234_5678);
        generic::swift_storeEnumTagMultiPayload(src.as_mut_ptr() as u64, res_md, 0);
        assert_eq!(metadata::vwt_get_enum_tag(res_md, src.as_ptr() as u64), 0);

        metadata::vwt_init_with_copy(res_md, dst.as_mut_ptr() as u64, src.as_ptr() as u64);
        assert_eq!(metadata::vwt_get_enum_tag(res_md, dst.as_ptr() as u64), 0);
        assert_eq!(rd64(dst.as_ptr() as u64), 0x1234_5678);

        // Failure case (tag 1)
        let mut err_buf = [0u8; 16];
        wr64(err_buf.as_mut_ptr() as u64, 0xbad0_cafe);
        generic::swift_storeEnumTagMultiPayload(err_buf.as_mut_ptr() as u64, res_md, 1);
        metadata::vwt_assign_with_take(res_md, dst.as_mut_ptr() as u64, err_buf.as_mut_ptr() as u64);
        assert_eq!(metadata::vwt_get_enum_tag(res_md, dst.as_ptr() as u64), 1);
        assert_eq!(rd64(dst.as_ptr() as u64), 0xbad0_cafe);

        // Optional<Result<Int, Int>> single-payload extra inhabitant round-trip
        let opt_res_md = md_optional(res_md);
        let mut opt_buf = [0u8; 16];
        metadata::vwt_store_tag_sp(res_md, opt_buf.as_mut_ptr() as u64, 1, 1);
        assert_eq!(metadata::vwt_get_tag_sp(res_md, opt_buf.as_ptr() as u64, 1), 1);
        assert_ne!(opt_res_md, 0);
    }

    #[test]
    fn array_anyobj_create_new_buffer_respects_min_capacity() {
        ensure();
        let md = metadata::test_class_metadata();
        let obj1 = heap::swift_allocObject(md, 16, 7);
        let obj2 = heap::swift_allocObject(md, 16, 7);
        let (st, elems) = alloc_array_storage(metadata::any_object_metadata(), 2, 2);
        wr64(elems, obj1);
        wr64(elems + 8, obj2);

        let mut arr_slot = st;
        let mut sc = abi::SwiftCall {
            func: resolve("_$sSa16_createNewBuffer14bufferIsUnique15minimumCapacity13growForAppendySb_SiSbtFyXl_Ts5").unwrap(),
            self_: &mut arr_slot as *mut u64 as u64,
            // arg0 = bufferIsUnique (false=0), arg1 = minimumCapacity (12), arg2 = growForAppend (true=1)
            gpr: [0, 12, 1, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut sc);
        assert_ne!(arr_slot, st);
        let new_p = heap::bridge_pointer(arr_slot);
        assert_eq!(rd64(new_p + 16), 2); // count preserved
        let new_cap = (rd64(new_p + 24) >> 1) as usize;
        assert!(new_cap >= 12, "expected capacity >= 12, got {new_cap}");
        assert_eq!(rd64(new_p + 32), obj1);
        assert_eq!(rd64(new_p + 40), obj2);
        heap::swift_bridgeObjectRelease(arr_slot);
    }

    #[test]
    fn large_string_heap_abi_and_unaligned_immortal_literal() {
        ensure();
        // Heap String (>15 bytes) must have bit 63 clear so swift_bridgeObjectRetain/Release refcount it.
        let text = "chatgpt_long_heap_string_over_fifteen_bytes";
        let (w0, w1) = rust_to_string(text);
        assert_eq!(w1 & STR_IMMORTAL_BIT, 0, "native heap _StringStorage must not set immortal bit 63");
        assert_eq!(string_to_rust(w0, w1), text);

        // Retaining via swift_bridgeObjectRetain and releasing once via string_release must keep storage alive.
        heap::swift_bridgeObjectRetain(w1);
        string_release(w0, w1);
        assert_eq!(string_to_rust(w0, w1), text);
        heap::swift_bridgeObjectRelease(w1);

        // Immortal static UTF-8 literal at an unaligned address (addr % 8 != 0) must decode without truncation.
        let mut backing = [0u8; 96];
        let literal = b"unaligned_immortal_swift_literal_bytes";
        let start = 35usize; // 35 % 8 == 3 (unaligned!)
        backing[start..start + literal.len()].copy_from_slice(literal);
        let utf8_ptr = unsafe { backing.as_ptr().add(start) as u64 };
        let imm_w0 = (literal.len() as u64) | (1u64 << 63) | (1u64 << 62) | (1u64 << 60);
        let imm_w1 = (utf8_ptr - 32) | STR_IMMORTAL_BIT;
        assert_eq!(string_to_rust(imm_w0, imm_w1), "unaligned_immortal_swift_literal_bytes");

        // Bridged NSDictionary -> Swift Dictionary<String, Int> must hash keys with storage seed matching String.hash(into:).
        let k1 = crate::frameworks::corefoundation::cf::bridge::str_new("chatgpt_bridged_long_dict_key_one", false);
        let v1 = crate::frameworks::corefoundation::cf::bridge::num_i64(777);
        let ns_dict = unsafe {
            crate::frameworks::objc::msg_send(
                crate::frameworks::objc::class_by_name("NSDictionary"),
                "dictionaryWithObject:forKey:",
                &[v1 as u64, k1 as u64],
            )
        };
        let storage = super::super::overlays::bridge_nsdict_to_dict(ns_dict, md_string(), md_int());
        assert_ne!(storage, 0);
        let (kw0, kw1) = rust_to_string("chatgpt_bridged_long_dict_key_one");
        let kw = [kw0, kw1];
        let seed = rd64(storage + 40);
        let h = hash_swift_key(kw.as_ptr() as u64, md_string(), 0, seed);
        let nb = dict_bucket_count(rd8(storage + 32));
        let b = (h as usize) & (nb - 1);
        let word = rd64(storage + 64 + ((b >> 6) as u64) * 8);
        assert_ne!(word & (1u64 << (b & 63)), 0, "bridged key must land in hash_swift_key bucket");
        heap::swift_bridgeObjectRelease(kw1);
        heap::swift_release(storage);
    }

    #[test]
    fn joined_separator_handles_arrayslice_of_substrings_and_contiguous_array() {
        ensure();
        let (base_w0, base_w1) = rust_to_string("en-US-POSIX");
        // Build Array<Substring> with 3 Substrings: "en" (0..2), "US" (3..5), "POSIX" (6..11).
        let (st, elems) = alloc_array_storage(md_substring(), 3, 3);
        let bounds = [(0usize, 2usize), (3, 5), (6, 11)];
        for (i, (lo, hi)) in bounds.iter().enumerate() {
            let p = elems + (i as u64) * 32;
            wr64(p, (*lo as u64) << 16 | 7);
            wr64(p + 8, (*hi as u64) << 16 | 7);
            string_retain(base_w0, base_w1);
            wr64(p + 16, base_w0);
            wr64(p + 24, base_w1);
        }
        // Build ArraySlice<Substring> over indices 0..2 ("en", "US") and 1..3 ("US", "POSIX").
        let slice_desc = super::super::meta_synth::resolve("_$ss10ArraySliceVMn").unwrap();
        let slice_arg = [md_substring()];
        let slice_md = generic::swift_getGenericMetadata(0, slice_arg.as_ptr() as u64, slice_desc).value;
        let (sep0, sep1) = rust_to_string("-");

        let slice_0_2: [u64; 4] = [st, elems, 0, (2 << 1) | 1];
        let mut sc = abi::SwiftCall {
            func: resolve("_$sSTsSy7ElementRpzrlE6joined9separatorS2S_tF").unwrap(),
            self_: slice_0_2.as_ptr() as u64,
            gpr: [sep0, sep1, slice_md, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut sc);
        assert_eq!(string_to_rust(sc.ret[0], sc.ret[1]), "en-US");
        string_release(sc.ret[0], sc.ret[1]);

        let slice_1_3: [u64; 4] = [st, elems, 1, (3 << 1) | 1];
        let mut sc2 = abi::SwiftCall {
            func: resolve("_$sSTsSy7ElementRpzrlE6joined9separatorS2S_tF").unwrap(),
            self_: slice_1_3.as_ptr() as u64,
            gpr: [sep0, sep1, slice_md, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut sc2);
        assert_eq!(string_to_rust(sc2.ret[0], sc2.ret[1]), "US-POSIX");
        string_release(sc2.ret[0], sc2.ret[1]);

        // Also verify ContiguousArray metadata, init(arrayLiteral:), count, and BidirectionalCollection.joined(separator:).
        let ca_md = ma_contiguous_array(0, md_string()).value;
        assert_eq!(rd64(ca_md + 8), desc_contiguous_array());
        assert_eq!(metadata::size_of(ca_md), 8);

        let (arr_st, arr_elems) = alloc_array_storage(md_string(), 2, 2);
        let (a0, a1) = rust_to_string("alpha");
        let (b0, b1) = rust_to_string("beta");
        wr64(arr_elems, a0);
        wr64(arr_elems + 8, a1);
        wr64(arr_elems + 16, b0);
        wr64(arr_elems + 24, b1);

        let mut ca_lit = abi::SwiftCall {
            func: resolve("_$ss15ContiguousArrayV12arrayLiteralAByxGxd_tcfC").unwrap(),
            gpr: [arr_st, md_string(), 0, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut ca_lit);
        let ca_st = ca_lit.ret[0];
        assert_eq!(ca_st, arr_st);

        let mut ca_cnt = abi::SwiftCall {
            func: resolve("_$ss15ContiguousArrayV5countSivg").unwrap(),
            gpr: [ca_st, md_string(), 0, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut ca_cnt);
        assert_eq!(ca_cnt.ret[0], 2);

        let mut bc_join = abi::SwiftCall {
            func: resolve("_$sSKsSS7ElementRtzrlE6joined9separatorS2S_tF").unwrap(),
            self_: &ca_st as *const u64 as u64,
            gpr: [sep0, sep1, ca_md, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut bc_join);
        assert_eq!(string_to_rust(bc_join.ret[0], bc_join.ret[1]), "alpha-beta");
        string_release(bc_join.ret[0], bc_join.ret[1]);

        heap::swift_release(ca_st);
        heap::swift_release(st);
        string_release(base_w0, base_w1);
    }
}
