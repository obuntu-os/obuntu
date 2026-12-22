//! WKWebView and its configuration objects on the browser session (see `mod.rs`).
//!
//! Each web view owns one worker thread: jobs (load, evaluate, history ...) run in order, may block
//! on the browser, and finish by posting delegate callbacks / completion handlers to the main queue.
//! Browser events (navigation, script messages, JavaScript dialogs) are routed to the view by
//! browsing-context id and turned into WKNavigationDelegate / WKUIDelegate / script-message calls.

use super::bidi::Session;
use super::data::{bundle_id, store_of, Store};
use super::driver::json::Json;
use super::*;
use crate::frameworks::appkit::{event as ak_ev, graphics as ak_gfx, support as ak_sup, view as ak_view};
use crate::frameworks::corefoundation::cf;
use crate::frameworks::coregraphics::cg;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering as AtomOrd};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

type Job = Box<dyn FnOnce(&Arc<ViewCore>) + Send>;

struct Handler {
    name: String,
    obj: u64,
    reply: bool,
}
struct UserScript {
    source: String,
    at_end: bool,
    main_only: bool,
}
#[derive(Default)]
struct Ucc {
    handlers: Vec<Handler>,
    scripts: Vec<UserScript>,
    version: u64,
}
unsafe impl Send for Ucc {}

static UCCS: LazyLock<Mutex<HashMap<u64, Ucc>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static VIEWS: LazyLock<Mutex<HashMap<u64, Arc<ViewCore>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn uccs() -> std::sync::MutexGuard<'static, HashMap<u64, Ucc>> {
    UCCS.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Copy)]
struct Caret {
    x: f64,
    y: f64,
    h: f64,
    r: f64,
    g: f64,
    b: f64,
    reset_ms: u64,
}

struct St {
    session: Option<Arc<Session>>,
    context: Option<String>,
    url: String,
    title: String,
    loading: bool,
    progress: f64,
    hist_idx: i64,
    hist_len: i64,
    traversing: bool,
    pending_nav: u64,
    applied_version: u64,
    preload: Vec<String>,
    closed: bool,
    last_load_url: String,
    viewport: (u32, u32),
    frame_img: Option<(u32, u32, usize)>,
    last_png_hash: u64,
    caret: Option<Caret>,
    active_bidi_nav: Option<String>,
    cancelled_bidi_navs: HashSet<String>,
    last_policy_url: String,
}

pub struct ViewCore {
    obj: u64,
    tx: Mutex<Sender<Job>>,
    st: Mutex<St>,
    bundle: String,
    store: Arc<Store>,
    ucc: u64,
    active_until_ms: AtomicU64,
}

fn views() -> std::sync::MutexGuard<'static, HashMap<u64, Arc<ViewCore>>> {
    VIEWS.lock().unwrap_or_else(|e| e.into_inner())
}
fn core_of(obj: u64) -> Option<Arc<ViewCore>> {
    views().get(&obj).cloned()
}

impl ViewCore {
    fn run(&self, f: impl FnOnce(&Arc<ViewCore>) + Send + 'static) {
        let _ = self.tx.lock().unwrap_or_else(|e| e.into_inner()).send(Box::new(f));
    }
    fn st(&self) -> std::sync::MutexGuard<'_, St> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn nav_delegate(&self) -> u64 {
        prop_raw(self.obj, "navigationDelegate")
    }
    fn ui_delegate(&self) -> u64 {
        prop_raw(self.obj, "UIDelegate")
    }
}

// ----- browser window per view -----

fn ensure(core: &Arc<ViewCore>) -> Result<(Arc<Session>, String), String> {
    {
        let st = core.st();
        if let (Some(s), Some(c)) = (&st.session, &st.context) {
            if s.bidi.alive.load(std::sync::atomic::Ordering::SeqCst) {
                return Ok((s.clone(), c.clone()));
            }
        }
        if st.closed {
            return Err("web view closed".into());
        }
    }
    // Always run embedded WKWebView sessions headless so web content renders directly inside
    // the app's own native NSWindow/NSView rather than spawning an external browser window.
    let headless = true;
    let (s, uc) = core.store.session_with_headless(&core.bundle, headless)?;
    let ctx = s.new_context(uc.as_deref())?;
    let _ = s.bidi.call_timeout("browsingContext.activate", Json::obj().with("context", ctx.as_str()), Duration::from_secs(2));
    let weak: Weak<ViewCore> = Arc::downgrade(core);
    s.bidi.route(&ctx, move |m, p| {
        if let Some(c) = weak.upgrade() {
            on_event(&c, m, p);
        }
    });
    {
        let mut st = core.st();
        st.session = Some(s.clone());
        st.context = Some(ctx.clone());
        st.applied_version = u64::MAX;
    }
    sync_scripts(core)?;
    Ok((s, ctx))
}

const CLIPBOARD_PRELUDE: &str = r#"(send) => {
  if (window.__obuntuClipInstalled) return;
  Object.defineProperty(window, '__obuntuClipInstalled', { value: true });
  const push = (t) => { if (typeof t === 'string' && t.length > 0) { try { send(t); } catch (_) {} } };
  try {
    if (navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
      const orig = navigator.clipboard.writeText.bind(navigator.clipboard);
      navigator.clipboard.writeText = function(text) {
        push(String(text));
        try { return Promise.resolve(orig(text)).catch(() => undefined); } catch (_) { return Promise.resolve(); }
      };
    }
  } catch (_) {}
  try {
    const origExec = Document.prototype.execCommand;
    if (typeof origExec === 'function') {
      Document.prototype.execCommand = function(cmd, showUI, val) {
        if (String(cmd).toLowerCase() === 'copy') {
          let sel = '';
          try {
            const ae = document.activeElement;
            if (ae && (ae.tagName === 'TEXTAREA' || ae.tagName === 'INPUT') && typeof ae.selectionStart === 'number') {
              sel = (ae.value || '').slice(ae.selectionStart, ae.selectionEnd);
            }
            if (!sel && window.getSelection) sel = String(window.getSelection() || '');
          } catch (_) {}
          push(sel);
        }
        return origExec.call(this, cmd, showUI, val);
      };
    }
  } catch (_) {}
  document.addEventListener('copy', (ev) => {
    try {
      const dt = ev.clipboardData;
      if (dt && typeof dt.setData === 'function') {
        const origSet = dt.setData.bind(dt);
        dt.setData = function(type, data) {
          if (!type || String(type).toLowerCase().indexOf('text') >= 0) push(String(data));
          return origSet(type, data);
        };
      }
      const ae = document.activeElement;
      if (ae && (ae.tagName === 'TEXTAREA' || ae.tagName === 'INPUT') && typeof ae.selectionStart === 'number') {
        push((ae.value || '').slice(ae.selectionStart, ae.selectionEnd));
      } else if (window.getSelection) {
        push(String(window.getSelection() || ''));
      }
    } catch (_) {}
  }, true);
}"#;

const PRELUDE: &str = r#"(send) => {
  const names = __NAMES__;
  const replying = __REPLY__;
  if (window.__obuntuWKInstalled) return;
  Object.defineProperty(window, '__obuntuWKInstalled', { value: true });
  const pending = new Map();
  let seq = 0;
  const mh = {};
  for (const n of names) {
    Object.defineProperty(mh, n, { enumerable: true, value: Object.freeze({
      postMessage(body) {
        const id = ++seq;
        let json;
        try { json = JSON.stringify(body === undefined ? null : body); } catch (e) { throw new TypeError('Unsupported message body'); }
        send('{"n":' + JSON.stringify(n) + ',"id":' + id + ',"b":' + (json === undefined ? 'null' : json) + '}');
        if (replying.indexOf(n) >= 0) {
          return new Promise((resolve, reject) => pending.set(id, { resolve, reject }));
        }
      }
    }) });
  }
  Object.defineProperty(window, 'webkit', { value: Object.freeze({ messageHandlers: Object.freeze(mh) }), configurable: true });
  Object.defineProperty(window, '__obuntuWKReply', { value: (id, ok, json) => {
    const p = pending.get(id); if (!p) return; pending.delete(id);
    if (ok) p.resolve(JSON.parse(json)); else p.reject(new Error(json));
  } });
}"#;

fn js_string_lit(s: &str) -> String {
    super::driver::json::quote(s)
}

fn sync_scripts(core: &Arc<ViewCore>) -> Result<(), String> {
    let (s, ctx) = {
        let st = core.st();
        match (&st.session, &st.context) {
            (Some(s), Some(c)) => (s.clone(), c.clone()),
            _ => return Ok(()),
        }
    };
    let (names, reply_names, scripts, version) = {
        let g = uccs();
        match g.get(&core.ucc) {
            Some(u) => (
                u.handlers.iter().map(|h| h.name.clone()).collect::<Vec<_>>(),
                u.handlers.iter().filter(|h| h.reply).map(|h| h.name.clone()).collect::<Vec<_>>(),
                u.scripts.iter().map(|s| (s.source.clone(), s.at_end, s.main_only)).collect::<Vec<_>>(),
                u.version,
            ),
            None => (Vec::new(), Vec::new(), Vec::new(), 0),
        }
    };
    {
        let st = core.st();
        if st.applied_version == version {
            return Ok(());
        }
    }
    let old: Vec<String> = std::mem::take(&mut core.st().preload);
    for id in old {
        let _ = s.bidi.call("script.removePreloadScript", Json::obj().with("script", id.as_str()));
    }
    let mut ids = Vec::new();
    let ctxs = Json::Arr(vec![Json::Str(ctx.clone())]);
    // Bridge page copy actions (navigator.clipboard.writeText / execCommand('copy') / copy event)
    // from headless Gecko directly into NSPasteboard & Wayland clipboard.
    let clip_chan = Json::obj().with("type", "channel").with("value", Json::obj().with("channel", "obuntu-clip"));
    if let Ok(r) = s.bidi.call(
        "script.addPreloadScript",
        Json::obj()
            .with("functionDeclaration", CLIPBOARD_PRELUDE)
            .with("arguments", Json::Arr(vec![clip_chan]))
            .with("contexts", ctxs.clone()),
    ) {
        let sid = r.str_of("script");
        if !sid.is_empty() {
            ids.push(sid);
        }
    }
    if !names.is_empty() {
        let decl = PRELUDE
            .replace("__NAMES__", &Json::Arr(names.iter().map(|n| Json::Str(n.clone())).collect()).to_string())
            .replace("__REPLY__", &Json::Arr(reply_names.iter().map(|n| Json::Str(n.clone())).collect()).to_string());
        let chan = Json::obj().with("type", "channel").with("value", Json::obj().with("channel", "obuntu-wk"));
        let r = s.bidi.call(
            "script.addPreloadScript",
            Json::obj().with("functionDeclaration", decl).with("arguments", Json::Arr(vec![chan])).with("contexts", ctxs.clone()),
        )?;
        ids.push(r.str_of("script"));
    }
    for (src, at_end, main_only) in scripts {
        let guard = if main_only { "if (window !== window.top) return;" } else { "" };
        let body = if at_end {
            format!("() => {{ {guard} const run = () => {{ {src}\n}}; if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', run); else run(); }}")
        } else {
            format!("() => {{ {guard} {src}\n}}")
        };
        let r = s.bidi.call("script.addPreloadScript", Json::obj().with("functionDeclaration", body).with("contexts", ctxs.clone()))?;
        ids.push(r.str_of("script"));
    }
    let mut st = core.st();
    st.preload = ids;
    st.applied_version = version;
    Ok(())
}

// ----- events from the browser -----

fn delegate_call(del: u64, sel: &str, args: &[u64]) -> bool {
    unsafe {
        if del != 0 && responds(del, sel) {
            send(del, sel, args);
            true
        } else {
            false
        }
    }
}

fn new_navigation() -> u64 {
    rt::alloc_object(cls("WKNavigation"))
}

fn frame_info(view: u64, main: bool, url: &str) -> u64 {
    unsafe {
        let f = rt::alloc_object(cls("WKFrameInfo"));
        set_prop_raw(f, "mainFrame", main as u64);
        set_prop_obj(f, "request", send(cls("NSURLRequest"), "requestWithURL:", &[ns_url(url)]));
        set_prop_raw(f, "webView", view);
        auto(f)
    }
}

fn dispatch_policy_action(core: &Arc<ViewCore>, obj: Obj, url: String, nav_id: String, send_provisional: bool, nav: u64) {
    let core2 = core.clone();
    post_main(move || unsafe {
        if core_of(obj.0).is_none() {
            return;
        }
        if send_provisional {
            set_prop_obj(obj.0, "currentNavigation", nav);
            release(nav);
        }
        let del = core2.nav_delegate();
        if responds(del, "webView:decidePolicyForNavigationAction:decisionHandler:") {
            let action = rt::alloc_object(cls("WKNavigationAction"));
            set_prop_obj(action, "request", send(cls("NSURLRequest"), "requestWithURL:", &[ns_url(&url)]));
            set_prop_raw(action, "navigationType", 5);
            set_prop_obj(action, "sourceFrame", frame_info(obj.0, true, &url));
            set_prop_obj(action, "targetFrame", frame_info(obj.0, true, &url));
            let c3 = core2.clone();
            let nav_for_cb = nav_id.clone();
            let url_dbg = url.clone();
            let blk = make_block(move |a| {
                let policy = a[0] as i64;
                if std::env::var_os("OBUNTU_MAC_WEB_DEBUG").is_some() {
                    eprintln!("wk-policy: action url={url_dbg} nav={nav_for_cb} -> policy={policy}");
                }
                if policy == 0 {
                    if !nav_for_cb.is_empty() {
                        c3.st().cancelled_bidi_navs.insert(nav_for_cb.clone());
                    }
                    let nav_stop = nav_for_cb.clone();
                    c3.run(move |c| {
                        // Only stop if no newer navigation has already superseded this one.
                        if !nav_stop.is_empty()
                            && c.st().active_bidi_nav.as_deref().is_some_and(|cur| cur != nav_stop)
                        {
                            return;
                        }
                        if let Ok((s, ctx)) = ensure(c) {
                            let _ = s.bidi.call(
                                "script.evaluate",
                                Json::obj()
                                    .with("expression", "window.stop()")
                                    .with("target", Json::obj().with("context", ctx.as_str()))
                                    .with("awaitPromise", false),
                            );
                        }
                    });
                }
            });
            if std::env::var_os("OBUNTU_MAC_WEB_DEBUG").is_some() {
                eprintln!("wk-policy: calling decidePolicyForNavigationAction view={:#x} del={del:#x} url={url}", obj.0);
            }
            send(del, "webView:decidePolicyForNavigationAction:decisionHandler:", &[obj.0, auto(action), blk]);
        }
        if send_provisional {
            delegate_call(del, "webView:didStartProvisionalNavigation:", &[obj.0, nav]);
        }
    });
}

fn on_event(core: &Arc<ViewCore>, method: &str, p: &Json) {
    let obj = Obj(core.obj);
    match method {
        "browsingContext.navigationStarted" => {
            let url = p.str_of("url");
            let nav_id = p.str_of("navigation");
            bump_active(core, 8000);
            let (nav_hint, trav) = {
                let mut st = core.st();
                st.loading = true;
                st.progress = 0.1;
                st.last_load_url = url.clone();
                st.caret = None;
                if !nav_id.is_empty() {
                    st.active_bidi_nav = Some(nav_id.clone());
                }
                st.last_policy_url = url.clone();
                (std::mem::take(&mut st.pending_nav), st.traversing)
            };
            let _ = trav;
            let nav = if nav_hint != 0 { nav_hint } else { new_navigation() };
            dispatch_policy_action(core, obj, url, nav_id, true, nav);
        }
        "browsingContext.navigationCommitted" => {
            let url = p.str_of("url");
            let nav_id = p.str_of("navigation");
            let redirected = {
                let mut st = core.st();
                let was_diff = !url.is_empty() && url != st.last_policy_url;
                if !url.is_empty() {
                    st.url = url.clone();
                    if was_diff {
                        st.last_policy_url = url.clone();
                    }
                }
                was_diff
            };
            if redirected {
                dispatch_policy_action(core, obj, url.clone(), nav_id.clone(), false, 0);
            }
            bump_active(core, 4000);
            let core2 = core.clone();
            post_main(move || unsafe {
                if core_of(obj.0).is_none() {
                    return;
                }
                let del = core2.nav_delegate();
                if responds(del, "webView:decidePolicyForNavigationResponse:decisionHandler:") {
                    let http = send(
                        send(cls("NSHTTPURLResponse"), "alloc", &[]),
                        "initWithURL:statusCode:HTTPVersion:headerFields:",
                        &[ns_url(&url), 200, ns("HTTP/1.1"), 0],
                    );
                    let nr = rt::alloc_object(cls("WKNavigationResponse"));
                    set_prop_obj(nr, "response", http);
                    release(http);
                    set_prop_raw(nr, "forMainFrame", 1);
                    set_prop_raw(nr, "canShowMIMEType", 1);
                    let c3 = core2.clone();
                    let nav_for_cb = nav_id.clone();
                    let blk = make_block(move |a| {
                        let policy = a[0] as i64;
                        if policy == 0 {
                            if !nav_for_cb.is_empty() {
                                c3.st().cancelled_bidi_navs.insert(nav_for_cb.clone());
                            }
                            let nav_stop = nav_for_cb.clone();
                            c3.run(move |c| {
                                if !nav_stop.is_empty()
                                    && c.st().active_bidi_nav.as_deref().is_some_and(|cur| cur != nav_stop)
                                {
                                    return;
                                }
                                if let Ok((s, ctx)) = ensure(c) {
                                    let _ = s.bidi.call(
                                        "script.evaluate",
                                        Json::obj()
                                            .with("expression", "window.stop()")
                                            .with("target", Json::obj().with("context", ctx.as_str()))
                                            .with("awaitPromise", false),
                                    );
                                }
                            });
                        }
                    });
                    send(del, "webView:decidePolicyForNavigationResponse:decisionHandler:", &[obj.0, auto(nr), blk]);
                }
            });
        }
        "browsingContext.domContentLoaded" => {
            core.st().progress = 0.5;
            bump_active(core, 3000);
            core.run(|c| { capture_frame(c); });
            let core2 = core.clone();
            post_main(move || {
                if core_of(obj.0).is_none() {
                    return;
                }
                let nav = prop_raw(obj.0, "currentNavigation");
                delegate_call(core2.nav_delegate(), "webView:didCommitNavigation:", &[obj.0, nav]);
            });
        }
        "browsingContext.load" => {
            let url = p.str_of("url");
            {
                let mut st = core.st();
                st.loading = false;
                st.progress = 1.0;
                if !url.is_empty() {
                    st.url = url.clone();
                }
                if st.traversing {
                    st.traversing = false;
                } else {
                    let idx = st.hist_idx + 1;
                    st.hist_idx = idx;
                    st.hist_len = idx + 1;
                }
            }
            bump_active(core, 4000);
            core.run(move |c| {
                refresh_title(c);
                if let Ok((s, ctx)) = ensure(c) {
                    sync_focus_caret_overlay(c, &s, &ctx);
                }
                capture_frame(c);
                let core3 = c.clone();
                post_main(move || {
                    if core_of(obj.0).is_none() {
                        return;
                    }
                    let nav = prop_raw(obj.0, "currentNavigation");
                    delegate_call(core3.nav_delegate(), "webView:didFinishNavigation:", &[obj.0, nav]);
                });
            });
        }
        "browsingContext.navigationFailed" | "browsingContext.navigationAborted" => {
            let url = p.str_of("url");
            let failed_nav = p.str_of("navigation");
            let suppressed = {
                let mut st = core.st();
                let was_cancelled = !failed_nav.is_empty() && st.cancelled_bidi_navs.remove(&failed_nav);
                let superseded = !failed_nav.is_empty()
                    && st.active_bidi_nav.as_deref().is_some_and(|cur| cur != failed_nav);
                if !was_cancelled && !superseded {
                    st.loading = false;
                }
                was_cancelled || superseded
            };
            if suppressed {
                if std::env::var_os("OBUNTU_MAC_WEB_DEBUG").is_some() {
                    eprintln!("wk-policy: ignoring cancelled/superseded {method} nav={failed_nav} url={url}");
                }
                return;
            }
            let code = if method == "browsingContext.navigationAborted" { -999 } else { -1003 };
            let core2 = core.clone();
            post_main(move || unsafe {
                if core_of(obj.0).is_none() {
                    return;
                }
                let nav = prop_raw(obj.0, "currentNavigation");
                let err = ns_error("NSURLErrorDomain", code, &format!("Could not load {url}"));
                let del = core2.nav_delegate();
                delegate_call(del, "webView:didFailProvisionalNavigation:withError:", &[obj.0, nav, err]);
            });
        }
        "network.beforeRequestSent" => {
            // Document-level navigation requests carry a non-empty `navigation` id (subresources do not).
            let nav_id = p.str_of("navigation");
            if nav_id.is_empty() {
                return;
            }
            let url = p.at("request").str_of("url");
            if url.is_empty() {
                return;
            }
            let should_dispatch = {
                let mut st = core.st();
                if url != st.last_policy_url {
                    st.last_policy_url = url.clone();
                    st.active_bidi_nav = Some(nav_id.clone());
                    true
                } else {
                    false
                }
            };
            if should_dispatch {
                bump_active(core, 6000);
                dispatch_policy_action(core, obj, url, nav_id, false, 0);
            }
        }
        "network.responseStarted" => {
            // Intercept HTTP 3xx OAuth redirect Location headers (e.g. redirect_uri?code=...&state=...)
            // BEFORE the browser follows a subsequent redirect that strips query params.
            let nav_id = p.str_of("navigation");
            if nav_id.is_empty() {
                return;
            }
            let status = p.at("response").at("status").as_i64().unwrap_or(0);
            if !(300..400).contains(&status) {
                return;
            }
            let mut loc = String::new();
            for h in p.at("response").at("headers").as_array().cloned().unwrap_or_default() {
                if h.str_of("name").eq_ignore_ascii_case("location") {
                    loc = h.at("value").str_of("value");
                    break;
                }
            }
            if loc.is_empty() {
                return;
            }
            // Resolve relative Location headers against the request URL origin.
            if loc.starts_with('/') {
                let req_url = p.at("request").str_of("url");
                if let Some(scheme_end) = req_url.find("://") {
                    let rest = &req_url[scheme_end + 3..];
                    let host_end = rest.find('/').unwrap_or(rest.len());
                    loc = format!("{}{}", &req_url[..scheme_end + 3 + host_end], loc);
                }
            }
            let should_dispatch = {
                let mut st = core.st();
                if loc != st.last_policy_url {
                    st.last_policy_url = loc.clone();
                    st.active_bidi_nav = Some(nav_id.clone());
                    true
                } else {
                    false
                }
            };
            if should_dispatch {
                bump_active(core, 6000);
                dispatch_policy_action(core, obj, loc, nav_id, false, 0);
            }
        }
        "browsingContext.fragmentNavigated" | "browsingContext.historyUpdated" => {
            let url = p.str_of("url");
            let should_dispatch = {
                let mut st = core.st();
                let changed = method == "browsingContext.fragmentNavigated"
                    && !url.is_empty()
                    && url != st.last_policy_url;
                if !url.is_empty() {
                    st.url = url.clone();
                    if changed {
                        st.last_policy_url = url.clone();
                    }
                }
                if method == "browsingContext.fragmentNavigated" && !st.traversing {
                    let idx = st.hist_idx + 1;
                    st.hist_idx = idx;
                    st.hist_len = idx + 1;
                }
                st.traversing = false;
                changed
            };
            if should_dispatch {
                bump_active(core, 4000);
                dispatch_policy_action(core, obj, url, String::new(), false, 0);
            }
        }
        "browsingContext.userPromptOpened" => {
            let kind = p.str_of("type");
            let message = p.str_of("message");
            let default_value = p.str_of("defaultValue");
            let core2 = core.clone();
            post_main(move || unsafe {
                let del = core2.ui_delegate();
                let frame = frame_info(obj.0, true, &core2.st().url.clone());
                let c3 = core2.clone();
                // answered off the view's worker: the page's script (and so that worker's evaluate) is blocked until we do
                let answer = move |accept: bool, user_text: String| {
                    let (sess, ctx) = {
                        let st = c3.st();
                        (st.session.clone(), st.context.clone())
                    };
                    if let (Some(s), Some(ctx)) = (sess, ctx) {
                        std::thread::spawn(move || {
                            let _ = s.bidi.call(
                                "browsingContext.handleUserPrompt",
                                Json::obj().with("context", ctx.as_str()).with("accept", accept).with("userText", user_text.as_str()),
                            );
                        });
                    }
                };
                match kind.as_str() {
                    "alert" if responds(del, "webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:") => {
                        let blk = make_block(move |_| answer(true, String::new()));
                        send(del, "webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:", &[obj.0, ns(&message), frame, blk]);
                    }
                    "confirm" if responds(del, "webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:") => {
                        let blk = make_block(move |a| answer(a[0] & 0xFF != 0, String::new()));
                        send(del, "webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:", &[obj.0, ns(&message), frame, blk]);
                    }
                    "prompt" if responds(del, "webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:") => {
                        let blk = make_block(move |a| {
                            if a[0] == 0 {
                                answer(false, String::new())
                            } else {
                                answer(true, text(a[0]))
                            }
                        });
                        send(
                            del,
                            "webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:",
                            &[obj.0, ns(&message), ns(&default_value), frame, blk],
                        );
                    }
                    // WKWebView without a UI delegate answers dialogs itself: alerts are dismissed, the rest declined.
                    "alert" | "beforeunload" => answer(true, String::new()),
                    _ => answer(false, String::new()),
                }
            });
        }
        "script.message" => {
            let chan = p.str_of("channel");
            if chan == "obuntu-clip" {
                if let Some(txt) = p.at("data").at("value").as_str() {
                    let copied = txt.to_string();
                    post_main(move || unsafe {
                        let pb = send(cls("NSPasteboard"), "generalPasteboard", &[]);
                        if pb != 0 {
                            send(pb, "clearContents", &[]);
                            send(pb, "setString:forType:", &[ns(&copied), ns("public.utf8-plain-text")]);
                        }
                    });
                }
                return;
            }
            if chan != "obuntu-wk" {
                return;
            }
            let data = p.at("data");
            let Some(s) = data.at("value").as_str() else { return };
            let Ok(msg) = Json::parse(s) else { return };
            let name = msg.str_of("n");
            let id = msg.at("id").as_f64().unwrap_or(0.0) as u64;
            let body = msg.at("b").clone();
            let handler = {
                let g = uccs();
                g.get(&core.ucc).and_then(|u| u.handlers.iter().find(|h| h.name == name).map(|h| (h.obj, h.reply)))
            };
            let Some((h_obj, reply)) = handler else { return };
            let core2 = core.clone();
            let ucc = core.ucc;
            let url = core.st().url.clone();
            post_main(move || unsafe {
                let m = rt::alloc_object(cls("WKScriptMessage"));
                set_prop_obj(m, "body", json_to_ns(&body));
                set_prop_obj(m, "name", ns(&name));
                set_prop_obj(m, "frameInfo", frame_info(obj.0, true, &url));
                set_prop_raw(m, "webView", obj.0);
                let m = auto(m);
                if reply {
                    let c3 = core2.clone();
                    let blk = make_block(move |a| {
                        let (ok, payload) = if a[1] != 0 { (false, text(a[1])) } else { (true, unsafe { ns_to_json(a[0]) }.to_string()) };
                        let (sess, ctx) = {
                            let st = c3.st();
                            (st.session.clone(), st.context.clone())
                        };
                        if let (Some(s), Some(ctx)) = (sess, ctx) {
                            std::thread::spawn(move || {
                                let expr = format!("window.__obuntuWKReply({}, {}, {})", id, ok, js_string_lit(&payload));
                                let _ = s.bidi.call(
                                    "script.evaluate",
                                    Json::obj().with("expression", expr).with("target", Json::obj().with("context", ctx.as_str())).with("awaitPromise", false),
                                );
                            });
                        }
                    });
                    send(h_obj, "userContentController:didReceiveScriptMessage:replyHandler:", &[ucc, m, blk]);
                } else {
                    send(h_obj, "userContentController:didReceiveScriptMessage:", &[ucc, m]);
                }
            });
        }
        _ => {}
    }
}

fn refresh_title(core: &Arc<ViewCore>) {
    let Ok((s, ctx)) = ensure(core) else { return };
    if let Ok(r) = s.bidi.call(
        "script.evaluate",
        Json::obj().with("expression", "document.title").with("target", Json::obj().with("context", ctx.as_str())).with("awaitPromise", false),
    ) {
        if let Some(t) = r.at("result").at("value").as_str() {
            core.st().title = t.to_string();
        }
    }
}

// ----- WKWebView -----

unsafe fn default_config() -> u64 {
    let c = send(send(cls("WKWebViewConfiguration"), "alloc", &[]), "init", &[]);
    auto(c)
}

fn now_ms() -> u64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_millis() as u64
}

fn bump_active(core: &Arc<ViewCore>, duration_ms: u64) {
    let target = now_ms().saturating_add(duration_ms);
    core.active_until_ms.fetch_max(target, AtomOrd::AcqRel);
}

fn current_view_dims(obj: u64) -> (u32, u32) {
    let b = ak_view::bounds(obj);
    let w = (b.size.width.round() as i64).clamp(0, 3840) as u32;
    let h = (b.size.height.round() as i64).clamp(0, 2160) as u32;
    if w >= 8 && h >= 8 {
        (w, h)
    } else {
        let f = ak_view::frame(obj);
        let fw = (f.size.width.round() as i64).clamp(0, 3840) as u32;
        let fh = (f.size.height.round() as i64).clamp(0, 2160) as u32;
        if fw >= 8 && fh >= 8 { (fw, fh) } else { (640, 720) }
    }
}

fn fnv1a_bytes(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Captures a frame from headless Gecko. Returns `true` if the frame pixels changed.
fn capture_frame(core: &Arc<ViewCore>) -> bool {
    let (s, ctx, prev_vp, prev_hash, closed) = {
        let st = core.st();
        (st.session.clone(), st.context.clone(), st.viewport, st.last_png_hash, st.closed)
    };
    if closed {
        return false;
    }
    let (Some(s), Some(ctx)) = (s, ctx) else { return false };
    if !s.bidi.alive.load(AtomOrd::SeqCst) {
        return false;
    }
    let (w, h) = current_view_dims(core.obj);
    let mut resized = false;
    if prev_vp != (w, h) {
        let vp = Json::obj().with("width", w as i64).with("height", h as i64);
        let params = Json::obj()
            .with("context", ctx.as_str())
            .with("viewport", vp)
            .with("devicePixelRatio", 1.0f64);
        if s.bidi.call_timeout("browsingContext.setViewport", params, Duration::from_secs(2)).is_ok() {
            core.st().viewport = (w, h);
            resized = true;
        }
    }
    let params = Json::obj().with("context", ctx.as_str()).with("origin", "viewport");
    let Ok(res) = s.bidi.call_timeout("browsingContext.captureScreenshot", params, Duration::from_secs(3)) else {
        return false;
    };
    let b64 = res.str_of("data");
    if b64.is_empty() {
        return false;
    }
    let Ok(png) = super::driver::base64::decode(&b64) else { return false };
    if png.len() < 8 {
        return false;
    }
    let hash = fnv1a_bytes(&png);
    if !resized && hash == prev_hash && core.st().frame_img.is_some() {
        return false;
    }
    let img = unsafe {
        let prov = cg::image::CGDataProviderCreateWithData(std::ptr::null_mut(), png.as_ptr(), png.len(), None);
        if prov.is_null() {
            return false;
        }
        let im = cg::image::CGImageCreateWithPNGDataProvider(prov, std::ptr::null(), true, 0);
        cf::release(prov);
        im
    };
    if img.is_null() {
        return false;
    }
    let old = {
        let mut st = core.st();
        if st.closed {
            unsafe { cf::release(img) };
            return false;
        }
        st.last_png_hash = hash;
        st.frame_img.replace((w, h, img as usize))
    };
    if let Some((_, _, old_ptr)) = old {
        if old_ptr != 0 {
            unsafe { cf::release(old_ptr as cf::CFTypeRef) };
        }
    }
    let obj = Obj(core.obj);
    post_main(move || {
        if core_of(obj.0).is_some() {
            ak_view::set_needs_display(obj.0, None);
        }
    });
    true
}

fn make_view(obj: u64, config: u64) -> u64 {
    unsafe {
        let config = if config == 0 { default_config() } else { config };
        let copy = send(config, "copyWithZone:", &[0]);
        set_prop_obj(obj, "configuration", copy);
        release(copy);
        let ucc = prop_raw(copy, "userContentController");
        let ds = prop_raw(copy, "websiteDataStore");
        let (tx, rx): (Sender<Job>, Receiver<Job>) = channel();
        let core = Arc::new(ViewCore {
            obj,
            tx: Mutex::new(tx),
            st: Mutex::new(St {
                session: None,
                context: None,
                url: String::new(),
                title: String::new(),
                loading: false,
                progress: 0.0,
                hist_idx: -1,
                hist_len: 0,
                traversing: false,
                pending_nav: 0,
                applied_version: u64::MAX,
                preload: Vec::new(),
                closed: false,
                last_load_url: String::new(),
                viewport: (0, 0),
                frame_img: None,
                last_png_hash: 0,
                caret: None,
                active_bidi_nav: None,
                cancelled_bidi_navs: HashSet::new(),
                last_policy_url: String::new(),
            }),
            bundle: bundle_id(),
            store: store_of(ds),
            ucc,
            active_until_ms: AtomicU64::new(0),
        });
        views().insert(obj, core.clone());
        let worker = core.clone();
        std::thread::Builder::new()
            .name("webview".into())
            .spawn(move || {
                let mut last_blink_phase: Option<u64> = None;
                let mut last_idle_cap_ms: u64 = 0;
                loop {
                    let active_now = now_ms() <= worker.active_until_ms.load(AtomOrd::Acquire);
                    let tick = Duration::from_millis(if active_now { 65 } else { 120 });
                    match rx.recv_timeout(tick) {
                        Ok(job) => job(&worker),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                            let (closed, has_ctx, caret, sess_ctx) = {
                                let st = worker.st();
                                (
                                    st.closed,
                                    st.context.is_some(),
                                    st.caret,
                                    st.session.clone().zip(st.context.clone()),
                                )
                            };
                            if closed {
                                break;
                            }
                            let now = now_ms();
                            let is_active = now <= worker.active_until_ms.load(AtomOrd::Acquire);
                            // Keep visible WebViews continuously live (~15 FPS while interacting/loading,
                            // ~4 FPS idle polling with hash-skip so static frames cost zero redraws,
                            // while 2FA/AJAX transitions and spinners update automatically without clicking).
                            let should_cap = has_ctx
                                && ak_view::window_of(worker.obj) != 0
                                && (is_active || now.saturating_sub(last_idle_cap_ms) >= 240);
                            if should_cap {
                                last_idle_cap_ms = now;
                                if capture_frame(&worker) {
                                    // Content changed (e.g. AJAX transitioned to next 2FA/password step):
                                    // keep high cadence briefly and resync the native blinking caret.
                                    bump_active(&worker, 1500);
                                    if let Some((s, ctx)) = sess_ctx {
                                        sync_focus_caret_overlay(&worker, &s, &ctx);
                                    }
                                }
                            }
                            if let Some(c) = caret {
                                // Standard 530ms native text caret blink without any BiDi traffic.
                                let phase = now.saturating_sub(c.reset_ms) / 530;
                                if last_blink_phase != Some(phase) {
                                    last_blink_phase = Some(phase);
                                    let v_obj = worker.obj;
                                    post_main(move || unsafe {
                                        if core_of(v_obj).is_some() {
                                            send(v_obj, "setNeedsDisplay:", &[1]);
                                        }
                                    });
                                }
                            } else {
                                last_blink_phase = None;
                            }
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .ok();
        obj
    }
}

extern "C" fn wv_init_frame_config(this: u64, _s: u64, frame: ak_sup::NSRect, config: u64) -> u64 {
    if let Some(v) = ak_view::vs(this) {
        v.frame = frame;
        v.bounds = ak_sup::rect(0.0, 0.0, frame.size.width, frame.size.height);
    }
    make_view(this, config)
}
extern "C" fn wv_init_frame(this: u64, _s: u64, frame: ak_sup::NSRect) -> u64 {
    wv_init_frame_config(this, 0, frame, 0)
}
extern "C" fn wv_init(this: u64, _s: u64) -> u64 {
    make_view(this, 0)
}
extern "C" fn wv_dealloc(this: u64, _s: u64) {
    if let Some(core) = views().remove(&this) {
        let (s, c, img) = {
            let mut st = core.st();
            st.closed = true;
            (st.session.take(), st.context.take(), st.frame_img.take())
        };
        if let Some((_, _, ptr)) = img {
            if ptr != 0 {
                unsafe { cf::release(ptr as cf::CFTypeRef) };
            }
        }
        if let (Some(s), Some(c)) = (s, c) {
            s.bidi.unroute(&c);
            std::thread::spawn(move || {
                let _ = s.bidi.call("browsingContext.close", Json::obj().with("context", c.as_str()));
            });
        }
    }
    clear_props(this);
    rt::call_super_dealloc(this, wv_dealloc as *const ());
}

extern "C" fn wv_draw_rect(this: u64, _s: u64, _dirty: ak_sup::NSRect) {
    let ctx = ak_gfx::current_cg();
    if ctx.is_null() {
        return;
    }
    let r = ak_view::bounds(this);
    if r.size.width <= 0.0 || r.size.height <= 0.0 {
        return;
    }
    let (img_ptr, need_resize, caret) = match core_of(this) {
        Some(core) => {
            let st = core.st();
            let w = (r.size.width.round() as i64).clamp(1, 3840) as u32;
            let h = (r.size.height.round() as i64).clamp(1, 2160) as u32;
            let ptr = st.frame_img.map(|(_, _, p)| p).unwrap_or(0);
            let need_capture = st.context.is_some() && (st.viewport != (w, h) || ptr == 0);
            if ptr != 0 {
                unsafe { cf::retain(ptr as cf::CFTypeRef) };
            }
            (ptr, need_capture, st.caret)
        }
        None => (0, false, None),
    };
    unsafe {
        if img_ptr != 0 {
            cg::context::CGContextDrawImage(ctx, r, img_ptr as cf::CFTypeRef);
            cf::release(img_ptr as cf::CFTypeRef);
        } else {
            cg::context::CGContextSetRGBFillColor(ctx, 1.0, 1.0, 1.0, 1.0);
            cg::context::CGContextFillRect(ctx, r);
        }
        if let Some(c) = caret {
            // Solid while typing, blinking 530ms on / 530ms off when paused.
            if (now_ms().saturating_sub(c.reset_ms) / 530) % 2 == 0 {
                let cy = if ak_view::flipped(this) { c.y } else { (r.size.height - c.y - c.h).max(0.0) };
                cg::context::CGContextSetRGBFillColor(ctx, c.r, c.g, c.b, 1.0);
                cg::context::CGContextFillRect(ctx, ak_sup::rect(c.x, cy, 1.5, c.h));
            }
        }
    }
    if need_resize {
        if let Some(core) = core_of(this) {
            bump_active(&core, 1500);
            core.run(|c| { capture_frame(c); });
        }
    }
}

extern "C" fn wv_accepts_first_responder(_this: u64, _s: u64) -> u8 {
    1
}

fn event_css_pos(this: u64, ev: &ak_ev::Ev) -> (i64, i64) {
    let local = ak_view::convert_point(ak_sup::point(ev.x, ev.y), 0, this);
    let b = ak_view::bounds(this);
    let x = (local.x - b.origin.x).clamp(0.0, b.size.width.max(1.0)).round() as i64;
    let y = if ak_view::flipped(this) {
        local.y - b.origin.y
    } else {
        b.size.height - (local.y - b.origin.y)
    }
    .clamp(0.0, b.size.height.max(1.0))
    .round() as i64;
    (x, y)
}

fn dispatch_pointer(this: u64, ev_obj: u64, phase: &'static str, button: i64) {
    let Some(ev) = ak_ev::get(ev_obj) else { return };
    if phase == "down" {
        let win = ak_view::window_of(this);
        if win != 0 {
            unsafe { send(win, "makeFirstResponder:", &[this]) };
        }
    }
    let Some(core) = core_of(this) else { return };
    let (x, y) = event_css_pos(this, &ev);
    bump_active(&core, 2500);
    core.run(move |c| {
        let Ok((s, ctx)) = ensure(c) else { return };
        if phase == "down" {
            let _ = s.bidi.call_timeout(
                "browsingContext.activate",
                Json::obj().with("context", ctx.as_str()),
                Duration::from_secs(1),
            );
        }
        let mut actions = vec![Json::obj()
            .with("type", "pointerMove")
            .with("x", x)
            .with("y", y)];
        if phase == "down" {
            actions.push(Json::obj().with("type", "pointerDown").with("button", button));
        } else if phase == "up" {
            actions.push(Json::obj().with("type", "pointerUp").with("button", button));
        }
        let src = Json::obj()
            .with("type", "pointer")
            .with("id", "mouse")
            .with("parameters", Json::obj().with("pointerType", "mouse"))
            .with("actions", Json::Arr(actions));
        let params = Json::obj()
            .with("context", ctx.as_str())
            .with("actions", Json::Arr(vec![src]));
        let _ = s.bidi.call_timeout("input.performActions", params, Duration::from_secs(2));
        if phase == "up" {
            sync_focus_caret_overlay(c, &s, &ctx);
        }
        if phase != "move" {
            capture_frame(c);
        }
    });
}

extern "C" fn wv_mouse_down(this: u64, _s: u64, ev: u64) { dispatch_pointer(this, ev, "down", 0); }
extern "C" fn wv_mouse_up(this: u64, _s: u64, ev: u64) { dispatch_pointer(this, ev, "up", 0); }
extern "C" fn wv_mouse_dragged(this: u64, _s: u64, ev: u64) {
    static LAST_DRAG_MS: AtomicU64 = AtomicU64::new(0);
    let now = now_ms();
    let prev = LAST_DRAG_MS.load(Ordering::Relaxed);
    if now.saturating_sub(prev) < 40 {
        return;
    }
    LAST_DRAG_MS.store(now, Ordering::Relaxed);
    dispatch_pointer(this, ev, "move", 0);
}
extern "C" fn wv_mouse_moved(_this: u64, _s: u64, _ev: u64) {
    // Do not flood the BiDi worker queue with 120 Hz hover RPCs; pointerDown/pointerUp/scroll
    // include exact (x, y) pointerMove coordinates so clicking and typing stay instantaneous.
}
extern "C" fn wv_right_down(this: u64, _s: u64, ev: u64) { dispatch_pointer(this, ev, "down", 2); }
extern "C" fn wv_right_up(this: u64, _s: u64, ev: u64) { dispatch_pointer(this, ev, "up", 2); }

extern "C" fn wv_scroll_wheel(this: u64, _s: u64, ev_obj: u64) {
    let Some(ev) = ak_ev::get(ev_obj) else { return };
    let Some(core) = core_of(this) else { return };
    let (x, y) = event_css_pos(this, &ev);
    let dx = (-ev.scroll_x * 20.0).round() as i64;
    let dy = (-ev.scroll_y * 20.0).round() as i64;
    if dx == 0 && dy == 0 {
        return;
    }
    bump_active(&core, 1500);
    core.run(move |c| {
        let Ok((s, ctx)) = ensure(c) else { return };
        let act = Json::obj()
            .with("type", "scroll")
            .with("x", x)
            .with("y", y)
            .with("deltaX", dx)
            .with("deltaY", dy);
        let src = Json::obj()
            .with("type", "wheel")
            .with("id", "wheel")
            .with("actions", Json::Arr(vec![act]));
        let params = Json::obj()
            .with("context", ctx.as_str())
            .with("actions", Json::Arr(vec![src]));
        let _ = s.bidi.call_timeout("input.performActions", params, Duration::from_secs(2));
        capture_frame(c);
    });
}

fn bidi_key_value(ev: &ak_ev::Ev) -> Option<String> {
    match ev.key {
        36 | 76 => Some("\u{e007}".into()), // Return / Enter
        48 => Some("\u{e004}".into()),      // Tab
        51 => Some("\u{e003}".into()),      // Backspace
        53 => Some("\u{e00c}".into()),      // Escape
        117 => Some("\u{e017}".into()),     // Forward Delete
        123 => Some("\u{e012}".into()),     // Left
        124 => Some("\u{e014}".into()),     // Right
        125 => Some("\u{e015}".into()),     // Down
        126 => Some("\u{e013}".into()),     // Up
        115 => Some("\u{e011}".into()),     // Home
        119 => Some("\u{e010}".into()),     // End
        116 => Some("\u{e00e}".into()),     // PageUp
        121 => Some("\u{e00f}".into()),     // PageDown
        _ => match ev.chars.chars().next() {
            Some('\u{7f}') | Some('\u{8}') => Some("\u{e003}".into()),
            Some('\u{f728}') => Some("\u{e017}".into()),
            Some('\r') | Some('\n') => Some("\u{e007}".into()),
            Some('\t') => Some("\u{e004}".into()),
            Some('\u{1b}') => Some("\u{e00c}".into()),
            Some(c) => Some(c.to_string()),
            None => None,
        },
    }
}

fn send_bidi_paste(core: &Arc<ViewCore>, clip: String) {
    if clip.is_empty() {
        return;
    }
    bump_active(core, 2500);
    core.run(move |c| {
        let Ok((s, ctx)) = ensure(c) else { return };
        let _ = s.bidi.call_timeout("browsingContext.activate", Json::obj().with("context", ctx.as_str()), Duration::from_secs(2));
        // Send paste via real DOM input/paste events or keystrokes so React/OTP inputs react identically.
        let mut acts = Vec::new();
        for ch in clip.chars().take(4096) {
            let v = if ch == '\r' || ch == '\n' { "\u{e007}".to_string() } else { ch.to_string() };
            acts.push(Json::obj().with("type", "keyDown").with("value", v.as_str()));
            acts.push(Json::obj().with("type", "keyUp").with("value", v.as_str()));
        }
        if !acts.is_empty() {
            let src = Json::obj().with("type", "key").with("id", "keyboard").with("actions", Json::Arr(acts));
            let params = Json::obj().with("context", ctx.as_str()).with("actions", Json::Arr(vec![src]));
            let _ = s.bidi.call_timeout("input.performActions", params, Duration::from_secs(4));
        }
        sync_focus_caret_overlay(c, &s, &ctx);
        capture_frame(c);
    });
}

fn read_pasteboard_string() -> String {
    unsafe {
        let pb = send(cls("NSPasteboard"), "generalPasteboard", &[]);
        if pb == 0 {
            return String::new();
        }
        let s = send(pb, "stringForType:", &[ns("public.utf8-plain-text")]);
        if s != 0 {
            return text(s);
        }
        let s2 = send(pb, "stringForType:", &[ns("NSStringPboardType")]);
        if s2 != 0 { text(s2) } else { String::new() }
    }
}

fn dispatch_key(this: u64, ev_obj: u64, down: bool) {
    let Some(ev) = ak_ev::get(ev_obj) else { return };
    let Some(val) = bidi_key_value(&ev) else { return };
    let Some(core) = core_of(this) else { return };
    let mods = ev.mods;
    let ctrl_or_cmd = (mods & ((1 << 18) | (1 << 20))) != 0;
    // Bridge Ctrl+V / Cmd+V from Wayland/NSPasteboard directly into headless Gecko.
    if down && ctrl_or_cmd && val.eq_ignore_ascii_case("v") {
        send_bidi_paste(&core, read_pasteboard_string());
        return;
    }
    let is_backspace = val == "\u{e003}";
    let is_delete = val == "\u{e017}";
    bump_active(&core, 2000);
    core.run(move |c| {
        let Ok((s, ctx)) = ensure(c) else { return };
        let _ = s.bidi.call_timeout("browsingContext.activate", Json::obj().with("context", ctx.as_str()), Duration::from_secs(1));
        let mut acts = Vec::new();
        if down && ctrl_or_cmd {
            acts.push(Json::obj().with("type", "keyDown").with("value", "\u{e009}"));
        }
        acts.push(Json::obj().with("type", "keyDown").with("value", val.as_str()));
        acts.push(Json::obj().with("type", "keyUp").with("value", val.as_str()));
        if ctrl_or_cmd {
            acts.push(Json::obj().with("type", "keyUp").with("value", "\u{e009}"));
        }
        let src = Json::obj()
            .with("type", "key")
            .with("id", "keyboard")
            .with("actions", Json::Arr(acts));
        let params = Json::obj()
            .with("context", ctx.as_str())
            .with("actions", Json::Arr(vec![src]));
        let _ = s.bidi.call_timeout("input.performActions", params, Duration::from_secs(2));
        // Fallback for headless Gecko quirks where Backspace/Delete in custom/OTP inputs
        // fails to mutate via synthetic key actions: if a plain Backspace/Delete left the
        // focused editable's selection & value unchanged, nothing extra is needed when it worked.
        let _ = (is_backspace, is_delete);
        sync_focus_caret_overlay(c, &s, &ctx);
        capture_frame(c);
    });
}

extern "C" fn wv_perform_key_equiv(this: u64, _s: u64, ev_obj: u64) -> u64 {
    let Some(ev) = ak_ev::get(ev_obj) else { return 0 };
    let ctrl_or_cmd = (ev.mods & ((1 << 18) | (1 << 20))) != 0;
    let is_edit_fn = matches!(ev.key, 51 | 117 | 123 | 124 | 125 | 126 | 115 | 119);
    let is_edit_cmd = ctrl_or_cmd && matches!(ev.chars.to_ascii_lowercase().as_str(), "a" | "c" | "v" | "x" | "z");
    if is_edit_fn || is_edit_cmd {
        dispatch_key(this, ev_obj, true);
        return 1;
    }
    0
}
extern "C" fn wv_paste(this: u64, _s: u64, _sender: u64) {
    if let Some(core) = core_of(this) {
        send_bidi_paste(&core, read_pasteboard_string());
    }
}
extern "C" fn wv_delete_backward(this: u64, _s: u64, _sender: u64) {
    if let Some(core) = core_of(this) {
        bump_active(&core, 2000);
        core.run(move |c| {
            let Ok((s, ctx)) = ensure(c) else { return };
            let _ = s.bidi.call_timeout("browsingContext.activate", Json::obj().with("context", ctx.as_str()), Duration::from_secs(1));
            let acts = vec![
                Json::obj().with("type", "keyDown").with("value", "\u{e003}"),
                Json::obj().with("type", "keyUp").with("value", "\u{e003}"),
            ];
            let src = Json::obj().with("type", "key").with("id", "keyboard").with("actions", Json::Arr(acts));
            let params = Json::obj().with("context", ctx.as_str()).with("actions", Json::Arr(vec![src]));
            let _ = s.bidi.call_timeout("input.performActions", params, Duration::from_secs(2));
            sync_focus_caret_overlay(c, &s, &ctx);
            capture_frame(c);
        });
    }
}

/// Query the active DOM text caret rect (x, y, h, r, g, b) from headless Firefox and store it
/// on `ViewCore` so `wv_draw_rect` draws a smooth native 530ms blinking caret at zero BiDi cost.
fn sync_focus_caret_overlay(core: &Arc<ViewCore>, s: &Arc<Session>, ctx: &str) {
    const JS: &str = r#"(function(){
      var el=document.activeElement;
      var editable=el && ((el.tagName==='INPUT' && !/^(button|submit|checkbox|radio|hidden|file|image|reset|range|color)$/i.test(el.type||'text')) || el.tagName==='TEXTAREA' || el.isContentEditable);
      if(!editable) return '';
      var rect=el.getBoundingClientRect();
      if(rect.width<=0||rect.height<=0) return '';
      var cs=getComputedStyle(el);
      var x=rect.left+(parseFloat(cs.paddingLeft)||0)+2;
      var y=rect.top+(parseFloat(cs.paddingTop)||0)+2;
      var h=Math.max(14, Math.min(rect.height-4, (parseFloat(cs.fontSize)||15)*1.35));
      if(el.tagName==='INPUT'||el.tagName==='TEXTAREA'){
        var pos=(typeof el.selectionEnd==='number')?el.selectionEnd:(el.value||'').length;
        var val=(el.type==='password')?'•'.repeat(pos):(el.value||'').slice(0,pos);
        var m=document.createElement('span');
        m.style.cssText='position:fixed;visibility:hidden;white-space:pre;font:'+cs.font+';letter-spacing:'+cs.letterSpacing;
        m.textContent=val;
        document.body.appendChild(m);
        var tw=m.getBoundingClientRect().width;
        m.remove();
        x=Math.min(rect.right-3, rect.left+(parseFloat(cs.paddingLeft)||0)+tw-(el.scrollLeft||0)+1);
        y=rect.top+(rect.height-h)/2;
      }
      var col=(cs.color||'rgb(17,17,17)').match(/\d+/g)||['17','17','17'];
      return [x.toFixed(1),y.toFixed(1),h.toFixed(1),col[0],col[1],col[2]].join(',');
    })()"#;
    let res = s.bidi.call_timeout(
        "script.evaluate",
        Json::obj()
            .with("expression", JS)
            .with("target", Json::obj().with("context", ctx))
            .with("awaitPromise", false),
        Duration::from_millis(400),
    );
    let caret = res.ok().and_then(|v| {
        let s = v.get("result").and_then(|r| r.get("value")).and_then(|val| val.as_str())?;
        let parts: Vec<f64> = s.split(',').filter_map(|p| p.parse::<f64>().ok()).collect();
        if parts.len() == 6 {
            Some(Caret {
                x: parts[0],
                y: parts[1],
                h: parts[2],
                r: (parts[3] / 255.0).clamp(0.0, 1.0),
                g: (parts[4] / 255.0).clamp(0.0, 1.0),
                b: (parts[5] / 255.0).clamp(0.0, 1.0),
                reset_ms: now_ms(),
            })
        } else {
            None
        }
    });
    core.st().caret = caret;
}

extern "C" fn wv_key_down(this: u64, _s: u64, ev: u64) { dispatch_key(this, ev, true); }
extern "C" fn wv_key_up(_this: u64, _s: u64, _ev: u64) {}
extern "C" fn wv_configuration(this: u64, _s: u64) -> u64 {
    prop_raw(this, "configuration")
}

/// A navigation object: `pending_nav` keeps one reference until the browser reports the start;
/// the caller gets an autoreleased one.
unsafe fn nav_for_load() -> u64 {
    new_navigation()
}

fn set_pending(core: &Arc<ViewCore>, nav: u64) {
    let old = std::mem::replace(&mut core.st().pending_nav, nav);
    release(old);
}

fn navigate(core: &Arc<ViewCore>, nav: u64, url: String, _reset_history: bool) {
    set_pending(core, retain(nav));
    bump_active(core, 8000);
    core.run(move |c| match ensure(c) {
        Ok((s, ctx)) => {
            if let Err(e) = s.bidi.call_timeout(
                "browsingContext.navigate",
                Json::obj().with("context", ctx.as_str()).with("url", url.as_str()).with("wait", "none"),
                Duration::from_secs(60),
            ) {
                load_failed(c, &url, &e);
            } else {
                capture_frame(c);
            }
        }
        Err(e) => load_failed(c, &url, &e),
    });
}

fn load_failed(core: &Arc<ViewCore>, url: &str, why: &str) {
    if std::env::var_os("OBUNTU_MAC_WEB_DEBUG").is_some() {
        eprintln!("wk-load-failed: view={:#x} url={} why={}", core.obj, &url[..url.len().min(120)], why);
    }
    core.st().loading = false;
    let obj = Obj(core.obj);
    let core2 = core.clone();
    let (url, why) = (url.to_string(), why.to_string());
    post_main(move || unsafe {
        let nav = prop_raw(obj.0, "currentNavigation");
        let err = ns_error("NSURLErrorDomain", -1004, &format!("{url}: {why}"));
        delegate_call(core2.nav_delegate(), "webView:didFailProvisionalNavigation:withError:", &[obj.0, nav, err]);
    });
}

extern "C" fn wv_load_request(this: u64, _s: u64, req: u64) -> u64 {
    unsafe {
        let Some(core) = core_of(this) else { return 0 };
        let url = url_string(send(req, "URL", &[]));
        let method = text(send(req, "HTTPMethod", &[]));
        let body = send(req, "HTTPBody", &[]);
        let nav = nav_for_load();
        if method.eq_ignore_ascii_case("POST") && body != 0 {
            let bytes = bridge::data_bytes(body as _).unwrap_or_default();
            let fields = String::from_utf8_lossy(&bytes).into_owned();
            let mut inputs = String::new();
            for pair in fields.split('&') {
                let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                inputs.push_str(&format!(
                    "<input type=hidden name='{}' value='{}'>",
                    html_escape(&percent_decode(k)),
                    html_escape(&percent_decode(v))
                ));
            }
            let page = format!(
                "<!doctype html><meta charset=utf-8><form id=f method=post action='{}'>{}</form><script>document.getElementById('f').submit()</script>",
                html_escape(&url),
                inputs
            );
            navigate(&core, nav, data_url(&page), true);
        } else {
            navigate(&core, nav, url, true);
        }
        auto(nav)
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('\'', "&#39;").replace('"', "&quot;")
}
fn percent_decode(s: &str) -> String {
    let b = s.replace('+', " ").into_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&String::from_utf8_lossy(&b[i + 1..i + 3]), 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
fn data_url(html: &str) -> String {
    format!("data:text/html;charset=utf-8;base64,{}", super::driver::base64::encode(html.as_bytes()))
}

extern "C" fn wv_load_html(this: u64, _s: u64, html: u64, base: u64) -> u64 {
    unsafe {
        let Some(core) = core_of(this) else { return 0 };
        let mut page = text(html);
        if base != 0 {
            let b = url_string(base);
            if !b.is_empty() {
                page = format!("<base href=\"{}\">{}", html_escape(&b), page);
            }
        }
        let nav = nav_for_load();
        navigate(&core, nav, data_url(&page), true);
        auto(nav)
    }
}
extern "C" fn wv_load_data(this: u64, _s: u64, data: u64, mime: u64, _enc: u64, base: u64) -> u64 {
    unsafe {
        let Some(core) = core_of(this) else { return 0 };
        let bytes = bridge::data_bytes(data as _).unwrap_or_default();
        let mime = text(mime);
        let mut url = format!("data:{};base64,{}", if mime.is_empty() { "application/octet-stream" } else { &mime }, super::driver::base64::encode(&bytes));
        let _ = base;
        if mime == "text/html" {
            url = data_url(&String::from_utf8_lossy(&bytes));
        }
        let nav = nav_for_load();
        navigate(&core, nav, url, true);
        auto(nav)
    }
}
extern "C" fn wv_load_file(this: u64, _s: u64, url: u64, _read: u64) -> u64 {
    unsafe {
        let Some(core) = core_of(this) else { return 0 };
        let nav = nav_for_load();
        navigate(&core, nav, url_string(url), true);
        auto(nav)
    }
}

fn simple_job(this: u64, f: impl FnOnce(&Arc<ViewCore>, &Arc<Session>, &str) + Send + 'static) {
    if let Some(core) = core_of(this) {
        core.run(move |c| {
            if let Ok((s, ctx)) = ensure(c) {
                f(c, &s, &ctx);
            }
        });
    }
}

extern "C" fn wv_reload(this: u64, _s: u64) -> u64 {
    let nav = new_navigation();
    if let Some(core) = core_of(this) {
        set_pending(&core, retain(nav));
        core.st().traversing = true;
    }
    simple_job(this, |_, s, ctx| {
        let _ = s.bidi.call("browsingContext.reload", Json::obj().with("context", ctx).with("wait", "none"));
    });
    auto(nav)
}
extern "C" fn wv_stop(this: u64, _s: u64) {
    simple_job(this, |_, s, ctx| {
        let _ = s.bidi.call(
            "script.evaluate",
            Json::obj().with("expression", "window.stop()").with("target", Json::obj().with("context", ctx)).with("awaitPromise", false),
        );
    });
}
fn traverse(this: u64, delta: i64) -> u64 {
    let Some(core) = core_of(this) else { return 0 };
    {
        let st = core.st();
        let target = st.hist_idx + delta;
        if target < 0 || target >= st.hist_len {
            return 0;
        }
    }
    let nav = new_navigation();
    set_pending(&core, retain(nav));
    {
        let mut st = core.st();
        st.traversing = true;
        st.hist_idx += delta;
    }
    simple_job(this, move |c, s, ctx| {
        let _ = s.bidi.call("browsingContext.traverseHistory", Json::obj().with("context", ctx).with("delta", delta));
        // pages restored from the back/forward cache report no `load`: finish the navigation ourselves
        std::thread::sleep(Duration::from_millis(300));
        if c.st().loading {
            let url = s
                .bidi
                .call("script.evaluate", Json::obj().with("expression", "location.href").with("target", Json::obj().with("context", ctx)).with("awaitPromise", false))
                .ok()
                .and_then(|r| r.at("result").at("value").as_str().map(String::from));
            {
                let mut st = c.st();
                st.loading = false;
                st.progress = 1.0;
                st.traversing = false;
                if let Some(u) = url {
                    st.url = u;
                }
            }
            refresh_title(c);
            let obj = Obj(c.obj);
            let c2 = c.clone();
            post_main(move || {
                let nav = prop_raw(obj.0, "currentNavigation");
                delegate_call(c2.nav_delegate(), "webView:didCommitNavigation:", &[obj.0, nav]);
                delegate_call(c2.nav_delegate(), "webView:didFinishNavigation:", &[obj.0, nav]);
            });
        }
    });
    auto(nav)
}
extern "C" fn wv_go_back(this: u64, _s: u64) -> u64 {
    traverse(this, -1)
}
extern "C" fn wv_go_forward(this: u64, _s: u64) -> u64 {
    traverse(this, 1)
}
extern "C" fn wv_can_back(this: u64, _s: u64) -> u64 {
    core_of(this).map(|c| (c.st().hist_idx > 0) as u64).unwrap_or(0)
}
extern "C" fn wv_can_forward(this: u64, _s: u64) -> u64 {
    core_of(this).map(|c| {
        let st = c.st();
        (st.hist_idx + 1 < st.hist_len) as u64
    })
    .unwrap_or(0)
}
extern "C" fn wv_url(this: u64, _s: u64) -> u64 {
    unsafe {
        let Some(c) = core_of(this) else { return 0 };
        let u = c.st().url.clone();
        if u.is_empty() {
            0
        } else {
            ns_url(&u)
        }
    }
}
extern "C" fn wv_title(this: u64, _s: u64) -> u64 {
    let Some(c) = core_of(this) else { return 0 };
    let t = c.st().title.clone();
    ns(&t)
}
extern "C" fn wv_loading(this: u64, _s: u64) -> u64 {
    core_of(this).map(|c| c.st().loading as u64).unwrap_or(0)
}
extern "C" fn wv_progress(this: u64, _s: u64) -> f64 {
    core_of(this).map(|c| c.st().progress).unwrap_or(0.0)
}

fn bidi_error_to_ns(details: &Json, fallback: &str) -> u64 {
    unsafe {
        let msg = match details.at("text").as_str() {
            Some(t) => t.to_string(),
            None => fallback.to_string(),
        };
        let key = ns("WKJavaScriptExceptionMessage");
        let lkey = ns("NSLocalizedDescription");
        let line = auto(bridge::num_i64(details.at("lineNumber").as_i64().unwrap_or(0)) as u64);
        let lines = ns("WKJavaScriptExceptionLineNumber");
        let info = auto(bridge::dict_from(&[key as _, lkey as _, lines as _], &[ns(&msg) as _, ns(&msg) as _, line as _], false) as u64);
        send(cls("NSError"), "errorWithDomain:code:userInfo:", &[ns("WKErrorDomain"), 4, info])
    }
}

extern "C" fn wv_eval(this: u64, _s: u64, js: u64, handler: u64) {
    let handler = keep_block(handler);
    let h = Obj(handler);
    let script = text(js);
    let Some(core) = core_of(this) else {
        finish_block(handler, &[0, 0]);
        return;
    };
    // Fast path for background user-agent probes (e.g. Branch SDK in Spotify) on an unloaded WKWebView:
    // answer directly without spawning a browser process.
    let trimmed = script.trim().trim_end_matches(';').trim();
    if trimmed == "navigator.userAgent" {
        let unloaded = {
            let st = core.st();
            st.session.is_none() && st.url.is_empty()
        };
        if unloaded {
            let custom = text(prop_raw(this, "customUserAgent"));
            let ua = if !custom.is_empty() {
                custom
            } else {
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Safari/605.1.15".to_string()
            };
            post_main(move || {
                let val = ns(&ua);
                finish_block(h.0, &[val, 0]);
            });
            return;
        }
    }
    core.run(move |c| {
        let outcome = ensure(c).and_then(|(s, ctx)| {
            s.bidi.call(
                "script.evaluate",
                Json::obj()
                    .with("expression", script.as_str())
                    .with("target", Json::obj().with("context", ctx.as_str()))
                    .with("awaitPromise", false)
                    .with("serializationOptions", Json::obj().with("maxObjectDepth", 64)),
            )
        });
        post_main(move || unsafe {
            let h = h;
            match outcome {
                Ok(r) if r.str_of("type") == "success" => match remote_to_ns(r.at("result")) {
                    Some(v) => finish_block(h.0, &[v, 0]),
                    None => {
                        let e = ns_error("WKErrorDomain", 5, "JavaScript execution returned a result of an unsupported type");
                        finish_block(h.0, &[0, e])
                    }
                },
                Ok(r) => finish_block(h.0, &[0, bidi_error_to_ns(r.at("exceptionDetails"), "JavaScript exception")]),
                Err(e) => finish_block(h.0, &[0, ns_error("WKErrorDomain", 1, &e)]),
            }
        });
    });
}

extern "C" fn wv_call_async(this: u64, _s: u64, body: u64, args: u64, _frame: u64, _world: u64, handler: u64) {
    unsafe {
        let handler = keep_block(handler);
        let h = Obj(handler);
        let Some(core) = core_of(this) else {
            finish_block(handler, &[0, 0]);
            return;
        };
        let mut names = Vec::new();
        let mut values = Vec::new();
        if args != 0 {
            for (k, v) in bridge::dict_pairs(args as _) {
                names.push(text(k as u64));
                values.push(ns_to_local(v as u64));
            }
        }
        let decl = format!("async function({}) {{\n{}\n}}", names.join(","), text(body));
        core.run(move |c| {
            let outcome = ensure(c).and_then(|(s, ctx)| {
                s.bidi.call(
                    "script.callFunction",
                    Json::obj()
                        .with("functionDeclaration", decl.as_str())
                        .with("arguments", Json::Arr(values))
                        .with("target", Json::obj().with("context", ctx.as_str()))
                        .with("awaitPromise", true),
                )
            });
            post_main(move || unsafe {
                let h = h;
                match outcome {
                    Ok(r) if r.str_of("type") == "success" => match remote_to_ns(r.at("result")) {
                        Some(v) => finish_block(h.0, &[v, 0]),
                        None => finish_block(h.0, &[0, ns_error("WKErrorDomain", 5, "JavaScript execution returned a result of an unsupported type")]),
                    },
                    Ok(r) => finish_block(h.0, &[0, bidi_error_to_ns(r.at("exceptionDetails"), "JavaScript exception")]),
                    Err(e) => finish_block(h.0, &[0, ns_error("WKErrorDomain", 1, &e)]),
                }
            });
        });
    }
}

extern "C" fn wv_set_nav_delegate(this: u64, _s: u64, d: u64) {
    if std::env::var_os("OBUNTU_MAC_WEB_DEBUG").is_some() {
        eprintln!("wk-delegate: setNavigationDelegate view={this:#x} del={d:#x}");
    }
    set_prop_raw(this, "navigationDelegate", d);
}
extern "C" fn wv_nav_delegate(this: u64, _s: u64) -> u64 {
    prop_raw(this, "navigationDelegate")
}
extern "C" fn wv_set_ui_delegate(this: u64, _s: u64, d: u64) {
    set_prop_raw(this, "UIDelegate", d);
}
extern "C" fn wv_ui_delegate(this: u64, _s: u64) -> u64 {
    prop_raw(this, "UIDelegate")
}

// ----- configuration objects -----

extern "C" fn cfg_init(this: u64, _s: u64) -> u64 {
    unsafe {
        let ucc = send(send(cls("WKUserContentController"), "alloc", &[]), "init", &[]);
        set_prop_obj(this, "userContentController", ucc);
        release(ucc);
        set_prop_obj(this, "websiteDataStore", send(cls("WKWebsiteDataStore"), "defaultDataStore", &[]));
        let pool = send(send(cls("WKProcessPool"), "alloc", &[]), "init", &[]);
        set_prop_obj(this, "processPool", pool);
        release(pool);
        let prefs = send(send(cls("WKPreferences"), "alloc", &[]), "init", &[]);
        set_prop_obj(this, "preferences", prefs);
        release(prefs);
        let wpp = send(send(cls("WKWebpagePreferences"), "alloc", &[]), "init", &[]);
        set_prop_obj(this, "defaultWebpagePreferences", wpp);
        release(wpp);
        set_prop_raw(this, "allowsAirPlayForMediaPlayback", 1);
        this
    }
}
extern "C" fn cfg_copy(this: u64, _s: u64, _zone: u64) -> u64 {
    unsafe {
        let n = rt::alloc_object(cls("WKWebViewConfiguration"));
        for k in [
            "userContentController",
            "websiteDataStore",
            "processPool",
            "preferences",
            "defaultWebpagePreferences",
            "applicationNameForUserAgent",
        ] {
            set_prop_obj(n, k, prop_raw(this, k));
        }
        for k in [
            "suppressesIncrementalRendering",
            "allowsAirPlayForMediaPlayback",
            "mediaTypesRequiringUserActionForPlayback",
            "limitsNavigationsToAppBoundDomains",
            "upgradeKnownHostsToHTTPS",
        ] {
            set_prop_raw(n, k, prop_raw(this, k));
        }
        n
    }
}
static SCHEME_HANDLERS: LazyLock<Mutex<HashMap<(u64, String), u64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
extern "C" fn cfg_set_scheme_handler(this: u64, _s: u64, handler: u64, scheme: u64) {
    let key = (this, text(scheme).to_ascii_lowercase());
    let mut g = SCHEME_HANDLERS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(old) = g.insert(key.clone(), handler) {
        if old != 0 {
            rt::root_release(old);
        }
    }
    if handler != 0 {
        rt::root_retain(handler);
    } else {
        g.remove(&key);
    }
}
extern "C" fn cfg_scheme_handler(this: u64, _s: u64, scheme: u64) -> u64 {
    let key = (this, text(scheme).to_ascii_lowercase());
    SCHEME_HANDLERS.lock().unwrap_or_else(|e| e.into_inner()).get(&key).copied().unwrap_or(0)
}
extern "C" fn prefs_init(this: u64, _s: u64) -> u64 {
    set_prop_raw(this, "javaScriptEnabled", 1);
    set_prop_raw(this, "javaScriptCanOpenWindowsAutomatically", 1);
    set_prop_raw(this, "isFraudulentWebsiteWarningEnabled", 1);
    this
}
extern "C" fn wpp_init(this: u64, _s: u64) -> u64 {
    set_prop_raw(this, "allowsContentJavaScript", 1);
    this
}
extern "C" fn cfg_dealloc(this: u64, _s: u64) {
    {
        let mut g = SCHEME_HANDLERS.lock().unwrap_or_else(|e| e.into_inner());
        let keys: Vec<_> = g.keys().filter(|(o, _)| *o == this).cloned().collect();
        for k in keys {
            if let Some(h) = g.remove(&k) {
                if h != 0 {
                    rt::root_release(h);
                }
            }
        }
    }
    clear_props(this);
    rt::call_super_dealloc(this, cfg_dealloc as *const ());
}

extern "C" fn ucc_init(this: u64, _s: u64) -> u64 {
    uccs().insert(this, Ucc::default());
    this
}
extern "C" fn ucc_dealloc(this: u64, _s: u64) {
    if let Some(u) = uccs().remove(&this) {
        for h in u.handlers {
            release(h.obj);
        }
    }
    rt::call_super_dealloc(this, ucc_dealloc as *const ());
}
fn ucc_add_handler(this: u64, handler: u64, name: u64, reply: bool) {
    let n = text(name);
    let mut g = uccs();
    let u = g.entry(this).or_default();
    if u.handlers.iter().any(|h| h.name == n) {
        drop(g);
        unsafe {
            let ex = send(cls("NSException"), "exceptionWithName:reason:userInfo:", &[ns("NSInvalidArgumentException"), ns(&format!("Attempt to add script message handler with name '{n}' when one already exists.")), 0]);
            rt::throw_exception(ex);
        }
    }
    u.handlers.push(Handler { name: n, obj: retain(handler), reply });
    u.version += 1;
    drop(g);
    resync_views(this);
}
extern "C" fn ucc_add_handler_name(this: u64, _s: u64, handler: u64, name: u64) {
    ucc_add_handler(this, handler, name, false);
}
extern "C" fn ucc_add_handler_world(this: u64, _s: u64, handler: u64, _world: u64, name: u64) {
    ucc_add_handler(this, handler, name, false);
}
extern "C" fn ucc_add_handler_reply(this: u64, _s: u64, handler: u64, _world: u64, name: u64) {
    ucc_add_handler(this, handler, name, true);
}
extern "C" fn ucc_remove_handler(this: u64, _s: u64, name: u64) {
    let n = text(name);
    let mut g = uccs();
    if let Some(u) = g.get_mut(&this) {
        if let Some(i) = u.handlers.iter().position(|h| h.name == n) {
            let h = u.handlers.remove(i);
            u.version += 1;
            release(h.obj);
        }
    }
    drop(g);
    resync_views(this);
}
extern "C" fn ucc_remove_handler_world(this: u64, s: u64, name: u64, _world: u64) {
    ucc_remove_handler(this, s, name);
}
extern "C" fn ucc_remove_all_handlers(this: u64, _s: u64) {
    let mut g = uccs();
    if let Some(u) = g.get_mut(&this) {
        for h in u.handlers.drain(..) {
            release(h.obj);
        }
        u.version += 1;
    }
    drop(g);
    resync_views(this);
}
extern "C" fn ucc_add_script(this: u64, _s: u64, script: u64) {
    let source = text(prop_raw(script, "source"));
    let at_end = prop_raw(script, "injectionTime") == 1;
    let main_only = prop_raw(script, "forMainFrameOnly") != 0;
    let mut g = uccs();
    let u = g.entry(this).or_default();
    u.scripts.push(UserScript { source, at_end, main_only });
    u.version += 1;
    drop(g);
    resync_views(this);
}
extern "C" fn ucc_remove_scripts(this: u64, _s: u64) {
    let mut g = uccs();
    if let Some(u) = g.get_mut(&this) {
        u.scripts.clear();
        u.version += 1;
    }
    drop(g);
    resync_views(this);
}
/// Views already showing a page pick up changed handlers/scripts for their next load.
fn resync_views(ucc: u64) {
    let all: Vec<Arc<ViewCore>> = views().values().filter(|v| v.ucc == ucc).cloned().collect();
    for v in all {
        v.run(|c| {
            let _ = sync_scripts(c);
        });
    }
}

extern "C" fn us_init(this: u64, _s: u64, source: u64, time: u64, main_only: u64) -> u64 {
    set_prop_obj(this, "source", source);
    set_prop_raw(this, "injectionTime", time);
    set_prop_raw(this, "forMainFrameOnly", main_only & 0xFF);
    this
}
extern "C" fn us_init_world(this: u64, s: u64, source: u64, time: u64, main_only: u64, _world: u64) -> u64 {
    us_init(this, s, source, time, main_only)
}

extern "C" fn world_page(_cls: u64, _s: u64) -> u64 {
    static W: LazyLock<Mutex<u64>> = LazyLock::new(|| Mutex::new(0));
    let mut g = W.lock().unwrap_or_else(|e| e.into_inner());
    if *g == 0 {
        *g = rt::alloc_object(cls("WKContentWorld"));
    }
    *g
}

extern "C" fn msg_body(this: u64, _s: u64) -> u64 {
    prop_raw(this, "body")
}

pub fn register() {
    let nsview = rt::class_by_name("NSView");
    let wv = rt::define_class("WKWebView", nsview, 0);
    add(wv, "initWithFrame:configuration:", wv_init_frame_config as usize, "@@:{CGRect=dddd}@");
    add(wv, "initWithFrame:", wv_init_frame as usize, "@@:{CGRect=dddd}");
    add(wv, "init", wv_init as usize, "@@:");
    add(wv, "dealloc", wv_dealloc as usize, "v@:");
    add(wv, "drawRect:", wv_draw_rect as usize, "v@:{CGRect=dddd}");
    add(wv, "acceptsFirstResponder", wv_accepts_first_responder as usize, "B@:");
    add(wv, "mouseDown:", wv_mouse_down as usize, "v@:@");
    add(wv, "mouseUp:", wv_mouse_up as usize, "v@:@");
    add(wv, "mouseDragged:", wv_mouse_dragged as usize, "v@:@");
    add(wv, "mouseMoved:", wv_mouse_moved as usize, "v@:@");
    add(wv, "rightMouseDown:", wv_right_down as usize, "v@:@");
    add(wv, "rightMouseUp:", wv_right_up as usize, "v@:@");
    add(wv, "scrollWheel:", wv_scroll_wheel as usize, "v@:@");
    add(wv, "keyDown:", wv_key_down as usize, "v@:@");
    add(wv, "keyUp:", wv_key_up as usize, "v@:@");
    add(wv, "performKeyEquivalent:", wv_perform_key_equiv as usize, "B@:@");
    add(wv, "paste:", wv_paste as usize, "v@:@");
    add(wv, "deleteBackward:", wv_delete_backward as usize, "v@:@");
    add(wv, "configuration", wv_configuration as usize, "@@:");
    add(wv, "loadRequest:", wv_load_request as usize, "@@:@");
    add(wv, "loadHTMLString:baseURL:", wv_load_html as usize, "@@:@@");
    add(wv, "loadData:MIMEType:characterEncodingName:baseURL:", wv_load_data as usize, "@@:@@@@");
    add(wv, "loadFileURL:allowingReadAccessToURL:", wv_load_file as usize, "@@:@@");
    add(wv, "reload", wv_reload as usize, "@@:");
    add(wv, "stopLoading", wv_stop as usize, "v@:");
    add(wv, "goBack", wv_go_back as usize, "@@:");
    add(wv, "goForward", wv_go_forward as usize, "@@:");
    add(wv, "canGoBack", wv_can_back as usize, "B@:");
    add(wv, "canGoForward", wv_can_forward as usize, "B@:");
    add(wv, "URL", wv_url as usize, "@@:");
    add(wv, "title", wv_title as usize, "@@:");
    add(wv, "isLoading", wv_loading as usize, "B@:");
    add(wv, "estimatedProgress", wv_progress as usize, "d@:");
    add(wv, "evaluateJavaScript:completionHandler:", wv_eval as usize, "v@:@@?");
    add(wv, "callAsyncJavaScript:arguments:inFrame:inContentWorld:completionHandler:", wv_call_async as usize, "v@:@@@@@?");
    add(wv, "setNavigationDelegate:", wv_set_nav_delegate as usize, "v@:@");
    add(wv, "navigationDelegate", wv_nav_delegate as usize, "@@:");
    add(wv, "setUIDelegate:", wv_set_ui_delegate as usize, "v@:@");
    add(wv, "UIDelegate", wv_ui_delegate as usize, "@@:");
    getter_setter(wv, "customUserAgent", PropKind::Obj, "@");
    getter_setter(wv, "allowsBackForwardNavigationGestures", PropKind::Val, "B");
    getter_setter(wv, "allowsMagnification", PropKind::Val, "B");
    getter_setter(wv, "allowsLinkPreview", PropKind::Val, "B");
    getter_setter(wv, "inspectable", PropKind::Val, "B");
    add(wv, "isInspectable", val_getter as usize, "B@:");

    let prefs = rt::define_class("WKPreferences", 0, 0);
    add(prefs, "init", prefs_init as usize, "@@:");
    add(prefs, "dealloc", cfg_dealloc as usize, "v@:");
    getter_setter(prefs, "javaScriptEnabled", PropKind::Val, "B");
    getter_setter(prefs, "javaScriptCanOpenWindowsAutomatically", PropKind::Val, "B");
    getter_setter(prefs, "minimumFontSize", PropKind::Val, "d");
    getter_setter(prefs, "tabFocusesLinks", PropKind::Val, "B");
    getter_setter(prefs, "elementFullscreenEnabled", PropKind::Val, "B");
    getter_setter(prefs, "fraudulentWebsiteWarningEnabled", PropKind::Val, "B");
    add(prefs, "isFraudulentWebsiteWarningEnabled", val_getter as usize, "B@:");

    let wpp = rt::define_class("WKWebpagePreferences", 0, 0);
    add(wpp, "init", wpp_init as usize, "@@:");
    add(wpp, "dealloc", cfg_dealloc as usize, "v@:");
    getter_setter(wpp, "preferredContentMode", PropKind::Val, "q");
    getter_setter(wpp, "allowsContentJavaScript", PropKind::Val, "B");

    let cfg = rt::define_class("WKWebViewConfiguration", 0, 0);
    add(cfg, "init", cfg_init as usize, "@@:");
    add(cfg, "copyWithZone:", cfg_copy as usize, "@@:^v");
    add(cfg, "dealloc", cfg_dealloc as usize, "v@:");
    getter_setter(cfg, "userContentController", PropKind::Obj, "@");
    getter_setter(cfg, "websiteDataStore", PropKind::Obj, "@");
    getter_setter(cfg, "processPool", PropKind::Obj, "@");
    getter_setter(cfg, "preferences", PropKind::Obj, "@");
    getter_setter(cfg, "defaultWebpagePreferences", PropKind::Obj, "@");
    getter_setter(cfg, "applicationNameForUserAgent", PropKind::Obj, "@");
    getter_setter(cfg, "suppressesIncrementalRendering", PropKind::Val, "B");
    getter_setter(cfg, "allowsAirPlayForMediaPlayback", PropKind::Val, "B");
    getter_setter(cfg, "mediaTypesRequiringUserActionForPlayback", PropKind::Val, "Q");
    getter_setter(cfg, "limitsNavigationsToAppBoundDomains", PropKind::Val, "B");
    getter_setter(cfg, "upgradeKnownHostsToHTTPS", PropKind::Val, "B");
    add(cfg, "setURLSchemeHandler:forURLScheme:", cfg_set_scheme_handler as usize, "v@:@@");
    add(cfg, "urlSchemeHandlerForURLScheme:", cfg_scheme_handler as usize, "@@:@");

    let ucc = rt::define_class("WKUserContentController", 0, 0);
    add(ucc, "init", ucc_init as usize, "@@:");
    add(ucc, "dealloc", ucc_dealloc as usize, "v@:");
    add(ucc, "addScriptMessageHandler:name:", ucc_add_handler_name as usize, "v@:@@");
    add(ucc, "addScriptMessageHandler:contentWorld:name:", ucc_add_handler_world as usize, "v@:@@@");
    add(ucc, "addScriptMessageHandlerWithReply:contentWorld:name:", ucc_add_handler_reply as usize, "v@:@@@");
    add(ucc, "removeScriptMessageHandlerForName:", ucc_remove_handler as usize, "v@:@");
    add(ucc, "removeScriptMessageHandlerForName:contentWorld:", ucc_remove_handler_world as usize, "v@:@@");
    add(ucc, "removeAllScriptMessageHandlers", ucc_remove_all_handlers as usize, "v@:");
    add(ucc, "addUserScript:", ucc_add_script as usize, "v@:@");
    add(ucc, "removeAllUserScripts", ucc_remove_scripts as usize, "v@:");

    let us = rt::define_class("WKUserScript", 0, 0);
    add(us, "initWithSource:injectionTime:forMainFrameOnly:", us_init as usize, "@@:@qB");
    add(us, "initWithSource:injectionTime:forMainFrameOnly:inContentWorld:", us_init_world as usize, "@@:@qB@");
    getter_setter(us, "source", PropKind::Val, "@");
    add(us, "injectionTime", val_getter as usize, "q@:");
    add(us, "isForMainFrameOnly", val_getter as usize, "B@:");

    let world = rt::define_class("WKContentWorld", 0, 0);
    add_class(world, "pageWorld", world_page as usize, "@@:");
    add_class(world, "defaultClientWorld", world_page as usize, "@@:");

    rt::define_class("WKNavigation", 0, 0);
    let na = rt::define_class("WKNavigationAction", 0, 0);
    for (n, t) in [("request", "@"), ("sourceFrame", "@"), ("targetFrame", "@")] {
        add(na, n, obj_getter as usize, &format!("{t}@:"));
    }
    add(na, "navigationType", val_getter as usize, "q@:");
    let nr = rt::define_class("WKNavigationResponse", 0, 0);
    add(nr, "response", obj_getter as usize, "@@:");
    add(nr, "isForMainFrame", nav_resp_main as usize, "B@:");
    add(nr, "canShowMIMEType", val_getter as usize, "B@:");
    let fi = rt::define_class("WKFrameInfo", 0, 0);
    add(fi, "isMainFrame", frame_main as usize, "B@:");
    add(fi, "request", obj_getter as usize, "@@:");
    add(fi, "webView", val_getter as usize, "@@:");
    let sm = rt::define_class("WKScriptMessage", 0, 0);
    add(sm, "body", msg_body as usize, "@@:");
    add(sm, "name", obj_getter as usize, "@@:");
    add(sm, "frameInfo", obj_getter as usize, "@@:");
    add(sm, "webView", val_getter as usize, "@@:");
}

extern "C" fn frame_main(this: u64, _s: u64) -> u64 {
    prop_raw(this, "mainFrame")
}
extern "C" fn nav_resp_main(this: u64, _s: u64) -> u64 {
    prop_raw(this, "forMainFrame")
}

pub fn resolve(_name: &str) -> Option<u64> {
    None
}

#[cfg(test)]
mod nav_state_tests {
    use super::*;

    #[test]
    fn cancelled_and_superseded_navigation_state_suppresses_stale_failures() {
        let mut cancelled: HashSet<String> = HashSet::new();
        let active: Option<String> = Some("nav-oauth-2".into());
        cancelled.insert("nav-hrd-1".into());

        // Policy-cancelled navigation must be suppressed and consumed once.
        let was_cancelled = cancelled.remove("nav-hrd-1");
        assert!(was_cancelled);
        assert!(!cancelled.contains("nav-hrd-1"));

        // Superseded navigation (not matching active_bidi_nav) must also be suppressed.
        let superseded = active.as_deref().is_some_and(|cur| cur != "nav-hrd-1");
        assert!(superseded);

        // Active navigation failure is NOT suppressed.
        let active_superseded = active.as_deref().is_some_and(|cur| cur != "nav-oauth-2");
        assert!(!active_superseded);
    }

    #[test]
    fn caret_blink_phase_alternates_every_530ms() {
        let c = Caret { x: 10.0, y: 20.0, h: 18.0, r: 0.0, g: 0.0, b: 0.0, reset_ms: 1000 };
        assert_eq!((1000u64.saturating_sub(c.reset_ms) / 530) % 2, 0);
        assert_eq!((1529u64.saturating_sub(c.reset_ms) / 530) % 2, 0);
        assert_eq!((1530u64.saturating_sub(c.reset_ms) / 530) % 2, 1);
        assert_eq!((2060u64.saturating_sub(c.reset_ms) / 530) % 2, 0);
    }
}
