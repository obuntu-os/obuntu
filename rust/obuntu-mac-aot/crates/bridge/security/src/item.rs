//! `SecItem*`: passwords, keys, certificates and identities kept in the Secret Service.
//!
//! An item's secret is the password or the DER of the key or certificate. Its attributes
//! are stored beside it, each with its type, under `a.<name>`; `obuntu.app` keeps one
//! app's items from another's, as access groups do on macOS.

use crate::certificate;
use crate::cf::{self, CFRef, Dict, APPLE_EPOCH};
use crate::identity;
use crate::key::Key;
use crate::object::{self, Kind};
use crate::ossl;
use crate::secret::{self, Item};
use crate::status;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

const APP: &str = "obuntu.app";
const CLASS: &str = "obuntu.class";
/// Owner of items imported from the store this crate used before the Secret Service.
pub const UNCLAIMED: &str = "unclaimed";
const ITEM_REFERENCE: &str = "obuntu-item:";
const IDENTITY_REFERENCE: &str = "obuntu-identity:";

/// `SecKeychainSetUserInteractionAllowed`.
pub static INTERACTION_ALLOWED: AtomicBool = AtomicBool::new(true);

/// The namespace of this app's items: its team identifier, else its bundle identifier.
pub fn owner() -> &'static str {
    static OWNER: OnceLock<String> = OnceLock::new();
    OWNER.get_or_init(crate::codesign::code::application_owner)
}

/// What a key may be used for: attributes of the key half of an identity.
const KEY_ATTRIBUTES: [&str; 12] = ["sign", "decr", "encr", "vrfy", "drve", "wrap", "unwp", "extr", "perm", "type", "bsiz", "atag"];

/// The attributes that make an item of a class unique.
fn primary_keys(class: &str) -> &'static [&'static str] {
    match class {
        "genp" => &["svce", "acct", "sync"],
        "inet" => &["acct", "sdmn", "srvr", "ptcl", "atyp", "port", "path", "sync"],
        "cert" => &["issr", "slnr", "sync"],
        "keys" => &["klbl", "atag", "kcls", "type", "bsiz", "sync"],
        _ => &["name"],
    }
}

/// A value as stored: its type and text.
fn encode(value: CFRef) -> Option<String> {
    if let Some(s) = cf::read_string(value) {
        return Some(format!("s:{s}"));
    }
    if let Some(d) = cf::read_data(value) {
        return Some(format!("x:{}", hex(&d)));
    }
    if let Some(b) = cf::read_boolean(value) {
        return Some(format!("b:{}", b as u8));
    }
    if let Some(n) = cf::read_number(value) {
        return Some(format!("i:{n}"));
    }
    cf::read_date(value).map(|d| format!("t:{}", d as i64))
}

fn decode(stored: &str) -> Option<CFRef> {
    let (kind, text) = stored.split_once(':')?;
    Some(match kind {
        "s" => cf::string(text),
        "x" => cf::data(&unhex(text)?),
        "b" => cf::boolean(text != "0"),
        "i" => cf::number(text.parse().ok()?),
        "t" => cf::date(text.parse().ok()?),
        _ => return None,
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok()).collect()
}

fn now() -> String {
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |t| t.as_secs_f64());
    format!("t:{}", (unix - APPLE_EPOCH) as i64)
}

fn lookup<'a>(attributes: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attributes.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

fn put(attributes: &mut Vec<(String, String)>, name: &str, value: String) {
    match attributes.iter_mut().find(|(k, _)| k == name) {
        Some(slot) => slot.1 = value,
        None => attributes.push((name.to_owned(), value)),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Limit {
    Default,
    One,
    Many(usize),
}

/// A query or a set of attributes, taken apart.
struct Query {
    class: Option<String>,
    /// `(attribute, stored form)` the item must have.
    attributes: Vec<(String, String)>,
    /// `kSecMatch*` constraints.
    matching: Vec<(String, CFRef)>,
    data: Option<Vec<u8>>,
    reference: CFRef,
    persistent: Option<Vec<u8>>,
    limit: Limit,
    return_data: bool,
    return_attributes: bool,
    return_reference: bool,
    return_persistent: bool,
    any_synchronizable: bool,
    unlock: bool,
    skip_locked: bool,
    access_control: CFRef,
}

impl Query {
    fn read(dictionary: CFRef) -> Result<Query, i32> {
        let entries = cf::read_dict(dictionary).ok_or(status::PARAM)?;
        let mut q = Query {
            class: None,
            attributes: Vec::new(),
            matching: Vec::new(),
            data: None,
            reference: std::ptr::null(),
            persistent: None,
            limit: Limit::Default,
            return_data: false,
            return_attributes: false,
            return_reference: false,
            return_persistent: false,
            any_synchronizable: false,
            unlock: INTERACTION_ALLOWED.load(Ordering::Relaxed),
            skip_locked: false,
            access_control: std::ptr::null(),
        };
        for (key, value) in entries {
            match key.as_str() {
                "class" => q.class = cf::read_string(value),
                "r_Data" => q.return_data = cf::read_bool(value),
                "r_Attributes" => q.return_attributes = cf::read_bool(value),
                "r_Ref" => q.return_reference = cf::read_bool(value),
                "r_PersistentRef" => q.return_persistent = cf::read_bool(value),
                "v_Data" => q.data = Some(cf::read_data(value).or_else(|| cf::read_string(value).map(String::into_bytes)).ok_or(status::PARAM)?),
                "v_Ref" => q.reference = value,
                "v_PersistentRef" => q.persistent = Some(cf::read_data(value).ok_or(status::PARAM)?),
                "m_Limit" => {
                    q.limit = match cf::read_string(value).as_deref() {
                        Some("m_LimitAll") => Limit::Many(usize::MAX),
                        Some(_) => Limit::One,
                        None => match cf::read_number(value) {
                            Some(1) => Limit::One,
                            Some(n) if n > 1 => Limit::Many(n as usize),
                            _ => return Err(status::PARAM),
                        },
                    };
                }
                "m_Policy" | "m_DiacriticInsensitive" | "m_WidthInsensitive" => return Err(status::UNIMPLEMENTED),
                "u_AuthUI" => match cf::read_string(value).as_deref() {
                    Some("u_AuthUIF") => q.unlock = false,
                    Some("u_AuthUIS") => {
                        q.unlock = false;
                        q.skip_locked = true;
                    }
                    _ => {}
                },
                // Options about prompting and which keychain: there is one of each here.
                k if k.starts_with("u_") => {}
                "acls" => {}
                "accc" => q.access_control = value,
                k if k.starts_with("m_") => q.matching.push((k.to_owned(), value)),
                "sync" if cf::read_string(value).as_deref() == Some("syna") => q.any_synchronizable = true,
                "sync" => q.attributes.push(("sync".into(), format!("b:{}", cf::read_bool(value) as u8))),
                _ => {
                    if let Some(stored) = encode(value) {
                        q.attributes.push((key, stored));
                    }
                }
            }
        }
        if q.class.is_none() {
            q.class = match object::kind_of(q.reference) {
                Some(Kind::Certificate) => Some("cert".into()),
                Some(Kind::Key) => Some("keys".into()),
                Some(Kind::Identity) => Some("idnt".into()),
                _ => None,
            };
        }
        // A key's type is a string here however it was passed.
        if matches!(q.class.as_deref(), Some("keys" | "idnt")) {
            for (name, value) in &mut q.attributes {
                if let ("type", Some(n)) = (name.as_str(), value.strip_prefix("i:")) {
                    *value = format!("s:{n}");
                }
            }
        }
        Ok(q)
    }

    fn case_insensitive(&self) -> bool {
        self.matching.iter().any(|(k, v)| k == "m_CaseInsensitive" && cf::read_bool(*v))
    }

    fn returns_nothing(&self) -> bool {
        !(self.return_data || self.return_attributes || self.return_reference || self.return_persistent)
    }
}

/// One stored item that matched.
struct Found {
    item: Item,
    attributes: Vec<(String, String)>,
}

impl Found {
    fn class(&self) -> &str {
        lookup(&self.attributes, CLASS).unwrap_or_default()
    }

    /// The named attribute without its type prefix.
    fn text(&self, name: &str) -> &str {
        lookup(&self.attributes, &format!("a.{name}")).and_then(|v| v.split_once(':')).map_or("", |(_, t)| t)
    }
}

/// Whether an item's attributes satisfy the query's (which the search may not have applied).
fn attributes_match(found: &[(String, String)], q: &Query) -> bool {
    attributes_match_these(found, &q.attributes, q)
}

fn attributes_match_these(found: &[(String, String)], wanted: &[(String, String)], q: &Query) -> bool {
    let fold = q.case_insensitive();
    let same = |name: &str, wanted: &str| {
        lookup(found, &format!("a.{name}")).is_some_and(|have| if fold { have.to_lowercase() == wanted.to_lowercase() } else { have == wanted })
    };
    // Without `kSecAttrSynchronizable` only items that are not synchronizable match.
    let synchronizable = q.any_synchronizable || lookup(&q.attributes, "sync").is_some() || same("sync", "b:0") || lookup(found, "a.sync").is_none();
    synchronizable && wanted.iter().all(|(name, value)| same(name, value))
}

/// The stored items of `class` matching the query, for the given owner.
fn search_class(q: &Query, class: &str, app: &str) -> Result<Vec<Found>, i32> {
    let mut wanted = vec![(APP.to_owned(), app.to_owned()), (CLASS.to_owned(), class.to_owned())];
    if !q.case_insensitive() {
        wanted.extend(q.attributes.iter().map(|(k, v)| (format!("a.{k}"), v.clone())));
    }
    let mut found = Vec::new();
    for item in secret::search(&wanted, q.unlock)? {
        if q.skip_locked && item.locked() {
            continue;
        }
        let attributes = item.attributes();
        if attributes_match(&attributes, q) {
            found.push(Found { item, attributes });
        }
    }
    found.sort_by_key(|f| f.item.path());
    Ok(found)
}

/// The items a query names, by persistent reference, object or attributes.
fn find(q: &Query) -> Result<Vec<Found>, i32> {
    let class = q.class.as_deref();
    let item_path = object::text(q.reference, Kind::KeychainItem, "path").or_else(|| {
        let reference = String::from_utf8(q.persistent.clone()?).ok()?;
        reference.strip_prefix(ITEM_REFERENCE).map(str::to_owned)
    });
    if let Some(path) = item_path {
        let item = secret::item_at(&path)?;
        let attributes = item.attributes();
        // A reference must not reach another app's items.
        let ours = lookup(&attributes, APP) == Some(owner());
        let right_class = class.is_none_or(|c| lookup(&attributes, CLASS) == Some(c));
        return Ok(if ours && right_class { vec![Found { item, attributes }] } else { Vec::new() });
    }
    if q.persistent.is_some() {
        return Ok(Vec::new());
    }
    let class = class.ok_or(status::PARAM)?;
    let mut found = search_class(q, class, owner())?;
    // Only a query naming the service claims: listing everything must not.
    if found.is_empty() && class == "genp" && lookup(&q.attributes, "svce").is_some() {
        // Passwords saved before items had owners go to whoever asks for them first.
        for f in search_class(q, class, UNCLAIMED)? {
            let mut attributes = f.attributes;
            put(&mut attributes, APP, owner().to_owned());
            let label = label_of(&attributes);
            f.item.set_attributes(&attributes, &label)?;
            found.push(Found { item: f.item, attributes });
        }
    }
    let wanted = match object::kind_of(q.reference) {
        Some(Kind::Certificate) => certificate::der_of(q.reference),
        Some(Kind::Key) => Key::load(q.reference).and_then(|k| k.der()),
        _ => None,
    };
    if let Some(wanted) = wanted {
        found.retain(|f| f.item.secret().is_ok_and(|s| s == wanted));
    }
    Ok(found)
}

/// Applies the `kSecMatch*` constraints that look inside a certificate.
fn certificate_matches(q: &Query, der: &[u8]) -> bool {
    let Some(x509) = ossl::x509(der) else { return false };
    let info = certificate::info(&x509);
    let summary = info.summary();
    let fold = q.case_insensitive();
    let folded = |s: &str| if fold { s.to_lowercase() } else { s.to_owned() };
    q.matching.iter().all(|(name, value)| {
        let text = || folded(&cf::read_string(*value).unwrap_or_default());
        match name.as_str() {
            "m_SubjectContains" => folded(&summary).contains(&text()),
            "m_SubjectStartsWith" => folded(&summary).starts_with(&text()),
            "m_SubjectEndsWith" => folded(&summary).ends_with(&text()),
            "m_SubjectWholeString" => folded(&summary) == text(),
            "m_EmailAddressIfPresent" => {
                let addresses = certificate::email_addresses(&x509);
                addresses.is_empty() || addresses.iter().any(|a| folded(a) == text())
            }
            "m_Issuers" => cf::read_array(*value).unwrap_or_default().into_iter().filter_map(cf::read_data).any(|d| d == info.issuer_der),
            "m_ValidOnDate" => {
                let unix = cf::read_date(*value).map_or_else(
                    || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_secs() as i64),
                    |d| (d + APPLE_EPOCH) as i64,
                );
                (info.not_before..=info.not_after).contains(&unix)
            }
            "m_TrustedOnly" if cf::read_bool(*value) => {
                let chain = [der.to_vec()];
                let request =
                    crate::trust::Request { chain: &chain, anchors: &[], system_anchors: true, ssl: None, time: None, options: 0 };
                crate::trust::verify(&request).trusted()
            }
            _ => true,
        }
    })
}

/// Restricts results to `kSecMatchItemList`.
fn in_item_list(q: &Query, secret: &[u8], path: &str) -> bool {
    let Some((_, list)) = q.matching.iter().find(|(k, _)| k == "m_ItemList") else { return true };
    cf::read_array(*list).unwrap_or_default().into_iter().any(|r| {
        object::text(r, Kind::KeychainItem, "path").is_some_and(|p| p == path)
            || certificate::der_of(r).is_some_and(|d| d == secret)
            || Key::load(r).and_then(|k| k.der()).is_some_and(|d| d == secret)
    })
}

pub fn item_object(path: &str) -> CFRef {
    let item = object::new(Kind::KeychainItem);
    item.put("path", cf::string(path));
    item.0
}

fn key_of(found: &Found, secret: &[u8]) -> Option<Key> {
    if found.text("kcls") == "1" { Key::from_private_der(secret) } else { Key::from_public_der(secret) }
}

/// The attributes as the app sees them.
fn attributes_dictionary(found: &[(String, String)]) -> Dict {
    let d = Dict::new();
    for (name, stored) in found {
        if let Some(name) = name.strip_prefix("a.") {
            // Primary keys the app never set are stored empty.
            if stored != "s:" {
                if let Some(value) = decode(stored) {
                    d.put(name, value);
                }
            }
        }
    }
    if let Some(class) = lookup(found, CLASS) {
        d.put("class", cf::string(class));
    }
    d
}

/// One result, shaped by what the query asks to get back.
fn present(q: &Query, mut attributes: Option<Dict>, data: Option<Vec<u8>>, reference: CFRef, persistent: &str) -> CFRef {
    let wanted = [q.return_data, q.return_attributes, q.return_reference, q.return_persistent];
    let count = wanted.iter().filter(|&&w| w).count();
    let data = data.map(|d| cf::data(&d));
    let persistent = cf::data(persistent.as_bytes());
    if count == 1 && !q.return_attributes {
        let (value, others) = if q.return_data {
            (data.unwrap_or(std::ptr::null()), [reference, persistent])
        } else if q.return_reference {
            (reference, [data.unwrap_or(std::ptr::null()), persistent])
        } else {
            (persistent, [data.unwrap_or(std::ptr::null()), reference])
        };
        others.into_iter().for_each(cf::release);
        return value;
    }
    let d = attributes.take().unwrap_or_default();
    if let Some(data) = data {
        if q.return_data {
            d.set("v_Data", data);
        }
        cf::release(data);
    }
    if q.return_reference {
        d.set("v_Ref", reference);
    }
    cf::release(reference);
    if q.return_persistent {
        d.set("v_PersistentRef", persistent);
    }
    cf::release(persistent);
    d.0
}

fn result_of(q: &Query, f: &Found) -> Result<CFRef, i32> {
    let class = f.class().to_owned();
    let needs_secret = q.return_data || (q.return_reference && matches!(class.as_str(), "cert" | "keys"));
    let secret = if needs_secret { Some(f.item.secret()?) } else { None };
    let path = f.item.path();
    let reference = match (q.return_reference, class.as_str(), &secret) {
        (false, ..) => std::ptr::null(),
        (true, "cert", Some(s)) => certificate::object(s).ok_or(status::DECODE)?,
        (true, "keys", Some(s)) => key_of(f, s).ok_or(status::DECODE)?.object(),
        _ => item_object(&path),
    };
    let data = match &secret {
        // A key's data is its external representation.
        Some(s) if class == "keys" && q.return_data => Some(key_of(f, s).and_then(|k| k.external()).ok_or(status::DECODE)?),
        Some(s) if q.return_data => Some(s.clone()),
        _ => None,
    };
    let attributes = q.return_attributes.then(|| attributes_dictionary(&f.attributes));
    Ok(present(q, attributes, data, reference, &format!("{ITEM_REFERENCE}{path}")))
}

struct FoundIdentity {
    certificate: Found,
    key: Found,
    der: Vec<u8>,
    private: Vec<u8>,
}

/// Identities are certificates whose private key is also in the keychain.
fn find_identities(q: &Query) -> Result<Vec<FoundIdentity>, i32> {
    let mut any = Query::read(Dict::new().0)?;
    any.unlock = q.unlock;
    any.skip_locked = q.skip_locked;
    any.any_synchronizable = true;
    let mut certificates = search_class(&any, "cert", owner())?;
    // The query's attributes describe the certificate, but for those about the key.
    let (of_key, of_certificate): (Vec<_>, Vec<_>) = q.attributes.iter().cloned().partition(|(name, _)| KEY_ATTRIBUTES.contains(&name.as_str()));
    certificates.retain(|c| attributes_match_these(&c.attributes, &of_certificate, q));
    let wanted = identity::certificate_of(q.reference).and_then(certificate::der_of);
    let reference = q.persistent.as_deref().and_then(|p| std::str::from_utf8(p).ok()?.strip_prefix(IDENTITY_REFERENCE));
    let mut identities = Vec::new();
    for found in certificates {
        any.attributes = vec![("klbl".into(), format!("x:{}", found.text("pkhh"))), ("kcls".into(), "s:1".into())];
        any.attributes.extend(of_key.iter().cloned());
        let Some(key) = search_class(&any, "keys", owner())?.into_iter().next() else { continue };
        if reference.is_some_and(|r| r != format!("{}\n{}", found.item.path(), key.item.path())) {
            continue;
        }
        let der = found.item.secret()?;
        if wanted.as_ref().is_some_and(|w| *w != der) || !certificate_matches(q, &der) || !in_item_list(q, &der, &found.item.path()) {
            continue;
        }
        let private = key.item.secret()?;
        identities.push(FoundIdentity { certificate: found, key, der, private });
    }
    Ok(identities)
}

fn identity_result(q: &Query, i: &FoundIdentity) -> Result<CFRef, i32> {
    let reference = if q.return_reference {
        let certificate = certificate::object(&i.der).ok_or(status::DECODE)?;
        let key = Key::from_private_der(&i.private).ok_or(status::DECODE)?.object();
        let identity = identity::object(certificate, key);
        cf::release(certificate);
        cf::release(key);
        identity
    } else {
        std::ptr::null()
    };
    let attributes = q.return_attributes.then(|| {
        let d = attributes_dictionary(&i.certificate.attributes);
        d.put("class", cf::string("idnt"));
        d
    });
    let persistent = format!("{IDENTITY_REFERENCE}{}\n{}", i.certificate.item.path(), i.key.item.path());
    // An identity has no data of its own.
    Ok(present(q, attributes, None, reference, &persistent))
}

/// Gathers results as one value or, for a match limit above one, an array.
fn collect(q: &Query, results: Vec<Result<CFRef, i32>>, out: *mut CFRef) -> i32 {
    if results.is_empty() {
        return status::ITEM_NOT_FOUND;
    }
    let mut values = Vec::with_capacity(results.len());
    for result in results {
        match result {
            Ok(value) => values.push(value),
            Err(status) => {
                values.into_iter().for_each(cf::release);
                return status;
            }
        }
    }
    if q.returns_nothing() {
        values.into_iter().for_each(cf::release);
        return status::SUCCESS;
    }
    let value = if matches!(q.limit, Limit::Many(_)) {
        cf::array_owned(values)
    } else {
        let mut values = values.into_iter();
        let first = values.next().unwrap_or(std::ptr::null());
        values.for_each(cf::release);
        first
    };
    cf::give(out, value);
    status::SUCCESS
}

fn limit_count(q: &Query) -> usize {
    match q.limit {
        Limit::Many(n) => n,
        _ => 1,
    }
}

fn copy_matching(query: CFRef, out: *mut CFRef) -> Result<i32, i32> {
    crate::legacy::import_old_store();
    let mut q = Query::read(query)?;
    if q.class.is_none() && q.persistent.as_deref().is_some_and(|p| p.starts_with(IDENTITY_REFERENCE.as_bytes())) {
        q.class = Some("idnt".into());
    }
    if q.class.as_deref() == Some("idnt") {
        let found = find_identities(&q)?;
        let results = found.iter().take(limit_count(&q)).map(|i| identity_result(&q, i)).collect();
        return Ok(collect(&q, results, out));
    }
    let mut found = find(&q)?;
    if q.matching.iter().any(|(k, _)| k != "m_CaseInsensitive" && k != "m_SearchList") {
        let is_certificate = q.class.as_deref() == Some("cert");
        found.retain(|f| {
            let Ok(secret) = f.item.secret() else { return false };
            (!is_certificate || certificate_matches(&q, &secret)) && in_item_list(&q, &secret, &f.item.path())
        });
    }
    let results = found.iter().take(limit_count(&q)).map(|f| result_of(&q, f)).collect();
    Ok(collect(&q, results, out))
}

fn label_of(attributes: &[(String, String)]) -> String {
    ["a.labl", "a.srvr", "a.svce", "a.acct"]
        .iter()
        .filter_map(|name| lookup(attributes, name)?.split_once(':').map(|(_, t)| t))
        .find(|t| !t.is_empty())
        .unwrap_or("Obuntu keychain item")
        .to_owned()
}

/// What `kSecAttrAccessControl` may ask that cannot be enforced here: proof of the user's
/// presence, a fingerprint, the passcode or an application password.
fn access_control_is_supported(access_control: CFRef) -> bool {
    let flags = cf::read_number(object::field(access_control, Kind::AccessControl, "flags")).unwrap_or(0);
    flags & 0x8000_001f == 0
}

/// Fills in the attributes a certificate or key determines, and returns the secret to store.
fn describe_value(q: &Query, class: &str, attributes: &mut Vec<(String, String)>) -> Result<Vec<u8>, i32> {
    match class {
        "cert" => {
            let der = certificate::der_of(q.reference).or_else(|| q.data.clone()).ok_or(status::PARAM)?;
            let info = certificate::info(&ossl::x509(&der).ok_or(status::DECODE)?);
            let public = Key::from_public_der(&info.public_key).and_then(|k| k.label_hash());
            let derived = [
                ("labl", format!("s:{}", info.summary())),
                ("subj", format!("x:{}", hex(&info.subject_der))),
                ("issr", format!("x:{}", hex(&info.issuer_der))),
                ("slnr", format!("x:{}", hex(&info.serial))),
                ("pkhh", format!("x:{}", hex(public.as_ref().map_or(&[][..], |h| h)))),
                ("ctyp", "i:3".to_owned()),
                ("cenc", "i:3".to_owned()),
            ];
            for (name, value) in derived {
                if name != "labl" || lookup(attributes, "a.labl").is_none() {
                    put(attributes, &format!("a.{name}"), value);
                }
            }
            Ok(der)
        }
        "keys" => {
            let key = match Key::load(q.reference) {
                Some(key) => key,
                None => {
                    let bytes = q.data.as_deref().ok_or(status::PARAM)?;
                    let text = |name: &str| lookup(attributes, name).and_then(|v| v.split_once(':')).map(|(_, t)| t.to_owned());
                    let (kind, class) = (text("a.type").ok_or(status::PARAM)?, text("a.kcls").ok_or(status::PARAM)?);
                    Key::from_external(bytes, &kind, class == "1").ok_or(status::DECODE)?
                }
            };
            put(attributes, "a.type", format!("s:{}", if key.is_rsa() { "42" } else { "73" }));
            put(attributes, "a.kcls", format!("s:{}", if key.private { "1" } else { "0" }));
            put(attributes, "a.bsiz", format!("i:{}", key.bits()));
            let derives = key.private && !key.is_rsa();
            let uses = [("sign", key.private), ("decr", key.private), ("vrfy", !key.private), ("encr", !key.private), ("drve", derives), ("perm", true)];
            for (name, allowed) in uses {
                let name = format!("a.{name}");
                if lookup(attributes, &name).is_none() {
                    put(attributes, &name, format!("b:{}", allowed as u8));
                }
            }
            if lookup(attributes, "a.klbl").is_none() {
                let hash = key.label_hash().ok_or(status::DECODE)?;
                put(attributes, "a.klbl", format!("x:{}", hex(&hash)));
            }
            key.der().ok_or(status::DECODE)
        }
        _ => Ok(q.data.clone().unwrap_or_default()),
    }
}

/// Saves a new item and returns it with its attributes.
fn add_item(q: &Query, class: &str) -> Result<Found, i32> {
    crate::legacy::import_old_store();
    let mut attributes = vec![(APP.to_owned(), owner().to_owned()), (CLASS.to_owned(), class.to_owned())];
    attributes.extend(q.attributes.iter().map(|(k, v)| (format!("a.{k}"), v.clone())));
    let secret = describe_value(q, class, &mut attributes)?;
    for name in primary_keys(class) {
        let name = format!("a.{name}");
        if lookup(&attributes, &name).is_none() {
            put(&mut attributes, &name, if name == "a.sync" { "b:0".into() } else { "s:".into() });
        }
    }
    let identity: Vec<(String, String)> = attributes
        .iter()
        .filter(|(k, _)| k == APP || k == CLASS || k.strip_prefix("a.").is_some_and(|n| primary_keys(class).contains(&n)))
        .cloned()
        .collect();
    if !secret::search(&identity, q.unlock)?.is_empty() {
        return Err(status::DUPLICATE_ITEM);
    }
    if matches!(class, "genp" | "inet") && lookup(&attributes, "a.pdmn").is_none() {
        put(&mut attributes, "a.pdmn", "s:ak".into());
    }
    if lookup(&attributes, "a.agrp").is_none() {
        put(&mut attributes, "a.agrp", format!("s:{}", owner()));
    }
    put(&mut attributes, "a.cdat", now());
    put(&mut attributes, "a.mdat", now());
    let item = secret::create(&label_of(&attributes), &attributes, &secret, q.unlock)?;
    Ok(Found { item, attributes })
}

fn check_addable(q: &Query) -> Result<(), i32> {
    if q.attributes.iter().any(|(k, _)| k == "tkid") || !access_control_is_supported(q.access_control) {
        return Err(status::UNIMPLEMENTED);
    }
    Ok(())
}

fn add(attributes: CFRef, out: *mut CFRef) -> Result<i32, i32> {
    let mut q = Query::read(attributes)?;
    check_addable(&q)?;
    let class = q.class.clone().ok_or(status::PARAM)?;
    if class == "idnt" {
        let certificate = identity::certificate_of(q.reference).ok_or(status::PARAM)?;
        let key = identity::key_of(q.reference).ok_or(status::PARAM)?;
        q.reference = key;
        match add_item(&q, "keys") {
            Ok(_) | Err(status::DUPLICATE_ITEM) => {}
            Err(e) => return Err(e),
        }
        q.reference = certificate;
        add_item(&q, "cert")?;
        crate::legacy::notify(crate::legacy::Event::Added, "");
        return Ok(status::SUCCESS);
    }
    if !matches!(class.as_str(), "genp" | "inet" | "cert" | "keys") {
        return Err(status::PARAM);
    }
    let found = add_item(&q, &class)?;
    crate::legacy::notify(crate::legacy::Event::Added, &found.item.path());
    if !q.returns_nothing() {
        cf::give(out, result_of(&q, &found)?);
    }
    Ok(status::SUCCESS)
}

fn update(query: CFRef, changes: CFRef) -> Result<i32, i32> {
    let q = Query::read(query)?;
    let new = Query::read(changes)?;
    check_addable(&new)?;
    if new.class.is_some() {
        return Err(status::PARAM);
    }
    let found = find(&q)?;
    if found.is_empty() {
        return Err(status::ITEM_NOT_FOUND);
    }
    for f in found {
        let class = f.class().to_owned();
        let mut attributes = f.attributes.clone();
        for (name, value) in &new.attributes {
            put(&mut attributes, &format!("a.{name}"), value.clone());
        }
        let keys = primary_keys(&class);
        let renamed = new.attributes.iter().any(|(name, value)| keys.contains(&name.as_str()) && lookup(&f.attributes, &format!("a.{name}")) != Some(value));
        if renamed {
            let identity: Vec<(String, String)> = attributes
                .iter()
                .filter(|(k, _)| k == APP || k == CLASS || k.strip_prefix("a.").is_some_and(|n| keys.contains(&n)))
                .cloned()
                .collect();
            if !secret::search(&identity, q.unlock)?.is_empty() {
                return Err(status::DUPLICATE_ITEM);
            }
        }
        if let Some(data) = &new.data {
            f.item.set_secret(data)?;
        }
        put(&mut attributes, "a.mdat", now());
        let label = label_of(&attributes);
        f.item.set_attributes(&attributes, &label)?;
        crate::legacy::notify(crate::legacy::Event::Updated, &f.item.path());
    }
    Ok(status::SUCCESS)
}

fn delete(query: CFRef) -> Result<i32, i32> {
    let mut q = Query::read(query)?;
    if q.class.is_none() && q.persistent.as_deref().is_some_and(|p| p.starts_with(IDENTITY_REFERENCE.as_bytes())) {
        q.class = Some("idnt".into());
    }
    let paths: Vec<Item> = if q.class.as_deref() == Some("idnt") {
        find_identities(&q)?.into_iter().flat_map(|i| [i.certificate.item, i.key.item]).collect()
    } else {
        find(&q)?.into_iter().map(|f| f.item).collect()
    };
    if paths.is_empty() {
        return Err(status::ITEM_NOT_FOUND);
    }
    // A match limit of one deletes one; without a limit everything that matches goes.
    let limit = match q.limit {
        Limit::Default => usize::MAX,
        _ => limit_count(&q),
    };
    for item in paths.into_iter().take(limit) {
        let path = item.path();
        item.delete()?;
        crate::legacy::notify(crate::legacy::Event::Deleted, &path);
    }
    Ok(status::SUCCESS)
}

/// Saves a key made with `kSecAttrIsPermanent`.
pub fn store_key(key: CFRef, parameters: CFRef, private_attributes: CFRef) -> i32 {
    let run = || -> Result<(), i32> {
        let mut q = Query::read(Dict::new().0)?;
        for source in [parameters, private_attributes] {
            for name in ["atag", "labl", "agrp", "pdmn", "klbl"] {
                if let Some(value) = encode(cf::get(source, name)) {
                    put(&mut q.attributes, name, value);
                }
            }
        }
        q.access_control = cf::get(private_attributes, "accc");
        check_addable(&q)?;
        q.reference = key;
        add_item(&q, "keys").map(drop)
    };
    run().err().unwrap_or(status::SUCCESS)
}

pub extern "C" fn sec_item_add(attributes: CFRef, result: *mut CFRef) -> i32 {
    if !result.is_null() {
        unsafe { *result = std::ptr::null() };
    }
    add(attributes, result).unwrap_or_else(|e| e)
}

pub extern "C" fn sec_item_copy_matching(query: CFRef, result: *mut CFRef) -> i32 {
    if !result.is_null() {
        unsafe { *result = std::ptr::null() };
    }
    copy_matching(query, result).unwrap_or_else(|e| e)
}

pub extern "C" fn sec_item_update(query: CFRef, attributes: CFRef) -> i32 {
    update(query, attributes).unwrap_or_else(|e| e)
}

pub extern "C" fn sec_item_delete(query: CFRef) -> i32 {
    delete(query).unwrap_or_else(|e| e)
}
