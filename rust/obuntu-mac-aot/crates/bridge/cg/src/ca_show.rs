//! What layers look like at a moment: their values with the animations that run on them,
//! and how they are painted.
//!
//! A layer is painted in a box of its own, measured from the top left with y down. What is
//! inside a layer counts y up, as on a Mac, unless `geometryFlipped` turns it round.

use crate::ca_animation::{AnimValue, CAAnimation, CACurrentMediaTime, CAMediaTimingFunction};
use crate::ca_layers::{animation_state_snapshot, cgcolor_rgba, contents_picture, layer_state_snapshot, ObjCAnimKind, ObjCLayerState};
use crate::ca_transform::{CATransform3D, CATransform3DConcat, CATransform3DMakeRotation, CATransform3DMakeScale, CATransform3DMakeTranslation};
use crate::cg_path::{replay_path_into_context, CGPath, CGPathElement};
use crate::context::CGContext;
use crate::raster::FillRule;
use crate::text::CTFont;
use crate::typeset::{layout, Align, Breaks, Paragraph, Rich, Style};
use crate::types::{CGAffineTransform, CGImage, CGPoint, CGRect, CGSize, Shadow};
use obuntu_abi_foundation::props;
use obuntu_abi_foundation::support::{asks_real, is_a, list, send, string, Id};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

// ---------------------------------------------------------------- Values

/// A value for a key, from the object an app gave.
pub(crate) fn value_of(key: &str, o: usize) -> Option<AnimValue> {
    if o < 0x1000 {
        return None;
    }
    if !obuntu_abi_objc::runtime::is_objc_object(o as *const c_void) {
        return Some(match last(key) {
            "path" | "shadowPath" => AnimValue::Path(Arc::new(unsafe { &*(o as *const CGPath) }.elements.clone())),
            "contents" => AnimValue::RawObj(o),
            _ => AnimValue::Color(cgcolor_rgba(o)?),
        });
    }
    let id = o as Id;
    if is_a(id, "NSNumber") {
        return Some(AnimValue::Scalar(asks_real(id, "doubleValue")));
    }
    if is_a(id, "NSArray") {
        let all = list(id);
        return Some(if last(key) == "colors" { AnimValue::Colors(all.iter().filter_map(|&c| color_of(c as usize)).collect()) } else { AnimValue::Numbers(all.iter().map(|&n| asks_real(n, "doubleValue")).collect()) });
    }
    if is_a(id, "NSValue") {
        let kind = send(id, "objCType", &[]) as *const std::ffi::c_char;
        let kind = if kind.is_null() { String::new() } else { unsafe { std::ffi::CStr::from_ptr(kind) }.to_string_lossy().into_owned() };
        let read = |n: usize| -> Vec<f64> {
            let mut out = vec![0f64; 16.max(n)];
            send(id, "getValue:", &[out.as_mut_ptr() as usize]);
            out
        };
        return Some(match () {
            () if kind.contains("Transform3D") => {
                let v = read(16);
                AnimValue::Transform3D(CATransform3D::from_rows(std::array::from_fn(|r| std::array::from_fn(|c| v[r * 4 + c]))))
            }
            () if kind.contains("Rect") => {
                let v = read(4);
                AnimValue::Rect(CGRect::new(v[0], v[1], v[2], v[3]))
            }
            () if kind.contains("Size") => {
                let v = read(2);
                AnimValue::Size(CGSize { width: v[0], height: v[1] })
            }
            () if kind.contains("Point") => {
                let v = read(2);
                AnimValue::Point(CGPoint { x: v[0], y: v[1] })
            }
            () => return None,
        });
    }
    color_of(o).map(AnimValue::Color).or(Some(AnimValue::RawObj(o)))
}
/// A colour given as a `CGColor`, or an object that has one.
pub(crate) fn color_of(o: usize) -> Option<[f32; 4]> {
    if o < 0x1000 {
        return None;
    }
    if !obuntu_abi_objc::runtime::is_objc_object(o as *const c_void) {
        return cgcolor_rgba(o);
    }
    if obuntu_abi_foundation::support::responds(o as Id, "CGColor") { cgcolor_rgba(send(o as Id, "CGColor", &[]) as usize) } else { None }
}
fn last(key: &str) -> &str {
    key.rsplit('.').next().unwrap_or(key)
}

/// A layer's values, ready to be painted.
#[derive(Clone)]
pub struct Look {
    pub st: ObjCLayerState,
    pub background: Option<[f32; 4]>,
    pub border: Option<[f32; 4]>,
    pub shadow: Option<[f32; 4]>,
    pub shadow_offset: CGSize,
    pub fill: Option<[f32; 4]>,
    pub stroke: Option<[f32; 4]>,
    pub ink: Option<[f32; 4]>,
    pub colors: Vec<[f32; 4]>,
    pub locations: Vec<f64>,
    pub path: Option<Arc<Vec<CGPathElement>>>,
    pub dash_phase: f64,
}
/// A length pair a layer keeps besides its state.
pub(crate) fn shadow_offset(id: usize) -> CGSize {
    let at = |k: &'static str, usual: f64| f64::from_bits(props::load_or(id as Id, k, usual.to_bits()));
    CGSize { width: at("shadowOffsetX", 0.0), height: at("shadowOffsetY", -3.0) }
}
pub(crate) fn look_model(id: usize) -> Option<Look> {
    let _still = crate::ca_more::Drawing::begin();
    model(id)
}
fn model(id: usize) -> Option<Look> {
    let st = layer_state_snapshot(id as *const c_void)?;
    let numbers = |a: usize| list(a as Id).iter().map(|&n| asks_real(n, "doubleValue")).collect();
    Some(Look {
        background: color_of(st.background_color),
        border: color_of(st.border_color).or(Some([0.0, 0.0, 0.0, 1.0])),
        shadow: color_of(st.shadow_color).or(Some([0.0, 0.0, 0.0, 1.0])),
        shadow_offset: if st.shadow_opacity > 0.0 { shadow_offset(id) } else { CGSize::default() },
        fill: color_of(st.fill_color),
        stroke: color_of(st.stroke_color),
        ink: color_of(st.foreground_color).or(Some([1.0; 4])),
        colors: list(st.gradient_colors as Id).iter().filter_map(|&c| color_of(c as usize)).collect(),
        locations: numbers(st.gradient_locations),
        path: (st.shape_path >= 0x1000).then(|| Arc::new(unsafe { &*(st.shape_path as *const CGPath) }.elements.clone())),
        dash_phase: 0.0,
        st,
    })
}

/// What a 2-D transform does, taken apart: scale, turn and move.
fn parts(t: &CATransform3D) -> ([f64; 3], f64, [f64; 3]) {
    let sx = t.m11.hypot(t.m12);
    let sy = if t.m11 * t.m22 - t.m12 * t.m21 < 0.0 { -t.m21.hypot(t.m22) } else { t.m21.hypot(t.m22) };
    let sz = (t.m31 * t.m31 + t.m32 * t.m32 + t.m33 * t.m33).sqrt();
    ([sx, sy, sz], t.m12.atan2(t.m11), [t.m41, t.m42, t.m43])
}
fn joined([sx, sy, sz]: [f64; 3], turn: f64, [x, y, z]: [f64; 3], deep: f64) -> CATransform3D {
    let t = CATransform3DConcat(CATransform3DMakeScale(sx, sy, sz), CATransform3DMakeRotation(turn, 0.0, 0.0, 1.0));
    let mut t = CATransform3DConcat(t, CATransform3DMakeTranslation(x, y, z));
    t.m34 = deep;
    t
}
pub(crate) fn get_part(t: &CATransform3D, part: &str) -> Option<AnimValue> {
    let (s, turn, m) = parts(t);
    Some(match part {
        "scale" => AnimValue::Scalar((s[0] + s[1]) * 0.5),
        "scale.x" => AnimValue::Scalar(s[0]),
        "scale.y" => AnimValue::Scalar(s[1]),
        "scale.z" => AnimValue::Scalar(s[2]),
        "rotation" | "rotation.z" => AnimValue::Scalar(turn),
        "rotation.x" => AnimValue::Scalar(t.m23.atan2(t.m33)),
        "rotation.y" => AnimValue::Scalar((-t.m13).atan2(t.m11)),
        "translation" => AnimValue::Size(CGSize { width: m[0], height: m[1] }),
        "translation.x" => AnimValue::Scalar(m[0]),
        "translation.y" => AnimValue::Scalar(m[1]),
        "translation.z" => AnimValue::Scalar(m[2]),
        _ => return None,
    })
}
pub(crate) fn set_part(t: &CATransform3D, part: &str, v: &AnimValue) -> Option<CATransform3D> {
    let (mut s, mut turn, mut m) = parts(t);
    let n = v.as_scalar();
    match (part, n) {
        ("scale", Some(n)) => s = [n; 3],
        ("scale.x", Some(n)) => s[0] = n,
        ("scale.y", Some(n)) => s[1] = n,
        ("scale.z", Some(n)) => s[2] = n,
        ("rotation" | "rotation.z", Some(n)) => turn = n,
        ("rotation.x" | "rotation.y", Some(n)) => {
            // Turned out of the page, about where it already is.
            let (x, y) = if part.ends_with('x') { (1.0, 0.0) } else { (0.0, 1.0) };
            let flat = joined(s, turn, [0.0; 3], 0.0);
            let turned = CATransform3DConcat(flat, CATransform3DMakeRotation(n, x, y, 0.0));
            let mut out = CATransform3DConcat(turned, CATransform3DMakeTranslation(m[0], m[1], m[2]));
            out.m34 = t.m34;
            return Some(out);
        }
        ("translation.x", Some(n)) => m[0] = n,
        ("translation.y", Some(n)) => m[1] = n,
        ("translation.z", Some(n)) => m[2] = n,
        ("translation", _) => match v {
            AnimValue::Size(z) => (m[0], m[1]) = (z.width, z.height),
            AnimValue::Point(p) => (m[0], m[1]) = (p.x, p.y),
            _ => return None,
        },
        _ => return None,
    }
    Some(joined(s, turn, m, t.m34))
}

/// Between two transforms: by scale, turn and move where they are flat, so that turning
/// does not squash what is turned.
pub(crate) fn mixed(a: &CATransform3D, b: &CATransform3D, t: f64) -> CATransform3D {
    let flat = |t: &CATransform3D| [t.m13, t.m14, t.m23, t.m24, t.m31, t.m32, t.m34].iter().all(|v| v.abs() < 1e-9) && {
        // Not leaning.
        let (x, y) = (t.m11.hypot(t.m12), t.m21.hypot(t.m22));
        (t.m11 * t.m21 + t.m12 * t.m22).abs() <= 1e-6 * (x * y).max(1e-9)
    };
    if !flat(a) || !flat(b) {
        return a.lerp(b, t);
    }
    let ((s, r, m), (u, q, n)) = (parts(a), parts(b));
    let way = (q - r + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
    let mix = |a: [f64; 3], b: [f64; 3]| std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t);
    joined(mix(s, u), r + way * t, mix(m, n), 0.0)
}
/// Between two paths of the same make.
pub(crate) fn mixed_path(a: &[CGPathElement], b: &[CGPathElement], t: f64) -> Option<Arc<Vec<CGPathElement>>> {
    use CGPathElement::*;
    let m = |p: CGPoint, q: CGPoint| CGPoint { x: p.x + (q.x - p.x) * t, y: p.y + (q.y - p.y) * t };
    if a.len() != b.len() {
        return None;
    }
    a.iter()
        .zip(b)
        .map(|(a, b)| {
            Some(match (*a, *b) {
                (MoveTo(p), MoveTo(q)) => MoveTo(m(p, q)),
                (LineTo(p), LineTo(q)) => LineTo(m(p, q)),
                (QuadCurveTo { cp, end }, QuadCurveTo { cp: c, end: e }) => QuadCurveTo { cp: m(cp, c), end: m(end, e) },
                (CurveTo { cp1, cp2, end }, CurveTo { cp1: c, cp2: d, end: e }) => CurveTo { cp1: m(cp1, c), cp2: m(cp2, d), end: m(end, e) },
                (CloseSubpath, CloseSubpath) => CloseSubpath,
                _ => return None,
            })
        })
        .collect::<Option<Vec<_>>>()
        .map(Arc::new)
}

impl Look {
    fn slot(&mut self, key: &str) -> Option<&mut f64> {
        Some(match key {
            "position.x" => &mut self.st.position.x,
            "position.y" => &mut self.st.position.y,
            "anchorPoint.x" => &mut self.st.anchor_point.x,
            "anchorPoint.y" => &mut self.st.anchor_point.y,
            "bounds.origin.x" => &mut self.st.bounds.origin.x,
            "bounds.origin.y" => &mut self.st.bounds.origin.y,
            "bounds.size.width" => &mut self.st.bounds.size.width,
            "bounds.size.height" => &mut self.st.bounds.size.height,
            "zPosition" => &mut self.st.z_position,
            "cornerRadius" => &mut self.st.corner_radius,
            "borderWidth" => &mut self.st.border_width,
            "shadowRadius" => &mut self.st.shadow_radius,
            "shadowOffset.width" | "shadowOffset.x" => &mut self.shadow_offset.width,
            "shadowOffset.height" | "shadowOffset.y" => &mut self.shadow_offset.height,
            "lineWidth" => &mut self.st.line_width,
            "strokeStart" => &mut self.st.stroke_start,
            "strokeEnd" => &mut self.st.stroke_end,
            "miterLimit" => &mut self.st.miter_limit,
            "lineDashPhase" => &mut self.dash_phase,
            "fontSize" => &mut self.st.font_size,
            "startPoint.x" => &mut self.st.start_point.x,
            "startPoint.y" => &mut self.st.start_point.y,
            "endPoint.x" => &mut self.st.end_point.x,
            "endPoint.y" => &mut self.st.end_point.y,
            _ => return None,
        })
    }
    fn point(&mut self, key: &str) -> Option<&mut CGPoint> {
        Some(match key {
            "position" => &mut self.st.position,
            "anchorPoint" => &mut self.st.anchor_point,
            "bounds.origin" => &mut self.st.bounds.origin,
            "startPoint" => &mut self.st.start_point,
            "endPoint" => &mut self.st.end_point,
            _ => return None,
        })
    }
    fn color(&mut self, key: &str) -> Option<&mut Option<[f32; 4]>> {
        Some(match key {
            "backgroundColor" => &mut self.background,
            "borderColor" => &mut self.border,
            "shadowColor" => &mut self.shadow,
            "fillColor" => &mut self.fill,
            "strokeColor" => &mut self.stroke,
            "foregroundColor" => &mut self.ink,
            _ => return None,
        })
    }
    pub(crate) fn get(&mut self, key: &str) -> Option<AnimValue> {
        if let Some(v) = self.slot(key) {
            return Some(AnimValue::Scalar(*v));
        }
        if let Some(v) = self.point(key) {
            return Some(AnimValue::Point(*v));
        }
        if let Some(v) = self.color(key) {
            return Some(AnimValue::Color(v.unwrap_or([0.0; 4])));
        }
        Some(match key {
            "opacity" => AnimValue::Scalar(self.st.opacity.into()),
            "shadowOpacity" => AnimValue::Scalar(self.st.shadow_opacity.into()),
            "hidden" => AnimValue::Scalar(self.st.hidden as u8 as f64),
            "bounds" => AnimValue::Rect(self.st.bounds),
            "bounds.size" => AnimValue::Size(self.st.bounds.size),
            "contentsRect" => AnimValue::Rect(self.st.contents_rect),
            "shadowOffset" => AnimValue::Size(self.shadow_offset),
            "transform" => AnimValue::Transform3D(self.st.transform),
            "sublayerTransform" => AnimValue::Transform3D(self.st.sublayer_transform),
            "contents" => AnimValue::RawObj(self.st.contents),
            "colors" => AnimValue::Colors(self.colors.clone()),
            "locations" => AnimValue::Numbers(self.locations.clone()),
            "path" => AnimValue::Path(self.path.clone()?),
            _ => {
                let (t, part) = self.transform_part(key)?;
                return get_part(t, part);
            }
        })
    }
    fn transform_part<'a>(&mut self, key: &'a str) -> Option<(&mut CATransform3D, &'a str)> {
        let (whole, part) = key.split_once('.')?;
        match whole {
            "transform" => Some((&mut self.st.transform, part)),
            "sublayerTransform" => Some((&mut self.st.sublayer_transform, part)),
            _ => None,
        }
    }
    pub(crate) fn put(&mut self, key: &str, v: &AnimValue) {
        if let (Some(s), Some(n)) = (self.slot(key), v.as_scalar()) {
            *s = n;
            return;
        }
        if let Some(p) = self.point(key) {
            match v {
                AnimValue::Point(q) => *p = *q,
                AnimValue::Size(q) => *p = CGPoint { x: q.width, y: q.height },
                _ => {}
            }
            return;
        }
        if let (Some(c), AnimValue::Color(n)) = (self.color(key), v) {
            *c = Some(*n);
            return;
        }
        match (key, v) {
            ("opacity", AnimValue::Scalar(n)) => self.st.opacity = n.clamp(0.0, 1.0) as f32,
            ("shadowOpacity", AnimValue::Scalar(n)) => self.st.shadow_opacity = *n as f32,
            ("hidden", AnimValue::Scalar(n)) => self.st.hidden = *n >= 0.5,
            ("bounds", AnimValue::Rect(r)) => self.st.bounds = *r,
            ("bounds.size", AnimValue::Size(s)) => self.st.bounds.size = *s,
            ("contentsRect", AnimValue::Rect(r)) => self.st.contents_rect = *r,
            ("shadowOffset", AnimValue::Size(s)) => self.shadow_offset = *s,
            ("transform", AnimValue::Transform3D(t)) => self.st.transform = *t,
            ("sublayerTransform", AnimValue::Transform3D(t)) => self.st.sublayer_transform = *t,
            ("contents", AnimValue::RawObj(o)) => self.st.contents = *o,
            ("colors", AnimValue::Colors(c)) => self.colors = c.clone(),
            ("locations", AnimValue::Numbers(n)) => self.locations = n.clone(),
            ("path", AnimValue::Path(p)) => self.path = Some(p.clone()),
            _ => {
                if let Some((t, part)) = self.transform_part(key) {
                    if let Some(new) = set_part(t, part, v) {
                        *t = new;
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------- Animations that run

/// What is done once every animation of a transaction has ended: its completion block.
#[derive(Debug, Default)]
pub struct Done {
    block: AtomicUsize,
    /// The transaction it was in is not done before it.
    _outer: Option<Arc<Done>>,
}
impl Done {
    pub fn new(outer: Option<Arc<Done>>) -> Arc<Done> {
        Arc::new(Done { block: AtomicUsize::new(0), _outer: outer })
    }
    pub fn set(&self, block: usize) {
        self.block.store(block, Ordering::Release);
    }
}
impl Drop for Done {
    fn drop(&mut self) {
        extern "C" fn run(block: *mut c_void) {
            obuntu_abi_foundation::support::call(block, &[]);
            obuntu_abi_objc::blocks::block_release(block);
        }
        let block = self.block.load(Ordering::Acquire);
        if block >= 0x1000 {
            obuntu_abi_darwin::sync::dispatch_async_f(obuntu_abi_darwin::sync::dispatch_get_main_queue(), block as *mut c_void, run);
        }
    }
}

/// How a value goes from one to another.
#[derive(Clone, Debug)]
enum Course {
    Basic { from: Option<AnimValue>, to: Option<AnimValue>, by: Option<AnimValue> },
    Spring { from: Option<AnimValue>, to: Option<AnimValue>, by: Option<AnimValue>, spring: crate::ca_animation::CASpringAnimation },
    Frames { values: Vec<AnimValue>, times: Vec<f64>, curves: Vec<CAMediaTimingFunction>, mode: String },
    Group(Vec<Move>),
    Nothing,
}
#[derive(Clone, Debug)]
struct Move {
    base: CAAnimation,
    key_path: String,
    additive: bool,
    course: Course,
}
struct Running {
    key: String,
    /// The app's animation object, kept.
    object: usize,
    moves: Move,
    start: f64,
    told: bool,
    ended: bool,
    done: Option<Arc<Done>>,
}
fn running() -> &'static Mutex<HashMap<usize, Vec<Running>>> {
    static R: OnceLock<Mutex<HashMap<usize, Vec<Running>>>> = OnceLock::new();
    R.get_or_init(Default::default)
}
static ANY: AtomicBool = AtomicBool::new(false);

fn read(anim: usize, usual: f64) -> Option<Move> {
    let kind = animation_state_snapshot(anim as *const c_void)?;
    let mut base = kind.base().clone();
    if base.duration <= 0.0 || props::load(anim as Id, "durationSet") == 0 && base.duration == CAAnimation::default().duration {
        base.duration = usual;
    }
    if let ObjCAnimKind::Spring(s) = &kind {
        if props::load(anim as Id, "durationSet") == 0 {
            base.duration = s.settling_duration();
        }
    }
    let raw = |v: &Option<AnimValue>, key: &str| match v {
        Some(AnimValue::RawObj(o)) => value_of(key, *o),
        v => v.clone(),
    };
    let additive = props::load(anim as Id, "additive") != 0;
    Some(match kind {
        ObjCAnimKind::Basic(b) => Move { course: Course::Basic { from: raw(&b.from_value, &b.key_path), to: raw(&b.to_value, &b.key_path), by: raw(&b.by_value, &b.key_path) }, key_path: b.key_path, base, additive },
        ObjCAnimKind::Spring(s) => {
            let b = &s.basic;
            let course = Course::Spring { from: raw(&b.from_value, &b.key_path), to: raw(&b.to_value, &b.key_path), by: raw(&b.by_value, &b.key_path), spring: s.clone() };
            Move { course, key_path: s.basic.key_path.clone(), base, additive }
        }
        ObjCAnimKind::Keyframe(k) => {
            let mut values: Vec<AnimValue> = k.values.iter().filter_map(|v| raw(&Some(v.clone()), &k.key_path)).collect();
            let mut mode = k.calculation_mode.clone();
            if k.path >= 0x1000 {
                values = along(unsafe { &*(k.path as *const CGPath) });
                if k.key_times.is_empty() && mode == "linear" {
                    mode = "paced".into();
                }
            }
            Move { course: Course::Frames { times: times(&values, &k.key_times, &mode), values, curves: k.timing_functions, mode }, key_path: k.key_path, base, additive }
        }
        ObjCAnimKind::Group(g) => Move { course: Course::Group(g.animations.iter().filter_map(|&a| read(a, base.duration)).collect()), key_path: String::new(), base, additive },
        ObjCAnimKind::Base(_) => Move { course: Course::Nothing, key_path: String::new(), base, additive },
    })
}
/// The points of a path, close enough together to go along it.
fn along(p: &CGPath) -> Vec<AnimValue> {
    p.flatten(24).into_iter().flat_map(|(mut pts, closed)| {
        if closed {
            pts.extend(pts.first().copied());
        }
        pts
    }).map(AnimValue::Point).collect()
}
/// When each value is reached.
fn times(values: &[AnimValue], given: &[f64], mode: &str) -> Vec<f64> {
    let n = values.len();
    // A discrete one holds each value until the next, so there is one more time than values.
    let discrete = mode == "discrete";
    if mode.contains("aced") && n > 1 {
        let far = |a: &AnimValue, b: &AnimValue| match (a, b) {
            (AnimValue::Point(a), AnimValue::Point(b)) => (a.x - b.x).hypot(a.y - b.y),
            (AnimValue::Scalar(a), AnimValue::Scalar(b)) => (a - b).abs(),
            _ => 1.0,
        };
        let steps: Vec<f64> = values.windows(2).map(|w| far(&w[0], &w[1])).collect();
        let whole: f64 = steps.iter().sum::<f64>().max(1e-9);
        let mut at = 0.0;
        return std::iter::once(0.0).chain(steps.iter().map(|s| {
            at += s;
            at / whole
        })).collect();
    }
    if given.len() >= n && n > 0 {
        return given.to_vec();
    }
    let of = if discrete { n } else { n.saturating_sub(1) }.max(1) as f64;
    (0..n + discrete as usize).map(|i| i as f64 / of).collect()
}

/// How far an animation is through one of its rounds; nothing when it does not show.
fn phase(b: &CAAnimation, since: f64) -> (Option<f64>, bool) {
    let length = b.duration.max(1e-6);
    let round = if b.autoreverses { 2.0 * length } else { length };
    let whole = match () {
        () if b.repeat_duration > 0.0 => b.repeat_duration,
        () if b.repeat_count > 0.0 => round * b.repeat_count as f64,
        () => round,
    };
    let t = since * b.speed as f64 + b.time_offset;
    let holds = |m: &str| b.fill_mode == m || b.fill_mode == "both";
    if t < 0.0 {
        return (holds("backwards").then_some(0.0), false);
    }
    let at = |t: f64| {
        let r = t % round;
        // The very end of a round is its end, not the start of the next.
        let r = if r < 1e-9 && t > 1e-9 { round } else { r };
        if r > length { (round - r) / length } else { r / length }
    };
    if t >= whole {
        return (holds("forwards").then(|| at(whole)), true);
    }
    (Some(at(t)), false)
}
fn between(from: &Option<AnimValue>, to: &Option<AnimValue>, by: &Option<AnimValue>, now: Option<AnimValue>, p: f64) -> Option<AnimValue> {
    let (a, b) = match (from, to, by) {
        (Some(f), Some(t), _) => (f.clone(), t.clone()),
        (Some(f), None, Some(b)) => (f.clone(), f.add_delta(b)),
        (None, Some(t), Some(b)) => (t.add_delta(&b.times(-1.0)), t.clone()),
        (Some(f), None, None) => (f.clone(), now?),
        (None, Some(t), None) => (now?, t.clone()),
        (None, None, Some(b)) => {
            let n = now?;
            let e = n.add_delta(b);
            (n, e)
        }
        (None, None, None) => return None,
    };
    Some(a.lerp(&b, p))
}
fn apply(m: &Move, since: f64, look: &mut Look) -> bool {
    let (at, over) = phase(&m.base, since);
    let Some(raw) = at else { return over };
    let eased = m.base.timing_function.evaluate(raw);
    let now = look.get(&m.key_path);
    let v = match &m.course {
        Course::Nothing => None,
        Course::Group(all) => {
            for x in all {
                // Those in a group begin with it, or so much later.
                apply(x, eased * m.base.duration - x.base.begin_time, look);
            }
            None
        }
        Course::Basic { from, to, by } => between(from, to, by, now.clone(), eased),
        Course::Spring { from, to, by, spring } => between(from, to, by, now.clone(), spring.evaluate_progress(raw * m.base.duration)),
        Course::Frames { values, times, curves, mode } => frame(values, times, curves, mode, eased),
    };
    if let Some(v) = v {
        let v = if m.additive { now.map_or(v.clone(), |n| n.add_delta(&v)) } else { v };
        look.put(&m.key_path, &v);
    }
    over
}
fn frame(values: &[AnimValue], times: &[f64], curves: &[CAMediaTimingFunction], mode: &str, t: f64) -> Option<AnimValue> {
    let n = values.len();
    if n < 2 {
        return values.first().cloned();
    }
    let i = times.partition_point(|&x| x <= t).saturating_sub(1);
    if mode == "discrete" {
        return values.get(i.min(n - 1)).cloned();
    }
    let i = i.min(n - 2);
    let long = (times[i + 1] - times[i]).max(1e-9);
    let mut p = ((t - times[i]) / long).clamp(0.0, 1.0);
    if let Some(c) = curves.get(i) {
        p = c.evaluate(p);
    }
    if mode.starts_with("cubic") {
        // A curve through all of them, with the slopes of their neighbours.
        let v = |k: isize| values[(k.clamp(0, n as isize - 1)) as usize].clone();
        let k = i as isize;
        let (p2, p3) = (p * p, p * p * p);
        let w = [-0.5 * p3 + p2 - 0.5 * p, 1.5 * p3 - 2.5 * p2 + 1.0, -1.5 * p3 + 2.0 * p2 + 0.5 * p, 0.5 * p3 - 0.5 * p2];
        let mut sum = v(k - 1).times(w[0]);
        for (j, w) in w.iter().enumerate().skip(1) {
            sum = sum.add_delta(&v(k - 1 + j as isize).times(*w));
        }
        return Some(sum);
    }
    Some(values[i].lerp(&values[i + 1], p))
}

pub(crate) fn add(layer: usize, anim: usize, key: String) {
    let tx = crate::ca_animation::CATransaction::animation_duration();
    let Some(moves) = read(anim, if tx > 0.0 { tx } else { 0.25 }) else { return };
    let now = local_time(layer, CACurrentMediaTime());
    let start = if moves.base.begin_time > 0.0 { moves.base.begin_time } else { now };
    obuntu_abi_objc::dispatch::objc_retain(anim as *mut c_void);
    begin(layer, Running { key, object: anim, moves, start, told: false, ended: false, done: crate::ca_animation::CATransaction::done() });
}
fn begin(layer: usize, r: Running) {
    let old: Vec<Running> = {
        let mut all = running().lock().unwrap();
        let list = all.entry(layer).or_default();
        // One with the same name takes the place of the other.
        let (gone, kept) = std::mem::take(list).into_iter().partition(|x| x.key == r.key);
        *list = kept;
        list.push(r);
        gone
    };
    ANY.store(true, Ordering::Release);
    crate::ca_layers::mark_layer_tree_dirty();
    old.into_iter().for_each(|r| end(r, false));
    keep_going();
}
/// When the window system last took the animations further, by its own clock.
static PUMPED: AtomicU64 = AtomicU64::new(0);
static TICKING: AtomicBool = AtomicBool::new(false);
/// Has the animations go on in a process without windows, such as one that draws for another:
/// the main queue takes them further and hands over what is drawn.
fn keep_going() {
    extern "C" fn step(_: *mut c_void) {
        TICKING.store(false, Ordering::Release);
        if pumped_lately() {
            return;
        }
        if advance() {
            crate::ca_context::publish_all_ca_contexts();
            keep_going();
        }
    }
    fn pumped_lately() -> bool {
        CACurrentMediaTime() - f64::from_bits(PUMPED.load(Ordering::Acquire)) < 0.25
    }
    const FRAME_NS: i64 = 16_666_667;
    if !pumped_lately() && !TICKING.swap(true, Ordering::AcqRel) {
        let when = obuntu_abi_darwin::sync::dispatch_time(0, FRAME_NS);
        obuntu_abi_darwin::sync::dispatch_after_f(when, obuntu_abi_darwin::sync::dispatch_get_main_queue(), std::ptr::null_mut(), step);
    }
}
/// Tells the animation's delegate, and lets go of it.
fn end(r: Running, finished: bool) {
    if r.object != 0 {
        let d = send(r.object as Id, "delegate", &[]);
        if !r.ended && obuntu_abi_foundation::support::responds(d, "animationDidStop:finished:") {
            send(d, "animationDidStop:finished:", &[r.object, finished as usize]);
        }
        obuntu_abi_objc::dispatch::objc_release(r.object as *mut c_void);
    }
}
pub(crate) fn remove(layer: usize, key: Option<&str>) {
    let gone: Vec<Running> = {
        let mut all = running().lock().unwrap();
        let Some(list) = all.get_mut(&layer) else { return };
        let (gone, kept) = std::mem::take(list).into_iter().partition(|x| key.is_none_or(|k| k == x.key));
        *list = kept;
        if list.is_empty() {
            all.remove(&layer);
        }
        gone
    };
    crate::ca_layers::mark_layer_tree_dirty();
    gone.into_iter().for_each(|r| end(r, false));
}
pub(crate) fn keys(layer: usize) -> Vec<String> {
    running().lock().unwrap().get(&layer).map(|l| l.iter().map(|r| r.key.clone()).collect()).unwrap_or_default()
}
/// Lets go of what a layer that is no more had, without telling anyone.
pub(crate) fn forget(layer: usize) {
    let gone = running().lock().unwrap().remove(&layer);
    for r in gone.into_iter().flatten().filter(|r| r.object != 0) {
        obuntu_abi_objc::dispatch::objc_release(r.object as *mut c_void);
    }
}
/// The time of a layer, which may be slower than that of the one it is in, or stand still.
fn local_time(layer: usize, now: f64) -> f64 {
    let Some(st) = layer_state_snapshot(layer as *const c_void) else { return now };
    let outer = if st.superlayer != 0 { local_time(st.superlayer, now) } else { now };
    own_time(layer, outer)
}
fn own_time(layer: usize, outer: f64) -> f64 {
    let at = |k: &'static str, usual: f64| f64::from_bits(props::load_or(layer as Id, k, usual.to_bits()));
    (outer - at("beginTime", 0.0)) * at("speed", 1.0) + at("timeOffset", 0.0)
}
pub(crate) fn convert_time(t: f64, from: usize, to: usize) -> f64 {
    // Each is a straight line of the time of all, so two points of it tell how it goes.
    let line = |l: usize| if l == 0 { (0.0, 1.0) } else { (local_time(l, 0.0), local_time(l, 1.0) - local_time(l, 0.0)) };
    let ((a, s), (b, r)) = (line(from), line(to));
    let all = if s.abs() < 1e-12 { t } else { (t - a) / s };
    b + r * all
}

/// Goes on with the animations; true while any run, so that they are painted again.
/// Whether any layer is moving.
pub fn is_moving() -> bool {
    ANY.load(Ordering::Acquire)
}
pub fn run_animations() -> bool {
    PUMPED.store(CACurrentMediaTime().to_bits(), Ordering::Release);
    advance()
}
fn advance() -> bool {
    if !ANY.load(Ordering::Acquire) {
        return false;
    }
    let now = CACurrentMediaTime();
    let layers: Vec<usize> = running().lock().unwrap().keys().copied().collect();
    let mut started = Vec::new();
    let mut ended = Vec::new();
    let mut moving = false;
    for l in layers {
        let t = local_time(l, now);
        let mut all = running().lock().unwrap();
        let Some(list) = all.get_mut(&l) else { continue };
        let mut i = 0;
        while i < list.len() {
            let r = &mut list[i];
            let since = t - r.start;
            if !r.told && since >= 0.0 {
                r.told = true;
                if r.object != 0 {
                    obuntu_abi_objc::dispatch::objc_retain(r.object as *mut c_void);
                    started.push(r.object);
                }
            }
            let over = phase(&r.moves.base, since).1;
            if over && !r.ended {
                if r.moves.base.removed_on_completion {
                    ended.push(list.remove(i));
                    continue;
                }
                // It stays, but is done.
                obuntu_abi_objc::dispatch::objc_retain(r.object as *mut c_void);
                ended.push(Running { key: String::new(), object: r.object, moves: r.moves.clone(), start: 0.0, told: true, ended: false, done: r.done.take() });
                r.ended = true;
            }
            moving |= !over;
            i += 1;
        }
        if list.is_empty() {
            all.remove(&l);
        }
    }
    for a in started {
        let d = send(a as Id, "delegate", &[]);
        if obuntu_abi_foundation::support::responds(d, "animationDidStart:") {
            send(d, "animationDidStart:", &[a]);
        }
        obuntu_abi_objc::dispatch::objc_release(a as *mut c_void);
    }
    let changed = moving || !ended.is_empty();
    ended.into_iter().for_each(|r| end(r, true));
    if !moving && running().lock().unwrap().values().flatten().all(|r| r.ended) {
        ANY.store(!running().lock().unwrap().is_empty() && changed, Ordering::Release);
    }
    if changed {
        crate::ca_layers::mark_layer_tree_dirty();
    }
    changed
}
/// A layer's values as they are now, and its time.
fn look_at(id: usize, outer: f64) -> Option<(Look, f64)> {
    let mut look = model(id)?;
    let now = own_time(id, outer);
    if ANY.load(Ordering::Acquire) || running().lock().is_ok_and(|r| r.contains_key(&id)) {
        let moves: Vec<(Move, f64)> = running().lock().unwrap().get(&id).map(|l| l.iter().map(|r| (r.moves.clone(), r.start)).collect()).unwrap_or_default();
        for (m, start) in &moves {
            apply(m, now - start, &mut look);
        }
    }
    Some((look, now))
}
pub(crate) fn is_animated(id: usize) -> bool {
    running().lock().unwrap().contains_key(&id)
}
pub(crate) fn look_now(id: usize) -> Option<Look> {
    let _still = crate::ca_more::Drawing::begin();
    let st = layer_state_snapshot(id as *const c_void)?;
    let outer = if st.superlayer != 0 { local_time(st.superlayer, CACurrentMediaTime()) } else { CACurrentMediaTime() };
    look_at(id, outer).map(|l| l.0)
}

/// Makes a change to a layer, and lets it be seen on its way there: a layer that is not a
/// view's own moves to what it is told to be.
pub(crate) fn implicitly(id: usize, key: &str, change: impl FnOnce()) {
    let before = if goes_by_itself(id, key) { look_now(id).and_then(|mut l| l.get(key)) } else { None };
    change();
    let Some(from) = before else { return };
    let tx = crate::ca_animation::CATransaction::animation_duration();
    let same = model(id).and_then(|mut l| l.get(key)).is_none_or(|to| to == from);
    if same || tx <= 0.0 {
        return;
    }
    let base = CAAnimation { duration: tx, timing_function: crate::ca_animation::CATransaction::animation_timing_function().unwrap_or_default(), ..CAAnimation::default() };
    let moves = Move { base, key_path: key.to_owned(), additive: false, course: Course::Basic { from: Some(from), to: None, by: None } };
    let start = local_time(id, CACurrentMediaTime());
    begin(id, Running { key: key.to_owned(), object: 0, moves, start, told: true, ended: false, done: crate::ca_animation::CATransaction::done() });
}
fn painted() -> &'static Mutex<std::collections::HashSet<usize>> {
    static P: OnceLock<Mutex<std::collections::HashSet<usize>>> = OnceLock::new();
    P.get_or_init(Default::default)
}
pub(crate) fn was_never_painted(id: usize) {
    painted().lock().unwrap().remove(&id);
}
fn goes_by_itself(id: usize, key: &str) -> bool {
    if crate::ca_animation::CATransaction::disable_actions() || !painted().lock().unwrap().contains(&id) {
        return false;
    }
    let Some(st) = layer_state_snapshot(id as *const c_void) else { return false };
    if st.superlayer == 0 {
        return false;
    }
    // The app may have something of its own in mind for it, or nothing.
    let action = send(id as Id, "actionForKey:", &[obuntu_abi_foundation::support::text(last_whole(key)) as usize]);
    if action.is_null() || is_a(action, "NSNull") {
        return false;
    }
    if is_a(action, "_ObuntuUsualAction") {
        return true;
    }
    if is_a(action, "CAAnimation") {
        // What it goes from is where it is now, unless it says so itself.
        send(id as Id, "addAnimation:forKey:", &[action as usize, obuntu_abi_foundation::support::text(key) as usize]);
    } else if obuntu_abi_foundation::support::responds(action, "runActionForKey:object:arguments:") {
        send(action, "runActionForKey:object:arguments:", &[obuntu_abi_foundation::support::text(key) as usize, id, 0]);
    }
    false
}
fn last_whole(key: &str) -> &str {
    key.split('.').next().unwrap_or(key)
}

// ---------------------------------------------------------------- Painting

fn affine(t: &CATransform3D, w: f64, h: f64) -> CGAffineTransform {
    // Three corners say how it lies, seen from in front.
    let at = |x: f64, y: f64| t.transform_point3(x, y, 0.0);
    let (w, h) = (w.max(1.0), h.max(1.0));
    let (x0, y0, _) = at(-w * 0.5, -h * 0.5);
    let (x1, y1, _) = at(w * 0.5, -h * 0.5);
    let (x2, y2, _) = at(-w * 0.5, h * 0.5);
    let m = CGAffineTransform { a: (x1 - x0) / w, b: (y1 - y0) / w, c: (x2 - x0) / h, d: (y2 - y0) / h, tx: 0.0, ty: 0.0 };
    CGAffineTransform { tx: x0 + m.a * w * 0.5 + m.c * h * 0.5, ty: y0 + m.b * w * 0.5 + m.d * h * 0.5, ..m }
}
/// The same with y counted the other way.
fn turned(m: CGAffineTransform) -> CGAffineTransform {
    CGAffineTransform { b: -m.b, c: -m.c, ty: -m.ty, ..m }
}
fn rounded(r: CGRect, radius: f64, corners: usize, up: bool) -> CGPath {
    let mut p = CGPath::new();
    let k = radius.min(r.size.width * 0.5).min(r.size.height * 0.5).max(0.0);
    let (x, y, w, h) = (r.origin.x, r.origin.y, r.size.width, r.size.height);
    // `CACornerMask`: the corners at the least y, then at the most; left before right.
    let round = |right: bool, foot: bool| {
        let most = foot != up;
        if k > 0.0 && corners & (1 << (right as usize + 2 * most as usize)) != 0 { k } else { 0.0 }
    };
    const BOW: f64 = 0.447_715_250_169_206_4;
    let (a, b, c, d) = (round(false, false), round(true, false), round(true, true), round(false, true));
    p.move_to(None, x + a, y);
    p.add_line_to(None, x + w - b, y);
    p.add_curve_to(None, x + w - b * BOW, y, x + w, y + b * BOW, x + w, y + b);
    p.add_line_to(None, x + w, y + h - c);
    p.add_curve_to(None, x + w, y + h - c * BOW, x + w - c * BOW, y + h, x + w - c, y + h);
    p.add_line_to(None, x + d, y + h);
    p.add_curve_to(None, x + d * BOW, y + h, x, y + h - d * BOW, x, y + h - d);
    p.add_line_to(None, x, y + a);
    p.add_curve_to(None, x, y + a * BOW, x + a * BOW, y, x + a, y);
    p.close_subpath();
    p
}
fn fill(ctx: &mut CGContext, p: &CGPath, color: [f32; 4]) {
    ctx.gstate.fill_color = color;
    ctx.begin_path();
    replay_path_into_context(ctx, p);
    ctx.fill_path();
}

/// How a layer sits in what it is in.
enum Seat {
    /// In a layer of a size, whose inside counts y up, with its bounds beginning at a point.
    In { size: CGSize, up: bool, from: CGPoint },
    /// By itself, or as a view's own: its box is given.
    Alone { size: Option<CGSize>, down: bool },
}
/// Draws what a view draws itself, or else (`true`) the views in it.
type Inside<'a> = Option<&'a mut dyn FnMut(&mut CGContext, bool)>;

/// Paints a layer and all in it at the top left of the context.
pub fn paint_tree(root: *const c_void, ctx: &mut CGContext) {
    let _still = crate::ca_more::Drawing::begin();
    paint(root as usize, ctx, Seat::Alone { size: None, down: false }, CACurrentMediaTime(), &mut None, 0);
}
/// Paints a view's layer over the view's box; `inside` draws the view and those in it.
pub fn paint_view_layer(layer: *const c_void, ctx: &mut CGContext, size: CGSize, down: bool, inside: &mut dyn FnMut(&mut CGContext, bool)) {
    let _still = crate::ca_more::Drawing::begin();
    paint(layer as usize, ctx, Seat::Alone { size: Some(size), down }, CACurrentMediaTime(), &mut Some(inside), 0);
}

fn paint(id: usize, ctx: &mut CGContext, seat: Seat, outer: f64, inside: &mut Inside<'_>, depth: usize) {
    const DEEPEST: usize = 128;
    if depth > DEEPEST {
        return;
    }
    if let Some(st) = layer_state_snapshot(id as *const c_void) {
        crate::ca_more::ready(id, &st);
    }
    let Some((look, now)) = look_at(id, outer) else {
        if let Some(f) = inside {
            f(ctx, false);
            f(ctx, true);
        }
        return;
    };
    let st = &look.st;
    painted().lock().unwrap().insert(id);
    if st.hidden || st.opacity <= 0.0 {
        return;
    }
    let mut size = st.bounds.size;
    ctx.save_gstate();
    // What is inside counts y up if this layer's surroundings do, or down where it turns them.
    let up = match seat {
        Seat::Alone { size: given, down } => {
            // A layer nobody gave a size cannot say where its foot is, so what is in it is
            // placed from the top; browsers' outermost layers are like that.
            let bare = given.is_none() && size.height <= 0.0;
            if let Some(g) = given {
                size = g;
            } else {
                ctx.translate_ctm(st.frame.origin.x, st.frame.origin.y);
            }
            let m = turned_for(affine(&st.transform, size.width, size.height), !(down || bare));
            if !is_plain(&m) {
                let (ax, ay) = (size.width * st.anchor_point.x, size.height * st.anchor_point.y);
                ctx.translate_ctm(ax, ay);
                ctx.concat_ctm(m);
                ctx.translate_ctm(-ax, -ay);
            }
            !bare && !down != st.geometry_flipped
        }
        Seat::In { size: s, up, from } => {
            let (x, y) = (st.position.x - from.x, st.position.y - from.y);
            let y = if up { s.height - y } else { y };
            let ay = if up { 1.0 - st.anchor_point.y } else { st.anchor_point.y };
            ctx.translate_ctm(x, y);
            let m = turned_for(affine(&st.transform, size.width, size.height), up);
            if !is_plain(&m) {
                ctx.concat_ctm(m);
            }
            ctx.translate_ctm(-size.width * st.anchor_point.x, -size.height * ay);
            up != st.geometry_flipped
        }
    };
    let own = CGRect::new(0.0, 0.0, size.width, size.height);
    let corners = props::load_or(id as Id, "maskedCorners", 15) as usize;
    let mask = props::load(id as Id, "mask") as usize;
    let casts = st.shadow_opacity > 0.0 && !st.masks_to_bounds && look.shadow.is_some_and(|c| c[3] > 0.0);
    let sheet = st.opacity < 1.0 || casts || mask != 0;
    if casts {
        let mut color = look.shadow.unwrap_or([0.0, 0.0, 0.0, 1.0]);
        color[3] *= st.shadow_opacity.clamp(0.0, 1.0);
        let m = ctx.device_matrix();
        let (dx, dy) = (look.shadow_offset.width, if up { -look.shadow_offset.height } else { look.shadow_offset.height });
        // A layer's radius is how far the blur spreads, half of what a context's is.
        ctx.gstate.shadow = Some(Shadow { offset: (m.a * dx + m.c * dy, m.b * dx + m.d * dy), blur: 2.0 * st.shadow_radius * ctx.scale(), color });
    }
    if sheet {
        ctx.gstate.alpha *= st.opacity;
        ctx.begin_layer();
    }
    if mask != 0 {
        clip_to_layer(ctx, mask, size, up, st.bounds.origin, now, depth);
    }
    if let Some(c) = look.background.filter(|c| c[3] > 0.0) {
        // Under a solid border it stops short of the edge, where it would show through.
        let w = if look.border.is_some_and(|b| b[3] >= 1.0) { st.border_width * 0.5 } else { 0.0 };
        let r = CGRect::new(w, w, (own.size.width - 2.0 * w).max(0.0), (own.size.height - 2.0 * w).max(0.0));
        if st.corner_radius > 0.01 {
            fill(ctx, &rounded(r, (st.corner_radius - w).max(0.0), corners, up), c);
        } else {
            ctx.gstate.fill_color = c;
            ctx.fill_rect(r);
        }
    }
    ctx.save_gstate();
    if st.masks_to_bounds {
        if st.corner_radius > 0.01 {
            ctx.begin_path();
            replay_path_into_context(ctx, &rounded(own, st.corner_radius, corners, up));
            ctx.clip_current_path(FillRule::NonZero);
        } else {
            ctx.clip_to_rect(own);
        }
    }
    ctx.save_gstate();
    contents(id, st, ctx, own, up);
    ctx.restore_gstate();
    if st.context_id != 0 {
        let _ = crate::ca_context::composite_remote_ca_context(st.context_id, ctx, own);
    }
    gradient(&look, ctx, own, up);
    shape(id, &look, ctx, own, up);
    words(st, look.ink, ctx, own);
    if let Some(f) = inside {
        f(ctx, false);
    }
    ctx.save_gstate();
    sublayers(id, st, ctx, own, up, now, depth);
    ctx.restore_gstate();
    if let Some(f) = inside {
        f(ctx, true);
    }
    ctx.restore_gstate();
    if let Some(c) = look.border.filter(|c| c[3] > 0.0 && st.border_width > 0.0) {
        let w = st.border_width;
        // The line is inside of the edge.
        let line = CGRect::new(w * 0.5, w * 0.5, size.width - w, size.height - w);
        ctx.gstate.stroke_color = c;
        ctx.set_line_width(w);
        if st.corner_radius > 0.01 {
            ctx.begin_path();
            replay_path_into_context(ctx, &rounded(line, (st.corner_radius - w * 0.5).max(0.0), corners, up));
            ctx.stroke_path();
        } else {
            ctx.stroke_rect(line);
        }
    }
    if sheet {
        ctx.end_layer();
    }
    ctx.restore_gstate();
}
fn turned_for(m: CGAffineTransform, up: bool) -> CGAffineTransform {
    if up { turned(m) } else { m }
}
fn is_plain(m: &CGAffineTransform) -> bool {
    [m.a - 1.0, m.b, m.c, m.d - 1.0, m.tx, m.ty].iter().all(|v| v.abs() < 1e-9) || ![m.a, m.b, m.c, m.d, m.tx, m.ty].iter().all(|v| v.is_finite())
}
/// Only what the mask's own picture covers is left to see.
fn clip_to_layer(ctx: &mut CGContext, mask: usize, size: CGSize, up: bool, from: CGPoint, now: f64, depth: usize) {
    let mut other = CGContext::new(ctx.width, ctx.height);
    other.gstate.ctm = ctx.gstate.ctm;
    other.base = ctx.base;
    paint(mask, &mut other, Seat::In { size, up, from }, now, &mut None, depth + 1);
    let shape = other.pixels().chunks_exact(4).map(|p| p[3]).collect();
    ctx.clip_to_coverage(shape);
}
fn sublayers(id: usize, st: &ObjCLayerState, ctx: &mut CGContext, own: CGRect, up: bool, now: f64, depth: usize) {
    if st.sublayers.is_empty() {
        return;
    }
    let m = turned_for(affine(&st.sublayer_transform, own.size.width, own.size.height), up);
    if !is_plain(&m) {
        let (ax, ay) = (own.size.width * st.anchor_point.x, own.size.height * if up { 1.0 - st.anchor_point.y } else { st.anchor_point.y });
        ctx.translate_ctm(ax, ay);
        ctx.concat_ctm(m);
        ctx.translate_ctm(-ax, -ay);
    }
    let mut order: Vec<(f64, usize)> = st.sublayers.iter().map(|&s| (layer_state_snapshot(s as *const c_void).map_or(0.0, |l| l.z_position), s)).collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0));
    let all = |ctx: &mut CGContext, now: f64| {
        for &(_, s) in &order {
            paint(s, ctx, Seat::In { size: own.size, up, from: st.bounds.origin }, now, &mut None, depth + 1);
        }
    };
    let copies = if is_a(id as Id, "CAReplicatorLayer") { props::load_or(id as Id, "instanceCount", 1).min(4096) } else { 1 };
    if copies == 1 && !is_a(id as Id, "CAReplicatorLayer") {
        return all(ctx, now);
    }
    // Each copy is moved, faded and held back once more than the one before.
    let real = |k: &'static str| f64::from_bits(props::load_or(id as Id, k, 0));
    let step = crate::ca_layers::replicator_step(id);
    let step = turned_for(affine(&step, own.size.width, own.size.height), up);
    let (middle_x, middle_y) = (own.size.width * 0.5, own.size.height * 0.5);
    ctx.save_gstate();
    for i in 0..copies {
        let alpha = (1.0 + real("instanceAlphaOffset") * i as f64).clamp(0.0, 1.0);
        ctx.save_gstate();
        ctx.gstate.alpha *= alpha as f32;
        if alpha < 1.0 {
            ctx.begin_layer();
        }
        all(ctx, now - real("instanceDelay") * i as f64);
        if alpha < 1.0 {
            ctx.end_layer();
        }
        ctx.restore_gstate();
        ctx.translate_ctm(middle_x, middle_y);
        ctx.concat_ctm(step);
        ctx.translate_ctm(-middle_x, -middle_y);
    }
    ctx.restore_gstate();
}

fn contents(id: usize, st: &ObjCLayerState, ctx: &mut CGContext, own: CGRect, up: bool) {
    if let Some(p) = crate::frames::last(id) {
        return ctx.draw_image(own, &p);
    }
    let Some((w, h)) = crate::ca_layers::contents_size(st.contents) else { return };
    let scale = st.contents_scale.max(0.01);
    let mut part = st.contents_rect;
    if up {
        // The part shown is told from the foot.
        part.origin.y = 1.0 - part.origin.y - part.size.height;
    }
    let natural = CGSize { width: w as f64 * part.size.width / scale, height: h as f64 * part.size.height / scale };
    if own.size.width <= 0.0 || own.size.height <= 0.0 {
        return contents_picture(st.contents, ctx, CGRect { size: natural, ..own }, part);
    }
    if string(props::load(id as Id, "magnificationFilter") as Id).is_some_and(|f| f == "nearest") {
        const NONE: i32 = 1;
        ctx.gstate.interpolation_quality = NONE;
    }
    let gravity = string(props::load(id as Id, "contentsGravity") as Id).unwrap_or_default();
    let center = props::load(id as Id, "contentsCenter") as usize;
    if center != 0 && matches!(gravity.as_str(), "" | "resize") {
        return stretched(st.contents, ctx, own, natural, crate::ca_layers::center_of(id), up);
    }
    let (sx, sy) = (own.size.width / natural.width.max(1e-9), own.size.height / natural.height.max(1e-9));
    let by = match gravity.as_str() {
        "" | "resize" => return contents_picture(st.contents, ctx, own, part),
        "resizeAspect" => sx.min(sy),
        "resizeAspectFill" => sx.max(sy),
        _ => 1.0,
    };
    let (iw, ih) = (natural.width * by, natural.height * by);
    let x = if gravity.ends_with("eft") { 0.0 } else if gravity.ends_with("ight") { own.size.width - iw } else { (own.size.width - iw) * 0.5 };
    let y = if gravity.starts_with("top") { 0.0 } else if gravity.starts_with("bottom") { own.size.height - ih } else { (own.size.height - ih) * 0.5 };
    contents_picture(st.contents, ctx, CGRect::new(x, y, iw, ih), part);
}
/// Nine parts: the corners as they are, the edges longer, the middle both ways.
fn stretched(contents: usize, ctx: &mut CGContext, own: CGRect, natural: CGSize, middle: CGRect, up: bool) {
    let y = if up { 1.0 - middle.origin.y - middle.size.height } else { middle.origin.y };
    let cut = |from: f64, long: f64, natural: f64, room: f64| {
        let (a, b) = (from * natural, (1.0 - from - long) * natural);
        let squeeze = if a + b > room { room / (a + b) } else { 1.0 };
        [(0.0, from, 0.0, a * squeeze), (from, long, a * squeeze, (room - (a + b) * squeeze).max(0.0)), (from + long, 1.0 - from - long, room - b * squeeze, b * squeeze)]
    };
    for (v, vh, dy, dh) in cut(y, middle.size.height, natural.height, own.size.height) {
        for (u, uw, dx, dw) in cut(middle.origin.x, middle.size.width, natural.width, own.size.width) {
            if uw > 0.0 && vh > 0.0 && dw > 0.0 && dh > 0.0 {
                contents_picture(contents, ctx, CGRect::new(dx, dy, dw, dh), CGRect::new(u, v, uw, vh));
            }
        }
    }
}
fn gradient(look: &Look, ctx: &mut CGContext, own: CGRect, up: bool) {
    if look.colors.is_empty() || own.size.width <= 0.0 || own.size.height <= 0.0 {
        return;
    }
    let n = look.colors.len();
    let stops: Vec<([f32; 4], f64)> = look.colors.iter().enumerate().map(|(i, &c)| (c, look.locations.get(i).copied().unwrap_or(i as f64 / (n - 1).max(1) as f64))).collect();
    let (w, h) = (own.size.width, own.size.height);
    let at = |p: CGPoint| CGPoint { x: p.x * w, y: if up { 1.0 - p.y } else { p.y } * h };
    let (a, b) = (at(look.st.start_point), at(look.st.end_point));
    ctx.save_gstate();
    ctx.begin_path();
    replay_path_into_context(ctx, &rounded(own, look.st.corner_radius, 15, up));
    ctx.clip_current_path(FillRule::NonZero);
    const BOTH_WAYS: u32 = 3;
    match look.st.gradient_type.as_str() {
        "radial" => {
            // The end is a corner of the box around the outermost ring.
            let (rx, ry) = ((b.x - a.x).abs().max(1e-6), (b.y - a.y).abs().max(1e-6));
            ctx.translate_ctm(a.x, a.y);
            ctx.scale_ctm(rx, ry);
            let middle = CGPoint { x: 0.0, y: 0.0 };
            ctx.draw_radial_stops((middle, 0.0), (middle, 1.0), &stops, BOTH_WAYS);
        }
        "conic" => {
            let from = (b.y - a.y).atan2(b.x - a.x);
            ctx.draw_conic_gradient(a, from, from + std::f64::consts::TAU, &stops);
        }
        _ => ctx.draw_linear_stops(a, b, &stops, BOTH_WAYS),
    }
    ctx.restore_gstate();
}
fn shape(id: usize, look: &Look, ctx: &mut CGContext, own: CGRect, up: bool) {
    let Some(p) = look.path.as_ref().filter(|p| !p.is_empty()) else { return };
    let mut path = CGPath::new();
    path.elements = p.to_vec();
    ctx.save_gstate();
    if up {
        ctx.translate_ctm(0.0, own.size.height);
        ctx.scale_ctm(1.0, -1.0);
    }
    ctx.translate_ctm(-look.st.bounds.origin.x, -look.st.bounds.origin.y);
    if let Some(c) = look.fill.filter(|c| c[3] > 0.0) {
        ctx.gstate.fill_color = c;
        ctx.begin_path();
        replay_path_into_context(ctx, &path);
        ctx.fill_path_with_rule(if look.st.fill_rule == "even-odd" { FillRule::EvenOdd } else { FillRule::NonZero });
    }
    if let Some(c) = look.stroke.filter(|c| c[3] > 0.0 && look.st.line_width > 0.0) {
        let (from, to) = (look.st.stroke_start.clamp(0.0, 1.0), look.st.stroke_end.clamp(0.0, 1.0));
        let line = if from <= 0.0 && to >= 1.0 { path } else { trimmed(&path, from, to) };
        ctx.gstate.stroke_color = c;
        ctx.set_line_width(look.st.line_width);
        ctx.gstate.miter_limit = look.st.miter_limit;
        let which = |s: &str, names: [&str; 3]| names.iter().position(|n| *n == s).unwrap_or(0) as i32;
        ctx.gstate.line_cap = which(&look.st.line_cap, ["butt", "round", "square"]);
        ctx.gstate.line_join = which(&look.st.line_join, ["miter", "round", "bevel"]);
        let dashes: Vec<f64> = list(props::load(id as Id, "lineDashPattern") as Id).iter().map(|&n| asks_real(n, "doubleValue")).collect();
        if dashes.iter().sum::<f64>() > 0.0 {
            let phase = f64::from_bits(props::load_or(id as Id, "lineDashPhase", 0)) + look.dash_phase;
            ctx.gstate.dash = Some(Arc::new((dashes, phase)));
        }
        ctx.begin_path();
        replay_path_into_context(ctx, &line);
        ctx.stroke_path();
    }
    ctx.restore_gstate();
}
/// The part of a path between two shares of its length.
fn trimmed(p: &CGPath, from: f64, to: f64) -> CGPath {
    let lines: Vec<Vec<CGPoint>> = p
        .flatten(24)
        .into_iter()
        .map(|(mut pts, closed)| {
            if closed {
                pts.extend(pts.first().copied());
            }
            pts
        })
        .collect();
    let far = |w: &[CGPoint]| (w[1].x - w[0].x).hypot(w[1].y - w[0].y);
    let whole: f64 = lines.iter().flat_map(|l| l.windows(2)).map(far).sum();
    let (from, to) = (from * whole, to * whole);
    let mut out = CGPath::new();
    let mut at = 0.0;
    for l in &lines {
        let mut open = false;
        for w in l.windows(2) {
            let d = far(w);
            let (a, b) = ((from - at).max(0.0), (to - at).min(d));
            if d > 0.0 && a < b {
                let on = |t: f64| (w[0].x + (w[1].x - w[0].x) * t / d, w[0].y + (w[1].y - w[0].y) * t / d);
                if !open {
                    let (x, y) = on(a);
                    out.move_to(None, x, y);
                    open = true;
                }
                let (x, y) = on(b);
                out.add_line_to(None, x, y);
            }
            at += d;
        }
    }
    out
}

/// Turns an attributed string into text with its looks; given by the framework that knows them.
pub static RICH: OnceLock<fn(Id) -> Rich> = OnceLock::new();
/// The font a font object stands for, likewise.
pub static FONT: OnceLock<fn(Id) -> CTFont> = OnceLock::new();

fn words(st: &ObjCLayerState, ink: Option<[f32; 4]>, ctx: &mut CGContext, own: CGRect) {
    if st.text_string.is_empty() && st.text_string_obj == 0 {
        return;
    }
    let o = st.text_string_obj as Id;
    let breaks = match st.truncation_mode.as_str() {
        "start" => Breaks::Head,
        "end" => Breaks::Tail,
        "middle" => Breaks::Middle,
        _ if st.wrapped => Breaks::Words,
        _ => Breaks::Clip,
    };
    let align = match st.alignment_mode.as_str() {
        "left" => Align::Left,
        "right" => Align::Right,
        "center" => Align::Center,
        "justified" => Align::Justified,
        _ => Align::Natural,
    };
    let rich = match RICH.get().filter(|_| obuntu_abi_objc::runtime::is_objc_object(o) && is_a(o, "NSAttributedString")) {
        Some(f) => f(o),
        None => {
            let f = st.text_font;
            let font = if f < 0x1000 {
                CTFont::new("Helvetica", st.font_size)
            } else if obuntu_abi_objc::runtime::is_objc_object(f as Id) && is_a(f as Id, "NSString") {
                CTFont::new(&string(f as Id).unwrap_or_default(), st.font_size)
            } else {
                let known = FONT.get().filter(|_| obuntu_abi_objc::runtime::is_objc_object(f as Id)).map(|g| g(f as Id));
                known.map_or_else(|| CTFont::new("Helvetica", st.font_size), |k| CTFont { size_pt: st.font_size, ..k })
            };
            Rich::plain(st.text_string.clone(), Style::new(font, ink), Paragraph { align, breaks, ..Paragraph::default() })
        }
    };
    // Only a layer that wraps goes on with a second line.
    let whole = layout(&rich, if own.size.width > 0.0 { own.size.width } else { f64::INFINITY }, if st.wrapped { 0 } else { 1 });
    whole.draw(&rich, ctx, 0.0, 0.0, true);
}

/// Whether part of a picture is drawn as it is, dot for dot.
pub(crate) fn crop(img: &CGImage, part: CGRect) -> Option<CGImage> {
    let (w, h) = (img.width as f64, img.height as f64);
    let (x0, y0) = ((part.origin.x * w).round().clamp(0.0, w) as usize, (part.origin.y * h).round().clamp(0.0, h) as usize);
    let (x1, y1) = (((part.origin.x + part.size.width) * w).round().clamp(0.0, w) as usize, ((part.origin.y + part.size.height) * h).round().clamp(0.0, h) as usize);
    if (x0, y0, x1, y1) == (0, 0, img.width as usize, img.height as usize) || x1 <= x0 || y1 <= y0 {
        return None;
    }
    let row = img.width as usize * 4;
    let rgba = (y0..y1).flat_map(|y| img.rgba[y * row + x0 * 4..y * row + x1 * 4].iter().copied()).collect();
    Some(CGImage { width: (x1 - x0) as u32, height: (y1 - y0) as u32, rgba })
}

// ---------------------------------------------------------------- Where things are

/// A point of a layer's inside, in the inside of the one it is in; and the other way.
fn outward(st: &ObjCLayerState, p: CGPoint) -> CGPoint {
    let (w, h) = (st.bounds.size.width, st.bounds.size.height);
    let (x, mut y) = (p.x - st.bounds.origin.x, p.y - st.bounds.origin.y);
    if st.geometry_flipped {
        y = h - y;
    }
    let q = affine(&st.transform, w, h).apply_point(CGPoint { x: x - w * st.anchor_point.x, y: y - h * st.anchor_point.y });
    CGPoint { x: q.x + st.position.x, y: q.y + st.position.y }
}
fn inward(st: &ObjCLayerState, p: CGPoint) -> CGPoint {
    let (w, h) = (st.bounds.size.width, st.bounds.size.height);
    let q = affine(&st.transform, w, h).invert().apply_point(CGPoint { x: p.x - st.position.x, y: p.y - st.position.y });
    let (x, mut y) = (q.x + w * st.anchor_point.x, q.y + h * st.anchor_point.y);
    if st.geometry_flipped {
        y = h - y;
    }
    CGPoint { x: x + st.bounds.origin.x, y: y + st.bounds.origin.y }
}
fn chain(mut id: usize) -> Vec<(usize, ObjCLayerState)> {
    let mut out = Vec::new();
    while id != 0 && out.len() < 256 {
        let Some(st) = layer_state_snapshot(id as *const c_void) else { break };
        let up = st.superlayer;
        out.push((id, st));
        id = up;
    }
    out
}
pub(crate) fn convert(p: CGPoint, from: usize, to: usize) -> CGPoint {
    let (a, b) = (chain(from), chain(to));
    let meet = a.iter().map(|l| l.0).find(|l| b.iter().any(|m| m.0 == *l));
    let p = a.iter().take_while(|l| Some(l.0) != meet).fold(p, |p, l| outward(&l.1, p));
    let down: Vec<_> = b.iter().take_while(|l| Some(l.0) != meet).collect();
    down.into_iter().rev().fold(p, |p, l| inward(&l.1, p))
}
/// A message with a point.
fn with_point(id: usize, m: &str, p: CGPoint) -> u64 {
    let sel = obuntu_abi_objc::selector::intern_sel(m);
    let f = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(id as *const c_void), sel) as usize;
    if f == 0 { 0 } else { obuntu_abi_darwin::guest_call::call_c_fp(f, &[id as u64, sel as u64], &[p.x, p.y]) }
}
/// The deepest layer at a point of the one that `id` is in.
pub(crate) fn hit(id: usize, p: CGPoint) -> usize {
    let _still = crate::ca_more::Drawing::begin();
    let Some(st) = layer_state_snapshot(id as *const c_void) else { return 0 };
    if st.hidden || st.opacity <= 0.0 {
        return 0;
    }
    let q = inward(&st, p);
    let b = st.bounds;
    let inside = q.x >= b.origin.x && q.y >= b.origin.y && q.x < b.origin.x + b.size.width && q.y < b.origin.y + b.size.height;
    if st.masks_to_bounds && !inside {
        return 0;
    }
    let mut order: Vec<(f64, usize)> = st.sublayers.iter().map(|&s| (layer_state_snapshot(s as *const c_void).map_or(0.0, |l| l.z_position), s)).collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, s) in order.into_iter().rev() {
        let h = with_point(s, "hitTest:", q) as usize;
        if h != 0 {
            return h;
        }
    }
    if with_point(id, "containsPoint:", q) & 0xff != 0 { id } else { 0 }
}
