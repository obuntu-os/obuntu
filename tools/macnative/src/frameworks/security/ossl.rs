//! libcrypto calls for certificates, trust, and keys. No third-party Rust crates.

#![allow(non_camel_case_types)]

use std::ffi::c_void;

pub type P = *mut c_void;

#[link(name = "crypto")]
extern "C" {
    pub fn SHA256(d: *const u8, n: usize, md: *mut u8) -> *mut u8;
    pub fn d2i_X509(px: *mut P, pp: *mut *const u8, len: i64) -> P;
    pub fn X509_free(x: P);
    pub fn X509_up_ref(x: P) -> i32;
    pub fn i2d_X509(x: P, pp: *mut *mut u8) -> i32;
    pub fn X509_get_subject_name(x: P) -> P;
    pub fn X509_get_issuer_name(x: P) -> P;
    pub fn X509_NAME_get_text_by_NID(name: P, nid: i32, buf: *mut u8, len: i32) -> i32;
    pub fn X509_NAME_oneline(name: P, buf: *mut u8, size: i32) -> *mut u8;
    pub fn X509_get_pubkey(x: P) -> P;
    pub fn X509_STORE_new() -> P;
    pub fn X509_STORE_free(s: P);
    pub fn X509_STORE_set_default_paths(s: P) -> i32;
    pub fn X509_STORE_load_locations(s: P, file: *const u8, dir: *const u8) -> i32;
    pub fn X509_STORE_add_cert(s: P, x: P) -> i32;
    pub fn X509_STORE_CTX_new() -> P;
    pub fn X509_STORE_CTX_free(c: P);
    pub fn X509_STORE_CTX_init(c: P, store: P, x: P, chain: P) -> i32;
    pub fn X509_verify_cert(c: P) -> i32;
    pub fn X509_STORE_CTX_get_error(c: P) -> i32;
    pub fn X509_verify_cert_error_string(n: i64) -> *const u8;
    pub fn X509_STORE_CTX_get0_param(c: P) -> P;
    pub fn X509_VERIFY_PARAM_set1_host(p: P, name: *const u8, namelen: usize) -> i32;
    pub fn X509_VERIFY_PARAM_set_time(p: P, t: i64);
    pub fn OPENSSL_sk_new_null() -> P;
    pub fn OPENSSL_sk_push(sk: P, data: P) -> i32;
    pub fn OPENSSL_sk_free(sk: P);
    pub fn EVP_PKEY_new() -> P;
    pub fn EVP_PKEY_free(k: P);
    pub fn EVP_PKEY_up_ref(k: P) -> i32;
    pub fn EVP_PKEY_get_size(k: P) -> i32;
    pub fn EVP_PKEY_get_bits(k: P) -> i32;
    pub fn EVP_PKEY_get_base_id(k: P) -> i32;
    pub fn EVP_PKEY_set1_RSA(k: P, rsa: P) -> i32;
    pub fn EVP_PKEY_get1_RSA(k: P) -> P;
    pub fn EVP_PKEY_set1_EC_KEY(k: P, ec: P) -> i32;
    pub fn EVP_PKEY_get0_EC_KEY(k: P) -> P;
    pub fn d2i_PUBKEY(a: *mut P, pp: *mut *const u8, len: i64) -> P;
    pub fn i2d_PUBKEY(k: P, pp: *mut *mut u8) -> i32;
    pub fn d2i_AutoPrivateKey(a: *mut P, pp: *mut *const u8, len: i64) -> P;
    pub fn d2i_RSAPublicKey(a: *mut P, pp: *mut *const u8, len: i64) -> P;
    pub fn d2i_RSAPrivateKey(a: *mut P, pp: *mut *const u8, len: i64) -> P;
    pub fn i2d_RSAPublicKey(rsa: P, pp: *mut *mut u8) -> i32;
    pub fn i2d_RSAPrivateKey(rsa: P, pp: *mut *mut u8) -> i32;
    pub fn RSA_free(r: P);
    pub fn EVP_MD_CTX_new() -> P;
    pub fn EVP_MD_CTX_free(c: P);
    pub fn EVP_DigestSignInit(c: P, pctx: *mut P, md: P, eng: P, pkey: P) -> i32;
    pub fn EVP_DigestSign(c: P, sig: *mut u8, siglen: *mut usize, tbs: *const u8, tbslen: usize) -> i32;
    pub fn EVP_DigestVerifyInit(c: P, pctx: *mut P, md: P, eng: P, pkey: P) -> i32;
    pub fn EVP_DigestVerify(c: P, sig: *const u8, siglen: usize, tbs: *const u8, tbslen: usize) -> i32;
    pub fn EVP_DigestInit_ex(c: P, md: P, eng: P) -> i32;
    pub fn EVP_DigestUpdate(c: P, d: *const u8, cnt: usize) -> i32;
    pub fn EVP_DigestFinal_ex(c: P, md: *mut u8, s: *mut u32) -> i32;
    pub fn EVP_sha1() -> P;
    pub fn EVP_sha224() -> P;
    pub fn EVP_sha256() -> P;
    pub fn EVP_sha384() -> P;
    pub fn EVP_sha512() -> P;
    pub fn EVP_PKEY_CTX_new(pkey: P, eng: P) -> P;
    pub fn EVP_PKEY_CTX_new_id(id: i32, eng: P) -> P;
    pub fn EVP_PKEY_CTX_free(c: P);
    pub fn EVP_PKEY_derive_init(c: P) -> i32;
    pub fn EVP_PKEY_derive_set_peer(c: P, peer: P) -> i32;
    pub fn EVP_PKEY_derive(c: P, key: *mut u8, keylen: *mut usize) -> i32;
    pub fn EVP_CIPHER_CTX_new() -> P;
    pub fn EVP_CIPHER_CTX_free(c: P);
    pub fn EVP_CIPHER_CTX_ctrl(c: P, ty: i32, arg: i32, ptr: *mut c_void) -> i32;
    pub fn EVP_EncryptInit_ex(c: P, cipher: P, impl_: P, key: *const u8, iv: *const u8) -> i32;
    pub fn EVP_EncryptUpdate(c: P, out: *mut u8, outl: *mut i32, inp: *const u8, inl: i32) -> i32;
    pub fn EVP_EncryptFinal_ex(c: P, out: *mut u8, outl: *mut i32) -> i32;
    pub fn EVP_DecryptInit_ex(c: P, cipher: P, impl_: P, key: *const u8, iv: *const u8) -> i32;
    pub fn EVP_DecryptUpdate(c: P, out: *mut u8, outl: *mut i32, inp: *const u8, inl: i32) -> i32;
    pub fn EVP_DecryptFinal_ex(c: P, out: *mut u8, outl: *mut i32) -> i32;
    pub fn EVP_aes_128_gcm() -> P;
    pub fn EVP_aes_256_gcm() -> P;
    pub fn EVP_PKEY_encrypt_init(c: P) -> i32;
    pub fn EVP_PKEY_encrypt(c: P, out: *mut u8, outlen: *mut usize, inp: *const u8, inlen: usize) -> i32;
    pub fn EVP_PKEY_decrypt_init(c: P) -> i32;
    pub fn EVP_PKEY_decrypt(c: P, out: *mut u8, outlen: *mut usize, inp: *const u8, inlen: usize) -> i32;
    pub fn EVP_PKEY_sign_init(c: P) -> i32;
    pub fn EVP_PKEY_sign(c: P, sig: *mut u8, siglen: *mut usize, tbs: *const u8, tbslen: usize) -> i32;
    pub fn EVP_PKEY_verify_init(c: P) -> i32;
    pub fn EVP_PKEY_verify(c: P, sig: *const u8, siglen: usize, tbs: *const u8, tbslen: usize) -> i32;
    pub fn EVP_PKEY_keygen_init(c: P) -> i32;
    pub fn EVP_PKEY_keygen(c: P, ppkey: *mut P) -> i32;
    pub fn EVP_PKEY_CTX_set_rsa_padding(c: P, pad: i32) -> i32;
    pub fn EVP_PKEY_CTX_set_rsa_oaep_md(c: P, md: P) -> i32;
    pub fn EVP_PKEY_CTX_set_rsa_keygen_bits(c: P, bits: i32) -> i32;
    pub fn EVP_PKEY_CTX_set_signature_md(c: P, md: P) -> i32;
    pub fn EVP_PKEY_CTX_set_ec_paramgen_curve_nid(c: P, nid: i32) -> i32;
    pub fn EC_KEY_new_by_curve_name(nid: i32) -> P;
    pub fn EC_KEY_free(k: P);
    pub fn EC_KEY_get0_group(k: P) -> P;
    pub fn EC_KEY_get0_public_key(k: P) -> P;
    pub fn EC_KEY_get0_private_key(k: P) -> P;
    pub fn EC_KEY_set_public_key(k: P, pt: P) -> i32;
    pub fn EC_KEY_set_private_key(k: P, bn: P) -> i32;
    pub fn EC_POINT_new(group: P) -> P;
    pub fn EC_POINT_free(pt: P);
    pub fn EC_POINT_oct2point(group: P, pt: P, buf: *const u8, len: usize, ctx: P) -> i32;
    pub fn EC_POINT_point2oct(group: P, pt: P, form: i32, buf: *mut u8, len: usize, ctx: P) -> usize;
    pub fn EC_POINT_mul(group: P, r: P, n: P, q: P, m: P, ctx: P) -> i32;
    pub fn EC_GROUP_get_degree(group: P) -> i32;
    pub fn BN_bin2bn(s: *const u8, len: i32, ret: P) -> P;
    pub fn BN_bn2bin(a: P, to: *mut u8) -> i32;
    pub fn BN_free(a: P);
}

pub const NID_RSA: i32 = 6;
pub const NID_EC: i32 = 408;
pub const NID_P256: i32 = 415;
pub const NID_P384: i32 = 715;
pub const NID_P521: i32 = 716;
pub const NID_CN: i32 = 13;
pub const PAD_PKCS1: i32 = 1;
pub const PAD_NONE: i32 = 3;
pub const PAD_OAEP: i32 = 4;
pub const PAD_PSS: i32 = 6;
pub const POINT_UNCOMPRESSED: i32 = 4;

pub fn der_out(f: unsafe extern "C" fn(P, *mut *mut u8) -> i32, obj: P) -> Option<Vec<u8>> {
    if obj.is_null() {
        return None;
    }
    let n = unsafe { f(obj, std::ptr::null_mut()) };
    if n <= 0 {
        return None;
    }
    let mut buf = vec![0u8; n as usize];
    let mut p = buf.as_mut_ptr();
    let n2 = unsafe { f(obj, &mut p) };
    if n2 <= 0 {
        return None;
    }
    buf.truncate(n2 as usize);
    Some(buf)
}

pub fn d2i(f: unsafe extern "C" fn(*mut P, *mut *const u8, i64) -> P, bytes: &[u8]) -> P {
    let mut p = bytes.as_ptr();
    unsafe { f(std::ptr::null_mut(), &mut p, bytes.len() as i64) }
}

pub fn cstr(p: *const u8) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe { std::ffi::CStr::from_ptr(p as *const i8).to_string_lossy().into_owned() }
}

pub fn name_text(name: P) -> String {
    if name.is_null() {
        return String::new();
    }
    let mut buf = [0u8; 512];
    let n = unsafe { X509_NAME_get_text_by_NID(name, NID_CN, buf.as_mut_ptr(), buf.len() as i32) };
    if n > 0 {
        return String::from_utf8_lossy(&buf[..n as usize]).into_owned();
    }
    let mut buf = [0u8; 1024];
    let line = unsafe { X509_NAME_oneline(name, buf.as_mut_ptr(), buf.len() as i32) };
    cstr(line)
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    unsafe { SHA256(data.as_ptr(), data.len(), out.as_mut_ptr()) };
    out
}
