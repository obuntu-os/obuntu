//! The `kSec*` data symbols. Each is a cell holding a constant CFString; the strings are the
//! keys and values the rest of this crate reads.

use obuntu_abi_darwin::cf_extra::{CfConstString, CF_CONSTANT_STRING_CLASS_REF};
use std::collections::HashMap;
use std::ffi::{c_void, CString};
use std::sync::OnceLock;

#[rustfmt::skip]
const TABLE: &[(&str, &str)] = &[
    ("_kSecClass", "class"),
    ("_kSecClassGenericPassword", "genp"),
    ("_kSecClassInternetPassword", "inet"),
    ("_kSecClassCertificate", "cert"),
    ("_kSecClassKey", "keys"),
    ("_kSecClassIdentity", "idnt"),

    ("_kSecAttrAccess", "acls"),
    ("_kSecAttrAccessControl", "accc"),
    ("_kSecAttrAccessGroup", "agrp"),
    ("_kSecAttrAccessible", "pdmn"),
    ("_kSecAttrAccessibleWhenUnlocked", "ak"),
    ("_kSecAttrAccessibleAfterFirstUnlock", "ck"),
    ("_kSecAttrAccessibleAlways", "dk"),
    ("_kSecAttrAccessibleWhenUnlockedThisDeviceOnly", "aku"),
    ("_kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly", "cku"),
    ("_kSecAttrAccessibleAlwaysThisDeviceOnly", "dku"),
    ("_kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly", "akpu"),
    ("_kSecAttrAccount", "acct"),
    ("_kSecAttrApplicationLabel", "klbl"),
    ("_kSecAttrApplicationTag", "atag"),
    ("_kSecAttrAuthenticationType", "atyp"),
    ("_kSecAttrCanDecrypt", "decr"),
    ("_kSecAttrCanDerive", "drve"),
    ("_kSecAttrCanEncrypt", "encr"),
    ("_kSecAttrCanSign", "sign"),
    ("_kSecAttrCanUnwrap", "unwp"),
    ("_kSecAttrCanVerify", "vrfy"),
    ("_kSecAttrCanWrap", "wrap"),
    ("_kSecAttrCertificateEncoding", "cenc"),
    ("_kSecAttrCertificateType", "ctyp"),
    ("_kSecAttrComment", "icmt"),
    ("_kSecAttrCreationDate", "cdat"),
    ("_kSecAttrCreator", "crtr"),
    ("_kSecAttrDescription", "desc"),
    ("_kSecAttrEffectiveKeySize", "esiz"),
    ("_kSecAttrGeneric", "gena"),
    ("_kSecAttrIsExtractable", "extr"),
    ("_kSecAttrIsInvisible", "invi"),
    ("_kSecAttrIsModifiable", "modi"),
    ("_kSecAttrIsNegative", "nega"),
    ("_kSecAttrIsPermanent", "perm"),
    ("_kSecAttrIsSensitive", "sens"),
    ("_kSecAttrIssuer", "issr"),
    ("_kSecAttrKeyClass", "kcls"),
    ("_kSecAttrKeyClassPublic", "0"),
    ("_kSecAttrKeyClassPrivate", "1"),
    ("_kSecAttrKeyClassSymmetric", "2"),
    ("_kSecAttrKeySizeInBits", "bsiz"),
    ("_kSecAttrKeyType", "type"),
    ("_kSecAttrKeyTypeRSA", "42"),
    ("_kSecAttrKeyTypeEC", "73"),
    ("_kSecAttrKeyTypeECSECPrimeRandom", "73"),
    ("_kSecAttrLabel", "labl"),
    ("_kSecAttrModificationDate", "mdat"),
    ("_kSecAttrPath", "path"),
    ("_kSecAttrPort", "port"),
    ("_kSecAttrProtocol", "ptcl"),
    ("_kSecAttrProtocolFTP", "ftp "),
    ("_kSecAttrProtocolHTTP", "http"),
    ("_kSecAttrProtocolHTTPProxy", "htpx"),
    ("_kSecAttrProtocolHTTPS", "htps"),
    ("_kSecAttrProtocolHTTPSProxy", "htsx"),
    ("_kSecAttrPublicKeyHash", "pkhh"),
    ("_kSecAttrSecurityDomain", "sdmn"),
    ("_kSecAttrSerialNumber", "slnr"),
    ("_kSecAttrServer", "srvr"),
    ("_kSecAttrService", "svce"),
    ("_kSecAttrSubject", "subj"),
    ("_kSecAttrSubjectKeyID", "skid"),
    ("_kSecAttrSynchronizable", "sync"),
    ("_kSecAttrSynchronizableAny", "syna"),
    ("_kSecAttrTokenID", "tkid"),
    ("_kSecAttrTokenIDSecureEnclave", "com.apple.setoken"),
    ("_kSecAttrType", "type"),

    ("_kSecMatchCaseInsensitive", "m_CaseInsensitive"),
    ("_kSecMatchDiacriticInsensitive", "m_DiacriticInsensitive"),
    ("_kSecMatchEmailAddressIfPresent", "m_EmailAddressIfPresent"),
    ("_kSecMatchIssuers", "m_Issuers"),
    ("_kSecMatchItemList", "m_ItemList"),
    ("_kSecMatchLimit", "m_Limit"),
    ("_kSecMatchLimitAll", "m_LimitAll"),
    ("_kSecMatchLimitOne", "m_LimitOne"),
    ("_kSecMatchPolicy", "m_Policy"),
    ("_kSecMatchSearchList", "m_SearchList"),
    ("_kSecMatchSubjectContains", "m_SubjectContains"),
    ("_kSecMatchSubjectEndsWith", "m_SubjectEndsWith"),
    ("_kSecMatchSubjectStartsWith", "m_SubjectStartsWith"),
    ("_kSecMatchSubjectWholeString", "m_SubjectWholeString"),
    ("_kSecMatchTrustedOnly", "m_TrustedOnly"),
    ("_kSecMatchValidOnDate", "m_ValidOnDate"),
    ("_kSecMatchWidthInsensitive", "m_WidthInsensitive"),

    ("_kSecReturnAttributes", "r_Attributes"),
    ("_kSecReturnData", "r_Data"),
    ("_kSecReturnPersistentRef", "r_PersistentRef"),
    ("_kSecReturnRef", "r_Ref"),
    ("_kSecValueData", "v_Data"),
    ("_kSecValuePersistentRef", "v_PersistentRef"),
    ("_kSecValueRef", "v_Ref"),

    ("_kSecUseAuthenticationContext", "u_AuthCtx"),
    ("_kSecUseAuthenticationUI", "u_AuthUI"),
    ("_kSecUseAuthenticationUIAllow", "u_AuthUIA"),
    ("_kSecUseAuthenticationUIFail", "u_AuthUIF"),
    ("_kSecUseAuthenticationUISkip", "u_AuthUIS"),
    ("_kSecUseDataProtectionKeychain", "u_DataProtectionKeychain"),
    ("_kSecPrivateKeyAttrs", "private"),
    ("_kSecPublicKeyAttrs", "public"),

    ("_kSecPolicyAppleSSL", "1.2.840.113635.100.1.3"),
    ("_kSecPolicyAppleX509Basic", "1.2.840.113635.100.1.2"),
    ("_kSecPolicyOid", "SecPolicyOid"),
    ("_kSecPolicyName", "SecPolicyName"),
    ("_kSecPolicyClient", "SecPolicyClient"),
    ("_kSecTrustResultValue", "TrustResultValue"),
    ("_kSecTrustEvaluationDate", "TrustEvaluationDate"),

    ("_kSecImportExportPassphrase", "passphrase"),
    ("_kSecImportItemIdentity", "identity"),
    ("_kSecImportItemLabel", "label"),
    ("_kSecImportItemKeyID", "keyid"),
    ("_kSecImportItemTrust", "trust"),
    ("_kSecImportItemCertChain", "chain"),

    ("_kSecCFErrorResourceAltered", "SecCSResourceAltered"),
    ("_kSecCFErrorResourceMissing", "SecCSResourceMissing"),
    ("_kSecCodeAttributeArchitecture", "architecture"),
    ("_kSecCodeAttributeUniversalFileOffset", "universal-file-offset"),
    ("_kSecCodeInfoCertificates", "certificates"),
    ("_kSecCodeInfoDigestAlgorithm", "digest-algorithm"),
    ("_kSecCodeInfoEntitlements", "entitlements"),
    ("_kSecCodeInfoEntitlementsDict", "entitlements-dict"),
    ("_kSecCodeInfoFlags", "flags"),
    ("_kSecCodeInfoFormat", "format"),
    ("_kSecCodeInfoIdentifier", "identifier"),
    ("_kSecCodeInfoMainExecutable", "main-executable"),
    ("_kSecCodeInfoPList", "info-plist"),
    ("_kSecCodeInfoStatus", "status"),
    ("_kSecCodeInfoTeamIdentifier", "teamid"),
    ("_kSecCodeInfoUnique", "unique"),
    ("_kSecGuestAttributeAudit", "audit"),
    ("_kSecGuestAttributeDynamicCode", "dynamicCode"),
    ("_kSecGuestAttributeDynamicCodeInfoPlist", "dynamicCodeInfoPlist"),
    ("_kSecGuestAttributePid", "pid"),

    ("_kSecPropertyKeyLabel", "label"),
    ("_kSecPropertyKeyType", "type"),
    ("_kSecPropertyKeyValue", "value"),
    ("_kSecOIDCommonName", "2.5.4.3"),
    ("_kSecOIDCountryName", "2.5.4.6"),
    ("_kSecOIDLocalityName", "2.5.4.7"),
    ("_kSecOIDStateProvinceName", "2.5.4.8"),
    ("_kSecOIDOrganizationName", "2.5.4.10"),
    ("_kSecOIDOrganizationalUnitName", "2.5.4.11"),
    ("_kSecOIDEmailAddress", "1.2.840.113549.1.9.1"),
    ("_kSecOIDSubjectAltName", "2.5.29.17"),
    ("_kSecOIDExtendedKeyUsage", "2.5.29.37"),
    ("_kSecOIDX509V1SubjectName", "X509V1SubjectName"),
    ("_kSecOIDX509V1IssuerName", "X509V1IssuerName"),
    ("_kSecOIDX509V1SerialNumber", "X509V1SerialNumber"),
    ("_kSecOIDX509V1ValidityNotAfter", "X509V1ValidityNotAfter"),
    ("_kSecOIDX509V1ValidityNotBefore", "X509V1ValidityNotBefore"),
];

/// The address of a cell holding a constant CFString with `value`.
fn cell(value: &str) -> usize {
    let text: &'static CString = Box::leak(Box::new(CString::new(value).expect("no NUL")));
    let object: &'static CfConstString = Box::leak(Box::new(CfConstString {
        isa: &CF_CONSTANT_STRING_CLASS_REF,
        flags: 0x0000_07c8,
        _pad: 0,
        data: text.as_ptr() as *const c_void,
        length: value.len() as isize,
    }));
    Box::leak(Box::new(object as *const CfConstString as usize)) as *const usize as usize
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    static CELLS: OnceLock<Vec<(&'static str, usize)>> = OnceLock::new();
    let cells = CELLS.get_or_init(|| {
        let plain = TABLE.iter().copied();
        let algorithms = crate::algorithm::constants();
        let mut cells: Vec<_> = plain.chain(algorithms).map(|(name, value)| (name, cell(value))).collect();
        // `kSecRandomDefault` is a null `SecRandomRef`.
        static NO_RANDOM_REF: usize = 0;
        cells.push(("_kSecRandomDefault", &NO_RANDOM_REF as *const usize as usize));
        cells
    });
    syms.extend(cells.iter().copied());
}
