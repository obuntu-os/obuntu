//! SwiftUI's small value types: option sets, geometry constants, gradients, style values,
//! keyboard shortcuts, animations and transactions.

use crate::boxes::{get, new_box};
use crate::model::{Paint, Semantic};
use crate::swift::{make_string, Closure};
use crate::types::{define, Layout};
use obuntu_abi_swift::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::ffi::c_void;

/// Zero-sized style values apps construct and pass to style modifiers.
const STYLE_TYPES: &[(&str, &str)] = &[
    ("7SwiftUI16PlainButtonStyleV", "PlainButtonStyle"),
    ("7SwiftUI19BorderedButtonStyleV", "BorderedButtonStyle"),
    ("7SwiftUI28BorderedProminentButtonStyleV", "BorderedProminentButtonStyle"),
    ("7SwiftUI21BorderlessButtonStyleV", "BorderlessButtonStyle"),
    ("7SwiftUI15LinkButtonStyleV", "LinkButtonStyle"),
    ("7SwiftUI19PlainTextFieldStyleV", "PlainTextFieldStyle"),
    ("7SwiftUI27RoundedBorderTextFieldStyleV", "RoundedBorderTextFieldStyle"),
    ("7SwiftUI25CircularProgressViewStyleV", "CircularProgressViewStyle"),
    ("7SwiftUI23LinearProgressViewStyleV", "LinearProgressViewStyle"),
    ("7SwiftUI15MenuPickerStyleV", "MenuPickerStyle"),
    ("7SwiftUI20SegmentedPickerStyleV", "SegmentedPickerStyle"),
    ("7SwiftUI17InlinePickerStyleV", "InlinePickerStyle"),
    ("7SwiftUI16SidebarListStyleV", "SidebarListStyle"),
    ("7SwiftUI14PlainListStyleV", "PlainListStyle"),
    ("7SwiftUI14InsetListStyleV", "InsetListStyle"),
    ("7SwiftUI16GroupedFormStyleV", "GroupedFormStyle"),
    ("7SwiftUI24EnabledTextSelectabilityV", "EnabledTextSelectability"),
    ("7SwiftUI25DisabledTextSelectabilityV", "DisabledTextSelectability"),
    ("7SwiftUI17SwitchToggleStyleV", "SwitchToggleStyle"),
    ("7SwiftUI17ButtonToggleStyleV", "ButtonToggleStyle"),
    ("7SwiftUI20LocalCoordinateSpaceV", "LocalCoordinateSpace"),
    ("7SwiftUI21GlobalCoordinateSpaceV", "GlobalCoordinateSpace"),
];

pub const MATERIAL: &str = "7SwiftUI8MaterialV";
pub const KEYBOARD_SHORTCUT: &str = "7SwiftUI16KeyboardShortcutV";

pub fn define_types() {
    for &(m, n) in STYLE_TYPES {
        define(m, n, Layout::Pod(0, 1, 0));
    }
    define(MATERIAL, "Material", Layout::Object);
    define("7SwiftUI15CoordinateSpaceO", "CoordinateSpace", Layout::Object);
    define("7SwiftUI8GridItemV4SizeO", "Size", Layout::Object);
    define("7SwiftUI8GridItemV", "GridItem", Layout::Object);
    define("7SwiftUI18ColorRenderingModeO", "ColorRenderingMode", Layout::Cases(3));
    define("7SwiftUI9BlendModeO", "BlendMode", Layout::Cases(21));
    define("7SwiftUI8KeyPressV6ResultO", "Result", Layout::Cases(2));
    define("7SwiftUI13DropOperationO", "DropOperation", Layout::Cases(4));
    define("7SwiftUI15AsyncImagePhaseO", "AsyncImagePhase", Layout::Object);
    define("7SwiftUI23PopoverAttachmentAnchorO", "PopoverAttachmentAnchor", Layout::Object);
    define("7SwiftUI19SymbolRenderingModeV", "SymbolRenderingMode", Layout::Pod(1, 1, 0));
    define("7SwiftUI4TextV9LineStyleV7PatternV", "Pattern", Layout::Pod(1, 1, 0));
    define("7SwiftUI21PinnedScrollableViewsV", "PinnedScrollableViews", Layout::Pod(4, 4, 0));
    define("7SwiftUI12ListItemTintV", "ListItemTint", Layout::Object);
}

fn ret_bytes(f: &mut SwiftFrame, v: u64) {
    f.ret1(v);
}

macro_rules! consts {
    ($($name:ident => $v:expr),* $(,)?) => {
        $( extern "C" fn $name(f: &mut SwiftFrame) { ret_bytes(f, $v as u64); } )*
    };
}

consts! {
    safe_area_all => 3,
    safe_area_container => 1,
    safe_area_keyboard => 2,
    edge_top => 1,
    edge_leading => 2,
    edge_bottom => 4,
    edge_trailing => 8,
    edge_all => 15,
    edge_horizontal => 10,
    edge_vertical => 5,
    axis_horizontal => 1,
    axis_vertical => 2,
    gesture_mask_all => 3,
    modifiers_shift => 2,
    modifiers_control => 4,
    modifiers_option => 8,
    modifiers_command => 16,
    hier_primary => 0,
    hier_secondary => 1,
    hier_tertiary => 2,
    hier_quaternary => 3,
    hier_quinary => 4,
    symbol_hierarchical => 1,
    pattern_solid => 0,
}

/// `Edge.Set(rawValue:)`, `EventModifiers(rawValue:)`, `KeyEquivalent(_: Character)`: the
/// value is its raw representation.
extern "C" fn identity1(f: &mut SwiftFrame) {
    f.ret1(f.arg(0));
}

extern "C" fn identity2(f: &mut SwiftFrame) {
    f.ret2(f.arg(0), f.arg(1));
}

/// `Edge.Set(_ edge: Edge)`.
extern "C" fn edge_set_from_edge(f: &mut SwiftFrame) {
    f.ret1(1u64 << (f.arg(0) & 3));
}

/// `ColorScheme == ColorScheme` (both by address).
extern "C" fn enum_ptr_eq(f: &mut SwiftFrame) {
    let (a, b) = unsafe { (*(f.arg(0) as *const u8), *(f.arg(1) as *const u8)) };
    f.ret1((a == b) as u64);
}

fn ret_character(f: &mut SwiftFrame, s: &str) {
    let w = make_string(s);
    f.ret2(w[0], w[1]);
}

extern "C" fn key_return(f: &mut SwiftFrame) {
    ret_character(f, "\r");
}
extern "C" fn key_escape(f: &mut SwiftFrame) {
    ret_character(f, "\u{1b}");
}
extern "C" fn key_left(f: &mut SwiftFrame) {
    ret_character(f, "\u{f702}");
}
extern "C" fn key_right(f: &mut SwiftFrame) {
    ret_character(f, "\u{f703}");
}
extern "C" fn key_up(f: &mut SwiftFrame) {
    ret_character(f, "\u{f700}");
}
extern "C" fn key_down(f: &mut SwiftFrame) {
    ret_character(f, "\u{f701}");
}
extern "C" fn key_delete(f: &mut SwiftFrame) {
    ret_character(f, "\u{8}");
}
extern "C" fn key_space(f: &mut SwiftFrame) {
    ret_character(f, " ");
}
extern "C" fn key_tab(f: &mut SwiftFrame) {
    ret_character(f, "\t");
}

/// A keyboard shortcut: its key and modifier flags.
pub struct Shortcut {
    pub key: String,
    pub modifiers: u64,
}

fn write_shortcut(f: &mut SwiftFrame, key: &str, modifiers: u64) {
    let obj = new_box(Shortcut { key: key.to_owned(), modifiers });
    unsafe { *(f.indirect as *mut usize) = obj };
}

extern "C" fn shortcut_default(f: &mut SwiftFrame) {
    write_shortcut(f, "\r", 0);
}
extern "C" fn shortcut_cancel(f: &mut SwiftFrame) {
    write_shortcut(f, "\u{1b}", 0);
}

/// `KeyboardShortcut(_ key: KeyEquivalent, modifiers: EventModifiers)`: key (2 words), flags.
extern "C" fn shortcut_init(f: &mut SwiftFrame) {
    let key = crate::swift::string_from_words(f.arg(0), f.arg(1));
    write_shortcut(f, &key, f.arg(2));
}

pub fn read_shortcut(obj: usize) -> Option<(String, u64)> {
    get::<Shortcut>(obj).map(|s| (s.key.clone(), s.modifiers))
}

/// `UnitPoint` constants (two `CGFloat`s in FP registers).
macro_rules! unit_points {
    ($($name:ident => $x:expr, $y:expr);* $(;)?) => {
        $( extern "C" fn $name(f: &mut SwiftFrame) { f.ret_f64(&[$x, $y]); } )*
    };
}

unit_points! {
    up_center => 0.5, 0.5;
    up_top => 0.5, 0.0;
    up_bottom => 0.5, 1.0;
    up_leading => 0.0, 0.5;
    up_trailing => 1.0, 0.5;
    up_top_leading => 0.0, 0.0;
    up_top_trailing => 1.0, 0.0;
    up_bottom_leading => 0.0, 1.0;
    up_bottom_trailing => 1.0, 1.0;
    up_zero => 0.0, 0.0;
}

/// `EdgeInsets(_all:)`.
extern "C" fn edge_insets_all(f: &mut SwiftFrame) {
    let v = f.f64_arg(0);
    f.ret_f64(&[v, v, v, v]);
}

/// `RectangleCornerRadii(topLeft:bottomLeft:bottomRight:topRight:)`.
extern "C" fn corner_radii(f: &mut SwiftFrame) {
    let v = [f.f64_arg(0), f.f64_arg(1), f.f64_arg(2), f.f64_arg(3)];
    f.ret_f64(&v);
}

// --- Gradients and shape styles ---

/// Gradient stops are kept as a runtime object in the `stops` word.
fn gradient_word(stops: Vec<(Paint, f64)>) -> u64 {
    new_box(stops) as u64
}

/// Elements of a Swift `Array` value (one storage reference): `(base, count)`.
fn array_elements(storage: u64) -> (usize, usize) {
    let s = storage as usize;
    if s < 0x1000 || s == obuntu_abi_swift::stdlib::empty_array_storage_ptr() as usize {
        return (0, 0);
    }
    (s + 32, unsafe { *((s + 16) as *const usize) })
}

/// `Gradient(colors: [Color])`.
extern "C" fn gradient_colors(f: &mut SwiftFrame) {
    let (base, n) = array_elements(f.arg(0));
    let stops = (0..n)
        .map(|i| {
            let c = unsafe { *((base + i * 8) as *const u64) };
            (crate::values::read_color(c), if n > 1 { i as f64 / (n - 1) as f64 } else { 0.0 })
        })
        .collect();
    f.ret1(gradient_word(stops));
}

/// `Gradient(stops: [Gradient.Stop])`: each stop is `{ color, location }`.
extern "C" fn gradient_stops(f: &mut SwiftFrame) {
    let (base, n) = array_elements(f.arg(0));
    let stops = (0..n)
        .map(|i| {
            let p = base + i * 16;
            (crate::values::read_color(unsafe { *(p as *const u64) }), unsafe { *((p + 8) as *const f64) })
        })
        .collect();
    f.ret1(gradient_word(stops));
}

/// `StrokeStyle(lineWidth:lineCap:lineJoin:miterLimit:dash:dashPhase:)`: numbers in FP
/// registers, cap, join, dash array (owned); frozen, through the indirect result.
extern "C" fn stroke_style(f: &mut SwiftFrame) {
    let d = f.indirect as usize;
    unsafe {
        *(d as *mut f64) = f.f64_arg(0);
        *((d + 8) as *mut u32) = f.arg(0) as u32;
        *((d + 12) as *mut u32) = f.arg(1) as u32;
        *((d + 16) as *mut f64) = f.f64_arg(1);
        *((d + 24) as *mut u64) = f.arg(2);
        *((d + 32) as *mut f64) = f.f64_arg(2);
    }
}

/// `_StrokedShape(shape:style:)`: shape (by address, owned), style (by address), `S`.
extern "C" fn stroked_shape(f: &mut SwiftFrame) {
    let shape = f.arg(2) as usize;
    let result = crate::types::generic(crate::core_types::STROKED_SHAPE, &[shape]);
    let offs = crate::core_types::field_offsets(result);
    let style = crate::types::meta(crate::core_types::STROKE_STYLE);
    obuntu_abi_swift::metadata::value_take(shape as *const c_void, (f.indirect as usize + offs[0]) as *mut u8, f.arg(0) as *mut u8);
    obuntu_abi_swift::metadata::value_copy(style as *const c_void, (f.indirect as usize + offs[1]) as *mut u8, f.arg(1) as *const u8);
}

/// `Gradient.Stop(color:location:)`.
extern "C" fn gradient_stop(f: &mut SwiftFrame) {
    crate::swift::retain_object(f.arg(0) as usize);
    f.ret1(f.arg(0));
    f.ret_f64(&[f.f64_arg(0)]);
}

/// `LinearGradient(gradient:startPoint:endPoint:)`: gradient word, two `UnitPoint`s.
extern "C" fn linear_gradient(f: &mut SwiftFrame) {
    crate::swift::retain_object(f.arg(0) as usize);
    let d = f.indirect as *mut u64;
    unsafe {
        *d = f.arg(0);
        for i in 0..4 {
            *d.add(1 + i) = f.f64_arg(i).to_bits();
        }
    }
}

/// `RadialGradient(gradient:center:startRadius:endRadius:)`: gradient word, `UnitPoint`,
/// two radii.
extern "C" fn radial_gradient(f: &mut SwiftFrame) {
    crate::swift::retain_object(f.arg(0) as usize);
    let d = f.indirect as *mut u64;
    unsafe {
        *d = f.arg(0);
        for i in 0..4 {
            *d.add(1 + i) = f.f64_arg(i).to_bits();
        }
    }
}

/// `AngularGradient(gradient:center:angle:)`: a full turn starting at `angle` (radians).
extern "C" fn angular_gradient(f: &mut SwiftFrame) {
    crate::swift::retain_object(f.arg(0) as usize);
    let start = f.f64_arg(2);
    let d = f.indirect as *mut u64;
    unsafe {
        *d = f.arg(0);
        *d.add(1) = f.f64_arg(0).to_bits();
        *d.add(2) = f.f64_arg(1).to_bits();
        *d.add(3) = start.to_bits();
        *d.add(4) = (start + std::f64::consts::TAU).to_bits();
    }
}

/// `AngularGradient(gradient:center:startAngle:endAngle:)`.
extern "C" fn angular_gradient_range(f: &mut SwiftFrame) {
    radial_gradient(f);
}

/// `AnyShapeStyle(_ style: S)`: style (owned, by address), `S`.
extern "C" fn any_shape_style(f: &mut SwiftFrame) {
    let paint = crate::styles::read_shape_style(f.arg(0) as usize, f.arg(1) as usize);
    obuntu_abi_swift::metadata::value_destroy(f.arg(1) as *const c_void, f.arg(0) as *mut u8);
    f.ret1(new_box(paint) as u64);
}

/// `Material` constants: translucent window backgrounds, drawn as the window background
/// colour with some transparency.
fn write_material(f: &mut SwiftFrame, alpha: f32) {
    let paint = Paint::Opacity(Box::new(Paint::Semantic(Semantic::Background)), alpha);
    unsafe { *(f.indirect as *mut usize) = new_box(paint) };
}

extern "C" fn material_regular(f: &mut SwiftFrame) {
    write_material(f, 0.85);
}
extern "C" fn material_thin(f: &mut SwiftFrame) {
    write_material(f, 0.7);
}
extern "C" fn material_bar(f: &mut SwiftFrame) {
    write_material(f, 0.9);
}

// --- Animations and transactions ---

/// What an `Animation` value describes (the renderer applies changes at once).
pub struct AnimationSpec {
    pub duration: f64,
}

fn animation(duration: f64) -> u64 {
    new_box(AnimationSpec { duration }) as u64
}

extern "C" fn animation_duration(f: &mut SwiftFrame) {
    f.ret1(animation(f.f64_arg(0)));
}
extern "C" fn animation_spring(f: &mut SwiftFrame) {
    f.ret1(animation(f.f64_arg(0)));
}
fn same_animation(f: &mut SwiftFrame, this: u64) {
    crate::swift::retain_object(this as usize);
    f.ret1(this);
}
/// `Animation.delay(_: Double)`: the number is not among the plain arguments.
extern "C" fn animation_delay(f: &mut SwiftFrame) {
    same_animation(f, f.arg(0));
}
/// `Animation.repeatForever(autoreverses: Bool)`.
extern "C" fn animation_repeat(f: &mut SwiftFrame) {
    same_animation(f, f.arg(1));
}

/// `withAnimation(_:_:)` / `withTransaction(_:_:)`: runs the body (`animation`/transaction
/// word, closure, `Result`) and returns what it returns.
extern "C" fn with_transaction(f: &mut SwiftFrame) {
    let body = Closure { func: f.arg(1) as usize, ctx: f.arg(2) as usize };
    let r = body.call(f.indirect as usize, &[], &[]);
    std::mem::forget(body);
    f.error = r.error;
    crate::host::invalidate_all();
}

/// `Log.runtimeIssues`: SwiftUI's runtime-issue log.
extern "C" fn log_runtime_issues(f: &mut SwiftFrame) {
    let log = obuntu_abi_darwin::sync::os_log_create(c"com.apple.runtime-issues".as_ptr(), c"SwiftUI".as_ptr());
    f.ret1(log as u64);
}

/// `ButtonRole` values (by indirect result): 1 cancel, 2 destructive.
extern "C" fn role_cancel(f: &mut SwiftFrame) {
    unsafe { *(f.indirect as *mut u8) = 1 };
}
extern "C" fn role_destructive(f: &mut SwiftFrame) {
    unsafe { *(f.indirect as *mut u8) = 2 };
}

/// Zero-sized style initializers (`PlainButtonStyle()`, ...): nothing to store.
extern "C" fn empty_init(_f: &mut SwiftFrame) {}

crate::swift_fns! {
    "_$s7SwiftUI15SafeAreaRegionsV3allACvgZ" => obuntu_sui_sar_all: safe_area_all,
    "_$s7SwiftUI15SafeAreaRegionsV9containerACvgZ" => obuntu_sui_sar_container: safe_area_container,
    "_$s7SwiftUI15SafeAreaRegionsV8keyboardACvgZ" => obuntu_sui_sar_keyboard: safe_area_keyboard,
    "_$s7SwiftUI4EdgeO3SetV3topAEvgZ" => obuntu_sui_edge_top: edge_top,
    "_$s7SwiftUI4EdgeO3SetV7leadingAEvgZ" => obuntu_sui_edge_leading: edge_leading,
    "_$s7SwiftUI4EdgeO3SetV6bottomAEvgZ" => obuntu_sui_edge_bottom: edge_bottom,
    "_$s7SwiftUI4EdgeO3SetV8trailingAEvgZ" => obuntu_sui_edge_trailing: edge_trailing,
    "_$s7SwiftUI4EdgeO3SetV3allAEvgZ" => obuntu_sui_edge_all: edge_all,
    "_$s7SwiftUI4EdgeO3SetV10horizontalAEvgZ" => obuntu_sui_edge_h: edge_horizontal,
    "_$s7SwiftUI4EdgeO3SetV8verticalAEvgZ" => obuntu_sui_edge_v: edge_vertical,
    "_$s7SwiftUI4EdgeO3SetV8rawValueAEs4Int8V_tcfC" => obuntu_sui_edge_raw: identity1,
    "_$s7SwiftUI4EdgeO3SetVyAeCcfC" => obuntu_sui_edge_from: edge_set_from_edge,
    "_$s7SwiftUI4AxisO3SetV10horizontalAEvgZ" => obuntu_sui_axis_h: axis_horizontal,
    "_$s7SwiftUI4AxisO3SetV8verticalAEvgZ" => obuntu_sui_axis_v: axis_vertical,
    "_$s7SwiftUI11GestureMaskV3allACvgZ" => obuntu_sui_gesture_all: gesture_mask_all,
    "_$s7SwiftUI14EventModifiersV5shiftACvgZ" => obuntu_sui_mod_shift: modifiers_shift,
    "_$s7SwiftUI14EventModifiersV7controlACvgZ" => obuntu_sui_mod_control: modifiers_control,
    "_$s7SwiftUI14EventModifiersV6optionACvgZ" => obuntu_sui_mod_option: modifiers_option,
    "_$s7SwiftUI14EventModifiersV7commandACvgZ" => obuntu_sui_mod_command: modifiers_command,
    "_$s7SwiftUI14EventModifiersV8rawValueACSi_tcfC" => obuntu_sui_mod_raw: identity1,
    "_$s7SwiftUI11ColorSchemeO2eeoiySbAC_ACtFZ" => obuntu_sui_scheme_eq: enum_ptr_eq,
    "_$s7SwiftUI13KeyEquivalentV6returnACvgZ" => obuntu_sui_key_return: key_return,
    "_$s7SwiftUI13KeyEquivalentV6escapeACvgZ" => obuntu_sui_key_escape: key_escape,
    "_$s7SwiftUI13KeyEquivalentV9leftArrowACvgZ" => obuntu_sui_key_left: key_left,
    "_$s7SwiftUI13KeyEquivalentV10rightArrowACvgZ" => obuntu_sui_key_right: key_right,
    "_$s7SwiftUI13KeyEquivalentV7upArrowACvgZ" => obuntu_sui_key_up: key_up,
    "_$s7SwiftUI13KeyEquivalentV9downArrowACvgZ" => obuntu_sui_key_down: key_down,
    "_$s7SwiftUI13KeyEquivalentV6deleteACvgZ" => obuntu_sui_key_delete: key_delete,
    "_$s7SwiftUI13KeyEquivalentV5spaceACvgZ" => obuntu_sui_key_space: key_space,
    "_$s7SwiftUI13KeyEquivalentV3tabACvgZ" => obuntu_sui_key_tab: key_tab,
    "_$s7SwiftUI13KeyEquivalentV30extendedGraphemeClusterLiteralACSJ_tcfC" => obuntu_sui_keyeq_literal: identity2,
    "_$s7SwiftUI16KeyboardShortcutV13defaultActionACvgZ" => obuntu_sui_shortcut_default: shortcut_default,
    "_$s7SwiftUI16KeyboardShortcutV12cancelActionACvgZ" => obuntu_sui_shortcut_cancel: shortcut_cancel,
    "_$s7SwiftUI16KeyboardShortcutV_9modifiersAcA13KeyEquivalentV_AA14EventModifiersVtcfC" => obuntu_sui_shortcut_init: shortcut_init,
    "_$s7SwiftUI22HierarchicalShapeStyleV7primaryACvgZ" => obuntu_sui_hier_primary: hier_primary,
    "_$s7SwiftUI22HierarchicalShapeStyleV9secondaryACvgZ" => obuntu_sui_hier_secondary: hier_secondary,
    "_$s7SwiftUI22HierarchicalShapeStyleV8tertiaryACvgZ" => obuntu_sui_hier_tertiary: hier_tertiary,
    "_$s7SwiftUI22HierarchicalShapeStyleV10quaternaryACvgZ" => obuntu_sui_hier_quaternary: hier_quaternary,
    "_$s7SwiftUI22HierarchicalShapeStyleV7quinaryACvgZ" => obuntu_sui_hier_quinary: hier_quinary,
    "_$s7SwiftUI19SymbolRenderingModeV12hierarchicalACvgZ" => obuntu_sui_symbol_hier: symbol_hierarchical,
    "_$s7SwiftUI4TextV9LineStyleV7PatternV5solidAGvgZ" => obuntu_sui_pattern_solid: pattern_solid,
    "_$s7SwiftUI9UnitPointV6centerACvgZ" => obuntu_sui_up_center: up_center,
    "_$s7SwiftUI9UnitPointV3topACvgZ" => obuntu_sui_up_top: up_top,
    "_$s7SwiftUI9UnitPointV6bottomACvgZ" => obuntu_sui_up_bottom: up_bottom,
    "_$s7SwiftUI9UnitPointV7leadingACvgZ" => obuntu_sui_up_leading: up_leading,
    "_$s7SwiftUI9UnitPointV8trailingACvgZ" => obuntu_sui_up_trailing: up_trailing,
    "_$s7SwiftUI9UnitPointV10topLeadingACvgZ" => obuntu_sui_up_top_leading: up_top_leading,
    "_$s7SwiftUI9UnitPointV11topTrailingACvgZ" => obuntu_sui_up_top_trailing: up_top_trailing,
    "_$s7SwiftUI9UnitPointV13bottomLeadingACvgZ" => obuntu_sui_up_bottom_leading: up_bottom_leading,
    "_$s7SwiftUI9UnitPointV14bottomTrailingACvgZ" => obuntu_sui_up_bottom_trailing: up_bottom_trailing,
    "_$s7SwiftUI9UnitPointV4zeroACvgZ" => obuntu_sui_up_zero: up_zero,
    "_$s7SwiftUI10EdgeInsetsV4_allAC12CoreGraphics7CGFloatV_tcfC" => obuntu_sui_insets_all: edge_insets_all,
    "_$s7SwiftUI20RectangleCornerRadiiV7topLeft0F5Right06bottomH00iG0AC12CoreGraphics7CGFloatV_A3JtcfC" => obuntu_sui_corner_radii: corner_radii,
    "_$s7SwiftUI11StrokeStyleV9lineWidth0E3Cap0E4Join10miterLimit4dash0K5PhaseAC12CoreGraphics7CGFloatV_So06CGLineG0VSo0pH0VALSayALGALtcfC" => obuntu_sui_stroke_style: stroke_style,
    "_$s7SwiftUI13_StrokedShapeV5shape5styleACyxGx_AA11StrokeStyleVtcfC" => obuntu_sui_stroked_shape: stroked_shape,
    "_$s7SwiftUI8GradientV6colorsACSayAA5ColorVG_tcfC" => obuntu_sui_gradient_colors: gradient_colors,
    "_$s7SwiftUI8GradientV5stopsACSayAC4StopVG_tcfC" => obuntu_sui_gradient_stops: gradient_stops,
    "_$s7SwiftUI8GradientV4StopV5color8locationAeA5ColorV_12CoreGraphics7CGFloatVtcfC" => obuntu_sui_gradient_stop: gradient_stop,
    "_$s7SwiftUI14LinearGradientV8gradient10startPoint03endG0AcA0D0V_AA04UnitG0VAJtcfC" => obuntu_sui_linear_gradient: linear_gradient,
    "_$s7SwiftUI14RadialGradientV8gradient6center11startRadius03endH0AcA0D0V_AA9UnitPointV12CoreGraphics7CGFloatVANtcfC" => obuntu_sui_radial_gradient: radial_gradient,
    "_$s7SwiftUI15AngularGradientV8gradient6center5angleAcA0D0V_AA9UnitPointVAA5AngleVtcfC" => obuntu_sui_angular_gradient: angular_gradient,
    "_$s7SwiftUI15AngularGradientV8gradient6center10startAngle03endH0AcA0D0V_AA9UnitPointVAA0H0VAMtcfC" => obuntu_sui_angular_gradient_range: angular_gradient_range,
    "_$s7SwiftUI13AnyShapeStyleVyACxcAA0dE0RzlufC" => obuntu_sui_any_shape_style: any_shape_style,
    "_$s7SwiftUI8MaterialV7regularACvgZ" => obuntu_sui_material_regular: material_regular,
    "_$s7SwiftUI8MaterialV9ultraThinACvgZ" => obuntu_sui_material_thin: material_thin,
    "_$s7SwiftUI8MaterialV3barACvgZ" => obuntu_sui_material_bar: material_bar,
    "_$s7SwiftUI9AnimationV6linear8durationACSd_tFZ" => obuntu_sui_anim_linear: animation_duration,
    "_$s7SwiftUI9AnimationV6easeIn8durationACSd_tFZ" => obuntu_sui_anim_ease_in: animation_duration,
    "_$s7SwiftUI9AnimationV7easeOut8durationACSd_tFZ" => obuntu_sui_anim_ease_out: animation_duration,
    "_$s7SwiftUI9AnimationV9easeInOut8durationACSd_tFZ" => obuntu_sui_anim_ease_in_out: animation_duration,
    "_$s7SwiftUI9AnimationV6spring8response15dampingFraction13blendDurationACSd_S2dtFZ" => obuntu_sui_anim_spring: animation_spring,
    "_$s7SwiftUI9AnimationV5delayyACSdF" => obuntu_sui_anim_delay: animation_delay,
    "_$s7SwiftUI9AnimationV13repeatForever12autoreversesACSb_tF" => obuntu_sui_anim_repeat: animation_repeat,
    "_$s7SwiftUI13withAnimationyxAA0D0VSg_xyKXEtKlF" => obuntu_sui_with_animation: with_transaction,
    "_$s7SwiftUI15withTransactionyxAA0D0V_xyKXEtKlF" => obuntu_sui_with_transaction: with_transaction,
    "_$s7SwiftUI3LogO013runtimeIssuesC0So9OS_os_logCvgZ" => obuntu_sui_log_runtime: log_runtime_issues,
    "_$s7SwiftUI10ButtonRoleV6cancelACvgZ" => obuntu_sui_role_cancel: role_cancel,
    "_$s7SwiftUI10ButtonRoleV11destructiveACvgZ" => obuntu_sui_role_destructive: role_destructive,
    "_$s7SwiftUI16PlainButtonStyleVACycfC" => obuntu_sui_plain_button_style: empty_init,
    "_$s7SwiftUI19BorderedButtonStyleVACycfC" => obuntu_sui_bordered_button_style: empty_init,
    "_$s7SwiftUI21BorderlessButtonStyleVACycfC" => obuntu_sui_borderless_button_style: empty_init,
    "_$s7SwiftUI19PlainTextFieldStyleVACycfC" => obuntu_sui_plain_tf_style: empty_init,
    "_$s7SwiftUI25CircularProgressViewStyleVACycfC" => obuntu_sui_circular_progress: empty_init,
    "_$s7SwiftUI15MenuPickerStyleVACycfC" => obuntu_sui_menu_picker: empty_init,
    "_$s7SwiftUI16SidebarListStyleVACycfC" => obuntu_sui_sidebar_list: empty_init,
    "_$s7SwiftUI24EnabledTextSelectabilityVACycfC" => obuntu_sui_text_selectable: empty_init,
    "_$s7SwiftUI9FormStylePA2A07GroupedcD0VRszrlE7groupedAEvgZ" => obuntu_sui_form_grouped: empty_init,
    "_$s7SwiftUI23CoordinateSpaceProtocolPA2A05LocalcD0VRszrlE5localAEvgZ" => obuntu_sui_cs_local: empty_init,
    "_$s7SwiftUI23CoordinateSpaceProtocolPA2A06GlobalcD0VRszrlE6globalAEvgZ" => obuntu_sui_cs_global: empty_init,
}

/// Enum case tags (`…WC`) of the enums defined here.
const CASES: &[(&str, u32)] = &[
    ("_$s7SwiftUI18ColorRenderingModeO9nonLinearyA2CmFWC", 0),
    ("_$s7SwiftUI18RoundedCornerStyleO8circularyA2CmFWC", 0),
    ("_$s7SwiftUI18RoundedCornerStyleO10continuousyA2CmFWC", 1),
    // `BlendMode`, in declaration order (the renderer reads these indices).
    ("_$s7SwiftUI9BlendModeO6normalyA2CmFWC", 0),
    ("_$s7SwiftUI9BlendModeO8multiplyyA2CmFWC", 1),
    ("_$s7SwiftUI9BlendModeO6screenyA2CmFWC", 2),
    ("_$s7SwiftUI9BlendModeO7overlayyA2CmFWC", 3),
    ("_$s7SwiftUI9BlendModeO6darkenyA2CmFWC", 4),
    ("_$s7SwiftUI9BlendModeO7lightenyA2CmFWC", 5),
    ("_$s7SwiftUI9BlendModeO10colorDodgeyA2CmFWC", 6),
    ("_$s7SwiftUI9BlendModeO9colorBurnyA2CmFWC", 7),
    ("_$s7SwiftUI9BlendModeO9softLightyA2CmFWC", 8),
    ("_$s7SwiftUI9BlendModeO9hardLightyA2CmFWC", 9),
    ("_$s7SwiftUI9BlendModeO10differenceyA2CmFWC", 10),
    ("_$s7SwiftUI9BlendModeO9exclusionyA2CmFWC", 11),
    ("_$s7SwiftUI9BlendModeO3hueyA2CmFWC", 12),
    ("_$s7SwiftUI9BlendModeO10saturationyA2CmFWC", 13),
    ("_$s7SwiftUI9BlendModeO5coloryA2CmFWC", 14),
    ("_$s7SwiftUI9BlendModeO10luminosityyA2CmFWC", 15),
    ("_$s7SwiftUI9BlendModeO10sourceAtopyA2CmFWC", 16),
    ("_$s7SwiftUI9BlendModeO15destinationOveryA2CmFWC", 17),
    ("_$s7SwiftUI9BlendModeO14destinationOutyA2CmFWC", 18),
    ("_$s7SwiftUI9BlendModeO10plusDarkeryA2CmFWC", 19),
    ("_$s7SwiftUI9BlendModeO11plusLighteryA2CmFWC", 20),
    ("_$s7SwiftUI8KeyPressV6ResultO7handledyA2EmFWC", 0),
    ("_$s7SwiftUI8KeyPressV6ResultO7ignoredyA2EmFWC", 1),
    ("_$s7SwiftUI13DropOperationO4moveyA2CmFWC", 2),
    ("_$s7SwiftUI13DropOperationO4copyyA2CmFWC", 1),
    ("_$s7SwiftUI13DropOperationO6cancelyA2CmFWC", 0),
    ("_$s7SwiftUI15CoordinateSpaceO6globalyA2CmFWC", 0),
    ("_$s7SwiftUI15CoordinateSpaceO5localyA2CmFWC", 1),
];

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    register_swift_fns(syms);
    for &(sym, tag) in CASES {
        syms.insert(sym, Box::leak(Box::new(tag)) as *const u32 as usize);
    }
}
