//! `NSUserDefaults` and Core Foundation's preferences: an app's settings, kept in the same files
//! as on macOS (`~/Library/Preferences/<app>.plist`), so they are there the next time.
//!
//! Each file is a domain, read once and again whenever another process of the app changed it.
//! What is set is written shortly after, together, and when the app ends.

use crate::extras::raise;
use crate::support::*;
use obuntu_macho::PlistValue as V;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Condvar, Mutex, MutexGuard, Once};
use std::time::{Duration, Instant, SystemTime};

const GLOBAL: &str = "NSGlobalDomain";
const ARGUMENTS: &str = "NSArgumentDomain";
const REGISTERED: &str = "NSRegistrationDomain";
const CHANGED: &str = "NSUserDefaultsDidChangeNotification";

/// What there is in a file, and which of it was changed here since it was written.
#[derive(Default)]
struct Domain {
    values: BTreeMap<String, Held>,
    changed: BTreeSet<String>,
    seen: Option<(SystemTime, u64)>,
    looked: Option<Instant>,
}
#[derive(Default)]
struct Store {
    files: HashMap<String, Domain>,
    /// Domains that last as long as the app runs.
    passing: HashMap<String, BTreeMap<String, Held>>,
}
static STORE: Mutex<Option<Store>> = Mutex::new(None);
static WRITE: Condvar = Condvar::new();

struct Guard(MutexGuard<'static, Option<Store>>);
impl std::ops::Deref for Guard {
    type Target = Store;
    fn deref(&self) -> &Store {
        self.0.as_ref().unwrap()
    }
}
impl std::ops::DerefMut for Guard {
    fn deref_mut(&mut self) -> &mut Store {
        self.0.as_mut().unwrap()
    }
}
fn store() -> Guard {
    let mut g = STORE.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        *g = Some(Store::default());
        let own = arguments();
        g.as_mut().unwrap().passing.insert(ARGUMENTS.into(), own);
    }
    Guard(g)
}
/// `-Key value` pairs an app was started with set its settings for that time.
fn arguments() -> BTreeMap<String, Held> {
    let all = crate::system::guest_process_args();
    let mut found = BTreeMap::new();
    let mut i = 1;
    while i + 1 < all.len() {
        match all[i].strip_prefix('-').filter(|k| !k.is_empty() && !k.starts_with('-')) {
            Some(k) if !all[i + 1].starts_with('-') || all[i + 1].parse::<f64>().is_ok() => {
                found.insert(k.to_owned(), Held::new(text(&all[i + 1])));
                i += 2;
            }
            _ => i += 1,
        }
    }
    found
}
/// The name an app's own settings go by.
pub(crate) fn own_name() -> String {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        let id = string(send(send(class("NSBundle"), "mainBundle", &[]), "bundleIdentifier", &[]));
        id.filter(|i| !i.is_empty()).or_else(|| string(send(send(class("NSProcessInfo"), "processInfo", &[]), "processName", &[]))).unwrap_or_else(|| "app".into())
    })
    .clone()
}
/// The file of a domain. There is none unless an app is running: nothing of a test's is kept.
fn file_of(domain: &str) -> Option<PathBuf> {
    #[cfg(test)]
    if domain.starts_with("test.disk") {
        return Some(std::env::temp_dir().join(format!("obuntu-mac-{}-{domain}.plist", std::process::id())));
    }
    if crate::system::guest_process_args().is_empty() {
        return None;
    }
    let name = match domain {
        GLOBAL | "kCFPreferencesAnyApplication" | "Apple Global Domain" => ".GlobalPreferences",
        d if d.contains('/') => return Some(PathBuf::from(format!("{}.plist", d.trim_end_matches(".plist")))),
        d => d,
    };
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty())?;
    Some(PathBuf::from(home).join("Library/Preferences").join(format!("{name}.plist")))
}
fn stamp(p: &std::path::Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}
fn read(p: &std::path::Path) -> BTreeMap<String, V> {
    match std::fs::read(p).ok().and_then(|b| obuntu_macho::plist::parse_plist(&b).ok()) {
        Some(V::Dict(d)) => d,
        _ => BTreeMap::new(),
    }
}
impl Store {
    /// A domain as it is now. What was changed here and is not yet written stays.
    fn domain(&mut self, name: &str) -> &mut Domain {
        let d = self.files.entry(name.to_owned()).or_default();
        const OFTEN: Duration = Duration::from_millis(200);
        if d.looked.is_none_or(|t| t.elapsed() > OFTEN) {
            d.looked = Some(Instant::now());
            if let Some(p) = file_of(name) {
                let now = stamp(&p);
                if now != d.seen {
                    d.seen = now;
                    let mut fresh: BTreeMap<String, Held> = read(&p).iter().map(|(k, v)| (k.clone(), Held::new(objc_autorelease(crate::collections::plist_value_to_objc(v))))).collect();
                    for k in &d.changed {
                        match d.values.get(k) {
                            Some(v) => drop(fresh.insert(k.clone(), v.clone())),
                            None => drop(fresh.remove(k)),
                        }
                    }
                    d.values = fresh;
                }
            }
        }
        d
    }
    fn get(&mut self, domain: &str, key: &str) -> Option<Held> {
        match self.passing.get(domain) {
            Some(p) => p.get(key).cloned(),
            None => self.domain(domain).values.get(key).cloned(),
        }
    }
    /// Gives back what was there, to be let go of outside.
    fn set(&mut self, domain: &str, key: &str, v: Option<Held>) -> Option<Held> {
        if let Some(p) = self.passing.get_mut(domain) {
            return match v {
                Some(v) => p.insert(key.to_owned(), v),
                None => p.remove(key),
            };
        }
        let d = self.domain(domain);
        let old = match v {
            Some(v) => d.values.insert(key.to_owned(), v),
            None => d.values.remove(key),
        };
        d.changed.insert(key.to_owned());
        old
    }
}
/// Writes what was changed, over what others may have changed in the meantime.
fn flush(only: Option<&str>) -> bool {
    let work: Vec<(PathBuf, String, Vec<(String, Option<Held>)>)> = {
        let mut g = store();
        g.files
            .iter_mut()
            .filter(|(n, d)| !d.changed.is_empty() && only.is_none_or(|o| o == n.as_str()))
            .filter_map(|(n, d)| {
                let p = file_of(n)?;
                let all = std::mem::take(&mut d.changed).into_iter().map(|k| (k.clone(), d.values.get(&k).cloned())).collect();
                Some((p, n.clone(), all))
            })
            .collect()
    };
    let mut fine = true;
    for (path, name, all) in work {
        let write = || -> std::io::Result<()> {
            let folder = path.parent().ok_or(std::io::ErrorKind::NotFound)?;
            std::fs::create_dir_all(folder)?;
            // One process at a time, so that none undoes what another did.
            let lock = std::fs::File::create(folder.join(format!(".{name}.lock").replace('/', "_")))?;
            lock.lock()?;
            let mut d = read(&path);
            pooled(|| {
                for (k, v) in &all {
                    match v.as_ref().and_then(|v| crate::property_list::value_of(v.get()).ok()) {
                        Some(v) => drop(d.insert(k.clone(), v)),
                        None => drop(d.remove(k)),
                    }
                }
            });
            let beside = path.with_extension(format!("plist.{}", std::process::id()));
            std::fs::write(&beside, obuntu_macho::plist::write_binary(&V::Dict(d)))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&beside, std::fs::Permissions::from_mode(0o600))?;
            }
            std::fs::rename(&beside, &path)
        };
        let done = write();
        let mut g = store();
        if let Some(d) = g.files.get_mut(&name) {
            match &done {
                // It is as it was left, unless someone else was quicker: then it is read again.
                Ok(()) if d.changed.is_empty() => d.seen = None,
                Ok(()) => {}
                Err(_) => d.changed.extend(all.iter().map(|a| a.0.clone())),
            }
            d.looked = None;
        }
        drop(g);
        if let Err(e) = done {
            fine = false;
            static ONCE: Once = Once::new();
            ONCE.call_once(|| eprintln!("[obuntu-mac-aot] settings cannot be saved in {}: {e}", path.display()));
        }
    }
    fine
}
extern "C" fn at_end() {
    flush(None);
}
/// Has what was changed written soon.
fn write_soon() {
    static WRITER: Once = Once::new();
    if crate::system::guest_process_args().is_empty() {
        return;
    }
    WRITER.call_once(|| {
        unsafe extern "C" {
            fn atexit(f: extern "C" fn()) -> i32;
        }
        // SAFETY: a function that stays.
        unsafe { atexit(at_end) };
        let _ = obuntu_abi_darwin::gs_tls::spawn_named("settings", || loop {
            {
                let g = store();
                let waits = !g.files.values().any(|d| !d.changed.is_empty());
                if waits {
                    drop(WRITE.wait(g.0).unwrap_or_else(|e| e.into_inner()));
                }
            }
            std::thread::sleep(Duration::from_millis(300));
            if !flush(None) {
                std::thread::sleep(Duration::from_secs(5));
            }
        });
    });
    WRITE.notify_one();
}

// ---------------------------------------------------------------- What the system says

type Said = fn() -> Id;
static SYSTEM: Mutex<Vec<(&str, Said)>> = Mutex::new(Vec::new());
/// Has a setting of the whole system be what the desktop says, unless a file says it.
pub fn set_system(key: &'static str, f: Said) {
    SYSTEM.lock().unwrap_or_else(|e| e.into_inner()).push((key, f));
}
fn languages() -> Id {
    send(class("NSLocale"), "preferredLanguages", &[])
}
fn locale() -> Id {
    send(send(class("NSLocale"), "currentLocale", &[]), "localeIdentifier", &[])
}
fn system(key: &str) -> Id {
    let f = SYSTEM.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|s| s.0 == key).map(|s| s.1);
    f.map_or(NIL, |f| f())
}
fn lookup(domains: &[String], key: &str) -> Id {
    for d in domains {
        let found = store().get(d, key);
        if let Some(v) = found {
            return objc_autorelease(objc_retain(v.get()));
        }
        if d == GLOBAL {
            let v = system(key);
            if !v.is_null() {
                return v;
            }
        }
    }
    NIL
}

// ---------------------------------------------------------------- NSUserDefaults

#[derive(Default)]
struct Defaults {
    /// The one that is written to; the app's own if empty.
    suite: String,
    more: Vec<String>,
}
fn main_domain(o: Id) -> String {
    let s = with::<Defaults, _>(o, |d| d.suite.clone());
    if s.is_empty() { own_name() } else { s }
}
fn domains(o: Id) -> Vec<String> {
    let more = with::<Defaults, _>(o, |d| d.more.clone());
    [vec![ARGUMENTS.into(), main_domain(o)], more, vec![GLOBAL.into(), REGISTERED.into()]].concat()
}
extern "C-unwind" fn standard(_: Id, _: Sel) -> Id {
    static ONE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *ONE.get_or_init(|| obuntu_abi_objc::runtime::pin_objc_immortal(objc_retain(make(class("NSUserDefaults"), Defaults::default()))) as usize) as Id
}
extern "C-unwind" fn init_suite(o: Id, _: Sel, name: Id) -> Id {
    let n = string(name).unwrap_or_default();
    // Nobody writes to everyone's settings this way.
    if n == GLOBAL {
        return NIL;
    }
    with::<Defaults, _>(o, |d| d.suite = n);
    o
}
extern "C-unwind" fn init_plain(o: Id, _: Sel) -> Id {
    with::<Defaults, _>(o, |_| ());
    o
}
extern "C-unwind" fn init_user(o: Id, _: Sel, _: Id) -> Id {
    o
}
extern "C-unwind" fn get(o: Id, _: Sel, key: Id) -> Id {
    string(key).map_or(NIL, |k| lookup(&domains(o), &k))
}
extern "C-unwind" fn set(o: Id, _: Sel, v: Id, key: Id) {
    let Some(k) = string(key) else { return };
    if !v.is_null() {
        if let Err(what) = crate::property_list::value_of(v) {
            return raise("NSInvalidArgumentException", &format!("Attempt to insert non-property list object ({what}) for key {k}"));
        }
    }
    crate::kvc::will(o, &k, 1, NIL);
    // What is kept does not change when the app changes what it gave.
    let v = (!v.is_null()).then(|| Held::new(if is_a(v, "NSString") || is_a(v, "NSArray") || is_a(v, "NSDictionary") || is_a(v, "NSData") { objc_autorelease(send(v, "copy", &[])) } else { v }));
    let old = store().set(&main_domain(o), &k, v);
    write_soon();
    crate::kvc::did(o, &k, 1, NIL);
    drop(old);
    notify(CHANGED, o, NIL);
}
extern "C-unwind" fn remove(o: Id, s: Sel, key: Id) {
    set(o, s, NIL, key);
}
fn number(o: Id, v: Id, key: Id) {
    set(o, std::ptr::null(), v, key);
}
extern "C-unwind" fn set_whole(o: Id, _: Sel, v: i64, key: Id) {
    number(o, send(class("NSNumber"), "numberWithInteger:", &[v as usize]), key);
}
extern "C-unwind" fn set_truth(o: Id, _: Sel, v: bool, key: Id) {
    number(o, send(class("NSNumber"), "numberWithBool:", &[v as usize]), key);
}
extern "C-unwind" fn set_double(o: Id, _: Sel, v: f64, key: Id) {
    number(o, objc_autorelease(crate::collections::nsnumber_double(v)), key);
}
extern "C-unwind" fn set_float(o: Id, _: Sel, v: f32, key: Id) {
    number(o, objc_autorelease(crate::collections::nsnumber_double(v as f64)), key);
}
extern "C-unwind" fn set_url(o: Id, s: Sel, url: Id, key: Id) {
    let v = if url.is_null() {
        NIL
    } else if asks(url, "isFileURL", &[]) {
        send(send(url, "path", &[]), "stringByAbbreviatingWithTildeInPath", &[])
    } else {
        send(class("NSKeyedArchiver"), "archivedDataWithRootObject:", &[url as usize])
    };
    set(o, s, v, key);
}
extern "C-unwind" fn url_for(o: Id, s: Sel, key: Id) -> Id {
    let v = get(o, s, key);
    if is_a(v, "NSString") {
        let p = send(v, "stringByExpandingTildeInPath", &[]);
        return send(class("NSURL"), "fileURLWithPath:", &[p as usize]);
    }
    if is_a(v, "NSData") {
        return send(class("NSKeyedUnarchiver"), "unarchiveObjectWithData:", &[v as usize]);
    }
    if is_a(v, "NSURL") { v } else { NIL }
}
fn of_class(o: Id, key: Id, c: &str) -> Id {
    let v = get(o, std::ptr::null(), key);
    if is_a(v, c) { v } else { NIL }
}
extern "C-unwind" fn text_for(o: Id, s: Sel, key: Id) -> Id {
    let v = get(o, s, key);
    if is_a(v, "NSNumber") { send(v, "stringValue", &[]) } else if is_a(v, "NSString") { v } else { NIL }
}
extern "C-unwind" fn list_for(o: Id, _: Sel, key: Id) -> Id {
    of_class(o, key, "NSArray")
}
extern "C-unwind" fn texts_for(o: Id, _: Sel, key: Id) -> Id {
    let v = of_class(o, key, "NSArray");
    if list(v).into_iter().all(|i| is_a(i, "NSString")) { v } else { NIL }
}
extern "C-unwind" fn dictionary_for(o: Id, _: Sel, key: Id) -> Id {
    of_class(o, key, "NSDictionary")
}
extern "C-unwind" fn data_for(o: Id, _: Sel, key: Id) -> Id {
    of_class(o, key, "NSData")
}
extern "C-unwind" fn whole_for(o: Id, s: Sel, key: Id) -> i64 {
    let v = get(o, s, key);
    if is_a(v, "NSNumber") || is_a(v, "NSString") { send(v, "integerValue", &[]) as i64 } else { 0 }
}
extern "C-unwind" fn truth_for(o: Id, s: Sel, key: Id) -> bool {
    let v = get(o, s, key);
    (is_a(v, "NSNumber") || is_a(v, "NSString")) && asks(v, "boolValue", &[])
}
pub extern "C-unwind" fn double_for(o: Id, s: Sel, key: Id) -> f64 {
    let v = get(o, s, key);
    if is_a(v, "NSNumber") || is_a(v, "NSString") { asks_real(v, "doubleValue") } else { 0.0 }
}
pub extern "C-unwind" fn float_for(o: Id, s: Sel, key: Id) -> f32 {
    double_for(o, s, key) as f32
}
extern "C-unwind" fn register_defaults(_: Id, _: Sel, all: Id) {
    let pairs: Vec<(String, Held)> = list(send(all, "allKeys", &[])).into_iter().filter_map(|k| Some((string(k)?, Held::new(send(all, "objectForKey:", &[k as usize]))))).collect();
    let old: Vec<Option<Held>> = {
        let mut g = store();
        let to = g.passing.entry(REGISTERED.into()).or_default();
        pairs.into_iter().map(|(k, v)| to.insert(k, v)).collect()
    };
    drop(old);
}
extern "C-unwind" fn everything(o: Id, _: Sel) -> Id {
    let d = send(class("NSMutableDictionary"), "dictionary", &[]);
    for name in domains(o).iter().rev() {
        put_all(d, name);
        if name == GLOBAL {
            let keys: Vec<&str> = SYSTEM.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|s| s.0).collect();
            for k in keys {
                let v = system(k);
                if !v.is_null() {
                    send(d, "setObject:forKey:", &[v as usize, text(k) as usize]);
                }
            }
        }
    }
    d
}
fn put_all(d: Id, name: &str) -> usize {
    let all: Vec<(String, Held)> = {
        let mut g = store();
        let from = if g.passing.contains_key(name) { &g.passing[name] } else { &g.domain(name).values };
        from.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    };
    for (k, v) in &all {
        send(d, "setObject:forKey:", &[v.get() as usize, text(k) as usize]);
    }
    all.len()
}
extern "C-unwind" fn domain_named(_: Id, _: Sel, name: Id) -> Id {
    let d = send(class("NSMutableDictionary"), "dictionary", &[]);
    if put_all(d, &string(name).unwrap_or_default()) == 0 { NIL } else { d }
}
fn replace_domain(o: Id, name: Id, with: Id) {
    let n = string(name).unwrap_or_default();
    let new: Vec<(String, Held)> = list(send(with, "allKeys", &[])).into_iter().filter_map(|k| Some((string(k)?, Held::new(send(with, "objectForKey:", &[k as usize]))))).collect();
    let mut old = Vec::new();
    {
        let mut g = store();
        let had: Vec<String> = if g.passing.contains_key(&n) { g.passing[&n].keys().cloned().collect() } else { g.domain(&n).values.keys().cloned().collect() };
        for k in had {
            old.push(g.set(&n, &k, None));
        }
        for (k, v) in new {
            old.push(g.set(&n, &k, Some(v)));
        }
    }
    drop(old);
    write_soon();
    notify(CHANGED, o, NIL);
}
extern "C-unwind" fn set_domain(o: Id, _: Sel, all: Id, name: Id) {
    replace_domain(o, name, all);
}
extern "C-unwind" fn remove_domain(o: Id, _: Sel, name: Id) {
    replace_domain(o, name, NIL);
}
extern "C-unwind" fn set_passing(_: Id, _: Sel, all: Id, name: Id) {
    let new = list(send(all, "allKeys", &[])).into_iter().filter_map(|k| Some((string(k)?, Held::new(send(all, "objectForKey:", &[k as usize]))))).collect();
    let old = store().passing.insert(string(name).unwrap_or_default(), new);
    drop(old);
}
extern "C-unwind" fn remove_passing(_: Id, _: Sel, name: Id) {
    let old = store().passing.remove(&string(name).unwrap_or_default());
    drop(old);
}
extern "C-unwind" fn passing_names(_: Id, _: Sel) -> Id {
    let names: Vec<String> = store().passing.keys().cloned().collect();
    array(names.iter().map(|n| text(n)).collect())
}
extern "C-unwind" fn lasting_names(_: Id, _: Sel) -> Id {
    let folder = file_of("x").and_then(|p| p.parent().map(PathBuf::from));
    let names = folder.and_then(|f| std::fs::read_dir(f).ok()).into_iter().flatten().flatten().filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".plist").map(String::from));
    array(names.map(|n| text(if n == ".GlobalPreferences" { GLOBAL } else { &n })).collect())
}
extern "C-unwind" fn add_suite(o: Id, _: Sel, name: Id) {
    if let Some(n) = string(name) {
        with::<Defaults, _>(o, |d| if !d.more.contains(&n) { d.more.push(n) });
    }
}
extern "C-unwind" fn remove_suite(o: Id, _: Sel, name: Id) {
    let n = string(name).unwrap_or_default();
    with::<Defaults, _>(o, |d| d.more.retain(|m| *m != n));
}
extern "C-unwind" fn synchronize(_: Id, _: Sel) -> bool {
    flush(None)
}
extern "C-unwind" fn forced(_: Id, _: Sel, _: Id) -> bool {
    false
}
extern "C-unwind" fn reset(_: Id, _: Sel) {
    flush(None);
}

pub(crate) fn register() {
    let c = define::<Defaults>("NSUserDefaults", "NSObject");
    class_methods(c, &[("standardUserDefaults", standard as P), ("resetStandardUserDefaults", reset as P)]);
    methods(c, &[
        ("init", init_plain as P),
        ("initWithSuiteName:", init_suite as P),
        ("initWithUser:", init_user as P),
        ("objectForKey:", get as P),
        ("valueForKey:", get as P),
        ("setObject:forKey:", set as P),
        ("setValue:forKey:", set as P),
        ("removeObjectForKey:", remove as P),
        ("stringForKey:", text_for as P),
        ("arrayForKey:", list_for as P),
        ("stringArrayForKey:", texts_for as P),
        ("dictionaryForKey:", dictionary_for as P),
        ("dataForKey:", data_for as P),
        ("integerForKey:", whole_for as P),
        ("boolForKey:", truth_for as P),
        ("doubleForKey:", double_for as P),
        ("floatForKey:", float_for as P),
        ("URLForKey:", url_for as P),
        ("setInteger:forKey:", set_whole as P),
        ("setBool:forKey:", set_truth as P),
        ("setDouble:forKey:", set_double as P),
        ("setFloat:forKey:", set_float as P),
        ("setURL:forKey:", set_url as P),
        ("registerDefaults:", register_defaults as P),
        ("dictionaryRepresentation", everything as P),
        ("persistentDomainForName:", domain_named as P),
        ("volatileDomainForName:", domain_named as P),
        ("setPersistentDomain:forName:", set_domain as P),
        ("removePersistentDomainForName:", remove_domain as P),
        ("setVolatileDomain:forName:", set_passing as P),
        ("removeVolatileDomainForName:", remove_passing as P),
        ("volatileDomainNames", passing_names as P),
        ("persistentDomainNames", lasting_names as P),
        ("addSuiteNamed:", add_suite as P),
        ("removeSuiteNamed:", remove_suite as P),
        ("synchronize", synchronize as P),
        ("objectIsForcedForKey:", forced as P),
        ("objectIsForcedForKey:inDomain:", forced as P),
    ]);
    set_system("AppleLanguages", languages);
    set_system("AppleLocale", locale);
}

// ---------------------------------------------------------------- Core Foundation's

fn app(of: Id) -> String {
    match string(of).as_deref() {
        None | Some("kCFPreferencesCurrentApplication") => own_name(),
        Some("kCFPreferencesAnyApplication") => GLOBAL.into(),
        Some(n) => n.to_owned(),
    }
}
fn given(o: Id) -> Id {
    if o.is_null() { o } else { objc_retain(o) }
}
extern "C-unwind" fn cf_get(key: Id, of: Id) -> Id {
    let k = string(key).unwrap_or_default();
    pooled(|| given(lookup(&[ARGUMENTS.into(), app(of), GLOBAL.into(), REGISTERED.into()], &k)))
}
extern "C-unwind" fn cf_get_one(key: Id, of: Id, _user: Id, _host: Id) -> Id {
    let k = string(key).unwrap_or_default();
    pooled(|| given(lookup(&[app(of)], &k)))
}
extern "C-unwind" fn cf_set(key: Id, v: Id, of: Id) {
    let k = string(key).unwrap_or_default();
    if !v.is_null() && crate::property_list::value_of(v).is_err() {
        return;
    }
    let old = store().set(&app(of), &k, (!v.is_null()).then(|| Held::new(v)));
    drop(old);
    write_soon();
}
extern "C-unwind" fn cf_set_one(key: Id, v: Id, of: Id, _user: Id, _host: Id) {
    cf_set(key, v, of);
}
extern "C-unwind" fn cf_truth(key: Id, of: Id, valid: *mut bool) -> bool {
    pooled(|| {
        let v = objc_autorelease_or(cf_get(key, of));
        let said = string(v).map(|s| s.to_lowercase());
        let r = match said.as_deref() {
            Some("yes" | "true" | "1") => Some(true),
            Some("no" | "false" | "0") => Some(false),
            _ if is_a(v, "NSNumber") => Some(asks(v, "boolValue", &[])),
            _ => None,
        };
        if !valid.is_null() {
            // SAFETY: a place of the caller's.
            unsafe { *valid = r.is_some() };
        }
        r.unwrap_or(false)
    })
}
fn objc_autorelease_or(o: Id) -> Id {
    if o.is_null() { o } else { objc_autorelease(o) }
}
extern "C-unwind" fn cf_whole(key: Id, of: Id, valid: *mut bool) -> i64 {
    pooled(|| {
        let v = objc_autorelease_or(cf_get(key, of));
        let r = if is_a(v, "NSNumber") { Some(send(v, "longLongValue", &[]) as i64) } else { string(v).and_then(|s| s.trim().parse().ok()) };
        if !valid.is_null() {
            // SAFETY: a place of the caller's.
            unsafe { *valid = r.is_some() };
        }
        r.unwrap_or(0)
    })
}
extern "C-unwind" fn cf_sync(_of: Id) -> bool {
    flush(None)
}
extern "C-unwind" fn cf_sync_one(_of: Id, _user: Id, _host: Id) -> bool {
    flush(None)
}
extern "C-unwind" fn cf_keys(of: Id, _user: Id, _host: Id) -> Id {
    let keys: Vec<String> = store().domain(&app(of)).values.keys().cloned().collect();
    if keys.is_empty() { NIL } else { pooled(|| given(array(keys.iter().map(|k| text(k)).collect()))) }
}
extern "C-unwind" fn cf_many(keys: Id, of: Id, _user: Id, _host: Id) -> Id {
    pooled(|| {
        let d = send(class("NSMutableDictionary"), "dictionary", &[]);
        let name = app(of);
        if keys.is_null() {
            put_all(d, &name);
        } else {
            for k in list(keys) {
                let v = lookup(std::slice::from_ref(&name), &string(k).unwrap_or_default());
                if !v.is_null() {
                    send(d, "setObject:forKey:", &[v as usize, k as usize]);
                }
            }
        }
        given(d)
    })
}
extern "C-unwind" fn cf_set_many(new: Id, gone: Id, of: Id, _user: Id, _host: Id) {
    for k in list(send(new, "allKeys", &[])) {
        cf_set(k, send(new, "objectForKey:", &[k as usize]), of);
    }
    list(gone).into_iter().for_each(|k| cf_set(k, NIL, of));
}
extern "C-unwind" fn cf_forced(_key: Id, _of: Id) -> bool {
    false
}
extern "C-unwind" fn cf_add_suite(_of: Id, name: Id) {
    add_suite(standard(NIL, std::ptr::null()), std::ptr::null(), name);
}
extern "C-unwind" fn cf_remove_suite(_of: Id, name: Id) {
    remove_suite(standard(NIL, std::ptr::null()), std::ptr::null(), name);
}

pub fn symbols(syms: &mut HashMap<&'static str, usize>) {
    let all: [(&'static str, P); 14] = [
        ("_CFPreferencesCopyAppValue", cf_get as P),
        ("_CFPreferencesCopyValue", cf_get_one as P),
        ("_CFPreferencesSetAppValue", cf_set as P),
        ("_CFPreferencesSetValue", cf_set_one as P),
        ("_CFPreferencesGetAppBooleanValue", cf_truth as P),
        ("_CFPreferencesGetAppIntegerValue", cf_whole as P),
        ("_CFPreferencesAppSynchronize", cf_sync as P),
        ("_CFPreferencesSynchronize", cf_sync_one as P),
        ("_CFPreferencesCopyKeyList", cf_keys as P),
        ("_CFPreferencesCopyMultiple", cf_many as P),
        ("_CFPreferencesSetMultiple", cf_set_many as P),
        ("_CFPreferencesAppValueIsForced", cf_forced as P),
        ("_CFPreferencesAddSuitePreferencesToApp", cf_add_suite as P),
        ("_CFPreferencesRemoveSuitePreferencesFromApp", cf_remove_suite as P),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_on_disk_and_seen_when_others_change_them() {
        crate::init_foundation_classes();
        let new = || objc_autorelease(send(send(class("NSUserDefaults"), "alloc", &[]), "initWithSuiteName:", &[text("test.disk.a") as usize]));
        let d = new();
        let (name, count) = (text("name"), text("count"));
        send(d, "setObject:forKey:", &[text("grüße") as usize, name as usize]);
        send(d, "setInteger:forKey:", &[7, count as usize]);
        assert!(flush(Some("test.disk.a")));
        let file = file_of("test.disk.a").unwrap();
        let mut there = read(&file);
        assert_eq!(there.get("name"), Some(&V::String("grüße".into())));
        // Another process changes one and removes the other; one that is changed here stays so.
        there.insert("count".into(), V::Integer(9));
        there.remove("name");
        there.insert("more".into(), V::Real(1.5));
        std::fs::write(&file, obuntu_macho::plist::write_binary(&V::Dict(there))).unwrap();
        send(d, "setBool:forKey:", &[1, text("own") as usize]);
        store().files.get_mut("test.disk.a").unwrap().looked = None;
        assert_eq!(send(new(), "integerForKey:", &[count as usize]) as usize, 9);
        assert!(send(d, "stringForKey:", &[name as usize]).is_null());
        assert!(asks(d, "boolForKey:", &[text("own") as usize]));
        assert!(flush(Some("test.disk.a")));
        assert_eq!(read(&file).keys().cloned().collect::<Vec<_>>(), ["count", "more", "own"]);
        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_file(file.with_file_name(".test.disk.a.lock"));
        // What is only usual gives way to what is set, whoever sets it.
        let usual = send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[text("~/Downloads") as usize, text("test.folder") as usize]);
        send(d, "registerDefaults:", &[usual as usize]);
        assert_eq!(string(send(d, "stringForKey:", &[text("test.folder") as usize])).unwrap(), "~/Downloads");
        send(d, "setObject:forKey:", &[text("/else") as usize, text("test.folder") as usize]);
        assert_eq!(string(send(d, "stringForKey:", &[text("test.folder") as usize])).unwrap(), "/else");
        store().files.get_mut("test.disk.a").unwrap().changed.clear();
    }
}
