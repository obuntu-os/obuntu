//! Who an app is to a server: `NSURLCredential`, the place that asks for it
//! (`NSURLProtectionSpace`), the question (`NSURLAuthenticationChallenge`) and what is kept of
//! the answers (`NSURLCredentialStorage`).
//!
//! What is kept stays until the app ends, also if it is meant to stay for good: an app that
//! wants that has the keychain, which it can put it in itself.

use crate::props::{define_class, load, properties, store, Kind};
use crate::support::*;
use std::sync::OnceLock;

const CREDENTIAL: &str = "NSURLCredential";
const SPACE: &str = "NSURLProtectionSpace";
const STORAGE: &str = "NSURLCredentialStorage";
const CHALLENGE: &str = "NSURLAuthenticationChallenge";

fn get(o: Id, k: &'static str) -> Id {
    load(o, k) as Id
}
fn set(o: Id, k: &'static str, v: Id) {
    store(o, k, Kind::Strong, v as u64);
}
fn new(c: &str) -> Id {
    objc_autorelease(send(class(c), "new", &[]))
}

// ---------------------------------------------------------------- Credentials

extern "C-unwind" fn c_init(this: Id, _: Sel, user: Id, password: Id, lasts: usize) -> Id {
    store(this, "user", Kind::Copy, user as u64);
    store(this, "password", Kind::Copy, password as u64);
    store(this, "persistence", Kind::Int, lasts as u64);
    this
}
extern "C-unwind" fn c_new(_: Id, s: Sel, user: Id, password: Id, lasts: usize) -> Id {
    c_init(new(CREDENTIAL), s, user, password, lasts)
}
extern "C-unwind" fn c_init_trust(this: Id, _: Sel, trust: Id) -> Id {
    set(this, "trust", trust);
    this
}
extern "C-unwind" fn c_new_trust(_: Id, s: Sel, trust: Id) -> Id {
    c_init_trust(new(CREDENTIAL), s, trust)
}
extern "C-unwind" fn c_init_identity(this: Id, _: Sel, identity: Id, certificates: Id, lasts: usize) -> Id {
    set(this, "identity", identity);
    set(this, "certificates", if certificates.is_null() { array(Vec::new()) } else { certificates });
    store(this, "persistence", Kind::Int, lasts as u64);
    this
}
extern "C-unwind" fn c_new_identity(_: Id, s: Sel, identity: Id, certificates: Id, lasts: usize) -> Id {
    c_init_identity(new(CREDENTIAL), s, identity, certificates, lasts)
}
extern "C-unwind" fn c_has_password(this: Id, _: Sel) -> bool {
    !get(this, "password").is_null()
}
extern "C-unwind" fn same_one(this: Id, _: Sel, _zone: usize) -> Id {
    objc_retain(this)
}
/// The name and the password in one.
pub fn words(credential: Id) -> Option<(String, String)> {
    is_a(credential, CREDENTIAL).then(|| Some((string(get(credential, "user"))?, string(get(credential, "password")).unwrap_or_default())))?
}

// ---------------------------------------------------------------- Places

fn fill(this: Id, host: Id, port: usize, protocol: Id, realm: Id, method: Id) -> Id {
    store(this, "host", Kind::Copy, host as u64);
    store(this, "port", Kind::Int, port as u64);
    store(this, "protocol", Kind::Copy, protocol as u64);
    store(this, "realm", Kind::Copy, realm as u64);
    let usual = text("NSURLAuthenticationMethodDefault");
    store(this, "authenticationMethod", Kind::Copy, if method.is_null() { usual } else { method } as u64);
    this
}
extern "C-unwind" fn p_init(this: Id, _: Sel, host: Id, port: usize, protocol: Id, realm: Id, method: Id) -> Id {
    fill(this, host, port, protocol, realm, method)
}
extern "C-unwind" fn p_init_proxy(this: Id, _: Sel, host: Id, port: usize, kind: Id, realm: Id, method: Id) -> Id {
    store(this, "proxyType", Kind::Copy, kind as u64);
    fill(this, host, port, NIL, realm, method)
}
extern "C-unwind" fn p_is_proxy(this: Id, _: Sel) -> bool {
    !get(this, "proxyType").is_null()
}
fn method_of(space: Id) -> String {
    string(get(space, "authenticationMethod")).unwrap_or_default()
}
extern "C-unwind" fn p_is_safe(this: Id, _: Sel) -> bool {
    let secure = string(get(this, "protocol")).is_some_and(|p| p.eq_ignore_ascii_case("https"));
    secure || matches!(method_of(this).as_str(), "NSURLAuthenticationMethodHTTPDigest" | "NSURLAuthenticationMethodNTLM" | "NSURLAuthenticationMethodNegotiate")
}
/// What says that it is the same place.
fn key(space: Id) -> [String; 5] {
    let t = |k| string(get(space, k)).unwrap_or_default();
    // How it asks can be another each time, except when it wants no name at all.
    let method = Some(method_of(space)).filter(|m| m.ends_with("Certificate") || m.ends_with("Trust")).unwrap_or_default();
    [t("host").to_ascii_lowercase(), load(space, "port").to_string(), t("protocol").to_ascii_lowercase(), t("realm"), method]
}
extern "C-unwind" fn p_equal(this: Id, _: Sel, other: Id) -> bool {
    this == other || is_a(other, SPACE) && key(this) == key(other) && method_of(this) == method_of(other)
}
extern "C-unwind" fn p_hash(this: Id, _: Sel) -> usize {
    key(this).concat().bytes().fold(5381, |h: usize, b| h.wrapping_mul(33) ^ b as usize)
}

/// What a server said with its refusal: how it asks, and of what.
#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub method: &'static str,
    pub realm: String,
    /// What libcurl calls that way.
    pub way: i64,
}
/// The best of the ways that a server offers.
pub fn question(headers: &[(String, String)], proxy: bool) -> Option<Question> {
    let name = if proxy { "proxy-authenticate" } else { "www-authenticate" };
    let ways = [("digest", "NSURLAuthenticationMethodHTTPDigest", 2), ("basic", "NSURLAuthenticationMethodHTTPBasic", 1), ("ntlm", "NSURLAuthenticationMethodNTLM", 8)];
    let all: Vec<&str> = headers.iter().filter(|h| h.0.eq_ignore_ascii_case(name)).map(|h| h.1.trim()).collect();
    ways.iter().find_map(|&(word, method, way)| {
        let h = all.iter().find_map(|h| h.to_ascii_lowercase().match_indices(word).map(|m| m.0).find(|&i| (i == 0 || h[..i].trim_end().ends_with(',')) && h[i + word.len()..].chars().next().is_none_or(|c| c == ' ' || c == ',')).map(|i| &h[i..]))?;
        let realm = h.to_ascii_lowercase().find("realm=").map(|i| h[i + 6..].trim_start()).map(|r| match r.strip_prefix('"') {
            Some(q) => q.split('"').next().unwrap_or_default(),
            None => r.split([',', ' ']).next().unwrap_or_default(),
        });
        Some(Question { method, realm: realm.unwrap_or_default().into(), way })
    })
}
pub fn space(url: Id, q: &Question) -> Id {
    let scheme = send(url, "scheme", &[]);
    let port = send(url, "port", &[]);
    let usual = if string(scheme).is_some_and(|s| s == "https") { 443 } else { 80 };
    let port = if port.is_null() { usual } else { send(port, "integerValue", &[]) as usize };
    fill(new(SPACE), send(url, "host", &[]), port, scheme, text(&q.realm), text(q.method))
}
pub fn challenge(space: Id, proposed: Id, failures: usize, response: Id) -> Id {
    let c = new(CHALLENGE);
    for (k, v) in [("protectionSpace", space), ("proposedCredential", proposed), ("failureResponse", response)] {
        set(c, k, v);
    }
    store(c, "previousFailureCount", Kind::Int, failures as u64);
    c
}
extern "C-unwind" fn q_init(this: Id, _: Sel, space: Id, proposed: Id, failures: usize, response: Id, error: Id, sender: Id) -> Id {
    for (k, v) in [("protectionSpace", space), ("proposedCredential", proposed), ("failureResponse", response), ("error", error), ("sender", sender)] {
        set(this, k, v);
    }
    store(this, "previousFailureCount", Kind::Int, failures as u64);
    this
}

// ---------------------------------------------------------------- What is kept

struct Kept {
    space: Held,
    credential: Held,
    is_default: bool,
}
#[derive(Default)]
struct Storage(Vec<Kept>);
extern "C-unwind" fn s_shared(_: Id, _: Sel) -> Id {
    static S: OnceLock<usize> = OnceLock::new();
    *S.get_or_init(|| pooled(|| objc_retain(make(class(STORAGE), Storage::default())) as usize)) as Id
}
fn user(c: Id) -> String {
    string(get(c, "user")).unwrap_or_default()
}
fn at(this: Id, space: Id) -> Vec<(Held, bool)> {
    let k = key(space);
    with::<Storage, _>(this, |s| s.0.iter().filter(|e| key(e.space.get()) == k).map(|e| (e.credential.clone(), e.is_default)).collect())
}
extern "C-unwind" fn s_at(this: Id, _: Sel, space: Id) -> Id {
    if space.is_null() {
        return NIL;
    }
    let d = send(class("NSMutableDictionary"), "dictionary", &[]);
    let all = at(this, space);
    if all.is_empty() {
        return NIL;
    }
    for (c, _) in &all {
        send(d, "setObject:forKey:", &[c.get() as usize, text(&user(c.get())) as usize]);
    }
    d
}
extern "C-unwind" fn s_all(this: Id, s: Sel) -> Id {
    let spaces: Vec<Held> = with::<Storage, _>(this, |s| s.0.iter().map(|e| e.space.clone()).collect());
    let d = send(class("NSMutableDictionary"), "dictionary", &[]);
    for p in &spaces {
        send(d, "setObject:forKey:", &[s_at(this, s, p.get()) as usize, p.get() as usize]);
    }
    d
}
fn keep(this: Id, credential: Id, space: Id, is_default: bool) {
    const NOT_AT_ALL: u64 = 0;
    if credential.is_null() || space.is_null() || !is_default && load(credential, "persistence") == NOT_AT_ALL {
        return;
    }
    let (k, u) = (key(space), user(credential));
    let new = Kept { space: Held::new(space), credential: Held::new(credential), is_default };
    let _old: Vec<Kept> = with::<Storage, _>(this, |s| {
        let (old, mut kept): (Vec<Kept>, Vec<Kept>) = std::mem::take(&mut s.0).into_iter().partition(|e| key(e.space.get()) == k && user(e.credential.get()) == u);
        if is_default {
            kept.iter_mut().filter(|e| key(e.space.get()) == k).for_each(|e| e.is_default = false);
        }
        let was = old.iter().any(|e| e.is_default);
        kept.push(Kept { is_default: is_default || was, ..new });
        s.0 = kept;
        old
    });
    let own = Held::new(this);
    obuntu_abi_darwin::queues::on_main_queue(move || pooled(|| notify("NSURLCredentialStorageChangedNotification", own.get(), NIL)));
}
extern "C-unwind" fn s_put(this: Id, _: Sel, c: Id, space: Id) {
    keep(this, c, space, false);
}
extern "C-unwind" fn s_put_default(this: Id, _: Sel, c: Id, space: Id) {
    keep(this, c, space, true);
}
extern "C-unwind" fn s_default(this: Id, _: Sel, space: Id) -> Id {
    if space.is_null() {
        return NIL;
    }
    at(this, space).into_iter().find(|c| c.1).map_or(NIL, |c| objc_autorelease(objc_retain(c.0.get())))
}
extern "C-unwind" fn s_remove(this: Id, _: Sel, c: Id, space: Id) {
    if c.is_null() || space.is_null() {
        return;
    }
    let (k, u) = (key(space), user(c));
    let _old: Vec<Kept> = with::<Storage, _>(this, |s| {
        let (old, kept) = std::mem::take(&mut s.0).into_iter().partition(|e| key(e.space.get()) == k && user(e.credential.get()) == u);
        s.0 = kept;
        old
    });
}
extern "C-unwind" fn s_remove_how(this: Id, s: Sel, c: Id, space: Id, _how: Id) {
    s_remove(this, s, c, space);
}
extern "C-unwind" fn s_get_task(this: Id, s: Sel, space: Id, _task: Id, block: Id) {
    call(block, &[s_at(this, s, space) as u64]);
}
extern "C-unwind" fn s_default_task(this: Id, s: Sel, space: Id, _task: Id, block: Id) {
    call(block, &[s_default(this, s, space) as u64]);
}
extern "C-unwind" fn s_put_task(this: Id, _: Sel, c: Id, space: Id, _task: Id) {
    keep(this, c, space, false);
}
extern "C-unwind" fn s_put_default_task(this: Id, _: Sel, c: Id, space: Id, _task: Id) {
    keep(this, c, space, true);
}

pub fn register() {
    let object = class("NSObject") as *const _;
    let c = define_class(CREDENTIAL, object);
    properties(c, Kind::Copy, &["user", "password"]);
    properties(c, Kind::Strong, &["identity", "certificates"]);
    properties(c, Kind::Int, &["persistence"]);
    class_methods(c as Id, &[("credentialWithUser:password:persistence:", c_new as P), ("credentialForTrust:", c_new_trust as P), ("credentialWithIdentity:certificates:persistence:", c_new_identity as P)]);
    methods(c as Id, &[
        ("initWithUser:password:persistence:", c_init as P), ("initWithTrust:", c_init_trust as P), ("initWithIdentity:certificates:persistence:", c_init_identity as P),
        ("hasPassword", c_has_password as P), ("copyWithZone:", same_one as P),
    ]);
    let p = define_class(SPACE, object);
    properties(p, Kind::Copy, &["host", "protocol", "realm", "authenticationMethod", "proxyType"]);
    properties(p, Kind::Strong, &["distinguishedNames", "serverTrust"]);
    properties(p, Kind::Int, &["port"]);
    methods(p as Id, &[
        ("initWithHost:port:protocol:realm:authenticationMethod:", p_init as P), ("initWithProxyHost:port:type:realm:authenticationMethod:", p_init_proxy as P), ("isProxy", p_is_proxy as P),
        ("receivesCredentialSecurely", p_is_safe as P), ("isEqual:", p_equal as P), ("hash", p_hash as P), ("copyWithZone:", same_one as P),
    ]);
    let q = define_class(CHALLENGE, object);
    properties(q, Kind::Strong, &["protectionSpace", "proposedCredential", "failureResponse", "error", "sender"]);
    properties(q, Kind::Int, &["previousFailureCount"]);
    methods(q as Id, &[("initWithProtectionSpace:proposedCredential:previousFailureCount:failureResponse:error:sender:", q_init as P)]);
    let s = define::<Storage>(STORAGE, "NSObject");
    class_methods(s, &[("sharedCredentialStorage", s_shared as P)]);
    methods(s, &[
        ("credentialsForProtectionSpace:", s_at as P), ("allCredentials", s_all as P), ("setCredential:forProtectionSpace:", s_put as P), ("setDefaultCredential:forProtectionSpace:", s_put_default as P),
        ("defaultCredentialForProtectionSpace:", s_default as P), ("removeCredential:forProtectionSpace:", s_remove as P), ("removeCredential:forProtectionSpace:options:", s_remove_how as P),
        ("getCredentialsForProtectionSpace:task:completionHandler:", s_get_task as P), ("getDefaultCredentialForProtectionSpace:task:completionHandler:", s_default_task as P),
        ("setCredential:forProtectionSpace:task:", s_put_task as P), ("setDefaultCredential:forProtectionSpace:task:", s_put_default_task as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_is_read_and_an_answer_is_kept() {
        let h = |v: &str| vec![("WWW-Authenticate".to_owned(), v.to_owned())];
        assert_eq!(question(&h("Basic realm=\"a, b\""), false), Some(Question { method: "NSURLAuthenticationMethodHTTPBasic", realm: "a, b".into(), way: 1 }));
        assert_eq!(question(&h("Basic realm=x, Digest realm=\"d\", nonce=\"basic\""), false).unwrap().realm, "d");
        assert!(question(&h("Bearer realm=\"a basic one\""), false).is_none() && question(&h("Basic"), true).is_none());
        crate::init_foundation_classes();
        pooled(|| {
            let url = send(class("NSURL"), "URLWithString:", &[text("https://Example.org/x") as usize]);
            let q = question(&h("Basic realm=r"), false).unwrap();
            let (a, b) = (space(url, &q), space(url, &q));
            assert!(asks(a, "isEqual:", &[b as usize]) && load(a, "port") == 443 && asks(a, "receivesCredentialSecurely", &[]));
            let one = |u: &str, lasts: usize| send(class(CREDENTIAL), "credentialWithUser:password:persistence:", &[text(u) as usize, text("p") as usize, lasts]);
            let s = send(send(class(STORAGE), "alloc", &[]), "init", &[]);
            send(s, "setCredential:forProtectionSpace:", &[one("me", 1) as usize, a as usize]);
            send(s, "setCredential:forProtectionSpace:", &[one("nobody", 0) as usize, a as usize]);
            assert_eq!(send(send(s, "credentialsForProtectionSpace:", &[b as usize]), "count", &[]) as usize, 1);
            assert!(send(s, "defaultCredentialForProtectionSpace:", &[b as usize]).is_null());
            send(s, "setDefaultCredential:forProtectionSpace:", &[one("you", 1) as usize, a as usize]);
            assert_eq!(words(send(s, "defaultCredentialForProtectionSpace:", &[b as usize])), Some(("you".into(), "p".into())));
            send(s, "removeCredential:forProtectionSpace:", &[one("you", 1) as usize, b as usize]);
            assert!(send(s, "defaultCredentialForProtectionSpace:", &[b as usize]).is_null());
        });
    }
}
