//! Metadata of generic classes: allocation, superclass, inherited members and vtable.
//!
//! A class's metadata holds, after the fixed header, the members of its superclasses and
//! then its own "immediate members": the generic arguments (types, then witness tables),
//! the field offset vector and the vtable. Where the immediate members start depends on
//! the superclass, so nothing here assumes the end of the header.

use crate::metadata::{is_valid_user_ptr, make_class_existential_vwt, KIND_CLASS, KIND_OBJC_CLASS_WRAPPER};
use std::ffi::c_void;

/// End of the fixed class metadata header, in bytes.
pub const HEADER_BYTES: usize = 0x50;
const SWIFT_CLASS_BIT: usize = 2;
/// `ClassFlags::UsesSwiftRefcounting`.
const USES_SWIFT_REFCOUNTING: u32 = 2;

const HAS_OVERRIDE_TABLE: u32 = 1 << 30;
const HAS_VTABLE: u32 = 1 << 31;
const HAS_RESILIENT_SUPERCLASS: u32 = 1 << 29;

fn rd32(a: usize) -> u32 {
    unsafe { *(a as *const u32) }
}
fn rd(a: usize) -> usize {
    unsafe { *(a as *const usize) }
}
fn rel(slot: usize) -> usize {
    match unsafe { *(slot as *const i32) } {
        0 => 0,
        r => slot.wrapping_add_signed(r as isize),
    }
}
fn rel_indirectable(slot: usize) -> usize {
    let r = unsafe { *(slot as *const i32) };
    if r == 0 {
        return 0;
    }
    let target = slot.wrapping_add_signed((r & !1) as isize);
    if r & 1 == 0 {
        target
    } else if is_valid_user_ptr(target, 8) {
        rd(target)
    } else {
        0
    }
}

/// Whether `desc` is a class descriptor laid out by the Swift compiler (or like one), with
/// metadata bounds.
fn has_bounds(desc: usize) -> bool {
    is_valid_user_ptr(desc, 4) && rd32(desc) & 0x1f == 16 && rd32(desc) & 0x80 != 0
}

/// Byte offset of the immediate members in metadata described by `desc`.
pub fn immediate_members_offset(desc: usize) -> usize {
    if !has_bounds(desc) {
        return HEADER_BYTES;
    }
    if rd32(desc) & HAS_RESILIENT_SUPERCLASS != 0 {
        // Filled in once the superclass is known (`…Mo`).
        let bounds = rel(desc + 24);
        if is_valid_user_ptr(bounds, 8) && rd(bounds) != 0 {
            return rd(bounds);
        }
        return HEADER_BYTES;
    }
    let (positive, immediate) = (rd32(desc + 28) as usize, rd32(desc + 32) as usize);
    match positive.checked_sub(immediate) {
        Some(w) if w * 8 >= HEADER_BYTES && positive < 1 << 16 => w * 8,
        _ => HEADER_BYTES,
    }
}

struct VTable {
    /// Word offset of the first method in the metadata.
    offset: usize,
    /// `{ flags, implementation }` records.
    methods: usize,
    count: usize,
    /// End of the vtable records (where an override table follows).
    end: usize,
}

/// Address after the generic context, resilient superclass reference and metadata
/// initialization records of class descriptor `desc`.
fn after_generic_context(desc: usize) -> Option<usize> {
    let flags = rd32(desc);
    let mut at = desc + 0x2c;
    if flags & 0x80 != 0 {
        let (.., reqs) = crate::type_names::generic_counts(desc)?;
        let num_reqs = unsafe { *((desc + 0x2c + 10) as *const u16) } as usize;
        at = reqs + num_reqs * 12;
    }
    if flags & HAS_RESILIENT_SUPERCLASS != 0 {
        at += 4;
    }
    match (flags >> 16) & 3 {
        1 => at += 12, // singleton initialization: cache, incomplete metadata, completion
        2 => at += 4,  // foreign initialization: completion
        _ => {}
    }
    Some(at)
}

fn vtable(desc: usize) -> Option<VTable> {
    if !is_valid_user_ptr(desc, 4) || rd32(desc) & 0x1f != 16 {
        return None;
    }
    let at = after_generic_context(desc)?;
    if rd32(desc) & HAS_VTABLE == 0 {
        return Some(VTable { offset: 0, methods: 0, count: 0, end: at });
    }
    let (offset, count) = (rd32(at) as usize, rd32(at + 4) as usize);
    if offset > 1 << 16 || count > 1 << 14 {
        return None;
    }
    Some(VTable { offset, methods: at + 8, count, end: at + 8 + count * 8 })
}

/// Writes the methods `desc` declares, then its overrides of inherited ones, into `meta`.
fn install_vtable(meta: usize, desc: usize) {
    if !has_bounds(desc) {
        return;
    }
    let Some(v) = vtable(desc) else { return };
    let end = meta + class_bytes(meta);
    // With a resilient superclass the offset is relative to the immediate members.
    let base = if rd32(desc) & HAS_RESILIENT_SUPERCLASS != 0 { immediate_members_offset(desc) } else { 0 };
    let put = |slot: usize, imp: usize| {
        if imp != 0 && slot >= meta + HEADER_BYTES && slot + 8 <= end {
            unsafe { *(slot as *mut usize) = imp };
        }
    };
    for i in 0..v.count {
        put(meta + base + (v.offset + i) * 8, rel(v.methods + i * 8 + 4));
    }
    if rd32(desc) & HAS_OVERRIDE_TABLE == 0 {
        return;
    }
    let n = rd32(v.end) as usize;
    for i in 0..n.min(1 << 14) {
        let e = v.end + 4 + i * 12;
        let (class, method, imp) = (rel_indirectable(e), rel_indirectable(e + 4), rel(e + 8));
        if let Some(slot) = method_slot(meta, class, method) {
            put(slot, imp);
        }
    }
}

/// Slot in class metadata of the method that descriptor `method` declares in class `desc`.
fn method_slot(meta: usize, desc: usize, method: usize) -> Option<usize> {
    let v = vtable(desc).filter(|v| method >= v.methods && method < v.methods + v.count * 8)?;
    let base = if rd32(desc) & HAS_RESILIENT_SUPERCLASS != 0 { immediate_members_offset(desc) } else { 0 };
    Some(meta + base + (v.offset + (method - v.methods) / 8) * 8)
}

/// `swift_lookUpClassMethod`: what class `meta` runs for a method declared by its ancestor
/// (or itself) `desc`.
pub extern "C" fn swift_lookUpClassMethod(meta: usize, method: usize, desc: usize) -> usize {
    match method_slot(meta, desc, method) {
        Some(slot) => rd(slot),
        None => crate::rt::fatal(&format!("class descriptor {desc:#x} does not declare method {method:#x}")),
    }
}

/// Bytes of class metadata from its address point.
fn class_bytes(meta: usize) -> usize {
    (rd32(meta + 0x38) as usize).saturating_sub(rd32(meta + 0x3c) as usize)
}

/// The part of a class pattern that is copied behind each metadata made from it.
struct ExtraData {
    /// Words left free before it.
    offset: usize,
    words: &'static [usize],
    /// Word of the class's read-only data, from the start of the extra data (0: none).
    read_only: usize,
}
fn extra_data(pattern: usize) -> Option<ExtraData> {
    const HAS_EXTRA_DATA: u32 = 1;
    if !is_valid_user_ptr(pattern, 4) || rd32(pattern + 8) & HAS_EXTRA_DATA == 0 {
        return None;
    }
    let rd16 = |p: usize| unsafe { *(p as *const u16) } as usize;
    let (from, offset, size) = (rel(pattern + 32), rd16(pattern + 36), rd16(pattern + 38));
    if !is_valid_user_ptr(from, 8) || size == 0 {
        return None;
    }
    let words = unsafe { std::slice::from_raw_parts(from as *const usize, size) };
    Some(ExtraData { offset, words, read_only: rd16(pattern + 24) })
}

/// Allocates metadata for class `description` with `args` as its generic key arguments
/// (`num_args` of them) and `extra_words` more immediate members after them.
pub fn allocate(description: usize, args: *const *const c_void, num_args: usize, pattern: usize, extra_words: usize) -> usize {
    let members = immediate_members_offset(description);
    let mut end = members + (num_args + extra_words) * 8;
    if has_bounds(description) {
        end = end.max(members + rd32(description + 32) as usize * 8);
        if let Some(v) = vtable(description).filter(|v| v.count != 0) {
            end = end.max((v.offset + v.count) * 8);
        }
    }
    // `{ destroy, value witnesses }` come before the address point; what Objective-C needs to
    // know of the class comes last.
    let extra = extra_data(pattern);
    let extra_at = 2 + end.div_ceil(8);
    let mut words = vec![0usize; extra_at + extra.as_ref().map_or(0, |e| e.offset + e.words.len())];
    if let Some(e) = &extra {
        words[extra_at + e.offset..].copy_from_slice(e.words);
    }
    words[1] = make_class_existential_vwt(8) as usize;
    let meta = unsafe { Box::leak(words.into_boxed_slice()).as_mut_ptr().add(2) } as usize;
    unsafe {
        *(meta as *mut usize) = KIND_CLASS;
        *((meta + 0x20) as *mut usize) = SWIFT_CLASS_BIT;
        // Host generic classes (no compiler instantiation pattern) advertise
        // `ClassFlags::IsCanonicalStaticallySpecializedGenericMetadata` (0x10) so
        // `libswiftCore.dylib`'s `swift_checkMetadataState` returns `{ md, Complete }`.
        let cls_flags = if pattern == 0 && has_bounds(description) {
            USES_SWIFT_REFCOUNTING | 0x10
        } else {
            USES_SWIFT_REFCOUNTING
        };
        *((meta + 0x28) as *mut u32) = cls_flags;
        // The completion function sets it from the fields; runtime-defined classes that keep
        // their state after the header fit in 64 bytes unless their accessor says otherwise.
        *((meta + 0x30) as *mut u32) = if has_bounds(description) { 16 } else { 64 };
        *((meta + 0x34) as *mut u16) = 7;
        *((meta + 0x38) as *mut u32) = (end + 16) as u32;
        *((meta + 0x3c) as *mut u32) = 16;
        *((meta + 0x40) as *mut usize) = description;
        if !args.is_null() {
            for i in 0..num_args {
                *((meta + members + i * 8) as *mut usize) = *args.add(i) as usize;
            }
        }
    }
    if let Some(e) = extra.filter(|e| e.read_only != 0) {
        // Its read-only data lists the stored properties with where to keep their offsets.
        unsafe { *((meta + 0x20) as *mut usize) = meta + (extra_at - 2 + e.read_only) * 8 | SWIFT_CLASS_BIT };
    }
    if is_valid_user_ptr(pattern, 4) {
        // TargetGenericClassMetadataPattern: instantiation, completion, pattern flags,
        // destroy, ivar destroyer, class flags.
        unsafe {
            *((meta - 16) as *mut usize) = rel(pattern + 12);
            *((meta + 0x48) as *mut usize) = rel(pattern + 16);
            *((meta + 0x28) as *mut u32) = rd32(pattern + 20);
        }
    }
    unsafe {
        if *((meta - 16) as *const usize) == 0 {
            *((meta - 16) as *mut usize) = crate::metadata::host_heap_metadata_destroy as *const () as usize;
        }
    }
    install_vtable(meta, description);
    meta
}

/// Gives freshly allocated generic class metadata its superclass: the type its descriptor
/// names (which may depend on the generic arguments), with the inherited members copied in
/// and this class's methods and overrides on top.
pub fn install_superclass(meta: usize) {
    if !is_valid_user_ptr(meta, 8) || rd(meta + 0x20) & 3 == 0 || rd(meta + 8) != 0 {
        return;
    }
    let desc = rd(meta + 0x40);
    if !has_bounds(desc) {
        return;
    }
    let name = rel(desc + 20);
    if name == 0 {
        return;
    }
    let len = crate::type_names::mangled_name_len(name as *const u8);
    let args = (meta + immediate_members_offset(desc)) as *const *const c_void;
    let mut sup = crate::demangle::resolve_mangled_type(name as *const u8, len, desc as *const c_void, args) as usize;
    if sup == 0 {
        return;
    }
    if rd(sup) == KIND_OBJC_CLASS_WRAPPER {
        sup = rd(sup + 8);
    }
    unsafe { *((meta + 8) as *mut usize) = sup };
    let inherited = immediate_members_offset(desc);
    if rd(sup + 0x20) & 3 != 0 && inherited > HEADER_BYTES && class_bytes(sup) >= inherited {
        unsafe {
            std::ptr::copy_nonoverlapping(
                (sup + HEADER_BYTES) as *const u8,
                (meta + HEADER_BYTES) as *mut u8,
                inherited - HEADER_BYTES,
            )
        };
        install_vtable(meta, desc);
    }
    // If the superclass is Objective-C-derived, register this heap-allocated generic Swift
    // metadata with the Objective-C runtime so `objc_alloc` / `class_createInstance` works.
    let ro = rd(meta + 0x20) & 0x0000_7fff_ffff_fff8;
    let inst_size = rd32(meta + 0x30) as usize;
    let _ = obuntu_abi_objc::macho_init::realize_dynamic_swift_objc_class(meta, sup, ro, inst_size);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::*;

    /// A hand-assembled image: relative pointers written into one buffer.
    struct Image {
        mem: Vec<u32>,
        used: usize,
    }
    impl Image {
        fn new() -> Image {
            Image { mem: vec![0; 1024], used: 0 }
        }
        fn at(&self, i: usize) -> usize {
            &self.mem[i] as *const u32 as usize
        }
        fn take(&mut self, words: usize) -> usize {
            let i = self.used;
            self.used += words.next_multiple_of(2);
            i
        }
        fn point(&mut self, i: usize, target: usize) {
            self.mem[i] = (target as isize - self.at(i) as isize) as u32;
        }
    }

    /// `class Base { f0, f1 }` (not generic, with real metadata) and
    /// `class Box<T>: Base { value: T; g0 }`, which overrides `f1`.
    #[test]
    fn generic_subclass_inherits_members_and_overrides_methods() {
        let mut im = Image::new();
        let code = im.take(8);
        let (f0, f1, g0, f1b) = (im.at(code), im.at(code + 1), im.at(code + 2), im.at(code + 3));

        // Base: header (11 words), vtable at metadata word 10 with two methods.
        let base = im.take(11 + 2 + 4);
        im.mem[base] = 16 | 0x40 | HAS_VTABLE;
        im.mem[base + 6] = 2;
        im.mem[base + 7] = 12;
        im.mem[base + 8] = 2;
        im.mem[base + 11] = 10;
        im.mem[base + 12] = 2;
        im.point(base + 14, f0);
        im.point(base + 16, f1);
        let mut base_meta = vec![0usize; 2 + 12];
        base_meta[1] = make_class_existential_vwt(8) as usize;
        base_meta[2 + 4] = 2;
        base_meta[2 + 6] = 24 | 7 << 32;
        base_meta[2 + 7] = (14 * 8) | 16 << 32;
        base_meta[2 + 8] = im.at(base);
        (base_meta[2 + 10], base_meta[2 + 11]) = (f0, f1);
        let base_md = &base_meta[2] as *const usize as usize;
        register_mangled_type("4Test4BaseC", base_md as *const c_void);

        // Box<T>: superclass by name; immediate members: T, one field offset, one method.
        let name = im.take(4);
        for (i, b) in b"4Test4BaseC\0".iter().enumerate() {
            im.mem[name + i / 4] |= (*b as u32) << (8 * (i % 4));
        }
        let d = im.take(11 + 4 + 1 + 4 + 4);
        im.mem[d] = 16 | 0x40 | 0x80 | HAS_VTABLE | HAS_OVERRIDE_TABLE;
        let name_at = im.at(name);
        im.point(d + 5, name_at);
        im.mem[d + 6] = 2;
        im.mem[d + 7] = 15;
        im.mem[d + 8] = 3;
        im.mem[d + 9] = 1;
        im.mem[d + 10] = 13;
        im.mem[d + 13] = 1; // one parameter, no requirements
        im.mem[d + 14] = 1; // one key argument
        im.mem[d + 15] = 0x80;
        im.mem[d + 16] = 14;
        im.mem[d + 17] = 1;
        im.point(d + 19, g0);
        im.mem[d + 20] = 1;
        let (base_at, method_at) = (im.at(base), im.at(base + 15));
        im.point(d + 21, base_at);
        im.point(d + 22, method_at);
        im.point(d + 23, f1b);

        let desc = im.at(d);
        assert_eq!(immediate_members_offset(desc), 12 * 8);
        let int = swift_int_metadata();
        let args = [int];
        let meta = swift_getGenericMetadata(0, args.as_ptr(), desc as *const c_void).value as usize;
        let bool_layout = metadata_vwt(swift_bool_metadata()) as usize + 0x40;
        let layouts = [bool_layout as *const c_void];
        swift_initClassMetadata2(meta as *mut c_void, 0, 1, layouts.as_ptr(), (meta + 13 * 8) as *mut usize);

        assert_eq!(rd(meta + 8), base_md, "superclass");
        assert_eq!(rd(meta + 10 * 8), f0, "inherited method");
        assert_eq!(rd(meta + 11 * 8), f1b, "overridden method");
        assert_eq!(rd(meta + 12 * 8), int as usize, "generic argument after the inherited members");
        assert_eq!(rd(meta + 13 * 8), 24, "own field after the superclass's");
        assert_eq!(rd(meta + 14 * 8), g0, "own method");
        assert_eq!(rd32(meta + 0x30), 32);
    }

    /// `struct Pair<A, B, C, D> { a: A; b: B }`: a generic struct keeps the value witnesses its
    /// compiled pattern supplies, takes its size from its fields, and gets every argument.
    #[test]
    fn generic_struct_keeps_its_compiled_witnesses() {
        use crate::heap::*;
        extern "C" fn copy(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
            let (a, b) = (rd(meta as usize + 16) as *const c_void, rd(meta as usize + 24) as *const c_void);
            let off = rd32(meta as usize + 52) as usize;
            value_copy(a, dst as *mut u8, src as *const u8);
            value_copy(b, unsafe { (dst as *mut u8).add(off) }, unsafe { (src as *const u8).add(off) });
            dst
        }
        extern "C" fn complete(meta: *mut c_void, _: *mut c_void, _: *const c_void) -> MetadataResponse {
            let layout = |i: usize| (metadata_vwt(rd(meta as usize + 16 + 8 * i) as *const c_void) as usize + 0x40) as *const c_void;
            let fields = [layout(0), layout(1)];
            swift_initStructMetadata(meta, 0, 2, fields.as_ptr(), (meta as usize + 48) as *mut u32);
            MetadataResponse { value: std::ptr::null(), state: 0 }
        }
        /// Everything in one static, so relative pointers reach the functions.
        #[repr(C)]
        struct Block {
            desc: [i32; 13],
            pattern: [i32; 4],
            _pad: i32,
            witnesses: std::mem::MaybeUninit<ValueWitnessTable>,
        }
        static mut BLOCK: Block = Block { desc: [0; 13], pattern: [0; 4], _pad: 0, witnesses: std::mem::MaybeUninit::uninit() };
        let b = &raw mut BLOCK;
        let desc = unsafe {
            let mut v = *make_pod_vwt(0, 1);
            v.initialize_with_copy = copy;
            (*b).witnesses = std::mem::MaybeUninit::new(v);
            let point = |slot: *mut i32, target: usize| *slot = (target as isize - slot as isize) as i32;
            (*b).desc[0] = 17 | 0x40 | 0x80;
            (*b).desc[5] = 2; // fields
            (*b).desc[6] = 6; // field offsets after four arguments
            point(&raw mut (*b).desc[8], &raw const (*b).pattern as usize);
            (*b).desc[9] = 4;
            (*b).desc[10] = 4;
            (*b).desc[11] = 0x8080_8080u32 as i32;
            point(&raw mut (*b).pattern[1], complete as *const () as usize);
            (*b).pattern[2] = (KIND_STRUCT << 21) as i32;
            point(&raw mut (*b).pattern[3], &raw const (*b).witnesses as usize);
            &raw const (*b).desc as *const c_void
        };
        let (string, bool_, int) = (lookup_known_mangled_type("SS").unwrap(), swift_bool_metadata(), swift_int_metadata());
        // More than three key arguments reach the accessor by address.
        extern "C" fn accessor(_request: usize, a: usize, b: usize, c: usize) -> MetadataResponse {
            let args = accessor_arguments(4, [a, b, c]);
            swift_getGenericMetadata(0, args.as_ptr() as *const *const c_void, &raw const BLOCK as *const c_void)
        }
        let args = [bool_ as usize, string as usize, int as usize, int as usize];
        let meta = call_metadata_accessor(accessor as *const () as usize, &args).unwrap() as *const c_void;
        assert_eq!(swift_getTypeContextDescriptor(meta), desc);
        assert_eq!((2..6).map(|i| rd(meta as usize + i * 8)).collect::<Vec<_>>(), args);
        assert_eq!((rd32(meta as usize + 48), rd32(meta as usize + 52), metadata_size(meta)), (0, 8, 24));
        assert_ne!(unsafe { (*metadata_vwt(meta)).flags } & 0x0001_0000, 0, "a string field makes it non-trivial");

        let object = swift_allocObject(crate::data_overlay::data_storage_class_meta(), 32, 7);
        let value = [1usize, 5, object as usize];
        let mut out = [0usize; 3];
        value_copy(meta, out.as_mut_ptr() as *mut u8, value.as_ptr() as *const u8);
        assert_eq!((out[0] as u8, out[1], out[2]), (1, 5, object as usize));
        assert_eq!(swift_retainCount(object), 2, "the copy owns its string");
    }
}
