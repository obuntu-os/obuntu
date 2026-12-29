//! What pages tell or ask the app: script messages, JavaScript dialogs and new windows.

use super::bidi::context_target;
use super::config::{controller, World};
use super::driver::json::Json;
use super::navigation::{self, action_object, split_url, Action, TYPE_LINK, TYPE_OTHER};
use super::page::reply;
use super::values::{from_foundation, to_foundation, url};
use super::view::{adopt_page, view_of, Page, View};
use super::answer_block;
use crate::objc::*;
use obuntu_abi_darwin::guest_call::call_c;
use obuntu_abi_foundation::json::nsnull_singleton;
use obuntu_abi_foundation::payload::{get_class, pin_immortal};
use obuntu_abi_foundation::props::{self, load as prop, property, store, Kind};
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_objc::runtime::{class_createInstance, class_getMethodImplementation, objc_retain, object_getClass};
use obuntu_abi_objc::selector::intern_sel;
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::Duration;

/// A click on a link.
#[derive(Clone)]
pub struct Click {
    pub url: String,
    /// `NSEventModifierFlags`
    pub modifiers: u64,
    pub button: u64,
}

// ----- frames -----

fn security_origin(address: &str) -> Id {
    let o = auto(class_createInstance(get_class("WKSecurityOrigin"), 0));
    let u = split_url(address).filter(|u| !u.host.is_empty());
    let (scheme, host, port) = u.map_or_else(Default::default, |u| (u.scheme, u.host, u.port.unwrap_or(0)));
    store(o, "protocol", Kind::Copy, ns(&scheme) as u64);
    store(o, "host", Kind::Copy, ns(&host) as u64);
    store(o, "port", Kind::Int, port as u64);
    o
}

/// A `WKFrameInfo`. `context` names the frame for scripts that are to run in it.
pub fn frame_object(v: &View, main: bool, address: &str, context: Option<&str>) -> Id {
    let o = auto(class_createInstance(get_class("WKFrameInfo"), 0));
    store(o, "mainFrame", Kind::Int, main as u64);
    store(o, "webView", Kind::Assign, v.obj.id() as u64);
    let request = send(cls("NSURLRequest"), "requestWithURL:", &[url(address) as usize]);
    store(o, "request", Kind::Strong, request as u64);
    store(o, "securityOrigin", Kind::Strong, security_origin(address) as u64);
    if let Some(c) = context.filter(|_| !main) {
        store(o, "browsingContext", Kind::Copy, ns(c) as u64);
    }
    o
}

/// The browser's id for the frame of a `WKFrameInfo`; `None` means the main frame.
pub fn frame_context(frame: Id) -> Option<String> {
    let c = if frame.is_null() { NIL } else { prop(frame, "browsingContext") as Id };
    (!c.is_null()).then(|| text(c))
}

// ----- events -----

/// Events that are not about the course of a navigation (main thread).
pub fn event(v: &Arc<View>, page: &Page, name: &str, p: &Json) {
    match name {
        "script.message" => message(v, page, p),
        "browsingContext.userPromptOpened" => dialog(v, page, p),
        "browsingContext.contextCreated" if p.at("originalOpener").as_str() == Some(&page.context) => new_window(v, page, p),
        _ => {}
    }
}

/// A field of a serialized object.
fn field<'a>(o: &'a Json, name: &str) -> &'a Json {
    static NONE: Json = Json::Null;
    let pairs = o.at("value").as_array();
    pairs.and_then(|a| a.iter().find(|p| p.idx(0).and_then(Json::as_str) == Some(name))).and_then(|p| p.idx(1)).unwrap_or(&NONE)
}

fn message(v: &Arc<View>, page: &Page, p: &Json) {
    let data = p.at("data");
    let get = |k: &str| field(data, k).at("value").as_str().unwrap_or_default().to_owned();
    let flag = |k: &str| field(data, k).at("value").as_bool().unwrap_or_default();
    match get("k").as_str() {
        "changed" => super::render::changed(v),
        "copy" => {
            let pb = send(cls("NSPasteboard"), "generalPasteboard", &[]);
            send(pb, "clearContents", &[]);
            send(pb, "setString:forType:", &[ns(&get("text")) as usize, ns("public.utf8-plain-text") as usize]);
        }
        "link" => {
            let mask = [("shift", 17), ("control", 18), ("option", 19), ("command", 20)];
            let modifiers = mask.iter().filter(|(k, _)| flag(k)).map(|(_, bit)| 1 << bit).sum();
            let button = field(data, "button").at("value").as_i64().unwrap_or(0) as u64;
            navigation::clicked(v, Click { url: get("url"), modifiers, button });
        }
        "message" => handler_message(v, page, &p.at("source").str_of("context"), data, &get("name"), &get("url"), flag("main")),
        _ => {}
    }
}

const RECEIVE: &str = "userContentController:didReceiveScriptMessage:";
const RECEIVE_REPLY: &str = "userContentController:didReceiveScriptMessage:replyHandler:";

fn handler_message(v: &Arc<View>, page: &Page, context: &str, data: &Json, name: &str, address: &str, main: bool) {
    let world: World = field(data, "world").at("value").as_str().map(str::to_owned);
    let id = field(data, "id").at("value").as_f64().unwrap_or(0.0);
    let ucc = v.controller.id();
    let found = controller(ucc).and_then(|c| {
        let c = c.content.lock().unwrap_or_else(|e| e.into_inner());
        c.handlers.iter().find(|h| h.name == name && h.world == world).map(|h| (h.object as Id, h.replies))
    });
    let Some((target, replies)) = found else {
        // Removed while the message was on its way.
        return reply(page, context, &world, id, Err("The message handler was removed".into()));
    };
    let body = match to_foundation(field(data, "body")) {
        Ok(b) if b.is_null() => nsnull_singleton(),
        Ok(b) => b,
        Err(_) => return reply(page, context, &world, id, Err("Unsupported message body".into())),
    };
    let m = auto(class_createInstance(get_class("WKScriptMessage"), 0));
    store(m, "body", Kind::Strong, body as u64);
    store(m, "name", Kind::Copy, ns(name) as u64);
    store(m, "webView", Kind::Assign, v.obj.id() as u64);
    store(m, "frameInfo", Kind::Strong, frame_object(v, main, address, Some(context)) as u64);
    // The handler may remove itself.
    auto(objc_retain(target));
    if !replies {
        send(target, RECEIVE, &[ucc as usize, m as usize]);
        return;
    }
    let (page, context) = (page.clone(), context.to_owned());
    let answer = answer_block(2, &[0, 0], move |a| {
        let (value, message) = (a[0] as Id, a[1] as Id);
        let answer = if message.is_null() {
            from_foundation(value).ok_or_else(|| "The reply cannot be passed to JavaScript".to_owned())
        } else {
            Err(text(message))
        };
        reply(&page, &context, &world, id, answer);
    });
    send(target, RECEIVE_REPLY, &[ucc as usize, m as usize, answer as usize]);
}

// ----- dialogs -----

/// Sends a message with five arguments, one more than fits in Intel's registers.
fn send5(o: Id, sel: &str, a: [Id; 5]) {
    let s = intern_sel(sel);
    let f = class_getMethodImplementation(object_getClass(o), s);
    if is_executable(f as usize) {
        let f: extern "C-unwind" fn(Id, Sel, Id, Id, Id, Id, Id) = unsafe { std::mem::transmute(f) };
        return f(o, s, a[0], a[1], a[2], a[3], a[4]);
    }
    // Translated Apple-chip code, which takes eight arguments in registers.
    call_c(f as usize, &[o as u64, s as u64, a[0] as u64, a[1] as u64, a[2] as u64, a[3] as u64, a[4] as u64]);
}

/// Is an address machine code this computer runs? (Apple-chip code is only read.)
fn is_executable(addr: usize) -> bool {
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
    maps.lines().any(|l| {
        let mut f = l.split_whitespace();
        let range = f.next().and_then(|r| r.split_once('-'));
        let range = range.and_then(|(a, b)| Some((usize::from_str_radix(a, 16).ok()?, usize::from_str_radix(b, 16).ok()?)));
        range.is_some_and(|(a, b)| addr >= a && addr < b) && f.next().is_some_and(|p| p.contains('x'))
    })
}

const ALERT: &str = "webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:";
const CONFIRM: &str = "webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:";
const PROMPT: &str = "webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:";

/// Without a delegate method, WebKit dismisses alerts and answers the others with "cancel".
fn dialog(v: &Arc<View>, page: &Page, p: &Json) {
    let (bidi, context) = (page.session.bidi.clone(), page.context.clone());
    let answer = move |accept: bool, text: Option<String>| {
        let params = context_target(&context).with("accept", accept);
        bidi.tell("browsingContext.handleUserPrompt", match text {
            Some(t) => params.with("userText", t),
            None => params,
        });
    };
    let d = v.ui_delegate();
    let view = v.obj.id();
    let (kind, message) = (p.str_of("type"), ns(&p.str_of("message")));
    let address = v.state().shown.url.clone();
    let frame = frame_object(v, true, &address, None);
    match kind.as_str() {
        "alert" if responds(d, ALERT) => {
            let b = answer_block(0, &[], move |_| answer(true, None));
            send(d, ALERT, &[view as usize, message as usize, frame as usize, b as usize]);
        }
        "confirm" if responds(d, CONFIRM) => {
            let b = answer_block(1, &[0], move |a| answer(a[0] as u8 != 0, None));
            send(d, CONFIRM, &[view as usize, message as usize, frame as usize, b as usize]);
        }
        "prompt" if responds(d, PROMPT) => {
            let b = answer_block(1, &[0], move |a| {
                let typed = a[0] as Id;
                answer(!typed.is_null(), (!typed.is_null()).then(|| text(typed)));
            });
            send5(d, PROMPT, [view, message, ns(&p.str_of("defaultValue")), frame, b]);
        }
        other => answer(matches!(other, "alert" | "beforeunload"), None),
    }
}

// ----- new windows -----

const CREATE: &str = "webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:";

/// A page opened a window. The browser has already made it, so the app decides whether a web
/// view of its own shows it or it is closed again.
fn new_window(v: &Arc<View>, page: &Page, p: &Json) {
    let opened = Page { session: page.session.clone(), context: p.str_of("context") };
    let (tx, rx) = channel();
    let first = p.str_of("url");
    if !first.is_empty() && first != "about:blank" {
        let _ = tx.send(first);
    }
    opened.session.bidi.route(&opened.context.clone(), {
        let bidi = Arc::downgrade(&opened.session.bidi);
        move |event, p| {
            if p.at("isBlocked").as_bool() == Some(true) {
                if let Some(b) = bidi.upgrade() {
                    b.let_through(event, p);
                }
            }
            let url = p.str_of("url");
            if event == "browsingContext.navigationStarted" && url != "about:blank" {
                let _ = tx.send(url);
            }
        }
    });
    let v = v.clone();
    std::thread::spawn(move || {
        // `window.open()` without an address stays blank.
        let url = rx.recv_timeout(Duration::from_secs(1)).unwrap_or_else(|_| "about:blank".into());
        v.on_main(move |v| offer_window(v, opened, url));
    });
}

fn offer_window(v: &Arc<View>, opened: Page, url: String) {
    let click = navigation::take_click(v, &url);
    let action = move || Action {
        url: url.clone(),
        method: "GET".into(),
        headers: Vec::new(),
        body: None,
        kind: if click.is_some() { TYPE_LINK } else { TYPE_OTHER },
        click: click.clone(),
        new_window: true,
    };
    navigation::decide(v, action(), move |v, allowed| {
        let d = v.ui_delegate();
        let close = |p: &Page| {
            p.session.bidi.unroute(&p.context);
            p.session.bidi.tell("browsingContext.close", context_target(&p.context));
        };
        if !allowed || !responds(d, CREATE) {
            return close(&opened);
        }
        let config = send(v.obj.id(), "configuration", &[]);
        let features = auto(class_createInstance(get_class("WKWindowFeatures"), 0));
        let created = send(d, CREATE, &[v.obj.id() as usize, config as usize, action_object(v, &action()) as usize, features as usize]);
        match view_of(created) {
            Some(_) => adopt_page(created, opened),
            None => close(&opened),
        }
    });
}

pub fn register() {
    let root = get_class("NSObject");
    let f = props::define_class("WKFrameInfo", root);
    property(f, "mainFrame", Kind::Int, Some("isMainFrame"), 0);
    property(f, "webView", Kind::Assign, None, 0);
    props::properties(f, Kind::Strong, &["request", "securityOrigin"]);
    let o = props::define_class("WKSecurityOrigin", root);
    let empty = pin_immortal(nsstring_from_str("")) as u64;
    property(o, "protocol", Kind::Copy, None, empty);
    property(o, "host", Kind::Copy, None, empty);
    property(o, "port", Kind::Int, None, 0);
    let m = props::define_class("WKScriptMessage", root);
    props::properties(m, Kind::Strong, &["body", "frameInfo"]);
    property(m, "name", Kind::Copy, None, 0);
    property(m, "webView", Kind::Assign, None, 0);
    // Every feature is optional; nil says the page did not ask for a particular one. The
    // browser does not pass on what it asked for.
    let w = props::define_class("WKWindowFeatures", root);
    let keys = ["menuBarVisibility", "statusBarVisibility", "toolbarsVisibility", "allowsResizing", "x", "y", "width", "height"];
    props::properties(w, Kind::Strong, &keys);
}
