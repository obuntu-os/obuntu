//! The engine on the real network: a socket, a thread that waits for it, and what apps hold.
//! Neither is there before an app asks for something.

use crate::engine::{Engine, Hear, News, Service};
use crate::packet::Packet;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::os::fd::{AsRawFd, FromRawFd};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

extern "C" {
    fn socket(family: c_int, kind: c_int, protocol: c_int) -> c_int;
    fn setsockopt(fd: c_int, level: c_int, what: c_int, value: *const c_void, size: u32) -> c_int;
    fn bind(fd: c_int, to: *const c_void, size: u32) -> c_int;
    fn close(fd: c_int) -> c_int;
    pub(crate) fn poll(fds: *mut [i32; 2], n: usize, ms: c_int) -> c_int;
    fn eventfd(from: u32, flags: c_int) -> c_int;
    fn read(fd: c_int, at: *mut c_void, n: usize) -> isize;
    fn write(fd: c_int, at: *const c_void, n: usize) -> isize;
    fn getifaddrs(out: *mut *mut Interface) -> c_int;
    fn freeifaddrs(all: *mut Interface);
    fn gethostname(at: *mut c_char, n: usize) -> c_int;
}
#[repr(C)]
struct Interface {
    next: *mut Interface,
    name: *const c_char,
    flags: u32,
    address: *const u8,
    mask: *const u8,
    other: *const u8,
    data: *const c_void,
}
const PORT: u16 = 5353;
const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const CLOSED_BY_EXEC: c_int = 0o2000000;
const NON_BLOCKING: c_int = 0o4000;

struct Shared {
    engine: Engine,
    runs: bool,
}
fn shared() -> MutexGuard<'static, Shared> {
    static S: OnceLock<Mutex<Shared>> = OnceLock::new();
    S.get_or_init(|| {
        let mut engine = Engine::default();
        engine.host = host_name();
        Mutex::new(Shared { engine, runs: false })
    })
    .lock().unwrap_or_else(|e| e.into_inner())
}
pub fn host_name() -> String {
    let mut b = [0 as c_char; 256];
    unsafe { gethostname(b.as_mut_ptr(), b.len() - 1) };
    let n = unsafe { CStr::from_ptr(b.as_ptr()) }.to_string_lossy().into_owned();
    let n = n.split('.').next().unwrap_or_default().to_owned();
    if n.is_empty() { "computer".into() } else { n }
}
/// What the thread is woken with.
fn waker() -> c_int {
    static W: OnceLock<c_int> = OnceLock::new();
    *W.get_or_init(|| unsafe { eventfd(0, CLOSED_BY_EXEC | NON_BLOCKING) })
}
fn wake() {
    let one = 1u64;
    unsafe { write(waker(), &raw const one as *const c_void, 8) };
}
/// The addresses here of networks others are on too: not a tunnel, nor this computer alone.
fn networks() -> Vec<Ipv4Addr> {
    const UP: u32 = 1;
    const LOOPBACK: u32 = 8;
    const POINT_TO_POINT: u32 = 0x10;
    const MULTICAST: u32 = 0x1000;
    let (mut all, mut out) = (std::ptr::null_mut(), Vec::new());
    if unsafe { getifaddrs(&mut all) } != 0 {
        return out;
    }
    let mut at = all;
    while let Some(i) = unsafe { at.as_ref() } {
        let fit = i.flags & (UP | MULTICAST | LOOPBACK | POINT_TO_POINT) == UP | MULTICAST;
        if fit && !i.address.is_null() {
            let a = unsafe { std::slice::from_raw_parts(i.address, 8) };
            const INET: u16 = 2;
            if u16::from_ne_bytes([a[0], a[1]]) == INET {
                out.push(Ipv4Addr::new(a[4], a[5], a[6], a[7]));
            }
        }
        at = i.next;
    }
    unsafe { freeifaddrs(all) };
    if out.is_empty() {
        // Without a network, programs here still find each other.
        out.push(Ipv4Addr::LOCALHOST);
    }
    out
}
fn open() -> Option<UdpSocket> {
    const INET: c_int = 2;
    const DATAGRAMS: c_int = 2;
    const SOCKET: c_int = 1;
    const SHARE_ADDRESS: c_int = 2;
    const SHARE_PORT: c_int = 15;
    unsafe {
        let fd = socket(INET, DATAGRAMS | CLOSED_BY_EXEC, 0);
        if fd < 0 {
            return None;
        }
        let yes = 1i32;
        // Others here may listen as well.
        for what in [SHARE_ADDRESS, SHARE_PORT] {
            setsockopt(fd, SOCKET, what, &raw const yes as *const c_void, 4);
        }
        // Not what only others here asked for.
        const IP: c_int = 0;
        const ALL_GROUPS: c_int = 49;
        let no = 0i32;
        setsockopt(fd, IP, ALL_GROUPS, &raw const no as *const c_void, 4);
        let mut to = [0u8; 16];
        to[..2].copy_from_slice(&(INET as u16).to_ne_bytes());
        to[2..4].copy_from_slice(&PORT.to_be_bytes());
        if bind(fd, to.as_ptr() as *const c_void, 16) != 0 {
            close(fd);
            return None;
        }
        let s = UdpSocket::from_raw_fd(fd);
        s.set_nonblocking(true).ok()?;
        const FAR: u32 = 255;
        s.set_multicast_ttl_v4(FAR).ok()?;
        Some(s)
    }
}
fn send(s: &UdpSocket, networks: &[Ipv4Addr], p: &Packet) {
    let b = p.bytes();
    for n in networks {
        const IP: c_int = 0;
        const FROM: c_int = 32;
        let from = n.octets();
        unsafe { setsockopt(s.as_raw_fd(), IP, FROM, from.as_ptr() as *const c_void, 4) };
        let _ = s.send_to(&b, (GROUP, PORT));
    }
}
fn run() {
    let Some(s) = open() else {
        eprintln!("[obuntu-mac-aot] Services nearby cannot be looked for: {}", std::io::Error::last_os_error());
        shared().runs = false;
        return;
    };
    let (mut on, mut looked): (Vec<Ipv4Addr>, Option<Instant>) = (Vec::new(), None);
    loop {
        // Networks come and go.
        const OFTEN: Duration = Duration::from_secs(15);
        if looked.is_none_or(|l| l.elapsed() > OFTEN) {
            let now = networks();
            now.iter().filter(|n| !on.contains(n)).for_each(|n| {
                let _ = s.join_multicast_v4(&GROUP, n);
            });
            (on, looked) = (now, Some(Instant::now()));
        }
        let (out, next, news) = {
            let mut sh = shared();
            sh.engine.addresses = on.iter().map(|a| IpAddr::V4(*a)).collect();
            let (out, next) = sh.engine.due(Instant::now());
            (out, next, sh.engine.news())
        };
        out.iter().for_each(|p| send(&s, &on, p));
        news.iter().for_each(|(h, n)| h(n));
        const IN: i32 = 1;
        let mut wait = [[s.as_raw_fd(), IN], [waker(), IN]];
        let ms = next.saturating_duration_since(Instant::now()).min(OFTEN).as_millis() as c_int + 1;
        unsafe { poll(wait.as_mut_ptr(), 2, ms) };
        let mut n = 0u64;
        unsafe { read(waker(), &raw mut n as *mut c_void, 8) };
        let mut b = [0u8; 9000];
        while let Ok((n, from)) = s.recv_from(&mut b) {
            // Answers are only those of the port that is for this.
            let Some(p) = Packet::read(&b[..n]).filter(|p| !p.is_answer || from.port() == PORT) else { continue };
            let answer = shared().engine.take(Instant::now(), &p);
            if let Some(a) = answer {
                if from.port() == PORT {
                    send(&s, &on, &a);
                } else if let SocketAddr::V4(to) = from {
                    // One that asks from elsewhere is told by itself.
                    let _ = s.send_to(&a.bytes(), to);
                }
            }
        }
    }
}

/// Something an app looks for or tells of, for as long as this is there.
pub struct Work(u64);
impl Work {
    fn new(f: impl FnOnce(&mut Engine) -> u64) -> Work {
        let (id, starts) = {
            let mut s = shared();
            (f(&mut s.engine), !std::mem::replace(&mut s.runs, true))
        };
        if starts && obuntu_abi_darwin::gs_tls::spawn_named("services nearby", run).is_err() {
            shared().runs = false;
        }
        wake();
        Work(id)
    }
    /// Nothing that has to be ended.
    pub fn none() -> Work {
        Work(0)
    }
    pub fn browse(kind: &str, hear: Hear) -> Work {
        Work::new(|e| e.browse(Instant::now(), kind, hear))
    }
    pub fn resolve(s: &Service, hear: Hear) -> Work {
        Work::new(|e| e.resolve(Instant::now(), s, hear))
    }
    pub fn publish(s: Service, hear: Hear) -> Work {
        Work::new(|e| e.publish(Instant::now(), s, hear))
    }
    pub fn change_text(&self, text: Vec<u8>) {
        shared().engine.change_text(Instant::now(), self.0, text);
        wake();
    }
}
impl Drop for Work {
    fn drop(&mut self) {
        let bye = shared().engine.end(self.0);
        if let (Some(p), Some(s)) = (bye, open()) {
            send(&s, &networks(), &p);
        }
    }
}
/// The kind of a service as apps write it: `_x._tcp`, `_x._tcp.`, or with others after it.
pub fn kind(s: &str) -> String {
    s.split(',').next().unwrap_or_default().trim_end_matches('.').trim_end_matches(".local").to_owned()
}
pub fn hear(f: impl Fn(&News) + Send + Sync + 'static) -> Hear {
    std::sync::Arc::new(f)
}
/// An address as Macs have it in memory.
pub fn socket_address(a: IpAddr, port: u16) -> Vec<u8> {
    let p = port.to_be_bytes();
    match a {
        IpAddr::V4(a) => [&[16, 2, p[0], p[1]][..], &a.octets(), &[0; 8]].concat(),
        IpAddr::V6(a) => [&[28, 30, p[0], p[1], 0, 0, 0, 0][..], &a.octets(), &[0; 4]].concat(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// On a network of the test's own, which nobody else is on.
    fn within_isolated_network() {
        assert_eq!(networks(), [Ipv4Addr::LOCALHOST], "this is not a network of its own");
        let wait = Duration::from_secs(8);
        let teller = || {
            let (t, r) = mpsc::channel();
            let t = Mutex::new(t);
            (hear(move |n| drop(t.lock().unwrap().send(n.clone()))), r)
        };
        let (h, published) = teller();
        let s = Service { name: "Lamp.1".into(), kind: "_lamp._tcp".into(), port: 1234, text: b"\x04on=1".to_vec(), ..Default::default() };
        let p = Work::publish(s, h);
        assert!(matches!(published.recv_timeout(wait), Ok(News::Published(s)) if s.name == "Lamp.1"));
        let (h, browsed) = teller();
        let _b = Work::browse("_lamp._tcp", h);
        let Ok(News::Found(s)) = browsed.recv_timeout(wait) else { panic!("not found") };
        assert_eq!((s.name.as_str(), s.kind.as_str()), ("Lamp.1", "_lamp._tcp"));
        let (h, resolved) = teller();
        let _r = Work::resolve(&s, h);
        let Ok(News::Resolved(s)) = resolved.recv_timeout(wait) else { panic!("not looked up") };
        assert_eq!((s.port, &s.text[..], &s.addresses[..]), (1234, &b"\x04on=1"[..], &[IpAddr::V4(Ipv4Addr::LOCALHOST)][..]));
        p.change_text(b"\x04on=0".to_vec());
        assert!(matches!(resolved.recv_timeout(wait), Ok(News::Resolved(s)) if s.text == b"\x04on=0"));
        drop(p);
        assert!(matches!(browsed.recv_timeout(wait), Ok(News::Lost(s)) if s.name == "Lamp.1"));
    }
    #[test]
    fn services_are_told_of_found_and_lost_on_a_network() {
        if std::env::var_os("OBUNTU_NEARBY_IN_NETNS").is_some() {
            within_isolated_network();
            return;
        }
        let run = |args: &[&str]| {
            std::process::Command::new("bwrap")
                .args(["--dev-bind", "/", "/", "--unshare-net", "--"])
                .args(args)
                .env("OBUNTU_NEARBY_IN_NETNS", "1")
                .output()
        };
        // Where a system does not let programs have a network of their own there is nothing to test on.
        if !run(&["true"]).is_ok_and(|o| o.status.success()) {
            return eprintln!("no network of its own here: not tested");
        }
        let me = std::env::current_exe().unwrap();
        let o = run(&[
            me.to_str().unwrap(),
            "--exact",
            "net::tests::services_are_told_of_found_and_lost_on_a_network",
            "--nocapture",
        ])
        .unwrap();
        assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        assert!(String::from_utf8_lossy(&o.stdout).contains("1 passed"));
    }
}
