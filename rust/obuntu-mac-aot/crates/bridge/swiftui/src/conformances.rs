//! Conformances of SwiftUI's own types to SwiftUI protocols (`Text: View`,
//! `_PaddingLayout: ViewModifier`, `ModifiedContent: View`, ...).
//!
//! Apps pass these witness tables along with values of SwiftUI types into generic code.
//! SwiftUI's types are primitives here — the engine reads their values directly — so their
//! tables carry what generic code may ask of them: associated types (`Body` is `Never`)
//! and associated conformances.

use crate::protocols::protocols;
use obuntu_abi_swift::metadata::{lookup_known_mangled_type, REQ_ASSOCIATED_CONFORMANCE, REQ_ASSOCIATED_TYPE};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

/// Witness tables by (protocol, conforming type).
fn tables() -> &'static Mutex<HashMap<(usize, usize), usize>> {
    static M: OnceLock<Mutex<HashMap<(usize, usize), usize>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Protocol of each conformance descriptor made here.
fn descriptors() -> &'static Mutex<HashMap<usize, usize>> {
    static M: OnceLock<Mutex<HashMap<usize, usize>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn never_t() -> usize {
    lookup_known_mangled_type("s5NeverO").map(|m| m as usize).unwrap_or(0)
}

/// The witness table of a SwiftUI type `meta` for protocol `proto`.
pub fn witness_table(proto: usize, meta: usize) -> usize {
    if let Some(&wt) = tables().lock().unwrap().get(&(proto, meta)) {
        return wt;
    }
    let reqs = protocols().requirements_of(proto);
    let wt: &'static mut [usize] = Box::leak(vec![0usize; reqs.len() + 1].into_boxed_slice());
    let desc = Box::leak(Box::new([proto, obuntu_abi_swift::metadata::swift_getTypeContextDescriptor(meta as *const c_void) as usize]));
    wt[0] = desc.as_ptr() as usize;
    let addr = wt.as_ptr() as usize;
    for (i, &req) in reqs.iter().enumerate() {
        match unsafe { *(req as *const u32) } & 0x0f {
            REQ_ASSOCIATED_TYPE => wt[1 + i] = never_t(),
            REQ_ASSOCIATED_CONFORMANCE => wt[1 + i] = addr,
            _ => {}
        }
    }
    *tables().lock().unwrap().entry((proto, meta)).or_insert(addr)
}

const MODIFIER_TYPES: &[&str] = &[
    crate::core_types::PADDING,
    crate::core_types::FRAME,
    crate::core_types::FLEX_FRAME,
    crate::core_types::OPACITY,
    crate::core_types::OFFSET,
    crate::core_types::SCALE,
    crate::core_types::ROTATION,
    crate::core_types::SHADOW,
    crate::core_types::BLUR,
    crate::core_types::POSITION,
    crate::core_types::FIXED_SIZE,
    crate::core_types::ASPECT_RATIO,
    crate::core_types::HIDDEN,
    crate::core_types::HIT_TESTING,
    crate::core_types::APPEARANCE_ACTION,
    crate::core_types::BACKGROUND,
    crate::core_types::OVERLAY,
    crate::core_types::CLIP,
    crate::core_types::ENV_WRITER,
    crate::core_types::ENV_TRANSFORM,
    crate::core_types::OB_MODIFIER,
    crate::core_types::BACKGROUND_STYLE,
    crate::core_types::FOREGROUND_STYLE,
    crate::core_types::CONTENT_SHAPE,
    crate::core_types::MASK,
    crate::core_types::MASK_ALIGNMENT,
    crate::core_types::BLEND_MODE,
    crate::core_types::CONTRAST,
    crate::core_types::BRIGHTNESS,
    crate::core_types::SATURATION,
    crate::core_types::GRAYSCALE,
    crate::core_types::HUE_ROTATION,
    crate::core_types::COLOR_INVERT,
    crate::core_types::COLOR_MULTIPLY,
    crate::core_types::HOVER_REGION,
    crate::core_types::ANIMATION_MODIFIER,
    crate::core_types::VALUE_ACTION,
    crate::core_types::TRAIT_WRITER,
    crate::core_types::COMPOSITING_GROUP,
    crate::core_types::SAFE_AREA_IGNORING,
    crate::core_types::TRANSACTION_MODIFIER,
    "7SwiftUI20_GeometryGroupEffectV",
    "7SwiftUI25_AlignmentWritingModifierV",
    "7SwiftUI17_FlipForRTLEffectV",
    "7SwiftUI13_TaskModifierV",
    "7SwiftUI14_TaskModifier2V",
    "7SwiftUI18_TaskValueModifierV",
    "7SwiftUI19_TaskValueModifier2V",
    "7SwiftUI21_TraitWritingModifierV",
    "7SwiftUI22_MatchedGeometryEffectV",
    "7SwiftUI23_GeometryActionModifierV",
    "7SwiftUI24_BackgroundShapeModifierV",
    "7SwiftUI24_TagTraitWritingModifierV",
    "7SwiftUI25_PreferenceActionModifierV",
    "7SwiftUI26_PreferenceWritingModifierV",
    "7SwiftUI30HierarchicalShapeStyleModifierV",
    "7SwiftUI31AccessibilityAttachmentModifierV",
    "7SwiftUI34_InsettableBackgroundShapeModifierV",
    "7SwiftUI19_GridAnchorModifierV",
    "7SwiftUI21_GridCellSizeModifierV",
    "7SwiftUI22_GridAlignmentModifierV",
    "7SwiftUI24_GridUnsizedAxesModifierV",
];

const TRAIT_KEY_TYPES: &[&str] = &[
    crate::core_types::LAYOUT_PRIORITY_KEY,
    crate::core_types::Z_INDEX_KEY,
    crate::core_types::LIST_ROW_INSETS_KEY,
    crate::core_types::TRANSITION_KEY,
    crate::core_types::IS_SELECTION_ENABLED_KEY,
];

const SHAPE_TYPES: &[&str] = &[
    crate::core_types::RECTANGLE,
    crate::core_types::ROUNDED_RECTANGLE,
    crate::core_types::CIRCLE,
    crate::core_types::ELLIPSE,
    crate::core_types::CAPSULE,
    crate::core_types::STROKED_SHAPE,
    "7SwiftUI8AnyShapeV",
    "7SwiftUI22UnevenRoundedRectangleV",
    crate::core_types::RECTANGLE_INSET,
    crate::core_types::CIRCLE_INSET,
    crate::core_types::ELLIPSE_INSET,
    crate::core_types::CAPSULE_INSET,
    crate::core_types::ROUNDED_RECTANGLE_INSET,
    crate::core_types::UNEVEN_ROUNDED_RECTANGLE_INSET,
];

const INSETTABLE_SHAPE_TYPES: &[&str] = &[
    crate::core_types::RECTANGLE,
    crate::core_types::ROUNDED_RECTANGLE,
    crate::core_types::CIRCLE,
    crate::core_types::ELLIPSE,
    crate::core_types::CAPSULE,
    "7SwiftUI22UnevenRoundedRectangleV",
    crate::core_types::RECTANGLE_INSET,
    crate::core_types::CIRCLE_INSET,
    crate::core_types::ELLIPSE_INSET,
    crate::core_types::CAPSULE_INSET,
    crate::core_types::ROUNDED_RECTANGLE_INSET,
    crate::core_types::UNEVEN_ROUNDED_RECTANGLE_INSET,
];

const SHAPE_STYLE_TYPES: &[&str] = &[
    crate::core_types::COLOR,
    crate::core_types::OPACITY_STYLE,
    "7SwiftUI13AnyShapeStyleV",
    "7SwiftUI22HierarchicalShapeStyleV",
    "7SwiftUI25PlaceholderTextShapeStyleV",
    "7SwiftUI26WindowBackgroundShapeStyleV",
    "7SwiftUI14FillShapeStyleV",
    "7SwiftUI15BackgroundStyleV",
    "7SwiftUI15ForegroundStyleV",
    "7SwiftUI14TintShapeStyleV",
    "7SwiftUI19SeparatorShapeStyleV",
    "7SwiftUI17_ShadowShapeStyleV",
    "7SwiftUI8MaterialV",
    "7SwiftUI14LinearGradientV",
    "7SwiftUI14RadialGradientV",
    "7SwiftUI15AngularGradientV",
];

const VARIADIC_ROOT_TYPES: &[&str] = &[
    crate::core_types::VSTACK_LAYOUT,
    crate::core_types::HSTACK_LAYOUT,
    crate::core_types::ZSTACK_LAYOUT,
    crate::core_types::GRID_LAYOUT,
    "7SwiftUI11_LayoutRootV",
];

const SCENE_TYPES: &[&str] = &[
    "7SwiftUI12MenuBarExtraV",
    crate::app::WINDOW_GROUP,
    crate::app::SETTINGS,
];

fn scene_witnesses(ty: u64) -> Vec<(usize, u64)> {
    protocol_witnesses(protocols().get("7SwiftUI5SceneP"), ty)
}

fn view_witnesses(ty: u64) -> Vec<(usize, u64)> {
    protocol_witnesses(crate::protocols::view_protocol(), ty)
}

fn modifier_witnesses(ty: u64) -> Vec<(usize, u64)> {
    protocol_witnesses(protocols().get("7SwiftUI12ViewModifierP"), ty)
}

fn shape_witnesses(ty: u64) -> Vec<(usize, u64)> {
    protocol_witnesses(protocols().get("7SwiftUI5ShapeP"), ty)
}

fn insettable_shape_witnesses(ty: u64) -> Vec<(usize, u64)> {
    protocol_witnesses(protocols().get("7SwiftUI15InsettableShapeP"), ty)
}

fn shape_style_witnesses(ty: u64) -> Vec<(usize, u64)> {
    protocol_witnesses(protocols().get("7SwiftUI10ShapeStyleP"), ty)
}

fn variadic_root_witnesses(ty: u64) -> Vec<(usize, u64)> {
    protocol_witnesses(protocols().get("7SwiftUI18_VariadicView_RootP"), ty)
}

fn transferable_witnesses(ty: u64) -> Vec<(usize, u64)> {
    protocol_witnesses(protocols().get("16CoreTransferable0B0P"), ty)
}

fn empty_witnesses(_ty: u64) -> Vec<(usize, u64)> {
    Vec::new()
}

fn protocol_witnesses(proto: usize, ty: u64) -> Vec<(usize, u64)> {
    let reqs = protocols().requirements_of(proto);
    let mut out = Vec::new();
    let mut fallback_wt = 0usize;
    for (i, &req) in reqs.iter().enumerate() {
        match unsafe { *(req as *const u32) } & 0x0f {
            REQ_ASSOCIATED_TYPE => out.push((1 + i, never_t() as u64)),
            REQ_ASSOCIATED_CONFORMANCE => {
                if fallback_wt == 0 {
                    fallback_wt = witness_table(proto, ty as usize);
                }
                out.push((1 + i, fallback_wt as u64));
            }
            _ => {}
        }
    }
    out
}

/// `swift_conformsToProtocol` for SwiftUI's own types: modifiers conform to
/// `ViewModifier`, trait keys to `_ViewTraitKey`, shapes to `Shape`/`InsettableShape`/`View`,
/// shape styles to `ShapeStyle`, and every other SwiftUI type the engine evaluates to `View`.
fn lookup(meta: usize, proto: usize) -> Option<usize> {
    if proto == crate::protocols::view_protocol() {
        let kind = obuntu_abi_swift::metadata::metadata_kind(meta as *const c_void);
        if kind == obuntu_abi_swift::metadata::KIND_OPTIONAL || meta == never_t() {
            return Some(witness_table(proto, meta));
        }
    }
    let ty = crate::types::type_of(meta)?;
    let p = protocols();
    if TRAIT_KEY_TYPES.contains(&ty) || ty.ends_with("TraitKeyV") {
        return (proto == p.get("7SwiftUI13_ViewTraitKeyP")).then(|| witness_table(proto, meta));
    }
    if proto == p.get("7SwiftUI12ViewModifierP") && MODIFIER_TYPES.contains(&ty) {
        return Some(witness_table(proto, meta));
    }
    if proto == p.get("7SwiftUI5ShapeP") && SHAPE_TYPES.contains(&ty) {
        return Some(witness_table(proto, meta));
    }
    if proto == p.get("7SwiftUI15InsettableShapeP") && INSETTABLE_SHAPE_TYPES.contains(&ty) {
        return Some(witness_table(proto, meta));
    }
    if proto == p.get("7SwiftUI10ShapeStyleP") && SHAPE_STYLE_TYPES.contains(&ty) {
        return Some(witness_table(proto, meta));
    }
    if proto == p.get("7SwiftUI18_VariadicView_RootP") && VARIADIC_ROOT_TYPES.contains(&ty) {
        return Some(witness_table(proto, meta));
    }
    if proto == p.get("7SwiftUI5SceneP") && SCENE_TYPES.contains(&ty) {
        return Some(witness_table(proto, meta));
    }
    if proto == crate::protocols::view_protocol() && !MODIFIER_TYPES.contains(&ty) {
        return Some(witness_table(proto, meta));
    }
    None
}

fn conformance_witness(conf: usize, meta: usize) -> Option<usize> {
    let proto = *descriptors().lock().unwrap().get(&conf)?;
    Some(witness_table(proto, meta))
}

/// Resolves a `…Mc` (conformance descriptor) or `…WP` (witness table) symbol of SwiftUI.
pub fn conformance_symbol(sym: &str) -> Option<usize> {
    if sym == "_$sxSg7SwiftUI4ViewA2bCRzlMc" {
        return optional_view_conformance();
    }
    if sym == "_$ss5NeverO7SwiftUI4ViewACMc" {
        return never_view_conformance();
    }
    if sym == "_$sSS16CoreTransferable0B0AAMc" {
        return string_transferable_conformance();
    }
    if sym == "_$s10Foundation3URLV16CoreTransferable0D0ADMc" {
        return url_transferable_conformance();
    }
    let (body, is_table) = if let Some(b) = sym.strip_suffix("Mc") {
        (b, false)
    } else if let Some(b) = sym.strip_suffix("WP") {
        (b, true)
    } else {
        return None;
    };
    let (ty, proto_name) = obuntu_abi_swift::type_names::parse_conformance_symbol(body.as_bytes())?;
    let proto = protocols()
        .get(&format!("7SwiftUI{}{}P", proto_name.len(), proto_name))
        .max(protocols().by_name(&proto_name));
    if proto == 0 {
        return None;
    }
    if is_table {
        let key = obuntu_abi_swift::type_names::nominal_key(&ty)?;
        let meta = lookup_known_mangled_type(&key)? as usize;
        return Some(witness_table(proto, meta));
    }
    if let Some(key) = obuntu_abi_swift::type_names::nominal_key(&ty) {
        let mut td = crate::types::desc(&key);
        if td < 0x1000 {
            if let Some(meta) = lookup_known_mangled_type(&key) {
                td = obuntu_abi_swift::metadata::swift_getTypeContextDescriptor(meta) as usize;
            }
        }
        if td >= 0x1000 {
            let p = protocols();
            let wfn: obuntu_abi_swift::conformance::Witnesses = if proto == crate::protocols::view_protocol() {
                view_witnesses
            } else if proto == p.get("7SwiftUI12ViewModifierP") {
                modifier_witnesses
            } else if proto == p.get("7SwiftUI5ShapeP") {
                shape_witnesses
            } else if proto == p.get("7SwiftUI15InsettableShapeP") {
                insettable_shape_witnesses
            } else if proto == p.get("7SwiftUI10ShapeStyleP") {
                shape_style_witnesses
            } else if proto == p.get("7SwiftUI18_VariadicView_RootP") {
                variadic_root_witnesses
            } else if proto == p.get("7SwiftUI5SceneP") {
                scene_witnesses
            } else {
                empty_witnesses
            };
            return Some(obuntu_abi_swift::conformance::define(td as u64, proto as u64, None, wfn) as usize);
        }
    }
    let desc = Box::leak(Box::new([proto, 0usize])).as_ptr() as usize;
    descriptors().lock().unwrap().insert(desc, proto);
    obuntu_abi_swift::metadata::register_host_conformance(desc, conformance_witness);
    Some(desc)
}

fn optional_view_conformance() -> Option<usize> {
    static OPT_MC: OnceLock<usize> = OnceLock::new();
    let v = *OPT_MC.get_or_init(|| {
        let view_p = crate::protocols::view_protocol();
        let int_ty = obuntu_abi_swift::rt::known_type("Si");
        let opt_int = obuntu_abi_swift::rt::optional_of(int_ty);
        let opt_td = obuntu_abi_swift::metadata::swift_getTypeContextDescriptor(opt_int as *const c_void) as u64;
        if view_p != 0 && opt_td >= 0x1000 {
            obuntu_abi_swift::conformance::define(opt_td, view_p as u64, None, view_witnesses) as usize
        } else {
            0
        }
    });
    (v >= 0x1000).then_some(v)
}

fn never_view_conformance() -> Option<usize> {
    static NEVER_MC: OnceLock<usize> = OnceLock::new();
    let v = *NEVER_MC.get_or_init(|| {
        let view_p = crate::protocols::view_protocol();
        let never_td = obuntu_abi_swift::metadata::swift_getTypeContextDescriptor(never_t() as *const c_void) as u64;
        if view_p != 0 && never_td >= 0x1000 {
            obuntu_abi_swift::conformance::define(never_td, view_p as u64, None, view_witnesses) as usize
        } else {
            0
        }
    });
    (v >= 0x1000).then_some(v)
}

fn string_transferable_conformance() -> Option<usize> {
    static STR_MC: OnceLock<usize> = OnceLock::new();
    let v = *STR_MC.get_or_init(|| {
        let proto = protocols().get("16CoreTransferable0B0P");
        let meta = obuntu_abi_swift::rt::known_type("SS");
        let td = obuntu_abi_swift::metadata::swift_getTypeContextDescriptor(meta as *const c_void) as u64;
        if proto != 0 && td >= 0x1000 {
            obuntu_abi_swift::conformance::define(td, proto as u64, None, transferable_witnesses) as usize
        } else {
            0
        }
    });
    (v >= 0x1000).then_some(v)
}

fn url_transferable_conformance() -> Option<usize> {
    static URL_MC: OnceLock<usize> = OnceLock::new();
    let v = *URL_MC.get_or_init(|| {
        let proto = protocols().get("16CoreTransferable0B0P");
        let meta = lookup_known_mangled_type("10Foundation3URLV").map(|p| p as usize).unwrap_or(0);
        let td = if meta >= 0x1000 {
            obuntu_abi_swift::metadata::swift_getTypeContextDescriptor(meta as *const c_void) as u64
        } else {
            0
        };
        if proto != 0 && td >= 0x1000 {
            obuntu_abi_swift::conformance::define(td, proto as u64, None, transferable_witnesses) as usize
        } else {
            0
        }
    });
    (v >= 0x1000).then_some(v)
}

pub fn register() {
    obuntu_abi_swift::metadata::register_host_conformance_lookup(lookup);
    // Register real Darwin `TargetProtocolConformanceDescriptor`s for SwiftUI's own
    // concrete and generic types so Apple's `libswiftCore.dylib` finds them internally
    // during generic type demangling (e.g. `VStack<TupleView<...>>` checking `View`,
    // `_OpacityShapeStyle<WindowBackgroundShapeStyle>` checking `ShapeStyle`, etc.).
    let p = protocols();
    let view_p = crate::protocols::view_protocol();
    let mod_p = p.get("7SwiftUI12ViewModifierP");
    let shape_p = p.get("7SwiftUI5ShapeP");
    let inset_p = p.get("7SwiftUI15InsettableShapeP");
    let style_p = p.get("7SwiftUI10ShapeStyleP");
    let trait_key_p = p.get("7SwiftUI13_ViewTraitKeyP");
    let vroot_p = p.get("7SwiftUI18_VariadicView_RootP");
    let vvroot_p = p.by_name("_VariadicView_ViewRoot");
    let vmroot_p = p.by_name("_VariadicView_MultiViewRoot");
    for (mangled, td) in crate::types::all_descriptors() {
        if td < 0x1000 {
            continue;
        }
        if TRAIT_KEY_TYPES.contains(&mangled) || mangled.ends_with("TraitKeyV") {
            if trait_key_p != 0 {
                obuntu_abi_swift::conformance::define(td as u64, trait_key_p as u64, None, empty_witnesses);
            }
        }
        if MODIFIER_TYPES.contains(&mangled) {
            if mod_p != 0 {
                obuntu_abi_swift::conformance::define(td as u64, mod_p as u64, None, modifier_witnesses);
            }
        } else {
            if view_p != 0 {
                obuntu_abi_swift::conformance::define(td as u64, view_p as u64, None, view_witnesses);
            }
        }
        if SHAPE_TYPES.contains(&mangled) && shape_p != 0 {
            obuntu_abi_swift::conformance::define(td as u64, shape_p as u64, None, shape_witnesses);
        }
        if INSETTABLE_SHAPE_TYPES.contains(&mangled) && inset_p != 0 {
            obuntu_abi_swift::conformance::define(td as u64, inset_p as u64, None, insettable_shape_witnesses);
        }
        if SHAPE_STYLE_TYPES.contains(&mangled) && style_p != 0 {
            obuntu_abi_swift::conformance::define(td as u64, style_p as u64, None, shape_style_witnesses);
        }
        if VARIADIC_ROOT_TYPES.contains(&mangled) {
            if vroot_p != 0 {
                obuntu_abi_swift::conformance::define(td as u64, vroot_p as u64, None, variadic_root_witnesses);
            }
            if vvroot_p != 0 {
                obuntu_abi_swift::conformance::define(td as u64, vvroot_p as u64, None, empty_witnesses);
            }
            if vmroot_p != 0 {
                obuntu_abi_swift::conformance::define(td as u64, vmroot_p as u64, None, empty_witnesses);
            }
        }
    }
    // Also register `Swift.Optional: View` and `Swift.Never: View` so `HStack<V?>`,
    // `VStack<V?>`, `ZStack<V?>` etc. satisfy `Content: View` inside `libswiftCore.dylib`.
    let _ = optional_view_conformance();
    let _ = never_view_conformance();
}
