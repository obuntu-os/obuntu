//! A small D-Bus client: calls, signals, and objects others can call.

use std::collections::HashMap;
use std::io::{Error, ErrorKind, Read, Result as Io, Write};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Byte(u8),
    Bool(bool),
    I16(i16),
    U16(u16),
    I32(i32),
    U32(u32),
    I64(i64),
    U64(u64),
    F64(f64),
    Str(String),
    Path(String),
    Sig(String),
    /// With the signature of what is in it.
    Array(String, Vec<Value>),
    Struct(Vec<Value>),
    Entry(Box<(Value, Value)>),
    /// An open file, which whoever it is sent to gets one of their own of.
    File(i32),
    Variant(Box<Value>),
}
impl From<&str> for Value {
    fn from(s: &str) -> Value {
        // A text on the bus has no zeros in it.
        Value::Str(s.replace('\0', ""))
    }
}
impl Value {
    pub fn variant(self) -> Value {
        Value::Variant(Box::new(self))
    }
    pub fn strings(all: &[&str]) -> Value {
        Value::Array("s".into(), all.iter().map(|&s| s.into()).collect())
    }
    /// `a{sv}`.
    pub fn table(all: Vec<(&str, Value)>) -> Value {
        Value::Array("{sv}".into(), all.into_iter().map(|(k, v)| Value::Entry(Box::new((k.into(), v.variant())))).collect())
    }
    pub fn text(&self) -> Option<&str> {
        match self {
            Value::Str(s) | Value::Path(s) | Value::Sig(s) => Some(s),
            Value::Variant(v) => v.text(),
            _ => None,
        }
    }
    pub fn number(&self) -> Option<i64> {
        Some(match *self {
            Value::Byte(n) => n as i64,
            Value::Bool(n) => n as i64,
            Value::I16(n) => n as i64,
            Value::U16(n) => n as i64,
            Value::I32(n) => n as i64,
            Value::U32(n) => n as i64,
            Value::I64(n) => n,
            Value::U64(n) => n as i64,
            Value::F64(n) => n as i64,
            Value::Variant(ref v) => return v.number(),
            _ => return None,
        })
    }
    pub fn items(&self) -> &[Value] {
        match self {
            Value::Array(_, v) | Value::Struct(v) => v,
            Value::Variant(v) => v.items(),
            _ => &[],
        }
    }
    /// What a table has for a name.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.items().iter().find_map(|e| match e {
            Value::Entry(e) if e.0.text() == Some(key) => Some(if let Value::Variant(v) = &e.1 { &**v } else { &e.1 }),
            _ => None,
        })
    }
    fn signature(&self) -> String {
        match self {
            Value::Byte(_) => "y".into(),
            Value::Bool(_) => "b".into(),
            Value::I16(_) => "n".into(),
            Value::U16(_) => "q".into(),
            Value::I32(_) => "i".into(),
            Value::U32(_) => "u".into(),
            Value::I64(_) => "x".into(),
            Value::U64(_) => "t".into(),
            Value::F64(_) => "d".into(),
            Value::Str(_) => "s".into(),
            Value::Path(_) => "o".into(),
            Value::Sig(_) => "g".into(),
            Value::Array(of, _) => format!("a{of}"),
            Value::Struct(v) => format!("({})", v.iter().map(Value::signature).collect::<String>()),
            Value::Entry(e) => format!("{{{}{}}}", e.0.signature(), e.1.signature()),
            Value::Variant(_) => "v".into(),
            Value::File(_) => "h".into(),
        }
    }
}

fn alignment(signature: &str) -> usize {
    match signature.bytes().next() {
        Some(b'y' | b'g' | b'v') => 1,
        Some(b'n' | b'q') => 2,
        Some(b'x' | b't' | b'd' | b'(' | b'{') => 8,
        _ => 4,
    }
}
/// The first whole type of a signature, and what is after it.
fn first(signature: &str) -> Option<(&str, &str)> {
    let b = signature.as_bytes();
    let n = match b.first()? {
        b'a' => 1 + first(&signature[1..])?.0.len(),
        open @ (b'(' | b'{') => {
            let close = if *open == b'(' { b')' } else { b'}' };
            let mut depth = 0;
            1 + b.iter().position(|c| {
                depth += (c == open) as i32 - (*c == close) as i32;
                depth == 0
            })?
        }
        _ => 1,
    };
    Some(signature.split_at(n))
}

#[derive(Default)]
struct Out(Vec<u8>, Vec<i32>);
impl Out {
    fn align(&mut self, n: usize) {
        self.0.resize(self.0.len().next_multiple_of(n), 0);
    }
    fn put<const N: usize>(&mut self, b: [u8; N]) {
        self.align(N);
        self.0.extend(b);
    }
    fn write(&mut self, v: &Value) {
        match v {
            Value::Byte(n) => self.0.push(*n),
            Value::Bool(n) => self.put((*n as u32).to_le_bytes()),
            Value::I16(n) => self.put(n.to_le_bytes()),
            Value::U16(n) => self.put(n.to_le_bytes()),
            Value::I32(n) => self.put(n.to_le_bytes()),
            Value::U32(n) => self.put(n.to_le_bytes()),
            Value::I64(n) => self.put(n.to_le_bytes()),
            Value::U64(n) => self.put(n.to_le_bytes()),
            Value::F64(n) => self.put(n.to_le_bytes()),
            Value::Str(s) | Value::Path(s) => {
                self.put((s.len() as u32).to_le_bytes());
                self.0.extend(s.as_bytes());
                self.0.push(0);
            }
            Value::Sig(s) => {
                self.0.push(s.len() as u8);
                self.0.extend(s.as_bytes());
                self.0.push(0);
            }
            Value::Array(of, all) => {
                self.put([0; 4]);
                let at = self.0.len();
                self.align(alignment(of));
                let from = self.0.len();
                all.iter().for_each(|v| self.write(v));
                let n = (self.0.len() - from) as u32;
                self.0[at - 4..at].copy_from_slice(&n.to_le_bytes());
            }
            Value::Struct(all) => {
                self.align(8);
                all.iter().for_each(|v| self.write(v));
            }
            Value::Entry(e) => {
                self.align(8);
                self.write(&e.0);
                self.write(&e.1);
            }
            // The files go beside the message, which has their places among them.
            Value::File(fd) => {
                self.put((self.1.len() as u32).to_le_bytes());
                self.1.push(*fd);
            }
            Value::Variant(v) => {
                self.write(&Value::Sig(v.signature()));
                self.write(v);
            }
        }
    }
}

struct In<'a> {
    b: &'a [u8],
    at: usize,
    big: bool,
}
impl In<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.at = self.at.next_multiple_of(N);
        let mut b: [u8; N] = self.b.get(self.at..self.at + N)?.try_into().ok()?;
        self.at += N;
        if self.big {
            b.reverse();
        }
        Some(b)
    }
    fn text(&mut self, n: usize) -> Option<String> {
        let s = String::from_utf8_lossy(self.b.get(self.at..self.at.checked_add(n)?)?).into_owned();
        self.at += n + 1;
        Some(s)
    }
    fn read(&mut self, signature: &str, depth: usize) -> Option<Value> {
        const DEEPEST: usize = 64;
        if depth > DEEPEST {
            return None;
        }
        Some(match signature.bytes().next()? {
            b'y' => Value::Byte(self.take::<1>()?[0]),
            b'b' => Value::Bool(u32::from_le_bytes(self.take()?) != 0),
            b'n' => Value::I16(i16::from_le_bytes(self.take()?)),
            b'q' => Value::U16(u16::from_le_bytes(self.take()?)),
            b'i' => Value::I32(i32::from_le_bytes(self.take()?)),
            b'u' | b'h' => Value::U32(u32::from_le_bytes(self.take()?)),
            b'x' => Value::I64(i64::from_le_bytes(self.take()?)),
            b't' => Value::U64(u64::from_le_bytes(self.take()?)),
            b'd' => Value::F64(f64::from_le_bytes(self.take()?)),
            c @ (b's' | b'o') => {
                let n = u32::from_le_bytes(self.take()?) as usize;
                let s = self.text(n)?;
                if c == b's' { Value::Str(s) } else { Value::Path(s) }
            }
            b'g' => {
                let n = self.take::<1>()?[0] as usize;
                Value::Sig(self.text(n)?)
            }
            b'v' => {
                let n = self.take::<1>()?[0] as usize;
                let s = self.text(n)?;
                self.read(first(&s)?.0, depth + 1)?.variant()
            }
            b'a' => {
                let of = &signature[1..];
                let n = u32::from_le_bytes(self.take()?) as usize;
                self.at = self.at.next_multiple_of(alignment(of));
                let end = self.at.checked_add(n).filter(|&e| e <= self.b.len())?;
                let mut all = Vec::new();
                while self.at < end {
                    all.push(self.read(of, depth + 1)?);
                }
                Value::Array(of.into(), all)
            }
            b'(' => {
                self.at = self.at.next_multiple_of(8);
                Value::Struct(self.all(&signature[1..signature.len() - 1], depth + 1)?)
            }
            b'{' => {
                self.at = self.at.next_multiple_of(8);
                let mut two = self.all(&signature[1..signature.len() - 1], depth + 1)?;
                let v = two.pop()?;
                Value::Entry(Box::new((two.pop()?, v)))
            }
            _ => return None,
        })
    }
    fn all(&mut self, mut signature: &str, depth: usize) -> Option<Vec<Value>> {
        let mut out = Vec::new();
        while !signature.is_empty() {
            let (one, rest) = first(signature)?;
            out.push(self.read(one, depth)?);
            signature = rest;
        }
        Some(out)
    }
}

const CALL: u8 = 1;
const ANSWER: u8 = 2;
const ERROR: u8 = 3;
const SIGNAL: u8 = 4;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    kind: u8,
    no_answer: bool,
    serial: u32,
    answers: u32,
    pub path: String,
    pub interface: String,
    pub member: String,
    error: String,
    to: String,
    pub sender: String,
    pub body: Vec<Value>,
}
impl Message {
    /// The message, and the files that go with it.
    fn bytes(&self) -> (Vec<u8>, Vec<i32>) {
        let mut body = Out::default();
        self.body.iter().for_each(|v| body.write(v));
        let signature: String = self.body.iter().map(Value::signature).collect();
        let texts = [(1, &self.path), (2, &self.interface), (3, &self.member), (4, &self.error), (6, &self.to), (8, &signature)];
        let mut fields: Vec<Value> = Vec::new();
        for (code, s) in texts.into_iter().filter(|f| !f.1.is_empty()) {
            let v = match code {
                1 => Value::Path(s.clone()),
                8 => Value::Sig(s.clone()),
                _ => Value::Str(s.clone()),
            };
            fields.push(Value::Struct(vec![Value::Byte(code), v.variant()]));
        }
        if self.answers != 0 {
            fields.push(Value::Struct(vec![Value::Byte(5), Value::U32(self.answers).variant()]));
        }
        if !body.1.is_empty() {
            fields.push(Value::Struct(vec![Value::Byte(9), Value::U32(body.1.len() as u32).variant()]));
        }
        let mut out = Out(vec![b'l', self.kind, self.no_answer as u8, 1], Vec::new());
        out.write(&Value::U32(body.0.len() as u32));
        out.write(&Value::U32(self.serial));
        out.write(&Value::Array("(yv)".into(), fields));
        out.align(8);
        out.0.extend(body.0);
        (out.0, body.1)
    }
    fn read(from: &mut impl Read) -> Io<Message> {
        const LARGEST: usize = 128 << 20;
        let bad = || Error::from(ErrorKind::InvalidData);
        let mut b = vec![0u8; 16];
        from.read_exact(&mut b)?;
        let big = b[0] == b'B';
        let word = |at: usize| {
            let w: [u8; 4] = b[at..at + 4].try_into().unwrap_or_default();
            if big { u32::from_be_bytes(w) } else { u32::from_le_bytes(w) }
        };
        let (body, serial, fields) = (word(4) as usize, word(8), word(12) as usize);
        let start = (16 + fields).next_multiple_of(8);
        if start > LARGEST || body > LARGEST {
            return Err(bad());
        }
        let (kind, no_answer) = (b[1], b[2] & 1 != 0);
        b.resize(start + body, 0);
        from.read_exact(&mut b[16..])?;
        let mut m = Message { kind, no_answer, serial, ..Default::default() };
        let mut signature = String::new();
        let mut i = In { b: &b, at: 12, big };
        for f in i.read("a(yv)", 0).ok_or_else(bad)?.items() {
            let [code, v] = f.items() else { continue };
            let s = v.text().unwrap_or_default().to_owned();
            match code.number() {
                Some(1) => m.path = s,
                Some(2) => m.interface = s,
                Some(3) => m.member = s,
                Some(4) => m.error = s,
                Some(5) => m.answers = v.number().unwrap_or(0) as u32,
                Some(6) => m.to = s,
                Some(7) => m.sender = s,
                Some(8) => signature = s,
                _ => {}
            }
        }
        m.body = In { b: &b[start..], at: 0, big }.all(&signature, 0).ok_or_else(bad)?;
        Ok(m)
    }
}

/// Sends the first of some bytes with files beside them; how many went.
fn send_with(s: &UnixStream, bytes: &[u8], files: &[i32]) -> Io<usize> {
    use std::ffi::c_void;
    use std::os::fd::AsRawFd;
    #[repr(C)]
    struct Part {
        at: *const c_void,
        n: usize,
    }
    #[repr(C)]
    struct Sent {
        to: usize,
        to_size: u32,
        parts: *const Part,
        count: usize,
        beside: *const c_void,
        beside_size: usize,
        flags: i32,
    }
    extern "C" {
        fn sendmsg(fd: i32, what: *const Sent, flags: i32) -> isize;
    }
    const SOCKET: i32 = 1;
    const FILES: i32 = 1;
    // Its size, whose it is and what: then the files, all in whole words.
    let size = 16 + 4 * files.len();
    let mut beside = vec![0u64; size.div_ceil(8)];
    beside[0] = size as u64;
    let words = unsafe { std::slice::from_raw_parts_mut(beside.as_mut_ptr() as *mut i32, beside.len() * 2) };
    (words[2], words[3]) = (SOCKET, FILES);
    words[4..4 + files.len()].copy_from_slice(files);
    let part = Part { at: bytes.as_ptr() as *const c_void, n: bytes.len() };
    let m = Sent { to: 0, to_size: 0, parts: &part, count: 1, beside: beside.as_ptr() as *const c_void, beside_size: beside.len() * 8, flags: 0 };
    let n = unsafe { sendmsg(s.as_raw_fd(), &m, 0) };
    if n < 0 { Err(Error::last_os_error()) } else { Ok(n as usize) }
}

type Answer = Result<Vec<Value>, String>;
type OnSignal = Arc<dyn Fn(&Message) + Send + Sync>;
/// Answers a call, or says that there is no such method.
type Object = Arc<dyn Fn(&Message) -> Option<Vec<Value>> + Send + Sync>;

pub struct Bus {
    out: Mutex<UnixStream>,
    serial: AtomicU32,
    waiting: Mutex<HashMap<u32, mpsc::Sender<Answer>>>,
    signals: Mutex<Vec<OnSignal>>,
    objects: Mutex<HashMap<String, Object>>,
    gone: AtomicBool,
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn socket(address: &str) -> Io<UnixStream> {
    let mut last = Error::from(ErrorKind::AddrNotAvailable);
    for one in address.split(';') {
        let Some(rest) = one.strip_prefix("unix:") else { continue };
        for (key, value) in rest.split(',').filter_map(|p| p.split_once('=')) {
            let tried = match key {
                "path" => UnixStream::connect(unescaped(value)),
                "abstract" => SocketAddr::from_abstract_name(unescaped(value)).and_then(|a| UnixStream::connect_addr(&a)),
                _ => continue,
            };
            match tried {
                Ok(s) => return Ok(s),
                Err(e) => last = e,
            }
        }
    }
    Err(last)
}
fn unescaped(s: &str) -> String {
    let mut out = Vec::new();
    let mut b = s.bytes();
    while let Some(c) = b.next() {
        let hex = (c == b'%').then(|| [b.next(), b.next()].map(|d| d.and_then(|d| (d as char).to_digit(16)).unwrap_or(0) as u8));
        out.push(hex.map_or(c, |[h, l]| h << 4 | l));
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Bus {
    pub fn connect(address: &str) -> Io<Arc<Bus>> {
        extern "C" {
            fn getuid() -> u32;
        }
        let mut s = socket(address)?;
        let me: String = unsafe { getuid() }.to_string().bytes().map(|b| format!("{b:02x}")).collect();
        s.set_read_timeout(Some(Duration::from_secs(5)))?;
        s.write_all(format!("\0AUTH EXTERNAL {me}\r\n").as_bytes())?;
        let mut answer = Vec::new();
        while !answer.ends_with(b"\r\n") {
            let mut b = [0];
            s.read_exact(&mut b)?;
            answer.push(b[0]);
        }
        if !answer.starts_with(b"OK ") {
            return Err(Error::from(ErrorKind::PermissionDenied));
        }
        // It is told that files may come; one that cannot pass them on says so when one does.
        s.write_all(b"NEGOTIATE_UNIX_FD\r\n")?;
        let mut answer = Vec::new();
        while !answer.ends_with(b"\r\n") {
            let mut b = [0];
            s.read_exact(&mut b)?;
            answer.push(b[0]);
        }
        s.write_all(b"BEGIN\r\n")?;
        s.set_read_timeout(None)?;
        let mut from = s.try_clone()?;
        let bus = Arc::new(Bus {
            out: Mutex::new(s),
            serial: AtomicU32::new(1),
            waiting: Mutex::default(),
            signals: Mutex::default(),
            objects: Mutex::default(),
            gone: AtomicBool::new(false),
        });
        let theirs = bus.clone();
        obuntu_abi_darwin::gs_tls::spawn_named("desktop-bus", move || {
            while let Ok(m) = Message::read(&mut from) {
                obuntu_abi_foundation::support::pooled(|| theirs.handle(m));
            }
            theirs.gone.store(true, Ordering::Release);
            locked(&theirs.waiting).clear();
        })?;
        bus.daemon("Hello", vec![]).map_err(Error::other)?;
        Ok(bus)
    }
    /// The desktop's bus; tried again when it was not there or went away.
    pub fn session() -> Option<Arc<Bus>> {
        static BUS: Mutex<Option<Arc<Bus>>> = Mutex::new(None);
        let mut b = locked(&BUS);
        if b.as_ref().is_none_or(|b| b.gone.load(Ordering::Acquire)) {
            *b = Bus::another();
        }
        b.clone()
    }
    /// A connection of its own to the same bus: what is on it goes when it ends.
    pub fn another() -> Option<Arc<Bus>> {
        let address = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok().or_else(|| Some(format!("unix:path={}/bus", std::env::var("XDG_RUNTIME_DIR").ok()?)))?;
        Bus::connect(&address).ok()
    }
    pub fn end(&self) {
        let _ = locked(&self.out).shutdown(std::net::Shutdown::Both);
    }
    fn send(&self, mut m: Message) -> Io<()> {
        if m.serial == 0 {
            m.serial = self.serial.fetch_add(1, Ordering::Relaxed);
        }
        let (bytes, files) = m.bytes();
        let mut out = locked(&self.out);
        if files.is_empty() {
            return out.write_all(&bytes);
        }
        let n = send_with(&out, &bytes, &files)?;
        out.write_all(&bytes[n..])
    }
    fn handle(&self, m: Message) {
        match m.kind {
            ANSWER | ERROR => {
                if let Some(to) = locked(&self.waiting).remove(&m.answers) {
                    let text = m.body.first().and_then(|v| v.text()).unwrap_or_default();
                    let _ = to.send(if m.kind == ERROR { Err(format!("{}: {text}", m.error)) } else { Ok(m.body) });
                }
            }
            SIGNAL => {
                let all = locked(&self.signals).clone();
                all.iter().for_each(|f| f(&m));
            }
            CALL => {
                let object = locked(&self.objects).get(&m.path).cloned();
                let answer = object.and_then(|o| o(&m));
                if m.no_answer {
                    return;
                }
                let mut back = Message { kind: ANSWER, answers: m.serial, to: m.sender, ..Default::default() };
                match answer {
                    Some(body) => back.body = body,
                    None => {
                        back.kind = ERROR;
                        back.error = "org.freedesktop.DBus.Error.UnknownMethod".into();
                        back.body = vec!["There is no such method".into()];
                    }
                }
                let _ = self.send(back);
            }
            _ => {}
        }
    }
    /// Calls a method and waits for its answer. Not for the thread that hears signals.
    pub fn call(&self, to: &str, path: &str, interface: &str, member: &str, body: Vec<Value>) -> Answer {
        self.call_within(to, path, interface, member, body, Duration::from_secs(25))
    }
    /// The same for what takes long.
    pub fn call_within(&self, to: &str, path: &str, interface: &str, member: &str, body: Vec<Value>, patience: Duration) -> Answer {
        let serial = self.serial.fetch_add(1, Ordering::Relaxed);
        let (tell, hear) = mpsc::channel();
        locked(&self.waiting).insert(serial, tell);
        let m = Message { kind: CALL, serial, to: to.into(), path: path.into(), interface: interface.into(), member: member.into(), body, ..Default::default() };
        self.send(m).map_err(|e| e.to_string())?;
        hear.recv_timeout(patience).unwrap_or_else(|_| {
            locked(&self.waiting).remove(&serial);
            Err("no answer".into())
        })
    }
    fn daemon(&self, member: &str, body: Vec<Value>) -> Answer {
        const BUS: &str = "org.freedesktop.DBus";
        self.call(BUS, "/org/freedesktop/DBus", BUS, member, body)
    }
    /// Has `f` hear the signals of an interface, on the bus's own thread.
    pub fn hear(&self, interface: &str, f: impl Fn(&Message) + Send + Sync + 'static) -> Answer {
        let wanted = interface.to_owned();
        locked(&self.signals).push(Arc::new(move |m| {
            if m.interface == wanted {
                f(m)
            }
        }));
        self.daemon("AddMatch", vec![format!("type='signal',interface='{interface}'").as_str().into()])
    }
    pub fn signal(&self, path: &str, interface: &str, member: &str, body: Vec<Value>) {
        let _ = self.send(Message { kind: SIGNAL, no_answer: true, path: path.into(), interface: interface.into(), member: member.into(), body, ..Default::default() });
    }
    /// Has `f` answer the calls to a path.
    pub fn serve(&self, path: &str, f: impl Fn(&Message) -> Option<Vec<Value>> + Send + Sync + 'static) {
        locked(&self.objects).insert(path.into(), Arc::new(f));
    }
    /// Goes by a name others can find; false if someone else has it.
    pub fn own(&self, name: &str) -> bool {
        const DO_NOT_QUEUE: u32 = 4;
        self.daemon("RequestName", vec![name.into(), Value::U32(DO_NOT_QUEUE)]).is_ok_and(|b| matches!(b.first().and_then(Value::number), Some(1 | 4)))
    }
    pub fn give_up(&self, name: &str) {
        let _ = self.daemon("ReleaseName", vec![name.into()]);
    }
}

/// A bus of its own for a test, never the desktop's. It can start nothing: a second portal of
/// the person's would unmount the first one's files and end it.
#[cfg(any(test, feature = "testing"))]
pub struct TestBus(std::process::Child, pub String, std::path::PathBuf);
#[cfg(any(test, feature = "testing"))]
impl TestBus {
    #[allow(clippy::new_without_default)]
    pub fn new() -> TestBus {
        use std::io::BufRead;
        use std::os::unix::fs::DirBuilderExt;
        static N: AtomicU32 = AtomicU32::new(0);
        // Short, as a socket's path has at most 107 bytes.
        let own = std::path::PathBuf::from(format!("/tmp/obuntu-bus-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&own);
        std::fs::DirBuilder::new().mode(0o700).create(&own).unwrap();
        // Without a folder of services there is none that it could start.
        let settings = format!(
            r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:path={}/bus</listen><policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>"#,
            own.display()
        );
        std::fs::write(own.join("settings"), settings).unwrap();
        // It ends when this process does, whose end of the pipe is closed then.
        const RUN: &str = r#"dbus-daemon --config-file="$XDG_RUNTIME_DIR/settings" --nofork --print-address=1 2>/dev/null & read _; kill $!; rm -rf "$XDG_RUNTIME_DIR""#;
        let piped = std::process::Stdio::piped;
        let mut c = std::process::Command::new("sh");
        c.args(["-c", RUN]).env("XDG_RUNTIME_DIR", &own).env("GTK_USE_PORTAL", "0").env_remove("DBUS_SESSION_BUS_ADDRESS").env_remove("WAYLAND_DISPLAY").env_remove("DISPLAY");
        let mut c = c.stdin(piped()).stdout(piped()).stderr(std::process::Stdio::null()).spawn().unwrap();
        let mut address = String::new();
        std::io::BufReader::new(c.stdout.take().unwrap()).read_line(&mut address).unwrap();
        TestBus(c, address.trim().into(), own)
    }
}
#[cfg(any(test, feature = "testing"))]
impl Drop for TestBus {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
        let _ = std::fs::remove_dir_all(&self.2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The person's own portals must not be started a second time by a test.
    #[test]
    fn a_tests_bus_can_start_nothing() {
        let t = TestBus::new();
        let b = Bus::connect(&t.1).unwrap();
        let can = b.daemon("ListActivatableNames", vec![]).unwrap();
        assert_eq!(can[0].items(), ["org.freedesktop.DBus".into()]);
        assert!(b.call("org.freedesktop.portal.Documents", "/org/freedesktop/portal/documents", "org.freedesktop.portal.Documents", "GetMountPoint", vec![]).is_err());
    }
    #[test]
    fn a_message_is_read_as_it_was_written() {
        let picture = Value::Struct(vec![Value::I32(1), Value::Bool(true), Value::Array("y".into(), vec![Value::Byte(7), Value::Byte(8)])]);
        let body = vec![
            Value::Byte(1),
            Value::table(vec![("urgency", Value::Byte(2)), ("long", Value::I64(-5)), ("image", picture), ("list", Value::strings(&["a", "", "ü"]))]),
            Value::Array("{sv}".into(), vec![]),
            Value::F64(0.5),
            Value::U16(9),
            Value::Path("/a/b".into()),
        ];
        let m = Message { kind: CALL, serial: 7, path: "/x".into(), interface: "a.b".into(), member: "C".into(), to: "d.e".into(), body, ..Default::default() };
        let b = m.bytes().0;
        assert_eq!(Message::read(&mut &b[..]).unwrap(), m);
        assert_eq!(m.body[1].get("long").and_then(Value::number), Some(-5));
        // Cut short anywhere it is an error, and never a crash.
        for n in 0..b.len() {
            assert!(Message::read(&mut &b[..n]).is_err());
        }
    }

    #[test]
    fn two_talk_over_a_bus() {
        let t = TestBus::new();
        let (a, b) = (Bus::connect(&t.1).unwrap(), Bus::connect(&t.1).unwrap());
        assert!(a.own("org.obuntu.Test"));
        assert!(!b.own("org.obuntu.Test"));
        a.serve("/it", |m| (m.member == "Twice").then(|| vec![Value::I32(m.body[0].number().unwrap() as i32 * 2)]));
        assert_eq!(b.call("org.obuntu.Test", "/it", "org.obuntu.Test", "Twice", vec![Value::I32(21)]), Ok(vec![Value::I32(42)]));
        assert!(b.call("org.obuntu.Test", "/it", "org.obuntu.Test", "Thrice", vec![]).unwrap_err().contains("UnknownMethod"));
        assert!(b.call("org.obuntu.Nobody", "/it", "org.obuntu.Test", "Twice", vec![]).is_err());
        let (tell, heard) = mpsc::channel();
        let tell = Mutex::new(tell);
        b.hear("org.obuntu.Test", move |m| drop(tell.lock().unwrap().send(m.body.clone()))).unwrap();
        a.signal("/it", "org.obuntu.Test", "Said", vec!["hello".into()]);
        assert_eq!(heard.recv_timeout(Duration::from_secs(5)).unwrap(), vec!["hello".into()]);
    }
}
