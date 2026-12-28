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
    ("7SwiftUI010TabBarOnlyC9ViewStyleV", "TabBarOnlyTabViewStyle"),
    ("7SwiftUI15ButtonMenuStyleV", "ButtonMenuStyle"),
    ("7SwiftUI15TabsPickerStyleV", "TabsPickerStyle"),
    ("7SwiftUI17BorderedListStyleV", "BorderedListStyle"),
    ("7SwiftUI18BorderedTableStyleV", "BorderedTableStyle"),
    ("7SwiftUI18IconOnlyLabelStyleV", "IconOnlyLabelStyle"),
    ("7SwiftUI18IdentityTransitionV", "IdentityTransition"),
    ("7SwiftUI21RadioGroupPickerStyleV", "RadioGroupPickerStyle"),
    ("7SwiftUI22TitleAndIconLabelStyleV", "TitleAndIconLabelStyle"),
    ("7SwiftUI23DefaultGlassEffectShapeV", "DefaultGlassEffectShape"),
    ("7SwiftUI24FittedPresentationSizingV", "FittedPresentationSizing"),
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
    define("7SwiftUI10ProminenceO", "Prominence", Layout::Cases(2));
    define("7SwiftUI32AccessibilityAdjustmentDirectionO", "AccessibilityAdjustmentDirection", Layout::Cases(2));
    define("7SwiftUI14SidebarRowSizeO", "SidebarRowSize", Layout::Cases(3));
    define("7SwiftUI19ColorSchemeContrastO", "ColorSchemeContrast", Layout::Cases(2));
    define("7SwiftUI15AsyncImagePhaseO", "AsyncImagePhase", Layout::Object);
    define("7SwiftUI23PopoverAttachmentAnchorO", "PopoverAttachmentAnchor", Layout::Enum(|| vec![crate::types::object_t(), crate::types::pod(16, 8)], 0));
    define("7SwiftUI11DragSessionV5PhaseO", "Phase", Layout::Enum(|| vec![crate::types::pod(1, 1)], 2));
    define("7SwiftUI11DropSessionV5PhaseO", "Phase", Layout::Enum(|| vec![crate::types::pod(1, 1)], 3));
    define("7SwiftUI19SymbolRenderingModeV", "SymbolRenderingMode", Layout::Pod(1, 1, 0));
    define("7SwiftUI4TextV9LineStyleV7PatternV", "Pattern", Layout::Pod(1, 1, 0));
    define("7SwiftUI4TextV5ScaleV", "Scale", Layout::Pod(1, 1, 0));
    define("7SwiftUI21PinnedScrollableViewsV", "PinnedScrollableViews", Layout::Pod(4, 4, 0));
    define("7SwiftUI12ListItemTintV", "ListItemTint", Layout::Object);
    define("7SwiftUI22NSHostingSizingOptionsV", "NSHostingSizingOptions", Layout::Pod(8, 8, 0));
    define("7SwiftUI29NSHostingSceneBridgingOptionsV", "NSHostingSceneBridgingOptions", Layout::Pod(8, 8, 0));
    define("7SwiftUI16RedactionReasonsV", "RedactionReasons", Layout::Pod(8, 8, 0));
    define("7SwiftUI19AccessibilityTraitsV", "AccessibilityTraits", Layout::Pod(8, 8, 0));
    define("7SwiftUI20DatePickerComponentsV", "DatePickerComponents", Layout::Pod(8, 8, 0));
    define("7SwiftUI8KeyPressV6PhasesV", "Phases", Layout::Pod(8, 8, 0));
    define("7SwiftUI9NamespaceV", "Namespace", Layout::Pod(8, 8, 0));
    define("7SwiftUI12ButtonSizingV", "ButtonSizing", Layout::Pod(1, 1, 0));
    define("7SwiftUI14SubmitTriggersV", "SubmitTriggers", Layout::Pod(4, 4, 0));
    define("7SwiftUI14SymbolVariantsV", "SymbolVariants", Layout::Pod(8, 8, 0));
    define("7SwiftUI16KeyboardShortcutV12LocalizationV", "Localization", Layout::Pod(1, 1, 0));
    define("7SwiftUI17DragConfigurationV19OperationsWithinAppV", "OperationsWithinApp", Layout::Pod(4, 4, 0));
    define("7SwiftUI17DragConfigurationV20OperationsOutsideAppV", "OperationsOutsideApp", Layout::Pod(4, 4, 0));
    define("7SwiftUI20ScrollBounceBehaviorV", "ScrollBounceBehavior", Layout::Pod(1, 1, 0));
    define("7SwiftUI20TableColumnAlignmentV", "TableColumnAlignment", Layout::Pod(1, 1, 0));
    define("7SwiftUI22ContentMarginPlacementV", "ContentMarginPlacement", Layout::Pod(1, 1, 0));
    define("7SwiftUI23AccessibilityActionKindV", "AccessibilityActionKind", Layout::Pod(8, 8, 0));
    define("7SwiftUI24SymbolColorRenderingModeV", "SymbolColorRenderingMode", Layout::Pod(1, 1, 0));
    define("7SwiftUI25AccessibilityTechnologiesV", "AccessibilityTechnologies", Layout::Pod(4, 4, 0));
    define("7SwiftUI25DragDropPreviewsFormationV", "DragDropPreviewsFormation", Layout::Pod(1, 1, 0));
    define("7SwiftUI26AccessibilityChildBehaviorV", "AccessibilityChildBehavior", Layout::Pod(1, 1, 0));
    define("7SwiftUI27AnimationCompletionCriteriaV", "AnimationCompletionCriteria", Layout::Pod(1, 1, 0));
    define("7SwiftUI28AccessibilityTextContentTypeV", "AccessibilityTextContentType", Layout::Pod(1, 1, 0));
    define("7SwiftUI29NavigationSplitViewVisibilityV", "NavigationSplitViewVisibility", Layout::Pod(1, 1, 0));
    define("7SwiftUI32AlternatingRowBackgroundBehaviorV", "AlternatingRowBackgroundBehavior", Layout::Pod(1, 1, 0));
    define("7SwiftUI9MenuOrderV", "MenuOrder", Layout::Pod(1, 1, 0));
    define("7Symbols19SymbolEffectOptionsV", "SymbolEffectOptions", Layout::Pod(8, 8, 0));
    define("7Symbols21DisappearSymbolEffectV", "DisappearSymbolEffect", Layout::Pod(8, 8, 0));
    define("7Symbols19ReplaceSymbolEffectV", "ReplaceSymbolEffect", Layout::Pod(8, 8, 0));
    define("7Symbols25SymbolEffectConfigurationV", "SymbolEffectConfiguration", Layout::Pod(8, 8, 0));
    define("7SwiftUI11DragGestureV5ValueV", "Value", Layout::Pod(32, 8, 0));
    define("7SwiftUI11DragGestureV", "DragGesture", Layout::Pod(16, 8, 0));
    define("7SwiftUI17DragConfigurationV", "DragConfiguration", Layout::Pod(8, 8, 0));
    define("7SwiftUI12DropProposalV", "DropProposal", Layout::Pod(8, 8, 0));
    define("7SwiftUI14_TaskModifier2V", "_TaskModifier2", Layout::Pod(8, 8, 0));
}

fn ret_bytes(f: &mut SwiftFrame, v: u64) {
    f.ret1(v);
}

fn ret_resilient_u64(f: &mut SwiftFrame, v: u64) {
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut u64) = v };
    }
    f.ret1(v);
}

macro_rules! consts {
    ($($name:ident => $v:expr),* $(,)?) => {
        $( extern "C" fn $name(f: &mut SwiftFrame) { ret_bytes(f, $v as u64); } )*
    };
}

macro_rules! resilient_consts {
    ($($name:ident => $v:expr),* $(,)?) => {
        $( extern "C" fn $name(f: &mut SwiftFrame) { ret_resilient_u64(f, $v as u64); } )*
    };
}

resilient_consts! {
    hosting_sizing_min => 1,
    hosting_sizing_intrinsic => 2,
    hosting_sizing_max => 4,
    hosting_sizing_preferred => 8,
    hosting_sizing_standard => 0xf,
    hosting_bridging_toolbars => 1,
    hosting_bridging_title => 2,
    redaction_placeholder => 1,
    redaction_privacy => 2,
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

/// `Namespace.ID ==` (`arg(0) == arg(1)` for direct, or pointer compare).
extern "C" fn ns_id_eq(f: &mut SwiftFrame) {
    let a = f.arg(0);
    let b = f.arg(1);
    f.ret1((a == b) as u64);
}

/// `Namespace.ID.hash(into:)`: `f.self_` or `f.arg(1)` is id, `f.arg(0)` is `&mut Hasher`.
extern "C" fn ns_id_hash_into(f: &mut SwiftFrame) {
    let hasher = f.arg(0) as *mut obuntu_abi_swift::hasher::SwiftHasher;
    if !hasher.is_null() {
        unsafe { (*hasher).u64(f.arg(1)) };
    }
}

extern "C" fn enum_byte_wt_eq(f: &mut SwiftFrame) {
    let a = if f.arg(0) >= 0x1000 { unsafe { *(f.arg(0) as *const u8) } } else { 0 };
    let b = if f.arg(1) >= 0x1000 { unsafe { *(f.arg(1) as *const u8) } } else { 0 };
    f.ret1(u64::from(a == b));
}

extern "C" fn ns_id_wt_eq(f: &mut SwiftFrame) {
    let a = if f.arg(0) >= 0x1000 { unsafe { *(f.arg(0) as *const u64) } } else { 0 };
    let b = if f.arg(1) >= 0x1000 { unsafe { *(f.arg(1) as *const u64) } } else { 0 };
    f.ret1((a == b) as u64);
}

extern "C" fn ns_id_wt_hash_into(f: &mut SwiftFrame) {
    let hasher = f.arg(0) as *mut obuntu_abi_swift::hasher::SwiftHasher;
    let v = if f.self_ >= 0x1000 { unsafe { *(f.self_ as *const u64) } } else { 0 };
    if !hasher.is_null() {
        unsafe { (*hasher).u64(v) };
    }
}

extern "C" fn ns_id_wt_hash_value(f: &mut SwiftFrame) {
    let v = if f.self_ >= 0x1000 { unsafe { *(f.self_ as *const u64) } } else { 0 };
    f.ret1(v.wrapping_mul(0x9e37_79b9_7f4a_7c15));
}

extern "C" fn animation_default(f: &mut SwiftFrame) {
    f.ret1(animation(0.35));
}

extern "C" fn transition_animation(f: &mut SwiftFrame) {
    let self_meta = f.arg(1) as usize;
    if f.indirect >= 0x1000 && f.self_ >= 0x1000 && self_meta >= 0x1000 {
        obuntu_abi_swift::metadata::value_copy(
            self_meta as *const c_void,
            f.indirect as *mut u8,
            f.self_ as *const u8,
        );
    }
}

extern "C" fn any_transition_init(f: &mut SwiftFrame) {
    let obj = new_box(());
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut usize) = obj };
    }
    f.ret1(obj as u64);
}

extern "C" fn ax_child_contain(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut u8) = 0 };
    }
    f.ret1(0);
}

extern "C" fn zero_byte_indirect(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut u8) = 0 };
    }
    f.ret1(0);
}

extern "C" fn zero_u32_indirect(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut u32) = 0 };
    }
    f.ret1(0);
}

extern "C" fn zero_word_indirect(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut u64) = 0 };
    }
    f.ret1(0);
}

extern "C" fn anchor_source_bounds(f: &mut SwiftFrame) {
    let obj = new_box(());
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut usize) = obj };
    }
    f.ret1(obj as u64);
}

/// `_StoreKit_SwiftUI.EntitlementTaskState.value`: returns `nil` (`Optional<T>.none`).
extern "C" fn entitlement_state_value(f: &mut SwiftFrame) {
    let t = f.arg(0) as *const c_void;
    if f.indirect >= 0x1000 && (t as usize) >= 0x1000 {
        obuntu_abi_swift::metadata::value_store_enum_tag_single_payload(t, f.indirect as *mut u8, 1, 1);
    }
}

/// Zero-sized style initializers (`PlainButtonStyle()`, ...): nothing to store.
extern "C" fn empty_init(_f: &mut SwiftFrame) {}

extern "C" fn ret_zero_f64_2(f: &mut SwiftFrame) {
    f.ret_f64(&[0.0, 0.0]);
}
extern "C" fn ret_zero_f64_1(f: &mut SwiftFrame) {
    f.ret_f64(&[0.0]);
}
extern "C" fn ret_zero_u64(f: &mut SwiftFrame) {
    f.ret1(0);
}
extern "C" fn ret_one_u64(f: &mut SwiftFrame) {
    f.ret1(1);
}
extern "C" fn ret_nil_int(f: &mut SwiftFrame) {
    f.ret2(0, 1);
}
extern "C" fn noop_misc(_f: &mut SwiftFrame) {}

extern "C" fn geom_proxy_size(f: &mut SwiftFrame) {
    if f.self_ >= 0x1000 {
        let w = unsafe { *(f.self_ as *const f64) };
        let h = unsafe { *((f.self_ + 8) as *const f64) };
        f.ret_f64(&[if w > 0.0 { w } else { 400.0 }, if h > 0.0 { h } else { 400.0 }]);
    } else {
        f.ret_f64(&[400.0, 400.0]);
    }
}

extern "C" fn geom_proxy_frame(f: &mut SwiftFrame) {
    if f.self_ >= 0x1000 {
        let w = unsafe { *(f.self_ as *const f64) };
        let h = unsafe { *((f.self_ + 8) as *const f64) };
        f.ret_f64(&[0.0, 0.0, if w > 0.0 { w } else { 400.0 }, if h > 0.0 { h } else { 400.0 }]);
    } else {
        f.ret_f64(&[0.0, 0.0, 400.0, 400.0]);
    }
}

extern "C" fn drag_gesture_init(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        unsafe {
            *(f.indirect as *mut u64) = f.xmm[0];
            *((f.indirect + 8) as *mut u64) = 0;
        }
    }
    f.ret1(0);
}

extern "C" fn gesture_wrap_copy(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut u64) = 0 };
    }
}

extern "C" fn with_animation_completion(f: &mut SwiftFrame) {
    let body_fn = f.arg(2) as usize;
    let body_ctx = f.arg(3) as usize;
    if body_fn >= 0x1000 {
        let r = crate::swift::call(body_fn, body_ctx, f.indirect as usize, &[]);
        f.error = r.error;
    }
    let comp_fn = f.arg(4) as usize;
    let comp_ctx = f.arg(5) as usize;
    if f.error == 0 && comp_fn >= 0x1000 {
        crate::swift::call(comp_fn, comp_ctx, 0, &[]);
    }
}

extern "C" fn nsvr_ctx_env(f: &mut SwiftFrame) {
    let env = crate::env_values::current_values();
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut u64) = env as u64 };
    } else {
        f.ret1(env as u64);
    }
}

extern "C" fn key_home(f: &mut SwiftFrame) {
    let w = make_string("\u{F729}");
    f.ret2(w[0], w[1]);
}
extern "C" fn key_end(f: &mut SwiftFrame) {
    let w = make_string("\u{F72B}");
    f.ret2(w[0], w[1]);
}
extern "C" fn key_page_up(f: &mut SwiftFrame) {
    let w = make_string("\u{F72C}");
    f.ret2(w[0], w[1]);
}
extern "C" fn key_page_down(f: &mut SwiftFrame) {
    let w = make_string("\u{F72D}");
    f.ret2(w[0], w[1]);
}
extern "C" fn key_delete_forward(f: &mut SwiftFrame) {
    let w = make_string("\u{F728}");
    f.ret2(w[0], w[1]);
}
extern "C" fn modifiers_numeric_pad(f: &mut SwiftFrame) { ret_bytes(f, 32); }
extern "C" fn modifiers_caps_lock(f: &mut SwiftFrame) { ret_bytes(f, 1); }

crate::swift_fns! {
    "_$s7SwiftUI15SafeAreaRegionsV3allACvgZ" => obuntu_sui_sar_all: safe_area_all,
    "_$s7SwiftUI15SafeAreaRegionsV9containerACvgZ" => obuntu_sui_sar_container: safe_area_container,
    "_$s7SwiftUI15SafeAreaRegionsV8keyboardACvgZ" => obuntu_sui_sar_keyboard: safe_area_keyboard,
    "_$s7SwiftUI22NSHostingSizingOptionsV7minSizeACvgZ" => obuntu_sui_hs_min: hosting_sizing_min,
    "_$s7SwiftUI22NSHostingSizingOptionsV20intrinsicContentSizeACvgZ" => obuntu_sui_hs_intrinsic: hosting_sizing_intrinsic,
    "_$s7SwiftUI22NSHostingSizingOptionsV7maxSizeACvgZ" => obuntu_sui_hs_max: hosting_sizing_max,
    "_$s7SwiftUI22NSHostingSizingOptionsV20preferredContentSizeACvgZ" => obuntu_sui_hs_preferred: hosting_sizing_preferred,
    "_$s7SwiftUI22NSHostingSizingOptionsV8standardACvgZ" => obuntu_sui_hs_standard: hosting_sizing_standard,
    "_$s7SwiftUI29NSHostingSceneBridgingOptionsV8toolbarsACvgZ" => obuntu_sui_hb_toolbars: hosting_bridging_toolbars,
    "_$s7SwiftUI29NSHostingSceneBridgingOptionsV5titleACvgZ" => obuntu_sui_hb_title: hosting_bridging_title,
    "_$s7SwiftUI9NamespaceV12wrappedValueAC2IDVvg" => obuntu_sui_ns_wrapped: identity1,
    "_$s7SwiftUI9NamespaceV2IDV2eeoiySbAE_AEtFZ" => obuntu_sui_ns_id_eq: ns_id_eq,
    "__obuntu_sui_enum_byte_wt_eq" => obuntu_sui_enum_byte_wt_eq: enum_byte_wt_eq,
    "_$s7SwiftUI9NamespaceV2IDV4hash4intoys6HasherVz_tF" => obuntu_sui_ns_id_hash: ns_id_hash_into,
    "_$s7SwiftUI9NamespaceV2IDV_wtEq" => obuntu_sui_ns_id_wt_eq: ns_id_wt_eq,
    "_$s7SwiftUI9NamespaceV2IDV_wtHashInto" => obuntu_sui_ns_id_wt_hash_into: ns_id_wt_hash_into,
    "_$s7SwiftUI9NamespaceV2IDV_wtHashValue" => obuntu_sui_ns_id_wt_hash_val: ns_id_wt_hash_value,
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
    "_$s7SwiftUI4AxisO3SetV8rawValueAEs4Int8V_tcfC" => obuntu_sui_axis_raw: identity1,
    "_$s7SwiftUI11GestureMaskV3allACvgZ" => obuntu_sui_gesture_all: gesture_mask_all,
    "_$s7SwiftUI14EventModifiersV5shiftACvgZ" => obuntu_sui_mod_shift: modifiers_shift,
    "_$s7SwiftUI14EventModifiersV7controlACvgZ" => obuntu_sui_mod_control: modifiers_control,
    "_$s7SwiftUI14EventModifiersV6optionACvgZ" => obuntu_sui_mod_option: modifiers_option,
    "_$s7SwiftUI14EventModifiersV7commandACvgZ" => obuntu_sui_mod_command: modifiers_command,
    "_$s7SwiftUI14EventModifiersV8rawValueACSi_tcfC" => obuntu_sui_mod_raw: identity1,
    "_$s7SwiftUI16RedactionReasonsV11placeholderACvgZ" => obuntu_sui_redaction_placeholder: redaction_placeholder,
    "_$s7SwiftUI16RedactionReasonsV7privacyACvgZ" => obuntu_sui_redaction_privacy: redaction_privacy,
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
    "_$s7SwiftUI8MaterialV5thickACvgZ" => obuntu_sui_material_thick: material_bar,
    "_$s7SwiftUI9AnimationV6linear8durationACSd_tFZ" => obuntu_sui_anim_linear: animation_duration,
    "_$s7SwiftUI9AnimationV6linearACvgZ" => obuntu_sui_anim_linear_default: animation_default,
    "_$s7SwiftUI9AnimationV7defaultACvgZ" => obuntu_sui_anim_default: animation_default,
    "_$s7SwiftUI10TransitionPAAE9animationyQrAA9AnimationVSgF" => obuntu_sui_transition_anim: transition_animation,
    "_$s7SwiftUI13AnyTransitionVyACxcAA0D0RzlufC" => obuntu_sui_any_transition_init: any_transition_init,
    "_$s7SwiftUI26AccessibilityChildBehaviorV7containACvgZ" => obuntu_sui_ax_child_contain: ax_child_contain,
    "_$s7SwiftUI20ScrollBounceBehaviorV11basedOnSizeACvgZ" => obuntu_sui_scroll_bounce_size: ax_child_contain,
    "_$s7SwiftUI6AnchorV6SourceVAASo6CGRectVRszlE6boundsAEyAG_GvgZ" => obuntu_sui_anchor_bounds: anchor_source_bounds,
    "_$s17_StoreKit_SwiftUI20EntitlementTaskStateO5valuexSgvg" => obuntu_sui_storekit_ent_val: entitlement_state_value,
    "_$s7Symbols19SymbolEffectOptionsV7defaultACvgZ" => obuntu_sui_sym_eff_opts_default: zero_word_indirect,
    "_$s7Symbols21DisappearSymbolEffectVACycfC" => obuntu_sui_sym_eff_disappear_init: zero_word_indirect,
    "_$s7Symbols12SymbolEffectP13configurationAA0bC13ConfigurationVvgTj" => obuntu_sui_sym_eff_config: zero_word_indirect,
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
    "_$s7SwiftUI17ButtonToggleStyleVACycfC" => obuntu_sui_button_toggle_style: empty_init,
    "_$s7SwiftUI17OpacityTransitionVACycfC" => obuntu_sui_opacity_transition: empty_init,
    "_$s7SwiftUI18IconOnlyLabelStyleVACycfC" => obuntu_sui_icon_only_label: empty_init,
    "_$s7SwiftUI22TitleAndIconLabelStyleVACycfC" => obuntu_sui_title_and_icon_label: empty_init,
    "_$s7SwiftUI26WindowBackgroundShapeStyleVACycfC" => obuntu_sui_win_bg_shape_style: empty_init,
    "_$s7SwiftUI14TintShapeStyleVACycfC" => obuntu_sui_tint_shape_style: empty_init,
    "_$s7SwiftUI19SeparatorShapeStyleVACycfC" => obuntu_sui_separator_shape_style: empty_init,
    "_$s7SwiftUI14FillShapeStyleVACycfC" => obuntu_sui_fill_shape_style: empty_init,
    "_$s7SwiftUI15BackgroundStyleVACycfC" => obuntu_sui_background_shape_style: empty_init,
    "_$s7SwiftUI15ForegroundStyleVACycfC" => obuntu_sui_foreground_shape_style: empty_init,
    "_$s7SwiftUI19BorderedButtonStyleVACycfC" => obuntu_sui_bordered_button_style: empty_init,
    "_$s7SwiftUI21BorderlessButtonStyleVACycfC" => obuntu_sui_borderless_button_style: empty_init,
    "_$s7SwiftUI19PlainTextFieldStyleVACycfC" => obuntu_sui_plain_tf_style: empty_init,
    "_$s7SwiftUI25CircularProgressViewStyleVACycfC" => obuntu_sui_circular_progress: empty_init,
    "_$s7SwiftUI15MenuPickerStyleVACycfC" => obuntu_sui_menu_picker: empty_init,
    "_$s7SwiftUI16SidebarListStyleVACycfC" => obuntu_sui_sidebar_list: empty_init,
    "_$s7SwiftUI15ButtonMenuStyleVACycfC" => obuntu_sui_button_menu_style: empty_init,
    "_$s7SwiftUI18BorderedTableStyleVACycfC" => obuntu_sui_bordered_table_style: empty_init,
    "_$s7SwiftUI24EnabledTextSelectabilityVACycfC" => obuntu_sui_text_selectable: empty_init,
    "_$s7SwiftUI9FormStylePA2A07GroupedcD0VRszrlE7groupedAEvgZ" => obuntu_sui_form_grouped: empty_init,
    "_$s7SwiftUI23CoordinateSpaceProtocolPA2A05LocalcD0VRszrlE5localAEvgZ" => obuntu_sui_cs_local: empty_init,
    "_$s7SwiftUI23CoordinateSpaceProtocolPA2A06GlobalcD0VRszrlE6globalAEvgZ" => obuntu_sui_cs_global: empty_init,
    "_$s7SwiftUI12VerticalEdgeO3SetV3allAEvgZ" => obuntu_sui_vedge_all: safe_area_all,
    "_$s7SwiftUI14SymbolVariantsV6circleACvgZ" => obuntu_sui_symvar_circle: zero_word_indirect,
    "_$s7SwiftUI14SymbolVariantsV4fillACvgZ" => obuntu_sui_symvar_fill_z: zero_word_indirect,
    "_$s7SwiftUI14SymbolVariantsV4fillACvg" => obuntu_sui_symvar_fill: zero_word_indirect,
    "_$s7SwiftUI19AccessibilityTraitsV13isSearchFieldACvgZ" => obuntu_sui_ax_search: zero_word_indirect,
    "_$s7SwiftUI19AccessibilityTraitsV17updatesFrequentlyACvgZ" => obuntu_sui_ax_updates: zero_word_indirect,
    "_$s7SwiftUI19AccessibilityTraitsV8isHeaderACvgZ" => obuntu_sui_ax_header: zero_word_indirect,
    "_$s7SwiftUI26AccessibilityChildBehaviorV7combineACvgZ" => obuntu_sui_ax_combine: zero_byte_indirect,
    "_$s7SwiftUI20TableColumnAlignmentV8trailingACvgZ" => obuntu_sui_tbl_col_trailing: zero_byte_indirect,
    "_$s7SwiftUI12ButtonSizingV8flexibleACvgZ" => obuntu_sui_btn_sizing_flex: zero_byte_indirect,
    "_$s7SwiftUI15LayoutDirectionO2eeoiySbAC_ACtFZ" => obuntu_sui_layout_dir_eq: enum_ptr_eq,
    // Gestures, Drag/Drop, GeometryProxy
    "_$s7SwiftUI11DragGestureV15minimumDistance15coordinateSpaceAC12CoreGraphics7CGFloatV_xtcAA010CoordinateH8ProtocolRzlufC" => obuntu_sui_drag_gesture_init: drag_gesture_init,
    "_$s7SwiftUI11DragGestureV5ValueV11translationSo6CGSizeVvg" => obuntu_sui_drag_val_trans: ret_zero_f64_2,
    "_$s7SwiftUI7GesturePAAE7onEndedyAA01_eC0VyxGy5ValueQzcF" => obuntu_sui_gesture_ended: gesture_wrap_copy,
    "_$s7SwiftUI7GesturePAASQ5ValueRpzrlE9onChangedyAA01_fC0VyxGyAEcF" => obuntu_sui_gesture_changed: gesture_wrap_copy,
    "_$s7SwiftUI11DragSessionV5phaseAC5PhaseOvg" => obuntu_sui_drag_sess_phase: zero_byte_indirect,
    "_$s7SwiftUI11DropSessionV4sizeSo6CGSizeVvg" => obuntu_sui_drop_sess_size: ret_zero_f64_2,
    "_$s7SwiftUI11DropSessionV5phaseAC5PhaseOvg" => obuntu_sui_drop_sess_phase: zero_byte_indirect,
    "_$s7SwiftUI11DropSessionV8locationSo7CGPointVvg" => obuntu_sui_drop_sess_loc: ret_zero_f64_2,
    "_$s7SwiftUI8DropInfoV18hasItemsConforming2toSbSay22UniformTypeIdentifiers6UTTypeVG_tF" => obuntu_sui_drop_info_has: ret_zero_u64,
    "_$s7SwiftUI8DropInfoV8locationSo7CGPointVvg" => obuntu_sui_drop_info_loc: ret_zero_f64_2,
    "_$s7SwiftUI12DropProposalV9operationAcA0C9OperationO_tcfC" => obuntu_sui_drop_proposal: zero_word_indirect,
    "_$s7SwiftUI12DropDelegatePAAE10dropExited4infoyAA0C4InfoV_tF" => obuntu_sui_drop_del_exit: noop_misc,
    "_$s7SwiftUI17DragConfigurationV19OperationsWithinAppV9allowCopy0H4Move0H6DeleteAESb_S2btcfC" => obuntu_sui_drag_cfg_in: zero_u32_indirect,
    "_$s7SwiftUI17DragConfigurationV20OperationsOutsideAppV9allowCopy0H4Move0H6DeleteAESb_S2btcfC" => obuntu_sui_drag_cfg_out: zero_u32_indirect,
    "_$s7SwiftUI17DragConfigurationV19operationsWithinApp0e7OutsideG0A2C010OperationsfG0V_AC0ihG0VtcfC" => obuntu_sui_drag_cfg_init: zero_word_indirect,
    "_$s7SwiftUI13GeometryProxyV4sizeSo6CGSizeVvg" => obuntu_sui_geom_size: geom_proxy_size,
    "_$s7SwiftUI13GeometryProxyV5frame2inSo6CGRectVx_tAA23CoordinateSpaceProtocolRzlF" => obuntu_sui_geom_frame: geom_proxy_frame,
    // Keys, Shortcuts, Modifiers, Triggers, Accessibility, Animations, Styles
    "_$s7SwiftUI13KeyEquivalentV4homeACvgZ" => obuntu_sui_key_home: key_home,
    "_$s7SwiftUI13KeyEquivalentV3endACvgZ" => obuntu_sui_key_end: key_end,
    "_$s7SwiftUI13KeyEquivalentV6pageUpACvgZ" => obuntu_sui_key_pgup: key_page_up,
    "_$s7SwiftUI13KeyEquivalentV8pageDownACvgZ" => obuntu_sui_key_pgdn: key_page_down,
    "_$s7SwiftUI13KeyEquivalentV13deleteForwardACvgZ" => obuntu_sui_key_delfwd: key_delete_forward,
    "_$s7SwiftUI13KeyEquivalentVyACSJcfC" => obuntu_sui_keyeq_char: identity2,
    "_$s7SwiftUI14EventModifiersV10numericPadACvgZ" => obuntu_sui_mod_numpad: modifiers_numeric_pad,
    "_$s7SwiftUI14EventModifiersV8capsLockACvgZ" => obuntu_sui_mod_capslock: modifiers_caps_lock,
    "_$s7SwiftUI16KeyboardShortcutV12LocalizationV6customAEvgZ" => obuntu_sui_sc_loc_custom: zero_byte_indirect,
    "_$s7SwiftUI16KeyboardShortcutV_9modifiers12localizationAcA13KeyEquivalentV_AA14EventModifiersVAC12LocalizationVtcfC" => obuntu_sui_sc_init3: shortcut_init,
    "_$s7SwiftUI14SubmitTriggersV4textACvgZ" => obuntu_sui_submit_text: zero_u32_indirect,
    "_$s7SwiftUI19SymbolRenderingModeV10multicolorACvgZ" => obuntu_sui_sym_multicolor: zero_byte_indirect,
    "_$s7SwiftUI22ContentMarginPlacementV16scrollIndicatorsACvgZ" => obuntu_sui_cm_scroll: zero_byte_indirect,
    "_$s7SwiftUI23AccessibilityActionKindV7defaultACvgZ" => obuntu_sui_ax_action_def: zero_word_indirect,
    "_$s7SwiftUI19AccessibilityTraitsV10isSelectedACvgZ" => obuntu_sui_ax_selected: zero_word_indirect,
    "_$s7SwiftUI19AccessibilityTraitsV8isButtonACvgZ" => obuntu_sui_ax_button: zero_word_indirect,
    "_$s7SwiftUI26AccessibilityChildBehaviorV6ignoreACvgZ" => obuntu_sui_ax_ignore: zero_byte_indirect,
    "_$s7SwiftUI27AnimationCompletionCriteriaV7removedACvgZ" => obuntu_sui_anim_crit_rem: zero_byte_indirect,
    "_$s7SwiftUI9AnimationV5speedyACSdF" => obuntu_sui_anim_speed: animation_delay,
    "_$s7SwiftUI13withAnimation_18completionCriteria_0E0xAA0D0VSg_AA0d10CompletionF0VxyKXEyyctKlF" => obuntu_sui_with_anim_comp: with_animation_completion,
    "_$s7SwiftUI11TransactionV9animationAA9AnimationVSgvs" => obuntu_sui_tx_anim_set: noop_misc,
    "_$s7SwiftUI18IdentityTransitionVACycfC" => obuntu_sui_id_trans_init: empty_init,
    "_$s7SwiftUI14PlainListStyleVACycfC" => obuntu_sui_plain_list_style: empty_init,
    "_$s7SwiftUI27RoundedBorderTextFieldStyleVACycfC" => obuntu_sui_rb_tf_style: empty_init,
    "_$s7SwiftUI28BorderedProminentButtonStyleVACycfC" => obuntu_sui_bp_btn_style: empty_init,
    "_$s7SwiftUI8MaterialV4thinACvgZ" => obuntu_sui_material_thin2: material_thin,
    "_$s7SwiftUI8MaterialV10ultraThickACvgZ" => obuntu_sui_material_uthick: material_bar,
    "_$s7SwiftUI8KeyPressV6PhasesV4downAEvgZ" => obuntu_sui_kp_down: ret_one_u64,
    "_$s7SwiftUI8KeyPressV6PhasesV6repeatAEvgZ" => obuntu_sui_kp_repeat: ret_one_u64,
    "_$s7SwiftUI15ScrollViewProxyV8scrollTo_6anchoryx_AA9UnitPointVSgtSHRzlF" => obuntu_sui_svp_scroll: noop_misc,
    "_$s7SwiftUI19HorizontalAlignmentVyAcA0D2ID_pXpcfC" => obuntu_sui_halign_init: ret_zero_u64,
    "_$s7SwiftUI11AlignmentIDPAAE16_combineExplicit10childValue_4intoy12CoreGraphics7CGFloatV_SiAISgztFZ" => obuntu_sui_align_combine: noop_misc,
    "_$s7SwiftUI14ViewDimensionsVy12CoreGraphics7CGFloatVAA19HorizontalAlignmentVcig" => obuntu_sui_vdim_halign: ret_zero_f64_1,
    "_$s7SwiftUI14_TaskModifier2V4name18executorPreference8priority6actionACSS_Sch_pSgScPyyYaYAcntcfC" => obuntu_sui_task_mod2: zero_word_indirect,
    "_$s7SwiftUI18_TaskValueModifierV5value8priority6actionACyxGx_ScPyyYaYbctcfC" => obuntu_sui_task_val_mod: zero_word_indirect,
    "_$s7SwiftUI19_TaskValueModifier2V2id4name18executorPreference8priority6actionACyxGx_SSSch_pSgScPyyYaYAcntcfC" => obuntu_sui_task_val_mod2: zero_word_indirect,
    "_$s7SwiftUI23_GeometryActionModifierV5value6actionACyxGxAA0C5ProxyVc_yxctcfC" => obuntu_sui_geom_act_mod: zero_word_indirect,
    "_$s7SwiftUI26NSViewRepresentableContextV11environmentAA17EnvironmentValuesVvg" => obuntu_sui_nsvr_ctx_env: nsvr_ctx_env,
    // Protocol extension defaults
    "_$s7SwiftUI4ViewPAAE05_makeC04view6inputsAA01_C7OutputsVAA11_GraphValueVyxG_AA01_C6InputsVtFZ" => obuntu_sui_view_make: zero_word_indirect,
    "_$s7SwiftUI4ViewPAAE05_makeC4List4view6inputsAA01_cE7OutputsVAA11_GraphValueVyxG_AA01_cE6InputsVtFZ" => obuntu_sui_view_makelist: zero_word_indirect,
    "_$s7SwiftUI4ViewPAAE14_viewListCount6inputsSiSgAA01_ceF6InputsV_tFZ" => obuntu_sui_view_listcnt: ret_nil_int,
    "_$s7SwiftUI12ViewModifierPAAE05_makeC08modifier6inputs4bodyAA01_C7OutputsVAA11_GraphValueVyxG_AA01_C6InputsVAiA01_J0V_ANtctFZ" => obuntu_sui_vm_make: zero_word_indirect,
    "_$s7SwiftUI12ViewModifierPAAE05_makeC4List8modifier6inputs4bodyAA01_cF7OutputsVAA11_GraphValueVyxG_AA01_cF6InputsVAiA01_K0V_ANtctFZ" => obuntu_sui_vm_makelist: zero_word_indirect,
    "_$s7SwiftUI12ViewModifierPAAE14_viewListCount6inputs4bodySiSgAA01_cfG6InputsV_AgIXEtFZ" => obuntu_sui_vm_listcnt: ret_nil_int,
    "_$s7SwiftUI13PreferenceKeyPAAE17_isReadableByHostSbvgZ" => obuntu_sui_pk_readable: ret_zero_u64,
    "_$s7SwiftUI13PreferenceKeyPAAE22_includesRemovedValuesSbvgZ" => obuntu_sui_pk_removed: ret_zero_u64,
    "_$s7SwiftUI13PreferenceKeyPAASQ5ValueRpzrlE22_preferenceValuesEqualySbAE_AEtFZ" => obuntu_sui_pk_eq: ret_zero_u64,
    "_$s7SwiftUI14EnvironmentKeyPAAE12_valuesEqualySb5ValueQz_AFtFZ" => obuntu_sui_ek_eq1: ret_zero_u64,
    "_$s7SwiftUI14EnvironmentKeyPAASQ5ValueRpzrlE12_valuesEqualySbAE_AEtFZ" => obuntu_sui_ek_eq2: ret_zero_u64,
    "_$s7SwiftUI15DynamicPropertyPAAE05_makeD02in9container11fieldOffset6inputsyAA01_cD6BufferVz_AA11_GraphValueVyqd__GSiAA01_L6InputsVztlFZ" => obuntu_sui_dp_make: noop_misc,
    "_$s7SwiftUI15DynamicPropertyPAAE18_propertyBehaviorss6UInt32VvgZ" => obuntu_sui_dp_behav: ret_zero_u64,
    "_$s7SwiftUI15DynamicPropertyPAAE20_propertyStorageSizeSiSgvgZ" => obuntu_sui_dp_size: ret_nil_int,
    "_$s7SwiftUI15DynamicPropertyPAAE6updateyyF" => obuntu_sui_dp_update: noop_misc,
    "_$s7SwiftUI19NSViewRepresentablePAAE14_layoutOptionsyAA013_PlatformViewd6LayoutF0V0C4TypeQzFZ" => obuntu_sui_nsvr_lo: ret_zero_u64,
    "_$s7SwiftUI19NSViewRepresentablePAAE19_identifiedViewTree2inAA011_IdentifiedfG0O0C4TypeQz_tF" => obuntu_sui_nsvr_ivt: zero_word_indirect,
    "_$s7SwiftUI19NSViewRepresentablePAAE21_overrideLayoutTraits_3foryAA01_fG0Vz_0C4TypeQztF" => obuntu_sui_nsvr_olt: noop_misc,
    "_$s7SwiftUI19NSViewRepresentablePAAE21_overrideSizeThatFits_2in6nsViewySo6CGSizeVz_AA09_ProposedF0V0C4TypeQztF" => obuntu_sui_nsvr_ostf: noop_misc,
    "_$s7SwiftUI19NSViewRepresentablePAAE24_modifyBridgedViewInputsyyAA01_gH0VzFZ" => obuntu_sui_nsvr_mbi: noop_misc,
    "_$s7SwiftUI19NSViewRepresentablePAAE35_invalidatesSizeOnConstraintChangesSbvgZ" => obuntu_sui_nsvr_inv: ret_zero_u64,
    // Symbols
    "_$s7Symbols19ReplaceSymbolEffectVACycfC" => obuntu_sui_sym_rep_init: zero_word_indirect,
    "_$s7Symbols19ReplaceSymbolEffectV5offUpACvg" => obuntu_sui_sym_rep_offup: zero_word_indirect,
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
    ("_$s7SwiftUI13DropOperationO6deleteyA2CmFWC", 3),
    ("_$s7SwiftUI15CoordinateSpaceO6globalyA2CmFWC", 0),
    ("_$s7SwiftUI15CoordinateSpaceO5localyA2CmFWC", 1),
    ("_$s7SwiftUI15CoordinateSpaceO5namedyACs11AnyHashableVcACmFWC", 2),
    // ScenePhase: 0=background, 1=inactive, 2=active (matches env_values.rs default 2)
    ("_$s7SwiftUI10ScenePhaseO10backgroundyA2CmFWC", 0),
    ("_$s7SwiftUI10ScenePhaseO8inactiveyA2CmFWC", 1),
    ("_$s7SwiftUI10ScenePhaseO6activeyA2CmFWC", 2),
    // Prominence
    ("_$s7SwiftUI10ProminenceO8standardyA2CmFWC", 0),
    ("_$s7SwiftUI10ProminenceO9increasedyA2CmFWC", 1),
    // LayoutDirection
    ("_$s7SwiftUI15LayoutDirectionO11leftToRightyA2CmFWC", 0),
    ("_$s7SwiftUI15LayoutDirectionO11rightToLeftyA2CmFWC", 1),
    // ColorSchemeContrast & SidebarRowSize
    ("_$s7SwiftUI19ColorSchemeContrastO8standardyA2CmFWC", 0),
    ("_$s7SwiftUI19ColorSchemeContrastO9increasedyA2CmFWC", 1),
    ("_$s7SwiftUI14SidebarRowSizeO6mediumyA2CmFWC", 1),
    // ControlActiveState: 0=key, 1=active, 2=inactive (matches env_values.rs default 0)
    ("_$s7SwiftUI18ControlActiveStateO3keyyA2CmFWC", 0),
    ("_$s7SwiftUI18ControlActiveStateO6activeyA2CmFWC", 1),
    ("_$s7SwiftUI18ControlActiveStateO8inactiveyA2CmFWC", 2),
    // UserInterfaceSizeClass: 0=compact, 1=regular (matches env_values.rs default 1)
    ("_$s7SwiftUI22UserInterfaceSizeClassO7compactyA2CmFWC", 0),
    ("_$s7SwiftUI22UserInterfaceSizeClassO7regularyA2CmFWC", 1),
    // DynamicTypeSize: xSmall=0, small=1, medium=2, large=3, xLarge=4, xxLarge=5, xxxLarge=6, accessibility1..5=7..11
    ("_$s7SwiftUI15DynamicTypeSizeO6xSmallyA2CmFWC", 0),
    ("_$s7SwiftUI15DynamicTypeSizeO5smallyA2CmFWC", 1),
    ("_$s7SwiftUI15DynamicTypeSizeO6mediumyA2CmFWC", 2),
    ("_$s7SwiftUI15DynamicTypeSizeO5largeyA2CmFWC", 3),
    ("_$s7SwiftUI15DynamicTypeSizeO6xLargeyA2CmFWC", 4),
    ("_$s7SwiftUI15DynamicTypeSizeO7xxLargeyA2CmFWC", 5),
    ("_$s7SwiftUI15DynamicTypeSizeO8xxxLargeyA2CmFWC", 6),
    ("_$s7SwiftUI15DynamicTypeSizeO14accessibility1yA2CmFWC", 7),
    ("_$s7SwiftUI15DynamicTypeSizeO14accessibility2yA2CmFWC", 8),
    ("_$s7SwiftUI15DynamicTypeSizeO14accessibility3yA2CmFWC", 9),
    ("_$s7SwiftUI15DynamicTypeSizeO14accessibility4yA2CmFWC", 10),
    ("_$s7SwiftUI15DynamicTypeSizeO14accessibility5yA2CmFWC", 11),
    // AccessibilityAdjustmentDirection
    ("_$s7SwiftUI32AccessibilityAdjustmentDirectionO9incrementyA2CmFWC", 0),
    ("_$s7SwiftUI32AccessibilityAdjustmentDirectionO9decrementyA2CmFWC", 1),
    // PopoverAttachmentAnchor, GridItem.Size, Drag/Drop Session Phase
    ("_$s7SwiftUI23PopoverAttachmentAnchorO4rectyAcA0E0V6SourceVySo6CGRectV_GcACmFWC", 0),
    ("_$s7SwiftUI23PopoverAttachmentAnchorO5pointyAcA9UnitPointVcACmFWC", 1),
    ("_$s7SwiftUI8GridItemV4SizeO8flexibleyAE12CoreGraphics7CGFloatV_AItcAEmFWC", 1),
    ("_$s7SwiftUI11DragSessionV5PhaseO5endedyAeA13DropOperationOcAEmFWC", 0),
    ("_$s7SwiftUI11DropSessionV5PhaseO5endedyAeA0C9OperationOcAEmFWC", 0),
    ("_$s7SwiftUI11DropSessionV5PhaseO6activeyA2EmFWC", 1),
    ("_$s7SwiftUI11DropSessionV5PhaseO8enteringyA2EmFWC", 2),
];

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    register_swift_fns(syms);
    for &(sym, tag) in CASES {
        syms.insert(sym, Box::leak(Box::new(tag)) as *const u32 as usize);
    }
    obuntu_abi_swift::set_algebra::register_option_set(syms, "7SwiftUI22NSHostingSizingOptionsV");
    obuntu_abi_swift::set_algebra::register_option_set(syms, "7SwiftUI29NSHostingSceneBridgingOptionsV");
    obuntu_abi_swift::set_algebra::register_option_set(syms, "7SwiftUI16RedactionReasonsV");
    obuntu_abi_swift::set_algebra::register_option_set(syms, "7SwiftUI19AccessibilityTraitsV");
    obuntu_abi_swift::set_algebra::register_option_set(syms, "7SwiftUI20DatePickerComponentsV");
    obuntu_abi_swift::set_algebra::register_option_set(syms, "7SwiftUI21PinnedScrollableViewsV");
    obuntu_abi_swift::set_algebra::register_option_set(syms, "7SwiftUI8KeyPressV6PhasesV");
    if let Some(sq) = obuntu_abi_swift::metadata::lookup_known_protocol("SQ") {
        for &(mangled, conf_sym) in &[
            ("7SwiftUI10ScenePhaseO", "_$s7SwiftUI10ScenePhaseOSQAAMc"),
            ("7SwiftUI11ColorSchemeO", "_$s7SwiftUI11ColorSchemeOSQAAMc"),
            ("7SwiftUI12VerticalEdgeO", "_$s7SwiftUI12VerticalEdgeOSQAAMc"),
            ("7SwiftUI15DynamicTypeSizeO", "_$s7SwiftUI15DynamicTypeSizeOSQAAMc"),
            ("7SwiftUI15LayoutDirectionO", "_$s7SwiftUI15LayoutDirectionOSQAAMc"),
            ("7SwiftUI18ControlActiveStateO", "_$s7SwiftUI18ControlActiveStateOSQAAMc"),
            ("7SwiftUI22UserInterfaceSizeClassO", "_$s7SwiftUI22UserInterfaceSizeClassOSQAAMc"),
        ] {
            let mn_sym = format!("_$s{mangled}Mn");
            if let Some(&desc) = syms.get(mn_sym.as_str()) {
                let eq_d = obuntu_abi_swift::conformance::define(desc as u64, sq as u64, None, |_| {
                    vec![(1, obuntu_abi_swift::swift_entry_addr!(obuntu_sui_enum_byte_wt_eq) as u64)]
                });
                syms.insert(conf_sym, eq_d as usize);
            }
        }
    }
    if let Some(&ns_id_desc) = syms.get("_$s7SwiftUI9NamespaceV2IDVMn") {
        let d = ns_id_desc as u64;
        if let Some(sq) = obuntu_abi_swift::metadata::lookup_known_protocol("SQ") {
            let eq_d = obuntu_abi_swift::conformance::define(d, sq as u64, None, |_| {
                vec![(1, obuntu_abi_swift::swift_entry_addr!(obuntu_sui_ns_id_wt_eq) as u64)]
            });
            syms.insert("_$s7SwiftUI9NamespaceV2IDVSQAAMc", eq_d as usize);
            if let Some(sh) = obuntu_abi_swift::metadata::lookup_known_protocol("SH") {
                let sh_d = obuntu_abi_swift::conformance::define(d, sh as u64, None, |ty| {
                    let eq_wt = obuntu_abi_swift::metadata::lookup_known_protocol("SQ")
                        .map(|p| obuntu_abi_swift::rt::conforms(ty, p as u64))
                        .unwrap_or(0);
                    vec![
                        (1, eq_wt),
                        (2, obuntu_abi_swift::swift_entry_addr!(obuntu_sui_ns_id_wt_hash_val) as u64),
                        (3, obuntu_abi_swift::swift_entry_addr!(obuntu_sui_ns_id_wt_hash_into) as u64),
                    ]
                });
                syms.insert("_$s7SwiftUI9NamespaceV2IDVSHAAMc", sh_d as usize);
            }
        }
    }
    let sym_proto = obuntu_abi_swift::metadata::alloc_protocol_descriptor("SymbolEffect", 1) as u64;
    let disappear_td = crate::types::desc("7Symbols21DisappearSymbolEffectV") as u64;
    if disappear_td >= 0x1000 {
        let mc = obuntu_abi_swift::conformance::define(disappear_td, sym_proto, None, |_| Vec::new()) as usize;
        syms.insert("_$s7Symbols21DisappearSymbolEffectVAA0cD0AAMc", mc);
    }
    let replace_td = crate::types::desc("7Symbols19ReplaceSymbolEffectV") as u64;
    if replace_td >= 0x1000 {
        let mc = obuntu_abi_swift::conformance::define(replace_td, sym_proto, None, |_| Vec::new()) as usize;
        syms.insert("_$s7Symbols19ReplaceSymbolEffectVAA0cD0AAMc", mc);
    }
    let drag_val_td = crate::types::desc("7SwiftUI11DragGestureV5ValueV") as u64;
    if drag_val_td >= 0x1000 {
        let mc = obuntu_abi_swift::conformance::define(drag_val_td, obuntu_abi_swift::rt::known_protocol("SQ"), None, |_| {
            vec![(obuntu_abi_swift::stdlib_collections::slot("_$sSQ2eeoiySbx_xtFZTq"), obuntu_abi_swift::swift_entry_addr!(obuntu_sui_layout_dir_eq) as u64)]
        }) as usize;
        syms.insert("_$s7SwiftUI11DragGestureV5ValueVSQAAMc", mc);
    }
}
