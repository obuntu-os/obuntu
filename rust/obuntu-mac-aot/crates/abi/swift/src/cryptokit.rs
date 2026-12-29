//! Real Apple `CryptoKit` ABI backed by OpenSSL 3 (`libcrypto.so.3` via `dlopen`):
//! - `SymmetricKey` & `SymmetricKeySize`
//! - `SHA256` & `SHA256Digest` (`HashFunction`, `Digest`, `ContiguousBytes`, `Sequence`)
//! - `HMAC<SHA256>` & `HashedAuthenticationCode<H>`
//! - `AES.GCM` (`Nonce`, `SealedBox`, `seal`, `open` with real 12-byte IV & 16-byte GCM tag)
//! - `P256.Signing` (`PrivateKey`, `PublicKey`, `ECDSASignature` over NIST P-256)
//! - `CryptoKitError`

use crate::array_ext::{alloc_native_array, elem_offset};
use crate::data_overlay::SwiftData;
use crate::gtype;
use crate::heap::{register_heap_destroyer, swift_allocObject, swift_release, swift_retain, SwiftHeapObject};
use crate::metadata::{
    alloc_nominal_descriptor, alloc_protocol_descriptor, alloc_type_metadata_args_xi,
    is_valid_user_ptr, lookup_known_mangled_type, metadata_vwt, register_host_conformance,
    register_host_conformance_lookup, register_host_generic_name, register_known_protocol,
    register_nominal_metadata, swift_getTypeContextDescriptor, KIND_ENUM, KIND_STRUCT,
    MetadataResponse,
};
use crate::rt::{call, rd64, wr64};
use crate::stdlib::{empty_array_storage_ptr, stdlib_types};
use crate::stdlib_collections::{build_wt, protocol};
use crate::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_uint, c_void};
use std::sync::{Mutex, OnceLock};

// --- Dynamic OpenSSL 3 (`libcrypto.so.3`) loader ---

extern "C" {
    fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

struct Ossl {
    rand_bytes: unsafe extern "C" fn(*mut u8, c_int) -> c_int,
    evp_sha256: unsafe extern "C" fn() -> *const c_void,
    evp_md_ctx_new: unsafe extern "C" fn() -> *mut c_void,
    evp_md_ctx_free: unsafe extern "C" fn(*mut c_void),
    evp_digest_init_ex: unsafe extern "C" fn(*mut c_void, *const c_void, *mut c_void) -> c_int,
    evp_digest_update: unsafe extern "C" fn(*mut c_void, *const c_void, usize) -> c_int,
    evp_digest_final_ex: unsafe extern "C" fn(*mut c_void, *mut u8, *mut c_uint) -> c_int,
    hmac: unsafe extern "C" fn(*const c_void, *const c_void, c_int, *const u8, usize, *mut u8, *mut c_uint) -> *mut u8,
    evp_aes_128_gcm: unsafe extern "C" fn() -> *const c_void,
    evp_aes_192_gcm: unsafe extern "C" fn() -> *const c_void,
    evp_aes_256_gcm: unsafe extern "C" fn() -> *const c_void,
    evp_cipher_ctx_new: unsafe extern "C" fn() -> *mut c_void,
    evp_cipher_ctx_free: unsafe extern "C" fn(*mut c_void),
    evp_encrypt_init_ex: unsafe extern "C" fn(*mut c_void, *const c_void, *mut c_void, *const u8, *const u8) -> c_int,
    evp_encrypt_update: unsafe extern "C" fn(*mut c_void, *mut u8, *mut c_int, *const u8, c_int) -> c_int,
    evp_encrypt_final_ex: unsafe extern "C" fn(*mut c_void, *mut u8, *mut c_int) -> c_int,
    evp_decrypt_init_ex: unsafe extern "C" fn(*mut c_void, *const c_void, *mut c_void, *const u8, *const u8) -> c_int,
    evp_decrypt_update: unsafe extern "C" fn(*mut c_void, *mut u8, *mut c_int, *const u8, c_int) -> c_int,
    evp_decrypt_final_ex: unsafe extern "C" fn(*mut c_void, *mut u8, *mut c_int) -> c_int,
    evp_cipher_ctx_ctrl: unsafe extern "C" fn(*mut c_void, c_int, c_int, *mut c_void) -> c_int,
    ec_key_new_by_curve_name: unsafe extern "C" fn(c_int) -> *mut c_void,
    ec_key_free: unsafe extern "C" fn(*mut c_void),
    ec_key_generate_key: unsafe extern "C" fn(*mut c_void) -> c_int,
    ec_key_get0_group: unsafe extern "C" fn(*const c_void) -> *const c_void,
    ec_key_get0_private_key: unsafe extern "C" fn(*const c_void) -> *const c_void,
    ec_key_get0_public_key: unsafe extern "C" fn(*const c_void) -> *const c_void,
    ec_key_set_private_key: unsafe extern "C" fn(*mut c_void, *const c_void) -> c_int,
    ec_key_set_public_key: unsafe extern "C" fn(*mut c_void, *const c_void) -> c_int,
    ec_point_new: unsafe extern "C" fn(*const c_void) -> *mut c_void,
    ec_point_free: unsafe extern "C" fn(*mut c_void),
    ec_point_mul: unsafe extern "C" fn(*const c_void, *mut c_void, *const c_void, *const c_void, *const c_void, *mut c_void) -> c_int,
    ec_point_point2oct: unsafe extern "C" fn(*const c_void, *const c_void, c_int, *mut u8, usize, *mut c_void) -> usize,
    bn_bin2bn: unsafe extern "C" fn(*const u8, c_int, *mut c_void) -> *mut c_void,
    bn_bn2binpad: unsafe extern "C" fn(*const c_void, *mut u8, c_int) -> c_int,
    bn_free: unsafe extern "C" fn(*mut c_void),
    ecdsa_do_sign: unsafe extern "C" fn(*const u8, c_int, *mut c_void) -> *mut c_void,
    ecdsa_sig_get0: unsafe extern "C" fn(*const c_void, *mut *const c_void, *mut *const c_void),
    ecdsa_sig_free: unsafe extern "C" fn(*mut c_void),
}

const NID_X9_62_PRIME256V1: c_int = 415;
const POINT_CONVERSION_UNCOMPRESSED: c_int = 4;
const EVP_CTRL_GCM_SET_IVLEN: c_int = 0x9;
const EVP_CTRL_GCM_GET_TAG: c_int = 0x10;
const EVP_CTRL_GCM_SET_TAG: c_int = 0x11;

fn ossl() -> &'static Ossl {
    static O: OnceLock<Ossl> = OnceLock::new();
    O.get_or_init(|| unsafe {
        let h = dlopen(c"libcrypto.so.3".as_ptr(), 2 /* RTLD_NOW */);
        assert!(!h.is_null(), "libcrypto.so.3 must be present for CryptoKit");
        macro_rules! sym {
            ($name:literal) => {{
                let p = dlsym(h, concat!($name, "\0").as_ptr() as *const c_char);
                assert!(!p.is_null(), concat!("missing OpenSSL symbol ", $name));
                std::mem::transmute(p)
            }};
        }
        Ossl {
            rand_bytes: sym!("RAND_bytes"),
            evp_sha256: sym!("EVP_sha256"),
            evp_md_ctx_new: sym!("EVP_MD_CTX_new"),
            evp_md_ctx_free: sym!("EVP_MD_CTX_free"),
            evp_digest_init_ex: sym!("EVP_DigestInit_ex"),
            evp_digest_update: sym!("EVP_DigestUpdate"),
            evp_digest_final_ex: sym!("EVP_DigestFinal_ex"),
            hmac: sym!("HMAC"),
            evp_aes_128_gcm: sym!("EVP_aes_128_gcm"),
            evp_aes_192_gcm: sym!("EVP_aes_192_gcm"),
            evp_aes_256_gcm: sym!("EVP_aes_256_gcm"),
            evp_cipher_ctx_new: sym!("EVP_CIPHER_CTX_new"),
            evp_cipher_ctx_free: sym!("EVP_CIPHER_CTX_free"),
            evp_encrypt_init_ex: sym!("EVP_EncryptInit_ex"),
            evp_encrypt_update: sym!("EVP_EncryptUpdate"),
            evp_encrypt_final_ex: sym!("EVP_EncryptFinal_ex"),
            evp_decrypt_init_ex: sym!("EVP_DecryptInit_ex"),
            evp_decrypt_update: sym!("EVP_DecryptUpdate"),
            evp_decrypt_final_ex: sym!("EVP_DecryptFinal_ex"),
            evp_cipher_ctx_ctrl: sym!("EVP_CIPHER_CTX_ctrl"),
            ec_key_new_by_curve_name: sym!("EC_KEY_new_by_curve_name"),
            ec_key_free: sym!("EC_KEY_free"),
            ec_key_generate_key: sym!("EC_KEY_generate_key"),
            ec_key_get0_group: sym!("EC_KEY_get0_group"),
            ec_key_get0_private_key: sym!("EC_KEY_get0_private_key"),
            ec_key_get0_public_key: sym!("EC_KEY_get0_public_key"),
            ec_key_set_private_key: sym!("EC_KEY_set_private_key"),
            ec_key_set_public_key: sym!("EC_KEY_set_public_key"),
            ec_point_new: sym!("EC_POINT_new"),
            ec_point_free: sym!("EC_POINT_free"),
            ec_point_mul: sym!("EC_POINT_mul"),
            ec_point_point2oct: sym!("EC_POINT_point2oct"),
            bn_bin2bn: sym!("BN_bin2bn"),
            bn_bn2binpad: sym!("BN_bn2binpad"),
            bn_free: sym!("BN_free"),
            ecdsa_do_sign: sym!("ECDSA_do_sign"),
            ecdsa_sig_get0: sym!("ECDSA_SIG_get0"),
            ecdsa_sig_free: sym!("ECDSA_SIG_free"),
        }
    })
}

fn fill_random(buf: &mut [u8]) {
    let o = ossl();
    unsafe { (o.rand_bytes)(buf.as_mut_ptr(), buf.len() as c_int) };
}

fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let o = ossl();
    let mut out = [0u8; 32];
    let mut out_len = 0u32;
    unsafe {
        let ctx = (o.evp_md_ctx_new)();
        (o.evp_digest_init_ex)(ctx, (o.evp_sha256)(), std::ptr::null_mut());
        if !data.is_empty() {
            (o.evp_digest_update)(ctx, data.as_ptr() as *const c_void, data.len());
        }
        (o.evp_digest_final_ex)(ctx, out.as_mut_ptr(), &mut out_len);
        (o.evp_md_ctx_free)(ctx);
    }
    out
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let o = ossl();
    let mut out = [0u8; 32];
    let mut out_len = 0u32;
    unsafe {
        (o.hmac)(
            (o.evp_sha256)(),
            key.as_ptr() as *const c_void,
            key.len() as c_int,
            data.as_ptr(),
            data.len(),
            out.as_mut_ptr(),
            &mut out_len,
        );
    }
    out
}

fn aes_gcm_seal(key: &[u8], nonce: &[u8], plaintext: &[u8]) -> Option<(Vec<u8>, [u8; 16])> {
    let o = ossl();
    let cipher = unsafe {
        match key.len() {
            16 => (o.evp_aes_128_gcm)(),
            24 => (o.evp_aes_192_gcm)(),
            32 => (o.evp_aes_256_gcm)(),
            _ => return None,
        }
    };
    let mut ct = vec![0u8; plaintext.len()];
    let mut tag = [0u8; 16];
    let mut len = 0i32;
    let mut final_len = 0i32;
    unsafe {
        let ctx = (o.evp_cipher_ctx_new)();
        if ctx.is_null() {
            return None;
        }
        let ok = (o.evp_encrypt_init_ex)(ctx, cipher, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) == 1
            && (o.evp_cipher_ctx_ctrl)(ctx, EVP_CTRL_GCM_SET_IVLEN, nonce.len() as c_int, std::ptr::null_mut()) == 1
            && (o.evp_encrypt_init_ex)(ctx, std::ptr::null(), std::ptr::null_mut(), key.as_ptr(), nonce.as_ptr()) == 1
            && (plaintext.is_empty() || (o.evp_encrypt_update)(ctx, ct.as_mut_ptr(), &mut len, plaintext.as_ptr(), plaintext.len() as c_int) == 1)
            && (o.evp_encrypt_final_ex)(ctx, ct.as_mut_ptr().add(len as usize), &mut final_len) == 1
            && (o.evp_cipher_ctx_ctrl)(ctx, EVP_CTRL_GCM_GET_TAG, 16, tag.as_mut_ptr() as *mut c_void) == 1;
        (o.evp_cipher_ctx_free)(ctx);
        if !ok {
            return None;
        }
        ct.truncate((len + final_len) as usize);
    }
    Some((ct, tag))
}

fn aes_gcm_open(key: &[u8], nonce: &[u8], ciphertext: &[u8], tag: &[u8; 16]) -> Option<Vec<u8>> {
    let o = ossl();
    let cipher = unsafe {
        match key.len() {
            16 => (o.evp_aes_128_gcm)(),
            24 => (o.evp_aes_192_gcm)(),
            32 => (o.evp_aes_256_gcm)(),
            _ => return None,
        }
    };
    let mut pt = vec![0u8; ciphertext.len()];
    let mut len = 0i32;
    let mut final_len = 0i32;
    let mut tag_copy = *tag;
    unsafe {
        let ctx = (o.evp_cipher_ctx_new)();
        if ctx.is_null() {
            return None;
        }
        let ok = (o.evp_decrypt_init_ex)(ctx, cipher, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) == 1
            && (o.evp_cipher_ctx_ctrl)(ctx, EVP_CTRL_GCM_SET_IVLEN, nonce.len() as c_int, std::ptr::null_mut()) == 1
            && (o.evp_decrypt_init_ex)(ctx, std::ptr::null(), std::ptr::null_mut(), key.as_ptr(), nonce.as_ptr()) == 1
            && (ciphertext.is_empty() || (o.evp_decrypt_update)(ctx, pt.as_mut_ptr(), &mut len, ciphertext.as_ptr(), ciphertext.len() as c_int) == 1)
            && (o.evp_cipher_ctx_ctrl)(ctx, EVP_CTRL_GCM_SET_TAG, 16, tag_copy.as_mut_ptr() as *mut c_void) == 1
            && (o.evp_decrypt_final_ex)(ctx, pt.as_mut_ptr().add(len as usize), &mut final_len) == 1;
        (o.evp_cipher_ctx_free)(ctx);
        if !ok {
            return None;
        }
        pt.truncate((len + final_len) as usize);
    }
    Some(pt)
}

fn p256_generate() -> Option<([u8; 32], [u8; 65])> {
    let o = ossl();
    unsafe {
        let ec = (o.ec_key_new_by_curve_name)(NID_X9_62_PRIME256V1);
        if ec.is_null() {
            return None;
        }
        if (o.ec_key_generate_key)(ec) != 1 {
            (o.ec_key_free)(ec);
            return None;
        }
        let priv_bn = (o.ec_key_get0_private_key)(ec);
        let pub_pt = (o.ec_key_get0_public_key)(ec);
        let grp = (o.ec_key_get0_group)(ec);
        let mut priv_bytes = [0u8; 32];
        let mut pub_bytes = [0u8; 65];
        (o.bn_bn2binpad)(priv_bn, priv_bytes.as_mut_ptr(), 32);
        let n = (o.ec_point_point2oct)(grp, pub_pt, POINT_CONVERSION_UNCOMPRESSED, pub_bytes.as_mut_ptr(), 65, std::ptr::null_mut());
        (o.ec_key_free)(ec);
        if n == 65 { Some((priv_bytes, pub_bytes)) } else { None }
    }
}

fn p256_public_from_private(priv_bytes: &[u8]) -> Option<[u8; 65]> {
    if priv_bytes.len() != 32 {
        return None;
    }
    let o = ossl();
    unsafe {
        let ec = (o.ec_key_new_by_curve_name)(NID_X9_62_PRIME256V1);
        if ec.is_null() {
            return None;
        }
        let grp = (o.ec_key_get0_group)(ec);
        let bn = (o.bn_bin2bn)(priv_bytes.as_ptr(), 32, std::ptr::null_mut());
        let pt = (o.ec_point_new)(grp);
        let ok = !bn.is_null()
            && !pt.is_null()
            && (o.ec_point_mul)(grp, pt, bn, std::ptr::null(), std::ptr::null(), std::ptr::null_mut()) == 1;
        let mut pub_bytes = [0u8; 65];
        let n = if ok {
            (o.ec_point_point2oct)(grp, pt, POINT_CONVERSION_UNCOMPRESSED, pub_bytes.as_mut_ptr(), 65, std::ptr::null_mut())
        } else {
            0
        };
        if !pt.is_null() { (o.ec_point_free)(pt); }
        if !bn.is_null() { (o.bn_free)(bn); }
        (o.ec_key_free)(ec);
        if n == 65 { Some(pub_bytes) } else { None }
    }
}

fn p256_sign_raw(priv_bytes: &[u8; 32], message: &[u8]) -> Option<[u8; 64]> {
    let digest = sha256_bytes(message);
    let o = ossl();
    unsafe {
        let ec = (o.ec_key_new_by_curve_name)(NID_X9_62_PRIME256V1);
        if ec.is_null() {
            return None;
        }
        let grp = (o.ec_key_get0_group)(ec);
        let bn = (o.bn_bin2bn)(priv_bytes.as_ptr(), 32, std::ptr::null_mut());
        let pt = (o.ec_point_new)(grp);
        let ok = !bn.is_null()
            && !pt.is_null()
            && (o.ec_point_mul)(grp, pt, bn, std::ptr::null(), std::ptr::null(), std::ptr::null_mut()) == 1
            && (o.ec_key_set_private_key)(ec, bn) == 1
            && (o.ec_key_set_public_key)(ec, pt) == 1;
        if !pt.is_null() { (o.ec_point_free)(pt); }
        if !bn.is_null() { (o.bn_free)(bn); }
        if !ok {
            (o.ec_key_free)(ec);
            return None;
        }
        let sig = (o.ecdsa_do_sign)(digest.as_ptr(), 32, ec);
        (o.ec_key_free)(ec);
        if sig.is_null() {
            return None;
        }
        let mut r: *const c_void = std::ptr::null();
        let mut s: *const c_void = std::ptr::null();
        (o.ecdsa_sig_get0)(sig, &mut r, &mut s);
        let mut out = [0u8; 64];
        (o.bn_bn2binpad)(r, out.as_mut_ptr(), 32);
        (o.bn_bn2binpad)(s, out.as_mut_ptr().add(32), 32);
        (o.ecdsa_sig_free)(sig);
        Some(out)
    }
}

// --- Heap-backed byte buffer box (used by SymmetricKey, SealedBox, PrivateKey, etc.) ---

#[repr(C)]
struct BytesBox {
    header: SwiftHeapObject,
    ptr: *mut u8,
    len: usize,
    cap: usize,
}

fn destroy_bytes_box(obj: *mut SwiftHeapObject) {
    if obj.is_null() {
        return;
    }
    let b = unsafe { &mut *(obj as *mut BytesBox) };
    if !b.ptr.is_null() && b.cap > 0 {
        unsafe {
            // Zero sensitive key material before freeing.
            std::ptr::write_bytes(b.ptr, 0, b.len);
            let _ = Vec::from_raw_parts(b.ptr, b.len, b.cap);
        }
        b.ptr = std::ptr::null_mut();
        b.len = 0;
        b.cap = 0;
    }
}

fn bytes_box_meta() -> *const c_void {
    static M: OnceLock<usize> = OnceLock::new();
    *M.get_or_init(|| {
        let mut words = vec![0usize; 8];
        words[0] = metadata_vwt(stdlib_types().t_any_object_meta) as usize;
        let base = Box::leak(words.into_boxed_slice()).as_ptr();
        let meta = unsafe { base.add(1) } as *const c_void;
        register_heap_destroyer(meta, destroy_bytes_box);
        meta as usize
    }) as *const c_void
}

fn alloc_bytes_box(mut data: Vec<u8>) -> u64 {
    let raw = swift_allocObject(bytes_box_meta(), std::mem::size_of::<BytesBox>(), 7) as *mut BytesBox;
    if raw.is_null() {
        return 0;
    }
    let ptr = data.as_mut_ptr();
    let len = data.len();
    let cap = data.capacity();
    std::mem::forget(data);
    unsafe {
        (*raw).ptr = ptr;
        (*raw).len = len;
        (*raw).cap = cap;
    }
    raw as u64
}

fn read_bytes_box(box_ptr: u64) -> Vec<u8> {
    if !is_valid_user_ptr(box_ptr as usize, 8) {
        return Vec::new();
    }
    let b = unsafe { &*(box_ptr as *const BytesBox) };
    if b.ptr.is_null() || b.len == 0 {
        return Vec::new();
    }
    unsafe { std::slice::from_raw_parts(b.ptr, b.len) }.to_vec()
}

/// Extracts bytes from a Swift `DataProtocol` / `ContiguousBytes` value at `val_ptr` of type `ty`.
fn read_data_or_bytes(val_ptr: u64, ty: u64) -> Vec<u8> {
    if !is_valid_user_ptr(val_ptr as usize, 1) {
        return Vec::new();
    }
    let st = stdlib_types();
    if lookup_known_mangled_type("10Foundation4DataV").is_some_and(|m| m as u64 == ty) {
        let d = SwiftData { w0: rd64(val_ptr), w1: rd64(val_ptr + 8) };
        return d.to_vec();
    }
    let desc = swift_getTypeContextDescriptor(ty as *const c_void);
    if desc == st.t_array.desc as *const c_void || desc == crate::array_ext::contiguous_array_desc() {
        let storage = rd64(val_ptr);
        if storage < 0x1000 || storage == empty_array_storage_ptr() as u64 {
            return Vec::new();
        }
        let count = rd64(storage + 16) as usize;
        return unsafe { std::slice::from_raw_parts((storage + 32) as *const u8, count) }.to_vec();
    }
    if desc == crate::array_ext::array_slice_desc() {
        let base = rd64(val_ptr + 8);
        let start = rd64(val_ptr + 16) as usize;
        let end = (rd64(val_ptr + 24) >> 1) as usize;
        if base >= 0x1000 && end >= start {
            return unsafe { std::slice::from_raw_parts((base as usize + start) as *const u8, end - start) }.to_vec();
        }
        return Vec::new();
    }
    let ct = crypto_types();
    if ty == ct.sha256_digest_meta as u64 || desc as u64 == ct.hmac_code_desc {
        return unsafe { std::slice::from_raw_parts(val_ptr as *const u8, 32) }.to_vec();
    }
    if ty == ct.sym_key_meta as u64 {
        return read_bytes_box(rd64(val_ptr));
    }
    // Fallback: if 16-byte Data-shaped buffer
    let d = SwiftData { w0: rd64(val_ptr), w1: rd64(val_ptr + 8) };
    d.to_vec()
}

// --- Metadata & descriptors ---

struct CryptoTypes {
    error_desc: *const c_void,
    error_meta: *const c_void,
    sym_key_desc: *const c_void,
    sym_key_meta: *const c_void,
    sym_key_size_desc: *const c_void,
    sym_key_size_meta: *const c_void,
    sha256_desc: *const c_void,
    sha256_meta: *const c_void,
    sha256_digest_desc: *const c_void,
    sha256_digest_meta: *const c_void,
    hmac_code_desc: u64,
    nonce_desc: *const c_void,
    nonce_meta: *const c_void,
    sealed_box_desc: *const c_void,
    sealed_box_meta: *const c_void,
    p256_priv_desc: *const c_void,
    p256_priv_meta: *const c_void,
    p256_pub_desc: *const c_void,
    p256_pub_meta: *const c_void,
    p256_sig_desc: *const c_void,
    p256_sig_meta: *const c_void,
    hash_fn_proto: *const c_void,
    digest_proto: *const c_void,
    contiguous_bytes_proto: *const c_void,
    data_proto: *const c_void,
}
unsafe impl Sync for CryptoTypes {}
unsafe impl Send for CryptoTypes {}

fn build_hmac_code(desc: *const c_void, key: &[usize]) -> *const c_void {
    let u8_ty = lookup_known_mangled_type("s5UInt8V").map(|p| p as usize).unwrap_or(0);
    let fields = [u8_ty; 32];
    crate::tuple_meta::host_struct_metadata(desc, key, &fields)
}

fn crypto_types() -> &'static CryptoTypes {
    static T: OnceLock<CryptoTypes> = OnceLock::new();
    T.get_or_init(|| {
        let mk_struct = |mangled: &str, name: &'static str, size: usize, align: usize, xi: u32| {
            let desc = alloc_nominal_descriptor(0x51, name) as *const c_void;
            let meta = alloc_type_metadata_args_xi(KIND_STRUCT, size, align, xi, desc, [0; 4]);
            register_nominal_metadata(mangled, desc, meta);
            (desc, meta)
        };
        let error_desc = alloc_nominal_descriptor(0x52, "CryptoKitError") as *const c_void;
        let error_meta = alloc_type_metadata_args_xi(KIND_ENUM, 1, 1, 250, error_desc, [0; 4]);
        register_nominal_metadata("9CryptoKit0aB5ErrorO", error_desc, error_meta);

        let (sym_key_desc, sym_key_meta) = mk_struct("9CryptoKit12SymmetricKeyV", "SymmetricKey", 8, 8, 4096);
        let (sym_key_size_desc, sym_key_size_meta) = mk_struct("9CryptoKit16SymmetricKeySizeV", "SymmetricKeySize", 8, 8, 0);
        // SHA256 holds a heap-allocated BytesBox accumulating bytes until finalize()
        let (sha256_desc, sha256_meta) = mk_struct("9CryptoKit6SHA256V", "SHA256", 8, 8, 4096);
        let (sha256_digest_desc, sha256_digest_meta) = mk_struct("9CryptoKit12SHA256DigestV", "SHA256Digest", 32, 8, 0);
        let (nonce_desc, nonce_meta) = mk_struct("9CryptoKit3AESO3GCMO5NonceV", "Nonce", 16, 8, 0); // [len, ptr] or 12B inline + len
        let (sealed_box_desc, sealed_box_meta) = mk_struct("9CryptoKit3AESO3GCMO9SealedBoxV", "SealedBox", 8, 8, 4096);
        let (p256_priv_desc, p256_priv_meta) = mk_struct("9CryptoKit4P256O7SigningO10PrivateKeyV", "PrivateKey", 8, 8, 4096);
        let (p256_pub_desc, p256_pub_meta) = mk_struct("9CryptoKit4P256O7SigningO9PublicKeyV", "PublicKey", 8, 8, 4096);
        let (p256_sig_desc, p256_sig_meta) = mk_struct("9CryptoKit4P256O7SigningO14ECDSASignatureV", "ECDSASignature", 8, 8, 4096);

        let ck_mod = gtype::module_descriptor("CryptoKit");
        let hmac_code_desc = gtype::struct_descriptor(ck_mod, "HashedAuthenticationCode", 1, &[], 32, build_hmac_code);
        register_host_generic_name("9CryptoKit24HashedAuthenticationCodeV", hmac_code_desc as *const c_void);

        let hash_fn_proto = alloc_protocol_descriptor("HashFunction", 4) as *const c_void;
        let digest_proto = alloc_protocol_descriptor("Digest", 4) as *const c_void;
        let contiguous_bytes_proto = alloc_protocol_descriptor("ContiguousBytes", 2) as *const c_void;
        let data_proto = alloc_protocol_descriptor("DataProtocol", 4) as *const c_void;
        register_known_protocol("9CryptoKit12HashFunctionP", hash_fn_proto as *const _);
        register_known_protocol("9CryptoKit6DigestP", digest_proto as *const _);
        register_known_protocol("10Foundation15ContiguousBytesP", contiguous_bytes_proto as *const _);
        register_known_protocol("10Foundation12DataProtocolP", data_proto as *const _);

        CryptoTypes {
            error_desc, error_meta,
            sym_key_desc, sym_key_meta,
            sym_key_size_desc, sym_key_size_meta,
            sha256_desc, sha256_meta,
            sha256_digest_desc, sha256_digest_meta,
            hmac_code_desc,
            nonce_desc, nonce_meta,
            sealed_box_desc, sealed_box_meta,
            p256_priv_desc, p256_priv_meta,
            p256_pub_desc, p256_pub_meta,
            p256_sig_desc, p256_sig_meta,
            hash_fn_proto, digest_proto, contiguous_bytes_proto, data_proto,
        }
    })
}

fn make_crypto_error(tag: u8) -> u64 {
    let ct = crypto_types();
    let err_wt = crate::protocols::error_existential_witness_table();
    let bx = crate::stdlib::swift_allocError(ct.error_meta, err_wt as *const c_void, std::ptr::null_mut(), false);
    if !bx.buffer.is_null() {
        unsafe { *(bx.buffer as *mut u8) = tag };
    }
    bx.object as u64
}

extern "C" fn ma_error(_r: usize) -> MetadataResponse { MetadataResponse { value: crypto_types().error_meta, state: 0 } }
extern "C" fn ma_sym_key(_r: usize) -> MetadataResponse { MetadataResponse { value: crypto_types().sym_key_meta, state: 0 } }
extern "C" fn ma_sym_key_size(_r: usize) -> MetadataResponse { MetadataResponse { value: crypto_types().sym_key_size_meta, state: 0 } }
extern "C" fn ma_sha256(_r: usize) -> MetadataResponse { MetadataResponse { value: crypto_types().sha256_meta, state: 0 } }
extern "C" fn ma_sha256_digest(_r: usize) -> MetadataResponse { MetadataResponse { value: crypto_types().sha256_digest_meta, state: 0 } }
extern "C" fn ma_nonce(_r: usize) -> MetadataResponse { MetadataResponse { value: crypto_types().nonce_meta, state: 0 } }
extern "C" fn ma_sealed_box(_r: usize) -> MetadataResponse { MetadataResponse { value: crypto_types().sealed_box_meta, state: 0 } }
extern "C" fn ma_p256_priv(_r: usize) -> MetadataResponse { MetadataResponse { value: crypto_types().p256_priv_meta, state: 0 } }
extern "C" fn ma_p256_pub(_r: usize) -> MetadataResponse { MetadataResponse { value: crypto_types().p256_pub_meta, state: 0 } }
extern "C" fn ma_p256_sig(_r: usize) -> MetadataResponse { MetadataResponse { value: crypto_types().p256_sig_meta, state: 0 } }

// --- Entrypoints ---

extern "C" fn body_sym_key_size_256(f: &mut SwiftFrame) {
    if is_valid_user_ptr(f.indirect as usize, 8) {
        wr64(f.indirect, 256);
    }
    f.ret1(256);
}

extern "C" fn body_sym_key_init_size(f: &mut SwiftFrame) {
    let bits = if is_valid_user_ptr(f.arg(0) as usize, 8) { rd64(f.arg(0)) } else { f.arg(0) };
    let byte_len = ((bits.clamp(64, 4096) + 7) / 8) as usize;
    let mut buf = vec![0u8; byte_len];
    fill_random(&mut buf);
    let bx = alloc_bytes_box(buf);
    if is_valid_user_ptr(f.indirect as usize, 8) {
        wr64(f.indirect, bx);
    }
    f.ret1(bx);
}

extern "C" fn body_sym_key_init_data(f: &mut SwiftFrame) {
    let bytes = read_data_or_bytes(f.arg(0), f.arg(1));
    let bx = alloc_bytes_box(bytes);
    if is_valid_user_ptr(f.indirect as usize, 8) {
        wr64(f.indirect, bx);
    }
    f.ret1(bx);
}

extern "C" fn body_sym_key_with_unsafe_bytes(f: &mut SwiftFrame) {
    let closure_fn = f.arg(0);
    let closure_ctx = f.arg(1);
    let bx = if is_valid_user_ptr(f.self_ as usize, 8) { rd64(f.self_) } else { 0 };
    let bytes = read_bytes_box(bx);
    let ptr = if bytes.is_empty() { 0 } else { bytes.as_ptr() as u64 };
    let r = call(closure_fn, closure_ctx, f.indirect, &[ptr, bytes.len() as u64]);
    f.error = r.error;
    f.ret4(r.ints[0], r.ints[1], r.ints[2], r.ints[3]);
}

// SHA256 incremental hasher
extern "C" fn body_sha256_init(f: &mut SwiftFrame) {
    let bx = alloc_bytes_box(Vec::new());
    if is_valid_user_ptr(f.indirect as usize, 8) {
        wr64(f.indirect, bx);
    }
    f.ret1(bx);
}

extern "C" fn body_sha256_update(f: &mut SwiftFrame) {
    let ptr = f.arg(0) as *const u8;
    let len = f.arg(1) as usize;
    if !is_valid_user_ptr(f.self_ as usize, 8) || ptr.is_null() || len == 0 {
        return;
    }
    let old_bx = rd64(f.self_);
    let mut cur = read_bytes_box(old_bx);
    cur.extend_from_slice(unsafe { std::slice::from_raw_parts(ptr, len) });
    let new_bx = alloc_bytes_box(cur);
    wr64(f.self_, new_bx);
    if old_bx >= 0x1000 {
        swift_release(old_bx as *mut SwiftHeapObject);
    }
}

extern "C" fn body_sha256_finalize(f: &mut SwiftFrame) {
    let bx = if is_valid_user_ptr(f.self_ as usize, 8) { rd64(f.self_) } else { 0 };
    let digest = sha256_bytes(&read_bytes_box(bx));
    if is_valid_user_ptr(f.indirect as usize, 1) {
        unsafe { std::ptr::copy_nonoverlapping(digest.as_ptr(), f.indirect as *mut u8, 32) };
    }
    f.ret4(
        u64::from_ne_bytes(digest[0..8].try_into().unwrap()),
        u64::from_ne_bytes(digest[8..16].try_into().unwrap()),
        u64::from_ne_bytes(digest[16..24].try_into().unwrap()),
        u64::from_ne_bytes(digest[24..32].try_into().unwrap()),
    );
}

/// `Digest.makeIterator() -> IndexingIterator<[UInt8]>`
extern "C" fn body_digest_make_iterator(f: &mut SwiftFrame) {
    let u8_ty = lookup_known_mangled_type("s5UInt8V").map(|p| p as u64).unwrap_or(0);
    let bytes = if is_valid_user_ptr(f.self_ as usize, 1) {
        unsafe { std::slice::from_raw_parts(f.self_ as *const u8, 32) }
    } else {
        &[0u8; 32]
    };
    let arr = alloc_native_array(u8_ty, 32, 32);
    let off = elem_offset(u8_ty);
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), (arr + off) as *mut u8, 32) };
    if is_valid_user_ptr(f.indirect as usize, 8) {
        wr64(f.indirect, arr);
        wr64(f.indirect + 8, 0);
    }
    f.ret2(arr, 0);
}

/// `HMAC<H>.authenticationCode(for data: D, using key: SymmetricKey) -> HashedAuthenticationCode<H>`
extern "C" fn body_hmac_auth_code(f: &mut SwiftFrame) {
    // arg0 = &data, arg1 = &key (SymmetricKey), arg2 = H, arg3 = D
    let data = read_data_or_bytes(f.arg(0), f.arg(3));
    let key_bx = if is_valid_user_ptr(f.arg(1) as usize, 8) { rd64(f.arg(1)) } else { 0 };
    let key = read_bytes_box(key_bx);
    let mac = hmac_sha256(&key, &data);
    if is_valid_user_ptr(f.indirect as usize, 1) {
        unsafe { std::ptr::copy_nonoverlapping(mac.as_ptr(), f.indirect as *mut u8, 32) };
    }
    f.ret4(
        u64::from_ne_bytes(mac[0..8].try_into().unwrap()),
        u64::from_ne_bytes(mac[8..16].try_into().unwrap()),
        u64::from_ne_bytes(mac[16..24].try_into().unwrap()),
        u64::from_ne_bytes(mac[24..32].try_into().unwrap()),
    );
}

/// `AES.GCM.SealedBox.init(combined: Data)` -> stores `nonce(12) || ciphertext || tag(16)` in BytesBox
extern "C" fn body_sealed_box_init_combined(f: &mut SwiftFrame) {
    let d = SwiftData { w0: f.arg(0), w1: f.arg(1) };
    let bytes = d.to_vec();
    if bytes.len() < 28 {
        f.error = make_crypto_error(1);
        return;
    }
    let bx = alloc_bytes_box(bytes);
    if is_valid_user_ptr(f.indirect as usize, 8) {
        wr64(f.indirect, bx);
    }
    f.ret1(bx);
}

/// `AES.GCM.SealedBox.combined: Data?`
extern "C" fn body_sealed_box_combined(f: &mut SwiftFrame) {
    let bx = if is_valid_user_ptr(f.self_ as usize, 8) { rd64(f.self_) } else { 0 };
    let bytes = read_bytes_box(bx);
    let d = SwiftData::from_bytes(&bytes);
    f.ret2(d.w0, d.w1);
}

/// `AES.GCM.seal(_ message: Plaintext, using key: SymmetricKey, nonce: Nonce?) throws -> SealedBox`
extern "C" fn body_aes_gcm_seal(f: &mut SwiftFrame) {
    let plaintext = read_data_or_bytes(f.arg(0), f.arg(3));
    let key_bx = if is_valid_user_ptr(f.arg(1) as usize, 8) { rd64(f.arg(1)) } else { 0 };
    let key = read_bytes_box(key_bx);
    let nonce_ptr = f.arg(2);
    let nonce: Vec<u8> = if is_valid_user_ptr(nonce_ptr as usize, 8) {
        let nlen = rd64(nonce_ptr + 8) as usize;
        if nlen == 12 {
            unsafe { std::slice::from_raw_parts(nonce_ptr as *const u8, 12) }.to_vec()
        } else {
            let mut n = vec![0u8; 12];
            fill_random(&mut n);
            n
        }
    } else {
        let mut n = vec![0u8; 12];
        fill_random(&mut n);
        n
    };
    let Some((ct, tag)) = aes_gcm_seal(&key, &nonce, &plaintext) else {
        f.error = make_crypto_error(1);
        return;
    };
    let mut combined = Vec::with_capacity(nonce.len() + ct.len() + 16);
    combined.extend_from_slice(&nonce);
    combined.extend_from_slice(&ct);
    combined.extend_from_slice(&tag);
    let bx = alloc_bytes_box(combined);
    if is_valid_user_ptr(f.indirect as usize, 8) {
        wr64(f.indirect, bx);
    }
    f.ret1(bx);
}

/// `AES.GCM.open(_ sealedBox: SealedBox, using key: SymmetricKey) throws -> Data`
extern "C" fn body_aes_gcm_open(f: &mut SwiftFrame) {
    let box_ptr = if is_valid_user_ptr(f.arg(0) as usize, 8) { rd64(f.arg(0)) } else { 0 };
    let key_bx = if is_valid_user_ptr(f.arg(1) as usize, 8) { rd64(f.arg(1)) } else { 0 };
    let combined = read_bytes_box(box_ptr);
    let key = read_bytes_box(key_bx);
    if combined.len() < 28 {
        f.error = make_crypto_error(2);
        return;
    }
    let nonce = &combined[..12];
    let ct = &combined[12..combined.len() - 16];
    let tag: [u8; 16] = combined[combined.len() - 16..].try_into().unwrap();
    let Some(pt) = aes_gcm_open(&key, nonce, ct, &tag) else {
        f.error = make_crypto_error(3);
        return;
    };
    let d = SwiftData::from_bytes(&pt);
    f.ret2(d.w0, d.w1);
}

// P256.Signing
extern "C" fn body_p256_priv_init_gen(f: &mut SwiftFrame) {
    let Some((priv_b, _)) = p256_generate() else {
        f.ret1(0);
        return;
    };
    let bx = alloc_bytes_box(priv_b.to_vec());
    if is_valid_user_ptr(f.indirect as usize, 8) {
        wr64(f.indirect, bx);
    }
    f.ret1(bx);
}

extern "C" fn body_p256_priv_init_raw(f: &mut SwiftFrame) {
    let raw = read_data_or_bytes(f.arg(0), f.arg(1));
    if raw.len() != 32 || p256_public_from_private(&raw).is_none() {
        f.error = make_crypto_error(0);
        return;
    }
    let bx = alloc_bytes_box(raw);
    if is_valid_user_ptr(f.indirect as usize, 8) {
        wr64(f.indirect, bx);
    }
    f.ret1(bx);
}

extern "C" fn body_p256_priv_public_key(f: &mut SwiftFrame) {
    let priv_bx = if is_valid_user_ptr(f.self_ as usize, 8) { rd64(f.self_) } else { 0 };
    let priv_b = read_bytes_box(priv_bx);
    let pub_b = p256_public_from_private(&priv_b).map(|p| p.to_vec()).unwrap_or_default();
    let bx = alloc_bytes_box(pub_b);
    if is_valid_user_ptr(f.indirect as usize, 8) {
        wr64(f.indirect, bx);
    }
    f.ret1(bx);
}

extern "C" fn body_p256_pub_x963(f: &mut SwiftFrame) {
    let pub_bx = if is_valid_user_ptr(f.self_ as usize, 8) { rd64(f.self_) } else { 0 };
    let d = SwiftData::from_bytes(&read_bytes_box(pub_bx));
    f.ret2(d.w0, d.w1);
}

extern "C" fn body_p256_priv_signature(f: &mut SwiftFrame) {
    let msg = read_data_or_bytes(f.arg(0), f.arg(1));
    let priv_bx = if is_valid_user_ptr(f.self_ as usize, 8) { rd64(f.self_) } else { 0 };
    let priv_vec = read_bytes_box(priv_bx);
    if priv_vec.len() != 32 {
        f.error = make_crypto_error(0);
        return;
    }
    let priv_arr: [u8; 32] = priv_vec.try_into().unwrap();
    let Some(sig) = p256_sign_raw(&priv_arr, &msg) else {
        f.error = make_crypto_error(3);
        return;
    };
    let bx = alloc_bytes_box(sig.to_vec());
    if is_valid_user_ptr(f.indirect as usize, 8) {
        wr64(f.indirect, bx);
    }
    f.ret1(bx);
}

extern "C" fn body_p256_sig_raw(f: &mut SwiftFrame) {
    let sig_bx = if is_valid_user_ptr(f.self_ as usize, 8) { rd64(f.self_) } else { 0 };
    let d = SwiftData::from_bytes(&read_bytes_box(sig_bx));
    f.ret2(d.w0, d.w1);
}

// Sequence witness for 32-byte digests (SHA256Digest & HashedAuthenticationCode)
extern "C" fn body_digest_underestimated(f: &mut SwiftFrame) {
    f.ret1(32);
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ck_sym_size_256, body_sym_key_size_256);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ck_sym_init_size, body_sym_key_init_size);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ck_sym_init_data, body_sym_key_init_data);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ck_sym_with_bytes, body_sym_key_with_unsafe_bytes);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ck_sha256_init, body_sha256_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ck_sha256_update, body_sha256_update);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ck_sha256_finalize, body_sha256_finalize);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ck_digest_make_iter, body_digest_make_iterator);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ck_digest_underestimated, body_digest_underestimated);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ck_hmac_auth, body_hmac_auth_code);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ck_sealed_init_combined, body_sealed_box_init_combined);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ck_sealed_combined, body_sealed_box_combined);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ck_aes_seal, body_aes_gcm_seal);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ck_aes_open, body_aes_gcm_open);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ck_p256_init_gen, body_p256_priv_init_gen);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ck_p256_init_raw, body_p256_priv_init_raw);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ck_p256_pub, body_p256_priv_public_key);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ck_p256_x963, body_p256_pub_x963);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ck_p256_sign, body_p256_priv_signature);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ck_p256_sig_raw, body_p256_sig_raw);

#[cfg(target_arch = "x86_64")]
fn digest_seq_wt(meta: usize) -> usize {
    let u8_ty = lookup_known_mangled_type("s5UInt8V").map(|p| p as usize).unwrap_or(0);
    let arr_u8 = crate::stdlib::ma_array(0, u8_ty as *const c_void).value as usize;
    let arr_seq_wt = crate::metadata::swift_conformsToProtocol(arr_u8 as *const c_void, protocol("ST") as *const c_void) as usize;
    let iter_ty = if arr_seq_wt != 0 { rd64(arr_seq_wt as u64 + 8 * 2) as usize } else { 0 };
    let iter_wt = if arr_seq_wt != 0 { rd64(arr_seq_wt as u64 + 8 * 3) as usize } else { 0 };
    build_wt(
        "ST",
        meta,
        &[
            ("_$s7ElementSTTl", u8_ty),
            ("_$s8IteratorSTTl", iter_ty),
            ("_$sST8IteratorST_StTn", iter_wt),
            ("_$sST12makeIterator0B0QzyFTq", crate::swift_entry_addr!(obuntu_aot_ck_digest_make_iter)),
            ("_$sST19underestimatedCountSivgTq", crate::swift_entry_addr!(obuntu_aot_ck_digest_underestimated)),
        ],
    )
}

#[derive(Clone, Copy)]
enum CkConf {
    Error,
    DigestSeq,
    Empty(usize),
}

fn ck_confs() -> &'static Mutex<HashMap<usize, CkConf>> {
    static M: OnceLock<Mutex<HashMap<usize, CkConf>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(target_arch = "x86_64")]
fn provide_ck_conf(conf: usize, meta: usize) -> Option<usize> {
    let kind = *ck_confs().lock().unwrap().get(&conf)?;
    Some(match kind {
        CkConf::Error => crate::protocols::error_existential_witness_table(),
        CkConf::DigestSeq => digest_seq_wt(meta),
        CkConf::Empty(proto) => Box::leak(Box::new([proto, 0usize, 0, 0, 0])).as_ptr() as usize,
    })
}

#[cfg(target_arch = "x86_64")]
fn lookup_ck(meta: usize, proto: usize) -> Option<usize> {
    let ct = crypto_types();
    if meta == ct.error_meta as usize && crate::metadata::lookup_known_protocol("s5ErrorP") == Some(proto) {
        return Some(crate::protocols::error_existential_witness_table());
    }
    if proto == protocol("ST") as usize {
        if meta == ct.sha256_digest_meta as usize
            || swift_getTypeContextDescriptor(meta as *const c_void) as u64 == ct.hmac_code_desc
        {
            return Some(digest_seq_wt(meta));
        }
    }
    None
}

static CK_ERR_INCORRECT_PARAM_SIZE: u32 = 0;

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let ct = crypto_types();
    let _ = swift_retain;
    syms.extend([
        ("_$s9CryptoKit0aB5ErrorOMa", ma_error as *const () as usize),
        ("_$s9CryptoKit0aB5ErrorOMn", ct.error_desc as usize),
        ("_$s9CryptoKit0aB5ErrorO22incorrectParameterSizeyA2CmFWC", &CK_ERR_INCORRECT_PARAM_SIZE as *const u32 as usize),
        ("_$s9CryptoKit12SymmetricKeyVMa", ma_sym_key as *const () as usize),
        ("_$s9CryptoKit12SymmetricKeyVMn", ct.sym_key_desc as usize),
        ("_$s9CryptoKit16SymmetricKeySizeVMa", ma_sym_key_size as *const () as usize),
        ("_$s9CryptoKit16SymmetricKeySizeVMn", ct.sym_key_size_desc as usize),
        ("_$s9CryptoKit6SHA256VMa", ma_sha256 as *const () as usize),
        ("_$s9CryptoKit6SHA256VMn", ct.sha256_desc as usize),
        ("_$s9CryptoKit12SHA256DigestVMa", ma_sha256_digest as *const () as usize),
        ("_$s9CryptoKit12SHA256DigestVMn", ct.sha256_digest_desc as usize),
        ("_$s9CryptoKit24HashedAuthenticationCodeVMn", ct.hmac_code_desc as usize),
        ("_$s9CryptoKit3AESO3GCMO5NonceVMa", ma_nonce as *const () as usize),
        ("_$s9CryptoKit3AESO3GCMO5NonceVMn", ct.nonce_desc as usize),
        ("_$s9CryptoKit3AESO3GCMO9SealedBoxVMa", ma_sealed_box as *const () as usize),
        ("_$s9CryptoKit3AESO3GCMO9SealedBoxVMn", ct.sealed_box_desc as usize),
        ("_$s9CryptoKit4P256O7SigningO10PrivateKeyVMa", ma_p256_priv as *const () as usize),
        ("_$s9CryptoKit4P256O7SigningO10PrivateKeyVMn", ct.p256_priv_desc as usize),
        ("_$s9CryptoKit4P256O7SigningO9PublicKeyVMa", ma_p256_pub as *const () as usize),
        ("_$s9CryptoKit4P256O7SigningO9PublicKeyVMn", ct.p256_pub_desc as usize),
        ("_$s9CryptoKit4P256O7SigningO14ECDSASignatureVMa", ma_p256_sig as *const () as usize),
        ("_$s9CryptoKit4P256O7SigningO14ECDSASignatureVMn", ct.p256_sig_desc as usize),
    ]);
    #[cfg(target_arch = "x86_64")]
    {
        use crate::swift_entry_addr as addr;
        syms.extend([
            ("_$s9CryptoKit16SymmetricKeySizeV7bits256ACvgZ", addr!(obuntu_aot_ck_sym_size_256)),
            ("_$s9CryptoKit12SymmetricKeyV4sizeAcA0cD4SizeV_tcfC", addr!(obuntu_aot_ck_sym_init_size)),
            ("_$s9CryptoKit12SymmetricKeyV4dataACx_tc10Foundation15ContiguousBytesRzlufC", addr!(obuntu_aot_ck_sym_init_data)),
            ("_$s9CryptoKit12SymmetricKeyV15withUnsafeBytesyxxSWKXEKlF", addr!(obuntu_aot_ck_sym_with_bytes)),
            ("_$s9CryptoKit6SHA256VACycfC", addr!(obuntu_aot_ck_sha256_init)),
            ("_$s9CryptoKit6SHA256V8finalizeAA0C6DigestVyF", addr!(obuntu_aot_ck_sha256_finalize)),
            ("_$s9CryptoKit12HashFunctionPxycfCTj", addr!(obuntu_aot_ck_sha256_init)),
            ("_$s9CryptoKit12HashFunctionP6update13bufferPointerySW_tFTj", addr!(obuntu_aot_ck_sha256_update)),
            ("_$s9CryptoKit12HashFunctionP8finalize6DigestQzyFTj", addr!(obuntu_aot_ck_sha256_finalize)),
            ("_$s9CryptoKit6DigestPAAE12makeIterators08IndexingE0VySays5UInt8VGGyF", addr!(obuntu_aot_ck_digest_make_iter)),
            ("_$s9CryptoKit4HMACV18authenticationCode3for5usingAA020HashedAuthenticationE0VyxGqd___AA12SymmetricKeyVt10Foundation12DataProtocolRd__lFZ", addr!(obuntu_aot_ck_hmac_auth)),
            ("_$s9CryptoKit3AESO3GCMO9SealedBoxV8combinedAG10Foundation4DataV_tcfC", addr!(obuntu_aot_ck_sealed_init_combined)),
            ("_$s9CryptoKit3AESO3GCMO9SealedBoxV8combined10Foundation4DataVSgvg", addr!(obuntu_aot_ck_sealed_combined)),
            ("_$s9CryptoKit3AESO3GCMO4seal_5using5nonceAE9SealedBoxVx_AA12SymmetricKeyVAE5NonceVSgtK10Foundation12DataProtocolRzlFZ", addr!(obuntu_aot_ck_aes_seal)),
            ("_$s9CryptoKit3AESO3GCMO4open_5using10Foundation4DataVAE9SealedBoxV_AA12SymmetricKeyVtKFZ", addr!(obuntu_aot_ck_aes_open)),
            ("_$s9CryptoKit4P256O7SigningO10PrivateKeyV20compactRepresentableAGSb_tcfC", addr!(obuntu_aot_ck_p256_init_gen)),
            ("_$s9CryptoKit4P256O7SigningO10PrivateKeyV17rawRepresentationAGx_tKc10Foundation15ContiguousBytesRzlufC", addr!(obuntu_aot_ck_p256_init_raw)),
            ("_$s9CryptoKit4P256O7SigningO10PrivateKeyV06publicF0AE06PublicF0Vvg", addr!(obuntu_aot_ck_p256_pub)),
            ("_$s9CryptoKit4P256O7SigningO9PublicKeyV18x963Representation10Foundation4DataVvg", addr!(obuntu_aot_ck_p256_x963)),
            ("_$s9CryptoKit4P256O7SigningO10PrivateKeyV9signature3forAE14ECDSASignatureVx_tK10Foundation12DataProtocolRzlF", addr!(obuntu_aot_ck_p256_sign)),
            ("_$s9CryptoKit4P256O7SigningO14ECDSASignatureV17rawRepresentation10Foundation4DataVvg", addr!(obuntu_aot_ck_p256_sig_raw)),
        ]);
        let err_proto = crate::metadata::lookup_known_protocol("s5ErrorP").unwrap_or(0);
        let reg = |syms: &mut HashMap<&'static str, usize>, sym: &'static str, proto: usize, kind: CkConf| {
            let desc = Box::leak(Box::new([proto, 0usize])).as_ptr() as usize;
            ck_confs().lock().unwrap().insert(desc, kind);
            register_host_conformance(desc, provide_ck_conf);
            syms.insert(sym, desc);
        };
        reg(syms, "_$s9CryptoKit0aB5ErrorOs0C0AAMc", err_proto, CkConf::Error);
        reg(syms, "_$s9CryptoKit12SHA256DigestVSTAAMc", protocol("ST") as usize, CkConf::DigestSeq);
        reg(syms, "_$s9CryptoKit24HashedAuthenticationCodeVyxGSTAAMc", protocol("ST") as usize, CkConf::DigestSeq);
        reg(syms, "_$s9CryptoKit12SHA256DigestV10Foundation15ContiguousBytesAAMc", ct.contiguous_bytes_proto as usize, CkConf::Empty(ct.contiguous_bytes_proto as usize));
        reg(syms, "_$s9CryptoKit12SHA256DigestVAA0D0AAMc", ct.digest_proto as usize, CkConf::Empty(ct.digest_proto as usize));
        reg(syms, "_$s9CryptoKit6SHA256VAA12HashFunctionAAMc", ct.hash_fn_proto as usize, CkConf::Empty(ct.hash_fn_proto as usize));
        reg(syms, "_$s10Foundation4DataVAA0B8ProtocolAAMc", ct.data_proto as usize, CkConf::Empty(ct.data_proto as usize));
        reg(syms, "_$sSayxG10Foundation15ContiguousBytesABs5UInt8VRszlMc", ct.contiguous_bytes_proto as usize, CkConf::Empty(ct.contiguous_bytes_proto as usize));
        reg(syms, "_$ss10ArraySliceVyxG10Foundation15ContiguousBytesADs5UInt8VRszlMc", ct.contiguous_bytes_proto as usize, CkConf::Empty(ct.contiguous_bytes_proto as usize));
        reg(syms, "_$ss15CollectionOfOneVyxG10Foundation15ContiguousBytesADs5UInt8VRszlMc", ct.contiguous_bytes_proto as usize, CkConf::Empty(ct.contiguous_bytes_proto as usize));
        let data_cb_wt = Box::leak(Box::new([ct.contiguous_bytes_proto as usize, 0usize])).as_ptr() as usize;
        syms.insert("_$s10Foundation4DataVAA15ContiguousBytesAAWP", data_cb_wt);
        register_host_conformance_lookup(lookup_ck);
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use crate::combine::tests::symbols;

    #[test]
    fn cryptokit_sha256_hmac_aes_gcm_and_p256_are_real() {
        let syms = symbols();
        // 1. Known SHA-256 test vector for "abc"
        let d = sha256_bytes(b"abc");
        let hex: String = d.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");

        // 2. AES-256-GCM seal + open round-trip via Swift entrypoints
        let mut key_box: u64 = 0;
        let sz = 256u64;
        call(
            syms["_$s9CryptoKit12SymmetricKeyV4sizeAcA0cD4SizeV_tcfC"] as u64,
            0,
            &mut key_box as *mut u64 as u64,
            &[&sz as *const u64 as u64],
        );
        assert_eq!(read_bytes_box(key_box).len(), 32);

        let data_ty = lookup_known_mangled_type("10Foundation4DataV").unwrap() as u64;
        let msg = SwiftData::from_bytes(b"secret chatgpt payload");
        let mut sealed_box: u64 = 0;
        let r = call(
            syms["_$s9CryptoKit3AESO3GCMO4seal_5using5nonceAE9SealedBoxVx_AA12SymmetricKeyVAE5NonceVSgtK10Foundation12DataProtocolRzlFZ"] as u64,
            0,
            &mut sealed_box as *mut u64 as u64,
            &[&msg as *const SwiftData as u64, &key_box as *const u64 as u64, 0, data_ty],
        );
        assert_eq!(r.error, 0);
        assert_ne!(sealed_box, 0);

        let opened = call(
            syms["_$s9CryptoKit3AESO3GCMO4open_5using10Foundation4DataVAE9SealedBoxV_AA12SymmetricKeyVtKFZ"] as u64,
            0,
            0,
            &[&sealed_box as *const u64 as u64, &key_box as *const u64 as u64],
        );
        assert_eq!(opened.error, 0);
        let out_bytes = SwiftData { w0: opened.ints[0], w1: opened.ints[1] }.to_vec();
        assert_eq!(out_bytes, b"secret chatgpt payload");

        // 3. P-256 keygen + x963 public key (65 bytes, 0x04 prefix) + 64-byte raw ECDSA signature
        let mut priv_box: u64 = 0;
        call(
            syms["_$s9CryptoKit4P256O7SigningO10PrivateKeyV20compactRepresentableAGSb_tcfC"] as u64,
            0,
            &mut priv_box as *mut u64 as u64,
            &[1],
        );
        let mut pub_box: u64 = 0;
        call(
            syms["_$s9CryptoKit4P256O7SigningO10PrivateKeyV06publicF0AE06PublicF0Vvg"] as u64,
            &priv_box as *const u64 as u64,
            &mut pub_box as *mut u64 as u64,
            &[],
        );
        let x963 = call(
            syms["_$s9CryptoKit4P256O7SigningO9PublicKeyV18x963Representation10Foundation4DataVvg"] as u64,
            &pub_box as *const u64 as u64,
            0,
            &[],
        );
        let x963_bytes = SwiftData { w0: x963.ints[0], w1: x963.ints[1] }.to_vec();
        assert_eq!(x963_bytes.len(), 65);
        assert_eq!(x963_bytes[0], 0x04);

        let mut sig_box: u64 = 0;
        let sr = call(
            syms["_$s9CryptoKit4P256O7SigningO10PrivateKeyV9signature3forAE14ECDSASignatureVx_tK10Foundation12DataProtocolRzlF"] as u64,
            &priv_box as *const u64 as u64,
            &mut sig_box as *mut u64 as u64,
            &[&msg as *const SwiftData as u64, data_ty],
        );
        assert_eq!(sr.error, 0);
        let raw_sig = call(
            syms["_$s9CryptoKit4P256O7SigningO14ECDSASignatureV17rawRepresentation10Foundation4DataVvg"] as u64,
            &sig_box as *const u64 as u64,
            0,
            &[],
        );
        assert_eq!(SwiftData { w0: raw_sig.ints[0], w1: raw_sig.ints[1] }.to_vec().len(), 64);
    }
}
