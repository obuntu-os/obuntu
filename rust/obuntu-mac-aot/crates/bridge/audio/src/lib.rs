//! Audio for Mac apps on PipeWire: the CoreAudio HAL, AudioUnit, AudioToolbox (converters,
//! files, queues, system sounds) and CoreMIDI on the ALSA sequencer.

#![allow(non_snake_case, unsafe_op_in_unsafe_fn, clippy::missing_safety_doc)]

pub mod args;
pub mod backend;
pub mod cf;
pub mod consts;
pub mod convert;
pub mod converter;
pub mod dl;
pub mod ff;
pub mod file;
pub mod guest;
pub mod hal;
pub mod midi;
pub mod pod;
pub mod pw;
pub mod queue;
pub mod services;
pub mod taps;
pub mod types;
pub mod unit;
#[cfg(test)]
mod tests;

pub use pw::{probe_pipewire, PipeWireInfo};

use std::collections::HashMap;

/// `mach_absolute_time` runs at one tick per nanosecond here, so host time is nanoseconds.
extern "C" fn host_time_to_nanos(host_time: u64) -> u64 {
    host_time
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    // The constants among them are strings.
    obuntu_abi_foundation::init_foundation_classes();
    hal::register_symbols(syms);
    unit::register_symbols(syms);
    converter::register_symbols(syms);
    file::register_symbols(syms);
    queue::register_symbols(syms);
    services::register_symbols(syms);
    taps::register_symbols(syms);
    midi::register_symbols(syms);
    syms.insert("_AudioGetCurrentHostTime", obuntu_abi_darwin::mach_ipc::mach_absolute_time as *const () as usize);
    syms.insert("_AudioConvertHostTimeToNanos", host_time_to_nanos as *const () as usize);
    syms.insert("_AudioConvertNanosToHostTime", host_time_to_nanos as *const () as usize);
}
