//! Services on the local network: printers, speakers, screens and other computers.

mod cf;
mod dns_sd;
mod engine;
mod kit;
mod net;
mod network;
mod packet;

use std::collections::HashMap;

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    obuntu_abi_foundation::init_foundation_classes();
    cf::register(syms);
    dns_sd::register(syms);
    kit::register(syms);
    network::register(syms);
}
