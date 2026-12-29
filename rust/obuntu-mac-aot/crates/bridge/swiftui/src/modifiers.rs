//! `View` modifiers implemented here. Each returns `some View`: the receiver wrapped in
//! `ModifiedContent<Self, _OBModifier>`, whose modifier is a runtime object describing the
//! change. Their opaque result types resolve to exactly that type.
//!
//! Calling convention (x86_64 `swiftcc`, likewise on arm64): the result is written through
//! the indirect-result register, `self` arrives by address in the context register, the
//! modifier's parameters come first (generic ones by address), then `Self`'s metadata,
//! the metadata of the method's own generic parameters, and the witness tables.

use crate::boxes::new_box;
use crate::control_styles::{Kind, Style};
use crate::core_types::{
    field_offsets, ANIMATION_MODIFIER, APPEARANCE_ACTION, ASPECT_RATIO, BACKGROUND, BACKGROUND_STYLE, BLEND_MODE, BLUR,
    CLIP, COLOR, COMPOSITING_GROUP, ENV_TRANSFORM, ENV_WRITER, FIXED_SIZE, FLEX_FRAME, FONT, FOREGROUND_STYLE, FRAME,
    HIDDEN, HIT_TESTING, HOVER_REGION, ID_VIEW, LAYOUT_PRIORITY_KEY, MASK, MASK_ALIGNMENT, MODIFIED, OB_MODIFIER,
    OFFSET, OPACITY, OVERLAY, PADDING, POSITION, RECTANGLE, ROTATION, ROUNDED_RECTANGLE, SAFE_AREA_IGNORING, SCALE,
    SHADOW, TRAIT_WRITER, TRANSACTION_MODIFIER, VALUE_ACTION, Z_INDEX_KEY,
};
use crate::eval::{LabelParts, ModSpec, Takes};
use crate::model::{ButtonStyle, Modifier, Paint};
use crate::swift::{Closure, Value};
use crate::types::{bool_t, generic, int_t, meta};
use obuntu_abi_swift::metadata::{make_optional_metadata, value_enum_tag_single_payload};
use obuntu_abi_swift::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::ffi::c_void;
use std::rc::Rc;

/// Writes `ModifiedContent<Self, modifier_type>` into the result: a copy of `self` and a
/// runtime object holding `spec`.
fn finish_with(f: &mut SwiftFrame, self_meta: usize, modifier_type: usize, spec: ModSpec) {
    let result = generic(MODIFIED, &[self_meta, modifier_type]);
    let offs = field_offsets(result);
    if crate::trace() {
        eprintln!("[swiftui] modifies {}", full_name(self_meta));
    }
    obuntu_abi_swift::metadata::value_copy(self_meta as *const c_void, f.indirect as *mut u8, f.self_ as *const u8);
    unsafe { *((f.indirect as usize + offs[1]) as *mut usize) = new_box(spec) };
}

/// A type with the types it is made of, as far as they are SwiftUI's, and their sizes.
fn full_name(meta: usize) -> String {
    let name = crate::eval::type_name(meta);
    let size = obuntu_abi_swift::rt::size_of(meta as u64);
    const TUPLE: u64 = 0x301;
    // SAFETY: a tuple's metadata: kind, count, labels, then type and offset of each.
    let words = meta as *const u64;
    if unsafe { *words } == TUPLE {
        let n = unsafe { *words.add(1) } as usize;
        return format!("({})", (0..n).map(|i| full_name(unsafe { *words.add(3 + 2 * i) } as usize)).collect::<Vec<_>>().join(", "));
    }
    let of: Vec<String> = (0..crate::types::generic_count(meta)).map(|i| full_name(crate::types::arg(meta, i))).collect();
    let own = crate::reflect::struct_fields(meta);
    if of.is_empty() && !own.is_empty() {
        let own: Vec<String> = own.iter().map(|(at, t)| format!("{at}={}", crate::eval::type_name(*t))).collect();
        return format!("{name}:{size}{{{}}}", own.join(", "));
    }
    if of.is_empty() { format!("{name}:{size}") } else { format!("{name}:{size}<{}>", of.join(", ")) }
}

/// The common case: `Self`'s metadata follows `n` argument words.
fn finish(f: &mut SwiftFrame, n: usize, spec: ModSpec) {
    let self_meta = f.arg(n) as usize;
    finish_with(f, self_meta, meta(OB_MODIFIER), spec);
}

fn plain(f: &mut SwiftFrame, n: usize, m: Modifier) {
    finish(f, n, ModSpec::Plain(m));
}

fn opt_f64(bits: u64, nil: u64) -> Option<f64> {
    (nil & 1 == 0).then(|| f64::from_bits(bits))
}

fn put_opt_f64(dst: usize, bits: u64, nil: u64) {
    unsafe {
        *(dst as *mut u64) = if nil & 1 == 0 { bits } else { 0 };
        *((dst + 8) as *mut u8) = (nil & 1) as u8;
    }
}

fn closure(f: &SwiftFrame, i: usize) -> Option<Rc<Closure>> {
    let func = f.arg(i) as usize;
    (func != 0).then(|| Rc::new(Closure::new(func, f.arg(i + 1) as usize)))
}

fn opt_meta(m: usize) -> usize {
    make_optional_metadata(m as *const c_void) as usize
}

/// Writes `ModifiedContent<Self, _EnvironmentKeyWritingModifier<val_ty>>` with a built-in
/// environment key and returns the address of the value field.
fn write_builtin_env(f: &mut SwiftFrame, self_meta: usize, val_ty: usize, key_name: &str) -> usize {
    let modifier = generic(ENV_WRITER, &[val_ty]);
    let m = modified_with(f, self_meta, modifier);
    let mo = field_offsets(modifier);
    let kp = crate::env_values::builtin_keypath(key_name);
    crate::swift::retain_object(kp);
    unsafe { *((m + mo[0]) as *mut usize) = kp };
    m + mo[1]
}

extern "C" fn disable_env_transform(f: &mut SwiftFrame) {
    if f.arg(0) >= 0x1000 {
        unsafe { *(f.arg(0) as *mut u8) = 0 };
    }
}
obuntu_abi_swift::swift_entry!(obuntu_sui_disable_env_transform, disable_env_transform);

extern "C" fn on_appear(f: &mut SwiftFrame) {
    let (func, ctx, self_meta) = (f.arg(0) as usize, f.arg(1) as usize, f.arg(2) as usize);
    if func != 0 {
        crate::swift::retain_object(ctx);
    }
    let m = modified_with(f, self_meta, meta(APPEARANCE_ACTION));
    unsafe {
        *(m as *mut [usize; 4]) = [func, if func != 0 { ctx } else { 0 }, 0, 0];
    }
}

extern "C" fn on_disappear(f: &mut SwiftFrame) {
    let (func, ctx, self_meta) = (f.arg(0) as usize, f.arg(1) as usize, f.arg(2) as usize);
    if func != 0 {
        crate::swift::retain_object(ctx);
    }
    let m = modified_with(f, self_meta, meta(APPEARANCE_ACTION));
    unsafe {
        *(m as *mut [usize; 4]) = [0, 0, func, if func != 0 { ctx } else { 0 }];
    }
}

extern "C" fn frame_fixed(f: &mut SwiftFrame) {
    let self_meta = f.arg(6) as usize;
    let m = modified_with(f, self_meta, meta(FRAME));
    put_opt_f64(m, f.arg(0), f.arg(1));
    put_opt_f64(m + 16, f.arg(2), f.arg(3));
    unsafe { *((m + 32) as *mut [u64; 2]) = [f.arg(4), f.arg(5)] };
}

extern "C" fn frame_flexible(f: &mut SwiftFrame) {
    let self_meta = f.arg(14) as usize;
    let m = modified_with(f, self_meta, meta(FLEX_FRAME));
    for i in 0..6 {
        put_opt_f64(m + i * 16, f.arg(i * 2), f.arg(i * 2 + 1));
    }
    unsafe { *((m + 96) as *mut [u64; 2]) = [f.arg(12), f.arg(13)] };
}

fn write_padding_layout(m: usize, edges: u8, insets: Option<[f64; 4]>) {
    unsafe {
        std::ptr::write_bytes(m as *mut u8, 0, 41);
        *(m as *mut u8) = edges;
        match insets {
            Some(v) => {
                *((m + 8) as *mut [f64; 4]) = v;
                *((m + 40) as *mut u8) = 0;
            }
            None => {
                *((m + 40) as *mut u8) = 1;
            }
        }
    }
}

/// `padding(_ edges: Edge.Set, _ length: CGFloat?)`.
extern "C" fn padding_edges(f: &mut SwiftFrame) {
    let self_meta = f.arg(3) as usize;
    let m = modified_with(f, self_meta, meta(PADDING));
    let insets = opt_f64(f.arg(1), f.arg(2)).map(|v| [v; 4]);
    write_padding_layout(m, f.arg(0) as u8, insets);
}

/// `padding(_ length: CGFloat)`.
extern "C" fn padding_length(f: &mut SwiftFrame) {
    let self_meta = f.arg(0) as usize;
    let len = f.f64_arg(0);
    let m = modified_with(f, self_meta, meta(PADDING));
    write_padding_layout(m, 0x0f, Some([len; 4]));
}

/// `padding(_ insets: EdgeInsets)`.
extern "C" fn padding_insets(f: &mut SwiftFrame) {
    let self_meta = f.arg(0) as usize;
    let v = [f.f64_arg(0), f.f64_arg(1), f.f64_arg(2), f.f64_arg(3)];
    let m = modified_with(f, self_meta, meta(PADDING));
    write_padding_layout(m, 0x0f, Some(v));
}

extern "C" fn offset_xy(f: &mut SwiftFrame) {
    let self_meta = f.arg(0) as usize;
    let m = modified_with(f, self_meta, meta(OFFSET));
    unsafe { *(m as *mut [f64; 2]) = [f.f64_arg(0), f.f64_arg(1)] };
}

extern "C" fn opacity(f: &mut SwiftFrame) {
    let self_meta = f.arg(0) as usize;
    let m = modified_with(f, self_meta, meta(OPACITY));
    unsafe { *(m as *mut f64) = f.f64_arg(0) };
}

extern "C" fn foreground_color(f: &mut SwiftFrame) {
    let (c, self_meta) = (f.arg(0) as usize, f.arg(1) as usize);
    let dst = write_builtin_env(f, self_meta, opt_meta(meta(COLOR)), "foregroundColor");
    crate::swift::retain_object(c);
    unsafe { *(dst as *mut usize) = c };
}

/// `foregroundStyle<S: ShapeStyle>(_:)`: style by address; `Self`, `S` after it.
extern "C" fn foreground_style(f: &mut SwiftFrame) {
    let (style_ptr, self_meta, style_ty) = (f.arg(0) as usize, f.arg(1) as usize, f.arg(2) as usize);
    let modifier = generic(FOREGROUND_STYLE, &[style_ty]);
    let m = modified_with(f, self_meta, modifier);
    obuntu_abi_swift::metadata::value_copy(style_ty as *const c_void, m as *mut u8, style_ptr as *const u8);
}

extern "C" fn tint_color(f: &mut SwiftFrame) {
    let (c, self_meta) = (f.arg(0) as usize, f.arg(1) as usize);
    let dst = write_builtin_env(f, self_meta, opt_meta(meta(COLOR)), "tintColor");
    crate::swift::retain_object(c);
    unsafe { *(dst as *mut usize) = c };
}

/// `tint<S: ShapeStyle>(_: S?)`: optional style by address; `Self`, `S`.
extern "C" fn tint_style(f: &mut SwiftFrame) {
    let (opt_ptr, self_meta, style_ty) = (f.arg(0) as usize, f.arg(1) as usize, f.arg(2) as usize);
    let any_style = meta("7SwiftUI13AnyShapeStyleV");
    let dst = write_builtin_env(f, self_meta, opt_meta(any_style), "tint");
    let is_some = opt_ptr >= 0x1000
        && value_enum_tag_single_payload(style_ty as *const c_void, opt_ptr as *const u8, 1) == 0;
    let obj = if is_some {
        new_box(crate::styles::read_shape_style(opt_ptr, style_ty))
    } else {
        0
    };
    unsafe { *(dst as *mut usize) = obj };
}

extern "C" fn font(f: &mut SwiftFrame) {
    let (font_obj, self_meta) = (f.arg(0) as usize, f.arg(1) as usize);
    let dst = write_builtin_env(f, self_meta, opt_meta(meta(FONT)), "font");
    crate::swift::retain_object(font_obj);
    unsafe { *(dst as *mut usize) = font_obj };
}

extern "C" fn font_weight(f: &mut SwiftFrame) {
    match opt_f64(f.arg(0), f.arg(1)) {
        Some(w) => plain(f, 2, Modifier::FontWeight(crate::values::css_weight(w))),
        None => finish(f, 2, ModSpec::Inert),
    }
}

extern "C" fn bold(f: &mut SwiftFrame) {
    if f.arg(0) & 1 != 0 {
        plain(f, 1, Modifier::FontWeight(700));
    } else {
        finish(f, 1, ModSpec::Inert);
    }
}

/// `help<S: StringProtocol>(_ text: S)`.
extern "C" fn help_string(f: &mut SwiftFrame) {
    let text = crate::values::read_string_protocol(f.arg(0) as usize, f.arg(2) as usize);
    plain(f, 1, Modifier::Help(text));
}

/// `help(_ key: LocalizedStringKey)`.
extern "C" fn help_key(f: &mut SwiftFrame) {
    let key = crate::swift::string_from_words(f.arg(0), f.arg(1));
    let text = crate::values::localize(&key, None, 0);
    plain(f, 4, Modifier::Help(text));
}

extern "C" fn disabled(f: &mut SwiftFrame) {
    let d = f.arg(0) & 1 != 0;
    let self_meta = f.arg(1) as usize;
    let modifier = generic(ENV_TRANSFORM, &[bool_t()]);
    let m = modified_with(f, self_meta, modifier);
    let mo = field_offsets(modifier);
    if d {
        let kp = crate::env_values::builtin_keypath("isEnabled");
        crate::swift::retain_object(kp);
        let func = obuntu_abi_swift::swift_entry_addr!(obuntu_sui_disable_env_transform);
        unsafe {
            *((m + mo[0]) as *mut usize) = kp;
            *((m + mo[1]) as *mut [usize; 2]) = [func, 0];
        }
    } else {
        unsafe {
            *((m + mo[0]) as *mut usize) = 0;
            *((m + mo[1]) as *mut [usize; 2]) = [0, 0];
        }
    }
}

extern "C" fn fixed_size(f: &mut SwiftFrame) {
    let self_meta = f.arg(0) as usize;
    let m = modified_with(f, self_meta, meta(FIXED_SIZE));
    unsafe { *(m as *mut [u8; 2]) = [1, 1] };
}

extern "C" fn fixed_size_axes(f: &mut SwiftFrame) {
    let (h, v, self_meta) = ((f.arg(0) & 1) as u8, (f.arg(1) & 1) as u8, f.arg(2) as usize);
    let m = modified_with(f, self_meta, meta(FIXED_SIZE));
    unsafe { *(m as *mut [u8; 2]) = [h, v] };
}

/// `cornerRadius(_ radius: CGFloat, antialiased: Bool)` -> `ModifiedContent<Self, _ClipEffect<RoundedRectangle>>`.
extern "C" fn corner_radius(f: &mut SwiftFrame) {
    let r = f.f64_arg(0);
    let aa = (f.arg(0) & 1) as u8;
    let self_meta = f.arg(1) as usize;
    let modifier = generic(CLIP, &[meta(ROUNDED_RECTANGLE)]);
    let m = modified_with(f, self_meta, modifier);
    let mo = field_offsets(modifier);
    unsafe {
        *((m + mo[0]) as *mut [f64; 2]) = [r, r];
        *((m + mo[0] + 16) as *mut u8) = 0; // circular
        *((m + mo[1]) as *mut [u8; 2]) = [0, aa]; // FillStyle { isEOFilled: false, isAntialiased: aa }
    }
}

/// `clipped(antialiased: Bool)` -> `ModifiedContent<Self, _ClipEffect<Rectangle>>`.
extern "C" fn clipped(f: &mut SwiftFrame) {
    let aa = (f.arg(0) & 1) as u8;
    let self_meta = f.arg(1) as usize;
    let modifier = generic(CLIP, &[meta(RECTANGLE)]);
    let m = modified_with(f, self_meta, modifier);
    let mo = field_offsets(modifier);
    unsafe { *((m + mo[1]) as *mut [u8; 2]) = [0, aa] };
}

/// `allowsHitTesting(_ enabled: Bool)` -> `ModifiedContent<Self, _AllowsHitTestingModifier>`.
extern "C" fn allows_hit_testing(f: &mut SwiftFrame) {
    let enabled = (f.arg(0) & 1) as u8;
    let self_meta = f.arg(1) as usize;
    let m = modified_with(f, self_meta, meta(HIT_TESTING));
    unsafe { *(m as *mut u8) = enabled };
}

/// `aspectRatio(_ aspectRatio: CGFloat?, contentMode: ContentMode)` -> `ModifiedContent<Self, _AspectRatioLayout>`.
extern "C" fn aspect_ratio(f: &mut SwiftFrame) {
    let self_meta = f.arg(3) as usize;
    let modifier = meta(ASPECT_RATIO);
    let m = modified_with(f, self_meta, modifier);
    let mo = field_offsets(modifier);
    put_opt_f64(m + mo[0], f.arg(0), f.arg(1));
    unsafe { *((m + mo[1]) as *mut u8) = f.arg(2) as u8 };
}

/// `scaleEffect(_ s: CGFloat, anchor: UnitPoint)` -> `ModifiedContent<Self, _ScaleEffect>`.
extern "C" fn scale_effect(f: &mut SwiftFrame) {
    let s = f.f64_arg(0);
    let (ax, ay) = (f.f64_arg(1), f.f64_arg(2));
    let self_meta = f.arg(0) as usize;
    let m = modified_with(f, self_meta, meta(SCALE));
    unsafe { *(m as *mut [f64; 4]) = [s, s, ax, ay] };
}

/// `rotationEffect(_ angle: Angle, anchor: UnitPoint)` -> `ModifiedContent<Self, _RotationEffect>`.
extern "C" fn rotation_effect(f: &mut SwiftFrame) {
    let (rad, ax, ay) = (f.f64_arg(0), f.f64_arg(1), f.f64_arg(2));
    let self_meta = f.arg(0) as usize;
    let m = modified_with(f, self_meta, meta(ROTATION));
    unsafe { *(m as *mut [f64; 3]) = [rad, ax, ay] };
}

/// `blur(radius: CGFloat, opaque: Bool)` -> `ModifiedContent<Self, _BlurEffect>`.
extern "C" fn blur_effect(f: &mut SwiftFrame) {
    let r = f.f64_arg(0);
    let opaque = (f.arg(0) & 1) as u8;
    let self_meta = f.arg(1) as usize;
    let m = modified_with(f, self_meta, meta(BLUR));
    unsafe {
        *(m as *mut f64) = r;
        *((m + 8) as *mut u8) = opaque;
    }
}

/// `position(x:y:)` / `position(_: CGPoint)` -> `ModifiedContent<Self, _PositionLayout>`.
extern "C" fn position_xy(f: &mut SwiftFrame) {
    let self_meta = f.arg(0) as usize;
    let m = modified_with(f, self_meta, meta(POSITION));
    unsafe { *(m as *mut [f64; 2]) = [f.f64_arg(0), f.f64_arg(1)] };
}

/// `compositingGroup()` -> `ModifiedContent<Self, _CompositingGroupEffect>` (0-byte modifier).
extern "C" fn compositing_group(f: &mut SwiftFrame) {
    let self_meta = f.arg(0) as usize;
    let _ = modified_with(f, self_meta, meta(COMPOSITING_GROUP));
}

/// `ignoresSafeArea(_ regions: SafeAreaRegions, edges: Edge.Set)`.
extern "C" fn ignores_safe_area(f: &mut SwiftFrame) {
    let (regions, edges, self_meta) = (f.arg(0), f.arg(1) as u8, f.arg(2) as usize);
    let m = modified_with(f, self_meta, meta(SAFE_AREA_IGNORING));
    unsafe {
        *(m as *mut u64) = regions;
        *((m + 8) as *mut u8) = edges;
    }
}

/// `animation<V: Equatable>(_ animation: Animation?, value: V)`.
extern "C" fn animation_value(f: &mut SwiftFrame) {
    let (anim, val_ptr, self_meta, val_ty) =
        (f.arg(0) as usize, f.arg(1) as usize, f.arg(2) as usize, f.arg(3) as usize);
    let modifier = generic(ANIMATION_MODIFIER, &[val_ty]);
    let m = modified_with(f, self_meta, modifier);
    let mo = field_offsets(modifier);
    crate::swift::retain_object(anim);
    unsafe { *((m + mo[0]) as *mut usize) = anim };
    obuntu_abi_swift::metadata::value_copy(val_ty as *const c_void, (m + mo[1]) as *mut u8, val_ptr as *const u8);
}

/// `transaction(_ transform: (inout Transaction) -> Void)`.
extern "C" fn transaction_mod(f: &mut SwiftFrame) {
    let (func, ctx, self_meta) = (f.arg(0) as usize, f.arg(1) as usize, f.arg(2) as usize);
    if func != 0 {
        crate::swift::retain_object(ctx);
    }
    let m = modified_with(f, self_meta, meta(TRANSACTION_MODIFIER));
    unsafe { *(m as *mut [usize; 2]) = [func, if func != 0 { ctx } else { 0 }] };
}

/// `background<V: View>(_ background: V, alignment: Alignment)` -> `ModifiedContent<Self, _BackgroundModifier<V>>`.
extern "C" fn background_view(f: &mut SwiftFrame) {
    let (bg_ptr, a0, a1, self_meta, v_ty) = (f.arg(0) as usize, f.arg(1), f.arg(2), f.arg(3) as usize, f.arg(4) as usize);
    let modifier = generic(BACKGROUND, &[v_ty]);
    let m = modified_with(f, self_meta, modifier);
    let mo = field_offsets(modifier);
    obuntu_abi_swift::metadata::value_copy(v_ty as *const c_void, (m + mo[0]) as *mut u8, bg_ptr as *const u8);
    unsafe { *((m + mo[1]) as *mut [u64; 2]) = [a0, a1] };
}

/// `background<V: View>(alignment:content:)` -> `ModifiedContent<Self, _BackgroundModifier<V>>`.
extern "C" fn background_content(f: &mut SwiftFrame) {
    let (a0, a1, func, ctx, self_meta, v_ty) =
        (f.arg(0), f.arg(1), f.arg(2) as usize, f.arg(3) as usize, f.arg(4) as usize, f.arg(5) as usize);
    let modifier = generic(BACKGROUND, &[v_ty]);
    let m = modified_with(f, self_meta, modifier);
    let mo = field_offsets(modifier);
    if func >= 0x1000 {
        crate::swift::call(func, ctx, m + mo[0], &[]);
    }
    unsafe { *((m + mo[1]) as *mut [u64; 2]) = [a0, a1] };
}

/// `overlay<V: View>(_ overlay: V, alignment: Alignment)` -> `ModifiedContent<Self, _OverlayModifier<V>>`.
extern "C" fn overlay_view(f: &mut SwiftFrame) {
    let (ov_ptr, a0, a1, self_meta, v_ty) = (f.arg(0) as usize, f.arg(1), f.arg(2), f.arg(3) as usize, f.arg(4) as usize);
    let modifier = generic(OVERLAY, &[v_ty]);
    let m = modified_with(f, self_meta, modifier);
    let mo = field_offsets(modifier);
    obuntu_abi_swift::metadata::value_copy(v_ty as *const c_void, (m + mo[0]) as *mut u8, ov_ptr as *const u8);
    unsafe { *((m + mo[1]) as *mut [u64; 2]) = [a0, a1] };
}

/// `overlay<V: View>(alignment:content:)` -> `ModifiedContent<Self, _OverlayModifier<V>>`.
extern "C" fn overlay_content(f: &mut SwiftFrame) {
    let (a0, a1, func, ctx, self_meta, v_ty) =
        (f.arg(0), f.arg(1), f.arg(2) as usize, f.arg(3) as usize, f.arg(4) as usize, f.arg(5) as usize);
    let modifier = generic(OVERLAY, &[v_ty]);
    let m = modified_with(f, self_meta, modifier);
    let mo = field_offsets(modifier);
    if func >= 0x1000 {
        crate::swift::call(func, ctx, m + mo[0], &[]);
    }
    unsafe { *((m + mo[1]) as *mut [u64; 2]) = [a0, a1] };
}

/// Writes `ModifiedContent<Self, modifier>` with a copy of `self` and returns the address
/// of the (uninitialized) modifier field.
fn modified_with(f: &mut SwiftFrame, self_meta: usize, modifier: usize) -> usize {
    let result = generic(MODIFIED, &[self_meta, modifier]);
    let offs = field_offsets(result);
    obuntu_abi_swift::metadata::value_copy(self_meta as *const c_void, f.indirect as *mut u8, f.self_ as *const u8);
    f.indirect as usize + offs[1]
}

/// `environment<V>(_ keyPath: WritableKeyPath<EnvironmentValues, V>, _ value: V)`:
/// key path (`0`), value by address (`1`), `Self` (`2`), `Self: View` (`3`).
/// `V` is carried by `WritableKeyPath`'s class metadata, so Swift omits `V.Type`.
extern "C" fn environment_value(f: &mut SwiftFrame) {
    let (kp, value, self_meta) = (f.arg(0) as usize, f.arg(1) as usize, f.arg(2) as usize);
    let value_type = obuntu_abi_swift::keypath::leaf_type(kp).unwrap_or_else(|| f.arg(3) as usize);
    let modifier = generic(crate::core_types::ENV_WRITER, &[value_type]);
    let m = modified_with(f, self_meta, modifier);
    let mo = field_offsets(modifier);
    crate::swift::retain_object(kp);
    unsafe { *((m + mo[0]) as *mut usize) = kp };
    obuntu_abi_swift::metadata::value_copy(value_type as *const c_void, (m + mo[1]) as *mut u8, value as *const u8);
}

/// `transformEnvironment<V>(_ keyPath:, transform: (inout V) -> Void)`: key path (`0`),
/// closure (`1..3`), `Self` (`3`), `Self: View` (`4`).
/// `V` is carried by `WritableKeyPath`'s class metadata, so Swift omits `V.Type`.
extern "C" fn transform_environment(f: &mut SwiftFrame) {
    let (kp, func, ctx, self_meta) = (f.arg(0) as usize, f.arg(1), f.arg(2) as usize, f.arg(3) as usize);
    let value_type = obuntu_abi_swift::keypath::leaf_type(kp).unwrap_or_else(|| f.arg(4) as usize);
    let modifier = generic(crate::core_types::ENV_TRANSFORM, &[value_type]);
    let m = modified_with(f, self_meta, modifier);
    let mo = field_offsets(modifier);
    crate::swift::retain_object(kp);
    crate::swift::retain_object(ctx);
    unsafe {
        *((m + mo[0]) as *mut usize) = kp;
        *((m + mo[1]) as *mut u64) = func;
        *((m + mo[1] + 8) as *mut usize) = ctx;
    }
}

/// `focused(_ condition: FocusState<Bool>.Binding)`: the binding exploded `(transaction,
/// location, value)`, `Self`.
extern "C" fn focused_bool(f: &mut SwiftFrame) {
    let bool_t = crate::types::bool_t();
    let binding_meta = generic("7SwiftUI10FocusStateV7BindingV", &[bool_t]);
    let b_meta = generic(crate::state::BINDING, &[bool_t]);
    let offs = field_offsets(b_meta);
    let (tx, loc, value) = (f.arg(0) as usize, f.arg(1) as usize, f.arg(2));
    crate::swift::retain_object(tx);
    crate::swift::retain_object(loc);
    let binding = Value::init_with(binding_meta, |p| unsafe {
        *((p + offs[0]) as *mut usize) = tx;
        *((p + offs[1]) as *mut usize) = loc;
        *((p + offs[2]) as *mut u8) = value as u8 & 1;
    });
    let equals = Value::init_with(bool_t, |p| unsafe { *(p as *mut u8) = 1 });
    let spec = crate::model::FocusSpec { binding, equals, equatable: 0 };
    plain(f, 3, Modifier::Focus(Rc::new(spec)));
}

/// `focused<V: Hashable>(_ binding: FocusState<V>.Binding, equals value: V)`: both by
/// address, `Self`, `V`, `Self: View`, `V: Hashable`.
extern "C" fn focused_equals(f: &mut SwiftFrame) {
    let value_type = f.arg(3) as usize;
    let binding_meta = generic("7SwiftUI10FocusStateV7BindingV", &[value_type]);
    let binding = Value::copy_from(binding_meta, f.arg(0) as usize);
    let equals = Value::copy_from(value_type, f.arg(1) as usize);
    let equatable = obuntu_abi_swift::metadata::lookup_known_protocol("SQ")
        .map(|p| obuntu_abi_swift::metadata::swift_conformsToProtocol(value_type as *const c_void, p as *const c_void) as usize)
        .unwrap_or(0);
    let spec = crate::model::FocusSpec { binding, equals, equatable };
    plain(f, 2, Modifier::Focus(Rc::new(spec)));
}

/// The `onChange(of:...)` family: &value, `initial` where it has one, the action (owned),
/// `Self`, `V`, `Self: View`, `V: Equatable`.
fn on_change_of(f: &mut SwiftFrame, has_initial: bool, takes: Takes) {
    let n = 1 + has_initial as usize;
    let Some(action) = closure(f, n) else { return finish(f, n + 2, ModSpec::Inert) };
    let value = Value::copy_from(f.arg(n + 3) as usize, f.arg(0) as usize);
    let (equatable, initial) = (f.arg(n + 5) as usize, has_initial && f.arg(1) & 1 != 0);
    finish(f, n + 2, ModSpec::Change { value, equatable, initial, action, takes });
}
extern "C" fn on_change_old_new(f: &mut SwiftFrame) {
    on_change_of(f, true, Takes::OldAndNew);
}
extern "C" fn on_change_plain(f: &mut SwiftFrame) {
    on_change_of(f, true, Takes::Nothing);
}
extern "C" fn on_change_new(f: &mut SwiftFrame) {
    let (val_ptr, func, ctx, self_meta, val_ty) =
        (f.arg(0) as usize, f.arg(1) as usize, f.arg(2) as usize, f.arg(3) as usize, f.arg(4) as usize);
    let modifier = generic(VALUE_ACTION, &[val_ty]);
    let m = modified_with(f, self_meta, modifier);
    let mo = field_offsets(modifier);
    obuntu_abi_swift::metadata::value_copy(val_ty as *const c_void, (m + mo[0]) as *mut u8, val_ptr as *const u8);
    if func != 0 {
        crate::swift::retain_object(ctx);
    }
    unsafe { *((m + mo[1]) as *mut [usize; 2]) = [func, if func != 0 { ctx } else { 0 }] };
}

/// `layoutPriority(_ value: Double)` -> `ModifiedContent<Self, _TraitWritingModifier<LayoutPriorityTraitKey>>`.
extern "C" fn layout_priority(f: &mut SwiftFrame) {
    let p = f.f64_arg(0);
    let self_meta = f.arg(0) as usize;
    let modifier = generic(TRAIT_WRITER, &[meta(LAYOUT_PRIORITY_KEY)]);
    let m = modified_with(f, self_meta, modifier);
    unsafe { *(m as *mut f64) = p };
}

/// `zIndex(_ value: Double)` -> `ModifiedContent<Self, _TraitWritingModifier<ZIndexTraitKey>>`.
extern "C" fn z_index(f: &mut SwiftFrame) {
    let z = f.f64_arg(0);
    let self_meta = f.arg(0) as usize;
    let modifier = generic(TRAIT_WRITER, &[meta(Z_INDEX_KEY)]);
    let m = modified_with(f, self_meta, modifier);
    unsafe { *(m as *mut f64) = z };
}

/// `id<ID: Hashable>(_ id: ID)` -> `IDView<Self, ID>`.
extern "C" fn id_view(f: &mut SwiftFrame) {
    let (id_ptr, self_meta, id_ty) = (f.arg(0) as usize, f.arg(1) as usize, f.arg(2) as usize);
    let result = generic(ID_VIEW, &[self_meta, id_ty]);
    let offs = field_offsets(result);
    obuntu_abi_swift::metadata::value_copy(self_meta as *const c_void, (f.indirect as usize + offs[0]) as *mut u8, f.self_ as *const u8);
    obuntu_abi_swift::metadata::value_copy(id_ty as *const c_void, (f.indirect as usize + offs[1]) as *mut u8, id_ptr as *const u8);
}

/// `onHover(perform:)` -> `ModifiedContent<Self, _HoverRegionModifier>`.
extern "C" fn on_hover(f: &mut SwiftFrame) {
    let (func, ctx, self_meta) = (f.arg(0) as usize, f.arg(1) as usize, f.arg(2) as usize);
    if func != 0 {
        crate::swift::retain_object(ctx);
    }
    let m = modified_with(f, self_meta, meta(HOVER_REGION));
    unsafe { *(m as *mut [usize; 2]) = [func, if func != 0 { ctx } else { 0 }] };
}

/// `keyboardShortcut(_ shortcut: KeyboardShortcut)`: the shortcut object, `Self`.
extern "C" fn keyboard_shortcut(f: &mut SwiftFrame) {
    match crate::misc::read_shortcut(f.arg(0) as usize) {
        Some((key, mods)) => plain(f, 1, Modifier::KeyboardShortcut(key, mods)),
        None => finish(f, 1, ModSpec::Inert),
    }
}

/// `keyboardShortcut(_ key: KeyEquivalent, modifiers: EventModifiers)`: key (a
/// `Character`, two words), modifiers, `Self`.
extern "C" fn keyboard_shortcut_key(f: &mut SwiftFrame) {
    let key = crate::swift::string_from_words(f.arg(0), f.arg(1));
    let mods = f.arg(2);
    plain(f, 3, Modifier::KeyboardShortcut(key, mods));
}

/// `blendMode(_:)`: the case index.
extern "C" fn blend_mode(f: &mut SwiftFrame) {
    let mode = f.arg(0) as u8;
    let self_meta = f.arg(1) as usize;
    let m = modified_with(f, self_meta, meta(BLEND_MODE));
    unsafe { *(m as *mut u8) = mode };
}

/// `mask<M: View>(_ mask: M)` -> `ModifiedContent<Self, _MaskEffect<M>>`.
extern "C" fn mask_view(f: &mut SwiftFrame) {
    let (mask_ptr, self_meta, m_ty) = (f.arg(0) as usize, f.arg(1) as usize, f.arg(2) as usize);
    let modifier = generic(MASK, &[m_ty]);
    let m = modified_with(f, self_meta, modifier);
    obuntu_abi_swift::metadata::value_copy(m_ty as *const c_void, m as *mut u8, mask_ptr as *const u8);
}

/// `mask<M: View>(alignment:_:)` -> `ModifiedContent<Self, _MaskAlignmentEffect<M>>`.
extern "C" fn mask_content(f: &mut SwiftFrame) {
    let (a0, a1, func, ctx, self_meta, m_ty) =
        (f.arg(0), f.arg(1), f.arg(2) as usize, f.arg(3) as usize, f.arg(4) as usize, f.arg(5) as usize);
    let modifier = generic(MASK_ALIGNMENT, &[m_ty]);
    let m = modified_with(f, self_meta, modifier);
    let mo = field_offsets(modifier);
    if func >= 0x1000 {
        crate::swift::call(func, ctx, m + mo[0], &[]);
    }
    unsafe { *((m + mo[1]) as *mut [u64; 2]) = [a0, a1] };
}

/// `background<S: ShapeStyle>(_ style: S, ignoresSafeAreaEdges: Edge.Set)` -> `ModifiedContent<Self, _BackgroundStyleModifier<S>>`.
extern "C" fn background_style(f: &mut SwiftFrame) {
    let (style_ptr, edges, self_meta, s_ty) =
        (f.arg(0) as usize, f.arg(1) as u8, f.arg(2) as usize, f.arg(3) as usize);
    let modifier = generic(BACKGROUND_STYLE, &[s_ty]);
    let m = modified_with(f, self_meta, modifier);
    let mo = field_offsets(modifier);
    obuntu_abi_swift::metadata::value_copy(s_ty as *const c_void, (m + mo[0]) as *mut u8, style_ptr as *const u8);
    unsafe { *((m + mo[1]) as *mut u8) = edges };
}

/// `onTapGesture(count:perform:)`.
extern "C" fn on_tap(f: &mut SwiftFrame) {
    let count = f.arg(0) as usize;
    match closure(f, 1) {
        Some(c) => plain(f, 3, Modifier::OnTap(c, count)),
        None => finish(f, 3, ModSpec::Inert),
    }
}

/// `buttonStyle<S>(_ style: S)`: the style type decides the look.
extern "C" fn button_style(f: &mut SwiftFrame) {
    let name = crate::eval::type_name(f.arg(2) as usize);
    let style = match name.as_str() {
        "PlainButtonStyle" => ButtonStyle::Plain,
        "BorderlessButtonStyle" => ButtonStyle::Borderless,
        "BorderedProminentButtonStyle" => ButtonStyle::BorderedProminent,
        "BorderedButtonStyle" => ButtonStyle::Bordered,
        "LinkButtonStyle" => ButtonStyle::Link,
        _ => ButtonStyle::Automatic,
    };
    plain(f, 1, Modifier::ButtonStyle(style));
}

/// `<control>Style<S>(_ style: S)`: style by address, `Self`, `S`, `Self: View`, `S: Style`.
fn control_style(f: &mut SwiftFrame, kind: Kind) -> bool {
    match Style::read(kind, f.arg(0) as usize, f.arg(2) as usize, f.arg(4) as usize) {
        Some(s) => {
            finish(f, 1, ModSpec::Style(Rc::new(s)));
            true
        }
        None => false,
    }
}

extern "C" fn app_button_style(f: &mut SwiftFrame) {
    if !control_style(f, Kind::Button) {
        button_style(f);
    }
}
extern "C" fn primitive_button_style(f: &mut SwiftFrame) {
    if !control_style(f, Kind::PrimitiveButton) {
        button_style(f);
    }
}

macro_rules! control_styles {
    ($($name:ident => $kind:expr;)*) => {
        $( extern "C" fn $name(f: &mut SwiftFrame) {
            // SwiftUI's own styles leave the control's standard look.
            if !control_style(f, $kind) {
                finish(f, 1, ModSpec::Inert);
            }
        } )*
    };
}
control_styles! {
    text_field_style => Kind::TextField;
    toggle_style => Kind::Toggle;
    progress_style => Kind::Progress;
    labeled_style => Kind::Labeled;
}

/// `labelStyle<S>(_ style: S)`: as above, and which parts of a label SwiftUI's own ones show.
extern "C" fn label_style(f: &mut SwiftFrame) {
    if control_style(f, Kind::Label) {
        return;
    }
    let parts = match crate::eval::type_name(f.arg(2) as usize).as_str() {
        "IconOnlyLabelStyle" => LabelParts::Icon,
        "TitleOnlyLabelStyle" => LabelParts::Title,
        _ => LabelParts::Both,
    };
    finish(f, 1, ModSpec::LabelParts(parts));
}

/// `onModifierKeysChanged(mask: EventModifiers, initial: Bool, _: (EventModifiers, EventModifiers) -> Void)`.
extern "C" fn on_modifier_keys(f: &mut SwiftFrame) {
    match closure(f, 2) {
        Some(action) => finish(f, 4, ModSpec::Keys { mask: f.arg(0), initial: f.arg(1) & 1 != 0, action }),
        None => finish(f, 4, ModSpec::Inert),
    }
}

/// `lineLimit(_: Int?)` -> `ModifiedContent<Self, _EnvironmentKeyWritingModifier<Int?>>`.
extern "C" fn line_limit(f: &mut SwiftFrame) {
    let self_meta = f.arg(2) as usize;
    let dst = write_builtin_env(f, self_meta, opt_meta(int_t()), "lineLimit");
    unsafe {
        *(dst as *mut u64) = f.arg(0);
        *((dst + 8) as *mut u8) = (f.arg(1) & 1) as u8;
    }
}

fn env_enum_byte(f: &mut SwiftFrame, enum_mangled: &str, key_name: &str) {
    let tag = if f.arg(0) >= 0x1000 { unsafe { *(f.arg(0) as *const u8) } } else { f.arg(0) as u8 };
    let self_meta = f.arg(1) as usize;
    let dst = write_builtin_env(f, self_meta, meta(enum_mangled), key_name);
    unsafe { *(dst as *mut u8) = tag };
}

/// `multilineTextAlignment(_: TextAlignment)` (by address: leading, center, trailing).
extern "C" fn multiline_alignment(f: &mut SwiftFrame) {
    env_enum_byte(f, "7SwiftUI13TextAlignmentO", "multilineTextAlignment");
}

/// `controlSize(_: ControlSize)`.
extern "C" fn control_size(f: &mut SwiftFrame) {
    env_enum_byte(f, "7SwiftUI11ControlSizeO", "controlSize");
}

/// `truncationMode(_: Text.TruncationMode)`.
extern "C" fn truncation_mode(f: &mut SwiftFrame) {
    env_enum_byte(f, "7SwiftUI4TextV14TruncationModeO", "truncationMode");
}

/// `menuIndicator(_: Visibility)`.
extern "C" fn menu_indicator(f: &mut SwiftFrame) {
    env_enum_byte(f, "7SwiftUI10VisibilityO", "menuIndicatorVisibility");
}

/// `shadow(color:radius:x:y:)` -> `ModifiedContent<Self, _ShadowEffect>`.
extern "C" fn shadow(f: &mut SwiftFrame) {
    let (color, self_meta) = (f.arg(0) as usize, f.arg(1) as usize);
    let (r, x, y) = (f.f64_arg(0), f.f64_arg(1), f.f64_arg(2));
    let m = modified_with(f, self_meta, meta(SHADOW));
    crate::swift::retain_object(color);
    unsafe {
        *(m as *mut usize) = color;
        *((m + 8) as *mut [f64; 3]) = [r, x, y];
    }
}

/// `hidden()` -> `ModifiedContent<Self, _HiddenModifier>` (0-byte modifier).
extern "C" fn hidden(f: &mut SwiftFrame) {
    let self_meta = f.arg(0) as usize;
    let _ = modified_with(f, self_meta, meta(HIDDEN));
}

/// `modifier<M>(_ modifier: M) -> ModifiedContent<Self, M>`.
extern "C" fn modifier(f: &mut SwiftFrame) {
    let (self_meta, m_meta) = (f.arg(1) as usize, f.arg(2) as usize);
    let result = generic(MODIFIED, &[self_meta, m_meta]);
    let offs = field_offsets(result);
    obuntu_abi_swift::metadata::value_copy(self_meta as *const c_void, f.indirect as *mut u8, f.self_ as *const u8);
    obuntu_abi_swift::metadata::value_copy(m_meta as *const c_void, (f.indirect as usize + offs[1]) as *mut u8, f.arg(0) as *const u8);
}

const ACCESSIBILITY: &str = "7SwiftUI31AccessibilityAttachmentModifierV";

/// `accessibility…` modifiers return `ModifiedContent<Self, AccessibilityAttachmentModifier>`:
/// assistive metadata with no visual change.
fn accessibility(f: &mut SwiftFrame, n: usize) {
    let self_meta = f.arg(n) as usize;
    finish_with(f, self_meta, meta(ACCESSIBILITY), ModSpec::Inert);
}

extern "C" fn accessibility_string(f: &mut SwiftFrame) {
    accessibility(f, 2);
}
extern "C" fn accessibility_text(f: &mut SwiftFrame) {
    accessibility(f, 4);
}
extern "C" fn accessibility_text_bool(f: &mut SwiftFrame) {
    accessibility(f, 5);
}
extern "C" fn accessibility_double(f: &mut SwiftFrame) {
    accessibility(f, 0);
}
extern "C" fn accessibility_bool(f: &mut SwiftFrame) {
    accessibility(f, 1);
}
extern "C" fn accessibility_generic(f: &mut SwiftFrame) {
    accessibility(f, 1);
}
extern "C" fn accessibility_text_action(f: &mut SwiftFrame) {
    accessibility(f, 6);
}

/// Chained `ModifiedContent<Content, AccessibilityAttachmentModifier>.accessibility…` returns
/// a copy of `self` (`ModifiedContent<Content, AccessibilityAttachmentModifier>`).
fn ax_chain(f: &mut SwiftFrame, content_ty_arg: usize) {
    let content_ty = f.arg(content_ty_arg) as usize;
    let result = generic(MODIFIED, &[content_ty, meta(ACCESSIBILITY)]);
    obuntu_abi_swift::metadata::value_copy(result as *const c_void, f.indirect as *mut u8, f.self_ as *const u8);
}
extern "C" fn ax_chain1(f: &mut SwiftFrame) { ax_chain(f, 1); }
extern "C" fn ax_chain2(f: &mut SwiftFrame) { ax_chain(f, 2); }
extern "C" fn ax_chain3(f: &mut SwiftFrame) { ax_chain(f, 3); }
extern "C" fn ax_chain4(f: &mut SwiftFrame) { ax_chain(f, 4); }
extern "C" fn ax_chain6(f: &mut SwiftFrame) { ax_chain(f, 6); }

/// `ModifiedContent<Content, AccessibilityAttachmentModifier>.accessibilityAddTraits(_:)`:
/// `arg0` = `&traits`, `arg1` = `Content.Type`, `self_` = `&self`. Copies `self` to `indirect`.
extern "C" fn modified_accessibility_copy(f: &mut SwiftFrame) {
    let result = generic(MODIFIED, &[f.arg(1) as usize, meta(ACCESSIBILITY)]);
    obuntu_abi_swift::metadata::value_copy(result as *const c_void, f.indirect as *mut u8, f.self_ as *const u8);
}

extern "C" fn disclosure_group_style(f: &mut SwiftFrame) {
    match Style::read(Kind::DisclosureGroup, f.arg(0) as usize, f.arg(2) as usize, f.arg(4) as usize) {
        Some(s) => finish(f, 1, ModSpec::Style(Rc::new(s))),
        None => finish(f, 1, ModSpec::Inert),
    }
}

/// `TableColumnContent.alignment(_:)`: pass-through copy of `self` to `indirect`.
extern "C" fn table_col_alignment(f: &mut SwiftFrame) {
    let self_meta = f.arg(1) as usize;
    if self_meta >= 0x1000 && f.indirect >= 0x1000 && f.self_ >= 0x1000 {
        obuntu_abi_swift::metadata::value_copy(self_meta as *const c_void, f.indirect as *mut u8, f.self_ as *const u8);
    }
}

/// `TableRowContent.draggable(_:)`: pass-through copy of `self` to `indirect` (`Self.Type` at arg 2).
extern "C" fn table_row_draggable(f: &mut SwiftFrame) {
    let self_meta = f.arg(2) as usize;
    if self_meta >= 0x1000 && f.indirect >= 0x1000 && f.self_ >= 0x1000 {
        obuntu_abi_swift::metadata::value_copy(self_meta as *const c_void, f.indirect as *mut u8, f.self_ as *const u8);
    }
}

/// `DynamicTableRowContent.dropDestination(for:action:)` -> `ModifiedContent<Self, OnInsertTableRowModifier>`.
extern "C" fn table_row_drop_dest(f: &mut SwiftFrame) {
    // arg0 = payload.Type, arg1 = action fn, arg2 = action ctx, arg3 = Self.Type
    let self_meta = f.arg(3) as usize;
    let mod_meta = meta("7SwiftUI24OnInsertTableRowModifierV");
    if self_meta >= 0x1000 && mod_meta >= 0x1000 && f.indirect >= 0x1000 && f.self_ >= 0x1000 {
        let result = generic(MODIFIED, &[self_meta, mod_meta]);
        let offs = field_offsets(result);
        obuntu_abi_swift::metadata::value_copy(self_meta as *const c_void, f.indirect as *mut u8, f.self_ as *const u8);
        unsafe {
            *((f.indirect as usize + offs[1]) as *mut usize) =
                new_box(crate::eval::ViewSpec::Node(crate::model::Node::Empty));
        }
    }
}

/// Modifiers whose effect is metadata for systems that have no counterpart in this
/// renderer (styles that fall back to the native look, identity, focus scopes); `n` is
/// their argument word count.
macro_rules! inert {
    ($($name:ident: $n:expr),* $(,)?) => {
        $( extern "C" fn $name(f: &mut SwiftFrame) { finish(f, $n, ModSpec::Inert); } )*
    };
}

/// `.environment(_ object: T?)` where `T: Observable`: arg0 = obj?, arg1 = Self.Type, arg2 = T.Type, arg3 = T:Observable wt.
extern "C" fn environment_observable(f: &mut SwiftFrame) {
    let obj = f.arg(0) as usize;
    let ty = f.arg(2) as usize;
    if obj >= 0x1000 {
        crate::swift::retain_object(obj);
    }
    finish(f, 1, ModSpec::EnvObservable(ty, obj));
}

// --- Presentations: .sheet, .popover, .alert ---

fn bool_binding(f: &SwiftFrame, off: usize) -> Value {
    let words = [f.arg(off), f.arg(off + 1), f.arg(off + 2)];
    let bm = generic(crate::state::BINDING, &[bool_t()]);
    Value::copy_from(bm, words.as_ptr() as usize)
}

fn opt_item_binding(f: &SwiftFrame, off: usize, item_ty: usize) -> Value {
    let bm = generic(crate::state::BINDING, &[opt_meta(item_ty)]);
    Value::copy_from(bm, f.arg(off) as usize)
}

/// Evaluates a `@noescape () -> V` view builder synchronously without retaining its context.
fn eval_noescape(f: &SwiftFrame, off: usize, ty: usize) -> Option<Value> {
    let fn_ptr = f.arg(off) as usize;
    let ctx = f.arg(off + 1) as usize;
    if fn_ptr < 0x1000 || ty < 0x1000 {
        return None;
    }
    Some(Value::init_with(ty, |buf| {
        crate::swift::call(fn_ptr, ctx, buf, &[]);
    }))
}

/// `.sheet(isPresented:onDismiss:content:)`:
/// arg0..3 = Binding<Bool>, arg3..5 = onDismiss?, arg5..7 = content, arg7 = Self.Type, arg8 = Content.Type.
extern "C" fn sheet_is_presented(f: &mut SwiftFrame) {
    let is_presented = bool_binding(f, 0);
    let on_dismiss = closure(f, 3);
    let content = closure(f, 5);
    let content_ty = f.arg(8) as usize;
    let spec = match content {
        Some(content) => ModSpec::Present(Rc::new(crate::present::PresentationSpec::SheetBool {
            is_presented,
            on_dismiss,
            content,
            content_ty,
        })),
        None => ModSpec::Inert,
    };
    finish(f, 7, spec);
}

/// `.sheet(item:onDismiss:content:)`:
/// arg0 = &Binding<Item?>, arg1..3 = onDismiss?, arg3..5 = content, arg5 = Self.Type, arg6 = Item.Type, arg7 = Content.Type.
extern "C" fn sheet_item(f: &mut SwiftFrame) {
    let item_ty = f.arg(6) as usize;
    let content_ty = f.arg(7) as usize;
    let on_dismiss = closure(f, 1);
    let content = closure(f, 3);
    let spec = if item_ty >= 0x1000 && f.arg(0) >= 0x1000 {
        match content {
            Some(content) => ModSpec::Present(Rc::new(crate::present::PresentationSpec::SheetItem {
                item: opt_item_binding(f, 0, item_ty),
                item_ty,
                on_dismiss,
                content,
                content_ty,
            })),
            None => ModSpec::Inert,
        }
    } else {
        ModSpec::Inert
    };
    finish(f, 5, spec);
}

/// `.popover(isPresented:attachmentAnchor:arrowEdge:content:)`:
/// arg0..3 = Binding<Bool>, arg3 = &anchor, arg4 = edge, arg5..7 = content, arg7 = Self.Type, arg8 = Content.Type.
extern "C" fn popover_is_presented(f: &mut SwiftFrame) {
    let is_presented = bool_binding(f, 0);
    let arrow_edge = f.arg(4) as u8;
    let content = closure(f, 5);
    let content_ty = f.arg(8) as usize;
    let spec = match content {
        Some(content) => ModSpec::Present(Rc::new(crate::present::PresentationSpec::PopoverBool {
            is_presented,
            arrow_edge,
            content,
            content_ty,
        })),
        None => ModSpec::Inert,
    };
    finish(f, 7, spec);
}

/// `.popover(item:attachmentAnchor:arrowEdge:content:)`:
/// arg0 = &Binding<Item?>, arg1 = &anchor, arg2 = edge, arg3..5 = content, arg5 = Self.Type, arg6 = Item.Type, arg7 = Content.Type.
extern "C" fn popover_item(f: &mut SwiftFrame) {
    let item_ty = f.arg(6) as usize;
    let content_ty = f.arg(7) as usize;
    let arrow_edge = f.arg(2) as u8;
    let content = closure(f, 3);
    let spec = if item_ty >= 0x1000 && f.arg(0) >= 0x1000 {
        match content {
            Some(content) => ModSpec::Present(Rc::new(crate::present::PresentationSpec::PopoverItem {
                item: opt_item_binding(f, 0, item_ty),
                item_ty,
                arrow_edge,
                content,
                content_ty,
            })),
            None => ModSpec::Inert,
        }
    } else {
        ModSpec::Inert
    };
    finish(f, 5, spec);
}

fn read_text_arg(f: &SwiftFrame, off: usize) -> String {
    let words = [f.arg(off), f.arg(off + 1), f.arg(off + 2), f.arg(off + 3)];
    crate::values::read_text(words.as_ptr() as usize)
        .into_iter()
        .map(|r| r.text)
        .collect()
}

/// `.alert(_ title: S, isPresented:actions:)`:
/// arg0 = &title, arg1..4 = Binding<Bool>, arg4..6 = actions (@noescape), arg6 = Self.Type, arg7 = S.Type, arg8 = A.Type.
extern "C" fn alert_str_actions(f: &mut SwiftFrame) {
    let is_presented = bool_binding(f, 1);
    let active = crate::present::read_bool_value(&is_presented);
    let (title, actions) = if active {
        (
            crate::values::read_string_protocol(f.arg(0) as usize, f.arg(7) as usize),
            eval_noescape(f, 4, f.arg(8) as usize),
        )
    } else {
        (String::new(), None)
    };
    finish(
        f,
        6,
        ModSpec::Present(Rc::new(crate::present::PresentationSpec::Alert {
            active,
            title,
            message: None,
            actions,
            is_presented,
        })),
    );
}

/// `.alert(_ title: S, isPresented:actions:message:)`:
/// arg0 = &title, arg1..4 = Binding<Bool>, arg4..6 = actions, arg6..8 = message, arg8 = Self.Type, arg9 = S.Type, arg10 = A.Type, arg11 = M.Type.
extern "C" fn alert_str_actions_msg(f: &mut SwiftFrame) {
    let is_presented = bool_binding(f, 1);
    let active = crate::present::read_bool_value(&is_presented);
    let (title, actions, message) = if active {
        (
            crate::values::read_string_protocol(f.arg(0) as usize, f.arg(9) as usize),
            eval_noescape(f, 4, f.arg(10) as usize),
            eval_noescape(f, 6, f.arg(11) as usize),
        )
    } else {
        (String::new(), None, None)
    };
    finish(
        f,
        8,
        ModSpec::Present(Rc::new(crate::present::PresentationSpec::Alert {
            active,
            title,
            message,
            actions,
            is_presented,
        })),
    );
}

/// `.alert(_ title: Text, isPresented:actions:)`:
/// arg0..4 = Text, arg4..7 = Binding<Bool>, arg7..9 = actions (@noescape), arg9 = Self.Type, arg10 = A.Type.
extern "C" fn alert_text_actions(f: &mut SwiftFrame) {
    let is_presented = bool_binding(f, 4);
    let active = crate::present::read_bool_value(&is_presented);
    let (title, actions) = if active {
        (read_text_arg(f, 0), eval_noescape(f, 7, f.arg(10) as usize))
    } else {
        (String::new(), None)
    };
    finish(
        f,
        9,
        ModSpec::Present(Rc::new(crate::present::PresentationSpec::Alert {
            active,
            title,
            message: None,
            actions,
            is_presented,
        })),
    );
}

/// `.alert(_ title: Text, isPresented:actions:message:)`:
/// arg0..4 = Text, arg4..7 = Binding<Bool>, arg7..9 = actions, arg9..11 = message, arg11 = Self.Type, arg12 = A.Type, arg13 = M.Type.
extern "C" fn alert_text_actions_msg(f: &mut SwiftFrame) {
    let is_presented = bool_binding(f, 4);
    let active = crate::present::read_bool_value(&is_presented);
    let (title, actions, message) = if active {
        (
            read_text_arg(f, 0),
            eval_noescape(f, 7, f.arg(12) as usize),
            eval_noescape(f, 9, f.arg(13) as usize),
        )
    } else {
        (String::new(), None, None)
    };
    finish(
        f,
        11,
        ModSpec::Present(Rc::new(crate::present::PresentationSpec::Alert {
            active,
            title,
            message,
            actions,
            is_presented,
        })),
    );
}

inert! {
    inert0: 0,
    inert1: 1,
    inert2: 2,
    inert3: 3,
    inert4: 4,
    inert5: 5,
    inert6: 6,
    inert7: 7,
    inert8: 8,
    inert9: 9,
    inert10: 10,
    inert12: 12,
}

crate::swift_fns! {
    "_$s7SwiftUI4ViewPAAE8onAppear7performQryycSg_tF" => obuntu_sui_m_on_appear: on_appear,
    "_$s7SwiftUI4ViewPAAE8onChange2of7initial_Qrqd___Sbyqd___qd__tctSQRd__lF" => obuntu_sui_m_on_change2: on_change_old_new,
    "_$s7SwiftUI4ViewPAAE8onChange2of7initial_Qrqd___SbyyctSQRd__lF" => obuntu_sui_m_on_change0: on_change_plain,
    "_$s7SwiftUI4ViewPAAE8onChange2of7performQrqd___yqd__ctSQRd__lF" => obuntu_sui_m_on_change1: on_change_new,
    "_$s7SwiftUI4ViewPAAE11onDisappear7performQryycSg_tF" => obuntu_sui_m_on_disappear: on_disappear,
    "_$s7SwiftUI4ViewPAAE5frame5width6height9alignmentQr12CoreGraphics7CGFloatVSg_AkA9AlignmentVtF" => obuntu_sui_m_frame: frame_fixed,
    "_$s7SwiftUI4ViewPAAE5frame8minWidth05idealF003maxF00E6Height0gI00hI09alignmentQr12CoreGraphics7CGFloatVSg_A5oA9AlignmentVtF" => obuntu_sui_m_flex_frame: frame_flexible,
    "_$s7SwiftUI4ViewPAAE7paddingyQrAA4EdgeO3SetV_12CoreGraphics7CGFloatVSgtF" => obuntu_sui_m_padding_edges: padding_edges,
    "_$s7SwiftUI4ViewPAAE7paddingyQr12CoreGraphics7CGFloatVF" => obuntu_sui_m_padding_length: padding_length,
    "_$s7SwiftUI4ViewPAAE7paddingyQrAA10EdgeInsetsVF" => obuntu_sui_m_padding_insets: padding_insets,
    "_$s7SwiftUI4ViewPAAE6offset1x1yQr12CoreGraphics7CGFloatV_AItF" => obuntu_sui_m_offset: offset_xy,
    "_$s7SwiftUI4ViewPAAE7opacityyQrSdF" => obuntu_sui_m_opacity: opacity,
    "_$s7SwiftUI4ViewPAAE15foregroundColoryQrAA0E0VSgF" => obuntu_sui_m_fg_color: foreground_color,
    "_$s7SwiftUI4ViewPAAE15foregroundStyleyQrqd__AA05ShapeE0Rd__lF" => obuntu_sui_m_fg_style: foreground_style,
    "_$s7SwiftUI4ViewPAAE4tintyQrAA5ColorVSgF" => obuntu_sui_m_tint_color: tint_color,
    "_$s7SwiftUI4ViewPAAE4tintyQrqd__SgAA10ShapeStyleRd__lF" => obuntu_sui_m_tint_style: tint_style,
    "_$s7SwiftUI4ViewPAAE4fontyQrAA4FontVSgF" => obuntu_sui_m_font: font,
    "_$s7SwiftUI4ViewPAAE10fontWeightyQrAA4FontV0E0VSgF" => obuntu_sui_m_font_weight: font_weight,
    "_$s7SwiftUI4ViewPAAE4boldyQrSbF" => obuntu_sui_m_bold: bold,
    "_$s7SwiftUI4ViewPAAE4helpyQrqd__SyRd__lF" => obuntu_sui_m_help: help_string,
    "_$s7SwiftUI4ViewPAAE4helpyQrAA18LocalizedStringKeyVF" => obuntu_sui_m_help_key: help_key,
    "_$s7SwiftUI4ViewPAAE4helpyQrAA4TextVF" => obuntu_sui_m_help_text: inert4,
    "_$s7SwiftUI4ViewPAAE11contextMenu9menuItemsQrqd__yXE_tAaBRd__lF" => obuntu_sui_m_context_menu: inert2,
    "_$s7SwiftUI4ViewPAAE12scenePaddingyQrAA4EdgeO3SetVF" => obuntu_sui_m_scene_padding: inert1,
    "_$s7SwiftUI4ViewPAAE20scrollBounceBehavior_4axesQrAA06ScrolleF0V_AA4AxisO3SetVtF" => obuntu_sui_m_scroll_bounce: inert2,
    "_$s7SwiftUI4ViewPAAE22containerRelativeFrame_9alignmentQrAA4AxisO3SetV_AA9AlignmentVtF" => obuntu_sui_m_container_rel_frame: inert3,
    "_$s7SwiftUI4ViewPAAE8disabledyQrSbF" => obuntu_sui_m_disabled: disabled,
    "_$s7SwiftUI4ViewPAAE9fixedSizeQryF" => obuntu_sui_m_fixed_size: fixed_size,
    "_$s7SwiftUI4ViewPAAE9fixedSize10horizontal8verticalQrSb_SbtF" => obuntu_sui_m_fixed_size_axes: fixed_size_axes,
    "_$s7SwiftUI4ViewPAAE12cornerRadius_11antialiasedQr12CoreGraphics7CGFloatV_SbtF" => obuntu_sui_m_corner_radius: corner_radius,
    "_$s7SwiftUI4ViewPAAE10background_9alignmentQrqd___AA9AlignmentVtAaBRd__lF" => obuntu_sui_m_background: background_view,
    "_$s7SwiftUI4ViewPAAE10background9alignment7contentQrAA9AlignmentV_qd__yXEtAaBRd__lF" => obuntu_sui_m_background_content: background_content,
    "_$s7SwiftUI4ViewPAAE11environmentyQrs15WritableKeyPathCyAA17EnvironmentValuesVqd__G_qd__tlF" => obuntu_sui_m_environment: environment_value,
    "_$s7SwiftUI4ViewPAAE20transformEnvironment_0D0Qrs15WritableKeyPathCyAA0E6ValuesVqd__G_yqd__zctlF" => obuntu_sui_m_transform_environment: transform_environment,
    "_$s7SwiftUI4ViewPAAE9blendModeyQrAA05BlendE0OF" => obuntu_sui_m_blend_mode: blend_mode,
    "_$s7SwiftUI4ViewPAAE7onHover7performQrySbc_tF" => obuntu_sui_m_on_hover: on_hover,
    "_$s7SwiftUI4ViewPAAE16keyboardShortcutyQrAA08KeyboardE0VF" => obuntu_sui_m_shortcut: keyboard_shortcut,
    "_$s7SwiftUI4ViewPAAE16keyboardShortcutyQrAA08KeyboardE0VSgF" => obuntu_sui_m_shortcut_opt: keyboard_shortcut,
    "_$s7SwiftUI4ViewPAAE16keyboardShortcut_9modifiersQrAA13KeyEquivalentV_AA14EventModifiersVtF" => obuntu_sui_m_shortcut_key: keyboard_shortcut_key,
    "_$s7SwiftUI4ViewPAAE7focusedyQrAA10FocusStateV7BindingVySb_GF" => obuntu_sui_m_focused: focused_bool,
    "_$s7SwiftUI4ViewPAAE7focused_6equalsQrAA10FocusStateV7BindingVyqd___G_qd__tSHRd__lF" => obuntu_sui_m_focused_equals: focused_equals,
    "_$s7SwiftUI4ViewPAAE20accessibilityFocused_6equalsQrAA23AccessibilityFocusStateV7BindingVyqd___G_qd__tSHRd__lF" => obuntu_sui_m_ax_focused_equals: focused_equals,
    "_$s7SwiftUI4ViewPAAE4maskyQrqd__AaBRd__lF" => obuntu_sui_m_mask: mask_view,
    "_$s7SwiftUI4ViewPAAE4mask9alignment_QrAA9AlignmentV_qd__yXEtAaBRd__lF" => obuntu_sui_m_mask_content: mask_content,
    "_$s7SwiftUI4ViewPAAE7overlay_9alignmentQrqd___AA9AlignmentVtAaBRd__lF" => obuntu_sui_m_overlay: overlay_view,
    "_$s7SwiftUI4ViewPAAE7overlay9alignment7contentQrAA9AlignmentV_qd__yXEtAaBRd__lF" => obuntu_sui_m_overlay_content: overlay_content,
    "_$s7SwiftUI4ViewPAAE10background_20ignoresSafeAreaEdgesQrqd___AA4EdgeO3SetVtAA10ShapeStyleRd__lF" => obuntu_sui_m_background_style: background_style,
    "_$s7SwiftUI4ViewPAAE12onTapGesture5count7performQrSi_yyctF" => obuntu_sui_m_on_tap: on_tap,
    "_$s7SwiftUI4ViewPAAE11buttonStyleyQrqd__AA06ButtonE0Rd__lF" => obuntu_sui_m_button_style: app_button_style,
    "_$s7SwiftUI4ViewPAAE11buttonStyleyQrqd__AA015PrimitiveButtonE0Rd__lF" => obuntu_sui_m_prim_button_style: primitive_button_style,
    "_$s7SwiftUI4ViewPAAE9lineLimityQrSiSgF" => obuntu_sui_m_line_limit: line_limit,
    "_$s7SwiftUI4ViewPAAE22multilineTextAlignmentyQrAA0eF0OF" => obuntu_sui_m_multiline: multiline_alignment,
    "_$s7SwiftUI4ViewPAAE6shadow5color6radius1x1yQrAA5ColorV_12CoreGraphics7CGFloatVA2KtF" => obuntu_sui_m_shadow: shadow,
    "_$s7SwiftUI4ViewPAAE6shadow5color6radius1x1yQrAA5ColorV_12CoreGraphics7CGFloatVA2MtF" => obuntu_sui_m_shadow2: shadow,
    "_$s7SwiftUI4ViewPAAE6hiddenQryF" => obuntu_sui_m_hidden: hidden,
    "_$s7SwiftUI4ViewPAAE16allowsHitTestingyQrSbF" => obuntu_sui_m_hit_testing: allows_hit_testing,
    "_$s7SwiftUI4ViewPAAE11aspectRatio_11contentModeQr12CoreGraphics7CGFloatVSg_AA07ContentG0OtF" => obuntu_sui_m_aspect_ratio: aspect_ratio,
    "_$s7SwiftUI4ViewPAAE11scaleEffect_6anchorQr12CoreGraphics7CGFloatV_AA9UnitPointVtF" => obuntu_sui_m_scale: scale_effect,
    "_$s7SwiftUI4ViewPAAE14rotationEffect_6anchorQrAA5AngleV_AA9UnitPointVtF" => obuntu_sui_m_rotation: rotation_effect,
    "_$s7SwiftUI4ViewPAAE4blur6radius6opaqueQr12CoreGraphics7CGFloatV_SbtF" => obuntu_sui_m_blur: blur_effect,
    "_$s7SwiftUI4ViewPAAE8position1x1yQr12CoreGraphics7CGFloatV_AItF" => obuntu_sui_m_pos_xy: position_xy,
    "_$s7SwiftUI4ViewPAAE8positionyQrSo7CGPointVF" => obuntu_sui_m_pos_pt: position_xy,
    "_$s7SwiftUI4ViewPAAE7clipped11antialiasedQrSb_tF" => obuntu_sui_m_clipped: clipped,
    "_$s7SwiftUI4ViewPAAE6zIndexyQrSdF" => obuntu_sui_m_z_index: z_index,
    "_$s7SwiftUI4ViewPAAE9animation_5valueQrAA9AnimationVSg_qd__tSQRd__lF" => obuntu_sui_m_anim_val: animation_value,
    "_$s7SwiftUI4ViewPAAE11transactionyQryAA11TransactionVzcF" => obuntu_sui_m_transaction: transaction_mod,
    "_$s7SwiftUI4ViewPAAE14truncationModeyQrAA4TextV010TruncationE0OF" => obuntu_sui_m_trunc_mode: truncation_mode,
    "_$s7SwiftUI4ViewPAAE13menuIndicatoryQrAA10VisibilityOF" => obuntu_sui_m_menu_ind: menu_indicator,
    "_$s7SwiftUI4ViewPAAE8modifieryAA15ModifiedContentVyxqd__Gqd__lF" => obuntu_sui_m_modifier: modifier,
    "_$s7SwiftUI4ViewPAAE23accessibilityIdentifieryAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGSSF" => obuntu_sui_m_ax_id: accessibility_string,
    "_$s7SwiftUI4ViewPAAE19accessibilityHiddenyAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGSbF" => obuntu_sui_m_ax_hidden: accessibility_bool,
    "_$s7SwiftUI4ViewPAAE18accessibilityLabelyAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGqd__SyRd__lF" => obuntu_sui_m_ax_label: accessibility_generic,
    "_$s7SwiftUI4ViewPAAE18accessibilityLabelyAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGAA4TextVF" => obuntu_sui_m_ax_label_text: accessibility_text,
    "_$s7SwiftUI4ViewPAAE18accessibilityLabel_9isEnabledAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGAA4TextV_SbtF" => obuntu_sui_m_ax_label_text_en: accessibility_text_bool,
    "_$s7SwiftUI4ViewPAAE25accessibilitySortPriorityyAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGSdF" => obuntu_sui_m_ax_sort_priority: accessibility_double,
    "_$s7SwiftUI4ViewPAAE24accessibilityLabeledPair4role2id2inQrAA013AccessibilityeF4RoleO_qd__AA9NamespaceV2IDVtSHRd__lF" => obuntu_sui_m_ax_labeled_pair: inert3,
    "_$s7SwiftUI4ViewPAAE17accessibilityHintyAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGqd__SyRd__lF" => obuntu_sui_m_ax_hint: accessibility_generic,
    "_$s7SwiftUI4ViewPAAE18accessibilityValueyAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGqd__SyRd__lF" => obuntu_sui_m_ax_val: accessibility_generic,
    "_$s7SwiftUI4ViewPAAE18accessibilityValueyAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGAA4TextVF" => obuntu_sui_m_ax_value_text: accessibility_text,
    "_$s7SwiftUI4ViewPAAE12buttonSizingyQrAA06ButtonE0VF" => obuntu_sui_m_button_sizing: inert1,
    "_$s7SwiftUI4ViewPAAE22accessibilityAddTraitsyAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGAA0iF0VF" => obuntu_sui_m_ax_add_traits: accessibility_generic,
    "_$s7SwiftUI4ViewPAAE25accessibilityRemoveTraitsyAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGAA0iF0VF" => obuntu_sui_m_ax_rem_traits: accessibility_generic,
    "_$s7SwiftUI4ViewPAAE19accessibilityAction5named_AA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGAA4TextV_yyctF" => obuntu_sui_m_ax_action_named: accessibility_text_action,
    "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE17accessibilityHintyACyxAEGAA4TextVF" => obuntu_sui_mc_ax_hint_text: ax_chain4,
    "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE17accessibilityHintyACyxAEGqd__SyRd__lF" => obuntu_sui_mc_ax_hint_str: ax_chain1,
    "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE18accessibilityLabelyACyxAEGqd__SyRd__lF" => obuntu_sui_mc_ax_label_str: ax_chain1,
    "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE18accessibilityLabelyACyxAEGAA4TextVF" => obuntu_sui_mc_ax_label_text: ax_chain4,
    "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE20accessibilityHeadingyACyxAEGAA0eI5LevelOF" => obuntu_sui_mc_ax_heading: ax_chain1,
    "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE18accessibilityValueyACyxAEGAA4TextVF" => obuntu_sui_mc_ax_val_text: ax_chain4,
    "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE18accessibilityValueyACyxAEGqd__SyRd__lF" => obuntu_sui_mc_ax_val_str: ax_chain1,
    "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE22accessibilityAddTraitsyACyxAEGAA0eJ0VF" => obuntu_sui_m_mod_ax_add_traits: modified_accessibility_copy,
    "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE23accessibilityIdentifieryACyxAEGSSF" => obuntu_sui_mc_ax_id: ax_chain2,
    "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE19accessibilityAction5named_ACyxAEGAA4TextV_yyctF" => obuntu_sui_mc_ax_action_named: ax_chain6,
    "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE19accessibilityActionyACyxAEGAA0eI4KindV_yyctF" => obuntu_sui_mc_ax_action: ax_chain3,
    "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE29accessibilityAdjustableActionyACyxAEGyAA0E19AdjustmentDirectionOcF" => obuntu_sui_mc_ax_adj: ax_chain2,
    "_$s7SwiftUI4ViewPAAE20accessibilityElement8childrenQrAA26AccessibilityChildBehaviorV_tF" => obuntu_sui_m_ax_element: inert1,
    "_$s7SwiftUI4ViewPAAE20disclosureGroupStyleyQrqd__AA010DisclosureeF0Rd__lF" => obuntu_sui_m_disclosure_style: disclosure_group_style,
    "_$s7SwiftUI4ViewPAAE13symbolVariantyQrAA14SymbolVariantsVF" => obuntu_sui_m_symbol_variant: inert1,
    "_$s7SwiftUI4ViewPAAE23labelIconToTitleSpacingyQr12CoreGraphics7CGFloatVF" => obuntu_sui_m_label_icon_spacing: inert0,
    "_$s7SwiftUI4ViewPAAE16listRowSeparator_5edgesQrAA10VisibilityO_AA12VerticalEdgeO3SetVtF" => obuntu_sui_m_list_row_sep: inert2,
    "_$s7SwiftUI4ViewPAAE12fileImporter11isPresented19allowedContentTypes12onCompletionQrAA7BindingVySbG_Say22UniformTypeIdentifiers6UTTypeVGys6ResultOy10Foundation3URLVs5Error_pGctF" => obuntu_sui_m_file_importer: inert6,
    "_$s7SwiftUI4ViewPAAE26fileDialogDefaultDirectoryyQr10Foundation3URLVSgF" => obuntu_sui_m_file_dialog_dir: inert1,
    "_$s7SwiftUI4ViewPAAE9onCommand_7performQr10ObjectiveC8SelectorV_yycSgtF" => obuntu_sui_m_on_command: inert3,
    "_$s7SwiftUI4ViewPAAE8copyableyQrSayqd__GyXA16CoreTransferable0F0Rd__lF" => obuntu_sui_m_copyable: inert2,
    "_$s7SwiftUI4ViewPAAE10tableStyleyQrqd__AA05TableE0Rd__lF" => obuntu_sui_m_table_style: inert1,
    "_$s7SwiftUI4ViewPAAE9menuStyleyQrqd__AA04MenuE0Rd__lF" => obuntu_sui_m_menu_style: inert1,
    "_$s7SwiftUI18TableColumnContentPAAE9alignmentyQrAA0cD9AlignmentVF" => obuntu_sui_m_table_col_align: table_col_alignment,
    "_$s7SwiftUI15TableRowContentPAAE9draggableyQrqd__yXA16CoreTransferable0H0Rd__lF" => obuntu_sui_m_table_row_drag: table_row_draggable,
    "_$s7SwiftUI22DynamicTableRowContentPAAE15dropDestination3for6actionAA08ModifiedF0VyxAA08OnInsertdE8ModifierVGqd__m_ySi_Sayqd__Gtct16CoreTransferable0P0Rd__lF" => obuntu_sui_m_table_row_drop: table_row_drop_dest,
    "_$s7SwiftUI4ViewPAAE21containerCornerOffset_9sizeToFitQrAA4EdgeO3SetV_SbtF" => obuntu_sui_m_corner_offset: inert2,
    "_$s7SwiftUI4ViewP010_StoreKit_aB0E22subscriptionStatusTask3for8priority6actionQrSS_ScPyAD011EntitlementH5StateOySay0dE07ProductV16SubscriptionInfoV0G0VGGYactF" => obuntu_sui_m_sub_status_task: inert5,
    "_$s7SwiftUI4ViewPAAE12labelsHiddenQryF" => obuntu_sui_m_labels_hidden: inert0,
    "_$s7SwiftUI4ViewPAAE10unredactedQryF" => obuntu_sui_m_unredacted: inert0,
    "_$s7SwiftUI4ViewPAAE8redacted6reasonQrAA16RedactionReasonsV_tF" => obuntu_sui_m_redacted: inert1,
    "_$s7SwiftUI4ViewPAAE7popover4item16attachmentAnchor9arrowEdge7contentQrAA7BindingVyqd__SgG_AA017PopoverAttachmentG0OAA0I0Oqd_0_qd__cts12IdentifiableRd__AaBRd_0_r0_lF" => obuntu_sui_m_popover_item: popover_item,
    "_$s7SwiftUI4ViewPAAE7popover11isPresented16attachmentAnchor9arrowEdge7contentQrAA7BindingVySbG_AA017PopoverAttachmentH0OAA0J0Oqd__yctAaBRd__lF" => obuntu_sui_m_popover_pres: popover_is_presented,
    "_$s7SwiftUI4ViewPAAE11popoverCore4item16attachmentAnchor10arrowEdges7contentQrAA7BindingVyqd__SgG_AA017PopoverAttachmentH0OAA4EdgeO3SetVSgqd_0_qd__cts12IdentifiableRd__AaBRd_0_r0_lF" => obuntu_sui_m_popover_core_item: inert5,
    "_$s7SwiftUI4ViewPAAE11popoverCore11isPresented16attachmentAnchor10arrowEdges0F10Detachable7contentQrAA7BindingVySbG_AA017PopoverAttachmentI0OAA4EdgeO3SetVSgSbqd__yctAaBRd__lF" => obuntu_sui_m_popover_core_pres: inert8,
    "_$s7SwiftUI4ViewPAAE5alert_11isPresented10presenting7actions7messageQrqd___AA7BindingVySbGqd_2_Sgqd_0_qd_2_XEqd_1_qd_2_XEtSyRd__AaBRd_0_AaBRd_1_r2_lF" => obuntu_sui_m_alert_presenting_msg: inert9,
    "_$s7SwiftUI4ViewPAAE5alert_11isPresented10presenting7actions7messageQrAA4TextV_AA7BindingVySbGqd_1_Sgqd__qd_1_XEqd_0_qd_1_XEtAaBRd__AaBRd_0_r1_lF" => obuntu_sui_m_alert_text_pres_msg: inert12,
    "_$s7SwiftUI4ViewPAAE5alert_11isPresented10presenting7actionsQrqd___AA7BindingVySbGqd_1_Sgqd_0_qd_1_XEtSyRd__AaBRd_0_r1_lF" => obuntu_sui_m_alert_pres: inert7,
    "_$s7SwiftUI4ViewPAAE5alert_11isPresented7actions7messageQrqd___AA7BindingVySbGqd_0_yXEqd_1_yXEtSyRd__AaBRd_0_AaBRd_1_r1_lF" => obuntu_sui_m_alert_msg: alert_str_actions_msg,
    "_$s7SwiftUI4ViewPAAE5alert_11isPresented7actionsQrAA4TextV_AA7BindingVySbGqd__yXEtAaBRd__lF" => obuntu_sui_m_alert_text: alert_text_actions,
    "_$s7SwiftUI4ViewPAAE5alert_11isPresented7actions7messageQrAA4TextV_AA7BindingVySbGqd__yXEqd_0_yXEtAaBRd__AaBRd_0_r0_lF" => obuntu_sui_m_alert_text_msg: alert_text_actions_msg,
    "_$s7SwiftUI4ViewPAAE5alert_11isPresented7actionsQrqd___AA7BindingVySbGqd_0_yXEtSyRd__AaBRd_0_r0_lF" => obuntu_sui_m_alert_str: alert_str_actions,
    "_$s7SwiftUI4ViewPAAE5alert11isPresented5error7actions7messageQrAA7BindingVySbG_qd__Sgqd_0_qd__XEqd_1_qd__XEt10Foundation14LocalizedErrorRd__AaBRd_0_AaBRd_1_r1_lF" => obuntu_sui_m_alert_err_msg: inert8,
    "_$s7SwiftUI4ViewPAAE5alert11isPresented5error7actionsQrAA7BindingVySbG_qd__Sgqd_0_yXEt10Foundation14LocalizedErrorRd__AaBRd_0_r0_lF" => obuntu_sui_m_alert_err: inert6,
    "_$s7SwiftUI4ViewPAAE5alert11isPresented7contentQrAA7BindingVySbG_AA5AlertVyXEtF" => obuntu_sui_m_alert_legacy_pres: inert5,
    "_$s7SwiftUI4ViewPAAE5alert4item7contentQrAA7BindingVyqd__SgG_AA5AlertVqd__XEts12IdentifiableRd__lF" => obuntu_sui_m_alert_legacy_item: inert3,
    "_$s7SwiftUI4ViewPAAE18confirmationDialog_11isPresented15titleVisibility10presenting7actions7messageQrqd___AA7BindingVySbGAA0I0Oqd_2_Sgqd_0_qd_2_XEqd_1_qd_2_XEtSyRd__AaBRd_0_AaBRd_1_r2_lF" => obuntu_sui_m_conf_pres_msg: inert10,
    "_$s7SwiftUI4ViewPAAE18confirmationDialog_11isPresented15titleVisibility10presenting7actionsQrqd___AA7BindingVySbGAA0I0Oqd_1_Sgqd_0_qd_1_XEtSyRd__AaBRd_0_r1_lF" => obuntu_sui_m_conf_pres: inert8,
    "_$s7SwiftUI4ViewPAAE18confirmationDialog_11isPresented15titleVisibility7actions7messageQrqd___AA7BindingVySbGAA0I0Oqd_0_yXEqd_1_yXEtSyRd__AaBRd_0_AaBRd_1_r1_lF" => obuntu_sui_m_conf_msg: inert9,
    "_$s7SwiftUI4ViewPAAE18confirmationDialog_11isPresented15titleVisibility7actionsQrqd___AA7BindingVySbGAA0I0Oqd_0_yXEtSyRd__AaBRd_0_r0_lF" => obuntu_sui_m_conf: inert7,
    "_$s7SwiftUI4ViewPAAE18presentationSizingyQrqd__AA012PresentationE0Rd__lF" => obuntu_sui_m_pres_sizing: inert1,
    "_$s7SwiftUI4ViewPAAE22presentationBackgroundyQrqd__AA10ShapeStyleRd__lF" => obuntu_sui_m_pres_bg: inert1,
    "_$s7SwiftUI4ViewPAAE24presentationCornerRadiusyQr12CoreGraphics7CGFloatVSgF" => obuntu_sui_m_pres_radius: inert2,
    "_$s7SwiftUI4ViewPAAE25presentationDragIndicatoryQrAA10VisibilityOF" => obuntu_sui_m_pres_drag: inert1,
    "_$s7SwiftUI4ViewPAAE29presentationCompactAdaptationyQrAA012PresentationF0VF" => obuntu_sui_m_pres_adapt: inert1,
    "_$s7SwiftUI4ViewPAAE26interactiveDismissDisabledyQrSbF" => obuntu_sui_m_pres_dismiss: inert1,
    "_$s7SwiftUI4ViewPAAE19presentationDetentsyQrShyAA18PresentationDetentVGF" => obuntu_sui_m_pres_detents: inert1,
    "_$s7SwiftUI4ViewPAAE19focusEffectDisabledyQrSbF" => obuntu_sui_m_focus_effect_disabled: inert1,
    "_$s7SwiftUI4ViewPAAE14scrollDisabledyQrSbF" => obuntu_sui_m_scroll_disabled: inert1,
    "_$s7SwiftUI4ViewPAAE11submitScopeyQrSbF" => obuntu_sui_m_submit_scope: inert1,
    "_$s7SwiftUI4ViewPAAE11submitLabelyQrAA06SubmitE0VF" => obuntu_sui_m_submit_label: inert1,
    "_$s7SwiftUI4ViewPAAE10fontDesignyQrAA4FontV0E0OSgF" => obuntu_sui_m_font_design: inert1,
    "_$s7SwiftUI4ViewPAAE16labelsVisibilityyQrAA0E0OF" => obuntu_sui_m_labels_vis: inert1,
    "_$s7SwiftUI4ViewPAAE16headerProminenceyQrAA0E0OF" => obuntu_sui_m_header_prom: inert1,
    "_$s7SwiftUI4ViewPAAE15navigationTitleyQrqd__SyRd__lF" => obuntu_sui_m_nav_title_str: inert1,
    "_$s7SwiftUI4ViewPAAE015navigationSplitC5StyleyQrqd__AA010NavigationecF0Rd__lF" => obuntu_sui_m_nav_split_style: inert1,
    "_$s7SwiftUI4ViewPAAE15textEditorStyleyQrqd__AA04TexteF0Rd__lF" => obuntu_sui_m_text_editor_style: inert1,
    "_$s7SwiftUI4ViewPAAE15datePickerStyleyQrqd__AA04DateeF0Rd__lF" => obuntu_sui_m_date_picker_style: inert1,
    "_$s7SwiftUI4ViewPAAE9onOpenURL7performQry10Foundation0F0Vc_tF" => obuntu_sui_m_on_open_url: inert2,
    "_$s7SwiftUI4ViewPAAE11refreshable6actionQryyYaYbc_tF" => obuntu_sui_m_refreshable: inert2,
    "_$s7SwiftUI4ViewPAAE22onContinueUserActivity_7performQrSS_ySo06NSUserG0CctF" => obuntu_sui_m_on_continue_ua: inert4,
    "_$s7SwiftUI4ViewPAAE19labeledContentStyleyQrqd__AA07LabeledeF0Rd__lF" => obuntu_sui_m_labeled_style: labeled_style,
    "_$s7SwiftUI4ViewPAAE14textFieldStyleyQrqd__AA04TexteF0Rd__lF" => obuntu_sui_m_tf_style: text_field_style,
    "_$s7SwiftUI4ViewPAAE11pickerStyleyQrqd__AA06PickerE0Rd__lF" => obuntu_sui_m_picker_style: inert1,
    "_$s7SwiftUI4ViewPAAE9listStyleyQrqd__AA04ListE0Rd__lF" => obuntu_sui_m_list_style: inert1,
    "_$s7SwiftUI4ViewPAAE9formStyleyQrqd__AA04FormE0Rd__lF" => obuntu_sui_m_form_style: inert1,
    "_$s7SwiftUI4ViewPAAE21onModifierKeysChanged4mask7initial_QrAA14EventModifiersV_SbyAH_AHtctF" => obuntu_sui_m_on_modifier_keys: on_modifier_keys,
    "_$s7SwiftUI4ViewPAAE10labelStyleyQrqd__AA05LabelE0Rd__lF" => obuntu_sui_m_label_style: label_style,
    "_$s7SwiftUI4ViewPAAE11toggleStyleyQrqd__AA06ToggleE0Rd__lF" => obuntu_sui_m_toggle_style: toggle_style,
    "_$s7SwiftUI4ViewPAAE08progressC5StyleyQrqd__AA08ProgresscE0Rd__lF" => obuntu_sui_m_progress_style: progress_style,
    "_$s7SwiftUI4ViewPAAE11controlSizeyQrAA07ControlE0OF" => obuntu_sui_m_control_size: control_size,
    "_$s7SwiftUI4ViewPAAE2idyQrqd__SHRd__lF" => obuntu_sui_m_id: id_view,
    "_$s7SwiftUI4ViewPAAE13textSelectionyQrqd__AA17TextSelectabilityRd__lF" => obuntu_sui_m_text_selection: inert1,
    "_$s7SwiftUI4ViewPAAE21disableAutocorrectionyQrSbSgF" => obuntu_sui_m_autocorrect: inert1,
    "_$s7SwiftUI4ViewPAAE15ignoresSafeArea_5edgesQrAA0eF7RegionsV_AA4EdgeO3SetVtF" => obuntu_sui_m_safe_area: ignores_safe_area,
    "_$s7SwiftUI4ViewPAAE10monospacedyQrSbF" => obuntu_sui_m_monospaced: inert1,
    "_$s7SwiftUI4ViewPAAE15monospacedDigitQryF" => obuntu_sui_m_monospaced_digit: inert0,
    "_$s7SwiftUI4ViewPAAE16compositingGroupQryF" => obuntu_sui_m_compositing: compositing_group,
    "_$s7SwiftUI4ViewPAAE14layoutPriorityyQrSdF" => obuntu_sui_m_layout_priority: layout_priority,
    "_$s7SwiftUI4ViewPAAE11environmentyQrqd__SgRld__C11Observation10ObservableRd__lF" => obuntu_sui_m_env_obs: environment_observable,
    "_$s7SwiftUI4ViewPAAE10background_2in9fillStyleQrqd___qd_0_AA04FillG0VtAA05ShapeG0Rd__AA0I0Rd_0_r0_lF" => obuntu_sui_m_bg_in_shape: inert3,
    "_$s7SwiftUI4ViewPAAE10onKeyPress6phases6actionQrAA0eF0V6PhasesV_AH6ResultOAHctF" => obuntu_sui_m_on_keypress: inert3,
    "_$s7SwiftUI4ViewPAAE10transitionyQrAA13AnyTransitionVF" => obuntu_sui_m_transition: inert1,
    "_$s7SwiftUI4ViewPAAE12drawingGroup6opaque9colorModeQrSb_AA014ColorRenderingH0OtF" => obuntu_sui_m_drawing_group: inert2,
    "_$s7SwiftUI4ViewPAAE13onExitCommand7performQryycSg_tF" => obuntu_sui_m_on_exit_cmd: inert2,
    "_$s7SwiftUI4ViewPAAE15onDeleteCommand7performQryycSg_tF" => obuntu_sui_m_on_del_cmd: inert2,
    "_$s7SwiftUI4ViewPAAE14alignmentGuide_12computeValueQrAA19HorizontalAlignmentV_12CoreGraphics7CGFloatVAA0C10DimensionsVctF" => obuntu_sui_m_align_guide: inert3,
    "_$s7SwiftUI4ViewPAAE14contentMargins__3forQrAA4EdgeO3SetV_12CoreGraphics7CGFloatVSgAA22ContentMarginPlacementVtF" => obuntu_sui_m_content_margins: inert4,
    "_$s7SwiftUI4ViewPAAE17dragConfigurationyQrAA04DragE0VF" => obuntu_sui_m_drag_cfg: inert1,
    "_$s7SwiftUI4ViewPAAE18confirmationDialog_11isPresented15titleVisibility7actionsQrAA18LocalizedStringKeyV_AA7BindingVySbGAA0I0Oqd__yXEtAaBRd__lF" => obuntu_sui_m_confirm_dlg: inert10,
    "_$s7SwiftUI15ModifiedContentVA2A31AccessibilityAttachmentModifierVRs_rlE19accessibilityHiddenyACyxAEGSbF" => obuntu_sui_m_mod_ax_hidden: modified_accessibility_copy,
    "_$s7SwiftUI4ViewPAAE20onDragSessionUpdatedyQryAA0eF0VcF" => obuntu_sui_m_on_drag_sess: inert2,
    "_$s7SwiftUI4ViewPAAE20onDropSessionUpdatedyQryAA0eF0VcF" => obuntu_sui_m_on_drop_sess: inert2,
    "_$s7SwiftUI4ViewPAAE23dialogSuppressionToggle12isSuppressedQrAA7BindingVySbG_tF" => obuntu_sui_m_dlg_suppress: inert3,
    "_$s7SwiftUI4ViewPAAE5sheet11isPresented9onDismiss7contentQrAA7BindingVySbG_yycSgqd__yctAaBRd__lF" => obuntu_sui_m_sheet_pres: sheet_is_presented,
    "_$s7SwiftUI4ViewPAAE5sheet4item9onDismiss7contentQrAA7BindingVyqd__SgG_yycSgqd_0_qd__cts12IdentifiableRd__AaBRd_0_r0_lF" => obuntu_sui_m_sheet_item: sheet_item,
    "_$s7SwiftUI4ViewPAAE6onDrag_7previewQrSo14NSItemProviderCyc_qd__yXEtAaBRd__lF" => obuntu_sui_m_on_drag_prev: inert4,
    "_$s7SwiftUI4ViewPAAE6onDrop2of10isTargeted7performQrSay22UniformTypeIdentifiers6UTTypeVG_AA7BindingVySbGSgSbSaySo14NSItemProviderCGctF" => obuntu_sui_m_on_drop_perf: inert6,
    "_$s7SwiftUI4ViewPAAE6onDrop2of8delegateQrSay22UniformTypeIdentifiers6UTTypeVG_AA0E8Delegate_ptF" => obuntu_sui_m_on_drop_del: inert2,
    "_$s7SwiftUI4ViewPAAE7gesture_9includingQrqd___AA11GestureMaskVtAA0F0Rd__lF" => obuntu_sui_m_gesture: inert2,
    "_$s7SwiftUI4ViewPAAE7tabItemyQrqd__yXEAaBRd__lF" => obuntu_sui_m_tab_item: inert2,
    "_$s7SwiftUI4ViewPAAE8onSubmit2of_QrAA0E8TriggersV_yyctF" => obuntu_sui_m_on_submit: inert3,
    "_$s7SwiftUI4ViewPAAE23scrollContentBackgroundyQrAA10VisibilityOF" => obuntu_sui_m_scroll_bg: inert1,
}

fn view_opaque(result: usize, index: usize) -> Option<usize> {
    match index {
        0 => Some(result),
        1 => Some(crate::conformances::witness_table(crate::protocols::view_protocol(), result)),
        _ => None,
    }
}

/// The opaque result type of every runtime-boxed modifier above.
fn opaque_resolver(_desc: usize, args: &[usize], index: usize) -> Option<usize> {
    view_opaque(generic(MODIFIED, &[*args.first()?, meta(OB_MODIFIER)]), index)
}

fn resolve_modified_const(m: &str, args: &[usize], index: usize) -> Option<usize> {
    view_opaque(generic(MODIFIED, &[*args.first()?, meta(m)]), index)
}

fn resolve_modified_gen1(m: &str, args: &[usize], index: usize) -> Option<usize> {
    view_opaque(generic(MODIFIED, &[*args.first()?, generic(m, &[*args.get(1)?])]), index)
}

fn resolve_env_const(val_ty: usize, args: &[usize], index: usize) -> Option<usize> {
    view_opaque(generic(MODIFIED, &[*args.first()?, generic(ENV_WRITER, &[val_ty])]), index)
}

/// Modifiers whose result is a frozen SwiftUI type rather than `ModifiedContent<Self, _OBModifier>`:
/// symbol, number of generic key arguments, resolver.
fn special_opaque(sym: &str) -> Option<(usize, fn(usize, &[usize], usize) -> Option<usize>)> {
    macro_rules! cmod {
        ($m:expr) => {
            Some((2, |_d, a, i| resolve_modified_const($m, a, i)))
        };
    }
    macro_rules! gmod {
        ($n:expr, $m:expr) => {
            Some(($n, |_d, a, i| resolve_modified_gen1($m, a, i)))
        };
    }
    match sym {
        "_$s7SwiftUI4ViewPAAE8onAppear7performQryycSg_tF"
        | "_$s7SwiftUI4ViewPAAE11onDisappear7performQryycSg_tF" => cmod!(APPEARANCE_ACTION),
        "_$s7SwiftUI4ViewPAAE7onHover7performQrySbc_tF" => cmod!(HOVER_REGION),
        "_$s7SwiftUI4ViewPAAE5frame5width6height9alignmentQr12CoreGraphics7CGFloatVSg_AkA9AlignmentVtF" => cmod!(FRAME),
        "_$s7SwiftUI4ViewPAAE5frame8minWidth05idealF003maxF00E6Height0gI00hI09alignmentQr12CoreGraphics7CGFloatVSg_A5oA9AlignmentVtF" => cmod!(FLEX_FRAME),
        "_$s7SwiftUI4ViewPAAE7paddingyQrAA4EdgeO3SetV_12CoreGraphics7CGFloatVSgtF"
        | "_$s7SwiftUI4ViewPAAE7paddingyQr12CoreGraphics7CGFloatVF"
        | "_$s7SwiftUI4ViewPAAE7paddingyQrAA10EdgeInsetsVF" => cmod!(PADDING),
        "_$s7SwiftUI4ViewPAAE6offset1x1yQr12CoreGraphics7CGFloatV_AItF" => cmod!(OFFSET),
        "_$s7SwiftUI4ViewPAAE7opacityyQrSdF" => cmod!(OPACITY),
        "_$s7SwiftUI4ViewPAAE9fixedSizeQryF"
        | "_$s7SwiftUI4ViewPAAE9fixedSize10horizontal8verticalQrSb_SbtF" => cmod!(FIXED_SIZE),
        "_$s7SwiftUI4ViewPAAE6hiddenQryF" => cmod!(HIDDEN),
        "_$s7SwiftUI4ViewPAAE16compositingGroupQryF" => cmod!(COMPOSITING_GROUP),
        "_$s7SwiftUI4ViewPAAE16allowsHitTestingyQrSbF" => cmod!(HIT_TESTING),
        "_$s7SwiftUI4ViewPAAE15ignoresSafeArea_5edgesQrAA0eF7RegionsV_AA4EdgeO3SetVtF" => cmod!(SAFE_AREA_IGNORING),
        "_$s7SwiftUI4ViewPAAE11aspectRatio_11contentModeQr12CoreGraphics7CGFloatVSg_AA07ContentG0OtF" => cmod!(ASPECT_RATIO),
        "_$s7SwiftUI4ViewPAAE11scaleEffect_6anchorQr12CoreGraphics7CGFloatV_AA9UnitPointVtF" => cmod!(SCALE),
        "_$s7SwiftUI4ViewPAAE14rotationEffect_6anchorQrAA5AngleV_AA9UnitPointVtF" => cmod!(ROTATION),
        "_$s7SwiftUI4ViewPAAE4blur6radius6opaqueQr12CoreGraphics7CGFloatV_SbtF" => cmod!(BLUR),
        "_$s7SwiftUI4ViewPAAE8position1x1yQr12CoreGraphics7CGFloatV_AItF"
        | "_$s7SwiftUI4ViewPAAE8positionyQrSo7CGPointVF" => cmod!(POSITION),
        "_$s7SwiftUI4ViewPAAE6shadow5color6radius1x1yQrAA5ColorV_12CoreGraphics7CGFloatVA2KtF"
        | "_$s7SwiftUI4ViewPAAE6shadow5color6radius1x1yQrAA5ColorV_12CoreGraphics7CGFloatVA2MtF" => cmod!(SHADOW),
        "_$s7SwiftUI4ViewPAAE9blendModeyQrAA05BlendE0OF" => cmod!(BLEND_MODE),
        "_$s7SwiftUI4ViewPAAE11transactionyQryAA11TransactionVzcF" => cmod!(TRANSACTION_MODIFIER),
        "_$s7SwiftUI4ViewPAAE12cornerRadius_11antialiasedQr12CoreGraphics7CGFloatV_SbtF" => Some((2, |_d, a, i| {
            view_opaque(generic(MODIFIED, &[*a.first()?, generic(CLIP, &[meta(ROUNDED_RECTANGLE)])]), i)
        })),
        "_$s7SwiftUI4ViewPAAE7clipped11antialiasedQrSb_tF" => Some((2, |_d, a, i| {
            view_opaque(generic(MODIFIED, &[*a.first()?, generic(CLIP, &[meta(RECTANGLE)])]), i)
        })),
        "_$s7SwiftUI4ViewPAAE8disabledyQrSbF" => Some((2, |_d, a, i| {
            view_opaque(generic(MODIFIED, &[*a.first()?, generic(ENV_TRANSFORM, &[bool_t()])]), i)
        })),
        "_$s7SwiftUI4ViewPAAE15foregroundColoryQrAA0E0VSgF"
        | "_$s7SwiftUI4ViewPAAE4tintyQrAA5ColorVSgF" => Some((2, |_d, a, i| resolve_env_const(opt_meta(meta(COLOR)), a, i))),
        "_$s7SwiftUI4ViewPAAE4tintyQrqd__SgAA10ShapeStyleRd__lF" => {
            Some((4, |_d, a, i| resolve_env_const(opt_meta(meta("7SwiftUI13AnyShapeStyleV")), a, i)))
        }
        "_$s7SwiftUI4ViewPAAE4fontyQrAA4FontVSgF" => Some((2, |_d, a, i| resolve_env_const(opt_meta(meta(FONT)), a, i))),
        "_$s7SwiftUI4ViewPAAE9lineLimityQrSiSgF" => Some((2, |_d, a, i| resolve_env_const(opt_meta(int_t()), a, i))),
        "_$s7SwiftUI4ViewPAAE22multilineTextAlignmentyQrAA0eF0OF" => {
            Some((2, |_d, a, i| resolve_env_const(meta("7SwiftUI13TextAlignmentO"), a, i)))
        }
        "_$s7SwiftUI4ViewPAAE11controlSizeyQrAA07ControlE0OF" => {
            Some((2, |_d, a, i| resolve_env_const(meta("7SwiftUI11ControlSizeO"), a, i)))
        }
        "_$s7SwiftUI4ViewPAAE14truncationModeyQrAA4TextV010TruncationE0OF" => {
            Some((2, |_d, a, i| resolve_env_const(meta("7SwiftUI4TextV14TruncationModeO"), a, i)))
        }
        "_$s7SwiftUI4ViewPAAE13menuIndicatoryQrAA10VisibilityOF" => {
            Some((2, |_d, a, i| resolve_env_const(meta("7SwiftUI10VisibilityO"), a, i)))
        }
        "_$s7SwiftUI4ViewPAAE14layoutPriorityyQrSdF" => Some((2, |_d, a, i| {
            view_opaque(generic(MODIFIED, &[*a.first()?, generic(TRAIT_WRITER, &[meta(LAYOUT_PRIORITY_KEY)])]), i)
        })),
        "_$s7SwiftUI4ViewPAAE6zIndexyQrSdF" => Some((2, |_d, a, i| {
            view_opaque(generic(MODIFIED, &[*a.first()?, generic(TRAIT_WRITER, &[meta(Z_INDEX_KEY)])]), i)
        })),
        "_$s7SwiftUI4ViewPAAE2idyQrqd__SHRd__lF" => Some((4, |_d, a, i| {
            view_opaque(generic(ID_VIEW, &[*a.first()?, *a.get(1)?]), i)
        })),
        "_$s7SwiftUI4ViewPAAE11environmentyQrs15WritableKeyPathCyAA17EnvironmentValuesVqd__G_qd__tlF" => {
            gmod!(3, ENV_WRITER)
        }
        "_$s7SwiftUI4ViewPAAE20transformEnvironment_0D0Qrs15WritableKeyPathCyAA0E6ValuesVqd__G_yqd__zctlF" => {
            gmod!(3, ENV_TRANSFORM)
        }
        "_$s7SwiftUI4ViewPAAE15foregroundStyleyQrqd__AA05ShapeE0Rd__lF" => gmod!(4, FOREGROUND_STYLE),
        "_$s7SwiftUI4ViewPAAE10background_20ignoresSafeAreaEdgesQrqd___AA4EdgeO3SetVtAA10ShapeStyleRd__lF" => {
            gmod!(4, BACKGROUND_STYLE)
        }
        "_$s7SwiftUI4ViewPAAE10background_9alignmentQrqd___AA9AlignmentVtAaBRd__lF"
        | "_$s7SwiftUI4ViewPAAE10background9alignment7contentQrAA9AlignmentV_qd__yXEtAaBRd__lF" => gmod!(4, BACKGROUND),
        "_$s7SwiftUI4ViewPAAE7overlay_9alignmentQrqd___AA9AlignmentVtAaBRd__lF"
        | "_$s7SwiftUI4ViewPAAE7overlay9alignment7contentQrAA9AlignmentV_qd__yXEtAaBRd__lF" => gmod!(4, OVERLAY),
        "_$s7SwiftUI4ViewPAAE4maskyQrqd__AaBRd__lF" => gmod!(4, MASK),
        "_$s7SwiftUI4ViewPAAE4mask9alignment_QrAA9AlignmentV_qd__yXEtAaBRd__lF" => gmod!(4, MASK_ALIGNMENT),
        "_$s7SwiftUI4ViewPAAE9animation_5valueQrAA9AnimationVSg_qd__tSQRd__lF" => gmod!(4, ANIMATION_MODIFIER),
        "_$s7SwiftUI4ViewPAAE8onChange2of7performQrqd___yqd__ctSQRd__lF" => gmod!(4, VALUE_ACTION),
        "_$s7SwiftUI18TableColumnContentPAAE9alignmentyQrAA0cD9AlignmentVF" => Some((2, |_d, a, i| match i {
            0 => a.first().copied(),
            1 => a.get(1).copied(),
            _ => None,
        })),
        "_$s7SwiftUI15TableRowContentPAAE9draggableyQrqd__yXA16CoreTransferable0H0Rd__lF" => Some((4, |_d, a, i| match i {
            0 => a.first().copied(),
            1 => a.get(2).copied(),
            _ => None,
        })),
        _ => None,
    }
}

pub fn define_types() {
    crate::types::define(ACCESSIBILITY, "AccessibilityAttachmentModifier", crate::types::Layout::Object);
    let _ = Paint::Foreground;
}

/// Count generic type parameters carried by a SwiftUI opaque return type descriptor (`...QOMQ`).
pub(crate) fn count_opaque_params(sym: &str) -> u16 {
    let mut params: u16 = 0;
    if sym.contains("PAAE")
        || sym.contains("PA2A")
        || sym.contains("P0")
        || sym.contains("VAA")
        || sym.contains("OAA")
    {
        params += 1;
    }
    if sym.contains("R_") {
        params += 1;
    }
    for idx in 0..8usize {
        if sym.contains(&format!("R{idx}_")) {
            params += 1;
        }
    }
    if sym.contains("qd__") {
        params += 1;
    }
    for idx in 0..8usize {
        if sym.contains(&format!("qd_{idx}_")) {
            params += 1;
        }
    }
    params.max(if sym.contains("PAAE") || sym.contains("Qr") { 1 } else { 0 })
}

fn identity_opaque_resolver(_desc: usize, args: &[usize], index: usize) -> Option<usize> {
    let self_meta = *args.first()?;
    match index {
        0 => Some(self_meta),
        1 => Some(crate::conformances::witness_table(crate::protocols::view_protocol(), self_meta)),
        _ => None,
    }
}

/// Dynamically synthesize a valid Darwin `TargetOpaqueTypeDescriptor` for any newer macOS
/// SwiftUI `...QOMQ` opaque return type descriptor referenced by guest `__swift5_typeref`.
pub(crate) fn resolve_dynamic_qomq(sym: &str) -> Option<usize> {
    if !sym.starts_with("_$s7SwiftUI") || !sym.ends_with("QOMQ") {
        return None;
    }
    static CACHE: std::sync::OnceLock<std::sync::Mutex<HashMap<String, usize>>> =
        std::sync::OnceLock::new();
    let mut cache = CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new())).lock().unwrap();
    if let Some(&addr) = cache.get(sym) {
        return Some(addr);
    }
    let params = count_opaque_params(sym);
    let desc = if params > 0 {
        obuntu_abi_swift::gtype::opaque_descriptor(params, b"x\0") as usize
    } else {
        let empty_desc = crate::types::desc(crate::core_types::EMPTY_VIEW) as u64;
        let _ = empty_desc;
        obuntu_abi_swift::gtype::opaque_descriptor(0, b"7SwiftUI9EmptyViewV\0") as usize
    };
    obuntu_abi_swift::metadata::register_host_opaque_type(
        desc,
        (params as usize).max(1) * 2,
        identity_opaque_resolver,
    );
    cache.insert(sym.to_owned(), desc);
    Some(desc)
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let mut fns = HashMap::new();
    register_swift_fns(&mut fns);
    let mod_desc = crate::types::desc(MODIFIED) as u64;
    let ob_mod_desc = crate::types::desc(OB_MODIFIER) as u64;
    let blend_desc = crate::types::desc(crate::core_types::BLEND_MODE) as u64;
    let env_writer_desc = crate::types::desc(crate::core_types::ENV_WRITER) as u64;
    let env_transform_desc = crate::types::desc(crate::core_types::ENV_TRANSFORM) as u64;
    for (sym, addr) in fns {
        syms.insert(sym, addr);
        if sym.contains("Qr") {
            let params = count_opaque_params(sym);
            let (key_args, resolver) = special_opaque(sym).unwrap_or(((params as usize) * 2, opaque_resolver));
            let desc = match sym {
                "_$s7SwiftUI4ViewPAAE9blendModeyQrAA05BlendE0OF"
                    if mod_desc >= 0x1000 && blend_desc >= 0x1000 =>
                {
                    obuntu_abi_swift::gtype::opaque_descriptor_modified_self(params, mod_desc, blend_desc) as usize
                }
                "_$s7SwiftUI4ViewPAAE11environmentyQrs15WritableKeyPathCyAA17EnvironmentValuesVqd__G_qd__tlF"
                    if mod_desc >= 0x1000 && env_writer_desc >= 0x1000 =>
                {
                    obuntu_abi_swift::gtype::opaque_descriptor_modified_generic_arg(params, mod_desc, env_writer_desc)
                        as usize
                }
                "_$s7SwiftUI4ViewPAAE20transformEnvironment_0D0Qrs15WritableKeyPathCyAA0E6ValuesVqd__G_yqd__zctlF"
                    if mod_desc >= 0x1000 && env_transform_desc >= 0x1000 =>
                {
                    obuntu_abi_swift::gtype::opaque_descriptor_modified_generic_arg(
                        params,
                        mod_desc,
                        env_transform_desc,
                    ) as usize
                }
                "_$s7SwiftUI18TableColumnContentPAAE9alignmentyQrAA0cD9AlignmentVF"
                | "_$s7SwiftUI15TableRowContentPAAE9draggableyQrqd__yXA16CoreTransferable0H0Rd__lF" => {
                    obuntu_abi_swift::gtype::opaque_descriptor(params, b"x\0") as usize
                }
                _ if mod_desc >= 0x1000 && ob_mod_desc >= 0x1000 && params >= 1 => {
                    obuntu_abi_swift::gtype::opaque_descriptor_modified_self(params, mod_desc, ob_mod_desc) as usize
                }
                _ => obuntu_abi_swift::gtype::opaque_descriptor(params, b"x\0") as usize,
            };
            obuntu_abi_swift::metadata::register_host_opaque_type(desc, key_args, resolver);
            syms.insert(Box::leak(format!("{sym}QOMQ").into_boxed_str()), desc);
        }
    }
}
