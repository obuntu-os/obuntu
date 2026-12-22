//! WebDriver BiDi client and browser sessions.
//!
//! A `Session` is one browser process of the user's default browser (a Gecko browser such as Zen,
//! started with `--remote-debugging-port 0` and a per-app profile) plus its BiDi connection.
//! Every app gets its own profile under `~/.local/share/obuntu-mac/<bundle-id>/web-profile`,
//! so cookies and sign-ins persist per app and never touch the user's real browser profile.

use super::driver::json::Json;
use super::driver::ws::{self, Message, WsWriter};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

fn debug() -> bool {
    static D: OnceLock<bool> = OnceLock::new();
    *D.get_or_init(|| std::env::var_os("OBUNTU_MAC_WEB_DEBUG").is_some())
}

type Listener = Arc<dyn Fn(&str, &Json) + Send + Sync>;

pub struct Bidi {
    writer: WsWriter,
    next: AtomicU64,
    pending: Mutex<HashMap<u64, Sender<Result<Json, String>>>>,
    listeners: Mutex<Vec<Listener>>,
    routes: Mutex<HashMap<String, Listener>>,
    pub alive: AtomicBool,
}

impl Bidi {
    pub fn connect(url: &str) -> Result<Arc<Bidi>, String> {
        let (mut reader, writer) = ws::connect(url, Duration::from_secs(10))?;
        let b = Arc::new(Bidi {
            writer,
            next: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            listeners: Mutex::new(Vec::new()),
            routes: Mutex::new(HashMap::new()),
            alive: AtomicBool::new(true),
        });
        let me = b.clone();
        std::thread::Builder::new()
            .name("bidi-reader".into())
            .spawn(move || {
                loop {
                    match reader.read_message() {
                        Ok(Message::Text(t)) => me.dispatch(&t),
                        Ok(Message::Binary(_)) => {}
                        Ok(Message::Close(..)) | Err(_) => break,
                    }
                }
                me.alive.store(false, Ordering::SeqCst);
                let mut p = me.pending.lock().unwrap_or_else(|e| e.into_inner());
                for (_, tx) in p.drain() {
                    let _ = tx.send(Err("browser connection closed".into()));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(b)
    }

    fn dispatch(&self, text: &str) {
        if debug() {
            eprintln!("bidi <- {}", &text[..text.len().min(400)]);
        }
        let Ok(j) = Json::parse(text) else { return };
        if let Some(id) = j.get("id").and_then(|v| v.as_f64()) {
            let tx = self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&(id as u64));
            if let Some(tx) = tx {
                let r = if j.str_of("type") == "error" || j.get("error").is_some() {
                    Err(format!("{}: {}", j.str_of("error"), j.str_of("message")))
                } else {
                    Ok(j.at("result").clone())
                };
                let _ = tx.send(r);
            }
        } else if j.str_of("type") == "event" {
            let method = j.str_of("method");
            let params = j.at("params");
            let ls: Vec<Listener> = self.listeners.lock().unwrap_or_else(|e| e.into_inner()).clone();
            for l in ls {
                l(&method, params);
            }
            let ctx = match params.at("context").as_str() {
                Some(c) => c.to_string(),
                None => params.at("source").str_of("context"),
            };
            let route = self.routes.lock().unwrap_or_else(|e| e.into_inner()).get(&ctx).cloned();
            if let Some(r) = route {
                r(&method, params);
            }
        }
    }

    pub fn on_event(&self, f: impl Fn(&str, &Json) + Send + Sync + 'static) {
        self.listeners.lock().unwrap_or_else(|e| e.into_inner()).push(Arc::new(f));
    }

    /// Events of one browsing context go to `f` (events carry `context` or `source.context`).
    pub fn route(&self, context: &str, f: impl Fn(&str, &Json) + Send + Sync + 'static) {
        self.routes.lock().unwrap_or_else(|e| e.into_inner()).insert(context.to_string(), Arc::new(f));
    }
    pub fn unroute(&self, context: &str) {
        self.routes.lock().unwrap_or_else(|e| e.into_inner()).remove(context);
    }

    pub fn call_timeout(&self, method: &str, params: Json, timeout: Duration) -> Result<Json, String> {
        if !self.alive.load(Ordering::SeqCst) {
            return Err("browser connection closed".into());
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = channel();
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).insert(id, tx);
        let msg = Json::obj().with("id", id).with("method", method).with("params", params);
        if debug() {
            eprintln!("bidi -> {}", &msg.to_string()[..msg.to_string().len().min(400)]);
        }
        if let Err(e) = self.writer.send_text(&msg.to_string()) {
            self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
            return Err(e);
        }
        match rx.recv_timeout(timeout) {
            Ok(r) => r,
            Err(_) => {
                self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                Err(format!("{method}: timed out"))
            }
        }
    }

    pub fn call(&self, method: &str, params: Json) -> Result<Json, String> {
        self.call_timeout(method, params, Duration::from_secs(60))
    }
}

pub struct Session {
    pub bidi: Arc<Bidi>,
    pub profile: PathBuf,
    pub headless: bool,
    child: Mutex<Option<Child>>,
    initial: Mutex<Vec<String>>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Session {
    /// A browsing context in the default user context: the browser's own start tab the first time
    /// (so no stray blank tab stays behind), a new tab afterwards. `user_context` selects a private identity.
    pub fn new_context(&self, user_context: Option<&str>) -> Result<String, String> {
        if user_context.is_none() {
            if let Some(c) = self.initial.lock().unwrap_or_else(|e| e.into_inner()).pop() {
                return Ok(c);
            }
        }
        let mut p = Json::obj().with("type", "tab");
        if let Some(u) = user_context {
            p.set("userContext", Json::Str(u.to_string()));
        }
        Ok(self.bidi.call("browsingContext.create", p)?.str_of("context"))
    }
    pub fn shutdown(&self) {
        let _ = self.bidi.call_timeout("browser.close", Json::obj(), Duration::from_secs(2));
        if let Some(mut c) = self.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

static SESSIONS: Mutex<Vec<(String, Arc<Session>)>> = Mutex::new(Vec::new());

/// Always run embedded WebKit BiDi sessions headless so web content renders inside native
/// Obuntu AppKit windows and `WKWebView`/`WKWebsiteDataStore` share one session and cookie jar
/// (never popping out a separate browser window). Opt out only via `OBUNTU_MAC_WEB_HEADLESS=0`.
pub fn headless_requested() -> bool {
    !matches!(std::env::var("OBUNTU_MAC_WEB_HEADLESS").as_deref(), Ok("0" | "false"))
}

fn is_gecko_exe(exe: &str) -> bool {
    let base = Path::new(exe).file_name().and_then(|s| s.to_str()).unwrap_or(exe).to_ascii_lowercase();
    base.contains("zen") || base.contains("firefox") || base.contains("librewolf") || base.contains("waterfox") || base.contains("floorp")
}

/// A Gecko WebDriver BiDi browser: `OBUNTU_MAC_WEB_BROWSER`, the user's Obuntu default browser if
/// Gecko-based, or the first installed Gecko browser (`/opt/zen/zen`, `zen`, `firefox`).
pub fn browser_command() -> Option<(String, Vec<String>)> {
    if let Ok(b) = std::env::var("OBUNTU_MAC_WEB_BROWSER") {
        if !b.is_empty() {
            return Some((b, Vec::new()));
        }
    }
    if let Some((exe, args)) = crate::desktop::default_browser_command() {
        if is_gecko_exe(&exe) {
            return Some((exe, args));
        }
    }
    for cand in ["/opt/zen/zen", "/usr/local/bin/zen", "/usr/bin/zen-browser", "/usr/bin/firefox", "/usr/bin/librewolf"] {
        if Path::new(cand).is_file() {
            return Some((cand.to_string(), Vec::new()));
        }
    }
    crate::desktop::default_browser_command()
}

/// Per-app profile directory for the web views of the running app.
pub fn profile_dir(bundle_id: &str, ephemeral: bool) -> PathBuf {
    if let Ok(p) = std::env::var("OBUNTU_MAC_WEB_PROFILE") {
        if !p.is_empty() {
            return Path::new(&p).join(if ephemeral { "ephemeral" } else { "web-profile" });
        }
    }
    if ephemeral {
        let base = std::env::temp_dir().join(format!("obuntu-mac-web-{}-{}", std::process::id(), ws::rand_u64() & 0xFFFF));
        return base;
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    let id: String = bundle_id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' }).collect();
    Path::new(&home).join(".local/share/obuntu-mac").join(if id.is_empty() { "app".into() } else { id }).join("web-profile")
}

const USER_JS: &str = r#"
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("browser.startup.page", 0);
user_pref("browser.startup.homepage", "about:blank");
user_pref("browser.aboutwelcome.enabled", false);
user_pref("browser.tabs.warnOnClose", false);
user_pref("browser.warnOnQuit", false);
user_pref("browser.sessionstore.resume_from_crash", false);
user_pref("datareporting.policy.dataSubmissionEnabled", false);
user_pref("datareporting.healthreport.uploadEnabled", false);
user_pref("toolkit.telemetry.enabled", false);
user_pref("toolkit.telemetry.reportingpolicy.firstRun", false);
user_pref("app.update.auto", false);
user_pref("app.update.enabled", false);
user_pref("browser.newtabpage.enabled", false);
user_pref("browser.link.open_newwindow", 3);
user_pref("startup.homepage_welcome_url", "");
user_pref("startup.homepage_welcome_url.additional", "");
user_pref("zen.welcome-screen.seen", true);
user_pref("gfx.webrender.software", true);
user_pref("layers.acceleration.disabled", true);
user_pref("dom.disable_open_during_load", false);
user_pref("network.protocol-handler.warn-external-default", false);
user_pref("toolkit.startup.max_resumed_crashes", -1);
user_pref("toolkit.startup.recent_crashes", 0);
user_pref("browser.sessionstore.max_resumed_crashes", 0);
"#;

fn spawn_browser(profile: &Path, headless: bool) -> Result<(Child, String), String> {
    let (exe, mut args) = browser_command().ok_or("no default browser found (Obuntu Default apps)")?;
    args.retain(|a| !a.starts_with("--profile") && !a.starts_with("-P"));
    std::fs::create_dir_all(profile).map_err(|e| format!("profile dir: {e}"))?;
    let _ = std::fs::write(profile.join("user.js"), USER_JS);
    let _ = std::fs::remove_file(profile.join("WebDriverBiDiServer.json"));
    let mut cmd = Command::new(&exe);
    cmd.args(&args).arg("--no-remote").arg("--profile").arg(profile).arg("--remote-debugging-port").arg("0");
    cmd.env("MOZ_DISABLE_AUTO_SAFE_MODE", "1").env("MOZ_NO_REMOTE", "1");
    if headless {
        cmd.arg("--headless").env("MOZ_HEADLESS", "1");
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    // the browser dies with obuntu-mac, and never inherits app lock/socket FDs across exec
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            extern "C" {
                fn prctl(option: i32, arg2: u64, ...) -> i32;
                fn syscall(num: i64, ...) -> i64;
            }
            prctl(1, 9); // PR_SET_PDEATHSIG, SIGKILL
            const SYS_CLOSE_RANGE: i64 = 436;
            const CLOSE_RANGE_CLOEXEC: u32 = 1 << 2;
            let _ = syscall(SYS_CLOSE_RANGE, 3u32, u32::MAX, CLOSE_RANGE_CLOEXEC);
            Ok(())
        });
    }
    let mut child = cmd.spawn().map_err(|e| format!("start {exe}: {e}"))?;
    let stderr = child.stderr.take().ok_or("no browser stderr")?;
    let (tx, rx) = channel::<String>();
    let err_lines: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let err_sink = err_lines.clone();
    std::thread::spawn(move || {
        let mut sent = false;
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if let Ok(mut g) = err_sink.lock() {
                if g.len() < 16 {
                    g.push(line.clone());
                }
            }
            if !sent {
                if let Some(i) = line.find("ws://") {
                    let _ = tx.send(line[i..].trim().to_string());
                    sent = true;
                }
            }
        }
    });
    let json_path = profile.join("WebDriverBiDiServer.json");
    let deadline = std::time::Instant::now() + Duration::from_secs(45);
    loop {
        if let Ok(u) = rx.try_recv() {
            return Ok((child, u));
        }
        if let Ok(t) = std::fs::read_to_string(&json_path) {
            if let Ok(j) = Json::parse(&t) {
                let port = j.at("ws_port").as_i64().unwrap_or(0);
                if port > 0 {
                    return Ok((child, format!("ws://127.0.0.1:{port}")));
                }
            }
        }
        if let Ok(Some(st)) = child.try_wait() {
            let tail = err_lines.lock().map(|g| g.join(" | ")).unwrap_or_default();
            return Err(format!("browser exited early ({st}; {exe}; stderr: {tail}); BiDi is required"));
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            return Err("browser did not start its WebDriver BiDi server in time".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The long-lived thread that spawns browsers (PDEATHSIG follows the spawning thread).
fn manager() -> &'static Sender<Box<dyn FnOnce() + Send>> {
    static M: OnceLock<Sender<Box<dyn FnOnce() + Send>>> = OnceLock::new();
    M.get_or_init(|| {
        let (tx, rx) = channel::<Box<dyn FnOnce() + Send>>();
        std::thread::Builder::new()
            .name("webview-manager".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    job();
                }
            })
            .expect("spawn webview manager");
        tx
    })
}

static SPAWN_LOCK: Mutex<()> = Mutex::new(());

fn cleanup_orphaned_safemode_lock(profile: &Path) -> bool {
    let lock = profile.join("lock");
    let Ok(target) = std::fs::read_link(&lock) else { return true };
    let target_s = target.to_string_lossy();
    let Some(pid_str) = target_s.rsplit('+').next() else { return true };
    let Ok(pid) = pid_str.parse::<i32>() else { return true };
    if pid <= 1 {
        return true;
    }
    let proc_dir = PathBuf::from(format!("/proc/{pid}"));
    if !proc_dir.is_dir() {
        let _ = std::fs::remove_file(&lock);
        return true;
    }
    // Check if this is an orphaned headless Gecko safe-mode restart holding the profile with no BiDi server.
    if let Ok(env_bytes) = std::fs::read(proc_dir.join("environ")) {
        let env_s = String::from_utf8_lossy(&env_bytes);
        let is_headless_safemode = env_s.contains("MOZ_HEADLESS=1")
            && env_s.contains("MOZ_SAFE_MODE_RESTART=1")
            && env_s.contains(&format!("XRE_PROFILE_PATH={}", profile.display()));
        if is_headless_safemode {
            extern "C" {
                fn kill(pid: i32, sig: i32) -> i32;
            }
            unsafe { kill(pid, 9) };
            for _ in 0..20 {
                if !proc_dir.is_dir() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            let _ = std::fs::remove_file(&lock);
            return true;
        }
    }
    // Another live browser owns this profile.
    false
}

fn acquire_profile_dir(requested: &Path) -> (PathBuf, Option<std::fs::File>) {
    extern "C" {
        fn flock(fd: i32, op: i32) -> i32;
    }
    use std::os::unix::io::AsRawFd;
    const LOCK_EX_NB: i32 = 2 | 4; // LOCK_EX | LOCK_NB
    if std::fs::create_dir_all(requested).is_ok() {
        if let Ok(f) = std::fs::OpenOptions::new().create(true).write(true).open(requested.join(".obuntu-profile.lock")) {
            if unsafe { flock(f.as_raw_fd(), LOCK_EX_NB) } == 0 && cleanup_orphaned_safemode_lock(requested) {
                return (requested.to_path_buf(), Some(f));
            }
        }
    }
    // Another process already holds this profile: use a per-PID sibling profile so Gecko never pops up
    // "already running, but is not responding" modal dialogs.
    let alt = requested.with_file_name(format!(
        "{}-pid{}",
        requested.file_name().and_then(|s| s.to_str()).unwrap_or("web-profile"),
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&alt);
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .open(alt.join(".obuntu-profile.lock"))
        .ok()
        .filter(|f| unsafe { flock(f.as_raw_fd(), LOCK_EX_NB) } == 0);
    (alt, lock)
}

/// A started (or reused) browser for `profile`.
pub fn session_for(profile: &Path, headless: bool) -> Result<Arc<Session>, String> {
    let key = format!("{}|h={}", profile.display(), headless as u8);
    {
        let g = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, s)) = g.iter().find(|(k, s)| *k == key && s.bidi.alive.load(Ordering::SeqCst)) {
            return Ok(s.clone());
        }
    }
    let _spawn_guard = SPAWN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    {
        let g = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, s)) = g.iter().find(|(k, s)| *k == key && s.bidi.alive.load(Ordering::SeqCst)) {
            return Ok(s.clone());
        }
    }
    let (actual_profile, lock_file) = acquire_profile_dir(profile);
    let (tx, rx) = channel();
    let p = actual_profile.clone();
    let _ = manager().send(Box::new(move || {
        let _ = tx.send(spawn_browser(&p, headless));
    }));
    let (child, url) = rx.recv().map_err(|_| "browser manager stopped".to_string())??;
    if let Some(f) = lock_file {
        // Keep the flock held for the lifetime of this process once the browser actually started.
        std::mem::forget(f);
    }
    let url = if url.ends_with("/session") { url } else { format!("{}/session", url.trim_end_matches('/')) };
    let bidi = Bidi::connect(&url)?;
    bidi.call(
        "session.new",
        Json::obj().with("capabilities", Json::obj().with("alwaysMatch", Json::obj().with("unhandledPromptBehavior", "ignore"))),
    )?;
    bidi.call(
        "session.subscribe",
        Json::obj().with(
            "events",
            Json::Arr(vec![
                "browsingContext".into(),
                "script".into(),
                "network.beforeRequestSent".into(),
                "network.responseStarted".into(),
            ]),
        ),
    )?;
    let initial: Vec<String> = bidi
        .call("browsingContext.getTree", Json::obj())
        .map(|t| t.at("contexts").as_array().cloned().unwrap_or_default().iter().filter(|c| c.str_of("url") == "about:blank").map(|c| c.str_of("context")).collect())
        .unwrap_or_default();
    let s = Arc::new(Session { bidi, profile: actual_profile, headless, child: Mutex::new(Some(child)), initial: Mutex::new(initial) });
    SESSIONS.lock().unwrap_or_else(|e| e.into_inner()).push((key, s.clone()));
    Ok(s)
}

/// Closes every browser we started (tests, and `atexit`-style cleanup).
pub fn shutdown_all() {
    let all: Vec<(String, Arc<Session>)> = std::mem::take(&mut *SESSIONS.lock().unwrap_or_else(|e| e.into_inner()));
    for (_, s) in all {
        s.shutdown();
    }
}
