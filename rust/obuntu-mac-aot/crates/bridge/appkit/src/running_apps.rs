//! `NSRunningApplication` and what `NSWorkspace` says about running applications.
//!
//! Every Mac app writes a record of itself where the others can read it. A record counts only
//! while the process that wrote it is alive: process ids are reused, so its start time has to
//! match too.

use crate::extra_classes::{override_class_method as add_class_method, override_method as add_method};
use obuntu_abi_foundation::collections::nsarray_from_vec;
use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::dispatch::objc_autorelease;
use obuntu_abi_objc::runtime::{class_createInstance, objc_getClass, objc_msgSend, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Record {
    pub(crate) pid: u32,
    /// The process's start in clock ticks since boot.
    pub(crate) start: u64,
    pub(crate) launched: f64,
    pub(crate) bundle_id: String,
    pub(crate) bundle_path: String,
    pub(crate) executable: String,
    pub(crate) name: String,
}

impl Record {
    fn write(&self) -> String {
        [&self.start.to_string(), &self.launched.to_string(), &self.bundle_id, &self.bundle_path, &self.executable, &self.name].map(|s| s.replace('\n', " ")).join("\n")
    }

    fn read(pid: u32, text: &str) -> Option<Self> {
        let mut l = text.lines();
        let mut next = || l.next().map(str::to_owned);
        Some(Self {
            pid,
            start: next()?.parse().ok()?,
            launched: next()?.parse().ok()?,
            bundle_id: next()?,
            bundle_path: next()?,
            executable: next()?,
            name: next()?,
        })
    }

    fn is_alive(&self) -> bool {
        process_start(self.pid) == Some(self.start)
    }
}

/// When a process started, or `None` when it has ended (a zombie included).
fn process_start(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name before the last parenthesis may hold spaces; state is the field after it.
    let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    (!matches!(*fields.first()?, "Z" | "X")).then(|| fields.get(19)?.parse().ok())?
}

fn folder() -> PathBuf {
    obuntu_bridge_cg::ca_context::ca_ipc_runtime_dir().join("apps")
}

fn replace_file(path: &Path, text: &str) {
    let part = path.with_extension(format!("part{}", std::process::id()));
    if std::fs::write(&part, text).and_then(|()| std::fs::rename(&part, path)).is_err() {
        let _ = std::fs::remove_file(&part);
    }
}

fn record_of(pid: u32) -> Option<Record> {
    if pid == std::process::id() {
        return Some(own_record());
    }
    Record::read(pid, &std::fs::read_to_string(folder().join(pid.to_string())).ok()?).filter(Record::is_alive)
}

/// Every Mac app running now, this one included.
pub(crate) fn all_records() -> Vec<Record> {
    let mut all: Vec<Record> = std::fs::read_dir(folder())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| record_of(e.file_name().to_str()?.parse().ok()?))
        .collect();
    if !all.iter().any(|r| r.pid == std::process::id()) {
        all.push(own_record());
    }
    all.sort_by(|a, b| a.launched.total_cmp(&b.launched));
    all
}

fn own_record() -> Record {
    static OWN: std::sync::OnceLock<Record> = std::sync::OnceLock::new();
    OWN.get_or_init(|| {
        let bundle = objc_msgSend(objc_getClass(c"NSBundle".as_ptr()) as *mut c_void, intern_sel("mainBundle"), 0, 0, 0, 0);
        let text = |o: *mut c_void, sel: &str| nsstring_to_string(objc_msgSend(o, intern_sel(sel), 0, 0, 0, 0)).unwrap_or_default();
        let info = |key: &str| {
            let v = objc_msgSend(bundle, intern_sel("objectForInfoDictionaryKey:"), nsstring_from_str(key) as usize, 0, 0, 0);
            nsstring_to_string(v).filter(|s| !s.is_empty())
        };
        let bundle_path = text(bundle, "bundlePath");
        let stem = Path::new(&bundle_path).file_stem().map(|s| s.to_string_lossy().into_owned());
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
        Record {
            pid: std::process::id(),
            start: process_start(std::process::id()).unwrap_or(0),
            launched: now,
            bundle_id: text(bundle, "bundleIdentifier"),
            executable: text(bundle, "executablePath"),
            name: info("CFBundleDisplayName").or_else(|| info("CFBundleName")).or(stem).unwrap_or_default(),
            bundle_path,
        }
    })
    .clone()
}

/// Lets the other apps see this one, and clears away records of apps that have ended.
pub fn announce() {
    let dir = folder();
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        if let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) {
            if record_of(pid).is_none() {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    replace_file(&dir.join(std::process::id().to_string()), &own_record().write());
}

/// Called as this app's windows gain and lose the keyboard.
pub fn set_frontmost(front: bool) {
    let file = folder().join("frontmost");
    let own = std::process::id().to_string();
    if front {
        replace_file(&file, &own);
    } else if std::fs::read_to_string(&file).is_ok_and(|t| t == own) {
        let _ = std::fs::remove_file(&file);
    }
}

pub(crate) fn frontmost() -> Option<Record> {
    record_of(std::fs::read_to_string(folder().join("frontmost")).ok()?.parse().ok()?)
}

/// Where the running app with this bundle identifier is.
pub(crate) fn bundle_path_of(id: &str) -> Option<PathBuf> {
    let r = all_records().into_iter().find(|r| r.bundle_id == id)?;
    (!r.bundle_path.is_empty()).then(|| r.bundle_path.into())
}

pub(crate) fn is_announced(pid: u32) -> bool {
    record_of(pid).is_some()
}

/// The `NSRunningApplication` for a process this app started, called `name` unless it says
/// who it is itself.
pub(crate) fn application(pid: u32, name: &str) -> *mut c_void {
    object_for(record_of(pid).unwrap_or_else(|| Record {
        pid,
        start: process_start(pid).unwrap_or(0),
        launched: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64()),
        bundle_id: String::new(),
        bundle_path: String::new(),
        executable: String::new(),
        name: name.to_owned(),
    }))
}

/// The app each `NSRunningApplication` stands for. Asking about the same process again gives
/// the same object, which goes on answering after the process ends.
static OBJECTS: Mutex<Option<HashMap<usize, Record>>> = Mutex::new(None);

fn object_for(r: Record) -> *mut c_void {
    let mut g = OBJECTS.lock().unwrap();
    let all = g.get_or_insert_with(HashMap::new);
    if let Some((&o, _)) = all.iter().find(|(_, x)| (x.pid, x.start) == (r.pid, r.start)) {
        return o as *mut c_void;
    }
    let o = class_createInstance(objc_getClass(c"NSRunningApplication".as_ptr()), 0);
    all.insert(o as usize, r);
    o
}

fn record(obj: *mut c_void) -> Option<Record> {
    OBJECTS.lock().unwrap().as_ref()?.get(&(obj as usize)).cloned()
}

fn string_of(obj: *mut c_void, field: impl FnOnce(Record) -> String) -> *mut c_void {
    match record(obj).map(field).filter(|s| !s.is_empty()) {
        Some(s) => objc_autorelease(nsstring_from_str(&s)),
        None => std::ptr::null_mut(),
    }
}

fn url_of(obj: *mut c_void, field: impl FnOnce(Record) -> String) -> *mut c_void {
    let path = string_of(obj, field);
    if path.is_null() {
        return path;
    }
    objc_msgSend(objc_getClass(c"NSURL".as_ptr()) as *mut c_void, intern_sel("fileURLWithPath:"), path as usize, 0, 0, 0)
}

extern "C-unwind" fn current(_: *mut c_void, _: *const c_char) -> *mut c_void {
    object_for(own_record())
}
extern "C-unwind" fn with_pid(_: *mut c_void, _: *const c_char, pid: i32) -> *mut c_void {
    u32::try_from(pid).ok().and_then(record_of).map_or(std::ptr::null_mut(), object_for)
}
extern "C-unwind" fn with_bundle_id(_: *mut c_void, _: *const c_char, id: *const c_void) -> *mut c_void {
    let Some(id) = nsstring_to_string(id) else { return nsarray_from_vec(Vec::new()) };
    nsarray_from_vec(all_records().into_iter().filter(|r| r.bundle_id == id).map(object_for).collect())
}
extern "C-unwind" fn running_applications(_: *mut c_void, _: *const c_char) -> *mut c_void {
    nsarray_from_vec(all_records().into_iter().map(object_for).collect())
}
extern "C-unwind" fn frontmost_application(_: *mut c_void, _: *const c_char) -> *mut c_void {
    frontmost().map_or(std::ptr::null_mut(), object_for)
}

extern "C-unwind" fn pid(obj: *mut c_void, _: *const c_char) -> i32 {
    record(obj).map_or(-1, |r| r.pid as i32)
}
extern "C-unwind" fn bundle_identifier(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    string_of(obj, |r| r.bundle_id)
}
extern "C-unwind" fn localized_name(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    string_of(obj, |r| r.name)
}
extern "C-unwind" fn bundle_url(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    url_of(obj, |r| r.bundle_path)
}
extern "C-unwind" fn executable_url(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    url_of(obj, |r| r.executable)
}
extern "C-unwind" fn launch_date(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    record(obj).map_or(std::ptr::null_mut(), |r| obuntu_abi_foundation::url_date::nsdate_from_unix_secs(r.launched))
}
extern "C-unwind" fn is_terminated(obj: *mut c_void, _: *const c_char) -> bool {
    !record(obj).is_some_and(|r| r.is_alive())
}
/// An app announces itself once it has launched.
extern "C-unwind" fn is_finished_launching(obj: *mut c_void, _: *const c_char) -> bool {
    record(obj).is_some_and(|r| r.is_alive())
}
extern "C-unwind" fn is_active(obj: *mut c_void, _: *const c_char) -> bool {
    record(obj).is_some_and(|r| frontmost().is_some_and(|f| f.pid == r.pid))
}

/// Asks the desktop to bring the app's window forward.
extern "C-unwind" fn activate(obj: *mut c_void, _: *const c_char, _options: usize) -> bool {
    let Some(r) = record(obj).filter(Record::is_alive) else { return false };
    if r.pid == std::process::id() {
        objc_msgSend(crate::app::shared_application(), intern_sel("activateIgnoringOtherApps:"), 1, 0, 0, 0);
        return true;
    }
    std::process::Command::new("hyprctl")
        .args(["dispatch", "focuswindow", &format!("pid:{}", r.pid)])
        .output()
        .is_ok_and(|o| o.status.success() && o.stdout.starts_with(b"ok"))
}

fn signal(obj: *mut c_void, signal: i32) -> bool {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    // Never a process that only happens to have a dead app's number.
    record(obj).filter(Record::is_alive).is_some_and(|r| unsafe { kill(r.pid as i32, signal) } == 0)
}
extern "C-unwind" fn terminate(obj: *mut c_void, _: *const c_char) -> bool {
    const SIGTERM: i32 = 15;
    signal(obj, SIGTERM)
}
extern "C-unwind" fn force_terminate(obj: *mut c_void, _: *const c_char) -> bool {
    const SIGKILL: i32 = 9;
    signal(obj, SIGKILL)
}

pub fn register() {
    let class = |n: &std::ffi::CStr| objc_getClass(n.as_ptr()) as *mut ObjcClass;
    let app = class(c"NSRunningApplication");
    add_class_method(app, "currentApplication", current as *const c_void);
    add_class_method(app, "runningApplicationWithProcessIdentifier:", with_pid as *const c_void);
    add_class_method(app, "runningApplicationsWithBundleIdentifier:", with_bundle_id as *const c_void);
    add_method(app, "processIdentifier", pid as *const c_void);
    add_method(app, "bundleIdentifier", bundle_identifier as *const c_void);
    add_method(app, "localizedName", localized_name as *const c_void);
    add_method(app, "bundleURL", bundle_url as *const c_void);
    add_method(app, "executableURL", executable_url as *const c_void);
    add_method(app, "launchDate", launch_date as *const c_void);
    add_method(app, "isTerminated", is_terminated as *const c_void);
    add_method(app, "isFinishedLaunching", is_finished_launching as *const c_void);
    add_method(app, "isActive", is_active as *const c_void);
    add_method(app, "activateWithOptions:", activate as *const c_void);
    add_method(app, "terminate", terminate as *const c_void);
    add_method(app, "forceTerminate", force_terminate as *const c_void);
    let workspace = class(c"NSWorkspace");
    add_method(workspace, "runningApplications", running_applications as *const c_void);
    add_method(workspace, "frontmostApplication", frontmost_application as *const c_void);
    add_method(workspace, "menuBarOwningApplication", frontmost_application as *const c_void);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ended_process_is_not_a_running_app() {
        crate::init_appkit_classes();
        let class = objc_getClass(c"NSRunningApplication".as_ptr()) as *mut c_void;
        let ask = |o: *mut c_void, sel: &str, arg: usize| objc_msgSend(o, intern_sel(sel), arg, 0, 0, 0) as usize;
        let own = ask(class, "currentApplication", 0) as *mut c_void;
        assert_eq!(ask(class, "runningApplicationWithProcessIdentifier:", std::process::id() as usize), own as usize);
        assert_eq!(ask(own, "isTerminated", 0) & 0xff, 0);

        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let other = Record { pid: child.id(), start: process_start(child.id()).unwrap(), bundle_id: "test.other".into(), ..own_record() };
        assert_eq!(Record::read(other.pid, &other.write()), Some(other.clone()));
        // Not a Mac app: it has announced nothing.
        assert_eq!(ask(class, "runningApplicationWithProcessIdentifier:", child.id() as usize), 0);
        let o = object_for(other);
        assert_eq!(ask(o, "isTerminated", 0) & 0xff, 0);
        assert_eq!(ask(o, "terminate", 0) & 0xff, 1);
        child.wait().unwrap();
        assert_eq!(ask(o, "isTerminated", 0) & 0xff, 1);
        assert_eq!(ask(o, "terminate", 0) & 0xff, 0);
    }
}
