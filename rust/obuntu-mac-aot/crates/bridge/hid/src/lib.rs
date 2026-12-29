//! What people hold in their hands: headsets, controllers and other input devices.

mod descriptor;
mod devices;
mod manager;
mod pads;
mod registry;

pub use registry::{disk_name, media};

use std::collections::HashMap;

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    obuntu_abi_foundation::init_foundation_classes();
    manager::register(syms);
    pads::register(syms);
    registry::register(syms);
}
