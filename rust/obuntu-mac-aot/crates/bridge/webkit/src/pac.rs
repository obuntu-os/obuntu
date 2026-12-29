//! Scripts that say which proxy an address goes through (`FindProxyForURL`).

use crate::jsc::api::*;
use crate::jsc::class::JSObjectMakeFunctionWithCallback;
use crate::jsc::object::JSObjectSetProperty;
use crate::jsc::engine::{Ctx, Ref};
use std::ffi::{CStr, CString};
use std::net::{IpAddr, ToSocketAddrs, UdpSocket};

/// What scripts may call, but for what needs the network.
const HELPERS: &str = r#"
function isPlainHostName(h) { return h.indexOf('.') < 0 && h.indexOf(':') < 0; }
function dnsDomainIs(h, d) { h = h.toLowerCase(); d = d.toLowerCase(); return h.length >= d.length && h.substring(h.length - d.length) === d; }
function localHostOrDomainIs(h, d) { return h === d || (h.indexOf('.') < 0 && d.lastIndexOf(h + '.', 0) === 0); }
function isResolvable(h) { return dnsResolve(h) !== null; }
function convert_addr(a) { var b = a.split('.'); return ((b[0] & 255) << 24 | (b[1] & 255) << 16 | (b[2] & 255) << 8 | b[3] & 255) >>> 0; }
function isInNet(h, net, mask) {
  if (!/^\d{1,3}(\.\d{1,3}){3}$/.test(h)) { h = dnsResolve(h); if (h === null) return false; }
  var m = convert_addr(mask); return (convert_addr(h) & m) === (convert_addr(net) & m);
}
function dnsDomainLevels(h) { return h.split('.').length - 1; }
function shExpMatch(s, p) {
  return new RegExp('^' + p.replace(/[.+^${}()|[\]\\]/g, '\\$&').replace(/\*/g, '.*').replace(/\?/g, '.') + '$').test(s);
}
function alert() {}
var __days = ['SUN', 'MON', 'TUE', 'WED', 'THU', 'FRI', 'SAT'];
var __months = ['JAN', 'FEB', 'MAR', 'APR', 'MAY', 'JUN', 'JUL', 'AUG', 'SEP', 'OCT', 'NOV', 'DEC'];
function __args(a) {
  a = Array.prototype.slice.call(a); var utc = a[a.length - 1] === 'GMT'; if (utc) a.pop();
  var d = new Date(); return [a, utc ? new Date(d.getTime() + d.getTimezoneOffset() * 60000) : d];
}
function __within(now, from, to) { return from <= to ? from <= now && now <= to : now >= from || now <= to; }
function weekdayRange() {
  var x = __args(arguments), a = x[0], from = __days.indexOf(a[0]), to = a.length > 1 ? __days.indexOf(a[1]) : from;
  return from >= 0 && to >= 0 && __within(x[1].getDay(), from, to);
}
function dateRange() {
  var x = __args(arguments), a = x[0], d = x[1], half = a.length > 1 ? a.length / 2 : 1;
  function read(l) {
    var r = {}; l.forEach(function (v) { if (typeof v === 'string') r.m = __months.indexOf(v); else if (v > 31) r.y = v; else r.d = v; }); return r;
  }
  function value(r) { return (r.y === undefined ? 0 : r.y * 10000) + (r.m === undefined ? 0 : r.m * 100) + (r.d === undefined ? 0 : r.d); }
  var from = read(a.slice(0, half)), to = a.length > 1 ? read(a.slice(half)) : from;
  var now = value({ y: from.y === undefined ? undefined : d.getFullYear(), m: from.m === undefined ? undefined : d.getMonth(), d: from.d === undefined ? undefined : d.getDate() });
  return from.y !== undefined ? value(from) <= now && now <= value(to) : __within(now, value(from), value(to));
}
function timeRange() {
  var x = __args(arguments), a = x[0], d = x[1], now = d.getHours() * 3600 + d.getMinutes() * 60 + d.getSeconds();
  if (a.length === 1) return d.getHours() === a[0];
  if (a.length === 2) return a[0] <= a[1] ? d.getHours() >= a[0] && d.getHours() < a[1] : d.getHours() >= a[0] || d.getHours() < a[1];
  var n = a.length / 2;
  function at(i) { return a[i] * 3600 + a[i + 1] * 60 + (n > 2 ? a[i + 2] : 0); }
  return __within(now, at(0), at(n));
}
"#;

unsafe extern "C" fn dns_resolve(c: *mut Ctx, _f: Ref, _this: Ref, n: usize, args: *const Ref, _e: *mut Ref) -> Ref {
    unsafe {
        let host = if n > 0 { words(c, *args) } else { String::new() };
        let at = (host.as_str(), 0u16).to_socket_addrs().ok().and_then(|mut a| a.find(|a| a.is_ipv4()));
        match at {
            Some(a) => value(c, &a.ip().to_string()),
            None => JSValueMakeNull(c),
        }
    }
}
unsafe extern "C" fn my_address(c: *mut Ctx, _f: Ref, _this: Ref, _n: usize, _args: *const Ref, _e: *mut Ref) -> Ref {
    // The one that would be used to go out; nothing is sent for it.
    let own = UdpSocket::bind("0.0.0.0:0").and_then(|s| s.connect("192.0.2.1:9").and_then(|_| s.local_addr())).map(|a| a.ip()).ok();
    unsafe { value(c, &own.unwrap_or(IpAddr::from([127, 0, 0, 1])).to_string()) }
}
unsafe fn js(s: &str) -> *mut JsStr {
    unsafe { JSStringCreateWithUTF8CString(CString::new(s.replace('\0', "")).unwrap_or_default().as_ptr()) }
}
unsafe fn value(c: *mut Ctx, s: &str) -> Ref {
    unsafe {
        let j = js(s);
        let v = JSValueMakeString(c, j);
        JSStringRelease(j);
        v
    }
}
unsafe fn words(c: *mut Ctx, v: Ref) -> String {
    unsafe {
        let s = JSValueToStringCopy(c, v, std::ptr::null_mut());
        if s.is_null() {
            return String::new();
        }
        let mut b = vec![0 as std::ffi::c_char; JSStringGetMaximumUTF8CStringSize(s)];
        JSStringGetUTF8CString(s, b.as_mut_ptr(), b.len());
        JSStringRelease(s);
        CStr::from_ptr(b.as_ptr()).to_string_lossy().into_owned()
    }
}
fn quoted(s: &str) -> String {
    let inside: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || c == ' ' { c.to_string() } else { c.encode_utf16(&mut [0; 2]).iter().map(|u| format!("\\u{u:04x}")).collect() }).collect();
    format!("\"{inside}\"")
}
fn run(script: &str, url: &str, host: &str) -> Result<String, String> {
    unsafe {
        let c = JSGlobalContextCreate(std::ptr::null_mut());
        if c.is_null() {
            return Err("there is no JavaScript here".into());
        }
        let mut failed: Ref = 0;
        let global = JSContextGetGlobalObject(c);
        for (name, f) in [("dnsResolve", dns_resolve as *const () as usize), ("myIpAddress", my_address as *const () as usize)] {
            let n = js(name);
            JSObjectSetProperty(c, global, n, JSObjectMakeFunctionWithCallback(c, n, f), 0, &mut failed);
            JSStringRelease(n);
        }
        let ask = format!("String(FindProxyForURL({}, {}))", quoted(url), quoted(host));
        let mut answer: Ref = 0;
        for s in [HELPERS, script, &ask] {
            let s = js(s);
            answer = JSEvaluateScript(c, s, 0, std::ptr::null_mut(), 1, &mut failed);
            JSStringRelease(s);
            if failed != 0 {
                break;
            }
        }
        let r = if failed == 0 { Ok(words(c, answer)) } else { Err(words(c, failed)) };
        JSGlobalContextRelease(c);
        r
    }
}
pub fn register() {
    obuntu_abi_foundation::proxies::set_runner(run);
}

#[cfg(test)]
mod tests {
    use super::run;

    #[test]
    fn a_script_says_the_proxy_of_an_address() {
        let script = r#"
            function FindProxyForURL(url, host) {
                if (isPlainHostName(host) || dnsDomainIs(host, '.inside.org')) return 'DIRECT';
                if (shExpMatch(url, 'http://*.pictures.org/*.png')) return 'PROXY pictures:81';
                if (isInNet(host, '10.0.0.0', '255.0.0.0')) return 'SOCKS ten:1080';
                if (host === 'when.org') return String([timeRange(0, 0, 0, 23, 59, 59), weekdayRange('SUN', 'SAT'), dateRange('JAN', 'DEC'), dateRange(1990, 1991), dnsDomainLevels(host)]);
                if (host === 'me.org') return myIpAddress();
                if (host === 'home.org') return String([dnsResolve('localhost'), localHostOrDomainIs('www', 'www.a.org')]);
                return 'PROXY p:8080; DIRECT';
            }"#;
        let ask = |u: &str, h: &str| run(script, u, h).unwrap();
        assert_eq!(ask("http://x/", "x"), "DIRECT");
        assert_eq!(ask("http://a.inside.org/", "a.inside.org"), "DIRECT");
        assert_eq!(ask("http://a.pictures.org/b/c.png", "a.pictures.org"), "PROXY pictures:81");
        assert_eq!(ask("http://10.1.2.3/", "10.1.2.3"), "SOCKS ten:1080");
        assert_eq!(ask("https://\"quoted\".org/", "8.8.8.8"), "PROXY p:8080; DIRECT");
        assert_eq!(ask("x", "when.org"), "true,true,true,false,1");
        assert_eq!(ask("x", "home.org"), "127.0.0.1,true");
        assert!(ask("x", "me.org").parse::<std::net::Ipv4Addr>().is_ok());
        assert!(run("function FindProxyForURL() { nothing.here }", "x", "x").unwrap_err().contains("nothing"));
    }
}
