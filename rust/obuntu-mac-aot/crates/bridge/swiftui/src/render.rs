//! Drawing a laid-out display list with the CoreGraphics bridge, in the desktop theme's
//! colours, fonts and icons.

use crate::layout::{draw_run, line_height, Item, Rect};

use crate::model::{Binding, ButtonStyle, ImageOptions, ImageSource, Paint, Semantic, ShapeKind};
use obuntu_abi_objc::runtime::{objc_getClass, objc_msgSend};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CGContext, CGImage, CGRect};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

fn ns_class_color(sel: &str) -> Option<[f32; 4]> {
    let cls = objc_getClass(c"NSColor".as_ptr()) as *mut c_void;
    if cls.is_null() {
        return None;
    }
    let c = objc_msgSend(cls, intern_sel(sel), 0, 0, 0, 0) as usize;
    ns_color_rgba(c)
}

fn ns_color_rgba(c: usize) -> Option<[f32; 4]> {
    obuntu_bridge_appkit::state::store().lock().ok()?.colors.get(&c).copied()
}

/// RGBA of a paint in the current appearance.
pub fn resolve(p: &Paint) -> [f32; 4] {
    match p {
        Paint::Rgba(c) => *c,
        Paint::NSColor(c) => ns_color_rgba(*c).unwrap_or([0.5, 0.5, 0.5, 1.0]),
        Paint::Opacity(base, a) => {
            let mut c = resolve(base);
            c[3] *= a;
            c
        }
        Paint::Linear { stops, .. } | Paint::Radial { stops, .. } | Paint::Angular { stops, .. } => stops.first().map(|s| resolve(&s.0)).unwrap_or([0.0; 4]),
        Paint::Foreground => resolve(&Paint::Semantic(Semantic::Primary)),
        Paint::Semantic(s) => {
            let sel = match s {
                Semantic::Primary => "labelColor",
                Semantic::Secondary => "secondaryLabelColor",
                Semantic::Tertiary => "tertiaryLabelColor",
                Semantic::Quaternary => "quaternaryLabelColor",
                Semantic::Accent => "controlAccentColor",
                Semantic::Background => "windowBackgroundColor",
                Semantic::Separator => "separatorColor",
                Semantic::Placeholder => "placeholderTextColor",
            };
            ns_class_color(sel).unwrap_or(match s {
                Semantic::Accent => [0.2, 0.52, 0.98, 1.0],
                Semantic::Background => [0.12, 0.13, 0.15, 1.0],
                Semantic::Secondary | Semantic::Placeholder => [0.92, 0.92, 0.94, 0.55],
                Semantic::Tertiary | Semantic::Quaternary | Semantic::Separator => [0.92, 0.92, 0.94, 0.25],
                Semantic::Primary => [0.92, 0.92, 0.94, 1.0],
            })
        }
    }
}

fn cg(r: &Rect) -> CGRect {
    CGRect::new(r.x, r.y, r.w, r.h)
}

/// Outline of a shape in `r` as a polygon (arcs flattened).
pub fn outline(r: &Rect, shape: ShapeKind) -> Vec<(f64, f64)> {
    let radius = match shape {
        ShapeKind::Rectangle => 0.0,
        ShapeKind::RoundedRectangle(rad) => rad.min(r.w / 2.0).min(r.h / 2.0),
        ShapeKind::Capsule => r.w.min(r.h) / 2.0,
        ShapeKind::Circle | ShapeKind::Ellipse => -1.0,
    };
    let mut pts = Vec::new();
    if radius < 0.0 {
        let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let (rx, ry) = if shape == ShapeKind::Circle { (r.w.min(r.h) / 2.0, r.w.min(r.h) / 2.0) } else { (r.w / 2.0, r.h / 2.0) };
        for i in 0..48 {
            let t = i as f64 / 48.0 * std::f64::consts::TAU;
            pts.push((cx + rx * t.cos(), cy + ry * t.sin()));
        }
        return pts;
    }
    if radius <= 0.0 {
        return vec![(r.x, r.y), (r.x + r.w, r.y), (r.x + r.w, r.y + r.h), (r.x, r.y + r.h)];
    }
    let corners = [
        (r.x + r.w - radius, r.y + radius, -90.0),
        (r.x + r.w - radius, r.y + r.h - radius, 0.0),
        (r.x + radius, r.y + r.h - radius, 90.0),
        (r.x + radius, r.y + radius, 180.0),
    ];
    for (cx, cy, start) in corners {
        for i in 0..=8 {
            let a = (start + i as f64 * 90.0 / 8.0f64).to_radians();
            pts.push((cx + radius * a.cos(), cy + radius * a.sin()));
        }
    }
    pts
}

fn path(ctx: &mut CGContext, pts: &[(f64, f64)]) {
    ctx.begin_path();
    for (i, (x, y)) in pts.iter().enumerate() {
        if i == 0 {
            ctx.move_to(*x, *y);
        } else {
            ctx.add_line_to(*x, *y);
        }
    }
    ctx.close_path();
}

fn fill_shape(ctx: &mut CGContext, r: &Rect, shape: ShapeKind, color: [f32; 4]) {
    ctx.gstate.fill_color = color;
    match shape {
        ShapeKind::Rectangle => ctx.fill_rect(cg(r)),
        ShapeKind::RoundedRectangle(rad) => ctx.fill_rounded_rect(cg(r), rad.min(r.w / 2.0).min(r.h / 2.0)),
        ShapeKind::Capsule => ctx.fill_rounded_rect(cg(r), r.w.min(r.h) / 2.0),
        _ => {
            path(ctx, &outline(r, shape));
            ctx.fill_path();
        }
    }
}

fn fill_paint(ctx: &mut CGContext, r: &Rect, shape: ShapeKind, paint: &Paint) {
    if let Paint::Linear { stops, start, end } = paint {
        if stops.len() >= 2 {
            ctx.save_gstate();
            path(ctx, &outline(r, shape));
            ctx.clip_current_path(obuntu_bridge_cg::raster::FillRule::NonZero);
            // Two colours at a time: each pair of stops covers its share of the axis.
            let (x0, y0) = (r.x + r.w * start.0, r.y + r.h * start.1);
            let (x1, y1) = (r.x + r.w * end.0, r.y + r.h * end.1);
            let at = |t: f64| obuntu_bridge_cg::CGPoint { x: x0 + (x1 - x0) * t, y: y0 + (y1 - y0) * t };
            for (i, pair) in stops.windows(2).enumerate() {
                let opts = if i == 0 { 1 } else { 0 } | if i + 2 == stops.len() { 2 } else { 0 };
                ctx.draw_linear_gradient(at(pair[0].1), at(pair[1].1), resolve(&pair[0].0), resolve(&pair[1].0), opts);
            }
            ctx.restore_gstate();
            return;
        }
    }
    if let Paint::Radial { stops, center, start_radius, end_radius } = paint {
        if stops.len() >= 2 {
            ctx.save_gstate();
            path(ctx, &outline(r, shape));
            ctx.clip_current_path(obuntu_bridge_cg::raster::FillRule::NonZero);
            let c = obuntu_bridge_cg::CGPoint { x: r.x + r.w * center.0, y: r.y + r.h * center.1 };
            let radius = |t: f64| start_radius + (end_radius - start_radius) * t;
            for (i, pair) in stops.windows(2).enumerate() {
                let opts = if i == 0 { 1 } else { 0 } | if i + 2 == stops.len() { 2 } else { 0 };
                ctx.draw_radial_gradient(c, radius(pair[0].1), c, radius(pair[1].1), resolve(&pair[0].0), resolve(&pair[1].0), opts);
            }
            ctx.restore_gstate();
            return;
        }
    }
    if let Paint::Angular { stops, center, start, end } = paint {
        if !stops.is_empty() {
            ctx.save_gstate();
            path(ctx, &outline(r, shape));
            ctx.clip_current_path(obuntu_bridge_cg::raster::FillRule::NonZero);
            let c = obuntu_bridge_cg::CGPoint { x: r.x + r.w * center.0, y: r.y + r.h * center.1 };
            let resolved: Vec<([f32; 4], f64)> = stops.iter().map(|(p, l)| (resolve(p), *l)).collect();
            ctx.draw_conic_gradient(c, *start, *end, &resolved);
            ctx.restore_gstate();
            return;
        }
    }
    fill_shape(ctx, r, shape, resolve(paint));
}

/// Draws a display list (coordinates: top-left origin, y down).
pub fn draw(ctx: &mut CGContext, items: &[Item]) {
    let mut depth = 0usize;
    for item in items {
        match item {
            Item::Fill { rect, shape, paint } => fill_paint(ctx, rect, *shape, paint),
            Item::Stroke { rect, shape, paint, width } => {
                ctx.gstate.stroke_color = resolve(paint);
                ctx.set_line_width(*width);
                path(ctx, &outline(rect, *shape));
                ctx.stroke_path();
            }
            Item::Text { rect, lines, alignment } => {
                let mut y = rect.y;
                for line in lines {
                    let lh = line.iter().map(|r| line_height(&r.font)).fold(0.0, f64::max);
                    let width: f64 = line.iter().map(|r| r.width).sum();
                    let mut x = rect.x + (rect.w - width).max(0.0) * alignment;
                    let ascent = line.iter().map(|r| r.font.size).fold(0.0, f64::max) * 0.98;
                    for run in line {
                        let color = resolve(&run.paint);
                        draw_run(ctx, run, color, x, y + ascent);
                        if run.underline || run.strikethrough {
                            ctx.gstate.fill_color = color;
                            let ly = if run.underline { y + ascent + 1.5 } else { y + ascent - run.font.size * 0.3 };
                            ctx.fill_rect(CGRect::new(x, ly, run.width, 1.0));
                        }
                        x += run.width;
                    }
                    y += lh;
                }
            }
            Item::Image { rect, src, opts, tint } => draw_image(ctx, rect, src, opts, resolve(tint)),
            Item::Bezel { rect, style, pressed, tint, disabled } => draw_bezel(ctx, rect, *style, *pressed, resolve(tint), *disabled),
            Item::Checkbox { rect, on, tint } => {
                if *on {
                    fill_shape(ctx, rect, ShapeKind::RoundedRectangle(3.5), resolve(tint));
                    ctx.gstate.stroke_color = [1.0, 1.0, 1.0, 1.0];
                    ctx.set_line_width(2.0);
                    ctx.begin_path();
                    ctx.move_to(rect.x + 4.0, rect.y + 8.5);
                    ctx.add_line_to(rect.x + 7.0, rect.y + 11.5);
                    ctx.add_line_to(rect.x + 12.0, rect.y + 5.0);
                    ctx.stroke_path();
                } else {
                    fill_shape(ctx, rect, ShapeKind::RoundedRectangle(3.5), resolve(&Paint::Semantic(Semantic::Quaternary)));
                }
            }
            Item::ProgressBar { rect, fraction, tint } => match fraction {
                Some(f) => {
                    fill_shape(ctx, rect, ShapeKind::Capsule, resolve(&Paint::Semantic(Semantic::Quaternary)));
                    let w = rect.w * f.clamp(0.0, 1.0);
                    fill_shape(ctx, &Rect { w, ..*rect }, ShapeKind::Capsule, resolve(tint));
                }
                None => {
                    let c = resolve(&Paint::Semantic(Semantic::Secondary));
                    ctx.gstate.stroke_color = c;
                    ctx.set_line_width(2.0);
                    path(ctx, &outline(&Rect { x: rect.x + 2.0, y: rect.y + 2.0, w: rect.w - 4.0, h: rect.h - 4.0 }, ShapeKind::Circle)[..36]);
                    ctx.stroke_path();
                }
            },
            Item::Shadow { rect, shape, paint, radius, dx, dy } => {
                let mut c = resolve(paint);
                let steps = (radius.ceil() as usize).clamp(1, 6);
                c[3] /= steps as f32 * 1.5;
                for i in 0..steps {
                    let grow = *radius * (i as f64 + 1.0) / steps as f64;
                    let r = Rect { x: rect.x + dx - grow / 2.0, y: rect.y + dy - grow / 2.0, w: rect.w + grow, h: rect.h + grow };
                    fill_shape(ctx, &r, *shape, c);
                }
            }
            Item::PushClip { rect, shape } => {
                ctx.save_gstate();
                depth += 1;
                if *shape == ShapeKind::Rectangle {
                    ctx.clip_to_rect(cg(rect));
                } else {
                    path(ctx, &outline(rect, *shape));
                    ctx.clip_current_path(obuntu_bridge_cg::raster::FillRule::NonZero);
                }
            }
            Item::PushOpacity(o) => {
                ctx.save_gstate();
                depth += 1;
                let a = ctx.gstate.alpha;
                ctx.set_alpha(a * *o as f32);
            }
            Item::Masked { content, mask } => draw_masked(ctx, content, mask),
            Item::Filtered { content, filter } => draw_filtered(ctx, content, filter),
            Item::Blended { content, mode } => draw_blended(ctx, content, *mode),
            Item::Pop => {
                if depth > 0 {
                    ctx.restore_gstate();
                    depth -= 1;
                }
            }
            Item::Platform { .. }
            | Item::TextInput { .. }
            | Item::Hit { .. }
            | Item::Appear(_)
            | Item::Disappear(_)
            | Item::Tooltip { .. }
            | Item::Shortcut { .. }
            | Item::Hover { .. } => {}
        }
    }
    for _ in 0..depth {
        ctx.restore_gstate();
    }
}

/// Draws `content` into a layer, `mask` into another, and composites the content onto
/// `ctx` scaled by the mask's alpha.
fn draw_masked(ctx: &mut CGContext, content: &[Item], mask: &[Item]) {
    let layer = |items: &[Item]| {
        let mut l = CGContext::new(ctx.width, ctx.height);
        l.gstate = ctx.gstate.clone();
        l.gstate.alpha = 1.0;
        draw(&mut l, items);
        l
    };
    let (body, shape) = (layer(content), layer(mask));
    let (bp, sp) = (body.pixels(), shape.pixels());
    for y in 0..ctx.height as usize {
        for x in 0..ctx.width as usize {
            let ob = y * body.bytes_per_row + x * 4;
            let ma = sp[y * shape.bytes_per_row + x * 4 + 3];
            let ca = bp[ob + 3];
            if ma == 0 || ca == 0 {
                continue;
            }
            let c = [bp[ob] as f32 / 255.0, bp[ob + 1] as f32 / 255.0, bp[ob + 2] as f32 / 255.0, ca as f32 / 255.0];
            ctx.blend_pixel(x as i32, y as i32, c, ma as f32 / 255.0);
        }
    }
}

/// Draws `content` into a layer, changes its colours and composites it onto `ctx`.
fn draw_filtered(ctx: &mut CGContext, content: &[Item], filter: &crate::model::ColorFilter) {
    use crate::model::ColorFilter as F;
    let mut layer = CGContext::new(ctx.width, ctx.height);
    layer.gstate = ctx.gstate.clone();
    layer.gstate.alpha = 1.0;
    draw(&mut layer, content);
    const LUM: [f32; 3] = [0.2126, 0.7152, 0.0722];
    // Rows of a matrix that moves colours `s` of the way from gray, turned by an angle.
    let hue = |a: f32| {
        let (sin, cos) = a.sin_cos();
        [
            [0.213 + cos * 0.787 - sin * 0.213, 0.715 - cos * 0.715 - sin * 0.715, 0.072 - cos * 0.072 + sin * 0.928],
            [0.213 - cos * 0.213 + sin * 0.143, 0.715 + cos * 0.285 + sin * 0.140, 0.072 - cos * 0.072 - sin * 0.283],
            [0.213 - cos * 0.213 - sin * 0.787, 0.715 - cos * 0.715 + sin * 0.715, 0.072 + cos * 0.928 + sin * 0.072],
        ]
    };
    let turn = if let F::HueRotation(a) = filter { hue(*a as f32) } else { [[0.0; 3]; 3] };
    let tint = if let F::Multiply(p) = filter { resolve(p) } else { [1.0; 4] };
    let bpr = layer.bytes_per_row;
    let px = layer.pixels();
    for y in 0..ctx.height as usize {
        for x in 0..ctx.width as usize {
            let o = y * bpr + x * 4;
            if px[o + 3] == 0 {
                continue;
            }
            let c = [px[o], px[o + 1], px[o + 2]].map(|v| v as f32 / 255.0);
            let mut a = px[o + 3] as f32 / 255.0;
            let c = match filter {
                F::Contrast(k) => c.map(|v| (v - 0.5) * *k as f32 + 0.5),
                F::Brightness(b) => c.map(|v| v + *b as f32),
                F::Saturation(s) => {
                    let l = c[0] * LUM[0] + c[1] * LUM[1] + c[2] * LUM[2];
                    c.map(|v| l + (v - l) * *s as f32)
                }
                F::HueRotation(_) => turn.map(|r| r[0] * c[0] + r[1] * c[1] + r[2] * c[2]),
                F::Invert => c.map(|v| 1.0 - v),
                F::Multiply(_) => {
                    a *= tint[3];
                    [c[0] * tint[0], c[1] * tint[1], c[2] * tint[2]]
                }
            }
            .map(|v| v.clamp(0.0, 1.0));
            ctx.blend_pixel(x as i32, y as i32, [c[0], c[1], c[2], a], 1.0);
        }
    }
}

/// Draws `content` into a layer and composites it onto `ctx` with `BlendMode` case `mode`
/// (W3C compositing formulas, non-premultiplied source over the blended colour).
fn draw_blended(ctx: &mut CGContext, content: &[Item], mode: u8) {
    let mut layer = CGContext::new(ctx.width, ctx.height);
    layer.gstate = ctx.gstate.clone();
    layer.gstate.alpha = 1.0;
    draw(&mut layer, content);
    let lp = layer.pixels().to_vec();
    let bpr = layer.bytes_per_row;
    for y in 0..ctx.height as usize {
        for x in 0..ctx.width as usize {
            let o = y * bpr + x * 4;
            let sa = lp[o + 3];
            if sa == 0 {
                continue;
            }
            let s = [lp[o] as f32 / 255.0, lp[o + 1] as f32 / 255.0, lp[o + 2] as f32 / 255.0];
            let d_off = y * ctx.bytes_per_row + x * 4;
            let dp = ctx.pixels();
            let d = [dp[d_off] as f32 / 255.0, dp[d_off + 1] as f32 / 255.0, dp[d_off + 2] as f32 / 255.0];
            let da = dp[d_off + 3] as f32 / 255.0;
            let a = sa as f32 / 255.0;
            match mode {
                // sourceAtop, destinationOver, destinationOut: Porter-Duff operators.
                16 => {
                    if da > 0.0 {
                        ctx.blend_pixel(x as i32, y as i32, [s[0], s[1], s[2], a * da], 1.0);
                    }
                }
                17 => {
                    let c = [d[0] * da + s[0] * a * (1.0 - da), d[1] * da + s[1] * a * (1.0 - da), d[2] * da + s[2] * a * (1.0 - da)];
                    let oa = da + a * (1.0 - da);
                    write_pixel(ctx, d_off, if oa > 0.0 { [c[0] / oa, c[1] / oa, c[2] / oa] } else { d }, oa);
                }
                18 => write_pixel(ctx, d_off, d, da * (1.0 - a)),
                _ => {
                    let b = blend_color(mode, s, d);
                    // The blended colour applies where the backdrop is; the source alone elsewhere.
                    let c = [s[0] * (1.0 - da) + b[0] * da, s[1] * (1.0 - da) + b[1] * da, s[2] * (1.0 - da) + b[2] * da];
                    ctx.blend_pixel(x as i32, y as i32, [c[0], c[1], c[2], a], 1.0);
                }
            }
        }
    }
}

fn write_pixel(ctx: &mut CGContext, off: usize, c: [f32; 3], a: f32) {
    let p = ctx.pixels_mut();
    for i in 0..3 {
        p[off + i] = (c[i].clamp(0.0, 1.0) * 255.0) as u8;
    }
    p[off + 3] = (a.clamp(0.0, 1.0) * 255.0) as u8;
}

/// `B(Cb, Cs)` of a blend mode, per channel or (hue, saturation, color, luminosity) on the
/// whole colour.
fn blend_color(mode: u8, s: [f32; 3], d: [f32; 3]) -> [f32; 3] {
    let sep = |f: fn(f32, f32) -> f32| [f(d[0], s[0]), f(d[1], s[1]), f(d[2], s[2])];
    let lum = |c: [f32; 3]| 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
    let sat = |c: [f32; 3]| c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2]);
    let clip = |c: [f32; 3]| {
        let l = lum(c);
        let (n, x) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
        let mut c = c;
        if n < 0.0 {
            c = c.map(|v| l + (v - l) * l / (l - n));
        }
        if x > 1.0 {
            c = c.map(|v| l + (v - l) * (1.0 - l) / (x - l));
        }
        c
    };
    let set_lum = |c: [f32; 3], l: f32| {
        let dl = l - lum(c);
        clip(c.map(|v| v + dl))
    };
    let set_sat = |c: [f32; 3], s: f32| {
        let (n, x) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
        if x - n <= 0.0 {
            return [0.0; 3];
        }
        c.map(|v| (v - n) * s / (x - n))
    };
    match mode {
        1 => sep(|b, s| b * s),
        2 => sep(|b, s| b + s - b * s),
        3 => sep(|b, s| if b <= 0.5 { 2.0 * b * s } else { 1.0 - 2.0 * (1.0 - b) * (1.0 - s) }),
        4 => sep(f32::min),
        5 => sep(f32::max),
        6 => sep(|b, s| if b == 0.0 { 0.0 } else if s >= 1.0 { 1.0 } else { (b / (1.0 - s)).min(1.0) }),
        7 => sep(|b, s| if b >= 1.0 { 1.0 } else if s <= 0.0 { 0.0 } else { 1.0 - ((1.0 - b) / s).min(1.0) }),
        8 => sep(|b, s| {
            if s <= 0.5 {
                b - (1.0 - 2.0 * s) * b * (1.0 - b)
            } else {
                let dd = if b <= 0.25 { ((16.0 * b - 12.0) * b + 4.0) * b } else { b.sqrt() };
                b + (2.0 * s - 1.0) * (dd - b)
            }
        }),
        9 => sep(|b, s| if s <= 0.5 { 2.0 * b * s } else { 1.0 - 2.0 * (1.0 - b) * (1.0 - s) }),
        10 => sep(|b, s| (b - s).abs()),
        11 => sep(|b, s| b + s - 2.0 * b * s),
        12 => set_lum(set_sat(s, sat(d)), lum(d)),
        13 => set_lum(set_sat(d, sat(s)), lum(d)),
        14 => set_lum(s, lum(d)),
        15 => set_lum(d, lum(s)),
        19 => sep(|b, s| (b + s - 1.0).max(0.0)),
        20 => sep(|b, s| (b + s).min(1.0)),
        _ => s,
    }
}

fn draw_bezel(ctx: &mut CGContext, r: &Rect, style: ButtonStyle, pressed: bool, tint: [f32; 4], disabled: bool) {
    let mut fill = match style {
        ButtonStyle::BorderedProminent => tint,
        _ => resolve(&Paint::Semantic(Semantic::Quaternary)),
    };
    if pressed {
        fill[3] = (fill[3] * 1.4).min(1.0);
    }
    if disabled {
        fill[3] *= 0.5;
    }
    fill_shape(ctx, r, ShapeKind::RoundedRectangle(6.0), fill);
}

// --- Images ---

struct Bitmap {
    /// Single-colour artwork (`NSImage.isTemplate`): drawn in the foreground colour.
    template: bool,
    size: (f64, f64),
    image: Option<CGImage>,
}

fn bitmap_cache() -> &'static Mutex<HashMap<String, std::sync::Arc<Bitmap>>> {
    static C: OnceLock<Mutex<HashMap<String, std::sync::Arc<Bitmap>>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

fn ns_image_bitmap(img: usize) -> Bitmap {
    match obuntu_bridge_appkit::image::image_bitmap(img) {
        Some((size, cgimg)) if cgimg >= 0x1000 => {
            let c = unsafe { &*(cgimg as *const CGImage) };
            Bitmap { template: obuntu_bridge_appkit::image::image_is_template(img), size, image: Some(CGImage { width: c.width, height: c.height, rgba: c.rgba.clone() }) }
        }
        Some((size, _)) => Bitmap { template: false, size, image: None },
        None => Bitmap { template: false, size: (0.0, 0.0), image: None },
    }
}

/// Icon theme directories, the user's theme first.
fn icon_dirs() -> Vec<std::path::PathBuf> {
    static DIRS: OnceLock<Vec<std::path::PathBuf>> = OnceLock::new();
    DIRS.get_or_init(|| {
        let mut themes = Vec::new();
        if let Ok(o) = std::process::Command::new("gsettings").args(["get", "org.gnome.desktop.interface", "icon-theme"]).output() {
            let t = String::from_utf8_lossy(&o.stdout).trim().trim_matches('\'').to_owned();
            if !t.is_empty() {
                themes.push(t);
            }
        }
        themes.extend(["Adwaita", "hicolor"].map(String::from));
        let mut roots = vec![];
        if let Some(home) = std::env::var_os("HOME") {
            roots.push(std::path::Path::new(&home).join(".local/share/icons"));
        }
        let data = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
        roots.extend(data.split(':').map(|d| std::path::Path::new(d).join("icons")));
        let mut dirs = Vec::new();
        for t in &themes {
            for r in &roots {
                let d = r.join(t);
                if d.is_dir() {
                    dirs.push(d);
                }
            }
        }
        dirs
    })
    .clone()
}

fn find_icon(names: &[String]) -> Option<std::path::PathBuf> {
    for dir in icon_dirs() {
        for name in names {
            for sub in ["symbolic/actions", "symbolic/status", "symbolic/places", "symbolic/devices", "symbolic/apps", "symbolic/mimetypes", "symbolic/emblems", "symbolic/categories", "scalable/actions", "scalable/status", "16x16/actions", "24x24/actions", "32x32/actions"] {
                for ext in ["svg", "png"] {
                    let p = dir.join(sub).join(format!("{name}.{ext}"));
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

fn load_file_image(path: &std::path::Path) -> Bitmap {
    let cls = objc_getClass(c"NSImage".as_ptr()) as *mut c_void;
    let alloc = objc_msgSend(cls, intern_sel("alloc"), 0, 0, 0, 0);
    let p = obuntu_abi_foundation::strings::nsstring_from_str(&path.to_string_lossy());
    let img = objc_msgSend(alloc, intern_sel("initWithContentsOfFile:"), p as usize, 0, 0, 0);
    if img.is_null() {
        return Bitmap { template: false, size: (0.0, 0.0), image: None };
    }
    ns_image_bitmap(img as usize)
}

fn bitmap_for(src: &ImageSource) -> std::sync::Arc<Bitmap> {
    let key = match src {
        ImageSource::Named { name, bundle } => format!("named:{bundle:x}:{name}"),
        ImageSource::System(n) => format!("system:{n}"),
        ImageSource::NSImage(i) => format!("ns:{i:x}"),
    };
    if let Some(b) = bitmap_cache().lock().unwrap().get(&key) {
        return b.clone();
    }
    let bm = match src {
        ImageSource::NSImage(i) => ns_image_bitmap(*i),
        ImageSource::Named { name, bundle } => {
            let n = obuntu_abi_foundation::strings::nsstring_from_str(name);
            let mut img = std::ptr::null_mut();
            if *bundle >= 0x1000 {
                img = objc_msgSend(*bundle as *mut c_void, intern_sel("imageForResource:"), n as usize, 0, 0, 0);
            }
            if img.is_null() {
                let cls = objc_getClass(c"NSImage".as_ptr()) as *mut c_void;
                img = objc_msgSend(cls, intern_sel("imageNamed:"), n as usize, 0, 0, 0);
            }
            if img.is_null() {
                Bitmap { template: false, size: (0.0, 0.0), image: None }
            } else {
                ns_image_bitmap(img as usize)
            }
        }
        ImageSource::System(name) => match find_icon(&crate::symbols::icon_names(name)) {
            Some(p) => load_file_image(&p),
            None => Bitmap { template: false, size: (0.0, 0.0), image: None },
        },
    };
    let bm = std::sync::Arc::new(bm);
    // NSImage objects can change; only cache files and named resources.
    if !matches!(src, ImageSource::NSImage(_)) {
        bitmap_cache().lock().unwrap().insert(key, bm.clone());
    }
    bm
}

/// Natural size of an image; symbols follow the font size.
pub fn image_size(src: &ImageSource, font_size: f64) -> (f64, f64) {
    if let ImageSource::System(_) = src {
        let s = (font_size * 1.2).round();
        return (s, s);
    }
    bitmap_for(src).size
}

fn draw_image(ctx: &mut CGContext, r: &Rect, src: &ImageSource, opts: &ImageOptions, tint: [f32; 4]) {
    let bm = bitmap_for(src);
    let Some(img) = &bm.image else {
        if let ImageSource::System(name) = src {
            let t = crate::symbols::symbol_text(name);
            if !t.is_empty() {
                let font = crate::model::Font { size: r.h * 0.8, ..Default::default() };
                let run = crate::layout::StyledRun {
                    width: crate::layout::text_width(&t, &font),
                    text: t,
                    font,
                    paint: Paint::Rgba(tint),
                    underline: false,
                    strikethrough: false,
                };
                draw_run(ctx, &run, tint, r.x + (r.w - run.width) / 2.0, r.y + r.h * 0.8);
            }
        }
        return;
    };
    let template = opts.template || bm.template || matches!(src, ImageSource::System(_));
    if template {
        let mut tinted = CGImage { width: img.width, height: img.height, rgba: img.rgba.clone() };
        for px in tinted.rgba.chunks_exact_mut(4) {
            let a = px[3] as f32 / 255.0 * tint[3];
            px[0] = (tint[0] * 255.0) as u8;
            px[1] = (tint[1] * 255.0) as u8;
            px[2] = (tint[2] * 255.0) as u8;
            px[3] = (a * 255.0) as u8;
        }
        ctx.draw_image(cg(r), &tinted);
    } else {
        ctx.draw_image(cg(r), img);
    }
}

// --- Platform views and bindings ---

/// Natural size of an `NSView` (`fittingSize`, else its frame).
pub fn platform_size(view: usize) -> (f64, f64) {
    obuntu_bridge_appkit::state::store()
        .lock()
        .ok()
        .and_then(|s| s.views.get(&view).map(|v| (v.frame.size.width, v.frame.size.height)))
        .unwrap_or((0.0, 0.0))
}

/// Current value of a `Binding<Bool>`.
pub fn read_bool_binding(b: &Binding) -> bool {
    let mut out = [0u8; 16];
    crate::state::binding_read(b.value.addr(), b.value.meta, out.as_mut_ptr() as usize);
    out[0] & 1 != 0
}

/// Writes a `Bool` through a binding.
pub fn write_bool_binding(b: &Binding, v: bool) {
    let val = [v as u8; 16];
    crate::state::binding_write(b.value.addr(), b.value.meta, val.as_ptr() as usize);
}
