//! `WKWebViewConfiguration` and what hangs off it: preferences, the user content controller with
//! its scripts and message handlers, content worlds and process pools.

use super::view;
use crate::objc::*;
use obuntu_abi_foundation::payload::{alloc_with_payload, define_class, get_class, payload_ref, pin_immortal, set_payload};
use obuntu_abi_foundation::props::{self, load, property, store, Kind};
use obuntu_abi_objc::runtime::{objc_release, objc_retain};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

fn new_object(class: &str) -> Id {
    send(send(cls(class), "alloc", &[]), "init", &[])
}

// ----- WKContentWorld -----

/// `None` is the page's own world; others are script sandboxes that share only the DOM with it.
pub type World = Option<String>;

fn world_object(name: World) -> Id {
    static WORLDS: OnceLock<Mutex<HashMap<World, usize>>> = OnceLock::new();
    let mut all = WORLDS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    // The same name is always the same world, for as long as the app runs.
    *all.entry(name.clone()).or_insert_with(|| pin_immortal(alloc_with_payload(get_class("WKContentWorld"), name)) as usize) as Id
}
/// The world an argument names; nil means the page's.
pub fn world_of(o: Id) -> World {
    unsafe { payload_ref::<World>(o) }.cloned().flatten()
}
extern "C-unwind" fn page_world(_: Id, _: Sel) -> Id {
    world_object(None)
}
extern "C-unwind" fn client_world(_: Id, _: Sel) -> Id {
    world_object(Some("obuntu-client".into()))
}
extern "C-unwind" fn named_world(_: Id, _: Sel, name: Id) -> Id {
    world_object(Some(format!("obuntu-world-{}", text(name))))
}
extern "C-unwind" fn world_name(this: Id, _: Sel) -> Id {
    world_of(this).and_then(|n| Some(ns(n.strip_prefix("obuntu-world-")?))).unwrap_or(NIL)
}

// ----- WKUserScript -----

#[derive(Clone)]
pub struct UserScript {
    pub source: String,
    pub at_end: bool,
    pub main_frame_only: bool,
    pub world: World,
}

extern "C-unwind" fn script_init_world(this: Id, _: Sel, source: Id, time: usize, main_only: u64, world: Id) -> Id {
    set_payload(this, UserScript { source: text(source), at_end: time == 1, main_frame_only: main_only as u8 != 0, world: world_of(world) });
    this
}
extern "C-unwind" fn script_init(this: Id, s: Sel, source: Id, time: usize, main_only: u64) -> Id {
    script_init_world(this, s, source, time, main_only, NIL)
}
fn script(o: Id) -> Option<&'static UserScript> {
    unsafe { payload_ref::<UserScript>(o) }
}
extern "C-unwind" fn script_source(this: Id, _: Sel) -> Id {
    script(this).map_or(NIL, |s| ns(&s.source))
}
extern "C-unwind" fn script_time(this: Id, _: Sel) -> usize {
    script(this).map_or(0, |s| s.at_end as usize)
}
extern "C-unwind" fn script_main_only(this: Id, _: Sel) -> u64 {
    script(this).map_or(0, |s| s.main_frame_only as u64)
}

// ----- WKUserContentController -----

pub struct Handler {
    pub name: String,
    pub world: World,
    pub object: usize,
    pub replies: bool,
}

#[derive(Default)]
pub struct Content {
    pub handlers: Vec<Handler>,
    pub scripts: Vec<(usize, UserScript)>,
}

/// A user content controller's scripts and handlers. `version` changes with them.
pub struct ContentController {
    pub content: Mutex<Content>,
    pub version: AtomicU64,
}

impl Drop for ContentController {
    fn drop(&mut self) {
        let c = self.content.get_mut().unwrap_or_else(|e| e.into_inner());
        c.handlers.drain(..).for_each(|h| objc_release(h.object as Id));
        c.scripts.drain(..).for_each(|(o, _)| objc_release(o as Id));
    }
}

pub fn controller(o: Id) -> Option<&'static ContentController> {
    unsafe { payload_ref::<ContentController>(o) }
}

/// Changes the content and lets the web views using it know. Objects handed back by `f` are
/// released outside the lock.
fn change(this: Id, f: impl FnOnce(&mut Content) -> Vec<usize>) {
    let Some(c) = controller(this) else { return };
    let gone = f(&mut c.content.lock().unwrap_or_else(|e| e.into_inner()));
    c.version.fetch_add(1, Ordering::SeqCst);
    view::content_changed(this);
    gone.into_iter().for_each(|o| objc_release(o as Id));
}

extern "C-unwind" fn ucc_init(this: Id, _: Sel) -> Id {
    set_payload(this, ContentController { content: Mutex::default(), version: AtomicU64::new(1) });
    this
}
fn add_handler(this: Id, object: Id, world: World, name: Id, replies: bool) {
    let name = text(name);
    let taken = controller(this).is_some_and(|c| {
        c.content.lock().unwrap_or_else(|e| e.into_inner()).handlers.iter().any(|h| h.name == name && h.world == world)
    });
    if taken {
        raise("NSInvalidArgumentException", &format!("Attempt to add script message handler with name '{name}' when one already exists."));
    }
    objc_retain(object);
    change(this, |c| {
        c.handlers.push(Handler { name, world, object: object as usize, replies });
        Vec::new()
    });
}
extern "C-unwind" fn ucc_add_handler(this: Id, _: Sel, object: Id, name: Id) {
    add_handler(this, object, None, name, false);
}
extern "C-unwind" fn ucc_add_handler_world(this: Id, _: Sel, object: Id, world: Id, name: Id) {
    add_handler(this, object, world_of(world), name, false);
}
extern "C-unwind" fn ucc_add_handler_reply(this: Id, _: Sel, object: Id, world: Id, name: Id) {
    add_handler(this, object, world_of(world), name, true);
}
fn remove_handlers(this: Id, which: impl Fn(&Handler) -> bool) {
    change(this, |c| {
        let gone = c.handlers.iter().filter(|h| which(h)).map(|h| h.object).collect();
        c.handlers.retain(|h| !which(h));
        gone
    });
}
extern "C-unwind" fn ucc_remove_handler(this: Id, _: Sel, name: Id) {
    let n = text(name);
    remove_handlers(this, |h| h.name == n && h.world.is_none());
}
extern "C-unwind" fn ucc_remove_handler_world(this: Id, _: Sel, name: Id, world: Id) {
    let (n, w) = (text(name), world_of(world));
    remove_handlers(this, |h| h.name == n && h.world == w);
}
extern "C-unwind" fn ucc_remove_handlers_in(this: Id, _: Sel, world: Id) {
    let w = world_of(world);
    remove_handlers(this, |h| h.world == w);
}
extern "C-unwind" fn ucc_remove_handlers(this: Id, _: Sel) {
    remove_handlers(this, |_| true);
}
extern "C-unwind" fn ucc_add_script(this: Id, _: Sel, o: Id) {
    if let Some(s) = script(o) {
        objc_retain(o);
        change(this, |c| {
            c.scripts.push((o as usize, s.clone()));
            Vec::new()
        });
    }
}
extern "C-unwind" fn ucc_remove_scripts(this: Id, _: Sel) {
    change(this, |c| c.scripts.drain(..).map(|(o, _)| o).collect());
}
extern "C-unwind" fn ucc_scripts(this: Id, _: Sel) -> Id {
    let items = controller(this).map(|c| c.content.lock().unwrap_or_else(|e| e.into_inner()).scripts.iter().map(|s| s.0 as Id).collect());
    auto(obuntu_abi_foundation::collections::nsarray_from_vec(items.unwrap_or_default()))
}

// ----- WKWebViewConfiguration -----

const OBJECTS: [&str; 5] = ["userContentController", "websiteDataStore", "processPool", "preferences", "defaultWebpagePreferences"];
/// (name, custom getter, default)
const SCALARS: [(&str, Option<&str>, u64); 5] = [
    ("suppressesIncrementalRendering", None, 0),
    ("allowsAirPlayForMediaPlayback", None, 1),
    ("mediaTypesRequiringUserActionForPlayback", None, 0),
    ("limitsNavigationsToAppBoundDomains", None, 0),
    ("upgradeKnownHostsToHTTPS", None, 1),
];

/// The parts of a configuration are made when first asked for.
extern "C-unwind" fn config_part(this: Id, sel: Sel) -> Id {
    let name = unsafe { std::ffi::CStr::from_ptr(sel) }.to_string_lossy();
    let Some(key) = OBJECTS.into_iter().find(|k| *k == name) else { return NIL };
    let known = load(this, key) as Id;
    if !known.is_null() {
        return known;
    }
    if key == "websiteDataStore" {
        let o = send(cls("WKWebsiteDataStore"), "defaultDataStore", &[]);
        store(this, key, Kind::Strong, o as u64);
        return o;
    }
    let o = new_object(match key {
        "userContentController" => "WKUserContentController",
        "processPool" => "WKProcessPool",
        "preferences" => "WKPreferences",
        _ => "WKWebpagePreferences",
    });
    store(this, key, Kind::Strong, o as u64);
    objc_release(o);
    o
}
extern "C-unwind" fn config_copy(this: Id, _: Sel, _zone: usize) -> Id {
    let n = new_object("WKWebViewConfiguration");
    for k in OBJECTS {
        store(n, k, Kind::Strong, send(this, k, &[]) as u64);
    }
    store(n, "applicationNameForUserAgent", Kind::Copy, load(this, "applicationNameForUserAgent"));
    for (k, _, _) in SCALARS {
        store(n, k, Kind::Int, send(this, k, &[]) as u64);
    }
    n
}

/// Is JavaScript in pages allowed by a configuration?
pub fn javascript_allowed(config: Id) -> bool {
    send_bool(send(config, "preferences", &[]), "javaScriptEnabled", &[])
        && send_bool(send(config, "defaultWebpagePreferences", &[]), "allowsContentJavaScript", &[])
}

pub fn register() -> &'static [&'static str] {
    let root = get_class("NSObject");
    let w = define_class::<World>("WKContentWorld", root);
    class_methods(w, &[("pageWorld", page_world as _), ("defaultClientWorld", client_world as _), ("worldWithName:", named_world as _)]);
    methods(w, &[("name", world_name as _)]);

    let s = define_class::<UserScript>("WKUserScript", root);
    methods(s, &[
        ("initWithSource:injectionTime:forMainFrameOnly:", script_init as _),
        ("initWithSource:injectionTime:forMainFrameOnly:inContentWorld:", script_init_world as _),
        ("source", script_source as _),
        ("injectionTime", script_time as _),
        ("isForMainFrameOnly", script_main_only as _),
    ]);

    let u = define_class::<ContentController>("WKUserContentController", root);
    methods(u, &[
        ("init", ucc_init as _),
        ("addScriptMessageHandler:name:", ucc_add_handler as _),
        ("addScriptMessageHandler:contentWorld:name:", ucc_add_handler_world as _),
        ("addScriptMessageHandlerWithReply:contentWorld:name:", ucc_add_handler_reply as _),
        ("removeScriptMessageHandlerForName:", ucc_remove_handler as _),
        ("removeScriptMessageHandlerForName:contentWorld:", ucc_remove_handler_world as _),
        ("removeAllScriptMessageHandlersFromContentWorld:", ucc_remove_handlers_in as _),
        ("removeAllScriptMessageHandlers", ucc_remove_handlers as _),
        ("addUserScript:", ucc_add_script as _),
        ("removeAllUserScripts", ucc_remove_scripts as _),
        ("userScripts", ucc_scripts as _),
    ]);

    props::define_class("WKProcessPool", root);
    let p = props::define_class("WKPreferences", root);
    property(p, "javaScriptEnabled", Kind::Int, None, 1);
    property(p, "javaScriptCanOpenWindowsAutomatically", Kind::Int, None, 1);
    property(p, "minimumFontSize", Kind::Real, None, 0);
    property(p, "tabFocusesLinks", Kind::Int, None, 0);
    property(p, "elementFullscreenEnabled", Kind::Int, Some("isElementFullscreenEnabled"), 0);
    property(p, "fraudulentWebsiteWarningEnabled", Kind::Int, Some("isFraudulentWebsiteWarningEnabled"), 1);
    let p = props::define_class("WKWebpagePreferences", root);
    property(p, "allowsContentJavaScript", Kind::Int, None, 1);
    property(p, "preferredContentMode", Kind::Int, None, 0);

    let c = props::define_class("WKWebViewConfiguration", root);
    for k in OBJECTS {
        property(c, k, Kind::Strong, None, 0);
        methods(c, &[(k, config_part as _)]);
    }
    property(c, "applicationNameForUserAgent", Kind::Copy, None, 0);
    for (k, getter, default) in SCALARS {
        property(c, k, Kind::Int, getter, default);
    }
    methods(c, &[("copyWithZone:", config_copy as _)]);
    &[
        "WKContentWorld", "WKUserScript", "WKUserContentController", "WKProcessPool", "WKPreferences", "WKWebpagePreferences",
        "WKWebViewConfiguration",
    ]
}
