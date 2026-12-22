//! CG geometry. Layout matches the macOS x86_64 ABI (CGFloat is f64).

use std::sync::atomic::Ordering;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CGPoint {
    pub x: f64,
    pub y: f64,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CGSize {
    pub width: f64,
    pub height: f64,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CGRect {
    pub origin: CGPoint,
    pub size: CGSize,
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CGAffineTransform {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub tx: f64,
    pub ty: f64,
}

pub static CG_RECT_ZERO: CGRect = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 0.0, height: 0.0 } };
pub static CG_POINT_ZERO: CGPoint = CGPoint { x: 0.0, y: 0.0 };
pub static CG_SIZE_ZERO: CGSize = CGSize { width: 0.0, height: 0.0 };
pub static CG_RECT_NULL: CGRect = CGRect {
    origin: CGPoint { x: f64::INFINITY, y: f64::INFINITY },
    size: CGSize { width: 0.0, height: 0.0 },
};
pub static CG_RECT_INFINITE: CGRect = CGRect {
    origin: CGPoint { x: f64::NEG_INFINITY, y: f64::NEG_INFINITY },
    size: CGSize { width: f64::INFINITY, height: f64::INFINITY },
};
pub static CG_AFFINE_IDENTITY: CGAffineTransform = CGAffineTransform { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx: 0.0, ty: 0.0 };

impl CGAffineTransform {
    pub fn identity() -> Self {
        CG_AFFINE_IDENTITY
    }
    pub fn apply(self, x: f64, y: f64) -> (f64, f64) {
        (self.a * x + self.c * y + self.tx, self.b * x + self.d * y + self.ty)
    }
    pub fn apply_vec(self, x: f64, y: f64) -> (f64, f64) {
        (self.a * x + self.c * y, self.b * x + self.d * y)
    }
    /// `self` then `next` (CGAffineTransformConcat).
    pub fn then(self, next: Self) -> Self {
        Self {
            a: next.a * self.a + next.c * self.b,
            b: next.b * self.a + next.d * self.b,
            c: next.a * self.c + next.c * self.d,
            d: next.b * self.c + next.d * self.d,
            tx: next.a * self.tx + next.c * self.ty + next.tx,
            ty: next.b * self.tx + next.d * self.ty + next.ty,
        }
    }
    pub fn det(self) -> f64 {
        self.a * self.d - self.b * self.c
    }
    pub fn inverted(self) -> Self {
        let det = self.det();
        if !det.is_finite() || det.abs() < 1e-12 {
            return self;
        }
        Self {
            a: self.d / det,
            b: -self.b / det,
            c: -self.c / det,
            d: self.a / det,
            tx: (self.c * self.ty - self.d * self.tx) / det,
            ty: (self.b * self.tx - self.a * self.ty) / det,
        }
    }
    pub fn is_identity(self) -> bool {
        self.a == 1.0 && self.b == 0.0 && self.c == 0.0 && self.d == 1.0 && self.tx == 0.0 && self.ty == 0.0
    }
    pub fn axis_aligned(self) -> bool {
        self.b.abs() < 1e-9 && self.c.abs() < 1e-9
    }
}

pub fn rect_std(r: CGRect) -> CGRect {
    let mut r = r;
    if r.size.width < 0.0 {
        r.origin.x += r.size.width;
        r.size.width = -r.size.width;
    }
    if r.size.height < 0.0 {
        r.origin.y += r.size.height;
        r.size.height = -r.size.height;
    }
    r
}
pub fn rect_is_null(r: CGRect) -> bool {
    r.origin.x == f64::INFINITY || r.origin.y == f64::INFINITY
}
pub fn rect_is_infinite(r: CGRect) -> bool {
    r.size.width == f64::INFINITY || r.size.height == f64::INFINITY
}
pub fn rect_is_empty(r: CGRect) -> bool {
    r.size.width <= 0.0 || r.size.height <= 0.0
}
pub fn rect_min_x(r: CGRect) -> f64 {
    r.origin.x
}
pub fn rect_min_y(r: CGRect) -> f64 {
    r.origin.y
}
pub fn rect_max_x(r: CGRect) -> f64 {
    r.origin.x + r.size.width
}
pub fn rect_max_y(r: CGRect) -> f64 {
    r.origin.y + r.size.height
}
pub fn rect_mid_x(r: CGRect) -> f64 {
    r.origin.x + r.size.width * 0.5
}
pub fn rect_mid_y(r: CGRect) -> f64 {
    r.origin.y + r.size.height * 0.5
}
pub fn rect_eq(a: CGRect, b: CGRect) -> bool {
    a.origin.x == b.origin.x && a.origin.y == b.origin.y && a.size.width == b.size.width && a.size.height == b.size.height
}
pub fn rect_contains_point(r: CGRect, p: CGPoint) -> bool {
    if rect_is_null(r) || rect_is_empty(r) {
        return false;
    }
    p.x >= r.origin.x && p.x < r.origin.x + r.size.width && p.y >= r.origin.y && p.y < r.origin.y + r.size.height
}
pub fn rect_contains_rect(a: CGRect, b: CGRect) -> bool {
    if rect_is_null(a) || rect_is_null(b) || rect_is_empty(b) {
        return false;
    }
    b.origin.x >= a.origin.x && b.origin.y >= a.origin.y && rect_max_x(b) <= rect_max_x(a) && rect_max_y(b) <= rect_max_y(a)
}
pub fn rect_intersects(a: CGRect, b: CGRect) -> bool {
    !rect_is_empty(rect_intersection(a, b)) && !rect_is_null(rect_intersection(a, b))
}
pub fn rect_intersection(a: CGRect, b: CGRect) -> CGRect {
    if rect_is_null(a) || rect_is_null(b) {
        return CG_RECT_NULL;
    }
    if rect_is_infinite(a) {
        return b;
    }
    if rect_is_infinite(b) {
        return a;
    }
    let a = rect_std(a);
    let b = rect_std(b);
    let x0 = a.origin.x.max(b.origin.x);
    let y0 = a.origin.y.max(b.origin.y);
    let x1 = rect_max_x(a).min(rect_max_x(b));
    let y1 = rect_max_y(a).min(rect_max_y(b));
    if x1 <= x0 || y1 <= y0 {
        CG_RECT_NULL
    } else {
        CGRect { origin: CGPoint { x: x0, y: y0 }, size: CGSize { width: x1 - x0, height: y1 - y0 } }
    }
}
pub fn rect_union(a: CGRect, b: CGRect) -> CGRect {
    if rect_is_null(a) {
        return b;
    }
    if rect_is_null(b) {
        return a;
    }
    if rect_is_infinite(a) || rect_is_infinite(b) {
        return CG_RECT_INFINITE;
    }
    let a = rect_std(a);
    let b = rect_std(b);
    if rect_is_empty(a) {
        return b;
    }
    if rect_is_empty(b) {
        return a;
    }
    let x0 = a.origin.x.min(b.origin.x);
    let y0 = a.origin.y.min(b.origin.y);
    let x1 = rect_max_x(a).max(rect_max_x(b));
    let y1 = rect_max_y(a).max(rect_max_y(b));
    CGRect { origin: CGPoint { x: x0, y: y0 }, size: CGSize { width: x1 - x0, height: y1 - y0 } }
}
pub fn rect_inset(r: CGRect, dx: f64, dy: f64) -> CGRect {
    if rect_is_null(r) || rect_is_infinite(r) {
        return r;
    }
    CGRect {
        origin: CGPoint { x: r.origin.x + dx, y: r.origin.y + dy },
        size: CGSize { width: r.size.width - 2.0 * dx, height: r.size.height - 2.0 * dy },
    }
}
pub fn rect_offset(r: CGRect, dx: f64, dy: f64) -> CGRect {
    if rect_is_null(r) || rect_is_infinite(r) {
        return r;
    }
    CGRect { origin: CGPoint { x: r.origin.x + dx, y: r.origin.y + dy }, size: r.size }
}
pub fn rect_integral(r: CGRect) -> CGRect {
    if rect_is_null(r) || rect_is_empty(r) || rect_is_infinite(r) {
        return r;
    }
    let r = rect_std(r);
    let x0 = r.origin.x.floor();
    let y0 = r.origin.y.floor();
    let x1 = rect_max_x(r).ceil();
    let y1 = rect_max_y(r).ceil();
    CGRect { origin: CGPoint { x: x0, y: y0 }, size: CGSize { width: x1 - x0, height: y1 - y0 } }
}
pub fn rect_apply(r: CGRect, t: CGAffineTransform) -> CGRect {
    if rect_is_null(r) {
        return r;
    }
    if rect_is_infinite(r) {
        return r;
    }
    let r = rect_std(r);
    let pts = [
        t.apply(r.origin.x, r.origin.y),
        t.apply(rect_max_x(r), r.origin.y),
        t.apply(r.origin.x, rect_max_y(r)),
        t.apply(rect_max_x(r), rect_max_y(r)),
    ];
    let mut minx = f64::INFINITY;
    let mut miny = f64::INFINITY;
    let mut maxx = f64::NEG_INFINITY;
    let mut maxy = f64::NEG_INFINITY;
    for (x, y) in pts {
        minx = minx.min(x);
        miny = miny.min(y);
        maxx = maxx.max(x);
        maxy = maxy.max(y);
    }
    CGRect { origin: CGPoint { x: minx, y: miny }, size: CGSize { width: maxx - minx, height: maxy - miny } }
}

fn xform_ptr(p: *const CGAffineTransform) -> CGAffineTransform {
    if p.is_null() {
        CG_AFFINE_IDENTITY
    } else {
        unsafe { *p }
    }
}

pub unsafe extern "C" fn CGPointMake(x: f64, y: f64) -> CGPoint {
    CGPoint { x, y }
}
pub unsafe extern "C" fn CGSizeMake(w: f64, h: f64) -> CGSize {
    CGSize { width: w, height: h }
}
pub unsafe extern "C" fn CGRectMake(x: f64, y: f64, w: f64, h: f64) -> CGRect {
    CGRect { origin: CGPoint { x, y }, size: CGSize { width: w, height: h } }
}
pub unsafe extern "C" fn CGRectGetMinX(r: CGRect) -> f64 {
    rect_min_x(r)
}
pub unsafe extern "C" fn CGRectGetMidX(r: CGRect) -> f64 {
    rect_mid_x(r)
}
pub unsafe extern "C" fn CGRectGetMaxX(r: CGRect) -> f64 {
    rect_max_x(r)
}
pub unsafe extern "C" fn CGRectGetMinY(r: CGRect) -> f64 {
    rect_min_y(r)
}
pub unsafe extern "C" fn CGRectGetMidY(r: CGRect) -> f64 {
    rect_mid_y(r)
}
pub unsafe extern "C" fn CGRectGetMaxY(r: CGRect) -> f64 {
    rect_max_y(r)
}
pub unsafe extern "C" fn CGRectGetWidth(r: CGRect) -> f64 {
    r.size.width
}
pub unsafe extern "C" fn CGRectGetHeight(r: CGRect) -> f64 {
    r.size.height
}
pub unsafe extern "C" fn CGRectIsEmpty(r: CGRect) -> bool {
    rect_is_empty(r)
}
pub unsafe extern "C" fn CGRectIsNull(r: CGRect) -> bool {
    rect_is_null(r)
}
pub unsafe extern "C" fn CGRectIsInfinite(r: CGRect) -> bool {
    rect_is_infinite(r)
}
pub unsafe extern "C" fn CGRectEqualToRect(a: CGRect, b: CGRect) -> bool {
    rect_eq(a, b)
}
pub unsafe extern "C" fn CGRectIntersectsRect(a: CGRect, b: CGRect) -> bool {
    let i = rect_intersection(a, b);
    !rect_is_null(i) && !rect_is_empty(i)
}
pub unsafe extern "C" fn CGRectContainsPoint(r: CGRect, p: CGPoint) -> bool {
    rect_contains_point(r, p)
}
pub unsafe extern "C" fn CGRectContainsRect(a: CGRect, b: CGRect) -> bool {
    rect_contains_rect(a, b)
}
pub unsafe extern "C" fn CGRectInset(r: CGRect, dx: f64, dy: f64) -> CGRect {
    rect_inset(r, dx, dy)
}
pub unsafe extern "C" fn CGRectOffset(r: CGRect, dx: f64, dy: f64) -> CGRect {
    rect_offset(r, dx, dy)
}
pub unsafe extern "C" fn CGRectUnion(a: CGRect, b: CGRect) -> CGRect {
    rect_union(a, b)
}
pub unsafe extern "C" fn CGRectIntersection(a: CGRect, b: CGRect) -> CGRect {
    rect_intersection(a, b)
}
pub unsafe extern "C" fn CGRectStandardize(r: CGRect) -> CGRect {
    if rect_is_null(r) || rect_is_infinite(r) {
        r
    } else {
        rect_std(r)
    }
}
pub unsafe extern "C" fn CGRectIntegral(r: CGRect) -> CGRect {
    rect_integral(r)
}
pub unsafe extern "C" fn CGRectDivide(rect: CGRect, slice: *mut CGRect, remainder: *mut CGRect, amount: f64, edge: i32) {
    let r = rect_std(rect);
    let (s, rem) = match edge {
        0 => {
            let a = amount.clamp(0.0, r.size.width);
            (
                CGRect { origin: r.origin, size: CGSize { width: a, height: r.size.height } },
                CGRect { origin: CGPoint { x: r.origin.x + a, y: r.origin.y }, size: CGSize { width: r.size.width - a, height: r.size.height } },
            )
        }
        1 => {
            let a = amount.clamp(0.0, r.size.height);
            (
                CGRect { origin: r.origin, size: CGSize { width: r.size.width, height: a } },
                CGRect { origin: CGPoint { x: r.origin.x, y: r.origin.y + a }, size: CGSize { width: r.size.width, height: r.size.height - a } },
            )
        }
        2 => {
            let a = amount.clamp(0.0, r.size.width);
            (
                CGRect { origin: CGPoint { x: r.origin.x + r.size.width - a, y: r.origin.y }, size: CGSize { width: a, height: r.size.height } },
                CGRect { origin: r.origin, size: CGSize { width: r.size.width - a, height: r.size.height } },
            )
        }
        _ => {
            let a = amount.clamp(0.0, r.size.height);
            (
                CGRect { origin: CGPoint { x: r.origin.x, y: r.origin.y + r.size.height - a }, size: CGSize { width: r.size.width, height: a } },
                CGRect { origin: r.origin, size: CGSize { width: r.size.width, height: r.size.height - a } },
            )
        }
    };
    if !slice.is_null() {
        unsafe { *slice = s }
    }
    if !remainder.is_null() {
        unsafe { *remainder = rem }
    }
}
pub unsafe extern "C" fn CGPointEqualToPoint(a: CGPoint, b: CGPoint) -> bool {
    a.x == b.x && a.y == b.y
}
pub unsafe extern "C" fn CGSizeEqualToSize(a: CGSize, b: CGSize) -> bool {
    a.width == b.width && a.height == b.height
}
pub unsafe extern "C" fn CGAffineTransformMake(a: f64, b: f64, c: f64, d: f64, tx: f64, ty: f64) -> CGAffineTransform {
    CGAffineTransform { a, b, c, d, tx, ty }
}
pub unsafe extern "C" fn CGAffineTransformMakeRotation(angle: f64) -> CGAffineTransform {
    let (s, c) = angle.sin_cos();
    CGAffineTransform { a: c, b: s, c: -s, d: c, tx: 0.0, ty: 0.0 }
}
pub unsafe extern "C" fn CGAffineTransformMakeScale(sx: f64, sy: f64) -> CGAffineTransform {
    CGAffineTransform { a: sx, b: 0.0, c: 0.0, d: sy, tx: 0.0, ty: 0.0 }
}
pub unsafe extern "C" fn CGAffineTransformMakeTranslation(tx: f64, ty: f64) -> CGAffineTransform {
    CGAffineTransform { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx, ty }
}
pub unsafe extern "C" fn CGAffineTransformTranslate(t: CGAffineTransform, tx: f64, ty: f64) -> CGAffineTransform {
    CGAffineTransform { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx, ty }.then(t)
}
pub unsafe extern "C" fn CGAffineTransformScale(t: CGAffineTransform, sx: f64, sy: f64) -> CGAffineTransform {
    CGAffineTransform { a: sx, b: 0.0, c: 0.0, d: sy, tx: 0.0, ty: 0.0 }.then(t)
}
pub unsafe extern "C" fn CGAffineTransformRotate(t: CGAffineTransform, angle: f64) -> CGAffineTransform {
    let (s, c) = angle.sin_cos();
    CGAffineTransform { a: c, b: s, c: -s, d: c, tx: 0.0, ty: 0.0 }.then(t)
}
pub unsafe extern "C" fn CGAffineTransformInvert(t: CGAffineTransform) -> CGAffineTransform {
    t.inverted()
}
pub unsafe extern "C" fn CGAffineTransformConcat(t1: CGAffineTransform, t2: CGAffineTransform) -> CGAffineTransform {
    t1.then(t2)
}
pub unsafe extern "C" fn CGAffineTransformEqualToTransform(a: CGAffineTransform, b: CGAffineTransform) -> bool {
    a.a == b.a && a.b == b.b && a.c == b.c && a.d == b.d && a.tx == b.tx && a.ty == b.ty
}
pub unsafe extern "C" fn CGAffineTransformIsIdentity(t: CGAffineTransform) -> bool {
    t.is_identity()
}
pub unsafe extern "C" fn CGPointApplyAffineTransform(p: CGPoint, t: CGAffineTransform) -> CGPoint {
    let (x, y) = t.apply(p.x, p.y);
    CGPoint { x, y }
}
pub unsafe extern "C" fn CGSizeApplyAffineTransform(s: CGSize, t: CGAffineTransform) -> CGSize {
    let (w, h) = t.apply_vec(s.width, s.height);
    CGSize { width: w, height: h }
}
pub unsafe extern "C" fn CGRectApplyAffineTransform(r: CGRect, t: CGAffineTransform) -> CGRect {
    rect_apply(r, t)
}

pub fn read_xform(p: *const CGAffineTransform) -> CGAffineTransform {
    xform_ptr(p)
}

pub fn lookup(n: &str) -> Option<u64> {
    let f: u64 = match n {
        "CGPointMake" => CGPointMake as u64,
        "CGSizeMake" => CGSizeMake as u64,
        "CGRectMake" => CGRectMake as u64,
        "CGRectGetMinX" => CGRectGetMinX as u64,
        "CGRectGetMidX" => CGRectGetMidX as u64,
        "CGRectGetMaxX" => CGRectGetMaxX as u64,
        "CGRectGetMinY" => CGRectGetMinY as u64,
        "CGRectGetMidY" => CGRectGetMidY as u64,
        "CGRectGetMaxY" => CGRectGetMaxY as u64,
        "CGRectGetWidth" => CGRectGetWidth as u64,
        "CGRectGetHeight" => CGRectGetHeight as u64,
        "CGRectIsEmpty" => CGRectIsEmpty as u64,
        "CGRectIsNull" => CGRectIsNull as u64,
        "CGRectIsInfinite" => CGRectIsInfinite as u64,
        "CGRectEqualToRect" => CGRectEqualToRect as u64,
        "CGRectIntersectsRect" => CGRectIntersectsRect as u64,
        "CGRectContainsPoint" => CGRectContainsPoint as u64,
        "CGRectContainsRect" => CGRectContainsRect as u64,
        "CGRectInset" => CGRectInset as u64,
        "CGRectOffset" => CGRectOffset as u64,
        "CGRectUnion" => CGRectUnion as u64,
        "CGRectIntersection" => CGRectIntersection as u64,
        "CGRectStandardize" => CGRectStandardize as u64,
        "CGRectIntegral" => CGRectIntegral as u64,
        "CGRectDivide" => CGRectDivide as u64,
        "CGPointEqualToPoint" => CGPointEqualToPoint as u64,
        "CGSizeEqualToSize" => CGSizeEqualToSize as u64,
        "CGAffineTransformMake" => CGAffineTransformMake as u64,
        "CGAffineTransformMakeRotation" => CGAffineTransformMakeRotation as u64,
        "CGAffineTransformMakeScale" => CGAffineTransformMakeScale as u64,
        "CGAffineTransformMakeTranslation" => CGAffineTransformMakeTranslation as u64,
        "CGAffineTransformTranslate" => CGAffineTransformTranslate as u64,
        "CGAffineTransformScale" => CGAffineTransformScale as u64,
        "CGAffineTransformRotate" => CGAffineTransformRotate as u64,
        "CGAffineTransformInvert" => CGAffineTransformInvert as u64,
        "CGAffineTransformConcat" => CGAffineTransformConcat as u64,
        "CGAffineTransformEqualToTransform" => CGAffineTransformEqualToTransform as u64,
        "CGAffineTransformIsIdentity" => CGAffineTransformIsIdentity as u64,
        "CGPointApplyAffineTransform" => CGPointApplyAffineTransform as u64,
        "CGSizeApplyAffineTransform" => CGSizeApplyAffineTransform as u64,
        "CGRectApplyAffineTransform" => CGRectApplyAffineTransform as u64,
        "CGRectZero" => &CG_RECT_ZERO as *const CGRect as u64,
        "CGRectNull" => &CG_RECT_NULL as *const CGRect as u64,
        "CGRectInfinite" => &CG_RECT_INFINITE as *const CGRect as u64,
        "CGPointZero" => &CG_POINT_ZERO as *const CGPoint as u64,
        "CGSizeZero" => &CG_SIZE_ZERO as *const CGSize as u64,
        "CGAffineTransformIdentity" => &CG_AFFINE_IDENTITY as *const CGAffineTransform as u64,
        _ => return None,
    };
    let _ = Ordering::Relaxed;
    Some(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_and_predicates() {
        assert_eq!(std::mem::size_of::<CGPoint>(), 16);
        assert_eq!(std::mem::size_of::<CGRect>(), 32);
        assert_eq!(std::mem::size_of::<CGAffineTransform>(), 48);
        unsafe {
            assert!(CGRectIsEmpty(CG_RECT_ZERO));
            assert!(!CGRectIsNull(CG_RECT_ZERO));
            assert!(CGRectIsNull(CG_RECT_NULL));
            assert!(CGRectIsEmpty(CG_RECT_NULL));
            assert!(CGRectIsInfinite(CG_RECT_INFINITE));
            assert!(!CGRectIsNull(CG_RECT_INFINITE));
            let a = CGRectMake(0.0, 0.0, 10.0, 10.0);
            let b = CGRectMake(5.0, 5.0, 10.0, 10.0);
            let i = CGRectIntersection(a, b);
            assert_eq!(i.size.width, 5.0);
            assert!(CGRectIsNull(CGRectIntersection(a, CGRectMake(20.0, 20.0, 2.0, 2.0))));
            let u = CGRectUnion(a, CGRectMake(8.0, 8.0, 4.0, 4.0));
            assert_eq!(u.size.width, 12.0);
            let t = CGAffineTransformScale(CGAffineTransformMakeTranslation(1.0, 2.0), 2.0, 3.0);
            let p = CGPointApplyAffineTransform(CGPoint { x: 4.0, y: 5.0 }, t);
            assert!((p.x - 9.0).abs() < 1e-9);
            assert!((p.y - 17.0).abs() < 1e-9);
            let inv = CGAffineTransformInvert(t);
            let back = CGPointApplyAffineTransform(p, inv);
            assert!((back.x - 4.0).abs() < 1e-6);
            assert!((back.y - 5.0).abs() < 1e-6);
        }
    }
}
