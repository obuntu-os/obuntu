//! Extended CoreGraphics geometry (`CGRect`, `CGAffineTransform`), `CGColor` / `CGColorSpace`,
//! `CGContext` state & gradients, `CGImage` / ImageIO (`CGImageSource`), `CGEvent` / screen
//! capture / `CGRegion`, and CoreImage (`CIImage`, `CIContext`) Objective-C classes.

use crate::cg_path::current_cursor_position;
use crate::context::CGContext;
use crate::types::{CGAffineTransform, CGColor, CGColorSpace, CGImage, CGPoint, CGRect, CGSize};
use obuntu_abi_darwin::cf::{
    cf_dict_create_mutable, cf_dict_set_value, cf_number_create, cf_url_get_fs_rep,
};
use obuntu_abi_darwin::cf_extra::{
    K_CF_TYPE_DICT_KEY_CALLBACKS, K_CF_TYPE_DICT_VALUE_CALLBACKS,
};
use obuntu_abi_darwin::sysctl::{
    cf_data_get_byte_ptr, cf_data_get_length, cf_string_create_with_cstr,
};
use obuntu_abi_objc::runtime::{
    class_addMethod, class_add_class_method, class_createInstance, is_objc_instance,
    objc_allocateClassPair, objc_getClass, objc_msgSend, objc_registerClassPair, object_getClass,
    ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

pub const CG_RECT_NULL: CGRect = CGRect {
    origin: CGPoint { x: f64::INFINITY, y: f64::INFINITY },
    size: CGSize { width: 0.0, height: 0.0 },
};

// --- CGRect Geometry ---

pub extern "C" fn cg_rect_is_null(rect: CGRect) -> bool {
    rect.origin.x == f64::INFINITY || rect.origin.y == f64::INFINITY
}

pub extern "C" fn cg_rect_standardize(rect: CGRect) -> CGRect {
    if cg_rect_is_null(rect) {
        return rect;
    }
    let (x, w) = if rect.size.width < 0.0 {
        (rect.origin.x + rect.size.width, -rect.size.width)
    } else {
        (rect.origin.x, rect.size.width)
    };
    let (y, h) = if rect.size.height < 0.0 {
        (rect.origin.y + rect.size.height, -rect.size.height)
    } else {
        (rect.origin.y, rect.size.height)
    };
    CGRect::new(x, y, w, h)
}

pub extern "C" fn cg_rect_is_empty(rect: CGRect) -> bool {
    cg_rect_is_null(rect)
        || rect.size.width == 0.0
        || rect.size.height == 0.0
        || rect.size.width.is_nan()
        || rect.size.height.is_nan()
}

pub extern "C" fn cg_rect_equal_to_rect(r1: CGRect, r2: CGRect) -> bool {
    let n1 = cg_rect_is_null(r1);
    let n2 = cg_rect_is_null(r2);
    if n1 && n2 {
        return true;
    }
    if n1 || n2 {
        return false;
    }
    let s1 = cg_rect_standardize(r1);
    let s2 = cg_rect_standardize(r2);
    s1.origin.x == s2.origin.x
        && s1.origin.y == s2.origin.y
        && s1.size.width == s2.size.width
        && s1.size.height == s2.size.height
}

pub extern "C" fn cg_rect_get_width(r: CGRect) -> f64 {
    if cg_rect_is_null(r) { 0.0 } else { r.size.width.abs() }
}

pub extern "C" fn cg_rect_get_height(r: CGRect) -> f64 {
    if cg_rect_is_null(r) { 0.0 } else { r.size.height.abs() }
}

pub extern "C" fn cg_rect_get_min_x(r: CGRect) -> f64 {
    if cg_rect_is_null(r) { f64::INFINITY } else { cg_rect_standardize(r).origin.x }
}

pub extern "C" fn cg_rect_get_min_y(r: CGRect) -> f64 {
    if cg_rect_is_null(r) { f64::INFINITY } else { cg_rect_standardize(r).origin.y }
}

pub extern "C" fn cg_rect_get_max_x(r: CGRect) -> f64 {
    if cg_rect_is_null(r) {
        f64::INFINITY
    } else {
        let s = cg_rect_standardize(r);
        s.origin.x + s.size.width
    }
}

pub extern "C" fn cg_rect_get_max_y(r: CGRect) -> f64 {
    if cg_rect_is_null(r) {
        f64::INFINITY
    } else {
        let s = cg_rect_standardize(r);
        s.origin.y + s.size.height
    }
}

pub extern "C" fn cg_rect_get_mid_x(r: CGRect) -> f64 {
    if cg_rect_is_null(r) {
        f64::INFINITY
    } else {
        let s = cg_rect_standardize(r);
        s.origin.x + s.size.width * 0.5
    }
}

pub extern "C" fn cg_rect_get_mid_y(r: CGRect) -> f64 {
    if cg_rect_is_null(r) {
        f64::INFINITY
    } else {
        let s = cg_rect_standardize(r);
        s.origin.y + s.size.height * 0.5
    }
}

pub extern "C" fn cg_rect_intersection(r1: CGRect, r2: CGRect) -> CGRect {
    if cg_rect_is_null(r1) || cg_rect_is_null(r2) {
        return CG_RECT_NULL;
    }
    let s1 = cg_rect_standardize(r1);
    let s2 = cg_rect_standardize(r2);
    let x0 = s1.origin.x.max(s2.origin.x);
    let y0 = s1.origin.y.max(s2.origin.y);
    let x1 = (s1.origin.x + s1.size.width).min(s2.origin.x + s2.size.width);
    let y1 = (s1.origin.y + s1.size.height).min(s2.origin.y + s2.size.height);
    if x1 < x0 || y1 < y0 {
        CG_RECT_NULL
    } else {
        CGRect::new(x0, y0, x1 - x0, y1 - y0)
    }
}

pub extern "C" fn cg_rect_union(r1: CGRect, r2: CGRect) -> CGRect {
    if cg_rect_is_null(r1) {
        return cg_rect_standardize(r2);
    }
    if cg_rect_is_null(r2) {
        return cg_rect_standardize(r1);
    }
    let s1 = cg_rect_standardize(r1);
    let s2 = cg_rect_standardize(r2);
    let x0 = s1.origin.x.min(s2.origin.x);
    let y0 = s1.origin.y.min(s2.origin.y);
    let x1 = (s1.origin.x + s1.size.width).max(s2.origin.x + s2.size.width);
    let y1 = (s1.origin.y + s1.size.height).max(s2.origin.y + s2.size.height);
    CGRect::new(x0, y0, x1 - x0, y1 - y0)
}

pub extern "C" fn cg_rect_contains_point(rect: CGRect, point: CGPoint) -> bool {
    if cg_rect_is_empty(rect) {
        return false;
    }
    let s = cg_rect_standardize(rect);
    point.x >= s.origin.x
        && point.x < s.origin.x + s.size.width
        && point.y >= s.origin.y
        && point.y < s.origin.y + s.size.height
}

pub extern "C" fn cg_rect_contains_rect(r1: CGRect, r2: CGRect) -> bool {
    if cg_rect_is_null(r1) || cg_rect_is_null(r2) {
        return false;
    }
    let s1 = cg_rect_standardize(r1);
    let s2 = cg_rect_standardize(r2);
    s2.origin.x >= s1.origin.x
        && s2.origin.y >= s1.origin.y
        && (s2.origin.x + s2.size.width) <= (s1.origin.x + s1.size.width)
        && (s2.origin.y + s2.size.height) <= (s1.origin.y + s1.size.height)
}

pub extern "C" fn cg_rect_offset(rect: CGRect, dx: f64, dy: f64) -> CGRect {
    if cg_rect_is_null(rect) {
        return rect;
    }
    CGRect::new(rect.origin.x + dx, rect.origin.y + dy, rect.size.width, rect.size.height)
}

pub extern "C" fn cg_rect_inset(rect: CGRect, dx: f64, dy: f64) -> CGRect {
    if cg_rect_is_null(rect) {
        return rect;
    }
    let s = cg_rect_standardize(rect);
    let w = s.size.width - 2.0 * dx;
    let h = s.size.height - 2.0 * dy;
    if w < 0.0 || h < 0.0 {
        CG_RECT_NULL
    } else {
        CGRect::new(s.origin.x + dx, s.origin.y + dy, w, h)
    }
}

pub extern "C" fn cg_rect_integral(rect: CGRect) -> CGRect {
    if cg_rect_is_null(rect) {
        return rect;
    }
    let s = cg_rect_standardize(rect);
    let x0 = s.origin.x.floor();
    let y0 = s.origin.y.floor();
    let x1 = (s.origin.x + s.size.width).ceil();
    let y1 = (s.origin.y + s.size.height).ceil();
    CGRect::new(x0, y0, x1 - x0, y1 - y0)
}

// --- CGAffineTransform Extended ---

pub extern "C" fn cg_affine_transform_make(
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    tx: f64,
    ty: f64,
) -> CGAffineTransform {
    CGAffineTransform { a, b, c, d, tx, ty }
}

pub extern "C" fn cg_affine_transform_translate(
    t: CGAffineTransform,
    tx: f64,
    ty: f64,
) -> CGAffineTransform {
    CGAffineTransform::translation(tx, ty).concat(t)
}

pub extern "C" fn cg_affine_transform_scale(
    t: CGAffineTransform,
    sx: f64,
    sy: f64,
) -> CGAffineTransform {
    CGAffineTransform::scale(sx, sy).concat(t)
}

pub extern "C" fn cg_affine_transform_rotate(
    t: CGAffineTransform,
    angle: f64,
) -> CGAffineTransform {
    CGAffineTransform::rotation(angle).concat(t)
}

pub extern "C" fn cg_affine_transform_equal_to_transform(
    t1: CGAffineTransform,
    t2: CGAffineTransform,
) -> bool {
    t1 == t2
}

pub extern "C" fn cg_point_apply_affine_transform(
    point: CGPoint,
    t: CGAffineTransform,
) -> CGPoint {
    t.apply_point(point)
}

pub extern "C" fn cg_size_apply_affine_transform(size: CGSize, t: CGAffineTransform) -> CGSize {
    CGSize {
        width: t.a * size.width + t.c * size.height,
        height: t.b * size.width + t.d * size.height,
    }
}

pub extern "C" fn cg_rect_apply_affine_transform(rect: CGRect, t: CGAffineTransform) -> CGRect {
    if cg_rect_is_null(rect) {
        return rect;
    }
    let s = cg_rect_standardize(rect);
    let corners = [
        t.apply_point(CGPoint { x: s.origin.x, y: s.origin.y }),
        t.apply_point(CGPoint { x: s.origin.x + s.size.width, y: s.origin.y }),
        t.apply_point(CGPoint { x: s.origin.x, y: s.origin.y + s.size.height }),
        t.apply_point(CGPoint { x: s.origin.x + s.size.width, y: s.origin.y + s.size.height }),
    ];
    let min_x = corners.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
    let min_y = corners.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
    let max_x = corners.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
    let max_y = corners.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
    CGRect::new(min_x, min_y, max_x - min_x, max_y - min_y)
}

// --- CGColor & CGColorSpace ---

static DEFAULT_SRGB_SPACE: OnceLock<Box<CGColorSpace>> = OnceLock::new();

pub(crate) fn default_srgb_space_ptr() -> *const c_void {
    let s = DEFAULT_SRGB_SPACE.get_or_init(|| {
        Box::new(CGColorSpace { name: "kCGColorSpaceSRGB".into(), components: 3 })
    });
    (s.as_ref() as *const CGColorSpace) as *const c_void
}

pub extern "C" fn cg_color_create(space: *const c_void, components: *const f64) -> *mut c_void {
    if components.is_null() {
        return Box::into_raw(Box::new(CGColor { r: 0.0, g: 0.0, b: 0.0, a: 1.0 })) as *mut c_void;
    }
    let n_comp = if (space as usize) > 0x1000 {
        unsafe { (*(space as *const CGColorSpace)).components }
    } else {
        3
    };
    let color = unsafe {
        match n_comp {
            1 => {
                let g = *components as f32;
                let a = *components.add(1) as f32;
                CGColor { r: g, g, b: g, a }
            }
            4 => {
                let c = *components as f32;
                let m = *components.add(1) as f32;
                let y = *components.add(2) as f32;
                let k = *components.add(3) as f32;
                let a = *components.add(4) as f32;
                CGColor {
                    r: (1.0 - c) * (1.0 - k),
                    g: (1.0 - m) * (1.0 - k),
                    b: (1.0 - y) * (1.0 - k),
                    a,
                }
            }
            _ => CGColor {
                r: *components as f32,
                g: *components.add(1) as f32,
                b: *components.add(2) as f32,
                a: *components.add(3) as f32,
            },
        }
    };
    Box::into_raw(Box::new(color)) as *mut c_void
}

pub extern "C" fn cg_color_create_copy(color: *const c_void) -> *mut c_void {
    if (color as usize) <= 0x1000 {
        return std::ptr::null_mut();
    }
    let c = unsafe { *(color as *const CGColor) };
    Box::into_raw(Box::new(c)) as *mut c_void
}

pub extern "C" fn cg_color_create_copy_with_alpha(color: *const c_void, alpha: f64) -> *mut c_void {
    if (color as usize) <= 0x1000 {
        return std::ptr::null_mut();
    }
    let mut c = unsafe { *(color as *const CGColor) };
    c.a = alpha as f32;
    Box::into_raw(Box::new(c)) as *mut c_void
}

pub extern "C" fn cg_color_get_color_space(color: *const c_void) -> *const c_void {
    if color.is_null() {
        std::ptr::null()
    } else {
        default_srgb_space_ptr()
    }
}

pub extern "C" fn cg_color_equal_to_color(c1: *const c_void, c2: *const c_void) -> bool {
    if c1 == c2 {
        return true;
    }
    if (c1 as usize) <= 0x1000 || (c2 as usize) <= 0x1000 {
        return false;
    }
    let a = unsafe { &*(c1 as *const CGColor) };
    let b = unsafe { &*(c2 as *const CGColor) };
    (a.r - b.r).abs() <= 1e-6
        && (a.g - b.g).abs() <= 1e-6
        && (a.b - b.b).abs() <= 1e-6
        && (a.a - b.a).abs() <= 1e-6
}

pub extern "C" fn cg_color_space_copy_name(space: *const c_void) -> *mut c_void {
    if (space as usize) <= 0x1000 {
        return std::ptr::null_mut();
    }
    let name = unsafe { &(*(space as *const CGColorSpace)).name };
    let cstr = CString::new(name.as_str()).unwrap_or_else(|_| CString::new("kCGColorSpaceSRGB").unwrap());
    cf_string_create_with_cstr(std::ptr::null(), cstr.as_ptr(), 0x0800_0100)
}

// --- CGContext Extended State, Clipping, Paths & Gradients ---

pub extern "C" fn cg_context_set_fill_color_with_color(ctx: *mut c_void, color: *const c_void) {
    if !ctx.is_null() && (color as usize) > 0x1000 {
        let c = unsafe { &*(color as *const CGColor) };
        unsafe { (*(ctx as *mut CGContext)).set_rgb_fill_color(c.r, c.g, c.b, c.a); }
    }
}

pub extern "C" fn cg_context_set_stroke_color_with_color(ctx: *mut c_void, color: *const c_void) {
    if !ctx.is_null() && (color as usize) > 0x1000 {
        let c = unsafe { &*(color as *const CGColor) };
        unsafe { (*(ctx as *mut CGContext)).set_rgb_stroke_color(c.r, c.g, c.b, c.a); }
    }
}

pub extern "C" fn cg_context_set_blend_mode(ctx: *mut c_void, mode: i32) {
    if !ctx.is_null() {
        unsafe { (*(ctx as *mut CGContext)).gstate.blend_mode = mode; }
    }
}

pub extern "C" fn cg_context_set_interpolation_quality(ctx: *mut c_void, quality: i32) {
    if !ctx.is_null() {
        unsafe { (*(ctx as *mut CGContext)).gstate.interpolation_quality = quality; }
    }
}

pub extern "C" fn cg_context_set_allows_antialiasing(ctx: *mut c_void, allows: bool) {
    if !ctx.is_null() {
        unsafe { (*(ctx as *mut CGContext)).gstate.allows_antialiasing = allows; }
    }
}

pub extern "C" fn cg_context_set_should_antialias(ctx: *mut c_void, should: bool) {
    if !ctx.is_null() {
        unsafe { (*(ctx as *mut CGContext)).gstate.should_antialias = should; }
    }
}

pub extern "C" fn cg_context_set_allows_font_smoothing(ctx: *mut c_void, allows: bool) {
    if !ctx.is_null() {
        unsafe { (*(ctx as *mut CGContext)).gstate.allows_font_smoothing = allows; }
    }
}

pub extern "C" fn cg_context_set_should_smooth_fonts(ctx: *mut c_void, should: bool) {
    if !ctx.is_null() {
        unsafe { (*(ctx as *mut CGContext)).gstate.should_smooth_fonts = should; }
    }
}

pub extern "C" fn cg_context_set_allows_font_subpixel_positioning(ctx: *mut c_void, allows: bool) {
    if !ctx.is_null() {
        unsafe { (*(ctx as *mut CGContext)).gstate.allows_font_subpixel_positioning = allows; }
    }
}

pub extern "C" fn cg_context_set_allows_font_subpixel_quantization(ctx: *mut c_void, allows: bool) {
    if !ctx.is_null() {
        unsafe { (*(ctx as *mut CGContext)).gstate.allows_font_subpixel_quantization = allows; }
    }
}

pub static CG_POINT_ZERO: CGPoint = CGPoint { x: 0.0, y: 0.0 };
pub static CG_SIZE_ZERO: CGSize = CGSize { width: 0.0, height: 0.0 };
pub static CG_RECT_ZERO: CGRect = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 0.0, height: 0.0 } };
pub static CG_RECT_INFINITE: CGRect = CGRect {
    origin: CGPoint { x: -f64::MAX / 4.0, y: -f64::MAX / 4.0 },
    size: CGSize { width: f64::MAX / 2.0, height: f64::MAX / 2.0 },
};

pub extern "C" fn cg_rect_intersects_rect(r1: CGRect, r2: CGRect) -> bool {
    !cg_rect_is_null(cg_rect_intersection(r1, r2))
}

pub extern "C" fn cg_context_set_text_matrix(_ctx: *mut c_void, _t: CGAffineTransform) {}

pub extern "C" fn cg_context_set_should_subpixel_position_fonts(ctx: *mut c_void, should: bool) {
    cg_context_set_allows_font_subpixel_positioning(ctx, should);
}

pub extern "C" fn cg_context_set_should_subpixel_quantize_fonts(ctx: *mut c_void, should: bool) {
    cg_context_set_allows_font_subpixel_quantization(ctx, should);
}

pub extern "C" fn cg_context_get_clip_bounding_box(ctx: *const c_void) -> CGRect {
    if ctx.is_null() {
        CG_RECT_NULL
    } else {
        unsafe { (*(ctx as *const CGContext)).clip_bounding_box() }
    }
}

pub extern "C" fn cg_context_copy_path(ctx: *const c_void) -> *mut c_void {
    if ctx.is_null() {
        return std::ptr::null_mut();
    }
    let path = unsafe { (*(ctx as *const CGContext)).copy_path() };
    Box::into_raw(Box::new(path)) as *mut c_void
}

pub extern "C" fn cg_context_replace_path_with_stroked_path(ctx: *mut c_void) {
    if !ctx.is_null() {
        unsafe { (*(ctx as *mut CGContext)).replace_path_with_stroked_path(); }
    }
}

pub extern "C" fn cg_context_clip_to_mask(ctx: *mut c_void, rect: CGRect, _mask: *const c_void) {
    if !ctx.is_null() {
        unsafe { (*(ctx as *mut CGContext)).clip_to_mask(rect); }
    }
}

pub extern "C" fn cg_context_draw_linear_gradient(
    ctx: *mut c_void,
    _gradient: *const c_void,
    start_point: CGPoint,
    end_point: CGPoint,
    options: u32,
) {
    if ctx.is_null() {
        return;
    }
    let c = unsafe { &mut *(ctx as *mut CGContext) };
    let c0 = c.gstate.fill_color;
    let c1 = c.gstate.stroke_color;
    c.draw_linear_gradient(start_point, end_point, c0, c1, options);
}

pub extern "C" fn cg_context_draw_radial_gradient(
    ctx: *mut c_void,
    _gradient: *const c_void,
    start_center: CGPoint,
    start_radius: f64,
    end_center: CGPoint,
    end_radius: f64,
    options: u32,
) {
    if ctx.is_null() {
        return;
    }
    let c = unsafe { &mut *(ctx as *mut CGContext) };
    let c0 = c.gstate.fill_color;
    let c1 = c.gstate.stroke_color;
    c.draw_radial_gradient(start_center, start_radius, end_center, end_radius, c0, c1, options);
}

// --- CGImage & ImageIO (CGImageSource) ---

pub extern "C" fn cg_image_get_color_space(img: *const c_void) -> *const c_void {
    if img.is_null() { std::ptr::null() } else { default_srgb_space_ptr() }
}

pub extern "C" fn cg_image_get_bytes_per_row(img: *const c_void) -> usize {
    if img.is_null() { 0 } else { unsafe { (*(img as *const CGImage)).width as usize * 4 } }
}

pub extern "C" fn cg_image_get_bits_per_component(img: *const c_void) -> usize {
    if img.is_null() { 0 } else { 8 }
}

pub extern "C" fn cg_image_get_bits_per_pixel(img: *const c_void) -> usize {
    if img.is_null() { 0 } else { 32 }
}

pub extern "C" fn cg_image_get_bitmap_info(img: *const c_void) -> u32 {
    if img.is_null() { 0 } else { 1 /* kCGImageAlphaPremultipliedLast */ }
}

pub extern "C" fn cg_image_get_alpha_info(img: *const c_void) -> u32 {
    if img.is_null() { 0 } else { 1 /* kCGImageAlphaPremultipliedLast */ }
}

pub extern "C" fn cg_image_create_with_image_in_rect(
    img: *const c_void,
    rect: CGRect,
) -> *mut c_void {
    if img.is_null() || cg_rect_is_empty(rect) {
        return std::ptr::null_mut();
    }
    let src = unsafe { &*(img as *const CGImage) };
    let s = cg_rect_standardize(rect);
    let x0 = (s.origin.x.floor() as i64).clamp(0, src.width as i64) as usize;
    let y0 = (s.origin.y.floor() as i64).clamp(0, src.height as i64) as usize;
    let x1 = ((s.origin.x + s.size.width).ceil() as i64).clamp(0, src.width as i64) as usize;
    let y1 = ((s.origin.y + s.size.height).ceil() as i64).clamp(0, src.height as i64) as usize;
    if x1 <= x0 || y1 <= y0 {
        return std::ptr::null_mut();
    }
    let w = x1 - x0;
    let h = y1 - y0;
    let mut rgba = Vec::with_capacity(w * h * 4);
    for row in y0..y1 {
        let start = (row * src.width as usize + x0) * 4;
        let end = start + w * 4;
        if end <= src.rgba.len() {
            rgba.extend_from_slice(&src.rgba[start..end]);
        } else {
            rgba.extend(std::iter::repeat_n(0u8, w * 4));
        }
    }
    Box::into_raw(Box::new(CGImage { width: w as u32, height: h as u32, rgba })) as *mut c_void
}

#[derive(Debug, Clone)]
pub struct CGImageSource {
    pub width: u32,
    pub height: u32,
    pub count: usize,
    pub raw_bytes: Vec<u8>,
}

pub(crate) fn probe_image_dimensions(bytes: &[u8]) -> (u32, u32) {
    // PNG: 8-byte signature + IHDR length(4) + "IHDR"(4) + width(4 BE) + height(4 BE)
    if bytes.len() >= 24 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        if w > 0 && h > 0 {
            return (w, h);
        }
    }
    // GIF: "GIF87a" / "GIF89a" + width(2 LE) + height(2 LE)
    if bytes.len() >= 10 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
        let w = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
        let h = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
        if w > 0 && h > 0 {
            return (w, h);
        }
    }
    // BMP: "BM" + DIB header width(4 LE @ 18) + height(4 LE @ 22)
    if bytes.len() >= 26 && &bytes[0..2] == b"BM" {
        let w = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]).unsigned_abs();
        let h = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]).unsigned_abs();
        if w > 0 && h > 0 {
            return (w, h);
        }
    }
    // JPEG: scan SOF0..SOF3 markers (0xFF 0xC0..0xC3)
    if bytes.len() >= 4 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
        let mut i = 2usize;
        while i + 9 < bytes.len() {
            if bytes[i] != 0xFF {
                i += 1;
                continue;
            }
            let marker = bytes[i + 1];
            if matches!(marker, 0xC0..=0xC3) {
                let h = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
                let w = u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]) as u32;
                if w > 0 && h > 0 {
                    return (w, h);
                }
                break;
            }
            if marker == 0xD9 || marker == 0xDA {
                break;
            }
            let seg_len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
            if seg_len < 2 {
                break;
            }
            i += 2 + seg_len;
        }
    }
    (1, 1)
}

fn read_cf_or_ns_data(data: *const c_void) -> Vec<u8> {
    if (data as usize) <= 0x1000 {
        return Vec::new();
    }
    if is_objc_instance(data) {
        let len = objc_msgSend(data as *mut c_void, intern_sel("length"), 0, 0, 0, 0) as usize;
        let ptr = objc_msgSend(data as *mut c_void, intern_sel("bytes"), 0, 0, 0, 0) as *const u8;
        if !ptr.is_null() && len > 0 && len <= 64 * 1024 * 1024 {
            return unsafe { std::slice::from_raw_parts(ptr, len).to_vec() };
        }
        return Vec::new();
    }
    let len = cf_data_get_length(data);
    let ptr = cf_data_get_byte_ptr(data);
    if !ptr.is_null() && len > 0 && (len as usize) <= 64 * 1024 * 1024 {
        unsafe { std::slice::from_raw_parts(ptr, len as usize).to_vec() }
    } else {
        Vec::new()
    }
}

fn read_cf_or_ns_url_path(url: *const c_void) -> Option<String> {
    if (url as usize) <= 0x1000 {
        return None;
    }
    if is_objc_instance(url) {
        let fs_rep = objc_msgSend(url as *mut c_void, intern_sel("fileSystemRepresentation"), 0, 0, 0, 0) as *const c_char;
        if !fs_rep.is_null() {
            return Some(unsafe { CStr::from_ptr(fs_rep).to_string_lossy().into_owned() });
        }
        let path_obj = objc_msgSend(url as *mut c_void, intern_sel("path"), 0, 0, 0, 0);
        if !path_obj.is_null() {
            let utf8 = objc_msgSend(path_obj, intern_sel("UTF8String"), 0, 0, 0, 0) as *const c_char;
            if !utf8.is_null() {
                return Some(unsafe { CStr::from_ptr(utf8).to_string_lossy().into_owned() });
            }
        }
        return None;
    }
    let mut buf = [0u8; 4096];
    if cf_url_get_fs_rep(url, true, buf.as_mut_ptr(), buf.len() as isize) {
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        return Some(String::from_utf8_lossy(&buf[..end]).into_owned());
    }
    None
}

fn build_image_source(raw_bytes: Vec<u8>) -> *mut c_void {
    let (width, height, count) = if raw_bytes.is_empty() {
        (0, 0, 0)
    } else {
        let (w, h) = probe_image_dimensions(&raw_bytes);
        (w, h, 1)
    };
    Box::into_raw(Box::new(CGImageSource { width, height, count, raw_bytes })) as *mut c_void
}

pub extern "C" fn cg_image_source_create_with_data(
    data: *const c_void,
    _options: *const c_void,
) -> *mut c_void {
    if data.is_null() {
        return std::ptr::null_mut();
    }
    build_image_source(read_cf_or_ns_data(data))
}

pub extern "C" fn cg_image_source_create_with_url(
    url: *const c_void,
    _options: *const c_void,
) -> *mut c_void {
    let Some(path) = read_cf_or_ns_url_path(url) else {
        return std::ptr::null_mut();
    };
    let Ok(bytes) = std::fs::read(&path) else {
        return std::ptr::null_mut();
    };
    build_image_source(bytes)
}

pub extern "C" fn cg_image_source_get_count(isrc: *const c_void) -> usize {
    if isrc.is_null() { 0 } else { unsafe { (*(isrc as *const CGImageSource)).count } }
}

pub extern "C" fn cg_image_source_create_image_at_index(
    isrc: *const c_void,
    index: usize,
    _options: *const c_void,
) -> *mut c_void {
    if isrc.is_null() {
        return std::ptr::null_mut();
    }
    let src = unsafe { &*(isrc as *const CGImageSource) };
    if index >= src.count || src.width == 0 || src.height == 0 {
        return std::ptr::null_mut();
    }
    let w = src.width.min(8192);
    let h = src.height.min(8192);
    let mut rgba = vec![255u8; (w as usize) * (h as usize) * 4];
    // If uncompressed 24/32-bit BMP, decode pixels directly.
    if src.raw_bytes.len() >= 54 && &src.raw_bytes[0..2] == b"BM" {
        let data_off = u32::from_le_bytes([
            src.raw_bytes[10], src.raw_bytes[11], src.raw_bytes[12], src.raw_bytes[13],
        ]) as usize;
        let bpp = u16::from_le_bytes([src.raw_bytes[28], src.raw_bytes[29]]);
        if (bpp == 24 || bpp == 32) && data_off < src.raw_bytes.len() {
            let bytes_px = (bpp / 8) as usize;
            let row_stride = ((w as usize) * bytes_px + 3) & !3;
            for y in 0..h as usize {
                let src_row = (h as usize - 1) - y;
                let row_off = data_off + src_row * row_stride;
                for x in 0..w as usize {
                    let p = row_off + x * bytes_px;
                    if p + bytes_px <= src.raw_bytes.len() {
                        let dst = (y * w as usize + x) * 4;
                        rgba[dst] = src.raw_bytes[p + 2];
                        rgba[dst + 1] = src.raw_bytes[p + 1];
                        rgba[dst + 2] = src.raw_bytes[p];
                        rgba[dst + 3] = if bytes_px == 4 { src.raw_bytes[p + 3] } else { 255 };
                    }
                }
            }
        }
    }
    Box::into_raw(Box::new(CGImage { width: w, height: h, rgba })) as *mut c_void
}

pub extern "C" fn cg_image_source_copy_properties_at_index(
    isrc: *const c_void,
    index: usize,
    _options: *const c_void,
) -> *mut c_void {
    if isrc.is_null() {
        return std::ptr::null_mut();
    }
    let src = unsafe { &*(isrc as *const CGImageSource) };
    if index >= src.count {
        return std::ptr::null_mut();
    }
    let dict = cf_dict_create_mutable(
        std::ptr::null(),
        0,
        &K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void,
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as *const c_void,
    );
    let k_w = cf_string_create_with_cstr(std::ptr::null(), b"PixelWidth\0".as_ptr() as *const c_char, 0x0800_0100);
    let k_h = cf_string_create_with_cstr(std::ptr::null(), b"PixelHeight\0".as_ptr() as *const c_char, 0x0800_0100);
    let w_val = src.width as i64;
    let h_val = src.height as i64;
    // kCFNumberSInt64Type = 4
    let v_w = cf_number_create(std::ptr::null(), 4, &w_val as *const i64 as *const c_void);
    let v_h = cf_number_create(std::ptr::null(), 4, &h_val as *const i64 as *const c_void);
    cf_dict_set_value(dict, k_w, v_w);
    cf_dict_set_value(dict, k_h, v_h);
    dict
}

// --- Screen Capture, CGEvent, CGRegion, CGS ---

pub extern "C" fn cg_preflight_screen_capture_access() -> bool {
    true
}

pub extern "C" fn cg_request_screen_capture_access() -> bool {
    true
}

#[derive(Debug, Clone)]
pub struct CGEvent {
    pub event_type: u32,
    pub flags: u64,
    pub timestamp: u64,
    pub location: CGPoint,
    pub int_fields: HashMap<u32, i64>,
}

pub struct CGEventTap {
    pub enabled: AtomicBool,
    pub tap: u32,
    pub place: u32,
    pub options: u32,
    pub events_of_interest: u64,
    pub callback: usize,
    pub user_info: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct CGRegion {
    pub rect: CGRect,
}

pub extern "C" fn cg_event_create(_source: *const c_void) -> *mut c_void {
    let ev = CGEvent {
        event_type: 0,
        flags: 0,
        timestamp: 0,
        location: current_cursor_position(),
        int_fields: HashMap::new(),
    };
    Box::into_raw(Box::new(ev)) as *mut c_void
}

pub extern "C" fn cg_event_get_flags(event: *const c_void) -> u64 {
    if event.is_null() { 0 } else { unsafe { (*(event as *const CGEvent)).flags } }
}

pub extern "C" fn cg_event_get_integer_value_field(event: *const c_void, field: u32) -> i64 {
    if event.is_null() {
        0
    } else {
        unsafe { *(*(event as *const CGEvent)).int_fields.get(&field).unwrap_or(&0) }
    }
}

pub extern "C" fn cg_event_get_location(event: *const c_void) -> CGPoint {
    if event.is_null() {
        CGPoint::default()
    } else {
        unsafe { (*(event as *const CGEvent)).location }
    }
}

pub extern "C" fn cg_event_tap_create(
    tap: u32,
    place: u32,
    options: u32,
    events_of_interest: u64,
    callback: *const c_void,
    user_info: *mut c_void,
) -> *mut c_void {
    let handle = CGEventTap {
        enabled: AtomicBool::new(true),
        tap,
        place,
        options,
        events_of_interest,
        callback: callback as usize,
        user_info: user_info as usize,
    };
    Box::into_raw(Box::new(handle)) as *mut c_void
}

pub extern "C" fn cg_event_tap_enable(tap: *mut c_void, enable: bool) {
    if !tap.is_null() {
        unsafe { (*(tap as *const CGEventTap)).enabled.store(enable, Ordering::Release); }
    }
}

pub extern "C" fn cg_event_post(_tap: u32, event: *mut c_void) {
    if !event.is_null() {
        let loc = unsafe { (*(event as *const CGEvent)).location };
        if loc.x.is_finite() && loc.y.is_finite() {
            let _ = crate::cg_path::cg_display_move_cursor_to_point(1, loc);
        }
    }
}

pub extern "C" fn cg_region_create_with_rect(rect: CGRect) -> *mut c_void {
    Box::into_raw(Box::new(CGRegion { rect })) as *mut c_void
}

pub extern "C" fn cgs_set_window_capture_exclude_shape(
    _cid: i32,
    _wid: u32,
    _region: *const c_void,
) -> i32 {
    0
}

// --- CoreImage Objective-C Classes (`CIImage` & `CIContext`) ---

#[derive(Debug, Clone)]
pub struct CIImageState {
    pub extent: CGRect,
    pub cg_image: usize,
}

impl Default for CIImageState {
    fn default() -> Self {
        Self { extent: CGRect::default(), cg_image: 0 }
    }
}

#[derive(Debug, Clone, Default)]
pub struct CIContextState {
    pub metal_device: usize,
    pub cg_context: usize,
}

#[derive(Default)]
struct CIStore {
    images: HashMap<usize, CIImageState>,
    contexts: HashMap<usize, CIContextState>,
}

static CI_STORE: OnceLock<Mutex<CIStore>> = OnceLock::new();
static CI_CLASSES: OnceLock<(usize, usize)> = OnceLock::new();

fn ci_store() -> &'static Mutex<CIStore> {
    CI_STORE.get_or_init(|| Mutex::new(CIStore::default()))
}

pub fn ci_image_state_snapshot(obj: *const c_void) -> Option<CIImageState> {
    ci_store().lock().unwrap().images.get(&(obj as usize)).cloned()
}

fn ci_read_rect(a0: usize, a1: usize, a2: usize, a3: usize) -> CGRect {
    let r = obuntu_abi_objc::dispatch::msg_rect_arg();
    if r.iter().any(|&v| v != 0.0 && v.is_finite()) {
        return CGRect::new(r[0], r[1], r[2], r[3]);
    }
    let fp = obuntu_abi_objc::dispatch::msg_fp_args();
    if fp.iter().any(|&v| v != 0.0 && v.is_finite()) {
        return CGRect::new(fp[0], fp[1], fp[2], fp[3]);
    }
    CGRect::new(
        f64::from_bits(a0 as u64),
        f64::from_bits(a1 as u64),
        f64::from_bits(a2 as u64),
        f64::from_bits(a3 as u64),
    )
}

fn ci_state_from_cgimage(cg_img: usize) -> CIImageState {
    if cg_img > 0x1000 {
        let img = unsafe { &*(cg_img as *const CGImage) };
        CIImageState {
            extent: CGRect::new(0.0, 0.0, img.width as f64, img.height as f64),
            cg_image: cg_img,
        }
    } else {
        CIImageState::default()
    }
}

extern "C" fn ci_image_with_cgimage(
    cls: *mut c_void,
    _: *const c_char,
    cg_img: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    if !inst.is_null() {
        ci_store().lock().unwrap().images.insert(inst as usize, ci_state_from_cgimage(cg_img));
    }
    inst
}

extern "C" fn ci_image_init_with_cgimage(
    obj: *mut c_void,
    _: *const c_char,
    cg_img: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    if !obj.is_null() {
        ci_store().lock().unwrap().images.insert(obj as usize, ci_state_from_cgimage(cg_img));
    }
    obj
}

extern "C" fn ci_image_with_data(
    cls: *mut c_void,
    _: *const c_char,
    data: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    if !inst.is_null() {
        let bytes = read_cf_or_ns_data(data as *const c_void);
        let (w, h) = if bytes.is_empty() { (0, 0) } else { probe_image_dimensions(&bytes) };
        let cg_img = if w > 0 && h > 0 {
            let rgba = vec![255u8; (w as usize) * (h as usize) * 4];
            Box::into_raw(Box::new(CGImage { width: w, height: h, rgba })) as usize
        } else {
            0
        };
        ci_store().lock().unwrap().images.insert(
            inst as usize,
            CIImageState { extent: CGRect::new(0.0, 0.0, w as f64, h as f64), cg_image: cg_img },
        );
    }
    inst
}

extern "C" fn ci_image_init_with_data(
    obj: *mut c_void,
    _: *const c_char,
    data: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    if !obj.is_null() {
        let bytes = read_cf_or_ns_data(data as *const c_void);
        let (w, h) = if bytes.is_empty() { (0, 0) } else { probe_image_dimensions(&bytes) };
        ci_store().lock().unwrap().images.insert(
            obj as usize,
            CIImageState { extent: CGRect::new(0.0, 0.0, w as f64, h as f64), cg_image: 0 },
        );
    }
    obj
}

extern "C" fn ci_image_with_url(
    cls: *mut c_void,
    _: *const c_char,
    url: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    if !inst.is_null() {
        let (w, h) = read_cf_or_ns_url_path(url as *const c_void)
            .and_then(|p| std::fs::read(p).ok())
            .map(|b| probe_image_dimensions(&b))
            .unwrap_or((0, 0));
        ci_store().lock().unwrap().images.insert(
            inst as usize,
            CIImageState { extent: CGRect::new(0.0, 0.0, w as f64, h as f64), cg_image: 0 },
        );
    }
    inst
}

extern "C" fn ci_image_empty(
    cls: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    if !inst.is_null() {
        ci_store().lock().unwrap().images.insert(inst as usize, CIImageState::default());
    }
    inst
}

extern "C" fn ci_image_cgimage(
    obj: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    ci_store()
        .lock()
        .unwrap()
        .images
        .get(&(obj as usize))
        .map(|s| s.cg_image)
        .unwrap_or(0) as *mut c_void
}

extern "C" fn ci_image_by_cropping(
    obj: *mut c_void,
    _: *const c_char,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
) -> *mut c_void {
    let rect = ci_read_rect(a0, a1, a2, a3);
    let cls = objc_getClass(b"CIImage\0".as_ptr() as *const c_char);
    let inst = class_createInstance(cls, 0);
    if !inst.is_null() {
        let mut st = ci_store().lock().unwrap();
        let src_cg = st.images.get(&(obj as usize)).map(|s| s.cg_image).unwrap_or(0);
        let cropped_cg = if src_cg > 0x1000 {
            cg_image_create_with_image_in_rect(src_cg as *const c_void, rect) as usize
        } else {
            0
        };
        st.images.insert(inst as usize, CIImageState { extent: rect, cg_image: cropped_cg });
    }
    inst
}

extern "C" fn ci_image_self_ret(
    obj: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    obj
}

extern "C" fn ci_image_dealloc(
    obj: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    ci_store().lock().unwrap().images.remove(&(obj as usize));
    std::ptr::null_mut()
}

extern "C" fn ci_context_create(
    cls: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    if !inst.is_null() {
        ci_store().lock().unwrap().contexts.insert(inst as usize, CIContextState::default());
    }
    inst
}

extern "C" fn ci_context_with_mtl(
    cls: *mut c_void,
    _: *const c_char,
    dev: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    if !inst.is_null() {
        ci_store()
            .lock()
            .unwrap()
            .contexts
            .insert(inst as usize, CIContextState { metal_device: dev, cg_context: 0 });
    }
    inst
}

extern "C" fn ci_context_with_cg(
    cls: *mut c_void,
    _: *const c_char,
    cg_ctx: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    if !inst.is_null() {
        ci_store()
            .lock()
            .unwrap()
            .contexts
            .insert(inst as usize, CIContextState { metal_device: 0, cg_context: cg_ctx });
    }
    inst
}

extern "C" fn ci_context_init(
    obj: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    if !obj.is_null() {
        ci_store().lock().unwrap().contexts.entry(obj as usize).or_default();
    }
    obj
}

extern "C" fn ci_context_create_cgimage(
    _obj: *mut c_void,
    _: *const c_char,
    ci_img: usize,
    a1: usize,
    a2: usize,
    a3: usize,
) -> *mut c_void {
    let st = ci_store().lock().unwrap().images.get(&ci_img).cloned();
    let r_arg = obuntu_abi_objc::dispatch::msg_rect_arg();
    let rect = if r_arg[2] > 0.0 && r_arg[3] > 0.0 && r_arg.iter().all(|v| v.is_finite()) {
        CGRect::new(r_arg[0], r_arg[1], r_arg[2], r_arg[3])
    } else if let Some(ref s) = st {
        if s.extent.size.width > 0.0 && s.extent.size.height > 0.0 {
            s.extent
        } else {
            CGRect::new(0.0, 0.0, (a1.max(1) as f64).min(4096.0), (a2.max(1) as f64).min(4096.0))
        }
    } else {
        let _ = a3;
        CGRect::new(0.0, 0.0, 1.0, 1.0)
    };
    if let Some(s) = st {
        if s.cg_image > 0x1000 {
            let cropped = cg_image_create_with_image_in_rect(s.cg_image as *const c_void, rect);
            if !cropped.is_null() {
                return cropped;
            }
        }
    }
    let w = (rect.size.width.abs().ceil() as u32).clamp(1, 8192);
    let h = (rect.size.height.abs().ceil() as u32).clamp(1, 8192);
    let rgba = vec![255u8; (w as usize) * (h as usize) * 4];
    Box::into_raw(Box::new(CGImage { width: w, height: h, rgba })) as *mut c_void
}

extern "C" fn ci_context_noop(
    _obj: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    std::ptr::null_mut()
}

extern "C" fn ci_context_dealloc(
    obj: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    ci_store().lock().unwrap().contexts.remove(&(obj as usize));
    std::ptr::null_mut()
}

pub fn init_coreimage_classes() -> (*const ObjcClass, *const ObjcClass) {
    let &(img_addr, ctx_addr) = CI_CLASSES.get_or_init(|| {
        let ns_obj = objc_getClass(b"NSObject\0".as_ptr() as *const c_char);

        let ci_img_name = CString::new("CIImage").unwrap();
        let existing_img = objc_getClass(ci_img_name.as_ptr());
        let ci_img_cls = if !existing_img.is_null() {
            existing_img
        } else {
            let c = objc_allocateClassPair(ns_obj, ci_img_name.as_ptr(), 0);
            for &(sel, imp) in &[
                ("imageWithCGImage:", ci_image_with_cgimage as *const c_void),
                ("imageWithCGImage:options:", ci_image_with_cgimage as *const c_void),
                ("imageWithData:", ci_image_with_data as *const c_void),
                ("imageWithData:options:", ci_image_with_data as *const c_void),
                ("imageWithContentsOfURL:", ci_image_with_url as *const c_void),
                ("imageWithContentsOfURL:options:", ci_image_with_url as *const c_void),
                ("imageWithColor:", ci_image_empty as *const c_void),
                ("emptyImage", ci_image_empty as *const c_void),
            ] {
                class_add_class_method(c, intern_sel(sel), imp);
            }
            for &(sel, imp) in &[
                ("initWithCGImage:", ci_image_init_with_cgimage as *const c_void),
                ("initWithCGImage:options:", ci_image_init_with_cgimage as *const c_void),
                ("initWithData:", ci_image_init_with_data as *const c_void),
                ("initWithData:options:", ci_image_init_with_data as *const c_void),
                ("initWithContentsOfURL:", ci_image_self_ret as *const c_void),
                ("initWithContentsOfURL:options:", ci_image_self_ret as *const c_void),
                ("CGImage", ci_image_cgimage as *const c_void),
                ("imageByCroppingToRect:", ci_image_by_cropping as *const c_void),
                ("imageByApplyingTransform:", ci_image_self_ret as *const c_void),
                ("imageByApplyingFilter:withInputParameters:", ci_image_self_ret as *const c_void),
                ("dealloc", ci_image_dealloc as *const c_void),
            ] {
                class_addMethod(c, intern_sel(sel), imp, std::ptr::null());
            }
            objc_registerClassPair(c);
            c as *const ObjcClass
        };

        let ci_ctx_name = CString::new("CIContext").unwrap();
        let existing_ctx = objc_getClass(ci_ctx_name.as_ptr());
        let ci_ctx_cls = if !existing_ctx.is_null() {
            existing_ctx
        } else {
            let c = objc_allocateClassPair(ns_obj, ci_ctx_name.as_ptr(), 0);
            for &(sel, imp) in &[
                ("context", ci_context_create as *const c_void),
                ("contextWithOptions:", ci_context_create as *const c_void),
                ("contextWithCGContext:options:", ci_context_with_cg as *const c_void),
                ("contextWithMTLDevice:", ci_context_with_mtl as *const c_void),
                ("contextWithMTLDevice:options:", ci_context_with_mtl as *const c_void),
            ] {
                class_add_class_method(c, intern_sel(sel), imp);
            }
            for &(sel, imp) in &[
                ("init", ci_context_init as *const c_void),
                ("initWithOptions:", ci_context_init as *const c_void),
                ("createCGImage:fromRect:", ci_context_create_cgimage as *const c_void),
                ("render:toBitmap:rowBytes:bounds:format:colorSpace:", ci_context_noop as *const c_void),
                ("drawImage:inRect:fromRect:", ci_context_noop as *const c_void),
                ("clearCaches", ci_context_noop as *const c_void),
                ("dealloc", ci_context_dealloc as *const c_void),
            ] {
                class_addMethod(c, intern_sel(sel), imp, std::ptr::null());
            }
            objc_registerClassPair(c);
            c as *const ObjcClass
        };

        (ci_img_cls as usize, ci_ctx_cls as usize)
    });
    (img_addr as *const ObjcClass, ctx_addr as *const ObjcClass)
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let (ci_img_cls, ci_ctx_cls) = init_coreimage_classes();
    let entries: &[(&'static str, usize)] = &[
        // CGRect
        ("_CGRectEqualToRect", cg_rect_equal_to_rect as *const () as usize),
        ("_CGRectGetWidth", cg_rect_get_width as *const () as usize),
        ("_CGRectGetHeight", cg_rect_get_height as *const () as usize),
        ("_CGRectGetMinX", cg_rect_get_min_x as *const () as usize),
        ("_CGRectGetMinY", cg_rect_get_min_y as *const () as usize),
        ("_CGRectGetMaxX", cg_rect_get_max_x as *const () as usize),
        ("_CGRectGetMaxY", cg_rect_get_max_y as *const () as usize),
        ("_CGRectGetMidX", cg_rect_get_mid_x as *const () as usize),
        ("_CGRectGetMidY", cg_rect_get_mid_y as *const () as usize),
        ("_CGRectIsEmpty", cg_rect_is_empty as *const () as usize),
        ("_CGRectIsNull", cg_rect_is_null as *const () as usize),
        ("_CGRectIntersection", cg_rect_intersection as *const () as usize),
        ("_CGRectUnion", cg_rect_union as *const () as usize),
        ("_CGRectContainsPoint", cg_rect_contains_point as *const () as usize),
        ("_CGRectContainsRect", cg_rect_contains_rect as *const () as usize),
        ("_CGRectOffset", cg_rect_offset as *const () as usize),
        ("_CGRectInset", cg_rect_inset as *const () as usize),
        ("_CGRectIntegral", cg_rect_integral as *const () as usize),
        ("_CGRectStandardize", cg_rect_standardize as *const () as usize),
        ("_CGRectIntersectsRect", cg_rect_intersects_rect as *const () as usize),
        ("_CGPointZero", &CG_POINT_ZERO as *const CGPoint as usize),
        ("_CGSizeZero", &CG_SIZE_ZERO as *const CGSize as usize),
        ("_CGRectZero", &CG_RECT_ZERO as *const CGRect as usize),
        ("_CGRectNull", &CG_RECT_NULL as *const CGRect as usize),
        ("_CGRectInfinite", &CG_RECT_INFINITE as *const CGRect as usize),
        ("_CGContextSetTextMatrix", cg_context_set_text_matrix as *const () as usize),
        ("_CGContextSetShouldSubpixelPositionFonts", cg_context_set_should_subpixel_position_fonts as *const () as usize),
        ("_CGContextSetShouldSubpixelQuantizeFonts", cg_context_set_should_subpixel_quantize_fonts as *const () as usize),
        // CGAffineTransform (completing the set with cg_path.rs)
        ("_CGAffineTransformMake", cg_affine_transform_make as *const () as usize),
        ("_CGAffineTransformTranslate", cg_affine_transform_translate as *const () as usize),
        ("_CGAffineTransformScale", cg_affine_transform_scale as *const () as usize),
        ("_CGAffineTransformRotate", cg_affine_transform_rotate as *const () as usize),
        ("_CGAffineTransformEqualToTransform", cg_affine_transform_equal_to_transform as *const () as usize),
        ("_CGPointApplyAffineTransform", cg_point_apply_affine_transform as *const () as usize),
        ("_CGSizeApplyAffineTransform", cg_size_apply_affine_transform as *const () as usize),
        ("_CGRectApplyAffineTransform", cg_rect_apply_affine_transform as *const () as usize),
        // CGColor & CGColorSpace
        ("_CGColorCreate", cg_color_create as *const () as usize),
        ("_CGColorCreateCopy", cg_color_create_copy as *const () as usize),
        ("_CGColorCreateCopyWithAlpha", cg_color_create_copy_with_alpha as *const () as usize),
        ("_CGColorGetColorSpace", cg_color_get_color_space as *const () as usize),
        ("_CGColorEqualToColor", cg_color_equal_to_color as *const () as usize),
        ("_CGColorSpaceCopyName", cg_color_space_copy_name as *const () as usize),
        // CGContext extended
        ("_CGContextSetFillColorWithColor", cg_context_set_fill_color_with_color as *const () as usize),
        ("_CGContextSetStrokeColorWithColor", cg_context_set_stroke_color_with_color as *const () as usize),
        ("_CGContextSetBlendMode", cg_context_set_blend_mode as *const () as usize),
        ("_CGContextSetInterpolationQuality", cg_context_set_interpolation_quality as *const () as usize),
        ("_CGContextSetAllowsAntialiasing", cg_context_set_allows_antialiasing as *const () as usize),
        ("_CGContextSetShouldAntialias", cg_context_set_should_antialias as *const () as usize),
        ("_CGContextSetAllowsFontSmoothing", cg_context_set_allows_font_smoothing as *const () as usize),
        ("_CGContextSetShouldSmoothFonts", cg_context_set_should_smooth_fonts as *const () as usize),
        ("_CGContextSetAllowsFontSubpixelPositioning", cg_context_set_allows_font_subpixel_positioning as *const () as usize),
        ("_CGContextSetAllowsFontSubpixelQuantization", cg_context_set_allows_font_subpixel_quantization as *const () as usize),
        ("_CGContextGetClipBoundingBox", cg_context_get_clip_bounding_box as *const () as usize),
        ("_CGContextCopyPath", cg_context_copy_path as *const () as usize),
        ("_CGContextReplacePathWithStrokedPath", cg_context_replace_path_with_stroked_path as *const () as usize),
        ("_CGContextClipToMask", cg_context_clip_to_mask as *const () as usize),
        ("_CGContextDrawLinearGradient", cg_context_draw_linear_gradient as *const () as usize),
        ("_CGContextDrawRadialGradient", cg_context_draw_radial_gradient as *const () as usize),
        // CGImage & ImageIO
        ("_CGImageGetColorSpace", cg_image_get_color_space as *const () as usize),
        ("_CGImageGetBytesPerRow", cg_image_get_bytes_per_row as *const () as usize),
        ("_CGImageGetBitsPerComponent", cg_image_get_bits_per_component as *const () as usize),
        ("_CGImageGetBitsPerPixel", cg_image_get_bits_per_pixel as *const () as usize),
        ("_CGImageGetBitmapInfo", cg_image_get_bitmap_info as *const () as usize),
        ("_CGImageGetAlphaInfo", cg_image_get_alpha_info as *const () as usize),
        ("_CGImageCreateWithImageInRect", cg_image_create_with_image_in_rect as *const () as usize),
        ("_CGImageSourceCreateWithData", cg_image_source_create_with_data as *const () as usize),
        ("_CGImageSourceCreateWithURL", cg_image_source_create_with_url as *const () as usize),
        ("_CGImageSourceGetCount", cg_image_source_get_count as *const () as usize),
        ("_CGImageSourceCreateImageAtIndex", cg_image_source_create_image_at_index as *const () as usize),
        ("_CGImageSourceCopyPropertiesAtIndex", cg_image_source_copy_properties_at_index as *const () as usize),
        // ScreenCapture / CGEvent / CGRegion / CGS
        ("_CGPreflightScreenCaptureAccess", cg_preflight_screen_capture_access as *const () as usize),
        ("_CGRequestScreenCaptureAccess", cg_request_screen_capture_access as *const () as usize),
        ("_CGEventCreate", cg_event_create as *const () as usize),
        ("_CGEventGetFlags", cg_event_get_flags as *const () as usize),
        ("_CGEventGetIntegerValueField", cg_event_get_integer_value_field as *const () as usize),
        ("_CGEventGetLocation", cg_event_get_location as *const () as usize),
        ("_CGEventTapCreate", cg_event_tap_create as *const () as usize),
        ("_CGEventTapEnable", cg_event_tap_enable as *const () as usize),
        ("_CGEventPost", cg_event_post as *const () as usize),
        ("_CGRegionCreateWithRect", cg_region_create_with_rect as *const () as usize),
        ("_CGSSetWindowCaptureExcludeShape", cgs_set_window_capture_exclude_shape as *const () as usize),
        // CoreImage ObjC classes
        ("_OBJC_CLASS_$_CIImage", ci_img_cls as usize),
        ("_OBJC_METACLASS_$_CIImage", object_getClass(ci_img_cls as *const c_void) as usize),
        ("_OBJC_CLASS_$_CIContext", ci_ctx_cls as usize),
        ("_OBJC_METACLASS_$_CIContext", object_getClass(ci_ctx_cls as *const c_void) as usize),
    ];
    for &(k, v) in entries {
        syms.insert(k, v);
    }
}
