//! Enums the runtime defines with several payload cases, such as `DecodingError`: a payload,
//! then a byte telling the case. Apps only touch them through their value witnesses. Payload
//! cases are numbered first, in declaration order, then the empty ones.

use crate::metadata::{self, ValueWitnessTable, KIND_ENUM};
use crate::rt::*;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;

#[derive(Clone, Copy)]
pub enum Payload {
    Of(u64),
    /// A function and its context.
    Closure,
}

impl Payload {
    fn size(self) -> usize {
        match self {
            Payload::Of(t) => size_of(t),
            Payload::Closure => 16,
        }
    }
    fn copy(self, to: u64, from: u64) {
        match self {
            Payload::Of(t) => init_copy(t, to, from),
            Payload::Closure => {
                wr64(to, rd64(from));
                wr64(to + 8, retain(rd64(from + 8)));
            }
        }
    }
    fn destroy(self, p: u64) {
        match self {
            Payload::Of(t) => destroy(t, p),
            Payload::Closure => release(rd64(p + 8)),
        }
    }
}

static PAYLOADS: Mutex<Option<HashMap<u64, Vec<Payload>>>> = Mutex::new(None);

/// The case byte's offset, and the payload of the case at `p`.
fn at(p: *const c_void, md: *const c_void) -> (u64, Option<Payload>) {
    let tag = size_of(md as u64) as u64 - 1;
    let case = rd8(p as u64 + tag) as usize;
    let g = PAYLOADS.lock().unwrap();
    (tag, g.as_ref().and_then(|m| m.get(&(md as u64))).and_then(|v| v.get(case)).copied())
}

extern "C" fn init_with_copy(to: *mut c_void, from: *mut c_void, md: *const c_void) -> *mut c_void {
    let (tag, payload) = at(from, md);
    if let Some(p) = payload {
        p.copy(to as u64, from as u64);
    }
    wr8(to as u64 + tag, rd8(from as u64 + tag));
    to
}
extern "C" fn init_with_take(to: *mut c_void, from: *mut c_void, md: *const c_void) -> *mut c_void {
    unsafe { std::ptr::copy(from as *const u8, to as *mut u8, size_of(md as u64)) };
    to
}
extern "C" fn drop_value(p: *mut c_void, md: *const c_void) {
    if let (_, Some(payload)) = at(p, md) {
        payload.destroy(p as u64);
    }
}
extern "C" fn assign_with_copy(to: *mut c_void, from: *mut c_void, md: *const c_void) -> *mut c_void {
    if to != from {
        drop_value(to, md);
        init_with_copy(to, from, md);
    }
    to
}
extern "C" fn assign_with_take(to: *mut c_void, from: *mut c_void, md: *const c_void) -> *mut c_void {
    if to != from {
        drop_value(to, md);
        init_with_take(to, from, md);
    }
    to
}
extern "C" fn init_buffer(to: *mut c_void, from: *mut c_void, md: *const c_void) -> *mut c_void {
    // Too big for a buffer: it holds a reference to a box, shared by copies.
    let non_inline = unsafe { (*metadata::metadata_vwt(md)).flags } & 0x0002_0000 != 0;
    if non_inline {
        let boxed = retain(rd64(from as u64));
        wr64(to as u64, boxed);
        return (boxed + 16) as *mut c_void;
    }
    init_with_copy(to, from, md)
}
/// The byte's unused values encode the empty cases of enums around this one.
extern "C" fn single_payload_tag(p: *const c_void, empty: u32, md: *const c_void) -> u32 {
    let v = rd8(p as u64 + size_of(md as u64) as u64 - 1) as u32;
    let used = 0xff - v;
    if used < empty.min(0x7f) { used + 1 } else { 0 }
}
extern "C" fn store_single_payload_tag(p: *mut c_void, which: u32, _empty: u32, md: *const c_void) {
    if which != 0 {
        wr8(p as u64 + size_of(md as u64) as u64 - 1, 0xff - (which - 1) as u8);
    }
}
extern "C" fn get_case(p: *const c_void, md: *const c_void) -> u32 {
    rd8(p as u64 + size_of(md as u64) as u64 - 1) as u32
}
extern "C" fn project(_: *mut c_void, _: *const c_void) {}
extern "C" fn inject(p: *mut c_void, case: u32, md: *const c_void) {
    wr8(p as u64 + size_of(md as u64) as u64 - 1, case as u8);
}

/// Metadata of the enum `parent.name`, known by its mangled name `key`.
pub fn define(parent: u64, name: &str, key: &str, payloads: &[Payload], empty: u32) -> u64 {
    let biggest = payloads.iter().map(|p| p.size()).max().unwrap_or(0);
    let (size, stride) = (biggest + 1, (biggest + 1).next_multiple_of(8));
    const NOT_PLAIN: u32 = 0x0001_0000;
    const NOT_INLINE: u32 = 0x0002_0000;
    const HAS_ENUM_WITNESSES: u32 = 0x0020_0000;
    let vwt = Box::leak(Box::new(ValueWitnessTable {
        initialize_buffer_with_copy_of_buffer: init_buffer,
        destroy: drop_value,
        initialize_with_copy: init_with_copy,
        assign_with_copy,
        initialize_with_take: init_with_take,
        assign_with_take,
        get_enum_tag_single_payload: single_payload_tag,
        store_enum_tag_single_payload: store_single_payload_tag,
        size,
        stride,
        flags: 7 | NOT_PLAIN | HAS_ENUM_WITNESSES | if size > 24 { NOT_INLINE } else { 0 },
        extra_inhabitant_count: 0x7f,
        get_enum_tag: get_case,
        destructive_project_enum_data: project,
        destructive_inject_enum_tag: inject,
    }));
    let d = crate::gtype::plain_descriptor(parent, name, true);
    wr32(d + 20, payloads.len() as u32);
    wr32(d + 24, empty);
    let md = metadata::alloc_type_metadata_with_vwt_args(vwt, KIND_ENUM, d as *const c_void, [0; 4]);
    metadata::register_mangled_type(key, md);
    PAYLOADS.lock().unwrap().get_or_insert_with(HashMap::new).insert(md as u64, payloads.to_vec());
    md as u64
}
