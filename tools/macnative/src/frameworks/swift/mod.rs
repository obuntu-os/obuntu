//! Obuntu's Darwin-ABI Swift 5 runtime, standard library, Concurrency,
//! Foundation/Dispatch/ObjectiveC/os/CoreFoundation/CoreGraphics overlays,
//! Combine, Observation, and SwiftUI (on AppKit + CoreGraphics + QuartzCore).

#![allow(non_snake_case)]

pub mod abi;
pub mod adaptors;
pub mod arena;
pub mod cast;
pub mod codable;
pub mod collections;
pub mod combine;
pub mod observation;
pub mod concurrency;
pub mod conformance;
pub mod cryptokit;
pub mod demangle;
pub mod desc;
pub mod dispatch_overlay;
pub mod errors;
pub mod format_style;
pub mod foundation_ext;
pub mod foundation_text;
pub mod foundation_types;
pub mod generic;
pub mod heap;
pub mod interop;
pub mod iterators;
pub mod keypath;
pub mod meta_synth;
pub mod metadata;
pub mod mirror;
pub mod overlays;
pub mod platform_overlays;
pub mod protocols;
pub mod regex_engine;
pub mod sections;
pub mod container_eq;
pub mod gtype;
pub mod sequence;
pub mod stdlib;
pub mod stdlib_ext;
pub mod string_ext;
pub mod swift_value;
pub mod swiftui;
pub mod swiftui_ext;
pub mod swiftui_full;
pub mod swiftui_views;
pub mod swiftui_env;
pub mod tipkit;
#[cfg(test)]
mod zz_probe;

use crate::frameworks::objc::Section;
use std::sync::OnceLock;

/// Ensure Swift root classes (`SwiftObject`, `_SwiftNativeNSError`, `NSHostingView`),
/// core stdlib descriptors/metadata, and protocols are registered.
pub fn ensure() {
    static INIT: OnceLock<()> = OnceLock::new();
    INIT.get_or_init(|| {
        let _ = interop::swift_object_class();
        let _ = errors::error_box_metadata();
        stdlib::ensure();
        foundation_types::ensure();
        concurrency::ensure();
        combine::ensure();
        swiftui::ensure();
        tipkit::ensure();
        cryptokit::ensure();
    });
}

/// Register `__swift5_*` metadata sections from a loaded Mach-O image.
pub fn map_image(path: &str, sects: &[Section]) {
    ensure();
    sections::map_image(path, sects);
}

/// Resolve any `libswiftCore`, `libswift_Concurrency`, overlay, Combine,
/// Observation, or SwiftUI symbol (Mach-O leading `_` spelling).
pub fn resolve(name: &str) -> Option<u64> {
    ensure();
    // ObjC class symbols owned by the Swift runtime
    match name {
        "_OBJC_CLASS_$_SwiftObject" | "_OBJC_CLASS_$__TtCs12_SwiftObject" | "_OBJC_CLASS_$__SwiftObject" => {
            return Some(interop::swift_object_class());
        }
        "_OBJC_METACLASS_$_SwiftObject" | "_OBJC_METACLASS_$__TtCs12_SwiftObject" | "_OBJC_METACLASS_$__SwiftObject" => {
            return Some(interop::swift_object_metaclass());
        }
        "_OBJC_CLASS_$__SwiftNativeNSError" => return Some(errors::native_nserror_class()),
        "__swift_stdlib_reportUnimplementedInitializer" => {
            return Some(generic::swift_stdlib_reportUnimplementedInitializer as *const () as u64);
        }
        "__swift_exceptionPersonality" => {
            return crate::frameworks::objc::resolve("___objc_personality_v0");
        }
        _ => {}
    }
    if name.starts_with("__swift_FORCE_LOAD_$_") {
        static FORCE_LOAD_ANCHOR: u64 = 0;
        return Some(&FORCE_LOAD_ANCHOR as *const u64 as u64);
    }

    if let Some(a) = resolve_runtime_c(name) {
        return Some(a);
    }
    if let Some(a) = keypath::resolve(name) {
        return Some(a);
    }
    if let Some(a) = concurrency::resolve(name) {
        return Some(a);
    }
    if let Some(a) = iterators::resolve(name) {
        return Some(a);
    }
    if let Some(a) = collections::resolve(name) {
        return Some(a);
    }
    if let Some(a) = adaptors::resolve(name) {
        return Some(a);
    }
    if let Some(a) = container_eq::resolve(name) {
        return Some(a);
    }
    if let Some(a) = sequence::resolve(name) {
        return Some(a);
    }
    if let Some(a) = string_ext::resolve(name) {
        return Some(a);
    }
    if let Some(a) = mirror::resolve(name) {
        return Some(a);
    }
    if let Some(a) = stdlib::resolve(name) {
        return Some(a);
    }
    if let Some(a) = dispatch_overlay::resolve(name) {
        return Some(a);
    }
    if let Some(a) = foundation_text::resolve(name) {
        return Some(a);
    }
    if let Some(a) = swift_value::resolve(name) {
        return Some(a);
    }
    if let Some(a) = codable::resolve(name) {
        return Some(a);
    }
    if let Some(a) = overlays::resolve(name) {
        return Some(a);
    }
    if let Some(a) = foundation_types::resolve(name) {
        return Some(a);
    }
    if let Some(a) = combine::resolve(name) {
        return Some(a);
    }
    if let Some(a) = swiftui_env::resolve(name) {
        return Some(a);
    }
    if let Some(a) = swiftui_views::resolve(name) {
        return Some(a);
    }
    if let Some(a) = swiftui::resolve(name) {
        return Some(a);
    }
    if let Some(a) = tipkit::resolve(name) {
        return Some(a);
    }
    if let Some(a) = cryptokit::resolve(name) {
        return Some(a);
    }
    if let Some(a) = format_style::resolve(name) {
        return Some(a);
    }
    if let Some(a) = protocols::resolve(name) {
        return Some(a);
    }
    if let Some(a) = platform_overlays::resolve(name) {
        return Some(a);
    }
    if let Some(a) = regex_engine::resolve(name) {
        return Some(a);
    }
    if let Some(a) = stdlib_ext::resolve(name) {
        return Some(a);
    }
    if let Some(a) = foundation_ext::resolve(name) {
        return Some(a);
    }
    if let Some(a) = swiftui_full::resolve(name) {
        return Some(a);
    }
    if let Some(a) = meta_synth::resolve(name) {
        return Some(a);
    }
    None
}

extern "C" fn swift_init_enum_single_case(enum_md: u64, flags: u64, payload_layout: u64) {
    generic::swift_initEnumMetadataSinglePayload(enum_md, flags, payload_layout, 0);
}

extern "C" fn swift_get_metadata_kind(md: u64) -> u64 {
    metadata::kind(md)
}

fn resolve_runtime_c(name: &str) -> Option<u64> {
    let hit = match name {
        // Heap allocation & refcounting
        "_swift_slowAlloc" => heap::swift_slowAlloc as *const () as u64,
        "_swift_slowDealloc" => heap::swift_slowDealloc as *const () as u64,
        "_swift_allocObject" => heap::swift_allocObject as *const () as u64,
        "_swift_initStackObject" => heap::swift_initStackObject as *const () as u64,
        "_swift_initStaticObject" => heap::swift_initStaticObject as *const () as u64,
        "_swift_verifyEndOfLifetime" => heap::swift_verifyEndOfLifetime as *const () as u64,
        "_swift_retain" => heap::swift_retain as *const () as u64,
        "_swift_retain_n" => heap::swift_retain_n as *const () as u64,
        "_swift_nonatomic_retain" => heap::swift_nonatomic_retain as *const () as u64,
        "_swift_nonatomic_retain_n" => heap::swift_nonatomic_retain_n as *const () as u64,
        "_swift_tryRetain" => heap::swift_tryRetain as *const () as u64,
        "_swift_release" => heap::swift_release as *const () as u64,
        "_swift_release_n" => heap::swift_release_n as *const () as u64,
        "_swift_nonatomic_release" => heap::swift_nonatomic_release as *const () as u64,
        "_swift_nonatomic_release_n" => heap::swift_nonatomic_release_n as *const () as u64,
        "_swift_setDeallocating" => heap::swift_setDeallocating as *const () as u64,
        "_swift_retainCount" => heap::swift_retainCount as *const () as u64,
        "_swift_unownedRetainCount" => heap::swift_unownedRetainCount as *const () as u64,
        "_swift_weakRetainCount" => heap::swift_weakRetainCount as *const () as u64,
        "_swift_deallocObject" => heap::swift_deallocObject as *const () as u64,
        "_swift_deallocUninitializedObject" => heap::swift_deallocUninitializedObject as *const () as u64,
        "_swift_deallocClassInstance" => heap::swift_deallocClassInstance as *const () as u64,
        "_swift_deallocPartialClassInstance" => heap::swift_deallocPartialClassInstance as *const () as u64,
        // Unowned
        "_swift_unownedRetain" => heap::swift_unownedRetain as *const () as u64,
        "_swift_unownedRetain_n" => heap::swift_unownedRetain_n as *const () as u64,
        "_swift_nonatomic_unownedRetain" => heap::swift_nonatomic_unownedRetain as *const () as u64,
        "_swift_unownedRelease" => heap::swift_unownedRelease as *const () as u64,
        "_swift_unownedRelease_n" => heap::swift_unownedRelease_n as *const () as u64,
        "_swift_nonatomic_unownedRelease" => heap::swift_nonatomic_unownedRelease as *const () as u64,
        "_swift_unownedRetainStrong" => heap::swift_unownedRetainStrong as *const () as u64,
        "_swift_nonatomic_unownedRetainStrong" => heap::swift_nonatomic_unownedRetainStrong as *const () as u64,
        "_swift_unownedRetainStrongAndRelease" => heap::swift_unownedRetainStrongAndRelease as *const () as u64,
        "_swift_unownedCheck" => heap::swift_unownedCheck as *const () as u64,
        "_swift_unownedInit" => heap::swift_unownedInit as *const () as u64,
        "_swift_unownedAssign" => heap::swift_unownedAssign as *const () as u64,
        "_swift_unownedLoadStrong" => heap::swift_unownedLoadStrong as *const () as u64,
        "_swift_unownedTakeStrong" => heap::swift_unownedTakeStrong as *const () as u64,
        "_swift_unownedDestroy" => heap::swift_unownedDestroy as *const () as u64,
        "_swift_unownedCopyInit" => heap::swift_unownedCopyInit as *const () as u64,
        "_swift_unownedTakeInit" => heap::swift_unownedTakeInit as *const () as u64,
        "_swift_unownedCopyAssign" => heap::swift_unownedCopyAssign as *const () as u64,
        "_swift_unownedTakeAssign" => heap::swift_unownedTakeAssign as *const () as u64,
        // Weak
        "_swift_weakInit" => heap::swift_weakInit as *const () as u64,
        "_swift_weakAssign" => heap::swift_weakAssign as *const () as u64,
        "_swift_weakLoadStrong" => heap::swift_weakLoadStrong as *const () as u64,
        "_swift_weakTakeStrong" => heap::swift_weakTakeStrong as *const () as u64,
        "_swift_weakDestroy" => heap::swift_weakDestroy as *const () as u64,
        "_swift_weakCopyInit" => heap::swift_weakCopyInit as *const () as u64,
        "_swift_weakTakeInit" => heap::swift_weakTakeInit as *const () as u64,
        "_swift_weakCopyAssign" => heap::swift_weakCopyAssign as *const () as u64,
        "_swift_weakTakeAssign" => heap::swift_weakTakeAssign as *const () as u64,
        // Uniqueness (zero-extend bool -> u64 so arm64 AAPCS64 callers see clean 32/64-bit w0/x0)
        "_swift_isUniquelyReferenced_native" => {
            extern "C" fn w(obj: u64) -> u64 { heap::swift_isUniquelyReferenced_native(obj) as u64 }
            w as *const () as u64
        }
        "_swift_isUniquelyReferenced_nonNull_native" => {
            extern "C" fn w(obj: u64) -> u64 { heap::swift_isUniquelyReferenced_nonNull_native(obj) as u64 }
            w as *const () as u64
        }
        "_swift_isUniquelyReferenced" => {
            extern "C" fn w(obj: u64) -> u64 { heap::swift_isUniquelyReferenced(obj) as u64 }
            w as *const () as u64
        }
        "_swift_isUniquelyReferenced_nonNull" => {
            extern "C" fn w(obj: u64) -> u64 { heap::swift_isUniquelyReferenced_nonNull(obj) as u64 }
            w as *const () as u64
        }
        "_swift_isUniquelyReferencedNonObjC" => {
            extern "C" fn w(obj: u64) -> u64 { heap::swift_isUniquelyReferencedNonObjC(obj) as u64 }
            w as *const () as u64
        }
        "_swift_isUniquelyReferencedNonObjC_nonNull" => {
            extern "C" fn w(obj: u64) -> u64 { heap::swift_isUniquelyReferencedNonObjC_nonNull(obj) as u64 }
            w as *const () as u64
        }
        "_swift_isUniquelyReferenced_nonNull_bridgeObject" => {
            extern "C" fn w(b: u64) -> u64 { heap::swift_isUniquelyReferenced_nonNull_bridgeObject(b) as u64 }
            w as *const () as u64
        }
        "_swift_isUniquelyReferencedNonObjC_nonNull_bridgeObject" => {
            extern "C" fn w(b: u64) -> u64 { heap::swift_isUniquelyReferencedNonObjC_nonNull_bridgeObject(b) as u64 }
            w as *const () as u64
        }
        "_swift_isUniquelyReferencedOrPinned_nonNull_native" => {
            extern "C" fn w(obj: u64) -> u64 { heap::swift_isUniquelyReferencedOrPinned_nonNull_native(obj) as u64 }
            w as *const () as u64
        }
        "_swift_isEscapingClosureAtFileLocation" => {
            extern "C" fn w(obj: u64, file: u64, file_len: i32, line: i32, col: i32, verification: u32) -> u64 {
                heap::swift_isEscapingClosureAtFileLocation(obj, file, file_len, line, col, verification) as u64
            }
            w as *const () as u64
        }
        // BridgeObject
        "_swift_bridgeObjectRetain" => heap::swift_bridgeObjectRetain as *const () as u64,
        "_swift_bridgeObjectRetain_n" => heap::swift_bridgeObjectRetain_n as *const () as u64,
        "_swift_nonatomic_bridgeObjectRetain" => heap::swift_nonatomic_bridgeObjectRetain as *const () as u64,
        "_swift_bridgeObjectRelease" => heap::swift_bridgeObjectRelease as *const () as u64,
        "_swift_bridgeObjectRelease_n" => heap::swift_bridgeObjectRelease_n as *const () as u64,
        "_swift_nonatomic_bridgeObjectRelease" => heap::swift_nonatomic_bridgeObjectRelease as *const () as u64,
        // UnknownObject
        "_swift_unknownObjectRetain" => heap::swift_unknownObjectRetain as *const () as u64,
        "_swift_unknownObjectRetain_n" => heap::swift_unknownObjectRetain_n as *const () as u64,
        "_swift_nonatomic_unknownObjectRetain" => heap::swift_nonatomic_unknownObjectRetain as *const () as u64,
        "_swift_unknownObjectRelease" => heap::swift_unknownObjectRelease as *const () as u64,
        "_swift_unknownObjectRelease_n" => heap::swift_unknownObjectRelease_n as *const () as u64,
        "_swift_nonatomic_unknownObjectRelease" => heap::swift_nonatomic_unknownObjectRelease as *const () as u64,
        "_swift_unknownObjectWeakInit" => heap::swift_unknownObjectWeakInit as *const () as u64,
        "_swift_unknownObjectWeakAssign" => heap::swift_unknownObjectWeakAssign as *const () as u64,
        "_swift_unknownObjectWeakLoadStrong" => heap::swift_unknownObjectWeakLoadStrong as *const () as u64,
        "_swift_unknownObjectWeakTakeStrong" => heap::swift_unknownObjectWeakTakeStrong as *const () as u64,
        "_swift_unknownObjectWeakDestroy" => heap::swift_unknownObjectWeakDestroy as *const () as u64,
        "_swift_unknownObjectWeakCopyInit" => heap::swift_unknownObjectWeakCopyInit as *const () as u64,
        "_swift_unknownObjectWeakTakeInit" => heap::swift_unknownObjectWeakTakeInit as *const () as u64,
        "_swift_unknownObjectWeakCopyAssign" => heap::swift_unknownObjectWeakCopyAssign as *const () as u64,
        "_swift_unknownObjectWeakTakeAssign" => heap::swift_unknownObjectWeakTakeAssign as *const () as u64,
        "_swift_unknownObjectUnownedInit" => heap::swift_unknownObjectUnownedInit as *const () as u64,
        "_swift_unknownObjectUnownedAssign" => heap::swift_unknownObjectUnownedAssign as *const () as u64,
        "_swift_unknownObjectUnownedLoadStrong" => heap::swift_unknownObjectUnownedLoadStrong as *const () as u64,
        "_swift_unknownObjectUnownedTakeStrong" => heap::swift_unknownObjectUnownedTakeStrong as *const () as u64,
        "_swift_unknownObjectUnownedDestroy" => heap::swift_unknownObjectUnownedDestroy as *const () as u64,
        "_swift_unknownObjectUnownedCopyInit" => heap::swift_unknownObjectUnownedCopyInit as *const () as u64,
        "_swift_unknownObjectUnownedTakeInit" => heap::swift_unknownObjectUnownedTakeInit as *const () as u64,
        "_swift_unknownObjectUnownedCopyAssign" => heap::swift_unknownObjectUnownedCopyAssign as *const () as u64,
        "_swift_unknownObjectUnownedTakeAssign" => heap::swift_unknownObjectUnownedTakeAssign as *const () as u64,
        // Boxes
        "_swift_allocBox" => heap::swift_allocBox as *const () as u64,
        "_swift_makeBoxUnique" => heap::swift_makeBoxUnique as *const () as u64,
        "_swift_deallocBox" => heap::swift_deallocBox as *const () as u64,
        "_swift_projectBox" => heap::swift_projectBox as *const () as u64,
        "_swift_allocEmptyBox" => heap::swift_allocEmptyBox as *const () as u64,
        // Structural metadata
        "_swift_getTupleTypeMetadata" => metadata::swift_getTupleTypeMetadata as *const () as u64,
        "_swift_getTupleTypeMetadata2" => metadata::swift_getTupleTypeMetadata2 as *const () as u64,
        "_swift_getTupleTypeMetadata3" => metadata::swift_getTupleTypeMetadata3 as *const () as u64,
        "_swift_getTupleTypeLayout" => metadata::swift_getTupleTypeLayout as *const () as u64,
        "_swift_getTupleTypeLayout2" => metadata::swift_getTupleTypeLayout2 as *const () as u64,
        "_swift_getTupleTypeLayout3" => metadata::swift_getTupleTypeLayout3 as *const () as u64,
        "_swift_getFunctionTypeMetadata" => metadata::swift_getFunctionTypeMetadata as *const () as u64,
        "_swift_getFunctionTypeMetadata0" => metadata::swift_getFunctionTypeMetadata0 as *const () as u64,
        "_swift_getFunctionTypeMetadata1" => metadata::swift_getFunctionTypeMetadata1 as *const () as u64,
        "_swift_getFunctionTypeMetadata2" => metadata::swift_getFunctionTypeMetadata2 as *const () as u64,
        "_swift_getFunctionTypeMetadata3" => metadata::swift_getFunctionTypeMetadata3 as *const () as u64,
        "_swift_getFunctionTypeMetadataDifferentiable" => metadata::swift_getFunctionTypeMetadataDifferentiable as *const () as u64,
        "_swift_getFunctionTypeMetadataGlobalActor" => metadata::swift_getFunctionTypeMetadataGlobalActor as *const () as u64,
        "_swift_getExtendedFunctionTypeMetadata" => metadata::swift_getExtendedFunctionTypeMetadata as *const () as u64,
        "_swift_getMetatypeMetadata" => metadata::swift_getMetatypeMetadata as *const () as u64,
        "_swift_getExistentialMetatypeMetadata" => metadata::swift_getExistentialMetatypeMetadata as *const () as u64,
        "_swift_getExistentialTypeMetadata" => metadata::swift_getExistentialTypeMetadata as *const () as u64,
        // Generic / nominal metadata & layouts
        "_swift_getGenericMetadata" => generic::swift_getGenericMetadata as *const () as u64,
        "_swift_allocateGenericClassMetadata" => generic::swift_allocateGenericClassMetadata as *const () as u64,
        "_swift_allocateGenericValueMetadata" => generic::swift_allocateGenericValueMetadata as *const () as u64,
        "_swift_getSingletonMetadata" => generic::swift_getSingletonMetadata as *const () as u64,
        "_swift_getForeignTypeMetadata" => generic::swift_getForeignTypeMetadata as *const () as u64,
        "_swift_checkMetadataState" => generic::swift_checkMetadataState as *const () as u64,
        "_swift_initClassMetadata2" => generic::swift_initClassMetadata2 as *const () as u64,
        "_swift_updateClassMetadata2" => generic::swift_updateClassMetadata2 as *const () as u64,
        "_swift_initStructMetadata" => generic::swift_initStructMetadata as *const () as u64,
        "_swift_initEnumMetadataSinglePayload" => generic::swift_initEnumMetadataSinglePayload as *const () as u64,
        "_swift_initEnumMetadataSingleCase" => swift_init_enum_single_case as *const () as u64,
        "_swift_initEnumMetadataMultiPayload" => generic::swift_initEnumMetadataMultiPayload as *const () as u64,
        "_swift_getMultiPayloadEnumTagSinglePayload" => generic::swift_getMultiPayloadEnumTagSinglePayload as *const () as u64,
        "_swift_storeMultiPayloadEnumTagSinglePayload" => generic::swift_storeMultiPayloadEnumTagSinglePayload as *const () as u64,
        "_swift_getMetadataKind" => swift_get_metadata_kind as *const () as u64,
        "_swift_getEnumTagSinglePayloadGeneric" => generic::swift_getEnumTagSinglePayloadGeneric as *const () as u64,
        "_swift_storeEnumTagSinglePayloadGeneric" => generic::swift_storeEnumTagSinglePayloadGeneric as *const () as u64,
        "_swift_getEnumCaseMultiPayload" => generic::swift_getEnumCaseMultiPayload as *const () as u64,
        "_swift_storeEnumTagMultiPayload" => generic::swift_storeEnumTagMultiPayload as *const () as u64,
        "_swift_getDynamicType" => generic::swift_getDynamicType as *const () as u64,
        "_swift_isClassType" => {
            extern "C" fn w(md: u64) -> u64 { generic::swift_isClassType(md) as u64 }
            w as *const () as u64
        }
        "_swift_getOpaqueTypeMetadata" | "_swift_getOpaqueTypeMetadata2" => {
            generic::swift_getOpaqueTypeMetadata2 as *const () as u64
        }
        "_swift_getOpaqueTypeConformance" => generic::swift_getOpaqueTypeConformance as *const () as u64,
        "_swift_getOpaqueTypeConformance2" => generic::swift_getOpaqueTypeConformance2 as *const () as u64,
        "_swift_lookUpClassMethod" => generic::swift_lookUpClassMethod as *const () as u64,
        // Array value-witness helpers
        "_swift_arrayDestroy" => generic::swift_arrayDestroy as *const () as u64,
        "_swift_arrayInitWithCopy" => generic::swift_arrayInitWithCopy as *const () as u64,
        "_swift_arrayInitWithTakeFrontToBack" => generic::swift_arrayInitWithTakeFrontToBack as *const () as u64,
        "_swift_arrayInitWithTakeBackToFront" => generic::swift_arrayInitWithTakeBackToFront as *const () as u64,
        "_swift_arrayAssignWithCopyFrontToBack" => generic::swift_arrayAssignWithCopyFrontToBack as *const () as u64,
        "_swift_arrayAssignWithCopyBackToFront" => generic::swift_arrayAssignWithCopyBackToFront as *const () as u64,
        "_swift_arrayAssignWithTake" => generic::swift_arrayAssignWithTake as *const () as u64,
        // Exclusivity, once, misc
        "_swift_beginAccess" => generic::swift_beginAccess as *const () as u64,
        "_swift_endAccess" => generic::swift_endAccess as *const () as u64,
        "_swift_once" => generic::swift_once as *const () as u64,
        "_swift_coroFrameAlloc" => generic::swift_coroFrameAlloc as *const () as u64,
        "_swift_deletedMethodError" => generic::swift_deletedMethodError as *const () as u64,
        "_swift_deletedAsyncMethodErrorTu" => generic::deleted_async_method_error_tu(),
        "_swift_runtimeSupportsNoncopyableTypes" => {
            extern "C" fn w() -> u64 { generic::swift_runtimeSupportsNoncopyableTypes() as u64 }
            w as *const () as u64
        }
        "_swift_getFunctionReplacement" => generic::swift_getFunctionReplacement as *const () as u64,
        "_swift_stdlib_random" => generic::swift_stdlib_random as *const () as u64,
        // ObjC interop
        "_swift_getObjCClassMetadata" => interop::swift_getObjCClassMetadata as *const () as u64,
        "_swift_getObjCClassFromMetadata" => interop::swift_getObjCClassFromMetadata as *const () as u64,
        "_swift_getObjCClassFromObject" => interop::swift_getObjCClassFromObject as *const () as u64,
        "_swift_getInitializedObjCClass" => interop::swift_getInitializedObjCClass as *const () as u64,
        "_swift_getObjectType" => interop::swift_getObjectType as *const () as u64,
        "_swift_isaMask" => interop::isa_mask_addr(),
        // Conformances & witness tables
        "_swift_getWitnessTable" => conformance::swift_getWitnessTable as *const () as u64,
        "_swift_conformsToProtocol" => conformance::swift_conformsToProtocol as *const () as u64,
        "_swift_conformsToProtocol2" => conformance::swift_conformsToProtocol2 as *const () as u64,
        "_swift_getAssociatedTypeWitness" => conformance::swift_getAssociatedTypeWitness as *const () as u64,
        "_swift_getAssociatedConformanceWitness" => conformance::swift_getAssociatedConformanceWitness as *const () as u64,
        // Demangler
        "_swift_getTypeByMangledNameInContext" => demangle::swift_getTypeByMangledNameInContext as *const () as u64,
        "_swift_getTypeByMangledNameInContext2" => demangle::swift_getTypeByMangledNameInContext2 as *const () as u64,
        "_swift_getTypeByMangledNameInContextInMetadataState" => {
            demangle::swift_getTypeByMangledNameInContextInMetadataState as *const () as u64
        }
        "_swift_getTypeByMangledNameInContextInMetadataState2" => {
            demangle::swift_getTypeByMangledNameInContextInMetadataState2 as *const () as u64
        }
        // Dynamic casts (zero-extend bool -> u64 so arm64 AAPCS64 callers see clean 32/64-bit w0/x0)
        "_swift_dynamicCast" => {
            extern "C" fn w(dst: u64, src: u64, src_ty: u64, dst_ty: u64, flags: usize) -> u64 {
                cast::swift_dynamicCast(dst, src, src_ty, dst_ty, flags) as u64
            }
            w as *const () as u64
        }
        "_swift_dynamicCastClass" => cast::swift_dynamicCastClass as *const () as u64,
        "_swift_dynamicCastClassUnconditional" => cast::swift_dynamicCastClassUnconditional as *const () as u64,
        "_swift_dynamicCastUnknownClass" => cast::swift_dynamicCastUnknownClass as *const () as u64,
        "_swift_dynamicCastUnknownClassUnconditional" => cast::swift_dynamicCastUnknownClassUnconditional as *const () as u64,
        "_swift_dynamicCastObjCClass" => cast::swift_dynamicCastObjCClass as *const () as u64,
        "_swift_dynamicCastObjCClassUnconditional" => cast::swift_dynamicCastObjCClassUnconditional as *const () as u64,
        "_swift_dynamicCastMetatype" => cast::swift_dynamicCastMetatype as *const () as u64,
        "_swift_dynamicCastMetatypeUnconditional" => cast::swift_dynamicCastMetatypeUnconditional as *const () as u64,
        "_swift_dynamicCastObjCClassMetatype" => cast::swift_dynamicCastObjCClassMetatype as *const () as u64,
        "_swift_dynamicCastObjCClassMetatypeUnconditional" => cast::swift_dynamicCastObjCClassMetatypeUnconditional as *const () as u64,
        "_swift_dynamicCastObjCProtocolConditional" => cast::swift_dynamicCastObjCProtocolConditional as *const () as u64,
        "_swift_dynamicCastObjCProtocolUnconditional" => cast::swift_dynamicCastObjCProtocolUnconditional as *const () as u64,
        "_swift_dynamicCastTypeToObjCProtocolConditional" => cast::swift_dynamicCastTypeToObjCProtocolConditional as *const () as u64,
        "_swift_dynamicCastTypeToObjCProtocolUnconditional" => {
            cast::swift_dynamicCastTypeToObjCProtocolUnconditional as *const () as u64
        }
        // Errors
        "_swift_allocError" => errors::swift_allocError as *const () as u64,
        "_swift_deallocError" => errors::swift_deallocError as *const () as u64,
        "_swift_errorRetain" => errors::swift_errorRetain as *const () as u64,
        "_swift_errorRelease" => errors::swift_errorRelease as *const () as u64,
        "_swift_getErrorValue" => errors::swift_getErrorValue as *const () as u64,
        "_swift_willThrow" => errors::will_throw_addr(),
        "_swift_willThrowTypedImpl" => errors::swift_willThrowTypedImpl as *const () as u64,
        "_swift_unexpectedError" => errors::swift_unexpectedError as *const () as u64,
        "_swift_errorInMain" => errors::swift_errorInMain as *const () as u64,
        "__swift_stdlib_bridgeErrorToNSError" => errors::swift_errorRetain as *const () as u64,
        "__swiftImmortalRefCount" => {
            static IMMORTAL: u64 = 0xFFFF_FFFF_FFFF_FFFE;
            &IMMORTAL as *const u64 as u64
        }
        _ => return None,
    };
    Some(hit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;

    #[test]
    fn swift_once_runs_exactly_once() {
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn init_fn(ctx: u64) {
            CALLS.fetch_add(ctx as usize, Ordering::SeqCst);
        }
        let mut pred: i64 = 0;
        let p = &mut pred as *mut i64 as u64;
        generic::swift_once(p, init_fn as *const () as u64, 7);
        generic::swift_once(p, init_fn as *const () as u64, 7);
        assert_eq!(pred, -1);
        assert_eq!(CALLS.load(Ordering::SeqCst), 7);
    }

    #[test]
    fn generic_metadata_and_demangler_resolve() {
        ensure();
        let arr_int = stdlib::md_array(stdlib::md_int());
        assert_ne!(arr_int, 0);
        assert_eq!(stdlib::md_array(stdlib::md_int()), arr_int);
        assert_eq!(metadata::kind(arr_int), metadata::K_STRUCT);

        // Demangle `[Int]` (`SaySiG`), `String?` (`SSSg`), `(Int, Bool)` (`ySiSbt`), `Any` (`yp`)
        let m_arr = b"SaySiG\0";
        let resolved = demangle::swift_getTypeByMangledNameInContext2(m_arr.as_ptr() as u64, m_arr.len() - 1, 0, 0);
        assert_eq!(resolved, arr_int);

        let m_opt = b"SSSg\0";
        let resolved_opt = demangle::swift_getTypeByMangledNameInContext2(m_opt.as_ptr() as u64, m_opt.len() - 1, 0, 0);
        assert_eq!(resolved_opt, stdlib::md_optional(stdlib::md_string()));

        let m_tup = b"ySiSbt\0";
        let resolved_tup = demangle::swift_getTypeByMangledNameInContext2(m_tup.as_ptr() as u64, m_tup.len() - 1, 0, 0);
        assert_eq!(resolved_tup, metadata::tuple_metadata(&[stdlib::md_int(), stdlib::md_bool()], 0));
    }

    #[test]
    fn conformance_and_dynamic_cast() {
        ensure();
        // String conforms to Hashable and Equatable
        let wt_h = conformance::swift_conformsToProtocol2(stdlib::md_string(), stdlib::proto_hashable());
        assert_ne!(wt_h, 0);
        let wt_e = conformance::swift_conformsToProtocol2(stdlib::md_string(), stdlib::proto_equatable());
        assert_ne!(wt_e, 0);

        // Box an Int into `Any`, then dynamically cast back out to `Int` and fail cast to `String`
        let any_md = metadata::any_metadata();
        let mut src_val: i64 = 12345;
        let mut any_buf = [0u64; 4];
        assert!(cast::swift_dynamicCast(
            any_buf.as_mut_ptr() as u64,
            &mut src_val as *mut i64 as u64,
            stdlib::md_int(),
            any_md,
            0,
        ));
        assert_eq!(any_buf[3], stdlib::md_int());

        let mut out_int: i64 = 0;
        assert!(cast::swift_dynamicCast(
            &mut out_int as *mut i64 as u64,
            any_buf.as_mut_ptr() as u64,
            any_md,
            stdlib::md_int(),
            0,
        ));
        assert_eq!(out_int, 12345);

        let mut out_str = [0u64; 2];
        assert!(!cast::swift_dynamicCast(
            out_str.as_mut_ptr() as u64,
            any_buf.as_mut_ptr() as u64,
            any_md,
            stdlib::md_string(),
            0,
        ));
    }

    #[test]
    fn string_abi_siphash_and_foundation_bridging() {
        crate::frameworks::foundation::ensure();
        ensure();
        // Small inline string (<= 15 bytes) and large heap string (> 15 bytes)
        let (s0, s1) = stdlib::rust_to_string("Hello");
        assert!(stdlib::string_is_small(s1));
        assert_eq!(stdlib::string_to_rust(s0, s1), "Hello");

        let long = "Obuntu native macOS Swift runtime bridging test!";
        let (l0, l1) = stdlib::rust_to_string(long);
        assert!(!stdlib::string_is_small(l1));
        assert_eq!(stdlib::string_to_rust(l0, l1), long);

        // String <-> NSString round-trip
        let mut sbuf = [l0, l1];
        let ns = overlays::bridge_value_to_objc(sbuf.as_mut_ptr() as u64, stdlib::md_string()).unwrap();
        assert_ne!(ns, 0);
        let mut out = [0u64; 2];
        assert!(overlays::bridge_objc_to_value(ns, out.as_mut_ptr() as u64, stdlib::md_string()));
        assert_eq!(stdlib::string_to_rust(out[0], out[1]), long);
        stdlib::string_release(out[0], out[1]);
        stdlib::string_release(l0, l1);
        interop::objc_release(ns);

        // Dictionary<String, Int> <-> NSDictionary round-trip
        let dict_md = stdlib::md_dictionary(stdlib::md_string(), stdlib::md_int());
        let storage = stdlib::alloc_dict_storage(stdlib::md_string(), stdlib::md_int(), 4);
        let (k0, k1) = stdlib::rust_to_string("answer");
        let kbuf = [k0, k1];
        let mut vbuf: i64 = 42;
        let h = stdlib::hash_key_bytes(kbuf.as_ptr() as u64, stdlib::md_string());
        stdlib::dict_storage_insert(storage, stdlib::md_string(), stdlib::md_int(), kbuf.as_ptr() as u64, &mut vbuf as *mut i64 as u64, h, true);
        let mut dbuf = storage;
        let nsdict = overlays::bridge_value_to_objc(&mut dbuf as *mut u64 as u64, dict_md).unwrap();
        assert_ne!(nsdict, 0);
        let cnt = unsafe { crate::frameworks::objc::msg_send(nsdict, "count", &[]) };
        assert_eq!(cnt, 1);
        let mut back = 0u64;
        assert!(overlays::bridge_objc_to_value(nsdict, &mut back as *mut u64 as u64, dict_md));
        assert_eq!(abi::rd64(back + 16), 1);
        heap::swift_release(back);
        heap::swift_release(storage);
        interop::objc_release(nsdict);

        // SipHash-1-3 deterministic
        let h1 = stdlib::siphash13(1234, b"obuntu-swift");
        let h2 = stdlib::siphash13(1234, b"obuntu-swift");
        let h3 = stdlib::siphash13(1234, b"obuntu-swifT");
        assert_eq!(h1, h2);
        assert_ne!(h1, h3);
    }

    #[test]
    fn error_box_round_trip() {
        crate::frameworks::foundation::ensure();
        ensure();
        let mut code: i64 = 99;
        let pair = errors::swift_allocError(stdlib::md_int(), stdlib::int_eq_wt(), &mut code as *mut i64 as u64, 0);
        assert_ne!(pair.error, 0);
        assert!(errors::is_native_error_box(pair.error));
        let mut out = [0u64; 3];
        let mut scratch = 0u64;
        errors::swift_getErrorValue(pair.error, &mut scratch as *mut u64 as u64, out.as_mut_ptr() as u64);
        assert_eq!(out[1], stdlib::md_int());
        assert_eq!(abi::rd64(out[0]) as i64, 99);
        errors::swift_errorRelease(pair.error);
    }

    #[test]
    fn concurrency_task_actor_and_cancellation() {
        ensure();
        // Task creation + cancellation handler
        let created = concurrency::swift_task_create(0, 0, 0, 0, 0);
        assert_ne!(created.task, 0);
        assert!(!concurrency::swift_task_isCancelled(created.task));
        concurrency::swift_task_cancel(created.task);
        assert!(concurrency::swift_task_isCancelled(created.task));
        heap::swift_release(created.task);

        // DefaultActor init / destroy
        let md = metadata::test_class_metadata();
        let actor = heap::swift_allocObject(md, 64, 7);
        concurrency::swift_defaultActor_initialize(actor);
        concurrency::swift_defaultActor_destroy(actor);
        heap::swift_release(actor);
    }

    #[test]
    fn combine_observation_and_swiftui_hosting() {
        crate::frameworks::foundation::ensure();
        crate::frameworks::appkit::ensure();
        ensure();

        // Combine CurrentValueSubject: the current value first, then sends, nothing after cancel
        {
            use combine::core::{Completion, Demand, Subscriber, Subscription, Val, UNLIMITED};
            struct Collect(Arc<std::sync::Mutex<Vec<i64>>>, std::sync::Mutex<Option<Arc<dyn Subscription>>>);
            impl Subscriber for Collect {
                fn receive_subscription(&self, s: Arc<dyn Subscription>) {
                    s.request(UNLIMITED);
                    *self.1.lock().unwrap() = Some(s);
                }
                fn receive(&self, v: Val) -> Demand {
                    self.0.lock().unwrap().push(abi::rd64(v.p) as i64);
                    0
                }
                fn receive_completion(&self, _c: Completion) {}
            }
            let int = stdlib::md_int();
            let mk = |n: i64| Val::copy(int, &n as *const i64 as u64);
            let core = combine::classes::Core::new(true, Some(mk(10)));
            let seen = Arc::new(std::sync::Mutex::new(Vec::<i64>::new()));
            let sub = Arc::new(Collect(seen.clone(), std::sync::Mutex::new(None)));
            core.subscribe(sub.clone());
            core.send(mk(20));
            let s = sub.1.lock().unwrap().take().unwrap();
            s.cancel();
            core.send(mk(30));
            assert_eq!(*seen.lock().unwrap(), vec![10, 20]);
        }

        // Observation tracking
        let reg = observation::observation_registrar_new();
        let changed = Arc::new(AtomicBool::new(false));
        let c2 = changed.clone();
        let val = observation::with_observation_tracking(
            || {
                observation::observation_access(reg, 0x100);
                42
            },
            move || c2.store(true, Ordering::SeqCst),
        );
        assert_eq!(val, 42);
        assert!(!changed.load(Ordering::SeqCst));
        observation::observation_will_set(reg, 0x100);
        assert!(changed.load(Ordering::SeqCst));

        // SwiftUI hosting view on AppKit + CGPath rounded rect
        let cg_path = swiftui::make_rounded_rect_cgpath(0.0, 0.0, 100.0, 40.0, 8.0, 8.0);
        assert_ne!(cg_path, 0);
        let tree = swiftui::UiNode::VStack {
            spacing: 8.0,
            alignment: 1,
            children: vec![
                swiftui::UiNode::Text { content: "Hello Obuntu".into(), font_size: 14.0, color_rgba: None },
                swiftui::UiNode::Button { title: "OK".into(), image_name: None, action_id: 1 },
            ],
        };
        let hv = swiftui::create_hosting_view(tree, 200.0, 100.0);
        assert_ne!(hv, 0);
        let subs = unsafe { crate::frameworks::objc::msg_send(hv, "subviews", &[]) };
        assert_ne!(subs, 0);
        let cnt = unsafe { crate::frameworks::objc::msg_send(subs, "count", &[]) };
        assert_eq!(cnt, 2);
    }

    #[test]
    fn sections_registration_and_conformance_lookup() {
        ensure();
        let (td, md) = stdlib::make_value_type("TestMod", "Widget", false, metadata::builtins().i64);
        let proto = stdlib::make_protocol("TestMod", "Renderable", 1, false, 0);
        let wt = stdlib::make_witness_table(proto, td, &[0x1234_5678]);
        let cd = abi::rd64(wt);

        // Build synthetic __swift5_types / __swift5_protos / __swift5_proto rel32 sections in arena
        let sec_types = arena::alloc(4, 4);
        arena::set_rel(sec_types, td);
        let sec_protos = arena::alloc(4, 4);
        arena::set_rel(sec_protos, proto);
        let sec_proto = arena::alloc(4, 4);
        arena::set_rel(sec_proto, cd);

        let sects = vec![
            Section { seg: "__TEXT".into(), sect: "__swift5_types".into(), addr: sec_types, size: 4 },
            Section { seg: "__TEXT".into(), sect: "__swift5_protos".into(), addr: sec_protos, size: 4 },
            Section { seg: "__TEXT".into(), sect: "__swift5_proto".into(), addr: sec_proto, size: 4 },
        ];
        map_image("obuntu-swift-test-img", &sects);

        let found_wt = conformance::swift_conformsToProtocol2(md, proto);
        assert_eq!(found_wt, wt);
        assert_eq!(abi::rd64(found_wt + 8), 0x1234_5678);
    }

    #[test]
    fn struct_class_and_multipayload_enum_init() {
        ensure();
        // Struct layout: (Int8, Int64, Int8) -> offsets [0, 8, 16], size 17, stride 24
        let vwt = arena::alloc(metadata::VWT_SIZE, 16);
        let full = arena::alloc(32, 16);
        abi::wr64(full + 8, vwt);
        let smd = full + 16;
        abi::wr64(smd, metadata::K_STRUCT);
        let b = metadata::builtins();
        let ftypes = [b.i8 + 64, b.i64 + 64, b.i8 + 64];
        let mut foffs = [0u32; 3];
        generic::swift_initStructMetadata(smd, 0, 3, ftypes.as_ptr() as u64, foffs.as_mut_ptr() as u64);
        assert_eq!(foffs, [0, 8, 16]);
        assert_eq!(metadata::size_of(smd), 17);
        assert_eq!(metadata::stride_of(smd), 24);

        // Multi-payload enum: 2 payload cases (Int64, Int32) + 3 empty cases -> size = 8 + 1 = 9
        let ed = arena::alloc(32, 8);
        abi::wr32(ed, desc::CK_ENUM | 0x40);
        abi::wr32(ed + 20, 2); // 2 payload cases
        abi::wr32(ed + 24, 3); // 3 empty cases
        let evwt = arena::alloc(metadata::ENUM_VWT_SIZE, 16);
        let efull = arena::alloc(32, 16);
        abi::wr64(efull + 8, evwt);
        let emd = efull + 16;
        abi::wr64(emd, metadata::K_ENUM);
        abi::wr64(emd + 8, ed);
        let ptypes = [b.i64 + 64, b.i32 + 64];
        generic::swift_initEnumMetadataMultiPayload(emd, 0, 2, ptypes.as_ptr() as u64);
        assert_eq!(metadata::size_of(emd), 9);

        let mut ebuf = [0u8; 16];
        let ep = ebuf.as_mut_ptr() as u64;
        for tag in 0..5u32 {
            generic::swift_storeEnumTagMultiPayload(ep, emd, tag);
            assert_eq!(generic::swift_getEnumCaseMultiPayload(ep, emd), tag);
        }
        // The compiler-emitted table is immutable (flags lack IsVWTMutable): the runtime installs a
        // copy carrying the real single-payload tag witnesses (the compiler's ones only forward to
        // the metadata's own table, which would recurse forever).
        let installed = metadata::vwt_of(emd);
        assert_ne!(installed, evwt);
        assert_eq!(abi::rd64(installed + metadata::VW_STORE_TAG_SP), generic::swift_storeMultiPayloadEnumTagSinglePayload as *const () as u64);
        // 2 payload + 1 tag value for the empty cases = 3 tags in 1 byte -> 253 extra inhabitants
        assert_eq!(metadata::vwt_xi(installed), 253);
        // `Optional<E>`-style use: case 0 = payload present, 1..=3 use extra inhabitants
        for which in 0..4u32 {
            generic::swift_storeEnumTagMultiPayload(ep, emd, 1);
            metadata::vwt_store_tag_sp(emd, ep, which, 3);
            assert_eq!(metadata::vwt_get_tag_sp(emd, ep, 3), which);
            assert_eq!(metadata::size_of(emd), 9, "no extra tag byte needed");
        }
    }

    #[test]
    fn concurrency_continuation_and_task_group() {
        ensure();
        let main_exec = concurrency::swift_task_getMainExecutor();
        assert_ne!(main_exec.identity, 0);
        assert!(concurrency::swift_task_isCurrentExecutor(main_exec.identity, 0));

        let mut group_mem = [0u64; 8];
        let gp = group_mem.as_mut_ptr() as u64;
        concurrency::swift_taskGroup_initialize(0, gp);
        assert!(concurrency::swift_taskGroup_isEmpty(gp));
        assert!(!concurrency::swift_taskGroup_isCancelled(gp));
        concurrency::swift_taskGroup_cancelAll(gp);
        assert!(concurrency::swift_taskGroup_isCancelled(gp));
        concurrency::swift_taskGroup_destroy(gp);

        let mut cont_mem = [0u64; 8];
        let cp = cont_mem.as_mut_ptr() as u64;
        let handle = concurrency::swift_continuation_init(cp, 0);
        assert_ne!(handle, 0);
        assert_eq!(abi::rd64(handle + 0x40), cp);
        concurrency::swift_continuation_resume(handle);
    }
}
