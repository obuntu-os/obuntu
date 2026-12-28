//! What starts when the person logs in: `SMAppService`, `SMLoginItemSetEnabled` and the older
//! list of login items. Each is an entry in the desktop's own folder for that, where the person
//! can see it and take it away.

use crate::support::*;
use crate::toll_free::Ref;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

const PREFIX: &str = "obuntu-mac-login-";
const MARK: &str = "X-Obuntu-MacLogin=";
const APP: &str = "X-Obuntu-MacApp=";
const HIDDEN: &str = "X-Obuntu-MacHidden=true";

fn folder() -> PathBuf {
    let set = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    set.unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")).join("autostart")
}
fn plain(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}
/// A word of a command as these files write it.
fn quoted(word: &str) -> String {
    let mut out = String::from("\"");
    for c in plain(word).chars() {
        match c {
            // Once for the word, and once more for the text it is in.
            '"' | '`' | '$' => out.extend(['\\', '\\', c]),
            '\\' => out.push_str("\\\\\\\\"),
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out + "\""
}
#[derive(Clone, Debug, PartialEq)]
struct Item {
    id: String,
    name: String,
    /// An app, or a program in one.
    path: String,
    arguments: Vec<String>,
    hidden: bool,
}
impl Item {
    fn file(&self) -> PathBuf {
        let safe: String = self.id.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).collect();
        folder().join(format!("{PREFIX}{safe}.desktop"))
    }
    fn words(&self) -> Option<Vec<String>> {
        let engine = std::env::current_exe().ok()?.to_str()?.to_owned();
        let mut words = vec![engine, "exec".into(), self.path.clone()];
        if !self.arguments.is_empty() {
            words.push("--".into());
            words.extend(self.arguments.iter().cloned());
        }
        Some(words)
    }
    fn add(&self) -> bool {
        let Some(words) = self.words() else { return false };
        let command = words.iter().map(|w| quoted(w)).collect::<Vec<_>>().join(" ");
        let hidden = if self.hidden { format!("{HIDDEN}\n") } else { String::new() };
        let text = format!("[Desktop Entry]\nType=Application\nName={}\nExec={command}\n{MARK}{}\n{APP}{}\n{hidden}", plain(&self.name), plain(&self.id), plain(&self.path));
        std::fs::create_dir_all(folder()).and_then(|()| std::fs::write(self.file(), text)).is_ok()
    }
    /// Whether it is there, and the person has not turned it off.
    fn is_on(&self) -> bool {
        std::fs::read_to_string(self.file()).is_ok_and(|t| !t.lines().any(|l| matches!(l.trim(), "Hidden=true" | "X-GNOME-Autostart-enabled=false")))
    }
    fn remove(&self) -> bool {
        std::fs::remove_file(self.file()).is_ok()
    }
    fn start(&self) {
        let Some(words) = self.words() else { return };
        if let Ok(mut child) = Command::new(&words[0]).args(&words[1..]).spawn() {
            let _ = obuntu_abi_darwin::gs_tls::spawn_named("login item", move || drop(child.wait()));
        }
    }
}
fn all() -> Vec<Item> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder()).into_iter().flatten().flatten().map(|e| e.path()).collect();
    found.sort();
    let named = |p: &PathBuf| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(PREFIX) && n.ends_with(".desktop"));
    let read = |p: PathBuf| {
        let t = std::fs::read_to_string(p).ok()?;
        let of = |k: &str| t.lines().find_map(|l| l.strip_prefix(k)).map(str::to_owned);
        Some(Item { id: of(MARK)?, name: of("Name=")?, path: of(APP)?, arguments: Vec::new(), hidden: t.contains(HIDDEN) })
    };
    found.into_iter().filter(named).filter_map(read).collect()
}

fn main_bundle() -> Id {
    send(class("NSBundle"), "mainBundle", &[])
}
fn main_path() -> PathBuf {
    PathBuf::from(string(send(main_bundle(), "bundlePath", &[])).unwrap_or_default())
}
fn told_of(bundle: &Path, key: &str) -> Option<String> {
    let b = send(class("NSBundle"), "bundleWithPath:", &[text(bundle.to_str()?) as usize]);
    string(send(b, "objectForInfoDictionaryKey:", &[text(key) as usize])).filter(|s| !s.is_empty())
}
fn item_of_app(path: &Path) -> Option<Item> {
    let file = path.file_stem()?.to_str()?.to_owned();
    let id = told_of(path, "CFBundleIdentifier").unwrap_or_else(|| file.clone());
    let name = told_of(path, "CFBundleDisplayName").or_else(|| told_of(path, "CFBundleName")).unwrap_or(file);
    Some(Item { id, name, path: path.to_str()?.to_owned(), arguments: Vec::new(), hidden: false })
}
/// A helper the app brings along to be started at login.
fn helper(id: &str) -> Option<Item> {
    let all = std::fs::read_dir(main_path().join("Contents/Library/LoginItems")).ok()?;
    all.flatten().map(|e| e.path()).filter_map(|p| item_of_app(&p)).find(|i| i.id == id)
}
/// A program the app has a description of, to run at login; and whether at once as well.
fn agent(plist: &str) -> Option<(Item, bool)> {
    let root = main_path();
    let file = root.join("Contents/Library/LaunchAgents").join(plist);
    let d = send(class("NSDictionary"), "dictionaryWithContentsOfFile:", &[text(file.to_str()?) as usize]);
    let of = |k: &str| send(d, "objectForKey:", &[text(k) as usize]);
    let mut words: Vec<String> = list(of("ProgramArguments")).into_iter().filter_map(string).collect();
    let program = match string(of("BundleProgram")) {
        Some(p) => root.join(p).to_str()?.to_owned(),
        None => string(of("Program")).or_else(|| words.first().cloned())?,
    };
    if !words.is_empty() {
        words.remove(0);
    }
    let id = string(of("Label"))?;
    Some((Item { name: id.clone(), id, path: program, arguments: words, hidden: false }, asks(of("RunAtLoad"), "boolValue", &[])))
}

extern "C" fn set_enabled(id: Ref, on: bool) -> bool {
    let Some(item) = string(id as Id).and_then(|id| helper(&id)) else { return false };
    if !on {
        return item.remove() || !item.is_on();
    }
    let done = item.is_on() || item.add();
    if done {
        item.start();
    }
    done
}

// ---------------------------------------------------------------- SMAppService

#[derive(Default, Clone)]
enum Service {
    #[default]
    App,
    Helper(String),
    Agent(String),
    /// Runs as the administrator, which no app here can ask for by itself.
    Daemon,
}
fn found(s: &Service) -> Option<(Item, bool)> {
    match s {
        Service::App => Some((item_of_app(&main_path())?, false)),
        Service::Helper(id) => Some((helper(id)?, true)),
        Service::Agent(p) => agent(p),
        Service::Daemon => None,
    }
}
fn service(o: Id) -> Service {
    with::<Service, _>(o, |s| s.clone())
}
extern "C-unwind" fn main_app(c: Id, _: Sel) -> Id {
    make(c, Service::App)
}
extern "C-unwind" fn login_item(c: Id, _: Sel, id: Id) -> Id {
    make(c, Service::Helper(string(id).unwrap_or_default()))
}
extern "C-unwind" fn agent_service(c: Id, _: Sel, plist: Id) -> Id {
    make(c, Service::Agent(string(plist).unwrap_or_default()))
}
extern "C-unwind" fn daemon_service(c: Id, _: Sel, _plist: Id) -> Id {
    make(c, Service::Daemon)
}
extern "C-unwind" fn status(o: Id, _: Sel) -> isize {
    const NOT_REGISTERED: isize = 0;
    const ENABLED: isize = 1;
    const NOT_FOUND: isize = 3;
    match found(&service(o)) {
        None => NOT_FOUND,
        Some((i, _)) if i.is_on() => ENABLED,
        Some(_) => NOT_REGISTERED,
    }
}
fn problem(s: &Service) -> Id {
    const NOT_PERMITTED: isize = 1;
    const NOT_THERE: isize = 108;
    let (code, what) = match s {
        Service::Daemon => (NOT_PERMITTED, "Operation not permitted"),
        _ => (NOT_THERE, "The item to start at login is not in the app, or could not be noted."),
    };
    objc_autorelease(crate::extras::nserror_new("SMAppServiceErrorDomain", code, what))
}
fn told(done: bool, s: &Service, error: *mut Id) -> bool {
    // SAFETY: the caller's variable, or null.
    if let (false, Some(e)) = (done, unsafe { error.as_mut() }) {
        *e = problem(s);
    }
    done
}
extern "C-unwind" fn register_service(o: Id, _: Sel, error: *mut Id) -> bool {
    let s = service(o);
    let done = found(&s).is_some_and(|(i, start)| {
        let was = i.is_on();
        let done = was || i.add();
        if done && !was && start {
            i.start();
        }
        done
    });
    told(done, &s, error)
}
extern "C-unwind" fn unregister(o: Id, _: Sel, error: *mut Id) -> bool {
    let s = service(o);
    told(found(&s).is_some_and(|(i, _)| i.remove()), &s, error)
}
extern "C-unwind" fn unregister_then(o: Id, s: Sel, then: Id) {
    let mut e = NIL;
    unregister(o, s, &mut e);
    call(then, &[e as u64]);
}

// ---------------------------------------------------------------- The older list

/// A list by its type; only that of login items has anything in it here.
#[derive(Default)]
struct SharedList(String);
#[derive(Default)]
struct Listed(Option<Item>);
const LOGIN_ITEMS: &str = "com.apple.LSSharedFileList.SessionLoginItems";
const NO_ERROR: i32 = 0;
const PARAM_ERROR: i32 = -50;

fn is_login_list(l: Ref) -> bool {
    !l.is_null() && with::<SharedList, _>(l as Id, |l| l.0.ends_with("SessionLoginItems"))
}
fn listed(i: Ref) -> Option<Item> {
    if is_a(i as Id, "__LSSharedFileListItem") { with::<Listed, _>(i as Id, |i| i.0.clone()) } else { None }
}
fn as_object(i: Item) -> Id {
    make(class("__LSSharedFileListItem"), Listed(Some(i)))
}
extern "C" fn list_create(_: Ref, kind: Ref, _options: Ref) -> Id {
    objc_retain(make(class("__LSSharedFileList"), SharedList(string(kind as Id).unwrap_or_default())))
}
extern "C" fn snapshot(l: Ref, seed: *mut u32) -> Id {
    let items = if is_login_list(l) { all() } else { Vec::new() };
    // SAFETY: the caller's variable, or null.
    if let Some(s) = unsafe { seed.as_mut() } {
        *s = items.len() as u32;
    }
    objc_retain(array(items.into_iter().map(as_object).collect()))
}
extern "C" fn insert(l: Ref, _after: Ref, name: Ref, _icon: Ref, url: Ref, properties: Ref, _clear: Ref) -> Id {
    let path = string(send(url as Id, "path", &[]));
    let Some(mut item) = path.filter(|_| is_login_list(l)).and_then(|p| item_of_app(Path::new(&p))) else { return NIL };
    if let Some(n) = string(name as Id) {
        item.name = n;
    }
    let hidden = if properties.is_null() { NIL } else { send(properties as Id, "objectForKey:", &[text(ITEM_HIDDEN) as usize]) };
    item.hidden = asks(hidden, "boolValue", &[]);
    if item.add() { objc_retain(as_object(item)) } else { NIL }
}
extern "C" fn remove(_: Ref, i: Ref) -> i32 {
    if listed(i).is_some_and(|i| i.remove()) { NO_ERROR } else { PARAM_ERROR }
}
extern "C" fn remove_all(l: Ref) -> i32 {
    if is_login_list(l) {
        all().iter().for_each(|i| {
            i.remove();
        });
    }
    NO_ERROR
}
fn url_of(i: &Item) -> Id {
    objc_retain(send(class("NSURL"), "fileURLWithPath:", &[text(&i.path) as usize]))
}
extern "C" fn resolved(i: Ref, _flags: u32, error: *mut Id) -> Id {
    const NO_SUCH_FILE: isize = -43;
    match listed(i).filter(|i| Path::new(&i.path).exists()) {
        Some(i) => url_of(&i),
        None => {
            // SAFETY: as above.
            if let Some(e) = unsafe { error.as_mut() } {
                *e = crate::extras::nserror_new("NSOSStatusErrorDomain", NO_SUCH_FILE, "The item is not there any more.");
            }
            NIL
        }
    }
}
extern "C" fn resolve(i: Ref, flags: u32, url: *mut Id, _place: Ref) -> i32 {
    const NO_SUCH_FILE: i32 = -43;
    let u = resolved(i, flags, std::ptr::null_mut());
    if u.is_null() {
        return NO_SUCH_FILE;
    }
    // SAFETY: as above.
    match unsafe { url.as_mut() } {
        Some(to) => *to = u,
        None => obuntu_abi_objc::dispatch::objc_release(u),
    }
    NO_ERROR
}
extern "C" fn display_name(i: Ref) -> Id {
    listed(i).map_or(NIL, |i| objc_retain(text(&i.name)))
}
const ITEM_HIDDEN: &str = "com.apple.loginitem.HideOnLaunch";
extern "C" fn property(i: Ref, name: Ref) -> Id {
    let hidden = string(name as Id).as_deref() == Some(ITEM_HIDDEN);
    match listed(i).filter(|_| hidden) {
        Some(i) => objc_retain(send(class("NSNumber"), "numberWithBool:", &[i.hidden as usize])),
        None => NIL,
    }
}
extern "C" fn set_property(i: Ref, name: Ref, v: Ref) -> i32 {
    let hidden = string(name as Id).as_deref() == Some(ITEM_HIDDEN);
    let Some(mut item) = listed(i).filter(|_| hidden) else { return PARAM_ERROR };
    item.hidden = asks(v as Id, "boolValue", &[]);
    let done = item.add();
    with::<Listed, _>(i as Id, |i| i.0 = Some(item));
    if done { NO_ERROR } else { PARAM_ERROR }
}

pub fn register() {
    let c = define::<Service>("SMAppService", "NSObject");
    class_methods(c, &[
        ("mainAppService", main_app as P),
        ("loginItemServiceWithIdentifier:", login_item as P),
        ("agentServiceWithPlistName:", agent_service as P),
        ("daemonServiceWithPlistName:", daemon_service as P),
    ]);
    methods(c, &[
        ("status", status as P),
        ("registerAndReturnError:", register_service as P),
        ("unregisterAndReturnError:", unregister as P),
        ("unregisterWithCompletionHandler:", unregister_then as P),
    ]);
    define::<SharedList>("__LSSharedFileList", "NSObject");
    define::<Listed>("__LSSharedFileListItem", "NSObject");
}
pub fn symbols(syms: &mut HashMap<&'static str, usize>) {
    /// A constant that is a text.
    fn constant(s: &str) -> usize {
        Box::leak(Box::new(crate::strings::nsstring_from_str(s) as usize)) as *const usize as usize
    }
    let all: [(&'static str, P); 12] = [
        ("_SMLoginItemSetEnabled", set_enabled as P),
        ("_LSSharedFileListCreate", list_create as P),
        ("_LSSharedFileListCopySnapshot", snapshot as P),
        ("_LSSharedFileListInsertItemURL", insert as P),
        ("_LSSharedFileListItemRemove", remove as P),
        ("_LSSharedFileListRemoveAllItems", remove_all as P),
        ("_LSSharedFileListItemCopyResolvedURL", resolved as P),
        ("_LSSharedFileListItemResolve", resolve as P),
        ("_LSSharedFileListItemCopyDisplayName", display_name as P),
        ("_LSSharedFileListItemCopyProperty", property as P),
        ("_LSSharedFileListItemSetProperty", set_property as P),
        ("_LSSharedFileListGetTypeID", list_type as P),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
    syms.extend([
        ("_kLSSharedFileListSessionLoginItems", constant(LOGIN_ITEMS)),
        ("_kLSSharedFileListLoginItemHidden", constant(ITEM_HIDDEN)),
        // Where to put a new one: they are not in an order of the app's here.
        ("_kLSSharedFileListItemLast", constant("kLSSharedFileListItemLast")),
        ("_kLSSharedFileListItemBeforeFirst", constant("kLSSharedFileListItemBeforeFirst")),
    ]);
}
extern "C" fn list_type() -> usize {
    0x1060
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_items_are_kept_where_the_desktop_looks() {
        crate::init_foundation_classes();
        let d = std::env::temp_dir().join(format!("obuntu-login-{}", std::process::id()));
        let app = d.join("A $pecial 100%.app");
        std::fs::create_dir_all(app.join("Contents")).unwrap();
        std::fs::write(app.join("Contents/Info.plist"), r#"<?xml version="1.0"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>org.obuntu.test.login</string></dict></plist>"#).unwrap();
        let before = std::env::var_os("XDG_CONFIG_HOME");
        // SAFETY: nothing else in these tests reads or sets it.
        unsafe { std::env::set_var("XDG_CONFIG_HOME", d.join("config")) };
        let l = list_create(std::ptr::null(), text(LOGIN_ITEMS) as Ref, std::ptr::null());
        let url = send(class("NSURL"), "fileURLWithPath:", &[text(app.to_str().unwrap()) as usize]);
        let i = insert(l, std::ptr::null(), std::ptr::null(), std::ptr::null(), url, std::ptr::null(), std::ptr::null());
        assert!(!i.is_null());
        let file = d.join("config/autostart/obuntu-mac-login-org.obuntu.test.login.desktop");
        let written = std::fs::read_to_string(&file).unwrap();
        assert!(written.contains("A \\\\$pecial 100%%.app\"\n"), "{written}");
        let now = snapshot(l, std::ptr::null_mut());
        let kept = list(now);
        assert_eq!(kept.len(), 1);
        assert_eq!(string(send(resolved(kept[0], 0, std::ptr::null_mut()), "path", &[])).as_deref(), app.to_str());
        assert!(!asks(property(kept[0], text(ITEM_HIDDEN) as Ref), "boolValue", &[]));
        assert_eq!(set_property(kept[0], text(ITEM_HIDDEN) as Ref, send(class("NSNumber"), "numberWithBool:", &[1])), NO_ERROR);
        assert!(all()[0].hidden);
        assert_eq!(remove(l, kept[0]), NO_ERROR);
        assert!(!file.exists() && all().is_empty());
        let nobody = send(class("SMAppService"), "loginItemServiceWithIdentifier:", &[text("org.obuntu.nobody") as usize]);
        assert_eq!(status(nobody, std::ptr::null()), 3);
        let mut e = NIL;
        assert!(!register_service(nobody, std::ptr::null(), &mut e) && !e.is_null());
        match before {
            Some(b) => unsafe { std::env::set_var("XDG_CONFIG_HOME", b) },
            None => unsafe { std::env::remove_var("XDG_CONFIG_HOME") },
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_bundle_is_found_by_its_own_name_only() {
        crate::init_foundation_classes();
        let find = |id: &str| send(class("NSBundle"), "bundleWithIdentifier:", &[text(id) as usize]);
        assert_eq!(string(send(find("com.apple.Carbon"), "bundlePath", &[])).as_deref(), Some("/System/Library/Frameworks/Carbon.framework"));
        assert!(find("org.obuntu.nobody").is_null());
    }
}
