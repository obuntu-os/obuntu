//! WKWebsiteDataStore, WKWebsiteDataRecord, WKProcessPool and the website-data type constants.
//!
//! A store maps to a browser identity: the default store is the app's own profile, a store made
//! with `dataStoreForIdentifier:` is its own profile, a non-persistent store is a private BiDi
//! user context inside the app's browser (no data written to disk). Data types: cookies are
//! enumerated and removed through BiDi `storage`; the other types need browser internals BiDi
//! does not expose, so removing them completes with an error instead of pretending.

use super::bidi::{self, Session};
use super::driver::json::Json;
use super::*;
use std::sync::Arc;

pub const TYPES: &[(&str, &str)] = &[
    ("_WKWebsiteDataTypeCookies", "WKWebsiteDataTypeCookies"),
    ("_WKWebsiteDataTypeDiskCache", "WKWebsiteDataTypeDiskCache"),
    ("_WKWebsiteDataTypeMemoryCache", "WKWebsiteDataTypeMemoryCache"),
    ("_WKWebsiteDataTypeOfflineWebApplicationCache", "WKWebsiteDataTypeOfflineWebApplicationCache"),
    ("_WKWebsiteDataTypeLocalStorage", "WKWebsiteDataTypeLocalStorage"),
    ("_WKWebsiteDataTypeSessionStorage", "WKWebsiteDataTypeSessionStorage"),
    ("_WKWebsiteDataTypeWebSQLDatabases", "WKWebsiteDataTypeWebSQLDatabases"),
    ("_WKWebsiteDataTypeIndexedDBDatabases", "WKWebsiteDataTypeIndexedDBDatabases"),
    ("_WKWebsiteDataTypeServiceWorkerRegistrations", "WKWebsiteDataTypeServiceWorkerRegistrations"),
    ("_WKWebsiteDataTypeFileSystem", "WKWebsiteDataTypeFileSystem"),
];

#[derive(Clone)]
pub enum StoreKind {
    Default,
    Identified(String),
    Ephemeral,
}

pub struct Store {
    pub kind: StoreKind,
    user_context: Mutex<Option<String>>,
}

static STORES: LazyLock<Mutex<HashMap<u64, Arc<Store>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static DEFAULT_STORE: LazyLock<Mutex<u64>> = LazyLock::new(|| Mutex::new(0));

pub fn store_of(obj: u64) -> Arc<Store> {
    let mut g = STORES.lock().unwrap_or_else(|e| e.into_inner());
    g.entry(obj).or_insert_with(|| Arc::new(Store { kind: StoreKind::Default, user_context: Mutex::new(None) })).clone()
}

impl Store {
    pub fn new_default() -> Store {
        Store { kind: StoreKind::Default, user_context: Mutex::new(None) }
    }
    pub fn new_ephemeral() -> Store {
        Store { kind: StoreKind::Ephemeral, user_context: Mutex::new(None) }
    }
    pub fn ephemeral(&self) -> bool {
        matches!(self.kind, StoreKind::Ephemeral)
    }
    /// The browser session behind this store and (for private stores) its BiDi user context.
    pub fn session(&self, bundle: &str) -> Result<(Arc<Session>, Option<String>), String> {
        self.session_with_headless(bundle, bidi::headless_requested())
    }
    pub fn session_with_headless(&self, bundle: &str, headless: bool) -> Result<(Arc<Session>, Option<String>), String> {
        let profile = match &self.kind {
            StoreKind::Identified(id) => {
                let mut p = bidi::profile_dir(bundle, false);
                p.set_file_name(format!("web-profile-{id}"));
                p
            }
            _ => bidi::profile_dir(bundle, false),
        };
        let s = bidi::session_for(&profile, headless)?;
        if self.ephemeral() {
            let mut g = self.user_context.lock().unwrap_or_else(|e| e.into_inner());
            if g.is_none() {
                let r = s.bidi.call("browser.createUserContext", Json::obj()).map_err(|e| format!("private data store needs BiDi user contexts: {e}"))?;
                *g = Some(r.str_of("userContext"));
            }
            return Ok((s, g.clone()));
        }
        Ok((s, None))
    }
}

pub fn bundle_id() -> String {
    unsafe {
        let b = send(cls("NSBundle"), "mainBundle", &[]);
        let id = send(b, "bundleIdentifier", &[]);
        let t = text(id);
        if t.is_empty() {
            std::env::args().next().and_then(|a| std::path::Path::new(&a).file_name().map(|f| f.to_string_lossy().into_owned())).unwrap_or_else(|| "app".into())
        } else {
            t
        }
    }
}

fn partition(uc: &Option<String>) -> Json {
    match uc {
        Some(u) => Json::obj().with("type", "storageKey").with("userContext", u.as_str()),
        None => Json::obj().with("type", "storageKey").with("userContext", "default"),
    }
}

fn cookie_domains(s: &Session, uc: &Option<String>) -> Result<Vec<String>, String> {
    let r = s.bidi.call("storage.getCookies", Json::obj().with("filter", Json::obj()).with("partition", partition(uc)))?;
    let mut doms: Vec<String> = r.at("cookies").as_array().cloned().unwrap_or_default().iter().map(|c| c.str_of("domain").trim_start_matches('.').to_string()).collect();
    doms.sort();
    doms.dedup();
    Ok(doms)
}

fn requested(types: u64) -> Vec<String> {
    unsafe {
        if types == 0 {
            return Vec::new();
        }
        let n = send(types, "count", &[]);
        let all = send(types, "allObjects", &[]);
        let _ = n;
        bridge::arr_values(all as _).into_iter().map(|t| text(t as u64)).collect()
    }
}

// ----- WKWebsiteDataStore -----

extern "C" fn ds_default(_cls: u64, _s: u64) -> u64 {
    let mut g = DEFAULT_STORE.lock().unwrap_or_else(|e| e.into_inner());
    if *g == 0 {
        let o = rt::alloc_object(cls("WKWebsiteDataStore"));
        STORES.lock().unwrap_or_else(|e| e.into_inner()).insert(o, Arc::new(Store { kind: StoreKind::Default, user_context: Mutex::new(None) }));
        *g = o;
    }
    *g
}
extern "C" fn ds_nonpersistent(_cls: u64, _s: u64) -> u64 {
    let o = rt::alloc_object(cls("WKWebsiteDataStore"));
    STORES.lock().unwrap_or_else(|e| e.into_inner()).insert(o, Arc::new(Store { kind: StoreKind::Ephemeral, user_context: Mutex::new(None) }));
    auto(o)
}
extern "C" fn ds_for_identifier(_cls: u64, _s: u64, uuid: u64) -> u64 {
    unsafe {
        let id = text(send(uuid, "UUIDString", &[]));
        let o = rt::alloc_object(cls("WKWebsiteDataStore"));
        STORES.lock().unwrap_or_else(|e| e.into_inner()).insert(o, Arc::new(Store { kind: StoreKind::Identified(id), user_context: Mutex::new(None) }));
        auto(o)
    }
}
extern "C" fn ds_is_persistent(this: u64, _s: u64) -> u64 {
    (!store_of(this).ephemeral()) as u64
}
extern "C" fn ds_identifier(this: u64, _s: u64) -> u64 {
    unsafe {
        match &store_of(this).kind {
            StoreKind::Identified(id) => auto(send(send(cls("NSUUID"), "alloc", &[]), "initWithUUIDString:", &[ns(id)])),
            _ => 0,
        }
    }
}
extern "C" fn ds_all_types(_cls: u64, _s: u64) -> u64 {
    let items: Vec<u64> = TYPES.iter().map(|(_, n)| ns(n)).collect();
    auto(bridge::set_new(&items.iter().map(|&x| x as _).collect::<Vec<_>>(), false) as u64)
}

fn record_for(domain: &str, store: u64) -> u64 {
    let r = rt::alloc_object(cls("WKWebsiteDataRecord"));
    set_prop_obj(r, "displayName", ns(domain));
    let types = auto(bridge::set_new(&[ns("WKWebsiteDataTypeCookies") as _], false) as u64);
    set_prop_obj(r, "dataTypes", types);
    set_prop_raw(r, "store", store);
    auto(r)
}

extern "C" fn ds_fetch(this: u64, _s: u64, types: u64, handler: u64) {
    let want = requested(types);
    let handler = keep_block(handler);
    let store = store_of(this);
    let this = Obj(this);
    let h = Obj(handler);
    std::thread::spawn(move || {
        let result = if want.iter().any(|t| t == "WKWebsiteDataTypeCookies") {
            store.session(&bundle_id()).and_then(|(s, uc)| cookie_domains(&s, &uc))
        } else {
            Ok(Vec::new())
        };
        post_main(move || {
            let (this, h) = (this, h);
            let recs: Vec<u64> = result.unwrap_or_default().iter().map(|d| record_for(d, this.0)).collect();
            let arr = auto(bridge::arr_new(&recs.iter().map(|&x| x as _).collect::<Vec<_>>(), false) as u64);
            finish_block(h.0, &[arr]);
        });
    });
}

fn remove(this: u64, types: u64, domains: Option<Vec<String>>, handler: u64) {
    let want = requested(types);
    let handler = keep_block(handler);
    let store = store_of(this);
    let h = Obj(handler);
    std::thread::spawn(move || {
        let mut error: Option<String> = None;
        let others: Vec<&String> = want.iter().filter(|t| *t != "WKWebsiteDataTypeCookies").collect();
        if want.iter().any(|t| t == "WKWebsiteDataTypeCookies") {
            match store.session(&bundle_id()) {
                Ok((s, uc)) => {
                    let targets: Vec<Option<String>> = match &domains {
                        Some(d) => d.iter().cloned().map(Some).collect(),
                        None => vec![None],
                    };
                    for dom in targets {
                        let mut filter = Json::obj();
                        if let Some(d) = dom {
                            filter.set("domain", Json::Str(d));
                        }
                        if let Err(e) = s.bidi.call("storage.deleteCookies", Json::obj().with("filter", filter).with("partition", partition(&uc))) {
                            error = Some(e);
                        }
                    }
                }
                Err(e) => error = Some(e),
            }
        }
        if !others.is_empty() && error.is_none() {
            error = Some(format!("cannot remove {} through the browser (cookies only)", others.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")));
        }
        post_main(move || {
            let h = h;
            if let Some(e) = &error {
                eprintln!("obuntu-mac: WKWebsiteDataStore: {e}");
            }
            finish_block(h.0, &[]);
        });
    });
}

extern "C" fn ds_remove_since(this: u64, _s: u64, types: u64, _since: u64, handler: u64) {
    remove(this, types, None, handler);
}
extern "C" fn ds_remove_records(this: u64, _s: u64, types: u64, records: u64, handler: u64) {
    unsafe {
        let doms: Vec<String> = bridge::arr_values(records as _).into_iter().map(|r| text(prop_raw(r as u64, "displayName"))).collect();
        remove(this, types, Some(doms), handler);
    }
}
extern "C" fn rec_display(this: u64, _s: u64) -> u64 {
    prop_raw(this, "displayName")
}
extern "C" fn rec_types(this: u64, _s: u64) -> u64 {
    prop_raw(this, "dataTypes")
}

extern "C" fn pp_init(this: u64, _s: u64) -> u64 {
    this
}

pub fn register() {
    let pool = rt::define_class("WKProcessPool", 0, 0);
    add(pool, "init", pp_init as usize, "@@:");
    let ds = rt::define_class("WKWebsiteDataStore", 0, 0);
    add_class(ds, "defaultDataStore", ds_default as usize, "@@:");
    add_class(ds, "nonPersistentDataStore", ds_nonpersistent as usize, "@@:");
    add_class(ds, "dataStoreForIdentifier:", ds_for_identifier as usize, "@@:@");
    add_class(ds, "allWebsiteDataTypes", ds_all_types as usize, "@@:");
    add(ds, "isPersistent", ds_is_persistent as usize, "B@:");
    add(ds, "identifier", ds_identifier as usize, "@@:");
    add(ds, "fetchDataRecordsOfTypes:completionHandler:", ds_fetch as usize, "v@:@@?");
    add(ds, "removeDataOfTypes:modifiedSince:completionHandler:", ds_remove_since as usize, "v@:@@@?");
    add(ds, "removeDataOfTypes:forDataRecords:completionHandler:", ds_remove_records as usize, "v@:@@@?");
    let rec = rt::define_class("WKWebsiteDataRecord", 0, 0);
    add(rec, "displayName", rec_display as usize, "@@:");
    add(rec, "dataTypes", rec_types as usize, "@@:");
}

pub fn resolve(name: &str) -> Option<u64> {
    TYPES.iter().find(|(s, _)| *s == name).map(|(_, t)| string_constant(t))
}
