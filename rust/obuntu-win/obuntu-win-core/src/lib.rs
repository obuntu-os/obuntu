//! Obuntu for Windows — Shared Core Library
//!
//! Compiles and unit-tests cleanly on both Linux and Windows so every invariant
//! (safety guards, 27-theme parity, Dwindle/Master tiling geometry, IPC protocol,
//! fuzzy launcher scoring, and footprint delta math) is verified cross-platform.

pub mod ai_control;
pub mod browsers;
pub mod flea_compat;
pub mod footprint;
pub mod ipc;
pub mod launcher;
pub mod layout;
pub mod linux_compat;
pub mod manifests;
pub mod obuntu_config;
pub mod plugins;
pub mod redact;
pub mod replacements;
pub mod theme;
pub mod wm_config;

#[cfg(test)]
mod tests;
