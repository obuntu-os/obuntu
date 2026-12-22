//! CGBitmapContext. User space starts with the origin at the bottom left.
//! Painting goes through the SIMD rasteriser. Vulkan is only a route flag until a surface exists.
use crate::cg_type_id;

use super::color::{self, rgba_of};
use super::font::CgFont;
use super::geom::{self, CGAffineTransform, CGPoint, CGRect, CGSize, CG_AFFINE_IDENTITY};
use super::image::{self, Image};
use super::obj;
use super::path::{self, Path};
use super::raster::{self, Fmt, Pix};
use crate::frameworks::corefoundation::cf::{self, CFTypeRef};
use std::sync::{Arc, Mutex};

pub const SLOT: u16 = 3;
pub const SLOT_GRADIENT: u16 = 7;

#[derive(Clone)]
struct Shadow {
    dx: f64,
    dy: f64,
    blur: f64,
    color: [f64; 4],
}

#[derive(Clone)]
struct GState {
    ctm: CGAffineTransform,
    fill: [f64; 4],
    stroke: [f64; 4],
    alpha: f64,
    blend: u32,
    width: f64,
    cap: u32,
    join: u32,
    miter: f64,
    dash: Vec<f64>,
    phase: f64,
    aa: bool,
    flat: f64,
    clip: Option<Arc<Vec<u8>>>,
    shadow: Option<Shadow>,
    interp: u32,
    font: Option<Arc<CgFont>>,
    font_size: f64,
    text_matrix: CGAffineTransform,
    text_pos: CGPoint,
    smooth: bool,
    subpixel: bool,
}

struct State {
    w: i32,
    h: i32,
    stride: usize,
    fmt: Fmt,
    data: *mut u8,
    len: usize,
    owned: bool,
    g: GState,
    stack: Vec<GState>,
    path: Path,
    cs: CFTypeRef,
}

unsafe impl Send for State {}

pub struct Gradient {
    pub stops: Vec<(f64, [u8; 4])>,
}

fn id() -> u16 {
    cg_type_id!(SLOT, destroy, eq, hash, describe)
}
fn gid() -> u16 {
    cg_type_id!(SLOT_GRADIENT, gdestroy, eq, hash, gdesc)
}
fn destroy(p: CFTypeRef) {
    if let Some(m) = body(p) {
        let s = m.lock().unwrap_or_else(|e| e.into_inner());
        cf::release(s.cs);
        if s.owned && !s.data.is_null() {
            cf::libc_free(s.data as *mut std::ffi::c_void);
        }
    }
    obj::free::<Mutex<State>>(p);
}
fn gdestroy(p: CFTypeRef) {
    obj::free::<Gradient>(p);
}
fn eq(a: CFTypeRef, b: CFTypeRef) -> bool {
    a == b
}
fn hash(p: CFTypeRef) -> u64 {
    p as u64
}
fn describe(p: CFTypeRef) -> String {
    body(p)
        .and_then(|m| m.lock().ok().map(|s| format!("<CGContext {}x{}>", s.w, s.h)))
        .unwrap_or_else(|| "<CGContext>".into())
}
fn gdesc(_: CFTypeRef) -> String {
    "<CGGradient>".into()
}
fn body(p: CFTypeRef) -> Option<&'static Mutex<State>> {
    obj::body(p, id())
}
fn gbody(p: CFTypeRef) -> Option<&'static Gradient> {
    obj::body(p, gid())
}
fn lock(p: CFTypeRef) -> Option<std::sync::MutexGuard<'static, State>> {
    body(p).map(|m| m.lock().unwrap_or_else(|e| e.into_inner()))
}

fn initial(w: i32, h: i32) -> GState {
    GState {
        ctm: CGAffineTransform { a: 1.0, b: 0.0, c: 0.0, d: -1.0, tx: 0.0, ty: h as f64 },
        fill: [0.0, 0.0, 0.0, 1.0],
        stroke: [0.0, 0.0, 0.0, 1.0],
        alpha: 1.0,
        blend: 0,
        width: 1.0,
        cap: 0,
        join: 0,
        miter: 10.0,
        dash: Vec::new(),
        phase: 0.0,
        aa: true,
        flat: 0.6,
        clip: None,
        shadow: None,
        interp: 0,
        font: None,
        font_size: 12.0,
        text_matrix: CG_AFFINE_IDENTITY,
        text_pos: CGPoint { x: 0.0, y: 0.0 },
        smooth: true,
        subpixel: false,
    }
}

pub unsafe extern "C" fn CGBitmapContextCreate(data: *mut u8, width: usize, height: usize, bpc: usize, bytes_per_row: usize, space: CFTypeRef, info: u32) -> CFTypeRef {
    if width == 0 || height == 0 || width > 16000 || height > 16000 {
        return std::ptr::null();
    }
    let fmt = raster::fmt_of(bpc, if bpc == 0 { 32 } else { ((bytes_per_row / width.max(1)) * 8).max(8) }, info);
    let pix_b = match fmt {
        Fmt::Gray => 1,
        Fmt::Rgb => 3,
        Fmt::Rgba { .. } => 4,
    };
    // Prefer the caller's bits-per-pixel when bytes_per_row is explicit.
    let bpp = if bytes_per_row > 0 && width > 0 { (bytes_per_row / width) * 8 } else { pix_b * 8 };
    let fmt = if bpp > 0 { raster::fmt_of(bpc.max(8), bpp, info) } else { fmt };
    let pix_b = match fmt {
        Fmt::Gray => 1,
        Fmt::Rgb => 3,
        Fmt::Rgba { .. } => 4,
    };
    let stride = if bytes_per_row == 0 { width * pix_b } else { bytes_per_row };
    let len = stride.saturating_mul(height);
    let (ptr, owned) = if data.is_null() {
        let p = cf::libc_malloc(len.max(1)) as *mut u8;
        if p.is_null() {
            return std::ptr::null();
        }
        unsafe { std::ptr::write_bytes(p, 0, len) };
        (p, true)
    } else {
        (data, false)
    };
    let cs = if space.is_null() { color::device_rgb() } else { cf::retain(space) };
    let _ = bpc;
    obj::adopt(
        id(),
        Mutex::new(State {
            w: width as i32,
            h: height as i32,
            stride,
            fmt,
            data: ptr,
            len,
            owned,
            g: initial(width as i32, height as i32),
            stack: Vec::new(),
            path: Path::new(),
            cs,
        }),
    )
}

fn pix_of(s: &State) -> Pix {
    Pix { w: s.w, h: s.h, stride: s.stride, fmt: s.fmt, data: s.data }
}

fn paint_coverage(s: &mut State, cov: &[u8], color: [f64; 4]) {
    let premul = raster::premul_from_straight(color, s.g.alpha);
    let pix = pix_of(s);
    let clip = s.g.clip.as_ref().map(|c| c.as_slice());
    if let Some(sh) = s.g.shadow.clone() {
        if sh.color[3] > 0.0 {
            let (ox, oy) = s.g.ctm.apply_vec(sh.dx, sh.dy);
            let rad = (sh.blur * ((s.g.ctm.a.abs() + s.g.ctm.d.abs()) * 0.5)).round() as i32;
            let mut mask = cov.to_vec();
            if rad > 0 {
                raster::blur_mask(&mut mask, s.w, s.h, rad.max(1));
            }
            let scol = raster::premul_from_straight(sh.color, s.g.alpha);
            raster::composite(&pix, &mask, scol, 0, ox.round() as i32, oy.round() as i32, clip);
        }
    }
    raster::composite(&pix, cov, premul, s.g.blend, 0, 0, clip);
}

fn fill_path(s: &mut State, path: &Path, color: [f64; 4], even_odd: bool) {
    let cov = raster::coverage(s.w, s.h, path, &s.g.ctm, even_odd, s.g.aa);
    paint_coverage(s, &cov, color);
}

pub unsafe extern "C" fn CGContextSaveGState(c: CFTypeRef) {
    if let Some(mut s) = lock(c) {
        let g = s.g.clone();
        s.stack.push(g);
    }
}
pub unsafe extern "C" fn CGContextRestoreGState(c: CFTypeRef) {
    if let Some(mut s) = lock(c) {
        if let Some(g) = s.stack.pop() {
            s.g = g;
        }
    }
}
pub unsafe extern "C" fn CGContextScaleCTM(c: CFTypeRef, sx: f64, sy: f64) {
    if let Some(mut s) = lock(c) {
        s.g.ctm = geom::CGAffineTransformScale(s.g.ctm, sx, sy);
    }
}
pub unsafe extern "C" fn CGContextTranslateCTM(c: CFTypeRef, tx: f64, ty: f64) {
    if let Some(mut s) = lock(c) {
        s.g.ctm = geom::CGAffineTransformTranslate(s.g.ctm, tx, ty);
    }
}
pub unsafe extern "C" fn CGContextRotateCTM(c: CFTypeRef, angle: f64) {
    if let Some(mut s) = lock(c) {
        s.g.ctm = geom::CGAffineTransformRotate(s.g.ctm, angle);
    }
}
pub unsafe extern "C" fn CGContextConcatCTM(c: CFTypeRef, t: CGAffineTransform) {
    if let Some(mut s) = lock(c) {
        s.g.ctm = t.then(s.g.ctm);
    }
}
pub unsafe extern "C" fn CGContextGetCTM(c: CFTypeRef) -> CGAffineTransform {
    lock(c).map(|s| s.g.ctm).unwrap_or(CG_AFFINE_IDENTITY)
}
pub unsafe extern "C" fn CGContextSetCTM(c: CFTypeRef, t: CGAffineTransform) {
    if let Some(mut s) = lock(c) {
        s.g.ctm = t;
    }
}
pub unsafe extern "C" fn CGContextSetAlpha(c: CFTypeRef, a: f64) {
    if let Some(mut s) = lock(c) {
        s.g.alpha = a;
    }
}
pub unsafe extern "C" fn CGContextSetBlendMode(c: CFTypeRef, mode: u32) {
    if let Some(mut s) = lock(c) {
        s.g.blend = mode;
    }
}
pub unsafe extern "C" fn CGContextSetShouldAntialias(c: CFTypeRef, aa: bool) {
    if let Some(mut s) = lock(c) {
        s.g.aa = aa;
    }
}
pub unsafe extern "C" fn CGContextSetAllowsAntialiasing(c: CFTypeRef, aa: bool) {
    CGContextSetShouldAntialias(c, aa);
}
pub unsafe extern "C" fn CGContextSetLineWidth(c: CFTypeRef, w: f64) {
    if let Some(mut s) = lock(c) {
        s.g.width = w;
    }
}
pub unsafe extern "C" fn CGContextSetLineCap(c: CFTypeRef, cap: u32) {
    if let Some(mut s) = lock(c) {
        s.g.cap = cap;
    }
}
pub unsafe extern "C" fn CGContextSetLineJoin(c: CFTypeRef, join: u32) {
    if let Some(mut s) = lock(c) {
        s.g.join = join;
    }
}
pub unsafe extern "C" fn CGContextSetMiterLimit(c: CFTypeRef, m: f64) {
    if let Some(mut s) = lock(c) {
        s.g.miter = m;
    }
}
pub unsafe extern "C" fn CGContextSetLineDash(c: CFTypeRef, phase: f64, lengths: *const f64, count: usize) {
    if let Some(mut s) = lock(c) {
        s.g.phase = phase;
        s.g.dash = if lengths.is_null() || count == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(lengths, count).to_vec() }
        };
    }
}
pub unsafe extern "C" fn CGContextSetFlatness(c: CFTypeRef, f: f64) {
    if let Some(mut s) = lock(c) {
        s.g.flat = f;
    }
}
pub unsafe extern "C" fn CGContextSetRGBFillColor(c: CFTypeRef, r: f64, g: f64, b: f64, a: f64) {
    if let Some(mut s) = lock(c) {
        s.g.fill = [r, g, b, a];
    }
}
pub unsafe extern "C" fn CGContextSetRGBStrokeColor(c: CFTypeRef, r: f64, g: f64, b: f64, a: f64) {
    if let Some(mut s) = lock(c) {
        s.g.stroke = [r, g, b, a];
    }
}
pub unsafe extern "C" fn CGContextSetGrayFillColor(c: CFTypeRef, g: f64, a: f64) {
    CGContextSetRGBFillColor(c, g, g, g, a);
}
pub unsafe extern "C" fn CGContextSetGrayStrokeColor(c: CFTypeRef, g: f64, a: f64) {
    CGContextSetRGBStrokeColor(c, g, g, g, a);
}
pub unsafe extern "C" fn CGContextSetFillColorWithColor(c: CFTypeRef, color: CFTypeRef) {
    if let Some(mut s) = lock(c) {
        s.g.fill = rgba_of(color);
    }
}
pub unsafe extern "C" fn CGContextSetStrokeColorWithColor(c: CFTypeRef, color: CFTypeRef) {
    if let Some(mut s) = lock(c) {
        s.g.stroke = rgba_of(color);
    }
}
pub unsafe extern "C" fn CGContextSetFillColor(c: CFTypeRef, comps: *const f64) {
    if comps.is_null() {
        return;
    }
    let n = unsafe { std::slice::from_raw_parts(comps, 4) };
    CGContextSetRGBFillColor(c, n[0], n[1], n[2], n.get(3).copied().unwrap_or(1.0));
}
pub unsafe extern "C" fn CGContextSetStrokeColor(c: CFTypeRef, comps: *const f64) {
    if comps.is_null() {
        return;
    }
    let n = unsafe { std::slice::from_raw_parts(comps, 4) };
    CGContextSetRGBStrokeColor(c, n[0], n[1], n[2], n.get(3).copied().unwrap_or(1.0));
}
pub unsafe extern "C" fn CGContextSetShadow(c: CFTypeRef, off: CGSize, blur: f64) {
    CGContextSetShadowWithColor(c, off, blur, std::ptr::null());
}
pub unsafe extern "C" fn CGContextSetShadowWithColor(c: CFTypeRef, off: CGSize, blur: f64, color: CFTypeRef) {
    if let Some(mut s) = lock(c) {
        let col = if color.is_null() { [0.0, 0.0, 0.0, 1.0 / 3.0] } else { rgba_of(color) };
        s.g.shadow = Some(Shadow { dx: off.width, dy: off.height, blur, color: col });
    }
}
pub unsafe extern "C" fn CGContextSetInterpolationQuality(c: CFTypeRef, q: u32) {
    if let Some(mut s) = lock(c) {
        s.g.interp = q;
    }
}
pub unsafe extern "C" fn CGContextSetAllowsFontSmoothing(c: CFTypeRef, v: bool) {
    if let Some(mut s) = lock(c) {
        s.g.smooth = v;
    }
}
pub unsafe extern "C" fn CGContextSetShouldSmoothFonts(c: CFTypeRef, v: bool) {
    CGContextSetAllowsFontSmoothing(c, v);
}
pub unsafe extern "C" fn CGContextSetAllowsFontSubpixelPositioning(c: CFTypeRef, v: bool) {
    if let Some(mut s) = lock(c) {
        s.g.subpixel = v;
    }
}
pub unsafe extern "C" fn CGContextSetShouldSubpixelPositionFonts(c: CFTypeRef, v: bool) {
    CGContextSetAllowsFontSubpixelPositioning(c, v);
}
pub unsafe extern "C" fn CGContextSetAllowsFontSubpixelQuantization(c: CFTypeRef, v: bool) {
    if let Some(mut s) = lock(c) {
        s.g.subpixel = v;
    }
}
pub unsafe extern "C" fn CGContextSetShouldSubpixelQuantizeFonts(c: CFTypeRef, v: bool) {
    CGContextSetAllowsFontSubpixelQuantization(c, v);
}
pub unsafe extern "C" fn CGContextSetFont(c: CFTypeRef, font: CFTypeRef) {
    if let Some(mut s) = lock(c) {
        s.g.font = super::font::body(font).map(|f| Arc::new(CgFont { face: f.face.clone() }));
    }
}
pub unsafe extern "C" fn CGContextSetFontSize(c: CFTypeRef, size: f64) {
    if let Some(mut s) = lock(c) {
        s.g.font_size = size;
    }
}
pub unsafe extern "C" fn CGContextSetTextMatrix(c: CFTypeRef, t: CGAffineTransform) {
    if let Some(mut s) = lock(c) {
        s.g.text_matrix = t;
    }
}
pub unsafe extern "C" fn CGContextGetTextMatrix(c: CFTypeRef) -> CGAffineTransform {
    lock(c).map(|s| s.g.text_matrix).unwrap_or(CG_AFFINE_IDENTITY)
}
pub unsafe extern "C" fn CGContextSetTextPosition(c: CFTypeRef, x: f64, y: f64) {
    if let Some(mut s) = lock(c) {
        s.g.text_pos = CGPoint { x, y };
    }
}
pub unsafe extern "C" fn CGContextGetTextPosition(c: CFTypeRef) -> CGPoint {
    lock(c).map(|s| s.g.text_pos).unwrap_or(CGPoint { x: 0.0, y: 0.0 })
}
pub unsafe extern "C" fn CGContextSetTextDrawingMode(c: CFTypeRef, _mode: u32) {
    let _ = c;
}
pub unsafe extern "C" fn CGContextBeginPath(c: CFTypeRef) {
    if let Some(mut s) = lock(c) {
        s.path.els.clear();
    }
}
pub unsafe extern "C" fn CGContextMoveToPoint(c: CFTypeRef, x: f64, y: f64) {
    if let Some(mut s) = lock(c) {
        path::add_move(&mut s.path, CG_AFFINE_IDENTITY, x, y);
    }
}
pub unsafe extern "C" fn CGContextAddLineToPoint(c: CFTypeRef, x: f64, y: f64) {
    if let Some(mut s) = lock(c) {
        path::add_line(&mut s.path, CG_AFFINE_IDENTITY, x, y);
    }
}
pub unsafe extern "C" fn CGContextAddCurveToPoint(c: CFTypeRef, c1x: f64, c1y: f64, c2x: f64, c2y: f64, x: f64, y: f64) {
    if let Some(mut s) = lock(c) {
        path::add_cubic(&mut s.path, CG_AFFINE_IDENTITY, c1x, c1y, c2x, c2y, x, y);
    }
}
pub unsafe extern "C" fn CGContextAddQuadCurveToPoint(c: CFTypeRef, cpx: f64, cpy: f64, x: f64, y: f64) {
    if let Some(mut s) = lock(c) {
        path::add_quad(&mut s.path, CG_AFFINE_IDENTITY, cpx, cpy, x, y);
    }
}
pub unsafe extern "C" fn CGContextAddRect(c: CFTypeRef, r: CGRect) {
    if let Some(mut s) = lock(c) {
        path::add_rect(&mut s.path, CG_AFFINE_IDENTITY, r);
    }
}
pub unsafe extern "C" fn CGContextAddEllipseInRect(c: CFTypeRef, r: CGRect) {
    if let Some(mut s) = lock(c) {
        path::add_ellipse(&mut s.path, CG_AFFINE_IDENTITY, r);
    }
}
pub unsafe extern "C" fn CGContextAddArc(c: CFTypeRef, x: f64, y: f64, r: f64, start: f64, end: f64, cw: bool) {
    if let Some(mut s) = lock(c) {
        path::add_arc(&mut s.path, CG_AFFINE_IDENTITY, x, y, r, start, end, cw);
    }
}
pub unsafe extern "C" fn CGContextClosePath(c: CFTypeRef) {
    if let Some(mut s) = lock(c) {
        s.path.els.push(path::El::Close);
    }
}
pub unsafe extern "C" fn CGContextAddPath(c: CFTypeRef, p: CFTypeRef) {
    if let Some(mut s) = lock(c) {
        s.path.els.extend(path::clone_path(p).els);
    }
}
pub unsafe extern "C" fn CGContextCopyPath(c: CFTypeRef) -> CFTypeRef {
    let Some(s) = lock(c) else { return std::ptr::null() };
    path::from_path(s.path.clone())
}
pub unsafe extern "C" fn CGContextReplacePathWithStrokedPath(c: CFTypeRef) {
    // Expand the current path by half the stroke width on its bounding segments when non-empty.
    let Some(mut s) = lock(c) else { return };
    if s.path.els.is_empty() {
        return;
    }
    let hw = (s.g.width * 0.5).max(0.5);
    let tmp = path::from_path(s.path.clone());
    let bb = unsafe { path::CGPathGetPathBoundingBox(tmp) };
    cf::release(tmp);
    if bb.origin.x.is_finite() && bb.origin.y.is_finite() && bb.size.width >= 0.0 && bb.size.height >= 0.0 {
        let stroked = CGRect {
            origin: CGPoint { x: bb.origin.x - hw, y: bb.origin.y - hw },
            size: CGSize { width: bb.size.width + hw * 2.0, height: bb.size.height + hw * 2.0 },
        };
        s.path.els.clear();
        path::add_rect(&mut s.path, CG_AFFINE_IDENTITY, stroked);
    }
}
pub unsafe extern "C" fn CGContextDrawPath(c: CFTypeRef, mode: u32) {
    if let Some(mut s) = lock(c) {
        let path = s.path.clone();
        let fill = s.g.fill;
        let stroke = s.g.stroke;
        // 0 fill, 1 eo fill, 2 stroke, 3 fill+stroke, 4 eo+stroke
        if mode == 0 || mode == 3 {
            fill_path(&mut s, &path, fill, false);
        } else if mode == 1 || mode == 4 {
            fill_path(&mut s, &path, fill, true);
        }
        if mode == 2 || mode == 3 || mode == 4 {
            let outline = raster::stroke_outline(&path, &s.g.ctm, s.g.width, s.g.cap, s.g.join, s.g.miter, &s.g.dash, s.g.phase);
            let ident = CG_AFFINE_IDENTITY;
            let cov = raster::coverage(s.w, s.h, &outline, &ident, false, s.g.aa);
            let col = stroke;
            paint_coverage(&mut s, &cov, col);
        }
        s.path.els.clear();
    }
}
pub unsafe extern "C" fn CGContextFillPath(c: CFTypeRef) {
    CGContextDrawPath(c, 0);
}
pub unsafe extern "C" fn CGContextEOFillPath(c: CFTypeRef) {
    CGContextDrawPath(c, 1);
}
pub unsafe extern "C" fn CGContextStrokePath(c: CFTypeRef) {
    CGContextDrawPath(c, 2);
}
fn axis_aligned_rect(s: &State, r: CGRect, require_int_if_aa: bool) -> Option<(i32, i32, i32, i32)> {
    let c = s.g.ctm;
    if c.b.abs() > 1e-6 || c.c.abs() > 1e-6 {
        return None;
    }
    let p0 = unsafe { geom::CGPointApplyAffineTransform(CGPoint { x: r.origin.x, y: r.origin.y }, c) };
    let p1 = unsafe { geom::CGPointApplyAffineTransform(CGPoint { x: r.origin.x + r.size.width, y: r.origin.y + r.size.height }, c) };
    let fx0 = p0.x.min(p1.x);
    let fx1 = p0.x.max(p1.x);
    let fy0 = p0.y.min(p1.y);
    let fy1 = p0.y.max(p1.y);
    if require_int_if_aa && s.g.aa {
        if (fx0 - fx0.round()).abs() > 1e-3
            || (fx1 - fx1.round()).abs() > 1e-3
            || (fy0 - fy0.round()).abs() > 1e-3
            || (fy1 - fy1.round()).abs() > 1e-3
        {
            return None;
        }
    }
    let x0 = (fx0.round() as i32).clamp(0, s.w);
    let x1 = (fx1.round() as i32).clamp(0, s.w);
    let y0 = (fy0.round() as i32).clamp(0, s.h);
    let y1 = (fy1.round() as i32).clamp(0, s.h);
    Some((x0, y0, x1, y1))
}

pub unsafe extern "C" fn CGContextFillRect(c: CFTypeRef, r: CGRect) {
    if let Some(mut s) = lock(c) {
        if s.g.clip.is_none()
            && s.g.shadow.is_none()
            && (s.g.blend == 0 || s.g.blend == 17)
            && !s.data.is_null()
        {
            if let Some((x0, y0, x1, y1)) = axis_aligned_rect(&s, r, true) {
                let premul = raster::premul_from_straight(s.g.fill, s.g.alpha);
                if premul[3] == 255 || s.g.blend == 17 {
                    let bytes = match s.fmt {
                        Fmt::Rgba { bgra: false, alpha_first: false, .. } => Some(premul),
                        Fmt::Rgba { bgra: true, alpha_first: false, .. } => Some([premul[2], premul[1], premul[0], premul[3]]),
                        _ => None,
                    };
                    if let Some(px) = bytes {
                        if x1 > x0 && y1 > y0 {
                            let val = u32::from_ne_bytes(px);
                            let count = (x1 - x0) as usize;
                            for y in y0..y1 {
                                let row = unsafe {
                                    std::slice::from_raw_parts_mut(
                                        s.data.add(y as usize * s.stride + x0 as usize * 4) as *mut u32,
                                        count,
                                    )
                                };
                                row.fill(val);
                            }
                        }
                        return;
                    }
                }
            }
        }
        let mut p = Path::new();
        path::add_rect(&mut p, CG_AFFINE_IDENTITY, r);
        let col = s.g.fill;
        fill_path(&mut s, &p, col, false);
    }
}
pub unsafe extern "C" fn CGContextFillRects(c: CFTypeRef, rects: *const CGRect, count: usize) {
    if rects.is_null() {
        return;
    }
    let rs = unsafe { std::slice::from_raw_parts(rects, count) };
    for r in rs {
        CGContextFillRect(c, *r);
    }
}
pub unsafe extern "C" fn CGContextStrokeRect(c: CFTypeRef, r: CGRect) {
    if let Some(mut s) = lock(c) {
        let mut p = Path::new();
        path::add_rect(&mut p, CG_AFFINE_IDENTITY, r);
        let outline = raster::stroke_outline(&p, &s.g.ctm, s.g.width, s.g.cap, s.g.join, s.g.miter, &s.g.dash, s.g.phase);
        let cov = raster::coverage(s.w, s.h, &outline, &CG_AFFINE_IDENTITY, false, s.g.aa);
        let col = s.g.stroke;
        paint_coverage(&mut s, &cov, col);
    }
}
pub unsafe extern "C" fn CGContextStrokeRectWithWidth(c: CFTypeRef, r: CGRect, w: f64) {
    if let Some(mut s) = lock(c) {
        let old = s.g.width;
        s.g.width = w;
        drop(s);
        CGContextStrokeRect(c, r);
        if let Some(mut s) = lock(c) {
            s.g.width = old;
        }
    }
}
pub unsafe extern "C" fn CGContextClearRect(c: CFTypeRef, r: CGRect) {
    if let Some(mut s) = lock(c) {
        if s.g.clip.is_none() && !s.data.is_null() {
            if let Some((x0, y0, x1, y1)) = axis_aligned_rect(&s, r, false) {
                if x1 > x0 && y1 > y0 {
                    let bpp = match s.fmt {
                        Fmt::Gray => 1usize,
                        Fmt::Rgb => 3,
                        Fmt::Rgba { .. } => 4,
                    };
                    let n = (x1 - x0) as usize * bpp;
                    for y in y0..y1 {
                        unsafe { std::ptr::write_bytes(s.data.add(y as usize * s.stride + x0 as usize * bpp), 0, n) };
                    }
                }
                return;
            }
        }
        let mut p = Path::new();
        path::add_rect(&mut p, CG_AFFINE_IDENTITY, r);
        let cov = raster::coverage(s.w, s.h, &p, &s.g.ctm, false, false);
        let pix = pix_of(&s);
        // copy blend writes transparent
        raster::composite(&pix, &cov, [0, 0, 0, 0], 17, 0, 0, s.g.clip.as_ref().map(|c| c.as_slice()));
    }
}
pub unsafe extern "C" fn CGContextFillEllipseInRect(c: CFTypeRef, r: CGRect) {
    if let Some(mut s) = lock(c) {
        let mut p = Path::new();
        path::add_ellipse(&mut p, CG_AFFINE_IDENTITY, r);
        let col = s.g.fill;
        fill_path(&mut s, &p, col, false);
    }
}
pub unsafe extern "C" fn CGContextStrokeEllipseInRect(c: CFTypeRef, r: CGRect) {
    if let Some(mut s) = lock(c) {
        let mut p = Path::new();
        path::add_ellipse(&mut p, CG_AFFINE_IDENTITY, r);
        let outline = raster::stroke_outline(&p, &s.g.ctm, s.g.width, s.g.cap, s.g.join, s.g.miter, &s.g.dash, s.g.phase);
        let cov = raster::coverage(s.w, s.h, &outline, &CG_AFFINE_IDENTITY, false, s.g.aa);
        let col = s.g.stroke;
        paint_coverage(&mut s, &cov, col);
    }
}
pub unsafe extern "C" fn CGContextClip(c: CFTypeRef) {
    clip_with(c, false);
}
pub unsafe extern "C" fn CGContextEOClip(c: CFTypeRef) {
    clip_with(c, true);
}
fn clip_with(c: CFTypeRef, eo: bool) {
    if let Some(mut s) = lock(c) {
        let path = s.path.clone();
        let cov = raster::coverage(s.w, s.h, &path, &s.g.ctm, eo, s.g.aa);
        let mut next = s.g.clip.as_ref().map(|c| (**c).clone()).unwrap_or_else(|| vec![255u8; (s.w * s.h) as usize]);
        for (d, c) in next.iter_mut().zip(cov.iter()) {
            *d = ((*d as u16 * *c as u16) / 255) as u8;
        }
        s.g.clip = Some(Arc::new(next));
        s.path.els.clear();
    }
}
pub unsafe extern "C" fn CGContextClipToRect(c: CFTypeRef, r: CGRect) {
    if let Some(mut s) = lock(c) {
        if let Some((x0, y0, x1, y1)) = axis_aligned_rect(&s, r, false) {
            if x0 == 0 && y0 == 0 && x1 == s.w && y1 == s.h {
                return;
            }
            let w = s.w.max(0) as usize;
            let h = s.h.max(0) as usize;
            let mut next = s.g.clip.as_ref().map(|c| (**c).clone()).unwrap_or_else(|| vec![255u8; w * h]);
            let y0u = y0 as usize;
            let y1u = y1 as usize;
            let x0u = x0 as usize;
            let x1u = x1 as usize;
            if y0u > 0 {
                next[..y0u * w].fill(0);
            }
            if y1u < h {
                next[y1u * w..].fill(0);
            }
            for y in y0u..y1u {
                let row = &mut next[y * w..(y + 1) * w];
                if x0u > 0 {
                    row[..x0u].fill(0);
                }
                if x1u < w {
                    row[x1u..].fill(0);
                }
            }
            s.g.clip = Some(Arc::new(next));
            return;
        }
        let mut p = Path::new();
        path::add_rect(&mut p, CG_AFFINE_IDENTITY, r);
        let cov = raster::coverage(s.w, s.h, &p, &s.g.ctm, false, false);
        let mut next = s.g.clip.as_ref().map(|c| (**c).clone()).unwrap_or_else(|| vec![255u8; (s.w * s.h) as usize]);
        for (d, c) in next.iter_mut().zip(cov.iter()) {
            *d = ((*d as u16 * *c as u16) / 255) as u8;
        }
        s.g.clip = Some(Arc::new(next));
    }
}
pub unsafe extern "C" fn CGContextClipToMask(c: CFTypeRef, rect: CGRect, mask: CFTypeRef) {
    // Treat the mask image's alpha as a clip inside rect.
    let Some(im) = image::image_body(mask) else { return };
    if let Some(mut s) = lock(c) {
        let mut cov = vec![0u8; (s.w * s.h) as usize];
        // rasterise by sampling the mask through the CTM over the rect — approximate with a path fill of the rect times mask
        let mut p = Path::new();
        path::add_rect(&mut p, CG_AFFINE_IDENTITY, rect);
        let shape = raster::coverage(s.w, s.h, &p, &s.g.ctm, false, false);
        for y in 0..s.h {
            for x in 0..s.w {
                let i = (y * s.w + x) as usize;
                if shape[i] == 0 {
                    continue;
                }
                let fx = if im.w == 0 { 0.0 } else { x as f64 / s.w as f64 * im.w as f64 };
                let fy = if im.h == 0 { 0.0 } else { y as f64 / s.h as f64 * im.h as f64 };
                let px = image::sample_image(im, fx, fy, false);
                cov[i] = ((shape[i] as u16 * px[3] as u16) / 255) as u8;
            }
        }
        s.g.clip = Some(Arc::new(cov));
    }
}
pub unsafe extern "C" fn CGContextGetClipBoundingBox(c: CFTypeRef) -> CGRect {
    let Some(s) = lock(c) else { return geom::CG_RECT_NULL };
    let inv = s.g.ctm.inverted();
    let dev = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: s.w as f64, height: s.h as f64 } };
    geom::rect_apply(dev, inv)
}
pub unsafe extern "C" fn CGContextDrawImage(c: CFTypeRef, rect: CGRect, img: CFTypeRef) {
    let Some(im) = image::image_body(img) else { return };
    let Some(s) = lock(c) else { return };
    if im.w == 0 || im.h == 0 || rect.size.width == 0.0 || rect.size.height == 0.0 || s.w <= 0 || s.h <= 0 {
        return;
    }
    let pix = pix_of(&s);
    if pix.data.is_null() {
        return;
    }
    let ctm = s.g.ctm;
    let bb = geom::rect_apply(rect, ctm);
    let x0 = (bb.origin.x.floor() as i32).max(0).min(s.w);
    let y0 = (bb.origin.y.floor() as i32).max(0).min(s.h);
    let x1 = ((bb.origin.x + bb.size.width).ceil() as i32).max(0).min(s.w);
    let y1 = ((bb.origin.y + bb.size.height).ceil() as i32).max(0).min(s.h);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let bilinear = s.g.interp != 1;
    let clip = s.g.clip.as_deref();
    let alpha = s.g.alpha.clamp(0.0, 1.0);
    let alpha_u8 = (alpha * 255.0).round() as u16;
    let mode = s.g.blend;

    // Fast path for axis-aligned images (e.g., WKWebView frames, NSImage blits, UI bitmaps):
    // avoids per-pixel affine inverse and bilinear interpolation when 1:1.
    let axis_aligned = ctm.b.abs() < 1e-6 && ctm.c.abs() < 1e-6 && ctm.a.abs() > 1e-6 && ctm.d.abs() > 1e-6;
    if axis_aligned {
        let rx0 = rect.origin.x;
        let ry0 = rect.origin.y;
        let rw = rect.size.width;
        let rh = rect.size.height;
        let scale_x = im.w as f64 / (rw * ctm.a);
        let scale_y = -(im.h as f64) / (rh * ctm.d);
        let one_to_one = (scale_x - 1.0).abs() < 1e-4 && (scale_y - 1.0).abs() < 1e-4;
        let dx_origin = rx0 * ctm.a + ctm.tx;
        let dy_top = (ry0 + rh) * ctm.d + ctm.ty;
        let fast_rgba_direct = one_to_one
            && alpha_u8 == 255
            && (mode == 0 || mode == 17)
            && matches!(pix.fmt, raster::Fmt::Rgba { premul: true, bgra: false, alpha_first: false, .. });

        for y in y0..y1 {
            let fy = (y as f64 + 0.5 - dy_top) * scale_y;
            if fy < 0.0 || fy >= im.h as f64 {
                continue;
            }
            let sy = (fy.floor() as u32).min(im.h - 1);
            let row_i = (y * s.w) as usize;
            if fast_rgba_direct && clip.is_none() {
                let sx_start_f = (x0 as f64 + 0.5 - dx_origin) * scale_x;
                let src_row = (sy * im.w) as usize * 4;
                let dst_row = unsafe { std::slice::from_raw_parts_mut(pix.data.add(y as usize * pix.stride), (s.w as usize) * 4) };
                for x in x0..x1 {
                    let fx = sx_start_f + (x - x0) as f64;
                    if fx < 0.0 || fx >= im.w as f64 {
                        continue;
                    }
                    let sx = (fx as u32).min(im.w - 1) as usize;
                    let so = src_row + sx * 4;
                    let a = im.rgba[so + 3];
                    if a == 0 {
                        continue;
                    }
                    let doff = (x as usize) * 4;
                    if a == 255 || mode == 17 {
                        let a16 = a as u16;
                        if a == 255 {
                            dst_row[doff..doff + 4].copy_from_slice(&im.rgba[so..so + 4]);
                        } else {
                            dst_row[doff] = ((im.rgba[so] as u16 * a16) / 255) as u8;
                            dst_row[doff + 1] = ((im.rgba[so + 1] as u16 * a16) / 255) as u8;
                            dst_row[doff + 2] = ((im.rgba[so + 2] as u16 * a16) / 255) as u8;
                            dst_row[doff + 3] = a;
                        }
                    } else {
                        let a16 = a as u16;
                        let inv = 255 - a16;
                        let sr = (im.rgba[so] as u16 * a16) / 255;
                        let sg = (im.rgba[so + 1] as u16 * a16) / 255;
                        let sb = (im.rgba[so + 2] as u16 * a16) / 255;
                        dst_row[doff] = (sr + dst_row[doff] as u16 * inv / 255) as u8;
                        dst_row[doff + 1] = (sg + dst_row[doff + 1] as u16 * inv / 255) as u8;
                        dst_row[doff + 2] = (sb + dst_row[doff + 2] as u16 * inv / 255) as u8;
                        dst_row[doff + 3] = (a16 + dst_row[doff + 3] as u16 * inv / 255) as u8;
                    }
                }
                continue;
            }
            for x in x0..x1 {
                let fx = (x as f64 + 0.5 - dx_origin) * scale_x;
                if fx < 0.0 || fx >= im.w as f64 {
                    continue;
                }
                let px = if one_to_one {
                    let sx = (fx as u32).min(im.w - 1);
                    let o = ((sy * im.w + sx) * 4) as usize;
                    [im.rgba[o], im.rgba[o + 1], im.rgba[o + 2], im.rgba[o + 3]]
                } else {
                    image::sample_image(im, fx, fy, bilinear)
                };
                let mut a = px[3] as u16;
                if let Some(cl) = clip {
                    a = (a * cl[row_i + x as usize] as u16) / 255;
                }
                a = (a * alpha_u8) / 255;
                if a == 0 && mode == 0 {
                    continue;
                }
                let premul = if a == 255 {
                    [px[0], px[1], px[2], 255]
                } else {
                    [((px[0] as u16 * a) / 255) as u8, ((px[1] as u16 * a) / 255) as u8, ((px[2] as u16 * a) / 255) as u8, a as u8]
                };
                raster::composite_pixel(&pix, x, y, 255, premul, mode);
            }
        }
        return;
    }

    let inv = ctm.inverted();
    for y in y0..y1 {
        let row_i = (y * s.w) as usize;
        for x in x0..x1 {
            let (ux, uy) = inv.apply(x as f64 + 0.5, y as f64 + 0.5);
            if ux < rect.origin.x || uy < rect.origin.y || ux >= rect.origin.x + rect.size.width || uy >= rect.origin.y + rect.size.height {
                continue;
            }
            let fx = (ux - rect.origin.x) / rect.size.width * im.w as f64;
            let fy = (rect.origin.y + rect.size.height - uy) / rect.size.height * im.h as f64;
            let px = image::sample_image(im, fx, fy, bilinear);
            let mut a = px[3] as u16;
            if let Some(cl) = clip {
                a = (a * cl[row_i + x as usize] as u16) / 255;
            }
            a = (a * alpha_u8) / 255;
            if a == 0 && mode == 0 {
                continue;
            }
            let premul = if a == 255 {
                [px[0], px[1], px[2], 255]
            } else {
                [((px[0] as u16 * a) / 255) as u8, ((px[1] as u16 * a) / 255) as u8, ((px[2] as u16 * a) / 255) as u8, a as u8]
            };
            raster::composite_pixel(&pix, x, y, 255, premul, mode);
        }
    }
}
pub unsafe extern "C" fn CGGradientCreateWithColorComponents(space: CFTypeRef, comps: *const f64, locs: *const f64, count: usize) -> CFTypeRef {
    if comps.is_null() || count == 0 {
        return std::ptr::null();
    }
    let n = color::space_body(space).map(|s| s.ncomp as usize).unwrap_or(3);
    let raw = unsafe { std::slice::from_raw_parts(comps, count * (n + 1)) };
    let mut stops = Vec::new();
    for i in 0..count {
        let base = i * (n + 1);
        let loc = if locs.is_null() { i as f64 / (count as f64 - 1.0).max(1.0) } else { unsafe { *locs.add(i) } };
        let mut rgba = [0.0; 4];
        if n == 1 {
            rgba = [raw[base], raw[base], raw[base], raw[base + 1]];
        } else if n >= 3 {
            rgba = [raw[base], raw[base + 1], raw[base + 2], raw[base + n]];
        }
        stops.push((loc, raster::premul_from_straight(rgba, 1.0)));
    }
    obj::adopt(gid(), Gradient { stops })
}
pub unsafe extern "C" fn CGGradientCreateWithColors(space: CFTypeRef, colors: CFTypeRef, locs: *const f64) -> CFTypeRef {
    let Some(vals) = cf::array::values(colors) else { return std::ptr::null() };
    let mut comps = Vec::new();
    let n = color::space_body(space).map(|s| s.ncomp as usize).unwrap_or(3);
    for c in &vals {
        let rgba = rgba_of(*c);
        if n == 1 {
            comps.extend_from_slice(&[rgba[0], rgba[3]]);
        } else {
            comps.extend_from_slice(&rgba);
        }
    }
    CGGradientCreateWithColorComponents(space, comps.as_ptr(), locs, vals.len())
}
pub unsafe extern "C" fn CGGradientRelease(p: CFTypeRef) {
    cf::release(p);
}
pub unsafe extern "C" fn CGGradientRetain(p: CFTypeRef) -> CFTypeRef {
    cf::retain(p)
}
fn paint_gradient(s: &mut State, color_at: impl Fn(f64, f64) -> [u8; 4]) {
    let pix = pix_of(s);
    let clip = s.g.clip.clone();
    let w = s.w;
    let h = s.h;
    let blend = s.g.blend;
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            let cov = if let Some(cl) = &clip {
                let c = cl[i];
                if c == 0 { continue; }
                c
            } else {
                255
            };
            let col = color_at(x as f64 + 0.5, y as f64 + 0.5);
            raster::composite_pixel(&pix, x, y, cov, col, blend);
        }
    }
}
pub unsafe extern "C" fn CGContextDrawLinearGradient(c: CFTypeRef, g: CFTypeRef, start: CGPoint, end: CGPoint, options: u32) -> () {
    let Some(grad) = gbody(g) else { return };
    let Some(mut s) = lock(c) else { return };
    let stops = grad.stops.clone();
    let (sx, sy) = s.g.ctm.apply(start.x, start.y);
    let (ex, ey) = s.g.ctm.apply(end.x, end.y);
    let dx = ex - sx;
    let dy = ey - sy;
    let len2 = dx * dx + dy * dy;
    let extend = options & 3 != 0;
    paint_gradient(&mut s, |x, y| {
        let t = if len2 < 1e-12 { 0.0 } else { ((x - sx) * dx + (y - sy) * dy) / len2 };
        raster::sample_gradient(&stops, t, extend || options != 0)
    });
}
pub unsafe extern "C" fn CGContextDrawRadialGradient(c: CFTypeRef, g: CFTypeRef, start: CGPoint, sr: f64, end: CGPoint, er: f64, options: u32) {
    let Some(grad) = gbody(g) else { return };
    let Some(mut s) = lock(c) else { return };
    let stops = grad.stops.clone();
    let (sx, sy) = s.g.ctm.apply(start.x, start.y);
    let (ex, ey) = s.g.ctm.apply(end.x, end.y);
    let scale = ((s.g.ctm.a.abs() + s.g.ctm.d.abs()) * 0.5).max(1e-6);
    let sr = sr * scale;
    let er = er * scale;
    paint_gradient(&mut s, |x, y| {
        // approximate t by distance from start toward end
        let d0 = ((x - sx).powi(2) + (y - sy).powi(2)).sqrt();
        let t = if (er - sr).abs() < 1e-6 { 0.0 } else { (d0 - sr) / (er - sr) };
        let _ = (ex, ey);
        raster::sample_gradient(&stops, t, options != 0)
    });
}

pub fn fill_color(c: CFTypeRef) -> [f64; 4] {
    lock(c).map(|s| s.g.fill).unwrap_or([0.0, 0.0, 0.0, 1.0])
}

pub fn ctm_scale(c: CFTypeRef) -> f64 {
    lock(c)
        .map(|s| {
            let sx = (s.g.ctm.a * s.g.ctm.a + s.g.ctm.b * s.g.ctm.b).sqrt();
            let sy = (s.g.ctm.c * s.g.ctm.c + s.g.ctm.d * s.g.ctm.d).sqrt();
            let sc = (sx + sy) * 0.5;
            if sc.is_finite() && sc > 0.05 { sc } else { 1.0 }
        })
        .unwrap_or(1.0)
}

/// Draw a grayscale glyph bitmap rendered in device-pixel units around `(origin_x, origin_y)` (in user space).
pub fn blit_mask(c: CFTypeRef, origin_x: f64, origin_y: f64, left: i32, top: i32, width: u32, rows: u32, pixels: &[u8], color: [f64; 4]) {
    let Some(s) = lock(c) else { return };
    if width == 0 || rows == 0 {
        return;
    }
    let premul = raster::premul_from_straight(color, s.g.alpha);
    let pix = pix_of(&s);
    let clip = s.g.clip.clone();
    let ctm = s.g.ctm;
    let blend = s.g.blend;
    let (ox, oy) = ctm.apply(origin_x, origin_y);
    let base_x = ox.round() as i32 + left;
    let base_y = oy.round() as i32 - top;
    for row in 0..rows {
        let y = base_y + row as i32;
        if y < 0 || y >= s.h {
            continue;
        }
        let row_off = (row * width) as usize;
        for col in 0..width {
            let mut cov = pixels[row_off + col as usize];
            if cov == 0 {
                continue;
            }
            let x = base_x + col as i32;
            if x < 0 || x >= s.w {
                continue;
            }
            if let Some(cl) = &clip {
                cov = ((cov as u16 * cl[(y * s.w + x) as usize] as u16) / 255) as u8;
                if cov == 0 {
                    continue;
                }
            }
            raster::composite_pixel(&pix, x, y, cov, premul, blend);
        }
    }
}

pub unsafe extern "C" fn CGContextShowGlyphsAtPositions(c: CFTypeRef, glyphs: *const u16, positions: *const CGPoint, count: usize) {
    let Some(s) = lock(c) else { return };
    let Some(font) = s.g.font.clone() else { return };
    let size = s.g.font_size;
    let fill = s.g.fill;
    let tm = s.g.text_matrix;
    let sx = (s.g.ctm.a * s.g.ctm.a + s.g.ctm.b * s.g.ctm.b).sqrt();
    let sy = (s.g.ctm.c * s.g.ctm.c + s.g.ctm.d * s.g.ctm.d).sqrt();
    let tm_sc = ((tm.a * tm.a + tm.b * tm.b).sqrt() + (tm.c * tm.c + tm.d * tm.d).sqrt()) * 0.5;
    let dev_size = (size * ((sx + sy) * 0.5).max(0.05) * tm_sc.max(0.05)).clamp(1.0, 512.0);
    drop(s);
    if glyphs.is_null() || positions.is_null() {
        return;
    }
    let gs = unsafe { std::slice::from_raw_parts(glyphs, count) };
    let ps = unsafe { std::slice::from_raw_parts(positions, count) };
    for (g, p) in gs.iter().zip(ps.iter()) {
        let (x, y) = tm.apply(p.x, p.y);
        if let Some(bm) = font.face.render(*g as u32, dev_size) {
            blit_mask(c, x, y, bm.left, bm.top, bm.width, bm.rows, &bm.pixels, fill);
        }
    }
}

pub unsafe extern "C" fn CGBitmapContextGetData(c: CFTypeRef) -> *mut u8 {
    lock(c).map(|s| s.data).unwrap_or(std::ptr::null_mut())
}
pub unsafe extern "C" fn CGBitmapContextGetWidth(c: CFTypeRef) -> usize {
    lock(c).map(|s| s.w as usize).unwrap_or(0)
}
pub unsafe extern "C" fn CGBitmapContextGetHeight(c: CFTypeRef) -> usize {
    lock(c).map(|s| s.h as usize).unwrap_or(0)
}
pub unsafe extern "C" fn CGBitmapContextGetBytesPerRow(c: CFTypeRef) -> usize {
    lock(c).map(|s| s.stride).unwrap_or(0)
}
pub unsafe extern "C" fn CGBitmapContextGetBitsPerPixel(c: CFTypeRef) -> usize {
    lock(c).map(|s| match s.fmt {
        Fmt::Gray => 8,
        Fmt::Rgb => 24,
        Fmt::Rgba { .. } => 32,
    }).unwrap_or(0)
}
pub unsafe extern "C" fn CGBitmapContextGetBitsPerComponent(c: CFTypeRef) -> usize {
    if lock(c).is_some() { 8 } else { 0 }
}
pub unsafe extern "C" fn CGBitmapContextGetColorSpace(c: CFTypeRef) -> CFTypeRef {
    lock(c).map(|s| s.cs).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CGBitmapContextGetAlphaInfo(c: CFTypeRef) -> u32 {
    let _ = c;
    1
}
pub unsafe extern "C" fn CGBitmapContextGetBitmapInfo(c: CFTypeRef) -> u32 {
    let _ = c;
    1
}
pub unsafe extern "C" fn CGBitmapContextCreateImage(c: CFTypeRef) -> CFTypeRef {
    let Some(s) = lock(c) else { return std::ptr::null() };
    let mut rgba = vec![0u8; (s.w * s.h) as usize * 4];
    for y in 0..s.h {
        for x in 0..s.w {
            let px = raster::read_px(&pix_of(&s), x, y);
            let a = px[3];
            let (r, g, b) = if a == 0 || a == 255 {
                (px[0], px[1], px[2])
            } else {
                (((px[0] as u16 * 255) / a as u16) as u8, ((px[1] as u16 * 255) / a as u16) as u8, ((px[2] as u16 * 255) / a as u16) as u8)
            };
            let o = ((y * s.w + x) * 4) as usize;
            rgba[o] = r;
            rgba[o + 1] = g;
            rgba[o + 2] = b;
            rgba[o + 3] = a;
        }
    }
    let w = s.w as u32;
    let h = s.h as u32;
    drop(s);
    // image_from is private; build via provider + CGImageCreate
    let prov = image::CGDataProviderCreateWithData(std::ptr::null_mut(), rgba.as_ptr(), rgba.len(), None);
    let space = color::device_rgb();
    let img = image::CGImageCreate(w as usize, h as usize, 8, 32, (w * 4) as usize, space, image::ALPHA_PREMUL_LAST, prov, std::ptr::null(), false, 0);
    cf::release(prov);
    cf::release(space);
    img
}
pub unsafe extern "C" fn CGContextRelease(c: CFTypeRef) {
    cf::release(c);
}
pub unsafe extern "C" fn CGContextRetain(c: CFTypeRef) -> CFTypeRef {
    cf::retain(c)
}
pub unsafe extern "C" fn CGContextGetTypeID() -> usize {
    id() as usize
}
pub unsafe extern "C" fn CGContextConvertRectToDeviceSpace(c: CFTypeRef, r: CGRect) -> CGRect {
    lock(c).map(|s| geom::rect_apply(r, s.g.ctm)).unwrap_or(r)
}
pub unsafe extern "C" fn CGContextBeginPage(_c: CFTypeRef, _r: *const CGRect) {}
pub unsafe extern "C" fn CGContextEndPage(_c: CFTypeRef) {}
pub unsafe extern "C" fn CGContextDrawPDFPage(c: CFTypeRef, _page: CFTypeRef) {
    // No PDF content stream. Fill the clip with white so the call is safe.
    if let Some(s) = lock(c) {
        let r = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: s.w as f64, height: s.h as f64 } };
        drop(s);
        let old = lock(c).map(|s| s.g.fill);
        CGContextSetRGBFillColor(c, 1.0, 1.0, 1.0, 1.0);
        CGContextFillRect(c, r);
        if let Some(col) = old {
            if let Some(mut s) = lock(c) {
                s.g.fill = col;
            }
        }
    }
}

pub fn pixel(c: CFTypeRef, x: i32, y: i32) -> [u8; 4] {
    lock(c).map(|s| raster::read_px(&pix_of(&s), x, y)).unwrap_or([0, 0, 0, 0])
}

pub fn lookup(n: &str) -> Option<u64> {
    Some(match n {
        "CGBitmapContextCreate" => CGBitmapContextCreate as u64,
        "CGBitmapContextCreateImage" => CGBitmapContextCreateImage as u64,
        "CGBitmapContextGetData" => CGBitmapContextGetData as u64,
        "CGBitmapContextGetWidth" => CGBitmapContextGetWidth as u64,
        "CGBitmapContextGetHeight" => CGBitmapContextGetHeight as u64,
        "CGBitmapContextGetBytesPerRow" => CGBitmapContextGetBytesPerRow as u64,
        "CGBitmapContextGetBitsPerPixel" => CGBitmapContextGetBitsPerPixel as u64,
        "CGBitmapContextGetBitsPerComponent" => CGBitmapContextGetBitsPerComponent as u64,
        "CGBitmapContextGetColorSpace" => CGBitmapContextGetColorSpace as u64,
        "CGBitmapContextGetAlphaInfo" => CGBitmapContextGetAlphaInfo as u64,
        "CGBitmapContextGetBitmapInfo" => CGBitmapContextGetBitmapInfo as u64,
        "CGContextSaveGState" => CGContextSaveGState as u64,
        "CGContextRestoreGState" => CGContextRestoreGState as u64,
        "CGContextScaleCTM" => CGContextScaleCTM as u64,
        "CGContextTranslateCTM" => CGContextTranslateCTM as u64,
        "CGContextRotateCTM" => CGContextRotateCTM as u64,
        "CGContextConcatCTM" => CGContextConcatCTM as u64,
        "CGContextGetCTM" => CGContextGetCTM as u64,
        "CGContextSetCTM" => CGContextSetCTM as u64,
        "CGContextSetAlpha" => CGContextSetAlpha as u64,
        "CGContextSetBlendMode" => CGContextSetBlendMode as u64,
        "CGContextSetShouldAntialias" => CGContextSetShouldAntialias as u64,
        "CGContextSetAllowsAntialiasing" => CGContextSetAllowsAntialiasing as u64,
        "CGContextSetLineWidth" => CGContextSetLineWidth as u64,
        "CGContextSetLineCap" => CGContextSetLineCap as u64,
        "CGContextSetLineJoin" => CGContextSetLineJoin as u64,
        "CGContextSetMiterLimit" => CGContextSetMiterLimit as u64,
        "CGContextSetLineDash" => CGContextSetLineDash as u64,
        "CGContextSetFlatness" => CGContextSetFlatness as u64,
        "CGContextSetRGBFillColor" => CGContextSetRGBFillColor as u64,
        "CGContextSetRGBStrokeColor" => CGContextSetRGBStrokeColor as u64,
        "CGContextSetGrayFillColor" => CGContextSetGrayFillColor as u64,
        "CGContextSetGrayStrokeColor" => CGContextSetGrayStrokeColor as u64,
        "CGContextSetFillColorWithColor" => CGContextSetFillColorWithColor as u64,
        "CGContextSetStrokeColorWithColor" => CGContextSetStrokeColorWithColor as u64,
        "CGContextSetFillColor" => CGContextSetFillColor as u64,
        "CGContextSetStrokeColor" => CGContextSetStrokeColor as u64,
        "CGContextSetShadow" => CGContextSetShadow as u64,
        "CGContextSetShadowWithColor" => CGContextSetShadowWithColor as u64,
        "CGContextSetInterpolationQuality" => CGContextSetInterpolationQuality as u64,
        "CGContextSetAllowsFontSmoothing" => CGContextSetAllowsFontSmoothing as u64,
        "CGContextSetShouldSmoothFonts" => CGContextSetShouldSmoothFonts as u64,
        "CGContextSetAllowsFontSubpixelPositioning" => CGContextSetAllowsFontSubpixelPositioning as u64,
        "CGContextSetShouldSubpixelPositionFonts" => CGContextSetShouldSubpixelPositionFonts as u64,
        "CGContextSetAllowsFontSubpixelQuantization" => CGContextSetAllowsFontSubpixelQuantization as u64,
        "CGContextSetShouldSubpixelQuantizeFonts" => CGContextSetShouldSubpixelQuantizeFonts as u64,
        "CGContextSetFont" => CGContextSetFont as u64,
        "CGContextSetFontSize" => CGContextSetFontSize as u64,
        "CGContextSetTextMatrix" => CGContextSetTextMatrix as u64,
        "CGContextGetTextMatrix" => CGContextGetTextMatrix as u64,
        "CGContextSetTextPosition" => CGContextSetTextPosition as u64,
        "CGContextGetTextPosition" => CGContextGetTextPosition as u64,
        "CGContextSetTextDrawingMode" => CGContextSetTextDrawingMode as u64,
        "CGContextBeginPath" => CGContextBeginPath as u64,
        "CGContextMoveToPoint" => CGContextMoveToPoint as u64,
        "CGContextAddLineToPoint" => CGContextAddLineToPoint as u64,
        "CGContextAddCurveToPoint" => CGContextAddCurveToPoint as u64,
        "CGContextAddQuadCurveToPoint" => CGContextAddQuadCurveToPoint as u64,
        "CGContextAddRect" => CGContextAddRect as u64,
        "CGContextAddEllipseInRect" => CGContextAddEllipseInRect as u64,
        "CGContextAddArc" => CGContextAddArc as u64,
        "CGContextClosePath" => CGContextClosePath as u64,
        "CGContextAddPath" => CGContextAddPath as u64,
        "CGContextCopyPath" => CGContextCopyPath as u64,
        "CGContextReplacePathWithStrokedPath" => CGContextReplacePathWithStrokedPath as u64,
        "CGContextDrawPath" => CGContextDrawPath as u64,
        "CGContextFillPath" => CGContextFillPath as u64,
        "CGContextEOFillPath" => CGContextEOFillPath as u64,
        "CGContextStrokePath" => CGContextStrokePath as u64,
        "CGContextFillRect" => CGContextFillRect as u64,
        "CGContextFillRects" => CGContextFillRects as u64,
        "CGContextStrokeRect" => CGContextStrokeRect as u64,
        "CGContextStrokeRectWithWidth" => CGContextStrokeRectWithWidth as u64,
        "CGContextClearRect" => CGContextClearRect as u64,
        "CGContextFillEllipseInRect" => CGContextFillEllipseInRect as u64,
        "CGContextStrokeEllipseInRect" => CGContextStrokeEllipseInRect as u64,
        "CGContextClip" => CGContextClip as u64,
        "CGContextEOClip" => CGContextEOClip as u64,
        "CGContextClipToRect" => CGContextClipToRect as u64,
        "CGContextClipToMask" => CGContextClipToMask as u64,
        "CGContextGetClipBoundingBox" => CGContextGetClipBoundingBox as u64,
        "CGContextDrawImage" => CGContextDrawImage as u64,
        "CGContextDrawLinearGradient" => CGContextDrawLinearGradient as u64,
        "CGContextDrawRadialGradient" => CGContextDrawRadialGradient as u64,
        "CGGradientCreateWithColorComponents" => CGGradientCreateWithColorComponents as u64,
        "CGGradientCreateWithColors" => CGGradientCreateWithColors as u64,
        "CGGradientRelease" => CGGradientRelease as u64,
        "CGGradientRetain" => CGGradientRetain as u64,
        "CGContextShowGlyphsAtPositions" => CGContextShowGlyphsAtPositions as u64,
        "CGContextRelease" => CGContextRelease as u64,
        "CGContextRetain" => CGContextRetain as u64,
        "CGContextGetTypeID" => CGContextGetTypeID as u64,
        "CGContextConvertRectToDeviceSpace" => CGContextConvertRectToDeviceSpace as u64,
        "CGContextBeginPage" => CGContextBeginPage as u64,
        "CGContextEndPage" => CGContextEndPage as u64,
        "CGContextDrawPDFPage" => CGContextDrawPDFPage as u64,
        _ => return None,
    })
}
