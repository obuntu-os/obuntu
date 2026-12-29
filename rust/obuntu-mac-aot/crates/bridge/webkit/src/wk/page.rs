//! A view's page in the browser: opening it, injecting scripts and running JavaScript in it.

use super::bidi::context_target;
use super::config::{controller, World};
use super::driver::json::{quote, Json};
use super::values::{error, from_foundation, to_foundation};
use super::view::{view_of, Page, View};
use super::{call_block, keep_block, navigation, ui, Obj};
use crate::objc::*;
use obuntu_abi_foundation::collections::nsdict_to_pairs;
use obuntu_abi_foundation::values::nsnumber_int;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

/// Scripts of the view the browser runs in every new document.
#[derive(Default)]
pub struct Injected {
    ids: Vec<String>,
    version: u64,
}

/// For work whose failure nobody is waiting for.
pub fn report(r: Result<(), String>) {
    if let Err(e) = r {
        eprintln!("[obuntu-mac-aot] web view: {e}");
    }
}

/// The channel injected scripts of a view send their messages on.
pub fn channel_of(v: &View) -> String {
    format!("obuntu-{:x}", v.obj.id() as usize)
}

/// The view's page, opened on first use (view thread only).
pub fn ensure(v: &Arc<View>) -> Result<Page, String> {
    {
        let s = v.state();
        if s.closed {
            return Err("the web view is closed".into());
        }
        if let Some(p) = s.page.clone().filter(|p| p.session.alive()) {
            return Ok(p);
        }
    }
    let (session, user_context) = v.store.session()?;
    let context = session.new_page(user_context.as_deref())?;
    let p = Page { session, context };
    attach(v, p.clone())?;
    Ok(p)
}

/// Connects a page to a view.
pub fn attach(v: &Arc<View>, p: Page) -> Result<(), String> {
    let handler = |v: &Arc<View>| {
        let v = Arc::downgrade(v);
        move |event: &str, params: &Json| {
            if let Some(v) = v.upgrade() {
                navigation::event(&v, event, params);
            }
        }
    };
    p.session.bidi.route(&p.context, handler(v));
    p.session.bidi.route(&channel_of(v), handler(v));
    p.session.page_opened();
    {
        let mut s = v.state();
        if let Some(old) = s.page.take() {
            old.session.page_closed();
        }
        s.page = Some(p);
        s.scripts = Injected::default();
        s.nav.intercept = None;
        s.picture.viewport = (0, 0);
        s.picture.tells = false;
    }
    set_user_agent(v)?;
    super::render::sync_viewport(v)?;
    sync_scripts(v)?;
    navigation::sync_intercept(v)
}

fn current(v: &View) -> Result<Page, String> {
    v.state().page.clone().ok_or_else(|| "the web view has no page".into())
}

/// `customUserAgent`, or the browser's own with the configured application name added.
pub fn set_user_agent(v: &Arc<View>) -> Result<(), String> {
    let p = current(v)?;
    let set = |ua: Json| {
        let params = Json::obj().with("contexts", vec![p.context.clone()]).with("userAgent", ua);
        p.session.bidi.call("emulation.setUserAgentOverride", params).map(drop)
    };
    let custom = v.custom_user_agent();
    if !custom.is_empty() {
        return set(custom.into());
    }
    set(Json::Null)?;
    if v.app_name.is_empty() {
        return Ok(());
    }
    let own = p.session.bidi.evaluate(&p.context, "navigator.userAgent")?;
    set(format!("{} {}", own.as_str().unwrap_or_default(), v.app_name).into())
}

// ----- injected scripts -----

/// Tells the app side which link was clicked, so that a navigation can be reported as such.
const LINKS: &str = r#"(send) => addEventListener('click', (e) => {
  const a = e.composedPath().find((n) => n.localName === 'a' && n.href);
  if (a) send({ k: 'link', url: String(a.href), button: e.button, shift: e.shiftKey, control: e.ctrlKey, option: e.altKey, command: e.metaKey });
}, true)"#;

/// Tells when the page may look different, so that it need not be looked at all the time. What this
/// cannot see (a picture that moves by itself, the inside of a component) is found a little later.
const CHANGES: &str = r#"(send) => {
  let waiting = false;
  const told = () => {
    if (waiting) return;
    waiting = true;
    setTimeout(() => { waiting = false; send({ k: 'changed' }); }, 30);
  };
  new MutationObserver(told).observe(document, { subtree: true, childList: true, attributes: true, characterData: true });
  for (const type of ['scroll', 'input', 'focusin', 'focusout', 'load', 'error', 'resize', 'transitionrun', 'animationstart', 'playing', 'seeked', 'fullscreenchange']) addEventListener(type, told, { capture: true, passive: true });
  if (document.fonts) document.fonts.addEventListener('loadingdone', told);
  setInterval(() => {
    const moves = document.getAnimations().some((a) => a.playState === 'running');
    if (moves || [...document.querySelectorAll('video')].some((v) => !v.paused)) told();
  }, 1000);
}"#;

/// A browser without a window has no system clipboard: passes on what the page copies.
const CLIPBOARD: &str = r#"(send) => {
  const push = (t) => { if (t) send({ k: 'copy', text: String(t) }); };
  const selected = () => {
    const a = document.activeElement;
    const field = a && (a.localName === 'textarea' || a.localName === 'input') && typeof a.selectionStart === 'number';
    return field ? a.value.slice(a.selectionStart, a.selectionEnd) : String(getSelection() || '');
  };
  const c = navigator.clipboard;
  if (c && c.writeText) {
    const original = c.writeText.bind(c);
    c.writeText = (t) => { push(t); return original(t).catch(() => undefined); };
  }
  for (const type of ['copy', 'cut']) addEventListener(type, (e) => {
    const text = selected();
    queueMicrotask(() => push(e.defaultPrevented ? e.clipboardData.getData('text/plain') : text));
  });
}"#;

/// `window.webkit.messageHandlers`. The body must be cloneable, as in WebKit, and is sent as
/// a value, so dates, NaN and cycles arrive intact.
const MESSAGES: &str = r#"(send) => {
  const waiting = new Map(), handlers = {};
  let last = 0;
  for (const [name, replies] of __HANDLERS__) {
    const postMessage = (body) => {
      structuredClone(body);
      const id = ++last;
      send({ k: 'message', world: __WORLD__, name, id, body, url: location.href, main: window === top });
      if (replies) return new Promise((resolve, reject) => waiting.set(id, { resolve, reject }));
    };
    Object.defineProperty(handlers, name, { enumerable: true, value: Object.freeze({ postMessage }) });
  }
  Object.defineProperty(window, 'webkit', { configurable: true, value: Object.freeze({ messageHandlers: Object.freeze(handlers) }) });
  Object.defineProperty(window, '__obuntuReply', { configurable: true, value: (id, value, error) => {
    const w = waiting.get(id);
    waiting.delete(id);
    if (w) error === null ? w.resolve(value) : w.reject(new Error(error));
  } });
}"#;

/// Gives the browser the view's current scripts for new documents. New message handlers also
/// become available in the document that is open, as in WebKit.
pub fn sync_scripts(v: &Arc<View>) -> Result<(), String> {
    let p = current(v)?;
    let Some(ucc) = controller(v.controller.id()) else { return Ok(()) };
    let version = ucc.version.load(Ordering::SeqCst);
    let old = {
        let mut s = v.state();
        if s.scripts.version == version {
            return Ok(());
        }
        std::mem::take(&mut s.scripts.ids)
    };
    // (function, world, whether it talks to the app)
    let mut scripts: Vec<(String, World, bool)> =
        vec![(LINKS.into(), Some("obuntu-internal".into()), true), (CHANGES.into(), Some("obuntu-internal".into()), true), (CLIPBOARD.into(), None, true)];
    let mut bridges = Vec::new();
    {
        let content = ucc.content.lock().unwrap_or_else(|e| e.into_inner());
        let mut worlds: Vec<World> = content.handlers.iter().map(|h| h.world.clone()).collect();
        worlds.sort();
        worlds.dedup();
        for w in worlds {
            let list = content.handlers.iter().filter(|h| h.world == w).map(|h| Json::Arr(vec![h.name.as_str().into(), h.replies.into()]));
            let name = w.clone().map_or(Json::Null, Json::Str);
            let f = MESSAGES.replace("__HANDLERS__", &Json::Arr(list.collect()).to_string()).replace("__WORLD__", &name.to_string());
            bridges.push((f, w, true));
        }
        scripts.extend(bridges.iter().cloned());
        for (_, s) in &content.scripts {
            let source = &s.source;
            // Indirect eval keeps top-level declarations global, as for any page script. A page
            // whose security policy forbids eval gets the script as a function body instead.
            let run = format!("try {{ (0, eval)({}) }} catch (e) {{ if (!(e instanceof EvalError)) throw e; {source}\n}}", quote(source));
            let run = if s.at_end {
                format!("const run = () => {{ {run} }}; document.readyState === 'loading' ? document.addEventListener('DOMContentLoaded', run) : run()")
            } else {
                run
            };
            let guard = if s.main_frame_only { "if (window !== top) return; " } else { "" };
            scripts.push((format!("() => {{ {guard}{run} }}"), s.world.clone(), false));
        }
    }
    for id in old {
        p.session.bidi.tell("script.removePreloadScript", Json::obj().with("script", id));
    }
    let channel = Json::obj().with("type", "channel").with("value", Json::obj().with("channel", channel_of(v)));
    let mut ids = Vec::new();
    for (f, world, talks) in scripts {
        let mut params = Json::obj().with("functionDeclaration", f).with("contexts", vec![p.context.clone()]);
        if talks {
            params.set("arguments", vec![channel.clone()].into());
        }
        if let Some(w) = world {
            params.set("sandbox", w.into());
        }
        ids.push(p.session.bidi.call("script.addPreloadScript", params)?.str_of("script"));
    }
    for (f, world, _) in bridges {
        let params = Json::obj()
            .with("functionDeclaration", f)
            .with("arguments", vec![channel.clone()])
            .with("target", target(&p.context, &world))
            .with("awaitPromise", false);
        p.session.bidi.call("script.callFunction", params)?;
    }
    let mut s = v.state();
    s.scripts = Injected { ids, version };
    Ok(())
}

fn target(context: &str, world: &World) -> Json {
    let t = context_target(context);
    match world {
        Some(w) => t.with("sandbox", w.as_str()),
        None => t,
    }
}

/// Answers a message sent to a handler that replies.
pub fn reply(p: &Page, context: &str, world: &World, id: f64, answer: Result<Json, String>) {
    let (value, err) = match answer {
        Ok(v) => (v, Json::obj().with("type", "null")),
        Err(e) => (Json::obj().with("type", "undefined"), Json::obj().with("type", "string").with("value", e)),
    };
    let id = Json::obj().with("type", "number").with("value", id);
    let params = Json::obj()
        .with("functionDeclaration", "(id, value, error) => window.__obuntuReply(id, value, error)")
        .with("arguments", vec![id, value, err])
        .with("target", target(context, world))
        .with("awaitPromise", false);
    p.session.bidi.tell("script.callFunction", params);
}

pub fn clear_storage(p: &Page, local: bool, session: bool) -> Result<(), String> {
    let f = r#"async (local, session) => {
      try { if (session) sessionStorage.clear(); if (local) localStorage.clear(); } catch {}
      if (!local) return;
      for (const d of await indexedDB.databases().catch(() => [])) indexedDB.deleteDatabase(d.name);
      if (self.caches) for (const k of await caches.keys().catch(() => [])) await caches.delete(k);
      if (navigator.serviceWorker) for (const r of await navigator.serviceWorker.getRegistrations().catch(() => [])) await r.unregister();
    }"#;
    let flag = |b: bool| Json::obj().with("type", "boolean").with("value", b);
    let params = Json::obj()
        .with("functionDeclaration", f)
        .with("arguments", vec![flag(local), flag(session)])
        .with("target", context_target(&p.context))
        .with("awaitPromise", true);
    p.session.bidi.call_timeout("script.callFunction", params, Duration::from_secs(10)).map(drop)
}

// ----- running JavaScript for the app -----

const JS_EXCEPTION: i64 = 4;
const UNSUPPORTED_RESULT: i64 = 5;
const UNKNOWN: i64 = 1;

fn script_error(details: &Json) -> Id {
    let number = |k: &str, plus: i64| auto(nsnumber_int(details.at(k).as_i64().unwrap_or(0) + plus));
    let source = details.at("stackTrace").at("callFrames").idx(0).map(|f| f.str_of("url")).unwrap_or_default();
    let mut more = vec![
        ("WKJavaScriptExceptionMessage", ns(&details.str_of("text"))),
        ("WKJavaScriptExceptionLineNumber", number("lineNumber", 1)),
        ("WKJavaScriptExceptionColumnNumber", number("columnNumber", 1)),
    ];
    let source = super::values::url(&source);
    if !source.is_null() {
        more.push(("WKJavaScriptExceptionSourceURL", source));
    }
    error("WKErrorDomain", JS_EXCEPTION, "A JavaScript exception occurred", &more)
}

/// Sends a script command and gives its result to a completion handler.
fn run_script(this: Id, frame: Id, world: World, handler: Id, method: &'static str, params: Json) {
    let handler = Obj(keep_block(handler));
    let frame = ui::frame_context(frame);
    let Some(v) = view_of(this) else {
        return call_block(handler, &[0, error("WKErrorDomain", 3, "The web view was closed", &[]) as u64]);
    };
    v.run(move |v| {
        let outcome = ensure(v).and_then(|p| {
            let t = target(frame.as_deref().unwrap_or(&p.context), &world);
            p.session.bidi.call_timeout(method, params.with("target", t), Duration::from_secs(24 * 3600))
        });
        super::post_main(move || {
            let (value, err) = match outcome {
                Ok(r) if r.str_of("type") == "success" => match to_foundation(r.at("result")) {
                    Ok(o) => (o, NIL),
                    Err(_) => (NIL, error("WKErrorDomain", UNSUPPORTED_RESULT, "JavaScript execution returned a result of an unsupported type", &[])),
                },
                Ok(r) => (NIL, script_error(r.at("exceptionDetails"))),
                Err(e) => (NIL, error("WKErrorDomain", UNKNOWN, &e, &[])),
            };
            call_block(handler, &[value as u64, err as u64]);
        });
    });
}

/// The answer to the one thing apps ask of a view that has shown nothing: what it calls itself to
/// pages. No page is needed for that.
fn known_answer(v: &View, script: &str) -> Option<String> {
    let asked = script.trim().trim_end_matches(';').trim_end();
    let asked = asked.strip_prefix("window.").unwrap_or(asked);
    if asked != "navigator.userAgent" || v.state().page.is_some() {
        return None;
    }
    let custom = v.custom_user_agent();
    if !custom.is_empty() {
        return Some(custom);
    }
    let own = super::browser::own_user_agent()?;
    Some(if v.app_name.is_empty() { own } else { format!("{own} {}", v.app_name) })
}

pub fn evaluate(this: Id, script: String, frame: Id, world: World, handler: Id) {
    if let Some(answer) = view_of(this).and_then(|v| known_answer(&v, &script)) {
        let handler = Obj(keep_block(handler));
        return super::post_main(move || call_block(handler, &[ns(&answer) as u64, 0]));
    }
    let params = Json::obj().with("expression", script).with("awaitPromise", false);
    run_script(this, frame, world, handler, "script.evaluate", params);
}

pub fn call_async(this: Id, body: String, arguments: Id, frame: Id, world: World, handler: Id) {
    let (mut names, mut values) = (Vec::new(), Vec::new());
    for (k, v) in nsdict_to_pairs(arguments).unwrap_or_default() {
        let Some(value) = from_foundation(v) else {
            let msg = format!("The argument '{}' cannot be passed to JavaScript", text(k));
            let e = error("WKErrorDomain", JS_EXCEPTION, "A JavaScript exception occurred", &[("WKJavaScriptExceptionMessage", ns(&msg))]);
            return call_block(Obj(keep_block(handler)), &[0, e as u64]);
        };
        names.push(text(k));
        values.push(value);
    }
    let params = Json::obj()
        .with("functionDeclaration", format!("async function({}) {{\n{body}\n}}", names.join(",")))
        .with("arguments", Json::Arr(values))
        .with("awaitPromise", true);
    run_script(this, frame, world, handler, "script.callFunction", params);
}
