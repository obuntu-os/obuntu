//! Running other programs: `NSTask`, `NSPipe` and `NSFileHandle`.

use crate::files::problem;
use crate::support::*;
use crate::values::{nsdata_from_bytes, nsdata_to_vec};
use obuntu_abi_darwin::gs_tls::spawn_named;
use std::ffi::{c_void, CString};
use std::io::{Error, ErrorKind};
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex};

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    found: i16,
}
const POLLIN: i16 = 1;
const POLLOUT: i16 = 4;
const EINTR: i32 = 4;
// `poll` takes the same array under another name in each file here.
#[allow(clashing_extern_declarations)]
unsafe extern "C" {
    fn read(fd: i32, to: *mut c_void, n: usize) -> isize;
    fn write(fd: i32, from: *const c_void, n: usize) -> isize;
    fn close(fd: i32) -> i32;
    fn lseek(fd: i32, by: i64, from: i32) -> i64;
    fn ftruncate(fd: i32, size: i64) -> i32;
    fn fsync(fd: i32) -> i32;
    fn open(path: *const i8, flags: i32, ...) -> i32;
    fn pipe2(fds: *mut i32, flags: i32) -> i32;
    fn poll(fds: *mut PollFd, n: u64, wait: i32) -> i32;
    fn eventfd(value: u32, flags: i32) -> i32;
    fn kill(pid: i32, signal: i32) -> i32;
    fn syscall(number: i64, ...) -> i64;
}
const CLOEXEC: i32 = 0o2000000;

/// Repeats a call a signal cut short.
fn retry(mut f: impl FnMut() -> isize) -> Result<usize, Error> {
    loop {
        match usize::try_from(f()) {
            Ok(n) => return Ok(n),
            Err(_) => {
                let e = Error::last_os_error();
                if e.raw_os_error() != Some(EINTR) {
                    return Err(e);
                }
            }
        }
    }
}
/// Tells the caller about a failure through its `NSError **`.
fn report<T>(r: Result<T, Error>, error: *mut Id, writing: bool) -> Option<T> {
    match r {
        Ok(v) => Some(v),
        Err(e) => {
            if !error.is_null() {
                unsafe { *error = problem(&e, None, writing) };
            }
            None
        }
    }
}
fn data(b: &[u8]) -> Id {
    objc_autorelease(nsdata_from_bytes(b))
}

// ---------------------------------------------------------------- NSFileHandle

/// Calls a handler for as long as its file has something to read, or room to write.
struct Watch {
    stop: AtomicBool,
    wake: OwnedFd,
    block: Held,
}
impl Watch {
    fn start(handle: Id, fd: i32, block: Id, events: i16) -> Option<Arc<Watch>> {
        let wake = unsafe { eventfd(0, CLOEXEC) };
        if block.is_null() || wake < 0 || fd < 0 {
            return None;
        }
        let block = keep_block(block);
        let watch = Arc::new(Watch { stop: AtomicBool::new(false), wake: unsafe { OwnedFd::from_raw_fd(wake) }, block });
        let own = watch.clone();
        // The handle is held weakly, so the watch ends with it.
        let weak = Weak::new(handle);
        let run = move || {
            let mut fds = [PollFd { fd, events, found: 0 }, PollFd { fd: own.wake.as_raw_fd(), events: POLLIN, found: 0 }];
            while !own.stop.load(SeqCst) {
                let n = unsafe { poll(fds.as_mut_ptr(), 2, -1) };
                if own.stop.load(SeqCst) {
                    break;
                }
                if n <= 0 || fds[0].found == 0 {
                    continue;
                }
                let there = pooled(|| {
                    let handle = weak.get();
                    call(if handle.is_null() { NIL } else { own.block.get() }, &[handle as u64]);
                    !handle.is_null()
                });
                if !there {
                    break;
                }
                if fds[0].found & events == 0 {
                    // Closed at the other end: the handler hears so until it is removed.
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
        };
        spawn_named("NSFileHandle", run).ok()?;
        Some(watch)
    }
    fn end(&self) {
        self.stop.store(true, SeqCst);
        unsafe { write(self.wake.as_raw_fd(), 1u64.to_ne_bytes().as_ptr().cast(), 8) };
    }
}

struct Handle {
    fd: i32,
    owned: bool,
    reading: Option<Arc<Watch>>,
    writing: Option<Arc<Watch>>,
}
impl Default for Handle {
    fn default() -> Handle {
        Handle { fd: -1, owned: false, reading: None, writing: None }
    }
}
impl Handle {
    fn shut(&mut self) -> Result<(), Error> {
        for w in [self.reading.take(), self.writing.take()].into_iter().flatten() {
            w.end();
        }
        let fd = std::mem::replace(&mut self.fd, -1);
        if fd >= 0 && unsafe { close(fd) } != 0 { Err(Error::last_os_error()) } else { Ok(()) }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.owned {
            self.fd = -1;
        }
        let _ = self.shut();
    }
}
fn fd(o: Id) -> i32 {
    with::<Handle, _>(o, |h| h.fd)
}
fn handle(class: Id, fd: i32, owned: bool) -> Id {
    make(class, Handle { fd, owned, reading: None, writing: None })
}

fn read_some(fd: i32, most: usize) -> Result<Vec<u8>, Error> {
    let mut b = vec![0; most];
    let n = retry(|| unsafe { read(fd, b.as_mut_ptr().cast(), most) })?;
    b.truncate(n);
    Ok(b)
}
/// Reads until the end, or `most` bytes.
fn read_all(fd: i32, most: usize) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    while out.len() < most {
        let b = read_some(fd, (most - out.len()).min(1 << 16))?;
        if b.is_empty() {
            break;
        }
        out.extend(b);
    }
    Ok(out)
}
fn write_all(fd: i32, mut b: &[u8]) -> Result<(), Error> {
    while !b.is_empty() {
        b = &b[retry(|| unsafe { write(fd, b.as_ptr().cast(), b.len()) })?..];
    }
    Ok(())
}
fn seek(fd: i32, by: i64, from: i32) -> Result<u64, Error> {
    u64::try_from(unsafe { lseek(fd, by, from) }).map_err(|_| Error::last_os_error())
}
/// What is there: a file's rest, or what a pipe or socket has so far, waiting for some.
fn available(fd: i32) -> Result<Vec<u8>, Error> {
    if seek(fd, 0, 1).is_ok() { read_all(fd, usize::MAX) } else { read_some(fd, 1 << 16) }
}
/// The older methods raise what the newer give as an error.
fn or_raise<T: Default>(r: Result<T, Error>) -> T {
    r.unwrap_or_else(|e| {
        crate::extras::raise("NSFileHandleOperationException", &e.to_string());
        T::default()
    })
}

fn open_path(class: Id, path: Id, flags: i32, error: *mut Id) -> Id {
    let p = string(path).unwrap_or_default();
    let c = CString::new(p.as_str()).unwrap_or_default();
    let fd = unsafe { open(c.as_ptr(), flags | CLOEXEC) };
    if fd >= 0 {
        return handle(class, fd, true);
    }
    let e = Error::last_os_error();
    if !error.is_null() {
        unsafe { *error = problem(&e, Some(&p), flags != 0) };
    }
    NIL
}
macro_rules! openers {
    ($($path:ident $url:ident $flags:expr;)*) => { $(
        extern "C-unwind" fn $path(class: Id, _: Sel, path: Id) -> Id {
            open_path(class, path, $flags, std::ptr::null_mut())
        }
        extern "C-unwind" fn $url(class: Id, _: Sel, url: Id, error: *mut Id) -> Id {
            open_path(class, send(url, "path", &[]), $flags, error)
        }
    )* };
}
openers! {
    fh_reading fh_reading_url 0;
    fh_writing fh_writing_url 1;
    fh_updating fh_updating_url 2;
}
/// One handle for the whole run of the program.
fn standard(class: Id, which: usize) -> Id {
    static KNOWN: Mutex<[usize; 4]> = Mutex::new([0; 4]);
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if known[which] == 0 {
        let fd = if which == 3 { unsafe { open(c"/dev/null".as_ptr(), 2 | CLOEXEC) } } else { which as i32 };
        known[which] = objc_retain(handle(class, fd, false)) as usize;
    }
    known[which] as Id
}
extern "C-unwind" fn fh_stdin(class: Id, _: Sel) -> Id {
    standard(class, 0)
}
extern "C-unwind" fn fh_stdout(class: Id, _: Sel) -> Id {
    standard(class, 1)
}
extern "C-unwind" fn fh_stderr(class: Id, _: Sel) -> Id {
    standard(class, 2)
}
extern "C-unwind" fn fh_null(class: Id, _: Sel) -> Id {
    standard(class, 3)
}
extern "C-unwind" fn fh_init(this: Id, _: Sel, fd: i32) -> Id {
    with::<Handle, _>(this, |h| (h.fd, h.owned) = (fd, false));
    this
}
extern "C-unwind" fn fh_init_close(this: Id, _: Sel, fd: i32, owned: bool) -> Id {
    with::<Handle, _>(this, |h| (h.fd, h.owned) = (fd, owned));
    this
}
extern "C-unwind" fn fh_fd(this: Id, _: Sel) -> i32 {
    fd(this)
}
extern "C-unwind" fn fh_read_end(this: Id, _: Sel) -> Id {
    data(&or_raise(read_all(fd(this), usize::MAX)))
}
extern "C-unwind" fn fh_read_length(this: Id, _: Sel, n: usize) -> Id {
    data(&or_raise(read_all(fd(this), n)))
}
extern "C-unwind" fn fh_available(this: Id, _: Sel) -> Id {
    data(&or_raise(available(fd(this))))
}
extern "C-unwind" fn fh_read_end_error(this: Id, _: Sel, error: *mut Id) -> Id {
    report(read_all(fd(this), usize::MAX), error, false).map_or(NIL, |b| data(&b))
}
extern "C-unwind" fn fh_read_length_error(this: Id, _: Sel, n: usize, error: *mut Id) -> Id {
    report(read_all(fd(this), n), error, false).map_or(NIL, |b| data(&b))
}
extern "C-unwind" fn fh_write(this: Id, _: Sel, d: Id) {
    or_raise(write_all(fd(this), &nsdata_to_vec(d).unwrap_or_default()))
}
extern "C-unwind" fn fh_write_error(this: Id, _: Sel, d: Id, error: *mut Id) -> bool {
    report(write_all(fd(this), &nsdata_to_vec(d).unwrap_or_default()), error, true).is_some()
}
extern "C-unwind" fn fh_offset(this: Id, _: Sel) -> u64 {
    or_raise(seek(fd(this), 0, 1))
}
extern "C-unwind" fn fh_to_end(this: Id, _: Sel) -> u64 {
    or_raise(seek(fd(this), 0, 2))
}
extern "C-unwind" fn fh_to(this: Id, _: Sel, at: u64) {
    or_raise(seek(fd(this), at as i64, 0));
}
fn give_offset(r: Result<u64, Error>, out: *mut u64, error: *mut Id) -> bool {
    report(r, error, false).map(|n| if !out.is_null() { unsafe { *out = n } }).is_some()
}
extern "C-unwind" fn fh_offset_error(this: Id, _: Sel, out: *mut u64, error: *mut Id) -> bool {
    give_offset(seek(fd(this), 0, 1), out, error)
}
extern "C-unwind" fn fh_to_end_error(this: Id, _: Sel, out: *mut u64, error: *mut Id) -> bool {
    give_offset(seek(fd(this), 0, 2), out, error)
}
extern "C-unwind" fn fh_to_error(this: Id, _: Sel, at: u64, error: *mut Id) -> bool {
    give_offset(seek(fd(this), at as i64, 0), std::ptr::null_mut(), error)
}
/// Cuts the file at a place, and goes there.
fn cut(fd: i32, at: u64) -> Result<(), Error> {
    if unsafe { ftruncate(fd, at as i64) } != 0 {
        return Err(Error::last_os_error());
    }
    seek(fd, at as i64, 0).map(|_| ())
}
fn synchronize(fd: i32) -> Result<(), Error> {
    if unsafe { fsync(fd) } != 0 { Err(Error::last_os_error()) } else { Ok(()) }
}
extern "C-unwind" fn fh_cut(this: Id, _: Sel, at: u64) {
    or_raise(cut(fd(this), at))
}
extern "C-unwind" fn fh_cut_error(this: Id, _: Sel, at: u64, error: *mut Id) -> bool {
    report(cut(fd(this), at), error, true).is_some()
}
extern "C-unwind" fn fh_sync(this: Id, _: Sel) {
    or_raise(synchronize(fd(this)))
}
extern "C-unwind" fn fh_sync_error(this: Id, _: Sel, error: *mut Id) -> bool {
    report(synchronize(fd(this)), error, true).is_some()
}
fn shut(this: Id) -> Result<(), Error> {
    with::<Handle, _>(this, Handle::shut)
}
extern "C-unwind" fn fh_close(this: Id, _: Sel) {
    let _ = shut(this);
}
extern "C-unwind" fn fh_close_error(this: Id, _: Sel, error: *mut Id) -> bool {
    report(shut(this), error, true).is_some()
}
fn watch(this: Id, block: Id, events: i16, slot: fn(&mut Handle) -> &mut Option<Arc<Watch>>) {
    let new = Watch::start(this, fd(this), block, events);
    if let Some(old) = with::<Handle, _>(this, |h| std::mem::replace(slot(h), new)) {
        old.end();
    }
}
extern "C-unwind" fn fh_set_readable(this: Id, _: Sel, block: Id) {
    watch(this, block, POLLIN, |h| &mut h.reading);
}
extern "C-unwind" fn fh_set_writable(this: Id, _: Sel, block: Id) {
    watch(this, block, POLLOUT, |h| &mut h.writing);
}
extern "C-unwind" fn fh_readable(this: Id, _: Sel) -> Id {
    with::<Handle, _>(this, |h| h.reading.as_ref().map_or(NIL, |w| w.block.get()))
}
extern "C-unwind" fn fh_writable(this: Id, _: Sel) -> Id {
    with::<Handle, _>(this, |h| h.writing.as_ref().map_or(NIL, |w| w.block.get()))
}

/// Posts a notification from the main run loop.
fn post(name: &'static str, object: Id, info: Vec<(&'static str, Id)>) {
    struct Post(&'static str, Held, Held);
    extern "C" fn deliver(p: *mut c_void) {
        let p = unsafe { Box::from_raw(p as *mut Post) };
        notify(p.0, p.1.get(), p.2.get());
    }
    let info = info.into_iter().map(|(k, v)| (text(k), v)).collect();
    let info = objc_autorelease(crate::collections::nsdict_from_pairs(info));
    let p = Box::into_raw(Box::new(Post(name, Held::new(object), Held::new(info)))) as Id;
    obuntu_abi_darwin::sync::dispatch_async_f(obuntu_abi_darwin::sync::dispatch_get_main_queue(), p, deliver);
}
/// Reads away from the caller, then posts what came.
fn background(this: Id, name: &'static str, f: fn(i32) -> Result<Vec<u8>, Error>) {
    let (own, fd) = (Held::new(this), fd(this));
    let work = move || {
        pooled(|| {
            let r = f(fd);
            let mut info = vec![("NSFileHandleNotificationDataItem", data(r.as_deref().unwrap_or_default()))];
            if let Err(e) = &r {
                info.push(("NSFileHandleError", crate::values::nsnumber_int(e.raw_os_error().unwrap_or(0) as i64)));
            }
            post(name, own.get(), info);
        });
    };
    if spawn_named("NSFileHandle", work).is_err() {
        crate::extras::raise("NSFileHandleOperationException", "no thread to read on");
    }
}
extern "C-unwind" fn fh_read_background(this: Id, _: Sel) {
    background(this, "NSFileHandleReadCompletionNotification", available);
}
extern "C-unwind" fn fh_read_end_background(this: Id, _: Sel) {
    background(this, "NSFileHandleReadToEndOfFileCompletionNotification", |fd| read_all(fd, usize::MAX));
}
extern "C-unwind" fn fh_wait_background(this: Id, _: Sel) {
    background(this, "NSFileHandleDataAvailableNotification", |fd| {
        retry(|| unsafe { poll(&mut PollFd { fd, events: POLLIN, found: 0 }, 1, -1) as isize })?;
        Ok(Vec::new())
    });
}

// ---------------------------------------------------------------- NSPipe

#[derive(Default)]
struct Pipe(Held, Held);
fn fill_pipe(this: Id) -> Id {
    let mut fds = [-1; 2];
    if unsafe { pipe2(fds.as_mut_ptr(), CLOEXEC) } != 0 {
        return NIL;
    }
    let c = class("NSFileHandle");
    let ends = Pipe(Held::new(handle(c, fds[0], true)), Held::new(handle(c, fds[1], true)));
    with::<Pipe, _>(this, |p| *p = ends);
    this
}
extern "C-unwind" fn pipe_init(this: Id, _: Sel) -> Id {
    fill_pipe(this)
}
extern "C-unwind" fn pipe_make(class: Id, _: Sel) -> Id {
    fill_pipe(make(class, Pipe::default()))
}
extern "C-unwind" fn pipe_reading(this: Id, _: Sel) -> Id {
    with::<Pipe, _>(this, |p| p.0.get())
}
extern "C-unwind" fn pipe_writing(this: Id, _: Sel) -> Id {
    with::<Pipe, _>(this, |p| p.1.get())
}

// ---------------------------------------------------------------- NSTask

/// How a program ended, once it has.
#[derive(Default)]
struct Outcome {
    status: Mutex<Option<(i32, bool)>>,
    changed: Condvar,
}
#[derive(Default)]
struct Task {
    path: Held,
    arguments: Held,
    environment: Held,
    directory: Held,
    streams: [Held; 3],
    handler: Held,
    quality: isize,
    pid: i32,
    outcome: Option<Arc<Outcome>>,
}
fn task<R>(this: Id, f: impl FnOnce(&mut Task) -> R) -> R {
    with::<Task, _>(this, f)
}
fn outcome(this: Id) -> Option<Arc<Outcome>> {
    task(this, |t| t.outcome.clone())
}
fn ended(o: &Outcome) -> Option<(i32, bool)> {
    *o.status.lock().unwrap_or_else(|e| e.into_inner())
}

macro_rules! kept {
    ($($get:ident $set:ident $field:ident $([$i:expr])?;)*) => { $(
        extern "C-unwind" fn $get(this: Id, _: Sel) -> Id {
            task(this, |t| t.$field$([$i])?.clone()).get()
        }
        extern "C-unwind" fn $set(this: Id, _: Sel, v: Id) {
            // A copy is Apple's rule for the plain values; pipes and handles are shared.
            let v = Held::new(v);
            let _old = task(this, |t| std::mem::replace(&mut t.$field$([$i])?, v));
        }
    )* };
}
kept! {
    t_path t_set_path path;
    t_arguments t_set_arguments arguments;
    t_environment t_set_environment environment;
    t_directory t_set_directory directory;
    t_input t_set_input streams[0];
    t_output t_set_output streams[1];
    t_error t_set_error streams[2];
}
fn url(path: Id) -> Id {
    if path.is_null() { NIL } else { send(class("NSURL"), "fileURLWithPath:", &[path as usize]) }
}
extern "C-unwind" fn t_url(this: Id, s: Sel) -> Id {
    url(t_path(this, s))
}
extern "C-unwind" fn t_set_url(this: Id, s: Sel, u: Id) {
    t_set_path(this, s, send(u, "path", &[]));
}
extern "C-unwind" fn t_directory_url(this: Id, s: Sel) -> Id {
    url(t_directory(this, s))
}
extern "C-unwind" fn t_set_directory_url(this: Id, s: Sel, u: Id) {
    t_set_directory(this, s, send(u, "path", &[]));
}
extern "C-unwind" fn t_handler(this: Id, _: Sel) -> Id {
    task(this, |t| t.handler.clone()).get()
}
extern "C-unwind" fn t_set_handler(this: Id, _: Sel, block: Id) {
    let block = keep_block(block);
    let _old = task(this, |t| std::mem::replace(&mut t.handler, block));
}
extern "C-unwind" fn t_quality(this: Id, _: Sel) -> isize {
    task(this, |t| t.quality)
}
extern "C-unwind" fn t_set_quality(this: Id, _: Sel, q: isize) {
    task(this, |t| t.quality = q);
}

fn launch(this: Id) -> Result<(), Error> {
    let bad = |s: &str| Error::new(ErrorKind::InvalidInput, s);
    if outcome(this).is_some() {
        return Err(bad("task already launched"));
    }
    let (path, arguments, environment, directory, streams) =
        task(this, |t| (t.path.clone(), t.arguments.clone(), t.environment.clone(), t.directory.clone(), t.streams.clone()));
    let path = string(path.get()).ok_or_else(|| bad("launch path not set"))?;
    let arguments: Vec<String> = crate::collections::nsarray_to_vec(arguments.get()).unwrap_or_default().into_iter().filter_map(string).collect();
    let (program, arguments) = obuntu_abi_darwin::programs::command_for(&path, &arguments);
    let mut command = std::process::Command::new(&program);
    command.args(arguments);
    if !environment.get().is_null() {
        command.env_clear();
        for k in crate::collections::nsarray_to_vec(send(environment.get(), "allKeys", &[])).unwrap_or_default() {
            if let (Some(name), Some(v)) = (string(k), string(send(environment.get(), "objectForKey:", &[k as usize]))) {
                command.env(name, v);
            }
        }
    }
    // A shell is to start Mac programs too.
    let own = std::env::var_os("LD_PRELOAD");
    let had = command.get_envs().find(|(k, _)| *k == "LD_PRELOAD").map_or(own.as_deref(), |(_, v)| v);
    let more = obuntu_abi_darwin::programs::for_a_shell(&program, had);
    command.envs(more.into_iter().flatten());
    if let Some(d) = string(directory.get()) {
        command.current_dir(d);
    }
    let mut done_with = Vec::new();
    for (i, s) in streams.iter().map(Held::get).enumerate().filter(|s| !s.1.is_null()) {
        let end = if is_a(s, "NSPipe") {
            // The program's end of the pipe is its own from here on.
            let end = send(s, if i == 0 { "fileHandleForReading" } else { "fileHandleForWriting" }, &[]);
            done_with.push(end);
            end
        } else {
            s
        };
        let fd = send(end, "fileDescriptor", &[]) as usize as i32;
        if fd < 0 {
            return Err(bad("a standard stream is closed"));
        }
        let own = std::process::Stdio::from(unsafe { BorrowedFd::borrow_raw(fd) }.try_clone_to_owned()?);
        match i {
            0 => command.stdin(own),
            1 => command.stdout(own),
            _ => command.stderr(own),
        };
    }
    // Nothing else that is open here is passed on.
    unsafe {
        command.pre_exec(|| {
            const CLOSE_RANGE: i64 = 436;
            const ON_EXEC: u32 = 4;
            syscall(CLOSE_RANGE, 3u32, u32::MAX, ON_EXEC);
            Ok(())
        })
    };
    let mut child = command.spawn()?;
    drop(command);
    done_with.into_iter().for_each(|h| drop(shut(h)));
    let result = Arc::new(Outcome::default());
    task(this, |t| (t.pid, t.outcome) = (child.id() as i32, Some(result.clone())));
    let own = Held::new(this);
    let wait = move || {
        let status = child.wait();
        let (code, signalled) = status.map_or((-1, false), |s| (s.code().or(s.signal()).unwrap_or(-1), s.code().is_none()));
        *result.status.lock().unwrap_or_else(|e| e.into_inner()) = Some((code, signalled));
        result.changed.notify_all();
        pooled(|| {
            let handler = task(own.get(), |t| std::mem::take(&mut t.handler));
            if handler.get().is_null() {
                post("NSTaskDidTerminateNotification", own.get(), Vec::new());
            } else {
                call(handler.get(), &[own.get() as u64]);
            }
        });
    };
    spawn_named("NSTask", wait).map(|_| ())
}
extern "C-unwind" fn t_launch(this: Id, _: Sel) {
    if let Err(e) = launch(this) {
        crate::extras::raise("NSInvalidArgumentException", &e.to_string());
    }
}
extern "C-unwind" fn t_launch_error(this: Id, _: Sel, error: *mut Id) -> bool {
    let r = launch(this);
    if let (Err(e), false) = (&r, error.is_null()) {
        let path = string(t_path(this, std::ptr::null()));
        unsafe { *error = problem(e, path.as_deref(), false) };
    }
    r.is_ok()
}
extern "C-unwind" fn t_launched(class: Id, _: Sel, path: Id, arguments: Id) -> Id {
    let t = make(class, Task { path: Held::new(path), arguments: Held::new(arguments), ..Task::default() });
    t_launch(t, std::ptr::null());
    t
}
extern "C-unwind" fn t_launched_url(class: Id, s: Sel, url: Id, arguments: Id, error: *mut Id, handler: Id) -> Id {
    let t = make(class, Task { path: Held::new(send(url, "path", &[])), arguments: Held::new(arguments), ..Task::default() });
    t_set_handler(t, s, handler);
    if t_launch_error(t, s, error) { t } else { NIL }
}
/// Waits, letting the caller's run loop work: the program may be waiting on it.
extern "C-unwind" fn t_wait(this: Id, _: Sel) {
    let Some(o) = outcome(this) else { return };
    while ended(&o).is_none() {
        pooled(|| {
            let run_loop = send(class("NSRunLoop"), "currentRunLoop", &[]);
            let now = crate::url_date::nsdate_from_unix_secs(0.0);
            send(run_loop, "runMode:beforeDate:", &[text("kCFRunLoopDefaultMode") as usize, objc_autorelease(now) as usize]);
        });
        let status = o.status.lock().unwrap_or_else(|e| e.into_inner());
        if status.is_none() {
            let _ = o.changed.wait_timeout(status, std::time::Duration::from_millis(10));
        }
    }
}
fn signal(this: Id, s: i32) -> bool {
    let running = outcome(this).is_some_and(|o| ended(&o).is_none());
    running && unsafe { kill(task(this, |t| t.pid), s) } == 0
}
extern "C-unwind" fn t_terminate(this: Id, _: Sel) {
    signal(this, 15);
}
extern "C-unwind" fn t_interrupt(this: Id, _: Sel) {
    signal(this, 2);
}
extern "C-unwind" fn t_suspend(this: Id, _: Sel) -> bool {
    signal(this, 19)
}
extern "C-unwind" fn t_resume(this: Id, _: Sel) -> bool {
    signal(this, 18)
}
extern "C-unwind" fn t_running(this: Id, _: Sel) -> bool {
    outcome(this).is_some_and(|o| ended(&o).is_none())
}
extern "C-unwind" fn t_pid(this: Id, _: Sel) -> i32 {
    task(this, |t| t.pid)
}
fn result(this: Id) -> (i32, bool) {
    match outcome(this).map(|o| ended(&o)) {
        Some(Some(r)) => r,
        state => {
            crate::extras::raise("NSInvalidArgumentException", if state.is_some() { "task still running" } else { "task not launched" });
            (0, false)
        }
    }
}
extern "C-unwind" fn t_status(this: Id, _: Sel) -> i32 {
    result(this).0
}
/// 1 when it left by itself, 2 when a signal ended it.
extern "C-unwind" fn t_reason(this: Id, _: Sel) -> isize {
    1 + result(this).1 as isize
}

pub fn register() {
    let h = define::<Handle>("NSFileHandle", "NSObject");
    class_methods(h, &[
        ("fileHandleForReadingAtPath:", fh_reading as P),
        ("fileHandleForWritingAtPath:", fh_writing as P),
        ("fileHandleForUpdatingAtPath:", fh_updating as P),
        ("fileHandleForReadingFromURL:error:", fh_reading_url as P),
        ("fileHandleForWritingToURL:error:", fh_writing_url as P),
        ("fileHandleForUpdatingURL:error:", fh_updating_url as P),
        ("fileHandleWithStandardInput", fh_stdin as P),
        ("fileHandleWithStandardOutput", fh_stdout as P),
        ("fileHandleWithStandardError", fh_stderr as P),
        ("fileHandleWithNullDevice", fh_null as P),
    ]);
    methods(h, &[
        ("initWithFileDescriptor:", fh_init as P),
        ("initWithFileDescriptor:closeOnDealloc:", fh_init_close as P),
        ("fileDescriptor", fh_fd as P),
        ("availableData", fh_available as P),
        ("readDataToEndOfFile", fh_read_end as P),
        ("readDataOfLength:", fh_read_length as P),
        ("readDataToEndOfFileAndReturnError:", fh_read_end_error as P),
        ("readDataUpToLength:error:", fh_read_length_error as P),
        ("writeData:", fh_write as P),
        ("writeData:error:", fh_write_error as P),
        ("offsetInFile", fh_offset as P),
        ("seekToEndOfFile", fh_to_end as P),
        ("seekToFileOffset:", fh_to as P),
        ("getOffset:error:", fh_offset_error as P),
        ("seekToEndReturningOffset:error:", fh_to_end_error as P),
        ("seekToOffset:error:", fh_to_error as P),
        ("truncateFileAtOffset:", fh_cut as P),
        ("truncateAtOffset:error:", fh_cut_error as P),
        ("synchronizeFile", fh_sync as P),
        ("synchronizeAndReturnError:", fh_sync_error as P),
        ("closeFile", fh_close as P),
        ("closeAndReturnError:", fh_close_error as P),
        ("setReadabilityHandler:", fh_set_readable as P),
        ("readabilityHandler", fh_readable as P),
        ("setWriteabilityHandler:", fh_set_writable as P),
        ("writeabilityHandler", fh_writable as P),
        ("readInBackgroundAndNotify", fh_read_background as P),
        ("readToEndOfFileInBackgroundAndNotify", fh_read_end_background as P),
        ("waitForDataInBackgroundAndNotify", fh_wait_background as P),
    ]);
    let p = define::<Pipe>("NSPipe", "NSObject");
    class_methods(p, &[("pipe", pipe_make as P)]);
    methods(p, &[("init", pipe_init as P), ("fileHandleForReading", pipe_reading as P), ("fileHandleForWriting", pipe_writing as P)]);
    let t = define::<Task>("NSTask", "NSObject");
    class_methods(t, &[
        ("launchedTaskWithLaunchPath:arguments:", t_launched as P),
        ("launchedTaskWithExecutableURL:arguments:error:terminationHandler:", t_launched_url as P),
    ]);
    methods(t, &[
        ("init", init::<Task> as P),
        ("launchPath", t_path as P),
        ("setLaunchPath:", t_set_path as P),
        ("executableURL", t_url as P),
        ("setExecutableURL:", t_set_url as P),
        ("arguments", t_arguments as P),
        ("setArguments:", t_set_arguments as P),
        ("environment", t_environment as P),
        ("setEnvironment:", t_set_environment as P),
        ("currentDirectoryPath", t_directory as P),
        ("setCurrentDirectoryPath:", t_set_directory as P),
        ("currentDirectoryURL", t_directory_url as P),
        ("setCurrentDirectoryURL:", t_set_directory_url as P),
        ("standardInput", t_input as P),
        ("setStandardInput:", t_set_input as P),
        ("standardOutput", t_output as P),
        ("setStandardOutput:", t_set_output as P),
        ("standardError", t_error as P),
        ("setStandardError:", t_set_error as P),
        ("terminationHandler", t_handler as P),
        ("setTerminationHandler:", t_set_handler as P),
        ("qualityOfService", t_quality as P),
        ("setQualityOfService:", t_set_quality as P),
        ("launch", t_launch as P),
        ("launchAndReturnError:", t_launch_error as P),
        ("waitUntilExit", t_wait as P),
        ("terminate", t_terminate as P),
        ("interrupt", t_interrupt as P),
        ("suspend", t_suspend as P),
        ("resume", t_resume as P),
        ("isRunning", t_running as P),
        ("processIdentifier", t_pid as P),
        ("terminationStatus", t_status as P),
        ("terminationReason", t_reason as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(command: &str) -> (Id, Id) {
        let t = objc_autorelease(obuntu_abi_objc::runtime::objc_alloc_init(crate::payload::get_class("NSTask")));
        let out = send(class("NSPipe"), "pipe", &[]);
        send(t, "setLaunchPath:", &[text("/bin/sh") as usize]);
        send(t, "setArguments:", &[array(vec![objc_retain(text("-c")), objc_retain(text(command))]) as usize]);
        send(t, "setStandardOutput:", &[out as usize]);
        (t, send(out, "fileHandleForReading", &[]))
    }
    fn words(d: Id) -> String {
        String::from_utf8(nsdata_to_vec(d).unwrap_or_default()).unwrap_or_default()
    }

    #[test]
    fn programs_run_and_tell_how_they_ended() {
        crate::init_foundation_classes();
        let (t, out) = run("echo hello; exit 3");
        assert!(asks(t, "launchAndReturnError:", &[0]));
        assert_eq!(words(send(out, "readDataToEndOfFile", &[])), "hello\n");
        send(t, "waitUntilExit", &[]);
        assert_eq!(send(t, "terminationStatus", &[]) as i32, 3);
        assert_eq!(send(t, "terminationReason", &[]) as usize, 1);
        assert!(!asks(t, "isRunning", &[]));

        let (t, _) = run("sleep 60");
        send(t, "launch", &[]);
        assert!(asks(t, "isRunning", &[]));
        send(t, "terminate", &[]);
        send(t, "waitUntilExit", &[]);
        assert_eq!((send(t, "terminationStatus", &[]) as i32, send(t, "terminationReason", &[]) as usize), (15, 2));

        let (t, _) = run("");
        send(t, "setLaunchPath:", &[text("/no/such/program") as usize]);
        let mut error = NIL;
        assert!(!asks(t, "launchAndReturnError:", &[&mut error as *mut Id as usize]));
        assert_eq!(send(error, "code", &[]) as usize, 260);
    }

    #[test]
    fn a_program_reads_what_it_is_given_with_its_own_surroundings() {
        crate::init_foundation_classes();
        let (t, out) = run("read x; echo \"$x $WORD\"; pwd; ls /proc/self/fd | wc -l");
        let input = send(class("NSPipe"), "pipe", &[]);
        send(t, "setStandardInput:", &[input as usize]);
        let vars = send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[text("there") as usize, text("WORD") as usize]);
        send(t, "setEnvironment:", &[vars as usize]);
        send(t, "setCurrentDirectoryPath:", &[text("/usr") as usize]);
        send(t, "launch", &[]);
        let to = send(input, "fileHandleForWriting", &[]);
        assert!(asks(to, "writeData:error:", &[data(b"hi\n") as usize, 0]));
        send(to, "closeFile", &[]);
        // Its three streams, and the folder `ls` has open.
        assert_eq!(words(send(out, "readDataToEndOfFile", &[])), "hi there\n/usr\n4\n");
        send(t, "waitUntilExit", &[]);
    }

    #[test]
    fn handlers_hear_output_and_the_end() {
        extern "C" fn heard(block: *const usize, handle: Id) {
            let d = nsdata_to_vec(send(handle, "availableData", &[])).unwrap_or_default();
            let to = unsafe { &*(*block.add(4) as *const std::sync::mpsc::Sender<Vec<u8>>) };
            let _ = to.send(d);
        }
        crate::init_foundation_classes();
        let (t, out) = run("printf one; sleep 0.1; printf two");
        let (to, from) = std::sync::mpsc::channel::<Vec<u8>>();
        let descriptor = [0usize, 40];
        const GLOBAL: usize = 1 << 28;
        let block = [0, GLOBAL, heard as *const () as usize, descriptor.as_ptr() as usize, &to as *const _ as usize];
        send(out, "setReadabilityHandler:", &[block.as_ptr() as usize]);
        send(t, "launch", &[]);
        let mut all = Vec::new();
        loop {
            let d = from.recv_timeout(std::time::Duration::from_secs(10)).expect("output");
            if d.is_empty() {
                break;
            }
            all.extend(d);
        }
        send(out, "setReadabilityHandler:", &[0]);
        assert_eq!(all, b"onetwo");
        send(t, "waitUntilExit", &[]);
        // A call under way when the handler went may still use the channel.
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    #[test]
    fn files_are_read_written_and_cut() {
        crate::init_foundation_classes();
        let path = std::env::temp_dir().join(format!("obuntu-fh-{}", std::process::id()));
        std::fs::write(&path, b"0123456789").unwrap();
        let p = text(path.to_str().unwrap());
        let h = send(class("NSFileHandle"), "fileHandleForUpdatingAtPath:", &[p as usize]);
        assert_eq!(words(send(h, "readDataOfLength:", &[4])), "0123");
        assert_eq!(send(h, "offsetInFile", &[]) as usize, 4);
        assert_eq!(send(h, "seekToEndOfFile", &[]) as usize, 10);
        send(h, "writeData:", &[data(b"ab") as usize]);
        send(h, "seekToFileOffset:", &[8]);
        assert_eq!(words(send(h, "availableData", &[])), "89ab");
        send(h, "truncateFileAtOffset:", &[3]);
        send(h, "closeFile", &[]);
        assert_eq!(std::fs::read(&path).unwrap(), b"012");
        std::fs::remove_file(&path).unwrap();
        assert!(send(class("NSFileHandle"), "fileHandleForReadingAtPath:", &[p as usize]).is_null());
    }
}
