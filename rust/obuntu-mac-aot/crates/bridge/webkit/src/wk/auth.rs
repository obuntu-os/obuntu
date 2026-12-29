//! `ASWebAuthenticationSession`: signing in on a web page.
//!
//! The page opens in a window of the user's browser with a profile of its own for the app (or a
//! private identity if the app asks for one). The session ends when the page goes to the
//! callback address, which the browser is stopped from following, when the user closes the
//! window, or when the app cancels. Sign-in pages that return to `http://localhost:PORT` are
//! answered by a listener on that port.

use super::bidi::{context_target, DISCONNECTED};
use super::browser::{profiles_dir, session_for};
use super::data::bundle_id;
use super::driver::json::Json;
use super::navigation::split_url;
use super::values::{error, url, url_text};
use super::{call_block, keep_block, post_main, Obj};
use crate::objc::*;
use obuntu_abi_foundation::foundation_ext::percent_decode;
use obuntu_abi_foundation::payload::{define_class, get_class, payload_mut, payload_ref, set_payload, alloc_with_payload};
use obuntu_abi_foundation::props::{property, Kind};
use obuntu_abi_objc::blocks::block_release;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

pub const ERROR_DOMAIN: &str = "com.apple.AuthenticationServices.WebAuthenticationSession";
const CANCELED_LOGIN: i64 = 1;
const PRESENTATION_CONTEXT_NOT_PROVIDED: i64 = 2;

#[derive(Clone)]
enum Callback {
    Scheme(String),
    Https { host: String, path: String },
}

impl Callback {
    fn matches(&self, address: &str) -> bool {
        let Some(u) = split_url(address) else { return false };
        match self {
            // The sign-in pages themselves are web pages, so a web scheme cannot be the callback.
            Callback::Scheme(s) => !matches!(u.scheme.as_str(), "http" | "https" | "about") && u.scheme.eq_ignore_ascii_case(s),
            Callback::Https { host, path } => {
                let after = address.splitn(4, '/').nth(3).unwrap_or_default();
                let p = after.split(['?', '#']).next().unwrap_or_default();
                u.scheme == "https" && u.host.eq_ignore_ascii_case(host) && p == path.trim_start_matches('/')
            }
        }
    }
}

type Outcome = Result<String, (i64, String)>;

struct SignIn {
    url: String,
    callback: Callback,
    completion: usize,
    private: bool,
    /// Set while running; turning it on cancels.
    cancel: Option<Arc<AtomicBool>>,
}

impl Drop for SignIn {
    fn drop(&mut self) {
        if let Some(c) = &self.cancel {
            c.store(true, Ordering::SeqCst);
        }
        block_release(self.completion as Id);
    }
}

/// Port and path of a `redirect_uri` on this computer in the sign-in address.
fn loopback_redirect(address: &str) -> Option<(u16, String)> {
    let query = address.split_once('?')?.1.split('#').next()?;
    let target = query.split('&').filter_map(|p| p.split_once('=')).find(|(k, _)| matches!(*k, "redirect_uri" | "redirect_url"))?.1;
    let target = percent_decode(target)?;
    let u = split_url(&target)?;
    if u.scheme != "http" || !matches!(u.host.as_str(), "localhost" | "127.0.0.1" | "[::1]") {
        return None;
    }
    let path = format!("/{}", target.splitn(4, '/').nth(3).unwrap_or_default());
    Some((u.port?, path.split(['?', '#']).next()?.to_owned()))
}

/// Waits for the browser to come to the redirect address on this computer. If the app itself
/// listens there, it handles the sign-in and nothing is done here.
fn listen(port: u16, path: String, done: Arc<AtomicBool>, tx: Sender<Outcome>) {
    let Ok(l) = TcpListener::bind(("127.0.0.1", port)) else { return };
    if l.set_nonblocking(true).is_err() {
        return;
    }
    std::thread::spawn(move || {
        while !done.load(Ordering::SeqCst) {
            let Ok((mut s, _)) = l.accept() else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            let _ = s.set_nonblocking(false);
            let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buf = [0u8; 16384];
            let n = s.read(&mut buf).unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]).into_owned();
            let target = request.split_whitespace().nth(1).unwrap_or("/").to_owned();
            let found = target.split(['?', '#']).next() == Some(path.as_str());
            let (status, body) = match found {
                true => ("200 OK", "<!doctype html><meta charset=utf-8><title>Signed in</title><p>You can close this window and return to the app."),
                false => ("404 Not Found", ""),
            };
            let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            if found {
                let _ = tx.send(Ok(format!("http://localhost:{port}{target}")));
                return;
            }
        }
    });
}

fn location(p: &Json) -> Option<String> {
    let headers = p.at("response").at("headers").as_array()?;
    let h = headers.iter().find(|h| h.str_of("name").eq_ignore_ascii_case("location"))?;
    Some(h.at("value").str_of("value"))
}

/// Shows the page and waits for the end of the session.
fn sign_in(address: &str, callback: Callback, private: bool, cancel: &AtomicBool, done: Arc<AtomicBool>) -> Outcome {
    let other = |e: String| (0, e);
    let (tx, rx) = channel::<Outcome>();
    if let Some((port, path)) = loopback_redirect(address) {
        listen(port, path, done, tx.clone());
    }
    let headless = std::env::var("OBUNTU_MAC_WEB_HEADLESS").is_ok_and(|v| v == "1");
    let session = session_for(&profiles_dir(&bundle_id()).join("sign-in-profile"), headless).map_err(other)?;
    let bidi = session.bidi.clone();
    let user_context = match private {
        true => Some(bidi.call("browser.createUserContext", Json::obj()).map_err(other)?.str_of("userContext")),
        false => None,
    };
    let context = session.new_page(user_context.as_deref()).map_err(other)?;
    let reader = Arc::downgrade(&bidi);
    let failed = tx.clone();
    bidi.route(&context, move |event, p| {
        let address = match event {
            "network.beforeRequestSent" => p.at("request").str_of("url"),
            "network.responseStarted" => location(p).unwrap_or_default(),
            _ => p.str_of("url"),
        };
        let hit = !p.is_null() && callback.matches(&address);
        if p.at("isBlocked").as_bool() == Some(true) {
            if let Some(b) = reader.upgrade() {
                match hit {
                    true => b.tell("network.failRequest", Json::obj().with("request", p.at("request").str_of("request"))),
                    false => b.let_through(event, p),
                }
            }
        }
        if hit {
            let _ = tx.send(Ok(address));
        } else if matches!(event, "browsingContext.contextDestroyed" | DISCONNECTED) {
            let _ = tx.send(Err((CANCELED_LOGIN, "The sign-in window was closed".into())));
        }
    });
    let run = || -> Result<(), String> {
        let phases = vec!["beforeRequestSent", "responseStarted"];
        bidi.call("network.addIntercept", Json::obj().with("phases", phases).with("contexts", vec![context.clone()]))?;
        // This is answered only once the page has loaded or failed. Going on to another page
        // (or being stopped at the callback) also counts as failing there, but is no error.
        let (bidi, params) = (bidi.clone(), context_target(&context).with("url", address).with("wait", "none"));
        std::thread::spawn(move || {
            if let Err(e) = bidi.call("browsingContext.navigate", params) {
                if !e.contains("ABORT") {
                    let _ = failed.send(Err((0, format!("The sign-in page could not be opened: {e}"))));
                }
            }
        });
        Ok(())
    };
    let result = match run() {
        Err(e) => Err(other(format!("The sign-in page could not be opened: {e}"))),
        Ok(()) => loop {
            if cancel.load(Ordering::SeqCst) {
                break Err((CANCELED_LOGIN, "The sign-in was cancelled".into()));
            }
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(r) => break r,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break Err((CANCELED_LOGIN, "The sign-in window was closed".into())),
            }
        },
    };
    bidi.unroute(&context);
    if let Some(u) = user_context {
        // Takes the private window and everything it stored with it.
        bidi.tell("browser.removeUserContext", Json::obj().with("userContext", u));
    }
    // Closing the only window ends the browser, whose profile then is free again.
    session.shutdown();
    result
}

fn complete(completion: Obj, outcome: Outcome) {
    post_main(move || match outcome {
        Ok(u) => call_block(completion, &[url(&u) as u64, 0]),
        Err((code, message)) => call_block(completion, &[0, error(ERROR_DOMAIN, code, &message, &[]) as u64]),
    });
}

extern "C-unwind" fn start(this: Id, _: Sel) -> u64 {
    let provider = send(this, "presentationContextProvider", &[]);
    let Some(s) = (unsafe { payload_mut::<SignIn>(this) }) else { return 0 };
    if s.cancel.is_some() {
        return 0;
    }
    let completion = Obj(keep_block(s.completion as Id));
    if provider.is_null() {
        complete(completion, Err((PRESENTATION_CONTEXT_NOT_PROVIDED, "No presentation context provider was set".into())));
        return 0;
    }
    let cancel = Arc::new(AtomicBool::new(false));
    s.cancel = Some(cancel.clone());
    let (address, callback, private) = (s.url.clone(), s.callback.clone(), s.private);
    let run = move || {
        let done = Arc::new(AtomicBool::new(false));
        let outcome = sign_in(&address, callback, private, &cancel, done.clone());
        done.store(true, Ordering::SeqCst);
        complete(completion, outcome);
    };
    std::thread::Builder::new().name("web-sign-in".into()).spawn(run).is_ok() as u64
}

fn init(this: Id, address: Id, callback: Callback, completion: Id) -> Id {
    set_payload(this, SignIn { url: url_text(address), callback, completion: keep_block(completion) as usize, private: false, cancel: None });
    this
}
extern "C-unwind" fn init_scheme(this: Id, _: Sel, address: Id, scheme: Id, completion: Id) -> Id {
    init(this, address, Callback::Scheme(text(scheme)), completion)
}
extern "C-unwind" fn init_callback(this: Id, _: Sel, address: Id, callback: Id, completion: Id) -> Id {
    let c = unsafe { payload_ref::<Callback>(callback) }.cloned().unwrap_or(Callback::Scheme(String::new()));
    init(this, address, c, completion)
}
extern "C-unwind" fn cancel(this: Id, _: Sel) {
    if let Some(c) = unsafe { payload_ref::<SignIn>(this) }.and_then(|s| s.cancel.as_ref()) {
        c.store(true, Ordering::SeqCst);
    }
}
extern "C-unwind" fn can_start(this: Id, s: Sel) -> u64 {
    let unused = unsafe { payload_ref::<SignIn>(this) }.is_some_and(|x| x.cancel.is_none());
    let _ = s;
    (unused && !send(this, "presentationContextProvider", &[]).is_null()) as u64
}
extern "C-unwind" fn ephemeral(this: Id, _: Sel) -> u64 {
    unsafe { payload_ref::<SignIn>(this) }.is_some_and(|s| s.private) as u64
}
extern "C-unwind" fn set_ephemeral(this: Id, _: Sel, on: u64) {
    if let Some(s) = unsafe { payload_mut::<SignIn>(this) } {
        s.private = on as u8 != 0;
    }
}
extern "C-unwind" fn custom_scheme(_: Id, _: Sel, scheme: Id) -> Id {
    auto(alloc_with_payload(get_class("ASWebAuthenticationSessionCallback"), Callback::Scheme(text(scheme))))
}
extern "C-unwind" fn https_host(_: Id, _: Sel, host: Id, path: Id) -> Id {
    auto(alloc_with_payload(get_class("ASWebAuthenticationSessionCallback"), Callback::Https { host: text(host), path: text(path) }))
}
extern "C-unwind" fn matches_url(this: Id, _: Sel, u: Id) -> u64 {
    unsafe { payload_ref::<Callback>(this) }.is_some_and(|c| c.matches(&url_text(u))) as u64
}

pub fn register() -> &'static [&'static str] {
    let root = get_class("NSObject");
    let s = define_class::<SignIn>("ASWebAuthenticationSession", root);
    methods(s, &[
        ("initWithURL:callbackURLScheme:completionHandler:", init_scheme as _),
        ("initWithURL:callback:completionHandler:", init_callback as _),
        ("start", start as _),
        ("cancel", cancel as _),
        ("canStart", can_start as _),
        ("prefersEphemeralWebBrowserSession", ephemeral as _),
        ("setPrefersEphemeralWebBrowserSession:", set_ephemeral as _),
    ]);
    property(s, "presentationContextProvider", Kind::Assign, None, 0);
    let c = define_class::<Callback>("ASWebAuthenticationSessionCallback", root);
    class_methods(c, &[("callbackWithCustomScheme:", custom_scheme as _), ("callbackWithHTTPSHost:path:", https_host as _)]);
    methods(c, &[("matchesURL:", matches_url as _)]);
    &["ASWebAuthenticationSession", "ASWebAuthenticationSessionCallback"]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callbacks_and_redirects_are_recognised() {
        let c = Callback::Scheme("My-App".into());
        assert!(c.matches("my-app://done?code=1") && !c.matches("my-apps://done") && !c.matches("https://my-app/"));
        assert!(!Callback::Scheme("https".into()).matches("https://example.com/"));
        let c = Callback::Https { host: "example.com".into(), path: "/cb".into() };
        assert!(c.matches("https://Example.com/cb?x=1#y") && !c.matches("https://example.com/cb2") && !c.matches("http://example.com/cb"));
        let u = "https://id.example/authorize?a=b&redirect_uri=http%3A%2F%2Flocalhost%3A8123%2Fcb%3Fx";
        assert_eq!(loopback_redirect(u), Some((8123, "/cb".into())));
        assert_eq!(loopback_redirect("https://id.example/?redirect_uri=https%3A%2F%2Fexample.com%2F"), None);
    }
}
