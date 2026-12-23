//! Linux-native CoreGraphics (`CGContext`, `CGPath`, Displays), CoreText (`CTFont`/`CTLine`
//! via FreeType+HarfBuzz), CoreVideo (`CVDisplayLink`/`CVPixelBuffer`/`CADisplayLink`),
//! and QuartzCore (`CATransform3D`, CoreAnimation physics, `CALayer` hierarchy) bridge crate.

pub mod ca_animation;
pub mod ca_context;
pub mod ca_layers;
mod ca_more;
pub mod ca_show;
pub mod ca_transform;
pub mod cg_colorspace;
pub mod cg_drawing;
pub mod cg_extra;
pub mod cg_path;
pub mod cg_pdf;
mod blend;
pub mod context;
pub mod glyphs;
pub mod input_state;
pub mod pixel_format;
pub mod raster;
pub mod ct_font;
pub mod cv_display;
pub mod image_decode;
pub mod layer;
pub mod text;
pub mod typeset;
pub mod types;

#[cfg(test)]
mod tests_ext;

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};

pub use ca_animation::{
    AnimValue, CAAnimation, CAAnimationGroup, CABasicAnimation, CACurrentMediaTime,
    CAKeyframeAnimation, CAMediaTimingFunction, CASpringAnimation, CATransaction,
};
pub use ca_context::{any_remote_ca_context_updated, publish_all_ca_contexts};
pub use ca_layers::{
    composite_objc_layer, fit_view_layer, init_quartzcore_classes, take_layer_tree_dirty, QuartzCoreClasses,
};
pub use ca_transform::{CATransform3D, CATransform3DIdentity};
pub use cg_path::{CGPath, CGPathElement};
pub use context::{CGAffineTransform, CGColor, CGColorSpace, CGContext, CGImage, CGPoint, CGRect, CGSize};
pub use cv_display::{
    make_display_link_for_target, CAFrameRateRange, CVDisplayLink, CVPixelBuffer, CVReturn,
    CVTimeStamp,
};
pub use layer::{CALayer, CAMetalDrawable, CAMetalLayer};
pub use text::{draw_text_in_context, CFAttributedString, CTFont, CTLine};

// --- CoreGraphics C ABI exports ---

pub extern "C" fn cg_bitmap_context_create(
    data: *mut c_void,
    width: usize,
    height: usize,
    bits_per_component: usize,
    bytes_per_row: usize,
    space: *const c_void,
    bitmap_info: u32,
) -> *mut c_void {
    let components = if space as usize > 0x1000 { unsafe { (*(space as *const CGColorSpace)).components } } else { 0 };
    let format = pixel_format::PixelFormat::from_bitmap_info(bits_per_component, components as usize, bitmap_info);
    let ctx = format.filter(|_| width > 0 && height > 0).and_then(|f| unsafe { CGContext::bitmap(data as *mut u8, width as u32, height as u32, bytes_per_row, f) });
    match ctx {
        Some(mut ctx) => {
            ctx.bitmap_info = bitmap_info;
            Box::into_raw(Box::new(ctx)) as *mut c_void
        }
        None => {
            eprintln!("[obuntu-mac-aot] CGBitmapContextCreate: unsupported format: {bits_per_component} bits, {components} components, {bytes_per_row} bytes per row, info {bitmap_info:#x}");
            std::ptr::null_mut()
        }
    }
}

pub extern "C" fn cg_bitmap_context_get_data(ctx: *mut c_void) -> *mut c_void {
    if ctx.is_null() { return std::ptr::null_mut(); }
    unsafe { (*(ctx as *mut CGContext)).data_ptr() as *mut c_void }
}

pub extern "C" fn cg_bitmap_context_get_width(ctx: *const c_void) -> usize {
    if ctx.is_null() { 0 } else { unsafe { (*(ctx as *const CGContext)).width as usize } }
}

pub extern "C" fn cg_bitmap_context_get_height(ctx: *const c_void) -> usize {
    if ctx.is_null() { 0 } else { unsafe { (*(ctx as *const CGContext)).height as usize } }
}

pub extern "C" fn cg_bitmap_context_get_bytes_per_row(ctx: *const c_void) -> usize {
    if ctx.is_null() { 0 } else { unsafe { (*(ctx as *const CGContext)).bytes_per_row } }
}

pub extern "C" fn cg_bitmap_context_create_image(ctx: *const c_void) -> *mut c_void {
    if ctx.is_null() { return std::ptr::null_mut(); }
    let img = unsafe { (*(ctx as *const CGContext)).to_image() };
    Box::into_raw(Box::new(img)) as *mut c_void
}

pub extern "C" fn cg_context_set_rgb_fill_color(ctx: *mut c_void, r: f64, g: f64, b: f64, a: f64) {
    if !ctx.is_null() {
        unsafe { (*(ctx as *mut CGContext)).set_rgb_fill_color(r as f32, g as f32, b as f32, a as f32); }
    }
}

pub extern "C" fn cg_context_set_rgb_stroke_color(ctx: *mut c_void, r: f64, g: f64, b: f64, a: f64) {
    if !ctx.is_null() {
        unsafe { (*(ctx as *mut CGContext)).set_rgb_stroke_color(r as f32, g as f32, b as f32, a as f32); }
    }
}

pub extern "C" fn cg_context_set_line_width(ctx: *mut c_void, w: f64) {
    if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).set_line_width(w); } }
}

pub extern "C" fn cg_context_set_alpha(ctx: *mut c_void, a: f64) {
    if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).set_alpha(a as f32); } }
}

pub extern "C" fn cg_context_fill_rect(ctx: *mut c_void, rect: CGRect) {
    if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).fill_rect(rect); } }
}

pub extern "C" fn cg_context_stroke_rect(ctx: *mut c_void, rect: CGRect) {
    if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).stroke_rect(rect); } }
}

pub extern "C" fn cg_context_clear_rect(ctx: *mut c_void, rect: CGRect) {
    if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).clear_rect(rect); } }
}

pub extern "C" fn cg_context_begin_path(ctx: *mut c_void) { if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).begin_path(); } } }
pub extern "C" fn cg_context_move_to_point(ctx: *mut c_void, x: f64, y: f64) { if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).move_to(x, y); } } }
pub extern "C" fn cg_context_add_line_to_point(ctx: *mut c_void, x: f64, y: f64) { if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).add_line_to(x, y); } } }
pub extern "C" fn cg_context_close_path(ctx: *mut c_void) { if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).close_path(); } } }
pub extern "C" fn cg_context_stroke_path(ctx: *mut c_void) { if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).stroke_path(); } } }
pub extern "C" fn cg_context_fill_path(ctx: *mut c_void) { if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).fill_path(); } } }
pub extern "C" fn cg_context_save_gstate(ctx: *mut c_void) { if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).save_gstate(); } } }
pub extern "C" fn cg_context_restore_gstate(ctx: *mut c_void) { if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).restore_gstate(); } } }
pub extern "C" fn cg_context_translate_ctm(ctx: *mut c_void, tx: f64, ty: f64) { if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).translate_ctm(tx, ty); } } }
pub extern "C" fn cg_context_scale_ctm(ctx: *mut c_void, sx: f64, sy: f64) { if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).scale_ctm(sx, sy); } } }
pub extern "C" fn cg_context_clip_to_rect(ctx: *mut c_void, rect: CGRect) { if !ctx.is_null() { unsafe { (*(ctx as *mut CGContext)).clip_to_rect(rect); } } }

pub extern "C" fn cg_context_draw_image(ctx: *mut c_void, rect: CGRect, img: *const c_void) {
    if !ctx.is_null() && !img.is_null() {
        unsafe { (*(ctx as *mut CGContext)).draw_image_from_foot(rect, &*(img as *const CGImage)); }
    }
}

pub extern "C" fn cg_context_set_text_position(ctx: *mut c_void, x: f64, y: f64) {
    if !ctx.is_null() {
        let c = unsafe { &mut *(ctx as *mut CGContext) };
        c.text_x = x;
        c.text_y = y;
    }
}

pub extern "C" fn cg_context_flush(_ctx: *mut c_void) {
    obuntu_telemetry::global().record_frame_ns(0);
}

pub extern "C" fn cg_context_release(ctx: *mut c_void) {
    if !ctx.is_null() { drop(unsafe { Box::from_raw(ctx as *mut CGContext) }); }
}

pub extern "C" fn cg_color_space_create_device_rgb() -> *mut c_void {
    Box::into_raw(Box::new(CGColorSpace { name: "kCGColorSpaceDeviceRGB".into(), components: 3 })) as *mut c_void
}

pub extern "C" fn cg_color_space_release(space: *mut c_void) {
    if cg_drawing::should_drop_ptr(space) {
        cg_colorspace::remove_custom_icc(space as usize);
        drop(unsafe { Box::from_raw(space as *mut CGColorSpace) });
    }
}

pub extern "C" fn cg_color_create_generic_rgb(r: f64, g: f64, b: f64, a: f64) -> *mut c_void {
    Box::into_raw(Box::new(CGColor { r: r as f32, g: g as f32, b: b as f32, a: a as f32 })) as *mut c_void
}

pub extern "C" fn cg_color_get_alpha(color: *const c_void) -> f64 {
    if (color as usize) > 0x1000 {
        unsafe { (&*(color as *const CGColor)).a as f64 }
    } else {
        1.0
    }
}

pub extern "C" fn cg_color_get_num_components(color: *const c_void) -> usize {
    if (color as usize) <= 0x1000 { 0 } else { 4 }
}

pub extern "C" fn cg_color_release(color: *mut c_void) {
    if cg_drawing::should_drop_ptr(color) {
        drop(unsafe { Box::from_raw(color as *mut CGColor) });
    }
}

pub extern "C" fn cg_image_get_width(img: *const c_void) -> usize {
    if img.is_null() { 0 } else { unsafe { (*(img as *const CGImage)).width as usize } }
}

pub extern "C" fn cg_image_get_height(img: *const c_void) -> usize {
    if img.is_null() { 0 } else { unsafe { (*(img as *const CGImage)).height as usize } }
}

pub extern "C" fn cg_image_release(img: *mut c_void) {
    if cg_drawing::should_drop_ptr(img) {
        drop(unsafe { Box::from_raw(img as *mut CGImage) });
    }
}

use obuntu_bridge_wayland::{displays, main_display, Display};

pub extern "C" fn cg_main_display_id() -> u32 {
    main_display().id
}

/// The display with an id, if there is one.
fn display(id: u32) -> Option<Display> {
    displays().into_iter().find(|d| d.id == id)
}

pub extern "C" fn cg_display_pixels_wide(id: u32) -> usize {
    display(id).map_or(0, |d| d.width as usize)
}
pub extern "C" fn cg_display_pixels_high(id: u32) -> usize {
    display(id).map_or(0, |d| d.height as usize)
}
pub extern "C" fn cg_display_bounds(id: u32) -> CGRect {
    display(id).map_or(CGRect::new(0.0, 0.0, 0.0, 0.0), |d| CGRect::new(d.x as f64, d.y as f64, d.width as f64, d.height as f64))
}
/// `CGGetActiveDisplayList` / `CGGetOnlineDisplayList`: up to `max` ids, main display
/// first; without a list, how many there are.
pub extern "C" fn cg_get_online_display_list(max: u32, list: *mut u32, count: *mut u32) -> i32 {
    let all = displays();
    let n = if list.is_null() { all.len() } else { all.len().min(max as usize) };
    if !list.is_null() {
        for (i, d) in all.iter().take(n).enumerate() {
            unsafe { *list.add(i) = d.id };
        }
    }
    if !count.is_null() {
        unsafe { *count = n as u32 };
    }
    0
}
/// Millimetres; as Apple does, assumes 72 dots to the inch when the display does not say.
pub extern "C" fn cg_display_screen_size(id: u32) -> CGSize {
    let Some(d) = display(id) else { return CGSize { width: 0.0, height: 0.0 } };
    let mm = |known: u32, points: u32| if known > 0 { known as f64 } else { points as f64 / 72.0 * 25.4 };
    CGSize { width: mm(d.mm.0, d.width), height: mm(d.mm.1, d.height) }
}

/// A `CGDisplayMode`: a display as it was set when the mode was copied.
pub struct DisplayMode {
    references: std::sync::atomic::AtomicUsize,
    display: Display,
}

pub extern "C" fn cg_display_copy_mode(id: u32) -> *mut c_void {
    let Some(display) = display(id) else { return std::ptr::null_mut() };
    Box::into_raw(Box::new(DisplayMode { references: 1.into(), display })) as *mut c_void
}
fn mode<T: Default>(m: *const c_void, get: impl FnOnce(&Display) -> T) -> T {
    if m.is_null() { T::default() } else { get(unsafe { &(*(m as *const DisplayMode)).display }) }
}
pub extern "C" fn cg_display_mode_width(m: *const c_void) -> usize { mode(m, |d| d.width as usize) }
pub extern "C" fn cg_display_mode_height(m: *const c_void) -> usize { mode(m, |d| d.height as usize) }
pub extern "C" fn cg_display_mode_pixel_width(m: *const c_void) -> usize { mode(m, |d| (d.width * d.backing_scale()) as usize) }
pub extern "C" fn cg_display_mode_pixel_height(m: *const c_void) -> usize { mode(m, |d| (d.height * d.backing_scale()) as usize) }
pub extern "C" fn cg_display_mode_refresh(m: *const c_void) -> f64 { mode(m, |d| d.refresh_hz) }
pub extern "C" fn cg_display_mode_retain(m: *mut c_void) -> *mut c_void {
    if !m.is_null() {
        unsafe { (*(m as *const DisplayMode)).references.fetch_add(1, std::sync::atomic::Ordering::Relaxed) };
    }
    m
}
pub extern "C" fn cg_display_mode_release(m: *mut c_void) {
    if !m.is_null() && unsafe { (*(m as *const DisplayMode)).references.fetch_sub(1, std::sync::atomic::Ordering::AcqRel) } == 1 {
        drop(unsafe { Box::from_raw(m as *mut DisplayMode) });
    }
}
pub extern "C" fn cg_display_is_built_in(id: u32) -> u32 { display(id).is_some_and(|d| d.is_built_in()) as u32 }
pub extern "C" fn cg_display_exists(id: u32) -> u32 { display(id).is_some() as u32 }
pub extern "C" fn cg_display_is_main(id: u32) -> u32 { (id == main_display().id) as u32 }
pub extern "C" fn cg_display_true(_d: u32) -> u32 { 1 }
pub extern "C" fn cg_display_false(_d: u32) -> u32 { 0 }
/// `CGWindowLevelForKey`: how high each kind of window sits.
pub extern "C" fn cg_window_level_for_key(key: i32) -> i32 {
    const MINIMUM: i32 = i32::MIN + 1;
    const DESKTOP: i32 = MINIMUM + 20;
    const MAXIMUM: i32 = i32::MAX - 16;
    // By CGWindowLevelKey: base, minimum, desktop, backstop menu, normal, floating, torn-off
    // menu, dock, main menu, status, modal panel, pop-up menu, dragging, screen saver, maximum,
    // overlay, help, utility, desktop icon, cursor, assistive.
    const LEVELS: [i32; 21] = [
        i32::MIN, MINIMUM, DESKTOP, -20, 0, 3, 3, 20, 24, 25, 8, 101, 500, 1000, MAXIMUM, 102, 200, 19, DESKTOP + 20, MAXIMUM - 1, 1500,
    ];
    usize::try_from(key).ok().and_then(|k| LEVELS.get(k)).copied().unwrap_or(0)
}
pub extern "C" fn cg_display_one(_d: u32) -> u32 { 1 }
pub extern "C" fn cg_display_zero(_d: u32) -> u32 { 0 }
pub extern "C" fn cg_display_rotation(_d: u32) -> f64 { 0.0 }
pub extern "C" fn cg_display_copy_colorspace(_d: u32) -> *mut c_void {
    Box::into_raw(Box::new(CGColorSpace { name: "kCGColorSpaceSRGB".into(), components: 3 })) as *mut c_void
}
pub extern "C" fn cg_display_reconfig_noop(_cb: *const c_void, _user: *mut c_void) -> i32 { 0 }
pub extern "C" fn cg_session_copy_dict() -> *mut c_void { std::ptr::null_mut() }
pub extern "C" fn cg_color_space_create_with_name(name: *const c_void) -> *mut c_void {
    cg_colorspace::cg_color_space_create_with_name(name)
}
pub extern "C" fn cg_null_1(_a: *const c_void) -> *mut c_void { std::ptr::null_mut() }
pub extern "C" fn cg_color_space_model_rgb(space: *const c_void) -> i32 {
    cg_colorspace::cg_color_space_get_model(space)
}

// --- CoreText C ABI exports ---

pub extern "C" fn ct_font_manager_copy_available_families() -> *mut c_void {
    let arr = obuntu_abi_darwin::cf::cf_array_create_mutable(
        std::ptr::null(),
        0,
        &obuntu_abi_darwin::cf_extra::K_CF_TYPE_ARRAY_CALLBACKS as *const _ as *const c_void,
    );
    let families = [
        b"Helvetica\0".as_slice(),
        b"Helvetica Neue\0".as_slice(),
        b"Arial\0".as_slice(),
        b"SF Pro\0".as_slice(),
        b"DejaVu Sans\0".as_slice(),
        b"Liberation Sans\0".as_slice(),
        b"Ubuntu\0".as_slice(),
        b"Menlo\0".as_slice(),
        b"Courier New\0".as_slice(),
        b"Times New Roman\0".as_slice(),
    ];
    for f in families {
        let s = obuntu_abi_darwin::sysctl::cf_string_create_with_cstr(
            std::ptr::null(),
            f.as_ptr() as *const c_char,
            0x0800_0100,
        );
        obuntu_abi_darwin::cf::cf_array_append_value(arr, s);
    }
    arr
}

pub extern "C" fn ct_font_manager_register_ok(_a: *const c_void, _b: u32, _err: *mut *mut c_void) -> bool {
    if !_err.is_null() { unsafe { *_err = std::ptr::null_mut(); } }
    true
}

pub extern "C" fn ct_font_create_ui(_ui_type: u32, size: f64, _lang: *const c_void) -> *mut c_void {
    let s = if size > 0.0 { size } else { 13.0 };
    Box::into_raw(Box::new(CTFont::new("SF Pro", s))) as *mut c_void
}

fn objc_font_size(font: *const c_void) -> Option<f64> {
    if !obuntu_abi_objc::runtime::is_objc_instance(font) {
        return None;
    }
    let cls = obuntu_abi_objc::runtime::object_getClass(font);
    let sel = obuntu_abi_objc::selector::intern_sel("pointSize");
    let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(cls, sel);
    if imp.is_null() {
        return Some(13.0);
    }
    let f: extern "C" fn(*const c_void, *const c_char) -> f64 = unsafe { std::mem::transmute(imp) };
    let sz = f(font, sel);
    Some(if sz.is_finite() && sz > 0.0 { sz } else { 13.0 })
}

fn objc_font_family(font: *const c_void) -> Option<String> {
    if !obuntu_abi_objc::runtime::is_objc_instance(font) {
        return None;
    }
    let ns = obuntu_abi_objc::runtime::objc_msgSend(
        font as *mut c_void,
        obuntu_abi_objc::selector::intern_sel("familyName"),
        0, 0, 0, 0,
    );
    if ns.is_null() {
        return Some("SF Pro".to_owned());
    }
    let utf8 = obuntu_abi_objc::runtime::objc_msgSend(
        ns,
        obuntu_abi_objc::selector::intern_sel("UTF8String"),
        0, 0, 0, 0,
    ) as *const c_char;
    if utf8.is_null() {
        Some("SF Pro".to_owned())
    } else {
        Some(unsafe { CStr::from_ptr(utf8).to_string_lossy().into_owned() })
    }
}

pub extern "C" fn ct_font_copy_name(font: *const c_void) -> *mut c_void {
    let name = if let Some(fam) = objc_font_family(font) {
        fam
    } else if (font as usize) > 0x1000 {
        unsafe { (&*(font as *const CTFont)).family.clone() }
    } else {
        "Helvetica".to_owned()
    };
    let cs = std::ffi::CString::new(name).unwrap_or_default();
    obuntu_abi_darwin::sysctl::cf_string_create_with_cstr(std::ptr::null(), cs.as_ptr(), 0x0800_0100)
}

pub extern "C" fn ct_font_metric(font: *const c_void) -> f64 {
    if let Some(sz) = objc_font_size(font) {
        sz * 0.8
    } else if (font as usize) > 0x1000 {
        unsafe { (&*(font as *const CTFont)).size_pt * 0.8 }
    } else {
        11.0
    }
}

pub extern "C" fn ct_font_collection_create(_opts: *const c_void) -> *mut c_void {
    Box::into_raw(Box::new(CTFont::new("Helvetica", 14.0))) as *mut c_void
}

pub extern "C" fn ct_font_collection_copy_descriptors(_col: *const c_void) -> *mut c_void {
    obuntu_abi_darwin::cf::cf_array_create_mutable(
        std::ptr::null(),
        0,
        &obuntu_abi_darwin::cf_extra::K_CF_TYPE_ARRAY_CALLBACKS as *const _ as *const c_void,
    )
}

pub extern "C" fn ct_font_descriptor_create(_a: *const c_void, _b: f64) -> *mut c_void {
    Box::into_raw(Box::new(CTFont::new("Helvetica", 14.0))) as *mut c_void
}

pub extern "C" fn ct_font_descriptor_copy_attr(_desc: *const c_void, _attr: *const c_void) -> *mut c_void {
    std::ptr::null_mut()
}

pub extern "C" fn ct_font_descriptor_copy_attrs(_desc: *const c_void) -> *mut c_void {
    obuntu_abi_darwin::cf::cf_dict_create_mutable(
        std::ptr::null(),
        0,
        &obuntu_abi_darwin::cf_extra::K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void,
        &obuntu_abi_darwin::cf_extra::K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as *const c_void,
    )
}

pub extern "C" fn ct_font_create_with_descriptor(_desc: *const c_void, size: f64, _mat: *const c_void) -> *mut c_void {
    let s = if size > 0.0 { size } else { 14.0 };
    Box::into_raw(Box::new(CTFont::new("Helvetica", s))) as *mut c_void
}

pub extern "C" fn ct_font_zero_u32(_font: *const c_void) -> u32 { 0 }
pub extern "C" fn ct_font_units_per_em(_font: *const c_void) -> u32 { 1000 }
pub extern "C" fn ct_font_glyph_count(_font: *const c_void) -> isize { 256 }
pub extern "C" fn ct_font_bbox(_font: *const c_void) -> CGRect { CGRect::new(0.0, -4.0, 14.0, 18.0) }
pub extern "C" fn ct_font_null_2(_a: *const c_void, _b: usize) -> *mut c_void { std::ptr::null_mut() }

pub extern "C" fn ct_font_create_with_name(name: *const c_char, size: f64, _matrix: *const c_void) -> *mut c_void {
    let family = if name.is_null() {
        "sans-serif".to_owned()
    } else if obuntu_abi_objc::runtime::is_objc_instance(name as *const c_void) {
        let utf8 = obuntu_abi_objc::runtime::objc_msgSend(
            name as *mut c_void,
            obuntu_abi_objc::selector::intern_sel("UTF8String"),
            0, 0, 0, 0,
        ) as *const c_char;
        if utf8.is_null() {
            "sans-serif".to_owned()
        } else {
            unsafe { CStr::from_ptr(utf8).to_string_lossy().into_owned() }
        }
    } else {
        unsafe { CStr::from_ptr(name).to_string_lossy().into_owned() }
    };
    Box::into_raw(Box::new(CTFont::new(&family, size))) as *mut c_void
}

pub extern "C" fn ct_font_get_size(font: *const c_void) -> f64 {
    if font.is_null() {
        13.0
    } else if let Some(sz) = objc_font_size(font) {
        sz
    } else {
        let s = unsafe { (*(font as *const CTFont)).size_pt };
        if s.is_finite() && s > 0.0 { s } else { 13.0 }
    }
}

pub extern "C" fn ct_line_create_with_attributed_string(attr: *const c_void) -> *mut c_void {
    let line = if attr.is_null() {
        CTLine::new("", CTFont::new("sans-serif", 14.0), None)
    } else if obuntu_abi_objc::runtime::is_objc_instance(attr) {
        let ns_str = obuntu_abi_objc::runtime::objc_msgSend(
            attr as *mut c_void,
            obuntu_abi_objc::selector::intern_sel("string"),
            0, 0, 0, 0,
        );
        let text = if !ns_str.is_null() {
            let utf8 = obuntu_abi_objc::runtime::objc_msgSend(
                ns_str,
                obuntu_abi_objc::selector::intern_sel("UTF8String"),
                0, 0, 0, 0,
            ) as *const c_char;
            if utf8.is_null() {
                String::new()
            } else {
                unsafe { CStr::from_ptr(utf8).to_string_lossy().into_owned() }
            }
        } else {
            String::new()
        };
        CTLine::new(text, CTFont::new("sans-serif", 14.0), None)
    } else {
        CTLine::from_attributed(unsafe { &*(attr as *const CFAttributedString) })
    };
    Box::into_raw(Box::new(line)) as *mut c_void
}

pub extern "C" fn ct_line_draw(line: *const c_void, ctx: *mut c_void) {
    if !line.is_null() && !ctx.is_null() {
        unsafe { (*(line as *const CTLine)).draw(&mut *(ctx as *mut CGContext)); }
    }
}

pub extern "C" fn ct_line_get_typographic_bounds(
    line: *const c_void,
    ascent: *mut f64,
    descent: *mut f64,
    leading: *mut f64,
) -> f64 {
    if line.is_null() { return 0.0; }
    let l = unsafe { &*(line as *const CTLine) };
    if !ascent.is_null() { unsafe { *ascent = l.font.size_pt * 0.8; } }
    if !descent.is_null() { unsafe { *descent = l.font.size_pt * 0.2; } }
    if !leading.is_null() { unsafe { *leading = 0.0; } }
    l.measure_width()
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, usize)] = &[
        ("_CGBitmapContextCreate", cg_bitmap_context_create as *const () as usize),
        ("_CGBitmapContextGetData", cg_bitmap_context_get_data as *const () as usize),
        ("_CGBitmapContextGetWidth", cg_bitmap_context_get_width as *const () as usize),
        ("_CGBitmapContextGetHeight", cg_bitmap_context_get_height as *const () as usize),
        ("_CGBitmapContextGetBytesPerRow", cg_bitmap_context_get_bytes_per_row as *const () as usize),
        ("_CGBitmapContextCreateImage", cg_bitmap_context_create_image as *const () as usize),
        ("_CGContextSetRGBFillColor", cg_context_set_rgb_fill_color as *const () as usize),
        ("_CGContextSetRGBStrokeColor", cg_context_set_rgb_stroke_color as *const () as usize),
        ("_CGContextSetLineWidth", cg_context_set_line_width as *const () as usize),
        ("_CGContextSetAlpha", cg_context_set_alpha as *const () as usize),
        ("_CGContextFillRect", cg_context_fill_rect as *const () as usize),
        ("_CGContextStrokeRect", cg_context_stroke_rect as *const () as usize),
        ("_CGContextClearRect", cg_context_clear_rect as *const () as usize),
        ("_CGContextBeginPath", cg_context_begin_path as *const () as usize),
        ("_CGContextMoveToPoint", cg_context_move_to_point as *const () as usize),
        ("_CGContextAddLineToPoint", cg_context_add_line_to_point as *const () as usize),
        ("_CGContextClosePath", cg_context_close_path as *const () as usize),
        ("_CGContextStrokePath", cg_context_stroke_path as *const () as usize),
        ("_CGContextFillPath", cg_context_fill_path as *const () as usize),
        ("_CGContextSaveGState", cg_context_save_gstate as *const () as usize),
        ("_CGContextRestoreGState", cg_context_restore_gstate as *const () as usize),
        ("_CGContextTranslateCTM", cg_context_translate_ctm as *const () as usize),
        ("_CGContextScaleCTM", cg_context_scale_ctm as *const () as usize),
        ("_CGContextClipToRect", cg_context_clip_to_rect as *const () as usize),
        ("_CGContextDrawImage", cg_context_draw_image as *const () as usize),
        ("_CGContextSetTextPosition", cg_context_set_text_position as *const () as usize),
        ("_CGContextFlush", cg_context_flush as *const () as usize),
        ("_CGContextRelease", cg_context_release as *const () as usize),
        ("_CGColorSpaceCreateDeviceRGB", cg_color_space_create_device_rgb as *const () as usize),
        ("_CGColorSpaceRelease", cg_color_space_release as *const () as usize),
        ("_CGColorCreateGenericRGB", cg_color_create_generic_rgb as *const () as usize),
        ("_CGColorGetAlpha", cg_color_get_alpha as *const () as usize),
        ("_CGColorGetNumberOfComponents", cg_color_get_num_components as *const () as usize),
        ("_CGColorRelease", cg_color_release as *const () as usize),
        ("_CGImageGetWidth", cg_image_get_width as *const () as usize),
        ("_CGImageGetHeight", cg_image_get_height as *const () as usize),
        ("_CGImageRelease", cg_image_release as *const () as usize),
        ("_CGWindowLevelForKey", cg_window_level_for_key as *const () as usize),
        ("_CGMainDisplayID", cg_main_display_id as *const () as usize),
        ("_CGGetOnlineDisplayList", cg_get_online_display_list as *const () as usize),
        ("_CGGetActiveDisplayList", cg_get_online_display_list as *const () as usize),
        ("_CGDisplayPixelsWide", cg_display_pixels_wide as *const () as usize),
        ("_CGDisplayPixelsHigh", cg_display_pixels_high as *const () as usize),
        ("_CGDisplayBounds", cg_display_bounds as *const () as usize),
        ("_CGDisplayScreenSize", cg_display_screen_size as *const () as usize),
        ("_CGDisplayCopyDisplayMode", cg_display_copy_mode as *const () as usize),
        ("_CGDisplayModeGetWidth", cg_display_mode_width as *const () as usize),
        ("_CGDisplayModeGetHeight", cg_display_mode_height as *const () as usize),
        ("_CGDisplayModeGetPixelWidth", cg_display_mode_pixel_width as *const () as usize),
        ("_CGDisplayModeGetPixelHeight", cg_display_mode_pixel_height as *const () as usize),
        ("_CGDisplayModeGetRefreshRate", cg_display_mode_refresh as *const () as usize),
        ("_CGDisplayModeRelease", cg_display_mode_release as *const () as usize),
        ("_CGDisplayModeRetain", cg_display_mode_retain as *const () as usize),
        ("_CGDisplayIsBuiltin", cg_display_is_built_in as *const () as usize),
        ("_CGDisplayIsOnline", cg_display_exists as *const () as usize),
        ("_CGDisplayIsActive", cg_display_exists as *const () as usize),
        ("_CGDisplayIsMain", cg_display_is_main as *const () as usize),
        ("_CGDisplayIsAsleep", cg_display_false as *const () as usize),
        ("_CGDisplayMirrorsDisplay", cg_display_zero as *const () as usize),
        ("_CGDisplayPrimaryDisplay", cg_display_one as *const () as usize),
        ("_CGDisplayIsInMirrorSet", cg_display_false as *const () as usize),
        ("_CGDisplayIsInHWMirrorSet", cg_display_false as *const () as usize),
        ("_CGDisplayUnitNumber", cg_display_zero as *const () as usize),
        ("_CGDisplayUsesOpenGLAcceleration", cg_display_true as *const () as usize),
        ("_CGDisplayUsesForceToGray", cg_display_false as *const () as usize),
        ("_CGDisplayUsesInvertedPolarity", cg_display_false as *const () as usize),
        ("_CGColorSpaceUsesExtendedRange", cg_colorspace::cg_color_space_uses_extended_range as *const () as usize),
        ("_CGColorSpaceIsWideGamutRGB", cg_colorspace::cg_color_space_is_wide_gamut_rgb as *const () as usize),
        ("_CGColorSpaceGetName", cg_colorspace::cg_color_space_get_name as *const () as usize),
        ("_CGColorSpaceCopyPropertyList", cg_colorspace::cg_color_space_copy_property_list as *const () as usize),
        ("_CGDisplayModeCopyPixelEncoding", cg_null_1 as *const () as usize),
        ("_CGWindowListCopyWindowInfo", cg_null_1 as *const () as usize),
        ("_CGDisplayRotation", cg_display_rotation as *const () as usize),
        ("_CGDisplayCopyColorSpace", cg_display_copy_colorspace as *const () as usize),
        ("_CGDisplayRegisterReconfigurationCallback", cg_display_reconfig_noop as *const () as usize),
        ("_CGDisplayRemoveReconfigurationCallback", cg_display_reconfig_noop as *const () as usize),
        ("_CGDisplayVendorNumber", cg_display_one as *const () as usize),
        ("_CGDisplayModelNumber", cg_display_one as *const () as usize),
        ("_CGDisplaySerialNumber", cg_display_one as *const () as usize),
        ("_CGDisplayIOServicePort", cg_display_zero as *const () as usize),
        ("_CGSDefaultConnection", cg_drawing::cgs_main_connection_id as *const () as usize),
        ("__CGSDefaultConnection", cg_drawing::cgs_main_connection_id as *const () as usize),
        ("_CGSDefaultConnectionForThread", cg_drawing::cgs_main_connection_id as *const () as usize),
        ("__CGSDefaultConnectionForThread", cg_drawing::cgs_main_connection_id as *const () as usize),
        ("_CGSMainConnectionID", cg_drawing::cgs_main_connection_id as *const () as usize),
        ("_CGSessionCopyCurrentDictionary", cg_session_copy_dict as *const () as usize),
        ("_CGColorSpaceCreateWithName", cg_colorspace::cg_color_space_create_with_name as *const () as usize),
        ("_CGColorSpaceCopyICCData", cg_colorspace::cg_color_space_copy_icc_data as *const () as usize),
        ("_CGColorSpaceGetModel", cg_colorspace::cg_color_space_get_model as *const () as usize),
    ];
    for &(k, v) in entries { syms.insert(k, v); }
    syms.extend(input_state::symbols());
    syms.insert("_CTFontCreateWithName", ct_font_create_with_name as *const () as usize);
    syms.insert("_CTFontCreateUIFontForLanguage", ct_font_create_ui as *const () as usize);
    syms.insert("_CTFontCopyFamilyName", ct_font_copy_name as *const () as usize);
    syms.insert("_CTFontCopyPostScriptName", ct_font_copy_name as *const () as usize);
    syms.insert("_CTFontCopyFullName", ct_font_copy_name as *const () as usize);
    syms.insert("_CTFontGetSize", ct_font_get_size as *const () as usize);
    syms.insert("_CTFontGetAscent", ct_font_metric as *const () as usize);
    syms.insert("_CTFontGetDescent", ct_font_metric as *const () as usize);
    syms.insert("_CTFontGetLeading", ct_font_metric as *const () as usize);
    syms.insert("_CTFontManagerCopyAvailableFontFamilyNames", ct_font_manager_copy_available_families as *const () as usize);
    syms.insert("_CTFontManagerCopyAvailablePostScriptNames", ct_font_manager_copy_available_families as *const () as usize);
    syms.insert("_CTFontManagerCopyAvailableFontURLs", ct_font_manager_copy_available_families as *const () as usize);
    syms.insert("_CTFontManagerRegisterFontsForURL", ct_font_manager_register_ok as *const () as usize);
    syms.insert("_CTFontManagerUnregisterFontsForURL", ct_font_manager_register_ok as *const () as usize);
    syms.insert("_CTFontManagerRegisterGraphicsFont", ct_font_manager_register_ok as *const () as usize);
    syms.insert("_CTFontCollectionCreateFromAvailableFonts", ct_font_collection_create as *const () as usize);
    syms.insert("_CTFontCollectionCreateWithFontDescriptors", ct_font_collection_create as *const () as usize);
    syms.insert("_CTFontCollectionCreateMatchingFontDescriptors", ct_font_collection_copy_descriptors as *const () as usize);
    syms.insert("_CTFontCollectionCreateMatchingFontDescriptorsSortedWithCallback", ct_font_collection_copy_descriptors as *const () as usize);
    syms.insert("_CTFontDescriptorCreateWithAttributes", ct_font_descriptor_create as *const () as usize);
    syms.insert("_CTFontDescriptorCreateWithNameAndSize", ct_font_descriptor_create as *const () as usize);
    syms.insert("_CTFontDescriptorCopyAttribute", ct_font_descriptor_copy_attr as *const () as usize);
    syms.insert("_CTFontDescriptorCopyAttributes", ct_font_descriptor_copy_attrs as *const () as usize);
    syms.insert("_CTFontCreateWithFontDescriptor", ct_font_create_with_descriptor as *const () as usize);
    syms.insert("_CTFontCopyFontDescriptor", ct_font_descriptor_create as *const () as usize);
    syms.insert("_CTFontCreateCopyWithAttributes", ct_font_create_with_descriptor as *const () as usize);
    syms.insert("_CTFontCopyTraits", ct_font_descriptor_copy_attrs as *const () as usize);
    syms.insert("_CTFontGetSymbolicTraits", ct_font_zero_u32 as *const () as usize);
    syms.insert("_CTFontCopyTable", ct_font_null_2 as *const () as usize);
    syms.insert("_CTFontCopyAvailableTables", ct_font_collection_copy_descriptors as *const () as usize);
    syms.insert("_CTFontGetGlyphCount", ct_font_glyph_count as *const () as usize);
    syms.insert("_CTFontGetUnitsPerEm", ct_font_units_per_em as *const () as usize);
    syms.insert("_CTFontGetBoundingBox", ct_font_bbox as *const () as usize);
    syms.insert("_CTFontGetXHeight", ct_font_metric as *const () as usize);
    syms.insert("_CTFontGetCapHeight", ct_font_metric as *const () as usize);
    syms.insert("_CTFontGetUnderlinePosition", ct_font_metric as *const () as usize);
    syms.insert("_CTFontGetUnderlineThickness", ct_font_metric as *const () as usize);
    syms.insert("_CTLineCreateWithAttributedString", ct_line_create_with_attributed_string as *const () as usize);
    syms.insert("_CTLineDraw", ct_line_draw as *const () as usize);
    syms.insert("_CTLineGetTypographicBounds", ct_line_get_typographic_bounds as *const () as usize);

    // QuartzCore 3D transforms, animations/timing, ObjC layer/animation classes, CoreVideo, CGPath, Displays & CoreText/CGFont
    ca_transform::register_symbols(syms);
    ca_animation::register_symbols(syms);
    ca_layers::register_symbols(syms);
    ca_context::register_symbols(syms);
    cv_display::register_symbols(syms);
    cg_path::register_symbols(syms);
    cg_extra::register_symbols(syms);
    cg_drawing::register_symbols(syms);
    cg_colorspace::register_symbols(syms);
    cg_pdf::register_symbols(syms);
    ct_font::register_symbols(syms);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cg_context_draws_rects_paths_layers_and_real_coretext_glyphs() {
        let space = cg_color_space_create_device_rgb();
        let ctx_ptr = cg_bitmap_context_create(std::ptr::null_mut(), 256, 128, 8, 256 * 4, space, 1);
        assert!(!ctx_ptr.is_null());
        assert!(!cg_bitmap_context_get_data(ctx_ptr).is_null());

        cg_context_set_rgb_fill_color(ctx_ptr, 0.1, 0.12, 0.16, 1.0);
        cg_context_fill_rect(ctx_ptr, CGRect::new(0.0, 0.0, 256.0, 128.0));

        // Save/restore GState + CTM + path stroke
        cg_context_save_gstate(ctx_ptr);
        cg_context_translate_ctm(ctx_ptr, 10.0, 10.0);
        cg_context_set_rgb_stroke_color(ctx_ptr, 0.2, 0.8, 0.4, 1.0);
        cg_context_set_line_width(ctx_ptr, 2.0);
        cg_context_move_to_point(ctx_ptr, 0.0, 0.0);
        cg_context_add_line_to_point(ctx_ptr, 80.0, 20.0);
        cg_context_stroke_path(ctx_ptr);
        cg_context_restore_gstate(ctx_ptr);

        // Draw crisp FreeType + HarfBuzz CoreText line
        let font = CTFont::new("SF Pro", 22.0);
        let attr = CFAttributedString::new("Obuntu CoreText", font, Some([1.0, 1.0, 1.0, 1.0]));
        let line_ptr = ct_line_create_with_attributed_string(&attr as *const _ as *const c_void);
        let width = ct_line_get_typographic_bounds(line_ptr, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
        assert!(width > 40.0, "CTLine width should reflect real glyph advances, got {width}");
        cg_context_set_text_position(ctx_ptr, 16.0, 72.0);
        ct_line_draw(line_ptr, ctx_ptr);

        // Composite a CALayer with corner radius
        let ctx = unsafe { &mut *(ctx_ptr as *mut CGContext) };
        let mut layer = CALayer::new(CGRect::new(180.0, 12.0, 60.0, 32.0));
        layer.background_color = [0.15, 0.45, 0.95, 1.0];
        layer.corner_radius = 8.0;
        layer.composite(ctx);

        let bright_text_pixels = ctx
            .pixels()
            .chunks_exact(4)
            .filter(|px| px[0] > 200 && px[1] > 200 && px[2] > 200)
            .count();
        assert!(bright_text_pixels > 80, "CoreText must render crisp white pixels, got {bright_text_pixels}");

        drop(unsafe { Box::from_raw(line_ptr as *mut CTLine) });
        cg_context_release(ctx_ptr);
        cg_color_space_release(space);
    }

    #[test]
    fn cg_fill_path_draw_image_and_metal_layer_work() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        assert!(syms.len() >= 160, "expected >= 160 CG/CT/CV/CA symbols, got {}", syms.len());

        let mut ctx = CGContext::new(64, 64);
        ctx.set_rgb_fill_color(1.0, 0.0, 0.0, 1.0);
        ctx.begin_path();
        ctx.move_to(8.0, 8.0);
        ctx.add_line_to(56.0, 8.0);
        ctx.add_line_to(32.0, 56.0);
        ctx.close_path();
        ctx.fill_path();
        let red_px = ctx.pixels().chunks_exact(4).filter(|p| p[0] > 200 && p[3] == 255).count();
        assert!(red_px > 400, "polygon fill must fill triangle interior, got {red_px}");

        let mut ml = CAMetalLayer::new(CGRect::new(0.0, 0.0, 32.0, 32.0));
        let mut d = ml.next_drawable();
        for px in d.rgba.chunks_exact_mut(4) { px.copy_from_slice(&[0, 255, 0, 255]); }
        ml.present_drawable(d);
        ml.layer.composite(&mut ctx);
        let green_px = ctx.pixels().chunks_exact(4).filter(|p| p[1] > 200 && p[0] < 20).count();
        assert!(green_px >= 32 * 32, "CAMetalLayer drawable must composite green pixels");
    }
}
