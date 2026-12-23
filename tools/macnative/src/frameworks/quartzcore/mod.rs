//! QuartzCore / Core Animation.
//!
//! The layer tree is composited on the Vulkan device when one exists, into an
//! off-screen buffer. [`render_to`] is the hook a window backend uses to copy
//! that image into its own target. No window is opened here.

#![allow(non_snake_case, dead_code)]

pub mod anim;
mod compose;
mod layer;

use crate::frameworks::objc;
use std::sync::Once;

pub use anim::has_seen_transaction_commit;
pub use compose::{composite_incremental_scaled, invalidate_composite_cache, render_to, CompositeOutcome, RenderTarget};
pub use layer::{
    drawable_texture, flush_ca_contexts, has_hosted_layers, has_renderable_content, log_tree,
    is_attached_iosurface, poll_hosted_updates, set_all_hosted_sizes, set_hosted_sizes_for_roots, superlayer_of,
};

pub fn ensure() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        crate::frameworks::foundation::ensure();
        crate::frameworks::metal::ensure();
        layer::register();
        anim::register();
    });
}

pub fn resolve(name: &str) -> Option<u64> {
    ensure();
    if let Some(n) = name.strip_prefix("_OBJC_CLASS_$_") {
        let c = objc::class_by_name(n);
        return (c != 0).then_some(c);
    }
    if let Some(n) = name.strip_prefix("_OBJC_METACLASS_$_") {
        let c = objc::class_by_name(n);
        return (c != 0).then_some(objc::class_metaclass(c));
    }
    let n = name.strip_prefix('_').unwrap_or(name);
    anim::lookup(n).or_else(|| layer::lookup(n))
}

pub fn refresh_hz() -> f64 {
    anim::refresh_hz()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frameworks::objc;

    #[test]
    fn two_layers_composite_offscreen() {
        ensure();
        let root = unsafe { objc::msg_send(objc::class_by_name("CALayer"), "new", &[]) };
        let child = unsafe { objc::msg_send(objc::class_by_name("CALayer"), "new", &[]) };
        layer::with_mut(root, |l| {
            l.bounds.size.width = 64.0;
            l.bounds.size.height = 64.0;
            l.position = crate::frameworks::coregraphics::cg::geom::CGPoint { x: 32.0, y: 32.0 };
            l.bg = [1.0, 0.0, 0.0, 1.0];
            l.anchor = crate::frameworks::coregraphics::cg::geom::CGPoint { x: 0.5, y: 0.5 };
        });
        layer::with_mut(child, |l| {
            l.bounds.size.width = 32.0;
            l.bounds.size.height = 32.0;
            l.position = crate::frameworks::coregraphics::cg::geom::CGPoint { x: 32.0, y: 32.0 };
            l.bg = [0.0, 0.0, 1.0, 1.0];
            l.anchor = crate::frameworks::coregraphics::cg::geom::CGPoint { x: 0.5, y: 0.5 };
        });
        unsafe { objc::msg_send(root, "addSublayer:", &[child]) };
        let (px, gpu) = compose::composite(root, 64, 64, 1.0);
        if crate::frameworks::metal::gpu_name().is_some() {
            assert!(gpu, "vulkan device present but composite stayed on the CPU");
            eprintln!("composited on {}", crate::frameworks::metal::gpu_name().unwrap());
        }
        let at = |x: usize, y: usize| {
            let i = (y * 64 + x) * 4;
            [px[i], px[i + 1], px[i + 2], px[i + 3]]
        };
        let top = at(4, 4);
        assert!(top[0] > 200 && top[2] < 30, "parent red {top:?}");
        let mid = at(32, 32);
        assert!(mid[2] > 200 && mid[0] < 30, "child blue {mid:?}");
        let _ = anim::refresh_hz();
    }
}
