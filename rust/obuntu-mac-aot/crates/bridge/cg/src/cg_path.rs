//! CoreGraphics vector paths (`CGPath` / `CGMutablePath`), extended `CGColorSpace`,
//! `CGAffineTransform`, `CGContext` CTM/path ops, and Display / Cursor management.

use crate::context::CGContext;
use crate::types::{CGAffineTransform, CGColorSpace, CGPoint, CGRect};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

// --- CGPath ---

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CGPathElement {
    MoveTo(CGPoint),
    LineTo(CGPoint),
    QuadCurveTo { cp: CGPoint, end: CGPoint },
    CurveTo { cp1: CGPoint, cp2: CGPoint, end: CGPoint },
    CloseSubpath,
}

#[derive(Debug)]
pub struct CGPath {
    pub elements: Vec<CGPathElement>,
    refcount: AtomicUsize,
}

impl Clone for CGPath {
    fn clone(&self) -> Self {
        Self {
            elements: self.elements.clone(),
            refcount: AtomicUsize::new(1),
        }
    }
}

impl Default for CGPath {
    fn default() -> Self {
        Self::new()
    }
}

impl CGPath {
    pub fn new() -> Self {
        Self { elements: Vec::new(), refcount: AtomicUsize::new(1) }
    }

    pub fn is_empty(&self) -> bool {
        self.elements.is_empty()
    }

    /// The path with every point taken through `m`.
    pub fn transformed(&self, m: &CGAffineTransform) -> CGPath {
        use CGPathElement::*;
        let t = |p: CGPoint| m.apply_point(p);
        let elements = self
            .elements
            .iter()
            .map(|e| match *e {
                MoveTo(p) => MoveTo(t(p)),
                LineTo(p) => LineTo(t(p)),
                QuadCurveTo { cp, end } => QuadCurveTo { cp: t(cp), end: t(end) },
                CurveTo { cp1, cp2, end } => CurveTo { cp1: t(cp1), cp2: t(cp2), end: t(end) },
                CloseSubpath => CloseSubpath,
            })
            .collect();
        CGPath { elements, ..CGPath::new() }
    }

    #[inline]
    fn xform(m: Option<&CGAffineTransform>, x: f64, y: f64) -> CGPoint {
        match m {
            Some(t) => {
                let (nx, ny) = t.apply(x, y);
                CGPoint { x: nx, y: ny }
            }
            None => CGPoint { x, y },
        }
    }

    pub fn move_to(&mut self, m: Option<&CGAffineTransform>, x: f64, y: f64) {
        self.elements.push(CGPathElement::MoveTo(Self::xform(m, x, y)));
    }

    pub fn add_line_to(&mut self, m: Option<&CGAffineTransform>, x: f64, y: f64) {
        self.elements.push(CGPathElement::LineTo(Self::xform(m, x, y)));
    }

    pub fn add_quad_curve_to(
        &mut self,
        m: Option<&CGAffineTransform>,
        cpx: f64,
        cpy: f64,
        x: f64,
        y: f64,
    ) {
        self.elements.push(CGPathElement::QuadCurveTo {
            cp: Self::xform(m, cpx, cpy),
            end: Self::xform(m, x, y),
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_curve_to(
        &mut self,
        m: Option<&CGAffineTransform>,
        cp1x: f64,
        cp1y: f64,
        cp2x: f64,
        cp2y: f64,
        x: f64,
        y: f64,
    ) {
        self.elements.push(CGPathElement::CurveTo {
            cp1: Self::xform(m, cp1x, cp1y),
            cp2: Self::xform(m, cp2x, cp2y),
            end: Self::xform(m, x, y),
        });
    }

    pub fn add_rect(&mut self, m: Option<&CGAffineTransform>, rect: CGRect) {
        let (x, y, w, h) = (rect.origin.x, rect.origin.y, rect.size.width, rect.size.height);
        self.move_to(m, x, y);
        self.add_line_to(m, x + w, y);
        self.add_line_to(m, x + w, y + h);
        self.add_line_to(m, x, y + h);
        self.close_subpath();
    }

    /// Standard 4-segment cubic Bezier ellipse approximation (`kappa = 4/3 * (sqrt(2) - 1)`).
    pub fn add_ellipse_in_rect(&mut self, m: Option<&CGAffineTransform>, rect: CGRect) {
        const KAPPA: f64 = 0.552_284_749_830_793_6;
        let rx = rect.size.width * 0.5;
        let ry = rect.size.height * 0.5;
        let cx = rect.origin.x + rx;
        let cy = rect.origin.y + ry;
        let ox = rx * KAPPA;
        let oy = ry * KAPPA;

        self.move_to(m, cx + rx, cy);
        self.add_curve_to(m, cx + rx, cy + oy, cx + ox, cy + ry, cx, cy + ry);
        self.add_curve_to(m, cx - ox, cy + ry, cx - rx, cy + oy, cx - rx, cy);
        self.add_curve_to(m, cx - rx, cy - oy, cx - ox, cy - ry, cx, cy - ry);
        self.add_curve_to(m, cx + ox, cy - ry, cx + rx, cy - oy, cx + rx, cy);
        self.close_subpath();
    }

    pub fn close_subpath(&mut self) {
        self.elements.push(CGPathElement::CloseSubpath);
    }

    pub fn current_point(&self) -> CGPoint {
        let mut start = CGPoint::default();
        let mut cur = CGPoint::default();
        for &el in &self.elements {
            match el {
                CGPathElement::MoveTo(p) => {
                    start = p;
                    cur = p;
                }
                CGPathElement::LineTo(p)
                | CGPathElement::QuadCurveTo { end: p, .. }
                | CGPathElement::CurveTo { end: p, .. } => {
                    cur = p;
                }
                CGPathElement::CloseSubpath => {
                    cur = start;
                }
            }
        }
        cur
    }

    pub fn bounding_box(&self) -> CGRect {
        if self.elements.is_empty() {
            return CGRect::default();
        }
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut include = |p: CGPoint| {
            min_x = min_x.min(p.x);
            min_y = min_y.min(p.y);
            max_x = max_x.max(p.x);
            max_y = max_y.max(p.y);
        };
        for &el in &self.elements {
            match el {
                CGPathElement::MoveTo(p) | CGPathElement::LineTo(p) => include(p),
                CGPathElement::QuadCurveTo { cp, end } => {
                    include(cp);
                    include(end);
                }
                CGPathElement::CurveTo { cp1, cp2, end } => {
                    include(cp1);
                    include(cp2);
                    include(end);
                }
                CGPathElement::CloseSubpath => {}
            }
        }
        if !min_x.is_finite() {
            CGRect::default()
        } else {
            CGRect::new(min_x, min_y, max_x - min_x, max_y - min_y)
        }
    }

    /// Flatten all curves into subpaths of straight line segments for 2D rasterization.
    pub fn flatten(&self, curve_steps: usize) -> Vec<(Vec<CGPoint>, bool)> {
        let steps = curve_steps.max(4);
        let mut subpaths: Vec<(Vec<CGPoint>, bool)> = Vec::new();
        let mut cur_pts: Vec<CGPoint> = Vec::new();
        let mut cur = CGPoint::default();

        for &el in &self.elements {
            match el {
                CGPathElement::MoveTo(p) => {
                    if !cur_pts.is_empty() {
                        subpaths.push((std::mem::take(&mut cur_pts), false));
                    }
                    cur_pts.push(p);
                    cur = p;
                }
                CGPathElement::LineTo(p) => {
                    if cur_pts.is_empty() {
                        cur_pts.push(cur);
                    }
                    cur_pts.push(p);
                    cur = p;
                }
                CGPathElement::QuadCurveTo { cp, end } => {
                    let p0 = cur;
                    for i in 1..=steps {
                        let t = i as f64 / steps as f64;
                        let u = 1.0 - t;
                        let x = u * u * p0.x + 2.0 * u * t * cp.x + t * t * end.x;
                        let y = u * u * p0.y + 2.0 * u * t * cp.y + t * t * end.y;
                        cur_pts.push(CGPoint { x, y });
                    }
                    cur = end;
                }
                CGPathElement::CurveTo { cp1, cp2, end } => {
                    let p0 = cur;
                    for i in 1..=steps {
                        let t = i as f64 / steps as f64;
                        let u = 1.0 - t;
                        let x = u * u * u * p0.x
                            + 3.0 * u * u * t * cp1.x
                            + 3.0 * u * t * t * cp2.x
                            + t * t * t * end.x;
                        let y = u * u * u * p0.y
                            + 3.0 * u * u * t * cp1.y
                            + 3.0 * u * t * t * cp2.y
                            + t * t * t * end.y;
                        cur_pts.push(CGPoint { x, y });
                    }
                    cur = end;
                }
                CGPathElement::CloseSubpath => {
                    if !cur_pts.is_empty() {
                        let first = cur_pts[0];
                        subpaths.push((std::mem::take(&mut cur_pts), true));
                        cur = first;
                    }
                }
            }
        }
        if !cur_pts.is_empty() {
            subpaths.push((cur_pts, false));
        }
        subpaths
    }
}

/// Apply a `CGPath` into a `CGContext`'s active path buffer.
pub fn replay_path_into_context(ctx: &mut CGContext, path: &CGPath) {
    for (pts, closed) in path.flatten(16) {
        if let Some((first, rest)) = pts.split_first() {
            ctx.move_to(first.x, first.y);
            for p in rest {
                ctx.add_line_to(p.x, p.y);
            }
            if closed {
                ctx.close_path();
            }
        }
    }
}

#[inline]
unsafe fn opt_xform<'a>(m: *const CGAffineTransform) -> Option<&'a CGAffineTransform> {
    if m.is_null() { None } else { Some(unsafe { &*m }) }
}

// --- CGPath C ABI Exports ---

pub extern "C" fn cg_path_create_mutable() -> *mut c_void {
    Box::into_raw(Box::new(CGPath::new())) as *mut c_void
}

pub extern "C" fn cg_path_create_copy(path: *const c_void) -> *mut c_void {
    if path.is_null() {
        return std::ptr::null_mut();
    }
    let cloned = unsafe { (*(path as *const CGPath)).clone() };
    Box::into_raw(Box::new(cloned)) as *mut c_void
}

pub extern "C" fn cg_path_retain(path: *mut c_void) -> *mut c_void {
    if !path.is_null() {
        unsafe { (*(path as *const CGPath)).refcount.fetch_add(1, Ordering::Relaxed) };
    }
    path
}

pub extern "C" fn cg_path_release(path: *mut c_void) {
    if path.is_null() {
        return;
    }
    let prev = unsafe { (*(path as *const CGPath)).refcount.fetch_sub(1, Ordering::AcqRel) };
    if prev <= 1 {
        drop(unsafe { Box::from_raw(path as *mut CGPath) });
    }
}

pub extern "C" fn cg_path_move_to_point(
    path: *mut c_void,
    m: *const CGAffineTransform,
    x: f64,
    y: f64,
) {
    if !path.is_null() {
        unsafe { (*(path as *mut CGPath)).move_to(opt_xform(m), x, y) };
    }
}

pub extern "C" fn cg_path_add_line_to_point(
    path: *mut c_void,
    m: *const CGAffineTransform,
    x: f64,
    y: f64,
) {
    if !path.is_null() {
        unsafe { (*(path as *mut CGPath)).add_line_to(opt_xform(m), x, y) };
    }
}

pub extern "C" fn cg_path_add_quad_curve_to_point(
    path: *mut c_void,
    m: *const CGAffineTransform,
    cpx: f64,
    cpy: f64,
    x: f64,
    y: f64,
) {
    if !path.is_null() {
        unsafe { (*(path as *mut CGPath)).add_quad_curve_to(opt_xform(m), cpx, cpy, x, y) };
    }
}

pub extern "C" fn cg_path_add_curve_to_point(
    path: *mut c_void,
    m: *const CGAffineTransform,
    cp1x: f64,
    cp1y: f64,
    cp2x: f64,
    cp2y: f64,
    x: f64,
    y: f64,
) {
    if !path.is_null() {
        unsafe { (*(path as *mut CGPath)).add_curve_to(opt_xform(m), cp1x, cp1y, cp2x, cp2y, x, y) };
    }
}

pub extern "C" fn cg_path_add_rect(path: *mut c_void, m: *const CGAffineTransform, rect: CGRect) {
    if !path.is_null() {
        unsafe { (*(path as *mut CGPath)).add_rect(opt_xform(m), rect) };
    }
}

pub extern "C" fn cg_path_add_ellipse_in_rect(
    path: *mut c_void,
    m: *const CGAffineTransform,
    rect: CGRect,
) {
    if !path.is_null() {
        unsafe { (*(path as *mut CGPath)).add_ellipse_in_rect(opt_xform(m), rect) };
    }
}

pub extern "C" fn cg_path_close_subpath(path: *mut c_void) {
    if !path.is_null() {
        unsafe { (*(path as *mut CGPath)).close_subpath() };
    }
}

pub extern "C" fn cg_path_is_empty(path: *const c_void) -> bool {
    if path.is_null() { true } else { unsafe { (*(path as *const CGPath)).is_empty() } }
}

pub extern "C" fn cg_path_get_current_point(path: *const c_void) -> CGPoint {
    if path.is_null() {
        CGPoint::default()
    } else {
        unsafe { (*(path as *const CGPath)).current_point() }
    }
}

pub extern "C" fn cg_path_get_bounding_box(path: *const c_void) -> CGRect {
    if path.is_null() {
        CGRect::default()
    } else {
        unsafe { (*(path as *const CGPath)).bounding_box() }
    }
}

// --- Extended CGContext Path & CTM C ABI Exports ---

pub extern "C" fn cg_context_concat_ctm(ctx: *mut c_void, transform: CGAffineTransform) {
    if !ctx.is_null() {
        unsafe { (*(ctx as *mut CGContext)).concat_ctm(transform) };
    }
}

pub extern "C" fn cg_context_rotate_ctm(ctx: *mut c_void, angle: f64) {
    if !ctx.is_null() {
        unsafe { (*(ctx as *mut CGContext)).rotate_ctm(angle) };
    }
}

pub extern "C" fn cg_context_get_ctm(ctx: *const c_void) -> CGAffineTransform {
    if ctx.is_null() {
        CGAffineTransform::IDENTITY
    } else {
        unsafe { (*(ctx as *const CGContext)).get_ctm() }
    }
}

pub extern "C" fn cg_context_add_path(ctx: *mut c_void, path: *const c_void) {
    if !ctx.is_null() && !path.is_null() {
        unsafe { replay_path_into_context(&mut *(ctx as *mut CGContext), &*(path as *const CGPath)) };
    }
}

pub extern "C" fn cg_context_add_curve_to_point(
    ctx: *mut c_void,
    cp1x: f64,
    cp1y: f64,
    cp2x: f64,
    cp2y: f64,
    x: f64,
    y: f64,
) {
    if !ctx.is_null() {
        let mut tmp = CGPath::new();
        tmp.add_curve_to(None, cp1x, cp1y, cp2x, cp2y, x, y);
        unsafe { replay_path_into_context(&mut *(ctx as *mut CGContext), &tmp) };
    }
}

pub extern "C" fn cg_context_add_rect(ctx: *mut c_void, rect: CGRect) {
    if !ctx.is_null() {
        let mut tmp = CGPath::new();
        tmp.add_rect(None, rect);
        unsafe { replay_path_into_context(&mut *(ctx as *mut CGContext), &tmp) };
    }
}

pub extern "C" fn cg_context_add_ellipse_in_rect(ctx: *mut c_void, rect: CGRect) {
    if !ctx.is_null() {
        let mut tmp = CGPath::new();
        tmp.add_ellipse_in_rect(None, rect);
        unsafe { replay_path_into_context(&mut *(ctx as *mut CGContext), &tmp) };
    }
}

// --- CGAffineTransform C ABI Exports ---

#[allow(non_upper_case_globals)]
pub static CGAffineTransformIdentity: CGAffineTransform = CGAffineTransform::IDENTITY;

pub extern "C" fn cg_affine_transform_make_translation(tx: f64, ty: f64) -> CGAffineTransform {
    CGAffineTransform::translation(tx, ty)
}

pub extern "C" fn cg_affine_transform_make_scale(sx: f64, sy: f64) -> CGAffineTransform {
    CGAffineTransform::scale(sx, sy)
}

pub extern "C" fn cg_affine_transform_make_rotation(angle: f64) -> CGAffineTransform {
    CGAffineTransform::rotation(angle)
}

pub extern "C" fn cg_affine_transform_concat(
    t1: CGAffineTransform,
    t2: CGAffineTransform,
) -> CGAffineTransform {
    t1.concat(t2)
}

pub extern "C" fn cg_affine_transform_invert(t: CGAffineTransform) -> CGAffineTransform {
    t.invert()
}

pub extern "C" fn cg_affine_transform_is_identity(t: CGAffineTransform) -> bool {
    t.is_identity()
}

// --- ColorSpace C ABI Exports ---

use crate::ca_animation::SyncCStrPtr;

static CS_SRGB: &[u8] = b"kCGColorSpaceSRGB\0";
static CS_GENERIC_RGB: &[u8] = b"kCGColorSpaceGenericRGB\0";
static CS_DISPLAY_P3: &[u8] = b"kCGColorSpaceDisplayP3\0";
static CS_GENERIC_GRAY: &[u8] = b"kCGColorSpaceGenericGray\0";
static CS_GENERIC_GRAY_22: &[u8] = b"kCGColorSpaceGenericGrayGamma2_2\0";
static CS_LINEAR_SRGB: &[u8] = b"kCGColorSpaceLinearSRGB\0";
static CS_EXTENDED_SRGB: &[u8] = b"kCGColorSpaceExtendedSRGB\0";

#[allow(non_upper_case_globals)]
pub static kCGColorSpaceSRGB: SyncCStrPtr = SyncCStrPtr(CS_SRGB.as_ptr());
#[allow(non_upper_case_globals)]
pub static kCGColorSpaceGenericRGB: SyncCStrPtr = SyncCStrPtr(CS_GENERIC_RGB.as_ptr());
#[allow(non_upper_case_globals)]
pub static kCGColorSpaceDisplayP3: SyncCStrPtr = SyncCStrPtr(CS_DISPLAY_P3.as_ptr());
#[allow(non_upper_case_globals)]
pub static kCGColorSpaceGenericGray: SyncCStrPtr = SyncCStrPtr(CS_GENERIC_GRAY.as_ptr());
#[allow(non_upper_case_globals)]
pub static kCGColorSpaceGenericGrayGamma2_2: SyncCStrPtr = SyncCStrPtr(CS_GENERIC_GRAY_22.as_ptr());
#[allow(non_upper_case_globals)]
pub static kCGColorSpaceLinearSRGB: SyncCStrPtr = SyncCStrPtr(CS_LINEAR_SRGB.as_ptr());
#[allow(non_upper_case_globals)]
pub static kCGColorSpaceExtendedSRGB: SyncCStrPtr = SyncCStrPtr(CS_EXTENDED_SRGB.as_ptr());

pub extern "C" fn cg_color_space_create_device_gray() -> *mut c_void {
    Box::into_raw(Box::new(CGColorSpace {
        name: "kCGColorSpaceDeviceGray".into(),
        components: 1,
    })) as *mut c_void
}

pub extern "C" fn cg_color_space_create_with_name(name: *const c_void) -> *mut c_void {
    crate::cg_colorspace::cg_color_space_create_with_name(name)
}

pub extern "C" fn cg_color_space_get_number_of_components(space: *const c_void) -> usize {
    if space.is_null() {
        0
    } else {
        unsafe { (*(space as *const CGColorSpace)).components as usize }
    }
}

// --- Display & Cursor Management ---

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CGDisplayUUID {
    pub bytes: [u8; 16],
}

static CURSOR_POS: Mutex<CGPoint> = Mutex::new(CGPoint { x: 0.0, y: 0.0 });
static MOUSE_ASSOCIATED: AtomicBool = AtomicBool::new(true);

pub fn current_cursor_position() -> CGPoint {
    *CURSOR_POS.lock().unwrap()
}

pub fn is_mouse_cursor_associated() -> bool {
    MOUSE_ASSOCIATED.load(Ordering::Acquire)
}

pub extern "C" fn cg_display_create_uuid_from_display_id(display: u32) -> *mut c_void {
    let b = display.to_be_bytes();
    let uuid = CGDisplayUUID {
        bytes: [
            0x0B, 0x01, 0x00, 0x70, 0xD1, 0x5A, 0x4A, 0x07,
            0x80, 0x00, 0x00, 0x00, b[0], b[1], b[2], b[3],
        ],
    };
    Box::into_raw(Box::new(uuid)) as *mut c_void
}

pub extern "C" fn cg_display_unit_number(display: u32) -> u32 {
    display.saturating_sub(1)
}

pub extern "C" fn cg_display_move_cursor_to_point(_display: u32, point: CGPoint) -> i32 {
    *CURSOR_POS.lock().unwrap() = point;
    0
}

pub extern "C" fn cg_associate_mouse_and_mouse_cursor_position(connected: bool) -> i32 {
    MOUSE_ASSOCIATED.store(connected, Ordering::Release);
    0
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, usize)] = &[
        ("_CGPathCreateMutable", cg_path_create_mutable as *const () as usize),
        ("_CGPathCreateCopy", cg_path_create_copy as *const () as usize),
        ("_CGPathRetain", cg_path_retain as *const () as usize),
        ("_CGPathRelease", cg_path_release as *const () as usize),
        ("_CGPathMoveToPoint", cg_path_move_to_point as *const () as usize),
        ("_CGPathAddLineToPoint", cg_path_add_line_to_point as *const () as usize),
        ("_CGPathAddQuadCurveToPoint", cg_path_add_quad_curve_to_point as *const () as usize),
        ("_CGPathAddCurveToPoint", cg_path_add_curve_to_point as *const () as usize),
        ("_CGPathAddRect", cg_path_add_rect as *const () as usize),
        ("_CGPathAddEllipseInRect", cg_path_add_ellipse_in_rect as *const () as usize),
        ("_CGPathCloseSubpath", cg_path_close_subpath as *const () as usize),
        ("_CGPathIsEmpty", cg_path_is_empty as *const () as usize),
        ("_CGPathGetCurrentPoint", cg_path_get_current_point as *const () as usize),
        ("_CGPathGetBoundingBox", cg_path_get_bounding_box as *const () as usize),
        ("_CGContextConcatCTM", cg_context_concat_ctm as *const () as usize),
        ("_CGContextRotateCTM", cg_context_rotate_ctm as *const () as usize),
        ("_CGContextGetCTM", cg_context_get_ctm as *const () as usize),
        ("_CGContextAddPath", cg_context_add_path as *const () as usize),
        ("_CGContextAddCurveToPoint", cg_context_add_curve_to_point as *const () as usize),
        ("_CGContextAddRect", cg_context_add_rect as *const () as usize),
        ("_CGContextAddEllipseInRect", cg_context_add_ellipse_in_rect as *const () as usize),
        ("_CGAffineTransformIdentity", &CGAffineTransformIdentity as *const _ as usize),
        ("_CGAffineTransformMakeTranslation", cg_affine_transform_make_translation as *const () as usize),
        ("_CGAffineTransformMakeScale", cg_affine_transform_make_scale as *const () as usize),
        ("_CGAffineTransformMakeRotation", cg_affine_transform_make_rotation as *const () as usize),
        ("_CGAffineTransformConcat", cg_affine_transform_concat as *const () as usize),
        ("_CGAffineTransformInvert", cg_affine_transform_invert as *const () as usize),
        ("_CGAffineTransformIsIdentity", cg_affine_transform_is_identity as *const () as usize),
        ("_CGColorSpaceCreateWithName", cg_color_space_create_with_name as *const () as usize),
        ("_CGColorSpaceCreateDeviceGray", cg_color_space_create_device_gray as *const () as usize),
        ("_CGColorSpaceGetNumberOfComponents", cg_color_space_get_number_of_components as *const () as usize),
        ("_kCGColorSpaceSRGB", &kCGColorSpaceSRGB as *const _ as usize),
        ("_kCGColorSpaceGenericRGB", &kCGColorSpaceGenericRGB as *const _ as usize),
        ("_kCGColorSpaceDisplayP3", &kCGColorSpaceDisplayP3 as *const _ as usize),
        ("_kCGColorSpaceGenericGray", &kCGColorSpaceGenericGray as *const _ as usize),
        ("_kCGColorSpaceGenericGrayGamma2_2", &kCGColorSpaceGenericGrayGamma2_2 as *const _ as usize),
        ("_kCGColorSpaceLinearSRGB", &kCGColorSpaceLinearSRGB as *const _ as usize),
        ("_kCGColorSpaceExtendedSRGB", &kCGColorSpaceExtendedSRGB as *const _ as usize),
        ("_CGDisplayCreateUUIDFromDisplayID", cg_display_create_uuid_from_display_id as *const () as usize),
        ("_CGDisplayUnitNumber", cg_display_unit_number as *const () as usize),
        ("_CGDisplayMoveCursorToPoint", cg_display_move_cursor_to_point as *const () as usize),
        ("_CGAssociateMouseAndMouseCursorPosition", cg_associate_mouse_and_mouse_cursor_position as *const () as usize),
    ];
    for &(k, v) in entries {
        syms.insert(k, v);
    }
}
