//! Generic types the runtime defines, described the way the compiler does: type parameters
//! and the protocol requirements on them.
//!
//! A generic type's metadata holds its *key arguments* — every type argument, then the
//! witness table of every requirement — and a struct's field offsets come after those, so
//! compiled code only finds a field when the requirements are declared. Metadata accessors
//! take the same key arguments.

use crate::arena;
use crate::metadata::{self, MetadataResponse};
use crate::rt::{conforms, rd32, wr16, wr32, wr8};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

fn req_proto_slots() -> &'static Mutex<Vec<(u64, u64)>> {
    static SLOTS: OnceLock<Mutex<Vec<(u64, u64)>>> = OnceLock::new();
    SLOTS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Re-points every `GenericRequirementDescriptor` protocol reference on host-defined generic
/// descriptors from our built-in protocol descriptors to Apple's `libswiftCore.dylib` canonical
/// protocol descriptors so `swift_getTypeByMangledNameInContext` resolves requirements natively.
pub fn remap_external_protocols(remap: &HashMap<u64, u64>) {
    if remap.is_empty() {
        return;
    }
    let mut slots = req_proto_slots().lock().unwrap();
    for (slot, proto) in slots.iter_mut() {
        if let Some(&ext) = remap.get(proto) {
            arena::set_rel_indirect(*slot, ext);
            *proto = ext;
        }
    }
}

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

/// Writes the generic context (zeroed cache & pattern so Apple's `libswiftCore.dylib`
/// `isCanonicalStaticallySpecializedGenericMetadata` reads valid `PatternFlags == 0`),
/// parameter flags and requirements at `at`.
fn write_context(at: u64, params: u16, reqs: &Requirements) {
    // Apple's `libswiftCore.dylib` uses `InstantiationCache` (`at + 0`) as a 16-pointer
    // `TargetGenericMetadataInstantiationCache` (128 bytes, with a `swift_once_t` at `+0x48`),
    // and dereferences `DefaultInstantiationPattern` (`at + 4`) in
    // `isCanonicalStaticallySpecializedGenericMetadata` (`PatternFlags` at `+0x08`).
    // Setting `PatternFlags = 0x2` (`HasExtraDataPattern`) alongside the trailing `0x2`
    // canonical flag on our host generic metadata lets `swift_checkMetadataState` return
    // `{ md, Complete }` directly without searching `libswiftCore`'s internal cache.
    arena::set_rel(at, arena::alloc(128, 8));
    let pattern = arena::alloc(32, 8);
    wr32(pattern + 8, 0x2);
    arena::set_rel(at + 4, pattern);
    let counts = at + 8;
    wr16(counts, params);
    wr16(counts + 2, reqs.len() as u16);
    wr16(counts + 4, params + reqs.len() as u16);
    for i in 0..params as u64 {
        wr8(counts + 8 + i, KEY_PARAMETER);
    }
    let mut r = counts + 8 + (params as u64).next_multiple_of(4);
    let mut slots = req_proto_slots().lock().unwrap();
    for &(param, proto) in reqs {
        wr32(r, KEY_PROTOCOL_REQUIREMENT);
        arena::set_rel(r + 4, parameter_name(param));
        arena::set_rel_indirect(r + 8, proto);
        slots.push((r + 8, proto));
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

extern "C" fn gtype_accessor_dispatch(
    request: usize,
    arg0: usize,
    arg1: usize,
    arg2: usize,
    desc: u64,
) -> MetadataResponse {
    if (rd32(desc) & GENERIC) != 0 {
        let kind = rd32(desc) & 0x1f;
        let num_key_args = if matches!(kind, CONTEXT_STRUCT | CONTEXT_ENUM) {
            unsafe { *((desc + 28 + 12) as *const u16) }
        } else {
            0
        };
        if num_key_args >= 4 && arg0 >= 0x1000 {
            return metadata::swift_getGenericMetadata(request, arg0 as *const *const c_void, desc as *const c_void);
        }
        access(desc, [arg0, arg1, arg2])
    } else {
        metadata::host_descriptor_metadata_accessor(desc as usize, request)
    }
}

/// Emits a small metadata-accessor trampoline in `arena::alloc_exec` and binds it to
/// `AccessFunctionPtr` (`d + 12`) so Apple's `libswiftCore.dylib` can instantiate both
/// concrete and bound-generic host descriptors via mangled names.
fn attach_accessor(d: u64) {
    #[cfg(target_arch = "x86_64")]
    {
        let tramp = arena::alloc_exec(22, 16);
        let dispatch = gtype_accessor_dispatch as *const () as usize as u64;
        let mut code = [0u8; 22];
        // movabs $d, %r8         (10 bytes)
        code[0..2].copy_from_slice(&[0x49, 0xb8]);
        code[2..10].copy_from_slice(&d.to_le_bytes());
        // movabs $dispatch, %rax (10 bytes)
        code[10..12].copy_from_slice(&[0x48, 0xb8]);
        code[12..20].copy_from_slice(&dispatch.to_le_bytes());
        // jmp *%rax              (2 bytes)
        code[20..22].copy_from_slice(&[0xff, 0xe0]);
        unsafe {
            std::ptr::copy_nonoverlapping(code.as_ptr(), tramp as *mut u8, code.len());
        }
        arena::set_rel(d + 12, tramp);
    }
}

fn value_descriptor(kind: u32, parent: u64, name: &str, params: u16, reqs: &Requirements, counts: [u32; 2]) -> u64 {
    let generic = params != 0;
    let d = arena::alloc(28 + if generic { context_size(params, reqs) } else { 0 }, 8);
    wr32(d, kind | UNIQUE | if generic { GENERIC } else { 0 });
    arena::set_rel_indirect(d + 4, parent);
    arena::set_rel(d + 8, arena::cstr(name));
    attach_accessor(d);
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

/// Generic struct descriptor with a single variadic type pack parameter (`<repeat each T>`),
/// matching Swift 5.9+ `TargetStructDescriptor` + `GenericPackShapeHeader`.
pub fn struct_pack_descriptor(
    parent: u64,
    name: &str,
    fields: u32,
    instantiate: metadata::HostGenericInstantiator,
) -> u64 {
    // 28B struct header + 16B generic header + 4B param flags + 4B pack header + 8B pack desc = 60B
    let d = arena::alloc(60, 8);
    wr32(d, CONTEXT_STRUCT | UNIQUE | GENERIC);
    arena::set_rel(d + 4, parent);
    arena::set_rel(d + 8, arena::cstr(name));
    wr32(d + 20, fields);
    wr32(d + 24, 2 + 2); // 2 key arguments: (shape_count, pack_metadata_ptr)
    let at = d + 28;
    arena::set_rel(at, arena::alloc(128, 8));
    let pattern = arena::alloc(32, 8);
    wr32(pattern + 8, 0x2);
    arena::set_rel(at + 4, pattern);
    let counts = at + 8;
    wr16(counts, 1); // NumParams = 1
    wr16(counts + 2, 0); // NumRequirements = 0
    wr16(counts + 4, 2); // NumKeyArguments = 2 (shape_count + pack ptr)
    wr16(counts + 6, 1); // GenericContextDescriptorFlags::HasTypePacks = 1
    wr8(counts + 8, KEY_PARAMETER | 0x01); // GenericParamKind::TypePack
    let pack_hdr = counts + 12;
    wr16(pack_hdr, 1); // NumPacks = 1
    wr16(pack_hdr + 2, 1); // NumShapeClasses = 1
    // GenericPackShapeDescriptor[0]: Kind=0 (Metadata), Index=0, ShapeClass=0, Unused=0
    wr16(pack_hdr + 4, 0);
    wr16(pack_hdr + 6, 0);
    wr16(pack_hdr + 8, 0);
    wr16(pack_hdr + 10, 0);
    attach_accessor(d);
    register(d, 2, &[], instantiate)
}

/// Build an anonymous parent context carrying `params` generic type parameters for
/// `TargetOpaqueTypeDescriptor`. In Darwin's `libswiftCore.dylib`,
/// `DecodedMetadataBuilder::resolveOpaqueType` gathers generic arguments from
/// `opaqueDesc->getParent()`, then resolves the underlying mangled name relative to
/// `opaqueDesc` (which inherits those generic parameters from its parent).
fn opaque_parent_context(params: u16) -> u64 {
    const CONTEXT_ANONYMOUS: u32 = 2;
    let mod_desc = module_descriptor("SwiftUI");
    if params == 0 {
        return mod_desc;
    }
    let generic_bytes = 8 + (params as usize).next_multiple_of(4);
    let p = arena::alloc(8 + generic_bytes, 8);
    wr32(p, CONTEXT_ANONYMOUS | UNIQUE | GENERIC);
    arena::set_rel(p + 4, mod_desc);
    // TargetGenericContextDescriptorHeader: NumParams, NumRequirements, NumKeyArguments, Flags
    wr16(p + 8, params);
    wr16(p + 10, 0);
    wr16(p + 12, params);
    wr16(p + 14, 0);
    for i in 0..params as u64 {
        wr8(p + 16 + i, KEY_PARAMETER);
    }
    p
}

/// Real Darwin `TargetOpaqueTypeDescriptor` (`ContextDescriptorKind::OpaqueType = 4`)
/// compatible with `libswiftCore.dylib`'s `_swift_getTypeByMangledNameInContext` and
/// `_swift_getOpaqueTypeMetadata2`.
///
/// Both `parent` (`AnonymousContext`) and `opaqueDesc` itself carry the cumulative
/// `TargetGenericContextDescriptorHeader` with `params` key parameters:
/// `resolveOpaqueType` gathers arguments from `opaqueDesc->getParent()`, while
/// `SubstGenericParametersFromMetadata::buildDescriptorPath` reads the `GenericParamDescriptor`
/// array from the leaf `opaqueDesc + 0x10` and computes each level's local count as
/// `desc->NumParams - parent->NumParams` (`params - 0 = params` for `parent`, `params - params = 0`
/// for `opaqueDesc`).
pub fn opaque_descriptor(params: u16, underlying_mangled: &[u8]) -> u64 {
    const CONTEXT_OPAQUE: u32 = 4;
    let parent = opaque_parent_context(params);
    let generic_bytes = if params > 0 {
        8 + (params as usize).next_multiple_of(4)
    } else {
        0
    };
    let d = arena::alloc(8 + generic_bytes + 4, 8);
    let flags = CONTEXT_OPAQUE | UNIQUE | if params > 0 { GENERIC } else { 0 } | (1u32 << 16);
    wr32(d, flags);
    arena::set_rel(d + 4, parent);
    let mut at = d + 8;
    if params > 0 {
        wr16(at, params);
        wr16(at + 2, 0);
        wr16(at + 4, params);
        wr16(at + 6, 0);
        for i in 0..params as u64 {
            wr8(at + 8 + i, KEY_PARAMETER);
        }
        at += 8 + (params as u64).next_multiple_of(4);
    }
    let name_buf = arena::alloc(underlying_mangled.len().max(1), 4);
    unsafe {
        std::ptr::copy_nonoverlapping(
            underlying_mangled.as_ptr(),
            name_buf as *mut u8,
            underlying_mangled.len(),
        );
    }
    arena::set_rel(at, name_buf);
    d
}

/// Build a real Darwin `TargetOpaqueTypeDescriptor` whose underlying type is
/// `generic_desc<Self, second_desc>` (e.g. `ModifiedContent<Self, _OBModifier>`).
pub fn opaque_descriptor_modified_self(params: u16, generic_desc: u64, second_desc: u64) -> u64 {
    const CONTEXT_OPAQUE: u32 = 4;
    let parent = opaque_parent_context(params);
    let generic_bytes = if params > 0 {
        8 + (params as usize).next_multiple_of(4)
    } else {
        0
    };
    let d = arena::alloc(8 + generic_bytes + 4, 8);
    let flags = CONTEXT_OPAQUE | UNIQUE | if params > 0 { GENERIC } else { 0 } | (1u32 << 16);
    wr32(d, flags);
    arena::set_rel(d + 4, parent);
    let mut at = d + 8;
    if params > 0 {
        wr16(at, params);
        wr16(at + 2, 0);
        wr16(at + 4, params);
        wr16(at + 6, 0);
        for i in 0..params as u64 {
            wr8(at + 8 + i, KEY_PARAMETER);
        }
        at += 8 + (params as u64).next_multiple_of(4);
    }
    // Symbolic mangled name using indirect symbolic refs (`\x02<rel32 to ptr_cell>`) so
    // `generic_desc` / `second_desc` may live anywhere in the 64-bit address space:
    // `\x02<rel32(&generic_desc)>yx\x02<rel32(&second_desc)>G\0`
    let g_cell = arena::alloc(8, 8);
    crate::rt::wr64(g_cell, generic_desc);
    let s_cell = arena::alloc(8, 8);
    crate::rt::wr64(s_cell, second_desc);
    let name_buf = arena::alloc(16, 4);
    wr8(name_buf, 0x02);
    arena::set_rel(name_buf + 1, g_cell);
    wr8(name_buf + 5, b'y');
    wr8(name_buf + 6, b'x');
    wr8(name_buf + 7, 0x02);
    arena::set_rel(name_buf + 8, s_cell);
    wr8(name_buf + 12, b'G');
    wr8(name_buf + 13, 0);
    arena::set_rel(at, name_buf);
    d
}

/// Build a real Darwin `TargetOpaqueTypeDescriptor` whose underlying type is
/// `generic_desc<Self, inner_desc<T>>` (e.g. `ModifiedContent<Self, _EnvironmentKeyWritingModifier<T>>`),
/// where `T` is generic parameter `(depth=0, index=1)` (`q_`).
pub fn opaque_descriptor_modified_generic_arg(
    params: u16,
    generic_desc: u64,
    inner_desc: u64,
) -> u64 {
    const CONTEXT_OPAQUE: u32 = 4;
    let params = params.max(2);
    let parent = opaque_parent_context(params);
    let generic_bytes = 8 + (params as usize).next_multiple_of(4);
    let d = arena::alloc(8 + generic_bytes + 4, 8);
    let flags = CONTEXT_OPAQUE | UNIQUE | GENERIC | (1u32 << 16);
    wr32(d, flags);
    arena::set_rel(d + 4, parent);
    let mut at = d + 8;
    wr16(at, params);
    wr16(at + 2, 0);
    wr16(at + 4, params);
    wr16(at + 6, 0);
    for i in 0..params as u64 {
        wr8(at + 8 + i, KEY_PARAMETER);
    }
    at += generic_bytes as u64;
    // `\x02<rel32(&generic_desc)>yx\x02<rel32(&inner_desc)>yq_GG\0`
    let g_cell = arena::alloc(8, 8);
    crate::rt::wr64(g_cell, generic_desc);
    let i_cell = arena::alloc(8, 8);
    crate::rt::wr64(i_cell, inner_desc);
    let name_buf = arena::alloc(20, 4);
    wr8(name_buf, 0x02);
    arena::set_rel(name_buf + 1, g_cell);
    wr8(name_buf + 5, b'y');
    wr8(name_buf + 6, b'x');
    wr8(name_buf + 7, 0x02);
    arena::set_rel(name_buf + 8, i_cell);
    wr8(name_buf + 12, b'y');
    wr8(name_buf + 13, b'q');
    wr8(name_buf + 14, b'_');
    wr8(name_buf + 15, b'G');
    wr8(name_buf + 16, b'G');
    wr8(name_buf + 17, 0);
    arena::set_rel(at, name_buf);
    d
}

/// Descriptor of a struct, or of an enum used as a namespace, that is not generic.
pub fn plain_descriptor(parent: u64, name: &str, is_enum: bool) -> u64 {
    value_descriptor(if is_enum { CONTEXT_ENUM } else { CONTEXT_STRUCT }, parent, name, 0, &[], [0, 0])
}

/// Descriptor of a foreign (non-unique) C struct in module `parent` (typically `__C`),
/// with `IsUnique` (`0x40`) clear so Apple's `libswiftCore.dylib` matches conformances across
/// images by canonical foreign type name (e.g. `CGRect`, `CGPoint`, `CGSize`, `_NSRange`).
pub fn foreign_struct_descriptor(parent: u64, name: &str) -> u64 {
    let d = arena::alloc(28, 8);
    wr32(d, CONTEXT_STRUCT | 0x0002_0000);
    arena::set_rel_indirect(d + 4, parent);
    arena::set_rel(d + 8, arena::cstr(name));
    attach_accessor(d);
    d
}

/// Descriptor of a module, the outermost context of the types it declares.
pub fn module_descriptor(name: &str) -> u64 {
    let d = arena::alloc(12, 8);
    // `__C` is synthesized per-image by Swift, so its module descriptor is non-unique (`0`);
    // `swift::equalContexts` rejects any descriptor with `IsUnique` (`0x40`) set.
    wr32(d, if name == "__C" { 0 } else { UNIQUE });
    arena::set_rel(d + 8, arena::cstr(name));
    d
}

/// Descriptor of an `extension` context in `parent_module` extending the type whose Swift
/// mangled name is `extended_mangled` (e.g. `"So6NSViewC"` for `extension NSView`).
/// Required as the parent of generic types nested in an extension (whose mangled bound
/// generic arguments start with `y_` — an empty outer argument list for the extended type).
pub fn extension_descriptor(parent_module: u64, extended_mangled: &str) -> u64 {
    const CONTEXT_EXTENSION: u32 = 1;
    let d = arena::alloc(12, 8);
    wr32(d, CONTEXT_EXTENSION | UNIQUE);
    arena::set_rel_indirect(d + 4, parent_module);
    arena::set_rel(d + 8, arena::cstr(extended_mangled));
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
    attach_accessor(d);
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
