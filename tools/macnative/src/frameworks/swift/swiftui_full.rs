//! Comprehensive SwiftUI overlay implementations for all remaining SwiftUI
//! symbols across macOS apps: CoreGraphics-backed `Path` & `GraphicsContext`,
//! `Text`, `KeyEquivalent`, `Font.Weight`, `OpenURLAction`, `EnvironmentValues`,
//! `NSViewRepresentable` / `NSViewControllerRepresentable`, `View` /
//! `ModifiedContent` modifiers, `TextField` / `SecureField` / `Link` / `Menu` /
//! `Section` / `NavigationStack` / `Alert`, `Layout`, `Animation`, `Gesture`,
//! `ScrollGeometry`, and `ControlWidget` APIs.

#![allow(non_snake_case, dead_code)]

use super::abi::{self, rd64, wr64};
use super::{metadata, stdlib, swiftui};
use crate::frameworks::coregraphics::cg::{context, geom::{CGPoint, CGRect, CGSize}, path};
use crate::frameworks::objc;

// ---------------------------------------------------------------- SwiftUI.Path (CoreGraphics CGPath-backed)

fn ensure_cgpath(slot: u64) -> *mut std::ffi::c_void {
    if slot >= 0x1000 {
        let p = rd64(slot);
        if p >= 0x1000 {
            return p as *mut std::ffi::c_void;
        }
        let created = unsafe { path::CGPathCreateMutable() } as *mut std::ffi::c_void;
        wr64(slot, created as u64);
        return created;
    }
    unsafe { path::CGPathCreateMutable() as *mut std::ffi::c_void }
}

extern "C" fn body_path_empty(f: &mut abi::Frame) {
    let p = unsafe { path::CGPathCreateMutable() } as u64;
    if f.indirect >= 0x1000 { wr64(f.indirect, p); }
    f.ret1(p);
}
crate::swift_entry!(obuntu_suif_path_empty, body_path_empty);

extern "C" fn body_path_rect(f: &mut abi::Frame) {
    let p = unsafe { path::CGPathCreateMutable() };
    let r = CGRect {
        origin: CGPoint { x: f64::from_bits(f.xmm[0]), y: f64::from_bits(f.xmm[1]) },
        size: CGSize { width: f64::from_bits(f.xmm[2]), height: f64::from_bits(f.xmm[3]) },
    };
    unsafe { path::CGPathAddRect(p, std::ptr::null(), r) };
    if f.indirect >= 0x1000 { wr64(f.indirect, p as u64); }
    f.ret1(p as u64);
}
crate::swift_entry!(obuntu_suif_path_rect, body_path_rect);

extern "C" fn body_path_ellipse(f: &mut abi::Frame) {
    let p = unsafe { path::CGPathCreateMutable() };
    let r = CGRect {
        origin: CGPoint { x: f64::from_bits(f.xmm[0]), y: f64::from_bits(f.xmm[1]) },
        size: CGSize { width: f64::from_bits(f.xmm[2]), height: f64::from_bits(f.xmm[3]) },
    };
    unsafe { path::CGPathAddEllipseInRect(p, std::ptr::null(), r) };
    if f.indirect >= 0x1000 { wr64(f.indirect, p as u64); }
    f.ret1(p as u64);
}
crate::swift_entry!(obuntu_suif_path_ellipse, body_path_ellipse);

extern "C" fn body_path_cg(f: &mut abi::Frame) {
    let src = f.arg(0) as *mut std::ffi::c_void;
    let p = if !src.is_null() {
        (unsafe { path::CGPathCreateMutableCopy(src) }) as u64
    } else {
        (unsafe { path::CGPathCreateMutable() }) as u64
    };
    if f.indirect >= 0x1000 { wr64(f.indirect, p); }
    f.ret1(p);
}
crate::swift_entry!(obuntu_suif_path_cg, body_path_cg);

extern "C" fn body_path_closure(f: &mut abi::Frame) {
    let func = f.arg(0);
    let ctx = f.arg(1);
    let mut p = unsafe { path::CGPathCreateMutable() } as u64;
    if func >= 0x1000 {
        let mut sc = abi::SwiftCall { func, self_: ctx, ..Default::default() };
        sc.gpr[0] = &mut p as *mut u64 as u64;
        abi::invoke(&mut sc);
    }
    if f.indirect >= 0x1000 { wr64(f.indirect, p); }
    f.ret1(p);
}
crate::swift_entry!(obuntu_suif_path_closure, body_path_closure);

extern "C" fn body_path_move(f: &mut abi::Frame) {
    let p = ensure_cgpath(f.self_);
    unsafe { path::CGPathMoveToPoint(p, std::ptr::null(), f64::from_bits(f.xmm[0]), f64::from_bits(f.xmm[1])) };
}
crate::swift_entry!(obuntu_suif_path_move, body_path_move);

extern "C" fn body_path_line(f: &mut abi::Frame) {
    let p = ensure_cgpath(f.self_);
    unsafe { path::CGPathAddLineToPoint(p, std::ptr::null(), f64::from_bits(f.xmm[0]), f64::from_bits(f.xmm[1])) };
}
crate::swift_entry!(obuntu_suif_path_line, body_path_line);

extern "C" fn body_path_quad(f: &mut abi::Frame) {
    let p = ensure_cgpath(f.self_);
    unsafe {
        path::CGPathAddQuadCurveToPoint(
            p, std::ptr::null(),
            f64::from_bits(f.xmm[2]), f64::from_bits(f.xmm[3]),
            f64::from_bits(f.xmm[0]), f64::from_bits(f.xmm[1]),
        );
    }
}
crate::swift_entry!(obuntu_suif_path_quad, body_path_quad);

extern "C" fn body_path_curve(f: &mut abi::Frame) {
    let p = ensure_cgpath(f.self_);
    unsafe {
        path::CGPathAddCurveToPoint(
            p, std::ptr::null(),
            f64::from_bits(f.xmm[2]), f64::from_bits(f.xmm[3]),
            f64::from_bits(f.xmm[4]), f64::from_bits(f.xmm[5]),
            f64::from_bits(f.xmm[0]), f64::from_bits(f.xmm[1]),
        );
    }
}
crate::swift_entry!(obuntu_suif_path_curve, body_path_curve);

extern "C" fn body_path_arc(f: &mut abi::Frame) {
    let p = ensure_cgpath(f.self_);
    let cw = (f.arg(0) & 1) != 0;
    unsafe {
        path::CGPathAddArc(
            p, std::ptr::null(),
            f64::from_bits(f.xmm[0]), f64::from_bits(f.xmm[1]),
            f64::from_bits(f.xmm[2]), f64::from_bits(f.xmm[3]), f64::from_bits(f.xmm[4]),
            cw,
        );
    }
}
crate::swift_entry!(obuntu_suif_path_arc, body_path_arc);

extern "C" fn body_path_add_rect(f: &mut abi::Frame) {
    let p = ensure_cgpath(f.self_);
    let r = CGRect {
        origin: CGPoint { x: f64::from_bits(f.xmm[0]), y: f64::from_bits(f.xmm[1]) },
        size: CGSize { width: f64::from_bits(f.xmm[2]), height: f64::from_bits(f.xmm[3]) },
    };
    unsafe { path::CGPathAddRect(p, std::ptr::null(), r) };
}
crate::swift_entry!(obuntu_suif_path_add_rect, body_path_add_rect);

extern "C" fn body_path_add_ellipse(f: &mut abi::Frame) {
    let p = ensure_cgpath(f.self_);
    let r = CGRect {
        origin: CGPoint { x: f64::from_bits(f.xmm[0]), y: f64::from_bits(f.xmm[1]) },
        size: CGSize { width: f64::from_bits(f.xmm[2]), height: f64::from_bits(f.xmm[3]) },
    };
    unsafe { path::CGPathAddEllipseInRect(p, std::ptr::null(), r) };
}
crate::swift_entry!(obuntu_suif_path_add_ellipse, body_path_add_ellipse);

extern "C" fn body_path_close(f: &mut abi::Frame) {
    let p = ensure_cgpath(f.self_);
    unsafe { path::CGPathCloseSubpath(p) };
}
crate::swift_entry!(obuntu_suif_path_close, body_path_close);

extern "C" fn body_path_bbox(f: &mut abi::Frame) {
    let p = ensure_cgpath(f.self_);
    let r = unsafe { path::CGPathGetBoundingBox(p) };
    if f.indirect >= 0x1000 {
        wr64(f.indirect, r.origin.x.to_bits());
        wr64(f.indirect + 8, r.origin.y.to_bits());
        wr64(f.indirect + 16, r.size.width.to_bits());
        wr64(f.indirect + 24, r.size.height.to_bits());
    }
    f.xmm[0] = r.origin.x.to_bits();
    f.xmm[1] = r.origin.y.to_bits();
    f.xmm[2] = r.size.width.to_bits();
    f.xmm[3] = r.size.height.to_bits();
}
crate::swift_entry!(obuntu_suif_path_bbox, body_path_bbox);

extern "C" fn body_path_clone(f: &mut abi::Frame) {
    let p = ensure_cgpath(f.self_);
    let copy = unsafe { path::CGPathCreateMutableCopy(p) } as u64;
    if f.indirect >= 0x1000 { wr64(f.indirect, copy); }
    f.ret1(copy);
}
crate::swift_entry!(obuntu_suif_path_clone, body_path_clone);

// ---------------------------------------------------------------- SwiftUI.GraphicsContext

fn cgctx_from_gc(self_: u64) -> *mut std::ffi::c_void {
    let p = if self_ >= 0x1000 { rd64(self_) } else { 0 };
    if p >= 0x1000 { p as *mut std::ffi::c_void } else { std::ptr::null_mut() }
}

extern "C" fn body_gc_translate(f: &mut abi::Frame) {
    let ctx = cgctx_from_gc(f.self_);
    if !ctx.is_null() {
        unsafe { context::CGContextTranslateCTM(ctx, f64::from_bits(f.xmm[0]), f64::from_bits(f.xmm[1])) };
    }
}
crate::swift_entry!(obuntu_suif_gc_translate, body_gc_translate);

extern "C" fn body_gc_scale(f: &mut abi::Frame) {
    let ctx = cgctx_from_gc(f.self_);
    if !ctx.is_null() {
        unsafe { context::CGContextScaleCTM(ctx, f64::from_bits(f.xmm[0]), f64::from_bits(f.xmm[1])) };
    }
}
crate::swift_entry!(obuntu_suif_gc_scale, body_gc_scale);

extern "C" fn body_gc_rotate(f: &mut abi::Frame) {
    let ctx = cgctx_from_gc(f.self_);
    if !ctx.is_null() {
        unsafe { context::CGContextRotateCTM(ctx, f64::from_bits(f.xmm[0])) };
    }
}
crate::swift_entry!(obuntu_suif_gc_rotate, body_gc_rotate);

extern "C" fn body_gc_opacity(f: &mut abi::Frame) {
    let ctx = cgctx_from_gc(f.self_);
    if !ctx.is_null() {
        unsafe { context::CGContextSetAlpha(ctx, f64::from_bits(f.xmm[0])) };
    }
}
crate::swift_entry!(obuntu_suif_gc_opacity, body_gc_opacity);

extern "C" fn body_gc_clip_bbox(f: &mut abi::Frame) {
    let ctx = cgctx_from_gc(f.self_);
    let r = if !ctx.is_null() {
        unsafe { context::CGContextGetClipBoundingBox(ctx) }
    } else {
        CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize { width: 320.0, height: 240.0 },
        }
    };
    f.xmm[0] = r.origin.x.to_bits();
    f.xmm[1] = r.origin.y.to_bits();
    f.xmm[2] = r.size.width.to_bits();
    f.xmm[3] = r.size.height.to_bits();
}
crate::swift_entry!(obuntu_suif_gc_clip_bbox, body_gc_clip_bbox);

extern "C" fn body_gc_fill(f: &mut abi::Frame) {
    let ctx = cgctx_from_gc(f.self_);
    let p = f.arg(0) as *mut std::ffi::c_void;
    if !ctx.is_null() && !p.is_null() {
        unsafe {
            context::CGContextAddPath(ctx, p);
            context::CGContextFillPath(ctx);
        }
    }
}
crate::swift_entry!(obuntu_suif_gc_fill, body_gc_fill);

extern "C" fn body_gc_stroke(f: &mut abi::Frame) {
    let ctx = cgctx_from_gc(f.self_);
    let p = f.arg(0) as *mut std::ffi::c_void;
    if !ctx.is_null() && !p.is_null() {
        unsafe {
            context::CGContextAddPath(ctx, p);
            context::CGContextStrokePath(ctx);
        }
    }
}
crate::swift_entry!(obuntu_suif_gc_stroke, body_gc_stroke);

extern "C" fn body_gc_with_cg(f: &mut abi::Frame) {
    let ctx = cgctx_from_gc(f.self_);
    let func = f.arg(0);
    let ctx_closure = f.arg(1);
    if !ctx.is_null() && func >= 0x1000 {
        let mut sc = abi::SwiftCall { func, self_: ctx_closure, ..Default::default() };
        sc.gpr[0] = ctx as u64;
        abi::invoke(&mut sc);
        f.error = sc.error;
    }
}
crate::swift_entry!(obuntu_suif_gc_with_cg, body_gc_with_cg);

extern "C" fn body_gc_draw_layer(f: &mut abi::Frame) {
    let func = f.arg(0);
    let ctx_closure = f.arg(1);
    if func >= 0x1000 {
        let mut copy = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
        let mut sc = abi::SwiftCall { func, self_: ctx_closure, ..Default::default() };
        sc.gpr[0] = &mut copy as *mut u64 as u64;
        abi::invoke(&mut sc);
        f.error = sc.error;
    }
}
crate::swift_entry!(obuntu_suif_gc_draw_layer, body_gc_draw_layer);

// ---------------------------------------------------------------- SwiftUI.Text / KeyEquivalent / Font.Weight / OpenURLAction / Controls

extern "C" fn body_text_concat(f: &mut abi::Frame) {
    let a = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let b = stdlib::string_to_rust(f.arg(4), f.arg(5));
    let (w0, w1) = stdlib::rust_to_string(&format!("{a}{b}"));
    f.ret4(w0, w1, 0, 0);
}
crate::swift_entry!(obuntu_suif_text_concat, body_text_concat);

extern "C" fn body_text_pass(f: &mut abi::Frame) {
    if f.self_ >= 0x1000 {
        f.ret4(rd64(f.self_), rd64(f.self_ + 8), rd64(f.self_ + 16), rd64(f.self_ + 24));
    } else {
        f.ret4(0, 0, 0, 0);
    }
}
crate::swift_entry!(obuntu_suif_text_pass, body_text_pass);

extern "C" fn body_text_from_res(f: &mut abi::Frame) {
    let s = if f.arg(0) >= 0x1000 {
        stdlib::string_to_rust(rd64(f.arg(0)), rd64(f.arg(0) + 8))
    } else {
        stdlib::string_to_rust(f.arg(0), f.arg(1))
    };
    let (w0, w1) = stdlib::rust_to_string(&s);
    f.ret4(w0, w1, 0, 0);
}
crate::swift_entry!(obuntu_suif_text_from_res, body_text_from_res);

extern "C" fn body_text_date(f: &mut abi::Frame) {
    let (w0, w1) = stdlib::rust_to_string("0:00");
    f.ret4(w0, w1, 0, 0);
}
crate::swift_entry!(obuntu_suif_text_date, body_text_date);

extern "C" fn body_ke_const<const C: u32>(f: &mut abi::Frame) {
    let mut buf = [0u8; 4];
    let s = char::from_u32(C).unwrap_or(' ').encode_utf8(&mut buf);
    let (w0, w1) = stdlib::rust_to_string(s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_suif_ke_up, body_ke_const::<0xF700>);
crate::swift_entry!(obuntu_suif_ke_down, body_ke_const::<0xF701>);
crate::swift_entry!(obuntu_suif_ke_tab, body_ke_const::<0x0009>);
crate::swift_entry!(obuntu_suif_ke_space, body_ke_const::<0x0020>);
crate::swift_entry!(obuntu_suif_ke_del, body_ke_const::<0x007F>);
crate::swift_entry!(obuntu_suif_ke_delfwd, body_ke_const::<0xF728>);
crate::swift_entry!(obuntu_suif_ke_home, body_ke_const::<0xF729>);
crate::swift_entry!(obuntu_suif_ke_end, body_ke_const::<0xF72B>);
crate::swift_entry!(obuntu_suif_ke_pgup, body_ke_const::<0xF72C>);
crate::swift_entry!(obuntu_suif_ke_pgdn, body_ke_const::<0xF72D>);

extern "C" fn body_fw_const<const W: i64>(f: &mut abi::Frame) {
    let v = (W as f64 / 100.0).to_bits();
    f.xmm[0] = v;
    f.ret1(v);
}
crate::swift_entry!(obuntu_suif_fw_ultralight, body_fw_const::<-80>);
crate::swift_entry!(obuntu_suif_fw_thin, body_fw_const::<-60>);
crate::swift_entry!(obuntu_suif_fw_light, body_fw_const::<-40>);
crate::swift_entry!(obuntu_suif_fw_heavy, body_fw_const::<56>);
crate::swift_entry!(obuntu_suif_fw_black, body_fw_const::<62>);

extern "C" fn body_open_url(f: &mut abi::Frame) {
    let url_ptr = f.arg(0);
    let url_obj = if url_ptr >= 0x1000 { rd64(url_ptr) } else { 0 };
    if url_obj >= 0x1000 {
        let ws_cls = objc::class_by_name("NSWorkspace");
        if ws_cls != 0 {
            let ws = unsafe { objc::msg_send(ws_cls, "sharedWorkspace", &[]) };
            if ws != 0 {
                unsafe { objc::msg_send(ws, "openURL:", &[url_obj]) };
            }
        }
    }
}
crate::swift_entry!(obuntu_suif_open_url, body_open_url);

extern "C" fn body_make_textfield(f: &mut abi::Frame) {
    let is_swift_str = |w0: u64, w1: u64| -> bool {
        let small = ((w1 >> 60) & 0xf) == 0xe && ((w1 >> 56) & 0xf) <= 15;
        let large = (w0 & 0x0000_ffff_ffff_ffff) <= 65536
            && (w1 & 0x00ff_ffff_ffff_ffff) >= 0x10000
            && (w1 & 0x00ff_ffff_ffff_ffff) < 0x0000_7fff_ffff_0000;
        small || large
    };
    let mut placeholder = if is_swift_str(f.arg(0), f.arg(1)) {
        stdlib::string_to_rust(f.arg(0), f.arg(1))
    } else if f.arg(0) >= 0x1000 && (f.arg(0) & 7) == 0 {
        let w0 = rd64(f.arg(0));
        let w1 = rd64(f.arg(0) + 8);
        if is_swift_str(w0, w1) {
            stdlib::string_to_rust(w0, w1)
        } else {
            String::new()
        }
    } else {
        String::new()
    };
    let mut binding_id = 0u64;
    for i in 1..6 {
        let cand = f.arg(i);
        if swiftui::is_valid_binding(cand) {
            binding_id = cand;
            // Check following args for an optional prompt: Text?
            if placeholder.is_empty() && i + 2 < 6 && is_swift_str(f.arg(i + 1), f.arg(i + 2)) {
                placeholder = stdlib::string_to_rust(f.arg(i + 1), f.arg(i + 2));
            }
            break;
        }
    }
    let h = swiftui::store_ui_node(swiftui::UiNode::TextField { placeholder, binding_id, secure: false });
    if f.indirect >= 0x1000 { wr64(f.indirect, h); }
    f.ret1(h);
}
crate::swift_entry!(obuntu_suif_make_textfield, body_make_textfield);

extern "C" fn body_make_box(f: &mut abi::Frame) {
    let h = swiftui::store_ui_node(swiftui::UiNode::Empty);
    if f.indirect >= 0x1000 { wr64(f.indirect, h); }
    f.ret1(h);
}
crate::swift_entry!(obuntu_suif_make_box, body_make_box);

extern "C" fn body_view_mod_copy(f: &mut abi::Frame) {
    let ty = f.arg(0);
    let sz = if ty >= 0x1000 { metadata::size_of(ty).min(256) } else { 8 };
    if f.indirect >= 0x1000 && f.self_ >= 0x1000 && sz > 0 {
        unsafe { std::ptr::copy_nonoverlapping(f.self_ as *const u8, f.indirect as *mut u8, sz) };
    }
    f.ret1(if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 });
}
crate::swift_entry!(obuntu_suif_view_mod_copy, body_view_mod_copy);

extern "C" fn body_view_opaque(f: &mut abi::Frame) {
    let h = if f.self_ >= 0x1000 {
        let v = rd64(f.self_);
        if swiftui::load_ui_node(v).is_some() { v } else { swiftui::store_ui_node(swiftui::UiNode::Empty) }
    } else {
        swiftui::store_ui_node(swiftui::UiNode::Empty)
    };
    if f.indirect >= 0x1000 { wr64(f.indirect, h); }
    f.ret1(h);
}
crate::swift_entry!(obuntu_suif_view_opaque, body_view_opaque);

extern "C" fn body_f64_const<const NUM: i64, const DEN: i64>(f: &mut abi::Frame) {
    let v = (NUM as f64 / DEN as f64).to_bits();
    f.xmm[0] = v;
    f.ret1(v);
}
crate::swift_entry!(obuntu_suif_f64_2, body_f64_const::<2, 1>);
crate::swift_entry!(obuntu_suif_f64_half, body_f64_const::<1, 2>);

extern "C" fn body_bool_false(f: &mut abi::Frame) { f.ret1(0); }
crate::swift_entry!(obuntu_suif_bool_false, body_bool_false);

extern "C" fn body_eq_u64(f: &mut abi::Frame) { f.ret1((f.arg(0) == f.arg(1)) as u64); }
crate::swift_entry!(obuntu_suif_eq_u64, body_eq_u64);

extern "C" fn body_identity_arg0(f: &mut abi::Frame) { f.ret2(f.arg(0), f.arg(1)); }
crate::swift_entry!(obuntu_suif_identity_arg0, body_identity_arg0);

extern "C" fn body_opt_none(f: &mut abi::Frame) {
    if f.indirect >= 0x1000 {
        wr64(f.indirect, 0);
        wr64(f.indirect + 8, 1);
    }
    f.ret2(0, 1);
}
crate::swift_entry!(obuntu_suif_opt_none, body_opt_none);

extern "C" fn body_noop(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_suif_noop, body_noop);

extern "C" fn body_modify_resume(_buf: u64, _yielded: u64) {}
extern "C" fn body_modify_self(f: &mut abi::Frame) {
    f.ret2(body_modify_resume as *const () as u64, f.self_);
}
crate::swift_entry!(obuntu_suif_modify_self, body_modify_self);

extern "C" fn body_zero(f: &mut abi::Frame) {
    if f.indirect >= 0x1000 {
        unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, 32) };
    }
    f.ret2(0, 0);
}
crate::swift_entry!(obuntu_suif_zero, body_zero);

pub fn resolve(name: &str) -> Option<u64> {
    if !name.starts_with("_$s7SwiftUI") {
        return None;
    }
    let hit = match name {
        "_$s7SwiftUI14GeometryEffectPAAE14_affectsLayoutSbvgZ"
        | "_$s7SwiftUI14NavigationPathV7isEmptySbvg"
        | "_$s7SwiftUI15DynamicTypeSizeO015isAccessibilityE0Sbvg"
        | "_$s7SwiftUI17EnvironmentValuesV11isSearchingSbvg"
        | "_$s7SwiftUI17EnvironmentValuesV16allowsTighteningSbvg"
        | "_$s7SwiftUI17EnvironmentValuesV25accessibilityReduceMotionSbvg"
        | "_$s7SwiftUI17EnvironmentValuesV29accessibilityShowButtonShapesSbvg"
        | "_$s7SwiftUI17EnvironmentValuesV29accessibilityVoiceOverEnabledSbvg"
        | "_$s7SwiftUI17EnvironmentValuesV31accessibilityReduceTransparencySbvg"
        | "_$s7SwiftUI19NSViewRepresentablePAAE35_invalidatesSizeOnConstraintChangesSbvgZ"
        | "_$s7SwiftUI24ButtonStyleConfigurationV9isPressedSbvg"
        | "_$s7SwiftUI26CustomizableToolbarContentPAAE6hiddenyQrSbF"
        | "_$s7SwiftUI29NSViewControllerRepresentablePAAE35_invalidatesSizeOnConstraintChangesSbvgZ"
        | "_$s7SwiftUI5GlassV11interactiveyACSbF" => crate::entry_addr!(obuntu_suif_bool_false),
        "_$s7SwiftUI17EnvironmentValuesV12displayScale12CoreGraphics7CGFloatVvg" => crate::entry_addr!(obuntu_suif_f64_2),
        "_$s7SwiftUI17EnvironmentValuesV11pixelLength12CoreGraphics7CGFloatVvg" => crate::entry_addr!(obuntu_suif_f64_half),
        "_$s7SwiftUI4FontV6WeightV5blackAEvgZ" => crate::entry_addr!(obuntu_suif_fw_black),
        "_$s7SwiftUI4FontV6WeightV5heavyAEvgZ" => crate::entry_addr!(obuntu_suif_fw_heavy),
        "_$s7SwiftUI4FontV6WeightV5lightAEvgZ" => crate::entry_addr!(obuntu_suif_fw_light),
        "_$s7SwiftUI4FontV6WeightV4thinAEvgZ" => crate::entry_addr!(obuntu_suif_fw_thin),
        "_$s7SwiftUI4FontV6WeightV10ultraLightAEvgZ" => crate::entry_addr!(obuntu_suif_fw_ultralight),
        "_$s7SwiftUI15GraphicsContextV16clipBoundingRectSo6CGRectVvg" => crate::entry_addr!(obuntu_suif_gc_clip_bbox),
        "_$s7SwiftUI15GraphicsContextV9drawLayer7contentyyACzKXE_tKF" => crate::entry_addr!(obuntu_suif_gc_draw_layer),
        "_$s7SwiftUI15GraphicsContextV4fill_4with5styleyAA4PathV_AC7ShadingVAA9FillStyleVtF" => crate::entry_addr!(obuntu_suif_gc_fill),
        "_$s7SwiftUI15GraphicsContextV7opacitySdvs" => crate::entry_addr!(obuntu_suif_gc_opacity),
        "_$s7SwiftUI15GraphicsContextV6rotate2byyAA5AngleV_tF" => crate::entry_addr!(obuntu_suif_gc_rotate),
        "_$s7SwiftUI15GraphicsContextV7scaleBy1x1yy04CoreC07CGFloatV_AItF" => crate::entry_addr!(obuntu_suif_gc_scale),
        "_$s7SwiftUI15GraphicsContextV6stroke_4with5styleyAA4PathV_AC7ShadingVAA11StrokeStyleVtF"
        | "_$s7SwiftUI15GraphicsContextV6stroke_4with9lineWidthyAA4PathV_AC7ShadingV04CoreC07CGFloatVtF" => crate::entry_addr!(obuntu_suif_gc_stroke),
        "_$s7SwiftUI15GraphicsContextV11translateBy1x1yy04CoreC07CGFloatV_AItF" => crate::entry_addr!(obuntu_suif_gc_translate),
        "_$s7SwiftUI15GraphicsContextV13withCGContext7contentyySo0F3RefaKXE_tKF" => crate::entry_addr!(obuntu_suif_gc_with_cg),
        "_$s7SwiftUI13KeyEquivalentVyACSJcfC" => crate::entry_addr!(obuntu_suif_identity_arg0),
        "_$s7SwiftUI13KeyEquivalentV6deleteACvgZ" => crate::entry_addr!(obuntu_suif_ke_del),
        "_$s7SwiftUI13KeyEquivalentV13deleteForwardACvgZ" => crate::entry_addr!(obuntu_suif_ke_delfwd),
        "_$s7SwiftUI13KeyEquivalentV9downArrowACvgZ" => crate::entry_addr!(obuntu_suif_ke_down),
        "_$s7SwiftUI13KeyEquivalentV3endACvgZ" => crate::entry_addr!(obuntu_suif_ke_end),
        "_$s7SwiftUI13KeyEquivalentV4homeACvgZ" => crate::entry_addr!(obuntu_suif_ke_home),
        "_$s7SwiftUI13KeyEquivalentV8pageDownACvgZ" => crate::entry_addr!(obuntu_suif_ke_pgdn),
        "_$s7SwiftUI13KeyEquivalentV6pageUpACvgZ" => crate::entry_addr!(obuntu_suif_ke_pgup),
        "_$s7SwiftUI13KeyEquivalentV5spaceACvgZ" => crate::entry_addr!(obuntu_suif_ke_space),
        "_$s7SwiftUI13KeyEquivalentV3tabACvgZ" => crate::entry_addr!(obuntu_suif_ke_tab),
        "_$s7SwiftUI13KeyEquivalentV7upArrowACvgZ" => crate::entry_addr!(obuntu_suif_ke_up),
        "_$s7SwiftUI10DatePickerV9selection19displayedComponents5labelACyxGAA7BindingVy10Foundation0C0VG_AA0cdG0VxyXEtcfC"
        | "_$s7SwiftUI10DatePickerV9selection2in19displayedComponents5labelACyxGAA7BindingVy10Foundation0C0VG_s16PartialRangeFromVyAMGAA0cdH0VxyXEtcfC"
        | "_$s7SwiftUI10DatePickerVA2A4TextVRszrlE_9selection19displayedComponentsACyAEGqd___AA7BindingVy10Foundation0C0VGAA0cdH0VtcSyRd__lufC"
        | "_$s7SwiftUI10DatePickerVA2A4TextVRszrlE_9selection2in19displayedComponentsACyAEGqd___AA7BindingVy10Foundation0C0VGSNyANGAA0cdI0VtcSyRd__lufC"
        | "_$s7SwiftUI12ProgressViewV5value5total5label17currentValueLabelACyxq_Gqd__Sg_qd__xyXEq_yXEtcSBRd__lufC"
        | "_$s7SwiftUI12ProgressViewV5value5total5labelACyxAA05EmptyD0VGqd__Sg_qd__xyXEtcAHRs_SBRd__lufC"
        | "_$s7SwiftUI12ProgressViewV_5value5totalACyAA4TextVAA05EmptyD0VGAA18LocalizedStringKeyV_qd__Sgqd__tcAGRszAIRs_SBRd__lufC"
        | "_$s7SwiftUI12ProgressViewV_5value5totalACyAA4TextVAA05EmptyD0VGqd___qd_0_Sgqd_0_tcAGRszAIRs_SyRd__SBRd_0_r0_lufC"
        | "_$s7SwiftUI14LabeledContentVA2A4TextVRszAA4ViewR_rlE_7contentACyAEq_Gqd___q_yXEtcSyRd__lufC"
        | "_$s7SwiftUI14LabeledContentVA2A4TextVRszAERs_rlE_5valueACyA2EGqd___qd_0_tcSyRd__SyRd_0_r0_lufC"
        | "_$s7SwiftUI14NavigationLinkV11destination5labelACyxq_Gq__xyXEtcfC"
        | "_$s7SwiftUI14NavigationLinkVAAs5NeverORs_rlE5value5labelACyxAEGqd__Sg_xyXEtcSHRd__lufC"
        | "_$s7SwiftUI14NavigationLinkVAAs5NeverORs_rlE_5valueACyAA4TextVAEGqd___qd_0_SgtcAHRszSyRd__SHRd_0_r0_lufC"
        | "_$s7SwiftUI15NavigationStackV4path4rootACyAA0C4PathVq_GAA7BindingVyAGG_q_yXEtcAGRszrlufC"
        | "_$s7SwiftUI15NavigationStackV4path4rootACyxq_GAA7BindingVyxG_q_yXEtcSMRzSkRzSmRzSH7ElementSTRpzrlufC"
        | "_$s7SwiftUI15NavigationStackV4rootACyAA0C4PathVq_Gq_yXE_tcAFRszrlufC"
        | "_$s7SwiftUI4LinkV11destination5labelACyxG10Foundation3URLV_xyXEtcfC"
        | "_$s7SwiftUI4LinkVA2A4TextVRszrlE_11destinationACyAEGqd___10Foundation3URLVtcSyRd__lufC"
        | "_$s7SwiftUI4MenuV7content5label13primaryActionACyxq_Gq_yXE_xyXEyyctcfC"
        | "_$s7SwiftUI4MenuV7content5labelACyxq_Gq_yXE_xyXEtcfC"
        | "_$s7SwiftUI4MenuV_7contentACyAA4TextVq_Gqd___q_yXEtcAFRszSyRd__lufC"
        | "_$s7SwiftUI5LabelV5title4iconACyxq_GxyXE_q_yXEtcfC"
        | "_$s7SwiftUI5LabelVA2A4TextVRszAA5ImageVRs_rlE_5imageACyAeGGAA18LocalizedStringKeyV_SStcfC"
        | "_$s7SwiftUI7SectionVA2A4TextVRszAA4ViewR_AA05EmptyE0VRs0_rlE_7contentACyAEq_AHGqd___q_yXEtcSyRd__lufC"
        | "_$s7SwiftUI7SectionVA2A4ViewRzAaDR_AA05EmptyD0VRs0_rlE10isExpanded7content6headerACyxq_AFGAA7BindingVySbG_q_yXExyXEtcfC"
        | "_$s7SwiftUI7SectionVA2A4ViewRzAaDR_AA05EmptyD0VRs0_rlE6header7contentACyxq_AFGx_q_yXEtcfC"
        | "_$s7SwiftUI7SectionVA2A4ViewRzAaDR_AaDR0_rlE6header6footer7contentACyxq_q0_Gx_q0_q_yXEtcfC"
        | "_$s7SwiftUI7SectionVA2A9EmptyViewVRszAA0E0R_AERs0_rlE7contentACyAEq_AEGq_yXE_tcfC"
        | "_$s7SwiftUI7SectionVA2A9EmptyViewVRszAA0E0R_AaFR0_rlE6footer7contentACyAEq_q0_Gq0__q_yXEtcfC" => crate::entry_addr!(obuntu_suif_make_box),
        "_$s7SwiftUI11SecureFieldVA2A4TextVRszrlE_4text6promptACyAEGqd___AA7BindingVySSGAESgtcSyRd__lufC"
        | "_$s7SwiftUI11SecureFieldVA2A4TextVRszrlE_4text8onCommitACyAEGAA18LocalizedStringKeyV_AA7BindingVySSGyyctcfC"
        | "_$s7SwiftUI9TextFieldV4text6prompt4axis5labelACyxGAA7BindingVySSG_AA0C0VSgAA4AxisOxyXEtcfC"
        | "_$s7SwiftUI9TextFieldVA2A0C0VRszrlE_4text16onEditingChanged0F6CommitACyAEGqd___AA7BindingVySSGySbcyyctcSyRd__lufC"
        | "_$s7SwiftUI9TextFieldVA2A0C0VRszrlE_4text4axisACyAEGqd___AA7BindingVySSGAA4AxisOtcSyRd__lufC"
        | "_$s7SwiftUI9TextFieldVA2A0C0VRszrlE_4text6promptACyAEGqd___AA7BindingVySSGAESgtcSyRd__lufC"
        | "_$s7SwiftUI9TextFieldVA2A0C0VRszrlE_5value6format6promptACyAEGqd___AA7BindingVy11FormatInputQyd_0_Gqd_0_AESgtcSyRd__10Foundation09ParseableI5StyleRd_0_SS0I6OutputRtd_0_r0_lufC"
        | "_$s7SwiftUI9TextFieldVA2A0C0VRszrlE_5value9formatter16onEditingChanged0G6CommitACyAEGAA18LocalizedStringKeyV_AA7BindingVyqd__GSo11NSFormatterCySbcyyctclufC" => crate::entry_addr!(obuntu_suif_make_textfield),
        "_$s7SwiftUI10AnimatablePA2A05EmptyC4DataV0cE0RtzrlE010animatableE0AEvM" => crate::entry_addr!(obuntu_suif_modify_self),
        "_$s7SwiftUI10FocusStateV7BindingV12wrappedValuexvs"
        | "_$s7SwiftUI12WidgetBundleP0C3KitE4mainyyFZ"
        | "_$s7SwiftUI13DismissActionV14callAsFunctionyyF"
        | "_$s7SwiftUI13ImageRendererC5scale12CoreGraphics7CGFloatVvs"
        | "_$s7SwiftUI15DynamicPropertyPAAE6updateyyF"
        | "_$s7SwiftUI15GraphicsContextV9blendModeAC05BlendF0Vvs"
        | "_$s7SwiftUI16LayoutPropertiesV16stackOrientationAA4AxisOSgvs"
        | "_$s7SwiftUI17EnvironmentValuesV10imageScaleAA5ImageV0F0Ovs"
        | "_$s7SwiftUI17EnvironmentValuesV10scenePhaseAA05SceneF0Ovs"
        | "_$s7SwiftUI17EnvironmentValuesV11accentColorAA0F0VSgvs"
        | "_$s7SwiftUI17EnvironmentValuesV11colorSchemeAA05ColorF0Ovs"
        | "_$s7SwiftUI17EnvironmentValuesV11controlSizeAA07ControlF0Ovs"
        | "_$s7SwiftUI17EnvironmentValuesV11lineSpacing12CoreGraphics7CGFloatVvs"
        | "_$s7SwiftUI17EnvironmentValuesV12displayScale12CoreGraphics7CGFloatVvs"
        | "_$s7SwiftUI17EnvironmentValuesV13appearsActiveSbvs"
        | "_$s7SwiftUI17EnvironmentValuesV14truncationModeAA4TextV010TruncationF0Ovs"
        | "_$s7SwiftUI17EnvironmentValuesV15dynamicTypeSizeAA07DynamicfG0Ovs"
        | "_$s7SwiftUI17EnvironmentValuesV15foregroundColorAA0F0VSgvs"
        | "_$s7SwiftUI17EnvironmentValuesV15layoutDirectionAA06LayoutF0Ovs"
        | "_$s7SwiftUI17EnvironmentValuesV15textContentTypeSSSgvs"
        | "_$s7SwiftUI17EnvironmentValuesV16allowsTighteningSbvs"
        | "_$s7SwiftUI17EnvironmentValuesV17contentTransitionAA07ContentF0Vvs"
        | "_$s7SwiftUI17EnvironmentValuesV17verticalSizeClassAA013UserInterfacefG0OSgvs"
        | "_$s7SwiftUI17EnvironmentValuesV18_buttonBorderShapeAA06ButtonfG0Vvs"
        | "_$s7SwiftUI17EnvironmentValuesV18controlActiveStateAA07ControlfG0Ovs"
        | "_$s7SwiftUI17EnvironmentValuesV18minimumScaleFactor12CoreGraphics7CGFloatVvs"
        | "_$s7SwiftUI17EnvironmentValuesV19horizontalSizeClassAA013UserInterfacefG0OSgvs"
        | "_$s7SwiftUI17EnvironmentValuesV19symbolRenderingModeAA06SymbolfG0VSgvs"
        | "_$s7SwiftUI17EnvironmentValuesV20backgroundProminenceAA010BackgroundF0Vvs"
        | "_$s7SwiftUI17EnvironmentValuesV22multilineTextAlignmentAA0fG0Ovs"
        | "_$s7SwiftUI17EnvironmentValuesV23defaultMinListRowHeight12CoreGraphics7CGFloatVvs"
        | "_$s7SwiftUI17EnvironmentValuesV23menuIndicatorVisibilityAA0G0Ovs"
        | "_$s7SwiftUI17EnvironmentValuesV4fontAA4FontVSgvs"
        | "_$s7SwiftUI17EnvironmentValuesV4tintAA13AnyShapeStyleVSgvs"
        | "_$s7SwiftUI17EnvironmentValuesV6locale10Foundation6LocaleVvs"
        | "_$s7SwiftUI17EnvironmentValuesV7openURLAA13OpenURLActionVvs"
        | "_$s7SwiftUI17EnvironmentValuesV8textCaseAA4TextV0F0OSgvs"
        | "_$s7SwiftUI17EnvironmentValuesV9isEnabledSbvs"
        | "_$s7SwiftUI17EnvironmentValuesV9lineLimitSiSgvs"
        | "_$s7SwiftUI17EnvironmentValuesV9tintColorAA0F0VSgvs"
        | "_$s7SwiftUI23AccessibilityFocusStateV12wrappedValuexvs"
        | "_$s7SwiftUI33PrimitiveButtonStyleConfigurationV7triggeryyF"
        | "_$s7SwiftUI7ForEachV7contentyq0_7ElementQzcvs" => crate::entry_addr!(obuntu_suif_noop),
        "_$s7SwiftUI13OpenURLActionV14callAsFunction_10completiony10Foundation3URLV_ySbctF"
        | "_$s7SwiftUI13OpenURLActionV14callAsFunction_12prefersInAppy10Foundation3URLV_SbtF"
        | "_$s7SwiftUI13OpenURLActionV14callAsFunctionyy10Foundation3URLVF" => crate::entry_addr!(obuntu_suif_open_url),
        "_$s7SwiftUI10TransitionPAAE9animationyQrAA9AnimationVSgF"
        | "_$s7SwiftUI13ImageRendererC02nsC0So7NSImageCSgvg"
        | "_$s7SwiftUI17EnvironmentValuesV11accentColorAA0F0VSgvg"
        | "_$s7SwiftUI17EnvironmentValuesV17verticalSizeClassAA013UserInterfacefG0OSgvg"
        | "_$s7SwiftUI17EnvironmentValuesV18backgroundMaterialAA0F0VSgvg"
        | "_$s7SwiftUI17EnvironmentValuesV19horizontalSizeClassAA013UserInterfacefG0OSgvg"
        | "_$s7SwiftUI17EnvironmentValuesV19symbolRenderingModeAA06SymbolfG0VSgvg"
        | "_$s7SwiftUI17EnvironmentValuesV8textCaseAA4TextV0F0OSgvg"
        | "_$s7SwiftUI17EnvironmentValuesV9tintColorAA0F0VSgvg"
        | "_$s7SwiftUI19NSViewRepresentablePAAE12sizeThatFits_6nsView7contextSo6CGSizeVSgAA08ProposedI4SizeV_0C4TypeQzAA0cD7ContextVyxGtF"
        | "_$s7SwiftUI21ControlWidgetTemplateP0D3KitE4tintyQrAA5ColorVSgF"
        | "_$s7SwiftUI24ButtonStyleConfigurationV4roleAA0C4RoleVSgvg"
        | "_$s7SwiftUI29NSViewControllerRepresentablePAAE12sizeThatFits_06nsViewD07contextSo6CGSizeVSgAA08ProposedJ4SizeV_0cD4TypeQzAA0cdE7ContextVyxGtF"
        | "_$s7SwiftUI30ProgressViewStyleConfigurationV17fractionCompletedSdSgvg"
        | "_$s7SwiftUI33PrimitiveButtonStyleConfigurationV4roleAA0D4RoleVSgvg"
        | "_$s7SwiftUI5AlertV6ButtonV6cancelyAEyycSgFZ"
        | "_$s7SwiftUI5GlassV4tintyAcA5ColorVSgF" => crate::entry_addr!(obuntu_suif_opt_none),
        "_$s7SwiftUI4PathV10addEllipse2in9transformySo6CGRectV_So17CGAffineTransformVtF" => crate::entry_addr!(obuntu_suif_path_add_ellipse),
        "_$s7SwiftUI4PathV7addRect_9transformySo6CGRectV_So17CGAffineTransformVtF" => crate::entry_addr!(obuntu_suif_path_add_rect),
        "_$s7SwiftUI4PathV6addArc6center6radius10startAngle03endI09clockwise9transformySo7CGPointV_12CoreGraphics7CGFloatVAA0I0VAQSbSo17CGAffineTransformVtF" => crate::entry_addr!(obuntu_suif_path_arc),
        "_$s7SwiftUI4PathV12boundingRectSo6CGRectVvg" => crate::entry_addr!(obuntu_suif_path_bbox),
        "_$s7SwiftUI4PathVyACSo9CGPathRefacfC" => crate::entry_addr!(obuntu_suif_path_cg),
        "_$s7SwiftUI4PathV10normalized6eoFillACSb_tF"
        | "_$s7SwiftUI4PathV11subtracting_6eoFillA2C_SbtF"
        | "_$s7SwiftUI4PathV5union_6eoFillA2C_SbtF"
        | "_$s7SwiftUI4PathV8applyingyACSo17CGAffineTransformVF" => crate::entry_addr!(obuntu_suif_path_clone),
        "_$s7SwiftUI4PathV12closeSubpathyyF" => crate::entry_addr!(obuntu_suif_path_close),
        "_$s7SwiftUI4PathVyACyACzXEcfC" => crate::entry_addr!(obuntu_suif_path_closure),
        "_$s7SwiftUI4PathV8addCurve2to8control18control2ySo7CGPointV_A2ItF" => crate::entry_addr!(obuntu_suif_path_curve),
        "_$s7SwiftUI4PathV9ellipseInACSo6CGRectV_tcfC" => crate::entry_addr!(obuntu_suif_path_ellipse),
        "_$s7SwiftUI4PathVACycfC" => crate::entry_addr!(obuntu_suif_path_empty),
        "_$s7SwiftUI4PathV7addLine2toySo7CGPointV_tF" => crate::entry_addr!(obuntu_suif_path_line),
        "_$s7SwiftUI4PathV4move2toySo7CGPointV_tF" => crate::entry_addr!(obuntu_suif_path_move),
        "_$s7SwiftUI4PathV12addQuadCurve2to7controlySo7CGPointV_AHtF" => crate::entry_addr!(obuntu_suif_path_quad),
        "_$s7SwiftUI16RoundedRectangleV4path2inAA4PathVSo6CGRectV_tF"
        | "_$s7SwiftUI4PathV11roundedRect11cornerRadii5styleACSo6CGRectV_AA015RectangleCornerG0VAA07RoundedK5StyleOtcfC"
        | "_$s7SwiftUI4PathVyACSo6CGRectVcfC"
        | "_$s7SwiftUI9RectangleV4path2inAA4PathVSo6CGRectV_tF" => crate::entry_addr!(obuntu_suif_path_rect),
        "_$s7SwiftUI4TextV1poiyA2C_ACtFZ" => crate::entry_addr!(obuntu_suif_text_concat),
        "_$s7SwiftUI4TextV_5styleAC10Foundation4DateV_AC0F5StyleVtcfC"
        | "_$s7SwiftUI4TextV_6formatAC11FormatInputQz_xtc10Foundation0E5StyleRzSQAFRQSS0E6OutputRtzlufC"
        | "_$s7SwiftUI4TextVyAC10Foundation12DateIntervalVcfC" => crate::entry_addr!(obuntu_suif_text_date),
        "_$s7SwiftUI4TextVyAC10Foundation23LocalizedStringResourceVcfC" => crate::entry_addr!(obuntu_suif_text_from_res),
        "_$s7SwiftUI4TextV14baselineOffsetyAC12CoreGraphics7CGFloatVF"
        | "_$s7SwiftUI4TextV18accessibilityLabelyACxSyRzlF"
        | "_$s7SwiftUI4TextV4boldACyF"
        | "_$s7SwiftUI4TextV4boldyACSbF" => crate::entry_addr!(obuntu_suif_text_pass),
        "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE17accessibilityHintyACyxAEGAA4TextVF"
        | "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE17accessibilityHintyACyxAEGqd__SyRd__lF"
        | "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE18accessibilityLabelyACyxAEGqd__SyRd__lF"
        | "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE18accessibilityValueyACyxAEGAA4TextVF"
        | "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE18accessibilityValueyACyxAEGqd__SyRd__lF"
        | "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE19accessibilityAction5named_ACyxAEGAA4TextV_yyctF"
        | "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE19accessibilityActionyACyxAEGAA0eI4KindV_yyctF"
        | "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE22accessibilityAddTraitsyACyxAEGAA0eJ0VF"
        | "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE23accessibilityIdentifieryACyxAEGSSF"
        | "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE29accessibilityAdjustableActionyACyxAEGyAA0E19AdjustmentDirectionOcF"
        | "_$s7SwiftUI4ViewPAAE17accessibilityHintyAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGAA4TextVF"
        | "_$s7SwiftUI4ViewPAAE17accessibilityHintyAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGqd__SyRd__lF"
        | "_$s7SwiftUI4ViewPAAE18accessibilityLabelyAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGAA4TextVF"
        | "_$s7SwiftUI4ViewPAAE18accessibilityLabelyAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGqd__SyRd__lF"
        | "_$s7SwiftUI4ViewPAAE18accessibilityValueyAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGqd__SyRd__lF"
        | "_$s7SwiftUI4ViewPAAE19accessibilityAction5named_AA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGAA4TextV_yyctF"
        | "_$s7SwiftUI4ViewPAAE22accessibilityAddTraitsyAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGAA0iF0VF" => crate::entry_addr!(obuntu_suif_view_mod_copy),
        "_$s7SwiftUI4ViewP08_MapKit_aB0E02onD12CameraChange9frequency_QrAD0dG15UpdateFrequencyV_yAD0dgJ7ContextVctF"
        | "_$s7SwiftUI4ViewP08_MapKit_aB0E8mapStyleyQrAD0dG0VF"
        | "_$s7SwiftUI4ViewP6ChartsE10chartXAxis7contentQrqd__yXE_tAD11AxisContentRd__lF"
        | "_$s7SwiftUI4ViewP6ChartsE10chartXAxisyQrAA10VisibilityOF"
        | "_$s7SwiftUI4ViewP6ChartsE10chartYAxis7contentQrqd__yXE_tAD11AxisContentRd__lF"
        | "_$s7SwiftUI4ViewP6ChartsE11chartLegendyQrAA10VisibilityOF"
        | "_$s7SwiftUI4ViewP6ChartsE11chartXScale6domain4typeQrqd___AD9ScaleTypeVSgtAD0I6DomainRd__lF"
        | "_$s7SwiftUI4ViewP6ChartsE11chartYScale6domain4typeQrqd___AD9ScaleTypeVSgtAD0I6DomainRd__lF"
        | "_$s7SwiftUI4ViewP6ChartsE12chartOverlay9alignment7contentQrAA9AlignmentV_qd__AD10ChartProxyVctAaBRd__lF" => crate::entry_addr!(obuntu_suif_view_opaque),
        "_$s7SwiftUI014_VariadicView_D4RootPAAE05_makeD4List4root6inputs4bodyAA01_dG7OutputsVAA11_GraphValueVyxG_AA01_dG6InputsVAiA01_L0V_ANtctFZ"
        | "_$s7SwiftUI019_VariadicView_MultiD4RootPAAE05_makeD04root6inputs4bodyAA01_D7OutputsVAA11_GraphValueVyxG_AA01_D6InputsVAA01_d4ListK0VAA01_L0V_ANtXEtFZ"
        | "_$s7SwiftUI019_VariadicView_MultiD4RootPAAE14_viewListCount6inputs4bodySiSgAA01_dhI6InputsV_AgIXEtFZ"
        | "_$s7SwiftUI10AnimatablePA2A05EmptyC4DataV0cE0RtzrlE05_makeC05value6inputsyAA11_GraphValueVyxGz_AA01_I6InputsVtFZ"
        | "_$s7SwiftUI10AnimatablePAAE05_makeC05value6inputsyAA11_GraphValueVyxGz_AA01_G6InputsVtFZ"
        | "_$s7SwiftUI10AnyGestureVyACyxGqd__c5ValueQyd__RszAA0D0Rd__lufC"
        | "_$s7SwiftUI10EdgeInsetsV2eeoiySbAC_ACtFZ"
        | "_$s7SwiftUI10EdgeInsetsVyACSo013NSDirectionalcD0VcfC"
        | "_$s7SwiftUI10FocusStateV7BindingV12wrappedValuexvg"
        | "_$s7SwiftUI10FocusStateV7BindingV14projectedValueAEyx_Gvg"
        | "_$s7SwiftUI10ImagePaintV5image10sourceRect5scaleAcA0C0V_So6CGRectV12CoreGraphics7CGFloatVtcfC"
        | "_$s7SwiftUI10ScenePhaseO2eeoiySbAC_ACtFZ"
        | "_$s7SwiftUI10ShapeStylePAAE6_apply2toyAA01_cd1_C0Vz_tF"
        | "_$s7SwiftUI10ShapeStylePAAE6_apply2toyAA01_cd1_C4TypeVz_tFZ"
        | "_$s7SwiftUI10ShapeStylePAAE9_makeView4view6inputsAA01_F7OutputsVAA11_GraphValueVyAA01_cF0Vyqd__xGG_AA01_F6InputsVtAA0C0Rd__lFZ"
        | "_$s7SwiftUI10SliderTickVyACyxGxcfC"
        | "_$s7SwiftUI10TextEditorV4textAcA7BindingVySSG_tcfC"
        | "_$s7SwiftUI10TransitionPAAE8combined4withQrqd___tAaBRd__lF"
        | "_$s7SwiftUI11AlignmentIDPAAE16_combineExplicit10childValue_4intoy12CoreGraphics7CGFloatV_SiAISgztFZ"
        | "_$s7SwiftUI11ColorPickerV9selection15supportsOpacity5labelACyxGAA7BindingVyAA0C0VG_SbxyXEtcfC"
        | "_$s7SwiftUI11DragGestureV5ValueV11translationSo6CGSizeVvg"
        | "_$s7SwiftUI11DragGestureV5ValueV13startLocationSo7CGPointVvg"
        | "_$s7SwiftUI11DragGestureV5ValueV20predictedEndLocationSo7CGPointVvg"
        | "_$s7SwiftUI11DragGestureV5ValueV23predictedEndTranslationSo6CGSizeVvg"
        | "_$s7SwiftUI11DragGestureV5ValueV8locationSo7CGPointVvg"
        | "_$s7SwiftUI11GestureMaskV8rawValueACs6UInt32V_tcfC"
        | "_$s7SwiftUI11GestureMaskV8subviewsACvgZ"
        | "_$s7SwiftUI11ShadowStyleV4drop5color6radius1x1yAcA5ColorV_12CoreGraphics7CGFloatVA2MtFZ"
        | "_$s7SwiftUI11SubmitLabelV2goACvgZ"
        | "_$s7SwiftUI11SubmitLabelV4doneACvgZ"
        | "_$s7SwiftUI11SubmitLabelV4nextACvgZ"
        | "_$s7SwiftUI11SubmitLabelV6searchACvgZ"
        | "_$s7SwiftUI11SubmitLabelV8continueACvgZ"
        | "_$s7SwiftUI11ToolbarItemVAASSRszrlE2id9placement14showsByDefault7contentACySSq_GSS_AA0cD9PlacementVSbq_yXEtcfC"
        | "_$s7SwiftUI11ToolbarItemVAAytRszrlE9placement7contentACyytq_GAA0cD9PlacementV_q_yXEtcfC"
        | "_$s7SwiftUI11ViewSpacingV8distance2to5along12CoreGraphics7CGFloatVAC_AA4AxisOtF"
        | "_$s7SwiftUI11_LayoutRootVyACyxGxcfC"
        | "_$s7SwiftUI12DropDelegatePAAE08validateC04infoSbAA0C4InfoV_tF"
        | "_$s7SwiftUI12FileDocumentPAAE20writableContentTypesSay22UniformTypeIdentifiers6UTTypeVGvgZ"
        | "_$s7SwiftUI12GestureStateV12wrappedValue16resetTransactionACyxGx_AA0H0VtcfC"
        | "_$s7SwiftUI12GestureStateV12wrappedValuexvg"
        | "_$s7SwiftUI12MoveKeyframeVyACyxGxcfC"
        | "_$s7SwiftUI12SharePreviewVAAs5NeverORszAERs_rlEyACyA2EGqd__cSyRd__lufC"
        | "_$s7SwiftUI12TimelineViewV7ContextV4date10Foundation4DateVvg"
        | "_$s7SwiftUI12TimelineViewVA2A0D0R_rlE_7contentACyxq_Gx_q_AC7ContextVyxq__GctcfC"
        | "_$s7SwiftUI12VerticalEdgeO3SetV3allAEvgZ"
        | "_$s7SwiftUI12VerticalEdgeO3SetV3topAEvgZ"
        | "_$s7SwiftUI12VerticalEdgeO3SetV6bottomAEvgZ"
        | "_$s7SwiftUI12VerticalEdgeO3SetV8rawValueAEs4Int8V_tcfC"
        | "_$s7SwiftUI12VerticalEdgeO8rawValues4Int8Vvg"
        | "_$s7SwiftUI12ViewModifierPA2A10AnimatableRzrlE05_makeC08modifier6inputs4bodyAA01_C7OutputsVAA11_GraphValueVyxG_AA01_C6InputsVAjA01_K0V_AOtctFZ"
        | "_$s7SwiftUI12ViewModifierPA2A10AnimatableRzrlE05_makeC4List8modifier6inputs4bodyAA01_cG7OutputsVAA11_GraphValueVyxG_AA01_cG6InputsVAjA01_L0V_AOtctFZ"
        | "_$s7SwiftUI12ViewModifierPAAE05_makeC08modifier6inputs4bodyAA01_C7OutputsVAA11_GraphValueVyxG_AA01_C6InputsVAiA01_J0V_ANtctFZ"
        | "_$s7SwiftUI12ViewModifierPAAE05_makeC4List8modifier6inputs4bodyAA01_cF7OutputsVAA11_GraphValueVyxG_AA01_cF6InputsVAiA01_K0V_ANtctFZ"
        | "_$s7SwiftUI12ViewModifierPAAE14_viewListCount6inputs4bodySiSgAA01_cfG6InputsV_AgIXEtFZ"
        | "_$s7SwiftUI12ViewModifierPAAs5NeverO4BodyRtzrlE4body7contentAeA01_cD8_ContentVyxG_tF"
        | "_$s7SwiftUI12ViewThatFitsV2in7contentACyxGAA4AxisO3SetV_xyXEtcfC"
        | "_$s7SwiftUI12VisualEffectPAAE6offset1x1yQr12CoreGraphics7CGFloatV_AItF"
        | "_$s7SwiftUI13AnyTransitionV10asymmetric9insertion7removalA2C_ACtFZ"
        | "_$s7SwiftUI13AnyTransitionV4move4edgeAcA4EdgeO_tFZ"
        | "_$s7SwiftUI13AnyTransitionV4push4fromAcA4EdgeO_tFZ"
        | "_$s7SwiftUI13AnyTransitionV5scaleAD6anchorAC12CoreGraphics7CGFloatV_AA9UnitPointVtFZ"
        | "_$s7SwiftUI13AnyTransitionV6offset1x1yAC12CoreGraphics7CGFloatV_AItFZ"
        | "_$s7SwiftUI13AnyTransitionV7opacityACvgZ"
        | "_$s7SwiftUI13AnyTransitionV8combined4withA2C_tF"
        | "_$s7SwiftUI13AnyTransitionV8identityACvgZ"
        | "_$s7SwiftUI13AnyTransitionV8modifier6active8identityACx_xtAA12ViewModifierRzlFZ"
        | "_$s7SwiftUI13AnyTransitionVyACxcAA0D0RzlufC"
        | "_$s7SwiftUI13GeometryProxyV14safeAreaInsetsAA04EdgeG0Vvg"
        | "_$s7SwiftUI13GeometryProxyV6bounds2ofSo6CGRectVSgAA20NamedCoordinateSpaceV_tF"
        | "_$s7SwiftUI13GeometryProxyVyxAA6AnchorVyxGcluig"
        | "_$s7SwiftUI13ImageRendererC7contentACyxGx_tcfC"
        | "_$s7SwiftUI13ImageRendererC7contentACyxGx_tcfc"
        | "_$s7SwiftUI13KeyframeTrackV7contentACyxxq0_Gq0_yXE_tcq_RszrlufC"
        | "_$s7SwiftUI13KeyframeTrackV_7contentACyxq_q0_Gs15WritableKeyPathCyxq_G_q0_yXEtcfC"
        | "_$s7SwiftUI13LayoutSubviewV10dimensions2inAA14ViewDimensionsVAA08ProposedG4SizeV_tF"
        | "_$s7SwiftUI13LayoutSubviewV12sizeThatFitsySo6CGSizeVAA16ProposedViewSizeVF"
        | "_$s7SwiftUI13LayoutSubviewV5place2at6anchor8proposalySo7CGPointV_AA9UnitPointVAA16ProposedViewSizeVtF"
        | "_$s7SwiftUI13LayoutSubviewV7spacingAA11ViewSpacingVvg"
        | "_$s7SwiftUI13LayoutSubviewV8prioritySdvg"
        | "_$s7SwiftUI13LayoutSubviewVy5ValueQzxmcAA0cE3KeyRzluig"
        | "_$s7SwiftUI13NSHostingViewC04rootD0xvMTj"
        | "_$s7SwiftUI13OpenURLActionV6ResultV12systemActionAEvgZ"
        | "_$s7SwiftUI13OpenURLActionV6ResultV7handledAEvgZ"
        | "_$s7SwiftUI13OpenURLActionV6ResultV9discardedAEvgZ"
        | "_$s7SwiftUI13OpenURLActionV7handlerA2C6ResultV10Foundation3URLVc_tcfC"
        | "_$s7SwiftUI13ShaderLibraryV13dynamicMemberAA0C8FunctionVSS_tcig"
        | "_$s7SwiftUI13ShaderLibraryV6bundleyACSo8NSBundleCFZ"
        | "_$s7SwiftUI13_StrokedShapeV5shape5styleACyxGx_AA11StrokeStyleVtcfC"
        | "_$s7SwiftUI13_VariadicViewO4TreeV_7contentAEy_xq_Gx_q_yXEtcfC"
        | "_$s7SwiftUI13withAnimation_18completionCriteria_0E0xAA0D0VSg_AA0d10CompletionF0VxyKXEyyctKlF"
        | "_$s7SwiftUI14EventModifiersV10numericPadACvgZ"
        | "_$s7SwiftUI14EventModifiersV6optionACvgZ"
        | "_$s7SwiftUI14EventModifiersV7commandACvgZ"
        | "_$s7SwiftUI14EventModifiersV7controlACvgZ"
        | "_$s7SwiftUI14EventModifiersV8capsLockACvgZ"
        | "_$s7SwiftUI14GeometryEffectPAAE13_makeViewList8modifier6inputs4bodyAA01_fG7OutputsVAA11_GraphValueVyxG_AA01_fG6InputsVAiA01_L0V_ANtctFZ"
        | "_$s7SwiftUI14GeometryEffectPAAE14_viewListCount6inputs4bodySiSgAA05_ViewfG6InputsV_AgIXEtFZ"
        | "_$s7SwiftUI14GeometryEffectPAAE9_makeView8modifier6inputs4bodyAA01_F7OutputsVAA11_GraphValueVyxG_AA01_F6InputsVAiA01_K0V_ANtctFZ"
        | "_$s7SwiftUI14HorizontalEdgeO8rawValues4Int8Vvg"
        | "_$s7SwiftUI14InsetListStyleVACycfC"
        | "_$s7SwiftUI14LayoutSubviewsVyAA0C7SubviewVSicig"
        | "_$s7SwiftUI14LinearKeyframeV_8duration11timingCurveACyxGx_SdAA04UnitG0VtcfC"
        | "_$s7SwiftUI14MoveTransitionV4edgeAcA4EdgeO_tcfC"
        | "_$s7SwiftUI14NavigationPathV10removeLastyySiF"
        | "_$s7SwiftUI14NavigationPathV6appendyyxSHRzlF"
        | "_$s7SwiftUI14NavigationPathV6appendyyxSeRzSERzSHRzlF"
        | "_$s7SwiftUI14NavigationPathVACycfC"
        | "_$s7SwiftUI14NavigationPathVyACxcSTRzSH7ElementRpzlufC"
        | "_$s7SwiftUI14NavigationPathVyACxcSTRzSe7ElementRpzSEAERQSHAERQlufC"
        | "_$s7SwiftUI14PlainListStyleVACycfC"
        | "_$s7SwiftUI14ScrollGeometryV11contentSizeSo6CGSizeVvg"
        | "_$s7SwiftUI14ScrollGeometryV11visibleRectSo6CGRectVvg"
        | "_$s7SwiftUI14ScrollGeometryV13containerSizeSo6CGSizeVvg"
        | "_$s7SwiftUI14ScrollGeometryV13contentInsetsAA04EdgeF0Vvg"
        | "_$s7SwiftUI14ScrollGeometryV13contentOffsetSo7CGPointVvg"
        | "_$s7SwiftUI14ScrollGeometryV6boundsSo6CGRectVvg"
        | "_$s7SwiftUI14ShaderFunctionV15dynamicallyCall13withArgumentsAA0C0VSayAG8ArgumentVG_tF"
        | "_$s7SwiftUI14SpringKeyframeV_8duration6spring13startVelocityACyxGx_SdSgAA0C0VxSgtcfC"
        | "_$s7SwiftUI14SubmitTriggersV4textACvgZ"
        | "_$s7SwiftUI14ToolbarContentPAAE05_makeC07content6inputsAA01_C7OutputsVAA11_GraphValueVyxG_AA01_C6InputsVtFZ"
        | "_$s7SwiftUI14ToolbarContentPAAE05_makeD07content6inputs8resolvedyAA11_GraphValueVyxG_AA01_I6InputsVAA01_C8ItemListVztFZ"
        | "_$s7SwiftUI14ToolbarContentPAAE26sharedBackgroundVisibilityyQrAA0G0OF"
        | "_$s7SwiftUI14ViewDimensionsV5width12CoreGraphics7CGFloatVvg"
        | "_$s7SwiftUI14ViewDimensionsV6height12CoreGraphics7CGFloatVvg"
        | "_$s7SwiftUI14ViewDimensionsVy12CoreGraphics7CGFloatVAA17VerticalAlignmentVcig"
        | "_$s7SwiftUI14ViewDimensionsVy12CoreGraphics7CGFloatVAA19HorizontalAlignmentVcig"
        | "_$s7SwiftUI15AngularGradientV8gradient6center10startAngle03endH0AcA0D0V_AA9UnitPointVAA0H0VAMtcfC"
        | "_$s7SwiftUI15ButtonMenuStyleVACycfC"
        | "_$s7SwiftUI15DynamicPropertyPAAE05_makeD02in9container11fieldOffset6inputsyAA01_cD6BufferVz_AA11_GraphValueVyqd__GSiAA01_L6InputsVztlFZ"
        | "_$s7SwiftUI15DynamicPropertyPAAE18_propertyBehaviorss6UInt32VvgZ"
        | "_$s7SwiftUI15GraphicsContextV13resolveSymbol2idAC08ResolvedF0VSgx_tSHRzlF"
        | "_$s7SwiftUI15GraphicsContextV14ResolvedSymbolV4sizeSo6CGSizeVvg"
        | "_$s7SwiftUI15GraphicsContextV4draw_2at6anchoryAC14ResolvedSymbolV_So7CGPointVAA9UnitPointVtF"
        | "_$s7SwiftUI15GraphicsContextV4draw_2in5styleyAC13ResolvedImageV_So6CGRectVAA9FillStyleVtF"
        | "_$s7SwiftUI15GraphicsContextV6FilterV10brightnessyAESdFZ"
        | "_$s7SwiftUI15GraphicsContextV6FilterV4blur6radius7optionsAE04CoreC07CGFloatV_AC11BlurOptionsVtFZ"
        | "_$s7SwiftUI15GraphicsContextV7ShadingV10foregroundAEvgZ"
        | "_$s7SwiftUI15GraphicsContextV7ShadingV5color_3red5green4blue7opacityAeA5ColorV13RGBColorSpaceO_S4dtFZ"
        | "_$s7SwiftUI15GraphicsContextV7ShadingV5color_5white7opacityAeA5ColorV13RGBColorSpaceO_S2dtFZ"
        | "_$s7SwiftUI15GraphicsContextV7ShadingV5coloryAeA5ColorVFZ"
        | "_$s7SwiftUI15GraphicsContextV7ShadingV5styleyAExAA10ShapeStyleRzlFZ"
        | "_$s7SwiftUI15GraphicsContextV7resolveyAC13ResolvedImageVAA0G0VF"
        | "_$s7SwiftUI15GraphicsContextV9addFilter_7optionsyAC0F0V_AC0F7OptionsVtF"
        | "_$s7SwiftUI15LayoutDirectionO2eeoiySbAC_ACtFZ"
        | "_$s7SwiftUI15ModifiedContentV7content8modifierACyxq_Gx_q_tcfC"
        | "_$s7SwiftUI15ScaleTransitionV_6anchorACSd_AA9UnitPointVtcfC"
        | "_$s7SwiftUI15ScrollViewProxyV8scrollTo_6anchoryx_AA9UnitPointVSgtSHRzlF"
        | "_$s7SwiftUI15SensoryFeedbackV9selectionACvgZ"
        | "_$s7SwiftUI15withTransactionyxAA0D0V_xyKXEtKlF"
        | "_$s7SwiftUI16GlassButtonStyleVACycfC"
        | "_$s7SwiftUI16KeyboardShortcutV12LocalizationV6customAEvgZ"
        | "_$s7SwiftUI16KeyboardShortcutV_9modifiers12localizationAcA13KeyEquivalentV_AA14EventModifiersVAC12LocalizationVtcfC"
        | "_$s7SwiftUI16KeyframeAnimatorV12initialValue7trigger7content9keyframesACyxq_q0_Gx_qd__q0_xcq_xctcSQRd__lufC"
        | "_$s7SwiftUI16KeyframesBuilderV15buildExpressionyqd__qd__5ValueQyd__RszAA0C0Rd__lFZ"
        | "_$s7SwiftUI16KeyframesBuilderV16buildFinalResultyqd__qd__5ValueQyd__RszAA0C0Rd__lFZ"
        | "_$s7SwiftUI16KeyframesBuilderV17buildPartialBlock5firstqd__qd___t5ValueQyd__RszAA0C0Rd__lFZ"
        | "_$s7SwiftUI16LayoutPropertiesVACycfC"
        | "_$s7SwiftUI16LongPressGestureV15minimumDuration15maximumDistanceACSd_12CoreGraphics7CGFloatVtcfC"
        | "_$s7SwiftUI16OffsetTransitionVyACSo6CGSizeVcfC"
        | "_$s7SwiftUI16ProposedViewSizeV11unspecifiedACvgZ"
        | "_$s7SwiftUI16RedactionReasonsV11placeholderACvgZ"
        | "_$s7SwiftUI16ScrollAnchorRoleV11sizeChangesACvgZ"
        | "_$s7SwiftUI16ScrollAnchorRoleV13initialOffsetACvgZ"
        | "_$s7SwiftUI16ScrollAnchorRoleV9alignmentACvgZ"
        | "_$s7SwiftUI16ScrollViewReaderV7contentACyxGxAA0cD5ProxyVc_tcfC"
        | "_$s7SwiftUI16ToolbarPlacementV9automaticACvgZ"
        | "_$s7SwiftUI17ButtonBorderShapeV6circleACvgZ"
        | "_$s7SwiftUI17ButtonBorderShapeV7capsuleACvgZ"
        | "_$s7SwiftUI17ButtonBorderShapeV9automaticACvgZ"
        | "_$s7SwiftUI17ButtonToggleStyleVACycfC"
        | "_$s7SwiftUI17ContentTransitionV11interpolateACvgZ"
        | "_$s7SwiftUI17ContentTransitionV11numericText10countsDownACSb_tFZ"
        | "_$s7SwiftUI17ContentTransitionV11numericText5valueACSd_tFZ"
        | "_$s7SwiftUI17ContentTransitionV12symbolEffect_7optionsACx_7Symbols06SymbolF7OptionsVtAF0cdiF0RzAF0iF0RzlFZ"
        | "_$s7SwiftUI17ContentTransitionV7opacityACvgZ"
        | "_$s7SwiftUI17ContentTransitionV8identityACvgZ"
        | "_$s7SwiftUI17EnvironmentValuesV10imageScaleAA5ImageV0F0Ovg"
        | "_$s7SwiftUI17EnvironmentValuesV10scenePhaseAA05SceneF0Ovg"
        | "_$s7SwiftUI17EnvironmentValuesV11lineSpacing12CoreGraphics7CGFloatVvg"
        | "_$s7SwiftUI17EnvironmentValuesV15dynamicTypeSizeAA07DynamicfG0Ovg"
        | "_$s7SwiftUI17EnvironmentValuesV15layoutDirectionAA06LayoutF0Ovg"
        | "_$s7SwiftUI17EnvironmentValuesV17contentTransitionAA07ContentF0Vvg"
        | "_$s7SwiftUI17EnvironmentValuesV18_buttonBorderShapeAA06ButtonfG0Vvg"
        | "_$s7SwiftUI17EnvironmentValuesV18controlActiveStateAA07ControlfG0Ovg"
        | "_$s7SwiftUI17EnvironmentValuesV18minimumScaleFactor12CoreGraphics7CGFloatVvg"
        | "_$s7SwiftUI17EnvironmentValuesV20backgroundProminenceAA010BackgroundF0Vvg"
        | "_$s7SwiftUI17EnvironmentValuesV23defaultMinListRowHeight12CoreGraphics7CGFloatVvg"
        | "_$s7SwiftUI17EnvironmentValuesV23menuIndicatorVisibilityAA0G0Ovg"
        | "_$s7SwiftUI17EnvironmentValuesV6locale10Foundation6LocaleVvg"
        | "_$s7SwiftUI17EnvironmentValuesV7dismissAA13DismissActionVvg"
        | "_$s7SwiftUI17InlinePickerStyleVACycfC"
        | "_$s7SwiftUI17OpacityTransitionVACycfC"
        | "_$s7SwiftUI17SpatialTapGestureV5ValueV8locationSo7CGPointVvg"
        | "_$s7SwiftUI17SpatialTapGestureV5count15coordinateSpaceACSi_xtcAA010CoordinateH8ProtocolRzlufC"
        | "_$s7SwiftUI17SwitchToggleStyleVACycfC"
        | "_$s7SwiftUI17VerticalAlignmentV16lastTextBaselineACvgZ"
        | "_$s7SwiftUI17VerticalAlignmentV17firstTextBaselineACvgZ"
        | "_$s7SwiftUI17VerticalAlignmentV2eeoiySbAC_ACtFZ"
        | "_$s7SwiftUI17VerticalAlignmentVyAcA0D2ID_pXpcfC"
        | "_$s7SwiftUI17_UnaryViewAdaptorVyACyxGxcfC"
        | "_$s7SwiftUI18ControlActiveStateO2eeoiySbAC_ACtFZ"
        | "_$s7SwiftUI18IconOnlyLabelStyleVACycfC"
        | "_$s7SwiftUI18IdentityTransitionVACycfC"
        | "_$s7SwiftUI18LocalizedStringKeyV0D13InterpolationV06appendF0_9formatteryx_So11NSFormatterCSgt10Foundation20ReferenceConvertibleRzlF"
        | "_$s7SwiftUI18LocalizedStringKeyV0D13InterpolationV13appendLiteralyySSF"
        | "_$s7SwiftUI18LocalizedStringKeyV0D13InterpolationV15literalCapacity18interpolationCountAESi_SitcfC"
        | "_$s7SwiftUI18LocalizedStringKeyV19stringInterpolationA2C0dG0V_tcfC"
        | "_$s7SwiftUI18PresentationDetentV2eeoiySbAC_ACtFZ"
        | "_$s7SwiftUI18PresentationDetentV5largeACvgZ"
        | "_$s7SwiftUI18PresentationDetentV6customyACxmAA06CustomcD0RzlFZ"
        | "_$s7SwiftUI18PresentationDetentV6heightyAC12CoreGraphics7CGFloatVFZ"
        | "_$s7SwiftUI18PresentationDetentV6mediumACvgZ"
        | "_$s7SwiftUI18PresentationDetentV7ContextV03maxD5Value12CoreGraphics7CGFloatVvg"
        | "_$s7SwiftUI18PresentationDetentV8fractionyAC12CoreGraphics7CGFloatVFZ"
        | "_$s7SwiftUI18PresentationSizingPA2A06FittedcD0VRszrlE6fittedAEvgZ"
        | "_$s7SwiftUI18RoundedCornerStyleO2eeoiySbAC_ACtFZ"
        | "_$s7SwiftUI18SubviewsCollectionVyAA7SubviewVSicig"
        | "_$s7SwiftUI18_VariadicView_RootPAAE16_viewListOptionsSivgZ"
        | "_$s7SwiftUI19AccessibilityTraitsV10isSelectedACvgZ"
        | "_$s7SwiftUI19AccessibilityTraitsV13isSearchFieldACvgZ"
        | "_$s7SwiftUI19AccessibilityTraitsV17updatesFrequentlyACvgZ"
        | "_$s7SwiftUI19AccessibilityTraitsV7isImageACvgZ"
        | "_$s7SwiftUI19AccessibilityTraitsV7isModalACvgZ"
        | "_$s7SwiftUI19AccessibilityTraitsV8isButtonACvgZ"
        | "_$s7SwiftUI19AccessibilityTraitsV8isHeaderACvgZ"
        | "_$s7SwiftUI19ConcentricRectangleV7corners9isUniformAcA4EdgeOAAE6CornerO5StyleV_SbtcfC"
        | "_$s7SwiftUI19HorizontalAlignmentV2eeoiySbAC_ACtFZ"
        | "_$s7SwiftUI19NSViewRepresentablePAAE09dismantleC0_11coordinatory0C4TypeQz_11CoordinatorQztFZ"
        | "_$s7SwiftUI19NSViewRepresentablePAAE13_makeViewList4view6inputsAA01_fG7OutputsVAA11_GraphValueVyxG_AA01_fG6InputsVtFZ"
        | "_$s7SwiftUI19NSViewRepresentablePAAE14_layoutOptionsyAA013_PlatformViewd6LayoutF0V0C4TypeQzFZ"
        | "_$s7SwiftUI19NSViewRepresentablePAAE19_identifiedViewTree2inAA011_IdentifiedfG0O0C4TypeQz_tF"
        | "_$s7SwiftUI19NSViewRepresentablePAAE21_overrideLayoutTraits_3foryAA01_fG0Vz_0C4TypeQztF"
        | "_$s7SwiftUI19NSViewRepresentablePAAE21_overrideSizeThatFits_2in6nsViewySo6CGSizeVz_AA09_ProposedF0V0C4TypeQztF"
        | "_$s7SwiftUI19NSViewRepresentablePAAE24_modifyBridgedViewInputsyyAA01_gH0VzFZ"
        | "_$s7SwiftUI19NSViewRepresentablePAAE4bodys5NeverOvg"
        | "_$s7SwiftUI19NSViewRepresentablePAAE9_makeView4view6inputsAA01_F7OutputsVAA11_GraphValueVyxG_AA01_F6InputsVtFZ"
        | "_$s7SwiftUI19NSViewRepresentablePAAyt11CoordinatorRtzrlE04makeE0yyF"
        | "_$s7SwiftUI19NavigationSplitViewV16columnVisibility7sidebar6detailACyxAA05EmptyE0Vq0_GAA7BindingVyAA0cdeG0VG_xyXEq0_yXEtcAHRs_rlufC"
        | "_$s7SwiftUI19SymbolRenderingModeV7paletteACvgZ"
        | "_$s7SwiftUI19TitleOnlyLabelStyleVACycfC"
        | "_$s7SwiftUI19TupleToolbarContentVyACyxGxcfC"
        | "_$s7SwiftUI19WidgetBundleBuilderV10buildBlockyQrxAA0C0RzlFZ"
        | "_$s7SwiftUI19_BackgroundModifierV10background9alignmentACyxGx_AA9AlignmentVtcfC"
        | "_$s7SwiftUI20BackgroundProminenceV8standardACvgZ"
        | "_$s7SwiftUI20BackgroundProminenceV9increasedACvgZ"
        | "_$s7SwiftUI20DatePickerComponentsV13hourAndMinuteACvgZ"
        | "_$s7SwiftUI20DatePickerComponentsV4dateACvgZ"
        | "_$s7SwiftUI20GlassEffectContainerV7spacing7contentACyxG12CoreGraphics7CGFloatVSg_xyXEtcfC"
        | "_$s7SwiftUI20NamedCoordinateSpaceV010coordinateE0AA0dE0Ovg"
        | "_$s7SwiftUI20PlainTextEditorStyleVACycfC"
        | "_$s7SwiftUI20ScrollBounceBehaviorV11basedOnSizeACvgZ"
        | "_$s7SwiftUI20ScrollBounceBehaviorV6alwaysACvgZ"
        | "_$s7SwiftUI20SearchFieldPlacementV7toolbarACvgZ"
        | "_$s7SwiftUI20SearchFieldPlacementV9automaticACvgZ"
        | "_$s7SwiftUI20SegmentedPickerStyleVACycfC"
        | "_$s7SwiftUI20ToolbarItemPlacementV10navigationACvgZ"
        | "_$s7SwiftUI20ToolbarItemPlacementV13primaryActionACvgZ"
        | "_$s7SwiftUI20ToolbarItemPlacementV15secondaryActionACvgZ"
        | "_$s7SwiftUI20ToolbarItemPlacementV18cancellationActionACvgZ"
        | "_$s7SwiftUI20ToolbarItemPlacementV18confirmationActionACvgZ"
        | "_$s7SwiftUI20ToolbarItemPlacementV9automaticACvgZ"
        | "_$s7SwiftUI20ToolbarItemPlacementV9principalACvgZ"
        | "_$s7SwiftUI21BlurReplaceTransitionV13ConfigurationV6downUpAEvgZ"
        | "_$s7SwiftUI21BlurReplaceTransitionV13configurationA2C13ConfigurationV_tcfC"
        | "_$s7SwiftUI21PinnedScrollableViewsV14sectionHeadersACvgZ"
        | "_$s7SwiftUI21ToolbarContentBuilderV10buildBlockyQrxAA012CustomizablecD0RzlFZ"
        | "_$s7SwiftUI21ToolbarContentBuilderV10buildBlockyQrxAA0cD0RzlFZ"
        | "_$s7SwiftUI21ToolbarContentBuilderV11buildEither5firstAA012_ConditionalD0Vyxq_Gx_tAA012CustomizablecD0RzAaIR_r0_lFZ"
        | "_$s7SwiftUI21ToolbarContentBuilderV11buildEither5firstAA012_ConditionalD0Vyxq_Gx_tAA0cD0RzAaIR_r0_lFZ"
        | "_$s7SwiftUI21ToolbarContentBuilderV11buildEither6secondAA012_ConditionalD0Vyxq_Gq__tAA012CustomizablecD0RzAaIR_r0_lFZ"
        | "_$s7SwiftUI21ToolbarContentBuilderV11buildEither6secondAA012_ConditionalD0Vyxq_Gq__tAA0cD0RzAaIR_r0_lFZ"
        | "_$s7SwiftUI21ToolbarContentBuilderV7buildIfyxSgAeA0cD0RzlFZ"
        | "_$s7SwiftUI21_ControlWidgetAdaptorVyACyxGxcfC"
        | "_$s7SwiftUI22CompactDatePickerStyleVACycfC"
        | "_$s7SwiftUI22ContentMarginPlacementV06scrollC0ACvgZ"
        | "_$s7SwiftUI22ContentMarginPlacementV16scrollIndicatorsACvgZ"
        | "_$s7SwiftUI22ContentMarginPlacementV9automaticACvgZ"
        | "_$s7SwiftUI22ContentUnavailableViewV5label11description7actionsACyxq_q0_GxyXE_q_yXEq0_yXEtcfC"
        | "_$s7SwiftUI22ContentUnavailableViewVA2A06SearchdC0V5LabelVRszAE11DescriptionVRs_AE7ActionsVRs0_rlE6search4textACyAgiKGSS_tFZ"
        | "_$s7SwiftUI22DefaultDatePickerStyleVACycfC"
        | "_$s7SwiftUI22PresentationAdaptationV7popoverACvgZ"
        | "_$s7SwiftUI22TitleAndIconLabelStyleVACycfC"
        | "_$s7SwiftUI22ToolbarDefaultItemKindV13sidebarToggleACvgZ"
        | "_$s7SwiftUI22_VariadicView_ChildrenV7ElementV2ids11AnyHashableVvg"
        | "_$s7SwiftUI22_VariadicView_ChildrenV8endIndexSivg"
        | "_$s7SwiftUI22_VariadicView_ChildrenVyAC7ElementVSicig"
        | "_$s7SwiftUI23AccessibilityActionKindV6escapeACvgZ"
        | "_$s7SwiftUI23AccessibilityActionKindV7defaultACvgZ"
        | "_$s7SwiftUI23AccessibilityFocusStateV14projectedValueAC7BindingVyx_Gvg"
        | "_$s7SwiftUI23AccessibilityFocusStateVACyqd__SgGycADRszSHRd__lufC"
        | "_$s7SwiftUI23CoordinateSpaceProtocolPA2A05NamedcD0VRszrlE10scrollViewAEvgZ"
        | "_$s7SwiftUI23CoordinateSpaceProtocolPA2A05NamedcD0VRszrlE5namedyAEqd__SHRd__lFZ"
        | "_$s7SwiftUI23LabelStyleConfigurationV4iconAC4IconVvg"
        | "_$s7SwiftUI23LabelStyleConfigurationV5titleAC5TitleVvg"
        | "_$s7SwiftUI23LayoutDirectionBehaviorO7mirrorsACvgZ"
        | "_$s7SwiftUI23ToolbarTitleDisplayModeV6inlineACvgZ"
        | "_$s7SwiftUI23_GeometryActionModifierV5value6actionACyxGxAA0C5ProxyVc_yxctcfC"
        | "_$s7SwiftUI24ButtonStyleConfigurationV5labelAC5LabelVvg"
        | "_$s7SwiftUI24NavigationSplitViewStylePA2A08BalancedcdeF0VRszrlE8balancedAEvgZ"
        | "_$s7SwiftUI24PeriodicTimelineScheduleV4from2byAC10Foundation4DateV_SdtcfC"
        | "_$s7SwiftUI24ToggleStyleConfigurationV5$isOnAA7BindingVySbGvg"
        | "_$s7SwiftUI24ToggleStyleConfigurationV5labelAC5LabelVvg"
        | "_$s7SwiftUI25AnimationTimelineScheduleV15minimumInterval6pausedACSdSg_SbtcfC"
        | "_$s7SwiftUI25BorderlessButtonMenuStyleVACycfC"
        | "_$s7SwiftUI25DisabledTextSelectabilityVACycfC"
        | "_$s7SwiftUI25GlassProminentButtonStyleVACycfC"
        | "_$s7SwiftUI25MatchedGeometryPropertiesV5frameACvgZ"
        | "_$s7SwiftUI25ScrollIndicatorVisibilityV5neverACvgZ"
        | "_$s7SwiftUI25ScrollIndicatorVisibilityV6hiddenACvgZ"
        | "_$s7SwiftUI25ScrollIndicatorVisibilityV7visibleACvgZ"
        | "_$s7SwiftUI25_ValueTransactionModifierV5value9transformACyxGx_yAA0D0VzctcfC"
        | "_$s7SwiftUI26AccessibilityChildBehaviorV6ignoreACvgZ"
        | "_$s7SwiftUI26AccessibilityChildBehaviorV7combineACvgZ"
        | "_$s7SwiftUI26AccessibilityChildBehaviorV7containACvgZ"
        | "_$s7SwiftUI26ControlWidgetConfigurationP0D3KitE11descriptionyQr10Foundation23LocalizedStringResourceVF"
        | "_$s7SwiftUI26ControlWidgetConfigurationP0D3KitE11displayNameyQr10Foundation23LocalizedStringResourceVF"
        | "_$s7SwiftUI26CustomizableToolbarContentPAAE21customizationBehavioryQrAA0d13CustomizationG0VF"
        | "_$s7SwiftUI26NSViewRepresentableContextV11coordinator11CoordinatorQzvg"
        | "_$s7SwiftUI26NSViewRepresentableContextV11environmentAA17EnvironmentValuesVvg"
        | "_$s7SwiftUI26PagingScrollTargetBehaviorVACycfC"
        | "_$s7SwiftUI27AnimationCompletionCriteriaV17logicallyCompleteACvgZ"
        | "_$s7SwiftUI27AnimationCompletionCriteriaV7removedACvgZ"
        | "_$s7SwiftUI27KeyframeTrackContentBuilderV11buildEither5firstAC11ConditionalVyx_xqd__qd_0_Gqd___t5ValueQyd__RszAA0cdE0Rd__AaKRd_0_AIQyd_0_AJRSr0_lFZ"
        | "_$s7SwiftUI27KeyframeTrackContentBuilderV11buildEither6secondAC11ConditionalVyx_xqd__qd_0_Gqd_0__t5ValueQyd__RszAA0cdE0Rd__AaKRd_0_AIQyd_0_AJRSr0_lFZ"
        | "_$s7SwiftUI27KeyframeTrackContentBuilderV15buildExpressionyqd__qd__5ValueQyd__RszAA0cdE0Rd__lFZ"
        | "_$s7SwiftUI27KeyframeTrackContentBuilderV17buildPartialBlock11accumulated4nextQrqd___qd_0_t5ValueQyd__RszAA0cdE0Rd__AaIRd_0_AGQyd_0_AHRSr0_lFZ"
        | "_$s7SwiftUI27KeyframeTrackContentBuilderV17buildPartialBlock5firstqd__qd___t5ValueQyd__RszAA0cdE0Rd__lFZ"
        | "_$s7SwiftUI27RoundedBorderTextFieldStyleVACycfC"
        | "_$s7SwiftUI27ScrollDismissesKeyboardModeV13interactivelyACvgZ"
        | "_$s7SwiftUI27ScrollDismissesKeyboardModeV5neverACvgZ"
        | "_$s7SwiftUI27ScrollDismissesKeyboardModeV9automaticACvgZ"
        | "_$s7SwiftUI28BorderedProminentButtonStyleVACycfC"
        | "_$s7SwiftUI28ToolbarCustomizationBehaviorV11reorderableACvgZ"
        | "_$s7SwiftUI28ToolbarCustomizationBehaviorV7defaultACvgZ"
        | "_$s7SwiftUI28ToolbarCustomizationBehaviorV8disabledACvgZ"
        | "_$s7SwiftUI29FileDocumentReadConfigurationV4fileSo13NSFileWrapperCvg"
        | "_$s7SwiftUI29NSViewControllerRepresentablePAAE09dismantlecD0_11coordinatory0cD4TypeQz_11CoordinatorQztFZ"
        | "_$s7SwiftUI29NSViewControllerRepresentablePAAE13_makeViewList4view6inputsAA01_gH7OutputsVAA11_GraphValueVyxG_AA01_gH6InputsVtFZ"
        | "_$s7SwiftUI29NSViewControllerRepresentablePAAE14_layoutOptionsyAA013_PlatformViewe6LayoutG0V0cD4TypeQzFZ"
        | "_$s7SwiftUI29NSViewControllerRepresentablePAAE19_identifiedViewTree2inAA011_IdentifiedgH0O0cD4TypeQz_tF"
        | "_$s7SwiftUI29NSViewControllerRepresentablePAAE4bodys5NeverOvg"
        | "_$s7SwiftUI29NSViewControllerRepresentablePAAE9_makeView4view6inputsAA01_G7OutputsVAA11_GraphValueVyxG_AA01_G6InputsVtFZ"
        | "_$s7SwiftUI29NSViewControllerRepresentablePAAyt11CoordinatorRtzrlE04makeF0yyF"
        | "_$s7SwiftUI29NavigationSplitViewVisibilityV10detailOnlyACvgZ"
        | "_$s7SwiftUI29NavigationSplitViewVisibilityV12doubleColumnACvgZ"
        | "_$s7SwiftUI29NavigationSplitViewVisibilityV3allACvgZ"
        | "_$s7SwiftUI29NavigationSplitViewVisibilityV9automaticACvgZ"
        | "_$s7SwiftUI29ScrollTransitionConfigurationV11interactive11timingCurveAcA04UnitH0V_tFZ"
        | "_$s7SwiftUI31ViewAlignedScrollTargetBehaviorV05LimitG0V11alwaysByOneAEvgZ"
        | "_$s7SwiftUI31ViewAlignedScrollTargetBehaviorV05LimitG0V6alwaysAEvgZ"
        | "_$s7SwiftUI31ViewAlignedScrollTargetBehaviorV05LimitG0V9automaticAEvgZ"
        | "_$s7SwiftUI31ViewAlignedScrollTargetBehaviorV05limitG0A2C05LimitG0V_tcfC"
        | "_$s7SwiftUI32LabeledContentStyleConfigurationV5labelAC5LabelVvg"
        | "_$s7SwiftUI32LabeledContentStyleConfigurationV7contentAC0D0Vvg"
        | "_$s7SwiftUI33LimitedAvailabilityToolbarContentV7erasingACx_tcAA0eF0RzlufC"
        | "_$s7SwiftUI33PresentationBackgroundInteractionV9automaticACvgZ"
        | "_$s7SwiftUI33PrimitiveButtonStyleConfigurationV5labelAC5LabelVvg"
        | "_$s7SwiftUI36MatchedTransitionSourceConfigurationPAAE9clipShapeyQrAA16RoundedRectangleVF"
        | "_$s7SwiftUI36NSViewControllerRepresentableContextV11coordinator11CoordinatorQzvg"
        | "_$s7SwiftUI4AxisO3SetV8rawValueAEs4Int8V_tcfC"
        | "_$s7SwiftUI4EdgeO8rawValueACSgs4Int8V_tcfC"
        | "_$s7SwiftUI4EdgeOAAE6CornerO5StyleV10concentric7minimumA2GSg_tFZ"
        | "_$s7SwiftUI4EdgeOAAE6CornerO5StyleV14integerLiteralAGSi_tcfC"
        | "_$s7SwiftUI4TextV9DateStyleV5timerAEvgZ"
        | "_$s7SwiftUI4TextV9LineStyleV011nsUnderlineE0AESgSo011NSUnderlineE0V_tcfC"
        | "_$s7SwiftUI4TextV9LineStyleV6singleAEvgZ"
        | "_$s7SwiftUI4TextV9LineStyleV7PatternV5solidAGvgZ"
        | "_$s7SwiftUI4ViewPA2A10AnimatableRzrlE05_makeC04view6inputsAA01_C7OutputsVAA11_GraphValueVyxG_AA01_C6InputsVtFZ"
        | "_$s7SwiftUI4ViewPA2A10AnimatableRzrlE05_makeC4List4view6inputsAA01_cF7OutputsVAA11_GraphValueVyxG_AA01_cF6InputsVtFZ"
        | "_$s7SwiftUI5AlertV5title7message13dismissButtonAcA4TextV_AHSgAC0G0VSgtcfC"
        | "_$s7SwiftUI5AlertV5title7message13primaryButton09secondaryG0AcA4TextV_AISgAC0G0VALtcfC"
        | "_$s7SwiftUI5AlertV6ButtonV11destructive_6actionAeA4TextV_yycSgtFZ"
        | "_$s7SwiftUI5AlertV6ButtonV6cancel_6actionAeA4TextV_yycSgtFZ"
        | "_$s7SwiftUI5AlertV6ButtonV7default_6actionAeA4TextV_yycSgtFZ"
        | "_$s7SwiftUI5ColorV7resolve2inAC8ResolvedVAA17EnvironmentValuesV_tF"
        | "_$s7SwiftUI5ColorV_5white7opacityA2C13RGBColorSpaceO_S2dtcfC"
        | "_$s7SwiftUI5ColorVyA2C8ResolvedVcfC"
        | "_$s7SwiftUI5ColorVyACSo10CGColorRefacfC"
        | "_$s7SwiftUI5GlassV5clearACvgZ"
        | "_$s7SwiftUI5GlassV7regularACvgZ"
        | "_$s7SwiftUI5GlassV8identityACvgZ"
        | "_$s7SwiftUI5GroupV8subviews9transformACyAA0C17ElementsOfContentVyqd__qd_0_GGqd___qd_0_AA18SubviewsCollectionVctcAHRszAA4ViewRd__AaLRd_0_r0_lufC"
        | "_$s7SwiftUI5ImageV10decorative5scale11orientationACSo10CGImageRefa_12CoreGraphics7CGFloatVAC11OrientationOtcfC"
        | "_$s7SwiftUI5ImageV4size5label6opaque9colorMode8rendererACSo6CGSizeV_AA4TextVSgSbAA014ColorRenderingH0OyAA15GraphicsContextVzctcfC"
        | "_$s7SwiftUI5ShapePA2A012ButtonBorderC0VRszrlE06buttonE0AEvgZ"
        | "_$s7SwiftUI5ShapePAAE12sizeThatFitsySo6CGSizeVAA16ProposedViewSizeVF"
        | "_$s7SwiftUI5ShapePAAE13_makeViewList4view6inputsAA01_eF7OutputsVAA11_GraphValueVyxG_AA01_eF6InputsVtFZ"
        | "_$s7SwiftUI5ShapePAAE23layoutDirectionBehaviorAA06LayouteF0Ovg"
        | "_$s7SwiftUI5ShapePAAE4bodyAA01_C4ViewVyxAA15ForegroundStyleVGvg"
        | "_$s7SwiftUI5ShapePAAE4roleAA0C4RoleOvgZ"
        | "_$s7SwiftUI5ShapePAAE9_makeView4view6inputsAA01_E7OutputsVAA11_GraphValueVyxG_AA01_E6InputsVtFZ"
        | "_$s7SwiftUI6AnchorV6SourceVAASo6CGRectVRszlE4rectyAEyAG_GAGFZ"
        | "_$s7SwiftUI6AnchorV6SourceVAASo6CGRectVRszlE6boundsAEyAG_GvgZ"
        | "_$s7SwiftUI6AnchorV6SourceVAASo7CGPointVRszlE3topAEyAG_GvgZ"
        | "_$s7SwiftUI6AnchorV6SourceVAASo7CGPointVRszlE6bottomAEyAG_GvgZ"
        | "_$s7SwiftUI6ButtonV4role6action5labelACyxGAA0C4RoleVSg_yycxyXEtcfC"
        | "_$s7SwiftUI6CanvasV6opaque9colorMode21rendersAsynchronously8renderer7symbolsACyxGSb_AA014ColorRenderingF0OSbyAA15GraphicsContextVz_So6CGSizeVtcxyXEtcfC"
        | "_$s7SwiftUI6CanvasVA2A9EmptyViewVRszrlE6opaque9colorMode21rendersAsynchronously8rendererACyAEGSb_AA014ColorRenderingH0OSbyAA15GraphicsContextVz_So6CGSizeVtctcfC"
        | "_$s7SwiftUI6HStackV9alignment7spacing7contentACyxGAA17VerticalAlignmentV_12CoreGraphics7CGFloatVSgxyXEtcfC"
        | "_$s7SwiftUI6LayoutPAAE05_makeC4View4root6inputs4bodyAA01_E7OutputsVAA11_GraphValueVyxG_AA01_E6InputsVAA01_e4ListI0VAA01_J0V_ANtXEtFZ"
        | "_$s7SwiftUI6LayoutPAAE11updateCache_8subviewsy0E0Qzz_AA0C8SubviewsVtF"
        | "_$s7SwiftUI6LayoutPAAE16layoutPropertiesAA0cE0VvgZ"
        | "_$s7SwiftUI6LayoutPAAE17explicitAlignment2of2in8proposal8subviews5cache12CoreGraphics7CGFloatVSgAA010HorizontalE0V_So6CGRectVAA16ProposedViewSizeVAA0C8SubviewsV5CacheQzztF"
        | "_$s7SwiftUI6LayoutPAAE17explicitAlignment2of2in8proposal8subviews5cache12CoreGraphics7CGFloatVSgAA08VerticalE0V_So6CGRectVAA16ProposedViewSizeVAA0C8SubviewsV5CacheQzztF"
        | "_$s7SwiftUI6LayoutPAAE7spacing8subviews5cacheAA11ViewSpacingVAA0C8SubviewsV_5CacheQzztF"
        | "_$s7SwiftUI6LayoutPAAyt5CacheRtzrlE04makeD08subviewsyAA0C8SubviewsV_tF"
        | "_$s7SwiftUI6PickerV9selection5label7contentACyxq_q0_GAA7BindingVyq_G_xq0_yXEtcfC"
        | "_$s7SwiftUI6PickerVA2A4TextVRszrlE_9selection7contentACyAEq_q0_Gqd___AA7BindingVyq_Gq0_yXEtcSyRd__lufC"
        | "_$s7SwiftUI6ShaderV8ArgumentV4datayAE10Foundation4DataVFZ"
        | "_$s7SwiftUI6ShaderV8ArgumentV5coloryAeA5ColorVFZ"
        | "_$s7SwiftUI6ShaderV8ArgumentV6_floatyAESfFZ"
        | "_$s7SwiftUI6ShaderV8ArgumentV7_float2yAESf_SftFZ"
        | "_$s7SwiftUI6ShaderV8ArgumentV7_float3yAESf_S2ftFZ"
        | "_$s7SwiftUI6ShaderV8ArgumentV7_float4yAESf_S3ftFZ"
        | "_$s7SwiftUI6SliderV5value2in4step12neutralValue13enabledBounds5label07currentH5Label07minimumhM007maximumhM04tick16onEditingChangedACyxq_GAA7BindingVyqd__G_SNyqd__G6StrideQyd__qd__SgASSgxyXEqd_0_yXEq_yXEq_yXEAA0C4TickVyqd__GSgqd__XEySbctcSBRd__AA4ViewRd_0_SBAURQr0_lufC"
        | "_$s7SwiftUI6SliderVA2A9EmptyViewVRs_rlE5value2in4step16onEditingChanged5labelACyxAEGAA7BindingVyqd__G_SNyqd__G6StrideQyd__ySbcxyXEtcSBRd__SBAQRQlufC"
        | "_$s7SwiftUI6SliderVA2A9EmptyViewVRszAERs_rlE5value2in16onEditingChangedACyA2EGAA7BindingVyqd__G_SNyqd__GySbctcSBRd__SB6StrideRpd__lufC"
        | "_$s7SwiftUI6SpringV8duration6bounceACSd_SdtcfC"
        | "_$s7SwiftUI6ToggleVA2A4TextVRszrlE_4isOnACyAEGAA18LocalizedStringKeyV_AA7BindingVySbGtcfC"
        | "_$s7SwiftUI6ToggleVA2A4TextVRszrlE_4isOnACyAEGqd___AA7BindingVySbGtcSyRd__lufC"
        | "_$s7SwiftUI6VStackV9alignment7spacing7contentACyxGAA19HorizontalAlignmentV_12CoreGraphics7CGFloatVSgxyXEtcfC"
        | "_$s7SwiftUI7AnyViewVyACxcAA0D0RzlufC"
        | "_$s7SwiftUI7ForEachV08_MapKit_aB0AD0E7ContentR0_rlE_7contentACyxq_q0_Gx_q0_7ElementQzctcAH_2IDQZRs_s12IdentifiableAIRQrlufC"
        | "_$s7SwiftUI7ForEachV6Charts7Element_2IDQZRs_AD12ChartContentR0_s12IdentifiableAERpzrlE_7contentACyxq_q0_Gx_q0_AJctcfC"
        | "_$s7SwiftUI7ForEachV6ChartsAD12ChartContentR0_rlE_2id7contentACyxq_q0_Gx_s7KeyPathCy7ElementQzq_Gq0_ALctcfC"
        | "_$s7SwiftUI7ForEachV8subviews7contentACyAA0cD17SubviewCollectionVyq0_GAA0G0V2IDVq0_Gqd___q0_AJctcAHRszALRs_AA4ViewR0_AaNRd__lufC"
        | "_$s7SwiftUI7ForEachVAA7Element_2IDQZRs_s12IdentifiableADRpzrlE6create_7contentACyxq_q0_Gx_q0_AHctFZ"
        | "_$s7SwiftUI7GesturePAAE3mapyAA04_MapC0Vyxqd__Gqd__5ValueQzclF"
        | "_$s7SwiftUI7StepperV5value2in4step16onEditingChanged5labelACyxGAA7BindingVyqd__G_SNyqd__G6StrideQyd__ySbcxyXEtcSxRd__lufC"
        | "_$s7SwiftUI7StepperVA2A4TextVRszrlE_11onIncrement0E9Decrement0E14EditingChangedACyAEGAA18LocalizedStringKeyV_yycSgALySbctcfC"
        | "_$s7SwiftUI7SubviewV2idAC2IDVvg"
        | "_$s7SwiftUI7TabViewV9selection7contentACyxq_GAA7BindingVyxGSg_q_yXEtcfC"
        | "_$s7SwiftUI8DropInfoV13itemProviders3forSaySo14NSItemProviderCGSay22UniformTypeIdentifiers6UTTypeVG_tF"
        | "_$s7SwiftUI8GradientV10ColorSpaceV10perceptualAEvgZ"
        | "_$s7SwiftUI8KeyPressV3keyAA0C10EquivalentVvg"
        | "_$s7SwiftUI8KeyPressV5phaseAC6PhasesVvg"
        | "_$s7SwiftUI8KeyPressV6PhasesV4downAEvgZ"
        | "_$s7SwiftUI8KeyPressV6PhasesV6repeatAEvgZ"
        | "_$s7SwiftUI8MaterialV10ultraThickACvgZ"
        | "_$s7SwiftUI8MaterialV4thinACvgZ"
        | "_$s7SwiftUI8MaterialV5thickACvgZ"
        | "_$s7SwiftUI9AnimationV11timingCurve____8durationACSd_S4dtFZ"
        | "_$s7SwiftUI9AnimationV17interactiveSpring8response15dampingFraction13blendDurationACSd_S2dtFZ"
        | "_$s7SwiftUI9AnimationV19interpolatingSpring4mass9stiffness7damping15initialVelocityACSd_S3dtFZ"
        | "_$s7SwiftUI9AnimationV5speedyACSdF"
        | "_$s7SwiftUI9AnimationV6easeInACvgZ"
        | "_$s7SwiftUI9AnimationV6linearACvgZ"
        | "_$s7SwiftUI9AnimationV7defaultACvgZ"
        | "_$s7SwiftUI9AnimationV7easeOutACvgZ"
        | "_$s7SwiftUI9AnimationV9easeInOutACvgZ"
        | "_$s7SwiftUI9AnyLayoutV11updateCache_8subviewsyAC0F0Vz_AA0D8SubviewsVtF"
        | "_$s7SwiftUI9AnyLayoutV12sizeThatFits8proposal8subviews5cacheSo6CGSizeVAA16ProposedViewSizeV_AA0D8SubviewsVAC5CacheVztF"
        | "_$s7SwiftUI9AnyLayoutV13placeSubviews2in8proposal8subviews5cacheySo6CGRectV_AA16ProposedViewSizeVAA0dF0VAC5CacheVztF"
        | "_$s7SwiftUI9AnyLayoutV17explicitAlignment2of2in8proposal8subviews5cache12CoreGraphics7CGFloatVSgAA010HorizontalF0V_So6CGRectVAA16ProposedViewSizeVAA0D8SubviewsVAC5CacheVztF"
        | "_$s7SwiftUI9AnyLayoutV17explicitAlignment2of2in8proposal8subviews5cache12CoreGraphics7CGFloatVSgAA08VerticalF0V_So6CGRectVAA16ProposedViewSizeVAA0D8SubviewsVAC5CacheVztF"
        | "_$s7SwiftUI9AnyLayoutV9makeCache8subviewsAC0F0VAA0D8SubviewsV_tF"
        | "_$s7SwiftUI9AnyLayoutVyACxcAA0D0RzlufC"
        | "_$s7SwiftUI9MenuOrderV5fixedACvgZ"
        | "_$s7SwiftUI9ShareLinkV4item7subject7message7preview5labelACys15CollectionOfOneVyqd__Gq_q0_q1_Gqd___AA4TextVSgAoA0C7PreviewVyq_q0_Gq1_yXEtcAKRsz16CoreTransferable0P0Rd__lufC"
        | "_$s7SwiftUI9ShareLinkVAAs5NeverORs_AERs0_rlE4item7subject7message5labelACys15CollectionOfOneVy10Foundation3URLVGA2Eq1_GAN_AA4TextVSgASq1_yXEtcAORszrlufC"
        | "_$s7SwiftUI9ShareLinkVAAs5NeverORs_AERs0_rlE4item7subject7message5labelACys15CollectionOfOneVySSGA2Eq1_GSS_AA4TextVSgAPq1_yXEtcALRszrlufC"
        | "_$s7SwiftUI9UnitCurveV5value2atS2d_tF"
        | "_$s7SwiftUI9UnitCurveV6easeInACvgZ"
        | "_$s7SwiftUI9UnitCurveV6linearACvgZ"
        | "_$s7SwiftUI9UnitCurveV7easeOutACvgZ"
        | "_$s7SwiftUI9UnitCurveV9easeInOutACvgZ"
        | "_$s7SwiftUI9UnitPointV2eeoiySbAC_ACtFZ"
        | "_$s7SwiftUI9UnitPointV4hash4intoys6HasherVz_tF"
        | "_$s7SwiftUI9UnitPointV4zeroACvgZ" => crate::entry_addr!(obuntu_suif_zero),
        _ => return None,
    };
    Some(hit)
}
