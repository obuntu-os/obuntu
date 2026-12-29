//! Swift standard library reflection: `Mirror`, `Mirror.DisplayStyle`, and
//! `Mirror.AncestorRepresentation`.
//!
//! Layout verified against `libswiftCore.so`:
//! - `Mirror`: 41 bytes, stride 48, align 8, 4096 extra inhabitants (`subject_type` at `+0x00`,
//!   `children` `AnyCollection<(label: String?, value: Any)>` at `+0x08`, `display_style` at
//!   `+0x10`, `make_superclass` closure `(fn, ctx)` at `+0x18..+0x28`, `default_descendant`
//!   at `+0x28`).
//! - `Mirror.DisplayStyle`: 1 byte, 9 cases (0..8), 247 extra inhabitants (`9` = `nil`).
//! - `Mirror.AncestorRepresentation`: 16 bytes, align 8, 4094 extra inhabitants.

use crate::any_collections::new_any_collection_from_storage;
use crate::array_ext::{alloc_native_array, elem_offset};
use crate::heap::{swift_release, swift_retain, SwiftHeapObject};
use crate::metadata::{
    alloc_nominal_descriptor, alloc_type_metadata_args_xi, generic_args_ptr_for_metadata,
    is_valid_user_ptr, make_optional_metadata, metadata_size, metadata_vwt,
    swift_conformsToProtocol, swift_getTypeContextDescriptor, symbolic_mangled_name_len,
    value_copy, KIND_CLASS, KIND_ENUM, KIND_OPTIONAL, KIND_STRUCT, KIND_TUPLE, MetadataResponse,
};
use crate::rt::{call, destroy, rd64, size_of, stride_of, wr64};
use crate::stdlib::{empty_array_storage_ptr, stdlib_types, SwiftString};
use crate::stdlib_collections::{protocol, requirement, slot};
use crate::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::sync::OnceLock;

/// DisplayStyle enum tags (verified against `libswiftCore.so`).
const DS_STRUCT: u8 = 0;
const DS_CLASS: u8 = 1;
const DS_ENUM: u8 = 2;
const DS_TUPLE: u8 = 3;
const DS_OPTIONAL: u8 = 4;
const DS_COLLECTION: u8 = 5;
const DS_DICTIONARY: u8 = 6;
const DS_SET: u8 = 7;
const DS_NONE: u8 = 9;

#[repr(C)]
struct SwiftMirror {
    subject_type: u64,
    children_box: u64,
    display_style: u8,
    _pad0: [u8; 7],
    make_super_fn: u64,
    make_super_ctx: u64,
    default_descendant: u8,
    _pad1: [u8; 7],
}

/// Tuple `(label: String?, value: Any)` metadata (48 bytes).
fn child_tuple_meta() -> *const c_void {
    static M: OnceLock<usize> = OnceLock::new();
    *M.get_or_init(|| {
        let st = stdlib_types();
        let opt_str = make_optional_metadata(st.t_string.meta);
        let any_ty = crate::metadata::lookup_known_mangled_type("yp").unwrap_or(st.t_any_object_meta);
        let elems = [opt_str, any_ty];
        crate::metadata::swift_getTupleTypeMetadata(0, 2, elems.as_ptr(), c"label value ".as_ptr(), std::ptr::null()).value as usize
    }) as *const c_void
}

struct MirrorTypes {
    mirror_desc: *const c_void,
    mirror_meta: *const c_void,
    ds_desc: *const c_void,
    ds_meta: *const c_void,
    anc_desc: *const c_void,
    anc_meta: *const c_void,
}
unsafe impl Sync for MirrorTypes {}
unsafe impl Send for MirrorTypes {}

fn mirror_types() -> &'static MirrorTypes {
    static T: OnceLock<MirrorTypes> = OnceLock::new();
    T.get_or_init(|| {
        let mirror_desc = alloc_nominal_descriptor(0x51, "Mirror") as *const c_void;
        let mirror_meta = alloc_type_metadata_args_xi(KIND_STRUCT, 41, 8, 4096, mirror_desc, [0; 4]);
        crate::metadata::register_nominal_metadata("s6MirrorV", mirror_desc, mirror_meta);
        let ds_desc = alloc_nominal_descriptor(0x52, "DisplayStyle") as *const c_void;
        let ds_meta = alloc_type_metadata_args_xi(KIND_ENUM, 1, 1, 247, ds_desc, [0; 4]);
        crate::metadata::register_nominal_metadata("s6MirrorV12DisplayStyleO", ds_desc, ds_meta);
        let anc_desc = alloc_nominal_descriptor(0x52, "AncestorRepresentation") as *const c_void;
        let anc_meta = alloc_type_metadata_args_xi(KIND_ENUM, 16, 8, 4094, anc_desc, [0; 4]);
        crate::metadata::register_nominal_metadata("s6MirrorV22AncestorRepresentationO", anc_desc, anc_meta);
        MirrorTypes { mirror_desc, mirror_meta, ds_desc, ds_meta, anc_desc, anc_meta }
    })
}

extern "C" fn ma_mirror(_req: usize) -> MetadataResponse {
    MetadataResponse { value: mirror_types().mirror_meta, state: 0 }
}
extern "C" fn ma_display_style(_req: usize) -> MetadataResponse {
    MetadataResponse { value: mirror_types().ds_meta, state: 0 }
}
extern "C" fn ma_ancestor_rep(_req: usize) -> MetadataResponse {
    MetadataResponse { value: mirror_types().anc_meta, state: 0 }
}

/// Writes an `Optional<String>` at `dst` (16 bytes).
fn write_opt_string(dst: u64, label: Option<&str>) {
    match label {
        Some(s) => {
            let sw = SwiftString::from_bytes(s.as_bytes());
            wr64(dst, sw.count_and_flags);
            wr64(dst + 8, sw.object);
        }
        None => {
            wr64(dst, 0);
            wr64(dst + 8, 0);
        }
    }
}

/// Packs `(val_ptr, ty)` into a 32-byte `Any` existential at `dst`.
fn pack_any(dst: u64, val_ptr: u64, ty: u64) {
    wr64(dst, 0);
    wr64(dst + 8, 0);
    wr64(dst + 16, 0);
    wr64(dst + 24, ty);
    if !is_valid_user_ptr(ty as usize, 8) || !is_valid_user_ptr(val_ptr as usize, 1) {
        return;
    }
    let vwt = metadata_vwt(ty as *const c_void);
    if !vwt.is_null() {
        let init_buf = unsafe { (*vwt).initialize_buffer_with_copy_of_buffer };
        // `initialize_buffer_with_copy_of_buffer` expects an existential buffer; for inline
        // values (<= 24 bytes), copy directly; for out-of-line values, allocate a Swift box.
        let sz = metadata_size(ty as *const c_void);
        if sz <= 24 {
            value_copy(ty as *const c_void, dst as *mut u8, val_ptr as *const u8);
        } else {
            let mut src_any = [0u64; 4];
            let box_ret = crate::stdlib::swift_allocBox(ty as *const c_void);
            if !box_ret.object.is_null() && !box_ret.buffer.is_null() {
                value_copy(ty as *const c_void, box_ret.buffer as *mut u8, val_ptr as *const u8);
                src_any[0] = box_ret.object as u64;
                let _ = init_buf;
                wr64(dst, src_any[0]);
            }
        }
    }
}

/// Projects the underlying value pointer from a 32-byte `Any` existential at `any_ptr`.
fn project_any(any_ptr: u64) -> (u64, u64) {
    if !is_valid_user_ptr(any_ptr as usize, 8) {
        return (0, 0);
    }
    let ty = rd64(any_ptr + 24);
    if !is_valid_user_ptr(ty as usize, 8) {
        return (0, 0);
    }
    let sz = metadata_size(ty as *const c_void);
    if sz <= 24 {
        (any_ptr, ty)
    } else {
        let bx = rd64(any_ptr);
        if is_valid_user_ptr(bx as usize, 8) {
            (bx + 16, ty)
        } else {
            (any_ptr, ty)
        }
    }
}

fn build_children_box(items: &[(Option<String>, u64, u64)]) -> u64 {
    let child_ty = child_tuple_meta() as u64;
    if items.is_empty() {
        return new_any_collection_from_storage(child_ty, empty_array_storage_ptr() as u64);
    }
    let storage = alloc_native_array(child_ty, items.len(), items.len());
    let off = elem_offset(child_ty);
    let stride = stride_of(child_ty) as u64;
    for (i, (label, val_ptr, val_ty)) in items.iter().enumerate() {
        let slot = storage + off + i as u64 * stride;
        write_opt_string(slot, label.as_deref());
        pack_any(slot + 16, *val_ptr, *val_ty);
    }
    new_any_collection_from_storage(child_ty, storage)
}

fn rel32_ptr(addr: usize) -> usize {
    if !is_valid_user_ptr(addr, 4) {
        return 0;
    }
    let rel = unsafe { *(addr as *const i32) } as isize;
    if rel == 0 {
        0
    } else {
        (addr as isize + rel) as usize
    }
}

fn reflect_fields(val_ptr: u64, ty: u64) -> (u8, Vec<(Option<String>, u64, u64)>) {
    if !is_valid_user_ptr(ty as usize, 8) || !is_valid_user_ptr(val_ptr as usize, 1) {
        return (DS_NONE, Vec::new());
    }
    let k = rd64(ty);
    // Optional<T>
    if k == KIND_OPTIONAL as u64 {
        let wrapped = rd64(ty + 16);
        let vwt = metadata_vwt(wrapped as *const c_void);
        if !vwt.is_null() {
            let tag = unsafe { ((*vwt).get_enum_tag_single_payload)(val_ptr as *const c_void, 1, wrapped as *const c_void) };
            if tag == 0 {
                return (DS_OPTIONAL, vec![(Some("some".to_owned()), val_ptr, wrapped)]);
            }
        }
        return (DS_OPTIONAL, Vec::new());
    }
    // Tuple
    if k == KIND_TUPLE as u64 {
        let n = (rd64(ty + 8) as usize).min(64);
        let labels_ptr = rd64(ty + 16) as *const c_char;
        let labels: Vec<&str> = if is_valid_user_ptr(labels_ptr as usize, 1) {
            unsafe { CStr::from_ptr(labels_ptr) }.to_str().unwrap_or("").split(' ').collect()
        } else {
            Vec::new()
        };
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let elem_ty = rd64(ty + 24 + (i * 16) as u64);
            let elem_off = rd64(ty + 32 + (i * 16) as u64);
            let lbl = labels.get(i).copied().filter(|s| !s.is_empty()).map(|s| s.to_owned()).unwrap_or_else(|| format!(".{i}"));
            out.push((Some(lbl), val_ptr + elem_off, elem_ty));
        }
        return (DS_TUPLE, out);
    }
    let desc = swift_getTypeContextDescriptor(ty as *const c_void) as usize;
    if !is_valid_user_ptr(desc, 4) {
        return (DS_NONE, Vec::new());
    }
    let st = stdlib_types();
    if desc == st.t_array.desc as usize {
        return (DS_COLLECTION, Vec::new());
    }
    if desc == st.t_dict.desc as usize {
        return (DS_DICTIONARY, Vec::new());
    }
    if desc == st.t_set.desc as usize {
        return (DS_SET, Vec::new());
    }
    let desc_flags = unsafe { *(desc as *const u32) };
    let desc_kind = desc_flags & 0x1f;
    let ds = match desc_kind {
        16 => DS_CLASS,
        17 => DS_STRUCT,
        18 => DS_ENUM,
        _ => if k == KIND_CLASS as u64 || k > 0x7ff { DS_CLASS } else { DS_NONE },
    };
    if desc_kind != 16 && desc_kind != 17 {
        return (ds, Vec::new());
    }
    // Walk Swift FieldDescriptor for struct (17) or class (16).
    let field_desc = rel32_ptr(desc + 0x10);
    if !is_valid_user_ptr(field_desc, 4) {
        return (ds, Vec::new());
    }
    let record_size = unsafe { *((field_desc + 10) as *const u16) } as usize;
    let num_records = (unsafe { *((field_desc + 12) as *const u32) } as usize).min(128);
    if record_size < 12 || num_records == 0 {
        return (ds, Vec::new());
    }
    let (base_ptr, fov_word, is_class) = if desc_kind == 16 {
        let obj = rd64(val_ptr);
        if !is_valid_user_ptr(obj as usize, 8) {
            return (ds, Vec::new());
        }
        let has_res_super = (desc_flags & 0x2000) != 0;
        let off = if has_res_super { 0x2c } else { 0x28 };
        (obj, unsafe { *((desc + off) as *const u32) } as usize, true)
    } else {
        (val_ptr, unsafe { *((desc + 0x18) as *const u32) } as usize, false)
    };
    if fov_word == 0 || fov_word > 512 {
        return (ds, Vec::new());
    }
    let gargs = generic_args_ptr_for_metadata(ty as *const c_void);
    let mut out = Vec::with_capacity(num_records);
    for i in 0..num_records {
        let rec = field_desc + 16 + i * record_size;
        let type_ptr = rel32_ptr(rec + 4) as *const u8;
        let name_ptr = rel32_ptr(rec + 8) as *const c_char;
        let field_off = if is_class {
            rd64(ty + (fov_word * 8 + i * 8) as u64)
        } else {
            (unsafe { *((ty as usize + fov_word * 8 + i * 4) as *const u32) }) as u64
        };
        if !is_valid_user_ptr(type_ptr as usize, 1) {
            continue;
        }
        let len = symbolic_mangled_name_len(type_ptr);
        if len == 0 {
            continue;
        }
        let fty = crate::demangle::resolve_mangled_type(type_ptr, len, desc as *const c_void, gargs) as u64;
        if !is_valid_user_ptr(fty as usize, 8) {
            continue;
        }
        let lbl = if is_valid_user_ptr(name_ptr as usize, 1) {
            unsafe { CStr::from_ptr(name_ptr) }.to_str().ok().filter(|s| !s.is_empty()).map(|s| s.to_owned())
        } else {
            None
        };
        out.push((lbl, base_ptr + field_off, fty));
    }
    (ds, out)
}

extern "C" fn make_no_superclass(f: &mut SwiftFrame) {
    if is_valid_user_ptr(f.indirect as usize, 8) {
        unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, std::mem::size_of::<SwiftMirror>()) };
    }
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_mirror_no_super, make_no_superclass);

fn write_mirror(dst: u64, subject_type: u64, children_box: u64, display_style: u8) {
    if !is_valid_user_ptr(dst as usize, 8) {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    let super_fn = crate::swift_entry_addr!(obuntu_aot_mirror_no_super) as u64;
    #[cfg(not(target_arch = "x86_64"))]
    let super_fn = 0u64;
    unsafe {
        *(dst as *mut SwiftMirror) = SwiftMirror {
            subject_type,
            children_box,
            display_style,
            _pad0: [0; 7],
            make_super_fn: super_fn,
            make_super_ctx: 0,
            default_descendant: 0,
            _pad1: [0; 7],
        };
    }
}

/// `Mirror.init(reflecting subject: Any)`
extern "C" fn body_mirror_reflecting(f: &mut SwiftFrame) {
    let any_ptr = f.arg(0);
    let (val_ptr, mut ty) = project_any(any_ptr);
    if is_valid_user_ptr(ty as usize, 8) {
        // Check CustomReflectable conformance first.
        let cr_wt = swift_conformsToProtocol(ty as *const c_void, protocol("s17CustomReflectableP") as *const c_void) as u64;
        if cr_wt != 0 {
            let getter = rd64(cr_wt + 8 * slot("_$ss17CustomReflectableP12customMirrors0D0VvgTq") as u64);
            if getter >= 0x1000 {
                call(getter, val_ptr, f.indirect, &[ty, cr_wt]);
                return;
            }
        }
        // Unwrap dynamic class type for class instances.
        let k = rd64(ty);
        if (k == KIND_CLASS as u64 || k > 0x7ff) && is_valid_user_ptr(val_ptr as usize, 8) {
            let obj = rd64(val_ptr);
            if is_valid_user_ptr(obj as usize, 8) {
                let dyn_ty = crate::objects::swift_getObjectType(obj as *const c_void) as u64;
                if is_valid_user_ptr(dyn_ty as usize, 8) {
                    ty = dyn_ty;
                }
            }
        }
    }
    let (ds, children) = reflect_fields(val_ptr, ty);
    let box_ptr = build_children_box(&children);
    write_mirror(f.indirect, ty, box_ptr, ds);
}

/// `Mirror.init<Subject>(_ subject: Subject, children: KeyValuePairs<String, Any>, displayStyle:, ancestorRepresentation:)`
extern "C" fn body_mirror_init_kvp(f: &mut SwiftFrame) {
    let kvp_storage = f.arg(1);
    let ds = (f.arg(2) & 0xff) as u8;
    let subject_ty = f.arg(4);
    let mut items = Vec::new();
    if is_valid_user_ptr(kvp_storage as usize, 8) && kvp_storage != empty_array_storage_ptr() as u64 {
        let count = (rd64(kvp_storage + 16) as usize).min(4096);
        // Each KeyValuePairs<String, Any> element is (String [16B], Any [32B]) = 48B.
        for i in 0..count {
            let elem = kvp_storage + 32 + (i * 48) as u64;
            let sw = SwiftString { count_and_flags: rd64(elem), object: rd64(elem + 8) };
            let (vp, vt) = project_any(elem + 16);
            items.push((Some(sw.to_utf8_string()), vp, vt));
        }
    }
    let box_ptr = build_children_box(&items);
    write_mirror(f.indirect, subject_ty, box_ptr, ds);
}

/// `Mirror.init<Subject, C: Collection>(_ subject: Subject, unlabeledChildren: C, displayStyle:, ancestorRepresentation:)`
extern "C" fn body_mirror_init_unlabeled(f: &mut SwiftFrame) {
    let coll_ptr = f.arg(1);
    let ds = (f.arg(2) & 0xff) as u8;
    let subject_ty = f.arg(4);
    let coll_ty = f.arg(5);
    let coll_wt = f.arg(6);
    let mut items: Vec<(Option<String>, u64, u64)> = Vec::new();
    let mut owned_vals: Vec<(Vec<u8>, u64)> = Vec::new();
    if is_valid_user_ptr(coll_wt as usize, 8) && is_valid_user_ptr(coll_ty as usize, 8) {
        let seq_wt = rd64(coll_wt + 8 * slot("_$sSlSTTb") as u64);
        if is_valid_user_ptr(seq_wt as usize, 8) {
            let req_base = (requirement("_$s7ElementSTTl") - 8 * slot("_$s7ElementSTTl")) as *const c_void;
            let elem_ty = crate::metadata::swift_getAssociatedTypeWitness(
                0, seq_wt as *const c_void, coll_ty as *const c_void, req_base, requirement("_$s7ElementSTTl") as *const c_void,
            ).value as u64;
            let iter_ty = crate::metadata::swift_getAssociatedTypeWitness(
                0, seq_wt as *const c_void, coll_ty as *const c_void, req_base, requirement("_$s8IteratorSTTl") as *const c_void,
            ).value as u64;
            let iter_wt = crate::metadata::swift_getAssociatedConformanceWitness(
                seq_wt as *const c_void, coll_ty as *const c_void, iter_ty as *const c_void, req_base, requirement("_$sST8IteratorST_StTn") as *const c_void,
            ) as u64;
            let make_fn = rd64(seq_wt + 8 * slot("_$sST12makeIterator0B0QzyFTq") as u64);
            let next_fn = if iter_wt >= 0x1000 { rd64(iter_wt + 8 * slot("_$sSt4next7ElementQzSgyFTq") as u64) } else { 0 };
            if make_fn >= 0x1000 && next_fn >= 0x1000 && is_valid_user_ptr(elem_ty as usize, 8) {
                let mut iter_buf = vec![0u8; size_of(iter_ty).max(16)];
                call(make_fn, coll_ptr, iter_buf.as_mut_ptr() as u64, &[coll_ty, seq_wt]);
                let esz = size_of(elem_ty).max(8);
                let vwt = metadata_vwt(elem_ty as *const c_void);
                for _ in 0..4096 {
                    let mut opt = vec![0u8; esz + 8];
                    call(next_fn, iter_buf.as_mut_ptr() as u64, opt.as_mut_ptr() as u64, &[iter_ty, iter_wt]);
                    let tag = if !vwt.is_null() {
                        unsafe { ((*vwt).get_enum_tag_single_payload)(opt.as_ptr() as *const c_void, 1, elem_ty as *const c_void) }
                    } else {
                        1
                    };
                    if tag != 0 {
                        break;
                    }
                    owned_vals.push((opt, elem_ty));
                }
                destroy(iter_ty, iter_buf.as_mut_ptr() as u64);
            }
        }
    }
    for (buf, ety) in &owned_vals {
        items.push((None, buf.as_ptr() as u64, *ety));
    }
    let box_ptr = build_children_box(&items);
    for (buf, ety) in &mut owned_vals {
        destroy(*ety, buf.as_mut_ptr() as u64);
    }
    write_mirror(f.indirect, subject_ty, box_ptr, ds);
}

extern "C" fn body_mirror_subject_type(f: &mut SwiftFrame) {
    f.ret1(rd64(f.self_));
}

extern "C" fn body_mirror_children(f: &mut SwiftFrame) {
    let bx = rd64(f.self_ + 8);
    if is_valid_user_ptr(bx as usize, 8) {
        swift_retain(bx as *mut SwiftHeapObject);
    }
    f.ret1(bx);
}

extern "C" fn body_mirror_display_style(f: &mut SwiftFrame) {
    let ds = if is_valid_user_ptr(f.self_ as usize, 1) {
        unsafe { *((f.self_ + 16) as *const u8) }
    } else {
        DS_NONE
    };
    if is_valid_user_ptr(f.indirect as usize, 1) {
        unsafe { *(f.indirect as *mut u8) = ds };
    }
    f.ret1(ds as u64);
}

extern "C" fn body_mirror_superclass(f: &mut SwiftFrame) {
    let m = unsafe { &*(f.self_ as *const SwiftMirror) };
    if m.make_super_fn >= 0x1000 {
        call(m.make_super_fn, m.make_super_ctx, f.indirect, &[]);
    } else if is_valid_user_ptr(f.indirect as usize, 8) {
        unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, std::mem::size_of::<SwiftMirror>()) };
    }
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_mirror_reflecting, body_mirror_reflecting);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_mirror_init_kvp, body_mirror_init_kvp);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_mirror_init_unlabeled, body_mirror_init_unlabeled);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_mirror_subject_type, body_mirror_subject_type);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_mirror_children, body_mirror_children);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_mirror_display_style, body_mirror_display_style);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_mirror_superclass, body_mirror_superclass);

static ENUM_TAGS: [u32; 10] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let mt = mirror_types();
    syms.extend([
        ("_$ss6MirrorVMa", ma_mirror as *const () as usize),
        ("_$ss6MirrorVMn", mt.mirror_desc as usize),
        ("_$ss6MirrorVN", (mt.mirror_meta as usize) - 8),
        ("_$ss6MirrorVWV", metadata_vwt(mt.mirror_meta) as usize),
        ("_$ss6MirrorV12DisplayStyleOMa", ma_display_style as *const () as usize),
        ("_$ss6MirrorV12DisplayStyleOMn", mt.ds_desc as usize),
        ("_$ss6MirrorV12DisplayStyleON", (mt.ds_meta as usize) - 8),
        ("_$ss6MirrorV12DisplayStyleOWV", metadata_vwt(mt.ds_meta) as usize),
        ("_$ss6MirrorV22AncestorRepresentationOMa", ma_ancestor_rep as *const () as usize),
        ("_$ss6MirrorV22AncestorRepresentationOMn", mt.anc_desc as usize),
        ("_$ss6MirrorV22AncestorRepresentationON", (mt.anc_meta as usize) - 8),
        ("_$ss6MirrorV22AncestorRepresentationOWV", metadata_vwt(mt.anc_meta) as usize),
        // DisplayStyle enum case tag descriptors
        ("_$ss6MirrorV12DisplayStyleO6structyA2DmFWC", &ENUM_TAGS[0] as *const u32 as usize),
        ("_$ss6MirrorV12DisplayStyleO5classyA2DmFWC", &ENUM_TAGS[1] as *const u32 as usize),
        ("_$ss6MirrorV12DisplayStyleO4enumyA2DmFWC", &ENUM_TAGS[2] as *const u32 as usize),
        ("_$ss6MirrorV12DisplayStyleO5tupleyA2DmFWC", &ENUM_TAGS[3] as *const u32 as usize),
        ("_$ss6MirrorV12DisplayStyleO8optionalyA2DmFWC", &ENUM_TAGS[4] as *const u32 as usize),
        ("_$ss6MirrorV12DisplayStyleO10collectionyA2DmFWC", &ENUM_TAGS[5] as *const u32 as usize),
        ("_$ss6MirrorV12DisplayStyleO10dictionaryyA2DmFWC", &ENUM_TAGS[6] as *const u32 as usize),
        ("_$ss6MirrorV12DisplayStyleO3setyA2DmFWC", &ENUM_TAGS[7] as *const u32 as usize),
        ("_$ss6MirrorV12DisplayStyleO16foreignReferenceyA2DmFWC", &ENUM_TAGS[8] as *const u32 as usize),
        // AncestorRepresentation enum case tag descriptors
        ("_$ss6MirrorV22AncestorRepresentationO10customizedyAdByccADmFWC", &ENUM_TAGS[0] as *const u32 as usize),
        ("_$ss6MirrorV22AncestorRepresentationO9generatedyA2DmFWC", &ENUM_TAGS[1] as *const u32 as usize),
        ("_$ss6MirrorV22AncestorRepresentationO10suppressedyA2DmFWC", &ENUM_TAGS[2] as *const u32 as usize),
    ]);
    #[cfg(target_arch = "x86_64")]
    {
        use crate::swift_entry_addr as addr;
        syms.extend([
            ("_$ss6MirrorV10reflectingAByp_tcfC", addr!(obuntu_aot_mirror_reflecting)),
            ("_$ss6MirrorV_8children12displayStyle22ancestorRepresentationABx_s13KeyValuePairsVySSypGAB07DisplayD0OSgAB08AncestorF0OtclufC", addr!(obuntu_aot_mirror_init_kvp)),
            ("_$ss6MirrorV_17unlabeledChildren12displayStyle22ancestorRepresentationABx_q_AB07DisplayE0OSgAB08AncestorG0OtcSlR_r0_lufC", addr!(obuntu_aot_mirror_init_unlabeled)),
            ("_$ss6MirrorV11subjectTypeypXpvg", addr!(obuntu_aot_mirror_subject_type)),
            ("_$ss6MirrorV8childrens13AnyCollectionVySSSg5label_yp5valuetGvg", addr!(obuntu_aot_mirror_children)),
            ("_$ss6MirrorV12displayStyleAB07DisplayC0OSgvg", addr!(obuntu_aot_mirror_display_style)),
            ("_$ss6MirrorV010superclassA0ABSgvg", addr!(obuntu_aot_mirror_superclass)),
        ]);
    }
    let _ = swift_release;
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use crate::combine::tests::symbols;
    use crate::metadata::lookup_known_mangled_type;

    #[test]
    fn mirror_reflects_optional_and_tuple_children() {
        let syms = symbols();
        let int_ty = lookup_known_mangled_type("Si").unwrap() as u64;
        let opt_int = make_optional_metadata(int_ty as *const c_void) as u64;

        // Pack Optional<Int>.some(77) into Any
        let mut any_buf = [0u64; 4];
        any_buf[0] = 77;
        any_buf[1] = 0; // .some tag byte = 0
        any_buf[3] = opt_int;

        let mut mirror_buf = [0u64; 6];
        call(
            syms["_$ss6MirrorV10reflectingAByp_tcfC"] as u64,
            0,
            mirror_buf.as_mut_ptr() as u64,
            &[any_buf.as_ptr() as u64],
        );

        assert_eq!(call(syms["_$ss6MirrorV11subjectTypeypXpvg"] as u64, mirror_buf.as_ptr() as u64, 0, &[]).ints[0], opt_int);
        let mut ds: u8 = 0xff;
        call(syms["_$ss6MirrorV12displayStyleAB07DisplayC0OSgvg"] as u64, mirror_buf.as_ptr() as u64, &mut ds as *mut u8 as u64, &[]);
        assert_eq!(ds, DS_OPTIONAL);

        let children_box = call(
            syms["_$ss6MirrorV8childrens13AnyCollectionVySSSg5label_yp5valuetGvg"] as u64,
            mirror_buf.as_ptr() as u64,
            0,
            &[],
        )
        .ints[0];
        assert_ne!(children_box, 0);
        let cnt = call(syms["_$ss17_AnyCollectionBoxC6_countSivgTj"] as u64, children_box, 0, &[]).ints[0];
        assert_eq!(cnt, 1);

        // Read child 0 via _AnyCollectionBox.subscript
        let mut child = [0u64; 6];
        let idx = [0usize, 0x4f42_4944_5800_0001];
        call(
            syms["_$ss17_AnyCollectionBoxCyxs01_a5IndexC0_pcigTj"] as u64,
            children_box,
            child.as_mut_ptr() as u64,
            &[idx.as_ptr() as u64],
        );
        let label = SwiftString { count_and_flags: child[0], object: child[1] }.to_utf8_string();
        assert_eq!(label, "some");
        assert_eq!(child[2], 77);
        assert_eq!(child[5], int_ty);

        // Also iterate Mirror.children through `_AnySequenceBox._makeIterator()` + `_AnyIteratorBoxBase.next()`
        let iter = call(syms["_$ss15_AnySequenceBoxC13_makeIterators0aE0VyxGyFTj"] as u64, children_box, 0, &[]).ints[0];
        assert_ne!(iter, 0);
        let mut opt_child = [0u64; 7];
        call(syms["_$ss19_AnyIteratorBoxBaseC4nextxSgyFTj"] as u64, iter, opt_child.as_mut_ptr() as u64, &[]);
        assert_eq!(opt_child[2], 77);
        assert_eq!(opt_child[5], int_ty);
    }
}
