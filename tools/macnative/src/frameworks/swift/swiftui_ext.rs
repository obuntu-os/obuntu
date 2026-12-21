//! Core SwiftUI value types, controls, property wrappers, and `View` extension
//! modifiers backed by Obuntu's AppKit, CoreGraphics, and Swift runtime.

#![allow(non_snake_case, dead_code)]

use super::abi::{self, rd64, wr64};
use super::swiftui::{
    self, desc_modified_content, evaluate_view, make_box_binding, proto_view,
    register_button_action, store_ui_node, UiNode,
};
use super::{conformance, generic, heap, metadata, stdlib, string_ext};
use crate::frameworks::corefoundation::cf::bridge;
use crate::frameworks::coregraphics;
use crate::frameworks::objc;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

// ---------------------------------------------------------------- Color registry

fn color_rgba_map() -> &'static Mutex<HashMap<u64, (f64, f64, f64, f64)>> {
    static M: OnceLock<Mutex<HashMap<u64, (f64, f64, f64, f64)>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn make_cgcolor(r: f64, g: f64, b: f64, a: f64) -> u64 {
    // SwiftUI.Color is a 1-word Swift reference (`AnyColorBox`), so Swift callers invoke
    // `swift_retain`/`swift_release` on it. Wrap the RGBA/CGColor inside a real Swift heap box!
    let cg = unsafe { coregraphics::cg::color::CGColorCreateGenericRGB(r, g, b, a) } as u64;
    let obj = alloc_immortal_box(cg);
    color_rgba_map().lock().unwrap().insert(obj, (r, g, b, a));
    if cg != 0 {
        color_rgba_map().lock().unwrap().insert(cg, (r, g, b, a));
    }
    obj
}

pub(crate) fn cgcolor_to_rgba(cg: u64) -> Option<(f64, f64, f64, f64)> {
    if cg < 0x1000 {
        return None;
    }
    color_rgba_map().lock().unwrap().get(&cg).copied()
}

fn rgba_from_nscolor(nscol: u64) -> (f64, f64, f64, f64) {
    if nscol < 0x1000 {
        return (0.9, 0.9, 0.92, 1.0);
    }
    let cg = unsafe { objc::msg_send(nscol, "CGColor", &[]) };
    if let Some(rgba) = cgcolor_to_rgba(cg) {
        return rgba;
    }
    let get_f = |sel_name: &str, default: f64| -> f64 {
        let sel = objc::selector(sel_name);
        let imp = objc::find_method_imp(nscol, sel);
        if imp != 0 {
            let f: extern "C" fn(u64, u64) -> f64 = unsafe { std::mem::transmute(imp) };
            let v = f(nscol, sel);
            if v.is_finite() { v } else { default }
        } else {
            default
        }
    };
    (
        get_f("redComponent", 0.9),
        get_f("greenComponent", 0.9),
        get_f("blueComponent", 0.92),
        get_f("alphaComponent", 1.0),
    )
}

extern "C" fn body_color_rgba<const R: u8, const G: u8, const B: u8, const A: u8>(f: &mut abi::Frame) {
    let cg = make_cgcolor(R as f64 / 255.0, G as f64 / 255.0, B as f64 / 255.0, A as f64 / 255.0);
    f.ret1(cg);
}
crate::swift_entry!(obuntu_sui_col_accent, body_color_rgba::<10, 132, 255, 255>);
crate::swift_entry!(obuntu_sui_col_red, body_color_rgba::<255, 69, 58, 255>);
crate::swift_entry!(obuntu_sui_col_blue, body_color_rgba::<10, 132, 255, 255>);
crate::swift_entry!(obuntu_sui_col_green, body_color_rgba::<48, 209, 88, 255>);
crate::swift_entry!(obuntu_sui_col_orange, body_color_rgba::<255, 159, 10, 255>);
crate::swift_entry!(obuntu_sui_col_yellow, body_color_rgba::<255, 214, 10, 255>);
crate::swift_entry!(obuntu_sui_col_pink, body_color_rgba::<255, 55, 95, 255>);
crate::swift_entry!(obuntu_sui_col_purple, body_color_rgba::<191, 90, 242, 255>);
crate::swift_entry!(obuntu_sui_col_gray, body_color_rgba::<142, 142, 147, 255>);
crate::swift_entry!(obuntu_sui_col_black, body_color_rgba::<0, 0, 0, 255>);
crate::swift_entry!(obuntu_sui_col_white, body_color_rgba::<255, 255, 255, 255>);
crate::swift_entry!(obuntu_sui_col_clear, body_color_rgba::<0, 0, 0, 0>);

extern "C" fn body_color_init_rgba(f: &mut abi::Frame) {
    let r = f64::from_bits(f.xmm[0]);
    let g = f64::from_bits(f.xmm[1]);
    let b = f64::from_bits(f.xmm[2]);
    let a = f64::from_bits(f.xmm[3]);
    let cg = make_cgcolor(r, g, b, a);
    f.ret1(cg);
}
crate::swift_entry!(obuntu_sui_col_init_rgba, body_color_init_rgba);

extern "C" fn body_color_init_cg(f: &mut abi::Frame) {
    let cg = f.arg(0);
    let (r, g, b, a) = cgcolor_to_rgba(cg).unwrap_or((0.9, 0.9, 0.92, 1.0));
    f.ret1(make_cgcolor(r, g, b, a));
}
crate::swift_entry!(obuntu_sui_col_init_cg, body_color_init_cg);

extern "C" fn body_color_init_ns(f: &mut abi::Frame) {
    let (r, g, b, a) = rgba_from_nscolor(f.arg(0));
    f.ret1(make_cgcolor(r, g, b, a));
}
crate::swift_entry!(obuntu_sui_col_init_ns, body_color_init_ns);

extern "C" fn body_color_init_named(f: &mut abi::Frame) {
    let a0 = f.arg(0);
    let a1 = f.arg(1);
    let a2 = f.arg(2);
    let is_small = ((a1 >> 60) & 0xf) == 0xe && ((a1 >> 56) & 0xf) <= 15;
    let is_large = (a0 & 0x0000_ffff_ffff_ffff) <= 65536
        && (a1 & 0x00ff_ffff_ffff_ffff) >= 0x10000
        && (a1 & 0x00ff_ffff_ffff_ffff) < 0x0000_7fff_ffff_0000;
    let (name, bundle) = if is_small || is_large {
        (stdlib::string_to_rust(a0, a1), if is_canon_ptr(a2, 7) { a2 } else { 0 })
    } else if is_canon_ptr(a0, 7) {
        // DeveloperToolsSupport.ColorResource passed by address: { name: String (16B), bundle: Bundle (8B) }
        let w0 = rd64(a0);
        let w1 = rd64(a0 + 8);
        let b = rd64(a0 + 16);
        let n = if w0 != 0 || w1 != 0 { stdlib::string_to_rust(w0, w1) } else { String::new() };
        (n, if is_canon_ptr(b, 7) { b } else { 0 })
    } else {
        (String::new(), 0)
    };
    if !name.is_empty() {
        let dark = crate::frameworks::appkit::appearance::is_dark();
        if let Some((r, g, b, a)) = crate::frameworks::appkit::car::load_car_color_in_bundle(&name, bundle, dark) {
            f.ret1(make_cgcolor(r, g, b, a));
            return;
        }
    }
    // Asset-catalog named colors default to transparent when unresolved so native dark-mode
    // window chrome isn't washed out by an opaque light placeholder.
    f.ret1(make_cgcolor(0.0, 0.0, 0.0, 0.0));
}
crate::swift_entry!(obuntu_sui_col_init_named, body_color_init_named);

extern "C" fn body_color_opacity(f: &mut abi::Frame) {
    let alpha = f64::from_bits(f.xmm[0]).clamp(0.0, 1.0);
    let src = if f.arg(0) >= 0x1000 && cgcolor_to_rgba(f.arg(0)).is_some() {
        f.arg(0)
    } else if f.self_ >= 0x1000 {
        f.self_
    } else {
        0
    };
    let (r, g, b, a) = cgcolor_to_rgba(src).unwrap_or((0.9, 0.9, 0.92, 1.0));
    f.ret1(make_cgcolor(r, g, b, a * alpha));
}
crate::swift_entry!(obuntu_sui_col_opacity, body_color_opacity);

// NSColor.init(_ color: SwiftUI.Color)
extern "C" fn body_nscolor_from_sui(f: &mut abi::Frame) {
    let cg = f.arg(0);
    let (r, g, b, a) = cgcolor_to_rgba(cg).unwrap_or((0.9, 0.9, 0.92, 1.0));
    let cls = objc::class_by_name("NSColor");
    let res = if cls != 0 {
        let sel = objc::selector("colorWithSRGBRed:green:blue:alpha:");
        let imp = objc::find_method_imp(cls, sel);
        if imp != 0 {
            let func: extern "C" fn(u64, u64, f64, f64, f64, f64) -> u64 = unsafe { std::mem::transmute(imp) };
            func(cls, sel, r, g, b, a)
        } else {
            unsafe { objc::msg_send(cls, "labelColor", &[]) }
        }
    } else {
        0
    };
    f.ret1(res);
}
crate::swift_entry!(obuntu_sui_nscolor_from_sui, body_nscolor_from_sui);

// ---------------------------------------------------------------- Edge.Set, Axis.Set, UnitPoint, Font, Constants

extern "C" fn body_const_u64<const V: u64>(f: &mut abi::Frame) {
    f.ret1(V);
}
crate::swift_entry!(obuntu_sui_c0, body_const_u64::<0>);
crate::swift_entry!(obuntu_sui_c1, body_const_u64::<1>);
crate::swift_entry!(obuntu_sui_c2, body_const_u64::<2>);
crate::swift_entry!(obuntu_sui_c4, body_const_u64::<4>);
crate::swift_entry!(obuntu_sui_c5, body_const_u64::<5>);
crate::swift_entry!(obuntu_sui_c8, body_const_u64::<8>);
crate::swift_entry!(obuntu_sui_c10, body_const_u64::<10>);
crate::swift_entry!(obuntu_sui_c15, body_const_u64::<15>);

extern "C" fn body_edge_set_from_edge(f: &mut abi::Frame) {
    let edge = f.arg(0) & 3;
    f.ret1(1u64 << edge);
}
crate::swift_entry!(obuntu_sui_edge_from_edge, body_edge_set_from_edge);

extern "C" fn body_edge_set_raw(f: &mut abi::Frame) {
    f.ret1(f.arg(0) & 0xff);
}
crate::swift_entry!(obuntu_sui_edge_raw, body_edge_set_raw);

// UnitPoint: returns (x: f64, y: f64) in xmm0/xmm1
extern "C" fn body_unit_point<const X10: u8, const Y10: u8>(f: &mut abi::Frame) {
    let x = X10 as f64 / 10.0;
    let y = Y10 as f64 / 10.0;
    f.fret[0] = x.to_bits();
    f.fret[1] = y.to_bits();
}
crate::swift_entry!(obuntu_sui_up_center, body_unit_point::<5, 5>);
crate::swift_entry!(obuntu_sui_up_top, body_unit_point::<5, 0>);
crate::swift_entry!(obuntu_sui_up_bottom, body_unit_point::<5, 10>);
crate::swift_entry!(obuntu_sui_up_leading, body_unit_point::<0, 5>);
crate::swift_entry!(obuntu_sui_up_trailing, body_unit_point::<10, 5>);
crate::swift_entry!(obuntu_sui_up_top_leading, body_unit_point::<0, 0>);
crate::swift_entry!(obuntu_sui_up_top_trailing, body_unit_point::<10, 0>);
crate::swift_entry!(obuntu_sui_up_bot_leading, body_unit_point::<0, 10>);
crate::swift_entry!(obuntu_sui_up_bot_trailing, body_unit_point::<10, 10>);

extern "C" fn body_sui_box_destroy(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_sui_box_destroy, body_sui_box_destroy);

// Real Swift heap box for Font / TextStyle / Image so Swift's `swift_retain` and
// `swift_release` on @frozen 1-word SwiftUI boxes are always 100% valid!
fn sui_box_class_md() -> u64 {
    static MD: OnceLock<u64> = OnceLock::new();
    *MD.get_or_init(|| {
        let full = super::arena::alloc(16 + 80, 16);
        wr64(full, crate::entry_addr!(obuntu_sui_box_destroy));
        wr64(full + 8, metadata::builtins().native);
        let md = full + 16;
        wr64(md, 0x1000_0000);
        wr64(md + 32, 2);
        abi::wr32(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING);
        abi::wr32(md + 48, 32);
        md
    })
}

pub(crate) fn alloc_immortal_box(payload: u64) -> u64 {
    let obj = heap::swift_allocObject(sui_box_class_md(), 24, 7);
    // Keep a high retain count so compiled Swift releases never drop our cached metadata.
    for _ in 0..8 {
        heap::swift_retain(obj);
    }
    wr64(obj + 16, payload);
    obj
}

fn font_box_map() -> &'static Mutex<HashMap<u64, u64>> {
    static M: OnceLock<Mutex<HashMap<u64, u64>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn make_font_box(spec: u64) -> u64 {
    let obj = alloc_immortal_box(spec);
    font_box_map().lock().unwrap().insert(obj, spec);
    obj
}

fn font_spec_of(box_obj: u64) -> u64 {
    if box_obj < 0x1000 {
        return 0;
    }
    font_box_map().lock().unwrap().get(&box_obj).copied().unwrap_or(0)
}

#[derive(Clone, Copy)]
struct TextStyle {
    font_size: f64,
    color_rgba: Option<(f64, f64, f64, f64)>,
}

fn text_style_map() -> &'static Mutex<HashMap<u64, TextStyle>> {
    static M: OnceLock<Mutex<HashMap<u64, TextStyle>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn make_text_style(st: TextStyle) -> u64 {
    let obj = alloc_immortal_box(0);
    text_style_map().lock().unwrap().insert(obj, st);
    obj
}

pub(crate) fn text_style_of(obj: u64) -> (f64, Option<(f64, f64, f64, f64)>) {
    if obj < 0x1000 {
        return (13.0, None);
    }
    text_style_map()
        .lock()
        .unwrap()
        .get(&obj)
        .map(|s| (s.font_size, s.color_rgba))
        .unwrap_or((13.0, None))
}

fn image_box_map() -> &'static Mutex<HashMap<u64, UiNode>> {
    static M: OnceLock<Mutex<HashMap<u64, UiNode>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn make_image_box(node: UiNode) -> u64 {
    let obj = alloc_immortal_box(0);
    image_box_map().lock().unwrap().insert(obj, node);
    obj
}

pub(crate) fn image_node_of(obj: u64) -> Option<UiNode> {
    if obj < 0x1000 {
        return None;
    }
    image_box_map().lock().unwrap().get(&obj).cloned()
}

// Font encoded as (size_tenths & 0xffff) | (weight << 16) inside a real Swift heap box
extern "C" fn body_font_preset<const SZ10: u64, const W: u64>(f: &mut abi::Frame) {
    f.ret1(make_font_box((SZ10 & 0xffff) | (W << 16)));
}
crate::swift_entry!(obuntu_sui_font_body, body_font_preset::<130, 0>);
crate::swift_entry!(obuntu_sui_font_headline, body_font_preset::<130, 2>);
crate::swift_entry!(obuntu_sui_font_subheadline, body_font_preset::<110, 0>);
crate::swift_entry!(obuntu_sui_font_title, body_font_preset::<220, 2>);
crate::swift_entry!(obuntu_sui_font_title2, body_font_preset::<170, 2>);
crate::swift_entry!(obuntu_sui_font_title3, body_font_preset::<150, 2>);
crate::swift_entry!(obuntu_sui_font_largetitle, body_font_preset::<260, 2>);
crate::swift_entry!(obuntu_sui_font_callout, body_font_preset::<120, 0>);
crate::swift_entry!(obuntu_sui_font_caption, body_font_preset::<100, 0>);
crate::swift_entry!(obuntu_sui_font_caption2, body_font_preset::<90, 0>);

extern "C" fn body_font_system(f: &mut abi::Frame) {
    let sz = f64::from_bits(f.xmm[0]);
    let sz10 = if sz.is_finite() && sz > 4.0 && sz < 200.0 { (sz * 10.0) as u64 } else { 130 };
    f.ret1(make_font_box((sz10 & 0xffff) | ((f.arg(0) & 0xf) << 16)));
}
crate::swift_entry!(obuntu_sui_font_system, body_font_system);

// Font.system(_ style: TextStyle, design: Design?, weight: Weight?)
extern "C" fn body_font_system_style(f: &mut abi::Frame) {
    let sz10: u64 = match f.arg(0) & 0xff {
        0 => 260, // largeTitle
        1 => 220, // title
        2 => 170, // title2
        3 => 150, // title3
        4 => 130, // headline
        5 => 110, // subheadline
        6 => 130, // body
        7 => 120, // callout
        8 => 100, // footnote
        9 => 100, // caption
        10 => 90, // caption2
        _ => 130,
    };
    f.ret1(make_font_box((sz10 & 0xffff) | ((f.arg(2) & 0xf) << 16)));
}
crate::swift_entry!(obuntu_sui_font_system_style, body_font_system_style);

// Font.custom(_ name: String, size: CGFloat)
extern "C" fn body_font_custom(f: &mut abi::Frame) {
    let sz = f64::from_bits(f.xmm[0]);
    let sz10 = if sz.is_finite() && sz > 4.0 && sz < 200.0 { (sz * 10.0) as u64 } else { 130 };
    f.ret1(make_font_box(sz10 & 0xffff));
}
crate::swift_entry!(obuntu_sui_font_custom, body_font_custom);

// Color(hue:saturation:brightness:opacity:) -> HSB to RGB
extern "C" fn body_color_init_hsb(f: &mut abi::Frame) {
    let h = f64::from_bits(f.xmm[0]).rem_euclid(1.0) * 6.0;
    let s = f64::from_bits(f.xmm[1]).clamp(0.0, 1.0);
    let v = f64::from_bits(f.xmm[2]).clamp(0.0, 1.0);
    let a = f64::from_bits(f.xmm[3]).clamp(0.0, 1.0);
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    f.ret1(make_cgcolor(r + m, g + m, b + m, a));
}
crate::swift_entry!(obuntu_sui_col_init_hsb, body_color_init_hsb);

// Color.mix(with:by:in:)
extern "C" fn body_color_mix(f: &mut abi::Frame) {
    let other = f.arg(0);
    let frac = f64::from_bits(f.xmm[0]).clamp(0.0, 1.0);
    let base = if is_canon_ptr(f.self_, 7) { f.self_ } else { f.arg(1) };
    let (r1, g1, b1, a1) = cgcolor_to_rgba(base).unwrap_or((0.5, 0.5, 0.5, 1.0));
    let (r2, g2, b2, a2) = cgcolor_to_rgba(other).unwrap_or((0.5, 0.5, 0.5, 1.0));
    let t = 1.0 - frac;
    f.ret1(make_cgcolor(r1 * t + r2 * frac, g1 * t + g2 * frac, b1 * t + b2 * frac, a1 * t + a2 * frac));
}
crate::swift_entry!(obuntu_sui_col_mix, body_color_mix);

extern "C" fn body_font_bold(f: &mut abi::Frame) {
    let base = font_spec_of(f.arg(0)).max(font_spec_of(f.self_));
    let sz10 = if (base & 0xffff) != 0 { base & 0xffff } else { 130 };
    f.ret1(make_font_box(sz10 | (2u64 << 16)));
}
crate::swift_entry!(obuntu_sui_font_bold, body_font_bold);

extern "C" fn body_font_weight_mod(f: &mut abi::Frame) {
    let base = font_spec_of(f.arg(1)).max(font_spec_of(f.self_));
    let sz10 = if (base & 0xffff) != 0 { base & 0xffff } else { 130 };
    f.ret1(make_font_box(sz10 | ((f.arg(0) & 0xf) << 16)));
}
crate::swift_entry!(obuntu_sui_font_weight_mod, body_font_weight_mod);

// LocalizedStringKey(stringLiteral: String) -> @frozen 4-word struct (w0, w1, hasFormatting=0, args=0)
extern "C" fn body_lsk_literal(f: &mut abi::Frame) {
    f.ret = [f.arg(0), f.arg(1), 0, 0];
}
crate::swift_entry!(obuntu_sui_lsk_literal, body_lsk_literal);

// ---------------------------------------------------------------- Gradient storage (Gradient / LinearGradient / RadialGradient)

fn gradient_store() -> &'static Mutex<HashMap<u64, Vec<(f64, f64, f64, f64, f64)>>> {
    static M: OnceLock<Mutex<HashMap<u64, Vec<(f64, f64, f64, f64, f64)>>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn gradient_stops_of(box_obj: u64) -> Option<Vec<(f64, f64, f64, f64, f64)>> {
    if !is_canon_ptr(box_obj, 7) {
        return None;
    }
    gradient_store().lock().unwrap().get(&box_obj).cloned()
}

// Gradient.Stop.init(color: Color, location: CGFloat) -> @frozen (rax=color, xmm0=location)
extern "C" fn body_gradient_stop_init(f: &mut abi::Frame) {
    f.ret1(f.arg(0));
    f.fret[0] = f.xmm[0];
}
crate::swift_entry!(obuntu_sui_grad_stop_init, body_gradient_stop_init);

// Gradient.init(stops: [Gradient.Stop]) -> 8B Gradient handle
extern "C" fn body_gradient_stops_init(f: &mut abi::Frame) {
    let arr = f.arg(0);
    let mut stops = Vec::new();
    if is_canon_ptr(arr, 7) {
        let count = (rd64(arr + 16) as usize).min(64);
        let elems = arr + 32;
        for i in 0..count {
            let p = elems + (i as u64) * 16;
            let cg = rd64(p);
            let loc = f64::from_bits(rd64(p + 8));
            let (r, g, b, a) = cgcolor_to_rgba(cg).unwrap_or((1.0, 1.0, 1.0, 0.0));
            let loc = if loc.is_finite() { loc.clamp(0.0, 1.0) } else { i as f64 / count.max(1) as f64 };
            stops.push((r, g, b, a, loc));
        }
    }
    let h = alloc_immortal_box(0);
    gradient_store().lock().unwrap().insert(h, stops);
    f.ret1(h);
}
crate::swift_entry!(obuntu_sui_grad_stops_init, body_gradient_stops_init);

// Gradient.init(colors: [Color]) -> 8B Gradient handle
extern "C" fn body_gradient_colors_init(f: &mut abi::Frame) {
    let arr = f.arg(0);
    let mut stops = Vec::new();
    if is_canon_ptr(arr, 7) {
        let count = (rd64(arr + 16) as usize).min(64);
        let elems = arr + 32;
        for i in 0..count {
            let cg = rd64(elems + (i as u64) * 8);
            let (r, g, b, a) = cgcolor_to_rgba(cg).unwrap_or((1.0, 1.0, 1.0, 0.0));
            let loc = if count <= 1 { 0.0 } else { i as f64 / (count - 1) as f64 };
            stops.push((r, g, b, a, loc));
        }
    }
    let h = alloc_immortal_box(0);
    gradient_store().lock().unwrap().insert(h, stops);
    f.ret1(h);
}
crate::swift_entry!(obuntu_sui_grad_colors_init, body_gradient_colors_init);

// ---------------------------------------------------------------- Text, Image, Button, Label, Inputs

fn looks_like_swift_string(w0: u64, w1: u64) -> bool {
    let small = ((w1 >> 60) & 0xf) == 0xe && ((w1 >> 56) & 0xf) <= 15;
    let hi0 = (w0 >> 60) & 0xf;
    let large = (hi0 == 0xf || hi0 == 0xd || hi0 == 0x8 || hi0 == 0x0)
        && (w0 & 0x0000_ffff_ffff_ffff) > 0
        && (w0 & 0x0000_ffff_ffff_ffff) <= 65536
        && (w1 & 0x00ff_ffff_ffff_ffff) >= 0x10000
        && (w1 & 0x00ff_ffff_ffff_ffff) < 0x0000_7f00_0000_0000;
    small || large
}

fn extract_text_self(f: &abi::Frame, preferred: usize) -> (u64, u64, u64, u64) {
    let candidates = match preferred {
        0 => [0usize, 1, 2],
        1 => [1usize, 0, 2],
        _ => [preferred, 1, 0],
    };
    for &idx in &candidates {
        if looks_like_swift_string(f.arg(idx), f.arg(idx + 1)) {
            return (f.arg(idx), f.arg(idx + 1), f.arg(idx + 2), f.arg(idx + 3));
        }
    }
    if is_canon_ptr(f.self_, 7) && looks_like_swift_string(rd64(f.self_), rd64(f.self_ + 8)) {
        return (rd64(f.self_), rd64(f.self_ + 8), rd64(f.self_ + 16), rd64(f.self_ + 24));
    }
    (f.arg(preferred), f.arg(preferred + 1), f.arg(preferred + 2), f.arg(preferred + 3))
}

// Text.init(_ key: LocalizedStringKey, tableName: String?, bundle: Bundle?, comment: StaticString?)
// Direct 4-register return: (w0, w1, tag=0, mods=0)
extern "C" fn body_text_lsk(f: &mut abi::Frame) {
    let key = if looks_like_swift_string(f.arg(0), f.arg(1)) {
        stdlib::string_to_rust(f.arg(0), f.arg(1))
    } else if is_canon_ptr(f.arg(0), 7) && looks_like_swift_string(rd64(f.arg(0)), rd64(f.arg(0) + 8)) {
        stdlib::string_to_rust(rd64(f.arg(0)), rd64(f.arg(0) + 8))
    } else {
        String::new()
    };
    let (w0, w1) = stdlib::rust_to_string(&key);
    f.ret = [w0, w1, 0, 0];
}
crate::swift_entry!(obuntu_sui_text_lsk, body_text_lsk);

// Text.init(_ attributedContent: AttributedString) -> direct 4-register return
extern "C" fn body_text_attr(f: &mut abi::Frame) {
    let mut s = super::foundation_ext::read_attr_str(f.arg(0));
    if s.is_empty() && looks_like_swift_string(f.arg(0), f.arg(1)) {
        s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    }
    let (w0, w1) = stdlib::rust_to_string(&s);
    f.ret = [w0, w1, 0, 0];
}
crate::swift_entry!(obuntu_sui_text_attr, body_text_attr);

// Text.init(_ image: Image) -> direct 4-register return
extern "C" fn body_text_img(f: &mut abi::Frame) {
    let (w0, w1) = stdlib::rust_to_string("");
    f.ret = [w0, w1, 0, 0];
}
crate::swift_entry!(obuntu_sui_text_img, body_text_img);

// Text.font(_:) -> arg0=font_box, self(w0,w1,tag,mods), returns direct 4-reg Text
extern "C" fn body_text_font(f: &mut abi::Frame) {
    let (w0, w1, tag, old_mods) = extract_text_self(f, 1);
    stdlib::string_retain(w0, w1);
    let spec = font_spec_of(f.arg(0));
    let (old_sz, old_col) = text_style_of(old_mods);
    let new_sz = if (spec & 0xffff) != 0 { (spec & 0xffff) as f64 / 10.0 } else { old_sz };
    let st = make_text_style(TextStyle { font_size: new_sz, color_rgba: old_col });
    f.ret = [w0, w1, tag, st];
}
crate::swift_entry!(obuntu_sui_text_font, body_text_font);

// Text.foregroundColor(_:) -> arg0=cgcolor, self(w0,w1,tag,mods)
extern "C" fn body_text_fg_color(f: &mut abi::Frame) {
    let (w0, w1, tag, old_mods) = extract_text_self(f, 1);
    stdlib::string_retain(w0, w1);
    let (old_sz, old_col) = text_style_of(old_mods);
    let new_col = cgcolor_to_rgba(f.arg(0)).or(old_col);
    let st = make_text_style(TextStyle { font_size: old_sz, color_rgba: new_col });
    f.ret = [w0, w1, tag, st];
}
crate::swift_entry!(obuntu_sui_text_fg_color, body_text_fg_color);

// Text.fontWeight / strikethrough / underline (non-generic modifiers on direct 4-reg Text;
// Font.Weight? may pass value in xmm0 with 0 GPRs before self, placing self at arg(0..4)).
extern "C" fn body_text_mod_1arg(f: &mut abi::Frame) {
    let (w0, w1, tag, mods) = extract_text_self(f, 0);
    stdlib::string_retain(w0, w1);
    if is_canon_ptr(mods, 7) {
        heap::swift_retain(mods);
    }
    f.ret = [w0, w1, tag, mods];
}
crate::swift_entry!(obuntu_sui_text_passthrough, body_text_mod_1arg);

// Text.foregroundStyle<S: ShapeStyle>(_ style: S) -> Text
extern "C" fn body_text_fg_style(f: &mut abi::Frame) {
    let (w0, w1, tag, mods) = extract_text_self(f, 1);
    stdlib::string_retain(w0, w1);
    let style_ptr = f.arg(0);
    let style_cg = if is_canon_ptr(style_ptr, 7) {
        let cand = rd64(style_ptr);
        if cgcolor_to_rgba(cand).is_some() { cand } else if cgcolor_to_rgba(style_ptr).is_some() { style_ptr } else { 0 }
    } else {
        0
    };
    let out_mods = if let Some(rgba) = cgcolor_to_rgba(style_cg) {
        let (old_sz, _) = text_style_of(mods);
        make_text_style(TextStyle { font_size: old_sz, color_rgba: Some(rgba) })
    } else {
        if is_canon_ptr(mods, 7) {
            heap::swift_retain(mods);
        }
        mods
    };
    f.ret = [w0, w1, tag, out_mods];
}
crate::swift_entry!(obuntu_sui_text_fg_style, body_text_fg_style);

// Text.monospacedDigit / bold (0-arg modifiers on direct 4-reg Text)
extern "C" fn body_text_mod_0arg(f: &mut abi::Frame) {
    let (w0, w1, tag, mods) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    stdlib::string_retain(w0, w1);
    if is_canon_ptr(mods, 7) {
        heap::swift_retain(mods);
    }
    f.ret = [w0, w1, tag, mods];
}
crate::swift_entry!(obuntu_sui_text_mod0, body_text_mod_0arg);

// Image(systemName: String) / Image(_ name: String, bundle: Bundle?) -> 1-word direct Swift box
extern "C" fn body_image_named(f: &mut abi::Frame) {
    let name = stdlib::string_to_rust(f.arg(0), f.arg(1));
    f.ret1(make_image_box(UiNode::Image(name)));
}
crate::swift_entry!(obuntu_sui_image_named, body_image_named);

// Image(_ resource: DeveloperToolsSupport.ImageResource)
// Darwin Swift 5.9+: ImageResource is a 24-byte struct { name: String (2 words), bundle: Bundle (1 word) }
// passed directly in (arg0=name.w0, arg1=name.w1, arg2=bundle), or indirectly via ptr if bridged.
extern "C" fn body_image_resource(f: &mut abi::Frame) {
    let a0 = f.arg(0);
    let a1 = f.arg(1);
    let is_small = ((a1 >> 60) & 0xf) == 0xe && ((a1 >> 56) & 0xf) <= 15;
    let is_large = (a0 & 0x0000_ffff_ffff_ffff) <= 65536
        && (a1 & 0x00ff_ffff_ffff_ffff) >= 0x10000
        && (a1 & 0x00ff_ffff_ffff_ffff) < 0x0000_7fff_ffff_0000;
    let name = if is_small || is_large {
        stdlib::string_to_rust(a0, a1)
    } else if is_canon_ptr(a0, 7) {
        let w0 = rd64(a0);
        let w1 = rd64(a0 + 8);
        if w0 != 0 || w1 != 0 {
            stdlib::string_to_rust(w0, w1)
        } else {
            String::new()
        }
    } else {
        String::new()
    };
    if std::env::var_os("OBUNTU_MAC_SUI_TRACE").is_some() {
        eprintln!("obuntu-mac: [sui] Image(resource: {name:?}) a0={a0:#x} a1={a1:#x} a2={:#x}", f.arg(2));
    }
    f.ret1(make_image_box(UiNode::Image(name)));
}
crate::swift_entry!(obuntu_sui_image_resource, body_image_resource);

// Image(nsImage: NSImage) -> 1-word direct Swift box
extern "C" fn body_image_nsimage(f: &mut abi::Frame) {
    f.ret1(make_image_box(UiNode::ImageObj(f.arg(0))));
}
crate::swift_entry!(obuntu_sui_image_nsimage, body_image_nsimage);

// Image modifiers: resizable / renderingMode / interpolation / symbolRenderingMode (direct 1-word return)
extern "C" fn body_image_passthrough(f: &mut abi::Frame) {
    let mut img = 0u64;
    let try_cand = |c: u64| -> u64 {
        if !is_canon_ptr(c, 7) {
            return 0;
        }
        if image_node_of(c).is_some() {
            return c;
        }
        let deref = rd64(c);
        if is_canon_ptr(deref, 7) && image_node_of(deref).is_some() {
            return deref;
        }
        0
    };
    img = try_cand(f.self_);
    if img == 0 {
        for i in 0..6 {
            img = try_cand(f.arg(i));
            if img != 0 {
                break;
            }
        }
    }
    if std::env::var_os("OBUNTU_MAC_SUI_TRACE").is_some() {
        eprintln!(
            "obuntu-mac: [sui] image_passthrough self={:#x} ind={:#x} a0={:#x} a1={:#x} a2={:#x} -> img={img:#x} ({:?})",
            f.self_, f.indirect, f.arg(0), f.arg(1), f.arg(2), image_node_of(img)
        );
    }
    if img == 0 {
        img = make_image_box(UiNode::Image(String::new()));
    }
    f.ret1(img);
}
crate::swift_entry!(obuntu_sui_image_passthrough, body_image_passthrough);

fn extract_node_title(node: &UiNode) -> String {
    match node {
        UiNode::Text { content, .. } if !content.is_empty() => content.clone(),
        UiNode::Button { title, .. } if !title.is_empty() => title.clone(),
        UiNode::Image(name) if !name.is_empty() => match name.as_str() {
            "chevron.backward" | "chevron.left" | "arrow.backward" | "arrow.left" => "←".into(),
            "chevron.forward" | "chevron.right" | "arrow.forward" | "arrow.right" => "→".into(),
            "xmark" | "xmark.circle" | "xmark.circle.fill" => "✕".into(),
            "plus" | "plus.circle" | "plus.circle.fill" => "+".into(),
            "minus" => "−".into(),
            "arrow.up" | "arrow.up.circle" | "arrow.up.circle.fill" => "↑".into(),
            "magnifyingglass" => "Search".into(),
            "gear" | "gearshape" | "gearshape.fill" => "Settings".into(),
            "sidebar.left" | "sidebar.leading" => "☰".into(),
            "square.and.pencil" => "New".into(),
            _ => String::new(),
        },
        UiNode::VStack { children, .. }
        | UiNode::HStack { children, .. }
        | UiNode::ZStack { children, .. } => {
            for c in children {
                let s = extract_node_title(c);
                if !s.is_empty() {
                    return s;
                }
            }
            String::new()
        }
        UiNode::Padded { child, .. }
        | UiNode::Framed { child, .. }
        | UiNode::Background { child, .. }
        | UiNode::Scroll { child } => extract_node_title(child),
        _ => String::new(),
    }
}

fn extract_node_image(node: &UiNode) -> Option<String> {
    match node {
        UiNode::Image(name) if !name.is_empty() => Some(name.clone()),
        UiNode::Button { image_name: Some(name), .. } if !name.is_empty() => Some(name.clone()),
        UiNode::VStack { children, .. }
        | UiNode::HStack { children, .. }
        | UiNode::ZStack { children, .. } => {
            for c in children {
                if let Some(img) = extract_node_image(c) {
                    return Some(img);
                }
            }
            None
        }
        UiNode::Padded { child, .. }
        | UiNode::Framed { child, .. }
        | UiNode::Background { child, .. }
        | UiNode::Scroll { child } => extract_node_image(child),
        _ => None,
    }
}

fn eval_view_closure(cl_fn: u64, cl_ctx: u64, result_ty: u64) -> UiNode {
    if cl_fn < 0x1000 || result_ty < 0x1000 {
        return UiNode::Empty;
    }
    let sz = metadata::size_of(result_ty).max(16);
    let am = metadata::align_mask_of(result_ty).max(7);
    let buf = heap::swift_slowAlloc(sz, am);
    unsafe { std::ptr::write_bytes(buf as *mut u8, 0, sz) };
    let mut sc = abi::SwiftCall { func: cl_fn, self_: cl_ctx, indirect: buf, ..Default::default() };
    abi::invoke(&mut sc);
    // If the closure returned small value directly in ret[0..1] when buf remained 0
    if rd64(buf) == 0 && sc.ret[0] != 0 && sz <= 32 {
        for i in 0..(sz / 8).min(4) {
            wr64(buf + (i * 8) as u64, sc.ret[i]);
        }
    }
    let node = evaluate_view(result_ty, buf, 1);
    metadata::vwt_destroy(result_ty, buf);
    heap::swift_slowDealloc(buf, sz, am);
    node
}

fn extract_node_text(node: &UiNode) -> String {
    match node {
        UiNode::Text { content, .. } if !content.is_empty() => content.clone(),
        UiNode::Button { title, .. } if !title.is_empty() => title.clone(),
        UiNode::VStack { children, .. }
        | UiNode::HStack { children, .. }
        | UiNode::ZStack { children, .. } => {
            for c in children {
                let s = extract_node_text(c);
                if !s.is_empty() {
                    return s;
                }
            }
            String::new()
        }
        UiNode::Padded { child, .. }
        | UiNode::Framed { child, .. }
        | UiNode::Background { child, .. }
        | UiNode::Scroll { child } => extract_node_text(child),
        _ => String::new(),
    }
}

fn extract_node_frame_hint(node: &UiNode) -> (Option<f64>, Option<f64>) {
    match node {
        UiNode::Framed { width, height, child } => {
            let (cw, ch) = extract_node_frame_hint(child);
            (width.or(cw), height.or(ch))
        }
        UiNode::Padded { child, .. }
        | UiNode::Background { child, .. }
        | UiNode::Scroll { child } => extract_node_frame_hint(child),
        UiNode::HStack { children, .. } => {
            if children.iter().any(|c| matches!(c, UiNode::Spacer)) {
                return (Some(f64::INFINITY), None);
            }
            for c in children {
                let h = extract_node_frame_hint(c);
                if h.0.is_some() || h.1.is_some() {
                    return h;
                }
            }
            (None, None)
        }
        UiNode::VStack { children, .. } | UiNode::ZStack { children, .. } => {
            for c in children {
                let h = extract_node_frame_hint(c);
                if h.0.is_some() || h.1.is_some() {
                    return h;
                }
            }
            (None, None)
        }
        _ => (None, None),
    }
}

// Button.init(action: () -> Void, label: () -> Label)
// arg0=act_fn, arg1=act_ctx, arg2=lbl_fn, arg3=lbl_ctx, arg4=Label_md, arg5=Label:View wt
extern "C" fn body_button_action_label(f: &mut abi::Frame) {
    let act_fn = f.arg(0);
    let act_ctx = f.arg(1);
    let lbl_fn = f.arg(2);
    let lbl_ctx = f.arg(3);
    let lbl_md = f.arg(4);
    let label_node = eval_view_closure(lbl_fn, lbl_ctx, lbl_md);
    let text = extract_node_text(&label_node);
    let image_name = extract_node_image(&label_node);
    let (hint_w, hint_h) = extract_node_frame_hint(&label_node);
    let action_id = register_button_action(act_fn, act_ctx);
    let title_final = if !text.is_empty() {
        text
    } else if image_name.is_some() {
        String::new()
    } else {
        let fallback = extract_node_title(&label_node);
        if !fallback.is_empty() { fallback } else { "Button".into() }
    };
    let btn = UiNode::Button { title: title_final, image_name, action_id };
    let node = if hint_w.is_some() || hint_h.is_some() {
        UiNode::Framed { width: hint_w, height: hint_h, child: Box::new(btn) }
    } else {
        btn
    };
    let id = store_ui_node(node);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_sui_button_action_label, body_button_action_label);

// Button.init<S: StringProtocol>(_ title: S, action: () -> Void)
// arg0=&title, arg1=act_fn, arg2=act_ctx, arg3=S_md, arg4=S:StringProtocol wt
extern "C" fn body_button_title_action(f: &mut abi::Frame) {
    let title_ptr = f.arg(0);
    let act_fn = f.arg(1);
    let act_ctx = f.arg(2);
    let s_md = f.arg(3);
    let s_wt = f.arg(4);
    let title = if title_ptr >= 0x1000 {
        string_ext::string_protocol(title_ptr, s_md).unwrap_or_default()
    } else {
        String::new()
    };
    let action_id = register_button_action(act_fn, act_ctx);
    let id = store_ui_node(UiNode::Button { title, image_name: None, action_id });
    if f.indirect >= 0x1000 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_sui_button_title_action, body_button_title_action);

// Button.init<S: StringProtocol>(_ title: S, role: ButtonRole?, action: () -> Void)
// arg0=&title, arg1=role, arg2=act_fn, arg3=act_ctx, arg4=S_md, arg5=S:StringProtocol wt
extern "C" fn body_button_title_role_action(f: &mut abi::Frame) {
    let title_ptr = f.arg(0);
    let act_fn = f.arg(2);
    let act_ctx = f.arg(3);
    let s_md = f.arg(4);
    let s_wt = f.arg(5);
    let title = if title_ptr >= 0x1000 {
        string_ext::string_protocol(title_ptr, s_md).unwrap_or_default()
    } else {
        String::new()
    };
    let action_id = register_button_action(act_fn, act_ctx);
    let id = store_ui_node(UiNode::Button { title, image_name: None, action_id });
    if f.indirect >= 0x1000 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_sui_button_title_role_action, body_button_title_role_action);

// TextField(_ titleKey: LocalizedStringKey, text: Binding<String>, prompt: Text?)
extern "C" fn body_textfield_init<const SECURE: bool>(f: &mut abi::Frame) {
    let mut placeholder = if looks_like_swift_string(f.arg(0), f.arg(1)) {
        stdlib::string_to_rust(f.arg(0), f.arg(1))
    } else {
        String::new()
    };
    let mut binding_id = f.arg(2);
    let mut bind_idx = 2usize;
    for i in 2..10 {
        if swiftui::is_valid_binding(f.arg(i)) {
            binding_id = f.arg(i);
            bind_idx = i;
            break;
        }
    }
    if swiftui::is_valid_binding(binding_id) {
        heap::swift_retain(binding_id); // the node keeps it
    }
    if placeholder.is_empty() {
        // after the binding: its location, then its current text (two words)
        for j in (bind_idx + 3)..14 {
            if looks_like_swift_string(f.arg(j), f.arg(j + 1)) {
                let cand = stdlib::string_to_rust(f.arg(j), f.arg(j + 1));
                if !cand.is_empty() {
                    placeholder = cand;
                    break;
                }
            }
        }
    }
    let id = store_ui_node(UiNode::TextField { placeholder, binding_id, secure: SECURE });
    if f.indirect >= 0x1000 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_sui_textfield_init, body_textfield_init::<false>);
crate::swift_entry!(obuntu_sui_securefield_init, body_textfield_init::<true>);

// Toggle(isOn: Binding<Bool>, label: () -> Label)
extern "C" fn body_toggle_init(f: &mut abi::Frame) {
    // Binding<Bool> is (transaction, location, value)
    let binding_id = heap::swift_retain(f.arg(1));
    let lbl_fn = f.arg(3);
    let lbl_ctx = f.arg(4);
    let lbl_md = f.arg(5);
    let label_node = eval_view_closure(lbl_fn, lbl_ctx, lbl_md);
    let label = extract_node_title(&label_node);
    let id = store_ui_node(UiNode::Toggle { label, binding_id });
    if f.indirect >= 0x1000 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_sui_toggle_init, body_toggle_init);

// Label(_ title: S, systemImage: String)
extern "C" fn body_label_system_image(f: &mut abi::Frame) {
    let title_ptr = f.arg(0);
    let img = stdlib::string_to_rust(f.arg(1), f.arg(2));
    let s_md = f.arg(3);
    let s_wt = f.arg(4);
    let title = if title_ptr >= 0x1000 { string_ext::string_protocol(title_ptr, s_md).unwrap_or_default() } else { String::new() };
    let node = UiNode::HStack {
        spacing: 6.0,
        alignment: 1,
        children: vec![
            UiNode::Image(img),
            UiNode::Text { content: title, font_size: 13.0, color_rgba: None },
        ],
    };
    let id = store_ui_node(node);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_sui_label_sysimg, body_label_system_image);

// TupleView.init(_ value: T) -> arg0=&value, arg1=T_md, indirect=&out
extern "C" fn body_tuple_view_init(f: &mut abi::Frame) {
    let val_ptr = f.arg(0);
    let val_ty = f.arg(1);
    let out = f.indirect;
    if out >= 0x1000 && val_ptr >= 0x1000 && val_ty >= 0x1000 {
        metadata::vwt_init_with_take(val_ty, out, val_ptr);
    }
}
crate::swift_entry!(obuntu_sui_tuple_view_init, body_tuple_view_init);

// ZStack(alignment: Alignment, content: () -> Content)
// arg0=align.h, arg1=align.v, arg2=cl_fn, arg3=cl_ctx, arg4=Content_md, arg5=Content:View wt
extern "C" fn body_zstack_init(f: &mut abi::Frame) {
    let cl_fn = f.arg(2);
    let cl_ctx = f.arg(3);
    let content_md = f.arg(4);
    let out = f.indirect;
    if out >= 0x1000 && content_md >= 0x1000 {
        wr64(out, f.arg(0));
        wr64(out + 8, f.arg(1));
        if cl_fn >= 0x1000 {
            let mut sc = abi::SwiftCall { func: cl_fn, self_: cl_ctx, indirect: out + 16, ..Default::default() };
            abi::invoke(&mut sc);
        }
    }
}
crate::swift_entry!(obuntu_sui_zstack_init, body_zstack_init);

// ScrollView(_ axes: Axis.Set, showsIndicators: Bool, content: () -> Content)
extern "C" fn body_scrollview_init(f: &mut abi::Frame) {
    let cl_fn = f.arg(2);
    let cl_ctx = f.arg(3);
    let content_md = f.arg(4);
    let child = eval_view_closure(cl_fn, cl_ctx, content_md);
    let id = store_ui_node(UiNode::Scroll { child: Box::new(child) });
    if f.indirect >= 0x1000 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_sui_scrollview_init, body_scrollview_init);

// Form / List(content: () -> Content)
extern "C" fn body_single_content_init(f: &mut abi::Frame) {
    let cl_fn = f.arg(0);
    let cl_ctx = f.arg(1);
    let content_md = f.arg(2);
    let child = eval_view_closure(cl_fn, cl_ctx, content_md);
    let id = store_ui_node(child);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_sui_single_content_init, body_single_content_init);

// ProgressView() / ProgressView(value:total:)
extern "C" fn body_progress_init(f: &mut abi::Frame) {
    let id = store_ui_node(UiNode::Progress { value: None });
    if f.indirect >= 0x1000 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_sui_progress_init, body_progress_init);

// ---------------------------------------------------------------- State, LazyState, FocusState, Environment

struct StateBox {
    buf: u64,
    val_ty: u64,
}

fn state_boxes() -> &'static Mutex<HashMap<u64, StateBox>> {
    static M: OnceLock<Mutex<HashMap<u64, StateBox>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn alloc_state_box(val_ty: u64, init_from: u64) -> u64 {
    let sz = if val_ty >= 0x1000 { metadata::size_of(val_ty).max(8) } else { 8 };
    let am = if val_ty >= 0x1000 { metadata::align_mask_of(val_ty).max(7) } else { 7 };
    let buf = heap::swift_slowAlloc(sz, am);
    unsafe { std::ptr::write_bytes(buf as *mut u8, 0, sz) };
    if init_from >= 0x1000 && val_ty >= 0x1000 {
        metadata::vwt_init_with_copy(val_ty, buf, init_from);
    }
    // Wrap in a real retainable Swift heap object (`_location: AnyLocation<Value>?`)
    // so compiled Swift VWT copy/destroy on `State<Value>` can safely retain/release it.
    let loc_obj = alloc_immortal_box(buf);
    state_boxes().lock().unwrap().insert(loc_obj, StateBox { buf, val_ty });
    loc_obj
}

fn is_page_mapped(addr: u64) -> bool {
    extern "C" {
        fn msync(addr: *mut std::ffi::c_void, len: usize, flags: i32) -> i32;
    }
    if addr < 0x10000 || addr >= 0x0000_8000_0000_0000 {
        return false;
    }
    let page = (addr & !0xfff) as *mut std::ffi::c_void;
    unsafe { msync(page, 4096, 1) == 0 } // MS_ASYNC = 1; returns -1/ENOMEM if unmapped
}

fn state_loc_offset(val_ty: u64) -> u64 {
    let sz = if is_canon_ptr(val_ty, 7) && is_page_mapped(val_ty) {
        let s = metadata::size_of(val_ty);
        if s <= 4096 { s } else { 8 }
    } else {
        8
    };
    ((sz + 7) & !7) as u64
}

fn resolve_state_buf(self_ptr: u64, val_ty: u64) -> u64 {
    if !is_canon_ptr(self_ptr, 7) {
        return 0;
    }
    // Check if `self_ptr` is itself a direct `StateBox` location handle (passed by value).
    if let Some(sb) = state_boxes().lock().unwrap().get(&self_ptr) {
        return sb.buf;
    }
    if !is_page_mapped(self_ptr) {
        return 0;
    }
    let off = state_loc_offset(val_ty);
    if is_page_mapped(self_ptr + off) {
        let loc_obj = rd64(self_ptr + off);
        if is_canon_ptr(loc_obj, 7) {
            if let Some(sb) = state_boxes().lock().unwrap().get(&loc_obj) {
                return sb.buf;
            }
        }
    }
    let w0 = rd64(self_ptr);
    if is_canon_ptr(w0, 7) {
        if let Some(sb) = state_boxes().lock().unwrap().get(&w0) {
            return sb.buf;
        }
    }
    0
}

extern "C" fn body_state_init_value(f: &mut abi::Frame) {
    let val_ptr = f.arg(0);
    let val_ty = f.arg(1);
    let loc_obj = alloc_state_box(val_ty, val_ptr);
    if f.indirect >= 0x1000 {
        let loc_off = state_loc_offset(val_ty);
        if is_canon_ptr(val_ptr, 0) && is_canon_ptr(val_ty, 7) {
            metadata::vwt_init_with_copy(val_ty, f.indirect, val_ptr);
        } else if loc_off > 0 {
            unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, loc_off as usize) };
        }
        wr64(f.indirect + loc_off, loc_obj);
    }
    f.ret1(loc_obj);
}
crate::swift_entry!(obuntu_sui_state_init, body_state_init_value);

extern "C" fn body_state_init_auto(f: &mut abi::Frame) {
    let cl_fn = f.arg(0);
    let cl_ctx = f.arg(1);
    let val_ty = f.arg(2);
    let loc_obj = alloc_state_box(val_ty, 0);
    let buf = state_boxes().lock().unwrap().get(&loc_obj).map(|s| s.buf).unwrap_or(0);
    if cl_fn >= 0x1000 && buf >= 0x1000 {
        let mut sc = abi::SwiftCall { func: cl_fn, self_: cl_ctx, indirect: buf, ..Default::default() };
        abi::invoke(&mut sc);
        if rd64(buf) == 0 && sc.ret[0] != 0 && metadata::size_of(val_ty) <= 16 {
            wr64(buf, sc.ret[0]);
            if metadata::size_of(val_ty) > 8 {
                wr64(buf + 8, sc.ret[1]);
            }
        }
    }
    if f.indirect >= 0x1000 {
        wr64(f.indirect, loc_obj);
    }
    f.ret1(loc_obj);
}
crate::swift_entry!(obuntu_sui_state_init_auto, body_state_init_auto);

extern "C" fn body_focus_state_init_bool(f: &mut abi::Frame) {
    let loc_obj = alloc_state_box(stdlib::md_bool(), 0);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, loc_obj);
    }
    f.ret1(loc_obj);
}
crate::swift_entry!(obuntu_sui_focus_init_bool, body_focus_state_init_bool);

extern "C" fn body_focus_state_init_opt(f: &mut abi::Frame) {
    let val_ty = if is_canon_ptr(f.arg(0), 7) { f.arg(0) } else { stdlib::md_int() };
    let loc_obj = alloc_state_box(val_ty, 0);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, loc_obj);
    }
    f.ret1(loc_obj);
}
crate::swift_entry!(obuntu_sui_focus_init, body_focus_state_init_opt);

fn unwrap_state_val_ty(arg0: u64) -> u64 {
    if !is_canon_ptr(arg0, 7) {
        return 0;
    }
    let d = generic::descriptor_of(arg0);
    if d == swiftui::desc_state() || d == swiftui::desc_lazy_state() || d == swiftui::desc_focus_state() || d == swiftui::desc_environment() {
        let inner = rd64(arg0 + 16);
        if is_canon_ptr(inner, 7) {
            return inner;
        }
    }
    arg0
}

extern "C" fn body_state_wrapped_get(f: &mut abi::Frame) {
    let val_ty = unwrap_state_val_ty(f.arg(0));
    let buf = resolve_state_buf(f.self_, val_ty);
    if is_canon_ptr(f.indirect, 0) {
        if is_canon_ptr(buf, 7) && is_canon_ptr(val_ty, 7) {
            metadata::vwt_init_with_copy(val_ty, f.indirect, buf);
        } else if is_canon_ptr(f.self_, 7) && is_canon_ptr(val_ty, 7) {
            metadata::vwt_init_with_copy(val_ty, f.indirect, f.self_);
        } else if is_canon_ptr(val_ty, 7) {
            let sz = metadata::size_of(val_ty);
            if sz > 0 && sz <= 4096 {
                unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, sz) };
            }
        }
    } else if is_canon_ptr(buf, 7) {
        f.ret1(rd64(buf));
    }
}
crate::swift_entry!(obuntu_sui_state_get, body_state_wrapped_get);

extern "C" fn body_state_wrapped_set(f: &mut abi::Frame) {
    let new_val = f.arg(0);
    let val_ty = unwrap_state_val_ty(f.arg(1));
    let buf = resolve_state_buf(f.self_, val_ty);
    if buf >= 0x1000 && new_val >= 0x1000 && val_ty >= 0x1000 {
        metadata::vwt_assign_with_copy(val_ty, buf, new_val);
        swiftui::schedule_recompute_all();
    }
}
crate::swift_entry!(obuntu_sui_state_set, body_state_wrapped_set);

extern "C" fn body_state_projected_get(f: &mut abi::Frame) {
    let val_ty = unwrap_state_val_ty(f.arg(0));
    let buf = resolve_state_buf(f.self_, val_ty);
    swiftui::write_binding(f.indirect, make_box_binding(buf, val_ty), val_ty);
}
crate::swift_entry!(obuntu_sui_state_proj, body_state_projected_get);

// Environment(_ keyPath): arg0 = key path (+1), arg1 = Value
extern "C" fn body_env_init(f: &mut abi::Frame) {
    write_environment(f.indirect, f.arg(0), f.arg(1));
}
crate::swift_entry!(obuntu_sui_env_init, body_env_init);
// Environment(_ objectType: Value.Type) for an @Observable class: arg0 = the class, arg1 = Value.
// The class goes in a box, as the `keyPath` case holds a reference.
extern "C" fn body_env_init_object(f: &mut abi::Frame) {
    let value = if f.arg(1) >= 0x1000 { f.arg(1) } else { f.arg(0) };
    write_environment(f.indirect, alloc_immortal_box(f.arg(0)), value);
}
crate::swift_entry!(obuntu_sui_env_init_object, body_env_init_object);

/// `Environment<value>.keyPath(what)`.
fn write_environment(out: u64, what: u64, value: u64) {
    wr64(out, what);
    abi::wr8(out + metadata::size_of(value).max(8) as u64, 0);
}
/// What an `alloc_immortal_box` holds.
pub(crate) fn box_payload(obj: u64) -> Option<u64> {
    (obj >= 0x10000 && obj & 7 == 0 && rd64(obj) == sui_box_class_md()).then(|| rd64(obj + 16))
}

extern "C" fn body_with_animation(f: &mut abi::Frame) {
    // withAnimation(_ animation: Animation?, _ body: () throws -> Result) throws -> Result
    // Scan args for closure (fn, ctx)
    let cl_fn = f.arg(1);
    let cl_ctx = f.arg(2);
    if cl_fn >= 0x1000 {
        let mut sc = abi::SwiftCall { func: cl_fn, self_: cl_ctx, indirect: f.indirect, ..Default::default() };
        abi::invoke(&mut sc);
        f.ret = sc.ret;
        f.error = sc.error;
    }
}
crate::swift_entry!(obuntu_sui_with_animation, body_with_animation);

// withAnimation(_ animation: Animation?, completionCriteria: AnimationCompletionCriteria,
//               _ body: () throws -> Result, completion: @escaping () -> Void) rethrows -> Result
// arg0=animation, arg1=criteria, arg2/3=body, arg4/5=completion, arg6=Result
// The body's state changes land in this update; views here re-evaluate without interpolating, so
// the animation is complete (logically and in removal) once that update has been applied, which
// is when the completion runs.
extern "C" fn body_with_animation_completion(f: &mut abi::Frame) {
    let (body_fn, body_ctx, done_fn, done_ctx) = (f.arg(2), f.arg(3), f.arg(4), f.arg(5));
    if body_fn >= 0x1000 {
        let mut sc = abi::SwiftCall { func: body_fn, self_: body_ctx, indirect: f.indirect, ..Default::default() };
        abi::invoke(&mut sc);
        f.ret = sc.ret;
        f.error = sc.error;
    }
    if done_fn < 0x1000 || f.error != 0 {
        return;
    }
    if done_ctx >= 0x10000 && (done_ctx & 7) == 0 {
        heap::swift_retain(done_ctx);
    }
    swiftui::schedule_recompute_all();
    crate::frameworks::dispatch::run_on_main(move || {
        let mut sc = abi::SwiftCall { func: done_fn, self_: done_ctx, ..Default::default() };
        abi::invoke(&mut sc);
        if done_ctx >= 0x10000 && (done_ctx & 7) == 0 {
            heap::swift_release(done_ctx);
        }
        swiftui::schedule_recompute_all();
    });
}
crate::swift_entry!(obuntu_sui_with_animation_completion, body_with_animation_completion);

// ---------------------------------------------------------------- View Extension Modifiers (`ViewPAAE*`)

fn is_canon_ptr(p: u64, align_mask: u64) -> bool {
    (p & align_mask) == 0 && p >= 0x10000 && p < 0x0000_7fff_ffff_0000
}

fn is_view_md(p: u64) -> bool {
    if !is_canon_ptr(p, 7) {
        return false;
    }
    // Every Swift type metadata has a valid aligned VWT pointer at `p - 8`.
    let vwt = rd64(p - 8);
    if !is_canon_ptr(vwt, 7) {
        return false;
    }
    let k = metadata::kind(p);
    let is_nom = k == metadata::K_STRUCT || k == metadata::K_ENUM || k == metadata::K_OPTIONAL;
    if !is_nom && k != metadata::K_TUPLE && k != metadata::K_EXISTENTIAL {
        return false;
    }
    if is_nom {
        let d = rd64(p + 8);
        if !is_canon_ptr(d, 3) {
            return false;
        }
        if d == desc_modified_content()
            || d == swiftui::desc_tuple_view()
            || d == swiftui::desc_vstack()
            || d == swiftui::desc_hstack()
            || d == swiftui::desc_zstack()
            || d == swiftui::t_text().0
            || d == swiftui::t_color().0
            || d == swiftui::t_image().0
            || d == swiftui::t_any_view().0
            || d == swiftui::desc_button()
            || d == swiftui::desc_conditional_content()
        {
            return true;
        }
    }
    conformance::swift_conformsToProtocol2(p, proto_view()) >= 0x1000
}

fn find_self_view_md(f: &abi::Frame) -> u64 {
    for i in 0..10 {
        let cand = f.arg(i);
        if is_view_md(cand) {
            return cand;
        }
    }
    0
}

// View.modifier(_ modifier: T) -> ModifiedContent<Self, T>
// arg0=&modifier, arg1=Self_md, arg2=T_md, arg3=Self:View wt, self=&Self, indirect=&out
extern "C" fn body_view_modifier(f: &mut abi::Frame) {
    let mod_ptr = f.arg(0);
    let self_md = f.arg(1);
    let mod_md = f.arg(2);
    let out = f.indirect;
    if out < 0x1000 || self_md < 0x1000 || mod_md < 0x1000 {
        return;
    }
    let args = [self_md, mod_md];
    let mc_md = generic::swift_getGenericMetadata(metadata::STATE_COMPLETE, args.as_ptr() as u64, desc_modified_content()).value;
    let mod_off = if mc_md >= 0x1000 { abi::rd32(mc_md + 36) as u64 } else { metadata::size_of(self_md) as u64 };
    if std::env::var_os("OBUNTU_MAC_DEBUG_MODIFIER").is_some() {
        eprintln!("modifier: {} . {}", generic::full_type_name(self_md), generic::full_type_name(mod_md));
        super::mirror::debug_layout(self_md, 6);
        super::mirror::debug_layout(mod_md, 6);
    }
    if f.self_ >= 0x1000 {
        metadata::vwt_init_with_copy(self_md, out, f.self_);
    }
    if mod_ptr >= 0x1000 {
        metadata::vwt_init_with_copy(mod_md, out + mod_off, mod_ptr);
    }
}
crate::swift_entry!(obuntu_sui_view_modifier, body_view_modifier);

// View.accessibilityHidden / accessibilityIdentifier -> ModifiedContent<Self, AccessibilityAttachmentModifier>
extern "C" fn body_view_mod_copy_self(f: &mut abi::Frame) {
    let out = f.indirect;
    let self_md = find_self_view_md(f);
    if out >= 0x1000 && f.self_ >= 0x1000 && self_md >= 0x1000 {
        metadata::vwt_init_with_copy(self_md, out, f.self_);
    }
}
crate::swift_entry!(obuntu_sui_view_mod_copy_self, body_view_mod_copy_self);

// View.frame(width:height:alignment:) -> some View (AnyView)
extern "C" fn body_view_frame(f: &mut abi::Frame) {
    // `CGFloat?` lowers to (bits, is_none) word pairs: w, h, then the alignment, then `Self`.
    let w = if (f.arg(1) & 1) == 0 { Some(f64::from_bits(f.arg(0))).filter(|v| *v >= 0.0) } else { None };
    let h = if (f.arg(3) & 1) == 0 { Some(f64::from_bits(f.arg(2))).filter(|v| *v >= 0.0) } else { None };
    let self_md = if is_view_md(f.arg(6)) { f.arg(6) } else { find_self_view_md(f) };
    let child = evaluate_view(self_md, f.self_, 1);
    let id = store_ui_node(UiNode::Framed { width: w, height: h, child: Box::new(child) });
    if f.indirect >= 0x1000 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_sui_view_frame, body_view_frame);

// View.frame(minWidth:idealWidth:maxWidth:minHeight:idealHeight:maxHeight:alignment:) -> some View
extern "C" fn body_view_flex_frame(f: &mut abi::Frame) {
    // Six `CGFloat?` as (bits, is_none) pairs, then the alignment, then `Self`'s metadata.
    let self_md = if is_view_md(f.arg(14)) { f.arg(14) } else { find_self_view_md(f) };
    let child = evaluate_view(self_md, f.self_, 1);
    let mut words = [0u64; 12];
    for (i, w) in words.iter_mut().enumerate() {
        *w = f.arg(i);
    }
    let ah = f.arg(12);
    let av = f.arg(13);
    let node = swiftui::flex_node(
        swiftui::FlexSpec::from_pairs(&words),
        if ah <= 2 { ah as u8 } else { 1 },
        if av <= 2 { av as u8 } else { 1 },
        child,
    );
    let id = store_ui_node(node);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_sui_view_flex_frame, body_view_flex_frame);

// ScaledMetric<Value>.init(wrappedValue: Value[, relativeTo: Font.TextStyle]) -> 1-word box holding Value
extern "C" fn body_scaled_metric_init(f: &mut abi::Frame) {
    let val_ptr = f.arg(0);
    // For init(wrappedValue:), arg1=Value_md; for init(wrappedValue:relativeTo:), arg1=textStyle, arg2=Value_md.
    let val_md = if is_canon_ptr(f.arg(1), 7) && metadata::size_of(f.arg(1)) > 0 {
        f.arg(1)
    } else if is_canon_ptr(f.arg(2), 7) && metadata::size_of(f.arg(2)) > 0 {
        f.arg(2)
    } else {
        metadata::builtins().f64
    };
    let sz = metadata::size_of(val_md).max(8);
    let am = metadata::align_mask_of(val_md).max(7);
    let buf = heap::swift_slowAlloc(sz, am);
    unsafe { std::ptr::write_bytes(buf as *mut u8, 0, sz) };
    if is_canon_ptr(val_ptr, 0) {
        metadata::vwt_init_with_take(val_md, buf, val_ptr);
    }
    let box_obj = alloc_immortal_box(buf);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, box_obj);
    }
    f.ret1(box_obj);
}
crate::swift_entry!(obuntu_sui_scaled_metric_init, body_scaled_metric_init);

// ScaledMetric<Value>.wrappedValue.getter -> copies boxed Value into f.indirect
extern "C" fn body_scaled_metric_get(f: &mut abi::Frame) {
    let box_obj = if is_canon_ptr(f.self_, 7) { rd64(f.self_) } else { f.arg(0) };
    let val_md = if is_canon_ptr(f.arg(0), 7) && metadata::size_of(f.arg(0)) > 0 {
        f.arg(0)
    } else if is_canon_ptr(f.arg(1), 7) && metadata::size_of(f.arg(1)) > 0 {
        f.arg(1)
    } else {
        metadata::builtins().f64
    };
    let buf = if is_canon_ptr(box_obj, 7) { rd64(box_obj + 16) } else { 0 };
    if f.indirect >= 0x1000 {
        if is_canon_ptr(buf, 0) {
            metadata::vwt_init_with_copy(val_md, f.indirect, buf);
        } else {
            let sz = metadata::size_of(val_md).max(8);
            unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, sz) };
        }
    }
}
crate::swift_entry!(obuntu_sui_scaled_metric_get, body_scaled_metric_get);

// ColorScheme.== / Namespace.ID.==
extern "C" fn body_eq_u64(f: &mut abi::Frame) {
    f.ret1(if f.arg(0) == f.arg(1) { 1 } else { 0 });
}
crate::swift_entry!(obuntu_sui_eq_u64, body_eq_u64);

// View.padding(_ edges: Edge.Set, _ length: CGFloat?) -> some View
extern "C" fn body_view_padding(f: &mut abi::Frame) {
    let edges = f.arg(0) & 0xf;
    let len = if (f.arg(1) & 1) == 0 {
        let v = f64::from_bits(f.xmm[0]);
        if v.is_finite() && v >= 0.0 && v < 400.0 { v } else { 12.0 }
    } else {
        12.0
    };
    let self_md = find_self_view_md(f);
    let child = evaluate_view(self_md, f.self_, 1);
    let id = store_ui_node(UiNode::Padded {
        top: if edges & 1 != 0 { len } else { 0.0 },
        leading: if edges & 2 != 0 { len } else { 0.0 },
        bottom: if edges & 4 != 0 { len } else { 0.0 },
        trailing: if edges & 8 != 0 { len } else { 0.0 },
        child: Box::new(child),
    });
    if f.indirect >= 0x1000 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_sui_view_padding, body_view_padding);

// View.onAppear(perform: (() -> Void)?) -> some View
extern "C" fn body_view_on_appear(f: &mut abi::Frame) {
    let act_fn = f.arg(0);
    let act_ctx = f.arg(1);
    if act_fn >= 0x1000 {
        swiftui::fire_on_appear_once(act_fn, act_ctx);
    }
    body_view_opaque_passthrough(f);
}
crate::swift_entry!(obuntu_sui_view_on_appear, body_view_on_appear);

/// Last value an `onChange(of:)` call site saw, keyed by `swiftui::call_site`.
struct SeenValue {
    md: u64,
    buf: u64,
    size: usize,
    align: usize,
}
unsafe impl Send for SeenValue {}

impl Drop for SeenValue {
    fn drop(&mut self) {
        metadata::vwt_destroy(self.md, self.buf);
        heap::swift_slowDealloc(self.buf, self.size, self.align);
    }
}

fn seen_values() -> &'static Mutex<HashMap<(u64, u64, u64), SeenValue>> {
    static M: std::sync::OnceLock<Mutex<HashMap<(u64, u64, u64), SeenValue>>> = std::sync::OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn copy_value(md: u64, src: u64) -> SeenValue {
    let size = metadata::size_of(md).max(1);
    let align = metadata::align_mask_of(md);
    let buf = heap::swift_slowAlloc(size, align);
    metadata::vwt_init_with_copy(md, buf, src);
    SeenValue { md, buf, size, align }
}

/// `==` of `V: Equatable` through its witness table.
fn values_equal(a: u64, b: u64, md: u64, equatable: u64) -> bool {
    abi::call_self(rd64(equatable + 8), md, &[a, b, md, equatable]).0 & 1 != 0
}

/// How an `onChange` action takes the values.
#[derive(Clone, Copy)]
enum ChangeAction {
    /// `() -> Void`
    NoValues,
    /// `(V) -> Void`, the new value.
    New,
    /// `(V, V) -> Void`, old then new.
    OldAndNew,
}

/// Records `value` for this call site and, when it differs from what the site saw on the previous
/// evaluation (or on the first one with `initial`), runs `action` on the main queue the way SwiftUI
/// does after the update that changed it.
fn track_change(value: u64, md: u64, equatable: u64, initial: bool, func: u64, ctx: u64, kind: ChangeAction) {
    if value < 0x1000 || md < 0x1000 || equatable < 0x1000 || func < 0x1000 {
        return;
    }
    let site = swiftui::call_site(func);
    let now = copy_value(md, value);
    let old = {
        let mut m = seen_values().lock().unwrap();
        let prev = m.remove(&site);
        let changed = match &prev {
            Some(p) => p.md != md || !values_equal(p.buf, now.buf, md, equatable),
            None => initial,
        };
        let old_copy = if changed {
            Some(match &prev {
                Some(p) if p.md == md => copy_value(md, p.buf),
                _ => copy_value(md, now.buf),
            })
        } else {
            None
        };
        m.insert(site, copy_value(md, now.buf));
        old_copy
    };
    let Some(old) = old else { return };
    if ctx >= 0x10000 && (ctx & 7) == 0 {
        heap::swift_retain(ctx);
    }
    crate::frameworks::dispatch::run_on_main(move || {
        let args: Vec<u64> = match kind {
            ChangeAction::NoValues => vec![],
            ChangeAction::New => vec![now.buf],
            ChangeAction::OldAndNew => vec![old.buf, now.buf],
        };
        abi::call_self(func, ctx, &args);
        if ctx >= 0x10000 && (ctx & 7) == 0 {
            heap::swift_release(ctx);
        }
        drop((old, now));
        swiftui::schedule_recompute_all();
    });
}

// View.onChange(of:initial:_: () -> Void) -> some View
// arg0=&value, arg1=initial, arg2/3=action, arg4=Self, arg5=V, arg6=Self:View, arg7=V:Equatable
extern "C" fn body_view_on_change0(f: &mut abi::Frame) {
    track_change(f.arg(0), f.arg(5), f.arg(7), f.arg(1) & 1 != 0, f.arg(2), f.arg(3), ChangeAction::NoValues);
    body_view_opaque_passthrough(f);
}
crate::swift_entry!(obuntu_sui_view_on_change0, body_view_on_change0);

// View.onChange(of:initial:_: (V, V) -> Void) -> some View (same argument order as above)
extern "C" fn body_view_on_change2(f: &mut abi::Frame) {
    track_change(f.arg(0), f.arg(5), f.arg(7), f.arg(1) & 1 != 0, f.arg(2), f.arg(3), ChangeAction::OldAndNew);
    body_view_opaque_passthrough(f);
}
crate::swift_entry!(obuntu_sui_view_on_change2, body_view_on_change2);

// View.onChange(of:perform: (V) -> Void) -> some View
// arg0=&value, arg1/2=action, arg3=Self, arg4=V, arg5=Self:View, arg6=V:Equatable
extern "C" fn body_view_on_change1(f: &mut abi::Frame) {
    track_change(f.arg(0), f.arg(4), f.arg(6), false, f.arg(1), f.arg(2), ChangeAction::New);
    body_view_opaque_passthrough(f);
}
crate::swift_entry!(obuntu_sui_view_on_change1, body_view_on_change1);

// EnvironmentValues.scenePhase getter -> ScenePhase (tag in the low byte)
extern "C" fn body_scene_phase(f: &mut abi::Frame) {
    f.ret1(crate::frameworks::appkit::scene_phase() as u64);
}
crate::swift_entry!(obuntu_sui_scene_phase, body_scene_phase);

// `==` of a single-byte enum such as ScenePhase.
extern "C" fn body_eq_u8(f: &mut abi::Frame) {
    f.ret1(((f.arg(0) & 0xff) == (f.arg(1) & 0xff)) as u64);
}
crate::swift_entry!(obuntu_sui_eq_u8, body_eq_u8);

// _TaskModifier2(name: String, executorPreference: (any TaskExecutor)?, priority: TaskPriority, action: () async -> Void)
extern "C" fn body_task_mod2_init(f: &mut abi::Frame) {
    let act_fn = f.arg(4);
    let act_ctx = f.arg(5);
    if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
        eprintln!(
            "obuntu-mac: [sui] _TaskModifier2.init a0={:#x} a1={:#x} a2={:#x} a3={:#x} a4={:#x} a5={:#x} ind={:#x}",
            f.arg(0), f.arg(1), f.arg(2), f.arg(3), act_fn, act_ctx, f.indirect
        );
    }
    if f.indirect >= 0x1000 {
        unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, 64) };
        wr64(f.indirect, act_fn);
        wr64(f.indirect + 8, act_ctx);
    }
    f.ret2(act_fn, act_ctx);
}
crate::swift_entry!(obuntu_sui_task_mod2_init, body_task_mod2_init);

// _TaskValueModifier(value: T, priority: TaskPriority, action: () async -> Void)
extern "C" fn body_task_val_mod_init(f: &mut abi::Frame) {
    let act_fn = f.arg(2);
    let act_ctx = f.arg(3);
    if f.indirect >= 0x1000 {
        unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, 64) };
        wr64(f.indirect, act_fn);
        wr64(f.indirect + 8, act_ctx);
    }
    f.ret2(act_fn, act_ctx);
}
crate::swift_entry!(obuntu_sui_task_val_mod_init, body_task_val_mod_init);

// _TaskValueModifier2(id: T, name: String, executorPreference: ..., priority: TaskPriority, action: () async -> Void)
extern "C" fn body_task_val_mod2_init(f: &mut abi::Frame) {
    let act_fn = f.arg(5);
    let act_ctx = f.arg(6);
    if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
        eprintln!(
            "obuntu-mac: [sui] _TaskValueModifier2.init a4={:#x} a5={:#x} a6={:#x} ind={:#x}",
            f.arg(4), act_fn, act_ctx, f.indirect
        );
    }
    if f.indirect >= 0x1000 {
        unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, 64) };
        wr64(f.indirect, act_fn);
        wr64(f.indirect + 8, act_ctx);
    }
    f.ret2(act_fn, act_ctx);
}
crate::swift_entry!(obuntu_sui_task_val_mod2_init, body_task_val_mod2_init);

// General `ViewPAAE*` opaque-View modifier passthrough: evaluates `self` and returns `AnyView` handle.
extern "C" fn body_view_opaque_passthrough(f: &mut abi::Frame) {
    let self_md = find_self_view_md(f);
    let child = if self_md >= 0x1000 {
        evaluate_view(self_md, f.self_, 1)
    } else if f.self_ >= 0x1000 {
        swiftui::load_ui_node(rd64(f.self_)).unwrap_or(UiNode::Empty)
    } else {
        UiNode::Empty
    };
    let id = store_ui_node(child);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_sui_view_opaque_pass, body_view_opaque_passthrough);

// AnyShapeStyle.init<S: ShapeStyle>(_ style: S) -> 1-word direct return
extern "C" fn body_any_shape_style_init(f: &mut abi::Frame) {
    let style_ptr = f.arg(0);
    let style_md = f.arg(1);
    let val = if style_ptr >= 0x1000 && style_md == swiftui::t_color().1 {
        rd64(style_ptr)
    } else if style_ptr >= 0x1000 {
        rd64(style_ptr)
    } else {
        0
    };
    f.ret1(val);
}
crate::swift_entry!(obuntu_sui_any_shape_style, body_any_shape_style_init);

// _ShapeView(shape:style:fillStyle:) -> renders colored fill if style is a Color
extern "C" fn body_shape_view_init(f: &mut abi::Frame) {
    let style_ptr = f.arg(1);
    let cg = if style_ptr >= 0x1000 { rd64(style_ptr) } else { 0 };
    let node = if let Some((r, g, b, a)) = cgcolor_to_rgba(cg) {
        UiNode::ColorFill(r, g, b, a)
    } else {
        UiNode::Empty
    };
    let id = store_ui_node(node);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_sui_shape_view_init, body_shape_view_init);

// LinearGradient / RadialGradient / AngularGradient -> write 40-byte @frozen layout to indirect
extern "C" fn body_gradient_view_init(f: &mut abi::Frame) {
    let grad = f.arg(0);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, grad);
        wr64(f.indirect + 8, f.xmm[0]);
        wr64(f.indirect + 16, f.xmm[1]);
        wr64(f.indirect + 24, f.xmm[2]);
        wr64(f.indirect + 32, f.xmm[3]);
    }
    f.ret1(grad);
}
crate::swift_entry!(obuntu_sui_gradient_view, body_gradient_view_init);

// GeometryReader(content: (GeometryProxy) -> Content)
extern "C" fn body_geometry_reader_init(f: &mut abi::Frame) {
    let cl_fn = f.arg(0);
    let cl_ctx = f.arg(1);
    let content_md = f.arg(2);
    let (hw, hh) = swiftui::current_host_size();
    let node = if cl_fn >= 0x1000 && content_md >= 0x1000 {
        let sz = metadata::size_of(content_md).max(16);
        let am = metadata::align_mask_of(content_md).max(7);
        let buf = heap::swift_slowAlloc(sz, am);
        unsafe { std::ptr::write_bytes(buf as *mut u8, 0, sz) };
        let proxy: [f64; 4] = [0.0, 0.0, hw, hh];
        let mut sc = abi::SwiftCall {
            func: cl_fn,
            self_: cl_ctx,
            indirect: buf,
            gpr: [proxy.as_ptr() as u64, 0, 0, 0, 0, 0],
            ..Default::default()
        };
        abi::invoke(&mut sc);
        let n = evaluate_view(content_md, buf, 1);
        metadata::vwt_destroy(content_md, buf);
        heap::swift_slowDealloc(buf, sz, am);
        n
    } else {
        UiNode::Empty
    };
    let id = store_ui_node(node);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_sui_geom_reader, body_geometry_reader_init);

// GeometryProxy.size -> CGSize(current_host_size)
extern "C" fn body_geom_size(f: &mut abi::Frame) {
    let (hw, hh) = swiftui::current_host_size();
    f.fret[0] = hw.to_bits();
    f.fret[1] = hh.to_bits();
}
crate::swift_entry!(obuntu_sui_geom_size, body_geom_size);

// GeometryProxy.frame(in:) -> CGRect(0, 0, current_host_size)
extern "C" fn body_geom_frame(f: &mut abi::Frame) {
    let (hw, hh) = swiftui::current_host_size();
    f.fret = [0.0f64.to_bits(), 0.0f64.to_bits(), hw.to_bits(), hh.to_bits()];
    if f.indirect >= 0x1000 {
        wr64(f.indirect, 0);
        wr64(f.indirect + 8, 0);
        wr64(f.indirect + 16, hw.to_bits());
        wr64(f.indirect + 24, hh.to_bits());
    }
}
crate::swift_entry!(obuntu_sui_geom_frame, body_geom_frame);

// LabeledContent(content:label:) / DisclosureGroup(content:label:)
extern "C" fn body_pair_content_label(f: &mut abi::Frame) {
    let c_fn = f.arg(0);
    let c_ctx = f.arg(1);
    let l_fn = f.arg(2);
    let l_ctx = f.arg(3);
    let l_md = f.arg(4);
    let c_md = f.arg(5);
    let lbl = eval_view_closure(l_fn, l_ctx, l_md);
    let cnt = eval_view_closure(c_fn, c_ctx, c_md);
    let id = store_ui_node(UiNode::HStack { spacing: 8.0, alignment: 1, children: vec![lbl, cnt] });
    if f.indirect >= 0x1000 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}
crate::swift_entry!(obuntu_sui_pair_content_label, body_pair_content_label);

// ColorScheme.== / generic enum eq
extern "C" fn body_enum_eq(f: &mut abi::Frame) {
    f.ret1(if (f.arg(0) & 0xff) == (f.arg(1) & 0xff) { 1 } else { 0 });
}
crate::swift_entry!(obuntu_sui_enum_eq, body_enum_eq);

// Zero-fill direct return (never writes f.indirect, safe for direct-returned structs/getters)
extern "C" fn body_zero_init(f: &mut abi::Frame) {
    f.ret2(0, 0);
}
crate::swift_entry!(obuntu_sui_zero_init, body_zero_init);

// ---------------------------------------------------------------- Resolver

pub fn resolve(name: &str) -> Option<u64> {
    let hit = match name {
        // Edge.Set & Axis.Set
        "_$s7SwiftUI4EdgeO3SetV3topAEvgZ" => crate::entry_addr!(obuntu_sui_c1),
        "_$s7SwiftUI4EdgeO3SetV7leadingAEvgZ" => crate::entry_addr!(obuntu_sui_c2),
        "_$s7SwiftUI4EdgeO3SetV6bottomAEvgZ" => crate::entry_addr!(obuntu_sui_c4),
        "_$s7SwiftUI4EdgeO3SetV8verticalAEvgZ" => crate::entry_addr!(obuntu_sui_c5),
        "_$s7SwiftUI4EdgeO3SetV8trailingAEvgZ" => crate::entry_addr!(obuntu_sui_c8),
        "_$s7SwiftUI4EdgeO3SetV10horizontalAEvgZ" => crate::entry_addr!(obuntu_sui_c10),
        "_$s7SwiftUI4EdgeO3SetV3allAEvgZ" => crate::entry_addr!(obuntu_sui_c15),
        "_$s7SwiftUI4EdgeO3SetVyAeCcfC" => crate::entry_addr!(obuntu_sui_edge_from_edge),
        "_$s7SwiftUI4EdgeO3SetV8rawValueAEs4Int8V_tcfC" => crate::entry_addr!(obuntu_sui_edge_raw),
        "_$s7SwiftUI4AxisO3SetV10horizontalAEvgZ" => crate::entry_addr!(obuntu_sui_c1),
        "_$s7SwiftUI4AxisO3SetV8verticalAEvgZ" => crate::entry_addr!(obuntu_sui_c2),
        // UnitPoint
        "_$s7SwiftUI9UnitPointV6centerACvgZ" => crate::entry_addr!(obuntu_sui_up_center),
        "_$s7SwiftUI9UnitPointV3topACvgZ" => crate::entry_addr!(obuntu_sui_up_top),
        "_$s7SwiftUI9UnitPointV6bottomACvgZ" => crate::entry_addr!(obuntu_sui_up_bottom),
        "_$s7SwiftUI9UnitPointV7leadingACvgZ" => crate::entry_addr!(obuntu_sui_up_leading),
        "_$s7SwiftUI9UnitPointV8trailingACvgZ" => crate::entry_addr!(obuntu_sui_up_trailing),
        "_$s7SwiftUI9UnitPointV10topLeadingACvgZ" => crate::entry_addr!(obuntu_sui_up_top_leading),
        "_$s7SwiftUI9UnitPointV11topTrailingACvgZ" => crate::entry_addr!(obuntu_sui_up_top_trailing),
        "_$s7SwiftUI9UnitPointV13bottomLeadingACvgZ" => crate::entry_addr!(obuntu_sui_up_bot_leading),
        "_$s7SwiftUI9UnitPointV14bottomTrailingACvgZ" => crate::entry_addr!(obuntu_sui_up_bot_trailing),
        // Colors
        "_$s7SwiftUI5ColorV06accentC0ACvgZ" => crate::entry_addr!(obuntu_sui_col_accent),
        "_$s7SwiftUI5ColorV3redACvgZ" => crate::entry_addr!(obuntu_sui_col_red),
        "_$s7SwiftUI5ColorV4blueACvgZ" => crate::entry_addr!(obuntu_sui_col_blue),
        "_$s7SwiftUI5ColorV5greenACvgZ" => crate::entry_addr!(obuntu_sui_col_green),
        "_$s7SwiftUI5ColorV6orangeACvgZ" => crate::entry_addr!(obuntu_sui_col_orange),
        "_$s7SwiftUI5ColorV6yellowACvgZ" => crate::entry_addr!(obuntu_sui_col_yellow),
        "_$s7SwiftUI5ColorV4pinkACvgZ" => crate::entry_addr!(obuntu_sui_col_pink),
        "_$s7SwiftUI5ColorV6purpleACvgZ" => crate::entry_addr!(obuntu_sui_col_purple),
        "_$s7SwiftUI5ColorV4grayACvgZ" => crate::entry_addr!(obuntu_sui_col_gray),
        "_$s7SwiftUI5ColorV5blackACvgZ" => crate::entry_addr!(obuntu_sui_col_black),
        "_$s7SwiftUI5ColorV5whiteACvgZ" => crate::entry_addr!(obuntu_sui_col_white),
        "_$s7SwiftUI5ColorV5clearACvgZ" => crate::entry_addr!(obuntu_sui_col_clear),
        "_$s7SwiftUI5ColorV_3red5green4blue7opacityA2C13RGBColorSpaceO_S4dtcfC" => {
            crate::entry_addr!(obuntu_sui_col_init_rgba)
        }
        "_$s7SwiftUI5ColorV02cgC0ACSo10CGColorRefa_tcfC" => crate::entry_addr!(obuntu_sui_col_init_cg),
        "_$s7SwiftUI5ColorV02nsC0ACSo7NSColorC_tcfC" | "_$s7SwiftUI5ColorVyACSo7NSColorCcfC" => {
            crate::entry_addr!(obuntu_sui_col_init_ns)
        }
        "_$s7SwiftUI5ColorV_6bundleACSS_So8NSBundleCSgtcfC"
        | "_$s7SwiftUI5ColorVyAC21DeveloperToolsSupport0C8ResourceVcfC" => {
            crate::entry_addr!(obuntu_sui_col_init_named)
        }
        "_$s7SwiftUI5ColorV7opacityyACSdF" => crate::entry_addr!(obuntu_sui_col_opacity),
        "_$sSo7NSColorC7SwiftUIEyAbC5ColorVcfC" => crate::entry_addr!(obuntu_sui_nscolor_from_sui),
        // Font & Font.Weight
        "_$s7SwiftUI4FontV4bodyACvgZ" => crate::entry_addr!(obuntu_sui_font_body),
        "_$s7SwiftUI4FontV8headlineACvgZ" => crate::entry_addr!(obuntu_sui_font_headline),
        "_$s7SwiftUI4FontV11subheadlineACvgZ" => crate::entry_addr!(obuntu_sui_font_subheadline),
        "_$s7SwiftUI4FontV5titleACvgZ" => crate::entry_addr!(obuntu_sui_font_title),
        "_$s7SwiftUI4FontV6title2ACvgZ" => crate::entry_addr!(obuntu_sui_font_title2),
        "_$s7SwiftUI4FontV6title3ACvgZ" => crate::entry_addr!(obuntu_sui_font_title3),
        "_$s7SwiftUI4FontV10largeTitleACvgZ" => crate::entry_addr!(obuntu_sui_font_largetitle),
        "_$s7SwiftUI4FontV7calloutACvgZ" => crate::entry_addr!(obuntu_sui_font_callout),
        "_$s7SwiftUI4FontV7captionACvgZ" => crate::entry_addr!(obuntu_sui_font_caption),
        "_$s7SwiftUI4FontV8caption2ACvgZ" => crate::entry_addr!(obuntu_sui_font_caption2),
        "_$s7SwiftUI4FontV6system4size6weight6designAC12CoreGraphics7CGFloatV_AC6WeightVSgAC6DesignOSgtFZ" => {
            crate::entry_addr!(obuntu_sui_font_system)
        }
        "_$s7SwiftUI4FontV6system_6design6weightA2C9TextStyleO_AC6DesignOSgAC6WeightVSgtFZ" => {
            crate::entry_addr!(obuntu_sui_font_system_style)
        }
        "_$s7SwiftUI4FontV6custom_4sizeACSS_12CoreGraphics7CGFloatVtFZ" => {
            crate::entry_addr!(obuntu_sui_font_custom)
        }
        "_$s7SwiftUI4FontV4boldACyF"
        | "_$s7SwiftUI4FontV10monospacedACyF"
        | "_$s7SwiftUI4FontV15monospacedDigitACyF" => crate::entry_addr!(obuntu_sui_font_bold),
        "_$s7SwiftUI5ColorV3hue10saturation10brightness7opacityACSd_S3dtcfC" => {
            crate::entry_addr!(obuntu_sui_col_init_hsb)
        }
        "_$s7SwiftUI5ColorV3mix4with2by2inA2C_SdAA8GradientV0C5SpaceVtF" => {
            crate::entry_addr!(obuntu_sui_col_mix)
        }
        "_$s7SwiftUI5ColorV2eeoiySbAC_ACtFZ"
        | "_$s7SwiftUI5ImageV2eeoiySbAC_ACtFZ"
        | "_$s7SwiftUI9AlignmentV2eeoiySbAC_ACtFZ"
        | "_$s7SwiftUI4FontV6WeightV2eeoiySbAE_AEtFZ" => crate::entry_addr!(obuntu_sui_eq_u64),
        "_$s7SwiftUI5ColorV4hash4intoys6HasherVz_tF" => crate::entry_addr!(obuntu_sui_zero_init),
        "_$s7SwiftUI5ImageV11antialiasedyACSbF" => crate::entry_addr!(obuntu_sui_image_passthrough),
        "_$s7SwiftUI5ImageV10decorative6bundleACSS_So8NSBundleCSgtcfC" => crate::entry_addr!(obuntu_sui_image_named),
        "_$s7SwiftUI4TextVyAcA5ImageVcfC" => crate::entry_addr!(obuntu_sui_text_img),
        "_$s7SwiftUI4TextV13strikethrough_5colorACSb_AA5ColorVSgtF"
        | "_$s7SwiftUI4TextV9underline_5colorACSb_AA5ColorVSgtF" => crate::entry_addr!(obuntu_sui_text_passthrough),
        "_$s7SwiftUI4FontV6weightyA2C6WeightVF" => crate::entry_addr!(obuntu_sui_font_weight_mod),
        "_$s7SwiftUI4FontV6WeightV7regularAEvgZ" => crate::entry_addr!(obuntu_sui_c0),
        "_$s7SwiftUI4FontV6WeightV6mediumAEvgZ" => crate::entry_addr!(obuntu_sui_c1),
        "_$s7SwiftUI4FontV6WeightV8semiboldAEvgZ" | "_$s7SwiftUI4FontV6WeightV4boldAEvgZ" => {
            crate::entry_addr!(obuntu_sui_c2)
        }
        // LocalizedStringKey & Text
        "_$s7SwiftUI18LocalizedStringKeyV13stringLiteralACSS_tcfC"
        | "_$s7SwiftUI18LocalizedStringKeyVyACSScfC" => crate::entry_addr!(obuntu_sui_lsk_literal),
        "_$s7SwiftUI4TextV_9tableName6bundle7commentAcA18LocalizedStringKeyV_SSSgSo8NSBundleCSgs06StaticI0VSgtcfC" => {
            crate::entry_addr!(obuntu_sui_text_lsk)
        }
        "_$s7SwiftUI4TextVyAC10Foundation16AttributedStringVcfC" => crate::entry_addr!(obuntu_sui_text_attr),
        "_$s7SwiftUI4TextV4fontyAcA4FontVSgF" => crate::entry_addr!(obuntu_sui_text_font),
        "_$s7SwiftUI4TextV15foregroundColoryAcA0E0VSgF" => crate::entry_addr!(obuntu_sui_text_fg_color),
        "_$s7SwiftUI4TextV10fontWeightyAcA4FontV0E0VSgF" => crate::entry_addr!(obuntu_sui_text_passthrough),
        "_$s7SwiftUI4TextV15foregroundStyleyACxAA05ShapeE0RzlF" => crate::entry_addr!(obuntu_sui_text_fg_style),
        "_$s7SwiftUI4TextV15monospacedDigitACyF"
        | "_$s7SwiftUI4TextV4boldyACyF" => crate::entry_addr!(obuntu_sui_text_mod0),
        // Image
        "_$s7SwiftUI5ImageV10systemNameACSS_tcfC"
        | "_$s7SwiftUI5ImageV_6bundleACSS_So8NSBundleCSgtcfC" => {
            crate::entry_addr!(obuntu_sui_image_named)
        }
        "_$s7SwiftUI5ImageVyAC21DeveloperToolsSupport0C8ResourceVcfC" => {
            crate::entry_addr!(obuntu_sui_image_resource)
        }
        "_$s7SwiftUI5ImageV02nsC0ACSo7NSImageC_tcfC" => crate::entry_addr!(obuntu_sui_image_nsimage),
        "_$s7SwiftUI5ImageV9resizable9capInsets12resizingModeAcA04EdgeF0V_AC08ResizingH0OtF"
        | "_$s7SwiftUI5ImageV13renderingModeyA2C017TemplateRenderingE0OSgF"
        | "_$s7SwiftUI5ImageV13interpolationyA2C13InterpolationOF"
        | "_$s7SwiftUI5ImageV19symbolRenderingModeyAcA06SymboleF0VSgF" => {
            crate::entry_addr!(obuntu_sui_image_passthrough)
        }
        // Controls & containers
        "_$s7SwiftUI6ButtonV6action5labelACyxGyyc_xyXEtcfC" => crate::entry_addr!(obuntu_sui_button_action_label),
        "_$s7SwiftUI6ButtonVA2A4TextVRszrlE_6actionACyAEGqd___yyctcSyRd__lufC" => {
            crate::entry_addr!(obuntu_sui_button_title_action)
        }
        "_$s7SwiftUI6ButtonVA2A4TextVRszrlE_4role6actionACyAEGqd___AA0C4RoleVSgyyctcSyRd__lufC" => {
            crate::entry_addr!(obuntu_sui_button_title_role_action)
        }
        "_$s7SwiftUI9TextFieldVA2A0C0VRszrlE_4text6promptACyAEGAA18LocalizedStringKeyV_AA7BindingVySSGAESgtcfC"
        | "_$s7SwiftUI9TextFieldVA2A0C0VRszrlE_4text16onEditingChanged0F6CommitACyAEGAA18LocalizedStringKeyV_AA7BindingVySSGySbcyyctcfC" => {
            crate::entry_addr!(obuntu_sui_textfield_init)
        }
        "_$s7SwiftUI11SecureFieldVA2A4TextVRszrlE_4text6promptACyAEGAA18LocalizedStringKeyV_AA7BindingVySSGAESgtcfC" => {
            crate::entry_addr!(obuntu_sui_securefield_init)
        }
        "_$s7SwiftUI6ToggleV4isOn5labelACyxGAA7BindingVySbG_xyXEtcfC" => crate::entry_addr!(obuntu_sui_toggle_init),
        "_$s7SwiftUI5LabelVA2A4TextVRszAA5ImageVRs_rlE_06systemE0ACyAeGGqd___SStcSyRd__lufC" => {
            crate::entry_addr!(obuntu_sui_label_sysimg)
        }
        "_$s7SwiftUI9TupleViewVyACyxGxcfC" => crate::entry_addr!(obuntu_sui_tuple_view_init),
        "_$s7SwiftUI6ZStackV9alignment7contentACyxGAA9AlignmentV_xyXEtcfC" => {
            crate::entry_addr!(obuntu_sui_zstack_init)
        }
        "_$s7SwiftUI10ScrollViewV_15showsIndicators7contentACyxGAA4AxisO3SetV_SbxyXEtcfC" => {
            crate::entry_addr!(obuntu_sui_scrollview_init)
        }
        "_$s7SwiftUI4FormV7contentACyxGxyXE_tcfC"
        | "_$s7SwiftUI4ListVAAs5NeverORszrlE7contentACyAEq_Gq_yXE_tcfC" => {
            crate::entry_addr!(obuntu_sui_single_content_init)
        }
        "_$s7SwiftUI12ProgressViewVA2A05EmptyD0VRs_rlEACyA2EGycAERszrlufC"
        | "_$s7SwiftUI12ProgressViewV5value5totalACyAA05EmptyD0VAGGqd__Sg_qd__tcAGRszAGRs_SBRd__lufC" => {
            crate::entry_addr!(obuntu_sui_progress_init)
        }
        // State, LazyState, FocusState, Environment
        "_$s7SwiftUI5StateV12wrappedValueACyxGx_tcfC" | "_$s7SwiftUI5StateV12initialValueACyxGx_tcfC" => {
            crate::entry_addr!(obuntu_sui_state_init)
        }
        "_$s7SwiftUI9LazyStateV12wrappedValueACyxGxyXA_tcfC" => crate::entry_addr!(obuntu_sui_state_init_auto),
        "_$s7SwiftUI10FocusStateVACySbGycSbRszrlufC" => crate::entry_addr!(obuntu_sui_focus_init_bool),
        "_$s7SwiftUI10FocusStateVACyqd__SgGycADRszSHRd__lufC" => crate::entry_addr!(obuntu_sui_focus_init),
        "_$s7SwiftUI5StateV12wrappedValuexvg"
        | "_$s7SwiftUI9LazyStateV12wrappedValuexvg"
        | "_$s7SwiftUI10FocusStateV12wrappedValuexvg" => crate::entry_addr!(obuntu_sui_state_get),
        "_$s7SwiftUI5StateV12wrappedValuexvs"
        | "_$s7SwiftUI9LazyStateV12wrappedValuexvs"
        | "_$s7SwiftUI10FocusStateV12wrappedValuexvs" => crate::entry_addr!(obuntu_sui_state_set),
        "_$s7SwiftUI5StateV14projectedValueAA7BindingVyxGvg"
        | "_$s7SwiftUI9LazyStateV14projectedValueAA7BindingVyxGvg"
        | "_$s7SwiftUI10FocusStateV14projectedValueAC7BindingVyx_Gvg" => crate::entry_addr!(obuntu_sui_state_proj),
        "_$s7SwiftUI11EnvironmentVyACyxGs7KeyPathCyAA0C6ValuesVxGcfC" => crate::entry_addr!(obuntu_sui_env_init),
        "_$s7SwiftUI11EnvironmentVyACyxGxmcRlzC11Observation10ObservableRzlufC" => {
            crate::entry_addr!(obuntu_sui_env_init_object)
        }
        "_$s7SwiftUI17EnvironmentValuesVACycfC" => crate::entry_addr!(obuntu_sui_c0),
        "_$s7SwiftUI17EnvironmentValuesV11colorSchemeAA05ColorF0Ovg" => crate::entry_addr!(obuntu_sui_c1),
        "_$s7SwiftUI17EnvironmentValuesV11controlSizeAA07ControlF0Ovg" => crate::entry_addr!(obuntu_sui_c1),
        "_$s7SwiftUI17EnvironmentValuesV9isEnabledSbvg"
        | "_$s7SwiftUI17EnvironmentValuesV13appearsActiveSbvg" => crate::entry_addr!(obuntu_sui_c1),
        "_$s7SwiftUI13withAnimationyxAA0D0VSg_xyKXEtKlF" => crate::entry_addr!(obuntu_sui_with_animation),
        "_$s7SwiftUI13withAnimation_18completionCriteria_0E0xAA0D0VSg_AA0d10CompletionF0VxyKXEyyctKlF" => {
            crate::entry_addr!(obuntu_sui_with_animation_completion)
        }
        // Styles, roles, shortcuts, animations, gestures, hierarchical shape styles, materials
        "_$s7SwiftUI10ButtonRoleV6cancelACvgZ"
        | "_$s7SwiftUI10ButtonRoleV11destructiveACvgZ"
        | "_$s7SwiftUI11GestureMaskV3allACvgZ"
        | "_$s7SwiftUI11GestureMaskV4noneACvgZ"
        | "_$s7SwiftUI14EventModifiersV5shiftACvgZ"
        | "_$s7SwiftUI14EventModifiersV8rawValueACSi_tcfC"
        | "_$s7SwiftUI13KeyEquivalentV6returnACvgZ"
        | "_$s7SwiftUI13KeyEquivalentV6escapeACvgZ"
        | "_$s7SwiftUI13KeyEquivalentV9leftArrowACvgZ"
        | "_$s7SwiftUI13KeyEquivalentV10rightArrowACvgZ"
        | "_$s7SwiftUI13KeyEquivalentV30extendedGraphemeClusterLiteralACSJ_tcfC"
        | "_$s7SwiftUI16KeyboardShortcutV13defaultActionACvgZ"
        | "_$s7SwiftUI16KeyboardShortcutV12cancelActionACvgZ"
        | "_$s7SwiftUI16KeyboardShortcutV_9modifiersAcA13KeyEquivalentV_AA14EventModifiersVtcfC"
        | "_$s7SwiftUI22HierarchicalShapeStyleV7primaryACvgZ"
        | "_$s7SwiftUI22HierarchicalShapeStyleV9secondaryACvgZ"
        | "_$s7SwiftUI22HierarchicalShapeStyleV8tertiaryACvgZ"
        | "_$s7SwiftUI22HierarchicalShapeStyleV10quaternaryACvgZ"
        | "_$s7SwiftUI22HierarchicalShapeStyleV7quinaryACvgZ"
        | "_$s7SwiftUI8MaterialV3barACvgZ"
        | "_$s7SwiftUI8MaterialV7regularACvgZ"
        | "_$s7SwiftUI8MaterialV9ultraThinACvgZ"
        | "_$s7SwiftUI16PlainButtonStyleVACycfC"
        | "_$s7SwiftUI19BorderedButtonStyleVACycfC"
        | "_$s7SwiftUI21BorderlessButtonStyleVACycfC"
        | "_$s7SwiftUI19PlainTextFieldStyleVACycfC"
        | "_$s7SwiftUI25CircularProgressViewStyleVACycfC"
        | "_$s7SwiftUI16SidebarListStyleVACycfC"
        | "_$s7SwiftUI15MenuPickerStyleVACycfC"
        | "_$s7SwiftUI9FormStylePA2A07GroupedcD0VRszrlE7groupedAEvgZ"
        | "_$s7SwiftUI24EnabledTextSelectabilityVACycfC"
        | "_$s7SwiftUI19SymbolRenderingModeV12hierarchicalACvgZ"
        | "_$s7SwiftUI9AnimationV6easeIn8durationACSd_tFZ"
        | "_$s7SwiftUI9AnimationV7easeOut8durationACSd_tFZ"
        | "_$s7SwiftUI9AnimationV9easeInOut8durationACSd_tFZ"
        | "_$s7SwiftUI9AnimationV6linear8durationACSd_tFZ"
        | "_$s7SwiftUI9AnimationV6spring8response15dampingFraction13blendDurationACSd_S2dtFZ"
        | "_$s7SwiftUI9AnimationV5delayyACSdF"
        | "_$s7SwiftUI9AnimationV13repeatForever12autoreversesACSb_tF" => crate::entry_addr!(obuntu_sui_c0),
        // AnyShapeStyle, Shapes, Gradients, Geometry, Modifiers, Controls
        "_$s7SwiftUI13AnyShapeStyleVyACxcAA0dE0RzlufC" => crate::entry_addr!(obuntu_sui_any_shape_style),
        "_$s7SwiftUI10_ShapeViewV5shape5style9fillStyleACyxq_Gx_q_AA04FillH0VtcfC" => {
            crate::entry_addr!(obuntu_sui_shape_view_init)
        }
        "_$s7SwiftUI8GradientV4StopV5color8locationAeA5ColorV_12CoreGraphics7CGFloatVtcfC" => {
            crate::entry_addr!(obuntu_sui_grad_stop_init)
        }
        "_$s7SwiftUI8GradientV5stopsACSayAC4StopVG_tcfC" => crate::entry_addr!(obuntu_sui_grad_stops_init),
        "_$s7SwiftUI8GradientV6colorsACSayAA5ColorVG_tcfC" => crate::entry_addr!(obuntu_sui_grad_colors_init),
        "_$s7SwiftUI14LinearGradientV8gradient10startPoint03endG0AcA0D0V_AA04UnitG0VAJtcfC"
        | "_$s7SwiftUI14RadialGradientV8gradient6center11startRadius03endH0AcA0D0V_AA9UnitPointV12CoreGraphics7CGFloatVANtcfC"
        | "_$s7SwiftUI15AngularGradientV8gradient6center5angleAcA0D0V_AA9UnitPointVAA5AngleVtcfC" => {
            crate::entry_addr!(obuntu_sui_gradient_view)
        }
        "_$s7SwiftUI14GeometryReaderV7contentACyxGxAA0C5ProxyVc_tcfC" => crate::entry_addr!(obuntu_sui_geom_reader),
        "_$s7SwiftUI13GeometryProxyV4sizeSo6CGSizeVvg" => crate::entry_addr!(obuntu_sui_geom_size),
        "_$s7SwiftUI13GeometryProxyV5frame2inSo6CGRectVAA15CoordinateSpaceO_tF"
        | "_$s7SwiftUI13GeometryProxyV5frame2inSo6CGRectVx_tAA23CoordinateSpaceProtocolRzlF" => {
            crate::entry_addr!(obuntu_sui_geom_frame)
        }
        "_$s7SwiftUI14LabeledContentVA2A4ViewRzAaDR_rlE7content5labelACyxq_Gq_yXE_xyXEtcfC"
        | "_$s7SwiftUI15DisclosureGroupV7content5labelACyxq_Gq_yc_xyXEtcfC" => {
            crate::entry_addr!(obuntu_sui_pair_content_label)
        }
        "_$s7SwiftUI11ColorSchemeO2eeoiySbAC_ACtFZ" => crate::entry_addr!(obuntu_sui_enum_eq),
        "_$s7SwiftUI14EnvironmentKeyPAASQ5ValueRpzrlE12_valuesEqualySbAE_AEtFZ" => {
            crate::entry_addr!(obuntu_sui_c0)
        }
        "_$s7SwiftUI14_TaskModifier2V4name18executorPreference8priority6actionACSS_Sch_pSgScPyyYaYAcntcfC" => {
            crate::entry_addr!(obuntu_sui_task_mod2_init)
        }
        "_$s7SwiftUI18_TaskValueModifierV5value8priority6actionACyxGx_ScPyyYaYbctcfC" => {
            crate::entry_addr!(obuntu_sui_task_val_mod_init)
        }
        "_$s7SwiftUI19_TaskValueModifier2V2id4name18executorPreference8priority6actionACyxGx_SSSch_pSgScPyyYaYAcntcfC" => {
            crate::entry_addr!(obuntu_sui_task_val_mod2_init)
        }
        "_$s7SwiftUI23SafeAreaPaddingModifierV5edges6insetsAcA4EdgeO3SetV_AA0I6InsetsVSgtcfC"
        | "_$s7SwiftUI12ListItemTintV5fixedyAcA5ColorVFZ"
        | "_$s7SwiftUI8AnyShapeVyACxcAA0D0RzlufC"
        | "_$s7SwiftUI11StrokeStyleV9lineWidth0E3Cap0E4Join10miterLimit4dash0K5PhaseAC12CoreGraphics7CGFloatV_So06CGLineG0VSo0pH0VALSayALGALtcfC"
        | "_$s7SwiftUI10TapGestureV5countACSi_tcfC"
        | "_$s7SwiftUI11DragGestureV15minimumDistance15coordinateSpaceAC12CoreGraphics7CGFloatV_xtcAA010CoordinateH8ProtocolRzlufC"
        | "_$s7SwiftUI7GesturePAAE7onEndedyAA01_eC0VyxGy5ValueQzcF"
        | "_$s7SwiftUI7GesturePAASQ5ValueRpzrlE9onChangedyAA01_fC0VyxGyAEcF"
        | "_$s7SwiftUI23CoordinateSpaceProtocolPA2A05LocalcD0VRszrlE5localAEvgZ"
        | "_$s7SwiftUI23CoordinateSpaceProtocolPA2A06GlobalcD0VRszrlE6globalAEvgZ"
        | "_$s7SwiftUI12DropProposalV9operationAcA0C9OperationO_tcfC"
        | "_$s7SwiftUI8HelpLinkV11destinationAC10Foundation3URLV_tcfC"
        | "_$s7SwiftUI10AsyncImageV3url5scale11transaction7contentACyxG10Foundation3URLVSg_12CoreGraphics7CGFloatVAA11TransactionVxAA0cD5PhaseOctcfC"
        | "_$s7SwiftUI7ForEachVA2A4ViewR0_rlE_2id7contentACyxq_q0_Gx_s7KeyPathCy7ElementQzq_Gq0_AKctcfC"
        | "_$s7SwiftUI7ForEachVAA7Element_2IDQZRs_AA4ViewR0_s12IdentifiableADRpzrlE_7contentACyxq_q0_Gx_q0_AIctcfC"
        | "_$s7SwiftUI7ForEachVAA7Element_2IDQZRs_AA4ViewR0_s12IdentifiableADRpzrlE6create_7contentACyxq_q0_Gx_q0_AHctFZ"
        | "_$s7SwiftUI7ForEachVAAE6create_2id7contentACyxq_q0_Gx_s7KeyPathCy7ElementQzq_Gq0_AKctFZ"
        | "_$s7SwiftUI6PickerVA2A4TextVRszrlE_9selection7contentACyAEq_q0_GAA18LocalizedStringKeyV_AA7BindingVyq_Gq0_yXEtcfC"
        | "_$s7SwiftUI4ListV9selection7contentACyxq_GAA7BindingVyxSgGSg_q_yXEtcfC"
        | "_$s7SwiftUI9LazyVGridV7columns9alignment7spacing11pinnedViews7contentACyxGSayAA8GridItemVG_AA19HorizontalAlignmentV12CoreGraphics7CGFloatVSgAA016PinnedScrollableI0VxyXEtcfC"
        | "_$s7SwiftUI8GridItemV_7spacing9alignmentA2C4SizeO_12CoreGraphics7CGFloatVSgAA9AlignmentVSgtcfC"
        | "_$s7SwiftUI3LogO013runtimeIssuesC0So9OS_os_logCvgZ"
        | "_$s7SwiftUI12GestureStateV12wrappedValueACyxGx_tcfC"
        | "_$s7SwiftUI12GestureStateV14projectedValueACyxGvg"
        | "_$s7SwiftUI17EnvironmentValuesV15foregroundColorAA0F0VSgvg"
        | "_$s7SwiftUI17EnvironmentValuesV4fontAA4FontVSgvg"
        | "_$s7SwiftUI17EnvironmentValuesV4tintAA13AnyShapeStyleVSgvg"
        | "_$s7SwiftUI17EnvironmentValuesV9lineLimitSiSgvg"
        | "_$s7SwiftUI17EnvironmentValuesV14truncationModeAA4TextV010TruncationF0Ovg"
        | "_$s7SwiftUI17EnvironmentValuesV22multilineTextAlignmentAA0fG0Ovg"
        | "_$s7SwiftUI17EnvironmentValuesV15textContentTypeSSSgvg"
        | "_$s7SwiftUI17EnvironmentValuesV7openURLAA13OpenURLActionVvg"
        | "_$s7SwiftUI7DividerVACycfC"
        | "_$s7SwiftUI9NamespaceV12wrappedValueAC2IDVvg"
        | "_$s7SwiftUI9NamespaceV2IDV4hash4intoys6HasherVz_tF"
        | "_$s7SwiftUI14LinearGradientV8gradient10startPoint03endG0AcA0D0V_AA04UnitG0VAJtcfC"
        | "_$s7SwiftUI17ContentShapeKindsV11interactionACvgZ"
        | "_$s7SwiftUI12ProgressViewVA2A05EmptyD0VRs_rlEACyA2EGycAERszrlufC"
        | "_$s7SwiftUI12ProgressViewVA2A05EmptyD0VRs_rlE5labelACyxAEGxyXE_tcfC"
        | "_$s7SwiftUI12ProgressViewVA2A05EmptyD0VRs_rlEyACyAA4TextVAEGAA18LocalizedStringKeyVcAGRszrlufC"
        | "_$s7SwiftUI12ProgressViewVA2A05EmptyD0VRs_rlEyACyAA4TextVAEGqd__cAGRszSyRd__lufC"
        | "_$s7SwiftUI12ProgressViewV5value5totalACyAA05EmptyD0VAGGqd__Sg_qd__tcAGRszAGRs_SBRd__lufC"
        | "_$s7SwiftUI23LinearProgressViewStyleVACycfC"
        | "_$s7SwiftUI11TransactionV9animationAcA9AnimationVSg_tcfC"
        | "_$s7SwiftUI11TransactionV18disablesAnimationsSbvg"
        | "_$s7SwiftUI11TransactionV18disablesAnimationsSbvs"
        | "_$s7SwiftUI11TransactionV9animationAA9AnimationVSgvs"
        | "_$s7SwiftUI13AnyTransitionV9animationyAcA9AnimationVSgF"
        | "_$s7SwiftUI10LazyVStackV9alignment7spacing11pinnedViews7contentACyxGAA19HorizontalAlignmentV_12CoreGraphics7CGFloatVSgAA016PinnedScrollableH0VxyXEtcfC"
        | "_$s7SwiftUI10LazyHStackV9alignment7spacing11pinnedViews7contentACyxGAA17VerticalAlignmentV_12CoreGraphics7CGFloatVSgAA016PinnedScrollableH0VxyXEtcfC"
        | "_$s7SwiftUI16ToolbarItemGroupV9placement7contentACyxGAA0cD9PlacementV_xyXEtcfC"
        | "_$s7SwiftUI7ForEachVAASnySiGRszSiRs_AA4ViewR0_rlE_7contentACyADSiq0_GAD_q0_SictcfC"
        | "_$s7SwiftUI13PreferenceKeyPAAE17_isReadableByHostSbvgZ"
        | "_$s7SwiftUI13PreferenceKeyPAAE22_includesRemovedValuesSbvgZ"
        | "_$s7SwiftUI14EnvironmentKeyPAAE12_valuesEqualySb5ValueQz_AFtFZ"
        | "_$s7SwiftUI14EnvironmentKeyPAASQ5ValueRpzrlE12_valuesEqualySbAE_AEtFZ"
        | "_$s7SwiftUI17EnvironmentValuesVy5ValueQzxmcAA0C3KeyRzluig"
        | "_$s7SwiftUI17EnvironmentValuesVy5ValueQzxmcAA0C3KeyRzluis"
        | "_$s7SwiftUI4FontVyACSo9CTFontRefacfC"
        | "_$sSM7SwiftUIE4move11fromOffsets8toOffsety10Foundation8IndexSetV_SitF"
        | "_$sSm7SwiftUISMRzrlE6remove9atOffsetsy10Foundation8IndexSetV_tF" => crate::entry_addr!(obuntu_sui_zero_init),
        // ScaledMetric & equality helpers
        "_$s7SwiftUI12ScaledMetricV12wrappedValueACyxGx_tcfC"
        | "_$s7SwiftUI12ScaledMetricV12wrappedValue10relativeToACyxGx_AA4FontV9TextStyleOtcfC" => {
            crate::entry_addr!(obuntu_sui_scaled_metric_init)
        }
        "_$s7SwiftUI12ScaledMetricV12wrappedValuexvg" => crate::entry_addr!(obuntu_sui_scaled_metric_get),
        "_$s7SwiftUI9NamespaceV2IDV2eeoiySbAE_AEtFZ" => crate::entry_addr!(obuntu_sui_eq_u64),
        // View extension modifiers
        "_$s7SwiftUI4ViewPAAE8onAppear7performQryycSg_tF" => {
            crate::entry_addr!(obuntu_sui_view_on_appear)
        }
        "_$s7SwiftUI4ViewPAAE8onChange2of7initial_Qrqd___SbyyctSQRd__lF" => {
            crate::entry_addr!(obuntu_sui_view_on_change0)
        }
        "_$s7SwiftUI4ViewPAAE8onChange2of7initial_Qrqd___Sbyqd___qd__tctSQRd__lF" => {
            crate::entry_addr!(obuntu_sui_view_on_change2)
        }
        "_$s7SwiftUI4ViewPAAE8onChange2of7performQrqd___yqd__ctSQRd__lF" => {
            crate::entry_addr!(obuntu_sui_view_on_change1)
        }
        "_$s7SwiftUI17EnvironmentValuesV10scenePhaseAA05SceneF0Ovg" => crate::entry_addr!(obuntu_sui_scene_phase),
        "_$s7SwiftUI10ScenePhaseO2eeoiySbAC_ACtFZ" => crate::entry_addr!(obuntu_sui_eq_u8),
        "_$s7SwiftUI4ViewPAAE8modifieryAA15ModifiedContentVyxqd__Gqd__lF" => {
            crate::entry_addr!(obuntu_sui_view_modifier)
        }
        "_$s7SwiftUI4ViewPAAE19accessibilityHiddenyAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGSbF"
        | "_$s7SwiftUI4ViewPAAE23accessibilityIdentifieryAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGSSF" => {
            crate::entry_addr!(obuntu_sui_view_mod_copy_self)
        }
        "_$s7SwiftUI4ViewPAAE5frame5width6height9alignmentQr12CoreGraphics7CGFloatVSg_AkA9AlignmentVtF" => {
            crate::entry_addr!(obuntu_sui_view_frame)
        }
        "_$s7SwiftUI4ViewPAAE5frame8minWidth05idealF003maxF00E6Height0gI00hI09alignmentQr12CoreGraphics7CGFloatVSg_A5oA9AlignmentVtF" => {
            crate::entry_addr!(obuntu_sui_view_flex_frame)
        }
        "_$s7SwiftUI4ViewPAAE7paddingyQrAA4EdgeO3SetV_12CoreGraphics7CGFloatVSgtF" => {
            crate::entry_addr!(obuntu_sui_view_padding)
        }
        _ => {
            // Any other `SwiftUI.View` extension modifier returning opaque `some View` (`Qr...F`)
            if name.starts_with("_$s7SwiftUI4ViewPAAE") && name.contains("Qr") && name.ends_with('F') {
                return Some(crate::entry_addr!(obuntu_sui_view_opaque_pass));
            }
            return None;
        }
    };
    Some(hit)
}
