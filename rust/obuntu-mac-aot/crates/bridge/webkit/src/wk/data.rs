//! `WKWebsiteDataStore` and `WKWebsiteDataRecord`.
//!
//! A store is a browser identity: the default store is the app's own profile, a store for an
//! identifier is a profile of its own, and a non-persistent store is a private user context
//! of the app's browser that is never written to disk. Cookies are listed and removed through
//! BiDi. The browser offers no way to remove its other storage while it runs, so that is
//! emptied for the pages that are open and deleted from the profile before the browser next
//! starts (at once if it is not running).

use super::browser::{self, Session};
use super::driver::json::Json;
use super::{call_block, keep_block, post_main, Obj};
use crate::objc::*;
use obuntu_abi_foundation::collections::nsarray_from_vec;
use obuntu_abi_foundation::payload::{alloc_with_payload, define_class, get_class, payload_ref, pin_immortal};
use obuntu_abi_foundation::url_date::nsdate_to_unix_secs;
use obuntu_abi_objc::runtime::objc_release;
use crate::jsobjc::convert::{array_items, constant_string};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

const COOKIES: &str = "WKWebsiteDataTypeCookies";
/// Stored per site under `storage/default/<origin>` in the profile.
const SITE_STORAGE: [&str; 5] = [
    "WKWebsiteDataTypeLocalStorage", "WKWebsiteDataTypeIndexedDBDatabases", "WKWebsiteDataTypeServiceWorkerRegistrations",
    "WKWebsiteDataTypeFileSystem", "WKWebsiteDataTypeFetchCache",
];
const CACHES: [&str; 2] = ["WKWebsiteDataTypeDiskCache", "WKWebsiteDataTypeMemoryCache"];
const SESSION_STORAGE: &str = "WKWebsiteDataTypeSessionStorage";

fn all_types() -> impl Iterator<Item = &'static str> {
    [COOKIES, SESSION_STORAGE].into_iter().chain(SITE_STORAGE).chain(CACHES)
}

enum Kind {
    Default,
    Identified(String),
    Private(Mutex<Option<String>>),
}

pub struct Store {
    kind: Kind,
}

pub fn bundle_id() -> String {
    let id = text(send(send(cls("NSBundle"), "mainBundle", &[]), "bundleIdentifier", &[]));
    if !id.is_empty() {
        return id;
    }
    std::env::args().next().and_then(|a| Some(Path::new(&a).file_name()?.to_string_lossy().into_owned())).unwrap_or_default()
}

impl Store {
    pub fn default_store() -> Arc<Store> {
        static S: OnceLock<Arc<Store>> = OnceLock::new();
        S.get_or_init(|| Arc::new(Store { kind: Kind::Default })).clone()
    }

    fn profile(&self) -> PathBuf {
        let dir = browser::profiles_dir(&bundle_id());
        match &self.kind {
            Kind::Identified(id) => dir.join(format!("web-profile-{id}")),
            _ => dir.join("web-profile"),
        }
    }

    /// The browser behind this store and, for a private store, its user context.
    pub fn session(&self) -> Result<(Arc<Session>, Option<String>), String> {
        let s = browser::session_for(&self.profile(), true)?;
        let Kind::Private(context) = &self.kind else { return Ok((s, None)) };
        s.keep();
        let mut c = context.lock().unwrap_or_else(|e| e.into_inner());
        let known = s.bidi.call("browser.getUserContexts", Json::obj())?;
        let exists = |id: &str| known.at("userContexts").as_array().is_some_and(|a| a.iter().any(|u| u.str_of("userContext") == id));
        if !c.as_deref().is_some_and(exists) {
            *c = Some(s.bidi.call("browser.createUserContext", Json::obj())?.str_of("userContext"));
        }
        Ok((s, c.clone()))
    }
}

pub fn store_of(o: Id) -> Arc<Store> {
    unsafe { payload_ref::<Arc<Store>>(o) }.cloned().unwrap_or_else(Store::default_store)
}

fn partition(user_context: &Option<String>) -> Json {
    Json::obj().with("type", "storageKey").with("userContext", user_context.as_deref().unwrap_or("default"))
}

fn site(cookie_domain: &str) -> String {
    cookie_domain.trim_start_matches('.').to_owned()
}

/// Host of a storage directory such as `https+++example.com+8080^userContextId=2`.
fn storage_host(dir: &str) -> Option<String> {
    let rest = dir.split('^').next()?.split_once("+++")?.1;
    Some(rest.split('+').next()?.to_owned())
}

impl Store {
    fn storage_dirs(&self) -> Vec<(String, String)> {
        let entries = std::fs::read_dir(self.profile().join("storage/default")).into_iter().flatten().flatten();
        entries.filter_map(|e| e.file_name().into_string().ok()).filter_map(|n| Some((storage_host(&n)?, n))).collect()
    }

    /// Sites with data of the wanted types.
    fn records(&self, types: &[String]) -> Result<Vec<(String, Vec<&'static str>)>, String> {
        let wants = |t: &str| types.iter().any(|w| w == t);
        let mut sites: BTreeMap<String, Vec<&'static str>> = BTreeMap::new();
        if wants(COOKIES) {
            let (s, uc) = self.session()?;
            let all = s.bidi.call("storage.getCookies", Json::obj().with("partition", partition(&uc)))?;
            for c in all.at("cookies").as_array().into_iter().flatten() {
                let e = sites.entry(site(&c.str_of("domain"))).or_default();
                if e.is_empty() {
                    e.push(COOKIES);
                }
            }
        }
        // Which kinds of storage a site uses is not visible from outside; report local storage.
        if !matches!(self.kind, Kind::Private(_)) && SITE_STORAGE.iter().any(|t| wants(t)) {
            for (host, _) in self.storage_dirs() {
                let e = sites.entry(host).or_default();
                if e.last() != Some(&SITE_STORAGE[0]) {
                    e.push(SITE_STORAGE[0]);
                }
            }
        }
        Ok(sites.into_iter().collect())
    }

    /// Removes data of some sites, or of all of them.
    fn remove(&self, types: &[String], sites: Option<&[String]>, since: f64) -> Result<(), String> {
        let wants = |list: &[&str]| types.iter().any(|w| list.contains(&w.as_str()));
        let chosen = |host: &str| sites.is_none_or(|s| s.iter().any(|x| host == x || host.ends_with(&format!(".{x}"))));
        if wants(&[COOKIES]) {
            let (s, uc) = self.session()?;
            let all = s.bidi.call("storage.getCookies", Json::obj().with("partition", partition(&uc)))?;
            let mut domains: Vec<String> = all.at("cookies").as_array().into_iter().flatten().map(|c| c.str_of("domain")).collect();
            domains.sort();
            domains.dedup();
            for d in domains.iter().filter(|d| chosen(&site(d))) {
                let p = Json::obj().with("filter", Json::obj().with("domain", d)).with("partition", partition(&uc));
                s.bidi.call("storage.deleteCookies", p)?;
            }
        }
        if wants(&SITE_STORAGE) || wants(&[SESSION_STORAGE]) {
            super::view::clear_open_pages(self, &chosen, wants(&SITE_STORAGE), wants(&[SESSION_STORAGE]));
        }
        if matches!(self.kind, Kind::Private(_)) {
            return Ok(());
        }
        let profile = self.profile();
        let recent = |rel: &str| {
            let t = std::fs::metadata(profile.join(rel)).and_then(|m| m.modified()).ok();
            t.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).is_none_or(|t| t.as_secs_f64() >= since)
        };
        let mut paths: Vec<String> = Vec::new();
        if wants(&SITE_STORAGE) {
            paths.extend(self.storage_dirs().into_iter().filter(|(h, _)| chosen(h)).map(|(_, d)| format!("storage/default/{d}")));
        }
        if wants(&CACHES) && sites.is_none() {
            paths.push("cache2".into());
        }
        paths.retain(|p| recent(p));
        browser::remove_from_profile(&profile, &paths).map_err(|e| e.to_string())
    }
}

// ----- WKWebsiteDataStore -----

struct Record {
    site: String,
    types: Vec<&'static str>,
}

fn new_store(kind: Kind) -> Id {
    alloc_with_payload(get_class("WKWebsiteDataStore"), Arc::new(Store { kind }))
}
extern "C-unwind" fn default_data_store(_: Id, _: Sel) -> Id {
    static O: OnceLock<usize> = OnceLock::new();
    *O.get_or_init(|| pin_immortal(alloc_with_payload(get_class("WKWebsiteDataStore"), Store::default_store())) as usize) as Id
}
extern "C-unwind" fn non_persistent_store(_: Id, _: Sel) -> Id {
    auto(new_store(Kind::Private(Mutex::new(None))))
}
extern "C-unwind" fn store_for_identifier(_: Id, _: Sel, uuid: Id) -> Id {
    auto(new_store(Kind::Identified(text(send(uuid, "UUIDString", &[])))))
}
extern "C-unwind" fn is_persistent(this: Id, _: Sel) -> u64 {
    !matches!(store_of(this).kind, Kind::Private(_)) as u64
}
extern "C-unwind" fn identifier(this: Id, _: Sel) -> Id {
    match &store_of(this).kind {
        Kind::Identified(id) => auto(send(send(cls("NSUUID"), "alloc", &[]), "initWithUUIDString:", &[ns(id) as usize])),
        _ => NIL,
    }
}
fn string_set<'a>(items: impl Iterator<Item = &'a str>) -> Id {
    let a = auto(nsarray_from_vec(items.map(ns).collect()));
    send(cls("NSSet"), "setWithArray:", &[a as usize])
}
extern "C-unwind" fn all_data_types(_: Id, _: Sel) -> Id {
    string_set(all_types())
}
fn wanted(types: Id) -> Vec<String> {
    if types.is_null() { Vec::new() } else { array_items(send(types, "allObjects", &[])).into_iter().map(text).collect() }
}

extern "C-unwind" fn fetch_records(this: Id, _: Sel, types: Id, handler: Id) {
    let (types, store, handler) = (wanted(types), store_of(this), Obj(keep_block(handler)));
    std::thread::spawn(move || {
        let found = store.records(&types).unwrap_or_else(|e| {
            eprintln!("[obuntu-mac-aot] website data: {e}");
            Vec::new()
        });
        post_main(move || {
            let class = get_class("WKWebsiteDataRecord");
            let records: Vec<Id> = found.into_iter().map(|(site, types)| alloc_with_payload(class, Record { site, types })).collect();
            let a = auto(nsarray_from_vec(records.clone()));
            records.into_iter().for_each(|r| objc_release(r));
            call_block(handler, &[a as u64]);
        });
    });
}

fn remove(this: Id, types: Id, sites: Option<Vec<String>>, since: f64, handler: Id) {
    let (types, store, handler) = (wanted(types), store_of(this), Obj(keep_block(handler)));
    std::thread::spawn(move || {
        if let Err(e) = store.remove(&types, sites.as_deref(), since) {
            // The completion handler has no way to say so.
            eprintln!("[obuntu-mac-aot] website data was not removed: {e}");
        }
        post_main(move || call_block(handler, &[]));
    });
}
extern "C-unwind" fn remove_since(this: Id, _: Sel, types: Id, date: Id, handler: Id) {
    remove(this, types, None, nsdate_to_unix_secs(date).unwrap_or(0.0), handler);
}
extern "C-unwind" fn remove_for_records(this: Id, _: Sel, types: Id, records: Id, handler: Id) {
    let sites = array_items(records).into_iter().filter_map(|r| unsafe { payload_ref::<Record>(r) }).map(|r| r.site.clone()).collect();
    remove(this, types, Some(sites), 0.0, handler);
}

extern "C-unwind" fn record_name(this: Id, _: Sel) -> Id {
    unsafe { payload_ref::<Record>(this) }.map_or(NIL, |r| ns(&r.site))
}
extern "C-unwind" fn record_types(this: Id, _: Sel) -> Id {
    unsafe { payload_ref::<Record>(this) }.map_or(NIL, |r| string_set(r.types.iter().copied()))
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    for t in all_types() {
        let sym = Box::leak(format!("_{t}").into_boxed_str());
        syms.insert(sym, Box::leak(Box::new(constant_string(t) as usize)) as *const usize as usize);
    }
}

pub fn register() -> &'static [&'static str] {
    let root = get_class("NSObject");
    let s = define_class::<Arc<Store>>("WKWebsiteDataStore", root);
    class_methods(s, &[
        ("defaultDataStore", default_data_store as _),
        ("nonPersistentDataStore", non_persistent_store as _),
        ("dataStoreForIdentifier:", store_for_identifier as _),
        ("allWebsiteDataTypes", all_data_types as _),
    ]);
    methods(s, &[
        ("isPersistent", is_persistent as _),
        ("identifier", identifier as _),
        ("fetchDataRecordsOfTypes:completionHandler:", fetch_records as _),
        ("removeDataOfTypes:modifiedSince:completionHandler:", remove_since as _),
        ("removeDataOfTypes:forDataRecords:completionHandler:", remove_for_records as _),
    ]);
    let r = define_class::<Record>("WKWebsiteDataRecord", root);
    methods(r, &[("displayName", record_name as _), ("dataTypes", record_types as _)]);
    &["WKWebsiteDataStore", "WKWebsiteDataRecord"]
}

#[cfg(test)]
mod tests {
    #[test]
    fn storage_directories_name_their_site() {
        assert_eq!(super::storage_host("https+++example.com").as_deref(), Some("example.com"));
        assert_eq!(super::storage_host("http+++localhost+8080^userContextId=2").as_deref(), Some("localhost"));
        assert_eq!(super::storage_host("moz-extension").as_deref(), None);
    }
}
