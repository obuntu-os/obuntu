//! End-to-end tests with a real browser, without a window and with a throwaway profile. They
//! need a Gecko browser and are skipped without one. Delegate calls arrive through the main
//! run loop, which only one thread can own, so everything runs in one test.

use super::*;
use obuntu_abi_foundation::collections::{nsarray_from_vec, nsarray_to_vec};
use obuntu_abi_foundation::payload::get_class;
use obuntu_abi_foundation::url_date::nsdate_to_unix_secs;
use obuntu_abi_foundation::values::{nsdata_from_bytes, nsnumber_double, nsnumber_to_val, NumberVal};
use obuntu_abi_objc::runtime::{class_addMethod, objc_allocateClassPair, objc_registerClassPair, objc_release, objc_retain};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_appkit::events::{make_event, EventSpec};
use obuntu_bridge_cg::context::CGContext;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
fn log(s: impl Into<String>) {
    LOG.lock().unwrap().push(s.into());
}
fn take_log() -> Vec<String> {
    std::mem::take(&mut *LOG.lock().unwrap())
}
fn logged(s: &str) -> bool {
    LOG.lock().unwrap().iter().any(|l| l.starts_with(s))
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < end, "timed out waiting for {what}; log: {:?}", LOG.lock().unwrap());
        obuntu_abi_darwin::runloop::cf_runloop_pump_current(50);
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn settle() {
    let end = Instant::now() + Duration::from_millis(300);
    wait_for("a pause", || Instant::now() > end);
}

// ----- the app's side -----

fn request_url(o: Id) -> String {
    values::url_text(send(send(o, "request", &[]), "URL", &[]))
}
fn decision(h: Id, policy: u64) {
    call_c(unsafe { (*(h as *const BlockLiteral)).invoke } as usize, &[h as u64, policy]);
}
extern "C-unwind" fn on_policy(_: Id, _: Sel, _v: Id, action: Id, h: Id) {
    let u = request_url(action);
    let target = if send(action, "targetFrame", &[]).is_null() { " new-window" } else { "" };
    log(format!("policy {} {u}{target}", send(action, "navigationType", &[]) as isize));
    decision(h, !u.contains("forbidden") as u64 & !u.starts_with("testapp:") as u64);
}
extern "C-unwind" fn on_response(_: Id, _: Sel, _v: Id, r: Id, h: Id) {
    let resp = send(r, "response", &[]);
    let status = send(resp, "statusCode", &[]) as usize;
    log(format!("response {status} {} {}", text(send(resp, "MIMEType", &[])), send_bool(r, "canShowMIMEType", &[])));
    decision(h, (status != 404) as u64);
}
macro_rules! navigation_event {
    ($($f:ident $name:literal),*) => {$(
        extern "C-unwind" fn $f(_: Id, _: Sel, _v: Id, nav: Id, e: Id) {
            assert!(is_kind(nav, "WKNavigation"));
            let error = if $name.starts_with("fail") { format!(" {} {}", text(send(e, "domain", &[])), send(e, "code", &[]) as isize) } else { String::new() };
            log(concat!($name).to_owned() + &error);
        }
    )*};
}
navigation_event!(on_start "start", on_commit "commit", on_finish "finish", on_fail "fail", on_fail_early "fail-provisional", on_redirect "redirect");

static LAST_BODY: AtomicUsize = AtomicUsize::new(0);
extern "C-unwind" fn on_message(_: Id, _: Sel, _u: Id, m: Id) {
    let body = objc_retain(send(m, "body", &[]));
    LAST_BODY.store(body as usize, Ordering::SeqCst);
    let frame = send(m, "frameInfo", &[]);
    let host = text(send(send(frame, "securityOrigin", &[]), "host", &[]));
    log(format!("message {} {host} {}", text(send(m, "name", &[])), send_bool(frame, "isMainFrame", &[])));
}
extern "C-unwind" fn on_ask(_: Id, _: Sel, _u: Id, m: Id, reply: Id) {
    let q = text(send(m, "body", &[]));
    let (value, error) = if q == "bad" { (NIL, ns("refused")) } else { (auto(nsarray_from_vec(vec![ns(&q), auto(nsnumber_double(1.5))])), NIL) };
    call_c(unsafe { (*(reply as *const BlockLiteral)).invoke } as usize, &[reply as u64, value as u64, error as u64]);
}
extern "C-unwind" fn on_alert(_: Id, _: Sel, _v: Id, m: Id, _f: Id, done: Id) {
    log(format!("alert {}", text(m)));
    decision(done, 0);
}
extern "C-unwind" fn on_confirm(_: Id, _: Sel, _v: Id, _m: Id, _f: Id, done: Id) {
    decision(done, 1);
}
extern "C-unwind" fn on_prompt(_: Id, _: Sel, _v: Id, m: Id, default: Id, _f: Id, done: Id) {
    decision(done, ns(&format!("{}+{}", text(m), text(default))) as u64);
}
static CHILD: AtomicUsize = AtomicUsize::new(0);
extern "C-unwind" fn on_create(_: Id, _: Sel, _v: Id, config: Id, action: Id, _features: Id) -> Id {
    log(format!("create {}", request_url(action)));
    let v = new_view(config, 200.0, 100.0);
    CHILD.store(v as usize, Ordering::SeqCst);
    v
}
extern "C-unwind" fn on_change(_: Id, _: Sel, key: Id, o: Id, _change: Id, _ctx: usize) {
    let value = match text(key).as_str() {
        "title" => text(send(o, "title", &[])),
        "loading" => send_bool(o, "isLoading", &[]).to_string(),
        _ => String::new(),
    };
    log(format!("changed {} {value}", text(key)));
}
extern "C-unwind" fn on_close(_: Id, _: Sel, _v: Id) {
    log("closed");
}

fn delegate() -> Id {
    let c = objc_allocateClassPair(get_class("NSObject"), c"WebTestDelegate".as_ptr(), 0);
    let list: [(&str, *const c_void); 17] = [
        ("webView:decidePolicyForNavigationAction:decisionHandler:", on_policy as _),
        ("webView:decidePolicyForNavigationResponse:decisionHandler:", on_response as _),
        ("webView:didStartProvisionalNavigation:", on_start as _),
        ("webView:didCommitNavigation:", on_commit as _),
        ("webView:didFinishNavigation:", on_finish as _),
        ("webView:didFailNavigation:withError:", on_fail as _),
        ("webView:didFailProvisionalNavigation:withError:", on_fail_early as _),
        ("webView:didReceiveServerRedirectForProvisionalNavigation:", on_redirect as _),
        ("userContentController:didReceiveScriptMessage:", on_message as _),
        ("userContentController:didReceiveScriptMessage:replyHandler:", on_ask as _),
        ("webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:", on_alert as _),
        ("webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:", on_confirm as _),
        ("webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:", on_prompt as _),
        ("webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:", on_create as _),
        ("webViewDidClose:", on_close as _),
        ("observeValueForKeyPath:ofObject:change:context:", on_change as _),
        ("presentationAnchorForWebAuthenticationSession:", on_close as _),
    ];
    for (s, f) in list {
        class_addMethod(c, intern_sel(s), f, std::ptr::null());
    }
    objc_registerClassPair(c);
    send(send(c as Id, "alloc", &[]), "init", &[])
}

/// Compiled Intel code calling `initWithFrame:configuration:`: the rectangle is on the stack.
fn new_view(config: Id, w: f64, h: f64) -> Id {
    let call: extern "C-unwind" fn(Id, Sel, Id, obuntu_bridge_cg::CGRect) -> Id =
        unsafe { std::mem::transmute(obuntu_abi_objc::dispatch::objc_msgSend_x64_trampoline as *const ()) };
    let v = send(cls("WKWebView"), "alloc", &[]);
    call(v, intern_sel("initWithFrame:configuration:"), config, obuntu_bridge_cg::CGRect::new(0.0, 0.0, w, h))
}

/// Runs a script and waits for its result: the value (retained) or the error.
fn finish_script(start: impl FnOnce(Id)) -> Result<Id, Id> {
    static RESULT: Mutex<Option<(usize, usize)>> = Mutex::new(None);
    let b = host_block(2, |a| {
        *RESULT.lock().unwrap() = Some((objc_retain(a[0] as Id) as usize, objc_retain(a[1] as Id) as usize));
    });
    start(b);
    block_release(b);
    let mut r = None;
    wait_for("a script result", || {
        r = RESULT.lock().unwrap().take();
        r.is_some()
    });
    let (value, error) = r.unwrap();
    if error == 0 { Ok(value as Id) } else { Err(error as Id) }
}
fn try_eval(v: Id, js: &str) -> Result<Id, Id> {
    finish_script(|b| { send(v, "evaluateJavaScript:completionHandler:", &[ns(js) as usize, b as usize]); })
}
fn eval(v: Id, js: &str) -> String {
    let r = try_eval(v, js).unwrap_or_else(|e| panic!("{js}: {}", text(send(e, "description", &[]))));
    if is_kind(r, "NSString") { text(r) } else { text(send(r, "description", &[])) }
}
fn load_html(v: Id, html: &str, base: &str) {
    let base = if base.is_empty() { NIL } else { values::url(base) };
    send(v, "loadHTMLString:baseURL:", &[ns(html) as usize, base as usize]);
}
fn open(v: Id, u: &str) {
    let r = send(cls("NSURLRequest"), "requestWithURL:", &[values::url(u) as usize]);
    send(v, "loadRequest:", &[r as usize]);
}
fn finish(v: Id) -> Vec<String> {
    wait_for("the page to finish", || logged("finish"));
    assert!(!send_bool(v, "isLoading", &[]));
    take_log()
}

// ----- the web's side -----

/// A web server that keeps the requests it gets.
struct Server {
    port: u16,
    requests: std::sync::Arc<Mutex<Vec<String>>>,
}
impl Server {
    fn start() -> Server {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let requests = std::sync::Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let seen = seen.clone();
                std::thread::spawn(move || serve(s, &seen));
            }
        });
        Server { port, requests }
    }
    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }
    fn got(&self, path: &str) -> Option<String> {
        self.requests.lock().unwrap().iter().find(|r| r.split(' ').nth(1) == Some(path)).cloned()
    }
}
fn serve(mut s: std::net::TcpStream, seen: &Mutex<Vec<String>>) {
    let mut data = Vec::new();
    let mut buf = [0u8; 4096];
    let request = loop {
        let n = s.read(&mut buf).unwrap_or(0);
        data.extend_from_slice(&buf[..n]);
        let t = String::from_utf8_lossy(&data).into_owned();
        let Some((head, body)) = t.split_once("\r\n\r\n") else {
            if n == 0 {
                return;
            }
            continue;
        };
        let length = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|n| n.trim().parse::<usize>().unwrap())).unwrap_or(0);
        if body.len() >= length || n == 0 {
            break t;
        }
    };
    let path = request.split(' ').nth(1).unwrap_or("/").to_owned();
    let known = request.contains("now=1");
    seen.lock().unwrap().push(request);
    let (status, extra, body) = match path.split('?').next().unwrap() {
        "/redirect" => ("302 Found", "Location: /landed\r\n".to_owned(), String::new()),
        "/authorize" => ("302 Found", "Location: testapp://callback?code=abc123\r\n".to_owned(), String::new()),
        "/return" => {
            let to = path.split("127.0.0.1%3A").nth(1).unwrap().split('%').next().unwrap();
            ("302 Found", format!("Location: http://127.0.0.1:{to}/back?code=z9\r\n"), String::new())
        }
        "/missing" => ("404 Not Found", String::new(), "nothing".into()),
        "/for-now" => ("200 OK", "Set-Cookie: now=1; HttpOnly\r\n".to_owned(), "<title>for now</title>".into()),
        "/told" => ("200 OK", String::new(), format!("<title>{}</title>", if known { "known" } else { "new" })),
        "/cookie" => ("200 OK", "Set-Cookie: seen=1; Max-Age=3600\r\n".to_owned(), "<title>cookie</title>".into()),
        "/script" => ("200 OK", String::new(), "<script>var ran = 1</script>served".into()),
        "/frame" => ("200 OK", String::new(), "<script>webkit.messageHandlers.bridge.postMessage('from frame')</script>".into()),
        p => ("200 OK", String::new(), format!("<title>{p}</title><a id=link href='/linked'>link</a><a id=bad href='/forbidden'>bad</a><a id=new target=_blank href='/opened'>new</a>")),
    };
    let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: text/html\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
}

#[test]
fn web_views_end_to_end() {
    let browser = ["/opt/zen/zen", "/usr/bin/firefox"].into_iter().find(|p| std::path::Path::new(p).exists());
    let Some(browser) = browser else {
        eprintln!("skipped: no Gecko browser is installed");
        return;
    };
    let profile = std::env::temp_dir().join(format!("obuntu-web-test-{}", browser::unique_name()));
    std::env::set_var("OBUNTU_MAC_WEB_PROFILE", &profile);
    std::env::set_var("OBUNTU_MAC_WEB_BROWSER", browser);
    std::env::set_var("OBUNTU_MAC_WEB_HEADLESS", "1");
    obuntu_abi_darwin::runloop::mark_main_thread();
    crate::register_symbols(&mut HashMap::new());
    let result = std::panic::catch_unwind(|| {
        let d = delegate();
        let server = Server::start();
        let steps: [(&str, fn(Id, &Server)); 9] = [
            ("scripts and messages", scripts_and_messages),
            ("navigation", navigation),
            ("history", history),
            ("dialogs and windows", dialogs_and_windows),
            ("picture and input", picture_and_input),
            ("settings", settings),
            ("website data", website_data),
            ("sign-in", sign_in),
            ("an idle browser", idle_browser),
        ];
        // `OBUNTU_WEB_TEST_STEP=history` runs one part alone.
        let only = std::env::var("OBUNTU_WEB_TEST_STEP").unwrap_or_default();
        for (name, step) in steps.into_iter().filter(|s| s.0.contains(&only)) {
            let t = Instant::now();
            take_log();
            pooled(|| step(d, &server));
            eprintln!("{name}: {:.1} s", t.elapsed().as_secs_f64());
        }
    });
    browser::shutdown_all();
    let _ = std::fs::remove_dir_all(&profile);
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}

fn scripts_and_messages(d: Id, server: &Server) {
    let config = send(send(cls("WKWebViewConfiguration"), "alloc", &[]), "init", &[]);
    let ucc = send(config, "userContentController", &[]);
    let client = send(cls("WKContentWorld"), "defaultClientWorld", &[]);
    let page = send(cls("WKContentWorld"), "pageWorld", &[]);
    send(ucc, "addScriptMessageHandler:name:", &[d as usize, ns("bridge") as usize]);
    send(ucc, "addScriptMessageHandlerWithReply:contentWorld:name:", &[d as usize, page as usize, ns("ask") as usize]);
    let script = |source: &str, time: usize| {
        let s = send(send(cls("WKUserScript"), "alloc", &[]), "initWithSource:injectionTime:forMainFrameOnly:", &[ns(source) as usize, time, 1]);
        send(ucc, "addUserScript:", &[s as usize]);
    };
    script("var injected = 'early ' + document.readyState;", 0);
    script("var late = document.getElementById('x').textContent;", 1);
    let v = new_view(config, 300.0, 200.0);
    assert_eq!(values::url_text(send(v, "URL", &[])), "");
    send(v, "setNavigationDelegate:", &[d as usize]);

    // A document at a web address that no server has to answer for.
    let html = format!(
        "<title>first</title><p id=x>hello</p><iframe src='{}'></iframe><script>
         const loop = {{ when: new Date(1500), n: NaN, list: [1, 'two', null] }}; loop.self = loop;
         webkit.messageHandlers.bridge.postMessage(loop);
         try {{ webkit.messageHandlers.bridge.postMessage(() => 1) }} catch (e) {{ window.refused = e.name }}
         webkit.messageHandlers.ask.postMessage('ping').then(r => window.answer = r);
         webkit.messageHandlers.ask.postMessage('bad').catch(e => window.problem = e.message);</script>",
        server.url("/frame")
    );
    load_html(v, &html, "http://app.example/dir/");
    let events = finish(v);
    let at = |n: &str| events.iter().position(|e| e.starts_with(n)).unwrap_or_else(|| panic!("no {n} in {events:?}"));
    assert!(at("policy -1 http://app.example/dir/") < at("start") && at("start") < at("response 200 text/html true"), "{events:?}");
    assert!(at("response") < at("commit") && at("commit") < at("finish"), "{events:?}");
    assert_eq!(events.iter().filter(|e| *e == "start" || *e == "finish").count(), 2);
    assert!(at("message bridge app.example true") < events.len() && at("message bridge 127.0.0.1 false") < events.len());
    assert_eq!((text(send(v, "title", &[])), values::url_text(send(v, "URL", &[]))), ("first".into(), "http://app.example/dir/".into()));
    assert_eq!(eval(v, "[location.href, injected, late, refused, new URL('a', document.baseURI).href].join(' ')"), "http://app.example/dir/ early loading hello DataCloneError http://app.example/dir/a");
    assert_eq!(eval(v, "localStorage.setItem('k', 'stored'); localStorage.getItem('k')"), "stored");
    wait_for("the replies", || eval(v, "`${window.answer}/${window.problem}`") == "ping,1.5/refused");

    // Values of every kind.
    try_eval(v, "webkit.messageHandlers.bridge.postMessage({ when: new Date(1500), n: NaN, list: [1, 'two', null] })").unwrap();
    wait_for("the message", || logged("message bridge app.example"));
    let body = LAST_BODY.load(Ordering::SeqCst) as Id;
    let get = |k: &str| send(body, "objectForKey:", &[ns(k) as usize]);
    assert_eq!(nsdate_to_unix_secs(get("when")), Some(1.5));
    assert!(matches!(nsnumber_to_val(get("n")), Some(NumberVal::Double(n)) if n.is_nan()));
    assert_eq!(nsarray_to_vec(get("list")).unwrap().len(), 3);
    assert!(try_eval(v, "undefined").unwrap().is_null());
    let e = try_eval(v, "\nthrow new TypeError('boom')").unwrap_err();
    let info = send(e, "userInfo", &[]);
    assert!(text(send(info, "objectForKey:", &[ns("WKJavaScriptExceptionMessage") as usize])).contains("TypeError: boom"));
    assert!(matches!(nsnumber_to_val(send(info, "objectForKey:", &[ns("WKJavaScriptExceptionLineNumber") as usize])), Some(NumberVal::Int(2))));
    assert_eq!(send(try_eval(v, "document.body").unwrap_err(), "code", &[]) as usize, 5, "a DOM node has no value");

    // Another world sees the document but not the page's variables.
    let in_client = |js: &str| {
        let r = finish_script(|b| { send(v, "evaluateJavaScript:inFrame:inContentWorld:completionHandler:", &[ns(js) as usize, 0, client as usize, b as usize]); });
        text(r.unwrap())
    };
    assert_eq!(in_client("var mine = 1; typeof injected + document.getElementById('x').textContent"), "undefinedhello");
    assert_eq!(eval(v, "typeof mine"), "undefined");
    assert_eq!(in_client("typeof mine"), "number");

    // Seven arguments, two of them on the stack.
    let call: extern "C-unwind" fn(Id, Sel, Id, Id, Id, Id, Id) = unsafe { std::mem::transmute(obuntu_abi_objc::dispatch::objc_msgSend_x64_trampoline as *const ()) };
    let args = values::dictionary(&[(ns("x"), auto(nsnumber_double(20.0))), (ns("words"), auto(nsarray_from_vec(vec![ns("a"), ns("b")])))]);
    let sel = intern_sel("callAsyncJavaScript:arguments:inFrame:inContentWorld:completionHandler:");
    let r = finish_script(|b| call(v, sel, ns("await new Promise(r => setTimeout(r, 20)); return words.join('') + (x + 1)"), args, NIL, page, b));
    assert_eq!(text(r.unwrap()), "ab21");
    let r = finish_script(|b| call(v, sel, ns("throw new Error('later')"), NIL, NIL, page, b));
    assert!(r.is_err());

    // Handlers added and removed while the page is open.
    send(ucc, "addScriptMessageHandler:name:", &[d as usize, ns("second") as usize]);
    wait_for("the new handler", || eval(v, "typeof webkit.messageHandlers.second") == "object");
    take_log();
    send(ucc, "removeAllScriptMessageHandlers", &[]);
    eval(v, "webkit.messageHandlers.second.postMessage(1); 0");
    settle();
    assert!(!logged("message"), "a removed handler hears nothing");
    objc_release(v);
    objc_release(config);
}

fn navigation(d: Id, server: &Server) {
    let v = new_view(NIL, 300.0, 200.0);
    send(v, "setNavigationDelegate:", &[d as usize]);
    // The app's own request, exactly as it asked for it.
    let r = send(cls("NSMutableURLRequest"), "requestWithURL:", &[values::url(&server.url("/post")) as usize]);
    send(r, "setHTTPMethod:", &[ns("POST") as usize]);
    send(r, "setValue:forHTTPHeaderField:", &[ns("token 1") as usize, ns("Authorization") as usize]);
    send(r, "setHTTPBody:", &[auto(nsdata_from_bytes(b"{\"json\":1}")) as usize]);
    send(v, "loadRequest:", &[r as usize]);
    finish(v);
    let got = server.got("/post").unwrap();
    assert!(got.starts_with("POST ") && got.ends_with("{\"json\":1}") && got.to_lowercase().contains("authorization: token 1") && got.to_lowercase().contains("user-agent: "), "{got}");

    open(v, &server.url("/redirect"));
    let events = finish(v);
    assert!(events.iter().any(|e| e == "redirect") && events.iter().any(|e| e.starts_with("policy") && e.ends_with("/landed")), "{events:?}");
    assert_eq!(values::url_text(send(v, "URL", &[])), server.url("/landed"));

    // A link the delegate allows, and one it does not: that request is never sent.
    try_eval(v, "document.getElementById('link').click()").unwrap();
    let events = finish(v);
    assert!(events[0].starts_with("policy 0 ") && events[0].ends_with("/linked"), "{events:?}");
    try_eval(v, "document.getElementById('bad').click()").unwrap();
    wait_for("the decision", || logged("policy"));
    settle();
    let events = take_log();
    assert_eq!(events.len(), 1, "a cancelled navigation has no other events: {events:?}");
    assert!(server.got("/forbidden").is_none());
    assert_eq!(eval(v, "document.title"), "/linked", "the page is still there");

    // A sign-in page returning to the app's own scheme.
    open(v, &server.url("/authorize"));
    wait_for("the callback", || logged("policy -1 testapp://callback"));
    settle();
    assert!(!take_log().iter().any(|e| e.starts_with("finish") || e.starts_with("fail")));

    open(v, &server.url("/missing"));
    wait_for("the failure", || logged("fail"));
    let events = take_log();
    assert!(events.contains(&"response 404 text/html true".into()) && events.contains(&"fail-provisional WebKitErrorDomain 102".into()), "{events:?}");

    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    open(v, &format!("http://127.0.0.1:{closed}/"));
    wait_for("the failure", || logged("fail"));
    assert!(logged("fail-provisional NSURLErrorDomain -1004"), "{:?}", LOG.lock().unwrap());
    assert!(!send_bool(v, "isLoading", &[]));
    objc_release(v);
}

fn history(d: Id, server: &Server) {
    let v = new_view(NIL, 300.0, 200.0);
    send(v, "setNavigationDelegate:", &[d as usize]);
    for k in ["title", "loading"] {
        send(v, "addObserver:forKeyPath:options:context:", &[d as usize, ns(k) as usize, 0, 0]);
    }
    let can = |v: Id| (send_bool(v, "canGoBack", &[]), send_bool(v, "canGoForward", &[]));
    assert!(send(v, "goBack", &[]).is_null());
    open(v, &server.url("/one"));
    let events = finish(v);
    for e in ["changed loading true", "changed title /one", "changed loading false"] {
        assert!(events.iter().any(|l| l == e), "{e} in {events:?}");
    }
    assert_eq!(can(v), (false, false));
    open(v, &server.url("/two"));
    finish(v);
    assert_eq!(can(v), (true, false));
    assert!(!send(v, "goBack", &[]).is_null());
    let events = finish(v);
    assert!(events.iter().any(|e| e.starts_with("policy 2 ")), "{events:?}");
    assert_eq!((text(send(v, "title", &[])), can(v)), ("/one".into(), (false, true)));
    send(v, "goForward", &[]);
    finish(v);
    assert_eq!((text(send(v, "title", &[])), can(v)), ("/two".into(), (true, false)));
    send(v, "reload", &[]);
    let events = finish(v);
    assert!(events.iter().any(|e| e.starts_with("policy 3 ")), "{events:?}");
    assert_eq!(can(v), (true, false));
    eval(v, "history.pushState(null, '', '/pushed'); 0");
    wait_for("the new address", || values::url_text(send(v, "URL", &[])) == server.url("/pushed"));
    for k in ["title", "loading"] {
        send(v, "removeObserver:forKeyPath:", &[d as usize, ns(k) as usize]);
    }
    objc_release(v);
}

fn dialogs_and_windows(d: Id, server: &Server) {
    let v = new_view(NIL, 300.0, 200.0);
    send(v, "setNavigationDelegate:", &[d as usize]);
    open(v, &server.url("/dialogs"));
    finish(v);
    assert_eq!(eval(v, "alert('ignored'); String(confirm('?')) + prompt('p', 'd')"), "falsenull", "without a delegate");
    send(v, "setUIDelegate:", &[d as usize]);
    assert_eq!(eval(v, "alert('hello'); String(confirm('?')) + prompt('p', 'd')"), "truep+d");
    assert!(logged("alert hello"));
    take_log();

    try_eval(v, "document.getElementById('new').click()").unwrap();
    wait_for("the new view", || CHILD.load(Ordering::SeqCst) != 0 && logged("create"));
    let events = LOG.lock().unwrap().clone();
    let opened = server.url("/opened");
    assert!(events.contains(&format!("policy 0 {opened} new-window")) && events.contains(&format!("create {opened}")), "{events:?}");
    let child = CHILD.swap(0, Ordering::SeqCst) as Id;
    wait_for("the page in the new view", || eval(child, "document.title") == "/opened");
    send(child, "setUIDelegate:", &[d as usize]);
    eval(child, "setTimeout(() => close(), 50); 0");
    wait_for("the window to close", || logged("closed"));
    objc_release(child);
    objc_release(v);
}

fn draw(v: Id) -> CGContext {
    let mut c = CGContext::new(300, 200);
    obuntu_bridge_appkit::state::render_view_tree(v as usize, &mut c);
    c
}
fn pixel(c: &CGContext, x: usize, y: usize) -> [u8; 3] {
    let i = (y * 300 + x) * 4;
    c.pixels()[i..i + 3].try_into().unwrap()
}

fn picture_and_input(d: Id, _: &Server) {
    let v = new_view(NIL, 300.0, 200.0);
    send(v, "setNavigationDelegate:", &[d as usize]);
    let blank = draw(v);
    assert_eq!(pixel(&blank, 5, 5), [255; 3]);
    load_html(v, "<body style='margin:0;background:#ff00ff'><input id=i style='position:absolute;left:20px;top:20px;width:200px;height:30px'>
        <div onclick='document.body.style.background=\"#00ff00\"' oncontextmenu='window.menu=1' style='position:absolute;left:0;top:100px;width:300px;height:3000px'></div>", "");
    finish(v);
    assert_eq!(values::url_text(send(v, "URL", &[])), "about:blank");
    // Magenta is the same in RGB and BGR order.
    wait_for("the page's colours", || pixel(&draw(v), 5, 5) == [255, 0, 255]);

    // The origin of window coordinates is at the bottom left.
    let mouse = |sel: &str, x: f64, y: f64, button: isize| {
        let e = make_event(&EventSpec { location: (x, 200.0 - y), button_number: button, ..Default::default() });
        send(v, sel, &[e as usize]);
    };
    mouse("mouseDown:", 100.0, 35.0, 0);
    mouse("mouseUp:", 100.0, 35.0, 0);
    let key = |c: &str, code: u16, flags: usize| {
        let e = make_event(&EventSpec { characters: Some(c.into()), key_code: code, modifier_flags: flags, ..Default::default() });
        send(v, "keyDown:", &[e as usize]);
        send(v, "keyUp:", &[e as usize]);
    };
    for c in ["H", "\u{e9}", "x"] {
        key(c, 0, 0);
    }
    key("\u{7f}", 51, 0);
    wait_for("the typed text", || eval(v, "document.getElementById('i').value") == "H\u{e9}");
    // Copy with the Mac shortcut; the app's pasteboard gets it. Then paste it back twice.
    key("a", 0, 1 << 20);
    key("c", 8, 1 << 20);
    let pb = send(cls("NSPasteboard"), "generalPasteboard", &[]);
    wait_for("the copied text", || text(send(pb, "stringForType:", &[ns("public.utf8-plain-text") as usize])) == "H\u{e9}");
    key("\u{f703}", 124, 0);
    key("v", 9, 1 << 20);
    wait_for("the pasted text", || eval(v, "document.getElementById('i').value") == "H\u{e9}H\u{e9}");

    mouse("rightMouseDown:", 50.0, 150.0, 1);
    mouse("rightMouseUp:", 50.0, 150.0, 1);
    wait_for("the context menu event", || eval(v, "window.menu || 0") != "0");
    mouse("mouseDown:", 50.0, 150.0, 0);
    mouse("mouseUp:", 50.0, 150.0, 0);
    wait_for("the picture to follow the click", || pixel(&draw(v), 5, 5) == [0, 255, 0]);
    let e = make_event(&EventSpec { location: (50.0, 50.0), delta: (0.0, -40.0), precise_scrolling: true, ..Default::default() });
    send(v, "scrollWheel:", &[e as usize]);
    wait_for("the page to scroll", || eval(v, "String(scrollY)") == "40");
    objc_release(v);
}

fn settings(d: Id, server: &Server) {
    let config = send(send(cls("WKWebViewConfiguration"), "alloc", &[]), "init", &[]);
    send(config, "setApplicationNameForUserAgent:", &[ns("TestApp/2") as usize]);
    let v = new_view(config, 300.0, 200.0);
    send(v, "setNavigationDelegate:", &[d as usize]);
    open(v, &server.url("/ua1"));
    finish(v);
    let agent = eval(v, "navigator.userAgent");
    assert!(agent.ends_with(" TestApp/2"));
    // The same as is said when there is no page yet.
    if let Some(own) = super::browser::own_user_agent() {
        assert_eq!(agent, format!("{own} TestApp/2"));
    }
    send(v, "setCustomUserAgent:", &[ns("Custom/1") as usize]);
    open(v, &server.url("/ua2"));
    finish(v);
    assert!(server.got("/ua2").unwrap().contains("User-Agent: Custom/1\r\n"));
    objc_release(v);

    // Page scripts switched off; the app's own still run.
    send(send(config, "preferences", &[]), "setJavaScriptEnabled:", &[0]);
    let v = new_view(config, 300.0, 200.0);
    send(v, "setNavigationDelegate:", &[d as usize]);
    let html = "<!doctype html><p id=x>static</p><script>document.getElementById('x').textContent = 'scripted'</script>";
    for base in ["http://app.example/", "app://bundle/", ""] {
        load_html(v, html, base);
        finish(v);
        assert_eq!(eval(v, "document.getElementById('x').textContent + document.compatMode"), "staticCSS1Compat", "{base}");
    }
    open(v, &server.url("/script"));
    finish(v);
    assert_eq!(eval(v, "document.body.textContent + typeof ran"), "servedundefined");
    objc_release(v);
    objc_release(config);
}

fn website_data(d: Id, server: &Server) {
    let records = |store: Id| {
        static FOUND: Mutex<Option<Vec<String>>> = Mutex::new(None);
        let b = host_block(1, |a| {
            let names = nsarray_to_vec(a[0] as Id).unwrap().into_iter().map(|r| text(send(r, "displayName", &[])));
            *FOUND.lock().unwrap() = Some(names.collect());
        });
        let types = send(cls("NSSet"), "setWithObject:", &[ns("WKWebsiteDataTypeCookies") as usize]);
        send(store, "fetchDataRecordsOfTypes:completionHandler:", &[types as usize, b as usize]);
        block_release(b);
        let mut r = None;
        wait_for("the records", || {
            r = FOUND.lock().unwrap().take();
            r.is_some()
        });
        r.unwrap()
    };
    let shared = send(cls("WKWebsiteDataStore"), "defaultDataStore", &[]);
    let private = objc_retain(send(cls("WKWebsiteDataStore"), "nonPersistentDataStore", &[]));
    assert!(send_bool(shared, "isPersistent", &[]) && !send_bool(private, "isPersistent", &[]));
    let config = send(send(cls("WKWebViewConfiguration"), "alloc", &[]), "init", &[]);
    send(config, "setWebsiteDataStore:", &[private as usize]);
    let v = new_view(config, 300.0, 200.0);
    send(v, "setNavigationDelegate:", &[d as usize]);
    open(v, &server.url("/cookie"));
    finish(v);
    assert_eq!(records(private), ["127.0.0.1"]);
    assert!(records(shared).is_empty(), "private data stays private");
    eval(v, "localStorage.setItem('a', '1'); 0");
    static DONE: AtomicUsize = AtomicUsize::new(0);
    let b = host_block(0, |_| {
        DONE.fetch_add(1, Ordering::SeqCst);
    });
    let types = send(cls("WKWebsiteDataStore"), "allWebsiteDataTypes", &[]);
    let past = send(cls("NSDate"), "dateWithTimeIntervalSince1970:", &[0]);
    send(private, "removeDataOfTypes:modifiedSince:completionHandler:", &[types as usize, past as usize, b as usize]);
    wait_for("the removal", || DONE.load(Ordering::SeqCst) == 1);
    assert!(records(private).is_empty());
    assert_eq!(eval(v, "String(localStorage.length)"), "0");
    block_release(b);
    objc_release(v);
    objc_release(config);
    objc_release(private);
}

/// A browser without pages is ended, and one that is started later knows what it knew.
fn idle_browser(d: Id, server: &Server) {
    let page_of = |v: Id| super::view::view_of(v).unwrap().state().page.clone().unwrap();
    let title = |path: &str| {
        let config = send(send(cls("WKWebViewConfiguration"), "alloc", &[]), "init", &[]);
        let v = new_view(config, 100.0, 100.0);
        send(v, "setNavigationDelegate:", &[d as usize]);
        open(v, &server.url(path));
        finish(v);
        let title = eval(v, "document.title");
        let session = page_of(v).session;
        objc_release(v);
        objc_release(config);
        (title, session)
    };
    let (_, first) = title("/for-now");
    assert_eq!(title("/told").0, "known");
    assert!(browser::retire_now(&first) && !first.alive());
    let (told, second) = title("/told");
    assert!(told == "known" && !std::sync::Arc::ptr_eq(&first, &second));
}

fn sign_in(d: Id, server: &Server) {
    static RESULT: Mutex<Option<(String, isize)>> = Mutex::new(None);
    let run = |address: &str, stop: bool| {
        let b = host_block(2, |a| {
            let code = if a[1] == 0 { 0 } else { send(a[1] as Id, "code", &[]) as isize };
            *RESULT.lock().unwrap() = Some((values::url_text(a[0] as Id), code));
        });
        let s = send(cls("ASWebAuthenticationSession"), "alloc", &[]);
        let s = send(s, "initWithURL:callbackURLScheme:completionHandler:", &[values::url(address) as usize, ns("testapp") as usize, b as usize]);
        block_release(b);
        assert!(!send_bool(s, "canStart", &[]));
        send(s, "setPresentationContextProvider:", &[d as usize]);
        assert!(send_bool(s, "canStart", &[]) && send_bool(s, "start", &[]) && !send_bool(s, "start", &[]));
        if stop {
            send(s, "cancel", &[]);
        }
        let mut r = None;
        wait_for("the end of the sign-in", || {
            r = RESULT.lock().unwrap().take();
            r.is_some()
        });
        objc_release(s);
        r.unwrap()
    };
    assert_eq!(run(&server.url("/authorize"), false), ("testapp://callback?code=abc123".into(), 0));
    // The redirect address of an app that has the browser come to this computer.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let back = format!("http%3A%2F%2F127.0.0.1%3A{port}%2Fback");
    assert_eq!(run(&server.url(&format!("/return?redirect_uri={back}")), false), (format!("http://localhost:{port}/back?code=z9"), 0));
    assert_eq!(run(&server.url("/one"), true), (String::new(), 1));
}
