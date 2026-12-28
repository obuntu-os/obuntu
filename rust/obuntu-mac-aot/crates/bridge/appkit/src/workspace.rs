//! `NSWorkspace`: opening links, files and applications with the desktop's own programs.
//!
//! An application is a Mac app bundle, run by this engine, or a Linux one, for which its
//! desktop entry stands. Questions about which application opens what go to the desktop's
//! settings (`xdg-mime`), and opening things to `xdg-open` and `gio`.

use crate::extra_classes::{override_class_method as add_class_method, override_method as add_method};
use crate::running_apps;
use obuntu_abi_darwin::guest_call::call_c;
use obuntu_abi_foundation::collections::{nsarray_from_vec, nsarray_to_vec, nsdict_to_pairs};
use obuntu_abi_foundation::extras::nserror_new;
use obuntu_abi_foundation::props;
use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::blocks::{block_copy, block_release};
use obuntu_abi_objc::dispatch::objc_autorelease;
use obuntu_abi_objc::runtime::{objc_getClass, objc_msgSend, objc_retain, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

type Id = *mut c_void;
type Sel = *const c_char;

fn send(object: Id, selector: &str, argument: Id) -> Id {
    objc_msgSend(object, intern_sel(selector), argument as usize, 0, 0, 0)
}
fn text(object: Id) -> Option<String> {
    nsstring_to_string(object).filter(|s| !s.is_empty())
}
/// The address in an `NSURL`.
fn address(url: Id) -> Option<String> {
    (!url.is_null()).then(|| text(send(url, "absoluteString", std::ptr::null_mut())))?
}
/// The path an `NSURL` or `NSString` names.
fn path_of(object: Id) -> Option<PathBuf> {
    if object.is_null() {
        return None;
    }
    let text_of_url = || text(send(object, "path", std::ptr::null_mut()));
    if obuntu_abi_foundation::support::is_a(object, "NSURL") { text_of_url() } else { text(object) }.filter(|p| !p.is_empty()).map(PathBuf::from)
}
fn file_url(path: &Path) -> Id {
    let p = objc_autorelease(nsstring_from_str(&path.to_string_lossy()));
    send(objc_getClass(c"NSURL".as_ptr()) as Id, "fileURLWithPath:", p)
}

// --- What opens what ---

fn output(program: &str, args: &[&str]) -> Option<String> {
    let o = Command::new(program).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_owned()).filter(|s| !s.is_empty())
}

/// Folders with applications' desktop entries, those of the user first.
fn entry_folders() -> Vec<PathBuf> {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let home = var("XDG_DATA_HOME").or_else(|| var("HOME").map(|h| h + "/.local/share"));
    let shared = var("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let more = ["/var/lib/snapd/desktop", "/var/lib/flatpak/exports/share"].map(str::to_owned);
    home.into_iter().chain(shared.split(':').map(str::to_owned)).chain(more).map(|d| Path::new(&d).join("applications")).collect()
}

fn entry_named(name: &str) -> Option<PathBuf> {
    entry_folders().iter().map(|d| d.join(name)).find(|p| p.is_file())
}

/// The application for a MIME type (or `x-scheme-handler/…`).
fn application_for(kind: &str) -> Option<PathBuf> {
    let entry = entry_named(&output("xdg-mime", &["query", "default", kind])?)?;
    Some(bundle_of_entry(&entry).unwrap_or(entry))
}

/// The MIME type of what a link leads to, by which its application is chosen.
fn kind_of(address: &str, path: Option<&Path>) -> Option<String> {
    match address.split_once(':')?.0.to_ascii_lowercase().as_str() {
        "file" => output("xdg-mime", &["query", "filetype", path?.to_str()?]),
        scheme => Some(format!("x-scheme-handler/{scheme}")),
    }
}

/// The Mac app a desktop entry of ours starts.
fn bundle_of_entry(entry: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(entry).ok()?;
    text.lines().any(|l| l == "X-Obuntu-MacAOT=true").then_some(())?;
    let exec = text.lines().find_map(|l| l.strip_prefix("Exec="))?;
    let bundle = PathBuf::from(exec.split('"').find(|part| part.ends_with(".app"))?);
    bundle.is_dir().then_some(bundle)
}

/// The app with a bundle identifier: this one, one that is running, or an installed one.
fn application_with_id(id: &str) -> Option<PathBuf> {
    let safe: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-') { c } else { '_' }).collect();
    running_apps::bundle_path_of(id)
        .or_else(|| bundle_of_entry(&entry_named(&format!("obuntu-mac-aot-{safe}.desktop"))?))
}

fn is_bundle(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")) && path.is_dir()
}

// --- Opening ---

/// How something is opened: with which application, arguments and environment.
#[derive(Default)]
struct Request {
    application: Option<PathBuf>,
    items: Vec<String>,
    arguments: Vec<String>,
    environment: Vec<(String, String)>,
}

impl Request {
    fn command(&self) -> std::io::Result<Command> {
        let mut c = match &self.application {
            None => {
                let mut c = Command::new("xdg-open");
                c.args(&self.items);
                c
            }
            Some(app) if is_bundle(app) => {
                let mut c = Command::new(std::env::current_exe()?);
                c.arg("exec").arg(app);
                if !self.arguments.is_empty() || !self.items.is_empty() {
                    c.arg("--").args(&self.arguments).args(&self.items);
                }
                c
            }
            Some(app) if app.extension().is_some_and(|e| e == "desktop") => {
                let mut c = Command::new("gio");
                c.arg("launch").arg(app).args(&self.items);
                c
            }
            Some(program) => {
                let mut c = Command::new(program);
                c.args(&self.arguments).args(&self.items);
                c
            }
        };
        c.envs(self.environment.iter().map(|(k, v)| (k, v)));
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        Ok(c)
    }

    /// Starts it. `ended` is told whether it went wrong, once that is known.
    fn open(&self, ended: impl FnOnce(Result<u32, String>) + Send + 'static) -> bool {
        let app = self.application.clone().filter(|a| is_bundle(a));
        let child = self.command().and_then(|mut c| c.spawn());
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                ended(Err(e.to_string()));
                return false;
            }
        };
        std::thread::spawn(move || {
            let pid = child.id();
            if app.is_some() {
                // A Mac app goes on running: it is open once it has announced itself.
                for _ in 0..300 {
                    match child.try_wait() {
                        Ok(Some(s)) => return ended(Err(format!("The application quit ({s})"))),
                        _ if running_apps::is_announced(pid) => break,
                        _ => std::thread::sleep(std::time::Duration::from_millis(100)),
                    }
                }
                ended(Ok(pid));
                let _ = child.wait();
                return;
            }
            // The desktop's openers end as soon as they have handed the item over.
            match child.wait() {
                Ok(s) if s.success() => ended(Ok(pid)),
                Ok(s) => ended(Err(format!("Nothing could open it ({s})"))),
                Err(e) => ended(Err(e.to_string())),
            }
        });
        true
    }
}

fn open_item(item: Option<String>) -> bool {
    let Some(item) = item else { return false };
    // An app bundle is a program, not a folder to look at.
    let bundle = item.strip_prefix("file://").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(&item));
    let request = match is_bundle(&bundle) {
        true => Request { application: Some(bundle), ..Default::default() },
        false => Request { items: vec![item], ..Default::default() },
    };
    request.open(|r| {
        if let Err(e) = r {
            eprintln!("[NSWorkspace] {e}");
        }
    })
}

/// Reads an `NSWorkspaceOpenConfiguration`.
fn configured(mut r: Request, configuration: Id) -> Request {
    if configuration.is_null() {
        return r;
    }
    let get = |selector: &str| send(configuration, selector, std::ptr::null_mut());
    r.arguments = nsarray_to_vec(get("arguments")).unwrap_or_default().into_iter().filter_map(|o| nsstring_to_string(o)).collect();
    let environment = nsdict_to_pairs(get("environment")).unwrap_or_default();
    r.environment = environment.into_iter().filter_map(|(k, v)| Some((text(k)?, nsstring_to_string(v)?))).collect();
    r
}

/// Calls the completion block `(NSRunningApplication *, NSError *)` with how it went.
fn open_with_completion(request: Request, completion: Id) {
    let block = if completion.is_null() { 0 } else { block_copy(completion) as usize };
    let name = request.application.as_deref().and_then(Path::file_stem).map(|s| s.to_string_lossy().into_owned());
    request.open(move |result| {
        if block == 0 {
            return;
        }
        let (app, error) = match result {
            Ok(pid) => (running_apps::application(pid, name.as_deref().unwrap_or_default()), std::ptr::null_mut()),
            // NSCocoaErrorDomain, NSFileReadUnknownError
            Err(e) => (std::ptr::null_mut(), objc_autorelease(nserror_new("NSCocoaErrorDomain", 256, &e))),
        };
        call_block(block, &[app as u64, error as u64]);
        block_release(block as Id);
    });
}
/// Calls a block with arguments; its code is the third word.
fn call_block(block: usize, args: &[u64]) {
    let mut all = vec![block as u64];
    all.extend(args);
    call_c(unsafe { *((block + 16) as *const usize) }, &all);
}

/// Has the file manager show files.
fn reveal(paths: Vec<PathBuf>) -> bool {
    let urls: Vec<String> = paths.iter().filter(|p| p.exists()).filter_map(|p| address(file_url(p))).collect();
    let Some(first) = paths.iter().find(|p| p.exists()) else { return false };
    let folder = first.parent().unwrap_or(first).to_string_lossy().into_owned();
    std::thread::spawn(move || {
        const NAME: &str = "org.freedesktop.FileManager1";
        let count = urls.len().to_string();
        let mut args = vec!["--user", "call", NAME, "/org/freedesktop/FileManager1", NAME, "ShowItems", "ass", &count];
        args.extend(urls.iter().map(String::as_str));
        args.push("");
        let shown = Command::new("busctl").args(&args).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
        if !shown {
            open_item(Some(folder));
        }
    });
    true
}

// --- Methods ---

extern "C-unwind" fn open_url(_: Id, _: Sel, url: Id) -> bool {
    open_item(address(url))
}
extern "C-unwind" fn open_file(_: Id, _: Sel, path: Id) -> bool {
    open_item(path_of(path).filter(|p| p.exists()).map(|p| p.to_string_lossy().into_owned()))
}
extern "C-unwind" fn open_file_with(_: Id, _: Sel, path: Id, application: Id) -> bool {
    let Some(path) = path_of(path) else { return false };
    let request = Request {
        application: path_of(application),
        items: vec![path.to_string_lossy().into_owned()],
        ..Default::default()
    };
    request.open(|_| {})
}
extern "C-unwind" fn open_url_configured(_: Id, _: Sel, url: Id, configuration: Id, completion: Id) {
    let request = Request { items: address(url).into_iter().collect(), ..Default::default() };
    open_with_completion(configured(request, configuration), completion);
}
extern "C-unwind" fn open_urls_with(_: Id, _: Sel, urls: Id, application: Id, configuration: Id, completion: Id) {
    let items = nsarray_to_vec(urls).unwrap_or_default().into_iter().filter_map(address).collect();
    let request = Request { application: path_of(application), items, ..Default::default() };
    open_with_completion(configured(request, configuration), completion);
}
extern "C-unwind" fn open_application(_: Id, _: Sel, application: Id, configuration: Id, completion: Id) {
    let request = Request { application: path_of(application), ..Default::default() };
    open_with_completion(configured(request, configuration), completion);
}

fn url_or_nil(path: Option<PathBuf>) -> Id {
    path.map_or(std::ptr::null_mut(), |p| file_url(&p))
}
fn list(path: Option<PathBuf>) -> Id {
    objc_autorelease(nsarray_from_vec(path.iter().map(|p| file_url(p)).collect()))
}
fn opener(url: Id) -> Option<PathBuf> {
    application_for(&kind_of(&address(url)?, path_of(url).as_deref())?)
}
extern "C-unwind" fn application_to_open(_: Id, _: Sel, url: Id) -> Id {
    url_or_nil(opener(url))
}
extern "C-unwind" fn applications_to_open(_: Id, _: Sel, url: Id) -> Id {
    list(opener(url))
}
extern "C-unwind" fn application_with_identifier(_: Id, _: Sel, id: Id) -> Id {
    url_or_nil(text(id).and_then(|id| application_with_id(&id)))
}
extern "C-unwind" fn applications_with_identifier(_: Id, _: Sel, id: Id) -> Id {
    list(text(id).and_then(|id| application_with_id(&id)))
}
extern "C-unwind" fn application_to_open_type(_: Id, _: Sel, kind: Id) -> Id {
    if kind.is_null() {
        return kind;
    }
    let mime = text(send(kind, "preferredMIMEType", std::ptr::null_mut()));
    url_or_nil(mime.and_then(|m| application_for(&m)))
}
extern "C-unwind" fn full_path_for_application(_: Id, _: Sel, name: Id) -> Id {
    let Some(name) = text(name) else { return std::ptr::null_mut() };
    let name = name.strip_suffix(".app").unwrap_or(&name).to_owned();
    let entries = entry_folders().into_iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten();
    let bundle = entries.filter_map(|e| bundle_of_entry(&e.path())).find(|b| b.file_stem().is_some_and(|s| *s == *name));
    bundle.map_or(std::ptr::null_mut(), |b| objc_autorelease(nsstring_from_str(&b.to_string_lossy())))
}

extern "C-unwind" fn select_file(_: Id, _: Sel, path: Id, root: Id) -> bool {
    reveal(path_of(path).or_else(|| path_of(root)).into_iter().collect())
}
extern "C-unwind" fn select_urls(_: Id, _: Sel, urls: Id) {
    reveal(nsarray_to_vec(urls).unwrap_or_default().into_iter().filter_map(path_of).collect());
}

/// Moves files to the trash, then calls the block with where each went and any error.
extern "C-unwind" fn recycle(_: Id, _: Sel, urls: Id, completion: Id) {
    let files: Vec<PathBuf> = nsarray_to_vec(urls).unwrap_or_default().into_iter().filter_map(path_of).collect();
    let block = if completion.is_null() { 0 } else { block_copy(completion) as usize };
    std::thread::spawn(move || {
        let mut failed = None;
        let mut gone = Vec::new();
        for f in &files {
            match Command::new("gio").args(["trash", "--"]).arg(f).stdin(Stdio::null()).output() {
                Ok(o) if o.status.success() => gone.push((file_url(f), file_url(&trashed(f)))),
                Ok(o) => failed = Some(String::from_utf8_lossy(&o.stderr).trim().to_owned()),
                Err(e) => failed = Some(e.to_string()),
            }
        }
        if block != 0 {
            let error = failed.map_or(std::ptr::null_mut(), |e| objc_autorelease(nserror_new("NSCocoaErrorDomain", 512, &e)));
            let gone = objc_autorelease(obuntu_abi_foundation::collections::nsdict_from_pairs(gone));
            call_block(block, &[gone as u64, error as u64]);
            block_release(block as Id);
        }
    });
}
/// Where a file that was just put in the trash is: the newest entry that came from `path`.
fn trashed(path: &Path) -> PathBuf {
    let home = std::env::var("XDG_DATA_HOME").unwrap_or_else(|_| std::env::var("HOME").unwrap_or_default() + "/.local/share");
    let trash = Path::new(&home).join("Trash");
    let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let from = |info: &Path| {
        let text = std::fs::read_to_string(info).unwrap_or_default();
        let origin = text.lines().find_map(|l| l.strip_prefix("Path=")).and_then(obuntu_abi_foundation::foundation_ext::percent_decode);
        origin.is_some_and(|o| Path::new(&o) == path)
    };
    let infos = std::fs::read_dir(trash.join("info")).into_iter().flatten().flatten().map(|e| e.path());
    let newest = infos
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&name)) && from(p))
        .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok());
    match newest.as_deref().and_then(Path::file_stem) {
        Some(n) => trash.join("files").join(n),
        // Files on other disks go to a trash of that disk.
        None => trash.join("files").join(path.file_name().unwrap_or_default()),
    }
}

fn set_default(application: Id, kind: Option<String>, completion: Id) {
    let entry = path_of(application).and_then(|a| match is_bundle(&a) {
        true => entry_folders()
            .into_iter()
            .filter_map(|d| std::fs::read_dir(d).ok())
            .flatten()
            .flatten()
            .find(|e| bundle_of_entry(&e.path()).is_some_and(|b| b == a))
            .map(|e| e.file_name().to_string_lossy().into_owned()),
        false => a.file_name().map(|n| n.to_string_lossy().into_owned()),
    });
    let done = match (entry, kind) {
        (Some(e), Some(k)) => Command::new("xdg-mime").args(["default", &e, &k]).status().is_ok_and(|s| s.success()),
        _ => false,
    };
    if !completion.is_null() {
        let error = match done {
            true => std::ptr::null_mut(),
            false => objc_autorelease(nserror_new("NSCocoaErrorDomain", 256, "The application could not be made the default")),
        };
        call_block(completion as usize, &[error as u64]);
    }
}
extern "C-unwind" fn set_default_for_scheme(_: Id, _: Sel, application: Id, scheme: Id, completion: Id) {
    set_default(application, text(scheme).map(|s| format!("x-scheme-handler/{}", s.to_ascii_lowercase())), completion);
}
extern "C-unwind" fn set_default_for_file(_: Id, _: Sel, application: Id, file: Id, completion: Id) {
    set_default(application, address(file).and_then(|a| kind_of(&a, path_of(file).as_deref())), completion);
}
extern "C-unwind" fn set_default_for_type(_: Id, _: Sel, application: Id, kind: Id, completion: Id) {
    let mime = if kind.is_null() { None } else { text(send(kind, "preferredMIMEType", std::ptr::null_mut())) };
    set_default(application, mime, completion);
}

extern "C-unwind" fn is_file_package(_: Id, _: Sel, path: Id) -> bool {
    path_of(path).is_some_and(|p| obuntu_abi_foundation::uttypes::is_package(&p))
}

/// The picture of an icon the desktop's theme has under one of `names`, or null.
pub(crate) fn themed_icon(names: &[&str]) -> Id {
    names
        .iter()
        .find_map(|n| crate::appkit_ext::theme_icon_path(n))
        .map_or(std::ptr::null_mut(), |p| picture(Path::new(&p)))
}
fn picture(path: &Path) -> Id {
    let image = send(objc_getClass(c"NSImage".as_ptr()) as Id, "alloc", std::ptr::null_mut());
    let p = objc_autorelease(nsstring_from_str(&path.to_string_lossy()));
    objc_autorelease(send(image, "initWithContentsOfFile:", p))
}
fn bundle_icon(bundle: &Path) -> Option<PathBuf> {
    let b = send(objc_getClass(c"NSBundle".as_ptr()) as Id, "bundleWithPath:", objc_autorelease(nsstring_from_str(&bundle.to_string_lossy())));
    (!b.is_null()).then_some(())?;
    let key = objc_autorelease(nsstring_from_str("CFBundleIconFile"));
    let mut name = text(send(b, "objectForInfoDictionaryKey:", key))?;
    if !name.ends_with(".icns") {
        name += ".icns";
    }
    Some(bundle.join("Contents/Resources").join(name)).filter(|p| p.is_file())
}
extern "C-unwind" fn icon_for_file(_: Id, _: Sel, path: Id) -> Id {
    let Some(path) = path_of(path) else { return themed_icon(&["text-x-generic"]) };
    if let Some(icon) = bundle_icon(&path).filter(|_| is_bundle(&path)) {
        return picture(&icon);
    }
    let names = output("gio", &["info", "-a", "standard::icon", "--", &path.to_string_lossy()]).unwrap_or_default();
    let names = names.lines().find_map(|l| l.trim().strip_prefix("standard::icon:")).unwrap_or_default();
    let mut names: Vec<&str> = names.split(',').map(str::trim).filter(|n| !n.is_empty()).collect();
    names.push(if path.is_dir() { "folder" } else { "text-x-generic" });
    themed_icon(&names)
}
extern "C-unwind" fn icon_for_type(_: Id, _: Sel, kind: Id) -> Id {
    let mime = if kind.is_null() { None } else { text(send(kind, "preferredMIMEType", std::ptr::null_mut())) };
    let Some(mime) = mime else { return themed_icon(&["text-x-generic"]) };
    let general = format!("{}-x-generic", mime.split('/').next().unwrap_or_default());
    themed_icon(&[&mime.replace('/', "-"), &general, "text-x-generic"])
}

/// The name of a type, given its identifier, a file name ending or a `UTType`.
fn type_named(kind: Id) -> Option<String> {
    use obuntu_abi_foundation::uttypes;
    uttypes::id_of(kind).or_else(|| text(kind).and_then(|t| if t.contains('.') { Some(t) } else { uttypes::for_extension(&t) }))
}
extern "C-unwind" fn icon_for_file_type(this: Id, s: Sel, kind: Id) -> Id {
    icon_for_type(this, s, type_named(kind).map_or(std::ptr::null_mut(), |t| obuntu_abi_foundation::uttypes::uttype(&t)))
}
extern "C-unwind" fn type_of_file(_: Id, _: Sel, path: Id, error: *mut Id) -> Id {
    use obuntu_abi_foundation::support;
    match path_of(path).and_then(|p| obuntu_abi_foundation::uttypes::of_file(&p)) {
        Some(t) => support::text(&t),
        None => {
            const NO_FILE: isize = 260;
            if !error.is_null() {
                let e = obuntu_abi_foundation::extras::nserror_new("NSCocoaErrorDomain", NO_FILE, "The file could not be opened because there is no such file.");
                unsafe { *error = objc_autorelease(e) };
            }
            std::ptr::null_mut()
        }
    }
}
extern "C-unwind" fn type_conforms(_: Id, _: Sel, a: Id, b: Id) -> bool {
    matches!((text(a), text(b)), (Some(a), Some(b)) if obuntu_abi_foundation::uttypes::conforms(&a, &b))
}
extern "C-unwind" fn ending_of_type(_: Id, _: Sel, kind: Id) -> Id {
    use obuntu_abi_foundation::{support, uttypes};
    let e = text(kind).and_then(|k| uttypes::tags(&k, uttypes::EXTENSION).into_iter().next());
    e.map_or(std::ptr::null_mut(), |e| support::text(&e))
}
extern "C-unwind" fn ending_is_of(_: Id, _: Sel, ending: Id, kind: Id) -> bool {
    use obuntu_abi_foundation::uttypes;
    matches!((text(ending), text(kind)), (Some(e), Some(k)) if uttypes::tags(&k, uttypes::EXTENSION).iter().any(|t| t.eq_ignore_ascii_case(&e)))
}
extern "C-unwind" fn description_of_type(_: Id, _: Sel, kind: Id) -> Id {
    use obuntu_abi_foundation::{support, uttypes};
    text(kind).map_or(std::ptr::null_mut(), |k| support::send(uttypes::uttype(&k), "localizedDescription", &[]))
}

/// The desktop sees changes to files by itself.
extern "C-unwind" fn note_file_system_changed(_: Id, _: Sel, _: Id) {}

extern "C-unwind" fn new_configuration(class: Id, _: Sel) -> Id {
    objc_autorelease(send(send(class, "alloc", std::ptr::null_mut()), "init", std::ptr::null_mut()))
}

// --- Launch Services ---

const NOT_FOUND: i32 = -10814;
fn found(app: Option<PathBuf>, error: *mut Id) -> Id {
    if !error.is_null() {
        let e = if app.is_some() { std::ptr::null_mut() } else { nserror_new("NSOSStatusErrorDomain", NOT_FOUND as i64 as _, "No application knows this kind of document") };
        // SAFETY: the caller's variable.
        unsafe { *error = e };
    }
    app.map_or(std::ptr::null_mut(), |a| objc_retain(file_url(&a)))
}
extern "C" fn ls_app_for_url(url: Id, _roles: u32, error: *mut Id) -> Id {
    found(address(url).and_then(|a| application_for(&kind_of(&a, path_of(url).as_deref())?)), error)
}
extern "C" fn ls_app_for_type(kind: Id, _roles: u32, error: *mut Id) -> Id {
    let t = send(objc_getClass(c"UTType".as_ptr()) as Id, "typeWithIdentifier:", kind);
    let mime = if t.is_null() { None } else { text(send(t, "preferredMIMEType", std::ptr::null_mut())) };
    found(mime.and_then(|m| application_for(&m)), error)
}
extern "C" fn ls_open(url: Id, opened: *mut Id) -> i32 {
    let space = send(objc_getClass(c"NSWorkspace".as_ptr()) as Id, "sharedWorkspace", std::ptr::null_mut());
    if send(space, "openURL:", url) as usize & 0xff == 0 {
        return NOT_FOUND;
    }
    if !opened.is_null() {
        // SAFETY: the caller's variable.
        unsafe { *opened = ls_app_for_url(url, u32::MAX, std::ptr::null_mut()) };
    }
    0
}
/// Where the ending of a file's name begins; -1 when it has none.
extern "C" fn ls_extension(n: usize, name: *const u16, at: *mut isize) -> i32 {
    if name.is_null() || at.is_null() {
        return -50;
    }
    // SAFETY: a name of that many characters, and the caller's variable.
    unsafe {
        let s = std::slice::from_raw_parts(name, n);
        let dot = s.iter().rposition(|&c| c == b'.' as u16).filter(|&d| d > 0 && d + 1 < n && !s[d..].contains(&(b' ' as u16)));
        *at = dot.map_or(-1, |d| d as isize + 1);
    }
    0
}
pub fn symbols(syms: &mut std::collections::HashMap<&'static str, usize>) {
    type P = *const c_void;
    let all: [(&'static str, P); 4] = [
        ("_LSCopyDefaultApplicationURLForURL", ls_app_for_url as P),
        ("_LSCopyDefaultApplicationURLForContentType", ls_app_for_type as P),
        ("_LSOpenCFURLRef", ls_open as P),
        ("_LSGetExtensionInfo", ls_extension as P),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}

pub fn register() {
    let w = objc_getClass(c"NSWorkspace".as_ptr()) as *mut ObjcClass;
    for (selector, f) in [
        ("openURL:", open_url as *const c_void),
        ("openFile:", open_file as _),
        ("openFile:withApplication:", open_file_with as _),
        ("openURL:configuration:completionHandler:", open_url_configured as _),
        ("openURLs:withApplicationAtURL:configuration:completionHandler:", open_urls_with as _),
        ("openApplicationAtURL:configuration:completionHandler:", open_application as _),
        ("URLForApplicationToOpenURL:", application_to_open as _),
        ("URLsForApplicationsToOpenURL:", applications_to_open as _),
        ("URLForApplicationToOpenContentType:", application_to_open_type as _),
        ("URLForApplicationWithBundleIdentifier:", application_with_identifier as _),
        ("URLsForApplicationsWithBundleIdentifier:", applications_with_identifier as _),
        ("fullPathForApplication:", full_path_for_application as _),
        ("selectFile:inFileViewerRootedAtPath:", select_file as _),
        ("activateFileViewerSelectingURLs:", select_urls as _),
        ("recycleURLs:completionHandler:", recycle as _),
        ("setDefaultApplicationAtURL:toOpenURLsWithScheme:completionHandler:", set_default_for_scheme as _),
        ("setDefaultApplicationAtURL:toOpenFileAtURL:completionHandler:", set_default_for_file as _),
        ("setDefaultApplicationAtURL:toOpenContentType:completionHandler:", set_default_for_type as _),
        ("isFilePackageAtPath:", is_file_package as _),
        ("iconForFile:", icon_for_file as _),
        ("iconForContentType:", icon_for_type as _),
        ("iconForFileType:", icon_for_file_type as _),
        ("typeOfFile:error:", type_of_file as _),
        ("type:conformsToType:", type_conforms as _),
        ("preferredFilenameExtensionForType:", ending_of_type as _),
        ("filenameExtension:isValidForType:", ending_is_of as _),
        ("localizedDescriptionForType:", description_of_type as _),
        ("noteFileSystemChanged:", note_file_system_changed as _),
    ] {
        add_method(w, selector, f);
    }
    use props::Kind::{Copy, Int, Strong};
    let c = props::define_class("NSWorkspaceOpenConfiguration", obuntu_abi_objc::runtime::ns_object_class());
    add_class_method(c, "configuration", new_configuration as *const c_void);
    props::properties(c, Copy, &["arguments", "environment"]);
    props::properties(c, Strong, &["appleEvent"]);
    for (key, default) in [
        ("activates", 1),
        ("addsToRecentItems", 1),
        ("allowsRunningApplicationSubstitution", 1),
        ("createsNewApplicationInstance", 0),
        ("hides", 0),
        ("hidesOthers", 0),
        ("promptsUserIfNeeded", 1),
        ("requiresUniversalLinks", 0),
        ("architecture", 0),
    ] {
        props::property(c, key, Int, None, default);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_become_commands_of_the_desktop() {
        let line = |r: Request| {
            let c = r.command().unwrap();
            let args: Vec<_> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
            (Path::new(c.get_program()).file_name().unwrap().to_string_lossy().into_owned(), args)
        };
        let items = || vec!["https://example.org/?a=1&b".to_owned()];
        assert_eq!(line(Request { items: items(), ..Default::default() }), ("xdg-open".into(), items()));
        let (program, args) = line(Request { application: Some("/usr/share/applications/x.desktop".into()), items: items(), ..Default::default() });
        assert_eq!((program.as_str(), args[0].as_str(), args[2].as_str()), ("gio", "launch", items()[0].as_str()));
    }

    #[test]
    fn entries_of_mac_apps_name_their_bundle() {
        let dir = std::env::temp_dir().join(format!("omac-ws-{}", std::process::id()));
        let app = dir.join("Two Words.app");
        std::fs::create_dir_all(&app).unwrap();
        let entry = dir.join("e.desktop");
        std::fs::write(&entry, format!("[Desktop Entry]\nExec=\"/x/obuntu-mac-aot\" exec \"{}\" --arch arm64\nX-Obuntu-MacAOT=true\n", app.display())).unwrap();
        assert_eq!(bundle_of_entry(&entry), Some(app));
        std::fs::write(&entry, "[Desktop Entry]\nExec=firefox %u\n").unwrap();
        assert_eq!(bundle_of_entry(&entry), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_configuration_opens_in_front_unless_told_otherwise() {
        crate::init_appkit_classes();
        let c = send(objc_getClass(c"NSWorkspaceOpenConfiguration".as_ptr()) as Id, "configuration", std::ptr::null_mut());
        assert_eq!(send(c, "activates", std::ptr::null_mut()) as usize & 0xff, 1);
        send(c, "setActivates:", std::ptr::null_mut());
        assert_eq!(send(c, "activates", std::ptr::null_mut()) as usize & 0xff, 0);
    }
}
