//! Security.framework `SecTrust`, `SecPolicy`, `SecTrustSettings`, and system CA anchor
//! verification backed directly by OpenSSL 3 (`libcrypto.so.3`) and Ubuntu's system CA bundle
//! (`/etc/ssl/certs/ca-certificates.crt` + `/etc/ssl/certs`).

use crate::keychain::{ERR_SEC_ITEM_NOT_FOUND, ERR_SEC_NO_TRUST_SETTINGS, ERR_SEC_PARAM, ERR_SEC_SUCCESS};
use crate::sec_keys::{alloc_sec_handle, create_certificate_from_der_bytes, get_cert_der, is_known_cert};
use obuntu_abi_darwin::cf::{
    cf_array_append_value, cf_array_create_mutable, cf_array_get_count,
    cf_array_get_value_at_index, cf_dict_create_mutable, cf_dict_set_value, cf_number_create,
};
use obuntu_abi_darwin::cf_extra::{
    K_CF_TYPE_ARRAY_CALLBACKS, K_CF_TYPE_DICT_KEY_CALLBACKS, K_CF_TYPE_DICT_VALUE_CALLBACKS,
};
use obuntu_abi_darwin::cf_fd::{cf_date_create, cf_date_get_absolute_time};
use obuntu_abi_darwin::sysctl::{
    cf_data_create, cf_data_get_byte_ptr, cf_data_get_length, cf_string_create_with_cstr,
    cf_string_get_cstr_ptr,
};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_long, c_void, CStr, CString};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const RTLD_LAZY: c_int = 1;

pub const K_SEC_TRUST_RESULT_INVALID: u32 = 0;
pub const K_SEC_TRUST_RESULT_PROCEED: u32 = 1;
pub const K_SEC_TRUST_RESULT_DENY: u32 = 3;
pub const K_SEC_TRUST_RESULT_UNSPECIFIED: u32 = 4;
pub const K_SEC_TRUST_RESULT_RECOVERABLE_TRUST_FAILURE: u32 = 5;
pub const K_SEC_TRUST_RESULT_FATAL_TRUST_FAILURE: u32 = 6;

const K_SEC_TRUST_SETTINGS_DOMAIN_SYSTEM: u32 = 2;

const CF_TYPE_ID_SEC_CERT: usize = 60;
const CF_TYPE_ID_SEC_POLICY: usize = 61;
const CF_TYPE_ID_SEC_TRUST: usize = 62;

const APPLE_EPOCH_OFFSET: f64 = 978_307_200.0;

extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

struct TrustOpenSsl {
    d2i_x509: extern "C" fn(*mut *mut c_void, *mut *const u8, isize) -> *mut c_void,
    x509_free: extern "C" fn(*mut c_void),
    x509_store_new: extern "C" fn() -> *mut c_void,
    x509_store_free: extern "C" fn(*mut c_void),
    x509_store_set_default_paths: extern "C" fn(*mut c_void) -> c_int,
    x509_store_load_locations: extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int,
    x509_store_add_cert: extern "C" fn(*mut c_void, *mut c_void) -> c_int,
    x509_store_ctx_new: extern "C" fn() -> *mut c_void,
    x509_store_ctx_free: extern "C" fn(*mut c_void),
    x509_store_ctx_init: extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void) -> c_int,
    x509_store_ctx_get0_param: extern "C" fn(*const c_void) -> *mut c_void,
    x509_store_ctx_get_error: extern "C" fn(*const c_void) -> c_int,
    x509_verify_param_set1_host: extern "C" fn(*mut c_void, *const c_char, usize) -> c_int,
    x509_verify_param_set_time: extern "C" fn(*mut c_void, i64),
    x509_verify_cert: extern "C" fn(*mut c_void) -> c_int,
    x509_verify_cert_error_string: extern "C" fn(c_long) -> *const c_char,
    sk_new_null: extern "C" fn() -> *mut c_void,
    sk_push: extern "C" fn(*mut c_void, *const c_void) -> c_int,
    sk_free: extern "C" fn(*mut c_void),
}

static TRUST_OSSL: OnceLock<TrustOpenSsl> = OnceLock::new();

fn trust_ossl() -> &'static TrustOpenSsl {
    TRUST_OSSL.get_or_init(|| unsafe {
        let lib = dlopen(b"libcrypto.so.3\0".as_ptr() as *const c_char, RTLD_LAZY);
        assert!(!lib.is_null(), "libcrypto.so.3 must be available on Obuntu");
        macro_rules! load {
            ($name:literal) => {{
                let p = dlsym(lib, concat!($name, "\0").as_ptr() as *const c_char);
                assert!(!p.is_null(), concat!("missing OpenSSL symbol ", $name));
                std::mem::transmute(p)
            }};
        }
        TrustOpenSsl {
            d2i_x509: load!("d2i_X509"),
            x509_free: load!("X509_free"),
            x509_store_new: load!("X509_STORE_new"),
            x509_store_free: load!("X509_STORE_free"),
            x509_store_set_default_paths: load!("X509_STORE_set_default_paths"),
            x509_store_load_locations: load!("X509_STORE_load_locations"),
            x509_store_add_cert: load!("X509_STORE_add_cert"),
            x509_store_ctx_new: load!("X509_STORE_CTX_new"),
            x509_store_ctx_free: load!("X509_STORE_CTX_free"),
            x509_store_ctx_init: load!("X509_STORE_CTX_init"),
            x509_store_ctx_get0_param: load!("X509_STORE_CTX_get0_param"),
            x509_store_ctx_get_error: load!("X509_STORE_CTX_get_error"),
            x509_verify_param_set1_host: load!("X509_VERIFY_PARAM_set1_host"),
            x509_verify_param_set_time: load!("X509_VERIFY_PARAM_set_time"),
            x509_verify_cert: load!("X509_verify_cert"),
            x509_verify_cert_error_string: load!("X509_verify_cert_error_string"),
            sk_new_null: load!("OPENSSL_sk_new_null"),
            sk_push: load!("OPENSSL_sk_push"),
            sk_free: load!("OPENSSL_sk_free"),
        }
    })
}

// --- Helpers ---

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

fn read_cf_data_bytes(data: *const c_void) -> Option<Vec<u8>> {
    if (data as usize) <= 0x1000 {
        return None;
    }
    let len = cf_data_get_length(data);
    let ptr = cf_data_get_byte_ptr(data);
    if !ptr.is_null() && len > 0 && (len as usize) <= 16 * 1024 * 1024 {
        Some(unsafe { std::slice::from_raw_parts(ptr, len as usize).to_vec() })
    } else {
        None
    }
}

fn make_cf_array(items: &[usize]) -> *mut c_void {
    let arr = cf_array_create_mutable(
        std::ptr::null(),
        items.len() as isize,
        &K_CF_TYPE_ARRAY_CALLBACKS as *const _ as *const c_void,
    );
    for &item in items {
        cf_array_append_value(arr, item as *const c_void);
    }
    arr
}

fn collect_array_or_single(ptr: *const c_void) -> Vec<usize> {
    let mut out = Vec::new();
    if (ptr as usize) <= 0x1000 {
        return out;
    }
    let count = cf_array_get_count(ptr);
    if count > 0 {
        for i in 0..count.min(256) {
            let item = cf_array_get_value_at_index(ptr, i);
            if !item.is_null() {
                out.push(item as usize);
            }
        }
    } else {
        out.push(ptr as usize);
    }
    out
}

fn b64_decode(s: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    let mut i = 0;
    while i + 3 < bytes.len() {
        let a = val(bytes[i])?;
        let b = val(bytes[i + 1])?;
        out.push((a << 2) | (b >> 4));
        if bytes[i + 2] != b'=' {
            let c = val(bytes[i + 2])?;
            out.push((b << 4) | (c >> 2));
            if bytes[i + 3] != b'=' {
                let d = val(bytes[i + 3])?;
                out.push((c << 6) | d);
            }
        }
        i += 4;
    }
    Some(out)
}

fn load_system_ca_roots() -> &'static [(usize, Vec<u8>)] {
    static ROOTS: OnceLock<Vec<(usize, Vec<u8>)>> = OnceLock::new();
    ROOTS.get_or_init(|| {
        let pem = std::fs::read_to_string("/etc/ssl/certs/ca-certificates.crt")
            .or_else(|_| std::fs::read_to_string("/etc/ssl/cert.pem"))
            .unwrap_or_default();
        let mut out = Vec::new();
        for block in pem.split("-----END CERTIFICATE-----") {
            let Some(start) = block.find("-----BEGIN CERTIFICATE-----") else {
                continue;
            };
            let b64: String = block[start + "-----BEGIN CERTIFICATE-----".len()..]
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            if let Some(der) = b64_decode(&b64) {
                if der.len() > 32 {
                    let h = create_certificate_from_der_bytes(der.clone()) as usize;
                    if h != 0 {
                        out.push((h, der));
                    }
                }
            }
        }
        out
    })
}

fn is_system_ca_cert(cert: *const c_void) -> bool {
    if (cert as usize) <= 0x1000 {
        return false;
    }
    let roots = load_system_ca_roots();
    let addr = cert as usize;
    if roots.iter().any(|(h, _)| *h == addr) {
        return true;
    }
    if let Some(der) = get_cert_der(addr) {
        return roots.iter().any(|(_, rder)| *rder == der);
    }
    false
}

// --- Policy & Trust State ---

#[derive(Clone, Debug)]
enum PolicyKind {
    Basic,
    Ssl { server: bool, host: Option<String> },
}

#[derive(Clone)]
struct TrustState {
    certs: Vec<usize>,
    policy: PolicyKind,
    anchors: Vec<usize>,
    anchors_only: bool,
    verify_unix: Option<i64>,
    exceptions: Option<Vec<u8>>,
    result: u32,
    evaluated: bool,
    detail: String,
}

#[derive(Default)]
struct TrustStore {
    policies: HashMap<usize, PolicyKind>,
    trusts: HashMap<usize, TrustState>,
}

static TRUST_STORE: OnceLock<Mutex<TrustStore>> = OnceLock::new();

fn trust_store() -> &'static Mutex<TrustStore> {
    TRUST_STORE.get_or_init(|| Mutex::new(TrustStore::default()))
}

fn resolve_policy(policies: *const c_void, store: &TrustStore) -> PolicyKind {
    for h in collect_array_or_single(policies) {
        if let Some(p) = store.policies.get(&h) {
            return p.clone();
        }
    }
    PolicyKind::Basic
}

fn parse_x509(der: &[u8]) -> *mut c_void {
    if der.is_empty() {
        return std::ptr::null_mut();
    }
    let mut ptr = der.as_ptr();
    (trust_ossl().d2i_x509)(std::ptr::null_mut(), &mut ptr, der.len() as isize)
}

fn evaluate_trust_state(t: &mut TrustState) -> u32 {
    if t.exceptions.as_ref().is_some_and(|e| !e.is_empty()) {
        t.result = K_SEC_TRUST_RESULT_PROCEED;
        t.evaluated = true;
        t.detail = "proceed (exceptions)".to_owned();
        return t.result;
    }

    let f = trust_ossl();
    let mut chain_x509: Vec<*mut c_void> = Vec::with_capacity(t.certs.len());
    for &c in &t.certs {
        if let Some(der) = get_cert_der(c) {
            let x = parse_x509(&der);
            if !x.is_null() {
                chain_x509.push(x);
            }
        }
    }
    if chain_x509.is_empty() {
        t.result = K_SEC_TRUST_RESULT_FATAL_TRUST_FAILURE;
        t.evaluated = true;
        t.detail = "no valid X.509 certificate".to_owned();
        return t.result;
    }

    let store = (f.x509_store_new)();
    if store.is_null() {
        for x in chain_x509 {
            (f.x509_free)(x);
        }
        t.result = K_SEC_TRUST_RESULT_FATAL_TRUST_FAILURE;
        t.evaluated = true;
        t.detail = "X509_STORE_new failed".to_owned();
        return t.result;
    }

    if !t.anchors_only {
        let ca_file = b"/etc/ssl/certs/ca-certificates.crt\0".as_ptr() as *const c_char;
        let ca_dir = b"/etc/ssl/certs\0".as_ptr() as *const c_char;
        let _ = (f.x509_store_load_locations)(store, ca_file, ca_dir);
        let _ = (f.x509_store_set_default_paths)(store);
    }

    for &a in &t.anchors {
        if let Some(der) = get_cert_der(a) {
            let ax = parse_x509(&der);
            if !ax.is_null() {
                let _ = (f.x509_store_add_cert)(store, ax);
                (f.x509_free)(ax);
            }
        }
    }

    let untrusted = (f.sk_new_null)();
    if !untrusted.is_null() {
        for &inter in chain_x509.iter().skip(1) {
            let _ = (f.sk_push)(untrusted, inter as *const c_void);
        }
    }

    let ctx = (f.x509_store_ctx_new)();
    let (res, detail) = if !ctx.is_null()
        && (f.x509_store_ctx_init)(ctx, store, chain_x509[0], untrusted) == 1
    {
        let param = (f.x509_store_ctx_get0_param)(ctx);
        if !param.is_null() {
            if let PolicyKind::Ssl { host: Some(h), .. } = &t.policy {
                let _ = (f.x509_verify_param_set1_host)(param, h.as_ptr() as *const c_char, h.len());
            }
            if let Some(ts) = t.verify_unix {
                (f.x509_verify_param_set_time)(param, ts);
            }
        }
        if (f.x509_verify_cert)(ctx) == 1 {
            (K_SEC_TRUST_RESULT_UNSPECIFIED, "ok".to_owned())
        } else {
            let err = (f.x509_store_ctx_get_error)(ctx);
            let msg_ptr = (f.x509_verify_cert_error_string)(err as c_long);
            let msg = if msg_ptr.is_null() {
                format!("X.509 verify error {err}")
            } else {
                unsafe { CStr::from_ptr(msg_ptr).to_string_lossy().into_owned() }
            };
            (K_SEC_TRUST_RESULT_RECOVERABLE_TRUST_FAILURE, msg)
        }
    } else {
        (K_SEC_TRUST_RESULT_FATAL_TRUST_FAILURE, "X509_STORE_CTX_init failed".to_owned())
    };

    if !ctx.is_null() {
        (f.x509_store_ctx_free)(ctx);
    }
    if !untrusted.is_null() {
        (f.sk_free)(untrusted);
    }
    (f.x509_store_free)(store);
    for x in chain_x509 {
        (f.x509_free)(x);
    }

    t.result = res;
    t.evaluated = true;
    t.detail = detail;
    res
}

fn is_trusted_result(r: u32) -> bool {
    r == K_SEC_TRUST_RESULT_PROCEED || r == K_SEC_TRUST_RESULT_UNSPECIFIED
}

// --- SecPolicy & SecCertificate TypeIDs / Creators ---

pub extern "C" fn sec_certificate_get_type_id() -> usize {
    CF_TYPE_ID_SEC_CERT
}

pub extern "C" fn sec_policy_get_type_id() -> usize {
    CF_TYPE_ID_SEC_POLICY
}

pub extern "C" fn sec_trust_get_type_id() -> usize {
    CF_TYPE_ID_SEC_TRUST
}

pub extern "C" fn sec_policy_create_ssl(server: u8, hostname: *const c_void) -> *mut c_void {
    let host = read_cf_string(hostname).filter(|s| !s.is_empty());
    let h = alloc_sec_handle(20);
    trust_store()
        .lock()
        .unwrap()
        .policies
        .insert(h, PolicyKind::Ssl { server: server != 0, host });
    h as *mut c_void
}

pub extern "C" fn sec_policy_create_basic_x509() -> *mut c_void {
    let h = alloc_sec_handle(21);
    trust_store().lock().unwrap().policies.insert(h, PolicyKind::Basic);
    h as *mut c_void
}

pub extern "C" fn sec_policy_copy_properties(policy: *const c_void) -> *mut c_void {
    if (policy as usize) <= 0x1000 {
        return std::ptr::null_mut();
    }
    let kind = trust_store()
        .lock()
        .unwrap()
        .policies
        .get(&(policy as usize))
        .cloned()
        .unwrap_or(PolicyKind::Basic);
    let dict = cf_dict_create_mutable(
        std::ptr::null(),
        0,
        &K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void,
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as *const c_void,
    );
    let (oid, name) = match &kind {
        PolicyKind::Ssl { .. } => ("1.2.840.113635.100.1.3", "SSL"),
        PolicyKind::Basic => ("1.2.840.113635.100.1.2", "BasicX509"),
    };
    cf_dict_set_value(dict, make_cf_string("oid"), make_cf_string(oid));
    cf_dict_set_value(dict, make_cf_string("name"), make_cf_string(name));
    if let PolicyKind::Ssl { host: Some(h), server } = &kind {
        cf_dict_set_value(dict, make_cf_string("SecPolicyName"), make_cf_string(h));
        let srv: i32 = i32::from(*server);
        cf_dict_set_value(
            dict,
            make_cf_string("SecPolicyClient"),
            cf_number_create(std::ptr::null(), 3, &srv as *const i32 as *const c_void),
        );
    }
    dict
}

// --- SecTrust APIs ---

pub(crate) fn create_trust_handle(certs: *const c_void, policies: *const c_void) -> *mut c_void {
    let list = collect_array_or_single(certs);
    let h = alloc_sec_handle(14);
    let mut st = trust_store().lock().unwrap();
    let policy = resolve_policy(policies, &st);
    st.trusts.insert(
        h,
        TrustState {
            certs: list,
            policy,
            anchors: Vec::new(),
            anchors_only: false,
            verify_unix: None,
            exceptions: None,
            result: K_SEC_TRUST_RESULT_INVALID,
            evaluated: false,
            detail: String::new(),
        },
    );
    h as *mut c_void
}

pub extern "C" fn sec_trust_create_with_certificates(
    certs: *const c_void,
    policies: *const c_void,
    out_trust: *mut *mut c_void,
) -> i32 {
    if out_trust.is_null() {
        return ERR_SEC_PARAM;
    }
    let trust = create_trust_handle(certs, policies);
    unsafe { *out_trust = trust; }
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_trust_set_policies(trust: *mut c_void, policies: *const c_void) -> i32 {
    if (trust as usize) <= 0x1000 {
        return ERR_SEC_PARAM;
    }
    let mut st = trust_store().lock().unwrap();
    let policy = resolve_policy(policies, &st);
    let Some(t) = st.trusts.get_mut(&(trust as usize)) else {
        return ERR_SEC_PARAM;
    };
    t.policy = policy;
    t.evaluated = false;
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_trust_set_anchor_certificates(
    trust: *mut c_void,
    anchors: *const c_void,
) -> i32 {
    if (trust as usize) <= 0x1000 {
        return ERR_SEC_PARAM;
    }
    let new_anchors = if (anchors as usize) <= 0x1000 {
        Vec::new()
    } else {
        collect_array_or_single(anchors)
            .into_iter()
            .filter(|&c| is_known_cert(c))
            .collect()
    };
    let mut st = trust_store().lock().unwrap();
    let Some(t) = st.trusts.get_mut(&(trust as usize)) else {
        return ERR_SEC_PARAM;
    };
    t.anchors = new_anchors;
    t.evaluated = false;
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_trust_set_anchor_certificates_only(trust: *mut c_void, only: u8) -> i32 {
    if (trust as usize) <= 0x1000 {
        return ERR_SEC_PARAM;
    }
    let mut st = trust_store().lock().unwrap();
    let Some(t) = st.trusts.get_mut(&(trust as usize)) else {
        return ERR_SEC_PARAM;
    };
    t.anchors_only = only != 0;
    t.evaluated = false;
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_trust_set_verify_date(trust: *mut c_void, date: *const c_void) -> i32 {
    if (trust as usize) <= 0x1000 {
        return ERR_SEC_PARAM;
    }
    let verify_unix = if (date as usize) <= 0x1000 {
        None
    } else {
        let abs = cf_date_get_absolute_time(date);
        Some((abs + APPLE_EPOCH_OFFSET) as i64)
    };
    let mut st = trust_store().lock().unwrap();
    let Some(t) = st.trusts.get_mut(&(trust as usize)) else {
        return ERR_SEC_PARAM;
    };
    t.verify_unix = verify_unix;
    t.evaluated = false;
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_trust_set_options(trust: *mut c_void, _options: u32) -> i32 {
    if (trust as usize) <= 0x1000 {
        return ERR_SEC_PARAM;
    }
    let mut st = trust_store().lock().unwrap();
    if let Some(t) = st.trusts.get_mut(&(trust as usize)) {
        t.evaluated = false;
        ERR_SEC_SUCCESS
    } else {
        ERR_SEC_PARAM
    }
}

pub extern "C" fn sec_trust_evaluate(trust: *const c_void, result: *mut u32) -> i32 {
    if (trust as usize) <= 0x1000 {
        return ERR_SEC_PARAM;
    }
    let mut st = trust_store().lock().unwrap();
    let Some(t) = st.trusts.get_mut(&(trust as usize)) else {
        return ERR_SEC_PARAM;
    };
    let r = evaluate_trust_state(t);
    if !result.is_null() {
        unsafe { *result = r; }
    }
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_trust_get_trust_result(trust: *const c_void, result: *mut u32) -> i32 {
    if (trust as usize) <= 0x1000 {
        return ERR_SEC_PARAM;
    }
    let mut st = trust_store().lock().unwrap();
    let Some(t) = st.trusts.get_mut(&(trust as usize)) else {
        return ERR_SEC_PARAM;
    };
    let r = if t.evaluated { t.result } else { evaluate_trust_state(t) };
    if !result.is_null() {
        unsafe { *result = r; }
    }
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_trust_evaluate_with_error(
    trust: *const c_void,
    err_out: *mut *mut c_void,
) -> u8 {
    if !err_out.is_null() {
        unsafe { *err_out = std::ptr::null_mut(); }
    }
    if (trust as usize) <= 0x1000 {
        if !err_out.is_null() {
            unsafe { *err_out = make_cf_string("SecTrustEvaluateWithError: invalid trust"); }
        }
        return 0;
    }
    let (res, detail) = {
        let mut st = trust_store().lock().unwrap();
        let Some(t) = st.trusts.get_mut(&(trust as usize)) else {
            if !err_out.is_null() {
                unsafe { *err_out = make_cf_string("SecTrustEvaluateWithError: unknown trust"); }
            }
            return 0;
        };
        let r = evaluate_trust_state(t);
        (r, t.detail.clone())
    };
    if is_trusted_result(res) {
        1
    } else {
        if !err_out.is_null() {
            unsafe { *err_out = make_cf_string(&detail); }
        }
        0
    }
}

#[repr(C)]
struct AppleBlockLiteral {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    invoke: Option<extern "C" fn(*mut c_void, *const c_void, u8, *mut c_void)>,
    descriptor: *const c_void,
}

pub extern "C" fn sec_trust_evaluate_async_with_error(
    trust: *const c_void,
    _queue: *const c_void,
    result_block: *mut c_void,
) -> i32 {
    if (trust as usize) <= 0x1000 {
        return ERR_SEC_PARAM;
    }
    let mut err: *mut c_void = std::ptr::null_mut();
    let ok = sec_trust_evaluate_with_error(trust, &mut err);
    if (result_block as usize) > 0x1000 {
        let blk = unsafe { &*(result_block as *const AppleBlockLiteral) };
        if let Some(invoke) = blk.invoke {
            invoke(result_block, trust, ok, err);
        }
    }
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_trust_copy_result(trust: *const c_void) -> *mut c_void {
    if (trust as usize) <= 0x1000 {
        return std::ptr::null_mut();
    }
    let (res, detail) = {
        let mut st = trust_store().lock().unwrap();
        let Some(t) = st.trusts.get_mut(&(trust as usize)) else {
            return std::ptr::null_mut();
        };
        let r = if t.evaluated { t.result } else { evaluate_trust_state(t) };
        (r, t.detail.clone())
    };
    let dict = cf_dict_create_mutable(
        std::ptr::null(),
        0,
        &K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void,
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as *const c_void,
    );
    let val_i64 = res as i64;
    cf_dict_set_value(
        dict,
        make_cf_string("TrustResultValue"),
        cf_number_create(std::ptr::null(), 4, &val_i64 as *const i64 as *const c_void),
    );
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    let cf_now = cf_date_create(std::ptr::null(), now_unix - APPLE_EPOCH_OFFSET);
    cf_dict_set_value(dict, make_cf_string("TrustEvaluationDate"), cf_now);
    cf_dict_set_value(dict, make_cf_string("TrustResultDetails"), make_cf_array(&[]));
    if !detail.is_empty() {
        cf_dict_set_value(dict, make_cf_string("TrustResultMessage"), make_cf_string(&detail));
    }
    dict
}

pub extern "C" fn sec_trust_copy_certificate_chain(trust: *const c_void) -> *mut c_void {
    if (trust as usize) <= 0x1000 {
        return std::ptr::null_mut();
    }
    let certs = trust_store()
        .lock()
        .unwrap()
        .trusts
        .get(&(trust as usize))
        .map(|t| t.certs.clone())
        .unwrap_or_default();
    make_cf_array(&certs)
}

pub extern "C" fn sec_trust_get_certificate_count(trust: *const c_void) -> isize {
    if (trust as usize) <= 0x1000 {
        return 0;
    }
    trust_store()
        .lock()
        .unwrap()
        .trusts
        .get(&(trust as usize))
        .map(|t| t.certs.len() as isize)
        .unwrap_or(0)
}

pub extern "C" fn sec_trust_get_certificate_at_index(
    trust: *const c_void,
    index: isize,
) -> *const c_void {
    if (trust as usize) <= 0x1000 || index < 0 {
        return std::ptr::null();
    }
    trust_store()
        .lock()
        .unwrap()
        .trusts
        .get(&(trust as usize))
        .and_then(|t| t.certs.get(index as usize).copied())
        .map(|h| h as *const c_void)
        .unwrap_or(std::ptr::null())
}

pub extern "C" fn sec_trust_copy_exceptions(trust: *const c_void) -> *mut c_void {
    if (trust as usize) <= 0x1000 {
        return std::ptr::null_mut();
    }
    let existing = trust_store()
        .lock()
        .unwrap()
        .trusts
        .get(&(trust as usize))
        .and_then(|t| t.exceptions.clone());
    let bytes = existing.unwrap_or_else(|| b"obuntu-sec-trust-exception-v1".to_vec());
    cf_data_create(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize)
}

pub extern "C" fn sec_trust_set_exceptions(trust: *mut c_void, exceptions: *const c_void) -> u8 {
    if (trust as usize) <= 0x1000 {
        return 0;
    }
    let data = read_cf_data_bytes(exceptions);
    let mut st = trust_store().lock().unwrap();
    let Some(t) = st.trusts.get_mut(&(trust as usize)) else {
        return 0;
    };
    t.exceptions = data;
    t.evaluated = false;
    1
}

// --- System Anchor & Trust Settings APIs ---

pub extern "C" fn sec_trust_copy_anchor_certificates(out_anchors: *mut *mut c_void) -> i32 {
    if out_anchors.is_null() {
        return ERR_SEC_PARAM;
    }
    let roots: Vec<usize> = load_system_ca_roots().iter().map(|(h, _)| *h).collect();
    unsafe { *out_anchors = make_cf_array(&roots); }
    ERR_SEC_SUCCESS
}

pub extern "C" fn sec_trust_settings_copy_certificates(
    domain: u32,
    out_certs: *mut *mut c_void,
) -> i32 {
    if out_certs.is_null() {
        return ERR_SEC_PARAM;
    }
    if domain == K_SEC_TRUST_SETTINGS_DOMAIN_SYSTEM {
        let roots: Vec<usize> = load_system_ca_roots().iter().map(|(h, _)| *h).collect();
        unsafe { *out_certs = make_cf_array(&roots); }
        ERR_SEC_SUCCESS
    } else {
        unsafe { *out_certs = std::ptr::null_mut(); }
        ERR_SEC_NO_TRUST_SETTINGS
    }
}

pub extern "C" fn sec_trust_settings_copy_trust_settings(
    cert: *const c_void,
    domain: u32,
    out_settings: *mut *mut c_void,
) -> i32 {
    if out_settings.is_null() {
        return ERR_SEC_PARAM;
    }
    if domain == K_SEC_TRUST_SETTINGS_DOMAIN_SYSTEM {
        if is_system_ca_cert(cert) {
            // An empty CFArray in macOS Security.framework means unconditionally trusted.
            unsafe { *out_settings = make_cf_array(&[]); }
            ERR_SEC_SUCCESS
        } else {
            unsafe { *out_settings = std::ptr::null_mut(); }
            ERR_SEC_ITEM_NOT_FOUND
        }
    } else {
        unsafe { *out_settings = std::ptr::null_mut(); }
        ERR_SEC_NO_TRUST_SETTINGS
    }
}

pub extern "C" fn sec_copy_error_message_string(status: i32, _reserved: *mut c_void) -> *mut c_void {
    let msg = match status {
        0 => "No error.",
        -4 => "Function or operation not implemented.",
        -50 => "One or more parameters passed to a function were not valid.",
        -25263 => "No Trust Settings were found.",
        -25291 => "No keychain is available.",
        -25293 => "The user name or passphrase you entered is not correct.",
        -25299 => "The specified item already exists in the keychain.",
        -25300 => "The specified item could not be found in the keychain.",
        -25308 => "User interaction is not allowed.",
        -26275 => "Unable to decode the provided data.",
        -67843 => "Certificate is not trusted.",
        _ => "Security framework error.",
    };
    make_cf_string(msg)
}

pub extern "C" fn sec_certificate_copy_common_name(
    cert: *const c_void,
    common_name: *mut *mut c_void,
) -> i32 {
    if common_name.is_null() || cert.is_null() {
        return ERR_SEC_PARAM;
    }
    let summary = crate::sec_keys::sec_certificate_copy_subject_summary(cert);
    unsafe { *common_name = summary; }
    ERR_SEC_SUCCESS
}

pub fn register_sec_trust_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, usize)] = &[
        ("_SecCertificateGetTypeID", sec_certificate_get_type_id as *const () as usize),
        ("_SecCertificateCopyCommonName", sec_certificate_copy_common_name as *const () as usize),
        ("_SecPolicyGetTypeID", sec_policy_get_type_id as *const () as usize),
        ("_SecPolicyCreateSSL", sec_policy_create_ssl as *const () as usize),
        ("_SecPolicyCreateBasicX509", sec_policy_create_basic_x509 as *const () as usize),
        ("_SecPolicyCopyProperties", sec_policy_copy_properties as *const () as usize),
        ("_SecTrustGetTypeID", sec_trust_get_type_id as *const () as usize),
        ("_SecTrustCreateWithCertificates", sec_trust_create_with_certificates as *const () as usize),
        ("_SecTrustEvaluate", sec_trust_evaluate as *const () as usize),
        ("_SecTrustEvaluateWithError", sec_trust_evaluate_with_error as *const () as usize),
        ("_SecTrustEvaluateAsyncWithError", sec_trust_evaluate_async_with_error as *const () as usize),
        ("_SecTrustGetTrustResult", sec_trust_get_trust_result as *const () as usize),
        ("_SecTrustCopyResult", sec_trust_copy_result as *const () as usize),
        ("_SecTrustSetAnchorCertificates", sec_trust_set_anchor_certificates as *const () as usize),
        ("_SecTrustSetAnchorCertificatesOnly", sec_trust_set_anchor_certificates_only as *const () as usize),
        ("_SecTrustSetPolicies", sec_trust_set_policies as *const () as usize),
        ("_SecTrustSetVerifyDate", sec_trust_set_verify_date as *const () as usize),
        ("_SecTrustSetOptions", sec_trust_set_options as *const () as usize),
        ("_SecTrustCopyCertificateChain", sec_trust_copy_certificate_chain as *const () as usize),
        ("_SecTrustGetCertificateCount", sec_trust_get_certificate_count as *const () as usize),
        ("_SecTrustGetCertificateAtIndex", sec_trust_get_certificate_at_index as *const () as usize),
        ("_SecTrustCopyAnchorCertificates", sec_trust_copy_anchor_certificates as *const () as usize),
        ("_SecTrustCopyExceptions", sec_trust_copy_exceptions as *const () as usize),
        ("_SecTrustSetExceptions", sec_trust_set_exceptions as *const () as usize),
        ("_SecTrustSettingsCopyCertificates", sec_trust_settings_copy_certificates as *const () as usize),
        ("_SecTrustSettingsCopyTrustSettings", sec_trust_settings_copy_trust_settings as *const () as usize),
        ("_SecCopyErrorMessageString", sec_copy_error_message_string as *const () as usize),
    ];
    for &(k, v) in entries {
        syms.insert(k, v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keychain::sec_certificate_create_with_data;
    use crate::register_symbols;
    use crate::sec_keys::sec_certificate_copy_data;
    use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

    static BLOCK_CALLED: AtomicBool = AtomicBool::new(false);
    static BLOCK_RESULT: AtomicU8 = AtomicU8::new(255);

    extern "C" fn test_async_block_invoke(
        _block: *mut c_void,
        _trust: *const c_void,
        ok: u8,
        _err: *mut c_void,
    ) {
        BLOCK_CALLED.store(true, Ordering::SeqCst);
        BLOCK_RESULT.store(ok, Ordering::SeqCst);
    }

    #[test]
    fn sec_trust_verifies_real_system_ca_roots_and_all_apis_work() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        for req in [
            "_SecTrustCreateWithCertificates",
            "_SecTrustEvaluate",
            "_SecTrustEvaluateWithError",
            "_SecTrustEvaluateAsyncWithError",
            "_SecTrustSetAnchorCertificates",
            "_SecTrustSetAnchorCertificatesOnly",
            "_SecTrustSetPolicies",
            "_SecTrustCopyResult",
            "_SecTrustCopyCertificateChain",
            "_SecTrustGetCertificateCount",
            "_SecTrustGetCertificateAtIndex",
            "_SecTrustCopyAnchorCertificates",
            "_SecTrustCopyExceptions",
            "_SecTrustSetExceptions",
            "_SecCertificateCreateWithData",
            "_SecCertificateCopyData",
            "_SecPolicyCreateSSL",
            "_SecTrustSettingsCopyTrustSettings",
            "_SecTrustSettingsCopyCertificates",
            "_SecTrustGetTrustResult",
            "_SecPolicyCopyProperties",
        ] {
            assert!(syms.contains_key(req), "missing Security symbol {req}");
        }

        // 1. System CA anchors loaded from /etc/ssl/certs/ca-certificates.crt
        let mut anchors: *mut c_void = std::ptr::null_mut();
        assert_eq!(sec_trust_copy_anchor_certificates(&mut anchors), ERR_SEC_SUCCESS);
        assert!(!anchors.is_null());
        let anchor_count = cf_array_get_count(anchors);
        assert!(anchor_count > 10, "expected Ubuntu system CA roots, got {anchor_count}");

        // 2. TrustSettings for System domain returns roots & empty array (= unconditional trust)
        let mut sys_certs: *mut c_void = std::ptr::null_mut();
        assert_eq!(
            sec_trust_settings_copy_certificates(K_SEC_TRUST_SETTINGS_DOMAIN_SYSTEM, &mut sys_certs),
            ERR_SEC_SUCCESS
        );
        assert_eq!(cf_array_get_count(sys_certs), anchor_count);
        let root0 = cf_array_get_value_at_index(anchors, 0);
        assert!(!root0.is_null());
        let mut root0_settings: *mut c_void = std::ptr::null_mut();
        assert_eq!(
            sec_trust_settings_copy_trust_settings(
                root0,
                K_SEC_TRUST_SETTINGS_DOMAIN_SYSTEM,
                &mut root0_settings
            ),
            ERR_SEC_SUCCESS
        );
        assert!(!root0_settings.is_null());
        assert_eq!(cf_array_get_count(root0_settings), 0);

        // User domain has no custom trust settings
        let mut user_certs: *mut c_void = std::ptr::null_mut();
        assert_eq!(sec_trust_settings_copy_certificates(0, &mut user_certs), ERR_SEC_NO_TRUST_SETTINGS);
        assert!(user_certs.is_null());

        // 3. Round-trip SecCertificateCopyData -> SecCertificateCreateWithData on a real CA root
        let root0_der = sec_certificate_copy_data(root0);
        assert!(cf_data_get_length(root0_der) > 100);
        let cloned_cert = sec_certificate_create_with_data(std::ptr::null(), root0_der);
        assert!(!cloned_cert.is_null());

        // 4. Verify real system root via OpenSSL 3 against system CA store -> trusted!
        let policy_basic = sec_policy_create_basic_x509();
        let props = sec_policy_copy_properties(policy_basic);
        assert!(!props.is_null());

        let mut trust: *mut c_void = std::ptr::null_mut();
        assert_eq!(
            sec_trust_create_with_certificates(cloned_cert, policy_basic, &mut trust),
            ERR_SEC_SUCCESS
        );
        assert_eq!(sec_trust_get_certificate_count(trust), 1);
        assert_eq!(sec_trust_get_certificate_at_index(trust, 0), cloned_cert as *const c_void);
        assert!(sec_trust_get_certificate_at_index(trust, 5).is_null());

        let mut eval_res = 0u32;
        assert_eq!(sec_trust_evaluate(trust, &mut eval_res), ERR_SEC_SUCCESS);
        assert_eq!(eval_res, K_SEC_TRUST_RESULT_UNSPECIFIED);

        let mut err_out: *mut c_void = std::ptr::null_mut();
        assert_eq!(sec_trust_evaluate_with_error(trust, &mut err_out), 1);
        assert!(err_out.is_null());

        // SecTrustCopyResult returns dictionary
        let res_dict = sec_trust_copy_result(trust);
        assert!(!res_dict.is_null());

        // 5. Restrict to empty custom anchors only -> must FAIL verification cleanly!
        assert_eq!(sec_trust_set_anchor_certificates_only(trust, 1), ERR_SEC_SUCCESS);
        assert_eq!(sec_trust_set_anchor_certificates(trust, std::ptr::null()), ERR_SEC_SUCCESS);
        let mut fail_err: *mut c_void = std::ptr::null_mut();
        assert_eq!(sec_trust_evaluate_with_error(trust, &mut fail_err), 0);
        assert!(!fail_err.is_null());

        // 6. Add cloned_cert as custom anchor -> trusted again!
        assert_eq!(sec_trust_set_anchor_certificates(trust, cloned_cert), ERR_SEC_SUCCESS);
        let mut ok_err: *mut c_void = std::ptr::null_mut();
        assert_eq!(sec_trust_evaluate_with_error(trust, &mut ok_err), 1);
        assert!(ok_err.is_null());

        // 7. SSL policy with mismatched hostname -> fails; SecTrustCopyExceptions + SetExceptions -> proceeds!
        let bad_host = make_cf_string("nonexistent.invalid.example");
        let ssl_policy = sec_policy_create_ssl(1, bad_host);
        assert_eq!(sec_trust_set_policies(trust, ssl_policy), ERR_SEC_SUCCESS);
        assert_eq!(sec_trust_evaluate_with_error(trust, std::ptr::null_mut()), 0);

        let exc = sec_trust_copy_exceptions(trust);
        assert!(!exc.is_null());
        assert_eq!(sec_trust_set_exceptions(trust, exc), 1);
        let mut exc_res = 0u32;
        assert_eq!(sec_trust_evaluate(trust, &mut exc_res), ERR_SEC_SUCCESS);
        assert_eq!(exc_res, K_SEC_TRUST_RESULT_PROCEED);

        // 8. SecTrustEvaluateAsyncWithError invokes Apple Block callback
        BLOCK_CALLED.store(false, Ordering::SeqCst);
        BLOCK_RESULT.store(255, Ordering::SeqCst);
        let mut blk = AppleBlockLiteral {
            isa: std::ptr::null(),
            flags: 0,
            reserved: 0,
            invoke: Some(test_async_block_invoke),
            descriptor: std::ptr::null(),
        };
        assert_eq!(
            sec_trust_evaluate_async_with_error(
                trust,
                std::ptr::null(),
                &mut blk as *mut _ as *mut c_void
            ),
            ERR_SEC_SUCCESS
        );
        assert!(BLOCK_CALLED.load(Ordering::SeqCst));
        assert_eq!(BLOCK_RESULT.load(Ordering::SeqCst), 1);
    }
}
