//! Security.framework and CommonCrypto over OpenSSL 3 (`libcrypto.so.3`), with keychain items
//! in the freedesktop Secret Service (`libsecret-1.so.0`).

mod access;
mod algorithm;
mod authorization;
mod certificate;
mod cf;
pub mod codesign;
pub mod commoncrypto;
mod constants;
mod ffi;
mod identity;
mod item;
mod key;
mod legacy;
mod object;
mod ossl;
mod secret;
mod sha2;
mod ssl;
mod status;
mod transform;
mod trust;

#[cfg(test)]
mod tests;

pub use commoncrypto::cc_sha256;
use std::collections::HashMap;
use std::ffi::c_void;

pub fn has_secret_service() -> bool {
    secret::available()
}

extern "C" fn sec_random_copy_bytes(_random: *const c_void, count: usize, bytes: *mut u8) -> i32 {
    match commoncrypto::cc_random_generate_bytes(bytes, count) {
        commoncrypto::SUCCESS => status::SUCCESS,
        commoncrypto::PARAM_ERROR => status::PARAM,
        _ => -1,
    }
}

// `SessionAttributeBits`.
const SESSION_IS_ROOT: u32 = 0x0001;
const SESSION_HAS_GRAPHICS: u32 = 0x0010;
const SESSION_HAS_TTY: u32 = 0x0020;
const SESSION_IS_REMOTE: u32 = 0x1000;

extern "C" fn session_get_info(session: u32, id: *mut u32, attributes: *mut u32) -> i32 {
    extern "C" {
        fn getsid(pid: i32) -> i32;
        fn getuid() -> u32;
        fn isatty(fd: i32) -> i32;
    }
    // `callerSecuritySession` is -1.
    let own = unsafe { getsid(0) }.max(1) as u32;
    if session != u32::MAX && session != own {
        return -60500; // errSessionInvalidId
    }
    let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    let mut bits = 0;
    if unsafe { getuid() } == 0 {
        bits |= SESSION_IS_ROOT;
    }
    if set("WAYLAND_DISPLAY") || set("DISPLAY") {
        bits |= SESSION_HAS_GRAPHICS;
    }
    if unsafe { isatty(0) } == 1 {
        bits |= SESSION_HAS_TTY;
    }
    if set("SSH_CONNECTION") {
        bits |= SESSION_IS_REMOTE;
    }
    unsafe {
        if !id.is_null() {
            *id = own;
        }
        if !attributes.is_null() {
            *attributes = bits;
        }
    }
    status::SUCCESS
}

macro_rules! symbols {
    ($table:ident; $($name:literal => $function:path,)*) => {
        $($table.insert($name, $function as *const () as usize);)*
    };
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    use codesign::code;
    use commoncrypto as cc;
    constants::register(syms);
    symbols! { syms;
        // Knows the objects made here.
        "_CFGetTypeID" => object::cf_get_type_id,

        "_SecRandomCopyBytes" => sec_random_copy_bytes,
        "_SessionGetInfo" => session_get_info,
        "_SecCopyErrorMessageString" => trust::sec_copy_error_message_string,

        "_SecItemAdd" => item::sec_item_add,
        "_SecItemCopyMatching" => item::sec_item_copy_matching,
        "_SecItemUpdate" => item::sec_item_update,
        "_SecItemDelete" => item::sec_item_delete,
        "_SecItemImport" => identity::sec_item_import,

        "_SecKeychainGetTypeID" => legacy::sec_keychain_get_type_id,
        "_SecKeychainItemGetTypeID" => legacy::sec_keychain_item_get_type_id,
        "_SecKeychainCopyDefault" => legacy::sec_keychain_copy_default,
        "_SecKeychainCopyDomainDefault" => legacy::sec_keychain_copy_domain_default,
        "_SecKeychainCopySearchList" => legacy::sec_keychain_copy_search_list,
        "_SecKeychainCopyDomainSearchList" => legacy::sec_keychain_copy_domain_search_list,
        "_SecKeychainGetStatus" => legacy::sec_keychain_get_status,
        "_SecKeychainUnlock" => legacy::sec_keychain_unlock,
        "_SecKeychainLock" => legacy::sec_keychain_lock,
        "_SecKeychainOpen" => legacy::sec_keychain_open,
        "_SecKeychainCreate" => legacy::sec_keychain_create,
        "_SecKeychainDelete" => legacy::sec_keychain_delete,
        "_SecKeychainSetSettings" => legacy::sec_keychain_set_settings,
        "_SecKeychainSetUserInteractionAllowed" => legacy::sec_keychain_set_user_interaction_allowed,
        "_SecKeychainGetUserInteractionAllowed" => legacy::sec_keychain_get_user_interaction_allowed,
        "_SecKeychainAddCallback" => legacy::sec_keychain_add_callback,
        "_SecKeychainRemoveCallback" => legacy::sec_keychain_remove_callback,
        "_SecKeychainAddGenericPassword" => legacy::sec_keychain_add_generic_password,
        "_SecKeychainFindGenericPassword" => legacy::sec_keychain_find_generic_password,
        "_SecKeychainFindInternetPassword" => legacy::sec_keychain_find_internet_password,
        "_SecKeychainItemFreeContent" => legacy::sec_keychain_item_free_content,
        "_SecKeychainItemFreeAttributesAndData" => legacy::sec_keychain_item_free_attributes_and_data,
        "_SecKeychainItemDelete" => legacy::sec_keychain_item_delete,
        "_SecKeychainItemCopyKeychain" => legacy::sec_keychain_item_copy_keychain,
        "_SecKeychainItemCopyAccess" => legacy::sec_keychain_item_copy_access,
        "_SecKeychainItemCopyContent" => legacy::sec_keychain_item_copy_content,
        "_SecKeychainItemModifyContent" => legacy::sec_keychain_item_modify,
        "_SecKeychainItemModifyAttributesAndData" => legacy::sec_keychain_item_modify,
        "_SecKeychainItemCreateFromContent" => legacy::sec_keychain_item_create_from_content,

        "_SecKeyGetTypeID" => key::sec_key_get_type_id,
        "_SecKeyCreateWithData" => key::sec_key_create_with_data,
        "_SecKeyCreateRandomKey" => key::sec_key_create_random_key,
        "_SecKeyGeneratePair" => key::sec_key_generate_pair,
        "_SecKeyCopyPublicKey" => key::sec_key_copy_public_key,
        "_SecKeyCopyExternalRepresentation" => key::sec_key_copy_external_representation,
        "_SecKeyCopyAttributes" => key::sec_key_copy_attributes,
        "_SecKeyGetBlockSize" => key::sec_key_get_block_size,
        "_SecKeyCreateSignature" => key::sec_key_create_signature,
        "_SecKeyVerifySignature" => key::sec_key_verify_signature,
        "_SecKeyCreateEncryptedData" => key::sec_key_create_encrypted_data,
        "_SecKeyCreateDecryptedData" => key::sec_key_create_decrypted_data,
        "_SecKeyCopyKeyExchangeResult" => key::sec_key_copy_key_exchange_result,
        "_SecKeyIsAlgorithmSupported" => key::sec_key_is_algorithm_supported,

        "_SecCertificateGetTypeID" => certificate::sec_certificate_get_type_id,
        "_SecCertificateCreateWithData" => certificate::sec_certificate_create_with_data,
        "_SecCertificateCopyData" => certificate::sec_certificate_copy_data,
        "_SecCertificateCopySubjectSummary" => certificate::sec_certificate_copy_subject_summary,
        "_SecCertificateCopyCommonName" => certificate::sec_certificate_copy_common_name,
        "_SecCertificateCopyEmailAddresses" => certificate::sec_certificate_copy_email_addresses,
        "_SecCertificateCopyNormalizedSubjectSequence" => certificate::sec_certificate_copy_normalized_subject_sequence,
        "_SecCertificateCopyNormalizedIssuerSequence" => certificate::sec_certificate_copy_normalized_issuer_sequence,
        "_SecCertificateCopySerialNumberData" => certificate::sec_certificate_copy_serial_number_data,
        "_SecCertificateCopyKey" => certificate::sec_certificate_copy_key,
        "_SecCertificateCopyPublicKey" => certificate::sec_certificate_copy_public_key,
        "_SecCertificateCopyValues" => certificate::sec_certificate_copy_values,

        "_SecIdentityGetTypeID" => identity::sec_identity_get_type_id,
        "_SecIdentityCreate" => identity::sec_identity_create,
        "_SecIdentityCopyCertificate" => identity::sec_identity_copy_certificate,
        "_SecIdentityCopyPrivateKey" => identity::sec_identity_copy_private_key,
        "_SecIdentityCopyPreferred" => identity::sec_identity_copy_preferred,
        "_SecIdentitySetPreferred" => identity::sec_identity_set_preferred,
        "_SecPKCS12Import" => identity::sec_pkcs12_import,

        "_SecPolicyGetTypeID" => trust::sec_policy_get_type_id,
        "_SecPolicyCreateSSL" => trust::sec_policy_create_ssl,
        "_SecPolicyCreateBasicX509" => trust::sec_policy_create_basic_x509,
        "_SecPolicyCopyProperties" => trust::sec_policy_copy_properties,
        "_SecTrustGetTypeID" => trust::sec_trust_get_type_id,
        "_SecTrustCreateWithCertificates" => trust::sec_trust_create_with_certificates,
        "_SecTrustSetPolicies" => trust::sec_trust_set_policies,
        "_SecTrustCopyPolicies" => trust::sec_trust_copy_policies,
        "_SecTrustSetAnchorCertificates" => trust::sec_trust_set_anchor_certificates,
        "_SecTrustSetAnchorCertificatesOnly" => trust::sec_trust_set_anchor_certificates_only,
        "_SecTrustSetVerifyDate" => trust::sec_trust_set_verify_date,
        "_SecTrustSetOptions" => trust::sec_trust_set_options,
        "_SecTrustEvaluate" => trust::sec_trust_evaluate,
        "_SecTrustEvaluateWithError" => trust::sec_trust_evaluate_with_error,
        "_SecTrustEvaluateAsyncWithError" => trust::sec_trust_evaluate_async_with_error,
        "_SecTrustGetTrustResult" => trust::sec_trust_get_trust_result,
        "_SecTrustCopyResult" => trust::sec_trust_copy_result,
        "_SecTrustCopyCertificateChain" => trust::sec_trust_copy_certificate_chain,
        "_SecTrustGetCertificateCount" => trust::sec_trust_get_certificate_count,
        "_SecTrustGetCertificateAtIndex" => trust::sec_trust_get_certificate_at_index,
        "_SecTrustCopyKey" => trust::sec_trust_copy_key,
        "_SecTrustCopyPublicKey" => trust::sec_trust_copy_key,
        "_SecTrustCopyExceptions" => trust::sec_trust_copy_exceptions,
        "_SecTrustSetExceptions" => trust::sec_trust_set_exceptions,
        "_SecTrustCopyAnchorCertificates" => trust::sec_trust_copy_anchor_certificates,
        "_SecTrustSettingsCopyCertificates" => trust::sec_trust_settings_copy_certificates,
        "_SecTrustSettingsCopyTrustSettings" => trust::sec_trust_settings_copy_trust_settings,

        "_SecCodeGetTypeID" => code::sec_code_get_type_id,
        "_SecStaticCodeGetTypeID" => code::sec_static_code_get_type_id,
        "_SecRequirementGetTypeID" => code::sec_requirement_get_type_id,
        "_SecCodeCopySelf" => code::sec_code_copy_self,
        "_SecCodeCopyGuestWithAttributes" => code::sec_code_copy_guest_with_attributes,
        "_SecCodeCopyStaticCode" => code::sec_code_copy_static_code,
        "_SecCodeCopyPath" => code::sec_code_copy_path,
        "_SecStaticCodeCreateWithPath" => code::sec_static_code_create_with_path,
        "_SecStaticCodeCreateWithPathAndAttributes" => code::sec_static_code_create_with_path_and_attributes,
        "_SecCodeCheckValidity" => code::sec_code_check_validity,
        "_SecCodeCheckValidityWithErrors" => code::sec_code_check_validity_with_errors,
        "_SecStaticCodeCheckValidity" => code::sec_code_check_validity,
        "_SecStaticCodeCheckValidityWithErrors" => code::sec_code_check_validity_with_errors,
        "_SecCodeCopySigningInformation" => code::sec_code_copy_signing_information,
        "_SecCodeCopyDesignatedRequirement" => code::sec_code_copy_designated_requirement,
        "_SecRequirementCreateWithString" => code::sec_requirement_create_with_string,
        "_SecRequirementCreateWithStringAndErrors" => code::sec_requirement_create_with_string_and_errors,
        "_SecRequirementCreateWithData" => code::sec_requirement_create_with_data,
        "_SecRequirementCopyString" => code::sec_requirement_copy_string,
        "_SecRequirementCopyData" => code::sec_requirement_copy_data,
        "_SecTaskGetTypeID" => code::sec_task_get_type_id,
        "_SecTaskCreateFromSelf" => code::sec_task_create_from_self,
        "_SecTaskCopyValueForEntitlement" => code::sec_task_copy_value_for_entitlement,
        "_SecTaskCopyValuesForEntitlements" => code::sec_task_copy_values_for_entitlements,
        "_SecTaskCopySigningIdentifier" => code::sec_task_copy_signing_identifier,
        "_SecTaskGetCodeSignStatus" => code::sec_task_get_code_sign_status,

        "_SecAccessControlGetTypeID" => access::sec_access_control_get_type_id,
        "_SecAccessControlCreateWithFlags" => access::sec_access_control_create_with_flags,
        "_SecAccessGetTypeID" => access::sec_access_get_type_id,
        "_SecAccessCreate" => access::sec_access_create,
        "_SecAccessCopyACLList" => access::sec_access_copy_acl_list,
        "_SecAccessCopyMatchingACLList" => access::sec_access_copy_matching_acl_list,
        "_SecACLGetTypeID" => access::sec_acl_get_type_id,
        "_SecACLCopyContents" => access::sec_acl_copy_contents,
        "_SecACLSetContents" => access::sec_acl_set_contents,
        "_SecTrustedApplicationGetTypeID" => access::sec_trusted_application_get_type_id,
        "_SecTrustedApplicationCreateFromPath" => access::sec_trusted_application_create_from_path,
        "_SecTrustedApplicationCreateFromRequirement" => access::sec_trusted_application_create_from_requirement,
        "_SecTrustedApplicationCopyData" => access::sec_trusted_application_copy_data,
        "_SecTrustedApplicationSetData" => access::sec_trusted_application_set_data,

        "_AuthorizationCreate" => authorization::authorization_create,
        "_AuthorizationFree" => authorization::authorization_free,
        "_AuthorizationCopyRights" => authorization::authorization_copy_rights,
        "_AuthorizationFreeItemSet" => authorization::authorization_free_item_set,
        "_AuthorizationRightGet" => authorization::authorization_right_get,
        "_AuthorizationRightSet" => authorization::authorization_right_set,
        "_AuthorizationRightRemove" => authorization::authorization_right_remove,

        "_SecTransformCreateReadTransformWithReadStream" => transform::sec_transform_create_read_transform_with_read_stream,
        "_SecDigestTransformCreate" => transform::sec_digest_transform_create,
        "_SecVerifyTransformCreate" => transform::sec_verify_transform_create,
        "_SecSignTransformCreate" => transform::sec_sign_transform_create,
        "_SecTransformCreateGroupTransform" => transform::sec_transform_create_group_transform,
        "_SecTransformConnectTransforms" => transform::sec_transform_connect_transforms,
        "_SecTransformSetAttribute" => transform::sec_transform_set_attribute,
        "_SecTransformGetAttribute" => transform::sec_transform_get_attribute,
        "_SecTransformExecute" => transform::sec_transform_execute,

        "_SSLContextGetTypeID" => ssl::ssl_context_get_type_id,
        "_SSLCreateContext" => ssl::ssl_create_context,
        "_SSLSetIOFuncs" => ssl::ssl_set_io_funcs,
        "_SSLSetConnection" => ssl::ssl_set_connection,
        "_SSLSetPeerDomainName" => ssl::ssl_set_peer_domain_name,
        "_SSLSetPeerID" => ssl::ssl_set_peer_id,
        "_SSLSetProtocolVersionMin" => ssl::ssl_set_protocol_version_min,
        "_SSLSetProtocolVersionMax" => ssl::ssl_set_protocol_version_max,
        "_SSLGetNegotiatedProtocolVersion" => ssl::ssl_get_negotiated_protocol_version,
        "_SSLSetSessionOption" => ssl::ssl_set_session_option,
        "_SSLSetClientSideAuthenticate" => ssl::ssl_set_client_side_authenticate,
        "_SSLSetCertificate" => ssl::ssl_set_certificate,
        "_SSLGetNumberSupportedCiphers" => ssl::ssl_get_number_supported_ciphers,
        "_SSLGetSupportedCiphers" => ssl::ssl_get_supported_ciphers,
        "_SSLGetNumberEnabledCiphers" => ssl::ssl_get_number_enabled_ciphers,
        "_SSLGetEnabledCiphers" => ssl::ssl_get_enabled_ciphers,
        "_SSLSetEnabledCiphers" => ssl::ssl_set_enabled_ciphers,
        "_SSLGetNegotiatedCipher" => ssl::ssl_get_negotiated_cipher,
        "_SSLSetALPNProtocols" => ssl::ssl_set_alpn_protocols,
        "_SSLCopyALPNProtocols" => ssl::ssl_copy_alpn_protocols,
        "_SSLSetDiffieHellmanParams" => ssl::ssl_set_diffie_hellman_params,
        "_SSLHandshake" => ssl::ssl_handshake,
        "_SSLGetSessionState" => ssl::ssl_get_session_state,
        "_SSLRead" => ssl::ssl_read,
        "_SSLGetBufferedReadSize" => ssl::ssl_get_buffered_read_size,
        "_SSLWrite" => ssl::ssl_write,
        "_SSLClose" => ssl::ssl_close,
        "_SSLCopyPeerTrust" => ssl::ssl_copy_peer_trust,

        "_CC_MD4" => cc::cc_md4,
        "_CC_MD4_Init" => cc::cc_md4_init,
        "_CC_MD4_Update" => cc::cc_md4_update,
        "_CC_MD4_Final" => cc::cc_md4_final,
        "_CC_MD5" => cc::cc_md5,
        "_CC_MD5_Init" => cc::cc_md5_init,
        "_CC_MD5_Update" => cc::cc_md5_update,
        "_CC_MD5_Final" => cc::cc_md5_final,
        "_CC_SHA1" => cc::cc_sha1,
        "_CC_SHA1_Init" => cc::cc_sha1_init,
        "_CC_SHA1_Update" => cc::cc_sha1_update,
        "_CC_SHA1_Final" => cc::cc_sha1_final,
        "_CC_SHA224" => cc::cc_sha224,
        "_CC_SHA224_Init" => cc::cc_sha224_init,
        "_CC_SHA224_Update" => cc::cc_sha224_update,
        "_CC_SHA224_Final" => cc::cc_sha224_final,
        "_CC_SHA256" => cc::cc_sha256,
        "_CC_SHA256_Init" => cc::cc_sha256_init,
        "_CC_SHA256_Update" => cc::cc_sha256_update,
        "_CC_SHA256_Final" => cc::cc_sha256_final,
        "_CC_SHA384" => cc::cc_sha384,
        "_CC_SHA384_Init" => cc::cc_sha384_init,
        "_CC_SHA384_Update" => cc::cc_sha384_update,
        "_CC_SHA384_Final" => cc::cc_sha384_final,
        "_CC_SHA512" => cc::cc_sha512,
        "_CC_SHA512_Init" => cc::cc_sha512_init,
        "_CC_SHA512_Update" => cc::cc_sha512_update,
        "_CC_SHA512_Final" => cc::cc_sha512_final,
        "_CCHmac" => cc::cc_hmac,
        "_CCHmacInit" => cc::cc_hmac_init,
        "_CCHmacUpdate" => cc::cc_hmac_update,
        "_CCHmacFinal" => cc::cc_hmac_final,
        "_CCCrypt" => cc::cc_crypt,
        "_CCCryptorCreate" => cc::cc_cryptor_create,
        "_CCCryptorCreateWithMode" => cc::cc_cryptor_create_with_mode,
        "_CCKeyDerivationPBKDF" => cc::cc_key_derivation_pbkdf,
        "_CCCryptorUpdate" => cc::cc_cryptor_update,
        "_CCCryptorFinal" => cc::cc_cryptor_final,
        "_CCCryptorReset" => cc::cc_cryptor_reset,
        "_CCCryptorGetOutputLength" => cc::cc_cryptor_get_output_length,
        "_CCCryptorRelease" => cc::cc_cryptor_release,
        "_CCRandomGenerateBytes" => cc::cc_random_generate_bytes,
    }
}
