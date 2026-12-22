//! Obuntu macOS layer: CoreGraphics and ImageIO.
#[path = "cg/mod.rs"]
pub mod cg;

pub fn resolve(name: &str) -> Option<u64> {
    cg::resolve(name)
}
