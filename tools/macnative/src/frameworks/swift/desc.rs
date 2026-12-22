//! Context descriptors (`__swift5_types` records, `$s...Mn` / `Mp` / `MXM`
//! symbols): modules, extensions, anonymous contexts, protocols, opaque types,
//! classes, structs and enums — their generic signatures and trailing objects.

#![allow(dead_code)]

use super::abi::{rd16, rd32, rd8, rel, rel_indirectable, rel_indirectable_int_pair};

pub const CK_MODULE: u32 = 0;
pub const CK_EXTENSION: u32 = 1;
pub const CK_ANONYMOUS: u32 = 2;
pub const CK_PROTOCOL: u32 = 3;
pub const CK_OPAQUE: u32 = 4;
pub const CK_CLASS: u32 = 16;
pub const CK_STRUCT: u32 = 17;
pub const CK_ENUM: u32 = 18;

pub fn flags(d: u64) -> u32 {
    rd32(d)
}
pub fn kind(d: u64) -> u32 {
    flags(d) & 0x1f
}
pub fn is_generic(d: u64) -> bool {
    flags(d) & 0x80 != 0
}
pub fn is_unique(d: u64) -> bool {
    flags(d) & 0x40 != 0
}
pub fn kind_flags(d: u64) -> u32 {
    flags(d) >> 16
}
pub fn parent(d: u64) -> u64 {
    rel_indirectable(d + 4)
}
pub fn is_type(d: u64) -> bool {
    matches!(kind(d), CK_CLASS | CK_STRUCT | CK_ENUM)
}

/// Name of a module / protocol / type context.
pub fn name(d: u64) -> String {
    match kind(d) {
        CK_MODULE | CK_PROTOCOL | CK_CLASS | CK_STRUCT | CK_ENUM => super::abi::cstr(rel(d + 8)),
        _ => String::new(),
    }
}
pub fn name_ptr(d: u64) -> u64 {
    rel(d + 8)
}

/// Type descriptors: metadata access function, field descriptor.
pub fn access_function(d: u64) -> u64 {
    rel(d + 12)
}
pub fn fields(d: u64) -> u64 {
    rel(d + 16)
}

// TypeContextDescriptorFlags (kind-specific bits)
pub fn metadata_init_kind(d: u64) -> u32 {
    kind_flags(d) & 3
}
pub const INIT_NONE: u32 = 0;
pub const INIT_SINGLETON: u32 = 1;
pub const INIT_FOREIGN: u32 = 2;
pub fn has_import_info(d: u64) -> bool {
    kind_flags(d) & (1 << 2) != 0
}
pub fn has_prespecializations_or_singleton_ptr(d: u64) -> bool {
    kind_flags(d) & (1 << 3) != 0
}
pub fn has_layout_string(d: u64) -> bool {
    kind_flags(d) & (1 << 4) != 0
}
pub fn class_is_actor(d: u64) -> bool {
    kind_flags(d) & (1 << 7) != 0
}
pub fn class_is_default_actor(d: u64) -> bool {
    kind_flags(d) & (1 << 8) != 0
}
pub fn class_resilient_superclass_kind(d: u64) -> u32 {
    (kind_flags(d) >> 9) & 7
}
pub fn class_immediate_members_negative(d: u64) -> bool {
    kind_flags(d) & (1 << 12) != 0
}
pub fn class_has_resilient_superclass(d: u64) -> bool {
    kind_flags(d) & (1 << 13) != 0
}
pub fn class_has_override_table(d: u64) -> bool {
    kind_flags(d) & (1 << 14) != 0
}
pub fn class_has_vtable(d: u64) -> bool {
    kind_flags(d) & (1 << 15) != 0
}

// struct / enum fixed fields
pub fn struct_num_fields(d: u64) -> u32 {
    rd32(d + 20)
}
pub fn struct_field_offset_vector_offset(d: u64) -> u32 {
    rd32(d + 24)
}
pub fn enum_num_payload_cases(d: u64) -> u32 {
    rd32(d + 20) & 0x00ff_ffff
}
pub fn enum_payload_size_offset(d: u64) -> u32 {
    rd32(d + 20) >> 24
}
pub fn enum_num_empty_cases(d: u64) -> u32 {
    rd32(d + 24)
}

// class fixed fields
pub fn class_superclass_type(d: u64) -> u64 {
    rel(d + 20)
}
pub fn class_negative_size(d: u64) -> u32 {
    rd32(d + 24)
}
pub fn class_resilient_bounds(d: u64) -> u64 {
    rel(d + 24)
}
pub fn class_positive_size(d: u64) -> u32 {
    rd32(d + 28)
}
pub fn class_extra_flags(d: u64) -> u32 {
    rd32(d + 28)
}
pub fn class_num_immediate_members(d: u64) -> u32 {
    rd32(d + 32)
}
pub fn class_num_fields(d: u64) -> u32 {
    rd32(d + 36)
}
pub fn class_field_offset_vector_offset_raw(d: u64) -> u32 {
    rd32(d + 40)
}

/// Offset of the generic context header for each kind (0 if none).
fn generic_header_at(d: u64) -> Option<(u64, bool)> {
    if !is_generic(d) {
        return None;
    }
    Some(match kind(d) {
        CK_STRUCT | CK_ENUM => (d + 28, true),
        CK_CLASS => (d + 44, true),
        CK_EXTENSION => (d + 12, false),
        CK_ANONYMOUS | CK_OPAQUE => (d + 8, false),
        _ => return None,
    })
}

pub const GP_KIND_TYPE: u8 = 0;
pub const GP_KIND_TYPE_PACK: u8 = 1;
pub const GP_KIND_VALUE: u8 = 2;
pub const GP_HAS_KEY: u8 = 0x80;

pub const RK_PROTOCOL: u32 = 0;
pub const RK_SAME_TYPE: u32 = 1;
pub const RK_BASE_CLASS: u32 = 2;
pub const RK_SAME_CONFORMANCE: u32 = 3;
pub const RK_SAME_SHAPE: u32 = 4;
pub const RK_INVERTED_PROTOCOLS: u32 = 5;
pub const RK_LAYOUT: u32 = 0x1f;

#[derive(Clone, Debug)]
pub struct Requirement {
    pub addr: u64,
    pub flags: u32,
    /// mangled name of the subject parameter
    pub param: u64,
    /// mangled type (same-type / base class), protocol ref (protocol), layout kind, conformance
    pub content: u64,
    pub content_raw: u32,
}
impl Requirement {
    pub fn kind(&self) -> u32 {
        self.flags & 0x1f
    }
    pub fn is_pack(&self) -> bool {
        self.flags & 0x20 != 0
    }
    pub fn has_key_argument(&self) -> bool {
        self.flags & 0x80 != 0
    }
    pub fn is_value(&self) -> bool {
        self.flags & 0x100 != 0
    }
    /// Protocol requirement: (protocol descriptor or ObjC protocol, is_objc).
    pub fn protocol(&self) -> (u64, bool) {
        let (p, tag) = rel_indirectable_int_pair(self.addr + 8, 3);
        (p, tag & 1 != 0)
    }
}

pub fn read_requirement(a: u64) -> Requirement {
    let flags = rd32(a);
    let param = rel(a + 4);
    let content = match flags & 0x1f {
        RK_SAME_TYPE | RK_BASE_CLASS | RK_SAME_SHAPE => rel(a + 8),
        RK_SAME_CONFORMANCE => rel_indirectable(a + 8),
        _ => 0,
    };
    Requirement { addr: a, flags, param, content, content_raw: rd32(a + 8) }
}

#[derive(Clone, Debug, Default)]
pub struct PackShape {
    pub kind: u16, // 0 metadata, 1 witness table
    pub index: u16,
    pub shape_class: u16,
}

#[derive(Clone, Debug, Default)]
pub struct Generics {
    /// TypeGenericContextDescriptorHeader present (types)
    pub is_type: bool,
    pub header: u64,
    pub instantiation_cache: u64,
    pub default_pattern: u64,
    pub num_params: u16,
    pub num_requirements: u16,
    pub num_key_arguments: u16,
    pub gflags: u16,
    pub params: Vec<u8>,
    pub requirements: Vec<Requirement>,
    pub num_shape_classes: u16,
    pub packs: Vec<PackShape>,
    pub num_values: u32,
    /// Address just past the generic context (start of the next trailing object)
    pub end: u64,
}
impl Generics {
    pub fn has_type_packs(&self) -> bool {
        self.gflags & 1 != 0
    }
    pub fn has_conditional_inverted(&self) -> bool {
        self.gflags & 2 != 0
    }
    pub fn has_values(&self) -> bool {
        self.gflags & 4 != 0
    }
}

pub fn generics(d: u64) -> Option<Generics> {
    let (h, is_type) = generic_header_at(d)?;
    let mut g = Generics { is_type, header: h, ..Default::default() };
    let mut p = h;
    if is_type {
        g.instantiation_cache = rel(h);
        g.default_pattern = rel(h + 4);
        p += 8;
    }
    g.num_params = rd16(p);
    g.num_requirements = rd16(p + 2);
    g.num_key_arguments = rd16(p + 4);
    g.gflags = rd16(p + 6);
    p += 8;
    for i in 0..g.num_params as u64 {
        g.params.push(rd8(p + i));
    }
    p += (g.num_params as u64 + 3) & !3;
    for _ in 0..g.num_requirements {
        g.requirements.push(read_requirement(p));
        p += 12;
    }
    if g.has_type_packs() {
        let npacks = rd16(p);
        g.num_shape_classes = rd16(p + 2);
        p += 4;
        for _ in 0..npacks {
            g.packs.push(PackShape { kind: rd16(p), index: rd16(p + 2), shape_class: rd16(p + 4) });
            p += 8;
        }
    }
    if g.has_conditional_inverted() {
        // ConditionalInvertibleProtocolSet (u16), then per set protocol a u16 count
        // (cumulative requirement counts), padded to 4, then the requirements.
        let set = rd16(p);
        p += 2;
        let n = set.count_ones() as u64;
        let mut total = 0u64;
        for i in 0..n {
            total = rd16(p + 2 * i) as u64;
        }
        p += 2 * n;
        p = (p + 3) & !3;
        p += 12 * total;
    }
    if g.has_values() {
        g.num_values = rd32(p);
        p += 4 + 4 * g.num_values as u64;
    }
    g.end = p;
    Some(g)
}

/// Number of words a generic argument vector occupies (key arguments).
pub fn num_key_arguments(d: u64) -> usize {
    generics(d).map(|g| g.num_key_arguments as usize).unwrap_or(0)
}

/// Start of the type-specific trailing objects after the generic context.
fn after_generics(d: u64) -> u64 {
    if let Some(g) = generics(d) {
        return g.end;
    }
    match kind(d) {
        CK_STRUCT | CK_ENUM => d + 28,
        CK_CLASS => d + 44,
        CK_EXTENSION => d + 12,
        CK_ANONYMOUS | CK_OPAQUE => d + 8,
        _ => d + 8,
    }
}

/// Classes: the resilient superclass reference (follows the generic context).
pub fn class_resilient_superclass(d: u64) -> u64 {
    if kind(d) != CK_CLASS || !class_has_resilient_superclass(d) {
        return 0;
    }
    rel(after_generics(d))
}

/// SingletonMetadataInitialization or ForeignMetadataInitialization record address.
pub fn metadata_init_record(d: u64) -> u64 {
    let mut p = after_generics(d);
    if kind(d) == CK_CLASS && class_has_resilient_superclass(d) {
        p += 4;
    }
    p
}
fn after_metadata_init(d: u64) -> u64 {
    let p = metadata_init_record(d);
    match metadata_init_kind(d) {
        INIT_FOREIGN => p + 4,
        INIT_SINGLETON => p + 12,
        _ => p,
    }
}

/// Singleton initialization: (cache, incomplete metadata or resilient pattern, completion fn).
pub fn singleton_init(d: u64) -> Option<(u64, u64, u64)> {
    if metadata_init_kind(d) != INIT_SINGLETON {
        return None;
    }
    let p = metadata_init_record(d);
    Some((rel(p), rel(p + 4), rel(p + 8)))
}
pub fn foreign_init_completion(d: u64) -> u64 {
    if metadata_init_kind(d) != INIT_FOREIGN {
        return 0;
    }
    rel(metadata_init_record(d))
}

/// Classes: (vtable offset in words, method descriptors (address, count)).
pub fn class_vtable(d: u64) -> Option<(u32, u64, u32)> {
    if kind(d) != CK_CLASS || !class_has_vtable(d) {
        return None;
    }
    let p = after_metadata_init(d);
    Some((rd32(p), p + 8, rd32(p + 4)))
}
/// Method descriptor: flags (kind low 4 bits, instance 0x10, dynamic 0x20, async 0x40), impl.
pub fn method_impl(md_addr: u64) -> u64 {
    rel(md_addr + 4)
}
pub fn method_flags(md_addr: u64) -> u32 {
    rd32(md_addr)
}

/// Classes: override table entries (class descriptor, method descriptor, impl).
pub fn class_overrides(d: u64) -> Vec<(u64, u64, u64)> {
    if kind(d) != CK_CLASS || !class_has_override_table(d) {
        return Vec::new();
    }
    let mut p = after_metadata_init(d);
    if let Some((_, _, n)) = class_vtable(d) {
        p += 8 + 8 * n as u64;
    }
    let n = rd32(p);
    p += 4;
    (0..n as u64)
        .map(|i| {
            let e = p + 12 * i;
            (rel_indirectable(e), rel_indirectable(e + 4), rel(e + 8))
        })
        .collect()
}

/// Canonical prespecialized metadata listed in a generic type descriptor.
pub fn prespecializations(d: u64) -> Vec<u64> {
    if !is_generic(d) || !has_prespecializations_or_singleton_ptr(d) || !is_type(d) {
        return Vec::new();
    }
    let mut p = after_metadata_init(d);
    if kind(d) == CK_CLASS {
        if let Some((_, _, n)) = class_vtable(d) {
            p += 8 + 8 * n as u64;
        }
        if class_has_override_table(d) {
            let n = rd32(p);
            p += 4 + 12 * n as u64;
        }
        if class_has_resilient_superclass(d) && class_extra_flags(d) & 1 != 0 {
            p += 4; // ObjC resilient class stub
        }
    }
    let n = rd32(p);
    p += 4;
    (0..n as u64).map(|i| rel(p + 4 * i)).collect()
}

/// Full chain of parents (innermost first), stopping at the module.
pub fn parents(d: u64) -> Vec<u64> {
    let mut v = Vec::new();
    let mut c = parent(d);
    let mut guard = 0;
    while c != 0 && guard < 64 {
        v.push(c);
        c = parent(c);
        guard += 1;
    }
    v
}

pub fn module_of(d: u64) -> u64 {
    let mut c = d;
    let mut guard = 0;
    while c != 0 && kind(c) != CK_MODULE && guard < 64 {
        c = parent(c);
        guard += 1;
    }
    c
}

/// Total number of generic params including those of parent contexts (the
/// descriptor's NumParams already counts every level).
pub fn num_generic_params(d: u64) -> usize {
    generics(d).map(|g| g.num_params as usize).unwrap_or(0)
}

/// Fully-qualified dotted name ("Swift.Array", "Sketch.Document.Layer").
pub fn qualified_name(d: u64) -> String {
    let mut parts = Vec::new();
    let mut c = d;
    let mut guard = 0;
    while c != 0 && guard < 64 {
        match kind(c) {
            CK_MODULE | CK_PROTOCOL | CK_CLASS | CK_STRUCT | CK_ENUM => parts.push(name(c)),
            CK_EXTENSION => {
                // extension of a type: the name continues with the extended type
                let m = rel(c + 8);
                if let Some(ext) = super::demangle::context_descriptor_of_mangled(m, c) {
                    let q = qualified_name(ext);
                    parts.push(q);
                    break;
                }
            }
            _ => {}
        }
        c = parent(c);
        guard += 1;
    }
    parts.reverse();
    parts.join(".")
}

// ---------------------------------------------------------------- protocols

pub fn protocol_num_requirements_in_signature(p: u64) -> u32 {
    rd32(p + 12)
}
pub fn protocol_num_requirements(p: u64) -> u32 {
    rd32(p + 16)
}
pub fn protocol_assoc_type_names(p: u64) -> String {
    super::abi::cstr(rel(p + 20))
}
pub fn protocol_requirement_signature(p: u64) -> Vec<Requirement> {
    let n = protocol_num_requirements_in_signature(p);
    (0..n as u64).map(|i| read_requirement(p + 24 + 12 * i)).collect()
}
pub fn protocol_requirements_start(p: u64) -> u64 {
    p + 24 + 12 * protocol_num_requirements_in_signature(p) as u64
}
/// "Protocol requirements base descriptor" (`...TL`): one slot before the first requirement, so that
/// the distance to a requirement is its offset in a witness table (whose word 0 is the header).
pub fn protocol_requirements_base(p: u64) -> u64 {
    protocol_requirements_start(p) - 8
}
/// ProtocolContextDescriptorFlags: bit 0 HasClassConstraint (0 = class), bit 1 IsResilient,
/// bits 2-7 special protocol.
pub fn protocol_is_class_bound(p: u64) -> bool {
    kind_flags(p) & 1 == 0
}
pub fn protocol_is_resilient(p: u64) -> bool {
    kind_flags(p) & 2 != 0
}
pub fn protocol_special(p: u64) -> u32 {
    (kind_flags(p) >> 2) & 0x3f
}

pub const PR_BASE_PROTOCOL: u32 = 0;
pub const PR_METHOD: u32 = 1;
pub const PR_INIT: u32 = 2;
pub const PR_GETTER: u32 = 3;
pub const PR_SETTER: u32 = 4;
pub const PR_READ_COROUTINE: u32 = 5;
pub const PR_MODIFY_COROUTINE: u32 = 6;
pub const PR_ASSOC_TYPE: u32 = 7;
pub const PR_ASSOC_CONFORMANCE: u32 = 8;

pub fn requirement_kind(req: u64) -> u32 {
    rd32(req) & 0xf
}
pub fn requirement_default_impl(req: u64) -> u64 {
    rel(req + 4)
}

// ---------------------------------------------------------------- field descriptors

#[derive(Clone, Debug)]
pub struct FieldRecord {
    pub flags: u32,
    pub mangled_type: u64,
    pub name: String,
}

/// FieldDescriptor: MangledTypeName, Superclass, Kind u16, FieldRecordSize u16, NumFields u32, records.
pub fn field_records(fd: u64) -> Vec<FieldRecord> {
    if fd == 0 {
        return Vec::new();
    }
    let rsize = rd16(fd + 10) as u64;
    let n = rd32(fd + 12) as u64;
    let mut v = Vec::new();
    for i in 0..n {
        let r = fd + 16 + i * rsize.max(12);
        v.push(FieldRecord { flags: rd32(r), mangled_type: rel(r + 4), name: super::abi::cstr(rel(r + 8)) });
    }
    v
}
pub fn field_descriptor_kind(fd: u64) -> u16 {
    rd16(fd + 8)
}
