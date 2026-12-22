//! CFPreferences. Values persist as an XML plist at
//! `~/.config/obuntu/mac-prefs/<bundle-id>.plist`.

use super::{export_cell, release, retain, CFTypeRef};
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::{Mutex, OnceLock};

struct Store {
    id: String,
    dict: CFTypeRef,
    dirty: bool,
}
unsafe impl Send for Store {}

static STORES: Mutex<Vec<Store>> = Mutex::new(Vec::new());
static SUITES: Mutex<Vec<(String, Vec<String>)>> = Mutex::new(Vec::new());
static DIR_OVERRIDE: Mutex<Option<PathBuf>> = Mutex::new(None);

#[cfg(test)]
pub(super) fn set_prefs_dir_for_tests(p: Option<PathBuf>) {
    *DIR_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()) = p;
    SUITES.lock().unwrap_or_else(|e| e.into_inner()).clear();
    let mut g = STORES.lock().unwrap_or_else(|e| e.into_inner());
    for s in g.drain(..) {
        release(s.dict);
    }
}

fn prefs_dir() -> PathBuf {
    if let Some(p) = DIR_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return p;
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(home).join(".config/obuntu/mac-prefs")
}

fn safe_id(id: &str) -> String {
    id.chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .collect()
}

fn current_app() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    *S.get_or_init(|| super::string::immortal("kCFPreferencesCurrentApplication") as usize) as CFTypeRef
}
fn current_user() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    *S.get_or_init(|| super::string::immortal("kCFPreferencesCurrentUser") as usize) as CFTypeRef
}
fn any_user() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    *S.get_or_init(|| super::string::immortal("kCFPreferencesAnyUser") as usize) as CFTypeRef
}
fn current_host() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    *S.get_or_init(|| super::string::immortal("kCFPreferencesCurrentHost") as usize) as CFTypeRef
}
fn any_host() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    *S.get_or_init(|| super::string::immortal("kCFPreferencesAnyHost") as usize) as CFTypeRef
}

fn app_id(app: CFTypeRef) -> String {
    if app.is_null() || app == current_app() || super::equal(app, current_app()) {
        return super::bundle::main_identifier().unwrap_or_else(|| "unknown".into());
    }
    super::string::to_string(app).unwrap_or_else(|| "unknown".into())
}

fn path_for(id: &str) -> PathBuf {
    prefs_dir().join(format!("{}.plist", safe_id(id)))
}

fn load_store(id: &str) -> usize {
    let mut g = STORES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = g.iter().position(|s| s.id == id) {
        return i;
    }
    let path = path_for(id);
    let dict = if let Ok(bytes) = std::fs::read(&path) {
        if let Ok(v) = super::plist::parse_bytes(&bytes) {
            super::plist::to_cf(&v, true, false)
        } else {
            empty_dict()
        }
    } else {
        empty_dict()
    };
    g.push(Store { id: id.to_string(), dict, dirty: false });
    g.len() - 1
}

fn empty_dict() -> CFTypeRef {
    unsafe {
        super::dict::cf_dictionary_create_mutable(std::ptr::null(), 0, super::dict::type_key_callbacks(), super::dict::type_val_callbacks())
    }
}

fn with_store<T>(id: &str, f: impl FnOnce(&mut Store) -> T) -> T {
    let i = load_store(id);
    let mut g = STORES.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut g[i])
}

fn write_store(store: &Store) -> bool {
    let Some(v) = super::plist::from_cf(store.dict) else { return false };
    let Ok(bytes) = super::plist::write_bytes(&v, super::plist::FMT_XML) else { return false };
    let path = path_for(&store.id);
    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return false;
        }
    }
    std::fs::write(path, bytes).is_ok()
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    match n {
        "kCFPreferencesCurrentApplication" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(export_cell(&C, current_app()))
        }
        "kCFPreferencesAnyApplication" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(export_cell(&C, current_app()))
        }
        "kCFPreferencesCurrentUser" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(export_cell(&C, current_user()))
        }
        "kCFPreferencesAnyUser" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(export_cell(&C, any_user()))
        }
        "kCFPreferencesCurrentHost" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(export_cell(&C, current_host()))
        }
        "kCFPreferencesAnyHost" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(export_cell(&C, any_host()))
        }
        "CFPreferencesCopyAppValue" => Some(cf_preferences_copy_app_value as u64),
        "CFPreferencesSetAppValue" => Some(cf_preferences_set_app_value as u64),
        "CFPreferencesAppSynchronize" => Some(cf_preferences_app_synchronize as u64),
        "CFPreferencesCopyValue" => Some(cf_preferences_copy_value as u64),
        "CFPreferencesSetValue" => Some(cf_preferences_set_value as u64),
        "CFPreferencesSynchronize" => Some(cf_preferences_synchronize as u64),
        "CFPreferencesCopyKeyList" => Some(cf_preferences_copy_key_list as u64),
        "CFPreferencesGetAppBooleanValue" => Some(cf_preferences_get_app_boolean_value as u64),
        "CFPreferencesGetAppIntegerValue" => Some(cf_preferences_get_app_integer_value as u64),
        "CFPreferencesAppValueIsForced" => Some(cf_preferences_app_value_is_forced as u64),
        "CFPreferencesCopyMultiple" => Some(cf_preferences_copy_multiple as u64),
        "CFPreferencesSetMultiple" => Some(cf_preferences_set_multiple as u64),
        "CFPreferencesAddSuitePreferencesToApp" => Some(cf_preferences_add_suite as u64),
        "CFPreferencesRemoveSuitePreferencesFromApp" => Some(cf_preferences_remove_suite as u64),
        _ => None,
    }
}

/// Administrator-managed ("forced") preferences: `<dir>/<app id>.plist`, where
/// `<dir>` is `$OBUNTU_MAC_MANAGED_PREFS` or `/etc/obuntu-mac/managed-preferences`.
/// This is where an Obuntu admin puts enterprise policy for Mac apps (the role of
/// configuration profiles on macOS). Read fresh on every call; files are small.
fn managed_value(key: CFTypeRef, id: &str) -> CFTypeRef {
    let dir = std::env::var_os("OBUNTU_MAC_MANAGED_PREFS").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/etc/obuntu-mac/managed-preferences"));
    let Ok(bytes) = std::fs::read(dir.join(format!("{}.plist", safe_id(id)))) else { return std::ptr::null() };
    let Ok(v) = super::plist::parse_bytes(&bytes) else { return std::ptr::null() };
    let d = super::plist::to_cf(&v, false, false);
    let got = super::dict::get(d, key);
    let out = if got.is_null() { std::ptr::null() } else { retain(got) };
    release(d);
    out
}
pub(super) unsafe extern "C" fn cf_preferences_app_value_is_forced(key: CFTypeRef, app: CFTypeRef) -> u8 {
    let v = managed_value(key, &app_id(app));
    if v.is_null() {
        return 0;
    }
    release(v);
    1
}
pub(super) unsafe extern "C" fn cf_preferences_get_app_integer_value(key: CFTypeRef, app: CFTypeRef, exists: *mut u8) -> i64 {
    let v = unsafe { cf_preferences_copy_app_value(key, app) };
    let n = if v.is_null() {
        None
    } else if let Some(n) = super::bridge::num_as_i64(v) {
        Some(n)
    } else if super::type_id(v) == super::TYPE_BOOLEAN as usize {
        Some(i64::from(super::prim::bool_value(v)))
    } else {
        super::string::to_string(v).and_then(|s| s.trim().parse::<i64>().ok())
    };
    if !v.is_null() {
        release(v);
    }
    if !exists.is_null() {
        unsafe { *exists = u8::from(n.is_some()) };
    }
    n.unwrap_or(0)
}
pub(super) unsafe extern "C" fn cf_preferences_copy_multiple(keys: CFTypeRef, app: CFTypeRef, _user: CFTypeRef, _host: CFTypeRef) -> CFTypeRef {
    let out = super::bridge::dict_new(true);
    let wanted = if keys.is_null() {
        let all = unsafe { cf_preferences_copy_key_list(app, std::ptr::null(), std::ptr::null()) };
        let v = super::bridge::arr_values(all);
        let kept: Vec<CFTypeRef> = v.iter().map(|k| retain(*k)).collect();
        release(all);
        kept
    } else {
        super::bridge::arr_values(keys).into_iter().map(retain).collect()
    };
    for k in wanted {
        let v = unsafe { cf_preferences_copy_app_value(k, app) };
        if !v.is_null() {
            super::bridge::dict_set(out, k, v);
            release(v);
        }
        release(k);
    }
    out
}
pub(super) unsafe extern "C" fn cf_preferences_set_multiple(set: CFTypeRef, remove: CFTypeRef, app: CFTypeRef, _user: CFTypeRef, _host: CFTypeRef) {
    for (k, v) in super::bridge::dict_pairs(set) {
        unsafe { cf_preferences_set_app_value(k, v, app) };
    }
    for k in super::bridge::arr_values(remove) {
        unsafe { cf_preferences_set_app_value(k, std::ptr::null(), app) };
    }
}
pub(super) unsafe extern "C" fn cf_preferences_add_suite(app: CFTypeRef, suite: CFTypeRef) {
    let Some(suite_id) = super::string::to_string(suite).filter(|s| !s.is_empty()) else {
        return;
    };
    let id = app_id(app);
    if id == suite_id {
        return;
    }
    let mut g = SUITES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, list)) = g.iter_mut().find(|(a, _)| *a == id) {
        if !list.iter().any(|s| s == &suite_id) {
            list.push(suite_id);
        }
    } else {
        g.push((id, vec![suite_id]));
    }
}

pub(super) unsafe extern "C" fn cf_preferences_remove_suite(app: CFTypeRef, suite: CFTypeRef) {
    let Some(suite_id) = super::string::to_string(suite) else {
        return;
    };
    let id = app_id(app);
    let mut g = SUITES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, list)) = g.iter_mut().find(|(a, _)| *a == id) {
        list.retain(|s| s != &suite_id);
    }
}

fn suites_for(id: &str) -> Vec<String> {
    let g = SUITES.lock().unwrap_or_else(|e| e.into_inner());
    g.iter()
        .find(|(a, _)| a == id)
        .map(|(_, list)| list.clone())
        .unwrap_or_default()
}

pub(super) unsafe extern "C" fn cf_preferences_copy_app_value(key: CFTypeRef, app: CFTypeRef) -> CFTypeRef {
    let id = app_id(app);
    let forced = managed_value(key, &id);
    if !forced.is_null() {
        return forced;
    }
    let direct = with_store(&id, |store| {
        let v = super::dict::get(store.dict, key);
        if v.is_null() { std::ptr::null() } else { retain(v) }
    });
    if !direct.is_null() {
        return direct;
    }
    for suite in suites_for(&id) {
        let sforced = managed_value(key, &suite);
        if !sforced.is_null() {
            return sforced;
        }
        let sv = with_store(&suite, |store| {
            let v = super::dict::get(store.dict, key);
            if v.is_null() { std::ptr::null() } else { retain(v) }
        });
        if !sv.is_null() {
            return sv;
        }
    }
    std::ptr::null()
}
pub(super) unsafe extern "C" fn cf_preferences_set_app_value(key: CFTypeRef, value: CFTypeRef, app: CFTypeRef) {
    let id = app_id(app);
    with_store(&id, |store| {
        if value.is_null() {
            super::dict::cf_dictionary_remove_value(store.dict, key);
        } else {
            super::dict::cf_dictionary_set_value(store.dict, key, value);
        }
        store.dirty = true;
    });
}
pub(super) unsafe extern "C" fn cf_preferences_app_synchronize(app: CFTypeRef) -> u8 {
    let id = app_id(app);
    u8::from(with_store(&id, |store| {
        let ok = write_store(store);
        if ok {
            store.dirty = false;
        }
        ok
    }))
}
pub(super) unsafe extern "C" fn cf_preferences_copy_value(key: CFTypeRef, app: CFTypeRef, _user: CFTypeRef, _host: CFTypeRef) -> CFTypeRef {
    cf_preferences_copy_app_value(key, app)
}
pub(super) unsafe extern "C" fn cf_preferences_set_value(key: CFTypeRef, value: CFTypeRef, app: CFTypeRef, _user: CFTypeRef, _host: CFTypeRef) {
    cf_preferences_set_app_value(key, value, app);
}
pub(super) unsafe extern "C" fn cf_preferences_synchronize(app: CFTypeRef, _user: CFTypeRef, _host: CFTypeRef) -> u8 {
    cf_preferences_app_synchronize(app)
}
pub(super) unsafe extern "C" fn cf_preferences_get_app_boolean_value(key: CFTypeRef, app: CFTypeRef, exists: *mut u8) -> u8 {
    let v = unsafe { cf_preferences_copy_app_value(key, app) };
    if v.is_null() {
        if !exists.is_null() {
            unsafe { *exists = 0 };
        }
        return 0;
    }
    let tid = super::type_id(v);
    let (ok, yes) = if tid == super::TYPE_BOOLEAN as usize {
        (true, super::prim::bool_value(v))
    } else if tid == super::TYPE_NUMBER as usize {
        let mut n = 0i64;
        unsafe { super::number::cf_number_get_value(v, super::number::SINT64, &mut n as *mut i64 as *mut u8) };
        (true, n != 0)
    } else if let Some(s) = super::string::to_string(v) {
        let t = s.to_ascii_lowercase();
        let known = matches!(t.as_str(), "true" | "yes" | "1" | "false" | "no" | "0");
        (known, matches!(t.as_str(), "true" | "yes" | "1"))
    } else {
        (false, false)
    };
    release(v);
    if !exists.is_null() {
        unsafe { *exists = u8::from(ok) };
    }
    u8::from(yes)
}
pub(super) unsafe extern "C" fn cf_preferences_copy_key_list(app: CFTypeRef, _user: CFTypeRef, _host: CFTypeRef) -> CFTypeRef {
    let id = app_id(app);
    with_store(&id, |store| {
        let n = super::dict::cf_dictionary_get_count(store.dict);
        let mut keys = vec![std::ptr::null(); n as usize];
        super::dict::cf_dictionary_get_keys_and_values(store.dict, keys.as_mut_ptr(), std::ptr::null_mut());
        super::array::from_values(&keys)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_sync_and_reload() {
        let dir = std::env::temp_dir().join(format!("obuntu-cf-prefs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        set_prefs_dir_for_tests(Some(dir.clone()));
        let app = super::super::string::from_str("com.example.prefs");
        let key = super::super::string::from_str("volume");
        let mut n = 7i64;
        let val = unsafe { super::super::number::cf_number_create(std::ptr::null(), super::super::number::SINT64, &n as *const i64 as *const u8) };
        unsafe { cf_preferences_set_app_value(key, val, app) };
        let got = unsafe { cf_preferences_copy_app_value(key, app) };
        assert!(super::super::equal(got, val));
        assert_eq!(unsafe { cf_preferences_app_synchronize(app) }, 1);
        let file = std::fs::read(dir.join("com.example.prefs.plist")).unwrap();
        assert!(file.windows(6).any(|w| w == b"volume"));
        set_prefs_dir_for_tests(Some(dir.clone()));
        let got2 = unsafe { cf_preferences_copy_app_value(key, app) };
        assert!(super::super::equal(got2, val));
        super::super::release(got);
        super::super::release(got2);
        super::super::release(app);
        super::super::release(key);
        super::super::release(val);
        let _ = std::fs::remove_dir_all(&dir);
        set_prefs_dir_for_tests(None);
    }

    #[test]
    fn suite_preferences_fall_back_and_remove_cleanly() {
        let dir = std::env::temp_dir().join(format!("obuntu-cf-suite-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        set_prefs_dir_for_tests(Some(dir.clone()));
        let app = super::super::string::from_str("com.example.app");
        let suite = super::super::string::from_str("group.com.example.shared");
        let key = super::super::string::from_str("sharedEndpoint");
        let val = super::super::string::from_str("https://api.example.org");
        unsafe { cf_preferences_set_app_value(key, val, suite) };
        assert!(unsafe { cf_preferences_copy_app_value(key, app) }.is_null());
        unsafe { cf_preferences_add_suite(app, suite) };
        let got = unsafe { cf_preferences_copy_app_value(key, app) };
        assert!(super::super::equal(got, val));
        super::super::release(got);
        unsafe { cf_preferences_remove_suite(app, suite) };
        assert!(unsafe { cf_preferences_copy_app_value(key, app) }.is_null());
        super::super::release(app);
        super::super::release(suite);
        super::super::release(key);
        super::super::release(val);
        let _ = std::fs::remove_dir_all(&dir);
        set_prefs_dir_for_tests(None);
    }
}
