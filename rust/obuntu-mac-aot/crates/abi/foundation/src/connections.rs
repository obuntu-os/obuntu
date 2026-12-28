//! `NSConnection` and `NSDistantObject`: objects of one process that another calls as if they were
//! its own. A connection that has a name listens at a socket in the folder where the programs of
//! this person meet; every other end that comes gets a connection of its own.
//!
//! A message goes as its selector, its types and what is in its arguments. Text, numbers, data,
//! dates and collections of those are copied, as is all that is marked `bycopy`; other objects stay
//! where they are and the other side gets one that stands for them. While an answer is waited for,
//! questions from the other side are answered.
//!
//! Messages do not go by the ports a connection has. Not provided: connections to a port of another
//! program, hosts other than this one, authentication, and delegates that handle requests themselves.

use crate::invocation::{result_and_arguments, size_of_type};
use crate::support::*;
use obuntu_abi_darwin::{cf_fd, mach_ipc_broker, runloop as rl};
use obuntu_abi_objc::dispatch::objc_release;
use obuntu_abi_objc::exceptions::catching;
use obuntu_abi_objc::selector::intern_sel;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::{c_int, c_void, CStr, CString};
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

const DEFAULT_MODE: &str = "kCFRunLoopDefaultMode";
const REPLY_MODE: &str = "NSConnectionReplyMode";
const DIED: &str = "NSConnectionDidDieNotification";
const BEGAN: &str = "NSConnectionDidInitializeNotification";
/// A time out nobody waits for.
const NEVER: f64 = 1e9;

// ----- what goes over the wire -----

const CALL: u8 = 1;
const ANSWER: u8 = 2;
const THROWN: u8 = 3;
/// Asks for the types of a method.
const TYPES: u8 = 4;
/// The other side has no use for an object any more.
const LET_GO: u8 = 5;
const LARGEST: usize = 1 << 30;

struct Frame {
    kind: u8,
    id: u32,
    body: Vec<u8>,
}

const NOTHING: u8 = 0;
const BYTES: u8 = 1;
const COPY: u8 = 2;
/// An object of the one that sends.
const MINE: u8 = 3;
/// An object of the one that gets it.
const YOURS: u8 = 4;
const WORDS: u8 = 5;
/// What a pointer points to, and room to put something.
const AT: u8 = 6;
const ROOM: u8 = 7;

#[derive(Default)]
struct Writer(Vec<u8>);
impl Writer {
    fn number(&mut self, v: u64) {
        self.0.extend(v.to_le_bytes());
    }
    fn bytes(&mut self, b: &[u8]) {
        self.number(b.len() as u64);
        self.0.extend(b);
    }
}
struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn number(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn bytes(&mut self) -> Option<&'a [u8]> {
        let n = usize::try_from(self.number()?).ok()?;
        self.take(n)
    }
}

// ----- a connection -----

/// What an app sees of a connection is an object; this is what goes with it.
struct Connection {
    /// The other end, once there is one.
    line: Option<UnixStream>,
    listener: Option<(UnixListener, PathBuf)>,
    came: Vec<u8>,
    frames: VecDeque<Frame>,
    answers: HashMap<u32, Frame>,
    next: u32,
    /// Objects the other side was given, by number, with how often.
    given: HashMap<u64, (Held, u64)>,
    numbers: HashMap<usize, u64>,
    last_number: u64,
    /// Those that stand for objects of the other side.
    proxies: HashMap<u64, Weak>,
    root: Held,
    /// What an app takes for the way messages come.
    port: Held,
    delegate: Weak,
    run_loop: usize,
    modes: Vec<String>,
    /// The `CFFileDescriptor` that tells when there is something to read.
    watch: usize,
    request_timeout: f64,
    reply_timeout: f64,
    valid: bool,
    /// Whether it was told of as dead.
    told: bool,
    counts: [u64; 4],
}
impl Default for Connection {
    fn default() -> Connection {
        Connection {
            line: None,
            listener: None,
            came: Vec::new(),
            frames: VecDeque::new(),
            answers: HashMap::new(),
            next: 1,
            given: HashMap::new(),
            numbers: HashMap::new(),
            last_number: 0,
            proxies: HashMap::new(),
            root: Held::default(),
            port: Held::default(),
            delegate: Weak::default(),
            run_loop: rl::cf_runloop_get_current() as usize,
            modes: vec![DEFAULT_MODE.into(), REPLY_MODE.into()],
            watch: 0,
            request_timeout: NEVER,
            reply_timeout: NEVER,
            valid: true,
            told: false,
            counts: [0; 4],
        }
    }
}
unsafe impl Send for Connection {}

/// Connections stay for as long as they are in use, whoever else holds them.
static IN_USE: Mutex<Vec<Held>> = Mutex::new(Vec::new());
fn in_use() -> MutexGuard<'static, Vec<Held>> {
    IN_USE.lock().unwrap_or_else(|e| e.into_inner())
}
fn of<R>(c: Id, f: impl FnOnce(&mut Connection) -> R) -> R {
    with::<Connection, R>(c, f)
}
fn new_connection() -> Id {
    let c = make(class("NSConnection"), Connection::default());
    notify(BEGAN, c, NIL);
    c
}

/// Where a name is met. Names can be longer than the path of a socket.
fn place(name: &str) -> PathBuf {
    let h = |seed: u64| name.bytes().fold(seed, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    mach_ipc_broker::meeting_place().join(format!("do-{:016x}{:016x}", h(0xcbf2_9ce4_8422_2325), h(0x9e37_79b9_7f4a_7c15)))
}

extern "C" fn readable(f: *mut c_void, _: usize, c: *mut c_void) {
    let c = Held::new(c);
    if of(c.get(), |s| s.valid) {
        cf_fd::cf_file_descriptor_enable_callbacks(f, 1);
        pooled(|| look(c.get()));
    }
}
/// Has the run loop tell when there is something to read.
fn watch(c: Id) {
    let (fd, run_loop, modes) = of(c, |s| {
        let fd = s.line.as_ref().map(|l| l.as_raw_fd()).or(s.listener.as_ref().map(|l| l.0.as_raw_fd()));
        (fd, s.run_loop as *mut c_void, s.modes.clone())
    });
    let Some(fd) = fd else { return };
    unwatch(c);
    let context = cf_fd::CfFileDescriptorContext { info: c, ..Default::default() };
    let f = cf_fd::cf_file_descriptor_create(std::ptr::null(), fd, false, Some(readable), &context);
    let source = cf_fd::cf_file_descriptor_create_run_loop_source(std::ptr::null(), f, 0);
    for m in &modes {
        rl::cf_runloop_add_source(run_loop, source, text(m));
    }
    cf_fd::cf_file_descriptor_enable_callbacks(f, 1);
    obuntu_abi_darwin::sysctl::cf_release(source);
    of(c, |s| s.watch = f as usize);
    rl::cf_runloop_wake_up(run_loop);
    let mut all = in_use();
    if !all.iter().any(|h| h.get() == c) {
        all.push(Held::new(c));
    }
}
fn unwatch(c: Id) {
    let f = of(c, |s| std::mem::take(&mut s.watch)) as *mut c_void;
    if !f.is_null() {
        cf_fd::cf_file_descriptor_invalidate(f);
        obuntu_abi_darwin::sysctl::cf_release(f);
    }
}

/// Ends a connection: nothing goes over it any more.
fn end(c: Id) {
    let hold = Held::new(c);
    unwatch(c);
    let (tell, gone) = of(c, |s| {
        if let Some((_, at)) = s.listener.take() {
            let _ = std::fs::remove_file(at);
        }
        s.line = None;
        s.valid = false;
        let gone: Vec<_> = s.given.drain().map(|g| g.1.0).collect();
        s.numbers.clear();
        (!std::mem::replace(&mut s.told, true), gone)
    });
    if tell {
        notify(DIED, c, NIL);
    }
    let was = {
        let mut all = in_use();
        all.iter().position(|h| h.get() == c).map(|i| all.swap_remove(i))
    };
    // What an app does when these go must not find anything of ours held.
    drop((was, gone, hold));
}

/// Reads what there is. False if the other end is gone.
fn receive(c: Id) -> bool {
    of(c, |s| {
        let Some(line) = s.line.as_mut() else { return false };
        let mut b = [0u8; 65536];
        let open = loop {
            match line.read(&mut b) {
                Ok(0) => break false,
                Ok(n) => s.came.extend(&b[..n]),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => break e.kind() == ErrorKind::WouldBlock,
            }
        };
        let mut at = 0;
        while let Some(head) = s.came.get(at..at + 9) {
            let n = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
            if n > LARGEST {
                return false;
            }
            let Some(body) = s.came.get(at + 9..at + 9 + n) else { break };
            let f = Frame { kind: head[4], id: u32::from_le_bytes([head[5], head[6], head[7], head[8]]), body: body.to_vec() };
            match f.kind {
                ANSWER | THROWN => {
                    s.counts[1] += 1;
                    s.answers.insert(f.id, f);
                }
                _ => s.frames.push_back(f),
            }
            at += 9 + n;
        }
        s.came.drain(..at);
        open
    })
}
/// Something can be read: from a new end, or from the one there is.
fn look(c: Id) {
    let new = of(c, |s| s.listener.as_ref().and_then(|l| l.0.accept().ok()));
    if let Some((line, _)) = new {
        welcome(c, line);
        return;
    }
    if of(c, |s| s.line.is_none()) {
        return;
    }
    let open = receive(c);
    while let Some(f) = of(c, |s| s.frames.pop_front()) {
        serve(c, f);
    }
    if !open {
        end(c);
    }
}
/// Another end came to a connection with a name.
fn welcome(c: Id, line: UnixStream) {
    if !is_ours(&line) || line.set_nonblocking(true).is_err() {
        return;
    }
    let new = new_connection();
    let (root, delegate, run_loop, modes) = of(c, |s| (s.root.get(), s.delegate.get(), s.run_loop, s.modes.clone()));
    of(new, |s| {
        (s.line, s.root, s.delegate, s.run_loop, s.modes) = (Some(line), Held::new(root), Weak::new(delegate), run_loop, modes);
    });
    if responds(delegate, "connection:shouldMakeNewConnection:") && !asks(delegate, "connection:shouldMakeNewConnection:", &[c as usize, new as usize]) {
        return;
    }
    watch(new);
}
/// Whether the other end is a program of the same person.
fn is_ours(line: &UnixStream) -> bool {
    unsafe extern "C" {
        fn getsockopt(fd: c_int, level: c_int, what: c_int, to: *mut c_void, len: *mut u32) -> c_int;
        fn getuid() -> u32;
    }
    const SOCKET: c_int = 1;
    const PEER: c_int = 17;
    let (mut who, mut n) = ([0u32; 3], 12u32);
    unsafe { getsockopt(line.as_raw_fd(), SOCKET, PEER, who.as_mut_ptr().cast(), &mut n) == 0 && who[1] == getuid() }
}

fn wait_on(fd: c_int, what: i16, until: Instant) {
    #[repr(C)]
    struct One(c_int, i16, i16);
    unsafe extern "C" {
        fn poll(all: *mut One, n: u64, ms: c_int) -> c_int;
    }
    // Another thread may have read what was waited for.
    const LONGEST: Duration = Duration::from_millis(250);
    let left = until.saturating_duration_since(Instant::now()).min(LONGEST);
    unsafe { poll(&mut One(fd, what, 0), 1, left.as_micros().div_ceil(1000) as c_int) };
}
const TO_READ: i16 = 1;
const TO_WRITE: i16 = 4;

/// Sends a frame. The other side may be sending too, so what comes is read meanwhile.
fn put(c: Id, kind: u8, id: u32, body: &[u8], until: Instant) -> Result<(), &'static str> {
    if body.len() > LARGEST {
        return Err("NSInvalidArgumentException");
    }
    let mut all = Vec::with_capacity(body.len() + 9);
    all.extend((body.len() as u32).to_le_bytes());
    all.push(kind);
    all.extend(id.to_le_bytes());
    all.extend(body);
    let mut at = 0;
    while at < all.len() {
        let sent = of(c, |s| s.line.as_mut().map(|l| (l.write(&all[at..]), l.as_raw_fd())));
        match sent {
            Some((Ok(n), _)) if n > 0 => at += n,
            Some((Err(e), _)) if e.kind() == ErrorKind::Interrupted => {}
            Some((Err(e), fd)) if e.kind() == ErrorKind::WouldBlock => {
                if !receive(c) {
                    return Err("NSInvalidSendPortException");
                }
                if Instant::now() >= until {
                    // Half of it is there, so nothing more can follow.
                    if at > 0 {
                        end(c);
                    }
                    return Err("NSPortTimeoutException");
                }
                wait_on(fd, TO_READ | TO_WRITE, until);
            }
            _ => return Err("NSInvalidSendPortException"),
        }
    }
    of(c, |s| s.counts[if matches!(kind, ANSWER | THROWN) { 3 } else { 2 }] += 1);
    Ok(())
}
fn after(seconds: f64) -> Instant {
    Instant::now() + Duration::from_secs_f64(seconds.clamp(0.0, NEVER))
}
/// Asks the other side and waits, answering what it asks meanwhile.
fn ask(c: Id, kind: u8, body: &[u8]) -> Result<Frame, (&'static str, String)> {
    let fail = |name: &'static str| (name, "[NSConnection] the other side did not answer or is gone".to_owned());
    let (id, sending, waiting) = of(c, |s| {
        s.next = s.next.wrapping_add(1).max(1);
        (s.next, s.request_timeout, s.reply_timeout)
    });
    put(c, kind, id, body, after(sending)).map_err(fail)?;
    let until = after(waiting);
    loop {
        if let Some(f) = of(c, |s| s.answers.remove(&id)) {
            return Ok(f);
        }
        if let Some(f) = of(c, |s| s.frames.pop_front()) {
            pooled(|| serve(c, f));
            continue;
        }
        let open = receive(c);
        if of(c, |s| s.answers.contains_key(&id) || !s.frames.is_empty()) {
            continue;
        }
        if !open {
            end(c);
            return Err(fail("NSInvalidReceivePortException"));
        }
        if Instant::now() >= until {
            return Err(fail("NSPortTimeoutException"));
        }
        if let Some(fd) = of(c, |s| s.line.as_ref().map(|l| l.as_raw_fd())) {
            wait_on(fd, TO_READ, until);
        }
    }
}

// ----- values -----

/// A type without what says how it is passed, and that.
fn plain(t: &[u8]) -> (&[u8], &[u8]) {
    let n = t.iter().position(|c| !b"rnNoORVA".contains(c)).unwrap_or(t.len());
    (&t[n..], &t[..n])
}
fn copies(o: Id, all: bool) -> bool {
    const VALUES: [&str; 9] = ["NSString", "NSValue", "NSData", "NSDate", "NSNull", "NSURL", "NSError", "NSAttributedString", "NSUUID"];
    if VALUES.iter().any(|c| is_a(o, c)) {
        return true;
    }
    if is_a(o, "NSArray") || is_a(o, "NSSet") || is_a(o, "NSOrderedSet") {
        let items = if is_a(o, "NSArray") { o } else if is_a(o, "NSSet") { send(o, "allObjects", &[]) } else { send(o, "array", &[]) };
        return list(items).into_iter().all(|i| copies(i, all));
    }
    if is_a(o, "NSDictionary") {
        return list(send(o, "allKeys", &[])).into_iter().chain(list(send(o, "allValues", &[]))).all(|i| copies(i, all));
    }
    all && responds(o, "encodeWithCoder:")
}
/// Puts an object where the other side finds it.
fn write_object(c: Id, w: &mut Writer, o: Id, how: &[u8]) {
    if o.is_null() {
        return w.0.push(NOTHING);
    }
    if let Some((_, number)) = stands_for(o).filter(|p| p.0 == c) {
        w.0.push(YOURS);
        return w.number(number);
    }
    let stands = stands_for(o).is_some() || asks(o, "isProxy", &[]);
    if !stands && !how.contains(&b'R') && copies(o, how.contains(&b'O')) {
        let data = send(class("NSKeyedArchiver"), "archivedDataWithRootObject:", &[o as usize]);
        if let Some(b) = crate::values::nsdata_to_vec(data) {
            w.0.push(COPY);
            return w.bytes(&b);
        }
    }
    let number = of(c, |s| {
        let number = *s.numbers.entry(o as usize).or_insert_with(|| {
            s.last_number += 1;
            s.last_number
        });
        s.given.entry(number).or_insert_with(|| (Held::new(o), 0)).1 += 1;
        number
    });
    w.0.push(MINE);
    w.number(number);
}
fn read_object(c: Id, r: &mut Reader) -> Option<Id> {
    Some(match r.byte()? {
        NOTHING => NIL,
        COPY => {
            let data = send(class("NSData"), "dataWithBytes:length:", &{
                let b = r.bytes()?;
                [b.as_ptr() as usize, b.len()]
            });
            send(class("NSKeyedUnarchiver"), "unarchiveObjectWithData:", &[data as usize])
        }
        MINE => proxy_for(c, r.number()?),
        YOURS => {
            let n = r.number()?;
            objc_autorelease(objc_retain(if n == 0 { of(c, |s| s.root.get()) } else { of(c, |s| s.given.get(&n).map_or(NIL, |g| g.0.get())) }))
        }
        _ => return None,
    })
}
/// Puts a value, given where it is. `None` for one that means nothing elsewhere.
fn write_value(c: Id, w: &mut Writer, t: &[u8], at: *const u8) -> Option<()> {
    let (t, how) = plain(t);
    let word = || unsafe { at.cast::<usize>().read_unaligned() };
    match t.first()? {
        b'@' if t.get(1) == Some(&b'?') => return None,
        b'@' => write_object(c, w, word() as Id, how),
        b'#' | b':' | b'*' => {
            let name = match t[0] {
                b'#' if word() != 0 => obuntu_abi_objc::runtime::class_getName(word() as *const _),
                _ => word() as *const std::ffi::c_char,
            };
            if name.is_null() {
                w.0.push(NOTHING);
            } else {
                w.0.push(WORDS);
                w.bytes(unsafe { CStr::from_ptr(name) }.to_bytes());
            }
        }
        b'^' => {
            let (to, inner) = (word() as *const u8, &t[1..]);
            if to.is_null() {
                w.0.push(NOTHING);
            } else if how.contains(&b'o') {
                w.0.push(ROOM);
            } else {
                if matches!(plain(inner).0.first()?, b'v' | b'?') {
                    return None;
                }
                w.0.push(AT);
                write_value(c, w, inner, to)?;
            }
        }
        // A structure may have pointers in it, and nobody would know.
        b'{' | b'(' | b'[' if t.iter().any(|b| b"^@*#:?".contains(b)) && !t.starts_with(b"{?=") && has_pointers(t) => return None,
        b'v' => w.0.push(NOTHING),
        _ => {
            w.0.push(BYTES);
            w.bytes(unsafe { std::slice::from_raw_parts(at, size_of_type(t)) });
        }
    }
    Some(())
}
/// Whether a structure's fields, after its name, have one that is no plain number.
fn has_pointers(t: &[u8]) -> bool {
    let mut named = false;
    let mut in_name = false;
    for &b in t {
        match b {
            b'{' | b'(' => in_name = true,
            b'=' if in_name => in_name = false,
            b'}' | b')' => in_name = false,
            _ if in_name => {}
            b'"' => named = !named,
            _ if named => {}
            b'^' | b'@' | b'*' | b'#' | b':' | b'?' => return true,
            _ => {}
        }
    }
    false
}
/// Memory that what was read points to.
type Rooms = Vec<Box<[u64]>>;
fn room(rooms: &mut Rooms, bytes: usize) -> *mut u8 {
    rooms.push(vec![0u64; bytes.div_ceil(8).max(2)].into());
    rooms.last_mut().unwrap().as_mut_ptr().cast()
}
/// Reads a value to where it is to be.
fn read_value(c: Id, r: &mut Reader, t: &[u8], to: *mut u8, rooms: &mut Rooms) -> Option<()> {
    let (t, _) = plain(t);
    let put = |v: usize| unsafe { to.cast::<usize>().write_unaligned(v) };
    if matches!(t.first()?, b'@') {
        put(read_object(c, r)? as usize);
        return Some(());
    }
    match r.byte()? {
        NOTHING => {
            if t[0] != b'v' {
                unsafe { std::ptr::write_bytes(to, 0, size_of_type(t)) };
            }
        }
        WORDS => {
            let s = CString::new(r.bytes()?).ok()?;
            match t[0] {
                b':' => put(intern_sel(&s.to_string_lossy()) as usize),
                b'#' => put(obuntu_abi_objc::runtime::objc_getClass(s.as_ptr()) as usize),
                _ => {
                    let b = s.as_bytes_with_nul();
                    let at = room(rooms, b.len());
                    unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), at, b.len()) };
                    put(at as usize);
                }
            }
        }
        BYTES => {
            let b = r.bytes()?;
            // Both sides should know the same method; a number can still be of another size.
            let n = size_of_type(t);
            unsafe {
                std::ptr::write_bytes(to, 0, n);
                std::ptr::copy_nonoverlapping(b.as_ptr(), to, b.len().min(n));
            }
        }
        ROOM if t[0] == b'^' => put(room(rooms, size_of_type(plain(&t[1..]).0)) as usize),
        AT if t[0] == b'^' => {
            let at = room(rooms, size_of_type(plain(&t[1..]).0));
            read_value(c, r, &t[1..], at, rooms)?;
            put(at as usize);
        }
        _ => return None,
    }
    Some(())
}
/// Whether something comes back through an argument.
fn comes_back(t: &[u8]) -> bool {
    let (inner, how) = plain(t);
    inner.first() == Some(&b'^') && !how.contains(&b'n') && !how.contains(&b'r') && !plain(&inner[1..]).1.contains(&b'r')
}

// ----- what the other side asks -----

/// An object of ours by its number; 0 is the one the connection is about.
fn object(c: Id, number: u64) -> Id {
    of(c, |s| if number == 0 { s.root.get() } else { s.given.get(&number).map_or(NIL, |g| g.0.get()) })
}
fn serve(c: Id, f: Frame) {
    let hold = Held::new(c);
    let c = hold.get();
    let mut r = Reader(&f.body);
    let until = after(of(c, |s| s.reply_timeout));
    match f.kind {
        CALL => {
            of(c, |s| s.counts[0] += 1);
            let mut answer = Writer::default();
            let mut alone = false;
            let mut done = Err((String::new(), String::new()));
            let thrown = catching(&mut || done = call(c, &mut r, &mut answer, &mut alone));
            let wrong = match (thrown, done) {
                (Ok(()), Ok(())) => None,
                (Ok(()), Err(e)) => Some(e),
                (Err(e), _) if e.is_null() => Some(("NSGenericException".into(), "an exception that is no object".into())),
                (Err(e), _) => {
                    let said = |m: &str| string(send(e, m, &[])).unwrap_or_default();
                    let said = (said("name"), said("reason"));
                    objc_release(e);
                    Some(said)
                }
            };
            if alone {
                return;
            }
            let _ = match wrong {
                None => put(c, ANSWER, f.id, &answer.0, until),
                Some((name, reason)) => {
                    let mut w = Writer::default();
                    w.bytes(name.as_bytes());
                    w.bytes(reason.as_bytes());
                    put(c, THROWN, f.id, &w.0, until)
                }
            };
        }
        TYPES => {
            let types = (|| {
                let to = object(c, r.number()?);
                let sel = intern_sel(std::str::from_utf8(r.bytes()?).ok()?);
                let s = if to.is_null() { NIL } else { send(to, "methodSignatureForSelector:", &[sel as usize]) };
                (!s.is_null()).then(|| result_and_arguments(s).concat())
            })();
            let _ = put(c, ANSWER, f.id, &types.unwrap_or_default(), until);
        }
        LET_GO => {
            if let (Some(n), Some(times)) = (r.number(), r.number()) {
                let gone = of(c, |s| {
                    let left = s.given.get_mut(&n).map(|g| {
                        g.1 = g.1.saturating_sub(times);
                        g.1
                    });
                    if left != Some(0) {
                        return None;
                    }
                    let g = s.given.remove(&n)?;
                    s.numbers.remove(&(g.0.get() as usize));
                    Some(g.0)
                });
                drop(gone);
            }
        }
        _ => {}
    }
}
type Wrong = (String, String);
/// Calls one of our objects for the other side.
fn call(c: Id, r: &mut Reader, answer: &mut Writer, alone: &mut bool) -> Result<(), Wrong> {
    let bad = || ("NSInvalidArgumentException".to_owned(), "a message that cannot be read".to_owned());
    let number = r.number().ok_or_else(bad)?;
    *alone = r.byte().ok_or_else(bad)? != 0;
    let name = std::str::from_utf8(r.bytes().ok_or_else(bad)?).map_err(|_| bad())?;
    let (to, sel) = (object(c, number), intern_sel(name));
    if to.is_null() {
        return Err(("NSObjectInaccessibleException".into(), format!("there is no object any more for {name}")));
    }
    let signature = send(to, "methodSignatureForSelector:", &[sel as usize]);
    if signature.is_null() {
        return Err(("NSInvalidArgumentException".into(), format!("-[{} {name}]: unrecognized selector", crate::payload::class_name_of(to))));
    }
    let types = result_and_arguments(signature);
    let invocation = send(class("NSInvocation"), "invocationWithMethodSignature:", &[signature as usize]);
    send(invocation, "setSelector:", &[sel as usize]);
    let mut rooms = Rooms::new();
    let mut back = Vec::new();
    for (i, t) in types.iter().enumerate().skip(3) {
        let at = room(&mut rooms, size_of_type(plain(t).0));
        read_value(c, r, t, at, &mut rooms).ok_or_else(bad)?;
        send(invocation, "setArgument:atIndex:", &[at as usize, i - 1]);
        if comes_back(t) {
            back.push((plain(t).0[1..].to_vec(), unsafe { at.cast::<usize>().read() } as *const u8));
        }
    }
    send(invocation, "invokeWithTarget:", &[to as usize]);
    if *alone {
        return Ok(());
    }
    let elsewhere = || ("NSInvalidArgumentException".to_owned(), format!("what {name} gives back means nothing in another program"));
    let result = room(&mut rooms, size_of_type(plain(&types[0]).0));
    if plain(&types[0]).0 != b"v" {
        send(invocation, "getReturnValue:", &[result as usize]);
    }
    write_value(c, answer, &types[0], result).ok_or_else(elsewhere)?;
    for (t, at) in back {
        if at.is_null() {
            answer.0.push(NOTHING);
        } else {
            answer.0.push(AT);
            write_value(c, answer, &t, at).ok_or_else(elsewhere)?;
        }
    }
    Ok(())
}
fn trace(what: &str) {
    if std::env::var_os("OBUNTU_MAC_TRACE_APP").is_some() {
        eprintln!("[NSConnection] {what}");
    }
}

/// Tells the app of what went wrong as a Mac does.
fn throw(name: &str, reason: &str) -> ! {
    let e = send(class("NSException"), "exceptionWithName:reason:userInfo:", &[text(name) as usize, text(reason) as usize, 0]);
    obuntu_abi_objc::exceptions::throw(e)
}

// ----- objects that stand for others -----

struct Distant {
    connection: Held,
    number: u64,
    /// How often the other side gave it.
    times: u64,
    protocol: usize,
    signatures: HashMap<usize, Held>,
}
impl Default for Distant {
    fn default() -> Distant {
        Distant { connection: Held::default(), number: u64::MAX, times: 0, protocol: 0, signatures: HashMap::new() }
    }
}
impl Drop for Distant {
    fn drop(&mut self) {
        let c = self.connection.get();
        if c.is_null() || self.number == 0 {
            return;
        }
        let (number, times) = (self.number, self.times);
        let still = of(c, |s| {
            // There may be another for it by now.
            if s.proxies.get(&number).is_some_and(Weak::is_gone) {
                s.proxies.remove(&number);
            }
            s.line.is_some()
        });
        if still {
            let mut w = Writer::default();
            w.number(number);
            w.number(times);
            let _ = put(c, LET_GO, 0, &w.0, after(1.0));
        }
    }
}
/// Whose object one of ours stands for, and which.
fn stands_for(o: Id) -> Option<(Id, u64)> {
    let is = obuntu_abi_objc::runtime::object_getClass(o) as Id == class("NSDistantObject");
    is.then(|| with::<Distant, _>(o, |d| (d.connection.get(), d.number)))
}
fn proxy_for(c: Id, number: u64) -> Id {
    let known = of(c, |s| s.proxies.get(&number).map(Weak::get)).filter(|p| !p.is_null());
    let p = known.unwrap_or_else(|| {
        let p = make(class("NSDistantObject"), Distant { connection: Held::new(c), number, times: 0, protocol: 0, signatures: HashMap::new() });
        of(c, |s| s.proxies.insert(number, Weak::new(p)));
        p
    });
    with::<Distant, _>(p, |d| d.times += 1);
    p
}
extern "C-unwind" fn connection_for_proxy(p: Id, _: Sel) -> Id {
    with::<Distant, _>(p, |d| d.connection.get())
}
extern "C-unwind" fn set_protocol(p: Id, _: Sel, protocol: usize) {
    with::<Distant, _>(p, |d| d.protocol = protocol);
}
extern "C-unwind" fn signature_for(p: Id, _: Sel, sel: Sel) -> Id {
    if sel.is_null() {
        return NIL;
    }
    let (c, number, protocol, known) = with::<Distant, _>(p, |d| (d.connection.get(), d.number, d.protocol, d.signatures.get(&(sel as usize)).map(Held::get)));
    if let Some(s) = known {
        return s;
    }
    let new = |types: *const std::ffi::c_char| send(class("NSMethodSignature"), "signatureWithObjCTypes:", &[types as usize]);
    let said = if protocol == 0 { std::ptr::null() } else { obuntu_abi_objc::protocol::method_types(protocol as *const _, sel) };
    let signature = if said.is_null() {
        let mut w = Writer::default();
        w.number(number);
        w.bytes(unsafe { CStr::from_ptr(sel) }.to_bytes());
        let answer = match ask(c, TYPES, &w.0) {
            Ok(f) => f.body,
            Err((name, reason)) => {
                throw(name, &reason)
            }
        };
        match CString::new(answer) {
            Ok(t) if !t.is_empty() => new(t.as_ptr()),
            _ => return NIL,
        }
    } else {
        new(said)
    };
    with::<Distant, _>(p, |d| d.signatures.insert(sel as usize, Held::new(signature)));
    signature
}
/// A message to an object that is elsewhere.
extern "C-unwind" fn forward(p: Id, _: Sel, invocation: Id) {
    if let Err((name, reason)) = go(p, invocation) {
        throw(&name, &reason);
    }
}
fn go(p: Id, invocation: Id) -> Result<(), Wrong> {
    let (c, number) = with::<Distant, _>(p, |d| (d.connection.get(), d.number));
    let sel = send(invocation, "selector", &[]) as Sel;
    let name = unsafe { CStr::from_ptr(sel) };
    let types = result_and_arguments(send(invocation, "methodSignature", &[]));
    let alone = types[0].contains(&b'V');
    let elsewhere = || ("NSInvalidArgumentException".to_owned(), format!("an argument of {} means nothing in another program", name.to_string_lossy()));
    let mut w = Writer::default();
    w.number(number);
    w.0.push(u8::from(alone));
    w.bytes(name.to_bytes());
    let mut rooms = Rooms::new();
    let mut back = Vec::new();
    for (i, t) in types.iter().enumerate().skip(3) {
        let at = room(&mut rooms, size_of_type(plain(t).0));
        send(invocation, "getArgument:atIndex:", &[at as usize, i - 1]);
        write_value(c, &mut w, t, at).ok_or_else(elsewhere)?;
        if comes_back(t) {
            back.push((plain(t).0[1..].to_vec(), unsafe { at.cast::<usize>().read() } as *mut u8));
        }
    }
    if of(c, |s| !s.valid || s.line.is_none()) {
        return Err(("NSObjectInaccessibleException".into(), format!("[NSConnection] the connection for {} is gone", name.to_string_lossy())));
    }
    if alone {
        let until = after(of(c, |s| s.request_timeout));
        return put(c, CALL, 0, &w.0, until).map_err(|e| (e.to_owned(), format!("[NSConnection] {} could not be sent", name.to_string_lossy())));
    }
    let f = ask(c, CALL, &w.0).map_err(|e| (e.0.to_owned(), e.1))?;
    let mut r = Reader(&f.body);
    let bad = || ("NSInternalInconsistencyException".to_owned(), "an answer that cannot be read".to_owned());
    if f.kind == THROWN {
        let mut said = || r.bytes().map(|b| String::from_utf8_lossy(b).into_owned());
        return Err((said().ok_or_else(bad)?, said().ok_or_else(bad)?));
    }
    // What text points to has to stay for a while, as what a method gives back does.
    let mut kept = Rooms::new();
    let result = room(&mut rooms, size_of_type(plain(&types[0]).0));
    read_value(c, &mut r, &types[0], result, &mut kept).ok_or_else(bad)?;
    if plain(&types[0]).0 != b"v" {
        send(invocation, "setReturnValue:", &[result as usize]);
    }
    for (t, to) in back {
        match r.byte() {
            Some(AT) if !to.is_null() => read_value(c, &mut r, &t, to, &mut kept).ok_or_else(bad)?,
            Some(AT) => return Err(bad()),
            _ => {}
        }
    }
    if !kept.is_empty() {
        make(class("NSConnectionKept"), kept);
    }
    Ok(())
}
extern "C-unwind" fn conforms(p: Id, _: Sel, protocol: usize) -> bool {
    let own = with::<Distant, _>(p, |d| d.protocol);
    own != 0 && obuntu_abi_objc::protocol::protocol_conformsToProtocol(own as *const _, protocol as *const _)
}
extern "C-unwind" fn describe(p: Id, _: Sel) -> Id {
    let (c, number) = with::<Distant, _>(p, |d| (d.connection.get(), d.number));
    text(&format!("<NSDistantObject {p:p}: object {number} of {c:p}>"))
}

// ----- what an app calls -----

extern "C-unwind" fn default_connection(_: Id, _: Sel) -> Id {
    thread_local! { static OWN: RefCell<Held> = RefCell::default(); }
    OWN.with_borrow_mut(|o| {
        if o.get().is_null() || !of(o.get(), |s| s.valid) {
            *o = Held::new(new_connection());
        }
        o.get()
    })
}
extern "C-unwind" fn init(c: Id, _: Sel) -> Id {
    of(c, |_| ());
    notify(BEGAN, c, NIL);
    c
}
/// Made from ports: with one of its own only, a connection waits to be given a name. Messages do
/// not go by the ports, so one to a port of another program cannot be made.
extern "C-unwind" fn init_ports(c: Id, s: Sel, receive: Id, send_to: Id) -> Id {
    if !send_to.is_null() && send_to != receive {
        trace("a connection to a port of another program is not made");
        return NIL;
    }
    of(c, |s| s.port = Held::new(receive));
    init(c, s)
}
extern "C-unwind" fn with_ports(k: Id, s: Sel, receive: Id, send_to: Id) -> Id {
    let c = init_ports(send(k, "alloc", &[]), s, receive, send_to);
    if c.is_null() { NIL } else { objc_autorelease(c) }
}
extern "C-unwind" fn port(c: Id, _: Sel) -> Id {
    let had = of(c, |s| s.port.get());
    if !had.is_null() {
        return had;
    }
    let new = send(class("NSPort"), "port", &[]);
    of(c, |s| s.port = Held::new(new));
    new
}
extern "C-unwind" fn all_connections(_: Id, _: Sel) -> Id {
    let all: Vec<Id> = in_use().iter().map(|h| objc_autorelease(objc_retain(h.get()))).collect();
    array(all)
}
extern "C-unwind" fn register_name(c: Id, _: Sel, name: Id) -> bool {
    let old = of(c, |s| s.listener.take());
    if let Some((_, at)) = old {
        unwatch(c);
        let _ = std::fs::remove_file(at);
    }
    let Some(name) = string(name) else { return true };
    let at = place(&name);
    use std::os::unix::fs::DirBuilderExt;
    if std::fs::DirBuilder::new().recursive(true).mode(0o700).create(mach_ipc_broker::meeting_place()).is_err() {
        return false;
    }
    let listener = match UnixListener::bind(&at) {
        // One whose program ended without a word is in nobody's use.
        Err(e) if e.kind() == ErrorKind::AddrInUse && UnixStream::connect(&at).is_err() => {
            let _ = std::fs::remove_file(&at);
            UnixListener::bind(&at)
        }
        l => l,
    };
    let Ok(listener) = listener else { return false };
    if listener.set_nonblocking(true).is_err() {
        return false;
    }
    of(c, |s| s.listener = Some((listener, at)));
    watch(c);
    true
}
extern "C-unwind" fn register_name_at(c: Id, s: Sel, name: Id, _server: Id) -> bool {
    register_name(c, s, name)
}
/// Whether a host is this computer.
fn is_here(host: Id) -> bool {
    string(host).is_none_or(|h| matches!(h.as_str(), "" | "localhost" | "127.0.0.1" | "::1"))
}
extern "C-unwind" fn with_name(_: Id, _: Sel, name: Id, host: Id) -> Id {
    let Some(name) = string(name).filter(|_| is_here(host)) else { return NIL };
    let Ok(line) = UnixStream::connect(place(&name)) else { return NIL };
    if !is_ours(&line) || line.set_nonblocking(true).is_err() {
        return NIL;
    }
    let c = new_connection();
    of(c, |s| s.line = Some(line));
    watch(c);
    c
}
extern "C-unwind" fn with_name_at(k: Id, s: Sel, name: Id, host: Id, _server: Id) -> Id {
    with_name(k, s, name, host)
}
extern "C-unwind" fn root_with_name(k: Id, s: Sel, name: Id, host: Id) -> Id {
    let c = with_name(k, s, name, host);
    if c.is_null() { NIL } else { root_proxy(c, s) }
}
extern "C-unwind" fn root_with_name_at(k: Id, s: Sel, name: Id, host: Id, _server: Id) -> Id {
    root_with_name(k, s, name, host)
}
extern "C-unwind" fn service(_: Id, _: Sel, name: Id, root: Id) -> Id {
    let c = new_connection();
    set_root(c, std::ptr::null(), root);
    if register_name(c, std::ptr::null(), name) { c } else { NIL }
}
extern "C-unwind" fn service_at(k: Id, s: Sel, name: Id, root: Id, _server: Id) -> Id {
    service(k, s, name, root)
}
extern "C-unwind" fn root_proxy(c: Id, _: Sel) -> Id {
    proxy_for(c, 0)
}
extern "C-unwind" fn root(c: Id, _: Sel) -> Id {
    of(c, |s| s.root.get())
}
extern "C-unwind" fn set_root(c: Id, _: Sel, o: Id) {
    let old = of(c, |s| std::mem::replace(&mut s.root, Held::new(o)));
    drop(old);
}
extern "C-unwind" fn delegate(c: Id, _: Sel) -> Id {
    of(c, |s| s.delegate.get())
}
extern "C-unwind" fn set_delegate(c: Id, _: Sel, o: Id) {
    of(c, |s| s.delegate = Weak::new(o));
}
extern "C-unwind" fn is_valid(c: Id, _: Sel) -> bool {
    of(c, |s| s.valid)
}
extern "C-unwind" fn invalidate(c: Id, _: Sel) {
    end(c);
}
extern "C-unwind" fn request_timeout(c: Id, _: Sel) -> f64 {
    of(c, |s| s.request_timeout)
}
extern "C-unwind" fn reply_timeout(c: Id, _: Sel) -> f64 {
    of(c, |s| s.reply_timeout)
}
extern "C-unwind" fn set_request_timeout(c: Id, _: Sel, t: f64) {
    of(c, |s| s.request_timeout = t);
}
extern "C-unwind" fn set_reply_timeout(c: Id, _: Sel, t: f64) {
    of(c, |s| s.reply_timeout = t);
}
extern "C-unwind" fn request_modes(c: Id, _: Sel) -> Id {
    array(of(c, |s| s.modes.clone()).iter().map(|m| text(m)).collect())
}
fn change_modes(c: Id, f: impl FnOnce(&mut Vec<String>)) {
    let watched = of(c, |s| {
        f(&mut s.modes);
        s.watch != 0
    });
    if watched {
        watch(c);
    }
}
extern "C-unwind" fn add_mode(c: Id, _: Sel, mode: Id) {
    let Some(m) = string(mode) else { return };
    change_modes(c, |all| {
        if !all.contains(&m) {
            all.push(m);
        }
    });
}
extern "C-unwind" fn remove_mode(c: Id, _: Sel, mode: Id) {
    let Some(m) = string(mode) else { return };
    change_modes(c, |all| all.retain(|x| *x != m));
}
extern "C-unwind" fn add_run_loop(c: Id, _: Sel, l: Id) {
    let l = send(l, "getCFRunLoop", &[]);
    if !l.is_null() {
        of(c, |s| s.run_loop = l as usize);
        change_modes(c, |_| ());
    }
}
extern "C-unwind" fn in_new_thread(c: Id, _: Sel) {
    let hold = Held::new(c);
    let _ = obuntu_abi_darwin::gs_tls::spawn_named("NSConnection", move || {
        let c = hold.get();
        of(c, |s| s.run_loop = rl::cf_runloop_get_current() as usize);
        if of(c, |s| s.line.is_some() || s.listener.is_some()) {
            watch(c);
        }
        while of(c, |s| s.valid) {
            const A_WHILE: f64 = 5.0;
            pooled(|| rl::cf_runloop_run_in_mode(text(DEFAULT_MODE), A_WHILE, true));
        }
    });
}
extern "C-unwind" fn statistics(c: Id, _: Sel) -> Id {
    const NAMES: [&str; 4] = ["NSConnectionRequestsReceived", "NSConnectionRepliesReceived", "NSConnectionRequestsSent", "NSConnectionRepliesSent"];
    let all = send(class("NSMutableDictionary"), "dictionary", &[]);
    for (n, k) in of(c, |s| s.counts).into_iter().zip(NAMES) {
        let n = send(class("NSNumber"), "numberWithUnsignedLongLong:", &[n as usize]);
        send(all, "setObject:forKey:", &[n as usize, text(k) as usize]);
    }
    all
}
extern "C-unwind" fn remote_objects(c: Id, _: Sel) -> Id {
    array(of(c, |s| s.proxies.values().map(Weak::get).filter(|p| !p.is_null()).collect()))
}
extern "C-unwind" fn local_objects(c: Id, _: Sel) -> Id {
    array(of(c, |s| s.given.values().map(|g| objc_autorelease(objc_retain(g.0.get()))).collect()))
}
extern "C-unwind" fn yes(_: Id, _: Sel) -> bool {
    true
}
extern "C-unwind" fn nothing(_: Id, _: Sel) {}
/// Whether questions wait until the answer to one's own is there. Those of the same other side
/// never do here, or two that ask each other would wait for ever.
extern "C-unwind" fn independent(_: Id, _: Sel) -> bool {
    false
}
extern "C-unwind" fn set_independent(_: Id, _: Sel, wanted: bool) {
    if wanted {
        trace("setIndependentConversationQueueing: is not followed");
    }
}

// ----- NSProtocolChecker -----

#[derive(Default)]
struct Checker {
    target: Held,
    protocol: usize,
}
extern "C-unwind" fn checker_with(k: Id, _: Sel, target: Id, protocol: usize) -> Id {
    make(k, Checker { target: Held::new(target), protocol })
}
extern "C-unwind" fn checker_init(o: Id, _: Sel, target: Id, protocol: usize) -> Id {
    with::<Checker, _>(o, |s| *s = Checker { target: Held::new(target), protocol });
    o
}
extern "C-unwind" fn checker_target(o: Id, _: Sel) -> Id {
    with::<Checker, _>(o, |s| s.target.get())
}
extern "C-unwind" fn checker_protocol(o: Id, _: Sel) -> usize {
    with::<Checker, _>(o, |s| s.protocol)
}
/// Only what is in the protocol gets through.
extern "C-unwind" fn checker_signature(o: Id, _: Sel, sel: Sel) -> Id {
    let (target, protocol) = with::<Checker, _>(o, |s| (s.target.get(), s.protocol));
    let types = obuntu_abi_objc::protocol::method_types(protocol as *const _, sel);
    if types.is_null() {
        return NIL;
    }
    let own = send(target, "methodSignatureForSelector:", &[sel as usize]);
    // The protocol says how arguments are passed, which a method may leave out.
    if own.is_null() { NIL } else { send(class("NSMethodSignature"), "signatureWithObjCTypes:", &[types as usize]) }
}
extern "C-unwind" fn checker_forward(o: Id, _: Sel, invocation: Id) {
    let target = with::<Checker, _>(o, |s| s.target.get());
    send(invocation, "invokeWithTarget:", &[target as usize]);
    // An object that gives itself gives the checker.
    if result_and_arguments(send(invocation, "methodSignature", &[]))[0].last() == Some(&b'@') {
        let mut r = NIL;
        send(invocation, "getReturnValue:", &[&raw mut r as usize]);
        if r == target {
            let mut o = o;
            send(invocation, "setReturnValue:", &[&raw mut o as usize]);
        }
    }
}
extern "C-unwind" fn checker_responds(o: Id, s: Sel, sel: Sel) -> bool {
    !checker_signature(o, s, sel).is_null()
}
extern "C-unwind" fn checker_conforms(o: Id, _: Sel, protocol: usize) -> bool {
    let own = with::<Checker, _>(o, |s| s.protocol);
    own != 0 && obuntu_abi_objc::protocol::protocol_conformsToProtocol(own as *const _, protocol as *const _)
}

pub fn register() {
    let c = define::<Connection>("NSConnection", "NSObject");
    class_methods(
        c,
        &[
            ("defaultConnection", default_connection as P),
            ("allConnections", all_connections as P),
            ("connectionWithReceivePort:sendPort:", with_ports as P),
            ("connectionWithRegisteredName:host:", with_name as P),
            ("connectionWithRegisteredName:host:usingNameServer:", with_name_at as P),
            ("rootProxyForConnectionWithRegisteredName:host:", root_with_name as P),
            ("rootProxyForConnectionWithRegisteredName:host:usingNameServer:", root_with_name_at as P),
            ("serviceConnectionWithName:rootObject:", service as P),
            ("serviceConnectionWithName:rootObject:usingNameServer:", service_at as P),
        ],
    );
    methods(
        c,
        &[
            ("init", init as P),
            ("initWithReceivePort:sendPort:", init_ports as P),
            ("receivePort", port as P),
            ("sendPort", port as P),
            ("registerName:", register_name as P),
            ("registerName:withNameServer:", register_name_at as P),
            ("rootObject", root as P),
            ("setRootObject:", set_root as P),
            ("rootProxy", root_proxy as P),
            ("delegate", delegate as P),
            ("setDelegate:", set_delegate as P),
            ("isValid", is_valid as P),
            ("invalidate", invalidate as P),
            ("requestTimeout", request_timeout as P),
            ("setRequestTimeout:", set_request_timeout as P),
            ("replyTimeout", reply_timeout as P),
            ("setReplyTimeout:", set_reply_timeout as P),
            ("requestModes", request_modes as P),
            ("addRequestMode:", add_mode as P),
            ("removeRequestMode:", remove_mode as P),
            ("addRunLoop:", add_run_loop as P),
            ("runInNewThread", in_new_thread as P),
            ("enableMultipleThreads", nothing as P),
            ("multipleThreadsEnabled", yes as P),
            ("independentConversationQueueing", independent as P),
            ("setIndependentConversationQueueing:", set_independent as P),
            ("statistics", statistics as P),
            ("remoteObjects", remote_objects as P),
            ("localObjects", local_objects as P),
        ],
    );
    define::<Rooms>("NSConnectionKept", "NSObject");
    let p = define::<Distant>("NSDistantObject", "NSProxy");
    methods(
        p,
        &[
            ("connectionForProxy", connection_for_proxy as P),
            ("setProtocolForProxy:", set_protocol as P),
            ("methodSignatureForSelector:", signature_for as P),
            ("forwardInvocation:", forward as P),
            ("conformsToProtocol:", conforms as P),
            ("description", describe as P),
        ],
    );
    let k = define::<Checker>("NSProtocolChecker", "NSProxy");
    class_methods(k, &[("protocolCheckerWithTarget:protocol:", checker_with as P)]);
    methods(
        k,
        &[
            ("initWithTarget:protocol:", checker_init as P),
            ("target", checker_target as P),
            ("protocol", checker_protocol as P),
            ("methodSignatureForSelector:", checker_signature as P),
            ("forwardInvocation:", checker_forward as P),
            ("respondsToSelector:", checker_responds as P),
            ("conformsToProtocol:", checker_conforms as P),
        ],
    );
}

#[cfg(test)]
mod tests;
