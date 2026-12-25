//! `DecodingError` and `EncodingError`.

use super::enums::{define, Payload};
use super::path::Path;
use super::protocols;
use crate::rt::*;
use crate::stdlib::{self, stdlib_types, SwiftString};
use crate::{gtype, metadata, tuple_meta};
use std::ffi::c_void;
use std::sync::OnceLock;

/// Cases of `DecodingError`.
pub const TYPE_MISMATCH: u32 = 0;
pub const VALUE_NOT_FOUND: u32 = 1;
pub const KEY_NOT_FOUND: u32 = 2;
pub const DATA_CORRUPTED: u32 = 3;

pub struct Errors {
    pub decoding: u64,
    pub decoding_context: u64,
    pub encoding: u64,
    pub encoding_context: u64,
    any_type: u64,
    payload_with_type: u64,
    payload_with_key: u64,
    payload_with_value: u64,
    decoding_table: u64,
    encoding_table: u64,
}

/// `{ codingPath: [any CodingKey], debugDescription: String, underlyingError: (any Error)? }`
fn context(parent: u64, key: &str) -> u64 {
    let st = stdlib_types();
    let p_error = metadata::lookup_known_protocol("s5ErrorP").map(|p| p as *const c_void).unwrap_or(st.p_error as *const c_void);
    let error = metadata::swift_getExistentialTypeMetadata(1, std::ptr::null(), 1, [p_error].as_ptr()) as u64;
    let fields = [array_of(protocols::any_coding_key()), protocols::string_meta(), optional_of(error)].map(|t| t as usize);
    let d = gtype::plain_descriptor(parent, "Context", false);
    let md = tuple_meta::host_struct_metadata(d as *const c_void, &[], &fields);
    metadata::register_mangled_type(key, md);
    md as u64
}

pub fn errors() -> &'static Errors {
    static E: OnceLock<Errors> = OnceLock::new();
    E.get_or_init(|| {
        let st = stdlib_types();
        let ext = stdlib::external_stdlib();
        let swift = gtype::module_descriptor("Swift");
        let any_type = metadata::swift_getExistentialMetatypeMetadata(st.t_any.meta) as u64;
        if ext.decoding_error_meta != 0 && ext.decoding_error_ctx_meta != 0 && ext.decoding_error_wt != 0
            && ext.encoding_error_meta != 0 && ext.encoding_error_ctx_meta != 0 && ext.encoding_error_wt != 0
        {
            let decoding_context = ext.decoding_error_ctx_meta;
            let encoding_context = ext.encoding_error_ctx_meta;
            let payload_with_type = tuple(&[any_type, decoding_context]);
            let payload_with_key = tuple(&[protocols::any_coding_key(), decoding_context]);
            let payload_with_value = tuple(&[st.t_any.meta as u64, encoding_context]);
            return Errors {
                decoding: ext.decoding_error_meta,
                decoding_context,
                encoding: ext.encoding_error_meta,
                encoding_context,
                any_type,
                payload_with_type,
                payload_with_key,
                payload_with_value,
                decoding_table: ext.decoding_error_wt,
                encoding_table: ext.encoding_error_wt,
            };
        }
        // The contexts are nested types; what they are nested in only matters for names.
        let decoding_context = context(gtype::plain_descriptor(swift, "DecodingError", true), "s13DecodingErrorO7ContextV");
        let encoding_context = context(gtype::plain_descriptor(swift, "EncodingError", true), "s13EncodingErrorO7ContextV");
        let payload_with_type = tuple(&[any_type, decoding_context]);
        let payload_with_key = tuple(&[protocols::any_coding_key(), decoding_context]);
        let payload_with_value = tuple(&[st.t_any.meta as u64, encoding_context]);
        let cases = [payload_with_type, payload_with_type, payload_with_key, decoding_context].map(Payload::Of);
        let decoding = define(swift, "DecodingError", "s13DecodingErrorO", &cases, 0);
        let encoding = define(swift, "EncodingError", "s13EncodingErrorO", &[Payload::Of(payload_with_value)], 0);
        let p_error = metadata::lookup_known_protocol("s5ErrorP").map(|p| p as u64).unwrap_or(st.p_error as u64);
        for md in [decoding, encoding] {
            crate::conformance::define(descriptor_of(md), p_error, None, |_| {
                vec![(1, crate::swift_entry_addr!(obuntu_aot_codable_error_domain) as u64), (2, crate::swift_entry_addr!(obuntu_aot_codable_error_code) as u64)]
            });
        }
        let (decoding_table, encoding_table) = (conforms(decoding, p_error), conforms(encoding, p_error));
        Errors { decoding, decoding_context, encoding, encoding_context, any_type, payload_with_type, payload_with_key, payload_with_value, decoding_table, encoding_table }
    })
}

/// Foundation files both under Cocoa's errors.
extern "C" fn domain(f: &mut crate::swiftcc::SwiftFrame) {
    let s = SwiftString::from_bytes(b"NSCocoaErrorDomain");
    f.ret2(s.count_and_flags, s.object);
}
extern "C" fn code(f: &mut crate::swiftcc::SwiftFrame) {
    let e = errors();
    f.ret1(match f.arg(0) {
        t if t == e.encoding => 4866,
        _ if matches!(enum_case(e.decoding, f.self_), VALUE_NOT_FOUND | KEY_NOT_FOUND) => 4865,
        _ => 4864,
    });
}
crate::swift_entry!(obuntu_aot_codable_error_domain, domain);
crate::swift_entry!(obuntu_aot_codable_error_code, code);

fn write_context(p: u64, path: &Path, what: &str) {
    let s = SwiftString::from_bytes(what.as_bytes());
    wr64(p, path.to_swift());
    wr64(p + 8, s.count_and_flags);
    wr64(p + 16, s.object);
    wr64(p + 24, 0);
}

fn make(md: u64, table: u64, case: u32, write: impl FnOnce(u64)) -> u64 {
    let v = alloc(size_of(md), 7);
    write(v);
    enum_inject(md, v, case);
    let e = stdlib::swift_allocError(md as *const c_void, table as *const c_void, v as *mut c_void, true);
    dealloc(v);
    e.object as u64
}

/// `DecodingError.typeMismatch` or `.valueNotFound` for a value of type `ty`.
pub fn about_type(case: u32, ty: u64, path: &Path, what: &str) -> u64 {
    let e = errors();
    debug_assert!(size_of(e.any_type) == 8);
    make(e.decoding, e.decoding_table, case, |v| {
        wr64(v, ty);
        write_context(v + tuple_offset(e.payload_with_type, 1), path, what);
    })
}

/// `DecodingError.keyNotFound` for the key at `key`, of type `ty`.
pub fn missing_key(key: u64, ty: u64, coding_key: u64, path: &Path) -> u64 {
    let e = errors();
    let text = super::path::Item::of_key(key, ty, coding_key);
    let int = text.int.map_or("nil".into(), |i| i.to_string());
    let what = format!("No value associated with key {}(stringValue: \"{}\", intValue: {int}) (\"{}\").", type_name(ty), text.text, text.text);
    make(e.decoding, e.decoding_table, KEY_NOT_FOUND, |v| {
        protocols::wrap(v, key, ty, coding_key);
        write_context(v + tuple_offset(e.payload_with_key, 1), path, &what);
    })
}

pub fn corrupted(path: &Path, what: &str) -> u64 {
    let e = errors();
    make(e.decoding, e.decoding_table, DATA_CORRUPTED, |v| write_context(v, path, what))
}

/// `EncodingError.invalidValue` for the value at `value`, of type `ty`.
pub fn invalid_value(value: u64, ty: u64, path: &Path, what: &str) -> u64 {
    let e = errors();
    make(e.encoding, e.encoding_table, 0, |v| {
        protocols::wrap(v, value, ty, 0);
        write_context(v + tuple_offset(e.payload_with_value, 1), path, what);
    })
}

/// `Context.init(codingPath:debugDescription:underlyingError:)`: `(path, text, error)`.
extern "C" fn context_init(f: &mut crate::swiftcc::SwiftFrame) {
    for i in 0..4 {
        wr64(f.indirect + 8 * i, f.arg(i as usize));
    }
}
crate::swift_entry!(obuntu_aot_codable_context_init, context_init);

extern "C" fn ma<const N: usize>(_request: usize) -> metadata::MetadataResponse {
    let e = errors();
    let md = [e.decoding, e.decoding_context, e.encoding, e.encoding_context][N];
    metadata::MetadataResponse { value: md as *const c_void, state: 0 }
}

/// Case numbers apps read to build and match these errors.
static CASES: [u32; 4] = [TYPE_MISMATCH, VALUE_NOT_FOUND, KEY_NOT_FOUND, DATA_CORRUPTED];

pub fn register_symbols(syms: &mut std::collections::HashMap<&'static str, usize>) {
    let case = |n: usize| &CASES[n] as *const u32 as usize;
    let init = crate::swift_entry_addr!(obuntu_aot_codable_context_init);
    syms.extend([
        ("_$ss13DecodingErrorOMa", ma::<0> as *const () as usize),
        ("_$ss13DecodingErrorO7ContextVMa", ma::<1> as *const () as usize),
        ("_$ss13EncodingErrorOMa", ma::<2> as *const () as usize),
        ("_$ss13EncodingErrorO7ContextVMa", ma::<3> as *const () as usize),
        ("_$ss13DecodingErrorO12typeMismatchyABypXp_AB7ContextVtcABmFWC", case(0)),
        ("_$ss13DecodingErrorO13valueNotFoundyABypXp_AB7ContextVtcABmFWC", case(1)),
        ("_$ss13DecodingErrorO11keyNotFoundyABs9CodingKey_p_AB7ContextVtcABmFWC", case(2)),
        ("_$ss13DecodingErrorO13dataCorruptedyA2B7ContextVcABmFWC", case(3)),
        ("_$ss13EncodingErrorO12invalidValueyAByp_AB7ContextVtcABmFWC", case(0)),
        ("_$ss13DecodingErrorO7ContextV10codingPath16debugDescription010underlyingB0ADSays9CodingKey_pG_SSs0B0_pSgtcfC", init),
        ("_$ss13EncodingErrorO7ContextV10codingPath16debugDescription010underlyingB0ADSays9CodingKey_pG_SSs0B0_pSgtcfC", init),
    ]);
}
