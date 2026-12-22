//! ASWebAuthenticationSession (and the older SFAuthenticationSession): web sign-in in the user's
//! default browser, with the app's own profile (or a private browser identity when the session
//! asks for an ephemeral session).
//!
//! The sign-in page opens in a browser window driven over BiDi. The callback is captured
//! three ways: a navigation (or redirect `Location`) whose URL uses the callback scheme / host,
//! the browser window being closed (cancelled login), and, for `http://localhost:PORT` redirect
//! URIs, a listener on that loopback port (also the path used when the default browser cannot
//! be driven, then the page is opened with plain Default apps).
//!
//! Not implemented: ASAuthorizationController / Apple ID / platform SSO (no Linux counterpart),
//! `additionalHeaderFields`.

use super::bidi::Session;
use super::data::{bundle_id, Store};
use super::driver::json::Json;
use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const AS_DOMAIN: &str = "com.apple.AuthenticationServices.WebAuthenticationSession";
const CODE_CANCELED: i64 = 1;
const CODE_NO_PROVIDER: i64 = 2;

#[derive(Clone)]
enum Callback {
    Scheme(String),
    Https { host: String, path: String },
}

impl Callback {
    fn matches(&self, url: &str) -> bool {
        let lower = url.to_ascii_lowercase();
        match self {
            // web schemes are never a callback scheme (Apple rejects them too): they are the sign-in pages themselves
            Callback::Scheme(s) => !matches!(s.to_ascii_lowercase().as_str(), "http" | "https" | "") && lower.starts_with(&format!("{}:", s.to_ascii_lowercase())),
            Callback::Https { host, path } => {
                let Some(rest) = lower.strip_prefix("https://") else { return false };
                let (h, p) = rest.split_once('/').map(|(h, p)| (h, format!("/{p}"))).unwrap_or((rest, "/".into()));
                h == host.to_ascii_lowercase() && p.split(['?', '#']).next().unwrap_or("") == path.to_ascii_lowercase()
            }
        }
    }
}

struct Active {
    done: AtomicBool,
    cancel: AtomicBool,
}

struct SessionState {
    url: String,
    callback: Callback,
    completion: u64,
    ephemeral: bool,
    active: Option<Arc<Active>>,
}
unsafe impl Send for SessionState {}

static SESSIONS: LazyLock<Mutex<HashMap<u64, SessionState>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
fn sessions() -> std::sync::MutexGuard<'static, HashMap<u64, SessionState>> {
    SESSIONS.lock().unwrap_or_else(|e| e.into_inner())
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() + 0 {
            if let Ok(v) = u8::from_str_radix(&String::from_utf8_lossy(&b[i + 1..i + 3]), 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `redirect_uri=http://localhost:PORT/path` in the sign-in URL -> (port, path).
fn loopback_redirect(url: &str) -> Option<(u16, String)> {
    let q = url.split_once('?')?.1.split('#').next()?;
    for pair in q.split('&') {
        let (k, v) = pair.split_once('=')?;
        if k == "redirect_uri" || k == "redirect_url" {
            let target = percent_decode(v);
            let rest = target.strip_prefix("http://")?;
            let (hostport, path) = rest.split_once('/').map(|(h, p)| (h, format!("/{p}"))).unwrap_or((rest, "/".into()));
            let (host, port) = hostport.rsplit_once(':')?;
            if matches!(host, "localhost" | "127.0.0.1" | "[::1]") {
                return Some((port.parse().ok()?, path.split(['?', '#']).next().unwrap_or("/").to_string()));
            }
        }
    }
    None
}

fn finish(handle: u64, completion: u64, result: Result<String, (i64, String)>) {
    let h = Obj(handle);
    let c = Obj(completion);
    post_main(move || unsafe {
        let (h, c) = (h, c);
        sessions().get_mut(&h.0).map(|s| s.active = None);
        match result {
            Ok(url) => finish_block(c.0, &[ns_url(&url), 0]),
            Err((code, msg)) => finish_block(c.0, &[0, ns_error(AS_DOMAIN, code, &msg)]),
        }
    });
}

fn run_session(handle: u64, url: String, cb: Callback, ephemeral: bool, completion: u64, active: Arc<Active>) {
    let (tx, rx) = std::sync::mpsc::channel::<Result<String, (i64, String)>>();
    // loopback listener (works with or without a drivable browser)
    if let Some((port, path)) = loopback_redirect(&url) {
        let tx = tx.clone();
        let active = active.clone();
        std::thread::spawn(move || {
            let Ok(l) = TcpListener::bind(("127.0.0.1", port)) else { return };
            let _ = l.set_nonblocking(true);
            while !active.done.load(Ordering::SeqCst) {
                match l.accept() {
                    Ok((mut s, _)) => {
                        let _ = s.set_nonblocking(false);
                        let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
                        let mut buf = [0u8; 8192];
                        let n = s.read(&mut buf).unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                        let target = req.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("/").to_string();
                        let body = "<!doctype html><meta charset=utf-8><title>Signed in</title><p>You can close this window and return to the app.</p>";
                        let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
                        if target.split(['?', '#']).next().unwrap_or("") == path {
                            let _ = tx.send(Ok(format!("http://localhost:{port}{target}")));
                            return;
                        }
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(100)),
                }
            }
        });
    }
    // browser window
    let store = if ephemeral { Arc::new(Store::new_ephemeral()) } else { Arc::new(Store::new_default()) };
    let mut ctx_info: Option<(Arc<Session>, String)> = None;
    match store.session(&bundle_id()) {
        Ok((s, uc)) => {
            match s.new_context(uc.as_deref()) {
                Ok(ctx) => {
                    let tx2 = tx.clone();
                    let cb2 = cb.clone();
                    s.bidi.route(&ctx, move |m, p| {
                        let url = p.str_of("url");
                        match m {
                            "browsingContext.navigationStarted" | "browsingContext.navigationFailed" | "browsingContext.navigationAborted" | "browsingContext.load" | "browsingContext.fragmentNavigated" => {
                                if !url.is_empty() && cb2.matches(&url) {
                                    let _ = tx2.send(Ok(url));
                                }
                            }
                            "network.responseStarted" => {
                                let status = p.at("response").at("status").as_i64().unwrap_or(0);
                                if (300..400).contains(&status) {
                                    for h in p.at("response").at("headers").as_array().cloned().unwrap_or_default() {
                                        if h.str_of("name").eq_ignore_ascii_case("location") {
                                            let loc = h.at("value").str_of("value");
                                            if cb2.matches(&loc) {
                                                let _ = tx2.send(Ok(loc));
                                            }
                                        }
                                    }
                                }
                            }
                            "browsingContext.contextDestroyed" => {
                                let _ = tx2.send(Err((CODE_CANCELED, "The user closed the sign-in window".into())));
                            }
                            _ => {}
                        }
                    });
                    let _ = s.bidi.call(
                        "session.subscribe",
                        Json::obj().with("events", Json::Arr(vec!["network.responseStarted".into()])).with("contexts", Json::Arr(vec![Json::Str(ctx.clone())])),
                    );
                    let nav = s.bidi.call_timeout(
                        "browsingContext.navigate",
                        Json::obj().with("context", ctx.as_str()).with("url", url.as_str()).with("wait", "none"),
                        Duration::from_secs(30),
                    );
                    if let Err(e) = nav {
                        let _ = tx.send(Err((0, format!("could not open the sign-in page: {e}"))));
                    }
                    ctx_info = Some((s, ctx));
                }
                Err(e) => {
                    let _ = tx.send(Err((0, e)));
                }
            }
        }
        Err(e) => {
            // the default browser cannot be driven: a loopback redirect still works through plain "open"
            if loopback_redirect(&url).is_some() {
                crate::desktop::open(&url);
            } else {
                let _ = tx.send(Err((0, format!("web sign-in needs a Gecko-based default browser with WebDriver BiDi: {e}"))));
            }
        }
    }
    let result = loop {
        if active.cancel.load(Ordering::SeqCst) {
            break Err((CODE_CANCELED, "The session was cancelled".into()));
        }
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(r) => break r,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => break Err((0, "sign-in ended unexpectedly".into())),
        }
    };
    active.done.store(true, Ordering::SeqCst);
    if let Some((s, ctx)) = ctx_info {
        s.bidi.unroute(&ctx);
        let _ = s.bidi.call_timeout("browsingContext.close", Json::obj().with("context", ctx.as_str()), Duration::from_secs(5));
    }
    finish(handle, completion, result);
}

fn start(handle: u64) -> bool {
    let (url, cb, eph, completion) = {
        let g = sessions();
        let Some(s) = g.get(&handle) else { return false };
        if s.active.is_some() {
            return false;
        }
        (s.url.clone(), s.callback.clone(), s.ephemeral, s.completion)
    };
    let active = Arc::new(Active { done: AtomicBool::new(false), cancel: AtomicBool::new(false) });
    sessions().get_mut(&handle).map(|s| s.active = Some(active.clone()));
    std::thread::Builder::new()
        .name("web-auth".into())
        .spawn(move || run_session(handle, url, cb, eph, completion, active))
        .is_ok()
}

// ----- ASWebAuthenticationSession -----

fn callback_from_scheme(s: u64) -> Callback {
    Callback::Scheme(text(s))
}

fn init_session(this: u64, url: u64, callback: Callback, completion: u64) -> u64 {
    unsafe {
        sessions().insert(this, SessionState { url: url_string(url), callback, completion: keep_block(completion), ephemeral: false, active: None });
        set_prop_obj(this, "URL", url);
        this
    }
}
extern "C" fn as_init_scheme(this: u64, _s: u64, url: u64, scheme: u64, completion: u64) -> u64 {
    init_session(this, url, callback_from_scheme(scheme), completion)
}
extern "C" fn as_init_callback(this: u64, _s: u64, url: u64, callback: u64, completion: u64) -> u64 {
    let cb = if prop_raw(callback, "https") != 0 {
        Callback::Https { host: text(prop_raw(callback, "host")), path: text(prop_raw(callback, "path")) }
    } else {
        Callback::Scheme(text(prop_raw(callback, "scheme")))
    };
    init_session(this, url, cb, completion)
}
extern "C" fn cb_custom(_cls: u64, _s: u64, scheme: u64) -> u64 {
    let o = rt::alloc_object(cls("ASWebAuthenticationSessionCallback"));
    set_prop_obj(o, "scheme", scheme);
    auto(o)
}
extern "C" fn cb_https(_cls: u64, _s: u64, host: u64, path: u64) -> u64 {
    let o = rt::alloc_object(cls("ASWebAuthenticationSessionCallback"));
    set_prop_obj(o, "host", host);
    set_prop_obj(o, "path", path);
    set_prop_raw(o, "https", 1);
    auto(o)
}
extern "C" fn as_start(this: u64, _s: u64) -> u64 {
    if prop_raw(this, "presentationContextProvider") == 0 {
        let (completion, _) = {
            let g = sessions();
            g.get(&this).map(|s| (s.completion, ())).unwrap_or((0, ()))
        };
        finish(this, completion, Err((CODE_NO_PROVIDER, "No presentation context provider was set".into())));
        return 0;
    }
    start(this) as u64
}
extern "C" fn as_start_any(this: u64, _s: u64) -> u64 {
    // SFAuthenticationSession has no presentation provider
    start(this) as u64
}
extern "C" fn as_cancel(this: u64, _s: u64) {
    if let Some(a) = sessions().get(&this).and_then(|s| s.active.clone()) {
        a.cancel.store(true, Ordering::SeqCst);
    }
}
extern "C" fn as_can_start(this: u64, _s: u64) -> u64 {
    sessions().get(&this).map(|s| s.active.is_none() as u64).unwrap_or(0)
}
extern "C" fn as_set_ephemeral(this: u64, _s: u64, v: u64) {
    if let Some(s) = sessions().get_mut(&this) {
        s.ephemeral = v & 0xFF != 0;
    }
}
extern "C" fn as_ephemeral(this: u64, _s: u64) -> u64 {
    sessions().get(&this).map(|s| s.ephemeral as u64).unwrap_or(0)
}
extern "C" fn as_dealloc(this: u64, _s: u64) {
    if let Some(s) = sessions().remove(&this) {
        if let Some(a) = s.active {
            a.cancel.store(true, Ordering::SeqCst);
        }
        if s.completion != 0 {
            crate::frameworks::blocks::release(s.completion as *mut u8);
        }
    }
    clear_props(this);
    rt::call_super_dealloc(this, as_dealloc as *const ());
}

pub fn register() {
    let s = rt::define_class("ASWebAuthenticationSession", 0, 0);
    add(s, "initWithURL:callbackURLScheme:completionHandler:", as_init_scheme as usize, "@@:@@@?");
    add(s, "initWithURL:callback:completionHandler:", as_init_callback as usize, "@@:@@@?");
    add(s, "start", as_start as usize, "B@:");
    add(s, "cancel", as_cancel as usize, "v@:");
    add(s, "canStart", as_can_start as usize, "B@:");
    add(s, "dealloc", as_dealloc as usize, "v@:");
    add(s, "prefersEphemeralWebBrowserSession", as_ephemeral as usize, "B@:");
    add(s, "setPrefersEphemeralWebBrowserSession:", as_set_ephemeral as usize, "v@:B");
    getter_setter(s, "presentationContextProvider", PropKind::Weak, "@");

    let sf = rt::define_class("SFAuthenticationSession", 0, 0);
    add(sf, "initWithURL:callbackURLScheme:completionHandler:", as_init_scheme as usize, "@@:@@@?");
    add(sf, "start", as_start_any as usize, "B@:");
    add(sf, "cancel", as_cancel as usize, "v@:");
    add(sf, "dealloc", as_dealloc as usize, "v@:");

    let cb = rt::define_class("ASWebAuthenticationSessionCallback", 0, 0);
    add_class(cb, "callbackWithCustomScheme:", cb_custom as usize, "@@:@");
    add_class(cb, "callbackWithHTTPSHost:path:", cb_https as usize, "@@:@@");

    let pk = rt::define_class("ASAuthorizationWebBrowserPublicKeyCredentialManager", 0, 0);
    add_class(pk, "isDeviceConfiguredForPasskeys", pk_configured as usize, "B@:");
    add(pk, "authorizationStateForPlatformCredentials", pk_auth_state as usize, "q@:");
    add(pk, "requestAuthorizationForPublicKeyCredentials:", pk_req_auth as usize, "v@:@?");
    add(pk, "platformCredentialsForRelyingParty:completionHandler:", pk_creds as usize, "v@:@@?");

    let sso = rt::define_class("ASAuthorizationSingleSignOnProvider", 0, 0);
    add_class(sso, "authorizationProviderWithIdentityProviderURL:", sso_with_url as usize, "@@:@");
    add(sso, "url", sso_url as usize, "@@:");
    add(sso, "canPerformAuthorization", sso_can_perform as usize, "B@:");
    add(sso, "createRequest", sso_create_req as usize, "@@:");

    let req = rt::define_class("ASAuthorizationRequest", 0, 0);
    add(req, "provider", sso_url as usize, "@@:");

    let sreq = rt::define_class("ASAuthorizationSingleSignOnRequest", req, 0);
    add(sreq, "requestedOperation", sso_ret_zero as usize, "@@:");
    add(sreq, "setRequestedOperation:", sso_nop1 as usize, "v@:@");
    add(sreq, "authorizationOptions", sso_ret_zero as usize, "@@:");
    add(sreq, "setAuthorizationOptions:", sso_nop1 as usize, "v@:@");
    add(sreq, "isUserInterfaceEnabled", sso_can_perform as usize, "B@:");
    add(sreq, "setUserInterfaceEnabled:", sso_nop1 as usize, "v@:B");

    let ap = rt::define_class("ASAuthorizationAppleIDProvider", 0, 0);
    add(ap, "createRequest", sso_create_req as usize, "@@:");
    add(ap, "getCredentialStateForUserID:completion:", ap_cred_state as usize, "v@:@@?");

    let ac = rt::define_class("ASAuthorizationController", 0, 0);
    add(ac, "initWithAuthorizationRequests:", ac_init as usize, "@@:@");
    add(ac, "delegate", ac_get_del as usize, "@@:");
    add(ac, "setDelegate:", ac_set_del as usize, "v@:@");
    add(ac, "presentationContextProvider", sso_ret_zero as usize, "@@:");
    add(ac, "setPresentationContextProvider:", sso_nop1 as usize, "v@:@");
    add(ac, "performRequests", ac_perform as usize, "v@:");
    add(ac, "cancel", sso_nop0 as usize, "v@:");
}

static SSO_URLS: LazyLock<Mutex<HashMap<u64, u64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static AC_DELS: LazyLock<Mutex<HashMap<u64, u64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

unsafe extern "C" fn sso_with_url(cls: u64, _: u64, url: u64) -> u64 {
    let o = unsafe { rt::msg_send(cls, "new", &[]) };
    if url != 0 {
        unsafe { rt::msg_send(url, "retain", &[]) };
        SSO_URLS.lock().unwrap_or_else(|e| e.into_inner()).insert(o, url);
    }
    rt::push_autorelease(o)
}
unsafe extern "C" fn sso_url(this: u64, _: u64) -> u64 {
    SSO_URLS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).copied().unwrap_or(0)
}
unsafe extern "C" fn sso_can_perform(_: u64, _: u64) -> u64 {
    // Platform SSO extensions are Apple-managed MDM extensions; report unavailable honestly on Linux.
    0
}
unsafe extern "C" fn sso_create_req(this: u64, _: u64) -> u64 {
    let o = unsafe { rt::msg_send(rt::class_by_name("ASAuthorizationSingleSignOnRequest"), "new", &[]) };
    SSO_URLS.lock().unwrap_or_else(|e| e.into_inner()).insert(o, this);
    rt::push_autorelease(o)
}
unsafe extern "C" fn sso_ret_zero(_: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn sso_nop0(_: u64, _: u64) {}
unsafe extern "C" fn sso_nop1(_: u64, _: u64, _: u64) {}
unsafe extern "C" fn ap_cred_state(_: u64, _: u64, _uid: u64, completion: u64) {
    if completion != 0 {
        // ASAuthorizationAppleIDProviderCredentialNotFound = 2
        crate::frameworks::blocks::invoke_args(completion as *mut u8, &[2, 0]);
    }
}
unsafe extern "C" fn ac_init(this: u64, _: u64, _reqs: u64) -> u64 { this }
unsafe extern "C" fn ac_get_del(this: u64, _: u64) -> u64 {
    AC_DELS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).copied().unwrap_or(0)
}
unsafe extern "C" fn ac_set_del(this: u64, _: u64, del: u64) {
    AC_DELS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, del);
}
unsafe extern "C" fn ac_perform(this: u64, _: u64) {
    let del = ac_get_del(this, 0);
    if del != 0 && unsafe { rt::msg_send(del, "respondsToSelector:", &[rt::selector("authorizationController:didCompleteWithError:")]) } & 1 != 0 {
        let dom = ns("com.apple.AuthenticationServices.AuthorizationError");
        let err = unsafe { rt::msg_send(rt::class_by_name("NSError"), "errorWithDomain:code:userInfo:", &[dom, 1004, 0]) };
        unsafe { rt::msg_send(del, "authorizationController:didCompleteWithError:", &[this, err]) };
    }
}

unsafe extern "C" fn pk_configured(_c: u64, _: u64) -> u64 {
    // Check whether a FIDO2/CTAP platform or HID authenticator is present on Linux.
    let has_fido = std::fs::read_dir("/sys/class/hidraw")
        .map(|d| d.flatten().any(|e| {
            std::fs::read_to_string(e.path().join("device/uevent"))
                .map(|s| s.to_lowercase().contains("fido") || s.to_lowercase().contains("yubikey"))
                .unwrap_or(false)
        }))
        .unwrap_or(false);
    u64::from(has_fido)
}
unsafe extern "C" fn pk_auth_state(_this: u64, _: u64) -> i64 {
    // ASAuthorizationWebBrowserPlatformPublicKeyCredentialAuthorizationState: 0=Authorized, 1=NotDetermined, 2=Denied
    if pk_configured(0, 0) != 0 { 1 } else { 2 }
}
unsafe extern "C" fn pk_req_auth(_this: u64, _: u64, completion: u64) {
    if completion != 0 {
        let state = pk_auth_state(0, 0) as u64;
        crate::frameworks::blocks::invoke_args(completion as *mut u8, &[state]);
    }
}
unsafe extern "C" fn pk_creds(_this: u64, _: u64, _rp: u64, completion: u64) {
    if completion != 0 {
        let empty = crate::frameworks::corefoundation::cf::bridge::arr_new(&[], false) as u64;
        crate::frameworks::blocks::invoke_args(completion as *mut u8, &[empty]);
        crate::frameworks::corefoundation::cf::bridge::release(empty as _);
    }
}

pub fn resolve(name: &str) -> Option<u64> {
    let text = match name {
        "_ASWebAuthenticationSessionErrorDomain" => AS_DOMAIN,
        "_ASAuthorizationErrorDomain" => "com.apple.AuthenticationServices.AuthorizationError",
        "_ASAuthorizationScopeEmail" => "email",
        "_ASAuthorizationScopeFullName" => "name",
        "_ASAuthorizationOperationLogin" => "ASAuthorizationOperationLogin",
        "_ASAuthorizationOperationRefresh" => "ASAuthorizationOperationRefresh",
        "_ASAuthorizationOperationImplicit" => "ASAuthorizationOperationImplicit",
        "_ASAuthorizationOperationLogout" => "ASAuthorizationOperationLogout",
        "_ASAuthorizationPublicKeyCredentialAttestationKindNone" => "none",
        "_ASAuthorizationPublicKeyCredentialAttestationKindDirect" => "direct",
        "_ASAuthorizationPublicKeyCredentialAttestationKindIndirect" => "indirect",
        "_ASAuthorizationPublicKeyCredentialAttestationKindEnterprise" => "enterprise",
        "_ASAuthorizationPublicKeyCredentialUserVerificationPreferenceDiscouraged" => "discouraged",
        "_ASAuthorizationPublicKeyCredentialUserVerificationPreferencePreferred" => "preferred",
        "_ASAuthorizationPublicKeyCredentialUserVerificationPreferenceRequired" => "required",
        _ => return None,
    };
    Some(string_constant(text))
}
