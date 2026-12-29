//! Reflection over compiled Swift structs: their stored properties' types and offsets,
//! read from the type's field descriptor and metadata.

use obuntu_abi_swift::metadata::{metadata_kind, swift_getTypeContextDescriptor, KIND_STRUCT};
use std::ffi::c_void;

fn rel(slot: usize) -> usize {
    let r = unsafe { std::ptr::read_unaligned(slot as *const i32) };
    if r == 0 {
        0
    } else {
        slot.wrapping_add_signed(r as isize)
    }
}

/// `(offset, type)` of each stored property of the struct `meta`, for structs compiled into
/// an app (runtime-defined types have no field descriptor and yield nothing).
pub fn struct_fields(meta: usize) -> Vec<(usize, usize)> {
    if meta < 0x1000 || metadata_kind(meta as *const c_void) != KIND_STRUCT {
        return Vec::new();
    }
    let desc = swift_getTypeContextDescriptor(meta as *const c_void) as usize;
    if desc < 0x1000 || unsafe { *(desc as *const u32) } & 0x1f != 17 {
        return Vec::new();
    }
    let fd = rel(desc + 16);
    let num_fields = unsafe { *((desc + 20) as *const u32) } as usize;
    let offsets_word = unsafe { *((desc + 24) as *const u32) } as usize;
    if fd < 0x1000 || num_fields == 0 || offsets_word == 0 || num_fields > 512 {
        return Vec::new();
    }
    let record_size = unsafe { *((fd + 10) as *const u16) } as usize;
    let records = unsafe { *((fd + 12) as *const u32) } as usize;
    let offsets = (meta + offsets_word * 8) as *const u32;
    let args = (meta + 16) as *const *const c_void;
    let mut out = Vec::new();
    for i in 0..records.min(num_fields) {
        let rec = fd + 16 + i * record_size.max(12);
        let name = rel(rec + 4) as *const u8;
        let len = obuntu_abi_swift::type_names::mangled_name_len(name);
        if len == 0 {
            continue;
        }
        let Some(ty) = obuntu_abi_swift::type_names::resolve_type_name(name, len, desc, args) else {
            continue;
        };
        out.push((unsafe { *offsets.add(i) } as usize, ty));
    }
    out
}
