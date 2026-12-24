//! Core Image: pictures that are made in steps, filters by their names, and what draws them.

mod filters;
mod kit;
mod qr;
mod steps;

use std::collections::HashMap;

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    obuntu_abi_foundation::init_foundation_classes();
    kit::register(syms);
}
