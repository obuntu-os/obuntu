//! Generic types this runtime defines, described the way the compiler does: type parameters plus
//! the protocol requirements on them. A generic type's metadata holds its *key arguments* (every
//! type argument, then the witness table of every requirement), and a struct's field offsets come
//! after those, so app code only finds the fields when the requirements are declared.

use super::abi::{rd32, rd64, wr16, wr32, wr8};
use super::{arena, conformance, desc, generic, metadata, sections, stdlib};

/// `T: P` requirements: `(parameter index, protocol descriptor)`, in canonical order.
pub type Reqs = [(u16, u64)];

/// Mangled name of generic parameter `i` of the outermost level.
fn param_name(i: u16) -> u64 {
    arena::cstr(match i {
        0 => "x",
        1 => "q_",
        2 => "q0_",
        3 => "q1_",
        4 => "q2_",
        5 => "q3_",
        _ => super::abi::fatal("a runtime generic type has more than six parameters"),
    })
}

/// Writes the generic context (`{ params, requirements, key arguments }`, parameter flags,
/// requirement records) at `at`.
fn write_context(at: u64, params: u16, reqs: &Reqs) {
    wr16(at, params);
    wr16(at + 2, reqs.len() as u16);
    wr16(at + 4, params + reqs.len() as u16);
    wr16(at + 6, 0);
    for i in 0..params as u64 {
        wr8(at + 8 + i, desc::GP_HAS_KEY | desc::GP_KIND_TYPE);
    }
    let mut r = at + 8 + ((params as u64 + 3) & !3);
    for &(p, proto) in reqs {
        wr32(r, 0x80 | desc::RK_PROTOCOL);
        arena::set_rel(r + 4, param_name(p));
        arena::set_rel_indirect(r + 8, proto);
        r += 12;
    }
}
fn context_size(params: u16, reqs: &Reqs) -> usize {
    8 + ((params as usize + 3) & !3) + 12 * reqs.len()
}

/// Descriptor of `parent.name<params...> where reqs`; `comp` completes each metadata (fields go
/// at word `2 + key arguments`).
pub fn struct_desc(parent: u64, name: &str, params: u16, reqs: &Reqs, num_fields: u32, comp: u64) -> u64 {
    let key = params + reqs.len() as u16;
    let pat = arena::alloc(24, 8);
    arena::set_rel(pat, 0);
    arena::set_rel(pat + 4, comp);
    wr32(pat + 8, 1); // has extra data
    arena::set_rel_indirect(pat + 12, metadata::builtins().empty_tuple);
    wr16(pat + 16, 2 + key);
    wr16(pat + 18, num_fields.div_ceil(2).max(1) as u16);
    let d = arena::alloc(36 + context_size(params, reqs), 8);
    wr32(d, desc::CK_STRUCT | 0x80 | 0x40);
    arena::set_rel(d + 4, parent);
    arena::set_rel(d + 8, arena::cstr(name));
    arena::set_rel(d + 12, 0);
    arena::set_rel(d + 16, 0);
    wr32(d + 20, num_fields);
    wr32(d + 24, 2 + key as u32);
    arena::set_rel(d + 28, arena::alloc(128, 8));
    arena::set_rel(d + 32, pat);
    write_context(d + 36, params, reqs);
    sections::register_type_descriptor(d);
    d
}

/// Descriptor of a generic class deriving from Swift's root class.
pub fn class_desc(parent: u64, name: &str, params: u16, reqs: &Reqs) -> u64 {
    let pat = arena::alloc(32, 8);
    let d = arena::alloc(52 + context_size(params, reqs), 8);
    wr32(d, desc::CK_CLASS | 0x80 | 0x40);
    arena::set_rel(d + 4, parent);
    arena::set_rel(d + 8, arena::cstr(name));
    wr32(d + 24, 2); // negative size in words
    wr32(d + 28, 10 + params as u32 + reqs.len() as u32); // positive size in words
    arena::set_rel(d + 44, arena::alloc(128, 8));
    arena::set_rel(d + 48, pat);
    write_context(d + 52, params, reqs);
    sections::register_type_descriptor(d);
    d
}

/// The key arguments of `d` for `types`: the types, then the table each requirement needs.
/// `given` holds the tables the app passed (empty when the runtime asks by itself): a conformance
/// only the app knows becomes known here.
pub fn key_arguments(d: u64, types: &[u64], given: &[u64]) -> Vec<u64> {
    let mut args = types.to_vec();
    if let Some(g) = desc::generics(d) {
        let reqs = g.requirements.iter().filter(|r| r.kind() == desc::RK_PROTOCOL && r.has_key_argument());
        for (i, req) in reqs.enumerate() {
            let subject = super::demangle::resolve_mangled_type(req.param, 0, d, types.as_ptr() as u64);
            let proto = req.protocol().0;
            let mut wt = conformance::swift_conformsToProtocol2(subject, proto);
            if wt == 0 {
                if let Some(&w) = given.get(i).filter(|&&w| w >= 0x1000) {
                    conformance::register_direct_conformance(subject, proto, w);
                    wt = w;
                }
            }
            args.push(wt);
        }
    }
    args
}

/// Complete metadata of `d<types...>`.
pub fn instantiate(d: u64, types: &[u64]) -> u64 {
    let args = key_arguments(d, types, &[]);
    generic::swift_getGenericMetadata(metadata::STATE_COMPLETE, args.as_ptr() as u64, d).value
}

/// Body of a metadata accessor: up to three key arguments come in registers, more by address.
pub fn access(req: u64, d: u64, regs: [u64; 3]) -> metadata::MetadataResponse {
    let g = desc::generics(d);
    let (params, key) = g.map(|g| (g.num_params as usize, g.num_key_arguments as usize)).unwrap_or((0, 0));
    let all: Vec<u64> = if key <= 3 { regs[..key].to_vec() } else { (0..key as u64).map(|i| rd64(regs[0] + 8 * i)).collect() };
    let args = key_arguments(d, &all[..params], &all[params..]);
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, d)
}

/// Offset of stored property `i` of a struct type.
pub fn field_offset(md: u64, i: u64) -> u64 {
    let word = desc::struct_field_offset_vector_offset(rd64(md + 8)) as u64;
    rd32(md + 8 * word + 4 * i) as u64
}

/// Requirements of the generic structs built through `stdlib::make_generic_struct_desc`, which
/// are declared there by their number of key arguments.
pub fn requirements_of(module: &str, name: &str) -> Vec<(u16, u64)> {
    use super::swiftui;
    let ui = |n: &str| super::protocols::protocol_descriptor("SwiftUI", n);
    match (module, name) {
        ("Swift", "EnumeratedSequence" | "EnumeratedSequence.Iterator") => vec![(0, stdlib::proto_sequence())],
        ("Swift", "Zip2Sequence" | "Zip2Sequence.Iterator") => vec![(0, stdlib::proto_sequence()), (1, stdlib::proto_sequence())],
        ("Swift", "IndexingIterator") => vec![(0, stdlib::proto_collection())],
        ("Swift", "IteratorSequence") => vec![(0, stdlib::proto_iterator())],
        ("Swift", "PartialRangeFrom" | "PartialRangeUpTo" | "Range" | "ClosedRange") => vec![(0, stdlib::proto_comparable())],
        ("SwiftUI", "HStack" | "VStack" | "ZStack" | "_OverlayModifier" | "_BackgroundModifier") => vec![(0, swiftui::proto_view())],
        ("SwiftUI", "_ShapeView") => vec![(0, swiftui::proto_shape()), (1, ui("ShapeStyle"))],
        ("SwiftUI", "_InsettableBackgroundShapeModifier") => {
            vec![(0, ui("ShapeStyle")), (1, ui("InsettableShape"))]
        }
        ("SwiftUI", "_BackgroundStyleModifier" | "_ForegroundStyleModifier") => vec![(0, ui("ShapeStyle"))],
        ("SwiftUI", "ObservedObject" | "ObservedObject.Wrapper" | "StateObject") => {
            vec![(0, super::protocols::protocol_descriptor("Combine", "ObservableObject"))]
        }
        ("SwiftUI", "_ClipEffect") => vec![(0, swiftui::proto_shape())],
        ("SwiftUI", "_VariadicView.Tree") => vec![(0, ui("_VariadicView_Root"))],
        _ => Vec::new(),
    }
}
