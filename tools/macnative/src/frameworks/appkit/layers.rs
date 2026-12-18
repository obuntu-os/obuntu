//! The one boundary to QuartzCore: render a view's CALayer tree to RGBA pixels.
//! The GPU work (Vulkan compositing, IOSurface/Metal contents) lives in
//! `quartzcore`; AppKit only blends the result into the window.

use crate::frameworks::quartzcore::{render_to, RenderTarget};

/// RGBA premultiplied, row 0 at the top, `w`×`h` pixels.
pub fn render(layer: u64, w: u32, h: u32, scale: f64) -> Vec<u8> {
    let _ = scale;
    let mut px = vec![0u8; w as usize * h as usize * 4];
    let target = RenderTarget { width: w, height: h, stride: w * 4, pixels: px.as_mut_ptr(), vk_image: 0, vk_old_layout: 0 };
    let _ = render_to(layer, &target);
    px
}
