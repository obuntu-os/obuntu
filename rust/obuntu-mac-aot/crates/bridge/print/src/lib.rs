//! PDF documents, and paper.

mod carbon;
mod documents;
mod job;
mod kit;
mod libs;
mod writer;

use std::collections::HashMap;

/// After Core Graphics, whose functions for PDF these take the place of.
pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    obuntu_abi_foundation::init_foundation_classes();
    documents::register(syms);
    carbon::register(syms);
    kit::register(syms);
}
