//! Foundation system classes: `NSBundle`, `NSFileManager`, `NSUserDefaults`, `NSProcessInfo`
//! (with `NSURL`/`NSURLComponents`/`NSDate` re-exported from `url_date`).

pub use crate::url_date::{nsurl_file_path, nsurl_from_string, UrlData};

use crate::collections::{
    nsarray_from_vec, nsdata_from_bytes, nsdict_from_pairs, nsnumber_bool, nsnumber_double,
    nsnumber_int, nsnumber_to_val,
};
use crate::payload::{
    add_class_method, add_method, alloc_with_payload, define_class, payload_init_if_null,
    payload_ref, pin_immortal, set_payload,
};
use crate::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::runtime::{
    class_createInstance, class_respondsToSelector, objc_getClass, objc_msgSend,
    objc_opt_isKindOfClass, objc_release, objc_retain, object_getClass, ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[repr(C)]
struct DlInfo {
    dli_fname: *const c_char,
    dli_fbase: *mut c_void,
    dli_sname: *const c_char,
    dli_saddr: *mut c_void,
}

unsafe extern "C" {
    fn dladdr(addr: *const c_void, info: *mut DlInfo) -> c_int;
}

static NS_BUNDLE_CLS: OnceLock<usize> = OnceLock::new();
static NS_FM_CLS: OnceLock<usize> = OnceLock::new();
static NS_DEFAULTS_CLS: OnceLock<usize> = OnceLock::new();
static NS_PROCINFO_CLS: OnceLock<usize> = OnceLock::new();

static MAIN_BUNDLE_SINGLETON: OnceLock<usize> = OnceLock::new();
static DEFAULT_FM_SINGLETON: OnceLock<usize> = OnceLock::new();
static STD_DEFAULTS_SINGLETON: OnceLock<usize> = OnceLock::new();
static PROCINFO_SINGLETON: OnceLock<usize> = OnceLock::new();

// --- NSBundle ---

static MAIN_EXEC_PATH: OnceLock<Mutex<String>> = OnceLock::new();
static LOADED_IMAGES: OnceLock<Mutex<Vec<(usize, usize, String)>>> = OnceLock::new();

/// Inform Foundation's `[NSBundle mainBundle]` of the active Mach-O executable path
/// (called by the runtime linker before running constructors or `LC_MAIN`).
pub fn set_main_bundle_executable(exec_path: &Path) {
    let s = exec_path.to_string_lossy().into_owned();
    *MAIN_EXEC_PATH.get_or_init(|| Mutex::new(String::new())).lock().unwrap() = s;
}

/// Register a loaded Mach-O image's virtual address range `[start, end)` and on-disk path
/// so `+[NSBundle bundleForClass:]` can resolve `.framework` / `.app` / `.bundle` bundles accurately.
pub fn register_image_range(start: usize, end: usize, path: &str) {
    if start >= end || path.is_empty() {
        return;
    }
    let mut list = LOADED_IMAGES.get_or_init(|| Mutex::new(Vec::new())).lock().unwrap();
    if let Some(existing) = list.iter_mut().find(|(s, e, _)| *s == start && *e == end) {
        existing.2 = path.to_owned();
    } else {
        list.push((start, end, path.to_owned()));
    }
}

fn enclosing_bundle_dir(image_path: &Path) -> Option<PathBuf> {
    for anc in image_path.ancestors() {
        if let Some(ext) = anc.extension().and_then(|e| e.to_str()) {
            if matches!(ext, "framework" | "app" | "bundle" | "plugin" | "appex" | "xpc") {
                return Some(anc.to_path_buf());
            }
        }
    }
    None
}

fn lookup_image_path_for_addr(addr: usize) -> Option<String> {
    if addr < 0x1000 {
        return None;
    }
    if let Some(m) = LOADED_IMAGES.get() {
        let list = m.lock().unwrap();
        if let Some((_, _, path)) = list.iter().find(|(s, e, _)| addr >= *s && addr < *e) {
            return Some(path.clone());
        }
    }
    let mut info = DlInfo {
        dli_fname: std::ptr::null(),
        dli_fbase: std::ptr::null_mut(),
        dli_sname: std::ptr::null(),
        dli_saddr: std::ptr::null_mut(),
    };
    if unsafe { dladdr(addr as *const c_void, &mut info) } != 0 && !info.dli_fname.is_null() {
        let s = unsafe { CStr::from_ptr(info.dli_fname).to_string_lossy().into_owned() };
        if !s.is_empty() {
            return Some(s);
        }
    }
    None
}

fn parse_info_plist_full(plist_path: &Path) -> (HashMap<String, String>, *mut c_void) {
    let mut map = HashMap::new();
    let Ok(bytes) = std::fs::read(plist_path) else {
        return (map, nsdict_from_pairs(Vec::new()));
    };
    if let Ok(parsed) = obuntu_macho::plist::parse_plist(&bytes) {
        if let obuntu_macho::PlistValue::Dict(ref dict) = parsed {
            for (k, v) in dict {
                match v {
                    obuntu_macho::PlistValue::String(s) => {
                        map.insert(k.clone(), s.clone());
                    }
                    obuntu_macho::PlistValue::Integer(n) => {
                        map.insert(k.clone(), n.to_string());
                    }
                    obuntu_macho::PlistValue::Real(r) => {
                        map.insert(k.clone(), r.to_string());
                    }
                    obuntu_macho::PlistValue::Bool(b) => {
                        map.insert(k.clone(), if *b { "1".into() } else { "0".into() });
                    }
                    _ => {}
                }
            }
            let objc_dict = crate::collections::plist_value_to_objc(&parsed);
            return (map, objc_dict);
        }
    }
    if let Ok(text) = std::str::from_utf8(&bytes) {
        let mut rest = text;
        while let Some(ks) = rest.find("<key>") {
            rest = &rest[ks + 5..];
            let Some(ke) = rest.find("</key>") else { break };
            let key = rest[..ke].trim().to_owned();
            rest = &rest[ke + 6..];
            let trimmed = rest.trim_start();
            if let Some(after) = trimmed.strip_prefix("<string>") {
                if let Some(se) = after.find("</string>") {
                    map.insert(key, after[..se].to_owned());
                    rest = &after[se + 9..];
                }
            } else if trimmed.starts_with("<true/>") {
                map.insert(key, "1".into());
            } else if trimmed.starts_with("<false/>") {
                map.insert(key, "0".into());
            }
        }
    }
    let pairs: Vec<(*mut c_void, *mut c_void)> = map
        .iter()
        .map(|(k, v)| (nsstring_from_str(k), nsstring_from_str(v)))
        .collect();
    let objc_dict = nsdict_from_pairs(pairs.clone());
    for (k, v) in pairs {
        objc_release(k);
        objc_release(v);
    }
    (map, objc_dict)
}

fn build_bundle_data(bundle_dir: &Path, exec_override: Option<String>) -> BundleData {
    let path_str = bundle_dir.to_string_lossy().into_owned();
    let contents = bundle_dir.join("Contents");
    let plist_candidates = [
        contents.join("Info.plist"),
        bundle_dir.join("Versions/Current/Resources/Info.plist"),
        bundle_dir.join("Versions/A/Resources/Info.plist"),
        bundle_dir.join("Resources/Info.plist"),
        bundle_dir.join("Info.plist"),
    ];
    let (info, info_dict) = plist_candidates
        .iter()
        .find(|p| p.is_file())
        .map(|p| parse_info_plist_full(p))
        .unwrap_or_else(|| (HashMap::new(), nsdict_from_pairs(Vec::new())));
    let identifier = info
        .get("CFBundleIdentifier")
        .cloned()
        .unwrap_or_else(|| "org.obuntu.mac.aot".into());
    let res_candidates = [
        contents.join("Resources"),
        bundle_dir.join("Versions/Current/Resources"),
        bundle_dir.join("Versions/A/Resources"),
        bundle_dir.join("Resources"),
    ];
    let resource_path = res_candidates
        .iter()
        .find(|p| p.is_dir())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| path_str.clone());
    let executable_path = exec_override.unwrap_or_else(|| {
        if let Some(ex) = info.get("CFBundleExecutable") {
            let exec_candidates = [
                contents.join("MacOS").join(ex),
                bundle_dir.join("Versions/Current").join(ex),
                bundle_dir.join("Versions/A").join(ex),
                bundle_dir.join(ex),
            ];
            exec_candidates
                .iter()
                .find(|p| p.exists())
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| bundle_dir.join(ex).to_string_lossy().into_owned())
        } else {
            path_str.clone()
        }
    });
    BundleData {
        path: path_str,
        resource_path,
        executable_path,
        identifier,
        info,
        info_dict: info_dict as usize,
    }
}

pub struct BundleData {
    pub path: String,
    pub resource_path: String,
    pub executable_path: String,
    pub identifier: String,
    pub info: HashMap<String, String>,
    pub info_dict: usize,
}

impl Drop for BundleData {
    fn drop(&mut self) {
        if self.info_dict != 0 {
            objc_release(self.info_dict as *mut c_void);
        }
    }
}

extern "C" fn bundle_main(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    *MAIN_BUNDLE_SINGLETON.get_or_init(|| {
        let exec_s = MAIN_EXEC_PATH
            .get()
            .and_then(|m| m.lock().ok())
            .map(|s| s.clone())
            .filter(|s| !s.is_empty())
            .or_else(|| std::env::current_exe().ok().map(|p| p.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "/".into());
        let exec_p = Path::new(&exec_s);
        // Walk up from `<App>.app/Contents/MacOS/<exe>` to `<App>.app`
        let bundle_dir = exec_p
            .parent()
            .and_then(|macos| {
                if macos.file_name().and_then(|s| s.to_str()) == Some("MacOS") {
                    macos.parent().and_then(|c| c.parent())
                } else {
                    Some(macos)
                }
            })
            .unwrap_or(Path::new("/"))
            .to_path_buf();
        let obj = alloc_with_payload(
            *NS_BUNDLE_CLS.get().unwrap() as *const ObjcClass,
            build_bundle_data(&bundle_dir, Some(exec_s)),
        );
        // Immortal singleton so ARC releases never free `[NSBundle mainBundle]`
        pin_immortal(obj) as usize
    }) as *mut c_void
}
extern "C" fn bundle_with_path(cls: *const ObjcClass, _sel: *const c_char, path: *const c_void) -> *mut c_void {
    let p = nsstring_to_string(path).unwrap_or_default();
    if p.is_empty() || !Path::new(&p).exists() {
        return std::ptr::null_mut();
    }
    alloc_with_payload(cls, build_bundle_data(Path::new(&p), None))
}
extern "C" fn bundle_with_url(cls: *const ObjcClass, _sel: *const c_char, url: *const c_void) -> *mut c_void {
    let Some(p) = crate::url_date::nsurl_to_path(url) else { return std::ptr::null_mut(); };
    if p.is_empty() || !Path::new(&p).exists() {
        return std::ptr::null_mut();
    }
    alloc_with_payload(cls, build_bundle_data(Path::new(&p), None))
}
extern "C" fn bundle_init_with_url(obj: *mut c_void, _sel: *const c_char, url: *const c_void) -> *mut c_void {
    let cls = obuntu_abi_objc::runtime::object_getClass(obj);
    let target = if cls.is_null() { *NS_BUNDLE_CLS.get().unwrap() as *const ObjcClass } else { cls };
    bundle_with_url(target, _sel, url)
}
extern "C" fn bundle_init_with_path(obj: *mut c_void, _sel: *const c_char, path: *const c_void) -> *mut c_void {
    let cls = obuntu_abi_objc::runtime::object_getClass(obj);
    let target = if cls.is_null() { *NS_BUNDLE_CLS.get().unwrap() as *const ObjcClass } else { cls };
    bundle_with_path(target, _sel, path)
}
extern "C" fn bundle_for_class(cls: *const ObjcClass, sel: *const c_char, target_cls: *const c_void) -> *mut c_void {
    if !target_cls.is_null() {
        let addr = target_cls as usize;
        let img_path = lookup_image_path_for_addr(addr).or_else(|| {
            obuntu_abi_objc::macho_init::raw_macho_addr_for_class(addr)
                .and_then(lookup_image_path_for_addr)
        });
        if let Some(path) = img_path {
            if let Some(bundle_dir) = enclosing_bundle_dir(Path::new(&path)) {
                let target_bundle_cls = if cls.is_null() {
                    *NS_BUNDLE_CLS.get().unwrap() as *const ObjcClass
                } else {
                    cls
                };
                return alloc_with_payload(target_bundle_cls, build_bundle_data(&bundle_dir, Some(path)));
            }
        }
    }
    bundle_main(cls, sel)
}
extern "C" fn bundle_with_id(cls: *const ObjcClass, sel: *const c_char, id_obj: *const c_void) -> *mut c_void {
    if let Some(want_id) = nsstring_to_string(id_obj) {
        if let Some(m) = LOADED_IMAGES.get() {
            let paths: Vec<String> = m.lock().unwrap().iter().map(|(_, _, p)| p.clone()).collect();
            for p in paths {
                if let Some(bdir) = enclosing_bundle_dir(Path::new(&p)) {
                    let data = build_bundle_data(&bdir, Some(p));
                    if data.identifier == want_id {
                        let target_cls = if cls.is_null() {
                            *NS_BUNDLE_CLS.get().unwrap() as *const ObjcClass
                        } else {
                            cls
                        };
                        return alloc_with_payload(target_cls, data);
                    }
                }
            }
        }
    }
    bundle_main(cls, sel)
}
extern "C" fn bundle_all(cls: *const ObjcClass, sel: *const c_char) -> *mut c_void {
    nsarray_from_vec(vec![bundle_main(cls, sel)])
}
extern "C" fn bundle_path(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_from_str(&unsafe { payload_ref::<BundleData>(obj) }.map(|b| b.path.clone()).unwrap_or_default())
}
extern "C" fn bundle_url(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsurl_file_path(&unsafe { payload_ref::<BundleData>(obj) }.map(|b| b.path.clone()).unwrap_or_default())
}
extern "C" fn bundle_resource_path(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_from_str(&unsafe { payload_ref::<BundleData>(obj) }.map(|b| b.resource_path.clone()).unwrap_or_default())
}
extern "C" fn bundle_resource_url(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsurl_file_path(&unsafe { payload_ref::<BundleData>(obj) }.map(|b| b.resource_path.clone()).unwrap_or_default())
}
extern "C" fn bundle_exec_path(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_from_str(&unsafe { payload_ref::<BundleData>(obj) }.map(|b| b.executable_path.clone()).unwrap_or_default())
}
extern "C" fn bundle_exec_url(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsurl_file_path(&unsafe { payload_ref::<BundleData>(obj) }.map(|b| b.executable_path.clone()).unwrap_or_default())
}
extern "C" fn bundle_id(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_from_str(&unsafe { payload_ref::<BundleData>(obj) }.map(|b| b.identifier.clone()).unwrap_or_default())
}
extern "C" fn bundle_info_dict(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let Some(b) = (unsafe { payload_ref::<BundleData>(obj) }) else { return nsdict_from_pairs(Vec::new()) };
    if b.info_dict != 0 {
        b.info_dict as *mut c_void
    } else {
        nsdict_from_pairs(Vec::new())
    }
}
extern "C" fn bundle_obj_for_info_key(obj: *const c_void, _sel: *const c_char, key: *const c_void) -> *mut c_void {
    let Some(b) = (unsafe { payload_ref::<BundleData>(obj) }) else { return std::ptr::null_mut() };
    if b.info_dict != 0 {
        let v = objc_msgSend(b.info_dict as *mut c_void, intern_sel("objectForKey:"), key as usize, 0, 0, 0);
        if !v.is_null() {
            return v;
        }
    }
    let k = nsstring_to_string(key).unwrap_or_default();
    b.info.get(&k).map(|v| nsstring_from_str(v)).unwrap_or(std::ptr::null_mut())
}
extern "C" fn bundle_principal_class(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let name = unsafe { payload_ref::<BundleData>(obj) }
        .and_then(|b| b.info.get("NSPrincipalClass"))
        .map(|s| s.as_str())
        .unwrap_or("NSApplication");
    CString::new(name).ok().map(|c| objc_getClass(c.as_ptr()) as *mut c_void).unwrap_or(std::ptr::null_mut())
}
extern "C" fn bundle_path_for_res(obj: *const c_void, _sel: *const c_char, name: *const c_void, ext: *const c_void) -> *mut c_void {
    let Some(b) = (unsafe { payload_ref::<BundleData>(obj) }) else { return std::ptr::null_mut() };
    let n = nsstring_to_string(name).unwrap_or_default();
    let e = nsstring_to_string(ext).unwrap_or_default();
    if std::env::var_os("OBUNTU_MAC_TRACE_OBJC").is_some() {
        eprintln!("[NSBundle pathForResource] base={} name={n:?} ext={e:?}", b.resource_path);
    }
    if n.is_empty() && e.is_empty() { return std::ptr::null_mut(); }
    let fname = if e.is_empty() { n } else { format!("{n}.{e}") };
    for base in [&b.resource_path, &b.path] {
        let full = Path::new(base).join(&fname);
        if full.exists() { return nsstring_from_str(&full.to_string_lossy()); }
        for lproj in ["en.lproj", "en_US.lproj", "English.lproj", "Base.lproj"] {
            let loc = Path::new(base).join(lproj).join(&fname);
            if loc.exists() { return nsstring_from_str(&loc.to_string_lossy()); }
        }
    }
    std::ptr::null_mut()
}
extern "C" fn bundle_localizations(_obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsarray_from_vec(vec![nsstring_from_str("en")])
}
extern "C" fn bundle_path_for_res_in_dir(
    obj: *const c_void,
    _sel: *const c_char,
    name: *const c_void,
    ext: *const c_void,
    sub: *const c_void,
) -> *mut c_void {
    let Some(b) = (unsafe { payload_ref::<BundleData>(obj) }) else { return std::ptr::null_mut() };
    let n = nsstring_to_string(name).unwrap_or_default();
    let e = nsstring_to_string(ext).unwrap_or_default();
    let s = nsstring_to_string(sub).unwrap_or_default();
    let fname = if e.is_empty() { n } else { format!("{n}.{e}") };
    for base in [&b.resource_path, &b.path] {
        let dir = if s.is_empty() { Path::new(base).to_path_buf() } else { Path::new(base).join(&s) };
        let full = dir.join(&fname);
        if full.exists() { return nsstring_from_str(&full.to_string_lossy()); }
    }
    std::ptr::null_mut()
}
extern "C" fn bundle_path_for_res_in_dir_loc(
    obj: *const c_void,
    _sel: *const c_char,
    name: *const c_void,
    ext: *const c_void,
    sub: *const c_void,
    loc: *const c_void,
) -> *mut c_void {
    let Some(b) = (unsafe { payload_ref::<BundleData>(obj) }) else { return std::ptr::null_mut() };
    let n = nsstring_to_string(name).unwrap_or_default();
    let e = nsstring_to_string(ext).unwrap_or_default();
    let s = nsstring_to_string(sub).unwrap_or_default();
    let l = nsstring_to_string(loc).unwrap_or_default();
    let fname = if e.is_empty() { n } else { format!("{n}.{e}") };
    let mut lprojs = Vec::new();
    if !l.is_empty() {
        lprojs.push(format!("{l}.lproj"));
        if l.contains('-') {
            lprojs.push(format!("{}.lproj", l.replace('-', "_")));
        }
        if let Some(prefix) = l.split(['-', '_']).next() {
            if prefix != l {
                lprojs.push(format!("{prefix}.lproj"));
            }
        }
    }
    lprojs.push("en.lproj".to_owned());
    lprojs.push("Base.lproj".to_owned());
    for base in [&b.resource_path, &b.path] {
        let root = if s.is_empty() { Path::new(base).to_path_buf() } else { Path::new(base).join(&s) };
        for lp in &lprojs {
            let full = root.join(lp).join(&fname);
            if full.exists() {
                return nsstring_from_str(&full.to_string_lossy());
            }
        }
        let direct = root.join(&fname);
        if direct.exists() {
            return nsstring_from_str(&direct.to_string_lossy());
        }
    }
    std::ptr::null_mut()
}
extern "C" fn bundle_url_for_res_sub_loc(
    obj: *const c_void,
    sel: *const c_char,
    name: *const c_void,
    ext: *const c_void,
    sub: *const c_void,
    loc: *const c_void,
) -> *mut c_void {
    let p = bundle_path_for_res_in_dir_loc(obj, sel, name, ext, sub, loc);
    if p.is_null() { std::ptr::null_mut() } else { nsurl_file_path(&nsstring_to_string(p).unwrap_or_default()) }
}
extern "C" fn bundle_url_for_res_sub(
    obj: *const c_void,
    sel: *const c_char,
    name: *const c_void,
    ext: *const c_void,
    sub: *const c_void,
) -> *mut c_void {
    let p = bundle_path_for_res_in_dir(obj, sel, name, ext, sub);
    if p.is_null() { std::ptr::null_mut() } else { nsurl_file_path(&nsstring_to_string(p).unwrap_or_default()) }
}
extern "C" fn bundle_url_for_res(obj: *const c_void, sel: *const c_char, name: *const c_void, ext: *const c_void) -> *mut c_void {
    let p = bundle_path_for_res(obj, sel, name, ext);
    if p.is_null() { std::ptr::null_mut() } else { nsurl_file_path(&nsstring_to_string(p).unwrap_or_default()) }
}
extern "C" fn bundle_load_nib(_obj: *const c_void, _sel: *const c_char, _nib: *const c_void, owner: *mut c_void, _tlo: *mut *mut c_void) -> bool {
    if !owner.is_null() {
        for cand in ["AppDelegate", "NSAppDelegate", "AppController", "SPTAppDelegate"] {
            if let Ok(cs) = CString::new(cand) {
                let cls = objc_getClass(cs.as_ptr());
                if !cls.is_null() {
                    let raw = objc_msgSend(cls as *mut c_void, intern_sel("alloc"), 0, 0, 0, 0);
                    let del = if raw.is_null() { class_createInstance(cls, 0) } else { objc_msgSend(raw, intern_sel("init"), 0, 0, 0, 0) };
                    if !del.is_null() {
                        objc_msgSend(owner, intern_sel("setDelegate:"), del as usize, 0, 0, 0);
                        objc_msgSend(del, intern_sel("awakeFromNib"), 0, 0, 0, 0);
                        break;
                    }
                }
            }
        }
    }
    true
}
extern "C" fn bundle_localized_string(
    obj: *const c_void,
    _sel: *const c_char,
    key: *const c_void,
    value: *const c_void,
    table: *const c_void,
) -> *mut c_void {
    let key_str = nsstring_to_string(key).unwrap_or_default();
    let tbl_str = nsstring_to_string(table)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Localizable".to_owned());
    if !key_str.is_empty() {
        if let Some(b) = unsafe { payload_ref::<BundleData>(obj) } {
            let fname = if tbl_str.ends_with(".strings") { tbl_str } else { format!("{tbl_str}.strings") };
            for lproj in ["en.lproj", "Base.lproj", "en_US.lproj", ""] {
                let candidate = if lproj.is_empty() {
                    Path::new(&b.resource_path).join(&fname)
                } else {
                    Path::new(&b.resource_path).join(lproj).join(&fname)
                };
                if candidate.is_file() {
                    if let Ok(bytes) = std::fs::read(&candidate) {
                        if let Ok(obuntu_macho::PlistValue::Dict(map)) = obuntu_macho::plist::parse_plist(&bytes) {
                            if let Some(obuntu_macho::PlistValue::String(found)) = map.get(&key_str) {
                                return nsstring_from_str(found);
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(val_str) = nsstring_to_string(value).filter(|s| !s.is_empty()) {
        return nsstring_from_str(&val_str);
    }
    nsstring_from_str(&key_str)
}
extern "C" fn bundle_is_equal(obj: *const c_void, _sel: *const c_char, other: *const c_void) -> bool {
    if obj == other {
        return true;
    }
    match (unsafe { payload_ref::<BundleData>(obj) }, unsafe { payload_ref::<BundleData>(other) }) {
        (Some(a), Some(b)) => a.path == b.path,
        _ => false,
    }
}

// --- NSFileManager ---

#[derive(Default)]
struct FileManagerData;

extern "C" fn fm_default(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    *DEFAULT_FM_SINGLETON.get_or_init(|| {
        pin_immortal(alloc_with_payload(*NS_FM_CLS.get().unwrap() as *const ObjcClass, FileManagerData)) as usize
    }) as *mut c_void
}
extern "C" fn fm_exists(_obj: *const c_void, _sel: *const c_char, path: *const c_void) -> bool {
    nsstring_to_string(path).is_some_and(|p| Path::new(&p).exists())
}
fn can_access(path: *const c_void, mode: i32) -> bool {
    unsafe extern "C" {
        fn access(path: *const c_char, mode: i32) -> i32;
    }
    nsstring_to_string(path).and_then(|p| std::ffi::CString::new(p).ok()).is_some_and(|p| unsafe { access(p.as_ptr(), mode) } == 0)
}
extern "C" fn fm_readable(_obj: *const c_void, _sel: *const c_char, path: *const c_void) -> bool {
    can_access(path, 4)
}
extern "C" fn fm_writable(_obj: *const c_void, _sel: *const c_char, path: *const c_void) -> bool {
    can_access(path, 2)
}
extern "C" fn fm_executable(_obj: *const c_void, _sel: *const c_char, path: *const c_void) -> bool {
    can_access(path, 1)
}
/// Removing an entry takes writing its folder, and in a sticky one owning either.
extern "C" fn fm_deletable(_obj: *const c_void, _sel: *const c_char, path: *const c_void) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Some(p) = nsstring_to_string(path) else { return false };
    let p = Path::new(&p);
    let parent = p.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let (Ok(item), Ok(folder)) = (std::fs::symlink_metadata(p), std::fs::metadata(parent)) else { return false };
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    let me = unsafe { geteuid() };
    let folder_path = nsstring_from_str(&parent.to_string_lossy());
    let writable = can_access(folder_path, 2 | 1);
    objc_release(folder_path);
    writable && (folder.mode() & 0o1000 == 0 || me == 0 || item.uid() == me || folder.uid() == me)
}

// NSDictionary (NSFileAttributes): named access to what `attributesOfItemAtPath:` returns.
fn file_attribute(dict: *const c_void, key: &str) -> *mut c_void {
    let k = nsstring_from_str(key);
    let v = objc_msgSend(dict as *mut c_void, intern_sel("objectForKey:"), k as usize, 0, 0, 0);
    objc_release(k);
    v
}
macro_rules! file_attributes {
    ($($name:ident = $key:literal;)*) => {$(
        extern "C" fn $name(dict: *const c_void, _sel: *const c_char) -> *mut c_void {
            file_attribute(dict, $key)
        }
    )*};
}
file_attributes! {
    attr_creation_date = "NSFileCreationDate";
    attr_modification_date = "NSFileModificationDate";
    attr_type = "NSFileType";
}
extern "C" fn attr_size(dict: *const c_void, _sel: *const c_char) -> u64 {
    objc_msgSend(file_attribute(dict, "NSFileSize"), intern_sel("unsignedLongLongValue"), 0, 0, 0, 0) as u64
}
extern "C" fn attr_permissions(dict: *const c_void, _sel: *const c_char) -> usize {
    objc_msgSend(file_attribute(dict, "NSFilePosixPermissions"), intern_sel("unsignedIntegerValue"), 0, 0, 0, 0) as usize
}

extern "C" fn fm_exists_dir(_obj: *const c_void, _sel: *const c_char, path: *const c_void, is_dir: *mut bool) -> bool {
    let Some(p) = nsstring_to_string(path) else { return false };
    match std::fs::metadata(&p) {
        Ok(m) => { if !is_dir.is_null() { unsafe { *is_dir = m.is_dir(); } } true }
        Err(_) => { if !is_dir.is_null() { unsafe { *is_dir = false; } } false }
    }
}
fn set_fm_err(err_out: *mut *mut c_void, code: isize, msg: &str) {
    if !err_out.is_null() {
        unsafe { *err_out = crate::extras::nserror_new("NSCocoaErrorDomain", code, msg); }
    }
}

fn clear_fm_err(err_out: *mut *mut c_void) {
    if !err_out.is_null() {
        unsafe { *err_out = std::ptr::null_mut(); }
    }
}

fn copy_path_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    let meta = std::fs::metadata(src)?;
    if meta.is_dir() {
        std::fs::create_dir_all(dst)?;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            let child_src = entry.path();
            let child_dst = dst.join(entry.file_name());
            copy_path_recursive(&child_src, &child_dst)?;
        }
        Ok(())
    } else {
        std::fs::copy(src, dst)?;
        Ok(())
    }
}

fn remove_path_any(path: &Path) -> std::io::Result<()> {
    if std::env::var_os("OBUNTU_MAC_TRACE_FS").is_some() {
        let cwd = std::env::current_dir().unwrap_or_default();
        eprintln!("[foundation] remove {path:?} (cwd {cwd:?})");
        extern "C" {
            fn backtrace(buf: *mut *mut c_void, size: i32) -> i32;
        }
        for ev in obuntu_abi_objc::dispatch::recent_objc_sends(40) {
            eprintln!("[foundation]   sent {ev}");
        }
        let mut frames = [std::ptr::null_mut::<c_void>(); 16];
        let n = unsafe { backtrace(frames.as_mut_ptr(), 16) }.max(0) as usize;
        let imgs = LOADED_IMAGES.get().map(|m| m.lock().unwrap().clone()).unwrap_or_default();
        for pc in frames.iter().take(n).map(|p| *p as usize) {
            if let Some((lo, _, name)) = imgs.iter().find(|(lo, hi, _)| pc >= *lo && pc < *hi) {
                eprintln!("[foundation]   {} +{:#x}", name.rsplit('/').next().unwrap_or(name), pc - lo);
            }
        }
    }
    let meta = std::fs::symlink_metadata(path)?;
    if meta.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

fn move_path_any(src: &Path, dst: &Path) -> std::io::Result<()> {
    match std::fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(18) => {
            // EXDEV cross-device fallback
            copy_path_recursive(src, dst)?;
            remove_path_any(src)
        }
        Err(e) => Err(e),
    }
}

extern "C" fn fm_create_dir(
    _obj: *const c_void,
    _sel: *const c_char,
    path: *const c_void,
    inter: bool,
    _attrs: *const c_void,
    err: *mut *mut c_void,
) -> bool {
    clear_fm_err(err);
    let Some(p) = nsstring_to_string(path) else {
        set_fm_err(err, 513, "Invalid directory path");
        return false;
    };
    let res = if inter { std::fs::create_dir_all(&p) } else { std::fs::create_dir(&p) };
    match res {
        Ok(()) => true,
        Err(e) => {
            set_fm_err(err, 513, &e.to_string());
            false
        }
    }
}
extern "C" fn fm_create_dir_url(
    _obj: *const c_void,
    _sel: *const c_char,
    url: *const c_void,
    inter: bool,
    _attrs: *const c_void,
    err: *mut *mut c_void,
) -> bool {
    clear_fm_err(err);
    let Some(p) = crate::url_date::nsurl_to_path(url) else {
        set_fm_err(err, 513, "Invalid directory URL");
        return false;
    };
    let res = if inter { std::fs::create_dir_all(&p) } else { std::fs::create_dir(&p) };
    match res {
        Ok(()) => true,
        Err(e) => {
            set_fm_err(err, 513, &e.to_string());
            false
        }
    }
}
extern "C" fn fm_remove(_obj: *const c_void, _sel: *const c_char, path: *const c_void, err: *mut *mut c_void) -> bool {
    clear_fm_err(err);
    let Some(p) = nsstring_to_string(path) else {
        set_fm_err(err, 4, "Invalid path");
        return false;
    };
    match remove_path_any(Path::new(&p)) {
        Ok(()) => true,
        Err(e) => {
            set_fm_err(err, 4, &e.to_string());
            false
        }
    }
}
extern "C" fn fm_remove_url(_obj: *const c_void, _sel: *const c_char, url: *const c_void, err: *mut *mut c_void) -> bool {
    clear_fm_err(err);
    let Some(p) = crate::url_date::nsurl_to_path(url) else {
        set_fm_err(err, 4, "Invalid URL");
        return false;
    };
    match remove_path_any(Path::new(&p)) {
        Ok(()) => true,
        Err(e) => {
            set_fm_err(err, 4, &e.to_string());
            false
        }
    }
}
extern "C" fn fm_copy_path(
    _obj: *const c_void,
    _sel: *const c_char,
    src: *const c_void,
    dst: *const c_void,
    err: *mut *mut c_void,
) -> bool {
    clear_fm_err(err);
    let (Some(s), Some(d)) = (nsstring_to_string(src), nsstring_to_string(dst)) else {
        set_fm_err(err, 4, "Invalid copy path");
        return false;
    };
    match copy_path_recursive(Path::new(&s), Path::new(&d)) {
        Ok(()) => true,
        Err(e) => {
            set_fm_err(err, 512, &e.to_string());
            false
        }
    }
}
extern "C" fn fm_copy_url(
    _obj: *const c_void,
    _sel: *const c_char,
    src_url: *const c_void,
    dst_url: *const c_void,
    err: *mut *mut c_void,
) -> bool {
    clear_fm_err(err);
    let (Some(s), Some(d)) = (crate::url_date::nsurl_to_path(src_url), crate::url_date::nsurl_to_path(dst_url)) else {
        set_fm_err(err, 4, "Invalid copy URL");
        return false;
    };
    match copy_path_recursive(Path::new(&s), Path::new(&d)) {
        Ok(()) => true,
        Err(e) => {
            set_fm_err(err, 512, &e.to_string());
            false
        }
    }
}
extern "C" fn fm_move_path(
    _obj: *const c_void,
    _sel: *const c_char,
    src: *const c_void,
    dst: *const c_void,
    err: *mut *mut c_void,
) -> bool {
    clear_fm_err(err);
    let (Some(s), Some(d)) = (nsstring_to_string(src), nsstring_to_string(dst)) else {
        set_fm_err(err, 4, "Invalid move path");
        return false;
    };
    match move_path_any(Path::new(&s), Path::new(&d)) {
        Ok(()) => true,
        Err(e) => {
            set_fm_err(err, 512, &e.to_string());
            false
        }
    }
}
extern "C" fn fm_move_url(
    _obj: *const c_void,
    _sel: *const c_char,
    src_url: *const c_void,
    dst_url: *const c_void,
    err: *mut *mut c_void,
) -> bool {
    clear_fm_err(err);
    let (Some(s), Some(d)) = (crate::url_date::nsurl_to_path(src_url), crate::url_date::nsurl_to_path(dst_url)) else {
        set_fm_err(err, 4, "Invalid move URL");
        return false;
    };
    match move_path_any(Path::new(&s), Path::new(&d)) {
        Ok(()) => true,
        Err(e) => {
            set_fm_err(err, 512, &e.to_string());
            false
        }
    }
}
extern "C" fn fm_replace_item_at_url(
    _obj: *const c_void,
    _sel: *const c_char,
    orig_url: *const c_void,
    new_url: *const c_void,
    backup_name: *const c_void,
    _options: usize,
    resulting_url_out: *mut *mut c_void,
    err: *mut *mut c_void,
) -> bool {
    clear_fm_err(err);
    let (Some(orig), Some(newp)) = (
        crate::url_date::nsurl_to_path(orig_url),
        crate::url_date::nsurl_to_path(new_url),
    ) else {
        set_fm_err(err, 4, "Invalid URL for replaceItemAtURL");
        return false;
    };
    let orig_path = Path::new(&orig);
    let new_path = Path::new(&newp);
    if let Some(bname) = nsstring_to_string(backup_name).filter(|s| !s.is_empty()) {
        if orig_path.exists() {
            if let Some(parent) = orig_path.parent() {
                let backup_path = parent.join(&bname);
                let _ = copy_path_recursive(orig_path, &backup_path);
            }
        }
    }
    if orig_path.is_dir() && new_path.exists() {
        let _ = remove_path_any(orig_path);
    }
    match move_path_any(new_path, orig_path) {
        Ok(()) => {
            if !resulting_url_out.is_null() {
                unsafe { *resulting_url_out = nsurl_file_path(&orig); }
            }
            true
        }
        Err(e) => {
            set_fm_err(err, 512, &e.to_string());
            false
        }
    }
}
extern "C" fn fm_contents_dir(_obj: *const c_void, _sel: *const c_char, path: *const c_void, err: *mut *mut c_void) -> *mut c_void {
    clear_fm_err(err);
    let Some(p) = nsstring_to_string(path) else {
        set_fm_err(err, 260, "Invalid directory path");
        return std::ptr::null_mut();
    };
    let rd = match std::fs::read_dir(&p) {
        Ok(r) => r,
        Err(e) => {
            set_fm_err(err, 260, &e.to_string());
            return std::ptr::null_mut();
        }
    };
    let mut items = Vec::new();
    for ent in rd.flatten() { items.push(nsstring_from_str(&ent.file_name().to_string_lossy())); }
    let arr = nsarray_from_vec(items.clone());
    for item in items { objc_release(item); }
    arr
}
extern "C" fn fm_contents_dir_url(
    _obj: *const c_void,
    _sel: *const c_char,
    url: *const c_void,
    _keys: *const c_void,
    opts: usize,
    err: *mut *mut c_void,
) -> *mut c_void {
    clear_fm_err(err);
    let Some(p) = crate::url_date::nsurl_to_path(url) else {
        set_fm_err(err, 260, "Invalid directory URL");
        return std::ptr::null_mut();
    };
    let rd = match std::fs::read_dir(&p) {
        Ok(r) => r,
        Err(e) => {
            set_fm_err(err, 260, &e.to_string());
            return std::ptr::null_mut();
        }
    };
    let skip_hidden = (opts & (1 << 2)) != 0; // NSDirectoryEnumerationSkipsHiddenFiles
    let mut items = Vec::new();
    for ent in rd.flatten() {
        let name = ent.file_name().to_string_lossy().into_owned();
        if skip_hidden && name.starts_with('.') {
            continue;
        }
        items.push(nsurl_file_path(&ent.path().to_string_lossy()));
    }
    let arr = nsarray_from_vec(items.clone());
    for item in items { objc_release(item); }
    arr
}
extern "C" fn fm_contents_at_path(_obj: *const c_void, _sel: *const c_char, path: *const c_void) -> *mut c_void {
    nsstring_to_string(path).and_then(|p| std::fs::read(&p).ok()).map(|b| nsdata_from_bytes(&b)).unwrap_or(std::ptr::null_mut())
}
extern "C" fn fm_cwd(_obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let cwd = std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| "/".into());
    nsstring_from_str(&cwd)
}
extern "C" fn fm_tmp_dir(_obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsurl_file_path(&std::env::temp_dir().to_string_lossy())
}
/// `NSSearchPathDirectory` values (Foundation/NSPathUtilities.h).
pub mod search_dir {
    pub const APPLICATION: usize = 1;
    pub const LIBRARY: usize = 5;
    pub const DEVELOPER: usize = 6;
    pub const USER: usize = 7;
    pub const DOCUMENT: usize = 9;
    pub const AUTOSAVED_INFORMATION: usize = 11;
    pub const DESKTOP: usize = 12;
    pub const CACHES: usize = 13;
    pub const APPLICATION_SUPPORT: usize = 14;
    pub const DOWNLOADS: usize = 15;
    pub const MOVIES: usize = 17;
    pub const MUSIC: usize = 18;
    pub const PICTURES: usize = 19;
    pub const SHARED_PUBLIC: usize = 21;
    pub const APPLICATION_SCRIPTS: usize = 23;
    pub const ITEM_REPLACEMENT: usize = 99;
    pub const TRASH: usize = 102;
}
const NS_USER_DOMAIN_MASK: usize = 1;
const NS_LOCAL_DOMAIN_MASK: usize = 2;
const NS_SYSTEM_DOMAIN_MASK: usize = 8;

/// Linux locations of an `NSSearchPathDirectory` in the requested domains, in Apple's order
/// (user, local, network, system). Directories with no Linux counterpart in a domain are
/// skipped, never replaced by a fallback such as the home folder: callers may empty or delete
/// what they get (Trash, caches).
pub fn search_dir_paths(dir: usize, domain_mask: usize) -> Vec<String> {
    use search_dir::*;
    let mut out = Vec::new();
    if domain_mask & NS_USER_DOMAIN_MASK != 0 {
        if let Some(home) = std::env::var("HOME").ok().filter(|h| h.starts_with('/')) {
            let xdg = |var: &str, default: &str| {
                std::env::var(var).ok().filter(|v| v.starts_with('/')).unwrap_or_else(|| format!("{home}/{default}"))
            };
            let data = xdg("XDG_DATA_HOME", ".local/share");
            let user = match dir {
                APPLICATION => Some(format!("{home}/Applications")),
                LIBRARY | APPLICATION_SUPPORT => Some(data.clone()),
                DEVELOPER => Some(format!("{home}/Developer")),
                DOCUMENT => Some(format!("{home}/Documents")),
                AUTOSAVED_INFORMATION => Some(format!("{data}/Autosave Information")),
                DESKTOP => Some(format!("{home}/Desktop")),
                CACHES => Some(xdg("XDG_CACHE_HOME", ".cache")),
                DOWNLOADS => Some(format!("{home}/Downloads")),
                MOVIES => Some(format!("{home}/Videos")),
                MUSIC => Some(format!("{home}/Music")),
                PICTURES => Some(format!("{home}/Pictures")),
                SHARED_PUBLIC => Some(format!("{home}/Public")),
                APPLICATION_SCRIPTS => Some(format!("{data}/Application Scripts")),
                TRASH => Some(format!("{data}/Trash/files")),
                _ => None,
            };
            out.extend(user);
        }
    }
    if domain_mask & NS_LOCAL_DOMAIN_MASK != 0 {
        // `/Library` on macOS: machine-wide, administrator-installed.
        out.extend(match dir {
            APPLICATION => Some("/opt".to_owned()),
            LIBRARY | APPLICATION_SUPPORT => Some("/usr/local/share".to_owned()),
            CACHES => Some("/var/cache".to_owned()),
            USER => Some("/home".to_owned()),
            _ => None,
        });
    }
    if domain_mask & NS_SYSTEM_DOMAIN_MASK != 0 {
        out.extend(match dir {
            LIBRARY | APPLICATION_SUPPORT => Some("/usr/share".to_owned()),
            CACHES => Some("/var/cache".to_owned()),
            _ => None,
        });
    }
    if trace_fs() {
        eprintln!("[foundation] search path dir={dir} domains={domain_mask:#x} -> {out:?}");
    }
    out
}

fn trace_fs() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OBUNTU_MAC_TRACE_FS").is_some())
}

/// The first location of `dir` in `domain_mask` (see [`search_dir_paths`]).
pub fn search_dir_path(dir: usize, domain_mask: usize) -> Option<String> {
    search_dir_paths(dir, domain_mask).into_iter().next()
}

/// A new, empty directory for `NSItemReplacementDirectory` (safe-save scratch space the
/// caller deletes when done), on the same filesystem as `near` where possible.
fn item_replacement_dir(near: Option<&str>) -> Option<String> {
    let base = near
        .map(Path::new)
        .and_then(|p| if p.is_dir() { Some(p) } else { p.parent() })
        .map(|p| p.join(".TemporaryItems"))
        .filter(|p| std::fs::create_dir_all(p).is_ok())
        .unwrap_or_else(|| std::env::temp_dir().join("TemporaryItems"));
    let _ = std::fs::create_dir_all(&base);
    let app = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "app".into());
    for n in 0..10_000u32 {
        let suffix = if n == 0 { String::new() } else { format!(" {n}") };
        let dir = base.join(format!("(A Document Being Saved By {app}{suffix})"));
        if std::fs::create_dir(&dir).is_ok() {
            return Some(dir.to_string_lossy().into_owned());
        }
    }
    None
}

/// The URL of a folder, whether or not it is there yet.
fn nsurl_folder(path: &str) -> *mut c_void {
    crate::url::url_object(crate::url::UrlData::file(path, true, None))
}
extern "C" fn fm_urls_for_dir(_obj: *const c_void, _sel: *const c_char, dir: usize, mask: usize) -> *mut c_void {
    let urls: Vec<*mut c_void> = search_dir_paths(dir, mask).iter().map(|p| nsurl_folder(p)).collect();
    let arr = nsarray_from_vec(urls.clone());
    for u in urls {
        objc_release(u);
    }
    arr
}
extern "C" fn fm_url_for_dir(
    _obj: *const c_void,
    _sel: *const c_char,
    dir: usize,
    mask: usize,
    near: *const c_void,
    create: bool,
    err: *mut *mut c_void,
) -> *mut c_void {
    clear_fm_err(err);
    let path = if dir == search_dir::ITEM_REPLACEMENT {
        item_replacement_dir(crate::url_date::nsurl_to_path(near).as_deref())
    } else {
        search_dir_path(dir, mask)
    };
    let Some(path) = path else {
        set_fm_err(err, 4, "No such directory for this search path and domain");
        return std::ptr::null_mut();
    };
    if create {
        if let Err(e) = std::fs::create_dir_all(&path) {
            set_fm_err(err, 513, &e.to_string());
            return std::ptr::null_mut();
        }
    }
    nsurl_folder(&path)
}
/// `-[NSFileManager changeCurrentDirectoryPath:]`: the process working directory, as on macOS.
extern "C" fn fm_change_cwd(_obj: *const c_void, _sel: *const c_char, path: *const c_void) -> bool {
    nsstring_to_string(path).is_some_and(|p| std::env::set_current_dir(p).is_ok())
}
extern "C" fn fm_container_url(_obj: *const c_void, _sel: *const c_char, group_id: *const c_void) -> *mut c_void {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    let gid = nsstring_to_string(group_id).unwrap_or_else(|| "default".into());
    let full = format!("{home}/Library/Group Containers/{gid}");
    let _ = std::fs::create_dir_all(&full);
    nsurl_file_path(&full)
}
extern "C" fn fm_home_dir(_obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    nsurl_file_path(&home)
}
extern "C" fn fm_attrs_of_item(
    _obj: *const c_void,
    _sel: *const c_char,
    path: *const c_void,
    err: *mut *mut c_void,
) -> *mut c_void {
    use std::os::unix::fs::PermissionsExt;
    clear_fm_err(err);
    let Some(p) = nsstring_to_string(path) else {
        set_fm_err(err, 260, "Invalid path");
        return std::ptr::null_mut();
    };
    let meta = match std::fs::symlink_metadata(&p) {
        Ok(m) => m,
        Err(e) => {
            set_fm_err(err, 260, &e.to_string());
            return std::ptr::null_mut();
        }
    };
    let ftype = if meta.is_dir() {
        "NSFileTypeDirectory"
    } else if meta.file_type().is_symlink() {
        "NSFileTypeSymbolicLink"
    } else {
        "NSFileTypeRegular"
    };
    let to_secs = |res: std::io::Result<std::time::SystemTime>| -> f64 {
        res.ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0)
    };
    let mtime = to_secs(meta.modified());
    let ctime = meta.created().map(|t| to_secs(Ok(t))).unwrap_or(mtime);
    let perms = (meta.permissions().mode() & 0o7777) as i64;
    let pairs: Vec<(*mut c_void, *mut c_void)> = vec![
        (nsstring_from_str("NSFileSize"), nsnumber_int(meta.len() as i64)),
        (nsstring_from_str("NSFileType"), nsstring_from_str(ftype)),
        (nsstring_from_str("NSFileModificationDate"), crate::url_date::nsdate_from_unix_secs(mtime)),
        (nsstring_from_str("NSFileCreationDate"), crate::url_date::nsdate_from_unix_secs(ctime)),
        (nsstring_from_str("NSFilePosixPermissions"), nsnumber_int(perms)),
    ];
    let dict = nsdict_from_pairs(pairs.clone());
    for (k, v) in pairs {
        objc_release(k);
        objc_release(v);
    }
    dict
}
extern "C" fn fm_display_name(_obj: *const c_void, _sel: *const c_char, path: *const c_void) -> *mut c_void {
    let p = nsstring_to_string(path).unwrap_or_default();
    let name = Path::new(&p)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&p);
    nsstring_from_str(name)
}

static NS_ENUM_CLS: OnceLock<usize> = OnceLock::new();
static NS_DIR_ENUM_CLS: OnceLock<usize> = OnceLock::new();

#[derive(Default)]
struct EnumeratorData {
    items: Mutex<(Vec<usize>, usize)>,
}

impl Drop for EnumeratorData {
    fn drop(&mut self) {
        for ptr in self.items.get_mut().unwrap().0.drain(..) {
            objc_release(ptr as *mut c_void);
        }
    }
}

extern "C" fn enum_next_obj(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let Some(e) = (unsafe { payload_ref::<EnumeratorData>(obj) }) else { return std::ptr::null_mut() };
    let mut g = e.items.lock().unwrap();
    if g.1 >= g.0.len() {
        return std::ptr::null_mut();
    }
    let item = g.0[g.1] as *mut c_void;
    g.1 += 1;
    item
}
extern "C" fn enum_all_objects(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let Some(e) = (unsafe { payload_ref::<EnumeratorData>(obj) }) else { return nsarray_from_vec(Vec::new()) };
    let mut g = e.items.lock().unwrap();
    let rem: Vec<*mut c_void> = g.0[g.1..].iter().map(|&p| p as *mut c_void).collect();
    g.1 = g.0.len();
    nsarray_from_vec(rem)
}
extern "C" fn enum_skip_descendants(_obj: *mut c_void, _sel: *const c_char) {}
extern "C" fn enum_fast_enum(
    obj: *const c_void,
    _sel: *const c_char,
    state: *mut crate::collections::NSFastEnumerationState,
    stackbuf: *mut *mut c_void,
    len: usize,
) -> usize {
    if state.is_null() || stackbuf.is_null() || len == 0 {
        return 0;
    }
    let Some(e) = (unsafe { payload_ref::<EnumeratorData>(obj) }) else { return 0 };
    static ENUM_MUT_SENTINEL: usize = 1;
    let mut g = e.items.lock().unwrap();
    let mut count = 0usize;
    while count < len && g.1 < g.0.len() {
        let item = g.0[g.1] as *mut c_void;
        g.1 += 1;
        unsafe { *stackbuf.add(count) = item; }
        count += 1;
    }
    if count > 0 {
        let st = unsafe { &mut *state };
        st.items_ptr = stackbuf;
        st.mutations_ptr = &ENUM_MUT_SENTINEL;
        st.state = g.1;
    }
    count
}

fn collect_dir_urls(dir: &Path, skip_hidden: bool, shallow: bool, out: &mut Vec<usize>, depth: usize) {
    if depth > 32 || out.len() >= 16384 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for ent in rd.flatten() {
        let name = ent.file_name().to_string_lossy().into_owned();
        if skip_hidden && name.starts_with('.') {
            continue;
        }
        let path = ent.path();
        out.push(nsurl_file_path(&path.to_string_lossy()) as usize);
        if !shallow && path.is_dir() && !path.is_symlink() {
            collect_dir_urls(&path, skip_hidden, false, out, depth + 1);
        }
    }
}

extern "C" fn fm_enumerator_at_url(
    _obj: *const c_void,
    _sel: *const c_char,
    url: *const c_void,
    _keys: *const c_void,
    opts: usize,
    _err_handler: *mut c_void,
) -> *mut c_void {
    let Some(root) = crate::url_date::nsurl_to_path(url) else { return std::ptr::null_mut() };
    let shallow = (opts & (1 << 0)) != 0; // NSDirectoryEnumerationSkipsSubdirectoryDescendants
    let skip_hidden = (opts & (1 << 2)) != 0; // NSDirectoryEnumerationSkipsHiddenFiles
    let mut items = Vec::new();
    collect_dir_urls(Path::new(&root), skip_hidden, shallow, &mut items, 0);
    alloc_with_payload(
        *NS_DIR_ENUM_CLS.get().unwrap() as *const ObjcClass,
        EnumeratorData { items: Mutex::new((items, 0)) },
    )
}

// --- NSUserDefaults ---

#[derive(Default)]
struct DefaultsPayload(Mutex<HashMap<String, usize>>);

impl Drop for DefaultsPayload {
    fn drop(&mut self) {
        for (_, v) in self.0.get_mut().unwrap().drain() { objc_release(v as *mut c_void); }
    }
}

extern "C" fn defs_standard(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    *STD_DEFAULTS_SINGLETON.get_or_init(|| {
        pin_immortal(alloc_with_payload(
            *NS_DEFAULTS_CLS.get().unwrap() as *const ObjcClass,
            DefaultsPayload::default(),
        )) as usize
    }) as *mut c_void
}
extern "C" fn defs_obj_for_key(obj: *const c_void, _sel: *const c_char, key: *const c_void) -> *mut c_void {
    let (Some(d), Some(k)) = (unsafe { payload_ref::<DefaultsPayload>(obj) }, nsstring_to_string(key)) else {
        return std::ptr::null_mut();
    };
    d.0.lock().unwrap().get(&k).copied().unwrap_or(0) as *mut c_void
}
extern "C" fn defs_set_obj_for_key(obj: *mut c_void, _sel: *const c_char, val: *mut c_void, key: *const c_void) {
    let (Some(d), Some(k)) = (unsafe { payload_ref::<DefaultsPayload>(obj) }, nsstring_to_string(key)) else { return };
    notify_kvo_will_change(obj, key);
    let old = {
        let mut g = d.0.lock().unwrap();
        if val.is_null() { g.remove(&k) } else { g.insert(k, objc_retain(val) as usize) }
    };
    notify_kvo_did_change(obj, key, Some(old.unwrap_or(0) as *mut c_void));
    if let Some(prev) = old { objc_release(prev as *mut c_void); }
}
extern "C" fn defs_remove_key(obj: *mut c_void, sel: *const c_char, key: *const c_void) {
    defs_set_obj_for_key(obj, sel, std::ptr::null_mut(), key);
}
extern "C" fn defs_set_int(obj: *mut c_void, sel: *const c_char, val: i64, key: *const c_void) {
    let n = nsnumber_int(val);
    defs_set_obj_for_key(obj, sel, n, key);
    objc_release(n);
}
extern "C" fn defs_set_bool(obj: *mut c_void, sel: *const c_char, val: bool, key: *const c_void) {
    let n = nsnumber_bool(val);
    defs_set_obj_for_key(obj, sel, n, key);
    objc_release(n);
}
extern "C" fn defs_set_double(obj: *mut c_void, sel: *const c_char, a0: usize, a1: usize) {
    let (val, key) = if nsstring_to_string(a0 as *const c_void).is_some() {
        (obuntu_abi_objc::dispatch::msg_fp_args()[0], a0 as *const c_void)
    } else {
        (f64::from_bits(a0 as u64), a1 as *const c_void)
    };
    let n = nsnumber_double(val);
    defs_set_obj_for_key(obj, sel, n, key);
    objc_release(n);
}
extern "C" fn defs_set_float(obj: *mut c_void, sel: *const c_char, a0: usize, a1: usize) {
    let (val, key) = if nsstring_to_string(a0 as *const c_void).is_some() {
        let raw = obuntu_abi_objc::dispatch::msg_fp_args()[0];
        let bits = raw.to_bits();
        let f = if (bits >> 32) == 0 && bits != 0 {
            f32::from_bits(bits as u32) as f64
        } else {
            raw
        };
        (f, a0 as *const c_void)
    } else {
        (f32::from_bits(a0 as u32) as f64, a1 as *const c_void)
    };
    let n = nsnumber_double(val);
    defs_set_obj_for_key(obj, sel, n, key);
    objc_release(n);
}
extern "C" fn defs_set_url(obj: *mut c_void, sel: *const c_char, url: *mut c_void, key: *const c_void) {
    defs_set_obj_for_key(obj, sel, url, key);
}
extern "C" fn defs_int_for_key(obj: *const c_void, sel: *const c_char, key: *const c_void) -> i64 {
    let v = defs_obj_for_key(obj, sel, key);
    if v.is_null() { 0 } else { objc_msgSend(v, intern_sel("integerValue"), 0, 0, 0, 0) as isize as i64 }
}
extern "C" fn defs_bool_for_key(obj: *const c_void, sel: *const c_char, key: *const c_void) -> bool {
    defs_int_for_key(obj, sel, key) != 0
}
pub extern "C" fn defs_double_for_key(obj: *const c_void, sel: *const c_char, key: *const c_void) -> f64 {
    let v = defs_obj_for_key(obj, sel, key);
    if v.is_null() {
        return 0.0;
    }
    if let Some(n) = nsnumber_to_val(v) {
        return n.as_f64();
    }
    if let Some(s) = nsstring_to_string(v) {
        return s.trim().parse::<f64>().unwrap_or(0.0);
    }
    0.0
}
pub extern "C" fn defs_float_for_key(obj: *const c_void, sel: *const c_char, key: *const c_void) -> f32 {
    defs_double_for_key(obj, sel, key) as f32
}
extern "C" fn defs_dict_for_key(obj: *const c_void, sel: *const c_char, key: *const c_void) -> *mut c_void {
    let v = defs_obj_for_key(obj, sel, key);
    let dict_cls = crate::payload::get_class("NSDictionary");
    if !v.is_null() && !dict_cls.is_null() && objc_opt_isKindOfClass(v, dict_cls) {
        v
    } else {
        std::ptr::null_mut()
    }
}
extern "C" fn defs_array_for_key(obj: *const c_void, sel: *const c_char, key: *const c_void) -> *mut c_void {
    let v = defs_obj_for_key(obj, sel, key);
    let arr_cls = crate::payload::get_class("NSArray");
    if !v.is_null() && !arr_cls.is_null() && objc_opt_isKindOfClass(v, arr_cls) {
        v
    } else {
        std::ptr::null_mut()
    }
}
extern "C" fn defs_string_array_for_key(obj: *const c_void, sel: *const c_char, key: *const c_void) -> *mut c_void {
    let v = defs_array_for_key(obj, sel, key);
    if v.is_null() {
        return std::ptr::null_mut();
    }
    if let Some(items) = crate::collections::nsarray_to_vec(v) {
        if items.iter().all(|&it| nsstring_to_string(it).is_some()) {
            return v;
        }
    }
    std::ptr::null_mut()
}
extern "C" fn defs_data_for_key(obj: *const c_void, sel: *const c_char, key: *const c_void) -> *mut c_void {
    let v = defs_obj_for_key(obj, sel, key);
    let data_cls = crate::payload::get_class("NSData");
    if !v.is_null() && !data_cls.is_null() && objc_opt_isKindOfClass(v, data_cls) {
        v
    } else {
        std::ptr::null_mut()
    }
}
extern "C" fn defs_dict_repr(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let Some(d) = (unsafe { payload_ref::<DefaultsPayload>(obj) }) else {
        return nsdict_from_pairs(Vec::new());
    };
    let pairs: Vec<(*mut c_void, *mut c_void)> = d
        .0
        .lock()
        .unwrap()
        .iter()
        .map(|(k, &v)| (nsstring_from_str(k), v as *mut c_void))
        .collect();
    let dict = nsdict_from_pairs(pairs.clone());
    for (k, _) in pairs {
        objc_release(k);
    }
    dict
}
extern "C" fn defs_url_for_key(obj: *const c_void, sel: *const c_char, key: *const c_void) -> *mut c_void {
    let v = defs_obj_for_key(obj, sel, key);
    if v.is_null() {
        return std::ptr::null_mut();
    }
    let url_cls = crate::payload::get_class("NSURL");
    if !url_cls.is_null() && objc_opt_isKindOfClass(v, url_cls) {
        return v;
    }
    if let Some(s) = nsstring_to_string(v) {
        if s.starts_with('/') {
            return nsurl_file_path(&s);
        }
        if let Some(rest) = s.strip_prefix("~/") {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
            return nsurl_file_path(&format!("{home}/{rest}"));
        }
        if !s.is_empty() {
            return nsurl_from_string(&s);
        }
    }
    std::ptr::null_mut()
}
extern "C" fn defs_register_defaults(obj: *mut c_void, sel: *const c_char, dict: *const c_void) {
    if obj.is_null() || dict.is_null() { return; }
    let keys = objc_msgSend(dict as *mut c_void, intern_sel("allKeys"), 0, 0, 0, 0);
    if keys.is_null() { return; }
    let count = objc_msgSend(keys, intern_sel("count"), 0, 0, 0, 0) as usize;
    let obj_at_sel = intern_sel("objectAtIndex:");
    let obj_for_sel = intern_sel("objectForKey:");
    for i in 0..count.min(4096) {
        let k = objc_msgSend(keys, obj_at_sel, i, 0, 0, 0);
        if k.is_null() { continue; }
        if defs_obj_for_key(obj, sel, k).is_null() {
            let v = objc_msgSend(dict as *mut c_void, obj_for_sel, k as usize, 0, 0, 0);
            if !v.is_null() {
                defs_set_obj_for_key(obj, sel, v, k);
            }
        }
    }
}
extern "C" fn defs_add_suite(_obj: *mut c_void, _sel: *const c_char, _suite: *const c_void) {}
extern "C" fn defs_sync(_obj: *const c_void, _sel: *const c_char) -> bool { true }
extern "C" fn defs_persistent_domain(
    obj: *const c_void,
    sel: *const c_char,
    _domain_name: *const c_void,
) -> *mut c_void {
    defs_dict_repr(obj, sel)
}
extern "C" fn defs_set_persistent_domain(
    obj: *mut c_void,
    sel: *const c_char,
    dict: *const c_void,
    _domain_name: *const c_void,
) {
    if let Some(pairs) = crate::collections::nsdict_to_pairs(dict) {
        for (k, v) in pairs {
            defs_set_obj_for_key(obj, sel, v, k);
        }
    }
}

// --- NSProcessInfo ---

static GUEST_PROCESS_ARGS: OnceLock<Mutex<Vec<String>>> = OnceLock::new();

/// Set the guest `argv` vector (starting with the guest executable path) so `NSProcessInfo`
/// exposes the macOS app's real arguments and `processName` rather than the host CLI wrapper's.
pub fn set_guest_process_args(exec_path: &str, program_args: &[String]) {
    let mut v = Vec::with_capacity(program_args.len() + 1);
    v.push(exec_path.to_string());
    v.extend(program_args.iter().cloned());
    *GUEST_PROCESS_ARGS.get_or_init(|| Mutex::new(Vec::new())).lock().unwrap() = v;
}

#[derive(Default)]
struct ProcessInfoData;

extern "C" fn procinfo_shared(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    *PROCINFO_SINGLETON.get_or_init(|| {
        pin_immortal(alloc_with_payload(
            *NS_PROCINFO_CLS.get().unwrap() as *const ObjcClass,
            ProcessInfoData,
        )) as usize
    }) as *mut c_void
}
extern "C" fn procinfo_thermal_state(_obj: *const c_void, _sel: *const c_char) -> isize {
    0 // NSProcessInfoThermalStateNominal
}
extern "C" fn procinfo_name(_obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let guest_first = GUEST_PROCESS_ARGS
        .get()
        .and_then(|m| m.lock().ok().and_then(|v| v.first().cloned()));
    let name = guest_first
        .or_else(|| std::env::args().next())
        .and_then(|a| Path::new(&a).file_name().map(|f| f.to_string_lossy().into_owned()))
        .unwrap_or_default();
    nsstring_from_str(&name)
}
extern "C" fn procinfo_pid(_obj: *const c_void, _sel: *const c_char) -> i32 { std::process::id() as i32 }
extern "C" fn procinfo_args(_obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let guest = GUEST_PROCESS_ARGS
        .get()
        .and_then(|m| m.lock().ok().map(|v| v.clone()))
        .filter(|v| !v.is_empty());
    let items: Vec<*mut c_void> = match guest {
        Some(v) => v.iter().map(|a| nsstring_from_str(a)).collect(),
        None => std::env::args().map(|a| nsstring_from_str(&a)).collect(),
    };
    let arr = nsarray_from_vec(items.clone());
    for i in items { objc_release(i); }
    arr
}
extern "C" fn procinfo_env(_obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let pairs: Vec<(*mut c_void, *mut c_void)> = std::env::vars().map(|(k, v)| (nsstring_from_str(&k), nsstring_from_str(&v))).collect();
    let dict = nsdict_from_pairs(pairs.clone());
    for (k, v) in pairs { objc_release(k); objc_release(v); }
    dict
}
/// Seconds since the computer started, not counting time asleep (as on a Mac).
extern "C" fn procinfo_uptime(_obj: *const c_void, _sel: *const c_char) -> f64 {
    let mut ts = libc_timespec { tv_sec: 0, tv_nsec: 0 };
    // CLOCK_MONOTONIC
    unsafe { clock_gettime(1, &mut ts) };
    ts.tv_sec as f64 + ts.tv_nsec as f64 / 1e9
}
#[repr(C)]
struct libc_timespec {
    tv_sec: i64,
    tv_nsec: i64,
}
extern "C" {
    fn clock_gettime(clock: i32, ts: *mut libc_timespec) -> i32;
}
extern "C" fn procinfo_ncpu(_obj: *const c_void, _sel: *const c_char) -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1)
}
extern "C" fn procinfo_host_name(_obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let mut buf = [0u8; 256];
    let mut len = buf.len();
    let key = CString::new("kern.hostname").unwrap();
    let rc = obuntu_abi_darwin::sysctl::darwin_sysctlbyname(key.as_ptr(), buf.as_mut_ptr() as *mut c_void, &mut len, std::ptr::null_mut(), 0);
    let host = if rc == 0 && len > 0 {
        let end = buf[..len.min(buf.len())].iter().position(|&b| b == 0).unwrap_or(len.min(buf.len()));
        String::from_utf8_lossy(&buf[..end]).into_owned()
    } else {
        "obuntu-mac".into()
    };
    nsstring_from_str(&host)
}
extern "C" fn procinfo_os_ver(_obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    use obuntu_abi_darwin::os_identity::{MACOS_BUILD, MACOS_VERSION_STRING};
    nsstring_from_str(&format!("Version {MACOS_VERSION_STRING} (Build {MACOS_BUILD})"))
}
extern "C" fn procinfo_phys_mem(_obj: *const c_void, _sel: *const c_char) -> u64 {
    let mut mem = 0u64;
    let mut len = std::mem::size_of::<u64>();
    let key = CString::new("hw.memsize").unwrap();
    let rc = obuntu_abi_darwin::sysctl::darwin_sysctlbyname(key.as_ptr(), &mut mem as *mut u64 as *mut c_void, &mut len, std::ptr::null_mut(), 0);
    if rc == 0 && mem > 0 { mem } else { 8 * 1024 * 1024 * 1024u64 }
}
extern "C" fn procinfo_globally_unique_str(_obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_from_str(&format_uuid_bytes(&gen_uuid_v4_bytes()))
}

pub extern "C" fn ns_user_name() -> *mut c_void {
    let user = std::env::var("USER")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "user".into());
    nsstring_from_str(&user)
}
pub extern "C" fn ns_full_user_name() -> *mut c_void {
    let user = std::env::var("USER")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Obuntu User".into());
    nsstring_from_str(&user)
}
pub extern "C" fn ns_temporary_directory() -> *mut c_void {
    let mut t = std::env::temp_dir().to_string_lossy().into_owned();
    if !t.ends_with('/') { t.push('/'); }
    nsstring_from_str(&t)
}
pub extern "C" fn ns_home_directory() -> *mut c_void {
    nsstring_from_str(&std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()))
}
pub extern "C" fn ns_home_directory_for_user(_user: *const c_void) -> *mut c_void {
    ns_home_directory()
}
pub extern "C" fn ns_openstep_root_directory() -> *mut c_void {
    nsstring_from_str("/")
}

// --- NSObject KVO Observer Registry ---

const NS_KVO_OPTION_NEW: usize = 0x1;
const NS_KVO_OPTION_OLD: usize = 0x2;
const NS_KVO_OPTION_INITIAL: usize = 0x4;
const NS_KVO_OPTION_PRIOR: usize = 0x8;
const NS_KVO_CHANGE_SETTING: i64 = 1;
const MAX_KVO_DEPTH: usize = 16;

thread_local! {
    static KVO_NOTIFY_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct KvoDepthGuard;

impl KvoDepthGuard {
    fn try_enter() -> Option<Self> {
        KVO_NOTIFY_DEPTH.with(|c| {
            let cur = c.get();
            if cur >= MAX_KVO_DEPTH {
                None
            } else {
                c.set(cur + 1);
                Some(KvoDepthGuard)
            }
        })
    }
}

impl Drop for KvoDepthGuard {
    fn drop(&mut self) {
        KVO_NOTIFY_DEPTH.with(|c| c.set(c.get().saturating_sub(1)));
    }
}

struct KvoEntry {
    target: usize,
    observer: usize,
    key_path: String,
    options: usize,
    context: usize,
}

static KVO_OBSERVERS: OnceLock<Mutex<Vec<KvoEntry>>> = OnceLock::new();

fn kvo_observers() -> &'static Mutex<Vec<KvoEntry>> {
    KVO_OBSERVERS.get_or_init(|| Mutex::new(Vec::new()))
}

#[cfg(test)]
pub(crate) fn kvo_observer_count(target: *const c_void) -> usize {
    kvo_observers()
        .lock()
        .unwrap()
        .iter()
        .filter(|e| e.target == target as usize)
        .count()
}

fn fire_kvo_observer(
    target: *mut c_void,
    observer: *mut c_void,
    key_path_obj: *const c_void,
    options: usize,
    context: usize,
    old_val: Option<*mut c_void>,
    is_prior: bool,
) {
    if target.is_null() || observer.is_null() || key_path_obj.is_null() {
        return;
    }
    let obs_cls = object_getClass(observer);
    let obs_sel = intern_sel("observeValueForKeyPath:ofObject:change:context:");
    if obs_cls.is_null() || !class_respondsToSelector(obs_cls, obs_sel) {
        return;
    }
    let Some(_guard) = KvoDepthGuard::try_enter() else {
        return;
    };

    let mut pairs: Vec<(*mut c_void, *mut c_void)> = Vec::with_capacity(4);
    let mut temp_objs: Vec<*mut c_void> = Vec::with_capacity(6);

    let kind_k = nsstring_from_str("kind");
    let kind_v = nsnumber_int(NS_KVO_CHANGE_SETTING);
    pairs.push((kind_k, kind_v));
    temp_objs.push(kind_k);
    temp_objs.push(kind_v);

    if is_prior {
        let prior_k = nsstring_from_str("notificationIsPrior");
        let prior_v = nsnumber_bool(true);
        pairs.push((prior_k, prior_v));
        temp_objs.push(prior_k);
        temp_objs.push(prior_v);
    }

    if (options & NS_KVO_OPTION_OLD) != 0 {
        if let Some(ov) = old_val {
            let old_k = nsstring_from_str("old");
            let val_or_null = if ov.is_null() { crate::json::nsnull_singleton() } else { ov };
            pairs.push((old_k, val_or_null));
            temp_objs.push(old_k);
        }
    }

    if !is_prior && (options & NS_KVO_OPTION_NEW) != 0 {
        let target_cls = object_getClass(target);
        let vkp_sel = intern_sel("valueForKeyPath:");
        let cur_val = if !target_cls.is_null() && class_respondsToSelector(target_cls, vkp_sel) {
            objc_msgSend(target, vkp_sel, key_path_obj as usize, 0, 0, 0)
        } else {
            std::ptr::null_mut()
        };
        let new_k = nsstring_from_str("new");
        let val_or_null = if cur_val.is_null() { crate::json::nsnull_singleton() } else { cur_val };
        pairs.push((new_k, val_or_null));
        temp_objs.push(new_k);
    }

    let change_dict = nsdict_from_pairs(pairs);
    for t in temp_objs {
        objc_release(t);
    }

    objc_msgSend(
        observer,
        obs_sel,
        key_path_obj as usize,
        target as usize,
        change_dict as usize,
        context,
    );
    objc_release(change_dict);
}

fn snapshot_matching_kvo_observers(target: *mut c_void, key_str: &str) -> Vec<(usize, String, usize, usize)> {
    let prefix = format!("{key_str}.");
    kvo_observers()
        .lock()
        .unwrap()
        .iter()
        .filter(|e| {
            e.target == target as usize && (e.key_path == key_str || e.key_path.starts_with(&prefix))
        })
        .map(|e| (e.observer, e.key_path.clone(), e.options, e.context))
        .collect()
}

fn notify_kvo_will_change(target: *mut c_void, key: *const c_void) {
    if target.is_null() {
        return;
    }
    let Some(key_str) = nsstring_to_string(key).filter(|s| !s.is_empty()) else { return };
    let matches = snapshot_matching_kvo_observers(target, &key_str);
    for (observer, kp, options, context) in matches {
        if (options & NS_KVO_OPTION_PRIOR) == 0 {
            continue;
        }
        let kp_obj = nsstring_from_str(&kp);
        let old_val = if (options & NS_KVO_OPTION_OLD) != 0 {
            let tcls = object_getClass(target);
            let vkp = intern_sel("valueForKeyPath:");
            let v = if !tcls.is_null() && class_respondsToSelector(tcls, vkp) {
                objc_msgSend(target, vkp, kp_obj as usize, 0, 0, 0)
            } else {
                std::ptr::null_mut()
            };
            Some(v)
        } else {
            None
        };
        fire_kvo_observer(target, observer as *mut c_void, kp_obj, options, context, old_val, true);
        objc_release(kp_obj);
    }
}

fn notify_kvo_did_change(target: *mut c_void, key: *const c_void, old_val: Option<*mut c_void>) {
    if target.is_null() {
        return;
    }
    let Some(key_str) = nsstring_to_string(key).filter(|s| !s.is_empty()) else { return };
    let matches = snapshot_matching_kvo_observers(target, &key_str);
    for (observer, kp, options, context) in matches {
        let kp_obj = nsstring_from_str(&kp);
        fire_kvo_observer(target, observer as *mut c_void, kp_obj, options, context, old_val, false);
        objc_release(kp_obj);
    }
}

extern "C" fn nsobject_kvo_add(
    target: *mut c_void,
    _sel: *const c_char,
    observer: *mut c_void,
    key_path: *const c_void,
    options: usize,
    context: *mut c_void,
) {
    if target.is_null() || observer.is_null() {
        return;
    }
    let kp = nsstring_to_string(key_path).unwrap_or_default();
    {
        kvo_observers().lock().unwrap().push(KvoEntry {
            target: target as usize,
            observer: observer as usize,
            key_path: kp.clone(),
            options,
            context: context as usize,
        });
    }
    if (options & NS_KVO_OPTION_INITIAL) != 0 {
        let (kp_obj, owned) = if !key_path.is_null() {
            (key_path, false)
        } else {
            (nsstring_from_str(&kp) as *const c_void, true)
        };
        fire_kvo_observer(target, observer, kp_obj, options, context as usize, None, false);
        if owned {
            objc_release(kp_obj as *mut c_void);
        }
    }
}

extern "C" fn nsobject_kvo_remove(
    target: *mut c_void,
    _sel: *const c_char,
    observer: *mut c_void,
    key_path: *const c_void,
) {
    if target.is_null() || observer.is_null() {
        return;
    }
    let kp = nsstring_to_string(key_path).unwrap_or_default();
    kvo_observers().lock().unwrap().retain(|e| {
        !(e.target == target as usize && e.observer == observer as usize && e.key_path == kp)
    });
}

extern "C" fn nsobject_kvo_remove_ctx(
    target: *mut c_void,
    _sel: *const c_char,
    observer: *mut c_void,
    key_path: *const c_void,
    context: *mut c_void,
) {
    if target.is_null() || observer.is_null() {
        return;
    }
    let kp = nsstring_to_string(key_path).unwrap_or_default();
    let ctx = context as usize;
    kvo_observers().lock().unwrap().retain(|e| {
        !(e.target == target as usize
            && e.observer == observer as usize
            && e.key_path == kp
            && (ctx == 0 || e.context == ctx))
    });
}

extern "C" fn nsobject_kvo_will_change(target: *mut c_void, _sel: *const c_char, key: *const c_void) {
    notify_kvo_will_change(target, key);
}

extern "C" fn nsobject_kvo_did_change(target: *mut c_void, _sel: *const c_char, key: *const c_void) {
    notify_kvo_did_change(target, key, None);
}

// --- NSObject Key-Value Coding (KVC) ---

static KVC_STORE: OnceLock<Mutex<HashMap<(usize, String), usize>>> = OnceLock::new();

fn kvc_store() -> &'static Mutex<HashMap<(usize, String), usize>> {
    KVC_STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn kvc_setter_name(key: &str) -> String {
    let mut chars = key.chars();
    match chars.next() {
        Some(first) => format!("set{}{}:", first.to_ascii_uppercase(), chars.as_str()),
        None => "set:".into(),
    }
}

extern "C" fn nsobject_set_value_for_key(
    target: *mut c_void,
    _sel: *const c_char,
    val: *mut c_void,
    key: *const c_void,
) {
    if target.is_null() {
        return;
    }
    let Some(k) = nsstring_to_string(key).filter(|s| !s.is_empty()) else { return };
    let cls = object_getClass(target);
    let setter = intern_sel(&kvc_setter_name(&k));
    if !cls.is_null() && class_respondsToSelector(cls, setter) {
        objc_msgSend(target, setter, val as usize, 0, 0, 0);
        return;
    }
    let old = {
        let mut g = kvc_store().lock().unwrap();
        if val.is_null() {
            g.remove(&(target as usize, k))
        } else {
            g.insert((target as usize, k), objc_retain(val) as usize)
        }
    };
    if let Some(prev) = old {
        objc_release(prev as *mut c_void);
    }
}

extern "C" fn nsobject_value_for_key(
    target: *mut c_void,
    _sel: *const c_char,
    key: *const c_void,
) -> *mut c_void {
    if target.is_null() {
        return std::ptr::null_mut();
    }
    let Some(k) = nsstring_to_string(key).filter(|s| !s.is_empty()) else {
        return std::ptr::null_mut();
    };
    let cls = object_getClass(target);
    let getter = intern_sel(&k);
    if !cls.is_null()
        && k != "valueForKey:"
        && k != "dealloc"
        && class_respondsToSelector(cls, getter)
    {
        return objc_msgSend(target, getter, 0, 0, 0, 0);
    }
    kvc_store()
        .lock()
        .unwrap()
        .get(&(target as usize, k))
        .copied()
        .unwrap_or(0) as *mut c_void
}

extern "C" fn nsobject_value_for_key_path(
    target: *mut c_void,
    _sel: *const c_char,
    key_path: *const c_void,
) -> *mut c_void {
    let Some(kp) = nsstring_to_string(key_path).filter(|s| !s.is_empty()) else {
        return std::ptr::null_mut();
    };
    let mut cur = target;
    let val_sel = intern_sel("valueForKey:");
    for part in kp.split('.') {
        if cur.is_null() {
            return std::ptr::null_mut();
        }
        let k = nsstring_from_str(part);
        let next = objc_msgSend(cur, val_sel, k as usize, 0, 0, 0);
        objc_release(k);
        cur = next;
    }
    cur
}

extern "C" fn nsobject_value_for_undef_key(
    _target: *mut c_void,
    _sel: *const c_char,
    _key: *const c_void,
) -> *mut c_void {
    std::ptr::null_mut()
}

extern "C" fn nsobject_set_value_for_undef_key(
    _target: *mut c_void,
    _sel: *const c_char,
    _val: *mut c_void,
    _key: *const c_void,
) {}

extern "C" fn nsobject_class_name(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let cls = obuntu_abi_objc::runtime::object_getClass(obj);
    let cname = unsafe { CStr::from_ptr(obuntu_abi_objc::runtime::class_getName(cls)).to_string_lossy() };
    nsstring_from_str(&cname)
}

extern "C" fn nsobject_cls_class_name(cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    let cname = unsafe { CStr::from_ptr(obuntu_abi_objc::runtime::class_getName(cls)).to_string_lossy() };
    nsstring_from_str(&cname)
}

pub fn register_system_classes() {
    crate::url_date::register_url_date_classes();

    // Foundation `NSObject` categories: `-className`/`+className`, KVO, and KVC
    let ns_obj = obuntu_abi_objc::runtime::ns_object_class() as *mut ObjcClass;
    add_method(ns_obj, "className", nsobject_class_name as *const c_void);
    add_class_method(ns_obj, "className", nsobject_cls_class_name as *const c_void);
    add_method(ns_obj, "addObserver:forKeyPath:options:context:", nsobject_kvo_add as *const c_void);
    add_method(ns_obj, "removeObserver:forKeyPath:", nsobject_kvo_remove as *const c_void);
    add_method(ns_obj, "removeObserver:forKeyPath:context:", nsobject_kvo_remove_ctx as *const c_void);
    add_method(ns_obj, "willChangeValueForKey:", nsobject_kvo_will_change as *const c_void);
    add_method(ns_obj, "didChangeValueForKey:", nsobject_kvo_did_change as *const c_void);
    add_method(ns_obj, "setValue:forKey:", nsobject_set_value_for_key as *const c_void);
    add_method(ns_obj, "valueForKey:", nsobject_value_for_key as *const c_void);
    add_method(ns_obj, "valueForKeyPath:", nsobject_value_for_key_path as *const c_void);
    add_method(ns_obj, "setValue:forUndefinedKey:", nsobject_set_value_for_undef_key as *const c_void);
    add_method(ns_obj, "valueForUndefinedKey:", nsobject_value_for_undef_key as *const c_void);

    let bundle = define_class::<BundleData>("NSBundle", std::ptr::null());
    add_class_method(bundle, "mainBundle", bundle_main as *const c_void);
    add_class_method(bundle, "bundleWithPath:", bundle_with_path as *const c_void);
    add_class_method(bundle, "bundleWithURL:", bundle_with_url as *const c_void);
    add_class_method(bundle, "bundleForClass:", bundle_for_class as *const c_void);
    add_class_method(bundle, "bundleWithIdentifier:", bundle_with_id as *const c_void);
    add_class_method(bundle, "allBundles", bundle_all as *const c_void);
    add_class_method(bundle, "allFrameworks", bundle_all as *const c_void);
    add_method(bundle, "initWithURL:", bundle_init_with_url as *const c_void);
    add_method(bundle, "initWithPath:", bundle_init_with_path as *const c_void);
    add_method(bundle, "bundlePath", bundle_path as *const c_void);
    add_method(bundle, "bundleURL", bundle_url as *const c_void);
    add_method(bundle, "bundleIdentifier", bundle_id as *const c_void);
    add_method(bundle, "resourcePath", bundle_resource_path as *const c_void);
    add_method(bundle, "resourceURL", bundle_resource_url as *const c_void);
    add_method(bundle, "executablePath", bundle_exec_path as *const c_void);
    add_method(bundle, "executableURL", bundle_exec_url as *const c_void);
    add_method(bundle, "infoDictionary", bundle_info_dict as *const c_void);
    add_method(bundle, "localizedInfoDictionary", bundle_info_dict as *const c_void);
    add_method(bundle, "objectForInfoDictionaryKey:", bundle_obj_for_info_key as *const c_void);
    add_method(bundle, "principalClass", bundle_principal_class as *const c_void);
    add_method(bundle, "pathForResource:ofType:", bundle_path_for_res as *const c_void);
    add_method(bundle, "pathForResource:ofType:inDirectory:", bundle_path_for_res_in_dir as *const c_void);
    add_method(bundle, "pathForResource:ofType:inDirectory:forLocalization:", bundle_path_for_res_in_dir_loc as *const c_void);
    add_method(bundle, "URLForResource:withExtension:subdirectory:localization:", bundle_url_for_res_sub_loc as *const c_void);
    add_method(bundle, "localizations", bundle_localizations as *const c_void);
    add_method(bundle, "preferredLocalizations", bundle_localizations as *const c_void);
    add_method(bundle, "URLForResource:withExtension:", bundle_url_for_res as *const c_void);
    add_method(bundle, "URLForResource:withExtension:subdirectory:", bundle_url_for_res_sub as *const c_void);
    add_method(bundle, "loadNibNamed:owner:topLevelObjects:", bundle_load_nib as *const c_void);
    add_method(bundle, "localizedStringForKey:value:table:", bundle_localized_string as *const c_void);
    add_method(bundle, "isEqualTo:", bundle_is_equal as *const c_void);
    add_method(bundle, "isEqual:", bundle_is_equal as *const c_void);
    let _ = NS_BUNDLE_CLS.set(bundle as usize);

    let fm = define_class::<FileManagerData>("NSFileManager", std::ptr::null());
    add_class_method(fm, "defaultManager", fm_default as *const c_void);
    add_method(fm, "fileExistsAtPath:", fm_exists as *const c_void);
    add_method(fm, "isReadableFileAtPath:", fm_readable as *const c_void);
    add_method(fm, "isWritableFileAtPath:", fm_writable as *const c_void);
    add_method(fm, "isExecutableFileAtPath:", fm_executable as *const c_void);
    add_method(fm, "isDeletableFileAtPath:", fm_deletable as *const c_void);
    let dict = crate::payload::get_class("NSDictionary") as *mut ObjcClass;
    add_method(dict, "fileCreationDate", attr_creation_date as *const c_void);
    add_method(dict, "fileModificationDate", attr_modification_date as *const c_void);
    add_method(dict, "fileType", attr_type as *const c_void);
    add_method(dict, "fileSize", attr_size as *const c_void);
    add_method(dict, "filePosixPermissions", attr_permissions as *const c_void);
    add_method(fm, "fileExistsAtPath:isDirectory:", fm_exists_dir as *const c_void);
    add_method(fm, "createDirectoryAtPath:withIntermediateDirectories:attributes:error:", fm_create_dir as *const c_void);
    add_method(fm, "createDirectoryAtURL:withIntermediateDirectories:attributes:error:", fm_create_dir_url as *const c_void);
    add_method(fm, "removeItemAtPath:error:", fm_remove as *const c_void);
    add_method(fm, "removeItemAtURL:error:", fm_remove_url as *const c_void);
    add_method(fm, "copyItemAtPath:toPath:error:", fm_copy_path as *const c_void);
    add_method(fm, "copyItemAtURL:toURL:error:", fm_copy_url as *const c_void);
    add_method(fm, "moveItemAtPath:toPath:error:", fm_move_path as *const c_void);
    add_method(fm, "moveItemAtURL:toURL:error:", fm_move_url as *const c_void);
    add_method(fm, "replaceItemAtURL:withItemAtURL:backupItemName:options:resultingItemURL:error:", fm_replace_item_at_url as *const c_void);
    add_method(fm, "contentsOfDirectoryAtPath:error:", fm_contents_dir as *const c_void);
    add_method(fm, "contentsOfDirectoryAtURL:includingPropertiesForKeys:options:error:", fm_contents_dir_url as *const c_void);
    add_method(fm, "contentsAtPath:", fm_contents_at_path as *const c_void);
    add_method(fm, "currentDirectoryPath", fm_cwd as *const c_void);
    add_method(fm, "changeCurrentDirectoryPath:", fm_change_cwd as *const c_void);
    add_method(fm, "temporaryDirectory", fm_tmp_dir as *const c_void);
    add_method(fm, "URLsForDirectory:inDomains:", fm_urls_for_dir as *const c_void);
    add_method(fm, "URLForDirectory:inDomain:appropriateForURL:create:error:", fm_url_for_dir as *const c_void);
    add_method(fm, "containerURLForSecurityApplicationGroupIdentifier:", fm_container_url as *const c_void);
    add_method(fm, "homeDirectoryForCurrentUser", fm_home_dir as *const c_void);
    add_method(fm, "attributesOfItemAtPath:error:", fm_attrs_of_item as *const c_void);
    add_method(fm, "displayNameAtPath:", fm_display_name as *const c_void);
    add_method(fm, "enumeratorAtURL:includingPropertiesForKeys:options:errorHandler:", fm_enumerator_at_url as *const c_void);
    let _ = NS_FM_CLS.set(fm as usize);

    let enumerator = define_class::<EnumeratorData>("NSEnumerator", std::ptr::null());
    add_method(enumerator, "nextObject", enum_next_obj as *const c_void);
    add_method(enumerator, "allObjects", enum_all_objects as *const c_void);
    add_method(enumerator, "countByEnumeratingWithState:objects:count:", enum_fast_enum as *const c_void);
    let _ = NS_ENUM_CLS.set(enumerator as usize);

    let dir_enum = define_class::<EnumeratorData>("NSDirectoryEnumerator", enumerator);
    add_method(dir_enum, "skipDescendants", enum_skip_descendants as *const c_void);
    let _ = NS_DIR_ENUM_CLS.set(dir_enum as usize);

    let defs = define_class::<DefaultsPayload>("NSUserDefaults", std::ptr::null());
    add_class_method(defs, "standardUserDefaults", defs_standard as *const c_void);
    add_method(defs, "initWithSuiteName:", defs_init_suite as *const c_void);
    add_method(defs, "objectForKey:", defs_obj_for_key as *const c_void);
    add_method(defs, "stringForKey:", defs_obj_for_key as *const c_void);
    add_method(defs, "dictionaryForKey:", defs_dict_for_key as *const c_void);
    add_method(defs, "arrayForKey:", defs_array_for_key as *const c_void);
    add_method(defs, "stringArrayForKey:", defs_string_array_for_key as *const c_void);
    add_method(defs, "dataForKey:", defs_data_for_key as *const c_void);
    add_method(defs, "dictionaryRepresentation", defs_dict_repr as *const c_void);
    add_method(defs, "integerForKey:", defs_int_for_key as *const c_void);
    add_method(defs, "boolForKey:", defs_bool_for_key as *const c_void);
    add_method(defs, "doubleForKey:", defs_double_for_key as *const c_void);
    add_method(defs, "floatForKey:", defs_float_for_key as *const c_void);
    add_method(defs, "URLForKey:", defs_url_for_key as *const c_void);
    add_method(defs, "setObject:forKey:", defs_set_obj_for_key as *const c_void);
    add_method(defs, "setValue:forKey:", defs_set_obj_for_key as *const c_void);
    add_method(defs, "valueForKey:", defs_obj_for_key as *const c_void);
    add_method(defs, "removeObjectForKey:", defs_remove_key as *const c_void);
    add_method(defs, "setInteger:forKey:", defs_set_int as *const c_void);
    add_method(defs, "setBool:forKey:", defs_set_bool as *const c_void);
    add_method(defs, "setDouble:forKey:", defs_set_double as *const c_void);
    add_method(defs, "setFloat:forKey:", defs_set_float as *const c_void);
    add_method(defs, "setURL:forKey:", defs_set_url as *const c_void);
    add_method(defs, "registerDefaults:", defs_register_defaults as *const c_void);
    add_method(defs, "persistentDomainForName:", defs_persistent_domain as *const c_void);
    add_method(defs, "setPersistentDomain:forName:", defs_set_persistent_domain as *const c_void);
    add_method(defs, "addSuiteNamed:", defs_add_suite as *const c_void);
    add_method(defs, "synchronize", defs_sync as *const c_void);
    let _ = NS_DEFAULTS_CLS.set(defs as usize);

    let pi = define_class::<ProcessInfoData>("NSProcessInfo", std::ptr::null());
    add_class_method(pi, "processInfo", procinfo_shared as *const c_void);
    add_method(pi, "processName", procinfo_name as *const c_void);
    add_method(pi, "processIdentifier", procinfo_pid as *const c_void);
    add_method(pi, "arguments", procinfo_args as *const c_void);
    add_method(pi, "environment", procinfo_env as *const c_void);
    add_method(pi, "processorCount", procinfo_ncpu as *const c_void);
    add_method(pi, "systemUptime", procinfo_uptime as *const c_void);
    add_method(pi, "activeProcessorCount", procinfo_ncpu as *const c_void);
    add_method(pi, "hostName", procinfo_host_name as *const c_void);
    add_method(pi, "operatingSystemVersionString", procinfo_os_ver as *const c_void);
    add_method(pi, "operatingSystemVersion", procinfo_os_ver_struct as *const c_void);
    add_method(pi, "isOperatingSystemAtLeastVersion:", procinfo_is_os_at_least as *const c_void);
    add_method(pi, "physicalMemory", procinfo_phys_mem as *const c_void);
    add_method(pi, "thermalState", procinfo_thermal_state as *const c_void);
    add_method(pi, "globallyUniqueString", procinfo_globally_unique_str as *const c_void);
    let _ = NS_PROCINFO_CLS.set(pi as usize);

    // NSLocale
    let loc = define_class::<Mutex<LocaleData>>("NSLocale", std::ptr::null());
    add_class_method(loc, "localeWithLocaleIdentifier:", locale_with_id as *const c_void);
    add_class_method(loc, "currentLocale", locale_current as *const c_void);
    add_class_method(loc, "autoupdatingCurrentLocale", locale_current as *const c_void);
    add_class_method(loc, "systemLocale", locale_system as *const c_void);
    add_class_method(loc, "preferredLanguages", locale_preferred_langs as *const c_void);
    add_class_method(loc, "availableLocaleIdentifiers", locale_available_ids as *const c_void);
    add_method(loc, "initWithLocaleIdentifier:", locale_init_with_id as *const c_void);
    add_method(loc, "localeIdentifier", locale_id as *const c_void);
    add_method(loc, "languageCode", locale_lang_code as *const c_void);
    add_method(loc, "countryCode", locale_country_code as *const c_void);
    add_method(loc, "regionCode", locale_country_code as *const c_void);
    add_method(loc, "scriptCode", locale_script_code as *const c_void);
    add_method(loc, "variantCode", locale_variant_code as *const c_void);
    add_method(loc, "objectForKey:", locale_obj_for_key as *const c_void);
    add_method(loc, "displayNameForKey:value:", locale_display_name as *const c_void);
    for (sel, f) in [
        ("localizedStringForLocaleIdentifier:", locale_named::<0> as *const c_void),
        ("localizedStringForLanguageCode:", locale_named::<1> as *const c_void),
        ("localizedStringForCountryCode:", locale_named::<2> as *const c_void),
        ("localizedStringForScriptCode:", locale_named::<3> as *const c_void),
        ("decimalSeparator", locale_property::<0> as *const c_void),
        ("groupingSeparator", locale_property::<1> as *const c_void),
        ("currencySymbol", locale_property::<2> as *const c_void),
        ("currencyCode", locale_property::<3> as *const c_void),
        ("usesMetricSystem", locale_is_metric as *const c_void),
        ("isEqual:", locale_equal as *const c_void),
    ] {
        add_method(loc, sel, f);
    }
    add_class_method(loc, "componentsFromLocaleIdentifier:", locale_parts as *const c_void);
    let _ = NS_LOCALE_CLS.set(loc as usize);

    // NSAutoreleasePool
    let pool = define_class::<AutoPoolData>("NSAutoreleasePool", std::ptr::null());
    add_method(pool, "init", pool_init as *const c_void);
    add_method(pool, "drain", pool_drain as *const c_void);
    add_method(pool, "release", pool_drain as *const c_void);

    // NSUUID
    let uuid_cls = define_class::<UuidData>("NSUUID", std::ptr::null());
    add_class_method(uuid_cls, "UUID", uuid_new as *const c_void);
    add_method(uuid_cls, "init", uuid_init as *const c_void);
    add_method(uuid_cls, "initWithUUIDString:", uuid_init_with_string as *const c_void);
    add_method(uuid_cls, "initWithUUIDBytes:", uuid_init_with_bytes as *const c_void);
    add_method(uuid_cls, "getUUIDBytes:", uuid_get_bytes as *const c_void);
    add_method(uuid_cls, "UUIDString", uuid_string as *const c_void);
    add_method(uuid_cls, "isEqual:", uuid_is_equal as *const c_void);
    let _ = NS_UUID_CLS.set(uuid_cls as usize);
}

struct UuidData([u8; 16]);
static NS_UUID_CLS: OnceLock<usize> = OnceLock::new();
static UUID_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn gen_uuid_v4_bytes() -> [u8; 16] {
    let n = UUID_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let hi = t ^ n.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let lo = t.wrapping_mul(0xbf58_476d_1ce4_e5b9) ^ n.rotate_left(17);
    let mut b = [0u8; 16];
    b[..8].copy_from_slice(&hi.to_be_bytes());
    b[8..].copy_from_slice(&lo.to_be_bytes());
    b[6] = (b[6] & 0x0f) | 0x40; // version 4
    b[8] = (b[8] & 0x3f) | 0x80; // variant RFC 4122
    b
}

fn format_uuid_bytes(b: &[u8; 16]) -> String {
    format!(
        "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

fn parse_uuid_string(s: &str) -> Option<[u8; 16]> {
    let raw = s.as_bytes();
    if raw.len() != 36 || raw[8] != b'-' || raw[13] != b'-' || raw[18] != b'-' || raw[23] != b'-' {
        return None;
    }
    let hex_val = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    let mut out = [0u8; 16];
    let mut idx = 0usize;
    let mut i = 0usize;
    while i < 36 {
        if i == 8 || i == 13 || i == 18 || i == 23 {
            i += 1;
            continue;
        }
        let hi = hex_val(raw[i])?;
        let lo = hex_val(raw[i + 1])?;
        out[idx] = (hi << 4) | lo;
        idx += 1;
        i += 2;
    }
    Some(out)
}

extern "C" fn uuid_new(cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    alloc_with_payload(cls, UuidData(gen_uuid_v4_bytes()))
}
extern "C" fn uuid_init(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let _ = unsafe { crate::payload::payload_init_if_null::<UuidData>(obj) };
    obj
}
extern "C" fn uuid_init_with_string(obj: *mut c_void, _sel: *const c_char, s: *const c_void) -> *mut c_void {
    let Some(text) = nsstring_to_string(s) else { return std::ptr::null_mut() };
    let Some(bytes) = parse_uuid_string(&text) else { return std::ptr::null_mut() };
    if set_payload(obj, UuidData(bytes)) {
        obj
    } else {
        alloc_with_payload(*NS_UUID_CLS.get().unwrap() as *const ObjcClass, UuidData(bytes))
    }
}
extern "C" fn uuid_init_with_bytes(obj: *mut c_void, _sel: *const c_char, bytes_ptr: *const u8) -> *mut c_void {
    if (bytes_ptr as usize) < 0x1000 {
        return std::ptr::null_mut();
    }
    let mut bytes = [0u8; 16];
    unsafe { std::ptr::copy_nonoverlapping(bytes_ptr, bytes.as_mut_ptr(), 16); }
    if set_payload(obj, UuidData(bytes)) {
        obj
    } else {
        alloc_with_payload(*NS_UUID_CLS.get().unwrap() as *const ObjcClass, UuidData(bytes))
    }
}
extern "C" fn uuid_get_bytes(obj: *const c_void, _sel: *const c_char, out_ptr: *mut u8) {
    if (out_ptr as usize) < 0x1000 {
        return;
    }
    let bytes = unsafe { payload_ref::<UuidData>(obj) }.map(|u| u.0).unwrap_or([0u8; 16]);
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_ptr, 16); }
}
impl Default for UuidData {
    fn default() -> Self { Self(gen_uuid_v4_bytes()) }
}
extern "C" fn uuid_string(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let bytes = unsafe { payload_ref::<UuidData>(obj) }.map(|u| u.0).unwrap_or_else(gen_uuid_v4_bytes);
    nsstring_from_str(&format_uuid_bytes(&bytes))
}
extern "C" fn uuid_is_equal(obj: *const c_void, _sel: *const c_char, other: *const c_void) -> bool {
    match (unsafe { payload_ref::<UuidData>(obj) }, unsafe { payload_ref::<UuidData>(other) }) {
        (Some(a), Some(b)) => a.0 == b.0,
        _ => obj == other,
    }
}

#[derive(Clone)]
struct LocaleData {
    identifier: String,
    language_code: String,
    script_code: Option<String>,
    country_code: Option<String>,
    variant_code: Option<String>,
}

impl Default for LocaleData {
    fn default() -> Self {
        parse_locale_identifier(&default_env_locale_id())
    }
}

/// The locale the user's settings name, such as `en_GB`.
pub fn current_locale_identifier() -> String {
    default_env_locale_id()
}

fn default_env_locale_id() -> String {
    let env_lang = std::env::var("LC_ALL").ok().filter(|l| !l.is_empty()).or_else(|| std::env::var("LANG").ok()).unwrap_or_else(|| "en_US".into());
    let base = env_lang.split('.').next().unwrap_or("en_US");
    if base.is_empty() || base == "C" || base == "POSIX" {
        "en_US".into()
    } else {
        base.to_owned()
    }
}

fn parse_locale_identifier(raw: &str) -> LocaleData {
    let trimmed = raw.trim();
    let base_id = trimmed.split('.').next().unwrap_or(trimmed);
    let core = base_id.split('@').next().unwrap_or(base_id);
    let normalized_id = if trimmed.is_empty() {
        String::new()
    } else {
        trimmed.to_owned()
    };
    let mut parts = core.split(['_', '-']).filter(|p| !p.is_empty());
    let language_code = parts.next().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
    let mut script_code = None;
    let mut country_code = None;
    let mut variant_code = None;
    for tok in parts {
        if script_code.is_none() && tok.len() == 4 && tok.chars().all(|c| c.is_ascii_alphabetic()) {
            let mut chs = tok.chars();
            let first = chs.next().unwrap().to_ascii_uppercase();
            let rest: String = chs.map(|c| c.to_ascii_lowercase()).collect();
            script_code = Some(format!("{first}{rest}"));
        } else if country_code.is_none()
            && ((tok.len() == 2 && tok.chars().all(|c| c.is_ascii_alphabetic()))
                || (tok.len() == 3 && tok.chars().all(|c| c.is_ascii_digit())))
        {
            country_code = Some(tok.to_ascii_uppercase());
        } else if variant_code.is_none() {
            variant_code = Some(tok.to_ascii_uppercase());
        }
    }
    LocaleData {
        identifier: normalized_id,
        language_code,
        script_code,
        country_code,
        variant_code,
    }
}

#[derive(Default)]
struct AutoPoolData { token: std::sync::atomic::AtomicUsize }
static NS_LOCALE_CLS: OnceLock<usize> = OnceLock::new();
static CURRENT_LOCALE_SINGLETON: OnceLock<usize> = OnceLock::new();
static SYSTEM_LOCALE_SINGLETON: OnceLock<usize> = OnceLock::new();

extern "C" fn defs_init_suite(_obj: *mut c_void, sel: *const c_char, _suite: *const c_void) -> *mut c_void {
    defs_standard(*NS_DEFAULTS_CLS.get().unwrap() as *const ObjcClass, sel)
}

/// Standard 24-byte Foundation `NSOperatingSystemVersion` struct.
/// Returning this by value from an `extern "C"` fn automatically uses the native indirect
/// struct-return ABI on BOTH x86_64 SysV (`rdi = sret, rsi = self, rdx = _cmd`) AND
/// arm64 AAPCS64 (`x8 = sret, x0 = self, x1 = _cmd`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NSOperatingSystemVersion {
    pub major: isize,
    pub minor: isize,
    pub patch: isize,
}

extern "C" fn procinfo_os_ver_struct(_obj: *const c_void, _sel: *const c_char) -> NSOperatingSystemVersion {
    let (major, minor, patch) = obuntu_abi_darwin::os_identity::MACOS_VERSION;
    NSOperatingSystemVersion { major: major as isize, minor: minor as isize, patch: patch as isize }
}
/// `-isOperatingSystemAtLeastVersion:(NSOperatingSystemVersion)v` (24-byte struct argument).
/// x86_64 callers pass it by value on the stack (`by_value`); arm64 callers pass its address in
/// the third argument register (`by_ref`, after register marshalling).
extern "C" fn procinfo_is_os_at_least(
    _obj: *const c_void,
    _sel: *const c_char,
    by_ref: *const NSOperatingSystemVersion,
    by_value: NSOperatingSystemVersion,
) -> bool {
    let v = if obuntu_abi_darwin::os_identity::guest_is_arm64() {
        if by_ref.is_null() {
            return false;
        }
        unsafe { *by_ref }
    } else {
        by_value
    };
    let part = |x: isize| u32::try_from(x).unwrap_or(0);
    obuntu_abi_darwin::os_identity::is_at_least(part(v.major), part(v.minor), part(v.patch))
}
extern "C" fn locale_current(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    *CURRENT_LOCALE_SINGLETON.get_or_init(|| {
        let data = parse_locale_identifier(&default_env_locale_id());
        pin_immortal(alloc_with_payload(
            *NS_LOCALE_CLS.get().unwrap() as *const ObjcClass,
            Mutex::new(data),
        )) as usize
    }) as *mut c_void
}
extern "C" fn locale_system(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    *SYSTEM_LOCALE_SINGLETON.get_or_init(|| {
        let data = parse_locale_identifier("en_US_POSIX");
        pin_immortal(alloc_with_payload(
            *NS_LOCALE_CLS.get().unwrap() as *const ObjcClass,
            Mutex::new(data),
        )) as usize
    }) as *mut c_void
}
extern "C" fn locale_with_id(cls: *const ObjcClass, _sel: *const c_char, ident: *const c_void) -> *mut c_void {
    let raw = nsstring_to_string(ident).unwrap_or_else(default_env_locale_id);
    alloc_with_payload(cls, Mutex::new(parse_locale_identifier(&raw)))
}
extern "C" fn locale_init_with_id(obj: *mut c_void, _sel: *const c_char, ident: *const c_void) -> *mut c_void {
    let raw = nsstring_to_string(ident).unwrap_or_else(default_env_locale_id);
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<LocaleData>>(obj) } {
        *m.lock().unwrap() = parse_locale_identifier(&raw);
    }
    obj
}
extern "C" fn locale_preferred_langs(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    // `LANGUAGE` lists several, most wanted first.
    let listed = std::env::var("LANGUAGE").unwrap_or_default();
    let mut languages: Vec<String> = listed.split(':').filter(|l| !l.is_empty() && *l != "C").map(|l| l.replace('_', "-")).collect();
    languages.push(current_locale_identifier().replace('_', "-"));
    let mut seen = std::collections::HashSet::new();
    languages.retain(|l| seen.insert(l.clone()));
    let items: Vec<*mut c_void> = languages.iter().map(|l| nsstring_from_str(l)).collect();
    let arr = nsarray_from_vec(items.clone());
    items.into_iter().for_each(|i| objc_release(i));
    arr
}
extern "C" fn locale_available_ids(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    let items: Vec<*mut c_void> = crate::icu::locales().iter().map(|s| nsstring_from_str(s)).collect();
    let arr = nsarray_from_vec(items.clone());
    for p in items {
        objc_release(p);
    }
    arr
}
fn locale_snapshot(obj: *const c_void) -> LocaleData {
    unsafe { payload_ref::<Mutex<LocaleData>>(obj) }
        .map(|m| m.lock().unwrap().clone())
        .unwrap_or_default()
}
extern "C" fn locale_id(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_from_str(&locale_snapshot(obj).identifier)
}
extern "C" fn locale_lang_code(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_from_str(&locale_snapshot(obj).language_code)
}
extern "C" fn locale_country_code(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    match locale_snapshot(obj).country_code {
        Some(c) => nsstring_from_str(&c),
        None => std::ptr::null_mut(),
    }
}
extern "C" fn locale_script_code(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    match locale_snapshot(obj).script_code {
        Some(s) => nsstring_from_str(&s),
        None => std::ptr::null_mut(),
    }
}
extern "C" fn locale_variant_code(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    match locale_snapshot(obj).variant_code {
        Some(v) => nsstring_from_str(&v),
        None => std::ptr::null_mut(),
    }
}
extern "C" fn locale_obj_for_key(obj: *const c_void, _sel: *const c_char, key: *const c_void) -> *mut c_void {
    let data = locale_snapshot(obj);
    let k = nsstring_to_string(key).unwrap_or_default();
    let country = data.country_code.as_deref().unwrap_or("");
    use crate::icu::number;
    const CURRENCY_STYLE: i32 = 2;
    let numbers = || crate::icu::NumberFormat::new(CURRENCY_STYLE, &data.identifier);
    match k.as_str() {
        "kCFLocaleIdentifierKey" | "NSLocaleIdentifier" => nsstring_from_str(&data.identifier),
        "kCFLocaleLanguageCodeKey" | "NSLocaleLanguageCode" => nsstring_from_str(&data.language_code),
        "kCFLocaleCountryCodeKey" | "NSLocaleCountryCode" => {
            data.country_code.as_deref().map(nsstring_from_str).unwrap_or(std::ptr::null_mut())
        }
        "kCFLocaleScriptCodeKey" | "NSLocaleScriptCode" => {
            data.script_code.as_deref().map(nsstring_from_str).unwrap_or(std::ptr::null_mut())
        }
        "kCFLocaleVariantCodeKey" | "NSLocaleVariantCode" => {
            data.variant_code.as_deref().map(nsstring_from_str).unwrap_or(std::ptr::null_mut())
        }
        "kCFLocaleDecimalSeparatorKey" | "NSLocaleDecimalSeparator" => numbers().symbol(number::DECIMAL_SEPARATOR).as_str().into_ns(),
        "kCFLocaleGroupingSeparatorKey" | "NSLocaleGroupingSeparator" => numbers().symbol(number::GROUPING_SEPARATOR).as_str().into_ns(),
        "kCFLocaleCurrencySymbolKey" | "NSLocaleCurrencySymbol" => numbers().symbol(number::CURRENCY).as_str().into_ns(),
        "kCFLocaleCurrencyCodeKey" | "NSLocaleCurrencyCode" => match country {
            "" => std::ptr::null_mut(),
            _ => numbers().text(number::CURRENCY_CODE).as_str().into_ns(),
        },
        "kCFLocaleMeasurementSystemKey" | "NSLocaleMeasurementSystem" => {
            ["Metric", "U.S.", "U.K."][crate::icu::measurement_system(&data.identifier).clamp(0, 2) as usize].into_ns()
        }
        "kCFLocaleUsesMetricSystemKey" | "NSLocaleUsesMetricSystem" => nsnumber_bool(crate::icu::measurement_system(&data.identifier) != 1),
        "kCFLocaleCalendarKey" | "NSLocaleCalendar" => {
            let cal_cls = crate::payload::get_class("NSCalendar") as *mut c_void;
            if cal_cls.is_null() {
                std::ptr::null_mut()
            } else {
                objc_msgSend(cal_cls, intern_sel("currentCalendar"), 0, 0, 0, 0)
            }
        }
        "kCFLocaleQuotationBeginDelimiterKey" | "NSLocaleQuotationBeginDelimiterKey" => {
            nsstring_from_str("\u{201C}")
        }
        "kCFLocaleQuotationEndDelimiterKey" | "NSLocaleQuotationEndDelimiterKey" => {
            nsstring_from_str("\u{201D}")
        }
        _ => nsstring_from_str(&data.identifier),
    }
}
extern "C" fn locale_display_name(
    obj: *const c_void,
    _sel: *const c_char,
    key: *const c_void,
    val: *const c_void,
) -> *mut c_void {
    use crate::icu::{locale_name, Part};
    let Some(v) = nsstring_to_string(val) else { return std::ptr::null_mut() };
    let own = locale_snapshot(obj).identifier;
    let name = match nsstring_to_string(key).unwrap_or_default().as_str() {
        "kCFLocaleIdentifierKey" | "NSLocaleIdentifier" => locale_name(Part::All, &v, &own),
        "kCFLocaleLanguageCodeKey" | "NSLocaleLanguageCode" => locale_name(Part::Language, &v, &own),
        "kCFLocaleCountryCodeKey" | "NSLocaleCountryCode" => locale_name(Part::Region, &format!("und_{v}"), &own),
        // The name of the script is what the name of an unknown language in it is.
        "kCFLocaleScriptCodeKey" | "NSLocaleScriptCode" => locale_name(Part::Script, &format!("und_{v}"), &own),
        _ => String::new(),
    };
    // What has no name comes back as itself.
    if name.is_empty() || name == v { std::ptr::null_mut() } else { nsstring_from_str(&name) }
}
/// `-localizedStringForLanguageCode:` and the like: the display name for that key.
extern "C" fn locale_named<const KEY: usize>(obj: *const c_void, sel: *const c_char, val: *const c_void) -> *mut c_void {
    let key = nsstring_from_str(["NSLocaleIdentifier", "NSLocaleLanguageCode", "NSLocaleCountryCode", "NSLocaleScriptCode"][KEY]);
    let name = locale_display_name(obj, sel, key, val);
    objc_release(key);
    name
}
/// `-decimalSeparator` and the like: the locale's object for that key.
extern "C" fn locale_property<const KEY: usize>(obj: *const c_void, sel: *const c_char) -> *mut c_void {
    let key = nsstring_from_str(["NSLocaleDecimalSeparator", "NSLocaleGroupingSeparator", "NSLocaleCurrencySymbol", "NSLocaleCurrencyCode"][KEY]);
    let value = locale_obj_for_key(obj, sel, key);
    objc_release(key);
    value
}
extern "C" fn locale_is_metric(obj: *const c_void, _sel: *const c_char) -> bool {
    crate::icu::measurement_system(&locale_snapshot(obj).identifier) != 1
}
extern "C" fn locale_equal(obj: *const c_void, _sel: *const c_char, other: *const c_void) -> bool {
    obj == other || obuntu_abi_objc::runtime::objc_opt_isKindOfClass(other, *NS_LOCALE_CLS.get().unwrap() as *const ObjcClass) && locale_snapshot(obj).identifier == locale_snapshot(other).identifier
}
/// The parts of an identifier, by locale key.
extern "C" fn locale_parts(_: *const c_void, _sel: *const c_char, ident: *const c_void) -> *mut c_void {
    let d = parse_locale_identifier(&nsstring_to_string(ident).unwrap_or_default());
    let parts = [
        ("kCFLocaleLanguageCodeKey", Some(d.language_code)),
        ("kCFLocaleScriptCodeKey", d.script_code),
        ("kCFLocaleCountryCodeKey", d.country_code),
        ("kCFLocaleVariantCodeKey", d.variant_code),
    ];
    let pairs = parts.into_iter().filter_map(|(k, v)| Some((nsstring_from_str(k), nsstring_from_str(&v?)))).collect();
    crate::collections::nsdict_from_pairs(pairs)
}
trait IntoNs {
    fn into_ns(self) -> *mut c_void;
}
impl IntoNs for &str {
    fn into_ns(self) -> *mut c_void {
        nsstring_from_str(self)
    }
}

extern "C" fn pool_init(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let tok = obuntu_abi_objc::runtime::objc_autoreleasePoolPush() as usize;
    if let Some(p) = unsafe { crate::payload::payload_init_if_null::<AutoPoolData>(obj) } {
        p.token.store(tok, std::sync::atomic::Ordering::Relaxed);
    }
    obj
}
extern "C" fn pool_drain(obj: *mut c_void, _sel: *const c_char) {
    if let Some(p) = unsafe { payload_ref::<AutoPoolData>(obj) } {
        let tok = p.token.swap(0, std::sync::atomic::Ordering::Relaxed);
        if tok != 0 {
            obuntu_abi_objc::runtime::objc_autoreleasePoolPop(tok as *mut c_void);
        }
    }
}

#[cfg(test)]
mod os_version_tests {
    use super::*;

    #[test]
    fn is_operating_system_at_least_version_compares_both_abis() {
        let v = |major, minor, patch| NSOperatingSystemVersion { major, minor, patch };
        let null = std::ptr::null::<c_void>();
        let sel = std::ptr::null::<c_char>();
        // x86_64 guests: the struct is passed by value.
        assert!(procinfo_is_os_at_least(null, sel, std::ptr::null(), v(15, 3, 0)));
        assert!(procinfo_is_os_at_least(null, sel, std::ptr::null(), v(11, 0, 0)));
        assert!(!procinfo_is_os_at_least(null, sel, std::ptr::null(), v(26, 0, 0)));
        // arm64 guests: the struct arrives by address.
        obuntu_abi_darwin::os_identity::set_guest_arm64(true);
        let newer = v(15, 4, 0);
        let older = v(14, 0, 0);
        assert!(!procinfo_is_os_at_least(null, sel, &newer, v(0, 0, 0)));
        assert!(procinfo_is_os_at_least(null, sel, &older, v(99, 0, 0)));
        obuntu_abi_darwin::os_identity::set_guest_arm64(false);
        assert_eq!(procinfo_os_ver_struct(null, sel), v(15, 3, 0));
    }
}

#[cfg(test)]
mod search_path_tests {
    use super::*;

    #[test]
    fn search_paths_never_fall_back_to_home_and_scratch_dirs_are_fresh() {
        let home = std::env::var("HOME").unwrap();
        assert_eq!(search_dir_path(search_dir::DOCUMENT, 1).unwrap(), format!("{home}/Documents"));
        assert_eq!(search_dir_path(search_dir::MOVIES, 1).unwrap(), format!("{home}/Videos"));
        assert!(search_dir_path(search_dir::TRASH, 1).unwrap().ends_with("/Trash/files"));
        // System-only directories, other domains and unknown values have no location.
        for dir in [2, 3, 4, 8, 10, 16, 20, 22, 100, 101, 12345] {
            assert_eq!(search_dir_path(dir, 1), None, "directory {dir}");
        }
        assert_eq!(search_dir_path(search_dir::DOCUMENT, 8), None);
        assert_eq!(search_dir_path(search_dir::APPLICATION_SUPPORT, 2).as_deref(), Some("/usr/local/share"));
        assert_eq!(search_dir_paths(search_dir::LIBRARY, 0xffff).len(), 3);

        let a = item_replacement_dir(None).unwrap();
        let b = item_replacement_dir(None).unwrap();
        assert_ne!(a, b);
        assert!(std::fs::read_dir(&a).unwrap().next().is_none());
        assert_ne!(Path::new(&a), Path::new(&home));
        std::fs::remove_dir(&a).unwrap();
        std::fs::remove_dir(&b).unwrap();
    }
}
