//! CoreGraphics 2D RGBA8888 software rasterizer (`CGContext`, paths, CTM, alpha blending).

pub use crate::types::{
    CGAffineTransform, CGColor, CGColorSpace, CGImage, CGPoint, CGRect, CGSize, GState,
};

use crate::pixel_format::PixelFormat;
use crate::raster::{FillRule, StrokeStyle, Subpath};
use crate::types::Shadow;
use std::sync::Arc;

#[derive(Debug, Clone, Copy)]
enum PathCmd {
    MoveTo(f64, f64),
    LineTo(f64, f64),
    Close,
}

/// What a transparency layer is drawn over, to go back to when it ends.
struct Layer {
    data: Vec<u8>,
    external: *mut u8,
    bytes_per_row: usize,
    format: PixelFormat,
}

/// CoreGraphics 2D RGBA8888 bitmap drawing context.
pub struct CGContext {
    pub width: u32,
    pub height: u32,
    pub bytes_per_row: usize,
    pub bits_per_component: usize,
    pub bits_per_pixel: usize,
    pub bitmap_info: u32,
    /// Takes the space drawing starts in to device rows, which count from the top.
    pub(crate) base: CGAffineTransform,
    pub format: PixelFormat,
    owned_data: Vec<u8>,
    external_data: *mut u8,
    pub gstate: GState,
    gstate_stack: Vec<GState>,
    path: Vec<PathCmd>,
    layers: Vec<Layer>,
    pub text_x: f64,
    pub text_y: f64,
}

unsafe impl Send for CGContext {}

/// Lays a row of pixels over another, both red, green, blue and alpha.
fn over(row: &mut [u8], from: &[u8]) {
    if from.chunks_exact(4).all(|p| p[3] == 255) {
        row.copy_from_slice(from);
        return;
    }
    for (s, d) in from.chunks_exact(4).zip(row.chunks_exact_mut(4)) {
        let sa = s[3];
        match sa {
            0 => {}
            255 => d.copy_from_slice(s),
            _ if d[3] == 255 => {
                let a = sa as u32;
                let inv = 255 - a;
                d[0] = ((s[0] as u32 * a + d[0] as u32 * inv + 127) / 255) as u8;
                d[1] = ((s[1] as u32 * a + d[1] as u32 * inv + 127) / 255) as u8;
                d[2] = ((s[2] as u32 * a + d[2] as u32 * inv + 127) / 255) as u8;
            }
            _ => {
                let saf = sa as f32 * (1.0 / 255.0);
                let inv = 1.0 - saf;
                let daf = d[3] as f32 * (1.0 / 255.0);
                let da_inv = daf * inv;
                let oa = (saf + da_inv).clamp(0.0, 1.0);
                if oa > 0.0 {
                    let inv_oa = 1.0 / oa;
                    d[0] = ((s[0] as f32 * saf + d[0] as f32 * da_inv) * inv_oa).clamp(0.0, 255.0) as u8;
                    d[1] = ((s[1] as f32 * saf + d[1] as f32 * da_inv) * inv_oa).clamp(0.0, 255.0) as u8;
                    d[2] = ((s[2] as f32 * saf + d[2] as f32 * da_inv) * inv_oa).clamp(0.0, 255.0) as u8;
                }
                d[3] = (oa * 255.0) as u8;
            }
        }
    }
}

impl CGContext {
    pub fn new(width: u32, height: u32) -> Self {
        unsafe { Self::from_raw(std::ptr::null_mut(), width, height, 0) }
    }

    /// A context like those apps make with `CGBitmapContextCreate`: any supported pixel
    /// format, and coordinates that count up from the bottom-left corner.
    ///
    /// # Safety
    /// If `data` is non-null, it must stay valid for `bytes_per_row * height` bytes for the
    /// lifetime of the context.
    pub unsafe fn bitmap(data: *mut u8, width: u32, height: u32, bytes_per_row: usize, format: PixelFormat) -> Option<Self> {
        let mut ctx = unsafe { Self::with_format(data, width, height, bytes_per_row, format) }?;
        ctx.base = CGAffineTransform { a: 1.0, b: 0.0, c: 0.0, d: -1.0, tx: 0.0, ty: ctx.height as f64 };
        Some(ctx)
    }

    /// An RGBA context whose rows and coordinates both count down from the top.
    ///
    /// # Safety
    /// As [`Self::bitmap`].
    pub unsafe fn from_raw(external_ptr: *mut u8, width: u32, height: u32, bytes_per_row: usize) -> Self {
        let row = bytes_per_row.max(width.max(1) as usize * 4);
        unsafe { Self::with_format(external_ptr, width, height, row, PixelFormat::RGBA) }.expect("the row is long enough")
    }

    unsafe fn with_format(data: *mut u8, width: u32, height: u32, bytes_per_row: usize, format: PixelFormat) -> Option<Self> {
        let (w, h) = (width.max(1), height.max(1));
        let shortest = w as usize * format.bytes;
        let bpr = if bytes_per_row == 0 { shortest } else { bytes_per_row };
        if bpr < shortest {
            return None;
        }
        let owned_data = if data.is_null() { vec![0u8; bpr * h as usize] } else { Vec::new() };
        Some(Self {
            width: w,
            height: h,
            bytes_per_row: bpr,
            bits_per_component: 8,
            bits_per_pixel: format.bytes * 8,
            bitmap_info: 1,
            base: CGAffineTransform::IDENTITY,
            format,
            owned_data,
            external_data: data,
            gstate: GState::default(),
            gstate_stack: Vec::new(),
            path: Vec::new(),
            layers: Vec::new(),
            text_x: 0.0,
            text_y: 0.0,
        })
    }

    /// The transform from user space to device pixels.
    pub fn device_matrix(&self) -> CGAffineTransform {
        self.gstate.ctm.concat(self.base)
    }

    pub fn data_ptr(&mut self) -> *mut u8 {
        if !self.external_data.is_null() { self.external_data } else { self.owned_data.as_mut_ptr() }
    }

    pub fn pixels(&self) -> &[u8] {
        if !self.external_data.is_null() {
            unsafe { std::slice::from_raw_parts(self.external_data, self.bytes_per_row * (self.height as usize)) }
        } else {
            &self.owned_data
        }
    }

    pub fn pixels_mut(&mut self) -> &mut [u8] {
        let len = self.bytes_per_row * (self.height as usize);
        if !self.external_data.is_null() {
            unsafe { std::slice::from_raw_parts_mut(self.external_data, len) }
        } else {
            &mut self.owned_data
        }
    }

    pub fn to_image(&self) -> CGImage {
        let (w, n) = (self.width as usize, self.format.bytes);
        let mut rgba = Vec::with_capacity(w * self.height as usize * 4);
        for row in self.pixels().chunks(self.bytes_per_row).take(self.height as usize) {
            if self.format == PixelFormat::RGBA {
                rgba.extend_from_slice(&row[..w * 4]);
            } else {
                for p in row[..w * n].chunks_exact(n) {
                    rgba.extend(self.format.read(p).map(|v| (v * 255.0 + 0.5) as u8));
                }
            }
        }
        CGImage { width: self.width, height: self.height, rgba }
    }

    pub fn save_gstate(&mut self) { self.gstate_stack.push(self.gstate.clone()); }
    pub fn restore_gstate(&mut self) { if let Some(s) = self.gstate_stack.pop() { self.gstate = s; } }
    pub fn set_rgb_fill_color(&mut self, r: f32, g: f32, b: f32, a: f32) {
        self.gstate.fill_color = [r, g, b, a];
        self.gstate.fill_parts = crate::drawing_more::Parts::Rgb;
        self.gstate.fill_pattern = None;
    }
    pub fn set_rgb_stroke_color(&mut self, r: f32, g: f32, b: f32, a: f32) {
        self.gstate.stroke_color = [r, g, b, a];
        self.gstate.stroke_parts = crate::drawing_more::Parts::Rgb;
    }
    pub fn set_line_width(&mut self, w: f64) { self.gstate.line_width = w.max(0.0); }
    pub fn set_alpha(&mut self, a: f32) { self.gstate.alpha = a.clamp(0.0, 1.0); }

    pub fn concat_ctm(&mut self, transform: CGAffineTransform) {
        self.gstate.ctm = transform.concat(self.gstate.ctm);
    }

    pub fn translate_ctm(&mut self, tx: f64, ty: f64) {
        self.concat_ctm(CGAffineTransform::translation(tx, ty));
    }

    pub fn scale_ctm(&mut self, sx: f64, sy: f64) {
        self.concat_ctm(CGAffineTransform::scale(sx, sy));
    }

    pub fn rotate_ctm(&mut self, angle: f64) {
        self.concat_ctm(CGAffineTransform::rotation(angle));
    }

    pub fn get_ctm(&self) -> CGAffineTransform {
        self.gstate.ctm
    }

    pub fn clip_to_rect(&mut self, rect: CGRect) {
        let mut path = crate::cg_path::CGPath::new();
        path.add_rect(None, rect);
        let kept = std::mem::take(&mut self.path);
        crate::cg_path::replay_path_into_context(self, &path);
        self.clip_current_path(FillRule::NonZero);
        self.path = kept;
    }

    pub fn reset_clip(&mut self) {
        self.gstate.clip_rect = None;
        self.gstate.clip_mask = None;
    }

    /// Clipping only ever makes the clip smaller.
    fn clip_to_device_rect(&mut self, (x0, y0, x1, y1): (f64, f64, f64, f64)) {
        let c = self.gstate.clip_rect.unwrap_or(CGRect::new(0.0, 0.0, self.width as f64, self.height as f64));
        let (l, t) = (c.origin.x.max(x0), c.origin.y.max(y0));
        let (r, b) = ((c.origin.x + c.size.width).min(x1), (c.origin.y + c.size.height).min(y1));
        self.gstate.clip_rect = Some(CGRect::new(l, t, (r - l).max(0.0), (b - t).max(0.0)));
    }

    /// Makes the clip what is inside both it and `shape`, a coverage of every pixel.
    pub(crate) fn clip_to_coverage(&mut self, mut shape: Vec<u8>) {
        if let Some(old) = &self.gstate.clip_mask {
            shape.iter_mut().zip(old.iter()).for_each(|(s, &o)| *s = (*s as u32 * o as u32 / 255) as u8);
        }
        self.gstate.clip_mask = Some(Arc::new(shape));
    }

    /// Clips to the current path, which is used up. An empty path leaves nothing.
    pub fn clip_current_path(&mut self, rule: FillRule) {
        let path = self.take_device_path();
        let points = || path.iter().flat_map(|s| s.points.iter());
        let low = points().fold((f64::INFINITY, f64::INFINITY), |a, p| (a.0.min(p.0), a.1.min(p.1)));
        let high = points().fold((f64::NEG_INFINITY, f64::NEG_INFINITY), |a, p| (a.0.max(p.0), a.1.max(p.1)));
        if low.0 > high.0 {
            return self.clip_to_device_rect((0.0, 0.0, 0.0, 0.0));
        }
        self.clip_to_device_rect((low.0, low.1, high.0, high.1));
        let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
        let on_edges = |p: &(f64, f64)| (near(p.0, low.0) || near(p.0, high.0)) && (near(p.1, low.1) || near(p.1, high.1));
        let is_rect = path.len() == 1 && (4..=5).contains(&path[0].points.len()) && path[0].points.iter().all(on_edges);
        if is_rect {
            return;
        }
        let w = self.width as usize;
        let mut shape = vec![0u8; w * self.height as usize];
        crate::raster::fill(&path, rule, self.width, self.height, |x, y, c| shape[y as usize * w + x as usize] = (c * 255.0 + 0.5) as u8);
        self.clip_to_coverage(shape);
    }

    /// Clips to an image laid over `rect`: a mask's dark parts, or an image's opaque ones, show.
    pub fn clip_to_image(&mut self, rect: CGRect, img: &CGImage) {
        let mut layer = CGContext::new(self.width, self.height);
        layer.gstate.ctm = self.gstate.ctm;
        layer.base = self.base;
        layer.draw_image(rect, img);
        // A picture without see-through parts, as masks are, lets through what is light.
        let opaque = img.rgba.chunks_exact(4).all(|p| p[3] == 255);
        let light = |p: &[u8]| (p[0] as u32 * 54 + p[1] as u32 * 183 + p[2] as u32 * 19) / 256;
        let shape = layer.pixels().chunks_exact(4).map(|p| if opaque { (light(p) * p[3] as u32 / 255) as u8 } else { p[3] }).collect();
        self.clip_to_rect(rect);
        self.clip_to_coverage(shape);
    }

    pub fn draw_path(&mut self, mode: i32) {
        // kCGPathFill=0, kCGPathEOFill=1, kCGPathStroke=2, kCGPathFillStroke=3, kCGPathEOFillStroke=4
        let rule = if matches!(mode, 1 | 4) { FillRule::EvenOdd } else { FillRule::NonZero };
        match mode {
            2 => self.stroke_path(),
            3 | 4 => {
                let saved = self.path.clone();
                self.fill_path_with_rule(rule);
                self.path = saved;
                self.stroke_path();
            }
            _ => self.fill_path_with_rule(rule),
        }
    }

    pub fn fill_ellipse_in_rect(&mut self, rect: CGRect) {
        let mut p = crate::cg_path::CGPath::new();
        p.add_ellipse_in_rect(None, rect);
        self.begin_path();
        crate::cg_path::replay_path_into_context(self, &p);
        self.fill_path();
    }

    pub fn clip_bounding_box(&self) -> CGRect {
        let dev = self.gstate.clip_rect.unwrap_or_else(|| {
            CGRect::new(0.0, 0.0, self.width as f64, self.height as f64)
        });
        let inv = self.device_matrix().invert();
        let corners = [
            inv.apply_point(CGPoint { x: dev.origin.x, y: dev.origin.y }),
            inv.apply_point(CGPoint { x: dev.origin.x + dev.size.width, y: dev.origin.y }),
            inv.apply_point(CGPoint { x: dev.origin.x, y: dev.origin.y + dev.size.height }),
            inv.apply_point(CGPoint { x: dev.origin.x + dev.size.width, y: dev.origin.y + dev.size.height }),
        ];
        let min_x = corners.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
        let min_y = corners.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
        let max_x = corners.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
        let max_y = corners.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
        CGRect::new(min_x, min_y, max_x - min_x, max_y - min_y)
    }

    pub fn copy_path(&self) -> crate::cg_path::CGPath {
        let mut p = crate::cg_path::CGPath::new();
        for &cmd in &self.path {
            match cmd {
                PathCmd::MoveTo(x, y) => p.move_to(None, x, y),
                PathCmd::LineTo(x, y) => p.add_line_to(None, x, y),
                PathCmd::Close => p.close_subpath(),
            }
        }
        p
    }

    pub fn replace_path_with_stroked_path(&mut self) {
        let to_user = self.device_matrix().invert();
        let outline = self.device_outline();
        for sub in outline {
            for (i, &(x, y)) in sub.points.iter().enumerate() {
                let (x, y) = to_user.apply(x, y);
                self.path.push(if i == 0 { PathCmd::MoveTo(x, y) } else { PathCmd::LineTo(x, y) });
            }
            self.path.push(PathCmd::Close);
        }
    }

    /// The device pixels that can be drawn on.
    fn drawable(&self) -> (i32, i32, i32, i32) {
        let (w, h) = (self.width as i32, self.height as i32);
        self.gstate.clip_rect.map_or((0, 0, w, h), |r| {
            let (x1, y1) = (r.origin.x + r.size.width, r.origin.y + r.size.height);
            ((r.origin.x.floor() as i32).max(0), (r.origin.y.floor() as i32).max(0), (x1.ceil() as i32).min(w), (y1.ceil() as i32).min(h))
        })
    }

    /// Fills the clip with the colour stops at what `t` gives for each point, if anything.
    fn shade(&mut self, stops: &[([f32; 4], f64)], options: u32, t: impl Fn(f64, f64) -> Option<f64>) {
        if stops.is_empty() {
            return;
        }
        let (before, after) = (options & 1 != 0, options & 2 != 0);
        let to_user = self.device_matrix().invert();
        let (x0, y0, x1, y1) = self.drawable();
        for y in y0..y1 {
            for x in x0..x1 {
                let (ux, uy) = to_user.apply(x as f64 + 0.5, y as f64 + 0.5);
                if let Some(t) = t(ux, uy).filter(|&t| (t >= 0.0 || before) && (t <= 1.0 || after)) {
                    self.blend_pixel(x, y, gradient_color_at(stops, t.clamp(0.0, 1.0)), 1.0);
                }
            }
        }
    }
    /// A gradient from `start` to `end`; options: 1 goes on before the start, 2 after the end.
    pub fn draw_linear_stops(&mut self, start: CGPoint, end: CGPoint, stops: &[([f32; 4], f64)], options: u32) {
        let (dx, dy) = (end.x - start.x, end.y - start.y);
        let length = dx * dx + dy * dy;
        if length > 1e-12 {
            self.shade(stops, options, |x, y| Some(((x - start.x) * dx + (y - start.y) * dy) / length));
        }
    }
    /// A gradient between two circles, the later part on top.
    pub fn draw_radial_stops(&mut self, (c0, r0): (CGPoint, f64), (c1, r1): (CGPoint, f64), stops: &[([f32; 4], f64)], options: u32) {
        let (dx, dy, dr) = (c1.x - c0.x, c1.y - c0.y, r1 - r0);
        let a = dx * dx + dy * dy - dr * dr;
        let (before, after) = (options & 1 != 0, options & 2 != 0);
        self.shade(stops, options, |x, y| {
            // The largest t whose circle, of a radius not below nothing, passes through the point.
            let (px, py) = (x - c0.x, y - c0.y);
            let (b, c) = (px * dx + py * dy + r0 * dr, px * px + py * py - r0 * r0);
            let fits = |t: f64| r0 + t * dr >= 0.0 && (t >= 0.0 || before) && (t <= 1.0 || after);
            if a.abs() < 1e-9 {
                return (b.abs() > 1e-12).then(|| c / (2.0 * b)).filter(|&t| fits(t));
            }
            let root = b * b - a * c;
            if root < 0.0 {
                return None;
            }
            let (t0, t1) = ((b + root.sqrt()) / a, (b - root.sqrt()) / a);
            [t0.max(t1), t0.min(t1)].into_iter().find(|&t| fits(t))
        });
    }

    pub fn draw_linear_gradient(&mut self, start: CGPoint, end: CGPoint, c0: [f32; 4], c1: [f32; 4], options: u32) {
        self.draw_linear_stops(start, end, &[(c0, 0.0), (c1, 1.0)], options);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_radial_gradient(&mut self, start: CGPoint, start_radius: f64, end: CGPoint, end_radius: f64, c0: [f32; 4], c1: [f32; 4], options: u32) {
        self.draw_radial_stops((start, start_radius), (end, end_radius), &[(c0, 0.0), (c1, 1.0)], options);
    }

    /// Conic (angular) gradient around `center`: colour stops are spread over the sweep
    /// from `start_angle` to `end_angle` (radians, clockwise from the positive x axis in
    /// device space). Points outside the sweep take the nearest end colour.
    pub fn draw_conic_gradient(
        &mut self,
        center: CGPoint,
        start_angle: f64,
        end_angle: f64,
        stops: &[([f32; 4], f64)],
    ) {
        if stops.is_empty() {
            return;
        }
        let c = self.device_matrix().apply(center.x, center.y);
        let sweep = end_angle - start_angle;
        let (x0, y0, x1, y1) = self.drawable();
        let tau = std::f64::consts::TAU;
        for y in y0..y1 {
            let fy = y as f64 + 0.5;
            for x in x0..x1 {
                let fx = x as f64 + 0.5;
                let a = (fy - c.1).atan2(fx - c.0);
                let t = if sweep.abs() < 1e-9 {
                    0.0
                } else {
                    ((a - start_angle).rem_euclid(tau) / sweep).clamp(0.0, 1.0)
                };
                self.blend_pixel(x, y, gradient_color_at(stops, t), 1.0);
            }
        }
    }

    #[inline]
    fn in_clip(&self, x: i32, y: i32) -> bool {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return false;
        }
        if let Some(c) = self.gstate.clip_rect {
            let (fx, fy) = (x as f64, y as f64);
            fx >= c.origin.x && fy >= c.origin.y && fx < c.origin.x + c.size.width && fy < c.origin.y + c.size.height
        } else {
            true
        }
    }

    /// Draws a row of pixels (red, green, blue, alpha) that fall exactly on the context's.
    pub fn blend_row(&mut self, x: i32, y: i32, rgba: &[u8]) {
        let g = &self.gstate;
        if self.format != PixelFormat::RGBA || g.blend_mode != 0 || g.clip_mask.is_some() || g.alpha < 0.999 {
            for (i, p) in rgba.chunks_exact(4).enumerate() {
                self.blend_pixel(x + i as i32, y, [0, 1, 2, 3].map(|c| p[c] as f32 / 255.0), 1.0);
            }
            return;
        }
        let (x0, y0, x1, y1) = self.clip_bounds(x, y, x + (rgba.len() / 4) as i32, y + 1);
        if x0 < x1 && y0 < y1 {
            let at = y as usize * self.bytes_per_row + x0 as usize * 4;
            let from = &rgba[(x0 - x) as usize * 4..(x1 - x) as usize * 4];
            over(&mut self.pixels_mut()[at..at + from.len()], from);
        }
    }

    /// Porter-Duff Source-Over alpha blend a single pixel at device coordinates `(x, y)`.
    #[inline]
    pub fn blend_pixel(&mut self, x: i32, y: i32, color: [f32; 4], coverage: f32) {
        if !self.in_clip(x, y) { return; }
        let coverage = match &self.gstate.clip_mask {
            Some(m) => coverage * m[y as usize * self.width as usize + x as usize] as f32 / 255.0,
            None => coverage,
        };
        if self.gstate.blend_mode != 0 {
            return self.blend_with_mode(x, y, color, coverage);
        }
        let sa = (color[3] * self.gstate.alpha * coverage).clamp(0.0, 1.0);
        if sa <= 0.0 { return; }
        let format = self.format;
        let off = (y as usize) * self.bytes_per_row + (x as usize) * format.bytes;
        let buf = self.pixels_mut();
        if format != PixelFormat::RGBA {
            let p = &mut buf[off..off + format.bytes];
            let d = format.read(p);
            let (inv, oa) = (1.0 - sa, sa + d[3] * (1.0 - sa));
            let mix = |i: usize| (color[i].clamp(0.0, 1.0) * sa + d[i] * d[3] * inv) / oa;
            format.write(p, [mix(0), mix(1), mix(2), oa]);
            return;
        }
        if sa >= 0.999 {
            buf[off] = (color[0].clamp(0.0, 1.0) * 255.0) as u8;
            buf[off + 1] = (color[1].clamp(0.0, 1.0) * 255.0) as u8;
            buf[off + 2] = (color[2].clamp(0.0, 1.0) * 255.0) as u8;
            buf[off + 3] = 255;
            return;
        }
        let inv = 1.0 - sa;
        let dr = buf[off] as f32 / 255.0;
        let dg = buf[off + 1] as f32 / 255.0;
        let db = buf[off + 2] as f32 / 255.0;
        let da = buf[off + 3] as f32 / 255.0;
        let oa = (sa + da * inv).clamp(0.0, 1.0);
        let sr = color[0].clamp(0.0, 1.0);
        let sg = color[1].clamp(0.0, 1.0);
        let sb = color[2].clamp(0.0, 1.0);
        if oa > 0.0 {
            buf[off] = (((sr * sa + dr * da * inv) / oa).clamp(0.0, 1.0) * 255.0) as u8;
            buf[off + 1] = (((sg * sa + dg * da * inv) / oa).clamp(0.0, 1.0) * 255.0) as u8;
            buf[off + 2] = (((sb * sa + db * da * inv) / oa).clamp(0.0, 1.0) * 255.0) as u8;
        }
        buf[off + 3] = (oa * 255.0) as u8;
    }

    /// `blend_pixel` in one of the other `CGBlendMode`s.
    fn blend_with_mode(&mut self, x: i32, y: i32, color: [f32; 4], coverage: f32) {
        let (format, mode) = (self.format, self.gstate.blend_mode);
        let sa = (color[3] * self.gstate.alpha).clamp(0.0, 1.0);
        let off = y as usize * self.bytes_per_row + x as usize * format.bytes;
        let p = &mut self.pixels_mut()[off..off + format.bytes];
        let d = format.read(p);
        // Colours times their opacity, which is how the sums below are written.
        let s4 = [color[0].clamp(0.0, 1.0) * sa, color[1].clamp(0.0, 1.0) * sa, color[2].clamp(0.0, 1.0) * sa, sa];
        let d4 = [d[0] * d[3], d[1] * d[3], d[2] * d[3], d[3]];
        let mixed = crate::blend::blend(mode, s4, d4);
        // Part of a pixel is that much of the way there.
        let out: [f32; 4] = std::array::from_fn(|i| d4[i] + (mixed[i] - d4[i]) * coverage);
        let a = out[3].clamp(0.0, 1.0);
        let part = |v: f32| if a > 0.0 { (v / a).clamp(0.0, 1.0) } else { 0.0 };
        format.write(p, [part(out[0]), part(out[1]), part(out[2]), a]);
    }

    /// Starts drawing on a clear sheet, which [`Self::end_layer`] puts down in one piece.
    pub fn begin_layer(&mut self) {
        self.save_gstate();
        let empty = vec![0u8; self.width as usize * 4 * self.height as usize];
        self.layers.push(Layer {
            data: std::mem::replace(&mut self.owned_data, empty),
            external: std::mem::replace(&mut self.external_data, std::ptr::null_mut()),
            bytes_per_row: std::mem::replace(&mut self.bytes_per_row, self.width as usize * 4),
            format: std::mem::replace(&mut self.format, PixelFormat::RGBA),
        });
        (self.gstate.alpha, self.gstate.blend_mode, self.gstate.shadow) = (1.0, 0, None);
    }
    /// Puts down what was drawn since [`Self::begin_layer`], with the opacity, blend mode and
    /// shadow there were then.
    pub fn end_layer(&mut self) {
        let Some(below) = self.layers.pop() else { return };
        let sheet = std::mem::replace(&mut self.owned_data, below.data);
        (self.external_data, self.bytes_per_row, self.format) = (below.external, below.bytes_per_row, below.format);
        self.restore_gstate();
        let w = self.width as usize;
        // What was drawn was clipped already.
        let clip = (self.gstate.clip_rect.take(), self.gstate.clip_mask.take());
        if let Some(s) = self.gstate.shadow {
            (self.gstate.clip_rect, self.gstate.clip_mask) = clip.clone();
            let shape: Vec<u8> = sheet.chunks_exact(4).map(|p| p[3]).collect();
            self.cast(&shape, s);
            (self.gstate.clip_rect, self.gstate.clip_mask) = (None, None);
        }
        for (y, row) in sheet.chunks_exact(w.max(1) * 4).enumerate().filter(|(_, r)| r.chunks_exact(4).any(|p| p[3] != 0)) {
            self.blend_row(0, y as i32, row);
        }
        (self.gstate.clip_rect, self.gstate.clip_mask) = clip;
    }
    /// Draws the shadow of a shape, given how much of each pixel it covers.
    fn cast(&mut self, shape: &[u8], s: Shadow) {
        let (w, h) = (self.width as usize, self.height as usize);
        let soft = crate::blend::blur(shape, w, h, s.blur * 0.5);
        let (dx, dy) = (s.offset.0.round() as i32, s.offset.1.round() as i32);
        for (i, &c) in soft.iter().enumerate().filter(|(_, &c)| c != 0) {
            self.blend_pixel((i % w) as i32 + dx, (i / w) as i32 + dy, s.color, c as f32 / 255.0);
        }
    }
    /// Draws, with a shadow if one is set.
    fn shadowed(&mut self, draw: impl FnOnce(&mut Self)) {
        if self.gstate.shadow.is_none() {
            return draw(self);
        }
        self.begin_layer();
        draw(self);
        self.end_layer();
    }

    pub fn clear_rect(&mut self, rect: CGRect) {
        let (x0, y0, x1, y1) = self.transform_rect_bounds(rect);
        let (bpr, n) = (self.bytes_per_row, self.format.bytes);
        if x1 > x0 {
            for row in self.pixels_mut().chunks_mut(bpr).take(y1.max(0) as usize).skip(y0 as usize) {
                row[x0 as usize * n..x1 as usize * n].fill(0);
            }
        }
    }

    #[inline]
    fn clip_bounds(&self, mut x0: i32, mut y0: i32, mut x1: i32, mut y1: i32) -> (i32, i32, i32, i32) {
        x0 = x0.max(0);
        y0 = y0.max(0);
        x1 = x1.min(self.width as i32);
        y1 = y1.min(self.height as i32);
        if let Some(c) = self.gstate.clip_rect {
            x0 = x0.max(c.origin.x.ceil() as i32);
            y0 = y0.max(c.origin.y.ceil() as i32);
            x1 = x1.min((c.origin.x + c.size.width).ceil() as i32);
            y1 = y1.min((c.origin.y + c.size.height).ceil() as i32);
        }
        (x0, y0, x1, y1)
    }

    /// Vectorizable fast horizontal/rectangular fill for RGBA contexts without clip masks or
    /// non-normal blend modes. Matches `blend_pixel` output while hoisting clip, format, and
    /// color calculations out of the inner pixel loop.
    fn fill_box_fast(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: [f32; 4]) {
        let (x0, y0, x1, y1) = self.clip_bounds(x0, y0, x1, y1);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        // What was there does not count when the colour is solid, or put in place of all.
        const CLEAR: i32 = 16;
        const COPY: i32 = 17;
        let own = (color[3] * self.gstate.alpha).clamp(0.0, 1.0);
        let mode = self.gstate.blend_mode;
        if self.gstate.clip_mask.is_none() && (mode == CLEAR || mode == COPY || mode == 0 && own >= 0.999 && self.format != PixelFormat::RGBA) {
            let mut one = [0u8; 16];
            let n = self.format.bytes;
            if mode != CLEAR && own > 0.0 {
                let c = [0, 1, 2].map(|i: usize| color[i].clamp(0.0, 1.0));
                self.format.write(&mut one[..n], [c[0], c[1], c[2], own]);
            } else {
                self.format.write(&mut one[..n], [0.0; 4]);
            }
            let bpr = self.bytes_per_row;
            let buf = self.pixels_mut();
            for y in y0 as usize..y1 as usize {
                let row = &mut buf[y * bpr + x0 as usize * n..y * bpr + x1 as usize * n];
                row.chunks_exact_mut(n).for_each(|p| p.copy_from_slice(&one[..n]));
            }
            return;
        }
        if self.gstate.clip_mask.is_some() || self.gstate.blend_mode != 0 || self.format != PixelFormat::RGBA {
            for y in y0..y1 {
                for x in x0..x1 {
                    self.blend_pixel(x, y, color, 1.0);
                }
            }
            return;
        }
        let sa = (color[3] * self.gstate.alpha).clamp(0.0, 1.0);
        if sa <= 0.0 {
            return;
        }
        let bpr = self.bytes_per_row;
        let (ux0, ux1) = (x0 as usize * 4, x1 as usize * 4);
        if sa >= 0.999 {
            let px = [
                (color[0].clamp(0.0, 1.0) * 255.0) as u8,
                (color[1].clamp(0.0, 1.0) * 255.0) as u8,
                (color[2].clamp(0.0, 1.0) * 255.0) as u8,
                255u8,
            ];
            let buf = self.pixels_mut();
            for y in y0 as usize..y1 as usize {
                let row = &mut buf[y * bpr + ux0..y * bpr + ux1];
                for chunk in row.chunks_exact_mut(4) {
                    chunk.copy_from_slice(&px);
                }
            }
            return;
        }
        let inv = 1.0 - sa;
        let sr = color[0].clamp(0.0, 1.0);
        let sg = color[1].clamp(0.0, 1.0);
        let sb = color[2].clamp(0.0, 1.0);
        let sra = sr * sa;
        let sga = sg * sa;
        let sba = sb * sa;
        let sra255 = sra * 255.0;
        let sga255 = sga * 255.0;
        let sba255 = sba * 255.0;
        let buf = self.pixels_mut();
        for y in y0 as usize..y1 as usize {
            let row = &mut buf[y * bpr + ux0..y * bpr + ux1];
            for p in row.chunks_exact_mut(4) {
                if p[3] == 255 {
                    p[0] = (sra255 + p[0] as f32 * inv).clamp(0.0, 255.0) as u8;
                    p[1] = (sga255 + p[1] as f32 * inv).clamp(0.0, 255.0) as u8;
                    p[2] = (sba255 + p[2] as f32 * inv).clamp(0.0, 255.0) as u8;
                } else {
                    let da = p[3] as f32 * (1.0 / 255.0);
                    let da_inv = da * inv;
                    let oa = (sa + da_inv).clamp(0.0, 1.0);
                    if oa > 0.0 {
                        let scale = 255.0 / oa;
                        let dscale = da_inv * (1.0 / 255.0);
                        p[0] = ((sra + p[0] as f32 * dscale) * scale).clamp(0.0, 255.0) as u8;
                        p[1] = ((sga + p[1] as f32 * dscale) * scale).clamp(0.0, 255.0) as u8;
                        p[2] = ((sba + p[2] as f32 * dscale) * scale).clamp(0.0, 255.0) as u8;
                    }
                    p[3] = (oa * 255.0) as u8;
                }
            }
        }
    }

    pub fn fill_rect(&mut self, rect: CGRect) {
        let m = self.device_matrix();
        let upright = m.b.abs() < 1e-9 && m.c.abs() < 1e-9 || m.a.abs() < 1e-9 && m.d.abs() < 1e-9;
        if !upright || self.gstate.shadow.is_some() || self.gstate.fill_pattern.is_some() {
            let kept = std::mem::take(&mut self.path);
            let mut path = crate::cg_path::CGPath::new();
            path.add_rect(None, rect);
            crate::cg_path::replay_path_into_context(self, &path);
            self.fill_path();
            self.path = kept;
            return;
        }
        let (x0, y0, x1, y1) = self.transform_rect_bounds(rect);
        let color = self.gstate.fill_color;
        self.fill_box_fast(x0, y0, x1, y1, color);
    }

    pub fn fill_rounded_rect(&mut self, rect: CGRect, radius: f64) {
        let r = radius.min(rect.size.width * 0.5).min(rect.size.height * 0.5).max(0.0) * self.scale();
        if r <= 0.5 {
            self.fill_rect(rect);
            return;
        }
        let (x0, y0) = self.device_matrix().apply(rect.origin.x, rect.origin.y);
        let (x1, y1) = self.device_matrix().apply(rect.origin.x + rect.size.width, rect.origin.y + rect.size.height);
        let (lx, rx) = (x0.min(x1), x0.max(x1));
        let (ty, by) = (y0.min(y1), y0.max(y1));
        let color = self.gstate.fill_color;
        let (ix0, iy0, ix1, iy1) = self.clip_bounds(
            lx.floor() as i32,
            ty.floor() as i32,
            rx.ceil() as i32,
            by.ceil() as i32,
        );
        if ix0 >= ix1 || iy0 >= iy1 {
            return;
        }
        // Fast interior spans (no sqrt needed when inside the corner-free middle band).
        let mid_y0 = ((ty + r).ceil() as i32).clamp(iy0, iy1);
        let mid_y1 = ((by - r).floor() as i32).clamp(mid_y0, iy1);
        let mid_x0 = ((lx + r).ceil() as i32).clamp(ix0, ix1);
        let mid_x1 = ((rx - r).floor() as i32).clamp(mid_x0, ix1);

        // Middle band: full horizontal span is strictly inside if pixel centers fall inside [lx, rx].
        let full_x0 = (lx.ceil() as i32).clamp(ix0, ix1);
        let full_x1 = (rx.floor() as i32).clamp(full_x0, ix1);
        let full_y0 = (ty.ceil() as i32).clamp(iy0, iy1);
        let full_y1 = (by.floor() as i32).clamp(full_y0, iy1);
        if mid_y0 < mid_y1 && full_x0 < full_x1 {
            self.fill_box_fast(full_x0, mid_y0, full_x1, mid_y1, color);
        }
        // Top and bottom flat interior bands between the rounded corners.
        if full_y0 < mid_y0 && mid_x0 < mid_x1 {
            self.fill_box_fast(mid_x0, full_y0, mid_x1, mid_y0, color);
        }
        if mid_y1 < full_y1 && mid_x0 < mid_x1 {
            self.fill_box_fast(mid_x0, mid_y1, mid_x1, full_y1, color);
        }

        // Only run per-pixel SDF evaluation on the thin edge strips and 4 rounded corners.
        let eval_row = |ctx: &mut Self, y: i32, xs: std::ops::Range<i32>| {
            let py = y as f64 + 0.5;
            let dy = (ty + r - py).max(0.0).max(py - (by - r));
            let dy2 = dy * dy;
            for x in xs {
                let px = x as f64 + 0.5;
                let dx = (lx + r - px).max(0.0).max(px - (rx - r));
                let dist = (dx * dx + dy2).sqrt() - r;
                if dist <= 0.5 {
                    let cov = (0.5 - dist).clamp(0.0, 1.0) as f32;
                    ctx.blend_pixel(x, y, color, cov);
                }
            }
        };
        for y in iy0..mid_y0 {
            if y < full_y0 {
                eval_row(self, y, ix0..ix1);
            } else {
                eval_row(self, y, ix0..mid_x0);
                eval_row(self, y, mid_x1..ix1);
            }
        }
        for y in mid_y0..mid_y1 {
            eval_row(self, y, ix0..full_x0);
            eval_row(self, y, full_x1..ix1);
        }
        for y in mid_y1..iy1 {
            if y >= full_y1 {
                eval_row(self, y, ix0..ix1);
            } else {
                eval_row(self, y, ix0..mid_x0);
                eval_row(self, y, mid_x1..ix1);
            }
        }
    }

    pub fn stroke_rect(&mut self, rect: CGRect) {
        let lw = self.gstate.line_width;
        let c = self.gstate.stroke_color;
        let old = self.gstate.fill_color;
        self.gstate.fill_color = c;
        let (x, y, w, h) = (rect.origin.x, rect.origin.y, rect.size.width, rect.size.height);
        self.fill_rect(CGRect::new(x, y, w, lw));
        self.fill_rect(CGRect::new(x, y + h - lw, w, lw));
        self.fill_rect(CGRect::new(x, y, lw, h));
        self.fill_rect(CGRect::new(x + w - lw, y, lw, h));
        self.gstate.fill_color = old;
    }

    pub fn begin_path(&mut self) { self.path.clear(); }
    pub fn move_to(&mut self, x: f64, y: f64) { self.path.push(PathCmd::MoveTo(x, y)); }
    pub fn add_line_to(&mut self, x: f64, y: f64) { self.path.push(PathCmd::LineTo(x, y)); }
    /// Where the path has got to; nowhere when there is none.
    pub(crate) fn current_point(&self) -> Option<(f64, f64)> {
        let mut start = None;
        let mut here = None;
        for c in &self.path {
            match *c {
                PathCmd::MoveTo(x, y) => (start, here) = (Some((x, y)), Some((x, y))),
                PathCmd::LineTo(x, y) => here = Some((x, y)),
                PathCmd::Close => here = start,
            }
        }
        here
    }
    pub fn close_path(&mut self) { self.path.push(PathCmd::Close); }

    /// How many device pixels one unit is.
    pub fn scale(&self) -> f64 {
        let m = self.device_matrix();
        (m.a * m.d - m.b * m.c).abs().sqrt()
    }

    /// Takes the current path, in device pixels.
    fn take_device_path(&mut self) -> Vec<Subpath> {
        let mut out: Vec<Subpath> = Vec::new();
        for cmd in std::mem::take(&mut self.path) {
            match cmd {
                PathCmd::MoveTo(x, y) => out.push(Subpath { points: vec![self.device_matrix().apply(x, y)], closed: false }),
                PathCmd::LineTo(x, y) => {
                    let p = self.device_matrix().apply(x, y);
                    match out.last_mut() {
                        // After a close, drawing goes on from the subpath's start.
                        Some(s) if s.closed => {
                            let start = s.points[0];
                            out.push(Subpath { points: vec![start, p], closed: false });
                        }
                        Some(s) => s.points.push(p),
                        None => out.push(Subpath { points: vec![p], closed: false }),
                    }
                }
                PathCmd::Close => {
                    if let Some(s) = out.last_mut() {
                        s.closed = true;
                    }
                }
            }
        }
        out
    }

    fn fill_polygons(&mut self, polygons: &[Subpath], rule: FillRule, color: [f32; 4]) {
        let (w, h) = (self.width, self.height);
        crate::raster::fill(polygons, rule, w, h, |x, y, c| self.blend_pixel(x, y, color, c));
    }

    /// Takes the current path, as the outline of its line in device pixels.
    fn device_outline(&mut self) -> Vec<Subpath> {
        let path = self.take_device_path();
        let (g, scale) = (&self.gstate, self.scale());
        // The thinnest line is one device pixel.
        let style = StrokeStyle { width: (g.line_width * scale).max(1.0), cap: g.line_cap, join: g.line_join, miter_limit: g.miter_limit };
        let path = match &g.dash {
            Some(d) => crate::raster::dashed(&path, &d.0.iter().map(|l| l * scale).collect::<Vec<_>>(), d.1 * scale),
            None => path,
        };
        crate::raster::stroke_outline(&path, style)
    }

    pub fn stroke_path(&mut self) {
        let outline = self.device_outline();
        let color = self.gstate.stroke_color;
        self.shadowed(|c| c.fill_polygons(&outline, FillRule::NonZero, color));
    }

    pub fn fill_path(&mut self) {
        self.fill_path_with_rule(FillRule::NonZero);
    }

    pub fn fill_path_with_rule(&mut self, rule: FillRule) {
        let path = self.take_device_path();
        let color = self.gstate.fill_color;
        if let Some(tile) = self.gstate.fill_pattern.clone() {
            let (w, h) = (self.width, self.height);
            return crate::raster::fill(&path, rule, w, h, |x, y, c| self.blend_pixel(x, y, tile.colour(x, y), c * color[3]));
        }
        self.shadowed(|c| c.fill_polygons(&path, rule, color));
    }

    /// Draws an image upright on screen, whichever way the coordinates go.
    pub fn draw_image(&mut self, rect: CGRect, img: &CGImage) {
        let m = self.device_matrix();
        self.image(rect, img, m.a * m.d - m.b * m.c < 0.0);
    }
    /// `CGContextDrawImage`: the image's foot is where y begins, so that it is upright only
    /// where y counts up.
    pub fn draw_image_from_foot(&mut self, rect: CGRect, img: &CGImage) {
        self.image(rect, img, true);
    }
    fn image(&mut self, rect: CGRect, img: &CGImage, foot_first: bool) {
        let (iw, ih) = (img.width as usize, img.height as usize);
        if iw == 0 || ih == 0 || img.rgba.len() < iw * ih * 4 || rect.size.width == 0.0 || rect.size.height == 0.0 {
            return;
        }
        let m = self.device_matrix();
        // From device pixels to the image's, whose rows count from its head.
        let place = CGAffineTransform { a: rect.size.width / iw as f64, b: 0.0, c: 0.0, d: rect.size.height / ih as f64, tx: rect.origin.x, ty: rect.origin.y };
        let turn = if foot_first { CGAffineTransform { a: 1.0, b: 0.0, c: 0.0, d: -1.0, tx: 0.0, ty: ih as f64 } } else { CGAffineTransform::IDENTITY };
        let from_device = turn.concat(place).concat(m).invert();
        let corners = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)].map(|(u, v)| m.apply(rect.origin.x + u * rect.size.width, rect.origin.y + v * rect.size.height));
        let low = corners.iter().fold((f64::INFINITY, f64::INFINITY), |a, p| (a.0.min(p.0), a.1.min(p.1)));
        let high = corners.iter().fold((f64::NEG_INFINITY, f64::NEG_INFINITY), |a, p| (a.0.max(p.0), a.1.max(p.1)));
        let (cx0, cy0, cx1, cy1) = self.drawable();
        let (x0, y0) = ((low.0.round() as i32).max(cx0), (low.1.round() as i32).max(cy0));
        let (x1, y1) = ((high.0.round().max(low.0.round() + 1.0) as i32).min(cx1), (high.1.round().max(low.1.round() + 1.0) as i32).min(cy1));
        if self.copy_rows(&from_device, img, (x0, y0, x1, y1)) {
            return;
        }
        // How many of the image's pixels one device pixel spans.
        let span = |a: f64, b: f64| a.hypot(b).max(1.0);
        let (sx, sy) = (span(from_device.a, from_device.c), span(from_device.b, from_device.d));
        const NONE: i32 = 1;
        let blocky = self.gstate.interpolation_quality == NONE;
        self.shadowed(|c| {
            for y in y0..y1 {
                for x in x0..x1 {
                    let (u, v) = from_device.apply(x as f64 + 0.5, y as f64 + 0.5);
                    if u < 0.0 && u > -0.5 || v < 0.0 && v > -0.5 || (0.0..=iw as f64).contains(&u) && (0.0..=ih as f64).contains(&v) {
                        let color = if blocky { crate::blend::pixel(img, u.floor() as isize, v.floor() as isize) } else { crate::blend::sample(img, u, v, sx, sy) };
                        c.blend_pixel(x, y, color, 1.0);
                    }
                }
            }
        });
    }

    /// Draws an image whose pixels fall exactly on the context's, a row at a time; whether it could.
    fn copy_rows(&mut self, from_device: &CGAffineTransform, img: &CGImage, (x0, y0, x1, y1): (i32, i32, i32, i32)) -> bool {
        let is = |a: f64, b: f64| (a - b).abs() < 1e-6;
        let t = from_device;
        let g = &self.gstate;
        if self.format != PixelFormat::RGBA || g.blend_mode != 0 || g.shadow.is_some() || g.clip_mask.is_some() || g.alpha < 0.999 {
            return false;
        }
        if !(is(t.a, 1.0) && is(t.b, 0.0) && is(t.c, 0.0) && is(t.d.abs(), 1.0) && is(t.tx, t.tx.round()) && is(t.ty, t.ty.round())) {
            return false;
        }
        // The pixels inside the clip, which need not lie on whole ones, and inside the image.
        let clip = g.clip_rect.map(|c| [c.origin.x, c.origin.y, c.origin.x + c.size.width, c.origin.y + c.size.height].map(|v| v.ceil() as i32));
        let [l, top, r, b] = clip.unwrap_or([0, 0, i32::MAX, i32::MAX]);
        let shift = t.tx.round() as i32;
        let (x0, x1) = (x0.max(l).max(-shift), x1.min(r).min(img.width as i32 - shift));
        let bpr = self.bytes_per_row;
        for y in y0.max(top)..y1.min(b) {
            let v = (t.d * (y as f64 + 0.5) + t.ty).floor();
            if x1 <= x0 || v < 0.0 || v >= img.height as f64 {
                continue;
            }
            let from = &img.rgba[(v as usize * img.width as usize + (x0 + shift) as usize) * 4..][..(x1 - x0) as usize * 4];
            let at = y as usize * bpr + x0 as usize * 4;
            over(&mut self.pixels_mut()[at..at + from.len()], from);
        }
        true
    }

    /// Blit an 8-bit anti-aliased alpha bitmap (e.g. from FreeType) using current fill color.
    pub fn blend_alpha_mask(&mut self, dst_x: i32, dst_y: i32, w: u32, h: u32, mask: &[u8]) {
        if w == 0 || h == 0 || mask.len() < (w as usize) * (h as usize) {
            return;
        }
        let color = self.gstate.fill_color;
        let (x0, y0, x1, y1) = self.clip_bounds(dst_x, dst_y, dst_x + w as i32, dst_y + h as i32);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        if self.gstate.clip_mask.is_some() || self.gstate.blend_mode != 0 || self.format != PixelFormat::RGBA {
            for y in y0..y1 {
                let mrow = ((y - dst_y) as usize) * (w as usize);
                for x in x0..x1 {
                    let alpha = mask[mrow + (x - dst_x) as usize];
                    if alpha > 0 {
                        self.blend_pixel(x, y, color, alpha as f32 * (1.0 / 255.0));
                    }
                }
            }
            return;
        }
        let base_a = (color[3] * self.gstate.alpha).clamp(0.0, 1.0);
        if base_a <= 0.0 {
            return;
        }
        let sr = (color[0].clamp(0.0, 1.0) * 255.0) as u32;
        let sg = (color[1].clamp(0.0, 1.0) * 255.0) as u32;
        let sb = (color[2].clamp(0.0, 1.0) * 255.0) as u32;
        let base_a255 = (base_a * 255.0 + 0.5) as u32;
        let bpr = self.bytes_per_row;
        let buf = self.pixels_mut();
        for y in y0..y1 {
            let mrow = ((y - dst_y) as usize) * (w as usize);
            let drow = (y as usize) * bpr;
            for x in x0..x1 {
                let cov = mask[mrow + (x - dst_x) as usize] as u32;
                if cov == 0 {
                    continue;
                }
                let sa = (cov * base_a255 + 127) / 255;
                if sa == 0 {
                    continue;
                }
                let off = drow + (x as usize) * 4;
                if sa >= 255 {
                    buf[off] = sr as u8;
                    buf[off + 1] = sg as u8;
                    buf[off + 2] = sb as u8;
                    buf[off + 3] = 255;
                } else if buf[off + 3] == 255 {
                    let inv = 255 - sa;
                    buf[off] = ((sr * sa + buf[off] as u32 * inv + 127) / 255) as u8;
                    buf[off + 1] = ((sg * sa + buf[off + 1] as u32 * inv + 127) / 255) as u8;
                    buf[off + 2] = ((sb * sa + buf[off + 2] as u32 * inv + 127) / 255) as u8;
                } else {
                    let saf = sa as f32 * (1.0 / 255.0);
                    let inv = 1.0 - saf;
                    let daf = buf[off + 3] as f32 * (1.0 / 255.0);
                    let da_inv = daf * inv;
                    let oa = (saf + da_inv).clamp(0.0, 1.0);
                    if oa > 0.0 {
                        let inv_oa = 1.0 / oa;
                        buf[off] = ((sr as f32 * saf + buf[off] as f32 * da_inv) * inv_oa).clamp(0.0, 255.0) as u8;
                        buf[off + 1] = ((sg as f32 * saf + buf[off + 1] as f32 * da_inv) * inv_oa).clamp(0.0, 255.0) as u8;
                        buf[off + 2] = ((sb as f32 * saf + buf[off + 2] as f32 * da_inv) * inv_oa).clamp(0.0, 255.0) as u8;
                    }
                    buf[off + 3] = (oa * 255.0) as u8;
                }
            }
        }
    }

    fn transform_rect_bounds(&self, rect: CGRect) -> (i32, i32, i32, i32) {
        let (x0, y0) = self.device_matrix().apply(rect.origin.x, rect.origin.y);
        let (x1, y1) = self.device_matrix().apply(rect.origin.x + rect.size.width, rect.origin.y + rect.size.height);
        let ix0 = (x0.min(x1).floor() as i32).max(0);
        let iy0 = (y0.min(y1).floor() as i32).max(0);
        let ix1 = (x0.max(x1).ceil() as i32).min(self.width as i32);
        let iy1 = (y0.max(y1).ceil() as i32).min(self.height as i32);
        (ix0, iy0, ix1, iy1)
    }
}

/// The colour at `t` along sorted colour stops `(colour, location)`.
pub fn gradient_color_at(stops: &[([f32; 4], f64)], t: f64) -> [f32; 4] {
    let first = stops[0];
    if t <= first.1 {
        return first.0;
    }
    for w in stops.windows(2) {
        let ((c0, l0), (c1, l1)) = (w[0], w[1]);
        if t <= l1 {
            let f = if l1 - l0 < 1e-12 { 1.0 } else { ((t - l0) / (l1 - l0)) as f32 };
            return [
                c0[0] + (c1[0] - c0[0]) * f,
                c0[1] + (c1[1] - c0[1]) * f,
                c0[2] + (c1[2] - c0[2]) * f,
                c0[3] + (c1[3] - c0[3]) * f,
            ];
        }
    }
    stops[stops.len() - 1].0
}

#[cfg(test)]
mod drawing_tests {
    use super::*;

    fn at(c: &CGContext, x: usize, y: usize) -> [u8; 4] {
        c.pixels()[y * c.bytes_per_row + x * 4..][..4].try_into().unwrap()
    }
    fn ellipse(c: &mut CGContext, r: CGRect) {
        let mut p = crate::cg_path::CGPath::new();
        p.add_ellipse_in_rect(None, r);
        crate::cg_path::replay_path_into_context(c, &p);
    }

    #[test]
    fn clips_have_the_shape_of_their_path() {
        let mut c = CGContext::new(40, 40);
        c.set_rgb_fill_color(1.0, 0.0, 0.0, 1.0);
        c.save_gstate();
        ellipse(&mut c, CGRect::new(0.0, 0.0, 40.0, 40.0));
        c.clip_current_path(FillRule::NonZero);
        c.clip_to_rect(CGRect::new(0.0, 0.0, 40.0, 30.0));
        c.fill_rect(CGRect::new(0.0, 0.0, 40.0, 40.0));
        assert_eq!((at(&c, 20, 20)[3], at(&c, 2, 2)[3], at(&c, 20, 35)[3]), (255, 0, 0));
        c.restore_gstate();
        c.fill_rect(CGRect::new(0.0, 0.0, 4.0, 4.0));
        assert_eq!(at(&c, 2, 2)[3], 255);
    }

    #[test]
    fn images_copied_by_the_row_look_like_ones_drawn_by_the_pixel() {
        let (w, h) = (23u32, 17u32);
        let rgba: Vec<u8> = (0..w * h).flat_map(|i| [(i * 7) as u8, (i * 13) as u8, (i * 29) as u8, [255, 255, 0, 90, 200][i as usize / 23 % 5]]).collect();
        let img = CGImage { width: w, height: h, rgba };
        for (x, y, foot, clip) in [(5.0, 6.0, false, None), (-4.0, -3.0, true, None), (30.0, 28.0, false, None), (3.0, 2.0, true, Some(CGRect::new(4.5, 3.25, 9.5, 8.0)))] {
            let draw = |by_pixel: bool| {
                let mut c = CGContext::new(40, 36);
                c.set_rgb_fill_color(0.2, 0.4, 0.6, 1.0);
                c.fill_rect(CGRect::new(0.0, 0.0, 40.0, 20.0));
                if let Some(r) = clip {
                    c.clip_to_rect(r);
                }
                if by_pixel {
                    c.gstate.clip_mask = Some(vec![255; 40 * 36].into());
                }
                c.image(CGRect::new(x, y, w as f64, h as f64), &img, foot);
                c.pixels().to_vec()
            };
            let (fast, slow) = (draw(false), draw(true));
            let off = fast.iter().zip(&slow).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(off <= Some(1), "at {x},{y}: off by {off:?}");
        }
    }

    #[test]
    fn layers_fade_as_one_and_shapes_cast_shadows() {
        let mut c = CGContext::new(40, 40);
        c.set_alpha(0.5);
        c.begin_layer();
        c.set_rgb_fill_color(0.0, 1.0, 0.0, 1.0);
        c.fill_rect(CGRect::new(0.0, 0.0, 20.0, 20.0));
        c.fill_rect(CGRect::new(10.0, 0.0, 20.0, 20.0));
        c.end_layer();
        // Where the two overlap is no stronger than where they do not.
        assert_eq!(at(&c, 5, 5), at(&c, 15, 5));
        assert!((at(&c, 5, 5)[3] as i32 - 127).abs() <= 1);

        let mut c = CGContext::new(40, 40);
        c.gstate.shadow = Some(Shadow { offset: (6.0, 6.0), blur: 2.0, color: [0.0, 0.0, 1.0, 1.0] });
        c.set_rgb_fill_color(1.0, 0.0, 0.0, 1.0);
        c.fill_rect(CGRect::new(10.0, 10.0, 10.0, 10.0));
        assert_eq!(at(&c, 12, 12), [255, 0, 0, 255]);
        assert!(at(&c, 23, 23)[2] > 200 && at(&c, 5, 5)[3] == 0);
    }

    #[test]
    fn images_turn_with_the_coordinates() {
        // Red on top of blue.
        let img = CGImage { width: 1, height: 2, rgba: vec![255, 0, 0, 255, 0, 0, 255, 255] };
        let all = CGRect::new(0.0, 0.0, 20.0, 20.0);
        let mut c = CGContext::new(20, 20);
        c.draw_image(all, &img);
        assert_eq!((at(&c, 10, 1), at(&c, 10, 18)), ([255, 0, 0, 255], [0, 0, 255, 255]));
        c.draw_image_from_foot(all, &img);
        assert_eq!((at(&c, 10, 1), at(&c, 10, 18)), ([0, 0, 255, 255], [255, 0, 0, 255]));
        let mut c = CGContext::new(20, 20);
        c.translate_ctm(20.0, 0.0);
        c.rotate_ctm(std::f64::consts::FRAC_PI_2);
        c.draw_image(all, &img);
        assert_eq!((at(&c, 1, 10), at(&c, 18, 10)), ([0, 0, 255, 255], [255, 0, 0, 255]));
    }

    #[test]
    fn gradients_show_every_colour() {
        let mut c = CGContext::new(30, 10);
        let stops = [([1.0, 0.0, 0.0, 1.0], 0.0), ([0.0, 1.0, 0.0, 1.0], 0.5), ([0.0, 0.0, 1.0, 1.0], 1.0)];
        c.draw_linear_stops(CGPoint { x: 0.0, y: 0.0 }, CGPoint { x: 30.0, y: 0.0 }, &stops, 0);
        assert!(at(&c, 0, 5)[0] > 230 && at(&c, 15, 5)[1] > 230 && at(&c, 29, 5)[2] > 230);
        let mut c = CGContext::new(30, 30);
        let middle = CGPoint { x: 15.0, y: 15.0 };
        c.draw_radial_stops((middle, 0.0), (middle, 15.0), &stops, 0);
        assert!(at(&c, 15, 15)[0] > 200 && at(&c, 22, 15)[1] > 200 && at(&c, 0, 0)[3] == 0);
    }

    #[test]
    fn fast_fill_rect_and_rounded_rect_match_per_pixel_blending() {
        let mut fast = CGContext::new(64, 64);
        let mut ref_ctx = CGContext::new(64, 64);

        // 1. Translucent over transparent, then translucent over opaque, with clip rect.
        let r1 = CGRect::new(4.0, 6.0, 50.0, 40.0);
        let c1 = [0.2, 0.5, 0.8, 0.5];
        fast.set_rgb_fill_color(c1[0], c1[1], c1[2], c1[3]);
        fast.fill_rect(r1);
        for y in 6..46 {
            for x in 4..54 {
                ref_ctx.blend_pixel(x, y, c1, 1.0);
            }
        }
        for (a, b) in fast.pixels().iter().zip(ref_ctx.pixels().iter()) {
            assert!((*a as i32 - *b as i32).abs() <= 1, "translucent mismatch: {a} vs {b}");
        }

        let r2 = CGRect::new(10.0, 10.0, 30.0, 30.0);
        let c2 = [0.9, 0.3, 0.1, 1.0];
        fast.set_rgb_fill_color(c2[0], c2[1], c2[2], c2[3]);
        fast.fill_rect(r2);
        for y in 10..40 {
            for x in 10..40 {
                ref_ctx.blend_pixel(x, y, c2, 1.0);
            }
        }
        assert_eq!(fast.pixels(), ref_ctx.pixels());

        let clip = CGRect::new(15.0, 15.0, 20.0, 20.0);
        let c3 = [0.1, 0.8, 0.4, 0.4];
        fast.clip_to_rect(clip);
        ref_ctx.clip_to_rect(clip);
        fast.set_rgb_fill_color(c3[0], c3[1], c3[2], c3[3]);
        fast.fill_rect(CGRect::new(0.0, 0.0, 64.0, 64.0));
        for y in 0..64 {
            for x in 0..64 {
                ref_ctx.blend_pixel(x, y, c3, 1.0);
            }
        }
        for (a, b) in fast.pixels().iter().zip(ref_ctx.pixels().iter()) {
            assert!((*a as i32 - *b as i32).abs() <= 1, "clipped overlay mismatch: {a} vs {b}");
        }

        // 2. Rounded rect: corner pixel transparent, center opaque, anti-aliased corner edge.
        let mut rr = CGContext::new(60, 40);
        rr.set_rgb_fill_color(0.25, 0.5, 0.75, 1.0);
        rr.fill_rounded_rect(CGRect::new(5.0, 5.0, 50.0, 30.0), 10.0);
        assert_eq!(at(&rr, 5, 5)[3], 0, "outer corner of rounded rect must be transparent");
        assert_eq!(at(&rr, 30, 20), [63, 127, 191, 255], "interior of rounded rect must be exact");
        assert_eq!(at(&rr, 30, 6)[3], 255, "top interior band must be filled");
    }
}
