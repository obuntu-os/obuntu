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
use crate::core_types::{field_offsets, MODIFIED, OB_MODIFIER};
use crate::eval::{read_alignment, ModSpec, Takes};
use crate::model::{ButtonStyle, Insets, Modifier, Paint};
use crate::swift::{Closure, Value};
use crate::types::{generic, meta};
use obuntu_abi_swift::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::ffi::c_void;
use std::rc::Rc;

/// Writes `ModifiedContent<Self, modifier_type>` into the result: a copy of `self` and a
/// runtime object holding `spec`.
fn finish_with(f: &mut SwiftFrame, self_meta: usize, modifier_type: usize, spec: ModSpec) {
    let result = generic(MODIFIED, &[self_meta, modifier_type]);
    let offs = field_offsets(result);
    obuntu_abi_swift::metadata::value_copy(self_meta as *const c_void, f.indirect as *mut u8, f.self_ as *const u8);
    unsafe { *((f.indirect as usize + offs[1]) as *mut usize) = new_box(spec) };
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

fn closure(f: &SwiftFrame, i: usize) -> Option<Rc<Closure>> {
    let func = f.arg(i) as usize;
    (func != 0).then(|| Rc::new(Closure::new(func, f.arg(i + 1) as usize)))
}

/// A view value made by calling a `() -> V` builder closure.
fn build(f: &SwiftFrame, i: usize, view_type: usize) -> Value {
    let c = Closure::new(f.arg(i) as usize, f.arg(i + 1) as usize);
    Value::init_with(view_type, |buf| {
        c.call(buf, &[], &[]);
    })
}

extern "C" fn on_appear(f: &mut SwiftFrame) {
    match closure(f, 0) {
        Some(c) => plain(f, 2, Modifier::OnAppear(c)),
        None => finish(f, 2, ModSpec::Inert),
    }
}

extern "C" fn on_disappear(f: &mut SwiftFrame) {
    match closure(f, 0) {
        Some(c) => plain(f, 2, Modifier::OnDisappear(c)),
        None => finish(f, 2, ModSpec::Inert),
    }
}

extern "C" fn frame_fixed(f: &mut SwiftFrame) {
    let w = opt_f64(f.arg(0), f.arg(1));
    let h = opt_f64(f.arg(2), f.arg(3));
    let a = [f.arg(4), f.arg(5)];
    plain(f, 6, Modifier::Frame(w, h, read_alignment(a.as_ptr() as usize)));
}

extern "C" fn frame_flexible(f: &mut SwiftFrame) {
    let v = [0, 2, 4, 6, 8, 10].map(|i| opt_f64(f.arg(i), f.arg(i + 1)));
    let a = [f.arg(12), f.arg(13)];
    plain(f, 14, Modifier::FlexFrame(v, read_alignment(a.as_ptr() as usize)));
}

fn edge_insets(edges: u8, v: f64) -> Insets {
    let pick = |bit: u8| if edges & bit != 0 { v } else { 0.0 };
    Insets { top: pick(1), leading: pick(2), bottom: pick(4), trailing: pick(8) }
}

/// `padding(_ edges: Edge.Set, _ length: CGFloat?)`.
extern "C" fn padding_edges(f: &mut SwiftFrame) {
    let len = opt_f64(f.arg(1), f.arg(2)).unwrap_or(crate::layout::DEFAULT_PADDING);
    plain(f, 3, Modifier::Padding(edge_insets(f.arg(0) as u8, len)));
}

/// `padding(_ length: CGFloat)`.
extern "C" fn padding_length(f: &mut SwiftFrame) {
    let len = f.f64_arg(0);
    plain(f, 0, Modifier::Padding(edge_insets(0x0f, len)));
}

/// `padding(_ insets: EdgeInsets)`.
extern "C" fn padding_insets(f: &mut SwiftFrame) {
    let i = Insets { top: f.f64_arg(0), leading: f.f64_arg(1), bottom: f.f64_arg(2), trailing: f.f64_arg(3) };
    plain(f, 0, Modifier::Padding(i));
}

extern "C" fn offset_xy(f: &mut SwiftFrame) {
    let (x, y) = (f.f64_arg(0), f.f64_arg(1));
    plain(f, 0, Modifier::Offset(x, y));
}

extern "C" fn opacity(f: &mut SwiftFrame) {
    let o = f.f64_arg(0);
    plain(f, 0, Modifier::Opacity(o));
}

extern "C" fn foreground_color(f: &mut SwiftFrame) {
    match f.arg(0) {
        0 => finish(f, 1, ModSpec::Inert),
        c => plain(f, 1, Modifier::Foreground(crate::values::read_color(c))),
    }
}

/// `foregroundStyle<S: ShapeStyle>(_:)`: style by address; `Self`, `S` after it.
extern "C" fn foreground_style(f: &mut SwiftFrame) {
    let paint = crate::styles::read_shape_style(f.arg(0) as usize, f.arg(2) as usize);
    plain(f, 1, Modifier::Foreground(paint));
}

extern "C" fn tint_color(f: &mut SwiftFrame) {
    match f.arg(0) {
        0 => finish(f, 1, ModSpec::Inert),
        c => plain(f, 1, Modifier::Tint(crate::values::read_color(c))),
    }
}

/// `tint<S: ShapeStyle>(_: S?)`.
extern "C" fn tint_style(f: &mut SwiftFrame) {
    let paint = crate::styles::read_shape_style(f.arg(0) as usize, f.arg(2) as usize);
    plain(f, 1, Modifier::Tint(paint));
}

extern "C" fn font(f: &mut SwiftFrame) {
    match crate::values::read_font(f.arg(0)) {
        Some(font) => plain(f, 1, Modifier::Font(font)),
        None => finish(f, 1, ModSpec::Inert),
    }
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
    plain(f, 1, Modifier::Disabled(d));
}

extern "C" fn fixed_size(f: &mut SwiftFrame) {
    plain(f, 0, Modifier::FixedSize(true, true));
}

extern "C" fn fixed_size_axes(f: &mut SwiftFrame) {
    let (h, v) = (f.arg(0) & 1 != 0, f.arg(1) & 1 != 0);
    plain(f, 2, Modifier::FixedSize(h, v));
}

/// `cornerRadius(_ radius: CGFloat, antialiased: Bool)`.
extern "C" fn corner_radius(f: &mut SwiftFrame) {
    let r = f.f64_arg(0);
    plain(f, 1, Modifier::CornerRadius(r));
}

/// `background<V: View>(_ background: V, alignment: Alignment)`.
extern "C" fn background_view(f: &mut SwiftFrame) {
    let v = Value::copy_from(f.arg(4) as usize, f.arg(0) as usize);
    let a = read_alignment([f.arg(1), f.arg(2)].as_ptr() as usize);
    finish(f, 3, ModSpec::Background(v, a));
}

/// `background<V: View>(alignment:content:)`.
extern "C" fn background_content(f: &mut SwiftFrame) {
    let a = read_alignment([f.arg(0), f.arg(1)].as_ptr() as usize);
    let v = build(f, 2, f.arg(5) as usize);
    finish(f, 4, ModSpec::Background(v, a));
}

/// `overlay<V: View>(_ overlay: V, alignment: Alignment)`.
extern "C" fn overlay_view(f: &mut SwiftFrame) {
    let v = Value::copy_from(f.arg(4) as usize, f.arg(0) as usize);
    let a = read_alignment([f.arg(1), f.arg(2)].as_ptr() as usize);
    finish(f, 3, ModSpec::Overlay(v, a));
}

/// `overlay<V: View>(alignment:content:)`.
extern "C" fn overlay_content(f: &mut SwiftFrame) {
    let a = read_alignment([f.arg(0), f.arg(1)].as_ptr() as usize);
    let v = build(f, 2, f.arg(5) as usize);
    finish(f, 4, ModSpec::Overlay(v, a));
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
/// key path, value (by address), `Self`, `V`.
extern "C" fn environment_value(f: &mut SwiftFrame) {
    let (kp, value, self_meta, value_type) = (f.arg(0) as usize, f.arg(1) as usize, f.arg(2) as usize, f.arg(3) as usize);
    let modifier = generic(crate::core_types::ENV_WRITER, &[value_type]);
    let m = modified_with(f, self_meta, modifier);
    let mo = field_offsets(modifier);
    crate::swift::retain_object(kp);
    unsafe { *((m + mo[0]) as *mut usize) = kp };
    obuntu_abi_swift::metadata::value_copy(value_type as *const c_void, (m + mo[1]) as *mut u8, value as *const u8);
}

/// `transformEnvironment<V>(_ keyPath:, transform: (inout V) -> Void)`: key path,
/// closure, `Self`, `V`.
extern "C" fn transform_environment(f: &mut SwiftFrame) {
    let (kp, func, ctx, self_meta, value_type) = (f.arg(0) as usize, f.arg(1), f.arg(2) as usize, f.arg(3) as usize, f.arg(4) as usize);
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

/// `focused(_ condition: FocusState<Bool>.Binding)`: the binding exploded `(value,
/// location, resetValue)`, `Self`.
extern "C" fn focused_bool(f: &mut SwiftFrame) {
    let bool_t = crate::types::bool_t();
    let binding_meta = generic("7SwiftUI10FocusStateV7BindingV", &[bool_t]);
    let state_meta = generic(crate::state::FOCUS_STATE, &[bool_t]);
    let offs = field_offsets(state_meta);
    let (value, loc, reset) = (f.arg(0), f.arg(1) as usize, f.arg(2));
    crate::swift::retain_object(loc);
    let binding = Value::init_with(binding_meta, |p| unsafe {
        *((p + offs[0]) as *mut u8) = value as u8 & 1;
        *((p + offs[1]) as *mut usize) = loc;
        *((p + offs[2]) as *mut u8) = reset as u8 & 1;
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
    on_change_of(f, false, Takes::New);
}

/// `layoutPriority(_ value: Double)`: value in the first FP register, `Self`.
extern "C" fn layout_priority(f: &mut SwiftFrame) {
    let p = f.f64_arg(0);
    plain(f, 0, Modifier::LayoutPriority(p));
}

/// `onHover(perform:)`: closure (owned), `Self`.
extern "C" fn on_hover(f: &mut SwiftFrame) {
    match closure(f, 0) {
        Some(c) => plain(f, 2, Modifier::OnHover(c)),
        None => finish(f, 2, ModSpec::Inert),
    }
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
    let m = modified_with(f, self_meta, meta(crate::core_types::BLEND_MODE));
    unsafe { *(m as *mut u8) = mode };
}

/// `mask<M: View>(_ mask: M)`.
extern "C" fn mask_view(f: &mut SwiftFrame) {
    let v = Value::copy_from(f.arg(2) as usize, f.arg(0) as usize);
    finish(f, 1, ModSpec::Mask(v, crate::model::Alignment::CENTER));
}

/// `mask<M: View>(alignment:_:)`: the mask comes from a builder closure.
extern "C" fn mask_content(f: &mut SwiftFrame) {
    let a = read_alignment([f.arg(0), f.arg(1)].as_ptr() as usize);
    let v = build(f, 2, f.arg(5) as usize);
    finish(f, 4, ModSpec::Mask(v, a));
}

/// `background<S: ShapeStyle>(_ style: S, ignoresSafeAreaEdges: Edge.Set)`: a fill.
extern "C" fn background_style(f: &mut SwiftFrame) {
    let paint = crate::styles::read_shape_style(f.arg(0) as usize, f.arg(3) as usize);
    let fill = Value::init_with(meta(crate::core_types::OB_VIEW), |buf| unsafe {
        *(buf as *mut usize) = new_box(crate::eval::ViewSpec::Node(crate::model::Node::Paint(paint)));
    });
    finish(f, 2, ModSpec::Background(fill, crate::model::Alignment::CENTER));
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
    label_style => Kind::Label;
    progress_style => Kind::Progress;
    labeled_style => Kind::Labeled;
}

/// `lineLimit(_: Int?)`.
extern "C" fn line_limit(f: &mut SwiftFrame) {
    let l = (f.arg(1) & 1 == 0).then_some(f.arg(0) as usize);
    plain(f, 2, Modifier::LineLimit(l));
}

/// `multilineTextAlignment(_: TextAlignment)` (by address: leading, center, trailing).
extern "C" fn multiline_alignment(f: &mut SwiftFrame) {
    let tag = if f.arg(0) >= 0x1000 { unsafe { *(f.arg(0) as *const u8) } } else { 0 };
    plain(f, 1, Modifier::TextAlignment(tag as f64 / 2.0));
}

/// `shadow(color:radius:x:y:)`.
extern "C" fn shadow(f: &mut SwiftFrame) {
    let c = crate::values::read_color(f.arg(0));
    let (r, x, y) = (f.f64_arg(0), f.f64_arg(1), f.f64_arg(2));
    plain(f, 1, Modifier::Shadow(c, r, x, y));
}

extern "C" fn hidden(f: &mut SwiftFrame) {
    plain(f, 0, Modifier::Hidden);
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
extern "C" fn accessibility_bool(f: &mut SwiftFrame) {
    accessibility(f, 1);
}
extern "C" fn accessibility_generic(f: &mut SwiftFrame) {
    accessibility(f, 1);
}

/// Modifiers whose effect is metadata for systems that have no counterpart in this
/// renderer (styles that fall back to the native look, identity, focus scopes); `n` is
/// their argument word count.
macro_rules! inert {
    ($($name:ident: $n:expr),* $(,)?) => {
        $( extern "C" fn $name(f: &mut SwiftFrame) { finish(f, $n, ModSpec::Inert); } )*
    };
}

inert! {
    inert0: 0,
    inert1: 1,
    inert2: 2,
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
    "_$s7SwiftUI4ViewPAAE6hiddenQryF" => obuntu_sui_m_hidden: hidden,
    "_$s7SwiftUI4ViewPAAE8modifieryAA15ModifiedContentVyxqd__Gqd__lF" => obuntu_sui_m_modifier: modifier,
    "_$s7SwiftUI4ViewPAAE23accessibilityIdentifieryAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGSSF" => obuntu_sui_m_ax_id: accessibility_string,
    "_$s7SwiftUI4ViewPAAE19accessibilityHiddenyAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGSbF" => obuntu_sui_m_ax_hidden: accessibility_bool,
    "_$s7SwiftUI4ViewPAAE18accessibilityLabelyAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGqd__SyRd__lF" => obuntu_sui_m_ax_label: accessibility_generic,
    "_$s7SwiftUI4ViewPAAE12labelsHiddenQryF" => obuntu_sui_m_labels_hidden: inert0,
    "_$s7SwiftUI4ViewPAAE19labeledContentStyleyQrqd__AA07LabeledeF0Rd__lF" => obuntu_sui_m_labeled_style: labeled_style,
    "_$s7SwiftUI4ViewPAAE14textFieldStyleyQrqd__AA04TexteF0Rd__lF" => obuntu_sui_m_tf_style: text_field_style,
    "_$s7SwiftUI4ViewPAAE11pickerStyleyQrqd__AA06PickerE0Rd__lF" => obuntu_sui_m_picker_style: inert1,
    "_$s7SwiftUI4ViewPAAE9listStyleyQrqd__AA04ListE0Rd__lF" => obuntu_sui_m_list_style: inert1,
    "_$s7SwiftUI4ViewPAAE9formStyleyQrqd__AA04FormE0Rd__lF" => obuntu_sui_m_form_style: inert1,
    "_$s7SwiftUI4ViewPAAE10labelStyleyQrqd__AA05LabelE0Rd__lF" => obuntu_sui_m_label_style: label_style,
    "_$s7SwiftUI4ViewPAAE11toggleStyleyQrqd__AA06ToggleE0Rd__lF" => obuntu_sui_m_toggle_style: toggle_style,
    "_$s7SwiftUI4ViewPAAE08progressC5StyleyQrqd__AA08ProgresscE0Rd__lF" => obuntu_sui_m_progress_style: progress_style,
    "_$s7SwiftUI4ViewPAAE11controlSizeyQrAA07ControlE0OF" => obuntu_sui_m_control_size: inert1,
    "_$s7SwiftUI4ViewPAAE2idyQrqd__SHRd__lF" => obuntu_sui_m_id: inert1,
    "_$s7SwiftUI4ViewPAAE13textSelectionyQrqd__AA17TextSelectabilityRd__lF" => obuntu_sui_m_text_selection: inert1,
    "_$s7SwiftUI4ViewPAAE21disableAutocorrectionyQrSbSgF" => obuntu_sui_m_autocorrect: inert1,
    "_$s7SwiftUI4ViewPAAE15ignoresSafeArea_5edgesQrAA0eF7RegionsV_AA4EdgeO3SetVtF" => obuntu_sui_m_safe_area: inert2,
    "_$s7SwiftUI4ViewPAAE10monospacedyQrSbF" => obuntu_sui_m_monospaced: inert1,
    "_$s7SwiftUI4ViewPAAE15monospacedDigitQryF" => obuntu_sui_m_monospaced_digit: inert0,
    "_$s7SwiftUI4ViewPAAE16compositingGroupQryF" => obuntu_sui_m_compositing: inert0,
    "_$s7SwiftUI4ViewPAAE14layoutPriorityyQrSdF" => obuntu_sui_m_layout_priority: layout_priority,
}

/// The opaque result type of every modifier above.
fn opaque_resolver(_desc: usize, args: &[usize], index: usize) -> Option<usize> {
    let self_meta = *args.first()?;
    let result = generic(MODIFIED, &[self_meta, meta(OB_MODIFIER)]);
    match index {
        0 => Some(result),
        1 => Some(crate::conformances::witness_table(crate::protocols::view_protocol(), result)),
        _ => None,
    }
}

/// Opaque result of the environment modifiers: `ModifiedContent<Self, M<V>>`. Key
/// arguments: `Self`, `V`, then `Self: View`.
fn env_resolver(modifier: &'static str) -> fn(usize, &[usize], usize) -> Option<usize> {
    fn resolve(modifier: &str, args: &[usize], index: usize) -> Option<usize> {
        let result = generic(MODIFIED, &[*args.first()?, generic(modifier, &[*args.get(1)?])]);
        match index {
            0 => Some(result),
            1 => Some(crate::conformances::witness_table(crate::protocols::view_protocol(), result)),
            _ => None,
        }
    }
    fn writer(_d: usize, a: &[usize], i: usize) -> Option<usize> {
        resolve(crate::core_types::ENV_WRITER, a, i)
    }
    fn transform(_d: usize, a: &[usize], i: usize) -> Option<usize> {
        resolve(crate::core_types::ENV_TRANSFORM, a, i)
    }
    if modifier == crate::core_types::ENV_WRITER {
        writer
    } else {
        transform
    }
}

/// Modifiers whose result is not `ModifiedContent<Self, _OBModifier>`: symbol, number of
/// generic key arguments, resolver.
fn special_opaque(sym: &str) -> Option<(usize, fn(usize, &[usize], usize) -> Option<usize>)> {
    match sym {
        "_$s7SwiftUI4ViewPAAE11environmentyQrs15WritableKeyPathCyAA17EnvironmentValuesVqd__G_qd__tlF" => {
            Some((3, env_resolver(crate::core_types::ENV_WRITER)))
        }
        "_$s7SwiftUI4ViewPAAE20transformEnvironment_0D0Qrs15WritableKeyPathCyAA0E6ValuesVqd__G_yqd__zctlF" => {
            Some((3, env_resolver(crate::core_types::ENV_TRANSFORM)))
        }
        "_$s7SwiftUI4ViewPAAE9blendModeyQrAA05BlendE0OF" => Some((2, |_d, a, i| {
            let result = generic(MODIFIED, &[*a.first()?, meta(crate::core_types::BLEND_MODE)]);
            match i {
                0 => Some(result),
                1 => Some(crate::conformances::witness_table(crate::protocols::view_protocol(), result)),
                _ => None,
            }
        })),
        _ => None,
    }
}

pub fn define_types() {
    crate::types::define(ACCESSIBILITY, "AccessibilityAttachmentModifier", crate::types::Layout::Object);
    let _ = Paint::Foreground;
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let mut fns = HashMap::new();
    register_swift_fns(&mut fns);
    for (sym, addr) in fns {
        syms.insert(sym, addr);
        if sym.contains("Qr") {
            // Generic key arguments: `Self` plus one per generic parameter of the method,
            // and a witness table for each.
            let params = 1 + sym.matches("qd__").count().min(1) + sym.matches("qd_0_").count().min(1);
            let (key_args, resolver) = special_opaque(sym).unwrap_or((params * 2, opaque_resolver));
            let desc = Box::leak(Box::new([4u32 | (2 << 16), 0, 0, 0])).as_ptr() as usize;
            obuntu_abi_swift::metadata::register_host_opaque_type(desc, key_args, resolver);
            syms.insert(Box::leak(format!("{sym}QOMQ").into_boxed_str()), desc);
        }
    }
}
