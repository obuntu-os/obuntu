//! The SwiftUI types, with Apple's layouts for the frozen ones.

use crate::types::{
    array_t, bool_t, cgfloat, closure_t, define, object_t, opt_cgfloat, opt_closure_t, pod, string_t, Layout,
};
use obuntu_abi_swift::metadata::{alloc_nominal_descriptor, make_optional_metadata};
use obuntu_abi_swift::tuple_meta::host_enum_metadata;
use std::ffi::c_void;
use std::sync::OnceLock;

pub const TEXT: &str = "7SwiftUI4TextV";
pub const COLOR: &str = "7SwiftUI5ColorV";
pub const FONT: &str = "7SwiftUI4FontV";
pub const IMAGE: &str = "7SwiftUI5ImageV";
pub const ANY_VIEW: &str = "7SwiftUI7AnyViewV";
pub const EMPTY_VIEW: &str = "7SwiftUI9EmptyViewV";
pub const SPACER: &str = "7SwiftUI6SpacerV";
pub const DIVIDER: &str = "7SwiftUI7DividerV";
pub const MODIFIED: &str = "7SwiftUI15ModifiedContentV";
pub const TUPLE_VIEW: &str = "7SwiftUI9TupleViewV";
pub const VSTACK: &str = "7SwiftUI6VStackV";
pub const HSTACK: &str = "7SwiftUI6HStackV";
pub const ZSTACK: &str = "7SwiftUI6ZStackV";
pub const GROUP: &str = "7SwiftUI5GroupV";
pub const GEOMETRY_READER: &str = "7SwiftUI14GeometryReaderV";
pub const GEOMETRY_PROXY: &str = "7SwiftUI13GeometryProxyV";
pub const CONDITIONAL: &str = "7SwiftUI19_ConditionalContentV";
pub const CONDITIONAL_STORAGE: &str = "7SwiftUI19_ConditionalContentV7StorageO";
pub const SUBSCRIPTION_VIEW: &str = "7SwiftUI16SubscriptionViewV";
pub const ID_VIEW: &str = "7SwiftUI6IDViewV";
pub const VARIADIC_TREE: &str = "7SwiftUI13_VariadicViewO4TreeV";
pub const VSTACK_LAYOUT: &str = "7SwiftUI13_VStackLayoutV";
pub const HSTACK_LAYOUT: &str = "7SwiftUI13_HStackLayoutV";
pub const ZSTACK_LAYOUT: &str = "7SwiftUI13_ZStackLayoutV";
pub const GRID: &str = "7SwiftUI4GridV";
pub const GRID_ROW: &str = "7SwiftUI7GridRowV";
pub const GRID_LAYOUT: &str = "7SwiftUI10GridLayoutV";
pub const VIEW_MODIFIER_CONTENT: &str = "7SwiftUI21_ViewModifier_ContentV";
/// The modifier type behind every runtime-implemented `View` modifier's `some View`.
pub const OB_MODIFIER: &str = "7SwiftUI11_OBModifierV";
/// The view type behind runtime-implemented views whose type apps never name.
pub const OB_VIEW: &str = "7SwiftUI7_OBViewV";

pub const PADDING: &str = "7SwiftUI14_PaddingLayoutV";
pub const FRAME: &str = "7SwiftUI12_FrameLayoutV";
pub const FLEX_FRAME: &str = "7SwiftUI16_FlexFrameLayoutV";
pub const OPACITY: &str = "7SwiftUI14_OpacityEffectV";
pub const OPACITY_STYLE: &str = "7SwiftUI18_OpacityShapeStyleV";
pub const BLEND_MODE: &str = "7SwiftUI16_BlendModeEffectV";
pub const GEOMETRY_ACTION: &str = "7SwiftUI23_GeometryActionModifierV";
pub const HOVER_REGION: &str = "7SwiftUI20_HoverRegionModifierV";
pub const OFFSET: &str = "7SwiftUI13_OffsetEffectV";
pub const SCALE: &str = "7SwiftUI12_ScaleEffectV";
pub const ROTATION: &str = "7SwiftUI15_RotationEffectV";
pub const SHADOW: &str = "7SwiftUI13_ShadowEffectV";
pub const BLUR: &str = "7SwiftUI11_BlurEffectV";
pub const POSITION: &str = "7SwiftUI15_PositionLayoutV";
pub const FIXED_SIZE: &str = "7SwiftUI16_FixedSizeLayoutV";
pub const ASPECT_RATIO: &str = "7SwiftUI18_AspectRatioLayoutV";
pub const HIDDEN: &str = "7SwiftUI15_HiddenModifierV";
pub const HIT_TESTING: &str = "7SwiftUI25_AllowsHitTestingModifierV";
pub const APPEARANCE_ACTION: &str = "7SwiftUI25_AppearanceActionModifierV";
pub const BACKGROUND: &str = "7SwiftUI19_BackgroundModifierV";
pub const OVERLAY: &str = "7SwiftUI16_OverlayModifierV";
pub const SHAPE_VIEW: &str = "7SwiftUI10_ShapeViewV";
pub const CLIP: &str = "7SwiftUI11_ClipEffectV";
pub const ENV_WRITER: &str = "7SwiftUI30_EnvironmentKeyWritingModifierV";
pub const ENV_TRANSFORM: &str = "7SwiftUI32_EnvironmentKeyTransformModifierV";
pub const BACKGROUND_STYLE: &str = "7SwiftUI24_BackgroundStyleModifierV";
pub const FOREGROUND_STYLE: &str = "7SwiftUI24_ForegroundStyleModifierV";
pub const CONTENT_SHAPE: &str = "7SwiftUI21_ContentShapeModifierV";
pub const MASK: &str = "7SwiftUI11_MaskEffectV";
pub const MASK_ALIGNMENT: &str = "7SwiftUI20_MaskAlignmentEffectV";
pub const ANIMATION_MODIFIER: &str = "7SwiftUI18_AnimationModifierV";
pub const VALUE_ACTION: &str = "7SwiftUI20_ValueActionModifierV";
pub const TRAIT_WRITER: &str = "7SwiftUI21_TraitWritingModifierV";
pub const LAYOUT_PRIORITY_KEY: &str = "7SwiftUI22LayoutPriorityTraitKeyV";
pub const Z_INDEX_KEY: &str = "7SwiftUI14ZIndexTraitKeyV";
pub const LIST_ROW_INSETS_KEY: &str = "7SwiftUI21ListRowInsetsTraitKeyV";
pub const TRANSITION_KEY: &str = "7SwiftUI18TransitionTraitKeyV";
pub const IS_SELECTION_ENABLED_KEY: &str = "7SwiftUI26IsSelectionEnabledTraitKeyV";
pub const COMPOSITING_GROUP: &str = "7SwiftUI23_CompositingGroupEffectV";
pub const SAFE_AREA_IGNORING: &str = "7SwiftUI30_SafeAreaRegionsIgnoringLayoutV";
pub const TRANSACTION_MODIFIER: &str = "7SwiftUI20_TransactionModifierV";

pub const CONTRAST: &str = "7SwiftUI15_ContrastEffectV";
pub const BRIGHTNESS: &str = "7SwiftUI17_BrightnessEffectV";
pub const SATURATION: &str = "7SwiftUI17_SaturationEffectV";
pub const GRAYSCALE: &str = "7SwiftUI16_GrayscaleEffectV";
pub const HUE_ROTATION: &str = "7SwiftUI18_HueRotationEffectV";
pub const COLOR_INVERT: &str = "7SwiftUI18_ColorInvertEffectV";
pub const COLOR_MULTIPLY: &str = "7SwiftUI20_ColorMultiplyEffectV";
pub const FILL_VIEW: &str = "7SwiftUI13FillShapeViewV";
pub const STROKE_VIEW: &str = "7SwiftUI15StrokeShapeViewV";
pub const STROKE_STYLE: &str = "7SwiftUI11StrokeStyleV";
pub const STROKED_SHAPE: &str = "7SwiftUI13_StrokedShapeV";
pub const STROKE_BORDER_VIEW: &str = "7SwiftUI21StrokeBorderShapeViewV";
pub const RECTANGLE: &str = "7SwiftUI9RectangleV";
pub const ROUNDED_RECTANGLE: &str = "7SwiftUI16RoundedRectangleV";
pub const CIRCLE: &str = "7SwiftUI6CircleV";
pub const ELLIPSE: &str = "7SwiftUI7EllipseV";
pub const CAPSULE: &str = "7SwiftUI7CapsuleV";
pub const RECTANGLE_INSET: &str = "7SwiftUI9RectangleV6_InsetV";
pub const ROUNDED_RECTANGLE_INSET: &str = "7SwiftUI16RoundedRectangleV6_InsetV";
pub const CIRCLE_INSET: &str = "7SwiftUI6CircleV6_InsetV";
pub const ELLIPSE_INSET: &str = "7SwiftUI7EllipseV6_InsetV";
pub const CAPSULE_INSET: &str = "7SwiftUI7CapsuleV6_InsetV";
pub const UNEVEN_ROUNDED_RECTANGLE_INSET: &str = "7SwiftUI22UnevenRoundedRectangleV6_InsetV";

pub const EDGE_INSETS: &str = "7SwiftUI10EdgeInsetsV";
pub const ALIGNMENT: &str = "7SwiftUI9AlignmentV";
pub const H_ALIGNMENT: &str = "7SwiftUI19HorizontalAlignmentV";
pub const V_ALIGNMENT: &str = "7SwiftUI17VerticalAlignmentV";

/// Resilient views and helper types whose values are one runtime-object reference.
const OBJECT_TYPES: &[(&str, &str, usize)] = &[
    (COLOR, "Color", 0),
    (FONT, "Font", 0),
    (IMAGE, "Image", 0),
    (ANY_VIEW, "AnyView", 0),
    (OB_MODIFIER, "_OBModifier", 0),
    (OB_VIEW, "_OBView", 0),
    (DIVIDER, "Divider", 0),
    ("7SwiftUI8AnyShapeV", "AnyShape", 0),
    ("7SwiftUI13AnyShapeStyleV", "AnyShapeStyle", 0),
    ("7SwiftUI9AnimationV", "Animation", 0),
    ("7SwiftUI11TransactionV", "Transaction", 0),
    ("7SwiftUI9AnyLayoutV", "AnyLayout", 0),
    ("7SwiftUI17EnvironmentValuesV", "EnvironmentValues", 0),
    ("7SwiftUI18LocalizedStringKeyV0D13InterpolationV", "StringInterpolation", 0),
    ("7SwiftUI16KeyboardShortcutV", "KeyboardShortcut", 0),
    ("7SwiftUI13KeyEquivalentV", "KeyEquivalent", 0),
    ("7SwiftUI13OpenURLActionV", "OpenURLAction", 0),
    ("7SwiftUI13DismissActionV", "DismissAction", 0),
    ("7SwiftUI6ButtonV", "Button", 1),
    ("7SwiftUI6ToggleV", "Toggle", 1),
    ("7SwiftUI9TextFieldV", "TextField", 1),
    ("7SwiftUI11SecureFieldV", "SecureField", 1),
    ("7SwiftUI4LinkV", "Link", 1),
    ("7SwiftUI12ProgressViewV", "ProgressView", 2),
    ("7SwiftUI10ScrollViewV", "ScrollView", 1),
    ("7SwiftUI4ListV", "List", 2),
    ("7SwiftUI4FormV", "Form", 1),
    ("7SwiftUI7ForEachV", "ForEach", 3),
    ("7SwiftUI5LabelV", "Label", 2),
    ("7SwiftUI10LazyVStackV", "LazyVStack", 1),
    ("7SwiftUI10LazyHStackV", "LazyHStack", 1),
    ("7SwiftUI14LabeledContentV", "LabeledContent", 2),
    ("7SwiftUI15DisclosureGroupV", "DisclosureGroup", 2),
    ("7SwiftUI6PickerV", "Picker", 3),
    ("7SwiftUI4MenuV", "Menu", 2),
    ("7SwiftUI10TextEditorV", "TextEditor", 0),
    ("7SwiftUI13AnyTransitionV", "AnyTransition", 0),
    ("7SwiftUI6AnchorV6SourceV", "Source", 1),
    ("7SwiftUI22ContentUnavailableViewV", "ContentUnavailableView", 3),
];

/// Resilient SwiftUI types that are not backed by a `boxes::new_box` heap object
/// (constructed inline by apps or passed through opaque modifiers): plain 8-byte POD
/// storage avoids calling `swift_retain`/`swift_release` on non-pointer bit patterns.
const POD_RESILIENT_TYPES: &[(&str, &str, usize)] = &[
    ("7SwiftUI14ScrollPositionV", "ScrollPosition", 0),
    ("7SwiftUI16ResetFocusActionV", "ResetFocusAction", 0),
    ("7SwiftUI17ContentTransitionV", "ContentTransition", 0),
    ("7SwiftUI18DefaultButtonLabelV", "DefaultButtonLabel", 0),
    ("7SwiftUI21DefaultShareLinkLabelV", "DefaultShareLinkLabel", 0),
    ("7SwiftUI6AnchorV", "Anchor", 1),
    ("7SwiftUI10TapGestureV", "TapGesture", 0),
    ("7SwiftUI11DragGestureV", "DragGesture", 0),
    ("7SwiftUI11DragGestureV5ValueV", "Value", 0),
    ("7SwiftUI11DropSessionV05LocalD0V", "LocalDropSession", 0),
    ("7SwiftUI12DropProposalV", "DropProposal", 0),
    ("7SwiftUI11ViewSpacingV", "ViewSpacing", 0),
    ("7SwiftUI13LayoutSubviewV", "LayoutSubview", 0),
    ("7SwiftUI14LayoutSubviewsV", "LayoutSubviews", 0),
    ("7SwiftUI15ScrollViewProxyV", "ScrollViewProxy", 0),
    ("7SwiftUI17DragConfigurationV", "DragConfiguration", 0),
    ("7SwiftUI24OnInsertTableRowModifierV", "OnInsertTableRowModifier", 0),
    ("7SwiftUI24PeriodicTimelineScheduleV", "PeriodicTimelineSchedule", 0),
    ("7SwiftUI29FileDocumentReadConfigurationV", "FileDocumentReadConfiguration", 0),
    ("7SwiftUI4TextV9DateStyleV", "DateStyle", 0),
    ("7SwiftUI4TextV9LineStyleV", "LineStyle", 0),
    ("7SwiftUI5GlassV", "Glass", 0),
    ("7SwiftUI8HelpLinkV", "HelpLink", 0),
    ("7SwiftUI10SliderTickV", "SliderTick", 1),
    ("7SwiftUI10VSplitViewV", "VSplitView", 1),
    ("7SwiftUI11ColorPickerV", "ColorPicker", 1),
    ("7SwiftUI11_LayoutRootV", "_LayoutRoot", 1),
    ("7SwiftUI12ControlGroupV", "ControlGroup", 1),
    ("7SwiftUI13_EndedGestureV", "_EndedGesture", 1),
    ("7SwiftUI15_ChangedGestureV", "_ChangedGesture", 1),
    ("7SwiftUI16ScrollViewReaderV", "ScrollViewReader", 1),
    ("7SwiftUI16TagValueTraitKeyV", "TagValueTraitKey", 1),
    ("7SwiftUI17_ShadowShapeStyleV", "_ShadowShapeStyle", 1),
    ("7SwiftUI19TableForEachContentV", "TableForEachContent", 1),
    ("7SwiftUI20EmptyTableRowContentV", "EmptyTableRowContent", 1),
    ("7SwiftUI22_MatchedGeometryEffectV", "_MatchedGeometryEffect", 1),
    ("7SwiftUI24_TagTraitWritingModifierV", "_TagTraitWritingModifier", 1),
    ("7SwiftUI25_PreferenceActionModifierV", "_PreferenceActionModifier", 1),
    ("7SwiftUI26_PreferenceWritingModifierV", "_PreferenceWritingModifier", 1),
    ("7SwiftUI28NSApplicationDelegateAdaptorV", "NSApplicationDelegateAdaptor", 1),
    ("7SwiftUI30HierarchicalShapeStyleModifierV", "HierarchicalShapeStyleModifier", 1),
    ("7SwiftUI7StepperV", "Stepper", 1),
    ("7SwiftUI8TableRowV", "TableRow", 1),
    ("7SwiftUI12MenuBarExtraV", "MenuBarExtra", 2),
    ("7SwiftUI12TimelineViewV", "TimelineView", 2),
    ("7SwiftUI12TimelineViewV7ContextV", "Context", 2),
    ("7SwiftUI16_TupleTabContentV", "_TupleTabContent", 2),
    ("7SwiftUI17TabContentBuilderV0D0V", "Content", 2),
    ("7SwiftUI21TableHeaderRowContentV", "TableHeaderRowContent", 2),
    ("7SwiftUI24_BackgroundShapeModifierV", "_BackgroundShapeModifier", 2),
    ("7SwiftUI34_InsettableBackgroundShapeModifierV", "_InsettableBackgroundShapeModifier", 2),
    ("7SwiftUI6SliderV", "Slider", 2),
    ("7SwiftUI7TabViewV", "TabView", 2),
    ("7SwiftUI8GroupBoxV", "GroupBox", 2),
    ("7SwiftUI19NavigationSplitViewV", "NavigationSplitView", 3),
    ("7SwiftUI23TupleTableColumnContentV", "TupleTableColumnContent", 3),
    ("7SwiftUI24SliderTickContentForEachV", "SliderTickContentForEach", 3),
    ("7SwiftUI3TabV", "Tab", 3),
    ("7SwiftUI5TableV", "Table", 3),
    ("7SwiftUI7SectionV", "Section", 3),
    ("7SwiftUI11TableColumnV", "TableColumn", 4),
    ("7SwiftUI9ShareLinkV", "ShareLink", 4),
    ("7SwiftUI12OutlineGroupV", "OutlineGroup", 5),
];

fn edge_insets_t() -> usize {
    crate::types::meta(EDGE_INSETS)
}

fn alignment_t() -> usize {
    crate::types::meta(ALIGNMENT)
}

fn color_t() -> usize {
    crate::types::meta(COLOR)
}

/// `Text.Storage`: `verbatim(String)` or `anyTextStorage(AnyTextStorage)`, tag byte at 16.
fn text_storage_t() -> usize {
    static M: OnceLock<usize> = OnceLock::new();
    *M.get_or_init(|| {
        let desc = alloc_nominal_descriptor(0x52, "Storage") as *const c_void;
        host_enum_metadata(desc, &[], &[string_t(), object_t()], 0) as usize
    })
}

pub fn define_all() {
    // Geometry and plain values first: other layouts are built from them.
    define(EDGE_INSETS, "EdgeInsets", Layout::Pod(32, 8, 0));
    define(H_ALIGNMENT, "HorizontalAlignment", Layout::Pod(8, 8, 0));
    define(V_ALIGNMENT, "VerticalAlignment", Layout::Pod(8, 8, 0));
    define(ALIGNMENT, "Alignment", Layout::Pod(16, 8, 0));
    define("7SwiftUI9UnitPointV", "UnitPoint", Layout::Pod(16, 8, 0));
    define("7SwiftUI5AngleV", "Angle", Layout::Pod(8, 8, 0));
    define("7SwiftUI4FontV6WeightV", "Weight", Layout::Pod(8, 8, 0));
    define("7SwiftUI11ContentModeO", "ContentMode", Layout::Cases(2));
    define("7SwiftUI12VerticalEdgeO", "VerticalEdge", Layout::Cases(2));
    define("7SwiftUI4EdgeO", "Edge", Layout::Cases(4));
    define("7SwiftUI11ColorSchemeO", "ColorScheme", Layout::Cases(2));
    define("7SwiftUI11ControlSizeO", "ControlSize", Layout::Cases(6));
    define("7SwiftUI18RoundedCornerStyleO", "RoundedCornerStyle", Layout::Cases(2));
    define("7SwiftUI9NamespaceV2IDV", "ID", Layout::Pod(8, 8, 0));
    define("7SwiftUI20RectangleCornerRadiiV", "RectangleCornerRadii", Layout::Pod(32, 8, 0));
    define("7SwiftUI19EmptyAnimatableDataV", "EmptyAnimatableData", Layout::Pod(0, 1, 0));
    define("7SwiftUI9FillStyleV", "FillStyle", Layout::Pod(2, 1, 0));
    define("7SwiftUI4TextV4CaseO", "Case", Layout::Cases(2));
    define("7SwiftUI13AnyTransitionV", "AnyTransition", Layout::Object);
    define(LAYOUT_PRIORITY_KEY, "LayoutPriorityTraitKey", Layout::Pod(0, 1, 0));
    define(Z_INDEX_KEY, "ZIndexTraitKey", Layout::Pod(0, 1, 0));
    define(LIST_ROW_INSETS_KEY, "ListRowInsetsTraitKey", Layout::Pod(0, 1, 0));
    define(TRANSITION_KEY, "TransitionTraitKey", Layout::Pod(0, 1, 0));
    define(IS_SELECTION_ENABLED_KEY, "IsSelectionEnabledTraitKey", Layout::Pod(0, 1, 0));

    for &(mangled, name, cases) in crate::values::RESILIENT_ENUMS {
        define(mangled, name, Layout::Cases(cases));
    }
    for &(mangled, name, params) in OBJECT_TYPES {
        if params == 0 {
            define(mangled, name, Layout::Object);
        } else {
            define(mangled, name, Layout::Generic(params, |_| vec![object_t()]));
        }
    }
    for &(mangled, name, params) in POD_RESILIENT_TYPES {
        if params == 0 {
            define(mangled, name, Layout::Pod(8, 8, 0));
        } else {
            define(mangled, name, Layout::Generic(params, |_| vec![pod(8, 8)]));
        }
    }

    define(TEXT, "Text", Layout::Fields(|| vec![text_storage_t(), array_t()]));
    define(EMPTY_VIEW, "EmptyView", Layout::Pod(0, 1, 0));
    define(GEOMETRY_PROXY, "GeometryProxy", Layout::Pod(32, 8, 0));
    define(GEOMETRY_READER, "GeometryReader", Layout::Generic(1, |_| vec![closure_t()]));
    define("7SwiftUI10ButtonRoleV", "ButtonRole", Layout::Pod(1, 1, 0));
    define(SPACER, "Spacer", Layout::Fields(|| vec![opt_cgfloat()]));
    define(
        PADDING,
        "_PaddingLayout",
        Layout::Fields(|| vec![pod(1, 1), make_optional_metadata(edge_insets_t() as *const c_void) as usize]),
    );
    define(FRAME, "_FrameLayout", Layout::Fields(|| vec![opt_cgfloat(), opt_cgfloat(), alignment_t()]));
    define(
        FLEX_FRAME,
        "_FlexFrameLayout",
        Layout::Fields(|| {
            let mut v = vec![opt_cgfloat(); 6];
            v.push(alignment_t());
            v
        }),
    );
    define(OPACITY, "_OpacityEffect", Layout::Pod(8, 8, 0));
    define(OPACITY_STYLE, "_OpacityShapeStyle", Layout::Generic(1, |a| vec![a[0], pod(4, 4)]));
    define(BLEND_MODE, "_BlendModeEffect", Layout::Pod(1, 1, 0));
    define(HOVER_REGION, "_HoverRegionModifier", Layout::Fields(|| vec![closure_t()]));
    define(OFFSET, "_OffsetEffect", Layout::Pod(16, 8, 0));
    define(SCALE, "_ScaleEffect", Layout::Pod(32, 8, 0));
    define(ROTATION, "_RotationEffect", Layout::Pod(24, 8, 0));
    define(SHADOW, "_ShadowEffect", Layout::Fields(|| vec![color_t(), cgfloat(), pod(16, 8)]));
    define(BLUR, "_BlurEffect", Layout::Fields(|| vec![cgfloat(), bool_t()]));
    define(POSITION, "_PositionLayout", Layout::Pod(16, 8, 0));
    define(FIXED_SIZE, "_FixedSizeLayout", Layout::Pod(2, 1, 0));
    define(ASPECT_RATIO, "_AspectRatioLayout", Layout::Fields(|| vec![opt_cgfloat(), pod(1, 1)]));
    define(HIDDEN, "_HiddenModifier", Layout::Pod(0, 1, 0));
    define(HIT_TESTING, "_AllowsHitTestingModifier", Layout::Pod(1, 1, 0));
    define(APPEARANCE_ACTION, "_AppearanceActionModifier", Layout::Fields(|| vec![opt_closure_t(), opt_closure_t()]));
    define("7SwiftUI17_FlipForRTLEffectV", "_FlipForRTLEffect", Layout::Pod(1, 1, 0));
    define("7SwiftUI23_CompositingGroupEffectV", "_CompositingGroupEffect", Layout::Pod(0, 1, 0));
    define("7SwiftUI20_GeometryGroupEffectV", "_GeometryGroupEffect", Layout::Pod(0, 1, 0));
    define("7SwiftUI30_SafeAreaRegionsIgnoringLayoutV", "_SafeAreaRegionsIgnoringLayout", Layout::Fields(|| vec![pod(8, 8), pod(1, 1)]));
    define("7SwiftUI25_AlignmentWritingModifierV", "_AlignmentWritingModifier", Layout::Fields(|| vec![pod(8, 8), closure_t()]));
    define("7SwiftUI20_TransactionModifierV", "_TransactionModifier", Layout::Fields(|| vec![closure_t()]));

    define(RECTANGLE, "Rectangle", Layout::Pod(0, 1, 0));
    define(CIRCLE, "Circle", Layout::Pod(0, 1, 0));
    define(ELLIPSE, "Ellipse", Layout::Pod(0, 1, 0));
    define(CAPSULE, "Capsule", Layout::Pod(1, 1, 0));
    define(ROUNDED_RECTANGLE, "RoundedRectangle", Layout::Fields(|| vec![pod(16, 8), pod(1, 1)]));
    define(RECTANGLE_INSET, "_Inset", Layout::Fields(|| vec![crate::types::meta(RECTANGLE), cgfloat()]));
    define(CIRCLE_INSET, "_Inset", Layout::Fields(|| vec![crate::types::meta(CIRCLE), cgfloat()]));
    define(ELLIPSE_INSET, "_Inset", Layout::Fields(|| vec![crate::types::meta(ELLIPSE), cgfloat()]));
    define(CAPSULE_INSET, "_Inset", Layout::Fields(|| vec![crate::types::meta(CAPSULE), cgfloat()]));
    define(ROUNDED_RECTANGLE_INSET, "_Inset", Layout::Fields(|| vec![crate::types::meta(ROUNDED_RECTANGLE), cgfloat()]));
    define(
        "7SwiftUI11StrokeStyleV",
        "StrokeStyle",
        Layout::Fields(|| vec![cgfloat(), pod(4, 4), pod(4, 4), cgfloat(), array_t(), cgfloat()]),
    );
    define("7SwiftUI8GradientV", "Gradient", Layout::Fields(|| vec![array_t()]));
    define("7SwiftUI8GradientV4StopV", "Stop", Layout::Fields(|| vec![color_t(), cgfloat()]));
    define("7SwiftUI14LinearGradientV", "LinearGradient", Layout::Fields(|| vec![array_t(), pod(16, 8), pod(16, 8)]));
    define("7SwiftUI14RadialGradientV", "RadialGradient", Layout::Fields(|| vec![array_t(), pod(16, 8), cgfloat(), cgfloat()]));
    define("7SwiftUI15AngularGradientV", "AngularGradient", Layout::Fields(|| vec![array_t(), pod(16, 8), pod(8, 8), pod(8, 8)]));
    define("7SwiftUI22HierarchicalShapeStyleV", "HierarchicalShapeStyle", Layout::Pod(4, 4, 0));
    define("7SwiftUI25PlaceholderTextShapeStyleV", "PlaceholderTextShapeStyle", Layout::Pod(0, 1, 0));

    define(VSTACK_LAYOUT, "_VStackLayout", Layout::Fields(|| vec![crate::types::meta(H_ALIGNMENT), opt_cgfloat()]));
    define(HSTACK_LAYOUT, "_HStackLayout", Layout::Fields(|| vec![crate::types::meta(V_ALIGNMENT), opt_cgfloat()]));
    define(ZSTACK_LAYOUT, "_ZStackLayout", Layout::Fields(|| vec![alignment_t()]));
    define("7SwiftUI12VStackLayoutV", "VStackLayout", Layout::Fields(|| vec![crate::types::meta(VSTACK_LAYOUT)]));
    define("7SwiftUI12HStackLayoutV", "HStackLayout", Layout::Fields(|| vec![crate::types::meta(HSTACK_LAYOUT)]));
    define(GRID_LAYOUT, "GridLayout", Layout::Fields(|| vec![alignment_t(), opt_cgfloat(), opt_cgfloat()]));
    define("7SwiftUI19_GridAnchorModifierV", "_GridAnchorModifier", Layout::Pod(16, 8, 0));
    define("7SwiftUI21_GridCellSizeModifierV", "_GridCellSizeModifier", Layout::Pod(8, 8, 0));
    define("7SwiftUI22_GridAlignmentModifierV", "_GridAlignmentModifier", Layout::Pod(8, 8, 0));
    define("7SwiftUI24_GridUnsizedAxesModifierV", "_GridUnsizedAxesModifier", Layout::Pod(1, 1, 0));

    // Generic frozen containers.
    define(MODIFIED, "ModifiedContent", Layout::Generic(2, |a| vec![a[0], a[1]]));
    define(TUPLE_VIEW, "TupleView", Layout::Generic(1, |a| vec![a[0]]));
    define(GROUP, "Group", Layout::Generic(1, |a| vec![a[0]]));
    define(VARIADIC_TREE, "Tree", Layout::Generic(2, |a| vec![a[0], a[1]]));
    define(VSTACK, "VStack", Layout::Generic(1, |a| vec![crate::types::meta(VSTACK_LAYOUT), a[0]]));
    define(HSTACK, "HStack", Layout::Generic(1, |a| vec![crate::types::meta(HSTACK_LAYOUT), a[0]]));
    define(ZSTACK, "ZStack", Layout::Generic(1, |a| vec![crate::types::meta(ZSTACK_LAYOUT), a[0]]));
    define(
        GRID,
        "Grid",
        Layout::Generic(1, |a| vec![crate::types::generic(VARIADIC_TREE, &[crate::types::meta(GRID_LAYOUT), a[0]])]),
    );
    define(
        GRID_ROW,
        "GridRow",
        Layout::Generic(1, |a| {
            vec![make_optional_metadata(crate::types::meta(V_ALIGNMENT) as *const c_void) as usize, a[0]]
        }),
    );
    define(CONDITIONAL_STORAGE, "Storage", Layout::GenericEnum(2, |a| vec![a[0], a[1]], 0));
    define(
        CONDITIONAL,
        "_ConditionalContent",
        Layout::Generic(2, |a| vec![crate::types::generic(CONDITIONAL_STORAGE, a)]),
    );
    define(VIEW_MODIFIER_CONTENT, "_ViewModifier_Content", Layout::Generic(1, |_| Vec::new()));
    define(BACKGROUND, "_BackgroundModifier", Layout::Generic(1, |a| vec![a[0], alignment_t()]));
    define(OVERLAY, "_OverlayModifier", Layout::Generic(1, |a| vec![a[0], alignment_t()]));
    define(SHAPE_VIEW, "_ShapeView", Layout::Generic(2, |a| vec![a[0], a[1], pod(2, 1)]));
    define(STROKED_SHAPE, "_StrokedShape", Layout::Generic(1, |a| vec![a[0], crate::types::meta(STROKE_STYLE)]));
    define(CONTRAST, "_ContrastEffect", Layout::Pod(8, 8, 0));
    define(BRIGHTNESS, "_BrightnessEffect", Layout::Pod(8, 8, 0));
    define(SATURATION, "_SaturationEffect", Layout::Pod(8, 8, 0));
    define(GRAYSCALE, "_GrayscaleEffect", Layout::Pod(8, 8, 0));
    define(HUE_ROTATION, "_HueRotationEffect", Layout::Pod(8, 8, 0));
    define(COLOR_INVERT, "_ColorInvertEffect", Layout::Pod(0, 1, 0));
    define(COLOR_MULTIPLY, "_ColorMultiplyEffect", Layout::Fields(|| vec![color_t()]));
    // `@frozen` SwiftUI 5 shape views: `FillShapeView` and `StrokeShapeView` wrap a single
    // `ModifiedContent<_ShapeView<…>, _BackgroundModifier<Background>>`; `StrokeBorderShapeView`
    // also stores the original `Content` before the inset-and-stroked `ModifiedContent`.
    define(FILL_VIEW, "FillShapeView", Layout::Generic(3, |a| {
        let sv = crate::types::generic(SHAPE_VIEW, &[a[0], a[1]]);
        let bg = crate::types::generic(BACKGROUND, &[a[2]]);
        vec![crate::types::generic(MODIFIED, &[sv, bg])]
    }));
    define(STROKE_VIEW, "StrokeShapeView", Layout::Generic(3, |a| {
        let stroked = crate::types::generic(STROKED_SHAPE, &[a[0]]);
        let sv = crate::types::generic(SHAPE_VIEW, &[stroked, a[1]]);
        let bg = crate::types::generic(BACKGROUND, &[a[2]]);
        vec![crate::types::generic(MODIFIED, &[sv, bg])]
    }));
    define(STROKE_BORDER_VIEW, "StrokeBorderShapeView", Layout::Generic(3, |a| {
        let inset = inset_shape_type(a[0]);
        let stroked = crate::types::generic(STROKED_SHAPE, &[inset]);
        let sv = crate::types::generic(SHAPE_VIEW, &[stroked, a[1]]);
        let bg = crate::types::generic(BACKGROUND, &[a[2]]);
        vec![a[0], crate::types::generic(MODIFIED, &[sv, bg])]
    }));
    define(CLIP, "_ClipEffect", Layout::Generic(1, |a| vec![a[0], pod(2, 1)]));
    define(ENV_WRITER, "_EnvironmentKeyWritingModifier", Layout::Generic(1, |a| vec![object_t(), a[0]]));
    define(ENV_TRANSFORM, "_EnvironmentKeyTransformModifier", Layout::Generic(1, |_| vec![object_t(), closure_t()]));
    define(BACKGROUND_STYLE, "_BackgroundStyleModifier", Layout::Generic(1, |a| vec![a[0], pod(1, 1)]));
    define(FOREGROUND_STYLE, "_ForegroundStyleModifier", Layout::Generic(1, |a| vec![a[0]]));
    define(CONTENT_SHAPE, "_ContentShapeModifier", Layout::Generic(1, |a| vec![a[0], bool_t()]));
    define(MASK, "_MaskEffect", Layout::Generic(1, |a| vec![a[0]]));
    define(MASK_ALIGNMENT, "_MaskAlignmentEffect", Layout::Generic(1, |a| vec![a[0], alignment_t()]));
    define(ANIMATION_MODIFIER, "_AnimationModifier", Layout::Generic(1, |a| vec![object_t(), a[0]]));
    define(VALUE_ACTION, "_ValueActionModifier", Layout::Generic(1, |a| vec![a[0], closure_t()]));
    // `@frozen public struct SubscriptionView<PublisherType: Publisher, Content: View>: View`
    // `{ public var content: Content; public var publisher: PublisherType; public var action: (PublisherType.Output) -> Void }`
    define(SUBSCRIPTION_VIEW, "SubscriptionView", Layout::Generic(2, |a| vec![a[1], a[0], closure_t()]));
    // `@frozen public struct IDView<Content: View, ID: Hashable>: View { public var content: Content; public var id: ID }`
    define(ID_VIEW, "IDView", Layout::Generic(2, |a| vec![a[0], a[1]]));
    define(TRAIT_WRITER, "_TraitWritingModifier", Layout::Generic(1, |a| vec![trait_value_type(a[0])]));
    define("7SwiftUI13_TaskModifierV", "_TaskModifier", Layout::Fields(|| vec![closure_t(), pod(1, 1)]));
    define("7SwiftUI14_TaskModifier2V", "_TaskModifier2", Layout::Object);
    define(GEOMETRY_ACTION, "_GeometryActionModifier", Layout::Generic(1, |_| vec![closure_t(), closure_t()]));
    define("7SwiftUI18_TaskValueModifierV", "_TaskValueModifier", Layout::Generic(1, |a| vec![closure_t(), pod(1, 1), a[0]]));
    define("7SwiftUI19_TaskValueModifier2V", "_TaskValueModifier2", Layout::Generic(1, |_| vec![object_t()]));
    // Frozen 3-field struct: `{ configuration: SymbolEffectConfiguration; options: SymbolEffectOptions; isActive: Bool }`.
    define("7SwiftUI31_IndefiniteSymbolEffectModifierV", "_IndefiniteSymbolEffectModifier", Layout::Fields(|| vec![pod(8, 8), pod(8, 8), bool_t()]));
    define("7SwiftUI11AnyLocationC", "AnyLocation", Layout::GenericClass(1));
    define("7SwiftUI16TagValueTraitKeyV0D0O", "Value", Layout::GenericEnum(1, |a| vec![a[0]], 1));
    define("7SwiftUI14OnMoveTraitKeyV", "OnMoveTraitKey", Layout::Pod(0, 1, 0));
    define("7SwiftUI26WindowBackgroundShapeStyleV", "WindowBackgroundShapeStyle", Layout::Pod(0, 1, 0));
    define("7SwiftUI14FillShapeStyleV", "FillShapeStyle", Layout::Pod(0, 1, 0));
    define("7SwiftUI15BackgroundStyleV", "BackgroundStyle", Layout::Pod(0, 1, 0));
    define("7SwiftUI15ForegroundStyleV", "ForegroundStyle", Layout::Pod(0, 1, 0));
    define("7SwiftUI14TintShapeStyleV", "TintShapeStyle", Layout::Pod(0, 1, 0));
    define("7SwiftUI19SeparatorShapeStyleV", "SeparatorShapeStyle", Layout::Pod(0, 1, 0));
    define("7SwiftUI17OpacityTransitionV", "OpacityTransition", Layout::Pod(0, 1, 0));
    define("7SwiftUI17ButtonBorderShapeV", "ButtonBorderShape", Layout::Pod(1, 1, 0));
    define("7SwiftUI15BadgeProminenceV", "BadgeProminence", Layout::Pod(1, 1, 0));
    define("7SwiftUI21ScrollEdgeEffectStyleV", "ScrollEdgeEffectStyle", Layout::Pod(1, 1, 0));
    define("7SwiftUI22NSHostingSizingOptionsV", "NSHostingSizingOptions", Layout::Pod(8, 8, 0));
    define(
        "7SwiftUI22UnevenRoundedRectangleV",
        "UnevenRoundedRectangle",
        Layout::Fields(|| {
            vec![
                crate::types::meta("7SwiftUI20RectangleCornerRadiiV"),
                crate::types::meta("7SwiftUI18RoundedCornerStyleO"),
            ]
        }),
    );
    define(
        UNEVEN_ROUNDED_RECTANGLE_INSET,
        "_Inset",
        Layout::Fields(|| vec![crate::types::meta("7SwiftUI22UnevenRoundedRectangleV"), cgfloat()]),
    );
}

/// The `InsetShape` associated type of an `InsettableShape` metadata.
pub fn inset_shape_type(shape_meta: usize) -> usize {
    match crate::types::type_of(shape_meta) {
        Some(RECTANGLE) | Some(RECTANGLE_INSET) => crate::types::meta(RECTANGLE_INSET),
        Some(ROUNDED_RECTANGLE) | Some(ROUNDED_RECTANGLE_INSET) => crate::types::meta(ROUNDED_RECTANGLE_INSET),
        Some(CIRCLE) | Some(CIRCLE_INSET) => crate::types::meta(CIRCLE_INSET),
        Some(ELLIPSE) | Some(ELLIPSE_INSET) => crate::types::meta(ELLIPSE_INSET),
        Some(CAPSULE) | Some(CAPSULE_INSET) => crate::types::meta(CAPSULE_INSET),
        Some("7SwiftUI22UnevenRoundedRectangleV") | Some(UNEVEN_ROUNDED_RECTANGLE_INSET) => {
            crate::types::meta(UNEVEN_ROUNDED_RECTANGLE_INSET)
        }
        _ => {
            let p = crate::protocols::protocols();
            let proto = p.get("7SwiftUI15InsettableShapeP");
            let wt = if proto != 0 && shape_meta >= 0x1000 {
                obuntu_abi_swift::metadata::swift_conformsToProtocol(
                    shape_meta as *const c_void,
                    proto as *const c_void,
                )
            } else {
                std::ptr::null()
            };
            if !wt.is_null() {
                let inset = obuntu_abi_swift::metadata::swift_getAssociatedTypeWitness(
                    0,
                    wt,
                    shape_meta as *const c_void,
                    p.base(proto) as *const c_void,
                    p.requirement("_$s10InsetShape7SwiftUI010InsettableB0PTl") as *const c_void,
                )
                .value as usize;
                if inset >= 0x1000 {
                    return inset;
                }
            }
            shape_meta
        }
    }
}

/// Stored-property offsets of a struct metadata built by the type registry.
pub fn field_offsets(meta: usize) -> Vec<usize> {
    obuntu_abi_swift::tuple_meta::host_struct_field_offsets(meta as *const c_void)
}

/// The `Value` type of a `_ViewTraitKey` (stored inside `_TraitWritingModifier<Key>`).
pub fn trait_value_type(key_meta: usize) -> usize {
    match crate::types::type_of(key_meta) {
        Some(LAYOUT_PRIORITY_KEY) | Some(Z_INDEX_KEY) => cgfloat(),
        Some(LIST_ROW_INSETS_KEY) => make_optional_metadata(edge_insets_t() as *const c_void) as usize,
        Some(TRANSITION_KEY) => object_t(),
        Some(IS_SELECTION_ENABLED_KEY) => bool_t(),
        _ => {
            let p = crate::protocols::protocols();
            let proto = p.get("7SwiftUI13_ViewTraitKeyP");
            let wt = if proto != 0 && key_meta >= 0x1000 {
                obuntu_abi_swift::metadata::swift_conformsToProtocol(key_meta as *const c_void, proto as *const c_void)
            } else {
                std::ptr::null()
            };
            if !wt.is_null() {
                let val = obuntu_abi_swift::metadata::swift_getAssociatedTypeWitness(
                    0,
                    wt,
                    key_meta as *const c_void,
                    p.base(proto) as *const c_void,
                    p.requirement("_$s5Value7SwiftUI13_ViewTraitKeyPTl") as *const c_void,
                )
                .value as usize;
                if val >= 0x1000 {
                    return val;
                }
            }
            pod(8, 8)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_swift::metadata::metadata_size;

    fn size(m: &str) -> usize {
        metadata_size(crate::types::meta(m) as *const c_void)
    }

    #[test]
    fn frozen_layouts_match_swiftui() {
        crate::init_for_tests();
        assert_eq!(size(TEXT), 32);
        assert_eq!(size(EDGE_INSETS), 32);
        assert_eq!(size(PADDING), 41);
        assert_eq!(size(FRAME), 48);
        assert_eq!(size(FLEX_FRAME), 112);
        assert_eq!(size(SPACER), 9);
        assert_eq!(size(COLOR), 8);
        assert_eq!(size(VSTACK_LAYOUT), 17);
        assert_eq!(field_offsets(crate::types::meta(TEXT)), vec![0, 24]);
        let text = crate::types::meta(TEXT);
        let color = crate::types::meta(COLOR);
        let mc = crate::types::generic(MODIFIED, &[text, color]);
        assert_eq!(field_offsets(mc), vec![0, 32]);
        let vs = crate::types::generic(VSTACK, &[text]);
        assert_eq!(field_offsets(vs), vec![0, 24]);
        assert_eq!(metadata_size(vs as *const c_void), 56);
        let tvm = crate::types::generic("7SwiftUI18_TaskValueModifierV", &[bool_t()]);
        assert_eq!(field_offsets(tvm), vec![0, 16, 17]);
        assert_eq!(size("7SwiftUI4FontV6WeightV"), 8);
        assert_eq!(size(ROUNDED_RECTANGLE_INSET), 32);
        assert_eq!(field_offsets(crate::types::meta(ROUNDED_RECTANGLE_INSET)), vec![0, 24]);
        assert_eq!(size(RECTANGLE_INSET), 8);
        assert_eq!(field_offsets(crate::types::meta(RECTANGLE_INSET)), vec![0, 0]);
        assert_eq!(size(CIRCLE_INSET), 8);
        assert_eq!(field_offsets(crate::types::meta(CIRCLE_INSET)), vec![0, 0]);
        let rr = crate::types::meta(ROUNDED_RECTANGLE);
        let sep = crate::types::meta("7SwiftUI19SeparatorShapeStyleV");
        let empty = crate::types::meta(EMPTY_VIEW);
        let sbv = crate::types::generic(STROKE_BORDER_VIEW, &[rr, sep, empty]);
        // `RoundedRectangle` (17 -> 24) + `ModifiedContent<_ShapeView<_StrokedShape<RoundedRectangle._Inset>, Separator>, _BackgroundModifier<EmptyView>>`
        // (32 + 40 + 2 -> 80 + 16 = 96) => 120 bytes total, offsets [0, 24].
        assert_eq!(field_offsets(sbv), vec![0, 24]);
        assert_eq!(metadata_size(sbv as *const c_void), 120);
        let sv = crate::types::generic(STROKE_VIEW, &[rr, sep, empty]);
        assert_eq!(field_offsets(sv), vec![0]);
        assert_eq!(metadata_size(sv as *const c_void), 88);
        let fv = crate::types::generic(FILL_VIEW, &[rr, sep, empty]);
        assert_eq!(field_offsets(fv), vec![0]);
        assert_eq!(metadata_size(fv as *const c_void), 40);
        assert_eq!(size(GRID_LAYOUT), 41);
        let grid = crate::types::generic(GRID, &[text]);
        assert_eq!(field_offsets(grid), vec![0]);
        let grid_row = crate::types::generic(GRID_ROW, &[text]);
        assert_eq!(field_offsets(grid_row), vec![0, 16]);
        assert!(crate::resolve_symbol("_$sSS16CoreTransferable0B0AAMc").is_some());
        assert!(crate::resolve_symbol("_$s10Foundation3URLV16CoreTransferable0D0ADMc").is_some());
    }
}
