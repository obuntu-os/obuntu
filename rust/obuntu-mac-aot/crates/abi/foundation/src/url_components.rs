//! RFC 3986 URL components (`NSURLComponents` / `NSURLQueryItem` and the Swift
//! `URLComponents` / `URLQueryItem` overlay model).
//!
//! Components are stored percent-encoded, exactly like Foundation: the plain accessors decode
//! on read and encode (with the component's allowed character set) on write, while the
//! `percentEncoded*` accessors expose and accept the stored form unchanged.

use crate::collections::{nsarray_from_vec, nsarray_to_vec};
use crate::payload::{add_class_method, add_method, define_class, get_class, payload_ref, set_payload};
use crate::strings::{nsstring_from_str, nsstring_to_string};
use crate::url_date::nsurl_from_string;
use crate::values::{nsnumber_int, nsnumber_to_val, NumberVal};
use obuntu_abi_objc::runtime::{class_createInstance, objc_msgSend, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::{c_char, c_void};

/// Which characters a component may contain unescaped.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Allowed {
    User,
    Password,
    Host,
    Path,
    Query,
    Fragment,
    QueryItemName,
    QueryItemValue,
}

fn is_unreserved(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~')
}

fn is_sub_delim(b: u8) -> bool {
    matches!(b, b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b',' | b';' | b'=')
}

fn allowed(set: Allowed, b: u8) -> bool {
    let base = is_unreserved(b) || is_sub_delim(b);
    match set {
        Allowed::User | Allowed::Password => base,
        Allowed::Host => base || matches!(b, b'[' | b']' | b':'),
        Allowed::Path => base || matches!(b, b':' | b'@' | b'/'),
        Allowed::Query | Allowed::Fragment => base || matches!(b, b':' | b'@' | b'/' | b'?'),
        Allowed::QueryItemName => (base || matches!(b, b':' | b'@' | b'/' | b'?')) && !matches!(b, b'&' | b'='),
        Allowed::QueryItemValue => (base || matches!(b, b':' | b'@' | b'/' | b'?')) && b != b'&',
    }
}

/// Percent-encodes every byte of `s` that `set` does not allow.
pub fn percent_encode(s: &str, set: Allowed) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if allowed(set, b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Decodes `%XX` escapes; `None` when an escape is malformed or the result is not UTF-8.
pub fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// True when `s` contains only characters legal somewhere in a URL and well-formed escapes.
fn is_valid_url_text(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'%' {
            match s.get(i + 1..i + 3) {
                Some(h) if h.bytes().all(|x| x.is_ascii_hexdigit()) => i += 3,
                _ => return false,
            }
            continue;
        }
        if !(is_unreserved(c) || is_sub_delim(c) || matches!(c, b':' | b'/' | b'?' | b'#' | b'[' | b']' | b'@')) {
            return false;
        }
        i += 1;
    }
    true
}

/// Escapes characters that may not appear in a URL at all (spaces, non-ASCII, `<>"{}|\^\``)
/// and stray `%` signs, leaving structural delimiters and valid escapes untouched.
fn encode_invalid_characters(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let valid_escape = c == b'%' && s.get(i + 1..i + 3).is_some_and(|h| h.bytes().all(|x| x.is_ascii_hexdigit()));
        if valid_escape || is_unreserved(c) || is_sub_delim(c) || matches!(c, b':' | b'/' | b'?' | b'#' | b'[' | b']' | b'@') {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
        i += 1;
    }
    out
}

/// Percent-encoded URL components, as stored by `NSURLComponents`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UrlComponents {
    pub scheme: Option<String>,
    pub user: Option<String>,
    pub password: Option<String>,
    pub host: Option<String>,
    pub port: Option<i64>,
    pub path: String,
    pub query: Option<String>,
    pub fragment: Option<String>,
}

/// One `name[=value]` query pair (decoded).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QueryItem {
    pub name: String,
    pub value: Option<String>,
}

fn split_scheme(s: &str) -> (Option<&str>, &str) {
    let Some(colon) = s.find(':') else { return (None, s) };
    let candidate = &s[..colon];
    let mut chars = candidate.chars();
    let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    if valid { (Some(candidate), &s[colon + 1..]) } else { (None, s) }
}

impl UrlComponents {
    /// Parses a URL string; `None` when it is not a valid RFC 3986 reference.
    pub fn parse(input: &str, encode_invalid: bool) -> Option<Self> {
        let owned;
        let s = if encode_invalid {
            owned = encode_invalid_characters(input);
            owned.as_str()
        } else {
            input
        };
        if !is_valid_url_text(s) {
            return None;
        }
        let mut c = UrlComponents::default();
        let (rest, fragment) = match s.find('#') {
            Some(i) => (&s[..i], Some(&s[i + 1..])),
            None => (s, None),
        };
        let (rest, query) = match rest.find('?') {
            Some(i) => (&rest[..i], Some(&rest[i + 1..])),
            None => (rest, None),
        };
        let (scheme, rest) = split_scheme(rest);
        c.scheme = scheme.map(str::to_owned);
        c.fragment = fragment.map(str::to_owned);
        c.query = query.map(str::to_owned);
        if let Some(after) = rest.strip_prefix("//") {
            let end = after.find('/').unwrap_or(after.len());
            c.parse_authority(&after[..end])?;
            c.path = after[end..].to_owned();
        } else {
            c.path = rest.to_owned();
        }
        Some(c)
    }

    fn parse_authority(&mut self, auth: &str) -> Option<()> {
        let (userinfo, hostport) = match auth.rfind('@') {
            Some(i) => (Some(&auth[..i]), &auth[i + 1..]),
            None => (None, auth),
        };
        if let Some(ui) = userinfo {
            match ui.find(':') {
                Some(i) => {
                    self.user = Some(ui[..i].to_owned());
                    self.password = Some(ui[i + 1..].to_owned());
                }
                None => self.user = Some(ui.to_owned()),
            }
        }
        let (host, port) = if hostport.starts_with('[') {
            let close = hostport.find(']')?;
            let tail = &hostport[close + 1..];
            (&hostport[..=close], tail.strip_prefix(':'))
        } else {
            match hostport.rfind(':') {
                Some(i) => (&hostport[..i], Some(&hostport[i + 1..])),
                None => (hostport, None),
            }
        };
        self.host = Some(host.to_owned());
        self.port = match port {
            Some("") | None => None,
            Some(p) if p.bytes().all(|b| b.is_ascii_digit()) => Some(p.parse().ok()?),
            Some(_) => return None,
        };
        Some(())
    }

    fn has_authority(&self) -> bool {
        self.host.is_some() || self.user.is_some() || self.password.is_some() || self.port.is_some()
    }

    /// The URL string, or `None` when the components cannot form a valid URL.
    pub fn string(&self) -> Option<String> {
        let mut out = String::new();
        if let Some(s) = &self.scheme {
            out.push_str(s);
            out.push(':');
        }
        if self.has_authority() {
            if !self.path.is_empty() && !self.path.starts_with('/') {
                return None;
            }
            out.push_str("//");
            if let Some(u) = &self.user {
                out.push_str(u);
                if let Some(p) = &self.password {
                    out.push(':');
                    out.push_str(p);
                }
                out.push('@');
            }
            out.push_str(self.host.as_deref().unwrap_or(""));
            if let Some(p) = self.port {
                out.push_str(&format!(":{p}"));
            }
        } else if self.path.starts_with("//") {
            return None;
        }
        out.push_str(&self.path);
        if let Some(q) = &self.query {
            out.push('?');
            out.push_str(q);
        }
        if let Some(f) = &self.fragment {
            out.push('#');
            out.push_str(f);
        }
        Some(out)
    }

    pub fn query_items(&self, decode: bool) -> Option<Vec<QueryItem>> {
        let q = self.query.as_ref()?;
        if q.is_empty() {
            return Some(Vec::new());
        }
        let dec = |s: &str| if decode { percent_decode(s).unwrap_or_else(|| s.to_owned()) } else { s.to_owned() };
        Some(
            q.split('&')
                .map(|pair| match pair.find('=') {
                    Some(i) => QueryItem { name: dec(&pair[..i]), value: Some(dec(&pair[i + 1..])) },
                    None => QueryItem { name: dec(pair), value: None },
                })
                .collect(),
        )
    }

    pub fn set_query_items(&mut self, items: Option<&[QueryItem]>, encode: bool) {
        self.query = items.map(|items| {
            items
                .iter()
                .map(|it| {
                    let name = if encode { percent_encode(&it.name, Allowed::QueryItemName) } else { it.name.clone() };
                    match &it.value {
                        Some(v) if encode => format!("{name}={}", percent_encode(v, Allowed::QueryItemValue)),
                        Some(v) => format!("{name}={v}"),
                        None => name,
                    }
                })
                .collect::<Vec<_>>()
                .join("&")
        });
    }
}

/// Decodes an optional stored component.
pub fn decoded(v: &Option<String>) -> Option<String> {
    v.as_deref().and_then(percent_decode)
}

/// Encodes an optional decoded value for storage.
pub fn encoded(v: Option<&str>, set: Allowed) -> Option<String> {
    v.map(|s| percent_encode(s, set))
}

// --- Objective-C classes ---

/// Wraps components in a new `NSURLComponents` (+1).
pub fn nsurlcomponents_new(c: UrlComponents) -> *mut c_void {
    let obj = class_createInstance(get_class("NSURLComponents"), 0);
    if !obj.is_null() {
        set_payload(obj, c);
    }
    obj
}

/// Reads the components of an `NSURLComponents` instance.
pub fn nsurlcomponents_get(obj: *const c_void) -> Option<UrlComponents> {
    unsafe { payload_ref::<UrlComponents>(obj) }.cloned()
}

/// Wraps a query item in a new `NSURLQueryItem` (+1).
pub fn nsurlqueryitem_new(item: QueryItem) -> *mut c_void {
    let obj = class_createInstance(get_class("NSURLQueryItem"), 0);
    if !obj.is_null() {
        set_payload(obj, item);
    }
    obj
}

/// Reads an `NSURLQueryItem` instance.
pub fn nsurlqueryitem_get(obj: *const c_void) -> Option<QueryItem> {
    unsafe { payload_ref::<QueryItem>(obj) }.cloned()
}

fn opt_ns(s: Option<String>) -> *mut c_void {
    s.map(|s| nsstring_from_str(&s)).unwrap_or(std::ptr::null_mut())
}

fn ns_opt(p: *const c_void) -> Option<String> {
    if p.is_null() { None } else { nsstring_to_string(p) }
}

fn with_components(obj: *mut c_void, f: impl FnOnce(&mut UrlComponents)) {
    let mut c = nsurlcomponents_get(obj).unwrap_or_default();
    f(&mut c);
    set_payload(obj, c);
}

extern "C-unwind" fn uc_init(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    set_payload(obj, UrlComponents::default());
    obj
}

extern "C-unwind" fn uc_init_string(obj: *mut c_void, _: *const c_char, s: *const c_void) -> *mut c_void {
    match ns_opt(s).and_then(|s| UrlComponents::parse(&s, false)) {
        Some(c) => {
            set_payload(obj, c);
            obj
        }
        None => std::ptr::null_mut(),
    }
}

extern "C-unwind" fn uc_cls_with_string(cls: *const ObjcClass, _: *const c_char, s: *const c_void) -> *mut c_void {
    ns_opt(s)
        .and_then(|s| UrlComponents::parse(&s, false))
        .map(|c| {
            let obj = class_createInstance(cls, 0);
            set_payload(obj, c);
            obj
        })
        .unwrap_or(std::ptr::null_mut())
}

fn url_string_of(url: *mut c_void) -> Option<String> {
    if url.is_null() {
        return None;
    }
    nsstring_to_string(objc_msgSend(url, intern_sel("absoluteString"), 0, 0, 0, 0))
}

extern "C-unwind" fn uc_init_url(obj: *mut c_void, _: *const c_char, url: *mut c_void, _resolve: bool) -> *mut c_void {
    match url_string_of(url).and_then(|s| UrlComponents::parse(&s, false)) {
        Some(c) => {
            set_payload(obj, c);
            obj
        }
        None => std::ptr::null_mut(),
    }
}

extern "C-unwind" fn uc_cls_with_url(cls: *const ObjcClass, _: *const c_char, url: *mut c_void, r: bool) -> *mut c_void {
    let obj = class_createInstance(cls, 0);
    uc_init_url(obj, std::ptr::null(), url, r)
}

extern "C-unwind" fn uc_url(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    nsurlcomponents_get(obj).and_then(|c| c.string()).map(|s| nsurl_from_string(&s)).unwrap_or(std::ptr::null_mut())
}

extern "C-unwind" fn uc_string(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    opt_ns(nsurlcomponents_get(obj).and_then(|c| c.string()))
}

macro_rules! uc_text_accessors {
    ($get:ident, $set:ident, $get_enc:ident, $set_enc:ident, $field:ident, $allowed:expr) => {
        extern "C-unwind" fn $get(obj: *mut c_void, _: *const c_char) -> *mut c_void {
            opt_ns(nsurlcomponents_get(obj).and_then(|c| decoded(&c.$field)))
        }
        extern "C-unwind" fn $set(obj: *mut c_void, _: *const c_char, v: *const c_void) {
            let v = ns_opt(v);
            with_components(obj, |c| c.$field = encoded(v.as_deref(), $allowed));
        }
        extern "C-unwind" fn $get_enc(obj: *mut c_void, _: *const c_char) -> *mut c_void {
            opt_ns(nsurlcomponents_get(obj).and_then(|c| c.$field))
        }
        extern "C-unwind" fn $set_enc(obj: *mut c_void, _: *const c_char, v: *const c_void) {
            let v = ns_opt(v);
            with_components(obj, |c| c.$field = v);
        }
    };
}

uc_text_accessors!(uc_user, uc_set_user, uc_user_enc, uc_set_user_enc, user, Allowed::User);
uc_text_accessors!(uc_password, uc_set_password, uc_password_enc, uc_set_password_enc, password, Allowed::Password);
uc_text_accessors!(uc_host, uc_set_host, uc_host_enc, uc_set_host_enc, host, Allowed::Host);
uc_text_accessors!(uc_query, uc_set_query, uc_query_enc, uc_set_query_enc, query, Allowed::Query);
uc_text_accessors!(uc_fragment, uc_set_fragment, uc_fragment_enc, uc_set_fragment_enc, fragment, Allowed::Fragment);

extern "C-unwind" fn uc_scheme(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    opt_ns(nsurlcomponents_get(obj).and_then(|c| c.scheme))
}

extern "C-unwind" fn uc_set_scheme(obj: *mut c_void, _: *const c_char, v: *const c_void) {
    let v = ns_opt(v);
    with_components(obj, |c| c.scheme = v);
}

extern "C-unwind" fn uc_path(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    let c = nsurlcomponents_get(obj).unwrap_or_default();
    nsstring_from_str(&percent_decode(&c.path).unwrap_or(c.path))
}

extern "C-unwind" fn uc_set_path(obj: *mut c_void, _: *const c_char, v: *const c_void) {
    let v = ns_opt(v).unwrap_or_default();
    with_components(obj, |c| c.path = percent_encode(&v, Allowed::Path));
}

extern "C-unwind" fn uc_path_enc(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    nsstring_from_str(&nsurlcomponents_get(obj).unwrap_or_default().path)
}

extern "C-unwind" fn uc_set_path_enc(obj: *mut c_void, _: *const c_char, v: *const c_void) {
    let v = ns_opt(v).unwrap_or_default();
    with_components(obj, |c| c.path = v);
}

extern "C-unwind" fn uc_port(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    nsurlcomponents_get(obj).and_then(|c| c.port).map(nsnumber_int).unwrap_or(std::ptr::null_mut())
}

extern "C-unwind" fn uc_set_port(obj: *mut c_void, _: *const c_char, v: *const c_void) {
    let port = if v.is_null() {
        None
    } else {
        match nsnumber_to_val(v) {
            Some(NumberVal::Int(i)) => Some(i),
            Some(NumberVal::UInt(u)) => i64::try_from(u).ok(),
            Some(NumberVal::Double(d)) => Some(d as i64),
            Some(NumberVal::Bool(b)) => Some(b as i64),
            _ => None,
        }
    };
    with_components(obj, |c| c.port = port);
}

fn query_items_to_ns(items: Option<Vec<QueryItem>>) -> *mut c_void {
    items
        .map(|items| nsarray_from_vec(items.into_iter().map(nsurlqueryitem_new).collect()))
        .unwrap_or(std::ptr::null_mut())
}

fn ns_to_query_items(arr: *const c_void) -> Option<Vec<QueryItem>> {
    if arr.is_null() {
        return None;
    }
    Some(nsarray_to_vec(arr).unwrap_or_default().into_iter().filter_map(|o| nsurlqueryitem_get(o)).collect())
}

extern "C-unwind" fn uc_query_items(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    query_items_to_ns(nsurlcomponents_get(obj).and_then(|c| c.query_items(true)))
}

extern "C-unwind" fn uc_set_query_items(obj: *mut c_void, _: *const c_char, arr: *const c_void) {
    let items = ns_to_query_items(arr);
    with_components(obj, |c| c.set_query_items(items.as_deref(), true));
}

extern "C-unwind" fn uc_query_items_enc(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    query_items_to_ns(nsurlcomponents_get(obj).and_then(|c| c.query_items(false)))
}

extern "C-unwind" fn uc_set_query_items_enc(obj: *mut c_void, _: *const c_char, arr: *const c_void) {
    let items = ns_to_query_items(arr);
    with_components(obj, |c| c.set_query_items(items.as_deref(), false));
}

extern "C-unwind" fn uc_copy(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    nsurlcomponents_new(nsurlcomponents_get(obj).unwrap_or_default())
}

extern "C-unwind" fn qi_cls_with(cls: *const ObjcClass, _: *const c_char, name: *const c_void, value: *const c_void) -> *mut c_void {
    let obj = class_createInstance(cls, 0);
    set_payload(obj, QueryItem { name: ns_opt(name).unwrap_or_default(), value: ns_opt(value) });
    obj
}

extern "C-unwind" fn qi_init_with(obj: *mut c_void, _: *const c_char, name: *const c_void, value: *const c_void) -> *mut c_void {
    set_payload(obj, QueryItem { name: ns_opt(name).unwrap_or_default(), value: ns_opt(value) });
    obj
}

extern "C-unwind" fn qi_name(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    nsstring_from_str(&nsurlqueryitem_get(obj).unwrap_or_default().name)
}

extern "C-unwind" fn qi_value(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    opt_ns(nsurlqueryitem_get(obj).and_then(|q| q.value))
}

pub fn register_url_components_classes() {
    let root = get_class("NSObject");
    let uc = define_class::<UrlComponents>("NSURLComponents", root);
    add_method(uc, "init", uc_init as *const c_void);
    add_method(uc, "initWithString:", uc_init_string as *const c_void);
    add_method(uc, "initWithURL:resolvingAgainstBaseURL:", uc_init_url as *const c_void);
    add_class_method(uc, "componentsWithString:", uc_cls_with_string as *const c_void);
    add_class_method(uc, "componentsWithURL:resolvingAgainstBaseURL:", uc_cls_with_url as *const c_void);
    add_method(uc, "URL", uc_url as *const c_void);
    add_method(uc, "string", uc_string as *const c_void);
    add_method(uc, "copyWithZone:", uc_copy as *const c_void);
    let pairs: &[(&str, *const c_void)] = &[
        ("scheme", uc_scheme as *const c_void),
        ("setScheme:", uc_set_scheme as *const c_void),
        ("user", uc_user as *const c_void),
        ("setUser:", uc_set_user as *const c_void),
        ("percentEncodedUser", uc_user_enc as *const c_void),
        ("setPercentEncodedUser:", uc_set_user_enc as *const c_void),
        ("password", uc_password as *const c_void),
        ("setPassword:", uc_set_password as *const c_void),
        ("percentEncodedPassword", uc_password_enc as *const c_void),
        ("setPercentEncodedPassword:", uc_set_password_enc as *const c_void),
        ("host", uc_host as *const c_void),
        ("setHost:", uc_set_host as *const c_void),
        ("percentEncodedHost", uc_host_enc as *const c_void),
        ("setPercentEncodedHost:", uc_set_host_enc as *const c_void),
        ("port", uc_port as *const c_void),
        ("setPort:", uc_set_port as *const c_void),
        ("path", uc_path as *const c_void),
        ("setPath:", uc_set_path as *const c_void),
        ("percentEncodedPath", uc_path_enc as *const c_void),
        ("setPercentEncodedPath:", uc_set_path_enc as *const c_void),
        ("query", uc_query as *const c_void),
        ("setQuery:", uc_set_query as *const c_void),
        ("percentEncodedQuery", uc_query_enc as *const c_void),
        ("setPercentEncodedQuery:", uc_set_query_enc as *const c_void),
        ("fragment", uc_fragment as *const c_void),
        ("setFragment:", uc_set_fragment as *const c_void),
        ("percentEncodedFragment", uc_fragment_enc as *const c_void),
        ("setPercentEncodedFragment:", uc_set_fragment_enc as *const c_void),
        ("queryItems", uc_query_items as *const c_void),
        ("setQueryItems:", uc_set_query_items as *const c_void),
        ("percentEncodedQueryItems", uc_query_items_enc as *const c_void),
        ("setPercentEncodedQueryItems:", uc_set_query_items_enc as *const c_void),
    ];
    for &(sel, imp) in pairs {
        add_method(uc, sel, imp);
    }
    let qi = define_class::<QueryItem>("NSURLQueryItem", root);
    add_class_method(qi, "queryItemWithName:value:", qi_cls_with as *const c_void);
    add_method(qi, "initWithName:value:", qi_init_with as *const c_void);
    add_method(qi, "name", qi_name as *const c_void);
    add_method(qi, "value", qi_value as *const c_void);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_rebuilds_full_urls() {
        let c = UrlComponents::parse("https://u:p@example.com:8443/a%20b/c?x=1&y=two%20words&flag#frag", false).unwrap();
        assert_eq!(c.scheme.as_deref(), Some("https"));
        assert_eq!(decoded(&c.user).as_deref(), Some("u"));
        assert_eq!(decoded(&c.password).as_deref(), Some("p"));
        assert_eq!(c.host.as_deref(), Some("example.com"));
        assert_eq!(c.port, Some(8443));
        assert_eq!(percent_decode(&c.path).as_deref(), Some("/a b/c"));
        assert_eq!(
            c.query_items(true).unwrap(),
            vec![
                QueryItem { name: "x".into(), value: Some("1".into()) },
                QueryItem { name: "y".into(), value: Some("two words".into()) },
                QueryItem { name: "flag".into(), value: None },
            ]
        );
        assert_eq!(c.fragment.as_deref(), Some("frag"));
        assert_eq!(c.string().as_deref(), Some("https://u:p@example.com:8443/a%20b/c?x=1&y=two%20words&flag#frag"));
    }

    #[test]
    fn rejects_invalid_and_encodes_when_asked() {
        assert!(UrlComponents::parse("http://a b.com/", false).is_none());
        assert!(UrlComponents::parse("http://host:12ab/", false).is_none());
        assert!(UrlComponents::parse("http://x/%zz", false).is_none());
        let c = UrlComponents::parse("http://x/a b", true).unwrap();
        assert_eq!(c.path, "/a%20b");
    }

    #[test]
    fn query_item_setter_escapes_like_foundation() {
        let mut c = UrlComponents { scheme: Some("https".into()), host: Some("api.test".into()), path: "/v1".into(), ..Default::default() };
        c.set_query_items(
            Some(&[
                QueryItem { name: "q".into(), value: Some("a&b=c d+e".into()) },
                QueryItem { name: "k=1".into(), value: None },
            ]),
            true,
        );
        assert_eq!(c.string().as_deref(), Some("https://api.test/v1?q=a%26b=c%20d+e&k%3D1"));
        c.path = "relative".into();
        assert!(c.string().is_none(), "authority with a relative path is not a valid URL");
    }
}
