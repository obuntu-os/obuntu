//! Extended SwiftUI views, modifiers, shapes, gestures, environments, and type descriptors.
//!
//! Keeps `swiftui.rs` focused on core hosting, property wrappers, and AppKit bridging while
//! providing complete Darwin SwiftUI 5/6 symbol coverage for macOS apps (`Sketch.app`, `ChatGPT.app`).

use crate::metadata::{
    alloc_nominal_descriptor, alloc_protocol_descriptor, alloc_type_metadata_with_vwt,
    make_class_existential_vwt, make_pod_vwt, register_mangled_type, swift_getGenericMetadata,
    MetadataResponse, KIND_CLASS, KIND_ENUM, KIND_STRUCT,
};
use crate::swiftcc::SwiftFrame;
use crate::swiftui::sui_valid_ptr;
use obuntu_abi_objc::runtime::{objc_getClass, objc_msgSend};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

// --- Dedicated SwiftUI Value & Runtime Bodies ---

/// `LocalizedStringKey.init(stringLiteral:)` (Sketch `0x10034af71`):
/// `arg(0..1)` = `SwiftString`; returns 32B direct `(rax, rdx, cl=0, r8=0)`.
extern "C" fn body_suiv_loc_key(f: &mut SwiftFrame) {
    f.ret4(f.arg(0), f.arg(1), 0, 0);
}

/// `Text.init(_:tableName:bundle:comment:)` (Sketch `0x10038c6bd`):
/// `arg(0..3)` = `LocalizedStringKey`; returns 32B direct `(rax, rdx, ecx=0, r8=0)`.
extern "C" fn body_suiv_text_loc(f: &mut SwiftFrame) {
    f.ret4(f.arg(0), f.arg(1), 0, 0);
}

/// `Text.init<S: StringProtocol>(_:)` -> reads 16B string from `*const S` in `arg(0)` if valid.
extern "C" fn body_suiv_text_proto(f: &mut SwiftFrame) {
    if sui_valid_ptr(f.arg(0)) {
        let w = unsafe { *(f.arg(0) as *const [u64; 2]) };
        f.ret4(w[0], w[1], 0, 0);
    } else {
        f.ret4(f.arg(0), f.arg(1), 0, 0);
    }
}

/// `Text.init(AttributedString)` -> returns 32B direct Text value.
extern "C" fn body_suiv_text_attr(f: &mut SwiftFrame) {
    f.ret4(f.arg(0), f.arg(1), 0, 0);
}

/// `Text` value modifiers (`font`, `fontWeight`, `foregroundColor`, `foregroundStyle`, `monospacedDigit`):
/// Pass through `self` or return valid 32B `Text` in `(rax, rdx, rcx, r8)` without touching `f.indirect`.
extern "C" fn body_suiv_text_passthru(f: &mut SwiftFrame) {
    f.ret4(f.arg(0), f.arg(1), 0, 0);
}

/// `SwiftUI.withAnimation<Result>(_ animation: Animation?, _ body: () throws -> Result) rethrows -> Result`.
/// Invokes the body closure synchronously so state mutations execute immediately.
extern "C" fn body_suiv_with_animation(f: &mut SwiftFrame) {
    // Depending on Animation? register packing, body closure (fn, ctx) sits in (arg(1), arg(2)) or (arg(2), arg(3)).
    let (fn_ptr, ctx) = if sui_valid_ptr(f.arg(2)) {
        (f.arg(2), f.arg(3))
    } else if sui_valid_ptr(f.arg(1)) {
        (f.arg(1), f.arg(2))
    } else {
        (0, 0)
    };
    #[cfg(target_arch = "x86_64")]
    if fn_ptr != 0 {
        let (r0, r1, err) = crate::swiftcc::call_swift_closure(fn_ptr, ctx, f.indirect, 0);
        f.ret2(r0, r1);
        f.error = err;
        return;
    }
    f.ret2(0, 0);
}

extern "C" fn body_suiv_eq_u8(f: &mut SwiftFrame) {
    f.ret1(((f.arg(0) & 0xff) == (f.arg(1) & 0xff)) as u64);
}

extern "C" fn body_suiv_ret_true(f: &mut SwiftFrame) {
    f.ret1(1);
}

extern "C" fn body_suiv_ret_false(f: &mut SwiftFrame) {
    f.ret1(0);
}

/// `NSColor.init(_ color: SwiftUI.Color)` -> returns AppKit `NSColor` (`labelColor`).
extern "C" fn body_suiv_nscolor_from_color(f: &mut SwiftFrame) {
    let cls = objc_getClass(c"NSColor".as_ptr()) as *mut c_void;
    if !cls.is_null() {
        let col = objc_msgSend(cls, intern_sel("labelColor"), 0, 0, 0, 0);
        f.ret1(col as u64);
        return;
    }
    f.ret1(0);
}

/// `SwiftUI.Log.runtimeIssuesLog` -> default `os_log_t`.
extern "C" fn body_suiv_log(f: &mut SwiftFrame) {
    f.ret1(0x1);
}

/// Empty Swift array handle for `DropInfo.itemProviders(for:)`.
extern "C" fn body_suiv_empty_array(f: &mut SwiftFrame) {
    f.ret1(crate::stdlib::empty_array_storage_ptr() as usize as u64);
}

/// Concrete direct-return SwiftUI view/value/getter/setter helper (NEVER writes to `f.indirect`).
extern "C" fn body_suiv_direct_zero(f: &mut SwiftFrame) {
    f.ret4(0, 0, 0, 0);
}

/// Generic/opaque indirect-return SwiftUI view builder / modifier helper.
/// Zero-initializes the caller's indirect output buffer (`f.indirect`) safely when valid.
extern "C" fn body_suiv_indirect_view(f: &mut SwiftFrame) {
    if sui_valid_ptr(f.indirect) {
        unsafe {
            *(f.indirect as *mut u64) = 0;
        }
    }
    f.ret4(0, 0, 0, 0);
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_suiv_loc_key, body_suiv_loc_key);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_suiv_text_loc, body_suiv_text_loc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_suiv_text_proto, body_suiv_text_proto);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_suiv_text_attr, body_suiv_text_attr);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_suiv_text_passthru, body_suiv_text_passthru);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_suiv_with_animation, body_suiv_with_animation);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_suiv_eq_u8, body_suiv_eq_u8);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_suiv_ret_true, body_suiv_ret_true);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_suiv_ret_false, body_suiv_ret_false);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_suiv_nscolor_from_color, body_suiv_nscolor_from_color);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_suiv_log, body_suiv_log);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_suiv_empty_array, body_suiv_empty_array);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_suiv_direct_zero, body_suiv_direct_zero);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_suiv_indirect_view, body_suiv_indirect_view);

// --- Metadata Accessors for Extended SwiftUI Types ---

#[derive(Clone, Copy)]
struct ExtType {
    meta: *const c_void,
    desc: *const c_void,
}

unsafe impl Sync for ExtType {}
unsafe impl Send for ExtType {}

fn alloc_ext_type(mangled: &str, name: &'static str, kind: usize, size: usize, align: usize) -> ExtType {
    let flags = match kind {
        KIND_CLASS => 0x0000_0050,
        KIND_ENUM => 0x0000_0052,
        _ => 0x0000_0051,
    };
    let desc = alloc_nominal_descriptor(flags, name);
    let vwt = if kind == KIND_CLASS {
        make_class_existential_vwt(8)
    } else {
        make_pod_vwt(size, align)
    };
    let meta = alloc_type_metadata_with_vwt(vwt, kind, desc as *const c_void, 0, 0);
    register_mangled_type(mangled, meta);
    ExtType {
        meta,
        desc: desc as *const c_void,
    }
}

/// Generic SwiftUI metadata accessor returning `swift_getGenericMetadata` when generic arg0
/// is provided, or the canonical SwiftUI extended struct metadata otherwise.
pub extern "C" fn ma_sui_ext_generic(request: usize, arg0: *const c_void) -> MetadataResponse {
    static FALLBACK: OnceLock<ExtType> = OnceLock::new();
    let rec = FALLBACK.get_or_init(|| alloc_ext_type("7SwiftUI12_GenericViewV", "_GenericView", KIND_STRUCT, 24, 8));
    if sui_valid_ptr(arg0 as u64) {
        let args = [arg0, std::ptr::null()];
        return swift_getGenericMetadata(request, args.as_ptr(), rec.desc);
    }
    MetadataResponse { value: rec.meta, state: 0 }
}

/// Non-generic 16B SwiftUI value metadata accessor.
pub extern "C" fn ma_sui_ext_struct16(_request: usize) -> MetadataResponse {
    static REC: OnceLock<ExtType> = OnceLock::new();
    let rec = REC.get_or_init(|| alloc_ext_type("7SwiftUI10_ValueTypeV", "_ValueType", KIND_STRUCT, 16, 8));
    MetadataResponse { value: rec.meta, state: 0 }
}

/// Non-generic 8B SwiftUI enum metadata accessor.
pub extern "C" fn ma_sui_ext_enum8(_request: usize) -> MetadataResponse {
    static REC: OnceLock<ExtType> = OnceLock::new();
    let rec = REC.get_or_init(|| alloc_ext_type("7SwiftUI9_EnumTypeO", "_EnumType", KIND_ENUM, 8, 8));
    MetadataResponse { value: rec.meta, state: 0 }
}

/// Non-generic 32B SwiftUI layout/value metadata accessor.
pub extern "C" fn ma_sui_ext_struct32(_request: usize) -> MetadataResponse {
    static REC: OnceLock<ExtType> = OnceLock::new();
    let rec = REC.get_or_init(|| alloc_ext_type("7SwiftUI13_LayoutStructV", "_LayoutStruct", KIND_STRUCT, 32, 8));
    MetadataResponse { value: rec.meta, state: 0 }
}

pub fn register_swiftui_view_symbols(syms: &mut HashMap<&'static str, usize>) {
    // 1. Protocol descriptors (*Mp)
    static EXT_PROTOS: OnceLock<Vec<(&'static str, usize)>> = OnceLock::new();
    let protos = EXT_PROTOS.get_or_init(|| {
        let specs: &[(&'static str, &'static str, u32)] = &[
            ("_$s7SwiftUI10AnimatableMp", "10Animatable", 4),
            ("_$s7SwiftUI11ButtonStyleMp", "11ButtonStyle", 4),
            ("_$s7SwiftUI12DropDelegateMp", "12DropDelegate", 4),
            ("_$s7SwiftUI14EnvironmentKeyMp", "14EnvironmentKey", 4),
            ("_$s7SwiftUI14TextFieldStyleMp", "14TextFieldStyle", 4),
            ("_$s7SwiftUI19NSViewRepresentableMp", "19NSViewRepresentable", 4),
            ("_$s7SwiftUI29NSViewControllerRepresentableMp", "29NSViewControllerRepresentable", 4),
            ("_$s7SwiftUI5ShapeMp", "5Shape", 4),
        ];
        specs
            .iter()
            .map(|&(sym, name, nreq)| (sym, alloc_protocol_descriptor(name, nreq) as usize))
            .collect()
    });
    for &(k, v) in protos {
        syms.insert(k, v);
    }

    // 2. Nominal descriptors (*Mn), type metadata (*N), and metadata accessors (*Ma)
    static EXT_TYPES: OnceLock<Vec<(&'static str, usize)>> = OnceLock::new();
    let types = EXT_TYPES.get_or_init(|| {
        let mut out = Vec::new();
        let specs: &[(&'static str, Option<&'static str>, Option<&'static str>, Option<&'static str>, usize, usize, usize)] = &[
            ("7SwiftUI012GestureStateC0V", None, Some("_$s7SwiftUI012GestureStateC0VMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI10AsyncImageV", None, Some("_$s7SwiftUI10AsyncImageVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI10ButtonRoleV", Some("_$s7SwiftUI10ButtonRoleVMa"), Some("_$s7SwiftUI10ButtonRoleVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI10EdgeInsetsV", None, Some("_$s7SwiftUI10EdgeInsetsVMn"), None, KIND_STRUCT, 32, 8),
            ("7SwiftUI10FocusStateV", None, Some("_$s7SwiftUI10FocusStateVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI10GridLayoutV", None, Some("_$s7SwiftUI10GridLayoutVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI10ScrollViewV", None, Some("_$s7SwiftUI10ScrollViewVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI10TapGestureV", Some("_$s7SwiftUI10TapGestureVMa"), Some("_$s7SwiftUI10TapGestureVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI10_ShapeViewV", Some("_$s7SwiftUI10_ShapeViewVMa"), Some("_$s7SwiftUI10_ShapeViewVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI11ColorSchemeO", Some("_$s7SwiftUI11ColorSchemeOMa"), Some("_$s7SwiftUI11ColorSchemeOMn"), None, KIND_ENUM, 8, 8),
            ("7SwiftUI11ControlSizeO", Some("_$s7SwiftUI11ControlSizeOMa"), Some("_$s7SwiftUI11ControlSizeOMn"), None, KIND_ENUM, 8, 8),
            ("7SwiftUI11DragGestureV", Some("_$s7SwiftUI11DragGestureVMa"), Some("_$s7SwiftUI11DragGestureVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI11DragGestureV5ValueV", Some("_$s7SwiftUI11DragGestureV5ValueVMa"), None, None, KIND_STRUCT, 16, 8),
            ("7SwiftUI11EnvironmentV7ContentO", Some("_$s7SwiftUI11EnvironmentV7ContentOMa"), Some("_$s7SwiftUI11EnvironmentV7ContentOMn"), None, KIND_ENUM, 8, 8),
            ("7SwiftUI11SecureFieldV", None, Some("_$s7SwiftUI11SecureFieldVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI11TransactionV", None, None, Some("_$s7SwiftUI11TransactionVN"), KIND_STRUCT, 16, 8),
            ("7SwiftUI11_BlurEffectV", None, Some("_$s7SwiftUI11_BlurEffectVMn"), Some("_$s7SwiftUI11_BlurEffectVN"), KIND_STRUCT, 16, 8),
            ("7SwiftUI11_ClipEffectV", None, Some("_$s7SwiftUI11_ClipEffectVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI12DropProposalV", Some("_$s7SwiftUI12DropProposalVMa"), None, None, KIND_STRUCT, 16, 8),
            ("7SwiftUI12GestureStateV", None, Some("_$s7SwiftUI12GestureStateVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI12ListItemTintV", Some("_$s7SwiftUI12ListItemTintVMa"), None, None, KIND_STRUCT, 16, 8),
            ("7SwiftUI12ProgressViewV", None, Some("_$s7SwiftUI12ProgressViewVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI12_FrameLayoutV", None, Some("_$s7SwiftUI12_FrameLayoutVMn"), Some("_$s7SwiftUI12_FrameLayoutVN"), KIND_STRUCT, 32, 8),
            ("7SwiftUI12_ScaleEffectV", None, Some("_$s7SwiftUI12_ScaleEffectVMn"), Some("_$s7SwiftUI12_ScaleEffectVN"), KIND_STRUCT, 16, 8),
            ("7SwiftUI13AnyShapeStyleV", None, Some("_$s7SwiftUI13AnyShapeStyleVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI13DropOperationO", Some("_$s7SwiftUI13DropOperationOMa"), None, None, KIND_ENUM, 8, 8),
            ("7SwiftUI13GeometryProxyV", Some("_$s7SwiftUI13GeometryProxyVMa"), Some("_$s7SwiftUI13GeometryProxyVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI13KeyEquivalentV", Some("_$s7SwiftUI13KeyEquivalentVMa"), None, None, KIND_STRUCT, 16, 8),
            ("7SwiftUI13OpenURLActionV", Some("_$s7SwiftUI13OpenURLActionVMa"), Some("_$s7SwiftUI13OpenURLActionVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI13TextAlignmentO", None, Some("_$s7SwiftUI13TextAlignmentOMn"), None, KIND_ENUM, 8, 8),
            ("7SwiftUI13_EndedGestureV", None, Some("_$s7SwiftUI13_EndedGestureVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI13_HStackLayoutV", None, Some("_$s7SwiftUI13_HStackLayoutVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI13_OffsetEffectV", None, Some("_$s7SwiftUI13_OffsetEffectVMn"), Some("_$s7SwiftUI13_OffsetEffectVN"), KIND_STRUCT, 16, 8),
            ("7SwiftUI13_ShadowEffectV", None, Some("_$s7SwiftUI13_ShadowEffectVMn"), Some("_$s7SwiftUI13_ShadowEffectVN"), KIND_STRUCT, 16, 8),
            ("7SwiftUI13_StrokedShapeV", None, Some("_$s7SwiftUI13_StrokedShapeVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI13_TaskModifierV", Some("_$s7SwiftUI13_TaskModifierVMa"), Some("_$s7SwiftUI13_TaskModifierVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI13_VStackLayoutV", None, Some("_$s7SwiftUI13_VStackLayoutVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI13_VariadicViewO4TreeV", None, Some("_$s7SwiftUI13_VariadicViewO4TreeVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI13_ZStackLayoutV", None, Some("_$s7SwiftUI13_ZStackLayoutVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI14GeometryReaderV", Some("_$s7SwiftUI14GeometryReaderVMa"), Some("_$s7SwiftUI14GeometryReaderVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI14LabeledContentV", None, Some("_$s7SwiftUI14LabeledContentVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI14LinearGradientV", None, Some("_$s7SwiftUI14LinearGradientVMn"), Some("_$s7SwiftUI14LinearGradientVN"), KIND_STRUCT, 32, 8),
            ("7SwiftUI14RadialGradientV", None, Some("_$s7SwiftUI14RadialGradientVMn"), None, KIND_STRUCT, 32, 8),
            ("7SwiftUI14ZIndexTraitKeyV", None, Some("_$s7SwiftUI14ZIndexTraitKeyVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI14_OpacityEffectV", None, Some("_$s7SwiftUI14_OpacityEffectVMn"), Some("_$s7SwiftUI14_OpacityEffectVN"), KIND_STRUCT, 16, 8),
            ("7SwiftUI14_PaddingLayoutV", None, Some("_$s7SwiftUI14_PaddingLayoutVMn"), Some("_$s7SwiftUI14_PaddingLayoutVN"), KIND_STRUCT, 16, 8),
            ("7SwiftUI14_TaskModifier2V", Some("_$s7SwiftUI14_TaskModifier2VMa"), Some("_$s7SwiftUI14_TaskModifier2VMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI15AngularGradientV", None, Some("_$s7SwiftUI15AngularGradientVMn"), None, KIND_STRUCT, 32, 8),
            ("7SwiftUI15AsyncImagePhaseO", Some("_$s7SwiftUI15AsyncImagePhaseOMa"), None, None, KIND_ENUM, 8, 8),
            ("7SwiftUI15CoordinateSpaceO", Some("_$s7SwiftUI15CoordinateSpaceOMa"), None, None, KIND_ENUM, 8, 8),
            ("7SwiftUI15DisclosureGroupV", None, Some("_$s7SwiftUI15DisclosureGroupVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI15ForegroundStyleV", None, Some("_$s7SwiftUI15ForegroundStyleVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI15GraphicsContextV13ResolvedImageV", Some("_$s7SwiftUI15GraphicsContextV13ResolvedImageVMa"), None, None, KIND_STRUCT, 16, 8),
            ("7SwiftUI15GraphicsContextV7ShadingV", Some("_$s7SwiftUI15GraphicsContextV7ShadingVMa"), None, None, KIND_STRUCT, 16, 8),
            ("7SwiftUI15MenuPickerStyleV", Some("_$s7SwiftUI15MenuPickerStyleVMa"), Some("_$s7SwiftUI15MenuPickerStyleVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI15StrokeShapeViewV", None, Some("_$s7SwiftUI15StrokeShapeViewVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI15_ChangedGestureV", None, Some("_$s7SwiftUI15_ChangedGestureVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI15_ContrastEffectV", None, Some("_$s7SwiftUI15_ContrastEffectVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI15_PositionLayoutV", None, Some("_$s7SwiftUI15_PositionLayoutVMn"), Some("_$s7SwiftUI15_PositionLayoutVN"), KIND_STRUCT, 16, 8),
            ("7SwiftUI15_RotationEffectV", None, Some("_$s7SwiftUI15_RotationEffectVMn"), Some("_$s7SwiftUI15_RotationEffectVN"), KIND_STRUCT, 16, 8),
            ("7SwiftUI16GroupedFormStyleV", Some("_$s7SwiftUI16GroupedFormStyleVMa"), Some("_$s7SwiftUI16GroupedFormStyleVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI16KeyboardShortcutV", Some("_$s7SwiftUI16KeyboardShortcutVMa"), None, None, KIND_STRUCT, 16, 8),
            ("7SwiftUI16PlainButtonStyleV", Some("_$s7SwiftUI16PlainButtonStyleVMa"), Some("_$s7SwiftUI16PlainButtonStyleVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI16RoundedRectangleV", Some("_$s7SwiftUI16RoundedRectangleVMa"), Some("_$s7SwiftUI16RoundedRectangleVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI16RoundedRectangleV6_InsetV", Some("_$s7SwiftUI16RoundedRectangleV6_InsetVMa"), Some("_$s7SwiftUI16RoundedRectangleV6_InsetVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI16SidebarListStyleV", Some("_$s7SwiftUI16SidebarListStyleVMa"), Some("_$s7SwiftUI16SidebarListStyleVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI16SubscriptionViewV", None, Some("_$s7SwiftUI16SubscriptionViewVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI16TagValueTraitKeyV", Some("_$s7SwiftUI16TagValueTraitKeyVMa"), None, None, KIND_STRUCT, 16, 8),
            ("7SwiftUI16_BlendModeEffectV", None, Some("_$s7SwiftUI16_BlendModeEffectVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI16_FixedSizeLayoutV", None, Some("_$s7SwiftUI16_FixedSizeLayoutVMn"), Some("_$s7SwiftUI16_FixedSizeLayoutVN"), KIND_STRUCT, 16, 8),
            ("7SwiftUI16_FlexFrameLayoutV", None, Some("_$s7SwiftUI16_FlexFrameLayoutVMn"), Some("_$s7SwiftUI16_FlexFrameLayoutVN"), KIND_STRUCT, 32, 8),
            ("7SwiftUI16_OverlayModifierV", None, Some("_$s7SwiftUI16_OverlayModifierVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI17EnvironmentValuesV", Some("_$s7SwiftUI17EnvironmentValuesVMa"), Some("_$s7SwiftUI17EnvironmentValuesVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI18ColorRenderingModeO", Some("_$s7SwiftUI18ColorRenderingModeOMa"), None, None, KIND_ENUM, 8, 8),
            ("7SwiftUI18RoundedCornerStyleO", Some("_$s7SwiftUI18RoundedCornerStyleOMa"), None, None, KIND_ENUM, 8, 8),
            ("7SwiftUI18_AnimationModifierV", None, Some("_$s7SwiftUI18_AnimationModifierVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI18_AspectRatioLayoutV", None, Some("_$s7SwiftUI18_AspectRatioLayoutVMn"), Some("_$s7SwiftUI18_AspectRatioLayoutVN"), KIND_STRUCT, 16, 8),
            ("7SwiftUI18_ColorInvertEffectV", None, Some("_$s7SwiftUI18_ColorInvertEffectVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI18_OpacityShapeStyleV", None, Some("_$s7SwiftUI18_OpacityShapeStyleVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI19BorderedButtonStyleV", Some("_$s7SwiftUI19BorderedButtonStyleVMa"), Some("_$s7SwiftUI19BorderedButtonStyleVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI19EmptyAnimatableDataV", None, Some("_$s7SwiftUI19EmptyAnimatableDataVMn"), Some("_$s7SwiftUI19EmptyAnimatableDataVN"), KIND_STRUCT, 16, 8),
            ("7SwiftUI19PlainTextFieldStyleV", Some("_$s7SwiftUI19PlainTextFieldStyleVMa"), Some("_$s7SwiftUI19PlainTextFieldStyleVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI19SymbolRenderingModeV", Some("_$s7SwiftUI19SymbolRenderingModeVMa"), Some("_$s7SwiftUI19SymbolRenderingModeVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI19_BackgroundModifierV", None, Some("_$s7SwiftUI19_BackgroundModifierVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI19_ConditionalContentV", Some("_$s7SwiftUI19_ConditionalContentVMa"), Some("_$s7SwiftUI19_ConditionalContentVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI19_ConditionalContentV7StorageO", Some("_$s7SwiftUI19_ConditionalContentV7StorageOMa"), Some("_$s7SwiftUI19_ConditionalContentV7StorageOMn"), None, KIND_ENUM, 8, 8),
            ("7SwiftUI20ListItemTintTraitKeyV", None, Some("_$s7SwiftUI20ListItemTintTraitKeyVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI20LocalCoordinateSpaceV", Some("_$s7SwiftUI20LocalCoordinateSpaceVMa"), Some("_$s7SwiftUI20LocalCoordinateSpaceVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI20_HoverRegionModifierV", None, Some("_$s7SwiftUI20_HoverRegionModifierVMn"), Some("_$s7SwiftUI20_HoverRegionModifierVN"), KIND_STRUCT, 16, 8),
            ("7SwiftUI20_MaskAlignmentEffectV", None, Some("_$s7SwiftUI20_MaskAlignmentEffectVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI20_TextFieldStyleLabelV", None, Some("_$s7SwiftUI20_TextFieldStyleLabelVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI21BorderlessButtonStyleV", Some("_$s7SwiftUI21BorderlessButtonStyleVMa"), Some("_$s7SwiftUI21BorderlessButtonStyleVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI21GlobalCoordinateSpaceV", Some("_$s7SwiftUI21GlobalCoordinateSpaceVMa"), None, None, KIND_STRUCT, 16, 8),
            ("7SwiftUI21PinnedScrollableViewsV", Some("_$s7SwiftUI21PinnedScrollableViewsVMa"), None, None, KIND_STRUCT, 16, 8),
            ("7SwiftUI21StrokeBorderShapeViewV", None, Some("_$s7SwiftUI21StrokeBorderShapeViewVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI21_ContentShapeModifierV", None, Some("_$s7SwiftUI21_ContentShapeModifierVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI21_TraitWritingModifierV", Some("_$s7SwiftUI21_TraitWritingModifierVMa"), Some("_$s7SwiftUI21_TraitWritingModifierVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI21_ViewModifier_ContentV", Some("_$s7SwiftUI21_ViewModifier_ContentVMa"), Some("_$s7SwiftUI21_ViewModifier_ContentVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI22HierarchicalShapeStyleV", None, Some("_$s7SwiftUI22HierarchicalShapeStyleVMn"), Some("_$s7SwiftUI22HierarchicalShapeStyleVN"), KIND_STRUCT, 16, 8),
            ("7SwiftUI22PlaceholderContentViewV", None, Some("_$s7SwiftUI22PlaceholderContentViewVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI22_GridAlignmentModifierV", None, Some("_$s7SwiftUI22_GridAlignmentModifierVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI23PopoverAttachmentAnchorO", Some("_$s7SwiftUI23PopoverAttachmentAnchorOMa"), None, None, KIND_ENUM, 8, 8),
            ("7SwiftUI23SafeAreaPaddingModifierV", Some("_$s7SwiftUI23SafeAreaPaddingModifierVMa"), Some("_$s7SwiftUI23SafeAreaPaddingModifierVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI23_CompositingGroupEffectV", None, Some("_$s7SwiftUI23_CompositingGroupEffectVMn"), Some("_$s7SwiftUI23_CompositingGroupEffectVN"), KIND_STRUCT, 16, 8),
            ("7SwiftUI23_SafeAreaIgnoringLayoutV", None, Some("_$s7SwiftUI23_SafeAreaIgnoringLayoutVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI24ButtonStyleConfigurationV5LabelV", Some("_$s7SwiftUI24ButtonStyleConfigurationV5LabelVMa"), Some("_$s7SwiftUI24ButtonStyleConfigurationV5LabelVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI24EnabledTextSelectabilityV", Some("_$s7SwiftUI24EnabledTextSelectabilityVMa"), Some("_$s7SwiftUI24EnabledTextSelectabilityVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI24_BackgroundStyleModifierV", None, Some("_$s7SwiftUI24_BackgroundStyleModifierVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI24_ForegroundStyleModifierV", None, Some("_$s7SwiftUI24_ForegroundStyleModifierVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI24_TagTraitWritingModifierV", Some("_$s7SwiftUI24_TagTraitWritingModifierVMa"), None, None, KIND_STRUCT, 16, 8),
            ("7SwiftUI25CircularProgressViewStyleV", Some("_$s7SwiftUI25CircularProgressViewStyleVMa"), Some("_$s7SwiftUI25CircularProgressViewStyleVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI25_AllowsHitTestingModifierV", None, Some("_$s7SwiftUI25_AllowsHitTestingModifierVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI25_AppearanceActionModifierV", None, Some("_$s7SwiftUI25_AppearanceActionModifierVMn"), Some("_$s7SwiftUI25_AppearanceActionModifierVN"), KIND_STRUCT, 16, 8),
            ("7SwiftUI26NSViewRepresentableContextV", Some("_$s7SwiftUI26NSViewRepresentableContextVMa"), Some("_$s7SwiftUI26NSViewRepresentableContextVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI30_EnvironmentKeyWritingModifierV", None, Some("_$s7SwiftUI30_EnvironmentKeyWritingModifierVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI30_SafeAreaRegionsIgnoringLayoutV", None, Some("_$s7SwiftUI30_SafeAreaRegionsIgnoringLayoutVMn"), Some("_$s7SwiftUI30_SafeAreaRegionsIgnoringLayoutVN"), KIND_STRUCT, 16, 8),
            ("7SwiftUI31AccessibilityAttachmentModifierV", Some("_$s7SwiftUI31AccessibilityAttachmentModifierVMa"), Some("_$s7SwiftUI31AccessibilityAttachmentModifierVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI32_EnvironmentKeyTransformModifierV", None, Some("_$s7SwiftUI32_EnvironmentKeyTransformModifierVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI34_InsettableBackgroundShapeModifierV", None, Some("_$s7SwiftUI34_InsettableBackgroundShapeModifierVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI4FontV", None, Some("_$s7SwiftUI4FontVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI4FontV6DesignO", Some("_$s7SwiftUI4FontV6DesignOMa"), Some("_$s7SwiftUI4FontV6DesignOMn"), None, KIND_ENUM, 8, 8),
            ("7SwiftUI4FormV", None, Some("_$s7SwiftUI4FormVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI4GridV", None, Some("_$s7SwiftUI4GridVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI4ListV", None, Some("_$s7SwiftUI4ListVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI4PathV", None, Some("_$s7SwiftUI4PathVMn"), Some("_$s7SwiftUI4PathVN"), KIND_STRUCT, 16, 8),
            ("7SwiftUI4TextV14TruncationModeO", Some("_$s7SwiftUI4TextV14TruncationModeOMa"), Some("_$s7SwiftUI4TextV14TruncationModeOMn"), None, KIND_ENUM, 8, 8),
            ("7SwiftUI4TextV9LineStyleV7PatternV", Some("_$s7SwiftUI4TextV9LineStyleV7PatternVMa"), None, None, KIND_STRUCT, 16, 8),
            ("7SwiftUI5ColorV13RGBColorSpaceO", Some("_$s7SwiftUI5ColorV13RGBColorSpaceOMa"), None, None, KIND_ENUM, 8, 8),
            ("7SwiftUI5ImageV12ResizingModeO", Some("_$s7SwiftUI5ImageV12ResizingModeOMa"), None, None, KIND_ENUM, 8, 8),
            ("7SwiftUI5ImageV13InterpolationO", Some("_$s7SwiftUI5ImageV13InterpolationOMa"), None, None, KIND_ENUM, 8, 8),
            ("7SwiftUI5ImageV21TemplateRenderingModeO", Some("_$s7SwiftUI5ImageV21TemplateRenderingModeOMa"), Some("_$s7SwiftUI5ImageV21TemplateRenderingModeOMn"), None, KIND_ENUM, 8, 8),
            ("7SwiftUI5LabelV", None, Some("_$s7SwiftUI5LabelVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI6CanvasV", None, Some("_$s7SwiftUI6CanvasVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI6CircleV", None, Some("_$s7SwiftUI6CircleVMn"), Some("_$s7SwiftUI6CircleVN"), KIND_STRUCT, 16, 8),
            ("7SwiftUI6PickerV", None, Some("_$s7SwiftUI6PickerVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI6SpacerV", None, Some("_$s7SwiftUI6SpacerVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI6ToggleV", None, Some("_$s7SwiftUI6ToggleVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI7CapsuleV", None, Some("_$s7SwiftUI7CapsuleVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI7EllipseV", None, Some("_$s7SwiftUI7EllipseVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI7ForEachV", None, Some("_$s7SwiftUI7ForEachVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI7GridRowV", None, Some("_$s7SwiftUI7GridRowVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI7StepperV", None, Some("_$s7SwiftUI7StepperVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI8AnyShapeV", None, Some("_$s7SwiftUI8AnyShapeVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI8BindableV", Some("_$s7SwiftUI8BindableVMa"), Some("_$s7SwiftUI8BindableVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI8GradientV4StopV", None, Some("_$s7SwiftUI8GradientV4StopVMn"), Some("_$s7SwiftUI8GradientV4StopVN"), KIND_STRUCT, 32, 8),
            ("7SwiftUI8GridItemV", Some("_$s7SwiftUI8GridItemVMa"), Some("_$s7SwiftUI8GridItemVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI8GridItemV4SizeO", Some("_$s7SwiftUI8GridItemV4SizeOMa"), None, None, KIND_ENUM, 8, 8),
            ("7SwiftUI8HelpLinkV", None, Some("_$s7SwiftUI8HelpLinkVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI8KeyPressV6ResultO", Some("_$s7SwiftUI8KeyPressV6ResultOMa"), None, None, KIND_ENUM, 8, 8),
            ("7SwiftUI8MaterialV", Some("_$s7SwiftUI8MaterialVMa"), Some("_$s7SwiftUI8MaterialVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI9BlendModeO", Some("_$s7SwiftUI9BlendModeOMa"), None, None, KIND_ENUM, 8, 8),
            ("7SwiftUI9LazyStateV", Some("_$s7SwiftUI9LazyStateVMa"), Some("_$s7SwiftUI9LazyStateVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI9LazyStateV7StorageO", None, Some("_$s7SwiftUI9LazyStateV7StorageOMn"), None, KIND_ENUM, 8, 8),
            ("7SwiftUI9LazyVGridV", None, Some("_$s7SwiftUI9LazyVGridVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI9RectangleV", None, Some("_$s7SwiftUI9RectangleVMn"), None, KIND_STRUCT, 16, 8),
            ("7SwiftUI9TextFieldV", None, Some("_$s7SwiftUI9TextFieldVMn"), None, KIND_STRUCT, 16, 8),
        ];
        for &(mangled, ma, mn, n, kind, sz, align) in specs {
            let rec = alloc_ext_type(mangled, mangled, kind, sz, align);
            if let Some(s) = mn {
                out.push((s, rec.desc as usize));
            }
            if let Some(s) = n {
                out.push((s, rec.meta as usize));
            }
            if let Some(s) = ma {
                let fn_addr = if kind == KIND_ENUM {
                    ma_sui_ext_enum8 as *const () as usize
                } else if sz >= 24 {
                    ma_sui_ext_struct32 as *const () as usize
                } else if mangled.contains("Modifier") || mangled.contains("Content") || mangled.contains("View") || mangled.contains("Shape") || mangled.contains("State") || mangled.contains("Reader") || mangled.contains("Context") || mangled.contains("Bindable") {
                    ma_sui_ext_generic as *const () as usize
                } else {
                    ma_sui_ext_struct16 as *const () as usize
                };
                out.push((s, fn_addr));
            }
        }
        out
    });
    for &(k, v) in types {
        syms.insert(k, v);
    }

    // 3. Conformance descriptors (*Mc), witness tables (*WP), opaque descriptors (*QOMQ),
    //    property descriptors (*vpMV), protocol requirements (*Tq/*Tn/*Tb/*Tl/*TL), enum tags (*FWC)
    static EXT_DESCRIPTORS: OnceLock<Vec<(&'static str, usize)>> = OnceLock::new();
    let descs = EXT_DESCRIPTORS.get_or_init(|| {
        let view_proto = crate::swiftui::swiftui_types().p_view as usize;
        let view_desc = crate::swiftui::swiftui_types().t_any_view.desc as usize;
        let mut out = Vec::new();
        let conf_syms: &[&'static str] = &[
            "_$s7SwiftUI012GestureStateC0Vyxq_GAA0C0AAMc",
            "_$s7SwiftUI10AsyncImageVyxGAA4ViewAAMc",
            "_$s7SwiftUI10ScrollViewVyxGAA0D0AAMc",
            "_$s7SwiftUI10TapGestureVAA0D0AAMc",
            "_$s7SwiftUI10_ShapeViewVyxq_GAA0D0AAMc",
            "_$s7SwiftUI11DragGestureV5ValueVSQAAMc",
            "_$s7SwiftUI11DragGestureVAA0D0AAMc",
            "_$s7SwiftUI11SecureFieldVyxGAA4ViewAAMc",
            "_$s7SwiftUI11_BlurEffectVAA12ViewModifierAAMc",
            "_$s7SwiftUI11_ClipEffectVyxGAA12ViewModifierAAMc",
            "_$s7SwiftUI12ProgressViewVyxq_GAA0D0AAMc",
            "_$s7SwiftUI12_FrameLayoutVAA12ViewModifierAAMc",
            "_$s7SwiftUI12_ScaleEffectVAA12ViewModifierAAMc",
            "_$s7SwiftUI13_EndedGestureVyxGAA0D0AAMc",
            "_$s7SwiftUI13_OffsetEffectVAA12ViewModifierAAMc",
            "_$s7SwiftUI13_ShadowEffectVAA12ViewModifierAAMc",
            "_$s7SwiftUI13_TaskModifierVAA04ViewD0AAMc",
            "_$s7SwiftUI14GeometryReaderVyxGAA4ViewAAMc",
            "_$s7SwiftUI14LinearGradientVAA4ViewAAMc",
            "_$s7SwiftUI14_OpacityEffectVAA12ViewModifierAAMc",
            "_$s7SwiftUI14_PaddingLayoutVAA12ViewModifierAAMc",
            "_$s7SwiftUI14_TaskModifier2VAA12ViewModifierAAMc",
            "_$s7SwiftUI15DisclosureGroupVyxq_GAA4ViewAAMc",
            "_$s7SwiftUI15ModifiedContentVyxq_GAA4ViewA2aERzAA0E8ModifierR_rlMc",
            "_$s7SwiftUI15_ChangedGestureVyxGAA0D0AAMc",
            "_$s7SwiftUI15_PositionLayoutVAA12ViewModifierAAMc",
            "_$s7SwiftUI15_RotationEffectVAA12ViewModifierAAMc",
            "_$s7SwiftUI16GroupedFormStyleVAA0dE0AAMc",
            "_$s7SwiftUI16PlainButtonStyleVAA09PrimitivedE0AAMc",
            "_$s7SwiftUI16RoundedRectangleVAA5ShapeAAMc",
            "_$s7SwiftUI16TagValueTraitKeyVyxGAA05_VieweF0AAMc",
            "_$s7SwiftUI16_FixedSizeLayoutVAA12ViewModifierAAMc",
            "_$s7SwiftUI16_FlexFrameLayoutVAA12ViewModifierAAMc",
            "_$s7SwiftUI16_OverlayModifierVyxGAA04ViewD0AAMc",
            "_$s7SwiftUI18_AnimationModifierVyxGAA04ViewD0AAMc",
            "_$s7SwiftUI18_AspectRatioLayoutVAA12ViewModifierAAMc",
            "_$s7SwiftUI18_OpacityShapeStyleVyxGAA0dE0AAMc",
            "_$s7SwiftUI19BorderedButtonStyleVAA09PrimitivedE0AAMc",
            "_$s7SwiftUI19EmptyAnimatableDataVAA16VectorArithmeticAAMc",
            "_$s7SwiftUI19PlainTextFieldStyleVAA0deF0AAMc",
            "_$s7SwiftUI19_BackgroundModifierVyxGAA04ViewD0AAMc",
            "_$s7SwiftUI19_ConditionalContentVyxq_GAA4ViewA2aERzAaER_rlMc",
            "_$s7SwiftUI20_HoverRegionModifierVAA04ViewE0AAMc",
            "_$s7SwiftUI20_MaskAlignmentEffectVyxGAA12ViewModifierAAMc",
            "_$s7SwiftUI21BorderlessButtonStyleVAA09PrimitivedE0AAMc",
            "_$s7SwiftUI21PinnedScrollableViewsVs9OptionSetAAMc",
            "_$s7SwiftUI21_ContentShapeModifierVyxGAA04ViewE0AAMc",
            "_$s7SwiftUI21_TraitWritingModifierVyxGAA04ViewE0AAMc",
            "_$s7SwiftUI21_ViewModifier_ContentVyxGAA0C0AAMc",
            "_$s7SwiftUI22HierarchicalShapeStyleVAA0dE0AAMc",
            "_$s7SwiftUI22PlaceholderContentViewVyxGAA0E0AAMc",
            "_$s7SwiftUI23SafeAreaPaddingModifierVAA04ViewF0AAMc",
            "_$s7SwiftUI23_CompositingGroupEffectVAA12ViewModifierAAMc",
            "_$s7SwiftUI24ButtonStyleConfigurationV5LabelVAA4ViewAAMc",
            "_$s7SwiftUI24_BackgroundStyleModifierVyxGAA04ViewE0AAMc",
            "_$s7SwiftUI24_ForegroundStyleModifierVyxGAA04ViewE0AAMc",
            "_$s7SwiftUI24_TagTraitWritingModifierVyxGAA04ViewF0AAMc",
            "_$s7SwiftUI25CircularProgressViewStyleVAA0deF0AAMc",
            "_$s7SwiftUI25_AppearanceActionModifierVAA04ViewE0AAMc",
            "_$s7SwiftUI30_EnvironmentKeyWritingModifierVyxGAA04ViewF0AAMc",
            "_$s7SwiftUI30_SafeAreaRegionsIgnoringLayoutVAA12ViewModifierAAMc",
            "_$s7SwiftUI31AccessibilityAttachmentModifierVAA04ViewE0AAMc",
            "_$s7SwiftUI32_EnvironmentKeyTransformModifierVyxGAA04ViewF0AAMc",
            "_$s7SwiftUI34_InsettableBackgroundShapeModifierVyxq_GAA04ViewF0AAMc",
            "_$s7SwiftUI4FormVyxGAA4ViewAAMc",
            "_$s7SwiftUI4GridVyxGAA4ViewAAMc",
            "_$s7SwiftUI4ListVyxq_GAA4ViewAAMc",
            "_$s7SwiftUI4TextVAA4ViewAAMc",
            "_$s7SwiftUI5ColorVAA10ShapeStyleAAMc",
            "_$s7SwiftUI5ColorVAA4ViewAAMc",
            "_$s7SwiftUI5GroupVyxGAA4ViewA2aERzlMc",
            "_$s7SwiftUI5ImageVAA4ViewAAMc",
            "_$s7SwiftUI5LabelVyxq_GAA4ViewAAMc",
            "_$s7SwiftUI6ButtonVyxGAA4ViewAAMc",
            "_$s7SwiftUI6CanvasVyxGAA4ViewAAMc",
            "_$s7SwiftUI6CircleVAA4ViewAAMc",
            "_$s7SwiftUI6CircleVAA5ShapeAAMc",
            "_$s7SwiftUI6PickerVyxq_q0_GAA4ViewAAMc",
            "_$s7SwiftUI6ToggleVyxGAA4ViewAAMc",
            "_$s7SwiftUI7AnyViewVAA0D0AAMc",
            "_$s7SwiftUI7ForEachVyxq_q0_GAA4ViewA2aER0_rlMc",
            "_$s7SwiftUI7StepperVyxGAA4ViewAAMc",
            "_$s7SwiftUI9EmptyViewVAA0D0AAMc",
            "_$s7SwiftUI9LazyVGridVyxGAA4ViewAAMc",
            "_$s7SwiftUI9TextFieldVyxGAA4ViewAAMc",
            "_$s7SwiftUI9TupleViewVyxGAA0D0AAMc",
            "_$ss5NeverO7SwiftUI4ViewACMc",
            "_$s7SwiftUI15MenuPickerStyleVAA0dE0AAWP",
            "_$s7SwiftUI16SidebarListStyleVAA0dE0AAWP",
            "_$s7SwiftUI20LocalCoordinateSpaceVAA0dE8ProtocolAAWP",
            "_$s7SwiftUI21GlobalCoordinateSpaceVAA0dE8ProtocolAAWP",
            "_$s7SwiftUI24EnabledTextSelectabilityVAA0dE0AAWP",
        ];
        for &sym in conf_syms {
            let ptr = Box::into_raw(Box::new([view_proto, view_desc, 0usize, 0usize])) as usize;
            out.push((sym, ptr));
        }
        let qomq_syms: &[&'static str] = &[
            "_$s7SwiftUI4ViewPAAE08progressC5StyleyQrqd__AA08ProgresscE0Rd__lFQOMQ",
            "_$s7SwiftUI4ViewPAAE10fontWeightyQrAA4FontV0E0VSgFQOMQ",
            "_$s7SwiftUI4ViewPAAE10monospacedyQrSbFQOMQ",
            "_$s7SwiftUI4ViewPAAE10onKeyPress_6actionQrAA0E10EquivalentV_AA0eF0V6ResultOyctFQOMQ",
            "_$s7SwiftUI4ViewPAAE11buttonStyleyQrqd__AA015PrimitiveButtonE0Rd__lFQOMQ",
            "_$s7SwiftUI4ViewPAAE11buttonStyleyQrqd__AA06ButtonE0Rd__lFQOMQ",
            "_$s7SwiftUI4ViewPAAE11environmentyQrqd__SgRld__C11Observation10ObservableRd__lFQOMQ",
            "_$s7SwiftUI4ViewPAAE11pickerStyleyQrqd__AA06PickerE0Rd__lFQOMQ",
            "_$s7SwiftUI4ViewPAAE11popoverCore11isPresented16attachmentAnchor10arrowEdges0F10Detachable7contentQrAA7BindingVySbG_AA017PopoverAttachmentI0OAA4EdgeO3SetVSgSbqd__yctAaBRd__lFQOMQ",
            "_$s7SwiftUI4ViewPAAE12labelsHiddenQryFQOMQ",
            "_$s7SwiftUI4ViewPAAE12onTapGesture5count7performQrSi_yyctFQOMQ",
            "_$s7SwiftUI4ViewPAAE13phaseAnimator_7content9animationQrqd_0__qd_1_AA018PlaceholderContentC0VyxG_qd__tcAA9AnimationVSgqd__ctSQRd__7ElementQyd_0_Rsd__STRd_0_AaBRd_1_r1_lFQOMQ",
            "_$s7SwiftUI4ViewPAAE13textSelectionyQrqd__AA17TextSelectabilityRd__lFQOMQ",
            "_$s7SwiftUI4ViewPAAE14textFieldStyleyQrqd__AA04TexteF0Rd__lFQOMQ",
            "_$s7SwiftUI4ViewPAAE16keyboardShortcut_9modifiersQrAA13KeyEquivalentV_AA14EventModifiersVtFQOMQ",
            "_$s7SwiftUI4ViewPAAE16keyboardShortcutyQrAA08KeyboardE0VFQOMQ",
            "_$s7SwiftUI4ViewPAAE17onContinuousHover15coordinateSpace7performQrqd___yAA0F5PhaseOctAA010CoordinateH8ProtocolRd__lFQOMQ",
            "_$s7SwiftUI4ViewPAAE19simultaneousGesture_9includingQrqd___AA0E4MaskVtAA0E0Rd__lFQOMQ",
            "_$s7SwiftUI4ViewPAAE21disableAutocorrectionyQrSbSgFQOMQ",
            "_$s7SwiftUI4ViewPAAE4boldyQrSbFQOMQ",
            "_$s7SwiftUI4ViewPAAE4helpyQrqd__SyRd__lFQOMQ",
            "_$s7SwiftUI4ViewPAAE5alert11isPresented5error7actionsQrAA7BindingVySbG_qd__Sgqd_0_yXEt10Foundation14LocalizedErrorRd__AaBRd_0_r0_lFQOMQ",
            "_$s7SwiftUI4ViewPAAE5alert_11isPresented7actions7messageQrqd___AA7BindingVySbGqd_0_yXEqd_1_yXEtSyRd__AaBRd_0_AaBRd_1_r1_lFQOMQ",
            "_$s7SwiftUI4ViewPAAE5sheet4item9onDismiss7contentQrAA7BindingVyqd__SgG_yycSgqd_0_qd__cts12IdentifiableRd__AaBRd_0_r0_lFQOMQ",
            "_$s7SwiftUI4ViewPAAE6onDrop2of10isTargeted7performQrSay22UniformTypeIdentifiers6UTTypeVG_AA7BindingVySbGSgSbSaySo14NSItemProviderCGctFQOMQ",
            "_$s7SwiftUI4ViewPAAE6onDrop2of8delegateQrSay22UniformTypeIdentifiers6UTTypeVG_AA0E8Delegate_ptFQOMQ",
            "_$s7SwiftUI4ViewPAAE7focused_6equalsQrAA10FocusStateV7BindingVyqd___G_qd__tSHRd__lFQOMQ",
            "_$s7SwiftUI4ViewPAAE7focusedyQrAA10FocusStateV7BindingVySb_GFQOMQ",
            "_$s7SwiftUI4ViewPAAE7popover11isPresented16attachmentAnchor9arrowEdge7contentQrAA7BindingVySbG_AA017PopoverAttachmentH0OAA0J0Oqd__yctAaBRd__lFQOMQ",
            "_$s7SwiftUI4ViewPAAE8onChange2of7initial_Qrqd___Sbyqd___qd__tctSQRd__lFQOMQ",
            "_$s7SwiftUI4ViewPAAE9draggable_7previewQrqd_0_yXA_qd__yXEtAaBRd__16CoreTransferable0G0Rd_0_r0_lFQOMQ",
            "_$s7SwiftUI4ViewPAAE9formStyleyQrqd__AA04FormE0Rd__lFQOMQ",
            "_$s7SwiftUI4ViewPAAE9listStyleyQrqd__AA04ListE0Rd__lFQOMQ",
            "_$s7SwiftUI4ViewPAAE9underline_7pattern5colorQrSb_AA4TextV9LineStyleV7PatternVAA5ColorVSgtFQOMQ",
        ];
        for &sym in qomq_syms {
            // OpaqueTypeDescriptor header (flags=0x03 = OpaqueType, parent=0, underlying=AnyView)
            let ptr = Box::into_raw(Box::new([0x0000_0003usize, 0usize, 0usize, 0usize])) as usize;
            out.push((sym, ptr));
        }
        let req_and_mv_syms: &[&'static str] = &[
            "_$s10NSViewType7SwiftUI0A13RepresentablePTl",
            "_$s11Coordinator7SwiftUI19NSViewRepresentablePTl",
            "_$s11Coordinator7SwiftUI29NSViewControllerRepresentablePTl",
            "_$s14AnimatableData7SwiftUI0A0PTl",
            "_$s20NSViewControllerType7SwiftUI0aB13RepresentablePTl",
            "_$s4Body7SwiftUI11ButtonStylePTl",
            "_$s4Body7SwiftUI12ViewModifierPTl",
            "_$s4Body7SwiftUI4ViewPTl",
            "_$s5Value7SwiftUI14EnvironmentKeyPTl",
            "_$s5_Body7SwiftUI14TextFieldStylePTl",
            "_$s7SwiftUI10AnimatableP05_makeC05value6inputsyAA11_GraphValueVyxGz_AA01_G6InputsVtFZTq",
            "_$s7SwiftUI10AnimatableP0C4DataAC_AA16VectorArithmeticTn",
            "_$s7SwiftUI10AnimatableP14animatableData0cE0QzvMTq",
            "_$s7SwiftUI10AnimatableP14animatableData0cE0QzvgTq",
            "_$s7SwiftUI10AnimatableP14animatableData0cE0QzvsTq",
            "_$s7SwiftUI11ButtonStyleP4BodyAC_AA4ViewTn",
            "_$s7SwiftUI11ButtonStyleP8makeBody13configuration0F0QzAA0cD13ConfigurationV_tFTq",
            "_$s7SwiftUI12DropDelegateP07performC04infoSbAA0C4InfoV_tFTq",
            "_$s7SwiftUI12DropDelegateP08validateC04infoSbAA0C4InfoV_tFTq",
            "_$s7SwiftUI12DropDelegateP10dropExited4infoyAA0C4InfoV_tFTq",
            "_$s7SwiftUI12DropDelegateP11dropEntered4infoyAA0C4InfoV_tFTq",
            "_$s7SwiftUI12DropDelegateP11dropUpdated4infoAA0C8ProposalVSgAA0C4InfoV_tFTq",
            "_$s7SwiftUI12ViewModifierP05_makeC08modifier6inputs4bodyAA01_C7OutputsVAA11_GraphValueVyxG_AA01_C6InputsVAiA01_J0V_ANtctFZTq",
            "_$s7SwiftUI12ViewModifierP05_makeC4List8modifier6inputs4bodyAA01_cF7OutputsVAA11_GraphValueVyxG_AA01_cF6InputsVAiA01_K0V_ANtctFZTq",
            "_$s7SwiftUI12ViewModifierP14_viewListCount6inputs4bodySiSgAA01_cfG6InputsV_AgIXEtFZTq",
            "_$s7SwiftUI12ViewModifierP4BodyAC_AA0C0Tn",
            "_$s7SwiftUI12ViewModifierP4body7content4BodyQzAA01_cD8_ContentVyxG_tFTq",
            "_$s7SwiftUI13NSHostingViewC04rootD0ACyxGx_tcfCTq",
            "_$s7SwiftUI13NSHostingViewC5coder04rootD0ACyxGSgSo7NSCoderC_xtcfCTq",
            "_$s7SwiftUI14EnvironmentKeyP12_valuesEqualySb5ValueQz_AFtFZTq",
            "_$s7SwiftUI14EnvironmentKeyP12defaultValue0F0QzvgZTq",
            "_$s7SwiftUI14TextFieldStyleP5_BodyAC_AA4ViewTn",
            "_$s7SwiftUI14TextFieldStyleP5_body13configuration5_BodyQzAA0cD0VyAA01_cdE5LabelVG_tFTq",
            "_$s7SwiftUI19NSHostingControllerC5coder8rootViewACyxGSgSo7NSCoderC_xtcfCTq",
            "_$s7SwiftUI19NSHostingControllerC8rootViewACyxGx_tcfCTq",
            "_$s7SwiftUI19NSViewRepresentableP04makeC07context0C4TypeQzAA0cD7ContextVyxG_tFTq",
            "_$s7SwiftUI19NSViewRepresentableP06updateC0_7contexty0C4TypeQz_AA0cD7ContextVyxGtFTq",
            "_$s7SwiftUI19NSViewRepresentableP09dismantleC0_11coordinatory0C4TypeQz_11CoordinatorQztFZTq",
            "_$s7SwiftUI19NSViewRepresentableP12sizeThatFits_6nsView7contextSo6CGSizeVSgAA08ProposedI4SizeV_0C4TypeQzAA0cD7ContextVyxGtFTq",
            "_$s7SwiftUI19NSViewRepresentableP14_layoutOptionsyAA013_PlatformViewd6LayoutF0V0C4TypeQzFZTq",
            "_$s7SwiftUI19NSViewRepresentableP15makeCoordinator0F0QzyFTq",
            "_$s7SwiftUI19NSViewRepresentableP19_identifiedViewTree2inAA011_IdentifiedfG0O0C4TypeQz_tFTq",
            "_$s7SwiftUI19NSViewRepresentableP21_overrideLayoutTraits_3foryAA01_fG0Vz_0C4TypeQztFTq",
            "_$s7SwiftUI19NSViewRepresentableP21_overrideSizeThatFits_2in6nsViewySo6CGSizeVz_AA09_ProposedF0V0C4TypeQztFTq",
            "_$s7SwiftUI19NSViewRepresentableP24_modifyBridgedViewInputsyyAA01_gH0VzFZTq",
            "_$s7SwiftUI19NSViewRepresentableP35_invalidatesSizeOnConstraintChangesSbvgZTq",
            "_$s7SwiftUI19NSViewRepresentablePAA4ViewTb",
            "_$s7SwiftUI29NSViewControllerRepresentableP04makecD07context0cD4TypeQzAA0cdE7ContextVyxG_tFTq",
            "_$s7SwiftUI29NSViewControllerRepresentableP06updatecD0_7contexty0cD4TypeQz_AA0cdE7ContextVyxGtFTq",
            "_$s7SwiftUI29NSViewControllerRepresentableP09dismantlecD0_11coordinatory0cD4TypeQz_11CoordinatorQztFZTq",
            "_$s7SwiftUI29NSViewControllerRepresentableP12sizeThatFits_06nsViewD07contextSo6CGSizeVSgAA08ProposedJ4SizeV_0cD4TypeQzAA0cdE7ContextVyxGtFTq",
            "_$s7SwiftUI29NSViewControllerRepresentableP14_layoutOptionsyAA013_PlatformViewe6LayoutG0V0cD4TypeQzFZTq",
            "_$s7SwiftUI29NSViewControllerRepresentableP15makeCoordinator0G0QzyFTq",
            "_$s7SwiftUI29NSViewControllerRepresentableP19_identifiedViewTree2inAA011_IdentifiedgH0O0cD4TypeQz_tFTq",
            "_$s7SwiftUI29NSViewControllerRepresentableP35_invalidatesSizeOnConstraintChangesSbvgZTq",
            "_$s7SwiftUI29NSViewControllerRepresentablePAA4ViewTb",
            "_$s7SwiftUI4ViewP05_makeC04view6inputsAA01_C7OutputsVAA11_GraphValueVyxG_AA01_C6InputsVtFZTq",
            "_$s7SwiftUI4ViewP05_makeC4List4view6inputsAA01_cE7OutputsVAA11_GraphValueVyxG_AA01_cE6InputsVtFZTq",
            "_$s7SwiftUI4ViewP14_viewListCount6inputsSiSgAA01_ceF6InputsV_tFZTq",
            "_$s7SwiftUI5ShapeP12sizeThatFitsySo6CGSizeVAA16ProposedViewSizeVFTq",
            "_$s7SwiftUI5ShapeP23layoutDirectionBehaviorAA06LayouteF0OvgTq",
            "_$s7SwiftUI5ShapeP4path2inAA4PathVSo6CGRectV_tFTq",
            "_$s7SwiftUI5ShapeP4roleAA0C4RoleOvgZTq",
            "_$s7SwiftUI5ShapePAA10AnimatableTb",
            "_$s7SwiftUI5ShapePAA4ViewTb",
            "_$s7SwiftUI17EnvironmentValuesV11colorSchemeAA05ColorF0OvpMV",
            "_$s7SwiftUI17EnvironmentValuesV11controlSizeAA07ControlF0OvpMV",
            "_$s7SwiftUI17EnvironmentValuesV13appearsActiveSbvpMV",
            "_$s7SwiftUI17EnvironmentValuesV14truncationModeAA4TextV010TruncationF0OvpMV",
            "_$s7SwiftUI17EnvironmentValuesV15foregroundColorAA0F0VSgvpMV",
            "_$s7SwiftUI17EnvironmentValuesV15textContentTypeSSSgvpMV",
            "_$s7SwiftUI17EnvironmentValuesV22multilineTextAlignmentAA0fG0OvpMV",
            "_$s7SwiftUI17EnvironmentValuesV4fontAA4FontVSgvpMV",
            "_$s7SwiftUI17EnvironmentValuesV4tintAA13AnyShapeStyleVSgvpMV",
            "_$s7SwiftUI17EnvironmentValuesV7openURLAA13OpenURLActionVvpMV",
            "_$s7SwiftUI17EnvironmentValuesV9isEnabledSbvpMV",
            "_$s7SwiftUI17EnvironmentValuesV9lineLimitSiSgvpMV",
        ];
        for &sym in req_and_mv_syms {
            let ptr = Box::into_raw(Box::new([0usize; 4])) as usize;
            out.push((sym, ptr));
        }
        let fwc_syms: &[(&'static str, usize)] = &[
            ("_$s7SwiftUI11ColorSchemeO4darkyA2CmFWC", 0),
            ("_$s7SwiftUI11ColorSchemeO5lightyA2CmFWC", 1),
            ("_$s7SwiftUI11ControlSizeO4miniyA2CmFWC", 0),
            ("_$s7SwiftUI11ControlSizeO5largeyA2CmFWC", 1),
            ("_$s7SwiftUI11ControlSizeO5smallyA2CmFWC", 2),
            ("_$s7SwiftUI11ControlSizeO7regularyA2CmFWC", 3),
            ("_$s7SwiftUI13DropOperationO4moveyA2CmFWC", 0),
            ("_$s7SwiftUI15AsyncImagePhaseO7successyAcA0D0VcACmFWC", 0),
            ("_$s7SwiftUI15CoordinateSpaceO6globalyA2CmFWC", 0),
            ("_$s7SwiftUI18ColorRenderingModeO9nonLinearyA2CmFWC", 0),
            ("_$s7SwiftUI18RoundedCornerStyleO10continuousyA2CmFWC", 0),
            ("_$s7SwiftUI23PopoverAttachmentAnchorO4rectyAcA0E0V6SourceVySo6CGRectV_GcACmFWC", 0),
            ("_$s7SwiftUI4FontV6DesignO10monospacedyA2EmFWC", 0),
            ("_$s7SwiftUI4TextV14TruncationModeO4tailyA2EmFWC", 0),
            ("_$s7SwiftUI4TextV14TruncationModeO6middleyA2EmFWC", 1),
            ("_$s7SwiftUI5ColorV13RGBColorSpaceO4sRGByA2EmFWC", 0),
            ("_$s7SwiftUI5ColorV13RGBColorSpaceO9displayP3yA2EmFWC", 1),
            ("_$s7SwiftUI5ImageV12ResizingModeO7stretchyA2EmFWC", 0),
            ("_$s7SwiftUI5ImageV13InterpolationO4noneyA2EmFWC", 0),
            ("_$s7SwiftUI5ImageV21TemplateRenderingModeO8originalyA2EmFWC", 0),
            ("_$s7SwiftUI5ImageV21TemplateRenderingModeO8templateyA2EmFWC", 1),
            ("_$s7SwiftUI8GridItemV4SizeO8flexibleyAE12CoreGraphics7CGFloatV_AItcAEmFWC", 0),
            ("_$s7SwiftUI8KeyPressV6ResultO7handledyA2EmFWC", 0),
            ("_$s7SwiftUI8KeyPressV6ResultO7ignoredyA2EmFWC", 1),
            ("_$s7SwiftUI9BlendModeO10plusDarkeryA2CmFWC", 0),
            ("_$s7SwiftUI9BlendModeO11plusLighteryA2CmFWC", 1),
            ("_$s7SwiftUI9BlendModeO8multiplyyA2CmFWC", 2),
            ("_$s7SwiftUI9LazyStateV7StorageO5valueyAEyx_GxcAGmlFWC", 0),
        ];
        for &(sym, tag) in fwc_syms {
            let ptr = Box::into_raw(Box::new(tag)) as usize;
            out.push((sym, ptr));
        }
        out
    });
    for &(k, v) in descs {
        syms.insert(k, v);
    }

    // 4. SwiftUI view builders, modifiers, shapes, environments, and helpers
    #[cfg(target_arch = "x86_64")]
    {
        let special: &[(&'static str, usize)] = &[
            ("_$s7SwiftUI11ColorSchemeO2eeoiySbAC_ACtFZ", crate::swift_entry_addr!(obuntu_aot_suiv_eq_u8)),
            ("_$s7SwiftUI12DropDelegatePAAE08validateC04infoSbAA0C4InfoV_tF", crate::swift_entry_addr!(obuntu_aot_suiv_ret_true)),
            ("_$s7SwiftUI13withAnimationyxAA0D0VSg_xyKXEtKlF", crate::swift_entry_addr!(obuntu_aot_suiv_with_animation)),
            ("_$s7SwiftUI14EnvironmentKeyPAASQ5ValueRpzrlE12_valuesEqualySbAE_AEtFZ", crate::swift_entry_addr!(obuntu_aot_suiv_ret_true)),
            ("_$s7SwiftUI17EnvironmentValuesV13appearsActiveSbvg", crate::swift_entry_addr!(obuntu_aot_suiv_ret_true)),
            ("_$s7SwiftUI17EnvironmentValuesV9isEnabledSbvg", crate::swift_entry_addr!(obuntu_aot_suiv_ret_true)),
            ("_$s7SwiftUI18LocalizedStringKeyV13stringLiteralACSS_tcfC", crate::swift_entry_addr!(obuntu_aot_suiv_loc_key)),
            ("_$s7SwiftUI29NSViewControllerRepresentablePAAE35_invalidatesSizeOnConstraintChangesSbvgZ", crate::swift_entry_addr!(obuntu_aot_suiv_ret_false)),
            ("_$s7SwiftUI3LogO013runtimeIssuesC0So9OS_os_logCvgZ", crate::swift_entry_addr!(obuntu_aot_suiv_log)),
            ("_$s7SwiftUI4PathV02cgC0So9CGPathRefavg", crate::swift_entry_addr!(obuntu_aot_suiv_direct_zero)),
            ("_$s7SwiftUI4TextV10fontWeightyAcA4FontV0E0VSgF", crate::swift_entry_addr!(obuntu_aot_suiv_text_passthru)),
            ("_$s7SwiftUI4TextV15foregroundColoryAcA0E0VSgF", crate::swift_entry_addr!(obuntu_aot_suiv_text_passthru)),
            ("_$s7SwiftUI4TextV15foregroundStyleyACxAA05ShapeE0RzlF", crate::swift_entry_addr!(obuntu_aot_suiv_text_passthru)),
            ("_$s7SwiftUI4TextV15monospacedDigitACyF", crate::swift_entry_addr!(obuntu_aot_suiv_text_passthru)),
            ("_$s7SwiftUI4TextV4fontyAcA4FontVSgF", crate::swift_entry_addr!(obuntu_aot_suiv_text_passthru)),
            ("_$s7SwiftUI4TextV_9tableName6bundle7commentAcA18LocalizedStringKeyV_SSSgSo8NSBundleCSgs06StaticI0VSgtcfC", crate::swift_entry_addr!(obuntu_aot_suiv_text_loc)),
            ("_$s7SwiftUI4TextVyAC10Foundation16AttributedStringVcfC", crate::swift_entry_addr!(obuntu_aot_suiv_text_attr)),
            ("_$s7SwiftUI4TextVyACxcSyRzlufC", crate::swift_entry_addr!(obuntu_aot_suiv_text_proto)),
            ("_$s7SwiftUI8DropInfoV13itemProviders3forSaySo14NSItemProviderCGSay22UniformTypeIdentifiers6UTTypeVG_tF", crate::swift_entry_addr!(obuntu_aot_suiv_empty_array)),
            ("_$sSo7NSColorC7SwiftUIEyAbC5ColorVcfC", crate::swift_entry_addr!(obuntu_aot_suiv_nscolor_from_color)),
        ];
        for &(k, v) in special {
            syms.insert(k, v);
        }

        let indirect_addr = crate::swift_entry_addr!(obuntu_aot_suiv_indirect_view);
        let indirect_syms: &[&'static str] = &[
            "_$s7SwiftUI10AsyncImageV3url5scale11transaction7contentACyxG10Foundation3URLVSg_12CoreGraphics7CGFloatVAA11TransactionVxAA0cD5PhaseOctcfC",
            "_$s7SwiftUI10ScrollViewV_15showsIndicators7contentACyxGAA4AxisO3SetV_SbxyXEtcfC",
            "_$s7SwiftUI10_ShapeViewV5shape5style9fillStyleACyxq_Gx_q_AA04FillH0VtcfC",
            "_$s7SwiftUI11SecureFieldVA2A4TextVRszrlE_4text6promptACyAEGAA18LocalizedStringKeyV_AA7BindingVySSGAESgtcfC",
            "_$s7SwiftUI12ProgressViewV5value5totalACyAA05EmptyD0VAGGqd__Sg_qd__tcAGRszAGRs_SBRd__lufC",
            "_$s7SwiftUI12ViewModifierPAAE05_makeC08modifier6inputs4bodyAA01_C7OutputsVAA11_GraphValueVyxG_AA01_C6InputsVAiA01_J0V_ANtctFZ",
            "_$s7SwiftUI12ViewModifierPAAE05_makeC4List8modifier6inputs4bodyAA01_cF7OutputsVAA11_GraphValueVyxG_AA01_cF6InputsVAiA01_K0V_ANtctFZ",
            "_$s7SwiftUI14GeometryReaderV7contentACyxGxAA0C5ProxyVc_tcfC",
            "_$s7SwiftUI14LabeledContentVA2A4ViewRzAaDR_rlE7content5labelACyxq_Gq_yXE_xyXEtcfC",
            "_$s7SwiftUI15DisclosureGroupV7content5labelACyxq_Gq_yc_xyXEtcfC",
            "_$s7SwiftUI17EnvironmentValuesVy5ValueQzxmcAA0C3KeyRzluig",
            "_$s7SwiftUI17EnvironmentValuesVy5ValueQzxmcAA0C3KeyRzluis",
            "_$s7SwiftUI29NSViewControllerRepresentablePAAE13_makeViewList4view6inputsAA01_gH7OutputsVAA11_GraphValueVyxG_AA01_gH6InputsVtFZ",
            "_$s7SwiftUI29NSViewControllerRepresentablePAAE9_makeView4view6inputsAA01_G7OutputsVAA11_GraphValueVyxG_AA01_G6InputsVtFZ",
            "_$s7SwiftUI4FormV7contentACyxGxyXE_tcfC",
            "_$s7SwiftUI4ListV9selection7contentACyxq_GAA7BindingVyxSgGSg_q_yXEtcfC",
            "_$s7SwiftUI4ListVAAs5NeverORszrlE7contentACyAEq_Gq_yXE_tcfC",
            "_$s7SwiftUI4ViewPAAE05_makeC04view6inputsAA01_C7OutputsVAA11_GraphValueVyxG_AA01_C6InputsVtFZ",
            "_$s7SwiftUI4ViewPAAE05_makeC4List4view6inputsAA01_cE7OutputsVAA11_GraphValueVyxG_AA01_cE6InputsVtFZ",
            "_$s7SwiftUI4ViewPAAE08progressC5StyleyQrqd__AA08ProgresscE0Rd__lF",
            "_$s7SwiftUI4ViewPAAE10fontWeightyQrAA4FontV0E0VSgF",
            "_$s7SwiftUI4ViewPAAE10monospacedyQrSbF",
            "_$s7SwiftUI4ViewPAAE10onKeyPress_6actionQrAA0E10EquivalentV_AA0eF0V6ResultOyctF",
            "_$s7SwiftUI4ViewPAAE11buttonStyleyQrqd__AA015PrimitiveButtonE0Rd__lF",
            "_$s7SwiftUI4ViewPAAE11buttonStyleyQrqd__AA06ButtonE0Rd__lF",
            "_$s7SwiftUI4ViewPAAE11environmentyQrqd__SgRld__C11Observation10ObservableRd__lF",
            "_$s7SwiftUI4ViewPAAE11onDisappear7performQryycSg_tF",
            "_$s7SwiftUI4ViewPAAE11pickerStyleyQrqd__AA06PickerE0Rd__lF",
            "_$s7SwiftUI4ViewPAAE11popoverCore11isPresented16attachmentAnchor10arrowEdges0F10Detachable7contentQrAA7BindingVySbG_AA017PopoverAttachmentI0OAA4EdgeO3SetVSgSbqd__yctAaBRd__lF",
            "_$s7SwiftUI4ViewPAAE12labelsHiddenQryF",
            "_$s7SwiftUI4ViewPAAE12onTapGesture5count7performQrSi_yyctF",
            "_$s7SwiftUI4ViewPAAE13phaseAnimator_7content9animationQrqd_0__qd_1_AA018PlaceholderContentC0VyxG_qd__tcAA9AnimationVSgqd__ctSQRd__7ElementQyd_0_Rsd__STRd_0_AaBRd_1_r1_lF",
            "_$s7SwiftUI4ViewPAAE13textSelectionyQrqd__AA17TextSelectabilityRd__lF",
            "_$s7SwiftUI4ViewPAAE14textFieldStyleyQrqd__AA04TexteF0Rd__lF",
            "_$s7SwiftUI4ViewPAAE15ignoresSafeArea_5edgesQrAA0eF7RegionsV_AA4EdgeO3SetVtF",
            "_$s7SwiftUI4ViewPAAE16keyboardShortcut_9modifiersQrAA13KeyEquivalentV_AA14EventModifiersVtF",
            "_$s7SwiftUI4ViewPAAE16keyboardShortcutyQrAA08KeyboardE0VF",
            "_$s7SwiftUI4ViewPAAE17onContinuousHover15coordinateSpace7performQrqd___yAA0F5PhaseOctAA010CoordinateH8ProtocolRd__lF",
            "_$s7SwiftUI4ViewPAAE19accessibilityHiddenyAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGSbF",
            "_$s7SwiftUI4ViewPAAE19simultaneousGesture_9includingQrqd___AA0E4MaskVtAA0E0Rd__lF",
            "_$s7SwiftUI4ViewPAAE21disableAutocorrectionyQrSbSgF",
            "_$s7SwiftUI4ViewPAAE23accessibilityIdentifieryAA15ModifiedContentVyxAA31AccessibilityAttachmentModifierVGSSF",
            "_$s7SwiftUI4ViewPAAE4boldyQrSbF",
            "_$s7SwiftUI4ViewPAAE4helpyQrqd__SyRd__lF",
            "_$s7SwiftUI4ViewPAAE5alert11isPresented5error7actionsQrAA7BindingVySbG_qd__Sgqd_0_yXEt10Foundation14LocalizedErrorRd__AaBRd_0_r0_lF",
            "_$s7SwiftUI4ViewPAAE5alert_11isPresented7actions7messageQrqd___AA7BindingVySbGqd_0_yXEqd_1_yXEtSyRd__AaBRd_0_AaBRd_1_r1_lF",
            "_$s7SwiftUI4ViewPAAE5frame5width6height9alignmentQr12CoreGraphics7CGFloatVSg_AkA9AlignmentVtF",
            "_$s7SwiftUI4ViewPAAE5frame8minWidth05idealF003maxF00E6Height0gI00hI09alignmentQr12CoreGraphics7CGFloatVSg_A5oA9AlignmentVtF",
            "_$s7SwiftUI4ViewPAAE5sheet4item9onDismiss7contentQrAA7BindingVyqd__SgG_yycSgqd_0_qd__cts12IdentifiableRd__AaBRd_0_r0_lF",
            "_$s7SwiftUI4ViewPAAE6offset1x1yQr12CoreGraphics7CGFloatV_AItF",
            "_$s7SwiftUI4ViewPAAE6onDrop2of10isTargeted7performQrSay22UniformTypeIdentifiers6UTTypeVG_AA7BindingVySbGSgSbSaySo14NSItemProviderCGctF",
            "_$s7SwiftUI4ViewPAAE6onDrop2of8delegateQrSay22UniformTypeIdentifiers6UTTypeVG_AA0E8Delegate_ptF",
            "_$s7SwiftUI4ViewPAAE7focused_6equalsQrAA10FocusStateV7BindingVyqd___G_qd__tSHRd__lF",
            "_$s7SwiftUI4ViewPAAE7focusedyQrAA10FocusStateV7BindingVySb_GF",
            "_$s7SwiftUI4ViewPAAE7popover11isPresented16attachmentAnchor9arrowEdge7contentQrAA7BindingVySbG_AA017PopoverAttachmentH0OAA0J0Oqd__yctAaBRd__lF",
            "_$s7SwiftUI4ViewPAAE8modifieryAA15ModifiedContentVyxqd__Gqd__lF",
            "_$s7SwiftUI4ViewPAAE8onAppear7performQryycSg_tF",
            "_$s7SwiftUI4ViewPAAE8onChange2of7initial_Qrqd___Sbyqd___qd__tctSQRd__lF",
            "_$s7SwiftUI4ViewPAAE9draggable_7previewQrqd_0_yXA_qd__yXEtAaBRd__16CoreTransferable0G0Rd_0_r0_lF",
            "_$s7SwiftUI4ViewPAAE9fixedSize10horizontal8verticalQrSb_SbtF",
            "_$s7SwiftUI4ViewPAAE9formStyleyQrqd__AA04FormE0Rd__lF",
            "_$s7SwiftUI4ViewPAAE9listStyleyQrqd__AA04ListE0Rd__lF",
            "_$s7SwiftUI4ViewPAAE9underline_7pattern5colorQrSb_AA4TextV9LineStyleV7PatternVAA5ColorVSgtF",
            "_$s7SwiftUI5LabelVA2A4TextVRszAA5ImageVRs_rlE_06systemE0ACyAeGGqd___SStcSyRd__lufC",
            "_$s7SwiftUI5ShapePAAE13_makeViewList4view6inputsAA01_eF7OutputsVAA11_GraphValueVyxG_AA01_eF6InputsVtFZ",
            "_$s7SwiftUI5ShapePAAE4bodyAA01_C4ViewVyxAA15ForegroundStyleVGvg",
            "_$s7SwiftUI5ShapePAAE9_makeView4view6inputsAA01_E7OutputsVAA11_GraphValueVyxG_AA01_E6InputsVtFZ",
            "_$s7SwiftUI6ButtonV6action5labelACyxGyyc_xyXEtcfC",
            "_$s7SwiftUI6ButtonVA2A4TextVRszrlE_4role6actionACyAEGqd___AA0C4RoleVSgyyctcSyRd__lufC",
            "_$s7SwiftUI6ButtonVA2A4TextVRszrlE_6actionACyAEGqd___yyctcSyRd__lufC",
            "_$s7SwiftUI6CanvasVA2A9EmptyViewVRszrlE6opaque9colorMode21rendersAsynchronously8rendererACyAEGSb_AA014ColorRenderingH0OSbyAA15GraphicsContextVz_So6CGSizeVtctcfC",
            "_$s7SwiftUI6PickerVA2A4TextVRszrlE_9selection7contentACyAEq_q0_GAA18LocalizedStringKeyV_AA7BindingVyq_Gq0_yXEtcfC",
            "_$s7SwiftUI6ToggleV4isOn5labelACyxGAA7BindingVySbG_xyXEtcfC",
            "_$s7SwiftUI6ZStackV9alignment7contentACyxGAA9AlignmentV_xyXEtcfC",
            "_$s7SwiftUI7ForEachVA2A4ViewR0_rlE_2id7contentACyxq_q0_Gx_s7KeyPathCy7ElementQzq_Gq0_AKctcfC",
            "_$s7SwiftUI7ForEachVAA7Element_2IDQZRs_AA4ViewR0_s12IdentifiableADRpzrlE_7contentACyxq_q0_Gx_q0_AIctcfC",
            "_$s7SwiftUI7ForEachVAA7Element_2IDQZRs_s12IdentifiableADRpzrlE6create_7contentACyxq_q0_Gx_q0_AHctFZ",
            "_$s7SwiftUI7ForEachVAAE6create_2id7contentACyxq_q0_Gx_s7KeyPathCy7ElementQzq_Gq0_AKctFZ",
            "_$s7SwiftUI7GesturePAAE7onEndedyAA01_eC0VyxGy5ValueQzcF",
            "_$s7SwiftUI7GesturePAASQ5ValueRpzrlE9onChangedyAA01_fC0VyxGyAEcF",
            "_$s7SwiftUI7StepperVA2A4TextVRszrlE_11onIncrement0E9Decrement0E14EditingChangedACyAEGAA18LocalizedStringKeyV_yycSgALySbctcfC",
            "_$s7SwiftUI9LazyVGridV7columns9alignment7spacing11pinnedViews7contentACyxGSayAA8GridItemVG_AA19HorizontalAlignmentV12CoreGraphics7CGFloatVSgAA016PinnedScrollableI0VxyXEtcfC",
            "_$s7SwiftUI9TextFieldVA2A0C0VRszrlE_4text16onEditingChanged0F6CommitACyAEGAA18LocalizedStringKeyV_AA7BindingVySSGySbcyyctcfC",
            "_$s7SwiftUI9TextFieldVA2A0C0VRszrlE_4text6promptACyAEGAA18LocalizedStringKeyV_AA7BindingVySSGAESgtcfC",
            "_$s7SwiftUI9TextFieldVA2A0C0VRszrlE_5value9formatter16onEditingChanged0G6CommitACyAEGAA18LocalizedStringKeyV_AA7BindingVyqd__GSo11NSFormatterCySbcyyctclufC",
            "_$s7SwiftUI9TupleViewVyACyxGxcfC",
        ];
        for &sym in indirect_syms {
            syms.insert(sym, indirect_addr);
        }

        let direct_addr = crate::swift_entry_addr!(obuntu_aot_suiv_direct_zero);
        let direct_syms: &[&'static str] = &[
            "_$s7SwiftUI10AnimatablePA2A05EmptyC4DataV0cE0RtzrlE010animatableE0AEvM",
            "_$s7SwiftUI10AnimatablePA2A05EmptyC4DataV0cE0RtzrlE05_makeC05value6inputsyAA11_GraphValueVyxGz_AA01_I6InputsVtFZ",
            "_$s7SwiftUI10ButtonRoleV6cancelACvgZ",
            "_$s7SwiftUI10EdgeInsetsV4_allAC12CoreGraphics7CGFloatV_tcfC",
            "_$s7SwiftUI10TapGestureV5countACSi_tcfC",
            "_$s7SwiftUI11DragGestureV15minimumDistance15coordinateSpaceAC12CoreGraphics7CGFloatV_xtcAA010CoordinateH8ProtocolRzlufC",
            "_$s7SwiftUI11DragGestureV5ValueV11translationSo6CGSizeVvg",
            "_$s7SwiftUI11GestureMaskV3allACvgZ",
            "_$s7SwiftUI11StrokeStyleV9lineWidth0E3Cap0E4Join10miterLimit4dash0K5PhaseAC12CoreGraphics7CGFloatV_So06CGLineG0VSo0pH0VALSayALGALtcfC",
            "_$s7SwiftUI12DropProposalV9operationAcA0C9OperationO_tcfC",
            "_$s7SwiftUI12ListItemTintV5fixedyAcA5ColorVFZ",
            "_$s7SwiftUI12ProgressViewVA2A05EmptyD0VRs_rlEACyA2EGycAERszrlufC",
            "_$s7SwiftUI12ViewModifierPAAE14_viewListCount6inputs4bodySiSgAA01_cfG6InputsV_AgIXEtFZ",
            "_$s7SwiftUI12_FrameLayoutV5width6height9alignmentAC12CoreGraphics7CGFloatVSg_AjA9AlignmentVtcfC",
            "_$s7SwiftUI13AnyShapeStyleVyACxcAA0dE0RzlufC",
            "_$s7SwiftUI13GeometryProxyV4sizeSo6CGSizeVvg",
            "_$s7SwiftUI13GeometryProxyV5frame2inSo6CGRectVAA15CoordinateSpaceO_tF",
            "_$s7SwiftUI13GeometryProxyV5frame2inSo6CGRectVx_tAA23CoordinateSpaceProtocolRzlF",
            "_$s7SwiftUI13KeyEquivalentV10rightArrowACvgZ",
            "_$s7SwiftUI13KeyEquivalentV30extendedGraphemeClusterLiteralACSJ_tcfC",
            "_$s7SwiftUI13KeyEquivalentV6escapeACvgZ",
            "_$s7SwiftUI13KeyEquivalentV6returnACvgZ",
            "_$s7SwiftUI13KeyEquivalentV9leftArrowACvgZ",
            "_$s7SwiftUI13OpenURLActionV14callAsFunctionyy10Foundation3URLVF",
            "_$s7SwiftUI14EventModifiersV5shiftACvgZ",
            "_$s7SwiftUI14EventModifiersV8rawValueACSi_tcfC",
            "_$s7SwiftUI14LinearGradientV8gradient10startPoint03endG0AcA0D0V_AA04UnitG0VAJtcfC",
            "_$s7SwiftUI14RadialGradientV8gradient6center11startRadius03endH0AcA0D0V_AA9UnitPointV12CoreGraphics7CGFloatVANtcfC",
            "_$s7SwiftUI14_TaskModifier2V4name18executorPreference8priority6actionACSS_Sch_pSgScPyyYaYAcntcfC",
            "_$s7SwiftUI15AngularGradientV8gradient6center5angleAcA0D0V_AA9UnitPointVAA5AngleVtcfC",
            "_$s7SwiftUI15GraphicsContextV4draw_2in5styleyAC13ResolvedImageV_So6CGRectVAA9FillStyleVtF",
            "_$s7SwiftUI15GraphicsContextV6stroke_4with9lineWidthyAA4PathV_AC7ShadingV04CoreC07CGFloatVtF",
            "_$s7SwiftUI15GraphicsContextV7ShadingV5coloryAeA5ColorVFZ",
            "_$s7SwiftUI15GraphicsContextV7resolveyAC13ResolvedImageVAA0G0VF",
            "_$s7SwiftUI15GraphicsContextV9blendModeAC05BlendF0Vvs",
            "_$s7SwiftUI15MenuPickerStyleVACycfC",
            "_$s7SwiftUI15SafeAreaRegionsV3allACvgZ",
            "_$s7SwiftUI16KeyboardShortcutV12cancelActionACvgZ",
            "_$s7SwiftUI16KeyboardShortcutV13defaultActionACvgZ",
            "_$s7SwiftUI16KeyboardShortcutV_9modifiersAcA13KeyEquivalentV_AA14EventModifiersVtcfC",
            "_$s7SwiftUI16PlainButtonStyleVACycfC",
            "_$s7SwiftUI16SidebarListStyleVACycfC",
            "_$s7SwiftUI16_FlexFrameLayoutV8minWidth05idealG003maxG00F6Height0hJ00iJ09alignmentAC12CoreGraphics7CGFloatVSg_A5nA9AlignmentVtcfC",
            "_$s7SwiftUI17EnvironmentValuesV11colorSchemeAA05ColorF0Ovg",
            "_$s7SwiftUI17EnvironmentValuesV11colorSchemeAA05ColorF0Ovs",
            "_$s7SwiftUI17EnvironmentValuesV11controlSizeAA07ControlF0Ovg",
            "_$s7SwiftUI17EnvironmentValuesV11controlSizeAA07ControlF0Ovs",
            "_$s7SwiftUI17EnvironmentValuesV13appearsActiveSbvs",
            "_$s7SwiftUI17EnvironmentValuesV14truncationModeAA4TextV010TruncationF0Ovg",
            "_$s7SwiftUI17EnvironmentValuesV14truncationModeAA4TextV010TruncationF0Ovs",
            "_$s7SwiftUI17EnvironmentValuesV15foregroundColorAA0F0VSgvg",
            "_$s7SwiftUI17EnvironmentValuesV15foregroundColorAA0F0VSgvs",
            "_$s7SwiftUI17EnvironmentValuesV15textContentTypeSSSgvg",
            "_$s7SwiftUI17EnvironmentValuesV15textContentTypeSSSgvs",
            "_$s7SwiftUI17EnvironmentValuesV22multilineTextAlignmentAA0fG0Ovg",
            "_$s7SwiftUI17EnvironmentValuesV22multilineTextAlignmentAA0fG0Ovs",
            "_$s7SwiftUI17EnvironmentValuesV4fontAA4FontVSgvg",
            "_$s7SwiftUI17EnvironmentValuesV4fontAA4FontVSgvs",
            "_$s7SwiftUI17EnvironmentValuesV4tintAA13AnyShapeStyleVSgvg",
            "_$s7SwiftUI17EnvironmentValuesV4tintAA13AnyShapeStyleVSgvs",
            "_$s7SwiftUI17EnvironmentValuesV7openURLAA13OpenURLActionVvg",
            "_$s7SwiftUI17EnvironmentValuesV7openURLAA13OpenURLActionVvs",
            "_$s7SwiftUI17EnvironmentValuesV9isEnabledSbvs",
            "_$s7SwiftUI17EnvironmentValuesV9lineLimitSiSgvg",
            "_$s7SwiftUI17EnvironmentValuesV9lineLimitSiSgvs",
            "_$s7SwiftUI17EnvironmentValuesVACycfC",
            "_$s7SwiftUI17VerticalAlignmentV3topACvgZ",
            "_$s7SwiftUI17VerticalAlignmentV6centerACvgZ",
            "_$s7SwiftUI19BorderedButtonStyleVACycfC",
            "_$s7SwiftUI19HorizontalAlignmentV6centerACvgZ",
            "_$s7SwiftUI19HorizontalAlignmentV7leadingACvgZ",
            "_$s7SwiftUI19HorizontalAlignmentV8trailingACvgZ",
            "_$s7SwiftUI19NSViewRepresentablePAAE09dismantleC0_11coordinatory0C4TypeQz_11CoordinatorQztFZ",
            "_$s7SwiftUI19NSViewRepresentablePAAE12sizeThatFits_6nsView7contextSo6CGSizeVSgAA08ProposedI4SizeV_0C4TypeQzAA0cD7ContextVyxGtF",
            "_$s7SwiftUI19NSViewRepresentablePAAE13_makeViewList4view6inputsAA01_fG7OutputsVAA11_GraphValueVyxG_AA01_fG6InputsVtFZ",
            "_$s7SwiftUI19NSViewRepresentablePAAE14_layoutOptionsyAA013_PlatformViewd6LayoutF0V0C4TypeQzFZ",
            "_$s7SwiftUI19NSViewRepresentablePAAE19_identifiedViewTree2inAA011_IdentifiedfG0O0C4TypeQz_tF",
            "_$s7SwiftUI19NSViewRepresentablePAAE21_overrideLayoutTraits_3foryAA01_fG0Vz_0C4TypeQztF",
            "_$s7SwiftUI19NSViewRepresentablePAAE21_overrideSizeThatFits_2in6nsViewySo6CGSizeVz_AA09_ProposedF0V0C4TypeQztF",
            "_$s7SwiftUI19NSViewRepresentablePAAE24_modifyBridgedViewInputsyyAA01_gH0VzFZ",
            "_$s7SwiftUI19NSViewRepresentablePAAE35_invalidatesSizeOnConstraintChangesSbvgZ",
            "_$s7SwiftUI19NSViewRepresentablePAAE4bodys5NeverOvg",
            "_$s7SwiftUI19NSViewRepresentablePAAE9_makeView4view6inputsAA01_F7OutputsVAA11_GraphValueVyxG_AA01_F6InputsVtFZ",
            "_$s7SwiftUI19NSViewRepresentablePAAyt11CoordinatorRtzrlE04makeE0yyF",
            "_$s7SwiftUI19PlainTextFieldStyleVACycfC",
            "_$s7SwiftUI19SymbolRenderingModeV12hierarchicalACvgZ",
            "_$s7SwiftUI20RectangleCornerRadiiV7topLeft0F5Right06bottomH00iG0AC12CoreGraphics7CGFloatV_A3JtcfC",
            "_$s7SwiftUI21BorderlessButtonStyleVACycfC",
            "_$s7SwiftUI22HierarchicalShapeStyleV10quaternaryACvgZ",
            "_$s7SwiftUI22HierarchicalShapeStyleV7primaryACvgZ",
            "_$s7SwiftUI22HierarchicalShapeStyleV7quinaryACvgZ",
            "_$s7SwiftUI22HierarchicalShapeStyleV8tertiaryACvgZ",
            "_$s7SwiftUI22HierarchicalShapeStyleV9secondaryACvgZ",
            "_$s7SwiftUI23CoordinateSpaceProtocolPA2A05LocalcD0VRszrlE5localAEvgZ",
            "_$s7SwiftUI23CoordinateSpaceProtocolPA2A06GlobalcD0VRszrlE6globalAEvgZ",
            "_$s7SwiftUI23SafeAreaPaddingModifierV5edges6insetsAcA4EdgeO3SetV_AA0I6InsetsVSgtcfC",
            "_$s7SwiftUI24ButtonStyleConfigurationV5labelAC5LabelVvg",
            "_$s7SwiftUI24ButtonStyleConfigurationV9isPressedSbvg",
            "_$s7SwiftUI24EnabledTextSelectabilityVACycfC",
            "_$s7SwiftUI25CircularProgressViewStyleVACycfC",
            "_$s7SwiftUI26NSViewRepresentableContextV11coordinator11CoordinatorQzvg",
            "_$s7SwiftUI29NSViewControllerRepresentablePAAE09dismantlecD0_11coordinatory0cD4TypeQz_11CoordinatorQztFZ",
            "_$s7SwiftUI29NSViewControllerRepresentablePAAE12sizeThatFits_06nsViewD07contextSo6CGSizeVSgAA08ProposedJ4SizeV_0cD4TypeQzAA0cdE7ContextVyxGtF",
            "_$s7SwiftUI29NSViewControllerRepresentablePAAE14_layoutOptionsyAA013_PlatformViewe6LayoutG0V0cD4TypeQzFZ",
            "_$s7SwiftUI29NSViewControllerRepresentablePAAE19_identifiedViewTree2inAA011_IdentifiedgH0O0cD4TypeQz_tF",
            "_$s7SwiftUI29NSViewControllerRepresentablePAAE4bodys5NeverOvg",
            "_$s7SwiftUI29NSViewControllerRepresentablePAAyt11CoordinatorRtzrlE04makeF0yyF",
            "_$s7SwiftUI4AxisO3SetV8verticalAEvgZ",
            "_$s7SwiftUI4EdgeO3SetV10horizontalAEvgZ",
            "_$s7SwiftUI4EdgeO3SetV3allAEvgZ",
            "_$s7SwiftUI4EdgeO3SetV3topAEvgZ",
            "_$s7SwiftUI4EdgeO3SetV6bottomAEvgZ",
            "_$s7SwiftUI4EdgeO3SetV7leadingAEvgZ",
            "_$s7SwiftUI4EdgeO3SetV8rawValueAEs4Int8V_tcfC",
            "_$s7SwiftUI4EdgeO3SetV8trailingAEvgZ",
            "_$s7SwiftUI4EdgeO3SetV8verticalAEvgZ",
            "_$s7SwiftUI4EdgeO3SetVyAeCcfC",
            "_$s7SwiftUI4FontV11subheadlineACvgZ",
            "_$s7SwiftUI4FontV4bodyACvgZ",
            "_$s7SwiftUI4FontV4boldACyF",
            "_$s7SwiftUI4FontV5titleACvgZ",
            "_$s7SwiftUI4FontV6WeightV6mediumAEvgZ",
            "_$s7SwiftUI4FontV6WeightV7regularAEvgZ",
            "_$s7SwiftUI4FontV6WeightV8semiboldAEvgZ",
            "_$s7SwiftUI4FontV6system4size6weight6designAC12CoreGraphics7CGFloatV_AC6WeightVSgAC6DesignOSgtFZ",
            "_$s7SwiftUI4FontV6title3ACvgZ",
            "_$s7SwiftUI4FontV6weightyA2C6WeightVF",
            "_$s7SwiftUI4FontV7calloutACvgZ",
            "_$s7SwiftUI4FontV7captionACvgZ",
            "_$s7SwiftUI4FontV8caption2ACvgZ",
            "_$s7SwiftUI4FontV8headlineACvgZ",
            "_$s7SwiftUI4PathV10addEllipse2in9transformySo6CGRectV_So17CGAffineTransformVtF",
            "_$s7SwiftUI4PathV11roundedRect11cornerRadii5styleACSo6CGRectV_AA015RectangleCornerG0VAA07RoundedK5StyleOtcfC",
            "_$s7SwiftUI4PathV11subtracting_6eoFillA2C_SbtF",
            "_$s7SwiftUI4PathV12closeSubpathyyF",
            "_$s7SwiftUI4PathV4move2toySo7CGPointV_tF",
            "_$s7SwiftUI4PathV6addArc6center6radius10startAngle03endI09clockwise9transformySo7CGPointV_12CoreGraphics7CGFloatVAA0I0VAQSbSo17CGAffineTransformVtF",
            "_$s7SwiftUI4PathV7addLine2toySo7CGPointV_tF",
            "_$s7SwiftUI4PathV7addRect_9transformySo6CGRectV_So17CGAffineTransformVtF",
            "_$s7SwiftUI4PathV8addCurve2to8control18control2ySo7CGPointV_A2ItF",
            "_$s7SwiftUI4PathV9ellipseInACSo6CGRectV_tcfC",
            "_$s7SwiftUI4PathVACycfC",
            "_$s7SwiftUI4PathVyACyACzXEcfC",
            "_$s7SwiftUI4TextV9LineStyleV7PatternV5solidAGvgZ",
            "_$s7SwiftUI4ViewPAAE14_viewListCount6inputsSiSgAA01_ceF6InputsV_tFZ",
            "_$s7SwiftUI5ColorV02cgC0ACSo10CGColorRefa_tcfC",
            "_$s7SwiftUI5ColorV02nsC0ACSo7NSColorC_tcfC",
            "_$s7SwiftUI5ColorV7opacityyACSdF",
            "_$s7SwiftUI5ColorV_3red5green4blue7opacityA2C13RGBColorSpaceO_S4dtcfC",
            "_$s7SwiftUI5ColorV_6bundleACSS_So8NSBundleCSgtcfC",
            "_$s7SwiftUI5ColorVyACSo7NSColorCcfC",
            "_$s7SwiftUI5ImageV02nsC0ACSo7NSImageC_tcfC",
            "_$s7SwiftUI5ImageV10systemNameACSS_tcfC",
            "_$s7SwiftUI5ImageV13interpolationyA2C13InterpolationOF",
            "_$s7SwiftUI5ImageV13renderingModeyA2C017TemplateRenderingE0OSgF",
            "_$s7SwiftUI5ImageV19symbolRenderingModeyAcA06SymboleF0VSgF",
            "_$s7SwiftUI5ImageV9resizable9capInsets12resizingModeAcA04EdgeF0V_AC08ResizingH0OtF",
            "_$s7SwiftUI5ImageV_6bundleACSS_So8NSBundleCSgtcfC",
            "_$s7SwiftUI5ShapePAAE12sizeThatFitsySo6CGSizeVAA16ProposedViewSizeVF",
            "_$s7SwiftUI5ShapePAAE23layoutDirectionBehaviorAA06LayouteF0Ovg",
            "_$s7SwiftUI5ShapePAAE4roleAA0C4RoleOvgZ",
            "_$s7SwiftUI6AnchorV6SourceVAASo6CGRectVRszlE6boundsAEyAG_GvgZ",
            "_$s7SwiftUI7AnyViewVyACxcAA0D0RzlufC",
            "_$s7SwiftUI7ForEachV7contentyq0_7ElementQzcvs",
            "_$s7SwiftUI8AnyShapeVyACxcAA0D0RzlufC",
            "_$s7SwiftUI8GradientV4StopV5color8locationAeA5ColorV_12CoreGraphics7CGFloatVtcfC",
            "_$s7SwiftUI8GradientV5stopsACSayAC4StopVG_tcfC",
            "_$s7SwiftUI8GradientV6colorsACSayAA5ColorVG_tcfC",
            "_$s7SwiftUI8GridItemV_7spacing9alignmentA2C4SizeO_12CoreGraphics7CGFloatVSgAA9AlignmentVSgtcfC",
            "_$s7SwiftUI8HelpLinkV11destinationAC10Foundation3URLV_tcfC",
            "_$s7SwiftUI8MaterialV3barACvgZ",
            "_$s7SwiftUI8MaterialV7regularACvgZ",
            "_$s7SwiftUI8MaterialV9ultraThinACvgZ",
            "_$s7SwiftUI9AlignmentV10topLeadingACvgZ",
            "_$s7SwiftUI9AlignmentV11topTrailingACvgZ",
            "_$s7SwiftUI9AlignmentV13bottomLeadingACvgZ",
            "_$s7SwiftUI9AlignmentV14bottomTrailingACvgZ",
            "_$s7SwiftUI9AlignmentV3topACvgZ",
            "_$s7SwiftUI9AlignmentV6bottomACvgZ",
            "_$s7SwiftUI9AlignmentV6centerACvgZ",
            "_$s7SwiftUI9AlignmentV7leadingACvgZ",
            "_$s7SwiftUI9AlignmentV8trailingACvgZ",
            "_$s7SwiftUI9AnimationV13repeatForever12autoreversesACSb_tF",
            "_$s7SwiftUI9AnimationV5delayyACSdF",
            "_$s7SwiftUI9AnimationV6easeIn8durationACSd_tFZ",
            "_$s7SwiftUI9AnimationV6linear8durationACSd_tFZ",
            "_$s7SwiftUI9AnimationV6spring8response15dampingFraction13blendDurationACSd_S2dtFZ",
            "_$s7SwiftUI9AnimationV7easeOut8durationACSd_tFZ",
            "_$s7SwiftUI9AnimationV9easeInOut8durationACSd_tFZ",
            "_$s7SwiftUI9FormStylePA2A07GroupedcD0VRszrlE7groupedAEvgZ",
            "_$s7SwiftUI9UnitPointV10topLeadingACvgZ",
            "_$s7SwiftUI9UnitPointV14bottomTrailingACvgZ",
            "_$s7SwiftUI9UnitPointV3topACvgZ",
            "_$s7SwiftUI9UnitPointV6bottomACvgZ",
            "_$s7SwiftUI9UnitPointV6centerACvgZ",
            "_$s7SwiftUI9UnitPointV7leadingACvgZ",
        ];
        for &sym in direct_syms {
            syms.insert(sym, direct_addr);
        }
    }
}
