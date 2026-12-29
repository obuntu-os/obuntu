//! CoreGraphics geometry, affine transform, color, image, and graphics state types.

use std::sync::Arc;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CGPoint {
    pub x: f64,
    pub y: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CGSize {
    pub width: f64,
    pub height: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CGRect {
    pub origin: CGPoint,
    pub size: CGSize,
}

impl CGRect {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self { origin: CGPoint { x, y }, size: CGSize { width, height } }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CGAffineTransform {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub tx: f64,
    pub ty: f64,
}

impl Default for CGAffineTransform {
    fn default() -> Self {
        Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx: 0.0, ty: 0.0 }
    }
}

impl CGAffineTransform {
    pub const IDENTITY: Self = Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx: 0.0, ty: 0.0 };

    pub const fn translation(tx: f64, ty: f64) -> Self {
        Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx, ty }
    }

    pub const fn scale(sx: f64, sy: f64) -> Self {
        Self { a: sx, b: 0.0, c: 0.0, d: sy, tx: 0.0, ty: 0.0 }
    }

    pub fn rotation(angle: f64) -> Self {
        let (s, c) = angle.sin_cos();
        Self { a: c, b: s, c: -s, d: c, tx: 0.0, ty: 0.0 }
    }

    /// Matrix multiplication `self * other` in Apple row-vector convention (`p' = p * self * other`).
    pub fn concat(self, other: Self) -> Self {
        Self {
            a: self.a * other.a + self.b * other.c,
            b: self.a * other.b + self.b * other.d,
            c: self.c * other.a + self.d * other.c,
            d: self.c * other.b + self.d * other.d,
            tx: self.tx * other.a + self.ty * other.c + other.tx,
            ty: self.tx * other.b + self.ty * other.d + other.ty,
        }
    }

    pub fn invert(self) -> Self {
        let det = self.a * self.d - self.b * self.c;
        if det.abs() < 1e-15 {
            return self;
        }
        let inv = 1.0 / det;
        Self {
            a: self.d * inv,
            b: -self.b * inv,
            c: -self.c * inv,
            d: self.a * inv,
            tx: (self.c * self.ty - self.d * self.tx) * inv,
            ty: (self.b * self.tx - self.a * self.ty) * inv,
        }
    }

    pub fn is_identity(&self) -> bool {
        *self == Self::IDENTITY
    }

    pub fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        (self.a * x + self.c * y + self.tx, self.b * x + self.d * y + self.ty)
    }

    pub fn apply_point(&self, p: CGPoint) -> CGPoint {
        let (x, y) = self.apply(p.x, p.y);
        CGPoint { x, y }
    }
}

#[derive(Debug, Clone)]
pub struct CGColorSpace {
    pub name: String,
    pub components: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct CGColor {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

#[derive(Debug, Clone)]
pub struct CGImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// What a shape casts: an offset and blur in device pixels, and a colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shadow {
    pub offset: (f64, f64),
    pub blur: f64,
    pub color: [f32; 4],
}

#[derive(Debug, Clone)]
pub struct GState {
    pub fill_color: [f32; 4],
    /// What to fill with instead of a colour.
    pub fill_pattern: Option<Arc<crate::patterns::Tile>>,
    /// How far patterns are moved, in device pixels.
    pub pattern_phase: (f64, f64),
    pub stroke_color: [f32; 4],
    /// What the parts of a colour given as numbers stand for.
    pub fill_parts: crate::drawing_more::Parts,
    pub stroke_parts: crate::drawing_more::Parts,
    pub smoothing_style: i32,
    pub line_width: f64,
    pub line_cap: i32,
    pub line_join: i32,
    pub miter_limit: f64,
    pub flatness: f64,
    pub alpha: f32,
    pub ctm: CGAffineTransform,
    pub text_matrix: CGAffineTransform,
    /// The device pixels around the clip.
    pub clip_rect: Option<CGRect>,
    /// For a clip that is not a rectangle: how much of each device pixel is inside.
    pub clip_mask: Option<Arc<Vec<u8>>>,
    /// Lengths of dashes and gaps in turn, and how far into them a line begins.
    pub dash: Option<Arc<(Vec<f64>, f64)>>,
    pub shadow: Option<Shadow>,
    pub blend_mode: i32,
    pub interpolation_quality: i32,
    pub text_drawing_mode: i32,
    pub cg_font: usize,
    pub font_size: f64,
    pub allows_antialiasing: bool,
    pub should_antialias: bool,
    pub allows_font_smoothing: bool,
    pub should_smooth_fonts: bool,
    pub allows_font_subpixel_positioning: bool,
    pub should_subpixel_position_fonts: bool,
    pub allows_font_subpixel_quantization: bool,
    pub should_subpixel_quantize_fonts: bool,
}

impl Default for GState {
    fn default() -> Self {
        Self {
            fill_color: [0.0, 0.0, 0.0, 1.0],
            fill_pattern: None,
            pattern_phase: (0.0, 0.0),
            stroke_color: [0.0, 0.0, 0.0, 1.0],
            fill_parts: crate::drawing_more::Parts::Grey,
            stroke_parts: crate::drawing_more::Parts::Grey,
            smoothing_style: 0,
            line_width: 1.0,
            line_cap: 0,
            line_join: 0,
            miter_limit: 10.0,
            flatness: 0.5,
            alpha: 1.0,
            ctm: CGAffineTransform::default(),
            text_matrix: CGAffineTransform::default(),
            clip_rect: None,
            clip_mask: None,
            dash: None,
            shadow: None,
            blend_mode: 0,
            interpolation_quality: 0,
            text_drawing_mode: 0, // kCGTextFill
            cg_font: 0,
            font_size: 12.0,
            allows_antialiasing: true,
            should_antialias: true,
            allows_font_smoothing: true,
            should_smooth_fonts: true,
            allows_font_subpixel_positioning: true,
            should_subpixel_position_fonts: true,
            allows_font_subpixel_quantization: true,
            should_subpixel_quantize_fonts: true,
        }
    }
}
