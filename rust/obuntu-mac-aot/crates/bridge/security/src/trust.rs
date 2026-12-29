//! `SecPolicy`, `SecTrust` and `SecTrustSettings`: path validation by OpenSSL against the
//! system's roots or the app's own anchors.

use crate::cf::{self, CFRef, Dict, APPLE_EPOCH};
use crate::certificate;
use crate::key::Key;
use crate::object::{self, Kind};
use crate::ossl::{self, Owned};
use crate::status;
use obuntu_abi_darwin::{guest_call, sync};
use std::ffi::{c_void, CStr, CString};

pub const RESULT_PROCEED: u32 = 1;
pub const RESULT_UNSPECIFIED: u32 = 4;
pub const RESULT_RECOVERABLE_FAILURE: u32 = 5;
pub const RESULT_FATAL_FAILURE: u32 = 6;

const SSL_OID: &str = "1.2.840.113635.100.1.3";
const BASIC_OID: &str = "1.2.840.113635.100.1.2";

// Verification flags of X509_VERIFY_PARAM.
const PARTIAL_CHAIN: std::ffi::c_ulong = 0x80000;
const NO_CHECK_TIME: std::ffi::c_ulong = 0x200000;
// SecTrustOptionFlags.
const OPTION_ALLOW_EXPIRED: i64 = 0x01;
const OPTION_LEAF_IS_CA: i64 = 0x02;
const OPTION_ALLOW_EXPIRED_ROOT: i64 = 0x08;
const OPTION_IMPLICIT_ANCHORS: i64 = 0x40;

const EXCEPTION_MAGIC: &[u8] = b"obuntu-trust-exception-1";

// --- Policies ---

fn policy(oid: &str, server: bool, host: Option<String>) -> CFRef {
    let p = object::new(Kind::Policy);
    p.put("oid", cf::string(oid)).put("server", cf::boolean(server));
    if let Some(host) = host {
        p.put("host", cf::string(&host));
    }
    p.0
}

pub extern "C" fn sec_policy_get_type_id() -> usize {
    Kind::Policy.type_id()
}

pub extern "C" fn sec_policy_create_ssl(server: u8, hostname: CFRef) -> CFRef {
    policy(SSL_OID, server != 0, cf::read_string(hostname).filter(|h| !h.is_empty()))
}

pub extern "C" fn sec_policy_create_basic_x509() -> CFRef {
    policy(BASIC_OID, false, None)
}

pub extern "C" fn sec_policy_copy_properties(p: CFRef) -> CFRef {
    let Some(oid) = object::text(p, Kind::Policy, "oid") else { return std::ptr::null() };
    let d = Dict::new();
    d.put("SecPolicyOid", cf::string(&oid));
    if let Some(host) = object::text(p, Kind::Policy, "host") {
        d.put("SecPolicyName", cf::string(&host));
    }
    if oid == SSL_OID {
        let client = !cf::read_bool(object::field(p, Kind::Policy, "server"));
        d.put("SecPolicyClient", cf::boolean(client));
    }
    d.0
}

/// The policies in a single policy or an array of them.
fn policy_list(policies: CFRef) -> Vec<CFRef> {
    if object::is(policies, Kind::Policy) {
        return vec![policies];
    }
    cf::read_array(policies).unwrap_or_default().into_iter().filter(|&p| object::is(p, Kind::Policy)).collect()
}

fn certificate_list(certificates: CFRef) -> Vec<CFRef> {
    if object::is(certificates, Kind::Certificate) {
        return vec![certificates];
    }
    cf::read_array(certificates).unwrap_or_default().into_iter().filter(|&c| object::is(c, Kind::Certificate)).collect()
}

// --- Trust objects ---

fn get(trust: CFRef, name: &str) -> CFRef {
    object::field(trust, Kind::Trust, name)
}

fn set(trust: CFRef, name: &str, value: CFRef) {
    Dict(trust).put(name, value);
}

/// Changing what is evaluated discards the earlier result.
fn invalidate(trust: CFRef) {
    set(trust, "result", cf::number(0));
}

pub fn certificates(trust: CFRef) -> Vec<CFRef> {
    cf::read_array(get(trust, "certificates")).unwrap_or_default()
}

pub fn create(certificates: &[CFRef], policies: &[CFRef]) -> CFRef {
    let trust = object::new(Kind::Trust);
    trust.put("certificates", cf::array(certificates)).put("policies", cf::array(policies));
    trust.0
}

pub struct Outcome {
    pub result: u32,
    /// The chain from the leaf towards the root that was built.
    pub chain: Vec<Vec<u8>>,
    pub error: i32,
    pub message: String,
}

impl Outcome {
    pub fn trusted(&self) -> bool {
        matches!(self.result, RESULT_PROCEED | RESULT_UNSPECIFIED)
    }

    fn fatal(message: &str) -> Outcome {
        Outcome { result: RESULT_FATAL_FAILURE, chain: Vec::new(), error: status::NOT_TRUSTED, message: message.to_owned() }
    }
}

/// The exception cookie of a chain: it names the exact leaf it was made for.
fn exception_for(leaf: &[u8]) -> Vec<u8> {
    [EXCEPTION_MAGIC, &ossl::sha256(leaf)].concat()
}

fn status_of_verify_error(code: i32) -> i32 {
    match code {
        9 => status::CERTIFICATE_NOT_VALID_YET,
        10 => status::CERTIFICATE_EXPIRED,
        62 | 64 => status::HOSTNAME_MISMATCH,
        _ => status::NOT_TRUSTED,
    }
}

/// What a path validation needs besides the certificates.
pub struct Request<'a> {
    pub chain: &'a [Vec<u8>],
    /// Anchors the caller supplies.
    pub anchors: &'a [Vec<u8>],
    /// Whether the system's roots count as anchors too.
    pub system_anchors: bool,
    /// The host an SSL server certificate must name, and whether it is a server's at all.
    pub ssl: Option<(bool, Option<&'a str>)>,
    /// Seconds since the Unix epoch to check validity at, instead of now.
    pub time: Option<i64>,
    pub options: i64,
}

pub fn verify(request: &Request<'_>) -> Outcome {
    let parsed: Vec<Owned> = request.chain.iter().filter_map(|der| ossl::x509(der)).collect();
    if parsed.len() != request.chain.len() || parsed.is_empty() {
        return Outcome::fatal("no certificate, or one that is not X.509");
    }
    unsafe {
        let store = Owned::new(ossl::X509_STORE_new(), ossl::X509_STORE_free);
        let ctx = Owned::new(ossl::X509_STORE_CTX_new(), ossl::X509_STORE_CTX_free);
        let untrusted = Owned::new(ossl::OPENSSL_sk_new_null(), ossl::OPENSSL_sk_free);
        let (Some(store), Some(ctx), Some(untrusted)) = (store, ctx, untrusted) else { return Outcome::fatal("out of memory") };
        if request.system_anchors {
            ossl::X509_STORE_load_locations(store.ptr, certificate::CA_BUNDLE.as_ptr(), std::ptr::null());
        }
        let anchors: Vec<Owned> = request.anchors.iter().filter_map(|der| ossl::x509(der)).collect();
        for anchor in &anchors {
            ossl::X509_STORE_add_cert(store.ptr, anchor.ptr);
        }
        for intermediate in &parsed[1..] {
            ossl::OPENSSL_sk_push(untrusted.ptr, intermediate.ptr);
        }
        if ossl::X509_STORE_CTX_init(ctx.ptr, store.ptr, parsed[0].ptr, untrusted.ptr) != 1 {
            return Outcome::fatal("could not start certificate verification");
        }
        let parameters = ossl::X509_STORE_CTX_get0_param(ctx.ptr);
        let mut flags = 0;
        // An anchor need not be self-signed: the app may pin an intermediate or the leaf.
        if !anchors.is_empty() || request.options & (OPTION_IMPLICIT_ANCHORS | OPTION_LEAF_IS_CA) != 0 {
            flags |= PARTIAL_CHAIN;
        }
        if request.options & (OPTION_ALLOW_EXPIRED | OPTION_ALLOW_EXPIRED_ROOT) != 0 {
            flags |= NO_CHECK_TIME;
        }
        ossl::X509_VERIFY_PARAM_set_flags(parameters, flags);
        // A set time overrides "do not check", so none is set when expiry is allowed.
        if let Some(time) = request.time.filter(|_| flags & NO_CHECK_TIME == 0) {
            ossl::X509_VERIFY_PARAM_set_time(parameters, time);
        }
        if let Some((server, host)) = request.ssl {
            // X509_PURPOSE_SSL_SERVER, X509_PURPOSE_SSL_CLIENT.
            ossl::X509_VERIFY_PARAM_set_purpose(parameters, if server { 2 } else { 1 });
            if let Some(host) = host {
                let Ok(text) = CString::new(host) else { return Outcome::fatal("invalid host name") };
                let set = if host.parse::<std::net::IpAddr>().is_ok() {
                    ossl::X509_VERIFY_PARAM_set1_ip_asc(parameters, text.as_ptr())
                } else {
                    ossl::X509_VERIFY_PARAM_set1_host(parameters, text.as_ptr(), host.len())
                };
                if set != 1 {
                    return Outcome::fatal("invalid host name");
                }
            }
        }
        let ok = ossl::X509_verify_cert(ctx.ptr) == 1;
        let built = ossl::X509_STORE_CTX_get0_chain(ctx.ptr);
        let mut chain: Vec<Vec<u8>> = if built.is_null() {
            Vec::new()
        } else {
            (0..ossl::OPENSSL_sk_num(built)).filter_map(|i| ossl::der(ossl::i2d_X509, ossl::OPENSSL_sk_value(built, i))).collect()
        };
        if chain.is_empty() {
            chain = request.chain.to_vec();
        }
        let code = ossl::X509_STORE_CTX_get_error(ctx.ptr);
        let message = CStr::from_ptr(ossl::X509_verify_cert_error_string(code as _)).to_string_lossy().into_owned();
        ossl::ERR_clear_error();
        if ok {
            Outcome { result: RESULT_UNSPECIFIED, chain, error: status::SUCCESS, message }
        } else {
            Outcome { result: RESULT_RECOVERABLE_FAILURE, chain, error: status_of_verify_error(code), message }
        }
    }
}

fn ders(certificates: &[CFRef]) -> Vec<Vec<u8>> {
    certificates.iter().filter_map(|&c| certificate::der_of(c)).collect()
}

/// Evaluates a trust object and records the result and the built chain in it.
pub fn evaluate(trust: CFRef) -> Outcome {
    let chain = ders(&certificates(trust));
    let anchors = ders(&cf::read_array(get(trust, "anchors")).unwrap_or_default());
    // Setting anchors stops the system's roots counting until the app asks for them again.
    let anchors_only = match cf::read_number(get(trust, "anchorsOnly")) {
        Some(only) => only != 0,
        None => !get(trust, "anchors").is_null(),
    };
    let ssl_policy = cf::read_array(get(trust, "policies"))
        .unwrap_or_default()
        .into_iter()
        .find(|&p| object::text(p, Kind::Policy, "oid").as_deref() == Some(SSL_OID));
    let host = ssl_policy.and_then(|p| object::text(p, Kind::Policy, "host"));
    let request = Request {
        chain: &chain,
        anchors: &anchors,
        system_anchors: !anchors_only,
        ssl: ssl_policy.map(|p| (cf::read_bool(object::field(p, Kind::Policy, "server")), host.as_deref())),
        time: cf::read_date(get(trust, "date")).map(|d| (d + APPLE_EPOCH) as i64),
        options: cf::read_number(get(trust, "options")).unwrap_or(0),
    };
    let mut outcome = verify(&request);
    let excepted = cf::read_data(get(trust, "exceptions"));
    if !outcome.trusted() && chain.first().is_some_and(|leaf| excepted == Some(exception_for(leaf))) {
        outcome.result = RESULT_PROCEED;
        outcome.error = status::SUCCESS;
    }
    set(trust, "result", cf::number(outcome.result as i64));
    set(trust, "chain", cf::array_owned(outcome.chain.iter().filter_map(|der| certificate::object(der)).collect()));
    set(trust, "message", cf::string(&outcome.message));
    outcome
}

fn result_of(trust: CFRef) -> u32 {
    cf::read_number(get(trust, "result")).unwrap_or(0) as u32
}

/// The evaluated chain, or the certificates given when it has not been evaluated.
fn chain_of(trust: CFRef) -> Vec<CFRef> {
    if result_of(trust) != 0 {
        if let Some(chain) = cf::read_array(get(trust, "chain")) {
            return chain;
        }
    }
    certificates(trust)
}

// --- C API ---

pub extern "C" fn sec_trust_get_type_id() -> usize {
    Kind::Trust.type_id()
}

pub extern "C" fn sec_trust_create_with_certificates(certificates: CFRef, policies: CFRef, out: *mut CFRef) -> i32 {
    let list = certificate_list(certificates);
    if out.is_null() || list.is_empty() {
        return status::PARAM;
    }
    unsafe { *out = create(&list, &policy_list(policies)) };
    status::SUCCESS
}

pub extern "C" fn sec_trust_set_policies(trust: CFRef, policies: CFRef) -> i32 {
    if !object::is(trust, Kind::Trust) {
        return status::PARAM;
    }
    set(trust, "policies", cf::array(&policy_list(policies)));
    invalidate(trust);
    status::SUCCESS
}

pub extern "C" fn sec_trust_copy_policies(trust: CFRef, out: *mut CFRef) -> i32 {
    if !object::is(trust, Kind::Trust) {
        return status::PARAM;
    }
    cf::give(out, cf::array(&cf::read_array(get(trust, "policies")).unwrap_or_default()));
    status::SUCCESS
}

pub extern "C" fn sec_trust_set_anchor_certificates(trust: CFRef, anchors: CFRef) -> i32 {
    if !object::is(trust, Kind::Trust) {
        return status::PARAM;
    }
    if anchors.is_null() {
        // Back to the system's roots.
        let key = cf::string("anchors");
        obuntu_abi_darwin::cf_extra::cf_dictionary_remove_value(trust as *mut c_void, key);
        cf::release(key);
    } else {
        set(trust, "anchors", cf::array(&certificate_list(anchors)));
    }
    invalidate(trust);
    status::SUCCESS
}

pub extern "C" fn sec_trust_set_anchor_certificates_only(trust: CFRef, only: u8) -> i32 {
    if !object::is(trust, Kind::Trust) {
        return status::PARAM;
    }
    set(trust, "anchorsOnly", cf::number((only != 0) as i64));
    invalidate(trust);
    status::SUCCESS
}

pub extern "C" fn sec_trust_set_verify_date(trust: CFRef, date: CFRef) -> i32 {
    if !object::is(trust, Kind::Trust) || cf::read_date(date).is_none() {
        return status::PARAM;
    }
    Dict(trust).set("date", date);
    invalidate(trust);
    status::SUCCESS
}

pub extern "C" fn sec_trust_set_options(trust: CFRef, options: u32) -> i32 {
    if !object::is(trust, Kind::Trust) {
        return status::PARAM;
    }
    // Fetching issuers and requiring revocation answers are not done here.
    let supported = OPTION_ALLOW_EXPIRED | OPTION_LEAF_IS_CA | OPTION_ALLOW_EXPIRED_ROOT | OPTION_IMPLICIT_ANCHORS;
    if options as i64 & !supported != 0 {
        return status::UNIMPLEMENTED;
    }
    set(trust, "options", cf::number(options as i64));
    invalidate(trust);
    status::SUCCESS
}

pub extern "C" fn sec_trust_evaluate(trust: CFRef, result: *mut u32) -> i32 {
    if !object::is(trust, Kind::Trust) {
        return status::PARAM;
    }
    let outcome = evaluate(trust);
    if !result.is_null() {
        unsafe { *result = outcome.result };
    }
    status::SUCCESS
}

pub extern "C" fn sec_trust_evaluate_with_error(trust: CFRef, error: *mut CFRef) -> u8 {
    if !error.is_null() {
        unsafe { *error = std::ptr::null() };
    }
    if !object::is(trust, Kind::Trust) {
        cf::set_error(error, status::PARAM as i64, "SecTrustEvaluateWithError");
        return 0;
    }
    let outcome = evaluate(trust);
    if outcome.trusted() {
        return 1;
    }
    cf::set_error(error, outcome.error as i64, &outcome.message);
    0
}

struct Evaluation {
    trust: CFRef,
    block: *mut c_void,
}

extern "C" fn run_evaluation(context: *mut c_void) {
    let job = unsafe { Box::from_raw(context as *mut Evaluation) };
    let mut error = std::ptr::null();
    let trusted = sec_trust_evaluate_with_error(job.trust, &mut error);
    // `void (^)(SecTrustRef, bool, CFErrorRef)`: the invoke pointer follows isa and flags.
    let invoke = unsafe { *(job.block as *const usize).add(2) };
    guest_call::call_c(invoke, &[job.block as u64, job.trust as u64, trusted as u64, error as u64]);
    cf::release(error);
    cf::release(job.trust);
    obuntu_abi_objc::blocks::block_release(job.block);
}

pub extern "C" fn sec_trust_evaluate_async_with_error(trust: CFRef, queue: *mut c_void, block: *const c_void) -> i32 {
    if !object::is(trust, Kind::Trust) || block.is_null() || queue.is_null() {
        return status::PARAM;
    }
    let job = Box::new(Evaluation { trust: cf::retain(trust), block: obuntu_abi_objc::blocks::block_copy(block) });
    sync::dispatch_async_f(queue, Box::into_raw(job) as *mut c_void, run_evaluation);
    status::SUCCESS
}

pub extern "C" fn sec_trust_get_trust_result(trust: CFRef, result: *mut u32) -> i32 {
    if !object::is(trust, Kind::Trust) || result.is_null() {
        return status::PARAM;
    }
    unsafe { *result = result_of(trust) };
    status::SUCCESS
}

pub extern "C" fn sec_trust_copy_result(trust: CFRef) -> CFRef {
    let result = result_of(trust);
    if result == 0 {
        return std::ptr::null();
    }
    let d = Dict::new();
    d.put("TrustResultValue", cf::number(result as i64));
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |t| t.as_secs_f64());
    d.put("TrustEvaluationDate", cf::date(now - APPLE_EPOCH));
    d.0
}

pub extern "C" fn sec_trust_copy_certificate_chain(trust: CFRef) -> CFRef {
    if !object::is(trust, Kind::Trust) {
        return std::ptr::null();
    }
    cf::array(&chain_of(trust))
}

pub extern "C" fn sec_trust_get_certificate_count(trust: CFRef) -> isize {
    chain_of(trust).len() as isize
}

pub extern "C" fn sec_trust_get_certificate_at_index(trust: CFRef, index: isize) -> CFRef {
    // The reference stays owned by the trust object.
    usize::try_from(index).ok().and_then(|i| chain_of(trust).get(i).copied()).unwrap_or(std::ptr::null())
}

pub extern "C" fn sec_trust_copy_key(trust: CFRef) -> CFRef {
    let leaf = certificates(trust).first().and_then(|&c| certificate::parse(c));
    leaf.and_then(|x| Key::from_public_der(&certificate::info(&x).public_key)).map_or(std::ptr::null(), |k| k.object())
}

pub extern "C" fn sec_trust_copy_exceptions(trust: CFRef) -> CFRef {
    let leaf = certificates(trust).first().and_then(|&c| certificate::der_of(c));
    leaf.map_or(std::ptr::null(), |leaf| cf::data(&exception_for(&leaf)))
}

pub extern "C" fn sec_trust_set_exceptions(trust: CFRef, exceptions: CFRef) -> u8 {
    if !object::is(trust, Kind::Trust) {
        return 0;
    }
    invalidate(trust);
    let leaf = certificates(trust).first().and_then(|&c| certificate::der_of(c));
    let cookie = cf::read_data(exceptions);
    // A cookie made for another certificate changes nothing.
    let matches = cookie.is_some() && cookie == leaf.map(|l| exception_for(&l));
    set(trust, "exceptions", cf::data(if matches { cookie.as_deref().unwrap_or_default() } else { &[] }));
    u8::from(matches)
}

fn root_objects() -> CFRef {
    cf::array_owned(certificate::system_roots().iter().filter_map(|der| certificate::object(der)).collect())
}

pub extern "C" fn sec_trust_copy_anchor_certificates(out: *mut CFRef) -> i32 {
    if out.is_null() {
        return status::PARAM;
    }
    unsafe { *out = root_objects() };
    status::SUCCESS
}

/// `kSecTrustSettingsDomainSystem`; the user and admin domains hold no settings here.
const DOMAIN_SYSTEM: u32 = 2;

pub extern "C" fn sec_trust_settings_copy_certificates(domain: u32, out: *mut CFRef) -> i32 {
    if out.is_null() {
        return status::PARAM;
    }
    unsafe { *out = std::ptr::null() };
    if domain != DOMAIN_SYSTEM {
        return status::NO_TRUST_SETTINGS;
    }
    unsafe { *out = root_objects() };
    status::SUCCESS
}

pub extern "C" fn sec_trust_settings_copy_trust_settings(certificate: CFRef, domain: u32, out: *mut CFRef) -> i32 {
    if out.is_null() {
        return status::PARAM;
    }
    unsafe { *out = std::ptr::null() };
    if domain != DOMAIN_SYSTEM {
        return status::NO_TRUST_SETTINGS;
    }
    let Some(der) = certificate::der_of(certificate) else { return status::PARAM };
    if !certificate::system_roots().contains(&der) {
        return status::ITEM_NOT_FOUND;
    }
    // An empty array means "trusted for everything".
    unsafe { *out = cf::array(&[]) };
    status::SUCCESS
}

pub extern "C" fn sec_copy_error_message_string(code: i32, _reserved: *const c_void) -> CFRef {
    cf::string(&status::message(code))
}
