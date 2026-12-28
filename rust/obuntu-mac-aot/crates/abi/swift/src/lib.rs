#![allow(non_snake_case)]
//! Thin Swift 5/6 ABI runtime (`libswiftCore` + `libswift_Concurrency` +
//! `libswiftFoundation` + `Combine` + `SwiftUI` overlays).

pub mod any_hashable;
pub mod appintents;
pub mod arena;
pub mod appkit_overlay;
pub mod bridge_values;
pub mod cast;
pub mod cf_overlay;
pub mod codable;
pub mod collection_ext;
pub mod collections;
pub mod combine;
pub mod concurrency;
pub mod objects;
pub mod conformance;
pub mod container_eq;
pub mod data_overlay;
pub mod developer_tools;
pub mod demangle;
pub mod dispatch_overlay;
pub mod dispatch_thunks;
pub mod foundation_errors;
pub mod error_info;
pub mod localized;
pub mod text_overlay;
pub mod foundation_overlay;
pub mod from_objc;
pub mod generic_class;
pub mod gtype;
pub mod array_ext;
pub mod hash_iter;
pub mod number_bridge;
pub mod hash_table;
pub mod hasher;
pub mod heap;
pub mod keypath;
pub mod metadata;
pub mod unfinished;
pub mod network;
pub mod network_v2;
pub mod notification_messages;
pub mod sort_comparator;
pub mod object_eq;
pub mod observation;
pub mod os_overlay;
pub mod protocols;
pub mod any_collections;
pub mod cryptokit;
pub mod unsafe_ptr;
pub mod fast_enum;
pub mod mirror;
pub mod ranges;
pub mod rt;
pub mod rtbox;
pub mod scalar_eq;
pub mod stdlib;
pub mod stdlib_collections;
pub mod string_overlay;
pub mod swiftcc;
pub mod swiftdata;
pub mod storekit;
pub mod tipkit;
pub mod tuple_meta;
pub mod type_names;
pub mod value_witness;
pub mod widgetkit;
pub mod protocol_table;
pub mod std_protocols;
pub mod calendar_overlay;
mod sets_overlay;
pub mod set_algebra;
mod url_overlay;
mod uttype_overlay;
mod scanner_overlay;
pub mod format_style;
pub mod number_format_style;
pub mod var_args;
pub mod printing;
pub mod url_request;
pub mod sequence_algorithms;
#[cfg(target_arch = "x86_64")]
pub mod url_components_overlay;

use std::collections::HashMap;

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    heap::install_objc_weak_hook();
    let entries: &[(&'static str, usize)] = &[
        // Heap allocation & refcounting
        ("_swift_allocObject", heap::swift_allocObject as *const () as usize),
        ("_swift_deallocObject", heap::swift_deallocObject as *const () as usize),
        ("_swift_deallocUninitializedObject", heap::swift_deallocPartialClassInstance as *const () as usize),
        ("_swift_deallocClassInstance", heap::swift_deallocObject as *const () as usize),
        ("_swift_deallocPartialClassInstance", heap::swift_deallocPartialClassInstance as *const () as usize),
        ("_swift_retain", heap::swift_retain as *const () as usize),
        ("_swift_isClassType", metadata::swift_isClassType as *const () as usize),
        ("_swift_retain_n", heap::swift_retain_n as *const () as usize),
        ("_swift_tryRetain", heap::swift_tryRetain as *const () as usize),
        ("_swift_release", heap::swift_release as *const () as usize),
        ("_swift_release_n", heap::swift_release_n as *const () as usize),
        ("_swift_retainCount", heap::swift_retainCount as *const () as usize),
        ("_swift_unownedRetainCount", heap::swift_unownedRetainCount as *const () as usize),
        ("_swift_weakRetainCount", heap::swift_weakRetainCount as *const () as usize),
        ("_swift_isUniquelyReferenced_native", heap::swift_isUniquelyReferenced_native as *const () as usize),
        ("_swift_isUniquelyReferenced_nonNull_native", heap::swift_isUniquelyReferenced_nonNull_native as *const () as usize),
        ("_swift_isUniquelyReferenced_nonNull", heap::swift_isUniquelyReferenced_nonNull as *const () as usize),
        ("_swift_isUniquelyReferencedNonObjC", heap::swift_isUniquelyReferencedNonObjC as *const () as usize),
        ("_swift_isUniquelyReferenced_nonNull_bridgeObject", heap::swift_isUniquelyReferenced_nonNull_bridgeObject as *const () as usize),
        ("_swift_isUniquelyReferencedNonObjC_nonNull_bridgeObject", heap::swift_isUniquelyReferenced_nonNull_bridgeObject as *const () as usize),
        ("_swift_isEscapingClosureAtFileLocation", heap::swift_isEscapingClosureAtFileLocation as *const () as usize),
        ("_swift_bridgeObjectRetain", heap::swift_bridgeObjectRetain as *const () as usize),
        ("_swift_bridgeObjectRetain_n", heap::swift_bridgeObjectRetain_n as *const () as usize),
        ("_swift_bridgeObjectRelease", heap::swift_bridgeObjectRelease as *const () as usize),
        ("_swift_bridgeObjectRelease_n", heap::swift_bridgeObjectRelease_n as *const () as usize),
        ("_swift_weakInit", heap::swift_weakInit as *const () as usize),
        ("_swift_weakAssign", heap::swift_weakAssign as *const () as usize),
        ("_swift_weakLoadStrong", heap::swift_weakLoadStrong as *const () as usize),
        ("_swift_weakTakeStrong", heap::swift_weakTakeStrong as *const () as usize),
        ("_swift_weakDestroy", heap::swift_weakDestroy as *const () as usize),
        ("_swift_weakCopyInit", heap::swift_weakCopyInit as *const () as usize),
        ("_swift_weakCopyAssign", heap::swift_weakCopyAssign as *const () as usize),
        ("_swift_weakTakeInit", heap::swift_weakTakeInit as *const () as usize),
        ("_swift_weakTakeAssign", heap::swift_weakTakeAssign as *const () as usize),
        ("_swift_unownedRetain", heap::swift_unownedRetain as *const () as usize),
        ("_swift_unownedRelease", heap::swift_unownedRelease as *const () as usize),
        ("_swift_unownedRetainStrong", heap::swift_unownedRetainStrong as *const () as usize),
        ("_swift_unownedRetainStrongAndRelease", heap::swift_unownedRetainStrongAndRelease as *const () as usize),
        ("_swift_unownedCheck", heap::swift_unownedCheck as *const () as usize),
        ("_swift_unknownObjectRetain", heap::swift_unknownObjectRetain as *const () as usize),
        ("_swift_unknownObjectRetain_n", heap::swift_unknownObjectRetain_n as *const () as usize),
        ("_swift_unknownObjectRelease", heap::swift_unknownObjectRelease as *const () as usize),
        ("_swift_unknownObjectRelease_n", heap::swift_unknownObjectRelease_n as *const () as usize),
        ("_swift_unknownObjectWeakInit", heap::swift_weakInit as *const () as usize),
        ("_swift_unknownObjectWeakAssign", heap::swift_weakAssign as *const () as usize),
        ("_swift_unknownObjectWeakLoadStrong", heap::swift_weakLoadStrong as *const () as usize),
        ("_swift_unknownObjectWeakTakeStrong", heap::swift_weakTakeStrong as *const () as usize),
        ("_swift_unknownObjectWeakDestroy", heap::swift_weakDestroy as *const () as usize),
        ("_swift_unknownObjectWeakCopyInit", heap::swift_weakCopyInit as *const () as usize),
        ("_swift_unknownObjectWeakCopyAssign", heap::swift_weakCopyAssign as *const () as usize),
        ("_swift_unknownObjectWeakTakeInit", heap::swift_weakTakeInit as *const () as usize),
        ("_swift_unknownObjectWeakTakeAssign", heap::swift_weakTakeAssign as *const () as usize),
        ("_swift_unknownObjectUnownedInit", heap::swift_unknownObjectUnownedInit as *const () as usize),
        ("_swift_unknownObjectUnownedAssign", heap::swift_unknownObjectUnownedAssign as *const () as usize),
        ("_swift_unknownObjectUnownedDestroy", heap::swift_unknownObjectUnownedDestroy as *const () as usize),
        ("_swift_unknownObjectUnownedLoadStrong", heap::swift_unknownObjectUnownedLoadStrong as *const () as usize),
        ("_swift_unknownObjectUnownedTakeStrong", heap::swift_unknownObjectUnownedTakeStrong as *const () as usize),
        ("_swift_unknownObjectUnownedCopyInit", heap::swift_unknownObjectUnownedCopyInit as *const () as usize),
        ("_swift_unknownObjectUnownedCopyAssign", heap::swift_unknownObjectUnownedCopyAssign as *const () as usize),
        ("_swift_unknownObjectUnownedTakeInit", heap::swift_unknownObjectUnownedTakeInit as *const () as usize),
        ("_swift_unknownObjectUnownedTakeAssign", heap::swift_unknownObjectUnownedTakeAssign as *const () as usize),
        ("_swift_makeBoxUnique", stdlib::swift_makeBoxUnique as *const () as usize),
        ("_swift_getMetadataKind", stdlib::swift_getMetadataKind as *const () as usize),
        ("_swift_runtimeSupportsNoncopyableTypes", stdlib::swift_runtimeSupportsNoncopyableTypes as *const () as usize),
        ("_swift_willThrowTypedImpl", stdlib::swift_willThrowTypedImpl as *const () as usize),
        ("_swift_beginAccess", heap::swift_beginAccess as *const () as usize),
        ("_swift_endAccess", heap::swift_endAccess as *const () as usize),
        // Metadata, VWT, witness tables, generics, enums, opaque types, ObjC interop
        ("_swift_once", metadata::swift_once as *const () as usize),
        ("_swift_conformsToProtocol", metadata::swift_conformsToProtocol as *const () as usize),
        ("_swift_conformsToProtocol2", metadata::swift_conformsToProtocol as *const () as usize),
        ("_swift_getTypeContextDescriptor", metadata::swift_getTypeContextDescriptor as *const () as usize),
        ("_swift_getGenericMetadata", metadata::swift_getGenericMetadata as *const () as usize),
        ("_swift_allocateGenericClassMetadata", metadata::swift_allocateGenericClassMetadata as *const () as usize),
        ("_swift_allocateGenericValueMetadata", metadata::swift_allocateGenericValueMetadata as *const () as usize),
        ("_swift_getWitnessTable", metadata::swift_getWitnessTable as *const () as usize),
        ("_swift_getWitnessTable2", metadata::swift_getWitnessTable as *const () as usize),
        ("_swift_getAssociatedTypeWitness", metadata::swift_getAssociatedTypeWitness as *const () as usize),
        ("_swift_getAssociatedConformanceWitness", metadata::swift_getAssociatedConformanceWitness as *const () as usize),
        ("_swift_getOpaqueTypeMetadata", metadata::swift_getOpaqueTypeMetadata as *const () as usize),
        ("_swift_getOpaqueTypeMetadata2", metadata::swift_getOpaqueTypeMetadata2 as *const () as usize),
        ("_swift_getOpaqueTypeConformance", metadata::swift_getOpaqueTypeConformance as *const () as usize),
        ("_swift_getOpaqueTypeConformance2", metadata::swift_getOpaqueTypeConformance2 as *const () as usize),
        ("_swift_getForeignTypeMetadata", metadata::swift_getForeignTypeMetadata as *const () as usize),
        ("_swift_getTupleTypeMetadata", metadata::swift_getTupleTypeMetadata as *const () as usize),
        ("_swift_getTupleTypeMetadata2", metadata::swift_getTupleTypeMetadata2 as *const () as usize),
        ("_swift_getTupleTypeMetadata3", metadata::swift_getTupleTypeMetadata3 as *const () as usize),
        ("_swift_getTupleTypeLayout", metadata::swift_getTupleTypeLayout as *const () as usize),
        ("_swift_getTupleTypeLayout2", metadata::swift_getTupleTypeLayout2 as *const () as usize),
        ("_swift_getTupleTypeLayout3", metadata::swift_getTupleTypeLayout3 as *const () as usize),
        ("_swift_getFunctionTypeMetadata", metadata::swift_getFunctionTypeMetadata as *const () as usize),
        ("_swift_getFunctionTypeMetadata0", metadata::swift_getFunctionTypeMetadata0 as *const () as usize),
        ("_swift_getFunctionTypeMetadata1", metadata::swift_getFunctionTypeMetadata1 as *const () as usize),
        ("_swift_getFunctionTypeMetadata2", metadata::swift_getFunctionTypeMetadata2 as *const () as usize),
        ("_swift_getFunctionTypeMetadata3", metadata::swift_getFunctionTypeMetadata3 as *const () as usize),
        ("_swift_getMetatypeMetadata", metadata::swift_getMetatypeMetadata as *const () as usize),
        ("_swift_getExistentialMetatypeMetadata", metadata::swift_getExistentialMetatypeMetadata as *const () as usize),
        ("_swift_getExistentialTypeMetadata", metadata::swift_getExistentialTypeMetadata as *const () as usize),
        ("_swift_getTypeByMangledNameInContext", metadata::swift_getTypeByMangledNameInContext as *const () as usize),
        ("_swift_getTypeByMangledNameInContext2", metadata::swift_getTypeByMangledNameInContext as *const () as usize),
        ("_swift_getTypeByMangledNameInContextInMetadataState", metadata::swift_getTypeByMangledNameInContextInMetadataState as *const () as usize),
        ("_swift_getTypeByMangledNameInContextInMetadataState2", metadata::swift_getTypeByMangledNameInContextInMetadataState as *const () as usize),
        ("_swift_getObjCClassMetadata", metadata::swift_getObjCClassMetadata as *const () as usize),
        ("_swift_getObjCClassFromMetadata", metadata::swift_getObjCClassFromMetadata as *const () as usize),
        ("_swift_getObjCClassFromObject", metadata::swift_getObjCClassFromObject as *const () as usize),
        ("_swift_getInitializedObjCClass", metadata::swift_getInitializedObjCClass as *const () as usize),
        ("_swift_instantiateObjCClass", metadata::swift_getInitializedObjCClass as *const () as usize),
        ("_swift_initClassMetadata2", metadata::swift_initClassMetadata2 as *const () as usize),
        ("_swift_initEnumMetadataSingleCase", metadata::swift_initEnumMetadataSingleCase as *const () as usize),
        ("_swift_initEnumMetadataSinglePayload", metadata::swift_initEnumMetadataSinglePayload as *const () as usize),
        ("_swift_initEnumMetadataMultiPayload", metadata::swift_initEnumMetadataMultiPayload as *const () as usize),
        ("_swift_storeEnumTagSinglePayloadGeneric", metadata::swift_storeEnumTagSinglePayloadGeneric as *const () as usize),
        ("_swift_getEnumTagSinglePayloadGeneric", metadata::swift_getEnumTagSinglePayloadGeneric as *const () as usize),
        ("_swift_getEnumCaseMultiPayload", metadata::swift_getEnumCaseMultiPayload as *const () as usize),
        ("_swift_storeEnumTagMultiPayload", metadata::swift_storeEnumTagMultiPayload as *const () as usize),
        ("_swift_getMultiPayloadEnumTagSinglePayload", metadata::swift_getMultiPayloadEnumTagSinglePayload as *const () as usize),
        ("_swift_storeMultiPayloadEnumTagSinglePayload", metadata::swift_storeMultiPayloadEnumTagSinglePayload as *const () as usize),
        ("_swift_checkMetadataState", metadata::swift_checkMetadataState as *const () as usize),
        ("_swift_getSingletonMetadata", metadata::swift_getSingletonMetadata as *const () as usize),
        ("_swift_getCanonicalSpecializedMetadata", metadata::swift_getGenericMetadata as *const () as usize),
        ("_swift_registerProtocols", metadata::swift_registerProtocols as *const () as usize),
        ("_swift_registerProtocolConformances", metadata::swift_registerProtocolConformances as *const () as usize),
        ("_swift_registerTypeMetadataRecords", metadata::swift_registerTypeMetadataRecords as *const () as usize),
        // Dynamic casts & KeyPath runtime
        ("_swift_dynamicCast", cast::swift_dynamicCast as *const () as usize),
        ("_swift_dynamicCastClass", cast::swift_dynamicCastClass as *const () as usize),
        ("_swift_dynamicCastClassUnconditional", cast::swift_dynamicCastClassUnconditional as *const () as usize),
        ("_swift_dynamicCastObjCClass", cast::swift_dynamicCastObjCClass as *const () as usize),
        ("_swift_dynamicCastObjCClassUnconditional", cast::swift_dynamicCastObjCClassUnconditional as *const () as usize),
        ("_swift_dynamicCastObjCProtocolConditional", cast::swift_dynamicCastObjCProtocolConditional as *const () as usize),
        ("_swift_dynamicCastTypeToObjCProtocolConditional", cast::swift_dynamicCastTypeToObjCProtocolConditional as *const () as usize),
        ("_swift_dynamicCastTypeToObjCProtocolUnconditional", cast::swift_dynamicCastTypeToObjCProtocolUnconditional as *const () as usize),
        ("_swift_isUniquelyReferenced", heap::swift_isUniquelyReferenced_nonNull as *const () as usize),
        ("_swift_isUniquelyReferencedNonObjC_nonNull", heap::swift_isUniquelyReferenced_nonNull as *const () as usize),
        ("_swift_dynamicCastObjCProtocolUnconditional", cast::swift_dynamicCastObjCProtocolUnconditional as *const () as usize),
        ("_swift_dynamicCastForeignClass", cast::swift_dynamicCastForeignClass as *const () as usize),
        ("_swift_dynamicCastMetatype", cast::swift_dynamicCastMetatype as *const () as usize),
        ("_swift_dynamicCastMetatypeUnconditional", cast::swift_dynamicCastMetatypeUnconditional as *const () as usize),
        ("_swift_dynamicCastUnknownClass", cast::swift_dynamicCastUnknownClass as *const () as usize),
        ("_swift_dynamicCastUnknownClassUnconditional", cast::swift_dynamicCastUnknownClassUnconditional as *const () as usize),
        ("_swift_getDynamicType", cast::swift_getDynamicType as *const () as usize),
        ("_swift_copyKeyPathTrivialIndices", cast::swift_copyKeyPathTrivialIndices as *const () as usize),
        // Stdlib runtime & String/Array/Dictionary bridges
        ("_swift_slowAlloc", stdlib::swift_slowAlloc as *const () as usize),
        ("_swift_slowDealloc", stdlib::swift_slowDealloc as *const () as usize),
        ("_swift_allocBox", stdlib::swift_allocBox as *const () as usize),
        ("_swift_projectBox", stdlib::swift_projectBox as *const () as usize),
        ("_swift_deallocBox", stdlib::swift_deallocBox as *const () as usize),
        ("_swift_allocError", stdlib::swift_allocError as *const () as usize),
        ("_swift_deallocError", stdlib::swift_deallocError as *const () as usize),
        ("_swift_errorRetain", stdlib::swift_errorRetain as *const () as usize),
        ("_swift_errorRelease", stdlib::swift_errorRelease as *const () as usize),
        ("_swift_getErrorValue", stdlib::swift_getErrorValue as *const () as usize),
        ("_swift_willThrow", stdlib::swift_willThrow as *const () as usize),
        ("_swift_unexpectedError", stdlib::swift_unexpectedError as *const () as usize),
        ("_swift_errorInMain", stdlib::swift_errorInMain as *const () as usize),
        ("_swift_reportError", stdlib::swift_reportError as *const () as usize),
        ("_swift_stdlib_random", stdlib::swift_stdlib_random as *const () as usize),
        ("_swift_stdlib_getDescription", stdlib::swift_stdlib_getDescription as *const () as usize),
        ("_swift_stdlib_isStackAllocationSafe", stdlib::swift_stdlib_isStackAllocationSafe as *const () as usize),
        ("_swift_arrayInitWithCopy", stdlib::swift_arrayInitWithCopy as *const () as usize),
        ("_swift_arrayInitWithTakeNoAlias", stdlib::swift_arrayInitWithTake as *const () as usize),
        ("_swift_arrayInitWithTakeFrontToBack", stdlib::swift_arrayInitWithTake as *const () as usize),
        ("_swift_arrayInitWithTakeBackToFront", stdlib::swift_arrayInitWithTake as *const () as usize),
        ("_swift_arrayDestroy", stdlib::swift_arrayDestroy as *const () as usize),
        ("_swift_arrayAssignWithCopyNoAlias", stdlib::swift_arrayAssignWithCopy as *const () as usize),
        ("_swift_arrayAssignWithCopyFrontToBack", stdlib::swift_arrayAssignWithCopy as *const () as usize),
        ("_swift_arrayAssignWithCopyBackToFront", stdlib::swift_arrayAssignWithCopyBackToFront as *const () as usize),
        ("_swift_arrayAssignWithTake", stdlib::swift_arrayAssignWithTake as *const () as usize),
        ("_$sSS21_builtinStringLiteral17utf8CodeUnitCount7isASCIISSBp_BwBi1_tcfC", stdlib::swift_string_init_utf8 as *const () as usize),
        ("_$sSS5countSivg", stdlib::swift_string_count as *const () as usize),
        ("_$sSS6appendyySSF", stdlib::swiftcc_string_append_addr()),
        ("_$sSS2eeoiySbSS_SStFZ", hasher::swift_string_equal as *const () as usize),
        ("_$ss27_allocateUninitializedArrayySayxG_BptBwlF", stdlib::swift_allocate_uninitialized_array as *const () as usize),
        ("_$sSa12_endMutationyyF", stdlib::swift_array_end_mutation as *const () as usize),
        // Swift Concurrency
        ("_swift_isaMask", (&concurrency::SWIFT_ISA_MASK as *const usize) as usize),
        ("_swift_getObjectType", concurrency::swift_getObjectType as *const () as usize),
        ("_swift_initStaticObject", concurrency::swift_initStaticObject as *const () as usize),
        ("_swift_initStackObject", concurrency::swift_initStaticObject as *const () as usize),
        ("_swift_setDeallocating", heap::swift_setDeallocating as *const () as usize),
        ("_swift_coroFrameAlloc", concurrency::task_alloc as *const () as usize),
        ("_swift_initStructMetadata", concurrency::swift_initStructMetadata as *const () as usize),
        ("_swift_updateClassMetadata2", concurrency::swift_updateClassMetadata2 as *const () as usize),
        ("_swift_lookUpClassMethod", generic_class::swift_lookUpClassMethod as *const () as usize),
        ("_swift_deletedMethodError", concurrency::swift_deletedMethodError as *const () as usize),
    ];
    for &(k, v) in entries {
        syms.insert(k, v);
    }

    stdlib::register_stdlib_symbols(syms);
    std_protocols::register_symbols(syms);
    var_args::register_symbols(syms);
    calendar_overlay::register_symbols(syms);
    sets_overlay::register_symbols(syms);
    url_overlay::register_symbols(syms);
    uttype_overlay::register_symbols(syms);
    scanner_overlay::register_symbols(syms);
    format_style::register_symbols(syms);
    number_format_style::register_symbols(syms);
    printing::register_symbols(syms);
    sequence_algorithms::register_symbols(syms);
    collection_ext::register_symbols(syms);
    concurrency::register_symbols(syms);
    widgetkit::register_symbols(syms);
    protocols::register_protocol_thunk_symbols(syms);
    error_info::register();
    error_info::symbols(syms);
    localized::symbols(syms);
    text_overlay::symbols(syms);
    stdlib_collections::register_symbols(syms);
    any_collections::register_symbols(syms);
    cryptokit::register_symbols(syms);
    unsafe_ptr::register_symbols(syms);
    fast_enum::register_symbols(syms);
    mirror::register_symbols(syms);
    keypath::register_symbols(syms);
    collections::register_collection_storage_symbols(syms);
    foundation_errors::register_symbols(syms);
    foundation_overlay::register_foundation_overlay_symbols(syms);
    #[cfg(target_arch = "x86_64")]
    url_components_overlay::register_url_components_symbols(syms);
    string_overlay::register_string_overlay_symbols(syms);
    cf_overlay::register_cf_overlay_symbols(syms);
    os_overlay::register_os_overlay_symbols(syms);
    dispatch_overlay::register_dispatch_overlay_symbols(syms);
    network::register_network_overlay_symbols(syms);
    network_v2::register_symbols(syms);
    notification_messages::register_symbols(syms);
    sort_comparator::register_symbols(syms);
    combine::register_combine_symbols(syms);
    developer_tools::register_developer_tools_symbols(syms);
    tipkit::register_tipkit_symbols(syms);
    appintents::register_appintents_symbols(syms);
    appkit_overlay::register_appkit_overlay_symbols(syms);
    // Equality and hashing, of the types registered above.
    hasher::register_symbols(syms);
    ranges::register_symbols(syms);
    codable::user_info::register_symbols(syms);
    scalar_eq::register_symbols(syms);
    object_eq::register_symbols(syms);
    container_eq::register_symbols(syms);
    any_hashable::register_symbols(syms);
    hash_table::register_symbols(syms);
    hash_iter::register_symbols(syms);
    array_ext::register_symbols(syms);
    number_bridge::register_symbols(syms);
    from_objc::register_symbols(syms);
    url_request::register_symbols(syms);
    codable::register_symbols(syms);
    // After the types it makes option sets of.
    set_algebra::register_symbols(syms);
    sets_overlay::register_algebra(syms);
    observation::register_symbols(syms);
    swiftdata::register_symbols(syms);
    storekit::register_symbols(syms);
}

#[cfg(test)]
mod equality_tests;
#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_foundation::collections::{nsarray_to_vec, nsdict_to_pairs};
    use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
    use obuntu_abi_objc::runtime::{
        objc_allocateClassPair, objc_getClass, objc_msgSend, objc_registerClassPair, ObjcClass,
    };
    use obuntu_abi_objc::selector::intern_sel;
    use std::ffi::{c_void, CString};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn swift_heap_weak_unowned_and_unknown_refcounting_work() {
        let fake_meta = 0x1234usize as *const c_void;
        let obj = heap::swift_allocObject(fake_meta, 48, 7);
        assert!(!obj.is_null());
        assert!(heap::swift_isUniquelyReferenced_nonNull_native(obj));
        assert_eq!(heap::swift_retainCount(obj), 1);
        assert_eq!(heap::swift_unownedRetainCount(obj), 0);
        assert_eq!(heap::swift_weakRetainCount(obj), 0);
        assert!(!heap::swift_isEscapingClosureAtFileLocation(
            obj,
            b"test.swift".as_ptr(),
            10,
            1,
            1,
            0
        ));

        heap::swift_unownedRetain(obj);
        assert_eq!(heap::swift_unownedRetainCount(obj), 1);
        let mut weak_slot: *mut c_void = std::ptr::null_mut();
        heap::swift_weakInit(&mut weak_slot, obj);
        assert_eq!(heap::swift_weakRetainCount(obj), 1);
        let strong = heap::swift_weakLoadStrong(&mut weak_slot);
        assert_eq!(strong, obj);
        assert_eq!(heap::swift_retainCount(obj), 2);
        assert!(!heap::swift_isUniquelyReferenced_nonNull_native(obj));
        assert!(heap::swift_isEscapingClosureAtFileLocation(
            obj,
            b"test.swift".as_ptr(),
            10,
            1,
            1,
            0
        ));
        heap::swift_release(strong);
        assert!(heap::swift_isUniquelyReferenced_nonNull_native(obj));
        assert!(heap::swift_unownedCheck(obj));

        // Release last strong ref: weak zeros, object stays allocated until unowned release
        heap::swift_release(obj);
        assert!(weak_slot.is_null());
        assert!(heap::swift_weakLoadStrong(&mut weak_slot).is_null());
        assert_eq!(heap::swift_weakRetainCount(obj), 0);
        assert!(!heap::swift_unownedCheck(obj));
        heap::swift_weakDestroy(&mut weak_slot);
        heap::swift_unownedRelease(obj);
    }

    #[test]
    fn swift_empty_singletons_are_aligned_and_immortal() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        for (a, b) in [
            ("__swiftEmptyArrayStorage", "_swift_emptyArrayStorage"),
            ("__swiftEmptyDictionarySingleton", "_swift_emptyDictionarySingleton"),
            ("__swiftEmptySetSingleton", "_swift_emptySetSingleton"),
        ] {
            let pa = *syms.get(a).expect(a);
            let pb = *syms.get(b).expect(b);
            assert_eq!(pa, pb);
            assert_eq!(pa % 16, 0, "{a} must be 16-byte aligned");

            let obj = pa as *mut heap::SwiftHeapObject;
            assert!(!heap::swift_isUniquelyReferenced_nonNull_native(obj));
            // Retaining/releasing immortal singletons must be safe no-ops
            heap::swift_retain(obj);
            heap::swift_release(obj);
            heap::swift_release_n(obj, 100);
            let header = unsafe { &*(pa as *const stdlib::SwiftEmptyCollectionStorage) };
            assert!(std::mem::size_of::<stdlib::SwiftEmptyCollectionStorage>() >= 128);
            assert_eq!(header.count, 0);
            assert_eq!(header.capacity_and_flags, 0);
            assert_eq!(header.raw_keys, 0);
            // One bucket, and every bit past it set. A set's bitmap is where a dictionary keeps
            // the address of its values.
            let (values, first) = match pa {
                p if p == stdlib::empty_set_singleton_ptr() as usize => (!1, 0),
                p if p == stdlib::empty_dictionary_singleton_ptr() as usize => (0, !1),
                _ => (0, 0),
            };
            assert_eq!(header.raw_values as u64, values);
            assert_eq!(header.bitmap, [first, 0, 0, 0, 0, 0, 0, 0]);
            // Verify exact raw Darwin offsets +0x30 (_rawKeys), +0x38 (_rawValues), +0x40..+0x80 (_bitmap)
            let raw = pa as *const u8;
            assert_eq!(unsafe { *(raw.add(0x30) as *const u64) }, 0);
        }
    }

    #[test]
    fn swift_metadata_vwt_generics_tuples_existentials_and_stdlib_work() {
        let int_meta = metadata::swift_getTypeByMangledNameInContext(
            b"Si".as_ptr(),
            2,
            std::ptr::null(),
            std::ptr::null(),
        );
        let bool_meta = metadata::swift_getTypeByMangledNameInContext(
            b"Sb".as_ptr(),
            2,
            std::ptr::null(),
            std::ptr::null(),
        );
        assert!(!int_meta.is_null() && !bool_meta.is_null());
        assert_eq!(metadata::metadata_size(int_meta), 8);
        assert_eq!(metadata::metadata_size(bool_meta), 1);

        let tup1 = metadata::swift_getTupleTypeMetadata2(
            0,
            int_meta,
            bool_meta,
            std::ptr::null(),
            std::ptr::null(),
        );
        let tup2 = metadata::swift_getTupleTypeMetadata2(
            0,
            int_meta,
            bool_meta,
            std::ptr::null(),
            std::ptr::null(),
        );
        assert_eq!(tup1.value, tup2.value);
        assert_eq!(metadata::metadata_size(tup1.value), 9);

        let elems = [int_meta, bool_meta, int_meta];
        let tup_n = metadata::swift_getTupleTypeMetadata(
            0,
            3,
            elems.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
        );
        assert_eq!(metadata::metadata_size(tup_n.value), 24);

        let fn0 = metadata::swift_getFunctionTypeMetadata0(0, int_meta);
        let fn1 = metadata::swift_getFunctionTypeMetadata1(1, int_meta, bool_meta);
        let fn2 = metadata::swift_getFunctionTypeMetadata2(2, int_meta, bool_meta, int_meta);
        let fn3 = metadata::swift_getFunctionTypeMetadata3(3, int_meta, bool_meta, int_meta, bool_meta);
        assert_eq!(fn0, metadata::swift_getFunctionTypeMetadata0(0, int_meta));
        assert_ne!(fn1, fn2);
        assert_eq!(metadata::metadata_size(fn3), 16);

        let mt = metadata::swift_getMetatypeMetadata(int_meta);
        let emt = metadata::swift_getExistentialMetatypeMetadata(int_meta);
        assert_eq!(metadata::metadata_size(mt), 8);
        assert_eq!(metadata::metadata_size(emt), 8); // no protocols, so no witness tables

        // Array's descriptor has no generic signature: its registered metadata is the template.
        let desc = stdlib::stdlib_types().t_array.desc as *const c_void;
        let args = [int_meta, bool_meta];
        let g1 = metadata::swift_getGenericMetadata(0, args.as_ptr(), desc);
        let g2 = metadata::swift_getGenericMetadata(0, args.as_ptr(), desc);
        assert_eq!(g1.value, g2.value);
        assert_eq!(metadata::swift_getTypeContextDescriptor(g1.value), desc);
        assert_eq!(metadata::metadata_size(g1.value), 8, "[Int] is one reference");
        // Something that is not a generic type has no instances.
        assert!(metadata::swift_getGenericMetadata(0, args.as_ptr(), 0x5000usize as *const c_void).value.is_null());

        let gc = metadata::swift_allocateGenericClassMetadata(desc, args.as_ptr(), std::ptr::null());
        let gv = metadata::swift_allocateGenericValueMetadata(desc, args.as_ptr(), std::ptr::null(), 32);
        assert!(!gc.is_null() && !gv.is_null());
        assert_eq!(metadata::metadata_size(gv), 32);

        // A runtime-defined opaque type resolves through its registered resolver, for both
        // the underlying type and its conformance.
        fn resolve_opaque(_desc: usize, args: &[usize], index: usize) -> Option<usize> {
            Some(if index == 0 { args[0] } else { args[0] + 8 })
        }
        let opaque_desc = Box::leak(Box::new([4u32, 0, 0, 0])).as_ptr() as usize;
        metadata::register_host_opaque_type(opaque_desc, 1, resolve_opaque);
        let op1 = metadata::swift_getOpaqueTypeMetadata2(0, args.as_ptr(), opaque_desc as *const c_void, 0);
        let op2 = metadata::swift_getOpaqueTypeMetadata(0, args.as_ptr(), opaque_desc as *const c_void, 0);
        assert_eq!(op1.value, op2.value);
        assert_eq!(op1.value, args[0]);
        let oc1 = metadata::swift_getOpaqueTypeConformance2(args.as_ptr(), opaque_desc as *const c_void, 1);
        let oc2 = metadata::swift_getOpaqueTypeConformance(args.as_ptr(), opaque_desc as *const c_void, 1);
        assert_eq!(oc1, oc2);
        assert_eq!(oc1 as usize, args[0] as usize + 8);

        let mut offsets = [0usize; 2];
        metadata::swift_initClassMetadata2(
            std::ptr::null_mut(),
            0,
            2,
            args.as_ptr(),
            offsets.as_mut_ptr(),
        );
        assert_eq!(offsets, [16, 24]);

        // Box, Error, String bridges
        let bp = stdlib::swift_allocBox(int_meta);
        assert_eq!(stdlib::swift_projectBox(bp.object), bp.buffer);
        unsafe {
            *(bp.buffer as *mut u64) = 0xdead_beef;
        }
        assert_eq!(
            unsafe { *(stdlib::swift_projectBox(bp.object) as *const u64) },
            0xdead_beef
        );
        stdlib::swift_deallocBox(bp.object);

        let mut err_val = 404u64;
        let ep = stdlib::swift_allocError(
            int_meta,
            0x777usize as *const c_void,
            &mut err_val as *mut u64 as *mut c_void,
            false,
        );
        stdlib::swift_willThrow(ep.object);
        assert_eq!(stdlib::last_thrown_error(), ep.object);
        let mut scratch: *mut c_void = std::ptr::null_mut();
        let mut out_err = stdlib::ErrorValueResult {
            value: std::ptr::null_mut(),
            type_meta: std::ptr::null(),
            witness_table: std::ptr::null(),
        };
        stdlib::swift_getErrorValue(ep.object as *mut c_void, &mut scratch, &mut out_err);
        assert_eq!(out_err.type_meta, int_meta);
        assert_eq!(unsafe { *(out_err.value as *const u64) }, 404);
        stdlib::swift_errorRelease(ep.object);

        let mut s = stdlib::swift_string_init_utf8(b"obuntu".as_ptr(), 6, true);
        let s2 = stdlib::swift_string_init_utf8(b"-swift-runtime-long".as_ptr(), 19, true);
        stdlib::swift_string_append(&mut s, s2);
        assert_eq!(s.to_utf8_string(), "obuntu-swift-runtime-long");
        assert_eq!(stdlib::swift_string_count(s), 25);

        // Random, stack allocation safety, getDescription
        let mut rand_buf = [0u8; 16];
        stdlib::swift_stdlib_random(rand_buf.as_mut_ptr() as *mut c_void, 16);
        assert!(rand_buf.iter().any(|&b| b != 0));
        assert!(stdlib::swift_stdlib_isStackAllocationSafe(256, 16));
        assert!(!stdlib::swift_stdlib_isStackAllocationSafe(65536, 16));

        let st = stdlib::stdlib_types();
        let n: i64 = -42;
        let desc_str = stdlib::swift_stdlib_getDescription(&n as *const i64 as *const c_void, st.t_int.meta);
        assert_eq!(desc_str.to_utf8_string(), "-42");
    }

    #[test]
    fn swift_enum_metadata_dynamic_cast_and_keypaths_work() {
        let st = stdlib::stdlib_types();
        // Single-case enum
        let sc_meta = metadata::alloc_type_metadata(metadata::KIND_ENUM, 0, 1, std::ptr::null(), 0, 0) as *mut c_void;
        let tl_u64 = metadata::TypeLayout { size: 8, stride: 8, flags: 7, extra_inhabitant_count: 0 };
        metadata::swift_initEnumMetadataSingleCase(sc_meta, 0, &tl_u64);
        assert_eq!(metadata::metadata_size(sc_meta), 8);

        // Single-payload enum (Optional<Int> style: 8-byte payload, 1 empty case, 0 XI -> 9 bytes)
        let sp_meta = metadata::alloc_type_metadata(metadata::KIND_ENUM, 0, 1, std::ptr::null(), 0, 0) as *mut c_void;
        metadata::swift_initEnumMetadataSinglePayload(sp_meta, 0, &tl_u64, 3);
        assert_eq!(metadata::metadata_size(sp_meta), 9);
        let mut sp_buf = [0u8; 16];
        metadata::swift_storeEnumTagSinglePayloadGeneric(sp_buf.as_mut_ptr() as *mut c_void, 0, 3, st.t_int.meta, None);
        assert_eq!(metadata::swift_getEnumTagSinglePayloadGeneric(sp_buf.as_ptr() as *const c_void, 3, st.t_int.meta, None), 0);
        metadata::swift_storeEnumTagSinglePayloadGeneric(sp_buf.as_mut_ptr() as *mut c_void, 2, 3, st.t_int.meta, None);
        assert_eq!(metadata::swift_getEnumTagSinglePayloadGeneric(sp_buf.as_ptr() as *const c_void, 3, st.t_int.meta, None), 2);

        // Multi-payload enum (2 payloads: 8-byte & 16-byte -> 17 bytes)
        let mp_meta = metadata::alloc_type_metadata(metadata::KIND_ENUM, 0, 1, std::ptr::null(), 0, 0) as *mut c_void;
        let tl_16 = metadata::TypeLayout { size: 16, stride: 16, flags: 7, extra_inhabitant_count: 0 };
        let tls = [&tl_u64 as *const metadata::TypeLayout, &tl_16 as *const metadata::TypeLayout];
        metadata::swift_initEnumMetadataMultiPayload(mp_meta, 0, 2, tls.as_ptr());
        assert_eq!(metadata::metadata_size(mp_meta), 17);
        let mut mp_buf = [0u8; 24];
        for case_tag in [0u32, 1, 2, 5] {
            metadata::swift_storeEnumTagMultiPayload(mp_buf.as_mut_ptr() as *mut c_void, mp_meta, case_tag);
            assert_eq!(metadata::swift_getEnumCaseMultiPayload(mp_buf.as_ptr() as *const c_void, mp_meta), case_tag);
        }

        // Its optional uses the unused tags, through witnesses the runtime itself supplies.
        let witnesses = unsafe { &*metadata::metadata_vwt(mp_meta) };
        assert_eq!(witnesses.extra_inhabitant_count, 254);
        for case in [1u32, 2, 254, 255, 300] {
            let mut opt = [0u8; 32];
            let ptr = opt.as_mut_ptr() as *mut c_void;
            (witnesses.store_enum_tag_single_payload)(ptr, case, 300, mp_meta);
            assert_eq!((witnesses.get_enum_tag_single_payload)(ptr, 300, mp_meta), case);
        }
        metadata::swift_storeEnumTagMultiPayload(mp_buf.as_mut_ptr() as *mut c_void, mp_meta, 1);
        assert_eq!((witnesses.get_enum_tag_single_payload)(mp_buf.as_ptr() as *const c_void, 1, mp_meta), 0);

        // Dynamic cast: Int -> Any -> Int (and fail to Bool)
        let mut src_val: i64 = 123456;
        let mut any_buf = [0usize; 4];
        assert!(cast::swift_dynamicCast(
            any_buf.as_mut_ptr() as *mut c_void,
            &mut src_val as *mut i64 as *mut c_void,
            st.t_int.meta,
            st.t_any.meta,
            0,
        ));
        assert_eq!(cast::swift_getDynamicType(any_buf.as_ptr() as *const c_void, st.t_any.meta, false), st.t_int.meta);
        let mut out_val: i64 = 0;
        assert!(cast::swift_dynamicCast(
            &mut out_val as *mut i64 as *mut c_void,
            any_buf.as_mut_ptr() as *mut c_void,
            st.t_any.meta,
            st.t_int.meta,
            0,
        ));
        assert_eq!(out_val, 123456);
        let mut out_bool = false;
        assert!(!cast::swift_dynamicCast(
            &mut out_bool as *mut bool as *mut c_void,
            any_buf.as_mut_ptr() as *mut c_void,
            st.t_any.meta,
            st.t_bool.meta,
            0,
        ));

        // Class references copied by generic code are retained and released.
        let mut syms = std::collections::HashMap::new();
        metadata::register_object_witnesses(&mut syms);
        for table in ["_$sBoWV", "_$sBOWV", "_$sBbWV"] {
            let vwt = unsafe { &*(syms[table] as *const metadata::ValueWitnessTable) };
            let obj = heap::swift_allocObject(st.t_any_object_meta, 32, 7);
            let count = || unsafe { (*obj).refcounts.load(std::sync::atomic::Ordering::Relaxed) };
            let (one, mut src, mut dst) = (count(), obj as usize, 0usize);
            (vwt.initialize_with_copy)(&mut dst as *mut usize as *mut c_void, &mut src as *mut usize as *mut c_void, st.t_any_object_meta);
            assert_eq!(dst, src);
            assert!(count() > one, "{table} must retain");
            (vwt.destroy)(&mut dst as *mut usize as *mut c_void, st.t_any_object_meta);
            assert_eq!(count(), one, "{table} must release");
            heap::swift_release(obj);
        }
        // Trivial index copy
        let idx_src = [1u8, 2, 3, 4];
        let mut idx_dst = [0u8; 4];
        cast::swift_copyKeyPathTrivialIndices(idx_src.as_ptr() as *const c_void, idx_dst.as_mut_ptr() as *mut c_void, 4);
        assert_eq!(idx_dst, idx_src);

        // Registration hooks
        // Sections belong to images, which stay loaded.
        static DUMMY: [u32; 4] = [0; 4];
        let (begin, end) = (DUMMY.as_ptr_range().start as *const c_void, DUMMY.as_ptr_range().end as *const c_void);
        metadata::swift_registerProtocols(begin, end);
        metadata::swift_registerProtocolConformances(begin, end);
        metadata::swift_registerTypeMetadataRecords(begin, end);
        let (p_cnt, c_cnt, t_cnt) = metadata::registered_record_counts();
        assert!(p_cnt >= 1 && c_cnt >= 1 && t_cnt >= 1);
    }

    #[test]
    fn foundation_swift_overlays_and_objc_bridges_round_trip() {
        obuntu_abi_foundation::init_foundation_classes();
        let st = stdlib::stdlib_types();

        // String <-> NSString round-trip
        let sw_str = stdlib::SwiftString::from_bytes(b"Hello Obuntu Swift Overlay!");
        let ns_str = stdlib::swift_string_bridge_to_objc(sw_str);
        assert!(!ns_str.is_null());
        assert_eq!(nsstring_to_string(ns_str).as_deref(), Some("Hello Obuntu Swift Overlay!"));
        let back_str = stdlib::swift_string_bridge_from_objc(ns_str);
        assert_eq!(back_str.to_utf8_string(), "Hello Obuntu Swift Overlay!");

        // ObjC class metadata & dynamicCastObjCClass
        let ns_str_cls = metadata::swift_getObjCClassFromObject(ns_str);
        assert!(!ns_str_cls.is_null());
        let ns_str_meta = metadata::swift_getObjCClassMetadata(ns_str_cls);
        assert_eq!(metadata::swift_getObjCClassFromMetadata(ns_str_meta), ns_str_cls);
        assert_eq!(cast::swift_dynamicCastObjCClass(ns_str, ns_str_cls), ns_str);

        // Array <-> NSArray & Dictionary <-> NSDictionary round-trips
        let item_a = nsstring_from_str("alpha");
        let item_b = nsstring_from_str("beta");
        let object = st.t_any_object_meta;
        let bridged = |out: &str, from: *mut c_void, types: &[u64]| {
            let args: Vec<u64> = [&[from as u64], types].concat();
            combine::tests::Arch::Intel.call(out, 0, 0, &args).ints[0] as *mut heap::SwiftHeapObject
        };
        let arr_alloc = stdlib::swift_allocate_uninitialized_array(2, object);
        unsafe {
            let elems = arr_alloc.elem_ptr as *mut *mut c_void;
            *elems = item_a;
            *elems.add(1) = item_b;
        }
        let ns_arr = stdlib::swift_array_bridge_to_objc(arr_alloc.array_storage, object);
        assert_eq!(nsarray_to_vec(ns_arr).unwrap().len(), 2);
        let back_arr = bridged("_$sSa10FoundationE36_unconditionallyBridgeFromObjectiveCySayxGSo7NSArrayCSgFZ", ns_arr, &[object as u64]);
        let back_ns_arr = stdlib::swift_array_bridge_to_objc(back_arr, object);
        assert_eq!(nsarray_to_vec(back_ns_arr).unwrap().len(), 2);

        let string = st.t_string.meta as u64;
        let ns_dict = obuntu_abi_foundation::collections::nsdict_from_pairs(vec![(item_a, item_b)]);
        let sw_dict = bridged(
            "_$sSD10FoundationE36_unconditionallyBridgeFromObjectiveCySDyxq_GSo12NSDictionaryCSgFZ",
            ns_dict,
            &[string, string, hash_table::hashable(string)],
        );
        let ns_dict2 = bridge_values::bridge_dict_storage(sw_dict as *const c_void, st.t_string.meta, st.t_string.meta);
        assert_eq!(nsdict_to_pairs(ns_dict2).unwrap().len(), 1);

        // Error <-> NSError round-trip
        let mut err_code: i64 = 503;
        let ep = stdlib::swift_allocError(st.t_int.meta, st.p_error as *const c_void, &mut err_code as *mut i64 as *mut c_void, false);
        let nserr = stdlib::swift_convert_error_to_nserror(ep.object as *mut c_void);
        assert!(!nserr.is_null());
        let code_back = objc_msgSend(nserr, intern_sel("code"), 0, 0, 0, 0) as isize;
        // Only an enum's cases have codes of their own.
        assert_eq!(code_back, 1);
        let back_err = stdlib::swift_convert_nserror_to_error(nserr);
        assert_eq!(back_err, nserr);

        // Foundation.URL round-trip
        let bad_url = foundation_overlay::swift_url_init_string(stdlib::SwiftString::from_bytes(b""));
        assert!(bad_url.is_null());
        let url = foundation_overlay::swift_url_init_string(stdlib::SwiftString::from_bytes(b"https://obuntu.dev/swift?ok=1"));
        assert!(!url.is_null());
        assert_eq!(url.absolute_string(), "https://obuntu.dev/swift?ok=1");
        let nsurl = url.nsurl;
        let url_back = foundation_overlay::swift_url_bridge_from_objc(nsurl);
        assert_eq!(url_back.absolute_string(), "https://obuntu.dev/swift?ok=1");

        // Foundation.Date round-trip & comparisons
        let d1 = foundation_overlay::swift_date_init_since_1970(1_700_000_000.0);
        let d2 = foundation_overlay::swift_date_init_since_1970(1_700_000_060.0);
        assert!(foundation_overlay::swift_date_lt(d1, d2));
        assert!(foundation_overlay::swift_date_gt(d2, d1));
        assert!(foundation_overlay::swift_date_eq(d1, d1));
        assert!((foundation_overlay::swift_date_time_interval_since(d2, d1) - 60.0).abs() < 1e-6);
        let nsdate = foundation_overlay::swift_date_bridge_to_objc(d1);
        let d1_back = foundation_overlay::swift_date_bridge_from_objc(nsdate);
        assert!((d1_back.ref_secs - d1.ref_secs).abs() < 1e-6);

        // Foundation.Data inline + large NSData round-trips
        let small = foundation_overlay::SwiftData::from_bytes(b"hi-swift");
        assert_eq!(foundation_overlay::swift_data_count(small), 8);
        let ns_small = foundation_overlay::swift_data_bridge_to_objc(small);
        assert_eq!(foundation_overlay::swift_data_bridge_from_objc(ns_small).to_vec(), b"hi-swift");

        let large_bytes: Vec<u8> = (0..128u8).collect();
        let large = foundation_overlay::SwiftData::from_bytes(&large_bytes);
        assert_eq!(foundation_overlay::swift_data_count(large), 128);
        let ns_large = foundation_overlay::swift_data_bridge_to_objc(large);
        assert_eq!(foundation_overlay::swift_data_bridge_from_objc(ns_large).to_vec(), large_bytes);

        // Foundation.UUID v4 generation & canonical formatting
        let u1 = foundation_overlay::swift_uuid_init();
        let u2 = foundation_overlay::swift_uuid_init();
        assert_ne!(u1, u2);
        assert_eq!(u1.bytes[6] >> 4, 4);
        assert_eq!(u1.bytes[8] >> 6, 2);
        let ustr = foundation_overlay::swift_uuid_string(u1).to_utf8_string();
        assert_eq!(ustr.len(), 36);
        assert_eq!(foundation_overlay::SwiftUUID::parse_canonical(&ustr), Some(u1));
    }

    #[test]
    fn swift_concurrency_and_overlays_work() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        assert!(syms.len() >= 250, "expected >= 250 Swift symbols, got {}", syms.len());

        // Verify key runtime, Foundation, Combine, and SwiftUI symbol presence
        for required in [
            "_swift_task_create",
            "_swift_getGenericMetadata",
            "_swift_getWitnessTable",
            "_swift_getAssociatedTypeWitness",
            "_swift_getAssociatedConformanceWitness",
            "_swift_getTypeContextDescriptor",
            "_swift_getTupleTypeMetadata",
            "_swift_getFunctionTypeMetadata0",
            "_swift_getFunctionTypeMetadata1",
            "_swift_getFunctionTypeMetadata2",
            "_swift_getFunctionTypeMetadata3",
            "_swift_getMetatypeMetadata",
            "_swift_getExistentialMetatypeMetadata",
            "_swift_getOpaqueTypeConformance",
            "_swift_getOpaqueTypeConformance2",
            "_swift_getOpaqueTypeMetadata",
            "_swift_getOpaqueTypeMetadata2",
            "_swift_getObjCClassFromMetadata",
            "_swift_getObjCClassFromObject",
            "_swift_dynamicCastClass",
            "_swift_dynamicCastObjCClass",
            "_swift_dynamicCastObjCProtocolConditional",
            "_swift_dynamicCastForeignClass",
            "_swift_dynamicCastMetatype",
            "_swift_dynamicCastUnknownClass",
            "_swift_getDynamicType",
            "_swift_getKeyPath",
            "_swift_copyKeyPathTrivialIndices",
            "_swift_allocateGenericClassMetadata",
            "_swift_allocateGenericValueMetadata",
            "_swift_initEnumMetadataSingleCase",
            "_swift_initEnumMetadataSinglePayload",
            "_swift_initEnumMetadataMultiPayload",
            "_swift_storeEnumTagSinglePayloadGeneric",
            "_swift_getEnumTagSinglePayloadGeneric",
            "_swift_getEnumCaseMultiPayload",
            "_swift_storeEnumTagMultiPayload",
            "_swift_registerProtocols",
            "_swift_registerProtocolConformances",
            "_swift_registerTypeMetadataRecords",
            "_$s10Foundation3URLVMa",
            "_$s10Foundation3URLV6stringACSgSSh_tcfC",
            "_$s10Foundation4DateVMa",
            "_$s10Foundation4DateV17timeIntervalSinceySdACF",
            "_$s10Foundation4DataVMa",
            "_$s10Foundation4UUIDVMa",
            "_$s10Foundation4UUIDV10uuidStringSSvg",
            "_$s10Foundation14DateComponentsVMa",
            "_$s10Foundation14DateComponentsV8calendar8timeZone3era4year5month3day4hour6minute6second10nanosecond7weekday0O7Ordinal7quarter11weekOfMonth0rS4Year0h7ForWeeksU0AcA8CalendarVSg_AA04TimeF0VSgSiSgA13ZtcfC",
            "_$s7Combine9PublishedVMa",
        ] {
            assert!(syms.contains_key(required), "missing required symbol: {required}");
            assert_ne!(syms[required], 0, "null address for symbol: {required}");
        }

        // Combine & SwiftUI overlays

    }

    #[test]
    fn mangled_type_demangling_populates_generic_args_and_valid_vwts() {
        let bool_meta = metadata::swift_getTypeByMangledNameInContext(
            b"Sb".as_ptr(),
            2,
            std::ptr::null(),
            std::ptr::null(),
        );
        let str_meta = metadata::swift_getTypeByMangledNameInContext(
            b"SS".as_ptr(),
            2,
            std::ptr::null(),
            std::ptr::null(),
        );
        let int_meta = metadata::swift_getTypeByMangledNameInContext(
            b"Si".as_ptr(),
            2,
            std::ptr::null(),
            std::ptr::null(),
        );
        let url_meta = metadata::swift_getTypeByMangledNameInContext(
            b"10Foundation3URLV".as_ptr(),
            17,
            std::ptr::null(),
            std::ptr::null(),
        );
        assert_eq!(metadata::metadata_size(bool_meta), 1);
        assert_eq!(metadata::metadata_size(str_meta), 16);
        assert_eq!(metadata::metadata_size(int_meta), 8);
        assert_eq!(metadata::metadata_size(url_meta), 8);

        // Exact BCFoundation crash pattern:
        // mov 0x10(%rdi), %rbx ; mov -0x8(%rbx), %rax ; mov 0x40(%rax), %rax
        let read_arg_vwt_size = |meta: *const c_void, slot_offset: usize| -> (*const c_void, usize) {
            assert!(!meta.is_null());
            let arg = unsafe { *((meta as *const u8).add(slot_offset) as *const *const c_void) };
            assert!(!arg.is_null(), "generic arg at +{slot_offset:#x} must not be null");
            let vwt = unsafe { *((arg as *const usize).sub(1)) as *const u8 };
            assert!(!vwt.is_null(), "VWT at arg - 8 must not be null");
            let size = unsafe { *(vwt.add(0x40) as *const usize) };
            (arg, size)
        };

        // A generic type an app defines, which the runtime knows once its image is loaded.
        let ud_desc = metadata::alloc_nominal_descriptor(0x51, "UserDefault");
        let ud_template = metadata::alloc_type_metadata(metadata::KIND_STRUCT, 24, 8, ud_desc as *const c_void, 0, 0);
        let by_name = |n: &[u8]| {
            metadata::swift_getTypeByMangledNameInContextInMetadataState(0, n.as_ptr(), n.len(), std::ptr::null(), std::ptr::null())
        };
        assert!(by_name(b"12BCFoundation11UserDefaultVySbG").is_null(), "an unknown type is not made up");
        metadata::register_mangled_type("12BCFoundation11UserDefaultV", ud_template);

        // 1. UserDefault<Bool> (`12BCFoundation11UserDefaultVySbG`)
        let ud_meta = by_name(b"12BCFoundation11UserDefaultVySbG");
        let (ud_arg0, ud_sz) = read_arg_vwt_size(ud_meta, 0x10);
        assert_eq!(ud_arg0, bool_meta);
        assert_eq!(ud_sz, 1);
        assert_eq!(metadata::metadata_size(ud_meta), 24, "and keeps the type's own layout");

        // 2. Optional<String> (`SSSg`)
        let opt_str = metadata::swift_getTypeByMangledNameInContext(
            b"SSSg".as_ptr(),
            4,
            std::ptr::null(),
            std::ptr::null(),
        );
        let (opt_arg0, opt_sz) = read_arg_vwt_size(opt_str, 0x10);
        assert_eq!(opt_arg0, str_meta);
        assert_eq!(opt_sz, 16);

        // 3. Dictionary<String, Int> (`SDySS_SiG`) and Array<URL> (`Say10Foundation3URLVG`)
        let dict_meta = metadata::swift_getTypeByMangledNameInContext(
            b"SDySSSiG".as_ptr(),
            8,
            std::ptr::null(),
            std::ptr::null(),
        );
        assert_eq!(read_arg_vwt_size(dict_meta, 0x10), (str_meta, 16));
        assert_eq!(read_arg_vwt_size(dict_meta, 0x18), (int_meta, 8));

        let arr_url = b"Say10Foundation3URLVG";
        let arr_url_meta = metadata::swift_getTypeByMangledNameInContext(
            arr_url.as_ptr(),
            arr_url.len(),
            std::ptr::null(),
            std::ptr::null(),
        );
        assert_eq!(read_arg_vwt_size(arr_url_meta, 0x10), (url_meta, 8));

        // 4. Swift 5 symbolic reference `0x01` (direct rel32) + `ySbG`
        #[repr(C)]
        struct SymRefFixture {
            mangled: [u8; 16],
            got_slot: usize,
            desc: metadata::NominalTypeDescriptor,
        }
        let mut fixture = Box::new(SymRefFixture {
            mangled: [0u8; 16],
            got_slot: 0,
            desc: metadata::NominalTypeDescriptor {
                flags: 0x51,
                parent: 0,
                name_offset: 0,
                access_fn_offset: 0,
                fields_offset: 0,
                num_fields: 1,
                field_offset_vector_offset: 0,
                name_ptr: std::ptr::null(),
            },
        });
        let desc_addr = &fixture.desc as *const metadata::NominalTypeDescriptor as usize;
        fixture.got_slot = desc_addr;
        let template = metadata::alloc_type_metadata(metadata::KIND_STRUCT, 16, 8, desc_addr as *const c_void, 0, 0);
        metadata::register_mangled_type("7Fixture4TypeV", template);
        let field_addr = unsafe { fixture.mangled.as_ptr().add(1) } as usize;
        let rel_direct = (desc_addr as isize - field_addr as isize) as i32;
        fixture.mangled[0] = 0x01;
        fixture.mangled[1..5].copy_from_slice(&rel_direct.to_le_bytes());
        fixture.mangled[5..9].copy_from_slice(b"ySbG");
        let sym_direct_meta = metadata::swift_getTypeByMangledNameInContext(
            fixture.mangled.as_ptr(),
            9,
            std::ptr::null(),
            std::ptr::null(),
        );
        assert_eq!(metadata::swift_getTypeContextDescriptor(sym_direct_meta) as usize, desc_addr);
        assert_eq!(read_arg_vwt_size(sym_direct_meta, 0x10), (bool_meta, 1));

        // 5. Swift 5 symbolic reference `0x02` (indirect rel32) + `ySSG`
        let got_addr = &fixture.got_slot as *const usize as usize;
        let rel_indirect = (got_addr as isize - field_addr as isize) as i32;
        fixture.mangled[0] = 0x02;
        fixture.mangled[1..5].copy_from_slice(&rel_indirect.to_le_bytes());
        fixture.mangled[5..9].copy_from_slice(b"ySSG");
        let sym_indirect_meta = metadata::swift_getTypeByMangledNameInContext(
            fixture.mangled.as_ptr(),
            9,
            std::ptr::null(),
            std::ptr::null(),
        );
        assert_eq!(metadata::swift_getTypeContextDescriptor(sym_indirect_meta) as usize, desc_addr);
        assert_eq!(read_arg_vwt_size(sym_indirect_meta, 0x10), (str_meta, 16));

        // 6. Generic param via `generic_args` (`12BCFoundation11UserDefaultVyxG`)
        let gargs = [bool_meta, std::ptr::null()];
        let ud_x = b"12BCFoundation11UserDefaultVyxG";
        let ud_x_meta = metadata::swift_getTypeByMangledNameInContext(
            ud_x.as_ptr(),
            ud_x.len(),
            std::ptr::null(),
            gargs.as_ptr(),
        );
        assert_eq!(read_arg_vwt_size(ud_x_meta, 0x10), (bool_meta, 1));

        // 7. Unknown types, and generic types without arguments, are null.
        assert!(by_name(b"9UnknownMod12OpaqueWidgetV").is_null());
        assert!(by_name(b"Say9UnknownMod12OpaqueWidgetVG").is_null(), "nor is an array of one");
        assert!(metadata::swift_getGenericMetadata(0, std::ptr::null(), 0x7000usize as *const c_void).value.is_null());
    }

    #[test]
    fn swift_dynamic_cast_class_walks_objc_superclass_chain() {
        let base_name = CString::new("ObuntuTestBaseApp").unwrap();
        let child_name = CString::new("ObuntuTestChildApp").unwrap();
        let other_name = CString::new("ObuntuTestUnrelated").unwrap();

        let ns_obj = obuntu_abi_objc::runtime::ns_object_class();
        let base_cls = {
            let ex = objc_getClass(base_name.as_ptr());
            if !ex.is_null() {
                ex
            } else {
                let c = objc_allocateClassPair(ns_obj, base_name.as_ptr(), 0);
                objc_registerClassPair(c);
                c as *const ObjcClass
            }
        };
        let child_cls = {
            let ex = objc_getClass(child_name.as_ptr());
            if !ex.is_null() {
                ex
            } else {
                let c = objc_allocateClassPair(base_cls, child_name.as_ptr(), 0);
                objc_registerClassPair(c);
                c as *const ObjcClass
            }
        };
        let other_cls = {
            let ex = objc_getClass(other_name.as_ptr());
            if !ex.is_null() {
                ex
            } else {
                let c = objc_allocateClassPair(ns_obj, other_name.as_ptr(), 0);
                objc_registerClassPair(c);
                c as *const ObjcClass
            }
        };

        let child_inst = obuntu_abi_objc::runtime::class_createInstance(child_cls, 0);
        assert!(!child_inst.is_null());

        assert_eq!(
            cast::swift_dynamicCastClass(child_inst, child_cls as *const c_void),
            child_inst
        );
        assert_eq!(
            cast::swift_dynamicCastClass(child_inst, base_cls as *const c_void),
            child_inst
        );
        assert_eq!(
            cast::swift_dynamicCastClass(child_inst, ns_obj as *const c_void),
            child_inst
        );
        assert!(cast::swift_dynamicCastClass(child_inst, other_cls as *const c_void).is_null());

        let base_meta = metadata::swift_getObjCClassMetadata(base_cls as *const c_void);
        assert_eq!(cast::swift_dynamicCastClass(child_inst, base_meta), child_inst);
        assert_eq!(
            cast::swift_dynamicCastClassUnconditional(
                child_inst,
                base_cls as *const c_void,
                std::ptr::null(),
                0,
                0
            ),
            child_inst
        );
        assert_eq!(
            metadata::swift_getInitializedObjCClass(child_cls as *mut c_void),
            child_cls as *mut c_void
        );
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn foundation_url_swiftcc_mutating_and_path_methods_work() {
        obuntu_abi_foundation::init_foundation_classes();
        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        for sym in [
            "_$s10Foundation3URLV19appendPathComponent_11isDirectoryySS_SbtF",
            "_$s10Foundation3URLV19appendPathComponentyySSF",
            "_$s10Foundation3URLV22appendingPathComponent_11isDirectoryACSS_SbtF",
            "_$s10Foundation3URLV22appendingPathComponentyACSSF",
            "_$s10Foundation3URLV25deletingLastPathComponentACyF",
            "_$s10Foundation3URLV23deleteLastPathComponentyyF",
            "_$s10Foundation3URLV21deletingPathExtensionACyF",
            "_$s10Foundation3URLV17lastPathComponentSSvg",
            "_$s10Foundation3URLV13pathExtensionSSvg",
            "_$s10Foundation3URLV4pathSSvg",
            "_$s10Foundation3URLV14absoluteStringSSvg",
            "_$s10Foundation3URLV9isFileURLSbvg",
            "_$s10Foundation3URLV12standardizedACvg",
            "_$s10Foundation3URLV19standardizedFileURLACvg",
            "_$s10Foundation3URLV15fileURLWithPath11isDirectoryACSS_SbtcfC",
            "_$s10Foundation3URLV15fileURLWithPathACSS_tcfC",
            "_$s10Foundation3URLV6stringACSgSS_tcfC",
        ] {
            assert!(syms.contains_key(sym), "missing URL symbol: {sym}");
        }

        // 1. init(fileURLWithPath:isDirectory:) via x86_64 swiftcc sret in rax
        let mut url = foundation_overlay::SwiftURL { nsurl: std::ptr::null_mut() };
        let base_s = stdlib::SwiftString::from_bytes(b"/Users/jordan/Library");
        swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation3URLV15fileURLWithPath11isDirectoryACSS_SbtcfC"],
            0,
            &mut url as *mut foundation_overlay::SwiftURL as u64,
            base_s.count_and_flags,
            base_s.object,
            1,
        );
        assert!(!url.is_null());

        // 2. mutating appendPathComponent("Application Support", isDirectory: true) via r13 = &mut url
        let comp1 = stdlib::SwiftString::from_bytes(b"Application Support");
        swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation3URLV19appendPathComponent_11isDirectoryySS_SbtF"],
            &mut url as *mut foundation_overlay::SwiftURL as u64,
            0,
            comp1.count_and_flags,
            comp1.object,
            1,
        );
        let (p0, p1) = swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation3URLV4pathSSvg"],
            &url as *const foundation_overlay::SwiftURL as u64,
            0,
            0,
            0,
            0,
        );
        let path_after_1 = stdlib::SwiftString { count_and_flags: p0, object: p1 }.to_utf8_string();
        assert_eq!(path_after_1, "/Users/jordan/Library/Application Support");

        // 3. mutating appendPathComponent("Sketch") via r13
        let comp2 = stdlib::SwiftString::from_bytes(b"Sketch");
        swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation3URLV19appendPathComponentyySSF"],
            &mut url as *mut foundation_overlay::SwiftURL as u64,
            0,
            comp2.count_and_flags,
            comp2.object,
            0,
        );

        // 4. non-mutating appendingPathComponent("Libraries", isDirectory: true) + appendingPathComponent("icons.sketch")
        let mut libs_url = foundation_overlay::SwiftURL { nsurl: std::ptr::null_mut() };
        let comp3 = stdlib::SwiftString::from_bytes(b"Libraries");
        swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation3URLV22appendingPathComponent_11isDirectoryACSS_SbtF"],
            &url as *const foundation_overlay::SwiftURL as u64,
            &mut libs_url as *mut foundation_overlay::SwiftURL as u64,
            comp3.count_and_flags,
            comp3.object,
            1,
        );
        let mut doc_url = foundation_overlay::SwiftURL { nsurl: std::ptr::null_mut() };
        let comp4 = stdlib::SwiftString::from_bytes(b"icons.sketch");
        swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation3URLV22appendingPathComponentyACSSF"],
            &libs_url as *const foundation_overlay::SwiftURL as u64,
            &mut doc_url as *mut foundation_overlay::SwiftURL as u64,
            comp4.count_and_flags,
            comp4.object,
            0,
        );

        // lastPathComponent, pathExtension, isFileURL
        let (l0, l1) = swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation3URLV17lastPathComponentSSvg"],
            &doc_url as *const foundation_overlay::SwiftURL as u64,
            0, 0, 0, 0,
        );
        assert_eq!(stdlib::SwiftString { count_and_flags: l0, object: l1 }.to_utf8_string(), "icons.sketch");

        let (e0, e1) = swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation3URLV13pathExtensionSSvg"],
            &doc_url as *const foundation_overlay::SwiftURL as u64,
            0, 0, 0, 0,
        );
        assert_eq!(stdlib::SwiftString { count_and_flags: e0, object: e1 }.to_utf8_string(), "sketch");

        let (is_file, _) = swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation3URLV9isFileURLSbvg"],
            &doc_url as *const foundation_overlay::SwiftURL as u64,
            0, 0, 0, 0,
        );
        assert_eq!(is_file & 1, 1);

        // deletingPathExtension & deletingLastPathComponent & mutating deleteLastPathComponent
        let mut no_ext = foundation_overlay::SwiftURL { nsurl: std::ptr::null_mut() };
        swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation3URLV21deletingPathExtensionACyF"],
            &doc_url as *const foundation_overlay::SwiftURL as u64,
            &mut no_ext as *mut foundation_overlay::SwiftURL as u64,
            0, 0, 0,
        );
        assert_eq!(foundation_overlay::swift_url_path(no_ext).to_utf8_string(), "/Users/jordan/Library/Application Support/Sketch/Libraries/icons");

        let mut parent_url = foundation_overlay::SwiftURL { nsurl: std::ptr::null_mut() };
        swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation3URLV25deletingLastPathComponentACyF"],
            &doc_url as *const foundation_overlay::SwiftURL as u64,
            &mut parent_url as *mut foundation_overlay::SwiftURL as u64,
            0, 0, 0,
        );
        assert_eq!(foundation_overlay::swift_url_path(parent_url).to_utf8_string(), "/Users/jordan/Library/Application Support/Sketch/Libraries");

        swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation3URLV23deleteLastPathComponentyyF"],
            &mut doc_url as *mut foundation_overlay::SwiftURL as u64,
            0, 0, 0, 0,
        );
        assert_eq!(foundation_overlay::swift_url_path(doc_url).to_utf8_string(), "/Users/jordan/Library/Application Support/Sketch/Libraries");

        // standardizedFileURL normalizes `.` and `..`
        let messy = foundation_overlay::SwiftURL { nsurl: obuntu_abi_foundation::url::nsurl_file_path("/tmp/a/b/../c/./file.txt") };
        let mut clean = foundation_overlay::SwiftURL { nsurl: std::ptr::null_mut() };
        swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation3URLV19standardizedFileURLACvg"],
            &messy as *const foundation_overlay::SwiftURL as u64,
            &mut clean as *mut foundation_overlay::SwiftURL as u64,
            0, 0, 0,
        );
        assert_eq!(foundation_overlay::swift_url_path(clean).to_utf8_string(), "/tmp/a/c/file.txt");

        // Bridge URL <-> NSURL via swiftcc
        let (ns_raw, _) = swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation3URLV19_bridgeToObjectiveCSo5NSURLCyF"],
            &clean as *const foundation_overlay::SwiftURL as u64,
            0, 0, 0, 0,
        );
        assert_ne!(ns_raw, 0);
        let mut bridged_back = foundation_overlay::SwiftURL { nsurl: std::ptr::null_mut() };
        swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation3URLV36_unconditionallyBridgeFromObjectiveCyACSo5NSURLCSgFZ"],
            0,
            &mut bridged_back as *mut foundation_overlay::SwiftURL as u64,
            ns_raw, 0, 0,
        );
        assert_eq!(foundation_overlay::swift_url_path(bridged_back).to_utf8_string(), "/tmp/a/c/file.txt");
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn os_logger_and_signpost_swift_overlay_work() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        for sym in [
            "_$s2os6LoggerVMa",
            "_$s2os6LoggerVN",
            "_$s2os6LoggerVMn",
            "_$s2os6LoggerVWV",
            "_$s2os6LoggerV_WV",
            "_$s2os6LoggerVACycfC",
            "_$s2os6LoggerV9subsystem8categoryACSS_SStcfC",
            "_$s2os6LoggerVyACSo03OS_A4_logCcfC",
            "_$s2os6LoggerVyACSo03OS_a1_C0CcfC",
            "_$s2os6LoggerV9logObjectSo03OS_a1_C0Cvg",
            "_$s2os6LoggerV3logSo03OS_a1_C0Cvg",
            "_$s2os12OSLogMessageVMa",
            "_$s2os12OSLogMessageVN",
            "_$s2os18OSLogInterpolationVMa",
            "_$s2os18OSLogInterpolationVN",
            "_$s2os18OSLogInterpolationV15literalCapacity18interpolationCountACSi_SitcfC",
            "_$s2os18OSLogInterpolationV13appendLiteralyySSF",
            "_$s2os12OSLogMessageV19stringInterpolationAcA0B13InterpolationV_tcfC",
            "_$s2os11OSLogPrivacyVMa",
            "_$s2os11OSLogPrivacyV6publicACvgZ",
            "_$s2os11OSLogPrivacyV7privateACvgZ",
            "_$s2os11OSLogPrivacyV4autoACvgZ",
            "_$s2os21_osLogTestHelperFlagsyyF",
            "_$s2os13OSLogMetadataVMa",
            "_$s2os12OSSignposterVMa",
            "_$s2os12OSSignposterV6loggerAcA6LoggerV_tcfC",
            "_$s2os12OSSignposterV9logHandleACSo03OS_a1_C0C_tcfC",
            "_$s2os12OSSignposterV9logHandleSo03OS_a1_C0Cvg",
            "_$s2os12OSSignposterV9subsystem8categoryACSS_SStcfC",
            "_$s2os12OSSignpostIDVMa",
            "_$s2os12OSSignpostIDV3logACSo03OS_a1_D0C_tcfC",
            "_$s2os12OSSignpostIDV3log6objectACSo03OS_a1_D0C_yXltcfC",
            "_$s2os12OSSignpostIDV8rawValues6UInt64Vvg",
            "_$s2os12OSSignpostIDV9exclusiveACvgZ",
            "_$s2os15OSSignpostErrorOMa",
            "_$s2os15OSSignpostErrorO9doubleEndyA2CmFWC",
            "_$s2os23OSSignpostIntervalStateCMa",
            "_$s2os23OSSignpostIntervalStateC2id6isOpenAcA0B2IDV_Sbtcfc",
            "_$s2os23OSSignpostIntervalStateC10signpostIDAA0bF0Vvg",
            "_$s2os28checkForErrorAndConsumeState5stateAA010OSSignpostD0OAA0i8IntervalG0C_tF",
            "_$s2os21OSAllocatedUnfairLockVMn",
            "_$sSo13os_log_type_ta0A0E4infoABvgZ",
            "_$sSo13os_log_type_ta0A0E5debugABvgZ",
            "_$sSo13os_log_type_ta0A0E5errorABvgZ",
            "_$sSo13os_log_type_ta0A0E5faultABvgZ",
            "_$sSo13os_log_type_ta0A0E7defaultABvgZ",
            "_$sSo9OS_os_logC0B0E7defaultABvgZ",
            "_$sSo9OS_os_logC0B0E9subsystem8categoryABSS_SStcfC",
            "_$sSo9OS_os_logC0B0E16signpostsEnabledSbvg",
        ] {
            assert!(syms.contains_key(sym), "missing os overlay symbol: {sym}");
            assert_ne!(syms[sym], 0, "null address for os overlay symbol: {sym}");
        }

        // Verify Logger metadata accessor & VWT size
        let ma = os_overlay::ma_logger(0);
        assert_eq!(ma.value as usize, syms["_$s2os6LoggerVN"]);
        assert_eq!(metadata::metadata_size(ma.value), 8);

        // Logger.init() -> indirect sret in rax, then Logger.logObject via r13
        let mut logger = os_overlay::SwiftOSLogger { log_handle: std::ptr::null_mut() };
        swiftcc::test_invoke_swiftcc(
            syms["_$s2os6LoggerVACycfC"],
            0,
            &mut logger as *mut os_overlay::SwiftOSLogger as u64,
            0, 0, 0,
        );
        assert!(!logger.log_handle.is_null());

        let (handle, _) = swiftcc::test_invoke_swiftcc(
            syms["_$s2os6LoggerV9logObjectSo03OS_a1_C0Cvg"],
            &logger as *const os_overlay::SwiftOSLogger as u64,
            0, 0, 0, 0,
        );
        assert_eq!(handle, logger.log_handle as u64);

        // OSSignposter(logger:) & OSSignpostID(log:) -> rawValue
        let mut sp = os_overlay::SwiftOSLogger { log_handle: std::ptr::null_mut() };
        swiftcc::test_invoke_swiftcc(
            syms["_$s2os12OSSignposterV6loggerAcA6LoggerV_tcfC"],
            0,
            &mut sp as *mut os_overlay::SwiftOSLogger as u64,
            &logger as *const os_overlay::SwiftOSLogger as u64,
            0,
            0,
        );
        assert_eq!(sp.log_handle, logger.log_handle);

        let mut sp_id: u64 = 0;
        swiftcc::test_invoke_swiftcc(
            syms["_$s2os12OSSignpostIDV3logACSo03OS_a1_D0C_tcfC"],
            0,
            &mut sp_id as *mut u64 as u64,
            sp.log_handle as u64,
            0,
            0,
        );
        assert!(sp_id > 0);
        let (raw_id, _) = swiftcc::test_invoke_swiftcc(
            syms["_$s2os12OSSignpostIDV8rawValues6UInt64Vvg"],
            &sp_id as *const u64 as u64,
            0, 0, 0, 0,
        );
        assert_eq!(raw_id, sp_id);

        // os_log_type_t constants & signpostsEnabled
        let (info_ty, _) = swiftcc::test_invoke_swiftcc(syms["_$sSo13os_log_type_ta0A0E4infoABvgZ"], 0, 0, 0, 0, 0);
        let (err_ty, _) = swiftcc::test_invoke_swiftcc(syms["_$sSo13os_log_type_ta0A0E5errorABvgZ"], 0, 0, 0, 0, 0);
        let (sp_en, _) = swiftcc::test_invoke_swiftcc(syms["_$sSo9OS_os_logC0B0E16signpostsEnabledSbvg"], sp.log_handle as u64, 0, 0, 0, 0);
        assert_eq!(info_ty, 1);
        assert_eq!(err_ty, 16);
        assert_eq!(sp_en, 0);
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn dispatch_swift_overlay_queues_qos_time_sema_group_and_sources_work() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        for sym in [
            "_$sSo17OS_dispatch_queueC8DispatchE20AutoreleaseFrequencyOMa",
            "_$sSo17OS_dispatch_queueC8DispatchE20AutoreleaseFrequencyOMn",
            "_$sSo17OS_dispatch_queueC8DispatchE20AutoreleaseFrequencyON",
            "_$sSo17OS_dispatch_queueC8DispatchE20AutoreleaseFrequencyO7inherityA2EmFWC",
            "_$sSo17OS_dispatch_queueC8DispatchE20AutoreleaseFrequencyO8workItemyA2EmFWC",
            "_$sSo17OS_dispatch_queueC8DispatchE10AttributesVMa",
            "_$sSo17OS_dispatch_queueC8DispatchE10AttributesV10concurrentAEvgZ",
            "_$sSo17OS_dispatch_queueC8DispatchE4mainABvgZ",
            "_$sSo17OS_dispatch_queueC8DispatchE6global3qosAbC0D3QoSV0G6SClassO_tFZ",
            "_$sSo17OS_dispatch_queueC8DispatchE5label3qos10attributes20autoreleaseFrequency6targetABSS_AC0D3QoSVAbCE10AttributesVAbCE011AutoreleaseI0OABSgtcfC",
            "_$sSo17OS_dispatch_queueC8DispatchE5async5group3qos5flags7executeySo0a1_b1_F0CSg_AC0D3QoSVAC0D13WorkItemFlagsVyyXBtF",
            "_$sSo17OS_dispatch_queueC8DispatchE4sync7executexxyKXE_tKlF",
            "_$sSo17OS_dispatch_queueC8DispatchE10asyncAfter8deadline3qos5flags7executeyAC0D4TimeV_AC0D3QoSVAC0D13WorkItemFlagsVyyXBtF",
            "_$sSo17OS_dispatch_queueC8DispatchE17concurrentPerform10iterations7executeySi_ySiXEtFZ",
            "_$s8Dispatch0A3QoSVMa",
            "_$s8Dispatch0A3QoSV0B6SClassOMa",
            "_$s8Dispatch0A3QoSV10backgroundACvgZ",
            "_$s8Dispatch0A3QoSV7utilityACvgZ",
            "_$s8Dispatch0A3QoSV7defaultACvgZ",
            "_$s8Dispatch0A3QoSV13userInitiatedACvgZ",
            "_$s8Dispatch0A3QoSV15userInteractiveACvgZ",
            "_$s8Dispatch0A3QoSV11unspecifiedACvgZ",
            "_$s8Dispatch0A4TimeVMa",
            "_$s8Dispatch0A4TimeV3nowACyFZ",
            "_$s8Dispatch0A4TimeV13distantFutureACvgZ",
            "_$s8Dispatch0A8WallTimeVMa",
            "_$s8Dispatch0A8WallTimeV3nowACyFZ",
            "_$s8Dispatch0A12TimeIntervalOMa",
            "_$s8Dispatch1poiyAA0A4TimeVAD_AA0aB8IntervalOtF",
            "_$s8Dispatch1poiyAA0A4TimeVAD_SdtF",
            "_$s8Dispatch0A8WorkItemCMa",
            "_$s8Dispatch0A13WorkItemFlagsVMa",
            "_$s8Dispatch0A13WorkItemFlagsV7barrierACvgZ",
            "_$s8Dispatch0A9PredicateOMa",
            "_$s8Dispatch25_dispatchPreconditionTestySbAA0A9PredicateOF",
            "_$s8Dispatch0A4DataVMa",
            "_$s8Dispatch0A4DataV5emptyACvgZ",
            "_$sSo17OS_dispatch_groupC8DispatchE4waityyF",
            "_$sSo17OS_dispatch_groupC8DispatchE4wait7timeoutAC0D13TimeoutResultOAC0D4TimeV_tF",
            "_$sSo21OS_dispatch_semaphoreC8DispatchE4waityyF",
            "_$sSo21OS_dispatch_semaphoreC8DispatchE4wait7timeoutAC0D13TimeoutResultOAC0D4TimeV_tF",
            "_$sSo21OS_dispatch_semaphoreC8DispatchE6signalSiyF",
            "_$sSo18OS_dispatch_sourceC8DispatchE15makeTimerSource5flags5queueSo0a1_b1_C6_timer_pAbCE0F5FlagsV_So0a1_b1_I0CSgtFZ",
            "_$sSo18OS_dispatch_sourceP8DispatchE6resumeyyF",
            "_$sSo18OS_dispatch_sourceP8DispatchE6cancelyyF",
        ] {
            assert!(syms.contains_key(sym), "missing Dispatch symbol: {sym}");
            assert_ne!(syms[sym], 0, "null address for Dispatch symbol: {sym}");
        }

        // AutoreleaseFrequency metadata accessor
        let af_md = dispatch_overlay::ma_autorelease_freq(0);
        assert_eq!(af_md.value as usize, syms["_$sSo17OS_dispatch_queueC8DispatchE20AutoreleaseFrequencyON"]);
        assert_eq!(metadata::metadata_size(af_md.value), 1);

        // DispatchQueue.main & global(qos: .userInitiated)
        let (main_q, _) = swiftcc::test_invoke_swiftcc(
            syms["_$sSo17OS_dispatch_queueC8DispatchE4mainABvgZ"],
            0, 0, 0, 0, 0,
        );
        assert_eq!(main_q, obuntu_abi_darwin::sync::dispatch_get_main_queue() as u64);

        let mut qos_buf = [0u64; 2];
        swiftcc::test_invoke_swiftcc(
            syms["_$s8Dispatch0A3QoSV13userInitiatedACvgZ"],
            0,
            qos_buf.as_mut_ptr() as u64,
            0, 0, 0,
        );
        let (global_q, _) = swiftcc::test_invoke_swiftcc(
            syms["_$sSo17OS_dispatch_queueC8DispatchE6global3qosAbC0D3QoSV0G6SClassO_tFZ"],
            0,
            0,
            qos_buf.as_ptr() as u64,
            0,
            0,
        );
        assert_ne!(global_q, 0);

        // DispatchTime.now() + .milliseconds(50)
        let mut t_now: u64 = 0;
        swiftcc::test_invoke_swiftcc(
            syms["_$s8Dispatch0A4TimeV3nowACyFZ"],
            0,
            &mut t_now as *mut u64 as u64,
            0, 0, 0,
        );
        assert!(t_now > 0);
        #[repr(C)]
        struct IntervalBuf {
            val: i64,
            tag: u8,
            _pad: [u8; 7],
        }
        let iv = IntervalBuf { val: 50, tag: 1, _pad: [0; 7] }; // 50 ms
        let mut t_later: u64 = 0;
        swiftcc::test_invoke_swiftcc(
            syms["_$s8Dispatch1poiyAA0A4TimeVAD_AA0aB8IntervalOtF"],
            0,
            &mut t_later as *mut u64 as u64,
            &t_now as *const u64 as u64,
            &iv as *const IntervalBuf as u64,
            0,
        );
        assert!(t_later >= t_now);

        // DispatchSemaphore signal & wait(timeout:)
        let sema = obuntu_abi_darwin::sync::dispatch_semaphore_create(0);
        swiftcc::test_invoke_swiftcc(
            syms["_$sSo21OS_dispatch_semaphoreC8DispatchE6signalSiyF"],
            sema as u64,
            0, 0, 0, 0,
        );
        let mut forever = u64::MAX;
        let (wait_res, _) = swiftcc::test_invoke_swiftcc(
            syms["_$sSo21OS_dispatch_semaphoreC8DispatchE4wait7timeoutAC0D13TimeoutResultOAC0D4TimeV_tF"],
            sema as u64,
            0,
            &mut forever as *mut u64 as u64,
            0,
            0,
        );
        assert_eq!(wait_res, 0); // .success

        // DispatchGroup wait(timeout:) on empty group succeeds immediately
        let group = obuntu_abi_darwin::sync::dispatch_group_create();
        let (grp_res, _) = swiftcc::test_invoke_swiftcc(
            syms["_$sSo17OS_dispatch_groupC8DispatchE4wait7timeoutAC0D13TimeoutResultOAC0D4TimeV_tF"],
            group as u64,
            0,
            &mut forever as *mut u64 as u64,
            0,
            0,
        );
        assert_eq!(grp_res, 0);

        // DispatchQueue.sync(execute:) runs closure and returns result
        extern "C" fn sync_closure() -> u64 { 0x1337 }
        let (sync_out, _) = swiftcc::test_invoke_swiftcc(
            syms["_$sSo17OS_dispatch_queueC8DispatchE4sync7executexxyKXE_tKlF"],
            global_q,
            0,
            sync_closure as *const () as u64,
            0,
            0,
        );
        assert_eq!(sync_out, 0x1337);

        // DispatchSource.makeTimerSource + resume + cancel
        let flags_zero: u64 = 0;
        let (timer, _) = swiftcc::test_invoke_swiftcc(
            syms["_$sSo18OS_dispatch_sourceC8DispatchE15makeTimerSource5flags5queueSo0a1_b1_C6_timer_pAbCE0F5FlagsV_So0a1_b1_I0CSgtFZ"],
            0,
            0,
            &flags_zero as *const u64 as u64,
            global_q,
            0,
        );
        assert_ne!(timer, 0);
        swiftcc::test_invoke_swiftcc(syms["_$sSo18OS_dispatch_sourceP8DispatchE6resumeyyF"], timer, 0, 0, 0, 0);
        swiftcc::test_invoke_swiftcc(syms["_$sSo18OS_dispatch_sourceP8DispatchE6cancelyyF"], timer, 0, 0, 0, 0);
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn foundation_string_protocol_overlays_work() {
        obuntu_abi_foundation::init_foundation_classes();
        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        for sym in [
            "_$sSy10FoundationE20replacingOccurrences2of4with7options5rangeSSqd___qd_0_So22NSStringCompareOptionsVSnySS5IndexVGSgtSyRd__SyRd_0_r0_lF",
            "_$sSy10FoundationE18trimmingCharacters2inSSAA12CharacterSetV_tF",
            "_$sSy10FoundationE10components11separatedBySaySSGqd___tSyRd__lF",
            "_$sSy10FoundationE10components11separatedBySaySSGAA12CharacterSetV_tF",
            "_$sSy10FoundationE5range2of7optionsAB6localeSnySS5IndexVGSgqd___So22NSStringCompareOptionsVAiA6LocaleVSgtSyRd__lF",
            "_$sSy10FoundationE4data5using20allowLossyConversionAA4DataVSgSSAAE8EncodingV_SbtF",
            "_$sSS10FoundationE4data5using20allowLossyConversionAA4DataVSgSSAAE8EncodingV_SbtF",
            "_$sSS10FoundationE4data8encodingSSSgAA4DataVh_SSAAE8EncodingVtcfC",
            "_$sSy10FoundationE32localizedCaseInsensitiveContainsySbqd__SyRd__lF",
            "_$sSy10FoundationE11capitalizedSSvg",
            "_$sSy10FoundationE23removingPercentEncodingSSSgvg",
            "_$sSS10FoundationE8EncodingV4utf8ACvgZ",
            "_$s10Foundation12CharacterSetV22whitespacesAndNewlinesACvgZ",
        ] {
            assert!(syms.contains_key(sym), "missing StringProtocol/Foundation symbol: {sym}");
            assert_ne!(syms[sym], 0);
        }

        // 1. replacingOccurrences(of:with:options:range:)
        let src = stdlib::SwiftString::from_bytes(b"Sketch/101.0 (macOS)");
        let target = stdlib::SwiftString::from_bytes(b"macos");
        let repl = stdlib::SwiftString::from_bytes(b"Obuntu");
        // options = 1 (caseInsensitive), range = nil (r_is_nil = 1 -> passed via stack or 0)
        let (r0, r1) = swiftcc::test_invoke_swiftcc(
            syms["_$sSy10FoundationE20replacingOccurrences2of4with7options5rangeSSqd___qd_0_So22NSStringCompareOptionsVSnySS5IndexVGSgtSyRd__SyRd_0_r0_lF"],
            &src as *const stdlib::SwiftString as u64,
            0,
            &target as *const stdlib::SwiftString as u64,
            &repl as *const stdlib::SwiftString as u64,
            1, // caseInsensitive
        );
        assert_eq!(
            stdlib::SwiftString { count_and_flags: r0, object: r1 }.to_utf8_string(),
            "Sketch/101.0 (Obuntu)"
        );

        // 2. trimmingCharacters(in: .whitespacesAndNewlines)
        let mut ws_cs: u64 = 0;
        swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation12CharacterSetV22whitespacesAndNewlinesACvgZ"],
            0,
            &mut ws_cs as *mut u64 as u64,
            0, 0, 0,
        );
        assert_ne!(ws_cs, 0);
        let padded = stdlib::SwiftString::from_bytes(b"  \t hello obuntu \n ");
        let (t0, t1) = swiftcc::test_invoke_swiftcc(
            syms["_$sSy10FoundationE18trimmingCharacters2inSSAA12CharacterSetV_tF"],
            &padded as *const stdlib::SwiftString as u64,
            0,
            &ws_cs as *const u64 as u64,
            0,
            0,
        );
        assert_eq!(
            stdlib::SwiftString { count_and_flags: t0, object: t1 }.to_utf8_string(),
            "hello obuntu"
        );

        // 3. components(separatedBy: ",")
        let csv = stdlib::SwiftString::from_bytes(b"red,green,blue");
        let sep = stdlib::SwiftString::from_bytes(b",");
        let (arr_ptr, _) = swiftcc::test_invoke_swiftcc(
            syms["_$sSy10FoundationE10components11separatedBySaySSGqd___tSyRd__lF"],
            &csv as *const stdlib::SwiftString as u64,
            0,
            &sep as *const stdlib::SwiftString as u64,
            0,
            0,
        );
        assert_ne!(arr_ptr, 0);
        let count = unsafe { *((arr_ptr as *const u8).add(16) as *const usize) };
        assert_eq!(count, 3);
        let elems = unsafe { (arr_ptr as *const u8).add(32) as *const stdlib::SwiftString };
        assert_eq!(unsafe { *elems }.to_utf8_string(), "red");
        assert_eq!(unsafe { *elems.add(1) }.to_utf8_string(), "green");
        assert_eq!(unsafe { *elems.add(2) }.to_utf8_string(), "blue");

        // 4. data(using: .utf8, allowLossyConversion: false) -> String(data:encoding:)
        let mut enc_utf8: u64 = 0;
        swiftcc::test_invoke_swiftcc(
            syms["_$sSS10FoundationE8EncodingV4utf8ACvgZ"],
            0,
            &mut enc_utf8 as *mut u64 as u64,
            0, 0, 0,
        );
        assert_eq!(enc_utf8, 4);
        let msg = stdlib::SwiftString::from_bytes(b"Obuntu Swift Foundation!");
        let (d0, d1) = swiftcc::test_invoke_swiftcc(
            syms["_$sSy10FoundationE4data5using20allowLossyConversionAA4DataVSgSSAAE8EncodingV_SbtF"],
            &msg as *const stdlib::SwiftString as u64,
            0,
            enc_utf8,
            0,
            0,
        );
        let data = foundation_overlay::SwiftData { w0: d0, w1: d1 };
        assert_eq!(data.to_vec(), b"Obuntu Swift Foundation!");

        let (dec0, dec1) = swiftcc::test_invoke_swiftcc(
            syms["_$sSS10FoundationE4data8encodingSSSgAA4DataVh_SSAAE8EncodingVtcfC"],
            0, 0, d0, d1, enc_utf8,
        );
        assert_eq!(
            stdlib::SwiftString { count_and_flags: dec0, object: dec1 }.to_utf8_string(),
            "Obuntu Swift Foundation!"
        );

        // 5. capitalized & removingPercentEncoding & localizedCaseInsensitiveContains
        let pct = stdlib::SwiftString::from_bytes(b"hello%20world");
        let (u0, u1) = swiftcc::test_invoke_swiftcc(
            syms["_$sSy10FoundationE23removingPercentEncodingSSSgvg"],
            &pct as *const stdlib::SwiftString as u64,
            0, 0, 0, 0,
        );
        assert_eq!(stdlib::SwiftString { count_and_flags: u0, object: u1 }.to_utf8_string(), "hello world");

        let (c0, c1) = swiftcc::test_invoke_swiftcc(
            syms["_$sSy10FoundationE11capitalizedSSvg"],
            &padded as *const stdlib::SwiftString as u64,
            0, 0, 0, 0,
        );
        assert_eq!(stdlib::SwiftString { count_and_flags: c0, object: c1 }.to_utf8_string(), "  \t Hello Obuntu \n ");
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn corefoundation_cfobject_swift_overlay_work() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        for sym in [
            "_$s14CoreFoundation9_CFObjectMp",
            "_$s14CoreFoundation9_CFObjectPSHTb",
            "_$s14CoreFoundation9_CFObjectPAAE4hash4intoys6HasherVz_tF",
            "_$s14CoreFoundation9_CFObjectPAAE9hashValueSivg",
            "_$s14CoreFoundation9_CFObjectPAAE2eeoiySbx_xtFZ",
            "_$s14CoreFoundation9_CFObjectPAAE16_cVarArgEncodingSaySiGvg",
        ] {
            assert!(syms.contains_key(sym), "missing CoreFoundation symbol: {sym}");
            assert_ne!(syms[sym], 0);
        }

        let c1 = CString::new("ObuntuCFKey").unwrap();
        let c2 = CString::new("ObuntuCFKey").unwrap();
        let c3 = CString::new("DifferentCFKey").unwrap();
        let s1 = obuntu_abi_darwin::sysctl::cf_string_create_with_cstr(std::ptr::null(), c1.as_ptr(), 0x0800_0100);
        let s2 = obuntu_abi_darwin::sysctl::cf_string_create_with_cstr(std::ptr::null(), c2.as_ptr(), 0x0800_0100);
        let s3 = obuntu_abi_darwin::sysctl::cf_string_create_with_cstr(std::ptr::null(), c3.as_ptr(), 0x0800_0100);

        // _CFObject.== via swiftcc (rdi=lhs, rsi=rhs)
        let (eq12, _) = swiftcc::test_invoke_swiftcc(
            syms["_$s14CoreFoundation9_CFObjectPAAE2eeoiySbx_xtFZ"],
            0, 0, s1 as u64, s2 as u64, 0,
        );
        let (eq13, _) = swiftcc::test_invoke_swiftcc(
            syms["_$s14CoreFoundation9_CFObjectPAAE2eeoiySbx_xtFZ"],
            0, 0, s1 as u64, s3 as u64, 0,
        );
        assert_eq!(eq12 & 1, 1);
        assert_eq!(eq13 & 1, 0);

        // _CFObject.hashValue via swiftcc (r13=self)
        let (hv1, _) = swiftcc::test_invoke_swiftcc(
            syms["_$s14CoreFoundation9_CFObjectPAAE9hashValueSivg"],
            s1 as u64, 0, 0, 0, 0,
        );
        let (hv2, _) = swiftcc::test_invoke_swiftcc(
            syms["_$s14CoreFoundation9_CFObjectPAAE9hashValueSivg"],
            s2 as u64, 0, 0, 0, 0,
        );
        assert_eq!(hv1, hv2);
        assert_eq!(hv1, obuntu_abi_darwin::cf_extra::cf_hash(s1) as u64);

        // _CFObject.hash(into: inout Hasher) mixes CFHash into SwiftHasher state
        let mut h1 = hasher::SwiftHasher::new(42);
        let mut h2 = hasher::SwiftHasher::new(42);
        let before = hasher::SwiftHasher::new(42).finish();
        swiftcc::test_invoke_swiftcc(
            syms["_$s14CoreFoundation9_CFObjectPAAE4hash4intoys6HasherVz_tF"],
            s1 as u64,
            0,
            &mut h1 as *mut hasher::SwiftHasher as u64,
            0,
            0,
        );
        swiftcc::test_invoke_swiftcc(
            syms["_$s14CoreFoundation9_CFObjectPAAE4hash4intoys6HasherVz_tF"],
            s2 as u64,
            0,
            &mut h2 as *mut hasher::SwiftHasher as u64,
            0,
            0,
        );
        let after = h1.finish();
        assert_ne!(after, before);
        assert_eq!(after, h2.finish());

        // _cVarArgEncoding returns 1-element [Int] holding pointer value
        let (cva_arr, _) = swiftcc::test_invoke_swiftcc(
            syms["_$s14CoreFoundation9_CFObjectPAAE16_cVarArgEncodingSaySiGvg"],
            s1 as u64, 0, 0, 0, 0,
        );
        assert_ne!(cva_arr, 0);
        let cva_count = unsafe { *((cva_arr as *const u8).add(16) as *const usize) };
        let cva_word = unsafe { *((cva_arr as *const u8).add(32) as *const usize) };
        assert_eq!(cva_count, 1);
        assert_eq!(cva_word, s1 as usize);

        obuntu_abi_darwin::sysctl::cf_release(s1);
        obuntu_abi_darwin::sysctl::cf_release(s2);
        obuntu_abi_darwin::sysctl::cf_release(s3);
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn swift_dictionary_and_set_storage_alloc_resize_copy_work() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        for sym in [
            "_$ss18_DictionaryStorageCMa",
            "_$ss18_DictionaryStorageCMn",
            "_$ss18_DictionaryStorageC8allocate8capacityAByxq_GSi_tFZ",
            "_$ss18_DictionaryStorageC6resize8original8capacity4moveAByxq_Gs05__RawaB0C_SiSbtFZ",
            "_$ss18_DictionaryStorageC4copy8originalAByxq_Gs05__RawaB0C_tFZ",
            "_$ss18_DictionaryStorageC7convert_8capacityAByxq_Gs07__CocoaA0V_SitFZ",
            "_$ss11_SetStorageCMa",
            "_$ss11_SetStorageCMn",
            "_$ss11_SetStorageC8allocate8capacityAByxGSi_tFZ",
            "_$ss11_SetStorageC6resize8original8capacity4moveAByxGs05__RawaB0C_SiSbtFZ",
            "_$ss11_SetStorageC4copy8originalAByxGs05__RawaB0C_tFZ",
            "_$ss17_NativeDictionaryVMa",
            "_$ss17_NativeDictionaryVMn",
            "_$ss10_NativeSetVMn",
        ] {
            assert!(syms.contains_key(sym), "missing collection storage symbol: {sym}");
            assert_ne!(syms[sym], 0);
        }

        let st = stdlib::stdlib_types();
        let dict_cls = collections::ma_dict_storage(0, st.t_string.meta, st.t_int.meta).value as u64;
        let set_cls = collections::ma_set_storage(0, st.t_string.meta).value as u64;

        // 1. _DictionaryStorage<String, Int>.resize(original: empty, capacity: 4, move: true)
        let empty_dict = stdlib::empty_dictionary_singleton_ptr() as u64;
        let (d_ptr, _) = swiftcc::test_invoke_swiftcc(
            syms["_$ss18_DictionaryStorageC6resize8original8capacity4moveAByxq_Gs05__RawaB0C_SiSbtFZ"],
            dict_cls,
            0,
            empty_dict,
            4,
            1,
        );
        assert_ne!(d_ptr, 0);
        assert_ne!(d_ptr, empty_dict);
        let raw = d_ptr as *const u8;
        assert_eq!(unsafe { *(raw as *const u64) }, dict_cls);
        assert_eq!(unsafe { *(raw.add(0x10) as *const usize) }, 0); // _count
        assert_eq!(unsafe { *(raw.add(0x18) as *const usize) }, 6); // _capacity (8 * 3 / 4)
        assert_eq!(unsafe { *raw.add(0x20) }, 3); // _scale = 3 (8 buckets)
        assert_eq!(unsafe { *raw.add(0x21) }, 3); // _reservedScale
        let seed = unsafe { *(raw.add(0x28) as *const u64) };
        assert_ne!(seed, 0);
        let raw_keys = unsafe { *(raw.add(0x30) as *const usize) };
        let raw_vals = unsafe { *(raw.add(0x38) as *const usize) };
        assert_eq!(raw_keys, (d_ptr as usize) + 0x48);
        assert_eq!(raw_vals, raw_keys + 8 * 16); // 8 buckets * sizeof(String=16)
        // Small table (< 64 buckets): low 8 bits empty (0), upper 56 bits sentinel (1)
        assert_eq!(unsafe { *(raw.add(0x40) as *const u64) }, u64::MAX << 8);

        // 2. Resize existing storage to larger capacity (60 -> 128 buckets, scale=7, 2 bitmap words all 0)
        let (d_big, _) = swiftcc::test_invoke_swiftcc(
            syms["_$ss18_DictionaryStorageC6resize8original8capacity4moveAByxq_Gs05__RawaB0C_SiSbtFZ"],
            dict_cls,
            0,
            d_ptr,
            60,
            1,
        );
        let raw_big = d_big as *const u8;
        assert_eq!(unsafe { *raw_big.add(0x20) }, 7); // 128 buckets
        assert_eq!(unsafe { *(raw_big.add(0x24) as *const u32) }, 1); // age incremented
        assert_eq!(unsafe { *(raw_big.add(0x28) as *const u64) }, seed); // seed preserved
        assert_eq!(unsafe { *(raw_big.add(0x40) as *const u64) }, 0);
        assert_eq!(unsafe { *(raw_big.add(0x48) as *const u64) }, 0);

        // 3. _DictionaryStorage.copy(original:) preserves scale, age, seed
        let (d_copy, _) = swiftcc::test_invoke_swiftcc(
            syms["_$ss18_DictionaryStorageC4copy8originalAByxq_Gs05__RawaB0C_tFZ"],
            dict_cls,
            0,
            d_big,
            0,
            0,
        );
        let raw_copy = d_copy as *const u8;
        assert_eq!(unsafe { *raw_copy.add(0x20) }, 7);
        assert_eq!(unsafe { *(raw_copy.add(0x24) as *const u32) }, 1);
        assert_eq!(unsafe { *(raw_copy.add(0x28) as *const u64) }, seed);

        // 4. _SetStorage<String>.allocate(capacity: 3) -> scale=2 (4 buckets), bitmap at +0x38
        let (s_ptr, _) = swiftcc::test_invoke_swiftcc(
            syms["_$ss11_SetStorageC8allocate8capacityAByxGSi_tFZ"],
            set_cls,
            0,
            3,
            0,
            0,
        );
        let raw_s = s_ptr as *const u8;
        assert_eq!(unsafe { *raw_s.add(0x20) }, 2);
        assert_eq!(unsafe { *(raw_s.add(0x18) as *const usize) }, 3);
        assert_ne!(unsafe { *(raw_s.add(0x30) as *const usize) }, 0);
        assert_eq!(unsafe { *(raw_s.add(0x38) as *const u64) }, u64::MAX << 4);

        // Release allocated storages cleanly
        heap::swift_release(d_ptr as *mut heap::SwiftHeapObject);
        heap::swift_release(d_big as *mut heap::SwiftHeapObject);
        heap::swift_release(d_copy as *mut heap::SwiftHeapObject);
        heap::swift_release(s_ptr as *mut heap::SwiftHeapObject);
    }

    #[cfg(target_arch = "x86_64")]
    extern "C" fn mock_wt_desc_body(f: &mut swiftcc::SwiftFrame) {
        let sw = stdlib::SwiftString::from_bytes(b"from_witness_table");
        f.ret2(sw.count_and_flags, sw.object);
    }

    #[cfg(target_arch = "x86_64")]
    crate::swift_entry!(test_mock_wt_desc_entry, mock_wt_desc_body);

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn protocol_dispatch_thunks_and_string_interpolation_work() {
        obuntu_abi_foundation::init_foundation_classes();
        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        for sym in [
            "_$ss23CustomStringConvertibleP11descriptionSSvgTj",
            "_$ss28CustomDebugStringConvertibleP16debugDescriptionSSvgTj",
            "_$sSQ2eeoiySbx_xtFZTj",
            "_$sSH9hashValueSivgTj",
            "_$sSH4hash4intoys6HasherVz_tFTj",
            "_$sSH13_rawHashValue4seedS2i_tFTj",
            "_$sSL1loiySbx_xtFZTj",
            "_$sSL2leoiySbx_xtFZTj",
            "_$sSL2geoiySbx_xtFZTj",
            "_$sSL1goiySbx_xtFZTj",
            "_$sSY8rawValue03RawB0QzvgTj",
            "_$sSY8rawValuexSg03RawB0Qz_tcfCTj",
            "_$ss5ErrorP7_domainSSvgTj",
            "_$ss5ErrorP5_codeSivgTj",
            "_$ss5ErrorP10FoundationE20localizedDescriptionSSvg",
            "_$s10Foundation14LocalizedErrorP16errorDescriptionSSSgvgTj",
            "_$ss26DefaultStringInterpolationVMa",
            "_$ss26DefaultStringInterpolationV15literalCapacity18interpolationCountABSi_SitcfC",
            "_$ss26DefaultStringInterpolationV13appendLiteralyySSF",
            "_$ss26DefaultStringInterpolationV06appendC0yyxlF",
            "_$sSS19stringInterpolationSSs013DefaultStringB0V_tcfC",
            "_$sSS10describingSSx_tclufC",
            "_$ss11AnyHashableVMa",
            "_$ss11AnyHashableVyABxcSHRzlufC",
            "_$ss11AnyHashableV2eeoiySbAB_ABtFZ",
            "_$ss11AnyHashableV11descriptionSSvg",
            "_$sST12makeIterator0B0QzyFTj",
            "_$sSl5countSivgTj",
        ] {
            assert!(syms.contains_key(sym), "missing protocol thunk symbol: {sym}");
            assert_ne!(syms[sym], 0);
        }

        let st = stdlib::stdlib_types();
        let addr = |k: &str| syms[k] as u64;

        // 1. CustomStringConvertible.description fallback on Int and NSString
        let val_int: i64 = 12345;
        let (r0, r1, _) = swiftcc::call_swift_thunk(
            addr("_$ss23CustomStringConvertibleP11descriptionSSvgTj"),
            &val_int as *const i64 as u64,
            0,
            st.t_int.meta as u64,
            0,
            0,
            0,
        );
        let desc_int = stdlib::SwiftString { count_and_flags: r0, object: r1 }.to_utf8_string();
        assert_eq!(desc_int, "12345");

        let ns = nsstring_from_str("SketchCloudKit");
        let (r0, r1, _) = swiftcc::call_swift_thunk(
            addr("_$ss23CustomStringConvertibleP11descriptionSSvgTj"),
            &ns as *const *mut c_void as u64,
            0,
            0,
            0,
            0,
            0,
        );
        let desc_ns = stdlib::SwiftString { count_and_flags: r0, object: r1 }.to_utf8_string();
        assert_eq!(desc_ns, "SketchCloudKit");

        // 2. CustomStringConvertible.description dispatches through witness table slot +8
        let wt: [usize; 2] = [0, crate::swift_entry_addr!(test_mock_wt_desc_entry)];
        let (r0, r1, _) = swiftcc::call_swift_thunk(
            addr("_$ss23CustomStringConvertibleP11descriptionSSvgTj"),
            &val_int as *const i64 as u64,
            0,
            st.t_int.meta as u64,
            wt.as_ptr() as u64,
            0,
            0,
        );
        let desc_wt = stdlib::SwiftString { count_and_flags: r0, object: r1 }.to_utf8_string();
        assert_eq!(desc_wt, "from_witness_table");

        // 3. Equatable.==, Comparable.<, and Hashable.hash(into:) thunks
        let a: i64 = 10;
        let b: i64 = 20;
        let (eq_same, _, _) = swiftcc::call_swift_thunk(
            addr("_$sSQ2eeoiySbx_xtFZTj"),
            0,
            0,
            &a as *const i64 as u64,
            &a as *const i64 as u64,
            st.t_int.meta as u64,
            addr("_$sSiSQsWP"),
        );
        assert_eq!(eq_same & 1, 1);
        let (lt_ab, _, _) = swiftcc::call_swift_thunk(
            addr("_$sSL1loiySbx_xtFZTj"),
            0,
            0,
            &a as *const i64 as u64,
            &b as *const i64 as u64,
            st.t_int.meta as u64,
            addr("_$sSiSLsWP"),
        );
        assert_eq!(lt_ab & 1, 1);

        let mut h1 = hasher::SwiftHasher::new(1);
        let mut h2 = hasher::SwiftHasher::new(1);
        swiftcc::call_swift_thunk(
            addr("_$sSH4hash4intoys6HasherVz_tFTj"),
            &a as *const i64 as u64,
            0,
            &mut h1 as *mut hasher::SwiftHasher as u64,
            st.t_int.meta as u64,
            addr("_$sSiSHsWP"),
            0,
        );
        swiftcc::call_swift_thunk(
            addr("_$sSH4hash4intoys6HasherVz_tFTj"),
            &b as *const i64 as u64,
            0,
            &mut h2 as *mut hasher::SwiftHasher as u64,
            st.t_int.meta as u64,
            addr("_$sSiSHsWP"),
            0,
        );
        assert_ne!(h1.finish(), h2.finish());

        // 4. DefaultStringInterpolation -> String(stringInterpolation:)
        let (i0, i1, _) = swiftcc::call_swift_thunk(
            addr("_$ss26DefaultStringInterpolationV15literalCapacity18interpolationCountABSi_SitcfC"),
            0,
            0,
            16,
            1,
            0,
            0,
        );
        let mut interp = stdlib::SwiftString { count_and_flags: i0, object: i1 };
        let lit = stdlib::SwiftString::from_bytes(b"v=");
        swiftcc::call_swift_thunk(
            addr("_$ss26DefaultStringInterpolationV13appendLiteralyySSF"),
            &mut interp as *mut stdlib::SwiftString as u64,
            0,
            lit.count_and_flags,
            lit.object,
            0,
            0,
        );
        let num: i64 = 42;
        swiftcc::call_swift_thunk(
            addr("_$ss26DefaultStringInterpolationV06appendC0yyxlF"),
            &mut interp as *mut stdlib::SwiftString as u64,
            0,
            &num as *const i64 as u64,
            st.t_int.meta as u64,
            0,
            0,
        );
        let (s0, s1, _) = swiftcc::call_swift_thunk(
            addr("_$sSS19stringInterpolationSSs013DefaultStringB0V_tcfC"),
            0,
            0,
            interp.count_and_flags,
            interp.object,
            0,
            0,
        );
        let built = stdlib::SwiftString { count_and_flags: s0, object: s1 }.to_utf8_string();
        assert_eq!(built, "v=42");

        // 5. AnyHashable init + == + description
        let mut ah1 = [0u64; 5];
        let mut ah2 = [0u64; 5];
        swiftcc::call_swift_thunk(
            addr("_$ss11AnyHashableVyABxcSHRzlufC"),
            0,
            ah1.as_mut_ptr() as u64,
            &num as *const i64 as u64,
            st.t_int.meta as u64,
            addr("_$sSiSHsWP"),
            0,
        );
        swiftcc::call_swift_thunk(
            addr("_$ss11AnyHashableVyABxcSHRzlufC"),
            0,
            ah2.as_mut_ptr() as u64,
            &num as *const i64 as u64,
            st.t_int.meta as u64,
            addr("_$sSiSHsWP"),
            0,
        );
        let (ah_eq, _, _) = swiftcc::call_swift_thunk(
            addr("_$ss11AnyHashableV2eeoiySbAB_ABtFZ"),
            0,
            0,
            ah1.as_ptr() as u64,
            ah2.as_ptr() as u64,
            0,
            0,
        );
        assert_eq!(ah_eq & 1, 1);
        let (d0, d1, _) = swiftcc::call_swift_thunk(
            addr("_$ss11AnyHashableV11descriptionSSvg"),
            ah1.as_ptr() as u64,
            0,
            0,
            0,
            0,
            0,
        );
        let ah_desc = stdlib::SwiftString { count_and_flags: d0, object: d1 }.to_utf8_string();
        assert_eq!(ah_desc, "42");
    }

    #[test]
    fn struct_class_layout_and_generic_completion_work() {
        obuntu_abi_foundation::init_foundation_classes();
        // 1. swift_initStructMetadata: 3 fields (sizes 16, 8, 17 -> offsets [0, 16, 24], size=41, stride=48)
        let tl0 = metadata::TypeLayout { size: 16, stride: 16, flags: 7, extra_inhabitant_count: 0 };
        let tl1 = metadata::TypeLayout { size: 8, stride: 8, flags: 7, extra_inhabitant_count: 0 };
        let tl2 = metadata::TypeLayout { size: 17, stride: 17, flags: 0, extra_inhabitant_count: 0 };
        let fields = [
            &tl0 as *const metadata::TypeLayout as *const c_void,
            &tl1 as *const metadata::TypeLayout as *const c_void,
            &tl2 as *const metadata::TypeLayout as *const c_void,
        ];
        let mut struct_meta_buf = [0usize; 8];
        let old_vwt = metadata::make_pod_vwt(8, 8);
        struct_meta_buf[0] = old_vwt as usize;
        struct_meta_buf[1] = metadata::KIND_STRUCT;
        let struct_meta = unsafe { struct_meta_buf.as_mut_ptr().add(1) as *mut c_void };
        let mut s_offsets = [0u32; 3];
        concurrency::swift_initStructMetadata(
            struct_meta,
            0,
            3,
            fields.as_ptr(),
            s_offsets.as_mut_ptr(),
        );
        assert_eq!(s_offsets, [0, 16, 24]);
        let new_vwt = metadata::metadata_vwt(struct_meta);
        assert_ne!(new_vwt, old_vwt, "must allocate fresh mutable VWT");
        assert_eq!(metadata::metadata_size(struct_meta), 41);
        assert_eq!(metadata::metadata_stride(struct_meta), 48);
        assert_eq!(unsafe { (*new_vwt).flags & 0xff }, 7);
        assert_ne!(unsafe { (*new_vwt).flags & 0x0002_0000 }, 0, "41-byte struct must set IsNonInline");

        // 2. swift_updateClassMetadata2 computes offsets starting after superclass instance_size
        let mut super_cls = [0u8; 0x60];
        unsafe {
            *(super_cls.as_mut_ptr().add(0x20) as *mut usize) = 0x2; // Swift class bit
            *(super_cls.as_mut_ptr().add(0x30) as *mut u32) = 24; // superclass instance_size
            *(super_cls.as_mut_ptr().add(0x34) as *mut u16) = 7; // align_mask
        }
        let mut sub_cls = [0u8; 0x60];
        unsafe {
            *(sub_cls.as_mut_ptr().add(0x08) as *mut usize) = super_cls.as_ptr() as usize;
            *(sub_cls.as_mut_ptr().add(0x20) as *mut usize) = 0x2;
        }
        let cf0 = metadata::TypeLayout { size: 4, stride: 4, flags: 3, extra_inhabitant_count: 0 };
        let cf1 = metadata::TypeLayout { size: 8, stride: 8, flags: 7, extra_inhabitant_count: 0 };
        let cfields = [
            &cf0 as *const metadata::TypeLayout as *const c_void,
            &cf1 as *const metadata::TypeLayout as *const c_void,
        ];
        let mut c_offsets = [0usize; 2];
        let dep = concurrency::swift_updateClassMetadata2(
            sub_cls.as_mut_ptr() as *mut c_void,
            0,
            2,
            cfields.as_ptr(),
            c_offsets.as_mut_ptr(),
        );
        assert!(dep.value.is_null() && dep.state == 0);
        assert_eq!(c_offsets, [24, 32]);
        assert_eq!(unsafe { *(sub_cls.as_ptr().add(0x30) as *const u32) }, 40);
        assert_eq!(unsafe { *(sub_cls.as_ptr().add(0x34) as *const u16) }, 7);

        // 3. Realistic Apple Swift 5 TargetStructDescriptor + TargetGenericMetadataPattern + completion_fn
        //    calling swift_initStructMetadata (mirrors BCFoundation.DefaultsPreference<T>)
        #[repr(C)]
        struct TestGenericStructDesc {
            flags: u32,
            parent: i32,
            name: i32,
            access_fn: i32,
            fields: i32,
            num_fields: u32,
            field_offset_vector_offset: u32,
            // TargetTypeGenericContextDescriptorHeader (+0x1c):
            instantiation_cache: i32,
            default_pattern: i32,
            num_params: u16,
            num_reqs: u16,
            num_key_args: u16,
            num_extra_args: u16,
            param_desc: u32,
        }
        #[repr(C)]
        struct TestGenericValuePattern {
            instantiation_fn: i32,
            completion_fn: i32,
            pattern_flags: u32,
            value_witnesses: i32,
        }
        #[repr(C)]
        struct TestGenericStaticBlock {
            desc: TestGenericStructDesc,
            pat: TestGenericValuePattern,
        }

        static COMPLETION_CALLS: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn test_inst_fn(
            desc: *const c_void,
            args: *const *const c_void,
            pat: *const c_void,
        ) -> metadata::MetadataResponse {
            let m = metadata::swift_allocateGenericValueMetadata(desc, args, pat, 0x18);
            metadata::MetadataResponse { value: m, state: 0 }
        }
        extern "C" fn test_comp_fn(
            meta: *mut c_void,
            _ctx: *mut c_void,
            _pat: *const c_void,
        ) -> metadata::MetadataResponse {
            COMPLETION_CALLS.fetch_add(1, Ordering::SeqCst);
            let t_meta = unsafe { *((meta as *const usize).add(2)) as *const c_void };
            let t_vwt = metadata::metadata_vwt(t_meta);
            let t_layout = unsafe { (t_vwt as *const u8).add(0x40) as *const c_void };
            let f_str = metadata::TypeLayout { size: 16, stride: 16, flags: 7, extra_inhabitant_count: 0 };
            let f_ptr = metadata::TypeLayout { size: 8, stride: 8, flags: 7, extra_inhabitant_count: 0 };
            let ftypes = [
                &f_str as *const metadata::TypeLayout as *const c_void,
                &f_ptr as *const metadata::TypeLayout as *const c_void,
                t_layout,
            ];
            let offsets_out = unsafe { (meta as *mut u8).add(0x18) as *mut u32 };
            concurrency::swift_initStructMetadata(meta, 0, 3, ftypes.as_ptr(), offsets_out);
            metadata::MetadataResponse { value: std::ptr::null(), state: 0 }
        }

        static mut STATIC_GENERIC_BLOCK: TestGenericStaticBlock = TestGenericStaticBlock {
            desc: TestGenericStructDesc {
                flags: 0x0000_00d1, // Struct (17) | isUnique (0x40) | isGeneric (0x80)
                parent: 0,
                name: 0,
                access_fn: 0,
                fields: 0,
                num_fields: 3,
                field_offset_vector_offset: 3, // word 3 = +0x18
                instantiation_cache: 0,
                default_pattern: 0,
                num_params: 1,
                num_reqs: 0,
                num_key_args: 1,
                num_extra_args: 0,
                param_desc: 0x80,
            },
            pat: TestGenericValuePattern {
                instantiation_fn: 0,
                completion_fn: 0,
                pattern_flags: 0x4000_0000, // KIND_STRUCT << 21
                value_witnesses: 0,
            },
        };

        let desc_ptr: *const c_void = unsafe {
            let blk = &raw mut STATIC_GENERIC_BLOCK;
            let pat_addr = (&raw const (*blk).pat) as isize;
            let pat_slot = (&raw const (*blk).desc.default_pattern) as isize;
            (*blk).desc.default_pattern = (pat_addr - pat_slot) as i32;

            let inst_slot = (&raw const (*blk).pat.instantiation_fn) as isize;
            let comp_slot = (&raw const (*blk).pat.completion_fn) as isize;
            (*blk).pat.instantiation_fn = ((test_inst_fn as *const () as usize as isize) - inst_slot) as i32;
            (*blk).pat.completion_fn = ((test_comp_fn as *const () as usize as isize) - comp_slot) as i32;
            (&raw const (*blk).desc) as *const c_void
        };

        let bool_meta = metadata::swift_bool_metadata();
        let gargs_bool = [bool_meta];
        let resp = metadata::swift_getGenericMetadata(0, gargs_bool.as_ptr(), desc_ptr);
        assert!(!resp.value.is_null() && resp.state == 0);
        // Verify generic arg at +0x10 is Bool and field offset vector at +0x18 is [0, 16, 24] (NOT clobbered!)
        assert_eq!(unsafe { *((resp.value as *const usize).add(2)) }, bool_meta as usize);
        let fov = unsafe { std::slice::from_raw_parts((resp.value as *const u8).add(0x18) as *const u32, 3) };
        assert_eq!(fov, &[0, 16, 24]);
        #[cfg(target_arch = "x86_64")]
        {
            assert_eq!(COMPLETION_CALLS.load(Ordering::SeqCst), 1);
            assert_eq!(metadata::metadata_size(resp.value), 25); // 16 + 8 + 1 (Bool)
            assert_eq!(metadata::metadata_stride(resp.value), 32);
        }
        // Cached hit does not re-run completion
        let resp2 = metadata::swift_getGenericMetadata(0, gargs_bool.as_ptr(), desc_ptr);
        assert_eq!(resp.value, resp2.value);
        #[cfg(target_arch = "x86_64")]
        assert_eq!(COMPLETION_CALLS.load(Ordering::SeqCst), 1);

        // 4. Multi-arg (3-param) generic cache key distinguishes 3rd type argument
        let mut desc3 = TestGenericStructDesc {
            flags: 0x0000_00d1,
            parent: 0,
            name: 0,
            access_fn: 0,
            fields: 0,
            num_fields: 0,
            field_offset_vector_offset: 0,
            instantiation_cache: 0,
            default_pattern: 0,
            num_params: 3,
            num_reqs: 0,
            num_key_args: 3,
            num_extra_args: 0,
            param_desc: 0x80_80_80,
        };
        let int_meta = metadata::swift_int_metadata();
        let str_meta = stdlib::stdlib_types().t_string.meta;
        let args_a = [int_meta, str_meta, bool_meta];
        let args_b = [int_meta, str_meta, int_meta];
        let ga = metadata::swift_getGenericMetadata(0, args_a.as_ptr(), &mut desc3 as *mut _ as *const c_void);
        let gb = metadata::swift_getGenericMetadata(0, args_b.as_ptr(), &mut desc3 as *mut _ as *const c_void);
        assert_ne!(ga.value, gb.value, "3rd generic arg must not collide in cache");

        // 5. swift_getObjectType defensively handles invalid pointers and valid ObjC/Swift objects
        assert!(concurrency::swift_getObjectType(std::ptr::null()).is_null());
        assert!(concurrency::swift_getObjectType(0x1234usize as *const c_void).is_null());
        let ns = nsstring_from_str("TypeCheck");
        assert!(!concurrency::swift_getObjectType(ns).is_null());

        // 6. swift_getWitnessTable + swift_getAssociatedTypeWitness parse real TargetProtocolConformanceDescriptor
        //    + WitnessTablePattern (mirroring ChatGPT.framework Factory<T> conformance 0x58aab20 / 0x649a680)
        #[repr(C)]
        struct TestConformanceBlock {
            // TargetProtocolConformanceDescriptor (+0x00..+0x10)
            proto_rel: i32,
            type_ref_rel: i32,
            wt_pattern_rel: i32,
            flags: u32,
            // TargetGenericWitnessTable (+0x10..+0x1c)
            wt_size_words: u16,
            priv_and_req: u16,
            instantiator_rel: i32,
            priv_data_rel: i32,
            _pad: u32,
            // WitnessTablePattern (6 words)
            wt_pattern: [usize; 6],
        }
        #[repr(C, align(2))]
        struct AlignedBytes<const N: usize>([u8; N]);
        let assoc_yt = AlignedBytes(*b"yt\0");
        let assoc_x = AlignedBytes(*b"x\0");
        let fake_witness_fn = 0x0000_0000_04be_544cusize;
        let fake_witness_fn2 = 0x0000_0000_04be_595cusize;
        let mut cblk = Box::new(TestConformanceBlock {
            proto_rel: 0,
            type_ref_rel: 0,
            wt_pattern_rel: 0,
            flags: 0x0002_0000, // HasGenericWitnessTable
            wt_size_words: 6,
            priv_and_req: (1 << 1) | 0, // 1 private word
            instantiator_rel: 0,
            priv_data_rel: 0,
            _pad: 0,
            wt_pattern: [
                0,
                (assoc_yt.0.as_ptr() as usize) | 1,
                (assoc_x.0.as_ptr() as usize) | 1,
                fake_witness_fn,
                fake_witness_fn2,
                0xdead_beef,
            ],
        });
        let conf_ptr = (&*cblk as *const TestConformanceBlock) as usize;
        let pat_ptr = cblk.wt_pattern.as_ptr() as usize;
        cblk.wt_pattern_rel = (pat_ptr as isize - (conf_ptr + 8) as isize) as i32;
        cblk.wt_pattern[0] = conf_ptr;

        let conforming_meta = metadata::alloc_type_metadata(
            metadata::KIND_STRUCT,
            73,
            8,
            std::ptr::null(),
            int_meta as usize,
            0,
        );
        let wt = metadata::swift_getWitnessTable(
            conf_ptr as *const c_void,
            conforming_meta,
            std::ptr::null(),
        );
        assert!(!wt.is_null());
        // Witness table slots +0x18 and +0x20 MUST preserve real witness function pointers!
        assert_eq!(unsafe { *((wt as *const usize).add(3)) }, fake_witness_fn);
        assert_eq!(unsafe { *((wt as *const usize).add(4)) }, fake_witness_fn2);

        // Associated type 0 ("yt" -> Void) and associated type 1 ("x" -> generic arg0 = Int)
        // `req_base` is the requirements base descriptor (`TL`), one before the first.
        let req_table = [0u64; 4];
        let req_base = req_table.as_ptr() as *const c_void;
        let req0 = unsafe { (req_base as *const u8).add(8) as *const c_void };
        let req1 = unsafe { (req_base as *const u8).add(16) as *const c_void };
        let at0 = metadata::swift_getAssociatedTypeWitness(0, wt, conforming_meta, req_base, req0);
        let at1 = metadata::swift_getAssociatedTypeWitness(0, wt, conforming_meta, req_base, req1);
        assert_eq!(at0.value, metadata::lookup_known_mangled_type("yt").unwrap());
        assert_eq!(at1.value, int_meta);
        // Resolved associated types are cached back into mutable witness table slots
        assert_eq!(unsafe { *((wt as *const usize).add(2)) }, int_meta as usize);

        // 7. Symbolic protocol existential (`\x01<rel32>_p`) + swift_dynamicCast conformance check
        #[repr(C)]
        struct TestProtoExistentialBlock {
            proto_flags: u32,
            proto_parent: i32,
            proto_name: i32,
            num_req_sig: u32,
            num_req: u32,
            assoc_names: i32,
            mangled: [u8; 7],
        }
        let mut pblk = Box::new(TestProtoExistentialBlock {
            proto_flags: 0x0001_0043, // Protocol(3) | isUnique | ClassConstraint::Any(1<<16)
            proto_parent: 0,
            proto_name: 0,
            num_req_sig: 0,
            num_req: 1,
            assoc_names: 0,
            mangled: [0x01, 0, 0, 0, 0, b'_', b'p'],
        });
        let proto_addr = (&*pblk as *const TestProtoExistentialBlock) as isize;
        let rel_slot = unsafe { pblk.mangled.as_ptr().add(1) } as isize;
        let rel = (proto_addr - rel_slot) as i32;
        pblk.mangled[1..5].copy_from_slice(&rel.to_le_bytes());

        let exist_meta = metadata::swift_getTypeByMangledNameInContext(
            pblk.mangled.as_ptr(),
            7,
            std::ptr::null(),
            std::ptr::null(),
        );
        assert_eq!(metadata::metadata_kind(exist_meta), metadata::KIND_EXISTENTIAL);
        assert_eq!(metadata::metadata_size(exist_meta), 40); // 3 value + 1 type + 1 WT
        let einfo = metadata::lookup_existential_info(exist_meta).expect("existential info recorded");
        assert_eq!(einfo.class_constraint, 1);
        assert_eq!(einfo.protocols, vec![proto_addr as usize]);

        // Non-conforming type must return false (never succeeding with null dest[3])
        let mut src_val: u64 = 0x1234_5678_9abc_def0;
        let mut exist_buf = [0usize; 5];
        let failed = cast::swift_dynamicCast(
            exist_buf.as_mut_ptr() as *mut c_void,
            &mut src_val as *mut u64 as *mut c_void,
            conforming_meta,
            exist_meta,
            6,
        );
        assert!(!failed);

        // Once conformance is registered, cast succeeds and fills BOTH dest[3]=src_type AND dest[4]=WT
        let mock_wt = Box::into_raw(Box::new([0usize, 0x0000_1234_5678usize])) as *const c_void;
        metadata::register_protocol_conformance(conforming_meta, proto_addr as *const c_void, mock_wt);
        let ok = cast::swift_dynamicCast(
            exist_buf.as_mut_ptr() as *mut c_void,
            &mut src_val as *mut u64 as *mut c_void,
            conforming_meta,
            exist_meta,
            6,
        );
        assert!(ok);
        assert_eq!(exist_buf[3], conforming_meta as usize);
        assert_eq!(exist_buf[4], mock_wt as usize);

        // Unwrap opaque existential back into concrete `conforming_meta`
        let mut unboxed = [0u8; 80];
        let unboxed_ok = cast::swift_dynamicCast(
            unboxed.as_mut_ptr() as *mut c_void,
            exist_buf.as_mut_ptr() as *mut c_void,
            exist_meta,
            conforming_meta,
            0,
        );
        assert!(unboxed_ok);
        assert_eq!(unsafe { *(unboxed.as_ptr() as *const u64) }, 0x1234_5678_9abc_def0);
    }

    #[test]
    fn optional_vwt_delegates_copy_and_destroy_for_non_pod_payloads() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        static COPY_CALLS: AtomicUsize = AtomicUsize::new(0);
        static DESTROY_CALLS: AtomicUsize = AtomicUsize::new(0);

        #[repr(C)]
        struct MockFactoryOptions {
            word0: usize, // 1 == extra inhabitant (.none)
            scope: *mut heap::SwiftHeapObject,
            _rest: [u8; 65], // total size = 81, stride = 88 (matches ChatGPT FactoryOptions!)
        }

        extern "C" fn mock_copy(
            dst: *mut c_void,
            src: *mut c_void,
            _meta: *const c_void,
        ) -> *mut c_void {
            COPY_CALLS.fetch_add(1, Ordering::Relaxed);
            unsafe {
                std::ptr::copy_nonoverlapping(src as *const u8, dst as *mut u8, 81);
                let s = &*(dst as *const MockFactoryOptions);
                heap::swift_retain(s.scope);
            }
            dst
        }
        extern "C" fn mock_destroy(val: *mut c_void, _meta: *const c_void) {
            DESTROY_CALLS.fetch_add(1, Ordering::Relaxed);
            unsafe {
                let s = &*(val as *const MockFactoryOptions);
                heap::swift_release(s.scope);
            }
        }
        extern "C" fn mock_get_tag_sp(val: *const c_void, empty: u32, _meta: *const c_void) -> u32 {
            if empty > 0 && unsafe { *(val as *const usize) } == 1 {
                1
            } else {
                0
            }
        }
        extern "C" fn mock_store_tag_sp(
            val: *mut c_void,
            tag: u32,
            _empty: u32,
            _meta: *const c_void,
        ) {
            if tag == 1 {
                unsafe { *(val as *mut usize) = 1; }
            }
        }
        extern "C" fn mock_enum_tag(_val: *const c_void, _meta: *const c_void) -> u32 { 0 }
        extern "C" fn mock_noop(_val: *mut c_void, _meta: *const c_void) {}
        extern "C" fn mock_noop_tag(_val: *mut c_void, _tag: u32, _meta: *const c_void) {}

        let elem_vwt = Box::into_raw(Box::new(metadata::ValueWitnessTable {
            initialize_buffer_with_copy_of_buffer: mock_copy,
            destroy: mock_destroy,
            initialize_with_copy: mock_copy,
            assign_with_copy: mock_copy,
            initialize_with_take: mock_copy,
            assign_with_take: mock_copy,
            get_enum_tag_single_payload: mock_get_tag_sp,
            store_enum_tag_single_payload: mock_store_tag_sp,
            size: 81,
            stride: 88,
            flags: 0x0003_0007, // align=8 | IsNonPOD | IsNonInline
            extra_inhabitant_count: 0x7fff_fffe,
            get_enum_tag: mock_enum_tag,
            destructive_project_enum_data: mock_noop,
            destructive_inject_enum_tag: mock_noop_tag,
        }));
        let elem_meta = metadata::alloc_type_metadata_with_vwt(
            elem_vwt,
            metadata::KIND_STRUCT,
            std::ptr::null(),
            0,
            0,
        );

        let opt_meta = stdlib::ma_optional(0, elem_meta).value;
        assert_eq!(opt_meta, metadata::make_optional_metadata(elem_meta));
        assert_eq!(metadata::metadata_size(opt_meta), 81);
        assert_eq!(metadata::metadata_stride(opt_meta), 88);
        assert_eq!(metadata::metadata_extra_inhabitants(opt_meta), 0x7fff_fffd);
        let opt_vwt = metadata::metadata_vwt(opt_meta);
        assert!(!opt_vwt.is_null());
        assert_ne!(unsafe { (*opt_vwt).flags } & 0x0001_0000, 0, "must preserve IsNonPOD");
        assert_ne!(unsafe { (*opt_vwt).flags } & 0x0002_0000, 0, "must preserve IsNonInline");

        // Mirror ChatGPT 0x4bea7d0..0x4bea8f0: copy Optional<FactoryOptions> twice and destroy
        // each unwrapped copy via FactoryOptions.VWT.destroy; Scope must remain alive (RC == 1)!
        let scope = heap::swift_allocObject(metadata::swift_int_metadata(), 32, 7);
        assert_eq!(heap::swift_retainCount(scope), 1);

        let mut orig = MockFactoryOptions { word0: 0, scope, _rest: [0; 65] };
        let mut tmp = MockFactoryOptions { word0: 0, scope: std::ptr::null_mut(), _rest: [0; 65] };

        for _ in 0..2 {
            unsafe {
                ((*opt_vwt).initialize_with_copy)(
                    &mut tmp as *mut MockFactoryOptions as *mut c_void,
                    &mut orig as *mut MockFactoryOptions as *mut c_void,
                    opt_meta,
                );
            }
            assert_eq!(heap::swift_retainCount(scope), 2, "Optional copy must retain inner Scope");
            // Unwrap and destroy via element's real destroy witness (ChatGPT 0x4be3488)
            unsafe {
                ((*elem_vwt).destroy)(&mut tmp as *mut MockFactoryOptions as *mut c_void, elem_meta);
            }
            assert_eq!(heap::swift_retainCount(scope), 1, "Scope must stay alive with RC == 1");
        }
        assert_eq!(COPY_CALLS.load(Ordering::Relaxed), 2);
        assert_eq!(DESTROY_CALLS.load(Ordering::Relaxed), 2);

        // Copying `.none` (word0 == 1) must NOT invoke element copy or destroy!
        let mut none_src = MockFactoryOptions { word0: 1, scope: std::ptr::null_mut(), _rest: [0; 65] };
        let mut none_dst = MockFactoryOptions { word0: 0, scope: std::ptr::null_mut(), _rest: [0; 65] };
        unsafe {
            ((*opt_vwt).initialize_with_copy)(
                &mut none_dst as *mut MockFactoryOptions as *mut c_void,
                &mut none_src as *mut MockFactoryOptions as *mut c_void,
                opt_meta,
            );
            assert_eq!(none_dst.word0, 1);
            ((*opt_vwt).destroy)(&mut none_dst as *mut MockFactoryOptions as *mut c_void, opt_meta);
        }
        assert_eq!(COPY_CALLS.load(Ordering::Relaxed), 2);
        assert_eq!(DESTROY_CALLS.load(Ordering::Relaxed), 2);

        // Destroy original Optional<FactoryOptions> -> cleanly releases final Scope reference!
        unsafe {
            ((*opt_vwt).destroy)(&mut orig as *mut MockFactoryOptions as *mut c_void, opt_meta);
        }
        assert_eq!(DESTROY_CALLS.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn swift_get_object_type_prefers_raw_swift_cls_and_void_vwt_registered() {
        use obuntu_abi_objc::runtime::{
            class_createInstance, objc_allocateClassPair, objc_registerClassPair, ObjcClass,
        };

        // 1. Swift @objc class with `raw_swift_cls` populated (mirrors SketchModel MSPersistentAssetCollection)
        let mut fake_macho_swift_meta = [0usize; 24];
        let vwt_ptr = metadata::make_pod_vwt(8, 8);
        fake_macho_swift_meta[0] = vwt_ptr as usize;
        fake_macho_swift_meta[1] = metadata::KIND_CLASS;
        fake_macho_swift_meta[18] = 0x1234_5678_9abc_def0; // vtable slot at +0x88
        let raw_swift_ptr = unsafe { fake_macho_swift_meta.as_ptr().add(1) as usize };

        let ns_obj = obuntu_abi_objc::runtime::ns_object_class();
        let cname = std::ffi::CString::new("ObuntuSwiftVtableTestClass").unwrap();
        let cls = objc_allocateClassPair(ns_obj, cname.as_ptr(), 0);
        assert!(!cls.is_null());
        objc_registerClassPair(cls);
        unsafe {
            (*(cls as *mut ObjcClass)).raw_swift_cls = raw_swift_ptr;
        }
        let inst = class_createInstance(cls, 0);
        assert!(!inst.is_null());

        let got = concurrency::swift_getObjectType(inst);
        assert_eq!(got as usize, raw_swift_ptr, "must return raw_swift_cls for Swift vtable dispatch");
        assert_eq!(unsafe { *((got as *const u8).add(0x88) as *const usize) }, 0x1234_5678_9abc_def0);

        let mut inst_slot = inst;
        let dyn_t = cast::swift_getDynamicType(
            &mut inst_slot as *mut *mut c_void as *const c_void,
            cls as *const c_void,
            false,
        );
        assert_eq!(dyn_t as usize, raw_swift_ptr);

        // 2. Verify `_$sytWV` (Void VWT), `_$sytN`, `_$syycWV`, `_$sBomWV`, `_$syXlN`, `_$ss5NeverO*`
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        for req in [
            "_$sytWV",
            "_$sytN",
            "_$syycWV",
            "_$sBomWV",
            "_$syXlN",
            "_$ss5NeverON",
            "_$ss5NeverOMn",
            "_$ss5NeverOWV",
            "_$ss5NeverOs5ErrorsWP",
            "_$ss5NeverOSHsWP",
        ] {
            assert!(syms.contains_key(req), "missing stdlib symbol: {req}");
            assert_ne!(syms[req], 0);
        }

        // Full-metadata symbols: the word at the symbol is the VWT, the metadata follows it.
        for (full, wv) in [("_$sytN", "_$sytWV"), ("_$syXlN", "_$syXlWV"), ("_$sypN", "_$sypWV")] {
            let vwt_slot = unsafe { *(syms[full] as *const usize) };
            assert_eq!(vwt_slot, syms[wv], "{full} must address the full metadata record");
        }

        let void_vwt = syms["_$sytWV"] as *const metadata::ValueWitnessTable;
        unsafe {
            assert_eq!((*void_vwt).size, 0);
            assert_eq!((*void_vwt).stride, 1);
            assert_eq!((*void_vwt).flags & 0xff, 0);
        }
        let fn_vwt = syms["_$syycWV"] as *const metadata::ValueWitnessTable;
        unsafe {
            assert_eq!((*fn_vwt).size, 16);
            assert_eq!((*fn_vwt).stride, 16);
        }
        let meta_vwt = syms["_$sBomWV"] as *const metadata::ValueWitnessTable;
        unsafe {
            assert_eq!((*meta_vwt).size, 8);
            assert_eq!((*meta_vwt).extra_inhabitant_count, 0x7fff_ffff);
        }
    }

    #[test]
    fn ns_localized_string_and_singleton_metadata_completion_work() {
        // 1. NSLocalizedString (9-arg x86_64 C/Swift ABI) & String(localized:) registration
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        for req in [
            "_$s10Foundation17NSLocalizedString_9tableName6bundle5value7commentS2S_SSSgSo8NSBundleCS2StF",
            "_$sSS10FoundationE9localized5table6bundle6locale7commentS2SAAE17LocalizationValueV_SSSgSo8NSBundleCSgAA6LocaleVs12StaticStringVSgtcfC",
            "_$sSS10FoundationE9localized12defaultValue5table6bundle6locale7commentSSs12StaticStringV_SSAAE012LocalizationD0VSSSgSo8NSBundleCSgAA6LocaleVAISgtcfC",
        ] {
            assert!(syms.contains_key(req), "missing localization symbol: {req}");
            assert_ne!(syms[req], 0);
        }

        let key = stdlib::SwiftString::from_bytes(b"Document.Untitled");
        let empty = stdlib::SwiftString::from_bytes(b"");
        let fallback_val = stdlib::SwiftString::from_bytes(b"Untitled");
        let comment = stdlib::SwiftString::from_bytes(b"Default document title");

        let r_key = foundation_overlay::swift_foundation_ns_localized_string(
            key.count_and_flags,
            key.object,
            0,
            0,
            std::ptr::null_mut(),
            empty.count_and_flags,
            empty.object,
            comment.count_and_flags,
            comment.object,
        );
        assert_eq!(r_key.to_utf8_string(), "Document.Untitled");

        let r_val = foundation_overlay::swift_foundation_ns_localized_string(
            key.count_and_flags,
            key.object,
            0,
            0,
            std::ptr::null_mut(),
            fallback_val.count_and_flags,
            fallback_val.object,
            comment.count_and_flags,
            comment.object,
        );
        assert_eq!(r_val.to_utf8_string(), "Untitled");

        // 2. swift_getEnumTagSinglePayloadGeneric on NULL pointer with empty_cases > 0 returns 1 (.none)
        assert_eq!(
            metadata::swift_getEnumTagSinglePayloadGeneric(
                std::ptr::null(),
                1,
                metadata::swift_int_metadata(),
                None,
            ),
            1
        );

        // 3. swift_getSingletonMetadata runs CompletionFunction (mirrors ChatGPT StatsigServiceUser)
        extern "C" fn custom_destroy(_v: *mut c_void, _m: *const c_void) {}
        extern "C" fn custom_copy(d: *mut c_void, _s: *mut c_void, _m: *const c_void) -> *mut c_void { d }
        extern "C" fn custom_get_tag(_v: *const c_void, _e: u32, _m: *const c_void) -> u32 { 0 }
        extern "C" fn custom_store_tag(_v: *mut c_void, _t: u32, _e: u32, _m: *const c_void) {}
        extern "C" fn custom_enum_tag(_v: *const c_void, _m: *const c_void) -> u32 { 0 }
        extern "C" fn custom_noop(_v: *mut c_void, _m: *const c_void) {}
        extern "C" fn custom_noop_tag(_v: *mut c_void, _t: u32, _m: *const c_void) {}

        extern "C" fn singleton_completion_fn(
            meta: *mut c_void,
            _ctx: *mut c_void,
            desc: *const c_void,
        ) -> metadata::MetadataResponse {
            // While it is not finished nobody finds it where apps look, and one that needs itself
            // is told so.
            let cell = unsafe { (desc as *const u8).offset(0x1c + *((desc as *const u8).add(0x1c) as *const i32) as isize) } as *const std::sync::atomic::AtomicUsize;
            assert_eq!(unsafe { &*cell }.load(std::sync::atomic::Ordering::SeqCst), 0);
            assert_eq!(metadata::swift_getSingletonMetadata(0, desc).state, unfinished::ABSTRACT);
            // The others are given time to come here too early.
            std::thread::sleep(std::time::Duration::from_millis(50));
            let f0 = metadata::TypeLayout { size: 16, stride: 16, flags: 7, extra_inhabitant_count: 0 };
            let f1 = metadata::TypeLayout { size: 280, stride: 280, flags: 7, extra_inhabitant_count: 0 };
            let f2 = metadata::TypeLayout { size: 9, stride: 16, flags: 7, extra_inhabitant_count: 0 };
            let fields = [
                &f0 as *const metadata::TypeLayout as *const c_void,
                &f1 as *const metadata::TypeLayout as *const c_void,
                &f2 as *const metadata::TypeLayout as *const c_void,
            ];
            let offsets_out = unsafe { (meta as *mut u8).add(0x10) as *mut u32 };
            metadata::swift_initStructMetadata(meta, 0, 3, fields.as_ptr(), offsets_out);
            metadata::MetadataResponse { value: std::ptr::null(), state: 0 }
        }

        #[repr(C, align(8))]
        struct MockSingletonBundle {
            // Struct descriptor (0x1c bytes) + TargetSingletonMetadataInitialization (0x0c bytes)
            desc_words: [u32; 10],
            cache_slot: usize,
            incomplete_vwt: metadata::ValueWitnessTable,
            meta_vwt_ptr: usize,
            meta_words: [usize; 8],
        }

        static mut MOCK_BUNDLE: MockSingletonBundle = MockSingletonBundle {
            desc_words: [0; 10],
            cache_slot: 0,
            incomplete_vwt: metadata::ValueWitnessTable {
                initialize_buffer_with_copy_of_buffer: custom_copy,
                destroy: custom_destroy,
                initialize_with_copy: custom_copy,
                assign_with_copy: custom_copy,
                initialize_with_take: custom_copy,
                assign_with_take: custom_copy,
                get_enum_tag_single_payload: custom_get_tag,
                store_enum_tag_single_payload: custom_store_tag,
                size: 0,
                stride: 0,
                flags: 0x0041_0000, // Incomplete | IsNonPOD
                extra_inhabitant_count: 0,
                get_enum_tag: custom_enum_tag,
                destructive_project_enum_data: custom_noop,
                destructive_inject_enum_tag: custom_noop_tag,
            },
            meta_vwt_ptr: 0,
            meta_words: [0; 8],
        };

        let bundle = std::ptr::addr_of_mut!(MOCK_BUNDLE);

        let desc_ptr = unsafe {
            let b = &mut *bundle;
            b.meta_vwt_ptr = &b.incomplete_vwt as *const metadata::ValueWitnessTable as usize;
            b.meta_words[0] = metadata::KIND_STRUCT;
            let desc_addr = b.desc_words.as_ptr() as usize;
            let cache_addr = &b.cache_slot as *const usize as usize;
            let meta_addr = b.meta_words.as_ptr() as usize;
            let comp_addr = singleton_completion_fn as *const () as usize;

            b.desc_words[0] = 0x0001_0051; // kind=17 Struct, init_kind=1 (DirectUnique singleton)
            b.desc_words[5] = 3; // num_fields
            b.desc_words[6] = 2; // field_offset_vector_offset
            b.desc_words[7] = (cache_addr as isize - (desc_addr + 0x1c) as isize) as i32 as u32;
            b.desc_words[8] = (meta_addr as isize - (desc_addr + 0x20) as isize) as i32 as u32;
            b.desc_words[9] = (comp_addr as isize - (desc_addr + 0x24) as isize) as i32 as u32;
            desc_addr as *const c_void
        };

        let at = desc_ptr as usize;
        let sizes: Vec<(usize, usize)> = std::thread::scope(|s| {
            let all: Vec<_> = (0..8).map(|_| s.spawn(move || {
                let r = metadata::swift_getSingletonMetadata(0, at as *const c_void);
                (metadata::metadata_size(r.value), r.state)
            })).collect();
            all.into_iter().map(|t| t.join().unwrap()).collect()
        });
        assert_eq!(sizes, [(305, 0); 8]);
        let resp = metadata::swift_getSingletonMetadata(0, desc_ptr);
        assert!(!resp.value.is_null());
        assert_eq!(metadata::metadata_size(resp.value), 305);
        assert_eq!(metadata::metadata_stride(resp.value), 312);
        let new_vwt = metadata::metadata_vwt(resp.value);
        unsafe {
            assert_eq!((*new_vwt).flags & 0x0040_0000, 0, "Incomplete flag must be cleared");
            assert_ne!((*new_vwt).flags & 0x0001_0000, 0, "IsNonPOD flag must be preserved");
            assert_ne!((*new_vwt).flags & 0x0002_0000, 0, "IsNonInline must be set for 305B struct");
            assert_eq!((*new_vwt).destroy as usize, custom_destroy as *const () as usize, "real destroy witness must be preserved");
            assert_eq!((*new_vwt).initialize_with_copy as usize, custom_copy as *const () as usize, "real copy witness must be preserved");
            let offs = (resp.value as *const u8).add(0x10) as *const u32;
            assert_eq!([*offs, *offs.add(1), *offs.add(2)], [0, 16, 296]);
        }
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn swift_update_class_metadata2_completes_superclass_and_updates_ro_ivars_and_uuid_sret() {
        #[repr(C)]
        struct MockTypeLayout {
            size: usize,
            stride: usize,
            flags: u32,
            xi: u32,
        }
        #[repr(C)]
        struct MockIvarList {
            entsize: u32,
            count: u32,
            offset_ptr: usize,
            name: usize,
            type_enc: usize,
            align_raw: u32,
            size: u32,
        }
        #[repr(C)]
        struct MockClassRo {
            flags: u32,
            instance_start: u32,
            instance_size: u32,
            reserved: u32,
            ivar_layout: usize,
            name: usize,
            base_methods: usize,
            base_protocols: usize,
            ivars: usize,
            weak_ivar_layout: usize,
            base_properties: usize,
        }
        #[repr(C, align(8))]
        struct MockResilientHierarchy {
            // Base class descriptor (0x2c bytes) + TargetSingletonMetadataInitialization (0x0c bytes)
            base_desc: [u32; 14],
            base_cache: usize,
            base_meta: [usize; 16], // +0x20 data_bits, +0x30 inst_size/align, +0x40 desc, +0x50 field_offsets
            base_ro: MockClassRo,
            base_ivars: MockIvarList,
            base_ivar_global: usize, // simulates __DATA,__common direct field offset global (pre-slid to bogus 8!)

            sub_meta: [usize; 16],
            sub_ro: MockClassRo,
            sub_ivars: MockIvarList,
            sub_ivar_global: usize, // simulates __DATA,__common direct field offset global (pre-slid to bogus 8!)
        }

        extern "C" fn base_completion_fn(meta: *mut c_void, _ctx: *mut c_void, _desc: *const c_void) -> usize {
            let uuid_layout = MockTypeLayout { size: 16, stride: 16, flags: 7, xi: 0 };
            let fields = [&uuid_layout as *const MockTypeLayout as *const c_void];
            let offsets_out = unsafe { (meta as *mut u8).add(0x50) as *mut usize };
            let _ = metadata::swift_updateClassMetadata2(meta, 0x100, 1, fields.as_ptr(), offsets_out);
            0
        }

        static mut HIER: MockResilientHierarchy = MockResilientHierarchy {
            base_desc: [0; 14],
            base_cache: 0,
            base_meta: [0; 16],
            base_ro: MockClassRo {
                flags: 0xc0,
                instance_start: 16,
                instance_size: 16,
                reserved: 0,
                ivar_layout: 0,
                name: 0,
                base_methods: 0,
                base_protocols: 0,
                ivars: 0,
                weak_ivar_layout: 0,
                base_properties: 0,
            },
            base_ivars: MockIvarList {
                entsize: 32,
                count: 1,
                offset_ptr: 0,
                name: 0,
                type_enc: 0,
                align_raw: 0,
                size: 0,
            },
            base_ivar_global: 8, // bogus pre-slid offset
            sub_meta: [0; 16],
            sub_ro: MockClassRo {
                flags: 0xc0,
                instance_start: 16,
                instance_size: 24,
                reserved: 0,
                ivar_layout: 0,
                name: 0,
                base_methods: 0,
                base_protocols: 0,
                ivars: 0,
                weak_ivar_layout: 0,
                base_properties: 0,
            },
            sub_ivars: MockIvarList {
                entsize: 32,
                count: 1,
                offset_ptr: 0,
                name: 0,
                type_enc: 0,
                align_raw: 3,
                size: 8,
            },
            sub_ivar_global: 8, // bogus pre-slid offset
        };

        let (base_meta_ptr, sub_meta_ptr) = unsafe {
            let h = &mut *std::ptr::addr_of_mut!(HIER);
            h.base_ivars.offset_ptr = &mut h.base_ivar_global as *mut usize as usize;
            h.base_ro.ivars = &h.base_ivars as *const MockIvarList as usize;
            h.sub_ivars.offset_ptr = &mut h.sub_ivar_global as *mut usize as usize;
            h.sub_ro.ivars = &h.sub_ivars as *const MockIvarList as usize;

            let desc_addr = h.base_desc.as_ptr() as usize;
            let cache_addr = &h.base_cache as *const usize as usize;
            let base_meta_addr = h.base_meta.as_ptr() as usize;
            let comp_addr = base_completion_fn as *const () as usize;

            // Class descriptor: kind=16 (Class), init_kind=1 (DirectUnique singleton)
            h.base_desc[0] = 0x8001_0050;
            h.base_desc[11] = (cache_addr as isize - (desc_addr + 0x2c) as isize) as i32 as u32;
            h.base_desc[12] = (base_meta_addr as isize - (desc_addr + 0x30) as isize) as i32 as u32;
            h.base_desc[13] = (comp_addr as isize - (desc_addr + 0x34) as isize) as i32 as u32;

            // Base class metadata: Swift data_bits | 2, inst_size=0 (uninitialized!), descriptor at +0x40
            h.base_meta[4] = (&h.base_ro as *const MockClassRo as usize) | 2;
            h.base_meta[6] = 0; // +0x30 inst_size = 0 (uninitialized)
            h.base_meta[8] = desc_addr; // +0x40 descriptor

            // Subclass metadata: superclass = base_meta, Swift data_bits | 2, inst_size=0
            h.sub_meta[1] = base_meta_addr; // +0x08 superclass
            h.sub_meta[4] = (&h.sub_ro as *const MockClassRo as usize) | 2;
            h.sub_meta[6] = 0;

            (
                h.base_meta.as_mut_ptr() as *mut c_void,
                h.sub_meta.as_mut_ptr() as *mut c_void,
            )
        };

        // Lay out subclass BEFORE base class has ever been initialized (mirrors Scope.Singleton -> Scope!)
        let ptr_layout = MockTypeLayout { size: 8, stride: 8, flags: 7, xi: 0 };
        let sub_fields = [&ptr_layout as *const MockTypeLayout as *const c_void];
        let sub_offsets_out = unsafe { (sub_meta_ptr as *mut u8).add(0x78) as *mut usize };
        let dep = metadata::swift_updateClassMetadata2(
            sub_meta_ptr,
            0x100,
            1,
            sub_fields.as_ptr(),
            sub_offsets_out,
        );
        assert!(dep.value.is_null() && dep.state == 0);

        unsafe {
            let h = &*std::ptr::addr_of!(HIER);
            let base_sz = *((base_meta_ptr as *const u8).add(0x30) as *const u32);
            let sub_sz = *((sub_meta_ptr as *const u8).add(0x30) as *const u32);
            assert_eq!(base_sz, 32, "base class (16B header + 16B UUID) must be 32B");
            assert_eq!(h.base_ivar_global, 16, "base ro ivar offset global must be updated from 8 -> 16");
            assert_eq!(sub_sz, 40, "subclass (32B base + 8B cache ptr) must be 40B");
            assert_eq!(h.sub_ivar_global, 32, "subclass ro ivar offset global must be updated from 8 -> 32");
            assert_eq!(*sub_offsets_out, 32, "subclass metadata field offset vector must be 32");
        }

        // Also verify resilient UUID.init() writes 16-byte v4 UUID via indirect sret (`rax`/`x8`)
        // and UUID.uuidString reads from `r13`/`x20` (`self_`).
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        let mut uuid_buf = [0u8; 16];
        swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation4UUIDVACycfC"],
            0,
            uuid_buf.as_mut_ptr() as u64,
            0,
            0,
            0,
        );
        assert_eq!(uuid_buf[6] >> 4, 4, "UUID version 4 must be written to indirect sret");
        assert_eq!(uuid_buf[8] >> 6, 2, "UUID RFC 4122 variant must be written to indirect sret");
        let (r0, r1) = swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation4UUIDV10uuidStringSSvg"],
            uuid_buf.as_ptr() as u64,
            0,
            0,
            0,
            0,
        );
        let ustr = stdlib::SwiftString { count_and_flags: r0, object: r1 }.to_utf8_string();
        assert_eq!(ustr.len(), 36);
        assert_eq!(
            foundation_overlay::SwiftUUID::parse_canonical(&ustr).map(|u| u.bytes),
            Some(uuid_buf),
        );
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn foundation_data_storage_inline_slice_and_string_bytes_encoding_work() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        // 1. Exact ChatGPT.framework 0x175b2c..0x175b68 path:
        //    __DataStorageCMa -> read +0x30/+0x34 -> swift_allocObject -> init(bytes:length:) -> InlineSlice
        let ma_fn: extern "C" fn(usize) -> metadata::MetadataResponse =
            unsafe { std::mem::transmute(syms["_$s10Foundation13__DataStorageCMa"]) };
        let resp = ma_fn(0);
        assert!(!resp.value.is_null());
        let (inst_size, align_mask) = unsafe {
            let base = resp.value as *const u8;
            (
                *(base.add(0x30) as *const u32) as usize,
                *(base.add(0x34) as *const u16) as usize,
            )
        };
        assert_eq!(inst_size, std::mem::size_of::<data_overlay::SwiftDataStorage>());
        assert_eq!(align_mask, 7);

        let raw_obj = heap::swift_allocObject(resp.value, inst_size, align_mask);
        let mut machine = [0u8; 256];
        machine[..5].copy_from_slice(b"arm64");
        let (inited, _) = swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation13__DataStorageC5bytes6lengthACSVSg_Sitcfc"],
            raw_obj as u64,
            0,
            machine.as_ptr() as u64,
            256,
            0,
        );
        assert_eq!(inited, raw_obj as u64);

        // Verify _bytes / _length / _offset getters
        let (bptr, _) = swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation13__DataStorageC6_bytesSvSgvg"],
            inited, 0, 0, 0, 0,
        );
        let (blen, _) = swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation13__DataStorageC7_lengthSivg"],
            inited, 0, 0, 0, 0,
        );
        assert_ne!(bptr, 0);
        assert_eq!(blen, 256);

        // Build exact Darwin InlineSlice Data (tag=1, w0 = 256 << 32, w1 = (1 << 62) | storage)
        let data = data_overlay::SwiftData {
            w0: 256u64 << 32,
            w1: (1u64 << 62) | inited,
        };
        assert_eq!(data.len(), 256);
        assert_eq!(&data.to_vec()[..5], b"arm64");

        // 2. Exact ChatGPT.framework 0x490c454..0x490c47c path:
        //    String.Encoding.ascii (sret) -> String(bytes: Data, encoding: .ascii)
        let mut enc_slot: u64 = 0;
        swiftcc::test_invoke_swiftcc(
            syms["_$sSS10FoundationE8EncodingV5asciiACvgZ"],
            0,
            &mut enc_slot as *mut u64 as u64,
            0,
            0,
            0,
        );
        assert_eq!(enc_slot, 1);

        let (s0, s1) = swiftcc::test_invoke_swiftcc(
            syms["_$sSS10FoundationE5bytes8encodingSSSgxh_SSAAE8EncodingVtcSTRzs5UInt8V7ElementRtzlufC"],
            0,
            0,
            &data as *const data_overlay::SwiftData as u64,
            &enc_slot as *const u64 as u64,
            foundation_overlay::foundation_types().t_data.meta as u64,
        );
        assert_ne!(s1, 0, "String(bytes:encoding:.ascii) must succeed");
        let decoded = stdlib::SwiftString { count_and_flags: s0, object: s1 }.to_utf8_string();
        assert_eq!(decoded.len(), 256);
        assert!(decoded.starts_with("arm64\0"));

        // 3. Base64 encode/decode round-trip on Data > 14 bytes (InlineSlice)
        let payload = b"Hello Apple Silicon ChatGPT Foundation Data!";
        let d2 = data_overlay::SwiftData::from_bytes(payload);
        assert_eq!(d2.w1 >> 62, 1);
        let (b0, b1) = swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation4DataV19base64EncodedString7optionsSSSo27NSDataBase64EncodingOptionsV_tF"],
            0, 0, 0, d2.w0, d2.w1,
        );
        let b64 = stdlib::SwiftString { count_and_flags: b0, object: b1 }.to_utf8_string();
        assert_eq!(b64, "SGVsbG8gQXBwbGUgU2lsaWNvbiBDaGF0R1BUIEZvdW5kYXRpb24gRGF0YSE=");
        let (r0, r1) = swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation4DataV13base64Encoded7optionsACSgSSh_So27NSDataBase64DecodingOptionsVtcfC"],
            0, 0, b0, b1, 0,
        );
        assert_eq!(data_overlay::SwiftData { w0: r0, w1: r1 }.to_vec(), payload);

        // Releasing guest InlineSlice storage via swift_release must succeed cleanly
        heap::swift_release(inited as *mut heap::SwiftHeapObject);
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn foundation_locale_preferred_languages_resilient_abi_and_stdlib_witness_tables_work() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        // 1. Locale.preferredLanguages returns a real SwiftArrayStorage<String> (count >= 1 at +0x10)
        let (arr_ptr, _) = swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation6LocaleV18preferredLanguagesSaySSGvgZ"],
            0, 0, 0, 0, 0,
        );
        assert!(arr_ptr >= 0x1000, "Locale.preferredLanguages must be non-null");
        let count = unsafe { *((arr_ptr + 0x10) as *const usize) };
        assert!(count >= 1);
        let first = unsafe { *((arr_ptr + 0x20) as *const stdlib::SwiftString) }.to_utf8_string();
        assert!(!first.is_empty());

        // 2. Resilient Locale.current (writes to indirect sret) -> Locale.identifier (reads from swiftself)
        let mut locale_slot: u64 = 0;
        swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation6LocaleV7currentACvgZ"],
            0,
            &mut locale_slot as *mut u64 as u64,
            0,
            0,
            0,
        );
        assert_ne!(locale_slot, 0, "Locale.current must populate indirect sret");
        let (id0, id1) = swiftcc::test_invoke_swiftcc(
            syms["_$s10Foundation6LocaleV10identifierSSvg"],
            &locale_slot as *const u64 as u64,
            0,
            0,
            0,
            0,
        );
        let ident = stdlib::SwiftString { count_and_flags: id0, object: id1 }.to_utf8_string();
        assert!(!ident.is_empty());

        // 3. Stdlib witness tables (*sWP) including _$sSis23CustomStringConvertiblesWP
        let int_csc_wt = syms["_$sSis23CustomStringConvertiblesWP"];
        assert_ne!(int_csc_wt, 0);
        assert_ne!(syms["_$sSiSHsWP"], 0);
        assert_ne!(syms["_$sSSSHsWP"], 0);
        assert_ne!(syms["_$sSbSQsWP"], 0);
        assert_ne!(syms["_$sSdSLsWP"], 0);
        assert_ne!(syms["_$ss5Int32Vs23CustomStringConvertiblesWP"], 0);

        let val: i64 = 15;
        let (d0, d1) = swiftcc::test_invoke_swiftcc(
            syms["_$ss23CustomStringConvertibleP11descriptionSSvgTj"],
            &val as *const i64 as u64,
            0,
            stdlib::stdlib_types().t_int.meta as u64,
            int_csc_wt as u64,
            0,
        );
        let desc = stdlib::SwiftString { count_and_flags: d0, object: d1 }.to_utf8_string();
        assert_eq!(desc, "15");
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn tipkit_overlay_symbols_and_throwing_configure_work() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        for sym in [
            "_$s6TipKit0A0Mp",
            "_$s6TipKit0A0Ps12IdentifiableTb",
            "_$s6TipKit04MiniA9ViewStyleVMa",
            "_$s6TipKit04MiniA9ViewStyleVAA0adE0AAMc",
            "_$s6TipKit0A6NSViewCMa",
            "_$s6TipKit0A9NSPopoverCMa",
            "_$s6TipKit4TipsO13EmptyDonationVMn",
            "_$s6TipKit4TipsO15MaxDisplayCountVMa",
            "_$s6TipKit4TipsO15MaxDisplayCountVMn",
            "_$s6TipKit4TipsO15MaxDisplayCountVAA0A6OptionAAWP",
            "_$s6TipKit4TipsO18InvalidationReasonOMa",
            "_$s6TipKit4TipsO18InvalidationReasonO15actionPerformedyA2EmFWC",
            "_$s6TipKit4TipsO19ConfigurationOptionV16DisplayFrequencyVMa",
            "_$s6TipKit4TipsO19ConfigurationOptionV16DisplayFrequencyV6hourlyAGvgZ",
            "_$s6TipKit4TipsO19ConfigurationOptionVMa",
            "_$s6TipKit4TipsO19ConfigurationOptionVMn",
            "_$s6TipKit4TipsO19ConfigurationOptionV16displayFrequencyyA2E07DisplayG0VFZ",
            "_$s6TipKit4TipsO23IgnoresDisplayFrequencyVMa",
            "_$s6TipKit4TipsO23IgnoresDisplayFrequencyVMn",
            "_$s6TipKit4TipsO23IgnoresDisplayFrequencyVAA0A6OptionAAWP",
            "_$s6TipKit4TipsO4RuleVMa",
            "_$s6TipKit4TipsO5EventVMn",
            "_$s6TipKit4TipsO6ActionVMa",
            "_$s6TipKit4TipsO6ActionVMn",
            "_$s6TipKit4TipsO6StatusOMa",
            "_$s6TipKit4TipsO6StatusOMn",
            "_$s6TipKit4TipsO6StatusO11invalidatedyAeC18InvalidationReasonOcAEmFWC",
            "_$s6TipKit4TipsO6StatusO7pendingyA2EmFWC",
            "_$s6TipKit4TipsO6StatusO9availableyA2EmFWC",
            "_$s6TipKit4TipsO9ParameterVMn",
            "_$s6TipKit4TipsO9configureyySayAC19ConfigurationOptionVGKFZ",
            "_$s6TipKit4TipsO14resetDatastoreyyKFZ",
            "_$s6TipKit0A0PAAE13shouldDisplaySbvg",
            "_$s6TipKit0A0PAAE5rulesSayAA4TipsO4RuleVGvg",
            "_$s6TipKit0A0PAAE7actionsSayAA4TipsO6ActionVGvg",
            "_$s6TipKit4TipsO14OptionsBuilderV15buildExpressionyQrxAA0A6OptionRzlFZQOMQ",
            "_$s6TipKit4TipsO14OptionsBuilderV17buildPartialBlock5firstQrx_tAA0A6OptionRzlFZQOMQ",
            "_$s6TipKit4TipsO14OptionsBuilderV17buildPartialBlock11accumulated4nextQrx_q_tAA0A6OptionRzAaIR_r0_lFZQOMQ",
        ] {
            assert!(syms.contains_key(sym), "missing TipKit symbol: {sym}");
            assert_ne!(syms[sym], 0, "null TipKit symbol: {sym}");
        }

        // DisplayFrequency.hourly writes into indirect sret
        let mut freq_slot: u64 = 0;
        swiftcc::test_invoke_swiftcc(
            syms["_$s6TipKit4TipsO19ConfigurationOptionV16DisplayFrequencyV6hourlyAGvgZ"],
            0,
            &mut freq_slot as *mut u64 as u64,
            0,
            0,
            0,
        );
        assert_eq!(freq_slot, 3600);

        // ConfigurationOption.displayFrequency(_:) forwards into sret
        let mut opt_slot: u64 = 0;
        swiftcc::test_invoke_swiftcc(
            syms["_$s6TipKit4TipsO19ConfigurationOptionV16displayFrequencyyA2E07DisplayG0VFZ"],
            0,
            &mut opt_slot as *mut u64 as u64,
            &freq_slot as *const u64 as u64,
            0,
            0,
        );
        assert_eq!(opt_slot, 3600);

        // Tips.configure(_:) succeeds without throwing
        swiftcc::test_invoke_swiftcc(
            syms["_$s6TipKit4TipsO9configureyySayAC19ConfigurationOptionVGKFZ"],
            0,
            0,
            stdlib::empty_array_storage_ptr() as u64,
            0,
            0,
        );

        // Tip.shouldDisplay returns false, Tip.rules returns empty array storage
        let (should_disp, _) = swiftcc::test_invoke_swiftcc(
            syms["_$s6TipKit0A0PAAE13shouldDisplaySbvg"],
            0, 0, 0, 0, 0,
        );
        assert_eq!(should_disp, 0);
        let (rules, _) = swiftcc::test_invoke_swiftcc(
            syms["_$s6TipKit0A0PAAE5rulesSayAA4TipsO4RuleVGvg"],
            0, 0, 0, 0, 0,
        );
        assert_eq!(rules, stdlib::empty_array_storage_ptr() as u64);
    }

    #[test]
    fn existential_vwt_optional_layout_and_dynamic_cast_work() {
        // 1. Opaque existential `any P` (1 protocol) must be 40B with extra_inhabitant_count = 0x7fffffff
        //    so `Optional<any P>` is ALSO 40B (not 41B!), with `.none` encoded at +24 (`type_meta == 0`).
        let proto = metadata::alloc_protocol_descriptor("TestAnyFactory", 1);
        let protos = [proto as *const c_void];
        let ex_meta = metadata::swift_getExistentialTypeMetadata(1, std::ptr::null(), 1, protos.as_ptr());
        assert_eq!(metadata::metadata_size(ex_meta), 40);
        assert_eq!(metadata::metadata_extra_inhabitants(ex_meta), 0x7fff_ffff);

        let opt_ex_meta = metadata::make_optional_metadata(ex_meta);
        assert_eq!(
            metadata::metadata_size(opt_ex_meta),
            40,
            "Optional<any P> must reuse +24 type_meta extra inhabitant and stay 40 bytes"
        );

        // 2. A `.some` existential whose payload word 0 happens to be 0 MUST NOT be mistaken for `.none`!
        let typed_meta = metadata::alloc_type_metadata(metadata::KIND_STRUCT, 24, 8, std::ptr::null(), 0, 0);
        let mut src_ex: [usize; 5] = [0, 0x1111, 0x2222, typed_meta as usize, 0xdead_beef];
        let mut dst_ex: [usize; 5] = [0; 5];
        let opt_vwt = metadata::metadata_vwt(opt_ex_meta);
        unsafe {
            assert_eq!(
                ((*opt_vwt).get_enum_tag)(src_ex.as_ptr() as *const c_void, opt_ex_meta),
                0
            );
            ((*opt_vwt).initialize_with_copy)(
                dst_ex.as_mut_ptr() as *mut c_void,
                src_ex.as_mut_ptr() as *mut c_void,
                opt_ex_meta,
            );
        }
        assert_eq!(dst_ex[3], typed_meta as usize, "existential type_meta at +24 must be preserved");
        assert_eq!(dst_ex[4], 0xdead_beef, "existential witness table at +32 must be preserved");

        // 3. `swift_dynamicCast` from `Optional<any P>` -> concrete `TypedFactory` struct unwraps BOTH Optional & Existential!
        let mut out_struct: [usize; 3] = [0; 3];
        let ok = cast::swift_dynamicCast(
            out_struct.as_mut_ptr() as *mut c_void,
            src_ex.as_mut_ptr() as *mut c_void,
            opt_ex_meta,
            typed_meta,
            6, // TakeOnSuccess | DestroyOnFailure
        );
        assert!(ok, "cast Optional<any P> -> concrete struct must succeed");
        assert_eq!(out_struct, [0, 0x1111, 0x2222]);

        // 4. `swift_dynamicCast` from `.none` `Optional<any P>` (`type_meta == 0`) -> concrete struct returns false!
        let mut none_ex: [usize; 5] = [0x1234, 0, 0, 0, 0];
        let mut out2: [usize; 3] = [0; 3];
        let ok_none = cast::swift_dynamicCast(
            out2.as_mut_ptr() as *mut c_void,
            none_ex.as_mut_ptr() as *mut c_void,
            opt_ex_meta,
            typed_meta,
            6,
        );
        assert!(!ok_none, "cast Optional<any P>.none -> concrete struct must fail");
    }

    #[test]
    fn generic_class_metadata_vwt_optional_size_vtable_and_class_symref_work() {
        extern "C" fn mock_vtable_method() {}

        #[repr(C, align(8))]
        struct MockGenericClassDesc {
            // Fixed TargetClassDescriptor (0x2c bytes = 11 u32s)
            fixed: [u32; 11],
            // TargetTypeGenericContextDescriptorHeader (16B = 4 u32s): cache_rel, pat_rel, (np,nr), (nka,nea)
            gen_hdr: [u32; 4],
            // GenericParamDescriptors (4B aligned = 1 u32)
            params: u32,
            // TargetVTableDescriptorHeader (8B = 2 u32s): offset=13 (0x68), size=1
            vtable_hdr: [u32; 2],
            // TargetMethodDescriptor (8B = 2 u32s): flags, impl_rel
            method: [u32; 2],
        }

        static mut MOCK_CLS_DESC: MockGenericClassDesc = MockGenericClassDesc {
            fixed: [0; 11],
            gen_hdr: [0, 0, 1, 1], // num_params=1, num_reqs=0, num_key_args=1, num_extra_args=0
            params: 0x80,
            vtable_hdr: [13, 1],
            method: [1, 0],
        };

        let desc_ptr = unsafe {
            let d = &mut *std::ptr::addr_of_mut!(MOCK_CLS_DESC);
            d.fixed[0] = 0x8000_00d0; // kind=16 (Class), is_generic=1, HasVTable (bit 31)
            let impl_slot = (&d.method[1] as *const u32) as usize;
            let fn_addr = mock_vtable_method as *const () as usize;
            d.method[1] = (fn_addr as isize - impl_slot as isize) as i32 as u32;
            d as *const MockGenericClassDesc as *const c_void
        };

        let int_meta = stdlib::stdlib_types().t_int.meta;
        let args = [int_meta];
        let cls_meta = metadata::swift_allocateGenericClassMetadata(desc_ptr, args.as_ptr(), std::ptr::null());
        assert!(!cls_meta.is_null());

        // 1. Generic class metadata MUST have 8B class VWT with extra_inhabitant_count == 0x7fffffff
        assert_eq!(metadata::metadata_size(cls_meta), 8);
        assert_eq!(metadata::metadata_extra_inhabitants(cls_meta), 0x7fff_ffff);

        // 2. Optional<GenericClass<T>> MUST be 8 bytes (NOT 9 bytes!), checking NULL at +0!
        let opt_cls = metadata::make_optional_metadata(cls_meta);
        assert_eq!(metadata::metadata_size(opt_cls), 8);
        let cls_vwt = metadata::metadata_vwt(cls_meta);
        let null_slot: usize = 0;
        let non_null_slot: usize = 0x1234_5678;
        unsafe {
            assert_eq!(
                ((*cls_vwt).get_enum_tag_single_payload)(&null_slot as *const usize as *const c_void, 1, cls_meta),
                1,
                "NULL class reference must be Optional.none (tag 1)"
            );
            assert_eq!(
                ((*cls_vwt).get_enum_tag_single_payload)(&non_null_slot as *const usize as *const c_void, 1, cls_meta),
                0,
                "non-NULL class reference must be Optional.some (tag 0)"
            );
            // 3. Generic arg at +0x50 and vtable method at +0x68 (13 * 8) must be populated
            assert_eq!(*((cls_meta as *const u8).add(0x50) as *const usize), int_meta as usize);
            assert_eq!(
                *((cls_meta as *const u8).add(0x68) as *const usize),
                mock_vtable_method as *const () as usize
            );
        }

        // 4. Single symbolic class reference in demangle::resolve_mangled_type MUST produce 8B class metadata (not 16B struct!)
        #[repr(C, align(8))]
        struct MockSymRefClass {
            desc_flags: u32,
            _pad: [u32; 3],
            mangled: [u8; 5],
        }
        let mut bundle = MockSymRefClass {
            desc_flags: 0x0000_0050, // non-generic Class (kind=16)
            _pad: [0; 3],
            mangled: [0x01, 0, 0, 0, 0],
        };
        metadata::register_mangled_type(
            "7Fixture5ClassC",
            metadata::intern_mangled_type("7Fixture5ClassC", metadata::KIND_CLASS, 16, 8, &bundle.desc_flags as *const u32 as *const c_void).0,
        );
        let rel = (&bundle.desc_flags as *const u32 as isize) - (&bundle.mangled[1] as *const u8 as isize);
        bundle.mangled[1..5].copy_from_slice(&(rel as i32).to_le_bytes());
        let resolved = demangle::resolve_mangled_type(
            bundle.mangled.as_ptr(),
            5,
            std::ptr::null(),
            std::ptr::null(),
        );
        assert_eq!(metadata::metadata_kind(resolved), metadata::KIND_CLASS);
        assert_eq!(metadata::metadata_size(resolved), 8);
        assert_eq!(metadata::metadata_extra_inhabitants(resolved), 0x7fff_ffff);

        // 5. Static Date.timeIntervalSinceReferenceDate symbol registered
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        assert!(syms.contains_key("_$s10Foundation4DateV026timeIntervalSinceReferenceB0SdvgZ"));
        assert!(foundation_overlay::swift_date_static_ref_now() > 0.0);
    }

    #[test]
    fn strong_box_init_struct_alloc_box_and_class_ex_take_no_overflow() {
        // Reproduces ChatGPT `StrongBox<MainActorFactoryWrapper<T>>`:
        // 3 fields: UUID (16B, align 8) + Bi64_ (8B, align 8) + GenericClass (8B, align 8) = 32B.
        let uuid_meta = metadata::swift_getTypeByMangledNameInContext(
            b"10Foundation4UUIDV".as_ptr(),
            18,
            std::ptr::null(),
            std::ptr::null(),
        );
        let double_meta = stdlib::stdlib_types().t_double.meta;
        let cls_meta = metadata::swift_allocateGenericClassMetadata(
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
        );
        assert_eq!(metadata::metadata_size(uuid_meta), 16);
        assert_eq!(metadata::metadata_size(double_meta), 8);
        assert_eq!(metadata::metadata_size(cls_meta), 8);

        // Verify `class_ex_init_take` copies ONLY 8 bytes (never 32 bytes!) into a guarded slot.
        let mut dst_guard = [0xDEAD_BEEF_CAFE_BABEu64; 6];
        let src_vals = [0x1122_3344_5566_7788u64, 0x99AA_BBCC_DDEE_FF00, 0xAAAA, 0xBBBB];
        let cls_vwt = metadata::metadata_vwt(cls_meta);
        unsafe {
            ((*cls_vwt).initialize_with_take)(
                dst_guard.as_mut_ptr() as *mut c_void,
                src_vals.as_ptr() as *mut c_void,
                cls_meta,
            );
        }
        assert_eq!(dst_guard[0], 0x1122_3344_5566_7788);
        assert_eq!(dst_guard[1], 0xDEAD_BEEF_CAFE_BABE, "must not overwrite past 8-byte class slot");
        assert_eq!(dst_guard[2], 0xDEAD_BEEF_CAFE_BABE);
        assert_eq!(dst_guard[3], 0xDEAD_BEEF_CAFE_BABE);

        // Build `StrongBox<cls_meta>` via `swift_allocateGenericValueMetadata` + `swift_initStructMetadata`.
        let gargs = [cls_meta as *const c_void];
        let sb_meta = metadata::swift_allocateGenericValueMetadata(
            std::ptr::null(),
            gargs.as_ptr(),
            std::ptr::null(),
            64,
        );
        let uuid_tl = unsafe { (metadata::metadata_vwt(uuid_meta) as *const u8).add(0x40) as *const c_void };
        let dbl_tl = unsafe { (metadata::metadata_vwt(double_meta) as *const u8).add(0x40) as *const c_void };
        let cls_tl = unsafe { (cls_vwt as *const u8).add(0x40) as *const c_void };
        let fields = [uuid_tl, dbl_tl, cls_tl];
        let mut offsets = [0u32; 3];
        metadata::swift_initStructMetadata(sb_meta, 0, 3, fields.as_ptr(), offsets.as_mut_ptr());
        assert_eq!(offsets, [0, 16, 24]);
        assert_eq!(metadata::metadata_size(sb_meta), 32);
        assert_eq!(metadata::metadata_stride(sb_meta), 32);
        assert!(metadata::metadata_is_non_inline(sb_meta));

        // Allocate a box for StrongBox<cls_meta>, populate all 3 fields, and copy via
        // `initializeBufferWithCopyOfBuffer` (must retain box pointer, NOT copy 32B into 24B buf!).
        let pair = stdlib::swift_allocBox(sb_meta);
        assert!(!pair.object.is_null());
        assert_eq!(pair.buffer as usize, (pair.object as usize) + 16);
        assert_eq!(stdlib::swift_projectBox(pair.object), pair.buffer);

        let uuid_bytes = [0x42u8; 16];
        let ts: f64 = 12345.5;
        let obj_word: usize = 0x5555_6666_7777;
        unsafe {
            std::ptr::copy_nonoverlapping(uuid_bytes.as_ptr(), pair.buffer as *mut u8, 16);
            *((pair.buffer as *mut u8).add(16) as *mut f64) = ts;
            ((*cls_vwt).initialize_with_take)(
                (pair.buffer as *mut u8).add(24) as *mut c_void,
                &obj_word as *const usize as *mut c_void,
                cls_meta,
            );
            assert_eq!(*((pair.buffer as *const u8).add(24) as *const usize), obj_word);
        }

        // Existential container `[buf0, buf1, buf2, meta, wt]`: `initializeBufferWithCopyOfBuffer`
        // must ONLY write `dst[0] = box_ptr`, retain box RC 1 -> 2, and NOT clobber `dst[3]`.
        let mut src_ex = [pair.object as usize, 0, 0, sb_meta as usize, 0xCAFEusize];
        let mut dst_ex = [0usize, 0, 0, 0x1234_5678usize, 0xBEEFusize];
        let sb_vwt = metadata::metadata_vwt(sb_meta);
        let projected = unsafe {
            ((*sb_vwt).initialize_buffer_with_copy_of_buffer)(
                dst_ex.as_mut_ptr() as *mut c_void,
                src_ex.as_mut_ptr() as *mut c_void,
                sb_meta,
            )
        };
        assert_eq!(dst_ex[0], pair.object as usize);
        assert_eq!(dst_ex[3], 0x1234_5678usize, "non-inline buf copy must not overflow 24B existential buffer");
        assert_eq!(dst_ex[4], 0xBEEFusize);
        assert_eq!(projected, pair.buffer);
        assert_eq!(heap::swift_retainCount(pair.object), 2);

        // Release both strong refs cleanly (no glibc munmap_chunk / double-free!)
        heap::swift_release(pair.object);
        assert_eq!(heap::swift_retainCount(pair.object), 1);
        heap::swift_release(pair.object);
    }

    #[test]
    fn objc_selector_and_objc_bool_overlay() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        for name in [
            "_$s10ObjectiveC8SelectorV2eeoiySbAC_ACtFZ",
            "_$s10ObjectiveC8SelectorV4hash4intoys6HasherVz_tF",
            "_$s10ObjectiveC8SelectorV9hashValueSivg",
            "_$s10ObjectiveC8SelectorV11descriptionSSvg",
            "_$s10ObjectiveC8SelectorVyACSScfC",
            "_$s10ObjectiveC8SelectorV13stringLiteralACSS_tcfC",
            "_$s10ObjectiveC8SelectorVMa",
            "_$s10ObjectiveC8SelectorVMn",
            "_$s10ObjectiveC8SelectorVN",
            "_$s10ObjectiveC8ObjCBoolVMn",
            "_$sSo8NSObjectC10ObjectiveCE13_rawHashValue4seedS2i_tF",
        ] {
            assert!(syms.contains_key(name), "missing symbol {name}");
        }

        let s1 = stdlib::SwiftString::from_bytes(b"performKeyEquivalent:");
        let sel1 = stdlib::swift_objc_selector_init_string(s1.count_and_flags, s1.object);
        let raw_same = b"performKeyEquivalent:\0".as_ptr() as *const std::ffi::c_char;
        let raw_diff = b"otherAction:\0".as_ptr() as *const std::ffi::c_char;

        for arch in combine::tests::BOTH {
            let eq = |a, b| arch.call("_$s10ObjectiveC8SelectorV2eeoiySbAC_ACtFZ", 0, 0, &[a as u64, b as u64]).ints[0] & 1 != 0;
            assert!(eq(sel1, raw_same) && !eq(sel1, raw_diff) && !eq(sel1, std::ptr::null()));
            let hash = |s| arch.call("_$s10ObjectiveC8SelectorV9hashValueSivg", 0, 0, &[s as u64]).ints[0];
            assert_eq!(hash(sel1), hash(raw_same));
            assert_ne!(hash(sel1), hash(raw_diff));
            let hash_into = |s| {
                let mut h = hasher::SwiftHasher::new(0);
                arch.call("_$s10ObjectiveC8SelectorV4hash4intoys6HasherVz_tF", 0, 0, &[&raw mut h as u64, s as u64]);
                h.finish()
            };
            assert_eq!(hash_into(sel1), hash(raw_same));
        }

        let desc = stdlib::swift_objc_selector_description(sel1).to_utf8_string();
        assert_eq!(desc, "performKeyEquivalent:");

        // Optional<Selector> must be 8 bytes (extra inhabitant = NULL)
        let sel_meta = stdlib::stdlib_types().t_selector.meta;
        assert_eq!(metadata::metadata_size(sel_meta), 8);
        assert_eq!(metadata::metadata_extra_inhabitants(sel_meta), 0x7fff_ffff);
        assert!(stdlib::swift_objc_bool_identity(1));
        assert!(!stdlib::swift_objc_bool_identity(0));
    }

    #[test]
    fn patch08_swift_runtime_interop_and_overlays() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        // 1. Native `libswiftCore.dylib` `__StringStorage` layout (hi16 == 0, flags bits 60..62 != 0, UTF-8 at +32)
        let mut storage = [0u8; 64];
        storage[32..48].copy_from_slice(b"Hello Swift 6.2!");
        let native_str = stdlib::SwiftString {
            count_and_flags: (1u64 << 61) | 16, // isASCII + count = 16
            object: storage.as_ptr() as u64,    // hi16 == 0 (native heap pointer)
        };
        assert_eq!(native_str.to_utf8_string(), "Hello Swift 6.2!");

        // 2. `gtype` descriptor populates AccessFunctionPtr, 128B InstantiationCache, and PatternFlags == 0x2
        let m = gtype::module_descriptor("Patch08TestMod");
        fn build_dummy(desc: *const std::ffi::c_void, key: &[usize]) -> *const std::ffi::c_void {
            tuple_meta::host_struct_metadata(desc, key, &[rt::known_type("Si") as usize])
        }
        let desc = gtype::struct_descriptor(m, "Box", 1, &[], 1, build_dummy);
        assert_ne!(rt::rel(desc + 12), 0, "AccessFunctionPtr must be populated");
        // TypeGenericContextDescriptorHeader starts at desc + 28 (0x1c): +0 InstantiationCache, +4 DefaultInstantiationPattern
        assert_ne!(rt::rel(desc + 28), 0, "InstantiationCache must be populated");
        let pattern = rt::rel(desc + 32);
        assert_ne!(pattern, 0, "DefaultInstantiationPattern must be populated");
        assert_eq!(rt::rd32(pattern + 8), 0x2, "PatternFlags must advertise canonical specialization");
        let md = gtype::access(desc, [rt::known_type("Si") as usize, 0, 0]).value as u64;
        assert_ne!(md, 0);
        // Trailing canonical-specialization flag byte `0x2` right after generic args + field offset word
        assert_eq!(rt::rd64(md + 32), 0x2);

        // 3. `String.availableStringEncodings` & `String.localizedName(of:)`
        let avail_fn = syms["_$sSS10FoundationE24availableStringEncodingsSaySSAAE8EncodingVGvgZ"] as u64;
        let loc_fn = syms["_$sSS10FoundationE13localizedName2ofS2SAAE8EncodingV_tFZ"] as u64;
        let arr = rt::call(avail_fn, 0, 0, &[]).ints[0];
        assert_ne!(arr, 0);
        assert!(rt::rd64(arr + 16) >= 4);
        let name_ret = rt::call(loc_fn, 0, 0, &[4]); // NSUTF8StringEncoding = 4
        let enc_name = stdlib::SwiftString { count_and_flags: name_ret.ints[0], object: name_ret.ints[1] }.to_utf8_string();
        assert!(enc_name.contains("UTF-8"), "expected UTF-8 encoding name, got {enc_name:?}");

        // 4. `Data.range(of:options:in:)` forward and backwards search
        let range_fn = syms["_$s10Foundation4DataV5range2of7options2inSnySiGSgAC_So19NSDataSearchOptionsVAItF"] as u64;
        let hay = foundation_overlay::SwiftData::from_bytes(b"hello world hello");
        let needle = foundation_overlay::SwiftData::from_bytes(b"hello");
        // Forward search (options = 0, range = nil: (0, 0, is_nil=1))
        let fwd = rt::call(range_fn, 0, 0, &[needle.w0, needle.w1, 0, 0, 0, 1, hay.w0, hay.w1]);
        assert_eq!((fwd.ints[0], fwd.ints[1], fwd.ints[2] & 1), (0, 5, 0));
        // Backwards search (options = 1)
        let bwd = rt::call(range_fn, 0, 0, &[needle.w0, needle.w1, 1, 0, 0, 1, hay.w0, hay.w1]);
        assert_eq!((bwd.ints[0], bwd.ints[1], bwd.ints[2] & 1), (12, 17, 0));
        // Missing needle -> nil (ints[2] & 1 == 1)
        let miss = foundation_overlay::SwiftData::from_bytes(b"zzz");
        let none = rt::call(range_fn, 0, 0, &[miss.w0, miss.w1, 0, 0, 0, 1, hay.w0, hay.w1]);
        assert_eq!(none.ints[2] & 1, 1);

        // 5. `Darwin` stdio & errno overlay symbols are registered
        for sym in [
            "_$s6Darwin5stdinSpySo7__sFILEVGvg",
            "_$s6Darwin6stdoutSpySo7__sFILEVGvg",
            "_$s6Darwin6stderrSpySo7__sFILEVGvg",
            "_$s6Darwin5errnos5Int32Vvg",
            "_$s6Darwin5errnos5Int32Vvs",
            "_$s10Foundation25NSFastEnumerationIteratorVMa",
            "_$s10Foundation17URLResourceValuesVMa",
            "_$sSo18os_signpost_type_ta0A0E5beginABvgZ",
        ] {
            assert!(syms.contains_key(sym), "missing expected symbol {sym}");
        }
    }
}
