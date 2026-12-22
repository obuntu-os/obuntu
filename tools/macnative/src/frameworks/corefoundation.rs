//! Obuntu macOS layer: CoreFoundation. Generic implementation for any Mac app.
//!
//! Heap objects start with `{ isa: u64, cfinfo: u64 }` where the type id lives in
//! bits 8..23. Constant CFStrings compiled into apps use the compiler layout
//! `{ isa, flags 0x7c8/0x7d0, ptr, len }` and are recognised separately.

#[path = "cf/mod.rs"]
pub mod cf;

/// Address of Obuntu's implementation of a macOS symbol (Mach-O name, with leading '_'), if any.
pub fn resolve(name: &str) -> Option<u64> {
    cf::resolve(name)
}
