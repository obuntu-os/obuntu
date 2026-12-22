//! Loading pages and the navigation delegate.
//!
//! Loads started by the app are put to the delegate before the browser hears of them. For those
//! a page starts, the browser holds the request back (a BiDi network intercept) until the
//! delegate has decided, so a cancelled navigation is never sent. The same intercept supplies
//! what the browser cannot be asked for directly: request headers and bodies, and documents
//! given as text for a web address (`loadHTMLString:baseURL:`), which then have that address,
//! its origin and its storage.
//!
//! All state here is changed on the main thread.

use super::bidi::{context_target, DISCONNECTED};
use super::driver::json::Json;
use super::page::{ensure, report};
use super::ui;
use super::values::{error, url};
use super::view::{Page, View};
use super::{answer_block, Obj};
use crate::objc::*;
use obuntu_abi_foundation::collections::nsdict_from_pairs;
use obuntu_abi_foundation::foundation_ext::base64_encode;
use obuntu_abi_foundation::http_client::*;
use obuntu_abi_foundation::net_archive::make_http_response;
use obuntu_abi_foundation::payload::get_class;
use obuntu_abi_foundation::props::{self, property, store, Kind};
use obuntu_abi_foundation::values::nsdata_from_bytes;
use obuntu_abi_objc::runtime::{class_createInstance, objc_release, objc_retain};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const TYPE_LINK: i64 = 0;
pub const TYPE_FORM: i64 = 1;
const TYPE_BACK_FORWARD: i64 = 2;
const TYPE_RELOAD: i64 = 3;
pub const TYPE_OTHER: i64 = -1;

/// Something the app asked the view to load.
#[derive(Clone, Default)]
pub struct Load {
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    /// A document given by the app, with its content type; `url` is its base address.
    pub content: Option<(String, Vec<u8>)>,
}

impl Load {
    pub fn content(base: String, mime: String, bytes: Vec<u8>) -> Load {
        let url = if base.is_empty() { "about:blank".into() } else { base };
        Load { url, content: Some((mime, bytes)), ..Default::default() }
    }
    fn is_get(&self) -> bool {
        self.method.is_empty() || self.method.eq_ignore_ascii_case("GET")
    }
    /// Does the browser need to be told more than the address?
    fn needs_intercept(&self) -> bool {
        is_http(&self.url) && (self.content.is_some() || self.body.is_some() || !self.is_get() || !self.headers.is_empty())
    }
    /// The address to open: documents without a web address travel in a `data:` URL.
    fn address(&self, javascript: bool) -> String {
        let Some((mime, bytes)) = self.content.as_ref().filter(|_| !is_http(&self.url)) else { return self.url.clone() };
        let mut head = String::new();
        if mime.starts_with("text/html") {
            if self.url != "about:blank" {
                head = format!("<base href=\"{}\">", self.url.replace('&', "&amp;").replace('"', "&quot;"));
            }
            if !javascript {
                head += &format!("<meta http-equiv=\"{}\" content=\"{}\">", NO_SCRIPTS.0, NO_SCRIPTS.1);
            }
        }
        format!("data:{};base64,{}", mime.replace(' ', ""), base64_encode(&with_head(bytes, &head), 0))
    }
}

/// A content security policy that switches off a page's own scripts, for the preferences.
const NO_SCRIPTS: (&str, &str) = ("Content-Security-Policy", "script-src 'none'");

/// Puts tags at the start of a document, after its doctype: before it, they would change how
/// the whole page is laid out.
fn with_head(html: &[u8], tags: &str) -> Vec<u8> {
    let start = html.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(0);
    let doctype = html.get(start..start + 9).is_some_and(|d| d.eq_ignore_ascii_case(b"<!doctype"));
    let at = if doctype { html.iter().position(|&b| b == b'>').map_or(0, |i| i + 1) } else { 0 };
    [&html[..at], tags.as_bytes(), &html[at..]].concat()
}

/// How a navigation that the app started is carried out once the delegate agrees.
#[derive(Clone)]
enum Command {
    Load(Load),
    Reload { ignore_cache: bool },
    Traverse(i64),
}

#[derive(Default)]
pub struct Navigation {
    /// Installed intercept, and whether one is wanted for the delegate.
    pub intercept: Option<String>,
    delegate_decides: bool,
    /// The current `WKNavigation` (retained) and the browser's id for it.
    object: usize,
    id: String,
    phase: Phase,
    /// The app started the navigation the browser has not reported yet.
    expected: bool,
    /// What to add to the first request of that navigation.
    load: Option<Load>,
    /// The address to show for the current navigation, when it differs from the browser's.
    shown_url: Option<String>,
    /// The page started it (a link, a form, a script) rather than the app.
    by_page: bool,
    /// It stays in place in the history (reload, back, forward).
    in_place: bool,
    /// A server has answered (or none is needed): what gets committed is the page itself and
    /// not the browser's error page.
    answered: bool,
    /// Navigations that were cancelled: their failure is not news.
    cancelled: HashSet<String>,
    clicked: Option<(ui::Click, Instant)>,
    /// Position in and length of the history, and the length the page last reported.
    index: i64,
    count: i64,
    js_length: i64,
}

#[derive(Default, Clone, Copy, PartialEq, Debug)]
enum Phase {
    #[default]
    Idle,
    /// The delegate has not decided yet.
    Deciding,
    Provisional,
    Committed,
}

impl Navigation {
    pub fn release(&mut self) {
        objc_release(std::mem::take(&mut self.object) as Id);
    }
}

// ----- addresses -----

pub struct Url {
    pub scheme: String,
    pub host: String,
    pub port: Option<u16>,
}

pub fn split_url(u: &str) -> Option<Url> {
    let (scheme, rest) = u.split_once(':')?;
    let authority = rest.strip_prefix("//").map(|r| r.split(['/', '?', '#']).next().unwrap_or_default()).unwrap_or_default();
    let host_port = authority.rsplit('@').next().unwrap_or_default();
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) if p.bytes().all(|b| b.is_ascii_digit()) => (h, p.parse().ok()),
        _ => (host_port, None),
    };
    Some(Url { scheme: scheme.to_ascii_lowercase(), host: host.to_owned(), port })
}

fn is_http(u: &str) -> bool {
    matches!(split_url(u).as_ref().map(|u| u.scheme.as_str()), Some("http" | "https"))
}

/// Resolves a `Location` header.
fn resolve(base: &str, location: &str) -> String {
    let u = send(cls("NSURL"), "URLWithString:relativeToURL:", &[ns(location) as usize, url(base) as usize]);
    let abs = if u.is_null() { NIL } else { send(u, "absoluteString", &[]) };
    if abs.is_null() { location.to_owned() } else { text(abs) }
}

// ----- delegate -----

fn tell_delegate(v: &View, sel: &str, more: &[Id]) {
    let d = v.navigation_delegate();
    if responds(d, sel) {
        let mut args = vec![v.obj.id() as usize];
        args.extend(more.iter().map(|&a| a as usize));
        send(d, sel, &args);
    }
}

pub struct Action {
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub kind: i64,
    pub click: Option<ui::Click>,
    /// For a new window, there is no target frame.
    pub new_window: bool,
}

impl Action {
    fn of(url: &str, kind: i64) -> Action {
        Action { url: url.into(), method: "GET".into(), headers: Vec::new(), body: None, kind, click: None, new_window: false }
    }
}

fn request_object(a: &Action) -> Id {
    let r = send(cls("NSMutableURLRequest"), "requestWithURL:", &[url(&a.url) as usize]);
    if !a.method.is_empty() {
        send(r, "setHTTPMethod:", &[ns(&a.method) as usize]);
    }
    for (k, v) in &a.headers {
        send(r, "setValue:forHTTPHeaderField:", &[ns(v) as usize, ns(k) as usize]);
    }
    if let Some(b) = &a.body {
        send(r, "setHTTPBody:", &[auto(nsdata_from_bytes(b)) as usize]);
    }
    r
}

pub fn action_object(v: &View, a: &Action) -> Id {
    let o = auto(class_createInstance(get_class("WKNavigationAction"), 0));
    let current = v.state().shown.url.clone();
    store(o, "request", Kind::Strong, request_object(a) as u64);
    store(o, "navigationType", Kind::Int, a.kind as u64);
    let source = ui::frame_object(v, true, &current, None);
    store(o, "sourceFrame", Kind::Strong, source as u64);
    if !a.new_window {
        store(o, "targetFrame", Kind::Strong, source as u64);
    }
    if let Some(c) = &a.click {
        store(o, "modifierFlags", Kind::Int, c.modifiers);
        store(o, "buttonNumber", Kind::Int, c.button);
    }
    o
}

const ACTION: &str = "webView:decidePolicyForNavigationAction:decisionHandler:";
const ACTION_PREFERENCES: &str = "webView:decidePolicyForNavigationAction:preferences:decisionHandler:";
const RESPONSE: &str = "webView:decidePolicyForNavigationResponse:decisionHandler:";
const POLICY_ALLOW: u64 = 1;

/// Puts a navigation to the delegate; `then` runs on the main thread with its decision.
/// (Turning a navigation into a download is not available and counts as a cancellation.)
pub fn decide(v: &Arc<View>, a: Action, then: impl FnOnce(&Arc<View>, bool) + Send + 'static) {
    let d = v.navigation_delegate();
    let (with_preferences, plain) = (responds(d, ACTION_PREFERENCES), responds(d, ACTION));
    if !with_preferences && !plain {
        return then(v, true);
    }
    let me = v.clone();
    let answer = answer_block(if with_preferences { 2 } else { 1 }, &[0], move |r| {
        let allowed = r[0] == POLICY_ALLOW;
        me.on_main(move |v| then(v, allowed));
    });
    let (view, action) = (v.obj.id() as usize, action_object(v, &a) as usize);
    if with_preferences {
        let p = send(send(v.obj.id(), "configuration", &[]), "defaultWebpagePreferences", &[]);
        send(d, ACTION_PREFERENCES, &[view, action, p as usize, answer as usize]);
    } else {
        send(d, ACTION, &[view, action, answer as usize]);
    }
}

pub fn delegate_changed(v: &Arc<View>) {
    let d = v.navigation_delegate();
    let decides = responds(d, ACTION) || responds(d, ACTION_PREFERENCES) || responds(d, RESPONSE);
    let changed = std::mem::replace(&mut v.state().nav.delegate_decides, decides) != decides;
    if changed {
        v.run(|v| {
            if v.state().page.is_some() {
                report(sync_intercept(v));
            }
        });
    }
}

/// Adds or removes the browser's request intercept as needed (view thread).
pub fn sync_intercept(v: &Arc<View>) -> Result<(), String> {
    let (page, have, want) = {
        let s = v.state();
        let load = s.nav.load.as_ref().is_some_and(Load::needs_intercept);
        (s.page.clone(), s.nav.intercept.clone(), s.nav.delegate_decides || load || !v.javascript)
    };
    let Some(p) = page else { return Ok(()) };
    match (have, want) {
        (None, true) => {
            let params = Json::obj().with("phases", vec!["beforeRequestSent", "responseStarted"]).with("contexts", vec![p.context.clone()]);
            let id = p.session.bidi.call("network.addIntercept", params)?.str_of("intercept");
            v.state().nav.intercept = Some(id);
        }
        (Some(id), false) => {
            v.state().nav.intercept = None;
            p.session.bidi.call("network.removeIntercept", Json::obj().with("intercept", id))?;
        }
        _ => {}
    }
    Ok(())
}

// ----- navigations started by the app -----

/// The new `WKNavigation`, autoreleased for the caller.
fn begin_command(v: &Arc<View>, c: Command, a: Action) -> Id {
    let nav = class_createInstance(get_class("WKNavigation"), 0);
    let object = Obj(objc_retain(nav));
    // As in WebKit, delegates are only called after the method has returned.
    v.on_main(move |v| {
        decide(v, a, move |v, allowed| {
            if !allowed {
                return objc_release(object.id());
            }
            {
                let mut s = v.state();
                s.nav.release();
                s.nav.object = object.id() as usize;
                s.nav.id.clear();
                s.nav.phase = Phase::Deciding;
                s.nav.expected = true;
                s.nav.by_page = false;
                s.nav.in_place = !matches!(c, Command::Load(_));
                s.nav.shown_url = None;
                s.nav.load = None;
                if let Command::Load(l) = &c {
                    s.nav.shown_url = l.content.is_some().then(|| l.url.clone());
                    s.nav.load = Some(l.clone());
                }
            }
            v.run(move |v| {
                if let Err(e) = carry_out(v, &c) {
                    // The browser answers only when the navigation has come to something, and by
                    // then another one may be under way.
                    v.on_main(move |v| {
                        if v.state().nav.object == object.id() as usize {
                            failed(v, &e);
                        }
                    });
                }
            });
        })
    });
    auto(nav)
}

fn carry_out(v: &Arc<View>, c: &Command) -> Result<(), String> {
    let p = ensure(v)?;
    sync_intercept(v)?;
    super::render::sync_viewport(v)?;
    let b = &p.session.bidi;
    let to = context_target(&p.context);
    match c {
        Command::Load(l) => b.call("browsingContext.navigate", to.with("url", l.address(v.javascript)).with("wait", "none")).map(drop),
        Command::Reload { ignore_cache: false } => b.call("browsingContext.reload", to.with("wait", "none")).map(drop),
        Command::Reload { .. } => {
            let cache = |how: &str| b.call("network.setCacheBehavior", Json::obj().with("cacheBehavior", how).with("contexts", vec![p.context.clone()]));
            cache("bypass")?;
            let r = b.call("browsingContext.reload", to.with("wait", "interactive"));
            cache("default")?;
            r.map(drop)
        }
        Command::Traverse(delta) => {
            b.call("browsingContext.traverseHistory", to.with("delta", *delta))?;
            finish_restored_page(v, &p)
        }
    }
}

/// A page kept in memory comes back without loading, so nothing more is reported for it.
fn finish_restored_page(v: &Arc<View>, p: &Page) -> Result<(), String> {
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(50));
        if v.state().nav.phase == Phase::Idle {
            return Ok(()); // it did load
        }
    }
    let state = p.session.bidi.evaluate(&p.context, "[document.readyState, location.href, document.title].join('\\n')")?;
    let state = state.as_str().unwrap_or_default().to_owned();
    let mut parts = state.splitn(3, '\n').map(str::to_owned);
    if parts.next().as_deref() != Some("complete") {
        return Ok(()); // still loading; its events will follow
    }
    let (href, title) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    v.on_main(move |v| {
        if v.state().nav.phase == Phase::Idle {
            return;
        }
        provisional(v, &href);
        committed(v, &href);
        finished(v, &title);
    });
    Ok(())
}

pub fn load(v: &Arc<View>, l: Load) -> Id {
    let mut a = Action::of(&l.url, TYPE_OTHER);
    if !l.method.is_empty() {
        a.method = l.method.clone();
    }
    (a.headers, a.body) = (l.headers.clone(), l.body.clone());
    begin_command(v, Command::Load(l), a)
}
pub fn reload(v: &Arc<View>, ignore_cache: bool) -> Id {
    let u = v.state().shown.url.clone();
    if u.is_empty() { NIL } else { begin_command(v, Command::Reload { ignore_cache }, Action::of(&u, TYPE_RELOAD)) }
}
pub fn traverse(v: &Arc<View>, delta: i64) -> Id {
    let (possible, u) = {
        let s = v.state();
        (if delta < 0 { s.shown.can_go_back } else { s.shown.can_go_forward }, s.shown.url.clone())
    };
    if !possible {
        return NIL;
    }
    v.state().nav.index += delta;
    begin_command(v, Command::Traverse(delta), Action::of(&u, TYPE_BACK_FORWARD))
}
pub fn stop(v: &Arc<View>) {
    v.run(|v| {
        let page = v.state().page.clone();
        if let Some(p) = page {
            stop_page(&p);
        }
    });
}
fn stop_page(p: &Page) {
    let params = Json::obj().with("expression", "window.stop()").with("target", context_target(&p.context)).with("awaitPromise", false);
    p.session.bidi.tell("script.evaluate", params);
}

// ----- events from the browser -----

/// Called on the connection's reader thread.
pub fn event(v: &Arc<View>, name: &str, p: &Json) {
    let ours = v.state().page.clone();
    let Some(page) = ours else { return };
    let network = name.starts_with("network.");
    // Requests for images, scripts and so on pass at once.
    if network && p.at("navigation").is_null() {
        if p.at("isBlocked").as_bool() == Some(true) {
            page.session.bidi.let_through(name, p);
        }
        return;
    }
    let (name, p) = (name.to_owned(), p.clone());
    v.on_main(move |v| handle(v, &page, &name, &p));
}

fn handle(v: &Arc<View>, page: &Page, name: &str, p: &Json) {
    let (id, url) = (p.str_of("navigation"), p.str_of("url"));
    let current = || v.state().nav.id == id;
    match name {
        "browsingContext.navigationStarted" => started(v, page, &id, &url),
        "network.beforeRequestSent" => request(v, page, &id, p),
        "network.responseStarted" => response(v, page, &id, p),
        "network.fetchError" if current() && !v.state().nav.cancelled.contains(&id) => failed(v, &p.str_of("errorText")),
        "browsingContext.navigationCommitted" | "browsingContext.domContentLoaded" if current() => {
            if is_http(&url) && !v.state().nav.answered {
                return; // an error page, or a page from the cache, whose `load` will follow
            }
            committed(v, &url);
            if name == "browsingContext.navigationCommitted" {
                return;
            }
            v.show(|s| s.progress = s.progress.max(0.7));
        }
        "browsingContext.load" if current() => {
            committed(v, &url);
            v.run(|v| {
                let page = v.state().page.clone();
                let info = page.and_then(|p| p.session.bidi.evaluate(&p.context, "history.length + ' ' + document.title").ok());
                let info = info.and_then(|t| t.as_str().map(str::to_owned)).unwrap_or_default();
                let (length, title) = info.split_once(' ').map_or((0, ""), |(l, t)| (l.parse().unwrap_or(0), t));
                let title = title.to_owned();
                super::render::bump(v);
                v.on_main(move |v| {
                    loaded_with_history(v, length);
                    finished(v, &title);
                });
            });
        }
        "browsingContext.navigationFailed" | "browsingContext.navigationAborted" => {
            let forget = v.state().nav.cancelled.remove(&id);
            if current() && !forget {
                failed(v, &p.str_of("message"));
            }
        }
        "browsingContext.fragmentNavigated" | "browsingContext.historyUpdated" => same_document(v, &url),
        "browsingContext.contextDestroyed" => {
            v.state().page = None;
            let d = v.ui_delegate();
            if responds(d, "webViewDidClose:") {
                send(d, "webViewDidClose:", &[v.obj.id() as usize]);
            }
        }
        DISCONNECTED => {
            v.state().page = None;
            v.show(|s| s.loading = false);
            tell_delegate(v, "webViewWebContentProcessDidTerminate:", &[]);
        }
        _ => ui::event(v, page, name, p),
    }
}

pub fn clicked(v: &View, c: ui::Click) {
    v.state().nav.clicked = Some((c, Instant::now()));
}

/// The click on a link to `url` that has just happened, if one did.
pub fn take_click(v: &View, url: &str) -> Option<ui::Click> {
    let clicked = v.state().nav.clicked.take();
    clicked.filter(|(c, at)| at.elapsed() < Duration::from_secs(2) && c.url == url).map(|(c, _)| c)
}

/// The kind of a navigation the page started, with the click that caused it.
fn page_action(v: &View, url: &str, method: &str) -> Action {
    let mut a = Action::of(url, TYPE_OTHER);
    a.method = method.to_owned();
    a.click = take_click(v, url);
    if a.click.is_some() {
        a.kind = TYPE_LINK;
    }
    if method == "POST" {
        a.kind = TYPE_FORM;
    }
    a
}

/// Notes the navigation the browser is on, when it is a new one.
fn enter(v: &View, id: &str) {
    let mut s = v.state();
    if s.nav.id == id && !id.is_empty() {
        return;
    }
    s.nav.id = id.to_owned();
    s.nav.answered = false;
    if std::mem::take(&mut s.nav.expected) {
        return;
    }
    s.nav.release();
    s.nav.object = class_createInstance(get_class("WKNavigation"), 0) as usize;
    s.nav.phase = Phase::Deciding;
    s.nav.by_page = true;
    (s.nav.in_place, s.nav.load, s.nav.shown_url) = (false, None, None);
}

fn started(v: &Arc<View>, page: &Page, id: &str, url: &str) {
    if v.state().nav.cancelled.contains(id) {
        return;
    }
    enter(v, id);
    let (by_page, held) = {
        let s = v.state();
        (s.nav.by_page, s.nav.intercept.is_some() && is_http(url))
    };
    if !by_page {
        return provisional(v, url);
    }
    if held || v.state().nav.phase != Phase::Deciding {
        return; // decided when its request arrives, or already
    }
    let (page, id, target) = (page.clone(), id.to_owned(), url.to_owned());
    let a = page_action(v, url, "GET");
    decide(v, a, move |v, allowed| {
        if v.state().nav.id != id {
            return;
        }
        if allowed {
            return provisional(v, &target);
        }
        cancel(v, &id);
        stop_page(&page);
    });
}

fn cancel(v: &View, id: &str) {
    {
        let mut s = v.state();
        s.nav.cancelled.insert(id.to_owned());
        s.nav.phase = Phase::Idle;
    }
    v.show(|s| s.loading = false);
}

fn blocked(p: &Json) -> bool {
    p.at("isBlocked").as_bool() == Some(true)
}

fn request(v: &Arc<View>, page: &Page, id: &str, p: &Json) {
    let request = p.at("request");
    let (url, handle) = (request.str_of("url"), request.str_of("request"));
    let redirects = p.at("redirectCount").as_i64().unwrap_or(0);
    enter(v, id);
    if redirects > 0 {
        tell_delegate(v, "webView:didReceiveServerRedirectForProvisionalNavigation:", &[v.state().nav.object as Id]);
    }
    let load = v.state().nav.load.take();
    if !blocked(p) {
        return;
    }
    if let Some(l) = load.filter(|_| redirects == 0) {
        supply(page, &handle, &l, headers_of(request), v.javascript);
        return v.run(|v| report(sync_intercept(v)));
    }
    let undecided = {
        let s = v.state();
        s.nav.by_page && s.nav.phase == Phase::Deciding
    };
    if !undecided && redirects == 0 {
        return page.session.bidi.let_through("network.beforeRequestSent", p);
    }
    let (page, id, p) = (page.clone(), id.to_owned(), p.clone());
    let a = if redirects > 0 { Action::of(&url, TYPE_OTHER) } else { page_action(v, &url, &request.str_of("method")) };
    decide(v, a, move |v, allowed| {
        if allowed {
            if v.state().nav.id == id && redirects == 0 {
                provisional(v, &url);
            }
            return page.session.bidi.let_through("network.beforeRequestSent", &p);
        }
        cancel(v, &id);
        page.session.bidi.tell("network.failRequest", Json::obj().with("request", handle));
    });
}

fn bytes(b: &[u8]) -> Json {
    Json::obj().with("type", "base64").with("value", base64_encode(b, 0))
}
fn header(name: &str, value: &str) -> Json {
    Json::obj().with("name", name).with("value", Json::obj().with("type", "string").with("value", value))
}

/// Completes the first request of a load with what the app specified for it.
fn supply(page: &Page, request: &str, l: &Load, own: Vec<(String, String)>, javascript: bool) {
    let mut params = Json::obj().with("request", request);
    if let Some((mime, content)) = &l.content {
        params.set("statusCode", 200.into());
        params.set("reasonPhrase", "OK".into());
        let mut headers = vec![header("Content-Type", mime)];
        if !javascript {
            headers.push(header(NO_SCRIPTS.0, NO_SCRIPTS.1));
        }
        params.set("headers", headers.into());
        params.set("body", bytes(content));
        return page.session.bidi.tell("network.provideResponse", params);
    }
    if !l.is_get() {
        params.set("method", l.method.as_str().into());
    }
    if let Some(b) = &l.body {
        params.set("body", bytes(b));
    }
    if !l.headers.is_empty() {
        // The list replaces the browser's own headers, so it has to contain those too.
        let mut all = own;
        all.retain(|(k, _)| !l.headers.iter().any(|(n, _)| n.eq_ignore_ascii_case(k)));
        all.extend(l.headers.iter().cloned());
        params.set("headers", all.iter().map(|(k, v)| header(k, v)).collect::<Vec<_>>().into());
    }
    page.session.bidi.tell("network.continueRequest", params);
}

fn headers_of(r: &Json) -> Vec<(String, String)> {
    let all = r.at("headers").as_array().cloned().unwrap_or_default();
    all.iter().map(|h| (h.str_of("name"), h.at("value").str_of("value"))).collect()
}

fn response(v: &Arc<View>, page: &Page, id: &str, p: &Json) {
    let r = p.at("response");
    if v.state().nav.id == id {
        v.state().nav.answered = true;
    }
    let headers = headers_of(r);
    let status = r.at("status").as_i64().unwrap_or(0);
    let find = |name: &str| headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone());
    let go_on = |page: &Page, p: &Json| {
        if blocked(p) {
            page.session.bidi.let_through("network.responseStarted", p);
        }
    };
    let fail = |page: &Page, p: &Json| {
        if blocked(p) {
            page.session.bidi.tell("network.failRequest", Json::obj().with("request", p.at("request").str_of("request")));
        } else {
            stop_page(page);
        }
    };
    if (300..400).contains(&status) {
        // The browser cannot follow a redirect to an app's own scheme, which is how sign-in
        // pages hand over their result; the delegate has to see it here.
        let target = find("location").map(|l| resolve(&r.str_of("url"), &l)).filter(|l| !is_http(l));
        let Some(target) = target else { return go_on(page, p) };
        let (page, id, p) = (page.clone(), id.to_owned(), p.clone());
        return decide(v, Action::of(&target, TYPE_OTHER), move |v, allowed| {
            if allowed {
                return go_on(&page, &p);
            }
            cancel(v, &id);
            fail(&page, &p);
        });
    }
    let javascript = v.javascript;
    let accept = move |page: &Page, p: &Json, headers: &[(String, String)]| {
        if javascript || !blocked(p) {
            return go_on(page, p);
        }
        let mut all: Vec<Json> = headers.iter().map(|(k, v)| header(k, v)).collect();
        all.push(header(NO_SCRIPTS.0, NO_SCRIPTS.1));
        let params = Json::obj().with("request", p.at("request").str_of("request")).with("headers", all);
        page.session.bidi.tell("network.continueResponse", params);
    };
    let d = v.navigation_delegate();
    if !responds(d, RESPONSE) {
        return accept(page, p, &headers);
    }
    let o = auto(class_createInstance(get_class("WKNavigationResponse"), 0));
    let (mime, charset) = content_type(&find("content-type").unwrap_or_else(|| r.str_of("mimeType")));
    let dict = auto(nsdict_from_pairs(headers.iter().map(|(k, v)| (ns(k), ns(v))).collect()));
    let length = find("content-length").and_then(|l| l.parse().ok()).unwrap_or(-1);
    let resp = auto(make_http_response(url(&r.str_of("url")), status as isize, dict, &mime, &charset, length));
    store(o, "response", Kind::Strong, resp as u64);
    store(o, "forMainFrame", Kind::Int, 1);
    let attachment = find("content-disposition").is_some_and(|c| c.trim_start().to_ascii_lowercase().starts_with("attachment"));
    store(o, "canShowMIMEType", Kind::Int, (can_show(&mime) && !attachment) as u64);
    let (me, page, id, p) = (v.clone(), page.clone(), id.to_owned(), p.clone());
    let answer = answer_block(1, &[0], move |r| {
        let allowed = r[0] == POLICY_ALLOW;
        me.on_main(move |v| {
            if allowed {
                return accept(&page, &p, &headers);
            }
            v.state().nav.cancelled.insert(id);
            fail(&page, &p);
            end_with_error(v, error("WebKitErrorDomain", 102, "Frame load interrupted", &[]));
        });
    });
    send(d, RESPONSE, &[v.obj.id() as usize, o as usize, answer as usize]);
}

fn content_type(h: &str) -> (String, String) {
    let mut parts = h.split(';').map(str::trim);
    let mime = parts.next().unwrap_or_default().to_ascii_lowercase();
    let charset = parts.find_map(|p| p.to_ascii_lowercase().strip_prefix("charset=").map(|c| c.trim_matches('"').to_owned()));
    (mime, charset.unwrap_or_default())
}

/// Types a browser displays instead of saving.
fn can_show(mime: &str) -> bool {
    let known = ["application/xhtml+xml", "application/xml", "application/json", "application/javascript", "application/pdf", "application/ogg", ""];
    ["text/", "image/", "audio/", "video/"].iter().any(|p| mime.starts_with(p)) || mime.ends_with("+xml") || mime.ends_with("+json") || known.contains(&mime)
}

// ----- the course of a navigation -----

fn object(v: &View) -> Id {
    v.state().nav.object as Id
}

fn shown_url(v: &View, url: &str) -> String {
    v.state().nav.shown_url.clone().unwrap_or_else(|| url.to_owned())
}

fn provisional(v: &Arc<View>, url: &str) {
    if v.state().nav.phase != Phase::Deciding {
        return;
    }
    v.state().nav.phase = Phase::Provisional;
    super::render::bump(v);
    let u = shown_url(v, url);
    v.show(|s| {
        s.loading = true;
        s.progress = 0.1;
        s.url = u;
    });
    tell_delegate(v, "webView:didStartProvisionalNavigation:", &[object(v)]);
}

fn committed(v: &Arc<View>, url: &str) {
    if v.state().nav.phase == Phase::Deciding {
        provisional(v, url);
    }
    if v.state().nav.phase != Phase::Provisional {
        return;
    }
    let (back, forward) = {
        let mut s = v.state();
        let n = &mut s.nav;
        n.phase = Phase::Committed;
        if !n.in_place {
            n.index = if n.count == 0 { 0 } else { n.index + 1 };
            n.count = n.index + 1;
        }
        (n.index > 0, n.index + 1 < n.count)
    };
    let u = shown_url(v, url);
    v.show(|s| {
        s.progress = s.progress.max(0.4);
        s.url = u;
        (s.can_go_back, s.can_go_forward) = (back, forward);
    });
    tell_delegate(v, "webView:didCommitNavigation:", &[object(v)]);
}

fn finished(v: &Arc<View>, title: &str) {
    if v.state().nav.phase != Phase::Committed {
        return;
    }
    v.state().nav.phase = Phase::Idle;
    v.show(|s| {
        s.loading = false;
        s.progress = 1.0;
        s.title = title.to_owned();
    });
    tell_delegate(v, "webView:didFinishNavigation:", &[object(v)]);
}

/// Gecko's error names (in failure messages) as NSURLErrorDomain codes.
fn error_code(message: &str) -> i64 {
    let table = [
        ("UNKNOWN_HOST", NSURL_ERROR_CANNOT_FIND_HOST), ("dnsNotFound", NSURL_ERROR_CANNOT_FIND_HOST),
        ("CONNECTION_REFUSED", NSURL_ERROR_CANNOT_CONNECT_TO_HOST), ("connectionFailure", NSURL_ERROR_CANNOT_CONNECT_TO_HOST),
        ("TIMEOUT", NSURL_ERROR_TIMED_OUT), ("ABORT", NSURL_ERROR_CANCELLED), ("OFFLINE", NSURL_ERROR_NOT_CONNECTED),
        ("REDIRECT_LOOP", NSURL_ERROR_TOO_MANY_REDIRECTS), ("INTERRUPT", NSURL_ERROR_NETWORK_CONNECTION_LOST),
        ("RESET", NSURL_ERROR_NETWORK_CONNECTION_LOST), ("SEC_ERROR", NSURL_ERROR_SERVER_CERTIFICATE_UNTRUSTED),
        ("SSL_ERROR", NSURL_ERROR_SECURE_CONNECTION_FAILED), ("FILE_NOT_FOUND", NSURL_ERROR_FILE_DOES_NOT_EXIST),
        ("UNKNOWN_PROTOCOL", NSURL_ERROR_UNSUPPORTED_URL), ("MALFORMED", NSURL_ERROR_BAD_URL), ("invalid argument", NSURL_ERROR_BAD_URL),
    ];
    table.iter().find(|(n, _)| message.contains(n)).map_or(NSURL_ERROR_UNKNOWN, |t| t.1)
}

fn failed(v: &Arc<View>, message: &str) {
    let u = v.state().shown.url.clone();
    let more = [("NSErrorFailingURLStringKey", ns(&u))];
    end_with_error(v, error("NSURLErrorDomain", error_code(message), message, &more));
}

fn end_with_error(v: &Arc<View>, e: Id) {
    let phase = {
        let mut s = v.state();
        s.nav.expected = false;
        s.nav.load = None;
        std::mem::replace(&mut s.nav.phase, Phase::Idle)
    };
    if phase == Phase::Idle {
        return;
    }
    v.show(|s| s.loading = false);
    let sel = if phase == Phase::Committed { "webView:didFailNavigation:withError:" } else { "webView:didFailProvisionalNavigation:withError:" };
    tell_delegate(v, sel, &[object(v), e]);
}

/// The page's own count shows whether a navigation it made added an entry or replaced the
/// current one (`location.replace`, `location.reload`).
fn loaded_with_history(v: &Arc<View>, length: i64) {
    let replaced = {
        let mut s = v.state();
        let n = &mut s.nav;
        let same = n.by_page && !n.in_place && length == n.js_length && n.index > 0;
        n.js_length = length;
        if same {
            n.index -= 1;
            n.count = n.index + 1;
        }
        same.then_some(n.index > 0)
    };
    if let Some(back) = replaced {
        v.show(|s| (s.can_go_back, s.can_go_forward) = (back, false));
    }
}

/// `pushState`, `replaceState` and jumps within a page.
fn same_document(v: &Arc<View>, url: &str) {
    let u = url.to_owned();
    v.show(|s| s.url = u);
    // Only the length of the history tells an added entry from a replaced one.
    v.run(|v| {
        let page = v.state().page.clone();
        let Some(n) = page.and_then(|p| p.session.bidi.evaluate(&p.context, "history.length").ok()).and_then(|n| n.as_i64()) else { return };
        v.on_main(move |v| {
            let (back, forward) = {
                let mut s = v.state();
                if n > s.nav.js_length {
                    s.nav.index += 1;
                    s.nav.count = s.nav.index + 1;
                }
                s.nav.js_length = n;
                (s.nav.index > 0, s.nav.index + 1 < s.nav.count)
            };
            v.show(|s| (s.can_go_back, s.can_go_forward) = (back, forward));
        });
    });
}

pub fn register() {
    let root = get_class("NSObject");
    props::define_class("WKNavigation", root);
    let a = props::define_class("WKNavigationAction", root);
    props::properties(a, Kind::Strong, &["request", "sourceFrame", "targetFrame"]);
    props::properties(a, Kind::Int, &["navigationType", "modifierFlags", "buttonNumber"]);
    let r = props::define_class("WKNavigationResponse", root);
    property(r, "response", Kind::Strong, None, 0);
    property(r, "forMainFrame", Kind::Int, Some("isForMainFrame"), 0);
    property(r, "canShowMIMEType", Kind::Int, None, 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_and_types() {
        let u = split_url("https://user@example.com:8443/a?b#c").unwrap();
        assert_eq!((u.scheme.as_str(), u.host.as_str(), u.port), ("https", "example.com", Some(8443)));
        assert_eq!(split_url("http://[::1]/").unwrap().host, "[::1]");
        assert!(is_http("HTTP://x/") && !is_http("app://callback?code=1") && !is_http("about:blank"));
        assert_eq!(content_type("Text/HTML; Charset=\"utf-8\""), ("text/html".into(), "utf-8".into()));
        assert!(can_show("image/svg+xml") && !can_show("application/zip"));
        assert_eq!(error_code("Error: NS_ERROR_UNKNOWN_HOST"), -1003);
    }

    #[test]
    fn documents_without_a_web_address_travel_in_a_data_url() {
        let l = Load::content(String::new(), "text/html; charset=utf-8".into(), b"hi".to_vec());
        assert_eq!((l.address(true).as_str(), l.url.as_str(), l.needs_intercept()), ("data:text/html;charset=utf-8;base64,aGk=", "about:blank", false));
        let l = Load::content("https://example.com/a".into(), "text/html".into(), b"hi".to_vec());
        assert_eq!((l.address(true).as_str(), l.needs_intercept()), ("https://example.com/a", true));
        assert_eq!(with_head(b" <!DOCTYPE html><p>", "<base>"), b" <!DOCTYPE html><base><p>");
        assert_eq!(with_head(b"<p>", "<base>"), b"<base><p>");
        assert!(Load { url: "https://x/".into(), headers: vec![("A".into(), "b".into())], ..Default::default() }.needs_intercept());
    }
}
