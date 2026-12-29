//! JavaScriptCore on QuickJS (Ubuntu package `libquickjs`, linked statically).
//!
//! - `engine`: context groups, contexts, the group lock and the lifetime of `JSValueRef`s;
//! - `roots`: the conservative stack scan that decides which `JSValueRef`s are still in use;
//! - `api`: contexts, scripts, strings and values of the C API;
//! - `class`: `JSClassRef` and the native objects behind it;
//! - `object`: objects, properties, functions, promises and weak references;
//! - `typed`: typed arrays and array buffers.
//!
//! QuickJS is an interpreter, so there is no JIT and nothing needs writable+executable memory.
#![allow(non_snake_case, clippy::missing_safety_doc, clippy::too_many_arguments)]

macro_rules! export {
    ($syms:ident, $($f:ident),* $(,)?) => {
        $( $syms.insert(concat!("_", stringify!($f)), $f as *const () as usize); )*
    };
}

pub mod api;
pub mod class;
pub mod engine;
pub mod object;
pub mod qjs;
pub mod roots;
#[cfg(test)]
mod tests;
pub mod typed;

use std::collections::HashMap;

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    api::register_symbols(syms);
    class::register_symbols(syms);
    object::register_symbols(syms);
    typed::register_symbols(syms);
}
