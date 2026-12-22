//! CGPath. Elements are stored after the optional affine transform, in path space.
use crate::cg_type_id;

use super::geom::{read_xform, CGAffineTransform, CGPoint, CGRect, CGSize, CG_AFFINE_IDENTITY, CG_RECT_NULL};
use super::obj::{self, Handle};
use crate::frameworks::corefoundation::cf::{self, CFTypeRef};
use std::sync::Mutex;

pub const SLOT: u16 = 2;

#[derive(Clone, Debug)]
pub enum El {
    Move(f64, f64),
    Line(f64, f64),
    Quad(f64, f64, f64, f64),
    Cubic(f64, f64, f64, f64, f64, f64),
    Close,
}

#[derive(Clone, Debug)]
pub struct Path {
    pub els: Vec<El>,
}

impl Path {
    pub fn new() -> Self {
        Self { els: Vec::new() }
    }
    pub fn is_empty(&self) -> bool {
        self.els.is_empty()
    }
    pub fn current(&self) -> CGPoint {
        let mut c = CGPoint { x: 0.0, y: 0.0 };
        let mut start = c;
        for e in &self.els {
            match *e {
                El::Move(x, y) => {
                    c = CGPoint { x, y };
                    start = c;
                }
                El::Line(x, y) => c = CGPoint { x, y },
                El::Quad(_, _, x, y) | El::Cubic(_, _, _, _, x, y) => c = CGPoint { x, y },
                El::Close => c = start,
            }
        }
        c
    }
    pub fn start_of_subpath(&self) -> CGPoint {
        let mut start = CGPoint { x: 0.0, y: 0.0 };
        for e in &self.els {
            if let El::Move(x, y) = *e {
                start = CGPoint { x, y };
            }
        }
        start
    }
}

pub struct PathBody {
    pub path: Mutex<Path>,
}

fn id() -> u16 {
    cg_type_id!(SLOT, destroy, equal, hash, describe)
}
fn destroy(p: CFTypeRef) {
    obj::free::<PathBody>(p);
}
fn equal(a: CFTypeRef, b: CFTypeRef) -> bool {
    match (body(a), body(b)) {
        (Some(a), Some(b)) => {
            let pa = a.path.lock().unwrap_or_else(|e| e.into_inner());
            let pb = b.path.lock().unwrap_or_else(|e| e.into_inner());
            fmt_els(&pa.els) == fmt_els(&pb.els)
        }
        _ => false,
    }
}
fn fmt_els(els: &[El]) -> Vec<(u8, [i64; 6])> {
    els.iter()
        .map(|e| match *e {
            El::Move(x, y) => (0, [x.to_bits() as i64, y.to_bits() as i64, 0, 0, 0, 0]),
            El::Line(x, y) => (1, [x.to_bits() as i64, y.to_bits() as i64, 0, 0, 0, 0]),
            El::Quad(x1, y1, x, y) => (2, [x1.to_bits() as i64, y1.to_bits() as i64, x.to_bits() as i64, y.to_bits() as i64, 0, 0]),
            El::Cubic(x1, y1, x2, y2, x, y) => (3, [x1.to_bits() as i64, y1.to_bits() as i64, x2.to_bits() as i64, y2.to_bits() as i64, x.to_bits() as i64, y.to_bits() as i64]),
            El::Close => (4, [0; 6]),
        })
        .collect()
}
fn hash(p: CFTypeRef) -> u64 {
    p as u64
}
fn describe(p: CFTypeRef) -> String {
    let n = body(p).map(|b| b.path.lock().unwrap_or_else(|e| e.into_inner()).els.len()).unwrap_or(0);
    format!("<CGPath {n} elements>")
}
fn body(p: CFTypeRef) -> Option<&'static PathBody> {
    obj::body(p, id())
}
pub fn create() -> CFTypeRef {
    obj::adopt(id(), PathBody { path: Mutex::new(Path::new()) })
}
pub fn from_path(path: Path) -> CFTypeRef {
    obj::adopt(id(), PathBody { path: Mutex::new(path) })
}
pub fn with_path<R>(p: CFTypeRef, f: impl FnOnce(&Path) -> R) -> Option<R> {
    let b = body(p)?;
    let g = b.path.lock().unwrap_or_else(|e| e.into_inner());
    Some(f(&g))
}
pub fn with_path_mut<R>(p: CFTypeRef, f: impl FnOnce(&mut Path) -> R) -> Option<R> {
    let b = body(p)?;
    let mut g = b.path.lock().unwrap_or_else(|e| e.into_inner());
    Some(f(&mut g))
}
pub fn clone_path(p: CFTypeRef) -> Path {
    with_path(p, |p| p.clone()).unwrap_or_else(Path::new)
}

fn map_pt(t: CGAffineTransform, x: f64, y: f64) -> (f64, f64) {
    t.apply(x, y)
}

pub fn add_move(path: &mut Path, t: CGAffineTransform, x: f64, y: f64) {
    let (x, y) = map_pt(t, x, y);
    path.els.push(El::Move(x, y));
}
pub fn add_line(path: &mut Path, t: CGAffineTransform, x: f64, y: f64) {
    if path.els.is_empty() {
        add_move(path, t, x, y);
        return;
    }
    let (x, y) = map_pt(t, x, y);
    path.els.push(El::Line(x, y));
}
pub fn add_quad(path: &mut Path, t: CGAffineTransform, cpx: f64, cpy: f64, x: f64, y: f64) {
    let (cpx, cpy) = map_pt(t, cpx, cpy);
    let (x, y) = map_pt(t, x, y);
    path.els.push(El::Quad(cpx, cpy, x, y));
}
pub fn add_cubic(path: &mut Path, t: CGAffineTransform, c1x: f64, c1y: f64, c2x: f64, c2y: f64, x: f64, y: f64) {
    let (c1x, c1y) = map_pt(t, c1x, c1y);
    let (c2x, c2y) = map_pt(t, c2x, c2y);
    let (x, y) = map_pt(t, x, y);
    path.els.push(El::Cubic(c1x, c1y, c2x, c2y, x, y));
}

const KAPPA: f64 = 0.5522847498307936;

pub fn add_ellipse(path: &mut Path, t: CGAffineTransform, r: CGRect) {
    let x = r.origin.x;
    let y = r.origin.y;
    let w = r.size.width;
    let h = r.size.height;
    if w == 0.0 || h == 0.0 {
        return;
    }
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let rx = w * 0.5;
    let ry = h * 0.5;
    let kx = rx * KAPPA;
    let ky = ry * KAPPA;
    add_move(path, t, cx + rx, cy);
    add_cubic(path, t, cx + rx, cy + ky, cx + kx, cy + ry, cx, cy + ry);
    add_cubic(path, t, cx - kx, cy + ry, cx - rx, cy + ky, cx - rx, cy);
    add_cubic(path, t, cx - rx, cy - ky, cx - kx, cy - ry, cx, cy - ry);
    add_cubic(path, t, cx + kx, cy - ry, cx + rx, cy - ky, cx + rx, cy);
    path.els.push(El::Close);
}

pub fn add_rect(path: &mut Path, t: CGAffineTransform, r: CGRect) {
    let x = r.origin.x;
    let y = r.origin.y;
    let w = r.size.width;
    let h = r.size.height;
    add_move(path, t, x, y);
    add_line(path, t, x + w, y);
    add_line(path, t, x + w, y + h);
    add_line(path, t, x, y + h);
    path.els.push(El::Close);
}

pub fn add_rounded(path: &mut Path, t: CGAffineTransform, r: CGRect, rx: f64, ry: f64) {
    let mut rx = rx.abs();
    let mut ry = ry.abs();
    let w = r.size.width.abs();
    let h = r.size.height.abs();
    if w == 0.0 || h == 0.0 {
        return;
    }
    rx = rx.min(w * 0.5);
    ry = ry.min(h * 0.5);
    if rx < 0.01 && ry < 0.01 {
        add_rect(path, t, r);
        return;
    }
    let x = if r.size.width < 0.0 { r.origin.x + r.size.width } else { r.origin.x };
    let y = if r.size.height < 0.0 { r.origin.y + r.size.height } else { r.origin.y };
    let kx = rx * KAPPA;
    let ky = ry * KAPPA;
    add_move(path, t, x + rx, y);
    add_line(path, t, x + w - rx, y);
    add_cubic(path, t, x + w - rx + kx, y, x + w, y + ry - ky, x + w, y + ry);
    add_line(path, t, x + w, y + h - ry);
    add_cubic(path, t, x + w, y + h - ry + ky, x + w - rx + kx, y + h, x + w - rx, y + h);
    add_line(path, t, x + rx, y + h);
    add_cubic(path, t, x + rx - kx, y + h, x, y + h - ry + ky, x, y + h - ry);
    add_line(path, t, x, y + ry);
    add_cubic(path, t, x, y + ry - ky, x + rx - kx, y, x + rx, y);
    path.els.push(El::Close);
}

pub fn add_arc(path: &mut Path, t: CGAffineTransform, cx: f64, cy: f64, radius: f64, start: f64, end: f64, clockwise: bool) {
    if radius == 0.0 {
        add_line(path, t, cx, cy);
        return;
    }
    let mut sweep = end - start;
    if clockwise {
        if sweep >= 0.0 {
            sweep -= std::f64::consts::TAU;
        }
    } else if sweep <= 0.0 {
        sweep += std::f64::consts::TAU;
    }
    let steps = ((sweep.abs() / (std::f64::consts::FRAC_PI_2)).ceil() as i32).clamp(1, 16);
    let delta = sweep / steps as f64;
    let mut a0 = start;
    if path.els.is_empty() {
        add_move(path, t, cx + radius * a0.cos(), cy + radius * a0.sin());
    } else {
        add_line(path, t, cx + radius * a0.cos(), cy + radius * a0.sin());
    }
    for _ in 0..steps {
        let a1 = a0 + delta;
        let k = 4.0 / 3.0 * (delta * 0.5).tan();
        let (c0, s0) = (a0.cos(), a0.sin());
        let (c1, s1) = (a1.cos(), a1.sin());
        add_cubic(
            path,
            t,
            cx + radius * (c0 - k * s0),
            cy + radius * (s0 + k * c0),
            cx + radius * (c1 + k * s1),
            cy + radius * (s1 - k * c1),
            cx + radius * c1,
            cy + radius * s1,
        );
        a0 = a1;
    }
}

/// Arc tangent to the current point → (x1,y1) and (x1,y1) → (x2,y2).
pub fn add_arc_to(path: &mut Path, t: CGAffineTransform, x1: f64, y1: f64, x2: f64, y2: f64, radius: f64) {
    let cur = path.current();
    // current is already in path space; inverse-transform so add_* can reapply t.
    let inv = t.inverted();
    let (x0, y0) = inv.apply(cur.x, cur.y);
    if radius <= 0.0 {
        add_line(path, t, x1, y1);
        return;
    }
    let d1x = x0 - x1;
    let d1y = y0 - y1;
    let d2x = x2 - x1;
    let d2y = y2 - y1;
    let l1 = (d1x * d1x + d1y * d1y).sqrt();
    let l2 = (d2x * d2x + d2y * d2y).sqrt();
    if l1 < 1e-9 || l2 < 1e-9 {
        add_line(path, t, x1, y1);
        return;
    }
    let u1x = d1x / l1;
    let u1y = d1y / l1;
    let u2x = d2x / l2;
    let u2y = d2y / l2;
    let cos = (u1x * u2x + u1y * u2y).clamp(-1.0, 1.0);
    let ang = cos.acos();
    if ang < 1e-4 || (std::f64::consts::PI - ang).abs() < 1e-4 {
        add_line(path, t, x1, y1);
        return;
    }
    let dist = radius / (ang * 0.5).tan();
    let dist = dist.min(l1).min(l2);
    let t1x = x1 + u1x * dist;
    let t1y = y1 + u1y * dist;
    let t2x = x1 + u2x * dist;
    let t2y = y1 + u2y * dist;
    let cross = u1x * u2y - u1y * u2x;
    let bisx = u1x + u2x;
    let bisy = u1y + u2y;
    let bl = (bisx * bisx + bisy * bisy).sqrt().max(1e-9);
    let _ = (bisx, bisy);
    // The bisector from the corner points into the angle. For the center, offset along the
    // angle bisector by radius/sin(ang/2). The direction of the bisector of the incoming
    // (from p0) and outgoing (to p2) unit vectors already points into the wedge.
    let cx = x1 + (u1x + u2x) / bl * (radius / (ang * 0.5).sin());
    let cy = y1 + (u1y + u2y) / bl * (radius / (ang * 0.5).sin());
    let a0 = (t1y - cy).atan2(t1x - cx);
    let a1 = (t2y - cy).atan2(t2x - cx);
    add_line(path, t, t1x, t1y);
    let clockwise = cross < 0.0;
    add_arc(path, t, cx, cy, radius, a0, a1, clockwise);
}

pub fn transform_path(path: &Path, t: CGAffineTransform) -> Path {
    let mut o = Path::new();
    for e in &path.els {
        match *e {
            El::Move(x, y) => {
                let (x, y) = t.apply(x, y);
                o.els.push(El::Move(x, y));
            }
            El::Line(x, y) => {
                let (x, y) = t.apply(x, y);
                o.els.push(El::Line(x, y));
            }
            El::Quad(x1, y1, x, y) => {
                let (x1, y1) = t.apply(x1, y1);
                let (x, y) = t.apply(x, y);
                o.els.push(El::Quad(x1, y1, x, y));
            }
            El::Cubic(x1, y1, x2, y2, x, y) => {
                let (x1, y1) = t.apply(x1, y1);
                let (x2, y2) = t.apply(x2, y2);
                let (x, y) = t.apply(x, y);
                o.els.push(El::Cubic(x1, y1, x2, y2, x, y));
            }
            El::Close => o.els.push(El::Close),
        }
    }
    o
}

fn dist_to_seg(px: f64, py: f64, ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
    let dx = bx - ax;
    let dy = by - ay;
    let len2 = dx * dx + dy * dy;
    if len2 < 1e-18 {
        return ((px - ax).powi(2) + (py - ay).powi(2)).sqrt();
    }
    let t = (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0);
    let qx = ax + t * dx;
    let qy = ay + t * dy;
    ((px - qx).powi(2) + (py - qy).powi(2)).sqrt()
}

fn flatten_cubic(out: &mut Vec<(f64, f64)>, x0: f64, y0: f64, x1: f64, y1: f64, x2: f64, y2: f64, x3: f64, y3: f64, flat: f64, depth: i32) {
    if depth > 12 || (dist_to_seg(x1, y1, x0, y0, x3, y3) <= flat && dist_to_seg(x2, y2, x0, y0, x3, y3) <= flat) {
        out.push((x3, y3));
        return;
    }
    let x01 = (x0 + x1) * 0.5;
    let y01 = (y0 + y1) * 0.5;
    let x12 = (x1 + x2) * 0.5;
    let y12 = (y1 + y2) * 0.5;
    let x23 = (x2 + x3) * 0.5;
    let y23 = (y2 + y3) * 0.5;
    let x012 = (x01 + x12) * 0.5;
    let y012 = (y01 + y12) * 0.5;
    let x123 = (x12 + x23) * 0.5;
    let y123 = (y12 + y23) * 0.5;
    let x0123 = (x012 + x123) * 0.5;
    let y0123 = (y012 + y123) * 0.5;
    flatten_cubic(out, x0, y0, x01, y01, x012, y012, x0123, y0123, flat, depth + 1);
    flatten_cubic(out, x0123, y0123, x123, y123, x23, y23, x3, y3, flat, depth + 1);
}

fn flatten_quad(out: &mut Vec<(f64, f64)>, x0: f64, y0: f64, x1: f64, y1: f64, x2: f64, y2: f64, flat: f64, depth: i32) {
    if depth > 12 || dist_to_seg(x1, y1, x0, y0, x2, y2) <= flat {
        out.push((x2, y2));
        return;
    }
    let x01 = (x0 + x1) * 0.5;
    let y01 = (y0 + y1) * 0.5;
    let x12 = (x1 + x2) * 0.5;
    let y12 = (y1 + y2) * 0.5;
    let xm = (x01 + x12) * 0.5;
    let ym = (y01 + y12) * 0.5;
    flatten_quad(out, x0, y0, x01, y01, xm, ym, flat, depth + 1);
    flatten_quad(out, xm, ym, x12, y12, x2, y2, flat, depth + 1);
}

/// Polyline in the same coordinate space. Curves become lines. `flat` is in that space.
pub fn flatten(path: &Path, flat: f64) -> Vec<Vec<(f64, f64)>> {
    let mut subs = Vec::new();
    let mut cur: Vec<(f64, f64)> = Vec::new();
    let mut cx = 0.0;
    let mut cy = 0.0;
    let mut sx = 0.0;
    let mut sy = 0.0;
    let flat = flat.max(0.05);
    for e in &path.els {
        match *e {
            El::Move(x, y) => {
                if cur.len() > 1 {
                    subs.push(std::mem::take(&mut cur));
                } else {
                    cur.clear();
                }
                cur.push((x, y));
                cx = x;
                cy = y;
                sx = x;
                sy = y;
            }
            El::Line(x, y) => {
                if cur.is_empty() {
                    cur.push((x, y));
                    sx = x;
                    sy = y;
                }
                cur.push((x, y));
                cx = x;
                cy = y;
            }
            El::Quad(x1, y1, x, y) => {
                if cur.is_empty() {
                    cur.push((cx, cy));
                }
                flatten_quad(&mut cur, cx, cy, x1, y1, x, y, flat, 0);
                cx = x;
                cy = y;
            }
            El::Cubic(x1, y1, x2, y2, x, y) => {
                if cur.is_empty() {
                    cur.push((cx, cy));
                }
                flatten_cubic(&mut cur, cx, cy, x1, y1, x2, y2, x, y, flat, 0);
                cx = x;
                cy = y;
            }
            El::Close => {
                if !cur.is_empty() {
                    let (lx, ly) = *cur.last().unwrap();
                    if (lx - sx).abs() > 1e-6 || (ly - sy).abs() > 1e-6 {
                        cur.push((sx, sy));
                    }
                    subs.push(std::mem::take(&mut cur));
                }
                cx = sx;
                cy = sy;
            }
        }
    }
    if cur.len() > 1 {
        subs.push(cur);
    }
    subs
}

pub fn bounds_controls(path: &Path) -> CGRect {
    let mut minx = f64::INFINITY;
    let mut miny = f64::INFINITY;
    let mut maxx = f64::NEG_INFINITY;
    let mut maxy = f64::NEG_INFINITY;
    let mut any = false;
    let mut consider = |x: f64, y: f64| {
        any = true;
        minx = minx.min(x);
        miny = miny.min(y);
        maxx = maxx.max(x);
        maxy = maxy.max(y);
    };
    for e in &path.els {
        match *e {
            El::Move(x, y) | El::Line(x, y) => consider(x, y),
            El::Quad(x1, y1, x, y) => {
                consider(x1, y1);
                consider(x, y);
            }
            El::Cubic(x1, y1, x2, y2, x, y) => {
                consider(x1, y1);
                consider(x2, y2);
                consider(x, y);
            }
            El::Close => {}
        }
    }
    if !any {
        CG_RECT_NULL
    } else {
        CGRect { origin: CGPoint { x: minx, y: miny }, size: CGSize { width: maxx - minx, height: maxy - miny } }
    }
}

pub fn bounds_tight(path: &Path) -> CGRect {
    let subs = flatten(path, 0.25);
    let mut minx = f64::INFINITY;
    let mut miny = f64::INFINITY;
    let mut maxx = f64::NEG_INFINITY;
    let mut maxy = f64::NEG_INFINITY;
    let mut any = false;
    for s in subs {
        for (x, y) in s {
            any = true;
            minx = minx.min(x);
            miny = miny.min(y);
            maxx = maxx.max(x);
            maxy = maxy.max(y);
        }
    }
    if !any {
        CG_RECT_NULL
    } else {
        CGRect { origin: CGPoint { x: minx, y: miny }, size: CGSize { width: maxx - minx, height: maxy - miny } }
    }
}

pub fn contains(path: &Path, x: f64, y: f64, even_odd: bool) -> bool {
    let subs = flatten(path, 0.35);
    let mut wind = 0i32;
    for s in &subs {
        if s.len() < 2 {
            continue;
        }
        for w in s.windows(2) {
            let (x0, y0) = w[0];
            let (x1, y1) = w[1];
            if (y0 > y) != (y1 > y) {
                let t = (y - y0) / (y1 - y0);
                let xi = x0 + t * (x1 - x0);
                if x < xi {
                    wind += if y1 > y0 { 1 } else { -1 };
                }
            }
        }
    }
    if even_odd {
        wind.abs() % 2 == 1
    } else {
        wind != 0
    }
}

#[repr(C)]
struct PathElement {
    kind: i32,
    points: *mut CGPoint,
}

pub unsafe extern "C" fn CGPathCreateMutable() -> CFTypeRef {
    create()
}
pub unsafe extern "C" fn CGPathCreateMutableCopy(src: CFTypeRef) -> CFTypeRef {
    from_path(clone_path(src))
}
pub unsafe extern "C" fn CGPathCreateCopy(src: CFTypeRef) -> CFTypeRef {
    from_path(clone_path(src))
}
pub unsafe extern "C" fn CGPathCreateWithRect(r: CGRect, t: *const CGAffineTransform) -> CFTypeRef {
    let mut p = Path::new();
    add_rect(&mut p, read_xform(t), r);
    from_path(p)
}
pub unsafe extern "C" fn CGPathCreateWithEllipseInRect(r: CGRect, t: *const CGAffineTransform) -> CFTypeRef {
    let mut p = Path::new();
    add_ellipse(&mut p, read_xform(t), r);
    from_path(p)
}
pub unsafe extern "C" fn CGPathCreateWithRoundedRect(r: CGRect, rx: f64, ry: f64, t: *const CGAffineTransform) -> CFTypeRef {
    let mut p = Path::new();
    add_rounded(&mut p, read_xform(t), r, rx, ry);
    from_path(p)
}
pub unsafe extern "C" fn CGPathMoveToPoint(p: CFTypeRef, t: *const CGAffineTransform, x: f64, y: f64) {
    with_path_mut(p, |path| add_move(path, read_xform(t), x, y));
}
pub unsafe extern "C" fn CGPathAddLineToPoint(p: CFTypeRef, t: *const CGAffineTransform, x: f64, y: f64) {
    with_path_mut(p, |path| add_line(path, read_xform(t), x, y));
}
pub unsafe extern "C" fn CGPathAddQuadCurveToPoint(p: CFTypeRef, t: *const CGAffineTransform, cpx: f64, cpy: f64, x: f64, y: f64) {
    with_path_mut(p, |path| add_quad(path, read_xform(t), cpx, cpy, x, y));
}
pub unsafe extern "C" fn CGPathAddCurveToPoint(p: CFTypeRef, t: *const CGAffineTransform, c1x: f64, c1y: f64, c2x: f64, c2y: f64, x: f64, y: f64) {
    with_path_mut(p, |path| add_cubic(path, read_xform(t), c1x, c1y, c2x, c2y, x, y));
}
pub unsafe extern "C" fn CGPathAddRect(p: CFTypeRef, t: *const CGAffineTransform, r: CGRect) {
    with_path_mut(p, |path| add_rect(path, read_xform(t), r));
}
pub unsafe extern "C" fn CGPathAddRects(p: CFTypeRef, t: *const CGAffineTransform, rects: *const CGRect, count: usize) {
    if rects.is_null() || count == 0 {
        return;
    }
    let rs = unsafe { std::slice::from_raw_parts(rects, count) };
    with_path_mut(p, |path| {
        for r in rs {
            add_rect(path, read_xform(t), *r);
        }
    });
}
pub unsafe extern "C" fn CGPathAddEllipseInRect(p: CFTypeRef, t: *const CGAffineTransform, r: CGRect) {
    with_path_mut(p, |path| add_ellipse(path, read_xform(t), r));
}
pub unsafe extern "C" fn CGPathAddRoundedRect(p: CFTypeRef, t: *const CGAffineTransform, r: CGRect, rx: f64, ry: f64) {
    with_path_mut(p, |path| add_rounded(path, read_xform(t), r, rx, ry));
}
pub unsafe extern "C" fn CGPathAddArc(p: CFTypeRef, t: *const CGAffineTransform, x: f64, y: f64, r: f64, start: f64, end: f64, cw: bool) {
    with_path_mut(p, |path| add_arc(path, read_xform(t), x, y, r, start, end, cw));
}
pub unsafe extern "C" fn CGPathAddArcToPoint(p: CFTypeRef, t: *const CGAffineTransform, x1: f64, y1: f64, x2: f64, y2: f64, r: f64) {
    with_path_mut(p, |path| add_arc_to(path, read_xform(t), x1, y1, x2, y2, r));
}
pub unsafe extern "C" fn CGPathCloseSubpath(p: CFTypeRef) {
    with_path_mut(p, |path| path.els.push(El::Close));
}
pub unsafe extern "C" fn CGPathAddPath(p: CFTypeRef, t: *const CGAffineTransform, src: CFTypeRef) {
    let extra = transform_path(&clone_path(src), read_xform(t));
    with_path_mut(p, |path| path.els.extend(extra.els));
}
pub unsafe extern "C" fn CGPathGetBoundingBox(p: CFTypeRef) -> CGRect {
    with_path(p, bounds_controls).unwrap_or(CG_RECT_NULL)
}
pub unsafe extern "C" fn CGPathGetPathBoundingBox(p: CFTypeRef) -> CGRect {
    with_path(p, bounds_tight).unwrap_or(CG_RECT_NULL)
}
pub unsafe extern "C" fn CGPathContainsPoint(p: CFTypeRef, t: *const CGAffineTransform, pt: CGPoint, eo: bool) -> bool {
    let path = clone_path(p);
    let inv = read_xform(t).inverted();
    let (x, y) = if t.is_null() { (pt.x, pt.y) } else { inv.apply(pt.x, pt.y) };
    contains(&path, x, y, eo)
}
pub unsafe extern "C" fn CGPathIsEmpty(p: CFTypeRef) -> bool {
    with_path(p, |p| p.is_empty()).unwrap_or(true)
}
pub unsafe extern "C" fn CGPathIsRect(p: CFTypeRef, out: *mut CGRect) -> bool {
    let Some(path) = with_path(p, |p| p.clone()) else { return false };
    if path.els.len() != 5 {
        return false;
    }
    let pts: Vec<(f64, f64)> = path
        .els
        .iter()
        .filter_map(|e| match *e {
            El::Move(x, y) | El::Line(x, y) => Some((x, y)),
            _ => None,
        })
        .collect();
    if pts.len() != 4 || !matches!(path.els.last(), Some(El::Close)) {
        return false;
    }
    let xs = [pts[0].0, pts[1].0, pts[2].0, pts[3].0];
    let ys = [pts[0].1, pts[1].1, pts[2].1, pts[3].1];
    let minx = xs.into_iter().fold(f64::INFINITY, f64::min);
    let maxx = xs.into_iter().fold(f64::NEG_INFINITY, f64::max);
    let miny = ys.into_iter().fold(f64::INFINITY, f64::min);
    let maxy = ys.into_iter().fold(f64::NEG_INFINITY, f64::max);
    if !out.is_null() {
        unsafe {
            *out = CGRect { origin: CGPoint { x: minx, y: miny }, size: CGSize { width: maxx - minx, height: maxy - miny } };
        }
    }
    true
}
pub unsafe extern "C" fn CGPathGetCurrentPoint(p: CFTypeRef) -> CGPoint {
    with_path(p, |p| p.current()).unwrap_or(CGPoint { x: 0.0, y: 0.0 })
}
pub unsafe extern "C" fn CGPathApply(p: CFTypeRef, info: *mut std::ffi::c_void, f: Option<unsafe extern "C" fn(*mut std::ffi::c_void, *const PathElement)>) {
    let Some(func) = f else { return };
    let path = clone_path(p);
    for e in &path.els {
        let (kind, mut pts) = match *e {
            El::Move(x, y) => (0, [CGPoint { x, y }, CGPoint { x: 0.0, y: 0.0 }, CGPoint { x: 0.0, y: 0.0 }]),
            El::Line(x, y) => (1, [CGPoint { x, y }, CGPoint { x: 0.0, y: 0.0 }, CGPoint { x: 0.0, y: 0.0 }]),
            El::Quad(x1, y1, x, y) => (2, [CGPoint { x: x1, y: y1 }, CGPoint { x, y }, CGPoint { x: 0.0, y: 0.0 }]),
            El::Cubic(x1, y1, x2, y2, x, y) => (3, [CGPoint { x: x1, y: y1 }, CGPoint { x: x2, y: y2 }, CGPoint { x, y }]),
            El::Close => (4, [CGPoint { x: 0.0, y: 0.0 }; 3]),
        };
        let el = PathElement { kind, points: pts.as_mut_ptr() };
        unsafe { func(info, &el) };
    }
}
pub unsafe extern "C" fn CGPathApplyWithBlock(p: CFTypeRef, block: *mut u8) {
    if block.is_null() {
        return;
    }
    let inv = crate::frameworks::blocks::invoke_ptr(block);
    if inv == 0 {
        return;
    }
    let func: unsafe extern "C" fn(*mut u8, *const PathElement) = unsafe { std::mem::transmute(inv) };
    let path = clone_path(p);
    for e in &path.els {
        let (kind, mut pts) = match *e {
            El::Move(x, y) => (0, [CGPoint { x, y }, CGPoint { x: 0.0, y: 0.0 }, CGPoint { x: 0.0, y: 0.0 }]),
            El::Line(x, y) => (1, [CGPoint { x, y }, CGPoint { x: 0.0, y: 0.0 }, CGPoint { x: 0.0, y: 0.0 }]),
            El::Quad(x1, y1, x, y) => (2, [CGPoint { x: x1, y: y1 }, CGPoint { x, y }, CGPoint { x: 0.0, y: 0.0 }]),
            El::Cubic(x1, y1, x2, y2, x, y) => (3, [CGPoint { x: x1, y: y1 }, CGPoint { x: x2, y: y2 }, CGPoint { x, y }]),
            El::Close => (4, [CGPoint { x: 0.0, y: 0.0 }; 3]),
        };
        let el = PathElement { kind, points: pts.as_mut_ptr() };
        unsafe { func(block, &el) };
    }
}
pub unsafe extern "C" fn CGPathGetTypeID() -> usize {
    id() as usize
}
pub unsafe extern "C" fn CGPathRetain(p: CFTypeRef) -> CFTypeRef {
    cf::retain(p)
}
pub unsafe extern "C" fn CGPathRelease(p: CFTypeRef) {
    cf::release(p);
}
pub unsafe extern "C" fn CGPathCreateCopyByTransformingPath(p: CFTypeRef, t: *const CGAffineTransform) -> CFTypeRef {
    from_path(transform_path(&clone_path(p), read_xform(t)))
}

pub fn lookup(n: &str) -> Option<u64> {
    Some(match n {
        "CGPathCreateMutable" => CGPathCreateMutable as u64,
        "CGPathCreateMutableCopy" => CGPathCreateMutableCopy as u64,
        "CGPathCreateCopy" => CGPathCreateCopy as u64,
        "CGPathCreateCopyByTransformingPath" => CGPathCreateCopyByTransformingPath as u64,
        "CGPathCreateWithRect" => CGPathCreateWithRect as u64,
        "CGPathCreateWithEllipseInRect" => CGPathCreateWithEllipseInRect as u64,
        "CGPathCreateWithRoundedRect" => CGPathCreateWithRoundedRect as u64,
        "CGPathMoveToPoint" => CGPathMoveToPoint as u64,
        "CGPathAddLineToPoint" => CGPathAddLineToPoint as u64,
        "CGPathAddQuadCurveToPoint" => CGPathAddQuadCurveToPoint as u64,
        "CGPathAddCurveToPoint" => CGPathAddCurveToPoint as u64,
        "CGPathAddRect" => CGPathAddRect as u64,
        "CGPathAddRects" => CGPathAddRects as u64,
        "CGPathAddEllipseInRect" => CGPathAddEllipseInRect as u64,
        "CGPathAddRoundedRect" => CGPathAddRoundedRect as u64,
        "CGPathAddArc" => CGPathAddArc as u64,
        "CGPathAddArcToPoint" => CGPathAddArcToPoint as u64,
        "CGPathCloseSubpath" => CGPathCloseSubpath as u64,
        "CGPathAddPath" => CGPathAddPath as u64,
        "CGPathGetBoundingBox" => CGPathGetBoundingBox as u64,
        "CGPathGetPathBoundingBox" => CGPathGetPathBoundingBox as u64,
        "CGPathContainsPoint" => CGPathContainsPoint as u64,
        "CGPathIsEmpty" => CGPathIsEmpty as u64,
        "CGPathIsRect" => CGPathIsRect as u64,
        "CGPathGetCurrentPoint" => CGPathGetCurrentPoint as u64,
        "CGPathApply" => CGPathApply as u64,
        "CGPathApplyWithBlock" => CGPathApplyWithBlock as u64,
        "CGPathGetTypeID" => CGPathGetTypeID as u64,
        "CGPathRetain" => CGPathRetain as u64,
        "CGPathRelease" => CGPathRelease as u64,
        _ => return None,
    })
}

#[allow(dead_code)]
fn _handle<T>(h: Handle<T>) -> *mut T {
    h.body
}
#[allow(dead_code)]
fn _id() -> CGAffineTransform {
    CG_AFFINE_IDENTITY
}
