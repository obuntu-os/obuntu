//! End-to-end tests against a headless Zen with a throwaway profile; skipped when it is absent.
//! Delegate callbacks run inline on the web view's worker thread (`set_inline_callbacks`).

use super::*;
use crate::frameworks::foundation;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Once;
use std::time::{Duration, Instant};

const ZEN: &str = "/opt/zen/zen";

fn setup() -> bool {
    static ONCE: Once = Once::new();
    if !std::path::Path::new(ZEN).exists() {
        eprintln!("skipping: {ZEN} not installed");
        return false;
    }
    ONCE.call_once(|| {
        let base = std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".into());
        let dir = format!("{base}/obuntu-web-test-{}", std::process::id());
        std::env::set_var("OBUNTU_MAC_WEB_PROFILE", &dir);
        std::env::set_var("OBUNTU_MAC_WEB_HEADLESS", "1");
        std::env::set_var("OBUNTU_MAC_WEB_BROWSER", ZEN);
        foundation::ensure();
        super::ensure();
        set_inline_callbacks(true);
        register_test_classes();
    });
    true
}

static EVENTS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static MESSAGES: Mutex<Vec<(String, Json)>> = Mutex::new(Vec::new());
static PROMPTS: AtomicUsize = AtomicUsize::new(0);

fn log(s: impl Into<String>) {
    EVENTS.lock().unwrap().push(s.into());
}

extern "C" fn d_finish(_this: u64, _s: u64, _wv: u64, _nav: u64) {
    log("finish");
}
extern "C" fn d_commit(_this: u64, _s: u64, _wv: u64, _nav: u64) {
    log("commit");
}
extern "C" fn d_start(_this: u64, _s: u64, _wv: u64, _nav: u64) {
    log("start");
}
extern "C" fn d_policy(_this: u64, _s: u64, _wv: u64, action: u64, handler: u64) {
    unsafe {
        let req = send(action, "request", &[]);
        log(format!("policy {}", url_string(send(req, "URL", &[]))));
        blocks::invoke_args(handler as *mut u8, &[1]);
    }
}
extern "C" fn h_message(_this: u64, _s: u64, _ucc: u64, msg: u64) {
    unsafe {
        let name = text(send(msg, "name", &[]));
        let body = ns_to_json(send(msg, "body", &[]));
        MESSAGES.lock().unwrap().push((name, body));
    }
}
extern "C" fn h_message_reply(_this: u64, _s: u64, _ucc: u64, msg: u64, reply: u64) {
    unsafe {
        let body = ns_to_json(send(msg, "body", &[]));
        let answer = ns(&format!("echo:{}", body.at("q").as_str().unwrap_or("")));
        blocks::invoke_args(reply as *mut u8, &[answer, 0]);
    }
}
extern "C" fn u_alert(_this: u64, _s: u64, _wv: u64, message: u64, _frame: u64, handler: u64) {
    log(format!("alert {}", text(message)));
    PROMPTS.fetch_add(1, Ordering::SeqCst);
    blocks::invoke_args(handler as *mut u8, &[]);
}
extern "C" fn u_confirm(_this: u64, _s: u64, _wv: u64, message: u64, _frame: u64, handler: u64) {
    log(format!("confirm {}", text(message)));
    blocks::invoke_args(handler as *mut u8, &[1]);
}

fn register_test_classes() {
    let d = rt::define_class("TestNavDelegate", 0, 0);
    add(d, "webView:didFinishNavigation:", d_finish as usize, "v@:@@");
    add(d, "webView:didCommitNavigation:", d_commit as usize, "v@:@@");
    add(d, "webView:didStartProvisionalNavigation:", d_start as usize, "v@:@@");
    add(d, "webView:decidePolicyForNavigationAction:decisionHandler:", d_policy as usize, "v@:@@@?");
    let h = rt::define_class("TestMessageHandler", 0, 0);
    add(h, "userContentController:didReceiveScriptMessage:", h_message as usize, "v@:@@");
    let hr = rt::define_class("TestReplyHandler", 0, 0);
    add(hr, "userContentController:didReceiveScriptMessage:replyHandler:", h_message_reply as usize, "v@:@@@?");
    let u = rt::define_class("TestUIDelegate", 0, 0);
    add(u, "webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:", u_alert as usize, "v@:@@@@?");
    add(u, "webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:", u_confirm as usize, "v@:@@@@?");
}

unsafe fn new(class: &str) -> u64 {
    send(send(cls(class), "alloc", &[]), "init", &[])
}

fn wait_for(what: &str, secs: u64, cond: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for {what}; events: {:?}", EVENTS.lock().unwrap());
}

static EVAL: Mutex<Vec<(Option<Json>, String)>> = Mutex::new(Vec::new());

unsafe fn eval(wv: u64, js: &str) -> (Option<Json>, String) {
    let n = EVAL.lock().unwrap().len();
    let blk = make_block(|a| {
        let r = if a[0] == 0 { None } else { Some(unsafe { ns_to_json(a[0]) }) };
        let e = if a[1] == 0 { String::new() } else { unsafe { text(send(a[1], "localizedDescription", &[])) } };
        EVAL.lock().unwrap().push((r, e));
    });
    send(wv, "evaluateJavaScript:completionHandler:", &[ns(js), blk]);
    wait_for("evaluateJavaScript", 30, || EVAL.lock().unwrap().len() > n);
    EVAL.lock().unwrap()[n].clone()
}

#[test]
fn webview_end_to_end() {
    if !setup() {
        return;
    }
    unsafe {
        let cfg = new("WKWebViewConfiguration");
        let ucc = send(cfg, "userContentController", &[]);
        let handler = new("TestMessageHandler");
        send(ucc, "addScriptMessageHandler:name:", &[handler, ns("bridge")]);
        let rh = new("TestReplyHandler");
        send(ucc, "addScriptMessageHandlerWithReply:contentWorld:name:", &[rh, send(cls("WKContentWorld"), "pageWorld", &[]), ns("ask")]);
        let script = send(send(cls("WKUserScript"), "alloc", &[]), "initWithSource:injectionTime:forMainFrameOnly:", &[ns("window.__injected = 42;"), 0, 1]);
        send(ucc, "addUserScript:", &[script]);

        let wv = send(send(cls("WKWebView"), "alloc", &[]), "initWithFrame:configuration:", &[cfg]);
        let del = new("TestNavDelegate");
        send(wv, "setNavigationDelegate:", &[del]);
        let uid = new("TestUIDelegate");
        send(wv, "setUIDelegate:", &[uid]);

        // data: URL with a page that talks to the app through window.webkit.messageHandlers
        let page = "<!doctype html><title>first page</title><p id=x>hello</p><script>\
            window.webkit.messageHandlers.bridge.postMessage({a: 1, b: [1, 2, 'x'], s: 'hi', n: null});\
            window.__reply = null; window.webkit.messageHandlers.ask.postMessage({q: 'ping'}).then(v => { window.__reply = v; });\
            </script>";
        send(wv, "loadHTMLString:baseURL:", &[ns(page), 0]);
        wait_for("didFinishNavigation", 120, || EVENTS.lock().unwrap().iter().any(|e| e == "finish"));
        {
            let ev = EVENTS.lock().unwrap().clone();
            let pos = |n: &str| ev.iter().position(|e| e.starts_with(n)).unwrap_or(usize::MAX);
            assert!(pos("policy") < pos("start") && pos("start") < pos("commit") && pos("commit") < pos("finish"), "{ev:?}");
        }
        assert_eq!(text(send(wv, "title", &[])), "first page");
        assert_eq!(send(wv, "isLoading", &[]) & 0xFF, 0);

        // evaluateJavaScript: values of every common type
        let (r, e) = eval(wv, "document.getElementById('x').textContent + ' ' + window.__injected");
        assert_eq!((r, e.as_str()), (Some(Json::Str("hello 42".into())), ""));
        let (r, _) = eval(wv, "({k: [1, 2.5, true, null, 'z'], d: {x: 1}})");
        let r = r.unwrap();
        assert_eq!(r.at("k").idx(1), Some(&Json::Num(2.5)));
        assert_eq!(r.at("d").at("x"), &Json::Num(1.0));
        let (r, e) = eval(wv, "undefined");
        assert!(r.is_none() && e.is_empty());
        let (r, e) = eval(wv, "throw new Error('boom')");
        assert!(r.is_none() && e.contains("boom"), "{e}");

        // postMessage bridge and reply handler
        wait_for("message", 30, || !MESSAGES.lock().unwrap().is_empty());
        {
            let m = MESSAGES.lock().unwrap();
            assert_eq!(m[0].0, "bridge");
            assert_eq!(m[0].1.at("a"), &Json::Num(1.0));
            assert_eq!(m[0].1.at("b").idx(2), Some(&Json::Str("x".into())));
            assert_eq!(m[0].1.at("n"), &Json::Null);
        }
        wait_for("reply", 30, || {
            let (r, _) = unsafe { eval(wv, "window.__reply") };
            r == Some(Json::Str("echo:ping".into()))
        });

        // JavaScript dialogs reach the UI delegate
        let (_, e) = eval(wv, "window.alert('hello dialog'); 1");
        let _ = e;
        wait_for("alert", 30, || PROMPTS.load(Ordering::SeqCst) > 0);
        assert!(EVENTS.lock().unwrap().iter().any(|e| e == "alert hello dialog"));

        // callAsyncJavaScript with arguments
        let blk = make_block(|a| {
            let r = if a[0] == 0 { None } else { Some(unsafe { ns_to_json(a[0]) }) };
            EVAL.lock().unwrap().push((r, String::new()));
        });
        let n = EVAL.lock().unwrap().len();
        let args = auto(bridge::dict_from(&[ns("x") as _], &[auto(bridge::num_f64(20.0) as u64) as _], false) as u64);
        send(wv, "callAsyncJavaScript:arguments:inFrame:inContentWorld:completionHandler:", &[ns("await Promise.resolve(); return x + 1;"), args, 0, 0, blk]);
        wait_for("callAsync", 30, || EVAL.lock().unwrap().len() > n);
        assert_eq!(EVAL.lock().unwrap()[n].0, Some(Json::Num(21.0)));

        // navigation to a second page and history
        EVENTS.lock().unwrap().clear();
        send(wv, "loadHTMLString:baseURL:", &[ns("<title>second</title>two"), 0]);
        wait_for("second finish", 60, || EVENTS.lock().unwrap().iter().any(|e| e == "finish"));
        assert_eq!(text(send(wv, "title", &[])), "second");
        assert_eq!(send(wv, "canGoBack", &[]) & 0xFF, 1);
        EVENTS.lock().unwrap().clear();
        send(wv, "goBack", &[]);
        wait_for("back finish", 60, || EVENTS.lock().unwrap().iter().any(|e| e == "finish"));
        assert_eq!(text(send(wv, "title", &[])), "first page");
        assert_eq!(send(wv, "canGoForward", &[]) & 0xFF, 1);

        send(wv, "release", &[]);
        bidi::shutdown_all();
    }
}

fn tcp_server(handler: impl Fn(&str) -> String + Send + 'static) -> u16 {
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { break };
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let target = req.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("/").to_string();
            let resp = handler(&target);
            let _ = s.write_all(resp.as_bytes());
        }
    });
    port
}

static AUTH: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

fn run_auth(url: &str, scheme: &str) -> (String, String) {
    unsafe {
        let n = AUTH.lock().unwrap().len();
        let blk = make_block(|a| {
            let url = if a[0] == 0 { String::new() } else { unsafe { url_string(a[0]) } };
            let err = if a[1] == 0 { String::new() } else { unsafe { format!("{}:{}", text(send(a[1], "domain", &[])), send(a[1], "code", &[])) } };
            AUTH.lock().unwrap().push((url, err));
        });
        let s = send(
            send(cls("ASWebAuthenticationSession"), "alloc", &[]),
            "initWithURL:callbackURLScheme:completionHandler:",
            &[ns_url(url), ns(scheme), blk],
        );
        let provider = new("NSObject");
        send(s, "setPresentationContextProvider:", &[provider]);
        assert_eq!(send(s, "start", &[]) & 0xFF, 1);
        wait_for("auth completion", 90, || AUTH.lock().unwrap().len() > n);
        let r = AUTH.lock().unwrap()[n].clone();
        r
    }
}

#[test]
fn web_authentication_session_redirects() {
    if !setup() {
        return;
    }
    // identity provider whose /authorize redirects to the app's custom scheme
    let idp = tcp_server(|target| {
        if target.starts_with("/authorize") {
            "HTTP/1.1 302 Found\r\nLocation: obuntu-test://callback?code=abc123&state=s\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
        } else {
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_string()
        }
    });
    let (url, err) = run_auth(&format!("http://127.0.0.1:{idp}/authorize?client_id=x"), "obuntu-test");
    assert_eq!(err, "");
    // (Foundation's NSURL normalises an empty path to "/" for unknown schemes)
    assert!(url == "obuntu-test://callback?code=abc123&state=s" || url == "obuntu-test://callback/?code=abc123&state=s", "{url}");

    // loopback redirect URI: the app side listener receives the browser's request
    let app_port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let idp2 = tcp_server(move |target| {
        if target.starts_with("/authorize") {
            format!("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{app_port}/cb?code=z9\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        } else {
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
        }
    });
    let start = format!("http://127.0.0.1:{idp2}/authorize?redirect_uri=http%3A%2F%2F127.0.0.1%3A{app_port}%2Fcb");
    let (url, err) = run_auth(&start, "obuntu-loop");
    assert_eq!(err, "");
    assert_eq!(url, format!("http://localhost:{app_port}/cb?code=z9"));
    bidi::shutdown_all();
}

#[test]
fn website_data_store_cookies() {
    if !setup() {
        return;
    }
    unsafe {
        let ds = send(cls("WKWebsiteDataStore"), "defaultDataStore", &[]);
        assert_eq!(send(ds, "isPersistent", &[]) & 0xFF, 1);
        let private = send(cls("WKWebsiteDataStore"), "nonPersistentDataStore", &[]);
        assert_eq!(send(private, "isPersistent", &[]) & 0xFF, 0);
        let all = send(cls("WKWebsiteDataStore"), "allWebsiteDataTypes", &[]);
        assert!(send(all, "count", &[]) >= 8);
    }
}

#[test]
fn safari_view_controller_is_constructible() {
    if !setup() {
        return;
    }
    unsafe {
        let cfg = new("SFSafariViewControllerConfiguration");
        send(cfg, "setEntersReaderIfAvailable:", &[1]);
        assert_eq!(send(cfg, "entersReaderIfAvailable", &[]) & 0xFF, 1);
        let vc = send(send(cls("SFSafariViewController"), "alloc", &[]), "initWithURL:configuration:", &[ns_url("https://example.com/"), cfg]);
        assert_ne!(vc, 0);
    }
}
