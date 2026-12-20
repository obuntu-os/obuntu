//! CommonCrypto digests (`CC_MD5`, `CC_SHA1`..`CC_SHA512`), streaming `CCHmac*`,
//! `CCCrypt` / `CCCryptor*`, and Security.framework `Authorization*` backed directly by
//! OpenSSL 3 (`libcrypto.so.3`).

use obuntu_abi_darwin::cf::cf_dict_create_mutable;
use obuntu_abi_darwin::cf_extra::{
    K_CF_TYPE_DICT_KEY_CALLBACKS, K_CF_TYPE_DICT_VALUE_CALLBACKS,
};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
use std::sync::{Mutex, OnceLock};

const RTLD_LAZY: c_int = 1;
const CC_DIGEST_MAGIC: u64 = 0x4343_4556_504D_4431;
const CC_HMAC_MAGIC: u64 = 0x4343_484D_4143_3031;

pub const K_CC_SUCCESS: i32 = 0;
pub const K_CC_PARAM_ERROR: i32 = -4300;
pub const K_CC_BUFFER_TOO_SMALL: i32 = -4301;
pub const K_CC_MEMORY_FAILURE: i32 = -4302;
pub const K_CC_DECODE_ERROR: i32 = -4304;
pub const K_CC_UNIMPLEMENTED: i32 = -4305;

pub const K_CC_ENCRYPT: u32 = 0;
pub const K_CC_DECRYPT: u32 = 1;
pub const K_CC_ALGORITHM_AES: u32 = 0;
pub const K_CC_ALGORITHM_DES: u32 = 1;
pub const K_CC_ALGORITHM_3DES: u32 = 2;
pub const K_CC_OPTION_PKCS7_PADDING: u32 = 1;
pub const K_CC_OPTION_ECB_MODE: u32 = 2;

extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

struct CcOpenSsl {
    evp_md5: extern "C" fn() -> *const c_void,
    evp_sha1: extern "C" fn() -> *const c_void,
    evp_sha224: extern "C" fn() -> *const c_void,
    evp_sha256: extern "C" fn() -> *const c_void,
    evp_sha384: extern "C" fn() -> *const c_void,
    evp_sha512: extern "C" fn() -> *const c_void,
    evp_digest: extern "C" fn(*const c_void, usize, *mut u8, *mut c_uint, *const c_void, *mut c_void) -> c_int,
    evp_md_ctx_new: extern "C" fn() -> *mut c_void,
    evp_md_ctx_free: extern "C" fn(*mut c_void),
    evp_digest_init_ex: extern "C" fn(*mut c_void, *const c_void, *mut c_void) -> c_int,
    evp_digest_update: extern "C" fn(*mut c_void, *const c_void, usize) -> c_int,
    evp_digest_final_ex: extern "C" fn(*mut c_void, *mut u8, *mut c_uint) -> c_int,
    hmac: extern "C" fn(*const c_void, *const c_void, c_int, *const u8, usize, *mut u8, *mut c_uint) -> *mut u8,
    hmac_ctx_new: extern "C" fn() -> *mut c_void,
    hmac_ctx_free: extern "C" fn(*mut c_void),
    hmac_init_ex: extern "C" fn(*mut c_void, *const c_void, c_int, *const c_void, *mut c_void) -> c_int,
    hmac_update: extern "C" fn(*mut c_void, *const u8, usize) -> c_int,
    hmac_final: extern "C" fn(*mut c_void, *mut u8, *mut c_uint) -> c_int,
    evp_aes_128_cbc: extern "C" fn() -> *const c_void,
    evp_aes_192_cbc: extern "C" fn() -> *const c_void,
    evp_aes_256_cbc: extern "C" fn() -> *const c_void,
    evp_aes_128_ecb: extern "C" fn() -> *const c_void,
    evp_aes_192_ecb: extern "C" fn() -> *const c_void,
    evp_aes_256_ecb: extern "C" fn() -> *const c_void,
    evp_des_cbc: extern "C" fn() -> *const c_void,
    evp_des_ecb: extern "C" fn() -> *const c_void,
    evp_des_ede3_cbc: extern "C" fn() -> *const c_void,
    evp_des_ede3_ecb: extern "C" fn() -> *const c_void,
    evp_cipher_ctx_new: extern "C" fn() -> *mut c_void,
    evp_cipher_ctx_free: extern "C" fn(*mut c_void),
    evp_cipher_ctx_set_padding: extern "C" fn(*mut c_void, c_int) -> c_int,
    evp_cipher_init_ex: extern "C" fn(*mut c_void, *const c_void, *mut c_void, *const u8, *const u8, c_int) -> c_int,
    evp_cipher_update: extern "C" fn(*mut c_void, *mut u8, *mut c_int, *const u8, c_int) -> c_int,
    evp_cipher_final_ex: extern "C" fn(*mut c_void, *mut u8, *mut c_int) -> c_int,
    rand_bytes: extern "C" fn(*mut u8, c_int) -> c_int,
}

static CC_OSSL: OnceLock<CcOpenSsl> = OnceLock::new();

fn cc_ossl() -> &'static CcOpenSsl {
    CC_OSSL.get_or_init(|| unsafe {
        let lib = dlopen(b"libcrypto.so.3\0".as_ptr() as *const c_char, RTLD_LAZY);
        assert!(!lib.is_null(), "libcrypto.so.3 must be available on Obuntu");
        macro_rules! load {
            ($name:literal) => {{
                let p = dlsym(lib, concat!($name, "\0").as_ptr() as *const c_char);
                assert!(!p.is_null(), concat!("missing OpenSSL symbol ", $name));
                std::mem::transmute(p)
            }};
        }
        CcOpenSsl {
            evp_md5: load!("EVP_md5"),
            evp_sha1: load!("EVP_sha1"),
            evp_sha224: load!("EVP_sha224"),
            evp_sha256: load!("EVP_sha256"),
            evp_sha384: load!("EVP_sha384"),
            evp_sha512: load!("EVP_sha512"),
            evp_digest: load!("EVP_Digest"),
            evp_md_ctx_new: load!("EVP_MD_CTX_new"),
            evp_md_ctx_free: load!("EVP_MD_CTX_free"),
            evp_digest_init_ex: load!("EVP_DigestInit_ex"),
            evp_digest_update: load!("EVP_DigestUpdate"),
            evp_digest_final_ex: load!("EVP_DigestFinal_ex"),
            hmac: load!("HMAC"),
            hmac_ctx_new: load!("HMAC_CTX_new"),
            hmac_ctx_free: load!("HMAC_CTX_free"),
            hmac_init_ex: load!("HMAC_Init_ex"),
            hmac_update: load!("HMAC_Update"),
            hmac_final: load!("HMAC_Final"),
            evp_aes_128_cbc: load!("EVP_aes_128_cbc"),
            evp_aes_192_cbc: load!("EVP_aes_192_cbc"),
            evp_aes_256_cbc: load!("EVP_aes_256_cbc"),
            evp_aes_128_ecb: load!("EVP_aes_128_ecb"),
            evp_aes_192_ecb: load!("EVP_aes_192_ecb"),
            evp_aes_256_ecb: load!("EVP_aes_256_ecb"),
            evp_des_cbc: load!("EVP_des_cbc"),
            evp_des_ecb: load!("EVP_des_ecb"),
            evp_des_ede3_cbc: load!("EVP_des_ede3_cbc"),
            evp_des_ede3_ecb: load!("EVP_des_ede3_ecb"),
            evp_cipher_ctx_new: load!("EVP_CIPHER_CTX_new"),
            evp_cipher_ctx_free: load!("EVP_CIPHER_CTX_free"),
            evp_cipher_ctx_set_padding: load!("EVP_CIPHER_CTX_set_padding"),
            evp_cipher_init_ex: load!("EVP_CipherInit_ex"),
            evp_cipher_update: load!("EVP_CipherUpdate"),
            evp_cipher_final_ex: load!("EVP_CipherFinal_ex"),
            rand_bytes: load!("RAND_bytes"),
        }
    })
}

// --- One-shot & streaming digests ---

#[repr(C)]
struct OpaqueCtxSlot {
    magic: u64,
    ptr: *mut c_void,
}

fn one_shot_digest(md: *const c_void, data: *const u8, len: u32, out: *mut u8) -> *mut u8 {
    if out.is_null() {
        return std::ptr::null_mut();
    }
    let src = if data.is_null() && len == 0 { b"".as_ptr() as *const c_void } else { data as *const c_void };
    let mut out_len: c_uint = 0;
    (cc_ossl().evp_digest)(src, len as usize, out, &mut out_len, md, std::ptr::null_mut());
    out
}

fn digest_init(ctx_buf: *mut c_void, md: *const c_void) -> c_int {
    if ctx_buf.is_null() { return 0; }
    let f = cc_ossl();
    let evp = (f.evp_md_ctx_new)();
    if evp.is_null() { return 0; }
    if (f.evp_digest_init_ex)(evp, md, std::ptr::null_mut()) != 1 {
        (f.evp_md_ctx_free)(evp);
        return 0;
    }
    unsafe {
        std::ptr::write_unaligned(ctx_buf as *mut OpaqueCtxSlot, OpaqueCtxSlot { magic: CC_DIGEST_MAGIC, ptr: evp });
    }
    1
}

fn digest_update(ctx_buf: *mut c_void, data: *const c_void, len: u32) -> c_int {
    if ctx_buf.is_null() { return 0; }
    let slot = unsafe { std::ptr::read_unaligned(ctx_buf as *const OpaqueCtxSlot) };
    if slot.magic != CC_DIGEST_MAGIC || slot.ptr.is_null() { return 0; }
    if len == 0 { return 1; }
    let src = if data.is_null() { b"".as_ptr() as *const c_void } else { data };
    if (cc_ossl().evp_digest_update)(slot.ptr, src, len as usize) == 1 { 1 } else { 0 }
}

fn digest_final(md_out: *mut u8, ctx_buf: *mut c_void) -> c_int {
    if ctx_buf.is_null() || md_out.is_null() { return 0; }
    let slot = unsafe { std::ptr::read_unaligned(ctx_buf as *const OpaqueCtxSlot) };
    if slot.magic != CC_DIGEST_MAGIC || slot.ptr.is_null() { return 0; }
    let f = cc_ossl();
    let mut out_len: c_uint = 0;
    let ok = (f.evp_digest_final_ex)(slot.ptr, md_out, &mut out_len) == 1;
    (f.evp_md_ctx_free)(slot.ptr);
    unsafe {
        std::ptr::write_unaligned(ctx_buf as *mut OpaqueCtxSlot, OpaqueCtxSlot { magic: 0, ptr: std::ptr::null_mut() });
    }
    if ok { 1 } else { 0 }
}

pub extern "C" fn cc_md5(data: *const u8, len: u32, md: *mut u8) -> *mut u8 {
    one_shot_digest((cc_ossl().evp_md5)(), data, len, md)
}
pub extern "C" fn cc_sha1(data: *const u8, len: u32, md: *mut u8) -> *mut u8 {
    one_shot_digest((cc_ossl().evp_sha1)(), data, len, md)
}
pub extern "C" fn cc_sha1_init(c: *mut c_void) -> c_int { digest_init(c, (cc_ossl().evp_sha1)()) }
pub extern "C" fn cc_sha1_update(c: *mut c_void, data: *const c_void, len: u32) -> c_int { digest_update(c, data, len) }
pub extern "C" fn cc_sha1_final(md: *mut u8, c: *mut c_void) -> c_int { digest_final(md, c) }

pub extern "C" fn cc_sha224(data: *const u8, len: u32, md: *mut u8) -> *mut u8 {
    one_shot_digest((cc_ossl().evp_sha224)(), data, len, md)
}
pub extern "C" fn cc_sha224_init(c: *mut c_void) -> c_int { digest_init(c, (cc_ossl().evp_sha224)()) }
pub extern "C" fn cc_sha224_update(c: *mut c_void, data: *const c_void, len: u32) -> c_int { digest_update(c, data, len) }
pub extern "C" fn cc_sha224_final(md: *mut u8, c: *mut c_void) -> c_int { digest_final(md, c) }

pub extern "C" fn cc_sha256_one_shot(data: *const u8, len: u32, md: *mut u8) -> *mut u8 {
    one_shot_digest((cc_ossl().evp_sha256)(), data, len, md)
}
pub extern "C" fn cc_sha256_init(c: *mut c_void) -> c_int { digest_init(c, (cc_ossl().evp_sha256)()) }
pub extern "C" fn cc_sha256_update(c: *mut c_void, data: *const c_void, len: u32) -> c_int { digest_update(c, data, len) }
pub extern "C" fn cc_sha256_final(md: *mut u8, c: *mut c_void) -> c_int { digest_final(md, c) }

pub extern "C" fn cc_sha384(data: *const u8, len: u32, md: *mut u8) -> *mut u8 {
    one_shot_digest((cc_ossl().evp_sha384)(), data, len, md)
}
pub extern "C" fn cc_sha384_init(c: *mut c_void) -> c_int { digest_init(c, (cc_ossl().evp_sha384)()) }
pub extern "C" fn cc_sha384_update(c: *mut c_void, data: *const c_void, len: u32) -> c_int { digest_update(c, data, len) }
pub extern "C" fn cc_sha384_final(md: *mut u8, c: *mut c_void) -> c_int { digest_final(md, c) }

pub extern "C" fn cc_sha512_one_shot(data: *const u8, len: u32, md: *mut u8) -> *mut u8 {
    one_shot_digest((cc_ossl().evp_sha512)(), data, len, md)
}
pub extern "C" fn cc_sha512_init(c: *mut c_void) -> c_int { digest_init(c, (cc_ossl().evp_sha512)()) }
pub extern "C" fn cc_sha512_update(c: *mut c_void, data: *const c_void, len: u32) -> c_int { digest_update(c, data, len) }
pub extern "C" fn cc_sha512_final(md: *mut u8, c: *mut c_void) -> c_int { digest_final(md, c) }

// --- CCHmac / CCHmacInit / CCHmacUpdate / CCHmacFinal ---

fn evp_md_for_hmac_alg(algorithm: u32) -> *const c_void {
    let f = cc_ossl();
    match algorithm {
        0 => (f.evp_sha1)(),   // kCCHmacAlgSHA1
        1 => (f.evp_md5)(),    // kCCHmacAlgMD5
        2 => (f.evp_sha256)(), // kCCHmacAlgSHA256
        3 => (f.evp_sha384)(), // kCCHmacAlgSHA384
        4 => (f.evp_sha512)(), // kCCHmacAlgSHA512
        5 => (f.evp_sha224)(), // kCCHmacAlgSHA224
        _ => (f.evp_sha256)(),
    }
}

pub extern "C" fn cc_hmac_full(
    algorithm: u32,
    key: *const c_void,
    key_len: usize,
    data: *const u8,
    data_len: usize,
    mac_out: *mut u8,
) {
    if mac_out.is_null() { return; }
    let md = evp_md_for_hmac_alg(algorithm);
    let k = if key.is_null() && key_len == 0 { b"".as_ptr() as *const c_void } else { key };
    let d = if data.is_null() && data_len == 0 { b"".as_ptr() } else { data };
    let mut out_len: c_uint = 0;
    (cc_ossl().hmac)(md, k, key_len as c_int, d, data_len, mac_out, &mut out_len);
}

pub extern "C" fn cc_hmac_init(ctx: *mut c_void, algorithm: u32, key: *const c_void, key_len: usize) {
    if ctx.is_null() { return; }
    let f = cc_ossl();
    let hctx = (f.hmac_ctx_new)();
    if hctx.is_null() { return; }
    let md = evp_md_for_hmac_alg(algorithm);
    let k = if key.is_null() && key_len == 0 { b"".as_ptr() as *const c_void } else { key };
    if (f.hmac_init_ex)(hctx, k, key_len as c_int, md, std::ptr::null_mut()) != 1 {
        (f.hmac_ctx_free)(hctx);
        return;
    }
    unsafe {
        std::ptr::write_unaligned(ctx as *mut OpaqueCtxSlot, OpaqueCtxSlot { magic: CC_HMAC_MAGIC, ptr: hctx });
    }
}

pub extern "C" fn cc_hmac_update(ctx: *mut c_void, data: *const c_void, data_len: usize) {
    if ctx.is_null() || data_len == 0 { return; }
    let slot = unsafe { std::ptr::read_unaligned(ctx as *const OpaqueCtxSlot) };
    if slot.magic != CC_HMAC_MAGIC || slot.ptr.is_null() { return; }
    let d = if data.is_null() { b"".as_ptr() } else { data as *const u8 };
    let _ = (cc_ossl().hmac_update)(slot.ptr, d, data_len);
}

pub extern "C" fn cc_hmac_final(ctx: *mut c_void, mac_out: *mut c_void) {
    if ctx.is_null() || mac_out.is_null() { return; }
    let slot = unsafe { std::ptr::read_unaligned(ctx as *const OpaqueCtxSlot) };
    if slot.magic != CC_HMAC_MAGIC || slot.ptr.is_null() { return; }
    let f = cc_ossl();
    let mut out_len: c_uint = 0;
    let _ = (f.hmac_final)(slot.ptr, mac_out as *mut u8, &mut out_len);
    (f.hmac_ctx_free)(slot.ptr);
    unsafe {
        std::ptr::write_unaligned(ctx as *mut OpaqueCtxSlot, OpaqueCtxSlot { magic: 0, ptr: std::ptr::null_mut() });
    }
}

// --- CCCrypt / CCCryptorCreate / CCCryptorUpdate / CCCryptorFinal / CCCryptorRelease ---

struct CryptorHandle {
    ctx: *mut c_void,
    block_size: usize,
    op: u32,
}

fn resolve_evp_cipher(alg: u32, key_length: usize, ecb: bool) -> Option<(*const c_void, usize)> {
    let f = cc_ossl();
    match (alg, key_length, ecb) {
        (K_CC_ALGORITHM_AES, 16, false) => Some(((f.evp_aes_128_cbc)(), 16)),
        (K_CC_ALGORITHM_AES, 24, false) => Some(((f.evp_aes_192_cbc)(), 16)),
        (K_CC_ALGORITHM_AES, 32, false) => Some(((f.evp_aes_256_cbc)(), 16)),
        (K_CC_ALGORITHM_AES, 16, true) => Some(((f.evp_aes_128_ecb)(), 16)),
        (K_CC_ALGORITHM_AES, 24, true) => Some(((f.evp_aes_192_ecb)(), 16)),
        (K_CC_ALGORITHM_AES, 32, true) => Some(((f.evp_aes_256_ecb)(), 16)),
        (K_CC_ALGORITHM_DES, 8, false) => Some(((f.evp_des_cbc)(), 8)),
        (K_CC_ALGORITHM_DES, 8, true) => Some(((f.evp_des_ecb)(), 8)),
        (K_CC_ALGORITHM_3DES, 24, false) => Some(((f.evp_des_ede3_cbc)(), 8)),
        (K_CC_ALGORITHM_3DES, 24, true) => Some(((f.evp_des_ede3_ecb)(), 8)),
        _ => None,
    }
}

pub extern "C" fn cc_cryptor_create(
    op: u32,
    alg: u32,
    options: u32,
    key: *const c_void,
    key_length: usize,
    iv: *const c_void,
    cryptor_ref: *mut *mut c_void,
) -> i32 {
    if key.is_null() || cryptor_ref.is_null() || (op != K_CC_ENCRYPT && op != K_CC_DECRYPT) {
        return K_CC_PARAM_ERROR;
    }
    let ecb = (options & K_CC_OPTION_ECB_MODE) != 0;
    let pkcs7 = (options & K_CC_OPTION_PKCS7_PADDING) != 0;
    let Some((cipher, block_size)) = resolve_evp_cipher(alg, key_length, ecb) else {
        return K_CC_UNIMPLEMENTED;
    };
    let f = cc_ossl();
    let ctx = (f.evp_cipher_ctx_new)();
    if ctx.is_null() {
        return K_CC_MEMORY_FAILURE;
    }
    let zero_iv = [0u8; 16];
    let iv_ptr = if ecb {
        std::ptr::null()
    } else if iv.is_null() {
        zero_iv.as_ptr()
    } else {
        iv as *const u8
    };
    let enc_flag = if op == K_CC_ENCRYPT { 1 } else { 0 };
    if (f.evp_cipher_init_ex)(ctx, cipher, std::ptr::null_mut(), key as *const u8, iv_ptr, enc_flag) != 1 {
        (f.evp_cipher_ctx_free)(ctx);
        return K_CC_PARAM_ERROR;
    }
    let _ = (f.evp_cipher_ctx_set_padding)(ctx, if pkcs7 { 1 } else { 0 });
    let handle = Box::new(CryptorHandle { ctx, block_size, op });
    unsafe { *cryptor_ref = Box::into_raw(handle) as *mut c_void; }
    K_CC_SUCCESS
}

pub extern "C" fn cc_cryptor_update(
    cryptor_ref: *mut c_void,
    data_in: *const c_void,
    data_in_length: usize,
    data_out: *mut c_void,
    data_out_available: usize,
    data_out_moved: *mut usize,
) -> i32 {
    if cryptor_ref.is_null() {
        return K_CC_PARAM_ERROR;
    }
    let h = unsafe { &*(cryptor_ref as *const CryptorHandle) };
    let needed = data_in_length + h.block_size;
    if data_out.is_null() || data_out_available < data_in_length {
        if !data_out_moved.is_null() { unsafe { *data_out_moved = needed; } }
        return K_CC_BUFFER_TOO_SMALL;
    }
    if data_in_length == 0 {
        if !data_out_moved.is_null() { unsafe { *data_out_moved = 0; } }
        return K_CC_SUCCESS;
    }
    let mut tmp = vec![0u8; needed];
    let mut out_len: c_int = 0;
    if (cc_ossl().evp_cipher_update)(h.ctx, tmp.as_mut_ptr(), &mut out_len, data_in as *const u8, data_in_length as c_int) != 1 {
        return K_CC_DECODE_ERROR;
    }
    let moved = out_len.max(0) as usize;
    if moved > data_out_available {
        if !data_out_moved.is_null() { unsafe { *data_out_moved = moved; } }
        return K_CC_BUFFER_TOO_SMALL;
    }
    unsafe { std::ptr::copy_nonoverlapping(tmp.as_ptr(), data_out as *mut u8, moved); }
    if !data_out_moved.is_null() { unsafe { *data_out_moved = moved; } }
    K_CC_SUCCESS
}

pub extern "C" fn cc_cryptor_final(
    cryptor_ref: *mut c_void,
    data_out: *mut c_void,
    data_out_available: usize,
    data_out_moved: *mut usize,
) -> i32 {
    if cryptor_ref.is_null() {
        return K_CC_PARAM_ERROR;
    }
    let h = unsafe { &*(cryptor_ref as *const CryptorHandle) };
    let mut tmp = vec![0u8; h.block_size * 2];
    let mut out_len: c_int = 0;
    if (cc_ossl().evp_cipher_final_ex)(h.ctx, tmp.as_mut_ptr(), &mut out_len) != 1 {
        return if h.op == K_CC_DECRYPT { K_CC_DECODE_ERROR } else { K_CC_PARAM_ERROR };
    }
    let moved = out_len.max(0) as usize;
    if moved > 0 && (data_out.is_null() || data_out_available < moved) {
        if !data_out_moved.is_null() { unsafe { *data_out_moved = moved; } }
        return K_CC_BUFFER_TOO_SMALL;
    }
    if moved > 0 {
        unsafe { std::ptr::copy_nonoverlapping(tmp.as_ptr(), data_out as *mut u8, moved); }
    }
    if !data_out_moved.is_null() { unsafe { *data_out_moved = moved; } }
    K_CC_SUCCESS
}

pub extern "C" fn cc_cryptor_release(cryptor_ref: *mut c_void) -> i32 {
    if !cryptor_ref.is_null() {
        let h = unsafe { Box::from_raw(cryptor_ref as *mut CryptorHandle) };
        (cc_ossl().evp_cipher_ctx_free)(h.ctx);
    }
    K_CC_SUCCESS
}

pub extern "C" fn cc_crypt(
    op: u32,
    alg: u32,
    options: u32,
    key: *const c_void,
    key_length: usize,
    iv: *const c_void,
    data_in: *const c_void,
    data_in_length: usize,
    data_out: *mut c_void,
    data_out_available: usize,
    data_out_moved: *mut usize,
) -> i32 {
    let mut cryptor: *mut c_void = std::ptr::null_mut();
    let st = cc_cryptor_create(op, alg, options, key, key_length, iv, &mut cryptor);
    if st != K_CC_SUCCESS {
        return st;
    }
    let block_size = unsafe { (*(cryptor as *const CryptorHandle)).block_size };
    let mut tmp = vec![0u8; data_in_length + block_size * 2];
    let mut moved1 = 0usize;
    let st1 = cc_cryptor_update(
        cryptor,
        data_in,
        data_in_length,
        tmp.as_mut_ptr() as *mut c_void,
        tmp.len(),
        &mut moved1,
    );
    if st1 != K_CC_SUCCESS {
        cc_cryptor_release(cryptor);
        return st1;
    }
    let mut moved2 = 0usize;
    let st2 = cc_cryptor_final(
        cryptor,
        unsafe { tmp.as_mut_ptr().add(moved1) as *mut c_void },
        tmp.len() - moved1,
        &mut moved2,
    );
    cc_cryptor_release(cryptor);
    if st2 != K_CC_SUCCESS {
        return st2;
    }
    let total = moved1 + moved2;
    if !data_out_moved.is_null() {
        unsafe { *data_out_moved = total; }
    }
    if data_out.is_null() || data_out_available < total {
        return K_CC_BUFFER_TOO_SMALL;
    }
    if total > 0 {
        unsafe { std::ptr::copy_nonoverlapping(tmp.as_ptr(), data_out as *mut u8, total); }
    }
    K_CC_SUCCESS
}

// --- CCRandomGenerateBytes ---

pub const K_CC_RNG_FAILURE: i32 = -4303;

/// CommonCrypto `CCRandomGenerateBytes(void *bytes, size_t count)` backed directly by OpenSSL `RAND_bytes`.
pub extern "C" fn cc_random_generate_bytes(bytes: *mut u8, count: usize) -> i32 {
    if count == 0 {
        return K_CC_SUCCESS;
    }
    if bytes.is_null() {
        return K_CC_PARAM_ERROR;
    }
    let rand_fn = cc_ossl().rand_bytes;
    let mut offset = 0usize;
    while offset < count {
        let chunk = (count - offset).min(c_int::MAX as usize) as c_int;
        let ptr = unsafe { bytes.add(offset) };
        if rand_fn(ptr, chunk) != 1 {
            return K_CC_RNG_FAILURE;
        }
        offset += chunk as usize;
    }
    K_CC_SUCCESS
}

// --- Security.framework Authorization Services ---

struct AuthorizationHandle {
    _flags: u32,
}

static AUTH_RIGHTS: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();

fn auth_rights_store() -> &'static Mutex<HashMap<String, usize>> {
    AUTH_RIGHTS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub extern "C" fn authorization_create(
    _rights: *const c_void,
    _environment: *const c_void,
    flags: u32,
    authorization: *mut *mut c_void,
) -> i32 {
    if !authorization.is_null() {
        let h = Box::new(AuthorizationHandle { _flags: flags });
        unsafe { *authorization = Box::into_raw(h) as *mut c_void; }
    }
    0 // errAuthorizationSuccess
}

pub extern "C" fn authorization_copy_rights(
    authorization: *mut c_void,
    _rights: *const c_void,
    _environment: *const c_void,
    _flags: u32,
    authorized_rights: *mut *mut c_void,
) -> i32 {
    if authorization.is_null() {
        return -60002; // errAuthorizationInvalidRef
    }
    if !authorized_rights.is_null() {
        unsafe { *authorized_rights = std::ptr::null_mut(); }
    }
    0
}

pub extern "C" fn authorization_free(authorization: *mut c_void, _flags: u32) -> i32 {
    if !authorization.is_null() {
        drop(unsafe { Box::from_raw(authorization as *mut AuthorizationHandle) });
    }
    0
}

pub extern "C" fn authorization_right_get(
    right_name: *const c_char,
    right_definition: *mut *mut c_void,
) -> i32 {
    if right_name.is_null() {
        return -60008; // errAuthorizationInvalidSet
    }
    let name = unsafe { CStr::from_ptr(right_name).to_string_lossy().into_owned() };
    let found = auth_rights_store().lock().ok().and_then(|m| m.get(&name).copied());
    match found {
        Some(def) => {
            if !right_definition.is_null() {
                unsafe { *right_definition = def as *mut c_void; }
            }
            0
        }
        None => {
            if !right_definition.is_null() {
                unsafe { *right_definition = std::ptr::null_mut(); }
            }
            -60003 // errAuthorizationDenied (not yet defined in policy DB)
        }
    }
}

pub extern "C" fn authorization_right_set(
    _auth_ref: *mut c_void,
    right_name: *const c_char,
    right_definition: *const c_void,
    _description_key: *const c_void,
    _bundle: *const c_void,
    _locale_table_name: *const c_void,
) -> i32 {
    if right_name.is_null() {
        return -60008;
    }
    let name = unsafe { CStr::from_ptr(right_name).to_string_lossy().into_owned() };
    let stored = if right_definition.is_null() {
        cf_dict_create_mutable(
            std::ptr::null(),
            0,
            &K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void,
            &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as *const c_void,
        ) as usize
    } else {
        right_definition as usize
    };
    if let Ok(mut m) = auth_rights_store().lock() {
        m.insert(name, stored);
    }
    0
}

pub fn register_commoncrypto_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, usize)] = &[
        ("_CC_MD5", cc_md5 as *const () as usize),
        ("_CC_SHA1", cc_sha1 as *const () as usize),
        ("_CC_SHA1_Init", cc_sha1_init as *const () as usize),
        ("_CC_SHA1_Update", cc_sha1_update as *const () as usize),
        ("_CC_SHA1_Final", cc_sha1_final as *const () as usize),
        ("_CC_SHA224", cc_sha224 as *const () as usize),
        ("_CC_SHA224_Init", cc_sha224_init as *const () as usize),
        ("_CC_SHA224_Update", cc_sha224_update as *const () as usize),
        ("_CC_SHA224_Final", cc_sha224_final as *const () as usize),
        ("_CC_SHA256", cc_sha256_one_shot as *const () as usize),
        ("_CC_SHA256_Init", cc_sha256_init as *const () as usize),
        ("_CC_SHA256_Update", cc_sha256_update as *const () as usize),
        ("_CC_SHA256_Final", cc_sha256_final as *const () as usize),
        ("_CC_SHA384", cc_sha384 as *const () as usize),
        ("_CC_SHA384_Init", cc_sha384_init as *const () as usize),
        ("_CC_SHA384_Update", cc_sha384_update as *const () as usize),
        ("_CC_SHA384_Final", cc_sha384_final as *const () as usize),
        ("_CC_SHA512", cc_sha512_one_shot as *const () as usize),
        ("_CC_SHA512_Init", cc_sha512_init as *const () as usize),
        ("_CC_SHA512_Update", cc_sha512_update as *const () as usize),
        ("_CC_SHA512_Final", cc_sha512_final as *const () as usize),
        ("_CCHmac", cc_hmac_full as *const () as usize),
        ("_CCHmacInit", cc_hmac_init as *const () as usize),
        ("_CCHmacUpdate", cc_hmac_update as *const () as usize),
        ("_CCHmacFinal", cc_hmac_final as *const () as usize),
        ("_CCCrypt", cc_crypt as *const () as usize),
        ("_CCCryptorCreate", cc_cryptor_create as *const () as usize),
        ("_CCCryptorUpdate", cc_cryptor_update as *const () as usize),
        ("_CCCryptorFinal", cc_cryptor_final as *const () as usize),
        ("_CCCryptorRelease", cc_cryptor_release as *const () as usize),
        ("_CCRandomGenerateBytes", cc_random_generate_bytes as *const () as usize),
        ("_AuthorizationCreate", authorization_create as *const () as usize),
        ("_AuthorizationCopyRights", authorization_copy_rights as *const () as usize),
        ("_AuthorizationFree", authorization_free as *const () as usize),
        ("_AuthorizationRightGet", authorization_right_get as *const () as usize),
        ("_AuthorizationRightSet", authorization_right_set as *const () as usize),
    ];
    for &(k, v) in entries {
        syms.insert(k, v);
    }
}
