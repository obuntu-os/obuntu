//! CoreMedia, VideoToolbox and AVFoundation for Mac apps.

#![allow(non_snake_case, unsafe_op_in_unsafe_fn, clippy::missing_safety_doc)]

#[macro_use]
pub mod avf;
pub mod block;
pub mod clock;
pub mod cv;
pub mod format;
pub mod obj;
pub mod sample;
pub mod screen;
pub mod time;
#[cfg(test)]
mod tests;
pub mod vt;

use std::collections::HashMap;

/// Registers after CoreFoundation and CoreVideo, whose entries this crate calls and wraps.
pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    cv::attach(syms);
    obj::register_symbols(syms);
    time::register_symbols(syms);
    clock::register_symbols(syms);
    block::register_symbols(syms);
    format::register_symbols(syms);
    sample::register_symbols(syms);
    vt::register_symbols(syms);
    avf::register_symbols(syms);
    screen::register_symbols(syms);
}
