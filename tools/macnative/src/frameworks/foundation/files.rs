//! NSFileManager, NSBundle, NSProcessInfo, NSUserDefaults and the path C functions.

use super::super::corefoundation::cf::bridge;
use super::super::objc;
use super::support::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, OnceLock};

pub fn register() {
    reg_files();
    reg_bundle();
    reg_process();
    reg_defaults();
    let _ = Class::new("NSWorkspace", "NSObject")
        .meta("sharedWorkspace", ws_shared as *const (), "@@:")
        .inst("openURL:", ws_open_url as *const (), "B@:@")
        .inst("openFile:", ws_open_file as *const (), "B@:@");
}

fn reg_files() {
    let _ = Class::new("NSFileManager", "NSObject")
        .meta("defaultManager", fm_default as *const (), "@@:")
        .inst("fileExistsAtPath:", fm_exists as *const (), "B@:@")
        .inst("fileExistsAtPath:isDirectory:", fm_exists_dir as *const (), "B@:@^B")
        .inst("isReadableFileAtPath:", fm_exists as *const (), "B@:@")
        .inst("isWritableFileAtPath:", fm_writable as *const (), "B@:@")
        .inst("isDeletableFileAtPath:", fm_writable as *const (), "B@:@")
        .inst("createDirectoryAtPath:withIntermediateDirectories:attributes:error:", fm_mkdir as *const (), "B@:@B@^@")
        .inst("createDirectoryAtURL:withIntermediateDirectories:attributes:error:", fm_mkdir_url as *const (), "B@:@B@^@")
        .inst("contentsOfDirectoryAtPath:error:", fm_list as *const (), "@@:@^@")
        .inst("subpathsOfDirectoryAtPath:error:", fm_subpaths_err as *const (), "@@:@^@")
        .inst("subpathsAtPath:", fm_subpaths as *const (), "@@:@")
        .inst("isExecutableFileAtPath:", fm_executable as *const (), "B@:@")
        .inst("attributesOfItemAtPath:error:", fm_attrs as *const (), "@@:@^@")
        .inst("setAttributes:ofItemAtPath:error:", fm_set_attrs as *const (), "B@:@@^@")
        .inst("attributesOfFileSystemForPath:error:", fm_fs_attrs as *const (), "@@:@^@")
        .inst("contentsAtPath:", fm_contents as *const (), "@@:@")
        .inst("createFileAtPath:contents:attributes:", fm_create as *const (), "B@:@@@")
        .inst("removeItemAtPath:error:", fm_remove as *const (), "B@:@^@")
        .inst("removeItemAtURL:error:", fm_remove_url as *const (), "B@:@^@")
        .inst("copyItemAtPath:toPath:error:", fm_copy as *const (), "B@:@@^@")
        .inst("copyItemAtURL:toURL:error:", fm_copy as *const (), "B@:@@^@")
        .inst("moveItemAtPath:toPath:error:", fm_move as *const (), "B@:@@^@")
        .inst("moveItemAtURL:toURL:error:", fm_move as *const (), "B@:@@^@")
        .inst("replaceItemAtURL:withItemAtURL:backupItemName:options:resultingItemURL:error:", fm_replace_url as *const (), "B@:@@@Q^@^@")
        .inst("contentsOfDirectoryAtURL:includingPropertiesForKeys:options:error:", fm_list_urls as *const (), "@@:@@Q^@")
        .inst("enumeratorAtURL:includingPropertiesForKeys:options:errorHandler:", fm_enum_url as *const (), "@@:@@Q@?")
        .inst("enumeratorAtPath:", fm_enum_path as *const (), "@@:@")
        .inst("URLsForDirectory:inDomains:", fm_urls as *const (), "@@:QQ")
        .inst("URLForDirectory:inDomain:appropriateForURL:create:error:", fm_url_one as *const (), "@@:QQ@B^@")
        .inst("mountedVolumeURLsIncludingResourceValuesForKeys:options:", fm_mounted_volumes as *const (), "@@:@Q")
        .inst("containerURLForSecurityApplicationGroupIdentifier:", fm_group as *const (), "@@:@")
        .inst("currentDirectoryPath", fm_cwd as *const (), "@@:")
        .inst("changeCurrentDirectoryPath:", fm_chdir as *const (), "B@:@")
        .inst("homeDirectoryForCurrentUser", fm_home as *const (), "@@:")
        .inst("temporaryDirectory", fm_tmp as *const (), "@@:")
        .inst("displayNameAtPath:", fm_display_name as *const (), "@@:@")
        .inst("componentsToDisplayForPath:", fm_display_components as *const (), "@@:@");
    let _ = Class::new("NSEnumerator", "NSObject")
        .inst("nextObject", enum_next_noop as *const (), "@@:")
        .inst("allObjects", enum_all as *const (), "@@:")
        .inst("countByEnumeratingWithState:objects:count:", enum_fast as *const (), "Q@:^v^@Q");
    let _ = Class::new("NSDirectoryEnumerator", "NSEnumerator")
        .inst("nextObject", dir_enum_next as *const (), "@@:")
        .inst("skipDescendants", dir_enum_skip as *const (), "v@:")
        .inst("skipDescendents", dir_enum_skip as *const (), "v@:")
        .inst("level", dir_enum_level as *const (), "Q@:")
        .inst("fileAttributes", dir_enum_file_attrs as *const (), "@@:")
        .inst("directoryAttributes", dir_enum_dir_attrs as *const (), "@@:")
        .inst("dealloc", dir_enum_dealloc as *const (), "v@:");
}

fn reg_bundle() {
    let _ = Class::new("NSBundle", "NSObject")
        .toll()
        .meta("mainBundle", bundle_main as *const (), "@@:")
        .meta("bundleWithIdentifier:", bundle_id_m as *const (), "@@:@")
        .meta("bundleWithPath:", bundle_path as *const (), "@@:@")
        .meta("bundleWithURL:", bundle_path as *const (), "@@:@")
        .meta("bundleForClass:", bundle_for_class as *const (), "@@:#")
        .meta("allBundles", bundle_all as *const (), "@@:")
        .meta("allFrameworks", bundle_all_frameworks as *const (), "@@:")
        .meta("preferredLocalizationsFromArray:", bundle_pref_from as *const (), "@@:@")
        .meta("preferredLocalizationsFromArray:forPreferences:", bundle_pref_from_for as *const (), "@@:@@")
        .inst("initWithPath:", bundle_init_path as *const (), "@@:@")
        .inst("initWithURL:", bundle_init_path as *const (), "@@:@")
        .inst("bundleIdentifier", bundle_ident as *const (), "@@:")
        .inst("infoDictionary", bundle_info as *const (), "@@:")
        .inst("localizedInfoDictionary", bundle_info as *const (), "@@:")
        .inst("objectForInfoDictionaryKey:", bundle_info_key as *const (), "@@:@")
        .inst("bundlePath", bundle_path_s as *const (), "@@:")
        .inst("resourcePath", bundle_res_path as *const (), "@@:")
        .inst("executablePath", bundle_exe as *const (), "@@:")
        .inst("bundleURL", bundle_url as *const (), "@@:")
        .inst("resourceURL", bundle_res_url as *const (), "@@:")
        .inst("executableURL", bundle_exe_url as *const (), "@@:")
        .inst("appStoreReceiptURL", bundle_receipt_url as *const (), "@@:")
        .inst("executableArchitectures", bundle_archs as *const (), "@@:")
        .inst("localizations", bundle_locs as *const (), "@@:")
        .inst("preferredLocalizations", bundle_pref_locs as *const (), "@@:")
        .inst("developmentLocalization", bundle_dev_loc as *const (), "@@:")
        .inst("privateFrameworksPath", bundle_priv_fw as *const (), "@@:")
        .inst("privateFrameworksURL", bundle_priv_fw_url as *const (), "@@:")
        .inst("sharedFrameworksPath", bundle_priv_fw as *const (), "@@:")
        .inst("sharedFrameworksURL", bundle_priv_fw_url as *const (), "@@:")
        .inst("builtInPlugInsPath", bundle_plugins as *const (), "@@:")
        .inst("builtInPlugInsURL", bundle_plugins_url as *const (), "@@:")
        .inst("sharedSupportPath", bundle_shared_support as *const (), "@@:")
        .inst("sharedSupportURL", bundle_shared_support_url as *const (), "@@:")
        .inst("localizedStringForKey:value:table:", bundle_loc_str as *const (), "@@:@@@")
        .inst("load", bundle_load as *const (), "B@:")
        .inst("loadAndReturnError:", bundle_load_err as *const (), "B@:^@")
        .inst("isLoaded", bundle_load as *const (), "B@:")
        .inst("pathForAuxiliaryExecutable:", bundle_aux_exe as *const (), "@@:@")
        .inst("URLForAuxiliaryExecutable:", bundle_aux_exe_url as *const (), "@@:@")
        .inst("pathForResource:ofType:", bundle_res as *const (), "@@:@@")
        .inst("pathForResource:ofType:inDirectory:", bundle_res_sub as *const (), "@@:@@@")
        .inst("pathForResource:ofType:inDirectory:forLocalization:", bundle_res_loc as *const (), "@@:@@@@")
        .inst("pathsForResourcesOfType:inDirectory:", bundle_paths_res as *const (), "@@:@@")
        .inst("URLForResource:withExtension:subdirectory:", bundle_res_url_sub as *const (), "@@:@@@")
        .inst("URLForResource:withExtension:subdirectory:localization:", bundle_res_url_loc as *const (), "@@:@@@@")
        .inst("URLForResource:withExtension:", bundle_res_url_m as *const (), "@@:@@")
        .inst("URLsForResourcesWithExtension:subdirectory:", bundle_urls_res as *const (), "@@:@@");
}

fn reg_process() {
    let _ = Class::new("NSProcessInfo", "NSObject")
        .meta("processInfo", proc_info as *const (), "@@:")
        .inst("processIdentifier", proc_pid as *const (), "i@:")
        .inst("processName", proc_name as *const (), "@@:")
        .inst("arguments", proc_args as *const (), "@@:")
        .inst("environment", proc_env as *const (), "@@:")
        .inst("operatingSystemVersionString", proc_os as *const (), "@@:")
        .inst("operatingSystemVersion", proc_os_version as *const (), "{?=qqq}@:")
        .inst("isOperatingSystemAtLeastVersion:", proc_os_at_least as *const (), "B@:{?=qqq}")
        .inst("hostName", proc_host as *const (), "@@:")
        .inst("processorCount", proc_cpus as *const (), "Q@:")
        .inst("activeProcessorCount", proc_cpus as *const (), "Q@:")
        .inst("physicalMemory", proc_mem as *const (), "Q@:")
        .inst("systemUptime", proc_uptime as *const (), "d@:")
        .inst("userName", proc_user as *const (), "@@:")
        .inst("fullUserName", proc_user as *const (), "@@:")
        .inst("globallyUniqueString", proc_unique as *const (), "@@:")
        .inst("thermalState", proc_thermal as *const (), "q@:")
        .inst("isLowPowerModeEnabled", proc_low_power as *const (), "B@:")
        .inst("isiOSAppOnMac", proc_false as *const (), "B@:")
        .inst("isMacCatalystApp", proc_false as *const (), "B@:")
        .inst("isiOSAppOnVision", proc_false as *const (), "B@:")
        .inst("beginActivityWithOptions:reason:", proc_begin_act as *const (), "@@:Q@")
        .inst("endActivity:", proc_end_act as *const (), "v@:@")
        .inst("performActivityWithOptions:reason:usingBlock:", proc_perf_act as *const (), "v@:Q@@?")
        .inst("disableSuddenTermination", proc_nop as *const (), "v@:")
        .inst("enableSuddenTermination", proc_nop as *const (), "v@:")
        .inst("disableAutomaticTermination:", proc_nop1 as *const (), "v@:@")
        .inst("enableAutomaticTermination:", proc_nop1 as *const (), "v@:@")
        .inst("automaticTerminationSupportEnabled", proc_auto_term as *const (), "B@:")
        .inst("setAutomaticTerminationSupportEnabled:", proc_set_auto_term as *const (), "v@:B");
}

fn reg_defaults() {
    let _ = Class::new("NSUserDefaults", "NSObject")
        .meta("standardUserDefaults", def_std as *const (), "@@:")
        .meta("resetStandardUserDefaults", def_reset as *const (), "v@:")
        .inst("init", def_init as *const (), "@@:")
        .inst("initWithSuiteName:", def_init_suite as *const (), "@@:@")
        .inst("addSuiteNamed:", def_add_suite as *const (), "v@:@")
        .inst("removeSuiteNamed:", def_remove_suite as *const (), "v@:@")
        .inst("objectForKey:", def_obj as *const (), "@@:@")
        .inst("stringForKey:", def_str as *const (), "@@:@")
        .inst("stringArrayForKey:", def_str_arr as *const (), "@@:@")
        .inst("boolForKey:", def_bool as *const (), "B@:@")
        .inst("integerForKey:", def_int as *const (), "q@:@")
        .inst("floatForKey:", def_float as *const (), "f@:@")
        .inst("doubleForKey:", def_double as *const (), "d@:@")
        .inst("URLForKey:", def_url as *const (), "@@:@")
        .inst("arrayForKey:", def_arr as *const (), "@@:@")
        .inst("dictionaryForKey:", def_dict as *const (), "@@:@")
        .inst("dataForKey:", def_data as *const (), "@@:@")
        .inst("setObject:forKey:", def_set as *const (), "v@:@@")
        .inst("setBool:forKey:", def_set_bool as *const (), "v@:B@")
        .inst("setInteger:forKey:", def_set_int as *const (), "v@:q@")
        .inst("setFloat:forKey:", def_set_float as *const (), "v@:f@")
        .inst("setDouble:forKey:", def_set_double as *const (), "v@:d@")
        .inst("setURL:forKey:", def_set_url as *const (), "v@:@@")
        .inst("removeObjectForKey:", def_remove as *const (), "v@:@")
        .inst("synchronize", def_sync as *const (), "B@:")
        .inst("dictionaryRepresentation", def_all as *const (), "@@:")
        .inst("registerDefaults:", def_register as *const (), "v@:@")
        .inst("persistentDomainForName:", def_pers_domain as *const (), "@@:@")
        .inst("setPersistentDomain:forName:", def_set_pers_domain as *const (), "v@:@@")
        .inst("removePersistentDomainForName:", def_rm_pers_domain as *const (), "v@:@")
        .inst("volatileDomainForName:", def_vol_domain as *const (), "@@:@")
        .inst("setVolatileDomain:forName:", def_set_vol_domain as *const (), "v@:@@")
        .inst("volatileDomainNames", def_vol_names as *const (), "@@:");
}

fn singleton(name: &str) -> u64 {
    static SLOTS: LazyLock<Mutex<std::collections::HashMap<String, u64>>> = LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));
    let mut g = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(p) = g.get(name) {
        return *p;
    }
    let obj = unsafe { objc::msg_send(class(name), "alloc", &[]) };
    let obj = unsafe { objc::msg_send(obj, "init", &[]) };
    g.insert(name.into(), obj);
    obj
}

fn path_of(obj: u64) -> String {
    let p = match bridge::url_fs_path(obj as _) {
        Some(p) => rewrite_mac_path(&p),
        None => rewrite_mac_path(&text(obj)),
    };
    if p.contains(".app/Contents/") && !Path::new(&p).exists() {
        let c = std::ffi::CString::new(p.as_str()).ok();
        if let Some(found) = c.and_then(|c| crate::frameworks::libc_shim::bundle_case(c.as_ptr())) {
            return found.to_string_lossy().into_owned();
        }
    }
    p
}

unsafe extern "C" fn fm_default(_c: u64, _: u64) -> u64 {
    singleton("NSFileManager")
}
unsafe extern "C" fn fm_exists(_t: u64, _: u64, path: u64) -> u64 {
    yes(Path::new(&path_of(path)).exists())
}
unsafe extern "C" fn fm_exists_dir(_t: u64, _: u64, path: u64, out: *mut u8) -> u64 {
    let p = path_of(path);
    let meta = std::fs::metadata(&p);
    if let Some(slot) = out.as_mut() {
        *slot = u8::from(meta.as_ref().map(|m| m.is_dir()).unwrap_or(false));
    }
    yes(meta.is_ok())
}
unsafe extern "C" fn fm_writable(_t: u64, _: u64, path: u64) -> u64 {
    let p = path_of(path);
    let parent = Path::new(&p).parent().unwrap_or(Path::new("/"));
    yes(parent.exists() || Path::new(&p).exists())
}
unsafe extern "C" fn fm_mkdir(_t: u64, _: u64, path: u64, inter: u64, attrs: u64, err: *mut u64) -> u64 {
    let p = path_of(path);
    let new = !Path::new(&p).exists();
    let r = if inter != 0 { std::fs::create_dir_all(&p) } else { std::fs::create_dir(&p) };
    match r {
        Ok(()) if new && attrs != 0 => fm_set_attrs(0, 0, attrs, path, err),
        Ok(()) => 1,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => 1,
        Err(e) => {
            write_io(err, &e);
            0
        }
    }
}
unsafe extern "C" fn fm_mkdir_url(this: u64, cmd: u64, url: u64, inter: u64, attrs: u64, err: *mut u64) -> u64 {
    fm_mkdir(this, cmd, url, inter, attrs, err)
}
unsafe extern "C" fn fm_list(_t: u64, _: u64, path: u64, err: *mut u64) -> u64 {
    match std::fs::read_dir(path_of(path)) {
        Ok(rd) => {
            let mut names = Vec::new();
            for e in rd.flatten() {
                names.push(bridge::str_new(&e.file_name().to_string_lossy(), false));
            }
            let arr = bridge::arr_new(&names, false);
            for n in names {
                bridge::release(n);
            }
            autorelease(arr as u64)
        }
        Err(e) => {
            write_io(err, &e);
            0
        }
    }
}
/// Deep listing like `-[NSFileManager subpathsOfDirectoryAtPath:error:]`: every file and directory
/// below `root` as a path relative to it (`"a"`, `"a/x"`, `"b"`), depth-first, parents before their
/// children, siblings in name order. Symbolic links are listed but not followed.
fn collect_subpaths(root: &Path) -> std::io::Result<Vec<String>> {
    fn walk(dir: &Path, rel: &str, out: &mut Vec<String>, depth: usize) -> std::io::Result<()> {
        let mut entries: Vec<(String, bool)> = std::fs::read_dir(dir)?
            .flatten()
            .map(|e| {
                let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false); // symlinks are not followed
                (e.file_name().to_string_lossy().into_owned(), is_dir)
            })
            .collect();
        entries.sort();
        for (name, is_dir) in entries {
            let sub = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            out.push(sub.clone());
            if is_dir && depth < 256 {
                // an unreadable sub-directory stays listed but is not descended into
                let _ = walk(&dir.join(&name), &sub, out, depth + 1);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    // Only the top directory failing is an error (missing, not a directory, no access), as on the Mac.
    walk(root, "", &mut out, 0)?;
    Ok(out)
}
fn subpaths_array(list: Vec<String>) -> u64 {
    let items: Vec<_> = list.iter().map(|s| bridge::str_new(s, false)).collect();
    let arr = bridge::arr_new(&items, false);
    for i in items {
        bridge::release(i);
    }
    autorelease(arr as u64)
}
unsafe extern "C" fn fm_subpaths_err(_t: u64, _: u64, path: u64, err: *mut u64) -> u64 {
    match collect_subpaths(Path::new(&path_of(path))) {
        Ok(list) => subpaths_array(list),
        Err(e) => {
            write_io(err, &e);
            0
        }
    }
}
unsafe extern "C" fn fm_subpaths(_t: u64, _: u64, path: u64) -> u64 {
    match collect_subpaths(Path::new(&path_of(path))) {
        Ok(list) => subpaths_array(list),
        Err(_) => 0,
    }
}

struct DirEnumEntry {
    full: PathBuf,
    rel: String,
    is_dir: bool,
    depth: usize,
}

struct DirEnumState {
    root: PathBuf,
    returns_urls: bool,
    skip_subdirectories: bool,
    skip_packages: bool,
    skip_hidden: bool,
    queue: Vec<DirEnumEntry>,
    last: Option<DirEnumEntry>,
    last_skipped: bool,
}

static DIR_ENUMS: LazyLock<Mutex<HashMap<u64, DirEnumState>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn push_dir_children(dir: &Path, rel_prefix: &str, depth: usize, skip_hidden: bool, out: &mut Vec<DirEnumEntry>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<(String, PathBuf, bool)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if skip_hidden && name.starts_with('.') {
                return None;
            }
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            Some((name, e.path(), is_dir))
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    // Push in reverse so `pop()` yields sorted order depth-first.
    for (name, full, is_dir) in entries.into_iter().rev() {
        let rel = if rel_prefix.is_empty() { name } else { format!("{rel_prefix}/{name}") };
        out.push(DirEnumEntry { full, rel, is_dir, depth });
    }
}

/// Is `path` a package (a directory shown and handled as one file), as Launch
/// Services decides it: the types macOS itself declares as bundles/packages, plus every
/// type an installed or running Mac app declares (UTExported/ImportedTypeDeclarations
/// conforming to com.apple.package or com.apple.bundle). No app names are built in.
fn is_mac_package(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|s| s.to_str()).map(|s| s.to_ascii_lowercase()) else { return false };
    // Declared by macOS itself (CoreServices' own UTType declarations).
    const SYSTEM: &[&str] = &[
        "app", "appex", "bundle", "framework", "plugin", "kext", "xpc", "rtfd", "component", "mdimporter",
        "qlgenerator", "prefpane", "saver", "wdgt", "dext", "systemextension", "photoslibrary", "musiclibrary",
    ];
    SYSTEM.contains(&ext.as_str()) || declared_package_exts().iter().any(|e| *e == ext)
}

/// Filename extensions that Mac apps declare as package types, read once from the
/// running app's bundle and the Mac apps installed in Obuntu's Mac Applications folders.
fn declared_package_exts() -> &'static Vec<String> {
    static EXTS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    EXTS.get_or_init(|| {
        use crate::frameworks::corefoundation::cf::plist::{parse_bytes, PValue};
        let mut plists: Vec<PathBuf> = Vec::new();
        if let Some(main) = crate::frameworks::corefoundation::cf::bundle::current_exe() {
            // <App>.app/Contents/MacOS/<exe> -> <App>.app/Contents/Info.plist
            if let Some(contents) = main.parent().and_then(|m| m.parent()) {
                plists.push(contents.join("Info.plist"));
            }
        }
        let home = std::env::var("HOME").unwrap_or_default();
        for dir in [format!("{home}/Applications/Mac"), format!("{home}/Applications"), "/Applications".into()] {
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.flatten() {
                    let p = e.path();
                    if p.extension().and_then(|s| s.to_str()) == Some("app") {
                        plists.push(p.join("Contents/Info.plist"));
                    }
                }
            }
        }
        let mut out: Vec<String> = Vec::new();
        for pl in plists {
            let Ok(bytes) = std::fs::read(&pl) else { continue };
            let Ok(PValue::Dict(top)) = parse_bytes(&bytes) else { continue };
            for (k, v) in &top {
                if k != "UTExportedTypeDeclarations" && k != "UTImportedTypeDeclarations" {
                    continue;
                }
                let PValue::Array(decls) = v else { continue };
                for d in decls {
                    let PValue::Dict(d) = d else { continue };
                    let get = |key: &str| d.iter().find(|(k, _)| k == key).map(|(_, v)| v);
                    let strings = |v: Option<&PValue>| -> Vec<String> {
                        match v {
                            Some(PValue::String(s)) => vec![s.clone()],
                            Some(PValue::Array(a)) => a.iter().filter_map(|x| if let PValue::String(s) = x { Some(s.clone()) } else { None }).collect(),
                            _ => Vec::new(),
                        }
                    };
                    let conforms = strings(get("UTTypeConformsTo"));
                    if !conforms.iter().any(|c| c == "com.apple.package" || c == "com.apple.bundle") {
                        continue;
                    }
                    if let Some(PValue::Dict(tags)) = get("UTTypeTagSpecification") {
                        let exts = tags.iter().find(|(k, _)| k == "public.filename-extension").map(|(_, v)| v);
                        for e in strings(exts) {
                            let e = e.to_ascii_lowercase();
                            if !out.contains(&e) {
                                out.push(e);
                            }
                        }
                    }
                }
            }
        }
        out
    })
}

unsafe extern "C" fn fm_enum_url(_t: u64, _: u64, url: u64, _keys: u64, opts: u64, _handler: u64) -> u64 {
    let p = path_of(url);
    if p.is_empty() {
        return 0;
    }
    let root = PathBuf::from(&p);
    let skip_subdirectories = (opts & 1) != 0;
    let skip_packages = (opts & 2) != 0;
    let skip_hidden = (opts & 4) != 0;
    let mut queue = Vec::new();
    push_dir_children(&root, "", 1, skip_hidden, &mut queue);
    let obj = unsafe { objc::msg_send(class("NSDirectoryEnumerator"), "alloc", &[]) };
    let obj = unsafe { objc::msg_send(obj, "init", &[]) };
    DIR_ENUMS.lock().unwrap_or_else(|e| e.into_inner()).insert(
        obj,
        DirEnumState {
            root,
            returns_urls: true,
            skip_subdirectories,
            skip_packages,
            skip_hidden,
            queue,
            last: None,
            last_skipped: false,
        },
    );
    autorelease(obj)
}

unsafe extern "C" fn fm_enum_path(_t: u64, _: u64, path: u64) -> u64 {
    let p = path_of(path);
    if p.is_empty() {
        return 0;
    }
    let root = PathBuf::from(&p);
    let mut queue = Vec::new();
    push_dir_children(&root, "", 1, false, &mut queue);
    let obj = unsafe { objc::msg_send(class("NSDirectoryEnumerator"), "alloc", &[]) };
    let obj = unsafe { objc::msg_send(obj, "init", &[]) };
    DIR_ENUMS.lock().unwrap_or_else(|e| e.into_inner()).insert(
        obj,
        DirEnumState {
            root,
            returns_urls: false,
            skip_subdirectories: false,
            skip_packages: false,
            skip_hidden: false,
            queue,
            last: None,
            last_skipped: false,
        },
    );
    autorelease(obj)
}

unsafe extern "C" fn enum_next_noop(_t: u64, _: u64) -> u64 {
    0
}

unsafe extern "C" fn enum_all(this: u64, _: u64) -> u64 {
    let mut items = Vec::new();
    loop {
        let obj = unsafe { objc::msg_send(this, "nextObject", &[]) };
        if obj == 0 {
            break;
        }
        items.push(obj as *const std::ffi::c_void);
    }
    let arr = bridge::arr_new(&items, false);
    autorelease(arr as u64)
}

unsafe extern "C" fn enum_fast(this: u64, _: u64, state: *mut u64, stack: *mut u64, stack_len: u64) -> u64 {
    if state.is_null() || stack.is_null() || stack_len == 0 {
        return 0;
    }
    let mut taken = 0u64;
    while taken < stack_len {
        let obj = unsafe { objc::msg_send(this, "nextObject", &[]) };
        if obj == 0 {
            break;
        }
        unsafe { *stack.add(taken as usize) = obj };
        taken += 1;
    }
    if taken == 0 {
        return 0;
    }
    unsafe {
        *state = (*state).wrapping_add(taken);
        *state.add(1) = stack as u64;
        if *state.add(2) == 0 {
            *state.add(2) = state.add(4) as u64;
            *state.add(4) = 1;
        }
    }
    taken
}

unsafe extern "C" fn dir_enum_next(this: u64, _: u64) -> u64 {
    let next = {
        let mut g = DIR_ENUMS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(st) = g.get_mut(&this) else { return 0 };
        if let Some(prev) = st.last.take() {
            if prev.is_dir
                && !st.last_skipped
                && !st.skip_subdirectories
                && !(st.skip_packages && is_mac_package(&prev.full))
                && prev.depth < 256
            {
                push_dir_children(&prev.full, &prev.rel, prev.depth + 1, st.skip_hidden, &mut st.queue);
            }
        }
        st.last_skipped = false;
        let entry = st.queue.pop();
        let returns_urls = st.returns_urls;
        if let Some(e) = entry {
            let out = (returns_urls, e.full.clone(), e.rel.clone(), e.is_dir);
            st.last = Some(e);
            Some(out)
        } else {
            None
        }
    };
    let Some((returns_urls, full, rel, is_dir)) = next else { return 0 };
    if returns_urls {
        let s = ns(&full.to_string_lossy());
        unsafe { objc::msg_send(class("NSURL"), "fileURLWithPath:isDirectory:", &[s, yes(is_dir)]) }
    } else {
        ns(&rel)
    }
}

unsafe extern "C" fn dir_enum_skip(this: u64, _: u64) {
    if let Some(st) = DIR_ENUMS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) {
        st.last_skipped = true;
    }
}

unsafe extern "C" fn dir_enum_level(this: u64, _: u64) -> u64 {
    DIR_ENUMS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&this)
        .and_then(|st| st.last.as_ref().map(|e| e.depth as u64))
        .unwrap_or(0)
}

unsafe extern "C" fn dir_enum_file_attrs(this: u64, _: u64) -> u64 {
    let p = DIR_ENUMS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&this)
        .and_then(|st| st.last.as_ref().map(|e| e.full.to_string_lossy().into_owned()));
    let Some(p) = p else { return 0 };
    unsafe { fm_attrs(0, 0, ns(&p), std::ptr::null_mut()) }
}

unsafe extern "C" fn dir_enum_dir_attrs(this: u64, _: u64) -> u64 {
    let p = DIR_ENUMS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&this)
        .map(|st| st.root.to_string_lossy().into_owned());
    let Some(p) = p else { return 0 };
    unsafe { fm_attrs(0, 0, ns(&p), std::ptr::null_mut()) }
}

unsafe extern "C" fn dir_enum_dealloc(this: u64, _: u64) {
    DIR_ENUMS.lock().unwrap_or_else(|e| e.into_inner()).remove(&this);
}
unsafe extern "C" fn fm_executable(_t: u64, _: u64, path: u64) -> u64 {
    use std::os::unix::fs::PermissionsExt;
    let p = path_of(path);
    yes(std::fs::metadata(&p).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false))
}
fn file_type(meta: &std::fs::Metadata) -> &'static str {
    let ft = meta.file_type();
    if ft.is_dir() {
        "NSFileTypeDirectory"
    } else if ft.is_symlink() {
        "NSFileTypeSymbolicLink"
    } else if ft.is_file() {
        "NSFileTypeRegular"
    } else {
        "NSFileTypeUnknown"
    }
}
unsafe extern "C" fn fm_display_name(_t: u64, _: u64, path: u64) -> u64 {
    let p = path_of(path);
    let name = Path::new(&p)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or(p);
    ns(&name)
}
unsafe extern "C" fn fm_display_components(_t: u64, _: u64, path: u64) -> u64 {
    let p = path_of(path);
    let mut parts = Vec::new();
    for c in Path::new(&p).components() {
        let s = c.as_os_str().to_string_lossy();
        if !s.is_empty() {
            parts.push(bridge::str_new(&s, false));
        }
    }
    let arr = bridge::arr_new(&parts, false);
    for x in parts {
        bridge::release(x);
    }
    autorelease(arr as u64)
}
unsafe extern "C" fn fm_set_attrs(_t: u64, _: u64, attrs: u64, path: u64, err: *mut u64) -> u64 {
    let p = path_of(path);
    if p.is_empty() {
        write_io(err, &std::io::Error::from(std::io::ErrorKind::NotFound));
        return 0;
    }
    if let Err(e) = std::fs::metadata(&p) {
        write_io(err, &e);
        return 0;
    }
    if attrs != 0 {
        let perm_k = ns_kept("NSFilePosixPermissions");
        let perm_v = unsafe { objc::msg_send(attrs, "objectForKey:", &[perm_k]) };
        release_msg(perm_k);
        if perm_v != 0 {
            let mode = unsafe { objc::msg_send(perm_v, "unsignedIntValue", &[]) } as u32;
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode & 0o7777));
        }
    }
    1
}
unsafe extern "C" fn fm_attrs(_t: u64, _: u64, path: u64, err: *mut u64) -> u64 {
    let p = path_of(path);
    match std::fs::metadata(&p) {
        Ok(m) => {
            let ty = ns_kept(file_type(&m));
            let size = bridge::num_i64(m.len() as i64);
            use std::os::unix::fs::PermissionsExt;
            let perm = bridge::num_i64((m.permissions().mode() & 0o7777) as i64);
            let keys = [ns_kept("NSFileType"), ns_kept("NSFileSize"), ns_kept("NSFilePosixPermissions")];
            let vals = [ty as bridge::Obj, size, perm];
            let d = bridge::dict_from(&keys.map(|k| k as bridge::Obj), &vals, false);
            for k in keys {
                release_msg(k);
            }
            bridge::release(size);
            bridge::release(perm);
            release_msg(ty);
            autorelease(d as u64)
        }
        Err(e) => {
            write_io(err, &e);
            0
        }
    }
}
unsafe extern "C" fn fm_fs_attrs(_t: u64, _: u64, path: u64, err: *mut u64) -> u64 {
    let p = path_of(path);
    if !Path::new(&p).exists() && std::fs::metadata(Path::new(&p).parent().unwrap_or(Path::new("/"))).is_err() {
        write_ns_error(err, bridge::err_posix() as u64, 2, "no such file");
        return 0;
    }
    let size = bridge::num_i64(1 << 40);
    let free = bridge::num_i64(1 << 39);
    let keys = [ns_kept("NSFileSystemSize"), ns_kept("NSFileSystemFreeSize")];
    let d = bridge::dict_from(&[keys[0] as _, keys[1] as _], &[size, free], false);
    for k in keys {
        release_msg(k);
    }
    bridge::release(size);
    bridge::release(free);
    autorelease(d as u64)
}
unsafe extern "C" fn fm_contents(_t: u64, _: u64, path: u64) -> u64 {
    match std::fs::read(path_of(path)) {
        Ok(b) => autorelease(bridge::data_new(&b, false) as u64),
        Err(_) => 0,
    }
}
unsafe extern "C" fn fm_create(_t: u64, _: u64, path: u64, data: u64, _attrs: u64) -> u64 {
    let bytes = if data == 0 { Vec::new() } else { bridge::data_bytes(data as _).unwrap_or_default() };
    let p = path_of(path);
    if let Some(parent) = Path::new(&p).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    yes(std::fs::write(p, bytes).is_ok())
}
unsafe extern "C" fn fm_remove(_t: u64, _: u64, path: u64, err: *mut u64) -> u64 {
    let p = path_of(path);
    let r = if Path::new(&p).is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
    match r {
        Ok(()) => 1,
        Err(e) => {
            write_io(err, &e);
            0
        }
    }
}
unsafe extern "C" fn fm_remove_url(this: u64, cmd: u64, url: u64, err: *mut u64) -> u64 {
    fm_remove(this, cmd, url, err)
}
fn copy_rec(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy_rec(&e.path(), &to.join(e.file_name()))?;
        }
        Ok(())
    } else {
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(from, to)?;
        Ok(())
    }
}
unsafe extern "C" fn fm_copy(_t: u64, _: u64, src: u64, dst: u64, err: *mut u64) -> u64 {
    match copy_rec(Path::new(&path_of(src)), Path::new(&path_of(dst))) {
        Ok(()) => 1,
        Err(e) => {
            write_io(err, &e);
            0
        }
    }
}
unsafe extern "C" fn fm_move(_t: u64, _: u64, src: u64, dst: u64, err: *mut u64) -> u64 {
    let s = path_of(src);
    let d = path_of(dst);
    match std::fs::rename(&s, &d) {
        Ok(()) => 1,
        Err(_) => match copy_rec(Path::new(&s), Path::new(&d)).and_then(|_| {
            if Path::new(&s).is_dir() { std::fs::remove_dir_all(&s) } else { std::fs::remove_file(&s) }
        }) {
            Ok(()) => 1,
            Err(e) => {
                write_io(err, &e);
                0
            }
        },
    }
}
unsafe extern "C" fn fm_replace_url(
    _t: u64,
    _: u64,
    orig_url: u64,
    new_url: u64,
    backup_name: u64,
    _opts: u64,
    out_url: *mut u64,
    err: *mut u64,
) -> u64 {
    let orig = path_of(orig_url);
    let newp = path_of(new_url);
    let op = Path::new(&orig);
    let np = Path::new(&newp);
    if backup_name != 0 {
        let bname = text(backup_name);
        if !bname.is_empty() && op.exists() {
            if let Some(parent) = op.parent() {
                let _ = std::fs::rename(op, parent.join(&bname));
            }
        }
    } else if op.exists() {
        let _ = if op.is_dir() { std::fs::remove_dir_all(op) } else { std::fs::remove_file(op) };
    }
    let res = std::fs::rename(np, op).or_else(|_| {
        copy_rec(np, op).and_then(|_| {
            if np.is_dir() { std::fs::remove_dir_all(np) } else { std::fs::remove_file(np) }
        })
    });
    match res {
        Ok(()) => {
            if !out_url.is_null() {
                *out_url = orig_url;
            }
            1
        }
        Err(e) => {
            write_io(err, &e);
            0
        }
    }
}
unsafe extern "C" fn fm_list_urls(
    _t: u64,
    _: u64,
    dir_url: u64,
    _keys: u64,
    opts: u64,
    err: *mut u64,
) -> u64 {
    let p = path_of(dir_url);
    let skip_hidden = (opts & 4) != 0; // NSDirectoryEnumerationSkipsHiddenFiles
    match std::fs::read_dir(&p) {
        Ok(rd) => {
            let mut urls = Vec::new();
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if skip_hidden && name.starts_with('.') {
                    continue;
                }
                let full = e.path().display().to_string();
                let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
                let s = bridge::str_new(&full, false);
                let u = bridge::url_from_path(s, is_dir);
                bridge::release(s);
                urls.push(u);
            }
            let arr = bridge::arr_new(&urls, false);
            for u in urls { bridge::release(u); }
            autorelease(arr as u64)
        }
        Err(e) => {
            write_io(err, &e);
            0
        }
    }
}
pub fn search_paths(dir: u64) -> Vec<String> {
    vec![directory_path(dir).display().to_string()]
}
unsafe extern "C" fn fm_urls(_t: u64, _: u64, dir: u64, _domain: u64) -> u64 {
    let p = directory_path(dir).display().to_string();
    let _ = std::fs::create_dir_all(&p);
    let s = bridge::str_new(&p, false);
    let url = bridge::url_from_path(s, true);
    bridge::release(s);
    let arr = bridge::arr_new(&[url], false);
    bridge::release(url);
    autorelease(arr as u64)
}
unsafe extern "C" fn fm_mounted_volumes(_t: u64, _: u64, _keys: u64, opts: u64) -> u64 {
    let skip_hidden = (opts & 2) != 0; // NSVolumeEnumerationSkipHiddenVolumes
    let mut urls = Vec::new();
    let mut seen = std::collections::HashSet::new();
    if let Ok(mounts) = std::fs::read_to_string("/proc/mounts") {
        for line in mounts.lines() {
            let mut parts = line.split_whitespace();
            let Some(dev) = parts.next() else { continue };
            let Some(mp_raw) = parts.next() else { continue };
            let Some(fstype) = parts.next() else { continue };
            if skip_hidden && !dev.starts_with('/') {
                continue;
            }
            if matches!(
                fstype,
                "proc" | "sysfs" | "devtmpfs" | "devpts" | "tmpfs" | "cgroup" | "cgroup2"
                    | "pstore" | "bpf" | "tracefs" | "debugfs" | "securityfs" | "configfs"
                    | "fusectl" | "hugetlbfs" | "mqueue" | "autofs" | "efivarfs" | "squashfs"
                    | "overlay" | "nsfs" | "ramfs"
            ) {
                continue;
            }
            let mp = mp_raw.replace("\\040", " ");
            if seen.insert(mp.clone()) {
                let s = bridge::str_new(&mp, false);
                let u = bridge::url_from_path(s, true);
                bridge::release(s);
                urls.push(u);
            }
        }
    }
    if urls.is_empty() {
        let s = bridge::str_new("/", false);
        let u = bridge::url_from_path(s, true);
        bridge::release(s);
        urls.push(u);
    }
    let arr = bridge::arr_new(&urls, false) as u64;
    for u in urls {
        bridge::release(u);
    }
    autorelease(arr)
}
unsafe extern "C" fn fm_url_one(_t: u64, _: u64, dir: u64, _domain: u64, _base: u64, create: u64, _err: *mut u64) -> u64 {
    let p = directory_path(dir);
    if create != 0 {
        let _ = std::fs::create_dir_all(&p);
    }
    let s = bridge::str_new(&p.display().to_string(), false);
    let url = bridge::url_from_path(s, true);
    bridge::release(s);
    autorelease(url as u64)
}
unsafe extern "C" fn fm_group(_t: u64, _: u64, ident: u64) -> u64 {
    let p = mac_support().join(text(ident));
    let _ = std::fs::create_dir_all(&p);
    let s = bridge::str_new(&p.display().to_string(), false);
    let url = bridge::url_from_path(s, true);
    bridge::release(s);
    autorelease(url as u64)
}
unsafe extern "C" fn fm_cwd(_t: u64, _: u64) -> u64 {
    ns(&std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_else(|_| "/".into()))
}
unsafe extern "C" fn fm_chdir(_t: u64, _: u64, path: u64) -> u64 {
    yes(std::env::set_current_dir(path_of(path)).is_ok())
}
unsafe extern "C" fn fm_home(_t: u64, _: u64) -> u64 {
    let s = bridge::str_new(&home_dir().display().to_string(), false);
    let url = bridge::url_from_path(s, true);
    bridge::release(s);
    autorelease(url as u64)
}
unsafe extern "C" fn fm_tmp(_t: u64, _: u64) -> u64 {
    let p = mac_tmp();
    let _ = std::fs::create_dir_all(&p);
    let s = bridge::str_new(&p.display().to_string(), false);
    let url = bridge::url_from_path(s, true);
    bridge::release(s);
    autorelease(url as u64)
}

unsafe extern "C" fn bundle_main(_c: u64, _: u64) -> u64 {
    let b = bridge::bundle_main();
    if b.is_null() { 0 } else { stamp(b as u64, class("NSBundle")) }
}
unsafe extern "C" fn bundle_id_m(_c: u64, _: u64, id: u64) -> u64 {
    let b = bridge::bundle_with_id(id as _);
    if b.is_null() { 0 } else { stamp(b as u64, class("NSBundle")) }
}
fn bundle_for_root_cached(root: &std::path::Path) -> u64 {
    static BY_ROOT: LazyLock<Mutex<std::collections::HashMap<std::path::PathBuf, u64>>> =
        LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));
    if let Some(&b) = BY_ROOT.lock().unwrap_or_else(|e| e.into_inner()).get(root) {
        return b;
    }
    if !root.is_dir() {
        return 0;
    }
    let s = bridge::str_new(&root.display().to_string(), false);
    let url = bridge::url_from_path(s, true);
    bridge::release(s);
    let b = bridge::bundle_create(url);
    bridge::release(url);
    if b.is_null() {
        return 0;
    }
    let obj = stamp(b as u64, class("NSBundle"));
    BY_ROOT.lock().unwrap_or_else(|e| e.into_inner()).insert(root.to_path_buf(), obj);
    obj
}
unsafe extern "C" fn bundle_for_class(_c: u64, _: u64, cls: u64) -> u64 {
    if cls != 0 {
        if let Some(img) = crate::loader::image_path_for_addr(cls) {
            let root = crate::frameworks::corefoundation::cf::bundle::bundle_root_from_image(std::path::Path::new(&img));
            let b = bundle_for_root_cached(&root);
            if b != 0 {
                return b;
            }
        }
    }
    bundle_main(0, 0)
}
fn bundle_from(path: u64) -> u64 {
    let p = path_of(path);
    if p.is_empty() {
        return 0;
    }
    let s = bridge::str_new(&p, false);
    let url = bridge::url_from_path(s, true);
    bridge::release(s);
    let b = bridge::bundle_create(url);
    bridge::release(url);
    if b.is_null() { 0 } else { stamp(b as u64, class("NSBundle")) }
}
unsafe extern "C" fn bundle_path(_c: u64, _: u64, path: u64) -> u64 {
    autorelease(bundle_from(path))
}
unsafe extern "C" fn bundle_init_path(_this: u64, _: u64, path: u64) -> u64 {
    bundle_from(path)
}
unsafe extern "C" fn bundle_ident(this: u64, _: u64) -> u64 {
    bridge::bundle_id(this as _) as u64
}
unsafe extern "C" fn bundle_info(this: u64, _: u64) -> u64 {
    bridge::bundle_info(this as _) as u64
}
unsafe extern "C" fn bundle_info_key(this: u64, _: u64, key: u64) -> u64 {
    bridge::bundle_info_value(this as _, key as _) as u64
}
unsafe extern "C" fn bundle_path_s(this: u64, _: u64) -> u64 {
    let url = bridge::bundle_url(this as _);
    let mut p = bridge::url_fs_path(url).unwrap_or_default();
    bridge::release(url);
    while p.len() > 1 && p.ends_with('/') {
        p.pop();
    }
    ns(&p)
}
unsafe extern "C" fn bundle_res_path(this: u64, _: u64) -> u64 {
    let base = text(bundle_path_s(this, 0));
    ns(&crate::frameworks::corefoundation::cf::bundle::resources_dir(std::path::Path::new(&base)).display().to_string())
}
unsafe extern "C" fn bundle_exe(this: u64, _: u64) -> u64 {
    let url = bridge::bundle_exec_url(this as _);
    let p = bridge::url_fs_path(url).unwrap_or_default();
    bridge::release(url);
    ns(&p)
}
unsafe extern "C" fn bundle_url(this: u64, _: u64) -> u64 {
    autorelease(bridge::bundle_url(this as _) as u64)
}
unsafe extern "C" fn bundle_res_url(this: u64, _: u64) -> u64 {
    let p = text(bundle_path_s(this, 0));
    let s = bridge::str_new(&crate::frameworks::corefoundation::cf::bundle::resources_dir(std::path::Path::new(&p)).display().to_string(), false);
    let url = bridge::url_from_path(s, true);
    bridge::release(s);
    autorelease(url as u64)
}
unsafe extern "C" fn bundle_exe_url(this: u64, _: u64) -> u64 {
    autorelease(bridge::bundle_exec_url(this as _) as u64)
}
unsafe extern "C" fn bundle_receipt_url(this: u64, _: u64) -> u64 {
    let root = text(bundle_path_s(this, 0));
    if root.is_empty() { return 0; }
    let s = bridge::str_new(&format!("{root}/Contents/_MASReceipt/receipt"), false);
    let u = bridge::url_from_path(s, false);
    bridge::release(s);
    autorelease(u as u64)
}
unsafe extern "C" fn bundle_all(_c: u64, _: u64) -> u64 {
    let mut out: Vec<bridge::Obj> = Vec::new();
    let m = bundle_main(0, 0);
    if m != 0 {
        out.push(m as bridge::Obj);
    }
    for img in crate::loader::loaded_image_paths() {
        let root = crate::frameworks::corefoundation::cf::bundle::bundle_root_from_image(std::path::Path::new(&img));
        if root.extension().and_then(|e| e.to_str()) == Some("bundle") {
            let b = bundle_for_root_cached(&root);
            if b != 0 && !out.contains(&(b as bridge::Obj)) {
                out.push(b as bridge::Obj);
            }
        }
    }
    autorelease(bridge::arr_new(&out, false) as u64)
}
unsafe extern "C" fn bundle_all_frameworks(_c: u64, _: u64) -> u64 {
    let mut out: Vec<bridge::Obj> = Vec::new();
    for img in crate::loader::loaded_image_paths() {
        let root = crate::frameworks::corefoundation::cf::bundle::bundle_root_from_image(std::path::Path::new(&img));
        if root.extension().and_then(|e| e.to_str()) == Some("framework") {
            let b = bundle_for_root_cached(&root);
            if b != 0 && !out.contains(&(b as bridge::Obj)) {
                out.push(b as bridge::Obj);
            }
        }
    }
    if out.is_empty() {
        let m = bundle_main(0, 0);
        if m != 0 {
            out.push(m as bridge::Obj);
        }
    }
    autorelease(bridge::arr_new(&out, false) as u64)
}
fn scan_bundle_lprojs(this: u64) -> Vec<String> {
    let res = unsafe { text(bundle_res_path(this, 0)) };
    let mut locs = Vec::new();
    if !res.is_empty() {
        if let Ok(rd) = std::fs::read_dir(&res) {
            for ent in rd.flatten() {
                let name = ent.file_name().to_string_lossy().into_owned();
                if let Some(stem) = name.strip_suffix(".lproj") {
                    if !stem.is_empty() && stem != "Base" {
                        locs.push(stem.to_string());
                    }
                }
            }
        }
    }
    locs.sort();
    if locs.is_empty() {
        locs.push("en".into());
    }
    locs
}
fn make_str_array(items: &[String]) -> u64 {
    let owned: Vec<u64> = items.iter().map(|s| bridge::str_new(s, false) as u64).collect();
    let refs: Vec<bridge::Obj> = owned.iter().map(|&p| p as bridge::Obj).collect();
    let arr = bridge::arr_new(&refs, false) as u64;
    for p in owned {
        bridge::release(p as _);
    }
    autorelease(arr)
}
fn sys_lang_pref() -> String {
    let raw = std::env::var("LC_ALL")
        .or_else(|_| std::env::var("LANG"))
        .unwrap_or_else(|_| "en_US.UTF-8".into());
    let base = raw.split('.').next().unwrap_or("en");
    base.split('_').next().unwrap_or("en").to_string()
}
unsafe extern "C" fn bundle_locs(this: u64, _: u64) -> u64 {
    make_str_array(&scan_bundle_lprojs(this))
}
unsafe extern "C" fn bundle_pref_locs(this: u64, _: u64) -> u64 {
    let locs = scan_bundle_lprojs(this);
    let pref = sys_lang_pref();
    let mut out = Vec::new();
    for l in &locs {
        if l.eq_ignore_ascii_case(&pref) || l.starts_with(&format!("{pref}-")) || l.starts_with(&format!("{pref}_")) {
            out.push(l.clone());
        }
    }
    if out.is_empty() {
        if let Some(en) = locs.iter().find(|l| l.eq_ignore_ascii_case("en") || l.eq_ignore_ascii_case("English")) {
            out.push(en.clone());
        } else if let Some(first) = locs.first() {
            out.push(first.clone());
        }
    }
    make_str_array(&out)
}
unsafe extern "C" fn bundle_dev_loc(this: u64, _: u64) -> u64 {
    let k = bridge::str_new("CFBundleDevelopmentRegion", false);
    let v = bundle_info_key(this, 0, k as u64);
    bridge::release(k);
    if v != 0 { v } else { ns("en") }
}
unsafe extern "C" fn bundle_pref_from_for(_c: u64, _: u64, available: u64, prefs: u64) -> u64 {
    let avail: Vec<String> = if available != 0 {
        bridge::arr_values(available as _).into_iter().map(|p| text(p as u64)).collect()
    } else {
        Vec::new()
    };
    let pref_list: Vec<String> = if prefs != 0 {
        bridge::arr_values(prefs as _).into_iter().map(|p| text(p as u64)).collect()
    } else {
        vec![sys_lang_pref(), "en".into()]
    };
    let mut out = Vec::new();
    for p in &pref_list {
        let lang = p.split(&['-', '_'][..]).next().unwrap_or(p);
        for a in &avail {
            if a.eq_ignore_ascii_case(p) || a.eq_ignore_ascii_case(lang) {
                if !out.contains(a) { out.push(a.clone()); }
            }
        }
    }
    if out.is_empty() {
        if let Some(first) = avail.first() { out.push(first.clone()); }
    }
    make_str_array(&out)
}
unsafe extern "C" fn bundle_pref_from(c: u64, _: u64, available: u64) -> u64 {
    bundle_pref_from_for(c, 0, available, 0)
}
unsafe extern "C" fn bundle_archs(this: u64, _: u64) -> u64 {
    let url = bridge::bundle_exec_url(this as _);
    let p = bridge::url_fs_path(url).unwrap_or_default();
    bridge::release(url);
    let mut nums = Vec::new();
    if !p.is_empty() {
        if let Ok(bytes) = std::fs::read(&p) {
            for (cputype, _, _) in crate::macho::slices(&bytes) {
                nums.push(bridge::num_i64(cputype as i64));
            }
        }
    }
    if nums.is_empty() {
        nums.push(bridge::num_i64(0x0100_0007)); // NSBundleExecutableArchitectureX86_64
    }
    let arr = bridge::arr_new(&nums, false) as u64;
    for n in nums { bridge::release(n); }
    autorelease(arr)
}
unsafe extern "C" fn bundle_priv_fw(this: u64, _: u64) -> u64 {
    let root = text(bundle_path_s(this, 0));
    if root.is_empty() { return 0; }
    ns(&format!("{root}/Contents/Frameworks"))
}
unsafe extern "C" fn bundle_priv_fw_url(this: u64, _: u64) -> u64 {
    let root = text(bundle_path_s(this, 0));
    if root.is_empty() { return 0; }
    let s = bridge::str_new(&format!("{root}/Contents/Frameworks"), false);
    let u = bridge::url_from_path(s, true);
    bridge::release(s);
    autorelease(u as u64)
}
unsafe extern "C" fn bundle_plugins(this: u64, _: u64) -> u64 {
    let root = text(bundle_path_s(this, 0));
    if root.is_empty() { return 0; }
    ns(&format!("{root}/Contents/PlugIns"))
}
unsafe extern "C" fn bundle_plugins_url(this: u64, _: u64) -> u64 {
    let root = text(bundle_path_s(this, 0));
    if root.is_empty() { return 0; }
    let s = bridge::str_new(&format!("{root}/Contents/PlugIns"), false);
    let u = bridge::url_from_path(s, true);
    bridge::release(s);
    autorelease(u as u64)
}
unsafe extern "C" fn bundle_shared_support(this: u64, _: u64) -> u64 {
    let root = text(bundle_path_s(this, 0));
    if root.is_empty() { return 0; }
    ns(&format!("{root}/Contents/SharedSupport"))
}
unsafe extern "C" fn bundle_shared_support_url(this: u64, _: u64) -> u64 {
    let root = text(bundle_path_s(this, 0));
    if root.is_empty() { return 0; }
    let s = bridge::str_new(&format!("{root}/Contents/SharedSupport"), false);
    let u = bridge::url_from_path(s, true);
    bridge::release(s);
    autorelease(u as u64)
}
fn parse_strings_table(bytes: &[u8]) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    // 1. Try CFPropertyList (handles binary bplist00 and XML .strings files).
    let d = bridge::data_new(bytes, false);
    let pl = bridge::plist_read(d, false);
    bridge::release(d);
    if !pl.is_null() {
        for (k, v) in bridge::dict_pairs(pl) {
            if let (Some(ks), Some(vs)) = (bridge::str_text(k), bridge::str_text(v)) {
                map.insert(ks, vs);
            }
        }
        bridge::release(pl);
        if !map.is_empty() {
            return map;
        }
    }
    // 2. Fallback: classic OpenStep UTF-8 or UTF-16 `.strings` `"key" = "value";`.
    let text = if bytes.starts_with(&[0xFF, 0xFE]) {
        let u16s: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&u16s)
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        let u16s: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&u16s)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let parse_quoted = |i: &mut usize| -> Option<String> {
        while *i < chars.len() {
            if chars[*i] == '/' && *i + 1 < chars.len() && chars[*i + 1] == '*' {
                *i += 2;
                while *i + 1 < chars.len() && !(chars[*i] == '*' && chars[*i + 1] == '/') { *i += 1; }
                *i = (*i + 2).min(chars.len());
            } else if chars[*i] == '/' && *i + 1 < chars.len() && chars[*i + 1] == '/' {
                while *i < chars.len() && chars[*i] != '\n' { *i += 1; }
            } else if chars[*i] == '"' {
                *i += 1;
                let mut out = String::new();
                while *i < chars.len() && chars[*i] != '"' {
                    if chars[*i] == '\\' && *i + 1 < chars.len() {
                        *i += 1;
                        match chars[*i] {
                            'n' => out.push('\n'),
                            'r' => out.push('\r'),
                            't' => out.push('\t'),
                            c => out.push(c),
                        }
                    } else {
                        out.push(chars[*i]);
                    }
                    *i += 1;
                }
                if *i < chars.len() { *i += 1; }
                return Some(out);
            } else {
                *i += 1;
            }
        }
        None
    };
    while let Some(k) = parse_quoted(&mut i) {
        while i < chars.len() && chars[i] != '=' && chars[i] != '"' { i += 1; }
        if i < chars.len() && chars[i] == '=' {
            i += 1;
            if let Some(v) = parse_quoted(&mut i) {
                map.insert(k, v);
            }
        }
    }
    map
}
unsafe extern "C" fn bundle_loc_str(this: u64, _: u64, key: u64, val: u64, table: u64) -> u64 {
    let k = text(key);
    if !k.is_empty() && this != 0 {
        let tbl = if table != 0 {
            let t = text(table);
            if t.is_empty() { "Localizable".to_string() } else { t }
        } else {
            "Localizable".to_string()
        };
        let root = text(bundle_path_s(this, 0));
        if !root.is_empty() {
            static TABLES: LazyLock<Mutex<std::collections::HashMap<(String, String), std::collections::HashMap<String, String>>>> =
                LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));
            let cache_key = (root.clone(), tbl.clone());
            let mut g = TABLES.lock().unwrap_or_else(|e| e.into_inner());
            let map = g.entry(cache_key).or_insert_with(|| {
                let res = crate::frameworks::corefoundation::cf::bundle::resources_dir(std::path::Path::new(&root));
                let pref = sys_lang_pref();
                let cands = [
                    res.join(format!("{pref}.lproj")).join(format!("{tbl}.strings")),
                    res.join("en.lproj").join(format!("{tbl}.strings")),
                    res.join("English.lproj").join(format!("{tbl}.strings")),
                    res.join("Base.lproj").join(format!("{tbl}.strings")),
                    res.join(format!("{tbl}.strings")),
                ];
                for p in cands {
                    if let Ok(bytes) = std::fs::read(&p) {
                        return parse_strings_table(&bytes);
                    }
                }
                std::collections::HashMap::new()
            });
            if let Some(found) = map.get(&k) {
                return ns(found);
            }
        }
    }
    if val != 0 && !text(val).is_empty() { val } else { key }
}
unsafe extern "C" fn bundle_load(_this: u64, _: u64) -> u64 { 1 }
unsafe extern "C" fn bundle_load_err(_this: u64, _: u64, err: *mut u64) -> u64 {
    if !err.is_null() {
        *err = 0;
    }
    1
}
fn find_aux_executable(this: u64, name: u64) -> Option<String> {
    if name == 0 {
        return None;
    }
    let exe_name = text(name);
    if exe_name.is_empty() {
        return None;
    }
    let root = unsafe { text(bundle_path_s(this, 0)) };
    if root.is_empty() {
        return None;
    }
    let base = std::path::Path::new(&root);
    let candidates = [
        base.join("Contents/MacOS").join(&exe_name),
        base.join("Contents/Helpers").join(&exe_name),
        base.join("Versions/Current").join(&exe_name),
        base.join(&exe_name),
    ];
    for c in candidates {
        if c.exists() {
            return Some(c.display().to_string());
        }
    }
    None
}
unsafe extern "C" fn bundle_aux_exe(this: u64, _: u64, name: u64) -> u64 {
    match find_aux_executable(this, name) {
        Some(p) => ns(&p),
        None => 0,
    }
}
unsafe extern "C" fn bundle_aux_exe_url(this: u64, _: u64, name: u64) -> u64 {
    let Some(p) = find_aux_executable(this, name) else { return 0 };
    let s = bridge::str_new(&p, false);
    let u = bridge::url_from_path(s, false);
    bridge::release(s);
    autorelease(u as u64)
}
fn collect_bundle_resources(this: u64, ext: u64, sub: u64) -> Vec<String> {
    let res = unsafe { text(bundle_res_path(this, 0)) };
    if res.is_empty() {
        return Vec::new();
    }
    let mut dir = std::path::PathBuf::from(res);
    if sub != 0 {
        let s = text(sub);
        if !s.is_empty() {
            dir = dir.join(s);
        }
    }
    let want_ext = if ext != 0 { text(ext) } else { String::new() };
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for ent in rd.flatten() {
            let p = ent.path();
            if want_ext.is_empty()
                || p.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case(&want_ext)).unwrap_or(false)
            {
                out.push(p.display().to_string());
            }
        }
    }
    out.sort();
    out
}
unsafe extern "C" fn bundle_paths_res(this: u64, _: u64, ext: u64, sub: u64) -> u64 {
    make_str_array(&collect_bundle_resources(this, ext, sub))
}
unsafe extern "C" fn bundle_urls_res(this: u64, _: u64, ext: u64, sub: u64) -> u64 {
    let paths = collect_bundle_resources(this, ext, sub);
    let owned: Vec<u64> = paths
        .iter()
        .map(|p| {
            let s = bridge::str_new(p, false);
            let u = bridge::url_from_path(s, std::path::Path::new(p).is_dir()) as u64;
            bridge::release(s);
            u
        })
        .collect();
    let refs: Vec<bridge::Obj> = owned.iter().map(|&p| p as bridge::Obj).collect();
    let arr = bridge::arr_new(&refs, false) as u64;
    for p in owned {
        bridge::release(p as _);
    }
    autorelease(arr)
}
unsafe extern "C" fn bundle_res(this: u64, _: u64, name: u64, typ: u64) -> u64 {
    bundle_res_sub(this, 0, name, typ, 0)
}
unsafe extern "C" fn bundle_res_sub(this: u64, _: u64, name: u64, typ: u64, sub: u64) -> u64 {
    let url = bridge::bundle_resource(this as _, name as _, typ as _, sub as _);
    if url.is_null() {
        return 0;
    }
    let p = bridge::url_fs_path(url).unwrap_or_default();
    bridge::release(url);
    ns(&p)
}
/// "<sub>/<loc>.lproj" (or "<loc>.lproj"), as NSBundle searches localized resources.
unsafe fn lproj_sub(sub: u64, loc: u64) -> Option<u64> {
    if loc == 0 {
        return None;
    }
    let l = text(loc);
    if l.is_empty() {
        return None;
    }
    let s = if sub == 0 { String::new() } else { text(sub) };
    Some(ns(&if s.is_empty() { format!("{l}.lproj") } else { format!("{s}/{l}.lproj") }))
}
unsafe extern "C" fn bundle_res_loc(this: u64, c: u64, name: u64, typ: u64, sub: u64, loc: u64) -> u64 {
    if let Some(ls) = lproj_sub(sub, loc) {
        let r = bundle_res_sub(this, c, name, typ, ls);
        if r != 0 {
            return r;
        }
    }
    bundle_res_sub(this, c, name, typ, sub)
}
unsafe extern "C" fn bundle_res_url_sub(this: u64, _: u64, name: u64, ext: u64, sub: u64) -> u64 {
    let url = bridge::bundle_resource(this as _, name as _, ext as _, sub as _);
    if url.is_null() { 0 } else { autorelease(url as u64) }
}
unsafe extern "C" fn bundle_res_url_loc(this: u64, c: u64, name: u64, ext: u64, sub: u64, loc: u64) -> u64 {
    if let Some(ls) = lproj_sub(sub, loc) {
        let r = bundle_res_url_sub(this, c, name, ext, ls);
        if r != 0 {
            return r;
        }
    }
    bundle_res_url_sub(this, c, name, ext, sub)
}
unsafe extern "C" fn bundle_res_url_m(this: u64, _: u64, name: u64, ext: u64) -> u64 {
    let url = bridge::bundle_resource(this as _, name as _, ext as _, std::ptr::null());
    if url.is_null() { 0 } else { autorelease(url as u64) }
}

unsafe extern "C" fn proc_info(_c: u64, _: u64) -> u64 {
    singleton("NSProcessInfo")
}
/// Real thermal state from Linux `/sys/class/thermal/thermal_zone*/temp` (millidegrees C):
/// 0=Nominal (<75C), 1=Fair (75-85C), 2=Serious (85-95C), 3=Critical (>=95C).
unsafe extern "C" fn proc_false(_t: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn proc_thermal(_t: u64, _: u64) -> i64 {
    let mut max_mc: i64 = 0;
    if let Ok(rd) = std::fs::read_dir("/sys/class/thermal") {
        for ent in rd.flatten() {
            let name = ent.file_name();
            if name.to_string_lossy().starts_with("thermal_zone") {
                if let Ok(s) = std::fs::read_to_string(ent.path().join("temp")) {
                    if let Ok(v) = s.trim().parse::<i64>() {
                        if v > max_mc && v < 150_000 {
                            max_mc = v;
                        }
                    }
                }
            }
        }
    }
    if max_mc >= 95_000 {
        3
    } else if max_mc >= 85_000 {
        2
    } else if max_mc >= 75_000 {
        1
    } else {
        0
    }
}
unsafe extern "C" fn proc_low_power(_t: u64, _: u64) -> u64 {
    let lp = std::fs::read_to_string("/sys/firmware/acpi/platform_profile")
        .map(|s| s.trim() == "low-power")
        .unwrap_or(false);
    yes(lp)
}
static AUTO_TERM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
unsafe extern "C" fn proc_begin_act(_t: u64, _: u64, _opts: u64, _reason: u64) -> u64 {
    autorelease(unsafe { objc::msg_send(class("NSObject"), "new", &[]) })
}
unsafe extern "C" fn proc_end_act(_t: u64, _: u64, _act: u64) {}
unsafe extern "C" fn proc_perf_act(_t: u64, _: u64, _opts: u64, _reason: u64, blk: u64) {
    if blk != 0 {
        let invoke = unsafe { *((blk as *const u8).add(16) as *const u64) };
        if invoke != 0 {
            let invoke = crate::rosetta::bridge::ensure_host_callable(invoke);
            let f: extern "C" fn(u64) = unsafe { std::mem::transmute(invoke) };
            f(blk);
        }
    }
}
unsafe extern "C" fn proc_nop(_t: u64, _: u64) {}
unsafe extern "C" fn proc_nop1(_t: u64, _: u64, _: u64) {}
unsafe extern "C" fn proc_auto_term(_t: u64, _: u64) -> u64 {
    yes(AUTO_TERM.load(std::sync::atomic::Ordering::Relaxed))
}
unsafe extern "C" fn proc_set_auto_term(_t: u64, _: u64, v: u64) {
    AUTO_TERM.store(v != 0, std::sync::atomic::Ordering::Relaxed);
}
unsafe extern "C" fn proc_pid(_t: u64, _: u64) -> u64 {
    std::process::id() as u64
}
unsafe extern "C" fn proc_name(_t: u64, _: u64) -> u64 {
    let exe = std::env::current_exe().ok();
    let name = exe.as_ref().and_then(|p| p.file_name()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "obuntu-mac".into());
    ns(&name)
}
unsafe extern "C" fn proc_args(_t: u64, _: u64) -> u64 {
    let args: Vec<_> = std::env::args().map(|a| bridge::str_new(&a, false)).collect();
    let arr = bridge::arr_new(&args, false);
    for a in args {
        bridge::release(a);
    }
    autorelease(arr as u64)
}
unsafe extern "C" fn proc_env(_t: u64, _: u64) -> u64 {
    let mut keys = Vec::new();
    let mut vals = Vec::new();
    for (k, v) in std::env::vars() {
        keys.push(bridge::str_new(&k, false));
        vals.push(bridge::str_new(&v, false));
    }
    let d = bridge::dict_from(&keys, &vals, false);
    for p in keys.into_iter().chain(vals) {
        bridge::release(p);
    }
    autorelease(d as u64)
}
/// NSOperatingSystemVersion is 24 bytes, so it comes back through a hidden pointer
/// (objc_msgSend_stret): the IMP receives (result, self, _cmd).
pub(crate) unsafe extern "C" fn proc_os_version(out: *mut i64, _t: u64, _: u64) -> *mut i64 {
    use crate::frameworks::macos_version as v;
    if !out.is_null() {
        *out = v::MAJOR;
        *out.add(1) = v::MINOR;
        *out.add(2) = v::PATCH;
    }
    out
}
/// The 24-byte struct argument is passed in memory on the stack (x86-64 SysV).
#[repr(C)]
pub struct OsVersion(i64, i64, i64);
unsafe extern "C" fn proc_os_at_least(_t: u64, _: u64, want: OsVersion) -> bool {
    use crate::frameworks::macos_version as v;
    (v::MAJOR, v::MINOR, v::PATCH) >= (want.0, want.1, want.2)
}
unsafe extern "C" fn proc_os(_t: u64, _: u64) -> u64 {
    use crate::frameworks::macos_version as v;
    ns(&format!("Version {} (Build {})", v::PRODUCT, v::BUILD))
}
unsafe extern "C" fn proc_host(_t: u64, _: u64) -> u64 {
    let mut buf = [0u8; 256];
    let n = unsafe {
        extern "C" {
            fn gethostname(b: *mut i8, n: usize) -> i32;
        }
        gethostname(buf.as_mut_ptr() as *mut i8, buf.len())
    };
    if n != 0 {
        return ns("localhost");
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    ns(&String::from_utf8_lossy(&buf[..end]))
}
unsafe extern "C" fn proc_cpus(_t: u64, _: u64) -> u64 {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as u64
}
unsafe extern "C" fn proc_mem(_t: u64, _: u64) -> u64 {
    let text = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            let kb: u64 = rest.split_whitespace().next().unwrap_or("0").parse().unwrap_or(0);
            return kb.saturating_mul(1024);
        }
    }
    8 << 30
}
unsafe extern "C" fn proc_uptime(_t: u64, _: u64) -> f64 {
    std::fs::read_to_string("/proc/uptime").ok().and_then(|s| s.split_whitespace().next().and_then(|n| n.parse().ok())).unwrap_or(0.0)
}
unsafe extern "C" fn proc_user(_t: u64, _: u64) -> u64 {
    ns(&std::env::var("USER").unwrap_or_else(|_| "user".into()))
}
unsafe extern "C" fn proc_unique(_t: u64, _: u64) -> u64 {
    let u = bridge::uuid_new();
    let s = bridge::uuid_string(u);
    bridge::release(u);
    autorelease(s as u64)
}

static REG_DEFAULTS: OnceLock<Mutex<u64>> = OnceLock::new();
fn registered() -> u64 {
    *REG_DEFAULTS.get_or_init(|| {
        let d = bridge::dict_new(true);
        Mutex::new(d as u64)
    }).lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
struct DefaultsInstance {
    primary_suite: Option<String>,
    extra_suites: Vec<String>,
}
static DEFAULTS_INST: LazyLock<Mutex<std::collections::HashMap<u64, DefaultsInstance>>> =
    LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));
static SUITE_STORES: LazyLock<Mutex<std::collections::HashMap<String, u64>>> =
    LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));
static VOLATILE_DOMAINS: LazyLock<Mutex<std::collections::HashMap<String, u64>>> =
    LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));

fn suite_dict(name: &str) -> u64 {
    let mut g = SUITE_STORES.lock().unwrap_or_else(|e| e.into_inner());
    *g.entry(name.to_string()).or_insert_with(|| bridge::dict_new(true) as u64)
}

unsafe extern "C" fn def_std(_c: u64, _: u64) -> u64 {
    singleton("NSUserDefaults")
}
unsafe extern "C" fn def_reset(_c: u64, _: u64) {}
unsafe extern "C" fn def_init(this: u64, _: u64) -> u64 {
    DEFAULTS_INST.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default();
    this
}
unsafe extern "C" fn def_init_suite(this: u64, _: u64, suite: u64) -> u64 {
    let s = text(suite);
    let mut inst = DefaultsInstance::default();
    if !s.is_empty() {
        let _ = suite_dict(&s);
        inst.primary_suite = Some(s);
    }
    DEFAULTS_INST.lock().unwrap_or_else(|e| e.into_inner()).insert(this, inst);
    this
}
unsafe extern "C" fn def_add_suite(this: u64, _: u64, suite: u64) {
    let s = text(suite);
    if s.is_empty() {
        return;
    }
    let _ = suite_dict(&s);
    let mut g = DEFAULTS_INST.lock().unwrap_or_else(|e| e.into_inner());
    let inst = g.entry(this).or_default();
    if !inst.extra_suites.contains(&s) {
        inst.extra_suites.push(s);
    }
}
unsafe extern "C" fn def_remove_suite(this: u64, _: u64, suite: u64) {
    let s = text(suite);
    let mut g = DEFAULTS_INST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(inst) = g.get_mut(&this) {
        inst.extra_suites.retain(|x| x != &s);
    }
}
unsafe extern "C" fn def_arr(this: u64, sel: u64, key: u64) -> u64 {
    let v = def_obj(this, sel, key);
    if v != 0 && objc::msg_send(v, "isKindOfClass:", &[class("NSArray")]) != 0 { v } else { 0 }
}
unsafe extern "C" fn def_dict(this: u64, sel: u64, key: u64) -> u64 {
    let v = def_obj(this, sel, key);
    if v != 0 && objc::msg_send(v, "isKindOfClass:", &[class("NSDictionary")]) != 0 { v } else { 0 }
}
unsafe extern "C" fn def_data(this: u64, sel: u64, key: u64) -> u64 {
    let v = def_obj(this, sel, key);
    if v != 0 && objc::msg_send(v, "isKindOfClass:", &[class("NSData")]) != 0 { v } else { 0 }
}
unsafe extern "C" fn def_obj(this: u64, _: u64, key: u64) -> u64 {
    if key == 0 {
        return 0;
    }
    let (primary, extras) = {
        let g = DEFAULTS_INST.lock().unwrap_or_else(|e| e.into_inner());
        g.get(&this)
            .map(|i| (i.primary_suite.clone(), i.extra_suites.clone()))
            .unwrap_or((None, Vec::new()))
    };
    if let Some(ref s) = primary {
        let d = suite_dict(s);
        let hit = bridge::dict_get(d as _, key as _);
        if !hit.is_null() {
            return autorelease(bridge::retain(hit) as u64);
        }
    } else {
        let v = bridge::pref_copy(key as _);
        if !v.is_null() {
            return autorelease(v as u64);
        }
    }
    for s in &extras {
        let d = suite_dict(s);
        let hit = bridge::dict_get(d as _, key as _);
        if !hit.is_null() {
            return autorelease(bridge::retain(hit) as u64);
        }
    }
    let g = registered();
    let hit = bridge::dict_get(g as _, key as _);
    if hit.is_null() { 0 } else { autorelease(bridge::retain(hit) as u64) }
}
unsafe extern "C" fn def_str(this: u64, cmd: u64, key: u64) -> u64 {
    let v = def_obj(this, cmd, key);
    if bridge::is_string(v as _) { v } else { 0 }
}
unsafe extern "C" fn def_str_arr(this: u64, cmd: u64, key: u64) -> u64 {
    let v = def_obj(this, cmd, key);
    if v != 0 && bridge::arr_count(v as _) >= 0 { v } else { 0 }
}
unsafe extern "C" fn def_bool(this: u64, cmd: u64, key: u64) -> u64 {
    let v = def_obj(this, cmd, key);
    yes(bridge::bool_of(v as _) || text(v) == "YES" || text(v) == "true")
}
unsafe extern "C" fn def_int(this: u64, cmd: u64, key: u64) -> u64 {
    let v = def_obj(this, cmd, key);
    bridge::num_as_i64(v as _).unwrap_or_else(|| text(v).trim().parse().unwrap_or(0)) as u64
}
unsafe extern "C" fn def_float(this: u64, cmd: u64, key: u64) -> f32 {
    def_double(this, cmd, key) as f32
}
unsafe extern "C" fn def_double(this: u64, cmd: u64, key: u64) -> f64 {
    let v = def_obj(this, cmd, key);
    bridge::num_as_f64(v as _).unwrap_or_else(|| text(v).trim().parse().unwrap_or(0.0))
}
unsafe extern "C" fn def_url(this: u64, cmd: u64, key: u64) -> u64 {
    let v = def_obj(this, cmd, key);
    if v == 0 {
        return 0;
    }
    if bridge::is_string(v as _) {
        let s = text(v);
        if s.starts_with('/') {
            return objc::msg_send(class("NSURL"), "fileURLWithPath:", &[v]);
        }
        return objc::msg_send(class("NSURL"), "URLWithString:", &[v]);
    }
    v
}
unsafe extern "C" fn def_set(this: u64, _: u64, obj: u64, key: u64) {
    if key == 0 {
        return;
    }
    let primary = DEFAULTS_INST
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&this)
        .and_then(|i| i.primary_suite.clone());
    if let Some(s) = primary {
        let d = suite_dict(&s);
        if obj != 0 {
            bridge::dict_set(d as _, key as _, obj as _);
        } else {
            objc::msg_send(d, "removeObjectForKey:", &[key]);
        }
        return;
    }
    bridge::pref_set(key as _, obj as _);
    bridge::pref_sync();
}
unsafe extern "C" fn def_set_bool(this: u64, cmd: u64, v: u64, key: u64) {
    let n = bridge::num_bool(v != 0);
    def_set(this, cmd, n as u64, key);
    bridge::release(n);
}
unsafe extern "C" fn def_set_int(this: u64, cmd: u64, v: i64, key: u64) {
    let n = bridge::num_i64(v);
    def_set(this, cmd, n as u64, key);
    bridge::release(n);
}
unsafe extern "C" fn def_set_float(this: u64, cmd: u64, v: f32, key: u64) {
    def_set_double(this, cmd, v as f64, key);
}
unsafe extern "C" fn def_set_double(this: u64, cmd: u64, v: f64, key: u64) {
    let n = bridge::num_f64(v);
    def_set(this, cmd, n as u64, key);
    bridge::release(n);
}
unsafe extern "C" fn def_set_url(this: u64, cmd: u64, url: u64, key: u64) {
    let s = if url != 0 { objc::msg_send(url, "absoluteString", &[]) } else { 0 };
    def_set(this, cmd, s, key);
}
unsafe extern "C" fn def_remove(this: u64, cmd: u64, key: u64) {
    def_set(this, cmd, 0, key);
}
unsafe extern "C" fn def_sync(_t: u64, _: u64) -> u64 {
    yes(bridge::pref_sync())
}
unsafe extern "C" fn def_all(this: u64, _: u64) -> u64 {
    let d = bridge::dict_new(true);
    let g = registered();
    for (k, v) in bridge::dict_pairs(g as _) {
        bridge::dict_set(d, k, v);
    }
    let (primary, extras) = {
        let m = DEFAULTS_INST.lock().unwrap_or_else(|e| e.into_inner());
        m.get(&this)
            .map(|i| (i.primary_suite.clone(), i.extra_suites.clone()))
            .unwrap_or((None, Vec::new()))
    };
    for s in extras.iter().rev() {
        let sd = suite_dict(s);
        for (k, v) in bridge::dict_pairs(sd as _) {
            bridge::dict_set(d, k, v);
        }
    }
    if let Some(s) = primary {
        let sd = suite_dict(&s);
        for (k, v) in bridge::dict_pairs(sd as _) {
            bridge::dict_set(d, k, v);
        }
    } else {
        let keys = bridge::pref_keys();
        let n = bridge::arr_count(keys);
        for i in 0..n {
            let k = bridge::arr_get(keys, i);
            let v = bridge::pref_copy(k);
            if !v.is_null() {
                bridge::dict_set(d, k, v);
                bridge::release(v);
            }
        }
        bridge::release(keys);
    }
    autorelease(d as u64)
}
unsafe extern "C" fn def_register(_t: u64, _: u64, dict: u64) {
    let g = registered();
    for (k, v) in bridge::dict_pairs(dict as _) {
        if bridge::dict_get(g as _, k).is_null() {
            bridge::dict_set(g as _, k, v);
        }
    }
}
unsafe extern "C" fn def_pers_domain(_t: u64, _: u64, name: u64) -> u64 {
    let s = text(name);
    if s.is_empty() {
        return 0;
    }
    if let Some(d) = SUITE_STORES.lock().unwrap_or_else(|e| e.into_inner()).get(&s).copied() {
        return autorelease(bridge::retain(d as _) as u64);
    }
    // Check ~/Library/Preferences/<domain>.plist if present on disk.
    let plist_path = rewrite_mac_path(&format!("{}/Library/Preferences/{s}.plist", home_dir().display()));
    if let Ok(bytes) = std::fs::read(&plist_path) {
        let data = bridge::data_new(&bytes, false);
        let pl = bridge::plist_read(data, true);
        bridge::release(data);
        if !pl.is_null() && crate::frameworks::corefoundation::cf::type_id(pl) == crate::frameworks::corefoundation::cf::TYPE_DICTIONARY as usize {
            SUITE_STORES.lock().unwrap_or_else(|e| e.into_inner()).insert(s, pl as u64);
            return autorelease(bridge::retain(pl) as u64);
        }
        if !pl.is_null() {
            bridge::release(pl);
        }
    }
    // Provide baseline macOS Dock preferences dictionary so Chromium/AppKit dock queries
    // receive a valid NSDictionary instead of nil.
    if s == "com.apple.dock" {
        let d = bridge::dict_new(true);
        let k_apps = bridge::str_new("persistent-apps", false);
        let v_apps = bridge::arr_new(&[], false);
        bridge::dict_set(d, k_apps, v_apps);
        bridge::release(k_apps);
        bridge::release(v_apps);
        let k_oth = bridge::str_new("persistent-others", false);
        let v_oth = bridge::arr_new(&[], false);
        bridge::dict_set(d, k_oth, v_oth);
        bridge::release(k_oth);
        bridge::release(v_oth);
        let k_sz = bridge::str_new("tilesize", false);
        let v_sz = bridge::num_i64(48);
        bridge::dict_set(d, k_sz, v_sz);
        bridge::release(k_sz);
        bridge::release(v_sz);
        let k_or = bridge::str_new("orientation", false);
        let v_or = bridge::str_new("bottom", false);
        bridge::dict_set(d, k_or, v_or);
        bridge::release(k_or);
        bridge::release(v_or);
        SUITE_STORES.lock().unwrap_or_else(|e| e.into_inner()).insert(s, d as u64);
        return autorelease(bridge::retain(d) as u64);
    }
    0
}
unsafe extern "C" fn def_set_pers_domain(_t: u64, _: u64, dict: u64, name: u64) {
    let s = text(name);
    if s.is_empty() {
        return;
    }
    let copy = bridge::dict_new(true);
    for (k, v) in bridge::dict_pairs(dict as _) {
        bridge::dict_set(copy, k, v);
    }
    let mut g = SUITE_STORES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(old) = g.insert(s, copy as u64) {
        bridge::release(old as _);
    }
}
unsafe extern "C" fn def_rm_pers_domain(_t: u64, _: u64, name: u64) {
    let s = text(name);
    if let Some(old) = SUITE_STORES.lock().unwrap_or_else(|e| e.into_inner()).remove(&s) {
        bridge::release(old as _);
    }
}
unsafe extern "C" fn def_vol_domain(_t: u64, _: u64, name: u64) -> u64 {
    let s = text(name);
    let g = VOLATILE_DOMAINS.lock().unwrap_or_else(|e| e.into_inner());
    g.get(&s).copied().map(|d| autorelease(bridge::retain(d as _) as u64)).unwrap_or(0)
}
unsafe extern "C" fn def_set_vol_domain(_t: u64, _: u64, dict: u64, name: u64) {
    let s = text(name);
    if s.is_empty() {
        return;
    }
    let copy = bridge::dict_new(true);
    for (k, v) in bridge::dict_pairs(dict as _) {
        bridge::dict_set(copy, k, v);
    }
    let mut g = VOLATILE_DOMAINS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(old) = g.insert(s, copy as u64) {
        bridge::release(old as _);
    }
}
unsafe extern "C" fn def_vol_names(_t: u64, _: u64) -> u64 {
    let names: Vec<String> = VOLATILE_DOMAINS.lock().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect();
    let items: Vec<_> = names.iter().map(|s| bridge::str_new(s, false)).collect();
    let arr = bridge::arr_new(&items, false) as u64;
    for it in items {
        bridge::release(it);
    }
    autorelease(arr)
}

static WS: OnceLock<u64> = OnceLock::new();
unsafe extern "C" fn ws_shared(_c: u64, _: u64) -> u64 {
    *WS.get_or_init(|| {
        let o = objc::msg_send(class("NSWorkspace"), "alloc", &[]);
        objc::msg_send(o, "init", &[])
    })
}
unsafe extern "C" fn ws_open_url(_t: u64, _: u64, url: u64) -> u64 {
    let s = if bridge::is_string(url as _) {
        text(url)
    } else {
        let owned = bridge::url_string(url as _);
        text(owned as u64)
    };
    open_target(&s);
    1
}
unsafe extern "C" fn ws_open_file(_t: u64, _: u64, path: u64) -> u64 {
    open_target(&path_of(path));
    1
}

pub unsafe extern "C" fn NSHomeDirectory() -> u64 {
    super::ensure();
    ns(&home_dir().display().to_string())
}
pub unsafe extern "C" fn NSTemporaryDirectory() -> u64 {
    super::ensure();
    let p = mac_tmp();
    let _ = std::fs::create_dir_all(&p);
    let mut s = p.display().to_string();
    if !s.ends_with('/') {
        s.push('/');
    }
    ns(&s)
}
pub unsafe extern "C" fn NSUserName() -> u64 {
    super::ensure();
    proc_user(0, 0)
}
pub unsafe extern "C" fn NSFullUserName() -> u64 {
    NSUserName()
}
pub unsafe extern "C" fn NSHomeDirectoryForUser(user: u64) -> u64 {
    super::ensure();
    if user == 0 || text(user).is_empty() {
        return NSHomeDirectory();
    }
    ns(&format!("/home/{}", text(user)))
}
pub unsafe extern "C" fn NSSearchPathForDirectoriesInDomains(dir: u64, _domain: u64, expand: u64) -> u64 {
    super::ensure();
    let _ = expand;
    let paths = search_paths(dir);
    let mut owned = Vec::new();
    for p in &paths {
        let _ = std::fs::create_dir_all(p);
        owned.push(bridge::str_new(p, false));
    }
    let arr = bridge::arr_new(&owned, false);
    for o in owned {
        bridge::release(o);
    }
    autorelease(arr as u64)
}
pub unsafe extern "C" fn NSStringFromClass(cls: u64) -> u64 {
    super::ensure();
    ns(&objc::class_name_of_object(cls))
}
pub unsafe extern "C" fn NSStringFromSelector(sel: u64) -> u64 {
    super::ensure();
    ns(&cstr(sel))
}
pub unsafe extern "C" fn NSClassFromString(s: u64) -> u64 {
    super::ensure();
    let name = text(s);
    if name.starts_with("CA") {
        crate::frameworks::quartzcore::ensure();
    } else if name.starts_with("MTL") {
        crate::frameworks::metal::ensure();
    }
    let cls = objc::class_by_name(&name);
    if std::env::var_os("OBUNTU_MAC_CA").is_some() && name.starts_with("CA") {
        eprintln!("NSClassFromString({name:?}) pid={} -> {cls:#x}", std::process::id());
    }
    cls
}
pub unsafe extern "C" fn NSSelectorFromString(s: u64) -> u64 {
    super::ensure();
    objc::selector(&text(s))
}
static UNCAUGHT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub unsafe extern "C" fn NSSetUncaughtExceptionHandler(handler: u64) {
    UNCAUGHT.store(handler, std::sync::atomic::Ordering::Release);
}
pub unsafe extern "C" fn NSGetUncaughtExceptionHandler() -> u64 {
    UNCAUGHT.load(std::sync::atomic::Ordering::Acquire)
}
pub unsafe extern "C" fn NSStringFromRange(loc: u64, len: u64) -> u64 {
    super::ensure();
    ns(&format!("{{{loc}, {len}}}"))
}
pub unsafe extern "C" fn NSLog(fmt: u64, mut ap: ...) {
    super::ensure();
    let made = bridge::str_format(fmt as _, &mut ap);
    let msg = bridge::str_text(made).unwrap_or_default();
    bridge::release(made);
    eprintln!("obuntu-mac: {msg}");
}
pub unsafe extern "C" fn NSLogv(fmt: u64, mut ap: std::ffi::VaList) {
    let made = bridge::str_format(fmt as _, &mut ap);
    let msg = bridge::str_text(made).unwrap_or_default();
    bridge::release(made);
    eprintln!("obuntu-mac: {msg}");
}
