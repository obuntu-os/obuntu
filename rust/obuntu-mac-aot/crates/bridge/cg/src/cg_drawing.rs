//! Extended CoreGraphics drawing, text rasterization, bitmap context accessors, `CGColor` /
//! `CGColorSpace` / `CGGradient`, `CGPath` geometry & boolean ops, `CGImage` / `CGImageDestination`,
//! `CGEvent` full API, `CGDisplayStream` / `CGWindowList` / `CGS*`, `IOSurface` extended accessors,
//! and CoreGraphics / IOSurface `CFStringRef` global constants.

use crate::raster::FillRule;
use crate::types::Shadow;
use std::sync::Arc;
use crate::cg_extra::{
    cg_rect_apply_affine_transform, cg_rect_is_empty, cg_rect_is_null, cg_rect_standardize,
    default_srgb_space_ptr, probe_image_dimensions, CGEvent, CGImageSource, CG_RECT_NULL,
};
use crate::cg_path::{cg_display_move_cursor_to_point, CGPath, CGPathElement};
use crate::context::CGContext;
use crate::ct_font::{cg_data_provider_copy_data, cg_data_provider_create_with_data, cg_font_sfnt};
use crate::types::{CGAffineTransform, CGColor, CGColorSpace, CGImage, CGPoint, CGRect, CGSize};
use obuntu_abi_darwin::cf::{
    cf_array_create_mutable, cf_array_get_count, cf_array_get_value_at_index,
    cf_dict_create_mutable, cf_dict_get_value, cf_dict_set_value, cf_number_create,
    cf_number_get_value, cf_url_get_fs_rep,
};
use obuntu_abi_darwin::cf_extra::{
    K_CF_TYPE_ARRAY_CALLBACKS, K_CF_TYPE_DICT_KEY_CALLBACKS, K_CF_TYPE_DICT_VALUE_CALLBACKS,
};
use obuntu_abi_darwin::sysctl::{
    cf_data_create, cf_data_get_byte_ptr, cf_data_get_length, cf_data_get_mutable_byte_ptr,
    cf_data_increase_length, cf_string_create_with_cstr, cf_string_get_cstr_ptr,
};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

const CF_TYPE_ID_CG_COLOR: usize = 0x1042;
const CG_GRADIENT_MAGIC: u64 = 0x4347_4752_4144_3031;
const CG_DATA_CONSUMER_MAGIC: u64 = 0x4347_4443_4f4e_3031;
const CG_IMAGE_DEST_MAGIC: u64 = 0x4347_4944_5354_3031;
const CG_DISPLAY_STREAM_MAGIC: u64 = 0x4347_4453_5452_3031;

fn make_cf_string(s: &str) -> *mut c_void {
    let cs = CString::new(s).unwrap_or_else(|_| CString::new("").unwrap());
    cf_string_create_with_cstr(std::ptr::null(), cs.as_ptr(), 0x0800_0100)
}

fn read_cf_or_ns_string(ptr: *const c_void) -> Option<String> {
    if (ptr as usize) <= 0x1000 {
        return None;
    }
    if obuntu_abi_objc::runtime::is_objc_instance(ptr) {
        let utf8 = obuntu_abi_objc::runtime::objc_msgSend(
            ptr as *mut c_void,
            obuntu_abi_objc::selector::intern_sel("UTF8String"),
            0, 0, 0, 0,
        ) as *const c_char;
        if !utf8.is_null() {
            return Some(unsafe { CStr::from_ptr(utf8).to_string_lossy().into_owned() });
        }
        return None;
    }
    let cptr = cf_string_get_cstr_ptr(ptr, 0x0800_0100);
    if !cptr.is_null() {
        Some(unsafe { CStr::from_ptr(cptr).to_string_lossy().into_owned() })
    } else {
        None
    }
}

// --- Safe retain-count tracking for CGColor / CGColorSpace / CGImage ---

#[derive(Default)]
struct RefStore {
    counts: HashMap<usize, usize>,
    color_f64: HashMap<usize, Box<[f64; 4]>>,
    static_ptrs: Vec<usize>,
}

static REF_STORE: OnceLock<Mutex<RefStore>> = OnceLock::new();

fn ref_store() -> &'static Mutex<RefStore> {
    REF_STORE.get_or_init(|| Mutex::new(RefStore::default()))
}

fn retain_ptr(ptr: *mut c_void) -> *mut c_void {
    if (ptr as usize) > 0x1000 {
        let mut st = ref_store().lock().unwrap();
        if !st.static_ptrs.contains(&(ptr as usize)) {
            let e = st.counts.entry(ptr as usize).or_insert(1);
            *e = e.saturating_add(1);
        }
    }
    ptr
}

pub(crate) fn should_drop_ptr(ptr: *mut c_void) -> bool {
    if (ptr as usize) <= 0x1000 {
        return false;
    }
    let mut st = ref_store().lock().unwrap();
    if st.static_ptrs.contains(&(ptr as usize)) {
        return false;
    }
    if let Some(c) = st.counts.get_mut(&(ptr as usize)) {
        if *c > 1 {
            *c -= 1;
            return false;
        }
        st.counts.remove(&(ptr as usize));
    }
    st.color_f64.remove(&(ptr as usize));
    true
}

// --- CGContext Text, Glyph Rasterization & Extended Drawing State ---

pub extern "C" fn cg_context_set_text_drawing_mode(ctx: *mut c_void, mode: i32) {
    if !ctx.is_null() {
        unsafe { (*(ctx as *mut CGContext)).gstate.text_drawing_mode = mode; }
    }
}

pub extern "C" fn cg_context_set_should_subpixel_position_fonts(ctx: *mut c_void, should: bool) {
    if !ctx.is_null() {
        unsafe { (*(ctx as *mut CGContext)).gstate.should_subpixel_position_fonts = should; }
    }
}

pub extern "C" fn cg_context_set_should_subpixel_quantize_fonts(ctx: *mut c_void, should: bool) {
    if !ctx.is_null() {
        unsafe { (*(ctx as *mut CGContext)).gstate.should_subpixel_quantize_fonts = should; }
    }
}

pub extern "C" fn cg_context_set_text_matrix(ctx: *mut c_void, t: CGAffineTransform) {
    if !ctx.is_null() {
        let c = unsafe { &mut *(ctx as *mut CGContext) };
        c.gstate.text_matrix = t;
        c.text_x = t.tx;
        c.text_y = t.ty;
    }
}

pub extern "C" fn cg_context_get_text_position(ctx: *const c_void) -> CGPoint {
    if ctx.is_null() {
        CGPoint::default()
    } else {
        let c = unsafe { &*(ctx as *const CGContext) };
        CGPoint { x: c.text_x, y: c.text_y }
    }
}

pub extern "C" fn cg_context_set_font(ctx: *mut c_void, font: *const c_void) {
    if !ctx.is_null() {
        unsafe { (*(ctx as *mut CGContext)).gstate.cg_font = font as usize; }
    }
}

pub extern "C" fn cg_context_set_font_size(ctx: *mut c_void, size: f64) {
    if !ctx.is_null() && size.is_finite() && size > 0.0 {
        unsafe { (*(ctx as *mut CGContext)).gstate.font_size = size; }
    }
}

pub extern "C" fn cg_context_show_glyphs_at_positions(
    ctx: *mut c_void,
    glyphs: *const u16,
    positions: *const CGPoint,
    count: usize,
) {
    if ctx.is_null() || glyphs.is_null() || positions.is_null() || count == 0 {
        return;
    }
    let c = unsafe { &mut *(ctx as *mut CGContext) };
    if c.gstate.text_drawing_mode == 3 {
        // kCGTextInvisible
        return;
    }
    let font_ptr = c.gstate.cg_font as *const c_void;
    let size = if c.gstate.font_size > 0.0 { c.gstate.font_size } else { 12.0 };
    let sfnt = cg_font_sfnt(font_ptr).unwrap_or_else(crate::ct_font::default_sfnt_font);
    let scale = size / (sfnt.units_per_em.max(1) as f64);
    let (glyphs, positions) = unsafe { (std::slice::from_raw_parts(glyphs, count), std::slice::from_raw_parts(positions, count)) };
    crate::glyphs::draw(c, &sfnt, CGAffineTransform::scale(scale, scale), glyphs, positions);
}

pub extern "C" fn cg_context_set_gray_fill_color(ctx: *mut c_void, gray: f64, alpha: f64) {
    if !ctx.is_null() {
        let g = gray as f32;
        unsafe { (*(ctx as *mut CGContext)).set_rgb_fill_color(g, g, g, alpha as f32); }
    }
}

pub extern "C" fn cg_context_set_gray_stroke_color(ctx: *mut c_void, gray: f64, alpha: f64) {
    if !ctx.is_null() {
        let g = gray as f32;
        unsafe { (*(ctx as *mut CGContext)).set_rgb_stroke_color(g, g, g, alpha as f32); }
    }
}

pub extern "C" fn cg_context_set_fill_color(ctx: *mut c_void, components: *const f64) {
    if !ctx.is_null() && !components.is_null() {
        unsafe {
            (*(ctx as *mut CGContext)).set_rgb_fill_color(
                *components as f32,
                *components.add(1) as f32,
                *components.add(2) as f32,
                *components.add(3) as f32,
            );
        }
    }
}

pub extern "C" fn cg_context_set_fill_color_space(_ctx: *mut c_void, _space: *const c_void) {}

pub extern "C" fn cg_context_set_line_cap(ctx: *mut c_void, cap: i32) {
    if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).gstate.line_cap = cap; } }
}

pub extern "C" fn cg_context_set_line_join(ctx: *mut c_void, join: i32) {
    if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).gstate.line_join = join; } }
}

pub extern "C" fn cg_context_set_miter_limit(ctx: *mut c_void, limit: f64) {
    if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).gstate.miter_limit = limit; } }
}

pub extern "C" fn cg_context_set_line_dash(ctx: *mut c_void, phase: f64, lengths: *const f64, count: usize) {
    if ctx.is_null() {
        return;
    }
    let l = if lengths.is_null() || count == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(lengths, count) }.to_vec() };
    // Dashes of no length at all are a solid line.
    let dash = (l.iter().sum::<f64>() > 0.0).then(|| Arc::new((l, phase)));
    unsafe { (*(ctx as *mut CGContext)).gstate.dash = dash };
}

pub extern "C" fn cg_context_set_flatness(ctx: *mut c_void, flatness: f64) {
    if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).gstate.flatness = flatness; } }
}

/// A shadow's offset and blur are not changed by the transform: y counts up, and one unit is
/// one pixel. No colour is no shadow.
pub extern "C" fn cg_context_set_shadow_with_color(ctx: *mut c_void, offset: CGSize, blur: f64, color: *const c_void) {
    if ctx.is_null() {
        return;
    }
    let shadow = ((color as usize) > 0x1000).then(|| {
        let c = unsafe { &*(color as *const CGColor) };
        Shadow { offset: (offset.width, -offset.height), blur, color: [c.r, c.g, c.b, c.a] }
    });
    unsafe { (*(ctx as *mut CGContext)).gstate.shadow = shadow.filter(|s| s.color[3] > 0.0) };
}
/// `CGContextSetShadow`: black, a third opaque.
pub extern "C" fn cg_context_set_shadow(ctx: *mut c_void, offset: CGSize, blur: f64) {
    let black = CGColor { r: 0.0, g: 0.0, b: 0.0, a: 1.0 / 3.0 };
    cg_context_set_shadow_with_color(ctx, offset, blur, &black as *const CGColor as *const c_void);
}

pub extern "C" fn cg_context_begin_transparency_layer(ctx: *mut c_void, _aux_info: *const c_void) {
    if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).begin_layer(); } }
}

pub extern "C" fn cg_context_begin_transparency_layer_with_rect(ctx: *mut c_void, rect: CGRect, _aux_info: *const c_void) {
    if !ctx.is_null() {
        let c = unsafe { &mut *(ctx as *mut CGContext) };
        c.begin_layer();
        c.clip_to_rect(rect);
    }
}

pub extern "C" fn cg_context_end_transparency_layer(ctx: *mut c_void) {
    if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).end_layer(); } }
}

pub extern "C" fn cg_context_begin_page(_ctx: *mut c_void, _media_box: *const CGRect) {}
pub extern "C" fn cg_context_end_page(_ctx: *mut c_void) {}

pub extern "C" fn cg_context_clip(ctx: *mut c_void) {
    if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).clip_current_path(FillRule::NonZero); } }
}

pub extern "C" fn cg_context_reset_clip(ctx: *mut c_void) {
    if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).reset_clip(); } }
}

pub extern "C" fn cg_context_draw_path(ctx: *mut c_void, mode: i32) {
    if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).draw_path(mode); } }
}

pub extern "C" fn cg_context_fill_ellipse_in_rect(ctx: *mut c_void, rect: CGRect) {
    if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).fill_ellipse_in_rect(rect); } }
}

pub extern "C" fn cg_context_eo_clip(ctx: *mut c_void) {
    if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).clip_current_path(FillRule::EvenOdd); } }
}
pub extern "C" fn cg_context_eo_fill_path(ctx: *mut c_void) {
    if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).fill_path_with_rule(FillRule::EvenOdd); } }
}

pub extern "C" fn cg_context_draw_conic_gradient(ctx: *mut c_void, gradient: *const c_void, center: CGPoint, angle: f64) {
    if !ctx.is_null() {
        unsafe { (*(ctx as *mut CGContext)).draw_conic_gradient(center, angle, angle + std::f64::consts::TAU, &gradient_stops(gradient)) };
    }
}

pub extern "C" fn cg_context_draw_pdf_page(_ctx: *mut c_void, _page: *const c_void) {}

pub extern "C" fn cg_context_convert_rect_to_device_space(ctx: *const c_void, rect: CGRect) -> CGRect {
    if ctx.is_null() {
        rect
    } else {
        let ctm = unsafe { (*(ctx as *const CGContext)).get_ctm() };
        cg_rect_apply_affine_transform(rect, ctm)
    }
}

pub extern "C" fn cg_context_get_user_space_to_device_space_transform(
    ctx: *const c_void,
) -> CGAffineTransform {
    if ctx.is_null() {
        CGAffineTransform::IDENTITY
    } else {
        unsafe { (*(ctx as *const CGContext)).get_ctm() }
    }
}

// --- CGBitmapContext extended ---

pub extern "C" fn cg_bitmap_context_create_with_data(
    data: *mut c_void,
    width: usize,
    height: usize,
    bits_per_component: usize,
    bytes_per_row: usize,
    space: *const c_void,
    bitmap_info: u32,
    _release_cb: *const c_void,
    _release_info: *mut c_void,
) -> *mut c_void {
    crate::cg_bitmap_context_create(data, width, height, bits_per_component, bytes_per_row, space, bitmap_info)
}

pub extern "C" fn cg_bitmap_context_get_bits_per_component(ctx: *const c_void) -> usize {
    if ctx.is_null() { 0 } else { unsafe { (*(ctx as *const CGContext)).bits_per_component } }
}

pub extern "C" fn cg_bitmap_context_get_bits_per_pixel(ctx: *const c_void) -> usize {
    if ctx.is_null() { 0 } else { unsafe { (*(ctx as *const CGContext)).bits_per_pixel } }
}

pub extern "C" fn cg_bitmap_context_get_color_space(ctx: *const c_void) -> *const c_void {
    if ctx.is_null() { std::ptr::null() } else { default_srgb_space_ptr() }
}

pub extern "C" fn cg_bitmap_context_get_alpha_info(ctx: *const c_void) -> u32 {
    if ctx.is_null() { 0 } else { unsafe { (*(ctx as *const CGContext)).bitmap_info & 0x1f } }
}

pub extern "C" fn cg_bitmap_context_get_bitmap_info(ctx: *const c_void) -> u32 {
    if ctx.is_null() { 0 } else { unsafe { (*(ctx as *const CGContext)).bitmap_info } }
}

// --- CGColor, CGColorSpace & CGGradient ---

struct ConstantColors {
    black: usize,
    white: usize,
    clear: usize,
}

static CONSTANT_COLORS: OnceLock<ConstantColors> = OnceLock::new();

fn constant_colors() -> &'static ConstantColors {
    CONSTANT_COLORS.get_or_init(|| {
        let mk = |r, g, b, a| -> usize {
            let p = Box::into_raw(Box::new(CGColor { r, g, b, a })) as usize;
            ref_store().lock().unwrap().static_ptrs.push(p);
            p
        };
        ConstantColors {
            black: mk(0.0, 0.0, 0.0, 1.0),
            white: mk(1.0, 1.0, 1.0, 1.0),
            clear: mk(0.0, 0.0, 0.0, 0.0),
        }
    })
}

pub extern "C" fn cg_color_create_generic_gray(gray: f64, alpha: f64) -> *mut c_void {
    let g = gray as f32;
    Box::into_raw(Box::new(CGColor { r: g, g, b: g, a: alpha as f32 })) as *mut c_void
}

pub extern "C" fn cg_color_create_copy_by_matching_to_color_space(
    _space: *const c_void,
    _intent: i32,
    color: *const c_void,
    _options: *const c_void,
) -> *mut c_void {
    if (color as usize) <= 0x1000 {
        return crate::cg_color_create_generic_rgb(0.0, 0.0, 0.0, 1.0);
    }
    crate::cg_extra::cg_color_create_copy(color)
}

pub extern "C" fn cg_color_get_components(color: *const c_void) -> *const f64 {
    if (color as usize) <= 0x1000 {
        return std::ptr::null();
    }
    let c = unsafe { *(color as *const CGColor) };
    let mut st = ref_store().lock().unwrap();
    let entry = st
        .color_f64
        .entry(color as usize)
        .or_insert_with(|| Box::new([c.r as f64, c.g as f64, c.b as f64, c.a as f64]));
    entry.as_ptr()
}

pub extern "C" fn cg_color_get_constant_color(color_name: *const c_void) -> *mut c_void {
    let cc = constant_colors();
    let name = read_cf_or_ns_string(color_name).unwrap_or_default();
    let ptr = if name.contains("White") {
        cc.white
    } else if name.contains("Clear") {
        cc.clear
    } else {
        cc.black
    };
    ptr as *mut c_void
}

pub extern "C" fn cg_color_get_type_id() -> usize {
    CF_TYPE_ID_CG_COLOR
}

pub extern "C" fn cg_color_retain(color: *mut c_void) -> *mut c_void {
    retain_ptr(color)
}

pub extern "C" fn cg_color_space_create_icc_based(
    n_components: usize,
    _range: *const f64,
    _profile: *const c_void,
    _alternate: *const c_void,
) -> *mut c_void {
    let comps = n_components.clamp(1, 4) as u32;
    Box::into_raw(Box::new(CGColorSpace {
        name: "kCGColorSpaceICCBased".into(),
        components: comps,
    })) as *mut c_void
}

pub extern "C" fn cg_color_space_create_indexed(
    _base_space: *const c_void,
    _last_index: usize,
    _color_table: *const u8,
) -> *mut c_void {
    Box::into_raw(Box::new(CGColorSpace {
        name: "kCGColorSpaceIndexed".into(),
        components: 1,
    })) as *mut c_void
}

pub extern "C" fn cg_color_space_retain(space: *mut c_void) -> *mut c_void {
    retain_ptr(space)
}

pub extern "C" fn cg_color_space_supports_output(space: *const c_void) -> bool {
    !space.is_null()
}

#[repr(C)]
pub struct CGGradientObj {
    magic: u64,
    pub colors: Vec<[f32; 4]>,
    pub locations: Vec<f64>,
}

/// A gradient's colours and where along it they are.
pub(crate) fn gradient_stops(gradient: *const c_void) -> Vec<([f32; 4], f64)> {
    if (gradient as usize) <= 0x1000 || unsafe { *(gradient as *const u64) } != CG_GRADIENT_MAGIC {
        return Vec::new();
    }
    let g = unsafe { &*(gradient as *const CGGradientObj) };
    let mut stops: Vec<_> = g.colors.iter().copied().zip(g.locations.iter().copied()).collect();
    stops.sort_by(|a, b| a.1.total_cmp(&b.1));
    stops
}

pub extern "C" fn cg_gradient_create_with_colors(
    _space: *const c_void,
    colors_arr: *const c_void,
    locations: *const f64,
) -> *mut c_void {
    let mut colors = Vec::new();
    let mut locs = Vec::new();
    if (colors_arr as usize) > 0x1000 {
        let n = cf_array_get_count(colors_arr).max(0) as usize;
        for i in 0..n.min(64) {
            let cp = cf_array_get_value_at_index(colors_arr, i as isize);
            if (cp as usize) > 0x1000 {
                let c = unsafe { &*(cp as *const CGColor) };
                colors.push([c.r, c.g, c.b, c.a]);
                let loc = if !locations.is_null() {
                    unsafe { *locations.add(i) }
                } else if n > 1 {
                    i as f64 / (n - 1) as f64
                } else {
                    0.0
                };
                locs.push(loc);
            }
        }
    }
    Box::into_raw(Box::new(CGGradientObj { magic: CG_GRADIENT_MAGIC, colors, locations: locs }))
        as *mut c_void
}

// --- CGPath Extended Geometry & Boolean Ops ---

#[repr(C)]
pub struct RawCGPathElement {
    pub elem_type: i32,
    pub points: *mut CGPoint,
}

fn transform_path(src: &CGPath, m: Option<&CGAffineTransform>) -> CGPath {
    let mut out = CGPath::new();
    for &el in &src.elements {
        match el {
            CGPathElement::MoveTo(p) => out.move_to(m, p.x, p.y),
            CGPathElement::LineTo(p) => out.add_line_to(m, p.x, p.y),
            CGPathElement::QuadCurveTo { cp, end } => out.add_quad_curve_to(m, cp.x, cp.y, end.x, end.y),
            CGPathElement::CurveTo { cp1, cp2, end } => {
                out.add_curve_to(m, cp1.x, cp1.y, cp2.x, cp2.y, end.x, end.y)
            }
            CGPathElement::CloseSubpath => out.close_subpath(),
        }
    }
    out
}

pub extern "C" fn cg_path_add_path(
    dst: *mut c_void,
    m: *const CGAffineTransform,
    src: *const c_void,
) {
    if dst.is_null() || src.is_null() {
        return;
    }
    let xform = if m.is_null() { None } else { Some(unsafe { &*m }) };
    let transformed = transform_path(unsafe { &*(src as *const CGPath) }, xform);
    unsafe { (*(dst as *mut CGPath)).elements.extend(transformed.elements); }
}

pub extern "C" fn cg_path_apply(
    path: *const c_void,
    info: *mut c_void,
    function: Option<extern "C" fn(*mut c_void, *const RawCGPathElement)>,
) {
    let (false, Some(f)) = (path.is_null(), function) else {
        return;
    };
    let p = unsafe { &*(path as *const CGPath) };
    let mut pts = [CGPoint::default(); 3];
    for &el in &p.elements {
        let elem_type = match el {
            CGPathElement::MoveTo(a) => { pts[0] = a; 0 }
            CGPathElement::LineTo(a) => { pts[0] = a; 1 }
            CGPathElement::QuadCurveTo { cp, end } => { pts[0] = cp; pts[1] = end; 2 }
            CGPathElement::CurveTo { cp1, cp2, end } => { pts[0] = cp1; pts[1] = cp2; pts[2] = end; 3 }
            CGPathElement::CloseSubpath => 4,
        };
        let raw = RawCGPathElement { elem_type, points: pts.as_mut_ptr() };
        f(info, &raw);
    }
}

pub extern "C" fn cg_path_apply_with_block(path: *const c_void, block: *const c_void) {
    if path.is_null() || (block as usize) <= 0x1000 {
        return;
    }
    // Apple Block ABI: struct Block_literal_1 { void *isa; int flags; int reserved; void (*invoke)(void*, ...); }
    let invoke_addr = unsafe { *((block as *const usize).add(2)) };
    if invoke_addr <= 0x1000 {
        return;
    }
    let invoke: extern "C" fn(*const c_void, *const RawCGPathElement) =
        unsafe { std::mem::transmute(invoke_addr) };
    let p = unsafe { &*(path as *const CGPath) };
    let mut pts = [CGPoint::default(); 3];
    for &el in &p.elements {
        let elem_type = match el {
            CGPathElement::MoveTo(a) => { pts[0] = a; 0 }
            CGPathElement::LineTo(a) => { pts[0] = a; 1 }
            CGPathElement::QuadCurveTo { cp, end } => { pts[0] = cp; pts[1] = end; 2 }
            CGPathElement::CurveTo { cp1, cp2, end } => { pts[0] = cp1; pts[1] = cp2; pts[2] = end; 3 }
            CGPathElement::CloseSubpath => 4,
        };
        let raw = RawCGPathElement { elem_type, points: pts.as_mut_ptr() };
        invoke(block, &raw);
    }
}

pub extern "C" fn cg_path_contains_point(
    path: *const c_void,
    m: *const CGAffineTransform,
    point: CGPoint,
    _eo_fill: bool,
) -> bool {
    if path.is_null() {
        return false;
    }
    let p = unsafe { &*(path as *const CGPath) };
    let test_pt = if m.is_null() {
        point
    } else {
        unsafe { (*m).invert().apply_point(point) }
    };
    let mut inside = false;
    for (pts, _) in p.flatten(12) {
        if pts.len() < 3 {
            continue;
        }
        let mut j = pts.len() - 1;
        for i in 0..pts.len() {
            let (xi, yi) = (pts[i].x, pts[i].y);
            let (xj, yj) = (pts[j].x, pts[j].y);
            if ((yi > test_pt.y) != (yj > test_pt.y))
                && (test_pt.x < (xj - xi) * (test_pt.y - yi) / (yj - yi) + xi)
            {
                inside = !inside;
            }
            j = i;
        }
    }
    inside
}

pub extern "C" fn cg_path_create_copy_by_transforming_path(
    path: *const c_void,
    m: *const CGAffineTransform,
) -> *mut c_void {
    if path.is_null() {
        return std::ptr::null_mut();
    }
    let xform = if m.is_null() { None } else { Some(unsafe { &*m }) };
    let out = transform_path(unsafe { &*(path as *const CGPath) }, xform);
    Box::into_raw(Box::new(out)) as *mut c_void
}

pub extern "C" fn cg_path_create_mutable_copy(path: *const c_void) -> *mut c_void {
    crate::cg_path::cg_path_create_copy(path)
}

pub extern "C" fn cg_path_create_with_rect(
    rect: *const CGRect,
    m: *const CGAffineTransform,
) -> *mut c_void {
    if rect.is_null() {
        return std::ptr::null_mut();
    }
    let mut p = CGPath::new();
    let xform = if m.is_null() { None } else { Some(unsafe { &*m }) };
    p.add_rect(xform, unsafe { *rect });
    Box::into_raw(Box::new(p)) as *mut c_void
}

pub extern "C" fn cg_path_create_with_ellipse_in_rect(
    rect: CGRect,
    m: *const CGAffineTransform,
) -> *mut c_void {
    let mut p = CGPath::new();
    let xform = if m.is_null() { None } else { Some(unsafe { &*m }) };
    p.add_ellipse_in_rect(xform, rect);
    Box::into_raw(Box::new(p)) as *mut c_void
}

pub extern "C" fn cg_path_create_with_rounded_rect(
    rect: CGRect,
    corner_w: f64,
    corner_h: f64,
    m: *const CGAffineTransform,
) -> *mut c_void {
    let mut p = CGPath::new();
    let xform = if m.is_null() { None } else { Some(unsafe { &*m }) };
    let s = cg_rect_standardize(rect);
    let rx = corner_w.clamp(0.0, s.size.width * 0.5);
    let ry = corner_h.clamp(0.0, s.size.height * 0.5);
    if rx < 0.5 && ry < 0.5 {
        p.add_rect(xform, s);
    } else {
        const K: f64 = 0.552_284_749_830_793_6;
        let (x, y, w, h) = (s.origin.x, s.origin.y, s.size.width, s.size.height);
        p.move_to(xform, x + rx, y);
        p.add_line_to(xform, x + w - rx, y);
        p.add_curve_to(xform, x + w - rx * (1.0 - K), y, x + w, y + ry * (1.0 - K), x + w, y + ry);
        p.add_line_to(xform, x + w, y + h - ry);
        p.add_curve_to(xform, x + w, y + h - ry * (1.0 - K), x + w - rx * (1.0 - K), y + h, x + w - rx, y + h);
        p.add_line_to(xform, x + rx, y + h);
        p.add_curve_to(xform, x + rx * (1.0 - K), y + h, x, y + h - ry * (1.0 - K), x, y + h - ry);
        p.add_line_to(xform, x, y + ry);
        p.add_curve_to(xform, x, y + ry * (1.0 - K), x + rx * (1.0 - K), y, x + rx, y);
        p.close_subpath();
    }
    Box::into_raw(Box::new(p)) as *mut c_void
}

pub extern "C" fn cg_path_create_copy_by_stroking_path(
    path: *const c_void,
    m: *const CGAffineTransform,
    _line_width: f64,
    _line_cap: i32,
    _line_join: i32,
    _miter_limit: f64,
) -> *mut c_void {
    cg_path_create_copy_by_transforming_path(path, m)
}

pub extern "C" fn cg_path_create_copy_by_normalizing(
    path: *const c_void,
    _even_odd: bool,
) -> *mut c_void {
    crate::cg_path::cg_path_create_copy(path)
}

pub extern "C" fn cg_path_create_copy_by_boolean_op(
    path1: *const c_void,
    path2: *const c_void,
    _even_odd: bool,
) -> *mut c_void {
    if path1.is_null() {
        return crate::cg_path::cg_path_create_copy(path2);
    }
    let mut out = unsafe { (*(path1 as *const CGPath)).clone() };
    if !path2.is_null() {
        out.elements.extend_from_slice(&unsafe { &*(path2 as *const CGPath) }.elements);
    }
    Box::into_raw(Box::new(out)) as *mut c_void
}

pub extern "C" fn cg_path_equal_to_path(p1: *const c_void, p2: *const c_void) -> bool {
    if p1 == p2 {
        return true;
    }
    if p1.is_null() || p2.is_null() {
        return false;
    }
    unsafe { (*(p1 as *const CGPath)).elements == (*(p2 as *const CGPath)).elements }
}

pub extern "C" fn cg_path_get_path_bounding_box(path: *const c_void) -> CGRect {
    crate::cg_path::cg_path_get_bounding_box(path)
}

pub extern "C" fn cg_path_is_rect(path: *const c_void, rect_out: *mut CGRect) -> bool {
    if path.is_null() {
        return false;
    }
    let p = unsafe { &*(path as *const CGPath) };
    if p.elements.len() == 5
        && matches!(p.elements[0], CGPathElement::MoveTo(_))
        && matches!(p.elements[1], CGPathElement::LineTo(_))
        && matches!(p.elements[2], CGPathElement::LineTo(_))
        && matches!(p.elements[3], CGPathElement::LineTo(_))
        && matches!(p.elements[4], CGPathElement::CloseSubpath)
    {
        if !rect_out.is_null() {
            unsafe { *rect_out = p.bounding_box(); }
        }
        return true;
    }
    false
}

// --- CGImage, CGImageDestination & CGDataConsumer ---

#[allow(clippy::too_many_arguments)]
pub extern "C" fn cg_image_create(
    width: usize,
    height: usize,
    _bits_per_component: usize,
    bits_per_pixel: usize,
    bytes_per_row: usize,
    _space: *const c_void,
    _bitmap_info: u32,
    provider: *const c_void,
    _decode: *const f64,
    _should_interpolate: bool,
    _intent: i32,
) -> *mut c_void {
    let w = (width as u32).clamp(1, 8192);
    let h = (height as u32).clamp(1, 8192);
    let mut rgba = vec![255u8; (w as usize) * (h as usize) * 4];
    if !provider.is_null() {
        let cf_data = cg_data_provider_copy_data(provider);
        if !cf_data.is_null() {
            let len = cf_data_get_length(cf_data).max(0) as usize;
            let ptr = cf_data_get_byte_ptr(cf_data);
            if !ptr.is_null() && len > 0 {
                let src = unsafe { std::slice::from_raw_parts(ptr, len) };
                let bpp = (bits_per_pixel / 8).max(1);
                let src_bpr = if bytes_per_row >= (w as usize) * bpp { bytes_per_row } else { (w as usize) * bpp };
                for y in 0..h as usize {
                    for x in 0..w as usize {
                        let s = y * src_bpr + x * bpp;
                        let d = (y * (w as usize) + x) * 4;
                        if bpp >= 4 && s + 4 <= src.len() {
                            rgba[d..d + 4].copy_from_slice(&src[s..s + 4]);
                        } else if bpp == 3 && s + 3 <= src.len() {
                            rgba[d] = src[s];
                            rgba[d + 1] = src[s + 1];
                            rgba[d + 2] = src[s + 2];
                            rgba[d + 3] = 255;
                        } else if bpp == 1 && s < src.len() {
                            let v = src[s];
                            rgba[d] = v;
                            rgba[d + 1] = v;
                            rgba[d + 2] = v;
                            rgba[d + 3] = 255;
                        }
                    }
                }
            }
        }
    }
    Box::into_raw(Box::new(CGImage { width: w, height: h, rgba })) as *mut c_void
}

#[allow(clippy::too_many_arguments)]
pub extern "C" fn cg_image_mask_create(
    width: usize,
    height: usize,
    bpc: usize,
    bpp: usize,
    bpr: usize,
    provider: *const c_void,
    decode: *const f64,
    interp: bool,
) -> *mut c_void {
    cg_image_create(width, height, bpc, bpp, bpr, std::ptr::null(), 0, provider, decode, interp, 0)
}

pub extern "C" fn cg_image_create_with_mask(img: *const c_void, _mask: *const c_void) -> *mut c_void {
    if img.is_null() {
        return std::ptr::null_mut();
    }
    let cloned = unsafe { (*(img as *const CGImage)).clone() };
    Box::into_raw(Box::new(cloned)) as *mut c_void
}

pub extern "C" fn cg_image_create_with_encoded_provider(
    provider: *const c_void,
    _decode: *const f64,
    _interp: bool,
    _intent: i32,
) -> *mut c_void {
    if provider.is_null() {
        return std::ptr::null_mut();
    }
    let cf_data = cg_data_provider_copy_data(provider);
    let (w, h) = if !cf_data.is_null() {
        let len = cf_data_get_length(cf_data).max(0) as usize;
        let ptr = cf_data_get_byte_ptr(cf_data);
        if !ptr.is_null() && len > 0 {
            probe_image_dimensions(unsafe { std::slice::from_raw_parts(ptr, len) })
        } else {
            (1, 1)
        }
    } else {
        (1, 1)
    };
    let rgba = vec![255u8; (w as usize) * (h as usize) * 4];
    Box::into_raw(Box::new(CGImage { width: w, height: h, rgba })) as *mut c_void
}

pub extern "C" fn cg_image_retain(img: *mut c_void) -> *mut c_void {
    retain_ptr(img)
}

pub extern "C" fn cg_image_get_data_provider(img: *const c_void) -> *mut c_void {
    if img.is_null() {
        return std::ptr::null_mut();
    }
    let i = unsafe { &*(img as *const CGImage) };
    cg_data_provider_create_with_data(
        std::ptr::null_mut(),
        i.rgba.as_ptr() as *const c_void,
        i.rgba.len(),
        None,
    )
}

pub extern "C" fn cg_image_get_decode(_img: *const c_void) -> *const f64 { std::ptr::null() }
pub extern "C" fn cg_image_get_rendering_intent(_img: *const c_void) -> i32 { 0 }
pub extern "C" fn cg_image_get_should_interpolate(_img: *const c_void) -> bool { true }
pub extern "C" fn cg_image_is_mask(_img: *const c_void) -> bool { false }

pub extern "C" fn cg_image_source_create_thumbnail_at_index(
    isrc: *const c_void,
    index: usize,
    options: *const c_void,
) -> *mut c_void {
    crate::cg_extra::cg_image_source_create_image_at_index(isrc, index, options)
}

pub extern "C" fn cg_image_source_get_primary_image_index(_isrc: *const c_void) -> usize { 0 }

pub extern "C" fn cg_image_source_get_type(isrc: *const c_void) -> *mut c_void {
    if isrc.is_null() {
        return std::ptr::null_mut();
    }
    let src = unsafe { &*(isrc as *const CGImageSource) };
    let uti = if src.raw_bytes.starts_with(b"\x89PNG") {
        "public.png"
    } else if src.raw_bytes.starts_with(&[0xFF, 0xD8]) {
        "public.jpeg"
    } else if src.raw_bytes.starts_with(b"GIF") {
        "com.compuserve.gif"
    } else if src.raw_bytes.starts_with(b"BM") {
        "com.microsoft.bmp"
    } else {
        "public.png"
    };
    make_cf_string(uti)
}

#[repr(C)]
struct CGDataConsumerObj {
    magic: u64,
    cf_data: usize,
}

pub extern "C" fn cg_data_consumer_create_with_cfdata(data: *mut c_void) -> *mut c_void {
    Box::into_raw(Box::new(CGDataConsumerObj {
        magic: CG_DATA_CONSUMER_MAGIC,
        cf_data: data as usize,
    })) as *mut c_void
}

pub extern "C" fn cg_data_consumer_release(consumer: *mut c_void) {
    if (consumer as usize) > 0x1000 && unsafe { *(consumer as *const u64) } == CG_DATA_CONSUMER_MAGIC {
        drop(unsafe { Box::from_raw(consumer as *mut CGDataConsumerObj) });
    }
}

#[repr(C)]
struct CGImageDestinationObj {
    magic: u64,
    target_data: usize,
    target_path: Option<String>,
    images: Vec<CGImage>,
}

pub extern "C" fn cg_image_destination_create_with_data(
    data: *mut c_void,
    _uti: *const c_void,
    _count: usize,
    _options: *const c_void,
) -> *mut c_void {
    Box::into_raw(Box::new(CGImageDestinationObj {
        magic: CG_IMAGE_DEST_MAGIC,
        target_data: data as usize,
        target_path: None,
        images: Vec::new(),
    })) as *mut c_void
}

pub extern "C" fn cg_image_destination_create_with_url(
    url: *const c_void,
    _uti: *const c_void,
    _count: usize,
    _options: *const c_void,
) -> *mut c_void {
    let mut path = None;
    if (url as usize) > 0x1000 {
        let mut buf = [0u8; 4096];
        if cf_url_get_fs_rep(url, true, buf.as_mut_ptr(), buf.len() as isize) {
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            path = Some(String::from_utf8_lossy(&buf[..end]).into_owned());
        }
    }
    Box::into_raw(Box::new(CGImageDestinationObj {
        magic: CG_IMAGE_DEST_MAGIC,
        target_data: 0,
        target_path: path,
        images: Vec::new(),
    })) as *mut c_void
}

pub extern "C" fn cg_image_destination_add_image(
    dest: *mut c_void,
    img: *const c_void,
    _props: *const c_void,
) {
    if (dest as usize) > 0x1000
        && !img.is_null()
        && unsafe { *(dest as *const u64) } == CG_IMAGE_DEST_MAGIC
    {
        let cloned = unsafe { (*(img as *const CGImage)).clone() };
        unsafe { (*(dest as *mut CGImageDestinationObj)).images.push(cloned); }
    }
}

pub extern "C" fn cg_image_destination_set_properties(_dest: *mut c_void, _props: *const c_void) {}

pub extern "C" fn cg_image_destination_finalize(dest: *mut c_void) -> bool {
    if (dest as usize) <= 0x1000 || unsafe { *(dest as *const u64) } != CG_IMAGE_DEST_MAGIC {
        return false;
    }
    let d = unsafe { &*(dest as *const CGImageDestinationObj) };
    let Some(img) = d.images.first() else {
        return true;
    };
    // Encode uncompressed 32-bit BMP (universally valid, zero external dependencies)
    let w = img.width;
    let h = img.height;
    let pixel_bytes = (w as usize) * (h as usize) * 4;
    let file_size = 54 + pixel_bytes;
    let mut out = Vec::with_capacity(file_size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(file_size as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0u8; 24]);
    for y in (0..h as usize).rev() {
        for x in 0..w as usize {
            let off = (y * (w as usize) + x) * 4;
            if off + 4 <= img.rgba.len() {
                out.push(img.rgba[off + 2]);
                out.push(img.rgba[off + 1]);
                out.push(img.rgba[off]);
                out.push(img.rgba[off + 3]);
            } else {
                out.extend_from_slice(&[0, 0, 0, 255]);
            }
        }
    }
    if let Some(ref p) = d.target_path {
        let _ = std::fs::write(p, &out);
    }
    if d.target_data > 0x1000 {
        let cf_d = d.target_data as *mut c_void;
        let old_len = cf_data_get_length(cf_d).max(0) as usize;
        cf_data_increase_length(cf_d, out.len() as isize);
        let dst = cf_data_get_mutable_byte_ptr(cf_d);
        if !dst.is_null() {
            unsafe { std::ptr::copy_nonoverlapping(out.as_ptr(), dst.add(old_len), out.len()); }
        }
    }
    true
}

// --- Geometry Dictionary Representations & Extra Geometry ---

pub extern "C" fn cg_point_equal_to_point(p1: CGPoint, p2: CGPoint) -> bool {
    p1.x == p2.x && p1.y == p2.y
}

pub extern "C" fn cg_size_equal_to_size(s1: CGSize, s2: CGSize) -> bool {
    s1.width == s2.width && s1.height == s2.height
}

pub extern "C" fn cg_rect_is_infinite(rect: CGRect) -> bool {
    rect.size.width.is_infinite() || rect.size.height.is_infinite()
}

pub extern "C" fn cg_rect_divide(
    rect: CGRect,
    slice: *mut CGRect,
    remainder: *mut CGRect,
    amount: f64,
    edge: u32,
) {
    let s = cg_rect_standardize(rect);
    let (sl, rem) = if cg_rect_is_null(rect) {
        (CG_RECT_NULL, CG_RECT_NULL)
    } else {
        match edge {
            0 => {
                // CGRectMinXEdge
                let a = amount.clamp(0.0, s.size.width);
                (
                    CGRect::new(s.origin.x, s.origin.y, a, s.size.height),
                    CGRect::new(s.origin.x + a, s.origin.y, s.size.width - a, s.size.height),
                )
            }
            1 => {
                // CGRectMinYEdge
                let a = amount.clamp(0.0, s.size.height);
                (
                    CGRect::new(s.origin.x, s.origin.y, s.size.width, a),
                    CGRect::new(s.origin.x, s.origin.y + a, s.size.width, s.size.height - a),
                )
            }
            2 => {
                // CGRectMaxXEdge
                let a = amount.clamp(0.0, s.size.width);
                (
                    CGRect::new(s.origin.x + s.size.width - a, s.origin.y, a, s.size.height),
                    CGRect::new(s.origin.x, s.origin.y, s.size.width - a, s.size.height),
                )
            }
            _ => {
                // CGRectMaxYEdge
                let a = amount.clamp(0.0, s.size.height);
                (
                    CGRect::new(s.origin.x, s.origin.y + s.size.height - a, s.size.width, a),
                    CGRect::new(s.origin.x, s.origin.y, s.size.width, s.size.height - a),
                )
            }
        }
    };
    if !slice.is_null() { unsafe { *slice = sl; } }
    if !remainder.is_null() { unsafe { *remainder = rem; } }
}

pub extern "C" fn cg_point_create_dict_rep(point: CGPoint) -> *mut c_void {
    let dict = cf_dict_create_mutable(
        std::ptr::null(),
        2,
        &K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void,
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as *const c_void,
    );
    cf_dict_set_value(dict, make_cf_string("X"), cf_number_create(std::ptr::null(), 13, &point.x as *const f64 as *const c_void));
    cf_dict_set_value(dict, make_cf_string("Y"), cf_number_create(std::ptr::null(), 13, &point.y as *const f64 as *const c_void));
    dict
}

pub extern "C" fn cg_size_create_dict_rep(size: CGSize) -> *mut c_void {
    let dict = cf_dict_create_mutable(
        std::ptr::null(),
        2,
        &K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void,
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as *const c_void,
    );
    cf_dict_set_value(dict, make_cf_string("Width"), cf_number_create(std::ptr::null(), 13, &size.width as *const f64 as *const c_void));
    cf_dict_set_value(dict, make_cf_string("Height"), cf_number_create(std::ptr::null(), 13, &size.height as *const f64 as *const c_void));
    dict
}

pub extern "C" fn cg_rect_create_dict_rep(rect: CGRect) -> *mut c_void {
    let dict = cf_dict_create_mutable(
        std::ptr::null(),
        4,
        &K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void,
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as *const c_void,
    );
    cf_dict_set_value(dict, make_cf_string("X"), cf_number_create(std::ptr::null(), 13, &rect.origin.x as *const f64 as *const c_void));
    cf_dict_set_value(dict, make_cf_string("Y"), cf_number_create(std::ptr::null(), 13, &rect.origin.y as *const f64 as *const c_void));
    cf_dict_set_value(dict, make_cf_string("Width"), cf_number_create(std::ptr::null(), 13, &rect.size.width as *const f64 as *const c_void));
    cf_dict_set_value(dict, make_cf_string("Height"), cf_number_create(std::ptr::null(), 13, &rect.size.height as *const f64 as *const c_void));
    dict
}

pub extern "C" fn cg_rect_make_with_dict_rep(dict: *const c_void, rect_out: *mut CGRect) -> bool {
    if (dict as usize) <= 0x1000 || rect_out.is_null() {
        return false;
    }
    let read_num = |key: &str| -> Option<f64> {
        let v = cf_dict_get_value(dict, make_cf_string(key));
        if v.is_null() {
            return None;
        }
        let mut out = 0.0f64;
        if cf_number_get_value(v, 13, &mut out as *mut f64 as *mut c_void) {
            Some(out)
        } else {
            None
        }
    };
    let (Some(x), Some(y), Some(w), Some(h)) =
        (read_num("X"), read_num("Y"), read_num("Width"), read_num("Height"))
    else {
        return false;
    };
    unsafe { *rect_out = CGRect::new(x, y, w, h); }
    true
}

// --- CGEvent Extended ---

pub extern "C" fn cg_event_create_copy(event: *const c_void) -> *mut c_void {
    if event.is_null() {
        return std::ptr::null_mut();
    }
    let cloned = unsafe { (*(event as *const CGEvent)).clone() };
    Box::into_raw(Box::new(cloned)) as *mut c_void
}

pub extern "C" fn cg_event_create_data(_alloc: *const c_void, event: *const c_void) -> *mut c_void {
    if event.is_null() {
        return std::ptr::null_mut();
    }
    let ev = unsafe { &*(event as *const CGEvent) };
    let mut buf = Vec::with_capacity(36);
    buf.extend_from_slice(&ev.event_type.to_le_bytes());
    buf.extend_from_slice(&ev.flags.to_le_bytes());
    buf.extend_from_slice(&ev.timestamp.to_le_bytes());
    buf.extend_from_slice(&ev.location.x.to_le_bytes());
    buf.extend_from_slice(&ev.location.y.to_le_bytes());
    cf_data_create(std::ptr::null(), buf.as_ptr(), buf.len() as isize)
}

pub extern "C" fn cg_event_create_from_data(_alloc: *const c_void, data: *const c_void) -> *mut c_void {
    if data.is_null() {
        return std::ptr::null_mut();
    }
    let len = cf_data_get_length(data).max(0) as usize;
    let ptr = cf_data_get_byte_ptr(data);
    if ptr.is_null() || len < 36 {
        return crate::cg_extra::cg_event_create(std::ptr::null());
    }
    let b = unsafe { std::slice::from_raw_parts(ptr, len) };
    let ev = CGEvent {
        event_type: u32::from_le_bytes(b[0..4].try_into().unwrap()),
        flags: u64::from_le_bytes(b[4..12].try_into().unwrap()),
        timestamp: u64::from_le_bytes(b[12..20].try_into().unwrap()),
        location: CGPoint {
            x: f64::from_le_bytes(b[20..28].try_into().unwrap()),
            y: f64::from_le_bytes(b[28..36].try_into().unwrap()),
        },
        int_fields: HashMap::new(),
        ..Default::default()
    };
    Box::into_raw(Box::new(ev)) as *mut c_void
}

pub extern "C" fn cg_event_create_keyboard_event(
    _source: *const c_void,
    virtual_key: u16,
    key_down: bool,
) -> *mut c_void {
    let mut fields = HashMap::new();
    fields.insert(9, virtual_key as i64); // kCGKeyboardEventKeycode
    let ev = CGEvent {
        event_type: if key_down { 10 } else { 11 }, // kCGEventKeyDown / KeyUp
        flags: 0,
        timestamp: 0,
        location: CGPoint::default(),
        int_fields: fields,
        ..Default::default()
    };
    Box::into_raw(Box::new(ev)) as *mut c_void
}

pub extern "C" fn cg_event_create_scroll_wheel_event(
    _source: *const c_void,
    _units: u32,
    _wheel_count: u32,
    wheel1: i32,
) -> *mut c_void {
    let mut fields = HashMap::new();
    fields.insert(11, wheel1 as i64); // kCGScrollWheelEventDeltaAxis1
    let ev = CGEvent {
        event_type: 22, // kCGEventScrollWheel
        flags: 0,
        timestamp: 0,
        location: CGPoint::default(),
        int_fields: fields,
        ..Default::default()
    };
    Box::into_raw(Box::new(ev)) as *mut c_void
}

pub extern "C" fn cg_event_create_next_event(_cid: i32) -> *mut c_void {
    std::ptr::null_mut()
}

pub extern "C" fn cg_event_get_type(event: *const c_void) -> u32 {
    if event.is_null() { 0 } else { unsafe { (*(event as *const CGEvent)).event_type } }
}

pub extern "C" fn cg_event_set_flags(event: *mut c_void, flags: u64) {
    if !event.is_null() { unsafe { (*(event as *mut CGEvent)).flags = flags; } }
}

pub extern "C" fn cg_event_set_integer_value_field(event: *mut c_void, field: u32, value: i64) {
    if !event.is_null() { unsafe { (*(event as *mut CGEvent)).int_fields.insert(field, value); } }
}

pub extern "C" fn cg_event_set_location(event: *mut c_void, location: CGPoint) {
    if !event.is_null() { unsafe { (*(event as *mut CGEvent)).location = location; } }
}

pub extern "C" fn cg_event_set_timestamp(event: *mut c_void, ts: u64) {
    if !event.is_null() { unsafe { (*(event as *mut CGEvent)).timestamp = ts; } }
}

// --- Displays, DisplayStream, WindowList, CGS ---

pub extern "C" fn cg_warp_mouse_cursor_position(point: CGPoint) -> i32 {
    cg_display_move_cursor_to_point(1, point)
}

pub extern "C" fn cg_get_displays_with_point(
    _point: CGPoint,
    max_displays: u32,
    displays: *mut u32,
    matching_count: *mut u32,
) -> i32 {
    if !displays.is_null() && max_displays >= 1 {
        unsafe { *displays = 1; }
    }
    if !matching_count.is_null() {
        unsafe { *matching_count = 1; }
    }
    0
}

pub extern "C" fn cg_display_create_image(_display: u32) -> *mut c_void {
    let (w, h) = (64u32, 64u32);
    Box::into_raw(Box::new(CGImage { width: w, height: h, rgba: vec![0u8; (w * h * 4) as usize] }))
        as *mut c_void
}

pub extern "C" fn cg_display_id_to_opengl_display_mask(_display: u32) -> u32 { 1 }

pub extern "C" fn cg_direct_display_copy_current_metal_device(_display: u32) -> *mut c_void {
    let cls = obuntu_abi_objc::runtime::objc_getClass(b"ObuntuMTLDevice\0".as_ptr() as *const c_char);
    if !cls.is_null() {
        obuntu_abi_objc::runtime::objc_alloc_init(cls)
    } else {
        std::ptr::null_mut()
    }
}

#[repr(C)]
struct CGDisplayStreamObj {
    magic: u64,
    running: AtomicBool,
}

pub extern "C" fn cg_display_stream_create(
    _display: u32,
    _output_width: usize,
    _output_height: usize,
    _pixel_format: i32,
    _properties: *const c_void,
    _handler: *const c_void,
) -> *mut c_void {
    Box::into_raw(Box::new(CGDisplayStreamObj {
        magic: CG_DISPLAY_STREAM_MAGIC,
        running: AtomicBool::new(false),
    })) as *mut c_void
}

pub extern "C" fn cg_display_stream_get_run_loop_source(_stream: *const c_void) -> *mut c_void {
    std::ptr::null_mut()
}

pub extern "C" fn cg_display_stream_start(stream: *mut c_void) -> i32 {
    if (stream as usize) > 0x1000 && unsafe { *(stream as *const u64) } == CG_DISPLAY_STREAM_MAGIC {
        unsafe { (*(stream as *const CGDisplayStreamObj)).running.store(true, Ordering::Release); }
    }
    0
}

pub extern "C" fn cg_display_stream_stop(stream: *mut c_void) -> i32 {
    if (stream as usize) > 0x1000 && unsafe { *(stream as *const u64) } == CG_DISPLAY_STREAM_MAGIC {
        unsafe { (*(stream as *const CGDisplayStreamObj)).running.store(false, Ordering::Release); }
    }
    0
}

pub extern "C" fn cg_display_stream_update_get_rects(
    _update: *const c_void,
    _rect_type: i32,
    rect_count: *mut usize,
) -> *const CGRect {
    if !rect_count.is_null() {
        unsafe { *rect_count = 0; }
    }
    std::ptr::null()
}

pub extern "C" fn cgs_main_connection_id() -> i32 { 1 }
pub extern "C" fn cgs_get_event_port(_cid: i32, port_out: *mut u32) -> i32 {
    if !port_out.is_null() { unsafe { *port_out = 1; } }
    0
}
pub extern "C" fn cgs_set_deny_window_server_connections(_deny: bool) -> i32 { 0 }
pub extern "C" fn cgs_set_window_alpha(_cid: i32, _wid: u32, _alpha: f32) -> i32 { 0 }
pub extern "C" fn cgs_set_window_transform(_cid: i32, _wid: u32, _t: CGAffineTransform) -> i32 { 0 }
pub extern "C" fn cgs_set_window_warp(
    _cid: i32,
    _wid: u32,
    _w: i32,
    _h: i32,
    _mesh: *const c_void,
) -> i32 {
    0
}

pub extern "C" fn cg_window_list_create_description_from_array(_ids: *const c_void) -> *mut c_void {
    cf_array_create_mutable(
        std::ptr::null(),
        0,
        &K_CF_TYPE_ARRAY_CALLBACKS as *const _ as *const c_void,
    )
}

pub extern "C" fn cg_window_list_create_image(
    bounds: CGRect,
    _list_opt: u32,
    _wid: u32,
    _img_opt: u32,
) -> *mut c_void {
    let s = cg_rect_standardize(bounds);
    let w = if cg_rect_is_empty(s) { 64 } else { (s.size.width.ceil() as u32).clamp(1, 4096) };
    let h = if cg_rect_is_empty(s) { 64 } else { (s.size.height.ceil() as u32).clamp(1, 4096) };
    Box::into_raw(Box::new(CGImage { width: w, height: h, rgba: vec![0u8; (w * h * 4) as usize] }))
        as *mut c_void
}

pub extern "C" fn cg_window_list_create_image_from_array(
    bounds: CGRect,
    _ids: *const c_void,
    img_opt: u32,
) -> *mut c_void {
    cg_window_list_create_image(bounds, 0, 0, img_opt)
}

// --- IOSurface Extended Accessors (compatible with obuntu-bridge-gpu's #[repr(C)] IoSurfaceHandle) ---

use crate::ca_layers::{GpuIoSurfaceLayout, IOSURFACE_HANDLE_MAGIC};

#[derive(Default)]
struct IoSurfaceMeta {
    id: u32,
    use_count: usize,
    purgeable: u32,
}

static IOSURFACE_META: OnceLock<Mutex<HashMap<usize, IoSurfaceMeta>>> = OnceLock::new();
static IOSURFACE_PORTS: OnceLock<Mutex<HashMap<u32, usize>>> = OnceLock::new();
static NEXT_IOSURFACE_ID: AtomicU32 = AtomicU32::new(100);

fn iosurface_meta() -> &'static Mutex<HashMap<usize, IoSurfaceMeta>> {
    IOSURFACE_META.get_or_init(|| Mutex::new(HashMap::new()))
}

fn iosurface_ports() -> &'static Mutex<HashMap<u32, usize>> {
    IOSURFACE_PORTS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub extern "C" fn iosurface_align_property(_prop: *const c_void, value: usize) -> usize {
    (value + 15) & !15
}

pub extern "C" fn iosurface_get_alloc_size(surf: *const c_void) -> usize {
    if (surf as usize) <= 0x1000 {
        return 0;
    }
    let s = unsafe { &*(surf as *const GpuIoSurfaceLayout) };
    if s.magic == IOSURFACE_HANDLE_MAGIC {
        s.alloc_size as usize
    } else {
        0
    }
}

pub extern "C" fn iosurface_get_bytes_per_element(surf: *const c_void) -> usize {
    if (surf as usize) <= 0x1000 {
        return 0;
    }
    let s = unsafe { &*(surf as *const GpuIoSurfaceLayout) };
    if s.magic == IOSURFACE_HANDLE_MAGIC {
        s.bytes_per_element as usize
    } else {
        0
    }
}

pub extern "C" fn iosurface_get_pixel_format(surf: *const c_void) -> u32 {
    if (surf as usize) <= 0x1000 {
        return 0;
    }
    let s = unsafe { &*(surf as *const GpuIoSurfaceLayout) };
    if s.magic == IOSURFACE_HANDLE_MAGIC {
        s.pixel_format
    } else {
        0
    }
}

pub extern "C" fn iosurface_get_plane_count(_surf: *const c_void) -> usize { 0 }

pub extern "C" fn iosurface_get_width_of_plane(surf: *const c_void, _plane: usize) -> usize {
    if (surf as usize) <= 0x1000 {
        return 0;
    }
    let s = unsafe { &*(surf as *const GpuIoSurfaceLayout) };
    if s.magic == IOSURFACE_HANDLE_MAGIC {
        s.width as usize
    } else {
        0
    }
}

pub extern "C" fn iosurface_get_height_of_plane(surf: *const c_void, _plane: usize) -> usize {
    if (surf as usize) <= 0x1000 {
        return 0;
    }
    let s = unsafe { &*(surf as *const GpuIoSurfaceLayout) };
    if s.magic == IOSURFACE_HANDLE_MAGIC {
        s.height as usize
    } else {
        0
    }
}

pub extern "C" fn iosurface_get_bytes_per_row_of_plane(surf: *const c_void, _plane: usize) -> usize {
    if (surf as usize) <= 0x1000 {
        return 0;
    }
    let s = unsafe { &*(surf as *const GpuIoSurfaceLayout) };
    if s.magic == IOSURFACE_HANDLE_MAGIC {
        s.bytes_per_row as usize
    } else {
        0
    }
}

pub extern "C" fn iosurface_get_bytes_per_element_of_plane(surf: *const c_void, _plane: usize) -> usize {
    iosurface_get_bytes_per_element(surf)
}

pub extern "C" fn iosurface_get_base_address_of_plane(surf: *mut c_void, _plane: usize) -> *mut c_void {
    if (surf as usize) <= 0x1000 {
        return std::ptr::null_mut();
    }
    let s = unsafe { &*(surf as *const GpuIoSurfaceLayout) };
    if s.magic == IOSURFACE_HANDLE_MAGIC && (s.base_ptr as usize) >= 0x1000 {
        s.base_ptr as *mut c_void
    } else {
        std::ptr::null_mut()
    }
}

pub extern "C" fn iosurface_get_id(surf: *const c_void) -> u32 {
    if (surf as usize) <= 0x1000 {
        return 0;
    }
    let s = unsafe { &*(surf as *const GpuIoSurfaceLayout) };
    if s.magic == IOSURFACE_HANDLE_MAGIC && s.id != 0 {
        return s.id;
    }
    let mut map = iosurface_meta().lock().unwrap();
    let entry = map.entry(surf as usize).or_insert_with(|| IoSurfaceMeta {
        id: NEXT_IOSURFACE_ID.fetch_add(1, Ordering::Relaxed),
        use_count: 0,
        purgeable: 0,
    });
    entry.id
}

pub extern "C" fn iosurface_increment_use_count(surf: *mut c_void) {
    if (surf as usize) > 0x1000 {
        let mut map = iosurface_meta().lock().unwrap();
        let entry = map.entry(surf as usize).or_default();
        entry.use_count = entry.use_count.saturating_add(1);
    }
}

pub extern "C" fn iosurface_decrement_use_count(surf: *mut c_void) {
    if (surf as usize) > 0x1000 {
        if let Some(entry) = iosurface_meta().lock().unwrap().get_mut(&(surf as usize)) {
            entry.use_count = entry.use_count.saturating_sub(1);
        }
    }
}

pub extern "C" fn iosurface_is_in_use(surf: *const c_void) -> bool {
    if (surf as usize) <= 0x1000 {
        return false;
    }
    iosurface_meta()
        .lock()
        .unwrap()
        .get(&(surf as usize))
        .map(|e| e.use_count > 0)
        .unwrap_or(false)
}

pub extern "C" fn iosurface_create_mach_port(surf: *mut c_void) -> u32 {
    if (surf as usize) <= 0x1000 {
        return 0;
    }
    let port = NEXT_IOSURFACE_ID.fetch_add(1, Ordering::Relaxed);
    iosurface_ports().lock().unwrap().insert(port, surf as usize);
    port
}

pub extern "C" fn iosurface_lookup_from_mach_port(port: u32) -> *mut c_void {
    iosurface_ports()
        .lock()
        .unwrap()
        .get(&port)
        .copied()
        .unwrap_or(0) as *mut c_void
}

pub extern "C" fn iosurface_set_purgeable(
    surf: *mut c_void,
    new_state: u32,
    old_state: *mut u32,
) -> i32 {
    let mut map = iosurface_meta().lock().unwrap();
    let entry = map.entry(surf as usize).or_default();
    if !old_state.is_null() {
        unsafe { *old_state = entry.purgeable; }
    }
    entry.purgeable = new_state;
    0
}

pub extern "C" fn iosurface_set_value(
    _surf: *mut c_void,
    _key: *const c_void,
    _value: *const c_void,
) {}

// --- CoreGraphics & IOSurface CFStringRef Global Constants ---

struct CgConstGlobals {
    slots: Vec<(&'static str, Box<usize>)>,
}

static CG_CONST_GLOBALS: OnceLock<CgConstGlobals> = OnceLock::new();

fn cg_const_globals() -> &'static CgConstGlobals {
    CG_CONST_GLOBALS.get_or_init(|| {
        let pairs: &[(&'static str, &'static str)] = &[
            ("_kCGColorBlack", "kCGColorBlack"),
            ("_kCGColorWhite", "kCGColorWhite"),
            ("_kCGColorClear", "kCGColorClear"),
            ("_kCGColorSpaceExtendedLinearITUR_2020", "kCGColorSpaceExtendedLinearITUR_2020"),
            ("_kCGColorSpaceExtendedLinearSRGB", "kCGColorSpaceExtendedLinearSRGB"),
            ("_kCGColorSpaceGenericRGBLinear", "kCGColorSpaceGenericRGBLinear"),
            ("_kCGColorSpaceITUR_2100_HLG", "kCGColorSpaceITUR_2100_HLG"),
            ("_kCGColorSpaceITUR_2100_PQ", "kCGColorSpaceITUR_2100_PQ"),
            ("_kCGDisplayStreamColorSpace", "kCGDisplayStreamColorSpace"),
            ("_kCGDisplayStreamDestinationRect", "kCGDisplayStreamDestinationRect"),
            ("_kCGDisplayStreamMinimumFrameTime", "kCGDisplayStreamMinimumFrameTime"),
            ("_kCGDisplayStreamPreserveAspectRatio", "kCGDisplayStreamPreserveAspectRatio"),
            ("_kCGDisplayStreamShowCursor", "kCGDisplayStreamShowCursor"),
            ("_kCGImageDestinationLossyCompressionQuality", "kCGImageDestinationLossyCompressionQuality"),
            ("_kCGImagePropertyDPIHeight", "DPIHeight"),
            ("_kCGImagePropertyDPIWidth", "DPIWidth"),
            ("_kCGImagePropertyOrientation", "Orientation"),
            ("_kCGImagePropertyPNGDictionary", "{PNG}"),
            ("_kCGImagePropertyPNGGamma", "Gamma"),
            ("_kCGImagePropertyPixelHeight", "PixelHeight"),
            ("_kCGImagePropertyPixelWidth", "PixelWidth"),
            ("_kCGImagePropertyTIFFCompression", "Compression"),
            ("_kCGImagePropertyTIFFDictionary", "{TIFF}"),
            ("_kCGImageSourceCreateThumbnailFromImageAlways", "kCGImageSourceCreateThumbnailFromImageAlways"),
            ("_kCGImageSourceCreateThumbnailWithTransform", "kCGImageSourceCreateThumbnailWithTransform"),
            ("_kCGImageSourceShouldCache", "kCGImageSourceShouldCache"),
            ("_kCGImageSourceThumbnailMaxPixelSize", "kCGImageSourceThumbnailMaxPixelSize"),
            ("_kCGWindowBounds", "kCGWindowBounds"),
            ("_kCGWindowIsOnscreen", "kCGWindowIsOnscreen"),
            ("_kCGWindowLayer", "kCGWindowLayer"),
            ("_kCGWindowName", "kCGWindowName"),
            ("_kCGWindowNumber", "kCGWindowNumber"),
            ("_kCGWindowOwnerName", "kCGWindowOwnerName"),
            ("_kCGWindowOwnerPID", "kCGWindowOwnerPID"),
            ("_kIOSurfaceAllocSize", "IOSurfaceAllocSize"),
            ("_kIOSurfaceBytesPerElement", "IOSurfaceBytesPerElement"),
            ("_kIOSurfaceBytesPerRow", "IOSurfaceBytesPerRow"),
            ("_kIOSurfaceHeight", "IOSurfaceHeight"),
            ("_kIOSurfacePixelFormat", "IOSurfacePixelFormat"),
            ("_kIOSurfacePlaneBytesPerElement", "IOSurfacePlaneBytesPerElement"),
            ("_kIOSurfacePlaneBytesPerRow", "IOSurfacePlaneBytesPerRow"),
            ("_kIOSurfacePlaneHeight", "IOSurfacePlaneHeight"),
            ("_kIOSurfacePlaneInfo", "IOSurfacePlaneInfo"),
            ("_kIOSurfacePlaneOffset", "IOSurfacePlaneOffset"),
            ("_kIOSurfacePlaneSize", "IOSurfacePlaneSize"),
            ("_kIOSurfacePlaneWidth", "IOSurfacePlaneWidth"),
            ("_kIOSurfaceWidth", "IOSurfaceWidth"),
        ];
        let slots = pairs
            .iter()
            .map(|&(sym, val)| (sym, Box::new(make_cf_string(val) as usize)))
            .collect();
        CgConstGlobals { slots }
    })
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, usize)] = &[
        // CGContext text, glyphs & drawing
        ("_CGContextSetTextDrawingMode", cg_context_set_text_drawing_mode as *const () as usize),
        ("_CGContextSetShouldSubpixelPositionFonts", cg_context_set_should_subpixel_position_fonts as *const () as usize),
        ("_CGContextSetShouldSubpixelQuantizeFonts", cg_context_set_should_subpixel_quantize_fonts as *const () as usize),
        ("_CGContextSetTextMatrix", cg_context_set_text_matrix as *const () as usize),
        ("_CGContextGetTextPosition", cg_context_get_text_position as *const () as usize),
        ("_CGContextSetFont", cg_context_set_font as *const () as usize),
        ("_CGContextSetFontSize", cg_context_set_font_size as *const () as usize),
        ("_CGContextShowGlyphsAtPositions", cg_context_show_glyphs_at_positions as *const () as usize),
        ("_CGContextSetGrayFillColor", cg_context_set_gray_fill_color as *const () as usize),
        ("_CGContextSetGrayStrokeColor", cg_context_set_gray_stroke_color as *const () as usize),
        ("_CGContextSetFillColor", cg_context_set_fill_color as *const () as usize),
        ("_CGContextSetFillColorSpace", cg_context_set_fill_color_space as *const () as usize),
        ("_CGContextSetLineCap", cg_context_set_line_cap as *const () as usize),
        ("_CGContextSetLineJoin", cg_context_set_line_join as *const () as usize),
        ("_CGContextSetMiterLimit", cg_context_set_miter_limit as *const () as usize),
        ("_CGContextSetLineDash", cg_context_set_line_dash as *const () as usize),
        ("_CGContextSetFlatness", cg_context_set_flatness as *const () as usize),
        ("_CGContextSetShadow", cg_context_set_shadow as *const () as usize),
        ("_CGContextEOClip", cg_context_eo_clip as *const () as usize),
        ("_CGContextEOFillPath", cg_context_eo_fill_path as *const () as usize),
        ("_CGContextSetShadowWithColor", cg_context_set_shadow_with_color as *const () as usize),
        ("_CGContextBeginTransparencyLayer", cg_context_begin_transparency_layer as *const () as usize),
        ("_CGContextBeginTransparencyLayerWithRect", cg_context_begin_transparency_layer_with_rect as *const () as usize),
        ("_CGContextEndTransparencyLayer", cg_context_end_transparency_layer as *const () as usize),
        ("_CGContextBeginPage", cg_context_begin_page as *const () as usize),
        ("_CGContextEndPage", cg_context_end_page as *const () as usize),
        ("_CGContextClip", cg_context_clip as *const () as usize),
        ("_CGContextResetClip", cg_context_reset_clip as *const () as usize),
        ("_CGContextDrawPath", cg_context_draw_path as *const () as usize),
        ("_CGContextFillEllipseInRect", cg_context_fill_ellipse_in_rect as *const () as usize),
        ("_CGContextDrawConicGradient", cg_context_draw_conic_gradient as *const () as usize),
        ("_CGContextDrawPDFPage", cg_context_draw_pdf_page as *const () as usize),
        ("_CGContextConvertRectToDeviceSpace", cg_context_convert_rect_to_device_space as *const () as usize),
        ("_CGContextGetUserSpaceToDeviceSpaceTransform", cg_context_get_user_space_to_device_space_transform as *const () as usize),
        // CGBitmapContext extended
        ("_CGBitmapContextCreateWithData", cg_bitmap_context_create_with_data as *const () as usize),
        ("_CGBitmapContextGetBitsPerComponent", cg_bitmap_context_get_bits_per_component as *const () as usize),
        ("_CGBitmapContextGetBitsPerPixel", cg_bitmap_context_get_bits_per_pixel as *const () as usize),
        ("_CGBitmapContextGetColorSpace", cg_bitmap_context_get_color_space as *const () as usize),
        ("_CGBitmapContextGetAlphaInfo", cg_bitmap_context_get_alpha_info as *const () as usize),
        ("_CGBitmapContextGetBitmapInfo", cg_bitmap_context_get_bitmap_info as *const () as usize),
        // CGColor, CGColorSpace, CGGradient
        ("_CGColorCreateGenericGray", cg_color_create_generic_gray as *const () as usize),
        ("_CGColorCreateCopyByMatchingToColorSpace", cg_color_create_copy_by_matching_to_color_space as *const () as usize),
        ("_CGColorGetComponents", cg_color_get_components as *const () as usize),
        ("_CGColorGetConstantColor", cg_color_get_constant_color as *const () as usize),
        ("_CGColorGetTypeID", cg_color_get_type_id as *const () as usize),
        ("_CGColorRetain", cg_color_retain as *const () as usize),
        ("_CGColorSpaceCreateICCBased", cg_color_space_create_icc_based as *const () as usize),
        ("_CGColorSpaceCreateIndexed", cg_color_space_create_indexed as *const () as usize),
        ("_CGColorSpaceRetain", cg_color_space_retain as *const () as usize),
        ("_CGColorSpaceSupportsOutput", cg_color_space_supports_output as *const () as usize),
        ("_CGGradientCreateWithColors", cg_gradient_create_with_colors as *const () as usize),
        // CGPath extended
        ("_CGPathAddPath", cg_path_add_path as *const () as usize),
        ("_CGPathApply", cg_path_apply as *const () as usize),
        ("_CGPathApplyWithBlock", cg_path_apply_with_block as *const () as usize),
        ("_CGPathContainsPoint", cg_path_contains_point as *const () as usize),
        ("_CGPathCreateCopyByTransformingPath", cg_path_create_copy_by_transforming_path as *const () as usize),
        ("_CGPathCreateMutableCopy", cg_path_create_mutable_copy as *const () as usize),
        ("_CGPathCreateMutableCopyByTransformingPath", cg_path_create_copy_by_transforming_path as *const () as usize),
        ("_CGPathCreateWithRect", cg_path_create_with_rect as *const () as usize),
        ("_CGPathCreateWithEllipseInRect", cg_path_create_with_ellipse_in_rect as *const () as usize),
        ("_CGPathCreateWithRoundedRect", cg_path_create_with_rounded_rect as *const () as usize),
        ("_CGPathCreateCopyByStrokingPath", cg_path_create_copy_by_stroking_path as *const () as usize),
        ("_CGPathCreateCopyByNormalizing", cg_path_create_copy_by_normalizing as *const () as usize),
        ("_CGPathCreateCopyByIntersectingPath", cg_path_create_copy_by_boolean_op as *const () as usize),
        ("_CGPathCreateCopyBySubtractingPath", cg_path_create_copy_by_boolean_op as *const () as usize),
        ("_CGPathCreateCopyBySymmetricDifferenceOfPath", cg_path_create_copy_by_boolean_op as *const () as usize),
        ("_CGPathCreateCopyByUnioningPath", cg_path_create_copy_by_boolean_op as *const () as usize),
        ("_CGPathEqualToPath", cg_path_equal_to_path as *const () as usize),
        ("_CGPathGetPathBoundingBox", cg_path_get_path_bounding_box as *const () as usize),
        ("_CGPathIsRect", cg_path_is_rect as *const () as usize),
        // CGImage / ImageIO / DataConsumer
        ("_CGImageCreate", cg_image_create as *const () as usize),
        ("_CGImageMaskCreate", cg_image_mask_create as *const () as usize),
        ("_CGImageCreateWithMask", cg_image_create_with_mask as *const () as usize),
        ("_CGImageCreateWithPNGDataProvider", cg_image_create_with_encoded_provider as *const () as usize),
        ("_CGImageCreateWithJPEGDataProvider", cg_image_create_with_encoded_provider as *const () as usize),
        ("_CGImageRetain", cg_image_retain as *const () as usize),
        ("_CGImageGetDataProvider", cg_image_get_data_provider as *const () as usize),
        ("_CGImageGetDecode", cg_image_get_decode as *const () as usize),
        ("_CGImageGetRenderingIntent", cg_image_get_rendering_intent as *const () as usize),
        ("_CGImageGetShouldInterpolate", cg_image_get_should_interpolate as *const () as usize),
        ("_CGImageIsMask", cg_image_is_mask as *const () as usize),
        ("_CGImageSourceCreateThumbnailAtIndex", cg_image_source_create_thumbnail_at_index as *const () as usize),
        ("_CGImageSourceGetPrimaryImageIndex", cg_image_source_get_primary_image_index as *const () as usize),
        ("_CGImageSourceGetType", cg_image_source_get_type as *const () as usize),
        ("_CGDataConsumerCreateWithCFData", cg_data_consumer_create_with_cfdata as *const () as usize),
        ("_CGDataConsumerRelease", cg_data_consumer_release as *const () as usize),
        ("_CGImageDestinationCreateWithData", cg_image_destination_create_with_data as *const () as usize),
        ("_CGImageDestinationCreateWithURL", cg_image_destination_create_with_url as *const () as usize),
        ("_CGImageDestinationAddImage", cg_image_destination_add_image as *const () as usize),
        ("_CGImageDestinationSetProperties", cg_image_destination_set_properties as *const () as usize),
        ("_CGImageDestinationFinalize", cg_image_destination_finalize as *const () as usize),
        // Geometry dicts & helpers
        ("_CGPointEqualToPoint", cg_point_equal_to_point as *const () as usize),
        ("_CGSizeEqualToSize", cg_size_equal_to_size as *const () as usize),
        ("_CGRectIsInfinite", cg_rect_is_infinite as *const () as usize),
        ("_CGRectDivide", cg_rect_divide as *const () as usize),
        ("_CGPointCreateDictionaryRepresentation", cg_point_create_dict_rep as *const () as usize),
        ("_CGSizeCreateDictionaryRepresentation", cg_size_create_dict_rep as *const () as usize),
        ("_CGRectCreateDictionaryRepresentation", cg_rect_create_dict_rep as *const () as usize),
        ("_CGRectMakeWithDictionaryRepresentation", cg_rect_make_with_dict_rep as *const () as usize),
        // CGEvent extended
        ("_CGEventCreateCopy", cg_event_create_copy as *const () as usize),
        ("_CGEventCreateData", cg_event_create_data as *const () as usize),
        ("_CGEventCreateFromData", cg_event_create_from_data as *const () as usize),
        ("_CGEventCreateKeyboardEvent", cg_event_create_keyboard_event as *const () as usize),
        ("_CGEventCreateScrollWheelEvent", cg_event_create_scroll_wheel_event as *const () as usize),
        ("_CGEventCreateNextEvent", cg_event_create_next_event as *const () as usize),
        ("_CGEventGetType", cg_event_get_type as *const () as usize),
        ("_CGEventSetFlags", cg_event_set_flags as *const () as usize),
        ("_CGEventSetIntegerValueField", cg_event_set_integer_value_field as *const () as usize),
        ("_CGEventSetLocation", cg_event_set_location as *const () as usize),
        ("_CGEventSetTimestamp", cg_event_set_timestamp as *const () as usize),
        // Displays, DisplayStream, CGS, WindowList
        ("_CGWarpMouseCursorPosition", cg_warp_mouse_cursor_position as *const () as usize),
        ("_CGGetDisplaysWithPoint", cg_get_displays_with_point as *const () as usize),
        ("_CGDisplayCreateImage", cg_display_create_image as *const () as usize),
        ("_CGDisplayIDToOpenGLDisplayMask", cg_display_id_to_opengl_display_mask as *const () as usize),
        ("_CGDirectDisplayCopyCurrentMetalDevice", cg_direct_display_copy_current_metal_device as *const () as usize),
        ("_CGDisplayStreamCreate", cg_display_stream_create as *const () as usize),
        ("_CGDisplayStreamGetRunLoopSource", cg_display_stream_get_run_loop_source as *const () as usize),
        ("_CGDisplayStreamStart", cg_display_stream_start as *const () as usize),
        ("_CGDisplayStreamStop", cg_display_stream_stop as *const () as usize),
        ("_CGDisplayStreamUpdateGetRects", cg_display_stream_update_get_rects as *const () as usize),
        ("_CGSMainConnectionID", cgs_main_connection_id as *const () as usize),
        ("_CGSDefaultConnection", cgs_main_connection_id as *const () as usize),
        ("__CGSDefaultConnection", cgs_main_connection_id as *const () as usize),
        ("_CGSDefaultConnectionForThread", cgs_main_connection_id as *const () as usize),
        ("__CGSDefaultConnectionForThread", cgs_main_connection_id as *const () as usize),
        ("_CGSGetEventPort", cgs_get_event_port as *const () as usize),
        ("_CGSSetDenyWindowServerConnections", cgs_set_deny_window_server_connections as *const () as usize),
        ("_CGSSetWindowAlpha", cgs_set_window_alpha as *const () as usize),
        ("_CGSSetWindowTransform", cgs_set_window_transform as *const () as usize),
        ("_CGSSetWindowWarp", cgs_set_window_warp as *const () as usize),
        ("_CGWindowListCreateDescriptionFromArray", cg_window_list_create_description_from_array as *const () as usize),
        ("_CGWindowListCreateImage", cg_window_list_create_image as *const () as usize),
        ("_CGWindowListCreateImageFromArray", cg_window_list_create_image_from_array as *const () as usize),
        // IOSurface extended
        ("_IOSurfaceAlignProperty", iosurface_align_property as *const () as usize),
        ("_IOSurfaceGetAllocSize", iosurface_get_alloc_size as *const () as usize),
        ("_IOSurfaceGetBytesPerElement", iosurface_get_bytes_per_element as *const () as usize),
        ("_IOSurfaceGetPixelFormat", iosurface_get_pixel_format as *const () as usize),
        ("_IOSurfaceGetPlaneCount", iosurface_get_plane_count as *const () as usize),
        ("_IOSurfaceGetWidthOfPlane", iosurface_get_width_of_plane as *const () as usize),
        ("_IOSurfaceGetHeightOfPlane", iosurface_get_height_of_plane as *const () as usize),
        ("_IOSurfaceGetBytesPerRowOfPlane", iosurface_get_bytes_per_row_of_plane as *const () as usize),
        ("_IOSurfaceGetBytesPerElementOfPlane", iosurface_get_bytes_per_element_of_plane as *const () as usize),
        ("_IOSurfaceGetBaseAddressOfPlane", iosurface_get_base_address_of_plane as *const () as usize),
        ("_IOSurfaceGetID", iosurface_get_id as *const () as usize),
        ("_IOSurfaceIncrementUseCount", iosurface_increment_use_count as *const () as usize),
        ("_IOSurfaceDecrementUseCount", iosurface_decrement_use_count as *const () as usize),
        ("_IOSurfaceIsInUse", iosurface_is_in_use as *const () as usize),
        ("_IOSurfaceCreateMachPort", iosurface_create_mach_port as *const () as usize),
        ("_IOSurfaceLookupFromMachPort", iosurface_lookup_from_mach_port as *const () as usize),
        ("_IOSurfaceSetPurgeable", iosurface_set_purgeable as *const () as usize),
        ("_IOSurfaceSetValue", iosurface_set_value as *const () as usize),
    ];
    for &(k, v) in entries {
        syms.insert(k, v);
    }
    for (sym, slot) in &cg_const_globals().slots {
        syms.insert(*sym, (slot.as_ref() as *const usize) as usize);
    }
}
