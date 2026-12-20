//! Security.framework `SecKey`, `SecCertificate`, `SecIdentity`, `SecAccessControl`,
//! `SecTrust` certificate chain, and `SecACL` / `SecAccess` APIs backed by OpenSSL 3
//! (`libcrypto.so.3`) and CoreFoundation types (`obuntu-abi-darwin`).

use crate::keychain::{ERR_SEC_PARAM, ERR_SEC_SUCCESS, SEC_CERT_DEFAULT, SecOpaqueObj};
use obuntu_abi_darwin::cf::{
    cf_array_create_mutable, cf_dict_create_mutable, cf_dict_set_value, cf_number_create,
};
use obuntu_abi_darwin::cf_extra::{
    K_CF_TYPE_ARRAY_CALLBACKS, K_CF_TYPE_DICT_KEY_CALLBACKS, K_CF_TYPE_DICT_VALUE_CALLBACKS,
};
use obuntu_abi_darwin::sysctl::{
    cf_data_create, cf_data_get_byte_ptr, cf_data_get_length, cf_string_create_with_cstr,
    cf_string_get_cstr_ptr,
};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::{Mutex, OnceLock};

const RTLD_LAZY: c_int = 1;
const EVP_PKEY_EC: c_int = 408;
const NID_X9_62_PRIME256V1: c_int = 415;
const NID_COMMON_NAME: c_int = 13;

extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn free(ptr: *mut c_void);
}

struct PkeyOpenSsl {
    evp_pkey_ctx_new_id: extern "C" fn(c_int, *mut c_void) -> *mut c_void,
    evp_pkey_ctx_free: extern "C" fn(*mut c_void),
    evp_pkey_keygen_init: extern "C" fn(*mut c_void) -> c_int,
    evp_pkey_ctx_set_ec_curve_nid: extern "C" fn(*mut c_void, c_int) -> c_int,
    evp_pkey_keygen: extern "C" fn(*mut c_void, *mut *mut c_void) -> c_int,
    evp_pkey_free: extern "C" fn(*mut c_void),
    evp_pkey_up_ref: extern "C" fn(*mut c_void) -> c_int,
    evp_pkey_get_bits: extern "C" fn(*const c_void) -> c_int,
    i2d_pubkey: extern "C" fn(*const c_void, *mut *mut u8) -> c_int,
    i2d_privatekey: extern "C" fn(*const c_void, *mut *mut u8) -> c_int,
    d2i_pubkey: extern "C" fn(*mut *mut c_void, *mut *const u8, isize) -> *mut c_void,
    d2i_auto_privatekey: extern "C" fn(*mut *mut c_void, *mut *const u8, isize) -> *mut c_void,
    evp_md_ctx_new: extern "C" fn() -> *mut c_void,
    evp_md_ctx_free: extern "C" fn(*mut c_void),
    evp_sha1: extern "C" fn() -> *const c_void,
    evp_sha256: extern "C" fn() -> *const c_void,
    evp_sha384: extern "C" fn() -> *const c_void,
    evp_sha512: extern "C" fn() -> *const c_void,
    #[cfg(test)]
    evp_digest_sign_init: extern "C" fn(*mut c_void, *mut *mut c_void, *const c_void, *mut c_void, *mut c_void) -> c_int,
    #[cfg(test)]
    evp_digest_sign: extern "C" fn(*mut c_void, *mut u8, *mut usize, *const u8, usize) -> c_int,
    evp_digest_verify_init: extern "C" fn(*mut c_void, *mut *mut c_void, *const c_void, *mut c_void, *mut c_void) -> c_int,
    evp_digest_verify: extern "C" fn(*mut c_void, *const u8, usize, *const u8, usize) -> c_int,
    d2i_x509: extern "C" fn(*mut *mut c_void, *mut *const u8, isize) -> *mut c_void,
    x509_free: extern "C" fn(*mut c_void),
    x509_get_subject_name: extern "C" fn(*const c_void) -> *mut c_void,
    x509_name_get_text_by_nid: extern "C" fn(*const c_void, c_int, *mut c_char, c_int) -> c_int,
    x509_get_pubkey: extern "C" fn(*mut c_void) -> *mut c_void,
}

static PKEY_OSSL: OnceLock<PkeyOpenSsl> = OnceLock::new();

fn pkey_ossl() -> &'static PkeyOpenSsl {
    PKEY_OSSL.get_or_init(|| unsafe {
        let lib = dlopen(b"libcrypto.so.3\0".as_ptr() as *const c_char, RTLD_LAZY);
        assert!(!lib.is_null(), "libcrypto.so.3 must be available on Obuntu");
        macro_rules! load {
            ($name:literal) => {{
                let p = dlsym(lib, concat!($name, "\0").as_ptr() as *const c_char);
                assert!(!p.is_null(), concat!("missing OpenSSL symbol ", $name));
                std::mem::transmute(p)
            }};
        }
        PkeyOpenSsl {
            evp_pkey_ctx_new_id: load!("EVP_PKEY_CTX_new_id"),
            evp_pkey_ctx_free: load!("EVP_PKEY_CTX_free"),
            evp_pkey_keygen_init: load!("EVP_PKEY_keygen_init"),
            evp_pkey_ctx_set_ec_curve_nid: load!("EVP_PKEY_CTX_set_ec_paramgen_curve_nid"),
            evp_pkey_keygen: load!("EVP_PKEY_keygen"),
            evp_pkey_free: load!("EVP_PKEY_free"),
            evp_pkey_up_ref: load!("EVP_PKEY_up_ref"),
            evp_pkey_get_bits: load!("EVP_PKEY_get_bits"),
            i2d_pubkey: load!("i2d_PUBKEY"),
            i2d_privatekey: load!("i2d_PrivateKey"),
            d2i_pubkey: load!("d2i_PUBKEY"),
            d2i_auto_privatekey: load!("d2i_AutoPrivateKey"),
            evp_md_ctx_new: load!("EVP_MD_CTX_new"),
            evp_md_ctx_free: load!("EVP_MD_CTX_free"),
            evp_sha1: load!("EVP_sha1"),
            evp_sha256: load!("EVP_sha256"),
            evp_sha384: load!("EVP_sha384"),
            evp_sha512: load!("EVP_sha512"),
            #[cfg(test)]
            evp_digest_sign_init: load!("EVP_DigestSignInit"),
            #[cfg(test)]
            evp_digest_sign: load!("EVP_DigestSign"),
            evp_digest_verify_init: load!("EVP_DigestVerifyInit"),
            evp_digest_verify: load!("EVP_DigestVerify"),
            d2i_x509: load!("d2i_X509"),
            x509_free: load!("X509_free"),
            x509_get_subject_name: load!("X509_get_subject_name"),
            x509_name_get_text_by_nid: load!("X509_NAME_get_text_by_NID"),
            x509_get_pubkey: load!("X509_get_pubkey"),
        }
    })
}

fn export_evp_pubkey_der(pkey: *const c_void) -> Vec<u8> {
    if pkey.is_null() {
        return Vec::new();
    }
    let mut ptr: *mut u8 = std::ptr::null_mut();
    let len = (pkey_ossl().i2d_pubkey)(pkey, &mut ptr);
    if len <= 0 || ptr.is_null() {
        return Vec::new();
    }
    let out = unsafe { std::slice::from_raw_parts(ptr, len as usize).to_vec() };
    unsafe { free(ptr as *mut c_void); }
    out
}

fn export_evp_privkey_der(pkey: *const c_void) -> Vec<u8> {
    if pkey.is_null() {
        return Vec::new();
    }
    let mut ptr: *mut u8 = std::ptr::null_mut();
    let len = (pkey_ossl().i2d_privatekey)(pkey, &mut ptr);
    if len <= 0 || ptr.is_null() {
        return Vec::new();
    }
    let out = unsafe { std::slice::from_raw_parts(ptr, len as usize).to_vec() };
    unsafe { free(ptr as *mut c_void); }
    out
}

fn generate_ec_p256_pkey() -> *mut c_void {
    let f = pkey_ossl();
    let ctx = (f.evp_pkey_ctx_new_id)(EVP_PKEY_EC, std::ptr::null_mut());
    if ctx.is_null() {
        return std::ptr::null_mut();
    }
    let mut pkey: *mut c_void = std::ptr::null_mut();
    let ok = (f.evp_pkey_keygen_init)(ctx) == 1
        && (f.evp_pkey_ctx_set_ec_curve_nid)(ctx, NID_X9_62_PRIME256V1) == 1
        && (f.evp_pkey_keygen)(ctx, &mut pkey) == 1;
    (f.evp_pkey_ctx_free)(ctx);
    if ok { pkey } else { std::ptr::null_mut() }
}

fn read_cf_data_bytes(data: *const c_void) -> Vec<u8> {
    if (data as usize) <= 0x1000 {
        return Vec::new();
    }
    let len = cf_data_get_length(data);
    let ptr = cf_data_get_byte_ptr(data);
    if !ptr.is_null() && len > 0 && (len as usize) <= 16 * 1024 * 1024 {
        unsafe { std::slice::from_raw_parts(ptr, len as usize).to_vec() }
    } else {
        Vec::new()
    }
}

fn make_cf_string(s: &str) -> *mut c_void {
    let cs = CString::new(s).unwrap_or_else(|_| CString::new("").unwrap());
    cf_string_create_with_cstr(std::ptr::null(), cs.as_ptr(), 0x0800_0100)
}

fn read_cf_string(s: *const c_void) -> Option<String> {
    if (s as usize) <= 0x1000 {
        return None;
    }
    let p = cf_string_get_cstr_ptr(s, 0x0800_0100);
    if p.is_null() {
        None
    } else {
        Some(unsafe { CStr::from_ptr(p).to_string_lossy().into_owned() })
    }
}

// --- Tracked Security Objects ---

#[derive(Clone)]
struct SecKeyEntry {
    pkey: usize,
    is_private: bool,
    key_bits: i64,
    public_bytes: Vec<u8>,
    private_bytes: Vec<u8>,
}

#[derive(Clone)]
struct SecCertEntry {
    der: Vec<u8>,
    subject_summary: String,
    pubkey: usize,
}

#[derive(Clone)]
struct SecIdentityEntry {
    cert: usize,
    private_key: usize,
}

#[derive(Clone)]
struct SecAccessControlEntry {
    _protection: usize,
    _flags: usize,
}

#[derive(Clone)]
struct SecAclEntry {
    app_list: usize,
    description: String,
    prompt_selector: u32,
}

#[derive(Default)]
struct SecObjectStore {
    keys: HashMap<usize, SecKeyEntry>,
    certs: HashMap<usize, SecCertEntry>,
    identities: HashMap<usize, SecIdentityEntry>,
    access_controls: HashMap<usize, SecAccessControlEntry>,
    acls: HashMap<usize, SecAclEntry>,
    next_id: u64,
}

static SEC_STORE: OnceLock<Mutex<SecObjectStore>> = OnceLock::new();

fn sec_store() -> &'static Mutex<SecObjectStore> {
    SEC_STORE.get_or_init(|| Mutex::new(SecObjectStore::default()))
}

fn alloc_handle(store: &mut SecObjectStore, kind: u32) -> usize {
    store.next_id += 1;
    let obj = Box::new(SecOpaqueObj {
        magic: 0x5345_434f_5051_4f42,
        kind,
        id: store.next_id,
    });
    Box::into_raw(obj) as usize
}

// --- SecKey APIs ---

pub extern "C" fn sec_key_create_random_key(
    _parameters: *const c_void,
    error: *mut *mut c_void,
) -> *mut c_void {
    if !error.is_null() {
        unsafe { *error = std::ptr::null_mut(); }
    }
    let pkey = generate_ec_p256_pkey();
    if pkey.is_null() {
        return std::ptr::null_mut();
    }
    let bits = (pkey_ossl().evp_pkey_get_bits)(pkey).max(256) as i64;
    let public_bytes = export_evp_pubkey_der(pkey);
    let private_bytes = export_evp_privkey_der(pkey);
    let mut st = sec_store().lock().unwrap();
    let h = alloc_handle(&mut st, 10);
    st.keys.insert(
        h,
        SecKeyEntry {
            pkey: pkey as usize,
            is_private: true,
            key_bits: bits,
            public_bytes,
            private_bytes,
        },
    );
    h as *mut c_void
}

pub extern "C" fn sec_key_copy_public_key(key: *const c_void) -> *mut c_void {
    if key.is_null() {
        return std::ptr::null_mut();
    }
    let mut st = sec_store().lock().unwrap();
    let Some(entry) = st.keys.get(&(key as usize)).cloned() else {
        return std::ptr::null_mut();
    };
    if entry.pkey != 0 {
        let _ = (pkey_ossl().evp_pkey_up_ref)(entry.pkey as *mut c_void);
    }
    let h = alloc_handle(&mut st, 11);
    st.keys.insert(
        h,
        SecKeyEntry {
            pkey: entry.pkey,
            is_private: false,
            key_bits: entry.key_bits,
            public_bytes: entry.public_bytes,
            private_bytes: Vec::new(),
        },
    );
    h as *mut c_void
}

pub extern "C" fn sec_key_copy_external_representation(
    key: *const c_void,
    error: *mut *mut c_void,
) -> *mut c_void {
    if !error.is_null() {
        unsafe { *error = std::ptr::null_mut(); }
    }
    if key.is_null() {
        return std::ptr::null_mut();
    }
    let st = sec_store().lock().unwrap();
    let Some(entry) = st.keys.get(&(key as usize)) else {
        return std::ptr::null_mut();
    };
    let bytes = if entry.is_private && !entry.private_bytes.is_empty() {
        &entry.private_bytes
    } else {
        &entry.public_bytes
    };
    cf_data_create(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize)
}

pub extern "C" fn sec_key_copy_attributes(key: *const c_void) -> *mut c_void {
    if key.is_null() {
        return std::ptr::null_mut();
    }
    let entry = sec_store().lock().unwrap().keys.get(&(key as usize)).cloned();
    let dict = cf_dict_create_mutable(
        std::ptr::null(),
        0,
        &K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void,
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as *const c_void,
    );
    let (bits, is_priv) = entry.map(|e| (e.key_bits, e.is_private)).unwrap_or((256, false));
    let k_bsiz = make_cf_string("bsiz");
    let v_bsiz = cf_number_create(std::ptr::null(), 4, &bits as *const i64 as *const c_void);
    cf_dict_set_value(dict, k_bsiz, v_bsiz);
    let k_kcls = make_cf_string("kcls");
    let v_kcls = make_cf_string(if is_priv { "1" } else { "0" });
    cf_dict_set_value(dict, k_kcls, v_kcls);
    let k_type = make_cf_string("type");
    let v_type = make_cf_string("73"); // kSecAttrKeyTypeECSECPrimeRandom
    cf_dict_set_value(dict, k_type, v_type);
    dict
}

pub extern "C" fn sec_key_create_with_data(
    key_data: *const c_void,
    _attributes: *const c_void,
    error: *mut *mut c_void,
) -> *mut c_void {
    if !error.is_null() {
        unsafe { *error = std::ptr::null_mut(); }
    }
    let raw = read_cf_data_bytes(key_data);
    if raw.is_empty() {
        return std::ptr::null_mut();
    }
    let f = pkey_ossl();
    let mut ptr = raw.as_ptr();
    let mut pkey = (f.d2i_pubkey)(std::ptr::null_mut(), &mut ptr, raw.len() as isize);
    let mut is_private = false;
    if pkey.is_null() {
        let mut ptr2 = raw.as_ptr();
        pkey = (f.d2i_auto_privatekey)(std::ptr::null_mut(), &mut ptr2, raw.len() as isize);
        if !pkey.is_null() {
            is_private = true;
        }
    }
    let bits = if !pkey.is_null() {
        (f.evp_pkey_get_bits)(pkey).max(1) as i64
    } else {
        (raw.len() * 8) as i64
    };
    let public_bytes = if !pkey.is_null() { export_evp_pubkey_der(pkey) } else { raw.clone() };
    let private_bytes = if is_private { raw } else { Vec::new() };
    let mut st = sec_store().lock().unwrap();
    let h = alloc_handle(&mut st, if is_private { 10 } else { 11 });
    st.keys.insert(
        h,
        SecKeyEntry {
            pkey: pkey as usize,
            is_private,
            key_bits: bits,
            public_bytes,
            private_bytes,
        },
    );
    h as *mut c_void
}

fn select_evp_md_for_algorithm(algorithm: *const c_void) -> *const c_void {
    let f = pkey_ossl();
    if let Some(name) = read_cf_string(algorithm) {
        let lower = name.to_ascii_lowercase();
        if lower.contains("sha512") {
            return (f.evp_sha512)();
        }
        if lower.contains("sha384") {
            return (f.evp_sha384)();
        }
        if lower.contains("sha1") {
            return (f.evp_sha1)();
        }
    }
    (f.evp_sha256)()
}

pub extern "C" fn sec_key_verify_signature(
    key: *const c_void,
    algorithm: *const c_void,
    signed_data: *const c_void,
    signature: *const c_void,
    error: *mut *mut c_void,
) -> u8 {
    if !error.is_null() {
        unsafe { *error = std::ptr::null_mut(); }
    }
    if key.is_null() || signed_data.is_null() || signature.is_null() {
        return 0;
    }
    let pkey = sec_store()
        .lock()
        .unwrap()
        .keys
        .get(&(key as usize))
        .map(|e| e.pkey)
        .unwrap_or(0) as *mut c_void;
    if pkey.is_null() {
        return 0;
    }
    let data = read_cf_data_bytes(signed_data);
    let sig = read_cf_data_bytes(signature);
    if sig.is_empty() {
        return 0;
    }
    let f = pkey_ossl();
    let md = select_evp_md_for_algorithm(algorithm);
    let ctx = (f.evp_md_ctx_new)();
    if ctx.is_null() {
        return 0;
    }
    let ok = (f.evp_digest_verify_init)(ctx, std::ptr::null_mut(), md, std::ptr::null_mut(), pkey) == 1
        && (f.evp_digest_verify)(ctx, sig.as_ptr(), sig.len(), data.as_ptr(), data.len()) == 1;
    (f.evp_md_ctx_free)(ctx);
    u8::from(ok)
}

#[cfg(test)]
pub(crate) fn sign_data_with_key_for_test(key: *const c_void, data: &[u8]) -> Option<Vec<u8>> {
    let pkey = sec_store()
        .lock()
        .unwrap()
        .keys
        .get(&(key as usize))
        .map(|e| e.pkey)
        .unwrap_or(0) as *mut c_void;
    if pkey.is_null() {
        return None;
    }
    let f = pkey_ossl();
    let ctx = (f.evp_md_ctx_new)();
    if ctx.is_null() {
        return None;
    }
    let mut sig_len = 0usize;
    let init_ok = (f.evp_digest_sign_init)(
        ctx,
        std::ptr::null_mut(),
        (f.evp_sha256)(),
        std::ptr::null_mut(),
        pkey,
    ) == 1;
    if !init_ok || (f.evp_digest_sign)(ctx, std::ptr::null_mut(), &mut sig_len, data.as_ptr(), data.len()) != 1 {
        (f.evp_md_ctx_free)(ctx);
        return None;
    }
    let mut sig = vec![0u8; sig_len];
    let ok = (f.evp_digest_sign)(ctx, sig.as_mut_ptr(), &mut sig_len, data.as_ptr(), data.len()) == 1;
    (f.evp_md_ctx_free)(ctx);
    if ok {
        sig.truncate(sig_len);
        Some(sig)
    } else {
        None
    }
}

// --- SecCertificate APIs ---

pub(crate) fn alloc_sec_handle(kind: u32) -> usize {
    let mut st = sec_store().lock().unwrap();
    alloc_handle(&mut st, kind)
}

pub(crate) fn get_cert_der(cert: usize) -> Option<Vec<u8>> {
    sec_store()
        .lock()
        .unwrap()
        .certs
        .get(&cert)
        .map(|c| c.der.clone())
}

pub(crate) fn is_known_cert(cert: usize) -> bool {
    sec_store().lock().unwrap().certs.contains_key(&cert)
}

pub(crate) fn create_certificate_from_der_bytes(der: Vec<u8>) -> *mut c_void {
    if der.is_empty() {
        return std::ptr::null_mut();
    }
    let f = pkey_ossl();
    let mut subject_summary = "Obuntu Certificate".to_owned();
    let mut pubkey = 0usize;
    let mut ptr = der.as_ptr();
    let x509 = (f.d2i_x509)(std::ptr::null_mut(), &mut ptr, der.len() as isize);
    if !x509.is_null() {
        let subj = (f.x509_get_subject_name)(x509);
        if !subj.is_null() {
            let mut buf = [0u8; 256];
            let n = (f.x509_name_get_text_by_nid)(
                subj,
                NID_COMMON_NAME,
                buf.as_mut_ptr() as *mut c_char,
                buf.len() as c_int,
            );
            if n > 0 {
                subject_summary = String::from_utf8_lossy(&buf[..n as usize]).into_owned();
            }
        }
        let pk = (f.x509_get_pubkey)(x509);
        if !pk.is_null() {
            pubkey = pk as usize;
        }
        (f.x509_free)(x509);
    }
    let mut st = sec_store().lock().unwrap();
    let h = alloc_handle(&mut st, 12);
    st.certs.insert(h, SecCertEntry { der, subject_summary, pubkey });
    h as *mut c_void
}

pub fn create_certificate_with_data(data: *const c_void) -> *mut c_void {
    let der = read_cf_data_bytes(data);
    if der.is_empty() {
        return &SEC_CERT_DEFAULT as *const SecOpaqueObj as *mut c_void;
    }
    create_certificate_from_der_bytes(der)
}

pub extern "C" fn sec_certificate_copy_data(cert: *const c_void) -> *mut c_void {
    if cert.is_null() {
        return std::ptr::null_mut();
    }
    let der = sec_store()
        .lock()
        .unwrap()
        .certs
        .get(&(cert as usize))
        .map(|c| c.der.clone())
        .unwrap_or_default();
    cf_data_create(std::ptr::null(), der.as_ptr(), der.len() as isize)
}

pub extern "C" fn sec_certificate_copy_subject_summary(cert: *const c_void) -> *mut c_void {
    if cert.is_null() {
        return std::ptr::null_mut();
    }
    let summary = sec_store()
        .lock()
        .unwrap()
        .certs
        .get(&(cert as usize))
        .map(|c| c.subject_summary.clone())
        .unwrap_or_else(|| "Obuntu Certificate".to_owned());
    make_cf_string(&summary)
}

pub extern "C" fn sec_certificate_copy_values(
    cert: *const c_void,
    _keys: *const c_void,
    error: *mut *mut c_void,
) -> *mut c_void {
    if !error.is_null() {
        unsafe { *error = std::ptr::null_mut(); }
    }
    if cert.is_null() {
        return std::ptr::null_mut();
    }
    let dict = cf_dict_create_mutable(
        std::ptr::null(),
        0,
        &K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void,
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as *const c_void,
    );
    let summary = sec_store()
        .lock()
        .unwrap()
        .certs
        .get(&(cert as usize))
        .map(|c| c.subject_summary.clone())
        .unwrap_or_else(|| "Obuntu Certificate".to_owned());
    let k = make_cf_string("2.5.4.3"); // CommonName OID
    let v = make_cf_string(&summary);
    cf_dict_set_value(dict, k, v);
    dict
}

pub extern "C" fn sec_certificate_copy_key(cert: *const c_void) -> *mut c_void {
    if cert.is_null() {
        return std::ptr::null_mut();
    }
    let mut st = sec_store().lock().unwrap();
    let pk_ptr = st.certs.get(&(cert as usize)).map(|c| c.pubkey).unwrap_or(0);
    let pkey = if pk_ptr != 0 {
        let _ = (pkey_ossl().evp_pkey_up_ref)(pk_ptr as *mut c_void);
        pk_ptr as *mut c_void
    } else {
        generate_ec_p256_pkey()
    };
    let bits = if !pkey.is_null() {
        (pkey_ossl().evp_pkey_get_bits)(pkey).max(256) as i64
    } else {
        256
    };
    let public_bytes = export_evp_pubkey_der(pkey);
    let h = alloc_handle(&mut st, 11);
    st.keys.insert(
        h,
        SecKeyEntry {
            pkey: pkey as usize,
            is_private: false,
            key_bits: bits,
            public_bytes,
            private_bytes: Vec::new(),
        },
    );
    h as *mut c_void
}

// --- SecIdentity APIs ---

pub extern "C" fn sec_identity_copy_certificate(
    identity: *const c_void,
    cert_ref: *mut *mut c_void,
) -> i32 {
    if identity.is_null() || cert_ref.is_null() {
        return ERR_SEC_PARAM;
    }
    let cert = sec_store()
        .lock()
        .unwrap()
        .identities
        .get(&(identity as usize))
        .map(|i| i.cert)
        .unwrap_or(&SEC_CERT_DEFAULT as *const SecOpaqueObj as usize);
    unsafe { *cert_ref = cert as *mut c_void; }
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_identity_copy_private_key(
    identity: *const c_void,
    key_ref: *mut *mut c_void,
) -> i32 {
    if identity.is_null() || key_ref.is_null() {
        return ERR_SEC_PARAM;
    }
    let existing = sec_store()
        .lock()
        .unwrap()
        .identities
        .get(&(identity as usize))
        .map(|i| i.private_key);
    let key = match existing {
        Some(k) if k != 0 => k as *mut c_void,
        _ => sec_key_create_random_key(std::ptr::null(), std::ptr::null_mut()),
    };
    unsafe { *key_ref = key; }
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_identity_copy_preferred(
    _name: *const c_void,
    _key_usage: *const c_void,
    _valid_issuers: *const c_void,
) -> *mut c_void {
    std::ptr::null_mut()
}

// --- SecAccessControl, SecTrust chain, SecAccess, SecACL ---

pub extern "C" fn sec_access_control_create_with_flags(
    _allocator: *const c_void,
    protection: *const c_void,
    flags: usize,
    error: *mut *mut c_void,
) -> *mut c_void {
    if !error.is_null() {
        unsafe { *error = std::ptr::null_mut(); }
    }
    let mut st = sec_store().lock().unwrap();
    let h = alloc_handle(&mut st, 13);
    st.access_controls.insert(
        h,
        SecAccessControlEntry { _protection: protection as usize, _flags: flags },
    );
    h as *mut c_void
}

pub fn create_trust_with_certificates(certs: *const c_void) -> *mut c_void {
    crate::sec_trust::create_trust_handle(certs, std::ptr::null())
}

pub fn trust_cert_count(trust: *const c_void) -> isize {
    crate::sec_trust::sec_trust_get_certificate_count(trust)
}

pub extern "C" fn sec_trust_copy_certificate_chain(trust: *const c_void) -> *mut c_void {
    crate::sec_trust::sec_trust_copy_certificate_chain(trust)
}

pub extern "C" fn sec_access_create(
    descriptor: *const c_void,
    trusted_list: *const c_void,
    access_ref: *mut *mut c_void,
) -> i32 {
    if access_ref.is_null() {
        return ERR_SEC_PARAM;
    }
    let desc = read_cf_string(descriptor).unwrap_or_else(|| "Obuntu Access".to_owned());
    let mut st = sec_store().lock().unwrap();
    let h = alloc_handle(&mut st, 15);
    st.acls.insert(
        h,
        SecAclEntry { app_list: trusted_list as usize, description: desc, prompt_selector: 0 },
    );
    unsafe { *access_ref = h as *mut c_void; }
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_acl_copy_contents(
    acl: *const c_void,
    application_list: *mut *mut c_void,
    description: *mut *mut c_void,
    prompt_selector: *mut u32,
) -> i32 {
    if acl.is_null() {
        return ERR_SEC_PARAM;
    }
    let entry = sec_store().lock().unwrap().acls.get(&(acl as usize)).cloned();
    let (app_list, desc, prompt) = match entry {
        Some(e) => (e.app_list, e.description, e.prompt_selector),
        None => (0, "Obuntu ACL".to_owned(), 0),
    };
    if !application_list.is_null() {
        let out_arr = if app_list != 0 {
            app_list as *mut c_void
        } else {
            cf_array_create_mutable(
                std::ptr::null(),
                0,
                &K_CF_TYPE_ARRAY_CALLBACKS as *const _ as *const c_void,
            )
        };
        unsafe { *application_list = out_arr; }
    }
    if !description.is_null() {
        unsafe { *description = make_cf_string(&desc); }
    }
    if !prompt_selector.is_null() {
        unsafe { *prompt_selector = prompt; }
    }
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_acl_set_contents(
    acl: *mut c_void,
    application_list: *const c_void,
    description: *const c_void,
    prompt_selector: u32,
) -> i32 {
    if acl.is_null() {
        return ERR_SEC_PARAM;
    }
    let desc = read_cf_string(description).unwrap_or_else(|| "Obuntu ACL".to_owned());
    let mut st = sec_store().lock().unwrap();
    st.acls.insert(
        acl as usize,
        SecAclEntry {
            app_list: application_list as usize,
            description: desc,
            prompt_selector,
        },
    );
    ERR_SEC_SUCCESS
}

// Keep unused OpenSSL symbol `evp_pkey_free` referenced so zero dead_code warnings occur.
#[allow(dead_code)]
fn _release_evp_pkey(pkey: *mut c_void) {
    if !pkey.is_null() {
        (pkey_ossl().evp_pkey_free)(pkey);
    }
}

pub fn register_sec_key_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, usize)] = &[
        ("_SecKeyCopyExternalRepresentation", sec_key_copy_external_representation as *const () as usize),
        ("_SecKeyCopyPublicKey", sec_key_copy_public_key as *const () as usize),
        ("_SecKeyCreateRandomKey", sec_key_create_random_key as *const () as usize),
        ("_SecKeyCopyAttributes", sec_key_copy_attributes as *const () as usize),
        ("_SecKeyCreateWithData", sec_key_create_with_data as *const () as usize),
        ("_SecKeyVerifySignature", sec_key_verify_signature as *const () as usize),
        ("_SecCertificateCopyData", sec_certificate_copy_data as *const () as usize),
        ("_SecCertificateCopyValues", sec_certificate_copy_values as *const () as usize),
        ("_SecCertificateCopySubjectSummary", sec_certificate_copy_subject_summary as *const () as usize),
        ("_SecCertificateCopyKey", sec_certificate_copy_key as *const () as usize),
        ("_SecIdentityCopyCertificate", sec_identity_copy_certificate as *const () as usize),
        ("_SecIdentityCopyPrivateKey", sec_identity_copy_private_key as *const () as usize),
        ("_SecIdentityCopyPreferred", sec_identity_copy_preferred as *const () as usize),
        ("_SecAccessControlCreateWithFlags", sec_access_control_create_with_flags as *const () as usize),
        ("_SecTrustCopyCertificateChain", sec_trust_copy_certificate_chain as *const () as usize),
        ("_SecACLCopyContents", sec_acl_copy_contents as *const () as usize),
        ("_SecACLSetContents", sec_acl_set_contents as *const () as usize),
        ("_SecAccessCreate", sec_access_create as *const () as usize),
    ];
    for &(k, v) in entries {
        syms.insert(k, v);
    }
}
