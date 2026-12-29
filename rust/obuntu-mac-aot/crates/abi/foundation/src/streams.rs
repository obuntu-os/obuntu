//! `NSStream` and its two kinds, which are also `CFReadStream` and `CFWriteStream`: bytes from and
//! to memory, files, each other, and the network, asked for or told of when there are some.

use crate::extras::nserror_new;
use crate::http_client::{Dial, Line};
use crate::support::*;
use crate::values::{nsdata_from_bytes, nsdata_to_vec, nsnumber_int, nsnumber_to_val, NumberVal};
use obuntu_abi_darwin::{guest_call, runloop, sync};
use obuntu_abi_objc::blocks::{block_release, host_block};
use std::collections::{HashMap, VecDeque};
use std::ffi::{c_int, c_void};
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::os::fd::RawFd;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

const NOT_OPEN: usize = 0;
const OPENING: usize = 1;
const OPEN: usize = 2;
const AT_END: usize = 5;
const CLOSED: usize = 6;
const FAILED: usize = 7;

const OPENED: u64 = 1;
const HAS_BYTES: u64 = 2;
const HAS_ROOM: u64 = 4;
const WENT_WRONG: u64 = 8;
const ENDED: u64 = 16;

const DATA_WRITTEN: &str = "kCFStreamPropertyDataWritten";
const FILE_OFFSET: &str = "kCFStreamPropertyFileCurrentOffset";
const APPEND: &str = "kCFStreamPropertyAppendToFile";
const HANDLE: &str = "kCFStreamPropertySocketNativeHandle";
const CLOSES_HANDLE: &str = "kCFStreamPropertyShouldCloseNativeSocket";
const LEVEL: &str = "kCFStreamPropertySocketSecurityLevel";
const LEVEL_NONE: &str = "kCFStreamSocketSecurityLevelNone";
const TLS: &str = "kCFStreamPropertySSLSettings";
const PEER: &str = "kCFStreamSSLPeerName";
const CHECKS: &str = "kCFStreamSSLValidatesCertificateChain";
const HOST: &str = "kCFStreamPropertySocketRemoteHostName";
const PORT: &str = "kCFStreamPropertySocketRemotePortNumber";

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Debug)]
struct Trouble {
    domain: &'static str,
    code: isize,
    text: String,
}
fn of_system(e: &std::io::Error) -> Trouble {
    let code = obuntu_abi_darwin::sysctl::linux_to_darwin_errno(e.raw_os_error().unwrap_or(5)) as isize;
    Trouble { domain: "NSPOSIXErrorDomain", code, text: e.to_string() }
}
/// What libcurl says went wrong, as the network code of a Mac says it.
fn of_dial(code: c_int, text: String) -> Trouble {
    const NO_HOST: isize = 2;
    const REFUSED: isize = 61;
    const TIMED_OUT: isize = 60;
    const RESET: isize = 54;
    const BAD_CHAIN: isize = -9807;
    const TLS_ENDED: isize = -9806;
    let (domain, code) = match code {
        5 | 6 => ("kCFErrorDomainCFNetwork", NO_HOST),
        7 => ("NSPOSIXErrorDomain", REFUSED),
        28 => ("NSPOSIXErrorDomain", TIMED_OUT),
        55 | 56 => ("NSPOSIXErrorDomain", RESET),
        60 | 77 | 83 => ("NSOSStatusErrorDomain", BAD_CHAIN),
        _ => ("NSOSStatusErrorDomain", TLS_ENDED),
    };
    Trouble { domain, code, text }
}

/// Bytes on their way from one stream to another, or from the network.
#[derive(Default)]
struct Pipe {
    state: Mutex<PipeState>,
    moved: Condvar,
    /// The streams at its ends, to be told.
    ends: Mutex<Vec<Weak>>,
}
#[derive(Default)]
struct PipeState {
    bytes: VecDeque<u8>,
    room: usize,
    ended: bool,
    trouble: Option<Trouble>,
}
impl Pipe {
    fn tell(&self) {
        self.moved.notify_all();
        let ends: Vec<Weak> = {
            let mut e = locked(&self.ends);
            e.retain(|w| !w.get().is_null());
            e.clone()
        };
        pooled(|| ends.iter().for_each(|w| wake(w.get())));
    }
    fn end(&self, trouble: Option<Trouble>) {
        let mut s = locked(&self.state);
        s.ended = true;
        if s.trouble.is_none() {
            s.trouble = trouble;
        }
        drop(s);
        self.tell();
    }
    /// Waits for bytes; none at the end.
    fn read(&self, to: &mut [u8]) -> Result<usize, Trouble> {
        let mut s = self.moved.wait_while(locked(&self.state), |s| s.bytes.is_empty() && !s.ended).unwrap_or_else(|e| e.into_inner());
        let n = to.len().min(s.bytes.len());
        to.iter_mut().zip(s.bytes.drain(..n)).for_each(|(t, b)| *t = b);
        let trouble = if n == 0 { s.trouble.clone() } else { None };
        drop(s);
        if n > 0 {
            self.tell();
        }
        trouble.map_or(Ok(n), Err)
    }
}

/// A connection, which its two streams share.
struct Net {
    to: Where,
    state: Mutex<NetState>,
    changed: Condvar,
    incoming: Arc<Pipe>,
}
#[derive(Clone)]
enum Where {
    Host(String, u16),
    Socket(RawFd),
}
#[derive(Default)]
struct NetState {
    phase: usize,
    line: Option<Arc<Line>>,
    trouble: Option<Trouble>,
    /// A writer waits to hear that there is room.
    wants_room: bool,
    /// How many of its streams are open.
    users: usize,
    secure: Option<(Option<String>, bool)>,
    closes: bool,
}
impl Net {
    fn new(to: Where) -> Arc<Net> {
        let closes = matches!(to, Where::Host(..));
        Arc::new(Net { to, state: Mutex::new(NetState { closes, ..Default::default() }), changed: Condvar::new(), incoming: Arc::default() })
    }
    fn open(self: &Arc<Net>) {
        let mut s = locked(&self.state);
        s.users += 1;
        if s.phase != NOT_OPEN {
            return;
        }
        s.phase = OPENING;
        let secure = s.secure.clone();
        drop(s);
        let net = self.clone();
        let _ = obuntu_abi_darwin::gs_tls::spawn_named("stream", move || {
            let line = match &net.to {
                Where::Socket(fd) => Ok(Line::of_socket(*fd)),
                Where::Host(h, p) => Line::dial(&Dial { host: h, port: *p, secure: secure.is_some(), name: secure.as_ref().and_then(|s| s.0.as_deref()), checks: secure.as_ref().is_none_or(|s| s.1) }),
            };
            match line {
                Ok(l) => {
                    let l = Arc::new(l);
                    let mut s = locked(&net.state);
                    (s.phase, s.line) = (OPEN, Some(l.clone()));
                    drop(s);
                    net.changed.notify_all();
                    net.incoming.tell();
                    net.hear(&l);
                }
                Err((code, text)) => {
                    let t = of_dial(code, text);
                    let mut s = locked(&net.state);
                    (s.phase, s.trouble) = (FAILED, Some(t.clone()));
                    drop(s);
                    net.changed.notify_all();
                    net.incoming.end(Some(t));
                }
            }
        });
    }
    /// Takes in what comes, until the end or until nobody reads.
    fn hear(&self, line: &Line) {
        const MOST: usize = 256 << 10;
        let mut b = vec![0u8; 16 << 10];
        // Something secure can have bytes ready that the socket does not show.
        let mut more = false;
        loop {
            let full = locked(&self.incoming.state).bytes.len() >= MOST;
            let (closed, wants_room) = {
                let s = locked(&self.state);
                (s.phase != OPEN, s.wants_room)
            };
            if closed {
                return;
            }
            let (can_read, can_write) = line.wait(!full, wants_room, if more { 0 } else { 100 });
            let can_read = can_read || std::mem::take(&mut more) && !full;
            if can_write && wants_room {
                locked(&self.state).wants_room = false;
                self.incoming.tell();
            }
            if !can_read {
                continue;
            }
            match line.receive(&mut b) {
                Ok(Some(0)) => return self.incoming.end(None),
                Ok(Some(n)) => {
                    more = true;
                    locked(&self.incoming.state).bytes.extend(&b[..n]);
                    self.incoming.tell();
                }
                Ok(None) => {}
                Err((code, text)) => return self.incoming.end(Some(of_dial(code, text))),
            }
        }
    }
    fn line(&self) -> Result<Arc<Line>, Trouble> {
        let s = self.changed.wait_while(locked(&self.state), |s| s.phase == OPENING).unwrap_or_else(|e| e.into_inner());
        match (&s.line, &s.trouble) {
            (Some(l), _) => Ok(l.clone()),
            (_, Some(t)) => Err(t.clone()),
            _ => Err(Trouble { domain: "NSPOSIXErrorDomain", code: 57, text: "The stream is not connected.".into() }),
        }
    }
    fn write(&self, from: &[u8]) -> Result<usize, Trouble> {
        let line = self.line()?;
        loop {
            match line.send(from) {
                Ok(Some(n)) => return Ok(n),
                Ok(None) => drop(line.wait(false, true, 1000)),
                Err((code, text)) => return Err(of_dial(code, text)),
            }
            if locked(&self.state).phase != OPEN {
                return Err(Trouble { domain: "NSPOSIXErrorDomain", code: 32, text: "The stream was closed.".into() });
            }
        }
    }
    fn close(&self) {
        let mut s = locked(&self.state);
        s.users = s.users.saturating_sub(1);
        if s.users > 0 || s.phase == NOT_OPEN {
            return;
        }
        s.phase = CLOSED;
        let (line, closes) = (s.line.take(), s.closes);
        drop(s);
        if let Some(l) = line {
            l.end(closes);
        }
        self.incoming.end(None);
    }
}

#[derive(Default)]
enum End {
    #[default]
    Nothing,
    Bytes(Arc<Vec<u8>>, usize),
    /// A file by its path, before it is opened.
    Path(String, bool),
    File(File, bool),
    Collect(Vec<u8>),
    /// An app's own room for what is written.
    Room(usize, usize, usize),
    /// The end that is read, or the one that is written to.
    Pipe(Arc<Pipe>),
    Net(Arc<Net>),
}
/// What a C client is to be told, and how.
#[derive(Clone, Copy)]
struct Client {
    code: usize,
    info: usize,
    release: usize,
    wants: u64,
}
#[derive(Default)]
struct Stream {
    end: End,
    writes: bool,
    status: usize,
    trouble: Option<Trouble>,
    delegate: Weak,
    client: Option<Client>,
    loops: Vec<std::sync::Arc<runloop::Attached>>,
    queue: usize,
    properties: HashMap<String, Held>,
    told_open: bool,
    told_end: bool,
    /// It was told that it can go on, and has not yet.
    told_ready: bool,
    /// A telling is on its way.
    coming: bool,
}
unsafe impl Send for Stream {}
impl Drop for Stream {
    fn drop(&mut self) {
        if let End::Net(n) = &self.end {
            if (OPENING..CLOSED).contains(&self.status) {
                n.close();
            }
        }
        if let End::Pipe(p) = &self.end {
            p.end(None);
        }
        if let Some(c) = self.client.filter(|c| c.release != 0) {
            guest_call::call_c(c.release, &[c.info as u64]);
        }
        if self.queue != 0 {
            sync::dispatch_release(self.queue as *mut c_void);
        }
    }
}
fn on<R>(o: Id, f: impl FnOnce(&mut Stream) -> R) -> R {
    with::<Stream, _>(o, f)
}

// --- Being told ---

impl Stream {
    /// Brings the status up to date with the connection's, and says what there is to tell.
    fn due(&mut self) -> u64 {
        if let End::Net(n) = &self.end {
            let s = locked(&n.state);
            if self.status == OPENING && s.phase == OPEN {
                self.status = OPEN;
            }
            if self.status == OPENING && s.phase == FAILED {
                (self.status, self.trouble) = (FAILED, s.trouble.clone());
            }
        }
        if self.status == FAILED {
            return if self.told_end { 0 } else { WENT_WRONG };
        }
        if !matches!(self.status, OPEN | AT_END) {
            return 0;
        }
        if !self.told_open {
            return OPENED;
        }
        if self.status == AT_END {
            return if self.told_end { 0 } else { ENDED };
        }
        if self.told_ready {
            return 0;
        }
        match (self.writes, self.ready()) {
            (true, true) => HAS_ROOM,
            (true, false) => 0,
            (false, true) => HAS_BYTES,
            // At the end there is nothing, and will not be.
            (false, false) => match &self.end {
                End::Pipe(p) => self.ending(&p.clone()),
                End::Net(n) => self.ending(&n.incoming.clone()),
                _ => {
                    self.status = AT_END;
                    ENDED
                }
            },
        }
    }
    fn ending(&mut self, p: &Pipe) -> u64 {
        let s = locked(&p.state);
        if !s.ended || !s.bytes.is_empty() {
            return 0;
        }
        if let Some(t) = &s.trouble {
            (self.status, self.trouble) = (FAILED, Some(t.clone()));
            return WENT_WRONG;
        }
        self.status = AT_END;
        ENDED
    }
    /// Whether a read or a write does something at once.
    fn ready(&self) -> bool {
        match &self.end {
            End::Bytes(b, at) => *at < b.len(),
            End::File(f, ended) => self.writes || !ended && (f.metadata().is_ok_and(|m| !m.is_file()) || { let mut f = f; f.stream_position().is_ok_and(|p| f.metadata().is_ok_and(|m| p < m.len())) }),
            End::Collect(_) => true,
            End::Room(_, room, used) => used < room,
            End::Pipe(p) => {
                let s = locked(&p.state);
                if self.writes { s.bytes.len() < s.room } else { !s.bytes.is_empty() }
            }
            End::Net(n) if self.writes => {
                let mut s = locked(&n.state);
                let now = s.line.as_ref().is_some_and(|l| l.wait(false, true, 0).1);
                s.wants_room = !now;
                now
            }
            End::Net(n) => !locked(&n.incoming.state).bytes.is_empty(),
            End::Nothing | End::Path(..) => false,
        }
    }
}
/// Tells a stream's client what there is to tell, where and when it wants to hear it.
fn wake(o: Id) {
    if o.is_null() {
        return;
    }
    let to = on(o, |s| {
        let hears = s.client.is_some() || !s.delegate.get().is_null();
        if s.coming || !hears || s.loops.is_empty() && s.queue == 0 || s.due() == 0 {
            return None;
        }
        s.coming = true;
        Some((s.queue, s.loops.first().cloned()))
    });
    let Some((queue, run_loop)) = to else { return };
    let stream = Held::new(o);
    if let Some(l) = run_loop {
        let b = host_block(0, move |_| tell(stream.get()));
        l.bring(b);
        return block_release(b);
    }
    extern "C" fn go(o: *mut c_void) {
        tell(o);
        obuntu_abi_objc::dispatch::objc_release(o);
    }
    let kept = stream.get();
    objc_retain(kept);
    sync::dispatch_async_f(queue as *mut c_void, kept, go);
}
fn tell(o: Id) {
    let what = on(o, |s| {
        s.coming = false;
        let e = s.due();
        match e {
            OPENED => s.told_open = true,
            HAS_BYTES | HAS_ROOM => s.told_ready = true,
            WENT_WRONG | ENDED => s.told_end = true,
            _ => {}
        }
        (e, s.client, s.delegate.get())
    });
    let (event, client, delegate) = what;
    if event == 0 {
        return;
    }
    match client {
        Some(c) if c.wants & event != 0 => drop(guest_call::call_c(c.code, &[o as u64, event, c.info as u64])),
        Some(_) => {}
        None if responds(delegate, "stream:handleEvent:") => drop(send(delegate, "stream:handleEvent:", &[o as usize, event as usize])),
        None => {}
    }
    wake(o);
}

// --- What a stream does ---

fn set_secure(s: &Stream) {
    let End::Net(n) = &s.end else { return };
    let level = s.properties.get(LEVEL).and_then(|l| string(l.get()));
    let settings = s.properties.get(TLS).map(|t| t.get()).filter(|t| !t.is_null());
    if settings.is_none() && level.as_deref().is_none_or(|l| l == LEVEL_NONE) {
        return;
    }
    let setting = |k: &str| settings.map_or(NIL, |t| send(t, "objectForKey:", &[text(k) as usize]));
    let checks = !matches!(nsnumber_to_val(setting(CHECKS)), Some(NumberVal::Bool(false) | NumberVal::Int(0)));
    locked(&n.state).secure = Some((string(setting(PEER)), checks));
}
extern "C-unwind" fn s_open(o: Id, _: Sel) {
    let ends = on(o, |s| {
        if s.status != NOT_OPEN {
            return None;
        }
        s.status = OPEN;
        match std::mem::take(&mut s.end) {
            End::Path(p, append) => {
                let append = append || s.properties.get(APPEND).is_some_and(|v| asks(v.get(), "boolValue", &[]));
                let f = if s.writes { File::options().write(true).create(true).append(append).truncate(!append).open(&p) } else { File::open(&p) };
                match f {
                    Ok(f) => s.end = End::File(f, false),
                    Err(e) => (s.status, s.trouble) = (FAILED, Some(of_system(&e))),
                }
            }
            End::Net(n) => {
                s.status = OPENING;
                s.end = End::Net(n);
                set_secure(s);
            }
            e => s.end = e,
        }
        match &s.end {
            End::Net(n) => Some((n.incoming.clone(), Some(n.clone()))),
            End::Pipe(p) => Some((p.clone(), None)),
            _ => None,
        }
    });
    if let Some((pipe, net)) = ends {
        locked(&pipe.ends).push(Weak::new(o));
        if let Some(n) = net {
            n.open();
        }
    }
    wake(o);
}
extern "C-unwind" fn s_close(o: Id, _: Sel) {
    let end = on(o, |s| {
        let was_open = !matches!(s.status, NOT_OPEN | CLOSED);
        s.status = CLOSED;
        s.loops.clear();
        match &mut s.end {
            End::File(..) => drop(std::mem::take(&mut s.end)),
            End::Net(n) if was_open => return (Some(n.clone()), None),
            End::Pipe(p) => return (None, Some(p.clone())),
            _ => {}
        }
        (None, None)
    });
    if let Some(n) = end.0 {
        n.close();
    }
    if let Some(p) = end.1 {
        p.end(None);
    }
}
/// The connection or pipe that a read or write has to wait for, taken out of the stream so that
/// others can use it meanwhile.
enum Slow {
    Pipe(Arc<Pipe>),
    Net(Arc<Net>),
}
fn slow(s: &Stream) -> Option<Slow> {
    match &s.end {
        End::Pipe(p) => Some(Slow::Pipe(p.clone())),
        End::Net(n) => Some(Slow::Net(n.clone())),
        _ => None,
    }
}
fn finish(o: Id, r: Result<usize, Trouble>, wanted: usize, reads: bool) -> isize {
    let n = on(o, |s| {
        s.told_ready = false;
        if s.status == OPENING {
            s.status = OPEN;
        }
        match r {
            Ok(n) => {
                if n == 0 && wanted > 0 && reads {
                    s.status = AT_END;
                }
                n as isize
            }
            Err(t) => {
                (s.status, s.trouble) = (FAILED, Some(t));
                -1
            }
        }
    });
    wake(o);
    n
}
pub fn read(o: Id, to: &mut [u8]) -> isize {
    let quick = on(o, |s| {
        if !matches!(s.status, OPENING | OPEN | AT_END) {
            return Err(-1);
        }
        if s.status == AT_END {
            return Err(0);
        }
        Ok(match &mut s.end {
            End::Bytes(b, at) => {
                let n = to.len().min(b.len() - *at);
                to[..n].copy_from_slice(&b[*at..][..n]);
                *at += n;
                Ok(Ok(n))
            }
            End::File(f, ended) => {
                let n = f.read(to);
                *ended = n.as_ref().is_ok_and(|n| *n == 0);
                Ok(n.map_err(|e| of_system(&e)))
            }
            _ => slow(s).map_or(Ok(Ok(0)), Err),
        })
    });
    let r = match quick {
        Err(n) => return n,
        Ok(Ok(r)) => r,
        Ok(Err(Slow::Pipe(p))) => p.read(to),
        Ok(Err(Slow::Net(n))) => n.line().and_then(|_| n.incoming.read(to)),
    };
    finish(o, r, to.len(), true)
}
fn write(o: Id, from: &[u8]) -> isize {
    let quick = on(o, |s| {
        if !matches!(s.status, OPENING | OPEN) {
            return Err(-1);
        }
        Ok(match &mut s.end {
            End::File(f, _) => Ok(f.write(from).map_err(|e| of_system(&e))),
            End::Collect(v) => {
                v.extend(from);
                Ok(Ok(from.len()))
            }
            End::Room(at, room, used) => {
                let n = from.len().min(*room - *used);
                unsafe { std::ptr::copy_nonoverlapping(from.as_ptr(), (*at + *used) as *mut u8, n) };
                *used += n;
                const NO_ROOM: isize = 12;
                Ok(if n == 0 && !from.is_empty() { Err(Trouble { domain: "NSPOSIXErrorDomain", code: NO_ROOM, text: "There is no more room.".into() }) } else { Ok(n) })
            }
            _ => slow(s).map_or(Err(Slow::Pipe(Arc::default())), Err),
        })
    });
    let r = match quick {
        Err(n) => return n,
        Ok(Ok(r)) => r,
        Ok(Err(Slow::Net(n))) => n.write(from),
        Ok(Err(Slow::Pipe(p))) => {
            let mut s = p.moved.wait_while(locked(&p.state), |s| s.bytes.len() >= s.room && !s.ended).unwrap_or_else(|e| e.into_inner());
            const BROKEN: isize = 32;
            let r = if s.ended {
                Err(Trouble { domain: "NSPOSIXErrorDomain", code: BROKEN, text: "Nobody reads this stream any more.".into() })
            } else {
                let n = from.len().min(s.room - s.bytes.len());
                s.bytes.extend(&from[..n]);
                Ok(n)
            };
            drop(s);
            p.tell();
            r
        }
    };
    finish(o, r, from.len(), false)
}
/// All there is to read, from a stream that was not opened yet or was.
pub fn read_all(o: Id) -> Vec<u8> {
    s_open(o, std::ptr::null());
    let (mut all, mut b) = (Vec::new(), vec![0u8; 64 << 10]);
    loop {
        match read(o, &mut b) {
            n @ 1.. => all.extend(&b[..n as usize]),
            _ => return all,
        }
    }
}

extern "C-unwind" fn s_read(o: Id, _: Sel, to: *mut u8, most: usize) -> isize {
    if to.is_null() { -1 } else { read(o, unsafe { std::slice::from_raw_parts_mut(to, most) }) }
}
extern "C-unwind" fn s_write(o: Id, _: Sel, from: *const u8, n: usize) -> isize {
    if from.is_null() { -1 } else { write(o, unsafe { std::slice::from_raw_parts(from, n) }) }
}
extern "C-unwind" fn s_ready(o: Id, _: Sel) -> bool {
    on(o, |s| matches!(s.status, OPENING | OPEN) && s.ready())
}
extern "C-unwind" fn s_buffer(o: Id, _: Sel, at: *mut usize, n: *mut usize) -> bool {
    on(o, |s| {
        let End::Bytes(b, from) = &s.end else { return false };
        unsafe {
            if !at.is_null() {
                *at = b.as_ptr() as usize + from;
            }
            if !n.is_null() {
                *n = b.len() - from;
            }
        }
        true
    })
}
extern "C-unwind" fn s_status(o: Id, _: Sel) -> usize {
    on(o, |s| {
        s.due();
        s.status
    })
}
extern "C-unwind" fn s_error(o: Id, _: Sel) -> Id {
    let t = on(o, |s| {
        s.due();
        s.trouble.clone()
    });
    t.map_or(NIL, |t| objc_autorelease(nserror_new(t.domain, t.code, &t.text)))
}
extern "C-unwind" fn s_delegate(o: Id, _: Sel) -> Id {
    let d = on(o, |s| s.delegate.get());
    if d.is_null() { o } else { d }
}
extern "C-unwind" fn s_set_delegate(o: Id, _: Sel, d: Id) {
    let old = on(o, |s| std::mem::replace(&mut s.delegate, Weak::new(if d == o { NIL } else { d })));
    drop(old);
    wake(o);
}
extern "C-unwind" fn s_property(o: Id, _: Sel, key: Id) -> Id {
    let key = string(key).unwrap_or_default();
    let (known, net) = on(o, |s| {
        let v = match (key.as_str(), &mut s.end) {
            (DATA_WRITTEN, End::Collect(v)) => objc_autorelease(nsdata_from_bytes(v)),
            (FILE_OFFSET, End::File(f, _)) => objc_autorelease(nsnumber_int(f.stream_position().unwrap_or(0) as i64)),
            (FILE_OFFSET, End::Bytes(_, at)) => objc_autorelease(nsnumber_int(*at as i64)),
            _ => s.properties.get(&key).map_or(NIL, |v| v.get()),
        };
        (v, if let End::Net(n) = &s.end { Some(n.clone()) } else { None })
    });
    let Some(n) = net.filter(|_| known.is_null()) else { return known };
    match (key.as_str(), &n.to) {
        // As bytes, which is how it is asked for in C too.
        (HANDLE, _) => locked(&n.state).line.as_ref().map_or(NIL, |l| objc_autorelease(nsdata_from_bytes(&l.fd().to_ne_bytes()))),
        (HOST, Where::Host(h, _)) => text(h),
        (PORT, Where::Host(_, p)) => objc_autorelease(nsnumber_int(*p as i64)),
        _ => NIL,
    }
}
extern "C-unwind" fn s_set_property(o: Id, _: Sel, v: Id, key: Id) -> bool {
    let key = string(key).unwrap_or_default();
    let v = Held::new(v);
    on(o, |s| {
        if key == FILE_OFFSET {
            let to = send(v.get(), "longLongValue", &[]) as u64;
            return match &mut s.end {
                End::File(f, ended) => {
                    *ended = false;
                    f.seek(std::io::SeekFrom::Start(to)).is_ok()
                }
                End::Bytes(b, at) => {
                    *at = b.len().min(to as usize);
                    true
                }
                _ => false,
            };
        }
        // How a connection is made cannot change once it is.
        if (key == TLS || key == LEVEL) && s.status != NOT_OPEN {
            return false;
        }
        if let (CLOSES_HANDLE, End::Net(n)) = (key.as_str(), &s.end) {
            locked(&n.state).closes = asks(v.get(), "boolValue", &[]);
        }
        s.properties.insert(key, v);
        true
    })
}
fn schedule(o: Id, l: usize, mode: Id) {
    let new = runloop::attach(l as *mut c_void, mode);
    on(o, |s| s.loops.push(new.into()));
    wake(o);
}
fn unschedule(o: Id, l: usize, mode: Id) {
    let gone: Vec<_> = on(o, |s| s.loops.extract_if(.., |x| x.is(l as *const c_void, mode)).collect());
    drop(gone);
}
fn loop_of(l: Id) -> usize {
    if responds(l, "getCFRunLoop") { send(l, "getCFRunLoop", &[]) as usize } else { l as usize }
}
extern "C-unwind" fn s_schedule(o: Id, _: Sel, l: Id, mode: Id) {
    schedule(o, loop_of(l), mode);
}
extern "C-unwind" fn s_unschedule(o: Id, _: Sel, l: Id, mode: Id) {
    unschedule(o, loop_of(l), mode);
}

// --- Making them ---

fn new(name: &str) -> Id {
    objc_autorelease(send(class(name), "new", &[]))
}
fn reader(end: End) -> Id {
    let o = new("NSInputStream");
    on(o, |s| s.end = end);
    o
}
fn writer(end: End) -> Id {
    let o = new("NSOutputStream");
    on(o, |s| (s.end, s.writes) = (end, true));
    o
}
fn path(url: Id) -> String {
    string(send(url, "path", &[])).unwrap_or_default()
}
fn to_init(o: Id, end: End, writes: bool) -> Id {
    on(o, |s| (s.end, s.writes) = (end, writes));
    o
}
fn bytes_of(data: Id) -> End {
    End::Bytes(Arc::new(nsdata_to_vec(data).unwrap_or_default()), 0)
}
extern "C-unwind" fn i_data(o: Id, _: Sel, d: Id) -> Id {
    to_init(o, bytes_of(d), false)
}
extern "C-unwind" fn i_path(o: Id, _: Sel, p: Id) -> Id {
    to_init(o, End::Path(string(p).unwrap_or_default(), false), false)
}
extern "C-unwind" fn i_url(o: Id, _: Sel, u: Id) -> Id {
    to_init(o, End::Path(path(u), false), false)
}
extern "C-unwind" fn o_memory(o: Id, _: Sel) -> Id {
    to_init(o, End::Collect(Vec::new()), true)
}
extern "C-unwind" fn o_buffer(o: Id, _: Sel, at: usize, room: usize) -> Id {
    to_init(o, End::Room(at, room, 0), true)
}
extern "C-unwind" fn o_path(o: Id, _: Sel, p: Id, append: bool) -> Id {
    to_init(o, End::Path(string(p).unwrap_or_default(), append), true)
}
extern "C-unwind" fn o_url(o: Id, _: Sel, u: Id, append: bool) -> Id {
    to_init(o, End::Path(path(u), append), true)
}
extern "C-unwind" fn c_data(_: Id, _: Sel, d: Id) -> Id {
    reader(bytes_of(d))
}
extern "C-unwind" fn c_path(_: Id, _: Sel, p: Id) -> Id {
    reader(End::Path(string(p).unwrap_or_default(), false))
}
extern "C-unwind" fn c_url(_: Id, _: Sel, u: Id) -> Id {
    reader(End::Path(path(u), false))
}
extern "C-unwind" fn c_memory(_: Id, _: Sel) -> Id {
    writer(End::Collect(Vec::new()))
}
extern "C-unwind" fn c_buffer(_: Id, _: Sel, at: usize, room: usize) -> Id {
    writer(End::Room(at, room, 0))
}
extern "C-unwind" fn c_to_path(_: Id, _: Sel, p: Id, append: bool) -> Id {
    writer(End::Path(string(p).unwrap_or_default(), append))
}
extern "C-unwind" fn c_to_url(_: Id, _: Sel, u: Id, append: bool) -> Id {
    writer(End::Path(path(u), append))
}
/// Puts new streams where they are wanted: the caller's own in C.
fn give(two: [(*mut Id, Id); 2], own: bool) {
    for (to, o) in two {
        if !to.is_null() {
            unsafe { *to = if own { objc_retain(o) } else { o } };
        }
    }
}
fn bound(room: usize) -> (Id, Id) {
    let p = Arc::new(Pipe::default());
    locked(&p.state).room = room.max(1);
    (reader(End::Pipe(p.clone())), writer(End::Pipe(p)))
}
fn connected(to: Where) -> (Id, Id) {
    let n = Net::new(to);
    (reader(End::Net(n.clone())), writer(End::Net(n)))
}
extern "C-unwind" fn c_bound(_: Id, _: Sel, room: usize, r: *mut Id, w: *mut Id) {
    let (a, b) = bound(room);
    give([(r, a), (w, b)], false);
}
extern "C-unwind" fn c_host(_: Id, _: Sel, host: Id, port: isize, r: *mut Id, w: *mut Id) {
    let (a, b) = connected(Where::Host(string(host).unwrap_or_default(), port as u16));
    give([(r, a), (w, b)], false);
}

// --- The same in C ---

extern "C" fn cf_read_bytes(_: Id, at: *const u8, n: isize, free: *const c_void) -> Id {
    let b = if at.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(at, n.max(0) as usize) }.to_vec() };
    // The bytes are copied, so the app's can go now.
    obuntu_abi_darwin::cf_extra::cf_allocator_deallocate(free, at as *mut c_void);
    objc_retain(reader(End::Bytes(Arc::new(b), 0)))
}
extern "C" fn cf_read_file(_: Id, url: Id) -> Id {
    objc_retain(reader(End::Path(path(url), false)))
}
extern "C" fn cf_write_file(_: Id, url: Id) -> Id {
    objc_retain(writer(End::Path(path(url), false)))
}
extern "C" fn cf_write_memory(_: Id, _: Id) -> Id {
    objc_retain(writer(End::Collect(Vec::new())))
}
extern "C" fn cf_write_buffer(_: Id, at: usize, room: isize) -> Id {
    objc_retain(writer(End::Room(at, room.max(0) as usize, 0)))
}
extern "C" fn cf_bound(_: Id, r: *mut Id, w: *mut Id, room: isize) {
    let (a, b) = bound(room.max(0) as usize);
    give([(r, a), (w, b)], true);
}
extern "C" fn cf_socket(_: Id, fd: i32, r: *mut Id, w: *mut Id) {
    let (a, b) = connected(Where::Socket(fd));
    give([(r, a), (w, b)], true);
}
extern "C" fn cf_host(_: Id, host: Id, port: u32, r: *mut Id, w: *mut Id) {
    let (a, b) = connected(Where::Host(string(host).unwrap_or_default(), port as u16));
    give([(r, a), (w, b)], true);
}
extern "C" fn cf_open(o: Id) -> bool {
    s_open(o, std::ptr::null());
    s_status(o, std::ptr::null()) != FAILED
}
extern "C" fn cf_close(o: Id) {
    s_close(o, std::ptr::null());
}
extern "C" fn cf_read(o: Id, to: *mut u8, n: isize) -> isize {
    s_read(o, std::ptr::null(), to, n.max(0) as usize)
}
extern "C" fn cf_write(o: Id, from: *const u8, n: isize) -> isize {
    s_write(o, std::ptr::null(), from, n.max(0) as usize)
}
extern "C" fn cf_ready(o: Id) -> bool {
    s_ready(o, std::ptr::null())
}
extern "C" fn cf_status(o: Id) -> isize {
    s_status(o, std::ptr::null()) as isize
}
extern "C" fn cf_error(o: Id) -> Id {
    let e = s_error(o, std::ptr::null());
    if e.is_null() { NIL } else { objc_retain(e) }
}
/// `CFStreamError`.
#[repr(C)]
pub struct StreamError {
    domain: isize,
    code: i32,
}
extern "C" fn cf_plain_error(o: Id) -> StreamError {
    const POSIX: isize = 1;
    const NETWORK: isize = 12;
    const SECURE: isize = 3;
    on(o, |s| s.trouble.as_ref().map_or(StreamError { domain: 0, code: 0 }, |t| {
        let domain = match t.domain {
            "NSPOSIXErrorDomain" => POSIX,
            "kCFErrorDomainCFNetwork" => NETWORK,
            _ => SECURE,
        };
        StreamError { domain, code: t.code as i32 }
    }))
}
extern "C" fn cf_buffer(o: Id, most: isize, n: *mut isize) -> usize {
    let (mut at, mut have) = (0, 0);
    s_buffer(o, std::ptr::null(), &mut at, &mut have);
    let give = if most > 0 { have.min(most as usize) } else { have };
    // What is given so is read.
    on(o, |s| {
        if let End::Bytes(_, from) = &mut s.end {
            *from += give;
        }
        s.told_ready = false;
    });
    if !n.is_null() {
        unsafe { *n = give as isize };
    }
    at
}
extern "C" fn cf_property(o: Id, key: Id) -> Id {
    let v = s_property(o, std::ptr::null(), key);
    if v.is_null() { NIL } else { objc_retain(v) }
}
extern "C" fn cf_set_property(o: Id, key: Id, v: Id) -> bool {
    s_set_property(o, std::ptr::null(), v, key)
}
extern "C" fn cf_client(o: Id, wants: usize, code: usize, context: *const [usize; 5]) -> bool {
    // Version, what it is given, and how that is kept and let go of.
    let [_, info, keep, release, _] = if context.is_null() { [0; 5] } else { unsafe { *context } };
    let new = (code != 0 && wants != 0).then(|| {
        let kept = if keep != 0 { guest_call::call_c(keep, &[info as u64]) as usize } else { info };
        Client { code, info: kept, release, wants: wants as u64 }
    });
    let old = on(o, |s| std::mem::replace(&mut s.client, new));
    if let Some(c) = old.filter(|c| c.release != 0) {
        guest_call::call_c(c.release, &[c.info as u64]);
    }
    wake(o);
    true
}
extern "C" fn cf_schedule(o: Id, l: usize, mode: Id) {
    schedule(o, l, mode);
}
extern "C" fn cf_unschedule(o: Id, l: usize, mode: Id) {
    unschedule(o, l, mode);
}
extern "C" fn cf_queue(o: Id, q: *mut c_void) {
    if !q.is_null() {
        sync::dispatch_retain(q);
    }
    let old = on(o, |s| std::mem::replace(&mut s.queue, q as usize));
    if old != 0 {
        sync::dispatch_release(old as *mut c_void);
    }
    wake(o);
}
extern "C" fn cf_get_queue(o: Id) -> usize {
    on(o, |s| s.queue)
}
/// Core Foundation's numbers for the two kinds.
const READ_TYPE: usize = 250;
const WRITE_TYPE: usize = READ_TYPE + 1;
extern "C" fn cf_read_type() -> usize {
    READ_TYPE
}
extern "C" fn cf_write_type() -> usize {
    WRITE_TYPE
}

const TEXTS: &[(&str, &str)] = &[
    ("_NSStreamDataWrittenToMemoryStreamKey", DATA_WRITTEN),
    ("_NSStreamFileCurrentOffsetKey", FILE_OFFSET),
    ("_NSStreamSocketSecurityLevelKey", LEVEL),
    ("_NSStreamSocketSecurityLevelNone", LEVEL_NONE),
    ("_NSStreamSocketSecurityLevelSSLv2", "kCFStreamSocketSecurityLevelSSLv2"),
    ("_NSStreamSocketSecurityLevelSSLv3", "kCFStreamSocketSecurityLevelSSLv3"),
    ("_NSStreamSocketSecurityLevelTLSv1", "kCFStreamSocketSecurityLevelTLSv1"),
    ("_NSStreamSocketSecurityLevelNegotiatedSSL", "kCFStreamSocketSecurityLevelNegotiatedSSL"),
    ("_NSStreamSOCKSProxyConfigurationKey", "kCFStreamPropertySOCKSProxy"),
    ("_NSStreamSocketSSLErrorDomain", "NSStreamSocketSSLErrorDomain"),
    ("_NSStreamSOCKSErrorDomain", "NSStreamSOCKSErrorDomain"),
    ("_NSStreamNetworkServiceType", "kCFStreamNetworkServiceType"),
    ("_NSStreamNetworkServiceTypeVoIP", "kCFStreamNetworkServiceTypeVoIP"),
    ("_NSStreamNetworkServiceTypeVideo", "kCFStreamNetworkServiceTypeVideo"),
    ("_NSStreamNetworkServiceTypeBackground", "kCFStreamNetworkServiceTypeBackground"),
    ("_NSStreamNetworkServiceTypeVoice", "kCFStreamNetworkServiceTypeVoice"),
    ("_kCFStreamPropertyDataWritten", DATA_WRITTEN),
    ("_kCFStreamPropertyFileCurrentOffset", FILE_OFFSET),
    ("_kCFStreamPropertyAppendToFile", APPEND),
    ("_kCFStreamPropertySocketNativeHandle", HANDLE),
    ("_kCFStreamPropertyShouldCloseNativeSocket", CLOSES_HANDLE),
    ("_kCFStreamPropertySocketSecurityLevel", LEVEL),
    ("_kCFStreamPropertySSLSettings", TLS),
    ("_kCFStreamPropertySocketRemoteHostName", HOST),
    ("_kCFStreamPropertySocketRemotePortNumber", PORT),
    ("_kCFStreamSSLPeerName", PEER),
    ("_kCFStreamSSLValidatesCertificateChain", CHECKS),
    ("_kCFStreamSocketSecurityLevelNone", LEVEL_NONE),
    ("_kCFStreamSocketSecurityLevelNegotiatedSSL", "kCFStreamSocketSecurityLevelNegotiatedSSL"),
];

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    crate::toll_free::add_type("NSInputStream", READ_TYPE);
    crate::toll_free::add_type("NSOutputStream", WRITE_TYPE);
    for (name, f) in [
        ("_CFReadStreamCreateWithBytesNoCopy", cf_read_bytes as P),
        ("_CFReadStreamCreateWithFile", cf_read_file as P),
        ("_CFWriteStreamCreateWithFile", cf_write_file as P),
        ("_CFWriteStreamCreateWithAllocatedBuffers", cf_write_memory as P),
        ("_CFWriteStreamCreateWithBuffer", cf_write_buffer as P),
        ("_CFStreamCreateBoundPair", cf_bound as P),
        ("_CFStreamCreatePairWithSocket", cf_socket as P),
        ("_CFStreamCreatePairWithSocketToHost", cf_host as P),
        ("_CFReadStreamOpen", cf_open as P),
        ("_CFWriteStreamOpen", cf_open as P),
        ("_CFReadStreamClose", cf_close as P),
        ("_CFWriteStreamClose", cf_close as P),
        ("_CFReadStreamRead", cf_read as P),
        ("_CFWriteStreamWrite", cf_write as P),
        ("_CFReadStreamHasBytesAvailable", cf_ready as P),
        ("_CFWriteStreamCanAcceptBytes", cf_ready as P),
        ("_CFReadStreamGetStatus", cf_status as P),
        ("_CFWriteStreamGetStatus", cf_status as P),
        ("_CFReadStreamCopyError", cf_error as P),
        ("_CFWriteStreamCopyError", cf_error as P),
        ("_CFReadStreamGetError", cf_plain_error as P),
        ("_CFWriteStreamGetError", cf_plain_error as P),
        ("_CFReadStreamGetBuffer", cf_buffer as P),
        ("_CFReadStreamCopyProperty", cf_property as P),
        ("_CFWriteStreamCopyProperty", cf_property as P),
        ("_CFReadStreamSetProperty", cf_set_property as P),
        ("_CFWriteStreamSetProperty", cf_set_property as P),
        ("_CFReadStreamSetClient", cf_client as P),
        ("_CFWriteStreamSetClient", cf_client as P),
        ("_CFReadStreamScheduleWithRunLoop", cf_schedule as P),
        ("_CFWriteStreamScheduleWithRunLoop", cf_schedule as P),
        ("_CFReadStreamUnscheduleFromRunLoop", cf_unschedule as P),
        ("_CFWriteStreamUnscheduleFromRunLoop", cf_unschedule as P),
        ("_CFReadStreamSetDispatchQueue", cf_queue as P),
        ("_CFWriteStreamSetDispatchQueue", cf_queue as P),
        ("_CFReadStreamCopyDispatchQueue", cf_get_queue as P),
        ("_CFWriteStreamCopyDispatchQueue", cf_get_queue as P),
        ("_CFReadStreamGetTypeID", cf_read_type as P),
        ("_CFWriteStreamGetTypeID", cf_write_type as P),
    ] {
        syms.insert(name, f as usize);
    }
    for (name, value) in TEXTS {
        let place: &'static usize = Box::leak(Box::new(crate::strings::nsstring_from_str(value) as usize));
        syms.insert(name, place as *const usize as usize);
    }
    for name in ["NSStream", "NSInputStream", "NSOutputStream"] {
        let c = class(name);
        syms.insert(Box::leak(format!("_OBJC_CLASS_$_{name}").into_boxed_str()), c as usize);
        syms.insert(Box::leak(format!("_OBJC_METACLASS_$_{name}").into_boxed_str()), obuntu_abi_objc::runtime::object_getClass(c) as usize);
    }
}
pub fn init() {
    let c = define::<Stream>("NSStream", "NSObject");
    methods(c, &[
        ("init", init_plain as P),
        ("open", s_open as P),
        ("close", s_close as P),
        ("delegate", s_delegate as P),
        ("setDelegate:", s_set_delegate as P),
        ("propertyForKey:", s_property as P),
        ("setProperty:forKey:", s_set_property as P),
        ("scheduleInRunLoop:forMode:", s_schedule as P),
        ("removeFromRunLoop:forMode:", s_unschedule as P),
        ("streamStatus", s_status as P),
        ("streamError", s_error as P),
    ]);
    class_methods(c, &[
        ("getStreamsToHostWithName:port:inputStream:outputStream:", c_host as P),
        ("getBoundStreamsWithBufferSize:inputStream:outputStream:", c_bound as P),
    ]);
    let c = define::<Stream>("NSInputStream", "NSStream");
    methods(c, &[
        ("initWithData:", i_data as P),
        ("initWithFileAtPath:", i_path as P),
        ("initWithURL:", i_url as P),
        ("read:maxLength:", s_read as P),
        ("getBuffer:length:", s_buffer as P),
        ("hasBytesAvailable", s_ready as P),
    ]);
    class_methods(c, &[("inputStreamWithData:", c_data as P), ("inputStreamWithFileAtPath:", c_path as P), ("inputStreamWithURL:", c_url as P)]);
    let c = define::<Stream>("NSOutputStream", "NSStream");
    methods(c, &[
        ("initToMemory", o_memory as P),
        ("initToBuffer:capacity:", o_buffer as P),
        ("initToFileAtPath:append:", o_path as P),
        ("initWithURL:append:", o_url as P),
        ("write:maxLength:", s_write as P),
        ("hasSpaceAvailable", s_ready as P),
    ]);
    class_methods(c, &[
        ("outputStreamToMemory", c_memory as P),
        ("outputStreamToBuffer:capacity:", c_buffer as P),
        ("outputStreamToFileAtPath:append:", c_to_path as P),
        ("outputStreamWithURL:append:", c_to_url as P),
    ]);
}
extern "C-unwind" fn init_plain(o: Id, _: Sel) -> Id {
    on(o, |_| ());
    o
}

#[cfg(test)]
mod tests;
