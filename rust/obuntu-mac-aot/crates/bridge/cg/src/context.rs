//! CoreGraphics 2D RGBA8888 software rasterizer (`CGContext`, paths, CTM, alpha blending).

pub use crate::types::{
    CGAffineTransform, CGColor, CGColorSpace, CGImage, CGPoint, CGRect, CGSize, GState,
};

#[derive(Debug, Clone, Copy)]
enum PathCmd {
    MoveTo(f64, f64),
    LineTo(f64, f64),
    Close,
}

/// CoreGraphics 2D RGBA8888 bitmap drawing context.
pub struct CGContext {
    pub width: u32,
    pub height: u32,
    pub bytes_per_row: usize,
    pub bits_per_component: usize,
    pub bits_per_pixel: usize,
    pub bitmap_info: u32,
    owned_data: Vec<u8>,
    external_data: *mut u8,
    pub gstate: GState,
    gstate_stack: Vec<GState>,
    path: Vec<PathCmd>,
    pub text_x: f64,
    pub text_y: f64,
}

unsafe impl Send for CGContext {}

impl CGContext {
    pub fn new(width: u32, height: u32) -> Self {
        unsafe { Self::from_raw(std::ptr::null_mut(), width, height, 0) }
    }

    /// Create a bitmap context optionally wrapping caller-allocated RGBA8888 memory.
    ///
    /// # Safety
    /// If `external_ptr` is non-null, it must remain valid for `bytes_per_row * height` bytes
    /// for the lifetime of this `CGContext`.
    pub unsafe fn from_raw(external_ptr: *mut u8, width: u32, height: u32, bytes_per_row: usize) -> Self {
        let (w, h) = (width.max(1), height.max(1));
        let bpr = if bytes_per_row >= (w as usize) * 4 { bytes_per_row } else { (w as usize) * 4 };
        let owned_data = if external_ptr.is_null() { vec![0u8; bpr * (h as usize)] } else { Vec::new() };
        Self {
            width: w, height: h, bytes_per_row: bpr,
            bits_per_component: 8, bits_per_pixel: 32, bitmap_info: 1,
            owned_data, external_data: external_ptr,
            gstate: GState::default(), gstate_stack: Vec::new(), path: Vec::new(), text_x: 0.0, text_y: 0.0,
        }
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
        let mut rgba = Vec::with_capacity((self.width as usize) * (self.height as usize) * 4);
        let src = self.pixels();
        let row_bytes = (self.width as usize) * 4;
        for y in 0..self.height as usize {
            let off = y * self.bytes_per_row;
            rgba.extend_from_slice(&src[off..off + row_bytes]);
        }
        CGImage { width: self.width, height: self.height, rgba }
    }

    pub fn save_gstate(&mut self) { self.gstate_stack.push(self.gstate); }
    pub fn restore_gstate(&mut self) { if let Some(s) = self.gstate_stack.pop() { self.gstate = s; } }
    pub fn set_rgb_fill_color(&mut self, r: f32, g: f32, b: f32, a: f32) { self.gstate.fill_color = [r, g, b, a]; }
    pub fn set_rgb_stroke_color(&mut self, r: f32, g: f32, b: f32, a: f32) { self.gstate.stroke_color = [r, g, b, a]; }
    pub fn set_line_width(&mut self, w: f64) { self.gstate.line_width = w.max(0.5); }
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
        let (x0, y0) = self.gstate.ctm.apply(rect.origin.x, rect.origin.y);
        let (x1, y1) = self.gstate.ctm.apply(rect.origin.x + rect.size.width, rect.origin.y + rect.size.height);
        let r = CGRect::new(x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs());
        // Clipping only ever shrinks the clip region (CGContextClipToRect intersects).
        self.gstate.clip_rect = Some(match self.gstate.clip_rect {
            Some(c) => {
                let (l, t) = (c.origin.x.max(r.origin.x), c.origin.y.max(r.origin.y));
                let rgt = (c.origin.x + c.size.width).min(r.origin.x + r.size.width);
                let bot = (c.origin.y + c.size.height).min(r.origin.y + r.size.height);
                CGRect::new(l, t, (rgt - l).max(0.0), (bot - t).max(0.0))
            }
            None => r,
        });
    }

    pub fn reset_clip(&mut self) {
        self.gstate.clip_rect = None;
    }

    pub fn clip_current_path(&mut self) {
        let p = self.copy_path();
        if !p.is_empty() {
            let bb = p.bounding_box();
            self.clip_to_mask(bb);
        }
        self.path.clear();
    }

    pub fn draw_path(&mut self, mode: i32) {
        // kCGPathFill=0, kCGPathEOFill=1, kCGPathStroke=2, kCGPathFillStroke=3, kCGPathEOFillStroke=4
        match mode {
            0 | 1 => self.fill_path(),
            2 => self.stroke_path(),
            3 | 4 => {
                let saved = self.path.clone();
                self.fill_path();
                self.path = saved;
                self.stroke_path();
            }
            _ => self.fill_path(),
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
        let inv = self.gstate.ctm.invert();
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

    pub fn clip_to_mask(&mut self, rect: CGRect) {
        let (x0, y0) = self.gstate.ctm.apply(rect.origin.x, rect.origin.y);
        let (x1, y1) = self.gstate.ctm.apply(rect.origin.x + rect.size.width, rect.origin.y + rect.size.height);
        let next = CGRect::new(x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs());
        self.gstate.clip_rect = Some(match self.gstate.clip_rect {
            Some(cur) => {
                let ix0 = cur.origin.x.max(next.origin.x);
                let iy0 = cur.origin.y.max(next.origin.y);
                let ix1 = (cur.origin.x + cur.size.width).min(next.origin.x + next.size.width);
                let iy1 = (cur.origin.y + cur.size.height).min(next.origin.y + next.size.height);
                CGRect::new(ix0, iy0, (ix1 - ix0).max(0.0), (iy1 - iy0).max(0.0))
            }
            None => next,
        });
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
        let cmds = std::mem::take(&mut self.path);
        let half = (self.gstate.line_width * 0.5).max(0.5);
        let mut start = None;
        let mut cur = None;
        let push_seg = |p0: (f64, f64), p1: (f64, f64), out: &mut Vec<PathCmd>| {
            let dx = p1.0 - p0.0;
            let dy = p1.1 - p0.1;
            let len = dx.hypot(dy);
            if len < 1e-6 {
                return;
            }
            let nx = -dy / len * half;
            let ny = dx / len * half;
            out.push(PathCmd::MoveTo(p0.0 + nx, p0.1 + ny));
            out.push(PathCmd::LineTo(p1.0 + nx, p1.1 + ny));
            out.push(PathCmd::LineTo(p1.0 - nx, p1.1 - ny));
            out.push(PathCmd::LineTo(p0.0 - nx, p0.1 - ny));
            out.push(PathCmd::Close);
        };
        let mut out = Vec::new();
        for cmd in cmds {
            match cmd {
                PathCmd::MoveTo(x, y) => {
                    start = Some((x, y));
                    cur = Some((x, y));
                }
                PathCmd::LineTo(x, y) => {
                    if let Some(prev) = cur {
                        push_seg(prev, (x, y), &mut out);
                    }
                    cur = Some((x, y));
                }
                PathCmd::Close => {
                    if let (Some(prev), Some(st)) = (cur, start) {
                        push_seg(prev, st, &mut out);
                    }
                    cur = start;
                }
            }
        }
        self.path = out;
    }

    pub fn draw_linear_gradient(
        &mut self,
        start: CGPoint,
        end: CGPoint,
        c0: [f32; 4],
        c1: [f32; 4],
        options: u32,
    ) {
        let p0 = self.gstate.ctm.apply(start.x, start.y);
        let p1 = self.gstate.ctm.apply(end.x, end.y);
        let dx = p1.0 - p0.0;
        let dy = p1.1 - p0.1;
        let len_sq = dx * dx + dy * dy;
        if len_sq < 1e-12 {
            return;
        }
        let extend_before = (options & 1) != 0;
        let extend_after = (options & 2) != 0;
        let (x0, y0, x1, y1) = match self.gstate.clip_rect {
            Some(r) => (
                (r.origin.x.floor() as i32).max(0),
                (r.origin.y.floor() as i32).max(0),
                ((r.origin.x + r.size.width).ceil() as i32).min(self.width as i32),
                ((r.origin.y + r.size.height).ceil() as i32).min(self.height as i32),
            ),
            None => (0, 0, self.width as i32, self.height as i32),
        };
        for y in y0..y1 {
            let fy = y as f64 + 0.5;
            for x in x0..x1 {
                let fx = x as f64 + 0.5;
                let t = ((fx - p0.0) * dx + (fy - p0.1) * dy) / len_sq;
                if (t < 0.0 && !extend_before) || (t > 1.0 && !extend_after) {
                    continue;
                }
                let tc = t.clamp(0.0, 1.0) as f32;
                let col = [
                    c0[0] + (c1[0] - c0[0]) * tc,
                    c0[1] + (c1[1] - c0[1]) * tc,
                    c0[2] + (c1[2] - c0[2]) * tc,
                    c0[3] + (c1[3] - c0[3]) * tc,
                ];
                self.blend_pixel(x, y, col, 1.0);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_radial_gradient(
        &mut self,
        start_center: CGPoint,
        start_radius: f64,
        end_center: CGPoint,
        end_radius: f64,
        c0: [f32; 4],
        c1: [f32; 4],
        options: u32,
    ) {
        let p0 = self.gstate.ctm.apply(start_center.x, start_center.y);
        let p1 = self.gstate.ctm.apply(end_center.x, end_center.y);
        let dr = (end_radius - start_radius).abs().max(1e-6);
        let extend_before = (options & 1) != 0;
        let extend_after = (options & 2) != 0;
        let (x0, y0, x1, y1) = match self.gstate.clip_rect {
            Some(r) => (
                (r.origin.x.floor() as i32).max(0),
                (r.origin.y.floor() as i32).max(0),
                ((r.origin.x + r.size.width).ceil() as i32).min(self.width as i32),
                ((r.origin.y + r.size.height).ceil() as i32).min(self.height as i32),
            ),
            None => (0, 0, self.width as i32, self.height as i32),
        };
        let cx = (p0.0 + p1.0) * 0.5;
        let cy = (p0.1 + p1.1) * 0.5;
        for y in y0..y1 {
            let fy = y as f64 + 0.5;
            for x in x0..x1 {
                let fx = x as f64 + 0.5;
                let dist = (fx - cx).hypot(fy - cy);
                let t = (dist - start_radius) / dr;
                if (t < 0.0 && !extend_before) || (t > 1.0 && !extend_after) {
                    continue;
                }
                let tc = t.clamp(0.0, 1.0) as f32;
                let col = [
                    c0[0] + (c1[0] - c0[0]) * tc,
                    c0[1] + (c1[1] - c0[1]) * tc,
                    c0[2] + (c1[2] - c0[2]) * tc,
                    c0[3] + (c1[3] - c0[3]) * tc,
                ];
                self.blend_pixel(x, y, col, 1.0);
            }
        }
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
        let c = self.gstate.ctm.apply(center.x, center.y);
        let sweep = end_angle - start_angle;
        let (x0, y0, x1, y1) = match self.gstate.clip_rect {
            Some(r) => (
                (r.origin.x.floor() as i32).max(0),
                (r.origin.y.floor() as i32).max(0),
                ((r.origin.x + r.size.width).ceil() as i32).min(self.width as i32),
                ((r.origin.y + r.size.height).ceil() as i32).min(self.height as i32),
            ),
            None => (0, 0, self.width as i32, self.height as i32),
        };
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

    /// Porter-Duff Source-Over alpha blend a single pixel at device coordinates `(x, y)`.
    #[inline]
    pub fn blend_pixel(&mut self, x: i32, y: i32, color: [f32; 4], coverage: f32) {
        if !self.in_clip(x, y) { return; }
        let sa = (color[3] * self.gstate.alpha * coverage).clamp(0.0, 1.0);
        if sa <= 0.0 { return; }
        let off = (y as usize) * self.bytes_per_row + (x as usize) * 4;
        let buf = self.pixels_mut();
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

    pub fn clear_rect(&mut self, rect: CGRect) {
        let (x0, y0, x1, y1) = self.transform_rect_bounds(rect);
        let bpr = self.bytes_per_row;
        let buf = self.pixels_mut();
        for y in y0..y1 {
            for x in x0..x1 {
                let off = (y as usize) * bpr + (x as usize) * 4;
                buf[off..off + 4].copy_from_slice(&[0, 0, 0, 0]);
            }
        }
    }

    pub fn fill_rect(&mut self, rect: CGRect) {
        let (x0, y0, x1, y1) = self.transform_rect_bounds(rect);
        let color = self.gstate.fill_color;
        for y in y0..y1 {
            for x in x0..x1 {
                self.blend_pixel(x, y, color, 1.0);
            }
        }
    }

    pub fn fill_rounded_rect(&mut self, rect: CGRect, radius: f64) {
        let r = radius.min(rect.size.width * 0.5).min(rect.size.height * 0.5).max(0.0);
        if r <= 0.5 {
            self.fill_rect(rect);
            return;
        }
        let (x0, y0) = self.gstate.ctm.apply(rect.origin.x, rect.origin.y);
        let (x1, y1) = self.gstate.ctm.apply(rect.origin.x + rect.size.width, rect.origin.y + rect.size.height);
        let (lx, rx) = (x0.min(x1), x0.max(x1));
        let (ty, by) = (y0.min(y1), y0.max(y1));
        let color = self.gstate.fill_color;
        let ix0 = (lx.floor() as i32).max(0);
        let iy0 = (ty.floor() as i32).max(0);
        let ix1 = (rx.ceil() as i32).min(self.width as i32);
        let iy1 = (by.ceil() as i32).min(self.height as i32);
        for y in iy0..iy1 {
            let py = y as f64 + 0.5;
            for x in ix0..ix1 {
                let px = x as f64 + 0.5;
                let dx = (lx + r - px).max(0.0).max(px - (rx - r));
                let dy = (ty + r - py).max(0.0).max(py - (by - r));
                let dist = (dx * dx + dy * dy).sqrt() - r;
                if dist <= 0.5 {
                    let cov = (0.5 - dist).clamp(0.0, 1.0) as f32;
                    self.blend_pixel(x, y, color, cov);
                }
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
    pub fn close_path(&mut self) { self.path.push(PathCmd::Close); }

    pub fn stroke_path(&mut self) {
        let cmds = std::mem::take(&mut self.path);
        let color = self.gstate.stroke_color;
        let radius = (self.gstate.line_width * 0.5).max(0.5);
        let mut start = None;
        let mut cur = None;
        for cmd in cmds {
            match cmd {
                PathCmd::MoveTo(x, y) => {
                    let p = self.gstate.ctm.apply(x, y);
                    start = Some(p);
                    cur = Some(p);
                }
                PathCmd::LineTo(x, y) => {
                    let next = self.gstate.ctm.apply(x, y);
                    if let Some(prev) = cur { self.draw_segment(prev, next, radius, color); }
                    cur = Some(next);
                }
                PathCmd::Close => {
                    if let (Some(prev), Some(st)) = (cur, start) { self.draw_segment(prev, st, radius, color); }
                    cur = start;
                }
            }
        }
    }

    pub fn fill_path(&mut self) {
        let cmds = std::mem::take(&mut self.path);
        let mut pts = Vec::new();
        for cmd in cmds {
            match cmd {
                PathCmd::MoveTo(x, y) | PathCmd::LineTo(x, y) => pts.push(self.gstate.ctm.apply(x, y)),
                PathCmd::Close => {}
            }
        }
        if pts.len() < 3 { return; }
        let min_y = pts.iter().map(|p| p.1).fold(f64::INFINITY, f64::min).floor() as i32;
        let max_y = pts.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max).ceil() as i32;
        let color = self.gstate.fill_color;
        let mut xs = Vec::new();
        for y in min_y.max(0)..max_y.min(self.height as i32) {
            let fy = y as f64 + 0.5;
            xs.clear();
            for i in 0..pts.len() {
                let (x0, y0) = pts[i];
                let (x1, y1) = pts[(i + 1) % pts.len()];
                if (y0 <= fy && y1 > fy) || (y1 <= fy && y0 > fy) {
                    xs.push(x0 + (fy - y0) * (x1 - x0) / (y1 - y0));
                }
            }
            xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            for pair in xs.chunks_exact(2) {
                for x in (pair[0].floor() as i32).max(0)..(pair[1].ceil() as i32).min(self.width as i32) {
                    self.blend_pixel(x, y, color, 1.0);
                }
            }
        }
    }

    pub fn draw_image(&mut self, rect: CGRect, img: &CGImage) {
        if img.width == 0 || img.height == 0 { return; }
        let (x0, y0, x1, y1) = self.transform_rect_bounds(rect);
        let (dw, dh) = ((x1 - x0).max(1) as f64, (y1 - y0).max(1) as f64);
        for y in y0..y1 {
            let sy = (((y - y0) as f64 / dh) * img.height as f64) as usize;
            let sy = sy.min(img.height as usize - 1);
            for x in x0..x1 {
                let sx = (((x - x0) as f64 / dw) * img.width as f64) as usize;
                let sx = sx.min(img.width as usize - 1);
                let off = (sy * img.width as usize + sx) * 4;
                let c = [
                    img.rgba[off] as f32 / 255.0,
                    img.rgba[off + 1] as f32 / 255.0,
                    img.rgba[off + 2] as f32 / 255.0,
                    img.rgba[off + 3] as f32 / 255.0,
                ];
                self.blend_pixel(x, y, c, 1.0);
            }
        }
    }

    /// Blit an 8-bit anti-aliased alpha bitmap (e.g. from FreeType) using current fill color.
    pub fn blend_alpha_mask(&mut self, dst_x: i32, dst_y: i32, w: u32, h: u32, mask: &[u8]) {
        let color = self.gstate.fill_color;
        for row in 0..h as usize {
            for col in 0..w as usize {
                let alpha = mask[row * (w as usize) + col];
                if alpha > 0 {
                    self.blend_pixel(dst_x + col as i32, dst_y + row as i32, color, alpha as f32 / 255.0);
                }
            }
        }
    }

    fn transform_rect_bounds(&self, rect: CGRect) -> (i32, i32, i32, i32) {
        let (x0, y0) = self.gstate.ctm.apply(rect.origin.x, rect.origin.y);
        let (x1, y1) = self.gstate.ctm.apply(rect.origin.x + rect.size.width, rect.origin.y + rect.size.height);
        let ix0 = (x0.min(x1).floor() as i32).max(0);
        let iy0 = (y0.min(y1).floor() as i32).max(0);
        let ix1 = (x0.max(x1).ceil() as i32).min(self.width as i32);
        let iy1 = (y0.max(y1).ceil() as i32).min(self.height as i32);
        (ix0, iy0, ix1, iy1)
    }

    fn draw_segment(&mut self, p0: (f64, f64), p1: (f64, f64), radius: f64, color: [f32; 4]) {
        let steps = ((p1.0 - p0.0).hypot(p1.1 - p0.1).ceil() as i32).max(1);
        let r_i = radius.ceil() as i32;
        for i in 0..=steps {
            let t = i as f64 / steps as f64;
            let cx = p0.0 + (p1.0 - p0.0) * t;
            let cy = p0.1 + (p1.1 - p0.1) * t;
            for dy in -r_i..=r_i {
                for dx in -r_i..=r_i {
                    if ((dx * dx + dy * dy) as f64).sqrt() <= radius {
                        self.blend_pixel(cx.round() as i32 + dx, cy.round() as i32 + dy, color, 1.0);
                    }
                }
            }
        }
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
