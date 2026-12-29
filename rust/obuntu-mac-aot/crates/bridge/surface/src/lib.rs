//! `IOSurface`, memory for pictures that processes share, and CoreVideo's pixel buffers, which
//! are kept in it.

pub mod constants;
pub mod formats;
pub mod pixels;
pub mod pool;
pub mod surface;

use std::collections::HashMap;

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    obuntu_abi_foundation::init_foundation_classes();
    surface::register(syms);
    pixels::register(syms);
    pool::register(syms);
    constants::register(syms);
}
