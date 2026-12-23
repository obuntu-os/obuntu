//! CFNetwork proxy configuration (`CFNetworkCopySystemProxySettings`,
//! `CFNetworkCopyProxiesForURL`, PAC execution) and the `kCFProxy*` keys.
//!
//! The system configuration comes from, in order: the process environment
//! (`http_proxy`, `https_proxy`, `all_proxy`, `no_proxy`), Obuntu's proxy setting
//! (`~/.config/environment.d/90-obuntu-proxy.conf`, written by obuntu-network), and
//! NetworkManager's active connection (`proxy.method auto` + `proxy.pac-url`, or WPAD).
//! The dictionary uses the `kSCPropNetProxies*` key names, so SystemConfiguration
//! (`SCDynamicStoreCopyProxies`) returns the same thing.

use super::{bridge, release, CFTypeRef};
use std::sync::atomic::AtomicU64;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProxyConfig {
    pub http: Option<(String, u16)>,
    pub https: Option<(String, u16)>,
    pub ftp: Option<(String, u16)>,
    pub socks: Option<(String, u16)>,
    pub pac_url: Option<String>,
    pub auto_discovery: bool,
    pub exceptions: Vec<String>,
    pub exclude_simple: bool,
}

/// `host:port` out of `http://user@host:port/`, `socks5://host:port`, `host:port`.
pub fn parse_host_port(s: &str, default_port: u16) -> Option<(String, u16)> {
    let s = s.trim();
    let s = s.split_once("://").map(|(_, r)| r).unwrap_or(s);
    let s = s.rsplit_once('@').map(|(_, r)| r).unwrap_or(s);
    let s = s.split('/').next().unwrap_or("");
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix('[') {
        let (h, tail) = rest.split_once(']')?;
        let port = tail.strip_prefix(':').and_then(|p| p.parse().ok()).unwrap_or(default_port);
        return Some((h.to_string(), port));
    }
    match s.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => Some((h.to_string(), p.parse().unwrap_or(default_port))),
        _ => Some((s.to_string(), default_port)),
    }
}

/// Build the configuration from `name=value` pairs (environment or an environment.d file).
pub fn from_vars(get: &dyn Fn(&str) -> Option<String>) -> ProxyConfig {
    let var = |k: &str| get(k).or_else(|| get(&k.to_ascii_uppercase())).filter(|v| !v.trim().is_empty());
    let mut c = ProxyConfig::default();
    c.http = var("http_proxy").and_then(|v| parse_host_port(&v, 80));
    c.https = var("https_proxy").and_then(|v| parse_host_port(&v, 80));
    c.ftp = var("ftp_proxy").and_then(|v| parse_host_port(&v, 80));
    if let Some(all) = var("all_proxy") {
        if all.starts_with("socks") {
            c.socks = parse_host_port(&all, 1080);
        } else if c.http.is_none() && c.https.is_none() {
            c.http = parse_host_port(&all, 80);
            c.https = c.http.clone();
        }
    }
    if let Some(n) = var("no_proxy") {
        c.exceptions = n.split([',', ' ']).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
        c.exclude_simple = c.exceptions.iter().any(|e| e == "<local>");
        c.exceptions.retain(|e| e != "<local>");
    }
    c
}

fn obuntu_proxy_file() -> Option<ProxyConfig> {
    let base = std::env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))?;
    let text = std::fs::read_to_string(base.join("environment.d/90-obuntu-proxy.conf")).ok()?;
    let pairs: Vec<(String, String)> = text
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once('=').map(|(k, v)| (k.trim().to_string(), v.trim().trim_matches('"').to_string())))
        .collect();
    Some(from_vars(&|k| pairs.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())))
}

/// NetworkManager: the primary connection's `proxy.method` / `proxy.pac-url`.
fn network_manager() -> Option<(Option<String>, bool)> {
    let out = std::process::Command::new("nmcli").args(["-t", "-f", "UUID,DEVICE", "connection", "show", "--active"]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let uuid = text.lines().find(|l| !l.ends_with(":lo") && !l.ends_with(':')).and_then(|l| l.split(':').next())?.to_string();
    let out = std::process::Command::new("nmcli").args(["-t", "-f", "proxy.method,proxy.pac-url", "connection", "show", &uuid]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let field = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)).map(|v| v.trim().to_string()).filter(|v| !v.is_empty() && v != "--");
    if field("proxy.method:").as_deref() != Some("auto") {
        return None;
    }
    let pac = field("proxy.pac-url:");
    let wpad = pac.is_none();
    Some((pac, wpad))
}

fn read_config() -> ProxyConfig {
    let env = from_vars(&|k| std::env::var(k).ok());
    let mut c = if env.http.is_some() || env.https.is_some() || env.socks.is_some() { env } else { obuntu_proxy_file().unwrap_or(env) };
    if c.http.is_none() && c.https.is_none() && c.socks.is_none() {
        if let Some((pac, wpad)) = network_manager() {
            c.pac_url = pac;
            c.auto_discovery = wpad;
        }
    }
    if c.exceptions.is_empty() {
        c.exceptions = vec!["localhost".into(), "127.0.0.0/8".into(), "::1".into(), "*.local".into()];
    }
    c
}

static CACHE: Mutex<Option<(Instant, ProxyConfig)>> = Mutex::new(None);

/// The current system proxy configuration (re-read at most every 5 seconds).
pub fn current() -> ProxyConfig {
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((t, c)) = g.as_ref() {
        if t.elapsed() < Duration::from_secs(5) {
            return c.clone();
        }
    }
    let c = read_config();
    *g = Some((Instant::now(), c.clone()));
    c
}

fn put(d: CFTypeRef, k: &str, v: CFTypeRef) {
    let key = super::string::from_str(k);
    bridge::dict_set(d, key, v);
    release(key);
    release(v);
}

/// The configuration as a `kSCPropNetProxies*` dictionary (+1).
pub fn settings_dict(c: &ProxyConfig) -> CFTypeRef {
    let d = bridge::dict_new(true);
    for (name, val) in [("HTTP", &c.http), ("HTTPS", &c.https), ("FTP", &c.ftp), ("SOCKS", &c.socks)] {
        put(d, &format!("{name}Enable"), bridge::num_i64(i64::from(val.is_some())));
        if let Some((h, p)) = val {
            put(d, &format!("{name}Proxy"), super::string::from_str(h));
            put(d, &format!("{name}Port"), bridge::num_i64(*p as i64));
        }
    }
    put(d, "ProxyAutoConfigEnable", bridge::num_i64(i64::from(c.pac_url.is_some())));
    if let Some(u) = &c.pac_url {
        put(d, "ProxyAutoConfigURLString", super::string::from_str(u));
    }
    put(d, "ProxyAutoDiscoveryEnable", bridge::num_i64(i64::from(c.auto_discovery)));
    put(d, "ExcludeSimpleHostnames", bridge::num_i64(i64::from(c.exclude_simple)));
    let ex: Vec<CFTypeRef> = c.exceptions.iter().map(|e| super::string::from_str(e)).collect();
    put(d, "ExceptionsList", bridge::arr_new(&ex, false));
    ex.into_iter().for_each(release);
    d
}

/// Read a settings dictionary back (the caller may pass its own to `CFNetworkCopyProxiesForURL`).
pub fn config_from_dict(d: CFTypeRef) -> ProxyConfig {
    let get = |k: &str| {
        let key = super::string::from_str(k);
        let v = bridge::dict_get(d, key);
        release(key);
        v
    };
    let on = |k: &str| bridge::num_as_i64(get(k)).unwrap_or(0) != 0;
    let server = |n: &str, def: u16| -> Option<(String, u16)> {
        if !on(&format!("{n}Enable")) {
            return None;
        }
        let h = super::string::to_string(get(&format!("{n}Proxy")))?;
        let p = bridge::num_as_i64(get(&format!("{n}Port"))).map(|p| p as u16).unwrap_or(def);
        Some((h, p))
    };
    ProxyConfig {
        http: server("HTTP", 80),
        https: server("HTTPS", 443),
        ftp: server("FTP", 21),
        socks: server("SOCKS", 1080),
        pac_url: if on("ProxyAutoConfigEnable") { super::string::to_string(get("ProxyAutoConfigURLString")) } else { None },
        auto_discovery: on("ProxyAutoDiscoveryEnable"),
        exceptions: bridge::arr_values(get("ExceptionsList")).into_iter().filter_map(super::string::to_string).collect(),
        exclude_simple: on("ExcludeSimpleHostnames"),
    }
}

fn ipv4(s: &str) -> Option<u32> {
    let p: Vec<u32> = s.split('.').map(|x| x.parse::<u32>().ok().filter(|v| *v < 256)).collect::<Option<_>>()?;
    (p.len() == 4).then(|| (p[0] << 24) | (p[1] << 16) | (p[2] << 8) | p[3])
}

/// Does `host` match an exception (`*.example.com`, `.example.com`, `example.com`, `10.0.0.0/8`)?
pub fn bypass(c: &ProxyConfig, host: &str) -> bool {
    let host = host.trim_matches(['[', ']']).to_ascii_lowercase();
    if c.exclude_simple && !host.contains('.') && !host.contains(':') {
        return true;
    }
    c.exceptions.iter().any(|e| {
        let e = e.trim().to_ascii_lowercase();
        if let Some((net, bits)) = e.split_once('/') {
            if let (Some(n), Some(h), Ok(b)) = (ipv4(net), ipv4(&host), bits.parse::<u32>()) {
                let mask = if b == 0 { 0 } else { u32::MAX << (32 - b.min(32)) };
                return n & mask == h & mask;
            }
            return false;
        }
        if let Some(suffix) = e.strip_prefix("*.").or_else(|| e.strip_prefix('.')) {
            return host == suffix || host.ends_with(&format!(".{suffix}"));
        }
        e == "*" || host == e || host.ends_with(&format!(".{e}"))
    })
}

#[derive(Debug, PartialEq)]
pub enum Proxy {
    None,
    Http(String, u16),
    Https(String, u16),
    Socks(String, u16),
    Pac(String),
}

/// The proxies to try for a URL, in order, ending with a direct connection.
pub fn proxies_for(c: &ProxyConfig, url: &str) -> Vec<Proxy> {
    let (scheme, rest) = url.split_once("://").unwrap_or(("http", url));
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit_once('@').map(|(_, h)| h).unwrap_or(host);
    let host = if host.starts_with('[') { host.split(']').next().unwrap_or("").to_string() + "]" } else { host.split(':').next().unwrap_or("").to_string() };
    if bypass(c, &host) {
        return vec![Proxy::None];
    }
    let mut out = Vec::new();
    if let Some(u) = &c.pac_url {
        out.push(Proxy::Pac(u.clone()));
    } else if c.auto_discovery {
        out.push(Proxy::Pac("http://wpad/wpad.dat".into()));
    }
    match scheme.to_ascii_lowercase().as_str() {
        "https" | "wss" => {
            if let Some((h, p)) = &c.https {
                out.push(Proxy::Https(h.clone(), *p));
            }
        }
        "http" | "ws" => {
            if let Some((h, p)) = &c.http {
                out.push(Proxy::Http(h.clone(), *p));
            }
        }
        "ftp" => {
            if let Some((h, p)) = &c.ftp {
                out.push(Proxy::Http(h.clone(), *p));
            }
        }
        _ => {}
    }
    if let Some((h, p)) = &c.socks {
        out.push(Proxy::Socks(h.clone(), *p));
    }
    out.push(Proxy::None);
    out
}

fn proxy_dict(p: &Proxy) -> CFTypeRef {
    let d = bridge::dict_new(true);
    let set = |k: &'static str, v: CFTypeRef| {
        bridge::dict_set(d, consts::get(k), v);
        release(v);
    };
    let (typ, server) = match p {
        Proxy::None => ("kCFProxyTypeNone", None),
        Proxy::Http(h, port) => ("kCFProxyTypeHTTP", Some((h, port))),
        Proxy::Https(h, port) => ("kCFProxyTypeHTTPS", Some((h, port))),
        Proxy::Socks(h, port) => ("kCFProxyTypeSOCKS", Some((h, port))),
        Proxy::Pac(u) => {
            set("kCFProxyAutoConfigurationURLKey", bridge::url_from_string(super::string::from_str(u), std::ptr::null()));
            ("kCFProxyTypeAutoConfigurationURL", None)
        }
    };
    bridge::dict_set(d, consts::get("kCFProxyTypeKey"), consts::get(typ));
    if let Some((h, port)) = server {
        set("kCFProxyHostNameKey", super::string::from_str(h));
        set("kCFProxyPortNumberKey", bridge::num_i64(*port as i64));
    }
    d
}

fn proxies_array(list: &[Proxy]) -> CFTypeRef {
    let dicts: Vec<CFTypeRef> = list.iter().map(proxy_dict).collect();
    let a = bridge::arr_new(&dicts, false);
    dicts.into_iter().for_each(release);
    a
}

/// String constants exported as data symbols (`kCFProxyTypeKey` …). Their values are
/// the names, as in CFNetwork.
mod consts {
    use super::CFTypeRef;
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    pub const NAMES: &[&str] = &[
        "kCFProxyTypeKey",
        "kCFProxyHostNameKey",
        "kCFProxyPortNumberKey",
        "kCFProxyAutoConfigurationURLKey",
        "kCFProxyAutoConfigurationJavaScriptKey",
        "kCFProxyUsernameKey",
        "kCFProxyPasswordKey",
        "kCFProxyTypeNone",
        "kCFProxyTypeHTTP",
        "kCFProxyTypeHTTPS",
        "kCFProxyTypeSOCKS",
        "kCFProxyTypeFTP",
        "kCFProxyTypeAutoConfigurationURL",
        "kCFProxyTypeAutoConfigurationJavaScript",
        "kCFProxyAutoConfigurationHTTPResponseKey",
        "kCFNetworkProxiesExceptionsList",
        "kCFNetworkProxiesExcludeSimpleHostnames",
        "kCFNetworkProxiesFTPEnable",
        "kCFNetworkProxiesFTPPort",
        "kCFNetworkProxiesFTPProxy",
        "kCFNetworkProxiesProxyAutoConfigEnable",
        "kCFNetworkProxiesProxyAutoConfigURLString",
        "kCFNetworkProxiesProxyAutoConfigJavaScript",
        "kCFNetworkProxiesProxyAutoDiscoveryEnable",
        "kCFErrorDomainCFNetwork",
        "kCFStreamErrorDomainSSL",
        "kCFStreamPropertySSLSettings",
        "kCFStreamSSLIsServer",
        "kCFStreamSSLValidatesCertificateChain",
        "kCFStreamSSLPeerName",
        "kCFStreamSSLCertificates",
        "kCFStreamSSLLevel",
    ];

    /// Value a constant carries. `kCFNetworkProxies*` share the SystemConfiguration
    /// spelling (`HTTPEnable` …), so dictionaries are interchangeable.
    pub fn value(name: &str) -> String {
        if let Some(rest) = name.strip_prefix("kCFNetworkProxies") {
            return rest.to_string();
        }
        name.to_string()
    }

    fn cells() -> &'static Mutex<HashMap<&'static str, &'static std::sync::atomic::AtomicU64>> {
        static C: OnceLock<Mutex<HashMap<&'static str, &'static std::sync::atomic::AtomicU64>>> = OnceLock::new();
        C.get_or_init(|| Mutex::new(HashMap::new()))
    }

    pub fn cell(name: &str) -> Option<u64> {
        let n: &'static str = NAMES.iter().find(|x| **x == name)?;
        let mut g = cells().lock().unwrap_or_else(|e| e.into_inner());
        let c = *g.entry(n).or_insert_with(|| {
            let obj = crate::frameworks::corefoundation::cf::string::immortal(&value(n));
            Box::leak(Box::new(std::sync::atomic::AtomicU64::new(obj as u64)))
        });
        Some(c as *const _ as u64)
    }

    pub fn get(name: &str) -> CFTypeRef {
        cell(name).map(|c| unsafe { *(c as *const u64) } as CFTypeRef).unwrap_or(std::ptr::null())
    }
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    if let Some(c) = consts::cell(n) {
        return Some(c);
    }
    Some(match n {
        "CFNetworkCopySystemProxySettings" => cf_network_copy_system_proxy_settings as u64,
        "CFNetworkCopyProxiesForURL" => cf_network_copy_proxies_for_url as u64,
        "CFNetworkExecuteProxyAutoConfigurationURL" => cf_network_execute_pac_url as u64,
        "CFNetworkExecuteProxyAutoConfigurationScript" => cf_network_execute_pac_script as u64,
        "CFNetworkCopyProxiesForAutoConfigurationScript" => cf_network_copy_proxies_for_script as u64,
        _ => return None,
    })
}

pub(crate) unsafe extern "C" fn cf_network_copy_system_proxy_settings() -> CFTypeRef {
    settings_dict(&current())
}

unsafe extern "C" fn cf_network_copy_proxies_for_url(url: CFTypeRef, settings: CFTypeRef) -> CFTypeRef {
    let c = if settings.is_null() { current() } else { config_from_dict(settings) };
    let u = super::string::to_string(bridge::url_string(url)).unwrap_or_default();
    proxies_array(&proxies_for(&c, &u))
}

type PacCallback = unsafe extern "C" fn(*mut std::ffi::c_void, CFTypeRef, CFTypeRef);

#[repr(C)]
struct StreamClientContext {
    version: i64,
    info: *mut std::ffi::c_void,
    retain: Option<unsafe extern "C" fn(*mut std::ffi::c_void) -> *mut std::ffi::c_void>,
    release: Option<unsafe extern "C" fn(*mut std::ffi::c_void)>,
    copy_description: Option<unsafe extern "C" fn(*mut std::ffi::c_void) -> CFTypeRef>,
}

struct PacJob {
    cb: PacCallback,
    info: *mut std::ffi::c_void,
    release_info: Option<unsafe extern "C" fn(*mut std::ffi::c_void)>,
    done: bool,
}

unsafe impl Send for PacJob {}
static JOBS: Mutex<Vec<(usize, Box<PacJob>)>> = Mutex::new(Vec::new());
static NEXT_JOB: AtomicU64 = AtomicU64::new(1);

/// PAC files are JavaScript; the macOS layer has no script engine for them, so the
/// answer is a direct connection (what CFNetwork falls back to when a PAC file
/// cannot be evaluated). Delivered from the run loop the caller schedules the
/// returned source on, like CFNetwork does.
extern "C" fn pac_perform(info: *mut std::ffi::c_void) {
    let id = info as usize;
    let job = {
        let mut g = JOBS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(pos) = g.iter().position(|(k, _)| *k == id) else { return };
        g.remove(pos).1
    };
    if job.done {
        return;
    }
    let list = proxies_array(&[Proxy::None]);
    unsafe { (job.cb)(job.info, list, std::ptr::null()) };
    release(list);
    if let Some(r) = job.release_info {
        unsafe { r(job.info) };
    }
}

fn pac_source(cb: Option<PacCallback>, ctx: *const StreamClientContext) -> CFTypeRef {
    let Some(cb) = cb else { return std::ptr::null() };
    let (mut info, rel) = if ctx.is_null() { (std::ptr::null_mut(), None) } else { unsafe { ((*ctx).info, (*ctx).release) } };
    if !ctx.is_null() {
        if let Some(r) = unsafe { (*ctx).retain } {
            info = unsafe { r(info) };
        }
    }
    let id = NEXT_JOB.fetch_add(1, std::sync::atomic::Ordering::Relaxed) as usize;
    JOBS.lock().unwrap_or_else(|e| e.into_inner()).push((id, Box::new(PacJob { cb, info, release_info: rel, done: false })));
    let src = super::runloop::source_with_perform(id as *mut std::ffi::c_void, pac_perform, 0);
    unsafe { super::runloop::cf_run_loop_source_signal(src) };
    src
}

unsafe extern "C" fn cf_network_execute_pac_url(_pac: CFTypeRef, _target: CFTypeRef, cb: Option<PacCallback>, ctx: *const StreamClientContext) -> CFTypeRef {
    pac_source(cb, ctx)
}
unsafe extern "C" fn cf_network_execute_pac_script(_script: CFTypeRef, _target: CFTypeRef, cb: Option<PacCallback>, ctx: *const StreamClientContext) -> CFTypeRef {
    pac_source(cb, ctx)
}
unsafe extern "C" fn cf_network_copy_proxies_for_script(_script: CFTypeRef, _target: CFTypeRef, _err: *mut CFTypeRef) -> CFTypeRef {
    proxies_array(&[Proxy::None])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_route() {
        assert_eq!(parse_host_port("http://user:pw@proxy.example.com:3128/", 80), Some(("proxy.example.com".into(), 3128)));
        assert_eq!(parse_host_port("socks5://[::1]:1080", 1), Some(("::1".into(), 1080)));
        assert_eq!(parse_host_port("proxy", 8080), Some(("proxy".into(), 8080)));
        let vars = [("http_proxy", "http://p:8080/"), ("HTTPS_PROXY", "http://s:8443"), ("all_proxy", "socks5://k:1080"), ("no_proxy", "localhost,.corp.example,10.0.0.0/8,<local>")];
        let c = from_vars(&|k| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string()));
        assert_eq!(c.http, Some(("p".into(), 8080)));
        assert_eq!(c.https, Some(("s".into(), 8443)));
        assert_eq!(c.socks, Some(("k".into(), 1080)));
        assert!(c.exclude_simple);
        assert!(bypass(&c, "intranet"));
        assert!(bypass(&c, "a.corp.example"));
        assert!(bypass(&c, "10.2.3.4"));
        assert!(!bypass(&c, "example.org"));
        assert_eq!(proxies_for(&c, "https://example.org/x"), vec![Proxy::Https("s".into(), 8443), Proxy::Socks("k".into(), 1080), Proxy::None]);
        assert_eq!(proxies_for(&c, "http://10.1.1.1/"), vec![Proxy::None]);
        let d = settings_dict(&c);
        let back = config_from_dict(d);
        assert_eq!(back.http, c.http);
        assert_eq!(back.socks, c.socks);
        assert_eq!(back.exceptions, c.exceptions);
        release(d);
    }

    #[test]
    fn cf_dictionaries() {
        let c = ProxyConfig { http: Some(("h".into(), 81)), pac_url: Some("http://wpad/x.pac".into()), ..Default::default() };
        let arr = proxies_array(&proxies_for(&c, "http://example.org"));
        let items = bridge::arr_values(arr);
        assert_eq!(items.len(), 3);
        let t0 = bridge::dict_get(items[0], consts::get("kCFProxyTypeKey"));
        assert_eq!(super::super::string::to_string(t0).as_deref(), Some("kCFProxyTypeAutoConfigurationURL"));
        let host = bridge::dict_get(items[1], consts::get("kCFProxyHostNameKey"));
        assert_eq!(super::super::string::to_string(host).as_deref(), Some("h"));
        assert_eq!(consts::value("kCFNetworkProxiesHTTPEnable"), "HTTPEnable");
        release(arr);
        assert!(lookup("kCFProxyTypeSOCKS").is_some());
        assert!(lookup("CFNetworkCopyProxiesForURL").is_some());
    }
}
