//! SwiftUI's protocols as resilient protocol descriptors with real requirement tables.
//!
//! Apps refer to each requirement by its descriptor symbol (`…Tq`, `…Tl`, `…Tn`, `…Tb`) and
//! to the requirements base (`…TL`); conformances list their witnesses against those
//! descriptors, and the runtime builds witness tables from them. The engine then calls an
//! app's witnesses (`View.body`, `ViewModifier.body(content:)`, `Shape.path(in:)`, ...) by
//! looking up the slot of the requirement it wants.

use obuntu_abi_swift::metadata::{
    alloc_protocol_with_requirements, register_known_protocol, set_associated_conformance_protocol,
    ProtocolDescriptor, REQ_ASSOCIATED_CONFORMANCE, REQ_ASSOCIATED_TYPE, REQ_BASE_PROTOCOL, REQ_GETTER, REQ_INIT,
    REQ_INSTANCE, REQ_METHOD, REQ_MODIFY_COROUTINE, REQ_SETTER,
};
use std::collections::HashMap;
use std::sync::OnceLock;

/// One protocol: its mangled name (without `_$s` and the `Mp`/`P` suffixes' context), the
/// requirement descriptor symbols in table order, and for associated conformances (`Tn`)
/// and base protocols (`Tb`) the mangled name of the protocol they require.
struct ProtocolSpec {
    mangled: &'static str,
    name: &'static str,
    reqs: &'static [(&'static str, Option<&'static str>)],
}

const VIEW: &str = "7SwiftUI4ViewP";

static SPECS: &[ProtocolSpec] = &[
    ProtocolSpec {
        mangled: VIEW,
        name: "View",
        reqs: &[
            ("_$s7SwiftUI4ViewP4BodyAC_AaBTn", Some(VIEW)),
            ("_$s4Body7SwiftUI4ViewPTl", None),
            ("_$s7SwiftUI4ViewP05_makeC04view6inputsAA01_C7OutputsVAA11_GraphValueVyxG_AA01_C6InputsVtFZTq", None),
            ("_$s7SwiftUI4ViewP05_makeC4List4view6inputsAA01_cE7OutputsVAA11_GraphValueVyxG_AA01_cE6InputsVtFZTq", None),
            ("_$s7SwiftUI4ViewP14_viewListCount6inputsSiSgAA01_ceF6InputsV_tFZTq", None),
            ("_$s7SwiftUI4ViewP4body4BodyQzvgTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI12ViewModifierP",
        name: "ViewModifier",
        reqs: &[
            ("_$s7SwiftUI12ViewModifierP4BodyAC_AA0C0Tn", Some(VIEW)),
            ("_$s4Body7SwiftUI12ViewModifierPTl", None),
            ("_$s7SwiftUI12ViewModifierP05_makeC08modifier6inputs4bodyAA01_C7OutputsVAA11_GraphValueVyxG_AA01_C6InputsVAiA01_J0V_ANtctFZTq", None),
            ("_$s7SwiftUI12ViewModifierP05_makeC4List8modifier6inputs4bodyAA01_cF7OutputsVAA11_GraphValueVyxG_AA01_cF6InputsVAiA01_K0V_ANtctFZTq", None),
            ("_$s7SwiftUI12ViewModifierP14_viewListCount6inputs4bodySiSgAA01_cfG6InputsV_AgIXEtFZTq", None),
            ("_$s7SwiftUI12ViewModifierP4body7content4BodyQzAA01_cD8_ContentVyxG_tFTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI10AnimatableP",
        name: "Animatable",
        reqs: &[
            ("_$s7SwiftUI10AnimatableP0C4DataAC_AA16VectorArithmeticTn", Some("7SwiftUI16VectorArithmeticP")),
            ("_$s14AnimatableData7SwiftUI0A0PTl", None),
            ("_$s7SwiftUI10AnimatableP14animatableData0cE0QzvgTq", None),
            ("_$s7SwiftUI10AnimatableP14animatableData0cE0QzvsTq", None),
            ("_$s7SwiftUI10AnimatableP14animatableData0cE0QzvMTq", None),
            ("_$s7SwiftUI10AnimatableP05_makeC05value6inputsyAA11_GraphValueVyxGz_AA01_G6InputsVtFZTq", None),
        ],
    },
    ProtocolSpec { mangled: "7SwiftUI16VectorArithmeticP", name: "VectorArithmetic", reqs: &[] },
    ProtocolSpec {
        mangled: "7SwiftUI5ShapeP",
        name: "Shape",
        reqs: &[
            ("_$s7SwiftUI5ShapePAA10AnimatableTb", Some("7SwiftUI10AnimatableP")),
            ("_$s7SwiftUI5ShapePAA4ViewTb", Some(VIEW)),
            ("_$s7SwiftUI5ShapeP4path2inAA4PathVSo6CGRectV_tFTq", None),
            ("_$s7SwiftUI5ShapeP4roleAA0C4RoleOvgZTq", None),
            ("_$s7SwiftUI5ShapeP23layoutDirectionBehaviorAA06LayouteF0OvgTq", None),
            ("_$s7SwiftUI5ShapeP12sizeThatFitsySo6CGSizeVAA16ProposedViewSizeVFTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI15InsettableShapeP",
        name: "InsettableShape",
        reqs: &[
            ("_$s7SwiftUI15InsettableShapePAA0C0Tb", Some("7SwiftUI5ShapeP")),
            ("_$s7SwiftUI15InsettableShapeP05InsetD0AC_AaBTn", Some("7SwiftUI15InsettableShapeP")),
            ("_$s10InsetShape7SwiftUI010InsettableB0PTl", None),
            ("_$s7SwiftUI15InsettableShapeP5inset2by05InsetD0Qz12CoreGraphics7CGFloatV_tFTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI10ShapeStyleP",
        name: "ShapeStyle",
        reqs: &[
            ("_$s7SwiftUI10ShapeStyleP8ResolvedAC_AaBTn", Some("7SwiftUI10ShapeStyleP")),
            ("_$s8Resolved7SwiftUI10ShapeStylePTl", None),
            ("_$s7SwiftUI10ShapeStyleP6_apply2toyAA01_cd1_C0Vz_tFTq", None),
            ("_$s7SwiftUI10ShapeStyleP6_apply2toyAA01_cd1_C4TypeVz_tFZTq", None),
            ("_$s7SwiftUI10ShapeStyleP7resolve2in8ResolvedQzAA17EnvironmentValuesV_tFTq", None),
            ("_$s7SwiftUI10ShapeStyleP9_makeView4view6inputsAA01_F7OutputsVAA11_GraphValueVyAA01_cF0Vyqd__xGG_AA01_F6InputsVtAA0C0Rd__lFZTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI11AlignmentIDP",
        name: "AlignmentID",
        reqs: &[
            ("_$s7SwiftUI11AlignmentIDP12defaultValue2in12CoreGraphics7CGFloatVAA14ViewDimensionsV_tFZTq", None),
            ("_$s7SwiftUI11AlignmentIDP16_combineExplicit10childValue_4intoy12CoreGraphics7CGFloatV_SiAISgztFZTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI11ButtonStyleP",
        name: "ButtonStyle",
        reqs: &[
            ("_$s7SwiftUI11ButtonStyleP4BodyAC_AA4ViewTn", Some(VIEW)),
            ("_$s4Body7SwiftUI11ButtonStylePTl", None),
            ("_$s7SwiftUI11ButtonStyleP8makeBody13configuration0F0QzAA0cD13ConfigurationV_tFTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI20PrimitiveButtonStyleP",
        name: "PrimitiveButtonStyle",
        reqs: &[
            ("_$s7SwiftUI20PrimitiveButtonStyleP4BodyAC_AA4ViewTn", Some(VIEW)),
            ("_$s4Body7SwiftUI20PrimitiveButtonStylePTl", None),
            ("_$s7SwiftUI20PrimitiveButtonStyleP8makeBody13configuration0G0QzAA0cdE13ConfigurationV_tFTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI11ToggleStyleP",
        name: "ToggleStyle",
        reqs: &[
            ("_$s7SwiftUI11ToggleStyleP4BodyAC_AA4ViewTn", Some(VIEW)),
            ("_$s4Body7SwiftUI11ToggleStylePTl", None),
            ("_$s7SwiftUI11ToggleStyleP8makeBody13configuration0F0QzAA0cD13ConfigurationV_tFTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI10LabelStyleP",
        name: "LabelStyle",
        reqs: &[
            ("_$s7SwiftUI10LabelStyleP4BodyAC_AA4ViewTn", Some(VIEW)),
            ("_$s4Body7SwiftUI10LabelStylePTl", None),
            ("_$s7SwiftUI10LabelStyleP8makeBody13configuration0F0QzAA0cD13ConfigurationV_tFTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI14TextFieldStyleP",
        name: "TextFieldStyle",
        reqs: &[
            ("_$s7SwiftUI14TextFieldStyleP5_BodyAC_AA4ViewTn", Some(VIEW)),
            ("_$s5_Body7SwiftUI14TextFieldStylePTl", None),
            ("_$s7SwiftUI14TextFieldStyleP5_body13configuration5_BodyQzAA0cD0VyAA01_cdE5LabelVG_tFTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI17ProgressViewStyleP",
        name: "ProgressViewStyle",
        reqs: &[
            ("_$s7SwiftUI17ProgressViewStyleP4BodyAC_AA0D0Tn", Some(VIEW)),
            ("_$s4Body7SwiftUI17ProgressViewStylePTl", None),
            ("_$s7SwiftUI17ProgressViewStyleP8makeBody13configuration0G0QzAA0cdE13ConfigurationV_tFTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI19LabeledContentStyleP",
        name: "LabeledContentStyle",
        reqs: &[
            ("_$s7SwiftUI19LabeledContentStyleP4BodyAC_AA4ViewTn", Some(VIEW)),
            ("_$s4Body7SwiftUI19LabeledContentStylePTl", None),
            ("_$s7SwiftUI19LabeledContentStyleP8makeBody13configuration0G0QzAA0cdE13ConfigurationV_tFTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI12DropDelegateP",
        name: "DropDelegate",
        reqs: &[
            ("_$s7SwiftUI12DropDelegateP08validateC04infoSbAA0C4InfoV_tFTq", None),
            ("_$s7SwiftUI12DropDelegateP07performC04infoSbAA0C4InfoV_tFTq", None),
            ("_$s7SwiftUI12DropDelegateP11dropEntered4infoyAA0C4InfoV_tFTq", None),
            ("_$s7SwiftUI12DropDelegateP11dropUpdated4infoAA0C8ProposalVSgAA0C4InfoV_tFTq", None),
            ("_$s7SwiftUI12DropDelegateP10dropExited4infoyAA0C4InfoV_tFTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI12FileDocumentP",
        name: "FileDocument",
        reqs: &[
            ("_$s7SwiftUI12FileDocumentP20readableContentTypesSay22UniformTypeIdentifiers6UTTypeVGvgZTq", None),
            ("_$s7SwiftUI12FileDocumentP20writableContentTypesSay22UniformTypeIdentifiers6UTTypeVGvgZTq", None),
            ("_$s7SwiftUI12FileDocumentP13configurationxAA0cD17ReadConfigurationV_tKcfCTq", None),
            ("_$s7SwiftUI12FileDocumentP11fileWrapper13configurationSo06NSFileF0CAA0cD18WriteConfigurationV_tKFTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI13PreferenceKeyP",
        name: "PreferenceKey",
        reqs: &[
            ("_$s5Value7SwiftUI13PreferenceKeyPTl", None),
            ("_$s7SwiftUI13PreferenceKeyP12defaultValue0F0QzvgZTq", None),
            ("_$s7SwiftUI13PreferenceKeyP6reduce5value9nextValuey0H0Qzz_AHyXEtFZTq", None),
            ("_$s7SwiftUI13PreferenceKeyP17_isReadableByHostSbvgZTq", None),
            ("_$s7SwiftUI13PreferenceKeyP22_includesRemovedValuesSbvgZTq", None),
            ("_$s7SwiftUI13PreferenceKeyP22_preferenceValuesEqualySb5ValueQz_AFtFZTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI14EnvironmentKeyP",
        name: "EnvironmentKey",
        reqs: &[
            ("_$s5Value7SwiftUI14EnvironmentKeyPTl", None),
            ("_$s7SwiftUI14EnvironmentKeyP12defaultValue0F0QzvgZTq", None),
            ("_$s7SwiftUI14EnvironmentKeyP12_valuesEqualySb5ValueQz_AFtFZTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI13_ViewTraitKeyP",
        name: "_ViewTraitKey",
        reqs: &[
            ("_$s5Value7SwiftUI13_ViewTraitKeyPTl", None),
            ("_$s7SwiftUI13_ViewTraitKeyP12defaultValue0F0QzvgZTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI14GeometryEffectP",
        name: "GeometryEffect",
        reqs: &[
            ("_$s7SwiftUI14GeometryEffectPAA10AnimatableTb", Some("7SwiftUI10AnimatableP")),
            ("_$s7SwiftUI14GeometryEffectPAA12ViewModifierTb", Some("7SwiftUI12ViewModifierP")),
            ("_$s7SwiftUI14GeometryEffectP11effectValue4sizeAA19ProjectionTransformVSo6CGSizeV_tFTq", None),
            ("_$s7SwiftUI14GeometryEffectP14_affectsLayoutSbvgZTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI14LayoutValueKeyP",
        name: "LayoutValueKey",
        reqs: &[
            ("_$s5Value7SwiftUI06LayoutA3KeyPTl", None),
            ("_$s7SwiftUI14LayoutValueKeyP07defaultD00D0QzvgZTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI14ToolbarContentP",
        name: "ToolbarContent",
        reqs: &[
            ("_$s7SwiftUI14ToolbarContentP4BodyAC_AaBTn", Some("7SwiftUI14ToolbarContentP")),
            ("_$s4Body7SwiftUI14ToolbarContentPTl", None),
            ("_$s7SwiftUI14ToolbarContentP05_makeC07content6inputsAA01_C7OutputsVAA11_GraphValueVyxG_AA01_C6InputsVtFZTq", None),
            ("_$s7SwiftUI14ToolbarContentP05_makeD07content6inputs8resolvedyAA11_GraphValueVyxG_AA01_I6InputsVAA01_C8ItemListVztFZTq", None),
            ("_$s7SwiftUI14ToolbarContentP4body4BodyQzvgTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI26CustomizableToolbarContentP",
        name: "CustomizableToolbarContent",
        reqs: &[
            ("_$s7SwiftUI26CustomizableToolbarContentPAA0dE0Tb", Some("7SwiftUI14ToolbarContentP")),
            ("_$s7SwiftUI26CustomizableToolbarContentP4BodyAA0dE0P_AaBTn", Some("7SwiftUI26CustomizableToolbarContentP")),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI15DynamicPropertyP",
        name: "DynamicProperty",
        reqs: &[
            ("_$s7SwiftUI15DynamicPropertyP05_makeD02in9container11fieldOffset6inputsyAA01_cD6BufferVz_AA11_GraphValueVyqd__GSiAA01_L6InputsVztlFZTq", None),
            ("_$s7SwiftUI15DynamicPropertyP18_propertyBehaviorss6UInt32VvgZTq", None),
            ("_$s7SwiftUI15DynamicPropertyP20_propertyStorageSizeSiSgvgZTq", None),
            ("_$s7SwiftUI15DynamicPropertyP6updateyyFTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI18DynamicViewContentP",
        name: "DynamicViewContent",
        reqs: &[
            ("_$s7SwiftUI18DynamicViewContentPAA0D0Tb", Some(VIEW)),
            ("_$s7SwiftUI18DynamicViewContentP4DataAC_SlTn", Some("Sl")),
            ("_$s4Data7SwiftUI18DynamicViewContentPTl", None),
            ("_$s7SwiftUI18DynamicViewContentP4data4DataQzvgTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI18_VariadicView_RootP",
        name: "_VariadicView_Root",
        reqs: &[("_$s7SwiftUI18_VariadicView_RootP16_viewListOptionsSivgZTq", None)],
    },
    ProtocolSpec {
        mangled: "7SwiftUI014_VariadicView_D4RootP",
        name: "_VariadicView_ViewRoot",
        reqs: &[
            ("_$s7SwiftUI014_VariadicView_D4RootPAA01_cD5_RootTb", Some("7SwiftUI18_VariadicView_RootP")),
            ("_$s7SwiftUI014_VariadicView_D4RootP4BodyAC_AA0D0Tn", Some(VIEW)),
            ("_$s4Body7SwiftUI014_VariadicView_E4RootPTl", None),
            ("_$s7SwiftUI014_VariadicView_D4RootP05_makeD04root6inputs4bodyAA01_D7OutputsVAA11_GraphValueVyxG_AA01_D6InputsVAA01_d4ListJ0VAA01_K0V_ANtXEtFZTq", None),
            ("_$s7SwiftUI014_VariadicView_D4RootP05_makeD4List4root6inputs4bodyAA01_dG7OutputsVAA11_GraphValueVyxG_AA01_dG6InputsVAiA01_L0V_ANtctFZTq", None),
            ("_$s7SwiftUI014_VariadicView_D4RootP14_viewListCount6inputs4bodySiSgAA01_dgH6InputsV_AgIXEtFZTq", None),
            ("_$s7SwiftUI014_VariadicView_D4RootP4body8children4BodyQzAA01_cD9_ChildrenV_tFTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI019_VariadicView_MultiD4RootP",
        name: "_VariadicView_MultiViewRoot",
        reqs: &[("_$s7SwiftUI019_VariadicView_MultiD4RootPAA01_cD5_RootTb", Some("7SwiftUI18_VariadicView_RootP"))],
    },
    ProtocolSpec {
        mangled: "7SwiftUI19NSViewRepresentableP",
        name: "NSViewRepresentable",
        reqs: &[
            ("_$s7SwiftUI19NSViewRepresentablePAA4ViewTb", Some(VIEW)),
            ("_$s10NSViewType7SwiftUI0A13RepresentablePTl", None),
            ("_$s11Coordinator7SwiftUI19NSViewRepresentablePTl", None),
            ("_$s7SwiftUI19NSViewRepresentableP04makeC07context0C4TypeQzAA0cD7ContextVyxG_tFTq", None),
            ("_$s7SwiftUI19NSViewRepresentableP06updateC0_7contexty0C4TypeQz_AA0cD7ContextVyxGtFTq", None),
            ("_$s7SwiftUI19NSViewRepresentableP09dismantleC0_11coordinatory0C4TypeQz_11CoordinatorQztFZTq", None),
            ("_$s7SwiftUI19NSViewRepresentableP15makeCoordinator0F0QzyFTq", None),
            ("_$s7SwiftUI19NSViewRepresentableP12sizeThatFits_6nsView7contextSo6CGSizeVSgAA08ProposedI4SizeV_0C4TypeQzAA0cD7ContextVyxGtFTq", None),
            ("_$s7SwiftUI19NSViewRepresentableP14_layoutOptionsyAA013_PlatformViewd6LayoutF0V0C4TypeQzFZTq", None),
            ("_$s7SwiftUI19NSViewRepresentableP19_identifiedViewTree2inAA011_IdentifiedfG0O0C4TypeQz_tFTq", None),
            ("_$s7SwiftUI19NSViewRepresentableP21_overrideLayoutTraits_3foryAA01_fG0Vz_0C4TypeQztFTq", None),
            ("_$s7SwiftUI19NSViewRepresentableP21_overrideSizeThatFits_2in6nsViewySo6CGSizeVz_AA09_ProposedF0V0C4TypeQztFTq", None),
            ("_$s7SwiftUI19NSViewRepresentableP24_modifyBridgedViewInputsyyAA01_gH0VzFZTq", None),
            ("_$s7SwiftUI19NSViewRepresentableP35_invalidatesSizeOnConstraintChangesSbvgZTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI29NSViewControllerRepresentableP",
        name: "NSViewControllerRepresentable",
        reqs: &[
            ("_$s7SwiftUI29NSViewControllerRepresentablePAA4ViewTb", Some(VIEW)),
            ("_$s20NSViewControllerType7SwiftUI0aB13RepresentablePTl", None),
            ("_$s11Coordinator7SwiftUI29NSViewControllerRepresentablePTl", None),
            ("_$s7SwiftUI29NSViewControllerRepresentableP04makecD07context0cD4TypeQzAA0cdE7ContextVyxG_tFTq", None),
            ("_$s7SwiftUI29NSViewControllerRepresentableP06updatecD0_7contexty0cD4TypeQz_AA0cdE7ContextVyxGtFTq", None),
            ("_$s7SwiftUI29NSViewControllerRepresentableP09dismantlecD0_11coordinatory0cD4TypeQz_11CoordinatorQztFZTq", None),
            ("_$s7SwiftUI29NSViewControllerRepresentableP15makeCoordinator0G0QzyFTq", None),
            ("_$s7SwiftUI29NSViewControllerRepresentableP12sizeThatFits_06nsViewD07contextSo6CGSizeVSgAA08ProposedJ4SizeV_0cD4TypeQzAA0cdE7ContextVyxGtFTq", None),
            ("_$s7SwiftUI29NSViewControllerRepresentableP14_layoutOptionsyAA013_PlatformViewe6LayoutG0V0cD4TypeQzFZTq", None),
            ("_$s7SwiftUI29NSViewControllerRepresentableP19_identifiedViewTree2inAA011_IdentifiedgH0O0cD4TypeQz_tFTq", None),
            ("_$s7SwiftUI29NSViewControllerRepresentableP35_invalidatesSizeOnConstraintChangesSbvgZTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI24CustomPresentationDetentP",
        name: "CustomPresentationDetent",
        reqs: &[("_$s7SwiftUI24CustomPresentationDetentP6height2in12CoreGraphics7CGFloatVSgAA0dE0V7ContextV_tFZTq", None)],
    },
    ProtocolSpec {
        mangled: "7SwiftUI6LayoutP",
        name: "Layout",
        reqs: &[
            ("_$s7SwiftUI6LayoutPAA10AnimatableTb", Some("7SwiftUI10AnimatableP")),
            ("_$s5Cache7SwiftUI6LayoutPTl", None),
            ("_$s7SwiftUI6LayoutP16layoutPropertiesAA0cE0VvgZTq", None),
            ("_$s7SwiftUI6LayoutP9makeCache8subviews0E0QzAA0C8SubviewsV_tFTq", None),
            ("_$s7SwiftUI6LayoutP11updateCache_8subviewsy0E0Qzz_AA0C8SubviewsVtFTq", None),
            ("_$s7SwiftUI6LayoutP7spacing8subviews5cacheAA11ViewSpacingVAA0C8SubviewsV_5CacheQzztFTq", None),
            ("_$s7SwiftUI6LayoutP12sizeThatFits8proposal8subviews5cacheSo6CGSizeVAA16ProposedViewSizeV_AA0C8SubviewsV5CacheQzztFTq", None),
            ("_$s7SwiftUI6LayoutP13placeSubviews2in8proposal8subviews5cacheySo6CGRectV_AA16ProposedViewSizeVAA0cE0V5CacheQzztFTq", None),
            ("_$s7SwiftUI6LayoutP17explicitAlignment2of2in8proposal8subviews5cache12CoreGraphics7CGFloatVSgAA010HorizontalE0V_So6CGRectVAA16ProposedViewSizeVAA0C8SubviewsV5CacheQzztFTq", None),
            ("_$s7SwiftUI6LayoutP17explicitAlignment2of2in8proposal8subviews5cache12CoreGraphics7CGFloatVSgAA08VerticalE0V_So6CGRectVAA16ProposedViewSizeVAA0C8SubviewsV5CacheQzztFTq", None),
            ("_$s7SwiftUI6LayoutP05_makeC4View4root6inputs4bodyAA01_E7OutputsVAA11_GraphValueVyxG_AA01_E6InputsVAA01_e4ListI0VAA01_J0V_ANtXEtFZTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI3AppP",
        name: "App",
        reqs: &[
            ("_$s7SwiftUI3AppP4BodyAC_AA5SceneTn", Some("7SwiftUI5SceneP")),
            ("_$s4Body7SwiftUI3AppPTl", None),
            ("_$s7SwiftUI3AppP4body4BodyQzvgTq", None),
            ("_$s7SwiftUI3AppPxycfCTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI5SceneP",
        name: "Scene",
        reqs: &[
            ("_$s7SwiftUI5SceneP4BodyAC_AaBTn", Some("7SwiftUI5SceneP")),
            ("_$s4Body7SwiftUI5ScenePTl", None),
            ("_$s7SwiftUI5SceneP4body4BodyQzvgTq", None),
            ("_$s7SwiftUI5SceneP10_makeScene5scene6inputsAA01_D7OutputsVAA11_GraphValueVyxG_AA01_D6InputsVtFZTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI8CommandsP",
        name: "Commands",
        reqs: &[
            ("_$s7SwiftUI8CommandsP4BodyAC_AaBTn", Some("7SwiftUI8CommandsP")),
            ("_$s4Body7SwiftUI8CommandsPTl", None),
            ("_$s7SwiftUI8CommandsP4body4BodyQzvgTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI7GestureP",
        name: "Gesture",
        reqs: &[
            ("_$s5Value7SwiftUI7GesturePTl", None),
            ("_$s7SwiftUI7GestureP4BodyAC_AaBTn", Some("7SwiftUI7GestureP")),
            ("_$s4Body7SwiftUI7GesturePTl", None),
            ("_$s7SwiftUI7GestureP4body4BodyQzvgTq", None),
        ],
    },
    ProtocolSpec { mangled: "7SwiftUI9ListStyleP", name: "ListStyle", reqs: &[] },
    ProtocolSpec { mangled: "7SwiftUI11PickerStyleP", name: "PickerStyle", reqs: &[] },
    ProtocolSpec { mangled: "7SwiftUI9MenuStyleP", name: "MenuStyle", reqs: &[] },
    ProtocolSpec { mangled: "7SwiftUI9FormStyleP", name: "FormStyle", reqs: &[] },
    ProtocolSpec { mangled: "7SwiftUI12TabViewStyleP", name: "TabViewStyle", reqs: &[] },
    ProtocolSpec { mangled: "7SwiftUI15DatePickerStyleP", name: "DatePickerStyle", reqs: &[] },
    ProtocolSpec { mangled: "7SwiftUI23NavigationSplitViewStyleP", name: "NavigationSplitViewStyle", reqs: &[] },
    ProtocolSpec { mangled: "7SwiftUI15TextEditorStyleP", name: "TextEditorStyle", reqs: &[] },
    ProtocolSpec { mangled: "7SwiftUI17TextSelectabilityP", name: "TextSelectability", reqs: &[] },
    ProtocolSpec { mangled: "7SwiftUI23CoordinateSpaceProtocolP", name: "CoordinateSpaceProtocol", reqs: &[] },
    ProtocolSpec { mangled: "7SwiftUI10TransitionP", name: "Transition", reqs: &[] },
    ProtocolSpec { mangled: "7SwiftUI20ScrollTargetBehaviorP", name: "ScrollTargetBehavior", reqs: &[] },
    ProtocolSpec {
        mangled: "7SwiftUI20DisclosureGroupStyleP",
        name: "DisclosureGroupStyle",
        reqs: &[
            ("_$s7SwiftUI20DisclosureGroupStyleP4BodyAC_AA4ViewTn", Some(VIEW)),
            ("_$s4Body7SwiftUI20DisclosureGroupStylePTl", None),
            ("_$s7SwiftUI20DisclosureGroupStyleP8makeBody13configuration0G0QzAA0cdE13ConfigurationV_tFTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "7SwiftUI18PresentationSizingP",
        name: "PresentationSizing",
        reqs: &[
            ("_$s7SwiftUI18PresentationSizingP12proposedSize3for7contextAA012ProposedViewF0VAA0cD4RootV_AA0cD7ContextVtFTq", None),
        ],
    },
    ProtocolSpec { mangled: "7SwiftUI15TableRowContentP", name: "TableRowContent", reqs: &[] },
    ProtocolSpec { mangled: "7SwiftUI22DynamicTableRowContentP", name: "DynamicTableRowContent", reqs: &[] },
    ProtocolSpec { mangled: "7SwiftUI18TableColumnContentP", name: "TableColumnContent", reqs: &[] },
    ProtocolSpec { mangled: "7SwiftUI10TableStyleP", name: "TableStyle", reqs: &[] },
    ProtocolSpec { mangled: "7SwiftUI10TabContentP", name: "TabContent", reqs: &[] },
    ProtocolSpec { mangled: "7SwiftUI17SliderTickContentP", name: "SliderTickContent", reqs: &[] },
    ProtocolSpec { mangled: "7SwiftUI13_ViewTraitKeyP", name: "_ViewTraitKey", reqs: &[] },
    ProtocolSpec { mangled: "7SwiftUI18_FormatSpecifiableP", name: "_FormatSpecifiable", reqs: &[] },
    ProtocolSpec {
        mangled: "17_StoreKit_SwiftUI16ProductViewStyleP",
        name: "ProductViewStyle",
        reqs: &[
            ("_$s17_StoreKit_SwiftUI16ProductViewStyleP4BodyAC_0cD00F0Tn", Some(VIEW)),
            ("_$s4Body17_StoreKit_SwiftUI16ProductViewStylePTl", None),
            ("_$s17_StoreKit_SwiftUI16ProductViewStyleP8makeBody13configuration0I0QzAA0efG13ConfigurationV_tFTq", None),
        ],
    },
    ProtocolSpec {
        mangled: "16CoreTransferable22TransferRepresentationP",
        name: "TransferRepresentation",
        reqs: &[],
    },
    ProtocolSpec {
        mangled: "16CoreTransferable0B0P",
        name: "Transferable",
        reqs: &[
            ("_$s16CoreTransferable0B0P14RepresentationAC_AA08TransferC0Tn", Some("16CoreTransferable22TransferRepresentationP")),
            ("_$s14Representation16CoreTransferable0C0PTl", None),
            ("_$s16CoreTransferable0B0P22transferRepresentation0D0QzvgZTq", None),
        ],
    },
    ProtocolSpec { mangled: "7SwiftUI16TimelineScheduleP", name: "TimelineSchedule", reqs: &[] },
    ProtocolSpec { mangled: "7SwiftUI13ControlWidgetP", name: "ControlWidget", reqs: &[] },
];

/// Requirement kind from a requirement descriptor symbol's suffix.
fn requirement_flags(sym: &str) -> u32 {
    if sym.ends_with("Tn") {
        return REQ_ASSOCIATED_CONFORMANCE;
    }
    if sym.ends_with("Tl") {
        return REQ_ASSOCIATED_TYPE;
    }
    if sym.ends_with("Tb") {
        return REQ_BASE_PROTOCOL;
    }
    let body = sym.strip_suffix("Tq").unwrap_or(sym);
    let (body, is_static) = match body.strip_suffix('Z') {
        Some(b) => (b, true),
        None => (body, false),
    };
    let kind = if body.ends_with("vg") {
        REQ_GETTER
    } else if body.ends_with("vs") {
        REQ_SETTER
    } else if body.ends_with("vM") {
        REQ_MODIFY_COROUTINE
    } else if body.ends_with("fC") {
        REQ_INIT
    } else {
        REQ_METHOD
    };
    if is_static || kind == REQ_INIT {
        kind
    } else {
        kind | REQ_INSTANCE
    }
}

/// The associated type name an `…Tl` symbol declares (`_$s4Body7SwiftUI4ViewPTl` → `Body`).
fn assoc_name(sym: &str) -> Option<&str> {
    let rest = sym.strip_prefix("_$s")?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let len: usize = rest[..digits].parse().ok()?;
    rest.get(digits..digits + len)
}

pub struct Protocols {
    by_mangled: HashMap<&'static str, usize>,
    by_name: HashMap<&'static str, usize>,
    /// Requirement descriptor address by symbol.
    reqs: HashMap<&'static str, usize>,
    /// Protocol descriptor that owns each requirement.
    owner: HashMap<usize, usize>,
    /// `TL` (requirements base) per protocol.
    base: HashMap<usize, usize>,
}

pub fn protocols() -> &'static Protocols {
    static P: OnceLock<Protocols> = OnceLock::new();
    P.get_or_init(|| {
        let mut p = Protocols {
            by_mangled: HashMap::new(),
            by_name: HashMap::new(),
            reqs: HashMap::new(),
            owner: HashMap::new(),
            base: HashMap::new(),
        };
        let mut pending_assoc: Vec<(usize, &'static str)> = Vec::new();
        for spec in SPECS {
            let flags: Vec<(u32, usize)> = spec.reqs.iter().map(|(s, _)| (requirement_flags(s), 0)).collect();
            let names: Vec<&str> = spec.reqs.iter().filter(|(s, _)| s.ends_with("Tl")).filter_map(|(s, _)| assoc_name(s)).collect();
            let (proto, addrs) = alloc_protocol_with_requirements(spec.name, &flags, &names);
            register_known_protocol(spec.mangled, proto);
            p.by_mangled.insert(spec.mangled, proto as usize);
            p.by_name.insert(spec.name, proto as usize);
            if let Some(&first) = addrs.first() {
                p.base.insert(proto as usize, first - 8);
            }
            for (&(sym, target), &addr) in spec.reqs.iter().zip(addrs.iter()) {
                p.reqs.insert(sym, addr);
                p.owner.insert(addr, proto as usize);
                if let Some(t) = target {
                    pending_assoc.push((addr, t));
                }
            }
        }
        for (addr, target) in pending_assoc {
            let proto = p.by_mangled.get(target).copied().or_else(|| obuntu_abi_swift::metadata::lookup_known_protocol(target));
            if let Some(proto) = proto {
                set_associated_conformance_protocol(addr, proto as *const ProtocolDescriptor);
            }
        }
        p
    })
}

impl Protocols {
    /// Protocol descriptor by mangled name (`7SwiftUI4ViewP`).
    pub fn get(&self, mangled: &str) -> usize {
        self.by_mangled.get(mangled).copied().unwrap_or(0)
    }

    /// Protocol descriptor by unmangled Swift name (`_VariadicView_MultiViewRoot`).
    pub fn by_name(&self, name: &str) -> usize {
        self.by_name.get(name).copied().unwrap_or(0)
    }

    /// Requirement descriptor by symbol.
    pub fn requirement(&self, sym: &str) -> usize {
        self.reqs.get(sym).copied().unwrap_or(0)
    }

    /// Witness-table slot of a requirement: `(requirement - TL) / 8`.
    pub fn slot(&self, sym: &str) -> Option<usize> {
        let req = self.requirement(sym);
        let proto = *self.owner.get(&req)?;
        let base = *self.base.get(&proto)?;
        Some((req - base) / 8)
    }

    /// Requirement descriptors of a protocol, in table order.
    pub fn requirements_of(&self, proto: usize) -> Vec<usize> {
        let Some(&base) = self.base.get(&proto) else { return Vec::new() };
        (1..).map(|i| base + i * 8).take_while(|r| self.owner.get(r) == Some(&proto)).collect()
    }

    /// Requirements base (`TL`) of a protocol.
    pub fn base(&self, proto: usize) -> usize {
        self.base.get(&proto).copied().unwrap_or(0)
    }

    pub fn register_symbols(&self, syms: &mut HashMap<&'static str, usize>) {
        for spec in SPECS {
            let proto = self.get(spec.mangled);
            let mp: &'static str = Box::leak(format!("_$s{}Mp", spec.mangled.strip_suffix('P').unwrap_or(spec.mangled)).into_boxed_str());
            let tl: &'static str = Box::leak(format!("_$s{}TL", spec.mangled.strip_suffix('P').unwrap_or(spec.mangled)).into_boxed_str());
            syms.insert(mp, proto);
            syms.insert(tl, self.base(proto));
            for (sym, _) in spec.reqs {
                syms.insert(sym, self.requirement(sym));
            }
        }
    }
}

pub fn view_protocol() -> usize {
    protocols().get(VIEW)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requirement_kinds_follow_symbol_suffixes() {
        assert_eq!(requirement_flags("_$s7SwiftUI4ViewP4body4BodyQzvgTq"), REQ_GETTER | REQ_INSTANCE);
        assert_eq!(requirement_flags("_$s7SwiftUI4ViewP14_viewListCount6inputsSiSgAA01_ceF6InputsV_tFZTq"), REQ_METHOD);
        assert_eq!(requirement_flags("_$s4Body7SwiftUI4ViewPTl"), REQ_ASSOCIATED_TYPE);
        assert_eq!(requirement_flags("_$s7SwiftUI4ViewP4BodyAC_AaBTn"), REQ_ASSOCIATED_CONFORMANCE);
        assert_eq!(assoc_name("_$s4Body7SwiftUI4ViewPTl"), Some("Body"));
        assert_eq!(assoc_name("_$s10NSViewType7SwiftUI0A13RepresentablePTl"), Some("NSViewType"));
    }

    #[test]
    fn view_body_has_a_slot_after_its_associated_type() {
        let p = protocols();
        let body = p.slot("_$s7SwiftUI4ViewP4body4BodyQzvgTq").unwrap();
        let assoc = p.slot("_$s4Body7SwiftUI4ViewPTl").unwrap();
        assert!(body > assoc && assoc >= 1);
        let info = obuntu_abi_swift::metadata::protocol_requirements_info(view_protocol()).unwrap();
        assert_eq!(info.assoc_names, vec!["Body".to_owned()]);
    }
}
