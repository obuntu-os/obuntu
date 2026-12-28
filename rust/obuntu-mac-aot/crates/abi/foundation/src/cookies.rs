//! `NSHTTPCookie` and `NSHTTPCookieStorage`: what servers have an app keep. The transfers' own
//! jar (libcurl's) is the storage, so a cookie that comes with an answer is there at once, and
//! one that an app puts in goes out with the next request.
//!
//! Those of an app stay in its library's `Cookies` folder until they are out of date, and only
//! this person can read them. Those that last as long as the app runs are never written.

use crate::http_client::{date_of, Jar};
use crate::support::*;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    /// Without the dot in front that says that it is for what is below it too.
    pub domain: String,
    pub below: bool,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    /// Seconds since 1970, or 0 for as long as the app runs.
    pub expires: i64,
    pub same_site: String,
    pub comment: String,
    pub version: i64,
}
pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}
impl Cookie {
    /// A line of a file of cookies, in the way that browsers have written them since the first.
    fn line(&self) -> String {
        let yes = |b: bool| if b { "TRUE" } else { "FALSE" };
        let clean = |s: &str| s.replace(['\t', '\n', '\r'], "");
        let (mark, dot) = (if self.http_only { "#HttpOnly_" } else { "" }, if self.below { "." } else { "" });
        format!("{mark}{dot}{}\t{}\t{}\t{}\t{}\t{}\t{}", clean(&self.domain), yes(self.below), clean(&self.path), yes(self.secure), self.expires, clean(&self.name), clean(&self.value))
    }
    fn of_line(l: &str) -> Option<Cookie> {
        let (http_only, l) = l.strip_prefix("#HttpOnly_").map_or((false, l), |r| (true, r));
        let f: Vec<&str> = l.split('\t').collect();
        if l.starts_with('#') || f.len() < 6 {
            return None;
        }
        Some(Cookie {
            http_only,
            domain: f[0].trim_start_matches('.').into(),
            below: f[1] == "TRUE",
            path: f[2].into(),
            secure: f[3] == "TRUE",
            expires: f[4].parse().ok()?,
            name: f[5].into(),
            value: f.get(6).copied().unwrap_or_default().into(),
            ..Cookie::default()
        })
    }
    /// What says that it is this one, whatever its value.
    fn key(&self) -> (String, String, String) {
        (self.domain.to_ascii_lowercase(), self.path.clone(), self.name.clone())
    }
    fn is_over(&self) -> bool {
        self.expires != 0 && self.expires <= now()
    }
    /// Whether it goes to a place.
    fn is_for(&self, host: &str, path: &str, secure: bool) -> bool {
        let (host, domain) = (host.to_ascii_lowercase(), self.domain.to_ascii_lowercase());
        let there = host == domain || self.below && host.strip_suffix(&domain).is_some_and(|h| h.ends_with('.'));
        let path = if path.is_empty() { "/" } else { path };
        let below = path == self.path || path.starts_with(&self.path) && (self.path.ends_with('/') || path[self.path.len()..].starts_with('/'));
        there && below && (secure || !self.secure || host == "localhost")
    }
    /// What a server said, for the address that it was asked at.
    fn told(words: &str, host: &str, at: &str) -> Option<Cookie> {
        let mut parts = words.split(';').map(str::trim);
        let (name, value) = parts.next()?.split_once('=')?;
        // The folder of what was asked for.
        let folder = at.rfind('/').filter(|i| *i > 0).map_or("/", |i| &at[..i]);
        let mut c = Cookie { name: name.trim().into(), value: value.trim().into(), domain: host.into(), path: folder.into(), ..Cookie::default() };
        let mut lasts = None;
        for p in parts {
            let (k, v) = p.split_once('=').map_or((p, ""), |(k, v)| (k.trim(), v.trim()));
            match k.to_ascii_lowercase().as_str() {
                "domain" if !v.is_empty() => (c.domain, c.below) = (v.trim_start_matches('.').into(), true),
                "path" if v.starts_with('/') => c.path = v.into(),
                "secure" => c.secure = true,
                "httponly" => c.http_only = true,
                "expires" if lasts.is_none() => c.expires = date_of(v).unwrap_or(0),
                "max-age" => lasts = v.parse::<i64>().ok(),
                "samesite" => c.same_site = v.to_ascii_lowercase(),
                "comment" => c.comment = v.into(),
                "version" => c.version = v.parse().unwrap_or(0),
                _ => {}
            }
        }
        if let Some(s) = lasts {
            c.expires = if s <= 0 { 1 } else { now().saturating_add(s) };
        }
        // Nobody gives cookies for a place that is not theirs.
        let own = host.eq_ignore_ascii_case(&c.domain) || host.to_ascii_lowercase().strip_suffix(&c.domain.to_ascii_lowercase()).is_some_and(|h| h.ends_with('.'));
        (!c.name.is_empty() && own).then_some(c)
    }
}
/// Several in one header have commas between them, as their dates have too.
fn split(all: &str) -> Vec<&str> {
    let (mut out, mut from) = (Vec::new(), 0);
    for (i, _) in all.match_indices(',') {
        let next = all[i + 1..].trim_start();
        if next.find(['=', ';', ',', ' ']).is_some_and(|e| e > 0 && next.as_bytes()[e] == b'=') {
            out.push(all[from..i].trim());
            from = i + 1;
        }
    }
    out.push(all[from..].trim());
    out
}
fn all_in(jar: &Jar) -> Vec<Cookie> {
    jar.lines().iter().filter_map(|l| Cookie::of_line(l)).filter(|c| !c.is_over()).collect()
}

// ---------------------------------------------------------------- The file

/// The cookies that the file had when it was last read or written: what is new or gone in it
/// since then is another process's doing.
static IN_FILE: Mutex<Option<HashSet<(String, String, String)>>> = Mutex::new(None);
fn file() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty())?;
    Some(std::path::Path::new(&home).join("Library/Cookies").join(crate::defaults::own_name().replace('/', "_") + ".cookies"))
}
fn read(p: &std::path::Path) -> Vec<Cookie> {
    std::fs::read_to_string(p).unwrap_or_default().lines().filter_map(Cookie::of_line).filter(|c| !c.is_over()).collect()
}
/// The app's own jar, with what it had the last time.
pub fn shared_jar() -> Arc<Jar> {
    static JAR: OnceLock<Arc<Jar>> = OnceLock::new();
    JAR.get_or_init(|| {
        let jar = Arc::new(Jar::new());
        let all = file().map(|p| read(&p)).unwrap_or_default();
        all.iter().for_each(|c| jar.put(&c.line()));
        *IN_FILE.lock().unwrap_or_else(|e| e.into_inner()) = Some(all.iter().map(Cookie::key).collect());
        jar
    })
    .clone()
}
/// Writes what an app's jar has to its file. Processes of one app take turns.
pub fn save(jar: &Arc<Jar>) {
    if !Arc::ptr_eq(jar, &shared_jar()) {
        return;
    }
    let mut had = IN_FILE.lock().unwrap_or_else(|e| e.into_inner());
    if let Err(e) = file().map_or(Ok(()), |p| write(jar, &p, had.get_or_insert_with(HashSet::new))) {
        eprintln!("[obuntu-mac-aot] The app's cookies could not be kept: {e}");
    }
}
fn write(jar: &Jar, p: &std::path::Path, had: &mut HashSet<(String, String, String)>) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    const MINE: u32 = 0o600;
    let folder = p.parent().unwrap_or(p);
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(folder)?;
    let turn = std::fs::OpenOptions::new().create(true).truncate(false).write(true).mode(MINE).open(p.with_extension("lock"))?;
    turn.lock()?;
    let theirs = read(p);
    let there: HashSet<_> = theirs.iter().map(Cookie::key).collect();
    let mut all: HashMap<_, Cookie> = all_in(jar).into_iter().map(|c| (c.key(), c)).collect();
    for c in theirs.into_iter().filter(|c| !had.contains(&c.key()) && !all.contains_key(&c.key())).collect::<Vec<_>>() {
        jar.put(&c.line());
        all.insert(c.key(), c);
    }
    for gone in had.iter().filter(|k| !there.contains(*k)) {
        if let Some(c) = all.remove(gone) {
            jar.put(&Cookie { expires: 1, ..c }.line());
        }
    }
    let mut kept: Vec<&Cookie> = all.values().filter(|c| c.expires != 0).collect();
    kept.sort_by_key(|c| c.key());
    let new = p.with_extension(format!("new{}", std::process::id()));
    let mut f = std::fs::OpenOptions::new().create(true).truncate(true).write(true).mode(MINE).open(&new)?;
    kept.iter().try_for_each(|c| writeln!(f, "{}", c.line()))?;
    drop(f);
    std::fs::rename(&new, p)?;
    *had = kept.iter().map(|c| c.key()).collect();
    Ok(())
}

// ---------------------------------------------------------------- NSHTTPCookie

fn cookie(o: Id) -> Option<Cookie> {
    is_a(o, "NSHTTPCookie").then(|| with::<Cookie, _>(o, |c| c.clone()))
}
fn object(c: Cookie) -> Id {
    make(class("NSHTTPCookie"), c)
}
fn date(seconds: i64) -> Id {
    objc_autorelease(crate::url_date::nsdate_from_unix_secs(seconds as f64))
}
fn of_properties(d: Id) -> Option<Cookie> {
    let at = |k: &str| send(d, "objectForKey:", &[text(k) as usize]);
    let words = |k: &str| {
        let v = at(k);
        if is_a(v, "NSURL") { string(send(v, "absoluteString", &[])) } else { string(v).or_else(|| string(send(v, "description", &[]))) }
    };
    let origin = at("OriginURL");
    let origin = if is_a(origin, "NSString") { send(class("NSURL"), "URLWithString:", &[origin as usize]) } else { origin };
    let domain = words("Domain").or_else(|| string(send(origin, "host", &[])))?;
    let is = |k: &str| words(k).is_some_and(|w| !matches!(w.to_ascii_uppercase().as_str(), "" | "0" | "FALSE" | "NO"));
    let expires = at("Expires");
    let until = match () {
        _ if is_a(expires, "NSDate") => asks_real(expires, "timeIntervalSince1970") as i64,
        _ => string(expires).and_then(|s| date_of(&s)).unwrap_or(0),
    };
    let until = words("Max-Age").and_then(|s| s.parse::<i64>().ok()).map_or(until, |s| now().saturating_add(s));
    Some(Cookie {
        name: words("Name")?,
        value: words("Value")?,
        below: domain.starts_with('.'),
        domain: domain.trim_start_matches('.').into(),
        path: words("Path").or_else(|| string(send(origin, "path", &[])))?,
        secure: is("Secure"),
        http_only: is("HttpOnly"),
        expires: if is("Discard") { 0 } else { until },
        same_site: words("SameSite").unwrap_or_default().to_ascii_lowercase(),
        comment: words("Comment").unwrap_or_default(),
        version: words("Version").and_then(|v| v.parse().ok()).unwrap_or(0),
    })
}
extern "C-unwind" fn c_init(this: Id, _: Sel, d: Id) -> Id {
    match pooled(|| of_properties(d)) {
        Some(new) => {
            with::<Cookie, _>(this, |c| *c = new);
            this
        }
        None => {
            obuntu_abi_objc::dispatch::objc_release(this);
            NIL
        }
    }
}
extern "C-unwind" fn c_new(_: Id, _: Sel, d: Id) -> Id {
    of_properties(d).map_or(NIL, object)
}
extern "C-unwind" fn c_told(_: Id, _: Sel, headers: Id, url: Id) -> Id {
    let host = string(send(url, "host", &[])).unwrap_or_default();
    let path = string(send(url, "path", &[])).unwrap_or_default();
    let all = list(send(headers, "allKeys", &[])).into_iter().filter(|k| string(*k).is_some_and(|k| k.eq_ignore_ascii_case("set-cookie")));
    let all: Vec<String> = all.filter_map(|k| string(send(headers, "objectForKey:", &[k as usize]))).collect();
    array(all.iter().flat_map(|h| split(h)).filter_map(|w| Cookie::told(w, &host, &path)).map(object).collect())
}
extern "C-unwind" fn c_headers(_: Id, _: Sel, all: Id) -> Id {
    let words: Vec<String> = list(all).into_iter().filter_map(cookie).map(|c| format!("{}={}", c.name, c.value)).collect();
    if words.is_empty() {
        return send(class("NSDictionary"), "dictionary", &[]);
    }
    send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[text(&words.join("; ")) as usize, text("Cookie") as usize])
}
macro_rules! told {
    ($($f:ident |$c:ident| $v:expr => $t:ty;)*) => { $(extern "C-unwind" fn $f(this: Id, _: Sel) -> $t {
        let $c = cookie(this).unwrap_or_default();
        $v
    })* };
}
told! {
    c_name |c| text(&c.name) => Id;
    c_value |c| text(&c.value) => Id;
    c_domain |c| text(&(if c.below { ".".to_owned() } else { String::new() } + &c.domain)) => Id;
    c_path |c| text(&c.path) => Id;
    c_secure |c| c.secure => bool;
    c_http_only |c| c.http_only => bool;
    c_session |c| c.expires == 0 => bool;
    c_expires |c| if c.expires == 0 { NIL } else { date(c.expires) } => Id;
    c_version |c| c.version as usize => usize;
    c_comment |c| if c.comment.is_empty() { NIL } else { text(&c.comment) } => Id;
    c_same_site |c| if c.same_site.is_empty() { NIL } else { text(&c.same_site) } => Id;
}
/// Nobody has sent these since the cookies of the second kind were given up.
extern "C-unwind" fn c_none(_: Id, _: Sel) -> Id {
    NIL
}
extern "C-unwind" fn c_properties(this: Id, s: Sel) -> Id {
    let c = cookie(this).unwrap_or_default();
    let d = send(class("NSMutableDictionary"), "dictionary", &[]);
    let put = |k: &str, v: Id| {
        send(d, "setObject:forKey:", &[v as usize, text(k) as usize]);
    };
    [("Name", &c.name), ("Value", &c.value), ("Path", &c.path)].iter().for_each(|(k, v)| put(k, text(v)));
    put("Domain", c_domain(this, s));
    put("Version", text(&c.version.to_string()));
    for (k, is) in [("Secure", c.secure), ("HttpOnly", c.http_only), ("Discard", c.expires == 0)] {
        if is {
            put(k, text("TRUE"));
        }
    }
    if c.expires != 0 {
        put("Expires", date(c.expires));
    }
    if !c.same_site.is_empty() {
        put("SameSite", text(&c.same_site));
    }
    d
}
extern "C-unwind" fn c_equal(this: Id, _: Sel, other: Id) -> bool {
    this == other || cookie(other).is_some_and(|o| Some(o) == cookie(this))
}
extern "C-unwind" fn c_hash(this: Id, _: Sel) -> usize {
    cookie(this).unwrap_or_default().name.bytes().fold(5381, |h: usize, b| h.wrapping_mul(33) ^ b as usize)
}
extern "C-unwind" fn c_copy(this: Id, _: Sel, _zone: usize) -> Id {
    objc_retain(this)
}
extern "C-unwind" fn c_description(this: Id, _: Sel) -> Id {
    let c = cookie(this).unwrap_or_default();
    // Without its value, which may be what an account is opened with.
    text(&format!("<NSHTTPCookie name:{} domain:{} path:{}>", c.name, c.domain, c.path))
}

// ---------------------------------------------------------------- NSHTTPCookieStorage

const NEVER: usize = 1;
#[derive(Default)]
struct Storage {
    jar: Option<Arc<Jar>>,
    policy: usize,
}
const STORAGE: &str = "NSHTTPCookieStorage";
/// The jar that a storage is, unless it takes none.
pub fn jar_of(storage: Id) -> Option<Arc<Jar>> {
    let (jar, policy) = is_a(storage, STORAGE).then(|| with::<Storage, _>(storage, |s| (s.jar.get_or_insert_with(|| Arc::new(Jar::new())).clone(), s.policy)))?;
    (policy != NEVER).then_some(jar)
}
fn jar(this: Id) -> Arc<Jar> {
    with::<Storage, _>(this, |s| s.jar.get_or_insert_with(|| Arc::new(Jar::new())).clone())
}
/// One that nothing else has, and that is never written.
pub fn passing() -> Id {
    make(class(STORAGE), Storage { jar: Some(Arc::new(Jar::new())), policy: 0 })
}
pub fn shared() -> Id {
    static S: OnceLock<usize> = OnceLock::new();
    *S.get_or_init(|| pooled(|| objc_retain(make(class(STORAGE), Storage { jar: Some(shared_jar()), policy: 0 })) as usize)) as Id
}
extern "C-unwind" fn s_shared(_: Id, _: Sel) -> Id {
    shared()
}
extern "C-unwind" fn s_group(_: Id, _: Sel, _group: Id) -> Id {
    shared()
}
fn changed(this: Id, jar: &Arc<Jar>) {
    save(jar);
    let own = Held::new(this);
    obuntu_abi_darwin::queues::on_main_queue(move || pooled(|| notify("NSHTTPCookieManagerCookiesChangedNotification", own.get(), NIL)));
}
extern "C-unwind" fn s_all(this: Id, _: Sel) -> Id {
    array(all_in(&jar(this)).into_iter().map(object).collect())
}
fn at_url(all: Vec<Cookie>, url: Id) -> Vec<Cookie> {
    let of = |m: &str| string(send(url, m, &[])).unwrap_or_default();
    let (host, path, secure) = (of("host"), of("path"), matches!(of("scheme").to_ascii_lowercase().as_str(), "https" | "wss"));
    let mut fit: Vec<Cookie> = all.into_iter().filter(|c| c.is_for(&host, &path, secure)).collect();
    // The one for the smallest place comes first.
    fit.sort_by_key(|c| std::cmp::Reverse(c.path.len()));
    fit
}
extern "C-unwind" fn s_for_url(this: Id, _: Sel, url: Id) -> Id {
    array(at_url(all_in(&jar(this)), url).into_iter().map(object).collect())
}
fn put(this: Id, all: Vec<Cookie>) {
    let refuses = with::<Storage, _>(this, |s| s.policy == NEVER);
    if refuses || all.is_empty() {
        return;
    }
    let j = jar(this);
    all.iter().for_each(|c| j.put(&c.line()));
    changed(this, &j);
}
extern "C-unwind" fn s_put(this: Id, _: Sel, c: Id) {
    put(this, cookie(c).into_iter().collect());
}
extern "C-unwind" fn s_put_all(this: Id, _: Sel, all: Id, _url: Id, _main: Id) {
    put(this, list(all).into_iter().filter_map(cookie).collect());
}
fn remove(this: Id, all: Vec<Cookie>) {
    if all.is_empty() {
        return;
    }
    let j = jar(this);
    // Out of date is how a cookie is taken out.
    all.into_iter().for_each(|c| j.put(&Cookie { expires: 1, value: String::new(), ..c }.line()));
    changed(this, &j);
}
extern "C-unwind" fn s_remove(this: Id, _: Sel, c: Id) {
    remove(this, cookie(c).into_iter().collect());
}
extern "C-unwind" fn s_remove_since(this: Id, _: Sel, _date: Id) {
    // When one came is not known: all go, so that none stays that a person wanted gone.
    remove(this, all_in(&jar(this)));
}
extern "C-unwind" fn s_sorted(this: Id, sel: Sel, by: Id) -> Id {
    send(s_all(this, sel), "sortedArrayUsingDescriptors:", &[by as usize])
}
extern "C-unwind" fn s_policy(this: Id, _: Sel) -> usize {
    with::<Storage, _>(this, |s| s.policy)
}
extern "C-unwind" fn s_set_policy(this: Id, _: Sel, p: usize) {
    with::<Storage, _>(this, |s| s.policy = p);
}
extern "C-unwind" fn s_task_put(this: Id, sel: Sel, all: Id, _task: Id) {
    s_put_all(this, sel, all, NIL, NIL);
}
extern "C-unwind" fn s_task_get(this: Id, sel: Sel, task: Id, block: Id) {
    let all = s_for_url(this, sel, send(send(task, "currentRequest", &[]), "URL", &[]));
    call(block, &[all as u64]);
}

pub fn register() {
    let c = define::<Cookie>("NSHTTPCookie", "NSObject");
    class_methods(c, &[("cookieWithProperties:", c_new as P), ("cookiesWithResponseHeaderFields:forURL:", c_told as P), ("requestHeaderFieldsWithCookies:", c_headers as P)]);
    methods(c, &[
        ("initWithProperties:", c_init as P), ("properties", c_properties as P), ("name", c_name as P), ("value", c_value as P), ("domain", c_domain as P), ("path", c_path as P),
        ("isSecure", c_secure as P), ("isHTTPOnly", c_http_only as P), ("isSessionOnly", c_session as P), ("expiresDate", c_expires as P), ("version", c_version as P), ("comment", c_comment as P),
        ("commentURL", c_none as P), ("portList", c_none as P), ("sameSitePolicy", c_same_site as P), ("isEqual:", c_equal as P), ("hash", c_hash as P), ("copyWithZone:", c_copy as P), ("description", c_description as P),
    ]);
    let s = define::<Storage>(STORAGE, "NSObject");
    class_methods(s, &[("sharedHTTPCookieStorage", s_shared as P), ("sharedCookieStorageForGroupContainerIdentifier:", s_group as P)]);
    methods(s, &[
        ("cookies", s_all as P), ("cookiesForURL:", s_for_url as P), ("setCookie:", s_put as P), ("setCookies:forURL:mainDocumentURL:", s_put_all as P), ("deleteCookie:", s_remove as P),
        ("removeCookiesSinceDate:", s_remove_since as P), ("sortedCookiesUsingDescriptors:", s_sorted as P), ("cookieAcceptPolicy", s_policy as P), ("setCookieAcceptPolicy:", s_set_policy as P),
        ("storeCookies:forTask:", s_task_put as P), ("getCookiesForTask:completionHandler:", s_task_get as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_server_said_is_read_and_goes_where_it_should() {
        let words = "a=1; Path=/x; Expires=Wed, 09 Jun 2100 10:18:14 GMT; HttpOnly, b=2,3; Domain=.example.org; Secure; SameSite=Lax, c=; Max-Age=0";
        assert_eq!(split(words).len(), 3);
        let all: Vec<Cookie> = split(words).into_iter().filter_map(|w| Cookie::told(w, "www.example.org", "/x/y")).collect();
        assert_eq!((all[0].name.as_str(), all[0].path.as_str(), all[0].expires, all[0].http_only, all[0].below), ("a", "/x", 4_116_219_494, true, false));
        assert_eq!((all[1].value.as_str(), all[1].domain.as_str(), all[1].below, all[1].secure, all[1].path.as_str()), ("2,3", "example.org", true, true, "/x"));
        assert!(all[2].is_over());
        assert!(all[0].is_for("www.example.org", "/x/z", false) && !all[0].is_for("www.example.org", "/xz", false) && !all[0].is_for("a.www.example.org", "/x", false));
        assert!(all[1].is_for("other.example.org", "/x", true) && !all[1].is_for("other.example.org", "/x", false) && !all[1].is_for("badexample.org", "/x", true));
        assert!(Cookie::told("a=1; Domain=other.org", "www.example.org", "/").is_none());
        assert_eq!(Cookie::of_line(&all[1].line()).unwrap(), Cookie { same_site: String::new(), ..all[1].clone() });
    }
    #[test]
    fn a_jar_keeps_what_two_processes_put_in_it() {
        if !crate::http_client::available() {
            return;
        }
        crate::init_foundation_classes();
        let d = std::env::temp_dir().join(format!("cookies-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = d.join("in/a.cookies");
        let one = |n: &str, expires| Cookie { name: n.into(), value: "v".into(), domain: "example.org".into(), path: "/".into(), expires, ..Cookie::default() };
        let later = now() + 1000;
        let (a, b) = (Jar::new(), Jar::new());
        let (mut a_had, mut b_had) = (HashSet::new(), HashSet::new());
        a.put(&one("first", later).line());
        a.put(&one("passing", 0).line());
        write(&a, &p, &mut a_had).unwrap();
        b.put(&one("second", later).line());
        write(&b, &p, &mut b_had).unwrap();
        let names = |l: Vec<Cookie>| {
            let mut n: Vec<String> = l.into_iter().map(|c| c.name).collect();
            n.sort();
            n
        };
        assert_eq!((names(read(&p)), names(all_in(&b))), (vec!["first".into(), "second".into()], vec!["first".into(), "second".into()]));
        // One takes a cookie out, and the other does not put it back.
        b.put(&one("first", 1).line());
        write(&b, &p, &mut b_had).unwrap();
        write(&a, &p, &mut a_had).unwrap();
        assert_eq!((names(read(&p)), names(all_in(&a))), (vec!["second".into()], vec!["passing".into(), "second".into()]));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn a_storage_gives_what_was_put_in() {
        if !crate::http_client::available() {
            return;
        }
        crate::init_foundation_classes();
        pooled(|| {
            let d = send(class("NSMutableDictionary"), "dictionary", &[]);
            for (k, v) in [("Name", "n"), ("Value", "v w"), ("Domain", ".example.org"), ("Path", "/"), ("Secure", "TRUE")] {
                send(d, "setObject:forKey:", &[text(v) as usize, text(k) as usize]);
            }
            let c = send(class("NSHTTPCookie"), "cookieWithProperties:", &[d as usize]);
            assert!(asks(c, "isSecure", &[]) && asks(c, "isSessionOnly", &[]));
            assert!(send(class("NSHTTPCookie"), "cookieWithProperties:", &[send(class("NSDictionary"), "dictionary", &[]) as usize]).is_null());
            let s = passing();
            send(s, "setCookie:", &[c as usize]);
            let url = |t: &str| send(class("NSURL"), "URLWithString:", &[text(t) as usize]);
            let at = |t: &str| list(send(s, "cookiesForURL:", &[url(t) as usize]));
            assert_eq!((at("https://a.example.org/b").len(), at("http://a.example.org/b").len(), at("https://example.com").len()), (1, 0, 0));
            let h = send(class("NSHTTPCookie"), "requestHeaderFieldsWithCookies:", &[array(at("https://example.org")) as usize]);
            assert_eq!(string(send(h, "objectForKey:", &[text("Cookie") as usize])).as_deref(), Some("n=v w"));
            send(s, "deleteCookie:", &[c as usize]);
            assert!(list(send(s, "cookies", &[])).is_empty());
            send(s, "setCookieAcceptPolicy:", &[NEVER]);
            send(s, "setCookie:", &[c as usize]);
            assert!(list(send(s, "cookies", &[])).is_empty() && jar_of(s).is_none());
        });
    }
}
