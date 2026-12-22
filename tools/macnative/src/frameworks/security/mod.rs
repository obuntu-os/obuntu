//! Security.framework: keychain, trust, keys, code signing, tasks, authorization.
//!
//! CommonCrypto (CC_SHA*, CC_MD5, CCHmac, CCCrypt, CCRandomGenerateBytes) is provided
//! by libSystem, not here.
//!
//! Keychain items go to org.freedesktop.secrets. Trust uses the Ubuntu CA store.
//! SecCode parses embedded Mach-O `CS_CodeDirectory` metadata and entitlements,
//! and treats the user-launched executable as host-trusted.

mod code;
mod item;
mod key;
mod ossl;
mod ssl;
mod token;
mod trust;

pub fn ensure() {
    token::ensure();
}

use crate::frameworks::corefoundation::cf::sec_bridge as cf;
use crate::frameworks::corefoundation::cf::CFTypeRef;
use std::sync::atomic::AtomicU64;

pub(super) const OK: i32 = 0;
pub(super) const UNIMPL: i32 = -4;
pub(super) const PARAM: i32 = -50;
pub(super) const ALLOC: i32 = -108;
pub(super) const NOT_AVAIL: i32 = -25291;
pub(super) const DUP: i32 = -25299;
pub(super) const NOT_FOUND: i32 = -25300;
pub(super) const INTERACT: i32 = -25308;
pub(super) const DECODE: i32 = -26275;
pub(super) const NOT_TRUSTED: i32 = -67843;

pub(super) fn set_error(slot: *mut CFTypeRef, code: i64, message: &str) {
    if !slot.is_null() {
        unsafe { *slot = cf::error_status(code, message) };
    }
}

macro_rules! kstr {
    ($text:expr) => {{
        static C: AtomicU64 = AtomicU64::new(0);
        cf::export_string(&C, $text)
    }};
}

fn constant(name: &str) -> Option<u64> {
    Some(match name {
        "kSecClass" => kstr!("class"),
        "kSecClassGenericPassword" => kstr!("genp"),
        "kSecClassInternetPassword" => kstr!("inet"),
        "kSecClassCertificate" => kstr!("cert"),
        "kSecClassKey" => kstr!("keys"),
        "kSecClassIdentity" => kstr!("idnt"),
        "kSecAttrAccessible" => kstr!("pdmn"),
        "kSecAttrAccess" => kstr!("access"),
        "kSecAttrAccessControl" => kstr!("accc"),
        "kSecAttrAccessGroup" => kstr!("agrp"),
        "kSecAttrIsExtractable" => kstr!("extr"),
        "kSecAttrIsSensitive" => kstr!("sens"),
        "kSecAttrIsModifiable" => kstr!("modi"),
        "kSecAttrSynchronizable" => kstr!("sync"),
        "kSecAttrSynchronizableAny" => kstr!("syna"),
        "kSecAttrCreationDate" => kstr!("cdat"),
        "kSecAttrModificationDate" => kstr!("mdat"),
        "kSecAttrDescription" => kstr!("desc"),
        "kSecAttrComment" => kstr!("icmt"),
        "kSecAttrCreator" => kstr!("crtr"),
        "kSecAttrType" => kstr!("type"),
        "kSecAttrLabel" => kstr!("labl"),
        "kSecAttrIsInvisible" => kstr!("invi"),
        "kSecAttrIsNegative" => kstr!("nega"),
        "kSecAttrAccount" => kstr!("acct"),
        "kSecAttrService" => kstr!("svce"),
        "kSecAttrGeneric" => kstr!("gena"),
        "kSecAttrSecurityDomain" => kstr!("sdmn"),
        "kSecAttrServer" => kstr!("srvr"),
        "kSecAttrProtocol" => kstr!("ptcl"),
        "kSecAttrAuthenticationType" => kstr!("atyp"),
        "kSecAttrPort" => kstr!("port"),
        "kSecAttrPath" => kstr!("path"),
        "kSecAttrSubject" => kstr!("subj"),
        "kSecAttrIssuer" => kstr!("issr"),
        "kSecAttrSerialNumber" => kstr!("slnr"),
        "kSecAttrSubjectKeyID" => kstr!("skid"),
        "kSecAttrPublicKeyHash" => kstr!("pkhh"),
        "kSecAttrCertificateType" => kstr!("ctyp"),
        "kSecAttrCertificateEncoding" => kstr!("cenc"),
        "kSecAttrKeyClass" => kstr!("kcls"),
        "kSecAttrApplicationLabel" => kstr!("klbl"),
        "kSecAttrIsPermanent" => kstr!("perm"),
        "kSecAttrApplicationTag" => kstr!("atag"),
        "kSecAttrKeyType" => kstr!("type"),
        "kSecAttrKeyTypeRSA" => kstr!("42"),
        "kSecAttrKeyTypeEC" => kstr!("73"),
        "kSecAttrKeyTypeECSECPrimeRandom" => kstr!("73"),
        "kSecAttrKeySizeInBits" => kstr!("bsiz"),
        "kSecAttrEffectiveKeySize" => kstr!("esiz"),
        "kSecAttrCanEncrypt" => kstr!("encr"),
        "kSecAttrCanDecrypt" => kstr!("decr"),
        "kSecAttrCanDerive" => kstr!("drve"),
        "kSecAttrCanSign" => kstr!("sign"),
        "kSecAttrCanVerify" => kstr!("vrfy"),
        "kSecAttrCanWrap" => kstr!("wrap"),
        "kSecAttrCanUnwrap" => kstr!("unwp"),
        "kSecAttrTokenID" => kstr!("tkid"),
        "kSecAttrTokenIDSecureEnclave" => kstr!("com.apple.setoken"),
        "kSecAttrAccessibleWhenUnlocked" => kstr!("ak"),
        "kSecAttrAccessibleAfterFirstUnlock" => kstr!("ck"),
        "kSecAttrAccessibleAlways" => kstr!("dk"),
        "kSecAttrAccessibleWhenUnlockedThisDeviceOnly" => kstr!("aku"),
        "kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly" => kstr!("cku"),
        "kSecAttrAccessibleAlwaysThisDeviceOnly" => kstr!("dku"),
        "kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly" => kstr!("akpu"),
        "kSecMatchLimit" => kstr!("m_Limit"),
        "kSecMatchLimitOne" => kstr!("m_LimitOne"),
        "kSecMatchLimitAll" => kstr!("m_LimitAll"),
        "kSecMatchSearchList" => kstr!("m_SearchList"),
        "kSecMatchIssuers" => kstr!("issu"),
        "kSecMatchValidOnDate" => kstr!("vdat"),
        "kSecMatchSubjectContains" => kstr!("subj"),
        "kSecMatchSubjectStartsWith" => kstr!("swth"),
        "kSecMatchSubjectEndsWith" => kstr!("ewth"),
        "kSecMatchSubjectWholeString" => kstr!("whle"),
        "kSecMatchEmailAddressIfPresent" => kstr!("ema "),
        "kSecMatchPolicy" => kstr!("m_Policy"),
        "kSecMatchTrustedOnly" => kstr!("trst"),
        "kSecMatchCaseInsensitive" => kstr!("case"),
        "kSecMatchDiacriticInsensitive" => kstr!("diac"),
        "kSecMatchWidthInsensitive" => kstr!("wdth"),
        "kSecImportExportPassphrase" => kstr!("passphrase"),
        "kSecImportItemIdentity" => kstr!("identity"),
        "kSecImportItemLabel" => kstr!("label"),
        "kSecImportItemKeyID" => kstr!("keyid"),
        "kSecImportItemTrust" => kstr!("trust"),
        "kSecImportItemCertChain" => kstr!("chain"),
        "kSecACLAuthorizationAny" => kstr!("ACLAuthorizationAny"),
        "kSecACLAuthorizationLogin" => kstr!("ACLAuthorizationLogin"),
        "kSecACLAuthorizationGenKey" => kstr!("ACLAuthorizationGenKey"),
        "kSecACLAuthorizationDelete" => kstr!("ACLAuthorizationDelete"),
        "kSecACLAuthorizationExportWrapped" => kstr!("ACLAuthorizationExportWrapped"),
        "kSecACLAuthorizationExportClear" => kstr!("ACLAuthorizationExportClear"),
        "kSecACLAuthorizationImportWrapped" => kstr!("ACLAuthorizationImportWrapped"),
        "kSecACLAuthorizationImportClear" => kstr!("ACLAuthorizationImportClear"),
        "kSecACLAuthorizationSign" => kstr!("ACLAuthorizationSign"),
        "kSecACLAuthorizationEncrypt" => kstr!("ACLAuthorizationEncrypt"),
        "kSecACLAuthorizationDecrypt" => kstr!("ACLAuthorizationDecrypt"),
        "kSecACLAuthorizationMAC" => kstr!("ACLAuthorizationMAC"),
        "kSecACLAuthorizationDerive" => kstr!("ACLAuthorizationDerive"),
        "kSecACLAuthorizationKeychainCreate" => kstr!("ACLAuthorizationKeychainCreate"),
        "kSecACLAuthorizationKeychainDelete" => kstr!("ACLAuthorizationKeychainDelete"),
        "kSecACLAuthorizationKeychainItemRead" => kstr!("ACLAuthorizationKeychainItemRead"),
        "kSecACLAuthorizationKeychainItemInsert" => kstr!("ACLAuthorizationKeychainItemInsert"),
        "kSecACLAuthorizationKeychainItemModify" => kstr!("ACLAuthorizationKeychainItemModify"),
        "kSecACLAuthorizationKeychainItemDelete" => kstr!("ACLAuthorizationKeychainItemDelete"),
        "kSecACLAuthorizationChangeACL" => kstr!("ACLAuthorizationChangeACL"),
        "kSecACLAuthorizationChangeOwner" => kstr!("ACLAuthorizationChangeOwner"),
        "kSecACLAuthorizationPartitionID" => kstr!("ACLAuthorizationPartitionID"),
        "kSecACLAuthorizationIntegrity" => kstr!("ACLAuthorizationIntegrity"),
        "kSecReturnData" => kstr!("r_Data"),
        "kSecReturnAttributes" => kstr!("r_Attributes"),
        "kSecReturnRef" => kstr!("r_Ref"),
        "kSecReturnPersistentRef" => kstr!("r_PersistentRef"),
        "kSecValueData" => kstr!("v_Data"),
        "kSecValueRef" => kstr!("v_Ref"),
        "kSecValuePersistentRef" => kstr!("v_PersistentRef"),
        "kSecUseAuthenticationUI" => kstr!("u_AuthUI"),
        "kSecUseAuthenticationContext" => kstr!("u_AuthCtx"),
        "kSecUseDataProtectionKeychain" => kstr!("u_DataProtKeychain"),
        "kSecPrivateKeyAttrs" => kstr!("private"),
        "kSecPublicKeyAttrs" => kstr!("public"),
        "kSecPolicyOid" => kstr!("oid"),
        "kSecPolicyName" => kstr!("name"),
        "kSecCFErrorResourceAltered" => kstr!("ResourceAltered"),
        "kSecCFErrorResourceMissing" => kstr!("ResourceMissing"),
        "kSecCodeInfoCertificates" => kstr!("certificates"),
        "kSecCodeInfoFlags" => kstr!("flags"),
        "kSecCodeInfoIdentifier" => kstr!("identifier"),
        "kSecCodeInfoMainExecutable" => kstr!("mainexecutable"),
        "kSecCodeInfoPList" => kstr!("infoplist"),
        "kSecCodeInfoUnique" => kstr!("unique"),
        "kSecCodeInfoEntitlements" => kstr!("entitlements"),
        "kSecCodeInfoEntitlementsDict" => kstr!("entitlements-dict"),
        "kSecCodeInfoFormat" => kstr!("format"),
        "kSecCodeInfoStatus" => kstr!("status"),
        "kSecCodeInfoDigestAlgorithm" => kstr!("digest-algorithm"),
        "kSecCodeInfoTeamIdentifier" => kstr!("teamid"),
        "kSecCodeSignerEntitlements" => kstr!("entitlements"),
        "kSecCodeSignerFlags" => kstr!("flags"),
        "kSecCodeSignerIdentity" => kstr!("signer"),
        "kSecGuestAttributeAudit" => kstr!("audit"),
        "kSecGuestAttributePid" => kstr!("pid"),
        "kSecGuestAttributeDynamicCode" => kstr!("dynamicCode"),
        "kSecGuestAttributeDynamicCodeInfoPlist" => kstr!("dynamicCodeInfoPlist"),
        "kSecPropertyKeyLabel" => kstr!("label"),
        "kSecPropertyKeyValue" => kstr!("value"),
        "kSecOIDCommonName" => kstr!("2.5.4.3"),
        "kSecOIDOrganizationName" => kstr!("2.5.4.10"),
        "kSecOIDOrganizationalUnitName" => kstr!("2.5.4.11"),
        "kSecOIDExtendedKeyUsage" => kstr!("2.5.29.37"),
        "kSecOIDX509V1SubjectName" => kstr!("X509V1SubjectName"),
        "kSecOIDX509V1IssuerName" => kstr!("X509V1IssuerName"),
        "kSecOIDX509V1ValidityNotAfter" => kstr!("X509V1ValidityNotAfter"),
        "kSecOIDX509V1ValidityNotBefore" => kstr!("X509V1ValidityNotBefore"),
        "kSecOIDX509V1SerialNumber" => kstr!("X509V1SerialNumber"),
        "kSecOIDCountryName" => kstr!("2.5.4.6"),
        "kSecOIDSubjectAltName" => kstr!("2.5.29.17"),
        "kSecKeyAlgorithmRSASignatureRaw" => kstr!("RSASignatureRaw"),
        "kSecKeyAlgorithmRSASignatureDigestPKCS1v15Raw" => kstr!("RSASignatureDigestPKCS1v15Raw"),
        "kSecKeyAlgorithmRSASignatureDigestPKCS1v15SHA1" => kstr!("RSASignatureDigestPKCS1v15SHA1"),
        "kSecKeyAlgorithmRSASignatureDigestPKCS1v15SHA256" => kstr!("RSASignatureDigestPKCS1v15SHA256"),
        "kSecKeyAlgorithmRSASignatureDigestPKCS1v15SHA384" => kstr!("RSASignatureDigestPKCS1v15SHA384"),
        "kSecKeyAlgorithmRSASignatureDigestPKCS1v15SHA512" => kstr!("RSASignatureDigestPKCS1v15SHA512"),
        "kSecKeyAlgorithmRSASignatureDigestPSSSHA256" => kstr!("RSASignatureDigestPSSSHA256"),
        "kSecKeyAlgorithmRSASignatureDigestPSSSHA384" => kstr!("RSASignatureDigestPSSSHA384"),
        "kSecKeyAlgorithmRSASignatureDigestPSSSHA512" => kstr!("RSASignatureDigestPSSSHA512"),
        "kSecKeyAlgorithmRSASignatureMessagePKCS1v15SHA1" => kstr!("RSASignatureMessagePKCS1v15SHA1"),
        "kSecKeyAlgorithmRSASignatureMessagePKCS1v15SHA256" => kstr!("RSASignatureMessagePKCS1v15SHA256"),
        "kSecKeyAlgorithmRSASignatureMessagePKCS1v15SHA384" => kstr!("RSASignatureMessagePKCS1v15SHA384"),
        "kSecKeyAlgorithmRSASignatureMessagePKCS1v15SHA512" => kstr!("RSASignatureMessagePKCS1v15SHA512"),
        "kSecKeyAlgorithmECDSASignatureDigestX962SHA1" => kstr!("ECDSASignatureDigestX962SHA1"),
        "kSecKeyAlgorithmECDSASignatureDigestX962SHA256" => kstr!("ECDSASignatureDigestX962SHA256"),
        "kSecKeyAlgorithmECDSASignatureDigestX962SHA384" => kstr!("ECDSASignatureDigestX962SHA384"),
        "kSecKeyAlgorithmECDSASignatureDigestX962SHA512" => kstr!("ECDSASignatureDigestX962SHA512"),
        "kSecKeyAlgorithmECDSASignatureMessageX962SHA256" => kstr!("ECDSASignatureMessageX962SHA256"),
        "kSecKeyAlgorithmRSAEncryptionPKCS1" => kstr!("RSAEncryptionPKCS1"),
        "kSecKeyAlgorithmRSAEncryptionOAEPSHA1" => kstr!("RSAEncryptionOAEPSHA1"),
        "kSecKeyAlgorithmRSAEncryptionOAEPSHA256" => kstr!("RSAEncryptionOAEPSHA256"),
        "kSecKeyAlgorithmECIESEncryptionStandardX963SHA1AESGCM" => kstr!("eciesEncryptionStandardX963SHA1AESGCM"),
        "kSecKeyAlgorithmECIESEncryptionStandardX963SHA224AESGCM" => kstr!("eciesEncryptionStandardX963SHA224AESGCM"),
        "kSecKeyAlgorithmECIESEncryptionStandardX963SHA256AESGCM" => kstr!("eciesEncryptionStandardX963SHA256AESGCM"),
        "kSecKeyAlgorithmECIESEncryptionStandardX963SHA384AESGCM" => kstr!("eciesEncryptionStandardX963SHA384AESGCM"),
        "kSecKeyAlgorithmECIESEncryptionStandardX963SHA512AESGCM" => kstr!("eciesEncryptionStandardX963SHA512AESGCM"),
        "kSecKeyAlgorithmECIESEncryptionStandardVariableIVX963SHA256AESGCM" => kstr!("eciesEncryptionStandardVariableIVX963SHA256AESGCM"),
        "kSecKeyAlgorithmECIESEncryptionStandardVariableIVX963SHA384AESGCM" => kstr!("eciesEncryptionStandardVariableIVX963SHA384AESGCM"),
        "kSecKeyAlgorithmECIESEncryptionStandardVariableIVX963SHA512AESGCM" => kstr!("eciesEncryptionStandardVariableIVX963SHA512AESGCM"),
        "kSecKeyAlgorithmECIESEncryptionCofactorX963SHA256AESGCM" => kstr!("eciesEncryptionCofactorX963SHA256AESGCM"),
        "kSecKeyAlgorithmECIESEncryptionCofactorVariableIVX963SHA256AESGCM" => kstr!("eciesEncryptionCofactorVariableIVX963SHA256AESGCM"),
        "kSecRandomDefault" => {
            static Z: usize = 0;
            &Z as *const usize as u64
        }
        "kSecPolicyAppleSSL" => {
            static C: AtomicU64 = AtomicU64::new(0);
            cf::export_object(&C, trust::apple_ssl_policy())
        }
        "kSecAttrProtocolHTTP" => kstr!("http"),
        "kSecAttrProtocolHTTPS" => kstr!("htps"),
        "kSecAttrProtocolHTTPProxy" => kstr!("htpx"),
        "kSecAttrProtocolHTTPSProxy" => kstr!("htsx"),
        "kSecCodeAttributeUniversalFileOffset" => kstr!("universal-file-offset"),
        "kSecOIDEmailAddress" => kstr!("1.2.840.113549.1.9.1"),
        "kSecOIDLocalityName" => kstr!("2.5.4.7"),
        "kSecOIDStateProvinceName" => kstr!("2.5.4.8"),
        "kSecUseAuthenticationUIAllow" => kstr!("u_Allow"),
        "kSecUseAuthenticationUIFail" => kstr!("u_Fail"),
        _ => return None,
    })
}

unsafe extern "C" fn sec_copy_error_message_string(status: i32, _reserved: *const std::ffi::c_void) -> CFTypeRef {
    let msg = match status {
        0 => "No error.".to_string(),
        -4 => "Function or operation not implemented.".to_string(),
        -50 => "One or more parameters passed to a function were not valid.".to_string(),
        -108 => "Failed to allocate memory.".to_string(),
        -25291 => "No keychain is available.".to_string(),
        -25293 => "The user name or passphrase you entered is not correct.".to_string(),
        -25299 => "The specified item already exists in the keychain.".to_string(),
        -25300 => "The specified item could not be found in the keychain.".to_string(),
        -25308 => "User interaction is not allowed.".to_string(),
        -26275 => "Unable to decode the provided data.".to_string(),
        -67843 => "Certificate is not trusted.".to_string(),
        other => format!("OSStatus {other}"),
    };
    crate::frameworks::corefoundation::cf::bridge::str_new(&msg, false)
}

unsafe extern "C" fn sec_trusted_app_from_path(path: *const std::ffi::c_char, out: *mut CFTypeRef) -> i32 {
    let s = if path.is_null() {
        std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
    } else {
        unsafe { std::ffi::CStr::from_ptr(path).to_string_lossy().into_owned() }
    };
    if !out.is_null() {
        unsafe { *out = crate::frameworks::corefoundation::cf::bridge::str_new(&s, false) };
    }
    OK
}

unsafe extern "C" fn sec_trusted_app_from_req(
    _desc: *const std::ffi::c_char,
    _req: CFTypeRef,
    out: *mut CFTypeRef,
) -> i32 {
    let s = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    if !out.is_null() {
        unsafe { *out = crate::frameworks::corefoundation::cf::bridge::str_new(&s, false) };
    }
    OK
}

unsafe extern "C" fn sec_access_copy_matching_acl_list(_access: CFTypeRef, _auth_tag: CFTypeRef) -> CFTypeRef {
    cf::array_new(&[])
}

unsafe extern "C" fn sec_cert_copy_common_name(cert: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return PARAM;
    }
    if cert.is_null() {
        unsafe { *out = std::ptr::null() };
        return PARAM;
    }
    // Delegate to SecCertificateCopySubjectSummary which parses the real X.509 CN via OpenSSL.
    if let Some(f_addr) = trust::lookup("SecCertificateCopySubjectSummary") {
        let f: unsafe extern "C" fn(CFTypeRef) -> CFTypeRef = unsafe { std::mem::transmute(f_addr) };
        unsafe { *out = f(cert) };
        return OK;
    }
    unsafe { *out = std::ptr::null() };
    OK
}

unsafe extern "C" fn sec_cert_copy_norm_issuer(cert: CFTypeRef) -> CFTypeRef {
    if cert.is_null() {
        return std::ptr::null();
    }
    if let Some(f_addr) = trust::lookup("SecCertificateCopyData") {
        let f: unsafe extern "C" fn(CFTypeRef) -> CFTypeRef = unsafe { std::mem::transmute(f_addr) };
        return unsafe { f(cert) };
    }
    std::ptr::null()
}

unsafe extern "C" fn sec_identity_get_type_id() -> usize {
    49
}

unsafe extern "C" fn sec_identity_set_preferred(_identity: CFTypeRef, _name: CFTypeRef, _key_usage: CFTypeRef) -> i32 {
    OK
}

unsafe extern "C" fn sec_pkcs12_import(_pkcs12: CFTypeRef, _options: CFTypeRef, items: *mut CFTypeRef) -> i32 {
    if !items.is_null() {
        unsafe { *items = cf::array_new(&[]) };
    }
    DECODE
}

unsafe extern "C" fn ssl_set_client_side_auth(_ctx: CFTypeRef, _auth: i32) -> i32 {
    OK
}

// Kerberos / GSS.framework APIs (RFC 2743 + Apple GSS extensions).
// When no Kerberos credential cache is active, gss_iter_creds yields 0 credentials cleanly.
#[repr(C)]
struct GssOidDesc {
    length: u32,
    elements: *const u8,
}
unsafe impl Sync for GssOidDesc {}
static KRB5_OID_BYTES: [u8; 9] = [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x12, 0x01, 0x02, 0x02];
static GSS_KRB5_OID: GssOidDesc = GssOidDesc {
    length: 9,
    elements: KRB5_OID_BYTES.as_ptr(),
};
static HOSTBASED_OID_BYTES: [u8; 10] = [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x12, 0x01, 0x02, 0x01, 0x04];
static GSS_HOSTBASED_OID: GssOidDesc = GssOidDesc {
    length: 10,
    elements: HOSTBASED_OID_BYTES.as_ptr(),
};

#[repr(C)]
struct GssBufferDesc {
    length: usize,
    value: *mut u8,
}

unsafe extern "C" fn gss_import_name(minor: *mut u32, _input: *const GssBufferDesc, _type: *const std::ffi::c_void, out: *mut *mut std::ffi::c_void) -> u32 {
    if !minor.is_null() { *minor = 0; }
    if !out.is_null() { *out = 1 as *mut std::ffi::c_void; }
    0
}
unsafe extern "C" fn gss_init_sec_context(minor: *mut u32, _cred: *mut std::ffi::c_void, ctx: *mut *mut std::ffi::c_void, _target: *mut std::ffi::c_void, _mech: *const std::ffi::c_void, _req: u32, _time: u32, _cb: *const std::ffi::c_void, _in_tok: *const GssBufferDesc, _act_mech: *mut *const std::ffi::c_void, out_tok: *mut GssBufferDesc, _ret_flags: *mut u32, _time_rec: *mut u32) -> u32 {
    if !minor.is_null() { *minor = 0; }
    if !ctx.is_null() { *ctx = std::ptr::null_mut(); }
    if !out_tok.is_null() { (*out_tok).length = 0; (*out_tok).value = std::ptr::null_mut(); }
    0x000d_0000 // GSS_S_FAILURE (no Kerberos ticket)
}
unsafe extern "C" fn gss_delete_sec_context(minor: *mut u32, ctx: *mut *mut std::ffi::c_void, out_tok: *mut GssBufferDesc) -> u32 {
    if !minor.is_null() { *minor = 0; }
    if !ctx.is_null() { *ctx = std::ptr::null_mut(); }
    if !out_tok.is_null() { (*out_tok).length = 0; (*out_tok).value = std::ptr::null_mut(); }
    0
}
unsafe extern "C" fn gss_release_buffer(minor: *mut u32, buf: *mut GssBufferDesc) -> u32 {
    if !minor.is_null() { *minor = 0; }
    if !buf.is_null() { (*buf).length = 0; (*buf).value = std::ptr::null_mut(); }
    0
}
unsafe extern "C" fn gss_display_status(minor: *mut u32, _status: u32, _st_type: i32, _mech: *const std::ffi::c_void, msg_ctx: *mut u32, out: *mut GssBufferDesc) -> u32 {
    if !minor.is_null() { *minor = 0; }
    if !msg_ctx.is_null() { *msg_ctx = 0; }
    if !out.is_null() { (*out).length = 0; (*out).value = std::ptr::null_mut(); }
    0
}
unsafe extern "C" fn sec_keychain_find_internet_password(_kc: CFTypeRef, _slen: u32, _srv: *const u8, _dlen: u32, _dom: *const u8, _alen: u32, _acct: *const u8, _plen: u32, _path: *const u8, _port: u16, _proto: u32, _auth: u32, pw_len: *mut u32, pw_data: *mut *mut std::ffi::c_void, item_ref: *mut CFTypeRef) -> i32 {
    if !pw_len.is_null() { *pw_len = 0; }
    if !pw_data.is_null() { *pw_data = std::ptr::null_mut(); }
    if !item_ref.is_null() { *item_ref = std::ptr::null(); }
    -25300 // errSecItemNotFound
}
unsafe extern "C" fn sec_keychain_item_copy_content(_item: CFTypeRef, _cls: *mut u32, _alist: *mut std::ffi::c_void, len: *mut u32, data: *mut *mut std::ffi::c_void) -> i32 {
    if !len.is_null() { *len = 0; }
    if !data.is_null() { *data = std::ptr::null_mut(); }
    -25300 // errSecItemNotFound
}
unsafe extern "C" fn sec_static_code_create_with_path_attrs(path: CFTypeRef, flags: u32, _attrs: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if let Some(f) = code::lookup("SecStaticCodeCreateWithPath") {
        let f: unsafe extern "C" fn(CFTypeRef, u32, *mut CFTypeRef) -> i32 = std::mem::transmute(f);
        return f(path, flags, out);
    }
    -50
}

unsafe extern "C" fn gss_iter_creds(
    minor: *mut u32,
    _flags: u32,
    _mech: *const std::ffi::c_void,
    _block: *mut u8,
) -> u32 {
    if !minor.is_null() {
        *minor = 0;
    }
    0 // GSS_S_COMPLETE (0 credentials in cache)
}
unsafe extern "C" fn gss_release_handle(minor: *mut u32, handle: *mut *mut std::ffi::c_void) -> u32 {
    if !minor.is_null() {
        *minor = 0;
    }
    if !handle.is_null() {
        *handle = std::ptr::null_mut();
    }
    0
}
unsafe extern "C" fn gss_cred_copy_name(_cred: CFTypeRef) -> CFTypeRef {
    std::ptr::null()
}
unsafe extern "C" fn gss_cred_get_lifetime(_cred: CFTypeRef) -> u32 {
    0
}
unsafe extern "C" fn gss_name_copy_display(name: CFTypeRef) -> CFTypeRef {
    if name.is_null() {
        return std::ptr::null();
    }
    crate::frameworks::corefoundation::cf::bridge::str_new("", false)
}

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    match n {
        "SecCopyErrorMessageString" => return Some(sec_copy_error_message_string as u64),
        "SecTrustedApplicationCreateFromPath" => return Some(sec_trusted_app_from_path as u64),
        "SecTrustedApplicationCreateFromRequirement" => return Some(sec_trusted_app_from_req as u64),
        "SecAccessCopyMatchingACLList" => return Some(sec_access_copy_matching_acl_list as u64),
        "SecCertificateCopyCommonName" => return Some(sec_cert_copy_common_name as u64),
        "SecCertificateCopyNormalizedIssuerSequence" => return Some(sec_cert_copy_norm_issuer as u64),
        "SecIdentityGetTypeID" => return Some(sec_identity_get_type_id as u64),
        "SecIdentitySetPreferred" => return Some(sec_identity_set_preferred as u64),
        "SecPKCS12Import" => return Some(sec_pkcs12_import as u64),
        "SSLSetClientSideAuthenticate" => return Some(ssl_set_client_side_auth as u64),
        "__gss_krb5_mechanism_oid_desc" | "_gss_krb5_mechanism_oid_desc" => {
            return Some(&GSS_KRB5_OID as *const GssOidDesc as u64)
        }
        "__gss_c_nt_hostbased_service_oid_desc" | "_gss_c_nt_hostbased_service_oid_desc" => {
            return Some(&GSS_HOSTBASED_OID as *const GssOidDesc as u64)
        }
        "gss_iter_creds" => return Some(gss_iter_creds as u64),
        "gss_import_name" => return Some(gss_import_name as u64),
        "gss_init_sec_context" => return Some(gss_init_sec_context as u64),
        "gss_delete_sec_context" => return Some(gss_delete_sec_context as u64),
        "gss_release_buffer" => return Some(gss_release_buffer as u64),
        "gss_display_status" => return Some(gss_display_status as u64),
        "gss_release_cred" | "gss_release_name" => return Some(gss_release_handle as u64),
        "SecKeychainFindInternetPassword" => return Some(sec_keychain_find_internet_password as u64),
        "SecKeychainItemCopyContent" => return Some(sec_keychain_item_copy_content as u64),
        "SecStaticCodeCreateWithPathAndAttributes" => return Some(sec_static_code_create_with_path_attrs as u64),
        "GSSCredentialCopyName" => return Some(gss_cred_copy_name as u64),
        "GSSCredentialGetLifetime" => return Some(gss_cred_get_lifetime as u64),
        "GSSNameCreateDisplayString" => return Some(gss_name_copy_display as u64),
        _ => {}
    }
    constant(n).or_else(|| item::lookup(n)).or_else(|| key::lookup(n)).or_else(|| trust::lookup(n)).or_else(|| code::lookup(n)).or_else(|| ssl::lookup(n))
}

#[cfg(test)]
mod tests {
    use super::resolve;
    use crate::frameworks::iokit;

    #[test]
    fn spotify_and_teams_security_iokit_symbols() {
        let text = include_str!("imported_syms.txt");
        let mut missing = Vec::new();
        for sym in text.lines() {
            if sym.is_empty() || sym.starts_with("_CC") {
                continue;
            }
            if resolve(sym).or_else(|| iokit::resolve(sym)).is_none() {
                missing.push(sym);
            }
        }
        assert!(missing.is_empty(), "unresolved: {missing:?}");
    }

    #[test]
    fn keychain_attr_access_and_gss_constants_are_valid_cells() {
        for sym in [
            "_kSecAttrAccess",
            "_kSecAttrIsExtractable",
            "_kSecAttrIsSensitive",
            "_kSecAttrIsModifiable",
            "_kSecACLAuthorizationDecrypt",
            "_kSecImportExportPassphrase",
            "_kSecMatchLimitAll",
            "_kSecOIDX509V1SubjectName",
            "_SSLSetClientSideAuthenticate",
            "___gss_krb5_mechanism_oid_desc",
            "_gss_iter_creds",
            "_GSSCredentialCopyName",
        ] {
            let addr = resolve(sym).unwrap_or_else(|| panic!("{sym} must resolve"));
            assert_ne!(addr, 0);
            if sym.starts_with("_kSec") {
                let cfref = unsafe { *(addr as *const *const std::ffi::c_void) };
                assert!(!cfref.is_null(), "{sym} cell must hold a non-null CFStringRef");
            }
        }
    }
}
