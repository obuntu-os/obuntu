//! What apps draw with in their views: `NSColor`'s `set`, `NSBezierPath`, `NSAffineTransform`,
//! `NSGradient`, `NSShadow`, `NSImage` drawing and the `NSRect…` functions.

use crate::extra_classes::current_graphics_cg_context;
use crate::state::store;
use obuntu_abi_foundation::strings::NSRange;
use obuntu_abi_foundation::support::*;
use obuntu_bridge_cg::cg_path::{replay_path_into_context, CGPath, CGPathElement};
use obuntu_bridge_cg::raster::{FillRule, StrokeStyle, Subpath};
use obuntu_bridge_cg::types::Shadow;
use obuntu_bridge_cg::{CGAffineTransform, CGContext, CGImage, CGPoint, CGRect, CGSize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// The context being drawn in, if any.
pub(crate) fn context() -> Option<&'static mut CGContext> {
    unsafe { (current_graphics_cg_context() as *mut CGContext).as_mut() }
}
pub(crate) fn colour(o: Id) -> [f32; 4] {
    crate::color::rgba(o as usize).unwrap_or([0.0, 0.0, 0.0, 1.0])
}
/// Whether y counts down in the context being drawn in.
fn flipped() -> bool {
    let g = send(class("NSGraphicsContext"), "currentContext", &[]);
    !g.is_null() && asks(g, "isFlipped", &[])
}

/// Draws with `c` as the current context, for what goes through one, such as paths.
pub(crate) fn while_current(c: &mut CGContext, flipped: bool, f: impl FnOnce(&mut CGContext)) {
    let g = class("NSGraphicsContext");
    let before = send(g, "currentContext", &[]);
    let own = send(g, "graphicsContextWithCGContext:flipped:", &[c as *mut CGContext as usize, flipped as usize]);
    send(g, "setCurrentContext:", &[own as usize]);
    f(c);
    send(g, "setCurrentContext:", &[before as usize]);
}

// ---------------------------------------------------------------- NSColor

/// Fills with a colour from now on, or with the picture it is made of.
fn use_colour(c: &mut CGContext, this: Id) {
    c.gstate.fill_color = colour(this);
    c.gstate.fill_pattern = None;
    let image = crate::colors_fonts::pattern_of(this);
    if !image.is_null() {
        if let Some((size, pixels, width, height)) = crate::dragging::pixels_of(image) {
            obuntu_bridge_cg::patterns::fill_with_image(c, &obuntu_bridge_cg::CGImage { width, height, rgba: pixels }, size);
        }
    }
}
extern "C-unwind" fn color_set(this: Id, _: Sel) {
    if let Some(c) = context() {
        use_colour(c, this);
        c.gstate.stroke_color = colour(this);
    }
}
extern "C-unwind" fn color_set_fill(this: Id, _: Sel) {
    if let Some(c) = context() {
        use_colour(c, this);
    }
}
extern "C-unwind" fn color_set_stroke(this: Id, _: Sel) {
    if let Some(c) = context() {
        c.gstate.stroke_color = colour(this);
    }
}
extern "C-unwind" fn color_swatch(this: Id, _: Sel, r: CGRect) {
    if let Some(c) = context() {
        c.save_gstate();
        use_colour(c, this);
        c.fill_rect(r);
        c.restore_gstate();
    }
}

// ---------------------------------------------------------------- NSAffineTransform

/// The points of a matrix's own space, taken to the outer one: `m` first, then what was there.
fn matrix(o: Id) -> CGAffineTransform {
    with::<CGAffineTransform, _>(o, |m| *m)
}
fn turn(this: Id, by: CGAffineTransform) {
    with::<CGAffineTransform, _>(this, |m| *m = by.concat(*m));
}
extern "C-unwind" fn at_make(class: Id, _: Sel) -> Id {
    make(class, CGAffineTransform::IDENTITY)
}
extern "C-unwind" fn at_init_with(this: Id, _: Sel, other: Id) -> Id {
    let m = matrix(other);
    with::<CGAffineTransform, _>(this, |t| *t = m);
    this
}
extern "C-unwind" fn at_move(this: Id, _: Sel, x: f64, y: f64) {
    turn(this, CGAffineTransform::translation(x, y));
}
extern "C-unwind" fn at_scale(this: Id, _: Sel, s: f64) {
    turn(this, CGAffineTransform::scale(s, s));
}
extern "C-unwind" fn at_scale_xy(this: Id, _: Sel, x: f64, y: f64) {
    turn(this, CGAffineTransform::scale(x, y));
}
extern "C-unwind" fn at_radians(this: Id, _: Sel, a: f64) {
    turn(this, CGAffineTransform::rotation(a));
}
extern "C-unwind" fn at_degrees(this: Id, _: Sel, a: f64) {
    turn(this, CGAffineTransform::rotation(a.to_radians()));
}
extern "C-unwind" fn at_invert(this: Id, _: Sel) {
    with::<CGAffineTransform, _>(this, |m| *m = m.invert());
}
extern "C-unwind" fn at_append(this: Id, _: Sel, other: Id) {
    let o = matrix(other);
    with::<CGAffineTransform, _>(this, |m| *m = m.concat(o));
}
extern "C-unwind" fn at_prepend(this: Id, _: Sel, other: Id) {
    turn(this, matrix(other));
}
extern "C-unwind" fn at_point(this: Id, _: Sel, p: CGPoint) -> CGPoint {
    matrix(this).apply_point(p)
}
extern "C-unwind" fn at_size(this: Id, _: Sel, s: CGSize) -> CGSize {
    let m = matrix(this);
    CGSize { width: s.width * m.a + s.height * m.c, height: s.width * m.b + s.height * m.d }
}
extern "C-unwind" fn at_path(this: Id, _: Sel, p: Id) -> Id {
    let (new, m) = (copy_of(p), matrix(this));
    path(new, |p| p.path = p.path.transformed(&m));
    new
}
extern "C-unwind" fn at_struct(this: Id, _: Sel) -> CGAffineTransform {
    matrix(this)
}
extern "C-unwind" fn at_set_struct(this: Id, _: Sel, m: CGAffineTransform) {
    with::<CGAffineTransform, _>(this, |t| *t = m);
}
extern "C-unwind" fn at_concat(this: Id, _: Sel) {
    if let Some(c) = context() {
        c.concat_ctm(matrix(this));
    }
}
extern "C-unwind" fn at_set(this: Id, _: Sel) {
    if let Some(c) = context() {
        c.gstate.ctm = matrix(this);
    }
}
extern "C-unwind" fn at_equal(this: Id, _: Sel, other: Id) -> bool {
    this == other || is_a(other, "NSAffineTransform") && matrix(this) == matrix(other)
}
extern "C-unwind" fn at_copy(this: Id, _: Sel, _zone: usize) -> Id {
    objc_retain(make(class("NSAffineTransform"), matrix(this)))
}

// ---------------------------------------------------------------- NSBezierPath

#[derive(Clone)]
struct Path {
    path: CGPath,
    width: f64,
    cap: i32,
    join: i32,
    miter: f64,
    flatness: f64,
    even_odd: bool,
    dash: Option<(Vec<f64>, f64)>,
}
/// What new paths begin with, which class methods change.
static DEFAULTS: Mutex<(f64, i32, i32, f64, f64, bool)> = Mutex::new((1.0, 0, 0, 10.0, 0.6, false));
impl Default for Path {
    fn default() -> Path {
        let (width, cap, join, miter, flatness, even_odd) = *DEFAULTS.lock().unwrap();
        Path { path: CGPath::new(), width, cap, join, miter, flatness, even_odd, dash: None }
    }
}
impl Path {
    fn rule(&self) -> FillRule {
        if self.even_odd { FillRule::EvenOdd } else { FillRule::NonZero }
    }
    fn polygons(&self) -> Vec<Subpath> {
        self.path.flatten(24).into_iter().map(|(p, closed)| Subpath { points: p.into_iter().map(|p| (p.x, p.y)).collect(), closed }).collect()
    }
}
fn path<R>(o: Id, f: impl FnOnce(&mut Path) -> R) -> R {
    with::<Path, _>(o, f)
}
fn copy_of(o: Id) -> Id {
    let p = path(o, |p| p.clone());
    make(class("NSBezierPath"), p)
}
fn new_path(class: Id, f: impl FnOnce(&mut CGPath)) -> Id {
    let mut p = Path::default();
    f(&mut p.path);
    make(class, p)
}

/// An arc from one angle to another (radians), joined to where the path is by a line.
fn arc(p: &mut CGPath, c: CGPoint, r: f64, from: f64, to: f64) {
    let at = |a: f64| CGPoint { x: c.x + r * a.cos(), y: c.y + r * a.sin() };
    let start = at(from);
    if p.is_empty() || matches!(p.elements.last(), Some(CGPathElement::CloseSubpath)) { p.move_to(None, start.x, start.y) } else { p.add_line_to(None, start.x, start.y) }
    let parts = ((to - from).abs() / std::f64::consts::FRAC_PI_2).ceil().max(1.0);
    let step = (to - from) / parts;
    let reach = 4.0 / 3.0 * (step / 4.0).tan() * r;
    for i in 0..parts as usize {
        let (a, b) = (from + step * i as f64, from + step * (i + 1) as f64);
        let (p0, p1) = (at(a), at(b));
        p.add_curve_to(None, p0.x - reach * a.sin(), p0.y + reach * a.cos(), p1.x + reach * b.sin(), p1.y - reach * b.cos(), p1.x, p1.y);
    }
}
fn rounded(p: &mut CGPath, r: CGRect, rx: f64, ry: f64) {
    let (x, y, w, h) = (r.origin.x, r.origin.y, r.size.width, r.size.height);
    let (rx, ry) = (rx.clamp(0.0, w.abs() * 0.5), ry.clamp(0.0, h.abs() * 0.5));
    if rx <= 0.0 || ry <= 0.0 {
        return p.add_rect(None, r);
    }
    // How far a curve's handles reach to make a quarter of an ellipse.
    const K: f64 = 0.552_284_749_8;
    let (kx, ky) = (rx * (1.0 - K), ry * (1.0 - K));
    p.move_to(None, x + rx, y);
    p.add_line_to(None, x + w - rx, y);
    p.add_curve_to(None, x + w - kx, y, x + w, y + ky, x + w, y + ry);
    p.add_line_to(None, x + w, y + h - ry);
    p.add_curve_to(None, x + w, y + h - ky, x + w - kx, y + h, x + w - rx, y + h);
    p.add_line_to(None, x + rx, y + h);
    p.add_curve_to(None, x + kx, y + h, x, y + h - ky, x, y + h - ry);
    p.add_line_to(None, x, y + ry);
    p.add_curve_to(None, x, y + ky, x + kx, y, x + rx, y);
    p.close_subpath();
}

extern "C-unwind" fn bp_new(class: Id, _: Sel) -> Id {
    make(class, Path::default())
}
extern "C-unwind" fn bp_rect(class: Id, _: Sel, r: CGRect) -> Id {
    new_path(class, |p| p.add_rect(None, r))
}
extern "C-unwind" fn bp_oval(class: Id, _: Sel, r: CGRect) -> Id {
    new_path(class, |p| p.add_ellipse_in_rect(None, r))
}
extern "C-unwind" fn bp_rounded(class: Id, _: Sel, r: CGRect, rx: f64, ry: f64) -> Id {
    new_path(class, |p| rounded(p, r, rx, ry))
}
extern "C-unwind" fn bp_from_cg(class: Id, _: Sel, from: *const CGPath) -> Id {
    new_path(class, |p| p.elements = unsafe { from.as_ref() }.map(|f| f.elements.clone()).unwrap_or_default())
}
extern "C-unwind" fn bp_move(this: Id, _: Sel, p: CGPoint) {
    path(this, |b| b.path.move_to(None, p.x, p.y));
}
extern "C-unwind" fn bp_line(this: Id, _: Sel, p: CGPoint) {
    path(this, |b| b.path.add_line_to(None, p.x, p.y));
}
extern "C-unwind" fn bp_curve(this: Id, _: Sel, end: CGPoint, c1: CGPoint, c2: CGPoint) {
    path(this, |b| b.path.add_curve_to(None, c1.x, c1.y, c2.x, c2.y, end.x, end.y));
}
extern "C-unwind" fn bp_quad(this: Id, _: Sel, end: CGPoint, c: CGPoint) {
    path(this, |b| b.path.add_quad_curve_to(None, c.x, c.y, end.x, end.y));
}
extern "C-unwind" fn bp_relative_move(this: Id, _: Sel, d: CGPoint) {
    path(this, |b| {
        let p = b.path.current_point();
        b.path.move_to(None, p.x + d.x, p.y + d.y);
    });
}
extern "C-unwind" fn bp_relative_line(this: Id, _: Sel, d: CGPoint) {
    path(this, |b| {
        let p = b.path.current_point();
        b.path.add_line_to(None, p.x + d.x, p.y + d.y);
    });
}
extern "C-unwind" fn bp_relative_curve(this: Id, _: Sel, end: CGPoint, c1: CGPoint, c2: CGPoint) {
    path(this, |b| {
        let p = b.path.current_point();
        b.path.add_curve_to(None, p.x + c1.x, p.y + c1.y, p.x + c2.x, p.y + c2.y, p.x + end.x, p.y + end.y);
    });
}
extern "C-unwind" fn bp_close(this: Id, _: Sel) {
    path(this, |b| b.path.close_subpath());
}
extern "C-unwind" fn bp_clear(this: Id, _: Sel) {
    path(this, |b| b.path = CGPath::new());
}
extern "C-unwind" fn bp_add_rect(this: Id, _: Sel, r: CGRect) {
    path(this, |b| b.path.add_rect(None, r));
}
extern "C-unwind" fn bp_add_oval(this: Id, _: Sel, r: CGRect) {
    path(this, |b| b.path.add_ellipse_in_rect(None, r));
}
extern "C-unwind" fn bp_add_rounded(this: Id, _: Sel, r: CGRect, rx: f64, ry: f64) {
    path(this, |b| rounded(&mut b.path, r, rx, ry));
}
extern "C-unwind" fn bp_add_points(this: Id, _: Sel, points: *const CGPoint, n: isize) {
    let points = if points.is_null() || n <= 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(points, n as usize) } };
    path(this, |b| {
        for p in points {
            if b.path.is_empty() { b.path.move_to(None, p.x, p.y) } else { b.path.add_line_to(None, p.x, p.y) }
        }
    });
}
/// Degrees, going up from `from` to `to`, or down when clockwise.
extern "C-unwind" fn bp_arc_way(this: Id, _: Sel, c: CGPoint, r: f64, from: f64, to: f64, clockwise: bool) {
    let whole = |a: f64| if a.abs() >= 360.0 { a } else { a.rem_euclid(360.0) };
    let sweep = if from == to { 0.0 } else if clockwise { -whole(from - to).abs() } else { whole(to - from).abs() };
    let sweep = if sweep == 0.0 && from != to { 360.0 } else { sweep.clamp(-360.0, 360.0) };
    path(this, |b| arc(&mut b.path, c, r, from.to_radians(), (from + sweep).to_radians()));
}
extern "C-unwind" fn bp_arc(this: Id, s: Sel, c: CGPoint, r: f64, from: f64, to: f64) {
    bp_arc_way(this, s, c, r, from, to, false);
}
/// Rounds the corner at `p1` on the way to `p2`.
extern "C-unwind" fn bp_arc_to(this: Id, _: Sel, p1: CGPoint, p2: CGPoint, r: f64) {
    path(this, |b| {
        let p0 = b.path.current_point();
        let unit = |a: CGPoint, b: CGPoint| {
            let l = (b.x - a.x).hypot(b.y - a.y).max(1e-9);
            ((b.x - a.x) / l, (b.y - a.y) / l)
        };
        let (u, v) = (unit(p1, p0), unit(p1, p2));
        let half = (u.0 * v.0 + u.1 * v.1).clamp(-1.0, 1.0).acos() * 0.5;
        if half.sin().abs() < 1e-6 || half.cos().abs() < 1e-6 {
            return b.path.add_line_to(None, p1.x, p1.y);
        }
        let (along, out) = (r / half.tan(), r / half.sin());
        let mid = unit(CGPoint::default(), CGPoint { x: u.0 + v.0, y: u.1 + v.1 });
        let c = CGPoint { x: p1.x + mid.0 * out, y: p1.y + mid.1 * out };
        let angle = |d: (f64, f64)| (p1.y + d.1 * along - c.y).atan2(p1.x + d.0 * along - c.x);
        let (from, to) = (angle(u), angle(v));
        let mut sweep = (to - from).rem_euclid(std::f64::consts::TAU);
        if sweep > std::f64::consts::PI {
            sweep -= std::f64::consts::TAU;
        }
        arc(&mut b.path, c, r, from, from + sweep);
    });
}
extern "C-unwind" fn bp_append(this: Id, _: Sel, other: Id) {
    let more = path(other, |p| p.path.elements.clone());
    path(this, |b| b.path.elements.extend(more));
}
extern "C-unwind" fn bp_transform(this: Id, _: Sel, t: Id) {
    let m = matrix(t);
    path(this, |b| b.path = b.path.transformed(&m));
}
extern "C-unwind" fn bp_is_empty(this: Id, _: Sel) -> bool {
    path(this, |b| b.path.is_empty())
}
extern "C-unwind" fn bp_count(this: Id, _: Sel) -> usize {
    path(this, |b| b.path.elements.len())
}
extern "C-unwind" fn bp_current(this: Id, _: Sel) -> CGPoint {
    path(this, |b| b.path.current_point())
}
extern "C-unwind" fn bp_control_bounds(this: Id, _: Sel) -> CGRect {
    path(this, |b| b.path.bounding_box())
}
extern "C-unwind" fn bp_bounds(this: Id, _: Sel) -> CGRect {
    let all: Vec<_> = path(this, |b| b.polygons()).into_iter().flat_map(|s| s.points).collect();
    if all.is_empty() {
        return CGRect::default();
    }
    let low = all.iter().fold((f64::INFINITY, f64::INFINITY), |a, p| (a.0.min(p.0), a.1.min(p.1)));
    let high = all.iter().fold((f64::NEG_INFINITY, f64::NEG_INFINITY), |a, p| (a.0.max(p.0), a.1.max(p.1)));
    CGRect::new(low.0, low.1, high.0 - low.0, high.1 - low.1)
}
extern "C-unwind" fn bp_contains(this: Id, _: Sel, p: CGPoint) -> bool {
    let (polygons, even_odd) = path(this, |b| (b.polygons(), b.even_odd));
    let mut winding = 0;
    for s in &polygons {
        let n = s.points.len();
        for i in 0..n {
            let (a, b) = (s.points[i], s.points[(i + 1) % n]);
            if (a.1 <= p.y) != (b.1 <= p.y) && a.0 + (p.y - a.1) / (b.1 - a.1) * (b.0 - a.0) > p.x {
                winding += if b.1 > a.1 { 1 } else { -1 };
            }
        }
    }
    if even_odd { winding & 1 != 0 } else { winding != 0 }
}
const CLOSE: usize = 3;
/// `NSBezierPathElement` and the element's points.
fn element(e: &CGPathElement) -> (usize, Vec<CGPoint>) {
    match *e {
        CGPathElement::MoveTo(p) => (0, vec![p]),
        CGPathElement::LineTo(p) => (1, vec![p]),
        CGPathElement::CurveTo { cp1, cp2, end } => (2, vec![cp1, cp2, end]),
        CGPathElement::QuadCurveTo { cp, end } => (4, vec![cp, end]),
        CGPathElement::CloseSubpath => (CLOSE, vec![]),
    }
}
extern "C-unwind" fn bp_element_points(this: Id, _: Sel, i: isize, points: *mut CGPoint) -> usize {
    let (kind, own) = path(this, |b| b.path.elements.get(i as usize).map(element)).unwrap_or((CLOSE, vec![]));
    if !points.is_null() {
        unsafe { std::ptr::copy_nonoverlapping(own.as_ptr(), points, own.len()) };
    }
    kind
}
extern "C-unwind" fn bp_element(this: Id, s: Sel, i: isize) -> usize {
    bp_element_points(this, s, i, std::ptr::null_mut())
}
extern "C-unwind" fn bp_set_points(this: Id, _: Sel, new: *const CGPoint, i: isize) {
    let at = |k: usize| unsafe { *new.add(k) };
    path(this, |b| match b.path.elements.get_mut(i as usize) {
        Some(CGPathElement::MoveTo(p) | CGPathElement::LineTo(p)) => *p = at(0),
        Some(CGPathElement::CurveTo { cp1, cp2, end }) => (*cp1, *cp2, *end) = (at(0), at(1), at(2)),
        Some(CGPathElement::QuadCurveTo { cp, end }) => (*cp, *end) = (at(0), at(1)),
        _ => (),
    });
}
fn from_polygons(this: Id, polygons: Vec<Subpath>, reversed: bool) -> Id {
    let new = copy_of(this);
    path(new, |p| {
        p.path = CGPath::new();
        for mut s in polygons {
            if reversed {
                s.points.reverse();
            }
            for (i, (x, y)) in s.points.into_iter().enumerate() {
                if i == 0 { p.path.move_to(None, x, y) } else { p.path.add_line_to(None, x, y) }
            }
            if s.closed {
                p.path.close_subpath();
            }
        }
    });
    new
}
extern "C-unwind" fn bp_flat(this: Id, _: Sel) -> Id {
    from_polygons(this, path(this, |b| b.polygons()), false)
}
extern "C-unwind" fn bp_reversed(this: Id, _: Sel) -> Id {
    from_polygons(this, path(this, |b| b.polygons()), true)
}
extern "C-unwind" fn bp_to_cg(this: Id, _: Sel) -> *mut CGPath {
    /// Lets a path go with the object that keeps it.
    #[derive(Default)]
    struct Kept(usize);
    impl Drop for Kept {
        fn drop(&mut self) {
            obuntu_bridge_cg::cg_path::cg_path_release(self.0 as Id);
        }
    }
    let p = Box::into_raw(Box::new(path(this, |b| b.path.clone())));
    make(define::<Kept>("_ObuntuKeptPath", "NSObject"), Kept(p as usize));
    p
}
extern "C-unwind" fn bp_copy(this: Id, _: Sel, _zone: usize) -> Id {
    objc_retain(copy_of(this))
}

/// Lays the path on the context, with its own line style, and does `f`.
fn drawing(p: &Path, f: impl FnOnce(&mut CGContext)) {
    let Some(c) = context() else { return };
    c.save_gstate();
    let g = &mut c.gstate;
    (g.line_width, g.line_cap, g.line_join, g.miter_limit) = (p.width, p.cap, p.join, p.miter);
    g.dash = p.dash.clone().map(Arc::new);
    c.begin_path();
    replay_path_into_context(c, &p.path);
    f(c);
    c.restore_gstate();
}
extern "C-unwind" fn bp_fill(this: Id, _: Sel) {
    let p = path(this, |p| p.clone());
    drawing(&p, |c| c.fill_path_with_rule(p.rule()));
}
extern "C-unwind" fn bp_stroke(this: Id, _: Sel) {
    drawing(&path(this, |p| p.clone()), CGContext::stroke_path);
}
extern "C-unwind" fn bp_add_clip(this: Id, _: Sel) {
    let p = path(this, |p| p.clone());
    if let Some(c) = context() {
        c.begin_path();
        replay_path_into_context(c, &p.path);
        c.clip_current_path(p.rule());
    }
}
extern "C-unwind" fn bp_set_clip(this: Id, s: Sel) {
    if let Some(c) = context() {
        c.reset_clip();
    }
    bp_add_clip(this, s);
}
extern "C-unwind" fn bp_fill_rect(_: Id, _: Sel, r: CGRect) {
    if let Some(c) = context() {
        c.fill_rect(r);
    }
}
extern "C-unwind" fn bp_stroke_rect(class: Id, s: Sel, r: CGRect) {
    bp_stroke(bp_rect(class, s, r), s);
}
extern "C-unwind" fn bp_clip_rect(_: Id, _: Sel, r: CGRect) {
    if let Some(c) = context() {
        c.clip_to_rect(r);
    }
}
extern "C-unwind" fn bp_stroke_line(class: Id, s: Sel, a: CGPoint, b: CGPoint) {
    let p = new_path(class, |p| {
        p.move_to(None, a.x, a.y);
        p.add_line_to(None, b.x, b.y);
    });
    bp_stroke(p, s);
}

/// For controls drawn here.
pub(crate) fn add_rounded(p: Id, r: CGRect, radius: f64) {
    path(p, |b| rounded(&mut b.path, r, radius, radius));
}
pub(crate) fn add_line(p: Id, points: &[CGPoint]) {
    bp_add_points(p, std::ptr::null(), points.as_ptr(), points.len() as isize);
}
/// Strokes with round ends.
pub(crate) fn stroke(p: Id, width: f64) {
    path(p, |b| (b.width, b.cap, b.join) = (width, 1, 1));
    bp_stroke(p, std::ptr::null());
}

macro_rules! line_style {
    ($($get:ident $set:ident $class_get:ident $class_set:ident $field:ident $at:tt $ty:ty;)*) => { $(
        extern "C-unwind" fn $get(this: Id, _: Sel) -> $ty {
            path(this, |p| p.$field as $ty)
        }
        extern "C-unwind" fn $set(this: Id, _: Sel, v: $ty) {
            path(this, |p| p.$field = v as _);
        }
        extern "C-unwind" fn $class_get(_: Id, _: Sel) -> $ty {
            DEFAULTS.lock().unwrap().$at as $ty
        }
        extern "C-unwind" fn $class_set(_: Id, _: Sel, v: $ty) {
            DEFAULTS.lock().unwrap().$at = v as _;
        }
    )* };
}
line_style! {
    bp_width bp_set_width bp_default_width bp_set_default_width width 0 f64;
    bp_cap bp_set_cap bp_default_cap bp_set_default_cap cap 1 usize;
    bp_join bp_set_join bp_default_join bp_set_default_join join 2 usize;
    bp_miter bp_set_miter bp_default_miter bp_set_default_miter miter 3 f64;
    bp_flatness bp_set_flatness bp_default_flatness bp_set_default_flatness flatness 4 f64;
}
extern "C-unwind" fn bp_winding(this: Id, _: Sel) -> usize {
    path(this, |p| p.even_odd as usize)
}
extern "C-unwind" fn bp_set_winding(this: Id, _: Sel, rule: usize) {
    path(this, |p| p.even_odd = rule == 1);
}
extern "C-unwind" fn bp_default_winding(_: Id, _: Sel) -> usize {
    DEFAULTS.lock().unwrap().5 as usize
}
extern "C-unwind" fn bp_set_default_winding(_: Id, _: Sel, rule: usize) {
    DEFAULTS.lock().unwrap().5 = rule == 1;
}
extern "C-unwind" fn bp_set_dash(this: Id, _: Sel, lengths: *const f64, n: isize, phase: f64) {
    let l = if lengths.is_null() || n <= 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(lengths, n as usize) }.to_vec() };
    path(this, |p| p.dash = (l.iter().sum::<f64>() > 0.0).then_some((l, phase)));
}
extern "C-unwind" fn bp_get_dash(this: Id, _: Sel, lengths: *mut f64, n: *mut isize, phase: *mut f64) {
    let (l, at) = path(this, |p| p.dash.clone()).unwrap_or_default();
    unsafe {
        if !lengths.is_null() {
            std::ptr::copy_nonoverlapping(l.as_ptr(), lengths, l.len());
        }
        if !n.is_null() {
            *n = l.len() as isize;
        }
        if !phase.is_null() {
            *phase = at;
        }
    }
}
/// The outline of the path's line, as a path to fill.
pub fn stroked(polygons: &[Subpath], width: f64, cap: i32, join: i32, miter_limit: f64) -> Vec<Subpath> {
    obuntu_bridge_cg::raster::stroke_outline(polygons, StrokeStyle { width, cap, join, miter_limit })
}

// ---------------------------------------------------------------- NSGradient

#[derive(Default)]
struct Gradient(Vec<([f32; 4], f64)>);
fn stops(o: Id) -> Vec<([f32; 4], f64)> {
    with::<Gradient, _>(o, |g| g.0.clone())
}
fn set_stops(this: Id, colors: &[Id], at: Option<&[f64]>) -> Id {
    let last = colors.len().saturating_sub(1).max(1) as f64;
    let mut all: Vec<_> = colors.iter().enumerate().map(|(i, &c)| (colour(c), at.map_or(i as f64 / last, |a| a[i]))).collect();
    all.sort_by(|a, b| a.1.total_cmp(&b.1));
    with::<Gradient, _>(this, |g| g.0 = all);
    this
}
extern "C-unwind" fn gr_init_two(this: Id, _: Sel, a: Id, b: Id) -> Id {
    set_stops(this, &[a, b], None)
}
extern "C-unwind" fn gr_init_all(this: Id, _: Sel, colors: Id) -> Id {
    set_stops(this, &obuntu_abi_foundation::collections::nsarray_to_vec(colors).unwrap_or_default(), None)
}
extern "C-unwind" fn gr_init_at(this: Id, _: Sel, colors: Id, at: *const f64, _space: Id) -> Id {
    let colors = obuntu_abi_foundation::collections::nsarray_to_vec(colors).unwrap_or_default();
    let at = (!at.is_null()).then(|| unsafe { std::slice::from_raw_parts(at, colors.len()) });
    set_stops(this, &colors, at)
}
extern "C-unwind" fn gr_line(this: Id, _: Sel, a: CGPoint, b: CGPoint, options: usize) {
    if let Some(c) = context() {
        c.draw_linear_stops(a, b, &stops(this), options as u32);
    }
}
extern "C-unwind" fn gr_circles(this: Id, _: Sel, a: CGPoint, ra: f64, b: CGPoint, rb: f64, options: usize) {
    if let Some(c) = context() {
        c.draw_radial_stops((a, ra), (b, rb), &stops(this), options as u32);
    }
}
/// Across the whole box at an angle, corner to corner.
fn across(this: Id, c: &mut CGContext, r: CGRect, degrees: f64) {
    let (dx, dy) = (degrees.to_radians().cos(), degrees.to_radians().sin());
    let half = (r.size.width * dx.abs() + r.size.height * dy.abs()) * 0.5;
    let mid = CGPoint { x: r.origin.x + r.size.width * 0.5, y: r.origin.y + r.size.height * 0.5 };
    let at = |k: f64| CGPoint { x: mid.x + dx * k, y: mid.y + dy * k };
    c.draw_linear_stops(at(-half), at(half), &stops(this), 3);
}
/// From a point given as -1…1 across the box, out to its furthest corner.
fn outwards(this: Id, c: &mut CGContext, r: CGRect, from: CGPoint) {
    let (hw, hh) = (r.size.width * 0.5, r.size.height * 0.5);
    let mid = CGPoint { x: r.origin.x + hw, y: r.origin.y + hh };
    let start = CGPoint { x: mid.x + from.x * hw, y: mid.y + from.y * hh };
    c.draw_radial_stops((start, 0.0), (mid, hw.hypot(hh)), &stops(this), 3);
}
fn clipped(clip: impl FnOnce(&mut CGContext), draw: impl FnOnce(&mut CGContext)) {
    if let Some(c) = context() {
        c.save_gstate();
        clip(c);
        draw(c);
        c.restore_gstate();
    }
}
fn path_clip(p: Id) -> impl FnOnce(&mut CGContext) {
    let p = path(p, |p| p.clone());
    move |c| {
        c.begin_path();
        replay_path_into_context(c, &p.path);
        c.clip_current_path(p.rule());
    }
}
extern "C-unwind" fn gr_in_rect(this: Id, _: Sel, r: CGRect, angle: f64) {
    clipped(|c| c.clip_to_rect(r), |c| across(this, c, r, angle));
}
extern "C-unwind" fn gr_in_path(this: Id, s: Sel, p: Id, angle: f64) {
    let r = bp_bounds(p, s);
    clipped(path_clip(p), |c| across(this, c, r, angle));
}
extern "C-unwind" fn gr_out_rect(this: Id, _: Sel, r: CGRect, from: CGPoint) {
    clipped(|c| c.clip_to_rect(r), |c| outwards(this, c, r, from));
}
extern "C-unwind" fn gr_out_path(this: Id, s: Sel, p: Id, from: CGPoint) {
    let r = bp_bounds(p, s);
    clipped(path_clip(p), |c| outwards(this, c, r, from));
}
extern "C-unwind" fn gr_count(this: Id, _: Sel) -> isize {
    stops(this).len() as isize
}
extern "C-unwind" fn gr_get(this: Id, _: Sel, color: *mut Id, at: *mut f64, i: isize) {
    let Some(&(c, l)) = stops(this).get(i as usize) else { return };
    unsafe {
        if !color.is_null() {
            *color = crate::views::make_color(c[0], c[1], c[2], c[3]);
        }
        if !at.is_null() {
            *at = l;
        }
    }
}
extern "C-unwind" fn gr_color_at(this: Id, _: Sel, at: f64) -> Id {
    let s = stops(this);
    let c = if s.is_empty() { [0.0; 4] } else { obuntu_bridge_cg::context::gradient_color_at(&s, at) };
    crate::views::make_color(c[0], c[1], c[2], c[3])
}

// ---------------------------------------------------------------- NSGraphicsContext

fn own_context(g: Id) -> Option<&'static mut CGContext> {
    unsafe { (send(g, "CGContext", &[]) as *mut CGContext).as_mut() }
}
extern "C-unwind" fn gc_save(this: Id, _: Sel) {
    if let Some(c) = own_context(this) {
        c.save_gstate();
    }
}
extern "C-unwind" fn gc_restore(this: Id, _: Sel) {
    if let Some(c) = own_context(this) {
        c.restore_gstate();
    }
}
extern "C-unwind" fn gc_operation(this: Id, _: Sel) -> usize {
    own_context(this).map_or(SOURCE_OVER, |c| (0..=28).find(|&o| blend_mode(o) == c.gstate.blend_mode).unwrap_or(SOURCE_OVER))
}
extern "C-unwind" fn gc_set_operation(this: Id, _: Sel, operation: usize) {
    if let Some(c) = own_context(this) {
        c.gstate.blend_mode = blend_mode(operation);
    }
}
extern "C-unwind" fn gc_antialias(this: Id, _: Sel) -> bool {
    own_context(this).is_none_or(|c| c.gstate.should_antialias)
}
extern "C-unwind" fn gc_set_antialias(this: Id, _: Sel, on: bool) {
    if let Some(c) = own_context(this) {
        c.gstate.should_antialias = on;
    }
}
extern "C-unwind" fn gc_interpolation(this: Id, _: Sel) -> usize {
    own_context(this).map_or(0, |c| c.gstate.interpolation_quality as usize)
}
extern "C-unwind" fn gc_set_interpolation(this: Id, _: Sel, quality: usize) {
    if let Some(c) = own_context(this) {
        c.gstate.interpolation_quality = quality as i32;
    }
}

// ---------------------------------------------------------------- NSShadow

#[derive(Default, Clone)]
struct ShadowState {
    offset: CGSize,
    blur: f64,
    color: Option<Held>,
}
fn shadow<R>(o: Id, f: impl FnOnce(&mut ShadowState) -> R) -> R {
    with::<ShadowState, _>(o, f)
}
/// The shadow an `NSShadow` stands for: a third of black unless it has a colour.
pub(crate) fn shadow_of(o: Id) -> Option<Shadow> {
    let s = shadow(o, |s| s.clone());
    let color = match &s.color {
        Some(c) if c.get().is_null() => return None,
        Some(c) => colour(c.get()),
        None => [0.0, 0.0, 0.0, 1.0 / 3.0],
    };
    Some(Shadow { offset: (s.offset.width, -s.offset.height), blur: s.blur, color })
}
extern "C-unwind" fn sh_offset(this: Id, _: Sel) -> CGSize {
    shadow(this, |s| s.offset)
}
extern "C-unwind" fn sh_set_offset(this: Id, _: Sel, v: CGSize) {
    shadow(this, |s| s.offset = v);
}
extern "C-unwind" fn sh_blur(this: Id, _: Sel) -> f64 {
    shadow(this, |s| s.blur)
}
extern "C-unwind" fn sh_set_blur(this: Id, _: Sel, v: f64) {
    shadow(this, |s| s.blur = v.max(0.0));
}
extern "C-unwind" fn sh_color(this: Id, _: Sel) -> Id {
    match shadow(this, |s| s.color.clone()) {
        Some(c) => c.get(),
        None => crate::views::make_color(0.0, 0.0, 0.0, 1.0 / 3.0),
    }
}
extern "C-unwind" fn sh_set_color(this: Id, _: Sel, c: Id) {
    let c = Held::new(c);
    let _old = shadow(this, |s| s.color.replace(c));
}
extern "C-unwind" fn sh_set(this: Id, _: Sel) {
    if let Some(c) = context() {
        c.gstate.shadow = shadow_of(this);
    }
}
extern "C-unwind" fn sh_copy(this: Id, _: Sel, _zone: usize) -> Id {
    let s = shadow(this, |s| s.clone());
    objc_retain(make(class("NSShadow"), s))
}

// ---------------------------------------------------------------- NSImage

const SOURCE_OVER: usize = 2;
/// `NSCompositingOperation` as a `CGBlendMode`.
fn blend_mode(operation: usize) -> i32 {
    match operation {
        0 => 16,
        1 => 17,
        2 => 0,
        3 => 18,
        4 => 19,
        5 => 20,
        6 => 21,
        7 => 22,
        8 => 23,
        9 => 24,
        10 => 25,
        11 => 26,
        // 12 was "highlight", which has long been drawn like source over.
        13 => 27,
        14..=28 => operation as i32 - 13,
        _ => 0,
    }
}
/// Draws `img` (whose point box is `whole`) from sub-rect `from` (y up; all when empty) into `to`.
fn draw_cg_image(
    img: &CGImage,
    whole: CGRect,
    to: CGRect,
    from: CGRect,
    operation: usize,
    opacity: f64,
    respect_flipped: bool,
) -> bool {
    let Some(c) = context() else { return false };
    if img.width == 0 || img.height == 0 || to.size.width <= 0.0 || to.size.height <= 0.0 {
        return false;
    }
    let part;
    let img = if from.size.width <= 0.0 || from.size.height <= 0.0 {
        img
    } else {
        let (sx, sy) = (img.width as f64 / whole.size.width.max(1.0), img.height as f64 / whole.size.height.max(1.0));
        let clamp = |v: f64, most: u32| (v.round().max(0.0) as u32).min(most);
        let (x0, x1) = (clamp(from.origin.x * sx, img.width), clamp((from.origin.x + from.size.width) * sx, img.width));
        let head = whole.size.height - from.origin.y - from.size.height;
        let (y0, y1) = (clamp(head * sy, img.height), clamp((head + from.size.height) * sy, img.height));
        let rows = (y0..y1).flat_map(|y| {
            let row = y as usize * img.width as usize * 4;
            img.rgba[row + x0 as usize * 4..row + x1 as usize * 4].iter().copied()
        });
        part = CGImage { width: x1.saturating_sub(x0), height: y1.saturating_sub(y0), rgba: rows.collect() };
        &part
    };
    c.save_gstate();
    c.gstate.alpha *= opacity.clamp(0.0, 1.0) as f32;
    c.gstate.blend_mode = blend_mode(operation);
    // An image is upright where y counts up; where it counts down only when asked for.
    if respect_flipped && flipped() { c.draw_image(to, img) } else { c.draw_image_from_foot(to, img) }
    c.restore_gstate();
    true
}
/// Draws the part of an image in `from` (its own points, y up; all when empty) over `to`.
pub(crate) fn draw_image(image: Id, to: CGRect, from: CGRect, operation: usize, opacity: f64, respect_flipped: bool) {
    let mut whole = CGRect::default();
    let bitmap = objc_image(image, &mut whole);
    let Some(img) = (unsafe { (bitmap as *const CGImage).as_ref() }) else { return };
    draw_cg_image(img, whole, to, from, operation, opacity, respect_flipped);
}
fn draw_rep(rep: Id, to: CGRect, from: CGRect, operation: usize, opacity: f64, respect_flipped: bool) -> bool {
    if rep.is_null() {
        return false;
    }
    if let Some((img, size)) = crate::image::rep_snapshot(rep as usize) {
        let whole = CGRect::new(0.0, 0.0, size.width.max(1.0), size.height.max(1.0));
        return draw_cg_image(&img, whole, to, from, operation, opacity, respect_flipped);
    }
    let bitmap = send(rep, "CGImage", &[]);
    let Some(img) = (unsafe { (bitmap as *const CGImage).as_ref() }) else { return false };
    let whole = CGRect::new(0.0, 0.0, img.width as f64, img.height as f64);
    draw_cg_image(img, whole, to, from, operation, opacity, respect_flipped)
}
extern "C-unwind" fn rep_draw(this: Id, _: Sel) -> bool {
    let (w, h) = crate::image::bitmap_rep_dimensions(this);
    draw_rep(this, CGRect::new(0.0, 0.0, w as f64, h as f64), CGRect::default(), SOURCE_OVER, 1.0, false)
}
extern "C-unwind" fn rep_draw_at(this: Id, _: Sel, at: CGPoint) -> bool {
    let (w, h) = crate::image::bitmap_rep_dimensions(this);
    draw_rep(this, CGRect::new(at.x, at.y, w as f64, h as f64), CGRect::default(), SOURCE_OVER, 1.0, false)
}
extern "C-unwind" fn rep_draw_in_rect(this: Id, _: Sel, to: CGRect) -> bool {
    draw_rep(this, to, CGRect::default(), SOURCE_OVER, 1.0, false)
}
extern "C-unwind" fn rep_draw_hinted(this: Id, _: Sel, to: CGRect, from: CGRect, operation: usize, opacity: f64, respect: bool, _hints: Id) -> bool {
    draw_rep(this, to, from, operation, opacity, respect)
}
/// The image's bitmap; `all` becomes its box.
fn objc_image(image: Id, all: &mut CGRect) -> Id {
    if image.is_null() { NIL } else { send(image, "CGImageForProposedRect:context:hints:", &[all as *mut CGRect as usize]) }
}
pub(crate) fn image_size(image: Id) -> CGSize {
    store().lock().unwrap().images.get(&(image as usize)).map_or(CGSize::default(), |&(width, height)| CGSize { width, height })
}
extern "C-unwind" fn im_draw(this: Id, _: Sel, to: CGRect) {
    draw_image(this, to, CGRect::default(), SOURCE_OVER, 1.0, true);
}
extern "C-unwind" fn im_draw_part(this: Id, _: Sel, to: CGRect, from: CGRect, operation: usize, opacity: f64) {
    draw_image(this, to, from, operation, opacity, false);
}
extern "C-unwind" fn im_draw_hinted(this: Id, _: Sel, to: CGRect, from: CGRect, operation: usize, opacity: f64, respect: bool, _hints: Id) {
    draw_image(this, to, from, operation, opacity, respect);
}
extern "C-unwind" fn im_draw_at(this: Id, _: Sel, at: CGPoint, from: CGRect, operation: usize, opacity: f64) {
    let size = if from.size.width > 0.0 { from.size } else { image_size(this) };
    draw_image(this, CGRect { origin: at, size }, from, operation, opacity, false);
}

/// Images being drawn into, each with its context and the one before.
static FOCUSED: Mutex<Vec<(usize, usize, usize)>> = Mutex::new(Vec::new());
fn focus(image: Id, flipped: bool) {
    let size = image_size(image);
    let scale = obuntu_bridge_wayland::window_scale().max(1);
    let pixels = |v: f64| ((v * scale as f64).ceil().max(1.0) as u32).min(8192);
    let mut c = Box::new(CGContext::new(pixels(size.width), pixels(size.height)));
    c.scale_ctm(scale as f64, scale as f64);
    if !flipped {
        c.translate_ctm(0.0, size.height);
        c.scale_ctm(1.0, -1.0);
    }
    let gfx = class("NSGraphicsContext");
    let before = send(gfx, "currentContext", &[]);
    let c = Box::into_raw(c);
    let own = send(gfx, "graphicsContextWithCGContext:flipped:", &[c as usize, flipped as usize]);
    send(gfx, "setCurrentContext:", &[own as usize]);
    // What the image shows already is drawn on.
    if crate::image::image_bitmap(image as usize).is_some_and(|(_, bitmap)| bitmap != 0) {
        draw_image(image, CGRect { origin: CGPoint::default(), size }, CGRect::default(), SOURCE_OVER, 1.0, true);
    }
    FOCUSED.lock().unwrap().push((image as usize, c as usize, before as usize));
}
extern "C-unwind" fn im_lock(this: Id, _: Sel) {
    focus(this, false);
}
extern "C-unwind" fn im_lock_flipped(this: Id, _: Sel, flipped: bool) {
    focus(this, flipped);
}
extern "C-unwind" fn im_unlock(_: Id, _: Sel) {
    let Some((image, c, before)) = FOCUSED.lock().unwrap().pop() else { return };
    obuntu_abi_darwin::counted::leave(c as *mut _);
    let c = unsafe { Box::from_raw(c as *mut CGContext) };
    send(class("NSGraphicsContext"), "setCurrentContext:", &[before]);
    crate::image::init_image_from_rgba(image as Id, c.width, c.height, c.pixels().to_vec(), image_size(image as Id));
}

// ---------------------------------------------------------------- NSImageView

extern "C-unwind" fn iv_draw(this: Id, _: Sel, _dirty: CGRect) {
    let image = crate::small_calls::image_shown(this);
    let size = image_size(image);
    if size.width <= 0.0 || size.height <= 0.0 {
        return;
    }
    let b = crate::views::view_bounds_rect(this as usize);
    let (fx, fy) = (b.size.width / size.width, b.size.height / size.height);
    // `NSImageScaling`: down to fit, to fill, not at all, up or down to fit.
    let (sx, sy) = match send(this, "imageScaling", &[]) as usize {
        1 => (fx, fy),
        2 => (1.0, 1.0),
        3 => (fx.min(fy), fx.min(fy)),
        _ => (fx.min(fy).min(1.0), fx.min(fy).min(1.0)),
    };
    let (w, h) = (size.width * sx, size.height * sy);
    // `NSImageAlignment`: 0 centre, 1 top, 2 top left, 3 top right, 4 left, 5 bottom, 6 bottom
    // left, 7 bottom right, 8 right.
    let at = send(this, "imageAlignment", &[]) as usize;
    let x = match at {
        2 | 4 | 6 => 0.0,
        3 | 7 | 8 => b.size.width - w,
        _ => (b.size.width - w) * 0.5,
    };
    let from_top = match at {
        1..=3 => 0.0,
        5..=7 => b.size.height - h,
        _ => (b.size.height - h) * 0.5,
    };
    let y = if flipped() { from_top } else { b.size.height - h - from_top };
    let to = CGRect::new(b.origin.x + x, b.origin.y + y, w, h);
    let tint = send(this, "contentTintColor", &[]);
    if !crate::image::image_is_template(image as usize) {
        return draw_image(image, to, CGRect::default(), SOURCE_OVER, 1.0, true);
    }
    draw_template(image, to, if tint.is_null() { colour(send(class("NSColor"), "labelColor", &[])) } else { colour(tint) });
}
extern "C-unwind" fn iv_size(this: Id, _: Sel) -> CGSize {
    let s = image_size(crate::small_calls::image_shown(this));
    if s.width > 0.0 { s } else { CGSize { width: -1.0, height: -1.0 } }
}
/// Draws a template image: its shape, in one colour.
pub(crate) fn draw_template(image: Id, to: CGRect, color: [f32; 4]) {
    if let Some(c) = context() {
        const SOURCE_IN: i32 = 18;
        c.begin_layer();
        draw_image(image, to, CGRect::default(), SOURCE_OVER, 1.0, true);
        (c.gstate.blend_mode, c.gstate.fill_color) = (SOURCE_IN, color);
        c.fill_rect(to);
        c.end_layer();
    }
}

// ---------------------------------------------------------------- Functions

fn fill_with(r: CGRect, operation: usize) {
    if let Some(c) = context() {
        let before = std::mem::replace(&mut c.gstate.blend_mode, blend_mode(operation));
        c.fill_rect(r);
        c.gstate.blend_mode = before;
    }
}
fn frame(r: CGRect, w: f64, operation: usize) {
    let (x, y, rw, rh) = (r.origin.x, r.origin.y, r.size.width, r.size.height);
    fill_with(CGRect::new(x, y, rw, w), operation);
    fill_with(CGRect::new(x, y + rh - w, rw, w), operation);
    fill_with(CGRect::new(x, y + w, w, rh - 2.0 * w), operation);
    fill_with(CGRect::new(x + rw - w, y + w, w, rh - 2.0 * w), operation);
}
const COPY: usize = 1;
pub(crate) extern "C" fn rect_fill(r: CGRect) {
    fill_with(r, COPY);
}
extern "C" fn rect_fill_using(r: CGRect, operation: usize) {
    fill_with(r, operation);
}
extern "C" fn rect_fill_list(rects: *const CGRect, n: isize) {
    (0..n.max(0) as usize).for_each(|i| fill_with(unsafe { *rects.add(i) }, COPY));
}
extern "C" fn rect_fill_list_using(rects: *const CGRect, n: isize, operation: usize) {
    (0..n.max(0) as usize).for_each(|i| fill_with(unsafe { *rects.add(i) }, operation));
}
extern "C" fn frame_rect(r: CGRect) {
    frame(r, 1.0, COPY);
}
extern "C" fn frame_rect_width(r: CGRect, w: f64) {
    frame(r, w, COPY);
}
extern "C" fn frame_rect_using(r: CGRect, w: f64, operation: usize) {
    frame(r, w, operation);
}
extern "C" fn rect_clip(r: CGRect) {
    if let Some(c) = context() {
        c.clip_to_rect(r);
    }
}
extern "C" fn erase_rect(r: CGRect) {
    if let Some(c) = context() {
        let before = std::mem::replace(&mut c.gstate.fill_color, [1.0; 4]);
        fill_with(r, COPY);
        c.gstate.fill_color = before;
    }
}
extern "C" fn intersects(a: CGRect, b: CGRect) -> bool {
    let any = |r: &CGRect| r.size.width > 0.0 && r.size.height > 0.0;
    any(&a) && any(&b) && a.origin.x < b.origin.x + b.size.width && b.origin.x < a.origin.x + a.size.width && a.origin.y < b.origin.y + b.size.height && b.origin.y < a.origin.y + a.size.height
}
/// Cuts `amount` off a rectangle at an `NSRectEdge` (left, bottom, right, top).
extern "C" fn divide(r: CGRect, slice: *mut CGRect, rest: *mut CGRect, amount: f64, edge: usize) {
    let (x, y, w, h) = (r.origin.x, r.origin.y, r.size.width, r.size.height);
    let a = amount.max(0.0).min(if edge % 2 == 0 { w } else { h });
    let (s, o) = match edge {
        0 => (CGRect::new(x, y, a, h), CGRect::new(x + a, y, w - a, h)),
        1 => (CGRect::new(x, y, w, a), CGRect::new(x, y + a, w, h - a)),
        2 => (CGRect::new(x + w - a, y, a, h), CGRect::new(x, y, w - a, h)),
        _ => (CGRect::new(x, y + h - a, w, a), CGRect::new(x, y, w, h - a)),
    };
    unsafe {
        *slice = s;
        *rest = o;
    }
}
/// Ends at their own size, the middle stretched between them.
extern "C" fn three_part(r: CGRect, start: Id, middle: Id, end: Id, vertical: bool, operation: usize, opacity: f64, flipped: bool) {
    let (s, e) = (image_size(start), image_size(end));
    let (a, b, all) = if vertical { (s.height, e.height, r.size.height) } else { (s.width, e.width, r.size.width) };
    let place = |from: f64, length: f64| {
        if vertical { CGRect::new(r.origin.x, r.origin.y + from, r.size.width, length) } else { CGRect::new(r.origin.x + from, r.origin.y, length, r.size.height) }
    };
    // The first part of a column is its top.
    let (first, last) = if vertical && !flipped { (place(all - a, a), place(0.0, b)) } else { (place(0.0, a), place(all - b, b)) };
    let between = place(if vertical && !flipped { b } else { a }, (all - a - b).max(0.0));
    for (image, to) in [(start, first), (middle, between), (end, last)] {
        draw_image(image, to, CGRect::default(), operation, opacity, true);
    }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let list: [(&'static str, P); 15] = [
        ("_NSRectFill", rect_fill as P),
        ("_NSRectFillUsingOperation", rect_fill_using as P),
        ("_NSRectFillList", rect_fill_list as P),
        ("_NSRectFillListUsingOperation", rect_fill_list_using as P),
        ("_NSFrameRect", frame_rect as P),
        ("_NSFrameRectWithWidth", frame_rect_width as P),
        ("_NSFrameRectWithWidthUsingOperation", frame_rect_using as P),
        ("_NSRectClip", rect_clip as P),
        ("_NSEraseRect", erase_rect as P),
        ("_NSIntersectsRect", intersects as P),
        ("_NSDivideRect", divide as P),
        ("_NSDrawThreePartImage", three_part as P),
        ("_CGRectIntersectsRect", intersects as P),
        ("_NSRectClipList", rect_clip_list as P),
        ("_NSIntersectionRange", obuntu_range_intersection as P),
    ];
    for (name, f) in list {
        syms.entry(name).or_insert(f as usize);
    }
    syms.insert("_NSRectFill", rect_fill as *const () as usize);
}
extern "C" fn rect_clip_list(rects: *const CGRect, n: isize) {
    if let Some(c) = context() {
        let mut p = CGPath::new();
        (0..n.max(0) as usize).for_each(|i| p.add_rect(None, unsafe { *rects.add(i) }));
        c.begin_path();
        replay_path_into_context(c, &p);
        c.clip_current_path(FillRule::NonZero);
    }
}
extern "C" fn obuntu_range_intersection(a: NSRange, b: NSRange) -> NSRange {
    let (from, to) = (a.location.max(b.location), (a.location + a.length).min(b.location + b.length));
    if from < to { NSRange { location: from, length: to - from } } else { NSRange { location: 0, length: 0 } }
}

pub fn register() {
    methods(class("NSColor"), &[
        ("set", color_set as P),
        ("setFill", color_set_fill as P),
        ("setStroke", color_set_stroke as P),
        ("drawSwatchInRect:", color_swatch as P),
    ]);
    let t = define::<CGAffineTransform>("NSAffineTransform", "NSObject");
    class_methods(t, &[("transform", at_make as P)]);
    methods(t, &[
        ("init", init::<CGAffineTransform> as P),
        ("initWithTransform:", at_init_with as P),
        ("translateXBy:yBy:", at_move as P),
        ("scaleBy:", at_scale as P),
        ("scaleXBy:yBy:", at_scale_xy as P),
        ("rotateByDegrees:", at_degrees as P),
        ("rotateByRadians:", at_radians as P),
        ("invert", at_invert as P),
        ("appendTransform:", at_append as P),
        ("prependTransform:", at_prepend as P),
        ("transformPoint:", at_point as P),
        ("transformSize:", at_size as P),
        ("transformBezierPath:", at_path as P),
        ("transformStruct", at_struct as P),
        ("setTransformStruct:", at_set_struct as P),
        ("concat", at_concat as P),
        ("set", at_set as P),
        ("isEqual:", at_equal as P),
        ("copyWithZone:", at_copy as P),
    ]);
    let b = define::<Path>("NSBezierPath", "NSObject");
    class_methods(b, &[
        ("bezierPath", bp_new as P),
        ("bezierPathWithRect:", bp_rect as P),
        ("bezierPathWithOvalInRect:", bp_oval as P),
        ("bezierPathWithRoundedRect:xRadius:yRadius:", bp_rounded as P),
        ("bezierPathWithCGPath:", bp_from_cg as P),
        ("fillRect:", bp_fill_rect as P),
        ("strokeRect:", bp_stroke_rect as P),
        ("clipRect:", bp_clip_rect as P),
        ("strokeLineFromPoint:toPoint:", bp_stroke_line as P),
        ("defaultLineWidth", bp_default_width as P),
        ("setDefaultLineWidth:", bp_set_default_width as P),
        ("defaultLineCapStyle", bp_default_cap as P),
        ("setDefaultLineCapStyle:", bp_set_default_cap as P),
        ("defaultLineJoinStyle", bp_default_join as P),
        ("setDefaultLineJoinStyle:", bp_set_default_join as P),
        ("defaultMiterLimit", bp_default_miter as P),
        ("setDefaultMiterLimit:", bp_set_default_miter as P),
        ("defaultFlatness", bp_default_flatness as P),
        ("setDefaultFlatness:", bp_set_default_flatness as P),
        ("defaultWindingRule", bp_default_winding as P),
        ("setDefaultWindingRule:", bp_set_default_winding as P),
    ]);
    methods(b, &[
        ("init", init::<Path> as P),
        ("moveToPoint:", bp_move as P),
        ("lineToPoint:", bp_line as P),
        ("curveToPoint:controlPoint1:controlPoint2:", bp_curve as P),
        ("curveToPoint:controlPoint:", bp_quad as P),
        ("relativeMoveToPoint:", bp_relative_move as P),
        ("relativeLineToPoint:", bp_relative_line as P),
        ("relativeCurveToPoint:controlPoint1:controlPoint2:", bp_relative_curve as P),
        ("closePath", bp_close as P),
        ("removeAllPoints", bp_clear as P),
        ("appendBezierPathWithRect:", bp_add_rect as P),
        ("appendBezierPathWithOvalInRect:", bp_add_oval as P),
        ("appendBezierPathWithRoundedRect:xRadius:yRadius:", bp_add_rounded as P),
        ("appendBezierPathWithPoints:count:", bp_add_points as P),
        ("appendBezierPathWithArcWithCenter:radius:startAngle:endAngle:clockwise:", bp_arc_way as P),
        ("appendBezierPathWithArcWithCenter:radius:startAngle:endAngle:", bp_arc as P),
        ("appendBezierPathWithArcFromPoint:toPoint:radius:", bp_arc_to as P),
        ("appendBezierPath:", bp_append as P),
        ("transformUsingAffineTransform:", bp_transform as P),
        ("isEmpty", bp_is_empty as P),
        ("elementCount", bp_count as P),
        ("elementAtIndex:", bp_element as P),
        ("elementAtIndex:associatedPoints:", bp_element_points as P),
        ("setAssociatedPoints:atIndex:", bp_set_points as P),
        ("currentPoint", bp_current as P),
        ("bounds", bp_bounds as P),
        ("controlPointBounds", bp_control_bounds as P),
        ("containsPoint:", bp_contains as P),
        ("bezierPathByFlatteningPath", bp_flat as P),
        ("bezierPathByReversingPath", bp_reversed as P),
        ("CGPath", bp_to_cg as P),
        ("fill", bp_fill as P),
        ("stroke", bp_stroke as P),
        ("addClip", bp_add_clip as P),
        ("setClip", bp_set_clip as P),
        ("lineWidth", bp_width as P),
        ("setLineWidth:", bp_set_width as P),
        ("lineCapStyle", bp_cap as P),
        ("setLineCapStyle:", bp_set_cap as P),
        ("lineJoinStyle", bp_join as P),
        ("setLineJoinStyle:", bp_set_join as P),
        ("miterLimit", bp_miter as P),
        ("setMiterLimit:", bp_set_miter as P),
        ("flatness", bp_flatness as P),
        ("setFlatness:", bp_set_flatness as P),
        ("windingRule", bp_winding as P),
        ("setWindingRule:", bp_set_winding as P),
        ("setLineDash:count:phase:", bp_set_dash as P),
        ("getLineDash:count:phase:", bp_get_dash as P),
        ("copyWithZone:", bp_copy as P),
    ]);
    methods(class("NSGraphicsContext"), &[
        ("saveGraphicsState", gc_save as P),
        ("restoreGraphicsState", gc_restore as P),
        ("compositingOperation", gc_operation as P),
        ("setCompositingOperation:", gc_set_operation as P),
        ("shouldAntialias", gc_antialias as P),
        ("setShouldAntialias:", gc_set_antialias as P),
        ("imageInterpolation", gc_interpolation as P),
        ("setImageInterpolation:", gc_set_interpolation as P),
    ]);
    let g = define::<Gradient>("NSGradient", "NSObject");
    methods(g, &[
        ("initWithStartingColor:endingColor:", gr_init_two as P),
        ("initWithColors:", gr_init_all as P),
        ("initWithColors:atLocations:colorSpace:", gr_init_at as P),
        ("drawFromPoint:toPoint:options:", gr_line as P),
        ("drawFromCenter:radius:toCenter:radius:options:", gr_circles as P),
        ("drawInRect:angle:", gr_in_rect as P),
        ("drawInBezierPath:angle:", gr_in_path as P),
        ("drawInRect:relativeCenterPosition:", gr_out_rect as P),
        ("drawInBezierPath:relativeCenterPosition:", gr_out_path as P),
        ("numberOfColorStops", gr_count as P),
        ("getColor:location:atIndex:", gr_get as P),
        ("interpolatedColorAtLocation:", gr_color_at as P),
        ("copyWithZone:", same as P),
    ]);
    let s = define::<ShadowState>("NSShadow", "NSObject");
    methods(s, &[
        ("init", init::<ShadowState> as P),
        ("shadowOffset", sh_offset as P),
        ("setShadowOffset:", sh_set_offset as P),
        ("shadowBlurRadius", sh_blur as P),
        ("setShadowBlurRadius:", sh_set_blur as P),
        ("shadowColor", sh_color as P),
        ("setShadowColor:", sh_set_color as P),
        ("set", sh_set as P),
        ("copyWithZone:", sh_copy as P),
    ]);
    methods(class("NSImage"), &[
        ("drawInRect:", im_draw as P),
        ("drawInRect:fromRect:operation:fraction:", im_draw_part as P),
        ("drawInRect:fromRect:operation:fraction:respectFlipped:hints:", im_draw_hinted as P),
        ("drawAtPoint:fromRect:operation:fraction:", im_draw_at as P),
        ("lockFocus", im_lock as P),
        ("lockFocusFlipped:", im_lock_flipped as P),
        ("unlockFocus", im_unlock as P),
    ]);
    methods(class("NSImageRep"), &[
        ("draw", rep_draw as P),
        ("drawAtPoint:", rep_draw_at as P),
        ("drawInRect:", rep_draw_in_rect as P),
        ("drawInRect:fromRect:operation:fraction:respectFlipped:hints:", rep_draw_hinted as P),
    ]);
    methods(class("NSImageView"), &[("drawRect:", iv_draw as P)]);
    obuntu_abi_foundation::payload::override_method(class("NSImageView") as *mut _, "intrinsicContentSize", iv_size as P);
    obuntu_abi_foundation::props::property(class("NSImageView") as *mut _, "contentTintColor", obuntu_abi_foundation::props::Kind::Strong, None, 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(flipped: bool, f: impl FnOnce()) -> impl Fn(usize, usize) -> [u8; 4] {
        crate::init_appkit_classes();
        let mut c = CGContext::new(20, 20);
        if !flipped {
            c.translate_ctm(0.0, 20.0);
            c.scale_ctm(1.0, -1.0);
        }
        let gfx = class("NSGraphicsContext");
        let own = send(gfx, "graphicsContextWithCGContext:flipped:", &[&mut c as *mut CGContext as usize, flipped as usize]);
        send(gfx, "setCurrentContext:", &[own as usize]);
        f();
        send(gfx, "setCurrentContext:", &[0]);
        let pixels = c.pixels().to_vec();
        move |x, y| pixels[(y * 20 + x) * 4..][..4].try_into().unwrap()
    }
    #[test]
    fn paths_fill_and_stroke_in_the_colour_set() {
        let at = drawn(false, || {
            send(crate::views::make_color(1.0, 0.0, 0.0, 1.0), "setFill", &[]);
            send(crate::views::make_color(0.0, 0.0, 1.0, 1.0), "setStroke", &[]);
            let p = bp_rect(class("NSBezierPath"), std::ptr::null(), CGRect::new(2.0, 2.0, 10.0, 5.0));
            bp_set_width(p, std::ptr::null(), 2.0);
            send(p, "fill", &[]);
            send(p, "stroke", &[]);
        });
        // y counts up, so the shape is near the foot.
        assert_eq!((at(6, 15), at(6, 17), at(6, 5)[3]), ([255, 0, 0, 255], [0, 0, 255, 255], 0));
    }

    #[test]
    fn a_picture_an_app_draws_is_the_right_way_up() {
        crate::init_appkit_classes();
        for flipped in [false, true] {
            let block = obuntu_abi_objc::blocks::host_block(0, |_| {
                send(crate::views::make_color(1.0, 0.0, 0.0, 1.0), "setFill", &[]);
                send(bp_rect(class("NSBezierPath"), std::ptr::null(), CGRect::new(0.0, 0.0, 10.0, 5.0)), "fill", &[]);
            });
            let sel = obuntu_abi_objc::selector::intern_sel("imageWithSize:flipped:drawingHandler:");
            let c = class("NSImage");
            let make: extern "C-unwind" fn(Id, Sel, CGSize, bool, Id) -> Id = unsafe { std::mem::transmute(obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(c), sel)) };
            let image = make(c, sel, CGSize { width: 20.0, height: 10.0 }, flipped, block);
            let p = unsafe { &*(send(image, "CGImageForProposedRect:context:hints:", &[0, 0, 0]) as *const obuntu_bridge_cg::CGImage) };
            assert_eq!((p.width, p.height), (40, 20), "two pixels for a point");
            let red = |x: usize, y: usize| p.rgba[(y * 40 + x) * 4 + 3] != 0;
            assert_eq!((red(2, 17), red(2, 2), red(30, 17)), (!flipped, flipped, false));
        }
    }

    #[test]
    fn paths_know_their_shape() {
        crate::init_appkit_classes();
        let (c, s) = (class("NSBezierPath"), std::ptr::null());
        let p = bp_new(c, s);
        bp_arc(p, s, CGPoint { x: 5.0, y: 5.0 }, 5.0, 0.0, 360.0);
        let b = bp_bounds(p, s);
        assert!((b.size.width - 10.0).abs() < 0.05 && (b.origin.y).abs() < 0.05);
        assert!(bp_contains(p, s, CGPoint { x: 5.0, y: 9.0 }) && !bp_contains(p, s, CGPoint { x: 0.5, y: 0.5 }));
        let t = at_make(class("NSAffineTransform"), s);
        at_move(t, s, 10.0, 0.0);
        at_degrees(t, s, 90.0);
        let q = at_point(t, s, CGPoint { x: 1.0, y: 0.0 });
        assert!((q.x - 10.0).abs() < 1e-9 && (q.y - 1.0).abs() < 1e-9);
        let corner = bp_new(c, s);
        bp_move(corner, s, CGPoint { x: 0.0, y: 0.0 });
        bp_arc_to(corner, s, CGPoint { x: 10.0, y: 0.0 }, CGPoint { x: 10.0, y: 10.0 }, 4.0);
        let end = bp_current(corner, s);
        assert!((end.x - 10.0).abs() < 1e-6 && (end.y - 4.0).abs() < 1e-6);
    }

    #[test]
    fn images_are_drawn_and_drawn_into() {
        crate::init_appkit_classes();
        // Red over blue, one point wide.
        let image = obuntu_abi_objc::runtime::objc_alloc_init(obuntu_abi_foundation::payload::get_class("NSImage"));
        crate::image::init_image_from_rgba(image, 1, 2, vec![255, 0, 0, 255, 0, 0, 255, 255], CGSize { width: 1.0, height: 2.0 });
        let all = CGRect::new(0.0, 0.0, 20.0, 20.0);
        for flipped in [false, true] {
            let at = drawn(flipped, || im_draw(image, std::ptr::null(), all));
            assert_eq!((at(10, 2), at(10, 17)), ([255, 0, 0, 255], [0, 0, 255, 255]), "flipped: {flipped}");
        }
        // Its lower half only, half as strong.
        let at = drawn(false, || im_draw_part(image, std::ptr::null(), all, CGRect::new(0.0, 0.0, 1.0, 1.0), SOURCE_OVER, 0.5));
        assert!(at(10, 2)[2] == 255 && (at(10, 2)[3] as i32 - 127).abs() < 2);

        let canvas = obuntu_abi_objc::runtime::objc_alloc_init(obuntu_abi_foundation::payload::get_class("NSImage"));
        crate::image::init_image_from_rgba(canvas, 4, 4, vec![0; 64], CGSize { width: 4.0, height: 4.0 });
        im_lock(canvas, std::ptr::null());
        send(crate::views::make_color(0.0, 1.0, 0.0, 1.0), "set", &[]);
        rect_fill(CGRect::new(0.0, 0.0, 4.0, 2.0));
        im_unlock(canvas, std::ptr::null());
        let at = drawn(false, || im_draw(canvas, std::ptr::null(), all));
        assert_eq!((at(10, 3)[3], at(10, 16)), (0, [0, 255, 0, 255]));
    }

    #[test]
    fn bitmap_rep_draws_and_window_centers_and_status_item_removes() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        crate::init_appkit_classes();
        // 1. NSBitmapImageRep draws its live bitmapData pixels into the current CGContext.
        let rep = obuntu_abi_objc::runtime::objc_alloc_init(obuntu_abi_foundation::payload::get_class("NSBitmapImageRep"));
        let data = send(rep, "bitmapData", &[]) as *mut u8;
        assert!(!data.is_null());
        for i in 0..(16 * 16) {
            unsafe {
                std::ptr::copy_nonoverlapping([240u8, 40, 20, 255].as_ptr(), data.add(i * 4), 4);
            }
        }
        let all = CGRect::new(0.0, 0.0, 20.0, 20.0);
        let at = drawn(false, || {
            assert!(rep_draw_hinted(rep, std::ptr::null(), all, CGRect::default(), SOURCE_OVER, 1.0, false, NIL));
        });
        assert_eq!(at(10, 10), [240, 40, 20, 255]);

        // 2. NSWindow center moves window from (0, 0) to macOS centered screen coordinates (horizontally centered, 2/3 up vertically).
        let win = crate::window::create_window("CenterTest", 200, 100);
        send(win, "center", &[]);
        let sf = crate::extra_classes::screen_frame_rect(send(win, "screen", &[]));
        let frame = crate::window::windows().lock().unwrap().get(&(win as usize)).unwrap().frame;
        let over = (sf.size.height - 100.0).max(0.0) / 3.0;
        assert!((frame.origin.x - (sf.origin.x + ((sf.size.width - 200.0) * 0.5).round())).abs() <= 1.0);
        assert!((frame.origin.y - (sf.origin.y + (sf.size.height - 100.0 - over).round())).abs() <= 1.0);

        // 3. NSStatusBar removeStatusItem: hides and removes the status item.
        let bar = send(class("NSStatusBar"), "systemStatusBar", &[]);
        let item = send(bar, "statusItemWithLength:", &[0]);
        assert_eq!(send(item, "isVisible", &[]) as usize, 1);
        send(bar, "removeStatusItem:", &[item as usize]);
        assert_eq!(send(item, "isVisible", &[]) as usize, 0);
    }
}
