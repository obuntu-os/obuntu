//! Certificates, policies, and trust evaluation against Ubuntu's CA store
//! (`/etc/ssl/certs`) through libcrypto.

use super::key::{self, Key};
use super::ossl::*;
use super::{set_error, OK, PARAM};
use crate::frameworks::corefoundation::cf::sec_bridge as cf;
use crate::frameworks::corefoundation::cf::external::{self, ExtObj, VTable, TID_SEC_CERT, TID_SEC_POLICY, TID_SEC_TRUST};
use crate::frameworks::corefoundation::cf::CFTypeRef;
use std::sync::Mutex;

const PROCEED: u32 = 1;
const UNSPECIFIED: u32 = 4;
const RECOVERABLE: u32 = 5;
const FATAL: u32 = 6;

pub struct Cert {
    pub x509: P,
    pub der: Vec<u8>,
}
unsafe impl Send for Cert {}
unsafe impl Sync for Cert {}
impl Drop for Cert {
    fn drop(&mut self) {
        if !self.x509.is_null() {
            unsafe { X509_free(self.x509) };
            self.x509 = std::ptr::null_mut();
        }
    }
}

#[derive(Clone)]
pub enum PolicyKind {
    Basic,
    Ssl { server: bool, host: Option<String> },
}
pub struct Policy {
    pub kind: PolicyKind,
}

struct TrustInner {
    certs: Vec<CFTypeRef>,
    policy: PolicyKind,
    anchors: Vec<CFTypeRef>,
    anchors_only: bool,
    verify_unix: Option<i64>,
    result: u32,
    evaluated: bool,
    detail: String,
}
pub struct Trust(Mutex<TrustInner>);

static CERT_VT: VTable = VTable {
    drop_fn: |p| unsafe { drop(Box::from_raw(p as *mut ExtObj<Cert>)) },
    describe: |p| get_cert(p).map(|c| format!("<SecCertificate {} bytes>", c.der.len())).unwrap_or_else(|| "<SecCertificate>".into()),
};
static POLICY_VT: VTable = VTable {
    drop_fn: |p| unsafe { drop(Box::from_raw(p as *mut ExtObj<Policy>)) },
    describe: |_| "<SecPolicy>".into(),
};
static TRUST_VT: VTable = VTable {
    drop_fn: drop_trust,
    describe: |_| "<SecTrust>".into(),
};

unsafe fn drop_trust(p: CFTypeRef) {
    let obj = Box::from_raw(p as *mut ExtObj<Trust>);
    let taken = obj.value.0.lock().ok().map(|mut inner| {
        let certs = std::mem::take(&mut inner.certs);
        let anchors = std::mem::take(&mut inner.anchors);
        (certs, anchors)
    });
    if let Some((certs, anchors)) = taken {
        for c in certs.iter().chain(anchors.iter()) {
            cf::drop_cf(*c);
        }
    }
}

pub fn get_cert(p: CFTypeRef) -> Option<&'static Cert> {
    external::borrow(p, TID_SEC_CERT)
}
pub fn get_policy(p: CFTypeRef) -> Option<&'static Policy> {
    external::borrow(p, TID_SEC_POLICY)
}
fn get_trust(p: CFTypeRef) -> Option<&'static Trust> {
    external::borrow(p, TID_SEC_TRUST)
}

pub fn cert_from_der(der: Vec<u8>) -> Option<CFTypeRef> {
    let x509 = d2i(d2i_X509, &der);
    if x509.is_null() {
        return None;
    }
    Some(external::alloc(TID_SEC_CERT, &CERT_VT, Cert { x509, der }))
}

fn policy_obj(kind: PolicyKind) -> CFTypeRef {
    external::alloc(TID_SEC_POLICY, &POLICY_VT, Policy { kind })
}

pub fn apple_ssl_policy() -> CFTypeRef {
    static CELL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let cur = CELL.load(std::sync::atomic::Ordering::Acquire);
    if cur != 0 {
        return cur as CFTypeRef;
    }
    let p = external::alloc_immortal(TID_SEC_POLICY, &POLICY_VT, Policy { kind: PolicyKind::Ssl { server: true, host: None } });
    let _ = CELL.compare_exchange(0, p as u64, std::sync::atomic::Ordering::Release, std::sync::atomic::Ordering::Acquire);
    CELL.load(std::sync::atomic::Ordering::Acquire) as CFTypeRef
}

fn put(d: CFTypeRef, key: &str, v: CFTypeRef) {
    let k = cf::str_new(key);
    cf::dict_set(d, k, v);
    cf::drop_cf(k);
    cf::drop_cf(v);
}

fn certs_of(certificates: CFTypeRef) -> Vec<CFTypeRef> {
    if get_cert(certificates).is_some() {
        return vec![cf::keep(certificates)];
    }
    cf::array_get(certificates).unwrap_or_default().into_iter().filter(|c| get_cert(*c).is_some()).map(cf::keep).collect()
}
fn policy_of(policies: CFTypeRef) -> PolicyKind {
    if let Some(p) = get_policy(policies) {
        return p.kind.clone();
    }
    if let Some(arr) = cf::array_get(policies) {
        for p in arr {
            if let Some(pol) = get_policy(p) {
                return pol.kind.clone();
            }
        }
    }
    PolicyKind::Basic
}

fn evaluate(t: &mut TrustInner) -> u32 {
    if t.certs.is_empty() {
        t.result = FATAL;
        t.detail = "no certificate".into();
        t.evaluated = true;
        return t.result;
    }
    let store = unsafe { X509_STORE_new() };
    if store.is_null() {
        t.result = FATAL;
        t.detail = "X509_STORE_new failed".into();
        t.evaluated = true;
        return t.result;
    }
    if !t.anchors_only {
        unsafe {
            X509_STORE_set_default_paths(store);
            X509_STORE_load_locations(store, b"/etc/ssl/certs/ca-certificates.crt\0".as_ptr(), b"/etc/ssl/certs\0".as_ptr());
        }
    }
    for a in &t.anchors {
        if let Some(c) = get_cert(*a) {
            unsafe { X509_STORE_add_cert(store, c.x509) };
        }
    }
    let leaf = get_cert(t.certs[0]).map(|c| c.x509).unwrap_or(std::ptr::null_mut());
    let chain = unsafe { OPENSSL_sk_new_null() };
    for c in t.certs.iter().skip(1) {
        if let Some(cert) = get_cert(*c) {
            unsafe { OPENSSL_sk_push(chain, cert.x509) };
        }
    }
    let ctx = unsafe { X509_STORE_CTX_new() };
    let init = unsafe { X509_STORE_CTX_init(ctx, store, leaf, chain) };
    if init == 1 {
        let param = unsafe { X509_STORE_CTX_get0_param(ctx) };
        if let PolicyKind::Ssl { host: Some(host), .. } = &t.policy {
            let c = std::ffi::CString::new(host.clone()).unwrap_or_else(|_| std::ffi::CString::new("").unwrap());
            unsafe { X509_VERIFY_PARAM_set1_host(param, c.as_ptr() as *const u8, host.len()) };
        }
        if let Some(unix) = t.verify_unix {
            unsafe { X509_VERIFY_PARAM_set_time(param, unix) };
        }
        let ok = unsafe { X509_verify_cert(ctx) } == 1;
        let err = unsafe { X509_STORE_CTX_get_error(ctx) };
        t.detail = cstr(unsafe { X509_verify_cert_error_string(err as i64) });
        t.result = if ok { UNSPECIFIED } else { RECOVERABLE };
    } else {
        t.result = FATAL;
        t.detail = "X509_STORE_CTX_init failed".into();
    }
    unsafe {
        X509_STORE_CTX_free(ctx);
        OPENSSL_sk_free(chain);
        X509_STORE_free(store);
    }
    t.evaluated = true;
    t.result
}

fn trusted(result: u32) -> bool {
    result == PROCEED || result == UNSPECIFIED
}

unsafe extern "C" fn sec_certificate_get_type_id() -> usize {
    TID_SEC_CERT as usize
}
unsafe extern "C" fn sec_certificate_create_with_data(_a: CFTypeRef, data: CFTypeRef) -> CFTypeRef {
    cf::data_get(data).and_then(cert_from_der).unwrap_or(std::ptr::null())
}
unsafe extern "C" fn sec_certificate_copy_data(cert: CFTypeRef) -> CFTypeRef {
    get_cert(cert).map(|c| cf::data_new(&c.der)).unwrap_or(std::ptr::null())
}
unsafe extern "C" fn sec_certificate_copy_subject_summary(cert: CFTypeRef) -> CFTypeRef {
    let Some(c) = get_cert(cert) else { return std::ptr::null() };
    cf::str_new(&name_text(unsafe { X509_get_subject_name(c.x509) }))
}
unsafe extern "C" fn sec_certificate_copy_key(cert: CFTypeRef) -> CFTypeRef {
    let Some(c) = get_cert(cert) else { return std::ptr::null() };
    let pkey = unsafe { X509_get_pubkey(c.x509) };
    if pkey.is_null() {
        return std::ptr::null();
    }
    key::wrap(Key { pkey, private: false })
}
unsafe extern "C" fn sec_certificate_copy_values(cert: CFTypeRef, keys: CFTypeRef, err: *mut CFTypeRef) -> CFTypeRef {
    let Some(c) = get_cert(cert) else {
        set_error(err, PARAM as i64, "SecCertificateCopyValues");
        return std::ptr::null();
    };
    let subject = name_text(unsafe { X509_get_subject_name(c.x509) });
    let issuer = name_text(unsafe { X509_get_issuer_name(c.x509) });
    let all = [("X509V1SubjectName", subject), ("X509V1IssuerName", issuer), ("2.5.4.10", String::new()), ("2.5.4.11", String::new())];
    let want: Option<Vec<String>> = cf::array_get(keys).map(|a| a.iter().filter_map(|k| cf::str_get(*k)).collect());
    let d = cf::dict_new();
    for (oid, text) in all {
        if text.is_empty() && oid.starts_with("2.") {
            continue;
        }
        if let Some(w) = &want {
            if !w.iter().any(|k| k == oid) {
                continue;
            }
        }
        let inner = cf::dict_new();
        put(inner, "label", cf::str_new(oid));
        put(inner, "value", cf::str_new(&text));
        put(d, oid, inner);
    }
    d
}

unsafe extern "C" fn sec_policy_get_type_id() -> usize {
    TID_SEC_POLICY as usize
}
unsafe extern "C" fn sec_policy_create_ssl(server: u8, hostname: CFTypeRef) -> CFTypeRef {
    policy_obj(PolicyKind::Ssl { server: server != 0, host: cf::str_get(hostname).filter(|s| !s.is_empty()) })
}
unsafe extern "C" fn sec_policy_create_basic() -> CFTypeRef {
    policy_obj(PolicyKind::Basic)
}
unsafe extern "C" fn sec_policy_copy_properties(policy: CFTypeRef) -> CFTypeRef {
    let Some(p) = get_policy(policy) else { return std::ptr::null() };
    let d = cf::dict_new();
    let (oid, name) = match &p.kind {
        PolicyKind::Ssl { .. } => ("1.2.840.113635.100.1.3", "SSL"),
        PolicyKind::Basic => ("1.2.840.113635.100.1.2", "BasicX509"),
    };
    put(d, "oid", cf::str_new(oid));
    put(d, "name", cf::str_new(name));
    d
}

unsafe extern "C" fn sec_trust_create(certs: CFTypeRef, policies: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return PARAM;
    }
    let list = certs_of(certs);
    if list.is_empty() {
        unsafe { *out = std::ptr::null() };
        return PARAM;
    }
    let trust = Trust(Mutex::new(TrustInner {
        certs: list,
        policy: policy_of(policies),
        anchors: Vec::new(),
        anchors_only: false,
        verify_unix: None,
        result: 0,
        evaluated: false,
        detail: String::new(),
    }));
    unsafe { *out = external::alloc(TID_SEC_TRUST, &TRUST_VT, trust) };
    OK
}
fn with_trust<T>(p: CFTypeRef, f: impl FnOnce(&mut TrustInner) -> T) -> Option<T> {
    get_trust(p).and_then(|t| t.0.lock().ok().map(|mut g| f(&mut g)))
}
unsafe extern "C" fn sec_trust_set_anchors(trust: CFTypeRef, anchors: CFTypeRef) -> i32 {
    let Some(()) = with_trust(trust, |t| {
        for a in &t.anchors {
            cf::drop_cf(*a);
        }
        t.anchors = cf::array_get(anchors).unwrap_or_default().into_iter().filter(|c| get_cert(*c).is_some()).map(cf::keep).collect();
        t.evaluated = false;
    }) else {
        return PARAM;
    };
    OK
}
unsafe extern "C" fn sec_trust_set_anchors_only(trust: CFTypeRef, only: u8) -> i32 {
    with_trust(trust, |t| {
        t.anchors_only = only != 0;
        t.evaluated = false;
    })
    .map(|_| OK)
    .unwrap_or(PARAM)
}
unsafe extern "C" fn sec_trust_set_verify_date(trust: CFTypeRef, date: CFTypeRef) -> i32 {
    let Some(abs) = cf::absolute_time(date) else { return PARAM };
    let unix = (abs + 978307200.0) as i64;
    with_trust(trust, |t| {
        t.verify_unix = Some(unix);
        t.evaluated = false;
    })
    .map(|_| OK)
    .unwrap_or(PARAM)
}
unsafe extern "C" fn sec_trust_set_options(trust: CFTypeRef, _opts: u32) -> i32 {
    with_trust(trust, |t| t.evaluated = false).map(|_| OK).unwrap_or(PARAM)
}
unsafe extern "C" fn sec_trust_evaluate(trust: CFTypeRef, result: *mut u32) -> i32 {
    let Some(r) = with_trust(trust, |t| evaluate(t)) else { return PARAM };
    if !result.is_null() {
        unsafe { *result = r };
    }
    OK
}
unsafe extern "C" fn sec_trust_evaluate_with_error(trust: CFTypeRef, err: *mut CFTypeRef) -> u8 {
    let Some((r, detail)) = with_trust(trust, |t| {
        let r = evaluate(t);
        (r, t.detail.clone())
    }) else {
        set_error(err, PARAM as i64, "SecTrustEvaluateWithError");
        return 0;
    };
    if trusted(r) {
        if !err.is_null() {
            unsafe { *err = std::ptr::null() };
        }
        1
    } else {
        set_error(err, super::NOT_TRUSTED as i64, &detail);
        0
    }
}
unsafe extern "C" fn sec_trust_get_result(trust: CFTypeRef, result: *mut u32) -> i32 {
    let Some(r) = with_trust(trust, |t| if t.evaluated { t.result } else { evaluate(t) }) else { return PARAM };
    if !result.is_null() {
        unsafe { *result = r };
    }
    OK
}
unsafe extern "C" fn sec_trust_copy_chain(trust: CFTypeRef) -> CFTypeRef {
    with_trust(trust, |t| cf::array_new(&t.certs)).unwrap_or(std::ptr::null())
}
unsafe extern "C" fn sec_trust_get_count(trust: CFTypeRef) -> i64 {
    with_trust(trust, |t| t.certs.len() as i64).unwrap_or(0)
}
unsafe extern "C" fn sec_trust_get_at(trust: CFTypeRef, index: i64) -> CFTypeRef {
    with_trust(trust, |t| t.certs.get(index as usize).copied().unwrap_or(std::ptr::null())).unwrap_or(std::ptr::null())
}
unsafe extern "C" fn sec_trust_settings_copy_certs(_domain: u32, out: *mut CFTypeRef) -> i32 {
    if !out.is_null() {
        unsafe { *out = cf::array_new(&[]) };
    }
    OK
}
unsafe extern "C" fn sec_trust_settings_copy(_cert: CFTypeRef, _domain: u32, out: *mut CFTypeRef) -> i32 {
    if !out.is_null() {
        unsafe { *out = cf::array_new(&[]) };
    }
    OK
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    Some(match n {
        "SecCertificateGetTypeID" => sec_certificate_get_type_id as u64,
        "SecCertificateCreateWithData" => sec_certificate_create_with_data as u64,
        "SecCertificateCopyData" => sec_certificate_copy_data as u64,
        "SecCertificateCopySubjectSummary" => sec_certificate_copy_subject_summary as u64,
        "SecCertificateCopyKey" => sec_certificate_copy_key as u64,
        "SecCertificateCopyValues" => sec_certificate_copy_values as u64,
        "SecPolicyGetTypeID" => sec_policy_get_type_id as u64,
        "SecPolicyCreateSSL" => sec_policy_create_ssl as u64,
        "SecPolicyCreateBasicX509" => sec_policy_create_basic as u64,
        "SecPolicyCopyProperties" => sec_policy_copy_properties as u64,
        "SecTrustCreateWithCertificates" => sec_trust_create as u64,
        "SecTrustSetAnchorCertificates" => sec_trust_set_anchors as u64,
        "SecTrustSetAnchorCertificatesOnly" => sec_trust_set_anchors_only as u64,
        "SecTrustSetVerifyDate" => sec_trust_set_verify_date as u64,
        "SecTrustSetOptions" => sec_trust_set_options as u64,
        "SecTrustEvaluate" => sec_trust_evaluate as u64,
        "SecTrustEvaluateWithError" => sec_trust_evaluate_with_error as u64,
        "SecTrustGetTrustResult" => sec_trust_get_result as u64,
        "SecTrustCopyCertificateChain" => sec_trust_copy_chain as u64,
        "SecTrustGetCertificateCount" => sec_trust_get_count as u64,
        "SecTrustGetCertificateAtIndex" => sec_trust_get_at as u64,
        "SecTrustSettingsCopyCertificates" => sec_trust_settings_copy_certs as u64,
        "SecTrustSettingsCopyTrustSettings" => sec_trust_settings_copy as u64,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pem_certs() -> Vec<Vec<u8>> {
        let text = std::fs::read_to_string("/etc/ssl/certs/ca-certificates.crt").unwrap_or_default();
        let mut out = Vec::new();
        for block in text.split("-----END CERTIFICATE-----") {
            let Some(start) = block.find("-----BEGIN CERTIFICATE-----") else { continue };
            let b64: String = block[start + "-----BEGIN CERTIFICATE-----".len()..].chars().filter(|c| !c.is_whitespace()).collect();
            if let Some(der) = b64_decode(&b64) {
                if der.len() > 32 {
                    out.push(der);
                }
            }
            if out.len() == 4 {
                break;
            }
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
        let mut o = Vec::new();
        let mut i = 0;
        while i + 4 <= bytes.len() {
            let (a, b, c, d) = (val(bytes[i])?, val(bytes[i + 1])?, if bytes[i + 2] == b'=' { 0 } else { val(bytes[i + 2])? }, if bytes[i + 3] == b'=' { 0 } else { val(bytes[i + 3])? });
            o.push((a << 2) | (b >> 4));
            if bytes[i + 2] != b'=' {
                o.push((b << 4) | (c >> 2));
            }
            if bytes[i + 3] != b'=' {
                o.push((c << 6) | d);
            }
            i += 4;
        }
        Some(o)
    }

    #[test]
    fn system_ca_parses_and_trusts_as_its_own_anchor() {
        let ders = pem_certs();
        assert!(!ders.is_empty(), "Ubuntu CA bundle");
        let cert = cert_from_der(ders[0].clone()).expect("der");
        let summary = unsafe { sec_certificate_copy_subject_summary(cert) };
        assert!(cf::str_get(summary).unwrap_or_default().len() > 0);
        cf::drop_cf(summary);
        let mut trust = std::ptr::null();
        let policy = unsafe { sec_policy_create_basic() };
        assert_eq!(unsafe { sec_trust_create(cert, policy, &mut trust) }, 0);
        let anchors = cf::array_new(&[cert]);
        assert_eq!(unsafe { sec_trust_set_anchors(trust, anchors) }, 0);
        assert_eq!(unsafe { sec_trust_set_anchors_only(trust, 1) }, 0);
        let mut err = std::ptr::null();
        assert_eq!(unsafe { sec_trust_evaluate_with_error(trust, &mut err) }, 1, "self-anchored CA should verify");
        cf::drop_cf(anchors);
        cf::drop_cf(policy);
        cf::drop_cf(trust);
        cf::drop_cf(cert);
    }
}
