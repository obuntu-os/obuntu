//! What starts when the person signs in, and jobs an app has the system run: `SMAppService`,
//! `SMLoginItemSetEnabled`, `SMJobSubmit` and the list of login items.
//!
//! They are entries of the desktop's own autostart folder, where the person can see and remove
//! them, and units of the person's own systemd.
//!
//! Not provided: what needs the computer's owner (daemons, `SMJobBless`, the system's domain),
//! and jobs that start only when somebody asks for a service of theirs.

use obuntu_abi_darwin::programs;
use obuntu_abi_foundation::props::{define_class, load, properties, store, Kind};
use obuntu_abi_foundation::support::*;
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const DOMAIN: &str = "SMAppServiceErrorDomain";
const OLD_DOMAIN: &str = "CFErrorDomainLaunchd";
const NOT_ALLOWED: isize = 1;
const AUTHORIZATION: isize = 4;
const NOT_FOUND: isize = 6;
const INVALID: isize = 8;
const UNAVAILABLE: isize = 5;

/// What starts, and the folder its entry is in.
struct Item {
    id: String,
    name: String,
    /// The program or app, and what it is given.
    command: Vec<String>,
}
struct Places {
    autostart: PathBuf,
    applications: PathBuf,
}
fn places() -> Option<Places> {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from);
    let of = |v: &str, usual: &str| std::env::var_os(v).filter(|d| !d.is_empty()).map(PathBuf::from).or_else(|| Some(home.as_ref()?.join(usual)));
    Some(Places { autostart: of("XDG_CONFIG_HOME", ".config")?.join("autostart"), applications: of("XDG_DATA_HOME", ".local/share")?.join("applications") })
}
const MARK: &str = "X-Obuntu-MacAOT=true";
const START: &str = "obuntu-mac-aot-login-";
fn safe(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-') { c } else { '_' }).collect()
}
/// As a desktop entry has it: in quotes, with what means something there marked.
fn quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars().filter(|c| !c.is_control()) {
        match c {
            // Once for the quotes, and once for the entry itself.
            '"' | '`' | '$' => out.push_str("\\\\"),
            '\\' => out.push_str("\\\\\\"),
            '%' => out.push('%'),
            _ => {}
        }
        out.push(c);
    }
    out + "\""
}
fn parts(exec: &str) -> Vec<String> {
    // Marks of the entry first, and then those within quotes.
    let (mut plain, mut all) = (String::new(), exec.chars());
    while let Some(c) = all.next() {
        plain.push(match (c, if c == '\\' { all.next() } else { None }) {
            ('\\', Some('s')) => ' ',
            ('\\', Some('t')) => '\t',
            ('\\', Some(c)) => c,
            _ => c,
        });
    }
    let (mut all, mut now, mut open, mut rest) = (Vec::new(), None::<String>, false, plain.chars().peekable());
    while let Some(c) = rest.next() {
        match c {
            '"' => {
                open = !open;
                now.get_or_insert_default();
            }
            '\\' if open => now.get_or_insert_default().extend(rest.next()),
            '%' if rest.next_if_eq(&'%').is_some() => now.get_or_insert_default().push('%'),
            ' ' if !open => all.extend(now.take()),
            c => now.get_or_insert_default().push(c),
        }
    }
    all.extend(now);
    all
}
impl Places {
    fn entry(&self, id: &str) -> PathBuf {
        self.autostart.join(format!("{START}{}.desktop", safe(id)))
    }
    /// The engine as installed apps start with: its own place may be gone with the next version.
    fn engine(&self) -> Option<String> {
        let all = std::fs::read_dir(&self.applications).into_iter().flatten().flatten();
        let own = std::env::current_exe().ok().map(|e| e.to_string_lossy().into_owned());
        all.filter_map(|e| std::fs::read_to_string(e.path()).ok())
            .filter(|t| t.lines().any(|l| l == MARK))
            .find_map(|t| parts(t.lines().find_map(|l| l.strip_prefix("Exec="))?).into_iter().next().filter(|p| Path::new(p).is_file()))
            .or(own)
    }
    fn write(&self, i: &Item) -> std::io::Result<()> {
        let exec: Vec<String> = i.command.iter().map(|a| quoted(a)).collect();
        let name: String = i.name.chars().filter(|c| !c.is_control()).collect();
        std::fs::create_dir_all(&self.autostart)?;
        let text = format!("[Desktop Entry]\nType=Application\nName={name}\nComment=Starts when you sign in; the app asked for it\nExec={}\nTerminal=false\nX-Obuntu-MacAOT-Login={}\n{MARK}\n", exec.join(" "), safe(&i.id));
        let new = self.autostart.join(format!(".{START}{}", std::process::id()));
        std::fs::write(&new, text)?;
        std::fs::rename(new, self.entry(&i.id))
    }
    fn is_on(&self, id: &str) -> bool {
        // The person may have turned it off, which leaves it there.
        std::fs::read_to_string(self.entry(id)).is_ok_and(|t| !t.lines().any(|l| matches!(l.trim(), "Hidden=true" | "X-GNOME-Autostart-enabled=false")))
    }
    /// The name and the app of all that is on.
    fn all(&self) -> Vec<(String, String, PathBuf)> {
        let mut all: Vec<_> = std::fs::read_dir(&self.autostart)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let id = e.file_name().to_str()?.strip_prefix(START)?.strip_suffix(".desktop")?.to_owned();
                let t = std::fs::read_to_string(e.path()).ok()?;
                let line = |k| t.lines().find_map(|l| l.strip_prefix(k));
                let app = parts(line("Exec=")?).into_iter().nth(2)?;
                self.is_on(&id).then(|| (id.clone(), line("Name=").unwrap_or(&id).to_owned(), app.into()))
            })
            .collect();
        all.sort();
        all
    }
}

// ---------------------------------------------------------------- What an app has inside

fn property(plist: &Path, key: &str) -> Option<String> {
    pooled(|| string(send(plist_of(plist), "objectForKey:", &[text(key) as usize])))
}
fn plist_of(p: &Path) -> Id {
    send(class("NSDictionary"), "dictionaryWithContentsOfFile:", &[text(&p.to_string_lossy()) as usize])
}
fn main_bundle() -> Option<PathBuf> {
    string(send(send(class("NSBundle"), "mainBundle", &[]), "bundlePath", &[])).map(PathBuf::from).filter(|p| p.extension().is_some_and(|e| e == "app"))
}
fn app_item(engine: String, app: &Path) -> Option<Item> {
    let info = app.join("Contents/Info.plist");
    let id = property(&info, "CFBundleIdentifier")?;
    let name = property(&info, "CFBundleDisplayName").or_else(|| property(&info, "CFBundleName")).unwrap_or_else(|| app.file_stem().unwrap_or_default().to_string_lossy().into_owned());
    Some(Item { id, name, command: vec![engine, "exec".into(), app.to_string_lossy().into_owned()] })
}
fn helper(bundle: &Path, id: &str) -> Option<PathBuf> {
    let all = bundle.join("Contents/Library/LoginItems");
    let named = all.join(format!("{id}.app"));
    if named.is_dir() {
        return Some(named);
    }
    std::fs::read_dir(all).ok()?.flatten().map(|e| e.path()).find(|p| property(&p.join("Contents/Info.plist"), "CFBundleIdentifier").as_deref() == Some(id))
}
/// A job's program and what it is given, from its description.
fn job_command(job: Id, bundle: Option<&Path>, engine: &str) -> Option<Vec<String>> {
    let get = |k: &str| send(job, "objectForKey:", &[text(k) as usize]);
    let mut arguments: Vec<String> = list(get("ProgramArguments")).into_iter().filter_map(string).collect();
    let own = string(get("BundleProgram")).and_then(|p| Some(bundle?.join(p).to_string_lossy().into_owned()));
    let program = own.or_else(|| string(get("Program"))).or_else(|| arguments.first().cloned())?;
    if !arguments.is_empty() {
        arguments.remove(0);
    }
    if !Path::new(&program).is_absolute() || !Path::new(&program).is_file() {
        return None;
    }
    // A Mac's program runs with the engine, and one of this system by itself.
    let mut all = match programs::engine_command(&program) {
        Some(mut c) => {
            c[0] = engine.to_owned();
            c
        }
        None => vec![program],
    };
    all.extend(arguments);
    Some(all)
}
fn is_true(v: Id) -> bool {
    !v.is_null() && (is_a(v, "NSDictionary") || asks(v, "boolValue", &[]))
}

// ---------------------------------------------------------------- SMAppService

const APP: u64 = 0;
const LOGIN_ITEM: u64 = 1;
const AGENT: u64 = 2;
const DAEMON: u64 = 3;
fn service(kind: u64, name: Id) -> Id {
    let s = objc_autorelease(send(class("SMAppService"), "new", &[]));
    store(s, "kind", Kind::Int, kind);
    store(s, "name", Kind::Copy, name as u64);
    s
}
extern "C-unwind" fn main_app(_: Id, _: Sel) -> Id {
    service(APP, NIL)
}
extern "C-unwind" fn login_item(_: Id, _: Sel, id: Id) -> Id {
    service(LOGIN_ITEM, id)
}
extern "C-unwind" fn agent(_: Id, _: Sel, name: Id) -> Id {
    service(AGENT, name)
}
extern "C-unwind" fn daemon(_: Id, _: Sel, name: Id) -> Id {
    service(DAEMON, name)
}
/// The entry a service would have.
fn item(s: Id, p: &Places) -> Result<Item, (isize, &'static str)> {
    let name = string(load(s, "name") as Id).unwrap_or_default();
    let nowhere = (NOT_FOUND, "The app has no such part.");
    let bundle = main_bundle().ok_or(nowhere)?;
    let engine = p.engine().ok_or(nowhere)?;
    match load(s, "kind") {
        APP => app_item(engine, &bundle).ok_or(nowhere),
        LOGIN_ITEM => helper(&bundle, &name).and_then(|h| app_item(engine, &h)).ok_or(nowhere),
        AGENT => {
            let job = plist_of(&bundle.join("Contents/Library/LaunchAgents").join(&name));
            let get = |k: &str| send(job, "objectForKey:", &[text(k) as usize]);
            let (Some(id), Some(command)) = (string(get("Label")), job_command(job, Some(&bundle), &engine)) else { return Err(nowhere) };
            if !is_true(get("RunAtLoad")) && !is_true(get("KeepAlive")) {
                return Err((UNAVAILABLE, "A part that starts only when it is asked for is not supported here."));
            }
            let of = bundle.file_stem().unwrap_or_default().to_string_lossy();
            Ok(Item { name: format!("{of} ({id})"), id, command })
        }
        _ => Err((NOT_ALLOWED, "Only the computer's owner can add what runs for everybody.")),
    }
}
fn fails(error: *mut Id, domain: &str, (code, words): (isize, &str)) -> bool {
    if !error.is_null() {
        let info = send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[text(words) as usize, text("NSLocalizedDescription") as usize]);
        unsafe { *error = send(class("NSError"), "errorWithDomain:code:userInfo:", &[text(domain) as usize, code as usize, info as usize]) };
    }
    false
}
const DISK: (isize, &str) = (2, "The entry could not be written.");
extern "C" {
    fn getuid() -> u32;
}
/// The home of whoever is signed in, which `HOME` need not say.
fn own_home() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let p = obuntu_abi_darwin::pwd::darwin_getpwuid(unsafe { getuid() });
    let dir = if p.is_null() { return None } else { unsafe { (*p).pw_dir } };
    (!dir.is_null()).then(|| PathBuf::from(std::ffi::OsStr::from_bytes(unsafe { std::ffi::CStr::from_ptr(dir) }.to_bytes())))
}
/// Whether the person is to be told that this app adds itself: once for each app, whatever it adds,
/// takes away and adds again, and only when it is their own desktop that starts it.
fn is_to_be_told(p: &Places, home: &Path, app: &str) -> bool {
    if p.autostart != home.join(".config/autostart") {
        return false;
    }
    let told = home.join(".local/state/obuntu-mac-aot/told-of-sign-in");
    // Making the file is what decides, as parts of an app may ask at the same time.
    std::fs::create_dir_all(&told).is_ok() && std::fs::File::create_new(told.join(safe(app))).is_ok()
}
/// The app that the person knows: the outermost one that this program is in.
fn whole_app(bundle: &Path) -> Option<&Path> {
    bundle.ancestors().filter(|a| a.extension().is_some_and(|e| e == "app")).last()
}
fn turn_on(p: &Places, i: &Item) -> bool {
    let is_new = !p.entry(&i.id).exists();
    let ok = p.write(i).is_ok();
    if ok && is_new {
        let whole = main_bundle().and_then(|b| app_item(String::new(), whole_app(&b)?));
        let (id, name) = whole.map_or_else(|| (i.id.clone(), i.name.clone()), |w| (w.id, w.name));
        if own_home().is_some_and(|h| is_to_be_told(p, &h, &id)) {
            tell(&name);
        }
    }
    ok
}
/// The person is told, as a Mac does.
fn tell(name: &str) {
    use crate::bus::{Bus, Value};
    let words = format!("“{name}” was added to what starts when you sign in.");
    if let Some(b) = Bus::session() {
        let body = vec!["Obuntu".into(), Value::U32(0), "preferences-system".into(), "Starts at sign-in".into(), words.as_str().into(), Value::strings(&[]), Value::table(vec![]), Value::I32(-1)];
        let _ = b.call("org.freedesktop.Notifications", "/org/freedesktop/Notifications", "org.freedesktop.Notifications", "Notify", body);
    }
}
extern "C-unwind" fn add(this: Id, _: Sel, error: *mut Id) -> bool {
    let Some(p) = places() else { return fails(error, DOMAIN, DISK) };
    match item(this, &p) {
        Err(e) => fails(error, DOMAIN, e),
        Ok(i) => {
            let was_on = p.is_on(&i.id);
            if !turn_on(&p, &i) {
                return fails(error, DOMAIN, DISK);
            }
            // What is not the app itself starts at once as well.
            was_on || load(this, "kind") == APP || start_now(&i.command) || fails(error, DOMAIN, (NOT_FOUND, "It could not be started."))
        }
    }
}
extern "C-unwind" fn remove(this: Id, _: Sel, error: *mut Id) -> bool {
    let Some(p) = places() else { return fails(error, DOMAIN, DISK) };
    match item(this, &p) {
        Err(e) => fails(error, DOMAIN, e),
        Ok(i) => {
            if load(this, "kind") != APP {
                i.command.get(2).into_iter().for_each(|a| end(Path::new(a)));
            }
            std::fs::remove_file(p.entry(&i.id)).is_ok() || fails(error, DOMAIN, (NOT_FOUND, "It was not added."))
        }
    }
}
extern "C-unwind" fn remove_then(this: Id, s: Sel, done: Id) {
    let mut e = NIL;
    remove(this, s, &mut e);
    let (e, f) = (Held::new(e), keep_block(done));
    if !done.is_null() {
        obuntu_abi_darwin::queues::on_main_queue(move || {
            call(f.get(), &[e.get() as u64]);
        });
    }
}
extern "C-unwind" fn status(this: Id, _: Sel) -> isize {
    const OFF: isize = 0;
    const ON: isize = 1;
    const NEEDS_THE_PERSON: isize = 2;
    const NOT_THERE: isize = 3;
    let Some(p) = places() else { return NOT_THERE };
    match item(this, &p) {
        Err(_) => NOT_THERE,
        Ok(i) if p.is_on(&i.id) => ON,
        Ok(i) if p.entry(&i.id).exists() => NEEDS_THE_PERSON,
        Ok(_) => OFF,
    }
}

// ---------------------------------------------------------------- The older ways

/// Ends the programs of an app that is inside this one.
fn end(app: &Path) {
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    const PLEASE: i32 = 15;
    let start = app.to_string_lossy().into_owned();
    for p in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = p.file_name().to_str().and_then(|n| n.parse::<i32>().ok()) else { continue };
        let said = std::fs::read(p.path().join("cmdline")).unwrap_or_default();
        let is_it = said.split(|b| *b == 0).nth(2).is_some_and(|a| Path::new(&*String::from_utf8_lossy(a)).starts_with(&start));
        if is_it && pid != std::process::id() as i32 {
            unsafe { kill(pid, PLEASE) };
        }
    }
}
fn start_now(command: &[String]) -> bool {
    use std::os::unix::process::CommandExt;
    let mut c = Command::new(&command[0]);
    c.args(&command[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);
    match c.spawn() {
        Ok(mut child) => {
            // Its end is taken note of, so it does not stay as a dead one.
            let _ = std::thread::Builder::new().spawn(move || child.wait());
            true
        }
        Err(_) => false,
    }
}
extern "C" fn set_login_item(id: Id, on: bool) -> bool {
    pooled(|| {
        let id = string(id).unwrap_or_default();
        let (Some(p), Some(app)) = (places(), main_bundle().and_then(|b| helper(&b, &id))) else { return false };
        if !on {
            end(&app);
            return std::fs::remove_file(p.entry(&id)).is_ok() || !p.entry(&id).exists();
        }
        // It starts at once as well, the first time.
        let was_on = p.is_on(&id);
        p.engine().and_then(|e| app_item(e, &app)).is_some_and(|i| turn_on(&p, &i) && (was_on || start_now(&i.command)))
    })
}

fn jobs() -> Option<PathBuf> {
    let d = std::env::var_os("OBUNTU_MAC_IPC_RUNTIME_DIR").or_else(|| std::env::var_os("XDG_RUNTIME_DIR")).filter(|d| !d.is_empty())?;
    Some(PathBuf::from(d).join("obuntu-mac-aot-jobs"))
}
fn unit(label: &str) -> String {
    format!("obuntu-mac-aot-{}", safe(label).trim_start_matches('-'))
}
fn is_users(domain: Id) -> bool {
    string(domain).as_deref() == Some("kSMDomainUserLaunchd")
}
fn systemd(args: &[String]) -> bool {
    Command::new(&args[0]).args(&args[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}
/// The unit for a job, as `systemd-run` is told.
fn plan(job: Id, engine: &str) -> Result<(String, Vec<String>), (isize, &'static str)> {
    let get = |k: &str| send(job, "objectForKey:", &[text(k) as usize]);
    let label = string(get("Label")).filter(|l| !l.is_empty()).ok_or((INVALID, "The job has no name."))?;
    let command = job_command(job, None, engine).ok_or((INVALID, "The job has no program."))?;
    if !is_true(get("RunAtLoad")) && !is_true(get("KeepAlive")) && get("StartInterval").is_null() {
        return Err((UNAVAILABLE, "A job that starts only when it is asked for is not supported here."));
    }
    let mut all: Vec<String> = ["systemd-run", "--user", "--quiet", "--collect"].map(str::to_owned).into();
    all.push(format!("--unit={}", unit(&label)));
    if is_true(get("KeepAlive")) {
        all.extend(["--property=Restart=always".into(), "--property=RestartSec=10".into()]);
    }
    let every = get("StartInterval");
    if !every.is_null() {
        let s = send(every, "integerValue", &[]) as usize;
        all.extend([format!("--on-unit-active={s}"), format!("--on-active={}", if is_true(get("RunAtLoad")) { 0 } else { s })]);
    }
    if let Some(d) = string(get("WorkingDirectory")) {
        all.push(format!("--working-directory={d}"));
    }
    let own = get("EnvironmentVariables");
    for k in list(send(own, "allKeys", &[])) {
        if let (Some(k), Some(v)) = (string(k), string(send(own, "objectForKey:", &[k as usize]))) {
            all.push(format!("--setenv={k}={v}"));
        }
    }
    // The screen and folders that this app has.
    for k in ["WAYLAND_DISPLAY", "DISPLAY", "HYPRLAND_INSTANCE_SIGNATURE", "XDG_CURRENT_DESKTOP", "HOME", "OBUNTU_MAC_IPC_RUNTIME_DIR"] {
        if let Ok(v) = std::env::var(k) {
            all.push(format!("--setenv={k}={v}"));
        }
    }
    all.push("--".into());
    all.extend(command);
    Ok((label, all))
}
/// The older functions give errors that the app lets go of itself.
fn owned(error: *mut Id, e: (isize, &str)) -> bool {
    fails(error, OLD_DOMAIN, e);
    if !error.is_null() {
        unsafe { objc_retain(*error) };
    }
    false
}
const OWNER: (isize, &str) = (AUTHORIZATION, "Only the computer's owner can do that.");
extern "C" fn submit(domain: Id, job: Id, _allowed: Id, error: *mut Id) -> bool {
    pooled(|| {
        if !is_users(domain) {
            return owned(error, OWNER);
        }
        let engine = places().and_then(|p| p.engine()).unwrap_or_default();
        let (label, all) = match plan(job, &engine) {
            Ok(p) => p,
            Err(e) => return owned(error, e),
        };
        if !systemd(&all) {
            return owned(error, (2, "The job could not be started."));
        }
        if let Some(d) = jobs() {
            let _ = std::fs::create_dir_all(&d);
            send(job, "writeToFile:atomically:", &[text(&d.join(safe(&label)).to_string_lossy()) as usize, 1]);
        }
        true
    })
}
extern "C" fn bless(_domain: Id, _label: Id, _allowed: Id, error: *mut Id) -> bool {
    owned(error, OWNER)
}
fn is_running(label: &str) -> bool {
    ["service", "timer"].iter().any(|k| systemd(&["systemctl", "--user", "--quiet", "is-active", &format!("{}.{k}", unit(label))].map(str::to_owned)))
}
extern "C" fn remove_job(domain: Id, label: Id, _allowed: Id, _wait: bool, error: *mut Id) -> bool {
    pooled(|| {
        let label = string(label).unwrap_or_default();
        if !is_users(domain) {
            return owned(error, OWNER);
        }
        let had = is_running(&label);
        for k in ["timer", "service"] {
            systemd(&["systemctl", "--user", "--quiet", "stop", &format!("{}.{k}", unit(&label))].map(str::to_owned));
        }
        let noted = jobs().is_some_and(|d| std::fs::remove_file(d.join(safe(&label))).is_ok());
        had || noted || owned(error, (NOT_FOUND, "There is no such job."))
    })
}
extern "C" fn copy_job(domain: Id, label: Id) -> Id {
    pooled(|| {
        let label = string(label).unwrap_or_default();
        let at = jobs().map(|d| d.join(safe(&label))).filter(|p| is_users(domain) && !label.is_empty() && p.exists() && is_running(&label));
        at.map_or(NIL, |p| objc_retain(plist_of(&p)))
    })
}
extern "C" fn copy_jobs(domain: Id) -> Id {
    pooled(|| {
        let all = jobs().filter(|_| is_users(domain)).and_then(|d| std::fs::read_dir(d).ok());
        let all = all.into_iter().flatten().flatten().map(|e| plist_of(&e.path())).filter(|j| {
            string(send(*j, "objectForKey:", &[text("Label") as usize])).is_some_and(|l| is_running(&l))
        });
        objc_retain(array(all.collect()))
    })
}

// ---------------------------------------------------------------- Lists the desktop has

const LIST: &str = "OBLSSharedFileList";
const ENTRY: &str = "OBLSSharedFileListItem";
#[derive(Default)]
struct List(String);
#[derive(Default, Clone)]
struct Entry {
    kind: String,
    id: String,
    name: String,
    path: PathBuf,
}
const LOGIN: &str = "com.apple.LSSharedFileList.SessionLoginItems";
const FAVORITES: &str = "com.apple.LSSharedFileList.FavoriteItems";
const VOLUMES: &str = "com.apple.LSSharedFileList.FavoriteVolumes";
const RECENT: &str = "com.apple.LSSharedFileList.RecentDocuments";
/// The person's own folders, and those they marked in the file manager.
fn favorites() -> Vec<(String, PathBuf)> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return Vec::new() };
    let config = std::env::var_os("XDG_CONFIG_HOME").filter(|d| !d.is_empty()).map_or_else(|| home.join(".config"), PathBuf::from);
    let mut all = vec![home.clone()];
    let dirs = std::fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
    all.extend(dirs.lines().filter_map(|l| l.strip_prefix("XDG_")?.split_once("=\"")?.1.strip_suffix('"')).map(|p| match p.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => p.into(),
    }));
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    let last = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
    out.extend(all.into_iter().filter(|p| p.is_dir()).map(|p| (last(&p), p)));
    for l in std::fs::read_to_string(config.join("gtk-3.0/bookmarks")).unwrap_or_default().lines() {
        let (url, name) = l.split_once(' ').unwrap_or((l, ""));
        let path = pooled(|| string(send(send(class("NSURL"), "URLWithString:", &[text(url) as usize]), "path", &[])));
        if let Some(p) = path.map(PathBuf::from).filter(|p| url.starts_with("file://") && p.is_dir()) {
            out.push((if name.is_empty() { last(&p) } else { name.into() }, p));
        }
    }
    let mut had = std::collections::HashSet::new();
    out.retain(|(_, p)| had.insert(p.clone()));
    out
}
/// Disks the person can see: not what the system has for itself.
pub fn volumes() -> Vec<PathBuf> {
    volumes_of(&std::fs::read_to_string("/proc/self/mounts").unwrap_or_default())
}
fn volumes_of(mounts: &str) -> Vec<PathBuf> {
    let clear = |s: &str| s.replace("\\040", " ").replace("\\011", "\t").replace("\\134", "\\");
    let mut all = vec![PathBuf::from("/")];
    for l in mounts.lines() {
        let Some(at) = l.split(' ').nth(1).map(clear) else { continue };
        let shown = ["/media/", "/run/media/", "/mnt/"].iter().any(|d| at.starts_with(d)) && !all.iter().any(|p| *p == Path::new(&at));
        if shown {
            all.push(at.into());
        }
    }
    all
}
fn recent() -> Vec<(String, PathBuf)> {
    let Some(p) = places().and_then(|p| Some(p.applications.parent()?.join("recently-used.xbel"))) else { return Vec::new() };
    let t = std::fs::read_to_string(p).unwrap_or_default();
    let mut all: Vec<(String, PathBuf)> = t
        .split("<bookmark ")
        .skip(1)
        .filter_map(|b| {
            let get = |k: &str| b.split_once(&format!("{k}=\""))?.1.split('"').next();
            let url = get("href")?.replace("&amp;", "&").replace("&apos;", "'");
            let path = pooled(|| string(send(send(class("NSURL"), "URLWithString:", &[text(&url) as usize]), "path", &[])))?;
            Some((get("visited").or_else(|| get("modified")).unwrap_or_default().to_owned(), PathBuf::from(path)))
        })
        .filter(|(_, p)| p.exists())
        .collect();
    const MOST: usize = 20;
    all.sort_by(|a, b| b.0.cmp(&a.0));
    all.into_iter().take(MOST).map(|(_, p)| (p.file_name().unwrap_or_default().to_string_lossy().into_owned(), p)).collect()
}
fn entries(kind: &str) -> Vec<Entry> {
    let of = |all: Vec<(String, PathBuf)>| all.into_iter().map(|(name, path)| Entry { kind: kind.into(), id: path.to_string_lossy().into_owned(), name, path }).collect();
    match kind {
        LOGIN => places().map(|p| p.all()).unwrap_or_default().into_iter().map(|(id, name, path)| Entry { kind: kind.into(), id, name, path }).collect(),
        FAVORITES => of(favorites()),
        VOLUMES => of(volumes().into_iter().map(|p| (p.file_name().map_or("Obuntu".into(), |n| n.to_string_lossy().into_owned()), p)).collect()),
        RECENT => of(recent()),
        _ => Vec::new(),
    }
}
extern "C" fn list_create(_alloc: Id, kind: Id, _options: Id) -> Id {
    match string(kind) {
        Some(k) if [LOGIN, FAVORITES, VOLUMES, RECENT].contains(&k.as_str()) => objc_retain(make(class(LIST), List(k))),
        _ => NIL,
    }
}
extern "C" fn snapshot(l: Id, seed: *mut u32) -> Id {
    if !is_a(l, LIST) {
        return NIL;
    }
    let all = entries(&with::<List, _>(l, |l| l.0.clone()));
    if !seed.is_null() {
        // Another number when what is in it is other.
        let n = all.iter().flat_map(|e| e.id.bytes()).fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32);
        unsafe { *seed = n };
    }
    pooled(|| objc_retain(array(all.into_iter().map(|e| make(class(ENTRY), e)).collect())))
}
fn url(p: &Path) -> Id {
    send(class("NSURL"), "fileURLWithPath:", &[text(&p.to_string_lossy()) as usize])
}
fn entry(i: Id) -> Option<Entry> {
    is_a(i, ENTRY).then(|| with::<Entry, _>(i, |e| e.clone()))
}
const NO_ITEM: i32 = -50;
extern "C" fn insert(l: Id, _after: Id, name: Id, _icon: *const c_void, at: Id, _set: Id, _clear: Id) -> Id {
    pooled(|| {
        let kind = if is_a(l, LIST) { with::<List, _>(l, |l| l.0.clone()) } else { String::new() };
        let path = PathBuf::from(string(send(at, "path", &[])).unwrap_or_default());
        // The person's marks and recent files are the file manager's to change.
        if kind != LOGIN || !path.join("Contents/Info.plist").is_file() {
            return NIL;
        }
        let made = places().and_then(|p| {
            let mut i = app_item(p.engine()?, &path)?;
            if let Some(n) = string(name) {
                i.name = n;
            }
            turn_on(&p, &i).then_some(i)
        });
        made.map_or(NIL, |i| objc_retain(make(class(ENTRY), Entry { kind, id: i.id, name: i.name, path })))
    })
}
extern "C" fn remove_item(_l: Id, i: Id) -> i32 {
    match (entry(i), places()) {
        (Some(e), Some(p)) if e.kind == LOGIN && std::fs::remove_file(p.entry(&e.id)).is_ok() => 0,
        _ => NO_ITEM,
    }
}
extern "C" fn item_url(i: Id, _flags: u32, error: *mut Id) -> Id {
    if !error.is_null() {
        unsafe { *error = NIL };
    }
    entry(i).map_or(NIL, |e| pooled(|| objc_retain(url(&e.path))))
}
extern "C" fn item_resolve(i: Id, flags: u32, out: *mut Id, _file: *mut c_void) -> i32 {
    let u = item_url(i, flags, std::ptr::null_mut());
    if u.is_null() {
        return NO_ITEM;
    }
    if out.is_null() {
        Held::owned(u);
    } else {
        unsafe { *out = u };
    }
    0
}
extern "C" fn item_name(i: Id) -> Id {
    entry(i).map_or(NIL, |e| objc_retain(text(&e.name)))
}
/// Whether an app is hidden when it starts, which entries here do not say.
extern "C" fn item_property(_i: Id, _name: Id) -> Id {
    NIL
}

const WALK: &str = "OBCFURLEnumerator";
extern "C" fn walk_volumes(_alloc: Id, _options: usize, _keys: Id) -> Id {
    let mut all = volumes();
    all.reverse();
    objc_retain(make(class(WALK), all))
}
extern "C" fn walk_next(w: Id, out: *mut Id, error: *mut Id) -> isize {
    const GIVEN: isize = 1;
    const END: isize = 2;
    if !error.is_null() {
        unsafe { *error = NIL };
    }
    let next = if is_a(w, WALK) { with::<Vec<PathBuf>, _>(w, |l| l.pop()) } else { None };
    match next {
        Some(p) if !out.is_null() => {
            // The enumerator has it until it goes itself.
            unsafe { *out = objc_autorelease(objc_retain(url(&p))) };
            GIVEN
        }
        _ => END,
    }
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let c = define_class("SMAppService", class("NSObject") as _);
    properties(c, Kind::Int, &["kind"]);
    properties(c, Kind::Copy, &["name"]);
    class_methods(c as Id, &[
        ("mainAppService", main_app as P),
        ("loginItemServiceWithIdentifier:", login_item as P),
        ("agentServiceWithPlistName:", agent as P),
        ("daemonServiceWithPlistName:", daemon as P),
    ]);
    methods(c as Id, &[
        ("registerAndReturnError:", add as P),
        ("unregisterAndReturnError:", remove as P),
        ("unregisterWithCompletionHandler:", remove_then as P),
        ("status", status as P),
    ]);
    define::<List>(LIST, "NSObject");
    define::<Entry>(ENTRY, "NSObject");
    define::<Vec<PathBuf>>(WALK, "NSObject");
    for (name, id) in [(LIST, 350), (ENTRY, 351), (WALK, 352)] {
        obuntu_abi_foundation::toll_free::add_type(name, id);
    }
    crate::publish(syms, &["SMAppService"]);
    crate::constants(syms, &[
        ("_SMAppServiceErrorDomain", DOMAIN),
        ("_kSMErrorDomainLaunchd", OLD_DOMAIN),
        ("_kLSSharedFileListSessionLoginItems", LOGIN),
        ("_kLSSharedFileListFavoriteItems", FAVORITES),
        ("_kLSSharedFileListFavoriteVolumes", VOLUMES),
        ("_kLSSharedFileListRecentDocumentItems", RECENT),
        ("_kLSSharedFileListItemHidden", "com.apple.loginitem.HideOnLaunch"),
        ("_kLSSharedFileListLoginItemHidden", "com.apple.loginitem.HideOnLaunch"),
    ]);
    // These two are places in a list, and no texts.
    for (name, v) in [("_kLSSharedFileListItemBeforeFirst", 1usize), ("_kLSSharedFileListItemLast", 2)] {
        syms.insert(name, Box::leak(Box::new(v)) as *const usize as usize);
    }
    let functions: &[(&'static str, P)] = &[
        ("_SMLoginItemSetEnabled", set_login_item as P),
        ("_SMJobSubmit", submit as P),
        ("_SMJobBless", bless as P),
        ("_SMJobRemove", remove_job as P),
        ("_SMJobCopyDictionary", copy_job as P),
        ("_SMCopyAllJobDictionaries", copy_jobs as P),
        ("_LSSharedFileListCreate", list_create as P),
        ("_LSSharedFileListCopySnapshot", snapshot as P),
        ("_LSSharedFileListInsertItemURL", insert as P),
        ("_LSSharedFileListItemRemove", remove_item as P),
        ("_LSSharedFileListItemCopyResolvedURL", item_url as P),
        ("_LSSharedFileListItemResolve", item_resolve as P),
        ("_LSSharedFileListItemCopyDisplayName", item_name as P),
        ("_LSSharedFileListItemCopyProperty", item_property as P),
        ("_CFURLEnumeratorCreateForMountedVolumes", walk_volumes as P),
        ("_CFURLEnumeratorGetNextURL", walk_next as P),
    ];
    syms.extend(functions.iter().map(|&(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_starts_at_sign_in_is_an_entry_of_the_desktops() {
        obuntu_abi_foundation::init_foundation_classes();
        let d = std::env::temp_dir().join(format!("login-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = Places { autostart: d.join("autostart"), applications: d.join("applications") };
        let app = d.join("A $b \"c\\.app");
        std::fs::create_dir_all(app.join("Contents")).unwrap();
        std::fs::create_dir_all(&p.applications).unwrap();
        std::fs::write(app.join("Contents/Info.plist"), "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>org.a.B</string><key>CFBundleName</key><string>Bee</string></dict></plist>").unwrap();
        std::fs::write(d.join("engine"), "").unwrap();
        std::fs::write(p.applications.join("x.desktop"), format!("[Desktop Entry]\nExec=\"{}\" exec \"/x.app\" --arch auto\n{MARK}\n", d.join("engine").display())).unwrap();
        let engine = p.engine().unwrap();
        assert_eq!(engine, d.join("engine").to_string_lossy());
        let i = app_item(engine, &app).unwrap();
        assert!(!p.is_on(&i.id));
        p.write(&i).unwrap();
        assert_eq!((p.is_on("org.a.B"), p.all()), (true, vec![("org.a.B".to_owned(), "Bee".to_owned(), app.clone())]));
        // Turned off by the person.
        let t = std::fs::read_to_string(p.entry("org.a.B")).unwrap();
        std::fs::write(p.entry("org.a.B"), t + "Hidden=true\n").unwrap();
        assert!(!p.is_on("org.a.B") && p.all().is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn the_person_is_told_once_for_each_app_and_never_of_another_home() {
        let d = std::env::temp_dir().join(format!("told-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (own, scratch) = (d.join("own"), d.join("scratch"));
        let at = |h: &Path| Places { autostart: h.join(".config/autostart"), applications: h.join("applications") };
        assert!(!is_to_be_told(&at(&scratch), &own, "org.a.B") && !own.exists());
        assert!(is_to_be_told(&at(&own), &own, "org.a.B"));
        assert!(!is_to_be_told(&at(&own), &own, "org.a.B"));
        assert!(is_to_be_told(&at(&own), &own, "org.a.C"));
        // A part of an app counts as the app.
        let part = Path::new("/x/A.app/Contents/Library/LoginItems/Part.app");
        assert_eq!((whole_app(part), whole_app(Path::new("/x/y"))), (Some(Path::new("/x/A.app")), None));
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn a_job_is_told_to_systemd_as_the_app_wants_it() {
        obuntu_abi_foundation::init_foundation_classes();
        pooled(|| {
            let d = send(class("NSMutableDictionary"), "dictionary", &[]);
            let set = |k: &str, v: Id| {
                send(d, "setObject:forKey:", &[v as usize, text(k) as usize]);
            };
            assert!(plan(d, "engine").is_err());
            set("Label", text("org.a job"));
            set("ProgramArguments", array(vec![text("/bin/sh"), text("-c"), text("true")]));
            assert_eq!(plan(d, "engine").unwrap_err().0, UNAVAILABLE);
            set("RunAtLoad", send(class("NSNumber"), "numberWithBool:", &[1]));
            set("KeepAlive", send(class("NSNumber"), "numberWithBool:", &[1]));
            let (label, all) = plan(d, "engine").unwrap();
            assert_eq!(label, "org.a job");
            assert!(all.contains(&"--unit=obuntu-mac-aot-org.a_job".to_owned()) && all.contains(&"--property=Restart=always".to_owned()));
            assert_eq!(all[all.len() - 4..], ["--", "/bin/sh", "-c", "true"]);
        });
        let all = volumes_of("/dev/a / ext4 rw 0 0\nproc /proc proc rw 0 0\n/dev/b /media/me/My\\040Disk vfat rw 0 0\n");
        assert_eq!(all, [PathBuf::from("/"), PathBuf::from("/media/me/My Disk")]);
    }
}
