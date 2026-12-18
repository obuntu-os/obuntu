//! Real Linux-backed system frameworks. Every module here talks to an Ubuntu system library
//! or service (libatspi, libcups, BlueZ, libevdev, libzbar, libtesseract, libxkbcommon,
//! libdbus-1) through dlopen; a missing library is reported as a real error to the caller.

#![allow(dead_code)]

#[macro_use]
pub mod dl;
pub mod ae;
pub mod ax;
pub mod bluetooth;
pub mod cfx;
pub mod coreimage;
pub mod dbus;
pub mod desktop;
pub mod gamecontroller;
pub mod json;
pub mod objc_util;
pub mod print;
pub mod tis;
pub mod vision;
pub mod xkb;

use std::sync::Once;

pub fn ensure() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        crate::frameworks::foundation::ensure();
        ax::register();
        bluetooth::register();
        gamecontroller::register();
        coreimage::register();
        vision::register();
        desktop::register();
    });
}

pub fn resolve(name: &str) -> Option<u64> {
    ensure();
    None.or_else(|| tis::resolve(name))
        .or_else(|| print::resolve(name))
        .or_else(|| ax::resolve(name))
        .or_else(|| bluetooth::resolve(name))
        .or_else(|| gamecontroller::resolve(name))
        .or_else(|| coreimage::resolve(name))
        .or_else(|| vision::resolve(name))
        .or_else(|| desktop::resolve(name))
        .or_else(|| ae::resolve(name))
}
