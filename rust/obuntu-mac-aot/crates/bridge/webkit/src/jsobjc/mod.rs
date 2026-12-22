//! The Objective-C face of JavaScriptCore: `JSVirtualMachine`, `JSContext`, `JSValue`,
//! `JSManagedValue` and `JSExport`, on top of the C API in `crate::jsc`.
//!
//! - `context` / `value`: the classes themselves;
//! - `convert`: the conversion table between JavaScript and Foundation values;
//! - `signature`: calling Objective-C methods and blocks by their type encoding;
//! - `native`: blocks and exported methods as JavaScript functions;
//! - `export`: `JSExport` protocols, prototypes and wrapper objects;
//! - `managed`: `JSManagedValue` and the references a virtual machine is told about.

pub mod context;
pub mod convert;
pub mod export;
pub mod managed;
pub mod native;
pub mod signature;
#[cfg(test)]
mod tests;
pub mod value;

/// Registers the classes; returns their names.
pub fn register() -> &'static [&'static str] {
    obuntu_abi_objc::protocol::register_named_protocol("JSExport");
    context::register();
    value::register();
    managed::register();
    &["JSVirtualMachine", "JSContext", "JSValue", "JSManagedValue"]
}
