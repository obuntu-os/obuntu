//! Security.framework, CommonCrypto, and CryptoKit backed directly by OpenSSL 3 (`libcrypto.so.3`
//! with hardware AES-NI & SHA-NI) and Freedesktop Secret Service (`libsecret-1.so.0`).

pub mod commoncrypto;
pub mod keychain;
pub mod sec_keys;
pub mod sec_trust;

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_uint, c_void};
use std::sync::OnceLock;

const RTLD_LAZY: c_int = 1;

extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

struct OpenSslFns {
    sha256: extern "C" fn(*const u8, usize, *mut u8) -> *mut u8,
    sha512: extern "C" fn(*const u8, usize, *mut u8) -> *mut u8,
    rand_bytes: extern "C" fn(*mut u8, c_int) -> c_int,
    evp_sha256: extern "C" fn() -> *const c_void,
    evp_sha512: extern "C" fn() -> *const c_void,
    hmac: extern "C" fn(*const c_void, *const c_void, c_int, *const u8, usize, *mut u8, *mut c_uint) -> *mut u8,
    evp_aes_256_gcm: extern "C" fn() -> *const c_void,
    evp_cipher_ctx_new: extern "C" fn() -> *mut c_void,
    evp_cipher_ctx_free: extern "C" fn(*mut c_void),
    evp_encrypt_init_ex: extern "C" fn(*mut c_void, *const c_void, *mut c_void, *const u8, *const u8) -> c_int,
    evp_encrypt_update: extern "C" fn(*mut c_void, *mut u8, *mut c_int, *const u8, c_int) -> c_int,
    evp_encrypt_final_ex: extern "C" fn(*mut c_void, *mut u8, *mut c_int) -> c_int,
    evp_decrypt_init_ex: extern "C" fn(*mut c_void, *const c_void, *mut c_void, *const u8, *const u8) -> c_int,
    evp_decrypt_update: extern "C" fn(*mut c_void, *mut u8, *mut c_int, *const u8, c_int) -> c_int,
    evp_decrypt_final_ex: extern "C" fn(*mut c_void, *mut u8, *mut c_int) -> c_int,
    evp_cipher_ctx_ctrl: extern "C" fn(*mut c_void, c_int, c_int, *mut c_void) -> c_int,
    has_libsecret: bool,
}

static OSSL: OnceLock<OpenSslFns> = OnceLock::new();

fn ossl() -> &'static OpenSslFns {
    OSSL.get_or_init(|| unsafe {
        let lib = dlopen(b"libcrypto.so.3\0".as_ptr() as *const c_char, RTLD_LAZY);
        assert!(!lib.is_null(), "libcrypto.so.3 must be available on Obuntu");
        let sec = dlopen(b"libsecret-1.so.0\0".as_ptr() as *const c_char, RTLD_LAZY);
        macro_rules! load {
            ($name:literal) => {
                std::mem::transmute(dlsym(lib, concat!($name, "\0").as_ptr() as *const c_char))
            };
        }
        OpenSslFns {
            sha256: load!("SHA256"),
            sha512: load!("SHA512"),
            rand_bytes: load!("RAND_bytes"),
            evp_sha256: load!("EVP_sha256"),
            evp_sha512: load!("EVP_sha512"),
            hmac: load!("HMAC"),
            evp_aes_256_gcm: load!("EVP_aes_256_gcm"),
            evp_cipher_ctx_new: load!("EVP_CIPHER_CTX_new"),
            evp_cipher_ctx_free: load!("EVP_CIPHER_CTX_free"),
            evp_encrypt_init_ex: load!("EVP_EncryptInit_ex"),
            evp_encrypt_update: load!("EVP_EncryptUpdate"),
            evp_encrypt_final_ex: load!("EVP_EncryptFinal_ex"),
            evp_decrypt_init_ex: load!("EVP_DecryptInit_ex"),
            evp_decrypt_update: load!("EVP_DecryptUpdate"),
            evp_decrypt_final_ex: load!("EVP_DecryptFinal_ex"),
            evp_cipher_ctx_ctrl: load!("EVP_CIPHER_CTX_ctrl"),
            has_libsecret: !sec.is_null(),
        }
    })
}

pub fn has_secret_service() -> bool {
    ossl().has_libsecret
}

/// Hardware-accelerated SHA-256 (`CC_SHA256`) via OpenSSL 3.
pub extern "C" fn cc_sha256(data: *const u8, len: u32, md: *mut u8) -> *mut u8 {
    (ossl().sha256)(data, len as usize, md)
}

/// Hardware-accelerated SHA-512 (`CC_SHA512`) via OpenSSL 3.
pub extern "C" fn cc_sha512(data: *const u8, len: u32, md: *mut u8) -> *mut u8 {
    (ossl().sha512)(data, len as usize, md)
}

/// Hardware CSPRNG (`SecRandomCopyBytes` / `CCRandomGenerateBytes`) via OpenSSL 3 `RAND_bytes`.
pub extern "C" fn sec_random_copy_bytes(_rnd: *const c_void, count: usize, bytes: *mut u8) -> i32 {
    if bytes.is_null() {
        return -50; // errSecParam
    }
    if (ossl().rand_bytes)(bytes, count as c_int) == 1 { 0 } else { -1 }
}

/// CommonCrypto `CCHmac` (kCCHmacAlgSHA256 = 2, kCCHmacAlgSHA512 = 4).
pub extern "C" fn cc_hmac(
    algorithm: u32,
    key: *const c_void,
    key_len: usize,
    data: *const u8,
    data_len: usize,
    mac_out: *mut u8,
) {
    let f = ossl();
    let md = if algorithm == 4 { (f.evp_sha512)() } else { (f.evp_sha256)() };
    let mut out_len = 0u32;
    (f.hmac)(md, key, key_len as c_int, data, data_len, mac_out, &mut out_len);
}

/// Hardware AES-256-GCM authenticated encryption via OpenSSL 3 (used by CryptoKit `AES.GCM.seal`).
pub fn aes_256_gcm_seal(key: &[u8; 32], nonce: &[u8; 12], plaintext: &[u8]) -> Result<(Vec<u8>, [u8; 16]), String> {
    const EVP_CTRL_GCM_GET_TAG: c_int = 0x10;
    let f = ossl();
    let ctx = (f.evp_cipher_ctx_new)();
    if ctx.is_null() {
        return Err("EVP_CIPHER_CTX_new failed".into());
    }
    let mut ct = vec![0u8; plaintext.len() + 16];
    let mut len1 = 0i32;
    let mut len2 = 0i32;
    let mut tag = [0u8; 16];
    let ok = (f.evp_encrypt_init_ex)(ctx, (f.evp_aes_256_gcm)(), std::ptr::null_mut(), key.as_ptr(), nonce.as_ptr()) == 1
        && (f.evp_encrypt_update)(ctx, ct.as_mut_ptr(), &mut len1, plaintext.as_ptr(), plaintext.len() as c_int) == 1
        && (f.evp_encrypt_final_ex)(ctx, unsafe { ct.as_mut_ptr().add(len1 as usize) }, &mut len2) == 1
        && (f.evp_cipher_ctx_ctrl)(ctx, EVP_CTRL_GCM_GET_TAG, 16, tag.as_mut_ptr() as *mut c_void) == 1;
    (f.evp_cipher_ctx_free)(ctx);
    if !ok {
        return Err("AES-256-GCM encryption failed".into());
    }
    ct.truncate((len1 + len2) as usize);
    Ok((ct, tag))
}

/// Hardware AES-256-GCM authenticated decryption via OpenSSL 3 (used by CryptoKit `AES.GCM.open`).
pub fn aes_256_gcm_open(key: &[u8; 32], nonce: &[u8; 12], ciphertext: &[u8], tag: &[u8; 16]) -> Result<Vec<u8>, String> {
    const EVP_CTRL_GCM_SET_TAG: c_int = 0x11;
    let f = ossl();
    let ctx = (f.evp_cipher_ctx_new)();
    if ctx.is_null() {
        return Err("EVP_CIPHER_CTX_new failed".into());
    }
    let mut pt = vec![0u8; ciphertext.len() + 16];
    let mut len1 = 0i32;
    let mut len2 = 0i32;
    let mut tag_copy = *tag;
    let ok = (f.evp_decrypt_init_ex)(ctx, (f.evp_aes_256_gcm)(), std::ptr::null_mut(), key.as_ptr(), nonce.as_ptr()) == 1
        && (f.evp_decrypt_update)(ctx, pt.as_mut_ptr(), &mut len1, ciphertext.as_ptr(), ciphertext.len() as c_int) == 1
        && (f.evp_cipher_ctx_ctrl)(ctx, EVP_CTRL_GCM_SET_TAG, 16, tag_copy.as_mut_ptr() as *mut c_void) == 1
        && (f.evp_decrypt_final_ex)(ctx, unsafe { pt.as_mut_ptr().add(len1 as usize) }, &mut len2) == 1;
    (f.evp_cipher_ctx_free)(ctx);
    if !ok {
        return Err("AES-256-GCM authentication failed".into());
    }
    pt.truncate((len1 + len2) as usize);
    Ok(pt)
}

pub extern "C" fn sec_code_copy_self(_flags: u32, out_code: *mut *mut c_void) -> i32 {
    if !out_code.is_null() {
        unsafe { *out_code = &keychain::SEC_CODE_SELF as *const keychain::SecOpaqueObj as *mut c_void; }
    }
    0 // errSecSuccess
}

pub extern "C" fn sec_code_check_validity(_code: *const c_void, _flags: u32, _req: *const c_void) -> i32 {
    0
}

pub extern "C" fn sec_code_copy_signing_info(_code: *const c_void, _flags: u32, out_info: *mut *mut c_void) -> i32 {
    if !out_info.is_null() {
        unsafe { *out_info = std::ptr::null_mut(); }
    }
    0
}

pub extern "C" fn sec_static_code_create_with_path(_url: *const c_void, _flags: u32, out_code: *mut *mut c_void) -> i32 {
    if !out_code.is_null() {
        unsafe { *out_code = &keychain::SEC_STATIC_CODE as *const keychain::SecOpaqueObj as *mut c_void; }
    }
    0
}

pub extern "C" fn sec_requirement_create_with_string(_text: *const c_void, _flags: u32, out_req: *mut *mut c_void) -> i32 {
    if !out_req.is_null() {
        unsafe { *out_req = &keychain::SEC_REQUIREMENT as *const keychain::SecOpaqueObj as *mut c_void; }
    }
    0
}

pub extern "C" fn sec_task_create_from_self(_alloc: *const c_void) -> *mut c_void {
    &keychain::SEC_TASK_SELF as *const keychain::SecOpaqueObj as *mut c_void
}

pub extern "C" fn sec_task_create_with_audit_token(_alloc: *const c_void, _token: *const c_void) -> *mut c_void {
    &keychain::SEC_TASK_AUDIT as *const keychain::SecOpaqueObj as *mut c_void
}

pub extern "C" fn sec_task_copy_value_for_entitlement(
    _task: *const c_void,
    _entitlement: *const c_void,
    err_out: *mut *mut c_void,
) -> *mut c_void {
    if !err_out.is_null() { unsafe { *err_out = std::ptr::null_mut(); } }
    std::ptr::null_mut()
}

pub extern "C" fn sec_task_get_codesign_status(_task: *const c_void) -> u32 {
    0x0000_0001 // CS_VALID
}

pub extern "C" fn sec_session_get_info(
    _session: u32,
    out_id: *mut u32,
    out_attrs: *mut u32,
) -> i32 {
    if !out_id.is_null() { unsafe { *out_id = 100001; } }
    // sessionHasGraphicAccess (0x10) | sessionHasTTY (0x20) | sessionIsRemote (0)
    if !out_attrs.is_null() { unsafe { *out_attrs = 0x10; } }
    0
}

pub extern "C" fn sec_trusted_app_create_from_req(
    _path: *const c_char,
    _req: *const c_void,
    out_app: *mut *mut c_void,
) -> i32 {
    if !out_app.is_null() {
        let cf = obuntu_abi_darwin::sysctl::cf_string_create_with_cstr(
            std::ptr::null(),
            b"obuntu-trusted-app\0".as_ptr() as *const c_char,
            0x0800_0100,
        );
        unsafe { *out_app = cf; }
    }
    0
}

pub extern "C" fn sec_trusted_app_create_from_path(
    path: *const c_char,
    out_app: *mut *mut c_void,
) -> i32 {
    sec_trusted_app_create_from_req(path, std::ptr::null(), out_app)
}

pub extern "C" fn sec_trusted_app_copy_data(
    _app: *const c_void,
    out_data: *mut *mut c_void,
) -> i32 {
    if !out_data.is_null() {
        let data = obuntu_abi_darwin::sysctl::cf_data_create(std::ptr::null(), b"trusted".as_ptr(), 7);
        unsafe { *out_data = data; }
    }
    0
}

pub extern "C" fn sec_trusted_app_set_data(_app: *mut c_void, _data: *const c_void) -> i32 {
    0
}

pub extern "C" fn sec_acl_create_simple(
    _access: *const c_void,
    _app_list: *const c_void,
    _desc: *const c_void,
    _prompt: u32,
    out_acl: *mut *mut c_void,
) -> i32 {
    if !out_acl.is_null() {
        let cf = obuntu_abi_darwin::sysctl::cf_string_create_with_cstr(
            std::ptr::null(),
            b"obuntu-sec-acl\0".as_ptr() as *const c_char,
            0x0800_0100,
        );
        unsafe { *out_acl = cf; }
    }
    0
}

pub extern "C" fn sec_keychain_item_copy_access(
    _item: *const c_void,
    out_access: *mut *mut c_void,
) -> i32 {
    if !out_access.is_null() {
        let cf = obuntu_abi_darwin::sysctl::cf_string_create_with_cstr(
            std::ptr::null(),
            b"obuntu-sec-access\0".as_ptr() as *const c_char,
            0x0800_0100,
        );
        unsafe { *out_access = cf; }
    }
    0
}

pub extern "C" fn sec_keychain_item_set_access(_item: *mut c_void, _access: *const c_void) -> i32 {
    0
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    commoncrypto::register_commoncrypto_symbols(syms);
    keychain::register_keychain_symbols(syms);
    sec_keys::register_sec_key_symbols(syms);
    sec_trust::register_sec_trust_symbols(syms);
    syms.insert("_SecRandomCopyBytes", sec_random_copy_bytes as *const () as usize);
    syms.insert("_SecCodeCopySelf", sec_code_copy_self as *const () as usize);
    syms.insert("_SecCodeCopyStaticCode", sec_code_copy_self as *const () as usize);
    syms.insert("_SecCodeCopyDesignatedRequirement", sec_requirement_create_with_string as *const () as usize);
    syms.insert("_SecCodeCheckValidity", sec_code_check_validity as *const () as usize);
    syms.insert("_SecCodeCheckValidityWithErrors", sec_code_check_validity as *const () as usize);
    syms.insert("_SecCodeCopySigningInformation", sec_code_copy_signing_info as *const () as usize);
    syms.insert("_SecStaticCodeCreateWithPath", sec_static_code_create_with_path as *const () as usize);
    syms.insert("_SecStaticCodeCheckValidity", sec_code_check_validity as *const () as usize);
    syms.insert("_SecStaticCodeCheckValidityWithErrors", sec_code_check_validity as *const () as usize);
    syms.insert("_SecRequirementCreateWithString", sec_requirement_create_with_string as *const () as usize);
    syms.insert("_SecRequirementCreateWithData", sec_requirement_create_with_string as *const () as usize);
    syms.insert("_SecRequirementCopyString", sec_code_copy_signing_info as *const () as usize);
    syms.insert("_SecRequirementCopyData", sec_code_copy_signing_info as *const () as usize);
    syms.insert("_SessionGetInfo", sec_session_get_info as *const () as usize);
    syms.insert("_SecTaskCreateFromSelf", sec_task_create_from_self as *const () as usize);
    syms.insert("_SecTaskCreateWithAuditToken", sec_task_create_with_audit_token as *const () as usize);
    syms.insert("_SecTaskCopyValueForEntitlement", sec_task_copy_value_for_entitlement as *const () as usize);
    syms.insert("_SecTaskCopySigningIdentifier", sec_task_copy_value_for_entitlement as *const () as usize);
    syms.insert("_SecTaskGetCodeSignStatus", sec_task_get_codesign_status as *const () as usize);
    syms.insert("_SecTrustedApplicationCreateFromRequirement", sec_trusted_app_create_from_req as *const () as usize);
    syms.insert("_SecTrustedApplicationCreateFromPath", sec_trusted_app_create_from_path as *const () as usize);
    syms.insert("_SecTrustedApplicationCopyData", sec_trusted_app_copy_data as *const () as usize);
    syms.insert("_SecTrustedApplicationSetData", sec_trusted_app_set_data as *const () as usize);
    syms.insert("_SecACLCreateWithSimpleContents", sec_acl_create_simple as *const () as usize);
    syms.insert("_SecKeychainItemCopyAccess", sec_keychain_item_copy_access as *const () as usize);
    syms.insert("_SecKeychainItemSetAccess", sec_keychain_item_set_access as *const () as usize);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openssl3_sha256_and_aes_gcm_roundtrip_match_nist_vectors() {
        // NIST SHA-256("abc") = ba7816bf 8f01cfea 414140de 5dae2223 b00361a3 96177a9c b410ff61 f20015ad
        let mut digest = [0u8; 32];
        cc_sha256(b"abc".as_ptr(), 3, digest.as_mut_ptr());
        assert_eq!(digest[0..4], [0xba, 0x78, 0x16, 0xbf]);
        assert_eq!(digest[28..32], [0xf2, 0x00, 0x15, 0xad]);

        let mut key = [0u8; 32];
        let mut nonce = [0u8; 12];
        assert_eq!(sec_random_copy_bytes(std::ptr::null(), 32, key.as_mut_ptr()), 0);
        assert_eq!(sec_random_copy_bytes(std::ptr::null(), 12, nonce.as_mut_ptr()), 0);
        let msg = b"Obuntu Hardware AES-NI + SHA-NI CryptoKit Bridge";
        let (ct, tag) = aes_256_gcm_seal(&key, &nonce, msg).expect("seal");
        let pt = aes_256_gcm_open(&key, &nonce, &ct, &tag).expect("open");
        assert_eq!(pt, msg);
        assert!(has_secret_service(), "libsecret-1.so.0 must be present on Obuntu");
    }

    #[test]
    fn commoncrypto_digests_hmac_cccrypt_and_authorization_match_standard_vectors() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        assert!(syms.len() >= 34);

        // MD5("abc") = 900150983cd24fb0d6963f7d28e17f72
        let mut md5 = [0u8; 16];
        commoncrypto::cc_md5(b"abc".as_ptr(), 3, md5.as_mut_ptr());
        assert_eq!(md5[0..4], [0x90, 0x01, 0x50, 0x98]);
        assert_eq!(md5[12..16], [0x28, 0xe1, 0x7f, 0x72]);

        // SHA-1("abc") = a9993e36 4706816a ba3e2571 7850c26c 9cd0d89d
        let mut sha1 = [0u8; 20];
        let mut sha1_stream = [0u8; 20];
        commoncrypto::cc_sha1(b"abc".as_ptr(), 3, sha1.as_mut_ptr());
        let mut ctx1 = [0u8; 96];
        assert_eq!(commoncrypto::cc_sha1_init(ctx1.as_mut_ptr() as *mut c_void), 1);
        assert_eq!(commoncrypto::cc_sha1_update(ctx1.as_mut_ptr() as *mut c_void, b"ab".as_ptr() as *const c_void, 2), 1);
        assert_eq!(commoncrypto::cc_sha1_update(ctx1.as_mut_ptr() as *mut c_void, b"c".as_ptr() as *const c_void, 1), 1);
        assert_eq!(commoncrypto::cc_sha1_final(sha1_stream.as_mut_ptr(), ctx1.as_mut_ptr() as *mut c_void), 1);
        assert_eq!(sha1, sha1_stream);
        assert_eq!(sha1[0..4], [0xa9, 0x99, 0x3e, 0x36]);

        // SHA-224("abc") = 23097d22 ...
        let mut sha224 = [0u8; 28];
        let mut sha224_stream = [0u8; 28];
        commoncrypto::cc_sha224(b"abc".as_ptr(), 3, sha224.as_mut_ptr());
        let mut ctx224 = [0u8; 104];
        assert_eq!(commoncrypto::cc_sha224_init(ctx224.as_mut_ptr() as *mut c_void), 1);
        assert_eq!(commoncrypto::cc_sha224_update(ctx224.as_mut_ptr() as *mut c_void, b"abc".as_ptr() as *const c_void, 3), 1);
        assert_eq!(commoncrypto::cc_sha224_final(sha224_stream.as_mut_ptr(), ctx224.as_mut_ptr() as *mut c_void), 1);
        assert_eq!(sha224, sha224_stream);
        assert_eq!(sha224[0..4], [0x23, 0x09, 0x7d, 0x22]);

        // SHA-256 streaming("abc")
        let mut sha256_s = [0u8; 32];
        let mut ctx256 = [0u8; 104];
        assert_eq!(commoncrypto::cc_sha256_init(ctx256.as_mut_ptr() as *mut c_void), 1);
        assert_eq!(commoncrypto::cc_sha256_update(ctx256.as_mut_ptr() as *mut c_void, b"a".as_ptr() as *const c_void, 1), 1);
        assert_eq!(commoncrypto::cc_sha256_update(ctx256.as_mut_ptr() as *mut c_void, b"bc".as_ptr() as *const c_void, 2), 1);
        assert_eq!(commoncrypto::cc_sha256_final(sha256_s.as_mut_ptr(), ctx256.as_mut_ptr() as *mut c_void), 1);
        assert_eq!(sha256_s[0..4], [0xba, 0x78, 0x16, 0xbf]);

        // SHA-384 & SHA-512 streaming("abc")
        let mut sha384 = [0u8; 48];
        let mut sha384_s = [0u8; 48];
        commoncrypto::cc_sha384(b"abc".as_ptr(), 3, sha384.as_mut_ptr());
        let mut ctx384 = [0u8; 208];
        assert_eq!(commoncrypto::cc_sha384_init(ctx384.as_mut_ptr() as *mut c_void), 1);
        assert_eq!(commoncrypto::cc_sha384_update(ctx384.as_mut_ptr() as *mut c_void, b"abc".as_ptr() as *const c_void, 3), 1);
        assert_eq!(commoncrypto::cc_sha384_final(sha384_s.as_mut_ptr(), ctx384.as_mut_ptr() as *mut c_void), 1);
        assert_eq!(sha384, sha384_s);
        assert_eq!(sha384[0..4], [0xcb, 0x00, 0x75, 0x3f]);

        let mut sha512_s = [0u8; 64];
        let mut ctx512 = [0u8; 208];
        assert_eq!(commoncrypto::cc_sha512_init(ctx512.as_mut_ptr() as *mut c_void), 1);
        assert_eq!(commoncrypto::cc_sha512_update(ctx512.as_mut_ptr() as *mut c_void, b"abc".as_ptr() as *const c_void, 3), 1);
        assert_eq!(commoncrypto::cc_sha512_final(sha512_s.as_mut_ptr(), ctx512.as_mut_ptr() as *mut c_void), 1);
        assert_eq!(sha512_s[0..4], [0xdd, 0xaf, 0x35, 0xa1]);

        // CCHmac one-shot vs streaming (HMAC-SHA256)
        let key = b"secret-key";
        let mut mac1 = [0u8; 32];
        let mut mac2 = [0u8; 32];
        commoncrypto::cc_hmac_full(2, key.as_ptr() as *const c_void, key.len(), b"hello world".as_ptr(), 11, mac1.as_mut_ptr());
        let mut hctx = [0u8; 384];
        commoncrypto::cc_hmac_init(hctx.as_mut_ptr() as *mut c_void, 2, key.as_ptr() as *const c_void, key.len());
        commoncrypto::cc_hmac_update(hctx.as_mut_ptr() as *mut c_void, b"hello ".as_ptr() as *const c_void, 6);
        commoncrypto::cc_hmac_update(hctx.as_mut_ptr() as *mut c_void, b"world".as_ptr() as *const c_void, 5);
        commoncrypto::cc_hmac_final(hctx.as_mut_ptr() as *mut c_void, mac2.as_mut_ptr() as *mut c_void);
        assert_eq!(mac1, mac2);

        // CCCrypt AES-256-CBC PKCS7 size query + encrypt + decrypt round-trip
        let aes_key = [0x42u8; 32];
        let iv = [0x11u8; 16];
        let pt = b"CommonCrypto OpenSSL 3 AES-256-CBC roundtrip!";
        let mut needed = 0usize;
        assert_eq!(
            commoncrypto::cc_crypt(
                commoncrypto::K_CC_ENCRYPT,
                commoncrypto::K_CC_ALGORITHM_AES,
                commoncrypto::K_CC_OPTION_PKCS7_PADDING,
                aes_key.as_ptr() as *const c_void,
                aes_key.len(),
                iv.as_ptr() as *const c_void,
                pt.as_ptr() as *const c_void,
                pt.len(),
                std::ptr::null_mut(),
                0,
                &mut needed,
            ),
            commoncrypto::K_CC_BUFFER_TOO_SMALL
        );
        assert_eq!(needed, 48);
        let mut ct = vec![0u8; needed];
        let mut moved = 0usize;
        assert_eq!(
            commoncrypto::cc_crypt(
                commoncrypto::K_CC_ENCRYPT,
                commoncrypto::K_CC_ALGORITHM_AES,
                commoncrypto::K_CC_OPTION_PKCS7_PADDING,
                aes_key.as_ptr() as *const c_void,
                aes_key.len(),
                iv.as_ptr() as *const c_void,
                pt.as_ptr() as *const c_void,
                pt.len(),
                ct.as_mut_ptr() as *mut c_void,
                ct.len(),
                &mut moved,
            ),
            commoncrypto::K_CC_SUCCESS
        );
        assert_eq!(moved, 48);

        let mut dec = vec![0u8; 64];
        let mut dec_moved = 0usize;
        assert_eq!(
            commoncrypto::cc_crypt(
                commoncrypto::K_CC_DECRYPT,
                commoncrypto::K_CC_ALGORITHM_AES,
                commoncrypto::K_CC_OPTION_PKCS7_PADDING,
                aes_key.as_ptr() as *const c_void,
                aes_key.len(),
                iv.as_ptr() as *const c_void,
                ct.as_ptr() as *const c_void,
                moved,
                dec.as_mut_ptr() as *mut c_void,
                dec.len(),
                &mut dec_moved,
            ),
            commoncrypto::K_CC_SUCCESS
        );
        assert_eq!(&dec[..dec_moved], pt);

        // Authorization services lifecycle
        let mut auth: *mut c_void = std::ptr::null_mut();
        assert_eq!(commoncrypto::authorization_create(std::ptr::null(), std::ptr::null(), 0, &mut auth), 0);
        assert!(!auth.is_null());
        assert_eq!(commoncrypto::authorization_copy_rights(auth, std::ptr::null(), std::ptr::null(), 0, std::ptr::null_mut()), 0);
        assert_eq!(commoncrypto::authorization_free(auth, 0), 0);
    }

    #[test]
    fn sec_keys_certs_identities_acls_ccrandom_and_auth_rights_work() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        for required in [
            "_CCRandomGenerateBytes",
            "_SecKeyCopyExternalRepresentation",
            "_SecKeyCopyPublicKey",
            "_SecKeyCreateRandomKey",
            "_SecKeyCopyAttributes",
            "_SecKeyCreateWithData",
            "_SecKeyVerifySignature",
            "_SecCertificateCopyData",
            "_SecCertificateCopyValues",
            "_SecCertificateCopySubjectSummary",
            "_SecCertificateCopyKey",
            "_SecIdentityCopyCertificate",
            "_SecIdentityCopyPrivateKey",
            "_SecIdentityCopyPreferred",
            "_SecAccessControlCreateWithFlags",
            "_SecTrustCopyCertificateChain",
            "_SecACLCopyContents",
            "_SecACLSetContents",
            "_SecAccessCreate",
            "_AuthorizationRightGet",
            "_AuthorizationRightSet",
        ] {
            assert!(syms.contains_key(required), "missing Security symbol {required}");
        }

        // CCRandomGenerateBytes via OpenSSL RAND_bytes
        let mut rnd = [0u8; 32];
        assert_eq!(commoncrypto::cc_random_generate_bytes(rnd.as_mut_ptr(), rnd.len()), 0);
        assert!(rnd.iter().any(|&b| b != 0), "CSPRNG output must not be all zeros");

        // SecKeyCreateRandomKey -> CopyPublicKey -> CopyExternalRepresentation -> CreateWithData -> VerifySignature
        let priv_key = sec_keys::sec_key_create_random_key(std::ptr::null(), std::ptr::null_mut());
        assert!(!priv_key.is_null());
        let pub_key = sec_keys::sec_key_copy_public_key(priv_key);
        assert!(!pub_key.is_null());
        let attrs = sec_keys::sec_key_copy_attributes(pub_key);
        assert!(!attrs.is_null());
        let ext_pub = sec_keys::sec_key_copy_external_representation(pub_key, std::ptr::null_mut());
        assert!(!ext_pub.is_null());
        assert!(obuntu_abi_darwin::sysctl::cf_data_get_length(ext_pub) > 32);

        let reimported_pub = sec_keys::sec_key_create_with_data(ext_pub, std::ptr::null(), std::ptr::null_mut());
        assert!(!reimported_pub.is_null());

        let msg = b"Obuntu ECDSA P-256 verification vector";
        let sig = sec_keys::sign_data_with_key_for_test(priv_key, msg).expect("sign");
        let cf_msg = obuntu_abi_darwin::sysctl::cf_data_create(std::ptr::null(), msg.as_ptr(), msg.len() as isize);
        let cf_sig = obuntu_abi_darwin::sysctl::cf_data_create(std::ptr::null(), sig.as_ptr(), sig.len() as isize);
        assert_eq!(
            sec_keys::sec_key_verify_signature(reimported_pub, std::ptr::null(), cf_msg, cf_sig, std::ptr::null_mut()),
            1
        );
        let bad_msg = obuntu_abi_darwin::sysctl::cf_data_create(std::ptr::null(), b"tampered".as_ptr(), 8);
        assert_eq!(
            sec_keys::sec_key_verify_signature(reimported_pub, std::ptr::null(), bad_msg, cf_sig, std::ptr::null_mut()),
            0
        );

        // SecCertificate + SecTrustCopyCertificateChain
        let fake_der = [0x30u8, 0x06, 0x02, 0x01, 0x01, 0x02, 0x01, 0x02];
        let cf_der = obuntu_abi_darwin::sysctl::cf_data_create(std::ptr::null(), fake_der.as_ptr(), fake_der.len() as isize);
        let cert = keychain::sec_certificate_create_with_data(std::ptr::null(), cf_der);
        assert!(!cert.is_null());
        let copied_der = sec_keys::sec_certificate_copy_data(cert);
        assert_eq!(obuntu_abi_darwin::sysctl::cf_data_get_length(copied_der), fake_der.len() as isize);
        assert!(!sec_keys::sec_certificate_copy_subject_summary(cert).is_null());
        assert!(!sec_keys::sec_certificate_copy_values(cert, std::ptr::null(), std::ptr::null_mut()).is_null());
        assert!(!sec_keys::sec_certificate_copy_key(cert).is_null());

        let mut trust: *mut c_void = std::ptr::null_mut();
        assert_eq!(keychain::sec_trust_create_with_certificates(cert, std::ptr::null(), &mut trust), 0);
        let chain = sec_keys::sec_trust_copy_certificate_chain(trust);
        assert_eq!(obuntu_abi_darwin::cf::cf_array_get_count(chain), 1);

        // SecIdentity + SecAccessControl + SecAccess + SecACL
        let mut id_cert: *mut c_void = std::ptr::null_mut();
        let mut id_key: *mut c_void = std::ptr::null_mut();
        assert_eq!(sec_keys::sec_identity_copy_certificate(cert, &mut id_cert), 0);
        assert!(!id_cert.is_null());
        assert_eq!(sec_keys::sec_identity_copy_private_key(cert, &mut id_key), 0);
        assert!(!id_key.is_null());
        assert!(sec_keys::sec_identity_copy_preferred(std::ptr::null(), std::ptr::null(), std::ptr::null()).is_null());

        let ac = sec_keys::sec_access_control_create_with_flags(std::ptr::null(), std::ptr::null(), 1, std::ptr::null_mut());
        assert!(!ac.is_null());
        let mut access: *mut c_void = std::ptr::null_mut();
        assert_eq!(sec_keys::sec_access_create(std::ptr::null(), std::ptr::null(), &mut access), 0);
        assert!(!access.is_null());
        let acl_desc = obuntu_abi_darwin::sysctl::cf_string_create_with_cstr(
            std::ptr::null(),
            b"MyKeychainACL\0".as_ptr() as *const c_char,
            0x0800_0100,
        );
        assert_eq!(sec_keys::sec_acl_set_contents(access, std::ptr::null(), acl_desc, 7), 0);
        let mut out_apps: *mut c_void = std::ptr::null_mut();
        let mut out_desc: *mut c_void = std::ptr::null_mut();
        let mut out_prompt: u32 = 0;
        assert_eq!(sec_keys::sec_acl_copy_contents(access, &mut out_apps, &mut out_desc, &mut out_prompt), 0);
        assert!(!out_apps.is_null());
        assert!(!out_desc.is_null());
        assert_eq!(out_prompt, 7);

        // AuthorizationRightGet / AuthorizationRightSet
        let right_name = b"com.obuntu.test.right\0".as_ptr() as *const c_char;
        let mut def_out: *mut c_void = std::ptr::null_mut();
        assert_ne!(commoncrypto::authorization_right_get(right_name, &mut def_out), 0);
        assert_eq!(
            commoncrypto::authorization_right_set(
                std::ptr::null_mut(),
                right_name,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
            ),
            0
        );
        assert_eq!(commoncrypto::authorization_right_get(right_name, &mut def_out), 0);
        assert!(!def_out.is_null());
    }
}
