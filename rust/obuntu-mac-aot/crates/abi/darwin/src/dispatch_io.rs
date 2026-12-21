//! libdispatch I/O: `dispatch_read`/`dispatch_write` and `dispatch_io` channels.
//!
//! Each channel runs its operations in order on a dedicated worker thread (as libdispatch
//! does per channel) and delivers handlers on the caller's queue. Reads gather data up to
//! the requested length (or end of file) and report it in the final `done` invocation;
//! writes report the undelivered remainder on error. Closing a channel runs the cleanup
//! handler after outstanding operations, closing descriptors the channel opened itself.

use crate::sync::{block_copy, block_release, dispatch_async_f, dispatch_data_create, DispatchData};
use std::ffi::{c_char, c_int, c_void};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};

pub const DISPATCH_IO_STREAM: usize = 0;
pub const DISPATCH_IO_RANDOM: usize = 1;
const DISPATCH_IO_STOP: usize = 1;
const ECANCELED: c_int = 89;

extern "C" {
    fn read(fd: c_int, buf: *mut c_void, n: usize) -> isize;
    fn pread(fd: c_int, buf: *mut c_void, n: usize, off: i64) -> isize;
    fn write(fd: c_int, buf: *const c_void, n: usize) -> isize;
    fn pwrite(fd: c_int, buf: *const c_void, n: usize, off: i64) -> isize;
    fn open(path: *const c_char, flags: c_int, ...) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn __errno_location() -> *mut c_int;
}

/// The current error as a Darwin `errno` value (what handlers receive).
fn errno() -> c_int {
    crate::sysctl::linux_to_darwin_errno(unsafe { *__errno_location() })
}

fn invoke(block: usize, args: &[u64]) {
    if block < 0x1000 {
        return;
    }
    let f = unsafe { *((block as *const usize).add(2)) };
    if f >= 0x1000 {
        let mut all = vec![block as u64];
        all.extend_from_slice(args);
        crate::guest_call::call_c(f, &all);
    }
}

/// Runs `f` on `queue` (the handler's queue) via `dispatch_async_f`.
fn on_queue(queue: usize, f: Box<dyn FnOnce() + Send>) {
    extern "C" fn tramp(ctx: *mut c_void) {
        let f = unsafe { Box::from_raw(ctx as *mut Box<dyn FnOnce() + Send>) };
        f();
    }
    let ctx = Box::into_raw(Box::new(f)) as *mut c_void;
    if queue == 0 {
        tramp(ctx);
    } else {
        dispatch_async_f(queue as *mut c_void, ctx, tramp);
    }
}

fn data_bytes(data: usize) -> Vec<u8> {
    if data < 0x1000 {
        return Vec::new();
    }
    let d = unsafe { &*(data as *const DispatchData) };
    d.bytes().to_vec()
}

fn new_data(bytes: &[u8]) -> usize {
    dispatch_data_create(bytes.as_ptr() as *const c_void, bytes.len(), std::ptr::null_mut(), std::ptr::null()) as usize
}

/// Reads up to `length` bytes (`usize::MAX` = to end of file) from `fd`, at `offset` for
/// random-access channels.
fn read_all(fd: c_int, offset: Option<i64>, length: usize) -> (Vec<u8>, c_int) {
    let mut out = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut pos = offset;
    while out.len() < length {
        let want = buf.len().min(length - out.len());
        let n = match pos {
            Some(p) => unsafe { pread(fd, buf.as_mut_ptr() as *mut c_void, want, p) },
            None => unsafe { read(fd, buf.as_mut_ptr() as *mut c_void, want) },
        };
        if n < 0 {
            let e = errno();
            if e == 4 /* EINTR */ {
                continue;
            }
            return (out, e);
        }
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n as usize]);
        if let Some(p) = pos.as_mut() {
            *p += n as i64;
        }
    }
    (out, 0)
}

/// Writes `bytes`; returns how many were written and the error that stopped it.
fn write_all(fd: c_int, offset: Option<i64>, bytes: &[u8]) -> (usize, c_int) {
    let mut done = 0;
    while done < bytes.len() {
        let rest = &bytes[done..];
        let n = match offset {
            Some(o) => unsafe { pwrite(fd, rest.as_ptr() as *const c_void, rest.len(), o + done as i64) },
            None => unsafe { write(fd, rest.as_ptr() as *const c_void, rest.len()) },
        };
        if n < 0 {
            let e = errno();
            if e == 4 /* EINTR */ {
                continue;
            }
            return (done, e);
        }
        done += n as usize;
    }
    (done, 0)
}

// --- dispatch_read / dispatch_write ---

pub extern "C" fn dispatch_read(fd: c_int, length: usize, queue: *mut c_void, handler: *mut c_void) {
    let handler = block_copy(handler) as usize;
    let queue = queue as usize;
    std::thread::spawn(move || {
        let (bytes, err) = read_all(fd, None, length);
        let data = new_data(&bytes);
        on_queue(queue, Box::new(move || {
            invoke(handler, &[data as u64, err as u64]);
            crate::sync::dispatch_release(data as *mut c_void);
            block_release(handler as *mut c_void);
        }));
    });
}

pub extern "C" fn dispatch_write(fd: c_int, data: *mut c_void, queue: *mut c_void, handler: *mut c_void) {
    let handler = block_copy(handler) as usize;
    let queue = queue as usize;
    let bytes = data_bytes(data as usize);
    std::thread::spawn(move || {
        let (n, err) = write_all(fd, None, &bytes);
        let rest = if err != 0 { new_data(&bytes[n..]) } else { 0 };
        on_queue(queue, Box::new(move || {
            invoke(handler, &[rest as u64, err as u64]);
            if rest != 0 {
                crate::sync::dispatch_release(rest as *mut c_void);
            }
            block_release(handler as *mut c_void);
        }));
    });
}

// --- Channels ---

enum Op {
    Read { offset: i64, length: usize, queue: usize, handler: usize },
    Write { offset: i64, data: Vec<u8>, queue: usize, handler: usize },
    Barrier { block: usize },
    Close,
}

struct ChannelState {
    fd: c_int,
    kind: usize,
    owns_fd: bool,
    closed: bool,
    stopped: bool,
    cleanup: usize,
    cleanup_queue: usize,
}

pub struct IoChannel {
    magic: u64,
    state: Arc<Mutex<ChannelState>>,
    ops: Sender<Op>,
}

const IO_MAGIC: u64 = 0x4449_5350_494f_4348; // "DISPIOCH"

fn channel_ref(io: *mut c_void) -> Option<&'static IoChannel> {
    if (io as usize) < 0x1000 {
        return None;
    }
    let c = unsafe { &*(io as *const IoChannel) };
    (c.magic == IO_MAGIC).then_some(c)
}

fn worker(state: Arc<Mutex<ChannelState>>, rx: std::sync::mpsc::Receiver<Op>) {
    for op in rx {
        let (fd, kind, stopped) = {
            let s = state.lock().unwrap();
            (s.fd, s.kind, s.stopped)
        };
        match op {
            Op::Read { offset, length, queue, handler } => {
                let (bytes, err) = if stopped { (Vec::new(), ECANCELED) } else { read_all(fd, (kind == DISPATCH_IO_RANDOM).then_some(offset), length) };
                let data = new_data(&bytes);
                on_queue(queue, Box::new(move || {
                    invoke(handler, &[1, data as u64, err as u64]);
                    crate::sync::dispatch_release(data as *mut c_void);
                    block_release(handler as *mut c_void);
                }));
            }
            Op::Write { offset, data, queue, handler } => {
                let (n, err) = if stopped { (0, ECANCELED) } else { write_all(fd, (kind == DISPATCH_IO_RANDOM).then_some(offset), &data) };
                let rest = if err != 0 { new_data(&data[n..]) } else { 0 };
                on_queue(queue, Box::new(move || {
                    invoke(handler, &[1, rest as u64, err as u64]);
                    if rest != 0 {
                        crate::sync::dispatch_release(rest as *mut c_void);
                    }
                    block_release(handler as *mut c_void);
                }));
            }
            Op::Barrier { block } => {
                invoke(block, &[]);
                block_release(block as *mut c_void);
            }
            Op::Close => {
                let (cleanup, cq, fd, owns) = {
                    let s = state.lock().unwrap();
                    (s.cleanup, s.cleanup_queue, s.fd, s.owns_fd)
                };
                if owns && fd >= 0 {
                    unsafe { close(fd) };
                }
                if cleanup != 0 {
                    on_queue(cq, Box::new(move || {
                        invoke(cleanup, &[0]);
                        block_release(cleanup as *mut c_void);
                    }));
                }
                break;
            }
        }
    }
}

fn make_channel(kind: usize, fd: c_int, owns_fd: bool, queue: *mut c_void, cleanup: *mut c_void) -> *mut c_void {
    let state = Arc::new(Mutex::new(ChannelState {
        fd,
        kind,
        owns_fd,
        closed: false,
        stopped: false,
        cleanup: if cleanup.is_null() { 0 } else { block_copy(cleanup) as usize },
        cleanup_queue: queue as usize,
    }));
    let (tx, rx) = channel();
    let st = Arc::clone(&state);
    std::thread::Builder::new().name("dispatch-io".into()).spawn(move || worker(st, rx)).ok();
    Box::into_raw(Box::new(IoChannel { magic: IO_MAGIC, state, ops: tx })) as *mut c_void
}

pub extern "C" fn dispatch_io_create(kind: usize, fd: c_int, queue: *mut c_void, cleanup: *mut c_void) -> *mut c_void {
    if kind > DISPATCH_IO_RANDOM {
        return std::ptr::null_mut();
    }
    make_channel(kind, fd, false, queue, cleanup)
}

pub extern "C" fn dispatch_io_create_with_path(
    kind: usize,
    path: *const c_char,
    oflag: c_int,
    mode: u32,
    queue: *mut c_void,
    cleanup: *mut c_void,
) -> *mut c_void {
    if path.is_null() || kind > DISPATCH_IO_RANDOM || unsafe { *path } != b'/' as c_char {
        return std::ptr::null_mut();
    }
    let flags = crate::xnu_syscall::darwin_to_linux_open_flags(oflag);
    let fd = unsafe { open(path, flags | 0o2000000, mode) };
    if fd < 0 {
        let e = errno();
        let ch = make_channel(kind, -1, false, queue, cleanup);
        if let Some(c) = channel_ref(ch) {
            c.state.lock().unwrap().stopped = true;
            if let Ok(mut s) = c.state.lock() {
                let cleanup = std::mem::take(&mut s.cleanup);
                let cq = s.cleanup_queue;
                if cleanup != 0 {
                    on_queue(cq, Box::new(move || {
                        invoke(cleanup, &[e as u64]);
                        block_release(cleanup as *mut c_void);
                    }));
                }
            }
        }
        return ch;
    }
    make_channel(kind, fd, true, queue, cleanup)
}

pub extern "C" fn dispatch_io_create_with_io(kind: usize, io: *mut c_void, queue: *mut c_void, cleanup: *mut c_void) -> *mut c_void {
    let Some(c) = channel_ref(io) else { return std::ptr::null_mut() };
    let fd = c.state.lock().unwrap().fd;
    make_channel(kind, fd, false, queue, cleanup)
}

pub extern "C" fn dispatch_io_read(io: *mut c_void, offset: i64, length: usize, queue: *mut c_void, handler: *mut c_void) {
    let Some(c) = channel_ref(io) else { return };
    let handler = block_copy(handler) as usize;
    if c.state.lock().unwrap().closed {
        let queue = queue as usize;
        on_queue(queue, Box::new(move || {
            invoke(handler, &[1, 0, ECANCELED as u64]);
            block_release(handler as *mut c_void);
        }));
        return;
    }
    let _ = c.ops.send(Op::Read { offset, length, queue: queue as usize, handler });
}

pub extern "C" fn dispatch_io_write(io: *mut c_void, offset: i64, data: *mut c_void, queue: *mut c_void, handler: *mut c_void) {
    let Some(c) = channel_ref(io) else { return };
    let handler = block_copy(handler) as usize;
    let _ = c.ops.send(Op::Write { offset, data: data_bytes(data as usize), queue: queue as usize, handler });
}

pub extern "C" fn dispatch_io_barrier(io: *mut c_void, block: *mut c_void) {
    let Some(c) = channel_ref(io) else { return };
    let _ = c.ops.send(Op::Barrier { block: block_copy(block) as usize });
}

pub extern "C" fn dispatch_io_close(io: *mut c_void, flags: usize) {
    let Some(c) = channel_ref(io) else { return };
    {
        let mut s = c.state.lock().unwrap();
        if s.closed {
            return;
        }
        s.closed = true;
        if flags & DISPATCH_IO_STOP != 0 {
            s.stopped = true;
        }
    }
    let _ = c.ops.send(Op::Close);
}

pub extern "C" fn dispatch_io_get_descriptor(io: *mut c_void) -> c_int {
    channel_ref(io).map(|c| c.state.lock().unwrap().fd).unwrap_or(-1)
}

/// Delivery thresholds only shape how often handlers run; reads deliver everything in the
/// final invocation, which satisfies any watermark.
pub extern "C" fn dispatch_io_set_high_water(_io: *mut c_void, _high: usize) {}
pub extern "C" fn dispatch_io_set_low_water(_io: *mut c_void, _low: usize) {}
pub extern "C" fn dispatch_io_set_interval(_io: *mut c_void, _interval: u64, _flags: usize) {}

pub fn register_symbols(syms: &mut std::collections::HashMap<&'static str, usize>) {
    let entries: [(&'static str, usize); 13] = [
        ("_dispatch_read", dispatch_read as *const () as usize),
        ("_dispatch_write", dispatch_write as *const () as usize),
        ("_dispatch_io_create", dispatch_io_create as *const () as usize),
        ("_dispatch_io_create_with_path", dispatch_io_create_with_path as *const () as usize),
        ("_dispatch_io_create_with_io", dispatch_io_create_with_io as *const () as usize),
        ("_dispatch_io_read", dispatch_io_read as *const () as usize),
        ("_dispatch_io_write", dispatch_io_write as *const () as usize),
        ("_dispatch_io_barrier", dispatch_io_barrier as *const () as usize),
        ("_dispatch_io_close", dispatch_io_close as *const () as usize),
        ("_dispatch_io_get_descriptor", dispatch_io_get_descriptor as *const () as usize),
        ("_dispatch_io_set_high_water", dispatch_io_set_high_water as *const () as usize),
        ("_dispatch_io_set_low_water", dispatch_io_set_low_water as *const () as usize),
        ("_dispatch_io_set_interval", dispatch_io_set_interval as *const () as usize),
    ];
    for (k, v) in entries {
        syms.insert(k, v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_and_write_helpers_round_trip_through_a_file() {
        let dir = std::env::temp_dir().join(format!("dio-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("f");
        std::fs::write(&p, b"hello dispatch io").unwrap();
        let cp = std::ffi::CString::new(p.to_str().unwrap()).unwrap();
        let fd = unsafe { open(cp.as_ptr(), 2, 0) };
        assert!(fd >= 0);
        let (bytes, err) = read_all(fd, Some(6), usize::MAX);
        assert_eq!((bytes.as_slice(), err), (&b"dispatch io"[..], 0));
        let (n, err) = write_all(fd, Some(0), b"HELLO");
        assert_eq!((n, err), (5, 0));
        let (bytes, _) = read_all(fd, Some(0), 5);
        assert_eq!(bytes, b"HELLO");
        unsafe { close(fd) };
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
