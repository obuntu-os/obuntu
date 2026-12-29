//! Browser processes for web content: finding a browser, its profiles, starting and ending it.
//!
//! WebKit itself is not available, so pages run in the user's own Gecko browser (Zen, Firefox
//! ...), started without a window and driven over WebDriver BiDi. Every app has its own profile under
//! `~/.local/share/obuntu-mac/<bundle id>/`, so its cookies and sign-ins persist and never mix
//! with the user's browser profile, which is never opened.
//!
//! A browser is large, so there is one only while pages are open and shortly after. What it has
//! in memory alone, cookies that end with the session, is kept here and given to the next.

use super::bidi::Bidi;
use super::driver::json::Json;
use std::io::{BufRead, BufReader};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One running browser.
pub struct Session {
    pub bidi: Arc<Bidi>,
    child: Mutex<Option<Child>>,
    /// The browser's own first tab, used before opening new ones.
    first_tab: Mutex<Option<String>>,
    /// Pages of views, and when there was last something to do.
    open: AtomicUsize,
    used: Mutex<Instant>,
    /// It holds data of a store that is never written, so it has to stay.
    stays: AtomicBool,
    _profile_lock: std::fs::File,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Session {
    pub fn alive(&self) -> bool {
        self.bidi.alive.load(Ordering::SeqCst)
    }

    /// A view has a page of it, or no longer.
    pub fn page_opened(&self) {
        self.open.fetch_add(1, Ordering::SeqCst);
    }
    pub fn page_closed(&self) {
        *lock(&self.used) = Instant::now();
        self.open.fetch_sub(1, Ordering::SeqCst);
    }
    pub fn keep(&self) {
        self.stays.store(true, Ordering::SeqCst);
    }
    fn is_idle(&self) -> bool {
        const LONG_ENOUGH: Duration = Duration::from_secs(15);
        self.open.load(Ordering::SeqCst) == 0 && !self.stays.load(Ordering::SeqCst) && lock(&self.used).elapsed() > LONG_ENOUGH
    }

    /// A new page; `user_context` selects a private identity.
    pub fn new_page(&self, user_context: Option<&str>) -> Result<String, String> {
        let mut p = Json::obj().with("type", "tab");
        match user_context {
            None => {
                if let Some(c) = lock(&self.first_tab).take() {
                    return Ok(c);
                }
            }
            Some(u) => p.set("userContext", u.into()),
        }
        Ok(self.bidi.call("browsingContext.create", p)?.str_of("context"))
    }

    pub fn shutdown(&self) {
        let Some(mut child) = lock(&self.child).take() else { return };
        let _ = self.bidi.call_timeout("browser.close", Json::obj(), Duration::from_secs(5));
        let deadline = Instant::now() + Duration::from_secs(5);
        while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Command lines are split at white space; field codes (`%u`) are dropped.
fn exec_line(desktop_file: &str) -> Option<Vec<String>> {
    let entry = desktop_file.split_once("[Desktop Entry]")?.1;
    let entry = entry.split("\n[").next()?;
    let exec = entry.lines().find_map(|l| l.trim().strip_prefix("Exec="))?;
    let args: Vec<String> = exec.split_whitespace().filter(|p| !p.starts_with('%')).map(|p| p.trim_matches('"').to_owned()).collect();
    (!args.is_empty()).then_some(args)
}

/// The browser chosen in Obuntu's Default apps.
fn default_browser() -> Option<Vec<String>> {
    let out = Command::new("obuntu-default-apps").args(["get", "browser"]).stderr(Stdio::null()).output().ok()?;
    exec_line(&std::fs::read_to_string(String::from_utf8_lossy(&out.stdout).trim()).ok()?)
}

fn is_gecko(command: &[String]) -> bool {
    let name = Path::new(&command[0]).file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    ["zen", "firefox", "librewolf", "waterfox", "floorp"].iter().any(|b| name.contains(b))
}

/// `OBUNTU_MAC_WEB_BROWSER`, the default browser if it is Gecko-based, or the first Gecko
/// browser that is installed.
fn browser_command() -> Option<Vec<String>> {
    if let Some(b) = std::env::var("OBUNTU_MAC_WEB_BROWSER").ok().filter(|b| !b.is_empty()) {
        return Some(vec![b]);
    }
    default_browser().filter(|c| is_gecko(c)).or_else(|| {
        ["/opt/zen/zen", "/usr/local/bin/zen", "/usr/bin/zen-browser", "/usr/bin/firefox", "/usr/bin/librewolf"]
            .iter()
            .find(|p| Path::new(p).is_file())
            .map(|p| vec![p.to_string()])
    })
}

/// Where an app's web profiles live (`OBUNTU_MAC_WEB_PROFILE` overrides it).
pub fn profiles_dir(bundle_id: &str) -> PathBuf {
    if let Some(p) = std::env::var_os("OBUNTU_MAC_WEB_PROFILE").filter(|p| !p.is_empty()) {
        return p.into();
    }
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    let data = data.unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share"));
    let id: String = bundle_id.chars().map(|c| if c.is_ascii_alphanumeric() || ".-_".contains(c) { c } else { '_' }).collect();
    data.join("obuntu-mac").join(if id.trim_matches('.').is_empty() { "app" } else { &id })
}

const USER_JS: &str = r#"
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("browser.startup.page", 0);
user_pref("browser.startup.homepage", "about:blank");
user_pref("browser.aboutwelcome.enabled", false);
user_pref("browser.tabs.warnOnClose", false);
user_pref("browser.warnOnQuit", false);
user_pref("browser.sessionstore.resume_from_crash", false);
user_pref("browser.sessionstore.max_resumed_crashes", 0);
user_pref("datareporting.policy.dataSubmissionEnabled", false);
user_pref("datareporting.healthreport.uploadEnabled", false);
user_pref("toolkit.telemetry.enabled", false);
user_pref("toolkit.telemetry.reportingpolicy.firstRun", false);
user_pref("toolkit.startup.max_resumed_crashes", -1);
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
user_pref("mousewheel.default.delta_multiplier_y", 100);
user_pref("dom.ipc.processPrelaunch.enabled", false);
user_pref("dom.ipc.processCount", 1);
user_pref("browser.tabs.remote.separatePrivilegedContentProcess", false);
user_pref("extensions.webextensions.remote", false);
user_pref("media.rdd-process.enabled", false);
user_pref("browser.pagethumbnails.capturing_disabled", true);
user_pref("browser.newtab.preload", false);
user_pref("toolkit.legacyUserProfileCustomizations.stylesheets", true);
"#;

/// The browser's own window, that nobody sees when it has none: what its bars look like took more
/// memory than the pages. This is only for the browser itself; pages are not touched by it.
const PLAIN_WINDOW: &str = "*, *::before, *::after {
  filter: none !important; backdrop-filter: none !important; box-shadow: none !important;
  text-shadow: none !important; mask: none !important; clip-path: none !important;
  background-image: none !important; border-radius: 0 !important; opacity: 1 !important;
  mix-blend-mode: normal !important; will-change: auto !important;
  animation: none !important; transition: none !important;
}
";

/// Storage that was asked to be removed while the browser was using it: one line per item
/// relative to the profile, deleted before the browser starts again.
const REMOVE_LIST: &str = "obuntu-remove-at-start";

/// Deletes stored website data now if no browser uses the profile, otherwise at its next start.
pub fn remove_from_profile(profile: &Path, items: &[String]) -> std::io::Result<()> {
    if !profile.is_dir() || items.is_empty() {
        return Ok(());
    }
    let list = profile.join(REMOVE_LIST);
    let mut all = std::fs::read_to_string(&list).unwrap_or_default();
    for i in items {
        all.push_str(i);
        all.push('\n');
    }
    std::fs::write(&list, all)?;
    if lock_profile(profile).is_some() {
        run_removals(profile);
    }
    Ok(())
}

fn run_removals(profile: &Path) {
    let list = profile.join(REMOVE_LIST);
    for item in std::fs::read_to_string(&list).unwrap_or_default().lines() {
        let p = Path::new(item);
        // Only plain relative paths below the profile.
        if item.is_empty() || !p.components().all(|c| matches!(c, std::path::Component::Normal(_))) {
            continue;
        }
        let path = profile.join(p);
        let _ = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
    }
    let _ = std::fs::remove_file(list);
}

/// Holds a profile for this process for as long as the file stays open.
fn lock_profile(profile: &Path) -> Option<std::fs::File> {
    extern "C" {
        fn flock(fd: i32, op: i32) -> i32;
    }
    const LOCK_EX_NB: i32 = 2 | 4;
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(profile.join(".obuntu-profile.lock")).ok()?;
    (unsafe { flock(f.as_raw_fd(), LOCK_EX_NB) } == 0).then_some(f)
}

/// The profile, or a sibling of its own for a second process of the same app: a browser
/// refuses to share a profile.
fn acquire_profile(wanted: &Path) -> Result<(PathBuf, std::fs::File), String> {
    for p in [wanted.to_owned(), PathBuf::from(format!("{}-pid{}", wanted.display(), std::process::id()))] {
        std::fs::create_dir_all(&p).map_err(|e| format!("web profile {}: {e}", p.display()))?;
        if let Some(l) = lock_profile(&p) {
            return Ok((p, l));
        }
    }
    Err("the web profile is in use".into())
}

fn spawn_browser(profile: &Path, headless: bool) -> Result<(Child, String), String> {
    let mut command = browser_command().ok_or("web content needs a Gecko-based browser (Zen or Firefox)")?;
    let exe = command.remove(0);
    run_removals(profile);
    std::fs::write(profile.join("user.js"), USER_JS).map_err(|e| format!("web profile: {e}"))?;
    let style = profile.join("chrome/userChrome.css");
    if headless {
        let _ = std::fs::create_dir_all(profile.join("chrome"));
        std::fs::write(&style, PLAIN_WINDOW).map_err(|e| format!("web profile: {e}"))?;
    } else {
        // This one is looked at.
        let _ = std::fs::remove_file(&style);
    }
    let mut cmd = Command::new(&exe);
    cmd.args(command.iter().filter(|a| !a.starts_with("--profile") && !a.starts_with("-P")));
    cmd.args(["--no-remote", "--remote-debugging-port", "0", "--profile"]).arg(profile);
    cmd.env("MOZ_DISABLE_AUTO_SAFE_MODE", "1").env("MOZ_NO_REMOTE", "1");
    // The browser is a program of its own: it must not join this app's private Mach services.
    for k in ["OBUNTU_MAC_IPC_RUNTIME_DIR", "OBUNTU_MAC_BROKER_FD", "OBUNTU_MAC_SPECIAL_BOOTSTRAP"] {
        cmd.env_remove(k);
    }
    if headless {
        cmd.arg("--headless").env("MOZ_HEADLESS", "1");
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            extern "C" {
                fn prctl(option: i32, arg: u64, ...) -> i32;
                fn close_range(first: u32, last: u32, flags: i32) -> i32;
            }
            const PR_SET_PDEATHSIG: i32 = 1;
            const CLOSE_RANGE_CLOEXEC: i32 = 4;
            prctl(PR_SET_PDEATHSIG, 9); // no browser outlives the app
            close_range(3, u32::MAX, CLOSE_RANGE_CLOEXEC); // nor inherits its files
            Ok(())
        });
    }
    let mut child = cmd.spawn().map_err(|e| format!("start {exe}: {e}"))?;
    let stderr = child.stderr.take().ok_or("no browser output")?;
    let (tx, rx) = channel::<String>();
    std::thread::spawn(move || {
        // Read to the end, or the browser would block on a full pipe.
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if let Some(i) = line.find("ws://") {
                let _ = tx.send(line[i..].trim().to_owned());
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Ok(url) = rx.recv_timeout(Duration::from_millis(100)) {
            return Ok((child, url));
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("{exe} ended without offering WebDriver BiDi ({status})"));
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{exe} did not offer WebDriver BiDi in time"));
        }
    }
}

/// Browsers are started from one thread that never ends, because the parent-death signal
/// follows the thread that started them.
fn spawner() -> &'static Sender<Box<dyn FnOnce() + Send>> {
    static S: OnceLock<Sender<Box<dyn FnOnce() + Send>>> = OnceLock::new();
    S.get_or_init(|| {
        let (tx, rx) = channel::<Box<dyn FnOnce() + Send>>();
        let run = move || rx.into_iter().for_each(|job| job());
        std::thread::Builder::new().name("web-browser".into()).spawn(run).expect("start the browser thread");
        tx
    })
}

static SESSIONS: Mutex<Vec<(PathBuf, bool, Arc<Session>)>> = Mutex::new(Vec::new());

/// The browser running `profile`, started if needed.
pub fn session_for(profile: &Path, headless: bool) -> Result<Arc<Session>, String> {
    static STARTING: Mutex<()> = Mutex::new(());
    let _one = lock(&STARTING);
    {
        let mut all = lock(&SESSIONS);
        all.retain(|(_, _, s)| s.alive());
        if let Some((_, _, s)) = all.iter().find(|(p, h, _)| p == profile && *h == headless) {
            *lock(&s.used) = Instant::now();
            return Ok(s.clone());
        }
    }
    let (dir, profile_lock) = acquire_profile(profile)?;
    let (tx, rx) = channel();
    let _ = spawner().send(Box::new(move || {
        let _ = tx.send(spawn_browser(&dir, headless));
    }));
    let (child, url) = rx.recv().map_err(|_| "the browser thread ended".to_string())??;
    let mut child = Some(child);
    let connected = connect(&url);
    if connected.is_err() {
        if let Some(mut c) = child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
    let (bidi, first_tab) = connected?;
    let s = Arc::new(Session { bidi, child: Mutex::new(child), first_tab: Mutex::new(first_tab), open: AtomicUsize::new(0), used: Mutex::new(Instant::now()), stays: AtomicBool::new(false), _profile_lock: profile_lock });
    let kept: Vec<_> = lock(&COOKIES).extract_if(.., |c| c.0 == profile).flat_map(|c| c.1).collect();
    for c in kept {
        let _ = s.bidi.call("storage.setCookie", Json::obj().with("cookie", c));
    }
    end_when_idle(&s);
    lock(&SESSIONS).push((profile.to_owned(), headless, s.clone()));
    Ok(s)
}

/// Cookies of browsers that were ended, which only last as long as the app runs.
static COOKIES: Mutex<Vec<(PathBuf, Vec<Json>)>> = Mutex::new(Vec::new());

fn session_cookies(s: &Session) -> Result<Vec<Json>, String> {
    let all = s.bidi.call_timeout("storage.getCookies", Json::obj(), Duration::from_secs(5))?;
    let of = |c: &Json| {
        ["name", "value", "domain", "path", "httpOnly", "secure", "sameSite"].iter().fold(Json::obj(), |o, k| match c.at(k) {
            Json::Null => o,
            v => o.with(k, v.clone()),
        })
    };
    Ok(all.at("cookies").as_array().into_iter().flatten().filter(|c| matches!(c.at("expiry"), Json::Null)).map(of).collect())
}
/// Ends a browser if that still holds once its cookies are kept: somebody may ask for it meanwhile.
fn retire(s: &Arc<Session>, may: impl Fn(&Session) -> bool) -> bool {
    let Ok(cookies) = session_cookies(s) else { return false };
    let mut all = lock(&SESSIONS);
    let Some(i) = all.iter().position(|x| Arc::ptr_eq(&x.2, s)).filter(|_| may(s)) else { return false };
    let (profile, ..) = all.remove(i);
    if !cookies.is_empty() {
        lock(&COOKIES).push((profile, cookies));
    }
    drop(all);
    s.shutdown();
    true
}
/// Ends the browser of a page as if it had been idle.
#[cfg(test)]
pub fn retire_now(s: &Arc<Session>) -> bool {
    retire(s, |_| true)
}
/// Ends a browser some time after its last page was closed.
fn end_when_idle(s: &Arc<Session>) {
    let s = Arc::downgrade(s);
    let watch = move || {
        while let Some(s) = s.upgrade().filter(|s| s.alive()) {
            if s.is_idle() && retire(&s, Session::is_idle) {
                return;
            }
            drop(s);
            std::thread::sleep(Duration::from_secs(5));
        }
    };
    let _ = std::thread::Builder::new().name("web-browser-idle".into()).spawn(watch);
}

/// What the browser calls itself to pages, without starting it.
pub fn own_user_agent() -> Option<String> {
    let program = std::fs::canonicalize(browser_command()?.first()?).ok()?;
    let about = std::fs::read_to_string(program.parent()?.join("platform.ini")).ok()?;
    let version: u32 = about.lines().find_map(|l| l.strip_prefix("Milestone="))?.split('.').next()?.parse().ok()?;
    let machine = std::env::consts::ARCH;
    Some(format!("Mozilla/5.0 (X11; Linux {machine}; rv:{version}.0) Gecko/20100101 Firefox/{version}.0"))
}

fn connect(url: &str) -> Result<(Arc<Bidi>, Option<String>), String> {
    let url = if url.ends_with("/session") { url.to_owned() } else { format!("{}/session", url.trim_end_matches('/')) };
    let bidi = Bidi::connect(&url)?;
    // Dialogs are answered by the app's delegate.
    let always = Json::obj().with("unhandledPromptBehavior", Json::obj().with("default", "ignore"));
    bidi.call("session.new", Json::obj().with("capabilities", Json::obj().with("alwaysMatch", always)))?;
    let events = vec!["browsingContext", "script.message", "network.beforeRequestSent", "network.responseStarted", "network.fetchError"];
    bidi.call("session.subscribe", Json::obj().with("events", events))?;
    let tree = bidi.call("browsingContext.getTree", Json::obj().with("maxDepth", 0))?;
    let blank = tree.at("contexts").as_array().and_then(|a| a.iter().find(|c| c.str_of("url") == "about:blank").map(|c| c.str_of("context")));
    Ok((bidi, blank))
}

/// A directory name for throwaway data.
#[cfg(test)]
pub fn unique_name() -> String {
    format!("{:016x}", super::driver::ws::rand_u64())
}

/// Ends every browser this process started.
#[cfg(test)]
pub fn shutdown_all() {
    for (_, _, s) in std::mem::take(&mut *lock(&SESSIONS)) {
        s.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_files_give_a_command() {
        let f = "[Desktop Entry]\nName=Zen\nExec=/opt/zen/zen --name zen %u\n[Desktop Action new]\nExec=/opt/zen/zen --new-window\n";
        assert_eq!(exec_line(f).unwrap(), ["/opt/zen/zen", "--name", "zen"]);
        assert!(is_gecko(&exec_line(f).unwrap()));
        assert!(!is_gecko(&["/usr/bin/chromium".to_string()]));
        assert!(exec_line("[Other]\nExec=x").is_none());
    }

    #[test]
    fn removals_stay_inside_the_profile_and_wait_for_the_browser() {
        let base = std::env::temp_dir().join(format!("obuntu-web-profile-{}", unique_name()));
        let profile = base.join("p");
        std::fs::create_dir_all(profile.join("storage/default/a")).unwrap();
        std::fs::write(base.join("outside"), "x").unwrap();
        let held = lock_profile(&profile).unwrap();
        remove_from_profile(&profile, &["storage/default/a".into(), "../outside".into()]).unwrap();
        assert!(profile.join("storage/default/a").exists(), "in use");
        drop(held);
        remove_from_profile(&profile, &["missing".into()]).unwrap();
        assert!(!profile.join("storage/default/a").exists());
        assert!(base.join("outside").exists() && !profile.join(REMOVE_LIST).exists());
        std::fs::remove_dir_all(base).unwrap();
    }
}
