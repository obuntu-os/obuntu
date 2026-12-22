//! `WKWebView`.
//!
//! What a view reports about itself (`URL`, `title`, `loading` ...) only changes on the main
//! thread, with key-value observing notifications around the change. Work that waits for
//! the browser runs in order on a thread of the view.

use super::browser::Session;
use super::config::{controller, javascript_allowed, world_of};
use super::data::{store_of, Store};
use super::navigation::{self, Load, Navigation};
use super::page;
use super::render::{self, Picture};
use super::values::{url, url_text};
use super::{post_main, Obj};
use crate::objc::*;
use obuntu_abi_foundation::payload::{define_class, get_class};
use obuntu_abi_foundation::props::{load, property, store, Kind};
use obuntu_abi_foundation::values::nsdata_to_vec;
use obuntu_abi_objc::dispatch::{msg_has_stack_args, msg_rect_arg};
use obuntu_abi_objc::runtime::{class_getMethodImplementation, objc_release, objc_retain};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_appkit::views::set_view_frame;
use obuntu_bridge_cg::CGRect;
use std::collections::HashMap;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::Instant;

type Job = Box<dyn FnOnce(&Arc<View>) + Send>;

/// What apps can observe.
#[derive(Clone, Default, PartialEq)]
pub struct Shown {
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub progress: f64,
    pub can_go_back: bool,
    pub can_go_forward: bool,
}

/// The page in the browser that belongs to a view.
#[derive(Clone)]
pub struct Page {
    pub session: Arc<Session>,
    pub context: String,
}

#[derive(Default)]
pub struct State {
    pub page: Option<Page>,
    pub closed: bool,
    pub shown: Shown,
    pub nav: Navigation,
    pub scripts: page::Injected,
    pub picture: Picture,
}

pub struct View {
    pub obj: Obj,
    jobs: Mutex<Sender<Job>>,
    state: Mutex<State>,
    pub store: Arc<Store>,
    /// Retained.
    pub controller: Obj,
    pub javascript: bool,
    pub app_name: String,
}

impl Drop for View {
    fn drop(&mut self) {
        let c = self.controller;
        // Message handlers are the app's objects: release them on its main thread.
        post_main(move || objc_release(c.id()));
    }
}

static VIEWS: LazyLock<Mutex<HashMap<usize, Arc<View>>>> = LazyLock::new(Default::default);

fn views() -> MutexGuard<'static, HashMap<usize, Arc<View>>> {
    VIEWS.lock().unwrap_or_else(|e| e.into_inner())
}
pub fn view_of(o: Id) -> Option<Arc<View>> {
    views().get(&(o as usize)).cloned()
}

/// Called when a user content controller's scripts or handlers change.
pub fn content_changed(ucc: Id) {
    let using: Vec<_> = views().values().filter(|v| v.controller == Obj(ucc)).cloned().collect();
    for v in using {
        v.run(|v| {
            if v.state().page.is_some() {
                page::report(page::sync_scripts(v));
            }
        });
    }
}

/// Empties the storage of pages that are open in web views of a store.
pub fn clear_open_pages(of: &Store, chosen: &dyn Fn(&str) -> bool, local: bool, session: bool) {
    let open: Vec<_> = views().values().filter(|v| std::ptr::eq(&*v.store, of)).cloned().collect();
    for v in open {
        let (page, url) = {
            let s = v.state();
            (s.page.clone(), s.shown.url.clone())
        };
        let host = navigation::split_url(&url).map(|u| u.host).unwrap_or_default();
        if let Some(p) = page.filter(|_| chosen(&host)) {
            page::report(page::clear_storage(&p, local, session));
        }
    }
}

impl View {
    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Runs a job on the view's thread, after those already waiting.
    pub fn run(&self, f: impl FnOnce(&Arc<View>) + Send + 'static) {
        let _ = self.jobs.lock().unwrap_or_else(|e| e.into_inner()).send(Box::new(f));
    }

    /// Runs `f` on the main thread, unless the view is gone by then.
    pub fn on_main(self: &Arc<View>, f: impl FnOnce(&Arc<View>) + Send + 'static) {
        let me = self.clone();
        post_main(move || {
            if view_of(me.obj.id()).is_some_and(|v| Arc::ptr_eq(&v, &me)) {
                f(&me);
            }
        });
    }

    /// Changes what the view shows (main thread only) and notifies observers.
    pub fn show(&self, change: impl FnOnce(&mut Shown)) {
        let old = self.state().shown.clone();
        let mut new = old.clone();
        change(&mut new);
        let changed: Vec<&str> = [
            ("URL", old.url != new.url),
            ("title", old.title != new.title),
            ("loading", old.loading != new.loading),
            ("estimatedProgress", old.progress != new.progress),
            ("canGoBack", old.can_go_back != new.can_go_back),
            ("canGoForward", old.can_go_forward != new.can_go_forward),
        ]
        .into_iter()
        .filter_map(|(k, c)| c.then_some(k))
        .collect();
        let o = self.obj.id();
        for k in &changed {
            send(o, "willChangeValueForKey:", &[ns(k) as usize]);
        }
        self.state().shown = new;
        for k in changed.iter().rev() {
            send(o, "didChangeValueForKey:", &[ns(k) as usize]);
        }
    }

    pub fn navigation_delegate(&self) -> Id {
        load(self.obj.id(), "navigationDelegate") as Id
    }
    pub fn ui_delegate(&self) -> Id {
        load(self.obj.id(), "UIDelegate") as Id
    }
    pub fn custom_user_agent(&self) -> String {
        text(load(self.obj.id(), "customUserAgent") as Id)
    }
}

/// The view's thread: jobs, and pictures of the page while the view is on screen.
///
/// Every redraw of the window sends a job, so jobs must not put the next picture off: a window
/// that redraws quickly would never get one.
fn work(v: Arc<View>, jobs: std::sync::mpsc::Receiver<Job>) {
    let mut last_picture = Instant::now();
    loop {
        let job = match render::pause(&v) {
            Some(every) => match every.checked_sub(last_picture.elapsed()) {
                Some(left) if !left.is_zero() => jobs.recv_timeout(left),
                _ => Err(RecvTimeoutError::Timeout),
            },
            None => jobs.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match job {
            Ok(job) => pooled(|| job(&v)),
            Err(RecvTimeoutError::Timeout) => {
                render::tick(&v);
                last_picture = Instant::now();
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if v.state().closed {
            return;
        }
    }
}

// ----- life of a view -----

fn init(this: Id, frame: CGRect, config: Id) -> Id {
    if view_of(this).is_some() {
        return this;
    }
    let sel = intern_sel("initWithFrame:");
    let base = class_getMethodImplementation(get_class("NSView"), sel);
    let base: extern "C" fn(Id, Sel, usize, usize, usize, usize) -> Id = unsafe { std::mem::transmute(base) };
    base(this, sel, 0, 0, 0, 0);
    set_view_frame(this, frame);

    let config = match config.is_null() {
        true => send(send(cls("WKWebViewConfiguration"), "alloc", &[]), "init", &[]),
        false => send(config, "copy", &[]),
    };
    let ucc = send(config, "userContentController", &[]);
    let (tx, rx) = channel();
    let mut state = State::default();
    state.picture.set_size(frame.size.width, frame.size.height);
    let v = Arc::new(View {
        obj: Obj(this),
        jobs: Mutex::new(tx),
        state: Mutex::new(state),
        store: store_of(send(config, "websiteDataStore", &[])),
        controller: Obj(objc_retain(ucc)),
        javascript: javascript_allowed(config),
        app_name: text(send(config, "applicationNameForUserAgent", &[])),
    });
    debug_assert!(controller(ucc).is_some());
    store(this, "viewConfiguration", Kind::Strong, config as u64);
    objc_release(config);
    views().insert(this as usize, v.clone());
    let started = std::thread::Builder::new().name("web-view".into()).spawn(move || work(v, rx));
    if let Err(e) = started {
        eprintln!("[obuntu-mac-aot] web view: {e}");
    }
    this
}

/// The page belongs to `of` until it is closed there; `this` takes it over.
pub fn adopt_page(this: Id, page: Page) {
    if let Some(v) = view_of(this) {
        v.run(move |v| page::report(page::attach(v, page)));
    }
}

fn frame_argument() -> CGRect {
    let [x, y, w, h] = msg_rect_arg();
    CGRect::new(x, y, w, h)
}
extern "C" fn init_frame_config(this: Id, _: Sel, config: Id) -> Id {
    init(this, frame_argument(), config)
}
extern "C" fn init_frame(this: Id, _: Sel) -> Id {
    init(this, frame_argument(), NIL)
}
extern "C" fn init_plain(this: Id, _: Sel) -> Id {
    init(this, CGRect::new(0.0, 0.0, 0.0, 0.0), NIL)
}
extern "C" fn init_coder(this: Id, _: Sel, _coder: Id) -> Id {
    // A nib gives the view its frame afterwards.
    init(this, CGRect::new(0.0, 0.0, 0.0, 0.0), NIL)
}
extern "C" fn dealloc(this: Id, _: Sel) {
    let Some(v) = views().remove(&(this as usize)) else { return };
    let page = {
        let mut s = v.state();
        s.closed = true;
        s.picture = Picture::default();
        s.nav.release();
        s.page.take()
    };
    if let Some(p) = page {
        p.session.bidi.unroute(&p.context);
        p.session.bidi.unroute(&page::channel_of(&v));
        p.session.bidi.tell("browsingContext.close", super::bidi::context_target(&p.context));
    }
    v.run(|_| {}); // wakes the thread, which then ends
    obuntu_bridge_appkit::state::store().lock().unwrap_or_else(|e| e.into_inner()).views.remove(&(this as usize));
}
extern "C" fn configuration(this: Id, _: Sel) -> Id {
    auto(send(load(this, "viewConfiguration") as Id, "copy", &[]))
}

// ----- what it shows -----

fn shown<T>(this: Id, none: T, f: impl FnOnce(&Shown) -> T) -> T {
    view_of(this).map_or(none, |v| f(&v.state().shown))
}
extern "C" fn get_url(this: Id, _: Sel) -> Id {
    match shown(this, String::new(), |s| s.url.clone()) {
        u if u.is_empty() => NIL,
        u => url(&u),
    }
}
extern "C" fn get_title(this: Id, _: Sel) -> Id {
    ns(&shown(this, String::new(), |s| s.title.clone()))
}
extern "C" fn is_loading(this: Id, _: Sel) -> u64 {
    shown(this, 0, |s| s.loading as u64)
}
extern "C" fn progress(this: Id, _: Sel) -> f64 {
    shown(this, 0.0, |s| s.progress)
}
extern "C" fn can_go_back(this: Id, _: Sel) -> u64 {
    shown(this, 0, |s| s.can_go_back as u64)
}
extern "C" fn can_go_forward(this: Id, _: Sel) -> u64 {
    shown(this, 0, |s| s.can_go_forward as u64)
}
extern "C" fn only_secure_content(this: Id, _: Sel) -> u64 {
    // Browsers block insecure scripts and frames in secure pages, so the page decides.
    shown(this, 0, |s| s.url.starts_with("https://") as u64)
}

// ----- loading -----

fn start(this: Id, l: Load) -> Id {
    view_of(this).map_or(NIL, |v| navigation::load(&v, l))
}
extern "C" fn load_request(this: Id, _: Sel, request: Id) -> Id {
    let headers = send(request, "allHTTPHeaderFields", &[]);
    let pairs = obuntu_abi_foundation::collections::nsdict_to_pairs(headers).unwrap_or_default();
    start(this, Load {
        url: url_text(send(request, "URL", &[])),
        method: text(send(request, "HTTPMethod", &[])),
        headers: pairs.into_iter().map(|(k, v)| (text(k), text(v))).collect(),
        body: nsdata_to_vec(send(request, "HTTPBody", &[])),
        ..Default::default()
    })
}
extern "C" fn load_html(this: Id, _: Sel, html: Id, base: Id) -> Id {
    start(this, Load::content(url_text(base), "text/html; charset=utf-8".into(), text(html).into_bytes()))
}
extern "C" fn load_data(this: Id, _: Sel, data: Id, mime: Id, encoding: Id, base: Id) -> Id {
    let charset = text(encoding);
    let mime = text(mime) + &if charset.is_empty() { String::new() } else { format!("; charset={charset}") };
    start(this, Load::content(url_text(base), mime, nsdata_to_vec(data).unwrap_or_default()))
}
extern "C" fn load_file(this: Id, _: Sel, file: Id, _readable: Id) -> Id {
    start(this, Load { url: url_text(file), ..Default::default() })
}
extern "C" fn reload(this: Id, _: Sel) -> Id {
    view_of(this).map_or(NIL, |v| navigation::reload(&v, false))
}
extern "C" fn reload_from_origin(this: Id, _: Sel) -> Id {
    view_of(this).map_or(NIL, |v| navigation::reload(&v, true))
}
extern "C" fn stop_loading(this: Id, _: Sel) {
    if let Some(v) = view_of(this) {
        navigation::stop(&v);
    }
}
extern "C" fn go_back(this: Id, _: Sel) -> Id {
    view_of(this).map_or(NIL, |v| navigation::traverse(&v, -1))
}
extern "C" fn go_forward(this: Id, _: Sel) -> Id {
    view_of(this).map_or(NIL, |v| navigation::traverse(&v, 1))
}

// ----- scripts -----

extern "C" fn evaluate(this: Id, _: Sel, script: Id, handler: Id) {
    page::evaluate(this, text(script), NIL, None, handler);
}
extern "C" fn evaluate_in(this: Id, _: Sel, script: Id, frame: Id, world: Id, handler: Id) {
    page::evaluate(this, text(script), frame, world_of(world), handler);
}
extern "C" fn call_async(this: Id, _: Sel, body: Id, arguments: Id, frame: Id, world: Id, handler: Id) {
    if !msg_has_stack_args() {
        // The fifth argument does not reach methods called by translated Apple-chip code.
        eprintln!("[obuntu-mac-aot] callAsyncJavaScript: is not available to Apple-chip apps yet");
        return;
    }
    page::call_async(this, text(body), arguments, frame, world_of(world), handler);
}
extern "C" fn set_custom_user_agent(this: Id, _: Sel, s: Id) {
    store(this, "customUserAgent", Kind::Copy, s as u64);
    if let Some(v) = view_of(this) {
        v.run(|v| {
            if v.state().page.is_some() {
                page::report(page::set_user_agent(v));
            }
        });
    }
}
extern "C" fn set_navigation_delegate(this: Id, _: Sel, d: Id) {
    store(this, "navigationDelegate", Kind::Assign, d as u64);
    if let Some(v) = view_of(this) {
        navigation::delegate_changed(&v);
    }
}

pub fn register() -> &'static [&'static str] {
    obuntu_bridge_appkit::init_appkit_classes();
    // The instance's own state is found by address; the class adds no storage to NSView's.
    struct NoPayload;
    let c = define_class::<NoPayload>("WKWebView", get_class("NSView"));
    for (key, kind) in [("navigationDelegate", Kind::Assign), ("UIDelegate", Kind::Assign), ("customUserAgent", Kind::Copy)] {
        property(c, key, kind, None, 0);
    }
    // Preferences that apps set and read back. The browser has no such switches to connect.
    for key in ["allowsBackForwardNavigationGestures", "allowsMagnification", "allowsLinkPreview"] {
        property(c, key, Kind::Int, None, (key == "allowsLinkPreview") as u64);
    }
    property(c, "inspectable", Kind::Int, Some("isInspectable"), 0);
    methods(c, &[
        ("initWithFrame:configuration:", init_frame_config as _),
        ("initWithFrame:", init_frame as _),
        ("init", init_plain as _),
        ("initWithCoder:", init_coder as _),
        ("dealloc", dealloc as _),
        ("configuration", configuration as _),
        ("URL", get_url as _),
        ("title", get_title as _),
        ("isLoading", is_loading as _),
        ("estimatedProgress", progress as _),
        ("canGoBack", can_go_back as _),
        ("canGoForward", can_go_forward as _),
        ("hasOnlySecureContent", only_secure_content as _),
        ("loadRequest:", load_request as _),
        ("loadHTMLString:baseURL:", load_html as _),
        ("loadData:MIMEType:characterEncodingName:baseURL:", load_data as _),
        ("loadFileURL:allowingReadAccessToURL:", load_file as _),
        ("reload", reload as _),
        ("reloadFromOrigin", reload_from_origin as _),
        ("stopLoading", stop_loading as _),
        ("goBack", go_back as _),
        ("goForward", go_forward as _),
        ("evaluateJavaScript:completionHandler:", evaluate as _),
        ("evaluateJavaScript:inFrame:inContentWorld:completionHandler:", evaluate_in as _),
        ("callAsyncJavaScript:arguments:inFrame:inContentWorld:completionHandler:", call_async as _),
        ("setCustomUserAgent:", set_custom_user_agent as _),
        ("setNavigationDelegate:", set_navigation_delegate as _),
    ]);
    render::register(c);
    navigation::register();
    super::ui::register();
    &["WKWebView", "WKNavigation", "WKNavigationAction", "WKNavigationResponse", "WKFrameInfo", "WKSecurityOrigin", "WKScriptMessage", "WKWindowFeatures"]
}
