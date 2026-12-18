//! CFBundle. The main bundle is the `.app` that contains the loaded executable
//! (`Foo.app/Contents/MacOS/<name>`), with Info.plist parsed by the property-list reader.

use super::{alloc_obj, header, release, retain, CFTypeRef, TYPE_BUNDLE};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[repr(C)]
struct Obj {
    _hdr: super::Header,
    root: PathBuf,
    info: CFTypeRef,
    identifier: CFTypeRef,
    executable: PathBuf,
}

static MAIN_EXE: Mutex<Option<PathBuf>> = Mutex::new(None);
static CACHE: Mutex<Option<(PathBuf, usize)>> = Mutex::new(None);
static BY_ID: Mutex<Vec<(String, usize)>> = Mutex::new(Vec::new());

#[cfg(test)]
pub(super) fn set_main_exe_for_tests(p: Option<PathBuf>) {
    *MAIN_EXE.lock().unwrap_or_else(|e| e.into_inner()) = p;
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn exe_path() -> Option<PathBuf> {
    if let Some(p) = MAIN_EXE.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return Some(p);
    }
    let (argc, argv, _, _) = crate::libsystem::init_args();
    if argc <= 0 || argv.is_null() {
        return None;
    }
    unsafe {
        let p = *argv;
        if p.is_null() {
            return None;
        }
        let s = std::ffi::CStr::from_ptr(p).to_string_lossy();
        if s.is_empty() { None } else { Some(PathBuf::from(s.as_ref())) }
    }
}

/// Where a bundle keeps its parts. App-style bundles use `Contents/`; a framework
/// root (`X.framework`) uses its current version (`Versions/Current`); a framework
/// version directory (`X.framework/Versions/A`) or a shallow bundle holds them directly.
pub(crate) fn content_dir(root: &Path) -> PathBuf {
    if root.join("Contents").is_dir() {
        return root.join("Contents");
    }
    let cur = root.join("Versions/Current");
    if cur.is_dir() {
        return cur;
    }
    root.to_path_buf()
}
pub(crate) fn resources_dir(root: &Path) -> PathBuf {
    let c = content_dir(root);
    let r = c.join("Resources");
    if r.is_dir() || c.ends_with("Contents") || root.join("Versions/Current").is_dir() {
        r
    } else {
        // Shallow/flat bundles (e.g. SwiftPM `Foo_Foo.bundle`) store resources directly at root.
        c
    }
}
fn info_plist_path(root: &Path) -> PathBuf {
    let c = content_dir(root);
    if c.ends_with("Contents") {
        c.join("Info.plist")
    } else if c.join("Resources/Info.plist").is_file() {
        c.join("Resources/Info.plist")
    } else if c.join("Info.plist").is_file() {
        c.join("Info.plist")
    } else {
        c.join("Resources/Info.plist")
    }
}
fn exe_dir(root: &Path) -> PathBuf {
    let c = content_dir(root);
    if c.ends_with("Contents") { c.join("MacOS") } else { c }
}

/// Derive the enclosing `.framework`, `.bundle`, `.plugin`, `.xpc`, or `.app` bundle
/// directory for a loaded Mach-O binary path.
pub(crate) fn bundle_root_from_image(img: &Path) -> PathBuf {
    let mut cur = img.parent();
    while let Some(dir) = cur {
        if let Some(ext) = dir.extension().and_then(|e| e.to_str()) {
            if matches!(ext, "framework" | "bundle" | "app" | "appex" | "xpc" | "plugin" | "kext") {
                return dir.to_path_buf();
            }
        }
        cur = dir.parent();
    }
    bundle_root_from_exe(img)
}

fn bundle_root_from_exe(exe: &Path) -> PathBuf {
    if let Some(macos) = exe.parent() {
        if macos.file_name().is_some_and(|n| n == "MacOS") {
            if let Some(contents) = macos.parent() {
                if contents.file_name().is_some_and(|n| n == "Contents") {
                    if let Some(app) = contents.parent() {
                        return app.to_path_buf();
                    }
                }
            }
        }
    }
    exe.parent().unwrap_or(exe).to_path_buf()
}

fn load_info(root: &Path) -> (CFTypeRef, CFTypeRef) {
    let path = info_plist_path(root);
    let bytes = std::fs::read(&path).unwrap_or_default();
    if bytes.is_empty() {
        let empty = super::dict::create_typed(&[], &[]);
        return (empty, std::ptr::null());
    }
    let value = super::plist::parse_bytes(&bytes).unwrap_or(super::plist::PValue::Dict(Vec::new()));
    let info = super::plist::to_cf(&value, false, false);
    let id = super::dict::get(info, super::string::immortal("CFBundleIdentifier"));
    let id = if super::type_id(id) == super::TYPE_STRING as usize { retain(id) } else { std::ptr::null() };
    (info, id)
}

fn executable_from(root: &Path, info: CFTypeRef, fallback: &Path) -> PathBuf {
    let key = super::string::immortal("CFBundleExecutable");
    let name = super::dict::get(info, key);
    if let Some(n) = super::string::to_string(name) {
        if !n.is_empty() {
            return exe_dir(root).join(n);
        }
    }
    if fallback.starts_with(root) {
        fallback.to_path_buf()
    } else {
        exe_dir(root)
    }
}

fn make_bundle(root: PathBuf, exe: &Path) -> CFTypeRef {
    let (info, identifier) = load_info(&root);
    let executable = executable_from(&root, info, exe);
    let p = alloc_obj(Obj { _hdr: header(TYPE_BUNDLE, false, false), root, info, identifier, executable }) as CFTypeRef;
    if let Some(id) = super::string::to_string(identifier) {
        BY_ID.lock().unwrap_or_else(|e| e.into_inner()).push((id, p as usize));
    }
    p
}

fn obj(p: CFTypeRef) -> Option<&'static Obj> {
    if super::type_id(p) != TYPE_BUNDLE as usize {
        return None;
    }
    Some(unsafe { &*(p as *const Obj) })
}

pub(super) fn current_exe() -> Option<PathBuf> {
    exe_path()
}

pub(super) fn main_identifier() -> Option<String> {
    let b = main_bundle();
    obj(b).and_then(|o| super::string::to_string(o.identifier))
}

fn main_bundle() -> CFTypeRef {
    let Some(exe) = exe_path() else { return std::ptr::null() };
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((path, ptr)) = cache.as_ref() {
        if path == &exe {
            return *ptr as CFTypeRef;
        }
        release(*ptr as CFTypeRef);
    }
    let root = bundle_root_from_exe(&exe);
    let p = make_bundle(root, &exe);
    *cache = Some((exe, p as usize));
    p
}

pub(super) fn describe(p: CFTypeRef) -> String {
    obj(p)
        .map(|o| format!("<CFBundle {}>", o.root.display()))
        .unwrap_or_else(|| "<CFBundle>".into())
}

pub(super) fn destroy(p: CFTypeRef) {
    let o = unsafe { Box::from_raw(p as *mut Obj) };
    if let Some(id) = super::string::to_string(o.identifier) {
        BY_ID.lock().unwrap_or_else(|e| e.into_inner()).retain(|(k, ptr)| *k != id || *ptr != p as usize);
    }
    release(o.info);
    if !o.identifier.is_null() {
        release(o.identifier);
    }
}

fn file_url(path: &Path) -> CFTypeRef {
    let s = super::string::from_str(&path.display().to_string());
    let url = unsafe { super::url::cf_url_create_with_fs_path(std::ptr::null(), s, 0, path.is_dir() as u8) };
    release(s);
    url
}

fn resource_file(root: &Path, name: &str, typ: Option<&str>, sub: Option<&str>) -> Option<PathBuf> {
    let resources = resources_dir(root);
    let file = match typ {
        Some(t) if !t.is_empty() && !name.ends_with(&format!(".{t}")) => format!("{name}.{t}"),
        _ => name.to_string(),
    };
    let mut cands = Vec::new();
    let collect_lprojs = |base: &Path, out: &mut Vec<PathBuf>| {
        if let Ok(rd) = std::fs::read_dir(base) {
            let mut lproj = Vec::new();
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().is_some_and(|x| x == "lproj") {
                    lproj.push(p.join(&file));
                }
            }
            lproj.sort_by_key(|p| {
                let n = p.parent().and_then(|d| d.file_name()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                if n == "en.lproj" || n == "English.lproj" {
                    0
                } else if n.starts_with("en") {
                    1
                } else if n == "Base.lproj" {
                    2
                } else {
                    3
                }
            });
            out.extend(lproj);
        }
    };
    if let Some(sub) = sub {
        let sub = sub.trim_start_matches('/');
        if sub.is_empty() {
            cands.push(resources.join(&file));
            collect_lprojs(&resources, &mut cands);
        } else {
            let sub_dir = resources.join(sub);
            cands.push(sub_dir.join(&file));
            collect_lprojs(&sub_dir, &mut cands);
            // Also check `<loc>.lproj/<sub>/<file>` (macOS localized subdirectory convention).
            if let Ok(rd) = std::fs::read_dir(&resources) {
                for e in rd.flatten() {
                    let p = e.path();
                    if p.extension().is_some_and(|x| x == "lproj") {
                        cands.push(p.join(sub).join(&file));
                    }
                }
            }
            if resources != root {
                cands.push(root.join(sub).join(&file));
            }
        }
    } else {
        cands.push(resources.join(&file));
        collect_lprojs(&resources, &mut cands);
        if resources != root {
            cands.push(root.join(&file));
        }
    }
    // Use `.exists()` rather than `.is_file()` because nested `.bundle` / `.lproj` resources are directories.
    cands.into_iter().find(|p| p.exists())
}

fn bundle_key(text: &'static str) -> u64 {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use std::sync::atomic::AtomicU64;
    static MAP: OnceLock<Mutex<HashMap<&'static str, &'static AtomicU64>>> = OnceLock::new();
    let map = MAP.get_or_init(|| Mutex::new(HashMap::new()));
    let mut g = map.lock().unwrap_or_else(|e| e.into_inner());
    let cell = if let Some(c) = g.get(text) {
        *c
    } else {
        let cell: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(0)));
        g.insert(text, cell);
        cell
    };
    let obj = super::string::immortal(text);
    super::export_cell(cell, obj)
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    match n {
        "CFBundleGetTypeID" => Some(cf_bundle_get_type_id as u64),
        "CFBundleGetMainBundle" => Some(cf_bundle_get_main_bundle as u64),
        "CFBundleCreate" => Some(cf_bundle_create as u64),
        "CFBundleGetBundleWithIdentifier" => Some(cf_bundle_get_with_identifier as u64),
        "CFBundleCopyBundleURL" => Some(cf_bundle_copy_bundle_url as u64),
        "CFBundleCopyResourcesDirectoryURL" => Some(cf_bundle_copy_resources_url as u64),
        "CFBundleCopyResourceURL" => Some(cf_bundle_copy_resource_url as u64),
        "CFBundleCopyExecutableURL" => Some(cf_bundle_copy_executable_url as u64),
        "CFBundleGetIdentifier" => Some(cf_bundle_get_identifier as u64),
        "CFBundleGetInfoDictionary" => Some(cf_bundle_get_info_dictionary as u64),
        "CFBundleCopyInfoDictionaryInDirectory" => Some(cf_bundle_copy_info_dict_in_dir as u64),
        "CFBundleGetValueForInfoDictionaryKey" => Some(cf_bundle_get_info_value as u64),
        "kCFBundleIdentifierKey" => Some(bundle_key("CFBundleIdentifier")),
        "kCFBundleNameKey" => Some(bundle_key("CFBundleName")),
        "kCFBundleVersionKey" => Some(bundle_key("CFBundleVersion")),
        "kCFBundleShortVersionStringKey" => Some(bundle_key("CFBundleShortVersionString")),
        "kCFBundleExecutableKey" => Some(bundle_key("CFBundleExecutable")),
        "kCFBundleInfoDictionaryVersionKey" => Some(bundle_key("CFBundleInfoDictionaryVersion")),
        "kCFBundleDevelopmentRegionKey" => Some(bundle_key("CFBundleDevelopmentRegion")),
        "kCFBundleLocalizationsKey" => Some(bundle_key("CFBundleLocalizations")),
        "_kCFBundleNumericVersionKey" => Some(bundle_key("CFBundleNumericVersion")),
        "_kCFBundlePackageTypeKey" => Some(bundle_key("CFBundlePackageType")),
        "_kCFBundleSignatureKey" => Some(bundle_key("CFBundleSignature")),
        "_kCFBundleDisplayNameKey" => Some(bundle_key("CFBundleDisplayName")),
        "CFBundleGetFunctionPointerForName" => Some(cf_bundle_get_function_pointer as u64),
        "CFBundleGetFunctionPointersForNames" => Some(cf_bundle_get_function_pointers as u64),
        "CFBundleGetDataPointerForName" => Some(cf_bundle_get_function_pointer as u64),
        "CFBundleGetDataPointersForNames" => Some(cf_bundle_get_function_pointers as u64),
        "CFBundleLoadExecutable" => Some(cf_bundle_load_executable as u64),
        "CFBundleLoadExecutableAndReturnError" => Some(cf_bundle_load_executable_err as u64),
        "CFBundlePreflightExecutable" => Some(cf_bundle_preflight as u64),
        "CFBundleIsExecutableLoaded" => Some(cf_bundle_is_loaded as u64),
        "CFBundleUnloadExecutable" => Some(cf_bundle_unload as u64),
        "CFBundleGetPackageInfo" => Some(cf_bundle_get_package_info as u64),
        "CFBundleGetVersionNumber" => Some(cf_bundle_get_version_number as u64),
        "CFBundleGetDevelopmentRegion" => Some(cf_bundle_get_development_region as u64),
        "CFBundleCopyPrivateFrameworksURL" => Some(cf_bundle_copy_private_frameworks_url as u64),
        "CFBundleCopySupportFilesDirectoryURL" => Some(cf_bundle_copy_support_url as u64),
        "CFBundleCopyAuxiliaryExecutableURL" => Some(cf_bundle_copy_aux_exe_url as u64),
        "CFBundleGetLocalInfoDictionary" => Some(cf_bundle_get_info_dictionary as u64),
        "CFBundleCopyBundleLocalizations" => Some(cf_bundle_copy_localizations as u64),
        "CFBundleCopyPreferredLocalizationsFromArray" => Some(cf_bundle_preferred_localizations as u64),
        "CFBundleCopyLocalizedString" => Some(cf_bundle_copy_localized_string as u64),
        _ => None,
    }
}

pub(super) unsafe extern "C" fn cf_bundle_get_type_id() -> usize {
    TYPE_BUNDLE as usize
}
pub(super) unsafe extern "C" fn cf_bundle_get_main_bundle() -> CFTypeRef {
    main_bundle()
}
pub(super) unsafe extern "C" fn cf_bundle_create(_a: CFTypeRef, url: CFTypeRef) -> CFTypeRef {
    let Some(path) = super::url::fs_path(url) else { return std::ptr::null() };
    let root = PathBuf::from(path);
    // On macOS CFBundleCreate / -[NSBundle initWithURL:] returns NULL if the bundle directory
    // does not exist; SwiftPM's Bundle.module relies on nil to advance through candidate paths.
    if !root.is_dir() {
        return std::ptr::null();
    }
    let exe = exe_dir(&root);
    make_bundle(root, &exe)
}
pub(super) unsafe extern "C" fn cf_bundle_get_with_identifier(id: CFTypeRef) -> CFTypeRef {
    let Some(want) = super::string::to_string(id) else { return std::ptr::null() };
    let main = main_bundle();
    if obj(main).and_then(|o| super::string::to_string(o.identifier)).as_deref() == Some(want.as_str()) {
        return main;
    }
    if let Some(p) = BY_ID.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(k, _)| k == &want).map(|(_, p)| *p) {
        return p as CFTypeRef;
    }
    // Check loaded frameworks/bundles lazily so CFBundleGetBundleWithIdentifier finds embedded frameworks.
    for img in crate::loader::loaded_image_paths() {
        let root = bundle_root_from_image(Path::new(&img));
        if root.is_dir() {
            let (info, ident) = load_info(&root);
            let matches = super::string::to_string(ident).as_deref() == Some(want.as_str());
            release(info);
            if !ident.is_null() { release(ident); }
            if matches {
                let exe = exe_dir(&root);
                return make_bundle(root, &exe);
            }
        }
    }
    std::ptr::null()
}
pub(super) unsafe extern "C" fn cf_bundle_copy_bundle_url(b: CFTypeRef) -> CFTypeRef {
    obj(b).map(|o| file_url(&o.root)).unwrap_or(std::ptr::null())
}
pub(super) unsafe extern "C" fn cf_bundle_copy_resources_url(b: CFTypeRef) -> CFTypeRef {
    obj(b).map(|o| file_url(&resources_dir(&o.root))).unwrap_or(std::ptr::null())
}
pub(super) unsafe extern "C" fn cf_bundle_copy_resource_url(b: CFTypeRef, name: CFTypeRef, typ: CFTypeRef, sub: CFTypeRef) -> CFTypeRef {
    let Some(o) = obj(b) else { return std::ptr::null() };
    let Some(name) = super::string::to_string(name) else { return std::ptr::null() };
    let typ = super::string::to_string(typ);
    let sub = super::string::to_string(sub);
    match resource_file(&o.root, &name, typ.as_deref(), sub.as_deref()) {
        Some(p) => file_url(&p),
        None => std::ptr::null(),
    }
}
pub(super) unsafe extern "C" fn cf_bundle_copy_executable_url(b: CFTypeRef) -> CFTypeRef {
    obj(b).map(|o| file_url(&o.executable)).unwrap_or(std::ptr::null())
}
pub(super) unsafe extern "C" fn cf_bundle_get_identifier(b: CFTypeRef) -> CFTypeRef {
    obj(b).map(|o| o.identifier).unwrap_or(std::ptr::null())
}
pub(super) unsafe extern "C" fn cf_bundle_get_info_dictionary(b: CFTypeRef) -> CFTypeRef {
    obj(b).map(|o| o.info).unwrap_or(std::ptr::null())
}
pub(super) unsafe extern "C" fn cf_bundle_copy_info_dict_in_dir(url: CFTypeRef) -> CFTypeRef {
    if url.is_null() {
        return std::ptr::null();
    }
    let b = cf_bundle_create(std::ptr::null(), url);
    if b.is_null() {
        return std::ptr::null();
    }
    let dict = obj(b).map(|o| retain(o.info)).unwrap_or(std::ptr::null());
    release(b);
    dict
}
pub(super) unsafe extern "C" fn cf_bundle_get_info_value(b: CFTypeRef, key: CFTypeRef) -> CFTypeRef {
    let Some(o) = obj(b) else { return std::ptr::null() };
    super::dict::get(o.info, key)
}

static LOADED: Mutex<Vec<(PathBuf, u64)>> = Mutex::new(Vec::new());

/// Map the bundle's executable (dyld-style) and return the loader handle.
fn load_exe(o: &Obj) -> Result<u64, String> {
    if let Some((_, h)) = LOADED.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(p, _)| *p == o.executable) {
        return Ok(*h);
    }
    if !o.executable.is_file() {
        return Err(format!("{}: no executable", o.executable.display()));
    }
    let h = crate::loader::dlopen_mac(&o.executable.display().to_string())?;
    LOADED.lock().unwrap_or_else(|e| e.into_inner()).push((o.executable.clone(), h));
    Ok(h)
}
fn symbol(o: &Obj, name: CFTypeRef) -> u64 {
    let Some(n) = super::string::to_string(name) else { return 0 };
    match load_exe(o) {
        Ok(h) => crate::loader::dlsym_mac(h, &n).unwrap_or(0),
        Err(_) => 0,
    }
}
/// `CFBundleGetFunctionPointerForName`: dlsym into the bundle's Mac image (loaded on demand).
pub(super) unsafe extern "C" fn cf_bundle_get_function_pointer(b: CFTypeRef, name: CFTypeRef) -> *const std::ffi::c_void {
    obj(b).map(|o| symbol(o, name)).unwrap_or(0) as *const std::ffi::c_void
}
pub(super) unsafe extern "C" fn cf_bundle_get_function_pointers(b: CFTypeRef, names: CFTypeRef, out: *mut u64) {
    if out.is_null() {
        return;
    }
    let Some(o) = obj(b) else { return };
    for (i, n) in super::bridge::arr_values(names).into_iter().enumerate() {
        unsafe { *out.add(i) = symbol(o, n) };
    }
}
pub(super) unsafe extern "C" fn cf_bundle_load_executable(b: CFTypeRef) -> u8 {
    u8::from(obj(b).map(|o| load_exe(o).is_ok()).unwrap_or(false))
}
pub(super) unsafe extern "C" fn cf_bundle_load_executable_err(b: CFTypeRef, err: *mut CFTypeRef) -> u8 {
    let r = obj(b).map(load_exe).unwrap_or_else(|| Err("not a bundle".into()));
    if let Err(e) = &r {
        if !err.is_null() {
            let key = super::bridge::err_key_desc();
            let msg = super::string::from_str(e);
            let info = super::bridge::dict_from(&[key], &[msg], false);
            unsafe { *err = super::bridge::err_new(super::bridge::err_cocoa(), 3587, info) };
            release(msg);
            release(info);
        }
    }
    u8::from(r.is_ok())
}
pub(super) unsafe extern "C" fn cf_bundle_preflight(b: CFTypeRef, _err: *mut CFTypeRef) -> u8 {
    u8::from(obj(b).map(|o| o.executable.is_file()).unwrap_or(false))
}
pub(super) unsafe extern "C" fn cf_bundle_is_loaded(b: CFTypeRef) -> u8 {
    let Some(o) = obj(b) else { return 0 };
    if main_bundle() == b {
        return 1;
    }
    u8::from(LOADED.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(p, _)| *p == o.executable))
}
pub(super) unsafe extern "C" fn cf_bundle_unload(_b: CFTypeRef) {
    // Mac images stay mapped for the life of the process (as dyld does for most images).
}

fn four_cc(s: &str) -> u32 {
    let mut b = [b'?'; 4];
    for (i, c) in s.bytes().take(4).enumerate() {
        b[i] = c;
    }
    u32::from_be_bytes(b)
}
/// Package type and creator: `Contents/PkgInfo` (8 bytes) or `CFBundlePackageType` /
/// `CFBundleSignature`; `????` when unknown. `.framework` bundles are `FMWK`.
pub(super) fn package_info(o: &Obj) -> (u32, u32) {
    if let Ok(d) = std::fs::read(content_dir(&o.root).join("PkgInfo")) {
        if d.len() >= 8 {
            return (u32::from_be_bytes([d[0], d[1], d[2], d[3]]), u32::from_be_bytes([d[4], d[5], d[6], d[7]]));
        }
    }
    let get = |k: &str| super::string::to_string(super::dict::get(o.info, super::string::immortal(k)));
    let typ = get("CFBundlePackageType").unwrap_or_else(|| {
        match o.root.extension().and_then(|e| e.to_str()) {
            Some("app") => "APPL".into(),
            Some("framework") => "FMWK".into(),
            _ => "BNDL".into(),
        }
    });
    let sig = get("CFBundleSignature").unwrap_or_else(|| "????".into());
    (four_cc(&typ), four_cc(&sig))
}
pub(super) unsafe extern "C" fn cf_bundle_get_package_info(b: CFTypeRef, typ: *mut u32, creator: *mut u32) {
    let (t, c) = obj(b).map(package_info).unwrap_or((four_cc("BNDL"), four_cc("????")));
    if !typ.is_null() {
        unsafe { *typ = t };
    }
    if !creator.is_null() {
        unsafe { *creator = c };
    }
}
/// `CFBundleGetVersionNumber`: the 'vers' resource encoding of `CFBundleVersion`
/// (major.minor.bugfix, stage and build), as CFBundle computes it.
pub(super) fn version_number(v: &str) -> u32 {
    let mut nums = v.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).map(|s| s.parse::<u32>().unwrap_or(0));
    let major = nums.next().unwrap_or(0).min(99);
    let minor = nums.next().unwrap_or(0).min(9);
    let fix = nums.next().unwrap_or(0).min(9);
    let bcd = ((major / 10) << 4 | (major % 10)) << 24 | (minor << 20) | (fix << 16);
    bcd | (0x80 << 8) // release stage, build 0
}
pub(super) unsafe extern "C" fn cf_bundle_get_version_number(b: CFTypeRef) -> u32 {
    let Some(o) = obj(b) else { return 0 };
    let v = super::dict::get(o.info, super::string::immortal("CFBundleVersion"));
    if let Some(n) = super::bridge::num_as_i64(v) {
        return n as u32;
    }
    super::string::to_string(v).map(|s| version_number(&s)).unwrap_or(0)
}
pub(super) unsafe extern "C" fn cf_bundle_get_development_region(b: CFTypeRef) -> CFTypeRef {
    let Some(o) = obj(b) else { return std::ptr::null() };
    let v = super::dict::get(o.info, super::string::immortal("CFBundleDevelopmentRegion"));
    if v.is_null() { super::string::immortal("en") } else { v }
}
pub(super) unsafe extern "C" fn cf_bundle_copy_private_frameworks_url(b: CFTypeRef) -> CFTypeRef {
    obj(b).map(|o| file_url(&content_dir(&o.root).join("Frameworks"))).unwrap_or(std::ptr::null())
}
pub(super) unsafe extern "C" fn cf_bundle_copy_support_url(b: CFTypeRef) -> CFTypeRef {
    obj(b).map(|o| file_url(&content_dir(&o.root))).unwrap_or(std::ptr::null())
}
pub(super) unsafe extern "C" fn cf_bundle_copy_aux_exe_url(b: CFTypeRef, name: CFTypeRef) -> CFTypeRef {
    let (Some(o), Some(n)) = (obj(b), super::string::to_string(name)) else { return std::ptr::null() };
    let p = exe_dir(&o.root).join(n);
    if p.exists() { file_url(&p) } else { std::ptr::null() }
}
fn localizations(o: &Obj) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(resources_dir(&o.root)) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "lproj") {
                if let Some(s) = p.file_stem().and_then(|s| s.to_str()) {
                    out.push(if s == "English" { "en".into() } else { s.to_string() });
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}
pub(super) unsafe extern "C" fn cf_bundle_copy_localizations(b: CFTypeRef) -> CFTypeRef {
    let names = obj(b).map(localizations).unwrap_or_default();
    let strs: Vec<CFTypeRef> = names.iter().map(|s| super::string::from_str(s)).collect();
    let a = super::bridge::arr_new(&strs, false);
    strs.into_iter().for_each(release);
    a
}
/// Pick the user's language (from `LANG`) when the bundle has it, else `en`, else the first.
pub(super) unsafe extern "C" fn cf_bundle_preferred_localizations(arr: CFTypeRef) -> CFTypeRef {
    let vals = super::bridge::arr_values(arr);
    let names: Vec<String> = vals.iter().filter_map(|v| super::string::to_string(*v)).collect();
    let lang = std::env::var("LANG").unwrap_or_default();
    let lang = lang.split(['.', '@']).next().unwrap_or("").replace('_', "-");
    let short = lang.split('-').next().unwrap_or("").to_string();
    let pick = names
        .iter()
        .find(|n| n.replace('_', "-") == lang)
        .or_else(|| names.iter().find(|n| !short.is_empty() && **n == short))
        .or_else(|| names.iter().find(|n| *n == "en" || *n == "English" || n.starts_with("en")))
        .or_else(|| names.first())
        .cloned();
    let strs: Vec<CFTypeRef> = pick.iter().map(|s| super::string::from_str(s)).collect();
    let a = super::bridge::arr_new(&strs, false);
    strs.into_iter().for_each(release);
    a
}
/// `CFBundleCopyLocalizedString`: looks the key up in `<table>.strings` (default
/// `Localizable`), falling back to the value, then the key.
pub(super) unsafe extern "C" fn cf_bundle_copy_localized_string(b: CFTypeRef, key: CFTypeRef, value: CFTypeRef, table: CFTypeRef) -> CFTypeRef {
    let fallback = || {
        let v = if !value.is_null() && super::bridge::str_len(value) > 0 { value } else { key };
        retain(v)
    };
    let (Some(o), Some(k)) = (obj(b), super::string::to_string(key)) else { return fallback() };
    let table = super::string::to_string(table).unwrap_or_else(|| "Localizable".into());
    let Some(path) = resource_file(&o.root, &table, Some("strings"), None) else { return fallback() };
    let bytes = std::fs::read(path).unwrap_or_default();
    let Ok(pv) = super::plist::parse_bytes(&bytes) else { return fallback() };
    let d = super::plist::to_cf(&pv, false, false);
    let k_cf = super::string::from_str(&k);
    let v = super::dict::get(d, k_cf);
    let out = if super::type_id(v) == super::TYPE_STRING as usize { retain(v) } else { fallback() };
    release(k_cf);
    release(d);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_bundle_reads_info_and_resource() {
        let dir = std::env::temp_dir().join(format!("obuntu-cf-bundle-{}", std::process::id()));
        let root = dir.join("Demo.app");
        let macos = root.join("Contents/MacOS");
        let res = root.join("Contents/Resources");
        std::fs::create_dir_all(&macos).unwrap();
        std::fs::create_dir_all(res.join("en.lproj")).unwrap();
        let exe = macos.join("demo");
        std::fs::write(&exe, b"#!/bin/sh\n").unwrap();
        let plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.example.demo</string>
<key>CFBundleExecutable</key><string>demo</string>
<key>CFBundleName</key><string>Demo</string>
</dict></plist>"#;
        std::fs::write(root.join("Contents/Info.plist"), plist).unwrap();
        std::fs::write(res.join("hello.txt"), b"hi").unwrap();
        std::fs::write(res.join("en.lproj/Localizable.strings"), b"").unwrap();
        set_main_exe_for_tests(Some(exe));
        let b = unsafe { cf_bundle_get_main_bundle() };
        assert_eq!(super::super::string::to_string(unsafe { cf_bundle_get_identifier(b) }).as_deref(), Some("com.example.demo"));
        let name = super::super::string::from_str("CFBundleName");
        assert_eq!(super::super::string::to_string(unsafe { cf_bundle_get_info_value(b, name) }).as_deref(), Some("Demo"));
        let res_name = super::super::string::from_str("hello");
        let res_type = super::super::string::from_str("txt");
        let url = unsafe { cf_bundle_copy_resource_url(b, res_name, res_type, std::ptr::null()) };
        let path = super::super::url::fs_path(url).unwrap();
        assert!(path.ends_with("hello.txt"), "{path}");
        let loc = super::super::string::from_str("Localizable");
        let strings = super::super::string::from_str("strings");
        let loc_url = unsafe { cf_bundle_copy_resource_url(b, loc, strings, std::ptr::null()) };
        assert!(super::super::url::fs_path(loc_url).unwrap().contains("en.lproj"));
        assert_eq!(
            unsafe { cf_bundle_get_with_identifier(unsafe { cf_bundle_get_identifier(b) }) },
            b
        );
        let _ = std::fs::remove_dir_all(&dir);
        set_main_exe_for_tests(None);
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    #[test]
    fn framework_and_app_layouts() {
        let base = std::env::temp_dir().join(format!("obuntu-mac-bundle-{}", std::process::id()));
        let fw = base.join("Foo.framework");
        std::fs::create_dir_all(fw.join("Versions/A/Resources")).unwrap();
        std::fs::write(fw.join("Versions/A/Resources/icudtl.dat"), b"x").unwrap();
        std::os::unix::fs::symlink("A", fw.join("Versions/Current")).unwrap();
        // framework root follows Versions/Current; the version dir holds Resources directly
        assert!(resources_dir(&fw).join("icudtl.dat").is_file());
        assert!(resources_dir(&fw.join("Versions/A")).join("icudtl.dat").is_file());
        assert!(resource_file(&fw.join("Versions/A"), "icudtl", Some("dat"), None).is_some());
        let app = base.join("Bar.app");
        std::fs::create_dir_all(app.join("Contents/Resources")).unwrap();
        assert_eq!(resources_dir(&app), app.join("Contents/Resources"));
        // Flat SwiftPM .bundle directory
        let flat = base.join("Assets_Assets.bundle");
        std::fs::create_dir_all(flat.join("CompressedStrings")).unwrap();
        std::fs::write(flat.join("CompressedStrings/en.json.lzfse"), b"lzfse").unwrap();
        assert_eq!(resources_dir(&flat), flat);
        assert!(resource_file(&flat, "en.json", Some("lzfse"), Some("CompressedStrings")).is_some());
        // CFBundleCreate must return NULL for a non-existent path
        let missing_s = super::super::string::from_str(&base.join("DoesNotExist.bundle").display().to_string());
        let missing_u = unsafe { super::super::url::cf_url_create_with_fs_path(std::ptr::null(), missing_s, 0, 1) };
        assert!(unsafe { cf_bundle_create(std::ptr::null(), missing_u) }.is_null());
        super::super::release(missing_u);
        super::super::release(missing_s);
        let _ = std::fs::remove_dir_all(&base);
    }
}
