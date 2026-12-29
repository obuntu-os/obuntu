//! OpenSSL 3 (`libcrypto.so.3`): the calls Security and CommonCrypto use, and small
//! owners for the objects they return.

#![allow(non_camel_case_types)]

use crate::ffi::dynlib;
use std::ffi::{c_char, c_int, c_long, c_uint, c_void};

pub type P = *mut c_void;

dynlib! { "libcrypto.so.3";
    pub fn RAND_bytes(buf: *mut u8, num: c_int) -> c_int;
    pub fn SHA1(d: *const u8, n: usize, md: *mut u8) -> *mut u8;
    pub fn SHA224(d: *const u8, n: usize, md: *mut u8) -> *mut u8;
    pub fn SHA256(d: *const u8, n: usize, md: *mut u8) -> *mut u8;
    pub fn SHA384(d: *const u8, n: usize, md: *mut u8) -> *mut u8;
    pub fn SHA512(d: *const u8, n: usize, md: *mut u8) -> *mut u8;
    pub fn MD4(d: *const u8, n: usize, md: *mut u8) -> *mut u8;
    pub fn MD5(d: *const u8, n: usize, md: *mut u8) -> *mut u8;
    pub fn MD4_Init(c: P) -> c_int;
    pub fn MD4_Update(c: P, data: *const c_void, len: usize) -> c_int;
    pub fn MD4_Final(md: *mut u8, c: P) -> c_int;
    pub fn MD5_Init(c: P) -> c_int;
    pub fn MD5_Update(c: P, data: *const c_void, len: usize) -> c_int;
    pub fn MD5_Final(md: *mut u8, c: P) -> c_int;
    pub fn SHA1_Init(c: P) -> c_int;
    pub fn SHA1_Update(c: P, data: *const c_void, len: usize) -> c_int;
    pub fn SHA1_Final(md: *mut u8, c: P) -> c_int;

    pub fn EVP_sha1() -> P;
    pub fn EVP_sha224() -> P;
    pub fn EVP_sha256() -> P;
    pub fn EVP_sha384() -> P;
    pub fn EVP_sha512() -> P;

    pub fn EVP_PKEY_new() -> P;
    pub fn EVP_PKEY_free(k: P);
    pub fn EVP_PKEY_get_size(k: P) -> c_int;
    pub fn EVP_PKEY_get_bits(k: P) -> c_int;
    pub fn EVP_PKEY_get_base_id(k: P) -> c_int;
    pub fn EVP_PKEY_set1_EC_KEY(k: P, ec: P) -> c_int;
    pub fn EVP_PKEY_get1_EC_KEY(k: P) -> P;
    pub fn EVP_PKEY_CTX_new(pkey: P, engine: P) -> P;
    pub fn EVP_PKEY_CTX_new_id(id: c_int, engine: P) -> P;
    pub fn EVP_PKEY_CTX_free(c: P);
    pub fn EVP_PKEY_keygen_init(c: P) -> c_int;
    pub fn EVP_PKEY_keygen(c: P, key: *mut P) -> c_int;
    pub fn EVP_PKEY_CTX_set_rsa_keygen_bits(c: P, bits: c_int) -> c_int;
    pub fn EVP_PKEY_CTX_set_ec_paramgen_curve_nid(c: P, nid: c_int) -> c_int;
    pub fn EVP_PKEY_CTX_set_rsa_padding(c: P, pad: c_int) -> c_int;
    pub fn EVP_PKEY_CTX_set_rsa_pss_saltlen(c: P, len: c_int) -> c_int;
    pub fn EVP_PKEY_CTX_set_rsa_oaep_md(c: P, md: P) -> c_int;
    pub fn EVP_PKEY_CTX_set_signature_md(c: P, md: P) -> c_int;
    pub fn EVP_PKEY_sign_init(c: P) -> c_int;
    pub fn EVP_PKEY_sign(c: P, sig: *mut u8, siglen: *mut usize, tbs: *const u8, tbslen: usize) -> c_int;
    pub fn EVP_PKEY_verify_init(c: P) -> c_int;
    pub fn EVP_PKEY_verify(c: P, sig: *const u8, siglen: usize, tbs: *const u8, tbslen: usize) -> c_int;
    pub fn EVP_PKEY_encrypt_init(c: P) -> c_int;
    pub fn EVP_PKEY_encrypt(c: P, out: *mut u8, outlen: *mut usize, input: *const u8, inlen: usize) -> c_int;
    pub fn EVP_PKEY_decrypt_init(c: P) -> c_int;
    pub fn EVP_PKEY_decrypt(c: P, out: *mut u8, outlen: *mut usize, input: *const u8, inlen: usize) -> c_int;
    pub fn EVP_PKEY_derive_init(c: P) -> c_int;
    pub fn EVP_PKEY_derive_set_peer(c: P, peer: P) -> c_int;
    pub fn EVP_PKEY_derive(c: P, key: *mut u8, keylen: *mut usize) -> c_int;

    pub fn d2i_PUBKEY(a: *mut P, pp: *mut *const u8, len: c_long) -> P;
    pub fn i2d_PUBKEY(k: P, pp: *mut *mut u8) -> c_int;
    pub fn d2i_AutoPrivateKey(a: *mut P, pp: *mut *const u8, len: c_long) -> P;
    pub fn d2i_PublicKey(kind: c_int, a: *mut P, pp: *mut *const u8, len: c_long) -> P;
    pub fn i2d_PublicKey(k: P, pp: *mut *mut u8) -> c_int;
    pub fn i2d_PrivateKey(k: P, pp: *mut *mut u8) -> c_int;

    pub fn EC_KEY_new_by_curve_name(nid: c_int) -> P;
    pub fn EC_KEY_free(k: P);
    pub fn EC_KEY_get0_group(k: P) -> P;
    pub fn EC_KEY_get0_public_key(k: P) -> P;
    pub fn EC_KEY_get0_private_key(k: P) -> P;
    pub fn EC_KEY_set_public_key(k: P, point: P) -> c_int;
    pub fn EC_KEY_set_private_key(k: P, bn: P) -> c_int;
    pub fn EC_KEY_check_key(k: P) -> c_int;
    pub fn EC_POINT_new(group: P) -> P;
    pub fn EC_POINT_free(point: P);
    pub fn EC_POINT_oct2point(group: P, point: P, buf: *const u8, len: usize, ctx: P) -> c_int;
    pub fn EC_POINT_point2oct(group: P, point: P, form: c_int, buf: *mut u8, len: usize, ctx: P) -> usize;
    pub fn EC_GROUP_get_degree(group: P) -> c_int;
    pub fn BN_bin2bn(s: *const u8, len: c_int, ret: P) -> P;
    pub fn BN_bn2binpad(a: P, to: *mut u8, len: c_int) -> c_int;
    pub fn BN_clear_free(a: P);

    pub fn EVP_aes_128_ctr() -> P;
    pub fn EVP_aes_128_cfb128() -> P;
    pub fn EVP_aes_128_ofb() -> P;
    pub fn EVP_aes_128_cfb8() -> P;
    pub fn EVP_aes_192_ctr() -> P;
    pub fn EVP_aes_192_cfb128() -> P;
    pub fn EVP_aes_192_ofb() -> P;
    pub fn EVP_aes_192_cfb8() -> P;
    pub fn EVP_aes_256_ctr() -> P;
    pub fn EVP_aes_256_cfb128() -> P;
    pub fn EVP_aes_256_ofb() -> P;
    pub fn EVP_aes_256_cfb8() -> P;
    pub fn PKCS5_PBKDF2_HMAC(word: *const u8, word_len: c_int, salt: *const u8, salt_len: c_int, rounds: c_int, md: P, out_len: c_int, out: *mut u8) -> c_int;
    pub fn EVP_aes_128_cbc() -> P;
    pub fn EVP_aes_192_cbc() -> P;
    pub fn EVP_aes_256_cbc() -> P;
    pub fn EVP_aes_128_ecb() -> P;
    pub fn EVP_aes_192_ecb() -> P;
    pub fn EVP_aes_256_ecb() -> P;
    pub fn EVP_aes_128_gcm() -> P;
    pub fn EVP_aes_256_gcm() -> P;
    pub fn EVP_des_ede3_cbc() -> P;
    pub fn EVP_des_ede3_ecb() -> P;
    pub fn EVP_CIPHER_CTX_new() -> P;
    pub fn EVP_CIPHER_CTX_free(c: P);
    pub fn EVP_CIPHER_CTX_ctrl(c: P, kind: c_int, arg: c_int, ptr: P) -> c_int;
    pub fn EVP_CIPHER_CTX_set_padding(c: P, pad: c_int) -> c_int;
    pub fn EVP_CipherInit_ex(c: P, cipher: P, engine: P, key: *const u8, iv: *const u8, encrypt: c_int) -> c_int;
    pub fn EVP_CipherUpdate(c: P, out: *mut u8, outl: *mut c_int, input: *const u8, inl: c_int) -> c_int;
    pub fn EVP_CipherFinal_ex(c: P, out: *mut u8, outl: *mut c_int) -> c_int;

    pub fn d2i_X509(a: *mut P, pp: *mut *const u8, len: c_long) -> P;
    pub fn i2d_X509(x: P, pp: *mut *mut u8) -> c_int;
    pub fn X509_free(x: P);
    pub fn X509_get_pubkey(x: P) -> P;
    pub fn X509_get_subject_name(x: P) -> P;
    pub fn X509_get_issuer_name(x: P) -> P;
    pub fn X509_get_serialNumber(x: P) -> P;
    pub fn X509_get0_notBefore(x: P) -> P;
    pub fn X509_get0_notAfter(x: P) -> P;
    pub fn X509_get_extension_flags(x: P) -> c_uint;
    pub fn X509_get_ext_by_OBJ(x: P, obj: P, last: c_int) -> c_int;
    pub fn X509_get_ext_d2i(x: P, nid: c_int, critical: *mut c_int, idx: *mut c_int) -> P;
    pub fn X509_get1_email(x: P) -> P;
    pub fn X509_email_free(stack: P);
    pub fn i2d_X509_NAME(name: P, pp: *mut *mut u8) -> c_int;
    pub fn X509_NAME_entry_count(name: P) -> c_int;
    pub fn X509_NAME_get_entry(name: P, loc: c_int) -> P;
    pub fn X509_NAME_ENTRY_get_object(entry: P) -> P;
    pub fn X509_NAME_ENTRY_get_data(entry: P) -> P;
    pub fn ASN1_STRING_to_UTF8(out: *mut *mut u8, input: P) -> c_int;
    pub fn ASN1_STRING_get0_data(s: P) -> *const u8;
    pub fn ASN1_STRING_length(s: P) -> c_int;
    pub fn ASN1_TIME_to_tm(time: P, tm: *mut Tm) -> c_int;
    pub fn ASN1_INTEGER_to_BN(a: P, bn: P) -> P;
    pub fn BN_num_bits(a: P) -> c_int;
    pub fn BN_bn2bin(a: P, to: *mut u8) -> c_int;
    pub fn OBJ_txt2obj(s: *const c_char, no_name: c_int) -> P;
    pub fn OBJ_obj2txt(buf: *mut c_char, len: c_int, obj: P, no_name: c_int) -> c_int;
    pub fn ASN1_OBJECT_free(a: P);
    pub fn GENERAL_NAMES_free(names: P);
    pub fn GENERAL_NAME_get0_value(name: P, kind: *mut c_int) -> P;
    pub fn EXTENDED_KEY_USAGE_free(eku: P);

    pub fn X509_STORE_new() -> P;
    pub fn X509_STORE_free(s: P);
    pub fn X509_STORE_add_cert(s: P, x: P) -> c_int;
    pub fn X509_STORE_load_locations(s: P, file: *const c_char, dir: *const c_char) -> c_int;
    pub fn X509_STORE_CTX_new() -> P;
    pub fn X509_STORE_CTX_free(c: P);
    pub fn X509_STORE_CTX_init(c: P, store: P, x: P, untrusted: P) -> c_int;
    pub fn X509_STORE_CTX_get_error(c: P) -> c_int;
    pub fn X509_STORE_CTX_get0_param(c: P) -> P;
    pub fn X509_STORE_CTX_get0_chain(c: P) -> P;
    pub fn X509_VERIFY_PARAM_set1_host(p: P, name: *const c_char, len: usize) -> c_int;
    pub fn X509_VERIFY_PARAM_set1_ip_asc(p: P, ip: *const c_char) -> c_int;
    pub fn X509_VERIFY_PARAM_set_time(p: P, t: i64);
    pub fn X509_VERIFY_PARAM_set_flags(p: P, flags: std::ffi::c_ulong) -> c_int;
    pub fn X509_VERIFY_PARAM_set_purpose(p: P, purpose: c_int) -> c_int;
    pub fn X509_verify_cert(c: P) -> c_int;
    pub fn X509_verify_cert_error_string(n: c_long) -> *const c_char;

    pub fn OPENSSL_sk_new_null() -> P;
    pub fn OPENSSL_sk_push(sk: P, data: P) -> c_int;
    pub fn OPENSSL_sk_num(sk: P) -> c_int;
    pub fn OPENSSL_sk_value(sk: P, i: c_int) -> P;
    pub fn OPENSSL_sk_free(sk: P);
    pub fn CRYPTO_free(p: P, file: *const c_char, line: c_int);
    pub fn ERR_clear_error();

    pub fn d2i_PKCS12(a: *mut P, pp: *mut *const u8, len: c_long) -> P;
    pub fn PKCS12_parse(p12: P, pass: *const c_char, pkey: *mut P, cert: *mut P, ca: *mut P) -> c_int;
    pub fn PKCS12_free(p12: P);

    pub fn BIO_new_mem_buf(buf: *const c_void, len: c_int) -> P;
    pub fn BIO_free(b: P) -> c_int;
    pub fn PEM_read_bio_X509(b: P, x: *mut P, cb: P, u: P) -> P;
    pub fn PEM_read_bio_PrivateKey(b: P, x: *mut P, cb: P, u: P) -> P;
    pub fn PEM_read_bio_PUBKEY(b: P, x: *mut P, cb: P, u: P) -> P;

    pub fn d2i_CMS_ContentInfo(a: *mut P, pp: *mut *const u8, len: c_long) -> P;
    pub fn CMS_ContentInfo_free(c: P);
    pub fn CMS_verify(cms: P, certs: P, store: P, data: P, out: P, flags: c_uint) -> c_int;
    pub fn CMS_get1_certs(cms: P) -> P;
    pub fn CMS_get0_signers(cms: P) -> P;
}

/// `struct tm`, as `ASN1_TIME_to_tm` fills it.
#[repr(C)]
#[derive(Default)]
pub struct Tm {
    pub sec: c_int,
    pub min: c_int,
    pub hour: c_int,
    pub mday: c_int,
    pub mon: c_int,
    pub year: c_int,
    pub wday: c_int,
    pub yday: c_int,
    pub isdst: c_int,
    pub gmtoff: c_long,
    pub zone: usize,
}

pub const NID_RSA: c_int = 6;
pub const NID_EC: c_int = 408;
pub const NID_P256: c_int = 415;
pub const NID_P384: c_int = 715;
pub const NID_P521: c_int = 716;
pub const NID_SUBJECT_ALT_NAME: c_int = 85;
pub const NID_EXT_KEY_USAGE: c_int = 126;
pub const PAD_PKCS1: c_int = 1;
pub const PAD_NONE: c_int = 3;
pub const PAD_OAEP: c_int = 4;
pub const PAD_PSS: c_int = 6;
/// `RSA_PSS_SALTLEN_DIGEST`: the salt is as long as the hash, as Apple's PSS uses.
pub const PSS_SALT_IS_DIGEST: c_int = -1;
pub const POINT_UNCOMPRESSED: c_int = 4;

/// An OpenSSL object freed by `drop`.
pub struct Owned {
    pub ptr: P,
    free: unsafe fn(P),
}

impl Owned {
    /// `None` for a null pointer.
    pub fn new(ptr: P, free: unsafe fn(P)) -> Option<Owned> {
        (!ptr.is_null()).then_some(Owned { ptr, free })
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { (self.free)(self.ptr) }
    }
}

pub fn x509(der: &[u8]) -> Option<Owned> {
    let mut at = der.as_ptr();
    let x = unsafe { d2i_X509(std::ptr::null_mut(), &mut at, der.len() as c_long) };
    let used = at as usize - der.as_ptr() as usize;
    let x = Owned::new(x, X509_free)?;
    (used == der.len()).then_some(x)
}

pub fn public_key(spki: &[u8]) -> Option<Owned> {
    let mut at = spki.as_ptr();
    Owned::new(unsafe { d2i_PUBKEY(std::ptr::null_mut(), &mut at, spki.len() as c_long) }, EVP_PKEY_free)
}

pub fn private_key(der: &[u8]) -> Option<Owned> {
    let mut at = der.as_ptr();
    Owned::new(unsafe { d2i_AutoPrivateKey(std::ptr::null_mut(), &mut at, der.len() as c_long) }, EVP_PKEY_free)
}

/// Runs an `i2d_*` encoder: once for the length, once to write.
pub fn der(encode: unsafe fn(P, *mut *mut u8) -> c_int, object: P) -> Option<Vec<u8>> {
    if object.is_null() {
        return None;
    }
    let n = unsafe { encode(object, std::ptr::null_mut()) };
    if n <= 0 {
        return None;
    }
    let mut out = vec![0u8; n as usize];
    let mut at = out.as_mut_ptr();
    let written = unsafe { encode(object, &mut at) };
    (written > 0).then(|| {
        out.truncate(written as usize);
        out
    })
}

pub fn free_buffer(p: *mut u8) {
    unsafe { CRYPTO_free(p as P, c"obuntu".as_ptr(), 0) }
}

/// Fills `out` from the system's cryptographic generator.
pub fn random(out: &mut [u8]) -> bool {
    out.chunks_mut(1 << 30).all(|chunk| unsafe { RAND_bytes(chunk.as_mut_ptr(), chunk.len() as c_int) } == 1)
}

pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut out = [0; 20];
    unsafe { SHA1(data.as_ptr(), data.len(), out.as_mut_ptr()) };
    out
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut out = [0; 32];
    unsafe { SHA256(data.as_ptr(), data.len(), out.as_mut_ptr()) };
    out
}
