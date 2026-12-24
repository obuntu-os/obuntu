//! What the desktop says of proxies, and which one an address goes through.
//!
//! Not provided: signing in at a proxy.

use crate::http_client::{self, CancelToken, Request};
use crate::support::*;
use obuntu_abi_darwin::cf_fd as k;
use obuntu_abi_darwin::{guest_call::call_c, runloop};
use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    None,
    Http,
    Https,
    Socks,
    /// A place that has a script which says it.
    Script,
}
#[derive(Clone, Debug, PartialEq)]
struct Proxy {
    kind: Kind,
    /// The host, or the address of a script.
    host: String,
    port: i64,
}
const DIRECT: Proxy = Proxy { kind: Kind::None, host: String::new(), port: 0 };
#[derive(Clone, Debug, Default, PartialEq)]
struct Settings {
    /// For `http`, `https`, `ftp` and all that has none of its own (SOCKS).
    hosts: [Option<(String, i64)>; 4],
    script: Option<String>,
    /// The network says where the script is.
    finds_script: bool,
    not_for: Vec<String>,
}
const WORDS: [&str; 4] = ["HTTP", "HTTPS", "FTP", "SOCKS"];

/// From what `gsettings list-recursively` says.
fn of_desktop(said: &str) -> Settings {
    let mut all = HashMap::new();
    for l in said.lines() {
        let mut p = l.splitn(3, ' ');
        if let (Some(a), Some(b), Some(c)) = (p.next(), p.next(), p.next()) {
            all.insert(format!("{}.{b}", a.trim_start_matches("org.gnome.system.proxy").trim_start_matches('.')), c.trim().to_owned());
        }
    }
    let word = |k: &str| all.get(k).map(|v| v.trim_matches('\'').to_owned()).unwrap_or_default();
    let mut s = Settings::default();
    match word(".mode").as_str() {
        "manual" => {
            for (to, name) in s.hosts.iter_mut().zip(["http", "https", "ftp", "socks"]) {
                let (host, port) = (word(&format!("{name}.host")), word(&format!("{name}.port")).parse().unwrap_or(0));
                *to = (!host.is_empty() && port > 0).then_some((host, port));
            }
        }
        "auto" => match word(".autoconfig-url") {
            u if u.is_empty() => s.finds_script = true,
            u => s.script = Some(u),
        },
        _ => return s,
    }
    s.not_for = word(".ignore-hosts").trim_matches(['[', ']']).split(',').map(|h| h.trim().trim_matches('\'').to_owned()).filter(|h| !h.is_empty()).collect();
    s
}
/// From what a session without such settings has in its environment.
fn of_environment(get: impl Fn(&str) -> Option<String>) -> Settings {
    let get = |k: &str| get(k).or_else(|| get(&k.to_uppercase())).filter(|v| !v.is_empty());
    let mut s = Settings::default();
    let read = |v: String| {
        let (scheme, rest) = v.split_once("://").map_or(("http", v.as_str()), |(a, b)| (a, b));
        let rest = rest.split('/').next().unwrap_or_default().rsplit('@').next().unwrap_or_default().to_owned();
        let (host, port) = rest.rsplit_once(':').filter(|p| p.1.parse::<u16>().is_ok()).map_or((rest.as_str(), None), |(h, p)| (h, p.parse().ok()));
        let socks = scheme.starts_with("socks");
        Some((socks, (host.trim_matches(['[', ']']).to_owned(), port.unwrap_or(if socks { 1080 } else { 80 }))))
    };
    for (i, name) in ["http_proxy", "https_proxy", "ftp_proxy"].iter().enumerate() {
        match get(name).or_else(|| get("all_proxy")).and_then(read) {
            Some((false, at)) => s.hosts[i] = Some(at),
            Some((true, at)) => s.hosts[3] = Some(at),
            None => {}
        }
    }
    s.not_for = get("no_proxy").unwrap_or_default().split(',').map(|h| h.trim().to_owned()).filter(|h| !h.is_empty()).collect();
    s
}
fn settings() -> Settings {
    static NOW: Mutex<Option<(Instant, Settings)>> = Mutex::new(None);
    const A_WHILE: Duration = Duration::from_secs(10);
    let mut now = NOW.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, s)) = now.as_ref().filter(|n| n.0.elapsed() < A_WHILE) {
        return s.clone();
    }
    let said = std::process::Command::new("gsettings").args(["list-recursively", "org.gnome.system.proxy"]).stderr(std::process::Stdio::null()).output();
    let mut s = of_desktop(&said.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default());
    if s == Settings::default() {
        s = of_environment(|k| std::env::var(k).ok());
    }
    *now = Some((Instant::now(), s.clone()));
    s
}

/// An address's scheme and host.
fn parts(url: &str) -> (String, String) {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let rest = rest.split(['/', '?', '#']).next().unwrap_or_default().rsplit('@').next().unwrap_or_default();
    let host = match rest.strip_prefix('[') {
        Some(r) => r.split(']').next().unwrap_or_default(),
        None => rest.split(':').next().unwrap_or_default(),
    };
    (scheme.to_lowercase(), host.to_lowercase())
}
fn is_excepted(host: &str, not_for: &[String], simple: bool) -> bool {
    let number = |a: &str| a.parse::<std::net::Ipv4Addr>().ok().map(u32::from);
    let own = host == "localhost" || number(host).is_some_and(|n| n >> 24 == 127) || host == "::1";
    own || simple && !host.contains('.') && !host.contains(':')
        || not_for.iter().any(|p| {
            let p = p.to_lowercase();
            if let Some((net, bits)) = p.split_once('/') {
                // Macs leave out the end of a network's number: `169.254/16`.
                let whole = format!("{net}{}", ".0".repeat(3usize.saturating_sub(net.matches('.').count())));
                if let (Some(n), Some(h), Ok(bits @ 0..=32)) = (number(&whole), number(host), bits.parse::<u32>()) {
                    return bits == 0 || (n ^ h) >> (32 - bits) == 0;
                }
                return false;
            }
            match p.split_once('*') {
                Some((a, b)) if b.contains('*') => shell_match(host, &p) || a.is_empty() && host == b,
                Some((a, b)) => host.len() >= a.len() + b.len() && host.starts_with(a) && host.ends_with(b) || a.is_empty() && b.strip_prefix('.') == Some(host),
                None => {
                    let p = p.strip_prefix('.').unwrap_or(&p);
                    host == p || host.strip_suffix(p).is_some_and(|h| h.ends_with('.'))
                }
            }
        })
}
fn shell_match(s: &str, p: &str) -> bool {
    match p.split_once('*') {
        None => s == p,
        Some((a, rest)) => s.strip_prefix(a).is_some_and(|s| (0..=s.len()).filter(|i| s.is_char_boundary(*i)).any(|i| shell_match(&s[i..], rest))),
    }
}
/// The ways to an address, best first.
fn ways(url: &str, s: &Settings, simple: bool) -> Vec<Proxy> {
    let (scheme, host) = parts(url);
    if is_excepted(&host, &s.not_for, simple) {
        return vec![DIRECT];
    }
    if let Some(u) = &s.script {
        return vec![Proxy { kind: Kind::Script, host: u.clone(), port: 0 }];
    }
    let mut all = Vec::new();
    let own = match scheme.as_str() {
        "http" | "ws" => 0,
        "https" | "wss" => 1,
        "ftp" | "ftps" => 2,
        _ => 3,
    };
    for i in [own, 3] {
        if let Some((host, port)) = &s.hosts[i] {
            let kind = [Kind::Http, Kind::Https, Kind::Http, Kind::Socks][i];
            let p = Proxy { kind, host: host.clone(), port: *port };
            if !all.contains(&p) {
                all.push(p);
            }
        }
    }
    if all.is_empty() {
        all.push(DIRECT);
    }
    all
}

// ---------------------------------------------------------------- Scripts

/// Runs a script for an address: the script, the address and its host, and what it answered.
pub type Runner = fn(&str, &str, &str) -> Result<String, String>;
static RUNNER: OnceLock<Runner> = OnceLock::new();
/// The part that knows JavaScript says how scripts are run.
pub fn set_runner(r: Runner) {
    let _ = RUNNER.set(r);
}
fn answered(a: &str) -> Vec<Proxy> {
    let mut all: Vec<Proxy> = a
        .split(';')
        .filter_map(|p| {
            let mut w = p.split_whitespace();
            let kind = match w.next()?.to_uppercase().as_str() {
                "DIRECT" => return Some(DIRECT),
                "PROXY" | "HTTP" => Kind::Http,
                "HTTPS" => Kind::Https,
                "SOCKS" | "SOCKS4" | "SOCKS5" => Kind::Socks,
                _ => return None,
            };
            let at = w.next()?;
            let (host, port) = at.rsplit_once(':').and_then(|(h, p)| Some((h, p.parse().ok()?))).unwrap_or((at, if kind == Kind::Socks { 1080 } else { 80 }));
            Some(Proxy { kind, host: host.trim_matches(['[', ']']).into(), port })
        })
        .collect();
    if all.is_empty() {
        all.push(DIRECT);
    }
    all
}
fn run(script: &str, url: &str) -> Result<Vec<Proxy>, String> {
    let runner = RUNNER.get().ok_or("there is nothing to run proxy scripts with")?;
    // A script is not told more of a secure address than where it is.
    let (scheme, host) = parts(url);
    let told = if matches!(scheme.as_str(), "https" | "wss") { format!("{scheme}://{host}/") } else { url.to_owned() };
    runner(script, &told, &host).map(|a| answered(&a))
}
thread_local! {
    /// The script itself is got without a proxy.
    static GETS_SCRIPT: Cell<bool> = const { Cell::new(false) };
}
fn script_of(address: &str) -> Result<Arc<str>, String> {
    static HAD: Mutex<Option<(String, Instant, Result<Arc<str>, String>)>> = Mutex::new(None);
    let mut had = HAD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, at, s)) = had.as_ref().filter(|h| h.0 == address) {
        // One that was not there is looked for again sooner.
        if at.elapsed() < Duration::from_secs(if s.is_ok() { 600 } else { 30 }) {
            return s.clone();
        }
    }
    const SECONDS: f64 = 10.0;
    let r = Request { url: address.into(), timeout: SECONDS, ..Default::default() };
    GETS_SCRIPT.set(true);
    let got = http_client::fetch(&r, &CancelToken::default());
    GETS_SCRIPT.set(false);
    let s = match got {
        Ok((a, b)) if a.status == 0 || a.status == 200 => Ok(String::from_utf8_lossy(&b).into()),
        Ok((a, _)) => Err(format!("the proxy script is not there ({})", a.status)),
        Err(e) => Err(e.message),
    };
    *had = Some((address.into(), Instant::now(), s.clone()));
    s
}
/// For the engine's own transfers, as libcurl has it; empty is without a proxy.
pub fn for_transfer(url: &str) -> String {
    if GETS_SCRIPT.get() {
        return String::new();
    }
    let mut s = settings();
    if s.finds_script {
        s.script = Some("http://wpad/wpad.dat".into());
    }
    let mut all = ways(url, &s, false);
    if let [Proxy { kind: Kind::Script, host, .. }] = all.as_slice() {
        all = script_of(host).and_then(|t| run(&t, url)).unwrap_or_else(|e| {
            eprintln!("[obuntu-mac-aot] The proxy script could not be used: {e}");
            vec![DIRECT]
        });
    }
    let p = &all[0];
    let host = if p.host.contains(':') { format!("[{}]", p.host) } else { p.host.clone() };
    match p.kind {
        Kind::None | Kind::Script => String::new(),
        // The proxy for secure addresses is not a secure one itself.
        Kind::Http | Kind::Https => format!("http://{host}:{}", p.port),
        // The proxy finds the host, as on a Mac.
        Kind::Socks => format!("socks5h://{host}:{}", p.port),
    }
}

// ---------------------------------------------------------------- What apps call

fn number(n: i64) -> Id {
    send(class("NSNumber"), "numberWithLongLong:", &[n as usize])
}
fn table(all: Vec<(Id, Id)>) -> Id {
    let d = send(class("NSMutableDictionary"), "dictionary", &[]);
    for (key, v) in all {
        send(d, "setObject:forKey:", &[v as usize, key as usize]);
    }
    d
}
fn as_table(s: &Settings) -> Id {
    let mut all = Vec::new();
    for (word, at) in WORDS.iter().zip(&s.hosts) {
        if let Some((host, port)) = at {
            all.extend([(format!("{word}Enable"), number(1)), (format!("{word}Proxy"), text(host)), (format!("{word}Port"), number(*port))]);
        }
    }
    if let Some(u) = &s.script {
        all.extend([("ProxyAutoConfigEnable".to_owned(), number(1)), ("ProxyAutoConfigURLString".to_owned(), text(u))]);
    }
    if s.finds_script {
        all.push(("ProxyAutoDiscoveryEnable".into(), number(1)));
    }
    if !s.not_for.is_empty() {
        all.push(("ExceptionsList".into(), array(s.not_for.iter().map(|h| text(h)).collect())));
    }
    table(all.into_iter().map(|(k, v)| (text(&k), v)).collect())
}
fn of_table(d: Id) -> (Settings, bool) {
    let get = |k: &str| send(d, "objectForKey:", &[text(k) as usize]);
    let on = |k: &str| {
        let v = get(k);
        !v.is_null() && send(v, "intValue", &[]) as usize as i32 != 0
    };
    let mut s = Settings::default();
    for (word, to) in WORDS.iter().zip(&mut s.hosts) {
        let (host, port) = (string(get(&format!("{word}Proxy"))).unwrap_or_default(), get(&format!("{word}Port")));
        let usual = [80, 443, 21, 1080][WORDS.iter().position(|w| w == word).unwrap_or(0)];
        let port = if port.is_null() { usual } else { send(port, "intValue", &[]) as usize as i32 as i64 };
        *to = (on(&format!("{word}Enable")) && !host.is_empty()).then_some((host, port));
    }
    s.script = string(get("ProxyAutoConfigURLString")).filter(|u| on("ProxyAutoConfigEnable") && !u.is_empty());
    s.not_for = list(get("ExceptionsList")).into_iter().filter_map(string).collect();
    (s, on("ExcludeSimpleHostnames"))
}
fn as_list(all: &[Proxy]) -> Id {
    let c = |p: &obuntu_abi_darwin::cf::SyncConstPtr| p.0 as Id;
    let one = |p: &Proxy| {
        let kind = match p.kind {
            Kind::None => &k::K_CF_PROXY_TYPE_NONE,
            Kind::Http => &k::K_CF_PROXY_TYPE_HTTP,
            Kind::Https => &k::K_CF_PROXY_TYPE_HTTPS,
            Kind::Socks => &k::K_CF_PROXY_TYPE_SOCKS,
            Kind::Script => &k::K_CF_PROXY_TYPE_PAC_URL,
        };
        let mut t = vec![(c(&k::K_CF_PROXY_TYPE_KEY), c(kind))];
        match p.kind {
            Kind::None => {}
            Kind::Script => t.push((text("kCFProxyAutoConfigurationURLKey"), send(class("NSURL"), "URLWithString:", &[text(&p.host) as usize]))),
            _ => t.extend([(c(&k::K_CF_PROXY_HOST_KEY), text(&p.host)), (c(&k::K_CF_PROXY_PORT_KEY), number(p.port))]),
        }
        table(t)
    };
    array(all.iter().map(one).collect())
}
fn kept(f: impl FnOnce() -> Id) -> Id {
    pooled(|| objc_retain(f()))
}
/// The desktop's settings as apps have them.
pub(crate) fn table_now() -> Id {
    as_table(&settings())
}
extern "C" fn system() -> Id {
    kept(|| as_table(&settings()))
}
extern "C" fn of_store(_store: Id) -> Id {
    system()
}
fn address(url: Id) -> String {
    string(send(url, "absoluteString", &[])).unwrap_or_default()
}
extern "C" fn for_url(url: Id, own: Id) -> Id {
    kept(|| {
        let (s, simple) = if own.is_null() { (settings(), false) } else { of_table(own) };
        as_list(&ways(&address(url), &s, simple))
    })
}
fn trouble(e: &str) -> Id {
    let info = table(vec![(text("NSLocalizedDescription"), text(e))]);
    const SCRIPT_FAILED: isize = 308;
    send(class("NSError"), "errorWithDomain:code:userInfo:", &[text("kCFErrorDomainCFNetwork") as usize, SCRIPT_FAILED as usize, info as usize])
}
extern "C" fn for_script(script: Id, url: Id, error: *mut Id) -> Id {
    let r = run(&string(script).unwrap_or_default(), &address(url));
    if !error.is_null() {
        unsafe { *error = r.as_ref().err().map_or(NIL, |e| kept(|| trouble(e))) };
    }
    r.map_or(NIL, |all| kept(|| as_list(&all)))
}
#[repr(C)]
struct Client {
    version: isize,
    info: usize,
    retain: usize,
    release: usize,
    describe: usize,
}
/// Finds it out beside the app, and tells on the loop that the app puts the source in.
fn beside(find: impl FnOnce() -> Result<Vec<Proxy>, String> + Send + 'static, call: usize, client: *const Client) -> *mut c_void {
    struct Job {
        answer: Mutex<Option<Result<Vec<Proxy>, String>>>,
        call: usize,
        info: usize,
        release: usize,
        source: Mutex<usize>,
    }
    extern "C" fn tell(job: *mut c_void) {
        let job = unsafe { &*(job as *const Job) };
        let Some(r) = job.answer.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        pooled(|| {
            let (all, error) = match &r {
                Ok(all) => (as_list(all), NIL),
                Err(e) => (NIL, trouble(e)),
            };
            call_c(job.call, &[job.info as u64, all as u64, error as u64]);
        });
        if job.release != 0 && job.info != 0 {
            call_c(job.release, &[job.info as u64]);
        }
    }
    let c = unsafe { client.as_ref() };
    let info = c.map_or(0, |c| if c.retain != 0 && c.info != 0 { call_c(c.retain, &[c.info as u64]) as usize } else { c.info });
    // As long as the source may be asked, which the app decides: a few words for each.
    let job: &'static Job = Box::leak(Box::new(Job { answer: Mutex::new(None), call, info, release: c.map_or(0, |c| c.release), source: Mutex::new(0) }));
    let mut context = [0usize; 10];
    (context[1], context[9]) = (job as *const Job as usize, tell as *const () as usize);
    let source = runloop::cf_runloop_source_create(std::ptr::null(), 0, context.as_ptr().cast());
    *job.source.lock().unwrap_or_else(|e| e.into_inner()) = obuntu_abi_darwin::sysctl::cf_retain(source) as usize;
    let find = move || {
        let r = find();
        *job.answer.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
        let s = *job.source.lock().unwrap_or_else(|e| e.into_inner()) as *mut c_void;
        runloop::cf_runloop_source_signal(s);
        obuntu_abi_darwin::sysctl::cf_release(s);
    };
    let _ = obuntu_abi_darwin::gs_tls::spawn_named("proxy script", find);
    source
}
extern "C" fn execute_url(script: Id, url: Id, call: usize, client: *const Client) -> *mut c_void {
    let (at, url) = (address(script), address(url));
    beside(move || run(&*script_of(&at)?, &url), call, client)
}
extern "C" fn execute(script: Id, url: Id, call: usize, client: *const Client) -> *mut c_void {
    let (s, url) = (string(script).unwrap_or_default(), address(url));
    beside(move || run(&s, &url), call, client)
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let functions: &[(&'static str, P)] = &[
        ("_CFNetworkCopySystemProxySettings", system as P),
        ("_SCDynamicStoreCopyProxies", of_store as P),
        ("_CFNetworkCopyProxiesForURL", for_url as P),
        ("_CFNetworkCopyProxiesForAutoConfigurationScript", for_script as P),
        ("_CFNetworkExecuteProxyAutoConfigurationURL", execute_url as P),
        ("_CFNetworkExecuteProxyAutoConfigurationScript", execute as P),
    ];
    syms.extend(functions.iter().map(|&(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAID: &str = "org.gnome.system.proxy autoconfig-url ''\norg.gnome.system.proxy ignore-hosts ['localhost', '10.0.0.0/8', '*.inside.org', '::1']\norg.gnome.system.proxy mode 'manual'\norg.gnome.system.proxy.http host 'web'\norg.gnome.system.proxy.http port 8080\norg.gnome.system.proxy.https host 'safe'\norg.gnome.system.proxy.https port 8443\norg.gnome.system.proxy.socks host ''\norg.gnome.system.proxy.socks port 0\n";

    fn told(all: Vec<Proxy>) -> String {
        all.iter().map(|p| format!("{:?} {}:{}", p.kind, p.host, p.port)).collect::<Vec<_>>().join(", ")
    }
    #[test]
    fn the_desktops_settings_say_which_proxy_an_address_has() {
        let s = of_desktop(SAID);
        let to = |u| told(ways(u, &s, false));
        assert_eq!(to("http://a.org/x"), "Http web:8080");
        assert_eq!(to("https://a.org:444/x"), "Https safe:8443");
        for u in ["http://localhost:3000", "https://10.2.3.4/", "http://x.inside.org", "http://127.0.0.1", "http://[::1]:80/", "other://a.org"] {
            assert_eq!(to(u), "None :0", "{u}");
        }
        assert_eq!(to("http://11.2.3.4"), "Http web:8080");
        assert_eq!(of_desktop(&SAID.replace("'manual'", "'none'")), Settings::default());
        let auto = of_desktop(&SAID.replace("'manual'", "'auto'").replace("autoconfig-url ''", "autoconfig-url 'http://p/x.pac'"));
        assert_eq!(told(ways("http://a.org", &auto, false)), "Script http://p/x.pac:0");
        let e = of_environment(|k| [("https_proxy", "http://me:word@p.org:3128/"), ("all_proxy", "socks5://s.org"), ("no_proxy", ".b.org,c.org")].iter().find(|p| p.0 == k).map(|p| p.1.into()));
        assert_eq!(told(ways("https://a.org", &e, false)), "Https p.org:3128, Socks s.org:1080");
        assert_eq!(told(ways("https://x.b.org", &e, false)), "None :0");
        assert!(is_excepted("169.254.1.2", &["169.254/16".into()], false) && !is_excepted("notc.org", &["c.org".into()], false));
        assert_eq!(told(answered("PROXY a:1; SOCKS5 b; DIRECT")), "Http a:1, Socks b:1080, None :0");
    }
    #[test]
    fn apps_get_them_as_tables() {
        crate::init_foundation_classes();
        pooled(|| {
            let s = of_desktop(SAID);
            let d = as_table(&s);
            assert_eq!(of_table(d), (s, false));
            let url = |u: &str| send(class("NSURL"), "URLWithString:", &[text(u) as usize]);
            let l = list(objc_autorelease(for_url(url("https://a.org/"), d)));
            let get = |k: &obuntu_abi_darwin::cf::SyncConstPtr| send(l[0], "objectForKey:", &[k.0 as usize]);
            assert_eq!((l.len(), get(&k::K_CF_PROXY_TYPE_KEY), string(get(&k::K_CF_PROXY_HOST_KEY)).unwrap()), (1, k::K_CF_PROXY_TYPE_HTTPS.0 as Id, "safe".into()));
            assert_eq!(list(objc_autorelease(for_url(url("https://localhost/"), d))).len(), 1);
        });
    }
}
