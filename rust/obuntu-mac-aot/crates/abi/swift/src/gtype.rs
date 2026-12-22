//! Generic types the runtime defines, described the way the compiler does: type parameters
//! and the protocol requirements on them.
//!
//! A generic type's metadata holds its *key arguments* — every type argument, then the
//! witness table of every requirement — and a struct's field offsets come after those, so
//! compiled code only finds a field when the requirements are declared. Metadata accessors
//! take the same key arguments.

use crate::arena;
use crate::metadata::{self, MetadataResponse};
use crate::rt::{conforms, wr16, wr32, wr8};
use std::ffi::c_void;

/// `T: P` requirements: `(parameter index, protocol descriptor)`, in canonical order.
pub type Requirements = [(u16, u64)];

const CONTEXT_CLASS: u32 = 16;
const CONTEXT_STRUCT: u32 = 17;
const CONTEXT_ENUM: u32 = 18;
const UNIQUE: u32 = 0x40;
const GENERIC: u32 = 0x80;
/// A type parameter with a key argument.
const KEY_PARAMETER: u8 = 0x80;
/// A protocol requirement with a key argument.
const KEY_PROTOCOL_REQUIREMENT: u32 = 0x80;

/// Mangled name of generic parameter `i` of the outermost level.
fn parameter_name(i: u16) -> u64 {
    match i {
        0 => arena::cstr("x"),
        1 => arena::cstr("q_"),
        _ => arena::cstr(&format!("q{}_", i - 2)),
    }
}

/// Bytes of the generic context, and of the pointers before it.
fn context_size(params: u16, reqs: &Requirements) -> usize {
    16 + (params as usize).next_multiple_of(4) + 12 * reqs.len()
}

/// Writes the generic context (no instantiation cache or pattern: the runtime builds the
/// metadata itself), parameter flags and requirements at `at`.
fn write_context(at: u64, params: u16, reqs: &Requirements) {
    let counts = at + 8;
    wr16(counts, params);
    wr16(counts + 2, reqs.len() as u16);
    wr16(counts + 4, params + reqs.len() as u16);
    for i in 0..params as u64 {
        wr8(counts + 8 + i, KEY_PARAMETER);
    }
    let mut r = counts + 8 + (params as u64).next_multiple_of(4);
    for &(param, proto) in reqs {
        wr32(r, KEY_PROTOCOL_REQUIREMENT);
        arena::set_rel(r + 4, parameter_name(param));
        arena::set_rel_indirect(r + 8, proto);
        r += 12;
    }
}

fn register(d: u64, params: u16, reqs: &Requirements, instantiate: metadata::HostGenericInstantiator) -> u64 {
    metadata::register_host_generic_type_with_witnesses(
        d as *const c_void,
        params as usize,
        reqs.len(),
        |desc, types| witness_arguments(desc as u64, types),
        instantiate,
    );
    d
}

fn value_descriptor(kind: u32, parent: u64, name: &str, params: u16, reqs: &Requirements, counts: [u32; 2]) -> u64 {
    let generic = params != 0;
    let d = arena::alloc(28 + if generic { context_size(params, reqs) } else { 0 }, 8);
    wr32(d, kind | UNIQUE | if generic { GENERIC } else { 0 });
    arena::set_rel_indirect(d + 4, parent);
    arena::set_rel(d + 8, arena::cstr(name));
    wr32(d + 20, counts[0]);
    wr32(d + 24, counts[1]);
    if generic {
        write_context(d + 28, params, reqs);
    }
    d
}

/// Descriptor of the generic struct `parent.name<params...> where reqs` with `num_fields`
/// stored properties. `instantiate` builds its metadata from the key arguments.
pub fn struct_descriptor(
    parent: u64,
    name: &str,
    params: u16,
    reqs: &Requirements,
    num_fields: u32,
    instantiate: metadata::HostGenericInstantiator,
) -> u64 {
    let field_offsets = 2 + params as u32 + reqs.len() as u32;
    let d = value_descriptor(CONTEXT_STRUCT, parent, name, params, reqs, [num_fields, field_offsets]);
    register(d, params, reqs, instantiate)
}

/// Descriptor of the generic enum `parent.name<params...> where reqs`.
pub fn enum_descriptor(
    parent: u64,
    name: &str,
    params: u16,
    reqs: &Requirements,
    [payload_cases, empty_cases]: [u32; 2],
    instantiate: metadata::HostGenericInstantiator,
) -> u64 {
    let d = value_descriptor(CONTEXT_ENUM, parent, name, params, reqs, [payload_cases, empty_cases]);
    register(d, params, reqs, instantiate)
}

/// Descriptor of a struct, or of an enum used as a namespace, that is not generic.
pub fn plain_descriptor(parent: u64, name: &str, is_enum: bool) -> u64 {
    value_descriptor(if is_enum { CONTEXT_ENUM } else { CONTEXT_STRUCT }, parent, name, 0, &[], [0, 0])
}

/// Descriptor of a module, the outermost context of the types it declares.
pub fn module_descriptor(name: &str) -> u64 {
    let d = arena::alloc(12, 8);
    wr32(d, UNIQUE);
    arena::set_rel(d + 8, arena::cstr(name));
    d
}

/// Descriptor of a generic class without a superclass.
pub fn class_descriptor(
    parent: u64,
    name: &str,
    params: u16,
    reqs: &Requirements,
    instantiate: metadata::HostGenericInstantiator,
) -> u64 {
    let key = params as u32 + reqs.len() as u32;
    let d = arena::alloc(44 + context_size(params, reqs), 8);
    wr32(d, CONTEXT_CLASS | UNIQUE | GENERIC);
    arena::set_rel_indirect(d + 4, parent);
    arena::set_rel(d + 8, arena::cstr(name));
    wr32(d + 24, 2); // words before the address point
    wr32(d + 28, 10 + key); // words from it
    wr32(d + 32, key); // immediate members
    write_context(d + 44, params, reqs);
    register(d, params, reqs, instantiate)
}

/// The witness tables that follow the type arguments `types` of `d`.
fn witness_arguments(d: u64, types: &[usize]) -> Vec<usize> {
    crate::type_names::requirement_subjects(d as usize, types)
        .into_iter()
        .map(|(subject, proto)| conforms(subject as u64, proto as u64) as usize)
        .collect()
}

/// Complete metadata of `d<types...>`.
pub fn instantiate(d: u64, types: &[u64]) -> u64 {
    let types: Vec<usize> = types.iter().map(|&t| t as usize).collect();
    let Some(args) = metadata::host_generic_key_args(d as *const c_void, &types) else { return 0 };
    metadata::swift_getGenericMetadata(0, args.as_ptr() as *const *const c_void, d as *const c_void).value as u64
}

/// Body of a metadata accessor of `d`, given its first three argument registers.
///
/// The tables the caller passes prove conformances that may only be known to it, so they are
/// recorded for lookups that have just the type.
pub fn access(d: u64, registers: [usize; 3]) -> MetadataResponse {
    let desc = d as *const c_void;
    let count = metadata::host_generic_key_count(desc).unwrap_or(0);
    let given = metadata::accessor_arguments(count, registers);
    let params = count - crate::type_names::requirement_count(d as usize);
    let subjects = crate::type_names::requirement_subjects(d as usize, &given[..params]);
    let mut key = given.clone();
    for (i, (subject, proto)) in subjects.into_iter().enumerate() {
        let known = conforms(subject as u64, proto as u64) as usize;
        if known != 0 {
            key[params + i] = known;
        } else if key[params + i] >= 0x1000 {
            metadata::register_protocol_conformance(subject as _, proto as _, key[params + i] as _);
        }
    }
    metadata::swift_getGenericMetadata(0, key.as_ptr() as *const *const c_void, desc)
}

/// Offset of stored property `i` of struct type `md`.
pub fn field_offset(md: u64, i: usize) -> u64 {
    let word = crate::rt::rd32(crate::rt::descriptor_of(md) + 24) as u64;
    crate::rt::rd32(md + 8 * word + 4 * i as u64) as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt::{known_protocol, known_type, rd64, size_of};

    #[test]
    fn requirements_put_witness_tables_before_the_field_offsets() {
        fn build(desc: *const c_void, key: &[usize]) -> *const c_void {
            crate::tuple_meta::host_struct_metadata(desc, key, &[key[1], key[0]])
        }
        let (hashable, error) = (known_protocol("SH"), known_protocol("s5ErrorP"));
        let module = module_descriptor("GTypeTest");
        // struct Pair<A, B> where A: Hashable, B: Error { b: B; a: A }
        let d = struct_descriptor(module, "Pair", 2, &[(0, hashable), (1, error)], 2, build);
        let word = known_type("Si") as usize;
        let own = |name, fields: &[usize]| {
            let d = plain_descriptor(module, name, false) as *const c_void;
            crate::tuple_meta::host_struct_metadata(d, &[], fields) as u64
        };
        let (int, string) = (own("Code", &[word]), own("Name", &[word, word]));
        // Four key arguments: the accessor gets their address. The tables stand for
        // conformances only the caller knows.
        let args = [string, int, 0x7000_0000_1000, 0x7000_0000_2000u64];
        let md = access(d, [args.as_ptr() as usize, 0, 0]).value as u64;
        assert_eq!((0..4).map(|i| rd64(md + 16 + 8 * i)).collect::<Vec<_>>(), args);
        assert_eq!((field_offset(md, 0), field_offset(md, 1), size_of(md)), (0, 8, 24));
        assert_eq!(instantiate(d, &[string, int]), md, "the same type by its arguments alone");
        // Where the runtime knows the conformance, every caller gets the same type.
        crate::combine::tests::symbols();
        let known = [known_type("SS"), int, 0x7000_0000_3000, args[3]];
        let md = access(d, [known.as_ptr() as usize, 0, 0]).value as u64;
        assert_eq!(rd64(md + 32), conforms(known[0], hashable));
        assert_eq!(crate::type_names::descriptor_name(d as usize).as_deref(), Some("Pair"));
        let shape = crate::type_names::generic_shape(d as usize).unwrap();
        assert_eq!(shape.num_key_args, 4);
    }
}
