//! Obuntu macOS layer: CoreText, including CFAttributedString.
#[path = "ct/mod.rs"]
pub mod ct;

pub fn resolve(name: &str) -> Option<u64> {
    ct::resolve(name)
}
