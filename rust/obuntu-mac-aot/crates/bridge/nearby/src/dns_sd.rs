//! `dns_sd.h`.
//!
//! Not provided: records of other kinds, opening ports on a router, and other domains.

use crate::engine::{text_pairs, text_record, News, Service};
use crate::net::{hear, host_name, kind, socket_address, Work};
use obuntu_abi_darwin::guest_call::call_c;
use obuntu_abi_darwin::queues;
use obuntu_abi_foundation::support::P;
use std::collections::{HashMap, VecDeque};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

const DONE: i32 = 0;
const BAD_PARAMETER: i32 = -65540;
const BAD_REFERENCE: i32 = -65541;
const NO_KEY: i32 = -65538;
const ADD: u64 = 2;
const DOMAIN: &CStr = c"local.";

type Told = Box<dyn FnOnce(usize) + Send>;
#[derive(Default)]
struct Mail {
    waiting: VecDeque<Told>,
    /// Null until an app says so: it asks for itself then.
    queue: usize,
}
struct Reference {
    mail: Arc<(Mutex<Mail>, c_int)>,
    work: Option<Work>,
}
extern "C" {
    fn eventfd(from: u32, flags: c_int) -> c_int;
    fn read(fd: c_int, at: *mut c_void, n: usize) -> isize;
    fn write(fd: c_int, at: *const c_void, n: usize) -> isize;
    fn close(fd: c_int) -> c_int;
}
fn all() -> MutexGuard<'static, HashMap<usize, Reference>> {
    static A: OnceLock<Mutex<HashMap<usize, Reference>>> = OnceLock::new();
    A.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}
fn text(p: *const c_char) -> String {
    if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
}
fn c(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}
/// Has something told to an app: on its queue, or when it asks.
fn tell(id: usize, mail: &Arc<(Mutex<Mail>, c_int)>, f: Told) {
    let queue = {
        let mut m = mail.0.lock().unwrap_or_else(|e| e.into_inner());
        if m.queue == 0 {
            m.waiting.push_back(f);
            // As many as there are to be heard.
            let one = 1u64;
            unsafe { write(mail.1, &raw const one as *const c_void, 8) };
            return;
        }
        m.queue
    };
    on(queue, id, f);
}
fn on(queue: usize, id: usize, f: Told) {
    extern "C" fn go(job: *mut c_void) {
        let (id, f) = *unsafe { Box::from_raw(job as *mut (usize, Told)) };
        // One that was let go hears nothing more.
        if all().contains_key(&id) {
            f(id);
        }
    }
    queues::dispatch_async_f(queue as *mut c_void, Box::into_raw(Box::new((id, f))) as *mut c_void, go);
}
fn start(out: *mut usize, begin: impl FnOnce(usize, Arc<(Mutex<Mail>, c_int)>) -> Work) -> i32 {
    if out.is_null() {
        return BAD_PARAMETER;
    }
    // Counts down by one each time it is read.
    const EACH: c_int = 1;
    const CLOSED_BY_EXEC: c_int = 0o2000000;
    const NON_BLOCKING: c_int = 0o4000;
    let mail = Arc::new((Mutex::new(Mail::default()), unsafe { eventfd(0, EACH | CLOSED_BY_EXEC | NON_BLOCKING) }));
    let id = Arc::as_ptr(&mail) as usize;
    unsafe { *out = id };
    all().insert(id, Reference { mail: mail.clone(), work: None });
    let work = begin(id, mail);
    if let Some(r) = all().get_mut(&id) {
        r.work = Some(work);
    }
    DONE
}

extern "C" fn browse(out: *mut usize, _flags: u32, interface: u32, of: *const c_char, _domain: *const c_char, f: usize, context: u64) -> i32 {
    let k = kind(&text(of));
    if k.is_empty() || f == 0 {
        return BAD_PARAMETER;
    }
    start(out, |id, mail| {
        Work::browse(&k, hear(move |n| {
            let (s, flags) = match n {
                News::Found(s) => (s.clone(), ADD),
                News::Lost(s) => (s.clone(), 0),
                _ => return,
            };
            tell(id, &mail, Box::new(move |r| {
                let (name, kind) = (c(&s.name), c(&format!("{}.", s.kind)));
                call_c(f, &[r as u64, flags, interface as u64, 0, name.as_ptr() as u64, kind.as_ptr() as u64, DOMAIN.as_ptr() as u64, context]);
            }));
        }))
    })
}
extern "C" fn resolve(out: *mut usize, _flags: u32, interface: u32, name: *const c_char, of: *const c_char, _domain: *const c_char, f: usize, context: u64) -> i32 {
    let s = Service { name: text(name), kind: kind(&text(of)), ..Default::default() };
    if s.name.is_empty() || f == 0 {
        return BAD_PARAMETER;
    }
    start(out, |id, mail| {
        Work::resolve(&s, hear(move |n| {
            let News::Resolved(s) = n else { return };
            let s = s.clone();
            tell(id, &mail, Box::new(move |r| {
                // Dots and what is not a letter are written out in a whole name.
                let own: String = s.name.bytes().map(|b| match b {
                    b'.' | b'\\' => format!("\\{}", b as char),
                    b if b <= b' ' || b >= 0x7f => format!("\\{b:03}"),
                    b => (b as char).to_string(),
                }).collect();
                let (whole, host) = (c(&format!("{own}.{}.local.", s.kind)), c(&format!("{}.", s.host)));
                call_c(f, &[r as u64, 0, interface as u64, 0, whole.as_ptr() as u64, host.as_ptr() as u64, s.port.to_be() as u64, s.text.len() as u64, s.text.as_ptr() as u64, context]);
            }));
        }))
    })
}
#[allow(clippy::too_many_arguments)]
extern "C" fn register_service(out: *mut usize, _flags: u32, _interface: u32, name: *const c_char, of: *const c_char, _domain: *const c_char, host: *const c_char, port: u16, n: u16, said: *const u8, f: usize, context: u64) -> i32 {
    let said = if said.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(said, n as usize) }.to_vec() };
    let name = Some(text(name)).filter(|n| !n.is_empty()).unwrap_or_else(host_name);
    let s = Service { name, kind: kind(&text(of)), host: text(host).trim_end_matches('.').to_owned(), port: u16::from_be(port), text: said, ..Default::default() };
    if s.kind.is_empty() {
        return BAD_PARAMETER;
    }
    start(out, |id, mail| {
        Work::publish(s, hear(move |n| {
            let News::Published(s) = n else { return };
            let s = s.clone();
            if f != 0 {
                tell(id, &mail, Box::new(move |r| {
                    let (name, kind) = (c(&s.name), c(&format!("{}.", s.kind)));
                    call_c(f, &[r as u64, ADD, 0, name.as_ptr() as u64, kind.as_ptr() as u64, DOMAIN.as_ptr() as u64, context]);
                }));
            }
        }))
    })
}
extern "C" fn update(r: usize, _record: usize, _flags: u32, n: u16, said: *const u8, _lasts: u32) -> i32 {
    let said = if said.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(said, n as usize) }.to_vec() };
    match all().get(&r).and_then(|r| r.work.as_ref()) {
        Some(w) => {
            w.change_text(said);
            DONE
        }
        None => BAD_REFERENCE,
    }
}
/// The addresses of a computer, by the system's own way to find them.
extern "C" fn addresses(out: *mut usize, _flags: u32, interface: u32, _protocol: u32, host: *const c_char, f: usize, context: u64) -> i32 {
    let host = text(host);
    if host.is_empty() || f == 0 {
        return BAD_PARAMETER;
    }
    let r = start(out, |id, mail| {
        // It is known from a service of the computer's as well, when one is.
        let (own, name) = (mail, host.trim_end_matches('.').to_owned());
        let _ = obuntu_abi_darwin::gs_tls::spawn_named("addresses", move || {
            let found: Vec<std::net::IpAddr> = std::net::ToSocketAddrs::to_socket_addrs(&(name.as_str(), 0)).map(|a| a.map(|a| a.ip()).collect()).unwrap_or_default();
            const NO_SUCH_RECORD: i32 = -65554;
            const A_WHILE: u64 = 120;
            let count = found.len();
            for (i, a) in found.into_iter().enumerate() {
                let host = c(&format!("{name}."));
                tell(id, &own, Box::new(move |r| {
                    let at = socket_address(a, 0);
                    let more = (i + 1 < count) as u64;
                    call_c(f, &[r as u64, ADD | more, interface as u64, 0, host.as_ptr() as u64, at.as_ptr() as u64, A_WHILE, context]);
                }));
            }
            if count == 0 {
                let host = c(&format!("{name}."));
                tell(id, &own, Box::new(move |r| {
                    call_c(f, &[r as u64, 0, interface as u64, NO_SUCH_RECORD as u32 as u64, host.as_ptr() as u64, 0, 0, context]);
                }));
            }
        });
        Work::none()
    });
    r
}
extern "C" fn file(r: usize) -> c_int {
    all().get(&r).map_or(-1, |r| r.mail.1)
}
extern "C" fn process(r: usize) -> i32 {
    let Some(mail) = all().get(&r).map(|r| r.mail.clone()) else { return BAD_REFERENCE };
    // It waits until there is something, as apps that call this without looking expect.
    const IN: i32 = 1;
    unsafe { crate::net::poll(&mut [mail.1, IN], 1, -1) };
    let mut n = 0u64;
    unsafe { read(mail.1, &raw mut n as *mut c_void, 8) };
    let f = mail.0.lock().unwrap_or_else(|e| e.into_inner()).waiting.pop_front();
    if let Some(f) = f {
        f(r);
    }
    DONE
}
extern "C" fn set_queue(r: usize, queue: *mut c_void) -> i32 {
    let Some(mail) = all().get(&r).map(|r| r.mail.clone()) else { return BAD_REFERENCE };
    let old = {
        let mut m = mail.0.lock().unwrap_or_else(|e| e.into_inner());
        m.queue = queue as usize;
        if queue.is_null() { VecDeque::new() } else { std::mem::take(&mut m.waiting) }
    };
    old.into_iter().for_each(|f| on(queue as usize, r, f));
    DONE
}
extern "C" fn deallocate(r: usize) {
    let gone = all().remove(&r);
    if let Some(g) = gone {
        drop(g.work);
        unsafe { close(g.mail.1) };
    }
}

// ---------------------------------------------------------------- What a service says

/// What is in an app's 16 bytes for one.
struct Said {
    pairs: Vec<(String, Option<Vec<u8>>)>,
    bytes: Vec<u8>,
}
fn said<'a>(r: *mut *mut Said) -> Option<&'a mut Said> {
    unsafe { r.as_mut()?.as_mut() }
}
extern "C" fn t_create(r: *mut *mut Said, _room: u16, _buffer: *mut c_void) {
    if !r.is_null() {
        unsafe { *r = Box::into_raw(Box::new(Said { pairs: Vec::new(), bytes: Vec::new() })) };
    }
}
extern "C-unwind" fn t_set(r: *mut *mut Said, key: *const c_char, n: u8, v: *const u8) -> i32 {
    let (Some(s), k) = (said(r), text(key)) else { return BAD_PARAMETER };
    if k.is_empty() || k.contains('=') {
        return BAD_PARAMETER;
    }
    let v = (!v.is_null()).then(|| unsafe { std::slice::from_raw_parts(v, n as usize) }.to_vec());
    s.pairs.retain(|p| !p.0.eq_ignore_ascii_case(&k));
    s.pairs.push((k, v));
    s.bytes = text_record(&s.pairs);
    DONE
}
extern "C-unwind" fn t_remove(r: *mut *mut Said, key: *const c_char) -> i32 {
    let (Some(s), k) = (said(r), text(key)) else { return BAD_PARAMETER };
    let n = s.pairs.len();
    s.pairs.retain(|p| !p.0.eq_ignore_ascii_case(&k));
    s.bytes = text_record(&s.pairs);
    if s.pairs.len() < n { DONE } else { NO_KEY }
}
extern "C" fn t_length(r: *mut *mut Said) -> u16 {
    said(r).map_or(0, |s| s.bytes.len() as u16)
}
extern "C" fn t_bytes(r: *mut *mut Said) -> *const u8 {
    said(r).map_or(std::ptr::null(), |s| s.bytes.as_ptr())
}
extern "C" fn t_deallocate(r: *mut *mut Said) {
    if said(r).is_some() {
        drop(unsafe { Box::from_raw(std::mem::replace(&mut *r, std::ptr::null_mut())) });
    }
}
fn record<'a>(n: u16, at: *const u8) -> &'a [u8] {
    if at.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(at, n as usize) } }
}
extern "C" fn t_has(n: u16, at: *const u8, key: *const c_char) -> c_int {
    let k = text(key);
    text_pairs(record(n, at)).iter().any(|p| p.0.eq_ignore_ascii_case(&k)) as c_int
}
/// Where in a record a value is.
extern "C" fn t_value(n: u16, at: *const u8, key: *const c_char, size: *mut u8) -> *const u8 {
    let (b, k) = (record(n, at), text(key));
    let mut i = 0;
    while let Some(&n) = b.get(i) {
        let one = b.get(i + 1..i + 1 + n as usize).unwrap_or_default();
        let split = one.iter().position(|c| *c == b'=');
        if one[..split.unwrap_or(one.len())].eq_ignore_ascii_case(k.as_bytes()) && !k.is_empty() {
            let Some(s) = split else { return std::ptr::null() };
            if !size.is_null() {
                unsafe { *size = (one.len() - s - 1) as u8 };
            }
            return one[s + 1..].as_ptr();
        }
        i += 1 + n as usize;
    }
    std::ptr::null()
}
extern "C" fn t_count(n: u16, at: *const u8) -> u16 {
    text_pairs(record(n, at)).len() as u16
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let functions: &[(&'static str, P)] = &[
        ("_DNSServiceBrowse", browse as P),
        ("_DNSServiceResolve", resolve as P),
        ("_DNSServiceRegister", register_service as P),
        ("_DNSServiceUpdateRecord", update as P),
        ("_DNSServiceGetAddrInfo", addresses as P),
        ("_DNSServiceRefSockFD", file as P),
        ("_DNSServiceProcessResult", process as P),
        ("_DNSServiceSetDispatchQueue", set_queue as P),
        ("_DNSServiceRefDeallocate", deallocate as P),
        ("_TXTRecordCreate", t_create as P),
        ("_TXTRecordSetValue", t_set as P),
        ("_TXTRecordRemoveValue", t_remove as P),
        ("_TXTRecordGetLength", t_length as P),
        ("_TXTRecordGetBytesPtr", t_bytes as P),
        ("_TXTRecordDeallocate", t_deallocate as P),
        ("_TXTRecordContainsKey", t_has as P),
        ("_TXTRecordGetValuePtr", t_value as P),
        ("_TXTRecordGetCount", t_count as P),
    ];
    syms.extend(functions.iter().map(|&(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_service_says_is_written_and_read() {
        let mut r = [std::ptr::null_mut(); 2];
        let r = r.as_mut_ptr();
        t_create(r, 0, std::ptr::null_mut());
        assert_eq!((t_set(r, c"id".as_ptr(), 2, b"ab".as_ptr()), t_set(r, c"on".as_ptr(), 0, std::ptr::null()), t_set(r, c"a=b".as_ptr(), 0, std::ptr::null())), (DONE, DONE, BAD_PARAMETER));
        assert_eq!(record(t_length(r), t_bytes(r)), b"\x05id=ab\x02on");
        let mut n = 0;
        let v = t_value(t_length(r), t_bytes(r), c"ID".as_ptr(), &mut n);
        assert_eq!((record(n as u16, v), t_count(t_length(r), t_bytes(r)), t_has(t_length(r), t_bytes(r), c"on".as_ptr())), (&b"ab"[..], 2, 1));
        assert!(t_value(t_length(r), t_bytes(r), c"on".as_ptr(), &mut n).is_null());
        assert_eq!((t_remove(r, c"on".as_ptr()), t_remove(r, c"on".as_ptr()), t_length(r)), (DONE, NO_KEY, 6));
        t_deallocate(r);
        assert_eq!((t_length(r), process(1), file(1)), (0, BAD_REFERENCE, -1));
    }
}
