//! `SecCertificate`: X.509 certificates, and the system's root certificates.

use crate::cf::{self, CFRef, APPLE_EPOCH};
use crate::key::Key;
use crate::object::{self, Kind};
use crate::ossl::{self, Owned, P};
use crate::status;
use std::ffi::{c_char, c_void};
use std::sync::OnceLock;

/// The system's trusted roots, as installed by Ubuntu's `ca-certificates`.
pub const CA_BUNDLE: &std::ffi::CStr = c"/etc/ssl/certs/ca-certificates.crt";

/// A certificate object for DER bytes that parse as one certificate.
pub fn object(der: &[u8]) -> Option<CFRef> {
    ossl::x509(der)?;
    let object = object::new(Kind::Certificate);
    object.put("der", cf::data(der));
    Some(object.0)
}

pub fn der_of(certificate: CFRef) -> Option<Vec<u8>> {
    object::bytes(certificate, Kind::Certificate, "der")
}

pub fn parse(certificate: CFRef) -> Option<Owned> {
    ossl::x509(&der_of(certificate)?)
}

/// The certificates in a PEM file or text.
pub fn from_pem(pem: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    unsafe {
        let Some(bio) = Owned::new(ossl::BIO_new_mem_buf(pem.as_ptr() as *const c_void, pem.len() as i32), free_bio) else { return out };
        loop {
            let x = ossl::PEM_read_bio_X509(bio.ptr, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
            let Some(x) = Owned::new(x, ossl::X509_free) else { break };
            out.extend(ossl::der(ossl::i2d_X509, x.ptr));
        }
        ossl::ERR_clear_error();
    }
    out
}

pub unsafe fn free_bio(bio: P) {
    unsafe { ossl::BIO_free(bio) };
}

pub fn system_roots() -> &'static [Vec<u8>] {
    static ROOTS: OnceLock<Vec<Vec<u8>>> = OnceLock::new();
    ROOTS.get_or_init(|| std::fs::read(CA_BUNDLE.to_str().expect("ascii path")).map(|pem| from_pem(&pem)).unwrap_or_default())
}

fn oid_text(object: P) -> String {
    let mut buf = [0u8; 128];
    let n = unsafe { ossl::OBJ_obj2txt(buf.as_mut_ptr() as *mut c_char, buf.len() as i32, object, 1) };
    String::from_utf8_lossy(&buf[..(n.max(0) as usize).min(buf.len() - 1)]).into_owned()
}

/// An ASN.1 string of any type as UTF-8.
fn asn1_text(string: P) -> String {
    let mut out = std::ptr::null_mut();
    let n = unsafe { ossl::ASN1_STRING_to_UTF8(&mut out, string) };
    if n < 0 || out.is_null() {
        return String::new();
    }
    let text = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(out, n as usize) }).into_owned();
    ossl::free_buffer(out);
    text
}

/// `(attribute OID, value)` pairs of an X.509 name, in certificate order.
pub fn name_entries(name: P) -> Vec<(String, String)> {
    if name.is_null() {
        return Vec::new();
    }
    let n = unsafe { ossl::X509_NAME_entry_count(name) };
    (0..n)
        .map(|i| unsafe {
            let entry = ossl::X509_NAME_get_entry(name, i);
            (oid_text(ossl::X509_NAME_ENTRY_get_object(entry)), asn1_text(ossl::X509_NAME_ENTRY_get_data(entry)))
        })
        .collect()
}

pub fn name_value(entries: &[(String, String)], oid: &str) -> Option<String> {
    entries.iter().rev().find(|(o, _)| o == oid).map(|(_, v)| v.clone())
}

pub struct Info {
    pub subject: Vec<(String, String)>,
    pub issuer: Vec<(String, String)>,
    pub subject_der: Vec<u8>,
    pub issuer_der: Vec<u8>,
    pub serial: Vec<u8>,
    /// Seconds since the Unix epoch.
    pub not_before: i64,
    pub not_after: i64,
    pub public_key: Vec<u8>,
}

impl Info {
    /// The name shown for the certificate: its common name, else its organisation.
    pub fn summary(&self) -> String {
        ["2.5.4.3", "2.5.4.11", "2.5.4.10", "1.2.840.113549.1.9.1"]
            .iter()
            .find_map(|oid| name_value(&self.subject, oid))
            .unwrap_or_else(|| self.subject.iter().map(|(_, v)| v.as_str()).collect::<Vec<_>>().join(", "))
    }
}

/// Days from 1970-01-01 to a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = year - (month <= 2) as i64;
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468
}

fn unix_time(asn1: P) -> i64 {
    let mut tm = ossl::Tm::default();
    if unsafe { ossl::ASN1_TIME_to_tm(asn1, &mut tm) } != 1 {
        return 0;
    }
    let days = days_from_civil(tm.year as i64 + 1900, tm.mon as i64 + 1, tm.mday as i64);
    days * 86400 + tm.hour as i64 * 3600 + tm.min as i64 * 60 + tm.sec as i64
}

/// The big-endian magnitude of an ASN.1 integer.
fn integer_bytes(asn1: P) -> Vec<u8> {
    unsafe {
        let Some(bn) = Owned::new(ossl::ASN1_INTEGER_to_BN(asn1, std::ptr::null_mut()), ossl::BN_clear_free) else { return Vec::new() };
        let mut out = vec![0; (ossl::BN_num_bits(bn.ptr).max(0) as usize).div_ceil(8).max(1)];
        ossl::BN_bn2bin(bn.ptr, out.as_mut_ptr());
        out
    }
}

pub fn info(x509: &Owned) -> Info {
    unsafe {
        let subject = ossl::X509_get_subject_name(x509.ptr);
        let issuer = ossl::X509_get_issuer_name(x509.ptr);
        let public_key = Owned::new(ossl::X509_get_pubkey(x509.ptr), ossl::EVP_PKEY_free)
            .and_then(|k| ossl::der(ossl::i2d_PUBKEY, k.ptr))
            .unwrap_or_default();
        Info {
            subject: name_entries(subject),
            issuer: name_entries(issuer),
            subject_der: ossl::der(ossl::i2d_X509_NAME, subject).unwrap_or_default(),
            issuer_der: ossl::der(ossl::i2d_X509_NAME, issuer).unwrap_or_default(),
            serial: integer_bytes(ossl::X509_get_serialNumber(x509.ptr)),
            not_before: unix_time(ossl::X509_get0_notBefore(x509.ptr)),
            not_after: unix_time(ossl::X509_get0_notAfter(x509.ptr)),
            public_key,
        }
    }
}

pub fn email_addresses(x509: &Owned) -> Vec<String> {
    unsafe {
        let Some(list) = Owned::new(ossl::X509_get1_email(x509.ptr), ossl::X509_email_free) else { return Vec::new() };
        (0..ossl::OPENSSL_sk_num(list.ptr))
            .map(|i| std::ffi::CStr::from_ptr(ossl::OPENSSL_sk_value(list.ptr, i) as *const c_char).to_string_lossy().into_owned())
            .collect()
    }
}

/// The names in the subject alternative name extension, as `(label, value)`.
pub fn alternative_names(x509: &Owned) -> Vec<(&'static str, String)> {
    unsafe {
        let names = ossl::X509_get_ext_d2i(x509.ptr, ossl::NID_SUBJECT_ALT_NAME, std::ptr::null_mut(), std::ptr::null_mut());
        let Some(names) = Owned::new(names, ossl::GENERAL_NAMES_free) else { return Vec::new() };
        (0..ossl::OPENSSL_sk_num(names.ptr))
            .filter_map(|i| {
                let mut kind = 0;
                let value = ossl::GENERAL_NAME_get0_value(ossl::OPENSSL_sk_value(names.ptr, i), &mut kind);
                let bytes = || std::slice::from_raw_parts(ossl::ASN1_STRING_get0_data(value), ossl::ASN1_STRING_length(value) as usize);
                Some(match kind {
                    1 => ("RFC 822 Name", asn1_text(value)),
                    2 => ("DNS Name", asn1_text(value)),
                    6 => ("URI", asn1_text(value)),
                    7 => {
                        let ip = bytes();
                        let text = match <[u8; 4]>::try_from(ip) {
                            Ok(v4) => std::net::Ipv4Addr::from(v4).to_string(),
                            Err(_) => std::net::Ipv6Addr::from(<[u8; 16]>::try_from(ip).ok()?).to_string(),
                        };
                        ("IP Address", text)
                    }
                    _ => return None,
                })
            })
            .collect()
    }
}

pub fn extended_key_usages(x509: &Owned) -> Vec<String> {
    unsafe {
        let eku = ossl::X509_get_ext_d2i(x509.ptr, ossl::NID_EXT_KEY_USAGE, std::ptr::null_mut(), std::ptr::null_mut());
        let Some(eku) = Owned::new(eku, ossl::EXTENDED_KEY_USAGE_free) else { return Vec::new() };
        (0..ossl::OPENSSL_sk_num(eku.ptr)).map(|i| oid_text(ossl::OPENSSL_sk_value(eku.ptr, i))).collect()
    }
}

/// Whether the certificate carries an extension with this OID.
pub fn has_extension(x509: &Owned, oid: &str) -> bool {
    let Ok(text) = std::ffi::CString::new(oid) else { return false };
    unsafe {
        let Some(object) = Owned::new(ossl::OBJ_txt2obj(text.as_ptr(), 1), ossl::ASN1_OBJECT_free) else { return false };
        ossl::X509_get_ext_by_OBJ(x509.ptr, object.ptr, -1) >= 0
    }
}

// --- C API ---

fn info_of(certificate: CFRef) -> Option<Info> {
    Some(info(&parse(certificate)?))
}

pub extern "C" fn sec_certificate_get_type_id() -> usize {
    Kind::Certificate.type_id()
}

pub extern "C" fn sec_certificate_create_with_data(_allocator: CFRef, data: CFRef) -> CFRef {
    cf::read_data(data).and_then(|der| object(&der)).unwrap_or(std::ptr::null())
}

pub extern "C" fn sec_certificate_copy_data(certificate: CFRef) -> CFRef {
    der_of(certificate).map_or(std::ptr::null(), |der| cf::data(&der))
}

pub extern "C" fn sec_certificate_copy_subject_summary(certificate: CFRef) -> CFRef {
    info_of(certificate).map_or(std::ptr::null(), |i| cf::string(&i.summary()))
}

pub extern "C" fn sec_certificate_copy_common_name(certificate: CFRef, name: *mut CFRef) -> i32 {
    let Some(info) = info_of(certificate) else { return status::PARAM };
    cf::give(name, name_value(&info.subject, "2.5.4.3").map_or(std::ptr::null(), |n| cf::string(&n)));
    status::SUCCESS
}

pub extern "C" fn sec_certificate_copy_email_addresses(certificate: CFRef, addresses: *mut CFRef) -> i32 {
    let Some(x509) = parse(certificate) else { return status::PARAM };
    cf::give(addresses, cf::array_owned(email_addresses(&x509).iter().map(|a| cf::string(a)).collect()));
    status::SUCCESS
}

pub extern "C" fn sec_certificate_copy_normalized_subject_sequence(certificate: CFRef) -> CFRef {
    info_of(certificate).map_or(std::ptr::null(), |i| cf::data(&i.subject_der))
}

pub extern "C" fn sec_certificate_copy_normalized_issuer_sequence(certificate: CFRef) -> CFRef {
    info_of(certificate).map_or(std::ptr::null(), |i| cf::data(&i.issuer_der))
}

pub extern "C" fn sec_certificate_copy_serial_number_data(certificate: CFRef, error: *mut CFRef) -> CFRef {
    match info_of(certificate) {
        Some(info) => cf::data(&info.serial),
        None => {
            cf::set_error(error, status::PARAM as i64, "not a certificate");
            std::ptr::null()
        }
    }
}

pub extern "C" fn sec_certificate_copy_key(certificate: CFRef) -> CFRef {
    info_of(certificate).and_then(|i| Key::from_public_der(&i.public_key)).map_or(std::ptr::null(), |k| k.object())
}

pub extern "C" fn sec_certificate_copy_public_key(certificate: CFRef, key: *mut CFRef) -> i32 {
    let public = sec_certificate_copy_key(certificate);
    if public.is_null() {
        return status::PARAM;
    }
    cf::give(key, public);
    status::SUCCESS
}

/// One `{label, type, value}` property of `SecCertificateCopyValues`.
fn property(label: &str, kind: &str, value: CFRef) -> CFRef {
    let d = cf::Dict::new();
    d.put("label", cf::string(label)).put("type", cf::string(kind)).put("value", value);
    d.0
}

fn name_property(label: &str, entries: &[(String, String)]) -> CFRef {
    let list = entries.iter().map(|(oid, value)| property(oid, "string", cf::string(value))).collect();
    property(label, "section", cf::array_owned(list))
}

pub extern "C" fn sec_certificate_copy_values(certificate: CFRef, keys: CFRef, error: *mut CFRef) -> CFRef {
    let Some(x509) = parse(certificate) else {
        cf::set_error(error, status::PARAM as i64, "SecCertificateCopyValues");
        return std::ptr::null();
    };
    let info = info(&x509);
    let serial = info.serial.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ");
    let alternatives = alternative_names(&x509).into_iter().map(|(label, v)| property(label, "string", cf::string(&v))).collect();
    let usages = extended_key_usages(&x509).iter().map(|oid| cf::string(oid)).collect();
    let all = [
        ("X509V1SubjectName", name_property("Subject Name", &info.subject)),
        ("X509V1IssuerName", name_property("Issuer Name", &info.issuer)),
        ("X509V1SerialNumber", property("Serial Number", "string", cf::string(&serial))),
        ("X509V1ValidityNotBefore", property("Not Valid Before", "number", cf::number((info.not_before as f64 - APPLE_EPOCH) as i64))),
        ("X509V1ValidityNotAfter", property("Not Valid After", "number", cf::number((info.not_after as f64 - APPLE_EPOCH) as i64))),
        ("2.5.29.17", property("Subject Alternative Name", "section", cf::array_owned(alternatives))),
        ("2.5.29.37", property("Extended Key Usage", "array", cf::array_owned(usages))),
    ];
    let wanted: Option<Vec<String>> = cf::read_array(keys).map(|k| k.into_iter().filter_map(cf::read_string).collect());
    let values = cf::Dict::new();
    for (oid, value) in all {
        if wanted.as_ref().is_none_or(|w| w.iter().any(|k| k == oid)) {
            values.set(oid, value);
        }
        cf::release(value);
    }
    values.0
}
