//! `SwiftUI` framework built on top of Obuntu's AppKit (`NSView`, `NSWindow`,
//! `NSTextField`, `NSButton`, `NSImageView`, `NSViewController`), CoreGraphics
//! (`CGPath`, `CGColor`, `CGRect`, `CGSize`, `CGPoint`), and QuartzCore (`CALayer`).
//!
//! Provides:
//! - Real `NSHostingView` (NSView subclass) and `NSHostingController`
//!   (NSViewController subclass) that materialize SwiftUI `UiNode` trees into
//!   native AppKit view hierarchies with CoreGraphics/QuartzCore styling.
//! - Real `SwiftUI.Path` backed by CoreGraphics `CGMutablePath` (`roundedRect`,
//!   `cgPath`).
//! - Core SwiftUI primitives & value types (`View`, `ViewModifier`, `Text`,
//!   `Color`, `Font`, `Image`, `VStack`, `HStack`, `ZStack`, `Spacer`,
//!   `EmptyView`, `TupleView`, `ModifiedContent`, `ProgressView`, `EdgeInsets`,
//!   `Alignment`, `HorizontalAlignment`, `VerticalAlignment`,
//!   `RoundedCornerStyle`, `RectangleCornerRadii`, `EnvironmentValues`,
//!   `_FlexFrameLayout`, `_PaddingLayout`, `_FixedSizeLayout`).

#![allow(non_snake_case, dead_code)]

use super::abi::{self, rd64, wr64};
use super::{conformance, desc, generic, heap, keypath, metadata, stdlib};
use crate::frameworks::corefoundation::cf::bridge;
use crate::frameworks::coregraphics;
use crate::frameworks::objc;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

// ---------------------------------------------------------------- SwiftUI View Tree -> AppKit Hosting Engine

#[derive(Clone, Debug, PartialEq)]
pub enum FillSpec {
    Solid {
        rgba: (f64, f64, f64, f64),
        corner_radius: f64,
        circle: bool,
        blur_radius: f64,
    },
    RadialGradient {
        stops: Vec<(f64, f64, f64, f64, f64)>,
        center: (f64, f64),
        start_r: f64,
        end_r: f64,
        circle: bool,
    },
    LinearGradient {
        stops: Vec<(f64, f64, f64, f64, f64)>,
        start: (f64, f64),
        end: (f64, f64),
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum UiNode {
    Empty,
    Text {
        content: String,
        font_size: f64,
        color_rgba: Option<(f64, f64, f64, f64)>,
    },
    ColorFill(f64, f64, f64, f64),
    ShapeFill(FillSpec),
    Offset {
        dx: f64,
        dy: f64,
        child: Box<UiNode>,
    },
    Image(String),
    ImageObj(u64),
    Button {
        title: String,
        image_name: Option<String>,
        action_id: u64,
    },
    TextField {
        placeholder: String,
        binding_id: u64,
        secure: bool,
    },
    Toggle {
        label: String,
        binding_id: u64,
    },
    Progress {
        value: Option<f64>,
    },
    Scroll {
        child: Box<UiNode>,
    },
    Spacer,
    VStack {
        spacing: f64,
        alignment: u8,
        children: Vec<UiNode>,
    },
    HStack {
        spacing: f64,
        alignment: u8,
        children: Vec<UiNode>,
    },
    ZStack {
        align_h: u8,
        align_v: u8,
        children: Vec<UiNode>,
    },
    Padded {
        top: f64,
        leading: f64,
        bottom: f64,
        trailing: f64,
        child: Box<UiNode>,
    },
    Framed {
        width: Option<f64>,
        height: Option<f64>,
        child: Box<UiNode>,
    },
    /// `_FlexFrameLayout`: `frame(minWidth:idealWidth:maxWidth:minHeight:idealHeight:maxHeight:alignment:)`.
    FlexFramed {
        spec: FlexSpec,
        align_h: u8,
        align_v: u8,
        child: Box<UiNode>,
    },
    Background {
        rgba: (f64, f64, f64, f64),
        corner_radius: f64,
        child: Box<UiNode>,
    },
    Divider,
    NativeView(u64),
}

/// The six optional bounds of a flexible frame, in points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FlexSpec {
    pub min_w: Option<f64>,
    pub ideal_w: Option<f64>,
    pub max_w: Option<f64>,
    pub min_h: Option<f64>,
    pub ideal_h: Option<f64>,
    pub max_h: Option<f64>,
}

impl FlexSpec {
    /// Reads the bounds from `(bits, is_none)` word pairs, the order `_FlexFrameLayout` and
    /// `View.frame(minWidth:...)` take them in. Negative and NaN bounds are dropped as SwiftUI does
    /// (it logs "Invalid frame dimension" and ignores them).
    pub fn from_pairs(words: &[u64; 12]) -> FlexSpec {
        let pick = |i: usize| -> Option<f64> {
            if words[i * 2 + 1] & 1 != 0 {
                return None;
            }
            let v = f64::from_bits(words[i * 2]);
            (v >= 0.0).then_some(v)
        };
        FlexSpec { min_w: pick(0), ideal_w: pick(1), max_w: pick(2), min_h: pick(3), ideal_h: pick(4), max_h: pick(5) }
    }

    pub fn is_unconstrained(&self) -> bool {
        *self == FlexSpec::default()
    }

    /// Size proposed to the child: the parent's proposal clamped into `[min, max]`; an unbounded
    /// proposal falls back to the ideal size.
    pub fn propose(&self, avail_w: f64, avail_h: f64) -> (f64, f64) {
        fn axis(p: f64, mn: Option<f64>, ideal: Option<f64>, mx: Option<f64>) -> f64 {
            let mut v = if p.is_finite() { p } else { ideal.unwrap_or(p) };
            if let Some(m) = mx {
                v = v.min(m);
            }
            if let Some(m) = mn {
                v = v.max(m);
            }
            v
        }
        (axis(avail_w, self.min_w, self.ideal_w, self.max_w), axis(avail_h, self.min_h, self.ideal_h, self.max_h))
    }

    /// The frame's own size given the child's size and the parent's proposal (SwiftUI rule: the
    /// child's size, raised towards the proposal up to `max` and never below `min`).
    pub fn resolve(&self, child: (f64, f64), avail_w: f64, avail_h: f64) -> (f64, f64) {
        fn axis(c: f64, p: f64, mn: Option<f64>, mx: Option<f64>) -> f64 {
            let mut r = c;
            if let Some(m) = mn {
                r = m.max(r.min(p));
            }
            if let Some(m) = mx {
                r = m.min(r.max(p));
            }
            r
        }
        (axis(child.0, avail_w, self.min_w, self.max_w), axis(child.1, avail_h, self.min_h, self.max_h))
    }
}

/// Offset of a child of size `inner` in a box of size `outer` for alignment 0 (leading/top),
/// 1 (center) or 2 (trailing/bottom).
fn align_offset(align: u8, outer: f64, inner: f64) -> f64 {
    match align {
        0 => 0.0,
        2 => (outer - inner).max(0.0),
        _ => ((outer - inner) * 0.5).max(0.0),
    }
}

fn ui_node_store() -> &'static Mutex<HashMap<u64, UiNode>> {
    static M: OnceLock<Mutex<HashMap<u64, UiNode>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn next_ui_node_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0x5549_0000_0001);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub fn store_ui_node(node: UiNode) -> u64 {
    // Allocate a real retainable Swift heap box so compiled Swift code can safely
    // `swift_retain`/`swift_release` any `UiNode`-backed SwiftUI value (`AnyView`, `Button`, etc.).
    let id = super::swiftui_ext::alloc_immortal_box(0);
    ui_node_store().lock().unwrap().insert(id, node);
    id
}

pub fn load_ui_node(id: u64) -> Option<UiNode> {
    if id < 0x10000 || (id & 7) != 0 {
        return None;
    }
    ui_node_store().lock().unwrap().get(&id).cloned()
}

pub(crate) fn register_button_action(func: u64, ctx: u64) -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(100);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    button_actions().lock().unwrap().insert(id, (func, ctx));
    id
}

fn button_actions() -> &'static Mutex<HashMap<u64, (u64, u64)>> {
    static M: OnceLock<Mutex<HashMap<u64, (u64, u64)>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn button_target_map() -> &'static Mutex<HashMap<u64, u64>> {
    static M: OnceLock<Mutex<HashMap<u64, u64>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn fill_view_specs() -> &'static Mutex<HashMap<u64, FillSpec>> {
    static M: OnceLock<Mutex<HashMap<u64, FillSpec>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

extern "C" fn sui_fill_draw_rect(this: u64, _sel: u64, _dirty: coregraphics::cg::geom::CGRect) {
    let Some(spec) = fill_view_specs().lock().unwrap().get(&this).cloned() else { return };
    let ctx = crate::frameworks::appkit::graphics::current_cg();
    if ctx.is_null() {
        return;
    }
    let b = crate::frameworks::appkit::view::bounds(this);
    let r = coregraphics::cg::geom::CGRect {
        origin: coregraphics::cg::geom::CGPoint { x: 0.0, y: 0.0 },
        size: coregraphics::cg::geom::CGSize { width: b.size.width, height: b.size.height },
    };
    if r.size.width <= 0.0 || r.size.height <= 0.0 {
        return;
    }
    unsafe {
        use coregraphics::cg::geom::CGPoint;
        use coregraphics::cg::{color, context, path};
        context::CGContextSaveGState(ctx);
        match spec {
            FillSpec::Solid { rgba: (cr, cg, cb, ca), corner_radius, circle, blur_radius } => {
                if ca > 0.001 {
                    if circle && blur_radius > 2.0 {
                        let cx = r.size.width * 0.5;
                        let cy = r.size.height * 0.5;
                        let max_r = (r.size.width.min(r.size.height) * 0.5).max(1.0);
                        let space = color::CGColorSpaceCreateDeviceRGB();
                        let comps: [f64; 16] = [
                            cr, cg, cb, ca,
                            cr, cg, cb, ca * 0.6,
                            cr, cg, cb, ca * 0.2,
                            cr, cg, cb, 0.0,
                        ];
                        let locs: [f64; 4] = [0.0, 0.42, 0.72, 1.0];
                        let grad = context::CGGradientCreateWithColorComponents(space, comps.as_ptr(), locs.as_ptr(), 4);
                        if !grad.is_null() {
                            let pt = CGPoint { x: cx, y: cy };
                            context::CGContextDrawRadialGradient(ctx, grad, pt, 0.0, pt, max_r, 0);
                            context::CGGradientRelease(grad);
                        }
                        if !space.is_null() {
                            crate::frameworks::corefoundation::cf::release(space);
                        }
                    } else {
                        context::CGContextSetRGBFillColor(ctx, cr, cg, cb, ca);
                        if circle {
                            context::CGContextFillEllipseInRect(ctx, r);
                        } else if corner_radius > 0.5 {
                            let rad = corner_radius.min(r.size.width * 0.5).min(r.size.height * 0.5);
                            let p = path::CGPathCreateWithRoundedRect(r, rad, rad, std::ptr::null());
                            if !p.is_null() {
                                context::CGContextAddPath(ctx, p);
                                context::CGContextFillPath(ctx);
                                crate::frameworks::corefoundation::cf::release(p);
                            }
                        } else {
                            context::CGContextFillRect(ctx, r);
                        }
                    }
                }
            }
            FillSpec::RadialGradient { stops, center, start_r, end_r, circle } => {
                if !stops.is_empty() {
                    if circle {
                        let p = path::CGPathCreateWithEllipseInRect(r, std::ptr::null());
                        if !p.is_null() {
                            context::CGContextAddPath(ctx, p);
                            context::CGContextClip(ctx);
                            crate::frameworks::corefoundation::cf::release(p);
                        }
                    }
                    let mut comps = Vec::with_capacity(stops.len() * 4);
                    let mut locs = Vec::with_capacity(stops.len());
                    for &(sr, sg, sb, sa, loc) in &stops {
                        comps.extend_from_slice(&[sr, sg, sb, sa]);
                        locs.push(loc);
                    }
                    let space = color::CGColorSpaceCreateDeviceRGB();
                    let grad = context::CGGradientCreateWithColorComponents(space, comps.as_ptr(), locs.as_ptr(), stops.len());
                    if !grad.is_null() {
                        let pt = CGPoint {
                            x: center.0 * r.size.width,
                            y: center.1 * r.size.height,
                        };
                        let sr = if start_r.is_finite() && start_r >= 0.0 { start_r } else { 0.0 };
                        let er = if end_r.is_finite() && end_r > sr { end_r } else { r.size.width.max(r.size.height) * 0.5 };
                        context::CGContextDrawRadialGradient(ctx, grad, pt, sr, pt, er, 0);
                        context::CGGradientRelease(grad);
                    }
                    if !space.is_null() {
                        crate::frameworks::corefoundation::cf::release(space);
                    }
                }
            }
            FillSpec::LinearGradient { stops, start, end } => {
                if !stops.is_empty() {
                    let mut comps = Vec::with_capacity(stops.len() * 4);
                    let mut locs = Vec::with_capacity(stops.len());
                    for &(sr, sg, sb, sa, loc) in &stops {
                        comps.extend_from_slice(&[sr, sg, sb, sa]);
                        locs.push(loc);
                    }
                    let space = color::CGColorSpaceCreateDeviceRGB();
                    let grad = context::CGGradientCreateWithColorComponents(space, comps.as_ptr(), locs.as_ptr(), stops.len());
                    if !grad.is_null() {
                        let p0 = CGPoint { x: start.0 * r.size.width, y: start.1 * r.size.height };
                        let p1 = CGPoint { x: end.0 * r.size.width, y: end.1 * r.size.height };
                        context::CGContextDrawLinearGradient(ctx, grad, p0, p1, 3);
                        context::CGGradientRelease(grad);
                    }
                    if !space.is_null() {
                        crate::frameworks::corefoundation::cf::release(space);
                    }
                }
            }
        }
        context::CGContextRestoreGState(ctx);
    }
}

fn make_fill_view(parent_view: u64, spec: FillSpec, x: f64, y: f64, w: f64, h: f64) -> u64 {
    let cls = objc::class_by_name("ObuntuSwiftUIFillView");
    let use_cls = if cls != 0 { cls } else { objc::class_by_name("NSView") };
    if use_cls == 0 {
        return 0;
    }
    let v = unsafe { objc::msg_send(objc::msg_send(use_cls, "alloc", &[]), "init", &[]) };
    if v != 0 {
        fill_view_specs().lock().unwrap().insert(v, spec);
        set_view_frame(v, Rect { x, y, w, h });
        unsafe { objc::msg_send(parent_view, "addSubview:", &[v]) };
    }
    v
}

extern "C" fn sui_button_clicked(_this: u64, _sel: u64, sender: u64) {
    let action_id = button_target_map().lock().unwrap().get(&sender).copied().unwrap_or(0);
    if action_id == 0 {
        return;
    }
    let Some((func, ctx)) = button_actions().lock().unwrap().get(&action_id).copied() else {
        return;
    };
    if func >= 0x1000 {
        let mut sc = abi::SwiftCall { func, self_: ctx, ..Default::default() };
        abi::invoke(&mut sc);
    }
}

extern "C" fn hv_is_flipped(_this: u64, _sel: u64) -> u8 {
    1
}

extern "C" fn hv_set_frame_size(this: u64, _sel: u64, w: f64, h: f64) {
    // Call super setFrameSize:
    let ns_view = objc::class_by_name("NSView");
    if ns_view != 0 {
        let sel = objc::selector("setFrameSize:");
        let (imp, _) = objc::lookup_imp_and_types(ns_view, sel);
        if imp != 0 {
            let f: extern "C" fn(u64, u64, f64, f64) = unsafe { std::mem::transmute(imp) };
            f(this, sel, w, h);
        }
    }
    relayout_hosting_view(this, w, h);
}

fn relayout_hosting_view(hv: u64, w: f64, h: f64) {
    if hv == 0 || !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return;
    }
    let root = {
        let mut map = host_states().lock().unwrap();
        let Some(st) = map.get_mut(&hv) else { return };
        if (st.width - w).abs() < 0.5 && (st.height - h).abs() < 0.5 {
            return;
        }
        st.width = w;
        st.height = h;
        st.root.clone()
    };
    // Clear previous materialized subviews and re-materialize at the new frame size.
    let subs = crate::frameworks::appkit::view::subviews(hv);
    for sv in subs {
        unsafe { objc::msg_send(sv, "removeFromSuperview", &[]) };
    }
    materialize_into_nsview(hv, &root, 0.0, 0.0, w, h);
}

struct HostState {
    host_obj: u64,
    root: UiNode,
    width: f64,
    height: f64,
}

fn host_states() -> &'static Mutex<HashMap<u64, HostState>> {
    static M: OnceLock<Mutex<HashMap<u64, HostState>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

thread_local! {
    static ACTIVE_HOST: Cell<u64> = const { Cell::new(0) };
    static CURRENT_HOST_SIZE: Cell<(f64, f64)> = const { Cell::new((720.0, 440.0)) };
}

thread_local! {
    /// How many times each `(host, closure)` call site has been seen in the current evaluation
    /// pass, so a modifier inside `ForEach` keeps a separate identity per row.
    static PASS_ORDINALS: std::cell::RefCell<HashMap<(u64, u64), u64>> = std::cell::RefCell::new(HashMap::new());
}

/// Starts a root evaluation of a hosting view's tree.
fn begin_pass() {
    PASS_ORDINALS.with(|m| m.borrow_mut().clear());
}

/// Identity of a lifecycle call site in the current pass: `(host, closure, ordinal)`.
pub(crate) fn call_site(func: u64) -> (u64, u64, u64) {
    let host = ACTIVE_HOST.with(|c| c.get());
    let n = PASS_ORDINALS.with(|m| {
        let mut m = m.borrow_mut();
        let e = m.entry((host, func)).or_insert(0);
        *e += 1;
        *e - 1
    });
    (host, func, n)
}

pub(crate) fn current_host_size() -> (f64, f64) {
    CURRENT_HOST_SIZE.with(|c| c.get())
}

fn fired_lifecycle() -> &'static Mutex<HashSet<(u64, u64)>> {
    static M: OnceLock<Mutex<HashSet<(u64, u64)>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashSet::new()))
}

static RECOMPUTE_PENDING: AtomicBool = AtomicBool::new(false);
static IN_RECOMPUTE: AtomicBool = AtomicBool::new(false);
static HAS_ACTIVE_HOSTS: AtomicBool = AtomicBool::new(false);

fn is_exec_ptr(p: u64) -> bool {
    p >= 0x10000 && p < 0x0000_8000_0000_0000 && (p & 1) == 0
}

/// Defer a SwiftUI `.onAppear` closure `(func, ctx)` onto the main queue once per `(host, func)`.
pub(crate) fn fire_on_appear_once(func: u64, ctx: u64) {
    if !is_exec_ptr(func) {
        return;
    }
    let host = ACTIVE_HOST.with(|c| c.get());
    if !fired_lifecycle().lock().unwrap().insert((host, func)) {
        return;
    }
    if ctx >= 0x10000 && (ctx & 7) == 0 {
        heap::swift_retain(ctx);
    }
    if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
        eprintln!(
            "obuntu-mac: [sui] scheduling onAppear host={host:#x} fn={} ctx={ctx:#x}",
            crate::loader::describe_mac_only(func)
        );
    }
    crate::frameworks::dispatch::run_on_main(move || {
        let mut sc = abi::SwiftCall { func, self_: ctx, ..Default::default() };
        abi::invoke(&mut sc);
        if ctx >= 0x10000 && (ctx & 7) == 0 {
            heap::swift_release(ctx);
        }
        schedule_recompute_all();
    });
}

/// Spawn a SwiftUI `.task` async closure `(afp_or_fn, ctx)` once per `(host, afp_or_fn)`.
pub(crate) fn fire_task_once(afp_or_fn: u64, ctx: u64) {
    if !is_exec_ptr(afp_or_fn) {
        return;
    }
    let host = ACTIVE_HOST.with(|c| c.get());
    if !fired_lifecycle().lock().unwrap().insert((host, afp_or_fn)) {
        return;
    }
    if ctx >= 0x10000 && (ctx & 7) == 0 {
        heap::swift_retain(ctx);
    }
    if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
        eprintln!(
            "obuntu-mac: [sui] spawning .task host={host:#x} afp={} ctx={ctx:#x}",
            crate::loader::describe_mac_only(afp_or_fn)
        );
    }
    crate::frameworks::dispatch::run_on_main(move || {
        let created = super::concurrency::swift_task_create(
            0,
            0,
            metadata::empty_tuple(),
            afp_or_fn,
            ctx,
        );
        if created.task != 0 {
            heap::swift_release(created.task);
        }
    });
}

/// Schedule a coalesced main-thread re-evaluation of all active SwiftUI `NSHostingView`s
/// whenever `@Observable`, `@State`, `@Published`, or `Binding` state mutates.
pub fn schedule_recompute_all() {
    if !HAS_ACTIVE_HOSTS.load(Ordering::Relaxed) {
        return;
    }
    if RECOMPUTE_PENDING.swap(true, Ordering::AcqRel) {
        return;
    }
    crate::frameworks::dispatch::run_on_main(|| {
        recompute_all_hosts();
    });
}

pub fn recompute_all_hosts() {
    if IN_RECOMPUTE.swap(true, Ordering::AcqRel) {
        return;
    }
    RECOMPUTE_PENDING.store(false, Ordering::Release);
    let snapshot: Vec<(u64, u64, f64, f64, UiNode)> = host_states()
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, st)| st.host_obj != 0)
        .map(|(&hv, st)| (hv, st.host_obj, st.width, st.height, st.root.clone()))
        .collect();
    for (hv, host_obj, w, h, prev_root) in snapshot {
        let stored = stored_root_views()
            .lock()
            .unwrap()
            .get(&host_obj)
            .map(|s| (s.content_ty, s.buf));
        let Some((content_ty, buf)) = stored else { continue };
        if content_ty < 0x1000 || buf < 0x1000 {
            continue;
        }
        let prev_host = ACTIVE_HOST.with(|c| c.replace(host_obj));
        let prev_size = CURRENT_HOST_SIZE.with(|c| c.replace((w, h)));
        let node = super::observation::with_observation_tracking(
            || {
                begin_pass();
                if let Some(d) = std::env::var("OBUNTU_MAC_DUMP_VALUE").ok().and_then(|v| v.parse().ok()) {
                    super::mirror::debug_dump(buf, content_ty, d);
                }
                evaluate_view(content_ty, buf, 0)
            },
            || schedule_recompute_all(),
        );
        CURRENT_HOST_SIZE.with(|c| c.set(prev_size));
        ACTIVE_HOST.with(|c| c.set(prev_host));
        if node != prev_root {
            let subs = crate::frameworks::appkit::view::subviews(hv);
            for sv in subs {
                unsafe { objc::msg_send(sv, "removeFromSuperview", &[]) };
            }
            materialize_into_nsview(hv, &node, 0.0, 0.0, w, h);
            unsafe { objc::msg_send(hv, "setNeedsDisplay:", &[1]) };
            if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
                let nsub = crate::frameworks::appkit::view::subviews(hv).len();
                eprintln!(
                    "obuntu-mac: [sui] recomputed host={host_obj:#x} hv={hv:#x} ({w}x{h}) subviews={nsub} root={node:?}"
                );
            }
            if let Some(st) = host_states().lock().unwrap().get_mut(&hv) {
                st.root = node;
            }
        }
    }
    IN_RECOMPUTE.store(false, Ordering::Release);
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// Measure a `UiNode` inside `(avail_w, avail_h)`.
pub fn measure_node(node: &UiNode, avail_w: f64, avail_h: f64) -> (f64, f64) {
    match node {
        UiNode::Empty | UiNode::Spacer => (0.0, 0.0),
        UiNode::Text { content, font_size, .. } => {
            if content.is_empty() {
                return (0.0, 0.0);
            }
            let sz = if *font_size > 0.0 { *font_size } else { 13.0 };
            let cap_w = avail_w.max(40.0);
            let mut n_lines = 0usize;
            let mut max_w = 0.0f64;
            for line in content.lines() {
                let lw = line.chars().count() as f64 * sz * 0.60 + 8.0;
                let wrapped = (lw / cap_w).ceil().max(1.0) as usize;
                n_lines += wrapped;
                max_w = max_w.max(lw.min(cap_w));
            }
            if n_lines == 0 {
                n_lines = 1;
            }
            (max_w, n_lines as f64 * sz * 1.35 + 4.0)
        }
        UiNode::ColorFill(_, _, _, _) | UiNode::ShapeFill(_) => (avail_w.max(1.0), avail_h.max(1.0)),
        UiNode::Offset { child, .. } => measure_node(child, avail_w, avail_h),
        UiNode::Image(name) => {
            if !name.is_empty() {
                if let Some((iw, ih)) = lookup_image_point_size(name) {
                    return (iw.min(avail_w.max(16.0)), ih.min(avail_h.max(16.0)));
                }
            }
            (24.0, 24.0)
        }
        UiNode::ImageObj(img) => {
            if *img != 0 {
                let sz = nsimage_point_size(*img);
                if sz.0 > 0.0 && sz.1 > 0.0 {
                    return (sz.0.min(avail_w.max(16.0)), sz.1.min(avail_h.max(16.0)));
                }
            }
            (24.0, 24.0)
        }
        UiNode::Button { title, image_name, .. } => {
            let icon_w = if image_name.is_some() { 22.0 } else { 0.0 };
            let text_w = if title.is_empty() { 0.0 } else { title.chars().count() as f64 * 8.0 + 28.0 };
            let w = (text_w + icon_w).max(if title.is_empty() { 32.0 } else { 88.0 });
            (w.min(avail_w.max(32.0)), 32.0)
        }
        UiNode::TextField { .. } => (avail_w.min(280.0).max(160.0), 30.0),
        UiNode::Toggle { label, .. } => ((label.chars().count() as f64 * 7.5 + 32.0).max(80.0), 24.0),
        UiNode::Progress { .. } => (24.0, 24.0),
        UiNode::Scroll { child } => measure_node(child, avail_w, avail_h),
        UiNode::VStack { spacing, children, .. } => {
            let mut w = 0.0f64;
            let mut h = 0.0f64;
            let mut count = 0usize;
            for c in children {
                if matches!(c, UiNode::Empty) {
                    continue;
                }
                let (cw, ch) = measure_node(c, avail_w, avail_h);
                w = w.max(cw);
                h += ch + if count > 0 { *spacing } else { 0.0 };
                count += 1;
            }
            // A spacer takes every point the stack is offered along its axis.
            if avail_h.is_finite() && children.iter().any(|c| is_flex_spacer(c, true)) {
                h = h.max(avail_h);
            }
            (w, h)
        }
        UiNode::HStack { spacing, children, .. } => {
            let mut w = 0.0f64;
            let mut h = 0.0f64;
            let mut count = 0usize;
            for c in children {
                if matches!(c, UiNode::Empty) {
                    continue;
                }
                let (cw, ch) = if matches!(c, UiNode::ShapeFill(..) | UiNode::ColorFill(..)) {
                    (0.0, 1.0)
                } else if let UiNode::Framed { width: None, height: Some(fh), child } = c {
                    if matches!(child.as_ref(), UiNode::ShapeFill(..) | UiNode::ColorFill(..)) {
                        (0.0, *fh)
                    } else {
                        measure_node(c, avail_w, avail_h)
                    }
                } else {
                    measure_node(c, avail_w, avail_h)
                };
                w += cw + if count > 0 { *spacing } else { 0.0 };
                h = h.max(ch);
                count += 1;
            }
            if avail_w.is_finite() && children.iter().any(|c| is_flex_spacer(c, false)) {
                w = w.max(avail_w);
            }
            (w, h)
        }
        UiNode::ZStack { children, .. } => {
            let mut w = 0.0f64;
            let mut h = 0.0f64;
            for c in children {
                let (cw, ch) = measure_node(c, avail_w, avail_h);
                w = w.max(cw);
                h = h.max(ch);
            }
            (w, h)
        }
        UiNode::Padded { top, leading, bottom, trailing, child } => {
            let (cw, ch) = measure_node(child, (avail_w - leading - trailing).max(0.0), (avail_h - top - bottom).max(0.0));
            (cw + leading + trailing, ch + top + bottom)
        }
        UiNode::Framed { width, height, child } => {
            let req_w = width.map(|v| if v.is_infinite() { avail_w } else { v }).unwrap_or(avail_w);
            let req_h = height.map(|v| if v.is_infinite() { avail_h } else { v }).unwrap_or(avail_h);
            let (cw, ch) = measure_node(child, req_w, req_h);
            let out_w = match *width {
                Some(v) if v.is_infinite() => avail_w,
                Some(v) => v,
                None => cw,
            };
            let out_h = match *height {
                Some(v) if v.is_infinite() => avail_h,
                Some(v) => v,
                None => ch,
            };
            (out_w, out_h)
        }
        UiNode::FlexFramed { spec, child, .. } => {
            let (pw, ph) = spec.propose(avail_w, avail_h);
            let c = measure_node(child, pw, ph);
            spec.resolve(c, avail_w, avail_h)
        }
        UiNode::Background { child, .. } => measure_node(child, avail_w, avail_h),
        UiNode::Divider => (avail_w.max(1.0), 1.0),
        UiNode::NativeView(_) => (avail_w.max(40.0), avail_h.max(40.0)),
    }
}

fn node_is_flexible(node: &UiNode) -> bool {
    match node {
        UiNode::VStack { .. }
        | UiNode::HStack { .. }
        | UiNode::ColorFill(..)
        | UiNode::ShapeFill(..)
        | UiNode::Scroll { .. }
        | UiNode::NativeView(_) => true,
        UiNode::ZStack { children, .. } => children.iter().any(node_is_flexible),
        UiNode::FlexFramed { spec, .. } => {
            spec.max_w.is_some_and(f64::is_infinite) || spec.max_h.is_some_and(f64::is_infinite)
        }
        UiNode::Padded { child, .. }
        | UiNode::Framed { child, .. }
        | UiNode::Background { child, .. }
        | UiNode::Offset { child, .. } => node_is_flexible(child),
        _ => false,
    }
}

fn nsimage_point_size(img: u64) -> (f64, f64) {
    if img == 0 {
        return (0.0, 0.0);
    }
    let sel = objc::selector("size");
    let imp = objc::find_method_imp(img, sel);
    if imp == 0 {
        return (0.0, 0.0);
    }
    #[repr(C)]
    struct Sz { w: f64, h: f64 }
    let f: extern "C" fn(u64, u64) -> Sz = unsafe { std::mem::transmute(imp) };
    let sz = f(img, sel);
    if sz.w.is_finite() && sz.h.is_finite() && sz.w > 0.0 && sz.h > 0.0 {
        (sz.w, sz.h)
    } else {
        (0.0, 0.0)
    }
}

fn load_named_nsimage(name: &str) -> u64 {
    if name.is_empty() {
        return 0;
    }
    let img_cls = objc::class_by_name("NSImage");
    if img_cls == 0 {
        return 0;
    }
    let ns = bridge::str_new(name, false) as u64;
    let mut img = unsafe { objc::msg_send(img_cls, "imageNamed:", &[ns]) };
    if img == 0 {
        img = unsafe { objc::msg_send(img_cls, "imageWithSystemSymbolName:accessibilityDescription:", &[ns, 0]) };
    }
    super::interop::objc_release(ns);
    img
}

fn lookup_image_point_size(name: &str) -> Option<(f64, f64)> {
    let img = load_named_nsimage(name);
    if img == 0 {
        return None;
    }
    let (w, h) = nsimage_point_size(img);
    if w > 0.0 && h > 0.0 { Some((w, h)) } else { None }
}

fn node_has_visible_content(node: &UiNode) -> bool {
    match node {
        UiNode::Empty | UiNode::Spacer => false,
        UiNode::Text { content, .. } => !content.is_empty(),
        UiNode::VStack { children, .. }
        | UiNode::HStack { children, .. }
        | UiNode::ZStack { children, .. } => children.iter().any(node_has_visible_content),
        UiNode::ColorFill(_, _, _, a) => *a > 0.005,
        UiNode::ShapeFill(FillSpec::Solid { rgba, .. }) => rgba.3 > 0.005,
        UiNode::Padded { child, .. }
        | UiNode::Framed { child, .. }
        | UiNode::FlexFramed { child, .. }
        | UiNode::Background { child, .. }
        | UiNode::Offset { child, .. }
        | UiNode::Scroll { child } => node_has_visible_content(child),
        _ => true,
    }
}
fn is_flex_spacer(node: &UiNode, vertical: bool) -> bool {
    match node {
        UiNode::Spacer => true,
        UiNode::Framed { width, height, child } => {
            matches!(child.as_ref(), UiNode::Spacer) && if vertical { height.is_none() } else { width.is_none() }
        }
        UiNode::FlexFramed { spec, child, .. } => {
            matches!(child.as_ref(), UiNode::Spacer) && if vertical { spec.max_h.is_none_or(|m| m > 0.0) } else { spec.max_w.is_none_or(|m| m > 0.0) }
        }
        _ => false,
    }
}

/// Materialize a `UiNode` tree into real AppKit `NSView` / `NSTextField` / `NSButton` subviews.
pub fn materialize_into_nsview(parent_view: u64, node: &UiNode, x: f64, y: f64, w: f64, h: f64) -> u64 {
    if parent_view == 0 {
        return 0;
    }
    match node {
        UiNode::Empty | UiNode::Spacer => 0,
        UiNode::Text { content, font_size, color_rgba } => {
            if content.is_empty() {
                return 0;
            }
            let ns_str = bridge::str_new(content, false) as u64;
            let cls = objc::class_by_name("NSTextField");
            let lbl = if cls != 0 {
                let v = unsafe { objc::msg_send(cls, "labelWithString:", &[ns_str]) };
                if v != 0 {
                    v
                } else {
                    let alloc = unsafe { objc::msg_send(cls, "alloc", &[]) };
                    let inst = unsafe { objc::msg_send(alloc, "init", &[]) };
                    unsafe { objc::msg_send(inst, "setStringValue:", &[ns_str]) };
                    inst
                }
            } else {
                let vcls = objc::class_by_name("NSView");
                let inst = unsafe { objc::msg_send(objc::msg_send(vcls, "alloc", &[]), "init", &[]) };
                unsafe { objc::msg_send(inst, "setIdentifier:", &[ns_str]) };
                inst
            };
            super::interop::objc_release(ns_str);
            if lbl != 0 {
                unsafe {
                    objc::msg_send(lbl, "setUsesSingleLineMode:", &[0]);
                    objc::msg_send(lbl, "setMaximumNumberOfLines:", &[0]);
                }
                if *font_size > 0.0 {
                    let fcls = objc::class_by_name("NSFont");
                    if fcls != 0 {
                        let sel = objc::selector("systemFontOfSize:");
                        let imp = objc::find_method_imp(fcls, sel);
                        if imp != 0 {
                            let f: extern "C" fn(u64, u64, f64) -> u64 = unsafe { std::mem::transmute(imp) };
                            let font = f(fcls, sel, *font_size);
                            if font != 0 {
                                unsafe { objc::msg_send(lbl, "setFont:", &[font]) };
                            }
                        }
                    }
                }
                let ccls = objc::class_by_name("NSColor");
                if ccls != 0 {
                    let col = if let Some((r, g, b, a)) = color_rgba {
                        let sel = objc::selector("colorWithSRGBRed:green:blue:alpha:");
                        let imp = objc::find_method_imp(ccls, sel);
                        if imp != 0 {
                            let f: extern "C" fn(u64, u64, f64, f64, f64, f64) -> u64 = unsafe { std::mem::transmute(imp) };
                            f(ccls, sel, *r, *g, *b, *a)
                        } else {
                            unsafe { objc::msg_send(ccls, "labelColor", &[]) }
                        }
                    } else {
                        unsafe { objc::msg_send(ccls, "labelColor", &[]) }
                    };
                    if col != 0 {
                        unsafe { objc::msg_send(lbl, "setTextColor:", &[col]) };
                    }
                }
                set_view_frame(lbl, Rect { x, y, w, h });
                unsafe { objc::msg_send(parent_view, "addSubview:", &[lbl]) };
            }
            lbl
        }
        UiNode::Button { title, image_name, action_id } => {
            let ns_str = bridge::str_new(title, false) as u64;
            let cls = objc::class_by_name("NSButton");
            let btn = if cls != 0 {
                let alloc = unsafe { objc::msg_send(cls, "alloc", &[]) };
                let inst = unsafe { objc::msg_send(alloc, "init", &[]) };
                unsafe { objc::msg_send(inst, "setTitle:", &[ns_str]) };
                if let Some(name) = image_name {
                    let img = load_named_nsimage(name);
                    if img != 0 {
                        unsafe { objc::msg_send(inst, "setImage:", &[img]) };
                    }
                }
                inst
            } else {
                let vcls = objc::class_by_name("NSView");
                let inst = unsafe { objc::msg_send(objc::msg_send(vcls, "alloc", &[]), "init", &[]) };
                unsafe { objc::msg_send(inst, "setIdentifier:", &[ns_str]) };
                inst
            };
            super::interop::objc_release(ns_str);
            if btn != 0 {
                if *action_id != 0 {
                    let tcls = objc::class_by_name("ObuntuSwiftUIButtonTarget");
                    if tcls != 0 {
                        let tgt = unsafe { objc::msg_send(objc::msg_send(tcls, "alloc", &[]), "init", &[]) };
                        button_target_map().lock().unwrap().insert(btn, *action_id);
                        unsafe { objc::msg_send(btn, "setTarget:", &[tgt]) };
                        unsafe { objc::msg_send(btn, "setAction:", &[objc::selector("onClick:")]) };
                    }
                }
                set_view_frame(btn, Rect { x, y, w, h });
                unsafe { objc::msg_send(parent_view, "addSubview:", &[btn]) };
            }
            btn
        }
        UiNode::TextField { placeholder, binding_id, secure } => {
            let cls_name = if *secure { "NSSecureTextField" } else { "NSTextField" };
            let cls = objc::class_by_name(cls_name);
            let use_cls = if cls != 0 { cls } else { objc::class_by_name("NSTextField") };
            let tf = if use_cls != 0 {
                unsafe { objc::msg_send(objc::msg_send(use_cls, "alloc", &[]), "init", &[]) }
            } else {
                0
            };
            if tf != 0 {
                unsafe { objc::msg_send(tf, "setEditable:", &[1]) };
                unsafe { objc::msg_send(tf, "setSelectable:", &[1]) };
                unsafe { objc::msg_send(tf, "setBezeled:", &[1]) };
                if !placeholder.is_empty() {
                    let ps = bridge::str_new(placeholder, false) as u64;
                    unsafe { objc::msg_send(tf, "setPlaceholderString:", &[ps]) };
                    super::interop::objc_release(ps);
                }
                if *binding_id != 0 {
                    let mut raw = [0u64; 2];
                    binding_get_into(*binding_id, raw.as_mut_ptr() as u64, stdlib::md_string());
                    let cur = stdlib::string_to_rust(raw[0], raw[1]);
                    if !cur.is_empty() {
                        let s = bridge::str_new(&cur, false) as u64;
                        unsafe { objc::msg_send(tf, "setStringValue:", &[s]) };
                        super::interop::objc_release(s);
                    }
                }
                set_view_frame(tf, Rect { x, y, w, h });
                unsafe { objc::msg_send(parent_view, "addSubview:", &[tf]) };
            }
            tf
        }
        UiNode::Toggle { label, binding_id } => {
            let ns_str = bridge::str_new(label, false) as u64;
            let cls = objc::class_by_name("NSButton");
            let btn = if cls != 0 {
                let inst = unsafe { objc::msg_send(objc::msg_send(cls, "alloc", &[]), "init", &[]) };
                unsafe { objc::msg_send(inst, "setButtonType:", &[3]) }; // NSSwitchButton
                unsafe { objc::msg_send(inst, "setTitle:", &[ns_str]) };
                if *binding_id != 0 {
                    let mut val = 0u64;
                    binding_get_into(*binding_id, &mut val as *mut u64 as u64, stdlib::md_bool());
                    unsafe { objc::msg_send(inst, "setState:", &[if (val & 1) != 0 { 1 } else { 0 }]) };
                }
                inst
            } else {
                0
            };
            super::interop::objc_release(ns_str);
            if btn != 0 {
                set_view_frame(btn, Rect { x, y, w, h });
                unsafe { objc::msg_send(parent_view, "addSubview:", &[btn]) };
            }
            btn
        }
        UiNode::Progress { .. } => {
            let cls = objc::class_by_name("NSProgressIndicator");
            let use_cls = if cls != 0 { cls } else { objc::class_by_name("NSView") };
            let pv = if use_cls != 0 {
                unsafe { objc::msg_send(objc::msg_send(use_cls, "alloc", &[]), "init", &[]) }
            } else {
                0
            };
            if pv != 0 {
                set_view_frame(pv, Rect { x, y, w, h });
                unsafe { objc::msg_send(parent_view, "addSubview:", &[pv]) };
            }
            pv
        }
        UiNode::Scroll { child } => materialize_into_nsview(parent_view, child, x, y, w, h),
        UiNode::ColorFill(r, g, b, a) => {
            if *a <= 0.005 {
                return 0;
            }
            make_fill_view(
                parent_view,
                FillSpec::Solid { rgba: (*r, *g, *b, *a), corner_radius: 0.0, circle: false, blur_radius: 0.0 },
                x,
                y,
                w,
                h,
            )
        }
        UiNode::ShapeFill(spec) => {
            let pad = match spec {
                FillSpec::Solid { circle: true, blur_radius, .. } if *blur_radius > 2.0 => *blur_radius * 0.5,
                _ => 0.0,
            };
            make_fill_view(parent_view, spec.clone(), x - pad, y - pad, w + pad * 2.0, h + pad * 2.0)
        }
        UiNode::Offset { dx, dy, child } => {
            materialize_into_nsview(parent_view, child, x + dx, y + dy, w, h)
        }
        UiNode::Image(name) => {
            let cls = objc::class_by_name("NSImageView");
            let use_cls = if cls != 0 { cls } else { objc::class_by_name("NSView") };
            let iv = if use_cls != 0 {
                unsafe { objc::msg_send(objc::msg_send(use_cls, "alloc", &[]), "init", &[]) }
            } else {
                0
            };
            if iv != 0 {
                if !name.is_empty() {
                    let img_cls = objc::class_by_name("NSImage");
                    if img_cls != 0 {
                        let ns = bridge::str_new(name, false) as u64;
                        let mut img = unsafe { objc::msg_send(img_cls, "imageNamed:", &[ns]) };
                        if img == 0 {
                            img = unsafe { objc::msg_send(img_cls, "imageWithSystemSymbolName:accessibilityDescription:", &[ns, 0]) };
                        }
                        super::interop::objc_release(ns);
                        if img != 0 {
                            unsafe { objc::msg_send(iv, "setImage:", &[img]) };
                        }
                    }
                }
                set_view_frame(iv, Rect { x, y, w, h });
                unsafe { objc::msg_send(parent_view, "addSubview:", &[iv]) };
            }
            iv
        }
        UiNode::ImageObj(img) => {
            let cls = objc::class_by_name("NSImageView");
            let use_cls = if cls != 0 { cls } else { objc::class_by_name("NSView") };
            let iv = if use_cls != 0 {
                unsafe { objc::msg_send(objc::msg_send(use_cls, "alloc", &[]), "init", &[]) }
            } else {
                0
            };
            if iv != 0 {
                if *img != 0 {
                    unsafe { objc::msg_send(iv, "setImage:", &[*img]) };
                }
                set_view_frame(iv, Rect { x, y, w, h });
                unsafe { objc::msg_send(parent_view, "addSubview:", &[iv]) };
            }
            iv
        }
        UiNode::VStack { spacing, alignment, children } => {
            let active: Vec<&UiNode> = children.iter().filter(|c| !matches!(c, UiNode::Empty)).collect();
            if active.is_empty() {
                return parent_view;
            }
            let mut n_spacers = 0usize;
            let mut fixed_h = 0.0f64;
            let mut sizes = Vec::with_capacity(active.len());
            for c in &active {
                if is_flex_spacer(c, true) {
                    n_spacers += 1;
                    sizes.push((0.0, 0.0));
                } else {
                    let (cw, ch) = measure_node(c, w, h);
                    fixed_h += ch;
                    sizes.push((cw.min(w), ch));
                }
            }
            let total_spacing = *spacing * active.len().saturating_sub(1) as f64;
            let spacer_h = if n_spacers > 0 {
                ((h - fixed_h - total_spacing).max(0.0)) / n_spacers as f64
            } else {
                0.0
            };
            let mut cy = y;
            for (c, (cw, ch)) in active.iter().zip(sizes.into_iter()) {
                if is_flex_spacer(c, true) {
                    cy += spacer_h + *spacing;
                    continue;
                }
                let child_w = if matches!(c, UiNode::HStack { .. } | UiNode::VStack { .. } | UiNode::ZStack { .. } | UiNode::Padded { .. } | UiNode::Background { .. })
                    || matches!(c, UiNode::Framed { width: Some(fw), .. } if fw.is_infinite())
                    || matches!(c, UiNode::FlexFramed { spec, .. } if spec.max_w.is_some_and(f64::is_infinite))
                {
                    w
                } else {
                    cw
                };
                let cx = match *alignment {
                    0 => x,
                    2 => x + (w - child_w).max(0.0),
                    _ => x + ((w - child_w) * 0.5).max(0.0),
                };
                let child_h = if ch > 0.0 { ch.min((y + h - cy).max(ch)) } else { 0.0 };
                materialize_into_nsview(parent_view, c, cx, cy, child_w, child_h);
                cy += ch + *spacing;
            }
            parent_view
        }
        UiNode::HStack { spacing, alignment, children } => {
            let active: Vec<&UiNode> = children.iter().filter(|c| !matches!(c, UiNode::Empty)).collect();
            if active.is_empty() {
                return parent_view;
            }
            let is_flex_fill = |c: &UiNode| -> bool {
                matches!(c, UiNode::ShapeFill(..) | UiNode::ColorFill(..))
                    || matches!(c, UiNode::Framed { width: None, height: Some(_), child } if matches!(child.as_ref(), UiNode::ShapeFill(..) | UiNode::ColorFill(..)))
            };
            let mut n_spacers = 0usize;
            let mut fixed_w = 0.0f64;
            let mut sizes = Vec::with_capacity(active.len());
            for c in &active {
                if is_flex_spacer(c, false) || is_flex_fill(c) {
                    n_spacers += 1;
                    let (_, ch) = if is_flex_fill(c) {
                        match c {
                            UiNode::Framed { height: Some(fh), .. } => (0.0, *fh),
                            _ => (0.0, 1.0),
                        }
                    } else {
                        (0.0, 0.0)
                    };
                    sizes.push((0.0, ch));
                } else {
                    let (cw, ch) = measure_node(c, w, h);
                    fixed_w += cw;
                    sizes.push((cw, ch.min(h)));
                }
            }
            let total_spacing = *spacing * active.len().saturating_sub(1) as f64;
            let spacer_w = if n_spacers > 0 {
                ((w - fixed_w - total_spacing).max(0.0)) / n_spacers as f64
            } else {
                0.0
            };
            let mut cx = x;
            for (c, (cw, ch)) in active.iter().zip(sizes.into_iter()) {
                if is_flex_spacer(c, false) {
                    cx += spacer_w + *spacing;
                    continue;
                }
                let eff_w = if is_flex_fill(c) { spacer_w } else { cw };
                let child_h = if ch > 0.0 { ch } else { h };
                let cy = match *alignment {
                    0 => y,
                    2 => y + (h - child_h).max(0.0),
                    _ => y + ((h - child_h) * 0.5).max(0.0),
                };
                materialize_into_nsview(parent_view, c, cx, cy, eff_w, child_h);
                cx += eff_w + *spacing;
            }
            parent_view
        }
        UiNode::ZStack { align_h, align_v, children } => {
            let has_flex_stack = children.iter().any(|c| {
                matches!(c, UiNode::VStack { .. } | UiNode::HStack { .. })
                    || matches!(c, UiNode::Padded { child, .. } | UiNode::Framed { child, .. } if matches!(child.as_ref(), UiNode::VStack { .. } | UiNode::HStack { .. }))
            });
            for c in children {
                if !node_has_visible_content(c) {
                    continue;
                }
                if node_is_flexible(c) {
                    materialize_into_nsview(parent_view, c, x, y, w, h);
                } else {
                    let (cw, ch) = measure_node(c, w, h);
                    let cw = cw.min(w);
                    let ch = ch.min(h);
                    let cx = match *align_h {
                        0 => x + if has_flex_stack && matches!(c, UiNode::Button { .. }) { 16.0 } else { 0.0 },
                        2 => x + (w - cw).max(0.0),
                        _ => if has_flex_stack && matches!(c, UiNode::Button { .. }) { x + 16.0 } else { x + ((w - cw) * 0.5).max(0.0) },
                    };
                    let cy = match *align_v {
                        0 => y + if has_flex_stack && matches!(c, UiNode::Button { .. }) { 16.0 } else { 0.0 },
                        2 => y + (h - ch).max(0.0),
                        _ => if has_flex_stack && matches!(c, UiNode::Button { .. }) { y + 16.0 } else { y + ((h - ch) * 0.5).max(0.0) },
                    };
                    materialize_into_nsview(parent_view, c, cx, cy, cw, ch);
                }
            }
            parent_view
        }
        UiNode::Padded { top, leading, bottom, trailing, child } => {
            materialize_into_nsview(
                parent_view,
                child,
                x + leading,
                y + top,
                (w - leading - trailing).max(0.0),
                (h - top - bottom).max(0.0),
            )
        }
        UiNode::Framed { width, height, child } => {
            // An axis the frame leaves open takes the child's own size there, as in SwiftUI.
            let open = if width.is_none() || height.is_none() {
                let pw = width.map(|v| if v.is_infinite() { w } else { v.min(w) }).unwrap_or(w);
                let ph = height.map(|v| if v.is_infinite() { h } else { v.min(h) }).unwrap_or(h);
                let flexible = node_is_flexible(child);
                let (cw, ch) = measure_node(child, pw, ph);
                // Fills and stacks that stretch keep the whole proposal on an open axis.
                if flexible && !matches!(child.as_ref(), UiNode::VStack { .. } | UiNode::HStack { .. } | UiNode::ZStack { .. }) {
                    (pw, ph)
                } else {
                    (cw.min(pw), ch.min(ph))
                }
            } else {
                (w, h)
            };
            let fw = match width {
                Some(v) if v.is_infinite() => w,
                Some(v) => v.min(w),
                None => open.0,
            };
            let fh = match height {
                Some(v) if v.is_infinite() => h,
                Some(v) => v.min(h),
                None => open.1,
            };
            let fx = x + ((w - fw) * 0.5).max(0.0);
            let fy = y + ((h - fh) * 0.5).max(0.0);
            materialize_into_nsview(parent_view, child, fx, fy, fw, fh)
        }
        UiNode::FlexFramed { spec, align_h, align_v, child } => {
            // The frame takes its resolved size inside the rect it was given, and places the
            // child at the child's own size inside the frame by the frame's alignment.
            let (pw, ph) = spec.propose(w, h);
            let (cw, ch) = measure_node(child, pw, ph);
            let (fw, fh) = spec.resolve((cw, ch), w, h);
            let (fw, fh) = (fw.min(w), fh.min(h));
            let fx = x + ((w - fw) * 0.5).max(0.0);
            let fy = y + ((h - fh) * 0.5).max(0.0);
            let (cw, ch) = (cw.min(fw), ch.min(fh));
            materialize_into_nsview(
                parent_view,
                child,
                fx + align_offset(*align_h, fw, cw),
                fy + align_offset(*align_v, fh, ch),
                cw,
                ch,
            )
        }
        UiNode::Background { rgba, corner_radius, child } => {
            if !node_has_visible_content(child) {
                return 0;
            }
            // Paint background directly via ObuntuSwiftUIFillView in exact view-tree z-order
            // so it stays BEHIND all child views (NSTextField, NSButton, NSImageView).
            if rgba.3 > 0.01 {
                make_fill_view(
                    parent_view,
                    FillSpec::Solid { rgba: *rgba, corner_radius: *corner_radius, circle: false, blur_radius: 0.0 },
                    x,
                    y,
                    w,
                    h,
                );
            }
            materialize_into_nsview(parent_view, child, x, y, w, h)
        }
        UiNode::Divider => {
            materialize_into_nsview(parent_view, &UiNode::ColorFill(0.5, 0.5, 0.5, 0.25), x, y, w, 1.0)
        }
        UiNode::NativeView(v) => {
            if *v != 0 {
                set_view_frame(*v, Rect { x, y, w, h });
                unsafe { objc::msg_send(parent_view, "addSubview:", &[*v]) };
            }
            *v
        }
    }
}

fn set_view_frame(view: u64, rect: Rect) {
    let sel = objc::selector("setFrame:");
    let imp = objc::find_method_imp(view, sel);
    if imp != 0 {
        let f: extern "C" fn(u64, u64, Rect) = unsafe { std::mem::transmute(imp) };
        f(view, sel, rect);
    }
}

/// Register `NSHostingView` and `NSHostingController` ObjC classes on top of AppKit.
pub fn ensure() {
    static INIT: OnceLock<()> = OnceLock::new();
    INIT.get_or_init(|| {
        crate::frameworks::appkit::ensure();
        let ns_view = objc::class_by_name("NSView");
        if ns_view != 0 {
            let hv = objc::define_class("NSHostingView", ns_view, 16);
            objc::add_method(hv, "isFlipped", hv_is_flipped as usize as u64, "B@:", false);
            objc::add_method(hv, "setFrameSize:", hv_set_frame_size as usize as u64, "v@:{CGSize=dd}", false);
            objc::alias_class_name("_TtC7SwiftUI13NSHostingView", hv);
            let fv = objc::define_class("ObuntuSwiftUIFillView", ns_view, 8);
            objc::add_method(fv, "isFlipped", hv_is_flipped as usize as u64, "B@:", false);
            objc::add_method(fv, "drawRect:", sui_fill_draw_rect as usize as u64, "v@:{CGRect={CGPoint=dd}{CGSize=dd}}", false);
        }
        let ns_obj = objc::class_by_name("NSObject");
        if ns_obj != 0 {
            let tgt = objc::define_class("ObuntuSwiftUIButtonTarget", ns_obj, 8);
            objc::add_method(tgt, "onClick:", sui_button_clicked as usize as u64, "v@:@", false);
        }
        let ns_vc = objc::class_by_name("NSViewController");
        if ns_vc != 0 {
            let hc = objc::define_class("NSHostingController", ns_vc, 16);
            objc::alias_class_name("_TtC7SwiftUI19NSHostingController", hc);
        }
    });
}

/// Create a real `NSHostingView` hosting `root` with `(w, h)` bounds.
pub fn create_hosting_view(root: UiNode, w: f64, h: f64) -> u64 {
    ensure();
    let cls = objc::class_by_name("NSHostingView");
    let view = unsafe { objc::msg_send(objc::msg_send(cls, "alloc", &[]), "init", &[]) };
    if view != 0 {
        set_view_frame(view, Rect { x: 0.0, y: 0.0, w, h });
        materialize_into_nsview(view, &root, 0.0, 0.0, w, h);
        host_states().lock().unwrap().insert(view, HostState { host_obj: 0, root, width: w, height: h });
    }
    view
}

// ---------------------------------------------------------------- SwiftUI protocols & descriptors

pub fn proto_view() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("SwiftUI", "View", 6, false, 0))
}
pub fn proto_view_modifier() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("SwiftUI", "ViewModifier", 5, false, 0))
}
pub fn proto_shape() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("SwiftUI", "Shape", 3, false, 0))
}

pub(crate) fn t_any_view() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "AnyView", false, metadata::builtins().native))
}
pub(crate) fn t_text() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "Text", false, metadata::make_vwt(metadata::pod_spec(32, 7))))
}
pub(crate) fn t_color() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "Color", false, metadata::builtins().unknown))
}
pub(crate) fn t_font() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "Font", false, metadata::builtins().native))
}
pub(crate) fn t_image() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "Image", false, metadata::builtins().unknown))
}
fn t_path() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "Path", false, metadata::builtins().unknown))
}
fn t_empty_view() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "EmptyView", false, metadata::builtins().empty_tuple))
}
fn t_spacer() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "Spacer", false, metadata::make_vwt(metadata::pod_spec(16, 7))))
}
fn t_env_values() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "EnvironmentValues", false, super::swiftui_env::env_vwt()))
}
fn t_alignment() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "Alignment", false, metadata::make_vwt(metadata::pod_spec(16, 7))))
}
fn t_halign() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "HorizontalAlignment", false, metadata::builtins().i64))
}
fn t_valign() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "VerticalAlignment", false, metadata::builtins().i64))
}
fn t_edge_insets() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "EdgeInsets", false, metadata::make_vwt(metadata::pod_spec(32, 7))))
}
fn t_corner_style() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "RoundedCornerStyle", true, metadata::builtins().i8))
}
fn t_corner_radii() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "RectangleCornerRadii", false, metadata::make_vwt(metadata::pod_spec(32, 7))))
}
fn t_frame_layout() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "_FrameLayout", false, metadata::make_vwt(metadata::pod_spec(48, 7))))
}
fn t_flex_frame() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "_FlexFrameLayout", false, metadata::make_vwt(metadata::pod_spec(FLEX_FRAME_SIZE as usize, 7))))
}
fn t_fixed_size() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "_FixedSizeLayout", false, metadata::make_vwt(metadata::pod_spec(2, 0))))
}
fn t_padding_layout() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "_PaddingLayout", false, metadata::make_vwt(metadata::pod_spec(40, 7))))
}
fn t_vstack_layout() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "_VStackLayout", false, metadata::make_vwt(metadata::pod_spec(24, 7))))
}
fn t_hstack_layout() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "_HStackLayout", false, metadata::make_vwt(metadata::pod_spec(24, 7))))
}
fn t_zstack_layout() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "_ZStackLayout", false, metadata::make_vwt(metadata::pod_spec(16, 7))))
}

fn init_struct_fields(md: u64, fo_off: u64, field_types: &[u64]) -> generic::MetadataDependency {
    let fields: Vec<u64> = field_types
        .iter()
        .map(|&t| {
            if t >= 0x1000 {
                generic::swift_checkMetadataState(0, t);
                t
            } else {
                metadata::empty_tuple()
            }
        })
        .collect();
    metadata::init_generic_struct(md, fo_off / 8, &fields);
    generic::MetadataDependency { metadata: 0, required_state: 0 }
}

extern "C" fn comp_struct_2_args(md: u64, _ctx: u64, _pat: u64) -> generic::MetadataDependency {
    init_struct_fields(md, 32, &[rd64(md + 16), rd64(md + 24)])
}

extern "C" fn comp_variadic_tree(md: u64, _ctx: u64, _pat: u64) -> generic::MetadataDependency {
    // _VariadicView.Tree<Root, Content>: key args = (Root, Content, Root:_VariadicView_Root wt) -> fields at +40 (0x28/+0x2c)
    init_struct_fields(md, 40, &[rd64(md + 16), rd64(md + 24)])
}

extern "C" fn comp_struct_1_arg(md: u64, _ctx: u64, _pat: u64) -> generic::MetadataDependency {
    init_struct_fields(md, 24, &[rd64(md + 16)])
}

extern "C" fn comp_stack<const KIND: u8>(md: u64, _ctx: u64, _pat: u64) -> generic::MetadataDependency {
    let layout_ty = match KIND {
        0 => t_vstack_layout().1,
        1 => t_vstack_layout().1, // _HStackLayout has identical 24-byte layout
        _ => t_alignment().1,     // _ZStackLayout is 16-byte Alignment
    };
    init_struct_fields(md, 32, &[layout_ty, rd64(md + 16)])
}

extern "C" fn comp_overlay_or_bg(md: u64, _ctx: u64, _pat: u64) -> generic::MetadataDependency {
    // _OverlayModifier<V: View> / _BackgroundModifier<V: View>:
    // key args = (V, V:View wt) -> field offsets at +32 (+0x20 = V, +0x24 = Alignment)
    init_struct_fields(md, 32, &[rd64(md + 16), t_alignment().1])
}

/// The metadata of generic argument `i`, completed (`()` when missing).
fn complete_arg(md: u64, i: u64) -> u64 {
    let t = rd64(md + 16 + 8 * i);
    if t < 0x1000 {
        return metadata::empty_tuple();
    }
    generic::swift_checkMetadataState(0, t);
    t
}

extern "C" fn comp_conditional_content(md: u64, _ctx: u64, _pat: u64) -> generic::MetadataDependency {
    // _ConditionalContent<T, F> / Storage: enum { trueContent(T), falseContent(F) }
    metadata::init_generic_enum(md, &[complete_arg(md, 0), complete_arg(md, 1)], 0);
    generic::MetadataDependency { metadata: 0, required_state: 0 }
}

extern "C" fn comp_bg_style_mod(md: u64, _ctx: u64, _pat: u64) -> generic::MetadataDependency {
    init_struct_fields(md, 32, &[rd64(md + 16), stdlib::md_int8()])
}

extern "C" fn comp_fg_style_mod(md: u64, _ctx: u64, _pat: u64) -> generic::MetadataDependency {
    init_struct_fields(md, 32, &[rd64(md + 16)])
}

extern "C" fn comp_clip_effect(md: u64, _ctx: u64, _pat: u64) -> generic::MetadataDependency {
    init_struct_fields(md, 32, &[rd64(md + 16), stdlib::md_bool()])
}

fn t_safe_area_regions_ignoring() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "_SafeAreaRegionsIgnoringLayout", false, metadata::make_vwt(metadata::pod_spec(16, 7))))
}

fn t_hier_shape_style() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "HierarchicalShapeStyle", false, metadata::builtins().i32))
}

fn t_rounded_rectangle() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| {
        let (d, md) = stdlib::make_value_type("SwiftUI", "RoundedRectangle", false, metadata::make_vwt(metadata::pod_spec(24, 7)));
        // Non-generic struct metadata has field offsets starting at md + 16:
        // +0x10 = cornerSize (0), +0x14 = style (16)
        abi::wr32(md + 16, 0);
        abi::wr32(md + 20, 16);
        (d, md)
    })
}

fn t_fill_style() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "FillStyle", false, metadata::make_vwt(metadata::pod_spec(2, 0))))
}

extern "C" fn comp_shape_view(md: u64, _ctx: u64, _pat: u64) -> generic::MetadataDependency {
    // _ShapeView<Shape, Style>: 4 key args (Shape, Style, Shape:Shape, Style:ShapeStyle)
    // field offsets at +48 (+0x30 = Shape, +0x34 = Style, +0x38 = FillStyle(2B))
    let shape = rd64(md + 16);
    let style = rd64(md + 24);
    init_struct_fields(md, 48, &[shape, style, t_fill_style().1])
}

pub(crate) fn desc_shape_view() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        stdlib::make_generic_struct_desc("SwiftUI", "_ShapeView", 4, 3, comp_shape_view as usize as u64)
    })
}

extern "C" fn comp_insettable_bg_shape_mod(md: u64, _ctx: u64, _pat: u64) -> generic::MetadataDependency {
    // _InsettableBackgroundShapeModifier<Style, Shape>: 4 key args (Style, Shape, wt, wt)
    // field offsets at +48 (+0x30 = Shape, +0x34 = Style, +0x38 = FillStyle(2B))
    let shape = rd64(md + 24);
    let style = rd64(md + 16);
    init_struct_fields(md, 48, &[shape, style, t_fill_style().1])
}

pub(crate) fn desc_insettable_bg_shape_mod() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        stdlib::make_generic_struct_desc("SwiftUI", "_InsettableBackgroundShapeModifier", 4, 3, comp_insettable_bg_shape_mod as usize as u64)
    })
}

pub(crate) fn desc_overlay_modifier() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("SwiftUI", "_OverlayModifier", 2, 2, comp_overlay_or_bg as usize as u64))
}
pub(crate) fn desc_background_modifier() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("SwiftUI", "_BackgroundModifier", 2, 2, comp_overlay_or_bg as usize as u64))
}
pub(crate) fn desc_conditional_content() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        let d = stdlib::make_generic_value_desc("SwiftUI", "_ConditionalContent", true, 2, metadata::builtins().i8, comp_conditional_content as usize as u64);
        abi::wr32(d + 20, 2); // 2 payload cases: first(T), second(F)
        abi::wr32(d + 24, 0); // 0 empty cases
        d
    })
}
pub(crate) fn desc_conditional_storage() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        let d = stdlib::make_generic_value_desc("SwiftUI", "_ConditionalContent.Storage", true, 2, metadata::builtins().i8, comp_conditional_content as usize as u64);
        abi::wr32(d + 20, 2);
        abi::wr32(d + 24, 0);
        d
    })
}
pub(crate) fn desc_bg_style_mod() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("SwiftUI", "_BackgroundStyleModifier", 2, 2, comp_bg_style_mod as usize as u64))
}
pub(crate) fn desc_fg_style_mod() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("SwiftUI", "_ForegroundStyleModifier", 2, 1, comp_fg_style_mod as usize as u64))
}
pub(crate) fn desc_group() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("SwiftUI", "Group", 1, 1, comp_struct_1_arg as usize as u64))
}
pub(crate) fn desc_clip_effect() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("SwiftUI", "_ClipEffect", 2, 2, comp_clip_effect as usize as u64))
}

extern "C" fn comp_state(md: u64, _ctx: u64, _pat: u64) -> generic::MetadataDependency {
    // Darwin SwiftUI.State<Value> layout: { _value: Value, _location: AnyLocation<Value>? }
    let location = stdlib::md_optional(metadata::opaque_metadata(metadata::builtins().native));
    init_struct_fields(md, 24, &[rd64(md + 16), location])
}

pub(crate) fn desc_state() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("SwiftUI", "State", 1, 2, comp_state as usize as u64))
}
extern "C" fn ma_state(req: u64, value_ty: u64) -> metadata::MetadataResponse {
    let args = [value_ty];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, desc_state())
}
pub(crate) fn desc_lazy_state() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("SwiftUI", "LazyState", false, 1, metadata::builtins().i64, 0))
}
pub(crate) fn desc_focus_state() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("SwiftUI", "FocusState", false, 1, metadata::builtins().i64, 0))
}
/// `Environment<Value>`: `{ content: enum { keyPath(KeyPath), value(Value) } }`.
extern "C" fn comp_environment(md: u64, _ctx: u64, _pat: u64) -> generic::MetadataDependency {
    let key_path = metadata::opaque_metadata(metadata::builtins().native);
    metadata::init_generic_enum(md, &[key_path, complete_arg(md, 0)], 0);
    abi::wr32(md + 24, 0);
    generic::MetadataDependency { metadata: 0, required_state: 0 }
}
pub(crate) fn desc_environment() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("SwiftUI", "Environment", 1, 1, comp_environment as *const () as u64))
}
pub(crate) fn desc_scaled_metric() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("SwiftUI", "ScaledMetric", false, 1, metadata::builtins().i64, 0))
}

pub(crate) fn desc_button() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("SwiftUI", "Button", false, 1, metadata::builtins().i64, 0))
}
pub(crate) fn desc_scroll_view() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("SwiftUI", "ScrollView", false, 1, metadata::builtins().i64, 0))
}
pub(crate) fn desc_toggle() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("SwiftUI", "Toggle", false, 1, metadata::builtins().i64, 0))
}
pub(crate) fn desc_textfield() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("SwiftUI", "TextField", false, 1, metadata::builtins().i64, 0))
}
pub(crate) fn desc_securefield() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("SwiftUI", "SecureField", false, 1, metadata::builtins().i64, 0))
}
pub(crate) fn desc_label() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("SwiftUI", "Label", false, 2, metadata::builtins().i64, 0))
}
pub(crate) fn desc_geometry_reader() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    // GeometryReader<Content> stores closure (fn_ptr, ctx) = 16 bytes when inlined by Swift.
    *D.get_or_init(|| stdlib::make_generic_value_desc("SwiftUI", "GeometryReader", false, 1, metadata::make_vwt(metadata::pod_spec(16, 7)), 0))
}
pub(crate) fn desc_form() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("SwiftUI", "Form", false, 1, metadata::builtins().i64, 0))
}
pub(crate) fn desc_list() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("SwiftUI", "List", false, 2, metadata::builtins().i64, 0))
}

pub(crate) fn desc_modified_content() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("SwiftUI", "ModifiedContent", 2, 2, comp_struct_2_args as usize as u64))
}
pub(crate) fn desc_tuple_view() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("SwiftUI", "TupleView", 1, 1, comp_struct_1_arg as usize as u64))
}
pub(crate) fn desc_hstack() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("SwiftUI", "HStack", 2, 2, comp_stack::<1> as usize as u64))
}
pub(crate) fn desc_vstack() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("SwiftUI", "VStack", 2, 2, comp_stack::<0> as usize as u64))
}
pub(crate) fn desc_zstack() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("SwiftUI", "ZStack", 2, 2, comp_stack::<2> as usize as u64))
}
extern "C" fn comp_env_key_mod(md: u64, _ctx: u64, _pat: u64) -> generic::MetadataDependency {
    // Darwin SwiftUI._EnvironmentKeyWritingModifier<Value> layout: { keyPath: WritableKeyPath (8B), value: Value }
    init_struct_fields(md, 24, &[super::swiftui_env::md_native_ref(), rd64(md + 16)])
}
fn desc_env_key_mod() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("SwiftUI", "_EnvironmentKeyWritingModifier", 1, 2, comp_env_key_mod as usize as u64))
}
fn desc_variadic_tree() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("SwiftUI", "_VariadicView.Tree", 3, 2, comp_variadic_tree as usize as u64))
}
fn desc_progress_view() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("SwiftUI", "ProgressView", 2, 2, comp_struct_2_args as usize as u64))
}

extern "C" fn vw_obs_destroy(p: u64, _md: u64) {
    let o = rd64(p + 8);
    if o >= 0x1000 {
        heap::swift_release(o);
    }
}
extern "C" fn vw_obs_init_copy(d: u64, s: u64, _md: u64) -> u64 {
    wr64(d, rd64(s));
    let o = rd64(s + 8);
    if o >= 0x1000 {
        heap::swift_retain(o);
    }
    wr64(d + 8, o);
    d
}
extern "C" fn vw_obs_assign_copy(d: u64, s: u64, _md: u64) -> u64 {
    let old = rd64(d + 8);
    let new = rd64(s + 8);
    if new >= 0x1000 {
        heap::swift_retain(new);
    }
    wr64(d, rd64(s));
    wr64(d + 8, new);
    if old >= 0x1000 {
        heap::swift_release(old);
    }
    d
}
extern "C" fn vw_obs_init_take(d: u64, s: u64, _md: u64) -> u64 {
    wr64(d, rd64(s));
    wr64(d + 8, rd64(s + 8));
    d
}
extern "C" fn vw_obs_assign_take(d: u64, s: u64, _md: u64) -> u64 {
    let old = rd64(d + 8);
    wr64(d, rd64(s));
    wr64(d + 8, rd64(s + 8));
    if old >= 0x1000 {
        heap::swift_release(old);
    }
    d
}

/// `ObservedObject<T>`: `{ _seed: Int, wrappedValue: T }`.
extern "C" fn comp_observed_object(md: u64, _ctx: u64, _pat: u64) -> generic::MetadataDependency {
    metadata::init_generic_struct(md, 4, &[stdlib::md_int(), complete_arg(md, 0)]);
    generic::MetadataDependency { metadata: 0, required_state: 0 }
}
pub(crate) fn desc_observed_object() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("SwiftUI", "ObservedObject", 2, 2, comp_observed_object as *const () as u64))
}
/// `StateObject<T>`: `{ storage: enum { initially(() -> T), object(ObservedObject<T>) } }`.
extern "C" fn comp_state_object(md: u64, _ctx: u64, _pat: u64) -> generic::MetadataDependency {
    let thunk = metadata::opaque_metadata(metadata::builtins().thick_func);
    let observed = super::gtype::instantiate(desc_observed_object(), &[complete_arg(md, 0)]);
    metadata::init_generic_enum(md, &[thunk, observed], 0);
    abi::wr32(md + 32, 0);
    generic::MetadataDependency { metadata: 0, required_state: 0 }
}
/// One stored reference to the observed object.
extern "C" fn comp_object_wrapper(md: u64, _ctx: u64, _pat: u64) -> generic::MetadataDependency {
    metadata::init_generic_struct(md, 4, &[complete_arg(md, 0)]);
    generic::MetadataDependency { metadata: 0, required_state: 0 }
}
extern "C" fn ma_observed_object(req: u64, a: u64, b: u64, c: u64) -> metadata::MetadataResponse {
    super::gtype::access(req, desc_observed_object(), [a, b, c])
}

fn desc_observed_object_wrapper() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("SwiftUI", "ObservedObject.Wrapper", 2, 1, comp_object_wrapper as *const () as u64))
}
extern "C" fn ma_observed_object_wrapper(req: u64, a: u64, b: u64, c: u64) -> metadata::MetadataResponse {
    super::gtype::access(req, desc_observed_object_wrapper(), [a, b, c])
}

fn desc_state_object() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("SwiftUI", "StateObject", 2, 1, comp_state_object as *const () as u64))
}
extern "C" fn ma_state_object(req: u64, a: u64, b: u64, c: u64) -> metadata::MetadataResponse {
    super::gtype::access(req, desc_state_object(), [a, b, c])
}

fn desc_bindable() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("SwiftUI", "Bindable", false, 1, metadata::builtins().native, 0))
}
extern "C" fn ma_bindable(req: u64, a: u64, b: u64, c: u64) -> metadata::MetadataResponse {
    super::gtype::access(req, desc_bindable(), [a, b, c])
}

/// `Binding<Value>`: `{ transaction: Transaction, location: AnyLocation<Value>, _value: Value }`.
/// A transaction is one optional reference, so 0 is a valid (empty) one.
extern "C" fn comp_binding(md: u64, _ctx: u64, _pat: u64) -> generic::MetadataDependency {
    let native = metadata::opaque_metadata(metadata::builtins().native);
    metadata::init_generic_struct(md, 3, &[stdlib::md_optional(native), native, complete_arg(md, 0)]);
    generic::MetadataDependency { metadata: 0, required_state: 0 }
}
fn desc_binding() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_struct_desc("SwiftUI", "Binding", 1, 3, comp_binding as *const () as u64))
}
extern "C" fn ma_binding(req: u64, a: u64, b: u64, c: u64) -> metadata::MetadataResponse {
    super::gtype::access(req, desc_binding(), [a, b, c])
}

fn t_hosting_scene_bridging_options() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "NSHostingSceneBridgingOptions", false, metadata::builtins().i64))
}
fn t_hosting_sizing_options() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "NSHostingSizingOptions", false, metadata::builtins().i64))
}
fn t_safe_area_regions() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "SafeAreaRegions", false, metadata::builtins().i64))
}

pub fn desc_nshosting_view() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("SwiftUI", "NSHostingView", false, 1, metadata::builtins().unknown, 0))
}
pub fn desc_nshosting_controller() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("SwiftUI", "NSHostingController", false, 1, metadata::builtins().unknown, 0))
}

fn hosting_classes() -> &'static Mutex<HashMap<(bool, u64), u64>> {
    static M: OnceLock<Mutex<HashMap<(bool, u64), u64>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}
fn hosting_class_content_ty() -> &'static Mutex<HashMap<u64, u64>> {
    static M: OnceLock<Mutex<HashMap<u64, u64>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn hosting_class_for(is_controller: bool, content_ty: u64) -> u64 {
    ensure();
    let mut map = hosting_classes().lock().unwrap();
    if let Some(&cls) = map.get(&(is_controller, content_ty)) {
        return cls;
    }
    let base_name = if is_controller { "NSHostingController" } else { "NSHostingView" };
    let base = objc::class_by_name(base_name);
    let cls = if base != 0 {
        let name = format!("{base_name}<{content_ty:#x}>");
        objc::define_class(&name, base, 16)
    } else {
        0
    };
    if cls != 0 {
        map.insert((is_controller, content_ty), cls);
        hosting_class_content_ty().lock().unwrap().insert(cls, content_ty);
    }
    cls
}

pub extern "C" fn ma_nshosting_view(_req: u64, content_ty: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: hosting_class_for(false, content_ty), state: metadata::STATE_COMPLETE }
}

pub extern "C" fn ma_nshosting_controller(_req: u64, content_ty: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: hosting_class_for(true, content_ty), state: metadata::STATE_COMPLETE }
}

struct StoredRootView {
    content_ty: u64,
    buf: u64,
}

fn stored_root_views() -> &'static Mutex<HashMap<u64, StoredRootView>> {
    static M: OnceLock<Mutex<HashMap<u64, StoredRootView>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn save_root_view(host_obj: u64, root_view_ptr: u64, take: bool) {
    if host_obj == 0 || root_view_ptr < 0x1000 {
        return;
    }
    let cls = objc::object_get_class(host_obj);
    let content_ty = hosting_class_content_ty().lock().unwrap().get(&cls).copied().unwrap_or(0);
    if content_ty < 0x1000 {
        return;
    }
    if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
        eprintln!("obuntu-mac: [ui] NSHosting save_root_view host={host_obj:#x} content={}", generic::type_name(content_ty, true));
    }
    let sz = metadata::size_of(content_ty).max(8);
    let am = metadata::align_mask_of(content_ty).max(7);
    let buf = heap::swift_slowAlloc(sz, am);
    if take {
        metadata::vwt_init_with_take(content_ty, buf, root_view_ptr);
    } else {
        metadata::vwt_init_with_copy(content_ty, buf, root_view_ptr);
    }
    if let Some(old) = stored_root_views().lock().unwrap().insert(host_obj, StoredRootView { content_ty, buf }) {
        if old.buf != 0 && old.content_ty >= 0x1000 {
            metadata::vwt_destroy(old.content_ty, old.buf);
            heap::swift_slowDealloc(old.buf, 0, 0);
        }
    }
}

/// Evaluate a live SwiftUI `View` instance `(ty, val_ptr)` into a `UiNode` tree by
/// walking primitive SwiftUI types and invoking `View.body` protocol witnesses.
pub fn evaluate_view(ty: u64, val_ptr: u64, depth: usize) -> UiNode {
    if depth >= 96 || ty < 0x1000 || val_ptr < 0x1000 {
        return UiNode::Empty;
    }
    let dbg = std::env::var_os("OBUNTU_MAC_DEBUG").is_some();
    if dbg {
        eprintln!(
            "obuntu-mac: [sui] eval depth={depth} ty={} val={val_ptr:#x} w0={:#x} w1={:#x}",
            generic::type_name(ty, true),
            rd64(val_ptr),
            rd64(val_ptr + 8),
        );
    }
    let kind = metadata::kind(ty);
    if kind == metadata::K_OPTIONAL {
        let wrapped = rd64(ty + 16);
        if wrapped < 0x1000 {
            return UiNode::Empty;
        }
        let tag = metadata::vwt_get_tag_sp(wrapped, val_ptr, 1);
        return if tag == 0 { evaluate_view(wrapped, val_ptr, depth + 1) } else { UiNode::Empty };
    }
    let d = generic::descriptor_of(ty);
    if d == t_empty_view().0 {
        return UiNode::Empty;
    }
    if d == t_spacer().0 {
        return UiNode::Spacer;
    }
    if d == t_text().0 || d == t_color().0 || d == t_image().0 {
        if let Some(node) = load_ui_node(rd64(val_ptr)) {
            return node;
        }
    }
    if d == t_text().0 {
        let w0 = rd64(val_ptr);
        let w1 = rd64(val_ptr + 8);
        let tag = unsafe { *(val_ptr.wrapping_add(16) as *const u8) };
        let is_small = ((w1 >> 60) & 0xf) == 0xe && ((w1 >> 56) & 0xf) <= 15;
        let is_large = (w0 & 0x0000_ffff_ffff_ffff) <= 65536
            && (w1 & 0x00ff_ffff_ffff_ffff) >= 0x10000
            && (w1 & 0x00ff_ffff_ffff_ffff) < 0x0000_7fff_ffff_0000;
        let s = if tag == 0 && (is_small || is_large) {
            stdlib::string_to_rust(w0, w1)
        } else if w0 >= 0x1000 {
            super::foundation_ext::read_attr_str(w0)
        } else {
            String::new()
        };
        let style_obj = rd64(val_ptr + 24);
        let (font_size, color_rgba) = super::swiftui_ext::text_style_of(style_obj);
        return UiNode::Text { content: s, font_size, color_rgba };
    }
    if d == desc_geometry_reader() {
        let w0 = rd64(val_ptr);
        if let Some(node) = load_ui_node(w0) {
            return node;
        }
        let cl_fn = w0;
        let cl_ctx = rd64(val_ptr + 8);
        let content_ty = rd64(ty + 16);
        if cl_fn >= 0x1000 && content_ty >= 0x1000 {
            let (hw, hh) = current_host_size();
            let sz = metadata::size_of(content_ty).max(16);
            let am = metadata::align_mask_of(content_ty).max(7);
            let buf = heap::swift_slowAlloc(sz + 64, am);
            unsafe { std::ptr::write_bytes(buf as *mut u8, 0, sz + 64) };
            let proxy: [f64; 4] = [0.0, 0.0, hw, hh];
            let mut sc = abi::SwiftCall {
                func: cl_fn,
                self_: cl_ctx,
                indirect: buf,
                gpr: [proxy.as_ptr() as u64, 0, 0, 0, 0, 0],
                ..Default::default()
            };
            abi::invoke(&mut sc);
            if rd64(buf) == 0 && sc.ret[0] != 0 && sz <= 32 {
                for i in 0..(sz / 8).min(4) {
                    wr64(buf + (i * 8) as u64, sc.ret[i]);
                }
            }
            let n = evaluate_view(content_ty, buf, depth + 1);
            metadata::vwt_destroy(content_ty, buf);
            heap::swift_slowDealloc(buf, sz + 64, am);
            return n;
        }
        return UiNode::Empty;
    }
    if d == t_color().0 {
        let cg = rd64(val_ptr);
        if let Some((r, g, b, a)) = super::swiftui_ext::cgcolor_to_rgba(cg) {
            return UiNode::ColorFill(r, g, b, a);
        }
        return UiNode::Empty;
    }
    if d == t_image().0 {
        let box_obj = rd64(val_ptr);
        if let Some(node) = load_ui_node(box_obj) {
            return node;
        }
        if let Some(node) = super::swiftui_ext::image_node_of(box_obj) {
            return node;
        }
        return UiNode::Image(String::new());
    }
    if d == desc_shape_view() {
        let shape_ty = rd64(ty + 16);
        let style_ty = rd64(ty + 24);
        let style_off = abi::rd32(ty + 52) as u64;
        let shape_name = generic::type_name(shape_ty, false);
        let style_name = generic::type_name(style_ty, false);
        let is_circle = shape_name.contains("Circle") || shape_name.contains("Ellipse");
        let corner_radius = if shape_name.contains("RoundedRectangle") {
            let r = f64::from_bits(rd64(val_ptr));
            if r.is_finite() && r > 0.0 && r < 200.0 { r } else { 8.0 }
        } else {
            0.0
        };
        let sp = val_ptr + style_off;
        if style_ty == t_color().1 {
            let cg = rd64(sp);
            if let Some(rgba) = super::swiftui_ext::cgcolor_to_rgba(cg) {
                return UiNode::ShapeFill(FillSpec::Solid { rgba, corner_radius, circle: is_circle, blur_radius: 0.0 });
            }
        } else if style_name.contains("RadialGradient") {
            let grad_box = rd64(sp);
            if let Some(stops) = super::swiftui_ext::gradient_stops_of(grad_box) {
                let cx = f64::from_bits(rd64(sp + 8));
                let cy = f64::from_bits(rd64(sp + 16));
                let sr = f64::from_bits(rd64(sp + 24));
                let er = f64::from_bits(rd64(sp + 32));
                return UiNode::ShapeFill(FillSpec::RadialGradient {
                    stops,
                    center: (if cx.is_finite() { cx } else { 0.5 }, if cy.is_finite() { cy } else { 0.5 }),
                    start_r: sr,
                    end_r: er,
                    circle: is_circle,
                });
            }
        } else if style_name.contains("LinearGradient") {
            let grad_box = rd64(sp);
            if let Some(stops) = super::swiftui_ext::gradient_stops_of(grad_box) {
                let sx = f64::from_bits(rd64(sp + 8));
                let sy = f64::from_bits(rd64(sp + 16));
                let ex = f64::from_bits(rd64(sp + 24));
                let ey = f64::from_bits(rd64(sp + 32));
                return UiNode::ShapeFill(FillSpec::LinearGradient {
                    stops,
                    start: (if sx.is_finite() { sx } else { 0.5 }, if sy.is_finite() { sy } else { 0.0 }),
                    end: (if ex.is_finite() { ex } else { 0.5 }, if ey.is_finite() { ey } else { 1.0 }),
                });
            }
        } else if style_name.contains("HierarchicalShapeStyle") || style_name.contains("ForegroundStyle") {
            return UiNode::ShapeFill(FillSpec::Solid {
                rgba: (1.0, 1.0, 1.0, 0.14),
                corner_radius,
                circle: is_circle,
                blur_radius: 0.0,
            });
        }
        return UiNode::Empty;
    }
    if d == desc_progress_view() {
        return UiNode::Progress { value: None };
    }
    {
        let tname = generic::type_name(ty, false);
        if tname == "RadialGradient" {
            let grad_box = rd64(val_ptr);
            if let Some(stops) = super::swiftui_ext::gradient_stops_of(grad_box) {
                let cx = f64::from_bits(rd64(val_ptr + 8));
                let cy = f64::from_bits(rd64(val_ptr + 16));
                let sr = f64::from_bits(rd64(val_ptr + 24));
                let er = f64::from_bits(rd64(val_ptr + 32));
                return UiNode::ShapeFill(FillSpec::RadialGradient {
                    stops,
                    center: (if cx.is_finite() { cx } else { 0.5 }, if cy.is_finite() { cy } else { 0.5 }),
                    start_r: sr,
                    end_r: er,
                    circle: false,
                });
            }
        } else if tname == "LinearGradient" {
            let grad_box = rd64(val_ptr);
            if let Some(stops) = super::swiftui_ext::gradient_stops_of(grad_box) {
                let sx = f64::from_bits(rd64(val_ptr + 8));
                let sy = f64::from_bits(rd64(val_ptr + 16));
                let ex = f64::from_bits(rd64(val_ptr + 24));
                let ey = f64::from_bits(rd64(val_ptr + 32));
                return UiNode::ShapeFill(FillSpec::LinearGradient {
                    stops,
                    start: (if sx.is_finite() { sx } else { 0.5 }, if sy.is_finite() { sy } else { 0.0 }),
                    end: (if ex.is_finite() { ex } else { 0.5 }, if ey.is_finite() { ey } else { 1.0 }),
                });
            }
        }
    }
    if d == desc_tuple_view() {
        let tuple_ty = rd64(ty + 16);
        if tuple_ty >= 0x1000 && metadata::kind(tuple_ty) == metadata::K_TUPLE {
            let n = metadata::tuple_count(tuple_ty);
            let mut children = Vec::with_capacity(n);
            for i in 0..n {
                let (et, off) = metadata::tuple_elt(tuple_ty, i);
                children.push(evaluate_view(et, val_ptr + off as u64, depth + 1));
            }
            return UiNode::VStack { spacing: 4.0, alignment: 1, children };
        }
        return UiNode::Empty;
    }
    if d == desc_vstack() || d == desc_hstack() || d == desc_zstack() {
        let content_ty = rd64(ty + 16);
        let content_off = super::gtype::field_offset(ty, 1);
        let inner = evaluate_view(content_ty, val_ptr + content_off, depth + 1);
        let children = match inner {
            UiNode::VStack { children, .. } => children,
            UiNode::Empty => Vec::new(),
            other => vec![other],
        };
        return if d == desc_vstack() {
            let align = rd64(val_ptr);
            let alignment = if align <= 2 { align as u8 } else { 1 };
            let raw_sp = f64::from_bits(rd64(val_ptr + 8));
            let sp_none = rd64(val_ptr + 16) & 1;
            let spacing = if sp_none == 0 && raw_sp.is_finite() && raw_sp >= 0.0 && raw_sp < 200.0 && (raw_sp == 0.0 || raw_sp >= 0.5) {
                raw_sp
            } else {
                8.0
            };
            UiNode::VStack { spacing, alignment, children }
        } else if d == desc_hstack() {
            let align = rd64(val_ptr);
            let alignment = if align <= 2 { align as u8 } else { 1 };
            let raw_sp = f64::from_bits(rd64(val_ptr + 8));
            let sp_none = rd64(val_ptr + 16) & 1;
            let spacing = if sp_none == 0 && raw_sp.is_finite() && raw_sp >= 0.0 && raw_sp < 200.0 && (raw_sp == 0.0 || raw_sp >= 0.5) {
                raw_sp
            } else {
                8.0
            };
            UiNode::HStack { spacing, alignment, children }
        } else {
            let ah = rd64(val_ptr);
            let av = rd64(val_ptr + 8);
            UiNode::ZStack {
                align_h: if ah <= 2 { ah as u8 } else { 1 },
                align_v: if av <= 2 { av as u8 } else { 1 },
                children,
            }
        };
    }
    if d == desc_variadic_tree() {
        let root_ty = rd64(ty + 16);
        let content_ty = rd64(ty + 24);
        let content_off = abi::rd32(ty + 44) as u64;
        let inner = evaluate_view(content_ty, val_ptr + content_off, depth + 1);
        let children = match inner {
            UiNode::VStack { children, .. } => children,
            UiNode::Empty => Vec::new(),
            other => vec![other],
        };
        let rname = generic::type_name(root_ty, false);
        let a0 = rd64(val_ptr);
        let align = if a0 <= 2 { a0 as u8 } else { 1 };
        let raw_sp = f64::from_bits(rd64(val_ptr + 8));
        let sp_none = rd64(val_ptr + 16) & 1;
        let spacing = if sp_none == 0 && raw_sp.is_finite() && raw_sp >= 0.0 && raw_sp < 200.0 && (raw_sp == 0.0 || raw_sp >= 0.5) {
            raw_sp
        } else {
            8.0
        };
        return if rname.contains("HStack") {
            UiNode::HStack { spacing, alignment: align, children }
        } else if rname.contains("ZStack") {
            let av = rd64(val_ptr + 8);
            UiNode::ZStack { align_h: align, align_v: if av <= 2 { av as u8 } else { 1 }, children }
        } else {
            UiNode::VStack { spacing, alignment: align, children }
        };
    }
    if d == desc_modified_content() {
        let content_ty = rd64(ty + 16);
        let mod_ty = rd64(ty + 24);
        let mod_off = abi::rd32(ty + 36) as u64;
        // Environment writes apply to everything evaluated below the modifier.
        if let Some(env) = super::swiftui_env::environment_for_modifier(mod_ty, val_ptr + mod_off) {
            return super::swiftui_env::with_env(env, || evaluate_view(content_ty, val_ptr, depth + 1));
        }
        let child = evaluate_view(content_ty, val_ptr, depth + 1);
        if mod_ty == t_frame_layout().1 {
            let mp = val_ptr + mod_off;
            let raw_w = f64::from_bits(rd64(mp));
            let raw_h = f64::from_bits(rd64(mp + 16));
            let w = if rd64(mp + 8) == 0 && raw_w.is_finite() && raw_w > 0.5 && raw_w < 10000.0 {
                Some(raw_w)
            } else {
                None
            };
            let h = if rd64(mp + 24) == 0 && raw_h.is_finite() && raw_h > 0.5 && raw_h < 10000.0 {
                Some(raw_h)
            } else {
                None
            };
            if w.is_none() && h.is_none() {
                return child;
            }
            return UiNode::Framed { width: w, height: h, child: Box::new(child) };
        }
        if mod_ty == t_flex_frame().1 {
            let mp = val_ptr + mod_off;
            let pick_flex = |off: u64| -> Option<f64> {
                if (rd64(mp + off + 8) & 1) == 0 {
                    let v = f64::from_bits(rd64(mp + off));
                    if v.is_infinite() && v.is_sign_positive() {
                        Some(f64::INFINITY)
                    } else if v.is_finite() && v > 0.5 && v < 10000.0 {
                        Some(v)
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            let _ = pick_flex;
            return flex_framed_node(mp, child);
        }
        if mod_ty == t_padding_layout().1 {
            let mp = val_ptr + mod_off;
            let edges = rd64(mp) & 0xf;
            let top = f64::from_bits(rd64(mp + 8));
            let leading = f64::from_bits(rd64(mp + 16));
            let bottom = f64::from_bits(rd64(mp + 24));
            let trailing = f64::from_bits(rd64(mp + 32));
            let d = |v: f64| if v.is_finite() && (v == 0.0 || (v >= 0.5 && v < 400.0)) { v } else { 12.0 };
            return UiNode::Padded {
                top: if edges & 1 != 0 { d(top) } else { 0.0 },
                leading: if edges & 2 != 0 { d(leading) } else { 0.0 },
                bottom: if edges & 4 != 0 { d(bottom) } else { 0.0 },
                trailing: if edges & 8 != 0 { d(trailing) } else { 0.0 },
                child: Box::new(child),
            };
        }
        let mod_d = generic::descriptor_of(mod_ty);
        if mod_d == desc_overlay_modifier() {
            let overlay_ty = rd64(mod_ty + 16);
            let align_off = abi::rd32(mod_ty + 36) as u64;
            let ah = rd64(val_ptr + mod_off + align_off);
            let av = rd64(val_ptr + mod_off + align_off + 8);
            let overlay = evaluate_view(overlay_ty, val_ptr + mod_off, depth + 1);
            return UiNode::ZStack {
                align_h: if ah <= 2 { ah as u8 } else { 1 },
                align_v: if av <= 2 { av as u8 } else { 1 },
                children: vec![child, overlay],
            };
        }
        if mod_d == desc_background_modifier() {
            let bg_ty = rd64(mod_ty + 16);
            let align_off = abi::rd32(mod_ty + 36) as u64;
            let ah = rd64(val_ptr + mod_off + align_off);
            let av = rd64(val_ptr + mod_off + align_off + 8);
            let bg = evaluate_view(bg_ty, val_ptr + mod_off, depth + 1);
            return UiNode::ZStack {
                align_h: if ah <= 2 { ah as u8 } else { 1 },
                align_v: if av <= 2 { av as u8 } else { 1 },
                children: vec![bg, child],
            };
        }
        if mod_d == desc_bg_style_mod() {
            let cg = rd64(val_ptr + mod_off);
            if let Some(rgba) = super::swiftui_ext::cgcolor_to_rgba(cg) {
                return UiNode::Background { rgba, corner_radius: 0.0, child: Box::new(child) };
            }
        }
        let mname = generic::type_name(mod_ty, false);
        if dbg {
            let mp = val_ptr + mod_off;
            eprintln!(
                "obuntu-mac: [sui] mod depth={depth} mod_ty={mname} off={mod_off:#x} m0={:#x} m1={:#x}",
                rd64(mp),
                rd64(mp + 8)
            );
        }
        if mname.ends_with("_AppearanceActionModifier") {
            let mp = val_ptr + mod_off;
            let appear_fn = rd64(mp);
            let appear_ctx = rd64(mp + 8);
            fire_on_appear_once(appear_fn, appear_ctx);
        } else if mname.ends_with("_TaskModifier")
            || mname.ends_with("_TaskModifier2")
            || mname.ends_with("_TaskValueModifier")
            || mname.ends_with("_TaskValueModifier2")
        {
            let mp = val_ptr + mod_off;
            let task_fn = rd64(mp);
            let task_ctx = rd64(mp + 8);
            fire_task_once(task_fn, task_ctx);
        }
        if mname.ends_with("_OpacityEffect") {
            let alpha = f64::from_bits(rd64(val_ptr + mod_off));
            if alpha.is_finite() && alpha <= 0.01 {
                return UiNode::Empty;
            }
        }
        if mname.ends_with("_OffsetEffect") {
            let mp = val_ptr + mod_off;
            let dx = f64::from_bits(rd64(mp));
            let dy = f64::from_bits(rd64(mp + 8));
            if dx.is_finite() && dy.is_finite() && dx.abs() < 4000.0 && dy.abs() < 4000.0 && (dx.abs() > 0.5 || dy.abs() > 0.5) {
                // Only visually offset shape/gradient/image overlays (preserving layout flow for text/controls)
                fn contains_shape_or_image(n: &UiNode) -> bool {
                    match n {
                        UiNode::ShapeFill(_) | UiNode::ColorFill(..) | UiNode::Image(_) | UiNode::ImageObj(_) => true,
                        UiNode::Framed { child, .. } | UiNode::Offset { child, .. } | UiNode::Padded { child, .. } => contains_shape_or_image(child),
                        _ => false,
                    }
                }
                if contains_shape_or_image(&child) {
                    return UiNode::Offset { dx, dy, child: Box::new(child) };
                }
            }
        }
        if mname.ends_with("_BlurEffect") {
            let radius = f64::from_bits(rd64(val_ptr + mod_off));
            if radius.is_finite() && radius > 1.0 && radius < 1000.0 {
                fn apply_blur(n: UiNode, r: f64) -> UiNode {
                    match n {
                        UiNode::ShapeFill(FillSpec::Solid { rgba, corner_radius, circle, .. }) => {
                            UiNode::ShapeFill(FillSpec::Solid { rgba, corner_radius, circle, blur_radius: r })
                        }
                        UiNode::Framed { width, height, child } => {
                            UiNode::Framed { width, height, child: Box::new(apply_blur(*child, r)) }
                        }
                        UiNode::Offset { dx, dy, child } => {
                            UiNode::Offset { dx, dy, child: Box::new(apply_blur(*child, r)) }
                        }
                        other => other,
                    }
                }
                return apply_blur(child, radius);
            }
        }
        return child;
    }
    if d == desc_group() {
        let content_ty = rd64(ty + 16);
        return evaluate_view(content_ty, val_ptr, depth + 1);
    }
    if d == desc_conditional_content() || d == desc_conditional_storage() {
        let first_ty = rd64(ty + 16);
        let second_ty = rd64(ty + 24);
        if first_ty >= 0x1000 && second_ty >= 0x1000 {
            let tag = metadata::vwt_get_enum_tag(ty, val_ptr);
            if dbg {
                eprintln!(
                    "obuntu-mac: [sui] cond depth={depth} tag={tag} first={} second={} size={} sizes={}/{} bytes={}",
                    generic::type_name(first_ty, true),
                    generic::type_name(second_ty, true),
                    metadata::size_of(ty),
                    metadata::size_of(first_ty),
                    metadata::size_of(second_ty),
                    (0..metadata::size_of(ty).min(160)).map(|i| format!("{:02x}", abi::rd8(val_ptr + i as u64))).collect::<String>()
                );
            }
            return if tag == 0 {
                evaluate_view(first_ty, val_ptr, depth + 1)
            } else {
                evaluate_view(second_ty, val_ptr, depth + 1)
            };
        }
        return UiNode::Empty;
    }
    // Leaf / handle-backed SwiftUI views (Button, AnyView, TextField, SecureField, Toggle, ScrollView, Label, etc.).
    if let Some(node) = load_ui_node(rd64(val_ptr)) {
        return node;
    }
    // User-defined View: resolve `SwiftUI.View` conformance and invoke `var body: Body { get }`.
    let wt = conformance::swift_conformsToProtocol2(ty, proto_view());
    if wt < 0x1000 {
        if dbg {
            eprintln!("obuntu-mac: [sui] no View conformance for {}", generic::type_name(ty, true));
        }
        return UiNode::Empty;
    }
    let body_req = desc::protocol_requirements_start(proto_view());
    let req_base = body_req - 8;
    let body_ty = conformance::swift_getAssociatedTypeWitness(0, wt, ty, req_base, body_req).value;
    if body_ty < 0x1000 || body_ty == stdlib::md_never() {
        if dbg {
            eprintln!("obuntu-mac: [sui] body_ty={body_ty:#x} (primitive/Never) for {}", generic::type_name(ty, true));
        }
        return UiNode::Empty;
    }
    let body_fn = rd64(wt + 24);
    if body_fn < 0x1000 {
        if dbg {
            eprintln!("obuntu-mac: [sui] null body_fn in wt={wt:#x} for {}", generic::type_name(ty, true));
        }
        return UiNode::Empty;
    }
    let sz = metadata::size_of(body_ty).max(16);
    let am = metadata::align_mask_of(body_ty).max(7);
    let alloc_sz = sz + 128;
    let body_buf = heap::swift_slowAlloc(alloc_sz, am);
    unsafe { std::ptr::write_bytes(body_buf as *mut u8, 0, alloc_sz) };
    if dbg {
        eprintln!(
            "obuntu-mac: [sui] calling body_fn={} for {} -> body_ty={} (sz={sz})",
            crate::loader::describe_mac_only(body_fn),
            generic::type_name(ty, true),
            generic::type_name(body_ty, true),
        );
    }
    let mut sc = abi::SwiftCall {
        func: body_fn,
        self_: val_ptr,
        indirect: body_buf,
        gpr: [ty, wt, 0, 0, 0, 0],
        ..Default::default()
    };
    abi::invoke(&mut sc);
    let node = evaluate_view(body_ty, body_buf, depth + 1);
    metadata::vwt_destroy(body_ty, body_buf);
    heap::swift_slowDealloc(body_buf, alloc_sz, am);
    node
}

fn materialize_stored_root(host_obj: u64, hv: u64, w: f64, h: f64) {
    if std::env::var("OBUNTU_MAC_SWIFTUI_EVAL").as_deref() == Ok("0") || host_obj == 0 || hv == 0 {
        return;
    }
    let stored = stored_root_views().lock().unwrap().get(&host_obj).map(|s| (s.content_ty, s.buf));
    let Some((content_ty, buf)) = stored else { return };
    if content_ty < 0x1000 || buf < 0x1000 {
        return;
    }
    HAS_ACTIVE_HOSTS.store(true, Ordering::Release);
    let prev_host = ACTIVE_HOST.with(|c| c.replace(host_obj));
    let prev_size = CURRENT_HOST_SIZE.with(|c| c.replace((w, h)));
    let node = super::observation::with_observation_tracking(
        || {
            begin_pass();
            evaluate_view(content_ty, buf, 0)
        },
        || schedule_recompute_all(),
    );
    CURRENT_HOST_SIZE.with(|c| c.set(prev_size));
    ACTIVE_HOST.with(|c| c.set(prev_host));
    materialize_into_nsview(hv, &node, 0.0, 0.0, w, h);
    if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
        let nsub = crate::frameworks::appkit::view::subviews(hv).len();
        eprintln!("obuntu-mac: [sui] materialized host={host_obj:#x} hv={hv:#x} ({w}x{h}) subviews={nsub} root={node:?}");
    }
    host_states().lock().unwrap().insert(hv, HostState { host_obj, root: node, width: w, height: h });
}

fn init_hosting_controller(self_obj: u64, root_view_ptr: u64) -> u64 {
    if self_obj == 0 {
        return 0;
    }
    ensure();
    let inst = unsafe { objc::msg_send(self_obj, "initWithNibName:bundle:", &[0, 0]) };
    let hc = if inst != 0 { inst } else { self_obj };
    save_root_view(hc, root_view_ptr, true);
    let existing_view = unsafe { objc::msg_send(hc, "viewIfLoaded", &[]) };
    if existing_view == 0 {
        let hv_cls = objc::class_by_name("NSHostingView");
        if hv_cls != 0 {
            let hv = unsafe { objc::msg_send(objc::msg_send(hv_cls, "alloc", &[]), "init", &[]) };
            if hv != 0 {
                set_view_frame(hv, Rect { x: 0.0, y: 0.0, w: 960.0, h: 720.0 });
                materialize_stored_root(hc, hv, 960.0, 720.0);
                unsafe { objc::msg_send(hc, "setView:", &[hv]) };
            }
        }
    }
    hc
}

fn init_hosting_view(self_obj: u64, root_view_ptr: u64) -> u64 {
    if self_obj == 0 {
        return 0;
    }
    ensure();
    let inst = unsafe { objc::msg_send(self_obj, "init", &[]) };
    let hv = if inst != 0 { inst } else { self_obj };
    save_root_view(hv, root_view_ptr, true);
    set_view_frame(hv, Rect { x: 0.0, y: 0.0, w: 800.0, h: 600.0 });
    materialize_stored_root(hv, hv, 800.0, 600.0);
    hv
}

extern "C" fn body_hc_init_root(f: &mut abi::Frame) {
    f.ret1(init_hosting_controller(f.self_, f.arg(0)));
}
crate::swift_entry!(obuntu_sui_hc_init_root, body_hc_init_root);

extern "C" fn body_hc_alloc_init_root(f: &mut abi::Frame) {
    let cls = f.self_;
    let inst = if cls != 0 { unsafe { objc::msg_send(cls, "alloc", &[]) } } else { 0 };
    f.ret1(init_hosting_controller(inst, f.arg(0)));
}
crate::swift_entry!(obuntu_sui_hc_alloc_init_root, body_hc_alloc_init_root);

extern "C" fn body_hc_init_coder_root(f: &mut abi::Frame) {
    f.ret1(init_hosting_controller(f.self_, f.arg(1)));
}
crate::swift_entry!(obuntu_sui_hc_init_coder_root, body_hc_init_coder_root);

extern "C" fn body_hv_init_root(f: &mut abi::Frame) {
    f.ret1(init_hosting_view(f.self_, f.arg(0)));
}
crate::swift_entry!(obuntu_sui_hv_init_root, body_hv_init_root);

extern "C" fn body_hv_alloc_init_root(f: &mut abi::Frame) {
    let cls = f.self_;
    let inst = if cls != 0 { unsafe { objc::msg_send(cls, "alloc", &[]) } } else { 0 };
    f.ret1(init_hosting_view(inst, f.arg(0)));
}
crate::swift_entry!(obuntu_sui_hv_alloc_init_root, body_hv_alloc_init_root);

extern "C" fn body_hv_init_coder_root(f: &mut abi::Frame) {
    f.ret1(init_hosting_view(f.self_, f.arg(1)));
}
crate::swift_entry!(obuntu_sui_hv_init_coder_root, body_hv_init_coder_root);

extern "C" fn body_host_root_view_get(f: &mut abi::Frame) {
    let out = f.indirect;
    if out < 0x1000 || f.self_ == 0 {
        return;
    }
    if let Some(st) = stored_root_views().lock().unwrap().get(&f.self_) {
        if st.buf != 0 && st.content_ty >= 0x1000 {
            metadata::vwt_init_with_copy(st.content_ty, out, st.buf);
        }
    }
}
crate::swift_entry!(obuntu_sui_host_root_view_get, body_host_root_view_get);

extern "C" fn body_host_root_view_set(f: &mut abi::Frame) {
    save_root_view(f.self_, f.arg(0), true);
    schedule_recompute_all();
}
crate::swift_entry!(obuntu_sui_host_root_view_set, body_host_root_view_set);

extern "C" fn body_hc_size_that_fits(f: &mut abi::Frame) {
    let w = f64::from_bits(f.xmm[0]);
    let h = f64::from_bits(f.xmm[1]);
    let ow = if w.is_finite() && w > 0.0 && w < 10000.0 { w } else { 800.0 };
    let oh = if h.is_finite() && h > 0.0 && h < 10000.0 { h } else { 600.0 };
    f.fret[0] = ow.to_bits();
    f.fret[1] = oh.to_bits();
}
crate::swift_entry!(obuntu_sui_hc_size_that_fits, body_hc_size_that_fits);

extern "C" fn body_sui_noop(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_sui_noop, body_sui_noop);

extern "C" fn body_optset_val<const VAL: u64>(f: &mut abi::Frame) {
    f.ret1(VAL);
}
crate::swift_entry!(obuntu_sui_opt_1, body_optset_val::<1>);
crate::swift_entry!(obuntu_sui_opt_2, body_optset_val::<2>);
crate::swift_entry!(obuntu_sui_opt_4, body_optset_val::<4>);
crate::swift_entry!(obuntu_sui_opt_8, body_optset_val::<8>);
crate::swift_entry!(obuntu_sui_opt_all, body_optset_val::<0xff>);

// ---------------------------------------------------------------- SwiftUI.Bindable & SwiftUI.Binding

#[derive(Clone)]
enum BindingImpl {
    Closures {
        get_fn: u64,
        get_ctx: u64,
        set_fn: u64,
        set_ctx: u64,
        val_ty: u64,
    },
    KeyPathRef {
        root_obj: u64,
        kp: u64,
        val_ty: u64,
    },
    Constant {
        buf: u64,
        val_ty: u64,
    },
    MutableBox {
        buf: u64,
        val_ty: u64,
    },
    Projected {
        parent_id: u64,
        kp: u64,
        parent_ty: u64,
        val_ty: u64,
    },
}

fn binding_store() -> &'static Mutex<HashMap<u64, BindingImpl>> {
    static M: OnceLock<Mutex<HashMap<u64, BindingImpl>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}
/// A binding's location: a reference-counted object, which is also the key of its entry in the
/// store. When the last copy of the binding goes, so does the entry and what it held.
fn md_location() -> u64 {
    static M: OnceLock<u64> = OnceLock::new();
    *M.get_or_init(|| stdlib::make_class_type("SwiftUI", "_ObuntuLocation", 24, crate::entry_addr!(obuntu_sui_location_destroy)).1)
}
extern "C" fn body_location_destroy(f: &mut abi::Frame) {
    let imp = binding_store().lock().unwrap().remove(&f.self_);
    match imp {
        Some(BindingImpl::Closures { get_ctx, set_ctx, .. }) => {
            heap::swift_release(get_ctx);
            heap::swift_release(set_ctx);
        }
        Some(BindingImpl::KeyPathRef { root_obj, kp, .. }) => {
            heap::swift_unknownObjectRelease(root_obj);
            heap::swift_release(kp);
        }
        Some(BindingImpl::Constant { buf, val_ty }) => {
            metadata::vwt_destroy(val_ty, buf);
            heap::swift_slowDealloc(buf, 0, 0);
        }
        Some(BindingImpl::Projected { parent_id, kp, .. }) => {
            heap::swift_release(parent_id);
            heap::swift_release(kp);
        }
        // the state's own storage
        Some(BindingImpl::MutableBox { .. }) | None => {}
    }
    heap::swift_deallocObject(f.self_, 24, 7);
}
crate::swift_entry!(obuntu_sui_location_destroy, body_location_destroy);

/// A new location (+1); the references inside `imp` are taken.
fn new_location(imp: BindingImpl) -> u64 {
    let obj = heap::swift_allocObject(md_location(), 24, 7);
    wr64(obj + 16, 0);
    binding_store().lock().unwrap().insert(obj, imp);
    obj
}

/// Whether `id` (a location) belongs to a live binding.
pub(crate) fn is_valid_binding(id: u64) -> bool {
    id != 0 && binding_store().lock().unwrap().contains_key(&id)
}

pub(crate) fn make_box_binding(buf: u64, val_ty: u64) -> u64 {
    new_location(BindingImpl::MutableBox { buf, val_ty })
}

/// Writes a `Binding<val_ty>` for `location` (+1, taken) at `out`, with its current value.
pub(crate) fn write_binding(out: u64, location: u64, val_ty: u64) {
    let am = metadata::align_mask_of(val_ty) as u64;
    wr64(out, 0);
    wr64(out + 8, location);
    binding_get_into(location, out + ((16 + am) & !am), val_ty);
}
/// `Value` from what a `Binding` method is passed: `Binding<Value>` or `Value` itself.
fn binding_value_type(md: u64) -> u64 {
    if generic::descriptor_of(md) == desc_binding() { rd64(generic::generic_args_ptr(md)) } else { md }
}

fn binding_get_into(id: u64, out: u64, fallback_ty: u64) {
    if out < 0x1000 {
        return;
    }
    let Some(imp) = binding_store().lock().unwrap().get(&id).cloned() else {
        let ty = fallback_ty;
        if ty >= 0x1000 {
            unsafe { std::ptr::write_bytes(out as *mut u8, 0, metadata::size_of(ty)) };
        }
        return;
    };
    match imp {
        BindingImpl::Closures { get_fn, get_ctx, .. } => {
            if get_fn != 0 {
                let mut sc = abi::SwiftCall { func: get_fn, self_: get_ctx, indirect: out, ..Default::default() };
                abi::invoke(&mut sc);
            }
        }
        BindingImpl::KeyPathRef { root_obj, kp, .. } => {
            if root_obj != 0 && kp != 0 {
                let root_slot = root_obj;
                keypath::get(out, &root_slot as *const u64 as u64, kp);
            }
        }
        BindingImpl::Constant { buf, val_ty } | BindingImpl::MutableBox { buf, val_ty } => {
            if buf != 0 && val_ty >= 0x1000 {
                metadata::vwt_init_with_copy(val_ty, out, buf);
            }
        }
        BindingImpl::Projected { parent_id, kp, parent_ty, .. } => {
            if parent_ty >= 0x1000 && kp != 0 {
                let sz = metadata::size_of(parent_ty).max(8);
                let am = metadata::align_mask_of(parent_ty).max(7);
                let tmp = heap::swift_slowAlloc(sz, am);
                binding_get_into(parent_id, tmp, parent_ty);
                keypath::get(out, tmp, kp);
                metadata::vwt_destroy(parent_ty, tmp);
                heap::swift_slowDealloc(tmp, 0, 0);
            }
        }
    }
}

fn binding_set_from(id: u64, new_val: u64) {
    if new_val < 0x1000 {
        return;
    }
    let Some(imp) = binding_store().lock().unwrap().get(&id).cloned() else {
        return;
    };
    match imp {
        BindingImpl::Closures { set_fn, set_ctx, .. } => {
            if set_fn != 0 {
                let mut sc = abi::SwiftCall { func: set_fn, self_: set_ctx, ..Default::default() };
                sc.gpr[0] = new_val;
                abi::invoke(&mut sc);
            }
        }
        BindingImpl::KeyPathRef { root_obj, kp, .. } => {
            if root_obj != 0 && kp != 0 {
                let mut root_slot = root_obj;
                keypath::set(&mut root_slot as *mut u64 as u64, kp, new_val);
            }
        }
        BindingImpl::Constant { .. } => {}
        BindingImpl::MutableBox { buf, val_ty } => {
            if buf != 0 && val_ty >= 0x1000 {
                metadata::vwt_assign_with_copy(val_ty, buf, new_val);
            }
        }
        BindingImpl::Projected { parent_id, kp, parent_ty, .. } => {
            if parent_ty >= 0x1000 && kp != 0 {
                let sz = metadata::size_of(parent_ty).max(8);
                let am = metadata::align_mask_of(parent_ty).max(7);
                let tmp = heap::swift_slowAlloc(sz, am);
                binding_get_into(parent_id, tmp, parent_ty);
                keypath::set(tmp, kp, new_val);
                binding_set_from(parent_id, tmp);
                metadata::vwt_destroy(parent_ty, tmp);
                heap::swift_slowDealloc(tmp, 0, 0);
            }
        }
    }
    schedule_recompute_all();
}

fn is_instance_of_class(ptr: u64, target_cls: u64) -> bool {
    if ptr < 0x10000 || ptr >= 0x0000_8000_0000_0000 || (ptr & 7) != 0 {
        return false;
    }
    if target_cls < 0x10000 || target_cls >= 0x0000_8000_0000_0000 || (target_cls & 7) != 0 {
        return false;
    }
    let mut cls = rd64(ptr);
    for _ in 0..24 {
        if cls == target_cls {
            return true;
        }
        if cls < 0x10000 || cls >= 0x0000_8000_0000_0000 || (cls & 7) != 0 {
            return false;
        }
        if !metadata::is_class_kind(cls) {
            return false;
        }
        let sup = metadata::class_superclass(cls);
        if sup == 0 || sup == cls {
            return false;
        }
        cls = sup;
    }
    false
}

/// Extract the `ObservableObject` instance from `ObservedObject<Value>` (`@frozen { _seed, _value }`),
/// which on x86_64 is passed by value in `(arg0, arg1)` with `Value` metadata in `arg2`,
/// or indirectly via `r13 = &self` (where `_value` is at `+8`).
fn observed_object_from_frame(f: &abi::Frame) -> u64 {
    let val_md = f.arg(2);
    if is_instance_of_class(f.arg(1), val_md) {
        return f.arg(1);
    }
    if f.self_ >= 0x10000 && f.self_ < 0x0000_8000_0000_0000 && (f.self_ & 7) == 0 {
        let v8 = rd64(f.self_ + 8);
        if is_instance_of_class(v8, val_md) {
            return v8;
        }
        let v0 = rd64(f.self_);
        if is_instance_of_class(v0, val_md) {
            return v0;
        }
        if v8 >= 0x10000 {
            return v8;
        }
        if v0 >= 0x10000 {
            return v0;
        }
    }
    f.arg(1)
}

// ObservedObject.init(wrappedValue: Value) -> Darwin 16-byte struct { _seed: Int, _value: Value }
extern "C" fn body_obs_init(f: &mut abi::Frame) {
    let obj = f.arg(0);
    f.ret2(0, obj);
}
crate::swift_entry!(obuntu_sui_obs_init, body_obs_init);

// ObservedObject.wrappedValue.getter -> Value
extern "C" fn body_obs_wrapped_get(f: &mut abi::Frame) {
    let obj = observed_object_from_frame(f);
    if obj >= 0x1000 {
        heap::swift_retain(obj);
    }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_sui_obs_wrapped_get, body_obs_wrapped_get);

// ObservedObject.projectedValue.getter -> ObservedObject.Wrapper(root: Value)
extern "C" fn body_obs_projected_get(f: &mut abi::Frame) {
    let obj = observed_object_from_frame(f);
    if obj >= 0x1000 {
        heap::swift_retain(obj);
    }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_sui_obs_projected_get, body_obs_projected_get);

/// Objects made by `StateObject` thunks, by thunk context: one object per state object, however
/// often the view value is copied. The context is kept alive so its address stays its own.
fn state_objects() -> &'static Mutex<HashMap<(u64, u64), u64>> {
    static M: OnceLock<Mutex<HashMap<(u64, u64), u64>>> = OnceLock::new();
    M.get_or_init(Default::default)
}

// StateObject.wrappedValue.getter / projectedValue.getter: self = &StateObject; returns the object (+1)
extern "C" fn body_state_object_get(f: &mut abi::Frame) {
    let (w0, w1, tag) = (rd64(f.self_), rd64(f.self_ + 8), abi::rd8(f.self_ + 16));
    let obj = if tag == 1 {
        w1
    } else {
        let known = state_objects().lock().unwrap().get(&(w0, w1)).copied();
        known.unwrap_or_else(|| {
            let made = abi::call_self(w0, w1, &[]).0;
            heap::swift_retain(w1);
            *state_objects().lock().unwrap().entry((w0, w1)).or_insert(made)
        })
    };
    f.ret1(heap::swift_unknownObjectRetain(obj));
}
crate::swift_entry!(obuntu_sui_state_object_get, body_state_object_get);

// StateObject.init(wrappedValue: @autoclosure @escaping () -> Value): arg0/1 = thunk (+1)
extern "C" fn body_state_object_init_auto(f: &mut abi::Frame) {
    wr64(f.indirect, f.arg(0));
    wr64(f.indirect + 8, f.arg(1));
    abi::wr8(f.indirect + 16, 0);
}
crate::swift_entry!(obuntu_sui_state_object_init_auto, body_state_object_init_auto);

// StateObject.init(wrappedValue: Value): arg0 = object (+1)
extern "C" fn body_state_object_init(f: &mut abi::Frame) {
    wr64(f.indirect, 0);
    wr64(f.indirect + 8, f.arg(0));
    abi::wr8(f.indirect + 16, 1);
}
crate::swift_entry!(obuntu_sui_state_object_init, body_state_object_init);

// Bindable.init(wrappedValue: Value) where Value: AnyObject & Observable
// x8 = &out (&Bindable<Value>), x0 = owned Value object, x1 = Value md, x2 = Observable wt
extern "C" fn body_bindable_init(f: &mut abi::Frame) {
    let obj = f.arg(0);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, obj);
    } else {
        f.ret1(obj);
    }
}
crate::swift_entry!(obuntu_sui_bindable_init, body_bindable_init);

// Bindable.wrappedValue.getter -> Value (indirect in x8), self in x20, Value md in x0
extern "C" fn body_bindable_wrapped_get(f: &mut abi::Frame) {
    let val_ty = f.arg(0);
    if f.indirect >= 0x1000 && f.self_ >= 0x1000 {
        if val_ty >= 0x1000 && metadata::size_of(val_ty) > 8 {
            metadata::vwt_init_with_copy(val_ty, f.indirect, f.self_);
        } else {
            let obj = rd64(f.self_);
            if obj >= 0x1000 {
                heap::swift_retain(obj);
            }
            wr64(f.indirect, obj);
        }
    }
}
crate::swift_entry!(obuntu_sui_bindable_wrapped_get, body_bindable_wrapped_get);

// Bindable.projectedValue.getter -> Bindable<Value> (indirect in x8), self in x20, Value md in x0
extern "C" fn body_bindable_projected_get(f: &mut abi::Frame) {
    if f.indirect >= 0x1000 && f.self_ >= 0x1000 {
        let obj = rd64(f.self_);
        if obj >= 0x1000 {
            heap::swift_retain(obj);
        }
        wr64(f.indirect, obj);
    }
}
crate::swift_entry!(obuntu_sui_bindable_projected_get, body_bindable_projected_get);

// ObservedObject.Wrapper / Bindable subscript(dynamicMember: ReferenceWritableKeyPath<Value, Subject>) -> Binding<Subject>
// ObservedObject.Wrapper is @frozen 1-word (self passed by value in r13 = obj);
// Bindable is resilient (&self passed indirectly in r13 = &obj).
extern "C" fn body_bindable_dynamic_member(f: &mut abi::Frame) {
    let kp = f.arg(0);
    let root_md = if kp >= 0x1000 { keypath::root_metadata(kp) } else { f.arg(1) };
    let subj_ty = if f.arg(2) >= 0x1000 { f.arg(2) } else if kp >= 0x1000 { keypath::value_metadata(kp) } else { 0 };
    let obj = if is_instance_of_class(f.self_, root_md) {
        f.self_
    } else if f.self_ >= 0x10000 && f.self_ < 0x0000_8000_0000_0000 && is_instance_of_class(rd64(f.self_), root_md) {
        rd64(f.self_)
    } else if is_instance_of_class(f.arg(1), root_md) {
        f.arg(1)
    } else if f.self_ >= 0x10000 && f.self_ < 0x0000_8000_0000_0000 {
        rd64(f.self_)
    } else {
        0
    };
    heap::swift_unknownObjectRetain(obj);
    heap::swift_retain(kp);
    write_binding(f.indirect, new_location(BindingImpl::KeyPathRef { root_obj: obj, kp, val_ty: subj_ty }), subj_ty);
}
crate::swift_entry!(obuntu_sui_bindable_dynamic_member, body_bindable_dynamic_member);

// Binding.init(get: () -> Value, set: (Value) -> Void)
// x8 = &out, x0 = get_fn, x1 = get_ctx, x2 = set_fn, x3 = set_ctx, x4 = Value md
extern "C" fn body_binding_init_get_set(f: &mut abi::Frame) {
    let val_ty = binding_value_type(f.arg(4));
    // both closures escape: their contexts are ours now
    let location = new_location(BindingImpl::Closures { get_fn: f.arg(0), get_ctx: f.arg(1), set_fn: f.arg(2), set_ctx: f.arg(3), val_ty });
    write_binding(f.indirect, location, val_ty);
}
crate::swift_entry!(obuntu_sui_binding_init_get_set, body_binding_init_get_set);

// Binding.constant(_ value: Value) -> Binding<Value>
// x8 = &out, x0 = &value, x1 = Value md
extern "C" fn body_binding_constant(f: &mut abi::Frame) {
    let val_ty = binding_value_type(f.arg(1));
    let buf = heap::swift_slowAlloc(metadata::size_of(val_ty).max(8), metadata::align_mask_of(val_ty).max(7));
    metadata::vwt_init_with_copy(val_ty, buf, f.arg(0));
    write_binding(f.indirect, new_location(BindingImpl::Constant { buf, val_ty }), val_ty);
}
crate::swift_entry!(obuntu_sui_binding_constant, body_binding_constant);

// Binding.wrappedValue.getter: self = &binding, indirect = &out
extern "C" fn body_binding_wrapped_get(f: &mut abi::Frame) {
    binding_get_into(rd64(f.self_ + 8), f.indirect, binding_value_type(f.arg(0)));
}
crate::swift_entry!(obuntu_sui_binding_wrapped_get, body_binding_wrapped_get);

// Binding.wrappedValue.setter: arg0 = &newValue (+1), arg1 = type, self = &binding
extern "C" fn body_binding_wrapped_set(f: &mut abi::Frame) {
    binding_set_from(rd64(f.self_ + 8), f.arg(0));
    metadata::vwt_destroy(binding_value_type(f.arg(1)), f.arg(0));
}
crate::swift_entry!(obuntu_sui_binding_wrapped_set, body_binding_wrapped_set);

// Binding.projectedValue.getter (arg0 = type) / animation(_:) (arg0 = animation, arg1 = type):
// the same binding. Views re-evaluate without interpolating, so an animation changes nothing.
extern "C" fn body_binding_identity(f: &mut abi::Frame) {
    let md = [f.arg(1), f.arg(0)].into_iter().find(|&a| a >= 0x10000 && a & 7 == 0 && generic::descriptor_of(a) == desc_binding());
    let Some(md) = md else { abi::fatal("Binding: no Binding type in the arguments") };
    metadata::vwt_init_with_copy(md, f.indirect, f.self_);
}
crate::swift_entry!(obuntu_sui_binding_identity, body_binding_identity);

// Binding.subscript(dynamicMember: WritableKeyPath<Value, Subject>) -> Binding<Subject>
// x8 = &out, x0 = kp, x20 = &self
extern "C" fn body_binding_dynamic_member(f: &mut abi::Frame) {
    let kp = f.arg(0);
    let parent_id = rd64(f.self_ + 8);
    let (parent_ty, val_ty) = (keypath::root_metadata(kp), keypath::value_metadata(kp));
    heap::swift_retain(kp);
    heap::swift_retain(parent_id);
    write_binding(f.indirect, new_location(BindingImpl::Projected { parent_id, kp, parent_ty, val_ty }), val_ty);
}
crate::swift_entry!(obuntu_sui_binding_dynamic_member, body_binding_dynamic_member);

// ---------------------------------------------------------------- Real SwiftUI.Path backed by CGPath

/// Build a CoreGraphics rounded-rect `CGMutablePath` (used by `Path(roundedRect:cornerSize:style:)`
/// and `Path(roundedRect:cornerRadii:style:)`).
pub fn make_rounded_rect_cgpath(x: f64, y: f64, w: f64, h: f64, rx: f64, ry: f64) -> u64 {
    let create: extern "C" fn() -> u64 =
        unsafe { std::mem::transmute(coregraphics::resolve("_CGPathCreateMutable").unwrap()) };
    let move_to: extern "C" fn(u64, u64, f64, f64) =
        unsafe { std::mem::transmute(coregraphics::resolve("_CGPathMoveToPoint").unwrap()) };
    let line_to: extern "C" fn(u64, u64, f64, f64) =
        unsafe { std::mem::transmute(coregraphics::resolve("_CGPathAddLineToPoint").unwrap()) };
    let close: extern "C" fn(u64) =
        unsafe { std::mem::transmute(coregraphics::resolve("_CGPathCloseSubpath").unwrap()) };
    let path = create();
    let rx = rx.min(w * 0.5).max(0.0);
    let ry = ry.min(h * 0.5).max(0.0);
    move_to(path, 0, x + rx, y);
    line_to(path, 0, x + w - rx, y);
    if rx > 0.0 || ry > 0.0 {
        line_to(path, 0, x + w, y + ry);
    }
    line_to(path, 0, x + w, y + h - ry);
    if rx > 0.0 || ry > 0.0 {
        line_to(path, 0, x + w - rx, y + h);
    }
    line_to(path, 0, x + rx, y + h);
    if rx > 0.0 || ry > 0.0 {
        line_to(path, 0, x, y + h - ry);
    }
    line_to(path, 0, x, y + ry);
    close(path);
    path
}

extern "C" fn body_path_rounded_size(f: &mut abi::Frame) {
    let x = f64::from_bits(f.xmm[0]);
    let y = f64::from_bits(f.xmm[1]);
    let w = f64::from_bits(f.xmm[2]);
    let h = f64::from_bits(f.xmm[3]);
    let rw = f64::from_bits(f.xmm[4]);
    let rh = f64::from_bits(f.xmm[5]);
    let cg = make_rounded_rect_cgpath(x, y, w, h, rw, rh);
    f.ret1(cg);
}
crate::swift_entry!(obuntu_sui_path_rounded_size, body_path_rounded_size);

extern "C" fn body_path_rounded_radii(f: &mut abi::Frame) {
    let x = f64::from_bits(f.xmm[0]);
    let y = f64::from_bits(f.xmm[1]);
    let w = f64::from_bits(f.xmm[2]);
    let h = f64::from_bits(f.xmm[3]);
    let r = f64::from_bits(f.xmm[4]);
    let cg = make_rounded_rect_cgpath(x, y, w, h, r, r);
    f.ret1(cg);
}
crate::swift_entry!(obuntu_sui_path_rounded_radii, body_path_rounded_radii);

extern "C" fn body_path_cgpath(f: &mut abi::Frame) {
    let p = if f.arg(0) != 0 { f.arg(0) } else { f.self_ };
    f.ret1(p);
}
crate::swift_entry!(obuntu_sui_path_cgpath, body_path_cgpath);

// ---------------------------------------------------------------- SwiftUI value constructors & accessors

// _FrameLayout(width: CGFloat?, height: CGFloat?, alignment: Alignment)
// Darwin ABI: Optional<CGFloat> is passed as (bits: u64, is_none: u8) in GPR pairs:
// arg0=w_bits, arg1=w_none, arg2=h_bits, arg3=h_none, arg4=align.h, arg5=align.v
extern "C" fn body_frame_layout_init(f: &mut abi::Frame) {
    let w_bits = f.arg(0);
    let w_none = f.arg(1) & 1;
    let h_bits = f.arg(2);
    let h_none = f.arg(3) & 1;
    let ha = f.arg(4);
    let va = f.arg(5);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, w_bits);
        wr64(f.indirect + 8, w_none);
        wr64(f.indirect + 16, h_bits);
        wr64(f.indirect + 24, h_none);
        wr64(f.indirect + 32, ha);
        wr64(f.indirect + 40, va);
    }
}
crate::swift_entry!(obuntu_sui_frame_layout_init, body_frame_layout_init);

// _FlexFrameLayout(minWidth:idealWidth:maxWidth:minHeight:idealHeight:maxHeight:alignment:)
// Darwin ABI passes Optional<CGFloat> as (bits: u64, is_none: u8) in GPR pairs:
// arg0..1=minW, arg2..3=idealW, arg4..5=maxW
// arg6..11 = minH, idealH, maxH pairs; arg12, arg13 = alignment (horizontal, vertical).
extern "C" fn body_flex_frame_init(f: &mut abi::Frame) {
    if f.indirect >= 0x1000 {
        for i in 0..14 {
            let v = f.arg(i);
            wr64(f.indirect + i as u64 * 8, if i < 12 && i % 2 == 1 { v & 1 } else { v });
        }
    }
}

/// `_FlexFrameLayout` storage: six `(bits, is_none)` pairs then the alignment's two keys.
pub const FLEX_FRAME_SIZE: u64 = 112;

fn clamp_align(v: u64) -> u8 {
    if v <= 2 { v as u8 } else { 1 }
}

/// The flexible frame stored at `mp` around `child`.
pub fn flex_framed_node(mp: u64, child: UiNode) -> UiNode {
    let mut words = [0u64; 12];
    for (i, w) in words.iter_mut().enumerate() {
        *w = rd64(mp + i as u64 * 8);
    }
    flex_node(FlexSpec::from_pairs(&words), clamp_align(rd64(mp + 96)), clamp_align(rd64(mp + 104)), child)
}

pub fn flex_node(spec: FlexSpec, align_h: u8, align_v: u8, child: UiNode) -> UiNode {
    if spec.is_unconstrained() {
        return child;
    }
    UiNode::FlexFramed { spec, align_h, align_v, child: Box::new(child) }
}
crate::swift_entry!(obuntu_sui_flex_frame_init, body_flex_frame_init);

// _PaddingLayout(edges:insets:)
extern "C" fn body_padding_layout_init(f: &mut abi::Frame) {
    if f.indirect >= 0x1000 {
        unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, 40) };
        wr64(f.indirect, f.arg(0));
        if (f.arg(1) & 1) != 0 {
            let def = 16.0f64.to_bits();
            wr64(f.indirect + 8, def);
            wr64(f.indirect + 16, def);
            wr64(f.indirect + 24, def);
            wr64(f.indirect + 32, def);
        } else {
            wr64(f.indirect + 8, f.xmm[0]);
            wr64(f.indirect + 16, f.xmm[1]);
            wr64(f.indirect + 24, f.xmm[2]);
            wr64(f.indirect + 32, f.xmm[3]);
        }
    }
}
crate::swift_entry!(obuntu_sui_padding_layout_init, body_padding_layout_init);

// _ConditionalContent<T, F>.init(storage: Storage) -> takes Storage directly into indirect out
// arg0=storage_ptr, arg1=T_md, arg2=F_md
extern "C" fn body_cond_init_storage(f: &mut abi::Frame) {
    let storage_ptr = f.arg(0);
    let t_md = f.arg(1);
    let f_md = f.arg(2);
    if f.indirect >= 0x1000 && storage_ptr >= 0x1000 && t_md >= 0x1000 && f_md >= 0x1000 {
        let args = [t_md, f_md];
        let cond_md = generic::swift_getGenericMetadata(
            metadata::STATE_COMPLETE,
            args.as_ptr() as u64,
            desc_conditional_content(),
        )
        .value;
        if cond_md >= 0x1000 {
            metadata::vwt_init_with_take(cond_md, f.indirect, storage_ptr);
        }
    }
}
crate::swift_entry!(obuntu_sui_cond_init_storage, body_cond_init_storage);

// Group.init(content: () -> Content) -> invokes closure directly into indirect out
// arg0=fn, arg1=ctx, arg2=Content_md
extern "C" fn body_group_init_content(f: &mut abi::Frame) {
    let cl_fn = f.arg(0);
    let cl_ctx = f.arg(1);
    if f.indirect >= 0x1000 && cl_fn >= 0x1000 {
        let mut sc = abi::SwiftCall { func: cl_fn, self_: cl_ctx, indirect: f.indirect, ..Default::default() };
        abi::invoke(&mut sc);
        if rd64(f.indirect) == 0 && sc.ret[0] != 0 {
            wr64(f.indirect, sc.ret[0]);
        }
    }
}
crate::swift_entry!(obuntu_sui_group_init_content, body_group_init_content);

// AnyView.init<V: View>(_ view: V) -> evaluates `view` into UiNode and stores handle
extern "C" fn body_anyview_init(f: &mut abi::Frame) {
    let view_ptr = f.arg(0);
    let view_ty = f.arg(1);
    let node = evaluate_view(view_ty, view_ptr, 1);
    let id = store_ui_node(node);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_sui_anyview_init, body_anyview_init);

extern "C" fn body_color_primary(f: &mut abi::Frame) {
    f.ret1(super::swiftui_ext::make_cgcolor(0.92, 0.92, 0.95, 1.0));
}
crate::swift_entry!(obuntu_sui_color_primary, body_color_primary);

extern "C" fn body_color_secondary(f: &mut abi::Frame) {
    f.ret1(super::swiftui_ext::make_cgcolor(0.62, 0.62, 0.66, 1.0));
}
crate::swift_entry!(obuntu_sui_color_secondary, body_color_secondary);

extern "C" fn body_align_val<const H: u64, const V: u64>(f: &mut abi::Frame) {
    f.ret2(H, V);
}
crate::swift_entry!(obuntu_sui_align_center, body_align_val::<1, 1>);
crate::swift_entry!(obuntu_sui_align_leading, body_align_val::<0, 1>);
crate::swift_entry!(obuntu_sui_align_trailing, body_align_val::<2, 1>);
crate::swift_entry!(obuntu_sui_align_top, body_align_val::<1, 0>);
crate::swift_entry!(obuntu_sui_align_bottom, body_align_val::<1, 2>);
crate::swift_entry!(obuntu_sui_align_top_leading, body_align_val::<0, 0>);
crate::swift_entry!(obuntu_sui_align_top_trailing, body_align_val::<2, 0>);
crate::swift_entry!(obuntu_sui_align_bottom_leading, body_align_val::<0, 2>);
crate::swift_entry!(obuntu_sui_align_bottom_trailing, body_align_val::<2, 2>);

extern "C" fn body_axis_align<const A: u64>(f: &mut abi::Frame) {
    f.ret1(A);
}
crate::swift_entry!(obuntu_sui_axis_0, body_axis_align::<0>);
crate::swift_entry!(obuntu_sui_axis_1, body_axis_align::<1>);
crate::swift_entry!(obuntu_sui_axis_2, body_axis_align::<2>);

extern "C" fn body_edge_insets_all(f: &mut abi::Frame) {
    let v = f.xmm[0];
    f.fret = [v, v, v, v];
}
crate::swift_entry!(obuntu_sui_edge_insets_all, body_edge_insets_all);

extern "C" fn body_corner_radii_init(f: &mut abi::Frame) {
    let (a, b, c, d) = (f.xmm[0], f.xmm[1], f.xmm[2], f.xmm[3]);
    f.fret = [a, b, c, d];
}
crate::swift_entry!(obuntu_sui_corner_radii_init, body_corner_radii_init);

extern "C" fn body_text_init(f: &mut abi::Frame) {
    let src = f.arg(0);
    let src_md = f.arg(1);
    let text = if src >= 0x1000 {
        if src_md >= 0x1000 && src_md != stdlib::md_string() {
            super::string_ext::string_protocol(src, src_md).unwrap_or_default()
        } else {
            stdlib::string_to_rust(rd64(src), rd64(src + 8))
        }
    } else {
        String::new()
    };
    let (w0, w1) = stdlib::rust_to_string(&text);
    // SwiftUI.Text is a @frozen 4-register direct return: (w0, w1, tag=0, mods=0)
    f.ret = [w0, w1, 0, 0];
}
crate::swift_entry!(obuntu_sui_text_init, body_text_init);

extern "C" fn body_text_mod(f: &mut abi::Frame) {
    f.ret = [f.arg(1), f.arg(2), f.arg(3), f.arg(4)];
}
crate::swift_entry!(obuntu_sui_text_mod, body_text_mod);

extern "C" fn body_view_make_view(f: &mut abi::Frame) {
    // Default `_makeView` graph output
    f.ret2(0, 0);
}
crate::swift_entry!(obuntu_sui_make_view, body_view_make_view);

extern "C" fn body_view_list_count(f: &mut abi::Frame) {
    f.ret2(1, 0); // Optional(1)
}
crate::swift_entry!(obuntu_sui_view_list_count, body_view_list_count);

extern "C" fn ma_sui<const TAG: u8>(_req: u64) -> metadata::MetadataResponse {
    let v = match TAG {
        0 => t_corner_style().1,
        1 => t_path().1,
        2 => t_text().1,
        3 => t_color().1,
        4 => t_font().1,
        5 => t_image().1,
        6 => t_env_values().1,
        7 => t_empty_view().1,
        8 => t_spacer().1,
        9 => t_hosting_scene_bridging_options().1,
        10 => t_hosting_sizing_options().1,
        11 => t_safe_area_regions().1,
        12 => t_any_view().1,
        13 => t_rounded_rectangle().1,
        14 => t_hier_shape_style().1,
        _ => 0,
    };
    metadata::MetadataResponse { value: v, state: metadata::STATE_COMPLETE }
}

extern "C" fn ma_gen1<const ID: u8>(req: u64, a0: u64, a1: u64, a2: u64) -> metadata::MetadataResponse {
    let desc = match ID {
        0 => desc_group(),
        1 => desc_vstack(),
        2 => desc_hstack(),
        3 => desc_zstack(),
        4 => desc_tuple_view(),
        5 => desc_button(),
        6 => desc_scroll_view(),
        7 => desc_geometry_reader(),
        8 => desc_form(),
        9 => desc_environment(),
        10 => desc_scaled_metric(),
        11 => desc_toggle(),
        12 => desc_textfield(),
        13 => desc_securefield(),
        14 => desc_env_key_mod(),
        _ => return metadata::MetadataResponse { value: 0, state: metadata::STATE_COMPLETE },
    };
    super::gtype::access(req, desc, [a0, a1, a2])
}

extern "C" fn ma_gen2<const ID: u8>(req: u64, a0: u64, a1: u64, a2: u64) -> metadata::MetadataResponse {
    let desc = match ID {
        0 => desc_modified_content(),
        1 => desc_conditional_content(),
        2 => desc_conditional_storage(),
        3 => desc_overlay_modifier(),
        4 => desc_background_modifier(),
        5 => desc_fg_style_mod(),
        6 => desc_bg_style_mod(),
        7 => desc_progress_view(),
        8 => desc_clip_effect(),
        9 => desc_list(),
        10 => desc_label(),
        _ => return metadata::MetadataResponse { value: 0, state: metadata::STATE_COMPLETE },
    };
    super::gtype::access(req, desc, [a0, a1, a2])
}

extern "C" fn ma_gen3<const ID: u8>(req: u64, a0: u64, a1: u64, a2: u64) -> metadata::MetadataResponse {
    let desc = match ID {
        0 => desc_variadic_tree(),
        _ => return metadata::MetadataResponse { value: 0, state: metadata::STATE_COMPLETE },
    };
    super::gtype::access(req, desc, [a0, a1, a2])
}

extern "C" fn ma_gen4<const ID: u8>(req: u64, a0: u64, a1: u64, a2: u64) -> metadata::MetadataResponse {
    let desc = match ID {
        0 => desc_shape_view(),
        1 => desc_insettable_bg_shape_mod(),
        _ => return metadata::MetadataResponse { value: 0, state: metadata::STATE_COMPLETE },
    };
    super::gtype::access(req, desc, [a0, a1, a2])
}

pub fn resolve(name: &str) -> Option<u64> {
    let hit = match name {
        // Protocols & requirements
        "_$s7SwiftUI4ViewMp" => proto_view(),
        "_$s7SwiftUI12ViewModifierMp" => proto_view_modifier(),
        "_$s7SwiftUI5ShapeMp" => proto_shape(),
        "_$s4Body7SwiftUI4ViewPTl" => desc::protocol_requirements_start(proto_view()),
        "_$s7SwiftUI4ViewP4BodyAC_AaBTn" => desc::protocol_requirements_start(proto_view()) + 8,
        "_$s7SwiftUI4ViewP4body4BodyQzvgTq" => desc::protocol_requirements_start(proto_view()) + 16,
        "_$s7SwiftUI4ViewP05_makeC04view6inputsAA01_C7OutputsVAA11_GraphValueVyxG_AA01_C6InputsVtFZTq" => {
            desc::protocol_requirements_start(proto_view()) + 24
        }
        "_$s7SwiftUI4ViewP05_makeC4List4view6inputsAA01_cE7OutputsVAA11_GraphValueVyxG_AA01_cE6InputsVtFZTq" => {
            desc::protocol_requirements_start(proto_view()) + 32
        }
        "_$s7SwiftUI4ViewP14_viewListCount6inputsSiSgAA01_ceF6InputsV_tFZTq" => {
            desc::protocol_requirements_start(proto_view()) + 40
        }
        "_$s7SwiftUI4ViewPAAE05_makeC04view6inputsAA01_C7OutputsVAA11_GraphValueVyxG_AA01_C6InputsVtFZ"
        | "_$s7SwiftUI4ViewPAAE05_makeC4List4view6inputsAA01_cE7OutputsVAA11_GraphValueVyxG_AA01_cE6InputsVtFZ" => {
            crate::entry_addr!(obuntu_sui_make_view)
        }
        "_$s7SwiftUI4ViewPAAE14_viewListCount6inputsSiSgAA01_ceF6InputsV_tFZ" => {
            crate::entry_addr!(obuntu_sui_view_list_count)
        }
        // Descriptors & metadata
        "_$s7SwiftUI4TextVMn" => t_text().0,
        "_$s7SwiftUI4TextVN" => t_text().1,
        "_$s7SwiftUI5ColorVMn" => t_color().0,
        "_$s7SwiftUI5ColorVN" => t_color().1,
        "_$s7SwiftUI4FontVMn" => t_font().0,
        "_$s7SwiftUI5ImageVMn" => t_image().0,
        "_$s7SwiftUI4PathVMn" => t_path().0,
        "_$s7SwiftUI4PathVN" => t_path().1,
        "_$s7SwiftUI9EmptyViewVMn" => t_empty_view().0,
        "_$s7SwiftUI9EmptyViewVN" => t_empty_view().1,
        "_$s7SwiftUI6SpacerVMn" => t_spacer().0,
        "_$s7SwiftUI17EnvironmentValuesVMn" => t_env_values().0,
        "_$s7SwiftUI18RoundedCornerStyleOMa" => ma_sui::<0> as *const () as u64,
        "_$s7SwiftUI16RoundedRectangleVMn" => t_rounded_rectangle().0,
        "_$s7SwiftUI16RoundedRectangleVN" => t_rounded_rectangle().1,
        "_$s7SwiftUI16RoundedRectangleVMa" => ma_sui::<13> as *const () as u64,
        "_$s7SwiftUI10_ShapeViewVMn" => desc_shape_view(),
        "_$s7SwiftUI10_ShapeViewVMa" => ma_gen4::<0> as *const () as u64,
        "_$s7SwiftUI10_ShapeViewVyxq_GAA0D0AAMc" => stdlib::make_conformance_desc(proto_view(), desc_shape_view(), &[]),
        "_$s7SwiftUI22HierarchicalShapeStyleVMn" => t_hier_shape_style().0,
        "_$s7SwiftUI22HierarchicalShapeStyleVN" => t_hier_shape_style().1,
        "_$s7SwiftUI22HierarchicalShapeStyleVMa" => ma_sui::<14> as *const () as u64,
        "_$s7SwiftUI12_FrameLayoutVMn" => t_frame_layout().0,
        "_$s7SwiftUI12_FrameLayoutVN" => t_frame_layout().1,
        "_$s7SwiftUI12_FrameLayoutVAA12ViewModifierAAMc" => stdlib::make_conformance_desc(proto_view_modifier(), t_frame_layout().0, &[]),
        "_$s7SwiftUI12_FrameLayoutV5width6height9alignmentAC12CoreGraphics7CGFloatVSg_AjA9AlignmentVtcfC" => {
            crate::entry_addr!(obuntu_sui_frame_layout_init)
        }
        "_$s7SwiftUI16_FixedSizeLayoutVMn" => t_fixed_size().0,
        "_$s7SwiftUI14_PaddingLayoutVMn" => t_padding_layout().0,
        "_$s7SwiftUI14_PaddingLayoutV5edges6insetsAcA4EdgeO3SetV_AA0E6InsetsVSgtcfC" => {
            crate::entry_addr!(obuntu_sui_padding_layout_init)
        }
        "_$s7SwiftUI13_VStackLayoutVMn" => t_vstack_layout().0,
        "_$s7SwiftUI13_HStackLayoutVMn" => t_hstack_layout().0,
        "_$s7SwiftUI13_ZStackLayoutVMn" => t_zstack_layout().0,
        "_$s7SwiftUI16_FlexFrameLayoutVMn" => t_flex_frame().0,
        "_$s7SwiftUI16_FlexFrameLayoutV8minWidth05idealE003maxE00D6Height0fH00gH09alignmentAC12CoreGraphics7CGFloatVSg_A5nA9AlignmentVtcfC"
        | "_$s7SwiftUI16_FlexFrameLayoutV8minWidth05idealG003maxG00F6Height0hJ00iJ09alignmentAC12CoreGraphics7CGFloatVSg_A5nA9AlignmentVtcfC" => {
            crate::entry_addr!(obuntu_sui_flex_frame_init)
        }
        "_$s7SwiftUI7AnyViewVMn" => t_any_view().0,
        "_$s7SwiftUI7AnyViewVN" => t_any_view().1,
        "_$s7SwiftUI7AnyViewVMa" => ma_sui::<12> as *const () as u64,
        "_$s7SwiftUI7AnyViewVAA0C0AAMc" => stdlib::make_conformance_desc(proto_view(), t_any_view().0, &[]),
        "_$s7SwiftUI16_FlexFrameLayoutVAA12ViewModifierAAMc" => stdlib::make_conformance_desc(proto_view_modifier(), t_flex_frame().0, &[]),
        "_$s7SwiftUI15ModifiedContentVMn" => desc_modified_content(),
        "_$s7SwiftUI15ModifiedContentVMa" => ma_gen2::<0> as *const () as u64,
        "_$s7SwiftUI15ModifiedContentVyxq_GAA4ViewA2aERzAA0E8ModifierR_rlMc" => {
            stdlib::make_conformance_desc(proto_view(), desc_modified_content(), &[])
        }
        "_$s7SwiftUI16_OverlayModifierVMn" => desc_overlay_modifier(),
        "_$s7SwiftUI16_OverlayModifierVMa" => ma_gen2::<3> as *const () as u64,
        "_$s7SwiftUI19_BackgroundModifierVMn" => desc_background_modifier(),
        "_$s7SwiftUI19_BackgroundModifierVMa" => ma_gen2::<4> as *const () as u64,
        "_$s7SwiftUI19_ConditionalContentVMn" => desc_conditional_content(),
        "_$s7SwiftUI19_ConditionalContentVMa" => ma_gen2::<1> as *const () as u64,
        "_$s7SwiftUI19_ConditionalContentV7StorageOMn" => desc_conditional_storage(),
        "_$s7SwiftUI19_ConditionalContentV7StorageOMa" => ma_gen2::<2> as *const () as u64,
        "_$s7SwiftUI19_ConditionalContentVA2A4ViewRzAaDR_rlE7storageACyxq_GAC7StorageOyxq__G_tcfC" => {
            crate::entry_addr!(obuntu_sui_cond_init_storage)
        }
        "_$s7SwiftUI5GroupVA2A4ViewRzlE7contentACyxGxyXE_tcfC" => {
            crate::entry_addr!(obuntu_sui_group_init_content)
        }
        "_$s7SwiftUI24_BackgroundStyleModifierVMn" => desc_bg_style_mod(),
        "_$s7SwiftUI24_BackgroundStyleModifierVMa" => ma_gen2::<6> as *const () as u64,
        "_$s7SwiftUI34_InsettableBackgroundShapeModifierVMn" => desc_insettable_bg_shape_mod(),
        "_$s7SwiftUI34_InsettableBackgroundShapeModifierVMa" => ma_gen4::<1> as *const () as u64,
        "_$s7SwiftUI24_ForegroundStyleModifierVMn" => desc_fg_style_mod(),
        "_$s7SwiftUI24_ForegroundStyleModifierVMa" => ma_gen2::<5> as *const () as u64,
        "_$s7SwiftUI5GroupVMn" => desc_group(),
        "_$s7SwiftUI5GroupVMa" => ma_gen1::<0> as *const () as u64,
        "_$s7SwiftUI6ButtonVMn" => desc_button(),
        "_$s7SwiftUI6ButtonVMa" => ma_gen1::<5> as *const () as u64,
        "_$s7SwiftUI10ScrollViewVMn" => desc_scroll_view(),
        "_$s7SwiftUI10ScrollViewVMa" => ma_gen1::<6> as *const () as u64,
        "_$s7SwiftUI6ToggleVMn" => desc_toggle(),
        "_$s7SwiftUI6ToggleVMa" => ma_gen1::<11> as *const () as u64,
        "_$s7SwiftUI9TextFieldVMn" => desc_textfield(),
        "_$s7SwiftUI9TextFieldVMa" => ma_gen1::<12> as *const () as u64,
        "_$s7SwiftUI11SecureFieldVMn" => desc_securefield(),
        "_$s7SwiftUI11SecureFieldVMa" => ma_gen1::<13> as *const () as u64,
        "_$s7SwiftUI5LabelVMn" => desc_label(),
        "_$s7SwiftUI5LabelVMa" => ma_gen2::<10> as *const () as u64,
        "_$s7SwiftUI14GeometryReaderVMn" => desc_geometry_reader(),
        "_$s7SwiftUI14GeometryReaderVMa" => ma_gen1::<7> as *const () as u64,
        "_$s7SwiftUI4FormVMn" => desc_form(),
        "_$s7SwiftUI4FormVMa" => ma_gen1::<8> as *const () as u64,
        "_$s7SwiftUI4ListVMn" => desc_list(),
        "_$s7SwiftUI4ListVMa" => ma_gen2::<9> as *const () as u64,
        "_$s7SwiftUI5StateVMn" => desc_state(),
        "_$s7SwiftUI5StateVMa" => ma_state as *const () as u64,
        "_$s7SwiftUI9LazyStateVMn" => desc_lazy_state(),
        "_$s7SwiftUI10FocusStateVMn" => desc_focus_state(),
        "_$s7SwiftUI11EnvironmentVMn" => desc_environment(),
        "_$s7SwiftUI11EnvironmentVMa" => ma_gen1::<9> as *const () as u64,
        "_$s7SwiftUI12ScaledMetricVMn" => desc_scaled_metric(),
        "_$s7SwiftUI12ScaledMetricVMa" => ma_gen1::<10> as *const () as u64,
        "_$s7SwiftUI11_ClipEffectVMn" => desc_clip_effect(),
        "_$s7SwiftUI11_ClipEffectVMa" => ma_gen2::<8> as *const () as u64,
        "_$s7SwiftUI30_SafeAreaRegionsIgnoringLayoutVMn" => t_safe_area_regions_ignoring().0,
        "_$s7SwiftUI30_SafeAreaRegionsIgnoringLayoutVN" => t_safe_area_regions_ignoring().1,
        "_$s7SwiftUI9TupleViewVMn" => desc_tuple_view(),
        "_$s7SwiftUI9TupleViewVMa" => ma_gen1::<4> as *const () as u64,
        "_$s7SwiftUI6HStackVMn" => desc_hstack(),
        "_$s7SwiftUI6HStackVMa" => ma_gen1::<2> as *const () as u64,
        "_$s7SwiftUI6HStackVyxGAA4ViewAAMc" => stdlib::make_conformance_desc(proto_view(), desc_hstack(), &[]),
        "_$s7SwiftUI6VStackVMn" => desc_vstack(),
        "_$s7SwiftUI6VStackVMa" => ma_gen1::<1> as *const () as u64,
        "_$s7SwiftUI6VStackVyxGAA4ViewAAMc" => stdlib::make_conformance_desc(proto_view(), desc_vstack(), &[]),
        "_$s7SwiftUI6ZStackVMn" => desc_zstack(),
        "_$s7SwiftUI6ZStackVMa" => ma_gen1::<3> as *const () as u64,
        "_$s7SwiftUI30_EnvironmentKeyWritingModifierVMn" => desc_env_key_mod(),
        "_$s7SwiftUI30_EnvironmentKeyWritingModifierVMa" => ma_gen1::<14> as *const () as u64,
        "_$s7SwiftUI13_VariadicViewO4TreeVMn" => desc_variadic_tree(),
        "_$s7SwiftUI13_VariadicViewO4TreeVMa" => ma_gen3::<0> as *const () as u64,
        "_$s7SwiftUI12ProgressViewVMn" => desc_progress_view(),
        "_$s7SwiftUI12ProgressViewVMa" => ma_gen2::<7> as *const () as u64,
        "_$s7SwiftUI12ProgressViewVyxq_GAA0D0AAMc" => stdlib::make_conformance_desc(proto_view(), desc_progress_view(), &[]),
        // ObservedObject & StateObject
        "_$s7SwiftUI14ObservedObjectVMn" => desc_observed_object(),
        "_$s7SwiftUI14ObservedObjectVMa" => ma_observed_object as *const () as u64,
        "_$s7SwiftUI14ObservedObjectV12wrappedValueACyxGx_tcfC" => crate::entry_addr!(obuntu_sui_obs_init),
        "_$s7SwiftUI14ObservedObjectV12wrappedValuexvg" => crate::entry_addr!(obuntu_sui_obs_wrapped_get),
        "_$s7SwiftUI14ObservedObjectV14projectedValueAC7WrapperVyx_Gvg" => crate::entry_addr!(obuntu_sui_obs_projected_get),
        "_$s7SwiftUI14ObservedObjectV7WrapperVMn" => desc_observed_object_wrapper(),
        "_$s7SwiftUI14ObservedObjectV7WrapperVMa" => ma_observed_object_wrapper as *const () as u64,
        "_$s7SwiftUI14ObservedObjectV7WrapperV13dynamicMemberAA7BindingVyqd__Gs24ReferenceWritableKeyPathCyxqd__G_tcluig" => {
            crate::entry_addr!(obuntu_sui_bindable_dynamic_member)
        }
        "_$s7SwiftUI11StateObjectVMn" => desc_state_object(),
        "_$s7SwiftUI11StateObjectVMa" => ma_state_object as *const () as u64,
        "_$s7SwiftUI11StateObjectV12wrappedValueACyxGxyXA_tcfC" => crate::entry_addr!(obuntu_sui_state_object_init_auto),
        "_$s7SwiftUI11StateObjectV12wrappedValueACyxGx_tcfC" => crate::entry_addr!(obuntu_sui_state_object_init),
        "_$s7SwiftUI11StateObjectV12wrappedValuexvg" => crate::entry_addr!(obuntu_sui_state_object_get),
        "_$s7SwiftUI11StateObjectV14projectedValueAA08ObservedD0V7WrapperVyx_Gvg" => {
            crate::entry_addr!(obuntu_sui_state_object_get)
        }
        // Bindable & Binding
        "_$s7SwiftUI8BindableVMn" => desc_bindable(),
        "_$s7SwiftUI8BindableVMa" => ma_bindable as *const () as u64,
        "_$s7SwiftUI8BindableVAARlzC11Observation10ObservableRzlE12wrappedValueACyxGx_tcfC" => {
            crate::entry_addr!(obuntu_sui_bindable_init)
        }
        "_$s7SwiftUI8BindableV12wrappedValuexvg" => crate::entry_addr!(obuntu_sui_bindable_wrapped_get),
        "_$s7SwiftUI8BindableV14projectedValueACyxGvg" => crate::entry_addr!(obuntu_sui_bindable_projected_get),
        "_$s7SwiftUI8BindableVAARlzClE13dynamicMemberAA7BindingVyqd__Gs24ReferenceWritableKeyPathCyxqd__G_tcluig" => {
            crate::entry_addr!(obuntu_sui_bindable_dynamic_member)
        }
        "_$s7SwiftUI7BindingVMn" => desc_binding(),
        "_$s7SwiftUI7BindingVMa" => ma_binding as *const () as u64,
        "_$s7SwiftUI7BindingV3get3setACyxGxyc_yxctcfC" => crate::entry_addr!(obuntu_sui_binding_init_get_set),
        "_$s7SwiftUI7BindingV8constantyACyxGxFZ" => crate::entry_addr!(obuntu_sui_binding_constant),
        "_$s7SwiftUI7BindingV12wrappedValuexvg" => crate::entry_addr!(obuntu_sui_binding_wrapped_get),
        "_$s7SwiftUI7BindingV12wrappedValuexvs" => crate::entry_addr!(obuntu_sui_binding_wrapped_set),
        "_$s7SwiftUI7BindingV14projectedValueACyxGvg"
        | "_$s7SwiftUI7BindingV9animationyACyxGAA9AnimationVSgF" => crate::entry_addr!(obuntu_sui_binding_identity),
        "_$s7SwiftUI7BindingV13dynamicMemberACyqd__Gs15WritableKeyPathCyxqd__G_tcluig" => {
            crate::entry_addr!(obuntu_sui_binding_dynamic_member)
        }
        // NSHostingController & NSHostingView & hosting option sets
        "_$s7SwiftUI13NSHostingViewCMn" => desc_nshosting_view(),
        "_$s7SwiftUI13NSHostingViewCMa" => ma_nshosting_view as *const () as u64,
        "_$s7SwiftUI13NSHostingViewC04rootD0ACyxGx_tcfc" => crate::entry_addr!(obuntu_sui_hv_init_root),
        "_$s7SwiftUI13NSHostingViewC04rootD0ACyxGx_tcfC"
        | "_$s7SwiftUI13NSHostingViewC04rootD0ACyxGx_tcfCTq" => crate::entry_addr!(obuntu_sui_hv_alloc_init_root),
        "_$s7SwiftUI13NSHostingViewC5coder04rootD0ACyxGSgSo7NSCoderC_xtcfc"
        | "_$s7SwiftUI13NSHostingViewC5coder04rootD0ACyxGSgSo7NSCoderC_xtcfCTq" => {
            crate::entry_addr!(obuntu_sui_hv_init_coder_root)
        }
        "_$s7SwiftUI13NSHostingViewC04rootD0xvgTj" => crate::entry_addr!(obuntu_sui_host_root_view_get),
        "_$s7SwiftUI13NSHostingViewC04rootD0xvsTj" => crate::entry_addr!(obuntu_sui_host_root_view_set),
        "_$s7SwiftUI13NSHostingViewC13sizingOptionsAA0c6SizingF0VvsTj" => crate::entry_addr!(obuntu_sui_noop),
        "_$s7SwiftUI19NSHostingControllerCMn" => desc_nshosting_controller(),
        "_$s7SwiftUI19NSHostingControllerCMa" => ma_nshosting_controller as *const () as u64,
        "_$s7SwiftUI19NSHostingControllerC8rootViewACyxGx_tcfc" => crate::entry_addr!(obuntu_sui_hc_init_root),
        "_$s7SwiftUI19NSHostingControllerC8rootViewACyxGx_tcfC"
        | "_$s7SwiftUI19NSHostingControllerC8rootViewACyxGx_tcfCTq" => crate::entry_addr!(obuntu_sui_hc_alloc_init_root),
        "_$s7SwiftUI19NSHostingControllerC5coder8rootViewACyxGSgSo7NSCoderC_xtcfc"
        | "_$s7SwiftUI19NSHostingControllerC5coder8rootViewACyxGSgSo7NSCoderC_xtcfCTq" => {
            crate::entry_addr!(obuntu_sui_hc_init_coder_root)
        }
        "_$s7SwiftUI19NSHostingControllerC8rootViewxvgTj" => crate::entry_addr!(obuntu_sui_host_root_view_get),
        "_$s7SwiftUI19NSHostingControllerC8rootViewxvsTj" => crate::entry_addr!(obuntu_sui_host_root_view_set),
        "_$s7SwiftUI19NSHostingControllerC12sizeThatFits2inSo6CGSizeVAG_tFTj" => {
            crate::entry_addr!(obuntu_sui_hc_size_that_fits)
        }
        "_$s7SwiftUI19NSHostingControllerC13sizingOptionsAA0c6SizingF0VvsTj"
        | "_$s7SwiftUI19NSHostingControllerC15safeAreaRegionsAA04SafefG0VvsTj"
        | "_$s7SwiftUI19NSHostingControllerC20sceneBridgingOptionsAA0c5ScenefG0VvsTj" => {
            crate::entry_addr!(obuntu_sui_noop)
        }
        "_$s7SwiftUI29NSHostingSceneBridgingOptionsVMn" => t_hosting_scene_bridging_options().0,
        "_$s7SwiftUI29NSHostingSceneBridgingOptionsVN" => t_hosting_scene_bridging_options().1,
        "_$s7SwiftUI29NSHostingSceneBridgingOptionsVMa" => ma_sui::<9> as *const () as u64,
        "_$s7SwiftUI29NSHostingSceneBridgingOptionsV8toolbarsACvgZ" => crate::entry_addr!(obuntu_sui_opt_1),
        "_$s7SwiftUI29NSHostingSceneBridgingOptionsVs10SetAlgebraAAMc" => {
            stdlib::make_conformance_desc(stdlib::proto_set_algebra(), t_hosting_scene_bridging_options().0, &[])
        }
        "_$s7SwiftUI22NSHostingSizingOptionsVMn" => t_hosting_sizing_options().0,
        "_$s7SwiftUI22NSHostingSizingOptionsVN" => t_hosting_sizing_options().1,
        "_$s7SwiftUI22NSHostingSizingOptionsVMa" => ma_sui::<10> as *const () as u64,
        "_$s7SwiftUI22NSHostingSizingOptionsV7minSizeACvgZ" => crate::entry_addr!(obuntu_sui_opt_1),
        "_$s7SwiftUI22NSHostingSizingOptionsV20intrinsicContentSizeACvgZ" => crate::entry_addr!(obuntu_sui_opt_2),
        "_$s7SwiftUI22NSHostingSizingOptionsV7maxSizeACvgZ" => crate::entry_addr!(obuntu_sui_opt_4),
        "_$s7SwiftUI22NSHostingSizingOptionsV20preferredContentSizeACvgZ" => crate::entry_addr!(obuntu_sui_opt_8),
        "_$s7SwiftUI22NSHostingSizingOptionsVs10SetAlgebraAAMc" => {
            stdlib::make_conformance_desc(stdlib::proto_set_algebra(), t_hosting_sizing_options().0, &[])
        }
        "_$s7SwiftUI15SafeAreaRegionsVMn" => t_safe_area_regions().0,
        "_$s7SwiftUI15SafeAreaRegionsVN" => t_safe_area_regions().1,
        "_$s7SwiftUI15SafeAreaRegionsVMa" => ma_sui::<11> as *const () as u64,
        "_$s7SwiftUI15SafeAreaRegionsV9containerACvgZ" => crate::entry_addr!(obuntu_sui_opt_1),
        "_$s7SwiftUI15SafeAreaRegionsV8keyboardACvgZ" => crate::entry_addr!(obuntu_sui_opt_2),
        "_$s7SwiftUI15SafeAreaRegionsV3allACvgZ" => crate::entry_addr!(obuntu_sui_opt_all),
        // Path & Geometry
        "_$s7SwiftUI4PathV02cgC0So9CGPathRefavg" => crate::entry_addr!(obuntu_sui_path_cgpath),
        "_$s7SwiftUI4PathV11roundedRect10cornerSize5styleACSo6CGRectV_So6CGSizeVAA18RoundedCornerStyleOtcfC" => {
            crate::entry_addr!(obuntu_sui_path_rounded_size)
        }
        "_$s7SwiftUI4PathV11roundedRect11cornerRadii5styleACSo6CGRectV_AA15RectangleCornerG0VAA07RoundedK5StyleOtcfC" => {
            crate::entry_addr!(obuntu_sui_path_rounded_radii)
        }
        "_$s7SwiftUI20RectangleCornerRadiiV7topLeft0F5Right06bottomH00iG0AC12CoreGraphics7CGFloatV_A3JtcfC" => {
            crate::entry_addr!(obuntu_sui_corner_radii_init)
        }
        "_$s7SwiftUI10EdgeInsetsV4_allAC12CoreGraphics7CGFloatV_tcfC" => crate::entry_addr!(obuntu_sui_edge_insets_all),
        // Colors, alignments, Text
        "_$s7SwiftUI5ColorV7primaryACvgZ" => crate::entry_addr!(obuntu_sui_color_primary),
        "_$s7SwiftUI5ColorV9secondaryACvgZ" => crate::entry_addr!(obuntu_sui_color_secondary),
        // Alignments
        "_$s7SwiftUI9AlignmentV6centerACvgZ" => crate::entry_addr!(obuntu_sui_align_center),
        "_$s7SwiftUI9AlignmentV7leadingACvgZ" => crate::entry_addr!(obuntu_sui_align_leading),
        "_$s7SwiftUI9AlignmentV8trailingACvgZ" => crate::entry_addr!(obuntu_sui_align_trailing),
        "_$s7SwiftUI9AlignmentV3topACvgZ" => crate::entry_addr!(obuntu_sui_align_top),
        "_$s7SwiftUI9AlignmentV6bottomACvgZ" => crate::entry_addr!(obuntu_sui_align_bottom),
        "_$s7SwiftUI9AlignmentV10topLeadingACvgZ" => crate::entry_addr!(obuntu_sui_align_top_leading),
        "_$s7SwiftUI9AlignmentV11topTrailingACvgZ" => crate::entry_addr!(obuntu_sui_align_top_trailing),
        "_$s7SwiftUI9AlignmentV13bottomLeadingACvgZ" => crate::entry_addr!(obuntu_sui_align_bottom_leading),
        "_$s7SwiftUI9AlignmentV14bottomTrailingACvgZ" => crate::entry_addr!(obuntu_sui_align_bottom_trailing),
        "_$s7SwiftUI17VerticalAlignmentV3topACvgZ" => crate::entry_addr!(obuntu_sui_axis_0),
        "_$s7SwiftUI17VerticalAlignmentV6centerACvgZ" => crate::entry_addr!(obuntu_sui_axis_1),
        "_$s7SwiftUI17VerticalAlignmentV6bottomACvgZ" => crate::entry_addr!(obuntu_sui_axis_2),
        "_$s7SwiftUI17VerticalAlignmentV13firstTextBaselineACvgZ"
        | "_$s7SwiftUI17VerticalAlignmentV12lastTextBaselineACvgZ" => crate::entry_addr!(obuntu_sui_axis_1),
        "_$s7SwiftUI19HorizontalAlignmentV7leadingACvgZ" => crate::entry_addr!(obuntu_sui_axis_0),
        "_$s7SwiftUI19HorizontalAlignmentV6centerACvgZ" => crate::entry_addr!(obuntu_sui_axis_1),
        "_$s7SwiftUI19HorizontalAlignmentV8trailingACvgZ" => crate::entry_addr!(obuntu_sui_axis_2),
        "_$s7SwiftUI4TextVyACxcSyRzlufC" => crate::entry_addr!(obuntu_sui_text_init),
        _ => return super::swiftui_ext::resolve(name),
    };
    Some(hit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flexible_frames_follow_swiftui_sizing() {
        let inf = f64::INFINITY;
        // .frame(maxWidth: .infinity, maxHeight: .infinity) fills the proposal.
        let fill = FlexSpec { max_w: Some(inf), max_h: Some(inf), ..Default::default() };
        assert_eq!(fill.resolve((48.0, 48.0), 960.0, 720.0), (960.0, 720.0));
        // minWidth raises a small child but never beyond the proposal.
        let min = FlexSpec { min_w: Some(200.0), ..Default::default() };
        assert_eq!(min.resolve((50.0, 20.0), 960.0, 720.0), (200.0, 20.0));
        assert_eq!(min.resolve((50.0, 20.0), 120.0, 720.0), (200.0, 20.0));
        // maxWidth caps the proposal handed down and the result.
        let max = FlexSpec { max_w: Some(300.0), ..Default::default() };
        assert_eq!(max.propose(960.0, 720.0), (300.0, 720.0));
        assert_eq!(max.resolve((500.0, 10.0), 960.0, 720.0), (300.0, 10.0));
        // min == max acts as a fixed frame.
        let fixed = FlexSpec { min_w: Some(80.0), max_w: Some(80.0), ..Default::default() };
        assert_eq!(fixed.resolve((10.0, 10.0), 960.0, 720.0).0, 80.0);
        // A centred logo inside a full-window flexible frame lands in the middle.
        let tree = flex_node(fill, 1, 1, UiNode::VStack { spacing: 12.0, alignment: 1, children: vec![UiNode::Framed { width: Some(48.0), height: Some(48.0), child: Box::new(UiNode::Empty) }] });
        assert_eq!(measure_node(&tree, 960.0, 720.0), (960.0, 720.0));
        assert_eq!(align_offset(1, 720.0, 48.0), 336.0);
        // Pairs decode with is_none flags and drop negative bounds.
        let mut w = [0u64; 12];
        for i in 0..6 {
            w[i * 2 + 1] = 1;
        }
        w[4] = inf.to_bits();
        w[5] = 0;
        w[6] = (-1.0f64).to_bits();
        w[7] = 0;
        let spec = FlexSpec::from_pairs(&w);
        assert_eq!(spec.max_w, Some(inf));
        assert_eq!(spec.min_h, None);
        assert!(FlexSpec::from_pairs(&[0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1]).is_unconstrained());
    }

    #[test]
    fn bindable_binding_and_nshosting_controller_abi() {
        super::super::ensure();
        ensure();

        // Bindable<Obj>: init(wrappedValue:) -> wrappedValue -> projectedValue
        let obj_md = metadata::test_class_metadata();
        let obj = heap::swift_allocObject(obj_md, 16, 7);
        heap::swift_retain(obj); // Bindable.init consumes owned value
        let mut bindable_slot = 0u64;
        let mut c_init = abi::SwiftCall {
            func: resolve("_$s7SwiftUI8BindableVAARlzC11Observation10ObservableRzlE12wrappedValueACyxGx_tcfC").unwrap(),
            indirect: &mut bindable_slot as *mut u64 as u64,
            gpr: [obj, obj_md, 0, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut c_init);
        assert_eq!(bindable_slot, obj);

        let mut got_wrapped = 0u64;
        let mut c_get = abi::SwiftCall {
            func: resolve("_$s7SwiftUI8BindableV12wrappedValuexvg").unwrap(),
            self_: &bindable_slot as *const u64 as u64,
            indirect: &mut got_wrapped as *mut u64 as u64,
            gpr: [obj_md, 0, 0, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut c_get);
        assert_eq!(got_wrapped, obj);
        heap::swift_release(got_wrapped);

        // Binding.constant(42) -> wrappedValue == 42
        let val = 42u64;
        let mut binding_slot = [0u64; 3];
        let mut c_const = abi::SwiftCall {
            func: resolve("_$s7SwiftUI7BindingV8constantyACyxGxFZ").unwrap(),
            indirect: binding_slot.as_mut_ptr() as u64,
            gpr: [&val as *const u64 as u64, stdlib::md_int(), 0, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut c_const);
        assert_ne!(binding_slot[1], 0);
        assert_eq!(std::hint::black_box(&binding_slot)[2], 42);
        let mut read_val = 0u64;
        let mut c_bget = abi::SwiftCall {
            func: resolve("_$s7SwiftUI7BindingV12wrappedValuexvg").unwrap(),
            self_: binding_slot.as_ptr() as u64,
            indirect: &mut read_val as *mut u64 as u64,
            gpr: [stdlib::md_int(), 0, 0, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut c_bget);
        assert_eq!(read_val, 42);

        // NSHostingController<Int>: real NSViewController ObjC subclass with a view and rootView roundtrip.
        let hc_cls = ma_nshosting_controller(0, stdlib::md_int()).value;
        assert_ne!(hc_cls, 0);
        let raw_hc = unsafe { objc::msg_send(hc_cls, "alloc", &[]) };
        assert_ne!(raw_hc, 0);
        let root_in = 1337u64;
        let mut c_hc = abi::SwiftCall {
            func: resolve("_$s7SwiftUI19NSHostingControllerC8rootViewACyxGx_tcfc").unwrap(),
            self_: raw_hc,
            gpr: [&root_in as *const u64 as u64, 0, 0, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut c_hc);
        let hc = c_hc.ret[0];
        assert_ne!(hc, 0);
        let view = unsafe { objc::msg_send(hc, "view", &[]) };
        assert_ne!(view, 0, "NSHostingController must have an NSView");
        let mut root_out = 0u64;
        let mut c_rv = abi::SwiftCall {
            func: resolve("_$s7SwiftUI19NSHostingControllerC8rootViewxvgTj").unwrap(),
            self_: hc,
            indirect: &mut root_out as *mut u64 as u64,
            ..Default::default()
        };
        abi::invoke(&mut c_rv);
        assert_eq!(root_out, 1337);

        // OptionSet value check
        let mut c_tb = abi::SwiftCall {
            func: resolve("_$s7SwiftUI29NSHostingSceneBridgingOptionsV8toolbarsACvgZ").unwrap(),
            ..Default::default()
        };
        abi::invoke(&mut c_tb);
        assert_eq!(c_tb.ret[0], 1);

        heap::swift_release(bindable_slot);
        heap::swift_release(obj);
    }

    #[test]
    fn swiftui_text_direct_return_and_spacer_zstack_layout() {
        ensure();
        // Text(LocalizedStringKey) returns a 4-register direct Swift value [w0, w1, tag=0, mods=0].
        let (w0, w1) = stdlib::rust_to_string("Welcome\nHome");
        let mut c_txt = abi::SwiftCall {
            func: super::resolve("_$s7SwiftUI4TextV_9tableName6bundle7commentAcA18LocalizedStringKeyV_SSSgSo8NSBundleCSgs06StaticI0VSgtcfC").unwrap(),
            gpr: [w0, w1, 0, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut c_txt);
        assert_eq!(c_txt.ret[2], 0);
        let decoded = stdlib::string_to_rust(c_txt.ret[0], c_txt.ret[1]);
        assert_eq!(decoded, "Welcome\nHome");
        stdlib::string_release(c_txt.ret[0], c_txt.ret[1]);
        stdlib::string_release(w0, w1);

        // VStack with Spacer distributes free space rather than pushing subsequent children off-screen,
        // and leaf controls inside ZStack keep their measured bounds instead of stretching to 800x600.
        let tree = UiNode::ZStack {
            align_h: 0,
            align_v: 0,
            children: vec![
                UiNode::VStack {
                    spacing: 8.0,
                    alignment: 1,
                    children: vec![
                        UiNode::Spacer,
                        UiNode::Text { content: "Designers,\nwelcome home.".into(), font_size: 28.0, color_rgba: None },
                        UiNode::Button { title: "Continue".into(), image_name: None, action_id: 0 },
                        UiNode::Spacer,
                    ],
                },
                UiNode::Button { title: "←".into(), image_name: None, action_id: 0 },
            ],
        };
        let hv = create_hosting_view(tree, 714.0, 412.0);
        assert_ne!(hv, 0);
        let subs = crate::frameworks::appkit::view::subviews(hv);
        assert_eq!(subs.len(), 3, "expected label + Continue button + Back button");
        for &sv in &subs {
            let fr = crate::frameworks::appkit::view::frame(sv);
            assert!(fr.origin.y >= 0.0 && fr.origin.y + fr.size.height <= 412.0, "subview offscreen: {fr:?}");
            assert!(fr.size.width < 700.0 && fr.size.height < 400.0, "leaf control stretched over window: {fr:?}");
        }
    }

    #[test]
    fn state_two_field_abi_and_conditional_content_enum_tag_roundtrip() {
        ensure();
        // SwiftUI.State<Int> must have 2-field Darwin layout: { _value: Int (8B), _location: AnyLocation? (8B) } = 16B.
        let state_fn: extern "C" fn(u64, u64) -> metadata::MetadataResponse = unsafe {
            std::mem::transmute(super::resolve("_$s7SwiftUI5StateVMa").unwrap() as usize)
        };
        let state_int = state_fn(0, stdlib::md_int()).value;
        assert!(metadata::size_of(state_int) >= 16, "State<Int> must be at least 16 bytes");

        // _ConditionalContent<Text, Image> multi-payload enum inject/get tag round-trip.
        let cc_fn: extern "C" fn(u64, u64, u64) -> metadata::MetadataResponse = unsafe {
            std::mem::transmute(super::resolve("_$s7SwiftUI19_ConditionalContentVMa").unwrap() as usize)
        };
        let cc_md = cc_fn(0, t_text().1, t_image().1).value;
        let sz = metadata::size_of(cc_md).max(40);
        let buf = heap::swift_slowAlloc(sz + 16, 7);
        unsafe { std::ptr::write_bytes(buf as *mut u8, 0, sz + 16) };
        generic::swift_storeEnumTagMultiPayload(buf, cc_md, 0);
        assert_eq!(generic::swift_getEnumCaseMultiPayload(buf, cc_md), 0);
        generic::swift_storeEnumTagMultiPayload(buf, cc_md, 1);
        assert_eq!(generic::swift_getEnumCaseMultiPayload(buf, cc_md), 1);

        // Framed Image handle stored via store_ui_node resolves through evaluate_view(SwiftUI.Image).
        let handle = store_ui_node(UiNode::Framed {
            width: Some(48.0),
            height: Some(48.0),
            child: Box::new(UiNode::Image("OpenAI/Icons/iris".into())),
        });
        let slot = heap::swift_slowAlloc(16, 7);
        wr64(slot, handle);
        assert_eq!(
            evaluate_view(t_image().1, slot, 0),
            UiNode::Framed {
                width: Some(48.0),
                height: Some(48.0),
                child: Box::new(UiNode::Image("OpenAI/Icons/iris".into())),
            }
        );
    }
}
