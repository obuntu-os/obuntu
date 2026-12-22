//! Apple `CryptoKit` framework in Rust (Darwin Swift 5 ABI), backed by real
//! Linux `libcrypto.so.3` loaded via `dlopen`.
//!
//! Implements:
//! - `CryptoKitError` (resilient `Error` enum with real case tags)
//! - `SymmetricKeySize` & `SymmetricKey` (CSPRNG via `RAND_bytes`, `ContiguousBytes`)
//! - `HashFunction` & `Digest` protocols + `SHA256`, `SHA384`, `SHA512`,
//!   `Insecure.SHA1`, `Insecure.MD5` (streaming `EVP_MD_CTX` with true value semantics)
//! - `HMAC<H>` & `HashedAuthenticationCode<H>` (streaming & one-shot via `libcrypto`)
//! - `AES.GCM` (`Nonce`, `SealedBox`, `seal`, `open`, with & without AAD)
//! - `ChaChaPoly` (`Nonce`, `SealedBox`, `seal`, `open`, with & without AAD)
//! - `P256.Signing` (`PrivateKey`, `PublicKey`, `ECDSASignature`: keygen, raw/X9.63/DER, sign & verify)
//! - `P256.KeyAgreement` (`PrivateKey`, `PublicKey`, ECDH)
//! - `Curve25519.Signing` (Ed25519) & `Curve25519.KeyAgreement` (X25519)
//! - `SharedSecret` & `HKDF<H>` (RFC 5869 HKDF-Extract/Expand & ANSI X9.63 KDF)
//! - Real `Foundation.ContiguousBytes` conformances (`Data`, `UnsafeRawBufferPointer`, `[UInt8]`, etc.)

#![allow(non_snake_case, dead_code)]

use super::abi::{self, rd32, rd64, rd8, wr32, wr64};
use super::{arena, conformance, desc, errors, generic, heap, interop, metadata, overlays, protocols, stdlib};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

// ---------------------------------------------------------------- libcrypto.so.3 via dlopen

const RTLD_LAZY: c_int = 1;
const RTLD_LOCAL: c_int = 0;

extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

type P = *mut c_void;
type CP = *const c_void;

const EVP_CTRL_AEAD_SET_IVLEN: c_int = 0x9;
const EVP_CTRL_AEAD_GET_TAG: c_int = 0x10;
const EVP_CTRL_AEAD_SET_TAG: c_int = 0x11;
const NID_P256: c_int = 415;
const POINT_CONVERSION_COMPRESSED: c_int = 2;
const POINT_CONVERSION_UNCOMPRESSED: c_int = 4;
const EVP_PKEY_X25519: c_int = 1034;
const EVP_PKEY_ED25519: c_int = 1087;

struct LibCrypto {
    rand_bytes: unsafe extern "C" fn(*mut u8, c_int) -> c_int,
    crypto_memcmp: unsafe extern "C" fn(*const u8, *const u8, usize) -> c_int,
    // Digests
    evp_md_ctx_new: unsafe extern "C" fn() -> P,
    evp_md_ctx_free: unsafe extern "C" fn(P),
    evp_md_ctx_copy_ex: unsafe extern "C" fn(P, CP) -> c_int,
    evp_digest_init_ex: unsafe extern "C" fn(P, CP, P) -> c_int,
    evp_digest_update: unsafe extern "C" fn(P, *const u8, usize) -> c_int,
    evp_digest_final_ex: unsafe extern "C" fn(P, *mut u8, *mut u32) -> c_int,
    evp_sha256: unsafe extern "C" fn() -> CP,
    evp_sha384: unsafe extern "C" fn() -> CP,
    evp_sha512: unsafe extern "C" fn() -> CP,
    evp_sha1: unsafe extern "C" fn() -> CP,
    evp_md5: unsafe extern "C" fn() -> CP,
    // HMAC
    hmac: unsafe extern "C" fn(CP, *const c_void, c_int, *const u8, usize, *mut u8, *mut u32) -> *mut u8,
    // AEAD
    evp_cipher_ctx_new: unsafe extern "C" fn() -> P,
    evp_cipher_ctx_free: unsafe extern "C" fn(P),
    evp_cipher_ctx_ctrl: unsafe extern "C" fn(P, c_int, c_int, P) -> c_int,
    evp_encrypt_init_ex: unsafe extern "C" fn(P, CP, P, *const u8, *const u8) -> c_int,
    evp_encrypt_update: unsafe extern "C" fn(P, *mut u8, *mut c_int, *const u8, c_int) -> c_int,
    evp_encrypt_final_ex: unsafe extern "C" fn(P, *mut u8, *mut c_int) -> c_int,
    evp_decrypt_init_ex: unsafe extern "C" fn(P, CP, P, *const u8, *const u8) -> c_int,
    evp_decrypt_update: unsafe extern "C" fn(P, *mut u8, *mut c_int, *const u8, c_int) -> c_int,
    evp_decrypt_final_ex: unsafe extern "C" fn(P, *mut u8, *mut c_int) -> c_int,
    evp_aes_128_gcm: unsafe extern "C" fn() -> CP,
    evp_aes_192_gcm: unsafe extern "C" fn() -> CP,
    evp_aes_256_gcm: unsafe extern "C" fn() -> CP,
    evp_chacha20_poly1305: unsafe extern "C" fn() -> CP,
    // EC / P-256
    ec_key_new_by_curve_name: unsafe extern "C" fn(c_int) -> P,
    ec_key_generate_key: unsafe extern "C" fn(P) -> c_int,
    ec_key_free: unsafe extern "C" fn(P),
    ec_key_get0_group: unsafe extern "C" fn(CP) -> CP,
    ec_key_get0_private_key: unsafe extern "C" fn(CP) -> CP,
    ec_key_get0_public_key: unsafe extern "C" fn(CP) -> CP,
    ec_key_set_private_key: unsafe extern "C" fn(P, CP) -> c_int,
    ec_key_set_public_key: unsafe extern "C" fn(P, CP) -> c_int,
    ec_point_new: unsafe extern "C" fn(CP) -> P,
    ec_point_free: unsafe extern "C" fn(P),
    ec_point_mul: unsafe extern "C" fn(CP, P, CP, CP, CP, P) -> c_int,
    ec_point_point2oct: unsafe extern "C" fn(CP, CP, c_int, *mut u8, usize, P) -> usize,
    ec_point_oct2point: unsafe extern "C" fn(CP, P, *const u8, usize, P) -> c_int,
    bn_bin2bn: unsafe extern "C" fn(*const u8, c_int, P) -> P,
    bn_bn2binpad: unsafe extern "C" fn(CP, *mut u8, c_int) -> c_int,
    bn_free: unsafe extern "C" fn(P),
    // EVP_PKEY & ECDSA / Ed25519 / X25519 / ECDH
    evp_pkey_new: unsafe extern "C" fn() -> P,
    evp_pkey_free: unsafe extern "C" fn(P),
    evp_pkey_set1_ec_key: unsafe extern "C" fn(P, P) -> c_int,
    evp_digest_sign_init: unsafe extern "C" fn(P, *mut P, CP, P, P) -> c_int,
    evp_digest_sign: unsafe extern "C" fn(P, *mut u8, *mut usize, *const u8, usize) -> c_int,
    evp_digest_verify_init: unsafe extern "C" fn(P, *mut P, CP, P, P) -> c_int,
    evp_digest_verify: unsafe extern "C" fn(P, *const u8, usize, *const u8, usize) -> c_int,
    evp_pkey_sign_init: unsafe extern "C" fn(P) -> c_int,
    evp_pkey_sign: unsafe extern "C" fn(P, *mut u8, *mut usize, *const u8, usize) -> c_int,
    evp_pkey_verify_init: unsafe extern "C" fn(P) -> c_int,
    evp_pkey_verify: unsafe extern "C" fn(P, *const u8, usize, *const u8, usize) -> c_int,
    d2i_ecdsa_sig: unsafe extern "C" fn(*mut P, *mut *const u8, i64) -> P,
    i2d_ecdsa_sig: unsafe extern "C" fn(CP, *mut *mut u8) -> c_int,
    ecdsa_sig_new: unsafe extern "C" fn() -> P,
    ecdsa_sig_free: unsafe extern "C" fn(P),
    ecdsa_sig_get0: unsafe extern "C" fn(CP, *mut CP, *mut CP),
    ecdsa_sig_set0: unsafe extern "C" fn(P, P, P) -> c_int,
    evp_pkey_new_raw_private_key: unsafe extern "C" fn(c_int, P, *const u8, usize) -> P,
    evp_pkey_new_raw_public_key: unsafe extern "C" fn(c_int, P, *const u8, usize) -> P,
    evp_pkey_get_raw_private_key: unsafe extern "C" fn(CP, *mut u8, *mut usize) -> c_int,
    evp_pkey_get_raw_public_key: unsafe extern "C" fn(CP, *mut u8, *mut usize) -> c_int,
    evp_pkey_ctx_new: unsafe extern "C" fn(P, P) -> P,
    evp_pkey_ctx_new_id: unsafe extern "C" fn(c_int, P) -> P,
    evp_pkey_ctx_free: unsafe extern "C" fn(P),
    evp_pkey_keygen_init: unsafe extern "C" fn(P) -> c_int,
    evp_pkey_keygen: unsafe extern "C" fn(P, *mut P) -> c_int,
    evp_pkey_derive_init: unsafe extern "C" fn(P) -> c_int,
    evp_pkey_derive_set_peer: unsafe extern "C" fn(P, P) -> c_int,
    evp_pkey_derive: unsafe extern "C" fn(P, *mut u8, *mut usize) -> c_int,
}

unsafe impl Send for LibCrypto {}
unsafe impl Sync for LibCrypto {}

unsafe fn sym<T>(handle: P, name: &'static CStr) -> T {
    let p = dlsym(handle, name.as_ptr());
    if p.is_null() {
        abi::fatal(&format!("CryptoKit: missing libcrypto symbol {}", name.to_string_lossy()));
    }
    std::mem::transmute_copy(&p)
}

fn ossl() -> &'static LibCrypto {
    static LIB: OnceLock<LibCrypto> = OnceLock::new();
    LIB.get_or_init(|| unsafe {
        let mut h = dlopen(c"libcrypto.so.3".as_ptr(), RTLD_LAZY | RTLD_LOCAL);
        if h.is_null() {
            h = dlopen(c"libcrypto.so".as_ptr(), RTLD_LAZY | RTLD_LOCAL);
        }
        if h.is_null() {
            abi::fatal("CryptoKit: failed to dlopen libcrypto.so.3");
        }
        LibCrypto {
            rand_bytes: sym(h, c"RAND_bytes"),
            crypto_memcmp: sym(h, c"CRYPTO_memcmp"),
            evp_md_ctx_new: sym(h, c"EVP_MD_CTX_new"),
            evp_md_ctx_free: sym(h, c"EVP_MD_CTX_free"),
            evp_md_ctx_copy_ex: sym(h, c"EVP_MD_CTX_copy_ex"),
            evp_digest_init_ex: sym(h, c"EVP_DigestInit_ex"),
            evp_digest_update: sym(h, c"EVP_DigestUpdate"),
            evp_digest_final_ex: sym(h, c"EVP_DigestFinal_ex"),
            evp_sha256: sym(h, c"EVP_sha256"),
            evp_sha384: sym(h, c"EVP_sha384"),
            evp_sha512: sym(h, c"EVP_sha512"),
            evp_sha1: sym(h, c"EVP_sha1"),
            evp_md5: sym(h, c"EVP_md5"),
            hmac: sym(h, c"HMAC"),
            evp_cipher_ctx_new: sym(h, c"EVP_CIPHER_CTX_new"),
            evp_cipher_ctx_free: sym(h, c"EVP_CIPHER_CTX_free"),
            evp_cipher_ctx_ctrl: sym(h, c"EVP_CIPHER_CTX_ctrl"),
            evp_encrypt_init_ex: sym(h, c"EVP_EncryptInit_ex"),
            evp_encrypt_update: sym(h, c"EVP_EncryptUpdate"),
            evp_encrypt_final_ex: sym(h, c"EVP_EncryptFinal_ex"),
            evp_decrypt_init_ex: sym(h, c"EVP_DecryptInit_ex"),
            evp_decrypt_update: sym(h, c"EVP_DecryptUpdate"),
            evp_decrypt_final_ex: sym(h, c"EVP_DecryptFinal_ex"),
            evp_aes_128_gcm: sym(h, c"EVP_aes_128_gcm"),
            evp_aes_192_gcm: sym(h, c"EVP_aes_192_gcm"),
            evp_aes_256_gcm: sym(h, c"EVP_aes_256_gcm"),
            evp_chacha20_poly1305: sym(h, c"EVP_chacha20_poly1305"),
            ec_key_new_by_curve_name: sym(h, c"EC_KEY_new_by_curve_name"),
            ec_key_generate_key: sym(h, c"EC_KEY_generate_key"),
            ec_key_free: sym(h, c"EC_KEY_free"),
            ec_key_get0_group: sym(h, c"EC_KEY_get0_group"),
            ec_key_get0_private_key: sym(h, c"EC_KEY_get0_private_key"),
            ec_key_get0_public_key: sym(h, c"EC_KEY_get0_public_key"),
            ec_key_set_private_key: sym(h, c"EC_KEY_set_private_key"),
            ec_key_set_public_key: sym(h, c"EC_KEY_set_public_key"),
            ec_point_new: sym(h, c"EC_POINT_new"),
            ec_point_free: sym(h, c"EC_POINT_free"),
            ec_point_mul: sym(h, c"EC_POINT_mul"),
            ec_point_point2oct: sym(h, c"EC_POINT_point2oct"),
            ec_point_oct2point: sym(h, c"EC_POINT_oct2point"),
            bn_bin2bn: sym(h, c"BN_bin2bn"),
            bn_bn2binpad: sym(h, c"BN_bn2binpad"),
            bn_free: sym(h, c"BN_free"),
            evp_pkey_new: sym(h, c"EVP_PKEY_new"),
            evp_pkey_free: sym(h, c"EVP_PKEY_free"),
            evp_pkey_set1_ec_key: sym(h, c"EVP_PKEY_set1_EC_KEY"),
            evp_digest_sign_init: sym(h, c"EVP_DigestSignInit"),
            evp_digest_sign: sym(h, c"EVP_DigestSign"),
            evp_digest_verify_init: sym(h, c"EVP_DigestVerifyInit"),
            evp_digest_verify: sym(h, c"EVP_DigestVerify"),
            evp_pkey_sign_init: sym(h, c"EVP_PKEY_sign_init"),
            evp_pkey_sign: sym(h, c"EVP_PKEY_sign"),
            evp_pkey_verify_init: sym(h, c"EVP_PKEY_verify_init"),
            evp_pkey_verify: sym(h, c"EVP_PKEY_verify"),
            d2i_ecdsa_sig: sym(h, c"d2i_ECDSA_SIG"),
            i2d_ecdsa_sig: sym(h, c"i2d_ECDSA_SIG"),
            ecdsa_sig_new: sym(h, c"ECDSA_SIG_new"),
            ecdsa_sig_free: sym(h, c"ECDSA_SIG_free"),
            ecdsa_sig_get0: sym(h, c"ECDSA_SIG_get0"),
            ecdsa_sig_set0: sym(h, c"ECDSA_SIG_set0"),
            evp_pkey_new_raw_private_key: sym(h, c"EVP_PKEY_new_raw_private_key"),
            evp_pkey_new_raw_public_key: sym(h, c"EVP_PKEY_new_raw_public_key"),
            evp_pkey_get_raw_private_key: sym(h, c"EVP_PKEY_get_raw_private_key"),
            evp_pkey_get_raw_public_key: sym(h, c"EVP_PKEY_get_raw_public_key"),
            evp_pkey_ctx_new: sym(h, c"EVP_PKEY_CTX_new"),
            evp_pkey_ctx_new_id: sym(h, c"EVP_PKEY_CTX_new_id"),
            evp_pkey_ctx_free: sym(h, c"EVP_PKEY_CTX_free"),
            evp_pkey_keygen_init: sym(h, c"EVP_PKEY_keygen_init"),
            evp_pkey_keygen: sym(h, c"EVP_PKEY_keygen"),
            evp_pkey_derive_init: sym(h, c"EVP_PKEY_derive_init"),
            evp_pkey_derive_set_peer: sym(h, c"EVP_PKEY_derive_set_peer"),
            evp_pkey_derive: sym(h, c"EVP_PKEY_derive"),
        }
    })
}

// ---------------------------------------------------------------- Low-level crypto primitives

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HashAlg {
    Sha256,
    Sha384,
    Sha512,
    Sha1,
    Md5,
}

impl HashAlg {
    fn digest_len(self) -> usize {
        match self {
            HashAlg::Sha256 => 32,
            HashAlg::Sha384 => 48,
            HashAlg::Sha512 => 64,
            HashAlg::Sha1 => 20,
            HashAlg::Md5 => 16,
        }
    }

    fn block_len(self) -> usize {
        match self {
            HashAlg::Sha256 | HashAlg::Sha1 | HashAlg::Md5 => 64,
            HashAlg::Sha384 | HashAlg::Sha512 => 128,
        }
    }

    fn evp_md(self) -> CP {
        let lib = ossl();
        unsafe {
            match self {
                HashAlg::Sha256 => (lib.evp_sha256)(),
                HashAlg::Sha384 => (lib.evp_sha384)(),
                HashAlg::Sha512 => (lib.evp_sha512)(),
                HashAlg::Sha1 => (lib.evp_sha1)(),
                HashAlg::Md5 => (lib.evp_md5)(),
            }
        }
    }
}

fn rand_bytes(n: usize) -> Vec<u8> {
    let mut out = vec![0u8; n];
    if n > 0 {
        let rc = unsafe { (ossl().rand_bytes)(out.as_mut_ptr(), n as c_int) };
        if rc != 1 {
            abi::fatal("CryptoKit: RAND_bytes failed");
        }
    }
    out
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    if a.is_empty() {
        return true;
    }
    unsafe { (ossl().crypto_memcmp)(a.as_ptr(), b.as_ptr(), a.len()) == 0 }
}

fn evp_hash_oneshot(alg: HashAlg, data: &[u8]) -> Vec<u8> {
    let lib = ossl();
    let mut out = vec![0u8; alg.digest_len()];
    let mut out_len: u32 = 0;
    unsafe {
        let ctx = (lib.evp_md_ctx_new)();
        if ctx.is_null() {
            abi::fatal("CryptoKit: EVP_MD_CTX_new failed");
        }
        (lib.evp_digest_init_ex)(ctx, alg.evp_md(), std::ptr::null_mut());
        if !data.is_empty() {
            (lib.evp_digest_update)(ctx, data.as_ptr(), data.len());
        }
        (lib.evp_digest_final_ex)(ctx, out.as_mut_ptr(), &mut out_len);
        (lib.evp_md_ctx_free)(ctx);
    }
    out.truncate(out_len as usize);
    out
}

fn evp_hmac_oneshot(alg: HashAlg, key: &[u8], data: &[u8]) -> Vec<u8> {
    let lib = ossl();
    let mut out = vec![0u8; 64];
    let mut out_len: u32 = 0;
    let key_ptr = if key.is_empty() { [0u8; 1].as_ptr() as *const c_void } else { key.as_ptr() as *const c_void };
    let data_ptr = if data.is_empty() { [0u8; 1].as_ptr() } else { data.as_ptr() };
    unsafe {
        (lib.hmac)(alg.evp_md(), key_ptr, key.len() as c_int, data_ptr, data.len(), out.as_mut_ptr(), &mut out_len);
    }
    out.truncate(out_len as usize);
    out
}

fn hkdf_extract(alg: HashAlg, salt: &[u8], ikm: &[u8]) -> Vec<u8> {
    if salt.is_empty() {
        let zeros = vec![0u8; alg.digest_len()];
        evp_hmac_oneshot(alg, &zeros, ikm)
    } else {
        evp_hmac_oneshot(alg, salt, ikm)
    }
}

fn hkdf_expand(alg: HashAlg, prk: &[u8], info: &[u8], out_len: usize) -> Vec<u8> {
    let hlen = alg.digest_len();
    let mut okm = Vec::with_capacity(out_len);
    let mut prev: Vec<u8> = Vec::new();
    let mut counter: u8 = 1;
    while okm.len() < out_len {
        let mut msg = Vec::with_capacity(prev.len() + info.len() + 1);
        msg.extend_from_slice(&prev);
        msg.extend_from_slice(info);
        msg.push(counter);
        prev = evp_hmac_oneshot(alg, prk, &msg);
        let take = (out_len - okm.len()).min(hlen);
        okm.extend_from_slice(&prev[..take]);
        counter = counter.wrapping_add(1);
    }
    okm
}

fn x963_kdf(alg: HashAlg, secret: &[u8], shared_info: &[u8], out_len: usize) -> Vec<u8> {
    let mut okm = Vec::with_capacity(out_len);
    let mut counter: u32 = 1;
    while okm.len() < out_len {
        let mut msg = Vec::with_capacity(secret.len() + 4 + shared_info.len());
        msg.extend_from_slice(secret);
        msg.extend_from_slice(&counter.to_be_bytes());
        msg.extend_from_slice(shared_info);
        let blk = evp_hash_oneshot(alg, &msg);
        let take = (out_len - okm.len()).min(blk.len());
        okm.extend_from_slice(&blk[..take]);
        counter += 1;
    }
    okm
}

/// Real AEAD seal (AES-128/192/256-GCM or ChaCha20-Poly1305) via libcrypto.
fn aead_seal(cipher: CP, key: &[u8], nonce: &[u8], plaintext: &[u8], aad: &[u8]) -> Result<(Vec<u8>, [u8; 16]), u32> {
    let lib = ossl();
    unsafe {
        let ctx = (lib.evp_cipher_ctx_new)();
        if ctx.is_null() {
            return Err(ERR_UNDERLYING);
        }
        let mut ok = (lib.evp_encrypt_init_ex)(ctx, cipher, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) == 1;
        if ok {
            ok = (lib.evp_cipher_ctx_ctrl)(ctx, EVP_CTRL_AEAD_SET_IVLEN, nonce.len() as c_int, std::ptr::null_mut()) == 1;
        }
        if ok {
            ok = (lib.evp_encrypt_init_ex)(ctx, std::ptr::null(), std::ptr::null_mut(), key.as_ptr(), nonce.as_ptr()) == 1;
        }
        let mut outl: c_int = 0;
        if ok && !aad.is_empty() {
            ok = (lib.evp_encrypt_update)(ctx, std::ptr::null_mut(), &mut outl, aad.as_ptr(), aad.len() as c_int) == 1;
        }
        let mut ct = vec![0u8; plaintext.len() + 16];
        let mut written: usize = 0;
        if ok && !plaintext.is_empty() {
            ok = (lib.evp_encrypt_update)(ctx, ct.as_mut_ptr(), &mut outl, plaintext.as_ptr(), plaintext.len() as c_int) == 1;
            if ok {
                written = outl as usize;
            }
        }
        let mut finl: c_int = 0;
        if ok {
            ok = (lib.evp_encrypt_final_ex)(ctx, ct.as_mut_ptr().add(written), &mut finl) == 1;
            if ok {
                written += finl as usize;
            }
        }
        let mut tag = [0u8; 16];
        if ok {
            ok = (lib.evp_cipher_ctx_ctrl)(ctx, EVP_CTRL_AEAD_GET_TAG, 16, tag.as_mut_ptr() as P) == 1;
        }
        (lib.evp_cipher_ctx_free)(ctx);
        if !ok {
            return Err(ERR_UNDERLYING);
        }
        ct.truncate(written);
        Ok((ct, tag))
    }
}

/// Real AEAD open (AES-128/192/256-GCM or ChaCha20-Poly1305) via libcrypto.
fn aead_open(cipher: CP, key: &[u8], nonce: &[u8], ciphertext: &[u8], tag: &[u8], aad: &[u8]) -> Result<Vec<u8>, u32> {
    if tag.len() != 16 {
        return Err(ERR_INCORRECT_PARAM_SIZE);
    }
    let lib = ossl();
    unsafe {
        let ctx = (lib.evp_cipher_ctx_new)();
        if ctx.is_null() {
            return Err(ERR_UNDERLYING);
        }
        let mut ok = (lib.evp_decrypt_init_ex)(ctx, cipher, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) == 1;
        if ok {
            ok = (lib.evp_cipher_ctx_ctrl)(ctx, EVP_CTRL_AEAD_SET_IVLEN, nonce.len() as c_int, std::ptr::null_mut()) == 1;
        }
        if ok {
            ok = (lib.evp_decrypt_init_ex)(ctx, std::ptr::null(), std::ptr::null_mut(), key.as_ptr(), nonce.as_ptr()) == 1;
        }
        let mut outl: c_int = 0;
        if ok && !aad.is_empty() {
            ok = (lib.evp_decrypt_update)(ctx, std::ptr::null_mut(), &mut outl, aad.as_ptr(), aad.len() as c_int) == 1;
        }
        let mut pt = vec![0u8; ciphertext.len() + 16];
        let mut written: usize = 0;
        if ok && !ciphertext.is_empty() {
            ok = (lib.evp_decrypt_update)(ctx, pt.as_mut_ptr(), &mut outl, ciphertext.as_ptr(), ciphertext.len() as c_int) == 1;
            if ok {
                written = outl as usize;
            }
        }
        let mut tag_copy = [0u8; 16];
        tag_copy.copy_from_slice(tag);
        if ok {
            ok = (lib.evp_cipher_ctx_ctrl)(ctx, EVP_CTRL_AEAD_SET_TAG, 16, tag_copy.as_mut_ptr() as P) == 1;
        }
        let mut finl: c_int = 0;
        let auth_ok = if ok {
            (lib.evp_decrypt_final_ex)(ctx, pt.as_mut_ptr().add(written), &mut finl) == 1
        } else {
            false
        };
        (lib.evp_cipher_ctx_free)(ctx);
        if !auth_ok {
            return Err(ERR_AUTH_FAILURE);
        }
        written += finl as usize;
        pt.truncate(written);
        Ok(pt)
    }
}

fn aes_gcm_cipher_for_key(key: &[u8]) -> Result<CP, u32> {
    let lib = ossl();
    unsafe {
        match key.len() {
            16 => Ok((lib.evp_aes_128_gcm)()),
            24 => Ok((lib.evp_aes_192_gcm)()),
            32 => Ok((lib.evp_aes_256_gcm)()),
            _ => Err(ERR_INCORRECT_KEY_SIZE),
        }
    }
}

// ---------------------------------------------------------------- P-256 & Curve25519 helpers

#[derive(Clone)]
struct P256KeyPair {
    priv_raw: [u8; 32],
    pub_x963: [u8; 65],       // 0x04 || x(32) || y(32)
    pub_compressed: [u8; 33], // 0x02/0x03 || x(32)
}

impl P256KeyPair {
    fn generate(compact_representable: bool) -> Result<Self, u32> {
        let lib = ossl();
        for _ in 0..64 {
            unsafe {
                let ec = (lib.ec_key_new_by_curve_name)(NID_P256);
                if ec.is_null() {
                    return Err(ERR_UNDERLYING);
                }
                let ok = (lib.ec_key_generate_key)(ec) == 1;
                if !ok {
                    (lib.ec_key_free)(ec);
                    return Err(ERR_UNDERLYING);
                }
                let group = (lib.ec_key_get0_group)(ec);
                let priv_bn = (lib.ec_key_get0_private_key)(ec);
                let pub_pt = (lib.ec_key_get0_public_key)(ec);
                let mut priv_raw = [0u8; 32];
                let mut pub_x963 = [0u8; 65];
                let mut pub_compressed = [0u8; 33];
                let n1 = (lib.bn_bn2binpad)(priv_bn, priv_raw.as_mut_ptr(), 32);
                let n2 = (lib.ec_point_point2oct)(group, pub_pt, POINT_CONVERSION_UNCOMPRESSED, pub_x963.as_mut_ptr(), 65, std::ptr::null_mut());
                let n3 = (lib.ec_point_point2oct)(group, pub_pt, POINT_CONVERSION_COMPRESSED, pub_compressed.as_mut_ptr(), 33, std::ptr::null_mut());
                (lib.ec_key_free)(ec);
                if n1 == 32 && n2 == 65 && n3 == 33 {
                    // Compact representation requires even Y coordinate (compressed prefix 0x02).
                    if !compact_representable || pub_compressed[0] == 0x02 {
                        return Ok(P256KeyPair { priv_raw, pub_x963, pub_compressed });
                    }
                }
            }
        }
        Err(ERR_UNDERLYING)
    }

    fn from_raw_private(raw: &[u8]) -> Result<Self, u32> {
        if raw.len() != 32 {
            return Err(ERR_INCORRECT_KEY_SIZE);
        }
        if raw.iter().all(|&b| b == 0) {
            return Err(ERR_INCORRECT_PARAM_SIZE);
        }
        let lib = ossl();
        unsafe {
            let ec = (lib.ec_key_new_by_curve_name)(NID_P256);
            if ec.is_null() {
                return Err(ERR_UNDERLYING);
            }
            let group = (lib.ec_key_get0_group)(ec);
            let bn = (lib.bn_bin2bn)(raw.as_ptr(), 32, std::ptr::null_mut());
            let pt = (lib.ec_point_new)(group);
            let mut ok = !bn.is_null() && !pt.is_null();
            if ok {
                ok = (lib.ec_point_mul)(group, pt, bn, std::ptr::null(), std::ptr::null(), std::ptr::null_mut()) == 1;
            }
            let mut pub_x963 = [0u8; 65];
            let mut pub_compressed = [0u8; 33];
            if ok {
                let n2 = (lib.ec_point_point2oct)(group, pt, POINT_CONVERSION_UNCOMPRESSED, pub_x963.as_mut_ptr(), 65, std::ptr::null_mut());
                let n3 = (lib.ec_point_point2oct)(group, pt, POINT_CONVERSION_COMPRESSED, pub_compressed.as_mut_ptr(), 33, std::ptr::null_mut());
                ok = n2 == 65 && n3 == 33;
            }
            if !pt.is_null() {
                (lib.ec_point_free)(pt);
            }
            if !bn.is_null() {
                (lib.bn_free)(bn);
            }
            (lib.ec_key_free)(ec);
            if !ok {
                return Err(ERR_INCORRECT_PARAM_SIZE);
            }
            let mut priv_raw = [0u8; 32];
            priv_raw.copy_from_slice(raw);
            Ok(P256KeyPair { priv_raw, pub_x963, pub_compressed })
        }
    }

    fn from_x963(x963: &[u8]) -> Result<Self, u32> {
        if x963.len() != 97 || x963[0] != 0x04 {
            return Err(ERR_INCORRECT_PARAM_SIZE);
        }
        let kp = Self::from_raw_private(&x963[65..97])?;
        if kp.pub_x963 != x963[0..65] {
            return Err(ERR_INCORRECT_PARAM_SIZE);
        }
        Ok(kp)
    }

    fn to_evp_pkey(&self) -> Result<P, u32> {
        let lib = ossl();
        unsafe {
            let ec = (lib.ec_key_new_by_curve_name)(NID_P256);
            if ec.is_null() {
                return Err(ERR_UNDERLYING);
            }
            let group = (lib.ec_key_get0_group)(ec);
            let bn = (lib.bn_bin2bn)(self.priv_raw.as_ptr(), 32, std::ptr::null_mut());
            let pt = (lib.ec_point_new)(group);
            let ok = !bn.is_null()
                && !pt.is_null()
                && (lib.ec_point_oct2point)(group, pt, self.pub_x963.as_ptr(), 65, std::ptr::null_mut()) == 1
                && (lib.ec_key_set_private_key)(ec, bn) == 1
                && (lib.ec_key_set_public_key)(ec, pt) == 1;
            if !pt.is_null() {
                (lib.ec_point_free)(pt);
            }
            if !bn.is_null() {
                (lib.bn_free)(bn);
            }
            if !ok {
                (lib.ec_key_free)(ec);
                return Err(ERR_UNDERLYING);
            }
            let pkey = (lib.evp_pkey_new)();
            if pkey.is_null() || (lib.evp_pkey_set1_ec_key)(pkey, ec) != 1 {
                (lib.ec_key_free)(ec);
                if !pkey.is_null() {
                    (lib.evp_pkey_free)(pkey);
                }
                return Err(ERR_UNDERLYING);
            }
            (lib.ec_key_free)(ec);
            Ok(pkey)
        }
    }
}

#[derive(Clone)]
struct P256Public {
    pub_x963: [u8; 65],
    pub_compressed: [u8; 33],
}

impl P256Public {
    fn from_octets(bytes: &[u8]) -> Result<Self, u32> {
        let mut x963_buf = Vec::with_capacity(65);
        let oct = match bytes.len() {
            64 => {
                x963_buf.push(0x04);
                x963_buf.extend_from_slice(bytes);
                x963_buf.as_slice()
            }
            65 | 33 => bytes,
            _ => return Err(ERR_INCORRECT_PARAM_SIZE),
        };
        let lib = ossl();
        unsafe {
            let ec = (lib.ec_key_new_by_curve_name)(NID_P256);
            if ec.is_null() {
                return Err(ERR_UNDERLYING);
            }
            let group = (lib.ec_key_get0_group)(ec);
            let pt = (lib.ec_point_new)(group);
            let mut pub_x963 = [0u8; 65];
            let mut pub_compressed = [0u8; 33];
            let ok = !pt.is_null()
                && (lib.ec_point_oct2point)(group, pt, oct.as_ptr(), oct.len(), std::ptr::null_mut()) == 1
                && (lib.ec_point_point2oct)(group, pt, POINT_CONVERSION_UNCOMPRESSED, pub_x963.as_mut_ptr(), 65, std::ptr::null_mut()) == 65
                && (lib.ec_point_point2oct)(group, pt, POINT_CONVERSION_COMPRESSED, pub_compressed.as_mut_ptr(), 33, std::ptr::null_mut()) == 33;
            if !pt.is_null() {
                (lib.ec_point_free)(pt);
            }
            (lib.ec_key_free)(ec);
            if !ok {
                return Err(ERR_INCORRECT_PARAM_SIZE);
            }
            Ok(P256Public { pub_x963, pub_compressed })
        }
    }

    fn to_evp_pkey(&self) -> Result<P, u32> {
        let lib = ossl();
        unsafe {
            let ec = (lib.ec_key_new_by_curve_name)(NID_P256);
            if ec.is_null() {
                return Err(ERR_UNDERLYING);
            }
            let group = (lib.ec_key_get0_group)(ec);
            let pt = (lib.ec_point_new)(group);
            let ok = !pt.is_null()
                && (lib.ec_point_oct2point)(group, pt, self.pub_x963.as_ptr(), 65, std::ptr::null_mut()) == 1
                && (lib.ec_key_set_public_key)(ec, pt) == 1;
            if !pt.is_null() {
                (lib.ec_point_free)(pt);
            }
            if !ok {
                (lib.ec_key_free)(ec);
                return Err(ERR_UNDERLYING);
            }
            let pkey = (lib.evp_pkey_new)();
            if pkey.is_null() || (lib.evp_pkey_set1_ec_key)(pkey, ec) != 1 {
                (lib.ec_key_free)(ec);
                if !pkey.is_null() {
                    (lib.evp_pkey_free)(pkey);
                }
                return Err(ERR_UNDERLYING);
            }
            (lib.ec_key_free)(ec);
            Ok(pkey)
        }
    }
}

fn ecdsa_der_to_raw(der: &[u8]) -> Result<[u8; 64], u32> {
    let lib = ossl();
    unsafe {
        let mut p = der.as_ptr();
        let sig = (lib.d2i_ecdsa_sig)(std::ptr::null_mut(), &mut p, der.len() as i64);
        if sig.is_null() {
            return Err(ERR_INCORRECT_PARAM_SIZE);
        }
        let mut r: CP = std::ptr::null();
        let mut s: CP = std::ptr::null();
        (lib.ecdsa_sig_get0)(sig, &mut r, &mut s);
        let mut raw = [0u8; 64];
        let n1 = (lib.bn_bn2binpad)(r, raw.as_mut_ptr(), 32);
        let n2 = (lib.bn_bn2binpad)(s, raw.as_mut_ptr().add(32), 32);
        (lib.ecdsa_sig_free)(sig);
        if n1 == 32 && n2 == 32 {
            Ok(raw)
        } else {
            Err(ERR_UNDERLYING)
        }
    }
}

fn ecdsa_raw_to_der(raw: &[u8]) -> Result<Vec<u8>, u32> {
    if raw.len() != 64 {
        return Err(ERR_INCORRECT_PARAM_SIZE);
    }
    let lib = ossl();
    unsafe {
        let sig = (lib.ecdsa_sig_new)();
        if sig.is_null() {
            return Err(ERR_UNDERLYING);
        }
        let r = (lib.bn_bin2bn)(raw.as_ptr(), 32, std::ptr::null_mut());
        let s = (lib.bn_bin2bn)(raw.as_ptr().add(32), 32, std::ptr::null_mut());
        if r.is_null() || s.is_null() || (lib.ecdsa_sig_set0)(sig, r, s) != 1 {
            if !r.is_null() {
                (lib.bn_free)(r);
            }
            if !s.is_null() {
                (lib.bn_free)(s);
            }
            (lib.ecdsa_sig_free)(sig);
            return Err(ERR_UNDERLYING);
        }
        let n = (lib.i2d_ecdsa_sig)(sig, std::ptr::null_mut());
        if n <= 0 {
            (lib.ecdsa_sig_free)(sig);
            return Err(ERR_UNDERLYING);
        }
        let mut der = vec![0u8; n as usize];
        let mut outp = der.as_mut_ptr();
        let n2 = (lib.i2d_ecdsa_sig)(sig, &mut outp);
        (lib.ecdsa_sig_free)(sig);
        if n2 <= 0 {
            return Err(ERR_UNDERLYING);
        }
        der.truncate(n2 as usize);
        Ok(der)
    }
}

fn p256_sign_data(kp: &P256KeyPair, data: &[u8]) -> Result<([u8; 64], Vec<u8>), u32> {
    let lib = ossl();
    let pkey = kp.to_evp_pkey()?;
    let res = unsafe {
        let mctx = (lib.evp_md_ctx_new)();
        if mctx.is_null() {
            (lib.evp_pkey_free)(pkey);
            return Err(ERR_UNDERLYING);
        }
        let mut sig_len: usize = 0;
        let mut ok = (lib.evp_digest_sign_init)(mctx, std::ptr::null_mut(), (lib.evp_sha256)(), std::ptr::null_mut(), pkey) == 1;
        let data_ptr = if data.is_empty() { [0u8; 1].as_ptr() } else { data.as_ptr() };
        if ok {
            ok = (lib.evp_digest_sign)(mctx, std::ptr::null_mut(), &mut sig_len, data_ptr, data.len()) == 1;
        }
        let mut der = vec![0u8; sig_len];
        if ok {
            ok = (lib.evp_digest_sign)(mctx, der.as_mut_ptr(), &mut sig_len, data_ptr, data.len()) == 1;
        }
        (lib.evp_md_ctx_free)(mctx);
        (lib.evp_pkey_free)(pkey);
        if !ok {
            return Err(ERR_UNDERLYING);
        }
        der.truncate(sig_len);
        let raw = ecdsa_der_to_raw(&der)?;
        Ok((raw, der))
    };
    res
}

fn p256_sign_digest(kp: &P256KeyPair, digest: &[u8]) -> Result<([u8; 64], Vec<u8>), u32> {
    let lib = ossl();
    let pkey = kp.to_evp_pkey()?;
    unsafe {
        let pctx = (lib.evp_pkey_ctx_new)(pkey, std::ptr::null_mut());
        if pctx.is_null() {
            (lib.evp_pkey_free)(pkey);
            return Err(ERR_UNDERLYING);
        }
        let mut sig_len: usize = 0;
        let mut ok = (lib.evp_pkey_sign_init)(pctx) == 1;
        if ok {
            ok = (lib.evp_pkey_sign)(pctx, std::ptr::null_mut(), &mut sig_len, digest.as_ptr(), digest.len()) == 1;
        }
        let mut der = vec![0u8; sig_len];
        if ok {
            ok = (lib.evp_pkey_sign)(pctx, der.as_mut_ptr(), &mut sig_len, digest.as_ptr(), digest.len()) == 1;
        }
        (lib.evp_pkey_ctx_free)(pctx);
        (lib.evp_pkey_free)(pkey);
        if !ok {
            return Err(ERR_UNDERLYING);
        }
        der.truncate(sig_len);
        let raw = ecdsa_der_to_raw(&der)?;
        Ok((raw, der))
    }
}

fn p256_verify_data(pk: &P256Public, der: &[u8], data: &[u8]) -> bool {
    let lib = ossl();
    let Ok(pkey) = pk.to_evp_pkey() else { return false };
    unsafe {
        let mctx = (lib.evp_md_ctx_new)();
        if mctx.is_null() {
            (lib.evp_pkey_free)(pkey);
            return false;
        }
        let data_ptr = if data.is_empty() { [0u8; 1].as_ptr() } else { data.as_ptr() };
        let ok = (lib.evp_digest_verify_init)(mctx, std::ptr::null_mut(), (lib.evp_sha256)(), std::ptr::null_mut(), pkey) == 1
            && (lib.evp_digest_verify)(mctx, der.as_ptr(), der.len(), data_ptr, data.len()) == 1;
        (lib.evp_md_ctx_free)(mctx);
        (lib.evp_pkey_free)(pkey);
        ok
    }
}

fn p256_verify_digest(pk: &P256Public, der: &[u8], digest: &[u8]) -> bool {
    let lib = ossl();
    let Ok(pkey) = pk.to_evp_pkey() else { return false };
    unsafe {
        let pctx = (lib.evp_pkey_ctx_new)(pkey, std::ptr::null_mut());
        if pctx.is_null() {
            (lib.evp_pkey_free)(pkey);
            return false;
        }
        let ok = (lib.evp_pkey_verify_init)(pctx) == 1
            && (lib.evp_pkey_verify)(pctx, der.as_ptr(), der.len(), digest.as_ptr(), digest.len()) == 1;
        (lib.evp_pkey_ctx_free)(pctx);
        (lib.evp_pkey_free)(pkey);
        ok
    }
}

fn p256_ecdh(priv_kp: &P256KeyPair, peer_pk: &P256Public) -> Result<Vec<u8>, u32> {
    let lib = ossl();
    let pkey = priv_kp.to_evp_pkey()?;
    let peer = match peer_pk.to_evp_pkey() {
        Ok(p) => p,
        Err(e) => {
            unsafe { (lib.evp_pkey_free)(pkey) };
            return Err(e);
        }
    };
    unsafe {
        let ctx = (lib.evp_pkey_ctx_new)(pkey, std::ptr::null_mut());
        let mut out_len: usize = 0;
        let mut ok = !ctx.is_null()
            && (lib.evp_pkey_derive_init)(ctx) == 1
            && (lib.evp_pkey_derive_set_peer)(ctx, peer) == 1
            && (lib.evp_pkey_derive)(ctx, std::ptr::null_mut(), &mut out_len) == 1;
        let mut secret = vec![0u8; out_len];
        if ok {
            ok = (lib.evp_pkey_derive)(ctx, secret.as_mut_ptr(), &mut out_len) == 1;
        }
        if !ctx.is_null() {
            (lib.evp_pkey_ctx_free)(ctx);
        }
        (lib.evp_pkey_free)(peer);
        (lib.evp_pkey_free)(pkey);
        if !ok {
            return Err(ERR_UNDERLYING);
        }
        secret.truncate(out_len);
        Ok(secret)
    }
}

fn raw_pkey_keygen(nid: c_int) -> Result<([u8; 32], [u8; 32]), u32> {
    let lib = ossl();
    unsafe {
        let ctx = (lib.evp_pkey_ctx_new_id)(nid, std::ptr::null_mut());
        if ctx.is_null() {
            return Err(ERR_UNDERLYING);
        }
        let mut pkey: P = std::ptr::null_mut();
        let ok = (lib.evp_pkey_keygen_init)(ctx) == 1 && (lib.evp_pkey_keygen)(ctx, &mut pkey) == 1 && !pkey.is_null();
        (lib.evp_pkey_ctx_free)(ctx);
        if !ok {
            return Err(ERR_UNDERLYING);
        }
        let mut priv_k = [0u8; 32];
        let mut pub_k = [0u8; 32];
        let mut priv_len: usize = 32;
        let mut pub_len: usize = 32;
        let ok2 = (lib.evp_pkey_get_raw_private_key)(pkey, priv_k.as_mut_ptr(), &mut priv_len) == 1
            && (lib.evp_pkey_get_raw_public_key)(pkey, pub_k.as_mut_ptr(), &mut pub_len) == 1
            && priv_len == 32
            && pub_len == 32;
        (lib.evp_pkey_free)(pkey);
        if ok2 {
            Ok((priv_k, pub_k))
        } else {
            Err(ERR_UNDERLYING)
        }
    }
}

fn raw_pkey_pub_from_priv(nid: c_int, priv_bytes: &[u8]) -> Result<([u8; 32], [u8; 32]), u32> {
    if priv_bytes.len() != 32 {
        return Err(ERR_INCORRECT_KEY_SIZE);
    }
    let lib = ossl();
    unsafe {
        let pkey = (lib.evp_pkey_new_raw_private_key)(nid, std::ptr::null_mut(), priv_bytes.as_ptr(), 32);
        if pkey.is_null() {
            return Err(ERR_INCORRECT_PARAM_SIZE);
        }
        let mut pub_k = [0u8; 32];
        let mut pub_len: usize = 32;
        let ok = (lib.evp_pkey_get_raw_public_key)(pkey, pub_k.as_mut_ptr(), &mut pub_len) == 1 && pub_len == 32;
        (lib.evp_pkey_free)(pkey);
        if ok {
            let mut priv_k = [0u8; 32];
            priv_k.copy_from_slice(priv_bytes);
            Ok((priv_k, pub_k))
        } else {
            Err(ERR_UNDERLYING)
        }
    }
}

fn ed25519_sign(priv_k: &[u8; 32], data: &[u8]) -> Result<Vec<u8>, u32> {
    let lib = ossl();
    unsafe {
        let pkey = (lib.evp_pkey_new_raw_private_key)(EVP_PKEY_ED25519, std::ptr::null_mut(), priv_k.as_ptr(), 32);
        if pkey.is_null() {
            return Err(ERR_UNDERLYING);
        }
        let mctx = (lib.evp_md_ctx_new)();
        let mut sig_len: usize = 64;
        let mut sig = vec![0u8; 64];
        let data_ptr = if data.is_empty() { [0u8; 1].as_ptr() } else { data.as_ptr() };
        let ok = !mctx.is_null()
            && (lib.evp_digest_sign_init)(mctx, std::ptr::null_mut(), std::ptr::null(), std::ptr::null_mut(), pkey) == 1
            && (lib.evp_digest_sign)(mctx, sig.as_mut_ptr(), &mut sig_len, data_ptr, data.len()) == 1;
        if !mctx.is_null() {
            (lib.evp_md_ctx_free)(mctx);
        }
        (lib.evp_pkey_free)(pkey);
        if !ok {
            return Err(ERR_UNDERLYING);
        }
        sig.truncate(sig_len);
        Ok(sig)
    }
}

fn ed25519_verify(pub_k: &[u8; 32], sig: &[u8], data: &[u8]) -> bool {
    if sig.len() != 64 {
        return false;
    }
    let lib = ossl();
    unsafe {
        let pkey = (lib.evp_pkey_new_raw_public_key)(EVP_PKEY_ED25519, std::ptr::null_mut(), pub_k.as_ptr(), 32);
        if pkey.is_null() {
            return false;
        }
        let mctx = (lib.evp_md_ctx_new)();
        let data_ptr = if data.is_empty() { [0u8; 1].as_ptr() } else { data.as_ptr() };
        let ok = !mctx.is_null()
            && (lib.evp_digest_verify_init)(mctx, std::ptr::null_mut(), std::ptr::null(), std::ptr::null_mut(), pkey) == 1
            && (lib.evp_digest_verify)(mctx, sig.as_ptr(), sig.len(), data_ptr, data.len()) == 1;
        if !mctx.is_null() {
            (lib.evp_md_ctx_free)(mctx);
        }
        (lib.evp_pkey_free)(pkey);
        ok
    }
}

fn x25519_derive(priv_k: &[u8; 32], peer_pub: &[u8; 32]) -> Result<Vec<u8>, u32> {
    let lib = ossl();
    unsafe {
        let pkey = (lib.evp_pkey_new_raw_private_key)(EVP_PKEY_X25519, std::ptr::null_mut(), priv_k.as_ptr(), 32);
        let peer = (lib.evp_pkey_new_raw_public_key)(EVP_PKEY_X25519, std::ptr::null_mut(), peer_pub.as_ptr(), 32);
        if pkey.is_null() || peer.is_null() {
            if !pkey.is_null() {
                (lib.evp_pkey_free)(pkey);
            }
            if !peer.is_null() {
                (lib.evp_pkey_free)(peer);
            }
            return Err(ERR_INCORRECT_PARAM_SIZE);
        }
        let ctx = (lib.evp_pkey_ctx_new)(pkey, std::ptr::null_mut());
        let mut out_len: usize = 32;
        let mut secret = vec![0u8; 32];
        let ok = !ctx.is_null()
            && (lib.evp_pkey_derive_init)(ctx) == 1
            && (lib.evp_pkey_derive_set_peer)(ctx, peer) == 1
            && (lib.evp_pkey_derive)(ctx, secret.as_mut_ptr(), &mut out_len) == 1;
        if !ctx.is_null() {
            (lib.evp_pkey_ctx_free)(ctx);
        }
        (lib.evp_pkey_free)(peer);
        (lib.evp_pkey_free)(pkey);
        if !ok {
            return Err(ERR_UNDERLYING);
        }
        secret.truncate(out_len);
        Ok(secret)
    }
}

// ---------------------------------------------------------------- Object Handle Store

/// Streaming `EVP_MD_CTX` wrapper with real copy & drop semantics.
struct HashCtx {
    alg: HashAlg,
    ctx: P,
}

unsafe impl Send for HashCtx {}

impl HashCtx {
    fn new(alg: HashAlg) -> Self {
        let lib = ossl();
        let ctx = unsafe {
            let c = (lib.evp_md_ctx_new)();
            if c.is_null() {
                abi::fatal("CryptoKit: EVP_MD_CTX_new failed");
            }
            (lib.evp_digest_init_ex)(c, alg.evp_md(), std::ptr::null_mut());
            c
        };
        HashCtx { alg, ctx }
    }

    fn clone_ctx(&self) -> Self {
        let lib = ossl();
        let ctx = unsafe {
            let c = (lib.evp_md_ctx_new)();
            if c.is_null() {
                abi::fatal("CryptoKit: EVP_MD_CTX_new failed");
            }
            (lib.evp_md_ctx_copy_ex)(c, self.ctx);
            c
        };
        HashCtx { alg: self.alg, ctx }
    }

    fn update(&mut self, bytes: &[u8]) {
        if !bytes.is_empty() {
            unsafe {
                (ossl().evp_digest_update)(self.ctx, bytes.as_ptr(), bytes.len());
            }
        }
    }

    fn finalize(&self) -> Vec<u8> {
        let copy = self.clone_ctx();
        let mut out = vec![0u8; self.alg.digest_len()];
        let mut out_len: u32 = 0;
        unsafe {
            (ossl().evp_digest_final_ex)(copy.ctx, out.as_mut_ptr(), &mut out_len);
        }
        out.truncate(out_len as usize);
        out
    }
}

impl Drop for HashCtx {
    fn drop(&mut self) {
        if !self.ctx.is_null() {
            unsafe {
                (ossl().evp_md_ctx_free)(self.ctx);
            }
            self.ctx = std::ptr::null_mut();
        }
    }
}

#[derive(Clone)]
struct SealedBoxData {
    nonce: Vec<u8>,
    ciphertext: Vec<u8>,
    tag: [u8; 16],
}

#[derive(Clone)]
struct EcdsaSigData {
    raw: [u8; 64],
    der: Vec<u8>,
}

#[derive(Clone)]
struct HmacStreamData {
    alg: HashAlg,
    key: Vec<u8>,
    buf: Vec<u8>,
}

enum CryptoObj {
    Bytes(Arc<Vec<u8>>), // SymmetricKey, Nonce, SharedSecret
    Hash(HashCtx),       // SHA256, SHA384, SHA512, SHA1, MD5
    Hmac(HmacStreamData),
    SealedBox(Arc<SealedBoxData>),
    P256Priv(Arc<P256KeyPair>),
    P256Pub(Arc<P256Public>),
    P256Sig(Arc<EcdsaSigData>),
    Curve25519Priv { priv_k: [u8; 32], pub_k: [u8; 32] },
    Curve25519Pub([u8; 32]),
}

impl CryptoObj {
    fn clone_value(&self) -> Self {
        match self {
            CryptoObj::Bytes(b) => CryptoObj::Bytes(Arc::clone(b)),
            CryptoObj::Hash(h) => CryptoObj::Hash(h.clone_ctx()),
            CryptoObj::Hmac(h) => CryptoObj::Hmac(h.clone()),
            CryptoObj::SealedBox(s) => CryptoObj::SealedBox(Arc::clone(s)),
            CryptoObj::P256Priv(k) => CryptoObj::P256Priv(Arc::clone(k)),
            CryptoObj::P256Pub(k) => CryptoObj::P256Pub(Arc::clone(k)),
            CryptoObj::P256Sig(s) => CryptoObj::P256Sig(Arc::clone(s)),
            CryptoObj::Curve25519Priv { priv_k, pub_k } => CryptoObj::Curve25519Priv { priv_k: *priv_k, pub_k: *pub_k },
            CryptoObj::Curve25519Pub(p) => CryptoObj::Curve25519Pub(*p),
        }
    }
}

static NEXT_HANDLE: AtomicU64 = AtomicU64::new(1);

fn objs() -> &'static Mutex<HashMap<u64, CryptoObj>> {
    static M: OnceLock<Mutex<HashMap<u64, CryptoObj>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn insert_obj(obj: CryptoObj) -> u64 {
    let id = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
    objs().lock().unwrap().insert(id, obj);
    id
}

fn get_bytes_obj(id: u64) -> Option<Arc<Vec<u8>>> {
    let g = objs().lock().unwrap();
    match g.get(&id) {
        Some(CryptoObj::Bytes(b)) => Some(Arc::clone(b)),
        _ => None,
    }
}

fn get_sealed_box(id: u64) -> Option<Arc<SealedBoxData>> {
    let g = objs().lock().unwrap();
    match g.get(&id) {
        Some(CryptoObj::SealedBox(b)) => Some(Arc::clone(b)),
        _ => None,
    }
}

fn get_p256_priv(id: u64) -> Option<Arc<P256KeyPair>> {
    let g = objs().lock().unwrap();
    match g.get(&id) {
        Some(CryptoObj::P256Priv(k)) => Some(Arc::clone(k)),
        _ => None,
    }
}

fn get_p256_pub(id: u64) -> Option<Arc<P256Public>> {
    let g = objs().lock().unwrap();
    match g.get(&id) {
        Some(CryptoObj::P256Pub(k)) => Some(Arc::clone(k)),
        _ => None,
    }
}

fn get_p256_sig(id: u64) -> Option<Arc<EcdsaSigData>> {
    let g = objs().lock().unwrap();
    match g.get(&id) {
        Some(CryptoObj::P256Sig(s)) => Some(Arc::clone(s)),
        _ => None,
    }
}

fn get_c25519_priv(id: u64) -> Option<([u8; 32], [u8; 32])> {
    let g = objs().lock().unwrap();
    match g.get(&id) {
        Some(CryptoObj::Curve25519Priv { priv_k, pub_k }) => Some((*priv_k, *pub_k)),
        _ => None,
    }
}

fn get_c25519_pub(id: u64) -> Option<[u8; 32]> {
    let g = objs().lock().unwrap();
    match g.get(&id) {
        Some(CryptoObj::Curve25519Pub(p)) => Some(*p),
        _ => None,
    }
}

// Handle-backed resilient 8-byte VWT (true Swift value semantics, leak-free, UAF-impossible)

extern "C" fn vw_handle_destroy(p: u64, _md: u64) {
    if p < 0x1000 {
        return;
    }
    let id = rd64(p);
    if id != 0 {
        objs().lock().unwrap().remove(&id);
    }
}

extern "C" fn vw_handle_init_copy(dst: u64, src: u64, _md: u64) -> u64 {
    let id = if src >= 0x1000 { rd64(src) } else { 0 };
    let new_id = if id != 0 {
        let mut g = objs().lock().unwrap();
        if let Some(cloned) = g.get(&id).map(|o| o.clone_value()) {
            let nid = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
            g.insert(nid, cloned);
            nid
        } else {
            0
        }
    } else {
        0
    };
    if dst >= 0x1000 {
        wr64(dst, new_id);
    }
    dst
}

extern "C" fn vw_handle_assign_copy(dst: u64, src: u64, md: u64) -> u64 {
    if dst == src {
        return dst;
    }
    let old = if dst >= 0x1000 { rd64(dst) } else { 0 };
    vw_handle_init_copy(dst, src, md);
    if old != 0 {
        objs().lock().unwrap().remove(&old);
    }
    dst
}

extern "C" fn vw_handle_init_take(dst: u64, src: u64, _md: u64) -> u64 {
    if dst >= 0x1000 && src >= 0x1000 {
        wr64(dst, rd64(src));
    }
    dst
}

extern "C" fn vw_handle_assign_take(dst: u64, src: u64, _md: u64) -> u64 {
    if dst == src {
        return dst;
    }
    if dst >= 0x1000 && src >= 0x1000 {
        let old = rd64(dst);
        wr64(dst, rd64(src));
        if old != 0 {
            objs().lock().unwrap().remove(&old);
        }
    }
    dst
}

fn handle_vwt() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| {
        let mut spec = metadata::pod_spec(8, 7);
        spec.destroy = vw_handle_destroy as usize as u64;
        spec.copy = vw_handle_init_copy as usize as u64;
        spec.assign_copy = vw_handle_assign_copy as usize as u64;
        spec.take = vw_handle_init_take as usize as u64;
        spec.assign_take = vw_handle_assign_take as usize as u64;
        spec.flags_extra = metadata::F_NON_POD;
        metadata::make_vwt(spec)
    })
}

fn pod8_vwt() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| metadata::make_vwt(metadata::pod_spec(8, 7)))
}

fn pod_vwt(size: usize) -> u64 {
    metadata::make_vwt(metadata::pod_spec(size, 7))
}

fn write_handle_result(f: &mut abi::Frame, id: u64) {
    if f.indirect != 0 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}

fn read_handle_arg(p: u64) -> u64 {
    if p >= 0x1000 { rd64(p) } else { p }
}

// ---------------------------------------------------------------- CryptoKitError

const ERR_UNDERLYING: u32 = 0;
const ERR_INCORRECT_KEY_SIZE: u32 = 1;
const ERR_INCORRECT_PARAM_SIZE: u32 = 2;
const ERR_AUTH_FAILURE: u32 = 3;
const ERR_UNWRAP_FAILURE: u32 = 4;
const ERR_INVALID_PARAM: u32 = 5;

extern "C" fn ck_err_get_tag(val: u64, _md: u64) -> u32 {
    if val >= 0x1000 { rd32(val + 8) } else { 0 }
}
extern "C" fn ck_err_project(_val: u64, _md: u64) {}
extern "C" fn ck_err_inject_tag(val: u64, tag: u32, _md: u64) {
    if val >= 0x1000 {
        wr32(val + 8, tag);
    }
}

fn ck_err_vwt() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| {
        let v = arena::alloc(metadata::ENUM_VWT_SIZE, 16);
        let mut spec = metadata::pod_spec(16, 7);
        spec.flags_extra |= metadata::F_HAS_ENUM_WITNESSES;
        metadata::write_vwt(v, spec);
        wr64(v + metadata::VW_GET_ENUM_TAG, ck_err_get_tag as *const () as u64);
        wr64(v + metadata::VW_PROJECT_ENUM, ck_err_project as *const () as u64);
        wr64(v + metadata::VW_INJECT_ENUM, ck_err_inject_tag as *const () as u64);
        v
    })
}

fn t_cryptokit_error() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("CryptoKit", "CryptoKitError", true, ck_err_vwt()))
}

fn conf_cryptokit_error() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| stdlib::make_conformance_desc(stdlib::proto_error(), t_cryptokit_error().0, &[0; 8]))
}

fn wt_cryptokit_error() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| conformance::swift_getWitnessTable(conf_cryptokit_error(), t_cryptokit_error().1, 0))
}

fn tag_cell(tag: u32) -> u64 {
    let c = arena::alloc(8, 8);
    wr32(c, tag);
    c
}

fn tag_err_underlying() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| tag_cell(ERR_UNDERLYING)) }
fn tag_err_key_size() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| tag_cell(ERR_INCORRECT_KEY_SIZE)) }
fn tag_err_param_size() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| tag_cell(ERR_INCORRECT_PARAM_SIZE)) }
fn tag_err_auth_fail() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| tag_cell(ERR_AUTH_FAILURE)) }
fn tag_err_unwrap_fail() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| tag_cell(ERR_UNWRAP_FAILURE)) }
fn tag_err_invalid_param() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| tag_cell(ERR_INVALID_PARAM)) }

fn throw_ck_error(f: &mut abi::Frame, tag: u32, code: i32) {
    let ep = errors::swift_allocError(t_cryptokit_error().1, wt_cryptokit_error(), 0, 0);
    if ep.value >= 0x1000 {
        wr32(ep.value, code as u32);
        wr32(ep.value + 8, tag);
    }
    f.error = ep.error;
}

// ---------------------------------------------------------------- Protocols

pub fn proto_contiguous_bytes() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("Foundation", "ContiguousBytes", 8, false, 0))
}

pub fn proto_data_protocol() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("Foundation", "DataProtocol", 16, false, 0))
}

pub fn proto_hash_function() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("CryptoKit", "HashFunction", 16, false, 0))
}

pub fn proto_digest() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("CryptoKit", "Digest", 16, false, 0))
}

pub fn proto_mac() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("CryptoKit", "MessageAuthenticationCode", 16, false, 0))
}

// ---------------------------------------------------------------- Nominal Types

macro_rules! def_ck_type {
    ($fn_name:ident, $name:expr, $vwt:expr) => {
        fn $fn_name() -> (u64, u64) {
            static T: OnceLock<(u64, u64)> = OnceLock::new();
            *T.get_or_init(|| stdlib::make_value_type("CryptoKit", $name, false, $vwt))
        }
    };
}

def_ck_type!(t_sym_key_size, "SymmetricKeySize", pod8_vwt());
def_ck_type!(t_sym_key, "SymmetricKey", handle_vwt());
def_ck_type!(t_sha256, "SHA256", handle_vwt());
def_ck_type!(t_sha384, "SHA384", handle_vwt());
def_ck_type!(t_sha512, "SHA512", handle_vwt());
def_ck_type!(t_sha1, "Insecure.SHA1", handle_vwt());
def_ck_type!(t_md5, "Insecure.MD5", handle_vwt());

fn vwt_digest32() -> u64 { static V: OnceLock<u64> = OnceLock::new(); *V.get_or_init(|| pod_vwt(32)) }
fn vwt_digest48() -> u64 { static V: OnceLock<u64> = OnceLock::new(); *V.get_or_init(|| pod_vwt(48)) }
fn vwt_digest64() -> u64 { static V: OnceLock<u64> = OnceLock::new(); *V.get_or_init(|| pod_vwt(64)) }
fn vwt_digest20() -> u64 { static V: OnceLock<u64> = OnceLock::new(); *V.get_or_init(|| pod_vwt(24)) }
fn vwt_digest16() -> u64 { static V: OnceLock<u64> = OnceLock::new(); *V.get_or_init(|| pod_vwt(16)) }
fn vwt_hmac_code() -> u64 { static V: OnceLock<u64> = OnceLock::new(); *V.get_or_init(|| pod_vwt(72)) }

def_ck_type!(t_sha256_digest, "SHA256Digest", vwt_digest32());
def_ck_type!(t_sha384_digest, "SHA384Digest", vwt_digest48());
def_ck_type!(t_sha512_digest, "SHA512Digest", vwt_digest64());
def_ck_type!(t_sha1_digest, "Insecure.SHA1Digest", vwt_digest20());
def_ck_type!(t_md5_digest, "Insecure.MD5Digest", vwt_digest16());

def_ck_type!(t_aes_gcm_nonce, "AES.GCM.Nonce", handle_vwt());
def_ck_type!(t_aes_gcm_sealed_box, "AES.GCM.SealedBox", handle_vwt());
def_ck_type!(t_chacha_nonce, "ChaChaPoly.Nonce", handle_vwt());
def_ck_type!(t_chacha_sealed_box, "ChaChaPoly.SealedBox", handle_vwt());

def_ck_type!(t_p256_sign_priv, "P256.Signing.PrivateKey", handle_vwt());
def_ck_type!(t_p256_sign_pub, "P256.Signing.PublicKey", handle_vwt());
def_ck_type!(t_p256_sign_sig, "P256.Signing.ECDSASignature", handle_vwt());
def_ck_type!(t_p256_ka_priv, "P256.KeyAgreement.PrivateKey", handle_vwt());
def_ck_type!(t_p256_ka_pub, "P256.KeyAgreement.PublicKey", handle_vwt());

def_ck_type!(t_c25519_sign_priv, "Curve25519.Signing.PrivateKey", handle_vwt());
def_ck_type!(t_c25519_sign_pub, "Curve25519.Signing.PublicKey", handle_vwt());
def_ck_type!(t_c25519_ka_priv, "Curve25519.KeyAgreement.PrivateKey", handle_vwt());
def_ck_type!(t_c25519_ka_pub, "Curve25519.KeyAgreement.PublicKey", handle_vwt());
def_ck_type!(t_shared_secret, "SharedSecret", handle_vwt());

fn desc_hmac() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("CryptoKit", "HMAC", false, 1, handle_vwt(), 0))
}

fn desc_hashed_auth_code() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("CryptoKit", "HashedAuthenticationCode", false, 1, vwt_hmac_code(), 0))
}

fn desc_hkdf() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| stdlib::make_generic_value_desc("CryptoKit", "HKDF", false, 1, pod8_vwt(), 0))
}

extern "C" fn ma_ck<const TAG: u8>(_req: u64) -> metadata::MetadataResponse {
    let v = match TAG {
        0 => t_cryptokit_error().1,
        1 => t_sym_key_size().1,
        2 => t_sym_key().1,
        3 => t_sha256().1,
        4 => t_sha384().1,
        5 => t_sha512().1,
        6 => t_sha1().1,
        7 => t_md5().1,
        8 => t_sha256_digest().1,
        9 => t_sha384_digest().1,
        10 => t_sha512_digest().1,
        11 => t_sha1_digest().1,
        12 => t_md5_digest().1,
        13 => t_aes_gcm_nonce().1,
        14 => t_aes_gcm_sealed_box().1,
        15 => t_chacha_nonce().1,
        16 => t_chacha_sealed_box().1,
        17 => t_p256_sign_priv().1,
        18 => t_p256_sign_pub().1,
        19 => t_p256_sign_sig().1,
        20 => t_p256_ka_priv().1,
        21 => t_p256_ka_pub().1,
        22 => t_c25519_sign_priv().1,
        23 => t_c25519_sign_pub().1,
        24 => t_c25519_ka_priv().1,
        25 => t_c25519_ka_pub().1,
        26 => t_shared_secret().1,
        _ => 0,
    };
    metadata::MetadataResponse { value: v, state: metadata::STATE_COMPLETE }
}

extern "C" fn ma_ck_generic1<const TAG: u8>(req: u64, h: u64) -> metadata::MetadataResponse {
    let d = match TAG {
        0 => desc_hmac(),
        1 => desc_hashed_auth_code(),
        2 => desc_hkdf(),
        _ => return metadata::MetadataResponse { value: 0, state: metadata::STATE_COMPLETE },
    };
    let args = [h];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, d)
}

// ---------------------------------------------------------------- Byte extraction & Swift Array/Closure helpers

fn bytes_to_swift_uint8_array(bytes: &[u8]) -> u64 {
    if bytes.is_empty() {
        return stdlib::empty_array_storage();
    }
    let (storage, elems) = stdlib::alloc_array_storage(stdlib::md_uint8(), bytes.len(), bytes.len());
    if elems != 0 {
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), elems as *mut u8, bytes.len());
        }
    }
    storage
}

/// Invoke a Swift `(UnsafeRawBufferPointer) throws -> R` closure with `(start, end)`.
fn call_with_unsafe_bytes_closure(f: &mut abi::Frame, fn_ptr: u64, ctx: u64, bytes: &[u8]) {
    if fn_ptr == 0 {
        return;
    }
    let (start, end) = if bytes.is_empty() {
        (0u64, 0u64)
    } else {
        let p = bytes.as_ptr() as u64;
        (p, p + bytes.len() as u64)
    };
    let mut c = abi::SwiftCall {
        func: fn_ptr,
        self_: ctx,
        indirect: f.indirect,
        ..Default::default()
    };
    c.gpr[0] = start;
    c.gpr[1] = end;
    abi::invoke(&mut c);
    f.ret = c.ret;
    f.fret = c.fret;
    f.error = c.error;
}

/// Closure body used by `extract_bytes` when falling back to a custom `ContiguousBytes` witness table.
extern "C" fn capture_raw_buf_body(f: &mut abi::Frame) {
    let start = f.arg(0);
    let end = f.arg(1);
    let out_vec_ptr = f.self_ as *mut Vec<u8>;
    if !out_vec_ptr.is_null() && start >= 0x1000 && end > start {
        let len = ((end - start) as usize).min(256 << 20);
        let sl = unsafe { std::slice::from_raw_parts(start as *const u8, len) };
        unsafe { (*out_vec_ptr).extend_from_slice(sl) };
    }
}
crate::swift_entry!(obuntu_ck_capture_raw_buf, capture_raw_buf_body);

fn raw_buf_to_vec(start: u64, end: u64) -> Vec<u8> {
    if start < 0x1000 || end <= start {
        return Vec::new();
    }
    let len = ((end - start) as usize).min(256 << 20);
    unsafe { std::slice::from_raw_parts(start as *const u8, len) }.to_vec()
}

fn swift_array_u8_to_vec(storage_word: u64) -> Vec<u8> {
    let storage = heap::bridge_pointer(storage_word);
    if storage < 0x1000 || storage == stdlib::empty_array_storage() {
        return Vec::new();
    }
    if heap::bridge_is_objc(storage_word) || !interop::is_native_object(storage) {
        let n = (unsafe { crate::frameworks::objc::msg_send(storage, "count", &[]) } as usize).min(64 << 20);
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let o = unsafe { crate::frameworks::objc::msg_send(storage, "objectAtIndex:", &[i as u64]) };
            let b = unsafe { crate::frameworks::objc::msg_send(o, "unsignedCharValue", &[]) } as u8;
            out.push(b);
        }
        return out;
    }
    let count = stdlib::array_count_of(storage_word).min(256 << 20);
    if count == 0 {
        return Vec::new();
    }
    let elems = stdlib::array_storage_elems(storage, stdlib::md_uint8());
    if elems < 0x1000 {
        return Vec::new();
    }
    unsafe { std::slice::from_raw_parts(elems as *const u8, count) }.to_vec()
}

/// Extract raw bytes from ANY Swift `ContiguousBytes` or `DataProtocol` value at `ptr`.
pub(crate) fn extract_bytes(ptr: u64, md: u64, wt: u64) -> Vec<u8> {
    if ptr < 0x1000 {
        return Vec::new();
    }
    // Fast exact metadata checks for known CryptoKit & Foundation types.
    if md == overlays::md_data() {
        return overlays::data_words_to_vec(rd64(ptr), rd64(ptr + 8));
    }
    if md == t_sha256_digest().1 {
        return unsafe { std::slice::from_raw_parts(ptr as *const u8, 32) }.to_vec();
    }
    if md == t_sha384_digest().1 {
        return unsafe { std::slice::from_raw_parts(ptr as *const u8, 48) }.to_vec();
    }
    if md == t_sha512_digest().1 {
        return unsafe { std::slice::from_raw_parts(ptr as *const u8, 64) }.to_vec();
    }
    if md == t_sha1_digest().1 {
        return unsafe { std::slice::from_raw_parts(ptr as *const u8, 20) }.to_vec();
    }
    if md == t_md5_digest().1 {
        return unsafe { std::slice::from_raw_parts(ptr as *const u8, 16) }.to_vec();
    }
    if md == t_sym_key().1 || md == t_aes_gcm_nonce().1 || md == t_chacha_nonce().1 || md == t_shared_secret().1 {
        if let Some(b) = get_bytes_obj(rd64(ptr)) {
            return b.as_ref().clone();
        }
        return Vec::new();
    }
    if md >= 0x1000 && generic::descriptor_of(md) == desc_hashed_auth_code() {
        let len = (rd64(ptr + 64) as usize).min(64);
        return unsafe { std::slice::from_raw_parts(ptr as *const u8, len) }.to_vec();
    }

    let tname = if md >= 0x1000 { generic::type_name(md, false) } else { String::new() };
    if tname == "Data" || tname == "Foundation.Data" || tname.ends_with(".Data") {
        return overlays::data_words_to_vec(rd64(ptr), rd64(ptr + 8));
    }
    if tname.contains("UnsafeRawBufferPointer") || tname.contains("UnsafeMutableRawBufferPointer") {
        return raw_buf_to_vec(rd64(ptr), rd64(ptr + 8));
    }
    if tname.contains("UnsafeBufferPointer") || tname.contains("UnsafeMutableBufferPointer") {
        let base = rd64(ptr);
        let count = (rd64(ptr + 8) as usize).min(256 << 20);
        if base >= 0x1000 && count > 0 {
            return unsafe { std::slice::from_raw_parts(base as *const u8, count) }.to_vec();
        }
        return Vec::new();
    }
    if tname.contains("CollectionOfOne") {
        return vec![rd8(ptr)];
    }
    if tname.contains("ArraySlice") {
        // ArraySlice<UInt8>: _buffer = SliceBuffer { _storage, _startAndFlags, _end } or ContiguousArrayBuffer
        let storage = rd64(ptr);
        return swift_array_u8_to_vec(storage);
    }
    if tname.contains("Array") || tname.contains("ContiguousArray") {
        return swift_array_u8_to_vec(rd64(ptr));
    }
    if tname.contains("DispatchData") {
        // Foundation.DispatchData wraps dispatch_data_t or NSData
        let obj = rd64(ptr);
        if obj >= 0x1000 {
            return overlays::ns_data_bytes(obj);
        }
    }
    // Generic fallback: invoke `ContiguousBytes.withUnsafeBytes` through the witness table if present.
    if wt >= 0x1000 {
        let p = proto_contiguous_bytes();
        let cd = rd64(wt);
        if cd >= 0x1000 && abi::rel_indirectable(cd) == p {
            if let Some(req) = protocols::requirement("_$s10Foundation15ContiguousBytesP010withUnsafeC0yqd__qd__SWKXEKlFTq") {
                let base = desc::protocol_requirements_start(p);
                let witness = rd64(wt + 8 + (req - base));
                if witness >= 0x1000 {
                    let mut out = Vec::<u8>::new();
                    let mut c = abi::SwiftCall {
                        func: witness,
                        self_: ptr,
                        ..Default::default()
                    };
                    c.gpr[0] = crate::entry_addr!(obuntu_ck_capture_raw_buf);
                    c.gpr[1] = &mut out as *mut Vec<u8> as u64;
                    c.gpr[2] = metadata::builtins().empty_tuple; // R = Void
                    c.gpr[3] = md;
                    c.gpr[4] = wt;
                    abi::invoke(&mut c);
                    return out;
                }
            }
        }
    }
    // Final fallback: try reading as Data if high tag bits match Data._Representation, else Array<UInt8>
    let w0 = rd64(ptr);
    let w1 = rd64(ptr + 8);
    if (w1 >> 62) != 0 {
        return overlays::data_words_to_vec(w0, w1);
    }
    swift_array_u8_to_vec(w0)
}

fn alg_from_hash_md(md: u64) -> Option<HashAlg> {
    if md == t_sha256().1 || md == t_sha256_digest().1 {
        return Some(HashAlg::Sha256);
    }
    if md == t_sha384().1 || md == t_sha384_digest().1 {
        return Some(HashAlg::Sha384);
    }
    if md == t_sha512().1 || md == t_sha512_digest().1 {
        return Some(HashAlg::Sha512);
    }
    if md == t_sha1().1 || md == t_sha1_digest().1 {
        return Some(HashAlg::Sha1);
    }
    if md == t_md5().1 || md == t_md5_digest().1 {
        return Some(HashAlg::Md5);
    }
    if md >= 0x1000 {
        let name = generic::type_name(md, false);
        if name.contains("SHA256") {
            return Some(HashAlg::Sha256);
        }
        if name.contains("SHA384") {
            return Some(HashAlg::Sha384);
        }
        if name.contains("SHA512") {
            return Some(HashAlg::Sha512);
        }
        if name.contains("SHA1") {
            return Some(HashAlg::Sha1);
        }
        if name.contains("MD5") {
            return Some(HashAlg::Md5);
        }
    }
    None
}

// ---------------------------------------------------------------- SymmetricKeySize & SymmetricKey

extern "C" fn body_keysize_bits128(f: &mut abi::Frame) {
    if f.indirect != 0 {
        wr64(f.indirect, 128);
    }
    f.ret1(128);
}
crate::swift_entry!(obuntu_ck_keysize_bits128, body_keysize_bits128);

extern "C" fn body_keysize_bits192(f: &mut abi::Frame) {
    if f.indirect != 0 {
        wr64(f.indirect, 192);
    }
    f.ret1(192);
}
crate::swift_entry!(obuntu_ck_keysize_bits192, body_keysize_bits192);

extern "C" fn body_keysize_bits256(f: &mut abi::Frame) {
    if f.indirect != 0 {
        wr64(f.indirect, 256);
    }
    f.ret1(256);
}
crate::swift_entry!(obuntu_ck_keysize_bits256, body_keysize_bits256);

extern "C" fn body_keysize_init_bits(f: &mut abi::Frame) {
    let bits = f.arg(0);
    if f.indirect != 0 {
        wr64(f.indirect, bits);
    }
    f.ret1(bits);
}
crate::swift_entry!(obuntu_ck_keysize_init_bits, body_keysize_init_bits);

extern "C" fn body_keysize_bitcount(f: &mut abi::Frame) {
    let bits = if f.self_ >= 0x1000 { rd64(f.self_) } else { f.self_ };
    f.ret1(bits);
}
crate::swift_entry!(obuntu_ck_keysize_bitcount, body_keysize_bitcount);

extern "C" fn body_symkey_init_size(f: &mut abi::Frame) {
    let bits = read_handle_arg(f.arg(0)) as usize;
    let byte_len = (bits + 7) / 8;
    let bytes = rand_bytes(byte_len);
    let id = insert_obj(CryptoObj::Bytes(Arc::new(bytes)));
    write_handle_result(f, id);
}
crate::swift_entry!(obuntu_ck_symkey_init_size, body_symkey_init_size);

extern "C" fn body_symkey_init_data(f: &mut abi::Frame) {
    let bytes = extract_bytes(f.arg(0), f.arg(1), f.arg(2));
    let id = insert_obj(CryptoObj::Bytes(Arc::new(bytes)));
    write_handle_result(f, id);
}
crate::swift_entry!(obuntu_ck_symkey_init_data, body_symkey_init_data);

extern "C" fn body_symkey_with_unsafe_bytes(f: &mut abi::Frame) {
    let fn_ptr = f.arg(0);
    let ctx = f.arg(1);
    let id = read_handle_arg(f.self_);
    let bytes = get_bytes_obj(id).unwrap_or_else(|| Arc::new(Vec::new()));
    call_with_unsafe_bytes_closure(f, fn_ptr, ctx, &bytes);
}
crate::swift_entry!(obuntu_ck_symkey_with_unsafe_bytes, body_symkey_with_unsafe_bytes);

extern "C" fn body_symkey_bitcount(f: &mut abi::Frame) {
    let id = read_handle_arg(f.self_);
    let n = get_bytes_obj(id).map(|b| b.len() * 8).unwrap_or(0);
    f.ret1(n as u64);
}
crate::swift_entry!(obuntu_ck_symkey_bitcount, body_symkey_bitcount);

extern "C" fn body_symkey_eq(f: &mut abi::Frame) {
    let a = get_bytes_obj(read_handle_arg(f.arg(0))).unwrap_or_else(|| Arc::new(Vec::new()));
    let b = get_bytes_obj(read_handle_arg(f.arg(1))).unwrap_or_else(|| Arc::new(Vec::new()));
    f.ret1(u64::from(ct_eq(&a, &b)));
}
crate::swift_entry!(obuntu_ck_symkey_eq, body_symkey_eq);

// ---------------------------------------------------------------- HashFunction & SHA256/384/512/SHA1/MD5

fn write_digest_bytes(dst: u64, bytes: &[u8]) {
    if dst >= 0x1000 && !bytes.is_empty() {
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst as *mut u8, bytes.len());
        }
    }
}

macro_rules! def_hash_fns {
    ($alg:expr, $init_fn:ident, $init_sym:ident, $upd_fn:ident, $upd_sym:ident, $fin_fn:ident, $fin_sym:ident, $one_fn:ident, $one_sym:ident, $blk_fn:ident, $blk_sym:ident, $bc_fn:ident, $bc_sym:ident) => {
        extern "C" fn $init_fn(f: &mut abi::Frame) {
            let id = insert_obj(CryptoObj::Hash(HashCtx::new($alg)));
            write_handle_result(f, id);
        }
        crate::swift_entry!($init_sym, $init_fn);

        extern "C" fn $upd_fn(f: &mut abi::Frame) {
            let start = f.arg(0);
            let end = f.arg(1);
            let sl = if start >= 0x1000 && end > start {
                let len = ((end - start) as usize).min(256 << 20);
                unsafe { std::slice::from_raw_parts(start as *const u8, len) }
            } else {
                &[]
            };
            let id = read_handle_arg(f.self_);
            let mut g = objs().lock().unwrap();
            if let Some(CryptoObj::Hash(h)) = g.get_mut(&id) {
                h.update(sl);
            } else if f.self_ >= 0x1000 {
                let mut h = HashCtx::new($alg);
                h.update(sl);
                let nid = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
                g.insert(nid, CryptoObj::Hash(h));
                wr64(f.self_, nid);
            }
        }
        crate::swift_entry!($upd_sym, $upd_fn);

        extern "C" fn $fin_fn(f: &mut abi::Frame) {
            let id = read_handle_arg(f.self_);
            let digest = {
                let g = objs().lock().unwrap();
                match g.get(&id) {
                    Some(CryptoObj::Hash(h)) => h.finalize(),
                    _ => evp_hash_oneshot($alg, &[]),
                }
            };
            write_digest_bytes(f.indirect, &digest);
        }
        crate::swift_entry!($fin_sym, $fin_fn);

        extern "C" fn $one_fn(f: &mut abi::Frame) {
            let data = extract_bytes(f.arg(0), f.arg(1), f.arg(2));
            let digest = evp_hash_oneshot($alg, &data);
            write_digest_bytes(f.indirect, &digest);
        }
        crate::swift_entry!($one_sym, $one_fn);

        extern "C" fn $blk_fn(f: &mut abi::Frame) {
            f.ret1($alg.block_len() as u64);
        }
        crate::swift_entry!($blk_sym, $blk_fn);

        extern "C" fn $bc_fn(f: &mut abi::Frame) {
            f.ret1($alg.digest_len() as u64);
        }
        crate::swift_entry!($bc_sym, $bc_fn);
    };
}

def_hash_fns!(HashAlg::Sha256,
    body_sha256_init, obuntu_ck_sha256_init,
    body_sha256_upd, obuntu_ck_sha256_upd,
    body_sha256_fin, obuntu_ck_sha256_fin,
    body_sha256_hash, obuntu_ck_sha256_hash,
    body_sha256_blk, obuntu_ck_sha256_blk,
    body_sha256_bc, obuntu_ck_sha256_bc
);
def_hash_fns!(HashAlg::Sha384,
    body_sha384_init, obuntu_ck_sha384_init,
    body_sha384_upd, obuntu_ck_sha384_upd,
    body_sha384_fin, obuntu_ck_sha384_fin,
    body_sha384_hash, obuntu_ck_sha384_hash,
    body_sha384_blk, obuntu_ck_sha384_blk,
    body_sha384_bc, obuntu_ck_sha384_bc
);
def_hash_fns!(HashAlg::Sha512,
    body_sha512_init, obuntu_ck_sha512_init,
    body_sha512_upd, obuntu_ck_sha512_upd,
    body_sha512_fin, obuntu_ck_sha512_fin,
    body_sha512_hash, obuntu_ck_sha512_hash,
    body_sha512_blk, obuntu_ck_sha512_blk,
    body_sha512_bc, obuntu_ck_sha512_bc
);
def_hash_fns!(HashAlg::Sha1,
    body_sha1_init, obuntu_ck_sha1_init,
    body_sha1_upd, obuntu_ck_sha1_upd,
    body_sha1_fin, obuntu_ck_sha1_fin,
    body_sha1_hash, obuntu_ck_sha1_hash,
    body_sha1_blk, obuntu_ck_sha1_blk,
    body_sha1_bc, obuntu_ck_sha1_bc
);
def_hash_fns!(HashAlg::Md5,
    body_md5_init, obuntu_ck_md5_init,
    body_md5_upd, obuntu_ck_md5_upd,
    body_md5_fin, obuntu_ck_md5_fin,
    body_md5_hash, obuntu_ck_md5_hash,
    body_md5_blk, obuntu_ck_md5_blk,
    body_md5_bc, obuntu_ck_md5_bc
);

/// `HashFunction.update<D: DataProtocol>(data: D)` default extension method
/// Args: data_ptr=arg(0), D_md=arg(1), D_wt=arg(2), Self_md=arg(3), Self_wt=arg(4), self_ptr=f.self_
extern "C" fn body_hashfn_update_data(f: &mut abi::Frame) {
    let data = extract_bytes(f.arg(0), f.arg(1), f.arg(2));
    if data.is_empty() {
        return;
    }
    let self_md = f.arg(3);
    let self_wt = f.arg(4);
    let id = read_handle_arg(f.self_);
    {
        let mut g = objs().lock().unwrap();
        if let Some(CryptoObj::Hash(h)) = g.get_mut(&id) {
            h.update(&data);
            return;
        }
    }
    if self_wt >= 0x1000 {
        if let Some(thunk) = protocols::resolve("_$s9CryptoKit12HashFunctionP6update13bufferPointerySW_tFTj") {
            let p = data.as_ptr() as u64;
            let mut c = abi::SwiftCall { func: thunk, self_: f.self_, ..Default::default() };
            c.gpr[0] = p;
            c.gpr[1] = p + data.len() as u64;
            c.gpr[2] = self_md;
            c.gpr[3] = self_wt;
            abi::invoke(&mut c);
        }
    }
}
crate::swift_entry!(obuntu_ck_hashfn_update_data, body_hashfn_update_data);

/// `HashFunction.hash<D: DataProtocol>(data: D) -> Self.Digest` default extension method
extern "C" fn body_hashfn_hash_data(f: &mut abi::Frame) {
    let data = extract_bytes(f.arg(0), f.arg(1), f.arg(2));
    let self_md = if f.arg(3) >= 0x1000 { f.arg(3) } else { f.self_ };
    if let Some(alg) = alg_from_hash_md(self_md) {
        let digest = evp_hash_oneshot(alg, &data);
        write_digest_bytes(f.indirect, &digest);
        return;
    }
    // Generic fallback via HashFunction witness table
    let self_wt = f.arg(4);
    if self_md >= 0x1000 && self_wt >= 0x1000 {
        let sz = metadata::size_of(self_md).max(8);
        let mut buf = vec![0u8; sz];
        let bp = buf.as_mut_ptr() as u64;
        if let Some(t_init) = protocols::resolve("_$s9CryptoKit12HashFunctionPxycfCTj") {
            let mut c = abi::SwiftCall { func: t_init, indirect: bp, self_: self_md, ..Default::default() };
            c.gpr[0] = self_md;
            c.gpr[1] = self_wt;
            abi::invoke(&mut c);
        }
        if !data.is_empty() {
            if let Some(t_upd) = protocols::resolve("_$s9CryptoKit12HashFunctionP6update13bufferPointerySW_tFTj") {
                let p = data.as_ptr() as u64;
                let mut c = abi::SwiftCall { func: t_upd, self_: bp, ..Default::default() };
                c.gpr[0] = p;
                c.gpr[1] = p + data.len() as u64;
                c.gpr[2] = self_md;
                c.gpr[3] = self_wt;
                abi::invoke(&mut c);
            }
        }
        if let Some(t_fin) = protocols::resolve("_$s9CryptoKit12HashFunctionP8finalize6DigestQzyFTj") {
            let mut c = abi::SwiftCall { func: t_fin, self_: bp, indirect: f.indirect, ..Default::default() };
            c.gpr[0] = self_md;
            c.gpr[1] = self_wt;
            abi::invoke(&mut c);
        }
        metadata::vwt_destroy(self_md, bp);
    }
}
crate::swift_entry!(obuntu_ck_hashfn_hash_data, body_hashfn_hash_data);

// ---------------------------------------------------------------- Digests & Sequence / ContiguousBytes

fn digest_slice<'a>(ptr: u64, len: usize) -> &'a [u8] {
    if ptr < 0x1000 || len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ptr as *const u8, len) }
    }
}

macro_rules! def_digest_fns {
    ($len:expr, $prefix:expr, $wub_fn:ident, $wub_sym:ident, $iter_fn:ident, $iter_sym:ident, $eq_fn:ident, $eq_sym:ident, $desc_fn:ident, $desc_sym:ident) => {
        extern "C" fn $wub_fn(f: &mut abi::Frame) {
            let fn_ptr = f.arg(0);
            let ctx = f.arg(1);
            call_with_unsafe_bytes_closure(f, fn_ptr, ctx, digest_slice(f.self_, $len));
        }
        crate::swift_entry!($wub_sym, $wub_fn);

        extern "C" fn $iter_fn(f: &mut abi::Frame) {
            let storage = bytes_to_swift_uint8_array(digest_slice(f.self_, $len));
            if f.indirect != 0 {
                wr64(f.indirect, storage);
                wr64(f.indirect + 8, 0);
            }
            f.ret2(storage, 0);
        }
        crate::swift_entry!($iter_sym, $iter_fn);

        extern "C" fn $eq_fn(f: &mut abi::Frame) {
            let a = digest_slice(f.arg(0), $len);
            let b = digest_slice(f.arg(1), $len);
            f.ret1(u64::from(ct_eq(a, b)));
        }
        crate::swift_entry!($eq_sym, $eq_fn);

        extern "C" fn $desc_fn(f: &mut abi::Frame) {
            let mut hex = String::with_capacity($prefix.len() + $len * 2);
            hex.push_str($prefix);
            for &b in digest_slice(f.self_, $len) {
                hex.push_str(&format!("{b:02x}"));
            }
            let (w0, w1) = stdlib::rust_to_string(&hex);
            f.ret2(w0, w1);
        }
        crate::swift_entry!($desc_sym, $desc_fn);
    };
}

def_digest_fns!(32, "SHA256 digest: ",
    body_sha256d_wub, obuntu_ck_sha256d_wub,
    body_sha256d_iter, obuntu_ck_sha256d_iter,
    body_sha256d_eq, obuntu_ck_sha256d_eq,
    body_sha256d_desc, obuntu_ck_sha256d_desc
);
def_digest_fns!(48, "SHA384 digest: ",
    body_sha384d_wub, obuntu_ck_sha384d_wub,
    body_sha384d_iter, obuntu_ck_sha384d_iter,
    body_sha384d_eq, obuntu_ck_sha384d_eq,
    body_sha384d_desc, obuntu_ck_sha384d_desc
);
def_digest_fns!(64, "SHA512 digest: ",
    body_sha512d_wub, obuntu_ck_sha512d_wub,
    body_sha512d_iter, obuntu_ck_sha512d_iter,
    body_sha512d_eq, obuntu_ck_sha512d_eq,
    body_sha512d_desc, obuntu_ck_sha512d_desc
);
def_digest_fns!(20, "SHA1 digest: ",
    body_sha1d_wub, obuntu_ck_sha1d_wub,
    body_sha1d_iter, obuntu_ck_sha1d_iter,
    body_sha1d_eq, obuntu_ck_sha1d_eq,
    body_sha1d_desc, obuntu_ck_sha1d_desc
);
def_digest_fns!(16, "MD5 digest: ",
    body_md5d_wub, obuntu_ck_md5d_wub,
    body_md5d_iter, obuntu_ck_md5d_iter,
    body_md5d_eq, obuntu_ck_md5d_eq,
    body_md5d_desc, obuntu_ck_md5d_desc
);

/// `extension Digest { public func makeIterator() -> IndexingIterator<[UInt8]> }`
/// `f.self_` = `*const Self`, `arg(0)` = `Self` md, `arg(1)` = `Self: Digest` wt.
/// Returns `@frozen IndexingIterator<[UInt8]>` (16 bytes) in `(x0, x1)`!
extern "C" fn body_digest_make_iterator(f: &mut abi::Frame) {
    let bytes = extract_bytes(f.self_, f.arg(0), f.arg(1));
    let storage = bytes_to_swift_uint8_array(&bytes);
    f.ret2(storage, 0);
}
crate::swift_entry!(obuntu_ck_digest_make_iterator, body_digest_make_iterator);

// ---------------------------------------------------------------- HMAC & HashedAuthenticationCode<H>

fn write_hmac_code(dst: u64, bytes: &[u8]) {
    if dst >= 0x1000 {
        let n = bytes.len().min(64);
        unsafe {
            std::ptr::write_bytes(dst as *mut u8, 0, 64);
            if n > 0 {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst as *mut u8, n);
            }
        }
        wr64(dst + 64, n as u64);
    }
}

fn read_hmac_code(ptr: u64) -> Vec<u8> {
    if ptr < 0x1000 {
        return Vec::new();
    }
    let len = (rd64(ptr + 64) as usize).min(64);
    unsafe { std::slice::from_raw_parts(ptr as *const u8, len) }.to_vec()
}

/// `HMAC<H>.init(key: SymmetricKey)`
/// Args: key_ptr=arg(0), H_md=arg(1), H_wt=arg(2), indirect=&out
extern "C" fn body_hmac_init(f: &mut abi::Frame) {
    let key = get_bytes_obj(read_handle_arg(f.arg(0))).unwrap_or_else(|| Arc::new(Vec::new()));
    let alg = alg_from_hash_md(f.arg(1))
        .or_else(|| alg_from_hash_md(f.self_))
        .unwrap_or(HashAlg::Sha256);
    let id = insert_obj(CryptoObj::Hmac(HmacStreamData { alg, key: key.as_ref().clone(), buf: Vec::new() }));
    write_handle_result(f, id);
}
crate::swift_entry!(obuntu_ck_hmac_init, body_hmac_init);

/// `HMAC<H>.update<D: DataProtocol>(data: D)`
extern "C" fn body_hmac_update(f: &mut abi::Frame) {
    // Identify D metadata (non-HashFunction) among args 1..3
    let (d_md, d_wt) = if alg_from_hash_md(f.arg(1)).is_some() {
        (f.arg(2), f.arg(4))
    } else {
        (f.arg(1), f.arg(2))
    };
    let data = extract_bytes(f.arg(0), d_md, d_wt);
    let id = read_handle_arg(f.self_);
    let mut g = objs().lock().unwrap();
    if let Some(CryptoObj::Hmac(st)) = g.get_mut(&id) {
        st.buf.extend_from_slice(&data);
    }
}
crate::swift_entry!(obuntu_ck_hmac_update, body_hmac_update);

/// `HMAC<H>.finalize() -> HashedAuthenticationCode<H>`
extern "C" fn body_hmac_finalize(f: &mut abi::Frame) {
    let id = read_handle_arg(f.self_);
    let (alg, key, buf) = {
        let g = objs().lock().unwrap();
        match g.get(&id) {
            Some(CryptoObj::Hmac(st)) => (st.alg, st.key.clone(), st.buf.clone()),
            _ => (HashAlg::Sha256, Vec::new(), Vec::new()),
        }
    };
    let mac = evp_hmac_oneshot(alg, &key, &buf);
    write_hmac_code(f.indirect, &mac);
}
crate::swift_entry!(obuntu_ck_hmac_finalize, body_hmac_finalize);

/// `HMAC<H>.authenticationCode<D: DataProtocol>(for data: D, using key: SymmetricKey) -> HashedAuthenticationCode<H>`
/// Swift 5 ABI for static generic method on generic struct `HMAC<H: HashFunction>`:
/// `indirect` = `*mut HashedAuthenticationCode<H>`
/// `arg(0)` = `*const D` (data), `arg(1)` = `*const SymmetricKey` (key)
/// `arg(2..6)` = generic args: `(H_md, D_md, H_HashFunction_wt, D_DataProtocol_wt)` (or `D_md` first depending on thunk).
extern "C" fn body_hmac_auth_code(f: &mut abi::Frame) {
    let data_ptr = f.arg(0);
    let key_ptr = f.arg(1);
    let (alg, d_md, d_wt) = if let Some(a) = alg_from_hash_md(f.arg(2)) {
        (a, f.arg(3), f.arg(5))
    } else if let Some(a) = alg_from_hash_md(f.arg(3)) {
        (a, f.arg(2), f.arg(4))
    } else if let Some(a) = alg_from_hash_md(f.self_) {
        (a, f.arg(2), f.arg(3))
    } else {
        (HashAlg::Sha256, f.arg(2), f.arg(3))
    };
    let data = extract_bytes(data_ptr, d_md, d_wt);
    let key = get_bytes_obj(read_handle_arg(key_ptr)).unwrap_or_else(|| Arc::new(Vec::new()));
    let mac = evp_hmac_oneshot(alg, &key, &data);
    write_hmac_code(f.indirect, &mac);
}
crate::swift_entry!(obuntu_ck_hmac_auth_code, body_hmac_auth_code);

/// `HMAC<H>.isValidAuthenticationCode(_:authenticating:using:) -> Bool` (HashedAuthenticationCode overload)
extern "C" fn body_hmac_is_valid_code(f: &mut abi::Frame) {
    let mac = read_hmac_code(f.arg(0));
    let data_ptr = f.arg(1);
    let key_ptr = f.arg(2);
    let (alg, d_md, d_wt) = if let Some(a) = alg_from_hash_md(f.arg(3)) {
        (a, f.arg(4), f.arg(6))
    } else if let Some(a) = alg_from_hash_md(f.arg(4)) {
        (a, f.arg(3), f.arg(5))
    } else {
        (HashAlg::Sha256, f.arg(3), f.arg(4))
    };
    let data = extract_bytes(data_ptr, d_md, d_wt);
    let key = get_bytes_obj(read_handle_arg(key_ptr)).unwrap_or_else(|| Arc::new(Vec::new()));
    let expected = evp_hmac_oneshot(alg, &key, &data);
    f.ret1(u64::from(ct_eq(&mac, &expected)));
}
crate::swift_entry!(obuntu_ck_hmac_is_valid_code, body_hmac_is_valid_code);

/// `HMAC<H>.isValidAuthenticationCode<C: DataProtocol, D: DataProtocol>(_:authenticating:using:) -> Bool`
extern "C" fn body_hmac_is_valid_data(f: &mut abi::Frame) {
    let code_ptr = f.arg(0);
    let data_ptr = f.arg(1);
    let key_ptr = f.arg(2);
    let (alg, c_md, d_md, c_wt, d_wt) = if let Some(a) = alg_from_hash_md(f.arg(3)) {
        (a, f.arg(4), f.arg(5), f.arg(7), f.arg(8))
    } else {
        (HashAlg::Sha256, f.arg(3), f.arg(4), f.arg(5), f.arg(6))
    };
    let mac = extract_bytes(code_ptr, c_md, c_wt);
    let data = extract_bytes(data_ptr, d_md, d_wt);
    let key = get_bytes_obj(read_handle_arg(key_ptr)).unwrap_or_else(|| Arc::new(Vec::new()));
    let expected = evp_hmac_oneshot(alg, &key, &data);
    f.ret1(u64::from(ct_eq(&mac, &expected)));
}
crate::swift_entry!(obuntu_ck_hmac_is_valid_data, body_hmac_is_valid_data);

extern "C" fn body_hmac_code_wub(f: &mut abi::Frame) {
    let fn_ptr = f.arg(0);
    let ctx = f.arg(1);
    let mac = read_hmac_code(f.self_);
    call_with_unsafe_bytes_closure(f, fn_ptr, ctx, &mac);
}
crate::swift_entry!(obuntu_ck_hmac_code_wub, body_hmac_code_wub);

extern "C" fn body_hmac_code_bytecount(f: &mut abi::Frame) {
    let len = if f.self_ >= 0x1000 { (rd64(f.self_ + 64) as usize).min(64) } else { 0 };
    f.ret1(len as u64);
}
crate::swift_entry!(obuntu_ck_hmac_code_bytecount, body_hmac_code_bytecount);

extern "C" fn body_hmac_code_make_iter(f: &mut abi::Frame) {
    let mac = read_hmac_code(f.self_);
    let storage = bytes_to_swift_uint8_array(&mac);
    if f.indirect != 0 {
        wr64(f.indirect, storage);
        wr64(f.indirect + 8, 0);
    }
    f.ret2(storage, 0);
}
crate::swift_entry!(obuntu_ck_hmac_code_make_iter, body_hmac_code_make_iter);

// ---------------------------------------------------------------- AES.GCM & ChaChaPoly

extern "C" fn body_nonce_init_random(f: &mut abi::Frame) {
    let id = insert_obj(CryptoObj::Bytes(Arc::new(rand_bytes(12))));
    write_handle_result(f, id);
}
crate::swift_entry!(obuntu_ck_nonce_init_random, body_nonce_init_random);

extern "C" fn body_aes_nonce_init_data(f: &mut abi::Frame) {
    let bytes = extract_bytes(f.arg(0), f.arg(1), f.arg(2));
    if bytes.len() < 12 {
        throw_ck_error(f, ERR_INCORRECT_PARAM_SIZE, 0);
        return;
    }
    let id = insert_obj(CryptoObj::Bytes(Arc::new(bytes)));
    write_handle_result(f, id);
    f.error = 0;
}
crate::swift_entry!(obuntu_ck_aes_nonce_init_data, body_aes_nonce_init_data);

extern "C" fn body_chacha_nonce_init_data(f: &mut abi::Frame) {
    let bytes = extract_bytes(f.arg(0), f.arg(1), f.arg(2));
    if bytes.len() != 12 {
        throw_ck_error(f, ERR_INCORRECT_PARAM_SIZE, 0);
        return;
    }
    let id = insert_obj(CryptoObj::Bytes(Arc::new(bytes)));
    write_handle_result(f, id);
    f.error = 0;
}
crate::swift_entry!(obuntu_ck_chacha_nonce_init_data, body_chacha_nonce_init_data);

extern "C" fn body_nonce_wub(f: &mut abi::Frame) {
    let fn_ptr = f.arg(0);
    let ctx = f.arg(1);
    let bytes = get_bytes_obj(read_handle_arg(f.self_)).unwrap_or_else(|| Arc::new(Vec::new()));
    call_with_unsafe_bytes_closure(f, fn_ptr, ctx, &bytes);
}
crate::swift_entry!(obuntu_ck_nonce_wub, body_nonce_wub);

extern "C" fn body_nonce_make_iter(f: &mut abi::Frame) {
    let bytes = get_bytes_obj(read_handle_arg(f.self_)).unwrap_or_else(|| Arc::new(Vec::new()));
    let storage = bytes_to_swift_uint8_array(&bytes);
    if f.indirect != 0 {
        wr64(f.indirect, storage);
        wr64(f.indirect + 8, 0);
    }
    f.ret2(storage, 0);
}
crate::swift_entry!(obuntu_ck_nonce_make_iter, body_nonce_make_iter);

fn parse_combined_sealed_box(bytes: &[u8]) -> Result<SealedBoxData, u32> {
    if bytes.len() < 12 + 16 {
        return Err(ERR_INCORRECT_PARAM_SIZE);
    }
    let nonce = bytes[..12].to_vec();
    let ct_end = bytes.len() - 16;
    let ciphertext = bytes[12..ct_end].to_vec();
    let mut tag = [0u8; 16];
    tag.copy_from_slice(&bytes[ct_end..]);
    Ok(SealedBoxData { nonce, ciphertext, tag })
}

/// `AES.GCM.SealedBox.init(combined: Data)` (both throwing `tKcfC` and non-throwing `tcfC`!)
extern "C" fn body_sealed_box_init_combined_data(f: &mut abi::Frame) {
    let bytes = overlays::data_words_to_vec(f.arg(0), f.arg(1));
    match parse_combined_sealed_box(&bytes) {
        Ok(sb) => {
            let id = insert_obj(CryptoObj::SealedBox(Arc::new(sb)));
            write_handle_result(f, id);
            f.error = 0;
        }
        Err(tag) => {
            throw_ck_error(f, tag, 0);
        }
    }
}
crate::swift_entry!(obuntu_ck_sealed_box_init_combined_data, body_sealed_box_init_combined_data);

/// `AES.GCM.SealedBox.init<D: DataProtocol>(combined: D) throws`
extern "C" fn body_sealed_box_init_combined_generic(f: &mut abi::Frame) {
    let bytes = extract_bytes(f.arg(0), f.arg(1), f.arg(2));
    match parse_combined_sealed_box(&bytes) {
        Ok(sb) => {
            let id = insert_obj(CryptoObj::SealedBox(Arc::new(sb)));
            write_handle_result(f, id);
            f.error = 0;
        }
        Err(tag) => {
            throw_ck_error(f, tag, 0);
        }
    }
}
crate::swift_entry!(obuntu_ck_sealed_box_init_combined_generic, body_sealed_box_init_combined_generic);

/// `SealedBox.init<C: DataProtocol, T: DataProtocol>(nonce: Nonce, ciphertext: C, tag: T) throws`
extern "C" fn body_sealed_box_init_parts(f: &mut abi::Frame) {
    let nonce = get_bytes_obj(read_handle_arg(f.arg(0))).unwrap_or_else(|| Arc::new(Vec::new()));
    let ct = extract_bytes(f.arg(1), f.arg(3), f.arg(5));
    let tag_vec = extract_bytes(f.arg(2), f.arg(4), f.arg(6));
    if tag_vec.len() != 16 {
        throw_ck_error(f, ERR_INCORRECT_PARAM_SIZE, 0);
        return;
    }
    let mut tag = [0u8; 16];
    tag.copy_from_slice(&tag_vec);
    let id = insert_obj(CryptoObj::SealedBox(Arc::new(SealedBoxData {
        nonce: nonce.as_ref().clone(),
        ciphertext: ct,
        tag,
    })));
    write_handle_result(f, id);
    f.error = 0;
}
crate::swift_entry!(obuntu_ck_sealed_box_init_parts, body_sealed_box_init_parts);

/// `AES.GCM.SealedBox.combined: Data?` -> returns `Data?` in `(x0, x1)`!
extern "C" fn body_aes_sealed_box_combined(f: &mut abi::Frame) {
    let Some(sb) = get_sealed_box(read_handle_arg(f.self_)) else {
        f.ret2(overlays::DATA_NIL.0, overlays::DATA_NIL.1);
        return;
    };
    if sb.nonce.len() != 12 {
        f.ret2(overlays::DATA_NIL.0, overlays::DATA_NIL.1);
        return;
    }
    let mut combined = Vec::with_capacity(12 + sb.ciphertext.len() + 16);
    combined.extend_from_slice(&sb.nonce);
    combined.extend_from_slice(&sb.ciphertext);
    combined.extend_from_slice(&sb.tag);
    let (w0, w1) = overlays::data_from_bytes(&combined);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_ck_aes_sealed_box_combined, body_aes_sealed_box_combined);

/// `ChaChaPoly.SealedBox.combined: Data` -> non-optional `Data` in `(x0, x1)`!
extern "C" fn body_chacha_sealed_box_combined(f: &mut abi::Frame) {
    let Some(sb) = get_sealed_box(read_handle_arg(f.self_)) else {
        let (w0, w1) = overlays::data_from_bytes(&[]);
        f.ret2(w0, w1);
        return;
    };
    let mut combined = Vec::with_capacity(sb.nonce.len() + sb.ciphertext.len() + 16);
    combined.extend_from_slice(&sb.nonce);
    combined.extend_from_slice(&sb.ciphertext);
    combined.extend_from_slice(&sb.tag);
    let (w0, w1) = overlays::data_from_bytes(&combined);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_ck_chacha_sealed_box_combined, body_chacha_sealed_box_combined);

extern "C" fn body_sealed_box_nonce(f: &mut abi::Frame) {
    let nonce = get_sealed_box(read_handle_arg(f.self_)).map(|s| s.nonce.clone()).unwrap_or_default();
    let id = insert_obj(CryptoObj::Bytes(Arc::new(nonce)));
    write_handle_result(f, id);
}
crate::swift_entry!(obuntu_ck_sealed_box_nonce, body_sealed_box_nonce);

extern "C" fn body_sealed_box_ciphertext(f: &mut abi::Frame) {
    let ct = get_sealed_box(read_handle_arg(f.self_)).map(|s| s.ciphertext.clone()).unwrap_or_default();
    let (w0, w1) = overlays::data_from_bytes(&ct);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_ck_sealed_box_ciphertext, body_sealed_box_ciphertext);

extern "C" fn body_sealed_box_tag(f: &mut abi::Frame) {
    let tag = get_sealed_box(read_handle_arg(f.self_)).map(|s| s.tag.to_vec()).unwrap_or_default();
    let (w0, w1) = overlays::data_from_bytes(&tag);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_ck_sealed_box_tag, body_sealed_box_tag);

fn extract_optional_nonce(opt_ptr: u64, nonce_md: u64) -> Vec<u8> {
    if opt_ptr < 0x1000 {
        return rand_bytes(12);
    }
    let tag = metadata::vwt_get_tag_sp(nonce_md, opt_ptr, 1);
    if tag == 0 {
        let id = rd64(opt_ptr);
        if let Some(b) = get_bytes_obj(id) {
            if !b.is_empty() {
                return b.as_ref().clone();
            }
        }
    }
    rand_bytes(12)
}

/// `AES.GCM.seal<Plaintext: DataProtocol>(_ message: Plaintext, using key: SymmetricKey, nonce: Nonce? = nil) throws -> SealedBox`
/// `indirect` = `&out_box`, `arg(0)` = `&message`, `arg(1)` = `&key`, `arg(2)` = `&optional_nonce`, `arg(3)` = `Plaintext` md, `arg(4)` = `Plaintext: DataProtocol` wt
extern "C" fn body_aes_gcm_seal(f: &mut abi::Frame) {
    let msg = extract_bytes(f.arg(0), f.arg(3), f.arg(4));
    let key = get_bytes_obj(read_handle_arg(f.arg(1))).unwrap_or_else(|| Arc::new(Vec::new()));
    let nonce = extract_optional_nonce(f.arg(2), t_aes_gcm_nonce().1);
    let cipher = match aes_gcm_cipher_for_key(&key) {
        Ok(c) => c,
        Err(tag) => {
            throw_ck_error(f, tag, 0);
            return;
        }
    };
    match aead_seal(cipher, &key, &nonce, &msg, &[]) {
        Ok((ct, tag)) => {
            let id = insert_obj(CryptoObj::SealedBox(Arc::new(SealedBoxData { nonce, ciphertext: ct, tag })));
            write_handle_result(f, id);
            f.error = 0;
        }
        Err(tag) => throw_ck_error(f, tag, 0),
    }
}
crate::swift_entry!(obuntu_ck_aes_gcm_seal, body_aes_gcm_seal);

/// `AES.GCM.seal<Plaintext, AuthenticatedData>(_ message:, using key:, nonce:, authenticating aad:) throws -> SealedBox`
/// `arg(0)`=&msg, `arg(1)`=&key, `arg(2)`=&opt_nonce, `arg(3)`=&aad, `arg(4)`=Plaintext_md, `arg(5)`=AAD_md, `arg(6)`=Plaintext_wt, `arg(7)`=AAD_wt
extern "C" fn body_aes_gcm_seal_aad(f: &mut abi::Frame) {
    let msg = extract_bytes(f.arg(0), f.arg(4), f.arg(6));
    let key = get_bytes_obj(read_handle_arg(f.arg(1))).unwrap_or_else(|| Arc::new(Vec::new()));
    let nonce = extract_optional_nonce(f.arg(2), t_aes_gcm_nonce().1);
    let aad = extract_bytes(f.arg(3), f.arg(5), f.arg(7));
    let cipher = match aes_gcm_cipher_for_key(&key) {
        Ok(c) => c,
        Err(tag) => {
            throw_ck_error(f, tag, 0);
            return;
        }
    };
    match aead_seal(cipher, &key, &nonce, &msg, &aad) {
        Ok((ct, tag)) => {
            let id = insert_obj(CryptoObj::SealedBox(Arc::new(SealedBoxData { nonce, ciphertext: ct, tag })));
            write_handle_result(f, id);
            f.error = 0;
        }
        Err(tag) => throw_ck_error(f, tag, 0),
    }
}
crate::swift_entry!(obuntu_ck_aes_gcm_seal_aad, body_aes_gcm_seal_aad);

/// `AES.GCM.open(_ sealedBox: SealedBox, using key: SymmetricKey) throws -> Data`
extern "C" fn body_aes_gcm_open(f: &mut abi::Frame) {
    let Some(sb) = get_sealed_box(read_handle_arg(f.arg(0))) else {
        throw_ck_error(f, ERR_INCORRECT_PARAM_SIZE, 0);
        return;
    };
    let key = get_bytes_obj(read_handle_arg(f.arg(1))).unwrap_or_else(|| Arc::new(Vec::new()));
    let cipher = match aes_gcm_cipher_for_key(&key) {
        Ok(c) => c,
        Err(tag) => {
            throw_ck_error(f, tag, 0);
            return;
        }
    };
    match aead_open(cipher, &key, &sb.nonce, &sb.ciphertext, &sb.tag, &[]) {
        Ok(pt) => {
            let (w0, w1) = overlays::data_from_bytes(&pt);
            f.ret2(w0, w1);
            f.error = 0;
        }
        Err(tag) => throw_ck_error(f, tag, 0),
    }
}
crate::swift_entry!(obuntu_ck_aes_gcm_open, body_aes_gcm_open);

/// `AES.GCM.open<AAD: DataProtocol>(_ sealedBox:, using key:, authenticating aad:) throws -> Data`
extern "C" fn body_aes_gcm_open_aad(f: &mut abi::Frame) {
    let Some(sb) = get_sealed_box(read_handle_arg(f.arg(0))) else {
        throw_ck_error(f, ERR_INCORRECT_PARAM_SIZE, 0);
        return;
    };
    let key = get_bytes_obj(read_handle_arg(f.arg(1))).unwrap_or_else(|| Arc::new(Vec::new()));
    let aad = extract_bytes(f.arg(2), f.arg(3), f.arg(4));
    let cipher = match aes_gcm_cipher_for_key(&key) {
        Ok(c) => c,
        Err(tag) => {
            throw_ck_error(f, tag, 0);
            return;
        }
    };
    match aead_open(cipher, &key, &sb.nonce, &sb.ciphertext, &sb.tag, &aad) {
        Ok(pt) => {
            let (w0, w1) = overlays::data_from_bytes(&pt);
            f.ret2(w0, w1);
            f.error = 0;
        }
        Err(tag) => throw_ck_error(f, tag, 0),
    }
}
crate::swift_entry!(obuntu_ck_aes_gcm_open_aad, body_aes_gcm_open_aad);

/// `ChaChaPoly.seal(_:using:nonce:)`
extern "C" fn body_chacha_seal(f: &mut abi::Frame) {
    let msg = extract_bytes(f.arg(0), f.arg(3), f.arg(4));
    let key = get_bytes_obj(read_handle_arg(f.arg(1))).unwrap_or_else(|| Arc::new(Vec::new()));
    if key.len() != 32 {
        throw_ck_error(f, ERR_INCORRECT_KEY_SIZE, 0);
        return;
    }
    let nonce = extract_optional_nonce(f.arg(2), t_chacha_nonce().1);
    let cipher = unsafe { (ossl().evp_chacha20_poly1305)() };
    match aead_seal(cipher, &key, &nonce, &msg, &[]) {
        Ok((ct, tag)) => {
            let id = insert_obj(CryptoObj::SealedBox(Arc::new(SealedBoxData { nonce, ciphertext: ct, tag })));
            write_handle_result(f, id);
            f.error = 0;
        }
        Err(tag) => throw_ck_error(f, tag, 0),
    }
}
crate::swift_entry!(obuntu_ck_chacha_seal, body_chacha_seal);

extern "C" fn body_chacha_seal_aad(f: &mut abi::Frame) {
    let msg = extract_bytes(f.arg(0), f.arg(4), f.arg(6));
    let key = get_bytes_obj(read_handle_arg(f.arg(1))).unwrap_or_else(|| Arc::new(Vec::new()));
    if key.len() != 32 {
        throw_ck_error(f, ERR_INCORRECT_KEY_SIZE, 0);
        return;
    }
    let nonce = extract_optional_nonce(f.arg(2), t_chacha_nonce().1);
    let aad = extract_bytes(f.arg(3), f.arg(5), f.arg(7));
    let cipher = unsafe { (ossl().evp_chacha20_poly1305)() };
    match aead_seal(cipher, &key, &nonce, &msg, &aad) {
        Ok((ct, tag)) => {
            let id = insert_obj(CryptoObj::SealedBox(Arc::new(SealedBoxData { nonce, ciphertext: ct, tag })));
            write_handle_result(f, id);
            f.error = 0;
        }
        Err(tag) => throw_ck_error(f, tag, 0),
    }
}
crate::swift_entry!(obuntu_ck_chacha_seal_aad, body_chacha_seal_aad);

extern "C" fn body_chacha_open(f: &mut abi::Frame) {
    let Some(sb) = get_sealed_box(read_handle_arg(f.arg(0))) else {
        throw_ck_error(f, ERR_INCORRECT_PARAM_SIZE, 0);
        return;
    };
    let key = get_bytes_obj(read_handle_arg(f.arg(1))).unwrap_or_else(|| Arc::new(Vec::new()));
    if key.len() != 32 {
        throw_ck_error(f, ERR_INCORRECT_KEY_SIZE, 0);
        return;
    }
    let cipher = unsafe { (ossl().evp_chacha20_poly1305)() };
    match aead_open(cipher, &key, &sb.nonce, &sb.ciphertext, &sb.tag, &[]) {
        Ok(pt) => {
            let (w0, w1) = overlays::data_from_bytes(&pt);
            f.ret2(w0, w1);
            f.error = 0;
        }
        Err(tag) => throw_ck_error(f, tag, 0),
    }
}
crate::swift_entry!(obuntu_ck_chacha_open, body_chacha_open);

extern "C" fn body_chacha_open_aad(f: &mut abi::Frame) {
    let Some(sb) = get_sealed_box(read_handle_arg(f.arg(0))) else {
        throw_ck_error(f, ERR_INCORRECT_PARAM_SIZE, 0);
        return;
    };
    let key = get_bytes_obj(read_handle_arg(f.arg(1))).unwrap_or_else(|| Arc::new(Vec::new()));
    if key.len() != 32 {
        throw_ck_error(f, ERR_INCORRECT_KEY_SIZE, 0);
        return;
    }
    let aad = extract_bytes(f.arg(2), f.arg(3), f.arg(4));
    let cipher = unsafe { (ossl().evp_chacha20_poly1305)() };
    match aead_open(cipher, &key, &sb.nonce, &sb.ciphertext, &sb.tag, &aad) {
        Ok(pt) => {
            let (w0, w1) = overlays::data_from_bytes(&pt);
            f.ret2(w0, w1);
            f.error = 0;
        }
        Err(tag) => throw_ck_error(f, tag, 0),
    }
}
crate::swift_entry!(obuntu_ck_chacha_open_aad, body_chacha_open_aad);

// ---------------------------------------------------------------- P256.Signing & P256.KeyAgreement

extern "C" fn body_p256_priv_init_compact(f: &mut abi::Frame) {
    let compact = (f.arg(0) & 1) != 0;
    match P256KeyPair::generate(compact) {
        Ok(kp) => {
            let id = insert_obj(CryptoObj::P256Priv(Arc::new(kp)));
            write_handle_result(f, id);
        }
        Err(_) => write_handle_result(f, 0),
    }
}
crate::swift_entry!(obuntu_ck_p256_priv_init_compact, body_p256_priv_init_compact);

extern "C" fn body_p256_priv_init_raw(f: &mut abi::Frame) {
    let raw = extract_bytes(f.arg(0), f.arg(1), f.arg(2));
    match P256KeyPair::from_raw_private(&raw) {
        Ok(kp) => {
            let id = insert_obj(CryptoObj::P256Priv(Arc::new(kp)));
            write_handle_result(f, id);
            f.error = 0;
        }
        Err(tag) => throw_ck_error(f, tag, 0),
    }
}
crate::swift_entry!(obuntu_ck_p256_priv_init_raw, body_p256_priv_init_raw);

extern "C" fn body_p256_priv_init_x963(f: &mut abi::Frame) {
    let x963 = extract_bytes(f.arg(0), f.arg(1), f.arg(2));
    match P256KeyPair::from_x963(&x963) {
        Ok(kp) => {
            let id = insert_obj(CryptoObj::P256Priv(Arc::new(kp)));
            write_handle_result(f, id);
            f.error = 0;
        }
        Err(tag) => throw_ck_error(f, tag, 0),
    }
}
crate::swift_entry!(obuntu_ck_p256_priv_init_x963, body_p256_priv_init_x963);

extern "C" fn body_p256_priv_public_key(f: &mut abi::Frame) {
    let Some(kp) = get_p256_priv(read_handle_arg(f.self_)) else {
        write_handle_result(f, 0);
        return;
    };
    let pubk = P256Public { pub_x963: kp.pub_x963, pub_compressed: kp.pub_compressed };
    let id = insert_obj(CryptoObj::P256Pub(Arc::new(pubk)));
    write_handle_result(f, id);
}
crate::swift_entry!(obuntu_ck_p256_priv_public_key, body_p256_priv_public_key);

extern "C" fn body_p256_priv_raw_rep(f: &mut abi::Frame) {
    let raw = get_p256_priv(read_handle_arg(f.self_)).map(|k| k.priv_raw.to_vec()).unwrap_or_default();
    let (w0, w1) = overlays::data_from_bytes(&raw);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_ck_p256_priv_raw_rep, body_p256_priv_raw_rep);

extern "C" fn body_p256_priv_x963_rep(f: &mut abi::Frame) {
    let mut out = Vec::with_capacity(97);
    if let Some(k) = get_p256_priv(read_handle_arg(f.self_)) {
        out.extend_from_slice(&k.pub_x963);
        out.extend_from_slice(&k.priv_raw);
    }
    let (w0, w1) = overlays::data_from_bytes(&out);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_ck_p256_priv_x963_rep, body_p256_priv_x963_rep);

extern "C" fn body_p256_sign_data(f: &mut abi::Frame) {
    let Some(kp) = get_p256_priv(read_handle_arg(f.self_)) else {
        throw_ck_error(f, ERR_INVALID_PARAM, 0);
        return;
    };
    let data = extract_bytes(f.arg(0), f.arg(1), f.arg(2));
    match p256_sign_data(&kp, &data) {
        Ok((raw, der)) => {
            let id = insert_obj(CryptoObj::P256Sig(Arc::new(EcdsaSigData { raw, der })));
            write_handle_result(f, id);
            f.error = 0;
        }
        Err(tag) => throw_ck_error(f, tag, 0),
    }
}
crate::swift_entry!(obuntu_ck_p256_sign_data, body_p256_sign_data);

extern "C" fn body_p256_sign_digest(f: &mut abi::Frame) {
    let Some(kp) = get_p256_priv(read_handle_arg(f.self_)) else {
        throw_ck_error(f, ERR_INVALID_PARAM, 0);
        return;
    };
    let digest = extract_bytes(f.arg(0), f.arg(1), f.arg(2));
    match p256_sign_digest(&kp, &digest) {
        Ok((raw, der)) => {
            let id = insert_obj(CryptoObj::P256Sig(Arc::new(EcdsaSigData { raw, der })));
            write_handle_result(f, id);
            f.error = 0;
        }
        Err(tag) => throw_ck_error(f, tag, 0),
    }
}
crate::swift_entry!(obuntu_ck_p256_sign_digest, body_p256_sign_digest);

extern "C" fn body_p256_pub_init_octets(f: &mut abi::Frame) {
    let oct = extract_bytes(f.arg(0), f.arg(1), f.arg(2));
    match P256Public::from_octets(&oct) {
        Ok(pk) => {
            let id = insert_obj(CryptoObj::P256Pub(Arc::new(pk)));
            write_handle_result(f, id);
            f.error = 0;
        }
        Err(tag) => throw_ck_error(f, tag, 0),
    }
}
crate::swift_entry!(obuntu_ck_p256_pub_init_octets, body_p256_pub_init_octets);

extern "C" fn body_p256_pub_x963_rep(f: &mut abi::Frame) {
    let out = get_p256_pub(read_handle_arg(f.self_)).map(|k| k.pub_x963.to_vec()).unwrap_or_default();
    let (w0, w1) = overlays::data_from_bytes(&out);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_ck_p256_pub_x963_rep, body_p256_pub_x963_rep);

extern "C" fn body_p256_pub_raw_rep(f: &mut abi::Frame) {
    let out = get_p256_pub(read_handle_arg(f.self_)).map(|k| k.pub_x963[1..65].to_vec()).unwrap_or_default();
    let (w0, w1) = overlays::data_from_bytes(&out);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_ck_p256_pub_raw_rep, body_p256_pub_raw_rep);

extern "C" fn body_p256_pub_compressed_rep(f: &mut abi::Frame) {
    let Some(k) = get_p256_pub(read_handle_arg(f.self_)) else {
        f.ret2(overlays::DATA_NIL.0, overlays::DATA_NIL.1);
        return;
    };
    let (w0, w1) = overlays::data_from_bytes(&k.pub_compressed);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_ck_p256_pub_compressed_rep, body_p256_pub_compressed_rep);

extern "C" fn body_p256_pub_verify_data(f: &mut abi::Frame) {
    let Some(pk) = get_p256_pub(read_handle_arg(f.self_)) else {
        f.ret1(0);
        return;
    };
    let Some(sig) = get_p256_sig(read_handle_arg(f.arg(0))) else {
        f.ret1(0);
        return;
    };
    let data = extract_bytes(f.arg(1), f.arg(2), f.arg(3));
    f.ret1(u64::from(p256_verify_data(&pk, &sig.der, &data)));
}
crate::swift_entry!(obuntu_ck_p256_pub_verify_data, body_p256_pub_verify_data);

extern "C" fn body_p256_pub_verify_digest(f: &mut abi::Frame) {
    let Some(pk) = get_p256_pub(read_handle_arg(f.self_)) else {
        f.ret1(0);
        return;
    };
    let Some(sig) = get_p256_sig(read_handle_arg(f.arg(0))) else {
        f.ret1(0);
        return;
    };
    let digest = extract_bytes(f.arg(1), f.arg(2), f.arg(3));
    f.ret1(u64::from(p256_verify_digest(&pk, &sig.der, &digest)));
}
crate::swift_entry!(obuntu_ck_p256_pub_verify_digest, body_p256_pub_verify_digest);

extern "C" fn body_p256_sig_raw_rep(f: &mut abi::Frame) {
    let out = get_p256_sig(read_handle_arg(f.self_)).map(|s| s.raw.to_vec()).unwrap_or_default();
    let (w0, w1) = overlays::data_from_bytes(&out);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_ck_p256_sig_raw_rep, body_p256_sig_raw_rep);

extern "C" fn body_p256_sig_der_rep(f: &mut abi::Frame) {
    let out = get_p256_sig(read_handle_arg(f.self_)).map(|s| s.der.clone()).unwrap_or_default();
    let (w0, w1) = overlays::data_from_bytes(&out);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_ck_p256_sig_der_rep, body_p256_sig_der_rep);

extern "C" fn body_p256_sig_init_raw(f: &mut abi::Frame) {
    let raw_vec = extract_bytes(f.arg(0), f.arg(1), f.arg(2));
    match ecdsa_raw_to_der(&raw_vec) {
        Ok(der) => {
            let mut raw = [0u8; 64];
            raw.copy_from_slice(&raw_vec);
            let id = insert_obj(CryptoObj::P256Sig(Arc::new(EcdsaSigData { raw, der })));
            write_handle_result(f, id);
            f.error = 0;
        }
        Err(tag) => throw_ck_error(f, tag, 0),
    }
}
crate::swift_entry!(obuntu_ck_p256_sig_init_raw, body_p256_sig_init_raw);

extern "C" fn body_p256_sig_init_der(f: &mut abi::Frame) {
    let der = extract_bytes(f.arg(0), f.arg(1), f.arg(2));
    match ecdsa_der_to_raw(&der) {
        Ok(raw) => {
            let id = insert_obj(CryptoObj::P256Sig(Arc::new(EcdsaSigData { raw, der })));
            write_handle_result(f, id);
            f.error = 0;
        }
        Err(tag) => throw_ck_error(f, tag, 0),
    }
}
crate::swift_entry!(obuntu_ck_p256_sig_init_der, body_p256_sig_init_der);

extern "C" fn body_p256_ka_shared_secret(f: &mut abi::Frame) {
    let Some(priv_kp) = get_p256_priv(read_handle_arg(f.self_)) else {
        throw_ck_error(f, ERR_INVALID_PARAM, 0);
        return;
    };
    let Some(peer_pk) = get_p256_pub(read_handle_arg(f.arg(0))) else {
        throw_ck_error(f, ERR_INVALID_PARAM, 0);
        return;
    };
    match p256_ecdh(&priv_kp, &peer_pk) {
        Ok(secret) => {
            let id = insert_obj(CryptoObj::Bytes(Arc::new(secret)));
            write_handle_result(f, id);
            f.error = 0;
        }
        Err(tag) => throw_ck_error(f, tag, 0),
    }
}
crate::swift_entry!(obuntu_ck_p256_ka_shared_secret, body_p256_ka_shared_secret);

// ---------------------------------------------------------------- Curve25519 (Ed25519 & X25519) & SharedSecret & HKDF

extern "C" fn body_ed25519_priv_init(f: &mut abi::Frame) {
    match raw_pkey_keygen(EVP_PKEY_ED25519) {
        Ok((priv_k, pub_k)) => {
            let id = insert_obj(CryptoObj::Curve25519Priv { priv_k, pub_k });
            write_handle_result(f, id);
        }
        Err(_) => write_handle_result(f, 0),
    }
}
crate::swift_entry!(obuntu_ck_ed25519_priv_init, body_ed25519_priv_init);

extern "C" fn body_ed25519_priv_init_raw(f: &mut abi::Frame) {
    let raw = extract_bytes(f.arg(0), f.arg(1), f.arg(2));
    match raw_pkey_pub_from_priv(EVP_PKEY_ED25519, &raw) {
        Ok((priv_k, pub_k)) => {
            let id = insert_obj(CryptoObj::Curve25519Priv { priv_k, pub_k });
            write_handle_result(f, id);
            f.error = 0;
        }
        Err(tag) => throw_ck_error(f, tag, 0),
    }
}
crate::swift_entry!(obuntu_ck_ed25519_priv_init_raw, body_ed25519_priv_init_raw);

extern "C" fn body_x25519_priv_init(f: &mut abi::Frame) {
    match raw_pkey_keygen(EVP_PKEY_X25519) {
        Ok((priv_k, pub_k)) => {
            let id = insert_obj(CryptoObj::Curve25519Priv { priv_k, pub_k });
            write_handle_result(f, id);
        }
        Err(_) => write_handle_result(f, 0),
    }
}
crate::swift_entry!(obuntu_ck_x25519_priv_init, body_x25519_priv_init);

extern "C" fn body_x25519_priv_init_raw(f: &mut abi::Frame) {
    let raw = extract_bytes(f.arg(0), f.arg(1), f.arg(2));
    match raw_pkey_pub_from_priv(EVP_PKEY_X25519, &raw) {
        Ok((priv_k, pub_k)) => {
            let id = insert_obj(CryptoObj::Curve25519Priv { priv_k, pub_k });
            write_handle_result(f, id);
            f.error = 0;
        }
        Err(tag) => throw_ck_error(f, tag, 0),
    }
}
crate::swift_entry!(obuntu_ck_x25519_priv_init_raw, body_x25519_priv_init_raw);

extern "C" fn body_c25519_priv_raw_rep(f: &mut abi::Frame) {
    let out = get_c25519_priv(read_handle_arg(f.self_)).map(|(pr, _)| pr.to_vec()).unwrap_or_default();
    let (w0, w1) = overlays::data_from_bytes(&out);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_ck_c25519_priv_raw_rep, body_c25519_priv_raw_rep);

extern "C" fn body_c25519_priv_pub(f: &mut abi::Frame) {
    let Some((_, pub_k)) = get_c25519_priv(read_handle_arg(f.self_)) else {
        write_handle_result(f, 0);
        return;
    };
    let id = insert_obj(CryptoObj::Curve25519Pub(pub_k));
    write_handle_result(f, id);
}
crate::swift_entry!(obuntu_ck_c25519_priv_pub, body_c25519_priv_pub);

extern "C" fn body_c25519_pub_init_raw(f: &mut abi::Frame) {
    let raw = extract_bytes(f.arg(0), f.arg(1), f.arg(2));
    if raw.len() != 32 {
        throw_ck_error(f, ERR_INCORRECT_KEY_SIZE, 0);
        return;
    }
    let mut pub_k = [0u8; 32];
    pub_k.copy_from_slice(&raw);
    let id = insert_obj(CryptoObj::Curve25519Pub(pub_k));
    write_handle_result(f, id);
    f.error = 0;
}
crate::swift_entry!(obuntu_ck_c25519_pub_init_raw, body_c25519_pub_init_raw);

extern "C" fn body_c25519_pub_raw_rep(f: &mut abi::Frame) {
    let out = get_c25519_pub(read_handle_arg(f.self_)).map(|p| p.to_vec()).unwrap_or_default();
    let (w0, w1) = overlays::data_from_bytes(&out);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_ck_c25519_pub_raw_rep, body_c25519_pub_raw_rep);

extern "C" fn body_ed25519_sign(f: &mut abi::Frame) {
    let Some((priv_k, _)) = get_c25519_priv(read_handle_arg(f.self_)) else {
        throw_ck_error(f, ERR_INVALID_PARAM, 0);
        return;
    };
    let data = extract_bytes(f.arg(0), f.arg(1), f.arg(2));
    match ed25519_sign(&priv_k, &data) {
        Ok(sig) => {
            let (w0, w1) = overlays::data_from_bytes(&sig);
            f.ret2(w0, w1);
            f.error = 0;
        }
        Err(tag) => throw_ck_error(f, tag, 0),
    }
}
crate::swift_entry!(obuntu_ck_ed25519_sign, body_ed25519_sign);

extern "C" fn body_ed25519_verify(f: &mut abi::Frame) {
    let Some(pub_k) = get_c25519_pub(read_handle_arg(f.self_)) else {
        f.ret1(0);
        return;
    };
    let sig = extract_bytes(f.arg(0), f.arg(2), f.arg(4));
    let data = extract_bytes(f.arg(1), f.arg(3), f.arg(5));
    f.ret1(u64::from(ed25519_verify(&pub_k, &sig, &data)));
}
crate::swift_entry!(obuntu_ck_ed25519_verify, body_ed25519_verify);

extern "C" fn body_x25519_shared_secret(f: &mut abi::Frame) {
    let Some((priv_k, _)) = get_c25519_priv(read_handle_arg(f.self_)) else {
        throw_ck_error(f, ERR_INVALID_PARAM, 0);
        return;
    };
    let Some(peer_pub) = get_c25519_pub(read_handle_arg(f.arg(0))) else {
        throw_ck_error(f, ERR_INVALID_PARAM, 0);
        return;
    };
    match x25519_derive(&priv_k, &peer_pub) {
        Ok(secret) => {
            let id = insert_obj(CryptoObj::Bytes(Arc::new(secret)));
            write_handle_result(f, id);
            f.error = 0;
        }
        Err(tag) => throw_ck_error(f, tag, 0),
    }
}
crate::swift_entry!(obuntu_ck_x25519_shared_secret, body_x25519_shared_secret);

/// `SharedSecret.hkdfDerivedSymmetricKey(using:salt:sharedInfo:outputByteCount:)`
extern "C" fn body_shared_secret_hkdf(f: &mut abi::Frame) {
    let ikm = get_bytes_obj(read_handle_arg(f.self_)).unwrap_or_else(|| Arc::new(Vec::new()));
    let alg = alg_from_hash_md(f.arg(0)).or_else(|| alg_from_hash_md(f.arg(4))).unwrap_or(HashAlg::Sha256);
    let salt = extract_bytes(f.arg(1), f.arg(5), f.arg(8));
    let info = extract_bytes(f.arg(2), f.arg(6), f.arg(9));
    let out_len = (f.arg(3) as usize).min(4096);
    let prk = hkdf_extract(alg, &salt, &ikm);
    let okm = hkdf_expand(alg, &prk, &info, out_len);
    let id = insert_obj(CryptoObj::Bytes(Arc::new(okm)));
    write_handle_result(f, id);
}
crate::swift_entry!(obuntu_ck_shared_secret_hkdf, body_shared_secret_hkdf);

/// `SharedSecret.x963DerivedSymmetricKey(using:sharedInfo:outputByteCount:)`
extern "C" fn body_shared_secret_x963(f: &mut abi::Frame) {
    let secret = get_bytes_obj(read_handle_arg(f.self_)).unwrap_or_else(|| Arc::new(Vec::new()));
    let alg = alg_from_hash_md(f.arg(0)).or_else(|| alg_from_hash_md(f.arg(3))).unwrap_or(HashAlg::Sha256);
    let info = extract_bytes(f.arg(1), f.arg(4), f.arg(6));
    let out_len = (f.arg(2) as usize).min(4096);
    let okm = x963_kdf(alg, &secret, &info, out_len);
    let id = insert_obj(CryptoObj::Bytes(Arc::new(okm)));
    write_handle_result(f, id);
}
crate::swift_entry!(obuntu_ck_shared_secret_x963, body_shared_secret_x963);

/// `HKDF<H>.deriveKey(inputKeyMaterial:salt:info:outputByteCount:)`
extern "C" fn body_hkdf_derive_key(f: &mut abi::Frame) {
    let ikm = get_bytes_obj(read_handle_arg(f.arg(0))).unwrap_or_else(|| Arc::new(Vec::new()));
    let salt = extract_bytes(f.arg(1), f.arg(5), f.arg(8));
    let info = extract_bytes(f.arg(2), f.arg(6), f.arg(9));
    let out_len = (f.arg(3) as usize).min(4096);
    let alg = alg_from_hash_md(f.arg(4)).unwrap_or(HashAlg::Sha256);
    let prk = hkdf_extract(alg, &salt, &ikm);
    let okm = hkdf_expand(alg, &prk, &info, out_len);
    let id = insert_obj(CryptoObj::Bytes(Arc::new(okm)));
    write_handle_result(f, id);
}
crate::swift_entry!(obuntu_ck_hkdf_derive_key, body_hkdf_derive_key);

// ---------------------------------------------------------------- Foundation.ContiguousBytes witnesses

extern "C" fn body_data_cb_wub(f: &mut abi::Frame) {
    let fn_ptr = f.arg(0);
    let ctx = f.arg(1);
    let bytes = if f.self_ >= 0x1000 {
        overlays::data_words_to_vec(rd64(f.self_), rd64(f.self_ + 8))
    } else {
        Vec::new()
    };
    call_with_unsafe_bytes_closure(f, fn_ptr, ctx, &bytes);
}
crate::swift_entry!(obuntu_ck_data_cb_wub, body_data_cb_wub);

extern "C" fn body_rawbuf_cb_wub(f: &mut abi::Frame) {
    let fn_ptr = f.arg(0);
    let ctx = f.arg(1);
    let (start, end) = if f.self_ >= 0x1000 { (rd64(f.self_), rd64(f.self_ + 8)) } else { (0, 0) };
    if fn_ptr != 0 {
        let mut c = abi::SwiftCall { func: fn_ptr, self_: ctx, indirect: f.indirect, ..Default::default() };
        c.gpr[0] = start;
        c.gpr[1] = end;
        abi::invoke(&mut c);
        f.ret = c.ret;
        f.fret = c.fret;
        f.error = c.error;
    }
}
crate::swift_entry!(obuntu_ck_rawbuf_cb_wub, body_rawbuf_cb_wub);

extern "C" fn body_array_cb_wub(f: &mut abi::Frame) {
    let fn_ptr = f.arg(0);
    let ctx = f.arg(1);
    let bytes = if f.self_ >= 0x1000 { swift_array_u8_to_vec(rd64(f.self_)) } else { Vec::new() };
    call_with_unsafe_bytes_closure(f, fn_ptr, ctx, &bytes);
}
crate::swift_entry!(obuntu_ck_array_cb_wub, body_array_cb_wub);

extern "C" fn body_coll1_cb_wub(f: &mut abi::Frame) {
    let fn_ptr = f.arg(0);
    let ctx = f.arg(1);
    let byte = if f.self_ >= 0x1000 { [rd8(f.self_)] } else { [0u8] };
    call_with_unsafe_bytes_closure(f, fn_ptr, ctx, &byte);
}
crate::swift_entry!(obuntu_ck_coll1_cb_wub, body_coll1_cb_wub);

fn make_cb_wt_and_conf(type_desc: u64, wub_entry: u64) -> (u64, u64) {
    let p = proto_contiguous_bytes();
    let base = desc::protocol_requirements_start(p);
    let mut witnesses = [0u64; 8];
    if let Some(req) = protocols::requirement("_$s10Foundation15ContiguousBytesP010withUnsafeC0yqd__qd__SWKXEKlFTq") {
        let idx = ((req - base) / 8) as usize;
        if idx < witnesses.len() {
            witnesses[idx] = wub_entry;
        }
    }
    let wt = stdlib::make_witness_table(p, type_desc, &witnesses);
    (rd64(wt), wt)
}

fn cb_data() -> (u64, u64) {
    static C: OnceLock<(u64, u64)> = OnceLock::new();
    *C.get_or_init(|| make_cb_wt_and_conf(overlays::desc_data(), crate::entry_addr!(obuntu_ck_data_cb_wub)))
}

fn cb_rawbuf() -> (u64, u64) {
    static C: OnceLock<(u64, u64)> = OnceLock::new();
    *C.get_or_init(|| {
        let d = stdlib::resolve("_$sSWMn").unwrap_or_else(|| stdlib::make_value_type("Swift", "UnsafeRawBufferPointer", false, metadata::make_vwt(metadata::pod_spec(16, 7))).0);
        make_cb_wt_and_conf(d, crate::entry_addr!(obuntu_ck_rawbuf_cb_wub))
    })
}

extern "C" fn instantiate_array_cb_wt(wt: u64, _ty: u64, _inst_args: u64) {
    let p = proto_contiguous_bytes();
    let base = desc::protocol_requirements_start(p);
    if let Some(req) = protocols::requirement("_$s10Foundation15ContiguousBytesP010withUnsafeC0yqd__qd__SWKXEKlFTq") {
        wr64(wt + 8 + (req - base), crate::entry_addr!(obuntu_ck_array_cb_wub));
    }
}

fn cd_array_cb() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| stdlib::make_generic_conformance_desc(proto_contiguous_bytes(), stdlib::desc_array(), instantiate_array_cb_wt))
}

fn cd_arrayslice_cb() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        let d = super::meta_synth::resolve("_$ss10ArraySliceVMn").unwrap_or_else(|| stdlib::desc_array());
        stdlib::make_generic_conformance_desc(proto_contiguous_bytes(), d, instantiate_array_cb_wt)
    })
}

extern "C" fn instantiate_coll1_cb_wt(wt: u64, _ty: u64, _inst_args: u64) {
    let p = proto_contiguous_bytes();
    let base = desc::protocol_requirements_start(p);
    if let Some(req) = protocols::requirement("_$s10Foundation15ContiguousBytesP010withUnsafeC0yqd__qd__SWKXEKlFTq") {
        wr64(wt + 8 + (req - base), crate::entry_addr!(obuntu_ck_coll1_cb_wub));
    }
}

fn cd_coll1_cb() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        let d = super::meta_synth::resolve("_$ss15CollectionOfOneVMn").unwrap_or_else(|| stdlib::desc_array());
        stdlib::make_generic_conformance_desc(proto_contiguous_bytes(), d, instantiate_coll1_cb_wt)
    })
}

// ---------------------------------------------------------------- Protocol Conformances (HashFunction, Digest, Sequence, ContiguousBytes, Equatable)

fn make_hash_fn_conf(type_desc: u64, digest_md: u64, digest_wt: u64, init_fn: u64, upd_fn: u64, fin_fn: u64, blk_fn: u64) -> u64 {
    let p = proto_hash_function();
    let base = desc::protocol_requirements_start(p);
    let mut w = [0u64; 16];
    let mut set = |sym: &str, val: u64| {
        if let Some(req) = protocols::requirement(sym) {
            let idx = ((req - base) / 8) as usize;
            if idx < w.len() {
                w[idx] = val;
            }
        }
    };
    set("_$s6Digest9CryptoKit12HashFunctionPTl", digest_md);
    set("_$s9CryptoKit12HashFunctionP6DigestAC_AA0D0Tn", digest_wt);
    set("_$s9CryptoKit12HashFunctionP14blockByteCountSivgZTq", blk_fn);
    set("_$s9CryptoKit12HashFunctionPxycfCTq", init_fn);
    set("_$s9CryptoKit12HashFunctionP6update13bufferPointerySW_tFTq", upd_fn);
    set("_$s9CryptoKit12HashFunctionP8finalize6DigestQzyFTq", fin_fn);
    stdlib::make_conformance_desc(p, type_desc, &w)
}

fn make_seq_u8_conf(type_desc: u64, make_iter_fn: u64) -> u64 {
    let p = stdlib::proto_sequence();
    let base = desc::protocol_requirements_start(p);
    let arr_u8_md = stdlib::md_array(stdlib::md_uint8());
    let iter_md = stdlib::md_indexing_iterator(arr_u8_md);
    let cd_it = stdlib::resolve("_$ss16IndexingIteratorVyxGStsMc").unwrap_or(0);
    let iter_wt = if cd_it != 0 { conformance::swift_getWitnessTable(cd_it, iter_md, 0) } else { 0 };
    let mut w = [0u64; 16];
    let mut set = |sym: &str, val: u64| {
        if let Some(req) = protocols::requirement(sym) {
            let idx = ((req - base) / 8) as usize;
            if idx < w.len() {
                w[idx] = val;
            }
        }
    };
    set("_$s7ElementSTTl", stdlib::md_uint8());
    set("_$s8IteratorSTTl", iter_md);
    set("_$sST8IteratorST_StTn", iter_wt);
    set("_$sST12makeIterator0B0QzyFTq", make_iter_fn);
    stdlib::make_conformance_desc(p, type_desc, &w)
}

fn make_digest_conf(type_desc: u64, bc_fn: u64, seq_wt: u64, cb_wt: u64, eq_wt: u64) -> u64 {
    let p = proto_digest();
    let base = desc::protocol_requirements_start(p);
    let mut w = [0u64; 16];
    let mut set = |sym: &str, val: u64| {
        if let Some(req) = protocols::requirement(sym) {
            let idx = ((req - base) / 8) as usize;
            if idx < w.len() {
                w[idx] = val;
            }
        }
    };
    set("_$s9CryptoKit6DigestPSTTb", seq_wt);
    set("_$s9CryptoKit6DigestP10Foundation15ContiguousBytesTb", cb_wt);
    set("_$s9CryptoKit6DigestPSQTb", eq_wt);
    set("_$s9CryptoKit6DigestP9byteCountSivgZTq", bc_fn);
    stdlib::make_conformance_desc(p, type_desc, &w)
}

fn make_eq_conf(type_desc: u64, eq_fn: u64) -> u64 {
    let p = stdlib::proto_equatable();
    let base = desc::protocol_requirements_start(p);
    let mut w = [0u64; 4];
    if let Some(req) = protocols::requirement("_$sSQ2eeoiySbx_xtFZTq") {
        let idx = ((req - base) / 8) as usize;
        if idx < w.len() {
            w[idx] = eq_fn;
        }
    }
    stdlib::make_conformance_desc(p, type_desc, &w)
}

fn conf_sha256d_cb() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| make_cb_wt_and_conf(t_sha256_digest().0, crate::entry_addr!(obuntu_ck_sha256d_wub)).0) }
fn conf_sha384d_cb() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| make_cb_wt_and_conf(t_sha384_digest().0, crate::entry_addr!(obuntu_ck_sha384d_wub)).0) }
fn conf_sha512d_cb() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| make_cb_wt_and_conf(t_sha512_digest().0, crate::entry_addr!(obuntu_ck_sha512d_wub)).0) }
fn conf_sha1d_cb() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| make_cb_wt_and_conf(t_sha1_digest().0, crate::entry_addr!(obuntu_ck_sha1d_wub)).0) }
fn conf_md5d_cb() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| make_cb_wt_and_conf(t_md5_digest().0, crate::entry_addr!(obuntu_ck_md5d_wub)).0) }
fn conf_symkey_cb() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| make_cb_wt_and_conf(t_sym_key().0, crate::entry_addr!(obuntu_ck_symkey_with_unsafe_bytes)).0) }
fn conf_aes_nonce_cb() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| make_cb_wt_and_conf(t_aes_gcm_nonce().0, crate::entry_addr!(obuntu_ck_nonce_wub)).0) }
fn conf_chacha_nonce_cb() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| make_cb_wt_and_conf(t_chacha_nonce().0, crate::entry_addr!(obuntu_ck_nonce_wub)).0) }
fn conf_shared_secret_cb() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| make_cb_wt_and_conf(t_shared_secret().0, crate::entry_addr!(obuntu_ck_symkey_with_unsafe_bytes)).0) }

fn conf_sha256d_seq() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| make_seq_u8_conf(t_sha256_digest().0, crate::entry_addr!(obuntu_ck_sha256d_iter))) }
fn conf_sha384d_seq() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| make_seq_u8_conf(t_sha384_digest().0, crate::entry_addr!(obuntu_ck_sha384d_iter))) }
fn conf_sha512d_seq() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| make_seq_u8_conf(t_sha512_digest().0, crate::entry_addr!(obuntu_ck_sha512d_iter))) }
fn conf_sha1d_seq() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| make_seq_u8_conf(t_sha1_digest().0, crate::entry_addr!(obuntu_ck_sha1d_iter))) }
fn conf_md5d_seq() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| make_seq_u8_conf(t_md5_digest().0, crate::entry_addr!(obuntu_ck_md5d_iter))) }
fn conf_aes_nonce_seq() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| make_seq_u8_conf(t_aes_gcm_nonce().0, crate::entry_addr!(obuntu_ck_nonce_make_iter))) }
fn conf_chacha_nonce_seq() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| make_seq_u8_conf(t_chacha_nonce().0, crate::entry_addr!(obuntu_ck_nonce_make_iter))) }

fn conf_sha256d_eq() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| make_eq_conf(t_sha256_digest().0, crate::entry_addr!(obuntu_ck_sha256d_eq))) }
fn conf_sha384d_eq() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| make_eq_conf(t_sha384_digest().0, crate::entry_addr!(obuntu_ck_sha384d_eq))) }
fn conf_sha512d_eq() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| make_eq_conf(t_sha512_digest().0, crate::entry_addr!(obuntu_ck_sha512d_eq))) }
fn conf_sha1d_eq() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| make_eq_conf(t_sha1_digest().0, crate::entry_addr!(obuntu_ck_sha1d_eq))) }
fn conf_md5d_eq() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| make_eq_conf(t_md5_digest().0, crate::entry_addr!(obuntu_ck_md5d_eq))) }
fn conf_symkey_eq() -> u64 { static C: OnceLock<u64> = OnceLock::new(); *C.get_or_init(|| make_eq_conf(t_sym_key().0, crate::entry_addr!(obuntu_ck_symkey_eq))) }

fn conf_sha256d_digest() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        let md = t_sha256_digest().1;
        let seq_wt = conformance::swift_getWitnessTable(conf_sha256d_seq(), md, 0);
        let cb_wt = conformance::swift_getWitnessTable(conf_sha256d_cb(), md, 0);
        let eq_wt = conformance::swift_getWitnessTable(conf_sha256d_eq(), md, 0);
        make_digest_conf(t_sha256_digest().0, crate::entry_addr!(obuntu_ck_sha256_bc), seq_wt, cb_wt, eq_wt)
    })
}

fn conf_sha384d_digest() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        let md = t_sha384_digest().1;
        let seq_wt = conformance::swift_getWitnessTable(conf_sha384d_seq(), md, 0);
        let cb_wt = conformance::swift_getWitnessTable(conf_sha384d_cb(), md, 0);
        let eq_wt = conformance::swift_getWitnessTable(conf_sha384d_eq(), md, 0);
        make_digest_conf(t_sha384_digest().0, crate::entry_addr!(obuntu_ck_sha384_bc), seq_wt, cb_wt, eq_wt)
    })
}

fn conf_sha512d_digest() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        let md = t_sha512_digest().1;
        let seq_wt = conformance::swift_getWitnessTable(conf_sha512d_seq(), md, 0);
        let cb_wt = conformance::swift_getWitnessTable(conf_sha512d_cb(), md, 0);
        let eq_wt = conformance::swift_getWitnessTable(conf_sha512d_eq(), md, 0);
        make_digest_conf(t_sha512_digest().0, crate::entry_addr!(obuntu_ck_sha512_bc), seq_wt, cb_wt, eq_wt)
    })
}

fn conf_sha1d_digest() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        let md = t_sha1_digest().1;
        let seq_wt = conformance::swift_getWitnessTable(conf_sha1d_seq(), md, 0);
        let cb_wt = conformance::swift_getWitnessTable(conf_sha1d_cb(), md, 0);
        let eq_wt = conformance::swift_getWitnessTable(conf_sha1d_eq(), md, 0);
        make_digest_conf(t_sha1_digest().0, crate::entry_addr!(obuntu_ck_sha1_bc), seq_wt, cb_wt, eq_wt)
    })
}

fn conf_md5d_digest() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        let md = t_md5_digest().1;
        let seq_wt = conformance::swift_getWitnessTable(conf_md5d_seq(), md, 0);
        let cb_wt = conformance::swift_getWitnessTable(conf_md5d_cb(), md, 0);
        let eq_wt = conformance::swift_getWitnessTable(conf_md5d_eq(), md, 0);
        make_digest_conf(t_md5_digest().0, crate::entry_addr!(obuntu_ck_md5_bc), seq_wt, cb_wt, eq_wt)
    })
}

fn conf_sha256_hf() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        let d_wt = conformance::swift_getWitnessTable(conf_sha256d_digest(), t_sha256_digest().1, 0);
        make_hash_fn_conf(
            t_sha256().0,
            t_sha256_digest().1,
            d_wt,
            crate::entry_addr!(obuntu_ck_sha256_init),
            crate::entry_addr!(obuntu_ck_sha256_upd),
            crate::entry_addr!(obuntu_ck_sha256_fin),
            crate::entry_addr!(obuntu_ck_sha256_blk),
        )
    })
}

fn conf_sha384_hf() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        let d_wt = conformance::swift_getWitnessTable(conf_sha384d_digest(), t_sha384_digest().1, 0);
        make_hash_fn_conf(
            t_sha384().0,
            t_sha384_digest().1,
            d_wt,
            crate::entry_addr!(obuntu_ck_sha384_init),
            crate::entry_addr!(obuntu_ck_sha384_upd),
            crate::entry_addr!(obuntu_ck_sha384_fin),
            crate::entry_addr!(obuntu_ck_sha384_blk),
        )
    })
}

fn conf_sha512_hf() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        let d_wt = conformance::swift_getWitnessTable(conf_sha512d_digest(), t_sha512_digest().1, 0);
        make_hash_fn_conf(
            t_sha512().0,
            t_sha512_digest().1,
            d_wt,
            crate::entry_addr!(obuntu_ck_sha512_init),
            crate::entry_addr!(obuntu_ck_sha512_upd),
            crate::entry_addr!(obuntu_ck_sha512_fin),
            crate::entry_addr!(obuntu_ck_sha512_blk),
        )
    })
}

fn conf_sha1_hf() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        let d_wt = conformance::swift_getWitnessTable(conf_sha1d_digest(), t_sha1_digest().1, 0);
        make_hash_fn_conf(
            t_sha1().0,
            t_sha1_digest().1,
            d_wt,
            crate::entry_addr!(obuntu_ck_sha1_init),
            crate::entry_addr!(obuntu_ck_sha1_upd),
            crate::entry_addr!(obuntu_ck_sha1_fin),
            crate::entry_addr!(obuntu_ck_sha1_blk),
        )
    })
}

fn conf_md5_hf() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| {
        let d_wt = conformance::swift_getWitnessTable(conf_md5d_digest(), t_md5_digest().1, 0);
        make_hash_fn_conf(
            t_md5().0,
            t_md5_digest().1,
            d_wt,
            crate::entry_addr!(obuntu_ck_md5_init),
            crate::entry_addr!(obuntu_ck_md5_upd),
            crate::entry_addr!(obuntu_ck_md5_fin),
            crate::entry_addr!(obuntu_ck_md5_blk),
        )
    })
}

extern "C" fn instantiate_hmac_code_seq_wt(wt: u64, _ty: u64, _inst_args: u64) {
    let p = stdlib::proto_sequence();
    let base = desc::protocol_requirements_start(p);
    let arr_u8_md = stdlib::md_array(stdlib::md_uint8());
    let iter_md = stdlib::md_indexing_iterator(arr_u8_md);
    let cd_it = stdlib::resolve("_$ss16IndexingIteratorVyxGStsMc").unwrap_or(0);
    let iter_wt = if cd_it != 0 { conformance::swift_getWitnessTable(cd_it, iter_md, 0) } else { 0 };
    let set = |sym: &str, val: u64| {
        if let Some(req) = protocols::requirement(sym) {
            wr64(wt + 8 + (req - base), val);
        }
    };
    set("_$s7ElementSTTl", stdlib::md_uint8());
    set("_$s8IteratorSTTl", iter_md);
    set("_$sST8IteratorST_StTn", iter_wt);
    set("_$sST12makeIterator0B0QzyFTq", crate::entry_addr!(obuntu_ck_hmac_code_make_iter));
}

fn cd_hmac_code_seq() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| stdlib::make_generic_conformance_desc(stdlib::proto_sequence(), desc_hashed_auth_code(), instantiate_hmac_code_seq_wt))
}

extern "C" fn instantiate_hmac_code_cb_wt(wt: u64, _ty: u64, _inst_args: u64) {
    let p = proto_contiguous_bytes();
    let base = desc::protocol_requirements_start(p);
    if let Some(req) = protocols::requirement("_$s10Foundation15ContiguousBytesP010withUnsafeC0yqd__qd__SWKXEKlFTq") {
        wr64(wt + 8 + (req - base), crate::entry_addr!(obuntu_ck_hmac_code_wub));
    }
}

fn cd_hmac_code_cb() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| stdlib::make_generic_conformance_desc(proto_contiguous_bytes(), desc_hashed_auth_code(), instantiate_hmac_code_cb_wt))
}

extern "C" fn instantiate_hmac_code_mac_wt(wt: u64, ty: u64, _inst_args: u64) {
    let p = proto_mac();
    let base = desc::protocol_requirements_start(p);
    let seq_wt = conformance::swift_getWitnessTable(cd_hmac_code_seq(), ty, 0);
    let cb_wt = conformance::swift_getWitnessTable(cd_hmac_code_cb(), ty, 0);
    let set = |sym: &str, val: u64| {
        if let Some(req) = protocols::requirement(sym) {
            wr64(wt + 8 + (req - base), val);
        }
    };
    set("_$s9CryptoKit25MessageAuthenticationCodePSTTb", seq_wt);
    set("_$s9CryptoKit25MessageAuthenticationCodeP10Foundation15ContiguousBytesTb", cb_wt);
    set("_$s9CryptoKit25MessageAuthenticationCodeP9byteCountSivgTq", crate::entry_addr!(obuntu_ck_hmac_code_bytecount));
}

fn cd_hmac_code_mac() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| stdlib::make_generic_conformance_desc(proto_mac(), desc_hashed_auth_code(), instantiate_hmac_code_mac_wt))
}

// ---------------------------------------------------------------- Initialization & Symbol Resolution

pub fn ensure() {
    static INIT: OnceLock<()> = OnceLock::new();
    INIT.get_or_init(|| {
        let _ = proto_contiguous_bytes();
        let _ = proto_data_protocol();
        let _ = proto_hash_function();
        let _ = proto_digest();
        let _ = proto_mac();
        let _ = t_cryptokit_error();
        let _ = t_sym_key_size();
        let _ = t_sym_key();
        let _ = t_sha256();
        let _ = t_sha256_digest();
        let _ = t_aes_gcm_nonce();
        let _ = t_aes_gcm_sealed_box();
        let _ = t_p256_sign_priv();
        let _ = t_p256_sign_pub();
        let _ = t_p256_sign_sig();
        let _ = desc_hashed_auth_code();
    });
}

pub fn resolve(name: &str) -> Option<u64> {
    if !name.starts_with("_$s9CryptoKit")
        && !name.contains("15ContiguousBytes")
    {
        return None;
    }
    ensure();

    let hit = match name {
        // Foundation.ContiguousBytes real protocol & conformances
        "_$s10Foundation15ContiguousBytesMp" => proto_contiguous_bytes(),
        "_$s10Foundation4DataVAA15ContiguousBytesAAWP" => cb_data().1,
        "_$s10Foundation4DataVAA15ContiguousBytesAAMc" => cb_data().0,
        "_$sSW10Foundation15ContiguousBytesAAWP" => cb_rawbuf().1,
        "_$sSW10Foundation15ContiguousBytesAAMc" => cb_rawbuf().0,
        "_$sSayxG10Foundation15ContiguousBytesABs5UInt8VRszlMc" => cd_array_cb(),
        "_$ss10ArraySliceVyxG10Foundation15ContiguousBytesADs5UInt8VRszlMc" => cd_arrayslice_cb(),
        "_$ss15CollectionOfOneVyxG10Foundation15ContiguousBytesADs5UInt8VRszlMc" => cd_coll1_cb(),

        // Protocols
        "_$s9CryptoKit12HashFunctionMp" => proto_hash_function(),
        "_$s9CryptoKit6DigestMp" => proto_digest(),
        "_$s9CryptoKit25MessageAuthenticationCodeMp" => proto_mac(),

        // CryptoKitError
        "_$s9CryptoKit0aB5ErrorOMa" => ma_ck::<0> as *const () as u64,
        "_$s9CryptoKit0aB5ErrorOMn" => t_cryptokit_error().0,
        "_$s9CryptoKit0aB5ErrorON" => t_cryptokit_error().1,
        "_$s9CryptoKit0aB5ErrorOs0C0AAMc" => conf_cryptokit_error(),
        "_$s9CryptoKit0aB5ErrorOs0C0AAWP" => wt_cryptokit_error(),
        "_$s9CryptoKit0aB5ErrorO25underlyingCoreCryptoErroryACs5Int32V_tcACmFWC" => tag_err_underlying(),
        "_$s9CryptoKit0aB5ErrorO16incorrectKeySizeyA2CmFWC" => tag_err_key_size(),
        "_$s9CryptoKit0aB5ErrorO22incorrectParameterSizeyA2CmFWC" => tag_err_param_size(),
        "_$s9CryptoKit0aB5ErrorO21authenticationFailureyA2CmFWC" => tag_err_auth_fail(),
        "_$s9CryptoKit0aB5ErrorO13unwrapFailureyA2CmFWC" => tag_err_unwrap_fail(),
        "_$s9CryptoKit0aB5ErrorO16invalidParameteryA2CmFWC" => tag_err_invalid_param(),

        // SymmetricKeySize
        "_$s9CryptoKit16SymmetricKeySizeVMa" => ma_ck::<1> as *const () as u64,
        "_$s9CryptoKit16SymmetricKeySizeVMn" => t_sym_key_size().0,
        "_$s9CryptoKit16SymmetricKeySizeVN" => t_sym_key_size().1,
        "_$s9CryptoKit16SymmetricKeySizeV7bits128ACvgZ" => crate::entry_addr!(obuntu_ck_keysize_bits128),
        "_$s9CryptoKit16SymmetricKeySizeV7bits192ACvgZ" => crate::entry_addr!(obuntu_ck_keysize_bits192),
        "_$s9CryptoKit16SymmetricKeySizeV7bits256ACvgZ" => crate::entry_addr!(obuntu_ck_keysize_bits256),
        "_$s9CryptoKit16SymmetricKeySizeV8bitCountACSi_tcfC" => crate::entry_addr!(obuntu_ck_keysize_init_bits),
        "_$s9CryptoKit16SymmetricKeySizeV8bitCountSivg" => crate::entry_addr!(obuntu_ck_keysize_bitcount),

        // SymmetricKey
        "_$s9CryptoKit12SymmetricKeyVMa" => ma_ck::<2> as *const () as u64,
        "_$s9CryptoKit12SymmetricKeyVMn" => t_sym_key().0,
        "_$s9CryptoKit12SymmetricKeyVN" => t_sym_key().1,
        "_$s9CryptoKit12SymmetricKeyV4sizeAcA0cD4SizeV_tcfC" => crate::entry_addr!(obuntu_ck_symkey_init_size),
        "_$s9CryptoKit12SymmetricKeyV4dataACx_tc10Foundation15ContiguousBytesRzlufC" => crate::entry_addr!(obuntu_ck_symkey_init_data),
        "_$s9CryptoKit12SymmetricKeyV15withUnsafeBytesyxxSWKXEKlF" => crate::entry_addr!(obuntu_ck_symkey_with_unsafe_bytes),
        "_$s9CryptoKit12SymmetricKeyV8bitCountSivg" => crate::entry_addr!(obuntu_ck_symkey_bitcount),
        "_$s9CryptoKit12SymmetricKeyV2eeoiySbAC_ACtFZ" => crate::entry_addr!(obuntu_ck_symkey_eq),
        "_$s9CryptoKit12SymmetricKeyV10Foundation15ContiguousBytesAAMc" => conf_symkey_cb(),
        "_$s9CryptoKit12SymmetricKeyVSQAAMc" => conf_symkey_eq(),

        // HashFunction & Digest extensions
        "_$s9CryptoKit12HashFunctionPAAE6update4datayqd___t10Foundation12DataProtocolRd__lF" => {
            crate::entry_addr!(obuntu_ck_hashfn_update_data)
        }
        "_$s9CryptoKit12HashFunctionPAAE4hash4data6DigestQzqd___t10Foundation12DataProtocolRd__lFZ" => {
            crate::entry_addr!(obuntu_ck_hashfn_hash_data)
        }
        "_$s9CryptoKit6DigestPAAE12makeIterators08IndexingE0VySays5UInt8VGGyF" => {
            crate::entry_addr!(obuntu_ck_digest_make_iterator)
        }

        // SHA256 & SHA256Digest
        "_$s9CryptoKit6SHA256VMa" => ma_ck::<3> as *const () as u64,
        "_$s9CryptoKit6SHA256VMn" => t_sha256().0,
        "_$s9CryptoKit6SHA256VN" => t_sha256().1,
        "_$s9CryptoKit6SHA256VAA12HashFunctionAAMc" => conf_sha256_hf(),
        "_$s9CryptoKit6SHA256VACycfC" => crate::entry_addr!(obuntu_ck_sha256_init),
        "_$s9CryptoKit6SHA256V6update13bufferPointerySW_tF" => crate::entry_addr!(obuntu_ck_sha256_upd),
        "_$s9CryptoKit6SHA256V8finalizeAA0C6DigestVyF" => crate::entry_addr!(obuntu_ck_sha256_fin),
        "_$s9CryptoKit6SHA256V4hash4dataAA0C6DigestVx_t10Foundation12DataProtocolRzlFZ" => crate::entry_addr!(obuntu_ck_sha256_hash),
        "_$s9CryptoKit6SHA256V14blockByteCountSivgZ" => crate::entry_addr!(obuntu_ck_sha256_blk),
        "_$s9CryptoKit6SHA256V9byteCountSivgZ" => crate::entry_addr!(obuntu_ck_sha256_bc),
        "_$s9CryptoKit12SHA256DigestVMa" => ma_ck::<8> as *const () as u64,
        "_$s9CryptoKit12SHA256DigestVMn" => t_sha256_digest().0,
        "_$s9CryptoKit12SHA256DigestVN" => t_sha256_digest().1,
        "_$s9CryptoKit12SHA256DigestVAA0D0AAMc" => conf_sha256d_digest(),
        "_$s9CryptoKit12SHA256DigestVSTAAMc" => conf_sha256d_seq(),
        "_$s9CryptoKit12SHA256DigestV10Foundation15ContiguousBytesAAMc" => conf_sha256d_cb(),
        "_$s9CryptoKit12SHA256DigestVSQAAMc" => conf_sha256d_eq(),
        "_$s9CryptoKit12SHA256DigestV15withUnsafeBytesyxxSWKXEKlF" => crate::entry_addr!(obuntu_ck_sha256d_wub),
        "_$s9CryptoKit12SHA256DigestV9byteCountSivgZ" => crate::entry_addr!(obuntu_ck_sha256_bc),
        "_$s9CryptoKit12SHA256DigestV11descriptionSSvg" => crate::entry_addr!(obuntu_ck_sha256d_desc),

        // SHA384 & SHA384Digest
        "_$s9CryptoKit6SHA384VMa" => ma_ck::<4> as *const () as u64,
        "_$s9CryptoKit6SHA384VMn" => t_sha384().0,
        "_$s9CryptoKit6SHA384VN" => t_sha384().1,
        "_$s9CryptoKit6SHA384VAA12HashFunctionAAMc" => conf_sha384_hf(),
        "_$s9CryptoKit6SHA384VACycfC" => crate::entry_addr!(obuntu_ck_sha384_init),
        "_$s9CryptoKit6SHA384V6update13bufferPointerySW_tF" => crate::entry_addr!(obuntu_ck_sha384_upd),
        "_$s9CryptoKit6SHA384V8finalizeAA0C6DigestVyF" => crate::entry_addr!(obuntu_ck_sha384_fin),
        "_$s9CryptoKit6SHA384V4hash4dataAA0C6DigestVx_t10Foundation12DataProtocolRzlFZ" => crate::entry_addr!(obuntu_ck_sha384_hash),
        "_$s9CryptoKit6SHA384V14blockByteCountSivgZ" => crate::entry_addr!(obuntu_ck_sha384_blk),
        "_$s9CryptoKit6SHA384V9byteCountSivgZ" => crate::entry_addr!(obuntu_ck_sha384_bc),
        "_$s9CryptoKit12SHA384DigestVMa" => ma_ck::<9> as *const () as u64,
        "_$s9CryptoKit12SHA384DigestVMn" => t_sha384_digest().0,
        "_$s9CryptoKit12SHA384DigestVN" => t_sha384_digest().1,
        "_$s9CryptoKit12SHA384DigestVAA0D0AAMc" => conf_sha384d_digest(),
        "_$s9CryptoKit12SHA384DigestVSTAAMc" => conf_sha384d_seq(),
        "_$s9CryptoKit12SHA384DigestV10Foundation15ContiguousBytesAAMc" => conf_sha384d_cb(),
        "_$s9CryptoKit12SHA384DigestVSQAAMc" => conf_sha384d_eq(),
        "_$s9CryptoKit12SHA384DigestV15withUnsafeBytesyxxSWKXEKlF" => crate::entry_addr!(obuntu_ck_sha384d_wub),
        "_$s9CryptoKit12SHA384DigestV9byteCountSivgZ" => crate::entry_addr!(obuntu_ck_sha384_bc),
        "_$s9CryptoKit12SHA384DigestV11descriptionSSvg" => crate::entry_addr!(obuntu_ck_sha384d_desc),

        // SHA512 & SHA512Digest
        "_$s9CryptoKit6SHA512VMa" => ma_ck::<5> as *const () as u64,
        "_$s9CryptoKit6SHA512VMn" => t_sha512().0,
        "_$s9CryptoKit6SHA512VN" => t_sha512().1,
        "_$s9CryptoKit6SHA512VAA12HashFunctionAAMc" => conf_sha512_hf(),
        "_$s9CryptoKit6SHA512VACycfC" => crate::entry_addr!(obuntu_ck_sha512_init),
        "_$s9CryptoKit6SHA512V6update13bufferPointerySW_tF" => crate::entry_addr!(obuntu_ck_sha512_upd),
        "_$s9CryptoKit6SHA512V8finalizeAA0C6DigestVyF" => crate::entry_addr!(obuntu_ck_sha512_fin),
        "_$s9CryptoKit6SHA512V4hash4dataAA0C6DigestVx_t10Foundation12DataProtocolRzlFZ" => crate::entry_addr!(obuntu_ck_sha512_hash),
        "_$s9CryptoKit6SHA512V14blockByteCountSivgZ" => crate::entry_addr!(obuntu_ck_sha512_blk),
        "_$s9CryptoKit6SHA512V9byteCountSivgZ" => crate::entry_addr!(obuntu_ck_sha512_bc),
        "_$s9CryptoKit12SHA512DigestVMa" => ma_ck::<10> as *const () as u64,
        "_$s9CryptoKit12SHA512DigestVMn" => t_sha512_digest().0,
        "_$s9CryptoKit12SHA512DigestVN" => t_sha512_digest().1,
        "_$s9CryptoKit12SHA512DigestVAA0D0AAMc" => conf_sha512d_digest(),
        "_$s9CryptoKit12SHA512DigestVSTAAMc" => conf_sha512d_seq(),
        "_$s9CryptoKit12SHA512DigestV10Foundation15ContiguousBytesAAMc" => conf_sha512d_cb(),
        "_$s9CryptoKit12SHA512DigestVSQAAMc" => conf_sha512d_eq(),
        "_$s9CryptoKit12SHA512DigestV15withUnsafeBytesyxxSWKXEKlF" => crate::entry_addr!(obuntu_ck_sha512d_wub),
        "_$s9CryptoKit12SHA512DigestV9byteCountSivgZ" => crate::entry_addr!(obuntu_ck_sha512_bc),
        "_$s9CryptoKit12SHA512DigestV11descriptionSSvg" => crate::entry_addr!(obuntu_ck_sha512d_desc),

        // Insecure.SHA1 & Insecure.MD5
        "_$s9CryptoKit8InsecureO4SHA1VMa" => ma_ck::<6> as *const () as u64,
        "_$s9CryptoKit8InsecureO4SHA1VMn" => t_sha1().0,
        "_$s9CryptoKit8InsecureO4SHA1VAA12HashFunctionAAMc" => conf_sha1_hf(),
        "_$s9CryptoKit8InsecureO4SHA1VAEycfC" => crate::entry_addr!(obuntu_ck_sha1_init),
        "_$s9CryptoKit8InsecureO4SHA1V6update13bufferPointerySW_tF" => crate::entry_addr!(obuntu_ck_sha1_upd),
        "_$s9CryptoKit8InsecureO4SHA1V8finalizeAC10SHA1DigestVyF" => crate::entry_addr!(obuntu_ck_sha1_fin),
        "_$s9CryptoKit8InsecureO4SHA1V4hash4dataAC10SHA1DigestVx_t10Foundation12DataProtocolRzlFZ" => crate::entry_addr!(obuntu_ck_sha1_hash),
        "_$s9CryptoKit8InsecureO10SHA1DigestVMa" => ma_ck::<11> as *const () as u64,
        "_$s9CryptoKit8InsecureO10SHA1DigestVMn" => t_sha1_digest().0,
        "_$s9CryptoKit8InsecureO10SHA1DigestVAA6DigestAAMc" => conf_sha1d_digest(),
        "_$s9CryptoKit8InsecureO10SHA1DigestVSTAAMc" => conf_sha1d_seq(),
        "_$s9CryptoKit8InsecureO10SHA1DigestV10Foundation15ContiguousBytesAAMc" => conf_sha1d_cb(),
        "_$s9CryptoKit8InsecureO10SHA1DigestV15withUnsafeBytesyxxSWKXEKlF" => crate::entry_addr!(obuntu_ck_sha1d_wub),
        "_$s9CryptoKit8InsecureO3MD5VMa" => ma_ck::<7> as *const () as u64,
        "_$s9CryptoKit8InsecureO3MD5VMn" => t_md5().0,
        "_$s9CryptoKit8InsecureO3MD5VAA12HashFunctionAAMc" => conf_md5_hf(),
        "_$s9CryptoKit8InsecureO3MD5VAEycfC" => crate::entry_addr!(obuntu_ck_md5_init),
        "_$s9CryptoKit8InsecureO3MD5V6update13bufferPointerySW_tF" => crate::entry_addr!(obuntu_ck_md5_upd),
        "_$s9CryptoKit8InsecureO3MD5V8finalizeAC9MD5DigestVyF" => crate::entry_addr!(obuntu_ck_md5_fin),
        "_$s9CryptoKit8InsecureO3MD5V4hash4dataAC9MD5DigestVx_t10Foundation12DataProtocolRzlFZ" => crate::entry_addr!(obuntu_ck_md5_hash),
        "_$s9CryptoKit8InsecureO9MD5DigestVMa" => ma_ck::<12> as *const () as u64,
        "_$s9CryptoKit8InsecureO9MD5DigestVMn" => t_md5_digest().0,
        "_$s9CryptoKit8InsecureO9MD5DigestVAA6DigestAAMc" => conf_md5d_digest(),
        "_$s9CryptoKit8InsecureO9MD5DigestVSTAAMc" => conf_md5d_seq(),
        "_$s9CryptoKit8InsecureO9MD5DigestV10Foundation15ContiguousBytesAAMc" => conf_md5d_cb(),
        "_$s9CryptoKit8InsecureO9MD5DigestV15withUnsafeBytesyxxSWKXEKlF" => crate::entry_addr!(obuntu_ck_md5d_wub),

        // HMAC & HashedAuthenticationCode<H>
        "_$s9CryptoKit4HMACVMn" => desc_hmac(),
        "_$s9CryptoKit4HMACVMa" => ma_ck_generic1::<0> as *const () as u64,
        "_$s9CryptoKit4HMACV3keyACyxGAA12SymmetricKeyV_tcfC" => crate::entry_addr!(obuntu_ck_hmac_init),
        "_$s9CryptoKit4HMACV6update4datayqd___t10Foundation12DataProtocolRd__lF" => crate::entry_addr!(obuntu_ck_hmac_update),
        "_$s9CryptoKit4HMACV8finalizeAA24HashedAuthenticationCodeVyxGyF" => crate::entry_addr!(obuntu_ck_hmac_finalize),
        "_$s9CryptoKit4HMACV18authenticationCode3for5usingAA020HashedAuthenticationE0VyxGqd___AA12SymmetricKeyVt10Foundation12DataProtocolRd__lFZ" => {
            crate::entry_addr!(obuntu_ck_hmac_auth_code)
        }
        "_$s9CryptoKit4HMACV25isValidAuthenticationCode_14authenticating5usingSbAA06HasheddE0VyxG_qd__AA12SymmetricKeyVt10Foundation12DataProtocolRd__lFZ" => {
            crate::entry_addr!(obuntu_ck_hmac_is_valid_code)
        }
        "_$s9CryptoKit4HMACV25isValidAuthenticationCode_14authenticating5usingSbqd___qd_0_AA12SymmetricKeyVt10Foundation12DataProtocolRd__AhIRd_0_r0_lFZ" => {
            crate::entry_addr!(obuntu_ck_hmac_is_valid_data)
        }
        "_$s9CryptoKit24HashedAuthenticationCodeVMn" => desc_hashed_auth_code(),
        "_$s9CryptoKit24HashedAuthenticationCodeVMa" => ma_ck_generic1::<1> as *const () as u64,
        "_$s9CryptoKit24HashedAuthenticationCodeVyxGSTAAMc" => cd_hmac_code_seq(),
        "_$s9CryptoKit24HashedAuthenticationCodeVyxG10Foundation15ContiguousBytesAAMc" => cd_hmac_code_cb(),
        "_$s9CryptoKit24HashedAuthenticationCodeVyxGAA07MessageC4CodeAAMc" => cd_hmac_code_mac(),
        "_$s9CryptoKit24HashedAuthenticationCodeV15withUnsafeBytesyqd__qd__SWKXEKlF" => crate::entry_addr!(obuntu_ck_hmac_code_wub),
        "_$s9CryptoKit24HashedAuthenticationCodeV9byteCountSivg" => crate::entry_addr!(obuntu_ck_hmac_code_bytecount),

        // AES.GCM
        "_$s9CryptoKit3AESO3GCMO5NonceVMa" => ma_ck::<13> as *const () as u64,
        "_$s9CryptoKit3AESO3GCMO5NonceVMn" => t_aes_gcm_nonce().0,
        "_$s9CryptoKit3AESO3GCMO5NonceVN" => t_aes_gcm_nonce().1,
        "_$s9CryptoKit3AESO3GCMO5NonceVSTAAMc" => conf_aes_nonce_seq(),
        "_$s9CryptoKit3AESO3GCMO5NonceV10Foundation15ContiguousBytesAAMc" => conf_aes_nonce_cb(),
        "_$s9CryptoKit3AESO3GCMO5NonceVAGycfC" => crate::entry_addr!(obuntu_ck_nonce_init_random),
        "_$s9CryptoKit3AESO3GCMO5NonceV4dataAGx_tKc10Foundation12DataProtocolRzlufC" => crate::entry_addr!(obuntu_ck_aes_nonce_init_data),
        "_$s9CryptoKit3AESO3GCMO5NonceV15withUnsafeBytesyxxSWKXEKlF" => crate::entry_addr!(obuntu_ck_nonce_wub),
        "_$s9CryptoKit3AESO3GCMO9SealedBoxVMa" => ma_ck::<14> as *const () as u64,
        "_$s9CryptoKit3AESO3GCMO9SealedBoxVMn" => t_aes_gcm_sealed_box().0,
        "_$s9CryptoKit3AESO3GCMO9SealedBoxVN" => t_aes_gcm_sealed_box().1,
        "_$s9CryptoKit3AESO3GCMO9SealedBoxV8combined10Foundation4DataVSgvg" => crate::entry_addr!(obuntu_ck_aes_sealed_box_combined),
        "_$s9CryptoKit3AESO3GCMO9SealedBoxV8combinedAG10Foundation4DataV_tcfC"
        | "_$s9CryptoKit3AESO3GCMO9SealedBoxV8combinedAG10Foundation4DataV_tKcfC" => {
            crate::entry_addr!(obuntu_ck_sealed_box_init_combined_data)
        }
        "_$s9CryptoKit3AESO3GCMO9SealedBoxV8combinedAGx_tKc10Foundation12DataProtocolRzlufC" => {
            crate::entry_addr!(obuntu_ck_sealed_box_init_combined_generic)
        }
        "_$s9CryptoKit3AESO3GCMO9SealedBoxV5nonce10ciphertext3tagAGAE5NonceV_xq_tKc10Foundation12DataProtocolRzAjKR_r0_lufC" => {
            crate::entry_addr!(obuntu_ck_sealed_box_init_parts)
        }
        "_$s9CryptoKit3AESO3GCMO9SealedBoxV5nonceAE5NonceVvg" => crate::entry_addr!(obuntu_ck_sealed_box_nonce),
        "_$s9CryptoKit3AESO3GCMO9SealedBoxV10ciphertext10Foundation4DataVvg" => crate::entry_addr!(obuntu_ck_sealed_box_ciphertext),
        "_$s9CryptoKit3AESO3GCMO9SealedBoxV3tag10Foundation4DataVvg" => crate::entry_addr!(obuntu_ck_sealed_box_tag),
        "_$s9CryptoKit3AESO3GCMO4seal_5using5nonceAE9SealedBoxVx_AA12SymmetricKeyVAE5NonceVSgtK10Foundation12DataProtocolRzlFZ" => {
            crate::entry_addr!(obuntu_ck_aes_gcm_seal)
        }
        "_$s9CryptoKit3AESO3GCMO4seal_5using5nonce14authenticatingAE9SealedBoxVx_AA12SymmetricKeyVAE5NonceVSgq_tK10Foundation12DataProtocolRzAjKR_r0_lFZ" => {
            crate::entry_addr!(obuntu_ck_aes_gcm_seal_aad)
        }
        "_$s9CryptoKit3AESO3GCMO4open_5using10Foundation4DataVAE9SealedBoxV_AA12SymmetricKeyVtKFZ" => {
            crate::entry_addr!(obuntu_ck_aes_gcm_open)
        }
        "_$s9CryptoKit3AESO3GCMO4open_5using14authenticating10Foundation4DataVAE9SealedBoxV_AA12SymmetricKeyVxtKAH0H8ProtocolRzlFZ" => {
            crate::entry_addr!(obuntu_ck_aes_gcm_open_aad)
        }

        // ChaChaPoly
        "_$s9CryptoKit10ChaChaPolyO5NonceVMa" => ma_ck::<15> as *const () as u64,
        "_$s9CryptoKit10ChaChaPolyO5NonceVMn" => t_chacha_nonce().0,
        "_$s9CryptoKit10ChaChaPolyO5NonceVSTAAMc" => conf_chacha_nonce_seq(),
        "_$s9CryptoKit10ChaChaPolyO5NonceV10Foundation15ContiguousBytesAAMc" => conf_chacha_nonce_cb(),
        "_$s9CryptoKit10ChaChaPolyO5NonceVAEycfC" => crate::entry_addr!(obuntu_ck_nonce_init_random),
        "_$s9CryptoKit10ChaChaPolyO5NonceV4dataAEx_tKc10Foundation12DataProtocolRzlufC" => crate::entry_addr!(obuntu_ck_chacha_nonce_init_data),
        "_$s9CryptoKit10ChaChaPolyO5NonceV15withUnsafeBytesyxxSWKXEKlF" => crate::entry_addr!(obuntu_ck_nonce_wub),
        "_$s9CryptoKit10ChaChaPolyO9SealedBoxVMa" => ma_ck::<16> as *const () as u64,
        "_$s9CryptoKit10ChaChaPolyO9SealedBoxVMn" => t_chacha_sealed_box().0,
        "_$s9CryptoKit10ChaChaPolyO9SealedBoxV8combined10Foundation4DataVvg" => crate::entry_addr!(obuntu_ck_chacha_sealed_box_combined),
        "_$s9CryptoKit10ChaChaPolyO9SealedBoxV8combinedAE10Foundation4DataV_tKcfC"
        | "_$s9CryptoKit10ChaChaPolyO9SealedBoxV8combinedAE10Foundation4DataV_tcfC" => {
            crate::entry_addr!(obuntu_ck_sealed_box_init_combined_data)
        }
        "_$s9CryptoKit10ChaChaPolyO9SealedBoxV8combinedAEx_tKc10Foundation12DataProtocolRzlufC" => {
            crate::entry_addr!(obuntu_ck_sealed_box_init_combined_generic)
        }
        "_$s9CryptoKit10ChaChaPolyO9SealedBoxV5nonceAC5NonceVvg" => crate::entry_addr!(obuntu_ck_sealed_box_nonce),
        "_$s9CryptoKit10ChaChaPolyO9SealedBoxV10ciphertext10Foundation4DataVvg" => crate::entry_addr!(obuntu_ck_sealed_box_ciphertext),
        "_$s9CryptoKit10ChaChaPolyO9SealedBoxV3tag10Foundation4DataVvg" => crate::entry_addr!(obuntu_ck_sealed_box_tag),
        "_$s9CryptoKit10ChaChaPolyO4seal_5using5nonceAC9SealedBoxVx_AA12SymmetricKeyVAC5NonceVSgtK10Foundation12DataProtocolRzlFZ" => {
            crate::entry_addr!(obuntu_ck_chacha_seal)
        }
        "_$s9CryptoKit10ChaChaPolyO4seal_5using5nonce14authenticatingAC9SealedBoxVx_AA12SymmetricKeyVAC5NonceVSgq_tK10Foundation12DataProtocolRzAhIR_r0_lFZ" => {
            crate::entry_addr!(obuntu_ck_chacha_seal_aad)
        }
        "_$s9CryptoKit10ChaChaPolyO4open_5using10Foundation4DataVAC9SealedBoxV_AA12SymmetricKeyVtKFZ" => {
            crate::entry_addr!(obuntu_ck_chacha_open)
        }
        "_$s9CryptoKit10ChaChaPolyO4open_5using14authenticating10Foundation4DataVAC9SealedBoxV_AA12SymmetricKeyVxtKAF0H8ProtocolRzlFZ" => {
            crate::entry_addr!(obuntu_ck_chacha_open_aad)
        }

        // P256.Signing
        "_$s9CryptoKit4P256O7SigningO10PrivateKeyVMa" => ma_ck::<17> as *const () as u64,
        "_$s9CryptoKit4P256O7SigningO10PrivateKeyVMn" => t_p256_sign_priv().0,
        "_$s9CryptoKit4P256O7SigningO10PrivateKeyV20compactRepresentableAGSb_tcfC" => {
            crate::entry_addr!(obuntu_ck_p256_priv_init_compact)
        }
        "_$s9CryptoKit4P256O7SigningO10PrivateKeyV17rawRepresentationAGx_tKc10Foundation15ContiguousBytesRzlufC" => {
            crate::entry_addr!(obuntu_ck_p256_priv_init_raw)
        }
        "_$s9CryptoKit4P256O7SigningO10PrivateKeyV18x963RepresentationAGx_tKc10Foundation15ContiguousBytesRzlufC" => {
            crate::entry_addr!(obuntu_ck_p256_priv_init_x963)
        }
        "_$s9CryptoKit4P256O7SigningO10PrivateKeyV06publicF0AE06PublicF0Vvg" => {
            crate::entry_addr!(obuntu_ck_p256_priv_public_key)
        }
        "_$s9CryptoKit4P256O7SigningO10PrivateKeyV17rawRepresentation10Foundation4DataVvg" => {
            crate::entry_addr!(obuntu_ck_p256_priv_raw_rep)
        }
        "_$s9CryptoKit4P256O7SigningO10PrivateKeyV18x963Representation10Foundation4DataVvg" => {
            crate::entry_addr!(obuntu_ck_p256_priv_x963_rep)
        }
        "_$s9CryptoKit4P256O7SigningO10PrivateKeyV9signature3forAE14ECDSASignatureVx_tK10Foundation12DataProtocolRzlF" => {
            crate::entry_addr!(obuntu_ck_p256_sign_data)
        }
        "_$s9CryptoKit4P256O7SigningO10PrivateKeyV9signature3forAE14ECDSASignatureVx_tKAA6DigestRzlF" => {
            crate::entry_addr!(obuntu_ck_p256_sign_digest)
        }
        "_$s9CryptoKit4P256O7SigningO9PublicKeyVMa" => ma_ck::<18> as *const () as u64,
        "_$s9CryptoKit4P256O7SigningO9PublicKeyVMn" => t_p256_sign_pub().0,
        "_$s9CryptoKit4P256O7SigningO9PublicKeyV18x963Representation10Foundation4DataVvg" => {
            crate::entry_addr!(obuntu_ck_p256_pub_x963_rep)
        }
        "_$s9CryptoKit4P256O7SigningO9PublicKeyV17rawRepresentation10Foundation4DataVvg" => {
            crate::entry_addr!(obuntu_ck_p256_pub_raw_rep)
        }
        "_$s9CryptoKit4P256O7SigningO9PublicKeyV24compressedRepresentation10Foundation4DataVSgvg" => {
            crate::entry_addr!(obuntu_ck_p256_pub_compressed_rep)
        }
        "_$s9CryptoKit4P256O7SigningO9PublicKeyV18x963RepresentationAGx_tKc10Foundation15ContiguousBytesRzlufC"
        | "_$s9CryptoKit4P256O7SigningO9PublicKeyV17rawRepresentationAGx_tKc10Foundation15ContiguousBytesRzlufC"
        | "_$s9CryptoKit4P256O7SigningO9PublicKeyV24compressedRepresentationAGx_tKc10Foundation15ContiguousBytesRzlufC" => {
            crate::entry_addr!(obuntu_ck_p256_pub_init_octets)
        }
        "_$s9CryptoKit4P256O7SigningO9PublicKeyV16isValidSignature_3forSbAE14ECDSASignatureV_xt10Foundation12DataProtocolRzlF" => {
            crate::entry_addr!(obuntu_ck_p256_pub_verify_data)
        }
        "_$s9CryptoKit4P256O7SigningO9PublicKeyV16isValidSignature_3forSbAE14ECDSASignatureV_xtAA6DigestRzlF" => {
            crate::entry_addr!(obuntu_ck_p256_pub_verify_digest)
        }
        "_$s9CryptoKit4P256O7SigningO14ECDSASignatureVMa" => ma_ck::<19> as *const () as u64,
        "_$s9CryptoKit4P256O7SigningO14ECDSASignatureVMn" => t_p256_sign_sig().0,
        "_$s9CryptoKit4P256O7SigningO14ECDSASignatureV17rawRepresentation10Foundation4DataVvg" => {
            crate::entry_addr!(obuntu_ck_p256_sig_raw_rep)
        }
        "_$s9CryptoKit4P256O7SigningO14ECDSASignatureV17derRepresentation10Foundation4DataVvg" => {
            crate::entry_addr!(obuntu_ck_p256_sig_der_rep)
        }
        "_$s9CryptoKit4P256O7SigningO14ECDSASignatureV17rawRepresentationAGx_tKc10Foundation12DataProtocolRzlufC" => {
            crate::entry_addr!(obuntu_ck_p256_sig_init_raw)
        }
        "_$s9CryptoKit4P256O7SigningO14ECDSASignatureV17derRepresentationAGx_tKc10Foundation12DataProtocolRzlufC" => {
            crate::entry_addr!(obuntu_ck_p256_sig_init_der)
        }

        // P256.KeyAgreement
        "_$s9CryptoKit4P256O12KeyAgreementO10PrivateKeyVMa" => ma_ck::<20> as *const () as u64,
        "_$s9CryptoKit4P256O12KeyAgreementO10PrivateKeyVMn" => t_p256_ka_priv().0,
        "_$s9CryptoKit4P256O12KeyAgreementO10PrivateKeyV20compactRepresentableAGSb_tcfC" => {
            crate::entry_addr!(obuntu_ck_p256_priv_init_compact)
        }
        "_$s9CryptoKit4P256O12KeyAgreementO10PrivateKeyV17rawRepresentationAGx_tKc10Foundation15ContiguousBytesRzlufC" => {
            crate::entry_addr!(obuntu_ck_p256_priv_init_raw)
        }
        "_$s9CryptoKit4P256O12KeyAgreementO10PrivateKeyV18x963RepresentationAGx_tKc10Foundation15ContiguousBytesRzlufC" => {
            crate::entry_addr!(obuntu_ck_p256_priv_init_x963)
        }
        "_$s9CryptoKit4P256O12KeyAgreementO10PrivateKeyV06publicD0AE06PublicD0Vvg" => {
            crate::entry_addr!(obuntu_ck_p256_priv_public_key)
        }
        "_$s9CryptoKit4P256O12KeyAgreementO10PrivateKeyV17rawRepresentation10Foundation4DataVvg" => {
            crate::entry_addr!(obuntu_ck_p256_priv_raw_rep)
        }
        "_$s9CryptoKit4P256O12KeyAgreementO10PrivateKeyV18x963Representation10Foundation4DataVvg" => {
            crate::entry_addr!(obuntu_ck_p256_priv_x963_rep)
        }
        "_$s9CryptoKit4P256O12KeyAgreementO10PrivateKeyV016sharedSecretFromdE04withAA06SharedH0VAE06PublicD0V_tKF" => {
            crate::entry_addr!(obuntu_ck_p256_ka_shared_secret)
        }
        "_$s9CryptoKit4P256O12KeyAgreementO9PublicKeyVMa" => ma_ck::<21> as *const () as u64,
        "_$s9CryptoKit4P256O12KeyAgreementO9PublicKeyVMn" => t_p256_ka_pub().0,
        "_$s9CryptoKit4P256O12KeyAgreementO9PublicKeyV18x963Representation10Foundation4DataVvg" => {
            crate::entry_addr!(obuntu_ck_p256_pub_x963_rep)
        }
        "_$s9CryptoKit4P256O12KeyAgreementO9PublicKeyV17rawRepresentation10Foundation4DataVvg" => {
            crate::entry_addr!(obuntu_ck_p256_pub_raw_rep)
        }
        "_$s9CryptoKit4P256O12KeyAgreementO9PublicKeyV18x963RepresentationAGx_tKc10Foundation15ContiguousBytesRzlufC"
        | "_$s9CryptoKit4P256O12KeyAgreementO9PublicKeyV17rawRepresentationAGx_tKc10Foundation15ContiguousBytesRzlufC"
        | "_$s9CryptoKit4P256O12KeyAgreementO9PublicKeyV24compressedRepresentationAGx_tKc10Foundation15ContiguousBytesRzlufC" => {
            crate::entry_addr!(obuntu_ck_p256_pub_init_octets)
        }

        // Curve25519 (Ed25519 Signing & X25519 KeyAgreement)
        "_$s9CryptoKit10Curve25519O7SigningO10PrivateKeyVMa" => ma_ck::<22> as *const () as u64,
        "_$s9CryptoKit10Curve25519O7SigningO10PrivateKeyVMn" => t_c25519_sign_priv().0,
        "_$s9CryptoKit10Curve25519O7SigningO10PrivateKeyVAGycfC" => crate::entry_addr!(obuntu_ck_ed25519_priv_init),
        "_$s9CryptoKit10Curve25519O7SigningO10PrivateKeyV17rawRepresentationAGx_tKc10Foundation15ContiguousBytesRzlufC" => {
            crate::entry_addr!(obuntu_ck_ed25519_priv_init_raw)
        }
        "_$s9CryptoKit10Curve25519O7SigningO10PrivateKeyV17rawRepresentation10Foundation4DataVvg" => {
            crate::entry_addr!(obuntu_ck_c25519_priv_raw_rep)
        }
        "_$s9CryptoKit10Curve25519O7SigningO10PrivateKeyV06publicF0AE06PublicF0Vvg" => {
            crate::entry_addr!(obuntu_ck_c25519_priv_pub)
        }
        "_$s9CryptoKit10Curve25519O7SigningO10PrivateKeyV9signature3for10Foundation4DataVx_tKAH0I8ProtocolRzlF" => {
            crate::entry_addr!(obuntu_ck_ed25519_sign)
        }
        "_$s9CryptoKit10Curve25519O7SigningO9PublicKeyVMa" => ma_ck::<23> as *const () as u64,
        "_$s9CryptoKit10Curve25519O7SigningO9PublicKeyVMn" => t_c25519_sign_pub().0,
        "_$s9CryptoKit10Curve25519O7SigningO9PublicKeyV17rawRepresentationAGx_tKc10Foundation15ContiguousBytesRzlufC" => {
            crate::entry_addr!(obuntu_ck_c25519_pub_init_raw)
        }
        "_$s9CryptoKit10Curve25519O7SigningO9PublicKeyV17rawRepresentation10Foundation4DataVvg" => {
            crate::entry_addr!(obuntu_ck_c25519_pub_raw_rep)
        }
        "_$s9CryptoKit10Curve25519O7SigningO9PublicKeyV16isValidSignature_3forSbx_q_t10Foundation12DataProtocolRzAiJR_r0_lF" => {
            crate::entry_addr!(obuntu_ck_ed25519_verify)
        }
        "_$s9CryptoKit10Curve25519O12KeyAgreementO10PrivateKeyVMa" => ma_ck::<24> as *const () as u64,
        "_$s9CryptoKit10Curve25519O12KeyAgreementO10PrivateKeyVMn" => t_c25519_ka_priv().0,
        "_$s9CryptoKit10Curve25519O12KeyAgreementO10PrivateKeyVAGycfC" => crate::entry_addr!(obuntu_ck_x25519_priv_init),
        "_$s9CryptoKit10Curve25519O12KeyAgreementO10PrivateKeyV17rawRepresentationAGx_tKc10Foundation15ContiguousBytesRzlufC" => {
            crate::entry_addr!(obuntu_ck_x25519_priv_init_raw)
        }
        "_$s9CryptoKit10Curve25519O12KeyAgreementO10PrivateKeyV17rawRepresentation10Foundation4DataVvg" => {
            crate::entry_addr!(obuntu_ck_c25519_priv_raw_rep)
        }
        "_$s9CryptoKit10Curve25519O12KeyAgreementO10PrivateKeyV06publicD0AE06PublicD0Vvg" => {
            crate::entry_addr!(obuntu_ck_c25519_priv_pub)
        }
        "_$s9CryptoKit10Curve25519O12KeyAgreementO10PrivateKeyV016sharedSecretFromdE04withAA06SharedH0VAE06PublicD0V_tKF" => {
            crate::entry_addr!(obuntu_ck_x25519_shared_secret)
        }
        "_$s9CryptoKit10Curve25519O12KeyAgreementO9PublicKeyVMa" => ma_ck::<25> as *const () as u64,
        "_$s9CryptoKit10Curve25519O12KeyAgreementO9PublicKeyVMn" => t_c25519_ka_pub().0,
        "_$s9CryptoKit10Curve25519O12KeyAgreementO9PublicKeyV17rawRepresentationAGx_tKc10Foundation15ContiguousBytesRzlufC" => {
            crate::entry_addr!(obuntu_ck_c25519_pub_init_raw)
        }
        "_$s9CryptoKit10Curve25519O12KeyAgreementO9PublicKeyV17rawRepresentation10Foundation4DataVvg" => {
            crate::entry_addr!(obuntu_ck_c25519_pub_raw_rep)
        }

        // SharedSecret & HKDF
        "_$s9CryptoKit12SharedSecretVMa" => ma_ck::<26> as *const () as u64,
        "_$s9CryptoKit12SharedSecretVMn" => t_shared_secret().0,
        "_$s9CryptoKit12SharedSecretV10Foundation15ContiguousBytesAAMc" => conf_shared_secret_cb(),
        "_$s9CryptoKit12SharedSecretV15withUnsafeBytesyxxSWKXEKlF" => crate::entry_addr!(obuntu_ck_symkey_with_unsafe_bytes),
        "_$s9CryptoKit12SharedSecretV23hkdfDerivedSymmetricKey5using4salt10sharedInfo15outputByteCountAA0fG0Vxm_q_q0_SitAA12HashFunctionRz10Foundation12DataProtocolR_AmNR0_r1_lF" => {
            crate::entry_addr!(obuntu_ck_shared_secret_hkdf)
        }
        "_$s9CryptoKit12SharedSecretV23x963DerivedSymmetricKey5using10sharedInfo15outputByteCountAA0fG0Vxm_q_SitAA12HashFunctionRz10Foundation12DataProtocolR_r0_lF" => {
            crate::entry_addr!(obuntu_ck_shared_secret_x963)
        }
        "_$s9CryptoKit4HKDFVMn" => desc_hkdf(),
        "_$s9CryptoKit4HKDFVMa" => ma_ck_generic1::<2> as *const () as u64,
        "_$s9CryptoKit4HKDFV9deriveKey05inputD8Material4salt4info15outputByteCountAA09SymmetricD0VAH_qd__qd_0_Sit10Foundation12DataProtocolRd__AkLRd_0_r0_lFZ" => {
            crate::entry_addr!(obuntu_ck_hkdf_derive_key)
        }

        _ => return None,
    };
    Some(hit)
}

// ---------------------------------------------------------------- Unit Tests

#[cfg(test)]
mod tests {
    use super::*;

    fn invoke_ck(sym: &str, self_: u64, indirect: u64, args: &[u64]) -> abi::SwiftCall {
        let f = resolve(sym).unwrap_or_else(|| panic!("missing CryptoKit symbol {sym}"));
        let mut c = abi::SwiftCall { func: f, self_, indirect, ..Default::default() };
        for (i, &a) in args.iter().take(6).enumerate() {
            c.gpr[i] = a;
        }
        let stack: Vec<u64>;
        if args.len() > 6 {
            stack = args[6..].to_vec();
            c.nstack = stack.len() as u64;
            c.stack = stack.as_ptr() as u64;
            abi::invoke(&mut c);
        } else {
            abi::invoke(&mut c);
        }
        c
    }

    #[test]
    fn sha256_known_vectors_oneshot_and_streaming() {
        ensure();
        let data_md = overlays::md_data();
        // NIST FIPS 180-4 SHA-256("abc") = ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad
        let expected_abc: [u8; 32] = [
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea,
            0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22, 0x23,
            0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c,
            0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00, 0x15, 0xad,
        ];
        // One-shot SHA256.hash(data:)
        let (w0, w1) = overlays::data_from_bytes(b"abc");
        let data_val = [w0, w1];
        let mut digest = [0u8; 32];
        invoke_ck(
            "_$s9CryptoKit6SHA256V4hash4dataAA0C6DigestVx_t10Foundation12DataProtocolRzlFZ",
            0,
            digest.as_mut_ptr() as u64,
            &[data_val.as_ptr() as u64, data_md, 0],
        );
        assert_eq!(digest, expected_abc);

        // Streaming SHA256 via init / update(bufferPointer:) / finalize()
        let mut hasher: u64 = 0;
        invoke_ck("_$s9CryptoKit6SHA256VACycfC", 0, &mut hasher as *mut u64 as u64, &[]);
        assert_ne!(hasher, 0);
        let p1 = b"a";
        let p2 = b"bc";
        invoke_ck(
            "_$s9CryptoKit6SHA256V6update13bufferPointerySW_tF",
            &mut hasher as *mut u64 as u64,
            0,
            &[p1.as_ptr() as u64, p1.as_ptr() as u64 + p1.len() as u64],
        );
        // Copy hasher via VWT to verify value semantics!
        let mut hasher_copy: u64 = 0;
        metadata::vwt_init_with_copy(t_sha256().1, &mut hasher_copy as *mut u64 as u64, &hasher as *const u64 as u64);
        invoke_ck(
            "_$s9CryptoKit6SHA256V6update13bufferPointerySW_tF",
            &mut hasher as *mut u64 as u64,
            0,
            &[p2.as_ptr() as u64, p2.as_ptr() as u64 + p2.len() as u64],
        );
        let mut digest_stream = [0u8; 32];
        invoke_ck("_$s9CryptoKit6SHA256V8finalizeAA0C6DigestVyF", &hasher as *const u64 as u64, digest_stream.as_mut_ptr() as u64, &[]);
        assert_eq!(digest_stream, expected_abc);

        // The copied hasher should only have "a", NOT "abc"
        let mut digest_a = [0u8; 32];
        invoke_ck("_$s9CryptoKit6SHA256V8finalizeAA0C6DigestVyF", &hasher_copy as *const u64 as u64, digest_a.as_mut_ptr() as u64, &[]);
        assert_ne!(digest_a, expected_abc);
        assert_eq!(digest_a.as_slice(), evp_hash_oneshot(HashAlg::Sha256, b"a").as_slice());

        // Digest.makeIterator() yields exact bytes via IndexingIterator<[UInt8]>
        let r = invoke_ck(
            "_$s9CryptoKit6DigestPAAE12makeIterators08IndexingE0VySays5UInt8VGGyF",
            digest_stream.as_ptr() as u64,
            0,
            &[t_sha256_digest().1, 0],
        );
        assert_eq!(swift_array_u8_to_vec(r.ret[0]), expected_abc.to_vec());
        assert_eq!(r.ret[1], 0);

        metadata::vwt_destroy(t_sha256().1, &mut hasher as *mut u64 as u64);
        metadata::vwt_destroy(t_sha256().1, &mut hasher_copy as *mut u64 as u64);
    }

    #[test]
    fn aes_gcm_seal_open_roundtrip_and_tamper_detection() {
        ensure();
        let data_md = overlays::md_data();

        // SymmetricKeySize.bits256 -> 256
        let mut ks: u64 = 0;
        invoke_ck("_$s9CryptoKit16SymmetricKeySizeV7bits256ACvgZ", 0, &mut ks as *mut u64 as u64, &[]);
        assert_eq!(ks, 256);

        // SymmetricKey(size: .bits256)
        let mut key: u64 = 0;
        invoke_ck("_$s9CryptoKit12SymmetricKeyV4sizeAcA0cD4SizeV_tcfC", 0, &mut key as *mut u64 as u64, &[&ks as *const u64 as u64]);
        let bc = invoke_ck("_$s9CryptoKit12SymmetricKeyV8bitCountSivg", &key as *const u64 as u64, 0, &[]);
        assert_eq!(bc.ret[0], 256);

        // Optional<AES.GCM.Nonce>.none
        let mut opt_nonce = [0u8; 16];
        metadata::vwt_store_tag_sp(t_aes_gcm_nonce().1, opt_nonce.as_mut_ptr() as u64, 1, 1);

        // AES.GCM.seal(plaintext, using: key, nonce: nil)
        let plaintext = b"Hello Obuntu CryptoKit AES-256-GCM!";
        let (pw0, pw1) = overlays::data_from_bytes(plaintext);
        let pt_data = [pw0, pw1];
        let mut sealed_box: u64 = 0;
        let seal_res = invoke_ck(
            "_$s9CryptoKit3AESO3GCMO4seal_5using5nonceAE9SealedBoxVx_AA12SymmetricKeyVAE5NonceVSgtK10Foundation12DataProtocolRzlFZ",
            0,
            &mut sealed_box as *mut u64 as u64,
            &[pt_data.as_ptr() as u64, &key as *const u64 as u64, opt_nonce.as_ptr() as u64, data_md, 0],
        );
        assert_eq!(seal_res.error, 0);
        assert_ne!(sealed_box, 0);

        // SealedBox.combined -> Data?
        let comb_res = invoke_ck(
            "_$s9CryptoKit3AESO3GCMO9SealedBoxV8combined10Foundation4DataVSgvg",
            &sealed_box as *const u64 as u64,
            0,
            &[],
        );
        assert_ne!((comb_res.ret[0], comb_res.ret[1]), overlays::DATA_NIL);
        let combined_bytes = overlays::data_words_to_vec(comb_res.ret[0], comb_res.ret[1]);
        assert_eq!(combined_bytes.len(), 12 + plaintext.len() + 16);

        // Reconstruct SealedBox(combined:)
        let mut rebuilt_box: u64 = 0;
        let init_res = invoke_ck(
            "_$s9CryptoKit3AESO3GCMO9SealedBoxV8combinedAG10Foundation4DataV_tcfC",
            0,
            &mut rebuilt_box as *mut u64 as u64,
            &[comb_res.ret[0], comb_res.ret[1]],
        );
        assert_eq!(init_res.error, 0);

        // AES.GCM.open(rebuiltBox, using: key)
        let open_res = invoke_ck(
            "_$s9CryptoKit3AESO3GCMO4open_5using10Foundation4DataVAE9SealedBoxV_AA12SymmetricKeyVtKFZ",
            0,
            0,
            &[&rebuilt_box as *const u64 as u64, &key as *const u64 as u64],
        );
        assert_eq!(open_res.error, 0);
        let decrypted = overlays::data_words_to_vec(open_res.ret[0], open_res.ret[1]);
        assert_eq!(decrypted.as_slice(), plaintext);

        // Tamper 1 byte -> AES.GCM.open MUST fail with CryptoKitError.authenticationFailure!
        let mut tampered = combined_bytes.clone();
        tampered[15] ^= 0xff;
        let (tw0, tw1) = overlays::data_from_bytes(&tampered);
        let mut bad_box: u64 = 0;
        invoke_ck(
            "_$s9CryptoKit3AESO3GCMO9SealedBoxV8combinedAG10Foundation4DataV_tcfC",
            0,
            &mut bad_box as *mut u64 as u64,
            &[tw0, tw1],
        );
        let bad_open = invoke_ck(
            "_$s9CryptoKit3AESO3GCMO4open_5using10Foundation4DataVAE9SealedBoxV_AA12SymmetricKeyVtKFZ",
            0,
            0,
            &[&bad_box as *const u64 as u64, &key as *const u64 as u64],
        );
        assert_ne!(bad_open.error, 0);
        let err_val_ptr = errors::box_value_ptr(bad_open.error);
        assert_eq!(metadata::vwt_get_enum_tag(t_cryptokit_error().1, err_val_ptr), ERR_AUTH_FAILURE);
        errors::swift_errorRelease(bad_open.error);

        metadata::vwt_destroy(t_aes_gcm_sealed_box().1, &mut sealed_box as *mut u64 as u64);
        metadata::vwt_destroy(t_aes_gcm_sealed_box().1, &mut rebuilt_box as *mut u64 as u64);
        metadata::vwt_destroy(t_aes_gcm_sealed_box().1, &mut bad_box as *mut u64 as u64);
        metadata::vwt_destroy(t_sym_key().1, &mut key as *mut u64 as u64);
    }

    #[test]
    fn hmac_sha256_rfc4231_and_p256_ecdsa_roundtrip() {
        ensure();
        let data_md = overlays::md_data();

        // RFC 4231 Test Case 2: key = "Jefe", data = "what do ya want for nothing?"
        let (kw0, kw1) = overlays::data_from_bytes(b"Jefe");
        let kdata = [kw0, kw1];
        let mut key: u64 = 0;
        invoke_ck(
            "_$s9CryptoKit12SymmetricKeyV4dataACx_tc10Foundation15ContiguousBytesRzlufC",
            0,
            &mut key as *mut u64 as u64,
            &[kdata.as_ptr() as u64, data_md, cb_data().1],
        );
        let (mw0, mw1) = overlays::data_from_bytes(b"what do ya want for nothing?");
        let mdata = [mw0, mw1];
        let mut mac_buf = [0u8; 72];
        invoke_ck(
            "_$s9CryptoKit4HMACV18authenticationCode3for5usingAA020HashedAuthenticationE0VyxGqd___AA12SymmetricKeyVt10Foundation12DataProtocolRd__lFZ",
            0,
            mac_buf.as_mut_ptr() as u64,
            &[mdata.as_ptr() as u64, &key as *const u64 as u64, t_sha256().1, data_md, 0, 0],
        );
        let expected_mac: [u8; 32] = [
            0x5b, 0xdc, 0xc1, 0x46, 0xbf, 0x60, 0x75, 0x4e,
            0x6a, 0x04, 0x24, 0x26, 0x08, 0x95, 0x75, 0xc7,
            0x5a, 0x00, 0x3f, 0x08, 0x9d, 0x27, 0x39, 0x83,
            0x9d, 0xec, 0x58, 0xb9, 0x64, 0xec, 0x38, 0x43,
        ];
        assert_eq!(&mac_buf[..32], &expected_mac);
        assert_eq!(rd64(mac_buf.as_ptr() as u64 + 64), 32);

        // P256.Signing.PrivateKey -> publicKey.x963Representation -> signature -> verify
        let mut priv_k: u64 = 0;
        invoke_ck(
            "_$s9CryptoKit4P256O7SigningO10PrivateKeyV20compactRepresentableAGSb_tcfC",
            0,
            &mut priv_k as *mut u64 as u64,
            &[1],
        );
        assert_ne!(priv_k, 0);
        let mut pub_k: u64 = 0;
        invoke_ck(
            "_$s9CryptoKit4P256O7SigningO10PrivateKeyV06publicF0AE06PublicF0Vvg",
            &priv_k as *const u64 as u64,
            &mut pub_k as *mut u64 as u64,
            &[],
        );
        let x963 = invoke_ck(
            "_$s9CryptoKit4P256O7SigningO9PublicKeyV18x963Representation10Foundation4DataVvg",
            &pub_k as *const u64 as u64,
            0,
            &[],
        );
        let x963_bytes = overlays::data_words_to_vec(x963.ret[0], x963.ret[1]);
        assert_eq!(x963_bytes.len(), 65);
        assert_eq!(x963_bytes[0], 0x04);

        let mut sig: u64 = 0;
        let sres = invoke_ck(
            "_$s9CryptoKit4P256O7SigningO10PrivateKeyV9signature3forAE14ECDSASignatureVx_tK10Foundation12DataProtocolRzlF",
            &priv_k as *const u64 as u64,
            &mut sig as *mut u64 as u64,
            &[mdata.as_ptr() as u64, data_md, 0],
        );
        assert_eq!(sres.error, 0);
        let sig_raw = invoke_ck(
            "_$s9CryptoKit4P256O7SigningO14ECDSASignatureV17rawRepresentation10Foundation4DataVvg",
            &sig as *const u64 as u64,
            0,
            &[],
        );
        assert_eq!(overlays::data_words_to_vec(sig_raw.ret[0], sig_raw.ret[1]).len(), 64);

        let ver = invoke_ck(
            "_$s9CryptoKit4P256O7SigningO9PublicKeyV16isValidSignature_3forSbAE14ECDSASignatureV_xt10Foundation12DataProtocolRzlF",
            &pub_k as *const u64 as u64,
            0,
            &[&sig as *const u64 as u64, mdata.as_ptr() as u64, data_md, 0],
        );
        assert_eq!(ver.ret[0], 1);

        metadata::vwt_destroy(t_p256_sign_sig().1, &mut sig as *mut u64 as u64);
        metadata::vwt_destroy(t_p256_sign_pub().1, &mut pub_k as *mut u64 as u64);
        metadata::vwt_destroy(t_p256_sign_priv().1, &mut priv_k as *mut u64 as u64);
        metadata::vwt_destroy(t_sym_key().1, &mut key as *mut u64 as u64);
    }

    #[test]
    fn chachapoly_curve25519_and_all_chatgpt_symbols_resolve() {
        ensure();
        let data_md = overlays::md_data();

        // ChaChaPoly seal/open round-trip
        let mut ks: u64 = 0;
        invoke_ck("_$s9CryptoKit16SymmetricKeySizeV7bits256ACvgZ", 0, &mut ks as *mut u64 as u64, &[]);
        let mut key: u64 = 0;
        invoke_ck("_$s9CryptoKit12SymmetricKeyV4sizeAcA0cD4SizeV_tcfC", 0, &mut key as *mut u64 as u64, &[&ks as *const u64 as u64]);
        let mut opt_nonce = [0u8; 16];
        metadata::vwt_store_tag_sp(t_chacha_nonce().1, opt_nonce.as_mut_ptr() as u64, 1, 1);
        let msg = b"ChaCha20-Poly1305 real libcrypto test";
        let (pw0, pw1) = overlays::data_from_bytes(msg);
        let pt = [pw0, pw1];
        let mut sbox: u64 = 0;
        let sres = invoke_ck(
            "_$s9CryptoKit10ChaChaPolyO4seal_5using5nonceAC9SealedBoxVx_AA12SymmetricKeyVAC5NonceVSgtK10Foundation12DataProtocolRzlFZ",
            0,
            &mut sbox as *mut u64 as u64,
            &[pt.as_ptr() as u64, &key as *const u64 as u64, opt_nonce.as_ptr() as u64, data_md, 0],
        );
        assert_eq!(sres.error, 0);
        let ores = invoke_ck(
            "_$s9CryptoKit10ChaChaPolyO4open_5using10Foundation4DataVAC9SealedBoxV_AA12SymmetricKeyVtKFZ",
            0,
            0,
            &[&sbox as *const u64 as u64, &key as *const u64 as u64],
        );
        assert_eq!(ores.error, 0);
        assert_eq!(overlays::data_words_to_vec(ores.ret[0], ores.ret[1]).as_slice(), msg);
        metadata::vwt_destroy(t_chacha_sealed_box().1, &mut sbox as *mut u64 as u64);
        metadata::vwt_destroy(t_sym_key().1, &mut key as *mut u64 as u64);

        // Curve25519 X25519 key agreement: Alice & Bob derive identical shared secret
        let (a_priv, a_pub) = raw_pkey_keygen(EVP_PKEY_X25519).unwrap();
        let (b_priv, b_pub) = raw_pkey_keygen(EVP_PKEY_X25519).unwrap();
        assert_eq!(x25519_derive(&a_priv, &b_pub).unwrap(), x25519_derive(&b_priv, &a_pub).unwrap());

        // Curve25519 Ed25519 sign & verify
        let (ed_priv, ed_pub) = raw_pkey_keygen(EVP_PKEY_ED25519).unwrap();
        let sig = ed25519_sign(&ed_priv, msg).unwrap();
        assert!(ed25519_verify(&ed_pub, &sig, msg));
        assert!(!ed25519_verify(&ed_pub, &sig, b"tampered"));

        // Verify all 43 CryptoKit symbols imported by ChatGPT.app resolve through swift::resolve
        let chatgpt_syms = [
            "_$s9CryptoKit0aB5ErrorO22incorrectParameterSizeyA2CmFWC",
            "_$s9CryptoKit0aB5ErrorOMa",
            "_$s9CryptoKit0aB5ErrorOs0C0AAMc",
            "_$s9CryptoKit12HashFunctionP6update13bufferPointerySW_tFTj",
            "_$s9CryptoKit12HashFunctionP8finalize6DigestQzyFTj",
            "_$s9CryptoKit12HashFunctionPxycfCTj",
            "_$s9CryptoKit12SHA256DigestV10Foundation15ContiguousBytesAAMc",
            "_$s9CryptoKit12SHA256DigestVAA0D0AAMc",
            "_$s9CryptoKit12SHA256DigestVMa",
            "_$s9CryptoKit12SHA256DigestVSTAAMc",
            "_$s9CryptoKit12SymmetricKeyV15withUnsafeBytesyxxSWKXEKlF",
            "_$s9CryptoKit12SymmetricKeyV4dataACx_tc10Foundation15ContiguousBytesRzlufC",
            "_$s9CryptoKit12SymmetricKeyV4sizeAcA0cD4SizeV_tcfC",
            "_$s9CryptoKit12SymmetricKeyVMa",
            "_$s9CryptoKit12SymmetricKeyVMn",
            "_$s9CryptoKit16SymmetricKeySizeV7bits256ACvgZ",
            "_$s9CryptoKit16SymmetricKeySizeVMa",
            "_$s9CryptoKit24HashedAuthenticationCodeVMn",
            "_$s9CryptoKit24HashedAuthenticationCodeVyxGSTAAMc",
            "_$s9CryptoKit3AESO3GCMO4open_5using10Foundation4DataVAE9SealedBoxV_AA12SymmetricKeyVtKFZ",
            "_$s9CryptoKit3AESO3GCMO4seal_5using5nonceAE9SealedBoxVx_AA12SymmetricKeyVAE5NonceVSgtK10Foundation12DataProtocolRzlFZ",
            "_$s9CryptoKit3AESO3GCMO5NonceVMa",
            "_$s9CryptoKit3AESO3GCMO5NonceVMn",
            "_$s9CryptoKit3AESO3GCMO9SealedBoxV8combined10Foundation4DataVSgvg",
            "_$s9CryptoKit3AESO3GCMO9SealedBoxV8combinedAG10Foundation4DataV_tcfC",
            "_$s9CryptoKit3AESO3GCMO9SealedBoxVMa",
            "_$s9CryptoKit4HMACV18authenticationCode3for5usingAA020HashedAuthenticationE0VyxGqd___AA12SymmetricKeyVt10Foundation12DataProtocolRd__lFZ",
            "_$s9CryptoKit4P256O7SigningO10PrivateKeyV06publicF0AE06PublicF0Vvg",
            "_$s9CryptoKit4P256O7SigningO10PrivateKeyV17rawRepresentationAGx_tKc10Foundation15ContiguousBytesRzlufC",
            "_$s9CryptoKit4P256O7SigningO10PrivateKeyV20compactRepresentableAGSb_tcfC",
            "_$s9CryptoKit4P256O7SigningO10PrivateKeyV9signature3forAE14ECDSASignatureVx_tK10Foundation12DataProtocolRzlF",
            "_$s9CryptoKit4P256O7SigningO10PrivateKeyVMa",
            "_$s9CryptoKit4P256O7SigningO10PrivateKeyVMn",
            "_$s9CryptoKit4P256O7SigningO14ECDSASignatureV17rawRepresentation10Foundation4DataVvg",
            "_$s9CryptoKit4P256O7SigningO14ECDSASignatureVMa",
            "_$s9CryptoKit4P256O7SigningO9PublicKeyV18x963Representation10Foundation4DataVvg",
            "_$s9CryptoKit4P256O7SigningO9PublicKeyVMa",
            "_$s9CryptoKit6DigestPAAE12makeIterators08IndexingE0VySays5UInt8VGGyF",
            "_$s9CryptoKit6SHA256V8finalizeAA0C6DigestVyF",
            "_$s9CryptoKit6SHA256VAA12HashFunctionAAMc",
            "_$s9CryptoKit6SHA256VACycfC",
            "_$s9CryptoKit6SHA256VMa",
            "_$s9CryptoKit6SHA256VMn",
        ];
        for s in chatgpt_syms {
            assert!(super::super::resolve(s).is_some(), "failed to resolve {s}");
        }
    }
}
