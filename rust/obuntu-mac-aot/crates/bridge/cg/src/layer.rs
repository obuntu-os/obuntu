//! QuartzCore (`CALayer` & `CAMetalLayer`) scene tree and compositor onto `CGContext`.

use crate::context::{CGContext, CGImage, CGRect, CGSize};

#[derive(Debug, Clone)]
pub struct CALayer {
    pub frame: CGRect,
    pub bounds: CGRect,
    pub background_color: [f32; 4],
    pub border_color: [f32; 4],
    pub border_width: f64,
    pub corner_radius: f64,
    pub opacity: f32,
    pub hidden: bool,
    pub contents: Option<CGImage>,
    pub sublayers: Vec<CALayer>,
}

impl Default for CALayer {
    fn default() -> Self {
        Self {
            frame: CGRect::default(),
            bounds: CGRect::default(),
            background_color: [0.0, 0.0, 0.0, 0.0],
            border_color: [0.0, 0.0, 0.0, 0.0],
            border_width: 0.0,
            corner_radius: 0.0,
            opacity: 1.0,
            hidden: false,
            contents: None,
            sublayers: Vec::new(),
        }
    }
}

impl CALayer {
    pub fn new(frame: CGRect) -> Self {
        Self {
            frame,
            bounds: CGRect::new(0.0, 0.0, frame.size.width, frame.size.height),
            ..Self::default()
        }
    }

    pub fn add_sublayer(&mut self, layer: CALayer) {
        self.sublayers.push(layer);
    }

    /// Recursively composite this layer and its sublayers onto `ctx`.
    pub fn composite(&self, ctx: &mut CGContext) {
        if self.hidden || self.opacity <= 0.0 {
            return;
        }
        ctx.save_gstate();
        let combined_alpha = ctx.gstate.alpha * self.opacity.clamp(0.0, 1.0);
        ctx.set_alpha(combined_alpha);
        ctx.translate_ctm(self.frame.origin.x, self.frame.origin.y);

        let local_rect = CGRect::new(0.0, 0.0, self.frame.size.width, self.frame.size.height);
        if self.background_color[3] > 0.0 {
            ctx.gstate.fill_color = self.background_color;
            if self.corner_radius > 0.5 {
                ctx.fill_rounded_rect(local_rect, self.corner_radius);
            } else {
                ctx.fill_rect(local_rect);
            }
        }
        if let Some(ref img) = self.contents {
            ctx.draw_image(local_rect, img);
        }
        if self.border_width > 0.0 && self.border_color[3] > 0.0 {
            ctx.gstate.stroke_color = self.border_color;
            ctx.set_line_width(self.border_width);
            ctx.stroke_rect(local_rect);
        }
        for sub in &self.sublayers {
            sub.composite(ctx);
        }
        ctx.restore_gstate();
    }
}

/// Drawable surface acquired from `CAMetalLayer::next_drawable`.
#[derive(Debug, Clone)]
pub struct CAMetalDrawable {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// QuartzCore Metal-backed layer (`CAMetalLayer`) for GPU/AppKit presentation.
#[derive(Debug, Clone)]
pub struct CAMetalLayer {
    pub layer: CALayer,
    pub drawable_size: CGSize,
    pub pixel_format: u32,
    pub framebuffer_only: bool,
    pub presents_with_transaction: bool,
}

impl CAMetalLayer {
    pub fn new(frame: CGRect) -> Self {
        Self {
            layer: CALayer::new(frame),
            drawable_size: frame.size,
            pixel_format: 80, // MTLPixelFormatBGRA8Unorm
            framebuffer_only: true,
            presents_with_transaction: false,
        }
    }

    pub fn next_drawable(&self) -> CAMetalDrawable {
        let w = (self.drawable_size.width.round() as u32).max(1);
        let h = (self.drawable_size.height.round() as u32).max(1);
        CAMetalDrawable {
            width: w,
            height: h,
            rgba: vec![0u8; (w as usize) * (h as usize) * 4],
        }
    }

    pub fn present_drawable(&mut self, drawable: CAMetalDrawable) {
        self.layer.contents = Some(CGImage {
            width: drawable.width,
            height: drawable.height,
            rgba: drawable.rgba,
        });
    }
}
