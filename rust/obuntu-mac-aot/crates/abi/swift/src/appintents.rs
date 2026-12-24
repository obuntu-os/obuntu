//! Apple `AppIntents.framework`: the protocol descriptors apps conform to (`AppIntent`,
//! `AppEnum`, `AppShortcutsProvider`, ...) with their requirement descriptors, and the
//! `AppShortcutsProvider` system hooks.
//!
//! Apps declare intents and shortcuts through conformances; the system (Shortcuts,
//! Spotlight, Siri) reads them out of process. Conformance records in the app point at
//! these descriptors, so they must exist for `swift_conformsToProtocol` to walk them.
//! There is no Shortcuts service on Linux, so asking it to refresh an app's shortcut
//! parameters has nothing to notify and completes immediately.

use crate::metadata::{
    alloc_protocol_with_requirements, REQ_ASSOCIATED_CONFORMANCE, REQ_ASSOCIATED_TYPE,
    REQ_BASE_PROTOCOL, REQ_GETTER, REQ_INIT, REQ_INSTANCE, REQ_METHOD,
};
use std::collections::HashMap;

/// AppIntents protocols: (mangled protocol symbol, name, requirement symbols).
const PROTOCOLS: &[(&str, &str, &[&str])] = &[
    ("_$s10AppIntents09_SupportsA12DependenciesMp", "_SupportsAppDependencies", &[]),
    (
        "_$s10AppIntents0A17ShortcutsProviderMp",
        "AppShortcutsProvider",
        &[
            "_$s10AppIntents0A17ShortcutsProviderP03appC0SayAA0A8ShortcutVGvgZTq",
            "_$s10AppIntents0A17ShortcutsProviderP17shortcutTileColorAA08ShortcutfG0OvgZTq",
        ],
    ),
    (
        "_$s10AppIntents0A4EnumMp",
        "AppEnum",
        &[
            "_$s10AppIntents0A4EnumP8RawValueSY_s25LosslessStringConvertibleTn",
            "_$s10AppIntents0A4EnumPAA0A5ValueTb",
            "_$s10AppIntents0A4EnumPAA26StaticDisplayRepresentableTb",
            "_$s10AppIntents0A4EnumPSYTb",
        ],
    ),
    (
        "_$s10AppIntents0A5ValueMp",
        "AppValue",
        &[
            "_$s10AppIntents0A5ValuePAA07_IntentC0Tb",
            "_$s10AppIntents0A5ValuePAA24PersistentlyIdentifiableTb",
            "_$s10AppIntents0A5ValuePAA24TypeDisplayRepresentableTb",
        ],
    ),
    (
        "_$s10AppIntents0A6IntentMp",
        "AppIntent",
        &[
            "_$s10AppIntents0A6IntentP04openA7WhenRunSbvgZTq",
            "_$s10AppIntents0A6IntentP11descriptionAA0C11DescriptionVSgvgZTq",
            "_$s10AppIntents0A6IntentP14isDiscoverableSbvgZTq",
            "_$s10AppIntents0A6IntentP14supportedModesAA0cE0VvgZTq",
            "_$s10AppIntents0A6IntentP16parameterSummary0E7ContentQzvgZTq",
            "_$s10AppIntents0A6IntentP20authenticationPolicyAA0c14AuthenticationE0OvgZTq",
            "_$s10AppIntents0A6IntentP23allowedExecutionTargetsAA0ceF0VvgZTq",
            "_$s10AppIntents0A6IntentP5title10Foundation23LocalizedStringResourceVvgZTq",
            "_$s10AppIntents0A6IntentP7perform13PerformResultQzyYaKFTq",
            "_$s10AppIntents0A6IntentPxycfCTq",
            "_$s10AppIntents0A6IntentP13PerformResultAC_AA0cE0Tn",
            "_$s10AppIntents0A6IntentP14SummaryContentAC_AA09ParameterD0Tn",
            "_$s10AppIntents0A6IntentPAA09_SupportsA12DependenciesTb",
            "_$s10AppIntents0A6IntentPAA24PersistentlyIdentifiableTb",
            "_$s13PerformResult10AppIntents0C6IntentPTl",
            "_$s14SummaryContent10AppIntents0C6IntentPTl",
        ],
    ),
    (
        "_$s10AppIntents020CustomIntentMigratedaD0Mp",
        "CustomIntentMigratedAppIntent",
        &[
            "_$s10AppIntents020CustomIntentMigratedaD0P15intentClassNameSSvgZTq",
            "_$s10AppIntents020CustomIntentMigratedaD0PAA0aD0Tb",
        ],
    ),
    (
        "_$s10AppIntents0A6EntityMp",
        "AppEntity",
        &[
            "_$s10AppIntents0A6EntityP12DefaultQueryAC_AA0cE0Tn",
            "_$s10AppIntents0A6EntityP12defaultQuery07DefaultE0QzvgZTq",
            "_$s10AppIntents0A6EntityP2IDs12IdentifiableP_AA0C21IdentifierConvertibleTn",
            "_$s10AppIntents0A6EntityPAA0A5ValueTb",
            "_$s10AppIntents0A6EntityPAA20DisplayRepresentableTb",
            "_$s10AppIntents0A6EntityPs12IdentifiableTb",
            "_$s12DefaultQuery10AppIntents0C6EntityPTl",
        ],
    ),
    (
        "_$s10AppIntents09TransientA6EntityMp",
        "TransientAppEntity",
        &[
            "_$s10AppIntents09TransientA6EntityPAA0aD0Tb",
            "_$s10AppIntents09TransientA6EntityPxycfCTq",
        ],
    ),
    ("_$s10AppIntents12IntentResultMp", "IntentResult", &[]),
    ("_$s10AppIntents12ReturnsValueMp", "ReturnsValue", &[]),
    (
        "_$s10AppIntents20DisplayRepresentableMp",
        "DisplayRepresentable",
        &[
            "_$s10AppIntents20DisplayRepresentablePAA04TypecD0Tb",
            "_$s10AppIntents20DisplayRepresentablePAA08InstancecD0Tb",
        ],
    ),
    (
        "_$s10AppIntents28InstanceDisplayRepresentableMp",
        "InstanceDisplayRepresentable",
        &[
            "_$s10AppIntents28InstanceDisplayRepresentableP10Foundation40CustomLocalizedStringResourceConvertibleTb",
            "_$s10AppIntents28InstanceDisplayRepresentableP21displayRepresentationAA0dG0VvgTq",
        ],
    ),
    (
        "_$s10AppIntents12_IntentValueMp",
        "_IntentValue",
        &[
            "_$s10AppIntents12_IntentValueP28defaultResolverSpecification0G0QzvgZTq",
            "_$s10AppIntents12_IntentValueP0D4TypeAC_AaBTn",
            "_$s10AppIntents12_IntentValueP13SpecificationAC_AA08ResolverE0Tn",
            "_$s10AppIntents12_IntentValueP13UnwrappedTypeAC_AaBTn",
            "_$s13Specification10AppIntents12_IntentValuePTl",
            "_$s13UnwrappedType10AppIntents12_IntentValuePTl",
            "_$s9ValueType10AppIntents07_IntentA0PTl",
        ],
    ),
    ("_$s10AppIntents16ParameterSummaryMp", "ParameterSummary", &[]),
    (
        "_$s10AppIntents24CaseDisplayRepresentableMp",
        "CaseDisplayRepresentable",
        &["_$s10AppIntents24CaseDisplayRepresentableP04caseD15RepresentationsSDyxAA0D14RepresentationVGvgZTq"],
    ),
    (
        "_$s10AppIntents24PersistentlyIdentifiableMp",
        "PersistentlyIdentifiable",
        &["_$s10AppIntents24PersistentlyIdentifiableP20persistentIdentifierSSvgZTq"],
    ),
    (
        "_$s10AppIntents24TypeDisplayRepresentableMp",
        "TypeDisplayRepresentable",
        &["_$s10AppIntents24TypeDisplayRepresentableP04typeD14RepresentationAA0cdG0VvgZTq"],
    ),
    ("_$s10AppIntents26StaticDisplayRepresentableMp", "StaticDisplayRepresentable", &[]),
];

/// `static AppShortcutsProvider.updateAppShortcutParameters()`: tells the Shortcuts
/// service to re-read the provider's parameterised phrases. No such service runs on
/// Linux, so there is nothing to refresh.
extern "C" fn update_app_shortcut_parameters() {}

fn req_flags_for_sym(sym: &str) -> u32 {
    if sym.ends_with("Tb") {
        REQ_BASE_PROTOCOL
    } else if sym.ends_with("Tl") {
        REQ_ASSOCIATED_TYPE
    } else if sym.ends_with("Tn") {
        REQ_ASSOCIATED_CONFORMANCE
    } else if sym.ends_with("cfCTq") {
        REQ_INIT
    } else if sym.ends_with("vgZTq") {
        REQ_GETTER
    } else if sym.ends_with("vgTq") {
        REQ_GETTER | REQ_INSTANCE
    } else if sym.ends_with("FZTq") {
        REQ_METHOD
    } else {
        REQ_METHOD | REQ_INSTANCE
    }
}

pub fn register_appintents_symbols(syms: &mut HashMap<&'static str, usize>) {
    for &(sym, name, reqs) in PROTOCOLS {
        let req_flags: Vec<(u32, usize)> = reqs.iter().map(|r| (req_flags_for_sym(r), 0)).collect();
        let (proto, addrs) = alloc_protocol_with_requirements(name, &req_flags, &[]);
        syms.insert(sym, proto as usize);
        for (&r, &addr) in reqs.iter().zip(addrs.iter()) {
            syms.insert(r, addr);
        }
    }
    syms.insert(
        "_$s10AppIntents0A17ShortcutsProviderPAAE06updateA18ShortcutParametersyyFZ",
        update_app_shortcut_parameters as *const () as usize,
    );
}
