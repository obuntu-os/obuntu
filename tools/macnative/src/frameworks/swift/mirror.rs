//! Swift reflection (`Swift.Mirror`, `swift_reflectionMirror_*`, `swift_EnumCaseName`).
//!
//! Uses real Swift type metadata and field descriptors (`desc::fields`,
//! `desc::field_records`, `demangle::resolve_mangled_type`) to enumerate stored
//! properties of structs, classes (with superclass mirrors), tuples, optionals,
//! enums, and arrays.

#![allow(non_snake_case, dead_code)]

use super::abi::{self, rd32, rd64, wr64, Frame};
use super::{demangle, desc, generic, heap, interop, metadata, sequence, stdlib};
use std::collections::HashMap;
use std::ffi::c_char;
use std::sync::{Mutex, OnceLock};

// ---------------------------------------------------------------- Mirror box & metadata

/// Layout of `_MirrorBox` (Swift refcounted class):
///   +0  isa
///   +8  refCounts
///   +16 subject_type: u64
///   +24 superclass_mirror: u64 (0 = nil, else retained _MirrorBox)
///   +32 children_array: u64 (retained Swift Array<(label: String?, value: Any)> storage)
///   +40 display_style: u8 (0..7 = DisplayStyle case, 0xff = nil)
const MB_SUBJECT: u64 = 16;
const MB_SUPER: u64 = 24;
const MB_CHILDREN: u64 = 32;
const MB_STYLE: u64 = 40;
const MB_SIZE: usize = 48;

extern "C" fn body_mirror_box_destroy(f: &mut Frame) {
    let b = f.self_;
    if b == 0 {
        return;
    }
    let sup = rd64(b + MB_SUPER);
    if sup != 0 {
        heap::swift_release(sup);
    }
    let ch = rd64(b + MB_CHILDREN);
    if ch != 0 && ch != stdlib::empty_array_storage() {
        heap::swift_bridgeObjectRelease(ch);
    }
    heap::swift_deallocObject(b, MB_SIZE, 7);
}
crate::swift_entry!(obuntu_mirror_box_destroy, body_mirror_box_destroy);

fn mirror_box_class() -> u64 {
    static C: OnceLock<(u64, u64)> = OnceLock::new();
    C.get_or_init(|| {
        stdlib::make_class_type("Swift", "_MirrorBox", MB_SIZE as u32, crate::entry_addr!(obuntu_mirror_box_destroy))
    })
    .1
}

/// Resilient `Swift.Mirror` struct metadata: 8-byte native reference to `_MirrorBox`,
/// so `Optional<Mirror>` uses extra inhabitants (`0 == nil`) automatically.
fn t_mirror() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("Swift", "Mirror", false, metadata::builtins().native))
}

extern "C" fn ma_mirror(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: t_mirror().1, state: metadata::STATE_COMPLETE }
}

/// Tuple metadata for `Mirror.Child = (label: String?, value: Any)` (48 bytes).
fn md_mirror_child() -> u64 {
    static M: OnceLock<u64> = OnceLock::new();
    *M.get_or_init(|| {
        let opt_str = stdlib::md_optional(stdlib::md_string());
        let any_md = metadata::any_metadata();
        metadata::tuple_metadata(&[opt_str, any_md], 0)
    })
}

/// Copy a value of type `ty` at `src` into a 32-byte `Any` existential at `dst`.
fn init_any_copy(dst: u64, ty: u64, src: u64) {
    wr64(dst, 0);
    wr64(dst + 8, 0);
    wr64(dst + 16, 0);
    wr64(dst + 24, ty);
    if ty == 0 || src == 0 {
        return;
    }
    if metadata::kind(ty) == metadata::K_EXISTENTIAL && metadata::existential_repr(ty) == metadata::ExRepr::Opaque {
        // Unwrap nested `Any` so Mirror children hold the concrete dynamic value.
        let inner_ty = rd64(src + 24);
        if inner_ty != 0 {
            let inner_ptr = metadata::project_buffer(inner_ty, src);
            init_any_copy(dst, inner_ty, inner_ptr);
            return;
        }
    }
    let val_dst = metadata::allocate_buffer(ty, dst);
    metadata::vwt_init_with_copy(ty, val_dst, src);
}

/// Write a `Mirror.Child = (label: String?, value: Any)` tuple at `dst`.
fn write_child_tuple(dst: u64, label: Option<&str>, val_ty: u64, val_ptr: u64) {
    let str_md = stdlib::md_string();
    match label {
        Some(s) => {
            let (w0, w1) = stdlib::rust_to_string(s);
            wr64(dst, w0);
            wr64(dst + 8, w1);
            metadata::vwt_store_tag_sp(str_md, dst, 0, 1);
        }
        None => {
            wr64(dst, 0);
            wr64(dst + 8, 0);
            metadata::vwt_store_tag_sp(str_md, dst, 1, 1);
        }
    }
    init_any_copy(dst + 16, val_ty, val_ptr);
}

/// Normalize `(value_ptr, ty)` by unwrapping `Any` existentials and resolving
/// dynamic class metadata from the object's `isa`.
fn normalize_value(val_ptr: u64, ty: u64) -> (u64, u64) {
    if val_ptr == 0 || ty == 0 {
        return (val_ptr, ty);
    }
    let mut ptr = val_ptr;
    let mut cur = ty;
    for _ in 0..8 {
        match metadata::kind(cur) {
            metadata::K_EXISTENTIAL => match metadata::existential_repr(cur) {
                metadata::ExRepr::Opaque => {
                    let dyn_ty = rd64(ptr + 24);
                    if dyn_ty < 0x10000 {
                        break;
                    }
                    ptr = metadata::project_buffer(dyn_ty, ptr);
                    cur = dyn_ty;
                }
                metadata::ExRepr::Class => {
                    let obj = rd64(ptr);
                    if obj >= 0x10000 && (obj & heap::OBJC_TAG_BITS) == 0 {
                        let isa = rd64(obj);
                        if isa >= 0x10000 {
                            cur = isa;
                        }
                    }
                    break;
                }
                metadata::ExRepr::Error => break,
            },
            metadata::K_CLASS => {
                let obj = rd64(ptr);
                if obj >= 0x10000 && (obj & heap::OBJC_TAG_BITS) == 0 {
                    let isa = rd64(obj);
                    if isa >= 0x10000 && metadata::is_class_kind(isa) {
                        cur = isa;
                    }
                }
                break;
            }
            _ => break,
        }
    }
    (ptr, cur)
}

struct ChildEntry {
    label: Option<String>,
    ty: u64,
    ptr: u64,
}

fn reflect_fields(val_ptr: u64, ty: u64) -> (Vec<ChildEntry>, u8) {
    if val_ptr == 0 || ty < 0x10000 {
        return (Vec::new(), 0xff);
    }
    match metadata::kind(ty) {
        metadata::K_STRUCT => {
            let d = rd64(ty + 8);
            if d == stdlib::desc_array() || d == stdlib::desc_contiguous_array() {
                let arr = rd64(val_ptr);
                let elem_ty = rd64(generic::generic_args_ptr(ty));
                let cnt = stdlib::array_count_of(arr);
                let mut out = Vec::new();
                if cnt > 0 && !heap::bridge_is_objc(arr) && elem_ty != 0 {
                    let p = heap::bridge_pointer(arr);
                    let base = stdlib::array_storage_elems(p, elem_ty);
                    let stride = metadata::stride_of(elem_ty) as u64;
                    for i in 0..cnt as u64 {
                        out.push(ChildEntry { label: None, ty: elem_ty, ptr: base + i * stride });
                    }
                }
                return (out, 5); // .collection
            }
            if d < 0x10000 {
                return (Vec::new(), 0);
            }
            let fd = desc::fields(d);
            let recs = desc::field_records(fd);
            let fov = desc::struct_field_offset_vector_offset(d) as u64;
            if recs.is_empty() || fov == 0 {
                return (Vec::new(), 0);
            }
            let ga = generic::generic_args_ptr(ty);
            let mut out = Vec::with_capacity(recs.len());
            for (i, r) in recs.iter().enumerate() {
                let off = rd32(ty + fov * 8 + (i as u64) * 4) as u64;
                let fty = if r.mangled_type != 0 {
                    demangle::resolve_mangled_type(r.mangled_type, demangle::mangled_name_len(r.mangled_type), d, ga)
                } else {
                    0
                };
                if fty != 0 {
                    let lbl = if r.name.is_empty() { None } else { Some(r.name.clone()) };
                    out.push(ChildEntry { label: lbl, ty: fty, ptr: val_ptr + off });
                }
            }
            (out, 0) // .struct
        }
        metadata::K_CLASS => {
            let obj = rd64(val_ptr);
            if obj < 0x10000 || (obj & heap::OBJC_TAG_BITS) != 0 {
                return (Vec::new(), 1);
            }
            let d = generic::descriptor_of(ty);
            if d < 0x10000 || !desc::is_type(d) {
                return (Vec::new(), 1);
            }
            let fd = desc::fields(d);
            let recs = desc::field_records(fd);
            let fov = desc::class_field_offset_vector_offset_raw(d) as u64;
            if recs.is_empty() || fov == 0 {
                return (Vec::new(), 1);
            }
            let ga = generic::generic_args_ptr(ty);
            let mut out = Vec::with_capacity(recs.len());
            for (i, r) in recs.iter().enumerate() {
                let off = rd64(ty + (fov + i as u64) * 8);
                if off < 16 || off > 65536 {
                    continue;
                }
                let fty = if r.mangled_type != 0 {
                    demangle::resolve_mangled_type(r.mangled_type, demangle::mangled_name_len(r.mangled_type), d, ga)
                } else {
                    0
                };
                if fty != 0 {
                    let lbl = if r.name.is_empty() { None } else { Some(r.name.clone()) };
                    out.push(ChildEntry { label: lbl, ty: fty, ptr: obj + off });
                }
            }
            (out, 1) // .class
        }
        metadata::K_TUPLE => {
            let n = rd64(ty + 8) as usize;
            let labels_cstr = abi::cstr(rd64(ty + 16));
            let labels: Vec<&str> = if labels_cstr.is_empty() { Vec::new() } else { labels_cstr.split(' ').collect() };
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let ety = rd64(ty + 24 + (i as u64) * 16);
                let eoff = rd64(ty + 24 + (i as u64) * 16 + 8);
                let lbl = labels.get(i).and_then(|s| if s.is_empty() { None } else { Some((*s).to_string()) });
                out.push(ChildEntry { label: lbl, ty: ety, ptr: val_ptr + eoff });
            }
            (out, 3) // .tuple
        }
        metadata::K_OPTIONAL => {
            let wrapped = rd64(generic::generic_args_ptr(ty));
            if wrapped != 0 && metadata::vwt_get_tag_sp(wrapped, val_ptr, 1) == 0 {
                (vec![ChildEntry { label: Some("some".to_string()), ty: wrapped, ptr: val_ptr }], 4)
            } else {
                (Vec::new(), 4)
            }
        }
        metadata::K_ENUM => {
            let d = rd64(ty + 8);
            if d < 0x10000 {
                return (Vec::new(), 2);
            }
            let tag = metadata::vwt_get_enum_tag(ty, val_ptr) as usize;
            let num_payload = desc::enum_num_payload_cases(d) as usize;
            let recs = desc::field_records(desc::fields(d));
            if tag < num_payload && tag < recs.len() {
                let r = &recs[tag];
                let ga = generic::generic_args_ptr(ty);
                let fty = if r.mangled_type != 0 {
                    demangle::resolve_mangled_type(r.mangled_type, demangle::mangled_name_len(r.mangled_type), d, ga)
                } else {
                    0
                };
                if fty != 0 {
                    let lbl = if r.name.is_empty() { None } else { Some(r.name.clone()) };
                    return (vec![ChildEntry { label: lbl, ty: fty, ptr: val_ptr }], 2);
                }
            }
            (Vec::new(), 2) // .enum
        }
        _ => (Vec::new(), 0xff),
    }
}

fn build_mirror_box(val_ptr: u64, ty: u64, depth: usize) -> u64 {
    let (ptr, norm_ty) = normalize_value(val_ptr, ty);
    let (entries, style) = reflect_fields(ptr, norm_ty);
    let child_md = md_mirror_child();
    let stride = metadata::stride_of(child_md) as u64;
    let arr = if entries.is_empty() {
        stdlib::empty_array_storage()
    } else {
        let (storage, elems) = stdlib::alloc_array_storage(child_md, entries.len(), entries.len());
        for (i, e) in entries.iter().enumerate() {
            write_child_tuple(elems + (i as u64) * stride, e.label.as_deref(), e.ty, e.ptr);
        }
        storage
    };
    let super_box = if depth < 16 && norm_ty >= 0x10000 && metadata::is_class_kind(norm_ty) {
        let sup_ty = rd64(norm_ty + 8);
        if sup_ty >= 0x10000
            && sup_ty != interop::swift_object_class()
            && sup_ty != crate::frameworks::objc::class_by_name("NSObject")
            && generic::descriptor_of(sup_ty) >= 0x10000
        {
            build_mirror_box_at_class(ptr, sup_ty, depth + 1)
        } else {
            0
        }
    } else {
        0
    };
    let b = heap::swift_allocObject(mirror_box_class(), MB_SIZE, 7);
    wr64(b + MB_SUBJECT, norm_ty);
    wr64(b + MB_SUPER, super_box);
    wr64(b + MB_CHILDREN, arr);
    abi::wr8(b + MB_STYLE, style);
    b
}

fn build_mirror_box_at_class(val_ptr: u64, cls_ty: u64, depth: usize) -> u64 {
    let (entries, style) = reflect_fields(val_ptr, cls_ty);
    let child_md = md_mirror_child();
    let stride = metadata::stride_of(child_md) as u64;
    let arr = if entries.is_empty() {
        stdlib::empty_array_storage()
    } else {
        let (storage, elems) = stdlib::alloc_array_storage(child_md, entries.len(), entries.len());
        for (i, e) in entries.iter().enumerate() {
            write_child_tuple(elems + (i as u64) * stride, e.label.as_deref(), e.ty, e.ptr);
        }
        storage
    };
    let super_box = if depth < 16 {
        let sup_ty = rd64(cls_ty + 8);
        if sup_ty >= 0x10000
            && sup_ty != interop::swift_object_class()
            && sup_ty != crate::frameworks::objc::class_by_name("NSObject")
            && generic::descriptor_of(sup_ty) >= 0x10000
        {
            build_mirror_box_at_class(val_ptr, sup_ty, depth + 1)
        } else {
            0
        }
    } else {
        0
    };
    let b = heap::swift_allocObject(mirror_box_class(), MB_SIZE, 7);
    wr64(b + MB_SUBJECT, cls_ty);
    wr64(b + MB_SUPER, super_box);
    wr64(b + MB_CHILDREN, arr);
    abi::wr8(b + MB_STYLE, style);
    b
}

// ---------------------------------------------------------------- Swift.Mirror entry points

// Mirror.init(reflecting subject: Any)  (x0 = &subject: Any, x8 = &out: Mirror)
extern "C" fn body_mirror_reflecting(f: &mut Frame) {
    let subj_ptr = f.arg(0);
    let b = build_mirror_box(subj_ptr, metadata::any_metadata(), 0);
    if f.indirect != 0 {
        wr64(f.indirect, b);
    }
    f.ret1(b);
}
crate::swift_entry!(obuntu_mirror_reflecting, body_mirror_reflecting);

// Mirror.children.getter -> AnyCollection<(label: String?, value: Any)>
extern "C" fn body_mirror_children(f: &mut Frame) {
    let b = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let arr = if b >= 0x10000 { rd64(b + MB_CHILDREN) } else { stdlib::empty_array_storage() };
    if arr != 0 && arr != stdlib::empty_array_storage() {
        heap::swift_bridgeObjectRetain(arr);
    }
    let box_obj = sequence::new_box(arr, md_mirror_child());
    f.ret1(box_obj);
}
crate::swift_entry!(obuntu_mirror_children, body_mirror_children);

// Mirror.subjectType.getter -> Any.Type
extern "C" fn body_mirror_subject_type(f: &mut Frame) {
    let b = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let ty = if b >= 0x10000 { rd64(b + MB_SUBJECT) } else { metadata::any_metadata() };
    f.ret1(ty);
}
crate::swift_entry!(obuntu_mirror_subject_type, body_mirror_subject_type);

// Mirror.superclassMirror.getter -> Mirror?
extern "C" fn body_mirror_superclass(f: &mut Frame) {
    let b = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let sup = if b >= 0x10000 { rd64(b + MB_SUPER) } else { 0 };
    if sup != 0 {
        heap::swift_retain(sup);
    }
    if f.indirect != 0 {
        wr64(f.indirect, sup);
    }
    f.ret1(sup);
}
crate::swift_entry!(obuntu_mirror_superclass, body_mirror_superclass);

// Mirror.init(_:children:displayStyle:ancestorRepresentation:)  (KeyValuePairs<String, Any>)
extern "C" fn body_mirror_init_kv(f: &mut Frame) {
    // x0 = &subject, x1 = KeyValuePairs storage (Array<(String, Any)>), x2 = displayStyle?, x3 = ancestorRepr, x4 = Subject.Type
    let subj_ty = f.arg(4);
    let b = heap::swift_allocObject(mirror_box_class(), MB_SIZE, 7);
    wr64(b + MB_SUBJECT, subj_ty);
    wr64(b + MB_SUPER, 0);
    wr64(b + MB_CHILDREN, stdlib::empty_array_storage());
    abi::wr8(b + MB_STYLE, 0xff);
    if f.indirect != 0 {
        wr64(f.indirect, b);
    }
    f.ret1(b);
}
crate::swift_entry!(obuntu_mirror_init_kv, body_mirror_init_kv);

// Optional.customMirror.getter -> Mirror
extern "C" fn body_optional_custom_mirror(f: &mut Frame) {
    let elem_ty = f.arg(0);
    let opt_md = if elem_ty != 0 { stdlib::md_optional(elem_ty) } else { 0 };
    let b = build_mirror_box(f.self_, opt_md, 0);
    if f.indirect != 0 {
        wr64(f.indirect, b);
    }
    f.ret1(b);
}
crate::swift_entry!(obuntu_optional_custom_mirror, body_optional_custom_mirror);

// ---------------------------------------------------------------- C runtime reflection entry points

fn leaked_cstr(s: &str) -> *const c_char {
    static POOL: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
    let mut g = POOL.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    if let Some(&p) = g.get(s) {
        return p as *const c_char;
    }
    let p = abi::leak_cstr(s) as usize;
    g.insert(s.to_string(), p);
    p as *const c_char
}

pub extern "C" fn swift_reflectionMirror_normalizedType(val_ptr: u64, ty: u64, _t: u64) -> u64 {
    normalize_value(val_ptr, ty).1
}

pub extern "C" fn swift_reflectionMirror_count(val_ptr: u64, ty: u64, _t: u64) -> isize {
    let (ptr, norm) = normalize_value(val_ptr, ty);
    reflect_fields(ptr, norm).0.len() as isize
}

// SWIFT_CC(swift) AnyReturn swift_reflectionMirror_subscript(
//     intptr_t i, const char **outName, void (**outFreeFunc)(const char *),
//     OpaqueValue *value, const Metadata *type, const Metadata *T)
extern "C" fn body_reflection_subscript(f: &mut Frame) {
    let i = f.arg(0) as usize;
    let out_name = f.arg(1);
    let out_free = f.arg(2);
    let val_ptr = f.arg(3);
    let ty = f.arg(4);
    let out_any = f.indirect;
    let (ptr, norm) = normalize_value(val_ptr, ty);
    let (entries, _) = reflect_fields(ptr, norm);
    if let Some(e) = entries.get(i) {
        if out_name != 0 {
            wr64(out_name, e.label.as_deref().map(|s| leaked_cstr(s) as u64).unwrap_or(0));
        }
        if out_free != 0 {
            wr64(out_free, 0);
        }
        if out_any != 0 {
            init_any_copy(out_any, e.ty, e.ptr);
        }
    } else {
        if out_name != 0 { wr64(out_name, 0); }
        if out_free != 0 { wr64(out_free, 0); }
        if out_any != 0 {
            wr64(out_any, 0);
            wr64(out_any + 8, 0);
            wr64(out_any + 16, 0);
            wr64(out_any + 24, metadata::tuple_metadata(&[], 0));
        }
    }
}
crate::swift_entry!(obuntu_reflection_mirror_subscript, body_reflection_subscript);

fn recursive_field_list(ty: u64) -> Vec<(String, u64, bool)> {
    if ty < 0x10000 {
        return Vec::new();
    }
    match metadata::kind(ty) {
        metadata::K_STRUCT | metadata::K_ENUM => {
            let d = rd64(ty + 8);
            if d < 0x10000 {
                return Vec::new();
            }
            let recs = desc::field_records(desc::fields(d));
            let ga = generic::generic_args_ptr(ty);
            recs.iter()
                .map(|r| {
                    let fty = if r.mangled_type != 0 {
                        demangle::resolve_mangled_type(r.mangled_type, demangle::mangled_name_len(r.mangled_type), d, ga)
                    } else {
                        0
                    };
                    (r.name.clone(), fty, (r.flags & 2) != 0)
                })
                .collect()
        }
        metadata::K_CLASS => {
            let mut out = Vec::new();
            let sup = rd64(ty + 8);
            if sup >= 0x10000
                && sup != interop::swift_object_class()
                && sup != crate::frameworks::objc::class_by_name("NSObject")
                && generic::descriptor_of(sup) >= 0x10000
            {
                out.extend(recursive_field_list(sup));
            }
            let d = generic::descriptor_of(ty);
            if d >= 0x10000 && desc::is_type(d) {
                let recs = desc::field_records(desc::fields(d));
                let ga = generic::generic_args_ptr(ty);
                for r in recs {
                    let fty = if r.mangled_type != 0 {
                        demangle::resolve_mangled_type(r.mangled_type, demangle::mangled_name_len(r.mangled_type), d, ga)
                    } else {
                        0
                    };
                    out.push((r.name, fty, (r.flags & 2) != 0));
                }
            }
            out
        }
        metadata::K_TUPLE => {
            let n = rd64(ty + 8) as usize;
            let labels_cstr = abi::cstr(rd64(ty + 16));
            let labels: Vec<&str> = if labels_cstr.is_empty() { Vec::new() } else { labels_cstr.split(' ').collect() };
            (0..n)
                .map(|i| {
                    let ety = rd64(ty + 24 + (i as u64) * 16);
                    let lbl = labels.get(i).copied().unwrap_or("").to_string();
                    (lbl, ety, true)
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

pub extern "C" fn swift_reflectionMirror_recursiveCount(ty: u64) -> isize {
    recursive_field_list(ty).len() as isize
}

pub extern "C" fn swift_reflectionMirror_recursiveChildMetadata(ty: u64, index: isize, out_field: u64) -> u64 {
    let list = recursive_field_list(ty);
    if index < 0 || (index as usize) >= list.len() {
        return 0;
    }
    let (ref name, fty, is_var) = list[index as usize];
    if out_field != 0 {
        // FieldReflectionMetadata { name: *const c_char, freeFunc: *const (), isStrong: bool, isVar: bool }
        wr64(out_field, if name.is_empty() { 0 } else { leaked_cstr(name) as u64 });
        wr64(out_field + 8, 0);
        abi::wr8(out_field + 16, 1);
        abi::wr8(out_field + 17, u8::from(is_var));
    }
    fty
}

pub extern "C" fn swift_EnumCaseName(val_ptr: u64, ty: u64, _t: u64) -> *const c_char {
    let (ptr, norm) = normalize_value(val_ptr, ty);
    if ptr == 0 || norm < 0x10000 || metadata::kind(norm) != metadata::K_ENUM {
        return std::ptr::null();
    }
    let d = rd64(norm + 8);
    if d < 0x10000 {
        return std::ptr::null();
    }
    let tag = metadata::vwt_get_enum_tag(norm, ptr) as usize;
    let recs = desc::field_records(desc::fields(d));
    if let Some(r) = recs.get(tag) {
        if !r.name.is_empty() {
            return leaked_cstr(&r.name);
        }
    }
    std::ptr::null()
}

pub fn resolve(name: &str) -> Option<u64> {
    let hit = match name {
        "_$ss6MirrorVMa" => ma_mirror as *const () as u64,
        "_$ss6MirrorVMn" => t_mirror().0,
        "_$ss6MirrorVN" => t_mirror().1,
        "_$ss6MirrorV10reflectingAByp_tcfC" => crate::entry_addr!(obuntu_mirror_reflecting),
        "_$ss6MirrorV8childrens13AnyCollectionVySSSg5label_yp5valuetGvg" => crate::entry_addr!(obuntu_mirror_children),
        "_$ss6MirrorV11subjectTypeypXpvg" => crate::entry_addr!(obuntu_mirror_subject_type),
        "_$ss6MirrorV010superclassA0ABSgvg" => crate::entry_addr!(obuntu_mirror_superclass),
        "_$ss6MirrorV_8children12displayStyle22ancestorRepresentationABx_s13KeyValuePairsVySSypGAB07DisplayD0OSgAB08AncestorF0OtclufC"
        | "_$ss6MirrorV_17unlabeledChildren12displayStyle22ancestorRepresentationABx_q_AB07DisplayE0OSgAB08AncestorG0OtcSlR_r0_lufC"
        | "_$ss6MirrorV_8children12displayStyle22ancestorRepresentationABx_q_AB07DisplayE0OSgAB08AncestorG0OtcSlR_SSSg5label_yp5valuet7ElementRt_r0_lufC" => {
            crate::entry_addr!(obuntu_mirror_init_kv)
        }
        "_$sSq12customMirrors0B0Vvg" => crate::entry_addr!(obuntu_optional_custom_mirror),
        "_swift_reflectionMirror_normalizedType" => swift_reflectionMirror_normalizedType as *const () as u64,
        "_swift_reflectionMirror_count" => swift_reflectionMirror_count as *const () as u64,
        "_swift_reflectionMirror_subscript" => crate::entry_addr!(obuntu_reflection_mirror_subscript),
        "_swift_reflectionMirror_recursiveCount" => swift_reflectionMirror_recursiveCount as *const () as u64,
        "_swift_reflectionMirror_recursiveChildMetadata" => swift_reflectionMirror_recursiveChildMetadata as *const () as u64,
        "_swift_EnumCaseName" => swift_EnumCaseName as *const () as u64,
        _ => return None,
    };
    Some(hit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_reflects_tuple_and_iterates_children() {
        super::super::ensure();
        let tup_md = metadata::tuple_metadata(&[stdlib::md_int(), stdlib::md_int()], 0);
        let vals = [10u64, 20u64];
        let mut any_box = [0u64; 4];
        init_any_copy(any_box.as_mut_ptr() as u64, tup_md, vals.as_ptr() as u64);

        let mut m = 0u64;
        let mut sc = abi::SwiftCall {
            func: resolve("_$ss6MirrorV10reflectingAByp_tcfC").unwrap(),
            indirect: &mut m as *mut u64 as u64,
            gpr: [any_box.as_ptr() as u64, 0, 0, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut sc);
        assert_ne!(m, 0);

        let mut sc = abi::SwiftCall {
            func: resolve("_$ss6MirrorV11subjectTypeypXpvg").unwrap(),
            self_: &m as *const u64 as u64,
            ..Default::default()
        };
        abi::invoke(&mut sc);
        assert_eq!(sc.ret[0], tup_md);

        let mut sc = abi::SwiftCall {
            func: resolve("_$ss6MirrorV8childrens13AnyCollectionVySSSg5label_yp5valuetGvg").unwrap(),
            self_: &m as *const u64 as u64,
            ..Default::default()
        };
        abi::invoke(&mut sc);
        let coll = sc.ret[0];
        assert_ne!(coll, 0);
        assert_eq!(swift_reflectionMirror_count(vals.as_ptr() as u64, tup_md, tup_md), 2);
        heap::swift_release(coll);
        heap::swift_release(m);
    }
}

/// Developer aid (`OBUNTU_MAC_DUMP_VALUE`): prints a value's stored properties as a tree, with the
/// enum case of every enum, to stderr. Nothing calls it unless that switch is set.
pub fn debug_dump(val_ptr: u64, ty: u64, max_depth: usize) {
    fn walk(val_ptr: u64, ty: u64, depth: usize, max_depth: usize, seen: &mut Vec<u64>) {
        let pad = "  ".repeat(depth);
        let (kids, kind) = reflect_fields(val_ptr, ty);
        let extra = match metadata::kind(ty) {
            metadata::K_ENUM | metadata::K_OPTIONAL => {
                let tag = metadata::vwt_get_enum_tag(ty, val_ptr);
                let d = rd64(ty + 8);
                let name = if d >= 0x10000 {
                    let recs = desc::field_records(desc::fields(d));
                    recs.get(tag as usize).map(|r| r.name.clone()).unwrap_or_default()
                } else {
                    String::new()
                };
                format!(" case={tag} {name}")
            }
            _ => format!(" word0={:#x}", if val_ptr >= 0x1000 { rd64(val_ptr) } else { 0 }),
        };
        eprintln!("obuntu-mac: [dump] {pad}{} kind={kind}{extra}", generic::type_name(ty, true));
        if depth >= max_depth {
            return;
        }
        if kind == 1 {
            let obj = rd64(val_ptr);
            if seen.contains(&obj) {
                return;
            }
            seen.push(obj);
        }
        if kids.is_empty() && kind == 0 && metadata::kind(ty) == metadata::K_STRUCT {
            // Property-wrapper boxes this runtime defines without field records (`Bindable`,
            // `State`, ...) hold the wrapped reference in their first word.
            let arg = rd64(generic::generic_args_ptr(ty));
            if arg >= 0x10000 && metadata::kind(arg) == metadata::K_CLASS {
                eprintln!("obuntu-mac: [dump] {pad} .wrappedValue:");
                walk(val_ptr, arg, depth + 1, max_depth, seen);
            }
        }
        for k in kids {
            eprintln!("obuntu-mac: [dump] {pad} .{}:", k.label.as_deref().unwrap_or("_"));
            walk(k.ptr, k.ty, depth + 1, max_depth, seen);
        }
    }
    walk(val_ptr, ty, 0, max_depth, &mut Vec::new());
}

/// Developer aid: a type's layout, field by field (offset, size, type), to stderr. Types whose
/// layout this runtime made up because it does not know it are marked `GUESSED`.
pub fn debug_layout(ty: u64, max_depth: usize) {
    fn walk(ty: u64, off: u64, label: &str, depth: usize, max: usize) {
        let d = if matches!(metadata::kind(ty), metadata::K_STRUCT | metadata::K_ENUM | metadata::K_OPTIONAL) { rd64(ty + 8) } else { 0 };
        eprintln!(
            "layout: {}+{off:#x} {label}: {} size={} flags={:#x}{}",
            "  ".repeat(depth),
            generic::type_name(ty, true),
            metadata::size_of(ty),
            metadata::vwt_flags(metadata::vwt_of(ty)),
            if super::meta_synth::is_synthesized(d) { " GUESSED" } else { "" }
        );
        if depth >= max || d < 0x10000 {
            return;
        }
        let ga = generic::generic_args_ptr(ty);
        let recs = desc::field_records(desc::fields(d));
        let fov = if metadata::kind(ty) == metadata::K_STRUCT { desc::struct_field_offset_vector_offset(d) as u64 } else { 0 };
        if recs.is_empty() {
            for i in 0..desc::num_generic_params(d) as u64 {
                walk(rd64(ga + 8 * i), off, &format!("<{i}>"), depth + 1, max);
            }
        }
        for (i, r) in recs.iter().enumerate() {
            if r.mangled_type == 0 {
                continue;
            }
            let f = demangle::resolve_mangled_type(r.mangled_type, demangle::mangled_name_len(r.mangled_type), d, ga);
            let o = if fov != 0 { rd32(ty + fov * 8 + 4 * i as u64) as u64 } else { 0 };
            if f != 0 {
                walk(f, off + o, &r.name, depth + 1, max);
            } else {
                eprintln!("layout: {}+{:#x} {}: UNRESOLVED", "  ".repeat(depth + 1), off + o, r.name);
            }
        }
    }
    walk(ty, 0, "self", 0, max_depth);
}
