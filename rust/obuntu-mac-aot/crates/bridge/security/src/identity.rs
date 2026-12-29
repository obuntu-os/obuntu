//! `SecIdentity` (a certificate with its private key), PKCS#12 and PEM/DER import, and the
//! identity an app prefers for a name.

use crate::certificate::{self, free_bio};
use crate::cf::{self, CFRef, Dict};
use crate::item;
use crate::key::Key;
use crate::object::{self, Kind};
use crate::ossl::{self, Owned};
use crate::secret;
use crate::status;
use std::ffi::{c_void, CString};

pub fn object(certificate: CFRef, key: CFRef) -> CFRef {
    let identity = object::new(Kind::Identity);
    identity.set("certificate", certificate).set("key", key);
    identity.0
}

pub fn certificate_of(identity: CFRef) -> Option<CFRef> {
    Some(object::field(identity, Kind::Identity, "certificate")).filter(|c| !c.is_null())
}

pub fn key_of(identity: CFRef) -> Option<CFRef> {
    Some(object::field(identity, Kind::Identity, "key")).filter(|k| !k.is_null())
}

pub extern "C" fn sec_identity_get_type_id() -> usize {
    Kind::Identity.type_id()
}

pub extern "C" fn sec_identity_create(_allocator: CFRef, certificate: CFRef, private_key: CFRef) -> CFRef {
    if !object::is(certificate, Kind::Certificate) || !object::is(private_key, Kind::Key) {
        return std::ptr::null();
    }
    object(certificate, private_key)
}

pub extern "C" fn sec_identity_copy_certificate(identity: CFRef, out: *mut CFRef) -> i32 {
    let (Some(certificate), false) = (certificate_of(identity), out.is_null()) else { return status::PARAM };
    unsafe { *out = cf::retain(certificate) };
    status::SUCCESS
}

pub extern "C" fn sec_identity_copy_private_key(identity: CFRef, out: *mut CFRef) -> i32 {
    let (Some(key), false) = (key_of(identity), out.is_null()) else { return status::PARAM };
    unsafe { *out = cf::retain(key) };
    status::SUCCESS
}

/// The contents of a PKCS#12 file: the leaf with its key, and any other certificates.
pub struct Pkcs12 {
    pub certificate: Vec<u8>,
    pub key: Vec<u8>,
    pub others: Vec<Vec<u8>>,
}

pub fn parse_pkcs12(data: &[u8], passphrase: &str) -> Result<Pkcs12, i32> {
    let passphrase = CString::new(passphrase).map_err(|_| status::PARAM)?;
    unsafe {
        let mut at = data.as_ptr();
        let file = Owned::new(ossl::d2i_PKCS12(std::ptr::null_mut(), &mut at, data.len() as _), ossl::PKCS12_free).ok_or(status::DECODE)?;
        let (mut key, mut certificate, mut others) = (std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
        if ossl::PKCS12_parse(file.ptr, passphrase.as_ptr(), &mut key, &mut certificate, &mut others) != 1 {
            ossl::ERR_clear_error();
            return Err(status::AUTH_FAILED);
        }
        let key = Owned::new(key, ossl::EVP_PKEY_free);
        let certificate = Owned::new(certificate, ossl::X509_free);
        let mut chain = Vec::new();
        if let Some(stack) = Owned::new(others, ossl::OPENSSL_sk_free) {
            for i in 0..ossl::OPENSSL_sk_num(stack.ptr) {
                if let Some(x) = Owned::new(ossl::OPENSSL_sk_value(stack.ptr, i), ossl::X509_free) {
                    chain.extend(ossl::der(ossl::i2d_X509, x.ptr));
                }
            }
        }
        let (Some(key), Some(certificate)) = (key, certificate) else { return Err(status::DECODE) };
        Ok(Pkcs12 {
            certificate: ossl::der(ossl::i2d_X509, certificate.ptr).ok_or(status::DECODE)?,
            key: ossl::der(ossl::i2d_PrivateKey, key.ptr).ok_or(status::DECODE)?,
            others: chain,
        })
    }
}

pub extern "C" fn sec_pkcs12_import(data: CFRef, options: CFRef, items: *mut CFRef) -> i32 {
    if items.is_null() {
        return status::PARAM;
    }
    unsafe { *items = std::ptr::null() };
    let Some(data) = cf::read_data(data) else { return status::PARAM };
    let Some(passphrase) = cf::read_string(cf::get(options, "passphrase")) else { return status::AUTH_FAILED };
    let content = match parse_pkcs12(&data, &passphrase) {
        Ok(content) => content,
        Err(status) => return status,
    };
    let (Some(leaf), Some(key)) = (certificate::object(&content.certificate), Key::from_private_der(&content.key)) else {
        return status::DECODE;
    };
    let key = key.object();
    let mut chain = vec![cf::retain(leaf)];
    chain.extend(content.others.iter().filter_map(|der| certificate::object(der)));
    let summary = ossl::x509(&content.certificate).map(|x| certificate::info(&x).summary()).unwrap_or_default();
    let entry = Dict::new();
    let trust = crate::trust::create(&chain, &[]);
    entry
        .put("identity", object(leaf, key))
        .put("trust", trust)
        .put("chain", cf::array_owned(chain))
        .put("label", cf::string(&summary))
        .put("keyid", cf::data(&ossl::sha1(&content.certificate)));
    cf::release(leaf);
    cf::release(key);
    unsafe { *items = cf::array_owned(vec![entry.0]) };
    status::SUCCESS
}

// `SecExternalItemType`.
const TYPE_PRIVATE_KEY: u32 = 1;
const TYPE_PUBLIC_KEY: u32 = 2;
const TYPE_CERTIFICATE: u32 = 4;
const TYPE_AGGREGATE: u32 = 5;

/// The certificates and keys in PEM or DER data, each with its item type.
fn import_values(data: &[u8], passphrase: &CString) -> Vec<(u32, CFRef)> {
    let mut out = Vec::new();
    if data.windows(11).any(|w| w == b"-----BEGIN ") {
        out.extend(certificate::from_pem(data).iter().filter_map(|der| Some((TYPE_CERTIFICATE, certificate::object(der)?))));
        type Reader = unsafe fn(ossl::P, *mut ossl::P, ossl::P, ossl::P) -> ossl::P;
        let readers: [(Reader, u32); 2] =
            [(ossl::PEM_read_bio_PrivateKey, TYPE_PRIVATE_KEY), (ossl::PEM_read_bio_PUBKEY, TYPE_PUBLIC_KEY)];
        for (read, kind) in readers {
            unsafe {
                let buffer = ossl::BIO_new_mem_buf(data.as_ptr() as *const c_void, data.len() as i32);
                let Some(bio) = Owned::new(buffer, free_bio) else { continue };
                loop {
                    // A passphrase is given so OpenSSL never asks on the terminal.
                    let key = read(bio.ptr, std::ptr::null_mut(), std::ptr::null_mut(), passphrase.as_ptr() as ossl::P);
                    let Some(key) = Owned::new(key, ossl::EVP_PKEY_free) else { break };
                    let private = kind == TYPE_PRIVATE_KEY;
                    let der = if private { ossl::der(ossl::i2d_PrivateKey, key.ptr) } else { ossl::der(ossl::i2d_PUBKEY, key.ptr) };
                    let parsed = der.and_then(|d| if private { Key::from_private_der(&d) } else { Key::from_public_der(&d) });
                    out.extend(parsed.map(|k| (kind, k.object())));
                }
                ossl::ERR_clear_error();
            }
        }
    } else if let Some(object) = certificate::object(data) {
        out.push((TYPE_CERTIFICATE, object));
    } else if let Some(key) = Key::from_private_der(data) {
        out.push((TYPE_PRIVATE_KEY, key.object()));
    } else if let Some(key) = Key::from_public_der(data) {
        out.push((TYPE_PUBLIC_KEY, key.object()));
    }
    unsafe { ossl::ERR_clear_error() };
    out
}

/// The start of `SecItemImportExportKeyParameters`.
#[repr(C)]
pub struct KeyParameters {
    version: u32,
    flags: u32,
    passphrase: CFRef,
}

#[allow(clippy::too_many_arguments)]
pub extern "C" fn sec_item_import(
    data: CFRef,
    _name: CFRef,
    _format: *mut u32,
    item_type: *mut u32,
    _flags: u32,
    parameters: *const KeyParameters,
    keychain: CFRef,
    out: *mut CFRef,
) -> i32 {
    if !out.is_null() {
        unsafe { *out = std::ptr::null() };
    }
    let Some(data) = cf::read_data(data) else { return status::PARAM };
    let passphrase = unsafe { parameters.as_ref() }.and_then(|p| cf::read_string(p.passphrase)).unwrap_or_default();
    let Ok(passphrase) = CString::new(passphrase) else { return status::PARAM };
    let values = import_values(&data, &passphrase);
    if values.is_empty() {
        return status::DECODE;
    }
    if !item_type.is_null() {
        let first = values[0].0;
        let same = values.iter().all(|(t, _)| *t == first);
        unsafe { *item_type = if same { first } else { TYPE_AGGREGATE } };
    }
    if !keychain.is_null() {
        for (_, value) in &values {
            let attributes = Dict::new();
            attributes.set("v_Ref", *value);
            let status = item::sec_item_add(attributes.0, std::ptr::null_mut());
            cf::release(attributes.0);
            if status != status::SUCCESS {
                values.iter().for_each(|(_, v)| cf::release(*v));
                return status;
            }
        }
    }
    cf::give(out, cf::array_owned(values.into_iter().map(|(_, v)| v).collect()));
    status::SUCCESS
}

// --- Preferred identity ---

fn preference(name: &str) -> Vec<(String, String)> {
    vec![
        ("obuntu.app".to_owned(), item::owner().to_owned()),
        ("obuntu.class".to_owned(), "idpref".to_owned()),
        ("a.name".to_owned(), format!("s:{name}")),
    ]
}

pub extern "C" fn sec_identity_set_preferred(identity: CFRef, name: CFRef, _key_usage: CFRef) -> i32 {
    let Some(name) = cf::read_string(name) else { return status::PARAM };
    let save = || -> Result<(), i32> {
        let attributes = preference(&name);
        for old in secret::search(&attributes, true)? {
            old.delete()?;
        }
        if identity.is_null() {
            return Ok(());
        }
        let der = certificate_of(identity).and_then(certificate::der_of).ok_or(status::PARAM)?;
        secret::create(&name, &attributes, &ossl::sha256(&der), true).map(drop)
    };
    save().err().unwrap_or(status::SUCCESS)
}

/// The identity set for `name`, if it is still in the keychain and from a valid issuer.
pub extern "C" fn sec_identity_copy_preferred(name: CFRef, _key_usage: CFRef, valid_issuers: CFRef) -> CFRef {
    let Some(name) = cf::read_string(name) else { return std::ptr::null() };
    let wanted = secret::search(&preference(&name), false).ok().and_then(|items| items.first()?.secret().ok());
    let Some(wanted) = wanted else { return std::ptr::null() };
    let query = Dict::new();
    query.put("class", cf::string("idnt")).put("m_Limit", cf::string("m_LimitAll")).put("r_Ref", cf::boolean(true));
    if cf::is_array(valid_issuers) {
        query.set("m_Issuers", valid_issuers);
    }
    let mut found = std::ptr::null();
    let status = item::sec_item_copy_matching(query.0, &mut found);
    cf::release(query.0);
    if status != status::SUCCESS {
        return std::ptr::null();
    }
    let preferred = cf::read_array(found)
        .unwrap_or_default()
        .into_iter()
        .find(|&i| certificate_of(i).and_then(certificate::der_of).is_some_and(|d| ossl::sha256(&d)[..] == wanted[..]));
    let preferred = preferred.map_or(std::ptr::null(), cf::retain);
    cf::release(found);
    preferred
}
