//! `swift_getTypeByMangledNameInContext` and everything else that turns a mangled type name
//! into metadata.
//!
//! Parsing and resolution live in [`crate::type_names`]. A name that cannot be resolved is
//! reported and answered with null, as the Swift runtime does: a made-up type would have the
//! wrong size and copy rules, and code using it would corrupt memory far from the cause.

use std::ffi::c_void;

/// Resolves a mangled type name (possibly containing binary symbolic references), written in
/// the generic context `context` whose key arguments are `generic_args`.
pub fn resolve_mangled_type(
    name: *const u8,
    name_len: usize,
    context: *const c_void,
    generic_args: *const *const c_void,
) -> *const c_void {
    if name.is_null() || name_len == 0 {
        return std::ptr::null();
    }
    match crate::type_names::resolve_type_name(name, name_len, context as usize, generic_args) {
        Some(m) => m as *const c_void,
        None => {
            let text = unsafe { std::slice::from_raw_parts(name, name_len) };
            crate::metadata::report_type_error("cannot resolve type", &crate::type_names::printable(text, name as usize));
            std::ptr::null()
        }
    }
}
