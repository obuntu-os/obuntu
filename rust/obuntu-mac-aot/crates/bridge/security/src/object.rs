//! Security objects (`SecKeyRef`, `SecCertificateRef`, `SecTrustRef`, ...).
//!
//! The runtime has no way to add CoreFoundation classes from outside CoreFoundation, so each
//! object is a CFDictionary tagged with its kind. CFRetain, CFRelease, CFEqual and CF
//! containers then work on it unchanged (two certificates with the same bytes are equal, as
//! on macOS), and `CFGetTypeID` is answered here for tagged dictionaries.

use crate::cf::{self, CFRef, Dict};
use obuntu_abi_darwin::cf_extra;

const TAG: &str = "obuntu.security.kind";
/// Above CoreFoundation's own type identifiers.
const TYPE_ID_BASE: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Certificate = 1,
    Key,
    Identity,
    Trust,
    Policy,
    Keychain,
    KeychainItem,
    AccessControl,
    Access,
    Acl,
    TrustedApplication,
    Code,
    StaticCode,
    Requirement,
    Task,
    SslContext,
}

impl Kind {
    const ALL: [Kind; 16] = [
        Kind::Certificate,
        Kind::Key,
        Kind::Identity,
        Kind::Trust,
        Kind::Policy,
        Kind::Keychain,
        Kind::KeychainItem,
        Kind::AccessControl,
        Kind::Access,
        Kind::Acl,
        Kind::TrustedApplication,
        Kind::Code,
        Kind::StaticCode,
        Kind::Requirement,
        Kind::Task,
        Kind::SslContext,
    ];

    pub fn type_id(self) -> usize {
        TYPE_ID_BASE + self as usize
    }
}

/// A new object of `kind`; fill it with [`Dict::set`] and hand out its pointer.
pub fn new(kind: Kind) -> Dict {
    let object = Dict::new();
    tag(&object, kind);
    object
}

/// Marks a dictionary as an object of `kind`.
pub fn tag(object: &Dict, kind: Kind) {
    object.put(TAG, cf::number(kind as i64));
}

pub fn kind_of(p: CFRef) -> Option<Kind> {
    if p.is_null() || cf_extra::cf_get_type_id(p) != cf_extra::CF_TYPE_ID_DICTIONARY {
        return None;
    }
    let tag = cf::read_number(cf::get(p, TAG))?;
    Kind::ALL.into_iter().find(|&k| k as i64 == tag)
}

pub fn is(p: CFRef, kind: Kind) -> bool {
    kind_of(p) == Some(kind)
}

/// A field of an object of the given kind; null for anything else.
pub fn field(p: CFRef, kind: Kind, name: &str) -> CFRef {
    if is(p, kind) { cf::get(p, name) } else { std::ptr::null() }
}

pub fn bytes(p: CFRef, kind: Kind, name: &str) -> Option<Vec<u8>> {
    cf::read_data(field(p, kind, name))
}

pub fn text(p: CFRef, kind: Kind, name: &str) -> Option<String> {
    cf::read_string(field(p, kind, name))
}

pub extern "C" fn cf_get_type_id(p: CFRef) -> usize {
    kind_of(p).map(Kind::type_id).unwrap_or_else(|| cf_extra::cf_get_type_id(p))
}

/// Whether `p` is an `NSError` object (CFError and NSError are bridged; errors made here are
/// NSError, which CoreFoundation's own accessors do not read).
fn is_nserror(p: CFRef) -> bool {
    let class = cf::error_class();
    !p.is_null() && cf_extra::cf_get_type_id(p) == 0 && !class.is_null() && cf::send(p, "isKindOfClass:", class as usize, 0, 0) & 0xff != 0
}

pub extern "C" fn cf_error_get_code(error: CFRef) -> isize {
    if is_nserror(error) {
        cf::send(error, "code", 0, 0, 0) as isize
    } else {
        cf_extra::cf_error_get_code(error)
    }
}

pub extern "C" fn cf_error_get_domain(error: CFRef) -> CFRef {
    if is_nserror(error) {
        cf::send(error, "domain", 0, 0, 0) as CFRef
    } else {
        cf_extra::cf_error_get_domain(error)
    }
}

pub extern "C" fn cf_error_copy_description(error: CFRef) -> CFRef {
    if is_nserror(error) {
        let text = cf::send(error, "localizedDescription", 0, 0, 0) as CFRef;
        cf::read_string(text).map_or(std::ptr::null(), |s| cf::string(&s))
    } else {
        cf_extra::cf_error_copy_description(error)
    }
}
