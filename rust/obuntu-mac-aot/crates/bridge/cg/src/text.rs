//! CoreText bridge (`CTFont`, `CTLine`) rendering crisp FreeType 2 + HarfBuzz + Fontconfig
//! glyphs directly into `CGContext` RGBA8888 surfaces.

use crate::context::CGContext;
use obuntu_bridge_wayland::TextEngine;

#[derive(Debug, Clone)]
pub struct CTFont {
    pub family: String,
    pub font_path: String,
    pub size_pt: f64,
}

impl CTFont {
    pub fn styled(family: &str, size_pt: f64, bold: bool) -> Self {
        CTFont { family: family.to_owned(), ..Self::new(&if bold { format!("{family}:bold") } else { family.to_owned() }, size_pt) }
    }

    pub fn new(family: &str, size_pt: f64) -> Self {
        let eng = TextEngine::global();
        let font_path = eng
            .resolve_font_path(family)
            .or_else(|| eng.resolve_font_path("sans-serif"))
            .unwrap_or_default();
        Self {
            family: family.to_owned(),
            font_path,
            size_pt: size_pt.max(6.0),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CFAttributedString {
    pub text: String,
    pub font: CTFont,
    pub color: Option<[f32; 4]>,
}

impl CFAttributedString {
    pub fn new(text: impl Into<String>, font: CTFont, color: Option<[f32; 4]>) -> Self {
        Self { text: text.into(), font, color }
    }
}

#[derive(Debug, Clone)]
pub struct CTLine {
    pub text: String,
    pub font: CTFont,
    pub color: Option<[f32; 4]>,
}

impl CTLine {
    pub fn from_attributed(attr: &CFAttributedString) -> Self {
        Self {
            text: attr.text.clone(),
            font: attr.font.clone(),
            color: attr.color,
        }
    }

    pub fn new(text: impl Into<String>, font: CTFont, color: Option<[f32; 4]>) -> Self {
        Self { text: text.into(), font, color }
    }

    /// Measure total horizontal advance width in pixels via HarfBuzz shaping.
    pub fn measure_width(&self) -> f64 {
        let eng = TextEngine::global();
        let shaped = eng.shape_with_fallback(&self.font.font_path, &self.text, self.font.size_pt);
        let total_26_6: i64 = shaped.iter().map(|(_, g)| g.x_advance as i64).sum();
        (total_26_6 as f64) / 64.0
    }

    /// Draw shaped & rasterized FreeType glyphs into `ctx` at its current text position.
    pub fn draw(&self, ctx: &mut CGContext) {
        let (x, y) = (ctx.text_x, ctx.text_y);
        self.draw_at(ctx, x, y);
    }

    /// Draw shaped & rasterized FreeType glyphs into `ctx` at baseline `(baseline_x, baseline_y)`.
    pub fn draw_at(&self, ctx: &mut CGContext, baseline_x: f64, baseline_y: f64) {
        let eng = TextEngine::global();
        // Glyphs are drawn at the size they have in device pixels.
        let run = eng.render_text_run(&self.font.font_path, &self.text, self.font.size_pt * ctx.scale());
        let (bx, by) = ctx.device_matrix().apply(baseline_x, baseline_y);
        let (bx_i, by_i) = (bx.round() as i32, by.round() as i32);

        let saved_fill = ctx.gstate.fill_color;
        if let Some(c) = self.color {
            ctx.gstate.fill_color = c;
        }
        for (gx, gy, glyph) in run {
            if let Some(color) = &glyph.color {
                draw_picture(ctx, bx_i + gx, by_i + gy, glyph.width, color);
            } else if glyph.width > 0 && glyph.height > 0 {
                ctx.blend_alpha_mask(bx_i + gx, by_i + gy, glyph.width, glyph.height, &glyph.bitmap);
            }
        }
        ctx.gstate.fill_color = saved_fill;
    }
}

/// Draws a glyph that has its own colours.
pub(crate) fn draw_picture(ctx: &mut CGContext, left: i32, top: i32, width: u32, color: &[u8]) {
    let part = |v: u8| v as f32 / 255.0;
    for (i, p) in color.chunks_exact(4).enumerate().filter(|(_, p)| p[3] > 0) {
        let (x, y) = (i as i32 % width as i32, i as i32 / width as i32);
        ctx.blend_pixel(left + x, top + y, [part(p[0]), part(p[1]), part(p[2]), 1.0], part(p[3]));
    }
}

/// Convenience helper for AppKit/CG to draw crisp native text at `(baseline_x, baseline_y)`.
pub fn draw_text_in_context(
    ctx: &mut CGContext,
    text: &str,
    family: &str,
    size_pt: f64,
    color: [f32; 4],
    baseline_x: f64,
    baseline_y: f64,
) -> f64 {
    let font = CTFont::new(family, size_pt);
    let line = CTLine::new(text, font, Some(color));
    line.draw_at(ctx, baseline_x, baseline_y);
    line.measure_width()
}
