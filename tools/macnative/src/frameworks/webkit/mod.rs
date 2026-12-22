//! WebKit, SafariServices and AuthenticationServices web sign-in, without WebKit.
//!
//! Web content runs in the user's default browser (Obuntu Default apps; Zen = Gecko), started
//! with a per-app profile and driven over WebDriver BiDi (`bidi.rs`): navigation, script
//! evaluation, `window.webkit.messageHandlers` bridges, user scripts, JavaScript dialogs and
//! sign-in redirect capture. The page lives in a tab of that browser (Zen cannot open extra windows
//! over BiDi), not inside the app's own window (Wayland cannot reparent foreign surfaces).
//!
//! Implemented: WKWebView (loadRequest incl. form POST, loadHTMLString, loadData, loadFileURL, reload,
//! goBack/Forward, evaluateJavaScript, callAsyncJavaScript, navigation + UI delegate callbacks incl.
//! JavaScript alert/confirm/prompt), WKWebViewConfiguration (userContentController, websiteDataStore,
//! processPool), WKUserContentController (script message handlers incl. with-reply, user scripts),
//! WKWebsiteDataStore (default / identifier / non-persistent; cookies), SFSafariViewController
//! (opens the default browser), SFAuthenticationSession and ASWebAuthenticationSession.
//!
//! Not implemented (the loader / unrecognized-selector report stops the program, nothing is faked):
//! WKHTTPCookieStore (no NSHTTPCookie yet), URL scheme handlers, WKPreferences, snapshots,
//! window.open popups, messages from sub-frames, request headers of loadRequest, data types other than
//! cookies in removeData*, ASAuthorizationController / SSO, SFChooseIdentityPanel,
//! `additionalHeaderFields`. The web view's frame/superview (NSView) belongs to AppKit.

#![allow(non_snake_case, clippy::missing_safety_doc)]

mod auth;
pub mod bidi;
mod data;
mod driver;
mod safari;
mod view;

use crate::frameworks::blocks;
use crate::frameworks::corefoundation::cf::bridge;
use crate::frameworks::dispatch;
use crate::frameworks::objc as rt;
use driver::json::Json;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};

// ----- Objective-C helpers shared by the web classes -----

pub fn cls(name: &str) -> u64 {
    rt::class_by_name(name)
}
pub unsafe fn send(recv: u64, sel: &str, args: &[u64]) -> u64 {
    rt::msg_send(recv, sel, args)
}
pub fn auto(o: u64) -> u64 {
    if o == 0 {
        0
    } else {
        rt::push_autorelease(o)
    }
}
/// Autoreleased NSString.
pub fn ns(s: &str) -> u64 {
    auto(bridge::str_new(s, false) as u64)
}
pub fn text(o: u64) -> String {
    if o == 0 {
        return String::new();
    }
    bridge::str_text(o as _).unwrap_or_default()
}
pub fn cstr(p: u64) -> String {
    if p == 0 {
        return String::new();
    }
    unsafe { CStr::from_ptr(p as *const c_char).to_string_lossy().into_owned() }
}
pub unsafe fn kind_of(o: u64, class: &str) -> bool {
    let c = cls(class);
    o != 0 && c != 0 && send(o, "isKindOfClass:", &[c]) & 0xFF != 0
}
pub unsafe fn responds(o: u64, sel: &str) -> bool {
    o != 0 && send(o, "respondsToSelector:", &[rt::selector(sel)]) & 0xFF != 0
}
pub fn retain(o: u64) -> u64 {
    if o != 0 {
        unsafe { send(o, "retain", &[]) };
    }
    o
}
pub fn release(o: u64) {
    if o != 0 {
        unsafe { send(o, "release", &[]) };
    }
}
pub fn add(c: u64, sel: &str, imp: usize, ty: &str) {
    rt::add_method(c, sel, imp as u64, ty, false);
}
pub fn add_class(c: u64, sel: &str, imp: usize, ty: &str) {
    rt::add_method(c, sel, imp as u64, ty, true);
}

pub unsafe fn ns_url(s: &str) -> u64 {
    send(cls("NSURL"), "URLWithString:", &[ns(s)])
}
pub unsafe fn url_string(u: u64) -> String {
    if u == 0 {
        return String::new();
    }
    text(send(u, "absoluteString", &[]))
}

pub unsafe fn ns_error(domain: &str, code: i64, msg: &str) -> u64 {
    let key = ns("NSLocalizedDescription");
    let info = auto(bridge::dict_from(&[key as _], &[ns(msg) as _], false) as u64);
    send(cls("NSError"), "errorWithDomain:code:userInfo:", &[ns(domain), code as u64, info])
}

/// Arguments of `blocks::invoke_args`-style calls: copies the block first so it outlives the caller.
pub fn keep_block(b: u64) -> u64 {
    if b == 0 {
        0
    } else {
        blocks::copy(b as *const u8) as u64
    }
}
/// Calls (and releases) a block the app handed us, with up to four integer-class arguments.
pub fn finish_block(b: u64, args: &[u64]) {
    if b == 0 {
        return;
    }
    blocks::invoke_args(b as *mut u8, args);
    blocks::release(b as *mut u8);
}

// ----- blocks made here (decision handlers, reply handlers) -----

#[repr(C)]
struct RBlock {
    isa: u64,
    flags: i32,
    reserved: i32,
    invoke: u64,
    desc: *const BDesc,
    cap: *mut c_void,
}
#[repr(C)]
struct BDesc {
    reserved: u64,
    size: u64,
}
static BDESC: BDesc = BDesc { reserved: 0, size: std::mem::size_of::<RBlock>() as u64 };
type BlockFn = Box<dyn FnOnce(&[u64]) + Send>;

unsafe extern "C" fn block_invoke(b: *mut RBlock, a0: u64, a1: u64, a2: u64) {
    let cap = (*b).cap as *mut Mutex<Option<BlockFn>>;
    if cap.is_null() {
        return;
    }
    let f = (*cap).lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(f) = f {
        f(&[a0, a1, a2]);
    }
}

/// A global-style block object whose body runs `f` once with the (up to three) integer arguments.
pub fn make_block(f: impl FnOnce(&[u64]) + Send + 'static) -> u64 {
    let cap: *mut Mutex<Option<BlockFn>> = Box::into_raw(Box::new(Mutex::new(Some(Box::new(f) as BlockFn))));
    let b = Box::new(RBlock {
        isa: &blocks::NS_GLOBAL as *const u8 as u64,
        flags: 1 << 28,
        reserved: 0,
        invoke: block_invoke as usize as u64,
        desc: &BDESC,
        cap: cap as *mut c_void,
    });
    Box::into_raw(b) as u64
}

// ----- main queue -----

static INLINE: AtomicBool = AtomicBool::new(false);
/// Tests: run delegate callbacks on the calling (worker) thread instead of the main queue.
pub fn set_inline_callbacks(on: bool) {
    INLINE.store(on, Ordering::SeqCst);
}

extern "C" fn run_main(ctx: *mut c_void) {
    let f = unsafe { Box::from_raw(ctx as *mut Box<dyn FnOnce() + Send>) };
    let pool = rt::pool_push_token();
    f();
    rt::pool_pop_token(pool);
}

/// Delegate callbacks and completion handlers run on the app's main queue like in WebKit.
pub fn post_main(f: impl FnOnce() + Send + 'static) {
    if INLINE.load(Ordering::SeqCst) {
        let pool = rt::pool_push_token();
        f();
        rt::pool_pop_token(pool);
        return;
    }
    let boxed: Box<Box<dyn FnOnce() + Send>> = Box::new(Box::new(f));
    dispatch::async_raw(&dispatch::MAIN_SENTINEL as *const u8 as *mut c_void, run_main as usize, Box::into_raw(boxed) as usize);
}

/// ObjC pointers captured by closures that run on other threads.
#[derive(Clone, Copy)]
pub struct Obj(pub u64);
unsafe impl Send for Obj {}
unsafe impl Sync for Obj {}

// ----- JSON <-> Foundation -----

/// BiDi RemoteValue -> Foundation object (autoreleased). `None` for values with no Foundation form.
pub unsafe fn remote_to_ns(v: &Json) -> Option<u64> {
    let t = v.str_of("type");
    let val = v.at("value");
    Some(match t.as_str() {
        "undefined" => 0,
        "null" => send(cls("NSNull"), "null", &[]),
        "string" => ns(val.as_str().unwrap_or("")),
        "boolean" => auto(bridge::num_bool(val.as_bool().unwrap_or(false)) as u64),
        "number" => {
            let d = match val {
                Json::Num(n) => *n,
                Json::Str(s) => match s.as_str() {
                    "NaN" => f64::NAN,
                    "Infinity" => f64::INFINITY,
                    "-Infinity" => f64::NEG_INFINITY,
                    "-0" => -0.0,
                    _ => 0.0,
                },
                _ => 0.0,
            };
            auto(bridge::num_f64(d) as u64)
        }
        "bigint" => auto(bridge::num_i64(val.as_str().unwrap_or("0").parse::<i64>().unwrap_or(0)) as u64),
        "array" | "set" => {
            let mut items = Vec::new();
            for e in val.as_array().cloned().unwrap_or_default() {
                items.push(remote_to_ns(&e)?);
            }
            let items: Vec<u64> = items.into_iter().map(|o| if o == 0 { send(cls("NSNull"), "null", &[]) } else { o }).collect();
            auto(bridge::arr_new(&items.iter().map(|&x| x as _).collect::<Vec<_>>(), false) as u64)
        }
        "object" | "map" => {
            let mut keys = Vec::new();
            let mut vals = Vec::new();
            for pair in val.as_array().cloned().unwrap_or_default() {
                let k = pair.idx(0)?;
                let key = match k {
                    Json::Str(s) => ns(s),
                    other => remote_to_ns(other).filter(|&o| o != 0)?,
                };
                let o = remote_to_ns(pair.idx(1)?)?;
                keys.push(key);
                vals.push(if o == 0 { send(cls("NSNull"), "null", &[]) } else { o });
            }
            auto(bridge::dict_from(&keys.iter().map(|&x| x as _).collect::<Vec<_>>(), &vals.iter().map(|&x| x as _).collect::<Vec<_>>(), false) as u64)
        }
        "date" => {
            let secs = parse_iso_ms(val.as_str().unwrap_or("")).map(|ms| ms / 1000.0 - 978_307_200.0)?;
            auto(bridge::date_new(secs) as u64)
        }
        _ => return None,
    })
}

/// "2024-05-06T07:08:09.123Z" -> milliseconds since 1970 (UTC).
fn parse_iso_ms(s: &str) -> Option<f64> {
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-');
    let y: i64 = d.next()?.parse().ok()?;
    let m: i64 = d.next()?.parse().ok()?;
    let day: i64 = d.next()?.parse().ok()?;
    let time = time.trim_end_matches('Z');
    let (hms, frac) = match time.split_once('.') {
        Some((a, b)) => (a, b),
        None => (time, "0"),
    };
    let mut t = hms.split(':');
    let h: i64 = t.next()?.parse().ok()?;
    let mi: i64 = t.next()?.parse().ok()?;
    let se: i64 = t.next()?.parse().ok()?;
    let ms: f64 = format!("0.{frac}").parse::<f64>().ok()? * 1000.0;
    // days from civil
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = if y2 >= 0 { y2 } else { y2 - 399 } / 400;
    let yoe = y2 - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(((days * 86400 + h * 3600 + mi * 60 + se) as f64) * 1000.0 + ms.round())
}

/// Foundation object -> BiDi LocalValue.
pub unsafe fn ns_to_local(o: u64) -> Json {
    if o == 0 || kind_of(o, "NSNull") {
        return Json::obj().with("type", "null");
    }
    if kind_of(o, "NSString") {
        return Json::obj().with("type", "string").with("value", text(o));
    }
    if kind_of(o, "NSNumber") {
        if crate::frameworks::corefoundation::cf::type_id(o as _) == crate::frameworks::corefoundation::cf::TYPE_BOOLEAN as usize {
            return Json::obj().with("type", "boolean").with("value", bridge::bool_of(o as _));
        }
        return Json::obj().with("type", "number").with("value", bridge::num_as_f64(o as _).unwrap_or(0.0));
    }
    if kind_of(o, "NSArray") {
        let items: Vec<Json> = bridge::arr_values(o as _).into_iter().map(|e| ns_to_local(e as u64)).collect();
        return Json::obj().with("type", "array").with("value", Json::Arr(items));
    }
    if kind_of(o, "NSDictionary") {
        let mut pairs = Vec::new();
        for (k, v) in bridge::dict_pairs(o as _) {
            pairs.push(Json::Arr(vec![Json::Str(text(k as u64)), ns_to_local(v as u64)]));
        }
        return Json::obj().with("type", "object").with("value", Json::Arr(pairs));
    }
    Json::obj().with("type", "undefined")
}

/// Foundation property-list-ish object -> plain JSON text (for `postMessage` replies).
pub unsafe fn ns_to_json(o: u64) -> Json {
    if o == 0 || kind_of(o, "NSNull") {
        return Json::Null;
    }
    if kind_of(o, "NSString") {
        return Json::Str(text(o));
    }
    if kind_of(o, "NSNumber") {
        if crate::frameworks::corefoundation::cf::type_id(o as _) == crate::frameworks::corefoundation::cf::TYPE_BOOLEAN as usize {
            return Json::Bool(bridge::bool_of(o as _));
        }
        return Json::Num(bridge::num_as_f64(o as _).unwrap_or(0.0));
    }
    if kind_of(o, "NSArray") {
        return Json::Arr(bridge::arr_values(o as _).into_iter().map(|e| ns_to_json(e as u64)).collect());
    }
    if kind_of(o, "NSDictionary") {
        return Json::Obj(bridge::dict_pairs(o as _).into_iter().map(|(k, v)| (text(k as u64), ns_to_json(v as u64))).collect());
    }
    Json::Null
}

/// Foundation object from plain JSON (WKScriptMessage bodies).
pub unsafe fn json_to_ns(j: &Json) -> u64 {
    match j {
        Json::Null => send(cls("NSNull"), "null", &[]),
        Json::Bool(b) => auto(bridge::num_bool(*b) as u64),
        Json::Num(n) => auto(bridge::num_f64(*n) as u64),
        Json::Str(s) => ns(s),
        Json::Arr(a) => {
            let items: Vec<u64> = a.iter().map(|e| json_to_ns(e)).collect();
            auto(bridge::arr_new(&items.iter().map(|&x| x as _).collect::<Vec<_>>(), false) as u64)
        }
        Json::Obj(o) => {
            let keys: Vec<u64> = o.iter().map(|(k, _)| ns(k)).collect();
            let vals: Vec<u64> = o.iter().map(|(_, v)| json_to_ns(v)).collect();
            auto(bridge::dict_from(&keys.iter().map(|&x| x as _).collect::<Vec<_>>(), &vals.iter().map(|&x| x as _).collect::<Vec<_>>(), false) as u64)
        }
    }
}

// ----- generic property storage for the small WK* option classes -----

static PROPS: LazyLock<Mutex<HashMap<(u64, String), (u64, bool)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn prop_key_from_getter(name: &str) -> String {
    if let Some(rest) = name.strip_prefix("is") {
        if rest.chars().next().map(|c| c.is_uppercase()).unwrap_or(false) {
            return lower_first(rest);
        }
    }
    name.to_string()
}
fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}
fn prop_key_from_setter(name: &str) -> String {
    lower_first(name.trim_start_matches("set").trim_end_matches(':'))
}

pub fn prop_raw(obj: u64, key: &str) -> u64 {
    PROPS.lock().unwrap_or_else(|e| e.into_inner()).get(&(obj, key.to_string())).map(|v| v.0).unwrap_or(0)
}
pub fn set_prop_raw(obj: u64, key: &str, v: u64) {
    let old = PROPS.lock().unwrap_or_else(|e| e.into_inner()).insert((obj, key.to_string()), (v, false));
    if let Some((o, true)) = old {
        release(o);
    }
}
/// Retained object property (the previous value is released).
pub fn set_prop_obj(obj: u64, key: &str, v: u64) {
    let old = PROPS.lock().unwrap_or_else(|e| e.into_inner()).insert((obj, key.to_string()), (retain(v), true));
    if let Some((o, true)) = old {
        release(o);
    }
}
pub fn clear_props(obj: u64) {
    let olds: Vec<(u64, bool)> = {
        let mut g = PROPS.lock().unwrap_or_else(|e| e.into_inner());
        let keys: Vec<(u64, String)> = g.keys().filter(|(o, _)| *o == obj).cloned().collect();
        keys.into_iter().filter_map(|k| g.remove(&k)).collect()
    };
    for (v, owned) in olds {
        if owned {
            release(v);
        }
    }
}

pub extern "C" fn obj_getter(this: u64, sel: u64) -> u64 {
    prop_raw(this, &prop_key_from_getter(&cstr(sel)))
}
pub extern "C" fn obj_setter(this: u64, sel: u64, v: u64) {
    set_prop_obj(this, &prop_key_from_setter(&cstr(sel)), v);
}
pub extern "C" fn val_getter(this: u64, sel: u64) -> u64 {
    prop_raw(this, &prop_key_from_getter(&cstr(sel)))
}
pub extern "C" fn val_setter(this: u64, sel: u64, v: u64) {
    set_prop_raw(this, &prop_key_from_setter(&cstr(sel)), v);
}
/// Assign-style object property (delegates are not retained).
pub extern "C" fn weak_setter(this: u64, sel: u64, v: u64) {
    set_prop_raw(this, &prop_key_from_setter(&cstr(sel)), v);
}

pub fn getter_setter(c: u64, name: &str, kind: PropKind, ty: &str) {
    let setter = format!("set{}{}:", name[..1].to_uppercase(), &name[1..]);
    match kind {
        PropKind::Obj => {
            add(c, name, obj_getter as usize, &format!("{ty}@:"));
            add(c, &setter, obj_setter as usize, &format!("v@:{ty}"));
        }
        PropKind::Weak | PropKind::Val => {
            add(c, name, val_getter as usize, &format!("{ty}@:"));
            add(c, &setter, weak_setter as usize, &format!("v@:{ty}"));
        }
    }
}
#[derive(Clone, Copy)]
pub enum PropKind {
    /// Retained object.
    Obj,
    /// Assigned object (delegates).
    Weak,
    /// Scalar.
    Val,
}

// ----- registration -----

pub fn ensure() {
    crate::frameworks::appkit::ensure();
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        register();
    });
}

pub fn register() {
    data::register();
    view::register();
    safari::register();
    auth::register();
}

pub fn resolve(name: &str) -> Option<u64> {
    ensure();
    data::resolve(name).or_else(|| auth::resolve(name)).or_else(|| view::resolve(name))
}

/// A leaked pointer cell holding an immortal NSString (for `extern NSString *const` data symbols).
pub fn string_constant(text: &str) -> u64 {
    static CELLS: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
    let mut g = CELLS.lock().unwrap_or_else(|e| e.into_inner());
    *g.entry(text.to_string()).or_insert_with(|| {
        let s = bridge::str_immortal(text) as u64;
        Box::into_raw(Box::new(s)) as u64
    })
}

#[cfg(test)]
mod tests;
