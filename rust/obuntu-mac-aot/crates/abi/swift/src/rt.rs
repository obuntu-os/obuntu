//! Small typed helpers over the runtime for modules that work on Swift values by address:
//! memory access, value witnesses, reference counting and calls into compiled code.

use crate::heap::{self, SwiftHeapObject};
use crate::metadata;
use crate::swiftcc::{swift_call, SwiftCall, SwiftReturn};
use std::ffi::c_void;

pub fn rd64(p: u64) -> u64 {
    unsafe { *(p as *const u64) }
}
pub fn rd32(p: u64) -> u32 {
    unsafe { *(p as *const u32) }
}
pub fn rd8(p: u64) -> u8 {
    unsafe { *(p as *const u8) }
}
pub fn wr64(p: u64, v: u64) {
    unsafe { *(p as *mut u64) = v }
}
pub fn wr32(p: u64, v: u32) {
    unsafe { *(p as *mut u32) = v }
}
pub fn wr16(p: u64, v: u16) {
    unsafe { *(p as *mut u16) = v }
}
pub fn wr8(p: u64, v: u8) {
    unsafe { *(p as *mut u8) = v }
}

/// The target of the relative pointer at `slot` (0 for null).
pub fn rel(slot: u64) -> u64 {
    match unsafe { std::ptr::read_unaligned(slot as *const i32) } {
        0 => 0,
        r => slot.wrapping_add_signed(r as i64),
    }
}
/// Like [`rel`] for a pointer whose low bit marks an indirection.
pub fn rel_indirectable(slot: u64) -> u64 {
    match unsafe { std::ptr::read_unaligned(slot as *const i32) } {
        0 => 0,
        r if r & 1 != 0 => rd64(slot.wrapping_add_signed((r & !1) as i64)),
        r => slot.wrapping_add_signed(r as i64),
    }
}

/// Ends the program the way a Swift runtime failure does: the state is known to be wrong and
/// going on would corrupt it.
pub fn fatal(msg: &str) -> ! {
    eprintln!("[swift] fatal error: {msg}");
    std::process::abort()
}

// --- Values ---

pub fn size_of(md: u64) -> usize {
    metadata::metadata_size(md as *const c_void)
}
pub fn stride_of(md: u64) -> usize {
    metadata::metadata_stride(md as *const c_void)
}
pub fn align_mask_of(md: u64) -> usize {
    metadata::metadata_align(md as *const c_void) - 1
}
pub fn init_copy(md: u64, dst: u64, src: u64) {
    metadata::value_copy(md as *const c_void, dst as *mut u8, src as *const u8);
}
pub fn init_take(md: u64, dst: u64, src: u64) {
    metadata::value_take(md as *const c_void, dst as *mut u8, src as *mut u8);
}
pub fn destroy(md: u64, p: u64) {
    metadata::value_destroy(md as *const c_void, p as *mut u8);
}
/// `getEnumTagSinglePayload` with one empty case: whether `p` is not a `T`.
pub fn is_nil(t: u64, p: u64) -> bool {
    metadata::value_enum_tag_single_payload(t as *const c_void, p as *const u8, 1) != 0
}
/// Marks `p` as `T?.none`, or as holding the `T` already stored there.
pub fn store_nil(t: u64, p: u64, nil: bool) {
    metadata::value_store_enum_tag_single_payload(t as *const c_void, p as *mut u8, nil as u32, 1);
}
pub fn optional_of(t: u64) -> u64 {
    metadata::make_optional_metadata(t as *const c_void) as u64
}
pub fn kind(md: u64) -> usize {
    metadata::metadata_kind(md as *const c_void)
}
/// Whether values of `md` are single references to a class instance.
pub fn is_class(md: u64) -> bool {
    let k = kind(md);
    k == metadata::KIND_CLASS || k > 0x7ff || k == metadata::KIND_OBJC_CLASS_WRAPPER
}
pub fn descriptor_of(md: u64) -> u64 {
    if md < 0x1000 {
        return 0;
    }
    metadata::swift_getTypeContextDescriptor(md as *const c_void) as u64
}
/// Generic key argument `i` of `md`.
pub fn generic_arg(md: u64, i: usize) -> u64 {
    rd64(metadata::generic_args_ptr_for_metadata(md as *const c_void) as u64 + 8 * i as u64)
}
pub fn known_type(key: &str) -> u64 {
    crate::stdlib::stdlib_types();
    match metadata::lookup_known_mangled_type(key) {
        Some(m) => m as u64,
        None => fatal(&format!("the runtime has no type {key}")),
    }
}
pub fn known_protocol(key: &str) -> u64 {
    match metadata::lookup_known_protocol(key) {
        Some(p) => p as u64,
        None => fatal(&format!("the runtime has no protocol {key}")),
    }
}
pub fn type_name(md: u64) -> String {
    crate::type_names::metadata_name(md as usize)
}
/// The witness table proving `ty: proto`, or 0.
pub fn conforms(ty: u64, proto: u64) -> u64 {
    metadata::swift_conformsToProtocol(ty as *const c_void, proto as *const c_void) as u64
}

pub fn tuple(types: &[u64]) -> u64 {
    let types: Vec<usize> = types.iter().map(|&t| t as usize).collect();
    crate::tuple_meta::tuple_metadata(&types) as u64
}
/// Offset of element `i` of tuple type `md`.
pub fn tuple_offset(md: u64, i: usize) -> u64 {
    rd64(md + 32 + 16 * i as u64)
}
pub fn array_of(t: u64) -> u64 {
    crate::stdlib::ma_array(0, t as *const c_void).value as u64
}
/// `Result<success, failure>`.
pub fn result_of(success: u64, failure: u64) -> u64 {
    let args = [success, failure];
    let desc = crate::stdlib::result_descriptor() as *const c_void;
    metadata::swift_getGenericMetadata(0, args.as_ptr() as *const *const c_void, desc).value as u64
}

/// `getEnumTag`: the case of the enum value at `p`.
pub fn enum_case(md: u64, p: u64) -> u32 {
    metadata::value_enum_tag(md as *const c_void, p as *const u8)
}
/// Turns the enum value at `p` into its payload.
pub fn enum_project(md: u64, p: u64) {
    if let Some(v) = witness_table(md) {
        metadata::invoke_generic_callback(v.destructive_project_enum_data as usize, p as usize, md as usize, 0);
    }
}
/// Turns the payload at `p` into enum case `case`.
pub fn enum_inject(md: u64, p: u64, case: u32) {
    if let Some(v) = witness_table(md) {
        metadata::invoke_generic_callback(v.destructive_inject_enum_tag as usize, p as usize, case as usize, md as usize);
    }
}
fn witness_table(md: u64) -> Option<&'static metadata::ValueWitnessTable> {
    unsafe { metadata::metadata_vwt(md as *const c_void).as_ref() }
}

// --- Memory and references ---

pub fn alloc(size: usize, align_mask: usize) -> u64 {
    crate::stdlib::swift_slowAlloc(size, align_mask) as u64
}
pub fn dealloc(p: u64) {
    crate::stdlib::swift_slowDealloc(p as *mut c_void, 0, 0);
}
/// +1 on a native or Objective-C object (or nothing for null); returns it.
pub fn retain(obj: u64) -> u64 {
    heap::swift_unknownObjectRetain(obj as *mut c_void);
    obj
}
pub fn release(obj: u64) {
    heap::swift_unknownObjectRelease(obj as *mut c_void);
}
pub fn alloc_object(md: u64, size: usize) -> u64 {
    heap::swift_allocObject(md as *const c_void, size, 15) as u64
}

/// A runtime-defined class holding one Rust value of type `T` after its header; the value is
/// dropped with the last reference.
pub struct BoxClass<T> {
    pub md: u64,
    _t: std::marker::PhantomData<fn(T)>,
}
impl<T: 'static> BoxClass<T> {
    pub fn new(name: &'static str) -> BoxClass<T> {
        fn drop_payload<T>(obj: *mut SwiftHeapObject) {
            let b = rd64(obj as u64 + 16);
            if b != 0 {
                wr64(obj as u64 + 16, 0);
                drop(unsafe { Box::from_raw(b as *mut T) });
            }
        }
        let desc = metadata::alloc_nominal_descriptor(0x50, name) as *const c_void;
        let md = metadata::swift_allocateGenericClassMetadata(desc, std::ptr::null(), std::ptr::null());
        unsafe { *((md as *mut u8).add(0x30) as *mut u32) = 32 };
        heap::register_heap_destroyer(md, drop_payload::<T>);
        BoxClass { md: md as u64, _t: std::marker::PhantomData }
    }
    /// A new object (+1) holding `value`.
    pub fn make(&self, value: T) -> u64 {
        let obj = alloc_object(self.md, 32);
        wr64(obj + 16, Box::into_raw(Box::new(value)) as u64);
        obj
    }
    /// The value `obj` holds, if it is one of these.
    pub fn get<'a>(&self, obj: u64) -> Option<&'a T> {
        if obj < 0x1000 || obj & 7 != 0 || rd64(obj) != self.md {
            return None;
        }
        Some(unsafe { &*(rd64(obj + 16) as *const T) })
    }
}

// --- Calls ---

/// Calls compiled Swift code: `args` in the integer argument registers (then the stack).
pub fn call(func: u64, self_: u64, indirect: u64, args: &[u64]) -> SwiftReturn {
    call_fp(func, self_, indirect, args, &[])
}
pub fn call_fp(func: u64, self_: u64, indirect: u64, args: &[u64], fps: &[f64]) -> SwiftReturn {
    if func < 0x1000 {
        fatal(&format!("called a function that does not exist ({func:#x})"));
    }
    let mut c = SwiftCall { func, self_, indirect, ..Default::default() };
    for (i, &a) in args.iter().enumerate() {
        if i < 6 {
            c.ints[i] = a;
        } else {
            c.more[i - 6] = a;
        }
    }
    c.fps[..fps.len()].copy_from_slice(fps);
    swift_call(&c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swiftcc::SwiftFrame;

    extern "C" fn sum(f: &mut SwiftFrame) {
        f.ret2((0..10).map(|i| f.arg(i) << i).sum(), f.self_);
    }
    crate::swift_entry!(obuntu_aot_rt_test_sum, sum);

    #[test]
    fn calls_pass_arguments_beyond_the_registers_on_the_stack() {
        let r = call(crate::swift_entry_addr!(obuntu_aot_rt_test_sum) as u64, 77, 0, &[1; 10]);
        assert_eq!((r.ints[0], r.ints[1]), (1023, 77));
    }
}
