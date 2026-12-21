//! Complete AppKit `NSColor` semantic/system palette (appearance-aware) and component accessors.

use crate::extra_classes::{add_class_method, add_method, current_appearance, reg_class};
use crate::state::{extract_string, store};
use obuntu_abi_foundation::collections::nsarray_from_vec;
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_objc::runtime::{
    class_createInstance, objc_getClass, objc_msgSend, objc_retain, ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::{c_char, c_void};

/// Construct an `NSColor` with RGBA components in `[0.0, 1.0]`.
pub fn make_color(r: f32, g: f32, b: f32, a: f32) -> *mut c_void {
    let cls = objc_getClass(b"NSColor\0".as_ptr() as *const c_char);
    let inst = class_createInstance(cls, 0);
    store()
        .lock()
        .unwrap()
        .colors
        .insert(inst as usize, [r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0), a.clamp(0.0, 1.0)]);
    inst
}

fn color_rgba_for(this: *mut c_void) -> [f32; 4] {
    store()
        .lock()
        .unwrap()
        .colors
        .get(&(this as usize))
        .copied()
        .unwrap_or([0.15, 0.16, 0.18, 1.0])
}

pub(crate) fn is_dark_appearance() -> bool {
    let ap = current_appearance();
    if ap.is_null() {
        return true;
    }
    let name_obj = objc_msgSend(ap, intern_sel("name"), 0, 0, 0, 0);
    let name = extract_string(name_obj);
    if name.is_empty() {
        true
    } else {
        name.contains("Dark")
    }
}

fn make_themed(dark: [f32; 4], light: [f32; 4]) -> *mut c_void {
    let [r, g, b, a] = if is_dark_appearance() { dark } else { light };
    make_color(r, g, b, a)
}

// --- Explicit constructors ---

extern "C" fn color_rgba(
    _cls: *mut c_void,
    _sel: *const c_char,
    r: f64,
    g: f64,
    b: f64,
    a: f64,
) -> *mut c_void {
    let pick = |v: f64, def: f32| {
        if v.is_finite() { v.clamp(0.0, 1.0) as f32 } else { def }
    };
    make_color(pick(r, 1.0), pick(g, 1.0), pick(b, 1.0), pick(a, 1.0))
}

extern "C" fn color_white_alpha(_cls: *mut c_void, _sel: *const c_char, w: f64, a: f64) -> *mut c_void {
    let wf = if w.is_finite() { w.clamp(0.0, 1.0) as f32 } else { 0.5 };
    let af = if a.is_finite() { a.clamp(0.0, 1.0) as f32 } else { 1.0 };
    make_color(wf, wf, wf, af)
}

extern "C" fn color_hsba(
    _cls: *mut c_void,
    _sel: *const c_char,
    h: f64,
    s: f64,
    b: f64,
    a: f64,
) -> *mut c_void {
    let hf = if h.is_finite() { h.rem_euclid(1.0) } else { 0.0 };
    let sf = if s.is_finite() { s.clamp(0.0, 1.0) } else { 0.0 };
    let bf = if b.is_finite() { b.clamp(0.0, 1.0) } else { 0.0 };
    let af = if a.is_finite() { a.clamp(0.0, 1.0) as f32 } else { 1.0 };
    let c = bf * sf;
    let x = c * (1.0 - ((hf * 6.0) % 2.0 - 1.0).abs());
    let m = bf - c;
    let (r1, g1, b1) = match (hf * 6.0).floor() as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    make_color((r1 + m) as f32, (g1 + m) as f32, (b1 + m) as f32, af)
}

extern "C" fn color_with_cg_color(_cls: *mut c_void, _sel: *const c_char, cg: *mut c_void) -> *mut c_void {
    if (cg as usize) > 0x1000 {
        let c = unsafe { &*(cg as *const obuntu_bridge_cg::CGColor) };
        return make_color(c.r, c.g, c.b, c.a);
    }
    make_color(0.0, 0.0, 0.0, 1.0)
}

// --- Basic & semantic control/text/label colors ---

extern "C" fn color_white(_: *mut c_void, _: *const c_char) -> *mut c_void { make_color(1.0, 1.0, 1.0, 1.0) }
extern "C" fn color_black(_: *mut c_void, _: *const c_char) -> *mut c_void { make_color(0.0, 0.0, 0.0, 1.0) }
extern "C" fn color_clear(_: *mut c_void, _: *const c_char) -> *mut c_void { make_color(0.0, 0.0, 0.0, 0.0) }
extern "C" fn color_red(_: *mut c_void, _: *const c_char) -> *mut c_void { make_color(0.92, 0.26, 0.24, 1.0) }
extern "C" fn color_green(_: *mut c_void, _: *const c_char) -> *mut c_void { make_color(0.22, 0.78, 0.42, 1.0) }
extern "C" fn color_blue(_: *mut c_void, _: *const c_char) -> *mut c_void { make_color(0.20, 0.52, 0.98, 1.0) }
extern "C" fn color_gray(_: *mut c_void, _: *const c_char) -> *mut c_void { make_color(0.50, 0.50, 0.50, 1.0) }
extern "C" fn color_dark_gray(_: *mut c_void, _: *const c_char) -> *mut c_void { make_color(0.33, 0.33, 0.33, 1.0) }
extern "C" fn color_light_gray(_: *mut c_void, _: *const c_char) -> *mut c_void { make_color(0.67, 0.67, 0.67, 1.0) }
extern "C" fn color_yellow(_: *mut c_void, _: *const c_char) -> *mut c_void { make_color(1.0, 0.90, 0.10, 1.0) }
extern "C" fn color_orange(_: *mut c_void, _: *const c_char) -> *mut c_void { make_color(1.0, 0.50, 0.0, 1.0) }
extern "C" fn color_purple(_: *mut c_void, _: *const c_char) -> *mut c_void { make_color(0.50, 0.0, 0.50, 1.0) }
extern "C" fn color_brown(_: *mut c_void, _: *const c_char) -> *mut c_void { make_color(0.60, 0.40, 0.20, 1.0) }
extern "C" fn color_cyan(_: *mut c_void, _: *const c_char) -> *mut c_void { make_color(0.0, 1.0, 1.0, 1.0) }
extern "C" fn color_magenta(_: *mut c_void, _: *const c_char) -> *mut c_void { make_color(1.0, 0.0, 1.0, 1.0) }

extern "C" fn color_window_bg(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.12, 0.13, 0.15, 1.0], [0.93, 0.93, 0.93, 1.0])
}
extern "C" fn color_under_page_bg(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.10, 0.11, 0.13, 1.0], [0.89, 0.89, 0.89, 1.0])
}
extern "C" fn color_control_bg(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.12, 0.12, 0.13, 1.0], [1.0, 1.0, 1.0, 1.0])
}
extern "C" fn color_control(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([1.0, 1.0, 1.0, 0.25], [1.0, 1.0, 1.0, 1.0])
}
extern "C" fn color_text_bg(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.12, 0.12, 0.13, 1.0], [1.0, 1.0, 1.0, 1.0])
}
extern "C" fn color_label(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.94, 0.95, 0.98, 0.85], [0.0, 0.0, 0.0, 0.85])
}
extern "C" fn color_secondary_label(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.94, 0.95, 0.98, 0.55], [0.0, 0.0, 0.0, 0.50])
}
extern "C" fn color_tertiary_label(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.94, 0.95, 0.98, 0.25], [0.0, 0.0, 0.0, 0.26])
}
extern "C" fn color_quaternary_label(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.94, 0.95, 0.98, 0.10], [0.0, 0.0, 0.0, 0.10])
}
extern "C" fn color_quinary_label(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.94, 0.95, 0.98, 0.05], [0.0, 0.0, 0.0, 0.05])
}
extern "C" fn color_sys_fill(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([1.0, 1.0, 1.0, 0.10], [0.0, 0.0, 0.0, 0.10])
}
extern "C" fn color_secondary_sys_fill(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([1.0, 1.0, 1.0, 0.08], [0.0, 0.0, 0.0, 0.08])
}
extern "C" fn color_tertiary_sys_fill(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([1.0, 1.0, 1.0, 0.05], [0.0, 0.0, 0.0, 0.05])
}
extern "C" fn color_quaternary_sys_fill(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([1.0, 1.0, 1.0, 0.03], [0.0, 0.0, 0.0, 0.03])
}
extern "C" fn color_quinary_sys_fill(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([1.0, 1.0, 1.0, 0.015], [0.0, 0.0, 0.0, 0.015])
}
extern "C" fn color_text(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([1.0, 1.0, 1.0, 1.0], [0.0, 0.0, 0.0, 1.0])
}
extern "C" fn color_placeholder_text(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([1.0, 1.0, 1.0, 0.25], [0.0, 0.0, 0.0, 0.25])
}
extern "C" fn color_control_text(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([1.0, 1.0, 1.0, 0.85], [0.0, 0.0, 0.0, 0.85])
}
extern "C" fn color_disabled_control_text(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([1.0, 1.0, 1.0, 0.25], [0.0, 0.0, 0.0, 0.25])
}
extern "C" fn color_selected_control_text(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([1.0, 1.0, 1.0, 1.0], [0.0, 0.0, 0.0, 0.85])
}
extern "C" fn color_alternate_selected_control_text(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_color(1.0, 1.0, 1.0, 1.0)
}
extern "C" fn color_control_shadow(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.0, 0.0, 0.0, 1.0], [0.56, 0.56, 0.56, 1.0])
}
extern "C" fn color_control_dark_shadow(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_color(0.0, 0.0, 0.0, 1.0)
}
extern "C" fn color_control_light_highlight(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.45, 0.46, 0.48, 1.0], [1.0, 1.0, 1.0, 1.0])
}
extern "C" fn color_window_frame(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.22, 0.23, 0.25, 1.0], [0.67, 0.67, 0.67, 1.0])
}
extern "C" fn color_selected_text(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([1.0, 1.0, 1.0, 1.0], [0.0, 0.0, 0.0, 1.0])
}
extern "C" fn color_selected_text_bg(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.25, 0.39, 0.55, 1.0], [0.70, 0.84, 1.0, 1.0])
}
extern "C" fn color_selected_content_bg(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.0, 0.35, 0.82, 1.0], [0.0, 0.39, 0.88, 1.0])
}
extern "C" fn color_unemphasized_selected_content_bg(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.27, 0.27, 0.27, 1.0], [0.86, 0.86, 0.86, 1.0])
}
extern "C" fn color_unemphasized_selected_text_bg(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.27, 0.27, 0.27, 1.0], [0.86, 0.86, 0.86, 1.0])
}
extern "C" fn color_unemphasized_selected_text(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([1.0, 1.0, 1.0, 1.0], [0.0, 0.0, 0.0, 1.0])
}
extern "C" fn color_accent(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_color(0.18, 0.48, 0.96, 1.0)
}
/// `+colorNamed:`: the colour of that name in the main bundle's asset catalog, or nil.
extern "C" fn color_named(cls: *mut c_void, sel: *const c_char, name: *mut c_void) -> *mut c_void {
    color_named_in(cls, sel, name, std::ptr::null_mut())
}

/// `+colorNamed:bundle:`: the named catalog colour for the current appearance, or nil. A
/// colour that stands for a system colour follows that one.
extern "C" fn color_named_in(cls: *mut c_void, _: *const c_char, name: *mut c_void, bundle: *mut c_void) -> *mut c_void {
    let bundle = if bundle.is_null() {
        let bundles = objc_getClass(c"NSBundle".as_ptr()) as *mut c_void;
        objc_msgSend(bundles, intern_sel("mainBundle"), 0, 0, 0, 0)
    } else {
        bundle
    };
    let name = extract_string(name);
    let Some(c) = crate::image::bundle_catalog(bundle).and_then(|cat| cat.color(&name, is_dark_appearance())) else {
        return std::ptr::null_mut();
    };
    if let Some(system) = &c.system {
        let sel = intern_sel(system);
        if !objc_msgSend(cls, intern_sel("respondsToSelector:"), sel as usize, 0, 0, 0).is_null() {
            return objc_msgSend(cls, sel, 0, 0, 0, 0);
        }
    }
    let [r, g, b, a] = c.rgba;
    make_color(r, g, b, a)
}

extern "C" fn color_selected_control(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.25, 0.39, 0.55, 1.0], [0.70, 0.84, 1.0, 1.0])
}
extern "C" fn color_window_frame_text(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([1.0, 1.0, 1.0, 0.85], [0.0, 0.0, 0.0, 0.85])
}
extern "C" fn color_link(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.25, 0.61, 1.0, 1.0], [0.0, 0.41, 0.85, 1.0])
}
extern "C" fn color_separator(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([1.0, 1.0, 1.0, 0.10], [0.0, 0.0, 0.0, 0.10])
}
extern "C" fn color_grid(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.10, 0.10, 0.10, 1.0], [0.90, 0.90, 0.90, 1.0])
}
extern "C" fn color_header_text(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([1.0, 1.0, 1.0, 1.0], [0.0, 0.0, 0.0, 0.85])
}
extern "C" fn color_header(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.16, 0.17, 0.19, 1.0], [0.95, 0.95, 0.95, 1.0])
}
extern "C" fn color_find_highlight(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_color(1.0, 1.0, 0.0, 1.0)
}
extern "C" fn color_selected_menu_item_text(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_color(1.0, 1.0, 1.0, 1.0)
}
extern "C" fn color_selected_menu_item(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_color(0.0, 0.39, 0.88, 1.0)
}
extern "C" fn color_scroll_bar(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.20, 0.21, 0.23, 1.0], [0.92, 0.92, 0.92, 1.0])
}
extern "C" fn color_knob(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.55, 0.56, 0.58, 1.0], [0.60, 0.60, 0.60, 1.0])
}
extern "C" fn color_selected_knob(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_color(0.18, 0.48, 0.96, 1.0)
}
extern "C" fn color_shadow(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_color(0.0, 0.0, 0.0, 1.0)
}
extern "C" fn color_highlight(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.70, 0.70, 0.70, 1.0], [1.0, 1.0, 1.0, 1.0])
}
extern "C" fn color_scrubber_bg(_: *mut c_void, _: *const c_char) -> *mut c_void {
    make_themed([0.16, 0.17, 0.19, 1.0], [0.90, 0.90, 0.90, 1.0])
}
extern "C" fn color_alternating_bgs(_: *mut c_void, _: *const c_char) -> *mut c_void {
    init_foundation_classes();
    let c0 = make_themed([0.12, 0.12, 0.13, 1.0], [1.0, 1.0, 1.0, 1.0]);
    let c1 = make_themed([1.0, 1.0, 1.0, 0.05], [0.96, 0.96, 0.96, 1.0]);
    nsarray_from_vec(vec![c0, c1])
}

// --- System colors ---

extern "C" fn color_sys_red(_: *mut c_void, _: *const c_char) -> *mut c_void { make_themed([1.0, 0.27, 0.23, 1.0], [1.0, 0.23, 0.19, 1.0]) }
extern "C" fn color_sys_green(_: *mut c_void, _: *const c_char) -> *mut c_void { make_themed([0.19, 0.82, 0.35, 1.0], [0.16, 0.80, 0.25, 1.0]) }
extern "C" fn color_sys_blue(_: *mut c_void, _: *const c_char) -> *mut c_void { make_themed([0.04, 0.52, 1.0, 1.0], [0.0, 0.48, 1.0, 1.0]) }
extern "C" fn color_sys_orange(_: *mut c_void, _: *const c_char) -> *mut c_void { make_themed([1.0, 0.62, 0.04, 1.0], [1.0, 0.58, 0.0, 1.0]) }
extern "C" fn color_sys_yellow(_: *mut c_void, _: *const c_char) -> *mut c_void { make_themed([1.0, 0.84, 0.04, 1.0], [1.0, 0.80, 0.0, 1.0]) }
extern "C" fn color_sys_brown(_: *mut c_void, _: *const c_char) -> *mut c_void { make_themed([0.67, 0.56, 0.41, 1.0], [0.64, 0.52, 0.37, 1.0]) }
extern "C" fn color_sys_pink(_: *mut c_void, _: *const c_char) -> *mut c_void { make_themed([1.0, 0.22, 0.37, 1.0], [1.0, 0.18, 0.33, 1.0]) }
extern "C" fn color_sys_purple(_: *mut c_void, _: *const c_char) -> *mut c_void { make_themed([0.75, 0.35, 0.95, 1.0], [0.69, 0.32, 0.87, 1.0]) }
extern "C" fn color_sys_teal(_: *mut c_void, _: *const c_char) -> *mut c_void { make_themed([0.25, 0.78, 0.88, 1.0], [0.19, 0.69, 0.78, 1.0]) }
extern "C" fn color_sys_indigo(_: *mut c_void, _: *const c_char) -> *mut c_void { make_themed([0.37, 0.36, 0.90, 1.0], [0.35, 0.34, 0.84, 1.0]) }
extern "C" fn color_sys_mint(_: *mut c_void, _: *const c_char) -> *mut c_void { make_themed([0.39, 0.90, 0.89, 1.0], [0.0, 0.78, 0.75, 1.0]) }
extern "C" fn color_sys_cyan(_: *mut c_void, _: *const c_char) -> *mut c_void { make_themed([0.39, 0.82, 1.0, 1.0], [0.20, 0.68, 0.90, 1.0]) }
extern "C" fn color_sys_gray(_: *mut c_void, _: *const c_char) -> *mut c_void { make_themed([0.60, 0.60, 0.62, 1.0], [0.56, 0.56, 0.58, 1.0]) }

extern "C" fn color_with_catalog(
    cls: *mut c_void,
    _sel: *const c_char,
    _catalog: *const c_void,
    name: *const c_void,
) -> *mut c_void {
    let n = extract_string(name);
    match n.as_str() {
        "windowBackgroundColor" => color_window_bg(cls, std::ptr::null()),
        "controlBackgroundColor" => color_control_bg(cls, std::ptr::null()),
        "textBackgroundColor" => color_text_bg(cls, std::ptr::null()),
        "textColor" => color_text(cls, std::ptr::null()),
        "controlTextColor" => color_control_text(cls, std::ptr::null()),
        "disabledControlTextColor" => color_disabled_control_text(cls, std::ptr::null()),
        "selectedTextBackgroundColor" => color_selected_text_bg(cls, std::ptr::null()),
        "selectedContentBackgroundColor" => color_selected_content_bg(cls, std::ptr::null()),
        "labelColor" => color_label(cls, std::ptr::null()),
        _ => color_accent(cls, std::ptr::null()),
    }
}

// --- NSColor instance methods (x86_64 SysV ABI: f64 in xmm0) ---

extern "C" fn color_red_comp(this: *mut c_void, _: *const c_char) -> f64 { color_rgba_for(this)[0] as f64 }
extern "C" fn color_green_comp(this: *mut c_void, _: *const c_char) -> f64 { color_rgba_for(this)[1] as f64 }
extern "C" fn color_blue_comp(this: *mut c_void, _: *const c_char) -> f64 { color_rgba_for(this)[2] as f64 }
extern "C" fn color_alpha_comp(this: *mut c_void, _: *const c_char) -> f64 { color_rgba_for(this)[3] as f64 }
extern "C" fn color_white_comp(this: *mut c_void, _: *const c_char) -> f64 {
    let [r, g, b, _] = color_rgba_for(this);
    0.2126 * (r as f64) + 0.7152 * (g as f64) + 0.0722 * (b as f64)
}
extern "C" fn color_get_white_alpha(this: *mut c_void, _: *const c_char, w_out: *mut f64, a_out: *mut f64) {
    let [r, g, b, a] = color_rgba_for(this);
    if !w_out.is_null() {
        unsafe { *w_out = 0.2126 * (r as f64) + 0.7152 * (g as f64) + 0.0722 * (b as f64); }
    }
    if !a_out.is_null() {
        unsafe { *a_out = a as f64; }
    }
}

extern "C" fn color_with_alpha(this: *mut c_void, _: *const c_char, alpha: f64) -> *mut c_void {
    let [r, g, b, _] = color_rgba_for(this);
    let a = if alpha.is_finite() { alpha.clamp(0.0, 1.0) as f32 } else { 1.0 };
    make_color(r, g, b, a)
}

extern "C" fn color_blended(
    this: *mut c_void,
    _: *const c_char,
    fraction: f64,
    other: *mut c_void,
) -> *mut c_void {
    let a = color_rgba_for(this);
    let b = if other.is_null() { a } else { color_rgba_for(other) };
    let t = if fraction.is_finite() { fraction.clamp(0.0, 1.0) as f32 } else { 0.0 };
    let inv = 1.0 - t;
    make_color(
        a[0] * inv + b[0] * t,
        a[1] * inv + b[1] * t,
        a[2] * inv + b[2] * t,
        a[3] * inv + b[3] * t,
    )
}

extern "C" fn color_highlight_with_level(this: *mut c_void, _: *const c_char, level: f64) -> *mut c_void {
    let [r, g, b, a] = color_rgba_for(this);
    let t = if level.is_finite() { level.clamp(0.0, 1.0) as f32 } else { 0.0 };
    let inv = 1.0 - t;
    make_color(r * inv + t, g * inv + t, b * inv + t, a)
}

extern "C" fn color_shadow_with_level(this: *mut c_void, _: *const c_char, level: f64) -> *mut c_void {
    let [r, g, b, a] = color_rgba_for(this);
    let t = if level.is_finite() { level.clamp(0.0, 1.0) as f32 } else { 0.0 };
    let inv = 1.0 - t;
    make_color(r * inv, g * inv, b * inv, a)
}

extern "C" fn color_self(this: *mut c_void, _: *const c_char, _: usize) -> *mut c_void {
    this
}

extern "C" fn color_copy_with_zone(this: *mut c_void, _: *const c_char, _: *mut c_void) -> *mut c_void {
    objc_retain(this)
}

extern "C" fn color_space(_: *mut c_void, _: *const c_char) -> *mut c_void {
    let cls = objc_getClass(b"NSColorSpace\0".as_ptr() as *const c_char);
    if cls.is_null() {
        return std::ptr::null_mut();
    }
    let cs = objc_msgSend(cls as *mut c_void, intern_sel("sRGBColorSpace"), 0, 0, 0, 0);
    if cs.is_null() { class_createInstance(cls, 0) } else { cs }
}

extern "C" fn color_space_name(_: *mut c_void, _: *const c_char) -> *mut c_void {
    init_foundation_classes();
    nsstring_from_str("NSCalibratedRGBColorSpace")
}

extern "C" fn color_cg_color(this: *mut c_void, _: *const c_char) -> *mut c_void {
    let [r, g, b, a] = color_rgba_for(this);
    obuntu_bridge_cg::cg_color_create_generic_rgb(r as f64, g as f64, b as f64, a as f64)
}

extern "C" fn color_get_rgba(
    this: *mut c_void,
    _: *const c_char,
    r_out: *mut f64,
    g_out: *mut f64,
    b_out: *mut f64,
    a_out: *mut f64,
) {
    let [r, g, b, a] = color_rgba_for(this);
    if !r_out.is_null() { unsafe { *r_out = r as f64; } }
    if !g_out.is_null() { unsafe { *g_out = g as f64; } }
    if !b_out.is_null() { unsafe { *b_out = b as f64; } }
    if !a_out.is_null() { unsafe { *a_out = a as f64; } }
}

/// Register the `NSColor` Objective-C class with full semantic/system palette and component accessors.
pub fn register_color_class(ns_obj: *const ObjcClass) -> *const ObjcClass {
    let color = reg_class("NSColor", ns_obj);

    // Explicit constructors
    add_class_method(color, "colorWithRed:green:blue:alpha:", color_rgba as *const c_void);
    add_class_method(color, "colorWithSRGBRed:green:blue:alpha:", color_rgba as *const c_void);
    add_class_method(color, "colorWithDisplayP3Red:green:blue:alpha:", color_rgba as *const c_void);
    add_class_method(color, "colorWithCalibratedRed:green:blue:alpha:", color_rgba as *const c_void);
    add_class_method(color, "colorWithDeviceRed:green:blue:alpha:", color_rgba as *const c_void);
    add_class_method(color, "colorWithHue:saturation:brightness:alpha:", color_hsba as *const c_void);
    add_class_method(color, "colorWithCalibratedHue:saturation:brightness:alpha:", color_hsba as *const c_void);
    add_class_method(color, "colorWithDeviceHue:saturation:brightness:alpha:", color_hsba as *const c_void);
    add_class_method(color, "colorWithWhite:alpha:", color_white_alpha as *const c_void);
    add_class_method(color, "colorWithCalibratedWhite:alpha:", color_white_alpha as *const c_void);
    add_class_method(color, "colorWithDeviceWhite:alpha:", color_white_alpha as *const c_void);
    add_class_method(color, "colorWithGenericGamma22White:alpha:", color_white_alpha as *const c_void);
    add_class_method(color, "colorWithCGColor:", color_with_cg_color as *const c_void);
    add_class_method(color, "colorWithCatalogName:colorName:", color_with_catalog as *const c_void);
    add_class_method(color, "colorNamed:", color_named as *const c_void);
    add_class_method(color, "colorNamed:bundle:", color_named_in as *const c_void);

    // Basic colors
    add_class_method(color, "whiteColor", color_white as *const c_void);
    add_class_method(color, "blackColor", color_black as *const c_void);
    add_class_method(color, "clearColor", color_clear as *const c_void);
    add_class_method(color, "redColor", color_red as *const c_void);
    add_class_method(color, "greenColor", color_green as *const c_void);
    add_class_method(color, "blueColor", color_blue as *const c_void);
    add_class_method(color, "grayColor", color_gray as *const c_void);
    add_class_method(color, "darkGrayColor", color_dark_gray as *const c_void);
    add_class_method(color, "lightGrayColor", color_light_gray as *const c_void);
    add_class_method(color, "yellowColor", color_yellow as *const c_void);
    add_class_method(color, "orangeColor", color_orange as *const c_void);
    add_class_method(color, "purpleColor", color_purple as *const c_void);
    add_class_method(color, "brownColor", color_brown as *const c_void);
    add_class_method(color, "cyanColor", color_cyan as *const c_void);
    add_class_method(color, "magentaColor", color_magenta as *const c_void);

    // Semantic control / text / label colors
    add_class_method(color, "disabledControlTextColor", color_disabled_control_text as *const c_void);
    add_class_method(color, "controlTextColor", color_control_text as *const c_void);
    add_class_method(color, "selectedControlTextColor", color_selected_control_text as *const c_void);
    add_class_method(color, "alternateSelectedControlTextColor", color_alternate_selected_control_text as *const c_void);
    add_class_method(color, "alternateSelectedControlColor", color_selected_content_bg as *const c_void);
    add_class_method(color, "selectedTextColor", color_selected_text as *const c_void);
    add_class_method(color, "selectedTextBackgroundColor", color_selected_text_bg as *const c_void);
    add_class_method(color, "selectedContentBackgroundColor", color_selected_content_bg as *const c_void);
    add_class_method(color, "unemphasizedSelectedContentBackgroundColor", color_unemphasized_selected_content_bg as *const c_void);
    add_class_method(color, "unemphasizedSelectedTextBackgroundColor", color_unemphasized_selected_text_bg as *const c_void);
    add_class_method(color, "unemphasizedSelectedTextColor", color_unemphasized_selected_text as *const c_void);
    add_class_method(color, "controlAccentColor", color_accent as *const c_void);
    add_class_method(color, "keyboardFocusIndicatorColor", color_accent as *const c_void);
    add_class_method(color, "controlBackgroundColor", color_control_bg as *const c_void);
    add_class_method(color, "controlColor", color_control as *const c_void);
    add_class_method(color, "controlShadowColor", color_control_shadow as *const c_void);
    add_class_method(color, "controlDarkShadowColor", color_control_dark_shadow as *const c_void);
    add_class_method(color, "controlLightHighlightColor", color_control_light_highlight as *const c_void);
    add_class_method(color, "controlHighlightColor", color_highlight as *const c_void);
    add_class_method(color, "selectedControlColor", color_selected_control as *const c_void);
    add_class_method(color, "windowBackgroundColor", color_window_bg as *const c_void);
    add_class_method(color, "windowFrameColor", color_window_frame as *const c_void);
    add_class_method(color, "windowFrameTextColor", color_window_frame_text as *const c_void);
    add_class_method(color, "underPageBackgroundColor", color_under_page_bg as *const c_void);
    add_class_method(color, "textBackgroundColor", color_text_bg as *const c_void);
    add_class_method(color, "textColor", color_text as *const c_void);
    add_class_method(color, "textInsertionPointColor", color_accent as *const c_void);
    add_class_method(color, "placeholderTextColor", color_placeholder_text as *const c_void);
    add_class_method(color, "labelColor", color_label as *const c_void);
    add_class_method(color, "secondaryLabelColor", color_secondary_label as *const c_void);
    add_class_method(color, "tertiaryLabelColor", color_tertiary_label as *const c_void);
    add_class_method(color, "quaternaryLabelColor", color_quaternary_label as *const c_void);
    add_class_method(color, "quinaryLabelColor", color_quinary_label as *const c_void);
    add_class_method(color, "systemFillColor", color_sys_fill as *const c_void);
    add_class_method(color, "secondarySystemFillColor", color_secondary_sys_fill as *const c_void);
    add_class_method(color, "tertiarySystemFillColor", color_tertiary_sys_fill as *const c_void);
    add_class_method(color, "quaternarySystemFillColor", color_quaternary_sys_fill as *const c_void);
    add_class_method(color, "quinarySystemFillColor", color_quinary_sys_fill as *const c_void);
    add_class_method(color, "linkColor", color_link as *const c_void);
    add_class_method(color, "separatorColor", color_separator as *const c_void);
    add_class_method(color, "gridColor", color_grid as *const c_void);
    add_class_method(color, "headerTextColor", color_header_text as *const c_void);
    add_class_method(color, "headerColor", color_header as *const c_void);
    add_class_method(color, "findHighlightColor", color_find_highlight as *const c_void);
    add_class_method(color, "selectedMenuItemTextColor", color_selected_menu_item_text as *const c_void);
    add_class_method(color, "selectedMenuItemColor", color_selected_menu_item as *const c_void);
    add_class_method(color, "scrollBarColor", color_scroll_bar as *const c_void);
    add_class_method(color, "knobColor", color_knob as *const c_void);
    add_class_method(color, "selectedKnobColor", color_selected_knob as *const c_void);
    add_class_method(color, "shadowColor", color_shadow as *const c_void);
    add_class_method(color, "highlightColor", color_highlight as *const c_void);
    add_class_method(color, "scrubberTexturedBackgroundColor", color_scrubber_bg as *const c_void);
    add_class_method(color, "alternatingContentBackgroundColors", color_alternating_bgs as *const c_void);
    add_class_method(color, "controlAlternatingRowBackgroundColors", color_alternating_bgs as *const c_void);

    // System palette colors
    add_class_method(color, "systemRedColor", color_sys_red as *const c_void);
    add_class_method(color, "systemGreenColor", color_sys_green as *const c_void);
    add_class_method(color, "systemBlueColor", color_sys_blue as *const c_void);
    add_class_method(color, "systemOrangeColor", color_sys_orange as *const c_void);
    add_class_method(color, "systemYellowColor", color_sys_yellow as *const c_void);
    add_class_method(color, "systemBrownColor", color_sys_brown as *const c_void);
    add_class_method(color, "systemPinkColor", color_sys_pink as *const c_void);
    add_class_method(color, "systemPurpleColor", color_sys_purple as *const c_void);
    add_class_method(color, "systemTealColor", color_sys_teal as *const c_void);
    add_class_method(color, "systemIndigoColor", color_sys_indigo as *const c_void);
    add_class_method(color, "systemMintColor", color_sys_mint as *const c_void);
    add_class_method(color, "systemCyanColor", color_sys_cyan as *const c_void);
    add_class_method(color, "systemGrayColor", color_sys_gray as *const c_void);

    // Instance methods
    add_method(color, "redComponent", color_red_comp as *const c_void);
    add_method(color, "greenComponent", color_green_comp as *const c_void);
    add_method(color, "blueComponent", color_blue_comp as *const c_void);
    add_method(color, "alphaComponent", color_alpha_comp as *const c_void);
    add_method(color, "whiteComponent", color_white_comp as *const c_void);
    add_method(color, "colorWithAlphaComponent:", color_with_alpha as *const c_void);
    add_method(color, "blendedColorWithFraction:ofColor:", color_blended as *const c_void);
    add_method(color, "highlightWithLevel:", color_highlight_with_level as *const c_void);
    add_method(color, "shadowWithLevel:", color_shadow_with_level as *const c_void);
    add_method(color, "colorUsingType:", color_self as *const c_void);
    add_method(color, "colorUsingColorSpace:", color_self as *const c_void);
    add_method(color, "colorUsingColorSpaceName:", color_self as *const c_void);
    add_method(color, "colorSpace", color_space as *const c_void);
    add_method(color, "colorSpaceName", color_space_name as *const c_void);
    add_method(color, "CGColor", color_cg_color as *const c_void);
    add_method(color, "getRed:green:blue:alpha:", color_get_rgba as *const c_void);
    add_method(color, "getWhite:alpha:", color_get_white_alpha as *const c_void);
    add_method(color, "copyWithZone:", color_copy_with_zone as *const c_void);

    color
}
