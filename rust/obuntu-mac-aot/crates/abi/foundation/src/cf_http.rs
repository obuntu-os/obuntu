//! `CFHTTPMessage`: a request or an answer of HTTP as text, made and read.
//!
//! Not provided: signing in for an app (`CFHTTPMessageAddAuthentication` and the like).

use crate::support::*;
use std::collections::HashMap;

const NAME: &str = "OBCFHTTPMessage";

#[derive(Clone, Default)]
struct Message {
    is_request: bool,
    method: String,
    /// As it was given, or as the first line says.
    url: String,
    status: i64,
    /// All of the first line, for an answer.
    line: String,
    version: String,
    headers: Vec<(String, String)>,
    /// What came before the headers were whole.
    begun: Vec<u8>,
    whole: bool,
    body: Vec<u8>,
}
/// What an answer's number means, where the app does not say.
fn meaning(status: i64) -> &'static str {
    match status {
        100 => "Continue",
        101 => "Switching Protocols",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        413 => "Payload Too Large",
        416 => "Range Not Satisfiable",
        426 => "Upgrade Required",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}
impl Message {
    fn header(&self, name: &str) -> Option<String> {
        let all: Vec<&str> = self.headers.iter().filter(|h| h.0.eq_ignore_ascii_case(name)).map(|h| h.1.as_str()).collect();
        (!all.is_empty()).then(|| all.join(", "))
    }
    /// Whether it can be a message still.
    fn append(&mut self, b: &[u8]) -> bool {
        if self.whole {
            self.body.extend(b);
            return true;
        }
        self.begun.extend(b);
        // Lines end as they should or as some have them.
        let ends = |e: &[u8]| self.begun.windows(e.len()).position(|w| w == e).map(|i| (i, i + e.len()));
        let end = [ends(b"\r\n\r\n"), ends(b"\n\n")].into_iter().flatten().min();
        let Some((end, body)) = end else { return true };
        let begun = std::mem::take(&mut self.begun);
        self.body = begun[body..].to_vec();
        let head = String::from_utf8(begun[..end].to_vec()).unwrap_or_else(|e| e.into_bytes().iter().map(|b| *b as char).collect());
        let mut lines = head.lines();
        if !self.first(lines.next().unwrap_or_default()) {
            return false;
        }
        for l in lines {
            if l.starts_with([' ', '\t']) {
                // More of the one before.
                let Some(h) = self.headers.last_mut() else { return false };
                h.1 = format!("{} {}", h.1, l.trim());
            } else {
                let Some((k, v)) = l.split_once(':') else { return false };
                self.headers.push((k.trim().into(), v.trim().into()));
            }
        }
        self.whole = true;
        true
    }
    fn first(&mut self, l: &str) -> bool {
        let mut p = l.splitn(3, ' ');
        let (a, b, c) = (p.next().unwrap_or_default(), p.next().unwrap_or_default(), p.next().unwrap_or_default());
        if self.is_request {
            (self.method, self.url, self.version) = (a.into(), b.into(), c.trim().into());
            !a.is_empty() && !b.is_empty() && c.starts_with("HTTP/")
        } else {
            (self.version, self.status, self.line) = (a.into(), b.parse().unwrap_or(0), l.into());
            a.starts_with("HTTP/") && self.status > 0
        }
    }
    fn bytes(&self) -> Vec<u8> {
        if !self.whole {
            return self.begun.clone();
        }
        let mut s = if self.is_request {
            // A server is asked for a place in it.
            let place = match self.url.split_once("://") {
                Some((_, r)) => r.find(['/', '?']).map_or("/".into(), |i| if r[i..].starts_with('?') { format!("/{}", &r[i..]) } else { r[i..].into() }),
                None => self.url.clone(),
            };
            format!("{} {} {}\r\n", self.method, place.split('#').next().unwrap_or_default(), self.version)
        } else {
            format!("{}\r\n", self.line)
        };
        self.headers.iter().for_each(|(k, v)| s += &format!("{k}: {v}\r\n"));
        [(s + "\r\n").as_bytes(), &self.body].concat()
    }
}

fn read<R>(m: Id, f: impl FnOnce(&Message) -> R) -> Option<R> {
    is_a(m, NAME).then(|| with::<Message, _>(m, |m| f(m)))
}
fn new(m: Message) -> Id {
    objc_retain(make(class(NAME), m))
}
fn data(b: &[u8]) -> Id {
    objc_retain(send(class("NSData"), "dataWithBytes:length:", &[b.as_ptr() as usize, b.len()]))
}
fn bytes(d: Id) -> Vec<u8> {
    if d.is_null() {
        return Vec::new();
    }
    let (at, n) = (send(d, "bytes", &[]) as *const u8, send(d, "length", &[]) as usize);
    if at.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(at, n) }.to_vec() }
}
fn copy(s: Option<String>) -> Id {
    s.map_or(NIL, |s| objc_retain(text(&s)))
}
fn version(v: Id) -> String {
    string(v).filter(|v| !v.is_empty()).unwrap_or_else(|| "HTTP/1.1".into())
}
/// What goes on one line stays on it, whatever an app was given to put there.
fn one_line(s: String) -> String {
    s.chars().filter(|c| !matches!(c, '\r' | '\n' | '\0')).collect()
}

extern "C" fn create_empty(_alloc: Id, is_request: bool) -> Id {
    new(Message { is_request, ..Default::default() })
}
extern "C" fn create_request(_alloc: Id, method: Id, url: Id, v: Id) -> Id {
    let url = string(send(url, "absoluteString", &[])).unwrap_or_default();
    new(Message { is_request: true, method: one_line(string(method).unwrap_or_default()), url: one_line(url), version: version(v), whole: true, ..Default::default() })
}
extern "C" fn create_response(_alloc: Id, status: isize, said: Id, v: Id) -> Id {
    let (status, v) = (status as i64, version(v));
    let said = string(said).map_or_else(|| meaning(status).to_owned(), one_line);
    new(Message { status, line: format!("{v} {status} {said}").trim_end().into(), version: v, whole: true, ..Default::default() })
}
extern "C" fn create_copy(_alloc: Id, m: Id) -> Id {
    read(m, |m| m.clone()).map_or(NIL, new)
}
extern "C" fn append(m: Id, at: *const u8, n: isize) -> bool {
    if !is_a(m, NAME) || n < 0 || at.is_null() && n > 0 {
        return false;
    }
    let b = if n == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(at, n as usize) } };
    with::<Message, _>(m, |m| m.append(b))
}
extern "C" fn is_whole(m: Id) -> bool {
    read(m, |m| m.whole).unwrap_or(false)
}
extern "C" fn is_request(m: Id) -> bool {
    read(m, |m| m.is_request).unwrap_or(false)
}
extern "C" fn set_header(m: Id, name: Id, v: Id) {
    let (Some(k), v) = (string(name).map(one_line), string(v).map(one_line)) else { return };
    if is_a(m, NAME) {
        with::<Message, _>(m, |m| {
            let at = m.headers.iter().position(|h| h.0.eq_ignore_ascii_case(&k)).unwrap_or(m.headers.len());
            m.headers.retain(|h| !h.0.eq_ignore_ascii_case(&k));
            if let Some(v) = v {
                m.headers.insert(at.min(m.headers.len()), (k, v));
            }
        });
    }
}
extern "C" fn copy_header(m: Id, name: Id) -> Id {
    let k = string(name).unwrap_or_default();
    copy(read(m, |m| m.header(&k)).flatten())
}
extern "C" fn copy_headers(m: Id) -> Id {
    let Some(all) = read(m, |m| m.headers.iter().map(|h| (h.0.clone(), m.header(&h.0).unwrap_or_default())).collect::<Vec<_>>()) else { return NIL };
    let d = send(class("NSMutableDictionary"), "dictionary", &[]);
    let mut had: Vec<String> = Vec::new();
    for (k, v) in all {
        if !had.iter().any(|h| h.eq_ignore_ascii_case(&k)) {
            send(d, "setObject:forKey:", &[text(&v) as usize, text(&k) as usize]);
            had.push(k);
        }
    }
    objc_retain(d)
}
extern "C" fn set_body(m: Id, d: Id) {
    let b = bytes(d);
    if is_a(m, NAME) {
        with::<Message, _>(m, |m| m.body = b);
    }
}
extern "C" fn copy_body(m: Id) -> Id {
    match read(m, |m| m.whole.then(|| m.body.clone())).flatten() {
        Some(b) => data(&b),
        None => NIL,
    }
}
extern "C" fn copy_bytes(m: Id) -> Id {
    read(m, |m| m.bytes()).map_or(NIL, |b| data(&b))
}
extern "C" fn copy_method(m: Id) -> Id {
    copy(read(m, |m| (m.is_request && !m.method.is_empty()).then(|| m.method.clone())).flatten())
}
extern "C" fn copy_url(m: Id) -> Id {
    let Some((url, host)) = read(m, |m| (m.is_request && !m.url.is_empty()).then(|| (m.url.clone(), m.header("Host")))).flatten() else { return NIL };
    let make = |s: &str, base: Id| send(class("NSURL"), "URLWithString:relativeToURL:", &[text(s) as usize, base as usize]);
    let base = host.filter(|_| url.starts_with('/')).map_or(NIL, |h| make(&format!("http://{h}/"), NIL));
    objc_retain(make(&url, base))
}
extern "C" fn copy_line(m: Id) -> Id {
    copy(read(m, |m| (!m.is_request && !m.line.is_empty()).then(|| m.line.clone())).flatten())
}
extern "C" fn copy_version(m: Id) -> Id {
    copy(read(m, |m| (!m.version.is_empty()).then(|| m.version.clone())).flatten())
}
extern "C" fn status(m: Id) -> isize {
    read(m, |m| m.status as isize).unwrap_or(0)
}
const TYPE: usize = 340;
extern "C" fn type_id() -> usize {
    TYPE
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    define::<Message>(NAME, "NSObject");
    crate::toll_free::add_type(NAME, TYPE);
    let functions: &[(&'static str, P)] = &[
        ("_CFHTTPMessageGetTypeID", type_id as P),
        ("_CFHTTPMessageCreateEmpty", create_empty as P),
        ("_CFHTTPMessageCreateRequest", create_request as P),
        ("_CFHTTPMessageCreateResponse", create_response as P),
        ("_CFHTTPMessageCreateCopy", create_copy as P),
        ("_CFHTTPMessageAppendBytes", append as P),
        ("_CFHTTPMessageIsHeaderComplete", is_whole as P),
        ("_CFHTTPMessageIsRequest", is_request as P),
        ("_CFHTTPMessageSetHeaderFieldValue", set_header as P),
        ("_CFHTTPMessageCopyHeaderFieldValue", copy_header as P),
        ("_CFHTTPMessageCopyAllHeaderFields", copy_headers as P),
        ("_CFHTTPMessageSetBody", set_body as P),
        ("_CFHTTPMessageCopyBody", copy_body as P),
        ("_CFHTTPMessageCopySerializedMessage", copy_bytes as P),
        ("_CFHTTPMessageCopyRequestMethod", copy_method as P),
        ("_CFHTTPMessageCopyRequestURL", copy_url as P),
        ("_CFHTTPMessageCopyResponseStatusLine", copy_line as P),
        ("_CFHTTPMessageCopyVersion", copy_version as P),
        ("_CFHTTPMessageGetResponseStatusCode", status as P),
    ];
    syms.extend(functions.iter().map(|&(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(o: Id) -> String {
        string(objc_autorelease(o)).unwrap_or_default()
    }
    #[test]
    fn a_request_is_written_and_an_answer_is_read() {
        crate::init_foundation_classes();
        let mut syms = HashMap::new();
        register(&mut syms);
        pooled(|| {
            let url = send(class("NSURL"), "URLWithString:", &[text("https://a.org/chat?x=1#y") as usize]);
            let m = create_request(NIL, text("GET"), url, text("HTTP/1.1"));
            set_header(m, text("Host"), text("a.org"));
            set_header(m, text("Upgrade"), text("websocket\r\nX: y"));
            set_header(m, text("host"), text("b.org"));
            let b = objc_autorelease(copy_bytes(m));
            assert_eq!(bytes(b), b"GET /chat?x=1 HTTP/1.1\r\nhost: b.org\r\nUpgrade: websocketX: y\r\n\r\n");

            let r = create_empty(NIL, false);
            for part in ["HTTP/1.1 101 Switching", " Protocols\r\nSet-Cookie: a\r\nset-cookie: b\r\nLong: 1\r\n 2\r\n\r", "\nbo", "dy"] {
                assert!(append(r, part.as_ptr(), part.len() as isize));
            }
            assert!(is_whole(r) && !is_request(r));
            assert_eq!((status(r), said(copy_line(r)), said(copy_version(r))), (101, "HTTP/1.1 101 Switching Protocols".into(), "HTTP/1.1".into()));
            assert_eq!((said(copy_header(r, text("SET-COOKIE"))), said(copy_header(r, text("long")))), ("a, b".into(), "1 2".into()));
            assert_eq!(bytes(objc_autorelease(copy_body(r))), b"body");
            assert_eq!(send(objc_autorelease(copy_headers(r)), "count", &[]) as usize, 2);
            assert!(copy_header(r, text("None")).is_null() && copy_method(r).is_null());

            let q = create_empty(NIL, true);
            let b = b"POST /a?b HTTP/1.0\nHost: c.org:80\n\n";
            assert!(append(q, b.as_ptr(), b.len() as isize));
            assert_eq!((said(copy_method(q)), said(send(objc_autorelease(copy_url(q)), "absoluteString", &[]))), ("POST".into(), "http://c.org:80/a?b".into()));
            let bad = create_empty(NIL, false);
            assert!(!append(bad, b"what\n\n".as_ptr(), 6));
            let a = create_response(NIL, 404, NIL, NIL);
            assert_eq!(bytes(objc_autorelease(copy_bytes(a))), b"HTTP/1.1 404 Not Found\r\n\r\n");
        });
    }
}
