//! Low-level Mach-O ObjC2 metadata list parsers (methods, ivars, properties, protocols).

use crate::ivar::{add_property, class_add_ivar_at_offset, ObjcProperty};
use crate::protocol::{class_addProtocol, protocol_addProtocol, register_named_protocol, ObjcProtocol, ProtocolMethod, ProtocolProperty};
use crate::runtime::ObjcClass;
use crate::selector::{intern_sel, is_known_sel};
use std::collections::HashSet;
use std::ffi::{c_char, c_void};
use std::sync::{Mutex, OnceLock};

static SLID_IVAR_SLOTS: OnceLock<Mutex<HashSet<usize>>> = OnceLock::new();

pub(crate) const MAX_ENTRIES: usize = 100_000;

#[inline]
pub(crate) fn in_range(addr: usize, len: usize, lo: usize, hi: usize) -> bool {
    addr >= lo && addr.checked_add(len).is_some_and(|end| end <= hi)
}

#[inline]
pub(crate) fn rd_u64(addr: usize) -> usize {
    if addr == 0 { 0 } else { unsafe { (addr as *const u64).read_unaligned() as usize } }
}

#[inline]
pub(crate) fn rd_u32(addr: usize) -> u32 {
    if addr == 0 { 0 } else { unsafe { (addr as *const u32).read_unaligned() } }
}

#[inline]
pub(crate) fn wr_u64(addr: usize, val: usize) {
    if addr != 0 {
        unsafe { (addr as *mut u64).write_unaligned(val as u64); }
    }
}

pub(crate) fn read_cstr(ptr: usize, lo: usize, hi: usize) -> Option<String> {
    if !in_range(ptr, 1, lo, hi) {
        return None;
    }
    let mut bytes = Vec::new();
    let mut cur = ptr;
    while cur < hi && bytes.len() < 512 {
        let b = unsafe { (cur as *const u8).read() };
        if b == 0 {
            return if bytes.is_empty() {
                None
            } else {
                Some(String::from_utf8_lossy(&bytes).into_owned())
            };
        }
        bytes.push(b);
        cur += 1;
    }
    None
}

fn resolve_sel_ptr(addr: usize, lo: usize, hi: usize) -> *const c_char {
    if addr == 0 { return std::ptr::null(); }
    if is_known_sel(addr) { return addr as *const c_char; }
    if let Some(s) = read_cstr(addr, lo, hi) { return intern_sel(&s); }
    if in_range(addr, 8, lo, hi) {
        let indirect = rd_u64(addr);
        if is_known_sel(indirect) { return indirect as *const c_char; }
        if let Some(s) = read_cstr(indirect, lo, hi) { return intern_sel(&s); }
    }
    std::ptr::null()
}

pub(crate) fn parse_method_list(list: usize, lo: usize, hi: usize) -> Vec<(*const c_char, *const c_char, *const c_void)> {
    let mut all = parse_methods(list, lo, hi);
    all.retain(|m| !m.0.is_null() && !m.2.is_null());
    all
}

/// Every entry of a method list, those without a name or code too.
fn parse_methods(list: usize, lo: usize, hi: usize) -> Vec<(*const c_char, *const c_char, *const c_void)> {
    let mut out = Vec::new();
    if !in_range(list, 8, lo, hi) { return out; }
    let ef = rd_u32(list);
    let count = (rd_u32(list + 4) as usize).min(MAX_ENTRIES);
    let relative = (ef & 0x8000_0000) != 0;
    let direct_sel = (ef & 0x4000_0000) != 0;
    let entsize = if relative {
        let e = (ef & 0x3fff_fffc) as usize;
        if e == 0 { 12 } else { e }
    } else {
        let e = (ef & !3) as usize;
        if e == 0 { 24 } else { e }
    };
    if !(12..=64).contains(&entsize) { return out; }
    for i in 0..count {
        let ent = list + 8 + i * entsize;
        if !in_range(ent, entsize, lo, hi) { break; }
        let (sel, types, imp) = if relative {
            let name_addr = (ent as isize).wrapping_add(rd_u32(ent) as i32 as isize) as usize;
            let types_addr = ((ent + 4) as isize).wrapping_add(rd_u32(ent + 4) as i32 as isize) as usize;
            let imp_addr = ((ent + 8) as isize).wrapping_add(rd_u32(ent + 8) as i32 as isize) as usize;
            let sel = if direct_sel {
                resolve_sel_ptr(name_addr, lo, hi)
            } else if in_range(name_addr, 8, lo, hi) {
                resolve_sel_ptr(rd_u64(name_addr), lo, hi)
            } else {
                resolve_sel_ptr(name_addr, lo, hi)
            };
            let types = read_cstr(types_addr, lo, hi)
                .map(|s| intern_sel(&s))
                .unwrap_or(std::ptr::null());
            (sel, types, imp_addr as *const c_void)
        } else {
            let types = read_cstr(rd_u64(ent + 8), lo, hi)
                .map(|s| intern_sel(&s))
                .unwrap_or(std::ptr::null());
            (resolve_sel_ptr(rd_u64(ent), lo, hi), types, rd_u64(ent + 16) as *const c_void)
        };
        out.push((sel, types, imp));
    }
    out
}

/// Reads what an image's `protocol_t` has into the protocol.
pub(crate) fn fill_protocol(p: &ObjcProtocol, raw: usize, lo: usize, hi: usize) {
    if !in_range(raw, 72, lo, hi) {
        return;
    }
    let others = rd_u64(raw + 16);
    if in_range(others, 8, lo, hi) {
        for k in 0..rd_u64(others).min(256) {
            let other = rd_u64(others + 8 + k * 8);
            if let Some(name) = in_range(other, 16, lo, hi).then(|| read_cstr(rd_u64(other + 8), lo, hi)).flatten() {
                protocol_addProtocol(p as *const _ as *mut _, register_named_protocol(&name));
            }
        }
    }
    // Later fields are only there if the structure is said to be that large.
    let size = rd_u32(raw + 64) as usize;
    let field = |at: usize| if size >= at + 8 && in_range(raw, at + 8, lo, hi) { rd_u64(raw + at) } else { 0 };
    // The full types of all four lists are in one, in the same order.
    let (full, mut n) = (field(72), 0);
    for (at, required, instance) in [(24, true, true), (32, true, false), (40, false, true), (48, false, false)] {
        for (sel, types, _) in parse_methods(rd_u64(raw + at), lo, hi) {
            let entry = full + n * 8;
            let full_types = (full != 0 && in_range(entry, 8, lo, hi)).then(|| read_cstr(rd_u64(entry), lo, hi)).flatten();
            n += 1;
            if !sel.is_null() {
                let types = if types.is_null() { String::new() } else { unsafe { std::ffi::CStr::from_ptr(types) }.to_string_lossy().into_owned() };
                p.add_method(ProtocolMethod { sel: sel as usize, types, full_types, required, instance });
            }
        }
    }
    for (list, instance) in [(rd_u64(raw + 56), true), (field(88), false)] {
        for property in parse_properties(list, lo, hi) {
            p.add_property(ProtocolProperty { property: Box::new(property), required: true, instance });
        }
    }
}

pub(crate) fn attach_protocols_from_list(cls: *mut ObjcClass, list: usize, lo: usize, hi: usize) {
    if !in_range(list, 8, lo, hi) { return; }
    let count = rd_u64(list).min(MAX_ENTRIES);
    for i in 0..count {
        let ent = list + 8 + i * 8;
        if !in_range(ent, 8, lo, hi) { break; }
        let proto_raw = rd_u64(ent);
        if in_range(proto_raw, 16, lo, hi) {
            if let Some(pname) = read_cstr(rd_u64(proto_raw + 8), lo, hi) {
                class_addProtocol(cls, register_named_protocol(&pname));
            }
        }
    }
}

fn parse_properties(list: usize, lo: usize, hi: usize) -> Vec<ObjcProperty> {
    let mut out = Vec::new();
    if !in_range(list, 8, lo, hi) { return out; }
    let entsize = ((rd_u32(list) & !3) as usize).max(16);
    let count = (rd_u32(list + 4) as usize).min(MAX_ENTRIES);
    if entsize > 64 { return out; }
    for i in 0..count {
        let ent = list + 8 + i * entsize;
        if !in_range(ent, 16, lo, hi) { break; }
        if let Some(name) = read_cstr(rd_u64(ent), lo, hi) {
            let attributes = read_cstr(rd_u64(ent + 8), lo, hi).unwrap_or_default();
            out.push(ObjcProperty { name, attributes });
        }
    }
    out
}

pub(crate) fn attach_properties_from_list(cls: *mut ObjcClass, list: usize, lo: usize, hi: usize) {
    for p in parse_properties(list, lo, hi) {
        add_property(cls, p.name, p.attributes);
    }
}

pub(crate) fn attach_ivars_from_list(
    cls: *mut ObjcClass,
    list: usize,
    lo: usize,
    hi: usize,
    ivar_slide: usize,
) -> usize {
    if !in_range(list, 8, lo, hi) { return 0; }
    let entsize = ((rd_u32(list) & !3) as usize).max(32);
    let count = (rd_u32(list + 4) as usize).min(MAX_ENTRIES);
    if entsize > 128 { return 0; }
    let mut max_ivar_end = 0usize;
    for i in 0..count {
        let ent = list + 8 + i * entsize;
        if !in_range(ent, 32, lo, hi) { break; }
        let off_ptr = rd_u64(ent);
        let mut slid_offset = 0usize;
        if in_range(off_ptr, 4, lo, hi) {
            if ivar_slide > 0 {
                let first_slide = SLID_IVAR_SLOTS
                    .get_or_init(|| Mutex::new(HashSet::default()))
                    .lock()
                    .unwrap()
                    .insert(off_ptr);
                if first_slide {
                    unsafe {
                        let slot = off_ptr as *mut u32;
                        *slot = (*slot).wrapping_add(ivar_slide as u32);
                    }
                }
            }
            slid_offset = unsafe { *(off_ptr as *const u32) as usize };
        }
        let raw_size = rd_u32(ent + 28) as usize;
        let ivar_size = raw_size.max(1);
        if slid_offset > 0 && slid_offset <= 65536 && ivar_size <= 65536 {
            max_ivar_end = max_ivar_end.max(slid_offset.saturating_add(ivar_size));
        }
        if let Some(name) = read_cstr(rd_u64(ent + 8), lo, hi) {
            let enc = read_cstr(rd_u64(ent + 16), lo, hi).unwrap_or_else(|| "@".into());
            class_add_ivar_at_offset(cls, name, slid_offset, ivar_size, enc);
        }
    }
    max_ivar_end
}
